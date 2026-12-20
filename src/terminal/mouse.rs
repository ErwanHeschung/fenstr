//! Mouse reporting to programs that ask for it (vim, htop, tmux…): xterm's X10,
//! UTF-8 (1005) and SGR (1006) encodings.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    /// Motion with no button held.
    None,
    WheelUp,
    WheelDown,
}

impl Button {
    fn code(self) -> u32 {
        match self {
            Self::Left => 0,
            Self::Middle => 1,
            Self::Right => 2,
            Self::None => 3,
            Self::WheelUp => 64,
            Self::WheelDown => 65,
        }
    }

    fn is_wheel(self) -> bool {
        self.code() >= 64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Press,
    Release,
    Motion,
}

/// What the program asked for (DECSET 1000/1002/1003, 1005/1006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modes {
    pub click: bool,
    pub drag: bool,
    pub motion: bool,
    pub sgr: bool,
    pub utf8: bool,
}

impl Modes {
    /// The program wants mouse events at all (clicks are reported in every mode).
    pub fn any(self) -> bool {
        self.click || self.drag || self.motion
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub button: Button,
    pub kind: Kind,
    /// 0-based cell.
    pub col: usize,
    pub row: usize,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// Whether `modes` asks for this kind of event.
pub fn wanted(modes: Modes, kind: Kind, button: Button) -> bool {
    match kind {
        Kind::Press | Kind::Release => modes.any(),
        Kind::Motion if button == Button::None => modes.motion,
        Kind::Motion => modes.drag || modes.motion,
    }
}

/// Bytes to send, or `None` if the event can't be encoded (wheel release, or a
/// position beyond what X10 can express).
pub fn encode(report: Report, modes: Modes) -> Option<Vec<u8>> {
    if report.kind == Kind::Release && report.button.is_wheel() {
        return None;
    }
    let mut code = report.button.code();
    if report.kind == Kind::Motion {
        code += 32;
    }
    if report.shift {
        code += 4;
    }
    if report.alt {
        code += 8;
    }
    if report.ctrl {
        code += 16;
    }
    let (x, y) = (report.col as u32 + 1, report.row as u32 + 1);

    if modes.sgr {
        let end = if report.kind == Kind::Release {
            'm'
        } else {
            'M'
        };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }

    // X10 and UTF-8 encodings can't say which button was released.
    if report.kind == Kind::Release {
        code = 3 + (code & !3 & !32);
    }
    let mut out = b"\x1b[M".to_vec();
    out.push(u8::try_from(32 + code).ok()?);
    for v in [x, y] {
        let v = 32 + v;
        if modes.utf8 {
            let c = char::from_u32(v).filter(|_| v < 2048)?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        } else {
            out.push(u8::try_from(v).ok()?);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SGR: Modes = Modes {
        click: true,
        drag: false,
        motion: false,
        sgr: true,
        utf8: false,
    };
    const X10: Modes = Modes { sgr: false, ..SGR };

    fn report(button: Button, kind: Kind, col: usize, row: usize) -> Report {
        Report {
            button,
            kind,
            col,
            row,
            shift: false,
            alt: false,
            ctrl: false,
        }
    }

    #[test]
    fn sgr_press_release_and_wheel() {
        let press = report(Button::Left, Kind::Press, 4, 9);
        assert_eq!(encode(press, SGR).unwrap(), b"\x1b[<0;5;10M");
        let release = Report {
            kind: Kind::Release,
            ..press
        };
        assert_eq!(encode(release, SGR).unwrap(), b"\x1b[<0;5;10m");
        let wheel = report(Button::WheelDown, Kind::Press, 0, 0);
        assert_eq!(encode(wheel, SGR).unwrap(), b"\x1b[<65;1;1M");
        let wheel_release = Report {
            kind: Kind::Release,
            ..wheel
        };
        assert_eq!(encode(wheel_release, SGR), None);
    }

    #[test]
    fn modifiers_and_drag() {
        let drag = Report {
            ctrl: true,
            alt: true,
            ..report(Button::Right, Kind::Motion, 0, 0)
        };
        // 2 (right) + 32 (motion) + 8 (alt) + 16 (ctrl)
        assert_eq!(encode(drag, SGR).unwrap(), b"\x1b[<58;1;1M");
    }

    #[test]
    fn x10_and_utf8_encodings() {
        let press = report(Button::Middle, Kind::Press, 0, 1);
        assert_eq!(encode(press, X10).unwrap(), [0x1b, b'[', b'M', 33, 33, 34]);
        let release = Report {
            kind: Kind::Release,
            ..press
        };
        assert_eq!(encode(release, X10).unwrap()[3], 32 + 3);
        let far = report(Button::Left, Kind::Press, 300, 0);
        assert_eq!(encode(far, X10), None, "X10 stops at column 223");
        let utf8 = Modes { utf8: true, ..X10 };
        let bytes = encode(far, utf8).unwrap();
        assert_eq!(&bytes[4..6], "ō".as_bytes(), "32 + 301 = U+014D");
    }

    #[test]
    fn which_events_are_wanted() {
        let click = Modes { sgr: false, ..SGR };
        assert!(wanted(click, Kind::Press, Button::Left));
        assert!(!wanted(click, Kind::Motion, Button::Left));
        let drag = Modes {
            click: false,
            drag: true,
            ..click
        };
        assert!(wanted(drag, Kind::Motion, Button::Left));
        assert!(!wanted(drag, Kind::Motion, Button::None));
        let motion = Modes {
            click: false,
            motion: true,
            ..click
        };
        assert!(wanted(motion, Kind::Motion, Button::None));
        assert!(!Modes::default().any());
    }
}
