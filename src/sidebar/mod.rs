//! Sidebar listing the terminals, shown with ≥ 2 terminals. Each entry is a live
//! thumbnail, with the terminal's status as a badge in its corner, then the title and
//! a quieter second line (running command or directory). It sits on the window's
//! chrome: no background of its own.

pub mod thumbnail;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, FontWeight, Hsla, Pixels, SharedString, div, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Icon, Sizable};
use gpui_kit_assets::IconName;

use crate::app::FenstrApp;
use crate::chrome::Chrome;
use crate::status::Status;
use thumbnail::Thumbnail;

const THUMB_RADIUS: f32 = 7.0;

pub struct SidebarEntry {
    pub title: SharedString,
    pub subtitle: Option<SharedString>,
    pub thumbnail: Entity<Thumbnail>,
    pub active: bool,
    pub status: Status,
    /// Color of the status (badge, and ring when it needs attention).
    pub color: Option<Hsla>,
}

/// The status as a small pill: icon (or spinner) and a word.
pub fn badge(status: Status, color: Hsla, chrome: &Chrome) -> Option<AnyElement> {
    let (icon, label): (Option<IconName>, SharedString) = match status {
        Status::Idle => return None,
        // No spinner: an animation redraws the whole window every frame, for as long
        // as the command runs (a dev server: hours).
        Status::Processing => (None, "Running".into()),
        Status::Awaiting => (Some(IconName::Bell), "Waiting".into()),
        Status::Error(code) => (Some(IconName::TriangleAlert), format!("Exit {code}").into()),
        Status::Done => (Some(IconName::Check), "Done".into()),
    };
    let mark: AnyElement = match icon {
        Some(icon) => Icon::new(icon)
            .size(px(11.0))
            .text_color(color)
            .into_any_element(),
        None => div()
            .size(px(6.0))
            .rounded_full()
            .bg(color)
            .into_any_element(),
    };
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .h(px(18.0))
            .px(px(6.0))
            .rounded_full()
            .bg(chrome.raised.opacity(0.92))
            .border_1()
            .border_color(color.opacity(0.35))
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .child(mark)
            .child(label)
            .into_any_element(),
    )
}

pub fn render(
    entries: Vec<SidebarEntry>,
    chrome: &Chrome,
    width: Pixels,
    cx: &mut Context<FenstrApp>,
) -> impl IntoElement + use<> {
    let items = entries.into_iter().enumerate().map(|(i, entry)| {
        let group: SharedString = format!("terminal-entry-{i}").into();
        let attention = (entry.status.needs_attention() && !entry.active)
            .then_some(entry.color)
            .flatten();
        // Active: accent outline. Needs attention: its status color, thicker (it is
        // what the eye should land on). Otherwise a hairline that brightens on hover.
        let (edge, edge_width) = match (attention, entry.active) {
            (Some(color), _) => (color, px(1.5)),
            (None, true) => (chrome.accent.opacity(0.9), px(1.5)),
            (None, false) => (chrome.hairline, px(1.0)),
        };
        let badge = entry.color.and_then(|c| badge(entry.status, c, chrome));

        let preview = div()
            .relative()
            .rounded(px(THUMB_RADIUS))
            .overflow_hidden()
            .border(edge_width)
            .border_color(edge)
            .when(!entry.active && attention.is_none(), |d| {
                d.group_hover(group.clone(), |s| {
                    s.border_color(chrome.muted.opacity(0.45))
                })
            })
            // Cached: redrawn only when this terminal changes, not on every frame
            // another thumbnail asks for. Laid out from this style, not measured.
            .child({
                let aspect = entry.thumbnail.read(cx).aspect();
                entry.thumbnail.cached(
                    gpui::StyleRefinement::default()
                        .w_full()
                        .aspect_ratio(1.0 / aspect),
                )
            })
            .children(
                badge.map(|badge| div().absolute().bottom(px(5.0)).right(px(5.0)).child(badge)),
            );

        let text = div()
            .flex()
            .items_center()
            .gap_1()
            .pl(px(2.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(if entry.active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if entry.active {
                                chrome.text
                            } else {
                                chrome.text.opacity(0.85)
                            })
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(entry.title),
                    )
                    .children(entry.subtitle.map(|sub| {
                        div()
                            .text_size(px(11.5))
                            .text_color(chrome.muted)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(sub)
                    })),
            )
            .child(
                // Only on hover, so the list stays calm.
                div()
                    .flex_shrink_0()
                    .opacity(0.0)
                    .group_hover(group.clone(), |s| s.opacity(1.0))
                    .child(
                        Button::new(("close-terminal", i))
                            .icon(gpui_component::IconName::Close)
                            .ghost()
                            .xsmall()
                            .tooltip("Close terminal (Ctrl+Shift+W)")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_terminal(i, window, cx);
                            })),
                    ),
            );

        div()
            .id(("terminal-entry", i))
            .group(group)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(4.0))
            .rounded(px(THUMB_RADIUS + 4.0))
            .cursor_pointer()
            .when(entry.active, |d| d.bg(chrome.selected))
            .when(!entry.active, |d| d.hover(|s| s.bg(chrome.hover)))
            .on_click(cx.listener(move |this, _, window, cx| this.activate(i, window, cx)))
            .child(preview)
            .child(text)
    });

    div()
        .id("sidebar")
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w(width)
        .h_full()
        .gap(px(4.0))
        .overflow_y_scroll()
        .children(items)
}
