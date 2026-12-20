//! Terminal colors. Built-in default is Catppuccin Mocha, matching the defaults in the
//! project guide. M3 will load these from `fenstr.conf` / kitty theme files.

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
    pub ansi: [Rgb; 16],
}

const fn hex(v: u32) -> Rgb {
    Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            foreground: hex(0xcdd6f4),
            background: hex(0x1e1e2e),
            cursor: hex(0xf5e0dc),
            ansi: [
                hex(0x45475a),
                hex(0xf38ba8),
                hex(0xa6e3a1),
                hex(0xf9e2af),
                hex(0x89b4fa),
                hex(0xf5c2e7),
                hex(0x94e2d5),
                hex(0xbac2de),
                hex(0x585b70),
                hex(0xf38ba8),
                hex(0xa6e3a1),
                hex(0xf9e2af),
                hex(0x89b4fa),
                hex(0xf5c2e7),
                hex(0x94e2d5),
                hex(0xa6adc8),
            ],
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
    /// Color for an alacritty color index: 0–255 (ANSI + 256-color cube + grays) and the
    /// named extras (foreground, background, cursor, dim variants).
    pub fn color(&self, index: usize) -> Rgb {
        match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let i = index - 16;
                let level = |v: usize| if v == 0 { 0 } else { (v * 40 + 55) as u8 };
                Rgb {
                    r: level(i / 36),
                    g: level((i / 6) % 6),
                    b: level(i % 6),
                }
            }
            232..=255 => {
                let v = ((index - 232) * 10 + 8) as u8;
                Rgb { r: v, g: v, b: v }
            }
            FOREGROUND | BRIGHT_FOREGROUND => self.foreground,
            BACKGROUND => self.background,
            CURSOR => self.cursor,
            DIM_BLACK..=DIM_WHITE => dim(self.ansi[index - DIM_BLACK]),
            DIM_FOREGROUND => dim(self.foreground),
            _ => self.foreground,
        }
    }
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
        assert_eq!(p.color(DIM_BLACK), dim(p.ansi[0]));
    }
}
