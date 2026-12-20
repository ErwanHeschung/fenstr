//! Desktop notifications through `notify-send` (libnotify), without blocking the UI.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

static UNAVAILABLE: AtomicBool = AtomicBool::new(false);

pub fn send(title: &str, body: &str) {
    if UNAVAILABLE.load(Ordering::Relaxed) {
        return;
    }
    let spawned = Command::new("notify-send")
        .args([
            "--app-name=Fenstr",
            "--icon=utilities-terminal",
            "--",
            title,
            body,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        // Reaped on a thread so it doesn't linger as a zombie.
        Ok(mut child) => {
            let _ = std::thread::Builder::new()
                .name("fenstr-notify".into())
                .spawn(move || child.wait());
        }
        Err(e) => {
            UNAVAILABLE.store(true, Ordering::Relaxed);
            tracing::warn!("desktop notifications disabled: cannot run notify-send: {e}");
        }
    }
}
