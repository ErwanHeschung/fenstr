//! Turns band loudness into bar heights (0..1), the way cava does: the sensitivity
//! follows the music's volume, bars fall with gravity (slowly at first, then faster),
//! a short memory steadies them, and each bar lifts its neighbours a little
//! ("monstercat" smoothing), so the spectrum reads as a shape rather than noise.
//! Times are in seconds, so it looks the same at any frame rate.

/// Starting sensitivity; it climbs quickly until the first bar hits the top.
const SENS_START: f32 = 4.0;
/// While warming up, sensitivity grows by `e^(rate·dt)`.
const SENS_WARM_UP: f32 = 6.0;
/// After that, it creeps up while nothing overshoots (cava: 0.1 % a frame at 66 fps)…
const SENS_UP: f32 = 0.066;
/// …and drops while something does (cava: 2 % a frame).
const SENS_DOWN: f32 = 1.33;
/// Below this, input is hiss, not music: it doesn't raise the sensitivity.
const NOISE_FLOOR: f32 = 1e-4;
/// A full bar falls to nothing in this long (accelerating, like cava's gravity).
const FALL_TIME: f32 = 0.3;
/// Time constant of the memory that steadies the bars.
const MEMORY: f32 = 0.025;
/// A bar lifts its neighbours to its height divided by this per bar of distance.
const MONSTERCAT: f32 = 2.5;
/// Smaller heights draw nothing.
const EPSILON: f32 = 0.01;

pub struct Meter {
    sens: f32,
    warming: bool,
    /// Height when the bar started falling, and seconds since.
    peak: Vec<f32>,
    since_peak: Vec<f32>,
    /// After gravity (what the next frame compares with).
    falling: Vec<f32>,
    memory: Vec<f32>,
    levels: Vec<f32>,
}

impl Meter {
    pub fn new(bands: usize) -> Self {
        Self {
            sens: SENS_START,
            warming: true,
            peak: vec![0.0; bands],
            since_peak: vec![0.0; bands],
            falling: vec![0.0; bands],
            memory: vec![0.0; bands],
            levels: vec![0.0; bands],
        }
    }

    pub fn levels(&self) -> &[f32] {
        &self.levels
    }

    /// Bars are up (or still falling).
    pub fn is_active(&self) -> bool {
        self.levels.iter().any(|&l| l > 0.0) || self.memory.iter().any(|&m| m > EPSILON)
    }

    /// Feeds one frame of band loudness (from [`super::spectrum::Spectrum`]; zeros
    /// when the sound stopped). `false` if no bar visibly moved.
    pub fn update(&mut self, raw: &[f32], dt: f32) -> bool {
        let keep = (-dt / MEMORY).exp();
        let gravity = 1.0 / (FALL_TIME * FALL_TIME);
        let mut overshoot = false;
        let mut heights = Vec::with_capacity(raw.len());
        for (i, &r) in raw.iter().enumerate() {
            let x = r * self.sens;
            let y = if x < self.falling[i] {
                self.since_peak[i] += dt;
                let t = self.since_peak[i];
                (self.peak[i] * (1.0 - gravity * t * t)).max(x).max(0.0)
            } else {
                self.peak[i] = x;
                self.since_peak[i] = 0.0;
                x
            };
            self.falling[i] = y;
            let m = self.memory[i] * keep + y * (1.0 - keep);
            overshoot |= m > 1.0;
            // Capped, so a bar starts falling visibly as soon as the sound drops.
            let m = m.min(1.0);
            self.memory[i] = m;
            heights.push(m);
        }

        if overshoot {
            self.sens *= (-SENS_DOWN * dt).exp();
            self.warming = false;
        } else if raw.iter().any(|&r| r > NOISE_FLOOR) {
            let rate = if self.warming { SENS_WARM_UP } else { SENS_UP };
            self.sens *= (rate * dt).exp();
        }

        monstercat(&mut heights);
        let mut changed = false;
        for (level, h) in self.levels.iter_mut().zip(heights) {
            let h = if h < EPSILON { 0.0 } else { h };
            changed |= (h - *level).abs() > 0.003 || (h == 0.0) != (*level == 0.0);
            *level = h;
        }
        changed
    }
}

/// Each bar raises the others to at least its height / MONSTERCAT^distance.
fn monstercat(heights: &mut [f32]) {
    let source = heights.to_vec();
    for (z, &h) in source.iter().enumerate() {
        for side in [
            &mut (z + 1..heights.len()) as &mut dyn Iterator<Item = usize>,
            &mut (0..z).rev(),
        ] {
            let mut lifted = h;
            for m in side {
                lifted /= MONSTERCAT;
                if lifted < EPSILON {
                    break;
                }
                heights[m] = heights[m].max(lifted);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 30.0;

    fn run(meter: &mut Meter, raw: &[f32], seconds: f32) {
        for _ in 0..(seconds / DT) as usize {
            meter.update(raw, DT);
        }
    }

    fn top(meter: &Meter) -> f32 {
        meter.levels().iter().copied().fold(0.0, f32::max)
    }

    #[test]
    fn quiet_and_loud_music_both_fill_the_bars() {
        for raw in [0.0005, 0.005, 0.05, 5.0] {
            let mut meter = Meter::new(3);
            run(&mut meter, &[raw, raw / 3.0, raw / 9.0], 8.0);
            let t = top(&meter);
            assert!((0.6..=1.0).contains(&t), "input {raw}: top bar {t}");
        }
    }

    #[test]
    fn hiss_and_silence_never_raise_the_sensitivity() {
        let mut meter = Meter::new(2);
        let sens = meter.sens;
        run(&mut meter, &[0.0, 0.0], 5.0);
        run(&mut meter, &[NOISE_FLOOR / 2.0; 2], 5.0);
        assert_eq!(meter.sens, sens);
    }

    #[test]
    fn bars_fall_faster_and_faster_then_settle() {
        let mut meter = Meter::new(1);
        run(&mut meter, &[0.05], 6.0);
        let mut heights = vec![top(&meter)];
        let mut frames = 0;
        while meter.is_active() {
            meter.update(&[0.0], DT);
            heights.push(top(&meter));
            frames += 1;
            assert!(frames < 40, "never settles");
        }
        assert_eq!(meter.levels(), &[0.0]);
        assert!(!meter.is_active());
        let drops: Vec<f32> = heights.windows(2).map(|w| w[0] - w[1]).collect();
        let half = drops.len() / 2;
        assert!(drops[half..].iter().sum::<f32>() > drops[..half].iter().sum::<f32>());
        assert!(!meter.update(&[0.0], DT), "settled: no more frames");
    }

    #[test]
    fn a_bar_lifts_its_neighbours() {
        let mut h = [0.0, 0.0, 0.9, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        monstercat(&mut h);
        assert_eq!(h[2], 0.9);
        assert!((h[1] - 0.9 / MONSTERCAT).abs() < 1e-6 && (h[3] - h[1]).abs() < 1e-6);
        assert!(h[4] < h[3] && h[4] > 0.0);
        assert!(h[9] < 0.05);
    }
}
