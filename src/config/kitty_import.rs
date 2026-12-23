//! One-time import of kitty's appearance settings into fenstr.conf. Fenstr never reads
//! kitty.conf at run time: the values are copied, as a marked block at the top of
//! fenstr.conf, so the configuration is self-contained (editing kitty.conf later
//! changes nothing; importing again replaces the block).

use std::io;
use std::path::{Path, PathBuf};

use super::keymap::DEFAULT_KITTY_MOD;
use super::kitty_conf::{self, Warning};
use super::load::{ConfigPaths, DEFAULT_CONF};
use super::model::Config;

const BLOCK_START: &str = "#: Imported from kitty.conf by Fenstr";
const BLOCK_END: &str = "#: End of kitty import";
/// Setting from before the import existed: fenstr.conf pointed at kitty.conf.
const LEGACY_KEY: &str = "import_kitty_config";

/// Settings worth taking from kitty.conf. Everything else in a kitty.conf (shortcuts,
/// layouts, kitty behavior) is kitty-specific and skipped.
fn is_appearance_key(key: &str) -> bool {
    matches!(
        key,
        "font_family"
            | "font_size"
            | "foreground"
            | "background"
            | "cursor"
            | "cursor_text_color"
            | "cursor_shape"
            | "selection_foreground"
            | "selection_background"
            | "window_padding_width"
            | "background_opacity"
            | "background_blur"
            | "background_image"
            | "background_image_layout"
            | "background_image_opacity"
            | "background_tint"
            | "window_border_width"
            | "active_border_color"
            | "inactive_border_color"
            | "cursor_trail"
    ) || is_color_index(key)
}

fn is_color_index(key: &str) -> bool {
    key.strip_prefix("color")
        .is_some_and(|n| n.parse::<u8>().is_ok())
}

#[derive(Debug, Clone, PartialEq)]
pub struct KittyImport {
    /// `(key, value)` in kitty.conf order, the last occurrence of each key.
    pub settings: Vec<(String, String)>,
    /// Values Fenstr can't use; not copied.
    pub skipped: Vec<Warning>,
}

impl KittyImport {
    /// What the import brings, in words: "font, colors, transparency…".
    pub fn summary(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for (key, _) in &self.settings {
            let what = match key.as_str() {
                "font_family" | "font_size" => "font",
                "cursor_shape" | "cursor_trail" => "cursor",
                "background_opacity" | "background_blur" => "transparency",
                "window_padding_width" => "padding",
                "window_border_width" | "active_border_color" | "inactive_border_color" => {
                    "borders"
                }
                k if k.starts_with("background_image") || k == "background_tint" => {
                    "background image"
                }
                _ => "colors",
            };
            if !out.contains(&what) {
                out.push(what);
            }
        }
        out
    }

    /// The block written to fenstr.conf.
    fn block(&self) -> String {
        let mut s = format!(
            "{BLOCK_START}. kitty.conf is not read: these are\n\
             #: copies, edit them here. Settings further down this file win.\n"
        );
        for (key, value) in &self.settings {
            s.push_str(&format!("{key} {value}\n"));
        }
        s.push_str(BLOCK_END);
        s.push('\n');
        s
    }
}

/// Reads the appearance settings of kitty.conf (and the files it includes). `None`
/// when there is no kitty.conf or nothing in it to take.
pub fn collect(paths: &ConfigPaths) -> Option<KittyImport> {
    collect_with(paths, &|p| std::fs::read_to_string(p))
}

fn collect_with(
    paths: &ConfigPaths,
    read: &dyn Fn(&Path) -> io::Result<String>,
) -> Option<KittyImport> {
    let parsed = kitty_conf::load_file(&paths.kitty_file, read);
    let mut settings: Vec<(String, String)> = Vec::new();
    let mut skipped = parsed.warnings;
    let mut probe = Config::default();
    for d in parsed
        .directives
        .iter()
        .filter(|d| is_appearance_key(&d.key))
    {
        let mut value = d.value.trim().to_owned();
        // Paths are relative to the file they appear in; written out absolute, as
        // fenstr.conf lives elsewhere.
        if d.key == "background_image" && !matches!(value.as_str(), "" | "none") {
            let dir = d.location.file.parent().unwrap_or(Path::new("/"));
            value = kitty_conf::resolve_path(&value, dir)
                .to_string_lossy()
                .into_owned();
        }
        if let Err(message) = probe.apply(&d.key, &value, DEFAULT_KITTY_MOD) {
            skipped.push(Warning {
                location: Some(d.location.clone()),
                message,
            });
            continue;
        }
        settings.retain(|(k, _)| *k != d.key);
        settings.push((d.key.clone(), value));
    }
    // Colors read best together, in index order, after the rest.
    settings.sort_by_key(|(k, _)| {
        k.strip_prefix("color")
            .and_then(|n| n.parse::<u8>().ok())
            .map_or(0, |n| 1 + u16::from(n))
    });
    (!settings.is_empty()).then_some(KittyImport { settings, skipped })
}

/// Whether to offer the import at startup: there is a kitty.conf, Fenstr has no
/// configuration of its own yet (or only the old `import_kitty_config` pointer), and
/// the user hasn't declined before.
pub fn should_offer(paths: &ConfigPaths) -> bool {
    if declined_marker().is_some_and(|m| m.exists()) || !paths.kitty_file.exists() {
        return false;
    }
    match std::fs::read_to_string(&paths.config_file) {
        Ok(text) => has_legacy_pointer(&text),
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

fn has_legacy_pointer(text: &str) -> bool {
    text.lines()
        .any(|l| l.split_whitespace().next() == Some(LEGACY_KEY))
}

fn declined_marker() -> Option<PathBuf> {
    let dirs = directories::BaseDirs::new()?;
    let state = dirs
        .state_dir()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| dirs.home_dir().join(".local/state"));
    Some(state.join("fenstr").join("kitty-import-declined"))
}

/// Remembers "keep the defaults", so the question isn't asked again.
pub fn remember_declined() -> io::Result<()> {
    let Some(path) = declined_marker() else {
        return Ok(());
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, "")
}

/// Writes the import into fenstr.conf: a new file is the block followed by the
/// commented defaults; an existing one gets the block at the top (replacing a previous
/// import) and loses its `import_kitty_config` lines. Atomic.
pub fn write(paths: &ConfigPaths, import: &KittyImport) -> io::Result<PathBuf> {
    let path = &paths.config_file;
    let current = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let text = merge(current.as_deref(), import);
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(".fenstr.conf.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    let _ = remove_declined();
    Ok(path.clone())
}

fn remove_declined() -> io::Result<()> {
    match declined_marker() {
        Some(m) if m.exists() => std::fs::remove_file(m),
        _ => Ok(()),
    }
}

fn merge(current: Option<&str>, import: &KittyImport) -> String {
    let block = import.block();
    let Some(current) = current else {
        return format!("{block}\n{DEFAULT_CONF}");
    };
    let mut rest = String::new();
    let mut in_block = false;
    for line in current.lines() {
        if line.starts_with(BLOCK_START) {
            in_block = true;
        } else if in_block {
            in_block = line != BLOCK_END;
        } else if line.split_whitespace().next() != Some(LEGACY_KEY) {
            rest.push_str(line);
            rest.push('\n');
        }
    }
    format!("{block}\n{}", rest.trim_start_matches('\n'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load::load_text_for_tests;
    use std::collections::HashMap;

    fn paths() -> ConfigPaths {
        ConfigPaths {
            config_file: PathBuf::from("/cfg/fenstr/fenstr.conf"),
            kitty_file: PathBuf::from("/cfg/kitty/kitty.conf"),
        }
    }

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

    const KITTY: &str = "font_size 15\nforeground #111111\nscrollback_lines 5\n\
                         map ctrl+x new_tab\nenabled_layouts splits\ninclude theme.conf\n\
                         font_size 16\nbackground_image bg.png\ncursor_shape nope\n";

    fn imported() -> KittyImport {
        let files = [
            ("/cfg/kitty/kitty.conf", KITTY),
            ("/cfg/kitty/theme.conf", "color1 #222222\n"),
        ];
        collect_with(&paths(), &fs(&files)).unwrap()
    }

    #[test]
    fn takes_appearance_only_last_value_wins() {
        let import = imported();
        let keys: Vec<(&str, &str)> = import
            .settings
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            keys,
            [
                ("foreground", "#111111"),
                ("font_size", "16"),
                ("background_image", "/cfg/kitty/bg.png"),
                ("color1", "#222222"),
            ]
        );
        assert_eq!(import.skipped.len(), 1, "the invalid cursor_shape");
        assert_eq!(import.summary(), ["colors", "font", "background image"]);
    }

    #[test]
    fn no_kitty_conf_nothing_to_offer() {
        assert_eq!(collect_with(&paths(), &fs(&[])), None);
        let only_keys = [("/cfg/kitty/kitty.conf", "map ctrl+x new_tab\n")];
        assert_eq!(collect_with(&paths(), &fs(&only_keys)), None);
    }

    #[test]
    fn new_file_is_block_then_commented_defaults_and_loads_the_values() {
        let text = merge(None, &imported());
        assert!(text.starts_with(BLOCK_START));
        assert!(text.ends_with(DEFAULT_CONF));
        let config = load_text_for_tests(&text);
        assert_eq!(config.font_size, 16.0);
        assert_eq!(
            config.palette.indexed[1],
            crate::config::theme::hex(0x222222)
        );
    }

    #[test]
    fn existing_file_keeps_its_settings_and_drops_the_pointer() {
        let current = "# mine\nimport_kitty_config yes\nfont_size 13\n";
        let once = merge(Some(current), &imported());
        assert!(!has_legacy_pointer(&once));
        assert!(once.contains("# mine\nfont_size 13\n"));
        assert_eq!(
            load_text_for_tests(&once).font_size,
            13.0,
            "settings below the block still win"
        );
        // Importing again replaces the block instead of stacking another one.
        let twice = merge(Some(&once), &imported());
        assert_eq!(twice, once);
    }
}
