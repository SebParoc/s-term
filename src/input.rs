use std::collections::HashMap;

use egui::{Key, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    SplitStacked,
    SplitSideBySide,
    ClosePane,
    NewTab,
    NewWindow,
    NextTab,
    PrevTab,
    SelectTab(usize),
    NextPane,
    PrevPane,
    Focus(Dir),
    Resize(Dir),
    ToggleZoom,
    FontBigger,
    FontSmaller,
    FontReset,
    ScrollPageUp,
    ScrollPageDown,
    ScrollTop,
    ScrollBottom,
    PrevPrompt,
    NextPrompt,
    CopyLastOutput,
    BroadcastAll,
    BroadcastOff,
    ToggleSidebar,
    /// Reopen the newest History entry.
    ReopenClosed,
    ShowHistory,
    Find,
    AskSelection,
    OpenPalette,
    OpenSettings,
    Quit,
}

/// One parsed keyboard shortcut (`Ctrl+Shift+F`, `Alt+Left`, …).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keybind {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl Keybind {
    pub fn matches(self, key: Key, m: Modifiers) -> bool {
        self.key == key && self.ctrl == m.ctrl && self.shift == m.shift && self.alt == m.alt
    }

    pub fn format(self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(key_label(self.key));
        parts.join("+")
    }

    pub fn parse(s: &str) -> Option<Self> {
        let (mut ctrl, mut shift, mut alt) = (false, false, false);
        let mut key = None;
        for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "shift" => shift = true,
                "alt" | "meta" => alt = true,
                other => key = parse_key(other),
            }
        }
        Some(Self { ctrl, shift, alt, key: key? })
    }
}

fn key_label(k: Key) -> &'static str {
    match k {
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Equals => "=",
        Key::Plus => "+",
        Key::Minus => "-",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Semicolon => ";",
        _ => k.name(),
    }
}

fn parse_key(s: &str) -> Option<Key> {
    Some(match s {
        "left" | "arrowleft" | "←" => Key::ArrowLeft,
        "right" | "arrowright" | "→" => Key::ArrowRight,
        "up" | "arrowup" | "↑" => Key::ArrowUp,
        "down" | "arrowdown" | "↓" => Key::ArrowDown,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "home" => Key::Home,
        "end" => Key::End,
        "tab" => Key::Tab,
        "enter" | "return" => Key::Enter,
        "space" => Key::Space,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "insert" | "ins" => Key::Insert,
        "=" | "equals" => Key::Equals,
        "+" | "plus" => Key::Plus,
        "-" | "minus" => Key::Minus,
        "," | "comma" => Key::Comma,
        "." | "period" => Key::Period,
        "/" | "slash" => Key::Slash,
        "\\" | "backslash" => Key::Backslash,
        "[" | "openbracket" => Key::OpenBracket,
        "]" | "closebracket" => Key::CloseBracket,
        ";" | "semicolon" => Key::Semicolon,
        "0" => Key::Num0,
        "1" => Key::Num1,
        "2" => Key::Num2,
        "3" => Key::Num3,
        "4" => Key::Num4,
        "5" => Key::Num5,
        "6" => Key::Num6,
        "7" => Key::Num7,
        "8" => Key::Num8,
        "9" => Key::Num9,
        _ => Key::from_name(s)?,
    })
}

/// Customizable actions shown in Settings → Keybindings: `(config_id, label, default_shortcut, action)`.
pub const BINDABLE_ACTIONS: &[(&str, &str, &str, Action)] = &[
    ("palette", "Command palette", "Ctrl+Shift+P", Action::OpenPalette),
    ("settings", "Settings", "Ctrl+,", Action::OpenSettings),
    ("new-tab", "New tab", "Ctrl+Shift+T", Action::NewTab),
    ("split-right", "Split right", "Ctrl+Shift+E", Action::SplitSideBySide),
    ("split-down", "Split down", "Ctrl+Shift+O", Action::SplitStacked),
    ("close-pane", "Close pane", "Ctrl+Shift+W", Action::ClosePane),
    ("reopen-closed", "Reopen closed tab", "Ctrl+Shift+R", Action::ReopenClosed),
    ("history", "History", "Ctrl+Shift+H", Action::ShowHistory),
    ("find", "Find in scrollback", "Ctrl+Shift+F", Action::Find),
    ("ask-selection", "Ask S-term about selection", "Ctrl+Shift+A", Action::AskSelection),
    ("copy-last-output", "Copy last command output", "Ctrl+Shift+L", Action::CopyLastOutput),
    ("prev-prompt", "Jump to previous prompt", "Ctrl+Alt+Up", Action::PrevPrompt),
    ("next-prompt", "Jump to next prompt", "Ctrl+Alt+Down", Action::NextPrompt),
    ("zoom-pane", "Maximize / restore pane", "Ctrl+Shift+X", Action::ToggleZoom),
    ("new-window", "New window", "Ctrl+Shift+N", Action::NewWindow),
    ("toggle-sidebar", "Toggle side panel", "Ctrl+Shift+B", Action::ToggleSidebar),
    ("broadcast-all", "Broadcast input to all panes", "Alt+A", Action::BroadcastAll),
    ("broadcast-off", "Stop broadcasting", "Alt+O", Action::BroadcastOff),
    ("quit", "Quit S-term", "Ctrl+Shift+Q", Action::Quit),
];

fn action_id(a: Action) -> Option<&'static str> {
    BINDABLE_ACTIONS.iter().find(|(_, _, _, act)| *act == a).map(|(id, ..)| *id)
}

fn arrow(key: Key) -> Option<Dir> {
    Some(match key {
        Key::ArrowLeft => Dir::Left,
        Key::ArrowRight => Dir::Right,
        Key::ArrowUp => Dir::Up,
        Key::ArrowDown => Dir::Down,
        _ => return None,
    })
}

fn digit_tab(key: Key) -> Option<usize> {
    Some(match key {
        Key::Num1 => 0,
        Key::Num2 => 1,
        Key::Num3 => 2,
        Key::Num4 => 3,
        Key::Num5 => 4,
        Key::Num6 => 5,
        Key::Num7 => 6,
        Key::Num8 => 7,
        Key::Num9 => 8,
        _ => return None,
    })
}

/// Maps a key + modifiers to an `Action`, applying user overrides from `Config::keybindings`.
pub fn action_for_with(key: Key, m: Modifiers, overrides: &HashMap<String, String>) -> Option<Action> {
    if !overrides.is_empty() {
        for &(id, _, _, act) in BINDABLE_ACTIONS {
            if let Some(spec) = overrides.get(id) {
                if !spec.is_empty() && Keybind::parse(spec).is_some_and(|kb| kb.matches(key, m)) {
                    return Some(act);
                }
            }
        }
    }
    let def = action_for(key, m)?;
    // If the user explicitly rebound or unbound this action, suppress its default shortcut.
    if action_id(def).is_some_and(|id| overrides.contains_key(id)) {
        return None;
    }
    Some(def)
}

/// Default Terminator-style keybindings. Copy/paste (Ctrl+Shift+C/V) arrive as egui Copy/Paste events.
pub fn action_for(key: Key, m: Modifiers) -> Option<Action> {
    use Action::*;
    let (ctrl, shift, alt) = (m.ctrl, m.shift, m.alt);

    if ctrl && shift && !alt {
        if let Some(d) = arrow(key) {
            return Some(Resize(d));
        }
        return match key {
            Key::O => Some(SplitStacked),
            Key::E => Some(SplitSideBySide),
            Key::W => Some(ClosePane),
            Key::T => Some(NewTab),
            Key::Q => Some(Quit),
            Key::X => Some(ToggleZoom),
            Key::B => Some(ToggleSidebar),
            Key::R => Some(ReopenClosed),
            Key::H => Some(ShowHistory),
            Key::F => Some(Find),
            Key::A => Some(AskSelection),
            Key::L => Some(CopyLastOutput),
            Key::N => Some(NewWindow),
            Key::P => Some(OpenPalette),
            Key::Tab => Some(PrevTab),
            Key::Plus | Key::Equals => Some(FontBigger),
            _ => None,
        };
    }
    if ctrl && alt && !shift {
        return match key {
            Key::ArrowUp => Some(PrevPrompt),
            Key::ArrowDown => Some(NextPrompt),
            _ => None,
        };
    }
    if ctrl && !shift && !alt {
        return match key {
            Key::PageUp => Some(PrevTab),
            Key::PageDown | Key::Tab => Some(NextTab),
            Key::Plus | Key::Equals => Some(FontBigger),
            Key::Minus => Some(FontSmaller),
            Key::Num0 => Some(FontReset),
            Key::Comma => Some(OpenSettings),
            _ => None,
        };
    }
    if alt && !ctrl && !shift {
        if let Some(d) = arrow(key) {
            return Some(Focus(d));
        }
        if let Some(i) = digit_tab(key) {
            return Some(SelectTab(i));
        }
        return match key {
            Key::A => Some(BroadcastAll),
            Key::O => Some(BroadcastOff),
            _ => None,
        };
    }
    if shift && !ctrl && !alt {
        return match key {
            Key::PageUp => Some(ScrollPageUp),
            Key::PageDown => Some(ScrollPageDown),
            Key::Home => Some(ScrollTop),
            Key::End => Some(ScrollBottom),
            _ => None,
        };
    }
    None
}

fn single_char(key: Key) -> Option<u8> {
    let name = key.name();
    (name.len() == 1).then(|| name.as_bytes()[0])
}

/// Bytes to send to the PTY for a key press that does not produce a Text event on its own
/// (special keys, Ctrl/Alt combos). Returns `(bytes, suppress_following_text)`.
pub fn key_to_bytes(key: Key, m: Modifiers, app_cursor: bool) -> Option<(Vec<u8>, bool)> {
    // xterm modifier parameter: 1 + shift + 2*alt + 4*ctrl
    let modp = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let cursor = |c: char| {
        if modp > 1 {
            format!("\x1b[1;{modp}{c}")
        } else if app_cursor {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        }
    };
    let ss3 = |c: char| if modp > 1 { format!("\x1b[1;{modp}{c}") } else { format!("\x1bO{c}") };
    let tilde = |n: u8| if modp > 1 { format!("\x1b[{n};{modp}~") } else { format!("\x1b[{n}~") };

    let s: String = match key {
        Key::ArrowUp => cursor('A'),
        Key::ArrowDown => cursor('B'),
        Key::ArrowRight => cursor('C'),
        Key::ArrowLeft => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => ss3('P'),
        Key::F2 => ss3('Q'),
        Key::F3 => ss3('R'),
        Key::F4 => ss3('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        // Shift+Enter / Alt+Enter -> ESC CR: a newline in Claude Code & friends instead of submit.
        Key::Enter if m.shift || m.alt => "\x1b\r".into(),
        Key::Enter => "\r".into(),
        Key::Tab if m.shift => "\x1b[Z".into(),
        Key::Tab => "\t".into(),
        Key::Backspace if m.ctrl => "\x08".into(),
        Key::Backspace if m.alt => "\x1b\x7f".into(),
        Key::Backspace => "\x7f".into(),
        Key::Escape => "\x1b".into(),
        _ => {
            let ch = single_char(key);
            if m.ctrl {
                let b = match (key, ch) {
                    (Key::Space, _) => 0x00,
                    (_, Some(c)) if c.is_ascii_alphabetic() => c.to_ascii_lowercase() & 0x1f,
                    (_, Some(b'2')) => 0x00,
                    (_, Some(c @ b'3'..=b'7')) => c - b'3' + 0x1b,
                    (_, Some(b'8')) => 0x7f,
                    (Key::OpenBracket, _) => 0x1b,
                    (Key::Backslash, _) => 0x1c,
                    (Key::CloseBracket, _) => 0x1d,
                    (Key::Slash, _) => 0x1f,
                    _ => return None,
                };
                let mut v = Vec::new();
                if m.alt {
                    v.push(0x1b);
                }
                v.push(b);
                return Some((v, true));
            }
            if m.alt {
                // Meta sends ESC prefix: Alt+b -> ESC b (readline word-back etc.)
                if let Some(c) = ch.filter(|c| c.is_ascii_alphanumeric()) {
                    let c = if m.shift { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() };
                    return Some((vec![0x1b, c], true));
                }
            }
            return None;
        }
    };
    Some((s.into_bytes(), false))
}

/// Encode a mouse event at a 0-based cell (xterm protocol): buttons 0-2 are left, middle and right, 64/65 the
/// wheel up and down; add 32 for a move with the button held (35 for a move with none) and `mouse_mods`.
pub fn mouse_report(button: u8, col: usize, row: usize, sgr: bool, pressed: bool) -> Vec<u8> {
    if sgr {
        format!("\x1b[<{button};{};{}{}", col + 1, row + 1, if pressed { 'M' } else { 'm' }).into_bytes()
    } else {
        // Legacy X10 encoding: each value offset by 32, limited to 223. A release doesn't say which button (3).
        let enc = |v: usize| (32 + v + 1).min(255) as u8;
        let button = if pressed { button } else { (button & !3) | 3 };
        vec![0x1b, b'[', b'M', 32 + button, enc(col), enc(row)]
    }
}

/// The Alt and Ctrl bits of a mouse report. Shift isn't sent: with Shift held the mouse stays with S-term.
pub fn mouse_mods(m: Modifiers) -> u8 {
    8 * m.alt as u8 + 16 * m.ctrl as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_reports() {
        assert_eq!(mouse_report(64, 0, 0, true, true), b"\x1b[<64;1;1M");
        assert_eq!(mouse_report(65, 9, 4, false, true), vec![0x1b, b'[', b'M', 97, 42, 37]);
    }

    #[test]
    fn button_reports() {
        assert_eq!(mouse_report(0, 4, 2, true, true), b"\x1b[<0;5;3M");
        assert_eq!(mouse_report(32, 5, 2, true, true), b"\x1b[<32;6;3M");
        assert_eq!(mouse_report(0, 5, 2, true, false), b"\x1b[<0;6;3m");
        // X10 has no button in a release, but keeps the modifiers.
        assert_eq!(mouse_report(16 + 2, 0, 0, false, false), vec![0x1b, b'[', b'M', 32 + 16 + 3, 33, 33]);
    }

    #[test]
    fn ctrl_c_is_etx() {
        let m = Modifiers { ctrl: true, command: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::C, m, false).unwrap().0, vec![3]);
    }

    #[test]
    fn plain_letter_is_left_to_text_event() {
        assert!(key_to_bytes(Key::A, Modifiers::NONE, false).is_none());
    }

    #[test]
    fn app_cursor_arrows() {
        assert_eq!(key_to_bytes(Key::ArrowUp, Modifiers::NONE, true).unwrap().0, b"\x1bOA");
        assert_eq!(key_to_bytes(Key::ArrowUp, Modifiers::NONE, false).unwrap().0, b"\x1b[A");
    }

    #[test]
    fn terminator_bindings() {
        let cs = Modifiers { ctrl: true, shift: true, command: true, ..Default::default() };
        assert_eq!(action_for(Key::O, cs), Some(Action::SplitStacked));
        assert_eq!(action_for(Key::E, cs), Some(Action::SplitSideBySide));
        let alt = Modifiers { alt: true, ..Default::default() };
        assert_eq!(action_for(Key::ArrowLeft, alt), Some(Action::Focus(Dir::Left)));
        assert_eq!(action_for(Key::Num3, alt), Some(Action::SelectTab(2)));
    }

    #[test]
    fn keybind_parse_format_and_override() {
        let kb = Keybind::parse("Ctrl+Shift+K").unwrap();
        assert_eq!(kb.format(), "Ctrl+Shift+K");
        let mut ov = HashMap::new();
        ov.insert("find".into(), "Ctrl+Shift+K".into());
        let cs = Modifiers { ctrl: true, shift: true, command: true, ..Default::default() };
        assert_eq!(action_for_with(Key::K, cs, &ov), Some(Action::Find));
        assert_eq!(action_for_with(Key::F, cs, &ov), None); // old default suppressed
    }
}
