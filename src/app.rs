//! Root view: client-side title bar + the terminal. M2 adds the session list and sidebar.

use gpui::prelude::*;
use gpui::{Context, Entity, Focusable, SharedString, Subscription, Window, div};
use gpui_component::TitleBar;

use crate::terminal::view::{TerminalView, TerminalViewEvent};

const APP_NAME: &str = "Fenstr";

pub struct FenstrApp {
    terminal: Entity<TerminalView>,
    title: SharedString,
    _subscription: Subscription,
}

impl FenstrApp {
    pub fn new(
        terminal: Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe_in(
            &terminal,
            window,
            |this, _, event: &TerminalViewEvent, window, cx| match event {
                TerminalViewEvent::TitleChanged(title) => {
                    this.title = if title.is_empty() {
                        APP_NAME.into()
                    } else {
                        title.clone().into()
                    };
                    window.set_window_title(&this.title);
                    cx.notify();
                }
                TerminalViewEvent::Exited => window.remove_window(),
            },
        );
        terminal.read(cx).focus_handle(cx).focus(window, cx);
        window.set_window_title(APP_NAME);

        Self {
            terminal,
            title: APP_NAME.into(),
            _subscription: subscription,
        }
    }
}

impl Render for FenstrApp {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                TitleBar::new().child(
                    div()
                        .flex_1()
                        .text_sm()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(self.title.clone()),
                ),
            )
            .child(div().flex_1().min_h_0().child(self.terminal.clone()))
    }
}
