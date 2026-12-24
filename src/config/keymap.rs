//! Fenstr shortcuts (`map` lines). Pure: matches plain key fields, no GPUI types.
//!
//! Key names follow the windowing layer's convention: letters are lowercase with a
//! separate shift flag, other characters are the character actually produced (shift is
//! not part of them), named keys are `enter`, `pageup`, `f5`, ….

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    NewTerminal,
    CloseTerminal,
    NextTerminal,
    PrevTerminal,
    Copy,
    Paste,
    FontIncrease,
    FontDecrease,
    /// Show the terminal that needs you: waiting for an answer, failed, or done.
    NextNeedingYou,
    /// Scroll to the previous / next command's prompt (shell integration marks them).
    PreviousPrompt,
    NextPrompt,
    /// Copy what the last command (or the one jumped to) printed.
    CopyLastCommandOutput,
    /// Every terminal as a large live preview, to pick one.
    Overview,
    /// Find text in the terminal's history.
    Search,
}

impl Action {
    /// Fenstr names, plus kitty's names for the same actions (so kitty `map` lines can
    /// be copied over).
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "new_terminal" | "new_tab" | "new_tab_with_cwd" | "new_window" => Self::NewTerminal,
            "close_terminal" | "close_tab" | "close_window" => Self::CloseTerminal,
            "next_terminal" | "next_tab" | "next_window" => Self::NextTerminal,
            "prev_terminal" | "previous_tab" | "previous_window" => Self::PrevTerminal,
            "copy" | "copy_to_clipboard" => Self::Copy,
            "paste" | "paste_from_clipboard" => Self::Paste,
            "font_increase" | "increase_font_size" => Self::FontIncrease,
            "font_decrease" | "decrease_font_size" => Self::FontDecrease,
            "next_needing_you" => Self::NextNeedingYou,
            "previous_prompt" => Self::PreviousPrompt,
            "next_prompt" => Self::NextPrompt,
            "copy_last_command_output" => Self::CopyLastCommandOutput,
            "overview" => Self::Overview,
            "search" | "search_scrollback" => Self::Search,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyCombo {
    pub mods: Mods,
    pub key: String,
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.mods.ctrl, "ctrl+"),
            (self.mods.alt, "alt+"),
            (self.mods.shift, "shift+"),
            (self.mods.super_, "super+"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}

/// kitty key names → the windowing layer's names.
fn key_name(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "equal" => "=",
        "minus" => "-",
        "plus" => "+",
        "comma" => ",",
        "period" => ".",
        "slash" => "/",
        "backslash" => "\\",
        "semicolon" => ";",
        "apostrophe" => "'",
        "grave" | "grave_accent" => "`",
        "left_bracket" | "bracketleft" => "[",
        "right_bracket" | "bracketright" => "]",
        "return" | "enter" => "enter",
        "esc" | "escape" => "escape",
        "del" | "delete" => "delete",
        "ins" | "insert" => "insert",
        "page_up" | "pageup" => "pageup",
        "page_down" | "pagedown" => "pagedown",
        "space" | "tab" | "backspace" | "home" | "end" | "up" | "down" | "left" | "right" => {
            lower.as_str()
        }
        f if f.len() >= 2
            && f.starts_with('f')
            && f[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) =>
        {
            f
        }
        other if other.chars().count() == 1 => other,
        _ => return None,
    };
    Some(mapped.to_owned())
}

fn parse_mods(spec: &str, into: &mut Mods) -> Result<(), String> {
    for part in spec.split('+').filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => into.ctrl = true,
            "alt" | "opt" | "option" => into.alt = true,
            "shift" => into.shift = true,
            "super" | "cmd" | "command" | "meta" => into.super_ = true,
            other => return Err(format!("unknown modifier `{other}`")),
        }
    }
    Ok(())
}

impl KeyCombo {
    /// Parses `ctrl+shift+t`, `kitty_mod+t`, `ctrl+equal`. `kitty_mod` is `ctrl+shift`
    /// unless changed with the `kitty_mod` setting.
    pub fn parse(spec: &str, kitty_mod: &str) -> Result<Self, String> {
        if spec.contains('>') {
            return Err(format!("key sequences are not supported: `{spec}`"));
        }
        // `ctrl++` means ctrl + the plus key.
        let (mods_spec, key) = match spec.strip_suffix("++") {
            Some(m) => (m, "+"),
            None => spec.rsplit_once('+').unwrap_or(("", spec)),
        };
        let mut mods = Mods::default();
        for part in mods_spec.split('+').filter(|p| !p.is_empty()) {
            if part.eq_ignore_ascii_case("kitty_mod") {
                parse_mods(kitty_mod, &mut mods)?;
            } else {
                parse_mods(part, &mut mods)?;
            }
        }
        let key = key_name(key).ok_or_else(|| format!("unknown key `{key}`"))?;
        // Shift is folded into symbol characters (ctrl+shift+equal is reported as
        // ctrl + "+" on most layouts); it is only kept for letters and named keys.
        let is_symbol = key.chars().count() == 1 && !key.chars().all(char::is_alphabetic);
        if is_symbol {
            mods.shift = false;
        }
        Ok(Self { mods, key })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Binding {
    Bind(KeyCombo, Action),
    /// `map <keys> no_op`: removes earlier bindings for these keys.
    Unbind(KeyCombo),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    bindings: Vec<Binding>,
}

pub const DEFAULT_KITTY_MOD: &str = "ctrl+shift";

const DEFAULT_MAPS: &[(&str, Action)] = &[
    ("ctrl+shift+t", Action::NewTerminal),
    ("ctrl+shift+w", Action::CloseTerminal),
    ("ctrl+shift+right", Action::NextTerminal),
    ("ctrl+shift+left", Action::PrevTerminal),
    ("ctrl+shift+c", Action::Copy),
    ("ctrl+shift+v", Action::Paste),
    ("ctrl+equal", Action::FontIncrease),
    ("ctrl+minus", Action::FontDecrease),
    ("ctrl+shift+a", Action::NextNeedingYou),
    ("ctrl+shift+up", Action::PreviousPrompt),
    ("ctrl+shift+down", Action::NextPrompt),
    ("ctrl+shift+g", Action::CopyLastCommandOutput),
    ("ctrl+tab", Action::Overview),
    ("ctrl+shift+f", Action::Search),
];

impl Default for Keymap {
    fn default() -> Self {
        let bindings = DEFAULT_MAPS
            .iter()
            .filter_map(|(spec, action)| {
                KeyCombo::parse(spec, DEFAULT_KITTY_MOD)
                    .ok()
                    .map(|c| Binding::Bind(c, *action))
            })
            .collect();
        Self { bindings }
    }
}

impl Keymap {
    pub fn empty() -> Self {
        Self {
            bindings: Vec::new(),
        }
    }

    /// Applies one `map` line value (`<keys> <action> [args]`).
    pub fn add_map(&mut self, value: &str, kitty_mod: &str) -> Result<(), String> {
        let mut parts = value.split_whitespace();
        let keys = parts.next().ok_or("map needs keys and an action")?;
        let action = parts.next().ok_or("map needs an action")?;
        let combo = KeyCombo::parse(keys, kitty_mod)?;
        if matches!(action, "no_op" | "discard_event") {
            self.bindings.push(Binding::Unbind(combo));
            return Ok(());
        }
        // kitty's `scroll_to_prompt -1` / `1`.
        if action == "scroll_to_prompt" {
            let parsed = match parts.next().map(str::parse::<i32>) {
                Some(Ok(n)) if n < 0 => Action::PreviousPrompt,
                Some(Ok(n)) if n > 0 => Action::NextPrompt,
                _ => return Err("scroll_to_prompt takes -1 or 1".into()),
            };
            self.bindings.push(Binding::Bind(combo, parsed));
            return Ok(());
        }
        let parsed = Action::parse(action)
            .ok_or_else(|| format!("unknown or unsupported action `{action}`"))?;
        if let Some(extra) = parts.next() {
            return Err(format!(
                "action `{action}` takes no arguments (got `{extra}`)"
            ));
        }
        self.bindings.push(Binding::Bind(combo, parsed));
        Ok(())
    }

    /// The action bound to a key press, if any. Later bindings win.
    pub fn lookup(&self, mods: Mods, key: &str) -> Option<Action> {
        let pressed = KeyCombo {
            mods,
            key: key.to_owned(),
        };
        self.bindings.iter().rev().find_map(|b| match b {
            Binding::Bind(combo, action) if *combo == pressed => Some(Some(*action)),
            Binding::Unbind(combo) if *combo == pressed => Some(None),
            _ => None,
        })?
    }

    /// Effective bindings (after overrides), for diagnostics.
    #[cfg(test)]
    fn effective(&self) -> Vec<(String, Action)> {
        let mut out: Vec<(String, Action)> = Vec::new();
        for b in &self.bindings {
            let combo = match b {
                Binding::Bind(c, _) | Binding::Unbind(c) => c,
            };
            out.retain(|(k, _)| *k != combo.to_string());
            if let Binding::Bind(c, a) = b {
                out.push((c.to_string(), *a));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(ctrl: bool, shift: bool) -> Mods {
        Mods {
            ctrl,
            shift,
            ..Mods::default()
        }
    }

    #[test]
    fn defaults_match_guide() {
        let k = Keymap::default();
        assert_eq!(k.lookup(mods(true, true), "t"), Some(Action::NewTerminal));
        assert_eq!(
            k.lookup(mods(true, true), "left"),
            Some(Action::PrevTerminal)
        );
        assert_eq!(k.lookup(mods(true, false), "="), Some(Action::FontIncrease));
        assert_eq!(k.lookup(mods(true, false), "-"), Some(Action::FontDecrease));
        assert_eq!(k.lookup(mods(true, false), "t"), None);
        assert_eq!(k.effective().len(), DEFAULT_MAPS.len());
    }

    #[test]
    fn kittys_scroll_to_prompt_takes_a_direction() {
        let mut k = Keymap::empty();
        k.add_map("ctrl+shift+z scroll_to_prompt -1", DEFAULT_KITTY_MOD)
            .unwrap_or_else(|e| panic!("{e}"));
        k.add_map("ctrl+shift+x scroll_to_prompt 1", DEFAULT_KITTY_MOD)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            k.lookup(mods(true, true), "z"),
            Some(Action::PreviousPrompt)
        );
        assert_eq!(k.lookup(mods(true, true), "x"), Some(Action::NextPrompt));
        assert!(
            k.add_map("ctrl+y scroll_to_prompt", DEFAULT_KITTY_MOD)
                .is_err()
        );
        assert!(
            k.add_map("ctrl+y scroll_to_prompt 0", DEFAULT_KITTY_MOD)
                .is_err()
        );
    }

    #[test]
    fn parses_kitty_names_and_kitty_mod() {
        let c = KeyCombo::parse("kitty_mod+page_up", "ctrl+alt").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(c.key, "pageup");
        assert!(c.mods.ctrl && c.mods.alt && !c.mods.shift);
        assert_eq!(
            KeyCombo::parse("ctrl++", DEFAULT_KITTY_MOD).map(|c| c.key),
            Ok("+".into())
        );
        assert_eq!(
            KeyCombo::parse("ctrl+F5", DEFAULT_KITTY_MOD).map(|c| c.key),
            Ok("f5".into())
        );
        assert!(KeyCombo::parse("ctrl+shift+a>m", DEFAULT_KITTY_MOD).is_err());
        assert!(KeyCombo::parse("hyper+x", DEFAULT_KITTY_MOD).is_err());
        assert!(KeyCombo::parse("ctrl+nosuchkey", DEFAULT_KITTY_MOD).is_err());
    }

    #[test]
    fn shift_is_folded_into_symbols() {
        let c =
            KeyCombo::parse("ctrl+shift+plus", DEFAULT_KITTY_MOD).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(c.mods, mods(true, false));
        assert_eq!(c.key, "+");
        let c =
            KeyCombo::parse("ctrl+shift+T", DEFAULT_KITTY_MOD).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(c.mods, mods(true, true));
        assert_eq!(c.key, "t");
    }

    #[test]
    fn user_maps_override_and_unbind() {
        let mut k = Keymap::default();
        assert_eq!(
            k.add_map("ctrl+shift+t next_tab", DEFAULT_KITTY_MOD),
            Ok(())
        );
        assert_eq!(
            k.add_map("ctrl+shift+left no_op", DEFAULT_KITTY_MOD),
            Ok(())
        );
        assert_eq!(k.add_map("alt+n new_terminal", DEFAULT_KITTY_MOD), Ok(()));
        assert_eq!(k.lookup(mods(true, true), "t"), Some(Action::NextTerminal));
        assert_eq!(k.lookup(mods(true, true), "left"), None);
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        assert_eq!(k.lookup(alt, "n"), Some(Action::NewTerminal));
    }

    #[test]
    fn rejects_unsupported_actions() {
        let mut k = Keymap::empty();
        assert!(
            k.add_map("ctrl+shift+h show_scrollback", DEFAULT_KITTY_MOD)
                .is_err()
        );
        assert!(
            k.add_map(
                "ctrl+shift+equal change_font_size all +1.0",
                DEFAULT_KITTY_MOD
            )
            .is_err()
        );
        assert!(k.add_map("ctrl+shift+t", DEFAULT_KITTY_MOD).is_err());
        assert!(k.add_map("ctrl+t copy extra", DEFAULT_KITTY_MOD).is_err());
    }
}
