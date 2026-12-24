//! What the programs in a pane say they are doing: the Program Status Protocol (OSC 7501, revision 0.4,
//! https://www.superlogical.com/rex/docs/build/program-status). Claude Code (2.1.295 and later) and the
//! Antigravity CLI report through it whether they're working, waiting on the user (for a permission, an
//! answer or a login, with the question) or done, once the terminal answers their probe.
//!
//! `Scanner` reads a pane's output on its I/O thread, before alacritty parses it (alacritty ignores the
//! sequence), so a window that isn't drawn still keeps its panes' state and answers the probe. `Records`
//! keeps what the reports say, by the rules of the protocol: each report replaces its record, `clear`
//! removes a record and those under it, working and blocked records end with the program or at the next
//! shell prompt (OSC 133;A), and done and error ones stay until the user has seen them.
//!
//! Everything in a report comes from a program that already controls the screen: text is checked
//! (base64, no control characters, no invisible formatting) and sizes are capped before anything is kept.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoopSender, Msg};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite};

use crate::hold::Ring;

/// What the terminal answers to `OSC 7501 ; ?`. Nothing from any report is ever sent back.
/// The answer to the probe. It lists the states and kinds (the spec allows it), so that it isn't itself a
/// probe: a terminal line that echoes control characters raw (`stty -echoctl`) while a program sleeps
/// sends the answer back as output, and a bare `?` was answered again, forever (15% of a core).
pub const PROBE_REPLY: &[u8] = b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

/// The longest sequence taken, OSC through ST, as the protocol caps it.
const MAX_SEQUENCE: usize = 4096;
/// Records kept per pane (the protocol asks for at least 64); past it the least recently updated goes.
const MAX_RECORDS: usize = 64;

// ------------------------------------------------------------------------------------------ scanner

/// What the scanner found in a pane's output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// `OSC 7501 ; ?`: a program asks whether the terminal takes reports.
    Probe,
    /// `OSC 7501 ; <body>`: a report (the body after `7501;`).
    Report(String),
    /// `OSC 133`: the shell marks a prompt, what is typed at it, or a command's start or end (see `commands.rs`), with
    /// the shell's pid when it says it.
    Mark(crate::commands::Mark, Option<u32>),
    /// The first line of a prompt ended, from a shell that never said where its prompt does.
    PromptShown,
    /// `ESC c`: a full reset.
    Reset,
    /// OSC 4, 10, 11, 12, 104, 110, 111 or 112: a program sets, resets or asks for a colour (the OSC's body).
    Colors(Vec<u8>),
    /// A picture, a piece of one or a command about one (see `graphics.rs`). These bytes are cut from the output.
    Picture(crate::graphics::Kind, Vec<u8>),
    /// `CSI ? 1049 h` or `l`: a program goes to the alternate screen or leaves it.
    Alternate(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum St {
    #[default]
    Ground,
    /// After ESC.
    Esc,
    /// In an OSC whose start may still be `7501;` or `133;`: its bytes are kept.
    Osc,
    /// After `ESC [`, and after a `?` that follows: a private mode, whose numbers are kept.
    Csi,
    Private,
    /// After `ESC _`: a `G` begins one of Kitty's pictures.
    Apc,
    /// After `ESC P`: numbers and a `q` begin a Sixel picture.
    Dcs,
    /// In a picture: its bytes are kept, and cut from the output.
    Picture { kind: crate::graphics::Kind, bel_ends: bool },
    /// In an OSC we don't want, or a DCS, SOS, PM or APC string: skipped to its end.
    Skip { bel_ends: bool },
    SkipEsc,
}

/// Finds OSC 7501 and 133 sequences and full resets in a stream of output, read in pieces of any size.
#[derive(Default)]
pub struct Scanner {
    st: St,
    buf: Vec<u8>,
    /// The parts of the last piece fed that are a picture's bytes, in order. alacritty has no use for them: it is left
    /// with an empty sequence.
    cut: Vec<(usize, usize)>,
    /// The picture is longer than what is taken: the rest of it is only cut.
    over: bool,
    /// In a prompt: between its `A` and its `B` (or, when the shell never says `B`, the end of its first line with
    /// something on it).
    prompt: bool,
    printed: bool,
    says_end: bool,
}

impl Scanner {
    /// Finds them in `bytes`. Each comes with the place in `bytes` right after its sequence, where other output can be
    /// slipped in: never inside a sequence (an OSC ended by `ESC \\` is only over after the `\\`). Returns how many of
    /// `out` have their place; the last ones' may be in the next piece, so leave them in `out` for it.
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<(usize, Found)>) -> usize {
        let (mut i, mut placed) = (0, 0);
        self.cut.clear();
        loop {
            if self.st == St::Ground {
                for f in &mut out[placed..] {
                    f.0 = i;
                }
                placed = out.len();
            }
            if i >= bytes.len() {
                break;
            }
            if self.st == St::Ground {
                if self.prompt && !self.says_end {
                    let b = bytes[i];
                    self.printed |= b > b' ';
                    if b == b'\n' && self.printed {
                        self.prompt = false;
                        out.push((i, Found::PromptShown));
                        placed = out.len();
                    }
                    if b == 0x1b {
                        self.st = St::Esc;
                    }
                    i += 1;
                    continue;
                }
                // Most output has no escape at all: jump to the next one.
                match bytes[i..].iter().position(|&b| b == 0x1b) {
                    Some(n) => {
                        i += n + 1;
                        self.st = St::Esc;
                    }
                    None => break,
                }
                continue;
            }
            if let St::Picture { kind, bel_ends } = self.st {
                // Megabytes, mostly: taken a run at a time.
                let n = bytes[i..].iter().position(|&b| matches!(b, 0x1b | 0x18 | 0x1a) || b == 0x07 && bel_ends).unwrap_or(bytes.len() - i);
                if n > 0 {
                    self.cut.push((i, i + n));
                    self.over |= self.buf.len() + n > MAX_PICTURE;
                    if !self.over {
                        self.buf.extend_from_slice(&bytes[i..i + n]);
                    }
                    i += n;
                    continue;
                }
                let (body, over) = (std::mem::take(&mut self.buf), std::mem::take(&mut self.over));
                let b = bytes[i];
                i += 1;
                if !over && matches!(b, 0x07 | 0x1b) {
                    out.push((0, Found::Picture(kind, body)));
                }
                self.st = if b == 0x1b { St::Esc } else { St::Ground };
                continue;
            }
            let b = bytes[i];
            i += 1;
            self.st = match self.st {
                St::Ground | St::Picture { .. } => unreachable!(),
                St::Esc => match b {
                    b']' => {
                        self.buf.clear();
                        St::Osc
                    }
                    b'[' => St::Csi,
                    b'_' => St::Apc,
                    b'P' => {
                        self.buf.clear();
                        St::Dcs
                    }
                    b'X' | b'^' => St::Skip { bel_ends: false },
                    b'c' => {
                        out.push((i, Found::Reset));
                        St::Ground
                    }
                    0x1b => St::Esc,
                    _ => St::Ground,
                },
                St::Osc => match b {
                    0x07 => {
                        self.finish(out);
                        St::Ground
                    }
                    // Any ESC ends the string, as in alacritty's parser (vte): `ESC \` is ST, and an ESC
                    // followed by anything else starts the next sequence.
                    0x1b => {
                        self.finish(out);
                        St::Esc
                    }
                    // CAN and SUB cancel a sequence.
                    0x18 | 0x1a => St::Ground,
                    _ => {
                        self.buf.push(b);
                        if ITERM_PICTURES.contains(&&self.buf[..]) {
                            // (From after `1337;` on.)
                            self.buf.drain(..5);
                            St::Picture { kind: crate::graphics::Kind::Iterm, bel_ends: true }
                        } else if self.wanted() {
                            St::Osc
                        } else {
                            self.buf.clear();
                            St::Skip { bel_ends: true }
                        }
                    }
                },
                St::Csi if b == b'?' => {
                    self.buf.clear();
                    St::Private
                }
                St::Private if matches!(b, b'0'..=b'9' | b';') && self.buf.len() < 32 => {
                    self.buf.push(b);
                    St::Private
                }
                St::Private if matches!(b, b'h' | b'l') => {
                    if self.buf.split(|&c| c == b';').any(|m| m == b"1049") {
                        out.push((i, Found::Alternate(b == b'h')));
                    }
                    St::Ground
                }
                // Another sequence: nothing in it is looked for.
                St::Csi | St::Private => {
                    i -= 1;
                    St::Ground
                }
                St::Apc if b == b'G' => {
                    self.buf.clear();
                    St::Picture { kind: crate::graphics::Kind::Kitty, bel_ends: false }
                }
                St::Dcs if matches!(b, b'0'..=b'9' | b';') && self.buf.len() < 32 => {
                    self.buf.push(b);
                    St::Dcs
                }
                St::Dcs if b == b'q' => {
                    self.buf.push(b);
                    St::Picture { kind: crate::graphics::Kind::Sixel, bel_ends: false }
                }
                St::Apc | St::Dcs => {
                    i -= 1;
                    St::Skip { bel_ends: false }
                }
                St::Skip { bel_ends } => match b {
                    0x07 if bel_ends => St::Ground,
                    0x1b => St::SkipEsc,
                    0x18 | 0x1a => St::Ground,
                    _ => St::Skip { bel_ends },
                },
                St::SkipEsc => {
                    if b == b'\\' {
                        St::Ground
                    } else {
                        i -= 1;
                        St::Esc
                    }
                }
            };
        }
        placed
    }

    /// The kept OSC can still be one we want: `7501;…` or `133;…`, within the size cap.
    fn wanted(&self) -> bool {
        let b = &self.buf[..];
        if b.len() > MAX_SEQUENCE - 4 {
            return false;
        }
        let prefix = |p: &[u8]| b.len() <= p.len() && p.starts_with(b) || b.starts_with(p);
        prefix(b"7501;") || prefix(b"133;") || prefix(ITERM_PICTURE_END) || ITERM_PICTURES.iter().any(|p| prefix(p)) || COLOR_OSCS.iter().any(|c| prefix(c))
    }

    fn finish(&mut self, list: &mut Vec<(usize, Found)>) {
        use crate::commands::{parse, Mark};
        let body = std::mem::take(&mut self.buf);
        let mut found = Vec::new();
        let out = &mut found;
        if let Some(rest) = body.strip_prefix(b"7501;") {
            if rest == b"?" {
                out.push(Found::Probe);
            } else if rest.starts_with(b"?") {
                // A terminal's answer to a probe (S-term's own, echoed back): neither a probe nor a report.
            } else if let Ok(s) = String::from_utf8(rest.to_vec()) {
                out.push(Found::Report(s));
            }
        } else if let Some((mark, pid)) = body.strip_prefix(b"133;").and_then(parse) {
            match mark {
                Mark::Prompt { .. } => (self.prompt, self.printed) = (true, false),
                Mark::Typed => (self.prompt, self.says_end) = (false, true),
                _ => self.prompt = false,
            }
            out.push(Found::Mark(mark, pid));
        } else if body == ITERM_PICTURE_END {
            out.push(Found::Picture(crate::graphics::Kind::Iterm, body[5..].to_vec()));
        } else if matches!(body.split(|&b| b == b';').next(), Some(b"4" | b"10" | b"11" | b"12" | b"104" | b"110" | b"111" | b"112")) {
            out.push(Found::Colors(body));
        }
        list.extend(found.into_iter().map(|f| (0, f)));
    }
}

/// The starts of iTerm2's OSCs with a picture's bytes in them, whole or in parts, and the one after the last part.
const ITERM_PICTURES: [&[u8]; 3] = [b"1337;File=", b"1337;MultipartFile=", b"1337;FilePart="];
const ITERM_PICTURE_END: &[u8] = b"1337;FileEnd";

/// The most bytes of one sequence with a picture that are taken.
const MAX_PICTURE: usize = 64 << 20;

// ------------------------------------------------------------------------------------------ colours

/// The starts of the OSCs that set, reset or ask for colours (the scanner keeps their bytes).
const COLOR_OSCS: [&[u8]; 8] = [b"4;", b"10;", b"11;", b"12;", b"104", b"110", b"111", b"112"];

/// The most answers kept for alacritty's colour requests: one per query, taken as soon as alacritty parses it.
const MAX_ANSWERS: usize = 64;

/// The colours a program sets and asks for, followed in the order it writes them. alacritty leaves a colour
/// query's answer to the UI (`Event::ColorRequest`), which a hidden window never gives and a drawn one gives a
/// frame late, after the answers alacritty writes at once (DA1). Programs that send DA1 after their colour query,
/// to know when to stop waiting (those that pick a light or dark look do), took the colour as unsupported, and
/// its answer arrived at the shell as typing. So the scanner works out each answer at its place in the output,
/// with the program's own changes up to there, and the I/O thread sends it when alacritty asks: in order.
#[derive(Default)]
struct Colors {
    /// The program's colours (OSC 4, 10, 11, 12) by alacritty's index: 0-255, then 256 (foreground),
    /// 257 (background) and 258 (cursor).
    set: std::collections::HashMap<usize, alacritty_terminal::vte::ansi::Rgb>,
    /// One answer per query, oldest first: the index and the colour (None while the theme isn't known).
    answers: std::collections::VecDeque<(usize, Option<alacritty_terminal::vte::ansi::Rgb>)>,
}

impl Colors {
    /// Takes one OSC's body as alacritty's parser (vte 0.13) does: at most 16 parameters; OSC 4 as index and
    /// colour pairs, or nothing at all when they don't pair up; OSC 10 going on to 11 and 12.
    fn apply(&mut self, body: &[u8], theme: &dyn Fn(usize) -> Option<alacritty_terminal::vte::ansi::Rgb>) {
        let params: Vec<&[u8]> = body.split(|&b| b == b';').take(16).collect();
        let one = |c: &mut Self, i: usize, spec: &[u8]| {
            if let Some(rgb) = xparse_color(spec) {
                c.set.insert(i, rgb);
            } else if spec == b"?" {
                let rgb = c.set.get(&i).copied().or_else(|| theme(i));
                if c.answers.len() >= MAX_ANSWERS {
                    c.answers.pop_front();
                }
                c.answers.push_back((i, rgb));
            }
        };
        match params[0] {
            b"4" if params.len() > 1 && params.len() % 2 == 1 => {
                for pair in params[1..].chunks(2) {
                    if let Some(i) = osc_number(pair[0]) {
                        one(self, i as usize, pair[1]);
                    }
                }
            }
            b"10" | b"11" | b"12" if params.len() >= 2 => {
                let first = osc_number(params[0]).unwrap_or(10) as usize;
                for (n, spec) in params[1..].iter().enumerate() {
                    let i = 256 + first - 10 + n;
                    if i > 258 {
                        break;
                    }
                    one(self, i, spec);
                }
            }
            b"104" if params.len() == 1 || params[1].is_empty() => self.set.retain(|&i, _| i > 255),
            b"104" => {
                for p in &params[1..] {
                    if let Some(i) = osc_number(p) {
                        self.set.remove(&(i as usize));
                    }
                }
            }
            b"110" | b"111" | b"112" => {
                self.set.remove(&(256 + (params[0][2] - b'0') as usize));
            }
            _ => {}
        }
    }

    /// The answer for alacritty's request for colour `i`: the oldest waiting, past any left over (None when
    /// there is none, as when the scanner and the parser saw the output differently: the UI answers then).
    fn answer(&mut self, i: usize) -> Option<Option<alacritty_terminal::vte::ansi::Rgb>> {
        while let Some((j, rgb)) = self.answers.pop_front() {
            if j == i {
                return Some(rgb);
            }
        }
        None
    }
}

/// vte's `parse_number`: decimal digits that fit a byte.
fn osc_number(s: &[u8]) -> Option<u8> {
    if s.is_empty() {
        return None;
    }
    s.iter().try_fold(0u8, |n, &c| if c.is_ascii_digit() { n.checked_mul(10)?.checked_add(c - b'0') } else { None })
}

/// vte's `xparse_color`: `rgb:r/g/b` with one to four hex digits each, scaled; or `#rgb` with one to four digits
/// each, cut to two.
fn xparse_color(c: &[u8]) -> Option<alacritty_terminal::vte::ansi::Rgb> {
    use alacritty_terminal::vte::ansi::Rgb;
    let s = std::str::from_utf8(c).ok()?;
    if let Some(hex) = s.strip_prefix('#') {
        let n = hex.len() / 3;
        let part = |p: &str| Some((usize::from_str_radix(p, 16).ok()? << 4 >> (4 * p.len().saturating_sub(1))) as u8);
        Some(Rgb { r: part(hex.get(..n)?)?, g: part(hex.get(n..2 * n)?)?, b: part(hex.get(2 * n..)?)? })
    } else if let Some(rgb) = s.strip_prefix("rgb:") {
        let parts: Vec<&str> = rgb.split('/').collect();
        if parts.len() != 3 {
            return None;
        }
        let scale = |p: &str| if p.len() > 4 { None } else { Some((255 * u32::from_str_radix(p, 16).ok()? / (16u32.pow(p.len() as u32) - 1)) as u8) };
        Some(Rgb { r: scale(parts[0])?, g: scale(parts[1])?, b: scale(parts[2])? })
    } else {
        None
    }
}

// ------------------------------------------------------------------------------------------ records

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

impl State {
    /// How much it wants the user: the record a pane shows is the one that wants them most.
    fn urgency(self) -> u8 {
        match self {
            State::Blocked => 4,
            State::Error => 3,
            State::Done => 2,
            State::Working => 1,
            State::Idle => 0,
        }
    }
}

/// What a blocked program waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Wait {
    /// Approval to do something.
    Permission,
    /// An answer to type.
    Question,
    /// A login, token or other credential.
    Auth,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub state: State,
    pub wait: Option<Wait>,
    /// 0 to 100, while working or blocked; None is "busy, no percentage".
    pub progress: Option<u8>,
    /// The program's own stable name (`claude-code`, `cargo`), from the record or one above it.
    pub app: Option<String>,
    pub title: Option<String>,
    /// One line: what it does, waits for or finished.
    pub msg: Option<String>,
    /// When the report came, and its order among this pane's reports.
    pub at: Instant,
    seq: u64,
}

/// A pane's records, by id ("" is the root record).
#[derive(Default)]
pub struct Records {
    map: BTreeMap<String, Record>,
    seq: u64,
    /// Done and error records up to this report have been seen by the user.
    seen: u64,
    /// A program in this pane has used the protocol (its title glyphs, say, are then left out).
    pub used: bool,
}

/// What a pane shows: its record that wants the user most.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub state: State,
    pub wait: Option<Wait>,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub msg: Option<String>,
    pub at: Instant,
    /// A done or error record the user hasn't looked at yet.
    pub unseen: bool,
    /// Changes whenever what's shown does (for noticing transitions).
    pub seq: u64,
}

/// A report, checked: what it does to the records.
#[derive(Debug, PartialEq)]
enum Report {
    Set(String, Record),
    Clear(Option<String>),
}

impl Records {
    /// Applies one report body (after `7501;`). Returns whether anything changed. A report that breaks a
    /// rule of the protocol changes nothing.
    #[cfg(test)]
    pub fn apply(&mut self, body: &str) -> bool {
        self.apply_at(body, Instant::now())
    }

    /// Applies one that came at `now`.
    pub fn apply_at(&mut self, body: &str, now: Instant) -> bool {
        let Some(report) = parse(body, self.seq + 1, now) else { return false };
        self.used = true;
        // The same report again (a program repeats its state as it redraws) is no news: the record keeps
        // its time, so "waiting since" stays true and the user isn't told twice.
        if let Report::Set(id, rec) = &report {
            if self.map.get(id).is_some_and(|old| (old.state, old.wait, old.progress, &old.app, &old.title, &old.msg) == (rec.state, rec.wait, rec.progress, &rec.app, &rec.title, &rec.msg)) {
                return false;
            }
        }
        self.seq += 1;
        match report {
            Report::Set(id, rec) => {
                if !self.map.contains_key(&id) && self.map.len() >= MAX_RECORDS {
                    if let Some(oldest) = self.map.iter().min_by_key(|(_, r)| r.seq).map(|(k, _)| k.clone()) {
                        self.map.remove(&oldest);
                    }
                }
                self.map.insert(id, rec);
            }
            Report::Clear(None) => self.map.clear(),
            Report::Clear(Some(id)) => {
                let below = format!("{id}/");
                self.map.retain(|k, _| *k != id && !k.starts_with(&below));
            }
        }
        true
    }

    /// The program ended, or a new shell prompt began: working and blocked records end; done and error
    /// ones stay for the user to find.
    pub fn program_ended(&mut self) -> bool {
        // The next program may never report: its title and output are read again.
        self.used = false;
        let before = self.map.len();
        self.map.retain(|_, r| !matches!(r.state, State::Working | State::Blocked));
        self.map.len() != before
    }

    /// A full reset (RIS) removes every record.
    pub fn reset(&mut self) -> bool {
        let had = !self.map.is_empty();
        self.map.clear();
        had
    }

    /// The user has looked at the pane: its done and error records are no longer news.
    pub fn mark_seen(&mut self) {
        self.seen = self.seq;
    }

    pub fn summary(&self) -> Option<Summary> {
        let (id, r) = self.map.iter().max_by_key(|(_, r)| (r.state.urgency(), r.seq))?;
        let app = r.app.clone().or_else(|| self.inherited_app(id));
        let unseen = matches!(r.state, State::Done | State::Error) && r.seq > self.seen;
        Some(Summary { state: r.state, wait: r.wait, progress: r.progress, app, msg: r.msg.clone(), at: r.at, unseen, seq: r.seq })
    }

    /// The `app` of the nearest record above `id` that has one.
    fn inherited_app(&self, id: &str) -> Option<String> {
        let mut id = id;
        while !id.is_empty() {
            id = id.rfind('/').map_or("", |i| &id[..i]);
            if let Some(a) = self.map.get(id).and_then(|r| r.app.clone()) {
                return Some(a);
            }
        }
        None
    }
}

fn parse(body: &str, seq: u64, at: Instant) -> Option<Report> {
    let mut pairs: BTreeMap<&str, &str> = BTreeMap::new();
    for pair in body.split(':') {
        let Some((k, v)) = pair.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let key_ok = !k.is_empty() && k.len() <= 16 && k.bytes().all(|b| b.is_ascii_lowercase());
        let value_ok = v.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b));
        if key_ok && value_ok {
            pairs.insert(k, v); // the last of a repeated key wins
        }
    }
    let id = match pairs.get("id") {
        None => String::new(),
        Some(id) if valid_id(id) => id.to_string(),
        Some(_) => return None,
    };
    let state = match *pairs.get("state")? {
        "idle" => State::Idle,
        "working" => State::Working,
        "done" => State::Done,
        "blocked" => State::Blocked,
        "error" => State::Error,
        "clear" => return Some(Report::Clear(pairs.contains_key("id").then_some(id))),
        _ => return None,
    };
    let text = |key: &str, max_encoded: usize, max_decoded: usize| -> Result<Option<String>, ()> {
        let Some(v) = pairs.get(key) else { return Ok(None) };
        if v.len() > max_encoded {
            return Err(());
        }
        let bytes = base64(v).ok_or(())?;
        if bytes.len() > max_decoded {
            return Err(());
        }
        let s = String::from_utf8(bytes).map_err(|_| ())?;
        if s.chars().any(char::is_control) {
            return Err(());
        }
        // Text direction overrides and other invisible formatting could disguise it outside the grid.
        let s: String = s.chars().filter(|c| !invisible(*c)).collect();
        Ok(Some(s).filter(|s| !s.trim().is_empty()))
    };
    let (Ok(title), Ok(msg)) = (text("title", 256, 192), text("msg", 2732, 2048)) else { return None };
    let wait = match (state, pairs.get("kind").copied()) {
        (State::Blocked, Some("permission")) => Some(Wait::Permission),
        (State::Blocked, Some("question")) => Some(Wait::Question),
        (State::Blocked, Some("auth")) => Some(Wait::Auth),
        _ => None,
    };
    let progress = match state {
        State::Working | State::Blocked => pairs.get("progress").and_then(|p| p.parse::<u8>().ok()).filter(|p| *p <= 100 && !pairs["progress"].starts_with('+')),
        _ => None,
    };
    let app = pairs.get("app").filter(|a| (1..=32).contains(&a.len()) && a.bytes().all(id_byte)).map(|a| a.to_string());
    Some(Report::Set(id, Record { state, wait, progress, app, title, msg, at, seq }))
}

fn id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.+-".contains(&b)
}

fn valid_id(id: &str) -> bool {
    let segs: Vec<&str> = id.split('/').collect();
    id.len() <= 128 && segs.len() <= 8 && segs.iter().all(|s| (1..=32).contains(&s.len()) && s.bytes().all(id_byte))
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{061C}' | '\u{E0000}'..='\u{E007F}')
}

/// Standard base64, padding optional.
fn base64(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    if s.contains('=') || s.len() % 4 == 1 {
        return None;
    }
    let val = |b: u8| -> Option<u32> {
        Some(match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, &b) in chunk.iter().enumerate() {
            n |= val(b)? << (18 - 6 * i);
        }
        let bytes = n.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------- pty

/// What the panes' I/O threads need to send a desktop notification themselves, for a program that waits,
/// finished or failed while the window isn't drawn (hidden, minimised). The UI keeps it current; None
/// while notifications are off.
#[derive(Default)]
pub struct Desk {
    send: Mutex<Option<DeskSend>>,
    /// The window's colours, for the answers to programs' colour queries (`Colors`).
    theme: Mutex<Option<crate::theme::Theme>>,
}

#[derive(Clone)]
pub struct DeskSend {
    pub sound: Option<crate::notify::Sound>,
    pub focus_tx: Sender<crate::pane::PaneId>,
    pub activator: Option<crate::notify::WaylandActivator>,
}

impl Desk {
    pub fn set(&self, send: Option<DeskSend>) {
        *self.send.lock().unwrap_or_else(|e| e.into_inner()) = send;
    }

    fn get(&self) -> Option<DeskSend> {
        self.send.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_theme(&self, theme: &crate::theme::Theme) {
        *self.theme.lock().unwrap_or_else(|e| e.into_inner()) = Some(theme.clone());
    }

    /// The theme's colour for alacritty's index `i`, as the UI would answer it.
    fn theme_color(&self, i: usize) -> Option<alacritty_terminal::vte::ansi::Rgb> {
        use crate::theme::TermColors;
        let c = self.theme.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.default_index(i);
        Some(alacritty_terminal::vte::ansi::Rgb { r: c.r, g: c.g, b: c.b })
    }
}

/// How long the UI has to show a new state before the I/O thread takes the window for hidden.
const UI_GRACE: Duration = Duration::from_millis(1500);

/// A pane's status records, shared by its I/O thread, which reads the reports, and the UI.
pub struct Shared {
    records: Mutex<Records>,
    /// The pane's event loop, for the probe's answer (set once the loop exists).
    reply: OnceLock<EventLoopSender>,
    ctx: egui::Context,
    pane: crate::pane::PaneId,
    desk: Arc<Desk>,
    /// The pane's title, kept here for a notification sent while the UI doesn't run.
    title: Mutex<String>,
    /// The newest report a desktop notification was sent for (by the UI or the I/O thread).
    notified: AtomicU64,
    /// A check for a hidden window is waiting.
    checking: AtomicBool,
    /// The pane's shell, to see from /proc what runs in front of it.
    shell: OnceLock<u32>,
    /// Desktop notifications the I/O thread sent since the user last looked at the pane.
    unseen_notices: std::sync::atomic::AtomicU32,
    /// The program's colours and the answers to its colour queries, in order.
    colors: Mutex<Colors>,
    /// The pane's size, for the answer to CSI 14 t.
    size: Mutex<Option<WindowSize>>,
    /// The commands run in the pane.
    log: Mutex<crate::commands::Log>,
    /// What the pane printed for an earlier window is being printed again (`ScanPty::replay`): when that was. Nothing is
    /// answered and nobody is told meanwhile.
    again: Mutex<Option<Instant>>,
    /// The pictures programs showed in it.
    pictures: crate::graphics::Pictures,
    /// Rung when the program printed something, for a phone that shows the pane (`phone.rs`).
    pub bell: crate::phone::Bell,
}

/// What to slip into the output after something found in it.
enum Slip {
    Nothing,
    /// The link round a prompt opens or closes.
    Tag(crate::commands::Tag),
    /// The cells of a picture.
    Cells(Vec<u8>),
}

/// The most notifications the I/O thread sends for a pane the user hasn't looked at since: a program can
/// report "waits" every second.
const MAX_UNSEEN_NOTICES: u32 = 3;

impl Shared {
    pub fn new(ctx: egui::Context, pane: crate::pane::PaneId, desk: Arc<Desk>) -> Arc<Self> {
        Arc::new(Self {
            records: Mutex::default(),
            reply: OnceLock::new(),
            ctx,
            pane,
            desk,
            title: Mutex::default(),
            notified: AtomicU64::new(0),
            checking: AtomicBool::new(false),
            shell: OnceLock::new(),
            unseen_notices: Default::default(),
            colors: Mutex::default(),
            size: Mutex::default(),
            log: Mutex::default(),
            again: Mutex::default(),
            pictures: Default::default(),
            bell: Default::default(),
        })
    }

    /// Old output is being printed again.
    pub fn replaying(&self) -> bool {
        self.again.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// When what is scanned was printed: now, or then.
    fn now(&self) -> Instant {
        self.again.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(Instant::now)
    }

    pub fn pictures(&self) -> &crate::graphics::Pictures {
        &self.pictures
    }

    /// The commands run in the pane.
    pub fn log(&self) -> std::sync::MutexGuard<'_, crate::commands::Log> {
        self.log.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The answer to alacritty's request for colour `i` (see `Colors`), or None to leave it to the UI.
    pub fn color_answer(&self, i: usize) -> Option<alacritty_terminal::vte::ansi::Rgb> {
        self.colors.lock().unwrap_or_else(|e| e.into_inner()).answer(i).flatten()
    }

    pub fn set_size(&self, size: WindowSize) {
        *self.size.lock().unwrap_or_else(|e| e.into_inner()) = Some(size);
    }

    pub fn size(&self) -> Option<WindowSize> {
        *self.size.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_shell(&self, pid: u32) {
        let _ = self.shell.set(pid);
    }

    /// One more notification from the I/O thread, unless `MAX_UNSEEN_NOTICES` went out since the user last
    /// looked at the pane.
    fn notice_allowed(&self) -> bool {
        self.unseen_notices.fetch_add(1, Ordering::SeqCst) < MAX_UNSEEN_NOTICES
    }

    pub fn set_reply(&self, sender: EventLoopSender) {
        let _ = self.reply.set(sender);
    }

    /// Writes to the program from the I/O thread (answers to its queries). False before the event loop exists.
    pub fn write(&self, bytes: &[u8]) -> bool {
        self.replaying() || self.reply.get().is_some_and(|s| s.send(Msg::Input(bytes.to_vec().into())).is_ok())
    }

    /// The pane's title as its program last set it, also in a window that isn't drawn.
    pub fn title(&self) -> String {
        self.title.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_title(&self, title: &str) {
        *self.title.lock().unwrap_or_else(|e| e.into_inner()) = crate::pane::title_from(title.to_string());
    }

    /// Whether to send the desktop notification for report `seq`: yes once, to whichever of the UI and
    /// the I/O thread asks first.
    pub fn claim_notice(&self, seq: u64) -> bool {
        self.notified.fetch_max(seq, Ordering::SeqCst) < seq
    }

    /// A desktop notification went out for report `seq` already (sent while the window was hidden).
    pub fn notified(&self, seq: u64) -> bool {
        self.notified.load(Ordering::SeqCst) >= seq
    }

    /// After a change: the UI shows it at its next frame. If no frame comes within `UI_GRACE`, the window
    /// isn't drawn, and a program that now waits, finished or failed gets its notification from here.
    fn watch(this: &Arc<Self>) {
        let worth = |s: &Summary| s.state == State::Blocked || (matches!(s.state, State::Done | State::Error) && s.unseen);
        if this.replaying() || !this.summary().is_some_and(|s| worth(&s)) || this.desk.get().is_none() || this.checking.swap(true, Ordering::SeqCst) {
            return;
        }
        let frames = |ctx: &egui::Context| ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
        let (me, frame) = (this.clone(), frames(&this.ctx));
        let spawned = std::thread::Builder::new().name("s-term-status".into()).spawn(move || {
            std::thread::sleep(UI_GRACE);
            me.checking.store(false, Ordering::SeqCst);
            if frames(&me.ctx) != frame {
                return; // the UI is drawing: it tells the user
            }
            // What runs in front: the UI ends a program's records when the shell is back, but it isn't
            // running. A program that printed "waits" and quit (`cat` of a file) waits for nothing.
            let front = me.shell.get().map(|&pid| crate::pane::foreground_of(pid));
            if front.as_ref().is_some_and(|(_, shell)| *shell) {
                me.with(Records::program_ended);
            }
            let program = me.shell.get().zip(front.as_ref()).filter(|(_, (_, shell))| !shell).map(|(&pid, (name, _))| (crate::pane::foreground_pgid_of(pid).and_then(crate::pane::ai_tool_of), name.as_str()));
            let (Some(s), Some(send)) = (me.summary().filter(|s| worth(s)), me.desk.get()) else { return };
            let Some(crate::pane::Attention::Status { title, msg, .. }) = crate::pane::Attention::from_status(&s, program) else { return };
            if !me.claim_notice(s.seq) || !me.notice_allowed() {
                return;
            }
            let place = me.title.lock().map(|t| crate::history::clean_title(&t)).ok().flatten().unwrap_or_else(|| "S-term".into());
            let body = msg.map_or_else(|| place.clone(), |m| format!("{m}\n{place}"));
            crate::notify::send(me.ctx.clone(), me.pane, title, body, send.sound, send.focus_tx, send.activator);
        });
        if spawned.is_err() {
            this.checking.store(false, Ordering::SeqCst);
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Records) -> T) -> T {
        f(&mut self.records.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn summary(&self) -> Option<Summary> {
        self.with(|r| r.summary())
    }

    /// A program in the pane reports its state: S-term's guesses from the title and the output stay out.
    pub fn used(&self) -> bool {
        self.with(|r| r.used)
    }

    pub fn mark_seen(&self) {
        self.unseen_notices.store(0, Ordering::SeqCst);
        self.with(Records::mark_seen)
    }

    /// The shell is back in the foreground (for shells that don't mark their prompt with OSC 133).
    pub fn program_ended(&self) {
        if self.with(Records::program_ended) {
            self.ctx.request_repaint();
        }
    }

    /// Takes what the scanner found: whether the records changed, and what to slip in after it.
    fn handle(&self, found: Found) -> (bool, Slip) {
        use crate::commands::{Mark, Tag};
        let mut slip = Slip::Nothing;
        let changed = match found {
            Found::Probe => {
                if let Some(s) = self.reply.get() {
                    let _ = s.send(Msg::Input(PROBE_REPLY.into()));
                }
                false
            }
            Found::Report(body) => {
                let now = self.now();
                self.with(|r| r.apply_at(&body, now))
            }
            Found::Mark(mark, pid) => {
                let prompt = matches!(mark, Mark::Prompt { more: false, .. });
                slip = self.log().mark(mark, pid, self.shell.get().copied(), self.now()).map_or(Slip::Nothing, Slip::Tag);
                self.ctx.request_repaint();
                prompt && self.with(|r| {
                    // The next program must report again before its state is trusted.
                    r.used = false;
                    r.program_ended()
                })
            }
            Found::PromptShown => {
                slip = Slip::Tag(Tag::Close);
                false
            }
            Found::Reset => {
                // A full reset gives back the theme's colours, in alacritty too.
                self.colors.lock().unwrap_or_else(|e| e.into_inner()).set.clear();
                self.pictures.clear();
                self.with(Records::reset)
            }
            Found::Colors(body) => {
                let desk = &self.desk;
                self.colors.lock().unwrap_or_else(|e| e.into_inner()).apply(&body, &|i| desk.theme_color(i));
                false
            }
            Found::Picture(kind, body) => {
                let taken = self.pictures.take(kind, body, self.size(), &self.ctx);
                // Before alacritty parses what follows: programs ask for a picture's answer and then for DA1's, and take the
                // second alone for a no.
                if let Some(answer) = taken.answer {
                    self.write(&answer);
                }
                if !taken.place.is_empty() {
                    slip = Slip::Cells(taken.place);
                }
                false
            }
            Found::Alternate(on) => {
                self.pictures.alternate(on);
                false
            }
        };
        if changed {
            self.ctx.request_repaint();
        }
        (changed, slip)
    }
}

/// Bytes of pictures read in a row before alacritty's loop is sent round once, which gives the terminal's lock back.
const PICTURE_RUN: usize = 64 << 10;

/// Reads what a pane's program prints and hands it on, after the scanner has seen it: with a link round each prompt so that
/// its place in the grid is known (`commands.rs`), and with cells in place of the bytes of pictures (`graphics.rs`).
///
/// A read that gives 0 bytes isn't the end: all there was belonged to a picture. alacritty's loop then goes back to waiting,
/// and the PTY wakes it at once when there is more.
pub struct ScanReader<R> {
    inner: R,
    scanner: Scanner,
    found: Vec<(usize, Found)>,
    shared: Arc<Shared>,
    /// A link round a prompt is open.
    tagged: bool,
    /// The longest buffer seen: the loop's own when nothing in it waits to be parsed.
    whole: usize,
    /// Bytes of pictures since the loop last went round.
    pictures: usize,
}

impl<R> ScanReader<R> {
    fn new(inner: R, shared: Arc<Shared>) -> Self {
        Self { inner, scanner: Scanner::default(), found: Vec::new(), shared, tagged: false, whole: 0, pictures: 0 }
    }
}

/// `bytes` without the parts in `cut`, and with each of `put` at its place (all in order, no place inside a cut).
fn splice(bytes: &[u8], cut: &[(usize, usize)], put: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + put.iter().map(|(_, b)| b.len()).sum::<usize>());
    let (mut at, mut put) = (0, put.iter().peekable());
    for &(from, to) in cut.iter().chain(&[(bytes.len(), bytes.len())]) {
        while let Some((place, b)) = put.next_if(|p| p.0 <= from) {
            out.extend_from_slice(&bytes[at..*place]);
            out.extend_from_slice(b);
            at = *place;
        }
        out.extend_from_slice(&bytes[at..from]);
        at = to;
    }
    out
}

impl<R: Read> Read for ScanReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        use crate::commands::Tag;
        self.whole = self.whole.max(buf.len());
        // With much waiting to be parsed there may be no room for a picture's cells: the loop parses it first. And it holds
        // the terminal's lock for as long as it reads, which the cut bytes don't count for: the window would stand still
        // while a big picture comes in.
        if buf.len() * 4 < self.whole || self.pictures > PICTURE_RUN {
            self.pictures = 0;
            return Ok(0);
        }
        // Room is kept for what is slipped in, so that none of it waits here for a next read that may not come.
        let room = buf.len() / 2;
        let cap = buf.len() - room;
        let mut n = self.inner.read(&mut buf[..cap])?;
        let placed = self.scanner.feed(&buf[..n], &mut self.found);
        // What goes right after a sequence that ends in the next bytes waits for them; the rest is known now (a colour query
        // has to be, before alacritty asks).
        let mut early = self.found.split_off(placed);
        let wait = early.iter().position(|(_, f)| matches!(f, Found::Mark(..) | Found::Picture(..))).unwrap_or(early.len());
        let late = early.split_off(wait);
        let mut changed = false;
        let (mut put, mut extra): (Vec<(usize, Vec<u8>)>, usize) = (Vec::new(), 0);
        for (at, f) in std::mem::replace(&mut self.found, late).into_iter().chain(early) {
            let (c, slip) = self.shared.handle(f);
            changed |= c;
            let close = Tag::Close.bytes().len();
            match slip {
                Slip::Tag(t @ Tag::Open(_)) => {
                    let b = t.bytes();
                    if extra + b.len() + close <= room {
                        extra += b.len();
                        put.push((at, b));
                        self.tagged = true;
                    }
                }
                Slip::Tag(Tag::Close) if self.tagged && extra + close <= room => {
                    extra += close;
                    put.push((at, Tag::Close.bytes()));
                    self.tagged = false;
                }
                Slip::Cells(b) if extra + b.len() + close <= room => {
                    extra += b.len();
                    put.push((at, b));
                }
                _ => {}
            }
        }
        let cut = &self.scanner.cut;
        if !cut.is_empty() || !put.is_empty() {
            self.pictures += cut.iter().map(|(from, to)| to - from).sum::<usize>();
            let out = splice(&buf[..n], cut, &put);
            n = out.len();
            buf[..n].copy_from_slice(&out);
        }
        if changed {
            Shared::watch(&self.shared);
        }
        Ok(n)
    }
}

/// Where a pane's bytes come from: its terminal, each of them kept in the pane's ring (`hold.rs`) for a window after this
/// one. Before that, what was kept for this one.
pub struct Source {
    before: std::collections::VecDeque<u8>,
    file: File,
    ring: Option<Arc<Mutex<Ring>>>,
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.before.is_empty() {
            return self.before.read(buf);
        }
        let n = self.file.read(buf)?;
        if let Some(r) = &self.ring {
            r.lock().unwrap_or_else(|e| e.into_inner()).append(&buf[..n]);
        }
        Ok(n)
    }
}

/// The terminal's side of a pane: one this window opened, whose shell is its child, or one taken over from a window that is
/// gone (`hold.rs`).
enum End {
    Own(tty::Pty),
    Taken { file: File, ended: std::os::fd::OwnedFd },
}

/// alacritty's PTY, read through a `ScanReader`: the scanning runs on the pane's I/O thread, before
/// alacritty parses the bytes, so it works while the window isn't drawn and the probe's answer goes out
/// ahead of the answers alacritty's parser leaves to the UI.
pub struct ScanPty {
    end: End,
    reader: ScanReader<Source>,
}

impl ScanPty {
    pub fn new(pty: tty::Pty, shared: Arc<Shared>, ring: Option<Arc<Mutex<Ring>>>) -> io::Result<Self> {
        // The same open file (and so the same non-blocking mode) as the one the event loop polls.
        let file = pty.file().try_clone()?;
        Ok(Self { end: End::Own(pty), reader: ScanReader::new(Source { before: Default::default(), file, ring }, shared) })
    }

    /// A terminal whose shell `shell` was started by another window.
    pub fn taken(master: std::os::fd::OwnedFd, shell: u32, shared: Arc<Shared>, ring: Arc<Mutex<Ring>>) -> io::Result<Self> {
        let file = File::from(master);
        let ended = crate::hold::pidfd(shell)?;
        Ok(Self { end: End::Taken { file: file.try_clone()?, ended }, reader: ScanReader::new(Source { before: Default::default(), file, ring: Some(ring) }, shared) })
    }

    /// Prints what the ring kept into `term`, through the same scanner, in the sizes the pane had; `term` is left in the last
    /// of them. A sequence that isn't whole yet waits for its rest.
    pub fn replay<L: alacritty_terminal::event::EventListener>(&mut self, term: &mut alacritty_terminal::term::Term<L>) {
        use crate::hold::Part;
        let Some(ring) = self.reader.inner.ring.clone() else { return };
        let (parts, tail) = ring.lock().unwrap_or_else(|e| e.into_inner()).replay();
        let shared = self.reader.shared.clone();
        let set = |t: Option<Instant>| *shared.again.lock().unwrap_or_else(|e| e.into_inner()) = t;
        let (now, now_ms) = (Instant::now(), crate::hold::now_ms());
        set(Some(now));
        let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
        let mut buf = vec![0u8; 1 << 20];
        for part in parts {
            match part {
                Part::At(ms) => set(Some(now.checked_sub(Duration::from_millis(now_ms.saturating_sub(ms))).unwrap_or(now))),
                Part::Size(cols, rows) => {
                    let size = crate::pane::GridSize { cols: cols.max(2) as usize, rows: rows.max(1) as usize };
                    if let Some(mut s) = shared.size() {
                        (s.num_cols, s.num_lines) = (size.cols as u16, size.rows as u16);
                        shared.set_size(s);
                    }
                    term.resize(size);
                }
                Part::Bytes(b) => {
                    self.reader.inner.before = b.into();
                    while !self.reader.inner.before.is_empty() {
                        let Ok(n) = self.reader.read(&mut buf) else { break };
                        for &b in &buf[..n] {
                            parser.advance(term, b);
                        }
                    }
                }
            }
        }
        parser.stop_sync(term);
        self.reader.inner.before = tail.into();
        set(None);
    }
}

impl Drop for End {
    fn drop(&mut self) {
        // (Not when the window is falling, as in `Drop for Pane`: its holder still has the terminal.)
        if std::thread::panicking() {
            return;
        }
        // (alacritty's own does this for a child. By its pidfd: a shell that has ended was reaped, and its number may be another program's by now.)
        if let End::Taken { ended, .. } = self {
            use std::os::fd::AsRawFd;
            unsafe { libc::syscall(libc::SYS_pidfd_send_signal, ended.as_raw_fd(), libc::SIGHUP, std::ptr::null::<libc::siginfo_t>(), 0) };
        }
    }
}

/// How the event loop tells the terminal's events from the shell's end (alacritty keeps its names for them private).
const TERMINAL: usize = 0;
const SHELL: usize = 1;

impl EventedReadWrite for ScanPty {
    type Reader = ScanReader<Source>;
    type Writer = File;

    unsafe fn register(&mut self, poll: &Arc<polling::Poller>, mut interest: polling::Event, mode: polling::PollMode) -> io::Result<()> {
        match &mut self.end {
            End::Own(pty) => unsafe { pty.register(poll, interest, mode) },
            End::Taken { file, ended, .. } => {
                interest.key = TERMINAL;
                unsafe {
                    poll.add_with_mode(&*file, interest, mode)?;
                    poll.add_with_mode(&*ended, polling::Event::readable(SHELL), polling::PollMode::Level)
                }
            }
        }
    }

    fn reregister(&mut self, poll: &Arc<polling::Poller>, mut interest: polling::Event, mode: polling::PollMode) -> io::Result<()> {
        match &mut self.end {
            End::Own(pty) => pty.reregister(poll, interest, mode),
            End::Taken { file, .. } => {
                interest.key = TERMINAL;
                poll.modify_with_mode(&*file, interest, mode)
            }
        }
    }

    fn deregister(&mut self, poll: &Arc<polling::Poller>) -> io::Result<()> {
        match &mut self.end {
            End::Own(pty) => pty.deregister(poll),
            End::Taken { file, ended, .. } => {
                poll.delete(&*file)?;
                poll.delete(&*ended)
            }
        }
    }

    fn reader(&mut self) -> &mut Self::Reader {
        &mut self.reader
    }

    fn writer(&mut self) -> &mut Self::Writer {
        match &mut self.end {
            End::Own(pty) => pty.writer(),
            End::Taken { file, .. } => file,
        }
    }
}

impl OnResize for ScanPty {
    fn on_resize(&mut self, size: WindowSize) {
        match &mut self.end {
            End::Own(pty) => pty.on_resize(size),
            End::Taken { file, .. } => {
                let win = libc::winsize { ws_row: size.num_lines, ws_col: size.num_cols, ws_xpixel: size.num_cols * size.cell_width, ws_ypixel: size.num_lines * size.cell_height };
                unsafe { libc::ioctl(std::os::fd::AsRawFd::as_raw_fd(file), libc::TIOCSWINSZ, &win as *const _) };
            }
        }
    }
}

impl EventedPty for ScanPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        match &mut self.end {
            End::Own(pty) => pty.next_child_event(),
            // (Not this window's child: how it ended is its parent's to know.)
            End::Taken { .. } => Some(ChildEvent::Exited(None)),
        }
    }
}

// -------------------------------------------------------------------------------------------- tests

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::commands::Mark;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Term;

    /// A terminal fed what a pane's program prints, through the reader its pane has.
    pub struct Reader {
        pub term: Term<VoidListener>,
        parser: alacritty_terminal::vte::ansi::Processor,
        reader: ScanReader<std::collections::VecDeque<u8>>,
    }

    impl Reader {
        pub fn new(cols: usize, rows: usize, shell: u32) -> Self {
            let shared = Shared::new(egui::Context::default(), 1, Arc::new(Desk::default()));
            shared.set_shell(shell);
            Self { term: Term::new(Default::default(), &crate::pane::GridSize { cols, rows }, VoidListener), parser: Default::default(), reader: ScanReader::new(Default::default(), shared) }
        }

        /// Prints `s`, read in pieces of `piece` bytes.
        pub fn print_in(&mut self, s: &str, piece: usize) {
            self.reader.inner.extend(s.as_bytes());
            let mut buf = vec![0; piece * 2];
            while !self.reader.inner.is_empty() {
                let n = self.reader.read(&mut buf).unwrap();
                for &b in &buf[..n] {
                    self.parser.advance(&mut self.term, b);
                }
            }
        }

        pub fn print(&mut self, s: &str) {
            self.print_in(s, 8192);
        }

        /// Prints `s` as it comes over a PTY: `piece` bytes a read at most, into a buffer with room for much more.
        pub fn trickle(&mut self, s: &str, piece: usize) {
            let mut buf = vec![0; 65536];
            for c in s.as_bytes().chunks(piece) {
                self.reader.inner.extend(c);
                while !self.reader.inner.is_empty() {
                    let n = self.reader.read(&mut buf).unwrap();
                    for &b in &buf[..n] {
                        self.parser.advance(&mut self.term, b);
                    }
                }
            }
        }

        pub fn resize(&mut self, cols: usize, rows: usize) {
            self.term.resize(crate::pane::GridSize { cols, rows });
        }

        pub fn log(&self) -> std::sync::MutexGuard<'_, crate::commands::Log> {
            self.reader.shared.log()
        }
    }

    fn b64(s: &str) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in s.as_bytes().chunks(3) {
            let n = c.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
            for i in 0..=c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }

    fn scan(chunks: &[&[u8]]) -> Vec<Found> {
        let mut s = Scanner::default();
        let (mut all, mut out) = (Vec::new(), Vec::new());
        for c in chunks {
            let placed = s.feed(c, &mut out);
            all.extend(out.drain(..placed).map(|(_, f)| f));
        }
        all.extend(out.into_iter().map(|(_, f)| f));
        all
    }

    #[test]
    fn finds_probes_reports_prompts_and_resets_in_any_pieces() {
        let stream = b"hello \x1b[1mbold\x1b[0m \x1b]7501;?\x1b\\\x1b[c\x1b]7501;state=working:app=claude-code\x07text\x1b]133;A\x07$ \x1b]0;title\x07\x1bc";
        let want = vec![Found::Probe, Found::Report("state=working:app=claude-code".into()), Found::Mark(Mark::Prompt { more: false, clicks: false }, None), Found::Reset];
        assert_eq!(scan(&[stream]), want);
        // Byte by byte, as a slow PTY could hand it over.
        let bytes: Vec<&[u8]> = stream.chunks(1).collect();
        assert_eq!(scan(&bytes), want);
        // Split at every place in two.
        for i in 0..stream.len() {
            assert_eq!(scan(&[&stream[..i], &stream[i..]]), want, "split at {i}");
        }
    }

    #[test]
    fn other_sequences_are_left_alone() {
        // OSC 52 with a large body, an OSC 133 of another kind, a DCS and an APC string holding report-like text, and a
        // report cancelled by CAN.
        let big = format!("\x1b]52;c;{}\x07", "A".repeat(100_000));
        let s = format!("{big}\x1b]133;L\x07\x1bP7501;state=done\x07\x1b\\\x1b_]7501;state=done\x1b\\\x1b]7501;state=done\x18");
        assert_eq!(scan(&[s.as_bytes()]), vec![]);
        // Too long: dropped whole.
        let long = format!("\x1b]7501;state=working:msg={}\x07", "A".repeat(5000));
        assert_eq!(scan(&[long.as_bytes()]), vec![]);
    }

    /// The links round prompts go where they belong however the output is cut into pieces, the rest of it reaches the
    /// terminal as printed, and a shell that never says where its prompt ends has only its first line linked.
    #[test]
    fn prompts_are_linked_in_any_pieces_and_nothing_else_changes() {
        let s = "\x1b]133;D;0\x1b\\\x1b]133;A\x1b\\\x1b[1m❯\x1b[0m \x1b]133;B\x1b\\echo é\r\n\x1b]133;C\x1b\\é\r\n\x1b]133;D;3\x07\x1b]133;A\x07❯ \x1b]133;B\x07";
        let grid = |r: &Reader| {
            use alacritty_terminal::index::{Column, Line};
            (0..4).map(|l| (0..10).map(|c| { let x = &r.term.grid()[Line(l)][Column(c)]; (x.c, crate::commands::tag_of(x)) }).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let mut whole = Reader::new(10, 4, 1);
        whole.print(s);
        let got = grid(&whole);
        let line = |l: usize| got[l].iter().map(|c| c.0).collect::<String>();
        assert_eq!([line(0), line(1), line(2)].map(|l| l.trim_end().to_string()), ["❯ echo é", "é", "❯"]);
        let tags = |l: usize| got[l].iter().map(|c| c.1).collect::<Vec<_>>();
        assert_eq!((&tags(0)[..3], &tags(1)[..2], &tags(2)[..3]), (&[Some(1), Some(1), None][..], &[None, None][..], &[Some(2), Some(2), None][..]));
        // (Pieces under 128 bytes have no room for the links; real reads are up to a megabyte.)
        for piece in [64, 65, 71, 80, 97, 128] {
            let mut r = Reader::new(10, 4, 1);
            r.print_in(s, piece);
            assert_eq!(grid(&r), got, "pieces of {piece}");
        }
        let mut r = Reader::new(10, 4, 1);
        r.print("\x1b]133;A\x07$ ls\r\nx\r\n");
        assert_eq!(grid(&r)[0].iter().map(|c| c.1).collect::<Vec<_>>()[..5], [Some(1), Some(1), Some(1), Some(1), None]);
        assert!(grid(&r)[1].iter().all(|c| c.1.is_none()));
    }

    #[test]
    fn pictures_are_taken_out_in_any_pieces() {
        use crate::graphics::Kind;
        // Kitty's, a Sixel, iTerm2's whole and its last part; a DCS that asks for a setting isn't one.
        let stream = b"a\x1b[?1049h\x1b_Gi=1;AA\x1b\\\x1b[1mb\x1bP0;1q~\x1b\\\x1b]1337;File=x:y\x07\x1b]1337;FileEnd\x07\x1bP$qm\x1b\\\x1b[?25;1049lc";
        let picture = |k, b: &[u8]| Found::Picture(k, b.to_vec());
        let want = vec![Found::Alternate(true), picture(Kind::Kitty, b"i=1;AA"), picture(Kind::Sixel, b"0;1q~"), picture(Kind::Iterm, b"File=x:y"), picture(Kind::Iterm, b"FileEnd"), Found::Alternate(false)];
        for i in 0..stream.len() {
            assert_eq!(scan(&[&stream[..i], &stream[i..]]), want, "split at {i}");
        }
        // The bytes cut are the pictures' own.
        let mut s = Scanner::default();
        s.feed(stream, &mut Vec::new());
        assert_eq!(s.cut.iter().map(|&(a, b)| &stream[a..b]).collect::<Vec<_>>(), [&b"i=1;AA"[..], b"~", b"x:y"]);
        assert_eq!(splice(b"0123456789", &[(2, 4), (6, 10)], &[(1, b"a".to_vec()), (5, b"b".to_vec()), (10, b"c".to_vec())]), b"0a14b5c");
    }

    /// With much of alacritty's buffer still to be parsed, nothing more is read: there might be no room for a picture.
    #[test]
    fn a_nearly_full_buffer_is_parsed_first() {
        let shared = Shared::new(egui::Context::default(), 1, Arc::default());
        let mut r = ScanReader::new(io::Cursor::new(vec![b'x'; 900]), shared);
        let mut buf = [0u8; 1000];
        assert_eq!(r.read(&mut buf).unwrap(), 500);
        assert_eq!(r.read(&mut buf[800..]).unwrap(), 0);
        assert_eq!(r.read(&mut buf[500..]).unwrap(), 250);
        assert_eq!(r.read(&mut buf).unwrap(), 150);
    }

    #[test]
    fn an_esc_ends_a_string_as_in_alacritty() {
        // vte dispatches an OSC at the ESC that ends it, whatever comes next, and an ESC inside a DCS ends
        // the DCS: what tmux passes through with a doubled ESC reaches alacritty as a real OSC, so the
        // scanner takes it too. It must see what alacritty sees.
        assert_eq!(scan(&[b"\x1b]7501;state=done\x1b]7501;?\x07"]), vec![Found::Report("state=done".into()), Found::Probe]);
        assert_eq!(scan(&[b"\x1bPtmux;\x1b\x1b]7501;state=done\x07\x1b\\"]), vec![Found::Report("state=done".into())]);
    }

    #[test]
    fn reports_replace_their_record_and_the_most_wanted_shows() {
        let mut r = Records::default();
        assert!(r.summary().is_none());
        assert!(r.apply(&format!("state=working:app=claude-code:msg={}", b64("Reading files"))));
        let s = r.summary().unwrap();
        assert_eq!((s.state, s.app.as_deref(), s.msg.as_deref()), (State::Working, Some("claude-code"), Some("Reading files")));
        // A child record blocks while the root still works: the block shows, with the root's app.
        r.apply(&format!("state=blocked:kind=permission:id=tool/bash:msg={}", b64("Allow Bash(cargo test)?")));
        let s = r.summary().unwrap();
        assert_eq!((s.state, s.wait, s.app.as_deref(), s.msg.as_deref()), (State::Blocked, Some(Wait::Permission), Some("claude-code"), Some("Allow Bash(cargo test)?")));
        // Each report replaces its record whole: no msg now.
        r.apply("state=working:id=tool/bash");
        assert_eq!(r.summary().unwrap().state, State::Working);
        r.apply("state=clear:id=tool");
        assert_eq!(r.summary().unwrap().msg.as_deref(), Some("Reading files"));
        r.apply("state=done:app=claude-code");
        let s = r.summary().unwrap();
        assert!(s.unseen && s.state == State::Done);
        r.mark_seen();
        assert!(!r.summary().unwrap().unseen);
        r.apply("state=clear");
        assert!(r.summary().is_none());
    }

    #[test]
    fn the_same_report_again_is_no_news() {
        let mut r = Records::default();
        let ask = format!("state=blocked:kind=permission:msg={}", b64("Allow Bash(ls)?"));
        assert!(r.apply(&ask));
        let first = r.summary().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(!r.apply(&ask), "a repeat changes nothing");
        let again = r.summary().unwrap();
        assert_eq!((again.seq, again.at), (first.seq, first.at));
        // A different question is news.
        assert!(r.apply(&format!("state=blocked:kind=permission:msg={}", b64("Allow Bash(rm x)?"))));
        assert!(r.summary().unwrap().seq > first.seq);
    }

    #[test]
    fn working_and_blocked_end_with_the_program_done_stays() {
        let mut r = Records::default();
        r.apply("state=working:id=a");
        r.apply("state=blocked:id=b:kind=question");
        r.apply("state=done:id=c");
        assert!(r.program_ended());
        assert_eq!(r.summary().unwrap().state, State::Done);
        assert!(r.reset());
        assert!(r.summary().is_none());
    }

    #[test]
    fn broken_reports_change_nothing() {
        let mut r = Records::default();
        r.apply("state=working:app=cargo");
        for bad in [
            "state=sleeping".to_string(),                              // unknown state
            "app=cargo".into(),                                        // no state
            "state=done:id=a//b".into(),                               // bad id: not the root
            format!("state=done:id={}", "a".repeat(33)),               // id segment too long
            "state=done:msg=@@@".into(),                               // not base64 (and a bad byte: skipped pair)
            "state=done:msg=QQ=Q".into(),                              // padding in the middle
            format!("state=done:msg={}", b64("line one\nline two")),   // a control character
            format!("state=done:title={}", b64(&"x".repeat(193))),     // title too long once decoded
        ] {
            assert!(!r.apply(&bad) || bad.contains("@@@"), "{bad}");
        }
        // The pair with a byte outside the value set is skipped, the rest applies.
        assert_eq!(r.summary().unwrap().state, State::Done);
        assert_eq!(r.summary().unwrap().msg, None);
    }

    #[test]
    fn values_are_checked_and_cleaned() {
        let mut r = Records::default();
        // kind only counts with blocked; progress only with working or blocked; app must fit its set.
        r.apply("state=done:kind=permission:progress=50:app=bad!app");
        let s = r.summary().unwrap();
        assert_eq!((s.wait, s.progress, s.app), (None, None, None));
        r.apply("state=working:progress=101:id=x");
        assert_eq!(r.summary().unwrap().progress, None);
        r.apply("state=blocked:progress=40:kind=auth:id=y");
        let s = r.summary().unwrap();
        assert_eq!((s.progress, s.wait), (Some(40), Some(Wait::Auth)));
        // A right-to-left override can't disguise the question shown in a notification.
        r.apply(&format!("state=blocked:id=z:msg={}", b64("Allow rm -rf \u{202E}fdp.exe")));
        assert_eq!(r.summary().unwrap().msg.as_deref(), Some("Allow rm -rf fdp.exe"));
        // Whitespace around keys and values, and a repeated key (the last wins).
        r.apply(" state = done : state = error : id = w ");
        assert!(r.map.get("w").is_some_and(|w| w.state == State::Error));
    }

    #[test]
    fn records_are_capped() {
        let mut r = Records::default();
        for i in 0..200 {
            r.apply(&format!("state=working:id=r{i}"));
        }
        assert_eq!(r.map.len(), MAX_RECORDS);
        assert!(r.map.contains_key("r199") && !r.map.contains_key("r0"));
    }

    #[test]
    fn the_reader_hands_on_every_byte_and_keeps_the_state() {
        let shared = Shared::new(egui::Context::default(), 1, Arc::default());
        let stream = format!("out\x1b]7501;state=blocked:kind=question:msg={}\x07more\x1b]133;A\x07$ ", b64("Which branch?"));
        let mut r = ScanReader::new(io::Cursor::new(stream.clone().into_bytes()), shared.clone());
        let (mut got, mut checked) = (Vec::new(), false);
        let mut buf = [0u8; 7];
        let has = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
        loop {
            let n = r.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
            // Blocked while the program runs, with its question.
            if has(&got, b"more") && !has(&got, b"133;A\x07") {
                let s = shared.summary().unwrap();
                assert_eq!((s.state, s.wait, s.msg.as_deref()), (State::Blocked, Some(Wait::Question), Some("Which branch?")));
                assert!(shared.used());
                checked = true;
            }
        }
        assert!(checked);
        assert_eq!(got, stream.as_bytes(), "alacritty gets every byte");
        // The shell's next prompt ended it.
        assert!(shared.summary().is_none() && !shared.used());
    }

    #[test]
    fn a_hidden_pane_notifies_three_times_until_looked_at() {
        let shared = Shared::new(egui::Context::default(), 1, Arc::default());
        assert!((0..3).all(|_| shared.notice_allowed()));
        assert!(!shared.notice_allowed() && !shared.notice_allowed());
        shared.mark_seen();
        assert!(shared.notice_allowed());
    }

    #[test]
    fn guesses_come_back_when_the_program_ends() {
        // A shell without the prompt script never sends OSC 133: the end of the program that reported is
        // the shell coming back to the foreground.
        let mut r = Records::default();
        assert!(r.apply("state=done:app=x"));
        assert!(r.used);
        r.program_ended();
        assert!(!r.used);
    }

    #[test]
    fn each_report_is_notified_once() {
        let shared = Shared::new(egui::Context::default(), 1, Arc::default());
        assert!(shared.claim_notice(3));
        assert!(!shared.claim_notice(3), "the UI and the I/O thread don't both send it");
        assert!(!shared.claim_notice(2), "nor an older one");
        assert!(shared.claim_notice(4));
    }

    #[test]
    fn the_answer_is_not_itself_a_probe() {
        // A tty with `stty -echoctl` (a common bashrc line that hides ^C) echoes what S-term writes back while
        // a program that doesn't read its input runs (`sleep`, `tail -f`). The answer is the probe byte for
        // byte, so one probe in a log line keeps S-term answering its own echo for as long as that runs:
        // measured, the pane's I/O thread at 15% of a core and the window at +60% CPU, with nothing on screen.
        assert_eq!(scan(&[PROBE_REPLY]), vec![], "the scanner takes S-term's own answer for a new probe");
    }

    #[test]
    fn base64_round_trips() {
        for s in ["", "a", "ab", "abc", "abcd", "Allow Bash(cargo test)?", "ñandú ✳"] {
            assert_eq!(base64(&b64(s)).as_deref(), Some(s.as_bytes()), "{s}");
            assert_eq!(base64(&format!("{}==", b64(s)).trim_end_matches("===")).is_some(), true);
        }
        assert_eq!(base64("QXBwbHkgMyB0byBhZGQsIDEgdG8gY2hhbmdlLCAwIHRvIGRlc3Ryb3k/").unwrap(), b"Apply 3 to add, 1 to change, 0 to destroy?");
        assert!(base64("A").is_none());
    }

    #[test]
    fn colour_answers_follow_the_program_s_own_changes_in_order() {
        use alacritty_terminal::vte::ansi::Rgb;
        let theme = |i: usize| Some(Rgb { r: i as u8, g: 0, b: 0 });
        let mut c = Colors::default();
        let ask = |c: &mut Colors, body: &[u8], i: usize| {
            c.apply(body, &theme);
            c.answer(i)
        };
        // The theme's colour until the program sets one; a query before a change in the same stream gets the old one.
        assert_eq!(ask(&mut c, b"11;?", 257), Some(Some(Rgb { r: 1, g: 0, b: 0 })));
        c.apply(b"11;?", &theme);
        c.apply(b"11;rgb:12/34/56", &theme);
        c.apply(b"11;?", &theme);
        assert_eq!(c.answer(257), Some(Some(Rgb { r: 1, g: 0, b: 0 })));
        assert_eq!(c.answer(257), Some(Some(Rgb { r: 0x12, g: 0x34, b: 0x56 })));
        // OSC 10 chains on to 11 and 12; `#rgb` and four-digit `rgb:` forms; a reset goes back to the theme.
        assert_eq!(ask(&mut c, b"10;#fff;?", 257), Some(Some(Rgb { r: 0x12, g: 0x34, b: 0x56 })));
        c.apply(b"10;?", &theme);
        assert_eq!(c.answer(256), Some(Some(Rgb { r: 0xf0, g: 0xf0, b: 0xf0 })));
        c.apply(b"111", &theme);
        assert_eq!(ask(&mut c, b"11;?", 257), Some(Some(Rgb { r: 1, g: 0, b: 0 })));
        // OSC 4 takes index and colour pairs; 104 alone resets them all.
        assert_eq!(ask(&mut c, b"4;1;rgb:ffff/0000/8080;1;?", 1), Some(Some(Rgb { r: 255, g: 0, b: 128 })));
        c.apply(b"104", &theme);
        assert_eq!(ask(&mut c, b"4;1;?", 1), Some(Some(Rgb { r: 1, g: 0, b: 0 })));
        // As in alacritty's parser: an even count of OSC 4 parameters is ignored whole, so is all past the 16th.
        c.apply(b"4;2;#000;3", &theme);
        assert_eq!(ask(&mut c, b"4;2;?", 2), Some(Some(Rgb { r: 2, g: 0, b: 0 })));
        // A request with no answer waiting for it (the scanner and the parser disagreed) is left to the UI.
        assert_eq!(c.answer(5), None);
        // Answers nobody takes don't pile up.
        for _ in 0..1000 {
            c.apply(b"11;?", &theme);
        }
        assert!(c.answers.len() <= MAX_ANSWERS);
        // The scanner hands on exactly these OSCs.
        let found = scan(&[b"\x1b]11;?\x07\x1b]4;1;?\x1b\\\x1b]104\x07\x1b]110\x07\x1b]2;title\x07\x1b]1104;x\x07"]);
        assert_eq!(found, vec![Found::Colors(b"11;?".to_vec()), Found::Colors(b"4;1;?".to_vec()), Found::Colors(b"104".to_vec()), Found::Colors(b"110".to_vec())]);
    }
}
