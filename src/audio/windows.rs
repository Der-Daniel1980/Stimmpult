use super::{AusBauer, EinBauer, Fehler, Geraet, Liste, Strom};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, StreamConfig};

const VIRTUELL: [&str; 6] = ["steam streaming microphone", "vb-audio", "voicemeeter", "virtual audio cable", "virtual cable", "stimmpult"];

const STEAM: &str = "steam streaming microphone";

pub fn vorbereiten() -> Result<(), String> {
    Ok(())
}

fn text(e: cpal::Error) -> String {
    match e.kind() {
        ErrorKind::DeviceNotAvailable => "Gerät ist nicht verfügbar".into(),
        ErrorKind::DeviceBusy => "Gerät wird gerade von einem anderen Programm allein benutzt".into(),
        ErrorKind::PermissionDenied => {
            "Windows verweigert den Zugriff (Einstellungen → Datenschutz → Mikrofon)".into()
        }
        _ => e.to_string(),
    }
}

/// „Mikrofon (Steam Streaming Microphone)“ → „steam streaming microphone“
fn kern(name: &str) -> String {
    match (name.find('('), name.rfind(')')) {
        (Some(a), Some(b)) if a < b => name[a + 1..b].to_lowercase(),
        _ => name.to_lowercase(),
    }
}

/// Anzeigename samt Gerät, z. B. „IN 1 (BEHRINGER UMC 204HD 192k)“
fn name(d: &Device) -> Option<String> {
    let b = d.description().ok()?;
    let n = b.name().to_string();
    Some(match b.driver() {
        Some(g) if !n.contains(g) => format!("{n} ({g})"),
        _ => n,
    })
}

pub fn liste() -> Result<Liste, String> {
    let host = cpal::default_host();
    let std_ein = host.default_input_device().and_then(|d| name(&d));
    let std_aus = host.default_output_device().and_then(|d| name(&d));
    let mut l = Liste::default();
    for d in host.devices().map_err(text)? {
        let (Ok(id), Some(name)) = (d.id(), name(&d)) else { continue };
        let k = name.to_lowercase();
        let ein = d.supports_input();
        let g = Geraet {
            id: id.to_string(),
            virtuell: VIRTUELL.iter().any(|v| k.contains(v)),
            gegenstueck: None,
            standard: Some(&name) == if ein { std_ein.as_ref() } else { std_aus.as_ref() },
            name,
        };
        if ein { l.ein.push(g) } else { l.aus.push(g) }
    }
    for a in l.aus.iter_mut().filter(|a| a.virtuell) {
        a.gegenstueck = l.ein.iter().find(|e| kern(&e.name) == kern(&a.name)).map(|e| e.name.clone());
    }
    Ok(l)
}

fn suchen(id: &str) -> Result<Device, String> {
    let id = id.parse().map_err(|_| "Unbekanntes Gerät".to_string())?;
    cpal::default_host().device_by_id(&id).ok_or_else(|| "Gerät ist nicht angeschlossen".to_string())
}

/// Meldungen, nach denen der Strom weiterläuft, sind kein Ausfall.
fn fehlerfilter(f: Fehler) -> impl FnMut(cpal::Error) + Send + 'static {
    move |e| match e.kind() {
        ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated | ErrorKind::DeviceBusy => f(text(e)),
        _ => log(&e),
    }
}

fn log(e: &cpal::Error) {
    if std::env::var_os("STIMMPULT_LOG").is_some() {
        eprintln!("Audio: {:?} {e}", e.kind());
    }
}

pub fn eingang_oeffnen(id: &str, bauer: EinBauer, fehler: Fehler) -> Result<Strom, String> {
    let d = suchen(id)?;
    // Ausgabegeräte lassen sich ebenfalls als Quelle öffnen (Windows-Loopback); das nutzt die Prüfung.
    let c = if d.supports_input() { d.default_input_config() } else { d.default_output_config() }.map_err(text)?;
    match c.sample_format() {
        SampleFormat::F32 => ein::<f32>(&d, c.config(), bauer, fehler),
        SampleFormat::I16 => ein::<i16>(&d, c.config(), bauer, fehler),
        SampleFormat::I24 => ein::<cpal::I24>(&d, c.config(), bauer, fehler),
        SampleFormat::I32 => ein::<i32>(&d, c.config(), bauer, fehler),
        f => Err(format!("Format {f} wird nicht unterstützt")),
    }
}

fn ein<T: SizedSample + Send + 'static>(d: &Device, c: StreamConfig, bauer: EinBauer, fehler: Fehler) -> Result<Strom, String>
where
    f32: FromSample<T>,
{
    let kan = c.channels as usize;
    let rate = c.sample_rate;
    let mut f = bauer(rate);
    let mut mono = vec![0f32; 4096];
    let s = d
        .build_input_stream(
            c,
            move |daten: &[T], _: &_| {
                for teil in daten.chunks(mono.len() * kan) {
                    let n = teil.len() / kan;
                    for (m, rahmen) in mono.iter_mut().zip(teil.chunks_exact(kan)) {
                        *m = rahmen.iter().map(|x| f32::from_sample(*x)).sum::<f32>() / kan as f32;
                    }
                    f(&mut mono[..n]);
                }
            },
            fehlerfilter(fehler),
            None,
        )
        .map_err(text)?;
    s.play().map_err(text)?;
    Ok(Strom { rate, _halter: Box::new(s) })
}

pub fn ausgang_oeffnen(id: &str, bauer: AusBauer, fehler: Fehler) -> Result<Strom, String> {
    let d = suchen(id)?;
    if let Some(eigen) = name(&d).filter(|n| kern(n) == STEAM) {
        let l = liste()?;
        let m = l.ein.iter().find(|g| kern(&g.name) == STEAM).ok_or_else(|| format!("Zu „{eigen}“ fehlt das passende Mikrofon"))?;
        return super::exklusiv::oeffnen(id, &m.id, bauer, fehler);
    }
    let c = d.default_output_config().map_err(text)?;
    let s = match c.sample_format() {
        SampleFormat::F32 => aus::<f32>(&d, c.config(), bauer, fehler),
        SampleFormat::I16 => aus::<i16>(&d, c.config(), bauer, fehler),
        SampleFormat::I24 => aus::<cpal::I24>(&d, c.config(), bauer, fehler),
        SampleFormat::I32 => aus::<i32>(&d, c.config(), bauer, fehler),
        f => Err(format!("Format {f} wird nicht unterstützt")),
    }?;
    if let Err(e) = nicht_leiser_stellen(id) {
        if std::env::var_os("STIMMPULT_LOG").is_some() {
            eprintln!("Automatisches Leiserstellen ließ sich nicht abschalten: {e}");
        }
    }
    Ok(s)
}

fn aus<T: SizedSample + FromSample<f32> + Send + 'static>(d: &Device, c: StreamConfig, bauer: AusBauer, fehler: Fehler) -> Result<Strom, String> {
    let kan = c.channels as usize;
    let rate = c.sample_rate;
    let mut f = bauer(rate);
    let mut mono = vec![0f32; 4096];
    let s = d
        .build_output_stream(
            c,
            move |daten: &mut [T], _: &_| {
                for teil in daten.chunks_mut(mono.len() * kan) {
                    let n = teil.len() / kan;
                    f(&mut mono[..n]);
                    for (m, rahmen) in mono.iter().zip(teil.chunks_exact_mut(kan)) {
                        // Bei Mehrkanalgeräten nur vorne links und rechts
                        for (k, x) in rahmen.iter_mut().enumerate() {
                            *x = T::from_sample(if k < 2 { *m } else { 0.0 });
                        }
                    }
                }
            },
            fehlerfilter(fehler),
            None,
        )
        .map_err(text)?;
    s.play().map_err(text)?;
    Ok(Strom { rate, _halter: Box::new(s) })
}

/// Windows stellt andere Programme während eines Anrufs leiser. Das würde auch die bearbeitete
/// Stimme treffen, sobald Discord ein Gespräch öffnet; deshalb hier für uns abschalten.
fn nicht_leiser_stellen(id: &str) -> windows::core::Result<()> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;
    use windows::core::{HSTRING, Interface};
    let roh = id.split_once(':').map_or(id, |x| x.1);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let d = e.GetDevice(&HSTRING::from(roh))?;
        let m: IAudioSessionManager = d.Activate(CLSCTX_ALL, None)?;
        m.GetAudioSessionControl(None, 0)?.cast::<IAudioSessionControl2>()?.SetDuckingPreference(true)
    }
}
