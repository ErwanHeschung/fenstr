//! Claude Code integration: the `fenstr hook` command run by Claude's hooks, and
//! `fenstr hooks install`, which adds them to `~/.claude/settings.json`.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::socket::{self, HookMessage};

/// File name of the hook script in the integration directory.
pub const HOOK_SCRIPT: &str = "claude-hook.sh";

/// Claude Code events Fenstr listens to.
pub const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "Notification",
    "Stop",
    "StopFailure",
    "Interrupt",
    "SessionEnd",
];

/// Seconds Claude waits for the hook (it returns in milliseconds).
const HOOK_TIMEOUT: u64 = 5;

/// `fenstr hook`: forwards Claude's hook payload (stdin) to the Fenstr window this
/// terminal belongs to. Silent and always successful: a hook must never disturb Claude
/// (for some events, anything printed would be added to Claude's context).
pub fn run_hook() {
    let (Ok(session), Ok(socket_path)) = (
        std::env::var("FENSTR_SESSION_ID"),
        std::env::var("FENSTR_SOCKET"),
    ) else {
        return;
    };
    let mut input = String::new();
    if io::stdin()
        .take(1024 * 1024)
        .read_to_string(&mut input)
        .is_err()
    {
        return;
    }
    let Some(message) = message_from_payload(&input, session) else {
        return;
    };
    if let Err(e) = socket::send(Path::new(&socket_path), &message) {
        tracing::debug!("cannot reach Fenstr at {socket_path}: {e}");
    }
}

fn message_from_payload(payload: &str, session: String) -> Option<HookMessage> {
    let payload: Value = serde_json::from_str(payload).ok()?;
    let field = |name: &str| payload.get(name).and_then(Value::as_str).map(str::to_owned);
    Some(HookMessage {
        session,
        event: field("hook_event_name")?,
        claude_session_id: field("session_id"),
        cwd: field("cwd"),
        notification_type: field("notification_type"),
        message: field("message"),
    })
}

/// The hook script: does nothing outside Fenstr, so the hooks are harmless in other
/// terminals. `FENSTR_BIN` is the Fenstr binary that started the terminal.
pub const SCRIPT: &str = r#"#!/bin/sh
# Fenstr hook for Claude Code (added by `fenstr hooks install`; Fenstr rewrites this
# file on start). Outside Fenstr it does nothing. Inside, it tells the Fenstr window
# what Claude is doing. It never prints anything and always succeeds.
if [ -n "$FENSTR_SOCKET" ] && [ -n "$FENSTR_SESSION_ID" ] && [ -x "$FENSTR_BIN" ]; then
    "$FENSTR_BIN" hook >/dev/null 2>&1
fi
exit 0
"#;

/// The command line Claude runs: the script's path, quoted for `sh -c`.
pub fn hook_command(script: &Path) -> String {
    format!("'{}'", script.to_string_lossy().replace('\'', r"'\''"))
}

/// Adds Fenstr's hook to every event in [`EVENTS`] that doesn't have it yet. Other
/// hooks and settings are kept as they are. Returns the events it was added to.
pub fn merge(settings: &mut Value, command: &str) -> Result<Vec<&'static str>, String> {
    let root = settings
        .as_object_mut()
        .ok_or("settings.json is not a JSON object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("`hooks` in settings.json is not an object")?;
    let mut added = Vec::new();
    for &event in EVENTS {
        let groups = hooks
            .entry(event)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| format!("`hooks.{event}` in settings.json is not a list"))?;
        let present = groups.iter().any(|group| {
            group
                .get("hooks")
                .and_then(Value::as_array)
                .is_some_and(|handlers| {
                    handlers
                        .iter()
                        .any(|h| h.get("command").and_then(Value::as_str) == Some(command))
                })
        });
        if !present {
            groups.push(json!({
                "hooks": [{ "type": "command", "command": command, "timeout": HOOK_TIMEOUT }]
            }));
            added.push(event);
        }
    }
    Ok(added)
}

/// `~/.claude/settings.json` (or `$CLAUDE_CONFIG_DIR/settings.json`).
pub fn settings_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir).join("settings.json"));
    }
    directories::BaseDirs::new().map(|d| d.home_dir().join(".claude/settings.json"))
}

#[derive(Debug)]
pub struct InstallReport {
    pub settings: PathBuf,
    pub backup: Option<PathBuf>,
    pub added: Vec<&'static str>,
}

/// `fenstr hooks install`: backs up the settings file, then merges the hooks in.
/// Nothing is written when they are all there already.
pub fn install(settings_path: &Path, script: &Path) -> anyhow::Result<InstallReport> {
    use anyhow::Context as _;
    let existing = match std::fs::read_to_string(settings_path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).context(format!("cannot read {}", settings_path.display())),
    };
    let mut settings: Value = match &existing {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(text).with_context(|| {
            format!(
                "{} is not valid JSON; fix it first, nothing was changed",
                settings_path.display()
            )
        })?,
        _ => Value::Object(Map::new()),
    };
    let added = merge(&mut settings, &hook_command(script)).map_err(anyhow::Error::msg)?;
    let mut report = InstallReport {
        settings: settings_path.to_path_buf(),
        backup: None,
        added,
    };
    if report.added.is_empty() {
        return Ok(report);
    }

    if let Some(text) = &existing {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let backup = settings_path.with_extension(format!("json.fenstr-backup-{stamp}"));
        std::fs::write(&backup, text)
            .with_context(|| format!("cannot write the backup {}", backup.display()))?;
        report.backup = Some(backup);
    }
    if let Some(dir) = settings_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = serde_json::to_string_pretty(&settings)?;
    out.push('\n');
    let tmp = settings_path.with_extension(format!("json.tmp{}", std::process::id()));
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, settings_path)
        .with_context(|| format!("cannot write {}", settings_path.display()))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMD: &str = "'/data/fenstr/claude-hook.sh'";

    /// The user's real layout: an unrelated `rtk` hook on PreToolUse.
    fn existing() -> Value {
        serde_json::from_str(
            r#"{
              "hooks": {
                "PreToolUse": [
                  { "matcher": "Bash", "hooks": [ { "type": "command", "command": "rtk hook claude" } ] }
                ],
                "Stop": [ { "hooks": [ { "type": "command", "command": "other-tool stop" } ] } ]
              },
              "modelSettings": { "x": 1 },
              "theme": "dark"
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn merge_keeps_unrelated_hooks_untouched() {
        let before = existing();
        let mut after = before.clone();
        let added = merge(&mut after, CMD).unwrap();
        assert_eq!(added, EVENTS);
        assert_eq!(after["hooks"]["PreToolUse"], before["hooks"]["PreToolUse"]);
        assert_eq!(after["modelSettings"], before["modelSettings"]);
        assert_eq!(after["theme"], "dark");
        // Our hook is added next to the existing Stop hook, not instead of it.
        let stop = after["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0], before["hooks"]["Stop"][0]);
        assert_eq!(stop[1]["hooks"][0]["command"], CMD);
        // Key order is preserved.
        let keys: Vec<_> = after.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["hooks", "modelSettings", "theme"]);
    }

    #[test]
    fn merge_is_idempotent() {
        let mut s = existing();
        merge(&mut s, CMD).unwrap();
        let once = s.clone();
        assert!(merge(&mut s, CMD).unwrap().is_empty());
        assert_eq!(s, once);
    }

    #[test]
    fn merge_rejects_unexpected_shapes() {
        assert!(merge(&mut json!([]), CMD).is_err());
        assert!(merge(&mut json!({"hooks": []}), CMD).is_err());
        assert!(merge(&mut json!({"hooks": {"Stop": {}}}), CMD).is_err());
    }

    #[test]
    fn install_backs_up_and_refuses_invalid_json() {
        let dir = std::env::temp_dir().join(format!("fenstr-hooks-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.json");
        let original = serde_json::to_string_pretty(&existing()).unwrap();
        std::fs::write(&settings, &original).unwrap();
        let script = Path::new("/data/fenstr/claude-hook.sh");

        let report = install(&settings, script).unwrap();
        let backup = report.backup.unwrap();
        assert_eq!(std::fs::read_to_string(backup).unwrap(), original);
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(
            written["hooks"]["PreToolUse"],
            existing()["hooks"]["PreToolUse"]
        );
        // Second run: nothing to do, no new backup.
        let again = install(&settings, script).unwrap();
        assert!(again.added.is_empty() && again.backup.is_none());

        std::fs::write(&settings, "{ broken").unwrap();
        assert!(install(&settings, script).is_err());
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{ broken");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn payload_becomes_a_message() {
        let msg = message_from_payload(
            r#"{"hook_event_name":"Notification","session_id":"s1","cwd":"/w",
                "notification_type":"permission_prompt","message":"Claude needs your permission"}"#,
            "term-1".into(),
        )
        .unwrap();
        assert_eq!(msg.session, "term-1");
        assert_eq!(msg.event, "Notification");
        assert_eq!(msg.notification_type.as_deref(), Some("permission_prompt"));
        assert!(message_from_payload("{}", "t".into()).is_none());
        assert!(message_from_payload("nope", "t".into()).is_none());
    }

    #[test]
    fn command_is_shell_quoted() {
        assert_eq!(
            hook_command(Path::new("/a b/it's.sh")),
            r"'/a b/it'\''s.sh'"
        );
    }
}
