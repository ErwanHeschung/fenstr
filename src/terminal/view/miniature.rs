//! A terminal drawn small, for its sidebar thumbnail: the live screen painted by the
//! same code as the full view (text, colors, styles, Powerline and box glyphs, cursor,
//! background image), with every size scaled down to fit.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{Font, IntoElement, Pixels, RenderImage, canvas, div, point};

use super::cell_text::GlyphCache;
use super::{CellMetrics, Look, Prepared, TerminalView, hsla, paint_image_layer, paint_layers};
use crate::config::model::ImageLayout;
use crate::terminal::cursor::CellPos;
use crate::terminal::session::{CursorKind, GridSnapshot};

/// What a thumbnail needs to draw its terminal like the view does.
#[derive(Clone)]
pub struct Miniature {
    snapshot: GridSnapshot,
    font: Font,
    font_size: Pixels,
    metrics: CellMetrics,
    image: Option<Arc<RenderImage>>,
    image_layout: ImageLayout,
    image_opacity: f32,
    tint: f32,
    /// The terminal's thumbnail glyph cache (not part of what is drawn).
    glyphs: Rc<RefCell<GlyphCache>>,
}

impl PartialEq for Miniature {
    fn eq(&self, other: &Self) -> bool {
        let same_image = match (&self.image, &other.image) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same_image
            && self.snapshot == other.snapshot
            && self.font == other.font
            && self.font_size == other.font_size
            && self.metrics == other.metrics
            && self.image_layout == other.image_layout
            && self.image_opacity == other.image_opacity
            && self.tint == other.tint
    }
}

impl Miniature {
    /// Height / width of the terminal's grid.
    pub fn aspect(&self) -> f32 {
        let width = self.metrics.width * self.snapshot.cols as f32;
        let height = self.metrics.height * self.snapshot.rows as f32;
        if width > Pixels::ZERO {
            height / width
        } else {
            0.0
        }
    }

    /// The thumbnail's content; fills its parent, which sets the size.
    pub fn render(self) -> impl IntoElement {
        let background = hsla(self.snapshot.background);
        let Self {
            mut snapshot,
            font,
            font_size,
            metrics,
            image,
            image_layout,
            image_opacity,
            tint,
            glyphs,
        } = self;
        let grid_width = metrics.width * snapshot.cols as f32;
        let grid_height = metrics.height * snapshot.rows as f32;
        let scale_for = move |bounds: gpui::Bounds<Pixels>| {
            if grid_width <= Pixels::ZERO || grid_height <= Pixels::ZERO {
                return 0.0;
            }
            (bounds.size.width / grid_width).min(bounds.size.height / grid_height)
        };

        let image_layer = image.map(|image| {
            div().absolute().inset_0().opacity(image_opacity).child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), window, _| {
                        let zoom = scale_for(bounds);
                        paint_image_layer(bounds, &image, image_layout, Pixels::ZERO, zoom, window);
                    },
                )
                .size_full(),
            )
        });
        let tint_layer = (image_layer.is_some() && tint > 0.0)
            .then(|| div().absolute().inset_0().bg(background.opacity(tint)));

        // A block cursor shows the character under it in the cursor text color.
        if let Some(c) = snapshot.cursor
            && c.kind == CursorKind::Block
            && let Some(cell) = snapshot.cell_mut(c.row, c.col)
        {
            cell.fg = c.text_color;
        }
        let grid = canvas(
            move |bounds, _, _| {
                let scale = scale_for(bounds);
                let metrics = CellMetrics {
                    width: metrics.width * scale,
                    height: metrics.height * scale,
                };
                glyphs
                    .borrow_mut()
                    .prepare(&font, font_size * scale, metrics.width);
                let cursor_pos = snapshot.cursor.map_or_else(CellPos::default, |c| CellPos {
                    col: c.col as f32,
                    row: c.row as f32,
                });
                Prepared {
                    snapshot,
                    glyphs,
                    origin: point(bounds.origin.x, bounds.origin.y),
                    metrics,
                    shift: 0.0,
                    cursor_pos,
                    trail: None,
                    prompt_mark: None,
                    prompt_mark_color: gpui::transparent_black(),
                    search_colors: (gpui::transparent_black(), gpui::transparent_black()),
                    link_underline: Vec::new(),
                    link_color: gpui::transparent_black(),
                    clip: None,
                }
            },
            |_, prepared, window, _| paint_layers(prepared, window),
        )
        .size_full();

        div()
            .relative()
            .size_full()
            .bg(background)
            .children(image_layer)
            .children(tint_layer)
            .child(div().absolute().inset_0().child(grid))
    }
}

impl TerminalView {
    pub fn miniature(&self, cx: &gpui::App) -> Option<Miniature> {
        let metrics = self
            .metrics
            .unwrap_or_else(|| super::cell_metrics(&self.look, cx));
        let Look {
            font,
            font_size,
            image_layout,
            image_opacity,
            tint,
            ..
        } = self.look.clone();
        Some(Miniature {
            snapshot: self.session.live_snapshot(),
            font,
            font_size,
            metrics,
            image: self.image.clone(),
            image_layout,
            image_opacity,
            tint,
            glyphs: self.mini_glyphs.clone(),
        })
    }
}
