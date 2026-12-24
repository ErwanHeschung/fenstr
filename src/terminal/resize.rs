//! When a new window size reaches the terminal.
//!
//! Resizing reflows the whole history (3–14 ms under the terminal's lock with a full
//! 10 000-line scrollback) and makes the program in the terminal redraw (SIGWINCH).
//! Dragging the window edge changes the size every frame: applying each one made the
//! UI thread reflow at every frame and vim/htop redraw for every intermediate size.
//! Like kitty's `resize_debounce_time`, a lone resize (maximize, snapping) is applied
//! at once; during a drag the grid keeps its size (clipped to the window) until the
//! size has been still for [`SETTLE`], or at most every [`MAX_WAIT`].

use std::time::{Duration, Instant};

use super::session::GridSize;

/// A size that stayed the same this long is applied.
pub const SETTLE: Duration = Duration::from_millis(60);
/// During a long drag, the grid still follows this often.
pub const MAX_WAIT: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resize {
    /// The terminal already has this size.
    Same,
    /// Resize the terminal now.
    Apply,
    /// Not yet: come back at the next frame.
    Wait,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ResizeGate {
    /// The size asked for and since when, while it waits.
    pending: Option<(GridSize, Instant)>,
    last_applied: Option<Instant>,
}

impl ResizeGate {
    /// `wanted`: the size the layout gives; `current`: the terminal's.
    pub fn offer(&mut self, wanted: GridSize, current: GridSize, now: Instant) -> Resize {
        if wanted == current {
            self.pending = None;
            return Resize::Same;
        }
        let since = match self.pending {
            Some((size, since)) if size == wanted => since,
            _ => now,
        };
        let alone = self
            .last_applied
            .is_none_or(|t| now.saturating_duration_since(t) >= MAX_WAIT);
        let settled = now.saturating_duration_since(since) >= SETTLE;
        if alone || settled {
            self.pending = None;
            self.last_applied = Some(now);
            Resize::Apply
        } else {
            self.pending = Some((wanted, since));
            Resize::Wait
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(cols: u16) -> GridSize {
        GridSize {
            cols,
            rows: 30,
            cell_width: 9,
            cell_height: 18,
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_lone_resize_is_applied_at_once() {
        let mut gate = ResizeGate::default();
        let t = Instant::now();
        assert_eq!(gate.offer(size(80), size(80), t), Resize::Same);
        assert_eq!(gate.offer(size(100), size(80), t), Resize::Apply);
        // Much later, another one (unmaximize): at once too.
        assert_eq!(gate.offer(size(80), size(100), t + ms(2000)), Resize::Apply);
    }

    #[test]
    fn a_drag_waits_until_the_size_is_still() {
        let mut gate = ResizeGate::default();
        let t = Instant::now();
        assert_eq!(gate.offer(size(81), size(80), t), Resize::Apply);
        // A new size every frame: held back.
        for (i, cols) in (82..88).enumerate() {
            let at = t + ms(16 * (i as u64 + 1));
            assert_eq!(gate.offer(size(cols), size(81), at), Resize::Wait);
        }
        // The pointer stops at 87 columns (last change at 96 ms).
        assert_eq!(gate.offer(size(87), size(81), t + ms(140)), Resize::Wait);
        assert_eq!(gate.offer(size(87), size(81), t + ms(160)), Resize::Apply);
        assert_eq!(gate.offer(size(87), size(87), t + ms(176)), Resize::Same);
    }

    #[test]
    fn a_long_drag_still_follows_now_and_then() {
        let mut gate = ResizeGate::default();
        let t = Instant::now();
        assert_eq!(gate.offer(size(81), size(80), t), Resize::Apply);
        let mut applied = Vec::new();
        for i in 1..40u64 {
            if gate.offer(size(81 + i as u16), size(81), t + ms(16 * i)) == Resize::Apply {
                applied.push(16 * i);
            }
        }
        assert_eq!(applied, [256, 512]);
    }
}
