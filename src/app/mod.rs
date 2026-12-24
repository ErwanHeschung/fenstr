//! Root view: client-side title bar, sidebar (≥ 2 terminals) and the active terminal.

mod attention;
mod audio;
mod background;
mod notify;
mod overview;
mod persist;
mod settings;
pub mod shutdown;
mod state;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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

use crate::chrome::{self, Chrome};
use crate::config::Config;
use crate::config::keymap::{Action, Mods};
use crate::config::kitty_conf::Warning;
use crate::config::load::{self, ConfigPaths, Loaded};
use crate::config::model::{BUNDLED_FONT_FAMILY, MAX_FONT_SIZE, MIN_FONT_SIZE};
use crate::config::watch::ConfigWatcher;
use crate::persist::snapshot::{SavedSession, SessionSnapshot};
use crate::shell::integration::{self, Integration};
use crate::sidebar::thumbnail::Thumbnail;
use crate::sidebar::{self, SidebarEntry};
use crate::status::osc::ShellEvent;
use crate::status::socket::{HookMessage, SocketServer};
use crate::status::{self, Signal, Status};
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

/// Identifies a terminal to Claude Code hooks (`FENSTR_SESSION_ID`).
pub fn new_session_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The hook socket and its incoming messages.
pub struct HookSocket {
    pub server: SocketServer,
    pub messages: async_channel::Receiver<HookMessage>,
}

/// Starts a shell with the configured options. Its real size is set on first paint.
/// `cwd` and `extra_env` come from a restored session.
pub fn spawn_session(
    config: &Config,
    integration: Option<&Integration>,
    session_id: &str,
    socket: Option<&Path>,
    cwd: Option<PathBuf>,
    extra_env: &BTreeMap<String, String>,
) -> Result<TerminalSession, SessionError> {
    let shell = ShellCommand::user_shell(config.shell.as_deref());
    let (command, mut env) = integration::prepare(integration, shell, &config.prompt, |k| {
        std::env::var(k).ok()
    });
    // Fenstr's own variables can't be overridden: they identify the terminal.
    env.extend(
        extra_env
            .iter()
            .filter(|(k, _)| !k.starts_with("FENSTR_"))
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    env.push(("FENSTR_SESSION_ID".to_owned(), session_id.to_owned()));
    if let Some(socket) = socket {
        env.push((
            "FENSTR_SOCKET".to_owned(),
            socket.to_string_lossy().into_owned(),
        ));
        // For the hook script: the binary that runs this window.
        if let Ok(exe) = std::env::current_exe() {
            env.push(("FENSTR_BIN".to_owned(), exe.to_string_lossy().into_owned()));
        }
    }
    tracing::debug!(program = %command.program, args = ?command.args, "starting shell");
    TerminalSession::spawn(SessionOptions {
        command,
        cwd,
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
    thumbnail: Entity<Thumbnail>,
    title: SharedString,
    /// `FENSTR_SESSION_ID` of its shell.
    session_id: String,
    status: Status,
    /// Claude Code session running in it, from `SessionStart` until `SessionEnd`.
    claude_session_id: Option<String>,
    /// Last directory reported by the shell (OSC 7), when `/proc` can't tell.
    cwd: Option<PathBuf>,
    /// Command line typed for the running command (shell integration).
    command: Option<String>,
    /// The running command was typed with a leading space: not saved.
    hidden_command: bool,
    /// Carried over from the session file (see [`SessionSnapshot`]).
    pinned_restart: bool,
    env_overrides: BTreeMap<String, String>,
    _subscription: Subscription,
}

/// What a Claude Code hook event means for the status, with a message for a
/// notification.
fn hook_signal(msg: &HookMessage) -> Option<(Signal, Option<String>)> {
    let needs_input = |text: &str| {
        Some((
            Signal::NeedsInput,
            Some(msg.message.clone().unwrap_or_else(|| text.to_owned())),
        ))
    };
    match msg.event.as_str() {
        "SessionStart" => Some((Signal::Ready, None)),
        "UserPromptSubmit" => Some((Signal::Started, None)),
        "PostToolUse" => Some((Signal::Resumed, None)),
        "PermissionRequest" => needs_input("Claude needs your permission"),
        "Notification" => match msg.notification_type.as_deref() {
            Some(
                "permission_prompt"
                | "elicitation_dialog"
                | "elicitation_url_dialog"
                | "agent_needs_input",
            ) => needs_input("Claude is waiting for you"),
            // idle_prompt and others: nothing new to show.
            _ => None,
        },
        "StopFailure" => needs_input("Claude stopped because of an error"),
        "Stop" | "Interrupt" => Some((Signal::Finished { exit_code: None }, None)),
        _ => None,
    }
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
    /// Kept alive while the window is open; removes the socket file when dropped.
    socket: Option<SocketServer>,
    _hook_task: Option<Task<()>>,
    _activation: Subscription,
    _reload_task: Task<()>,
    /// Colors and font of the window around the terminals.
    chrome: Rc<Chrome>,
    /// Session saving (see `persist.rs`).
    saver: persist::Saver,
    _persist_task: Task<()>,
    /// Closing was confirmed (or needs no confirmation): don't ask again.
    closing: bool,
    /// Title bar bars (`audio_visualizer yes`).
    visualizer: Option<Entity<crate::audio::visualizer::Visualizer>>,
    /// Starting it failed (reported once).
    visualizer_failed: bool,
    /// The overview is open, with this terminal selected.
    overview: Option<usize>,
    /// Columns of the overview grid as last drawn (for the arrow keys).
    overview_cols: usize,
}

/// Everything prepared before the window opens.
pub struct Startup {
    /// Must already have gone through [`check_font`].
    pub loaded: Loaded,
    pub paths: Option<ConfigPaths>,
    pub integration: Option<Integration>,
    pub socket: Option<HookSocket>,
    /// The first terminal and its `FENSTR_SESSION_ID`.
    pub first: (TerminalSession, String),
    /// Session saved last time, if restoring is on.
    pub saved: Option<SavedSession>,
    /// kitty settings to offer importing (first start only).
    pub kitty_import: Option<crate::config::kitty_import::KittyImport>,
}

impl FenstrApp {
    pub fn new(startup: Startup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Startup {
            loaded,
            paths,
            integration,
            socket,
            first,
            saved,
            kitty_import,
        } = startup;
        let Loaded {
            config,
            warnings,
            files,
        } = loaded;
        let config = Rc::new(config);
        let chrome = Rc::new(Chrome::new(&config, cx));
        let shell = ShellCommand::user_shell(config.shell.as_deref()).program;
        let default_title: SharedString = shell
            .rsplit('/')
            .next()
            .unwrap_or(APP_NAME)
            .to_owned()
            .into();
        let (first, first_id) = first;
        let first = Self::make_entry(&config, first, first_id, default_title.clone(), window, cx);

        let (socket, hook_task) = match socket {
            Some(HookSocket { server, messages }) => {
                let task = cx.spawn_in(window, async move |this, cx| {
                    while let Ok(msg) = messages.recv().await {
                        if this
                            .update_in(cx, |this, window, cx| this.on_hook(&msg, window, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                });
                (Some(server), Some(task))
            }
            None => (None, None),
        };
        // Coming back to the window counts as looking at the terminal on screen.
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                let index = this.terminals.active_index();
                this.apply_signal(index, Signal::Viewed, None, false, window, cx);
            }
        });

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
            socket,
            _hook_task: hook_task,
            _activation: activation,
            _reload_task: reload_task,
            chrome,
            saver: persist::Saver::new(),
            _persist_task: persist::spawn_loop(cx),
            closing: false,
            visualizer: None,
            visualizer_failed: false,
            overview: None,
            overview_cols: 1,
        };
        chrome::apply_theme(&this.config, &this.chrome, cx);
        this.watch(&files);
        this.install_close_guard(window, cx);
        this.apply_window_look(window, cx);
        // Notifications live in gpui-component's Root, which wraps this view and only
        // exists once the window is built: report startup problems after the first frame.
        cx.on_next_frame(window, move |this, window, cx| {
            this.report_warnings(&warnings, window, cx);
            this.sync_visualizer(window, cx);
        });
        this.focus_active(window, cx);
        this.sync_window_title(window);
        this.startup_questions(kitty_import, saved, window, cx);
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
        self.chrome = Rc::new(Chrome::new(&self.config, cx));
        chrome::apply_theme(&self.config, &self.chrome, cx);
        self.apply_config_to_terminals(cx);
        self.apply_window_look(window, cx);
        self.watch(&loaded.files);
        self.report_warnings(&loaded.warnings, window, cx);
        self.sync_visualizer(window, cx);
        cx.notify();
    }

    fn apply_config_to_terminals(&self, cx: &mut Context<Self>) {
        for entry in self.terminals.iter() {
            entry
                .view
                .update(cx, |view, cx| view.apply_config(&self.config, cx));
            let fps = self.config.thumbnail_fps;
            entry.thumbnail.update(cx, |t, _| t.set_fps(fps));
        }
    }

    /// Thumbnails only refresh while the sidebar shows them.
    fn sync_thumbnails(&self, cx: &mut Context<Self>) {
        let visible = self.terminals.sidebar_visible() || self.overview_open();
        for entry in self.terminals.iter() {
            entry
                .thumbnail
                .update(cx, |t, cx| t.set_visible(visible, cx));
        }
    }

    fn copy_last_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.terminals.active() else {
            return;
        };
        let copied = entry.view.update(cx, |view, cx| view.copy_output(cx));
        let note = match copied {
            Some(1) => Notification::success("Copied 1 line of output."),
            Some(n) => Notification::success(format!("Copied {n} lines of output.")),
            None => Notification::info(
                "Nothing to copy: the command printed nothing, or the shell doesn't mark \
                 its prompts (bash, zsh and fish do, with Fenstr's shell integration).",
            ),
        };
        window.push_notification(note, cx);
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
            Action::NewTerminal => {
                self.set_overview(false, cx);
                self.new_terminal(window, cx);
            }
            Action::Overview => self.overview_shortcut(cx),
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
            Action::Copy | Action::Paste => {
                let Some(entry) = self.terminals.active() else {
                    return;
                };
                // In the search field, they act on the field.
                if entry.view.read(cx).search_focused(window, cx) {
                    if action == Action::Copy {
                        window.dispatch_action(Box::new(gpui_component::input::Copy), cx);
                    } else {
                        window.dispatch_action(Box::new(gpui_component::input::Paste), cx);
                    }
                } else if action == Action::Copy {
                    entry.view.update(cx, |view, cx| view.copy(cx));
                } else {
                    entry.view.update(cx, |view, cx| view.paste(cx));
                }
            }
            Action::Search => {
                self.set_overview(false, cx);
                if let Some(entry) = self.terminals.active() {
                    entry
                        .view
                        .update(cx, |view, cx| view.open_search(window, cx));
                }
            }
            Action::FontIncrease => self.change_font_size(1.0, cx),
            Action::FontDecrease => self.change_font_size(-1.0, cx),
            Action::NextNeedingYou => self.show_next_needing_you(window, cx),
            Action::PreviousPrompt | Action::NextPrompt => {
                if let Some(entry) = self.terminals.active() {
                    let back = action == Action::PreviousPrompt;
                    entry
                        .view
                        .update(cx, |view, cx| view.jump_to_prompt(back, cx));
                }
            }
            Action::CopyLastCommandOutput => self.copy_last_output(window, cx),
        }
    }

    /// Runs Fenstr shortcuts before the terminal sees the key.
    fn on_key_capture(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overview_key(event, window, cx) {
            cx.stop_propagation();
            return;
        }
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
        } else if self.overview_open() {
            // The terminal is hidden: typing must not reach it.
            cx.stop_propagation();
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
        session_id: String,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entry {
        let view = cx.new(|cx| TerminalView::new(session, config, cx));
        let thumbnail = cx.new(|cx| Thumbnail::new(&view, config.thumbnail_fps, cx));
        let subscription = cx.subscribe_in(&view, window, Self::on_terminal_event);
        Entry {
            view,
            thumbnail,
            title,
            session_id,
            status: Status::Idle,
            claude_session_id: None,
            cwd: None,
            command: None,
            hidden_command: false,
            pinned_restart: false,
            env_overrides: BTreeMap::new(),
            _subscription: subscription,
        }
    }

    /// The terminal is shown, in a window that has focus.
    fn on_screen(&self, index: usize, window: &Window) -> bool {
        index == self.terminals.active_index() && window.is_window_active()
    }

    /// Theme color for a status (badges, borders).
    fn status_color(&self, status: Status) -> Option<alacritty_terminal::vte::ansi::Rgb> {
        let palette = &self.config.palette;
        Some(match status {
            Status::Idle => return None,
            Status::Processing => palette.color(4),
            Status::Awaiting => palette.color(3),
            Status::Error(_) => palette.color(1),
            Status::Done => palette.color(2),
        })
    }

    /// Updates a terminal's status. `explicit`: a program asked for a notification
    /// (OSC 9/99), shown even if the status was already Awaiting.
    fn apply_signal(
        &mut self,
        index: usize,
        signal: Signal,
        detail: Option<String>,
        explicit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_screen = self.on_screen(index, window);
        let notify_desktop = self.config.notify_desktop;
        let Some(entry) = self.terminals.get_mut(index) else {
            return;
        };
        let old = entry.status;
        let new = status::reduce(old, signal, on_screen);
        entry.status = new;
        let changed = new != old;
        if changed {
            tracing::debug!(terminal = index, ?old, ?new, ?signal, "status");
        }
        if notify_desktop && !on_screen && new.needs_attention() && (changed || explicit) {
            let body = detail.unwrap_or_else(|| match new {
                Status::Error(code) => format!("Command failed (exit code {code})"),
                _ => "Waiting for you".to_owned(),
            });
            notify::send(&entry.title, &body);
        }
        if changed {
            self.sync_attention(cx);
            cx.notify();
        }
    }

    /// The visible terminal's border shows a status that needs attention.
    fn sync_attention(&self, cx: &mut Context<Self>) {
        let active = self.terminals.active_index();
        for (i, entry) in self.terminals.iter().enumerate() {
            let color = (i == active && entry.status.needs_attention())
                .then(|| self.status_color(entry.status))
                .flatten();
            entry
                .view
                .update(cx, |view, cx| view.set_attention(color, cx));
        }
    }

    fn on_hook(&mut self, msg: &HookMessage, window: &mut Window, cx: &mut Context<Self>) {
        // Only terminals of this window; anything else is ignored.
        let Some(index) = self.terminals.position(|e| e.session_id == msg.session) else {
            tracing::debug!(
                session = msg.session,
                "hook message for an unknown terminal"
            );
            return;
        };
        tracing::debug!(
            terminal = index,
            event = msg.event,
            claude_session = ?msg.claude_session_id,
            notification_type = ?msg.notification_type,
            "claude hook"
        );
        if let Some(entry) = self.terminals.get_mut(index) {
            match msg.event.as_str() {
                "SessionEnd" => entry.claude_session_id = None,
                _ if msg.claude_session_id.is_some() => {
                    entry.claude_session_id.clone_from(&msg.claude_session_id);
                }
                _ => {}
            }
        }
        if let Some((signal, detail)) = hook_signal(msg) {
            self.apply_signal(index, signal, detail, false, window, cx);
        }
    }

    fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_terminal(None, window, cx) {
            self.after_switch(window, cx);
        }
    }

    /// Adds a terminal (fresh, or from a saved snapshot) and makes it active. Reports
    /// failures itself.
    fn open_terminal(
        &mut self,
        restored: Option<&SessionSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let session_id = new_session_id();
        let socket = self.socket.as_ref().map(SocketServer::path);
        let no_env = BTreeMap::new();
        let spawned = spawn_session(
            &self.config,
            self.integration.as_ref(),
            &session_id,
            socket,
            restored.and_then(|s| s.cwd.clone()),
            restored.map_or(&no_env, |s| &s.env_overrides),
        );
        match spawned {
            Ok(session) => {
                let title = restored
                    .map(|s| s.title.clone())
                    .filter(|t| !t.is_empty())
                    .map_or_else(|| self.default_title.clone(), SharedString::from);
                let mut entry =
                    Self::make_entry(&self.config, session, session_id, title, window, cx);
                if let Some(s) = restored {
                    entry.pinned_restart = s.pinned_restart;
                    entry.env_overrides = s.env_overrides.clone();
                }
                let image = self.image.clone();
                entry
                    .view
                    .update(cx, |view, cx| view.set_background_image(image, cx));
                self.terminals.push(entry);
                true
            }
            Err(e) => {
                tracing::error!("could not open a new terminal: {e}");
                window.push_notification(
                    Notification::error(e.to_string()).title("Could not open a new terminal"),
                    cx,
                );
                false
            }
        }
    }

    pub fn close_terminal(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // Dropping the entry drops the view and its session, which hangs up the shell.
        if self.terminals.remove(index).is_none() {
            return;
        }
        if self.terminals.is_empty() {
            // Every terminal was closed on purpose: nothing to restore next time.
            self.persist(true, cx);
            self.closing = true;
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

    fn after_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fix_overview(cx);
        self.focus_active(window, cx);
        self.sync_window_title(window);
        let index = self.terminals.active_index();
        self.apply_signal(index, Signal::Viewed, None, false, window, cx);
        self.sync_attention(cx);
        self.sync_thumbnails(cx);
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
            TerminalViewEvent::Shell(event) => {
                log_shell_event(index, event);
                if let Some(entry) = self.terminals.get_mut(index) {
                    let before = entry.command.clone();
                    persist::track(entry, event);
                    if entry.command != before && self.terminals.sidebar_visible() {
                        cx.notify(); // the sidebar shows it
                    }
                }
                if let Some(signal) = status::shell_signal(event) {
                    let (detail, explicit) = match event {
                        ShellEvent::Notification { title, body } => {
                            let text = match (title, body.is_empty()) {
                                (Some(t), true) => t.clone(),
                                (Some(t), false) => format!("{t}: {body}"),
                                (None, _) => body.clone(),
                            };
                            (Some(text), true)
                        }
                        _ => (None, false),
                    };
                    self.apply_signal(index, signal, detail, explicit, window, cx);
                }
            }
            TerminalViewEvent::Exited => self.close_terminal(index, window, cx),
        }
    }
}

/// Title of a sidebar entry: a path title is shortened to `~/…`, keeping its end (the
/// part that tells terminals apart).
fn entry_title(entry: &Entry) -> SharedString {
    let title = entry.title.trim();
    let (path, rest) = title.split_once("  ").unwrap_or((title, ""));
    if !path.starts_with('/') {
        return entry.title.clone();
    }
    let short = persist::display_dir(std::path::Path::new(path));
    let parts: Vec<&str> = short.split('/').collect();
    let short = if parts.len() > 3 {
        format!("…/{}", parts[parts.len() - 2..].join("/"))
    } else {
        short
    };
    if rest.is_empty() {
        short.into()
    } else {
        format!("{short}  {}", rest.trim()).into()
    }
}

/// Second line of a sidebar entry: the running command, else the directory when the
/// title isn't already a path.
fn subtitle(entry: &Entry) -> Option<SharedString> {
    if let Some(command) = &entry.command {
        return Some(command.clone().into());
    }
    let title = entry.title.trim();
    if title.starts_with('/') || title.starts_with('~') {
        return None;
    }
    Some(persist::display_dir(entry.cwd.as_deref()?).into())
}

impl Render for FenstrApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chrome = self.chrome.clone();
        let title = self
            .terminals
            .active()
            .map_or_else(|| APP_NAME.into(), |e| e.title.clone());
        let active_view = self.terminals.active().map(|e| e.view.clone());
        let overview_open = self.overview_open();
        let sidebar = (self.terminals.sidebar_visible() && !overview_open).then(|| {
            let active = self.terminals.active_index();
            let entries = self
                .terminals
                .iter()
                .enumerate()
                .map(|(i, e)| SidebarEntry {
                    title: entry_title(e),
                    subtitle: subtitle(e),
                    thumbnail: e.thumbnail.clone(),
                    active: i == active,
                    status: e.status,
                    color: self.status_color(e.status).map(|c| chrome::hsla(c, 1.0)),
                })
                .collect();
            sidebar::render(entries, &chrome, px(self.config.sidebar_width), cx)
        });
        let overview = self.render_overview(&chrome, window, cx);
        let radii = gpui_component::window_corner_radii(window, cx);
        let gutter = px(chrome::GUTTER);
        let sidebar_space = if self.terminals.sidebar_visible() {
            px(self.config.sidebar_width) + gutter
        } else {
            px(0.0)
        };
        let hole = (active_view.is_some() && !overview_open).then(|| {
            let inset = gpui::Edges {
                top: gpui_component::TITLE_BAR_HEIGHT,
                right: gutter,
                bottom: gutter,
                left: gutter + sidebar_space,
            };
            (inset, px(self.config.border.radius))
        });

        div()
            .key_context(CONTEXT)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(chrome::surface(chrome.surface, radii, hole))
            .font_family(chrome.font.clone())
            .text_color(chrome.text)
            .capture_key_down(cx.listener(Self::on_key_capture))
            .child(
                TitleBar::new()
                    .bg(gpui::transparent_black())
                    .border_b_0()
                    .text_color(chrome.muted)
                    .on_close_window({
                        let this = cx.entity().downgrade();
                        move |_, window, cx| {
                            let _ = this.update(cx, |this, cx| this.request_close(window, cx));
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .pr_1()
                            // Balances the buttons on the right so the title is centered.
                            .child(div().w(px(60.0)).flex_shrink_0())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .justify_center()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(chrome.muted)
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .child(title),
                                    ),
                            )
                            .children(self.attention_pill(cx))
                            .children(self.overview_button(cx))
                            .child(self.settings_button(cx))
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
                    .gap(gutter)
                    .px(gutter)
                    .pb(gutter)
                    .children(sidebar)
                    // The overview hides the sidebar but keeps its room: the terminal
                    // keeps its size underneath.
                    .when(overview_open && self.terminals.sidebar_visible(), |d| {
                        d.child(div().flex_shrink_0().w(px(self.config.sidebar_width)))
                    })
                    // Cached: a frame drawn for something else (a thumbnail, the title
                    // bar) reuses the terminal's last paint instead of re-shaping it.
                    // It still redraws when notified (output, cursor, attention) and on
                    // focus or size changes (those refresh the whole window).
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            // Transparent, not `invisible()`: a cached view that is laid
                            // out but not painted makes GPUI replay a stale paint later
                            // (it panicked on closing the overview).
                            .when(overview_open, |d| d.opacity(0.0))
                            .when(!overview_open, |d| {
                                d.children(self.audio_layers(active_view.as_ref(), cx))
                            })
                            .children(
                                active_view.map(|v| {
                                    v.cached(gpui::StyleRefinement::default().size_full())
                                }),
                            ),
                    ),
            )
            .children(overview)
    }
}
