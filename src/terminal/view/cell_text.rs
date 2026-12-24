//! Cell text painted glyph by glyph, like Alacritty, kitty or Ghostty do, instead of
//! shaping each row as a line.
//!
//! Shaping a row costs ~115 µs (font fallback, runs, the whole shaper) and GPUI only
//! keeps the previous frame's lines: a full-screen TUI (btop, vim scrolling, `cat`)
//! paid 6–7 ms per frame for its text, 40 % of a 60 Hz frame. Here each distinct cell
//! text (character + combining marks, bold/italic) is shaped **once**, alone, and its
//! glyphs kept; then every cell paints its glyphs at its own grid position. Shaping
//! alone still gives font fallback, emoji and combining marks; ligatures across cells
//! were already off (glyphs are pinned to the grid).
//!
//! All cells share the primary font's baseline, so a fallback glyph (emoji, CJK) no
//! longer moves its row's text.

use std::collections::HashMap;

use gpui::{
    Font, FontId, GlyphId, Pixels, Point, StrikethroughStyle, TextRun, UnderlineStyle, Window,
    point, px,
};

use super::run_font;
use crate::terminal::session::{CellStyle, SnapCell};

/// One glyph of a cell, relative to the cell's baseline origin.
#[derive(Debug, Clone, Copy)]
pub struct CellGlyph {
    pub font_id: FontId,
    pub id: GlyphId,
    pub offset: Point<Pixels>,
    pub emoji: bool,
}

/// Bold and italic: the only styles that change the font.
fn style_index(style: CellStyle) -> usize {
    usize::from(style.bold) | usize::from(style.italic) << 1
}

/// Glyphs for each distinct cell text, for one font at one size.
pub struct GlyphCache {
    font: Font,
    size: Pixels,
    cell_width: Pixels,
    /// ASCII without combining marks: indexed by `char * 4 + style`, no hashing.
    ascii: Vec<Option<Box<[CellGlyph]>>>,
    chars: HashMap<(char, usize), Box<[CellGlyph]>>,
    /// Cells with combining marks.
    clusters: HashMap<(String, usize), Box<[CellGlyph]>>,
    /// Primary font metrics: where the baseline sits in a cell.
    ascent: Pixels,
    descent: Pixels,
    measured: bool,
}

impl Default for GlyphCache {
    fn default() -> Self {
        Self {
            font: gpui::font(""),
            size: Pixels::ZERO,
            cell_width: Pixels::ZERO,
            ascii: Vec::new(),
            chars: HashMap::new(),
            clusters: HashMap::new(),
            ascent: Pixels::ZERO,
            descent: Pixels::ZERO,
            measured: false,
        }
    }
}

impl GlyphCache {
    /// Starts over when the font, its size or the cell width changed.
    pub fn prepare(&mut self, font: &Font, size: Pixels, cell_width: Pixels) {
        if self.font != *font || self.size != size || self.cell_width != cell_width {
            *self = Self {
                font: font.clone(),
                size,
                cell_width,
                ascii: vec![None; 128 * 4],
                ..Self::default()
            };
        }
    }

    fn shape(
        &self,
        text: &str,
        style: CellStyle,
        window: &Window,
    ) -> (Box<[CellGlyph]>, Pixels, Pixels) {
        let run = TextRun {
            len: text.len(),
            font: run_font(&self.font, style),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(
            text.to_owned().into(),
            self.size,
            &[run],
            Some(self.cell_width),
        );
        let glyphs = line
            .runs
            .iter()
            .flat_map(|run| {
                run.glyphs.iter().map(|g| CellGlyph {
                    font_id: run.font_id,
                    id: g.id,
                    offset: g.position,
                    emoji: g.is_emoji,
                })
            })
            .collect();
        (glyphs, line.ascent, line.descent)
    }

    /// Ascent and descent of the primary font (what a row of plain text used).
    fn measure(&mut self, window: &Window) {
        if !self.measured {
            let (_, ascent, descent) = self.shape("M", CellStyle::default(), window);
            self.ascent = ascent;
            self.descent = descent;
            self.measured = true;
        }
    }

    /// The glyphs of a cell (empty for a blank one).
    pub fn glyphs(&mut self, cell: &SnapCell, window: &Window) -> &[CellGlyph] {
        let style = style_index(cell.style);
        if let Some(marks) = &cell.zerowidth {
            let mut text = String::with_capacity(4 * (marks.len() + 1));
            text.push(cell.c);
            text.extend(marks.iter());
            let key = (text, style);
            if !self.clusters.contains_key(&key) {
                let glyphs = self.shape(&key.0, cell.style, window).0;
                self.clusters.insert(key.clone(), glyphs);
            }
            return &self.clusters[&key];
        }
        if cell.c.is_ascii() {
            let i = cell.c as usize * 4 + style;
            if self.ascii[i].is_none() {
                let mut buf = [0; 4];
                self.ascii[i] = Some(
                    self.shape(cell.c.encode_utf8(&mut buf), cell.style, window)
                        .0,
                );
            }
            return self.ascii[i].as_deref().unwrap_or_default();
        }
        let key = (cell.c, style);
        if !self.chars.contains_key(&key) {
            let mut buf = [0; 4];
            let glyphs = self
                .shape(cell.c.encode_utf8(&mut buf), cell.style, window)
                .0;
            self.chars.insert(key, glyphs);
        }
        &self.chars[&key]
    }

    pub fn size(&self) -> Pixels {
        self.size
    }

    /// Where, from a cell's top, the baseline, underline and strikethrough go.
    pub fn lines(&mut self, cell_height: Pixels, window: &Window) -> TextLines {
        self.measure(window);
        let padding_top = (cell_height - self.ascent - self.descent) / 2.0;
        let baseline = padding_top + self.ascent;
        TextLines {
            baseline,
            underline: gpui::underline_y_offset(cell_height, self.ascent, self.descent),
            // GPUI's own strikethrough position for a line.
            strikethrough: (self.ascent * 0.5 + baseline) * 0.5,
        }
    }
}

/// Vertical offsets inside a cell.
#[derive(Debug, Clone, Copy)]
pub struct TextLines {
    pub baseline: Pixels,
    pub underline: Pixels,
    pub strikethrough: Pixels,
}

/// Paints a row's underlines and strikethroughs, merged over runs of the same color.
pub fn paint_decorations(
    cells: &[SnapCell],
    origin: Point<Pixels>,
    cell_width: Pixels,
    lines: TextLines,
    hsla: impl Fn(alacritty_terminal::vte::ansi::Rgb) -> gpui::Hsla,
    window: &mut Window,
) {
    for (strike, y) in [(false, lines.underline), (true, lines.strikethrough)] {
        let on = |c: &SnapCell| {
            if strike {
                c.style.strikeout
            } else {
                c.style.underline
            }
        };
        let mut col = 0;
        while col < cells.len() {
            if !on(&cells[col]) {
                col += 1;
                continue;
            }
            let (start, fg) = (col, cells[col].fg);
            while col < cells.len() && on(&cells[col]) && cells[col].fg == fg {
                col += 1;
            }
            let at = point(origin.x + cell_width * start as f32, origin.y + y);
            let width = cell_width * (col - start) as f32;
            let color = hsla(fg);
            if strike {
                window.paint_strikethrough(
                    at,
                    width,
                    &StrikethroughStyle {
                        thickness: px(1.0),
                        color: Some(color),
                    },
                );
            } else {
                window.paint_underline(
                    at,
                    width,
                    &UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(color),
                        wavy: false,
                    },
                );
            }
        }
    }
}
