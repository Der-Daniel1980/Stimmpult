//! Ausgabe an das „Steam Streaming Microphone“. Dessen Treiber reicht die Daten roh an seine
//! Mikrofonseite durch, ohne Abtastrate oder Kanäle umzurechnen: Weichen beide Seiten voneinander
//! ab (Windows-Vorgabe: 48 kHz stereo gegen 44,1 kHz mono), klingt die Stimme tief und verzerrt.
//! Deshalb wird der Ausgang exklusiv in genau dem Format geöffnet, das die Mikrofonseite benutzt.
//!
//! Gemessen am 28.12.2026: Die Ausgabeseite läuft rund 0,1 % langsamer als die Mikrofonseite; dann
//! schiebt der Treiber alle paar Zehntelsekunden Nullen ein (Knistern). Sein Zwischenspeicher fasst
//! gut eine Sekunde. Wir lassen die Ausgabe darum etwas zu schnell laufen und halten sie kurz an,
//! sobald genug Reserve angesammelt ist. Dabei geht nichts verloren. Ereignisse meldet der Treiber
//! zu selten, deshalb wird nach Zeitplan geschrieben.

use super::{AusBauer, Fehler, Strom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::channel;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::core::{GUID, HSTRING, Result};

const GERAETEFORMAT: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xf19f064d_082c_4e27_bc73_6882a1bb8e4c), pid: 0 };

/// Überschuss der Ausgabeseite
const VORSPRUNG: f64 = 1.003;
/// Reserve im Treiber, zwischen der gependelt wird (Sekunden)
const RESERVE: (f64, f64) = (0.018, 0.021);
/// Puffer zwischen uns und dem Treiber
const PUFFER_MS: i64 = 20;

struct Halter {
    ende: Arc<AtomicBool>,
    faden: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Halter {
    fn drop(&mut self) {
        self.ende.store(true, Relaxed);
        if let Some(f) = self.faden.take() {
            let _ = f.join();
        }
    }
}

fn geraet(id: &str) -> Result<IMMDevice> {
    let id = id.split_once(':').map_or(id, |x| x.1);
    unsafe {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        e.GetDevice(&HSTRING::from(id))
    }
}

/// (Kanäle, Abtastrate, Bits), wie in den Windows-Klangeinstellungen festgelegt
fn geraeteformat(id: &str) -> Result<(u16, u32, u16)> {
    unsafe {
        let v = geraet(id)?.OpenPropertyStore(STGM_READ)?.GetValue(&GERAETEFORMAT)?;
        let b = v.Anonymous.Anonymous.Anonymous.blob;
        if b.pBlobData.is_null() || (b.cbSize as usize) < 16 {
            return Err(windows::core::Error::from_hresult(AUDCLNT_E_UNSUPPORTED_FORMAT));
        }
        let f = std::ptr::read_unaligned(b.pBlobData as *const WAVEFORMATEX);
        Ok((f.nChannels, f.nSamplesPerSec, f.wBitsPerSample))
    }
}

pub fn oeffnen(aus_id: &str, mikrofon_id: &str, bauer: AusBauer, fehler: Fehler) -> std::result::Result<Strom, String> {
    let ende = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let (a, m, e2) = (aus_id.to_string(), mikrofon_id.to_string(), ende.clone());
    let faden = std::thread::Builder::new()
        .name("Ausgabe".into())
        .spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut bereit = false;
            let r = laufen(&a, &m, bauer, &e2, |rate| {
                bereit = true;
                let _ = tx.send(Ok(rate));
            });
            if let Err(e) = r {
                let t = match e.code() {
                    AUDCLNT_E_DEVICE_IN_USE => "Das virtuelle Mikrofon wird gerade von Steam oder einem anderen Programm benutzt".into(),
                    AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => {
                        "Windows erlaubt die exklusive Nutzung nicht (Klangeinstellungen → Lautsprecher „Steam Streaming Microphone“ → Erweitert)".into()
                    }
                    AUDCLNT_E_DEVICE_INVALIDATED => "Gerät ist nicht verfügbar".to_string(),
                    _ => e.message(),
                };
                if bereit { fehler(t) } else { let _ = tx.send(Err(t)); }
            }
            CoUninitialize();
        })
        .map_err(|e| e.to_string())?;
    let halter = Halter { ende, faden: Some(faden) };
    let rate = rx.recv().map_err(|_| "Ausgabe ließ sich nicht starten".to_string())??;
    Ok(Strom { rate, _halter: Box::new(halter) })
}

unsafe fn laufen(aus: &str, mikrofon: &str, bauer: AusBauer, ende: &AtomicBool, bereit: impl FnOnce(u32)) -> Result<()> {
    unsafe {
        let (kan, rate, bits) = geraeteformat(mikrofon)?;
        let tempo = (rate as f64 * VORSPRUNG) as u32;
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xFFFE, // WAVE_FORMAT_EXTENSIBLE
                nChannels: kan,
                nSamplesPerSec: tempo,
                nAvgBytesPerSec: tempo * (kan * bits / 8) as u32,
                nBlockAlign: kan * bits / 8,
                wBitsPerSample: bits,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: bits },
            dwChannelMask: if kan == 1 { 4 } else { 3 },
            SubFormat: GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71), // PCM
        };
        let d = geraet(aus)?;
        let neu = || d.Activate::<IAudioClient>(CLSCTX_ALL, None);
        let start = |c: &IAudioClient, dauer: i64, periode: i64| {
            c.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, 0, dauer, periode, &format.Format, None)
        };
        let mut c = neu()?;
        let mut periode = 0;
        c.GetDevicePeriod(Some(&mut periode), None)?;
        match start(&c, PUFFER_MS * 10_000, periode) {
            // Windows nennt dann die passende Puffergröße, mit der man es erneut versuchen soll
            Err(e) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                let n = c.GetBufferSize()?;
                c = neu()?;
                start(&c, (1e7 * n as f64 / tempo as f64 + 0.5) as i64, periode)?;
            }
            r => r?,
        }
        let rahmen = c.GetBufferSize()?;
        let ziel: IAudioRenderClient = c.GetService()?;
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);

        let mut f = bauer(rate);
        let mut mono = vec![0f32; rahmen as usize];
        let mut schreiben = |n: u32, still: bool| -> Result<()> {
            let mono = &mut mono[..n as usize];
            if !still {
                f(mono);
            }
            let p = ziel.GetBuffer(n)?;
            let bytes = (bits / 8) as usize;
            let feld = std::slice::from_raw_parts_mut(p, n as usize * kan as usize * bytes);
            for (x, r) in mono.iter().zip(feld.chunks_exact_mut(kan as usize * bytes)) {
                // Als 32-Bit-Zahl rechnen und die oberen Bytes nehmen; passt für 16, 24 und 32 Bit
                let w = ((x.clamp(-1.0, 1.0) as f64 * i32::MAX as f64) as i32).to_le_bytes();
                r.chunks_exact_mut(bytes).for_each(|k| k.copy_from_slice(&w[4 - bytes..]));
            }
            ziel.ReleaseBuffer(n, 0)
        };
        schreiben(rahmen, true)?;
        c.Start()?;
        bereit(rate);
        // Die Mikrofonseite läuft genau nach der Uhr; was darüber hinaus verbraucht wurde, ist Reserve.
        let beginn = std::time::Instant::now();
        let (mut verbraucht, mut pause) = (0u64, false);
        while !ende.load(Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(2));
            let frei = rahmen - c.GetCurrentPadding()?;
            if frei > 0 {
                verbraucht += frei as u64;
                schreiben(frei, false)?;
            }
            let reserve = verbraucht as f64 / rate as f64 - beginn.elapsed().as_secs_f64();
            if !pause && reserve > RESERVE.1 {
                c.Stop()?;
                pause = true;
            } else if pause && reserve < RESERVE.0 {
                c.Start()?;
                pause = false;
            }
        }
        c.Stop()
    }
}
