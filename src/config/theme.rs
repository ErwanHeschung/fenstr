//! Terminal colors. Built-in default is Catppuccin Mocha. kitty theme files set the same
//! keys (`foreground`, `background`, `color0`–`color255`, `cursor`, `selection_*`).

use alacritty_terminal::vte::ansi::Rgb;

/// Indices used by alacritty for the non-ANSI named colors (`NamedColor as usize`).
const FOREGROUND: usize = 256;
const BACKGROUND: usize = 257;
const CURSOR: usize = 258;
const DIM_BLACK: usize = 259;
const DIM_WHITE: usize = 266;
const BRIGHT_FOREGROUND: usize = 267;
const DIM_FOREGROUND: usize = 268;

/// Brightness factor for SGR 2 (dim) colors.
const DIM_FACTOR: f32 = 0.66;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// Text under a block cursor. `None` = the cell's background.
    pub cursor_text: Option<Rgb>,
    /// `None` = keep the cell's own foreground.
    pub selection_foreground: Option<Rgb>,
    pub selection_background: Rgb,
    /// color0–color255.
    pub indexed: [Rgb; 256],
}

pub const fn hex(v: u32) -> Rgb {
    Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    }
}

const MOCHA_ANSI: [u32; 16] = [
    0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de, 0x585b70,
    0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
];

/// xterm 256-color table entries 16–255 (6×6×6 cube + 24 grays).
fn xterm_color(index: usize) -> Rgb {
    if index < 232 {
        let i = index - 16;
        let level = |v: usize| if v == 0 { 0 } else { (v * 40 + 55) as u8 };
        Rgb {
            r: level(i / 36),
            g: level((i / 6) % 6),
            b: level(i % 6),
        }
    } else {
        let v = ((index - 232) * 10 + 8) as u8;
        Rgb { r: v, g: v, b: v }
    }
}

impl Default for Palette {
    fn default() -> Self {
        let mut indexed = [Rgb::default(); 256];
        for (i, c) in indexed.iter_mut().enumerate() {
            *c = match MOCHA_ANSI.get(i) {
                Some(v) => hex(*v),
                None => xterm_color(i),
            };
        }
        Self {
            foreground: hex(0xcdd6f4),
            background: hex(0x1e1e2e),
            cursor: hex(0xf5e0dc),
            cursor_text: Some(hex(0x1e1e2e)),
            selection_foreground: Some(hex(0x1e1e2e)),
            selection_background: hex(0xf5e0dc),
            indexed,
        }
    }
}

pub fn dim(c: Rgb) -> Rgb {
    let f = |v: u8| (f32::from(v) * DIM_FACTOR) as u8;
    Rgb {
        r: f(c.r),
        g: f(c.g),
        b: f(c.b),
    }
}

impl Palette {
    /// Color for an alacritty color index: 0–255 and the named extras (foreground,
    /// background, cursor, dim variants).
    pub fn color(&self, index: usize) -> Rgb {
        match index {
            0..=255 => self.indexed[index],
            FOREGROUND | BRIGHT_FOREGROUND => self.foreground,
            BACKGROUND => self.background,
            CURSOR => self.cursor,
            DIM_BLACK..=DIM_WHITE => dim(self.indexed[index - DIM_BLACK]),
            DIM_FOREGROUND => dim(self.foreground),
            _ => self.foreground,
        }
    }

    /// Sets a color key (`foreground`, `color12`, `selection_background`, …). Returns
    /// `Ok(false)` if the key is not a color key.
    pub fn set(&mut self, key: &str, value: &str) -> Result<bool, String> {
        let optional = |value: &str| -> Result<Option<Rgb>, String> {
            match value {
                "none" | "background" => Ok(None),
                v => parse_color(v).map(Some),
            }
        };
        match key {
            "foreground" => self.foreground = parse_color(value)?,
            "background" => self.background = parse_color(value)?,
            "cursor" => self.cursor = parse_color(value)?,
            "cursor_text_color" => self.cursor_text = optional(value)?,
            "selection_foreground" => self.selection_foreground = optional(value)?,
            "selection_background" => self.selection_background = parse_color(value)?,
            _ => match key.strip_prefix("color").map(str::parse::<usize>) {
                Some(Ok(i)) if i < 256 => self.indexed[i] = parse_color(value)?,
                _ => return Ok(false),
            },
        }
        Ok(true)
    }
}

/// `#rgb`, `#rrggbb`, or X11 `rgb:r/g/b` (1–4 hex digits per channel).
pub fn parse_color(value: &str) -> Result<Rgb, String> {
    let bad = || format!("invalid color `{value}` (expected #rrggbb)");
    let hex_digits = |s: &str| s.chars().all(|c| c.is_ascii_hexdigit());
    if let Some(h) = value.strip_prefix('#') {
        if !hex_digits(h) {
            return Err(bad());
        }
        return match h.len() {
            3 => {
                let v = u32::from_str_radix(h, 16).map_err(|_| bad())?;
                let expand = |n: u32| ((n & 0xf) * 0x11) as u8;
                Ok(Rgb {
                    r: expand(v >> 8),
                    g: expand(v >> 4),
                    b: expand(v),
                })
            }
            6 => u32::from_str_radix(h, 16).map(hex).map_err(|_| bad()),
            _ => Err(bad()),
        };
    }
    if let Some(spec) = value.strip_prefix("rgb:") {
        let channels: Vec<&str> = spec.split('/').collect();
        if channels.len() != 3 {
            return Err(bad());
        }
        let mut out = [0u8; 3];
        for (slot, ch) in out.iter_mut().zip(channels) {
            if ch.is_empty() || ch.len() > 4 || !hex_digits(ch) {
                return Err(bad());
            }
            let v = u32::from_str_radix(ch, 16).map_err(|_| bad())?;
            let max = (1u32 << (4 * ch.len())) - 1;
            *slot = (v * 255 / max) as u8;
        }
        return Ok(Rgb {
            r: out[0],
            g: out[1],
            b: out[2],
        });
    }
    Err(bad())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_and_grays() {
        let p = Palette::default();
        assert_eq!(p.color(16), hex(0x000000));
        assert_eq!(p.color(231), hex(0xffffff));
        assert_eq!(p.color(196), hex(0xff0000));
        assert_eq!(p.color(232), hex(0x080808));
        assert_eq!(p.color(255), hex(0xeeeeee));
    }

    #[test]
    fn named_extras() {
        let p = Palette::default();
        assert_eq!(p.color(FOREGROUND), p.foreground);
        assert_eq!(p.color(BACKGROUND), p.background);
        assert_eq!(p.color(DIM_BLACK), dim(p.indexed[0]));
    }

    #[test]
    fn parses_color_syntaxes() {
        assert_eq!(parse_color("#1e1e2e"), Ok(hex(0x1e1e2e)));
        assert_eq!(parse_color("#fa0"), Ok(hex(0xffaa00)));
        assert_eq!(parse_color("rgb:ff/80/00"), Ok(hex(0xff8000)));
        assert_eq!(parse_color("rgb:ffff/0/8"), Ok(hex(0xff0088)));
        assert!(parse_color("red").is_err());
        assert!(parse_color("#12345").is_err());
        assert!(parse_color("#gggggg").is_err());
    }

    #[test]
    fn sets_theme_keys() {
        let mut p = Palette::default();
        assert_eq!(p.set("color200", "#010203"), Ok(true));
        assert_eq!(p.indexed[200], hex(0x010203));
        assert_eq!(p.set("selection_foreground", "none"), Ok(true));
        assert_eq!(p.selection_foreground, None);
        assert_eq!(p.set("color256", "#000000"), Ok(false));
        assert_eq!(p.set("font_size", "12"), Ok(false));
        assert!(p.set("background", "nope").is_err());
    }
}
