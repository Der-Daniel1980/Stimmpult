//! Zugriff auf Mikrofone und Ausgabegeräte, je Betriebssystem eine Datei mit denselben Funktionen.

#[cfg(windows)]
mod exklusiv;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;

pub use system::{ausgang_oeffnen, eingang_oeffnen, liste, vorbereiten};
#[cfg(target_os = "linux")]
pub use system::modul_laden;

#[derive(Clone, Debug, PartialEq)]
pub struct Geraet {
    pub id: String,
    pub name: String,
    /// Virtuelles Gerät, das anderen Programmen als Mikrofon dient
    pub virtuell: bool,
    /// Name des Mikrofons, das man in Discord auswählt (nur bei virtuellen Ausgängen)
    pub gegenstueck: Option<String>,
    pub standard: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Liste {
    pub ein: Vec<Geraet>,
    pub aus: Vec<Geraet>,
}

/// Bekommt die Abtastrate und liefert die Funktion, die jedes Mono-Paket verarbeitet.
pub type EinBauer = Box<dyn FnOnce(u32) -> Box<dyn FnMut(&mut [f32]) + Send> + Send>;
pub type AusBauer = Box<dyn FnOnce(u32) -> Box<dyn FnMut(&mut [f32]) + Send> + Send>;
pub type Fehler = Box<dyn Fn(String) + Send + Sync>;

/// Ein laufendes Gerät. Beim Verwerfen hört es auf.
pub struct Strom {
    pub rate: u32,
    _halter: Box<dyn std::any::Any>,
}
