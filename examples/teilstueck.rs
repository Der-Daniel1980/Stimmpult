//! Spielt einen leisen Prüfton auf ein virtuelles Gerät und misst, was an einem Eingang ankommt.
//! teilstueck <Teil des Ausgabenamens> <Teil des Eingabenamens>
use std::sync::{Arc, Mutex};
use stimmpult::audio;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let l = audio::liste().unwrap();
    let aus = l.aus.iter().find(|g| g.name.contains(&a[1]) || g.id == a[1]).unwrap();
    let ein = l.ein.iter().chain(&l.aus).find(|g| g.name.contains(&a[2]) || g.id == a[2]).unwrap();
    println!("{} → {}", aus.name, ein.name);
    let _t = audio::ausgang_oeffnen(&aus.id, Box::new(|rate| {
        let mut n = 0u64;
        Box::new(move |d| for x in d {
            *x = 0.1 * (std::f64::consts::TAU * 1000.0 * n as f64 / rate as f64).sin() as f32;
            n += 1;
        })
    }), Box::new(|e| println!("aus: {e}"))).unwrap();
    let band: Arc<Mutex<Vec<f32>>> = Default::default();
    let b = band.clone();
    let s = audio::eingang_oeffnen(&ein.id, Box::new(move |_| Box::new(move |d| b.lock().unwrap().extend_from_slice(d))), Box::new(|e| println!("ein: {e}"))).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(a.get(4).map_or(3, |x| x.parse().unwrap())));
    let d = band.lock().unwrap();
    if let Some(p) = a.get(3) {
        let t: String = d.iter().map(|x| format!("{x}\n")).collect();
        std::fs::write(p, t).unwrap();
    }
    println!("{} Hz, {} Werte", s.rate, d.len());
    for (i, c) in d.chunks(s.rate as usize / 4).enumerate() {
        let sp = c.iter().fold(0f32, |m, x| m.max(x.abs()));
        let nd = c.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        println!("{:.2} s: Spitze {sp:.4}, Frequenz etwa {} Hz", i as f32 * 0.25, nd * 4);
    }
}
