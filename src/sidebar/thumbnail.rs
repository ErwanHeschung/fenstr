//! Live preview of a terminal in the sidebar: the real rendering, scaled down. It
//! refreshes when the terminal changes, at most `thumbnail_fps` times a second, and only
//! while the sidebar is shown.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Context, Entity, Subscription, Task, WeakEntity, Window, div};

use crate::terminal::view::TerminalView;
use crate::terminal::view::miniature::Miniature;

/// Shape used before the terminal has a size (and the limits for odd ones).
const DEFAULT_ASPECT: f32 = 0.6;
const MIN_ASPECT: f32 = 0.25;
const MAX_ASPECT: f32 = 1.0;

pub struct Thumbnail {
    view: WeakEntity<TerminalView>,
    miniature: Option<Miniature>,
    interval: Duration,
    last: Option<Instant>,
    pending: Option<Task<()>>,
    visible: bool,
    _observe: Subscription,
}

fn interval(fps: u32) -> Duration {
    Duration::from_secs(1) / fps.max(1)
}

impl Thumbnail {
    pub fn new(view: &Entity<TerminalView>, fps: u32, cx: &mut Context<Self>) -> Self {
        // The view is notified on new output and on look changes (config, image).
        let observe = cx.observe(view, |this, _, cx| this.schedule(cx));
        Self {
            view: view.downgrade(),
            miniature: None,
            interval: interval(fps),
            last: None,
            pending: None,
            visible: false,
            _observe: observe,
        }
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.interval = interval(fps);
    }

    /// Hidden thumbnails don't refresh; shown again, they catch up at once.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.refresh(cx);
        } else {
            self.pending = None;
        }
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        if !self.visible || self.pending.is_some() {
            return;
        }
        let wait = self.last.map_or(Duration::ZERO, |t| {
            self.interval.saturating_sub(t.elapsed())
        });
        if wait.is_zero() {
            self.refresh(cx);
            return;
        }
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                this.refresh(cx);
            });
        }));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.view.upgrade() else {
            return;
        };
        self.last = Some(Instant::now());
        // Not laid out yet (e.g. after a font change): keep the previous picture.
        let Some(miniature) = view.read(cx).miniature(cx) else {
            return;
        };
        if self.miniature.as_ref() != Some(&miniature) {
            self.miniature = Some(miniature);
            cx.notify();
        }
    }
}

impl Thumbnail {
    /// Height / width, kept within bounds so a very tall or wide terminal still
    /// gives a usable preview.
    pub fn aspect(&self) -> f32 {
        self.miniature
            .as_ref()
            .map(Miniature::aspect)
            .filter(|a| *a > 0.0)
            .map_or(DEFAULT_ASPECT, |a| a.clamp(MIN_ASPECT, MAX_ASPECT))
    }
}

impl Render for Thumbnail {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .aspect_ratio(1.0 / self.aspect())
            .overflow_hidden()
            .children(self.miniature.clone().map(Miniature::render))
    }
}
