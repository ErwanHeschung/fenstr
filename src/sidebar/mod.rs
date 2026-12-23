//! Sidebar listing the terminals: a live thumbnail each, with its status badge. Shown
//! with ≥ 2 terminals.

pub mod thumbnail;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, Hsla, Pixels, SharedString, div};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::spinner::Spinner;
use gpui_component::{ActiveTheme, IconName, Sizable};

use crate::app::FenstrApp;
use crate::config::model::BUNDLED_FONT_FAMILY;
use crate::status::Status;
use thumbnail::Thumbnail;

pub struct SidebarEntry {
    pub title: SharedString,
    pub thumbnail: Entity<Thumbnail>,
    pub active: bool,
    pub status: Status,
    /// Color of the status (badge, and border when it needs attention).
    pub color: Option<Hsla>,
}

fn badge(status: Status, color: Hsla) -> Option<AnyElement> {
    let glyph = |text: String| {
        div()
            .font_family(BUNDLED_FONT_FAMILY)
            .text_xs()
            .text_color(color)
            .whitespace_nowrap()
            .child(text)
            .into_any_element()
    };
    Some(match status {
        Status::Idle => return None,
        Status::Processing => Spinner::new().color(color).xsmall().into_any_element(),
        Status::Awaiting => glyph("\u{f0f3}".into()), // bell
        Status::Error(code) => glyph(format!("\u{2718} {code}")),
        Status::Done => glyph("\u{2714}".into()),
    })
}

pub fn render(
    entries: Vec<SidebarEntry>,
    width: Pixels,
    cx: &mut Context<FenstrApp>,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (bg, border, accent, accent_fg, fg, muted) = (
        theme.sidebar,
        theme.sidebar_border,
        theme.sidebar_accent,
        theme.sidebar_accent_foreground,
        theme.sidebar_foreground,
        theme.muted_foreground,
    );

    let items = entries.into_iter().enumerate().map(|(i, entry)| {
        let attention = (!entry.active && entry.status.needs_attention())
            .then_some(entry.color)
            .flatten();
        let badge = entry.color.and_then(|c| badge(entry.status, c));
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .pl_1()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from((i + 1).to_string())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(entry.title),
            )
            .child(
                Button::new(("close-terminal", i))
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .tooltip("Close terminal (Ctrl+Shift+W)")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_terminal(i, window, cx);
                    })),
            );
        let preview = div()
            .relative()
            .rounded_sm()
            .overflow_hidden()
            .child(entry.thumbnail)
            .children(badge.map(|badge| {
                div()
                    .absolute()
                    .top_1()
                    .right_1()
                    .flex()
                    .items_center()
                    .px_1()
                    .rounded_sm()
                    .bg(bg.opacity(0.85))
                    .child(badge)
            }));
        div()
            .id(("terminal-entry", i))
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(attention.unwrap_or(gpui::transparent_black()))
            .cursor_pointer()
            .text_color(fg)
            .when(entry.active, |d| d.bg(accent).text_color(accent_fg))
            .hover(|s| s.bg(accent))
            .on_click(cx.listener(move |this, _, window, cx| this.activate(i, window, cx)))
            .child(header)
            .child(preview)
    });

    div()
        .id("sidebar")
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w(width)
        .h_full()
        .p_1()
        .gap_1()
        .bg(bg)
        .border_r_1()
        .border_color(border)
        .overflow_y_scroll()
        .children(items)
}
