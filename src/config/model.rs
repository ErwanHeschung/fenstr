//! Typed configuration with built-in defaults, and interpretation of directives.

use std::path::PathBuf;

use alacritty_terminal::vte::ansi::{CursorShape, Rgb};

use super::keymap::{DEFAULT_KITTY_MOD, Keymap};
use super::theme::{Palette, hex, parse_color};
use crate::shell::integration::{PromptOptions, StarshipConfig};

/// Family name of the bundled font (`assets/fonts/`).
pub const BUNDLED_FONT_FAMILY: &str = "JetBrainsMono Nerd Font Mono";

/// kitty's unit for font sizes (and `Npt` lengths): 1pt = 4/3 px at 96 dpi.
pub const PX_PER_POINT: f32 = 4.0 / 3.0;

pub const MIN_FONT_SIZE: f32 = 4.0;
pub const MAX_FONT_SIZE: f32 = 72.0;

/// Keys from later milestones: accepted so documented settings never warn, but not
/// applied yet. (Empty since M8; kept for future keys.)
const NOT_YET_IMPLEMENTED: &[&str] = &[];

/// Commands rerun by themselves when a session is restored (`restore_auto`).
pub const DEFAULT_RESTORE_AUTO: &[&str] = &[
    "npm run dev",
    "pnpm dev",
    "vite",
    "docker compose up",
    "tail -f",
];

/// `restore_on_startup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreOnStartup {
    Yes,
    No,
    Ask,
}

/// kitty-only keys that appear in kitty theme files; silently ignored so themes load
/// unchanged.
fn is_kitty_theme_key(key: &str) -> bool {
    const EXACT: &[&str] = &[
        "url_color",
        "bell_border_color",
        "visual_bell_color",
        "wayland_titlebar_color",
        "macos_titlebar_color",
        "tab_bar_background",
        "tab_bar_margin_color",
        // kitty fine-tuning of features Fenstr has with fixed values.
        "cursor_trail_decay",
        "cursor_trail_start_threshold",
        "background_tint_gaps",
    ];
    EXACT.contains(&key)
        || key.starts_with("active_tab_")
        || key.starts_with("inactive_tab_")
        || key.starts_with("mark1_")
        || key.starts_with("mark2_")
        || key.starts_with("mark3_")
}

/// Space around the terminal grid, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Padding {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Padding {
    pub const fn uniform(v: f32) -> Self {
        Self {
            top: v,
            right: v,
            bottom: v,
            left: v,
        }
    }
}

/// How `background_image` fills the terminal (kitty names).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageLayout {
    /// Repeated at its natural size (kitty's default).
    Tiled,
    /// Stretched to the terminal size.
    Scaled,
    /// Natural size, centered.
    Centered,
    /// Scaled to cover the terminal, keeping its aspect ratio (kitty's `cscaled`).
    Cover,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Border {
    /// In pixels; 0 hides the border.
    pub width: f32,
    pub radius: f32,
    pub active: Rgb,
    pub inactive: Rgb,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Background {
    /// Opacity of the default background color (1 = opaque).
    pub opacity: f32,
    /// Ask the compositor to blur what is behind a translucent window (KDE and other
    /// compositors with a blur protocol; ignored elsewhere).
    pub blur: bool,
    pub image: Option<PathBuf>,
    pub image_layout: ImageLayout,
    pub image_opacity: f32,
    /// How much the background color is laid over the image (0–1), for readability.
    pub tint: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorMotion {
    /// Glide between distant cells instead of jumping.
    pub animation: bool,
    /// Higher is faster (exponential smoothing rate, per second).
    pub speed: f32,
    pub trail: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub font_family: String,
    pub font_size: f32,
    pub palette: Palette,
    pub cursor_shape: CursorShape,
    pub cursor_motion: CursorMotion,
    pub smooth_scroll: bool,
    pub window_padding: Padding,
    pub background: Background,
    pub border: Border,
    pub scrollback_lines: usize,
    /// `None` = user's `$SHELL`, fallback `/bin/bash`.
    pub shell: Option<String>,
    pub copy_on_select: bool,
    pub prompt: PromptOptions,
    /// Desktop notification when a terminal you aren't looking at needs you.
    pub notify_desktop: bool,
    /// How ctrl+click opens a file: `auto` (an installed editor at the line, else the
    /// default app), or a command with `{file}`, `{line}`, `{col}`.
    pub open_file_with: String,
    pub sidebar_width: f32,
    /// Most refreshes per second of a sidebar thumbnail.
    pub thumbnail_fps: u32,
    /// Bars in the title bar that move with the sound played (opt-in).
    pub audio_visualizer: bool,
    pub audio_visualizer_fps: u32,
    pub restore_on_startup: RestoreOnStartup,
    pub restore_auto: Vec<String>,
    /// Ask before closing the window while programs run in it.
    pub confirm_close: bool,
    pub keymap: Keymap,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_family: BUNDLED_FONT_FAMILY.to_owned(),
            font_size: 12.0,
            palette: Palette::default(),
            cursor_shape: CursorShape::Block,
            cursor_motion: CursorMotion {
                animation: true,
                speed: 28.0,
                trail: false,
            },
            smooth_scroll: false,
            window_padding: Padding::uniform(8.0),
            background: Background {
                opacity: 1.0,
                blur: false,
                image: None,
                image_layout: ImageLayout::Tiled,
                image_opacity: 1.0,
                tint: 0.0,
            },
            border: Border {
                width: 1.0,
                radius: 8.0,
                active: hex(0x89b4fa),
                inactive: hex(0x45475a),
            },
            scrollback_lines: 10_000,
            shell: None,
            copy_on_select: false,
            prompt: PromptOptions {
                use_starship: true,
                starship_config: StarshipConfig::Auto,
            },
            notify_desktop: true,
            open_file_with: "auto".into(),
            sidebar_width: 220.0,
            thumbnail_fps: 4,
            audio_visualizer: false,
            audio_visualizer_fps: 30,
            restore_on_startup: RestoreOnStartup::Ask,
            restore_auto: DEFAULT_RESTORE_AUTO
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            confirm_close: true,
            keymap: Keymap::default(),
        }
    }
}

/// What applying a directive did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    Set,
    /// Known key whose feature isn't implemented yet.
    NotYetImplemented,
    /// kitty-only key (themes, kitty.conf import): skipped on purpose.
    Ignored,
    Unknown,
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value.to_ascii_lowercase().as_str() {
        "yes" | "y" | "true" | "on" | "1" => Ok(true),
        "no" | "n" | "false" | "off" | "0" => Ok(false),
        _ => Err(format!("expected yes or no, got `{value}`")),
    }
}

fn parse_f32(value: &str, min: f32, max: f32) -> Result<f32, String> {
    let v: f32 = value
        .parse()
        .map_err(|_| format!("expected a number, got `{value}`"))?;
    if v.is_finite() && (min..=max).contains(&v) {
        Ok(v)
    } else {
        Err(format!("{value} is out of range ({min}–{max})"))
    }
}

/// A length in pixels: a bare number or `Npx`, or `Npt` (kitty's unit, 1pt = 4/3 px).
fn parse_length(value: &str, min: f32, max: f32) -> Result<f32, String> {
    let px = match value.strip_suffix("pt") {
        Some(pt) => parse_f32(pt, min / PX_PER_POINT, max / PX_PER_POINT)? * PX_PER_POINT,
        None => parse_f32(value.strip_suffix("px").unwrap_or(value), min, max)?,
    };
    Ok(px)
}

/// kitty's `cursor_trail` is a delay in milliseconds (0 = off); `yes`/`no` work too.
fn parse_trail(value: &str) -> Result<bool, String> {
    parse_bool(value).or_else(|_| {
        value
            .parse::<f32>()
            .map(|ms| ms > 0.0)
            .map_err(|_| format!("expected yes, no or a number, got `{value}`"))
    })
}

fn parse_layout(value: &str) -> Result<ImageLayout, String> {
    Ok(match value {
        "tiled" | "mirror-tiled" => ImageLayout::Tiled,
        "scaled" => ImageLayout::Scaled,
        "centered" | "clamped" => ImageLayout::Centered,
        "cscaled" | "cover" => ImageLayout::Cover,
        _ => {
            return Err(format!(
                "expected tiled, scaled, centered or cscaled, got `{value}`"
            ));
        }
    })
}

/// kitty `window_padding_width`: 1 to 4 values (top/right/bottom/left like CSS).
fn parse_padding(value: &str) -> Result<Padding, String> {
    let nums = value
        .split_whitespace()
        .map(|v| parse_length(v, 0.0, 200.0))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(match nums.as_slice() {
        [a] => Padding::uniform(*a),
        [v, h] => Padding {
            top: *v,
            right: *h,
            bottom: *v,
            left: *h,
        },
        [t, h, b] => Padding {
            top: *t,
            right: *h,
            bottom: *b,
            left: *h,
        },
        [t, r, b, l] => Padding {
            top: *t,
            right: *r,
            bottom: *b,
            left: *l,
        },
        _ => return Err("expected 1 to 4 numbers".into()),
    })
}

/// kitty ≥ 0.36 allows `font_family family="Name" style=…`; older files use the bare name.
fn parse_font_family(value: &str) -> Result<String, String> {
    let name = match value.strip_prefix("family=") {
        Some(rest) => match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..]
                .split(q)
                .next()
                .ok_or_else(|| format!("unterminated quote in `{value}`"))?,
            _ => rest.split_whitespace().next().unwrap_or(""),
        },
        None => value,
    };
    let name = name.trim();
    if name.is_empty() || name == "monospace" || name == "auto" {
        // kitty's "use the default" spellings.
        Ok(BUNDLED_FONT_FAMILY.to_owned())
    } else {
        Ok(name.to_owned())
    }
}

impl Config {
    /// Applies one setting. Errors describe an invalid value; the setting is left as is.
    pub fn apply(&mut self, key: &str, value: &str, kitty_mod: &str) -> Result<Applied, String> {
        match key {
            "font_family" => self.font_family = parse_font_family(value)?,
            "font_size" => self.font_size = parse_f32(value, MIN_FONT_SIZE, MAX_FONT_SIZE)?,
            "cursor_shape" => {
                self.cursor_shape = match value {
                    "block" => CursorShape::Block,
                    "beam" => CursorShape::Beam,
                    "underline" => CursorShape::Underline,
                    _ => return Err(format!("expected block, beam or underline, got `{value}`")),
                }
            }
            "window_padding_width" => self.window_padding = parse_padding(value)?,
            "cursor_animation" => self.cursor_motion.animation = parse_bool(value)?,
            "cursor_animation_speed" => self.cursor_motion.speed = parse_f32(value, 1.0, 200.0)?,
            "cursor_trail" => self.cursor_motion.trail = parse_trail(value)?,
            "smooth_scroll" => self.smooth_scroll = parse_bool(value)?,
            "background_opacity" => self.background.opacity = parse_f32(value, 0.0, 1.0)?,
            // kitty: blur radius, 0 = off. The compositor picks the radius.
            "background_blur" => {
                self.background.blur = parse_f32(value, 0.0, 1000.0)
                    .map_err(|_| format!("expected a number, got `{value}`"))?
                    > 0.0;
            }
            // The loader has already made the path absolute.
            "background_image" => {
                self.background.image = match value {
                    "" | "none" => None,
                    v => Some(PathBuf::from(v)),
                }
            }
            "background_image_layout" => self.background.image_layout = parse_layout(value)?,
            "background_image_opacity" => {
                self.background.image_opacity = parse_f32(value, 0.0, 1.0)?;
            }
            "background_tint" => self.background.tint = parse_f32(value, 0.0, 1.0)?,
            "window_border_width" => self.border.width = parse_length(value, 0.0, 20.0)?,
            "window_border_radius" => self.border.radius = parse_length(value, 0.0, 64.0)?,
            "active_border_color" => self.border.active = parse_color(value)?,
            "inactive_border_color" => self.border.inactive = parse_color(value)?,
            "scrollback_lines" => {
                self.scrollback_lines = value
                    .parse::<usize>()
                    .map_err(|_| format!("expected a whole number, got `{value}`"))?
                    .min(1_000_000);
            }
            "shell" => {
                self.shell = match value {
                    "" | "." => None,
                    v => Some(v.to_owned()),
                }
            }
            // kitty also accepts `clipboard` or a buffer name; anything but `no` copies.
            "copy_on_select" => {
                self.copy_on_select = match value {
                    "clipboard" => true,
                    v => parse_bool(v).unwrap_or(true),
                }
            }
            "use_starship" => self.prompt.use_starship = parse_bool(value)?,
            "notify_desktop" => self.notify_desktop = parse_bool(value)?,
            "open_file_with" => self.open_file_with = value.trim().to_owned(),
            "restore_on_startup" => {
                self.restore_on_startup = match value {
                    "ask" => RestoreOnStartup::Ask,
                    v => match parse_bool(v) {
                        Ok(true) => RestoreOnStartup::Yes,
                        Ok(false) => RestoreOnStartup::No,
                        Err(_) => return Err(format!("expected yes, no or ask, got `{value}`")),
                    },
                };
            }
            // `none` (or nothing) empties the list.
            "restore_auto" => {
                self.restore_auto = value
                    .split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "none")
                    .map(str::to_owned)
                    .collect();
            }
            // kitty takes a count (0 = never ask); any other number asks when programs run.
            "confirm_os_window_close" => {
                self.confirm_close = match value.parse::<i32>() {
                    Ok(n) => n != 0,
                    Err(_) => parse_bool(value)?,
                };
            }
            // The loader has already made a path absolute.
            "starship_config" => {
                self.prompt.starship_config = match value {
                    "" | "auto" => StarshipConfig::Auto,
                    "builtin" => StarshipConfig::Builtin,
                    "user" => StarshipConfig::User,
                    path => StarshipConfig::Path(PathBuf::from(path)),
                }
            }
            "sidebar_width" => self.sidebar_width = parse_f32(value, 80.0, 800.0)?,
            "thumbnail_fps" => self.thumbnail_fps = parse_f32(value, 1.0, 60.0)?.round() as u32,
            "audio_visualizer" => self.audio_visualizer = parse_bool(value)?,
            "audio_visualizer_fps" => {
                self.audio_visualizer_fps = parse_f32(value, 5.0, 60.0)?.round() as u32;
            }
            "map" => self.keymap.add_map(value, kitty_mod)?,
            "clear_all_shortcuts" => {
                if parse_bool(value)? {
                    self.keymap = Keymap::empty();
                }
            }
            // Consumed by the loader before directives are applied.
            "kitty_mod" => {}
            // Replaced by a one-time import (kitty_import.rs); still in older files.
            "import_kitty_config" => return Ok(Applied::Ignored),
            _ => {
                if self.palette.set(key, value)? {
                    return Ok(Applied::Set);
                }
                if NOT_YET_IMPLEMENTED.contains(&key) {
                    return Ok(Applied::NotYetImplemented);
                }
                if is_kitty_theme_key(key) {
                    return Ok(Applied::Ignored);
                }
                return Ok(Applied::Unknown);
            }
        }
        Ok(Applied::Set)
    }
}

/// Validates a `kitty_mod` value.
pub fn parse_kitty_mod(value: &str) -> Result<String, String> {
    super::keymap::KeyCombo::parse(&format!("{value}+a"), DEFAULT_KITTY_MOD)?;
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(c: &mut Config, key: &str, value: &str) -> Result<Applied, String> {
        c.apply(key, value, DEFAULT_KITTY_MOD)
    }

    #[test]
    fn applies_known_keys() {
        let mut c = Config::default();
        assert_eq!(apply(&mut c, "font_size", "13.5"), Ok(Applied::Set));
        assert_eq!(apply(&mut c, "cursor_shape", "beam"), Ok(Applied::Set));
        assert_eq!(apply(&mut c, "scrollback_lines", "20000"), Ok(Applied::Set));
        assert_eq!(
            apply(&mut c, "copy_on_select", "clipboard"),
            Ok(Applied::Set)
        );
        assert_eq!(apply(&mut c, "shell", "/usr/bin/fish"), Ok(Applied::Set));
        assert_eq!(c.font_size, 13.5);
        assert_eq!(c.cursor_shape, CursorShape::Beam);
        assert_eq!(c.scrollback_lines, 20_000);
        assert!(c.copy_on_select);
        assert_eq!(c.shell.as_deref(), Some("/usr/bin/fish"));
    }

    #[test]
    fn rejects_bad_values_without_changing_anything() {
        let mut c = Config::default();
        assert!(apply(&mut c, "font_size", "huge").is_err());
        assert!(apply(&mut c, "font_size", "500").is_err());
        assert!(apply(&mut c, "cursor_shape", "triangle").is_err());
        assert!(apply(&mut c, "foreground", "blue-ish").is_err());
        assert_eq!(c, Config::default());
    }

    #[test]
    fn visual_settings() {
        let mut c = Config::default();
        apply(&mut c, "background_opacity", "0.85").unwrap();
        apply(&mut c, "background_blur", "20").unwrap();
        apply(&mut c, "background_image_layout", "cscaled").unwrap();
        apply(&mut c, "background_tint", "0.3").unwrap();
        apply(&mut c, "window_border_width", "1.5pt").unwrap();
        apply(&mut c, "window_border_radius", "0").unwrap();
        apply(&mut c, "active_border_color", "#b4befe").unwrap();
        apply(&mut c, "cursor_trail", "1").unwrap();
        apply(&mut c, "cursor_animation", "no").unwrap();
        assert_eq!(c.background.opacity, 0.85);
        assert!(c.background.blur);
        assert_eq!(c.background.image_layout, ImageLayout::Cover);
        assert_eq!(c.background.tint, 0.3);
        assert_eq!(c.border.width, 2.0);
        assert_eq!(c.border.radius, 0.0);
        assert_eq!(c.border.active, hex(0xb4befe));
        assert!(c.cursor_motion.trail);
        assert!(!c.cursor_motion.animation);

        apply(&mut c, "background_image", "/tmp/bg.png").unwrap();
        assert_eq!(c.background.image, Some(PathBuf::from("/tmp/bg.png")));
        apply(&mut c, "background_image", "none").unwrap();
        assert_eq!(c.background.image, None);

        assert!(apply(&mut c, "background_opacity", "1.5").is_err());
        assert!(apply(&mut c, "background_image_layout", "zoomed").is_err());
        assert!(apply(&mut c, "cursor_trail", "maybe").is_err());
    }

    #[test]
    fn restore_settings() {
        let mut c = Config::default();
        assert_eq!(c.restore_on_startup, RestoreOnStartup::Ask);
        apply(&mut c, "restore_on_startup", "yes").unwrap();
        assert_eq!(c.restore_on_startup, RestoreOnStartup::Yes);
        assert!(apply(&mut c, "restore_on_startup", "maybe").is_err());
        apply(&mut c, "restore_auto", "cargo watch ; make serve;").unwrap();
        assert_eq!(c.restore_auto, ["cargo watch", "make serve"]);
        apply(&mut c, "restore_auto", "none").unwrap();
        assert!(c.restore_auto.is_empty());
        apply(&mut c, "confirm_os_window_close", "0").unwrap();
        assert!(!c.confirm_close);
        apply(&mut c, "confirm_os_window_close", "-1").unwrap();
        assert!(c.confirm_close);
    }

    #[test]
    fn padding_accepts_points() {
        let mut c = Config::default();
        apply(&mut c, "window_padding_width", "6pt 3px").unwrap();
        assert_eq!(c.window_padding.top, 8.0);
        assert_eq!(c.window_padding.left, 3.0);
    }

    #[test]
    fn classifies_other_keys() {
        let mut c = Config::default();
        assert_eq!(
            apply(&mut c, "active_tab_foreground", "#000000"),
            Ok(Applied::Ignored)
        );
        assert_eq!(
            apply(&mut c, "mark2_background", "#000000"),
            Ok(Applied::Ignored)
        );
        assert_eq!(apply(&mut c, "no_such_key", "1"), Ok(Applied::Unknown));
    }

    #[test]
    fn padding_follows_kitty_semantics() {
        assert_eq!(parse_padding("8"), Ok(Padding::uniform(8.0)));
        assert_eq!(
            parse_padding("12 14"),
            Ok(Padding {
                top: 12.0,
                right: 14.0,
                bottom: 12.0,
                left: 14.0
            })
        );
        assert_eq!(
            parse_padding("1 2 3 4"),
            Ok(Padding {
                top: 1.0,
                right: 2.0,
                bottom: 3.0,
                left: 4.0
            })
        );
        assert!(parse_padding("1 2 3 4 5").is_err());
    }

    #[test]
    fn font_family_accepts_new_kitty_syntax() {
        assert_eq!(
            parse_font_family(r#"family="JetBrainsMono Nerd Font Mono""#),
            Ok("JetBrainsMono Nerd Font Mono".into())
        );
        assert_eq!(
            parse_font_family("family='Fira Code' style=Retina"),
            Ok("Fira Code".into())
        );
        assert_eq!(parse_font_family("Iosevka Term"), Ok("Iosevka Term".into()));
        assert_eq!(
            parse_font_family("monospace"),
            Ok(BUNDLED_FONT_FAMILY.into())
        );
    }

    #[test]
    fn clear_all_shortcuts_empties_keymap() {
        let mut c = Config::default();
        assert_eq!(
            apply(&mut c, "clear_all_shortcuts", "yes"),
            Ok(Applied::Set)
        );
        assert_eq!(c.keymap, Keymap::empty());
    }
}
