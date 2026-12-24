//! Full-size terminal view: paints a [`GridSnapshot`] and forwards input to the session.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::Rgb;
use gpui::prelude::*;
use gpui::{
    App, BorderStyle, Bounds, ClipboardItem, ContentMask, Context, Corners, EventEmitter,
    FocusHandle, Focusable, Font, FontStyle, FontWeight, Hsla, KeyBinding, KeyDownEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, NoAction, PathBuilder, Pixels,
    Point, RenderImage, Rgba, ScrollEvent, ShapedLine, Size, StrikethroughStyle, Subscription,
    Task, TextAlign, TextRun, UnderlineStyle, Window, canvas, div, fill, font, point, px, quad,
    size, transparent_black,
};

use super::cursor::{CellPos, CursorAnimator, convex_hull};
use super::glyphs::{self, Shape};
use super::keys::{self, KeyInput, KeyModes};
use super::mouse;
use super::session::{
    CellStyle, CursorKind, GridSize, GridSnapshot, SelectionKind, SessionEvent, SnapCell,
    TerminalSession, ViewportPoint,
};
use crate::chrome;
use crate::config::Config;
use crate::config::model::{Border, CursorMotion, ImageLayout, PX_PER_POINT, Padding};
use crate::persist::restore::{self, Action};
use crate::status::osc::ShellEvent;
use crate::terminal::pty::ProcessInfo;

mod link_hover;
pub mod miniature;
mod search_bar;

/// Smooth scroll: decay rate per second of the remaining offset.
const SCROLL_SPEED: f32 = 18.0;
/// Wheel jumps larger than this (in lines) are not animated.
const MAX_SMOOTH_LINES: f32 = 24.0;
/// Opacity of the cursor trail.
const TRAIL_ALPHA: f32 = 0.45;

const CONTEXT: &str = "Terminal";
/// Restored input waits for the shell's line editor (it turns bracketed paste on). If
/// that never shows: this long after the first prompt, or after start when no prompt
/// comes (a shell with Fenstr's integration always reports one, but rc files can be slow).
const READY_AFTER_PROMPT: Duration = Duration::from_millis(1500);
const READY_WITHOUT_PROMPT: Duration = Duration::from_secs(5);
const READY_WITHOUT_PROMPT_INTEGRATED: Duration = Duration::from_secs(30);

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
    Shell(ShellEvent),
    Exited,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

#[derive(Debug, Clone, Copy, PartialEq)]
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

/// Remaining smooth-scroll offset, in lines (the grid is drawn shifted by it).
#[derive(Debug, Default, Clone, Copy)]
struct ScrollAnim {
    offset: f32,
    last_frame: Option<Instant>,
}

impl ScrollAnim {
    /// Decays the offset to `now` and returns it.
    fn step(&mut self, now: Instant) -> f32 {
        if self.offset == 0.0 {
            self.last_frame = None;
            return 0.0;
        }
        let dt = self
            .last_frame
            .map_or(1.0 / 60.0, |last| {
                now.saturating_duration_since(last).as_secs_f32()
            })
            .min(1.0 / 30.0);
        self.offset *= (-dt * SCROLL_SPEED).exp();
        if self.offset.abs() < 0.01 {
            self.offset = 0.0;
        }
        self.last_frame = Some(now);
        self.offset
    }
}

/// Everything about how the view looks that comes from the configuration.
#[derive(Clone)]
struct Look {
    font: Font,
    font_size: Pixels,
    padding: Padding,
    background: Rgb,
    background_opacity: f32,
    image_layout: ImageLayout,
    image_opacity: f32,
    tint: f32,
    border: Border,
    motion: CursorMotion,
    smooth_scroll: bool,
    copy_on_select: bool,
    /// Search matches, and the current one.
    search_colors: (Rgb, Rgb),
    open_file_with: String,
    /// The app draws the background under the card (see [`TerminalView::backdrop`]).
    backdrop_outside: bool,
}

impl Look {
    fn from_config(config: &Config) -> Self {
        Self {
            font: font(config.font_family.clone()),
            // In points, like kitty: 12pt is 16px.
            font_size: px(config.font_size * PX_PER_POINT),
            padding: config.window_padding,
            background: config.palette.background,
            background_opacity: config.background.opacity,
            image_layout: config.background.image_layout,
            image_opacity: config.background.image_opacity,
            tint: config.background.tint,
            border: config.border.clone(),
            motion: config.cursor_motion,
            backdrop_outside: config.audio_visualizer,
            smooth_scroll: config.smooth_scroll,
            copy_on_select: config.copy_on_select,
            search_colors: (config.palette.color(3), config.palette.color(11)),
            open_file_with: config.open_file_with.clone(),
        }
    }
}

pub struct TerminalView {
    session: Rc<TerminalSession>,
    focus_handle: FocusHandle,
    look: Look,
    image: Option<Arc<RenderImage>>,
    /// Border color while the terminal's status needs attention (waiting, failed).
    attention: Option<Rgb>,
    cursor: Rc<RefCell<CursorAnimator>>,
    scroll_anim: Rc<Cell<ScrollAnim>>,
    _activation: Option<Subscription>,
    metrics: Option<CellMetrics>,
    geometry: Rc<Cell<Option<Geometry>>>,
    /// A left-button drag selection is in progress.
    selecting: bool,
    /// Button whose press was reported to the program (mouse reporting mode).
    mouse_held: Option<mouse::Button>,
    /// Cell of the last reported motion, so moves within a cell aren't repeated.
    last_mouse_cell: Option<(usize, usize)>,
    /// Fractional wheel lines not yet applied.
    scroll_remainder: f32,
    /// The prompt the last jump showed (an id from [`prompts`]), until you type or
    /// scroll: the next jump goes on from it, copying takes its command's output.
    shown_prompt: Option<String>,
    search: Option<search_bar::SearchBar>,
    /// The link under the pointer (underlined; ctrl+click opens it).
    hovered_link: Option<crate::terminal::links::Link>,
    /// Ctrl is held: the link is in the accent color, the pointer a hand.
    link_ctrl: bool,
    /// The cell last looked at for a link (looked again only when it changes).
    hover_cell: Option<(usize, usize)>,
    /// Where the pointer last was over the terminal (ctrl pressed without moving).
    last_mouse: Option<Point<Pixels>>,
    /// What to type once the shell is ready (restored session).
    pending: Option<Action>,
    prompt_seen: bool,
    _pending_timer: Option<Task<()>>,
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

/// Cell size for the look's font. Needs no window, so a terminal that was never shown
/// (restored in the background) can still be drawn as a thumbnail.
fn cell_metrics(look: &Look, cx: &App) -> CellMetrics {
    let text_system = cx.text_system();
    let (font, font_size) = (&look.font, look.font_size);
    let font_id = text_system.resolve_font(font);
    let width = text_system
        .advance(font_id, font_size, 'm')
        .map(|s| s.width)
        .unwrap_or(font_size * 0.6);
    let ascent = text_system.ascent(font_id, font_size);
    let descent = text_system.descent(font_id, font_size);
    CellMetrics {
        width,
        height: (ascent + descent.abs()).ceil(),
    }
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
            look: Look::from_config(config),
            image: None,
            attention: None,
            cursor: Rc::default(),
            scroll_anim: Rc::default(),
            _activation: None,
            metrics: None,
            geometry: Rc::new(Cell::new(None)),
            selecting: false,
            mouse_held: None,
            last_mouse_cell: None,
            scroll_remainder: 0.0,
            shown_prompt: None,
            search: None,
            hovered_link: None,
            link_ctrl: false,
            hover_cell: None,
            last_mouse: None,
            pending: None,
            prompt_seen: false,
            _pending_timer: None,
            _events: task,
        }
    }

    /// Applies a (re)loaded configuration to this terminal.
    pub fn apply_config(&mut self, config: &Config, cx: &mut Context<Self>) {
        self.look = Look::from_config(config);
        self.metrics = None;
        self.session.set_palette(config.palette.clone());
        self.session
            .set_options(config.scrollback_lines, config.cursor_shape);
        cx.notify();
    }

    pub fn set_background_image(
        &mut self,
        image: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        self.image = image;
        cx.notify();
    }

    pub fn process_info(&self) -> ProcessInfo {
        self.session.process_info()
    }

    /// Types `action`'s input into the shell once its line editor is ready.
    /// `integrated`: the shell reports its prompts (Fenstr's shell integration).
    pub fn type_when_ready(&mut self, action: Action, integrated: bool, cx: &mut Context<Self>) {
        if action == Action::None {
            return;
        }
        self.pending = Some(action);
        let timeout = if integrated {
            READY_WITHOUT_PROMPT_INTEGRATED
        } else {
            READY_WITHOUT_PROMPT
        };
        self.pending_timeout(timeout, cx);
    }

    fn pending_timeout(&mut self, after: Duration, cx: &mut Context<Self>) {
        self._pending_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            let _ = this.update(cx, |view, _| view.send_pending(true));
        }));
    }

    fn send_pending(&mut self, timed_out: bool) {
        if self.pending.is_none() {
            return;
        }
        let bracketed = self.session.mode().contains(TermMode::BRACKETED_PASTE);
        if !bracketed && !timed_out {
            return;
        }
        if let Some(action) = self.pending.take() {
            if let Some(bytes) = restore::input(&action, bracketed) {
                self.session.write(&bytes);
            }
            self._pending_timer = None;
        }
    }

    pub fn set_attention(&mut self, color: Option<Rgb>, cx: &mut Context<Self>) {
        if self.attention != color {
            self.attention = color;
            cx.notify();
        }
    }

    fn stop_scroll_animation(&self) {
        self.scroll_anim.set(ScrollAnim::default());
    }

    fn handle_session_event(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::Wakeup => {
                // Output arriving: animating would only slow bulk output down.
                self.stop_scroll_animation();
                self.session.clear_dirty();
                self.send_pending(false);
                // The text under an underlined link may have changed.
                if self.hovered_link.is_some() {
                    self.hover_link(self.last_mouse, self.link_ctrl, true, cx);
                }
                cx.notify();
            }
            SessionEvent::Title(title) => cx.emit(TerminalViewEvent::TitleChanged(title)),
            SessionEvent::ResetTitle => {
                cx.emit(TerminalViewEvent::TitleChanged(String::new()));
            }
            // Visual/desktop bell comes with the status work (M6).
            SessionEvent::Bell => {}
            SessionEvent::Shell(e) => {
                if e == ShellEvent::PromptStart && self.pending.is_some() && !self.prompt_seen {
                    self.prompt_seen = true;
                    self.pending_timeout(READY_AFTER_PROMPT, cx);
                }
                cx.emit(TerminalViewEvent::Shell(e));
            }
            SessionEvent::Exited => cx.emit(TerminalViewEvent::Exited),
        }
    }

    fn metrics(&mut self, cx: &App) -> CellMetrics {
        *self
            .metrics
            .get_or_insert_with(|| cell_metrics(&self.look, cx))
    }

    /// Shows the previous (`back`) or next command's prompt at the top of the screen.
    pub fn jump_to_prompt(&mut self, back: bool, cx: &mut Context<Self>) {
        let before = self.session.display_offset() as i32;
        self.shown_prompt = self
            .session
            .jump_to_prompt(self.shown_prompt.as_deref(), back);
        let moved = self.session.display_offset() as i32 - before;
        let mut anim = self.scroll_anim.get();
        anim.offset -= moved as f32;
        if !self.look.smooth_scroll || anim.offset.abs() > MAX_SMOOTH_LINES {
            anim = ScrollAnim::default();
        }
        self.scroll_anim.set(anim);
        cx.notify();
    }

    /// Selects and copies what the shown command printed (or the last one). Returns
    /// how many lines, `None` when it printed nothing.
    pub fn copy_output(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        let text = self.session.select_output(self.shown_prompt.as_deref());
        cx.notify();
        let text = text?;
        let lines = text.lines().count();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        Some(lines)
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
        self.shown_prompt = None;
        self.stop_scroll_animation();
        self.session.scroll_to_bottom();
        self.session.write(&keys::paste(text, bracketed));
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys typed in the search bar bubble up here: they aren't for the shell.
        if !self.focus_handle.is_focused(window) {
            return;
        }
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
            self.shown_prompt = None;
            self.stop_scroll_animation();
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
        if self.reports_mouse(&event.modifiers) {
            let button = if lines > 0 {
                mouse::Button::WheelUp
            } else {
                mouse::Button::WheelDown
            };
            for _ in 0..lines.unsigned_abs() {
                self.report_mouse(button, mouse::Kind::Press, event.position, &event.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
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
            let moved = self.session.scroll(lines);
            if moved != 0 {
                self.shown_prompt = None;
                let mut anim = self.scroll_anim.get();
                // Drawn where the old content was, then eased into place.
                anim.offset -= moved as f32;
                if !self.look.smooth_scroll || anim.offset.abs() > MAX_SMOOTH_LINES {
                    anim = ScrollAnim::default();
                }
                self.scroll_anim.set(anim);
                cx.notify();
            }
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

    fn mouse_modes(&self) -> mouse::Modes {
        let mode = self.session.mode();
        mouse::Modes {
            click: mode.contains(TermMode::MOUSE_REPORT_CLICK),
            drag: mode.contains(TermMode::MOUSE_DRAG),
            motion: mode.contains(TermMode::MOUSE_MOTION),
            sgr: mode.contains(TermMode::SGR_MOUSE),
            utf8: mode.contains(TermMode::UTF8_MOUSE),
        }
    }

    /// The program gets mouse events, unless Shift is held: Shift+click/drag/wheel
    /// still select and scroll locally, as in other terminals.
    fn reports_mouse(&self, modifiers: &Modifiers) -> bool {
        !modifiers.shift && self.mouse_modes().any()
    }

    fn report_mouse(
        &mut self,
        button: mouse::Button,
        kind: mouse::Kind,
        position: Point<Pixels>,
        modifiers: &Modifiers,
    ) {
        let modes = self.mouse_modes();
        if !mouse::wanted(modes, kind, button) {
            return;
        }
        let Some(at) = self.viewport_point(position) else {
            return;
        };
        if kind == mouse::Kind::Motion && self.last_mouse_cell == Some((at.row, at.col)) {
            return;
        }
        self.last_mouse_cell = Some((at.row, at.col));
        let report = mouse::Report {
            button,
            kind,
            col: at.col,
            row: at.row,
            shift: false,
            alt: modifiers.alt,
            ctrl: modifiers.control,
        };
        if let Some(bytes) = mouse::encode(report, modes) {
            self.session.write(&bytes);
        }
    }

    /// Reports a button press if the program wants it. Returns whether it did.
    fn press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.focus_handle.focus(window, cx);
        let Some(button) = mouse_button(event.button) else {
            return false;
        };
        if !self.reports_mouse(&event.modifiers) {
            return false;
        }
        self.session.clear_selection();
        self.mouse_held = Some(button);
        self.report_mouse(button, mouse::Kind::Press, event.position, &event.modifiers);
        cx.notify();
        true
    }

    fn on_button_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let button = mouse_button(event.button);
        if button.is_some() && self.mouse_held == button {
            self.mouse_held = None;
            if let Some(button) = button {
                self.report_mouse(
                    button,
                    mouse::Kind::Release,
                    event.position,
                    &event.modifiers,
                );
            }
        } else if event.button == MouseButton::Left {
            self.finish_selection(cx);
        }
    }

    fn on_right_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.press(event, window, cx);
    }

    fn on_left_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Ctrl+click on a link opens it (even in programs that take the mouse).
        if event.modifiers.control && self.open_link_at(event.position, cx) {
            self.focus_handle.focus(window, cx);
            return;
        }
        if self.press(event, window, cx) {
            return;
        }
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
        self.last_mouse = Some(event.position);
        self.hover_link(Some(event.position), event.modifiers.control, false, cx);
        if !self.selecting {
            if self.mouse_held.is_some() || self.reports_mouse(&event.modifiers) {
                let button = self.mouse_held.unwrap_or(mouse::Button::None);
                self.report_mouse(
                    button,
                    mouse::Kind::Motion,
                    event.position,
                    &event.modifiers,
                );
            }
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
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
            if self.look.copy_on_select {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }
    }

    fn on_middle_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.press(event, window, cx) {
            return;
        }
        if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }
}

fn mouse_button(button: MouseButton) -> Option<mouse::Button> {
    match button {
        MouseButton::Left => Some(mouse::Button::Left),
        MouseButton::Middle => Some(mouse::Button::Middle),
        MouseButton::Right => Some(mouse::Button::Right),
        _ => None,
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
    lines: Vec<(i32, ShapedLine)>,
    /// Cells drawn as shapes: screen row, column, character, color.
    custom: Vec<(i32, usize, char, Rgb)>,
    origin: Point<Pixels>,
    metrics: CellMetrics,
    /// Smooth-scroll shift, in rows.
    shift: f32,
    cursor_pos: CellPos,
    trail: Option<CellPos>,
    /// Screen rows of the prompt a jump showed (first, count), marked in the margin.
    prompt_mark: Option<(usize, usize)>,
    prompt_mark_color: Hsla,
    search_colors: (Hsla, Hsla),
    /// Cells of the hovered link (screen rows), underlined.
    link_underline: Vec<(i32, std::ops::RangeInclusive<usize>)>,
    link_color: Hsla,
    /// While scrolling, rows are clipped so they don't slide over the padding.
    clip: Option<Bounds<Pixels>>,
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self._activation.is_none() {
            // The border color and the cursor style follow window focus.
            self._activation = Some(cx.observe_window_activation(window, |_, _, cx| cx.notify()));
        }
        let metrics = self.metrics(cx);
        let session = self.session.clone();
        let geometry = self.geometry.clone();
        let cursor = self.cursor.clone();
        let scroll_anim = self.scroll_anim.clone();
        let active = self.focus_handle.is_focused(window) && window.is_window_active();
        let look = self.look.clone();
        let base_font = look.font.clone();
        let font_size = look.font_size;
        let padding = look.padding;
        let motion = look.motion;

        let background = hsla(look.background);
        let (border_width, radius) = card_edges(&look);
        // The card's edge: a status that needs attention in full color; otherwise the
        // configured colors, softened, so the edge reads as glass rather than a stroke.
        let border_color = match self.attention {
            Some(color) => hsla(color),
            None if active => hsla(look.border.active).opacity(0.4),
            None => hsla(look.border.inactive).opacity(0.6),
        };
        let opaque = look.background_opacity >= 0.99 && self.image.is_none();
        let (image_layer, tint_layer) = if look.backdrop_outside {
            (None, None)
        } else {
            self.image_layers()
        };

        let shown_prompt = self.shown_prompt.clone();
        let prompt_mark_color = hsla(look.border.active);
        let search_colors = (hsla(look.search_colors.0), hsla(look.search_colors.1));
        let link_color = if self.link_ctrl {
            prompt_mark_color
        } else {
            prompt_mark_color.opacity(0.55)
        };
        let link_cells = self
            .hovered_link
            .as_ref()
            .map(|l| l.cells.clone())
            .unwrap_or_default();
        let grid = canvas(
            move |bounds, window, _| {
                let grid = grid_size(bounds, padding, metrics);
                session.resize(grid);
                let now = Instant::now();
                let mut anim = scroll_anim.get();
                let shift = anim.step(now);
                scroll_anim.set(anim);
                let margin = shift.abs().ceil() as usize;
                let mut snapshot = session.snapshot_with_margin(active, margin);

                let mut cursor = cursor.borrow_mut();
                let moving = cursor.update(snapshot.cursor.map(|c| (c.row, c.col)), now, motion);
                if moving || shift != 0.0 {
                    window.request_animation_frame();
                }
                // Recolor the text under a block cursor only once it has arrived, or the
                // character would turn invisible while the cursor is still on its way.
                if let Some(c) = snapshot.cursor
                    && c.kind == CursorKind::Block
                    && cursor.is_settled()
                    && shift == 0.0
                    && let Some(cell) = snapshot.cell_mut(c.row, c.col)
                {
                    cell.fg = c.text_color;
                }

                let (lines, custom) = shape_rows(&snapshot, &base_font, font_size, metrics, window);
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
                let clip = (shift != 0.0).then(|| {
                    Bounds::new(
                        point(bounds.origin.x, origin.y),
                        size(bounds.size.width, metrics.height * snapshot.rows as f32),
                    )
                });
                Prepared {
                    snapshot,
                    lines,
                    custom,
                    origin,
                    metrics,
                    shift,
                    cursor_pos: cursor.pos(),
                    trail: cursor.trail(),
                    prompt_mark: shown_prompt
                        .as_deref()
                        .and_then(|id| session.prompt_rows(id)),
                    prompt_mark_color,
                    search_colors,
                    link_color,
                    link_underline: {
                        let offset = session.display_offset() as i32;
                        link_cells
                            .iter()
                            .map(|(line, cols)| (line.0 + offset, cols.clone()))
                            .collect()
                    },
                    clip,
                }
            },
            |_, prepared, window, cx| paint_grid(prepared, window, cx),
        )
        .size_full();

        div()
            .id("terminal")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_modifiers_changed(cx.listener(Self::on_link_modifiers))
            .when(self.hovered_link.is_some() && self.link_ctrl, |d| {
                d.cursor_pointer()
            })
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.end_link_hover(cx);
                }
            }))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_left_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.on_button_up(e, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.on_button_up(e, cx)),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.on_button_up(e, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.on_button_up(e, cx)),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.on_button_up(e, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.on_button_up(e, cx)),
            )
            .child(
                div()
                    .relative()
                    .size_full()
                    .rounded(radius)
                    .when(!look.backdrop_outside, |d| {
                        d.bg(background.opacity(look.background_opacity))
                    })
                    .border(border_width)
                    .border_color(border_color)
                    .shadow(chrome::card_shadow(opaque))
                    .children(image_layer)
                    .children(tint_layer)
                    .child(grid)
                    .children(self.search_bar(cx))
                    .children(self.link_hint(cx)),
            )
    }
}

/// Border width and corner radius of the terminal card.
fn card_edges(look: &Look) -> (Pixels, Pixels) {
    // Whole pixels: a fractional border (kitty's `1.2pt`) would look blurry.
    let border_width = if look.border.width > 0.0 {
        px(look.border.width.round().max(1.0))
    } else {
        px(0.0)
    };
    (border_width, px(look.border.radius))
}

impl TerminalView {
    /// Background image and its tint, inside the card's border.
    fn image_layers(&self) -> (Option<gpui::Div>, Option<gpui::Div>) {
        let look = &self.look;
        let (border_width, radius) = card_edges(look);
        let inner_radius = (radius - border_width).max(px(0.0));
        let image_layer = self.image.clone().map(|image| {
            let layout = look.image_layout;
            div()
                .absolute()
                .inset_0()
                .opacity(look.image_opacity)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, (), window, _| {
                            paint_image_layer(bounds, &image, layout, inner_radius, 1.0, window);
                        },
                    )
                    .size_full(),
                )
        });
        let tint_layer = (self.image.is_some() && look.tint > 0.0).then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(inner_radius)
                .bg(hsla(look.background).opacity(look.tint))
        });
        (image_layer, tint_layer)
    }

    /// The card's background (color, image, tint) for the app to draw under the card,
    /// so the audio bars can sit between it and the text. Drawing them inside this view
    /// would redraw the whole terminal at every audio frame (a notified child view
    /// invalidates its parents); as a sibling, the terminal keeps its cached paint.
    pub fn backdrop(&self) -> gpui::Div {
        let (border_width, radius) = card_edges(&self.look);
        let (image, tint) = self.image_layers();
        div()
            .absolute()
            .inset_0()
            .rounded(radius)
            .border(border_width)
            .border_color(gpui::transparent_black())
            .bg(hsla(self.look.background).opacity(self.look.background_opacity))
            .children(image)
            .children(tint)
    }

    /// Where the audio bars go: inside the border, clear of the rounded corners.
    pub fn bars_inset(&self) -> (Pixels, Pixels) {
        let (border_width, radius) = card_edges(&self.look);
        (border_width, radius.max(border_width))
    }
}

/// Tiles beyond this count fall back to stretching (tiny images on huge windows).
const MAX_TILES: usize = 4096;

fn paint_image_layer(
    bounds: Bounds<Pixels>,
    image: &Arc<RenderImage>,
    layout: ImageLayout,
    radius: Pixels,
    // Thumbnails draw the image as it would look on the full-size terminal, scaled down.
    zoom: f32,
    window: &mut Window,
) {
    let scale = window.scale_factor();
    let device = image.size(0);
    let natural = size(
        px(device.width.0 as f32 / scale * zoom),
        px(device.height.0 as f32 / scale * zoom),
    );
    if natural.width <= px(0.0) || natural.height <= px(0.0) {
        return;
    }
    let centered = |sz: Size<Pixels>| {
        Bounds::new(
            point(
                bounds.origin.x + (bounds.size.width - sz.width) / 2.0,
                bounds.origin.y + (bounds.size.height - sz.height) / 2.0,
            ),
            sz,
        )
    };
    let placements: Vec<Bounds<Pixels>> = match layout {
        ImageLayout::Scaled => vec![bounds],
        ImageLayout::Centered => vec![centered(natural)],
        ImageLayout::Cover => {
            let s = (bounds.size.width / natural.width).max(bounds.size.height / natural.height);
            vec![centered(size(natural.width * s, natural.height * s))]
        }
        ImageLayout::Tiled => {
            let cols = (bounds.size.width / natural.width).ceil().max(1.0) as usize;
            let rows = (bounds.size.height / natural.height).ceil().max(1.0) as usize;
            if cols.saturating_mul(rows) > MAX_TILES {
                vec![bounds]
            } else {
                (0..rows)
                    .flat_map(|r| {
                        (0..cols).map(move |c| {
                            Bounds::new(
                                point(
                                    bounds.origin.x + natural.width * c as f32,
                                    bounds.origin.y + natural.height * r as f32,
                                ),
                                natural,
                            )
                        })
                    })
                    .collect()
            }
        }
    };
    for placed in placements {
        if let Err(e) = window.paint_image(
            bounds,
            placed,
            Corners::all(radius),
            image.clone(),
            0,
            false,
        ) {
            tracing::warn!("background image paint failed: {e:#}");
            break;
        }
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
/// Box-drawing and Powerline characters are left out of the text and returned apart.
#[allow(clippy::type_complexity)]
fn shape_rows(
    snapshot: &GridSnapshot,
    base_font: &Font,
    font_size: Pixels,
    metrics: CellMetrics,
    window: &Window,
) -> (Vec<(i32, ShapedLine)>, Vec<(i32, usize, char, Rgb)>) {
    let mut lines = Vec::new();
    let mut custom = Vec::new();
    let margin = snapshot.margin as i32;
    for row in -margin..snapshot.rows as i32 + margin {
        let Some(cells) = snapshot.row(row) else {
            continue;
        };
        for (col, cell) in cells.iter().enumerate() {
            if glyphs::is_custom(cell.c) {
                custom.push((row, col, cell.c, cell.fg));
            }
        }
        let visible = |c: &SnapCell| {
            (c.c != ' ' && !glyphs::is_custom(c.c))
                || c.zerowidth.is_some()
                || c.style.underline
                || c.style.strikeout
        };
        let Some(last) = cells.iter().rposition(visible) else {
            continue;
        };

        let mut text = String::with_capacity(last + 1);
        let mut runs: Vec<TextRun> = Vec::new();
        let mut run_key: Option<(Rgb, CellStyle)> = None;
        for cell in &cells[..=last] {
            let start = text.len();
            text.push(if glyphs::is_custom(cell.c) {
                ' '
            } else {
                cell.c
            });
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
    (lines, custom)
}

fn paint_grid(prepared: Prepared, window: &mut Window, cx: &mut App) {
    let clip = prepared.clip.map(|bounds| ContentMask { bounds });
    window.with_content_mask(clip, |window| paint_layers(prepared, window, cx));
}

fn paint_layers(prepared: Prepared, window: &mut Window, cx: &mut App) {
    let Prepared {
        snapshot,
        lines,
        custom,
        origin,
        metrics,
        shift,
        cursor_pos,
        trail,
        prompt_mark,
        prompt_mark_color,
        search_colors,
        link_underline,
        link_color,
        clip: _,
    } = prepared;
    let (w, h) = (metrics.width, metrics.height);
    let x_of = |col: f32| origin.x + w * col;
    let y_of = |row: f32| origin.y + h * (row + shift);
    let cell_origin = |row: i32, col: usize| point(x_of(col as f32), y_of(row as f32));
    let margin = snapshot.margin as i32;

    // Explicit backgrounds only, merged into horizontal runs. Default-bg cells paint
    // nothing so the background color and image show through.
    for row in -margin..snapshot.rows as i32 + margin {
        let Some(cells) = snapshot.row(row) else {
            continue;
        };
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

    // Search matches: a wash over the cells (text stays readable); the current one
    // stronger, with an outline.
    for hl in &snapshot.highlights {
        let cols = (hl.cols.end() - hl.cols.start() + 1) as f32;
        let bounds = Bounds::new(cell_origin(hl.row, *hl.cols.start()), size(w * cols, h));
        if hl.current {
            window.paint_quad(
                fill(bounds, search_colors.1.opacity(0.45))
                    .border_widths(px(1.0))
                    .border_color(search_colors.1)
                    .corner_radii(px(2.0)),
            );
        } else {
            window.paint_quad(fill(bounds, search_colors.0.opacity(0.28)).corner_radii(px(2.0)));
        }
    }

    // The hovered link: underlined (accent color while ctrl is held).
    for (row, cols) in &link_underline {
        let count = (cols.end() - cols.start() + 1) as f32;
        let origin = cell_origin(*row, *cols.start());
        let bounds = Bounds::new(
            point(origin.x, origin.y + h - px(2.0)),
            size(w * count, px(1.0)),
        );
        window.paint_quad(fill(bounds, link_color));
    }

    // The prompt a jump showed: a short bar in the left padding, beside its lines.
    if let Some((row, count)) = prompt_mark {
        let bar = px(3.0);
        let bounds = Bounds::new(
            point(origin.x - bar - px(3.0), y_of(row as f32) + px(2.0)),
            size(bar, h * count as f32 - px(4.0)),
        );
        window.paint_quad(fill(bounds, prompt_mark_color).corner_radii(bar / 2.0));
    }

    if let Some(cursor) = snapshot.cursor {
        let width = if cursor.wide { w * 2.0 } else { w };
        let color = hsla(cursor.color);
        let thin = px(2.0);
        let rect_at = |pos: CellPos| {
            let at = point(x_of(pos.col), y_of(pos.row));
            match cursor.kind {
                CursorKind::Beam => Bounds::new(at, size(thin, h)),
                CursorKind::Underline => {
                    Bounds::new(point(at.x, at.y + h - thin), size(width, thin))
                }
                CursorKind::Block | CursorKind::HollowBlock => Bounds::new(at, size(width, h)),
            }
        };
        if let Some(tail) = trail
            && cursor.kind != CursorKind::HollowBlock
        {
            paint_trail(
                rect_at(tail),
                rect_at(cursor_pos),
                color.opacity(TRAIL_ALPHA),
                window,
            );
        }
        let bounds = rect_at(cursor_pos);
        window.paint_quad(match cursor.kind {
            CursorKind::HollowBlock => quad(
                bounds,
                px(0.0),
                transparent_black(),
                px(1.0),
                color,
                BorderStyle::Solid,
            ),
            _ => fill(bounds, color),
        });
    }

    let light = (f32::from(w) / 8.0).round().max(1.0);
    for (row, col, c, fg) in custom {
        if let Some(shapes) = glyphs::shapes(c, f32::from(w), f32::from(h), light) {
            paint_shapes(cell_origin(row, col), &shapes, hsla(fg), window);
        }
    }

    for (row, line) in lines {
        if let Err(e) = line.paint(cell_origin(row, 0), h, TextAlign::Left, None, window, cx) {
            tracing::warn!("text paint failed: {e:#}");
        }
    }
}

fn paint_polygon(
    points: impl IntoIterator<Item = Point<Pixels>>,
    color: Hsla,
    window: &mut Window,
) {
    let mut points = points.into_iter();
    let Some(first) = points.next() else {
        return;
    };
    let mut builder = PathBuilder::fill();
    builder.move_to(first);
    for p in points {
        builder.line_to(p);
    }
    builder.close();
    match builder.build() {
        Ok(path) => window.paint_path(path, color),
        Err(e) => tracing::debug!("cannot build path: {e}"),
    }
}

/// Streak joining the cursor's previous and current rectangles.
fn paint_trail(from: Bounds<Pixels>, to: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let corners = |b: Bounds<Pixels>| [b.origin, b.top_right(), b.bottom_right(), b.bottom_left()];
    let pts: Vec<(f32, f32)> = corners(from)
        .into_iter()
        .chain(corners(to))
        .map(|p| (f32::from(p.x), f32::from(p.y)))
        .collect();
    let hull = convex_hull(&pts);
    paint_polygon(
        hull.into_iter().map(|(x, y)| point(px(x), px(y))),
        color,
        window,
    );
}

fn paint_shapes(at: Point<Pixels>, shapes: &[Shape], color: Hsla, window: &mut Window) {
    let (ox, oy) = (f32::from(at.x), f32::from(at.y));
    let scale = window.scale_factor();
    // Snap to device pixels so lines in neighbouring cells meet exactly.
    let snap = |v: f32| (v * scale).round() / scale;
    for shape in shapes {
        match shape {
            Shape::Rect { x, y, w, h, alpha } => {
                let (x0, y0) = (snap(ox + x), snap(oy + y));
                let (x1, y1) = (snap(ox + x + w), snap(oy + y + h));
                // Never let a thin line round away to nothing.
                let min = 1.0 / scale;
                let width = if *w > 0.0 { (x1 - x0).max(min) } else { 0.0 };
                let height = if *h > 0.0 { (y1 - y0).max(min) } else { 0.0 };
                if width <= 0.0 || height <= 0.0 {
                    continue;
                }
                window.paint_quad(fill(
                    Bounds::new(point(px(x0), px(y0)), size(px(width), px(height))),
                    color.opacity(*alpha),
                ));
            }
            Shape::Polygon(pts) => paint_polygon(
                pts.iter().map(|(x, y)| point(px(ox + x), px(oy + y))),
                color,
                window,
            ),
        }
    }
}
