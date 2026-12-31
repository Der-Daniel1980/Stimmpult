//! Spielt Updates mit echten Programmen gegen einen lokalen Server durch. Aufruf über tools/updateprobe.sh.
//! Braucht im angegebenen Ordner die Prüfbauten 9.0.0 (alt), 9.1.0 (neu), 9.2.0 (stürzt beim Start ab),
//! 9.3.0 (bleibt hängen) und 9.4.0 (scheitert schon am Selbsttest).
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WIN: bool = cfg!(windows);
const PAKET: &str = if WIN { "Stimmpult-windows-x64.zip" } else { "stimmpult-linux-x64.tar.gz" };
const EINSTELLUNGEN: &str = r#"{"mikrofon":"pruef","ausgabe":"pruef","mithoer_geraet":"pruef","regler":{"komp_db":-33.0}}"#;

fn endung(n: &str) -> String {
    if WIN { format!("{n}.exe") } else { n.into() }
}

fn packen(programm: &[u8]) -> Vec<u8> {
    let mut aus = Vec::new();
    if WIN {
        let mut z = zip::ZipWriter::new(Cursor::new(&mut aus));
        z.start_file("Stimmpult/Stimmpult.exe", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(programm).unwrap();
        z.finish().unwrap();
    } else {
        let mut t = tar::Builder::new(flate2::write::GzEncoder::new(&mut aus, flate2::Compression::fast()));
        let mut h = tar::Header::new_gnu();
        h.set_size(programm.len() as u64);
        h.set_mode(0o755);
        t.append_data(&mut h, "stimmpult/stimmpult", programm).unwrap();
        t.into_inner().unwrap().finish().unwrap();
    }
    aus
}

struct Fall {
    name: String,
    bauten: PathBuf,
    ordner: PathBuf,
    exe: PathBuf,
    server: String,
    abrufe: Arc<Mutex<Vec<String>>>,
    probleme: Vec<String>,
}

impl Fall {
    fn neu(bauten: &Path, name: &str, angebot: &str) -> Fall {
        let ordner = std::env::temp_dir().join(format!("stimmpult-probe-{}-{name}", std::process::id()));
        fs::create_dir_all(ordner.join("daten/Aufnahmen")).unwrap();
        fs::write(ordner.join("daten/einstellungen.json"), EINSTELLUNGEN).unwrap();
        fs::write(ordner.join("daten/Aufnahmen/Aufnahme-001-original.wav"), "meine Aufnahme").unwrap();
        let exe = ordner.join(endung(&format!("sp{name}")));
        fs::copy(bauten.join(endung("9.0.0")), &exe).unwrap();

        let programm = fs::read(bauten.join(endung(angebot))).unwrap();
        let paket = packen(&programm);
        let summe: String = Sha256::digest(&paket).iter().map(|b| format!("{b:02x}")).collect();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", l.local_addr().unwrap());
        let abrufe: Arc<Mutex<Vec<String>>> = Default::default();
        let (a, v) = (abrufe.clone(), angebot.to_string());
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut zeile = String::new();
                let mut r = BufReader::new(c.try_clone().unwrap());
                let _ = r.read_line(&mut zeile);
                let mut rest = String::new();
                while r.read_line(&mut rest).is_ok_and(|n| n > 2) {}
                let pfad = zeile.split(' ').nth(1).unwrap_or("").to_string();
                let b = match pfad.rsplit('/').next().unwrap() {
                    "latest" => format!(r#"{{"tag_name":"v{v}","assets":[{{"name":"{PAKET}"}},{{"name":"SHA256SUMS"}}]}}"#).into_bytes(),
                    "SHA256SUMS" => format!("{summe}  {PAKET}\n").into_bytes(),
                    _ => paket.clone(),
                };
                a.lock().unwrap().push(pfad);
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).and_then(|_| c.write_all(&b));
            }
        });
        Fall { name: name.into(), bauten: bauten.into(), ordner, exe, server, abrufe, probleme: vec![] }
    }

    fn befehl(&self) -> Command {
        let mut c = Command::new(&self.exe);
        c.env("STIMMPULT_DATEN", self.ordner.join("daten")).env("STIMMPULT_TESTSERVER", &self.server).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    fn starten(&self) -> Child {
        self.befehl().spawn().unwrap()
    }

    fn pruefe(&mut self, was: &str, ok: bool) {
        println!("{} {:<11} {was}", if ok { "OK    " } else { "FEHLER" }, self.name);
        if !ok {
            println!("       Zustand: {}", fs::read_to_string(self.ordner.join("Stimmpult-Update/zustand.json")).unwrap_or_default());
            self.probleme.push(was.into());
        }
    }

    fn bis(&self, sek: u64, f: impl Fn(&Fall) -> bool) -> bool {
        let ende = Instant::now() + Duration::from_secs(sek);
        while Instant::now() < ende {
            if f(self) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        f(self)
    }

    fn zustand(&self) -> serde_json::Value {
        fs::read(self.ordner.join("Stimmpult-Update/zustand.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn ist(&self, v: &str) -> bool {
        fs::read(&self.exe).ok() == fs::read(self.bauten.join(endung(v))).ok()
    }

    fn laufende(&self) -> usize {
        let n = self.exe.file_name().unwrap().to_str().unwrap();
        let o = if WIN { Command::new("tasklist").args(["/FI", &format!("IMAGENAME eq {n}"), "/FO", "CSV", "/NH"]).output() } else { Command::new("ps").args(["-C", n, "-o", "stat="]).output() }.unwrap();
        String::from_utf8_lossy(&o.stdout).lines().filter(|z| if WIN { z.contains(n) } else { !z.starts_with('Z') }).count()
    }

    fn abschiessen(&self) {
        let n = self.exe.file_name().unwrap().to_str().unwrap();
        // Mehrmals: Ein Vorgänger kann im selben Augenblick noch die neue Version gestartet haben
        self.bis(15, |s| {
            let _ = if WIN { Command::new("taskkill").args(["/F", "/IM", n]).output() } else { Command::new("pkill").args(["-9", "-x", n]).output() };
            std::thread::sleep(Duration::from_millis(120));
            s.laufende() == 0
        });
    }

    /// Startet die alte Version und wartet, bis das Update bereitliegt
    fn bereitlegen(&mut self) {
        let mut k = self.starten();
        let da = self.bis(25, |s| s.zustand()["bereit"].is_object());
        self.pruefe("Update im Hintergrund geladen, laufendes Programm unverändert", da && self.ist("9.0.0") && matches!(k.try_wait(), Ok(None)));
        self.abschiessen();
        let _ = k.wait();
    }

    fn daten_unveraendert(&mut self) {
        let d = self.ordner.join("daten");
        let ok = fs::read_to_string(d.join("einstellungen.json")).is_ok_and(|t| t == EINSTELLUNGEN) && fs::read_to_string(d.join("Aufnahmen/Aufnahme-001-original.wav")).is_ok_and(|t| t == "meine Aufnahme");
        self.pruefe("Einstellungen und Aufnahmen Byte für Byte unverändert", ok);
    }

    fn pakete(&self) -> usize {
        self.abrufe.lock().unwrap().iter().filter(|p| p.ends_with(PAKET)).count()
    }

    fn ende(self) -> bool {
        self.abschiessen();
        let _ = fs::remove_dir_all(&self.ordner);
        self.probleme.is_empty()
    }
}

fn normal(b: &Path) -> bool {
    let mut f = Fall::neu(b, "normal", "9.1.0");
    f.bereitlegen();
    let mut k = f.starten();
    let da = f.bis(30, |s| s.ist("9.1.0") && s.zustand()["probe"].is_null() && s.zustand()["bereit"].is_null());
    f.pruefe("Beim nächsten Start eingespielt, neue Version hat sich gemeldet", da);
    std::thread::sleep(Duration::from_secs(2));
    let vorbei = f.laufende() == 1 && k.try_wait().is_ok_and(|s| s.is_some_and(|s| s.success()));
    f.pruefe("Alte Version beendet, genau eine läuft", vorbei);
    let v = f.ordner.join("Stimmpult-Update").join(endung("spnormal-vorher"));
    f.pruefe("Alte Version aufgehoben", fs::read(v).ok() == fs::read(b.join(endung("9.0.0"))).ok());
    std::thread::sleep(Duration::from_secs(3));
    f.pruefe("Neue Version läuft weiter und lädt nichts erneut", f.laufende() == 1 && f.pakete() == 1);
    f.daten_unveraendert();
    f.ende()
}

fn knopf(b: &Path) -> bool {
    let mut f = Fall::neu(b, "knopf", "9.1.0");
    let mut k = f.befehl().env("STIMMPULT_TESTKNOPF", "1").spawn().unwrap();
    let da = f.bis(40, |s| s.ist("9.1.0") && s.zustand()["probe"].is_null());
    f.pruefe("„Jetzt aktualisieren“: laden, schließen, tauschen, neu starten", da);
    let ok = f.bis(5, |s| s.laufende() == 1);
    let gleich = k.try_wait();
    std::thread::sleep(Duration::from_secs(2));
    let (spaeter, n) = (k.try_wait(), f.laufende());
    f.pruefe(&format!("Danach läuft genau die neue Version (alte: {gleich:?}, nach 2 s {spaeter:?}; laufend: {n})"), ok && n == 1 && matches!(spaeter, Ok(Some(_))));
    f.daten_unveraendert();
    f.ende()
}

/// Neue Version besteht den Selbsttest, startet aber nicht
fn rueckweg(b: &Path, name: &str, v: &str) -> bool {
    let mut f = Fall::neu(b, name, v);
    f.bereitlegen();
    let mut k = f.starten();
    let getauscht = f.bis(10, |s| s.ist(v));
    f.pruefe("Neue Version wurde eingesetzt", getauscht || v == "9.2.0");
    let da = f.bis(60, |s| s.ist("9.0.0") && s.zustand()["gesperrt"][0] == v);
    f.pruefe("Kein Lebenszeichen: alte Version automatisch zurück, neue gesperrt", da);
    // Das Fenster hat die Meldung abgeholt: die alte Version läuft wirklich
    let ok = f.bis(10, |s| s.zustand()["gescheitert"].is_null()) && k.try_wait().is_ok_and(|s| s.is_none()) && f.laufende() == 1;
    f.pruefe("Alte Version läuft weiter und zeigt die Meldung einmal", ok);
    std::thread::sleep(Duration::from_secs(4));
    f.pruefe("Gesperrte Version wird nicht erneut geladen", f.pakete() == 1 && f.abrufe.lock().unwrap().len() >= 4);
    f.daten_unveraendert();
    f.ende()
}

fn selbsttest(b: &Path) -> bool {
    let mut f = Fall::neu(b, "selbst", "9.4.0");
    let _k = f.starten();
    let ok = f.bis(25, |s| s.zustand()["gesperrt"][0] == "9.4.0");
    f.pruefe("Am Selbsttest gescheitert: nie eingesetzt, alte Version läuft", ok && f.ist("9.0.0") && f.laufende() == 1);
    f.ende()
}

/// Stromausfall direkt nach dem Tausch, und die neue Version ist auch noch kaputt
fn ohne_aufsicht(b: &Path) -> bool {
    let mut f = Fall::neu(b, "allein", "9.0.0");
    let u = f.ordner.join("Stimmpult-Update");
    fs::create_dir_all(&u).unwrap();
    fs::rename(&f.exe, u.join(endung("spallein-vorher"))).unwrap();
    fs::copy(b.join(endung("9.2.0")), &f.exe).unwrap();
    fs::write(u.join("zustand.json"), r#"{"probe":{"version":"9.2.0","starts":0}}"#).unwrap();
    let _ = f.starten().wait();
    let _ = f.starten().wait();
    let ok = f.bis(10, |s| s.ist("9.0.0") && s.laufende() == 1 && s.zustand()["gescheitert"].is_null());
    f.pruefe("Zweiter Start ohne Lebenszeichen holt die alte Version zurück und startet sie", ok && f.zustand()["gesperrt"][0] == "9.2.0");
    f.daten_unveraendert();
    f.ende()
}

/// Mitten im Einspielen hart abschießen, immer wieder zu anderer Zeit
fn abbruch(b: &Path) -> bool {
    let mut f = Fall::neu(b, "abbruch", "9.1.0");
    f.bereitlegen();
    let u = f.ordner.join("Stimmpult-Update");
    let (neu, z) = (u.join(endung("spabbruch-neu")), fs::read(u.join("zustand.json")).unwrap());
    let programm = fs::read(b.join(endung("9.1.0"))).unwrap();
    let (mut alt, mut getauscht, mut schlecht) = (0, 0, 0);
    for i in 0..30 {
        // Windows hält Dateien eines abgeschossenen Programms noch kurz fest
        assert!(f.bis(10, |s| fs::copy(b.join(endung("9.0.0")), &s.exe).is_ok() && fs::write(&neu, &programm).is_ok()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&neu, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(f.bis(10, |_| fs::write(u.join("zustand.json"), &z).is_ok()));
        let mut k = f.starten();
        std::thread::sleep(Duration::from_millis(5 + i * 13));
        f.abschiessen();
        let _ = k.wait();
        let o = Command::new(&f.exe).arg("--selbsttest").output();
        match o.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).as_deref() {
            Ok("Stimmpult 9.0.0") => alt += 1,
            Ok("Stimmpult 9.1.0") => getauscht += 1,
            _ => schlecht += 1,
        }
    }
    f.pruefe(&format!("30 harte Abbrüche: {alt}× alte, {getauscht}× neue Version, {schlecht}× nicht startfähig"), schlecht == 0 && alt > 0 && getauscht > 0);
    let _k = f.starten();
    let ok = f.bis(30, |s| s.ist("9.1.0") && s.zustand()["probe"].is_null() && s.laufende() == 1);
    f.pruefe("Danach geht es normal weiter", ok);
    f.daten_unveraendert();
    f.ende()
}

fn mehrfach(b: &Path) -> bool {
    let mut f = Fall::neu(b, "mehrfach", "9.1.0");
    f.bereitlegen();
    let _k: Vec<_> = (0..4).map(|_| f.starten()).collect();
    let ok = f.bis(30, |s| s.ist("9.1.0") && s.zustand()["probe"].is_null());
    std::thread::sleep(Duration::from_secs(2));
    let z = f.zustand();
    f.pruefe("Vier gleichzeitige Starts: einmal sauber eingespielt", ok && z["gesperrt"].as_array().is_some_and(|g| g.is_empty()) && z["fehlversuche"] == 0);
    f.ende()
}

fn nichts_zu_tun(b: &Path) -> bool {
    let mut f = Fall::neu(b, "gleich", "9.0.0");
    let _k = f.starten();
    let gefragt = f.bis(15, |s| !s.abrufe.lock().unwrap().is_empty());
    std::thread::sleep(Duration::from_secs(2));
    f.pruefe("Gleiche Version: gefragt, nichts geladen", gefragt && f.pakete() == 0 && f.ist("9.0.0"));
    f.abschiessen();
    let tot = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    f.server = format!("http://{tot}");
    let mut k = f.starten();
    std::thread::sleep(Duration::from_secs(5));
    f.pruefe("Kein Internet: läuft still weiter", k.try_wait().is_ok_and(|s| s.is_none()));
    f.daten_unveraendert();
    f.ende()
}

/// Ordner nicht beschreibbar: nur Hinweis
fn schreibschutz(b: &Path) -> bool {
    let mut f = Fall::neu(b, "schutz", "9.1.0");
    let o = f.ordner.to_str().unwrap().to_string();
    let rechte = |zu: bool| {
        if WIN {
            let a: &[&str] = if zu { &["/deny", "*S-1-1-0:(WD,AD)"] } else { &["/remove:d", "*S-1-1-0"] };
            Command::new("icacls").arg(&o).args(a).output().unwrap().status.success()
        } else {
            Command::new("chmod").arg(if zu { "555" } else { "755" }).arg(&o).status().unwrap().success()
        }
    };
    let zu = rechte(true) && fs::write(f.ordner.join("x"), "").is_err();
    let mut k = f.starten();
    let gefragt = f.bis(15, |s| !s.abrufe.lock().unwrap().is_empty());
    std::thread::sleep(Duration::from_secs(2));
    let ok = gefragt && f.pakete() == 0 && f.ist("9.0.0") && k.try_wait().is_ok_and(|s| s.is_none());
    f.pruefe("Ordner schreibgeschützt: nur suchen, nichts laden, läuft weiter", zu && ok);
    f.abschiessen();
    rechte(false);
    f.ende()
}

fn main() {
    let b = PathBuf::from(std::env::args().nth(1).expect("Ordner mit den Prüfbauten angeben"));
    let faelle: Vec<Box<dyn Fn(&Path) -> bool + Send>> = vec![
        Box::new(normal), Box::new(knopf), Box::new(|b| rueckweg(b, "absturz", "9.2.0")), Box::new(|b| rueckweg(b, "haenger", "9.3.0")),
        Box::new(selbsttest), Box::new(ohne_aufsicht), Box::new(abbruch), Box::new(mehrfach), Box::new(nichts_zu_tun), Box::new(schreibschutz),
    ];
    // Zum Nachforschen: nur den Knopf-Fall, so oft wie angegeben
    if let Some(n) = std::env::args().nth(2).and_then(|n| n.parse::<u32>().ok()) {
        let gut = (0..n).filter(|_| knopf(&b)).count();
        println!("{gut} von {n} gut");
        return;
    }
    // Je drei nebeneinander, damit sich die Fenster nicht gegenseitig ausbremsen
    let faelle = Arc::new(Mutex::new(faelle));
    let faeden: Vec<_> = (0..3).map(|_| {
        let (f, b) = (faelle.clone(), b.clone());
        std::thread::spawn(move || {
            let mut gut = true;
            loop {
                let Some(fall) = f.lock().unwrap().pop() else { return gut };
                gut &= fall(&b);
            }
        })
    }).collect();
    let gut = faeden.into_iter().map(|f| f.join().unwrap_or(false)).fold(true, |a, b| a & b);
    println!("{}", if gut { "ALLES OK" } else { "FEHLER GEFUNDEN" });
    std::process::exit(if gut { 0 } else { 1 });
}
