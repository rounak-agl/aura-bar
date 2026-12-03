//! Audio side: find Spotify's PipeWire stream, record only that stream with
//! `pw-record`, and turn raw samples into a few musical measurements.

use std::collections::VecDeque;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

pub const RATE: f32 = 48_000.0;
/// FFT window: 2048 samples = 43 ms, enough frequency detail for bass and key.
const WIN: usize = 2048;
/// We analyse every 512 new samples = every 10.7 ms (~94 times a second).
const HOP: usize = 512;
const HOP_SECS: f32 = HOP as f32 / RATE;
const BIN_HZ: f32 = RATE / WIN as f32;
/// Number of equaliser bands, bass first.
pub const BANDS: usize = 8;
/// Band edges in Hz, spaced evenly on a log scale like hearing is.
const BAND_EDGES: [f32; BANDS + 1] = [40.0, 90.0, 180.0, 350.0, 700.0, 1_400.0, 2_800.0, 5_600.0, 12_000.0];

/// What the audio thread reports for each hop.
#[derive(Clone, Copy, Debug, Default)]
pub struct Frame {
    /// Loudness relative to the recent loudest moment (0..=1), so Spotify's
    /// volume slider does not change how "energetic" the song looks.
    pub loud: f32,
    /// "Brightness" of the sound: the spectral centroid in Hz.
    pub centroid_hz: f32,
    /// A note or drum hit started right now.
    pub onset: bool,
    /// Long-term key estimate: Some(true) = major, Some(false) = minor.
    pub major: Option<bool>,
    pub silent: bool,
    /// Energy per band, each relative to its own recent peak (0..=1), bass first.
    pub bands: [f32; BANDS],
}

pub fn spawn(tx: Sender<Frame>, playing: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || run(tx, playing))
        .expect("failed to start audio thread");
}

enum Stop {
    ReceiverGone,
    StreamEnded,
}

fn run(tx: Sender<Frame>, playing: Arc<AtomicBool>) {
    let mut analyzer = Analyzer::new();
    loop {
        if !playing.load(Ordering::Relaxed) {
            sleep(Duration::from_millis(400));
            continue;
        }
        let Some(serial) = find_spotify_serial() else {
            sleep(Duration::from_secs(2));
            continue;
        };
        match capture(serial, &mut analyzer, &tx, &playing) {
            Ok(Stop::ReceiverGone) => return,
            Ok(Stop::StreamEnded) => sleep(Duration::from_millis(500)),
            Err(e) => {
                eprintln!("aura-helper: capture failed: {e:#}");
                sleep(Duration::from_secs(2));
            }
        }
    }
}

/// Ask PipeWire for every node and pick Spotify's audio output stream.
fn find_spotify_serial() -> Option<u64> {
    let out = Command::new("pw-dump").stderr(Stdio::null()).output().ok()?;
    let nodes: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    nodes.as_array()?.iter().find_map(|o| {
        let props = &o["info"]["props"];
        let is_output_stream = o["type"] == "PipeWire:Interface:Node" && props["media.class"] == "Stream/Output/Audio";
        let is_spotify = ["application.name", "application.process.binary", "node.name"]
            .iter()
            .any(|k| props[*k].as_str().is_some_and(|s| s.to_lowercase().contains("spotify")));
        if is_output_stream && is_spotify { props["object.serial"].as_u64() } else { None }
    })
}

/// Kills `pw-record` when this value goes out of scope, however we leave.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn capture(serial: u64, analyzer: &mut Analyzer, tx: &Sender<Frame>, playing: &AtomicBool) -> anyhow::Result<Stop> {
    let child = Command::new("pw-record")
        .args(["--target", &serial.to_string()])
        // capture.sink: record what Spotify *plays*; dont-reconnect: if Spotify's
        // stream disappears, stop instead of silently switching to the microphone.
        .args(["-P", "{ stream.capture.sink=true node.dont-reconnect=true }"])
        .args(["--rate", "48000", "--channels", "1", "--format", "f32", "--latency", "20ms", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut guard = ChildGuard(child);
    let mut stdout = guard.0.stdout.take().expect("stdout was piped");

    let mut bytes = [0u8; HOP * 4];
    let mut samples = [0f32; HOP];
    let mut paused_since: Option<Instant> = None;
    loop {
        if stdout.read_exact(&mut bytes).is_err() {
            return Ok(Stop::StreamEnded);
        }
        for (s, chunk) in samples.iter_mut().zip(bytes.chunks_exact(4)) {
            *s = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        if tx.send(analyzer.push(&samples)).is_err() {
            return Ok(Stop::ReceiverGone);
        }
        // Stop recording a few seconds after playback pauses: no work while idle.
        if playing.load(Ordering::Relaxed) {
            paused_since = None;
        } else if paused_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(3) {
            return Ok(Stop::StreamEnded);
        }
    }
}

/// Krumhansl–Kessler key profiles: how much each scale degree is "felt" in a key.
const MAJOR_PROFILE: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR_PROFILE: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

pub struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    ring: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    prev_log: Vec<f32>,
    flux_history: VecDeque<f32>,
    since_onset: f32,
    peak_rms: f32,
    band_of_bin: Vec<Option<usize>>,
    band_peak: [f32; BANDS],
    chroma: [f32; 12],
    heard_secs: f32,
    key_check: u32,
    key: KeyTracker,
}

impl Analyzer {
    pub fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(WIN);
        let scratch = vec![Complex::default(); fft.get_inplace_scratch_len()];
        // Hann window: fades each block in and out so the FFT doesn't see fake clicks at the edges.
        let window = (0..WIN)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / WIN as f32).cos())
            .collect();
        Analyzer {
            fft,
            window,
            ring: vec![0.0; WIN],
            spectrum: vec![Complex::default(); WIN],
            scratch,
            prev_log: vec![0.0; WIN / 2 + 1],
            flux_history: VecDeque::with_capacity(160),
            since_onset: 0.0,
            peak_rms: 1e-3,
            band_of_bin: (0..=WIN / 2)
                .map(|k| {
                    let hz = k as f32 * BIN_HZ;
                    BAND_EDGES.windows(2).position(|e| (e[0]..e[1]).contains(&hz))
                })
                .collect(),
            band_peak: [1e-3; BANDS],
            chroma: [0.0; 12],
            heard_secs: 0.0,
            key_check: 0,
            key: KeyTracker::default(),
        }
    }

    pub fn push(&mut self, hop: &[f32; HOP]) -> Frame {
        // Slide the window along by one hop and append the new samples.
        self.ring.copy_within(HOP.., 0);
        self.ring[WIN - HOP..].copy_from_slice(hop);

        let rms = (hop.iter().map(|s| s * s).sum::<f32>() / HOP as f32).sqrt();
        let silent = rms < 1e-4;
        // Adaptive gain: remember the loudest recent level, forget it over ~8 s.
        self.peak_rms = (self.peak_rms * (-HOP_SECS / 8.0).exp()).max(rms).max(1e-3);
        let loud = (rms / self.peak_rms).clamp(0.0, 1.0);

        for ((out, s), w) in self.spectrum.iter_mut().zip(&self.ring).zip(&self.window) {
            *out = Complex::new(s * w, 0.0);
        }
        self.fft.process_with_scratch(&mut self.spectrum, &mut self.scratch);

        let top_bin = (12_000.0 / BIN_HZ) as usize; // ignore everything above 12 kHz
        let flux_top = (2_000.0 / BIN_HZ) as usize; // onsets: bass + low mids (kicks, snares)
        let (mut weighted, mut total, mut flux, mut level) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let mut frame_chroma = [0.0f32; 12];
        let mut band_energy = [0.0f32; BANDS];
        for k in 1..=top_bin {
            let mag = self.spectrum[k].norm();
            if let Some(b) = self.band_of_bin[k] {
                band_energy[b] += mag * mag;
            }
            let hz = k as f32 * BIN_HZ;
            weighted += hz * mag;
            total += mag;
            let log = (1.0 + 10.0 * mag).ln();
            if k <= flux_top {
                flux += (log - self.prev_log[k]).max(0.0);
                level += log;
            }
            self.prev_log[k] = log;
            if (100.0..=5_000.0).contains(&hz) {
                let midi = 69.0 + 12.0 * (hz / 440.0).log2();
                frame_chroma[(midi.round() as i32).rem_euclid(12) as usize] += mag * mag;
            }
        }
        let centroid_hz = if total > 0.0 { weighted / total } else { 0.0 };

        // Relative flux: how much of the band's energy is *new* this hop (volume-independent).
        // Each band is compared with its own recent loudest moment (forgotten over ~5 s),
        // so quiet hi-hats move the edges as visibly as a big kick moves the centre.
        let mut bands = [0.0f32; BANDS];
        for (b, energy) in band_energy.iter().enumerate() {
            let amp = energy.sqrt();
            self.band_peak[b] = (self.band_peak[b] * (-HOP_SECS / 5.0).exp()).max(amp).max(1e-3);
            // power 1.6 = more contrast: quiet stays dark, hits stand out
            bands[b] = if silent { 0.0 } else { (amp / self.band_peak[b]).clamp(0.0, 1.0).powf(1.6) };
        }

        let onset = !silent && self.detect_onset(flux / (level + 1e-6));
        let major = if silent { self.key.current } else { self.update_key(&frame_chroma) };
        Frame { loud, centroid_hz, onset, major, silent, bands }
    }

    /// An onset is a jump in spectral flux well above its recent average.
    fn detect_onset(&mut self, flux: f32) -> bool {
        self.since_onset += HOP_SECS;
        let n = self.flux_history.len() as f32;
        let fired = if n >= 30.0 {
            let mean = self.flux_history.iter().sum::<f32>() / n;
            let var = self.flux_history.iter().map(|f| (f - mean).powi(2)).sum::<f32>() / n;
            flux > mean + 1.5 * var.sqrt() && flux > 0.04 && self.since_onset > 0.12
        } else {
            false
        };
        if fired {
            self.since_onset = 0.0;
        }
        if self.flux_history.len() == 140 {
            self.flux_history.pop_front(); // keep ~1.5 s of history
        }
        self.flux_history.push_back(flux);
        fired
    }

    fn update_key(&mut self, frame_chroma: &[f32; 12]) -> Option<bool> {
        let sum: f32 = frame_chroma.iter().sum();
        if sum > 0.0 {
            let alpha = HOP_SECS / 20.0; // ~20 s memory: a key, not the current chord
            for (c, f) in self.chroma.iter_mut().zip(frame_chroma) {
                *c += alpha * (f / sum - *c);
            }
            self.heard_secs += HOP_SECS;
        }
        self.key_check += 1;
        if self.key_check >= 47 && self.heard_secs > 15.0 {
            self.key_check = 0;
            self.key.observe(estimate_mode(&self.chroma), 47.0 * HOP_SECS);
        }
        self.key.current
    }
}

/// Correlate the pitch-class profile with all 24 major/minor keys; return whether the best is major.
fn estimate_mode(chroma: &[f32; 12]) -> bool {
    let mut best = (f32::MIN, true);
    for tonic in 0..12 {
        let rotated: [f32; 12] = std::array::from_fn(|i| chroma[(tonic + i) % 12]);
        for (profile, is_major) in [(&MAJOR_PROFILE, true), (&MINOR_PROFILE, false)] {
            let r = pearson(profile, &rotated);
            if r > best.0 {
                best = (r, is_major);
            }
        }
    }
    best.1
}

fn pearson(a: &[f32; 12], b: &[f32; 12]) -> f32 {
    let (ma, mb) = (a.iter().sum::<f32>() / 12.0, b.iter().sum::<f32>() / 12.0);
    let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        num += (x - ma) * (y - mb);
        da += (x - ma).powi(2);
        db += (y - mb).powi(2);
    }
    if da * db > 0.0 { num / (da * db).sqrt() } else { 0.0 }
}

/// Only change the reported mode after the new one has won for 10 s straight.
#[derive(Default)]
struct KeyTracker {
    current: Option<bool>,
    candidate: Option<bool>,
    candidate_secs: f32,
}

impl KeyTracker {
    fn observe(&mut self, major: bool, elapsed: f32) {
        if self.current == Some(major) {
            self.candidate = None;
            return;
        }
        if self.candidate == Some(major) {
            self.candidate_secs += elapsed;
        } else {
            self.candidate = Some(major);
            self.candidate_secs = elapsed;
        }
        if self.current.is_none() || self.candidate_secs >= 10.0 {
            self.current = Some(major);
            self.candidate = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, start: usize) -> [f32; HOP] {
        std::array::from_fn(|i| 0.3 * (2.0 * std::f32::consts::PI * hz * (start + i) as f32 / RATE).sin())
    }

    #[test]
    fn centroid_tracks_pitch() {
        let mut a = Analyzer::new();
        let mut last = Frame::default();
        for h in 0..10 {
            last = a.push(&tone(1_000.0, h * HOP));
        }
        assert!((last.centroid_hz - 1_000.0).abs() < 150.0, "centroid {}", last.centroid_hz);
    }

    #[test]
    fn detects_clicks_not_steady_tone() {
        let mut a = Analyzer::new();
        let mut onsets = 0;
        // 3 s of steady tone: no onsets expected after warm-up.
        for h in 0..280 {
            if a.push(&tone(220.0, h * HOP)).onset {
                onsets += 1;
            }
        }
        assert_eq!(onsets, 0);
        // Now a burst of noise-like clicks every ~0.5 s.
        let mut found = 0;
        for h in 0..300 {
            let mut buf = tone(220.0, h * HOP);
            if h % 47 == 0 {
                for (i, s) in buf.iter_mut().enumerate().take(200) {
                    *s += if i % 2 == 0 { 0.9 } else { -0.9 };
                }
            }
            if a.push(&buf).onset {
                found += 1;
            }
        }
        assert!(found >= 4, "found only {found} onsets");
    }

    #[test]
    fn c_major_chord_reads_major() {
        let mut chroma = [0.0; 12];
        for pc in [0, 4, 7, 0, 2, 5, 9, 11] {
            chroma[pc] += 1.0; // C major scale, tonic and triad weighted
        }
        chroma[0] += 2.0;
        chroma[7] += 1.0;
        assert!(estimate_mode(&chroma));
    }
}
