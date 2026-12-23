//! Fenstr asked to stop by a signal: SIGTERM (logout, shutdown, reboot), SIGHUP, SIGINT.
//! It quits without saving again. The shells die along with the session, and saving
//! then would record their terminals as closed, which would leave nothing to restore.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::App;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

static REQUESTED: AtomicBool = AtomicBool::new(false);

/// A stop signal arrived: don't touch the saved session any more.
pub fn requested() -> bool {
    REQUESTED.load(Ordering::Acquire)
}

pub fn install(cx: &mut App) {
    let mut signals = match Signals::new([SIGTERM, SIGHUP, SIGINT]) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("cannot handle stop signals: {e}");
            return;
        }
    };
    let (tx, rx) = async_channel::bounded::<()>(1);
    let spawned = std::thread::Builder::new()
        .name("fenstr-signals".into())
        .spawn(move || {
            for signal in signals.forever() {
                if REQUESTED.swap(true, Ordering::AcqRel) {
                    // Second signal: the clean quit is stuck, stop now.
                    std::process::exit(128 + signal);
                }
                tracing::info!(signal, "stop signal received, quitting");
                let _ = tx.try_send(());
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("cannot handle stop signals: {e}");
        return;
    }
    cx.spawn(async move |cx| {
        if rx.recv().await.is_ok() {
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}
