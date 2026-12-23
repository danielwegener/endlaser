//! Real-time music analysis: band energies, onsets, tempo and a beat clock.
//!
//! Deliberately simple and dependency-free (only an FFT):
//! - band energies (bass, mid, high) with automatic gain, 0..1;
//! - onsets from positive spectral flux against an adaptive threshold;
//! - tempo from the autocorrelation of the onset envelope, with a prior that
//!   prefers 90..160 BPM so it does not lock onto half or double time;
//! - a beat clock that runs at that tempo and is nudged towards detected onsets;
//! - a bar position guessed from which beat of four carries the most bass.
//!
//! Good enough for a live visualizer. Pre-generated shows will use a heavier
//! offline analysis (downbeats, song sections) later.

use std::collections::VecDeque;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

pub const FFT_SIZE: usize = 1024;
pub const HOP: usize = 512;
/// Points in the waveform snapshot that effects can draw.
pub const WAVE_POINTS: usize = 96;
/// Bands in the spectrum snapshot, spaced evenly in pitch.
pub const SPECTRUM_BANDS: usize = 20;
/// Input samples averaged into one waveform point.
const WAVE_STRIDE: usize = 8;

/// Snapshot of what the analyzer currently hears.
#[derive(Clone, Copy, Debug)]
pub struct AudioFeatures {
    /// Seconds of audio analysed so far.
    pub time: f64,
    pub level: f32,
    pub bass: f32,
    pub mid: f32,
    pub high: f32,
    pub bpm: f32,
    /// How sure the tempo estimate is, 0..1.
    pub tempo_confidence: f32,
    /// Beats counted since the start; goes up by one on every beat.
    pub beat_count: u64,
    /// Position within the current beat, 0..1.
    pub beat_phase: f32,
    /// Beat within the bar, 0..3 (0 = guessed downbeat).
    pub bar_beat: u32,
    pub onset_count: u64,
    /// The latest stretch of the waveform, -1..1, level-adjusted and
    /// starting at a rising zero crossing so it stands still like on an
    /// oscilloscope. About 17 ms at 44.1 kHz.
    pub wave: [f32; WAVE_POINTS],
    /// Loudness per frequency band, 0..1, low to high (about 40 Hz to
    /// 12 kHz), each band adjusted to its own recent peak.
    pub spectrum: [f32; SPECTRUM_BANDS],
}

impl Default for AudioFeatures {
    fn default() -> Self {
        Self {
            time: 0.0,
            level: 0.0,
            bass: 0.0,
            mid: 0.0,
            high: 0.0,
            bpm: 120.0,
            tempo_confidence: 0.0,
            beat_count: 0,
            beat_phase: 0.0,
            bar_beat: 0,
            onset_count: 0,
            wave: [0.0; WAVE_POINTS],
            spectrum: [0.0; SPECTRUM_BANDS],
        }
    }
}

#[cfg(test)]
impl AudioFeatures {
    /// Loud music with a jagged wave and spectrum, for stress tests.
    pub(crate) fn busy() -> Self {
        let mut f = Self { level: 1.0, bass: 1.0, mid: 1.0, high: 1.0, beat_count: 1, ..Default::default() };
        for (i, w) in f.wave.iter_mut().enumerate() {
            *w = ((i * 37 % 19) as f32 / 9.0 - 1.0) * if i % 2 == 0 { 1.0 } else { -0.6 };
        }
        for (i, s) in f.spectrum.iter_mut().enumerate() {
            *s = if i % 4 < 2 { 1.0 } else { 0.1 };
        }
        f
    }
}

/// Automatic gain: divides by a slowly decaying peak.
struct Agc {
    peak: f32,
}

impl Agc {
    fn new() -> Self {
        Self { peak: 1e-6 }
    }
    fn norm(&mut self, v: f32) -> f32 {
        self.peak = (self.peak * 0.9995).max(v).max(1e-6);
        (v / self.peak).clamp(0.0, 1.0)
    }
}

pub struct Analyzer {
    sample_rate: f32,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    input: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    prev_log_mag: Vec<f32>,
    samples_seen: u64,

    agc_bass: Agc,
    agc_mid: Agc,
    agc_high: Agc,
    agc_level: Agc,
    agc_wave: Agc,
    smooth: [f32; 4],
    /// First FFT bin of each spectrum band, plus the end of the last one.
    band_edges: [usize; SPECTRUM_BANDS + 1],
    band_peaks: [f32; SPECTRUM_BANDS],

    /// Onset strength per hop, the last ~8 seconds.
    envelope: VecDeque<f32>,
    /// Low-frequency onset strength per hop, same length: used to find where
    /// the beats sit (kicks), not just how fast they come.
    bass_envelope: VecDeque<f32>,
    last_onset_time: f64,
    hops_since_tempo: usize,
    pending_bpm: Option<f32>,

    next_beat: f64,
    /// Bass energy on each of the four beat positions, slowly decaying.
    bar_bass: [f32; 4],
    bar_offset: u64,

    features: AudioFeatures,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Self {
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let window = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT_SIZE as f32).cos())
            .collect();
        // Band edges evenly spaced in pitch; every band gets at least one bin.
        let bin_hz = sample_rate as f32 / FFT_SIZE as f32;
        let top_hz = 12_000f32.min(sample_rate as f32 * 0.45);
        let mut band_edges = [0usize; SPECTRUM_BANDS + 1];
        for (i, edge) in band_edges.iter_mut().enumerate() {
            let hz = 40.0 * (top_hz / 40.0).powf(i as f32 / SPECTRUM_BANDS as f32);
            *edge = (hz / bin_hz).round() as usize;
        }
        band_edges[0] = band_edges[0].max(1);
        for i in 1..=SPECTRUM_BANDS {
            band_edges[i] = band_edges[i].max(band_edges[i - 1] + 1).min(FFT_SIZE / 2);
        }
        Self {
            sample_rate: sample_rate as f32,
            fft,
            window,
            input: Vec::with_capacity(FFT_SIZE * 2),
            scratch: vec![Complex::default(); FFT_SIZE],
            prev_log_mag: vec![0.0; FFT_SIZE / 2],
            samples_seen: 0,
            agc_bass: Agc::new(),
            agc_mid: Agc::new(),
            agc_high: Agc::new(),
            agc_level: Agc::new(),
            agc_wave: Agc::new(),
            smooth: [0.0; 4],
            band_edges,
            band_peaks: [1e-6; SPECTRUM_BANDS],
            envelope: VecDeque::new(),
            bass_envelope: VecDeque::new(),
            last_onset_time: -1.0,
            hops_since_tempo: 0,
            pending_bpm: None,
            next_beat: 0.5,
            bar_bass: [0.0; 4],
            bar_offset: 0,
            features: AudioFeatures::default(),
        }
    }

    pub fn features(&self) -> AudioFeatures {
        self.features
    }

    fn hop_rate(&self) -> f32 {
        self.sample_rate / HOP as f32
    }

    /// Feed mono samples. Call as often as audio arrives.
    pub fn push(&mut self, samples: &[f32]) {
        self.input.extend_from_slice(samples);
        while self.input.len() >= FFT_SIZE {
            self.process_hop();
            self.input.drain(..HOP);
        }
    }

    fn process_hop(&mut self) {
        self.samples_seen += HOP as u64;
        let now = self.samples_seen as f64 / self.sample_rate as f64;

        self.snapshot_wave();
        for (i, c) in self.scratch.iter_mut().enumerate() {
            *c = Complex::new(self.input[i] * self.window[i], 0.0);
        }
        self.fft.process(&mut self.scratch);
        self.snapshot_spectrum();

        let bin_hz = self.sample_rate / FFT_SIZE as f32;
        let (mut bass, mut mid, mut high, mut level, mut flux) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let mut bass_flux = 0.0f32;
        for k in 1..FFT_SIZE / 2 {
            let mag = self.scratch[k].norm() / FFT_SIZE as f32;
            let hz = k as f32 * bin_hz;
            let e = mag * mag;
            match hz {
                h if h < 150.0 => bass += e,
                h if h < 2000.0 => mid += e,
                h if h < 10000.0 => high += e,
                _ => {}
            }
            level += e;
            let lm = (1.0 + 1000.0 * mag).ln();
            let diff = lm - self.prev_log_mag[k];
            if diff > 0.0 {
                // Low frequencies carry the beat: weight them up.
                flux += if hz < 200.0 { 2.0 * diff } else { diff };
                if hz < 200.0 {
                    bass_flux += diff;
                }
            }
            self.prev_log_mag[k] = lm;
        }

        let raw = [
            self.agc_level.norm(level.sqrt()),
            self.agc_bass.norm(bass.sqrt()),
            self.agc_mid.norm(mid.sqrt()),
            self.agc_high.norm(high.sqrt()),
        ];
        for (s, r) in self.smooth.iter_mut().zip(raw) {
            // Fast attack, slower release: punchy but not flickery.
            let k = if r > *s { 0.6 } else { 0.15 };
            *s += (r - *s) * k;
        }

        self.detect_onset(flux, bass_flux, now);

        self.hops_since_tempo += 1;
        if self.hops_since_tempo as f32 >= self.hop_rate() * 0.5 {
            self.hops_since_tempo = 0;
            self.estimate_tempo();
            self.align_phase(now);
        }

        self.run_beat_clock(now, raw[1]);

        let f = &mut self.features;
        f.time = now;
        f.level = self.smooth[0];
        f.bass = self.smooth[1];
        f.mid = self.smooth[2];
        f.high = self.smooth[3];
    }

    /// Copies the newest stretch of the input into `features.wave`.
    fn snapshot_wave(&mut self) {
        let span = WAVE_POINTS * WAVE_STRIDE;
        // Start at a rising zero crossing if there is one early enough.
        let start = (1..FFT_SIZE - span).find(|&i| self.input[i - 1] < 0.0 && self.input[i] >= 0.0).unwrap_or(0);
        let mut wave = [0.0f32; WAVE_POINTS];
        let mut peak = 0.0f32;
        for (j, w) in wave.iter_mut().enumerate() {
            let from = start + j * WAVE_STRIDE;
            *w = self.input[from..from + WAVE_STRIDE].iter().sum::<f32>() / WAVE_STRIDE as f32;
            peak = peak.max(w.abs());
        }
        // Level-adjust like the bands, so quiet music still draws a wave.
        let gain = if peak > 1e-6 { self.agc_wave.norm(peak) / peak } else { 0.0 };
        for (out, w) in self.features.wave.iter_mut().zip(wave) {
            *out = w * gain;
        }
    }

    /// Fills `features.spectrum` from the FFT in `scratch`.
    fn snapshot_spectrum(&mut self) {
        let mut raw = [0.0f32; SPECTRUM_BANDS];
        for (b, r) in raw.iter_mut().enumerate() {
            let bins = self.band_edges[b]..self.band_edges[b + 1];
            *r = bins.map(|k| self.scratch[k].norm_sqr()).sum::<f32>().sqrt() / FFT_SIZE as f32;
            self.band_peaks[b] = (self.band_peaks[b] * 0.9995).max(*r).max(1e-6);
        }
        // A band that only carries noise must not be blown up to full
        // height: no band's reference falls far below the loudest one's.
        let floor = self.band_peaks.iter().cloned().fold(0.0, f32::max) * 0.02;
        for (b, r) in raw.iter().enumerate() {
            let v = (r / self.band_peaks[b].max(floor)).clamp(0.0, 1.0);
            let s = &mut self.features.spectrum[b];
            *s += (v - *s) * if v > *s { 0.6 } else { 0.2 };
        }
    }

    fn detect_onset(&mut self, flux: f32, bass_flux: f32, now: f64) {
        let max_len = (self.hop_rate() * 8.0) as usize;
        self.envelope.push_back(flux);
        self.bass_envelope.push_back(bass_flux);
        while self.envelope.len() > max_len {
            self.envelope.pop_front();
            self.bass_envelope.pop_front();
        }

        let recent = (self.hop_rate() * 0.5) as usize;
        let n = self.envelope.len().min(recent).max(1);
        let mean: f32 = self.envelope.iter().rev().take(n).sum::<f32>() / n as f32;
        let threshold = mean * 1.6 + 0.05;
        let min_gap = 0.1;
        if flux > threshold && now - self.last_onset_time > min_gap {
            self.last_onset_time = now;
            self.features.onset_count += 1;
        }
    }

    fn estimate_tempo(&mut self) {
        let hop_rate = self.hop_rate();
        if (self.envelope.len() as f32) < hop_rate * 3.0 {
            return;
        }
        let env: Vec<f32> = self.envelope.iter().copied().collect();
        let mean = env.iter().sum::<f32>() / env.len() as f32;
        let env: Vec<f32> = env.iter().map(|v| v - mean).collect();
        let energy: f32 = env.iter().map(|v| v * v).sum::<f32>().max(1e-9);

        let min_lag = (hop_rate * 60.0 / 200.0) as usize;
        let max_lag = (hop_rate * 60.0 / 60.0) as usize;
        let mut best = (0usize, f32::MIN);
        let mut scores = Vec::new();
        for lag in min_lag..=max_lag.min(env.len() - 1) {
            let ac: f32 = env.iter().zip(&env[lag..]).map(|(a, b)| a * b).sum::<f32>() / energy;
            let bpm = 60.0 * hop_rate / lag as f32;
            // Log-Gaussian prior centred on 120 BPM.
            let prior = (-0.5 * ((bpm / 120.0).log2() / 0.5).powi(2)).exp();
            let score = ac * prior;
            scores.push(score);
            if score > best.1 {
                best = (lag, score);
            }
        }
        if best.0 == 0 || best.1 <= 0.0 {
            return;
        }
        // Refine the lag with a parabola through the neighbours.
        let i = best.0 - min_lag;
        let lag = if i > 0 && i + 1 < scores.len() {
            let (a, b, c) = (scores[i - 1], scores[i], scores[i + 1]);
            let denom = a - 2.0 * b + c;
            if denom.abs() > 1e-9 { best.0 as f32 + 0.5 * (a - c) / denom } else { best.0 as f32 }
        } else {
            best.0 as f32
        };
        let bpm = 60.0 * hop_rate / lag;
        let confidence = best.1.clamp(0.0, 1.0);

        let f = &mut self.features;
        if f.tempo_confidence == 0.0 || (bpm - f.bpm).abs() < 4.0 {
            // First estimate, or close to the current one: follow smoothly.
            f.bpm = if f.tempo_confidence == 0.0 { bpm } else { f.bpm + (bpm - f.bpm) * 0.3 };
            self.pending_bpm = None;
        } else if self.pending_bpm.is_some_and(|p| (p - bpm).abs() < 4.0) {
            // A different tempo seen twice in a row: switch.
            f.bpm = bpm;
            self.pending_bpm = None;
        } else {
            self.pending_bpm = Some(bpm);
        }
        f.tempo_confidence = f.tempo_confidence * 0.7 + confidence * 0.3;
    }

    fn period(&self) -> f64 {
        60.0 / self.features.bpm.clamp(40.0, 240.0) as f64
    }

    /// Finds where the beats sit: slides a comb with the current period over
    /// the last few seconds of bass onsets and picks the offset that hits the
    /// most energy. Then moves the beat clock towards it.
    fn align_phase(&mut self, now: f64) {
        if self.features.tempo_confidence <= 0.0 {
            return;
        }
        let hop_rate = self.hop_rate() as f64;
        let period = self.period();
        let period_hops = period * hop_rate;
        let env = &self.bass_envelope;
        let len = env.len();
        let span = (4.0 * hop_rate).min(len as f64);
        let teeth = (span / period_hops).floor() as usize;
        if teeth < 2 {
            return;
        }
        let mut best = (0usize, f32::MIN);
        for offset in 0..period_hops.ceil() as usize {
            let mut score = 0.0;
            for k in 0..teeth {
                let back = offset as f64 + k as f64 * period_hops;
                let idx = len as f64 - 1.0 - back.round();
                if idx >= 0.0 {
                    score += env[idx as usize];
                }
            }
            if score > best.1 {
                best = (offset, score);
            }
        }
        let last_beat = now - best.0 as f64 / hop_rate;
        let target_next = last_beat + period;
        // Wrap the error into -period/2..period/2 and close part of the gap.
        let mut err = target_next - self.next_beat;
        err -= (err / period).round() * period;
        self.next_beat += 0.5 * err;
    }

    fn run_beat_clock(&mut self, now: f64, bass: f32) {
        let period = self.period();
        while now >= self.next_beat {
            self.next_beat += period;
            let f = &mut self.features;
            f.beat_count += 1;
            // Guess the downbeat: the beat slot with the most bass over time.
            let slot = (f.beat_count % 4) as usize;
            for b in &mut self.bar_bass {
                *b *= 0.98;
            }
            self.bar_bass[slot] += bass;
            let strongest = (0..4).max_by(|&a, &b| self.bar_bass[a].total_cmp(&self.bar_bass[b])).unwrap();
            if self.bar_bass[strongest] > self.bar_bass[self.bar_offset as usize] * 1.3 {
                self.bar_offset = strongest as u64;
            }
            f.bar_beat = ((f.beat_count + 4 - self.bar_offset) % 4) as u32;
        }
        let phase = 1.0 - (self.next_beat - now) / period;
        self.features.beat_phase = phase.clamp(0.0, 1.0) as f32;
    }
}

/// A synthetic test track: kick on every beat, hi-hat on the offbeats, a bass
/// note and a quiet pad. Used by the demo source and by the tests.
pub struct DemoTrack {
    sample_rate: f32,
    bpm: f32,
    n: u64,
    noise: u32,
}

impl DemoTrack {
    pub fn new(sample_rate: u32, bpm: f32) -> Self {
        Self { sample_rate: sample_rate as f32, bpm, n: 0, noise: 0x1234_5678 }
    }

    pub fn fill(&mut self, out: &mut [f32]) {
        let beat_len = self.sample_rate * 60.0 / self.bpm;
        for s in out {
            let t = self.n as f32 / self.sample_rate;
            let in_beat = (self.n as f32 % beat_len) / self.sample_rate;
            let beat_idx = (self.n as f32 / beat_len) as u64;
            let in_half = ((self.n as f32 + beat_len / 2.0) % beat_len) / self.sample_rate;

            // Kick: a falling sine with a fast decay, louder on the downbeat.
            let accent = if beat_idx.is_multiple_of(4) { 1.0 } else { 0.7 };
            let kick_f = 50.0 + 90.0 * (-in_beat * 30.0).exp();
            let kick = accent * (in_beat * kick_f * std::f32::consts::TAU).sin() * (-in_beat * 9.0).exp();

            // Hi-hat: white noise with a very fast decay on the offbeat.
            self.noise ^= self.noise << 13;
            self.noise ^= self.noise >> 17;
            self.noise ^= self.noise << 5;
            let white = (self.noise as f32 / u32::MAX as f32) * 2.0 - 1.0;
            let hat = 0.25 * white * (-in_half * 60.0).exp();

            let pad = 0.05 * (t * 220.0 * std::f32::consts::TAU).sin();
            *s = 0.6 * kick + hat + pad;
            self.n += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(bpm: f32, seconds: f32) -> (Analyzer, Vec<(f64, u64)>) {
        let sr = 44_100;
        let mut track = DemoTrack::new(sr, bpm);
        let mut an = Analyzer::new(sr);
        let mut buf = vec![0.0; 441];
        let mut beats = Vec::new();
        let mut last = 0;
        for _ in 0..(seconds * 100.0) as usize {
            track.fill(&mut buf);
            an.push(&buf);
            let f = an.features();
            if f.beat_count != last {
                last = f.beat_count;
                beats.push((f.time, f.beat_count));
            }
        }
        (an, beats)
    }

    #[test]
    fn finds_the_tempo() {
        for bpm in [100.0, 128.0, 140.0] {
            let (an, _) = run(bpm, 15.0);
            let found = an.features().bpm;
            assert!((found - bpm).abs() < 2.0, "expected {bpm}, found {found}");
        }
    }

    #[test]
    fn beats_land_on_the_kicks() {
        let bpm = 128.0;
        let (_, beats) = run(bpm, 20.0);
        let period = 60.0 / bpm as f64;
        // After it has locked on, every beat should be within 60 ms of a kick
        // (hop resolution is ~12 ms).
        let late: Vec<_> = beats.iter().filter(|(t, _)| *t > 10.0).collect();
        assert!(late.len() > 15);
        for (t, _) in late {
            let off = (t / period).fract() * period;
            let err = off.min(period - off);
            assert!(err < 0.06, "beat at {t:.3}s is {err:.3}s away from a kick");
        }
    }

    #[test]
    fn finds_the_downbeat() {
        let bpm = 120.0;
        let sr = 44_100;
        let mut track = DemoTrack::new(sr, bpm);
        let mut an = Analyzer::new(sr);
        let mut buf = vec![0.0; 441];
        let period = 60.0 / bpm as f64;
        let mut last = 0;
        let mut checked = 0;
        for _ in 0..3000 {
            track.fill(&mut buf);
            an.push(&buf);
            let f = an.features();
            if f.beat_count != last {
                last = f.beat_count;
                if f.time > 20.0 {
                    let kick = (f.time / period).round() as u64;
                    assert_eq!(f.bar_beat as u64, kick % 4, "beat at {:.2}s", f.time);
                    checked += 1;
                }
            }
        }
        assert!(checked > 10);
    }

    #[test]
    fn wave_and_spectrum_follow_a_tone() {
        let sr = 44_100;
        let mut a = Analyzer::new(sr);
        // One second of a 440 Hz tone.
        let tone: Vec<f32> = (0..sr).map(|i| 0.3 * (std::f32::consts::TAU * 440.0 * i as f32 / sr as f32).sin()).collect();
        a.push(&tone);
        let f = a.features();
        // The wave is level-adjusted, starts at a rising zero crossing and
        // shows about 7.7 periods (17.4 ms of 440 Hz).
        let peak = f.wave.iter().fold(0.0f32, |m, w| m.max(w.abs()));
        assert!(peak > 0.7 && peak <= 1.0, "peak {peak}");
        assert!(f.wave[0].abs() < 0.3 && f.wave[1] > f.wave[0]);
        let crossings = f.wave.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((7..=8).contains(&crossings), "{crossings} rising crossings");
        // The spectrum peaks in the band that holds 440 Hz and is quiet
        // far away from it.
        let loudest = (0..SPECTRUM_BANDS).max_by(|&x, &y| f.spectrum[x].total_cmp(&f.spectrum[y])).unwrap();
        let hz = |band: usize| 40.0 * (12_000f32 / 40.0).powf(band as f32 / SPECTRUM_BANDS as f32);
        assert!(hz(loudest) <= 470.0 && hz(loudest + 1) >= 410.0, "loudest band {loudest}");
        assert!(f.spectrum[loudest] > 0.8);
        assert!(f.spectrum[SPECTRUM_BANDS - 1] < 0.1 && f.spectrum[0] < 0.2);
    }

    #[test]
    fn bands_react() {
        let (an, _) = run(120.0, 3.0);
        let f = an.features();
        assert!(f.level > 0.0 && f.bass >= 0.0 && f.high >= 0.0);
    }
}
