//! Parser for kitty.conf syntax: `key value` lines, `#` comments, `include other.conf`.
//! Produces an ordered list of directives (later ones win); it doesn't interpret values.

use std::collections::HashSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Includes nested deeper than this are ignored (guards against runaway recursion).
const MAX_INCLUDE_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub file: PathBuf,
    pub line: usize,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file.display(), self.line)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directive {
    pub key: String,
    pub value: String,
    pub location: Location,
}

/// A problem found while reading or interpreting configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub location: Option<Location>,
    pub message: String,
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.location {
            Some(loc) => write!(f, "{loc}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub directives: Vec<Directive>,
    pub warnings: Vec<Warning>,
    /// Every file that was read, for hot reload.
    pub files: Vec<PathBuf>,
}

/// Reads a config file and everything it includes. A missing top-level file is not an
/// error (it just yields nothing); a missing include is a warning.
pub fn load_file(path: &Path, read: &dyn Fn(&Path) -> io::Result<String>) -> Parsed {
    let mut parsed = Parsed::default();
    let mut active = HashSet::new();
    match read(path) {
        Ok(text) => load_text(&text, path, 0, read, &mut active, &mut parsed),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => parsed.warnings.push(Warning {
            location: None,
            message: format!("cannot read {}: {e}", path.display()),
        }),
    }
    parsed
}

fn load_text(
    text: &str,
    path: &Path,
    depth: usize,
    read: &dyn Fn(&Path) -> io::Result<String>,
    active: &mut HashSet<PathBuf>,
    out: &mut Parsed,
) {
    out.files.push(path.to_path_buf());
    active.insert(path.to_path_buf());
    let dir = path.parent().unwrap_or(Path::new("."));

    for (idx, raw) in text.lines().enumerate() {
        let location = Location {
            file: path.to_path_buf(),
            line: idx + 1,
        };
        let Some((key, value)) = split_line(raw) else {
            continue;
        };
        if key != "include" {
            out.directives.push(Directive {
                key: key.to_owned(),
                value: value.to_owned(),
                location,
            });
            continue;
        }

        let target = resolve_include(value, dir);
        let warn = |message: String| Warning {
            location: Some(location.clone()),
            message,
        };
        if depth + 1 >= MAX_INCLUDE_DEPTH {
            out.warnings.push(warn("includes nested too deeply".into()));
        } else if active.contains(&target) {
            out.warnings
                .push(warn(format!("include cycle: {}", target.display())));
        } else {
            match read(&target) {
                Ok(text) => load_text(&text, &target, depth + 1, read, active, out),
                Err(e) => out
                    .warnings
                    .push(warn(format!("cannot include {}: {e}", target.display()))),
            }
        }
    }
    active.remove(path);
}

/// Splits `key value` (value may be empty). `None` for blank lines and comments.
fn split_line(raw: &str) -> Option<(&str, &str)> {
    let line = raw.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    Some(match line.split_once(char::is_whitespace) {
        Some((key, value)) => (key, value.trim()),
        None => (line, ""),
    })
}

/// Expands `~` and `$VAR` / `${VAR}`, then resolves relative paths against `dir`.
fn resolve_include(value: &str, dir: &Path) -> PathBuf {
    let expanded = expand_env(value);
    let path = match expanded.strip_prefix("~/") {
        Some(rest) => match std::env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join(rest),
            None => PathBuf::from(&expanded),
        },
        None => PathBuf::from(&expanded),
    };
    if path.is_absolute() {
        path
    } else {
        dir.join(path)
    }
}

fn expand_env(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.find('$') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        let (name, consumed) = if let Some(inner) = after.strip_prefix('{') {
            match inner.find('}') {
                Some(end) => (&inner[..end], end + 2),
                None => ("", 0),
            }
        } else {
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            (&after[..end], end)
        };
        if name.is_empty() {
            out.push('$');
            rest = after;
        } else {
            out.push_str(&std::env::var(name).unwrap_or_default());
            rest = &after[consumed..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn fs(files: &[(&str, &str)]) -> impl Fn(&Path) -> io::Result<String> {
        let map: HashMap<PathBuf, String> = files
            .iter()
            .map(|(p, c)| (PathBuf::from(p), (*c).to_owned()))
            .collect();
        move |p: &Path| {
            map.get(p)
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
    }

    fn keys(p: &Parsed) -> Vec<(&str, &str)> {
        p.directives
            .iter()
            .map(|d| (d.key.as_str(), d.value.as_str()))
            .collect()
    }

    #[test]
    fn parses_keys_values_and_comments() {
        let read = fs(&[(
            "/c/fenstr.conf",
            "# comment\n\nfont_size   13\n  foreground #ffffff  \nmap ctrl+shift+t new_terminal\nflag\n",
        )]);
        let p = load_file(Path::new("/c/fenstr.conf"), &read);
        assert_eq!(
            keys(&p),
            [
                ("font_size", "13"),
                ("foreground", "#ffffff"),
                ("map", "ctrl+shift+t new_terminal"),
                ("flag", ""),
            ]
        );
        assert_eq!(p.directives[0].location.line, 3);
        assert!(p.warnings.is_empty());
    }

    #[test]
    fn includes_relative_files_in_order() {
        let read = fs(&[
            (
                "/c/fenstr.conf",
                "font_size 11\ninclude theme.conf\nfont_size 14\n",
            ),
            ("/c/theme.conf", "background #000000\n"),
        ]);
        let p = load_file(Path::new("/c/fenstr.conf"), &read);
        assert_eq!(
            keys(&p),
            [
                ("font_size", "11"),
                ("background", "#000000"),
                ("font_size", "14")
            ]
        );
        assert_eq!(
            p.files,
            [
                PathBuf::from("/c/fenstr.conf"),
                PathBuf::from("/c/theme.conf")
            ]
        );
    }

    #[test]
    fn missing_top_level_file_is_silent() {
        let p = load_file(Path::new("/nope.conf"), &fs(&[]));
        assert!(p.directives.is_empty() && p.warnings.is_empty());
    }

    #[test]
    fn missing_include_warns_with_location() {
        let read = fs(&[("/c/a.conf", "include gone.conf\n")]);
        let p = load_file(Path::new("/c/a.conf"), &read);
        assert_eq!(p.warnings.len(), 1);
        assert_eq!(p.warnings[0].location.as_ref().map(|l| l.line), Some(1));
    }

    #[test]
    fn include_cycles_are_reported_not_followed() {
        let read = fs(&[
            ("/c/a.conf", "include b.conf\nx 1\n"),
            ("/c/b.conf", "include a.conf\ny 2\n"),
        ]);
        let p = load_file(Path::new("/c/a.conf"), &read);
        assert_eq!(keys(&p), [("y", "2"), ("x", "1")]);
        assert_eq!(p.warnings.len(), 1);
        assert!(p.warnings[0].message.contains("cycle"));
    }

    #[test]
    fn expands_environment_variables() {
        let home = std::env::var("HOME").unwrap_or_default();
        assert_eq!(expand_env("${HOME}/x"), format!("{home}/x"));
        assert_eq!(expand_env("$HOME/x"), format!("{home}/x"));
        assert_eq!(expand_env("a$"), "a$");
        assert_eq!(
            resolve_include("~/t.conf", Path::new("/c")),
            PathBuf::from(format!("{home}/t.conf"))
        );
        assert_eq!(
            resolve_include("t.conf", Path::new("/c")),
            PathBuf::from("/c/t.conf")
        );
    }
}
