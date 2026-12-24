//! Overview: every terminal as a large live thumbnail in a grid over the window, to
//! pick one at a glance (`ctrl+tab`, or the title bar button). Keyboard: arrows or
//! tab move, enter opens, 1–9 open directly, escape closes.
//!
//! The terminal stays laid out (transparent) underneath, so opening the overview
//! never resizes the shells. The sidebar is not drawn meanwhile: its thumbnails are the ones
//! shown here, and a view is drawn once per frame.

use gpui::prelude::*;
use gpui::{
    AnyElement, BoxShadow, Context, FontWeight, KeyDownEvent, SharedString, Window, div, point, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Icon, Selectable, Sizable};
use gpui_kit_assets::IconName;

use super::{FenstrApp, entry_title, subtitle};
use crate::chrome::{self, Chrome};
use crate::sidebar;

const GAP: f32 = 20.0;
/// Title and second line under each preview, and the padding around a card.
const LABEL_HEIGHT: f32 = 44.0;
const CARD_PADDING: f32 = 6.0;
const RADIUS: f32 = 10.0;
/// The key hints at the bottom.
const FOOTER_HEIGHT: f32 = 36.0;
/// Two terminals shouldn't fill a large screen edge to edge.
const MAX_CARD_WIDTH: f32 = 620.0;

/// Columns and card width that make the previews as large as possible in `width` ×
/// `height`. `aspect`: preview height / width.
fn layout(count: usize, width: f32, height: f32, aspect: f32) -> (usize, f32) {
    let count = count.max(1);
    let options: Vec<(usize, f32)> = (1..=count)
        .map(|cols| {
            let rows = count.div_ceil(cols);
            let by_width = (width - GAP * (cols - 1) as f32) / cols as f32 - 2.0 * CARD_PADDING;
            let by_height = ((height - GAP * (rows - 1) as f32) / rows as f32
                - LABEL_HEIGHT
                - 2.0 * CARD_PADDING)
                / aspect;
            (cols, by_width.min(by_height).min(MAX_CARD_WIDTH))
        })
        .collect();
    let largest = options.iter().map(|o| o.1).fold(f32::MIN, f32::max);
    // Nearly as large is good enough if the grid is fuller (4 as 2×2, not 3 + 1);
    // then fewer columns.
    let empty = |cols: usize| count.div_ceil(cols) * cols - count;
    options
        .into_iter()
        .filter(|o| o.1 >= largest * 0.85)
        .min_by_key(|o| (empty(o.0), o.0))
        .unwrap_or((1, largest))
}

/// Where the arrow keys lead from `from` in a grid of `cols` columns (no wrapping
/// up/down; left/right go on to the previous/next row).
fn step(from: usize, count: usize, cols: usize, key: &str) -> Option<usize> {
    let cols = cols.max(1);
    match key {
        "left" => from.checked_sub(1),
        "right" => Some(from + 1).filter(|&i| i < count),
        "up" => from.checked_sub(cols),
        "down" => Some(from + cols).filter(|&i| i < count),
        _ => None,
    }
}

/// 1–9 from what a key typed.
fn digit(typed: &str) -> Option<usize> {
    match typed.as_bytes() {
        [d @ b'1'..=b'9'] => Some(usize::from(d - b'0')),
        _ => None,
    }
}

fn keycap(label: &'static str, chrome: &Chrome) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .h(px(18.0))
        .px(px(5.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(chrome.hairline)
        .bg(chrome.raised.opacity(0.7))
        .text_size(px(11.0))
        .text_color(chrome.text.opacity(0.85))
        .child(label)
}

fn hint(keys: &[&'static str], what: &'static str, chrome: &Chrome) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .children(keys.iter().map(|k| keycap(k, chrome)))
        .child(div().ml(px(2.0)).child(what))
}

impl FenstrApp {
    pub(super) fn overview_open(&self) -> bool {
        self.overview.is_some()
    }

    /// Opens the overview on the terminal shown; when open, selects the next one (so
    /// `ctrl+tab` keeps cycling, like a window switcher).
    pub(super) fn overview_shortcut(&mut self, cx: &mut Context<Self>) {
        match self.overview {
            Some(selected) => {
                self.overview = Some((selected + 1) % self.terminals.len().max(1));
                cx.notify();
            }
            None => self.set_overview(true, cx),
        }
    }

    pub(super) fn set_overview(&mut self, open: bool, cx: &mut Context<Self>) {
        let open = open && self.terminals.len() >= 2;
        if open == self.overview.is_some() {
            return;
        }
        self.overview = open.then(|| self.terminals.active_index());
        self.sync_thumbnails(cx);
        cx.notify();
    }

    /// After terminals come and go: keep the selection valid, close under two.
    pub(super) fn fix_overview(&mut self, cx: &mut Context<Self>) {
        let count = self.terminals.len();
        match self.overview {
            Some(_) if count < 2 => self.set_overview(false, cx),
            Some(selected) if selected >= count => self.overview = Some(count - 1),
            _ => {}
        }
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.set_overview(false, cx);
        self.activate(index, window, cx);
    }

    /// Keys while the overview is open. Returns false for keys it doesn't use (those
    /// may still be shortcuts; nothing reaches the hidden terminal).
    pub(super) fn overview_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(selected) = self.overview else {
            return false;
        };
        let ks = &event.keystroke;
        let count = self.terminals.len();
        let key = ks.key.as_str();
        match key {
            "escape" => self.set_overview(false, cx),
            "enter" | "space" => self.pick(selected, window, cx),
            "tab" if !ks.modifiers.control => {
                let next = if ks.modifiers.shift {
                    (selected + count - 1) % count
                } else {
                    (selected + 1) % count
                };
                self.overview = Some(next);
                cx.notify();
            }
            // The digit typed, not the key: on AZERTY, 4 is shift + the `'` key.
            _ if digit(ks.key_char.as_deref().unwrap_or(key)).is_some() => {
                if let Some(index) = digit(ks.key_char.as_deref().unwrap_or(key))
                    .and_then(|d| d.checked_sub(1))
                    .filter(|&i| i < count)
                {
                    self.pick(index, window, cx);
                }
            }
            _ => match step(selected, count, self.overview_cols, key) {
                Some(next) => {
                    self.overview = Some(next);
                    cx.notify();
                }
                None => return matches!(key, "left" | "right" | "up" | "down"),
            },
        }
        true
    }

    /// The grid, laid over the window below the title bar.
    pub(super) fn render_overview(
        &mut self,
        chrome: &Chrome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let selected = self.overview?;
        let count = self.terminals.len();
        let viewport = window.viewport_size();
        // The window's shadow is inside its size (client-side decorations); 2 px more
        // so rounding never wraps a card onto another row.
        let inset = window.client_inset().map_or(0.0, f32::from);
        let outer = chrome::GUTTER * 2.0 + GAP * 2.0 + inset * 2.0 + 2.0;
        let width = f32::from(viewport.width) - outer;
        let height = f32::from(viewport.height)
            - f32::from(gpui_component::TITLE_BAR_HEIGHT)
            - outer
            - FOOTER_HEIGHT;
        let aspect = self
            .terminals
            .iter()
            .map(|e| e.thumbnail.read(cx).aspect())
            .fold(0.0_f32, f32::max);
        let (cols, card_width) = layout(count, width, height, aspect.max(0.1));
        self.overview_cols = cols;
        let card_width = card_width.max(80.0);
        let grid_width = cols as f32 * (card_width + 2.0 * CARD_PADDING) + (cols - 1) as f32 * GAP;

        let active = self.terminals.active_index();
        let cards: Vec<AnyElement> =
            self.terminals
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let is_selected = i == selected;
                    let color = self.status_color(e.status).map(|c| chrome::hsla(c, 1.0));
                    let attention = e.status.needs_attention().then_some(color).flatten();
                    let edge = match (is_selected, attention) {
                        (true, _) => chrome.accent,
                        (false, Some(c)) => c,
                        (false, None) => chrome.hairline,
                    };
                    let group: SharedString = format!("overview-card-{i}").into();
                    let aspect = e.thumbnail.read(cx).aspect();
                    let preview = div()
                        .relative()
                        .rounded(px(RADIUS))
                        .overflow_hidden()
                        .border(px(if is_selected || attention.is_some() {
                            2.0
                        } else {
                            1.0
                        }))
                        .border_color(edge)
                        .when(is_selected, |d| {
                            d.shadow(vec![BoxShadow {
                                color: chrome.accent.opacity(0.35),
                                offset: point(px(0.0), px(0.0)),
                                blur_radius: px(18.0),
                                spread_radius: px(0.0),
                                inset: false,
                            }])
                        })
                        .when(!is_selected && attention.is_none(), |d| {
                            d.group_hover(group.clone(), |s| {
                                s.border_color(chrome.muted.opacity(0.5))
                            })
                        })
                        .child(
                            e.thumbnail.clone().cached(
                                gpui::StyleRefinement::default()
                                    .w_full()
                                    .aspect_ratio(1.0 / aspect),
                            ),
                        )
                        .children(color.and_then(|c| sidebar::badge(e.status, c, chrome)).map(
                            |badge| div().absolute().bottom(px(8.0)).right(px(8.0)).child(badge),
                        ));

                    let label = div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(LABEL_HEIGHT - 8.0))
                        .px(px(2.0))
                        // Its number key (1–9 open it).
                        .children((i < 9).then(|| {
                            div()
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .size(px(20.0))
                                .rounded(px(5.0))
                                .border_1()
                                .border_color(if is_selected {
                                    chrome.accent.opacity(0.6)
                                } else {
                                    chrome.hairline
                                })
                                .bg(chrome.raised.opacity(0.7))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if is_selected {
                                    chrome.text
                                } else {
                                    chrome.muted
                                })
                                .child(format!("{}", i + 1))
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(if i == active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(chrome.text)
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(entry_title(e)),
                                )
                                .children(subtitle(e).map(|sub| {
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
                            div()
                                .flex_shrink_0()
                                .opacity(0.0)
                                .group_hover(group.clone(), |s| s.opacity(1.0))
                                .child(
                                    Button::new(("overview-close", i))
                                        .icon(gpui_component::IconName::Close)
                                        .ghost()
                                        .xsmall()
                                        .tooltip("Close terminal")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.close_terminal(i, window, cx);
                                        })),
                                ),
                        );

                    div()
                        .id(("overview-card", i))
                        .group(group)
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .w(px(card_width + 2.0 * CARD_PADDING))
                        .p(px(CARD_PADDING))
                        .rounded(px(RADIUS + CARD_PADDING))
                        .cursor_pointer()
                        .when(is_selected, |d| d.bg(chrome.selected))
                        .when(!is_selected, |d| d.hover(|s| s.bg(chrome.hover)))
                        .on_click(cx.listener(move |this, _, window, cx| this.pick(i, window, cx)))
                        .child(preview)
                        .child(label)
                        .into_any_element()
                })
                .collect();

        let footer = div()
            .flex()
            .flex_shrink_0()
            .justify_center()
            .items_center()
            .gap(px(18.0))
            .h(px(FOOTER_HEIGHT))
            .text_size(px(12.0))
            .text_color(chrome.muted)
            .child(hint(&["←", "→", "↑", "↓"], "choose", chrome))
            .child(hint(&["↵"], "open", chrome))
            .child(hint(&["1–9"], "open directly", chrome))
            .child(hint(&["Esc"], "close", chrome));

        Some(
            div()
                .id("overview")
                .absolute()
                .top(gpui_component::TITLE_BAR_HEIGHT)
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .flex_col()
                .px(px(chrome::GUTTER + GAP))
                .pt(px(GAP))
                .pb(px(chrome::GUTTER))
                // The mouse doesn't reach the (transparent) terminal underneath.
                .occlude()
                .child(
                    div()
                        .id("overview-grid")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .child(
                            // As wide as the chosen columns, so wrapping makes that grid.
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_center()
                                .gap(px(GAP))
                                .w(px(grid_width))
                                .children(cards),
                        ),
                )
                .child(footer)
                .into_any_element(),
        )
    }

    /// Title bar button.
    pub(super) fn overview_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.terminals.len() >= 2).then(|| {
            let open = self.overview_open();
            Button::new("overview")
                .icon(Icon::new(IconName::LayoutDashboard))
                .ghost()
                .small()
                .selected(open)
                .tooltip("Overview (Ctrl+Tab)")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_overview(!open, cx);
                    if open {
                        this.focus_active(window, cx);
                    }
                }))
                .into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_makes_previews_as_large_as_it_can() {
        // Two terminals on a wide window: side by side.
        assert_eq!(layout(2, 1600.0, 700.0, 0.6).0, 2);
        // On a tall window: one above the other.
        assert_eq!(layout(2, 700.0, 1600.0, 0.6).0, 1);
        // Four: 2×2, not 3 + 1 nor 4 in a row.
        assert_eq!(layout(4, 1400.0, 800.0, 0.6).0, 2);
        assert_eq!(layout(4, 900.0, 480.0, 0.67).0, 2);
        // Never larger than the cap, even with room to spare.
        assert!(layout(2, 4000.0, 3000.0, 0.6).1 <= MAX_CARD_WIDTH);
        // Everything fits: rows × card height within the height.
        for n in 1..=12 {
            let (cols, w) = layout(n, 1200.0, 700.0, 0.6);
            let rows = n.div_ceil(cols) as f32;
            let used = rows * (w * 0.6 + LABEL_HEIGHT + 2.0 * CARD_PADDING) + (rows - 1.0) * GAP;
            assert!(used <= 700.0 + 0.01, "{n}: {used}");
        }
    }

    #[test]
    fn arrows_move_in_the_grid() {
        // 5 terminals, 3 columns: 0 1 2 / 3 4
        assert_eq!(step(1, 5, 3, "down"), Some(4));
        assert_eq!(step(2, 5, 3, "down"), None, "nothing below");
        assert_eq!(step(4, 5, 3, "up"), Some(1));
        assert_eq!(step(2, 5, 3, "right"), Some(3), "on to the next row");
        assert_eq!(step(0, 5, 3, "left"), None);
        assert_eq!(step(0, 5, 3, "x"), None);
    }
}
