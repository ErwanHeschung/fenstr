//! What a restored terminal does once its shell is ready. A command only runs by itself
//! when it is whitelisted (`restore_auto`) or pinned; anything else is typed at the
//! prompt without being run, so pressing Enter reruns it.

use super::snapshot::{SavedSession, SessionSnapshot};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Just the shell.
    None,
    /// `claude --resume <id>`; quitting Claude drops back to the shell.
    ResumeClaude(String),
    /// Run this command line.
    Run(String),
    /// Put this command line at the prompt, not run.
    Prefill(String),
}

/// Characters that chain or redirect commands: a whitelisted prefix followed by any of
/// these (`npm run dev && rm -rf x`) is never run automatically.
const SHELL_OPERATORS: &[char] = &[';', '&', '|', '`', '$', '(', ')', '<', '>', '\n', '\r'];

pub fn plan(snapshot: &SessionSnapshot, restore_auto: &[String]) -> Action {
    if let Some(id) = snapshot.claude_session_id.as_deref()
        && is_session_id(id)
    {
        return Action::ResumeClaude(id.to_owned());
    }
    let command = snapshot
        .command
        .as_deref()
        .map(sanitize)
        .or_else(|| snapshot.fg_cmdline.as_deref().map(join_args))
        .filter(|c| !c.trim().is_empty());
    let Some(command) = command else {
        return Action::None;
    };
    let safe = !command.contains(SHELL_OPERATORS);
    let whitelisted = restore_auto
        .iter()
        .any(|entry| matches_entry(&command, entry));
    if safe && (whitelisted || snapshot.pinned_restart) {
        Action::Run(command.trim().to_owned())
    } else {
        Action::Prefill(command)
    }
}

/// Restoring would bring something back beyond plain shells: a command or a Claude
/// session in at least one terminal. Otherwise there's nothing to ask about.
pub fn has_work(session: &SavedSession, restore_auto: &[String]) -> bool {
    session
        .terminals
        .iter()
        .any(|t| plan(t, restore_auto) != Action::None)
}

/// `entry` is a word-boundary prefix of `command`: `tail -f` matches `tail -f x.log`,
/// `vite` matches `vite --port 3000` but not `vitest`.
pub fn matches_entry(command: &str, entry: &str) -> bool {
    let (command, entry) = (command.trim(), entry.trim());
    if entry.is_empty() {
        return false;
    }
    match command.strip_prefix(entry) {
        Some(rest) => rest.is_empty() || rest.starts_with(char::is_whitespace),
        None => false,
    }
}

/// Claude session ids are UUIDs; anything else in the file is not typed into a shell.
fn is_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Drops control characters (they would act as keys: Tab completes, Ctrl+C cancels…);
/// newlines stay, for multi-line commands, and are dealt with by [`input`].
fn sanitize(command: &str) -> String {
    command
        .chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// A process's arguments as a shell command line.
fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            let plain = !a.is_empty()
                && a.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c));
            if plain {
                sanitize(a)
            } else {
                format!("'{}'", sanitize(a).replace('\'', r"'\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Bytes to send to the shell. `bracketed`: the shell's line editor accepts bracketed
/// paste, which inserts text without running it, newlines included. Without it, a
/// multi-line command can't be pre-filled safely and is dropped.
pub fn input(action: &Action, bracketed: bool) -> Option<Vec<u8>> {
    match action {
        Action::None => None,
        Action::ResumeClaude(id) => Some(format!("claude --resume {id}\r").into_bytes()),
        Action::Run(command) => Some(format!("{command}\r").into_bytes()),
        Action::Prefill(command) if bracketed => {
            Some(format!("\x1b[200~{command}\x1b[201~").into_bytes())
        }
        Action::Prefill(command) if !command.contains('\n') => Some(command.clone().into_bytes()),
        Action::Prefill(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto() -> Vec<String> {
        [
            "npm run dev",
            "pnpm dev",
            "vite",
            "docker compose up",
            "tail -f",
        ]
        .map(String::from)
        .to_vec()
    }

    fn running(command: &str) -> SessionSnapshot {
        SessionSnapshot {
            command: Some(command.into()),
            ..Default::default()
        }
    }

    #[test]
    fn plain_shells_are_not_worth_asking_about() {
        let shell = |dir: &str| SessionSnapshot {
            cwd: Some(dir.into()),
            ..Default::default()
        };
        let idle = SavedSession::new(vec![shell("/home/u"), shell("/home/u/project")], 0);
        assert!(!has_work(&idle, &auto()));
        assert!(!has_work(&SavedSession::new(Vec::new(), 0), &auto()));

        let mut busy = idle.clone();
        busy.terminals.push(running("htop"));
        assert!(has_work(&busy, &auto()));
        let mut claude = idle;
        claude.terminals[1].claude_session_id = Some("0b5c3f9e-5d6a-4c1e-9f0a-2a7c1e4b8d21".into());
        assert!(has_work(&claude, &auto()));
    }

    #[test]
    fn whitelist_matches_on_word_boundaries() {
        assert!(matches_entry("tail -f x.log", "tail -f"));
        assert!(matches_entry("vite --port 3000", "vite"));
        assert!(matches_entry("  vite ", "vite"));
        assert!(!matches_entry("vitest", "vite"));
        assert!(!matches_entry("tail -F x", "tail -f"));
        assert!(!matches_entry("anything", ""));
    }

    #[test]
    fn only_whitelisted_or_pinned_commands_run() {
        let auto = auto();
        assert_eq!(
            plan(&running("npm run dev"), &auto),
            Action::Run("npm run dev".into())
        );
        assert_eq!(
            plan(&running("htop"), &auto),
            Action::Prefill("htop".into())
        );
        let pinned = SessionSnapshot {
            pinned_restart: true,
            ..running("htop")
        };
        assert_eq!(plan(&pinned, &auto), Action::Run("htop".into()));
        assert_eq!(plan(&SessionSnapshot::default(), &auto), Action::None);
    }

    #[test]
    fn chained_commands_are_never_run() {
        let auto = auto();
        for line in [
            "npm run dev && rm -rf ~",
            "vite; reboot",
            "tail -f log | sh",
            "vite $(evil)",
            "vite `evil`",
            "vite > /etc/passwd",
            "npm run dev\nrm -rf ~",
        ] {
            assert!(
                matches!(plan(&running(line), &auto), Action::Prefill(_)),
                "{line:?} must not run"
            );
        }
        // Even pinned.
        let pinned = SessionSnapshot {
            pinned_restart: true,
            ..running("make; make install")
        };
        assert!(matches!(plan(&pinned, &auto), Action::Prefill(_)));
    }

    #[test]
    fn claude_session_wins() {
        let s = SessionSnapshot {
            claude_session_id: Some("0b5c1e1a-7d2f-4c3e-9a51-1f2e3d4c5b6a".into()),
            ..running("claude")
        };
        assert_eq!(
            plan(&s, &auto()),
            Action::ResumeClaude("0b5c1e1a-7d2f-4c3e-9a51-1f2e3d4c5b6a".into())
        );
        // A tampered id is not typed into the shell.
        let bad = SessionSnapshot {
            claude_session_id: Some("x; rm -rf ~".into()),
            ..running("claude")
        };
        assert_eq!(plan(&bad, &auto()), Action::Prefill("claude".into()));
    }

    #[test]
    fn falls_back_to_the_foreground_process() {
        let s = SessionSnapshot {
            fg_cmdline: Some(vec!["less".into(), "my file.txt".into(), "it's".into()]),
            ..Default::default()
        };
        assert_eq!(
            plan(&s, &auto()),
            Action::Prefill(r"less 'my file.txt' 'it'\''s'".into())
        );
    }

    #[test]
    fn control_characters_are_stripped() {
        // Escape sequences and Ctrl keys must not reach the shell as keys.
        let s = running("htop\x1b[201~\x03\tx");
        assert_eq!(plan(&s, &auto()), Action::Prefill("htop[201~ x".into()));
    }

    #[test]
    fn input_bytes() {
        let prefill = Action::Prefill("echo a\necho b".into());
        assert_eq!(
            input(&prefill, true).unwrap(),
            b"\x1b[200~echo a\necho b\x1b[201~"
        );
        // Without bracketed paste the newline would run it: dropped.
        assert_eq!(input(&prefill, false), None);
        assert_eq!(
            input(&Action::Prefill("htop".into()), false).unwrap(),
            b"htop"
        );
        assert_eq!(
            input(&Action::Run("vite".into()), false).unwrap(),
            b"vite\r"
        );
        assert_eq!(
            input(&Action::ResumeClaude("abc".into()), true).unwrap(),
            b"claude --resume abc\r"
        );
        assert_eq!(input(&Action::None, true), None);
    }
}
