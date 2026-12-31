//! Updater über die GitHub-Releases dieses Projekts.
//!
//! Ablauf: Im Hintergrund suchen, laden, gegen SHA256SUMS prüfen und die neue Programmdatei im Ordner
//! „Stimmpult-Update“ neben dem Programm bereitlegen. Eingespielt wird erst beim nächsten Start oder auf
//! Knopfdruck, und zwar von der alten, bewährten Version: Sie tauscht die Datei, startet die neue und wartet
//! auf deren Lebenszeichen. Bleibt es aus, stellt sie sich selbst wieder her und sperrt die neue Version.
//!
//! Der Tausch ist ein einziger Schritt (siehe [`ersetzen`]): Auch bei Stromausfall liegt unter dem gewohnten
//! Namen immer ein vollständiges Programm.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BESITZER_REPO: &str = "Der-Daniel1980/Stimmpult";
pub const SEITE: &str = "https://github.com/Der-Daniel1980/Stimmpult/releases/latest";

/// Dateiname im Release und Pfad des Programms darin. Muss zu tools/fertigstellen.sh passen.
const PAKET: &str = if cfg!(windows) { "Stimmpult-windows-x64.zip" } else { "stimmpult-linux-x64.tar.gz" };
const IM_PAKET: &str = if cfg!(windows) { "Stimmpult/Stimmpult.exe" } else { "stimmpult/stimmpult" };
const SUMMEN: &str = "SHA256SUMS";

const MAX_PAKET: u64 = 60 << 20;
const MAX_PROGRAMM: u64 = 150 << 20;
const TAG: Duration = Duration::from_secs(24 * 3600);
const STUNDE: Duration = Duration::from_secs(3600);
/// So lange darf die neue Version bis zum ersten Lebenszeichen brauchen
const GEDULD: Duration = Duration::from_secs(45);

/// Mit diesem Argument meldet das Programm nur seine Version und beendet sich
pub const SELBSTTEST: &str = "--selbsttest";
/// Kennzeichnet den ersten, überwachten Start einer neuen Version
pub const NACH_UPDATE: &str = "--nach-update";

// ---------- Version ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    /// Nur „1.2.3“ oder „v1.2.3“. Alles andere, etwa „1.2.3-beta“, gilt nicht als Version.
    pub fn lesen(t: &str) -> Option<Version> {
        let mut v = [0; 3];
        let mut teile = t.strip_prefix('v').unwrap_or(t).split('.');
        for z in &mut v {
            let teil = teile.next()?;
            if teil.is_empty() || teil.len() > 6 || !teil.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *z = teil.parse().ok()?;
        }
        teile.next().is_none().then_some(Version(v))
    }

    pub fn eigene() -> Version {
        Version::lesen(eigene_version()).unwrap()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0[0], self.0[1], self.0[2])
    }
}

/// Die Version steht nur in Cargo.toml. Prüfbauten dürfen sich als andere Version ausgeben.
pub fn eigene_version() -> &'static str {
    #[cfg(feature = "testbau")]
    if let Some(v) = option_env!("STIMMPULT_TESTVERSION") {
        return v;
    }
    env!("CARGO_PKG_VERSION")
}

// ---------- Netz ----------

#[derive(Clone)]
struct Quelle {
    api: String,
    dateien: String,
    nur_https: bool,
}

impl Quelle {
    fn github() -> Quelle {
        #[cfg(feature = "testbau")]
        if let Ok(s) = std::env::var("STIMMPULT_TESTSERVER") {
            return Quelle { api: format!("{s}/latest"), dateien: format!("{s}/download"), nur_https: false };
        }
        Quelle {
            api: format!("https://api.github.com/repos/{BESITZER_REPO}/releases/latest"),
            dateien: format!("https://github.com/{BESITZER_REPO}/releases/download"),
            nur_https: true,
        }
    }

    fn holen(&self, adresse: &str, grenze: u64) -> Result<impl Read + use<>, String> {
        let netz: ureq::Agent = ureq::Agent::config_builder()
            .https_only(self.nur_https)
            .user_agent(kennung())
            .max_redirects(5)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_global(Some(Duration::from_secs(900)))
            .build()
            .into();
        let antwort = netz.get(adresse).call().map_err(|e| match e {
            ureq::Error::StatusCode(c) => format!("GitHub antwortet mit Fehler {c}"),
            e => format!("GitHub ist nicht erreichbar ({e})"),
        })?;
        Ok(antwort.into_body().into_with_config().limit(grenze).reader())
    }

    /// Das neueste Release, falls es eine echte, höhere Version ist
    fn neueste(&self, eigene: Version) -> Result<Option<Version>, String> {
        #[derive(Deserialize)]
        struct Datei {
            name: String,
        }
        #[derive(Deserialize)]
        struct Release {
            tag_name: String,
            #[serde(default)]
            draft: bool,
            #[serde(default)]
            prerelease: bool,
            #[serde(default)]
            assets: Vec<Datei>,
        }
        let mut text = Vec::new();
        self.holen(&self.api, 4 << 20)?.read_to_end(&mut text).map_err(|e| format!("Antwort von GitHub abgebrochen ({e})"))?;
        let r: Release = serde_json::from_slice(&text).map_err(|_| "Unverständliche Antwort von GitHub".to_string())?;
        let Some(v) = Version::lesen(&r.tag_name).filter(|v| r.tag_name.starts_with('v') && *v > eigene) else {
            return Ok(None);
        };
        let da = |n: &str| r.assets.iter().any(|a| a.name == n);
        if r.draft || r.prerelease || !da(PAKET) {
            return Ok(None);
        }
        if !da(SUMMEN) {
            return Err(format!("Version {v} hat keine Prüfsummen und wird nicht geladen"));
        }
        Ok(Some(v))
    }
}

fn kennung() -> String {
    format!("Stimmpult/{}", eigene_version())
}

fn hex(h: impl AsRef<[u8]>) -> String {
    h.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn summe(pfad: &Path) -> io::Result<String> {
    let mut h = Sha256::new();
    let mut f = File::open(pfad)?;
    let mut puffer = vec![0; 1 << 16];
    loop {
        match f.read(&mut puffer)? {
            0 => return Ok(hex(h.finalize())),
            n => h.update(&puffer[..n]),
        }
    }
}

/// Sucht die Zeile „<64 Hexziffern>  name“ (auch „*name“)
fn summe_aus(liste: &str, name: &str) -> Option<String> {
    liste.lines().find_map(|z| {
        let (s, n) = z.trim().split_once(char::is_whitespace)?;
        let n = n.trim_start();
        let gut = n.strip_prefix('*').unwrap_or(n) == name && s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        gut.then(|| s.to_ascii_lowercase())
    })
}

// ---------- Dateien ----------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Bereit {
    version: String,
    sha256: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Probe {
    version: String,
    /// Unbeaufsichtigte Starts ohne Lebenszeichen
    starts: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Zustand {
    bereit: Option<Bereit>,
    /// Eingespielt, hat sich aber noch nicht gemeldet
    probe: Option<Probe>,
    /// Einmal anzeigen: Diese Version ließ sich nicht einspielen
    gescheitert: Option<String>,
    gesperrt: Vec<String>,
    fehlversuche: u32,
}

/// Das Programm und sein Update-Ordner daneben. Der Pfad wird beim Start einmal bestimmt, denn unter Linux
/// zeigt `current_exe` nach dem Tausch auf die alte Datei.
#[derive(Clone)]
pub struct Ort {
    exe: PathBuf,
    ordner: PathBuf,
}

impl Ort {
    pub fn hier() -> Option<Ort> {
        std::env::current_exe().ok().and_then(Ort::von)
    }

    /// Startet das Programm unter seinem gewohnten Namen neu
    pub fn programm_starten(&self) {
        let _ = Command::new(&self.exe).spawn();
    }

    fn von(exe: PathBuf) -> Option<Ort> {
        let ordner = exe.parent()?.join("Stimmpult-Update");
        exe.file_stem()?;
        Some(Ort { exe, ordner })
    }

    /// Etwa „Stimmpult-neu.exe“ im Update-Ordner
    fn datei(&self, zusatz: &str) -> PathBuf {
        let mut n = self.exe.file_stem().unwrap().to_os_string();
        n.push(format!("-{zusatz}"));
        if let Some(e) = self.exe.extension() {
            n.push(".");
            n.push(e);
        }
        self.ordner.join(n)
    }

    fn laden(&self) -> Zustand {
        fs::read(self.ordner.join("zustand.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn sichern(&self, z: &Zustand) -> io::Result<()> {
        let neu = self.ordner.join("zustand.neu");
        let mut f = File::create(&neu)?;
        f.write_all(&serde_json::to_vec_pretty(z)?)?;
        f.sync_all()?;
        drop(f);
        geduldig(|| fs::rename(&neu, self.ordner.join("zustand.json")))
    }

    fn aendern(&self, f: impl FnOnce(&mut Zustand)) -> io::Result<Zustand> {
        let mut z = self.laden();
        f(&mut z);
        self.sichern(&z)?;
        Ok(z)
    }

    /// Darf hier ohne zusätzliche Rechte getauscht werden? Aus einem Paket installiert: Sache der Paketverwaltung.
    fn beschreibbar(&self) -> bool {
        if self.exe.starts_with("/usr") && !self.exe.starts_with("/usr/local") {
            return false;
        }
        let probe = self.exe.with_file_name(format!("stimmpult-schreibprobe-{}", std::process::id()));
        let gut = fs::write(&probe, b"").is_ok();
        fs::remove_file(&probe).is_ok() && gut && fs::create_dir_all(&self.ordner).is_ok()
    }

    /// Sperre über alle laufenden Programme hinweg; endet auch bei einem Absturz von selbst
    fn sperre(&self, name: &str) -> Option<File> {
        let f = File::create(self.ordner.join(name)).ok()?;
        f.try_lock().ok()?;
        Some(f)
    }

    /// Tauscht gerade ein anderes Stimmpult dieses Programm aus?
    pub fn wird_eingespielt(&self) -> bool {
        self.ordner.is_dir() && File::open(self.ordner.join("einspielen.sperre")).is_ok_and(|f| matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
    }

    fn sperren(&self, v: &str) {
        let _ = self.aendern(|z| {
            z.gesperrt.retain(|x| x != v);
            z.gesperrt.push(v.into());
            z.gescheitert = Some(v.into());
            z.bereit = None;
            z.probe = None;
            z.fehlversuche = 0;
        });
        let _ = fs::remove_file(self.datei("neu"));
    }

    /// Reste abgebrochener Downloads
    fn aufraeumen(&self) {
        for n in ["geladen.teil", "zustand.neu"] {
            let _ = fs::remove_file(self.ordner.join(n));
        }
        for n in ["neu-teil", "verworfen", "weg"] {
            let _ = fs::remove_file(self.datei(n));
        }
    }
}

/// Virenscanner halten frische Dateien gern kurz fest, darum einige Male versuchen
fn geduldig(f: impl Fn() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..20 {
        if f().is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    f()
}

/// Legt `quelle` unter dem Namen `exe` ab und hebt das bisherige Programm als `sicherung` auf.
///
/// Zuerst bekommt das laufende Programm einen zweiten Namen (fester Verweis), dann ersetzt ein einziges
/// Umbenennen den ersten. Windows erlaubt das bei einer laufenden EXE nur, weil es den zweiten Namen gibt.
fn ersetzen(quelle: &Path, exe: &Path, sicherung: &Path, weg: &Path) -> io::Result<()> {
    if sicherung.exists() {
        geduldig(|| fs::remove_file(sicherung))?;
    }
    if fs::hard_link(exe, sicherung).is_err() {
        fs::copy(exe, sicherung)?;
        File::options().write(true).open(sicherung)?.sync_all()?;
    }
    let mut ergebnis = geduldig(|| fs::rename(quelle, exe));
    if cfg!(windows) && ergebnis.is_err() {
        // Laufwerk ohne feste Verweise (FAT, exFAT): hier geht es nur in zwei Schritten
        let _ = fs::remove_file(weg);
        fs::rename(exe, weg)?;
        ergebnis = fs::rename(quelle, exe);
        if ergebnis.is_err() {
            geduldig(|| fs::rename(weg, exe))?;
        }
    }
    #[cfg(unix)]
    if let Some(d) = exe.parent().and_then(|d| File::open(d).ok()) {
        let _ = d.sync_all();
    }
    ergebnis
}

/// Holt genau die eine Programmdatei aus dem Paket. Namen aus dem Archiv werden nie als Ziel benutzt,
/// deshalb kann es nichts außerhalb des Update-Ordners anlegen.
fn auspacken(paket: &Path, ziel: &Path) -> Result<(), String> {
    let f = |e: &dyn std::fmt::Display| format!("Das Paket ist beschädigt ({e})");
    let datei = File::open(paket).map_err(|e| f(&e))?;
    let schreiben = |r: &mut dyn Read| -> Result<(), String> {
        let mut aus = File::create(ziel).map_err(|e| f(&e))?;
        let n = io::copy(&mut r.take(MAX_PROGRAMM + 1), &mut aus).map_err(|e| f(&e))?;
        if n > MAX_PROGRAMM {
            return Err(f(&"Programmdatei zu groß"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            aus.set_permissions(fs::Permissions::from_mode(0o755)).map_err(|e| f(&e))?;
        }
        aus.sync_all().map_err(|e| f(&e))
    };
    if cfg!(windows) {
        let mut z = zip::ZipArchive::new(datei).map_err(|e| f(&e))?;
        let mut e = z.by_name(IM_PAKET).map_err(|e| f(&e))?;
        return if e.is_file() { schreiben(&mut e) } else { Err(f(&"keine Datei")) };
    }
    let mut t = tar::Archive::new(flate2::read::GzDecoder::new(datei));
    for e in t.entries().map_err(|e| f(&e))? {
        let mut e = e.map_err(|e| f(&e))?;
        if e.header().entry_type().is_file() && e.path().is_ok_and(|p| p == Path::new(IM_PAKET)) {
            return schreiben(&mut e);
        }
    }
    Err(f(&"Programmdatei fehlt"))
}

/// Startet die neue Datei nur zum Melden ihrer Version: Läuft sie auf diesem Rechner, und ist sie die richtige?
fn selbsttest(datei: &Path, v: Version) -> bool {
    let versuch = || -> Option<bool> {
        let mut kind = Command::new(datei).arg(SELBSTTEST).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let ende = Instant::now() + Duration::from_secs(30);
        loop {
            match kind.try_wait().ok()? {
                Some(s) => {
                    let mut t = String::new();
                    kind.stdout.take()?.read_to_string(&mut t).ok()?;
                    return Some(s.success() && t.trim() == format!("Stimmpult {v}"));
                }
                None if Instant::now() > ende => {
                    let _ = kind.kill();
                    let _ = kind.wait();
                    return Some(false);
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    };
    (0..3).find_map(|i| {
        std::thread::sleep(Duration::from_millis(300 * i));
        versuch()
    }) == Some(true)
}

// ---------- Laden ----------

fn herunterladen(ort: &Ort, q: &Quelle, v: Version, fortschritt: &dyn Fn(u64)) -> Result<(), String> {
    let _sperre = ort.sperre("laden.sperre").ok_or("Ein anderes Stimmpult lädt gerade")?;
    ort.aufraeumen();
    let mut liste = String::new();
    q.holen(&format!("{}/v{v}/{SUMMEN}", q.dateien), 64 << 10)?.read_to_string(&mut liste).map_err(|e| format!("Prüfsummen nicht lesbar ({e})"))?;
    let soll = summe_aus(&liste, PAKET).ok_or("Für das Update gibt es keine Prüfsumme")?;

    let teil = ort.ordner.join("geladen.teil");
    let ergebnis = (|| {
        let mut r = q.holen(&format!("{}/v{v}/{PAKET}", q.dateien), MAX_PAKET)?;
        let mut aus = File::create(&teil).map_err(|e| format!("Update lässt sich nicht speichern ({e})"))?;
        let mut h = Sha256::new();
        let (mut puffer, mut n) = (vec![0; 1 << 16], 0);
        loop {
            let k = r.read(&mut puffer).map_err(|e| format!("Download abgebrochen ({e})"))?;
            if k == 0 {
                break;
            }
            h.update(&puffer[..k]);
            aus.write_all(&puffer[..k]).map_err(|e| format!("Update lässt sich nicht speichern ({e})"))?;
            n += k as u64;
            fortschritt(n);
        }
        drop(aus);
        if hex(h.finalize()) != soll {
            return Err("Die Prüfsumme des Updates stimmt nicht, es wurde gelöscht".to_string());
        }
        let (neu_teil, neu) = (ort.datei("neu-teil"), ort.datei("neu"));
        auspacken(&teil, &neu_teil)?;
        if !selbsttest(&neu_teil, v) {
            ort.sperren(&v.to_string());
            return Err(format!("Version {v} startet auf diesem Rechner nicht und wird übersprungen"));
        }
        let speichern = |e: io::Error| format!("Update lässt sich nicht speichern ({e})");
        let sha256 = summe(&neu_teil).map_err(speichern)?;
        geduldig(|| fs::rename(&neu_teil, &neu)).map_err(speichern)?;
        ort.aendern(|z| {
            z.bereit = Some(Bereit { version: v.to_string(), sha256 });
            z.fehlversuche = 0;
        }).map_err(speichern)?;
        Ok(())
    })();
    ort.aufraeumen();
    ergebnis
}

// ---------- Einspielen ----------

#[derive(Debug, PartialEq)]
pub enum Ergebnis {
    /// Nichts zu tun oder zurück auf der alten Version: normal weitermachen
    Weiter,
    /// Eine andere Version läuft jetzt; dieses Programm soll sich beenden
    Beenden,
}

/// Beim Start, solange noch kein Fenster offen ist. `loslassen` gibt die Sperre gegen Doppelstart frei,
/// damit die neue Version sie übernehmen kann.
pub fn beim_start(ort: &Ort, automatisch: bool, loslassen: &mut dyn FnMut()) -> Ergebnis {
    let z = ort.laden();
    if let Some(p) = z.probe {
        let Some(_sperre) = ort.sperre("einspielen.sperre") else { return Ergebnis::Weiter };
        if p.version != eigene_version() {
            // Unterbrochen, bevor getauscht wurde
            let _ = ort.aendern(|z| z.probe = None);
        } else if p.starts == 0 {
            // Unterbrochen nach dem Tausch: Dieser Start zählt als Probe ohne Aufsicht
            let _ = ort.aendern(|z| z.probe = Some(Probe { starts: 1, ..p }));
            return Ergebnis::Weiter;
        } else {
            // Beim letzten Mal kam kein Lebenszeichen: zurück zur alten Version
            let zurueck = zurueckholen(ort, &p.version);
            loslassen();
            drop(_sperre);
            if zurueck && Command::new(&ort.exe).spawn().is_ok() {
                return Ergebnis::Beenden;
            }
            return Ergebnis::Weiter;
        }
    }
    if automatisch { einspielen(ort, loslassen) } else { Ergebnis::Weiter }
}

fn zurueckholen(ort: &Ort, v: &str) -> bool {
    let vorher = ort.datei("vorher");
    let gut = vorher.is_file() && ersetzen(&vorher, &ort.exe, &ort.datei("verworfen"), &ort.datei("weg")).is_ok();
    ort.sperren(v);
    gut
}

/// Spielt ein bereitliegendes Update ein und überwacht den ersten Start der neuen Version.
pub fn einspielen(ort: &Ort, loslassen: &mut dyn FnMut()) -> Ergebnis {
    let Some(b) = ort.laden().bereit else { return Ergebnis::Weiter };
    let (Some(_s), Some(_l)) = (ort.sperre("einspielen.sperre"), ort.sperre("laden.sperre")) else { return Ergebnis::Weiter };
    let neu = ort.datei("neu");
    let v = Version::lesen(&b.version).filter(|v| *v > Version::eigene() && !ort.laden().gesperrt.contains(&b.version));
    let (Some(v), Ok(true)) = (v, summe(&neu).map(|s| s == b.sha256)) else {
        let _ = fs::remove_file(&neu);
        let _ = ort.aendern(|z| z.bereit = None);
        return Ergebnis::Weiter;
    };
    if !selbsttest(&neu, v) {
        ort.sperren(&b.version);
        return Ergebnis::Weiter;
    }
    let vormerken = ort.aendern(|z| z.probe = Some(Probe { version: b.version.clone(), starts: 0 }));
    if vormerken.is_err() || ersetzen(&neu, &ort.exe, &ort.datei("vorher"), &ort.datei("weg")).is_err() {
        let z = ort.aendern(|z| {
            z.probe = None;
            z.fehlversuche += 1;
        });
        if z.is_ok_and(|z| z.fehlversuche >= 3) {
            ort.sperren(&b.version);
        }
        return Ergebnis::Weiter;
    }

    loslassen();
    let gemeldet = || ort.laden().probe.is_none();
    if let Ok(mut kind) = Command::new(&ort.exe).arg(NACH_UPDATE).spawn() {
        let ende = Instant::now() + GEDULD;
        while Instant::now() < ende {
            let vorbei = !matches!(kind.try_wait(), Ok(None));
            if gemeldet() {
                return Ergebnis::Beenden;
            }
            if vorbei {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = kind.kill();
        let _ = kind.wait();
        if gemeldet() {
            return Ergebnis::Beenden;
        }
    }
    zurueckholen(ort, &b.version);
    Ergebnis::Weiter
}

/// Lebenszeichen, sobald das Fenster läuft. Liefert, was einmal angezeigt werden soll, und ob es etwas Gutes ist.
fn lebenszeichen(ort: &Ort) -> Option<(String, bool)> {
    let z = ort.laden();
    if z.probe.as_ref().is_some_and(|p| p.version == eigene_version()) {
        ort.aendern(|z| {
            z.probe = None;
            z.bereit = None;
            z.gescheitert = None;
            z.gesperrt.clear();
            z.fehlversuche = 0;
        }).ok()?;
        return Some((format!("Aktualisiert auf Version {}", eigene_version()), true));
    }
    let v = z.gescheitert?;
    ort.aendern(|z| z.gescheitert = None).ok()?;
    Some((format!("Version {v} ließ sich nicht einspielen. Stimmpult {} läuft weiter.", eigene_version()), false))
}

// ---------- Hintergrund ----------

#[derive(Clone, Debug, PartialEq)]
pub enum Lage {
    Ruhe,
    Sucht,
    Aktuell,
    /// Gefunden, aber noch nicht geladen, weil die Automatik aus ist
    Verfuegbar(Version),
    /// Mit geladenen Bytes
    Laedt(Version, u64),
    Bereit(Version),
    /// Hier darf das Programm sich nicht selbst ersetzen
    Hinweis(Version),
    Fehler(String),
}

enum Befehl {
    Suchen,
    Laden(Version),
}

pub struct Updater {
    lage: Arc<Mutex<Lage>>,
    automatisch: Arc<AtomicBool>,
    befehl: Option<Sender<Befehl>>,
    ort: Option<Ort>,
}

impl Updater {
    /// Ohne Hintergrundarbeit, für Prüfungen der Oberfläche
    pub fn ruhend() -> Updater {
        Updater { lage: Arc::new(Mutex::new(Lage::Ruhe)), automatisch: Default::default(), befehl: None, ort: None }
    }

    pub fn starten(ort: Ort, automatisch: bool) -> Updater {
        let mut u = Updater::ruhend();
        u.automatisch.store(automatisch, Relaxed);
        let (tx, rx) = channel();
        u.befehl = Some(tx);
        u.ort = Some(ort.clone());
        let a = Arbeiter { ort, q: Quelle::github(), lage: u.lage.clone(), automatisch: u.automatisch.clone() };
        let _ = std::thread::Builder::new().name("Updater".into()).spawn(move || a.laufen(rx));
        u
    }

    pub fn lage(&self) -> Lage {
        self.lage.lock().unwrap().clone()
    }

    pub fn automatisch(&self, an: bool) {
        self.automatisch.store(an, Relaxed);
    }

    pub fn suchen(&self) {
        self.senden(Befehl::Suchen);
    }

    pub fn laden(&self, v: Version) {
        self.senden(Befehl::Laden(v));
    }

    fn senden(&self, b: Befehl) {
        if let Some(t) = &self.befehl {
            let _ = t.send(b);
        }
    }

    pub fn lebenszeichen(&self) -> Option<(String, bool)> {
        self.ort.as_ref().and_then(lebenszeichen)
    }
}

struct Arbeiter {
    ort: Ort,
    q: Quelle,
    lage: Arc<Mutex<Lage>>,
    automatisch: Arc<AtomicBool>,
}

impl Arbeiter {
    fn setzen(&self, l: Lage) {
        *self.lage.lock().unwrap() = l;
    }

    fn bereit(&self) -> Option<Version> {
        self.ort.laden().bereit.and_then(|b| Version::lesen(&b.version)).filter(|v| *v > Version::eigene())
    }

    fn laufen(&self, rx: Receiver<Befehl>) {
        if let Some(v) = self.bereit() {
            self.setzen(Lage::Bereit(v));
        }
        let mut dran = Instant::now() + Duration::from_secs(if cfg!(feature = "testbau") { 1 } else { 10 });
        loop {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Befehl::Suchen) => {
                    self.suchen(true);
                }
                Ok(Befehl::Laden(v)) => {
                    self.laden(v, true);
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.automatisch.load(Relaxed) && Instant::now() >= dran {
                        // Ohne Verbindung nach einer Stunde wieder, sonst erst am nächsten Tag
                        dran = Instant::now() + if self.suchen(false) { TAG } else { STUNDE };
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Fehler zeigt nur die Suche von Hand; im Hintergrund bleibt es still.
    fn fehler(&self, e: String, von_hand: bool) -> bool {
        self.setzen(match self.bereit() {
            _ if von_hand => Lage::Fehler(e),
            Some(v) => Lage::Bereit(v),
            None => Lage::Ruhe,
        });
        false
    }

    fn suchen(&self, von_hand: bool) -> bool {
        self.setzen(Lage::Sucht);
        let v = match self.q.neueste(Version::eigene()) {
            Err(e) => return self.fehler(e, von_hand),
            Ok(None) => {
                self.setzen(self.bereit().map_or(Lage::Aktuell, Lage::Bereit));
                return true;
            }
            Ok(Some(v)) => v,
        };
        if self.ort.laden().gesperrt.contains(&v.to_string()) {
            self.fehler(format!("Version {v} ließ sich hier nicht starten und wird übersprungen"), von_hand);
        } else if self.bereit().is_some_and(|b| b >= v) {
            self.setzen(Lage::Bereit(v));
        } else if !self.ort.beschreibbar() {
            self.setzen(Lage::Hinweis(v));
        } else if self.automatisch.load(Relaxed) {
            return self.laden(v, von_hand);
        } else {
            self.setzen(Lage::Verfuegbar(v));
        }
        true
    }

    fn laden(&self, v: Version, von_hand: bool) -> bool {
        self.setzen(Lage::Laedt(v, 0));
        match herunterladen(&self.ort, &self.q, v, &|n| self.setzen(Lage::Laedt(v, n))) {
            Ok(()) => {
                self.setzen(Lage::Bereit(v));
                true
            }
            Err(e) => self.fehler(e, von_hand),
        }
    }
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
