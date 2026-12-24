//! Saving the open terminals and bringing them back (`restore_on_startup`), plus the
//! confirmation before closing the window while programs run.
//!
//! When it saves: every [`SAVE_EVERY`] if something changed, when the window is closed,
//! and when the last terminal is closed (an empty session, nothing to restore). Never
//! after a stop signal (see [`shutdown`](super::shutdown)).

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{App, Context, SharedString, Task, Window, div};
use gpui_component::WindowExt;
use gpui_component::button::ButtonVariant;

use super::{Entry, FenstrApp, shutdown};
use crate::config::model::RestoreOnStartup;
use crate::persist::restore::{self, Action};
use crate::persist::snapshot::{self, SavedSession, SessionSnapshot};
use crate::shell::integration::ShellKind;
use crate::status::osc::ShellEvent;
use crate::terminal::pty::ShellCommand;

const SAVE_EVERY: Duration = Duration::from_secs(2);
/// Commands listed in the close confirmation.
const MAX_LISTED: usize = 4;

pub(super) struct Saver {
    path: Option<PathBuf>,
    last: Option<SavedSession>,
    /// While the user decides whether to restore: the previous session must survive.
    pub(super) paused: bool,
    /// A save failed (already reported in the log).
    failed: bool,
}

impl Saver {
    pub(super) fn new() -> Self {
        Self {
            path: snapshot::default_path(),
            last: None,
            paused: false,
            failed: false,
        }
    }
}

pub(super) fn spawn_loop(cx: &mut Context<FenstrApp>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(SAVE_EVERY).await;
            if this.update(cx, |this, cx| this.persist(false, cx)).is_err() {
                break;
            }
        }
    })
}

/// Follows what the shell reports about a terminal.
pub(super) fn track(entry: &mut Entry, event: &ShellEvent) {
    match event {
        // From another machine (ssh) the directory means nothing here.
        ShellEvent::Cwd { host, path } if host.is_empty() || is_local_host(host) => {
            entry.cwd = Some(path.clone());
        }
        ShellEvent::CommandLine(line) => {
            entry.hidden_command = line.is_none();
            entry.command.clone_from(line);
        }
        ShellEvent::CommandEnd { .. } | ShellEvent::PromptStart => {
            entry.command = None;
            entry.hidden_command = false;
        }
        _ => {}
    }
}

fn is_local_host(host: &str) -> bool {
    std::fs::read_to_string("/proc/sys/kernel/hostname").is_ok_and(|h| h.trim() == host)
}

/// `~/x` for a directory in the home directory.
pub(super) fn display_dir(path: &std::path::Path) -> String {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

impl FenstrApp {
    fn snapshot_of(&self, entry: &Entry, cx: &App) -> SessionSnapshot {
        let info = entry.view.read(cx).process_info();
        // A command typed with a leading space stays private.
        let running = info.foreground.filter(|_| !entry.hidden_command);
        SessionSnapshot {
            title: entry.title.to_string(),
            cwd: info.cwd.or_else(|| entry.cwd.clone()),
            shell: self.default_title.to_string(),
            command: running.as_ref().and(entry.command.clone()),
            fg_cmdline: running,
            claude_session_id: entry.claude_session_id.clone(),
            env_overrides: entry.env_overrides.clone(),
            pinned_restart: entry.pinned_restart,
        }
    }

    pub(super) fn persist(&mut self, force: bool, cx: &mut Context<Self>) {
        if shutdown::requested()
            || self.saver.paused
            || self.config.restore_on_startup == RestoreOnStartup::No
        {
            return;
        }
        let Some(path) = self.saver.path.clone() else {
            return;
        };
        let terminals = self
            .terminals
            .iter()
            .map(|e| self.snapshot_of(e, cx))
            .collect();
        let session = SavedSession::new(terminals, self.terminals.active_index());
        if !force && self.saver.last.as_ref() == Some(&session) {
            return;
        }
        match snapshot::save(&path, &session) {
            Ok(()) => {
                self.saver.last = Some(session);
                self.saver.failed = false;
            }
            Err(e) => {
                if !self.saver.failed {
                    tracing::warn!("cannot save the session to {}: {e}", path.display());
                }
                self.saver.failed = true;
            }
        }
    }

    /// Startup: restores `saved` now, asks first, or ignores it, per `restore_on_startup`.
    pub(super) fn start_restore(
        &mut self,
        saved: Option<SavedSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = saved.filter(|s| !s.terminals.is_empty()) else {
            return;
        };
        match self.config.restore_on_startup {
            RestoreOnStartup::No => {}
            RestoreOnStartup::Yes => self.restore(saved, window, cx),
            // Only shells were open: nothing worth a question, start fresh.
            RestoreOnStartup::Ask if !restore::has_work(&saved, &self.config.restore_auto) => {}
            RestoreOnStartup::Ask => {
                self.saver.paused = true;
                // Dialogs live in Root, which exists after the first frame.
                cx.on_next_frame(window, move |this, window, cx| {
                    this.ask_restore(saved, window, cx);
                });
            }
        }
    }

    fn ask_restore(&mut self, saved: SavedSession, window: &mut Window, cx: &mut Context<Self>) {
        let lines: Rc<Vec<SharedString>> = Rc::new(
            saved
                .terminals
                .iter()
                .map(|s| self.describe(s).into())
                .collect(),
        );
        let saved = Rc::new(saved);
        let this = cx.entity().downgrade();
        let count = saved.terminals.len();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (on_ok, on_close) = (this.clone(), this.clone());
            let saved = saved.clone();
            let lines = lines.clone();
            alert
                .title(if count == 1 {
                    "Restore your terminal?".to_owned()
                } else {
                    format!("Restore your {count} terminals?")
                })
                .description(
                    div()
                        .flex()
                        .flex_col()
                        .children(lines.iter().map(|l| div().child(l.clone()))),
                )
                .ok_text("Restore")
                .cancel_text("Start fresh")
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let saved = (*saved).clone();
                    let _ = on_ok.update(cx, |this, cx| this.restore(saved, window, cx));
                    true
                })
                // Also after Restore; on its own: Start fresh, Escape. From now on the
                // current terminals are the session.
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |this, _| this.saver.paused = false);
                })
        });
    }

    /// One line per terminal in the restore question.
    fn describe(&self, s: &SessionSnapshot) -> String {
        let dir = s.cwd.as_deref().map_or_else(|| "~".to_owned(), display_dir);
        match restore::plan(s, &self.config.restore_auto) {
            Action::None => dir,
            Action::ResumeClaude(_) => format!("{dir}: Claude Code, resumed"),
            Action::Run(c) => format!("{dir}: {c}, runs again"),
            Action::Prefill(c) => format!("{dir}: {c}, typed for you to rerun"),
        }
    }

    /// Opens the saved terminals in place of the current (fresh) ones.
    fn restore(&mut self, saved: SavedSession, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.terminals.len();
        let shell = ShellCommand::user_shell(self.config.shell.as_deref());
        let integrated =
            self.integration.is_some() && ShellKind::detect(&shell.program) != ShellKind::Other;
        let mut opened = 0;
        let mut active = None;
        for (i, snap) in saved.terminals.iter().enumerate() {
            if !self.open_terminal(Some(snap), window, cx) {
                continue;
            }
            let action = restore::plan(snap, &self.config.restore_auto);
            tracing::info!(cwd = ?snap.cwd, ?action, "restoring terminal");
            if let Some(entry) = self.terminals.active() {
                entry
                    .view
                    .update(cx, |view, cx| view.type_when_ready(action, integrated, cx));
            }
            if i == saved.active {
                active = Some(opened);
            }
            opened += 1;
        }
        if opened > 0 {
            for _ in 0..before {
                self.terminals.remove(0);
            }
            self.terminals.activate(active.unwrap_or(0));
        }
        self.saver.paused = false;
        self.after_switch(window, cx);
    }

    /// What runs in the terminals, for the close confirmation.
    fn running_programs(&self, cx: &App) -> Vec<String> {
        self.terminals
            .iter()
            .filter_map(|e| {
                let args = e.view.read(cx).process_info().foreground?;
                Some(e.command.clone().unwrap_or_else(|| {
                    let program = args.first().map_or("", String::as_str);
                    program.rsplit('/').next().unwrap_or(program).to_owned()
                }))
            })
            .collect()
    }

    pub(super) fn install_close_guard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        // Alt+F4, Super+Q…: the compositor asks the window to close.
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.may_close(window, cx))
                .unwrap_or(true)
        });
    }

    /// The title bar's close button.
    pub(super) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window, cx) {
            window.remove_window();
        }
    }

    /// Saves and returns `true` if the window can close now; otherwise asks first.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.closing {
            return true;
        }
        let running = self.running_programs(cx);
        if self.config.confirm_close && !running.is_empty() {
            if !window.has_active_dialog(cx) {
                self.confirm_close(running, window, cx);
            }
            return false;
        }
        self.persist(true, cx);
        self.closing = true;
        true
    }

    fn confirm_close(&self, running: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let mut listed = running
            .iter()
            .take(MAX_LISTED)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if running.len() > MAX_LISTED {
            listed.push_str(&format!(" and {} more", running.len() - MAX_LISTED));
        }
        let restore = self.config.restore_on_startup != RestoreOnStartup::No;
        let description: SharedString = if restore {
            format!("Still running: {listed}. Your terminals will be restored next time.")
        } else {
            format!("Still running: {listed}.")
        }
        .into();
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title("Close Fenstr?")
                .description(description.clone())
                .ok_text("Close")
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.persist(true, cx);
                        this.closing = true;
                    });
                    window.remove_window();
                    true
                })
        });
    }
}
