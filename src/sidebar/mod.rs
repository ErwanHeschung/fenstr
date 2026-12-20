//! Sidebar listing the terminals. Shown with ≥ 2 terminals. Live thumbnails replace the
//! plain entries in M7, status badges come in M6.

use gpui::prelude::*;
use gpui::{Context, Pixels, SharedString, div};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, IconName, Sizable};

use crate::app::FenstrApp;

pub struct SidebarEntry {
    pub title: SharedString,
    pub active: bool,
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
        div()
            .id(("terminal-entry", i))
            .flex()
            .items_center()
            .gap_2()
            .pl_2()
            .pr_1()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_color(fg)
            .when(entry.active, |d| d.bg(accent).text_color(accent_fg))
            .hover(|s| s.bg(accent))
            .on_click(cx.listener(move |this, _, window, cx| this.activate(i, window, cx)))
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
            )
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
