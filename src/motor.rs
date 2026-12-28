//! Steuerung: hält Mikrofon, Discord-Ausgang und Mithör-Ausgang am Laufen und verbindet sie.
//! Ein eigener Thread öffnet die Geräte und verbindet sie nach einem Ausfall von selbst neu.

use crate::audio::{self, Liste, Strom};
use crate::bruecke::{Leser, Umrechner};
use crate::dsp::{Kette, Messung, RATE, Regler};
use rtrb::{Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const ANALYSE: usize = 4096;
pub const AUFNAHME_SEKUNDEN: usize = 30;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wunsch {
    pub ein: Option<String>,
    pub aus: Option<String>,
    pub mithoer_geraet: Option<String>,
    pub mithoeren: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Lage {
    #[default]
    Aus,
    Laeuft,
    Fehler(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Modus {
    #[default]
    Leer,
    Nimmt,
    Bereit,
    Spielt,
}

#[derive(Default)]
struct Recorder {
    modus: Modus,
    daten: Vec<f32>,
    pos: usize,
}

/// Pegel als höchster Wert seit dem letzten Abholen. Bei nicht negativen Zahlen
/// ordnen sich die Bitmuster wie die Zahlen selbst, daher reicht fetch_max.
#[derive(Default)]
pub struct Spitze(AtomicU32);

impl Spitze {
    fn melden(&self, x: f32) {
        self.0.fetch_max(x.max(0.0).to_bits(), Relaxed);
    }
    pub fn holen(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Relaxed))
    }
}

pub struct Gemeinsam {
    pub regler: Mutex<Regler>,
    pub ein: Spitze,
    pub aus: Spitze,
    pub komp: Spitze,
    pub limit: Spitze,
    pub sperre_offen: AtomicBool,
    pub analyse: Vec<AtomicU32>,
    pub analyse_pos: AtomicUsize,
    /// Sicherheit der Spracherkennung des Rauschfilters, 0 bis 1
    pub sprache: AtomicU32,
    pub aussetzer: Arc<AtomicU32>,
    pub geraete: Mutex<Liste>,
    /// Mikrofon, Discord-Ausgang, Mithören
    pub lage: Mutex<[Lage; 3]>,
    /// Hinweis, falls das virtuelle Mikrofon nicht angelegt werden konnte
    pub hinweis: Mutex<Option<String>>,
    wunsch: Mutex<Wunsch>,
    recorder: Mutex<Recorder>,
}

/// Verbindung vom Mikrofon-Thread zu einem Ausgang; der Steuer-Thread tauscht sie aus.
type Leitung = Arc<Mutex<Option<Producer<f32>>>>;

fn senden(l: &Leitung, daten: &[f32]) {
    if let Ok(mut g) = l.try_lock() {
        if let Some(p) = g.as_mut() {
            for &x in daten {
                if p.push(x).is_err() {
                    break;
                }
            }
        }
    }
}

/// Läuft im Mikrofon-Thread: bearbeitet das Signal und verteilt es.
struct Arbeiter {
    g: Arc<Gemeinsam>,
    paket: Arc<AtomicU32>,
    haupt: Leitung,
    mith: Leitung,
    live: Arc<AtomicBool>,
    regler: Regler,
    kette: Kette,
    /// Eigene Kette für die Testaufnahme, damit Discord davon nichts mitbekommt
    probe: Kette,
    puffer: Vec<f32>,
    umrechner: Umrechner,
    intern: Vec<f32>,
}

impl Arbeiter {
    /// So viele Werte vom Mikrofon auf einmal; auch bei 8 kHz passt das Ergebnis in die Puffer
    const HAPPEN: usize = 512;

    fn paket(&mut self, daten: &[f32]) {
        let mut summe = 0;
        let mut intern = std::mem::take(&mut self.intern);
        for teil in daten.chunks(Self::HAPPEN) {
            intern.clear();
            self.umrechner.rechnen(teil, &mut intern);
            summe += intern.len() as u32;
            self.block(&mut intern);
        }
        self.intern = intern;
        let p = &self.paket;
        p.store(summe.max(p.load(Relaxed) * 199 / 200), Relaxed);
    }

    fn block(&mut self, daten: &mut [f32]) {
        let n = daten.len();
        if let Ok(r) = self.g.regler.try_lock() {
            self.regler = *r;
        }
        self.kette.einstellen(self.regler);
        self.probe.einstellen(self.regler);

        let mut spielt = false;
        let puffer = &mut self.puffer[..n];
        if let Ok(mut rec) = self.g.recorder.try_lock() {
            match rec.modus {
                Modus::Nimmt => {
                    let platz = rec.daten.capacity() - rec.daten.len();
                    rec.daten.extend_from_slice(&daten[..n.min(platz)]);
                    if platz <= n {
                        rec.modus = Modus::Bereit;
                    }
                }
                // Erst losspielen, wenn der Mithör-Ausgang wirklich offen ist
                Modus::Spielt if !rec.daten.is_empty() => {
                    spielt = true;
                    if self.mith.try_lock().is_ok_and(|m| m.is_some()) {
                        // Endlosschleife mit einer halben Sekunde Pause
                        let laenge = rec.daten.len() + RATE as usize / 2;
                        for x in puffer.iter_mut() {
                            *x = rec.daten.get(rec.pos).copied().unwrap_or(0.0);
                            rec.pos = (rec.pos + 1) % laenge;
                        }
                    } else {
                        puffer.fill(0.0);
                    }
                }
                _ => {}
            }
        }

        let live = self.kette.verarbeiten(daten);
        senden(&self.haupt, daten);
        if spielt {
            let m = self.probe.verarbeiten(puffer);
            senden(&self.mith, puffer);
            self.anzeigen(m);
            self.analyse(&self.puffer[..n]);
        } else {
            if self.live.load(Relaxed) {
                senden(&self.mith, daten);
            }
            self.anzeigen(live);
            self.analyse(daten);
        }
    }

    fn anzeigen(&self, m: Messung) {
        let g = &self.g;
        g.ein.melden(m.ein);
        g.aus.melden(m.aus);
        g.komp.melden(m.komp_db);
        g.limit.melden(m.limit_db);
        g.sperre_offen.store(m.sperre_offen, Relaxed);
        g.sprache.store(m.sprache.to_bits(), Relaxed);
    }

    fn analyse(&self, daten: &[f32]) {
        let mut p = self.g.analyse_pos.load(Relaxed);
        for x in daten {
            self.g.analyse[p].store(x.to_bits(), Relaxed);
            p = (p + 1) % ANALYSE;
        }
        self.g.analyse_pos.store(p, Relaxed);
    }
}

/// Ein geöffnetes Gerät mit Lebenszeichen
struct Offen {
    id: String,
    _strom: Strom,
    tot: Arc<Mutex<Option<String>>>,
    puls: Arc<AtomicU32>,
    zuletzt: (u32, Instant),
}

impl Offen {
    /// Grund, falls das Gerät ausgefallen ist
    fn ausfall(&mut self) -> Option<String> {
        if let Some(e) = self.tot.lock().unwrap().clone() {
            return Some(e);
        }
        let p = self.puls.load(Relaxed);
        if p != self.zuletzt.0 {
            self.zuletzt = (p, Instant::now());
        } else if self.zuletzt.1.elapsed() > Duration::from_secs(3) {
            return Some("Gerät liefert keine Daten mehr".into());
        }
        None
    }
}

#[derive(Default)]
struct Platz {
    offen: Option<Offen>,
    gesperrt_bis: Option<Instant>,
    versuch: Option<String>,
}

enum Befehl {
    Pruefen,
    Ende,
}

pub struct Motor {
    pub g: Arc<Gemeinsam>,
    befehl: Sender<Befehl>,
    faden: Option<JoinHandle<()>>,
}

impl Motor {
    pub fn starten(regler: Regler, wunsch: Wunsch) -> Motor {
        let g = Arc::new(Gemeinsam {
            regler: Mutex::new(regler),
            ein: Default::default(),
            aus: Default::default(),
            komp: Default::default(),
            limit: Default::default(),
            sperre_offen: AtomicBool::new(false),
            analyse: (0..ANALYSE).map(|_| AtomicU32::new(0)).collect(),
            analyse_pos: AtomicUsize::new(0),
            sprache: Default::default(),
            aussetzer: Default::default(),
            geraete: Default::default(),
            lage: Default::default(),
            hinweis: Default::default(),
            wunsch: Mutex::new(wunsch),
            recorder: Default::default(),
        });
        let (befehl, rx) = channel();
        let g2 = g.clone();
        let faden = std::thread::Builder::new().name("Audio-Steuerung".into()).spawn(move || steuern(g2, rx)).unwrap();
        Motor { g, befehl, faden: Some(faden) }
    }

    pub fn wunsch(&self) -> Wunsch {
        self.g.wunsch.lock().unwrap().clone()
    }

    pub fn wuenschen(&self, w: Wunsch) {
        *self.g.wunsch.lock().unwrap() = w;
        let _ = self.befehl.send(Befehl::Pruefen);
    }

    // ----- Testaufnahme -----

    /// (Modus, Länge in Sekunden, Abspielstelle in Sekunden)
    pub fn aufnahme(&self) -> (Modus, f32, f32) {
        let r = self.g.recorder.lock().unwrap();
        let rate = RATE as f32;
        (r.modus, r.daten.len() as f32 / rate, (r.pos.min(r.daten.len())) as f32 / rate)
    }

    pub fn aufnehmen(&self) {
        let neu = Vec::with_capacity(RATE as usize * AUFNAHME_SEKUNDEN);
        *self.g.recorder.lock().unwrap() = Recorder { modus: Modus::Nimmt, daten: neu, pos: 0 };
        let _ = self.befehl.send(Befehl::Pruefen);
    }

    pub fn abspielen(&self) {
        let mut r = self.g.recorder.lock().unwrap();
        if !r.daten.is_empty() {
            r.pos = 0;
            r.modus = Modus::Spielt;
        }
        drop(r);
        let _ = self.befehl.send(Befehl::Pruefen);
    }

    pub fn anhalten(&self) {
        let mut r = self.g.recorder.lock().unwrap();
        r.modus = if r.daten.is_empty() { Modus::Leer } else { Modus::Bereit };
        drop(r);
        let _ = self.befehl.send(Befehl::Pruefen);
    }

    /// Unbearbeitete Aufnahme, zum Speichern
    pub fn aufnahme_daten(&self) -> Vec<f32> {
        self.g.recorder.lock().unwrap().daten.clone()
    }
}

impl Drop for Motor {
    fn drop(&mut self) {
        let _ = self.befehl.send(Befehl::Ende);
        if let Some(f) = self.faden.take() {
            let _ = f.join();
        }
    }
}

/// Fehlende Auswahl sinnvoll füllen. Als Discord-Ausgang kommt nur ein virtuelles Gerät in Frage,
/// sonst käme die eigene Stimme plötzlich aus den Lautsprechern.
fn vorgaben(w: &mut Wunsch, l: &Liste) {
    if w.ein.is_none() {
        let echte = || l.ein.iter().filter(|g| !g.virtuell);
        w.ein = echte().find(|g| g.standard).or_else(|| echte().next()).map(|g| g.id.clone());
    }
    if w.aus.is_none() {
        w.aus = l.aus.iter().find(|g| g.virtuell).map(|g| g.id.clone());
    }
    if w.mithoer_geraet.is_none() {
        let echte = || l.aus.iter().filter(|g| !g.virtuell);
        w.mithoer_geraet = echte().find(|g| g.standard).or_else(|| echte().next()).map(|g| g.id.clone());
    }
}

fn steuern(g: Arc<Gemeinsam>, rx: Receiver<Befehl>) {
    if let Err(e) = audio::vorbereiten() {
        *g.hinweis.lock().unwrap() = Some(e);
    }
    let mut plaetze: [Platz; 3] = Default::default();
    let haupt: Leitung = Default::default();
    let mith: Leitung = Default::default();
    let paket = Arc::new(AtomicU32::new(480));
    let live = Arc::new(AtomicBool::new(false));
    let mut gelesen: Option<Instant> = None;

    loop {
        if gelesen.is_none_or(|t| t.elapsed() > Duration::from_secs(4)) {
            if let Ok(l) = audio::liste() {
                vorgaben(&mut g.wunsch.lock().unwrap(), &l);
                *g.geraete.lock().unwrap() = l;
            }
            gelesen = Some(Instant::now());
        }

        let w = g.wunsch.lock().unwrap().clone();
        let spielt = g.recorder.lock().unwrap().modus == Modus::Spielt;
        live.store(w.mithoeren, Relaxed);
        let ziele = [w.ein, w.aus, w.mithoer_geraet.filter(|_| w.mithoeren || spielt)];

        for (i, ziel) in ziele.into_iter().enumerate() {
            let pl = &mut plaetze[i];
            let ausfall = pl.offen.as_mut().and_then(|o| o.ausfall());
            if let Some(e) = &ausfall {
                g.lage.lock().unwrap()[i] = Lage::Fehler(e.clone());
                pl.gesperrt_bis = Some(Instant::now() + Duration::from_secs(1));
            }
            if ausfall.is_some() || pl.offen.as_ref().map(|o| &o.id) != ziel.as_ref() {
                if i > 0 {
                    *[&haupt, &mith][i - 1].lock().unwrap() = None;
                }
                pl.offen = None;
            }
            // Eine neue Auswahl sofort versuchen, eine gescheiterte erst nach einer Pause
            if pl.versuch != ziel {
                pl.gesperrt_bis = None;
                pl.versuch = ziel.clone();
            }
            let Some(id) = ziel else {
                g.lage.lock().unwrap()[i] = Lage::Aus;
                continue;
            };
            if pl.offen.is_some() || pl.gesperrt_bis.is_some_and(|t| Instant::now() < t) {
                continue;
            }

            let tot: Arc<Mutex<Option<String>>> = Default::default();
            let puls = Arc::new(AtomicU32::new(0));
            let (t2, p2) = (tot.clone(), puls.clone());
            let fehler: audio::Fehler = Box::new(move |e| *t2.lock().unwrap() = Some(e));
            let ergebnis = if i == 0 {
                let (g2, paket, haupt, mith, live) = (g.clone(), paket.clone(), haupt.clone(), mith.clone(), live.clone());
                let bauer: audio::EinBauer = Box::new(move |rate| {
                    let regler = *g2.regler.lock().unwrap();
                    paket.store(RATE / 100, Relaxed);
                    let mut a = Arbeiter {
                        kette: Kette::neu(regler),
                        probe: Kette::neu(regler),
                        puffer: vec![0.0; 4096],
                        umrechner: Umrechner::neu(rate, RATE),
                        intern: Vec::with_capacity(4096),
                        g: g2,
                        paket,
                        haupt,
                        mith,
                        live,
                        regler,
                    };
                    Box::new(move |d: &mut [f32]| {
                        p2.fetch_add(1, Relaxed);
                        a.paket(d);
                    })
                });
                audio::eingang_oeffnen(&id, bauer, fehler)
            } else {
                let (p, c) = RingBuffer::new(RATE as usize / 2);
                let (paket, fehlt) = (paket.clone(), g.aussetzer.clone());
                let bauer: audio::AusBauer = Box::new(move |rate| {
                    let mut l = Leser::neu(c, paket, RATE, rate, fehlt);
                    Box::new(move |d: &mut [f32]| {
                        p2.fetch_add(1, Relaxed);
                        l.lesen(d);
                    })
                });
                let r = audio::ausgang_oeffnen(&id, bauer, fehler);
                if r.is_ok() {
                    *[&haupt, &mith][i - 1].lock().unwrap() = Some(p);
                }
                r
            };
            match ergebnis {
                Ok(strom) => {
                    plaetze[i].offen = Some(Offen { id, _strom: strom, tot, puls, zuletzt: (0, Instant::now()) });
                    g.lage.lock().unwrap()[i] = Lage::Laeuft;
                }
                Err(e) => {
                    plaetze[i].gesperrt_bis = Some(Instant::now() + Duration::from_secs(2));
                    g.lage.lock().unwrap()[i] = Lage::Fehler(e);
                }
            }
        }

        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Befehl::Pruefen) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Befehl::Ende) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}
