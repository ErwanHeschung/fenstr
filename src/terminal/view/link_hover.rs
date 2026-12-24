//! Links under the pointer (URL, existing file path, OSC 8 hyperlink; see
//! [`crate::terminal::links`]): hovering one underlines it softly with a "Ctrl+click
//! to open" hint, like VS Code; with ctrl held the underline takes the accent color and
//! the pointer becomes a hand; ctrl+click opens it.

use std::process::{Command, Stdio};

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, ModifiersChangedEvent, Pixels, Point, Window, anchored, div, point, px,
};
use gpui_component::ActiveTheme;

use super::TerminalView;
use crate::terminal::links::{self, Link};

impl TerminalView {
    /// The link under a window position, if any.
    fn link_under(&self, position: Point<Pixels>) -> Option<Link> {
        let at = self.viewport_point(position)?;
        self.session.link_at(at)
    }

    /// Follows the pointer: looks for a link when it enters another cell (or when
    /// `force`d: the text changed), and tracks ctrl.
    pub(super) fn hover_link(
        &mut self,
        position: Option<Point<Pixels>>,
        ctrl: bool,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let mut changed =
            std::mem::replace(&mut self.link_ctrl, ctrl) != ctrl && self.hovered_link.is_some();
        let busy = self.selecting || self.mouse_held.is_some();
        let cell = position
            .filter(|_| !busy)
            .and_then(|p| self.viewport_point(p))
            .map(|p| (p.row, p.col));
        if force || cell != self.hover_cell {
            self.hover_cell = cell;
            let link = position
                .filter(|_| cell.is_some())
                .and_then(|p| self.link_under(p));
            if link != self.hovered_link {
                self.hovered_link = link;
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub(super) fn on_link_modifiers(
        &mut self,
        event: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hover_link(self.last_mouse, event.modifiers.control, false, cx);
    }

    /// The pointer left the terminal.
    pub(super) fn end_link_hover(&mut self, cx: &mut Context<Self>) {
        self.last_mouse = None;
        self.hover_link(None, false, true, cx);
    }

    /// "Ctrl+click to open", under the hovered link (until ctrl is pressed).
    pub(super) fn link_hint(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.link_ctrl {
            return None;
        }
        let link = self.hovered_link.as_ref()?;
        let geometry = self.geometry.get()?;
        let offset = self.session.display_offset() as i32;
        let (line, cols) = link.cells.last()?;
        let row = line.0 + offset;
        let m = geometry.metrics;
        let at = point(
            geometry.origin.x + m.width * *cols.start() as f32,
            geometry.origin.y + m.height * (row + 1) as f32 + px(3.0),
        );
        let theme = cx.theme();
        Some(
            anchored()
                .position(at)
                .snap_to_window_with_margin(px(8.0))
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(theme.popover)
                        .border_1()
                        .border_color(theme.border)
                        .shadow_md()
                        .text_size(px(11.5))
                        .text_color(theme.muted_foreground)
                        .child("Ctrl+click to open"),
                )
                .into_any_element(),
        )
    }

    /// Ctrl+click: opens the link there. Returns whether there was one.
    pub(super) fn open_link_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(link) = self.link_under(position) else {
            return false;
        };
        let Some(args) = links::command(&link.target, &self.look.open_file_with, links::installed)
        else {
            return false;
        };
        tracing::debug!(?args, "open link");
        let spawned = Command::new(&args[0])
            .args(&args[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            // Reaped in the background, so it doesn't linger as a zombie.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => tracing::warn!("could not run {}: {e}", args[0]),
        }
        self.hovered_link = None;
        cx.notify();
        true
    }
}
