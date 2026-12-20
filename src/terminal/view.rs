//! Full-size terminal view: paints a [`GridSnapshot`] and forwards input to the session.

use std::cell::Cell;
use std::rc::Rc;

use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::Rgb;
use gpui::prelude::*;
use gpui::{
    App, BorderStyle, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, Font,
    FontStyle, FontWeight, Hsla, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, NoAction, Pixels, Point, Rgba, ScrollEvent, ShapedLine,
    StrikethroughStyle, Task, TextAlign, TextRun, UnderlineStyle, Window, canvas, div, fill, font,
    point, px, quad, size, transparent_black,
};

use super::keys::{self, KeyInput, KeyModes};
use super::session::{
    CellStyle, CursorKind, GridSize, GridSnapshot, SelectionKind, SessionEvent, SnapCell,
    TerminalSession, ViewportPoint,
};
use crate::config::Config;
use crate::config::model::Padding;

const CONTEXT: &str = "Terminal";

/// Keys that gpui-component binds in the enclosing `Root` context (focus cycling, copy,
/// context menu) but that must reach the shell while a terminal is focused. A `NoAction`
/// binding in the deeper `Terminal` context masks them.
const PASSTHROUGH_KEYS: &[&str] = &["tab", "shift-tab", "ctrl-c", "shift-f10"];

pub fn init(cx: &mut App) {
    cx.bind_keys(
        PASSTHROUGH_KEYS
            .iter()
            .map(|k| KeyBinding::new(k, NoAction {}, Some(CONTEXT))),
    );
}

pub enum TerminalViewEvent {
    TitleChanged(String),
    Exited,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

#[derive(Debug, Clone, Copy)]
struct CellMetrics {
    width: Pixels,
    height: Pixels,
}

/// Where the grid was last painted, to map mouse positions to cells.
#[derive(Debug, Clone, Copy)]
struct Geometry {
    origin: Point<Pixels>,
    metrics: CellMetrics,
    cols: usize,
    rows: usize,
}

pub struct TerminalView {
    session: Rc<TerminalSession>,
    focus_handle: FocusHandle,
    font: Font,
    font_size: Pixels,
    padding: Padding,
    background: Hsla,
    copy_on_select: bool,
    metrics: Option<CellMetrics>,
    geometry: Rc<Cell<Option<Geometry>>>,
    /// A left-button drag selection is in progress.
    selecting: bool,
    /// Fractional wheel lines not yet applied.
    scroll_remainder: f32,
    _events: Task<()>,
}

fn hsla(c: Rgb) -> Hsla {
    Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: 1.0,
    }
    .into()
}

impl TerminalView {
    pub fn new(session: TerminalSession, config: &Config, cx: &mut Context<Self>) -> Self {
        let session = Rc::new(session);
        let events = session.events();
        let task = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let exited = event == SessionEvent::Exited;
                let alive = this
                    .update(cx, |view, cx| view.handle_session_event(event, cx))
                    .is_ok();
                if exited || !alive {
                    break;
                }
            }
        });

        Self {
            session,
            focus_handle: cx.focus_handle(),
            font: font(config.font_family.clone()),
            font_size: px(config.font_size),
            padding: config.window_padding,
            background: hsla(config.palette.background),
            copy_on_select: config.copy_on_select,
            metrics: None,
            geometry: Rc::new(Cell::new(None)),
            selecting: false,
            scroll_remainder: 0.0,
            _events: task,
        }
    }

    /// Applies a (re)loaded configuration to this terminal.
    pub fn apply_config(&mut self, config: &Config, cx: &mut Context<Self>) {
        self.font = font(config.font_family.clone());
        self.font_size = px(config.font_size);
        self.padding = config.window_padding;
        self.background = hsla(config.palette.background);
        self.copy_on_select = config.copy_on_select;
        self.metrics = None;
        self.session.set_palette(config.palette.clone());
        self.session
            .set_options(config.scrollback_lines, config.cursor_shape);
        cx.notify();
    }

    fn handle_session_event(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::Wakeup => {
                self.session.clear_dirty();
                cx.notify();
            }
            SessionEvent::Title(title) => cx.emit(TerminalViewEvent::TitleChanged(title)),
            SessionEvent::ResetTitle => {
                cx.emit(TerminalViewEvent::TitleChanged(String::new()));
            }
            // Visual/desktop bell comes with the status work (M6).
            SessionEvent::Bell => {}
            SessionEvent::Exited => cx.emit(TerminalViewEvent::Exited),
        }
    }

    fn metrics(&mut self, window: &Window, cx: &App) -> CellMetrics {
        if let Some(m) = self.metrics {
            return m;
        }
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&self.font);
        let width = cx
            .text_system()
            .advance(font_id, self.font_size, 'm')
            .map(|s| s.width)
            .unwrap_or(self.font_size * 0.6);
        let ascent = text_system.ascent(font_id, self.font_size);
        let descent = text_system.descent(font_id, self.font_size);
        let m = CellMetrics {
            width,
            height: (ascent + descent.abs()).ceil(),
        };
        self.metrics = Some(m);
        m
    }

    /// Copies the selection to the clipboard. Returns whether there was one.
    pub fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        match self.session.selection_text() {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            None => false,
        }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        let bracketed = self.session.mode().contains(TermMode::BRACKETED_PASTE);
        self.session.scroll_to_bottom();
        self.session.write(&keys::paste(text, bracketed));
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        // Super/Logo combinations belong to the desktop.
        if ks.modifiers.platform {
            return;
        }
        // e.g. AltGr: the modifiers produced the character, so send it as plain text.
        let as_text = event.prefer_character_input && ks.key_char.is_some();
        let input = KeyInput {
            key: &ks.key,
            text: ks.key_char.as_deref(),
            ctrl: ks.modifiers.control && !as_text,
            alt: ks.modifiers.alt && !as_text,
            shift: ks.modifiers.shift,
        };
        let modes = KeyModes {
            app_cursor: self.session.mode().contains(TermMode::APP_CURSOR),
        };
        if let Some(bytes) = keys::encode(&input, modes) {
            self.session.clear_selection();
            self.session.scroll_to_bottom();
            self.session.write(&bytes);
            cx.stop_propagation();
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let line_height = self.metrics.map_or(px(16.0), |m| m.height);
        self.scroll_remainder += event.delta.pixel_delta(line_height).y / line_height;
        let lines = self.scroll_remainder.trunc();
        if lines == 0.0 {
            return;
        }
        self.scroll_remainder -= lines;
        let lines = lines as i32;

        let mode = self.session.mode();
        if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            // Full-screen apps (less, man, vim) get arrow keys instead of scrollback.
            let modes = KeyModes {
                app_cursor: mode.contains(TermMode::APP_CURSOR),
            };
            let key = if lines > 0 { "up" } else { "down" };
            let input = KeyInput {
                key,
                ..KeyInput::default()
            };
            if let Some(seq) = keys::encode(&input, modes) {
                self.session
                    .write(&seq.repeat(lines.unsigned_abs() as usize));
            }
        } else {
            self.session.scroll(lines);
            cx.notify();
        }
    }

    /// Cell under a window position, clamped to the grid.
    fn viewport_point(&self, position: Point<Pixels>) -> Option<ViewportPoint> {
        let g = self.geometry.get()?;
        let x = (position.x - g.origin.x) / g.metrics.width;
        let y = (position.y - g.origin.y) / g.metrics.height;
        let clamp = |v: f32, len: usize| (v.floor().max(0.0) as usize).min(len.saturating_sub(1));
        Some(ViewportPoint {
            row: clamp(y, g.rows),
            col: clamp(x, g.cols),
            right_half: x >= 0.0 && x.fract() >= 0.5,
        })
    }

    fn on_left_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let Some(at) = self.viewport_point(event.position) else {
            return;
        };
        if event.modifiers.shift && event.click_count == 1 && self.session.has_selection() {
            self.session.update_selection(at);
        } else {
            let kind = match event.click_count {
                0 | 1 => SelectionKind::Simple,
                2 => SelectionKind::Word,
                _ => SelectionKind::Line,
            };
            self.session.start_selection(at, kind);
        }
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some(at) = self.viewport_point(event.position) {
            self.session.update_selection(at);
            cx.notify();
        }
    }

    /// End of a drag: selected text goes to the primary selection (and the clipboard
    /// with `copy_on_select`).
    fn finish_selection(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.selecting) {
            return;
        }
        if let Some(text) = self.session.selection_text() {
            cx.write_to_primary(ClipboardItem::new_string(text.clone()));
            if self.copy_on_select {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }
    }

    fn on_middle_down(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Everything computed in prepaint and consumed in paint.
struct Prepared {
    snapshot: GridSnapshot,
    lines: Vec<(usize, ShapedLine)>,
    origin: Point<Pixels>,
    metrics: CellMetrics,
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let metrics = self.metrics(window, cx);
        let session = self.session.clone();
        let geometry = self.geometry.clone();
        let focused = self.focus_handle.is_focused(window);
        let base_font = self.font.clone();
        let font_size = self.font_size;
        let padding = self.padding;

        div()
            .id("terminal")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(self.background)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_left_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.finish_selection(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.finish_selection(cx)),
            )
            .child(
                canvas(
                    move |bounds, window, _| {
                        let grid = grid_size(bounds, padding, metrics);
                        session.resize(grid);
                        let snapshot = session.snapshot(focused);
                        let lines = shape_rows(&snapshot, &base_font, font_size, metrics, window);
                        let origin = point(
                            bounds.origin.x + px(padding.left),
                            bounds.origin.y + px(padding.top),
                        );
                        geometry.set(Some(Geometry {
                            origin,
                            metrics,
                            cols: snapshot.cols,
                            rows: snapshot.rows,
                        }));
                        Prepared {
                            snapshot,
                            lines,
                            origin,
                            metrics,
                        }
                    },
                    |_, prepared, window, cx| paint_grid(prepared, window, cx),
                )
                .size_full(),
            )
    }
}

fn grid_size(bounds: Bounds<Pixels>, padding: Padding, m: CellMetrics) -> GridSize {
    let fit = |avail: Pixels, cell: Pixels| (avail / cell).floor().clamp(1.0, f32::from(u16::MAX));
    let width = bounds.size.width - px(padding.left + padding.right);
    let height = bounds.size.height - px(padding.top + padding.bottom);
    GridSize {
        cols: fit(width, m.width).max(2.0) as u16,
        rows: fit(height, m.height) as u16,
        cell_width: f32::from(m.width).round() as u16,
        cell_height: f32::from(m.height).round() as u16,
    }
}

fn run_font(base: &Font, style: CellStyle) -> Font {
    let mut f = base.clone();
    if style.bold {
        f.weight = FontWeight::BOLD;
    }
    if style.italic {
        f.style = FontStyle::Italic;
    }
    f
}

/// Shapes each non-empty row as one line. `force_width` pins every glyph to the cell grid
/// (combining marks stay attached), so a row is one shaping call regardless of styles.
fn shape_rows(
    snapshot: &GridSnapshot,
    base_font: &Font,
    font_size: Pixels,
    metrics: CellMetrics,
    window: &Window,
) -> Vec<(usize, ShapedLine)> {
    let mut lines = Vec::new();
    for (row, cells) in snapshot
        .cells
        .chunks(snapshot.cols.max(1))
        .take(snapshot.rows)
        .enumerate()
    {
        let visible = |c: &SnapCell| {
            c.c != ' ' || c.zerowidth.is_some() || c.style.underline || c.style.strikeout
        };
        let Some(last) = cells.iter().rposition(visible) else {
            continue;
        };

        let mut text = String::with_capacity(last + 1);
        let mut runs: Vec<TextRun> = Vec::new();
        let mut run_key: Option<(Rgb, CellStyle)> = None;
        for cell in &cells[..=last] {
            let start = text.len();
            text.push(cell.c);
            if let Some(zw) = &cell.zerowidth {
                text.extend(zw.iter());
            }
            let len = text.len() - start;
            let key = (cell.fg, cell.style);
            match runs.last_mut() {
                Some(run) if run_key == Some(key) => run.len += len,
                _ => {
                    let color = hsla(cell.fg);
                    runs.push(TextRun {
                        len,
                        font: run_font(base_font, cell.style),
                        color,
                        background_color: None,
                        underline: cell.style.underline.then_some(UnderlineStyle {
                            thickness: px(1.0),
                            color: Some(color),
                            wavy: false,
                        }),
                        strikethrough: cell.style.strikeout.then_some(StrikethroughStyle {
                            thickness: px(1.0),
                            color: Some(color),
                        }),
                    });
                    run_key = Some(key);
                }
            }
        }
        let line =
            window
                .text_system()
                .shape_line(text.into(), font_size, &runs, Some(metrics.width));
        lines.push((row, line));
    }
    lines
}

fn paint_grid(prepared: Prepared, window: &mut Window, cx: &mut App) {
    let Prepared {
        snapshot,
        lines,
        origin,
        metrics,
    } = prepared;
    let (w, h) = (metrics.width, metrics.height);
    let cell_origin =
        |row: usize, col: usize| point(origin.x + w * col as f32, origin.y + h * row as f32);

    // Explicit backgrounds only, merged into horizontal runs. Default-bg cells paint
    // nothing so the window background (and later the background image) shows through.
    for (row, cells) in snapshot
        .cells
        .chunks(snapshot.cols.max(1))
        .take(snapshot.rows)
        .enumerate()
    {
        let mut col = 0;
        while col < cells.len() {
            let Some(bg) = cells[col].bg else {
                col += 1;
                continue;
            };
            let start = col;
            while col < cells.len() && cells[col].bg == Some(bg) {
                col += 1;
            }
            let bounds = Bounds::new(cell_origin(row, start), size(w * (col - start) as f32, h));
            window.paint_quad(fill(bounds, hsla(bg)));
        }
    }

    if let Some(cursor) = snapshot.cursor {
        let at = cell_origin(cursor.row, cursor.col);
        let width = if cursor.wide { w * 2.0 } else { w };
        let color = hsla(cursor.color);
        let thin = px(2.0);
        let quad_ = match cursor.kind {
            CursorKind::Block => fill(Bounds::new(at, size(width, h)), color),
            CursorKind::HollowBlock => quad(
                Bounds::new(at, size(width, h)),
                px(0.0),
                transparent_black(),
                px(1.0),
                color,
                BorderStyle::Solid,
            ),
            CursorKind::Beam => fill(Bounds::new(at, size(thin, h)), color),
            CursorKind::Underline => fill(
                Bounds::new(point(at.x, at.y + h - thin), size(width, thin)),
                color,
            ),
        };
        window.paint_quad(quad_);
    }

    for (row, line) in lines {
        if let Err(e) = line.paint(cell_origin(row, 0), h, TextAlign::Left, None, window, cx) {
            tracing::warn!("text paint failed: {e:#}");
        }
    }
}
