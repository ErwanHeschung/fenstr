//! PTY spawning and control. No GPUI types here.

use std::io::{Read, Write};
use std::path::PathBuf;

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

#[derive(Debug, thiserror::Error)]
pub enum PtyError {
    #[error("could not open a pty: {0}")]
    Open(String),
    #[error("could not spawn `{program}`: {reason}")]
    Spawn { program: String, reason: String },
    #[error("pty I/O setup failed: {0}")]
    Io(String),
}

/// Program + arguments to run in the PTY.
#[derive(Debug, Clone)]
pub struct ShellCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl ShellCommand {
    /// The user's `$SHELL`, falling back to `/bin/bash`.
    pub fn user_shell(configured: Option<&str>) -> Self {
        let program = configured
            .map(str::to_owned)
            .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "/bin/bash".to_owned());
        Self {
            program,
            args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PtyOptions {
    pub command: ShellCommand,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
}

/// Environment variables inherited from a parent terminal that would mislead programs
/// running inside Fenstr.
const STRIPPED_ENV: &[&str] = &[
    "KITTY_WINDOW_ID",
    "KITTY_PID",
    "KITTY_INSTALLATION_DIR",
    "KITTY_PUBLIC_KEY",
    "TERM_PROGRAM_VERSION",
    "VTE_VERSION",
    "WINDOWID",
    // Set by starship init in a parent shell; would make our rc skip `starship init`.
    "STARSHIP_SHELL",
    "STARSHIP_SESSION_KEY",
];

/// Prefix of variables Fenstr sets for its own rc files (stale when Fenstr is
/// started from inside Fenstr).
const FENSTR_ENV_PREFIX: &str = "FENSTR_";

/// A running child process attached to a PTY master.
pub struct Pty {
    master: Box<dyn MasterPty + Send>,
    /// Always `Some` until dropped.
    child: Option<Box<dyn Child + Send + Sync>>,
    shell_pid: Option<u32>,
}

/// What runs in a terminal, read from `/proc`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessInfo {
    /// The shell's working directory.
    pub cwd: Option<PathBuf>,
    /// Arguments of the foreground process, when it isn't the shell itself (a command
    /// is running).
    pub foreground: Option<Vec<String>>,
}

fn proc_cmdline(pid: i32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    (!args.is_empty()).then_some(args)
}

/// Result of [`Pty::spawn`]: the PTY plus its I/O ends.
pub struct SpawnedPty {
    pub pty: Pty,
    /// Blocking reader for the child's output.
    pub reader: Box<dyn Read + Send>,
    /// Writer for the child's input.
    pub writer: Box<dyn Write + Send>,
}

impl Pty {
    pub fn spawn(opts: &PtyOptions) -> Result<SpawnedPty, PtyError> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: opts.rows.max(1),
                cols: opts.cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| PtyError::Open(format!("{e:#}")))?;

        let mut cmd = CommandBuilder::new(&opts.command.program);
        cmd.args(&opts.command.args);
        for key in STRIPPED_ENV
            .iter()
            .chain(crate::gpu::hidden_from_children())
        {
            cmd.env_remove(key);
        }
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with(FENSTR_ENV_PREFIX) {
                cmd.env_remove(key);
            }
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "fenstr");
        for (k, v) in &opts.env {
            cmd.env(k, v);
        }
        let cwd = opts
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .filter(|p| p.is_dir());
        if let Some(cwd) = cwd {
            cmd.cwd(cwd);
        }

        let child = pair.slave.spawn_command(cmd).map_err(|e| PtyError::Spawn {
            program: opts.command.program.clone(),
            reason: format!("{e:#}"),
        })?;
        let shell_pid = child.process_id();
        // The child holds its own handle to the slave; ours must go so that reads on the
        // master return EOF/EIO once the child exits.
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| PtyError::Io(format!("{e:#}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| PtyError::Io(format!("{e:#}")))?;

        Ok(SpawnedPty {
            pty: Self {
                master: pair.master,
                child: Some(child),
                shell_pid,
            },
            reader,
            writer,
        })
    }

    /// "Is a command running?" is "is the terminal's foreground process group another one
    /// than the shell's?", so shell builtins (`cd`) never count.
    pub fn process_info(&self) -> ProcessInfo {
        let Some(shell) = self.shell_pid.and_then(|p| i32::try_from(p).ok()) else {
            return ProcessInfo::default();
        };
        let cwd = std::fs::read_link(format!("/proc/{shell}/cwd")).ok();
        let foreground = self
            .master
            .process_group_leader()
            .filter(|&leader| leader > 0 && leader != shell)
            .and_then(proc_cmdline);
        ProcessInfo { cwd, foreground }
    }

    pub fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let size = PtySize {
            rows: rows.max(1),
            cols: cols.max(1),
            pixel_width: cols.saturating_mul(cell_width),
            pixel_height: rows.saturating_mul(cell_height),
        };
        if let Err(e) = self.master.resize(size) {
            tracing::warn!("pty resize failed: {e:#}");
        }
    }
}

impl Drop for Pty {
    /// Hangs up the child: SIGHUP, then SIGKILL after a grace period. portable-pty sleeps
    /// during that grace period, so it runs off the (UI) thread that drops the PTY.
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        let reaper = std::thread::Builder::new()
            .name("fenstr-pty-reaper".into())
            .spawn(move || {
                let _ = child.kill();
                let _ = child.wait();
            });
        if let Err(e) = reaper {
            // Closing the master (right after this) still sends SIGHUP to the shell.
            tracing::warn!("could not start reaper thread: {e}");
        }
    }
}
