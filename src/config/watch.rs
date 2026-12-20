//! Watches config files for changes (hot reload).
//!
//! Directories are watched rather than files: editors usually save by writing a new
//! file and renaming it over the old one, which a file watch would miss. If a file's
//! directory doesn't exist yet (e.g. before `fenstr config init`), its closest existing
//! ancestor is watched instead, so creating the directory triggers a reload — which
//! then sets up a watch on the new directory.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

pub struct ConfigWatcher {
    _watcher: RecommendedWatcher,
}

/// Closest existing directory that contains (or will contain) `file`.
fn watch_dir_for(file: &Path) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .find(|d| d.is_dir())
        .map(PathBuf::from)
}

/// Whether a filesystem event on `path` concerns one of `files`: the file itself, or a
/// directory on the way to it being created or removed.
fn is_relevant(path: &Path, files: &BTreeSet<PathBuf>) -> bool {
    files.contains(path) || files.iter().any(|f| f != path && f.starts_with(path))
}

impl ConfigWatcher {
    /// Sends `()` on `changed` whenever one of `files` (or a missing directory leading to
    /// it) is created, modified or removed.
    pub fn new(files: &[PathBuf], changed: async_channel::Sender<()>) -> notify::Result<Self> {
        let files: BTreeSet<PathBuf> = files.iter().cloned().collect();
        let dirs: BTreeSet<PathBuf> = files.iter().filter_map(|f| watch_dir_for(f)).collect();

        let mut watcher =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
                Ok(event) if !event.kind.is_access() => {
                    if event.paths.iter().any(|p| is_relevant(p, &files)) {
                        // Full channel = a reload is already pending.
                        let _ = changed.try_send(());
                    }
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("config watcher error: {e}"),
            })?;
        for dir in &dirs {
            watcher.watch(dir, RecursiveMode::NonRecursive)?;
            tracing::debug!("watching {} for config changes", dir.display());
        }
        Ok(Self { _watcher: watcher })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_directories_fall_back_to_existing_ancestor() {
        let tmp = std::env::temp_dir();
        let file = tmp.join("fenstr-test-missing-dir/sub/fenstr.conf");
        assert_eq!(watch_dir_for(&file), Some(tmp));
    }

    #[test]
    fn relevance_covers_file_and_its_missing_parents() {
        let files: BTreeSet<PathBuf> = [PathBuf::from("/home/u/.config/fenstr/fenstr.conf")]
            .into_iter()
            .collect();
        assert!(is_relevant(
            Path::new("/home/u/.config/fenstr/fenstr.conf"),
            &files
        ));
        assert!(is_relevant(Path::new("/home/u/.config/fenstr"), &files));
        assert!(!is_relevant(Path::new("/home/u/.config/kitty"), &files));
        assert!(!is_relevant(
            Path::new("/home/u/.config/fenstr/other.conf"),
            &files
        ));
    }
}
