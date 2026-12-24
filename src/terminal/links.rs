//! Links in the terminal's text: URLs, file paths (with `:line:col`) and OSC 8
//! hyperlinks printed by programs. Ctrl+hover underlines one, ctrl+click opens it.
//! No GPUI types.
//!
//! A path is only a link if the file exists (relative to the shell's directory), so
//! `1.6G` or `a/b` in a diff don't light up.

use std::ops::{Range, RangeInclusive};
use std::path::{Path, PathBuf};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

use super::prompts::PROMPT_URI;

/// What a link points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Url(String),
    File {
        path: PathBuf,
        line: Option<u32>,
        col: Option<u32>,
    },
}

/// A link found under the pointer, and the cells it covers (grid lines).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub target: Target,
    pub cells: Vec<(Line, RangeInclusive<usize>)>,
}

/// URL schemes worth opening (others, from OSC 8, could launch anything).
const SCHEMES: &[&str] = &["https://", "http://", "file://", "ftp://", "mailto:"];

/// What a word looks like before checking the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Candidate {
    Url(String),
    Path {
        path: String,
        line: Option<u32>,
        col: Option<u32>,
    },
}

const OPENING: &[char] = &['(', '[', '{', '<', '\'', '"', '`'];
const CLOSING: &[char] = &[
    ')', ']', '}', '>', '\'', '"', '`', '.', ',', ';', ':', '!', '?',
];

/// The word (between spaces) around char `at`, as a character range.
fn word_at(chars: &[char], at: usize) -> Option<Range<usize>> {
    if chars.get(at).is_none_or(|c| c.is_whitespace()) {
        return None;
    }
    let start = chars[..at]
        .iter()
        .rposition(|c| c.is_whitespace())
        .map_or(0, |i| i + 1);
    let end = chars[at..]
        .iter()
        .position(|c| c.is_whitespace())
        .map_or(chars.len(), |i| at + i);
    Some(start..end)
}

/// `path:12:5` → (`path`, 12, 5).
fn split_position(s: &str) -> (&str, Option<u32>, Option<u32>) {
    let mut parts = s.rsplitn(3, ':');
    let last = parts.next().unwrap_or_default();
    let middle = parts.next();
    let first = parts.next();
    match (first, middle, last.parse::<u32>().ok()) {
        (Some(path), Some(line), Some(col)) if line.parse::<u32>().is_ok() => {
            (path, line.parse().ok(), Some(col))
        }
        (_, Some(_), Some(line)) => {
            let path = &s[..s.len() - last.len() - 1];
            (path, Some(line), None)
        }
        _ => (s, None, None),
    }
}

/// The link candidate covering char `at` of `text`, and the chars it spans.
fn candidate_at(text: &str, at: usize) -> Option<(Range<usize>, Candidate)> {
    let chars: Vec<char> = text.chars().collect();
    let word = word_at(&chars, at)?;
    let word_text: String = chars[word.clone()].iter().collect();

    // A URL may sit inside punctuation: `(https://x)`, `<https://x>`, `[a](https://x)`.
    for scheme in SCHEMES {
        let Some(byte) = word_text.find(scheme) else {
            continue;
        };
        let start = word.start + word_text[..byte].chars().count();
        let mut end = word.end;
        // Trailing punctuation isn't part of it, but `(...)` inside it is (Wikipedia).
        while end > start + scheme.len() && CLOSING.contains(&chars[end - 1]) {
            let open = chars[start..end - 1].iter().filter(|&&c| c == '(').count();
            let close = chars[start..end - 1].iter().filter(|&&c| c == ')').count();
            if chars[end - 1] == ')' && open > close {
                break;
            }
            end -= 1;
        }
        if !(start..end).contains(&at) || end <= start + scheme.len() {
            return None;
        }
        return Some((
            start..end,
            Candidate::Url(chars[start..end].iter().collect()),
        ));
    }

    let mut start = word.start;
    let mut end = word.end;
    while start < end && OPENING.contains(&chars[start]) {
        start += 1;
    }
    while end > start && CLOSING.contains(&chars[end - 1]) {
        end -= 1;
    }
    if !(start..end).contains(&at) {
        return None;
    }
    let token: String = chars[start..end].iter().collect();
    let (path, line, col) = split_position(&token);
    // Something that could name a file: a directory part or an extension.
    let plausible = path.contains('/')
        || path
            .rsplit_once('.')
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty());
    if !plausible || path.contains("://") {
        return None;
    }
    let path = path.to_owned();
    Some((start..end, Candidate::Path { path, line, col }))
}

fn resolve(path: &str, cwd: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let full = if let Some(rest) = path.strip_prefix("~/") {
        home?.join(rest)
    } else if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        cwd?.join(path)
    };
    full.exists().then_some(full)
}

/// The text of the (wrapped) line through `point`, with the cell of each char.
fn logical_line<T>(term: &Term<T>, point: Point) -> (String, Vec<Point>) {
    let start = term.line_search_left(point);
    let end = term.line_search_right(point);
    let mut text = String::new();
    let mut cells = Vec::new();
    let mut p = start;
    loop {
        let cell = &term.grid()[p];
        if !cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            text.push(if cell.c == '\0' { ' ' } else { cell.c });
            cells.push(p);
        }
        if p == end {
            break;
        }
        p = if p.column.0 + 1 < term.columns() {
            Point::new(p.line, p.column + 1)
        } else {
            Point::new(p.line + 1, Column(0))
        };
    }
    (text, cells)
}

/// Groups points (in order) into one column range per line.
fn spans(points: &[Point]) -> Vec<(Line, RangeInclusive<usize>)> {
    let mut out: Vec<(Line, RangeInclusive<usize>)> = Vec::new();
    for p in points {
        match out.last_mut() {
            Some((line, cols)) if *line == p.line => *cols = *cols.start()..=p.column.0,
            _ => out.push((p.line, p.column.0..=p.column.0)),
        }
    }
    out
}

/// An OSC 8 hyperlink on `point`, with the cells that carry the same one.
fn osc8_at<T>(term: &Term<T>, point: Point) -> Option<Link> {
    let link = term.grid()[point].hyperlink()?;
    if link.uri() == PROMPT_URI || !SCHEMES.iter().any(|s| link.uri().starts_with(s)) {
        return None;
    }
    let (_, cells) = logical_line(term, point);
    let same: Vec<Point> = cells
        .into_iter()
        .filter(|p| term.grid()[*p].hyperlink().as_ref() == Some(&link))
        .collect();
    Some(Link {
        target: Target::Url(link.uri().to_owned()),
        cells: spans(&same),
    })
}

/// The link under `point`, if any. `cwd`: the shell's directory, for relative paths.
pub fn link_at<T>(term: &Term<T>, point: Point, cwd: Option<&Path>) -> Option<Link> {
    if let Some(link) = osc8_at(term, point) {
        return Some(link);
    }
    let (text, cells) = logical_line(term, point);
    let at = cells.iter().position(|p| *p == point)?;
    let (range, candidate) = candidate_at(&text, at)?;
    let target = match candidate {
        Candidate::Url(url) => Target::Url(url),
        Candidate::Path { path, line, col } => {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            Target::File {
                path: resolve(&path, cwd, home.as_deref())?,
                line,
                col,
            }
        }
    };
    Some(Link {
        target,
        cells: spans(&cells[range]),
    })
}

/// GUI editors that can open a file at a line, tried in this order by
/// `open_file_with auto`: (program, how it takes `path:line:col`).
const EDITORS: &[(&str, &[&str])] = &[
    ("code", &["--goto", "{file}:{line}:{col}"]),
    ("cursor", &["--goto", "{file}:{line}:{col}"]),
    ("zed", &["{file}:{line}:{col}"]),
    ("subl", &["{file}:{line}:{col}"]),
];

fn fill(arg: &str, file: &Path, line: Option<u32>, col: Option<u32>) -> String {
    arg.replace("{file}", &file.to_string_lossy())
        .replace("{line}", &line.unwrap_or(1).to_string())
        .replace("{col}", &col.unwrap_or(1).to_string())
}

/// The command that opens `target` (no shell involved). `open_file_with`: `auto`, or
/// a command with `{file}`, `{line}`, `{col}`. `installed`: whether a program is on
/// PATH.
pub fn command(
    target: &Target,
    open_file_with: &str,
    installed: impl Fn(&str) -> bool,
) -> Option<Vec<String>> {
    match target {
        Target::Url(url) => SCHEMES
            .iter()
            .any(|s| url.starts_with(s))
            .then(|| vec!["xdg-open".to_owned(), url.clone()]),
        // A folder goes to the file manager.
        Target::File { path, .. } if path.is_dir() => Some(vec![
            "xdg-open".to_owned(),
            path.to_string_lossy().into_owned(),
        ]),
        Target::File { path, line, col } => {
            let template: Vec<String> = if open_file_with.trim() == "auto" {
                match EDITORS.iter().find(|(program, _)| installed(program)) {
                    Some((program, args)) => std::iter::once(*program)
                        .chain(args.iter().copied())
                        .map(String::from)
                        .collect(),
                    None => vec!["xdg-open".into(), "{file}".into()],
                }
            } else {
                open_file_with
                    .split_whitespace()
                    .map(String::from)
                    .collect()
            };
            let args: Vec<String> = template
                .iter()
                .map(|a| fill(a, path, *line, *col))
                .collect();
            (!args.is_empty()).then_some(args)
        }
    }
}

/// Whether `program` is on PATH.
pub fn installed(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn at(text: &str, needle: &str) -> Option<(String, Candidate)> {
        let i = text.find(needle)?;
        let char_at = text[..i].chars().count();
        let (range, c) = candidate_at(text, char_at)?;
        Some((
            text.chars().skip(range.start).take(range.len()).collect(),
            c,
        ))
    }

    #[test]
    fn urls_are_found_inside_punctuation() {
        let url = |s: &str| Candidate::Url(s.into());
        assert_eq!(
            at("see https://example.com/a?b=1.", "example"),
            Some((
                "https://example.com/a?b=1".into(),
                url("https://example.com/a?b=1")
            ))
        );
        assert_eq!(
            at("[doc](https://x.org/p)", "x.org").map(|r| r.1),
            Some(url("https://x.org/p"))
        );
        assert_eq!(
            at("<http://x.org>", "http").map(|r| r.1),
            Some(url("http://x.org"))
        );
        assert_eq!(
            at("https://en.wikipedia.org/wiki/Rust_(language)", "wiki").map(|r| r.1),
            Some(url("https://en.wikipedia.org/wiki/Rust_(language)"))
        );
        assert_eq!(at("https://", "https"), None);
        assert_eq!(at("a b", " "), None);
    }

    #[test]
    fn paths_keep_their_line_and_column() {
        let path = |p: &str, line, col| Candidate::Path {
            path: p.into(),
            line,
            col,
        };
        assert_eq!(
            at("--> src/main.rs:42:7", "main").map(|r| r.1),
            Some(path("src/main.rs", Some(42), Some(7)))
        );
        assert_eq!(
            at("error in (lib.rs:3).", "lib").map(|r| r.1),
            Some(path("lib.rs", Some(3), None))
        );
        assert_eq!(
            at("File \"/x/y.py\", line 2", "y.py").map(|r| r.1),
            Some(path("/x/y.py", None, None))
        );
        assert_eq!(
            at("open ~/notes.md", "notes").map(|r| r.1),
            Some(path("~/notes.md", None, None))
        );
        // Words that can't name a file.
        assert_eq!(at("hello world", "world"), None);
        assert_eq!(at("v1.", "v1"), None);
    }

    #[test]
    fn only_existing_files_are_links() {
        let dir = std::env::temp_dir().join(format!("fenstr-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        assert_eq!(
            resolve("src/main.rs", Some(&dir), None),
            Some(dir.join("src/main.rs"))
        );
        assert_eq!(resolve("src/nope.rs", Some(&dir), None), None);
        assert_eq!(resolve("1.6G", Some(&dir), None), None);
        assert_eq!(
            resolve("~/src/main.rs", None, Some(&dir)),
            Some(dir.join("src/main.rs"))
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn term(text: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(20, 4), VoidListener);
        Processor::<StdSyncHandler>::new().advance(&mut term, text.as_bytes());
        term
    }

    #[test]
    fn a_wrapped_url_is_one_link() {
        // 20 columns: the URL starts at column 4 and wraps onto the next line.
        let t = term("see https://example.com/abc def");
        let link = link_at(&t, Point::new(Line(1), Column(2)), None).expect("link");
        assert_eq!(link.target, Target::Url("https://example.com/abc".into()));
        assert_eq!(link.cells, vec![(Line(0), 4..=19), (Line(1), 0..=6)]);
    }

    #[test]
    fn osc8_hyperlinks_cover_their_text() {
        let t = term("a \x1b]8;;https://x.org/doc\x1b\\docs here\x1b]8;;\x1b\\ b");
        let link = link_at(&t, Point::new(Line(0), Column(4)), None).expect("link");
        assert_eq!(link.target, Target::Url("https://x.org/doc".into()));
        assert_eq!(link.cells, vec![(Line(0), 2..=10)]);
        // Other schemes are not opened.
        let t = term("\x1b]8;;javascript:alert(1)\x1b\\x\x1b]8;;\x1b\\");
        assert_eq!(link_at(&t, Point::new(Line(0), Column(0)), None), None);
    }

    #[test]
    fn files_open_in_an_editor_at_their_line() {
        let file = Target::File {
            path: "/tmp/a.rs".into(),
            line: Some(42),
            col: None,
        };
        let with = |installed: &'static [&'static str]| {
            command(&file, "auto", |p| installed.contains(&p)).unwrap_or_default()
        };
        assert_eq!(with(&["code"]), ["code", "--goto", "/tmp/a.rs:42:1"]);
        assert_eq!(with(&["zed"]), ["zed", "/tmp/a.rs:42:1"]);
        assert_eq!(with(&[]), ["xdg-open", "/tmp/a.rs"]);
        assert_eq!(
            command(&file, "nvim-qt +{line} {file}", |_| false).unwrap_or_default(),
            ["nvim-qt", "+42", "/tmp/a.rs"]
        );
        let url = Target::Url("https://x.org".into());
        assert_eq!(
            command(&url, "auto", |_| true).unwrap_or_default(),
            ["xdg-open", "https://x.org"]
        );
        assert_eq!(
            command(&Target::Url("ssh://x".into()), "auto", |_| true),
            None
        );
    }
}
