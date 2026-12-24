//! Keystroke → bytes sent to the PTY (xterm encoding). Pure, no GPUI types: the view
//! converts a `gpui::Keystroke` into [`KeyInput`].

/// A key press as reported by the windowing layer.
///
/// `key` is the key name with modifiers stripped (`"a"`, `"enter"`, `"up"`, `"f5"` …).
/// `text` is the character it would type, if any (`"A"` for shift+a, `None` for ctrl+c).
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyInput<'a> {
    pub key: &'a str,
    pub text: Option<&'a str>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Terminal modes that change key encoding.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyModes {
    /// DECCKM: arrows/Home/End send `ESC O x` instead of `ESC [ x`.
    pub app_cursor: bool,
}

const ESC: u8 = 0x1b;

impl KeyInput<'_> {
    /// xterm modifier parameter: 1 + shift + 2·alt + 4·ctrl. `None` when unmodified.
    fn modifier_param(&self) -> Option<u8> {
        let m = u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl);
        (m != 0).then_some(m + 1)
    }
}

/// Encodes a key press, or returns `None` if it produces no terminal input (modifier-only
/// keys, unknown keys).
pub fn encode(input: &KeyInput, modes: KeyModes) -> Option<Vec<u8>> {
    if let Some(bytes) = encode_special(input, modes) {
        return Some(bytes);
    }
    if input.ctrl
        && let Some(byte) = ctrl_byte(input.key)
    {
        return Some(with_alt(input.alt, vec![byte]));
    }
    let text = input.text.filter(|t| !t.is_empty())?;
    Some(with_alt(input.alt, text.as_bytes().to_vec()))
}

fn with_alt(alt: bool, mut bytes: Vec<u8>) -> Vec<u8> {
    if alt {
        bytes.insert(0, ESC);
    }
    bytes
}

/// Named keys (arrows, function keys, editing keys, enter, tab …).
fn encode_special(input: &KeyInput, modes: KeyModes) -> Option<Vec<u8>> {
    let simple = |bytes: &[u8]| Some(with_alt(input.alt, bytes.to_vec()));
    match input.key {
        "enter" => simple(b"\r"),
        "escape" => simple(&[ESC]),
        "backspace" if input.ctrl => simple(&[0x08]),
        "backspace" => simple(&[0x7f]),
        "tab" if input.shift => Some(b"\x1b[Z".to_vec()),
        "tab" => simple(b"\t"),
        "space" if input.ctrl => simple(&[0x00]),
        "space" => simple(b" "),
        "up" => Some(cursor_key(b'A', input, modes)),
        "down" => Some(cursor_key(b'B', input, modes)),
        "right" => Some(cursor_key(b'C', input, modes)),
        "left" => Some(cursor_key(b'D', input, modes)),
        "home" => Some(cursor_key(b'H', input, modes)),
        "end" => Some(cursor_key(b'F', input, modes)),
        "insert" => Some(tilde_key(2, input)),
        "delete" => Some(tilde_key(3, input)),
        "pageup" => Some(tilde_key(5, input)),
        "pagedown" => Some(tilde_key(6, input)),
        "f1" => Some(ss3_key(b'P', input)),
        "f2" => Some(ss3_key(b'Q', input)),
        "f3" => Some(ss3_key(b'R', input)),
        "f4" => Some(ss3_key(b'S', input)),
        "f5" => Some(tilde_key(15, input)),
        "f6" => Some(tilde_key(17, input)),
        "f7" => Some(tilde_key(18, input)),
        "f8" => Some(tilde_key(19, input)),
        "f9" => Some(tilde_key(20, input)),
        "f10" => Some(tilde_key(21, input)),
        "f11" => Some(tilde_key(23, input)),
        "f12" => Some(tilde_key(24, input)),
        _ => None,
    }
}

/// Arrows, Home, End: `CSI x` / `SS3 x` (app cursor) / `CSI 1;m x` (modified).
fn cursor_key(final_byte: u8, input: &KeyInput, modes: KeyModes) -> Vec<u8> {
    match input.modifier_param() {
        Some(m) => format!("\x1b[1;{m}{}", final_byte as char).into_bytes(),
        None if modes.app_cursor => vec![ESC, b'O', final_byte],
        None => vec![ESC, b'[', final_byte],
    }
}

/// F1–F4: `SS3 x` / `CSI 1;m x` (modified).
fn ss3_key(final_byte: u8, input: &KeyInput) -> Vec<u8> {
    match input.modifier_param() {
        Some(m) => format!("\x1b[1;{m}{}", final_byte as char).into_bytes(),
        None => vec![ESC, b'O', final_byte],
    }
}

/// `CSI n ~` / `CSI n;m ~` (modified).
fn tilde_key(n: u8, input: &KeyInput) -> Vec<u8> {
    match input.modifier_param() {
        Some(m) => format!("\x1b[{n};{m}~").into_bytes(),
        None => format!("\x1b[{n}~").into_bytes(),
    }
}

/// Bytes to send for pasted text.
///
/// With bracketed paste (requested by the shell/editor) the text is wrapped in
/// `ESC[200~ … ESC[201~`, and ESC bytes are removed so pasted content can't end the
/// bracket early and have the rest run as typed commands. Without it, line breaks are
/// sent as carriage returns, like the Enter key.
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let mut out = b"\x1b[200~".to_vec();
        out.extend(text.bytes().filter(|&b| b != ESC));
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

/// Text to paste for files dropped on the terminal, like other terminals do: each
/// path shell-quoted when it needs it, separated and followed by a space. Claude Code
/// turns a pasted image path into an attached image.
pub fn dropped_paths(paths: &[std::path::PathBuf]) -> String {
    let mut out = String::new();
    for path in paths {
        out.push_str(&shell_quote(&path.to_string_lossy()));
        out.push(' ');
    }
    out
}

/// `word` as one shell word: as is when every character is safe, else in single quotes.
fn shell_quote(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "/._-+,:@%=".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// C0 control code for ctrl+key.
fn ctrl_byte(key: &str) -> Option<u8> {
    let mut chars = key.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | '2' => Some(0x00),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '/' | '7' => Some(0x1f),
        '8' | '?' => Some(0x7f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn dropped_paths_are_quoted_only_when_needed() {
        use std::path::PathBuf;
        let paths = [
            PathBuf::from("/home/me/shot.png"),
            PathBuf::from("/home/me/My Pictures/l'été.jpg"),
        ];
        assert_eq!(
            dropped_paths(&paths),
            "/home/me/shot.png '/home/me/My Pictures/l'\\''été.jpg' "
        );
        assert_eq!(dropped_paths(&[]), "");
    }
    use super::*;

    fn key(key: &str) -> KeyInput<'_> {
        KeyInput {
            key,
            ..Default::default()
        }
    }

    fn enc(input: KeyInput) -> Vec<u8> {
        encode(&input, KeyModes::default()).unwrap_or_default()
    }

    #[test]
    fn plain_text() {
        assert_eq!(
            enc(KeyInput {
                key: "a",
                text: Some("a"),
                ..Default::default()
            }),
            b"a"
        );
        assert_eq!(
            enc(KeyInput {
                key: "a",
                text: Some("A"),
                shift: true,
                ..Default::default()
            }),
            b"A"
        );
        assert_eq!(
            enc(KeyInput {
                key: "e",
                text: Some("é"),
                ..Default::default()
            }),
            "é".as_bytes()
        );
    }

    #[test]
    fn control_codes() {
        let ctrl = |k| KeyInput {
            key: k,
            ctrl: true,
            ..Default::default()
        };
        assert_eq!(enc(ctrl("c")), [0x03]);
        assert_eq!(enc(ctrl("a")), [0x01]);
        assert_eq!(enc(ctrl("[")), [0x1b]);
        assert_eq!(enc(ctrl("space")), [0x00]);
        assert_eq!(enc(ctrl("backspace")), [0x08]);
    }

    #[test]
    fn alt_prefixes_escape() {
        assert_eq!(
            enc(KeyInput {
                key: "b",
                text: Some("b"),
                alt: true,
                ..Default::default()
            }),
            b"\x1bb"
        );
        assert_eq!(
            enc(KeyInput {
                key: "enter",
                alt: true,
                ..Default::default()
            }),
            b"\x1b\r"
        );
    }

    #[test]
    fn named_keys() {
        assert_eq!(enc(key("enter")), b"\r");
        assert_eq!(enc(key("backspace")), [0x7f]);
        assert_eq!(enc(key("tab")), b"\t");
        assert_eq!(
            enc(KeyInput {
                key: "tab",
                shift: true,
                ..Default::default()
            }),
            b"\x1b[Z"
        );
        assert_eq!(enc(key("delete")), b"\x1b[3~");
        assert_eq!(enc(key("pageup")), b"\x1b[5~");
        assert_eq!(enc(key("f1")), b"\x1bOP");
        assert_eq!(enc(key("f5")), b"\x1b[15~");
        assert_eq!(enc(key("f12")), b"\x1b[24~");
    }

    #[test]
    fn arrows_respect_app_cursor_and_modifiers() {
        assert_eq!(enc(key("up")), b"\x1b[A");
        let app = KeyModes { app_cursor: true };
        assert_eq!(encode(&key("up"), app).unwrap_or_default(), b"\x1bOA");
        assert_eq!(
            enc(KeyInput {
                key: "left",
                ctrl: true,
                ..Default::default()
            }),
            b"\x1b[1;5D"
        );
        assert_eq!(
            enc(KeyInput {
                key: "right",
                shift: true,
                alt: true,
                ..Default::default()
            }),
            b"\x1b[1;4C"
        );
    }

    #[test]
    fn paste_plain_and_bracketed() {
        assert_eq!(paste("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(paste("ls\n", true), b"\x1b[200~ls\n\x1b[201~");
        // An embedded end-of-paste marker must not escape the bracket.
        assert_eq!(
            paste("x\x1b[201~rm -rf ~\n", true),
            b"\x1b[200~x[201~rm -rf ~\n\x1b[201~"
        );
    }

    #[test]
    fn modifier_only_keys_send_nothing() {
        assert!(encode(&key("shift"), KeyModes::default()).is_none());
        assert!(encode(&key("control"), KeyModes::default()).is_none());
    }
}
