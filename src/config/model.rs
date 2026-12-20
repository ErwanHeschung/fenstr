//! Typed configuration with built-in defaults. M1 only carries what the terminal needs;
//! M3 adds the kitty.conf parser, the embedded `default.conf` and hot reload.

use super::theme::Palette;

/// Family name of the bundled font (`assets/fonts/`).
pub const BUNDLED_FONT_FAMILY: &str = "JetBrainsMono Nerd Font Mono";

#[derive(Debug, Clone)]
pub struct Config {
    pub font_family: String,
    pub font_size: f32,
    pub window_padding_width: f32,
    pub scrollback_lines: usize,
    /// `None` = user's `$SHELL`, fallback `/bin/bash`.
    pub shell: Option<String>,
    pub palette: Palette,
    pub sidebar_width: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_family: BUNDLED_FONT_FAMILY.to_owned(),
            font_size: 12.0,
            window_padding_width: 8.0,
            scrollback_lines: 10_000,
            shell: None,
            palette: Palette::default(),
            sidebar_width: 220.0,
        }
    }
}
