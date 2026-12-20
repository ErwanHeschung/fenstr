//! Root view: client-side title bar, sidebar (≥ 2 terminals) and the active terminal.

mod background;
mod state;

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, Focusable, KeyDownEvent, RenderImage, SharedString, Subscription, Task,
    Window, WindowBackgroundAppearance, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::notification::Notification;
use gpui_component::{IconName, Sizable, TitleBar, WindowExt};

use crate::config::Config;
use crate::config::keymap::{Action, Mods};
use crate::config::kitty_conf::Warning;
use crate::config::load::{self, ConfigPaths, Loaded};
use crate::config::model::{BUNDLED_FONT_FAMILY, MAX_FONT_SIZE, MIN_FONT_SIZE};
use crate::config::watch::ConfigWatcher;
use crate::shell::integration::{self, Integration};
use crate::sidebar::{self, SidebarEntry};
use crate::status::osc::ShellEvent;
use crate::terminal::pty::ShellCommand;
use crate::terminal::session::{GridSize, SessionError, SessionOptions, TerminalSession};
use crate::terminal::view::{TerminalView, TerminalViewEvent};
use state::TerminalList;

const APP_NAME: &str = "Fenstr";
const CONTEXT: &str = "Workspace";
/// Editors often write a file in several steps; wait for them to finish.
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(200);
/// Problems listed in the notification (all of them go to the log).
const MAX_WARNINGS_SHOWN: usize = 3;

/// Starts a shell with the configured options. Its real size is set on first paint.
pub fn spawn_session(
    config: &Config,
    integration: Option<&Integration>,
) -> Result<TerminalSession, SessionError> {
    let shell = ShellCommand::user_shell(config.shell.as_deref());
    let (command, env) = integration::prepare(integration, shell, &config.prompt, |k| {
        std::env::var(k).ok()
    });
    tracing::debug!(program = %command.program, args = ?command.args, "starting shell");
    TerminalSession::spawn(SessionOptions {
        command,
        cwd: None,
        env,
        size: GridSize {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        },
        scrollback_lines: config.scrollback_lines,
        cursor_shape: config.cursor_shape,
        palette: config.palette.clone(),
    })
}

/// Falls back to the bundled font if the configured one isn't installed.
pub fn check_font(config: &mut Config, cx: &App) -> Option<Warning> {
    if config.font_family == BUNDLED_FONT_FAMILY
        || cx
            .text_system()
            .all_font_names()
            .iter()
            .any(|f| f == &config.font_family)
    {
        return None;
    }
    let message = format!(
        "font `{}` is not installed, using {BUNDLED_FONT_FAMILY}",
        config.font_family
    );
    config.font_family = BUNDLED_FONT_FAMILY.to_owned();
    Some(Warning {
        location: None,
        message,
    })
}

fn log_shell_event(terminal: usize, event: &ShellEvent) {
    match event {
        ShellEvent::PromptStart => tracing::debug!(terminal, "prompt"),
        ShellEvent::CommandStart => tracing::debug!(terminal, "command started"),
        ShellEvent::CommandEnd { exit_code } => {
            tracing::debug!(terminal, ?exit_code, "command finished");
        }
        ShellEvent::Cwd { host, path } => {
            tracing::debug!(terminal, host, path = %path.display(), "cwd");
        }
        ShellEvent::CommandLine(line) => tracing::debug!(terminal, ?line, "command line"),
        ShellEvent::Notification { title, body } => {
            tracing::debug!(terminal, ?title, body, "notification");
        }
    }
}

struct Entry {
    view: Entity<TerminalView>,
    title: SharedString,
    _subscription: Subscription,
}

pub struct FenstrApp {
    /// Effective configuration: the loaded file plus runtime font size changes.
    config: Rc<Config>,
    /// `font_size` from the config files, to keep runtime +/- across reloads.
    file_font_size: f32,
    paths: Option<ConfigPaths>,
    /// Shell rc files, when they could be written.
    integration: Option<Integration>,
    watcher: Option<ConfigWatcher>,
    reload_tx: async_channel::Sender<()>,
    terminals: TerminalList<Entry>,
    /// Name shown for a terminal until its shell sets a title.
    default_title: SharedString,
    /// Decoded `background_image`, shared by all terminals.
    image: Option<Arc<RenderImage>>,
    /// Which file (and version of it) `image` is, or is being loaded from.
    image_stamp: Option<background::ImageStamp>,
    _image_task: Option<Task<()>>,
    _reload_task: Task<()>,
}

impl FenstrApp {
    /// `loaded` must already have gone through [`check_font`].
    pub fn new(
        loaded: Loaded,
        paths: Option<ConfigPaths>,
        integration: Option<Integration>,
        first: TerminalSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Loaded {
            config,
            warnings,
            files,
        } = loaded;
        let config = Rc::new(config);
        let shell = ShellCommand::user_shell(config.shell.as_deref()).program;
        let default_title: SharedString = shell
            .rsplit('/')
            .next()
            .unwrap_or(APP_NAME)
            .to_owned()
            .into();
        let first = Self::make_entry(&config, first, default_title.clone(), window, cx);

        // Capacity 1: further changes while a reload is pending are merged into it.
        let (reload_tx, reload_rx) = async_channel::bounded::<()>(1);
        let reload_task = cx.spawn_in(window, async move |this, cx| {
            while reload_rx.recv().await.is_ok() {
                cx.background_executor().timer(RELOAD_DEBOUNCE).await;
                while reload_rx.try_recv().is_ok() {}
                let result = this.update_in(cx, |this, window, cx| this.reload(window, cx));
                if result.is_err() {
                    break;
                }
            }
        });

        let mut this = Self {
            file_font_size: config.font_size,
            config,
            paths,
            integration,
            watcher: None,
            reload_tx,
            terminals: TerminalList::new(first),
            default_title,
            image: None,
            image_stamp: None,
            _image_task: None,
            _reload_task: reload_task,
        };
        this.watch(&files);
        this.apply_window_look(window, cx);
        // Notifications live in gpui-component's Root, which wraps this view and only
        // exists once the window is built: report startup problems after the first frame.
        cx.on_next_frame(window, move |this, window, cx| {
            this.report_warnings(&warnings, window, cx);
        });
        this.focus_active(window, cx);
        this.sync_window_title(window);
        this
    }

    fn watch(&mut self, files: &[std::path::PathBuf]) {
        // Drop the old watcher first so directories are not watched twice.
        self.watcher = None;
        match ConfigWatcher::new(files, self.reload_tx.clone()) {
            Ok(w) => self.watcher = Some(w),
            Err(e) => tracing::warn!("config hot reload disabled: {e}"),
        }
    }

    fn report_warnings(&self, warnings: &[Warning], window: &mut Window, cx: &mut App) {
        if warnings.is_empty() {
            return;
        }
        for w in warnings {
            tracing::warn!("config: {w}");
        }
        let mut message: Vec<String> = warnings
            .iter()
            .take(MAX_WARNINGS_SHOWN)
            .map(ToString::to_string)
            .collect();
        if warnings.len() > MAX_WARNINGS_SHOWN {
            message.push(format!(
                "… and {} more (run with FENSTR_LOG=warn to see all)",
                warnings.len() - MAX_WARNINGS_SHOWN
            ));
        }
        let title = match warnings.len() {
            1 => "1 problem in the configuration".to_owned(),
            n => format!("{n} problems in the configuration"),
        };
        window.push_notification(
            Notification::warning(message.join("\n"))
                .title(title)
                .autohide(false),
            cx,
        );
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        let mut loaded = load::load(&paths);
        if let Some(w) = check_font(&mut loaded.config, cx) {
            loaded.warnings.push(w);
        }
        tracing::info!("configuration reloaded");

        // Keep a runtime font size change, relative to the new file value.
        let delta = self.config.font_size - self.file_font_size;
        self.file_font_size = loaded.config.font_size;
        loaded.config.font_size =
            (loaded.config.font_size + delta).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);

        self.config = Rc::new(loaded.config);
        self.apply_config_to_terminals(cx);
        self.apply_window_look(window, cx);
        self.watch(&loaded.files);
        self.report_warnings(&loaded.warnings, window, cx);
        cx.notify();
    }

    fn apply_config_to_terminals(&self, cx: &mut Context<Self>) {
        for entry in self.terminals.iter() {
            entry
                .view
                .update(cx, |view, cx| view.apply_config(&self.config, cx));
        }
    }

    fn change_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        let size = (self.config.font_size + delta).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if size != self.config.font_size {
            Rc::make_mut(&mut self.config).font_size = size;
            self.apply_config_to_terminals(cx);
        }
    }

    fn run_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::NewTerminal => self.new_terminal(window, cx),
            Action::CloseTerminal => {
                let index = self.terminals.active_index();
                self.close_terminal(index, window, cx);
            }
            Action::NextTerminal => {
                self.terminals.activate_next();
                self.after_switch(window, cx);
            }
            Action::PrevTerminal => {
                self.terminals.activate_prev();
                self.after_switch(window, cx);
            }
            Action::Copy => {
                if let Some(entry) = self.terminals.active() {
                    entry.view.update(cx, |view, cx| view.copy(cx));
                }
            }
            Action::Paste => {
                if let Some(entry) = self.terminals.active() {
                    entry.view.update(cx, |view, cx| view.paste(cx));
                }
            }
            Action::FontIncrease => self.change_font_size(1.0, cx),
            Action::FontDecrease => self.change_font_size(-1.0, cx),
        }
    }

    /// Runs Fenstr shortcuts before the terminal sees the key.
    fn on_key_capture(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let mods = Mods {
            ctrl: ks.modifiers.control,
            alt: ks.modifiers.alt,
            shift: ks.modifiers.shift,
            super_: ks.modifiers.platform,
        };
        if let Some(action) = self.config.keymap.lookup(mods, &ks.key) {
            cx.stop_propagation();
            self.run_action(action, window, cx);
        }
    }

    /// Window transparency/blur and the background image, from the current config.
    fn apply_window_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bg = &self.config.background;
        // Client-side decorations already make the surface translucent; blur needs asking.
        window.set_background_appearance(if bg.blur && bg.opacity < 1.0 {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Transparent
        });

        let wanted = bg.image.as_deref().map(background::stamp);
        if wanted == self.image_stamp {
            return;
        }
        self.image_stamp = wanted.clone();
        let Some((path, _)) = wanted else {
            self._image_task = None;
            self.set_image(None, window, cx);
            return;
        };
        let decoding = cx.background_executor().spawn({
            let path = path.clone();
            async move { background::decode(&path) }
        });
        self._image_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = decoding.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(image) => this.set_image(Some(Arc::new(image)), window, cx),
                Err(e) => {
                    this.set_image(None, window, cx);
                    let warning = Warning {
                        location: None,
                        message: format!("cannot load {}: {e:#}", path.display()),
                    };
                    this.report_warnings(&[warning], window, cx);
                }
            });
        }));
    }

    fn set_image(
        &mut self,
        image: Option<Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(old) = std::mem::replace(&mut self.image, image.clone()) {
            // Frees the GPU texture.
            cx.drop_image(old, Some(window));
        }
        for entry in self.terminals.iter() {
            entry
                .view
                .update(cx, |view, cx| view.set_background_image(image.clone(), cx));
        }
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
        match spawn_session(&self.config, self.integration.as_ref()) {
            Ok(session) => {
                let entry = Self::make_entry(
                    &self.config,
                    session,
                    self.default_title.clone(),
                    window,
                    cx,
                );
                let image = self.image.clone();
                entry
                    .view
                    .update(cx, |view, cx| view.set_background_image(image, cx));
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
            // Recorded for now; the status badges (M6) and restore (M8) use them.
            TerminalViewEvent::Shell(event) => log_shell_event(index, event),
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
            .capture_key_down(cx.listener(Self::on_key_capture))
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
