//! What is saved about the open terminals, and how: JSON in
//! `$XDG_STATE_HOME/fenstr/session.json`, private (0600, it holds command lines), written
//! to a temporary file then renamed so a crash never leaves half a file.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Bumped when the format changes incompatibly; other versions are not restored.
pub const VERSION: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionSnapshot {
    pub title: String,
    pub cwd: Option<PathBuf>,
    /// Shell program the terminal ran.
    pub shell: String,
    /// Typed command line still running (from the shell integration).
    pub command: Option<String>,
    /// The foreground process actually running, from `/proc`.
    pub fg_cmdline: Option<Vec<String>>,
    pub claude_session_id: Option<String>,
    /// Extra environment for the restored shell. Never filled in by Fenstr: for people
    /// who edit the file.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env_overrides: BTreeMap<String, String>,
    /// Rerun `command` on restore even if it isn't in `restore_auto` (set by editing the
    /// file).
    pub pinned_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSession {
    pub version: u32,
    /// Index of the terminal that was shown.
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub terminals: Vec<SessionSnapshot>,
}

impl SavedSession {
    pub fn new(terminals: Vec<SessionSnapshot>, active: usize) -> Self {
        Self {
            version: VERSION,
            active,
            terminals,
        }
    }
}

/// `$XDG_STATE_HOME/fenstr/session.json`.
pub fn default_path() -> Option<PathBuf> {
    let dirs = directories::BaseDirs::new()?;
    let state = dirs
        .state_dir()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| dirs.home_dir().join(".local/state"));
    Some(state.join("fenstr").join("session.json"))
}

pub fn save(path: &Path, session: &SavedSession) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("the session path has no directory"))?;
    std::fs::create_dir_all(dir)?;
    let mut json = serde_json::to_vec_pretty(session).map_err(io::Error::other)?;
    json.push(b'\n');
    let tmp = path.with_extension(format!("json.tmp{}", std::process::id()));
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        // `mode` only applies to new files: a leftover temp file keeps its own.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(&json)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("cannot read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("{path} is not a valid session file: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("{path} was saved by another Fenstr version (format {found}, expected {VERSION})")]
    Version { path: PathBuf, found: u32 },
}

/// `Ok(None)`: nothing saved yet.
pub fn load(path: &Path) -> Result<Option<SavedSession>, LoadError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(LoadError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let session: SavedSession = serde_json::from_str(&text).map_err(|source| LoadError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    if session.version != VERSION {
        return Err(LoadError::Version {
            path: path.to_path_buf(),
            found: session.version,
        });
    }
    Ok(Some(session))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fenstr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn sample() -> SavedSession {
        SavedSession::new(
            vec![
                SessionSnapshot {
                    title: "dev".into(),
                    cwd: Some("/work/app".into()),
                    shell: "/bin/bash".into(),
                    command: Some("npm run dev".into()),
                    fg_cmdline: Some(vec!["node".into(), "vite".into()]),
                    ..Default::default()
                },
                SessionSnapshot {
                    claude_session_id: Some("0b5c1e1a-7d2f-4c3e-9a51-1f2e3d4c5b6a".into()),
                    ..Default::default()
                },
            ],
            1,
        )
    }

    #[test]
    fn round_trip_is_private_and_atomic() {
        let dir = temp_dir("persist");
        let path = dir.join("state/session.json");
        assert!(load(&path).unwrap().is_none());
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path).unwrap(), Some(sample()));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // Only the session file is left, no temp file.
        let files: Vec<_> = std::fs::read_dir(path.parent().unwrap()).unwrap().collect();
        assert_eq!(files.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_fields_take_defaults() {
        let dir = temp_dir("persist-min");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.json");
        std::fs::write(&path, r#"{"version":1,"terminals":[{"cwd":"/tmp"}]}"#).unwrap();
        let loaded = load(&path).unwrap().unwrap();
        assert_eq!(loaded.active, 0);
        assert_eq!(loaded.terminals[0].cwd.as_deref(), Some(Path::new("/tmp")));
        assert!(!loaded.terminals[0].pinned_restart);

        std::fs::write(&path, r#"{"version":99}"#).unwrap();
        assert!(matches!(
            load(&path),
            Err(LoadError::Version { found: 99, .. })
        ));
        std::fs::write(&path, "{ nope").unwrap();
        assert!(matches!(load(&path), Err(LoadError::Parse { .. })));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn empty_overrides_are_not_written() {
        let json = serde_json::to_string(&sample()).unwrap();
        assert!(!json.contains("env_overrides"));
    }
}
