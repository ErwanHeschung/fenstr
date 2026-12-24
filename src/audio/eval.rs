//! Side-by-side check of the visualizer against its first version (ignored test):
//!
//! ```sh
//! ffmpeg -i song.mp3 -t 30 -ac 1 -ar 48000 -f f32le song.raw
//! AUDIO_EVAL=song.raw AUDIO_EVAL_OUT=/tmp/eval cargo test --release audio_eval -- --ignored --nocapture
//! ```
//!
//! Writes `<name>-old.ppm` / `<name>-new.ppm` (a strip of bar snapshots above a
//! spectrogram of the bar heights over time) and prints a few numbers.

use std::path::Path;

use super::capture::SAMPLE_RATE;
use super::meter::Meter;
use super::spectrum::{Fft, Spectrum};

const BANDS: usize = super::visualizer::BANDS;
const FPS: u32 = 30;

/// The first version: one 4096 FFT, the loudest bin of each band in dB on a fixed
/// range (-62..-8 dB, +3 dB/octave), rising 60 % of the way per frame, falling 2.2/s.
struct Old {
    fft: Fft,
    bands: Vec<(usize, usize, f32)>,
    shown: Vec<f32>,
}

impl Old {
    fn new() -> Self {
        let size = 4096;
        let bin_hz = SAMPLE_RATE as f32 / size as f32;
        let ratio = (14_000.0f32 / 50.0).powf(1.0 / BANDS as f32);
        let mut next = 1;
        let bands = (0..BANDS)
            .map(|b| {
                let lo = 50.0 * ratio.powi(b as i32);
                let hi = lo * ratio;
                let start = next.max((lo / bin_hz).round() as usize);
                let end = ((hi / bin_hz).round() as usize)
                    .max(start + 1)
                    .min(size / 2);
                next = end;
                (start, end, 3.0 * ((lo * hi).sqrt() / 1000.0).log2())
            })
            .collect();
        Self {
            fft: Fft::new(size),
            bands,
            shown: vec![0.0; BANDS],
        }
    }

    fn frame(&mut self, samples: &[f32], dt: f32) -> Vec<f32> {
        self.fft.run(samples);
        let full = self.fft.size as f32 / 4.0;
        for (i, &(start, end, tilt)) in self.bands.iter().enumerate() {
            let peak = (start..end)
                .map(|k| self.fft.magnitude(k))
                .fold(0.0, f32::max);
            let t = if peak <= f32::EPSILON {
                0.0
            } else {
                ((20.0 * (peak / full).log10() + tilt + 62.0) / 54.0).clamp(0.0, 1.0)
            };
            let s = self.shown[i];
            let next = if t > s {
                s + (t - s) * 0.6
            } else {
                (s - 2.2 * dt).max(t)
            };
            self.shown[i] = if next < 0.01 { 0.0 } else { next };
        }
        self.shown.clone()
    }
}

fn frames(samples: &[f32], mut step: impl FnMut(&[f32]) -> Vec<f32>) -> Vec<Vec<f32>> {
    let hop = (SAMPLE_RATE / FPS) as usize;
    (1..samples.len() / hop)
        .map(|f| step(&samples[(f * hop).saturating_sub(8192)..f * hop]))
        .collect()
}

pub fn run_old(samples: &[f32]) -> Vec<Vec<f32>> {
    let mut old = Old::new();
    frames(samples, |s| old.frame(s, 1.0 / FPS as f32))
}

pub fn run_new(samples: &[f32]) -> Vec<Vec<f32>> {
    let mut spectrum = Spectrum::new(SAMPLE_RATE, 2048, BANDS);
    let mut meter = Meter::new(BANDS);
    let mut raw = Vec::new();
    frames(samples, |s| {
        spectrum.analyze(s, &mut raw);
        meter.update(&raw, 1.0 / FPS as f32);
        meter.levels().to_vec()
    })
}

fn stats(name: &str, frames: &[Vec<f32>]) {
    let n = frames.len().max(1) as f32;
    let mean = frames.iter().flatten().sum::<f32>() / (n * BANDS as f32);
    let full = frames
        .iter()
        .filter(|f| f.iter().any(|&l| l >= 0.99))
        .count() as f32
        / n;
    let jitter = frames
        .windows(2)
        .map(|w| {
            w[0].iter()
                .zip(&w[1])
                .map(|(a, b)| (a - b).abs())
                .sum::<f32>()
        })
        .sum::<f32>()
        / (n * BANDS as f32);
    let per_band: Vec<f32> = (0..BANDS)
        .map(|b| frames.iter().map(|f| f[b]).sum::<f32>() / n)
        .collect();
    let thirds: Vec<String> = per_band
        .chunks(BANDS / 3)
        .map(|c| format!("{:.2}", c.iter().sum::<f32>() / c.len() as f32))
        .collect();
    // Contrast within a frame: spread between its loud and quiet bars.
    let contrast = frames
        .iter()
        .map(|f| {
            let mut s = f.clone();
            s.sort_by(f32::total_cmp);
            s[BANDS * 9 / 10] - s[BANDS / 10]
        })
        .sum::<f32>()
        / n;
    println!(
        "{name:<22} mean {mean:.2}  bass/mid/treble {}  frames at top {:>3.0}%  contrast {contrast:.2}  jitter {jitter:.3}",
        thirds.join("/"),
        full * 100.0
    );
}

/// Snapshots (bars) above a spectrogram (time →, low frequencies at the bottom).
fn write_ppm(path: &Path, frames: &[Vec<f32>]) {
    const BAR_W: usize = 6;
    const SNAP_H: usize = 90;
    const SNAPS: usize = 6;
    let snap_w = BANDS * BAR_W;
    let width = (snap_w + 8) * SNAPS;
    let spec_h = BANDS * 3;
    let height = SNAP_H + 8 + spec_h;
    let mut img = vec![[24u8, 24, 37]; width * height];
    for s in 0..SNAPS {
        let f = &frames[(frames.len() - 1) * (s + 1) / (SNAPS + 1)];
        for (b, &l) in f.iter().enumerate() {
            let h = (l * SNAP_H as f32) as usize;
            for y in SNAP_H - h..SNAP_H {
                for x in 1..BAR_W - 1 {
                    img[y * width + s * (snap_w + 8) + b * BAR_W + x] = [137, 180, 250];
                }
            }
        }
    }
    for x in 0..width {
        let f = &frames[x * frames.len() / width];
        for (b, &l) in f.iter().enumerate() {
            let v = (l.clamp(0.0, 1.0) * 255.0) as u8;
            for dy in 0..3 {
                let y = height - 1 - (b * 3 + dy);
                img[y * width + x] = [v / 2, v, v];
            }
        }
    }
    let mut out = format!("P6 {width} {height} 255\n").into_bytes();
    out.extend(img.iter().flatten());
    std::fs::write(path, out).unwrap();
}

/// Milliseconds from a sound's start until its bar is halfway to its height, and from
/// its end until the bar is down to a tenth.
fn reaction(name: &str, run: fn(&[f32]) -> Vec<Vec<f32>>) {
    let rate = SAMPLE_RATE as usize;
    for hz in [70.0, 2000.0] {
        let tone = |secs: usize| {
            (0..rate * secs / 2).map(move |i| {
                0.3 * (2.0 * std::f32::consts::PI * hz * i as f32 / SAMPLE_RATE as f32).sin()
            })
        };
        // 3 s of the tone first, so the sensitivity has adapted (as during a song).
        let mut s: Vec<f32> = tone(6).collect();
        s.extend(vec![0.0f32; rate]);
        s.extend(tone(1));
        s.extend(vec![0.0; rate]);
        let frames = run(&s);
        // Frame `i` ends at sample (i + 1)·hop: frame FPS - 1 ends where the sound starts.
        let onset = 4 * FPS as usize - 1;
        let end = onset + FPS as usize / 2;
        let inside = &frames[end - 2];
        let band = (0..BANDS)
            .max_by(|&a, &b| inside[a].total_cmp(&inside[b]))
            .unwrap();
        let top = frames.iter().map(|f| f[band]).fold(0.0, f32::max);
        let frame_ms = 1000.0 / FPS as f32;
        let rise = frames[onset + 1..]
            .iter()
            .position(|f| f[band] >= top / 2.0);
        let fall = frames[end + 1..].iter().position(|f| f[band] <= top / 10.0);
        println!(
            "{name:<4} {hz:>5} Hz: up {:>4.0} ms, down {:>4.0} ms",
            rise.map_or(f32::NAN, |n| (n + 1) as f32 * frame_ms),
            fall.map_or(f32::NAN, |n| (n + 1) as f32 * frame_ms)
        );
    }
}

#[test]
#[ignore]
fn audio_reaction() {
    reaction("old", run_old);
    reaction("new", run_new);
    let samples = vec![0.1f32; SAMPLE_RATE as usize * 10];
    let start = std::time::Instant::now();
    let n = run_new(&samples).len();
    println!(
        "{:.2} ms of analysis per frame",
        start.elapsed().as_secs_f64() * 1000.0 / n as f64
    );
}

#[test]
#[ignore]
fn audio_eval() {
    let out = std::env::var("AUDIO_EVAL_OUT").unwrap_or_else(|_| "/tmp".into());
    let mut inputs: Vec<(String, Vec<f32>)> = Vec::new();
    if let Ok(path) = std::env::var("AUDIO_EVAL") {
        let bytes = std::fs::read(&path).unwrap();
        let music: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let quiet = music.iter().map(|s| s * 0.1).collect();
        inputs.push(("music".into(), music));
        inputs.push(("music-20dB".into(), quiet));
    }
    // Pink noise (Paul Kellet's filter on a xorshift), 10 s.
    let mut seed = 0x2545_f491_u32;
    let mut b = [0.0f32; 3];
    let pink = (0..SAMPLE_RATE as usize * 10)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let white = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
            b[0] = 0.99765 * b[0] + white * 0.099_046;
            b[1] = 0.963 * b[1] + white * 0.296_516_4;
            b[2] = 0.57 * b[2] + white * 1.052_691_3;
            (b[0] + b[1] + b[2] + white * 0.1848) * 0.05
        })
        .collect();
    inputs.push(("pink-noise".into(), pink));
    for (name, samples) in &inputs {
        let old = run_old(samples);
        let new = run_new(samples);
        stats(&format!("{name} old"), &old);
        stats(&format!("{name} new"), &new);
        write_ppm(&Path::new(&out).join(format!("{name}-old.ppm")), &old);
        write_ppm(&Path::new(&out).join(format!("{name}-new.ppm")), &new);
    }
}
