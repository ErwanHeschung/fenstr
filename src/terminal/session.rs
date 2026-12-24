//! A terminal session: PTY + alacritty `Term` + reader thread. No GPUI types, so it can
//! be driven headless (see tests).

use std::cell::RefCell;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, CursorStyle, NamedColor, Processor, Rgb};

use super::links;
use super::prompts::{self, PromptMarker};
use super::pty::{ProcessInfo, Pty, PtyError, PtyOptions, ShellCommand, SpawnedPty};
use super::search::{self, Highlight, Search};
use crate::config::theme::{Palette, dim};
use crate::status::osc::{OscScanner, ShellEvent};

/// Size of the grid and of one cell in physical-ish pixels (used for pixel-size reports).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows.max(1))
    }

    fn columns(&self) -> usize {
        usize::from(self.cols.max(1))
    }
}

/// Events from the session to whoever displays it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// New output was processed; the grid needs a repaint. Coalesced: at most one is
    /// pending until [`TerminalSession::clear_dirty`] is called.
    Wakeup,
    Title(String),
    ResetTitle,
    Bell,
    /// Shell integration or notification sequence (OSC 7/133/6973/9/99).
    Shell(ShellEvent),
    /// The PTY closed: the shell exited.
    Exited,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn read<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

type SharedWriter = Arc<Mutex<Box<dyn Write + Send>>>;

fn write_all(writer: &SharedWriter, bytes: &[u8]) {
    let mut w = lock(writer);
    if let Err(e) = w.write_all(bytes).and_then(|()| w.flush()) {
        tracing::debug!("pty write failed: {e}");
    }
}

/// Receives events from alacritty's `Term` (called while the term lock is held).
#[derive(Clone)]
pub struct EventProxy {
    tx: async_channel::Sender<SessionEvent>,
    writer: SharedWriter,
    palette: Arc<RwLock<Palette>>,
    size: Arc<Mutex<GridSize>>,
}

impl EventProxy {
    fn send(&self, event: SessionEvent) {
        // Only fails when the receiver is gone, i.e. nobody is displaying the session.
        let _ = self.tx.try_send(event);
    }
}

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        match event {
            // Replies to device/status queries (DA, DSR, …).
            Event::PtyWrite(text) => write_all(&self.writer, text.as_bytes()),
            Event::Title(title) => self.send(SessionEvent::Title(title)),
            Event::ResetTitle => self.send(SessionEvent::ResetTitle),
            Event::Bell => self.send(SessionEvent::Bell),
            Event::ColorRequest(index, format) => {
                let color = read(&self.palette).color(index);
                let reply = format(color);
                write_all(&self.writer, reply.as_bytes());
            }
            Event::TextAreaSizeRequest(format) => {
                let s = *lock(&self.size);
                let reply = format(WindowSize {
                    num_lines: s.rows,
                    num_cols: s.cols,
                    cell_width: s.cell_width,
                    cell_height: s.cell_height,
                });
                write_all(&self.writer, reply.as_bytes());
            }
            Event::ClipboardStore(..) | Event::ClipboardLoad(..) => {
                tracing::debug!("OSC 52 clipboard request ignored (not supported yet)");
            }
            _ => {}
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Pty(#[from] PtyError),
    #[error("could not start the pty reader thread: {0}")]
    Thread(#[from] std::io::Error),
}

pub struct SessionOptions {
    pub command: ShellCommand,
    pub cwd: Option<std::path::PathBuf>,
    pub env: Vec<(String, String)>,
    pub size: GridSize,
    pub scrollback_lines: usize,
    pub cursor_shape: CursorShape,
    pub palette: Palette,
}

/// How a mouse selection grows: by character, word (double click) or line (triple).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    Simple,
    Word,
    Line,
}

/// A position on screen: visible row/column and which half of the cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportPoint {
    pub row: usize,
    pub col: usize,
    pub right_half: bool,
}

fn term_config(scrollback_lines: usize, cursor_shape: CursorShape) -> TermConfig {
    TermConfig {
        scrolling_history: scrollback_lines,
        default_cursor_style: CursorStyle {
            shape: cursor_shape,
            blinking: false,
        },
        ..TermConfig::default()
    }
}

pub struct TerminalSession {
    term: Arc<FairMutex<Term<EventProxy>>>,
    proxy: EventProxy,
    pty: Pty,
    events: async_channel::Receiver<SessionEvent>,
    dirty: Arc<AtomicBool>,
    /// The search bar's query, while it is open (UI thread only).
    search: RefCell<Option<Search>>,
}

impl TerminalSession {
    pub fn spawn(opts: SessionOptions) -> Result<Self, SessionError> {
        let SpawnedPty {
            pty,
            reader,
            writer,
        } = Pty::spawn(&PtyOptions {
            command: opts.command,
            cwd: opts.cwd,
            env: opts.env,
            cols: opts.size.cols,
            rows: opts.size.rows,
        })?;

        let (tx, events) = async_channel::unbounded();
        let proxy = EventProxy {
            tx,
            writer: Arc::new(Mutex::new(writer)),
            palette: Arc::new(RwLock::new(opts.palette)),
            size: Arc::new(Mutex::new(opts.size)),
        };
        let config = term_config(opts.scrollback_lines, opts.cursor_shape);
        let term = Arc::new(FairMutex::new(Term::new(config, &opts.size, proxy.clone())));
        let dirty = Arc::new(AtomicBool::new(false));

        std::thread::Builder::new()
            .name("fenstr-pty-reader".into())
            .spawn({
                let term = term.clone();
                let proxy = proxy.clone();
                let dirty = dirty.clone();
                move || read_loop(reader, &term, &proxy, &dirty)
            })?;

        Ok(Self {
            term,
            proxy,
            pty,
            events,
            dirty,
            search: RefCell::new(None),
        })
    }

    pub fn events(&self) -> async_channel::Receiver<SessionEvent> {
        self.events.clone()
    }

    /// Acknowledge a [`SessionEvent::Wakeup`]; the next output sends a new one.
    pub fn clear_dirty(&self) {
        self.dirty.store(false, Ordering::Release);
    }

    pub fn write(&self, bytes: &[u8]) {
        write_all(&self.proxy.writer, bytes);
    }

    /// The grid's current size.
    pub fn size(&self) -> GridSize {
        *lock(&self.proxy.size)
    }

    /// Resizes grid and PTY. No-op if the size is unchanged.
    pub fn resize(&self, size: GridSize) {
        {
            let mut current = lock(&self.proxy.size);
            if *current == size {
                return;
            }
            *current = size;
        }
        tracing::debug!(cols = size.cols, rows = size.rows, "resize");
        self.term.lock().resize(size);
        self.pty
            .resize(size.cols, size.rows, size.cell_width, size.cell_height);
    }

    pub fn process_info(&self) -> ProcessInfo {
        self.pty.process_info()
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    /// Scrolls the viewport through history; positive = up (older output). Returns how
    /// many lines it actually moved (history is finite).
    pub fn scroll(&self, lines: i32) -> i32 {
        let mut term = self.term.lock();
        let before = term.grid().display_offset() as i32;
        term.scroll_display(Scroll::Delta(lines));
        term.grid().display_offset() as i32 - before
    }

    pub fn display_offset(&self) -> usize {
        self.term.lock().grid().display_offset()
    }

    /// Scrolls to the previous (`back`) or next prompt; see [`prompts::jump`].
    pub fn jump_to_prompt(&self, from: Option<&str>, back: bool) -> Option<String> {
        prompts::jump(&mut self.term.lock(), from, back)
    }

    /// Selects a command's output; see [`prompts::select_output`].
    pub fn select_output(&self, of: Option<&str>) -> Option<String> {
        prompts::select_output(&mut self.term.lock(), of)
    }

    /// The link (URL, existing file, OSC 8 hyperlink) at a screen cell.
    pub fn link_at(&self, at: ViewportPoint) -> Option<links::Link> {
        let cwd = self.pty.process_info().cwd;
        let term = self.term.lock();
        let (point, _) = Self::grid_point(&term, at);
        links::link_at(&term, point, cwd.as_deref())
    }

    pub fn prompt_rows(&self, id: &str) -> Option<(usize, usize)> {
        prompts::rows_on_screen(&self.term.lock(), id)
    }

    /// Searches for `query` (plain text), from the newest output. `None`: empty query.
    pub fn set_search(&self, query: &str) -> Option<search::Status> {
        let mut search = Search::new(query);
        let status = search.as_mut().map(|s| s.first(&mut self.term.lock()));
        *self.search.borrow_mut() = search;
        status
    }

    /// The next older (`back`) or newer match.
    pub fn search_step(&self, back: bool) -> Option<search::Status> {
        let mut search = self.search.borrow_mut();
        Some(search.as_mut()?.step(&mut self.term.lock(), back))
    }

    pub fn clear_search(&self) {
        *self.search.borrow_mut() = None;
    }

    pub fn scroll_to_bottom(&self) {
        let mut term = self.term.lock();
        if term.grid().display_offset() != 0 {
            term.scroll_display(Scroll::Bottom);
        }
    }

    /// Copies what is visible on screen, with colors resolved, so rendering can happen
    /// without holding the terminal lock.
    #[cfg(test)]
    pub fn snapshot(&self, focused: bool) -> GridSnapshot {
        self.snapshot_with_margin(focused, 0)
    }

    /// Like [`Self::snapshot`], plus `margin` rows above and below the screen (from
    /// history, or blank), for smooth scrolling.
    pub fn snapshot_with_margin(&self, focused: bool, margin: usize) -> GridSnapshot {
        let mut term = self.term.lock();
        term.is_focused = focused;
        let palette = read(&self.proxy.palette);
        let mut snapshot = GridSnapshot::from_term(&term, &palette, margin, false);
        if let Some(search) = self.search.borrow_mut().as_mut() {
            let (first, last) = (-(margin as i32), (snapshot.rows + margin) as i32 - 1);
            snapshot.highlights = search.highlights(&term, first, last);
        }
        snapshot
    }

    /// The live screen, wherever the view is scrolled to (for thumbnails). Leaves the
    /// focus state alone.
    pub fn live_snapshot(&self) -> GridSnapshot {
        let term = self.term.lock();
        let palette = read(&self.proxy.palette);
        GridSnapshot::from_term(&term, &palette, 0, true)
    }

    pub fn set_palette(&self, palette: Palette) {
        let mut current = self
            .proxy
            .palette
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = palette;
    }

    /// Updates scrollback size and default cursor shape (config reload).
    pub fn set_options(&self, scrollback_lines: usize, cursor_shape: CursorShape) {
        self.term
            .lock()
            .set_options(term_config(scrollback_lines, cursor_shape));
    }

    fn grid_point(term: &Term<EventProxy>, at: ViewportPoint) -> (Point, Side) {
        let offset = term.grid().display_offset() as i32;
        let row = at.row.min(term.screen_lines().saturating_sub(1)) as i32;
        let col = at.col.min(term.columns().saturating_sub(1));
        let side = if at.right_half {
            Side::Right
        } else {
            Side::Left
        };
        (Point::new(Line(row - offset), Column(col)), side)
    }

    pub fn start_selection(&self, at: ViewportPoint, kind: SelectionKind) {
        let mut term = self.term.lock();
        let (point, side) = Self::grid_point(&term, at);
        let ty = match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Word => SelectionType::Semantic,
            SelectionKind::Line => SelectionType::Lines,
        };
        term.selection = Some(Selection::new(ty, point, side));
    }

    /// Extends the current selection to `at` (drag, or shift+click).
    pub fn update_selection(&self, at: ViewportPoint) {
        let mut term = self.term.lock();
        let (point, side) = Self::grid_point(&term, at);
        if let Some(selection) = term.selection.as_mut() {
            selection.update(point, side);
        }
    }

    pub fn has_selection(&self) -> bool {
        self.term
            .lock()
            .selection
            .as_ref()
            .is_some_and(|s| !s.is_empty())
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|s| !s.is_empty())
    }
}

fn read_loop(
    mut reader: Box<dyn Read + Send>,
    term: &FairMutex<Term<EventProxy>>,
    proxy: &EventProxy,
    dirty: &AtomicBool,
) {
    let mut parser: Processor = Processor::new();
    let mut osc = OscScanner::default();
    let mut marker = PromptMarker::default();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let bytes = &buf[..n];
                let events = osc.advance_at(bytes);
                {
                    let mut term = term.lock();
                    // Prompt marks go on the cells written after the event, so the
                    // parser stops there first.
                    let mut done = 0;
                    for (end, event) in &events {
                        if PromptMarker::cares_about(event) {
                            parser.advance(&mut *term, &bytes[done..*end]);
                            done = *end;
                            marker.apply(&mut term, event);
                        }
                    }
                    parser.advance(&mut *term, &bytes[done..]);
                }
                for (_, event) in events {
                    proxy.send(SessionEvent::Shell(event));
                }
                if !dirty.swap(true, Ordering::AcqRel) {
                    proxy.send(SessionEvent::Wakeup);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            // EIO is what Linux returns once the child side of the PTY is closed.
            Err(e) => {
                tracing::debug!("pty read ended: {e}");
                break;
            }
        }
    }
    proxy.send(SessionEvent::Exited);
}

/// Text attributes that affect shaping/decoration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SnapCell {
    pub c: char,
    /// Combining characters attached to `c`.
    pub zerowidth: Option<Box<[char]>>,
    pub fg: Rgb,
    /// `None` = default background: paint nothing (lets the window background show).
    pub bg: Option<Rgb>,
    pub style: CellStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    Block,
    HollowBlock,
    Beam,
    Underline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSnap {
    pub row: usize,
    pub col: usize,
    pub kind: CursorKind,
    pub color: Rgb,
    /// Color for the character under a solid block cursor.
    pub text_color: Rgb,
    /// Cursor sits on a double-width character.
    pub wide: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GridSnapshot {
    pub cols: usize,
    /// Screen rows.
    pub rows: usize,
    /// Extra rows above and below the screen in `cells`.
    pub margin: usize,
    /// Row-major, `(rows + 2 * margin) * cols` cells. Screen row `r` is `cells` row
    /// `r + margin`.
    pub cells: Vec<SnapCell>,
    /// Row and column are screen coordinates.
    pub cursor: Option<CursorSnap>,
    /// Default background color.
    pub background: Rgb,
    /// Search matches to highlight (screen rows, like `cursor`).
    pub highlights: Vec<Highlight>,
}

fn resolve(color: Color, colors: &Colors, palette: &Palette) -> Rgb {
    match color {
        Color::Spec(rgb) => rgb,
        Color::Named(named) => {
            colors[named as usize].unwrap_or_else(|| palette.color(named as usize))
        }
        Color::Indexed(i) => {
            colors[usize::from(i)].unwrap_or_else(|| palette.color(usize::from(i)))
        }
    }
}

impl GridSnapshot {
    /// `live`: the bottom of the terminal, not the part the view is scrolled to.
    fn from_term(term: &Term<EventProxy>, palette: &Palette, margin: usize, live: bool) -> Self {
        let content = term.renderable_content();
        let colors = content.colors;
        let selection = content.selection;
        let cols = term.columns();
        let rows = term.screen_lines();
        let offset = if live {
            0
        } else {
            content.display_offset as i32
        };
        let grid = term.grid();
        let oldest = -(grid.history_size() as i32);

        let foreground = resolve(Color::Named(NamedColor::Foreground), colors, palette);
        let background = resolve(Color::Named(NamedColor::Background), colors, palette);
        let blank = SnapCell {
            c: ' ',
            zerowidth: None,
            fg: foreground,
            bg: None,
            style: CellStyle::default(),
        };
        let total = rows + 2 * margin;
        let mut cells = vec![blank; total * cols];

        let lines = (0..total).filter_map(|i| {
            let line = i as i32 - margin as i32 - offset;
            (oldest..rows as i32).contains(&line).then_some((i, line))
        });
        for (row, line) in lines {
            for (col, cell) in grid[Line(line)].into_iter().take(cols).enumerate() {
                let point = Point::new(Line(line), Column(col));
                let flags = cell.flags;

                let mut fg = resolve(cell.fg, colors, palette);
                let mut bg = match cell.bg {
                    Color::Named(NamedColor::Background) => None,
                    other => Some(resolve(other, colors, palette)),
                };
                if flags.contains(Flags::INVERSE) {
                    let old_fg = fg;
                    fg = bg.unwrap_or(background);
                    bg = Some(old_fg);
                }
                if flags.contains(Flags::DIM) {
                    fg = dim(fg);
                }
                if flags.contains(Flags::HIDDEN) {
                    fg = bg.unwrap_or(background);
                }
                if selection.is_some_and(|range| range.contains(point)) {
                    fg = palette.selection_foreground.unwrap_or(fg);
                    bg = Some(palette.selection_background);
                }

                let is_spacer =
                    flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
                cells[row * cols + col] = SnapCell {
                    c: if is_spacer { ' ' } else { cell.c },
                    zerowidth: cell.zerowidth().map(Box::from),
                    fg,
                    bg,
                    style: CellStyle {
                        bold: flags.contains(Flags::BOLD),
                        italic: flags.contains(Flags::ITALIC),
                        underline: flags.intersects(Flags::ALL_UNDERLINES),
                        strikeout: flags.contains(Flags::STRIKEOUT),
                    },
                };
            }
        }

        let mut cursor = Self::cursor(term, &content.cursor, offset, rows, cols, colors, palette);
        // Text under a solid block cursor is drawn in the cursor text color (by default
        // the cell's background).
        if let Some(c) = &mut cursor {
            let cell_bg = cells[(c.row + margin) * cols + c.col]
                .bg
                .unwrap_or(background);
            c.text_color = palette.cursor_text.unwrap_or(cell_bg);
        }
        Self {
            cols,
            rows,
            margin,
            cells,
            cursor,
            background,
            highlights: Vec::new(),
        }
    }

    /// The cells of screen row `row` (may be negative or past the screen, within the
    /// margin).
    pub fn row(&self, row: i32) -> Option<&[SnapCell]> {
        let i = usize::try_from(row + self.margin as i32).ok()?;
        self.cells.get(i * self.cols..(i + 1) * self.cols)
    }

    /// Mutable cell at a screen position.
    pub fn cell_mut(&mut self, row: usize, col: usize) -> Option<&mut SnapCell> {
        self.cells.get_mut((row + self.margin) * self.cols + col)
    }

    fn cursor(
        term: &Term<EventProxy>,
        cursor: &alacritty_terminal::term::RenderableCursor,
        offset: i32,
        rows: usize,
        cols: usize,
        colors: &Colors,
        palette: &Palette,
    ) -> Option<CursorSnap> {
        let row = cursor.point.line.0 + offset;
        let col = cursor.point.column.0;
        if row < 0 || row as usize >= rows || col >= cols {
            return None;
        }
        let kind = match cursor.shape {
            CursorShape::Hidden => return None,
            _ if !term.is_focused => CursorKind::HollowBlock,
            CursorShape::Block => CursorKind::Block,
            CursorShape::HollowBlock => CursorKind::HollowBlock,
            CursorShape::Beam => CursorKind::Beam,
            CursorShape::Underline => CursorKind::Underline,
        };
        let wide = term.grid()[cursor.point].flags.contains(Flags::WIDE_CHAR);
        Some(CursorSnap {
            row: row as usize,
            col,
            kind,
            color: resolve(Color::Named(NamedColor::Cursor), colors, palette),
            text_color: Rgb::default(),
            wide,
        })
    }

    /// Visible text, one line per row, trailing spaces trimmed.
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.cells
            .chunks(self.cols.max(1))
            .skip(self.margin)
            .take(self.rows)
            .map(|row| {
                let line: String = row.iter().map(|c| c.c).collect();
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Benchmark: throughput of the parsing alone (no PTY, no rendering), and the cost
    /// of one screen snapshot.
    /// `PERF_FILE=big.txt cargo test --release perf_parse -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark"]
    fn perf_parse() {
        let path = std::env::var("PERF_FILE").expect("PERF_FILE");
        let data = std::fs::read(path).unwrap();
        let (tx, _rx) = async_channel::unbounded();
        let size = GridSize {
            cols: 110,
            rows: 32,
            cell_width: 9,
            cell_height: 18,
        };
        let proxy = EventProxy {
            tx,
            writer: Arc::new(Mutex::new(Box::new(std::io::sink()))),
            palette: Arc::new(RwLock::new(Palette::default())),
            size: Arc::new(Mutex::new(size)),
        };
        let mut term = Term::new(term_config(10_000, CursorShape::Block), &size, proxy);
        let mut parser: Processor = Processor::new();
        let t = Instant::now();
        for chunk in data.chunks(64 * 1024) {
            parser.advance(&mut term, chunk);
        }
        let parse = t.elapsed();
        let mut osc = OscScanner::default();
        let t = Instant::now();
        for chunk in data.chunks(64 * 1024) {
            std::hint::black_box(osc.advance_at(chunk));
        }
        let scan = t.elapsed();
        let palette = Palette::default();
        let t = Instant::now();
        for _ in 0..100 {
            std::hint::black_box(GridSnapshot::from_term(&term, &palette, 0, true));
        }
        let snap = t.elapsed() / 100;
        let mb = data.len() as f64 / 1e6;
        eprintln!(
            "{mb:.0} MB: alacritty {parse:.2?} ({:.0} MB/s), osc scan {scan:.2?}, snapshot {snap:.2?}",
            mb / parse.as_secs_f64()
        );
    }

    /// Benchmark: the PTY path without rendering, `cat` through a real session until it
    /// exits, the view's work replaced by a snapshot per wakeup.
    /// `PERF_FILE=big.txt cargo test --release perf_pty -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark"]
    fn perf_pty() {
        let path = std::env::var("PERF_FILE").expect("PERF_FILE");
        let session = TerminalSession::spawn(SessionOptions {
            command: ShellCommand {
                program: "/bin/cat".into(),
                args: vec![path],
            },
            cwd: None,
            env: Vec::new(),
            size: GridSize {
                cols: 95,
                rows: 30,
                cell_width: 9,
                cell_height: 18,
            },
            scrollback_lines: 10_000,
            cursor_shape: CursorShape::Block,
            palette: Palette::default(),
        })
        .unwrap();
        let events = session.events();
        let t = Instant::now();
        while let Ok(e) = events.recv_blocking() {
            match e {
                SessionEvent::Wakeup => {
                    session.clear_dirty();
                    std::hint::black_box(session.snapshot(true));
                }
                SessionEvent::Exited => break,
                _ => {}
            }
        }
        eprintln!("cat through the PTY: {:.2?}", t.elapsed());
    }

    fn spawn_sh(script: &str) -> TerminalSession {
        let session = TerminalSession::spawn(SessionOptions {
            command: ShellCommand {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
            },
            cwd: None,
            env: Vec::new(),
            size: GridSize {
                cols: 40,
                rows: 5,
                cell_width: 8,
                cell_height: 16,
            },
            scrollback_lines: 100,
            cursor_shape: CursorShape::Block,
            palette: Palette::default(),
        });
        match session {
            Ok(s) => s,
            Err(e) => panic!("spawn failed: {e}"),
        }
    }

    /// Waits for the shell to exit, failing after a timeout.
    #[test]
    fn process_info_sees_the_running_command() {
        // An interactive bash gives `sleep` its own process group, which becomes the
        // terminal's foreground one. (`; true` keeps bash from exec'ing sleep.)
        let session = TerminalSession::spawn(SessionOptions {
            command: ShellCommand {
                program: "/bin/bash".into(),
                args: [
                    "--norc",
                    "--noprofile",
                    "-i",
                    "-c",
                    "cd /tmp; sleep 5; true",
                ]
                .map(String::from)
                .to_vec(),
            },
            cwd: None,
            env: Vec::new(),
            size: GridSize {
                cols: 40,
                rows: 5,
                cell_width: 8,
                cell_height: 16,
            },
            scrollback_lines: 100,
            cursor_shape: CursorShape::Block,
            palette: Palette::default(),
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let info = loop {
            let info = session.process_info();
            // Right after the fork, the new group's leader is still a copy of bash.
            let started = info.foreground.as_ref().is_some_and(|a| a[0] == "sleep");
            if started || Instant::now() > deadline {
                break info;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(info.foreground, Some(vec!["sleep".into(), "5".into()]));
        assert_eq!(info.cwd.as_deref(), Some(std::path::Path::new("/tmp")));
    }

    fn wait_exit(session: &TerminalSession) {
        let events = session.events();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match events.try_recv() {
                Ok(SessionEvent::Exited) => return,
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        panic!("shell did not exit in time");
    }

    #[test]
    fn output_reaches_the_grid() {
        let session = spawn_sh("printf hello");
        wait_exit(&session);
        let snap = session.snapshot(true);
        assert_eq!(snap.rows, 5);
        assert_eq!(snap.cols, 40);
        assert!(
            snap.text().starts_with("hello"),
            "grid was: {:?}",
            snap.text()
        );
    }

    #[test]
    fn margin_rows_come_from_history() {
        // 5 rows: after 8 lines, l1..l3 (+ a blank) are in history.
        let session = spawn_sh("for i in 1 2 3 4 5 6 7 8; do echo l$i; done");
        wait_exit(&session);
        assert_eq!(session.scroll(2), 2);
        let snap = session.snapshot_with_margin(true, 1);
        let line = |row: i32| -> String {
            snap.row(row)
                .unwrap()
                .iter()
                .map(|c| c.c)
                .collect::<String>()
                .trim_end()
                .to_owned()
        };
        assert_eq!(snap.margin, 1);
        assert_eq!(line(-1), "l2");
        assert_eq!(line(0), "l3");
        assert_eq!(line(5), "l8");
        assert!(snap.row(-2).is_none() && snap.row(7).is_none());
        // Scrolling stops at the end of history.
        assert_eq!(session.scroll(100), 2);
        // Thumbnails show the live screen, wherever the view is scrolled to.
        assert_eq!(session.live_snapshot().text().trim_end(), "l5\nl6\nl7\nl8");
    }

    #[test]
    fn sgr_colors_are_resolved() {
        // Red foreground on explicit blue background, then default colors.
        let session = spawn_sh(r"printf '\033[31;44mX\033[0mY'");
        wait_exit(&session);
        let snap = session.snapshot(true);
        let p = Palette::default();
        assert_eq!(snap.cells[0].c, 'X');
        assert_eq!(snap.cells[0].fg, p.indexed[1]);
        assert_eq!(snap.cells[0].bg, Some(p.indexed[4]));
        assert_eq!(snap.cells[1].c, 'Y');
        assert_eq!(snap.cells[1].bg, None, "default bg must paint nothing");
    }

    fn at(row: usize, col: usize, right_half: bool) -> ViewportPoint {
        ViewportPoint {
            row,
            col,
            right_half,
        }
    }

    #[test]
    fn drag_and_word_selection() {
        let session = spawn_sh("printf 'hello world'");
        wait_exit(&session);
        assert!(!session.has_selection());

        session.start_selection(at(0, 0, false), SelectionKind::Simple);
        session.update_selection(at(0, 4, true));
        assert!(session.has_selection());
        assert_eq!(session.selection_text().as_deref(), Some("hello"));

        // Selected cells use the selection colors.
        let snap = session.snapshot(true);
        let p = Palette::default();
        assert_eq!(snap.cells[0].bg, Some(p.selection_background));
        assert_eq!(snap.cells[5].bg, None);

        session.start_selection(at(0, 8, false), SelectionKind::Word);
        assert_eq!(session.selection_text().as_deref(), Some("world"));

        session.clear_selection();
        assert_eq!(session.selection_text(), None);
    }

    #[test]
    fn resize_updates_grid() {
        let session = spawn_sh("sleep 0.2");
        session.resize(GridSize {
            cols: 20,
            rows: 3,
            cell_width: 8,
            cell_height: 16,
        });
        let snap = session.snapshot(true);
        assert_eq!((snap.cols, snap.rows), (20, 3));
        wait_exit(&session);
    }
}
