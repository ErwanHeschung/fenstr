//! Find text in a terminal's history: the matches on screen to highlight, the current
//! one, how many there are. No GPUI types.
//!
//! The query is plain text (special characters mean themselves). Like in alacritty,
//! the case is ignored unless the query has an uppercase letter.

use std::ops::RangeInclusive;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};

/// Counting stops here: past it the number says "1000+".
pub const MAX_COUNTED: usize = 1000;

/// A match's part on one screen row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Highlight {
    /// Screen row: 0 is the top of the screen, negative rows are above it.
    pub row: i32,
    pub cols: RangeInclusive<usize>,
    pub current: bool,
}

/// Where the search stands, for the search bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    /// 1-based position of the current match (from the oldest), when known.
    pub index: Option<usize>,
    /// Capped at [`MAX_COUNTED`].
    pub total: usize,
}

pub struct Search {
    regex: RegexSearch,
    current: Option<Match>,
}

/// The query as a pattern that matches it literally.
fn literal(query: &str) -> String {
    let mut out = String::with_capacity(query.len() * 2);
    for c in query.chars() {
        // `\<` and `\>` are word boundaries; the other escapes are plain characters.
        if c.is_ascii_punctuation() && c != '<' && c != '>' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl Search {
    /// `None` for an empty query.
    pub fn new(query: &str) -> Option<Self> {
        if query.is_empty() {
            return None;
        }
        let regex = RegexSearch::new(&literal(query)).ok()?;
        Some(Self {
            regex,
            current: None,
        })
    }

    /// Selects the newest match (searching up from the bottom, as you usually look for
    /// something that just scrolled by) and scrolls to it.
    pub fn first<T: EventListener>(&mut self, term: &mut Term<T>) -> Status {
        let end = Point::new(term.bottommost_line(), term.last_column());
        self.current = term.search_next(&mut self.regex, end, Direction::Left, Side::Right, None);
        self.reveal(term)
    }

    /// The next older (`back`) or newer match, wrapping around.
    pub fn step<T: EventListener>(&mut self, term: &mut Term<T>, back: bool) -> Status {
        let Some(current) = self.current.clone() else {
            return self.first(term);
        };
        // Start one cell past the current match, so it isn't found again.
        let (origin, direction) = if back {
            (
                current
                    .start()
                    .sub(term, alacritty_terminal::index::Boundary::Grid, 1),
                Direction::Left,
            )
        } else {
            (
                current
                    .end()
                    .add(term, alacritty_terminal::index::Boundary::Grid, 1),
                Direction::Right,
            )
        };
        let side = if back { Side::Right } else { Side::Left };
        self.current = term
            .search_next(&mut self.regex, origin, direction, side, None)
            .or(Some(current));
        self.reveal(term)
    }

    fn reveal<T: EventListener>(&mut self, term: &mut Term<T>) -> Status {
        if let Some(m) = &self.current {
            term.scroll_to_point(*m.start());
        }
        self.status(term)
    }

    /// Counts the matches in the whole history (up to [`MAX_COUNTED`]).
    pub fn status<T>(&mut self, term: &Term<T>) -> Status {
        let start = Point::new(term.topmost_line(), Column(0));
        let end = Point::new(term.bottommost_line(), term.last_column());
        let mut index = None;
        let mut total = 0;
        for m in RegexIter::new(start, end, Direction::Right, term, &mut self.regex) {
            total += 1;
            if Some(&m) == self.current.as_ref() {
                index = Some(total);
            }
            if total >= MAX_COUNTED {
                break;
            }
        }
        Status { index, total }
    }

    /// The matches between screen rows `first` and `last` (may reach above or below
    /// the screen), one entry per row they cover.
    pub fn highlights<T>(&mut self, term: &Term<T>, first: i32, last: i32) -> Vec<Highlight> {
        let offset = term.grid().display_offset() as i32;
        let clamp = |row: i32| {
            Line(row - offset)
                .max(term.topmost_line())
                .min(term.bottommost_line())
        };
        let (top, bottom) = (clamp(first), clamp(last));
        let start = Point::new(top, Column(0));
        let end = Point::new(bottom, term.last_column());
        let last_col = term.last_column().0;
        let mut out = Vec::new();
        for m in RegexIter::new(start, end, Direction::Right, term, &mut self.regex) {
            let current = Some(&m) == self.current.as_ref();
            let (from, to) = (*m.start(), *m.end());
            for line in from.line.0..=to.line.0 {
                let left = if line == from.line.0 {
                    from.column.0
                } else {
                    0
                };
                let right = if line == to.line.0 {
                    to.column.0
                } else {
                    last_col
                };
                out.push(Highlight {
                    row: line + offset,
                    cols: left..=right,
                    current,
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    fn term(lines: usize, text: &str) -> Term<VoidListener> {
        let config = Config {
            scrolling_history: 1000,
            ..Config::default()
        };
        let mut term = Term::new(config, &TermSize::new(30, lines), VoidListener);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new()
            .advance(&mut term, text.replace('\n', "\r\n").as_bytes());
        term
    }

    fn top_line(term: &Term<VoidListener>) -> i32 {
        -(term.grid().display_offset() as i32)
    }

    #[test]
    fn special_characters_mean_themselves() {
        let t = term(5, "a.b axb <a>\n(1+1) [x] $HOME ~/f#2 a-b\n");
        for (query, count) in [
            ("a.b", 1),
            ("(1+1)", 1),
            ("[x]", 1),
            ("$HOME", 1),
            ("~/f#2", 1),
            ("a-b", 1),
            ("<a>", 1),
        ] {
            let mut s = Search::new(query).expect(query);
            assert_eq!(s.status(&t).total, count, "{query}");
        }
        assert!(Search::new("").is_none());
    }

    #[test]
    fn case_is_ignored_unless_the_query_has_capitals() {
        let t = term(5, "Error error ERROR\n");
        assert_eq!(
            Search::new("error").map(|mut s| s.status(&t).total),
            Some(3)
        );
        assert_eq!(
            Search::new("Error").map(|mut s| s.status(&t).total),
            Some(1)
        );
    }

    #[test]
    fn it_starts_from_the_newest_and_walks_both_ways() {
        let text: String = (0..30)
            .map(|i| format!("line {i} {}\n", if i % 10 == 3 { "hit" } else { "" }))
            .collect();
        let mut t = term(5, &text);
        let mut s = Search::new("hit").expect("query");
        // hits on lines 3, 13, 23: the newest first, and the view scrolls to it.
        let status = s.first(&mut t);
        assert_eq!(
            status,
            Status {
                index: Some(3),
                total: 3
            }
        );
        assert_eq!(s.step(&mut t, true).index, Some(2));
        assert_eq!(s.step(&mut t, true).index, Some(1));
        let first_hit_top = top_line(&t);
        assert!(
            first_hit_top < -20,
            "scrolled up to line 3: {first_hit_top}"
        );
        // Wraps around.
        assert_eq!(s.step(&mut t, true).index, Some(3));
        assert_eq!(s.step(&mut t, false).index, Some(1));
    }

    #[test]
    fn highlights_cover_the_rows_shown() {
        let mut t = term(4, "abc foo\nfoo foo\nnothing\n");
        let mut s = Search::new("foo").expect("query");
        s.first(&mut t);
        let h = s.highlights(&t, 0, 3);
        assert_eq!(h.len(), 3);
        assert_eq!(
            h[0],
            Highlight {
                row: 0,
                cols: 4..=6,
                current: false
            }
        );
        assert_eq!(
            h[2],
            Highlight {
                row: 1,
                cols: 4..=6,
                current: true
            },
            "the newest"
        );
    }

    #[test]
    fn a_match_split_by_wrapping_is_highlighted_on_both_rows() {
        // 30 columns: "needle" starts at column 27 and wraps.
        let mut t = term(4, &format!("{}needle\n", "x".repeat(27)));
        let mut s = Search::new("needle").expect("query");
        assert_eq!(s.first(&mut t).total, 1);
        let h = s.highlights(&t, 0, 3);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].cols, 27..=29);
        assert_eq!(h[1].cols, 0..=2);
    }

    #[test]
    fn no_match_is_not_an_error() {
        let mut t = term(4, "abc\n");
        let mut s = Search::new("zzz").expect("query");
        assert_eq!(
            s.first(&mut t),
            Status {
                index: None,
                total: 0
            }
        );
        assert_eq!(
            s.step(&mut t, true),
            Status {
                index: None,
                total: 0
            }
        );
    }
}
