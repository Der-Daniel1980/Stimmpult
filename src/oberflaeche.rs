use crate::audio::{Geraet, Liste};
use crate::daten::{self, Einstellungen};
use crate::dsp::{BAENDER, RATE, Regler, VORLAGEN, faktor_zu_db, filter};
use crate::motor::{ANALYSE, AUFNAHME_SEKUNDEN, Lage, Modus, Motor, Wunsch};
use crate::update::{self, Lage as Update, Updater};
use eframe::egui::{self, *};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

const GRUND: Color32 = Color32::from_rgb(20, 23, 29);
const KARTE: Color32 = Color32::from_rgb(30, 34, 42);
const RAND: Color32 = Color32::from_rgb(48, 54, 66);
const KNOPF: Color32 = Color32::from_rgb(44, 50, 61);
const TEXT: Color32 = Color32::from_rgb(226, 230, 238);
const LEISE: Color32 = Color32::from_rgb(150, 158, 174);
const AKZENT: Color32 = Color32::from_rgb(74, 196, 176);
const GELB: Color32 = Color32::from_rgb(240, 180, 70);
const ROT: Color32 = Color32::from_rgb(235, 96, 88);

const BANDNAMEN: [&str; BAENDER] = ["Bass", "Mitten", "Präsenz", "Höhen"];
const BANDFARBEN: [Color32; BAENDER] =
    [Color32::from_rgb(240, 140, 90), Color32::from_rgb(236, 198, 84), Color32::from_rgb(110, 190, 240), Color32::from_rgb(196, 150, 240)];

const F_MIN: f32 = 25.0;
const F_MAX: f32 = 20000.0;
const DB_MAX: f32 = 15.0;

/// Pegelanzeige: steigt sofort, fällt langsam
#[derive(Default)]
struct Pegel {
    wert: f32,
    halten: f32,
    seit: f32,
}

impl Pegel {
    fn neu(&mut self, db: f32, dt: f32) {
        self.wert = db.max(self.wert - 40.0 * dt);
        self.seit += dt;
        if db >= self.halten || self.seit > 1.5 {
            self.halten = self.wert;
            self.seit = 0.0;
        }
    }
}

pub struct App {
    pub motor: Motor,
    pub regler: Regler,
    gesichert: Einstellungen,
    geaendert: Option<Instant>,
    ein: Pegel,
    aus: Pegel,
    komp: f32,
    limit: f32,
    spektrum: Vec<f32>,
    gezogen: Option<usize>,
    meldung: Option<(String, bool)>,
    pub automatisch: bool,
    pub update: Updater,
    /// Nach dem Schließen soll das Update eingespielt und neu gestartet werden
    pub neustart: Arc<AtomicBool>,
    /// Sobald das Update geladen ist, gleich einspielen
    gleich: bool,
    takte: u32,
    /// Kurze Nachricht oben, etwa „Aktualisiert auf Version 1.2.3“
    nachricht: Option<(String, bool, Instant)>,
}

impl App {
    pub fn neu(ctx: &egui::Context, e: Einstellungen) -> App {
        stil(ctx);
        App {
            motor: Motor::starten(e.regler, e.wunsch()),
            regler: e.regler,
            automatisch: e.automatisch_aktualisieren,
            gesichert: e,
            geaendert: None,
            ein: Pegel { wert: -90.0, ..Default::default() },
            aus: Pegel { wert: -90.0, ..Default::default() },
            komp: 0.0,
            limit: 0.0,
            spektrum: vec![-100.0; ANALYSE / 2],
            gezogen: None,
            meldung: None,
            update: Updater::ruhend(),
            neustart: Default::default(),
            gleich: false,
            takte: 0,
            nachricht: None,
        }
    }

    fn stand(&self) -> Einstellungen {
        let w = self.motor.wunsch();
        Einstellungen { mikrofon: w.ein, ausgabe: w.aus, mithoer_geraet: w.mithoer_geraet, regler: Regler { original: false, ..self.regler }, automatisch_aktualisieren: self.automatisch }
    }

    fn sichern(&mut self, sofort: bool) {
        let s = self.stand();
        if s == self.gesichert {
            self.geaendert = None;
            return;
        }
        let seit = *self.geaendert.get_or_insert_with(Instant::now);
        if sofort || seit.elapsed() > Duration::from_secs(1) {
            if let Err(e) = daten::sichern(&s) {
                self.meldung = Some((format!("Einstellungen ließen sich nicht speichern: {e}"), true));
            }
            self.gesichert = s;
            self.geaendert = None;
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.sichern(true);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.takt(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.zeichnen(ui);
    }
}

impl App {
    pub fn takt(&mut self, ctx: &egui::Context) {
        let dt = ctx.input(|i| i.stable_dt).min(0.2);
        let g = &self.motor.g;
        self.ein.neu(faktor_zu_db(g.ein.holen()), dt);
        self.aus.neu(faktor_zu_db(g.aus.holen()), dt);
        self.komp = g.komp.holen().max(self.komp - 40.0 * dt);
        self.limit = g.limit.holen().max(self.limit - 40.0 * dt);
        // Beim zweiten Durchlauf steht das Fenster: Das wartende Vorgängerprogramm darf gehen
        self.takte = self.takte.saturating_add(1);
        if self.takte == 2 {
            self.nachricht = self.update.lebenszeichen().map(|(t, gut)| (t, gut, Instant::now()));
        }
        if self.gleich {
            match self.update.lage() {
                Update::Bereit(_) if self.motor.aufnahme().0 != Modus::Nimmt => {
                    self.gleich = false;
                    self.neustart.store(true, Relaxed);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                Update::Fehler(_) => self.gleich = false,
                _ => (),
            }
        }
        ctx.request_repaint_after(Duration::from_millis(33));
    }

    pub fn zeichnen(&mut self, ui: &mut Ui) {
        let vorher = self.regler;
        CentralPanel::default().frame(Frame::new().fill(GRUND).inner_margin(16)).show(ui, |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                self.kopf(ui);
                self.geraete(ui);
                self.pegel(ui);
                self.equalizer(ui);
                self.karten(ui);
                self.testaufnahme(ui);
            });
        });
        if self.regler != vorher {
            *self.motor.g.regler.lock().unwrap() = self.regler;
        }
        self.sichern(false);
    }

    fn kopf(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Stimmpult").size(20.0).strong());
            ui.add_space(12.0);
            ui.label(RichText::new("Klang:").color(LEISE));
            for (name, v) in VORLAGEN {
                // Der Eingangspegel gehört zum Mikrofon, nicht zum Klang
                let ziel = Regler { eingang_db: self.regler.eingang_db, original: self.regler.original, ..v };
                if ui.selectable_label(self.regler == ziel, name).clicked() {
                    self.regler = ziel;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let t = if self.regler.original { "Bearbeitung ist aus" } else { "Vergleich: Original" };
                let b = Button::new(RichText::new(t).color(if self.regler.original { GELB } else { TEXT }));
                if ui.add(b).on_hover_text("Schaltet die Bearbeitung zum Vergleichen aus und wieder ein.\nDas gilt auch für das, was Discord bekommt.").clicked() {
                    self.regler.original ^= true;
                }
                self.einstellungen(ui);
                self.neuigkeit(ui);
            });
        });
    }

    fn einstellungen(&mut self, ui: &mut Ui) {
        let nur_aussen = containers::menu::MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        let (_knopf, _) = containers::menu::MenuButton::new("Einstellungen").config(nur_aussen).ui(ui, |ui| {
            ui.set_width(330.0);
            ui.label(RichText::new(format!("Stimmpult {}", update::eigene_version())).strong());
            let tipp = "Sucht nach dem Start und dann einmal am Tag bei GitHub nach einer neuen Version.\nEingespielt wird sie erst beim nächsten Start, nie während du sprichst.";
            if ui.checkbox(&mut self.automatisch, "Automatisch aktualisieren").on_hover_text(tipp).changed() {
                self.update.automatisch(self.automatisch);
            }
            let lage = self.update.lage();
            let beschaeftigt = matches!(lage, Update::Sucht | Update::Laedt(..));
            ui.horizontal(|ui| {
                if ui.add_enabled(!beschaeftigt, Button::new("Jetzt suchen").fill(KNOPF)).clicked() {
                    self.update.suchen();
                }
                if let Update::Verfuegbar(_) | Update::Bereit(_) = lage {
                    self.aktualisieren(ui, "Jetzt aktualisieren");
                }
            });
            let (t, f) = match &lage {
                Update::Ruhe => (String::new(), LEISE),
                Update::Sucht => ("Suche läuft …".into(), LEISE),
                Update::Aktuell => ("Das ist die neueste Version.".into(), AKZENT),
                Update::Verfuegbar(v) => (format!("Version {v} ist da."), AKZENT),
                Update::Laedt(v, n) => (format!("Version {v} wird geladen: {:.1} MB", *n as f32 / 1e6), LEISE),
                Update::Bereit(v) if self.automatisch => (format!("Version {v} ist bereit und kommt beim nächsten Start."), AKZENT),
                Update::Bereit(v) => (format!("Version {v} ist bereit."), AKZENT),
                Update::Hinweis(v) => (format!("Version {v} ist da. Dieser Ordner lässt sich nicht ändern, bitte selbst laden:"), GELB),
                Update::Fehler(e) => (e.clone(), GELB),
            };
            if !t.is_empty() {
                ui.add(Label::new(RichText::new(t).color(f)).wrap());
            }
            if matches!(lage, Update::Hinweis(_)) {
                ui.hyperlink_to("Neue Version bei GitHub", update::SEITE);
            }
        });
        #[cfg(feature = "testbau")]
        if std::env::var_os("STIMMPULT_TESTMENUE").is_some() {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&_knopf));
        }
    }

    fn aktualisieren(&mut self, ui: &mut Ui, text: &str) {
        let nimmt = self.motor.aufnahme().0 == Modus::Nimmt;
        let k = ui.add_enabled(!nimmt && !self.gleich, Button::new(RichText::new(text).color(AKZENT)).fill(KNOPF));
        let k = k.on_hover_text("Startet Stimmpult neu. Discord hört dich dabei ein paar Sekunden nicht.");
        if k.on_disabled_hover_text("Geht erst nach der Testaufnahme").clicked() {
            self.gleich_aktualisieren();
        }
    }

    /// Lädt das Update, falls nötig, und startet danach neu
    pub fn gleich_aktualisieren(&mut self) {
        self.gleich = true;
        if let Update::Verfuegbar(v) = self.update.lage() {
            self.update.laden(v);
        }
    }

    /// Oben neben den Einstellungen: was gerade wichtig ist
    fn neuigkeit(&mut self, ui: &mut Ui) {
        if let Some((t, gut, seit)) = &self.nachricht {
            let dauer = if *gut { 8 } else { 20 };
            if seit.elapsed() < Duration::from_secs(dauer) {
                ui.label(RichText::new(t).color(if *gut { AKZENT } else { GELB }));
                return;
            }
            self.nachricht = None;
        }
        match self.update.lage() {
            Update::Bereit(v) => self.aktualisieren(ui, &format!("Auf {v} aktualisieren")),
            Update::Hinweis(v) => {
                ui.hyperlink_to(format!("Version {v} ist da"), update::SEITE);
            }
            _ => (),
        }
    }

    fn geraete(&mut self, ui: &mut Ui) {
        let liste = self.motor.g.geraete.lock().unwrap().clone();
        let lage = self.motor.g.lage.lock().unwrap().clone();
        let hinweis = self.motor.g.hinweis.lock().unwrap().clone();
        let alt = self.motor.wunsch();
        let mut w = alt.clone();
        karte(ui, |ui| {
            ui.columns(3, |s| {
                wahl(&mut s[0], "Mikrofon", &mut w.ein, &liste.ein, |g| !g.virtuell, &lage[0]);
                wahl(&mut s[1], "Ausgabe an Discord", &mut w.aus, &liste.aus, |g| g.virtuell, &lage[1]);
                wahl(&mut s[2], "Mithören auf", &mut w.mithoer_geraet, &liste.aus, |g| !g.virtuell, &lage[2]);
            });
            ui.horizontal(|ui| {
                self.discord_hinweis(ui, &w, &liste, hinweis);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.checkbox(&mut w.mithoeren, "Mich selbst hören").on_hover_text("Am besten mit Kopfhörern, sonst pfeift es.");
                });
            });
        });
        if w != alt {
            self.motor.wuenschen(w);
        }
    }

    fn discord_hinweis(&self, ui: &mut Ui, w: &Wunsch, l: &Liste, hinweis: Option<String>) {
        if let Some(h) = hinweis {
            ui.label(RichText::new(h).color(ROT));
            return;
        }
        let ziel = l.aus.iter().find(|g| Some(&g.id) == w.aus.as_ref());
        if let Some(m) = ziel.and_then(|g| g.gegenstueck.as_ref()) {
            ui.label(RichText::new("In Discord unter „Sprache & Video“ als Eingabegerät wählen:").color(LEISE));
            ui.label(RichText::new(m).color(AKZENT).strong());
        } else if !l.aus.is_empty() {
            ui.label(RichText::new("Kein virtuelles Mikrofon gefunden. Installiere dafür das kostenlose VB-CABLE von").color(GELB));
            ui.hyperlink_to("vb-audio.com/Cable", "https://vb-audio.com/Cable/");
        }
    }

    fn pegel(&mut self, ui: &mut Ui) {
        karte(ui, |ui| {
            balken(ui, "Eingang", &self.ein, true);
            balken(ui, "Ausgang", &self.aus, false);
            let tipp = match self.ein.halten {
                p if p > -3.0 => ("Zu laut: Eingangspegel verringern", ROT),
                p if p < -30.0 => ("Sprich normal: Der Eingang soll im hellen Bereich ausschlagen", LEISE),
                p if p < -20.0 => ("Etwas leise: Eingangspegel anheben", GELB),
                _ => ("Guter Pegel", AKZENT),
            };
            ui.label(RichText::new(tipp.0).size(12.0).color(tipp.1));
        });
    }

    fn equalizer(&mut self, ui: &mut Ui) {
        karte(ui, |ui| {
            ui.horizontal(|ui| {
                schalter(ui, &mut self.regler.eq_an, "Equalizer");
                ui.label(RichText::new("Punkte ziehen, Mausrad für die Breite, Doppelklick setzt auf 0 dB").size(12.0).color(LEISE));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled(self.regler.tiefschnitt_an, DragValue::new(&mut self.regler.tiefschnitt_hz).range(30.0..=250.0).speed(0.5).max_decimals(0).suffix(" Hz"));
                    ui.checkbox(&mut self.regler.tiefschnitt_an, "Tiefschnitt").on_hover_text("Entfernt Trittschall, Brummen und Tischstöße");
                });
            });
            self.kurve(ui);
            ui.columns(BAENDER, |s| {
                for (i, ui) in s.iter_mut().enumerate() {
                    let b = &mut self.regler.baender[i];
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(BANDNAMEN[i]).color(BANDFARBEN[i]).strong());
                        let tempo = b.hz * 0.01;
                        ui.add(DragValue::new(&mut b.hz).range(30.0..=16000.0).speed(tempo).max_decimals(0).suffix(" Hz"));
                        ui.add(DragValue::new(&mut b.db).range(-DB_MAX..=DB_MAX).speed(0.1).fixed_decimals(1).suffix(" dB"));
                    });
                }
            });
        });
    }

    fn kurve(&mut self, ui: &mut Ui) {
        let (r, antwort) = ui.allocate_exact_size(vec2(ui.available_width(), 170.0), Sense::click_and_drag());
        let p = ui.painter_at(r);
        p.rect_filled(r, 6, Color32::from_rgb(16, 18, 23));
        let x = |hz: f32| r.left() + (hz / F_MIN).ln() / (F_MAX / F_MIN).ln() * r.width();
        let hz = |x: f32| F_MIN * ((x - r.left()) / r.width() * (F_MAX / F_MIN).ln()).exp();
        let y = |db: f32| r.center().y - db / (DB_MAX + 2.0) * r.height() / 2.0;
        let db = |y: f32| (r.center().y - y) / (r.height() / 2.0) * (DB_MAX + 2.0);
        let klein = FontId::proportional(10.0);

        for (f, t) in [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1000.0, "1k"), (2000.0, "2k"), (5000.0, "5k"), (10000.0, "10k")] {
            p.vline(x(f), r.y_range(), Stroke::new(1.0, Color32::from_rgb(32, 36, 45)));
            p.text(pos2(x(f) + 3.0, r.bottom() - 2.0), Align2::LEFT_BOTTOM, t, klein.clone(), LEISE);
        }
        for d in [-12.0, -6.0, 0.0, 6.0, 12.0] {
            p.hline(r.x_range(), y(d), Stroke::new(1.0, if d == 0.0 { RAND } else { Color32::from_rgb(32, 36, 45) }));
            p.text(pos2(r.left() + 3.0, y(d)), Align2::LEFT_BOTTOM, format!("{d:+.0}"), klein.clone(), LEISE);
        }

        // Spektrum der bearbeiteten Stimme
        let rate = RATE as f32;
        self.spektrum_rechnen();
        let mut vor = None;
        for i in 0..(r.width() / 3.0) as usize {
            let px = r.left() + i as f32 * 3.0;
            let (a, b) = (hz(px) / rate * ANALYSE as f32, hz(px + 3.0) / rate * ANALYSE as f32);
            let (a, b) = (a as usize, (b as usize).max(a as usize + 1));
            let s = self.spektrum.get(a..b.min(ANALYSE / 2)).unwrap_or(&[]).iter().fold(-100f32, |m, v| m.max(*v));
            // Höhere Frequenzen sind bei Sprache leiser; zur Lesbarkeit um 3 dB/Oktave anheben
            let s = s + 3.0 * (hz(px) / 1000.0).log2();
            let h = ((s + 80.0) / 65.0).clamp(0.0, 1.0) * r.height();
            let q = pos2(px, r.bottom() - h);
            if let Some(v) = vor {
                p.add(Shape::convex_polygon(vec![v, q, pos2(px, r.bottom()), pos2(px - 3.0, r.bottom())], AKZENT.gamma_multiply(0.13), Stroke::NONE));
            }
            vor = Some(q);
        }

        // Punkte bedienen
        let punkt = |b: &crate::dsp::Band| pos2(x(b.hz), y(b.db));
        let nah = |m: Pos2, r: &Regler| {
            (0..BAENDER)
                .map(|i| (i, punkt(&r.baender[i]).distance(m)))
                .filter(|(_, d)| *d < 22.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        };
        if antwort.drag_started() {
            self.gezogen = ui.input(|i| i.pointer.press_origin()).and_then(|m| nah(m, &self.regler));
        }
        let ueber = self.gezogen.or_else(|| antwort.hover_pos().and_then(|m| nah(m, &self.regler)));
        if let (Some(i), Some(m)) = (self.gezogen, antwort.interact_pointer_pos()) {
            let b = &mut self.regler.baender[i];
            b.hz = hz(m.x).clamp(30.0, 16000.0);
            b.db = (db(m.y).clamp(-DB_MAX, DB_MAX) * 10.0).round() / 10.0;
        }
        if antwort.drag_stopped() {
            self.gezogen = None;
        }
        if let Some(i) = ueber {
            ui.set_cursor_icon(CursorIcon::Grab);
            let b = &mut self.regler.baender[i];
            if antwort.double_clicked() {
                b.db = 0.0;
            }
            // Mausrad hier verbrauchen, damit nicht gleichzeitig die Seite scrollt
            let rad = ui.input_mut(|e| std::mem::take(&mut e.smooth_scroll_delta).y);
            if rad != 0.0 && (i == 1 || i == 2) {
                b.q = (b.q * (rad * 0.004).exp()).clamp(0.3, 6.0);
            }
        }

        // Gesamtkurve
        let k = filter(&self.regler, rate);
        let kurve: Vec<Pos2> = (0..=(r.width() / 2.0) as usize)
            .map(|i| {
                let px = r.left() + i as f32 * 2.0;
                let f = hz(px).min(rate * 0.49);
                pos2(px, y(k.iter().map(|k| k.antwort_db(f, rate)).sum::<f32>()))
            })
            .collect();
        let aktiv = !self.regler.original;
        p.line(kurve, Stroke::new(2.5, if aktiv { AKZENT } else { LEISE.gamma_multiply(0.5) }));
        for i in 0..BAENDER {
            let m = punkt(&self.regler.baender[i]);
            let farbe = if self.regler.eq_an && aktiv { BANDFARBEN[i] } else { LEISE };
            p.circle_filled(m, if ueber == Some(i) { 9.0 } else { 7.0 }, farbe);
            p.text(m, Align2::CENTER_CENTER, i + 1, FontId::proportional(10.0), GRUND);
        }
    }

    fn spektrum_rechnen(&mut self) {
        let g = &self.motor.g;
        let pos = g.analyse_pos.load(Relaxed);
        let mut re: Vec<f32> = (0..ANALYSE)
            .map(|i| {
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / ANALYSE as f32).cos();
                f32::from_bits(g.analyse[(pos + i) % ANALYSE].load(Relaxed)) * w
            })
            .collect();
        let mut im = vec![0.0; ANALYSE];
        fft(&mut re, &mut im);
        for (i, s) in self.spektrum.iter_mut().enumerate() {
            let db = faktor_zu_db(re[i].hypot(im[i]) * 4.0 / ANALYSE as f32).max(-100.0);
            *s = db.max(*s + (db - *s) * 0.2);
        }
    }

    fn karten(&mut self, ui: &mut Ui) {
        let r = &mut self.regler;
        let offen = self.motor.g.sperre_offen.load(Relaxed);
        let sprache = f32::from_bits(self.motor.g.sprache.load(Relaxed));
        let (zeile, _) = ui.allocate_exact_size(vec2(ui.available_width(), 162.0), Sense::hover());
        let rest = zeile.width() - 110.0 - 170.0 - 130.0 - 220.0 - 4.0 * 10.0;
        let mut links = zeile.left();
        {
            let mut block = |ui: &mut Ui, breite: f32, inhalt: &mut dyn FnMut(&mut Ui)| {
                let r = Rect::from_min_size(pos2(links, zeile.top()), vec2(breite, zeile.height()));
                links += breite + 10.0;
                ui.painter().rect(r, 8, KARTE, Stroke::new(1.0, RAND), StrokeKind::Inside);
                let mut k = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(12.0, 10.0))).layout(Layout::top_down(Align::Min)));
                k.spacing_mut().item_spacing.y = 5.0;
                inhalt(&mut k);
            };
            block(ui, 110.0, &mut |ui| {
                titel(ui, "Eingang");
                reihe(ui, 1, |ui| {
                    knopf(ui, &mut r.eingang_db, -20.0..=40.0, false, 0.0, "Pegel", " dB", 1);
                });
            });
            block(ui, 170.0, &mut |ui| {
                schalter(ui, &mut r.rausch_an, "Rauschfilter").on_hover_text("RNNoise: ein kleines neuronales Netz trennt deine Stimme von Lüfter, Tastatur und Straße. Kostet 20 ms Verzögerung.");
                reihe(ui, 2, |ui| {
                    knopf(ui, &mut r.rausch_staerke, 0.0..=100.0, false, 90.0, "Stärke", " %", 0);
                    knopf(ui, &mut r.rausch_pausen_db, 0.0..=40.0, false, 20.0, "Pausen", " dB", 0);
                });
                let (t, f) = if !r.rausch_an { ("aus", LEISE) } else if sprache >= 0.4 { ("Sprache erkannt", AKZENT) } else { ("keine Sprache", GELB) };
                ui.vertical_centered(|ui| ui.label(RichText::new(t).size(12.0).color(f)));
            });
            block(ui, 130.0, &mut |ui| {
                schalter(ui, &mut r.sperre_an, "Rauschsperre").on_hover_text("Macht alles leise, was unter der Schwelle liegt, etwa Atmen oder Stimmen im Nebenraum");
                reihe(ui, 1, |ui| {
                    knopf(ui, &mut r.sperre_db, -80.0..=-20.0, false, -52.0, "Schwelle", " dB", 0);
                });
                let (t, f) = if !r.sperre_an { ("aus", LEISE) } else if offen { ("offen", AKZENT) } else { ("gesperrt", GELB) };
                ui.vertical_centered(|ui| ui.label(RichText::new(t).size(12.0).color(f)));
            });
            block(ui, rest, &mut |ui| {
                schalter(ui, &mut r.komp_an, "Kompressor").on_hover_text("Gleicht laute und leise Stellen an; die Stimme klingt dichter und näher");
                reihe(ui, 5, |ui| {
                    knopf(ui, &mut r.komp_db, -60.0..=0.0, false, -24.0, "Schwelle", " dB", 0);
                    knopf(ui, &mut r.komp_verhaeltnis, 1.0..=20.0, true, 3.0, "Verhältnis", ":1", 1);
                    knopf(ui, &mut r.komp_attack_ms, 0.5..=100.0, true, 8.0, "Ansprechen", " ms", 1);
                    knopf(ui, &mut r.komp_release_ms, 20.0..=1000.0, true, 150.0, "Loslassen", " ms", 0);
                    knopf(ui, &mut r.komp_ausgleich_db, 0.0..=24.0, false, 6.0, "Aufholen", " dB", 1);
                });
                absenkung(ui, if r.komp_an { self.komp } else { 0.0 }, 20.0);
            });
            block(ui, 220.0, &mut |ui| {
                titel(ui, "Ausgang und Limiter");
                reihe(ui, 2, |ui| {
                    knopf(ui, &mut r.ausgang_db, -20.0..=20.0, false, 0.0, "Lautstärke", " dB", 1);
                    knopf(ui, &mut r.limit_db, -18.0..=-0.5, false, -1.0, "Grenze", " dB", 1);
                });
                absenkung(ui, self.limit, 12.0);
            });
        }
    }

    fn testaufnahme(&mut self, ui: &mut Ui) {
        let (modus, laenge, stelle) = self.motor.aufnahme();
        let laeuft = self.motor.g.lage.lock().unwrap()[0] == Lage::Laeuft;
        karte(ui, |ui| {
            ui.horizontal(|ui| {
                titel(ui, "Testaufnahme");
                ui.add_space(6.0);
                match modus {
                    Modus::Nimmt => {
                        if ui.button(RichText::new("Stopp").color(ROT)).clicked() {
                            self.motor.anhalten();
                        }
                    }
                    _ => {
                        if ui.add_enabled(laeuft, Button::new(RichText::new("Aufnehmen").color(ROT))).clicked() {
                            self.meldung = None;
                            self.motor.aufnehmen();
                        }
                    }
                }
                match modus {
                    Modus::Spielt => {
                        if ui.button("Anhalten").clicked() {
                            self.motor.anhalten();
                        }
                    }
                    _ => {
                        if ui.add_enabled(modus == Modus::Bereit, Button::new("Anhören")).clicked() {
                            self.motor.abspielen();
                        }
                    }
                }
                if ui.add_enabled(matches!(modus, Modus::Bereit | Modus::Spielt), Button::new("Speichern")).clicked() {
                    let roh = self.motor.aufnahme_daten();
                    let ziel = daten::ordner().join("Aufnahmen");
                    self.meldung = Some(match daten::aufnahme_sichern(&ziel, &roh, self.regler) {
                        Ok(n) => (format!("Aufnahme {n} gespeichert in {}", ziel.display()), false),
                        Err(e) => (format!("Speichern fehlgeschlagen: {e}"), true),
                    });
                }
                let voll = AUFNAHME_SEKUNDEN as f32;
                let (anteil, text) = match modus {
                    Modus::Leer => (0.0, "Nimm dich kurz auf und dreh dann beim Anhören an den Reglern.".to_string()),
                    Modus::Nimmt => (laenge / voll, format!("{laenge:.0} von höchstens {voll:.0} s")),
                    Modus::Bereit => (0.0, format!("{laenge:.1} s aufgenommen")),
                    Modus::Spielt => (stelle / laenge.max(0.1), "Läuft in Schleife. Discord hört das nicht.".to_string()),
                };
                if matches!(modus, Modus::Nimmt | Modus::Spielt) {
                    let farbe = if modus == Modus::Nimmt { ROT } else { AKZENT };
                    ui.add(ProgressBar::new(anteil).desired_width(140.0).desired_height(8.0).fill(farbe));
                }
                ui.label(RichText::new(text).color(LEISE));
            });
            if let Some((t, schlimm)) = &self.meldung {
                ui.label(RichText::new(t).size(12.0).color(if *schlimm { ROT } else { AKZENT }));
            }
        });
    }
}

// ---------- Bausteine ----------

fn stil(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.override_text_color = Some(TEXT);
        v.panel_fill = GRUND;
        v.window_fill = KARTE;
        v.extreme_bg_color = Color32::from_rgb(16, 18, 23);
        v.selection.bg_fill = Color32::from_rgb(32, 92, 84);
        v.selection.stroke = Stroke::new(1.0, AKZENT);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(5);
        }
        v.widgets.inactive.weak_bg_fill = KNOPF;
        v.widgets.inactive.bg_fill = KNOPF;
        s.spacing.button_padding = vec2(9.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        for (_, f) in s.text_styles.iter_mut() {
            f.size = f.size.max(13.5);
        }
    });
}

fn karte(ui: &mut Ui, inhalt: impl FnOnce(&mut Ui)) {
    Frame::new().fill(KARTE).stroke(Stroke::new(1.0, RAND)).corner_radius(8).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 7.0;
        inhalt(ui);
    });
}

fn titel(ui: &mut Ui, t: &str) {
    ui.horizontal(|ui| ui.add(Label::new(RichText::new(t).strong()).extend()));
}

fn schalter(ui: &mut Ui, an: &mut bool, t: &str) -> Response {
    ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
    ui.checkbox(an, RichText::new(t).strong())
}

fn reihe(ui: &mut Ui, n: usize, inhalt: impl FnOnce(&mut Ui)) {
    let breite = ui.available_width() / n as f32;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().interact_size.x = breite - 8.0;
        inhalt(ui);
    });
}

/// Drehregler: ziehen oder Mausrad, Doppelklick setzt zurück. Der Wert darunter lässt sich eintippen.
#[allow(clippy::too_many_arguments)]
fn knopf(ui: &mut Ui, wert: &mut f32, bereich: std::ops::RangeInclusive<f32>, log: bool, vorgabe: f32, name: &str, einheit: &str, stellen: usize) {
    let (min, max) = (*bereich.start(), *bereich.end());
    let zu = |v: f32| if log { (v / min).ln() / (max / min).ln() } else { (v - min) / (max - min) };
    let von = |t: f32| if log { min * (max / min).powf(t) } else { min + (max - min) * t };
    let breite = ui.spacing().interact_size.x + 8.0;
    ui.allocate_ui_with_layout(vec2(breite, 92.0), Layout::top_down(Align::Center), |ui| {
        ui.set_width(breite);
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.label(RichText::new(name).size(12.0).color(LEISE));
        let (r, a) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::click_and_drag());
        let mut t = zu(*wert).clamp(0.0, 1.0);
        let mut neu = t;
        if a.dragged() {
            let fein = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
            let d = a.drag_delta();
            neu += (d.x - d.y) * 0.006 * fein;
        }
        if a.hovered() {
            neu += ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta).y) * 0.0008;
            ui.set_cursor_icon(CursorIcon::ResizeVertical);
        }
        if neu != t {
            t = neu.clamp(0.0, 1.0);
            *wert = von(t);
        }
        if a.double_clicked() {
            *wert = vorgabe;
            t = zu(vorgabe);
        }
        let p = ui.painter();
        let (m, rad) = (r.center(), 20.0);
        let winkel = |t: f32| (135.0 + 270.0 * t).to_radians();
        let bogen = |a: f32, b: f32| -> Vec<Pos2> { (0..=32).map(|i| m + rad * Vec2::angled(winkel(a + (b - a) * i as f32 / 32.0))).collect() };
        p.line(bogen(0.0, 1.0), Stroke::new(4.0, Color32::from_rgb(50, 57, 70)));
        // Regler mit Nullpunkt füllen von dort aus, alle anderen von links
        let nullpunkt = if !log && min < 0.0 && max > 0.0 { zu(0.0) } else { 0.0 };
        p.line(bogen(nullpunkt, t), Stroke::new(4.0, AKZENT));
        p.circle_filled(m, 14.0, if a.hovered() || a.dragged() { Color32::from_rgb(66, 74, 90) } else { Color32::from_rgb(54, 61, 75) });
        let v = Vec2::angled(winkel(t));
        p.line_segment([m + v * 5.0, m + v * 12.0], Stroke::new(2.5, TEXT));
        let schritt = if log { *wert * 0.01 } else { (max - min) * 0.004 };
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.x = 60.0;
            ui.add(DragValue::new(wert).range(bereich).speed(schritt).fixed_decimals(stellen).suffix(einheit));
        });
    });
}

fn wahl(ui: &mut Ui, name: &str, wert: &mut Option<String>, liste: &[Geraet], passt: impl Fn(&Geraet) -> bool, lage: &Lage) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).strong());
        let (farbe, tipp) = match lage {
            Lage::Aus => (Color32::from_rgb(90, 98, 114), "aus"),
            Lage::Laeuft => (AKZENT, "läuft"),
            Lage::Fehler(_) => (ROT, "Fehler"),
        };
        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 4.0, farbe);
        ui.label(RichText::new(tipp).size(12.0).color(farbe));
    });
    let jetzt = match wert.as_ref() {
        None => "nichts ausgewählt",
        Some(id) => liste.iter().find(|g| &g.id == id).map_or("nicht angeschlossen", |g| &g.name),
    };
    ComboBox::from_id_salt(name).width(ui.available_width() - 8.0).truncate().selected_text(jetzt).show_ui(ui, |ui| {
        for g in liste.iter().filter(|g| passt(g)) {
            ui.selectable_value(wert, Some(g.id.clone()), &g.name);
        }
    });
    if let Lage::Fehler(e) = lage {
        ui.label(RichText::new(e).size(12.0).color(ROT));
    }
}

fn balken(ui: &mut Ui, name: &str, p: &Pegel, zielbereich: bool) {
    ui.horizontal(|ui| {
        let (n, _) = ui.allocate_exact_size(vec2(60.0, 16.0), Sense::hover());
        ui.painter().text(n.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(12.5), LEISE);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 62.0, 12.0), Sense::hover());
        let x = |db: f32| r.left() + ((db + 60.0) / 60.0).clamp(0.0, 1.0) * r.width();
        let m = ui.painter_at(r);
        m.rect_filled(r, 3, Color32::from_rgb(16, 18, 23));
        if zielbereich {
            m.rect_filled(Rect::from_x_y_ranges(x(-20.0)..=x(-6.0), r.y_range()), 0, Color32::from_rgb(34, 52, 52));
        }
        for (a, b, f) in [(-60.0, -12.0, AKZENT), (-12.0, -3.0, GELB), (-3.0, 0.0, ROT)] {
            if p.wert > a {
                m.rect_filled(Rect::from_x_y_ranges(x(a)..=x(p.wert.min(b)), r.y_range()), 3, f);
            }
        }
        if p.halten > -59.0 {
            m.vline(x(p.halten) - 1.0, r.y_range(), Stroke::new(2.0, TEXT));
        }
        let t = if p.halten > -60.0 { format!("{:.0} dB", p.halten) } else { "still".into() };
        ui.label(RichText::new(t).size(12.5).color(LEISE));
    });
}

/// Zeigt, wie stark gerade abgesenkt wird
fn absenkung(ui: &mut Ui, db: f32, voll: f32) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2((ui.available_width() - 64.0).max(20.0), 8.0), Sense::hover());
        ui.painter().rect_filled(r, 3, Color32::from_rgb(16, 18, 23));
        if db > 0.1 {
            let b = r.width() * (db / voll).min(1.0);
            ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(b, r.height())), 3, GELB);
        }
        ui.label(RichText::new(if db > 0.1 { format!("−{db:.1} dB") } else { "0 dB".into() }).size(12.0).color(LEISE));
    });
}

/// Schnelle Fourier-Transformation (Länge ist eine Zweierpotenz)
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut l = 2;
    while l <= n {
        let w = -std::f32::consts::TAU / l as f32;
        for k in 0..l / 2 {
            let (s, c) = (w * k as f32).sin_cos();
            for a in (k..n).step_by(l) {
                let b = a + l / 2;
                let (x, y) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                re[a] += x;
                im[a] += y;
            }
        }
        l *= 2;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fft_findet_den_ton() {
        let n = 4096;
        let mut re: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * 100.0 * i as f32 / n as f32).cos()).collect();
        let mut im = vec![0.0; n];
        super::fft(&mut re, &mut im);
        let b: Vec<f32> = (0..n / 2).map(|i| re[i].hypot(im[i])).collect();
        assert!((b[100] - n as f32 / 2.0).abs() < 1.0);
        assert!(b.iter().enumerate().all(|(i, x)| i == 100 || *x < 1.0));
    }
}
