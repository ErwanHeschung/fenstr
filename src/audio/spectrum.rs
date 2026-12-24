//! Turns audio samples into one loudness value per bar, the way cava does: bands
//! spaced evenly on a log scale (like octaves), a long FFT for the bass (fine
//! frequency steps) and a shorter one above (quicker to react), the mean magnitude of
//! each band, weighted up with frequency so treble doesn't look dead next to bass.
//! Values are linear and unscaled: [`super::meter::Meter`] adapts them to the volume.

use std::f32::consts::PI;

/// Lowest and highest frequencies shown, in Hz.
const LOW_HZ: f32 = 50.0;
const HIGH_HZ: f32 = 12_000.0;
/// Bands whose top edge is below this use the long FFT.
const BASS_HZ: f32 = 150.0;
/// Music has much less energy up high; cava weights band `f` by `f^0.85`.
const TILT: f32 = 0.85;

pub struct Spectrum {
    bass: Fft,
    main: Fft,
    bands: Vec<Band>,
}

struct Band {
    bass: bool,
    /// Bins `[start, end)`.
    start: usize,
    end: usize,
    weight: f32,
}

impl Spectrum {
    /// `main_size` must be a power of two; the bass FFT is twice as long.
    pub fn new(sample_rate: u32, main_size: usize, band_count: usize) -> Self {
        let (bass, main) = (Fft::new(main_size * 2), Fft::new(main_size));
        let high = HIGH_HZ.min(sample_rate as f32 / 2.0);
        let ratio = (high / LOW_HZ).powf(1.0 / band_count as f32);
        let mut bands: Vec<Band> = Vec::with_capacity(band_count);
        for b in 0..band_count {
            let lo = LOW_HZ * ratio.powi(b as i32);
            let hi = lo * ratio;
            let is_bass = hi <= BASS_HZ;
            let size = if is_bass { bass.size } else { main.size };
            let bin_hz = sample_rate as f32 / size as f32;
            let bin = |f: f32| (f / bin_hz).round() as usize;
            // Each band gets its own bins, never below the previous band's.
            let previous_end = bands.last().map_or(1, |p| match (p.bass, is_bass) {
                (true, false) => (p.end * main.size).div_ceil(bass.size),
                _ => p.end,
            });
            let start = bin(lo).max(previous_end);
            let end = bin(hi).max(start + 1).min(size / 2);
            bands.push(Band {
                bass: is_bass,
                start,
                end,
                weight: ((lo * hi).sqrt() / 1000.0).powf(TILT),
            });
        }
        Self { bass, main, bands }
    }

    /// Samples the analysis looks at (the bass FFT's length).
    pub fn window_len(&self) -> usize {
        self.bass.size
    }

    /// One value per band for the most recent samples (-1..1); `samples` may be
    /// shorter than [`Self::window_len`]. A sine alone in a band one bin wide gives
    /// about its amplitude (times the band's weight).
    pub fn analyze(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        self.bass.run(samples);
        self.main.run(samples);
        out.clear();
        out.extend(self.bands.iter().map(|band| {
            let fft = if band.bass { &self.bass } else { &self.main };
            let sum: f32 = (band.start..band.end).map(|k| fft.magnitude(k)).sum();
            let mean = sum / (band.end - band.start) as f32;
            // A sine of amplitude A peaks at A·size/4 once Hann-windowed.
            mean / (fft.size as f32 / 4.0) * band.weight
        }));
    }
}

/// A Hann-windowed radix-2 FFT of a fixed size.
pub(super) struct Fft {
    pub(super) size: usize,
    window: Vec<f32>,
    /// `e^(-2πik/size)` for k < size/2.
    twiddles: Vec<(f32, f32)>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Fft {
    pub(super) fn new(size: usize) -> Self {
        assert!(size.is_power_of_two() && size >= 64);
        Self {
            size,
            window: (0..size)
                .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / size as f32).cos())
                .collect(),
            twiddles: (0..size / 2)
                .map(|k| {
                    let a = -2.0 * PI * k as f32 / size as f32;
                    (a.cos(), a.sin())
                })
                .collect(),
            re: vec![0.0; size],
            im: vec![0.0; size],
        }
    }

    pub(super) fn magnitude(&self, k: usize) -> f32 {
        self.re[k].hypot(self.im[k])
    }

    /// Transforms the last `size` samples (zero-padded in front if fewer).
    pub(super) fn run(&mut self, samples: &[f32]) {
        let n = self.size;
        let samples = &samples[samples.len().saturating_sub(n)..];
        let pad = n - samples.len();
        for i in 0..n {
            self.re[i] = if i < pad {
                0.0
            } else {
                samples[i - pad] * self.window[i]
            };
            self.im[i] = 0.0;
        }
        let bits = n.trailing_zeros();
        for i in 0..n {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if j > i {
                self.re.swap(i, j);
                self.im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let (wr, wi) = self.twiddles[k * step];
                    let (a, b) = (start + k, start + k + len / 2);
                    let tr = self.re[b] * wr - self.im[b] * wi;
                    let ti = self.re[b] * wi + self.im[b] * wr;
                    self.re[b] = self.re[a] - tr;
                    self.im[b] = self.im[a] - ti;
                    self.re[a] += tr;
                    self.im[a] += ti;
                }
            }
            len *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn tone(hz: f32, amplitude: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| amplitude * (2.0 * PI * hz * i as f32 / RATE as f32).sin())
            .collect()
    }

    fn loudest(levels: &[f32]) -> usize {
        (0..levels.len())
            .max_by(|&a, &b| levels[a].total_cmp(&levels[b]))
            .unwrap()
    }

    #[test]
    fn silence_is_zero() {
        let mut s = Spectrum::new(RATE, 2048, 40);
        let mut out = Vec::new();
        s.analyze(&[0.0; 4096], &mut out);
        assert_eq!(out, vec![0.0; 40]);
        s.analyze(&[], &mut out);
        assert_eq!(out, vec![0.0; 40]);
    }

    #[test]
    fn a_tone_lights_its_band() {
        let mut s = Spectrum::new(RATE, 2048, 40);
        let mut out = Vec::new();
        let mut previous = None;
        for hz in [60.0, 120.0, 440.0, 1000.0, 5000.0, 10_000.0] {
            s.analyze(&tone(hz, 0.25, 4096), &mut out);
            let band = loudest(&out);
            // Far from the tone, bands are much quieter.
            let far = out
                .iter()
                .enumerate()
                .filter(|&(i, _)| i.abs_diff(band) > 2)
                .map(|(_, &l)| l)
                .fold(0.0, f32::max);
            assert!(far < out[band] / 10.0, "{hz} Hz: {out:?}");
            // Higher tones land in higher bands.
            assert!(previous.is_none_or(|p| band > p), "{hz} Hz: band {band}");
            previous = Some(band);
        }
    }

    #[test]
    fn louder_is_higher() {
        let mut s = Spectrum::new(RATE, 2048, 40);
        let (mut quiet, mut loud) = (Vec::new(), Vec::new());
        s.analyze(&tone(1000.0, 0.01, 4096), &mut quiet);
        s.analyze(&tone(1000.0, 0.2, 4096), &mut loud);
        let band = loudest(&loud);
        let ratio = loud[band] / quiet[band];
        assert!((19.0..21.0).contains(&ratio), "linear: {ratio}");
    }

    #[test]
    fn bands_cover_the_range_without_overlap() {
        let s = Spectrum::new(RATE, 2048, 40);
        let hz = |b: &Band, k: usize| {
            let size = if b.bass { 4096.0 } else { 2048.0 };
            k as f32 * RATE as f32 / size
        };
        assert!(s.bands.iter().any(|b| b.bass) && s.bands.iter().any(|b| !b.bass));
        for w in s.bands.windows(2) {
            assert!(w[0].start < w[0].end);
            assert!(
                hz(&w[0], w[0].end) <= hz(&w[1], w[1].start) + 0.01,
                "overlap"
            );
        }
        let last = s.bands.last().unwrap();
        assert!(hz(last, last.end) > 10_000.0);
    }
}
