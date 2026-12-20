//! Terminal status: what a terminal is doing, from Claude Code hooks, OSC 133 exit
//! codes and notifications.

pub mod hooks;
pub mod osc;
pub mod socket;

use osc::ShellEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Idle,
    /// A command runs, or Claude is working.
    Processing,
    /// Someone needs to answer (permission prompt, question, notification).
    Awaiting,
    /// The last command failed; stays until the next one starts.
    Error(i32),
    /// Finished while you weren't looking; clears when the terminal is viewed.
    Done,
}

impl Status {
    /// Worth a colored border and a desktop notification when it happens off screen.
    pub fn needs_attention(self) -> bool {
        matches!(self, Self::Awaiting | Self::Error(_))
    }
}

/// Everything that can change a status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// OSC 133;C, or Claude's `UserPromptSubmit`.
    Started,
    /// Claude's `PostToolUse`: work goes on after a permission prompt.
    Resumed,
    /// Permission prompt, question, OSC 9/99 notification.
    NeedsInput,
    /// OSC 133;D, or Claude's `Stop`. `None`: no exit code (counts as success).
    Finished { exit_code: Option<i32> },
    /// The terminal was brought on screen.
    Viewed,
    /// Claude Code started and waits at its prompt (`SessionStart`).
    Ready,
}

/// The status after `signal`. `on_screen`: the terminal is shown in a focused window.
pub fn reduce(current: Status, signal: Signal, on_screen: bool) -> Status {
    match signal {
        Signal::Started => Status::Processing,
        Signal::Resumed => match current {
            Status::Awaiting => Status::Processing,
            other => other,
        },
        Signal::NeedsInput => Status::Awaiting,
        Signal::Finished {
            exit_code: Some(code),
        } if code != 0 => Status::Error(code),
        Signal::Finished { .. } => match current {
            Status::Error(code) => Status::Error(code),
            _ if on_screen => Status::Idle,
            _ => Status::Done,
        },
        Signal::Ready => Status::Idle,
        Signal::Viewed => match current {
            Status::Done => Status::Idle,
            other => other,
        },
    }
}

/// The status signal carried by a shell event, if any.
pub fn shell_signal(event: &ShellEvent) -> Option<Signal> {
    match event {
        ShellEvent::CommandStart => Some(Signal::Started),
        ShellEvent::CommandEnd { exit_code } => Some(Signal::Finished {
            exit_code: *exit_code,
        }),
        ShellEvent::Notification { .. } => Some(Signal::NeedsInput),
        ShellEvent::PromptStart | ShellEvent::Cwd { .. } | ShellEvent::CommandLine(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: Signal = Signal::Finished { exit_code: Some(0) };

    #[test]
    fn finishing_depends_on_being_seen() {
        assert_eq!(reduce(Status::Processing, OK, true), Status::Idle);
        assert_eq!(reduce(Status::Processing, OK, false), Status::Done);
        let no_code = Signal::Finished { exit_code: None };
        assert_eq!(reduce(Status::Processing, no_code, false), Status::Done);
    }

    #[test]
    fn done_clears_when_viewed() {
        assert_eq!(reduce(Status::Done, Signal::Viewed, true), Status::Idle);
        assert_eq!(
            reduce(Status::Awaiting, Signal::Viewed, true),
            Status::Awaiting
        );
    }

    #[test]
    fn errors_stay_until_the_next_command() {
        let failed = reduce(
            Status::Processing,
            Signal::Finished { exit_code: Some(2) },
            true,
        );
        assert_eq!(failed, Status::Error(2));
        assert_eq!(reduce(failed, Signal::Viewed, true), failed);
        assert_eq!(reduce(failed, OK, false), failed);
        assert_eq!(reduce(failed, Signal::Started, true), Status::Processing);
    }

    #[test]
    fn claude_permission_flow() {
        let s = reduce(Status::Idle, Signal::Started, true);
        let s = reduce(s, Signal::NeedsInput, true);
        assert_eq!(s, Status::Awaiting);
        let s = reduce(s, Signal::Resumed, true);
        assert_eq!(s, Status::Processing);
        // `claude` itself runs as a shell command: it's idle once at its prompt.
        assert_eq!(
            reduce(Status::Processing, Signal::Ready, false),
            Status::Idle
        );
        // A tool finishing doesn't wake up an idle terminal.
        assert_eq!(reduce(Status::Idle, Signal::Resumed, true), Status::Idle);
    }

    #[test]
    fn shell_events_map_to_signals() {
        assert_eq!(
            shell_signal(&ShellEvent::CommandStart),
            Some(Signal::Started)
        );
        assert_eq!(shell_signal(&ShellEvent::PromptStart), None);
        assert!(Status::Error(1).needs_attention() && !Status::Done.needs_attention());
    }
}
