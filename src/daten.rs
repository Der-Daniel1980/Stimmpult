//! Einstellungen und Aufnahmen auf der Festplatte
use crate::dsp::{Kette, RATE, Regler};
use crate::motor::Wunsch;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Einstellungen {
    pub mikrofon: Option<String>,
    pub ausgabe: Option<String>,
    pub mithoer_geraet: Option<String>,
    pub regler: Regler,
    pub automatisch_aktualisieren: bool,
}

impl Default for Einstellungen {
    fn default() -> Self {
        Einstellungen { mikrofon: None, ausgabe: None, mithoer_geraet: None, regler: Regler::default(), automatisch_aktualisieren: true }
    }
}

impl Einstellungen {
    pub fn wunsch(&self) -> Wunsch {
        // Mithören startet immer aus, damit nichts überraschend aus den Lautsprechern kommt
        Wunsch { ein: self.mikrofon.clone(), aus: self.ausgabe.clone(), mithoer_geraet: self.mithoer_geraet.clone(), mithoeren: false }
    }
}

pub fn ordner() -> PathBuf {
    let env = |n: &str| std::env::var_os(n).filter(|x| !x.is_empty()).map(PathBuf::from);
    if let Some(p) = env("STIMMPULT_DATEN") {
        return p;
    }
    if cfg!(windows) {
        env("APPDATA").unwrap_or_default().join("Stimmpult")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config"))).unwrap_or_default().join("stimmpult")
    }
}

pub fn laden() -> Einstellungen {
    std::fs::read(ordner().join("einstellungen.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn sichern(e: &Einstellungen) -> std::io::Result<()> {
    let o = ordner();
    std::fs::create_dir_all(&o)?;
    // Erst daneben schreiben, dann umbenennen: ein Absturz hinterlässt nie eine halbe Datei
    let neu = o.join("einstellungen.neu");
    std::fs::write(&neu, serde_json::to_vec_pretty(e)?)?;
    std::fs::rename(neu, o.join("einstellungen.json"))
}

fn wav(pfad: &Path, daten: &[f32]) -> std::io::Result<()> {
    let n = daten.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + n as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + n).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&n.to_le_bytes());
    for x in daten {
        b.extend_from_slice(&((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(pfad, b)
}

/// Speichert die Testaufnahme einmal roh und einmal bearbeitet. Liefert den Ordner und die Nummer.
pub fn aufnahme_sichern(ziel: &Path, roh: &[f32], mut r: Regler) -> std::io::Result<u32> {
    std::fs::create_dir_all(ziel)?;
    let name = |n: u32, art: &str| ziel.join(format!("Aufnahme-{n:03}-{art}.wav"));
    let nr = (1..).find(|&n| !name(n, "original").exists() && !name(n, "bearbeitet").exists()).unwrap();
    r.original = false;
    let mut b = roh.to_vec();
    Kette::neu(r).verarbeiten(&mut b);
    wav(&name(nr, "original"), roh)?;
    wav(&name(nr, "bearbeitet"), &b)?;
    Ok(nr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn einstellungen_ueberstehen_neue_felder() {
        let e: Einstellungen = serde_json::from_str(r#"{"mikrofon":"x","regler":{"komp_db":-33.0}}"#).unwrap();
        assert_eq!(e.mikrofon.as_deref(), Some("x"));
        assert!(e.automatisch_aktualisieren);
        assert_eq!(e.regler, Regler { komp_db: -33.0, ..Default::default() });
        let hin = serde_json::to_vec(&e).unwrap();
        assert_eq!(serde_json::from_slice::<Einstellungen>(&hin).unwrap(), e);
    }

    #[test]
    fn aufnahmen_ueberschreiben_sich_nicht() {
        let o = std::env::temp_dir().join(format!("stimmpult-test-{}", std::process::id()));
        let ton: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.1).sin() * 0.3).collect();
        assert_eq!(aufnahme_sichern(&o, &ton, Regler::default()).unwrap(), 1);
        assert_eq!(aufnahme_sichern(&o, &ton, Regler::default()).unwrap(), 2);
        let b = std::fs::read(o.join("Aufnahme-001-original.wav")).unwrap();
        assert_eq!(b.len(), 44 + 9600);
        assert_eq!(&b[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), 48000);
        std::fs::remove_dir_all(o).unwrap();
    }
}
