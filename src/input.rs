use std::collections::HashMap;

use alacritty_terminal::term::TermMode;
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
    /// The pane changes places with its neighbour that way, or goes along that edge of the tab.
    MovePane(Dir),
    /// The pane gets a tab of its own.
    PaneToTab,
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
    /// Puts a letter on each path, address, hash and the like in the pane, to copy, open or type it.
    PickText,
    /// Paste the primary selection (the text last selected in any program), as middle-click does.
    PastePrimary,
    BroadcastAll,
    BroadcastOff,
    ToggleSidebar,
    /// Reopen the newest History entry.
    ReopenClosed,
    ShowHistory,
    /// The AI usage view, or away with it; and the Launchpad.
    ShowUsage,
    ShowLaunchpad,
    /// The Explorer, with the keyboard in its search.
    GoToFile,
    /// Closes the file on show, or shows the last one again.
    ToggleFile,
    /// The dialog for a new task: an agent that starts with it, on a branch in a worktree of its own or here.
    NewBranch,
    /// Opens the field of the agent that most needs a word, in the roster.
    WriteToAgent,
    /// The nth answer (from 0) of the agent at the top of the roster, from any pane.
    AnswerAgent(usize),
    /// Every change of the project in one scroll, beside the panes; and its next and previous change.
    Review,
    ReviewNext,
    ReviewPrev,
    /// The cursor goes to the commit message, from anywhere.
    CommitMessage,
    Find,
    AskSelection,
    OpenPalette,
    OpenSettings,
    /// Go to the next pane whose program waits for the user, then to one that failed or finished.
    NextWaiting,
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
    ("palette", "Go to or run anything", "Ctrl+Shift+P", Action::OpenPalette),
    ("settings", "Settings", "Ctrl+,", Action::OpenSettings),
    ("new-tab", "New session", "Ctrl+Shift+T", Action::NewTab),
    ("new-branch", "New task", "Ctrl+Shift+Y", Action::NewBranch),
    ("split-right", "Split right", "Ctrl+Shift+E", Action::SplitSideBySide),
    ("split-down", "Split down", "Ctrl+Shift+O", Action::SplitStacked),
    ("close-pane", "Close pane", "Ctrl+Shift+W", Action::ClosePane),
    ("reopen-closed", "Reopen closed tab", "Ctrl+Shift+R", Action::ReopenClosed),
    ("toggle-sidebar", "Files", "Ctrl+Shift+B", Action::ToggleSidebar),
    ("history", "History", "Ctrl+Shift+H", Action::ShowHistory),
    ("usage", "AI usage", "Ctrl+Shift+I", Action::ShowUsage),
    ("launchpad", "Launchpad", "Ctrl+Shift+S", Action::ShowLaunchpad),
    ("go-to-file", "Go to file", "Ctrl+Shift+G", Action::GoToFile),
    ("file", "Close the file on show, or show it again", "Ctrl+Shift+K", Action::ToggleFile),
    ("review", "Review", "Ctrl+Shift+D", Action::Review),
    ("review-next", "Review: next change", "Ctrl+Shift+PageDown", Action::ReviewNext),
    ("review-prev", "Review: previous change", "Ctrl+Shift+PageUp", Action::ReviewPrev),
    ("commit-message", "Write the commit message", "Ctrl+Shift+Enter", Action::CommitMessage),
    ("find", "Find in scrollback", "Ctrl+Shift+F", Action::Find),
    ("ask-selection", "Ask S-term about selection", "Ctrl+Shift+A", Action::AskSelection),
    ("copy-last-output", "Copy last command output", "Ctrl+Shift+L", Action::CopyLastOutput),
    ("pick-text", "Pick text by its letter", "Ctrl+Shift+Space", Action::PickText),
    ("next-waiting", "Go to the agent that waits for you", "Ctrl+Shift+J", Action::NextWaiting),
    ("write-to-agent", "Write to an agent from here", "Ctrl+Shift+M", Action::WriteToAgent),
    ("answer-1", "Answer the first agent that needs you: 1st answer", "Ctrl+Shift+1", Action::AnswerAgent(0)),
    ("answer-2", "Answer the first agent that needs you: 2nd answer", "Ctrl+Shift+2", Action::AnswerAgent(1)),
    ("answer-3", "Answer the first agent that needs you: 3rd answer", "Ctrl+Shift+3", Action::AnswerAgent(2)),
    ("prev-prompt", "Jump to previous prompt", "Ctrl+Alt+Up", Action::PrevPrompt),
    ("next-prompt", "Jump to next prompt", "Ctrl+Alt+Down", Action::NextPrompt),
    ("zoom-pane", "Maximize / restore pane", "Ctrl+Shift+X", Action::ToggleZoom),
    ("new-window", "New window", "Ctrl+Shift+N", Action::NewWindow),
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
            Key::I => Some(ShowUsage),
            Key::S => Some(ShowLaunchpad),
            Key::D => Some(Review),
            Key::PageDown => Some(ReviewNext),
            Key::PageUp => Some(ReviewPrev),
            Key::Enter => Some(CommitMessage),
            Key::G => Some(GoToFile),
            Key::K => Some(ToggleFile),
            Key::Y => Some(NewBranch),
            Key::F => Some(Find),
            Key::A => Some(AskSelection),
            Key::L => Some(CopyLastOutput),
            Key::Space => Some(PickText),
            Key::N => Some(NewWindow),
            Key::P => Some(OpenPalette),
            Key::J => Some(NextWaiting),
            Key::M => Some(WriteToAgent),
            Key::Num1 | Key::Num2 | Key::Num3 => Some(AnswerAgent(key as usize - Key::Num1 as usize)),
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
    if alt && shift && !ctrl {
        return arrow(key).map(MovePane);
    }
    if shift && !ctrl && !alt {
        return match key {
            Key::PageUp => Some(ScrollPageUp),
            Key::PageDown => Some(ScrollPageDown),
            Key::Home => Some(ScrollTop),
            Key::End => Some(ScrollBottom),
            Key::Insert => Some(PastePrimary),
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
                    // Ctrl+_ arrives as Minus (egui has no key for "_"); Ctrl+- alone zooms out (`action_for`).
                    (Key::Slash | Key::Minus, _) => 0x1f,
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
                // Meta sends ESC prefix: Alt+b -> ESC b (readline word-back etc.). Digits and symbols get
                // theirs with the character the layout gives (Alt+Shift+3 is ESC #), in `keyboard_frame`.
                if let Some(c) = ch.filter(|c| c.is_ascii_alphabetic()) {
                    let c = if m.shift { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() };
                    return Some((vec![0x1b, c], true));
                }
            }
            return None;
        }
    };
    Some((s.into_bytes(), false))
}

/// What a frame's keyboard events do, in order (see `keyboard_frame`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOut {
    Action(Action),
    /// Bytes for the focused pane (or every pane, while broadcasting).
    Bytes(Vec<u8>),
    CopySelection,
    /// A paste of the clipboard's text (bracketed when the program asks for it).
    Paste(String),
    CloseSearch,
}

/// What happens to the Text event egui-winit sends right after a key's Key event (with Alt held
/// too, never with Ctrl).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TextAfterKey {
    #[default]
    Type,
    /// The key already did its job (a shortcut ran, or its bytes were sent): its character is dropped.
    Drop,
    /// Alt is held: ESC goes before the character, as alacritty and xterm's metaSendsEscape do (Alt+. is ESC .).
    Meta,
}

/// Where in the pane the keys go: they decide what some keys send.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyTarget {
    pub app_cursor: bool,
    /// A full-screen program (vim, less, an agent's full-screen view) gets Shift+PageUp and friends
    /// instead of S-term scrolling a history that the alternate screen doesn't have.
    pub alt_screen: bool,
    pub search_open: bool,
}

/// One frame's keyboard events turned into shortcuts and bytes. `mods` are the modifiers held at the
/// end of the frame (egui's Copy, Cut and Paste events carry none of their own; their key's release, when
/// it comes in the same frame, says what was held). Each key decides
/// alone what happens to its own character, so a shortcut never types one and a Ctrl key never
/// swallows the next key's. Each comes with the place of the first event after it (and after its own character), where
/// the rest of the frame begins when a shortcut opened something that takes the keyboard (`keys_after`).
pub fn keyboard_frame(events: &[egui::Event], mods: Modifiers, bindings: &HashMap<String, String>, to: KeyTarget) -> Vec<(usize, KeyOut)> {
    use Action::*;
    let mut out = Vec::new();
    let mut after_key = TextAfterKey::Type;
    let esc = |alt: bool, b: u8| if alt { vec![0x1b, b] } else { vec![b] };
    for (i, ev) in events.iter().enumerate() {
        let mut next = i + 1;
        match ev {
            egui::Event::Key { key, pressed: true, modifiers, .. } => {
                let (key, m) = (*key, *modifiers);
                // egui-winit sends a key's character as the very next event, but never for these keys or
                // with Ctrl held; a Text event after one of those is a key egui has no name for (it comes
                // without a Key event), and is typed.
                let has_text = !(m.ctrl || m.command || matches!(key, Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::Escape | Key::Tab | Key::Backspace | Key::Enter | Key::Insert | Key::Delete | Key::Home | Key::End | Key::PageUp | Key::PageDown) || (Key::F1 as usize..=Key::F35 as usize).contains(&(key as usize)));
                after_key = if has_text { TextAfterKey::Drop } else { TextAfterKey::Type };
                next += usize::from(has_text && matches!(events.get(next), Some(egui::Event::Text(_))));
                if key == Key::Escape && to.search_open {
                    out.push((next, KeyOut::CloseSearch));
                    continue;
                }
                let action = action_for_with(key, m, bindings).filter(|a| !(to.alt_screen && matches!(a, ScrollPageUp | ScrollPageDown | ScrollTop | ScrollBottom)));
                if let Some(a) = action {
                    out.push((next, KeyOut::Action(a)));
                    continue;
                }
                if let Some((bytes, _)) = key_to_bytes(key, m, to.app_cursor) {
                    out.push((next, KeyOut::Bytes(bytes)));
                } else if has_text && m.alt {
                    after_key = TextAfterKey::Meta;
                } else {
                    after_key = TextAfterKey::Type;
                }
            }
            egui::Event::Text(t) => match std::mem::take(&mut after_key) {
                TextAfterKey::Type => out.push((next, KeyOut::Bytes(t.clone().into_bytes()))),
                TextAfterKey::Meta => out.push((next, KeyOut::Bytes([&b"\x1b"[..], t.as_bytes()].concat()))),
                TextAfterKey::Drop => {}
            },
            // egui-winit turns Ctrl(+Shift)(+Alt)+C, X and V into these and drops their Key events, so a
            // shortcut bound to one of them (Ctrl+Shift+X: maximize) is looked up here.
            egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) => {
                after_key = TextAfterKey::Type;
                let key = match ev {
                    egui::Event::Copy => Key::C,
                    egui::Event::Cut => Key::X,
                    _ => Key::V,
                };
                // The modifiers held when it was pressed: in a slow frame the key and Ctrl+Shift may be let
                // go by its end, but the key's release in this frame still carries them (Ctrl+Shift+C must
                // not become Ctrl+C, which interrupts the program).
                let held = |e: &egui::Event| match e {
                    egui::Event::Key { key: k, pressed: false, modifiers, .. } if *k == key => Some(*modifiers),
                    _ => None,
                };
                let mods = events[i + 1..].iter().find_map(held).unwrap_or(mods);
                if let Some(a) = action_for_with(key, mods, bindings) {
                    out.push((next, KeyOut::Action(a)));
                    continue;
                }
                let sent = match (ev, mods.shift) {
                    (egui::Event::Copy, true) => KeyOut::CopySelection,
                    (egui::Event::Paste(s), true) => KeyOut::Paste(s.clone()),
                    (egui::Event::Cut, true) => continue,
                    // Ctrl+C is SIGINT, Ctrl+X 0x18, Ctrl+V 0x16 (Claude Code pastes an image on it); ESC first with Alt.
                    (egui::Event::Copy, false) => KeyOut::Bytes(esc(mods.alt, 0x03)),
                    (egui::Event::Cut, false) => KeyOut::Bytes(esc(mods.alt, 0x18)),
                    _ => KeyOut::Bytes(esc(mods.alt, 0x16)),
                };
                out.push((next, sent));
            }
            // Only the event right after a key can be its character.
            _ => after_key = TextAfterKey::Type,
        }
    }
    out
}

/// The keyboard's events of a frame from `from` on, taken out of it: what was typed after a shortcut is for what the shortcut
/// opened, which can only take it in a later frame. The pointer's stay.
pub fn keys_after(events: &mut Vec<egui::Event>, from: usize) -> Vec<egui::Event> {
    use egui::Event as E;
    let (keys, rest): (Vec<_>, Vec<_>) = events.split_off(from.min(events.len())).into_iter().partition(|e| matches!(e, E::Key { .. } | E::Text(_) | E::Copy | E::Cut | E::Paste(_) | E::Ime(_)));
    events.extend(rest);
    keys
}

/// How many of a frame's events the box (`finder.rs`) can take at once. It answers Enter and the arrows from the rows of the
/// frame before, so those that come after a change of its words wait a frame, for the rows of the new ones; and what
/// follows an Enter or an Esc is for whatever is there then.
pub fn box_cut(events: &[egui::Event]) -> usize {
    use egui::Event as E;
    let mut edited = false;
    for (i, ev) in events.iter().enumerate() {
        match ev {
            E::Text(_) | E::Paste(_) | E::Cut | E::Ime(_) => edited = true,
            E::Key { key: Key::Backspace | Key::Delete, pressed: true, .. } => edited = true,
            E::Key { key: Key::ArrowDown | Key::ArrowUp | Key::PageDown | Key::PageUp, pressed: true, .. } if edited => return i,
            E::Key { key: Key::Enter | Key::Escape, pressed: true, .. } => return if edited { i } else { i + 1 },
            _ => {}
        }
    }
    events.len()
}

/// What `keys` type at the end of `text`, for a field that can't be handed the events themselves.
pub fn type_into(text: &mut String, keys: &[egui::Event]) {
    for k in keys {
        match k {
            egui::Event::Text(t) | egui::Event::Paste(t) => text.push_str(t),
            egui::Event::Key { key: Key::Backspace, pressed: true, .. } => drop(text.pop()),
            _ => {}
        }
    }
}

/// How the program asked for mouse positions to be written: SGR (mode 1006), UTF-8 (1005) or X10's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseEnc {
    X10,
    Utf8,
    Sgr,
}

impl MouseEnc {
    pub fn of(mode: TermMode) -> Self {
        if mode.contains(TermMode::SGR_MOUSE) {
            MouseEnc::Sgr
        } else if mode.contains(TermMode::UTF8_MOUSE) {
            MouseEnc::Utf8
        } else {
            MouseEnc::X10
        }
    }
}

/// Encode a mouse event at a 0-based cell (xterm protocol): buttons 0-2 are left, middle and right, 64/65 the
/// wheel up and down; add 32 for a move with the button held (35 for a move with none) and `mouse_mods`.
/// Empty when the encoding can't say where (past column or row 223 in X10, 2015 in UTF-8), as in alacritty:
/// a click reported at the wrong cell is worse than none.
pub fn mouse_report(button: u8, col: usize, row: usize, enc: MouseEnc, pressed: bool) -> Vec<u8> {
    if enc == MouseEnc::Sgr {
        return format!("\x1b[<{button};{};{}{}", col + 1, row + 1, if pressed { 'M' } else { 'm' }).into_bytes();
    }
    // Each value offset by 32 (and positions by 1 more). A release doesn't say which button (3).
    let max = if enc == MouseEnc::Utf8 { 2015 } else { 223 };
    if col >= max || row >= max {
        return Vec::new();
    }
    let button = if pressed { button } else { (button & !3) | 3 };
    let mut v = vec![0x1b, b'[', b'M', 32 + button];
    for p in [col, row] {
        let c = (32 + 1 + p) as u32;
        // UTF-8 mode writes positions from 95 (byte 128) as a two-byte character.
        match char::from_u32(c).filter(|_| enc == MouseEnc::Utf8 && p >= 95) {
            Some(ch) => v.extend(ch.to_string().as_bytes()),
            None => v.push(c as u8),
        }
    }
    v
}

/// What pasting `text` sends: inside brackets when the program asked for them (mode 2004), without ESC, which
/// would let the text end the bracket and run the rest, nor ETX (Ctrl+C), which some shells take as the end of
/// a paste, as alacritty does; otherwise with each line ending as Enter.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let clean: String = text.chars().filter(|&c| c != '\x1b' && c != '\x03').collect();
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

/// The Alt and Ctrl bits of a mouse report. Shift isn't sent: with Shift held the mouse stays with S-term.
pub fn mouse_mods(m: Modifiers) -> u8 {
    8 * m.alt as u8 + 16 * m.ctrl as u8
}

/// The rest of what was being typed in a field that went away under the user's hands: its agent began to ask something, the
/// file it was about was committed. For as long as the typing goes on without a pause its keys are nobody's; without this they,
/// and the Enter that ends them, would go to the pane, where an agent or a shell takes them as meant for it.
#[derive(Default)]
pub struct Tail {
    typing: bool,
    /// Frames in which a way out of a field still counts: it is told of one frame after it went.
    left: u8,
    keyed: Option<std::time::Instant>,
    on: bool,
}

impl Tail {
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(700);

    /// Whether this frame's keys are such a rest. Asked once a frame; `typing`: a field had the keyboard in the last one.
    pub fn takes(&mut self, typing: bool, events: &[egui::Event], now: std::time::Instant) -> bool {
        use egui::Event;
        let pointer = events.iter().any(|e| matches!(e, Event::PointerButton { pressed: true, .. }));
        let shortcut = events.iter().any(|e| matches!(e, Event::Key { pressed: true, modifiers: m, .. } if m.ctrl || m.alt || m.command));
        let ends = |keys: &[Key]| events.iter().any(|e| matches!(e, Event::Key { key, pressed: true, .. } if keys.contains(key)));
        let typed = events.iter().any(|e| matches!(e, Event::Text(_) | Event::Paste(_) | Event::Key { pressed: true, .. }));
        if typing {
            (self.typing, self.on) = (true, false);
            if pointer || shortcut || ends(&[Key::Enter, Key::Escape, Key::Tab]) {
                (self.left, self.keyed) = (2, None);
            } else {
                self.left = self.left.saturating_sub(1);
                if typed {
                    self.keyed = Some(now);
                }
            }
            return false;
        }
        // (Ctrl+C and Ctrl+X come without their key.)
        let shortcut = shortcut || events.iter().any(|e| matches!(e, Event::Copy | Event::Cut));
        let fresh = self.keyed.is_some_and(|t| now.duration_since(t) < Self::PAUSE);
        if std::mem::take(&mut self.typing) {
            self.on = self.left == 0;
            self.left = 0;
        }
        self.on &= fresh && !pointer && !shortcut;
        if self.on && typed {
            self.keyed = Some(now);
        }
        // (An Esc is for what is gone too, and the last of it.)
        let took = self.on;
        self.on &= !ends(&[Key::Escape]);
        took
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_reports() {
        assert_eq!(mouse_report(64, 0, 0, MouseEnc::Sgr, true), b"\x1b[<64;1;1M");
        assert_eq!(mouse_report(65, 9, 4, MouseEnc::X10, true), vec![0x1b, b'[', b'M', 97, 42, 37]);
    }

    #[test]
    fn button_reports() {
        assert_eq!(mouse_report(0, 4, 2, MouseEnc::Sgr, true), b"\x1b[<0;5;3M");
        assert_eq!(mouse_report(32, 5, 2, MouseEnc::Sgr, true), b"\x1b[<32;6;3M");
        assert_eq!(mouse_report(0, 5, 2, MouseEnc::Sgr, false), b"\x1b[<0;6;3m");
        // X10 has no button in a release, but keeps the modifiers.
        assert_eq!(mouse_report(16 + 2, 0, 0, MouseEnc::X10, false), vec![0x1b, b'[', b'M', 32 + 16 + 3, 33, 33]);
    }

    #[test]
    fn ctrl_underscore_and_shift_insert() {
        // Ctrl+_ (Ctrl+Shift+- on a US layout, where egui names the key Minus) is 0x1f, as in xterm: Emacs's undo.
        let cs = Modifiers { ctrl: true, shift: true, command: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Minus, cs, false).unwrap().0, vec![0x1f]);
        // Shift+Insert pastes the primary selection, as in xterm, alacritty, kitty and foot.
        assert_eq!(action_for(Key::Insert, Modifiers { shift: true, ..Default::default() }), Some(Action::PastePrimary));
    }

    #[test]
    fn mouse_reports_stop_where_their_encoding_ends() {
        // X10 bytes hold columns up to 223 (32 + 1 + 222 = 255); past that nothing is reported, as in alacritty,
        // rather than a click at the wrong column.
        assert_eq!(mouse_report(0, 222, 0, MouseEnc::X10, true), vec![0x1b, b'[', b'M', 32, 255, 33]);
        assert!(mouse_report(0, 223, 0, MouseEnc::X10, true).is_empty());
        assert!(mouse_report(0, 0, 300, MouseEnc::X10, true).is_empty());
        // UTF-8 mode (1005) writes positions from 95 as two-byte UTF-8, up to 2015.
        assert_eq!(mouse_report(0, 94, 0, MouseEnc::Utf8, true), vec![0x1b, b'[', b'M', 32, 127, 33]);
        assert_eq!(mouse_report(0, 300, 0, MouseEnc::Utf8, true), [b"\x1b[M ".as_slice(), "\u{14d}".as_bytes(), b"!"].concat());
        assert!(mouse_report(0, 2015, 0, MouseEnc::Utf8, true).is_empty());
        assert_eq!(mouse_report(0, 2015, 0, MouseEnc::Sgr, true), b"\x1b[<0;2016;1M");
    }

    #[test]
    fn a_bracketed_paste_cant_end_itself_or_interrupt() {
        // ESC would let the text end the bracket and run the rest; ETX is Ctrl+C to the shells that end a paste on it.
        assert_eq!(paste_bytes("a\x1b[201~echo hi\n\x03b", true), b"\x1b[200~a[201~echo hi\nb\x1b[201~");
        // Without brackets, newlines are Enter, as typed.
        assert_eq!(paste_bytes("a\r\nb\nc", false), b"a\rb\rc");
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
        assert_eq!(action_for(Key::ArrowUp, Modifiers { shift: true, ..alt }), Some(Action::MovePane(Dir::Up)));
        assert_eq!(action_for(Key::Space, Modifiers { ctrl: true, shift: true, ..Default::default() }), Some(Action::PickText));
        assert_eq!(action_for(Key::Num3, alt), Some(Action::SelectTab(2)));
    }

    /// egui-winit's events for a key press: its Key event, then (without Ctrl) its character.
    fn press(key: Key, m: Modifiers, text: Option<&str>) -> Vec<egui::Event> {
        let mut v = vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: m }];
        v.extend(text.map(|t| egui::Event::Text(t.into())));
        v
    }

    fn frame(events: &[Vec<egui::Event>], mods: Modifiers, to: KeyTarget) -> Vec<KeyOut> {
        keyboard_frame(&events.concat(), mods, &HashMap::new(), to).into_iter().map(|(_, o)| o).collect()
    }

    #[test]
    fn shortcuts_dont_type_their_character() {
        let alt = Modifiers { alt: true, ..Default::default() };
        let t = KeyTarget::default();
        // Alt+2 switches to tab 2 without typing "2" there; Alt+A broadcasts without typing "a" everywhere.
        assert_eq!(frame(&[press(Key::Num2, alt, Some("2"))], alt, t), vec![KeyOut::Action(Action::SelectTab(1))]);
        assert_eq!(frame(&[press(Key::A, alt, Some("a"))], alt, t), vec![KeyOut::Action(Action::BroadcastAll)]);
        // Typing right after, in the same frame, still types.
        let none = Modifiers::NONE;
        assert_eq!(frame(&[press(Key::Num2, alt, Some("2")), press(Key::H, none, Some("h"))], none, t), vec![KeyOut::Action(Action::SelectTab(1)), KeyOut::Bytes(b"h".to_vec())]);
    }

    #[test]
    fn a_ctrl_key_never_swallows_the_next_character() {
        let ctrl = Modifiers { ctrl: true, command: true, ..Default::default() };
        let none = Modifiers::NONE;
        // Ctrl+U (no character of its own) then x, in one frame: both arrive.
        let out = frame(&[press(Key::U, ctrl, None), press(Key::X, none, Some("x"))], none, KeyTarget::default());
        assert_eq!(out, vec![KeyOut::Bytes(vec![0x15]), KeyOut::Bytes(b"x".to_vec())]);
        let out = frame(&[press(Key::H, none, Some("h")), press(Key::I, none, Some("i"))], none, KeyTarget::default());
        assert_eq!(out, vec![KeyOut::Bytes(b"h".to_vec()), KeyOut::Bytes(b"i".to_vec())]);
        // A character from a key egui has no name for comes as Text alone: after Backspace, Enter or a Ctrl key
        // in the same frame it is still typed, and after a key release too.
        let lone = || vec![egui::Event::Text("ñ".into())];
        for first in [press(Key::Backspace, none, None), press(Key::Enter, none, None), press(Key::U, ctrl, None)] {
            let out = frame(&[first.clone(), lone()], none, KeyTarget::default());
            assert_eq!(out.last(), Some(&KeyOut::Bytes("ñ".as_bytes().to_vec())), "after {first:?}");
        }
        let alt = Modifiers { alt: true, ..Default::default() };
        let release = vec![egui::Event::Key { key: Key::Num2, physical_key: None, pressed: false, repeat: false, modifiers: alt }];
        let out = frame(&[press(Key::Num2, alt, None), release, lone()], none, KeyTarget::default());
        assert_eq!(out, vec![KeyOut::Action(Action::SelectTab(1)), KeyOut::Bytes("ñ".as_bytes().to_vec())]);
    }

    #[test]
    fn alt_sends_escape_before_any_character() {
        let alt = Modifiers { alt: true, ..Default::default() };
        let alt_shift = Modifiers { alt: true, shift: true, ..Default::default() };
        let t = KeyTarget::default();
        // Alt+. (bash's last argument), Alt+Shift+3 (ESC #), Alt+ñ, and Alt+b as before.
        assert_eq!(frame(&[press(Key::Period, alt, Some("."))], alt, t), vec![KeyOut::Bytes(b"\x1b.".to_vec())]);
        assert_eq!(frame(&[press(Key::Num3, alt_shift, Some("#"))], alt_shift, t), vec![KeyOut::Bytes(b"\x1b#".to_vec())]);
        assert_eq!(frame(&[press(Key::Semicolon, alt, Some("ñ"))], alt, t), vec![KeyOut::Bytes("\x1bñ".as_bytes().to_vec())]);
        assert_eq!(frame(&[press(Key::B, alt, Some("b"))], alt, t), vec![KeyOut::Bytes(b"\x1bb".to_vec())]);
        assert_eq!(frame(&[press(Key::B, alt_shift, Some("B"))], alt_shift, t), vec![KeyOut::Bytes(b"\x1bB".to_vec())]);
    }

    #[test]
    fn copy_cut_and_paste_events() {
        let t = KeyTarget::default();
        let ctrl = Modifiers { ctrl: true, command: true, ..Default::default() };
        let cs = Modifiers { ctrl: true, shift: true, command: true, ..Default::default() };
        let ca = Modifiers { ctrl: true, alt: true, command: true, ..Default::default() };
        // egui-winit sends Ctrl+Shift+X as a Cut event and drops the key: it still maximizes the pane.
        assert_eq!(frame(&[vec![egui::Event::Cut]], cs, t), vec![KeyOut::Action(Action::ToggleZoom)]);
        assert_eq!(frame(&[vec![egui::Event::Copy]], cs, t), vec![KeyOut::CopySelection]);
        assert_eq!(frame(&[vec![egui::Event::Paste("hi".into())]], cs, t), vec![KeyOut::Paste("hi".into())]);
        assert_eq!(frame(&[vec![egui::Event::Copy]], ctrl, t), vec![KeyOut::Bytes(vec![0x03])]);
        assert_eq!(frame(&[vec![egui::Event::Cut]], ctrl, t), vec![KeyOut::Bytes(vec![0x18])]);
        assert_eq!(frame(&[vec![egui::Event::Paste("hi".into())]], ctrl, t), vec![KeyOut::Bytes(vec![0x16])]);
        // Ctrl+Alt+C is ESC ^C, like every other Ctrl+Alt key.
        assert_eq!(frame(&[vec![egui::Event::Copy]], ca, t), vec![KeyOut::Bytes(vec![0x1b, 0x03])]);
        // Moved to another key, Ctrl+Shift+X does nothing.
        let mut moved = HashMap::new();
        moved.insert("zoom-pane".to_string(), "Ctrl+Shift+Z".to_string());
        assert_eq!(keyboard_frame(&[egui::Event::Cut], cs, &moved, t), vec![]);
    }

    /// A slow frame can hold a shortcut that opens the box and all that was typed for it: none of that is the shell's.
    #[test]
    fn what_follows_a_shortcut_is_cut_off_there() {
        let cs = Modifiers { ctrl: true, shift: true, command: true, ..Default::default() };
        let (none, alt) = (Modifiers::NONE, Modifiers { alt: true, ..Default::default() });
        let release = vec![egui::Event::Key { key: Key::P, physical_key: None, pressed: false, repeat: false, modifiers: cs }];
        let mut events = [press(Key::L, none, Some("l")), press(Key::P, cs, None), release, press(Key::R, none, Some("r")), vec![egui::Event::PointerGone], press(Key::Enter, none, None)].concat();
        let out = keyboard_frame(&events, none, &HashMap::new(), KeyTarget::default());
        assert_eq!(out[..2], [(2, KeyOut::Bytes(b"l".to_vec())), (3, KeyOut::Action(Action::OpenPalette))]);
        let held = keys_after(&mut events, out[1].0);
        assert_eq!(events.len(), 4, "the pointer's event stays: {events:?}");
        assert_eq!(events[3], egui::Event::PointerGone);
        let mut typed = String::new();
        type_into(&mut typed, &held);
        assert_eq!((held.len(), typed.as_str()), (4, "r"));
        // A shortcut's own character goes with it.
        let own = press(Key::Num2, alt, Some("2"));
        assert_eq!(keyboard_frame(&own, alt, &HashMap::new(), KeyTarget::default()), [(2, KeyOut::Action(Action::SelectTab(1)))]);
        assert!(keys_after(&mut own.clone(), 9).is_empty());
    }

    #[test]
    fn the_box_answers_enter_for_the_words_before_it() {
        let none = Modifiers::NONE;
        let (r, enter, down, back) = (press(Key::R, none, Some("r")), press(Key::Enter, none, None), press(Key::ArrowDown, none, None), press(Key::Backspace, none, None));
        let cut = |v: &[&Vec<egui::Event>]| box_cut(&v.iter().flat_map(|e| e.iter().cloned()).collect::<Vec<_>>());
        assert_eq!(cut(&[&r, &r]), 4, "words alone go in at once");
        assert_eq!(cut(&[&r, &enter]), 2, "Enter waits for the rows of the new words");
        assert_eq!(cut(&[&back, &down, &enter]), 1);
        assert_eq!(cut(&[&down, &down, &enter, &r]), 3, "what follows Enter isn't the box's");
        let mut typed = String::from("ab");
        type_into(&mut typed, &[back, r].concat());
        assert_eq!(typed, "ar");
    }

    #[test]
    fn copy_and_paste_go_by_the_keys_held_when_pressed() {
        // A slow frame can hold a whole Ctrl+Shift+C: the press (a Copy event, no modifiers of its own), the C
        // release and the modifiers let go. The release egui-winit passes on still says Ctrl+Shift; the
        // modifiers at the end of the frame say nothing is held, and Ctrl+C (SIGINT) went to the program.
        let cs = Modifiers { ctrl: true, shift: true, command: true, ..Default::default() };
        let release = |key| egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: cs };
        let t = KeyTarget::default();
        assert_eq!(frame(&[vec![egui::Event::Copy, release(Key::C)]], Modifiers::NONE, t), vec![KeyOut::CopySelection]);
        assert_eq!(frame(&[vec![egui::Event::Paste("hi".into()), release(Key::V)]], Modifiers::NONE, t), vec![KeyOut::Paste("hi".into())]);
        assert_eq!(frame(&[vec![egui::Event::Cut, release(Key::X)]], Modifiers::NONE, t), vec![KeyOut::Action(Action::ToggleZoom)]);
    }

    #[test]
    fn a_slow_frame_s_ctrl_c_still_interrupts_and_each_copy_goes_by_its_own_release() {
        // A whole Ctrl+C in one slow frame is still Ctrl+C. (So is Ctrl+Shift+C whose Shift is let go before
        // the C: egui-winit gives both the same two events, and nothing in the frame tells them apart.)
        let (ctrl, cs) = (Modifiers { ctrl: true, command: true, ..Default::default() }, Modifiers { ctrl: true, shift: true, command: true, ..Default::default() });
        let release = |modifiers| egui::Event::Key { key: Key::C, physical_key: None, pressed: false, repeat: false, modifiers };
        let t = KeyTarget::default();
        assert_eq!(frame(&[vec![egui::Event::Copy, release(ctrl)]], Modifiers::NONE, t), vec![KeyOut::Bytes(vec![0x03])]);
        // Ctrl+Shift+C, then Ctrl+C, in one frame: a copy, then the interrupt.
        let both = vec![egui::Event::Copy, release(cs), egui::Event::Copy, release(ctrl)];
        assert_eq!(frame(&[both], Modifiers::NONE, t), vec![KeyOut::CopySelection, KeyOut::Bytes(vec![0x03])]);
    }

    #[test]
    fn full_screen_programs_get_shift_page_keys() {
        let shift = Modifiers { shift: true, ..Default::default() };
        let plain = KeyTarget::default();
        let full = KeyTarget { alt_screen: true, ..Default::default() };
        assert_eq!(frame(&[press(Key::PageUp, shift, None)], shift, plain), vec![KeyOut::Action(Action::ScrollPageUp)]);
        assert_eq!(frame(&[press(Key::PageUp, shift, None)], shift, full), vec![KeyOut::Bytes(b"\x1b[5;2~".to_vec())]);
        assert_eq!(frame(&[press(Key::End, shift, None)], shift, full), vec![KeyOut::Bytes(b"\x1b[1;2F".to_vec())]);
        // Esc closes the search bar first.
        let search = KeyTarget { search_open: true, ..Default::default() };
        assert_eq!(frame(&[press(Key::Escape, Modifiers::NONE, None)], Modifiers::NONE, search), vec![KeyOut::CloseSearch]);
        assert_eq!(frame(&[press(Key::Escape, Modifiers::NONE, None)], Modifiers::NONE, plain), vec![KeyOut::Bytes(vec![0x1b])]);
    }

    #[test]
    fn the_rest_of_a_word_whose_field_went_away_is_nobodys() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let l = [press(Key::L, Modifiers::NONE, Some("l")), vec![egui::Event::Text("l".into())]].concat();
        let key = |k| press(k, Modifiers::NONE, None);
        // It went while a word was typed: the rest of the word and its Enter go nowhere, until the typing pauses.
        let mut t = Tail::default();
        assert!(!t.takes(true, &l, at(0)) && !t.takes(true, &[], at(16)));
        assert!(t.takes(false, &l, at(32)) && t.takes(false, &[], at(48)) && t.takes(false, &key(Key::Enter), at(600)));
        assert!(!t.takes(false, &l, at(1400)), "after a pause it is meant for the pane");
        assert!(!t.takes(false, &l, at(1416)));
        // Sent with Enter, left with Esc or a click, or with a shortcut: what follows is the pane's at once.
        let click = vec![egui::Event::PointerButton { pos: Default::default(), button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }];
        let ctrl = press(Key::K, Modifiers { ctrl: true, command: true, ..Default::default() }, None);
        for way in [key(Key::Enter), key(Key::Escape), click, ctrl] {
            let mut t = Tail::default();
            assert!(!t.takes(true, &l, at(0)) && !t.takes(true, &way, at(16)));
            // (The field may report the keyboard for one more frame.)
            assert!(!t.takes(true, &[], at(32)) && !t.takes(false, &l, at(48)), "{way:?}");
        }
        // A click or a shortcut in the middle of it gives the keyboard back; one Esc is still the field's.
        let mut t = Tail::default();
        assert!(!t.takes(true, &l, at(0)) && t.takes(false, &key(Key::Escape), at(16)) && !t.takes(false, &l, at(32)));
        // (Ctrl+C, which comes without its key.)
        let mut t = Tail::default();
        assert!(!t.takes(true, &l, at(0)) && !t.takes(false, &[egui::Event::Copy], at(16)) && !t.takes(false, &l, at(32)));
        // Nothing typed lately: nothing is kept from the pane.
        let mut t = Tail::default();
        assert!(!t.takes(true, &l, at(0)) && !t.takes(true, &[], at(900)) && !t.takes(false, &l, at(916)));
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
