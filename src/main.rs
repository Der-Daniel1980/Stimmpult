#![cfg_attr(windows, windows_subsystem = "windows")]

use eframe::egui;
use std::fs::{File, TryLockError};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use stimmpult::update::{self, Ergebnis, Ort, Updater};
use stimmpult::{daten, oberflaeche::App};

fn main() -> eframe::Result {
    let hat = |a: &str| std::env::args().skip(1).any(|x| x == a);
    if hat(update::SELBSTTEST) {
        use std::io::Write;
        #[cfg(feature = "testbau")]
        if option_env!("STIMMPULT_TESTFEHLER") == Some("selbsttest") {
            std::process::exit(5);
        }
        let _ = writeln!(std::io::stdout(), "Stimmpult {}", update::eigene_version());
        return Ok(());
    }
    // Der überwachte erste Start wartet, bis die alte Version die Sperre freigibt
    let nach_update = hat(update::NACH_UPDATE);
    let ort = Ort::hier();

    // Zwei Fenster würden beide in dasselbe virtuelle Mikrofon sprechen
    let _ = std::fs::create_dir_all(daten::ordner());
    let mut sperre = sperren(if nach_update { 200 } else { 1 });
    if sperre.is_err() {
        return hinweis("Stimmpult läuft bereits.");
    }
    if !nach_update && ort.as_ref().is_some_and(|o| o.wird_eingespielt()) {
        drop(sperre);
        return hinweis("Stimmpult wird gerade aktualisiert und startet gleich.");
    }
    let e = daten::laden();
    if let Some(o) = ort.as_ref().filter(|_| !nach_update) {
        if update::beim_start(o, e.automatisch_aktualisieren, &mut || sperre = Ok(None)) == Ergebnis::Beenden {
            return Ok(());
        }
        if matches!(sperre, Ok(None)) {
            sperre = sperren(50);
        }
    }
    #[cfg(feature = "testbau")]
    match option_env!("STIMMPULT_TESTFEHLER") {
        Some("absturz") => std::process::exit(3),
        Some("haenger") => std::thread::sleep(Duration::from_secs(600)),
        _ => (),
    }

    let o = eframe::NativeOptions {
        viewport: fenster().with_inner_size([1180.0, 800.0]).with_min_inner_size([1080.0, 520.0]),
        centered: true,
        ..Default::default()
    };
    let neustart = Arc::new(AtomicBool::new(false));
    let (o2, n2) = (ort.clone(), neustart.clone());
    let ergebnis = eframe::run_native("Stimmpult", o, Box::new(move |cc| {
        let auto = e.automatisch_aktualisieren;
        let mut app = App::neu(&cc.egui_ctx, e);
        if let Some(o) = o2 {
            app.update = Updater::starten(o, auto);
        }
        app.neustart = n2;
        #[cfg(feature = "testbau")]
        if std::env::var_os("STIMMPULT_TESTKNOPF").is_some() {
            app.gleich_aktualisieren();
        }
        Ok(Box::new(app))
    }));
    // „Jetzt aktualisieren“: Fenster und Ton sind zu, die Einstellungen gesichert
    if let Some(o) = ort.filter(|_| neustart.load(Relaxed)) {
        if update::einspielen(&o, &mut || sperre = Ok(None)) == Ergebnis::Weiter {
            drop(sperre);
            o.programm_starten();
        }
    }
    ergebnis
}

/// Sperre gegen Doppelstart. Ohne beschreibbaren Datenordner läuft das Programm ohne Sperre.
fn sperren(versuche: u32) -> Result<Option<File>, ()> {
    let Ok(f) = File::create(daten::ordner().join("laeuft.sperre")) else { return Ok(None) };
    for i in 0..versuche {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        if !matches!(f.try_lock(), Err(TryLockError::WouldBlock)) {
            return Ok(Some(f));
        }
    }
    Err(())
}

fn fenster() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default().with_title("Stimmpult").with_app_id("stimmpult").with_icon(symbol())
}

fn hinweis(text: &'static str) -> eframe::Result {
    let o = eframe::NativeOptions { viewport: fenster().with_inner_size([420.0, 90.0]).with_resizable(false), centered: true, ..Default::default() };
    eframe::run_ui_native("Stimmpult", o, move |ui, _| {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                ui.label(text);
                if ui.button("OK").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    })
}

/// Fenstersymbol: drei Schieberegler auf dunklem Grund
fn symbol() -> egui::IconData {
    const N: usize = 64;
    let mut rgba = vec![0u8; N * N * 4];
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let rand = |r: f32| {
                let d = |v: f32| (v - 32.0).abs() - (32.0 - r);
                d(fx).max(0.0).hypot(d(fy).max(0.0)) - r
            };
            let mut c = [30, 34, 42];
            for (sx, sy) in [(18.0, 38.0), (32.0, 22.0), (46.0, 32.0)] {
                if (fx - sx as f32).abs() < 2.0 && (12.0..52.0).contains(&fy) {
                    c = [96, 106, 126];
                }
                if (fx - sx).hypot(fy - sy) < 6.5 {
                    c = [74, 196, 176];
                }
            }
            let a = ((0.5 - rand(13.0)).clamp(0.0, 1.0) * 255.0) as u8;
            rgba[(y * N + x) * 4..][..4].copy_from_slice(&[c[0], c[1], c[2], a]);
        }
    }
    egui::IconData { rgba, width: N as u32, height: N as u32 }
}
