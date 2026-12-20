//! Cursor motion: framerate-independent exponential smoothing toward the target cell,
//! plus an optional trail that follows more slowly.
//!
//! Positions are in cells (fractional while moving). Single-cell moves on the same row
//! (typing, backspace) snap so the cursor never lags behind the text.

use std::time::Instant;

use crate::config::model::CursorMotion;

/// The trail moves at this fraction of the cursor speed.
const TRAIL_SPEED_FACTOR: f32 = 0.35;
/// Closer than this (in cells), a position snaps to its target.
const SETTLE_DISTANCE: f32 = 0.02;
/// Longest frame step used for smoothing (a stalled frame must not teleport).
const MAX_STEP_SECS: f32 = 1.0 / 30.0;
/// Step assumed for the first frame of a movement.
const FIRST_STEP_SECS: f32 = 1.0 / 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CellPos {
    pub col: f32,
    pub row: f32,
}

impl CellPos {
    fn of(row: usize, col: usize) -> Self {
        Self {
            col: col as f32,
            row: row as f32,
        }
    }

    fn distance(self, other: Self) -> f32 {
        (self.col - other.col).hypot(self.row - other.row)
    }

    /// Moves toward `target` by fraction `t` (0–1); snaps when close.
    fn approach(&mut self, target: Self, t: f32) {
        self.col += (target.col - self.col) * t;
        self.row += (target.row - self.row) * t;
        if self.distance(target) < SETTLE_DISTANCE {
            *self = target;
        }
    }
}

#[derive(Debug, Default)]
pub struct CursorAnimator {
    /// Last target cell `(row, col)`; `None` while the cursor is hidden.
    target: Option<(usize, usize)>,
    pos: CellPos,
    trail: CellPos,
    last_frame: Option<Instant>,
}

impl CursorAnimator {
    /// Advances the animation to `now`. Returns whether another frame is needed.
    pub fn update(
        &mut self,
        target: Option<(usize, usize)>,
        now: Instant,
        cfg: CursorMotion,
    ) -> bool {
        let Some((row, col)) = target else {
            self.target = None;
            self.last_frame = None;
            return false;
        };
        let goal = CellPos::of(row, col);
        match self.target {
            // Appearing (or first frame): no animation from a stale position.
            None => {
                self.pos = goal;
                self.trail = goal;
            }
            Some((old_row, old_col)) if (old_row, old_col) != (row, col) => {
                let typing = old_row == row && old_col.abs_diff(col) <= 1;
                if typing || !cfg.animation {
                    self.pos = goal;
                }
                if typing || !cfg.trail {
                    self.trail = self.pos;
                }
            }
            Some(_) => {}
        }
        self.target = Some((row, col));

        let dt = self
            .last_frame
            .map_or(FIRST_STEP_SECS, |last| {
                now.saturating_duration_since(last).as_secs_f32()
            })
            .min(MAX_STEP_SECS);
        let step = |speed: f32| 1.0 - (-dt * speed).exp();
        self.pos.approach(goal, step(cfg.speed));
        if cfg.trail {
            self.trail
                .approach(goal, step(cfg.speed * TRAIL_SPEED_FACTOR));
        } else {
            self.trail = self.pos;
        }

        let moving = self.pos != goal || self.trail != goal;
        self.last_frame = moving.then_some(now);
        moving
    }

    /// Where to draw the cursor.
    pub fn pos(&self) -> CellPos {
        self.pos
    }

    /// Where the trail's tail is, if it is visibly behind the cursor.
    pub fn trail(&self) -> Option<CellPos> {
        (self.trail.distance(self.pos) > SETTLE_DISTANCE).then_some(self.trail)
    }

    /// The cursor is drawn exactly on its cell.
    pub fn is_settled(&self) -> bool {
        self.target
            .is_some_and(|(row, col)| self.pos == CellPos::of(row, col))
    }
}

/// Convex hull (counter-clockwise, no repeated points) of a small point set.
pub fn convex_hull(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: (f32, f32), a: (f32, f32), b: (f32, f32)| {
        (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
    };
    let mut hull: Vec<(f32, f32)> = Vec::with_capacity(pts.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &(f32, f32)>> = if pass == 0 {
            Box::new(pts.iter())
        } else {
            Box::new(pts.iter().rev())
        };
        for &p in iter {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const ON: CursorMotion = CursorMotion {
        animation: true,
        speed: 28.0,
        trail: false,
    };

    fn run(
        anim: &mut CursorAnimator,
        target: (usize, usize),
        start: Instant,
        frames: u32,
    ) -> Instant {
        let mut now = start;
        for _ in 0..frames {
            now += Duration::from_millis(16);
            anim.update(Some(target), now, ON);
        }
        now
    }

    #[test]
    fn first_position_and_typing_snap() {
        let mut a = CursorAnimator::default();
        let t0 = Instant::now();
        assert!(!a.update(Some((3, 4)), t0, ON));
        assert_eq!(a.pos(), CellPos::of(3, 4));
        assert!(!a.update(Some((3, 5)), t0, ON), "typing moves one cell");
        assert_eq!(a.pos(), CellPos::of(3, 5));
        assert!(!a.update(Some((3, 4)), t0, ON), "backspace too");
    }

    #[test]
    fn jumps_glide_and_settle() {
        let mut a = CursorAnimator::default();
        let t0 = Instant::now();
        a.update(Some((0, 0)), t0, ON);
        assert!(a.update(Some((10, 0)), t0, ON));
        let mid = a.pos();
        assert!(mid.row > 0.0 && mid.row < 10.0, "{mid:?}");
        assert!(!a.is_settled());
        run(&mut a, (10, 0), t0, 60);
        assert!(a.is_settled());
        assert!(!a.update(Some((10, 0)), t0 + Duration::from_secs(2), ON));
    }

    #[test]
    fn smoothing_is_framerate_independent() {
        let t0 = Instant::now();
        let (mut slow, mut fast) = (CursorAnimator::default(), CursorAnimator::default());
        for a in [&mut slow, &mut fast] {
            a.update(Some((0, 0)), t0, ON);
            a.update(Some((0, 40)), t0, ON);
        }
        // Same 96 ms at 30 fps and at 120 fps.
        let mut now = t0;
        for _ in 0..3 {
            now += Duration::from_millis(32);
            slow.update(Some((0, 40)), now, ON);
        }
        let mut now = t0;
        for _ in 0..12 {
            now += Duration::from_millis(8);
            fast.update(Some((0, 40)), now, ON);
        }
        assert!((slow.pos().col - fast.pos().col).abs() < 1.0);
    }

    #[test]
    fn disabled_animation_jumps() {
        let off = CursorMotion {
            animation: false,
            ..ON
        };
        let mut a = CursorAnimator::default();
        let t0 = Instant::now();
        a.update(Some((0, 0)), t0, off);
        assert!(!a.update(Some((20, 30)), t0, off));
        assert_eq!(a.pos(), CellPos::of(20, 30));
        assert_eq!(a.trail(), None);
    }

    #[test]
    fn trail_lags_behind_then_catches_up() {
        let cfg = CursorMotion { trail: true, ..ON };
        let mut a = CursorAnimator::default();
        let t0 = Instant::now();
        a.update(Some((0, 0)), t0, cfg);
        a.update(Some((0, 30)), t0, cfg);
        let mut now = t0;
        for _ in 0..5 {
            now += Duration::from_millis(16);
            a.update(Some((0, 30)), now, cfg);
        }
        let trail = a.trail().expect("trail visible while moving");
        assert!(trail.col < a.pos().col);
        for _ in 0..200 {
            now += Duration::from_millis(16);
            a.update(Some((0, 30)), now, cfg);
        }
        assert_eq!(a.trail(), None);
    }

    #[test]
    fn hull_of_two_offset_rects() {
        let pts = [
            (0.0, 0.0),
            (1.0, 0.0),
            (1.0, 1.0),
            (0.0, 1.0),
            (5.0, 3.0),
            (6.0, 3.0),
            (6.0, 4.0),
            (5.0, 4.0),
        ];
        let hull = convex_hull(&pts);
        assert_eq!(hull.len(), 6);
        assert!(!hull.contains(&(1.0, 1.0)) && !hull.contains(&(5.0, 3.0)));
    }
}
