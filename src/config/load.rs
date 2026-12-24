//! Locating and loading configuration: built-in defaults, then the user's fenstr.conf.
//! kitty.conf is never read here: its appearance settings are copied into fenstr.conf
//! once, on request (see `kitty_import.rs`).

use std::io;
use std::path::{Path, PathBuf};

use super::keymap::DEFAULT_KITTY_MOD;
use super::kitty_conf::{self, Directive, Warning};
use super::model::{Applied, Config, parse_kitty_mod};

/// The commented default configuration, written by `fenstr config init`.
pub const DEFAULT_CONF: &str = include_str!("../../assets/default.conf");

#[derive(Debug, Clone)]
pub struct ConfigPaths {
    /// `$XDG_CONFIG_HOME/fenstr/fenstr.conf`
    pub config_file: PathBuf,
    /// `$KITTY_CONFIG_DIRECTORY/kitty.conf` or `$XDG_CONFIG_HOME/kitty/kitty.conf`, only
    /// read to import from it.
    pub kitty_file: PathBuf,
}

impl ConfigPaths {
    pub fn detect() -> Option<Self> {
        let base = directories::BaseDirs::new()?;
        let config_dir = base.config_dir();
        let kitty_dir = std::env::var_os("KITTY_CONFIG_DIRECTORY")
            .map(PathBuf::from)
            .unwrap_or_else(|| config_dir.join("kitty"));
        Some(Self {
            config_file: config_dir.join("fenstr").join("fenstr.conf"),
            kitty_file: kitty_dir.join("kitty.conf"),
        })
    }
}

#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<Warning>,
    /// Files whose changes should trigger a reload.
    pub files: Vec<PathBuf>,
}

fn read_file(path: &Path) -> io::Result<String> {
    std::fs::read_to_string(path)
}

pub fn load(paths: &ConfigPaths) -> Loaded {
    load_with(paths, &read_file)
}

fn load_with(paths: &ConfigPaths, read: &dyn Fn(&Path) -> io::Result<String>) -> Loaded {
    let user = kitty_conf::load_file(&paths.config_file, read);
    let mut warnings = user.warnings;
    let mut files = vec![paths.config_file.clone()];
    files.extend(user.files.iter().skip(1).cloned());
    let mut config = Config::default();

    // Changes how `map` lines read; the last occurrence wins.
    let mut kitty_mod = DEFAULT_KITTY_MOD.to_owned();
    for d in user.directives.iter().filter(|d| d.key == "kitty_mod") {
        match parse_kitty_mod(&d.value) {
            Ok(v) => kitty_mod = v,
            Err(message) => warnings.push(warning(d, message)),
        }
    }

    for d in &user.directives {
        match apply(&mut config, d, &kitty_mod) {
            Ok(Applied::Set | Applied::Ignored) => {}
            Ok(Applied::NotYetImplemented) => {
                tracing::debug!("{}: `{}` is not implemented yet", d.location, d.key);
            }
            Ok(Applied::Unknown) => {
                warnings.push(warning(d, format!("unknown setting `{}`", d.key)));
            }
            Err(message) => warnings.push(warning(d, message)),
        }
    }

    Loaded {
        config,
        warnings,
        files,
    }
}

/// Applies a directive; file paths are resolved relative to the file they appear in.
fn apply(config: &mut Config, d: &Directive, kitty_mod: &str) -> Result<Applied, String> {
    let is_path = match d.key.as_str() {
        "background_image" => !matches!(d.value.as_str(), "" | "none"),
        "starship_config" => !matches!(d.value.as_str(), "" | "auto" | "builtin" | "user"),
        _ => false,
    };
    if is_path {
        let dir = d.location.file.parent().unwrap_or(Path::new("/"));
        let path = kitty_conf::resolve_path(&d.value, dir);
        return config.apply(&d.key, &path.to_string_lossy(), kitty_mod);
    }
    config.apply(&d.key, &d.value, kitty_mod)
}

fn warning(d: &Directive, message: String) -> Warning {
    Warning {
        location: Some(d.location.clone()),
        message,
    }
}

/// `fenstr config init`: writes the commented default config. Never overwrites.
pub fn init_config_file(paths: &ConfigPaths) -> io::Result<PathBuf> {
    let path = &paths.config_file;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    io::Write::write_all(&mut file, DEFAULT_CONF.as_bytes())?;
    Ok(path.clone())
}

/// Replaces fenstr.conf with `text` atomically (temp file + rename).
pub fn write_config_file(paths: &ConfigPaths, text: &str) -> io::Result<()> {
    let path = &paths.config_file;
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(".fenstr.conf.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Sets `key value` in fenstr.conf (for the settings menu). A missing file is created
/// with the commented defaults first.
pub fn set_setting(paths: &ConfigPaths, key: &str, value: &str) -> io::Result<()> {
    let current = match std::fs::read_to_string(&paths.config_file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => DEFAULT_CONF.to_owned(),
        Err(e) => return Err(e),
    };
    write_config_file(paths, &with_setting(&current, key, value))
}

/// Rewrites the last line setting `key` (the one that wins), or appends one; comments
/// (`# key value`) are left alone.
fn with_setting(text: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let line = format!("{key} {value}");
    match lines
        .iter()
        .rposition(|l| l.split_whitespace().next() == Some(key))
    {
        Some(i) => lines[i] = line,
        None => {
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            lines.push(String::new());
            lines.push(line);
        }
    }
    lines.join("\n") + "\n"
}

/// The configuration a fenstr.conf with this text gives.
#[cfg(test)]
pub fn load_text_for_tests(text: &str) -> Config {
    let paths = ConfigPaths {
        config_file: PathBuf::from("/t/fenstr.conf"),
        kitty_file: PathBuf::from("/t/kitty.conf"),
    };
    let text = text.to_owned();
    let loaded = load_with(&paths, &move |p: &Path| {
        if p == Path::new("/t/fenstr.conf") {
            Ok(text.clone())
        } else {
            Err(io::Error::from(io::ErrorKind::NotFound))
        }
    });
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    loaded.config
}

#[cfg(test)]
mod tests {
    use super::*;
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

    /// Uncomments the `# key value` lines of default.conf (prose lines start with `#:`).
    /// The documented `map` lines repeat the built-in shortcuts, so the defaults are
    /// cleared first to compare like with like.
    fn uncommented_defaults() -> String {
        let settings: Vec<&str> = DEFAULT_CONF
            .lines()
            .filter_map(|l| l.strip_prefix("# "))
            .collect();
        format!("clear_all_shortcuts yes\n{}", settings.join("\n"))
    }

    #[test]
    fn no_config_file_gives_defaults() {
        let loaded = load_with(&paths(), &fs(&[]));
        assert_eq!(loaded.config, Config::default());
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn default_conf_documents_the_real_defaults() {
        let text = uncommented_defaults();
        assert!(text.lines().count() > 20, "default.conf lost its settings");
        let loaded = load_with(&paths(), &fs(&[("/cfg/fenstr/fenstr.conf", &text)]));
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.config, Config::default());
    }

    #[test]
    fn unknown_and_invalid_settings_warn_but_load() {
        let loaded = load_with(
            &paths(),
            &fs(&[(
                "/cfg/fenstr/fenstr.conf",
                "font_size 14\nfont_sise 15\nforeground nope\nbackground_opacity 0.9\n",
            )]),
        );
        assert_eq!(loaded.config.font_size, 14.0);
        let messages: Vec<String> = loaded.warnings.iter().map(ToString::to_string).collect();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(messages[0].contains(":2:") && messages[0].contains("font_sise"));
        assert!(messages[1].contains(":3:"));
    }

    #[test]
    fn set_setting_rewrites_the_winning_line_or_appends() {
        let text = "# audio_visualizer no\nfont_size 13\naudio_visualizer no\n\n";
        assert_eq!(
            with_setting(text, "audio_visualizer", "yes"),
            "# audio_visualizer no\nfont_size 13\naudio_visualizer yes\n\n"
        );
        assert_eq!(
            with_setting("font_size 13\n\n", "audio_visualizer", "yes"),
            "font_size 13\n\naudio_visualizer yes\n"
        );
        let fresh = with_setting(DEFAULT_CONF, "audio_visualizer", "yes");
        assert!(fresh.starts_with(DEFAULT_CONF.trim_end()));
        assert!(load_text_for_tests(&fresh).audio_visualizer);
        assert!(
            !load_text_for_tests(&with_setting(&fresh, "audio_visualizer", "no")).audio_visualizer
        );
    }

    #[test]
    fn kitty_conf_is_never_read() {
        let files = [
            ("/cfg/kitty/kitty.conf", "font_size 15\n"),
            ("/cfg/fenstr/fenstr.conf", "import_kitty_config yes\n"),
        ];
        let loaded = load_with(&paths(), &fs(&files));
        assert_eq!(loaded.config, Config::default());
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.files, [PathBuf::from("/cfg/fenstr/fenstr.conf")]);
    }

    #[test]
    fn kitty_mod_applies_to_maps() {
        let loaded = load_with(
            &paths(),
            &fs(&[(
                "/cfg/fenstr/fenstr.conf",
                "map kitty_mod+n new_terminal\nkitty_mod ctrl+alt\n",
            )]),
        );
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let mods = super::super::keymap::Mods {
            ctrl: true,
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            loaded.config.keymap.lookup(mods, "n"),
            Some(super::super::keymap::Action::NewTerminal)
        );
    }

    #[test]
    fn background_image_is_relative_to_its_file() {
        let read = fs(&[
            (
                "/cfg/fenstr/fenstr.conf",
                "include themes/t.conf\nbackground_image wall.png\n",
            ),
            (
                "/cfg/fenstr/themes/t.conf",
                "background_image_layout scaled\n",
            ),
        ]);
        let loaded = load_with(&paths(), &read);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(
            loaded.config.background.image,
            Some(PathBuf::from("/cfg/fenstr/wall.png"))
        );
    }
}
