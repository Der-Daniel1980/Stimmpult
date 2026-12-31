//! Prüft den Updater gegen einen lokalen Server und mit einer falschen Programmdatei.
use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;

/// Pfad → (Antwort, davon wirklich gesendete Bytes)
type Seiten = HashMap<String, (Vec<u8>, usize)>;

struct Server {
    q: Quelle,
    anfragen: Arc<Mutex<Vec<String>>>,
}

fn server(seiten: Seiten) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let s = format!("http://{}", l.local_addr().unwrap());
    let anfragen: Arc<Mutex<Vec<String>>> = Default::default();
    let a = anfragen.clone();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut kopf = String::new();
            let mut r = BufReader::new(c.try_clone().unwrap());
            while r.read_line(&mut kopf).is_ok_and(|n| n > 2) {}
            let pfad = kopf.split(' ').nth(1).unwrap_or("").to_string();
            a.lock().unwrap().push(kopf);
            let _ = match seiten.get(&pfad) {
                Some((b, n)) => write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).and_then(|_| c.write_all(&b[..*n])),
                None => write!(c, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            };
        }
    });
    Server { q: Quelle { api: format!("{s}/latest"), dateien: format!("{s}/download"), nur_https: false }, anfragen }
}

fn voll(b: impl Into<Vec<u8>>) -> (Vec<u8>, usize) {
    let b = b.into();
    let n = b.len();
    (b, n)
}

fn release(tag: &str, zusatz: &str, dateien: &[&str]) -> (Vec<u8>, usize) {
    let d: Vec<String> = dateien.iter().map(|n| format!(r#"{{"name":"{n}"}}"#)).collect();
    voll(format!(r#"{{"tag_name":"{tag}"{zusatz},"assets":[{}]}}"#, d.join(",")))
}

fn neueste(tag: &str, zusatz: &str, dateien: &[&str]) -> Result<Option<Version>, String> {
    let s = server(HashMap::from([("/latest".to_string(), release(tag, zusatz, dateien))]));
    s.q.neueste(Version([1, 9, 0]))
}

#[test]
fn versionen_zaehlen_als_zahlen() {
    let v = |t| Version::lesen(t);
    assert!(v("1.10.0") > v("1.9.9"));
    assert!(v("v2.0.0") > v("1.99.99"));
    assert_eq!(v("v0.3.0"), v("0.3.0"));
    for t in ["", "v", "1.2", "1.2.3.4", "1.2.3-beta", "1.2.x", "+1.2.3", "1..3", "vv1.2.3", "1.2.9999999", " 1.2.3"] {
        assert_eq!(v(t), None, "{t}");
    }
}

#[test]
fn nur_echte_hoehere_versionen() {
    let alles = [PAKET, SUMMEN];
    assert_eq!(neueste("v1.10.0", "", &alles), Ok(Some(Version([1, 10, 0]))));
    assert_eq!(neueste("v1.9.0", "", &alles), Ok(None), "gleiche Version");
    assert_eq!(neueste("v1.8.9", "", &alles), Ok(None), "ältere Version");
    assert_eq!(neueste("v2.0.0-beta", "", &alles), Ok(None), "Vorabname");
    assert_eq!(neueste("v2.0.0", r#","prerelease":true"#, &alles), Ok(None), "Vorabversion");
    assert_eq!(neueste("v2.0.0", r#","draft":true"#, &alles), Ok(None), "Entwurf");
    assert_eq!(neueste("v2.0.0", "", &[SUMMEN]), Ok(None), "kein Paket für dieses System");
    assert!(neueste("v2.0.0", "", &[PAKET]).is_err(), "keine Prüfsummen");
}

#[test]
fn ohne_netz_und_bei_unsinn_nur_ein_fehler() {
    let tot = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let q = Quelle { api: format!("http://{tot}/latest"), dateien: String::new(), nur_https: false };
    assert!(q.neueste(Version([1, 0, 0])).is_err());
    let s = server(HashMap::from([("/latest".to_string(), voll("<html>Wartung</html>"))]));
    assert!(s.q.neueste(Version([1, 0, 0])).is_err());
    assert!(server(HashMap::new()).q.neueste(Version([1, 0, 0])).is_err(), "404");
}

#[test]
fn fertiges_programm_fragt_nur_github_ueber_https() {
    let q = Quelle::github();
    if !cfg!(feature = "testbau") {
        assert_eq!(q.api, "https://api.github.com/repos/Der-Daniel1980/Stimmpult/releases/latest");
        assert_eq!(q.dateien, "https://github.com/Der-Daniel1980/Stimmpult/releases/download");
        assert!(q.nur_https);
    }
    // Unverschlüsselt wird abgelehnt, ohne dass eine Anfrage hinausgeht
    let mut s = server(HashMap::from([("/latest".to_string(), release("v2.0.0", "", &[PAKET, SUMMEN]))]));
    s.q.nur_https = true;
    assert!(s.q.neueste(Version([1, 0, 0])).is_err());
    assert!(s.anfragen.lock().unwrap().is_empty());
}

#[test]
fn anfrage_verraet_nur_name_und_version() {
    let s = server(HashMap::from([("/latest".to_string(), release("v1.0.0", "", &[]))]));
    let _ = s.q.neueste(Version([1, 0, 0]));
    let a = s.anfragen.lock().unwrap()[0].to_lowercase();
    assert!(a.contains(&format!("user-agent: stimmpult/{}", eigene_version())), "{a}");
    for z in a.lines().skip(1).filter(|z| !z.is_empty()) {
        let name = z.split(':').next().unwrap();
        assert!(["host", "user-agent", "accept", "accept-encoding", "connection"].contains(&name), "unerwartet: {z}");
    }
}

#[test]
fn pruefsummenliste() {
    let s = "ab".repeat(32);
    assert_eq!(summe_aus(&format!("{}  andere\n{s}  {PAKET}\r\n", "0".repeat(64)), PAKET), Some(s.clone()));
    assert_eq!(summe_aus(&format!("{} *{PAKET}", s.to_uppercase()), PAKET), Some(s.clone()));
    assert_eq!(summe_aus(&format!("{s}  x{PAKET}"), PAKET), None);
    assert_eq!(summe_aus(&format!("{}  {PAKET}", &s[1..]), PAKET), None);
}

// ---------- mit Dateien ----------

struct Ordner(PathBuf);

impl Drop for Ordner {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Eigener Ordner mit einem Programm und Nutzerdaten daneben
fn umgebung(name: &str) -> (Ordner, Ort) {
    let o = std::env::temp_dir().join(format!("stimmpult-update-{}-{name}", std::process::id()));
    fs::create_dir_all(o.join("daten")).unwrap();
    fs::write(o.join("daten/einstellungen.json"), "meins").unwrap();
    let exe = o.join(if cfg!(windows) { "Stimmpult.exe" } else { "stimmpult" });
    fs::write(&exe, "alt").unwrap();
    let ort = Ort::von(exe).unwrap();
    assert!(ort.beschreibbar());
    (Ordner(o), ort)
}

fn paket(namen: &[(&str, &[u8])]) -> Vec<u8> {
    let mut aus = Vec::new();
    if cfg!(windows) {
        let mut z = zip::ZipWriter::new(io::Cursor::new(&mut aus));
        for (n, b) in namen {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
    } else {
        let mut t = tar::Builder::new(flate2::write::GzEncoder::new(&mut aus, flate2::Compression::fast()));
        for (n, b) in namen {
            let mut h = tar::Header::new_gnu();
            h.as_gnu_mut().unwrap().name[..n.len()].copy_from_slice(n.as_bytes());
            h.set_size(b.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            t.append(&h, *b).unwrap();
        }
        t.into_inner().unwrap().finish().unwrap();
    }
    aus
}

fn laden_von(ort: &Ort, paket: (Vec<u8>, usize), liste: Option<String>) -> Result<(), String> {
    let mut s = Seiten::new();
    if let Some(l) = liste {
        s.insert(format!("/download/v9.9.9/{SUMMEN}"), voll(l));
    }
    s.insert(format!("/download/v9.9.9/{PAKET}"), paket);
    herunterladen(ort, &server(s).q, Version([9, 9, 9]), &|_| ())
}

fn liste_fuer(b: &[u8]) -> Option<String> {
    Some(format!("{}  {PAKET}\n", hex(Sha256::digest(b))))
}

/// Alles wie vorher, nichts bereitgelegt, keine Reste
fn unveraendert(o: &Ordner, ort: &Ort) {
    assert_eq!(fs::read(&ort.exe).unwrap(), b"alt");
    assert_eq!(fs::read(o.0.join("daten/einstellungen.json")).unwrap(), b"meins");
    assert_eq!(ort.laden().bereit, None);
    let reste: Vec<_> = fs::read_dir(&ort.ordner).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| !n.ends_with(".sperre") && n != "zustand.json").collect();
    assert!(reste.is_empty(), "{reste:?}");
}

#[test]
fn falsche_oder_fehlende_pruefsumme_aendert_nichts() {
    let (o, ort) = umgebung("summe");
    let p = paket(&[(IM_PAKET, b"neu")]);
    let e = laden_von(&ort, voll(p.clone()), liste_fuer(b"etwas anderes")).unwrap_err();
    assert!(e.contains("Prüfsumme"), "{e}");
    unveraendert(&o, &ort);
    assert!(laden_von(&ort, voll(p.clone()), Some(format!("{}  andere.zip", "0".repeat(64)))).is_err());
    unveraendert(&o, &ort);
    assert!(laden_von(&ort, voll(p), None).is_err());
    unveraendert(&o, &ort);
}

#[test]
fn abgebrochener_download_aendert_nichts() {
    let (o, ort) = umgebung("abbruch");
    let p = paket(&[(IM_PAKET, &[7; 200_000].map(|x: u8| x))]);
    let l = liste_fuer(&p);
    let n = p.len() / 2;
    assert!(laden_von(&ort, (p, n), l).is_err());
    unveraendert(&o, &ort);
}

#[test]
fn zu_grosses_paket_wird_abgelehnt() {
    let s = server(HashMap::from([("/x".to_string(), voll(vec![0; 5000]))]));
    let adresse = s.q.api.replace("/latest", "/x");
    assert!(s.q.holen(&adresse, 4999).unwrap().read_to_end(&mut vec![]).is_err());
    assert!(s.q.holen(&adresse, 5000).unwrap().read_to_end(&mut vec![]).is_ok());
}

#[test]
fn archiv_schreibt_nie_ausserhalb() {
    let (o, ort) = umgebung("pfade");
    let p = paket(&[("../../boese.txt", b"x"), ("/tmp/stimmpult-boese.txt", b"x"), ("stimmpult/../../boese.txt", b"x")]);
    assert!(laden_von(&ort, voll(p.clone()), liste_fuer(&p)).is_err());
    unveraendert(&o, &ort);
    assert!(!o.0.join("boese.txt").exists() && !o.0.parent().unwrap().join("boese.txt").exists());
    assert!(!Path::new("/tmp/stimmpult-boese.txt").exists());
}

#[test]
fn nicht_startfaehige_datei_wird_gesperrt() {
    let (o, ort) = umgebung("kaputt");
    let p = paket(&[(IM_PAKET, b"kein Programm")]);
    let e = laden_von(&ort, voll(p.clone()), liste_fuer(&p)).unwrap_err();
    assert!(e.contains("übersprungen"), "{e}");
    assert_eq!(ort.laden().gesperrt, ["9.9.9"]);
    unveraendert(&o, &ort);
}

#[test]
fn nur_einer_laedt() {
    let (_o, ort) = umgebung("sperre");
    let s = ort.sperre("laden.sperre").unwrap();
    let e = laden_von(&ort, voll("x"), None).unwrap_err();
    assert!(e.contains("anderes Stimmpult"), "{e}");
    drop(s);
    assert!(!ort.wird_eingespielt());
    let s = ort.sperre("einspielen.sperre").unwrap();
    assert!(ort.wird_eingespielt());
    drop(s);
    assert!(!ort.wird_eingespielt());
}

#[test]
fn tausch_und_rueckweg() {
    let (_o, ort) = umgebung("tausch");
    let (neu, vorher, weg) = (ort.datei("neu"), ort.datei("vorher"), ort.datei("weg"));
    fs::write(&neu, "neu").unwrap();
    fs::write(&vorher, "uralt").unwrap();
    ersetzen(&neu, &ort.exe, &vorher, &weg).unwrap();
    assert_eq!((fs::read(&ort.exe).unwrap(), fs::read(&vorher).unwrap()), (b"neu".to_vec(), b"alt".to_vec()));
    assert!(!neu.exists());
    assert!(zurueckholen(&ort, "9.9.9"));
    assert_eq!(fs::read(&ort.exe).unwrap(), b"alt");
    assert_eq!(ort.laden().gesperrt, ["9.9.9"]);
}

#[test]
fn unterbrochene_updates_beim_start() {
    let (_o, ort) = umgebung("start");
    let mut frei = 0;
    let mut start = || beim_start(&ort, true, &mut || frei += 1);
    // Vor dem Tausch unterbrochen: die Vormerkung verschwindet einfach
    ort.aendern(|z| z.probe = Some(Probe { version: "9.9.9".into(), starts: 0 })).unwrap();
    assert_eq!(start(), Ergebnis::Weiter);
    assert_eq!(ort.laden().probe, None);
    // Nach dem Tausch unterbrochen: Der nächste Start ist die Probe, mit Lebenszeichen ist alles gut
    ort.aendern(|z| z.probe = Some(Probe { version: eigene_version().into(), starts: 0 })).unwrap();
    assert_eq!(start(), Ergebnis::Weiter);
    assert_eq!(ort.laden().probe.unwrap().starts, 1);
    assert_eq!(lebenszeichen(&ort), Some((format!("Aktualisiert auf Version {}", eigene_version()), true)));
    assert_eq!(lebenszeichen(&ort), None, "nur einmal anzeigen");
    // Bereitgelegte Datei inzwischen verändert: verwerfen, nichts tauschen
    fs::write(ort.datei("neu"), "verfälscht").unwrap();
    ort.aendern(|z| z.bereit = Some(Bereit { version: "9.9.9".into(), sha256: "0".repeat(64) })).unwrap();
    assert_eq!(start(), Ergebnis::Weiter);
    assert!(!ort.datei("neu").exists());
    // Ältere Version bereitgelegt: nie zurückstufen
    fs::write(ort.datei("neu"), "alt").unwrap();
    let sha256 = summe(&ort.datei("neu")).unwrap();
    ort.aendern(|z| z.bereit = Some(Bereit { version: "0.0.1".into(), sha256 })).unwrap();
    assert_eq!(start(), Ergebnis::Weiter);
    assert_eq!((fs::read(&ort.exe).unwrap(), ort.laden().bereit), (b"alt".to_vec(), None));
    assert_eq!(frei, 0);
}

/// Fragt wirklich bei GitHub nach: cargo test -- --ignored echtes_github
#[test]
#[ignore]
fn echtes_github() {
    let q = Quelle::github();
    let v = q.neueste(Version([0, 0, 1]));
    println!("GitHub meldet: {v:?}");
    assert!(v.is_ok());
    let mut t = String::new();
    q.holen(&format!("{}/v0.2.0/{SUMMEN}", q.dateien), 64 << 10).unwrap().read_to_string(&mut t).unwrap();
    println!("{t}");
    assert_eq!(t.lines().count(), 2);
    // Falsches Zertifikat wird abgelehnt
    assert!(q.holen("https://wrong.host.badssl.com/", 1000).is_err());
    assert!(q.holen("https://expired.badssl.com/", 1000).is_err());
}
