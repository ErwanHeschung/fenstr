//! Unix socket receiving Claude Code hook events, one JSON object per line.
//!
//! One socket per Fenstr process, `$XDG_RUNTIME_DIR/fenstr-<pid>.sock`, mode 0600 (the
//! runtime dir is private to the user too). Messages only update status: nothing
//! received is ever executed.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Longest accepted message; hook payloads are tiny.
const MAX_MESSAGE: u64 = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const PREFIX: &str = "fenstr-";
const SUFFIX: &str = ".sock";

/// What the hook sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookMessage {
    /// `FENSTR_SESSION_ID` of the terminal Claude runs in.
    pub session: String,
    /// Claude's `hook_event_name`.
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Listens until dropped; then the socket file is removed.
pub struct SocketServer {
    path: PathBuf,
}

impl SocketServer {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Binds `$XDG_RUNTIME_DIR/fenstr-<pid>.sock` and serves on a background thread.
    pub fn start(
        runtime_dir: &Path,
        messages: async_channel::Sender<HookMessage>,
    ) -> io::Result<Self> {
        remove_stale_sockets(runtime_dir);
        let path = runtime_dir.join(format!("{PREFIX}{}{SUFFIX}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        std::thread::Builder::new()
            .name("fenstr-socket".into())
            .spawn(move || serve(&listener, &messages))?;
        Ok(Self { path })
    }
}

impl Drop for SocketServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn serve(listener: &UnixListener, messages: &async_channel::Sender<HookMessage>) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!("socket accept failed: {e}");
                continue;
            }
        };
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        for line in BufReader::new(stream.take(MAX_MESSAGE)).lines() {
            let Ok(line) = line else { break };
            match serde_json::from_str::<HookMessage>(&line) {
                Ok(msg) => {
                    if messages.try_send(msg).is_err() {
                        return; // the app is gone
                    }
                }
                Err(e) => tracing::debug!("ignoring malformed hook message: {e}"),
            }
        }
    }
}

/// Sockets left by Fenstr processes that no longer run (after a crash).
fn remove_stale_sockets(runtime_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(runtime_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix(PREFIX))
            .and_then(|n| n.strip_suffix(SUFFIX))
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if !Path::new(&format!("/proc/{pid}")).exists() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Sends one message (used by `fenstr hook`).
pub fn send(socket: &Path, message: &HookMessage) -> io::Result<()> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_through_the_socket() {
        let dir = std::env::temp_dir().join(format!("fenstr-sock-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A leftover from a process that doesn't exist.
        let stale = dir.join("fenstr-4294967295.sock");
        std::fs::write(&stale, "").unwrap();

        let (tx, rx) = async_channel::unbounded();
        let server = SocketServer::start(&dir, tx).unwrap();
        assert!(!stale.exists());
        let mode = std::fs::metadata(server.path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        let msg = HookMessage {
            session: "abc".into(),
            event: "Stop".into(),
            claude_session_id: Some("c1".into()),
            cwd: None,
            notification_type: None,
            message: None,
        };
        send(server.path(), &msg).unwrap();
        // Garbage is ignored, the connection after it still works.
        UnixStream::connect(server.path())
            .unwrap()
            .write_all(b"not json\n")
            .unwrap();
        send(server.path(), &msg).unwrap();
        assert_eq!(rx.recv_blocking().unwrap(), msg);
        assert_eq!(rx.recv_blocking().unwrap(), msg);

        let path = server.path().to_path_buf();
        drop(server);
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
