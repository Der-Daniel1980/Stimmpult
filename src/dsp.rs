//! Klangbearbeitung: Eingangspegel → Rauschfilter → Tiefschnitt → Rauschsperre → Equalizer → Kompressor → Ausgangspegel → Limiter.
//! Alles arbeitet mono und ohne Speicheranforderung, damit es im Audio-Thread laufen darf.

use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

pub const BAENDER: usize = 4;

/// Die ganze Bearbeitung läuft mit dieser Abtastrate, weil RNNoise nur sie kennt.
pub const RATE: u32 = 48000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    pub hz: f32,
    pub db: f32,
    pub q: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Regler {
    pub eingang_db: f32,
    pub tiefschnitt_an: bool,
    pub tiefschnitt_hz: f32,
    pub rausch_an: bool,
    /// Anteil des gefilterten Signals in Prozent
    pub rausch_staerke: f32,
    /// Zusätzliche Absenkung, solange niemand spricht
    pub rausch_pausen_db: f32,
    pub sperre_an: bool,
    pub sperre_db: f32,
    pub eq_an: bool,
    /// Band 0 = Tiefen (Kuhschwanz), 1 und 2 = Glocken, 3 = Höhen (Kuhschwanz)
    pub baender: [Band; BAENDER],
    pub komp_an: bool,
    pub komp_db: f32,
    pub komp_verhaeltnis: f32,
    pub komp_attack_ms: f32,
    pub komp_release_ms: f32,
    pub komp_ausgleich_db: f32,
    pub ausgang_db: f32,
    /// Grenze des Limiters
    pub limit_db: f32,
    /// Vergleich: unbearbeitetes Signal ausgeben
    #[serde(skip)]
    pub original: bool,
}

impl Default for Regler {
    fn default() -> Self {
        VORLAGEN[1].1
    }
}

const fn band(hz: f32, db: f32, q: f32) -> Band {
    Band { hz, db, q }
}

pub const VORLAGEN: [(&str, Regler); 4] = [
    (
        "Neutral",
        Regler {
            eingang_db: 0.0,
            tiefschnitt_an: false,
            tiefschnitt_hz: 80.0,
            rausch_an: false,
            rausch_staerke: 90.0,
            rausch_pausen_db: 20.0,
            sperre_an: false,
            sperre_db: -50.0,
            eq_an: true,
            baender: [band(150.0, 0.0, 0.7), band(350.0, 0.0, 1.0), band(3500.0, 0.0, 0.9), band(9000.0, 0.0, 0.7)],
            komp_an: false,
            komp_db: -22.0,
            komp_verhaeltnis: 3.0,
            komp_attack_ms: 8.0,
            komp_release_ms: 150.0,
            komp_ausgleich_db: 0.0,
            ausgang_db: 0.0,
            limit_db: -1.0,
            original: false,
        },
    ),
    (
        "Klar (Discord)",
        Regler {
            eingang_db: 0.0,
            tiefschnitt_an: true,
            tiefschnitt_hz: 85.0,
            rausch_an: true,
            rausch_staerke: 90.0,
            rausch_pausen_db: 20.0,
            sperre_an: true,
            sperre_db: -52.0,
            eq_an: true,
            baender: [band(160.0, 0.0, 0.7), band(350.0, -3.0, 1.0), band(3500.0, 3.0, 0.9), band(9000.0, 2.0, 0.7)],
            komp_an: true,
            komp_db: -24.0,
            komp_verhaeltnis: 3.0,
            komp_attack_ms: 8.0,
            komp_release_ms: 150.0,
            komp_ausgleich_db: 6.0,
            ausgang_db: 0.0,
            limit_db: -1.0,
            original: false,
        },
    ),
    (
        "Warm (Radio)",
        Regler {
            eingang_db: 0.0,
            tiefschnitt_an: true,
            tiefschnitt_hz: 60.0,
            rausch_an: true,
            rausch_staerke: 90.0,
            rausch_pausen_db: 20.0,
            sperre_an: true,
            sperre_db: -52.0,
            eq_an: true,
            baender: [band(140.0, 3.5, 0.7), band(420.0, -3.5, 1.0), band(3000.0, 2.5, 0.8), band(9000.0, 2.0, 0.7)],
            komp_an: true,
            komp_db: -28.0,
            komp_verhaeltnis: 4.0,
            komp_attack_ms: 5.0,
            komp_release_ms: 120.0,
            komp_ausgleich_db: 9.0,
            ausgang_db: 0.0,
            limit_db: -1.0,
            original: false,
        },
    ),
    (
        "Sanft",
        Regler {
            eingang_db: 0.0,
            tiefschnitt_an: true,
            tiefschnitt_hz: 75.0,
            rausch_an: true,
            rausch_staerke: 90.0,
            rausch_pausen_db: 20.0,
            sperre_an: false,
            sperre_db: -55.0,
            eq_an: true,
            baender: [band(160.0, 1.0, 0.7), band(350.0, -1.5, 1.0), band(3500.0, 1.5, 0.8), band(9000.0, 1.0, 0.7)],
            komp_an: true,
            komp_db: -22.0,
            komp_verhaeltnis: 2.0,
            komp_attack_ms: 15.0,
            komp_release_ms: 220.0,
            komp_ausgleich_db: 3.0,
            ausgang_db: 0.0,
            limit_db: -1.0,
            original: false,
        },
    ),
];

pub fn db_zu_faktor(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn faktor_zu_db(f: f32) -> f32 {
    20.0 * f.max(1e-6).log10()
}

// ---------- Filter ----------

#[derive(Clone, Copy, Debug)]
pub struct Koeff {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Koeff {
    pub const DURCHGANG: Koeff = Koeff { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    fn winkel(hz: f32, rate: f32) -> (f64, f64) {
        let w = 2.0 * PI * (hz.clamp(10.0, rate * 0.45) as f64) / rate as f64;
        (w.sin(), w.cos())
    }

    fn norm(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Koeff {
        Koeff { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
    }

    pub fn hochpass(hz: f32, q: f64, rate: f32) -> Koeff {
        let (s, c) = Self::winkel(hz, rate);
        let al = s / (2.0 * q);
        Self::norm((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al)
    }

    pub fn glocke(b: Band, rate: f32) -> Koeff {
        let (s, c) = Self::winkel(b.hz, rate);
        let a = 10f64.powf(b.db as f64 / 40.0);
        let al = s / (2.0 * b.q.clamp(0.1, 20.0) as f64);
        Self::norm(1.0 + al * a, -2.0 * c, 1.0 - al * a, 1.0 + al / a, -2.0 * c, 1.0 - al / a)
    }

    pub fn kuhschwanz(b: Band, hoehen: bool, rate: f32) -> Koeff {
        let (s, c) = Self::winkel(b.hz, rate);
        let a = 10f64.powf(b.db as f64 / 40.0);
        let al = s / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let w = 2.0 * a.sqrt() * al;
        // Höhen und Tiefen unterscheiden sich nur im Vorzeichen des Kosinus-Anteils.
        let v = if hoehen { -1.0 } else { 1.0 };
        let c = c * v;
        let k = Self::norm(
            a * ((a + 1.0) - (a - 1.0) * c + w),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - w),
            (a + 1.0) + (a - 1.0) * c + w,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - w,
        );
        Koeff { b1: k.b1 * v, a1: k.a1 * v, ..k }
    }

    /// Verstärkung in dB bei einer Frequenz (für die Kurve in der Oberfläche)
    pub fn antwort_db(&self, hz: f32, rate: f32) -> f32 {
        let w = 2.0 * PI * hz as f64 / rate as f64;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let zr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let zi = self.b1 * s1 + self.b2 * s2;
        let nr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let ni = self.a1 * s1 + self.a2 * s2;
        (10.0 * ((zr * zr + zi * zi) / (nr * nr + ni * ni)).max(1e-12).log10()) as f32
    }
}

/// Alle Filter des Equalizers: zwei Hochpass-Stufen (zusammen 24 dB/Oktave) und vier Bänder.
pub fn filter(r: &Regler, rate: f32) -> [Koeff; 2 + BAENDER] {
    let mut f = [Koeff::DURCHGANG; 2 + BAENDER];
    if r.tiefschnitt_an {
        f[0] = Koeff::hochpass(r.tiefschnitt_hz, 0.541_196_1, rate);
        f[1] = Koeff::hochpass(r.tiefschnitt_hz, 1.306_563, rate);
    }
    if r.eq_an {
        f[2] = Koeff::kuhschwanz(r.baender[0], false, rate);
        f[3] = Koeff::glocke(r.baender[1], rate);
        f[4] = Koeff::glocke(r.baender[2], rate);
        f[5] = Koeff::kuhschwanz(r.baender[3], true, rate);
    }
    f
}

#[derive(Clone, Copy, Default)]
struct Zustand {
    z1: f64,
    z2: f64,
}

impl Zustand {
    #[inline]
    fn schritt(&mut self, k: &Koeff, x: f64) -> f64 {
        let y = k.b0 * x + self.z1;
        self.z1 = null(k.b1 * x - k.a1 * y + self.z2);
        self.z2 = null(k.b2 * x - k.a2 * y);
        y
    }
}

/// Verschwindend kleine Werte auf null setzen; sie würden den Prozessor bei Stille ausbremsen.
#[inline]
fn null(x: f64) -> f64 {
    if x.abs() < 1e-25 { 0.0 } else { x }
}

/// Glättungsfaktor pro Schritt für eine Zeitkonstante
fn alpha(ms: f32, rate: f32) -> f32 {
    (-1.0 / (ms.max(0.01) * 0.001 * rate)).exp()
}

// ---------- Rauschfilter ----------

/// RNNoise: ein kleines neuronales Netz trennt Sprache von Geräuschen, auch während man spricht.
/// Arbeitet in Stücken von 10 ms und verzögert dadurch um insgesamt 20 ms.
struct Rauschfilter {
    netz: Box<DenoiseState<'static>>,
    ein: [f32; Rauschfilter::STUECK],
    aus: [f32; Rauschfilter::STUECK],
    /// Eingang, passend zum Ergebnis verzögert, für die einstellbare Stärke
    trocken: [f32; Rauschfilter::VERZUG],
    pos: usize,
    trocken_pos: usize,
    /// Überblendung beim Ein- und Ausschalten
    blende: f32,
    anlauf: usize,
    sprache: f32,
    /// So lange bleibt die Pausenabsenkung nach dem letzten Wort noch offen
    halten: usize,
    pause: f32,
    auf: f32,
    zu: f32,
}

impl Rauschfilter {
    const STUECK: usize = DenoiseState::FRAME_SIZE;
    const VERZUG: usize = 2 * Self::STUECK;
    /// RNNoise rechnet im Zahlenbereich von 16-Bit-Ton
    const SKALA: f32 = 32768.0;
    /// Ab dieser Sicherheit gilt es als Sprache. Gemessen: Geräusche höchstens 0,27, Sprache meist 1,0
    const SPRACHE_AB: f32 = 0.4;
    const HALTEN: usize = RATE as usize * 3 / 10;

    fn neu(an: bool) -> Rauschfilter {
        Rauschfilter {
            netz: DenoiseState::new(),
            ein: [0.0; Self::STUECK],
            aus: [0.0; Self::STUECK],
            trocken: [0.0; Self::VERZUG],
            pos: 0,
            trocken_pos: 0,
            blende: if an { 1.0 } else { 0.0 },
            anlauf: 0,
            sprache: 0.0,
            halten: 0,
            pause: 1.0,
            auf: 1.0 - alpha(2.0, RATE as f32),
            zu: 1.0 - alpha(60.0, RATE as f32),
        }
    }

    #[inline]
    fn schritt(&mut self, x: f32, an: bool, staerke: f32, pausen: f32) -> f32 {
        let alt = std::mem::replace(&mut self.trocken[self.trocken_pos], x);
        self.trocken_pos = (self.trocken_pos + 1) % Self::VERZUG;
        if !an && self.blende <= 0.0 {
            // Nach dem Einschalten braucht das Netz erst wieder zwei volle Stücke
            self.anlauf = Self::VERZUG;
            self.sprache = 0.0;
            self.pause = 1.0;
            self.halten = Self::HALTEN;
            return x;
        }
        let nass = self.aus[self.pos] / Self::SKALA;
        self.ein[self.pos] = x * Self::SKALA;
        self.pos += 1;
        if self.pos == Self::STUECK {
            self.pos = 0;
            self.sprache = self.netz.process_frame(&mut self.aus, &self.ein);
            if self.sprache >= Self::SPRACHE_AB {
                self.halten = Self::HALTEN;
            }
        }
        self.halten = self.halten.saturating_sub(1);
        let ziel = if self.halten > 0 { 1.0 } else { pausen };
        self.pause += (ziel - self.pause) * if ziel > self.pause { self.auf } else { self.zu };
        let gefiltert = (alt + (nass - alt) * staerke) * self.pause;
        if self.anlauf > 0 {
            self.anlauf -= 1;
        } else {
            let ziel = if an { 1.0 } else { 0.0 };
            self.blende += (ziel - self.blende).clamp(-1.0 / Self::STUECK as f32, 1.0 / Self::STUECK as f32);
        }
        x + (gefiltert - x) * self.blende
    }
}

// ---------- Rauschsperre ----------

struct Sperre {
    huelle: f32,
    offen: bool,
    halten: u32,
    faktor: f32,
}

impl Sperre {
    /// Geschlossen wird nur abgesenkt statt ganz stummgeschaltet, das klingt natürlicher.
    const ABSENKUNG: f32 = 0.0178; // -35 dB
    const HYSTERESE: f32 = 0.56; // -5 dB
}

// ---------- Limiter ----------

/// Limiter mit Vorausschau: Er senkt schon vor der Spitze ab und lässt nie mehr als die eingestellte Grenze durch.
struct Limiter {
    puffer: Vec<f32>,
    bedarf: Vec<f32>,
    glatt: Vec<f32>,
    pos: usize,
    huelle: f32,
    loslassen: f32,
}

impl Limiter {
    fn neu(rate: f32) -> Limiter {
        let n = (rate * 0.002) as usize;
        Limiter {
            puffer: vec![0.0; n],
            bedarf: vec![1.0; n],
            glatt: vec![1.0; n],
            pos: 0,
            huelle: 1.0,
            loslassen: 1.0 - alpha(80.0, rate),
        }
    }

    #[inline]
    fn schritt(&mut self, x: f32, grenze: f32) -> (f32, f32) {
        let p = self.pos;
        self.bedarf[p] = if x.abs() > grenze { grenze / x.abs() } else { 1.0 };
        let mut min = 1.0f32;
        for &b in &self.bedarf {
            min = min.min(b);
        }
        self.huelle = min.min(self.huelle + (1.0 - self.huelle) * self.loslassen);
        self.glatt[p] = self.huelle;
        let g = self.glatt.iter().sum::<f32>() / self.glatt.len() as f32;
        // Ältester Wert im Ring = um (n-1) Schritte verzögert
        self.puffer[p] = x;
        self.pos = (p + 1) % self.puffer.len();
        (self.puffer[self.pos] * g, g)
    }
}

// ---------- Kette ----------

#[derive(Clone, Copy, Debug, Default)]
pub struct Messung {
    pub ein: f32,
    pub aus: f32,
    /// Größte Absenkung des Kompressors in dB (positiv)
    pub komp_db: f32,
    pub limit_db: f32,
    /// Wie sicher der Rauschfilter gerade Sprache erkennt (0 bis 1)
    pub sprache: f32,
    pub sperre_offen: bool,
}

pub struct Kette {
    rate: f32,
    ziel: Regler,
    ist: Regler,
    koeff: [Koeff; 2 + BAENDER],
    zust: [Zustand; 2 + BAENDER],
    rausch: Rauschfilter,
    sperre: Sperre,
    komp_y1: f32,
    komp_yl: f32,
    limiter: Limiter,
    roh: Vec<f32>,
    roh_pos: usize,
    mix: f32,
    glaettung: f32,
}

const BLOCK: usize = 32;

impl Kette {
    pub fn neu(r: Regler) -> Kette {
        let rate = RATE as f32;
        let limiter = Limiter::neu(rate);
        Kette {
            rate,
            ziel: r,
            ist: r,
            koeff: filter(&r, rate),
            zust: Default::default(),
            sperre: Sperre { huelle: 0.0, offen: false, halten: 0, faktor: Sperre::ABSENKUNG },
            komp_y1: 0.0,
            komp_yl: 0.0,
            rausch: Rauschfilter::neu(r.rausch_an),
            roh: vec![0.0; limiter.puffer.len() + Rauschfilter::VERZUG],
            limiter,
            roh_pos: 0,
            mix: if r.original { 0.0 } else { 1.0 },
            glaettung: 1.0 - (-(BLOCK as f32) / (0.015 * rate)).exp(),
        }
    }

    pub fn einstellen(&mut self, r: Regler) {
        self.ziel = r;
    }

    /// Regler gleiten in wenigen Millisekunden zum neuen Wert, damit beim Drehen nichts knackst.
    fn nachfuehren(&mut self) {
        if self.ist == self.ziel {
            return;
        }
        let g = self.glaettung;
        let lin = |a: &mut f32, b: f32| *a = if (*a - b).abs() < 0.01 { b } else { *a + (b - *a) * g };
        let log = |a: &mut f32, b: f32| *a = if (*a / b - 1.0).abs() < 0.001 { b } else { *a * (b / *a).powf(g) };
        let z = self.ziel;
        let i = &mut self.ist;
        lin(&mut i.eingang_db, z.eingang_db);
        lin(&mut i.rausch_staerke, z.rausch_staerke);
        lin(&mut i.rausch_pausen_db, z.rausch_pausen_db);
        lin(&mut i.sperre_db, z.sperre_db);
        lin(&mut i.komp_db, z.komp_db);
        lin(&mut i.komp_verhaeltnis, z.komp_verhaeltnis);
        lin(&mut i.komp_attack_ms, z.komp_attack_ms);
        lin(&mut i.komp_release_ms, z.komp_release_ms);
        lin(&mut i.ausgang_db, z.ausgang_db);
        lin(&mut i.limit_db, z.limit_db);
        // Beim Ausschalten des Kompressors gleitet auch der Ausgleich weg
        lin(&mut i.komp_ausgleich_db, z.komp_ausgleich_db);
        log(&mut i.tiefschnitt_hz, z.tiefschnitt_hz);
        for (b, zb) in i.baender.iter_mut().zip(z.baender) {
            log(&mut b.hz, zb.hz);
            lin(&mut b.db, zb.db);
            log(&mut b.q, zb.q);
        }
        i.tiefschnitt_an = z.tiefschnitt_an;
        i.rausch_an = z.rausch_an;
        i.sperre_an = z.sperre_an;
        i.eq_an = z.eq_an;
        i.komp_an = z.komp_an;
        i.original = z.original;
        self.koeff = filter(&self.ist, self.rate);
    }

    pub fn verarbeiten(&mut self, daten: &mut [f32]) -> Messung {
        let mut m = Messung::default();
        for block in daten.chunks_mut(BLOCK) {
            self.nachfuehren();
            self.block(block, &mut m);
        }
        m.sperre_offen = self.sperre.offen || !self.ziel.sperre_an;
        m.sprache = self.rausch.sprache;
        m
    }

    fn block(&mut self, daten: &mut [f32], m: &mut Messung) {
        let r = self.ist;
        let rate = self.rate;
        let ein = db_zu_faktor(r.eingang_db);
        let staerke = (r.rausch_staerke / 100.0).clamp(0.0, 1.0);
        let pausen = db_zu_faktor(-r.rausch_pausen_db.max(0.0));
        let schwelle = db_zu_faktor(r.sperre_db);
        let huelle_ab = alpha(40.0, rate);
        let (auf, zu) = (1.0 - alpha(1.5, rate), 1.0 - alpha(90.0, rate));
        let halten = (0.18 * rate) as u32;
        let (aa, ar) = (alpha(r.komp_attack_ms, rate), alpha(r.komp_release_ms, rate));
        let steigung = 1.0 - 1.0 / r.komp_verhaeltnis.max(1.0);
        let ausgleich = if r.komp_an { r.komp_ausgleich_db } else { 0.0 } + r.ausgang_db;
        let grenze = db_zu_faktor(r.limit_db.min(0.0));
        let blende = 1.0 / (0.01 * rate);
        // So lang ist der bearbeitete Weg; das Original wird für den Vergleich gleich lang verzögert
        let verzug = self.limiter.puffer.len() - 1 + if r.rausch_an { Rauschfilter::VERZUG } else { 0 };
        let ring = self.roh.len();

        for s in daten.iter_mut() {
            let roh = if s.is_finite() { *s } else { 0.0 };
            let x = roh * ein;
            m.ein = m.ein.max(x.abs());

            let mut y = self.rausch.schritt(x, r.rausch_an, staerke, pausen) as f64;
            for i in 0..2 {
                y = self.zust[i].schritt(&self.koeff[i], y);
            }

            // Rauschsperre
            let g = &mut self.sperre;
            g.huelle = (y.abs() as f32).max(g.huelle * huelle_ab);
            if g.huelle > schwelle {
                g.offen = true;
                g.halten = halten;
            } else if g.huelle < schwelle * Sperre::HYSTERESE {
                if g.halten > 0 {
                    g.halten -= 1;
                } else {
                    g.offen = false;
                }
            }
            let ziel = if g.offen || !r.sperre_an { 1.0 } else { Sperre::ABSENKUNG };
            g.faktor += (ziel - g.faktor) * if ziel > g.faktor { auf } else { zu };
            y *= g.faktor as f64;

            for i in 2..2 + BAENDER {
                y = self.zust[i].schritt(&self.koeff[i], y);
            }

            // Kompressor: weiches Knie (6 dB), Absenkung in dB geglättet
            let pegel = faktor_zu_db(y.abs() as f32);
            let ueber = pegel - r.komp_db;
            let soll = if !r.komp_an || ueber <= -3.0 {
                0.0
            } else if ueber < 3.0 {
                steigung * (ueber + 3.0) * (ueber + 3.0) / 12.0
            } else {
                steigung * ueber
            };
            self.komp_y1 = soll.max(ar * self.komp_y1 + (1.0 - ar) * soll);
            self.komp_yl = aa * self.komp_yl + (1.0 - aa) * self.komp_y1;
            m.komp_db = m.komp_db.max(self.komp_yl);
            let nass = y as f32 * db_zu_faktor(ausgleich - self.komp_yl);

            let (nass, lg) = self.limiter.schritt(nass, grenze);
            m.limit_db = m.limit_db.max(-faktor_zu_db(lg));

            self.roh[self.roh_pos] = roh;
            let trocken = self.roh[(self.roh_pos + ring - verzug) % ring].clamp(-1.0, 1.0);
            self.roh_pos = (self.roh_pos + 1) % ring;
            let mz = if r.original { 0.0 } else { 1.0 };
            self.mix += (mz - self.mix).clamp(-blende, blende);
            *s = trocken + (nass - trocken) * self.mix;
            m.aus = m.aus.max(s.abs());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sinus(hz: f32, db: f32, sek: f32) -> Vec<f32> {
        let a = db_zu_faktor(db);
        (0..(sek * RATE as f32) as usize)
            .map(|i| a * (2.0 * std::f64::consts::PI * hz as f64 * i as f64 / RATE as f64).sin() as f32)
            .collect()
    }

    fn neutral() -> Regler {
        VORLAGEN[0].1
    }

    /// Spitzenpegel der letzten 100 ms in dB
    fn lauf(r: Regler, hz: f32, db: f32) -> f32 {
        let mut d = sinus(hz, db, 1.5);
        Kette::neu(r).verarbeiten(&mut d);
        faktor_zu_db(d[d.len() - 4800..].iter().fold(0.0, |m, x| m.max(x.abs())))
    }

    fn nah(a: f32, b: f32, tol: f32) {
        assert!((a - b).abs() <= tol, "{a} statt {b}");
    }

    #[test]
    fn neutral_veraendert_nichts() {
        for hz in [60.0, 1000.0, 9000.0] {
            nah(lauf(neutral(), hz, -12.0), -12.0, 0.1);
        }
    }

    #[test]
    fn equalizer_trifft_die_eingestellten_werte() {
        let mut r = neutral();
        r.baender[1] = band(400.0, 6.0, 1.0);
        nah(lauf(r, 400.0, -20.0), -14.0, 0.1);
        nah(lauf(r, 7900.0, -20.0), -20.0, 0.2);
        let mut r = neutral();
        r.baender[0] = band(200.0, -8.0, 0.7);
        nah(lauf(r, 20.0, -20.0), -28.0, 0.3);
        nah(lauf(r, 5000.0, -20.0), -20.0, 0.1);
        let mut r = neutral();
        r.baender[3] = band(5000.0, 9.0, 0.7);
        nah(lauf(r, 18000.0, -20.0), -11.0, 0.4);
        nah(lauf(r, 200.0, -20.0), -20.0, 0.1);
    }

    #[test]
    fn angezeigte_kurve_entspricht_dem_klang() {
        let r = VORLAGEN[2].1;
        let mut nur_eq = r;
        nur_eq.komp_an = false;
        nur_eq.sperre_an = false;
        nur_eq.rausch_an = false;
        for hz in [50.0, 120.0, 420.0, 1000.0, 3000.0, 12000.0] {
            let kurve: f32 = filter(&r, RATE as f32).iter().map(|k| k.antwort_db(hz, RATE as f32)).sum();
            nah(lauf(nur_eq, hz, -30.0), -30.0 + kurve, 0.15);
        }
    }

    #[test]
    fn tiefschnitt_24_db_pro_oktave() {
        let mut r = neutral();
        r.tiefschnitt_an = true;
        r.tiefschnitt_hz = 100.0;
        nah(lauf(r, 100.0, -10.0), -13.0, 0.2);
        nah(lauf(r, 50.0, -10.0), -34.1, 0.6);
        nah(lauf(r, 1000.0, -10.0), -10.0, 0.1);
    }

    #[test]
    fn kompressor_kennlinie() {
        let mut r = neutral();
        r.komp_an = true;
        r.komp_db = -30.0;
        r.komp_verhaeltnis = 4.0;
        // 20 dB über der Schwelle → 5 dB darüber
        nah(lauf(r, 1000.0, -10.0), -25.0, 0.4);
        nah(lauf(r, 1000.0, -40.0), -40.0, 0.1);
        r.komp_ausgleich_db = 10.0;
        nah(lauf(r, 1000.0, -10.0), -15.0, 0.4);
    }

    #[test]
    fn rauschsperre_daempft_leises_und_laesst_sprache_durch() {
        let mut r = neutral();
        r.sperre_an = true;
        r.sperre_db = -45.0;
        nah(lauf(r, 1000.0, -60.0), -95.0, 1.0);
        nah(lauf(r, 1000.0, -30.0), -30.0, 0.1);
    }

    #[test]
    fn limiter_haelt_die_grenze_immer_ein() {
        for db in [-1.0, -9.0] {
            limiter_pruefen(db);
        }
    }

    fn limiter_pruefen(db: f32) {
        let mut r = neutral();
        r.limit_db = db;
        let grenze = db_zu_faktor(db);
        r.eingang_db = 24.0;
        let mut k = Kette::neu(r);
        // Rauschen mit harten Sprüngen aus der Stille
        let mut z = 12345u32;
        let mut d: Vec<f32> = (0..96000)
            .map(|i| {
                z = z.wrapping_mul(1664525).wrapping_add(1013904223);
                if (i / 3000) % 2 == 0 { 0.0 } else { (z as f32 / u32::MAX as f32) * 2.0 - 1.0 }
            })
            .collect();
        k.verarbeiten(&mut d);
        let spitze = d.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(spitze <= grenze + 0.0005, "Spitze {spitze}");
        assert!(spitze > grenze * 0.9);
    }

    #[test]
    fn original_ist_das_rohsignal() {
        let mut r = VORLAGEN[2].1;
        r.original = true;
        let ein = sinus(700.0, -9.0, 0.5);
        let mut d = ein.clone();
        Kette::neu(r).verarbeiten(&mut d);
        let v = 95 + 960; // Verzögerung von Limiter und Rauschfilter
        for i in 2000..20000 {
            nah(d[i], ein[i - v], 1e-6);
        }
    }

    #[test]
    fn reglerspruenge_knacksen_nicht_und_stille_bleibt_still() {
        let mut k = Kette::neu(neutral());
        let mut d = sinus(200.0, -12.0, 1.0);
        let (a, b) = d.split_at_mut(24000);
        k.verarbeiten(a);
        k.einstellen(VORLAGEN[2].1);
        k.verarbeiten(b);
        let sprung = d.windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(sprung < 0.04, "Sprung {sprung}");

        let mut still = vec![0.0; 96000];
        k.verarbeiten(&mut still);
        assert!(still[90000..].iter().all(|x| x.abs() < 1e-6));
    }

    fn rauschen(n: usize, a: f32) -> Vec<f32> {
        let mut z = 4711u32;
        (0..n)
            .map(|_| {
                z = z.wrapping_mul(1664525).wrapping_add(1013904223);
                ((z >> 8) as f32 / 8388608.0 - 1.0) * a
            })
            .collect()
    }

    fn rms(d: &[f32]) -> f32 {
        faktor_zu_db((d.iter().map(|x| x * x).sum::<f32>() / d.len() as f32).sqrt())
    }

    #[test]
    fn rauschfilter_entfernt_lueftergeraeusche() {
        let mut r = neutral();
        r.rausch_an = true;
        r.rausch_staerke = 100.0;
        r.rausch_pausen_db = 0.0;
        // Tiefes Rauschen; weißes Rauschen drückt RNNoise selbst nur um rund 5 bis 10 dB
        let mut t = 0.0;
        let ein: Vec<f32> = rauschen(144000, 0.1).iter().map(|x| { t += (x - t) * 0.03; t }).collect();
        let weg = |r: Regler, ein: &[f32]| {
            let mut d = ein.to_vec();
            Kette::neu(r).verarbeiten(&mut d);
            rms(ein) - rms(&d[96000..])
        };
        let ganz = weg(r, &ein);
        assert!(ganz > 25.0, "nur {ganz} dB");
        // Bei 90 % bleibt ein Zehntel stehen, also höchstens rund 20 dB
        r.rausch_staerke = 90.0;
        nah(weg(r, &ein), 19.5, 1.5);
        // Ohne Sprache kommt die Pausenabsenkung dazu
        r.rausch_pausen_db = 20.0;
        nah(weg(r, &ein), 39.5, 1.5);
        let zisch = rauschen(144000, 0.02);
        let weiss = weg(r, &zisch);
        assert!(weiss > 20.0, "weißes Rauschen nur {weiss} dB");
    }

    #[test]
    fn rauschfilter_mit_staerke_null_verzoegert_nur() {
        let mut r = neutral();
        r.rausch_an = true;
        r.rausch_staerke = 0.0;
        r.rausch_pausen_db = 0.0;
        let ein = rauschen(20000, 0.1);
        let mut d = ein.clone();
        Kette::neu(r).verarbeiten(&mut d);
        for i in 3000..20000 {
            nah(d[i], ein[i - 95 - 960], 1e-4);
        }
    }

    #[test]
    fn rauschfilter_knackst_nicht_beim_schalten() {
        let mut r = neutral();
        let mut k = Kette::neu(r);
        let mut d = sinus(200.0, -12.0, 1.0);
        for (i, teil) in d.chunks_mut(8000).enumerate() {
            r.rausch_an = i % 2 == 1;
            k.einstellen(r);
            k.verarbeiten(teil);
        }
        let sprung = d.windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(sprung < 0.04, "Sprung {sprung}");
    }

    #[test]
    fn ungueltige_werte_vergiften_die_kette_nicht() {
        let mut k = Kette::neu(VORLAGEN[1].1);
        let mut d = vec![f32::NAN, f32::INFINITY, 0.1, 0.2];
        k.verarbeiten(&mut d);
        let mut d = sinus(1000.0, -20.0, 0.5);
        k.verarbeiten(&mut d);
        assert!(d.iter().all(|x| x.is_finite()));
        assert!(d[20000..].iter().any(|x| x.abs() > 0.05));
    }
}
