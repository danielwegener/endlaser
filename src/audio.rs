//! Audio sources: system audio (loopback), any input device, or a built-in
//! demo beat. Samples go to an analysis thread; the UI reads the latest
//! features from shared state.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;

use crate::analysis::{Analyzer, AudioFeatures, DemoTrack};

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A synthetic 124 BPM beat, silent. Works without any permissions.
    Demo,
    /// Record what an output device plays (loopback). `None` = default output.
    System { id: Option<String> },
    /// A microphone or line input.
    Input { id: String },
}

#[derive(Clone, Debug)]
pub struct SourceInfo {
    pub label: String,
    pub source: Source,
}

/// Every source the user can pick, demo and default system audio first.
pub fn list_sources() -> Vec<SourceInfo> {
    let mut out = vec![
        SourceInfo { label: "Demo-Beat (124 BPM, stumm)".into(), source: Source::Demo },
        SourceInfo { label: "Systemton (Standardausgabe)".into(), source: Source::System { id: None } },
    ];
    let host = cpal::default_host();
    if let Ok(devices) = host.devices() {
        for d in devices {
            let (Ok(id), Ok(desc)) = (d.id(), d.description()) else { continue };
            let name = desc.name().to_string();
            if d.supports_output() {
                out.push(SourceInfo {
                    label: format!("Systemton: {name}"),
                    source: Source::System { id: Some(id.to_string()) },
                });
            }
            if d.supports_input() {
                out.push(SourceInfo { label: format!("Eingang: {name}"), source: Source::Input { id: id.to_string() } });
            }
        }
    }
    out
}

/// A running source plus its analysis thread. Dropping it stops both.
pub struct AudioEngine {
    pub features: Arc<Mutex<AudioFeatures>>,
    /// When the last sound came in that was not perfect silence.
    heard: Arc<Mutex<Instant>>,
    _stream: Option<cpal::Stream>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl AudioEngine {
    pub fn start(source: &Source) -> anyhow::Result<Self> {
        let features = Arc::new(Mutex::new(AudioFeatures::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = bounded::<Vec<f32>>(64);
        let mut threads = Vec::new();

        let (stream, sample_rate) = match source {
            Source::Demo => {
                let sr = 44_100;
                threads.push(spawn_demo(sr, tx, stop.clone()));
                (None, sr)
            }
            Source::System { id } => {
                let host = cpal::default_host();
                let device = match id {
                    Some(id) => host.device_by_id(&id.parse().map_err(|e| anyhow!("{e:?}"))?),
                    None => host.default_output_device(),
                }
                .context("Ausgabegerät nicht gefunden")?;
                // Building an input stream on an output device records what it
                // plays (WASAPI loopback on Windows, a process tap on macOS).
                let config = device.default_output_config().context("Ausgabeformat nicht lesbar")?;
                let (s, sr) = build_stream(&device, config, tx)?;
                (Some(s), sr)
            }
            Source::Input { id } => {
                let host = cpal::default_host();
                let device = host
                    .device_by_id(&id.parse().map_err(|e| anyhow!("{e:?}"))?)
                    .context("Eingang nicht gefunden")?;
                let config = device.default_input_config().context("Eingangsformat nicht lesbar")?;
                let (s, sr) = build_stream(&device, config, tx)?;
                (Some(s), sr)
            }
        };

        let heard = Arc::new(Mutex::new(Instant::now()));
        threads.push(spawn_analysis(sample_rate, rx, features.clone(), heard.clone(), stop.clone()));
        Ok(Self { features, heard, _stream: stream, stop, threads })
    }

    /// How long nothing but perfect silence has come in, or nothing at all.
    /// That is also all one gets when the system does not allow listening.
    pub fn silent_for(&self) -> Duration {
        self.heard.lock().elapsed()
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self._stream = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn build_stream(
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    tx: Sender<Vec<f32>>,
) -> anyhow::Result<(cpal::Stream, u32)> {
    let sr = config.sample_rate();
    let channels = config.channels() as usize;
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let stream = match format {
        SampleFormat::F32 => typed_stream::<f32>(device, config, channels, tx)?,
        SampleFormat::I16 => typed_stream::<i16>(device, config, channels, tx)?,
        SampleFormat::I32 => typed_stream::<i32>(device, config, channels, tx)?,
        SampleFormat::U16 => typed_stream::<u16>(device, config, channels, tx)?,
        other => return Err(anyhow!("Sample-Format {other} wird nicht unterstützt")),
    };
    stream.play().context("Audio-Stream startet nicht")?;
    Ok((stream, sr))
}

fn typed_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    tx: Sender<Vec<f32>>,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let stream = device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], _| {
            let mono: Vec<f32> = data
                .chunks(channels.max(1))
                .map(|frame| frame.iter().map(|s| <f32 as FromSample<T>>::from_sample_(*s)).sum::<f32>() / channels.max(1) as f32)
                .collect();
            // Drop audio rather than block the audio thread if analysis lags.
            let _ = tx.try_send(mono);
        },
        |err| eprintln!("Audio-Fehler: {err}"),
        None,
    )?;
    Ok(stream)
}

fn spawn_demo(sample_rate: u32, tx: Sender<Vec<f32>>, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut track = DemoTrack::new(sample_rate, 124.0);
        let chunk = 512;
        let chunk_time = Duration::from_secs_f64(chunk as f64 / sample_rate as f64);
        let mut due = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            let mut buf = vec![0.0; chunk];
            track.fill(&mut buf);
            if tx.send(buf).is_err() {
                break;
            }
            due += chunk_time;
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
        }
    })
}

fn spawn_analysis(
    sample_rate: u32,
    rx: Receiver<Vec<f32>>,
    features: Arc<Mutex<AudioFeatures>>,
    heard: Arc<Mutex<Instant>>,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut analyzer = Analyzer::new(sample_rate);
        while !stop.load(Ordering::Relaxed) {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(buf) => {
                    if buf.iter().any(|&s| s != 0.0) {
                        *heard.lock() = Instant::now();
                    }
                    analyzer.push(&buf);
                    *features.lock() = analyzer.features();
                }
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perfect_silence_is_noticed_and_sound_too() {
        let heard = Arc::new(Mutex::new(Instant::now()));
        let (stop, features) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let (tx, rx) = bounded(8);
        let thread = spawn_analysis(44_100, rx, features, heard.clone(), stop);
        let before = *heard.lock();
        tx.send(vec![0.0; 512]).unwrap();
        tx.send(vec![]).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(*heard.lock(), before, "silence does not count");
        tx.send(vec![0.0, 1e-6, 0.0]).unwrap();
        drop(tx);
        thread.join().unwrap();
        assert!(*heard.lock() > before, "very quiet sound does");
    }
}
