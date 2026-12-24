//! Terminals that need you: the title bar pill counting them, and the shortcut that
//! shows the next one.

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, px};
use gpui_component::Icon;
use gpui_component::tooltip::Tooltip;
use gpui_kit_assets::IconName;

use super::FenstrApp;
use crate::chrome;
use crate::status::{self, Status};

/// What the pill says: `1 waiting`, `2 failed`, `3 need you` (mixed).
fn pill_label(waiting: &[Status]) -> SharedString {
    let n = waiting.len();
    let all = |pred: fn(&Status) -> bool| waiting.iter().all(pred);
    if all(|s| *s == Status::Awaiting) {
        format!("{n} waiting")
    } else if all(|s| matches!(s, Status::Error(_))) {
        format!("{n} failed")
    } else {
        format!("{n} need you")
    }
    .into()
}

impl FenstrApp {
    pub(super) fn show_next_needing_you(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let statuses: Vec<Status> = self.terminals.iter().map(|e| e.status).collect();
        if let Some(index) = status::next_needing_you(&statuses, self.terminals.active_index()) {
            self.activate(index, window, cx);
        }
    }

    /// Statuses of the terminals off screen that wait for an answer or failed.
    fn needing_you(&self) -> Vec<Status> {
        let active = self.terminals.active_index();
        self.terminals
            .iter()
            .enumerate()
            .filter(|&(i, e)| i != active && e.status.needs_attention())
            .map(|(_, e)| e.status)
            .collect()
    }

    /// A pill in the title bar while another terminal needs you; clicking it (or the
    /// shortcut) shows that terminal. Colored like the most urgent one.
    pub(super) fn attention_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let waiting = self.needing_you();
        let urgent = waiting
            .iter()
            .copied()
            .find(|s| *s == Status::Awaiting)
            .or_else(|| waiting.first().copied())?;
        let color = chrome::hsla(self.status_color(urgent)?, 1.0);
        let icon = if urgent == Status::Awaiting {
            IconName::Bell
        } else {
            IconName::TriangleAlert
        };
        let label = pill_label(&waiting);
        Some(
            div()
                .id("needing-you")
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(5.0))
                .h(px(22.0))
                .px(px(8.0))
                .rounded_full()
                .cursor_pointer()
                .bg(color.opacity(0.14))
                .border_1()
                .border_color(color.opacity(0.4))
                .hover(|s| s.bg(color.opacity(0.24)))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .child(Icon::new(icon).size(px(12.0)).text_color(color))
                .child(label)
                .tooltip(|window, cx| Tooltip::new("Show it (Ctrl+Shift+A)").build(window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_next_needing_you(window, cx);
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_says_what_is_going_on() {
        assert_eq!(pill_label(&[Status::Awaiting]), "1 waiting");
        assert_eq!(
            pill_label(&[Status::Error(1), Status::Error(2)]),
            "2 failed"
        );
        assert_eq!(
            pill_label(&[Status::Error(1), Status::Awaiting, Status::Awaiting]),
            "3 need you"
        );
    }
}
