//! Root view: client-side title bar, sidebar (≥ 2 terminals) and the active terminal.

mod state;

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, Focusable, KeyBinding, SharedString, Subscription, Window, actions, div,
    px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::notification::Notification;
use gpui_component::{IconName, Sizable, TitleBar, WindowExt};

use crate::config::Config;
use crate::sidebar::{self, SidebarEntry};
use crate::terminal::pty::ShellCommand;
use crate::terminal::session::{GridSize, SessionError, SessionOptions, TerminalSession};
use crate::terminal::view::{TerminalView, TerminalViewEvent};
use state::TerminalList;

const APP_NAME: &str = "Fenstr";
const CONTEXT: &str = "Workspace";

actions!(
    fenstr,
    [NewTerminal, CloseTerminal, NextTerminal, PrevTerminal]
);

/// Default shortcuts (configurable with `map` in M3).
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-t", NewTerminal, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-w", CloseTerminal, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-right", NextTerminal, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-left", PrevTerminal, Some(CONTEXT)),
    ]);
}

/// Starts a shell with the configured options. Its real size is set on first paint.
pub fn spawn_session(config: &Config) -> Result<TerminalSession, SessionError> {
    TerminalSession::spawn(SessionOptions {
        command: ShellCommand::user_shell(config.shell.as_deref()),
        cwd: None,
        env: Vec::new(),
        size: GridSize {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        },
        scrollback_lines: config.scrollback_lines,
        palette: config.palette.clone(),
    })
}

struct Entry {
    view: Entity<TerminalView>,
    title: SharedString,
    _subscription: Subscription,
}

pub struct FenstrApp {
    config: Rc<Config>,
    terminals: TerminalList<Entry>,
    /// Name shown for a terminal until its shell sets a title.
    default_title: SharedString,
}

impl FenstrApp {
    pub fn new(
        config: Config,
        first: TerminalSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = Rc::new(config);
        let shell = ShellCommand::user_shell(config.shell.as_deref()).program;
        let default_title: SharedString = shell
            .rsplit('/')
            .next()
            .unwrap_or(APP_NAME)
            .to_owned()
            .into();
        let first = Self::make_entry(&config, first, default_title.clone(), window, cx);
        let this = Self {
            config,
            terminals: TerminalList::new(first),
            default_title,
        };
        this.focus_active(window, cx);
        this.sync_window_title(window);
        this
    }

    fn make_entry(
        config: &Config,
        session: TerminalSession,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entry {
        let view = cx.new(|cx| TerminalView::new(session, config, cx));
        let subscription = cx.subscribe_in(&view, window, Self::on_terminal_event);
        Entry {
            view,
            title,
            _subscription: subscription,
        }
    }

    fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match spawn_session(&self.config) {
            Ok(session) => {
                let entry = Self::make_entry(
                    &self.config,
                    session,
                    self.default_title.clone(),
                    window,
                    cx,
                );
                self.terminals.push(entry);
                self.after_switch(window, cx);
            }
            Err(e) => {
                tracing::error!("could not open a new terminal: {e}");
                window.push_notification(
                    Notification::error(e.to_string()).title("Could not open a new terminal"),
                    cx,
                );
            }
        }
    }

    pub fn close_terminal(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // Dropping the entry drops the view and its session, which hangs up the shell.
        if self.terminals.remove(index).is_none() {
            return;
        }
        if self.terminals.is_empty() {
            window.remove_window();
            return;
        }
        self.after_switch(window, cx);
    }

    pub fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminals.activate(index) {
            self.after_switch(window, cx);
        }
    }

    fn after_switch(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_active(window, cx);
        self.sync_window_title(window);
        cx.notify();
    }

    fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if let Some(entry) = self.terminals.active() {
            entry.view.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    fn sync_window_title(&self, window: &mut Window) {
        let title = self
            .terminals
            .active()
            .map_or_else(|| APP_NAME.into(), |e| e.title.clone());
        window.set_window_title(&title);
    }

    fn on_terminal_event(
        &mut self,
        view: &Entity<TerminalView>,
        event: &TerminalViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.terminals.position(|e| &e.view == view) else {
            return;
        };
        match event {
            TerminalViewEvent::TitleChanged(title) => {
                let title = if title.is_empty() {
                    self.default_title.clone()
                } else {
                    title.clone().into()
                };
                if let Some(entry) = self.terminals.get_mut(index) {
                    entry.title = title;
                }
                if index == self.terminals.active_index() {
                    self.sync_window_title(window);
                }
                cx.notify();
            }
            TerminalViewEvent::Exited => self.close_terminal(index, window, cx),
        }
    }
}

impl Render for FenstrApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .terminals
            .active()
            .map_or_else(|| APP_NAME.into(), |e| e.title.clone());
        let active_view = self.terminals.active().map(|e| e.view.clone());
        let sidebar = self.terminals.sidebar_visible().then(|| {
            let active = self.terminals.active_index();
            let entries = self
                .terminals
                .iter()
                .enumerate()
                .map(|(i, e)| SidebarEntry {
                    title: e.title.clone(),
                    active: i == active,
                })
                .collect();
            sidebar::render(entries, px(self.config.sidebar_width), cx)
        });

        div()
            .key_context(CONTEXT)
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &NewTerminal, window, cx| {
                this.new_terminal(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTerminal, window, cx| {
                let index = this.terminals.active_index();
                this.close_terminal(index, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTerminal, window, cx| {
                this.terminals.activate_next();
                this.after_switch(window, cx);
            }))
            .on_action(cx.listener(|this, _: &PrevTerminal, window, cx| {
                this.terminals.activate_prev();
                this.after_switch(window, cx);
            }))
            .child(
                TitleBar::new().child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap_2()
                        .pr_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(title),
                        )
                        .child(
                            Button::new("new-terminal")
                                .icon(IconName::Plus)
                                .ghost()
                                .small()
                                .tooltip("New terminal (Ctrl+Shift+T)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.new_terminal(window, cx);
                                })),
                        ),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(sidebar)
                    .child(div().flex_1().min_w_0().h_full().children(active_view)),
            )
    }
}
