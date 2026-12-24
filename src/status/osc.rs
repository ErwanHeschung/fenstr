//! Scanner for the OSC sequences alacritty_terminal doesn't handle: shell integration
//! (OSC 7 cwd, OSC 133 prompt/command marks, Fenstr's private OSC 6973 command line)
//! and desktop notifications (OSC 9, OSC 99).
//!
//! It runs a second `vte` parser over the same PTY bytes as the terminal.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use alacritty_terminal::vte::{Parser, Perform};

/// Fenstr's private OSC number for the command line being run (`cmd=<base64>`).
pub const OSC_COMMAND_LINE: &[u8] = b"6973";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    /// OSC 133;A — the shell is about to draw its prompt.
    PromptStart,
    /// OSC 133;C — a command starts running.
    CommandStart,
    /// OSC 133;D — the command finished (exit code when the shell gave one).
    CommandEnd { exit_code: Option<i32> },
    /// OSC 7 — working directory (`host` is empty for "this machine").
    Cwd { host: String, path: PathBuf },
    /// OSC 6973 — the command line about to run; `None` when the shell hid it.
    CommandLine(Option<String>),
    /// OSC 9 / OSC 99 desktop notification.
    Notification { title: Option<String>, body: String },
}

#[derive(Default)]
struct Sink {
    events: Vec<ShellEvent>,
}

impl Perform for Sink {
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if let Some(event) = parse_osc(params) {
            self.events.push(event);
        }
    }
}

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// Finds the OSC sequences in PTY output. Only `ESC ]` starts one, so output without
/// it (most of it) skips the parser: it costs 40% of alacritty's own parsing time on
/// escape-heavy output otherwise. The parser restarts cleanly at any `ESC`, so the
/// bytes it skips can't confuse it, as long as an OSC still open at the end of a
/// chunk is followed into the next.
#[derive(Default)]
pub struct OscScanner {
    parser: Parser,
    sink: Sink,
    /// The parser may be inside an OSC (or just saw `ESC`): feed the next chunk whole.
    open: bool,
    /// The previous chunk ended with an `ESC` the parser didn't get.
    held_esc: bool,
}

impl OscScanner {
    /// Feeds PTY output; returns the events it completed (sequences may span calls).
    #[cfg(test)]
    pub fn advance(&mut self, bytes: &[u8]) -> Vec<ShellEvent> {
        self.advance_at(bytes).into_iter().map(|(_, e)| e).collect()
    }

    /// Like `advance`, with where each event's sequence ends in `bytes`: the terminal
    /// parser can be stopped right there (prompt marks are set at that point).
    pub fn advance_at(&mut self, bytes: &[u8]) -> Vec<(usize, ShellEvent)> {
        if bytes.is_empty() {
            return Vec::new();
        }
        // `open_before`: whether the OSC state carries into `bytes[start..]`.
        let (start, open_before) = if self.open {
            (Some(0), true)
        } else if self.held_esc && bytes.first() == Some(&b']') {
            self.parser.advance(&mut self.sink, &[ESC]);
            (Some(0), true)
        } else {
            (bytes.windows(2).position(|w| w == [ESC, b']']), false)
        };
        let Some(start) = start else {
            self.held_esc = bytes.last() == Some(&ESC);
            return Vec::new();
        };
        let fed = &bytes[start..];
        // Fed in pieces cut after each byte that can end an OSC, to know where events end.
        let mut out = Vec::new();
        let mut from = 0;
        for (i, &b) in fed.iter().enumerate() {
            if matches!(b, BEL | b'\\' | CAN | SUB) {
                self.parser.advance(&mut self.sink, &fed[from..=i]);
                from = i + 1;
                out.extend(self.sink.events.drain(..).map(|e| (start + from, e)));
            }
        }
        self.parser.advance(&mut self.sink, &fed[from..]);
        out.extend(self.sink.events.drain(..).map(|e| (bytes.len(), e)));
        self.open = still_open(fed, open_before);
        self.held_esc = false;
        out
    }
}

/// Whether an OSC may still be open after `fed` (or an `ESC` is pending at its end).
/// Errs towards "open": that only costs feeding the next chunk too.
fn still_open(fed: &[u8], open_before: bool) -> bool {
    let mut open = open_before;
    let mut i = 0;
    while i < fed.len() {
        match fed[i] {
            ESC if i + 1 == fed.len() => return true,
            ESC if fed[i + 1] == b']' => {
                open = true;
                i += 1;
            }
            // Ends the OSC (ST is ESC \; any other ESC aborts it), as do CAN and SUB.
            ESC | BEL | CAN | SUB => open = false,
            _ => {}
        }
        i += 1;
    }
    open
}

/// Parameters after the OSC number, joined back with `;` (vte splits on it, but URLs
/// and messages may contain it).
fn rest(params: &[&[u8]], from: usize) -> Vec<u8> {
    params.get(from..).unwrap_or_default().join(&b';')
}

pub fn parse_osc(params: &[&[u8]]) -> Option<ShellEvent> {
    let (&number, _) = params.split_first()?;
    match number {
        b"133" => parse_mark(params),
        b"7" => parse_cwd(&rest(params, 1)),
        OSC_COMMAND_LINE => {
            let payload = rest(params, 1);
            let encoded = payload.strip_prefix(b"cmd=")?;
            let line = decode_base64(encoded)?;
            let line = String::from_utf8_lossy(&line).into_owned();
            Some(ShellEvent::CommandLine((!line.is_empty()).then_some(line)))
        }
        b"9" => {
            // ConEmu uses OSC 9;<number>;… for other things (progress bars, …).
            let body = rest(params, 1);
            let first = params.get(1)?;
            if !first.is_empty() && first.iter().all(u8::is_ascii_digit) {
                return None;
            }
            Some(ShellEvent::Notification {
                title: None,
                body: String::from_utf8_lossy(&body).into_owned(),
            })
        }
        b"99" => parse_kitty_notification(params),
        _ => None,
    }
}

fn parse_mark(params: &[&[u8]]) -> Option<ShellEvent> {
    Some(match *params.get(1)? {
        b"A" => ShellEvent::PromptStart,
        b"C" => ShellEvent::CommandStart,
        b"D" => ShellEvent::CommandEnd {
            exit_code: params
                .get(2)
                .and_then(|c| std::str::from_utf8(c).ok())
                .and_then(|c| c.parse().ok()),
        },
        _ => return None,
    })
}

/// `file://host/path` (percent-encoded), also kitty's `kitty-shell-cwd://`.
fn parse_cwd(url: &[u8]) -> Option<ShellEvent> {
    let rest = url
        .strip_prefix(b"file://")
        .or_else(|| url.strip_prefix(b"kitty-shell-cwd://"))?;
    let slash = rest.iter().position(|&b| b == b'/')?;
    let (host, path) = rest.split_at(slash);
    let host = String::from_utf8_lossy(host);
    let host = if host == "localhost" { "" } else { &host };
    Some(ShellEvent::Cwd {
        host: host.to_owned(),
        path: PathBuf::from(OsString::from_vec(percent_decode(path))),
    })
}

/// kitty's protocol: `99;key=value:key=value;payload` with `p=title|body`, `e=1` for
/// base64. Multi-part notifications (`d=0`) are shown part by part.
fn parse_kitty_notification(params: &[&[u8]]) -> Option<ShellEvent> {
    let meta = String::from_utf8_lossy(params.get(1)?).into_owned();
    let payload = rest(params, 2);
    let mut title = true;
    let mut base64 = false;
    for kv in meta.split(':') {
        match kv.split_once('=') {
            Some(("p", "body")) => title = false,
            Some(("p", "title")) => title = true,
            Some(("p", _)) => return None, // icons, buttons, queries…
            Some(("e", "1")) => base64 = true,
            _ => {}
        }
    }
    let text = if base64 {
        decode_base64(&payload)?
    } else {
        payload
    };
    let text = String::from_utf8_lossy(&text).into_owned();
    if text.is_empty() {
        return None;
    }
    Some(if title {
        ShellEvent::Notification {
            title: Some(text),
            body: String::new(),
        }
    } else {
        ShellEvent::Notification {
            title: None,
            body: text,
        }
    })
}

fn percent_decode(input: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%'
            && let (Some(h), Some(l)) = (
                input.get(i + 1).copied().and_then(hex),
                input.get(i + 2).copied().and_then(hex),
            )
        {
            out.push(h << 4 | l);
            i += 3;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    out
}

/// Standard base64 (padding optional). `None` on invalid input.
fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let input: Vec<u8> = input
        .iter()
        .copied()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let trimmed = input
        .strip_suffix(b"==")
        .or_else(|| input.strip_suffix(b"="));
    let data = trimmed.unwrap_or(&input);
    if data.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() * 3 / 4);
    for chunk in data.chunks(4) {
        let mut acc = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            acc |= value(c)? << (18 - 6 * i);
        }
        let bytes = acc.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(input: &[u8]) -> Vec<ShellEvent> {
        OscScanner::default().advance(input)
    }

    #[test]
    fn events_come_with_where_their_sequence_ends() {
        let input = b"ab\x1b]133;A\x07cd\x1b]133;C\x1b\\ef";
        let found = OscScanner::default().advance_at(input);
        let ends: Vec<usize> = found.iter().map(|(end, _)| *end).collect();
        assert_eq!(ends, [10, 21]);
        assert_eq!(&input[ends[0]..ends[0] + 2], b"cd");
        assert_eq!(&input[ends[1]..], b"ef");
    }

    #[test]
    fn prompt_and_command_marks() {
        let events =
            scan(b"\x1b]133;A\x07$ ls\r\n\x1b]133;C\x07out\x1b]133;D;2\x1b\\\x1b]133;D\x07");
        assert_eq!(
            events,
            vec![
                ShellEvent::PromptStart,
                ShellEvent::CommandStart,
                ShellEvent::CommandEnd { exit_code: Some(2) },
                ShellEvent::CommandEnd { exit_code: None },
            ]
        );
    }

    #[test]
    fn cwd_is_percent_decoded() {
        let events = scan(b"\x1b]7;file://box/home/u/My%20Docs/%C3%A9t%C3%A9;x\x07");
        assert_eq!(
            events,
            vec![ShellEvent::Cwd {
                host: "box".into(),
                path: PathBuf::from("/home/u/My Docs/été;x"),
            }]
        );
        let local = scan(b"\x1b]7;file://localhost/tmp\x07");
        assert!(matches!(&local[0], ShellEvent::Cwd { host, .. } if host.is_empty()));
        assert!(scan(b"\x1b]7;http://x/y\x07").is_empty());
    }

    #[test]
    fn command_line_is_base64() {
        // printf 'git commit -m "a;b"' | base64
        let events = scan(b"\x1b]6973;cmd=Z2l0IGNvbW1pdCAtbSAiYTtiIg==\x07\x1b]6973;cmd=\x07");
        assert_eq!(
            events,
            vec![
                ShellEvent::CommandLine(Some("git commit -m \"a;b\"".into())),
                ShellEvent::CommandLine(None),
            ]
        );
        assert!(scan(b"\x1b]6973;cmd=!!!\x07").is_empty());
    }

    /// A realistic stream: prompt marks, a CSI-colored line, an OSC aborted by CAN, ST
    /// and BEL terminators, a lone ESC sequence, and UTF-8 text.
    const STREAM: &[u8] = b"\x1b]133;A\x07\x1b[1;32m~/p\x1b[0m $ ls\r\n\
        \x1b]133;C\x07\x1b]6973;cmd=bHM=\x07caf\xc3\xa9 \x1b[38;2;1;2;3mx\x1b[m\r\n\
        \x1b]7;file://h/tmp\x1b\\\x1b]9;half\x18\x1b(B\x1b]133;D;1\x07\x1b]9;done\x07tail";

    /// The fast path must find exactly what feeding everything finds, wherever reads
    /// split the stream.
    #[test]
    fn skipping_never_changes_the_events() {
        let mut reference = Parser::new();
        let mut sink = Sink::default();
        reference.advance(&mut sink, STREAM);
        let expected = sink.events;
        assert_eq!(expected.len(), 7, "{expected:?}");
        for a in 0..=STREAM.len() {
            for b in a..=STREAM.len() {
                let mut scanner = OscScanner::default();
                let mut events = scanner.advance(&STREAM[..a]);
                events.extend(scanner.advance(&STREAM[a..b]));
                events.extend(scanner.advance(&STREAM[b..]));
                assert_eq!(events, expected, "split at {a} and {b}");
            }
        }
    }

    #[test]
    fn plain_output_closes_nothing() {
        let mut scanner = OscScanner::default();
        assert!(scanner.advance(b"\x1b]133;A\x07").len() == 1);
        assert!(!scanner.open);
        assert!(
            scanner
                .advance(b"lots of text \x1b[31mred\x1b[m")
                .is_empty()
        );
        assert!(!scanner.open && !scanner.held_esc);
    }

    #[test]
    fn sequences_split_across_reads() {
        let mut scanner = OscScanner::default();
        assert!(scanner.advance(b"text\x1b]13").is_empty());
        assert_eq!(scanner.advance(b"3;C\x07"), vec![ShellEvent::CommandStart]);
    }

    #[test]
    fn notifications() {
        assert_eq!(
            scan(b"\x1b]9;Build done; 3 warnings\x07"),
            vec![ShellEvent::Notification {
                title: None,
                body: "Build done; 3 warnings".into()
            }]
        );
        assert!(scan(b"\x1b]9;4;1;50\x07").is_empty(), "ConEmu progress");
        assert_eq!(
            scan(b"\x1b]99;i=1:p=body;Tests passed\x1b\\"),
            vec![ShellEvent::Notification {
                title: None,
                body: "Tests passed".into()
            }]
        );
        assert_eq!(
            scan(b"\x1b]99;e=1;SGVsbG8=\x1b\\"),
            vec![ShellEvent::Notification {
                title: Some("Hello".into()),
                body: String::new()
            }]
        );
    }

    #[test]
    fn base64_decoding() {
        assert_eq!(decode_base64(b"").unwrap(), b"");
        assert_eq!(decode_base64(b"YQ").unwrap(), b"a");
        assert_eq!(decode_base64(b"YWI=").unwrap(), b"ab");
        assert_eq!(decode_base64(b"YWJj").unwrap(), b"abc");
        assert!(decode_base64(b"Y").is_none());
    }

    #[test]
    fn unrelated_sequences_are_ignored() {
        assert!(scan(b"\x1b]0;title\x07\x1b[31mred\x1b]52;c;eA==\x07").is_empty());
    }
}
