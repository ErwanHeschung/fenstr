//! Starts and stops the audio visualizer to match the config, and its menu toggle.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, Hsla, StyleRefinement, Window, div};
use gpui_component::WindowExt;
use gpui_component::notification::Notification;

use super::FenstrApp;
use crate::audio::capture::Capture;
use crate::audio::visualizer::{BANDS, Visualizer};
use crate::config::load;
use crate::terminal::view::TerminalView;

impl FenstrApp {
    fn visualizer_color(&self) -> Hsla {
        self.chrome.accent
    }

    /// With the visualizer on: the card's background, then the bars, both under the
    /// (transparent) terminal card. See [`TerminalView::backdrop`].
    pub(super) fn audio_layers(
        &self,
        view: Option<&Entity<TerminalView>>,
        cx: &gpui::App,
    ) -> Vec<AnyElement> {
        let Some(view) = view.filter(|_| self.config.audio_visualizer) else {
            return Vec::new();
        };
        let view = view.read(cx);
        let mut layers = vec![view.backdrop().into_any_element()];
        if let Some(bars) = &self.visualizer {
            let (bottom, side) = view.bars_inset();
            layers.push(
                div()
                    .absolute()
                    .top_0()
                    .bottom(bottom)
                    .left(side)
                    .right(side)
                    .child(bars.clone().cached(StyleRefinement::default().size_full()))
                    .into_any_element(),
            );
        }
        layers
    }

    /// After startup and each reload.
    pub(super) fn sync_visualizer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fps = self.config.audio_visualizer_fps;
        if !self.config.audio_visualizer {
            self.visualizer_failed = false;
            if self.visualizer.take().is_some() {
                cx.notify();
            }
            return;
        }
        let color = self.visualizer_color();
        if let Some(v) = &self.visualizer
            && v.read(cx).fps() == fps
        {
            v.update(cx, |v, cx| v.set_color(color, cx));
            return;
        }
        // Drop the old recorder before starting the new one.
        self.visualizer = None;
        match Capture::start(BANDS, fps) {
            Ok((capture, frames)) => {
                self.visualizer_failed = false;
                self.visualizer =
                    Some(cx.new(|cx| Visualizer::new(capture, frames, fps, color, cx)));
            }
            Err(e) => {
                tracing::warn!("audio visualizer: cannot start pw-record: {e}");
                // Once, not at every reload.
                if !std::mem::replace(&mut self.visualizer_failed, true) {
                    window.push_notification(
                        Notification::warning(
                            "It records the sound with pw-record, which comes with PipeWire \
                             (package pipewire-bin).",
                        )
                        .title("The audio visualizer could not start"),
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_visualizer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        let value = if self.config.audio_visualizer {
            "no"
        } else {
            "yes"
        };
        match load::set_setting(&paths, "audio_visualizer", value) {
            // The watcher would also see it, but a new file isn't watched yet.
            Ok(()) => self.reload(window, cx),
            Err(e) => window.push_notification(
                Notification::error(e.to_string())
                    .title(format!("Could not write {}", paths.config_file.display())),
                cx,
            ),
        }
    }
}
