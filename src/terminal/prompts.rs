//! Where each prompt is in the terminal's history, so you can jump between commands and
//! copy what one printed. No GPUI types.
//!
//! Positions can't simply be remembered as line numbers: alacritty has no stable line
//! counter (once the scrollback is full, a new line drops the oldest without telling).
//! So the cells themselves carry the mark: from OSC 133;A (prompt start) to OSC 133;C
//! (the command starts), everything the shell writes gets an invisible hyperlink, with
//! one id per prompt. The mark moves with the text when it scrolls or reflows, and goes
//! away when the text is erased. Fenstr never draws hyperlinks, and copying ignores them.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Hyperlink;

use crate::status::osc::ShellEvent;

/// The hyperlink target that marks prompt cells (no real link uses this scheme).
pub(super) const PROMPT_URI: &str = "fenstr:prompt";

/// Gives each prompt its own id, in the PTY reader.
#[derive(Default)]
pub struct PromptMarker {
    next_id: u64,
}

impl PromptMarker {
    /// Whether `event` changes the marking (the parser must have reached it first).
    pub fn cares_about(event: &ShellEvent) -> bool {
        matches!(event, ShellEvent::PromptStart | ShellEvent::CommandStart)
    }

    pub fn apply<T: EventListener>(&mut self, term: &mut Term<T>, event: &ShellEvent) {
        let template = &mut term.grid_mut().cursor.template;
        match event {
            ShellEvent::PromptStart => {
                self.next_id += 1;
                let link = Hyperlink::new(Some(self.next_id), PROMPT_URI.into());
                template.set_hyperlink(Some(link));
            }
            ShellEvent::CommandStart => {
                // Only our own mark: a link the prompt opened itself is left alone.
                if template.hyperlink().is_some_and(|l| l.uri() == PROMPT_URI) {
                    template.set_hyperlink(None);
                }
            }
            _ => {}
        }
    }
}

/// The lines of one prompt and the command typed at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub id: String,
    pub first: Line,
    pub last: Line,
}

fn prompt_id<T>(term: &Term<T>, line: Line) -> Option<String> {
    let row = &term.grid()[line];
    (0..term.columns()).find_map(|col| {
        let link = row[Column(col)].hyperlink()?;
        (link.uri() == PROMPT_URI).then(|| link.id().to_owned())
    })
}

/// Every prompt still in the history or on screen, oldest first.
pub fn prompts<T>(term: &Term<T>) -> Vec<Prompt> {
    let mut found: Vec<Prompt> = Vec::new();
    for i in term.topmost_line().0..=term.bottommost_line().0 {
        let line = Line(i);
        let Some(id) = prompt_id(term, line) else {
            continue;
        };
        match found.last_mut() {
            Some(prompt) if prompt.id == id => prompt.last = line,
            _ => found.push(Prompt {
                id,
                first: line,
                last: line,
            }),
        }
    }
    found
}

/// Which prompt to show next. `from`: the one shown by the previous jump, if the view
/// hasn't moved since. Without it, going back starts at the top of the screen, or, at
/// the bottom, at the command the cursor is in (so the first press shows the command
/// that just ran, even if it is on screen).
fn target(
    prompts: &[Prompt],
    from: Option<&str>,
    top: Line,
    cursor: Line,
    at_bottom: bool,
    back: bool,
) -> Option<usize> {
    if let Some(i) = from.and_then(|id| prompts.iter().position(|p| p.id == id)) {
        return if back {
            i.checked_sub(1)
        } else {
            Some(i + 1).filter(|&n| n < prompts.len())
        };
    }
    match (back, at_bottom) {
        (true, true) => prompts.iter().rposition(|p| p.last < cursor),
        (true, false) => prompts.iter().rposition(|p| p.first < top),
        (false, true) => None,
        (false, false) => prompts.iter().position(|p| p.first > top),
    }
}

/// Scrolls so the previous (`back`) or next prompt is at the top of the screen, as far
/// as the history allows. Returns its id, or `None` when there is none in that
/// direction; going forward past the last one scrolls to the bottom.
pub fn jump<T: EventListener>(
    term: &mut Term<T>,
    from: Option<&str>,
    back: bool,
) -> Option<String> {
    let found = prompts(term);
    let offset = term.grid().display_offset();
    let top = Line(-(offset as i32));
    let cursor = term.grid().cursor.point.line;
    let Some(i) = target(&found, from, top, cursor, offset == 0, back) else {
        if !back {
            term.scroll_display(Scroll::Bottom);
        }
        return None;
    };
    let prompt = &found[i];
    let wanted = (-prompt.first.0).clamp(0, term.history_size() as i32);
    term.scroll_display(Scroll::Delta(wanted - offset as i32));
    Some(prompt.id.clone())
}

fn is_blank<T>(term: &Term<T>, line: Line) -> bool {
    let row = &term.grid()[line];
    (0..term.columns()).all(|col| matches!(row[Column(col)].c, ' ' | '\0' | '\t'))
}

/// Selects what a command printed: the one at prompt `of`, or else the latest one
/// (the command that just finished, or the one still running). Blank lines around it
/// are left out. Returns the text, `None` when it printed nothing.
pub fn select_output<T>(term: &mut Term<T>, of: Option<&str>) -> Option<String> {
    let found = prompts(term);
    let cursor = term.grid().cursor.point.line;
    let i = match of.and_then(|id| found.iter().position(|p| p.id == id)) {
        Some(i) => i,
        None => found.iter().rposition(|p| p.last < cursor)?,
    };
    let mut first = found[i].last + 1;
    let mut last = match found.get(i + 1) {
        Some(next) => next.first - 1,
        None => cursor,
    };
    while first <= last && is_blank(term, first) {
        first += 1;
    }
    while last >= first && is_blank(term, last) {
        last -= 1;
    }
    if first > last {
        return None;
    }
    let mut selection = Selection::new(
        SelectionType::Lines,
        Point::new(first, Column(0)),
        Side::Left,
    );
    selection.update(Point::new(last, term.last_column()), Side::Right);
    term.selection = Some(selection);
    // A line selection ends with a newline: not wanted when pasting a result.
    let text = term.selection_to_string()?;
    Some(text.trim_end_matches('\n').to_owned()).filter(|s| !s.is_empty())
}

/// The screen rows (0 = top) prompt `id` covers, as first row and count, if it is on
/// screen. Looks at the screen only: it runs at every frame while a prompt is shown.
pub fn rows_on_screen<T>(term: &Term<T>, id: &str) -> Option<(usize, usize)> {
    let offset = term.grid().display_offset() as i32;
    let rows: Vec<usize> = (0..term.screen_lines())
        .filter(|&row| prompt_id(term, Line(row as i32 - offset)).as_deref() == Some(id))
        .collect();
    let (first, last) = (*rows.first()?, *rows.last()?);
    Some((first, last - first + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::osc::OscScanner;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    /// A terminal fed like the PTY reader does: the parser stops at each prompt event.
    struct Fake {
        term: Term<VoidListener>,
        parser: Processor,
        osc: OscScanner,
        marker: PromptMarker,
    }

    impl Fake {
        fn new(lines: usize) -> Self {
            let config = Config {
                scrolling_history: 1000,
                ..Config::default()
            };
            Self {
                term: Term::new(config, &TermSize::new(40, lines), VoidListener),
                parser: Processor::new(),
                osc: OscScanner::default(),
                marker: PromptMarker::default(),
            }
        }

        fn feed(&mut self, bytes: &[u8]) {
            let mut done = 0;
            for (end, event) in self.osc.advance_at(bytes) {
                if PromptMarker::cares_about(&event) {
                    self.parser.advance(&mut self.term, &bytes[done..end]);
                    done = end;
                    self.marker.apply(&mut self.term, &event);
                }
            }
            self.parser.advance(&mut self.term, &bytes[done..]);
        }

        /// A prompt, the command typed at it, and what it printed.
        fn command(&mut self, cmd: &str, output: &[&str]) {
            self.feed(
                format!("\x1b]133;A\x07\x1b[1m~/src\x1b[0m\r\n$ {cmd}\r\n\x1b]133;C\x07")
                    .as_bytes(),
            );
            for line in output {
                self.feed(format!("{line}\r\n").as_bytes());
            }
            self.feed(b"\x1b]133;D;0\x07\r\n");
        }

        fn idle_prompt(&mut self) {
            self.feed(b"\x1b]133;A\x07\x1b[1m~/src\x1b[0m\r\n$ ");
        }

        fn top_text(&self) -> String {
            let offset = self.term.grid().display_offset() as i32;
            let row = &self.term.grid()[Line(-offset)];
            (0..self.term.columns())
                .map(|c| row[Column(c)].c)
                .collect::<String>()
                .trim_end()
                .to_owned()
        }
    }

    #[test]
    fn each_prompt_and_its_command_is_one_block() {
        let mut t = Fake::new(10);
        t.command("ls", &["a", "b"]);
        t.command("make", &[]);
        t.idle_prompt();
        let found = prompts(&t.term);
        assert_eq!(found.len(), 3);
        // Prompt line + command line, the output is not marked.
        assert!(found.iter().all(|p| p.last.0 - p.first.0 == 1), "{found:?}");
        assert!(found[0].id != found[1].id);
    }

    #[test]
    fn output_is_what_the_command_printed() {
        let mut t = Fake::new(10);
        t.command("ls", &["alpha", "beta"]);
        t.command("true", &[]);
        t.command("echo hi", &["hi"]);
        t.idle_prompt();
        assert_eq!(select_output(&mut t.term, None).as_deref(), Some("hi"));
        let first = prompts(&t.term)[0].id.clone();
        assert_eq!(
            select_output(&mut t.term, Some(&first)).as_deref(),
            Some("alpha\nbeta")
        );
        let quiet = prompts(&t.term)[1].id.clone();
        assert_eq!(select_output(&mut t.term, Some(&quiet)), None);
    }

    #[test]
    fn the_output_of_a_running_command_so_far() {
        let mut t = Fake::new(10);
        t.command("ls", &["old"]);
        t.feed(b"\x1b]133;A\x07~/src\r\n$ tail -f log\r\n\x1b]133;C\x07one\r\ntwo\r\n");
        assert_eq!(
            select_output(&mut t.term, None).as_deref(),
            Some("one\ntwo")
        );
    }

    #[test]
    fn jumping_walks_the_prompts_through_the_history() {
        let mut t = Fake::new(6);
        let lines: Vec<String> = (0..20).map(|i| format!("line {i}")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        t.command("first", &lines);
        t.command("second", &lines);
        t.idle_prompt();

        // From the bottom, back shows the last command run, then the one before.
        let second = jump(&mut t.term, None, true).expect("second");
        assert_eq!(t.top_text(), "~/src");
        let first = jump(&mut t.term, Some(&second), true).expect("first");
        assert_ne!(first, second);
        assert_eq!(
            jump(&mut t.term, Some(&first), true),
            None,
            "nothing before the first"
        );

        // Forward again, then past the last one: back at the bottom.
        assert_eq!(jump(&mut t.term, Some(&first), false), Some(second.clone()));
        let current = jump(&mut t.term, Some(&second), false).expect("the current prompt");
        assert_eq!(jump(&mut t.term, Some(&current), false), None);
        assert_eq!(t.term.grid().display_offset(), 0);
    }

    #[test]
    fn marks_survive_a_full_scrollback() {
        let mut t = Fake::new(6);
        for i in 0..400 {
            t.command(&format!("cmd {i}"), &["x", "y"]);
        }
        t.idle_prompt();
        // 1000 lines of history: the oldest prompts are gone, the rest are whole.
        let found = prompts(&t.term);
        assert!(found.len() > 150 && found.len() < 400, "{}", found.len());
        assert_eq!(select_output(&mut t.term, None).as_deref(), Some("x\ny"));
    }

    #[test]
    fn a_cleared_screen_forgets_its_prompts() {
        let mut t = Fake::new(10);
        t.command("ls", &["a"]);
        t.feed(b"\x1b[H\x1b[2J\x1b[3J");
        t.idle_prompt();
        assert_eq!(prompts(&t.term).len(), 1);
        assert_eq!(select_output(&mut t.term, None), None);
    }

    #[test]
    fn the_jumped_to_prompt_is_found_on_screen() {
        let mut t = Fake::new(10);
        t.command("ls", &["a"]);
        t.idle_prompt();
        let id = jump(&mut t.term, None, true).expect("ls");
        assert_eq!(rows_on_screen(&t.term, &id), Some((0, 2)));
    }
}
