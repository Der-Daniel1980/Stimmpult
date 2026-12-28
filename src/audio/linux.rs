//! PulseAudio-Protokoll in reinem Rust. PipeWire (Fedora, Bazzite, Ubuntu …) versteht es ebenfalls.
use super::{AusBauer, EinBauer, Fehler, Geraet, Liste, Strom};
use futures::executor::block_on;
use pulseaudio::protocol::{self, SampleFormat, SampleSpec, stream::BufferAttr, stream::StreamFlags};
use pulseaudio::{AsPlaybackSource, Client};
use std::ffi::{CStr, CString};
use std::io::BufReader;
use std::os::unix::net::UnixStream;

const SENKE: &str = "stimmpult";
const MIKROFON: &str = "stimmpult_mikrofon";
const RATE: u32 = 48000;

fn text(e: impl std::fmt::Display) -> String {
    format!("Audiodienst: {e}")
}

/// PulseAudio besteht auf 256 Byte, auch wenn es sie gar nicht prüft; ohne Datei also Nullen.
fn cookie() -> Vec<u8> {
    pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()).unwrap_or_else(|| vec![0; 256])
}

fn anschluss() -> Result<UnixStream, String> {
    let fehlt = "Kein PipeWire oder PulseAudio gefunden";
    let pfad = pulseaudio::socket_path_from_env().ok_or(fehlt)?;
    UnixStream::connect(pfad).map_err(|e| format!("{fehlt} ({e})"))
}

fn verbinden() -> Result<Client, String> {
    Client::new_unix(c"Stimmpult", anschluss()?, Some(cookie())).map_err(text)
}

fn s(c: &CStr) -> String {
    c.to_string_lossy().into_owned()
}

/// Legt das virtuelle Mikrofon „Stimmpult-Mikrofon“ an, falls es noch fehlt.
/// Es bleibt bis zum Abmelden bestehen, damit Discord es nicht verliert.
pub fn vorbereiten() -> Result<(), String> {
    let c = verbinden()?;
    let senke_da = block_on(c.list_sinks()).map_err(text)?.iter().any(|x| s(&x.name) == SENKE);
    let mikro_da = block_on(c.list_sources()).map_err(text)?.iter().any(|x| s(&x.name) == MIKROFON);
    if !senke_da {
        modul_laden(
            "module-null-sink",
            &format!("sink_name={SENKE} rate={RATE} channels=1 channel_map=mono sink_properties=device.description=Stimmpult-Ausgang"),
        )?;
    }
    if !mikro_da {
        modul_laden(
            "module-remap-source",
            &format!("master={SENKE}.monitor source_name={MIKROFON} source_properties=device.description=Stimmpult-Mikrofon"),
        )?;
    }
    Ok(())
}

/// Die Bibliothek bietet das Laden von Modulen nicht fertig an, das Protokoll aber schon.
/// Die Antwort ist nur die Nummer des Moduls und hat damit dieselbe Form wie LookupReply.
pub fn modul_laden(name: &str, argumente: &str) -> Result<(), String> {
    let mut v = BufReader::new(anschluss()?);
    let anmeldung = protocol::AuthParams { version: protocol::MAX_VERSION, supports_shm: false, supports_memfd: false, cookie: cookie() };
    protocol::write_command_message(v.get_mut(), 0, &protocol::Command::Auth(anmeldung), protocol::MAX_VERSION).map_err(text)?;
    let (_, a) = protocol::read_reply_message::<protocol::AuthReply>(&mut v, protocol::MAX_VERSION).map_err(text)?;
    let version = protocol::MAX_VERSION.min(a.version);
    let mut p = protocol::Props::new();
    p.set(protocol::Prop::ApplicationName, c"Stimmpult");
    protocol::write_command_message(v.get_mut(), 1, &protocol::Command::SetClientName(p), version).map_err(text)?;
    protocol::read_reply_message::<protocol::SetClientNameReply>(&mut v, version).map_err(text)?;
    let laden = protocol::LoadModuleParams { name: CString::new(name).unwrap(), arguments: Some(CString::new(argumente).unwrap()) };
    protocol::write_command_message(v.get_mut(), 2, &protocol::Command::LoadModule(laden), version).map_err(text)?;
    protocol::read_reply_message::<protocol::LookupReply>(&mut v, version)
        .map(|_| ())
        .map_err(|e| format!("Virtuelles Mikrofon ließ sich nicht anlegen ({name}): {e}"))
}

pub fn liste() -> Result<Liste, String> {
    let c = verbinden()?;
    let info = block_on(c.server_info()).map_err(text)?;
    let mut l = Liste::default();
    for q in block_on(c.list_sources()).map_err(text)? {
        let id = s(&q.name);
        // Mithör-Quellen der Ausgabegeräte sind keine Mikrofone
        if id.ends_with(".monitor") {
            continue;
        }
        l.ein.push(Geraet {
            name: q.description.as_deref().map_or_else(|| id.clone(), s),
            virtuell: id == MIKROFON,
            gegenstueck: None,
            standard: info.default_source_name.as_ref() == Some(&q.name),
            id,
        });
    }
    for a in block_on(c.list_sinks()).map_err(text)? {
        let id = s(&a.name);
        l.aus.push(Geraet {
            name: a.description.as_deref().map_or_else(|| id.clone(), s),
            virtuell: id == SENKE,
            gegenstueck: (id == SENKE).then(|| "Stimmpult-Mikrofon".to_string()),
            standard: info.default_sink_name.as_ref() == Some(&a.name),
            id,
        });
    }
    Ok(l)
}

const SPEC: SampleSpec = SampleSpec { format: SampleFormat::Float32Le, channels: 1, sample_rate: RATE };
const ZEHN_MS: u32 = RATE / 100 * 4;

fn flaggen() -> StreamFlags {
    // Nicht heimlich auf ein anderes Gerät umziehen, wenn das gewählte verschwindet
    StreamFlags { adjust_latency: true, no_move: true, ..Default::default() }
}

pub fn eingang_oeffnen(id: &str, bauer: EinBauer, _fehler: Fehler) -> Result<Strom, String> {
    let c = verbinden()?;
    let mut f = bauer(RATE);
    let mut mono = vec![0f32; 4096];
    let p = protocol::RecordStreamParams {
        sample_spec: SPEC,
        channel_map: protocol::ChannelMap::mono(),
        source_name: Some(CString::new(id).map_err(text)?),
        buffer_attr: BufferAttr { fragment_size: ZEHN_MS, ..Default::default() },
        flags: flaggen(),
        ..Default::default()
    };
    let strom = block_on(c.create_record_stream(p, move |daten: &[u8]| {
        for teil in daten.chunks(mono.len() * 4) {
            let n = teil.len() / 4;
            for (m, b) in mono.iter_mut().zip(teil.chunks_exact(4)) {
                *m = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            f(&mut mono[..n]);
        }
    }))
    .map_err(text)?;
    Ok(Strom { rate: RATE, _halter: Box::new((strom, c)) })
}

pub fn ausgang_oeffnen(id: &str, bauer: AusBauer, _fehler: Fehler) -> Result<Strom, String> {
    let c = verbinden()?;
    let mut f = bauer(RATE);
    let mut mono = vec![0f32; 4096];
    let p = protocol::PlaybackStreamParams {
        sample_spec: SPEC,
        channel_map: protocol::ChannelMap::mono(),
        sink_name: Some(CString::new(id).map_err(text)?),
        buffer_attr: BufferAttr { target_length: 2 * ZEHN_MS, minimum_request_length: ZEHN_MS, pre_buffering: 0, ..Default::default() },
        flags: flaggen(),
        ..Default::default()
    };
    let quelle = move |daten: &mut [u8]| {
        let gesamt = daten.len() / 4 * 4;
        for teil in daten[..gesamt].chunks_mut(mono.len() * 4) {
            let n = teil.len() / 4;
            f(&mut mono[..n]);
            for (m, b) in mono.iter().zip(teil.chunks_exact_mut(4)) {
                b.copy_from_slice(&m.to_le_bytes());
            }
        }
        gesamt
    };
    let strom = block_on(c.create_playback_stream(p, quelle.as_playback_source())).map_err(text)?;
    Ok(Strom { rate: RATE, _halter: Box::new((strom, c)) })
}
