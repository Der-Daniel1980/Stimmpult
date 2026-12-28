//! Brücke zwischen zwei Audiogeräten. Jedes Gerät hat seinen eigenen Takt; ohne Ausgleich läuft der
//! Puffer mit der Zeit leer oder voll. Der Leser rechnet deshalb die Abtastrate um und zieht dabei
//! das Tempo unhörbar wenig (höchstens 0,8 %) nach.

use rtrb::Consumer;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

const PHASEN: usize = 256;

/// Rechnet zwischen den Abtastwerten: Sinc mit Blackman-Harris-Fenster, für PHASEN+1 Zwischenstellen
/// vorberechnet und dazwischen linear überblendet.
struct Filter {
    taps: usize,
    tabelle: Vec<f32>,
    fenster: Vec<f32>,
    pos: usize,
}

impl Filter {
    fn neu(verhaeltnis: f64) -> Filter {
        let taps = 32 * verhaeltnis.ceil() as usize;
        let grenze = (1.0 / verhaeltnis).min(1.0) * 0.94;
        let mut tabelle = vec![0f32; (PHASEN + 1) * taps];
        for (p, zeile) in tabelle.chunks_mut(taps).enumerate() {
            let mut summe = 0.0;
            for (i, t) in zeile.iter_mut().enumerate() {
                let x = i as f64 - (taps / 2 - 1) as f64 - p as f64 / PHASEN as f64;
                let u = std::f64::consts::PI * x * grenze;
                let sinc = if u.abs() < 1e-9 { 1.0 } else { u.sin() / u };
                let w = std::f64::consts::PI * (2.0 * x / taps as f64 + 1.0);
                let f = 0.35875 - 0.48829 * w.cos() + 0.14128 * (2.0 * w).cos() - 0.01168 * (3.0 * w).cos();
                let v = if x.abs() > taps as f64 / 2.0 { 0.0 } else { sinc * f };
                *t = v as f32;
                summe += v;
            }
            zeile.iter_mut().for_each(|t| *t /= summe as f32);
        }
        Filter { taps, tabelle, fenster: vec![0.0; taps * 2], pos: 0 }
    }

    #[inline]
    fn schieben(&mut self, x: f32) {
        self.fenster[self.pos] = x;
        self.fenster[self.pos + self.taps] = x;
        self.pos = (self.pos + 1) % self.taps;
    }

    #[inline]
    fn wert(&self, phase: f64) -> f32 {
        let p = phase * PHASEN as f64;
        let n = p as usize;
        let r = (p - n as f64) as f32;
        let a = &self.tabelle[n * self.taps..][..self.taps];
        let b = &self.tabelle[(n + 1) * self.taps..][..self.taps];
        let f = &self.fenster[self.pos..][..self.taps];
        let mut s = 0.0;
        for j in 0..self.taps {
            s += f[j] * (a[j] + (b[j] - a[j]) * r);
        }
        s
    }
}

/// Feste Umrechnung des Mikrofons auf die interne Abtastrate
pub struct Umrechner {
    /// Fehlt, wenn das Mikrofon schon die richtige Rate hat
    filter: Option<Filter>,
    schritt: f64,
    phase: f64,
}

impl Umrechner {
    pub fn neu(ein: u32, aus: u32) -> Umrechner {
        let schritt = ein as f64 / aus as f64;
        Umrechner { filter: (ein != aus).then(|| Filter::neu(schritt)), schritt, phase: 0.0 }
    }

    /// Hängt das Ergebnis an `aus` an.
    pub fn rechnen(&mut self, ein: &[f32], aus: &mut Vec<f32>) {
        let Some(f) = &mut self.filter else {
            aus.extend_from_slice(ein);
            return;
        };
        for &x in ein {
            f.schieben(if x.is_finite() { x } else { 0.0 });
            while self.phase < 1.0 {
                aus.push(f.wert(self.phase));
                self.phase += self.schritt;
            }
            self.phase -= 1.0;
        }
    }
}

pub struct Leser {
    quelle: Consumer<f32>,
    /// Größe der Pakete, die der Eingang liefert
    paket: Arc<AtomicU32>,
    ein_rate: f64,
    verhaeltnis: f64,
    filter: Filter,
    phase: f64,
    fuellung: f64,
    block: f64,
    laeuft: bool,
    /// Reserve in Sekunden; wächst nach jedem Aussetzer, bis es auf diesem Rechner ruhig läuft
    reserve: f64,
    pub aussetzer: Arc<AtomicU32>,
}

impl Leser {
    pub fn neu(quelle: Consumer<f32>, paket: Arc<AtomicU32>, ein: u32, aus: u32, aussetzer: Arc<AtomicU32>) -> Leser {
        let verhaeltnis = ein as f64 / aus as f64;
        Leser {
            filter: Filter::neu(verhaeltnis),
            quelle,
            paket,
            ein_rate: ein as f64,
            verhaeltnis,
            phase: 0.0,
            fuellung: 0.0,
            block: 0.0,
            laeuft: false,
            reserve: 0.012,
            aussetzer,
        }
    }

    /// Gewünschter Pufferstand vor dem Lesen: ein Ausgabeblock, ein halbes Eingangspaket und die Reserve
    fn ziel(&self) -> f64 {
        self.block + self.paket.load(Relaxed) as f64 * 0.5 + self.ein_rate * self.reserve
    }

    pub fn lesen(&mut self, aus: &mut [f32]) {
        let bedarf = aus.len() as f64 * self.verhaeltnis;
        self.block = bedarf.max(self.block * 0.995);
        let da = self.quelle.slots() as f64;
        let ziel = self.ziel();
        if !self.laeuft {
            if da < ziel {
                aus.fill(0.0);
                return;
            }
            self.laeuft = true;
            self.fuellung = da;
        }
        // Viel zu voll (etwa nach einem Hänger): Überschuss verwerfen statt dauerhaft zu verzögern
        if da > ziel + self.ein_rate * 0.08 {
            let weg = (da - ziel) as usize;
            if let Ok(c) = self.quelle.read_chunk(weg) {
                c.commit_all();
            }
            self.fuellung = ziel;
        }
        let traege = (aus.len() as f64 * self.verhaeltnis / self.ein_rate / 0.7).min(1.0);
        self.fuellung += (self.quelle.slots() as f64 - self.fuellung) * traege;
        let abweichung = (self.fuellung - ziel) / self.ein_rate;
        let schritt = self.verhaeltnis * (1.0 + (abweichung * 0.25).clamp(-0.008, 0.008));

        for i in 0..aus.len() {
            self.phase += schritt;
            while self.phase >= 1.0 {
                let Ok(x) = self.quelle.pop() else {
                    aus[i..].fill(0.0);
                    self.laeuft = false;
                    self.phase = 0.0;
                    self.reserve = (self.reserve + 0.004).min(0.04);
                    self.aussetzer.fetch_add(1, Relaxed);
                    return;
                };
                self.phase -= 1.0;
                self.filter.schieben(x);
            }
            aus[i] = self.filter.wert(self.phase);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mikrofonraten_werden_sauber_umgerechnet() {
        for ein in [8000u32, 16000, 44100, 48000, 96000, 192000] {
            let mut u = Umrechner::neu(ein, 48000);
            let mut aus = Vec::new();
            let ton: Vec<f32> = (0..ein).map(|n| (std::f64::consts::TAU * 1000.0 * n as f64 / ein as f64).sin() as f32 * 0.5).collect();
            // Krumme Paketgrößen dürfen keinen Unterschied machen
            for teil in ton.chunks(337) {
                u.rechnen(teil, &mut aus);
            }
            assert!((aus.len() as i32 - 48000).abs() <= 6, "{ein}: {} Werte", aus.len());
            // Reiner Sinus: x[n+1] + x[n-1] = 2·cos(w)·x[n]
            let k = 2.0 * (std::f64::consts::TAU * 1000.0 / 48000.0).cos() as f32;
            let fehler = aus[2000..46000].windows(3).fold(0f32, |m, w| m.max((w[0] + w[2] - k * w[1]).abs()));
            assert!(fehler < 0.002, "{ein}: Fehler {fehler}");
            let spitze = aus[2000..46000].iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!((spitze - 0.5).abs() < 0.005, "{ein}: Spitze {spitze}");
        }
    }

    /// Spielt einen Sinus durch die Brücke. `drift` = wie viel schneller der Eingang wirklich läuft.
    /// Liefert (Rauschabstand in dB, Aussetzer).
    fn lauf(ein: u32, aus: u32, hz: f64, drift: f64) -> (f64, u32) {
        let (mut p, c) = rtrb::RingBuffer::new(ein as usize);
        let paket = Arc::new(AtomicU32::new(ein / 100));
        let fehlt = Arc::new(AtomicU32::new(0));
        let mut l = Leser::neu(c, paket, ein, aus, fehlt.clone());
        let (nein, naus) = (ein as usize / 100, aus as usize / 100);
        let (mut t_ein, mut t_aus, mut n) = (0.0f64, 0.003f64, 0u64);
        let mut alles = Vec::new();
        let mut block = vec![0f32; naus];
        while t_aus < 40.0 {
            if t_ein <= t_aus {
                for _ in 0..nein {
                    let _ = p.push((2.0 * std::f64::consts::PI * hz * n as f64 / ein as f64).sin() as f32 * 0.5);
                    n += 1;
                }
                t_ein += 0.01 / (1.0 + drift);
            } else {
                l.lesen(&mut block);
                alles.extend_from_slice(&block);
                t_aus += 0.01;
            }
        }
        // Kurzes Stück am Ende gegen den bestpassenden Sinus vergleichen (Frequenz per Suche)
        let stueck = &alles[alles.len() - 4096..];
        let mut best = f64::MAX;
        let mitte = hz * (1.0 + drift);
        for k in -200..=200 {
            let w = 2.0 * std::f64::consts::PI * mitte * (1.0 + k as f64 * 2e-6) / aus as f64;
            let (mut ss, mut cc, mut sc, mut ys, mut yc, mut yy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            for (i, &y) in stueck.iter().enumerate() {
                let (s, c) = (w * i as f64).sin_cos();
                let y = y as f64;
                ss += s * s;
                cc += c * c;
                sc += s * c;
                ys += y * s;
                yc += y * c;
                yy += y * y;
            }
            let det = ss * cc - sc * sc;
            let (a, b) = ((ys * cc - yc * sc) / det, (yc * ss - ys * sc) / det);
            best = best.min((yy - a * ys - b * yc) / yy);
        }
        (-10.0 * best.max(1e-14).log10(), fehlt.load(Relaxed))
    }

    #[test]
    fn gleiche_rate_mit_taktabweichung() {
        for drift in [0.0, 0.0003, -0.0003] {
            let (snr, fehlt) = lauf(48000, 48000, 1000.0, drift);
            assert!(snr > 60.0, "Drift {drift}: nur {snr} dB");
            assert_eq!(fehlt, 0, "Drift {drift}");
        }
    }

    #[test]
    fn andere_raten() {
        for (ein, aus) in [(44100, 48000), (48000, 44100), (48000, 16000), (16000, 48000), (192000, 48000)] {
            let (snr, fehlt) = lauf(ein, aus, 1000.0, 0.0001);
            assert!(snr > 55.0, "{ein}→{aus}: nur {snr} dB");
            assert_eq!(fehlt, 0, "{ein}→{aus}");
        }
    }

    #[test]
    fn erholt_sich_nach_stillstand() {
        let (mut p, c) = rtrb::RingBuffer::new(48000);
        let fehlt = Arc::new(AtomicU32::new(0));
        let mut l = Leser::neu(c, Arc::new(AtomicU32::new(480)), 48000, 48000, fehlt.clone());
        let mut b = vec![0f32; 480];
        for _ in 0..50 {
            (0..480).for_each(|_| p.push(0.3).unwrap());
            l.lesen(&mut b);
        }
        assert!((b[400] - 0.3).abs() < 0.01);
        (0..20).for_each(|_| l.lesen(&mut b));
        assert_eq!(fehlt.load(Relaxed), 1);
        // Stau: eine halbe Sekunde auf einmal
        (0..24000).for_each(|_| p.push(0.3).unwrap());
        l.lesen(&mut b);
        assert!(p.slots() > 48000 - 2500, "Stau nicht abgebaut");
        l.lesen(&mut b);
        assert!((b[400] - 0.3).abs() < 0.01);
    }
}
