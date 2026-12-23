//! Box-drawing, block and Powerline characters drawn as shapes instead of font glyphs,
//! so lines join across cells and prompt segments have no seams.
//!
//! Shapes are in cell-local pixels: (0, 0) is the cell's top-left corner.

use std::f32::consts::FRAC_PI_2;

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        alpha: f32,
    },
    /// Filled polygon, alpha 1.
    Polygon(Vec<(f32, f32)>),
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Shape {
    Shape::Rect {
        x,
        y,
        w,
        h,
        alpha: 1.0,
    }
}

/// Whether `c` is drawn by [`shapes`] rather than by the font.
pub fn is_custom(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259F}' | '\u{E0B0}'..='\u{E0BF}')
}

/// Shapes for `c` in a `w`×`h` cell, with light lines `light` px thick.
pub fn shapes(c: char, w: f32, h: f32, light: f32) -> Option<Vec<Shape>> {
    let cell = Cell { w, h, t: light };
    let cp = c as u32;
    match cp {
        0x2504..=0x2507 => Some(cell.dashes(cp - 0x2504, 3)),
        0x2508..=0x250B => Some(cell.dashes(cp - 0x2508, 4)),
        0x254C..=0x254F => Some(cell.dashes(cp - 0x254C, 2)),
        0x2500..=0x254B | 0x2550..=0x256C | 0x2574..=0x257F => Some(cell.arms(arms(cp)?)),
        0x256D..=0x2570 => Some(cell.arc(cp)),
        0x2571..=0x2573 => Some(cell.diagonals(cp)),
        0x2580..=0x259F => Some(cell.block(cp)),
        0xE0B0..=0xE0BF => Some(cell.powerline(cp)),
        _ => None,
    }
}

/// Line weight of one arm: none, light, heavy or double.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum W {
    N,
    L,
    H,
    D,
}

/// Arms in order up, right, down, left.
type Arms = [W; 4];
const UP: usize = 0;
const RIGHT: usize = 1;
const DOWN: usize = 2;
const LEFT: usize = 3;

fn arms(cp: u32) -> Option<Arms> {
    use W::{D, H, L, N};
    // Unicode "Box Drawing" block, in code point order: [up, right, down, left].
    #[rustfmt::skip]
    const LINES: [Arms; 76] = [
        [N,L,N,L], [N,H,N,H], [L,N,L,N], [H,N,H,N], // ─ ━ │ ┃
        [N,L,N,L], [N,H,N,H], [L,N,L,N], [H,N,H,N], // ┄ ┅ ┆ ┇ (dashes handled apart)
        [N,L,N,L], [N,H,N,H], [L,N,L,N], [H,N,H,N], // ┈ ┉ ┊ ┋
        [N,L,L,N], [N,H,L,N], [N,L,H,N], [N,H,H,N], // ┌ ┍ ┎ ┏
        [N,N,L,L], [N,N,L,H], [N,N,H,L], [N,N,H,H], // ┐ ┑ ┒ ┓
        [L,L,N,N], [L,H,N,N], [H,L,N,N], [H,H,N,N], // └ ┕ ┖ ┗
        [L,N,N,L], [L,N,N,H], [H,N,N,L], [H,N,N,H], // ┘ ┙ ┚ ┛
        [L,L,L,N], [L,H,L,N], [H,L,L,N], [L,L,H,N], // ├ ┝ ┞ ┟
        [H,L,H,N], [H,H,L,N], [L,H,H,N], [H,H,H,N], // ┠ ┡ ┢ ┣
        [L,N,L,L], [L,N,L,H], [H,N,L,L], [L,N,H,L], // ┤ ┥ ┦ ┧
        [H,N,H,L], [H,N,L,H], [L,N,H,H], [H,N,H,H], // ┨ ┩ ┪ ┫
        [N,L,L,L], [N,L,L,H], [N,H,L,L], [N,H,L,H], // ┬ ┭ ┮ ┯
        [N,L,H,L], [N,L,H,H], [N,H,H,L], [N,H,H,H], // ┰ ┱ ┲ ┳
        [L,L,N,L], [L,L,N,H], [L,H,N,L], [L,H,N,H], // ┴ ┵ ┶ ┷
        [H,L,N,L], [H,L,N,H], [H,H,N,L], [H,H,N,H], // ┸ ┹ ┺ ┻
        [L,L,L,L], [L,L,L,H], [L,H,L,L], [L,H,L,H], // ┼ ┽ ┾ ┿
        [H,L,L,L], [L,L,H,L], [H,L,H,L], [H,L,L,H], // ╀ ╁ ╂ ╃
        [H,H,L,L], [L,L,H,H], [L,H,H,L], [H,H,L,H], // ╄ ╅ ╆ ╇
        [L,H,H,H], [H,L,H,H], [H,H,H,L], [H,H,H,H], // ╈ ╉ ╊ ╋
    ];
    #[rustfmt::skip]
    const DOUBLES: [Arms; 29] = [
        [N,D,N,D], [D,N,D,N],                       // ═ ║
        [N,D,L,N], [N,L,D,N], [N,D,D,N],            // ╒ ╓ ╔
        [N,N,L,D], [N,N,D,L], [N,N,D,D],            // ╕ ╖ ╗
        [L,D,N,N], [D,L,N,N], [D,D,N,N],            // ╘ ╙ ╚
        [L,N,N,D], [D,N,N,L], [D,N,N,D],            // ╛ ╜ ╝
        [L,D,L,N], [D,L,D,N], [D,D,D,N],            // ╞ ╟ ╠
        [L,N,L,D], [D,N,D,L], [D,N,D,D],            // ╡ ╢ ╣
        [N,D,L,D], [N,L,D,L], [N,D,D,D],            // ╤ ╥ ╦
        [L,D,N,D], [D,L,N,L], [D,D,N,D],            // ╧ ╨ ╩
        [L,D,L,D], [D,L,D,L], [D,D,D,D],            // ╪ ╫ ╬
    ];
    #[rustfmt::skip]
    const HALVES: [Arms; 12] = [
        [N,N,N,L], [L,N,N,N], [N,L,N,N], [N,N,L,N], // ╴ ╵ ╶ ╷
        [N,N,N,H], [H,N,N,N], [N,H,N,N], [N,N,H,N], // ╸ ╹ ╺ ╻
        [N,H,N,L], [L,N,H,N], [N,L,N,H], [H,N,L,N], // ╼ ╽ ╾ ╿
    ];
    match cp {
        0x2500..=0x254B => LINES.get((cp - 0x2500) as usize).copied(),
        0x2550..=0x256C => DOUBLES.get((cp - 0x2550) as usize).copied(),
        0x2574..=0x257F => HALVES.get((cp - 0x2574) as usize).copied(),
        _ => None,
    }
}

/// Line along `axis` from `start` (distance from the center toward the arm's edge,
/// negative = past the center) to the edge, `off` across from the center line.
struct Cell {
    w: f32,
    h: f32,
    /// Light line thickness.
    t: f32,
}

impl Cell {
    fn cx(&self) -> f32 {
        (self.w / 2.0).floor()
    }

    fn cy(&self) -> f32 {
        (self.h / 2.0).floor()
    }

    /// Distance between the center line and each line of a double line.
    fn gap(&self) -> f32 {
        self.t.max(1.0)
    }

    fn thickness(&self, w: W) -> f32 {
        match w {
            W::H => self.t * 2.0,
            _ => self.t,
        }
    }

    /// Half the width a perpendicular arm occupies around the center line.
    fn half_extent(&self, w: W) -> f32 {
        match w {
            W::N => 0.0,
            W::D => self.gap() + self.t / 2.0,
            _ => self.thickness(w) / 2.0,
        }
    }

    /// One straight line of arm `dir`, from `start` (see [`Cell`]) to the edge.
    fn segment(&self, dir: usize, start: f32, off: f32, thick: f32) -> Shape {
        let (cx, cy) = (self.cx(), self.cy());
        match dir {
            UP => rect(cx + off - thick / 2.0, 0.0, thick, (cy - start).max(0.0)),
            DOWN => rect(
                cx + off - thick / 2.0,
                cy + start,
                thick,
                (self.h - cy - start).max(0.0),
            ),
            RIGHT => rect(
                cx + start,
                cy + off - thick / 2.0,
                (self.w - cx - start).max(0.0),
                thick,
            ),
            _ => rect(0.0, cy + off - thick / 2.0, (cx - start).max(0.0), thick),
        }
    }

    fn arms(&self, a: Arms) -> Vec<Shape> {
        let mut out = Vec::new();
        let d = self.gap();
        let t = self.t;
        for dir in 0..4 {
            let weight = a[dir];
            if weight == W::N {
                continue;
            }
            let opposite = a[(dir + 2) % 4];
            // Perpendicular arms on the "negative" and "positive" across sides: left/right
            // for vertical arms, up/down for horizontal ones.
            let (neg, pos) = if dir == UP || dir == DOWN {
                (a[LEFT], a[RIGHT])
            } else {
                (a[UP], a[DOWN])
            };
            if weight == W::D {
                for (side, mine, other) in [(-1.0, neg, pos), (1.0, pos, neg)] {
                    let start = if mine == W::D {
                        d - t / 2.0
                    } else if mine != W::N {
                        -self.half_extent(mine)
                    } else if opposite != W::N {
                        0.0
                    } else {
                        -self.half_extent(other)
                    };
                    out.push(self.segment(dir, start, side * d, t));
                }
            } else {
                let start = if neg == W::D || pos == W::D {
                    if neg != W::N && pos != W::N && opposite == W::N {
                        d - t / 2.0
                    } else if opposite != W::N {
                        0.0
                    } else {
                        -(d + t / 2.0)
                    }
                } else {
                    -self.half_extent(neg).max(self.half_extent(pos))
                };
                out.push(self.segment(dir, start, 0.0, self.thickness(weight)));
            }
        }
        out
    }

    /// ┄┅┆┇┈┉┊┋╌╍╎╏: `variant` = light/heavy × horizontal/vertical.
    fn dashes(&self, variant: u32, count: u32) -> Vec<Shape> {
        let heavy = variant % 2 == 1;
        let vertical = (variant / 2) % 2 == 1;
        let thick = if heavy { self.t * 2.0 } else { self.t };
        let len = if vertical { self.h } else { self.w };
        let slot = len / count as f32;
        let dash = (slot * 0.6).max(1.0);
        (0..count)
            .map(|i| {
                let at = i as f32 * slot + (slot - dash) / 2.0;
                if vertical {
                    rect(self.cx() - thick / 2.0, at, thick, dash)
                } else {
                    rect(at, self.cy() - thick / 2.0, dash, thick)
                }
            })
            .collect()
    }

    /// ╭ ╮ ╯ ╰
    fn arc(&self, cp: u32) -> Vec<Shape> {
        // Direction of the vertical (dv) and horizontal (dh) arms.
        let (dv, dh) = match cp {
            0x256D => (1.0, 1.0),
            0x256E => (1.0, -1.0),
            0x256F => (-1.0, -1.0),
            _ => (-1.0, 1.0),
        };
        let (cx, cy, t) = (self.cx(), self.cy(), self.t);
        let r = cx.min(cy).max(t);
        let (ox, oy) = (cx + dh * r, cy + dv * r);
        const STEPS: usize = 12;
        let point = |radius: f32, i: usize| {
            let phi = FRAC_PI_2 * i as f32 / STEPS as f32;
            (ox - dh * radius * phi.cos(), oy - dv * radius * phi.sin())
        };
        let mut ring: Vec<(f32, f32)> = (0..=STEPS).map(|i| point(r + t / 2.0, i)).collect();
        ring.extend((0..=STEPS).rev().map(|i| point(r - t / 2.0, i)));
        let mut out = vec![Shape::Polygon(ring)];
        // Straight parts from the arc's ends to the cell edges.
        let vy = cy + dv * r;
        out.push(if dv > 0.0 {
            rect(cx - t / 2.0, vy, t, self.h - vy)
        } else {
            rect(cx - t / 2.0, 0.0, t, vy)
        });
        let hx = cx + dh * r;
        out.push(if dh > 0.0 {
            rect(hx, cy - t / 2.0, self.w - hx, t)
        } else {
            rect(0.0, cy - t / 2.0, hx, t)
        });
        out
    }

    /// ╱ ╲ ╳
    fn diagonals(&self, cp: u32) -> Vec<Shape> {
        let (w, h, t) = (self.w, self.h, self.t);
        let mut out = Vec::new();
        if cp != 0x2572 {
            out.push(line(w, 0.0, 0.0, h, t));
        }
        if cp != 0x2571 {
            out.push(line(0.0, 0.0, w, h, t));
        }
        out
    }

    /// ▀▁▂…▟
    fn block(&self, cp: u32) -> Vec<Shape> {
        let (w, h) = (self.w, self.h);
        let eighth_h = |n: f32| h * n / 8.0;
        let eighth_w = |n: f32| w * n / 8.0;
        let (hw, hh) = (w / 2.0, h / 2.0);
        let quads = |ul: bool, ur: bool, ll: bool, lr: bool| {
            [(ul, 0.0, 0.0), (ur, hw, 0.0), (ll, 0.0, hh), (lr, hw, hh)]
                .into_iter()
                .filter(|q| q.0)
                .map(|(_, x, y)| rect(x, y, hw, hh))
                .collect()
        };
        let shade = |alpha: f32| {
            vec![Shape::Rect {
                x: 0.0,
                y: 0.0,
                w,
                h,
                alpha,
            }]
        };
        match cp {
            0x2580 => vec![rect(0.0, 0.0, w, hh)],
            0x2581..=0x2588 => {
                let n = (cp - 0x2580) as f32;
                vec![rect(0.0, h - eighth_h(n), w, eighth_h(n))]
            }
            0x2589..=0x258F => {
                let n = (0x2590 - cp) as f32;
                vec![rect(0.0, 0.0, eighth_w(n), h)]
            }
            0x2590 => vec![rect(hw, 0.0, w - hw, h)],
            0x2591 => shade(0.25),
            0x2592 => shade(0.5),
            0x2593 => shade(0.75),
            0x2594 => vec![rect(0.0, 0.0, w, eighth_h(1.0))],
            0x2595 => vec![rect(w - eighth_w(1.0), 0.0, eighth_w(1.0), h)],
            0x2596 => quads(false, false, true, false),
            0x2597 => quads(false, false, false, true),
            0x2598 => quads(true, false, false, false),
            0x2599 => quads(true, false, true, true),
            0x259A => quads(true, false, false, true),
            0x259B => quads(true, true, true, false),
            0x259C => quads(true, true, false, true),
            0x259D => quads(false, true, false, false),
            0x259E => quads(false, true, true, false),
            _ => quads(false, true, true, true),
        }
    }

    /// Nerd Font Powerline separators U+E0B0–U+E0BF. A solid separator's straight side
    /// goes `o` into the next cell: that cell has the separator's color as background,
    /// and two anti-aliased edges meeting mid-pixel would leave a darker seam.
    fn powerline(&self, cp: u32) -> Vec<Shape> {
        let (w, h, t) = (self.w, self.h, self.t);
        let mid = h / 2.0;
        let o = (w * 0.15).min(1.0);
        let poly = |pts: &[(f32, f32)]| vec![Shape::Polygon(pts.to_vec())];
        let cap = |cx: f32, dir: f32| {
            let mut pts = half_ellipse(cx, mid, w, mid, dir, None);
            pts.extend([(cx - dir * o, h), (cx - dir * o, 0.0)]);
            vec![Shape::Polygon(pts)]
        };
        match cp {
            0xE0B0 => poly(&[(-o, 0.0), (0.0, 0.0), (w, mid), (0.0, h), (-o, h)]),
            0xE0B2 => poly(&[(w + o, 0.0), (w, 0.0), (0.0, mid), (w, h), (w + o, h)]),
            0xE0B1 => vec![line(0.0, 0.0, w, mid, t), line(w, mid, 0.0, h, t)],
            0xE0B3 => vec![line(w, 0.0, 0.0, mid, t), line(0.0, mid, w, h, t)],
            0xE0B4 => cap(0.0, 1.0),
            0xE0B5 => poly(&half_ellipse(0.0, mid, w, mid, 1.0, Some(t))),
            0xE0B6 => cap(w, -1.0),
            0xE0B7 => poly(&half_ellipse(w, mid, w, mid, -1.0, Some(t))),
            0xE0B8 => poly(&[(-o, 0.0), (0.0, 0.0), (w, h), (-o, h)]),
            0xE0BA => poly(&[(w, 0.0), (w + o, 0.0), (w + o, h), (0.0, h)]),
            0xE0BC => poly(&[(-o, 0.0), (w, 0.0), (0.0, h), (-o, h)]),
            0xE0BE => poly(&[(0.0, 0.0), (w + o, 0.0), (w + o, h), (w, h)]),
            0xE0B9 | 0xE0BF => vec![line(0.0, 0.0, w, h, t)],
            _ => vec![line(0.0, h, w, 0.0, t)], // E0BB, E0BD
        }
    }
}

/// A straight line of thickness `t` as a quadrilateral.
fn line(x0: f32, y0: f32, x1: f32, y1: f32, t: f32) -> Shape {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = dx.hypot(dy).max(f32::EPSILON);
    let (nx, ny) = (-dy / len * t / 2.0, dx / len * t / 2.0);
    Shape::Polygon(vec![
        (x0 + nx, y0 + ny),
        (x1 + nx, y1 + ny),
        (x1 - nx, y1 - ny),
        (x0 - nx, y0 - ny),
    ])
}

/// Half an ellipse centered at (`cx`, `cy`) bulging toward `dir` (+1 right, -1 left);
/// solid, or an outline `stroke` thick.
fn half_ellipse(
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    dir: f32,
    stroke: Option<f32>,
) -> Vec<(f32, f32)> {
    const STEPS: usize = 24;
    let arc = |rx: f32, ry: f32| {
        (0..=STEPS).map(move |i| {
            let a = -FRAC_PI_2 + std::f32::consts::PI * i as f32 / STEPS as f32;
            (cx + dir * rx * a.cos(), cy + ry * a.sin())
        })
    };
    let mut pts: Vec<(f32, f32)> = arc(rx, ry).collect();
    match stroke {
        None => {}
        Some(t) => {
            let inner: Vec<_> = arc((rx - t).max(0.0), (ry - t).max(0.0)).collect();
            pts.extend(inner.into_iter().rev());
        }
    }
    pts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(shapes: &[Shape]) -> (f32, f32, f32, f32) {
        let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut add = |x: f32, y: f32| {
            b.0 = b.0.min(x);
            b.1 = b.1.min(y);
            b.2 = b.2.max(x);
            b.3 = b.3.max(y);
        };
        for s in shapes {
            match s {
                Shape::Rect { x, y, w, h, .. } => {
                    add(*x, *y);
                    add(x + w, y + h);
                }
                Shape::Polygon(pts) => pts.iter().for_each(|p| add(p.0, p.1)),
            }
        }
        b
    }

    #[test]
    fn every_char_in_the_ranges_has_shapes() {
        for c in ('\u{2500}'..='\u{259F}').chain('\u{E0B0}'..='\u{E0BF}') {
            let s = shapes(c, 8.0, 17.0, 1.0);
            let s = s.unwrap_or_else(|| panic!("no shapes for {c} U+{:04X}", c as u32));
            assert!(!s.is_empty(), "{c}");
            assert!(is_custom(c));
        }
        assert!(!is_custom('a') && !is_custom('\u{E0A0}'));
    }

    #[test]
    fn lines_reach_the_cell_edges() {
        // ┼ spans the whole cell in both directions, so neighbours connect.
        assert_eq!(
            bounds(&shapes('┼', 8.0, 16.0, 1.0).unwrap()),
            (0.0, 0.0, 8.0, 16.0)
        );
        // ─ is one cell wide and centered vertically.
        let b = bounds(&shapes('─', 8.0, 16.0, 1.0).unwrap());
        assert_eq!((b.0, b.2), (0.0, 8.0));
        assert!(b.1 >= 7.0 && b.3 <= 9.0);
    }

    #[test]
    fn corners_close_without_gaps() {
        // ┌: the horizontal arm reaches back over the vertical one.
        let s = shapes('┌', 8.0, 16.0, 1.0).unwrap();
        let horizontal_starts: Vec<f32> = s
            .iter()
            .filter_map(|s| match s {
                Shape::Rect { x, h, .. } if *h == 1.0 => Some(*x),
                _ => None,
            })
            .collect();
        assert_eq!(horizontal_starts, vec![3.5]);
        // ╔: outer lines meet at the outer corner, inner lines at the inner one.
        let b = bounds(&shapes('╔', 8.0, 16.0, 1.0).unwrap());
        assert_eq!((b.2, b.3), (8.0, 16.0));
        assert!(b.0 > 0.0 && b.1 > 0.0);
    }

    #[test]
    fn powerline_triangle_fills_the_cell_height() {
        let s = shapes('\u{E0B0}', 8.0, 16.0, 1.0).unwrap();
        // The flat side reaches 1px into the previous cell (no seam), the tip ends at
        // the cell's edge.
        assert_eq!(bounds(&s), (-1.0, 0.0, 8.0, 16.0));
    }

    #[test]
    fn round_caps_overlap_their_pill() {
        // Right cap: flat side on the left, into the pill's last cell.
        let right = bounds(&shapes('\u{E0B4}', 8.0, 16.0, 1.0).unwrap());
        assert_eq!((right.0, right.1, right.3), (-1.0, 0.0, 16.0));
        assert!((right.2 - 8.0).abs() < 1e-4);
        // Left cap: flat side on the right.
        let left = bounds(&shapes('\u{E0B6}', 8.0, 16.0, 1.0).unwrap());
        assert_eq!(left.2, 9.0);
        assert!(left.0.abs() < 1e-4);
    }

    #[test]
    fn shades_are_translucent() {
        let s = shapes('▒', 8.0, 16.0, 1.0).unwrap();
        assert!(matches!(s[0], Shape::Rect { alpha, .. } if alpha == 0.5));
    }
}
