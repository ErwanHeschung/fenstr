//! Locating and loading configuration: built-in defaults, then (opt-in) kitty.conf
//! appearance settings, then the user's fenstr.conf.

use std::io;
use std::path::{Path, PathBuf};

use super::keymap::DEFAULT_KITTY_MOD;
use super::kitty_conf::{self, Directive, Warning};
use super::model::{Applied, Config, parse_import_flag, parse_kitty_mod};

/// The commented default configuration, written by `fenstr config init`.
pub const DEFAULT_CONF: &str = include_str!("../../assets/default.conf");

/// Settings taken from kitty.conf when `import_kitty_config yes`. Everything else in a
/// kitty.conf (shortcuts, layouts, kitty behavior) is kitty-specific and skipped.
fn is_kitty_import_key(key: &str) -> bool {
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
            | "background_tint"
            | "window_border_width"
            | "active_border_color"
            | "inactive_border_color"
            | "cursor_trail"
    ) || key
        .strip_prefix("color")
        .is_some_and(|n| n.parse::<u8>().is_ok())
}

#[derive(Debug, Clone)]
pub struct ConfigPaths {
    /// `$XDG_CONFIG_HOME/fenstr/fenstr.conf`
    pub config_file: PathBuf,
    /// `$KITTY_CONFIG_DIRECTORY/kitty.conf` or `$XDG_CONFIG_HOME/kitty/kitty.conf`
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

    // Settings that change how the rest is read; the last occurrence wins.
    let mut import_kitty = false;
    let mut kitty_mod = DEFAULT_KITTY_MOD.to_owned();
    for d in &user.directives {
        let result = match d.key.as_str() {
            "import_kitty_config" => parse_import_flag(&d.value).map(|v| import_kitty = v),
            "kitty_mod" => parse_kitty_mod(&d.value).map(|v| kitty_mod = v),
            _ => Ok(()),
        };
        if let Err(message) = result {
            warnings.push(warning(d, message));
        }
    }

    if import_kitty {
        let kitty = kitty_conf::load_file(&paths.kitty_file, read);
        warnings.extend(kitty.warnings);
        files.extend(kitty.files);
        for d in kitty
            .directives
            .iter()
            .filter(|d| is_kitty_import_key(&d.key))
        {
            if let Err(message) = apply(&mut config, d, &kitty_mod) {
                warnings.push(warning(d, message));
            }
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
        "starship_config" => !matches!(d.value.as_str(), "" | "builtin" | "user"),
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
    fn kitty_import_is_opt_in_and_appearance_only() {
        let kitty = "font_size 15\nforeground #111111\nscrollback_lines 5\nmap ctrl+x new_tab\n\
                     enabled_layouts splits\ninclude theme.conf\n";
        let files = [
            ("/cfg/kitty/kitty.conf", kitty),
            ("/cfg/kitty/theme.conf", "color1 #222222\n"),
        ];

        let off = load_with(&paths(), &fs(&files));
        assert_eq!(off.config, Config::default());

        let mut with_user = files.to_vec();
        with_user.push((
            "/cfg/fenstr/fenstr.conf",
            "import_kitty_config yes\nfont_size 13\n",
        ));
        let on = load_with(&paths(), &fs(&with_user));
        assert!(on.warnings.is_empty(), "{:?}", on.warnings);
        assert_eq!(
            on.config.font_size, 13.0,
            "fenstr.conf must win over kitty.conf"
        );
        assert_eq!(
            on.config.palette.foreground,
            super::super::theme::hex(0x111111)
        );
        assert_eq!(
            on.config.palette.indexed[1],
            super::super::theme::hex(0x222222)
        );
        assert_eq!(
            on.config.scrollback_lines,
            Config::default().scrollback_lines
        );
        assert_eq!(on.config.keymap, Config::default().keymap);
        assert!(on.files.contains(&PathBuf::from("/cfg/kitty/theme.conf")));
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
