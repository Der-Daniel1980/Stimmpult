//! Misst den Rauschfilter an einer Sprachdatei (WAV, 48 kHz, 16 Bit, mono, mit Pausen):
//! cargo run --release --example rauschtest -- sprache.wav
use nnnoiseless::DenoiseState;
use stimmpult::dsp::{Kette, RATE, Regler, VORLAGEN};

fn db(d: impl Iterator<Item = f32>) -> f32 {
    let (s, n) = d.fold((0f64, 0usize), |(s, n), x| (s + (x * x) as f64, n + 1));
    10.0 * (s / n.max(1) as f64 + 1e-12).log10() as f32
}

/// Bibliothek allein, ohne Stimmpult
fn roh(d: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let mut netz = DenoiseState::new();
    let mut aus = Vec::new();
    let mut vad = Vec::new();
    let mut o = [0f32; DenoiseState::FRAME_SIZE];
    for c in d.chunks_exact(DenoiseState::FRAME_SIZE) {
        let e: Vec<f32> = c.iter().map(|x| x * 32768.0).collect();
        vad.push(netz.process_frame(&mut o, &e));
        aus.extend(o.iter().map(|x| x / 32768.0));
    }
    (aus, vad)
}

fn main() {
    let pfad = std::env::args().nth(1).expect("WAV-Datei angeben");
    let b = std::fs::read(pfad).unwrap();
    let start = b.windows(4).position(|w| w == b"data").unwrap() + 8;
    let sprache: Vec<f32> = b[start..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0 * 0.5).collect();
    let n = sprache.len();
    // Stücke von 10 ms: gesprochen oder Pause (mit Abstand zur Sprache)
    let laut: Vec<bool> = sprache.chunks(480).map(|c| db(c.iter().copied()) > -45.0).collect();
    let sprich = |i: usize| laut[i / 480];
    let pause: Vec<bool> = (0..n).map(|i| i > 48000 && !pause_bereich(&laut, i / 480)).collect();

    let mut z = 4711u32;
    let mut zufall = move || {
        z = z.wrapping_mul(1664525).wrapping_add(1013904223);
        (z >> 8) as f32 / 8388608.0 - 1.0
    };
    let weiss: Vec<f32> = (0..n).map(|_| zufall()).collect();
    // Lüfter: tiefes Rauschen mit Brummton
    let mut t = 0f32;
    let luefter: Vec<f32> = (0..n).map(|i| { t += (weiss[i] - t) * 0.03; t * 4.0 + (i as f32 / 48000.0 * 120.0 * std::f32::consts::TAU).sin() * 0.3 }).collect();
    // Tastatur: alle 130 ms ein kurzer Klick aus schnell abklingendem Rauschen
    let tasten: Vec<f32> = (0..n).map(|i| weiss[i] * (-((i % 6240) as f32) / 250.0).exp()).collect();

    let mut r: Regler = VORLAGEN[0].1;
    r.rausch_an = true;
    r.rausch_staerke = 100.0;
    r.sperre_an = false;
    r.rausch_pausen_db = 0.0;
    println!("{:<10} {:>6} | {:>14} {:>14} | {:>14} {:>14}", "Geräusch", "Pegel", "Pause Bibl.", "Pause Kette", "Sprache Bibl.", "Sprache Kette");
    for (name, g) in [("ohne", &weiss), ("weiß", &weiss), ("Lüfter", &luefter), ("Tasten", &tasten)] {
        for pegel in if name == "ohne" { vec![-120.0] } else { vec![-50.0, -40.0] } {
            let f = 10f32.powf((pegel - db(g.iter().copied())) / 20.0);
            let ein: Vec<f32> = (0..n).map(|i| sprache[i] + g[i] * f).collect();
            let (a, vad) = roh(&ein);
            let mut k = ein.clone();
            let zeit = std::time::Instant::now();
            Kette::neu(r).verarbeiten(&mut k);
            let last = zeit.elapsed().as_secs_f32() / (n as f32 / RATE as f32) * 100.0;
            // Verzug: Bibliothek 480 (Überlappung), Kette 960 + 95
            let messe = |d: &[f32], v: usize, wo: &dyn Fn(usize) -> bool| db((v..d.len()).filter(|i| wo(i - v)).map(|i| d[i]));
            let pe = messe(&ein, 0, &|i| pause[i]);
            let se = messe(&sprache, 0, &|i| sprich(i));
            println!(
                "{name:<10} {pegel:>6} | {:>11.1} dB {:>11.1} dB | {:>+11.1} dB {:>+11.1} dB   Last {last:.1} %",
                messe(&a, 480, &|i| pause[i]) - pe, messe(&k, 1055, &|i| pause[i]) - pe,
                messe(&a, 480, &sprich) - se, messe(&k, 1055, &sprich) - se
            );
            // So wie voreingestellt: Pausen und die ersten 80 ms jedes Satzes
            let mut voll = r;
            voll.rausch_staerke = 90.0;
            voll.rausch_pausen_db = 20.0;
            let mut v = ein.clone();
            Kette::neu(voll).verarbeiten(&mut v);
            let anfang: Vec<bool> = (0..laut.len()).map(|i| laut[i] && (i.saturating_sub(8)..=i).any(|j| j >= 40 && laut[j] && !laut[j - 40..j].iter().any(|x| *x))).collect();
            let am_anfang = |i: usize| anfang[i / 480];
            println!("    voreingestellt: Pause {:+.1} dB, Sprache {:+.1} dB, Satzanfänge {:+.1} dB", messe(&v, 1055, &|i| pause[i]) - pe, messe(&v, 1055, &sprich) - se, messe(&v, 1055, &am_anfang) - messe(&sprache, 0, &am_anfang));
            for (was, wahl) in [("Pause", true), ("Sprache", false)] {
                let mut v: Vec<f32> = (0..vad.len()).filter(|i| if wahl { pause[i * 480] } else { laut[*i] }).map(|i| vad[i]).collect();
                v.sort_by(f32::total_cmp);
                let q = |p: f32| v[((v.len() - 1) as f32 * p) as usize];
                println!("    Spracherkennung {was:<8} 5 %: {:.2}  50 %: {:.2}  95 %: {:.2}  höchstens {:.2}", q(0.05), q(0.5), q(0.95), q(1.0));
            }
        }
    }
    // Nur Rauschen, nie Sprache: Verlauf je Sekunde
    let nur: Vec<f32> = weiss.iter().map(|x| x * 0.02).collect();
    let (a, _) = roh(&nur);
    let v: Vec<String> = a.chunks(48000).map(|c| format!("{:.0}", db(c.iter().copied()) - db(nur.iter().copied()))).collect();
    for hz in [150.0, 440.0, 1000.0, 3000.0] {
        let ton: Vec<f32> = (0..n).map(|i| 0.1 * (i as f32 / 48000.0 * hz * std::f32::consts::TAU).sin()).collect();
        let (a, v) = roh(&ton);
        println!("Dauerton {hz} Hz: {:+.1} dB, Spracherkennung zuletzt {:.2}", db(a[n / 2..].iter().copied()) - db(ton.iter().copied()), v[v.len() - 1]);
    }
    println!("nur weißes Rauschen, dB je Sekunde: {}", v.join(" "));
}

fn pause_bereich(laut: &[bool], i: usize) -> bool {
    laut[i.saturating_sub(40)..(i + 10).min(laut.len())].iter().any(|x| *x)
}
