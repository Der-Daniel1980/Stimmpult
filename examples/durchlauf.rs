//! Prüft die ganze Strecke mit echten Geräten, aber lautlos und ohne Mikrofon:
//! Prüfton → virtuelles Gerät → Stimmpult → virtuelles Mikrofon → Messung.
//! `durchlauf liste` zeigt nur die Geräte.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use stimmpult::audio;
use stimmpult::dsp::{Band, VORLAGEN, db_zu_faktor, faktor_zu_db};
use stimmpult::motor::{Lage, Modus, Motor, Wunsch};

fn warten(s: f32) {
    std::thread::sleep(Duration::from_secs_f32(s));
}

/// Pegel (dB, Spitze), Rauschabstand (dB) und Tempoabweichung (%) eines Sinus bei etwa `hz`.
/// Kurze Fenster: Knackser und Lücken fallen auf, das langsame Nachregeln der Brücke nicht.
fn messen(d: &[f32], hz: f64, rate: f64) -> (f32, f32, f32) {
    let mut best = (f64::MAX, 0.0, 0.0);
    for k in -50..=50 {
        let w = std::f64::consts::TAU * hz * (1.0 + k as f64 * 2e-4) / rate;
        let (mut ss, mut cc, mut sc, mut ys, mut yc, mut yy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for (i, &y) in d.iter().enumerate() {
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
        let rest = (yy - a * ys - b * yc) / yy.max(1e-20);
        if rest < best.0 {
            best = (rest, a.hypot(b), k as f32 * 0.02);
        }
    }
    (faktor_zu_db(best.1 as f32), (-10.0 * best.0.max(1e-12).log10()) as f32, best.2.abs())
}

fn main() {
    audio::vorbereiten().unwrap();
    #[cfg(target_os = "linux")]
    if !audio::liste().unwrap().aus.iter().any(|g| g.id == "pruefquelle") {
        audio::modul_laden("module-null-sink", "sink_name=pruefquelle rate=48000 channels=2").unwrap();
        audio::modul_laden("module-null-sink", "sink_name=pruefmith rate=48000 channels=2").unwrap();
    }
    let l = audio::liste().unwrap();
    for (t, g) in l.ein.iter().map(|g| ("EIN", g)).chain(l.aus.iter().map(|g| ("AUS", g))) {
        println!("{t} {}{}{}{}", g.name, if g.standard { " [Standard]" } else { "" }, if g.virtuell { " [virtuell]" } else { "" },
            g.gegenstueck.as_ref().map(|x| format!(" → {x}")).unwrap_or_default());
    }
    if std::env::args().nth(1).as_deref() == Some("liste") {
        return;
    }
    let ziel = l.aus.iter().find(|g| g.virtuell).expect("kein virtuelles Gerät");
    let mikro = l.ein.iter().find(|g| g.virtuell).expect("kein virtuelles Mikrofon");
    let (ton_id, quelle_id) = if cfg!(windows) {
        let g = l.aus.iter().find(|g| g.name.contains("Steam Streaming Speakers")).expect("Prüfgerät fehlt");
        (g.id.clone(), g.id.clone())
    } else {
        ("pruefquelle".to_string(), "pruefquelle.monitor".to_string())
    };

    // Prüfton; Amplitude von außen einstellbar
    // Unter Windows hat das Prüfgerät 8 Kanäle, von denen nur 2 klingen: der Mittelwert liegt 12 dB tiefer
    let laut = db_zu_faktor(if cfg!(windows) { -20.0 + 12.04 } else { -20.0 }).to_bits();
    let amp = Arc::new(AtomicU32::new(laut));
    // Statt des Tons tiefes Rauschen wie von einem Lüfter
    let luefter = Arc::new(AtomicBool::new(false));
    let beginn: Arc<Mutex<Option<Instant>>> = Default::default();
    let (a2, b2, l2) = (amp.clone(), beginn.clone(), luefter.clone());
    let _ton = audio::ausgang_oeffnen(&ton_id, Box::new(move |rate| {
        let (mut n, mut alt, mut zufall, mut tief) = (0u64, 0.0, 4711u32, 0f32);
        Box::new(move |d| {
            let a = f32::from_bits(a2.load(Relaxed));
            if a > 0.0 && alt == 0.0 {
                *b2.lock().unwrap() = Some(Instant::now());
            }
            alt = a;
            let rauschen = l2.load(Relaxed);
            for x in d {
                if rauschen {
                    zufall = zufall.wrapping_mul(1664525).wrapping_add(1013904223);
                    tief += ((zufall >> 8) as f32 / 8388608.0 - 1.0 - tief) * 0.03;
                    *x = a * tief * 4.0;
                    continue;
                }
                *x = a * (std::f64::consts::TAU * 1000.0 * n as f64 / rate as f64).sin() as f32;
                n += 1;
            }
        })
    }), Box::new(|e| println!("Ton: {e}"))).unwrap();

    let m = Motor::starten(VORLAGEN[0].1, Wunsch { ein: Some(quelle_id), aus: Some(ziel.id.clone()), mithoer_geraet: Some(ton_id), mithoeren: false });

    // „Discord“: nimmt vom virtuellen Mikrofon auf
    let band: Arc<Mutex<Vec<f32>>> = Default::default();
    let an: Arc<Mutex<Option<Instant>>> = Default::default();
    let (b3, an2) = (band.clone(), an.clone());
    let hoeren = || audio::eingang_oeffnen(&mikro.id, {
        let (b3, an2) = (b3.clone(), an2.clone());
        Box::new(move |_| Box::new(move |d| {
        if d.iter().any(|x| x.abs() > 0.01) {
            an2.lock().unwrap().get_or_insert_with(Instant::now);
        }
        b3.lock().unwrap().extend_from_slice(d);
    }))
    }, Box::new(|e| println!("Hörer: {e}"))).unwrap();
    let hoerer = hoeren();
    let rate = hoerer.rate;
    println!("Virtuelles Mikrofon läuft mit {rate} Hz");
    warten(3.0);
    println!("Lage: {:?}  Hinweis: {:?}", m.g.lage.lock().unwrap(), m.g.hinweis.lock().unwrap());
    assert_eq!(m.g.lage.lock().unwrap()[..2], [Lage::Laeuft, Lage::Laeuft]);

    let mut gut = true;
    let mut pruefe = |was: &str, soll: f32, snr_min: f32| {
        warten(0.5);
        band.lock().unwrap().clear();
        warten(4.0);
        let d = band.lock().unwrap().clone();
        // Lückenlos in Stücken von gut 20 ms prüfen, damit auch ein kurzer Aussetzer auffällt
        let w: Vec<_> = d.chunks_exact(1024).map(|c| messen(c, 1000.0, rate as f64)).collect();
        let (min, max) = w.iter().fold((99f32, -99f32), |a, x| (a.0.min(x.0), a.1.max(x.0)));
        let snr = w.iter().fold(999f32, |a, x| a.min(x.1));
        let tempo = w.iter().fold(0f32, |a, x| a.max(x.2));
        let ok = (min - soll).abs() < 0.5 && (max - soll).abs() < 0.5 && snr > snr_min && tempo < 0.5;
        gut &= ok;
        println!("{} {was}: {min:.2} bis {max:.2} dB (soll {soll}), Rauschabstand mind. {snr:.0} dB, Tempo höchstens {tempo:.2} % daneben, {:.2} s Ton in 4 s",
            if ok { "OK    " } else { "FEHLER" }, d.len() as f32 / rate as f32);
    };
    pruefe("Neutral", -20.0, 40.0);
    let mut r = VORLAGEN[0].1;
    r.baender[1] = Band { hz: 1000.0, db: 6.0, q: 1.0 };
    *m.g.regler.lock().unwrap() = r;
    pruefe("Equalizer +6 dB", -14.0, 40.0);
    r.komp_an = true;
    r.komp_db = -30.0;
    r.komp_verhaeltnis = 4.0;
    *m.g.regler.lock().unwrap() = r;
    pruefe("Kompressor 4:1", -26.0, 35.0);
    println!("Aussetzer bis hier: {}", m.g.aussetzer.load(Relaxed));

    // Rauschfilter auf der ganzen Strecke, mit Lüfterrauschen ohne und mit Filter
    luefter.store(true, Relaxed);
    let vorher = m.g.aussetzer.load(Relaxed);
    let [ohne, mit] = [false, true].map(|an| {
        let mut r = VORLAGEN[0].1;
        r.rausch_an = an;
        *m.g.regler.lock().unwrap() = r;
        warten(2.0);
        band.lock().unwrap().clear();
        warten(3.0);
        let d = band.lock().unwrap().clone();
        faktor_zu_db((d.iter().map(|x| x * x).sum::<f32>() / d.len().max(1) as f32).sqrt())
    });
    let neu = m.g.aussetzer.load(Relaxed) - vorher;
    let ok = ohne > -40.0 && mit < ohne - 30.0 && neu == 0;
    gut &= ok;
    println!("{} Rauschfilter: Lüfterrauschen von {ohne:.1} auf {mit:.1} dB (mindestens 30 dB leiser), {neu} Aussetzer", if ok { "OK    " } else { "FEHLER" });
    luefter.store(false, Relaxed);

    // Verzögerung: Stille, dann Ton einschalten
    *m.g.regler.lock().unwrap() = VORLAGEN[0].1;
    let verzoegerung = |wann: &str| {
        let mut zeiten = vec![];
        for i in 0..5 {
        amp.store(0, Relaxed);
        warten(0.4 + i as f32 * 0.013);
        *an.lock().unwrap() = None;
        amp.store(laut, Relaxed);
        warten(0.4);
        if let (Some(a), Some(b)) = (*beginn.lock().unwrap(), *an.lock().unwrap()) {
            zeiten.push(b.duration_since(a).as_millis());
        }
        }
        println!("Gesamtverzögerung samt Messstrecke, {wann}: {zeiten:?} ms");
    };
    verzoegerung("Discord von Anfang an dabei");
    drop(hoerer);
    warten(4.0);
    let _hoerer = hoeren();
    warten(0.5);
    verzoegerung("Discord kommt später dazu");
    println!("Aussetzer insgesamt: {}", m.g.aussetzer.load(Relaxed));

    // Testaufnahme aufnehmen und abspielen
    m.aufnehmen();
    warten(1.0);
    m.anhalten();
    let (modus, laenge, _) = m.aufnahme();
    m.abspielen();
    warten(1.0);
    let (spielt, _, stelle) = m.aufnahme();
    let lage = m.g.lage.lock().unwrap()[2].clone();
    let ok = modus == Modus::Bereit && (laenge - 1.0).abs() < 0.1 && spielt == Modus::Spielt && stelle > 0.3 && lage == Lage::Laeuft;
    gut &= ok;
    println!("{} Testaufnahme: {laenge:.2} s aufgenommen, Abspielstelle nach 1 s: {stelle:.2} s, Mithören {lage:?}", if ok { "OK    " } else { "FEHLER" });
    m.anhalten();
    warten(0.6);
    assert_eq!(m.g.lage.lock().unwrap()[2], Lage::Aus);
    // Live mithören: nur unter Linux, dort gibt es dafür ein zweites lautloses Gerät
    if cfg!(target_os = "linux") {
        m.wuenschen(Wunsch { mithoer_geraet: Some("pruefmith".into()), mithoeren: true, ..m.wunsch() });
        let band: Arc<Mutex<Vec<f32>>> = Default::default();
        let b = band.clone();
        let s = audio::eingang_oeffnen("pruefmith.monitor", Box::new(move |_| Box::new(move |d| b.lock().unwrap().extend_from_slice(d))), Box::new(|_| ())).unwrap();
        warten(3.0);
        band.lock().unwrap().clear();
        warten(1.0);
        let (db, snr, _) = messen(&band.lock().unwrap()[..1024], 1000.0, s.rate as f64);
        let ok = (db + 20.0).abs() < 0.5 && snr > 40.0;
        gut &= ok;
        println!("{} Mithören: {db:.2} dB (soll -20), Rauschabstand {snr:.0} dB", if ok { "OK    " } else { "FEHLER" });
    }
    println!("{}", if gut { "ALLES OK" } else { "FEHLER GEFUNDEN" });
    std::process::exit(if gut { 0 } else { 1 });
}
