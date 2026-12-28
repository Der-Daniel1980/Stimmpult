#![cfg_attr(windows, windows_subsystem = "windows")]

use eframe::egui;
use stimmpult::{daten, oberflaeche::App};

fn main() -> eframe::Result {
    // Zwei Fenster würden beide in dasselbe virtuelle Mikrofon sprechen
    let _ = std::fs::create_dir_all(daten::ordner());
    let sperre = std::fs::File::create(daten::ordner().join("laeuft.sperre")).ok();
    let doppelt = sperre.as_ref().is_some_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)));

    let fenster = egui::ViewportBuilder::default().with_title("Stimmpult").with_app_id("stimmpult").with_icon(symbol());
    if doppelt {
        let o = eframe::NativeOptions { viewport: fenster.with_inner_size([360.0, 90.0]).with_resizable(false), centered: true, ..Default::default() };
        return eframe::run_ui_native("Stimmpult", o, |ui, _| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    ui.label("Stimmpult läuft bereits.");
                    if ui.button("OK").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        });
    }
    let o = eframe::NativeOptions {
        viewport: fenster.with_inner_size([1180.0, 800.0]).with_min_inner_size([1080.0, 520.0]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native("Stimmpult", o, Box::new(|cc| Ok(Box::new(App::neu(&cc.egui_ctx, daten::laden())))))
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
