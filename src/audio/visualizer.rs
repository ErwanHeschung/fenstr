//! The bars behind the terminal text. It draws the levels the capture thread sends,
//! which only sends while a bar moves: no timer here, and nothing is drawn once the
//! bars have fallen. Faint on purpose: the text on top must stay readable.

use gpui::prelude::*;
use gpui::{
    Bounds, Context, Hsla, Task, Window, canvas, fill, linear_color_stop, linear_gradient, point,
    px, size,
};

use super::capture::Capture;

pub const BANDS: usize = 40;
/// Tallest bar, as a share of the terminal's height.
const MAX_HEIGHT: f32 = 0.45;
const GAP: f32 = 3.0;
/// Body opacity at a bar's foot, for a quiet and a full-height bar; it fades a little
/// upward. Kept low: the text sits on top.
const BODY_ALPHA: (f32, f32) = (0.10, 0.26);
const BODY_FADE: f32 = 0.45;
/// A brighter edge on top of each bar: the part that moves, so the eye follows it.
const CAP_ALPHA: (f32, f32) = (0.35, 0.75);
const CAP_HEIGHT: f32 = 2.0;

pub struct Visualizer {
    fps: u32,
    levels: Vec<f32>,
    color: Hsla,
    _capture: Capture,
    _task: Task<()>,
}

impl Visualizer {
    pub fn new(
        capture: Capture,
        frames: async_channel::Receiver<Vec<f32>>,
        fps: u32,
        color: Hsla,
        cx: &mut Context<Self>,
    ) -> Self {
        let task = cx.spawn(async move |this, cx| {
            while let Ok(levels) = frames.recv().await {
                let shown = this.update(cx, |this, cx| {
                    this.levels = levels;
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
        });
        Self {
            fps,
            levels: Vec::new(),
            color,
            _capture: capture,
            _task: task,
        }
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn set_color(&mut self, color: Hsla, cx: &mut Context<Self>) {
        if color != self.color {
            self.color = color;
            cx.notify();
        }
    }
}

impl Render for Visualizer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let levels = self.levels.clone();
        let color = self.color;
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let n = levels.len() as f32;
                let gap = px(GAP);
                let width = (bounds.size.width - gap * (n - 1.0)) / n;
                if width <= px(0.0) {
                    return;
                }
                let tallest = bounds.size.height * MAX_HEIGHT;
                for (i, &level) in levels.iter().enumerate() {
                    if level <= 0.0 {
                        continue;
                    }
                    let height = tallest * level;
                    let x = bounds.origin.x + (width + gap) * i as f32;
                    let bar = Bounds::new(point(x, bounds.bottom() - height), size(width, height));
                    let mix = |(low, high): (f32, f32)| low + (high - low) * level;
                    let body = mix(BODY_ALPHA);
                    // Angle 0 runs upward: the foot is the first stop.
                    let gradient = linear_gradient(
                        0.0,
                        linear_color_stop(color.opacity(body), 0.0),
                        linear_color_stop(color.opacity(body * BODY_FADE), 1.0),
                    );
                    let top = gpui::Corners {
                        top_left: px(2.0),
                        top_right: px(2.0),
                        bottom_left: px(0.0),
                        bottom_right: px(0.0),
                    };
                    window.paint_quad(fill(bar, gradient).corner_radii(top));
                    let cap = Bounds::new(bar.origin, size(width, px(CAP_HEIGHT).min(height)));
                    window.paint_quad(fill(cap, color.opacity(mix(CAP_ALPHA))).corner_radii(top));
                }
            },
        )
        .size_full()
    }
}
