//! The search bar (`ctrl+shift+f`): a field at the top right of the terminal. Matches
//! are highlighted as you type, the newest one is shown first; enter / shift+enter (or
//! up / down) go to the older / newer one, escape closes.

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, KeyDownEvent, SharedString, Subscription,
};
use gpui::{Window, div, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme, IconName, Sizable};

use super::TerminalView;
use crate::terminal::search::{MAX_COUNTED, Status};

pub(super) struct SearchBar {
    input: Entity<InputState>,
    /// `None` while the query is empty.
    status: Option<Status>,
    _events: Subscription,
}

/// `3/17`, `No results`, `1000+`.
fn status_text(status: Option<Status>) -> SharedString {
    let Some(status) = status else {
        return SharedString::default();
    };
    let total = if status.total >= MAX_COUNTED {
        format!("{MAX_COUNTED}+")
    } else {
        status.total.to_string()
    };
    match (status.total, status.index) {
        (0, _) => "No results".into(),
        (_, Some(i)) => format!("{i}/{total}").into(),
        (_, None) => total.into(),
    }
}

impl TerminalView {
    /// Opens the search bar, or selects its text if it is open already.
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = &self.search {
            bar.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let events = cx.subscribe_in(&input, window, |this, input, event, _, cx| match event {
            InputEvent::Change => {
                let query = input.read(cx).value();
                let status = this.session.set_search(&query);
                this.after_search(status, cx);
            }
            // Enter goes on up the history (the search starts at the newest).
            InputEvent::PressEnter { shift, .. } => this.search_step(!*shift, cx),
            _ => {}
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.search = Some(SearchBar {
            input,
            status: None,
            _events: events,
        });
        cx.notify();
    }

    /// The search field has the keyboard (copy and paste go to it, not the terminal).
    pub fn search_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.search
            .as_ref()
            .is_some_and(|bar| bar.input.read(cx).focus_handle(cx).is_focused(window))
    }

    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self.session.clear_search();
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    /// Older (`back`) or newer match.
    fn search_step(&mut self, back: bool, cx: &mut Context<Self>) {
        let status = self.session.search_step(back);
        self.after_search(status, cx);
    }

    fn after_search(&mut self, status: Option<Status>, cx: &mut Context<Self>) {
        // Jumping to a match is a scroll, not an animation.
        self.stop_scroll_animation();
        self.shown_prompt = None;
        if let Some(bar) = &mut self.search {
            bar.status = status;
        }
        cx.notify();
    }

    /// Keys the field doesn't handle itself.
    fn on_search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_search(window, cx),
            "up" => self.search_step(true, cx),
            "down" => self.search_step(false, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn search_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = self.search.as_ref()?;
        let theme = cx.theme();
        let (popover, border, muted) = (theme.popover, theme.border, theme.muted_foreground);
        let no_results = bar.status.is_some_and(|s| s.total == 0);
        let status = status_text(bar.status);
        Some(
            div()
                .absolute()
                .top(px(10.0))
                .right(px(14.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .pl(px(4.0))
                .pr(px(2.0))
                .py(px(3.0))
                .rounded(px(8.0))
                .bg(popover)
                .border_1()
                .border_color(border)
                .shadow_lg()
                .capture_key_down(cx.listener(Self::on_search_key))
                // Clicks on the bar stay on it.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div().w(px(210.0)).child(
                        Input::new(&bar.input).small().appearance(false).prefix(
                            gpui_component::Icon::new(IconName::Search)
                                .small()
                                .text_color(muted),
                        ),
                    ),
                )
                .child(
                    div()
                        .min_w(px(64.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if no_results { theme.danger } else { muted })
                        .child(status),
                )
                .child(
                    Button::new("search-older")
                        .icon(IconName::ChevronUp)
                        .ghost()
                        .xsmall()
                        .tooltip("Older (Enter)")
                        .on_click(cx.listener(|this, _, _, cx| this.search_step(true, cx))),
                )
                .child(
                    Button::new("search-newer")
                        .icon(IconName::ChevronDown)
                        .ghost()
                        .xsmall()
                        .tooltip("Newer (Shift+Enter)")
                        .on_click(cx.listener(|this, _, _, cx| this.search_step(false, cx))),
                )
                .child(
                    Button::new("search-close")
                        .icon(IconName::Close)
                        .ghost()
                        .xsmall()
                        .tooltip("Close (Esc)")
                        .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_reads_naturally() {
        let s = |index, total| Some(Status { index, total });
        assert_eq!(status_text(None), "");
        assert_eq!(status_text(s(None, 0)), "No results");
        assert_eq!(status_text(s(Some(3), 17)), "3/17");
        assert_eq!(status_text(s(None, MAX_COUNTED)), "1000+");
    }
}
