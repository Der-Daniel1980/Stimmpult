//! Bedient die Oberfläche ohne Fenster: Klicks und Ziehen an festen Stellen (Fenster 1180×800),
//! mit lautlosen virtuellen Geräten. Prüft, ob jede Bedienung wirklich etwas bewirkt.
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};
use stimmpult::daten::Einstellungen;
use stimmpult::dsp::VORLAGEN;
use stimmpult::motor::Modus;
use stimmpult::{audio, daten, oberflaeche::App};

struct Hand {
    ctx: egui::Context,
    app: App,
    zeit: f64,
}

impl Hand {
    fn bild(&mut self, events: Vec<Event>) {
        self.zeit += 0.033;
        let e = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 800.0))), time: Some(self.zeit), events, focused: true, ..Default::default() };
        let app = &mut self.app;
        let mut o = self.ctx.run_ui(e, |ui| {
            app.takt(&ui.ctx().clone());
            app.zeichnen(ui);
        });
        o.textures_delta.clear();
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    fn taste(&mut self, p: Pos2, pressed: bool) {
        self.bild(vec![Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::default() }]);
    }
    fn klick(&mut self, x: f32, y: f32) {
        let p = pos2(x, y);
        self.bild(vec![Event::PointerMoved(p)]);
        self.taste(p, true);
        self.taste(p, false);
        self.bild(vec![]);
    }
    fn ziehen(&mut self, a: Pos2, b: Pos2) {
        self.bild(vec![Event::PointerMoved(a)]);
        self.taste(a, true);
        for i in 1..=8 {
            self.bild(vec![Event::PointerMoved(a + (b - a) * i as f32 / 8.0)]);
        }
        self.taste(b, false);
        self.bild(vec![]);
    }
    fn warten(&mut self, s: f32) {
        for _ in 0..(s / 0.017) as usize {
            self.bild(vec![]);
        }
    }
}

fn main() {
    let ordner = std::env::temp_dir().join(format!("stimmpult-bedienung-{}", std::process::id()));
    unsafe { std::env::set_var("STIMMPULT_DATEN", &ordner) };
    audio::vorbereiten().unwrap();
    #[cfg(target_os = "linux")]
    if !audio::liste().unwrap().aus.iter().any(|g| g.id == "pruefquelle") {
        audio::modul_laden("module-null-sink", "sink_name=pruefquelle rate=48000 channels=2").unwrap();
        audio::modul_laden("module-null-sink", "sink_name=pruefmith rate=48000 channels=2").unwrap();
    }
    let geraet = if cfg!(windows) {
        audio::liste().unwrap().aus.iter().find(|g| g.name.contains("Steam Streaming Speakers")).unwrap().id.clone()
    } else {
        "pruefquelle".into()
    };
    let quelle = if cfg!(windows) { geraet.clone() } else { "pruefquelle.monitor".into() };
    let _ton = audio::ausgang_oeffnen(&geraet, Box::new(|_| {
        let mut n = 0u64;
        Box::new(move |d| for x in d {
            *x = 0.2 * (n as f32 * 0.13).sin();
            n = (n + 1) % 48000;
        })
    }), Box::new(|_| ())).unwrap();
    let ctx = egui::Context::default();
    let app = App::neu(&ctx, Einstellungen { mikrofon: Some(quelle), mithoer_geraet: Some(geraet), ..Default::default() });
    let mut h = Hand { ctx, app, zeit: 0.0 };
    h.warten(2.0);

    let mut gut = true;
    let mut pruefe = |was: &str, ok: bool| {
        gut &= ok;
        println!("{} {was}", if ok { "OK    " } else { "FEHLER" });
    };

    let vorher = h.app.regler;
    h.ziehen(pos2(472.0, 428.0), pos2(555.0, 380.0));
    let b = h.app.regler.baender[1];
    pruefe(&format!("EQ-Punkt gezogen: {:.0} Hz, {:.1} dB", b.hz, b.db), b.hz > 480.0 && b.hz < 750.0 && b.db > 4.0);
    pruefe("Andere Bänder unverändert", h.app.regler.baender[0] == vorher.baender[0] && h.app.regler.baender[2] == vorher.baender[2]);
    h.klick(555.0, 380.0);
    h.klick(555.0, 380.0);
    pruefe("Doppelklick setzt das Band auf 0 dB", h.app.regler.baender[1].db == 0.0);

    h.ziehen(pos2(513.0, 630.0), pos2(513.0, 590.0));
    pruefe(&format!("Kompressor-Schwelle gedreht: {:.1} dB", h.app.regler.komp_db), h.app.regler.komp_db > vorher.komp_db + 5.0);
    h.ziehen(pos2(1103.0, 630.0), pos2(1103.0, 660.0));
    pruefe(&format!("Limiter-Grenze gedreht: {:.1} dB", h.app.regler.limit_db), h.app.regler.limit_db < -3.0);
    h.ziehen(pos2(185.0, 630.0), pos2(185.0, 670.0));
    pruefe(&format!("Rauschfilter-Stärke gedreht: {:.0} %", h.app.regler.rausch_staerke), h.app.regler.rausch_staerke < 80.0);
    h.ziehen(pos2(258.0, 630.0), pos2(258.0, 610.0));
    pruefe(&format!("Pausenabsenkung gedreht: {:.0} dB", h.app.regler.rausch_pausen_db), h.app.regler.rausch_pausen_db > 22.0);
    h.klick(155.0, 574.0);
    pruefe("Rauschfilter ausgeschaltet", !h.app.regler.rausch_an);
    h.klick(335.0, 574.0);
    pruefe("Rauschsperre ausgeschaltet", !h.app.regler.sperre_an);
    h.klick(475.0, 574.0);
    pruefe("Kompressor ausgeschaltet", !h.app.regler.komp_an);
    pruefe("Regler kommen im Audio-Teil an", *h.app.motor.g.regler.lock().unwrap() == h.app.regler);

    h.klick(406.0, 28.0);
    pruefe("Vorlage „Warm (Radio)“", h.app.regler == VORLAGEN[2].1);
    h.klick(1100.0, 28.0);
    pruefe("Vergleich an", h.app.regler.original);
    h.klick(1100.0, 28.0);
    pruefe("Vergleich aus", !h.app.regler.original);

    h.klick(173.0, 749.0);
    pruefe("Aufnehmen", h.app.motor.aufnahme().0 == Modus::Nimmt);
    h.warten(1.0);
    h.klick(165.0, 749.0);
    pruefe("Aufnahme gestoppt", h.app.motor.aufnahme().0 == Modus::Bereit);
    h.warten(0.2);
    h.klick(262.0, 749.0);
    h.warten(1.0);
    let (m, _, stelle) = h.app.motor.aufnahme();
    pruefe(&format!("Anhören läuft (Stelle {stelle:.1} s)"), m == Modus::Spielt && stelle > 0.0);
    h.klick(262.0, 749.0);
    pruefe("Anhören angehalten", h.app.motor.aufnahme().0 == Modus::Bereit);
    h.klick(342.0, 749.0);
    let dateien = std::fs::read_dir(daten::ordner().join("Aufnahmen")).map_or(0, |d| d.count());
    pruefe(&format!("Gespeichert: {dateien} Dateien"), dateien == 2);

    h.klick(1034.0, 137.0);
    pruefe("Mich selbst hören", h.app.motor.wunsch().mithoeren);
    h.klick(1034.0, 137.0);
    pruefe("Mithören wieder aus", !h.app.motor.wunsch().mithoeren);

    // Einstellungsmenü: Schalter suchen und einmal aus- und wieder einschalten
    let mut treffer = None;
    h.klick(975.0, 28.0);
    h.warten(0.3);
    for y in (60..130).step_by(6) {
        h.klick(700.0, y as f32);
        if !h.app.automatisch {
            treffer = Some(y as f32);
            break;
        }
    }
    pruefe("Einstellungen: automatisch aktualisieren aus", treffer.is_some());
    if let Some(y) = treffer {
        h.klick(700.0, y);
    }
    pruefe("Einstellungen: automatisch aktualisieren wieder an", h.app.automatisch);
    h.klick(700.0, treffer.unwrap_or(0.0));
    h.klick(500.0, 740.0);

    let stand = h.app.regler;
    drop(h);
    pruefe("Einstellungen überstehen den Neustart", daten::laden().regler == stand && !daten::laden().automatisch_aktualisieren);
    let _ = std::fs::remove_dir_all(ordner);
    println!("{}", if gut { "ALLES OK" } else { "FEHLER GEFUNDEN" });
    std::process::exit(if gut { 0 } else { 1 });
}
