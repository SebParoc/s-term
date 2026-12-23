//! The commands run in a pane: where each one's prompt and output are in the scrollback, what was typed, how it ended
//! and how long it took. All of it comes from the marks the shell prints (OSC 133: `scripts/s-term-prompt.*`, and fish
//! by itself), which a pane's I/O thread reads (`status::Scanner`) into its [`Log`].
//!
//! The scanner sees bytes, not lines, so it can't say where in the grid a prompt lands. Instead the reader slips an
//! OSC 8 link round each prompt ([`TAG`] and the command's number) into what alacritty parses: the prompt's cells carry
//! it from then on, through scrolling, a resize's reflow and the scrollback's trimming, and [`Marks`] reads it back.
//! `links::link_at` leaves these links alone.
//!
//! A folded output is only not shown: [`Folds`] says which lines are hidden and turns rows on screen into lines of the
//! grid and back, so the terminal itself never knows.

use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor};

/// What the links round prompts begin with; the command's number follows.
pub const TAG: &str = "s-term-prompt:";
/// The most commands kept per pane, and the longest command line.
const MAX_COMMANDS: usize = 2000;
const MAX_TEXT: usize = 4000;

/// A mark of the shell's (OSC 133).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// `A`: a prompt begins; `more` for the prompt of a command's next line (`k=s`, bash's PS2), `clicks` when the shell moves
    /// its cursor to a click by itself, once it is told of one (`click_events=1`, fish 4).
    Prompt { more: bool, clicks: bool },
    /// `B`: the prompt ends, and what is typed follows.
    Typed,
    /// `C`: the command runs; with its line when the shell says it (fish).
    Runs(Option<String>),
    /// `D`: it ended, with its exit status.
    Ended(Option<i32>),
}

/// Reads the body of an OSC 133, after `133;`: the mark, and the shell's pid when it says it (`s=`, S-term's own
/// scripts do, so that the marks of a shell inside the pane's shell can be told apart).
pub fn parse(body: &[u8]) -> Option<(Mark, Option<u32>)> {
    let s = std::str::from_utf8(body).ok()?;
    let mut parts = s.split(';');
    let kind = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    let value = |k: &str| rest.iter().find_map(|p| p.strip_prefix(k)?.strip_prefix('='));
    let pid = value("s").and_then(|p| p.parse().ok());
    let mark = match kind {
        "A" => Mark::Prompt { more: value("k").is_some_and(|k| k != "i"), clicks: value("click_events") == Some("1") },
        "B" => Mark::Typed,
        "C" => Mark::Runs(value("cmdline_url").map(percent).map(|t| clean(&t)).filter(|t| !t.is_empty())),
        "D" => Mark::Ended(rest.first().and_then(|c| c.parse().ok())),
        _ => return None,
    };
    Some((mark, pid))
}

/// "%20" and the like, decoded.
fn percent(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        match (b[i], b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(c)) => {
                out.push(c);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A command as it is shown and typed again: its first line, with no control characters; with "…" at its end when that
/// isn't all of it.
fn clean(s: &str) -> String {
    let mut lines = s.trim().lines();
    let line: String = lines.next().unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    let cut: String = line.chars().take(MAX_TEXT).collect();
    let cut = cut.trim_end();
    if cut.len() < line.trim_end().len() || lines.any(|l| !l.trim().is_empty()) { format!("{cut} …") } else { cut.to_string() }
}

/// Whether a command's line is all of it, so that it can be typed again.
pub fn whole(text: &str) -> bool {
    !text.ends_with('…')
}

// ---------------------------------------------------------------------------------------------------- the log

/// A command (or a prompt nothing ran at yet).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Command {
    pub n: u64,
    /// Its line, once read off the screen (or told by the shell).
    pub text: Option<String>,
    pub started: Option<Instant>,
    pub ended: Option<Instant>,
    pub code: Option<i32>,
}

impl Command {
    pub fn running(&self) -> bool {
        self.started.is_some() && self.ended.is_none()
    }

    /// It ran to its end.
    pub fn done(&self) -> bool {
        self.ended.is_some()
    }

    pub fn took(&self) -> Option<Duration> {
        Some(self.ended?.duration_since(self.started?))
    }

    /// It ended with an exit status other than 0. Ctrl+C (130), a closed pipe (141) and being suspended (Ctrl+Z, 146 to 150)
    /// aren't failures.
    pub fn failed(&self) -> bool {
        self.code.is_some_and(failure)
    }
}

/// Whether an exit status says that something failed (`Command::failed`).
pub fn failure(code: i32) -> bool {
    !matches!(code, 0 | 130 | 141) && !suspended(code)
}

/// A program that Ctrl+Z put aside: it hasn't ended.
pub fn suspended(code: i32) -> bool {
    (146..=150).contains(&code)
}

/// What the reader slips into a pane's output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    Open(u64),
    Close,
}

impl Tag {
    pub fn bytes(self) -> Vec<u8> {
        match self {
            Tag::Open(n) => format!("\x1b]8;;{TAG}{n}\x1b\\").into_bytes(),
            Tag::Close => b"\x1b]8;;\x1b\\".to_vec(),
        }
    }
}

/// A pane's commands, oldest first, written by its I/O thread.
#[derive(Default)]
pub struct Log {
    list: VecDeque<Command>,
    next: u64,
    /// A `D` came since the last prompt, so the next `A` is another prompt and not the same one drawn again.
    ended: bool,
    /// The pane's own shell, the shells that say `C`, and those that say `D` have been heard.
    own: bool,
    runs: bool,
    ends: bool,
    /// The shell takes clicks at its prompt.
    clicks: bool,
    /// Goes up with each change.
    pub changes: u64,
}

impl Log {
    /// Takes a mark that shell `from` printed, in a pane whose shell is `shell`; returns what to slip in after it.
    pub fn mark(&mut self, m: Mark, from: Option<u32>, shell: Option<u32>, now: Instant) -> Option<Tag> {
        if m == Mark::Typed {
            return Some(Tag::Close);
        }
        // A shell inside the pane's own (a nested bash): its prompts are that command's output.
        match (from, shell) {
            (Some(a), Some(b)) if a == b => self.own = true,
            _ if self.own => return None,
            _ => {}
        }
        self.changes += 1;
        match m {
            Mark::Typed => Some(Tag::Close),
            Mark::Prompt { more: true, .. } => self.list.back().map(|c| Tag::Open(c.n)),
            Mark::Prompt { more: false, clicks } => {
                self.clicks = clicks;
                if let Some(last) = self.list.back_mut() {
                    if last.started.is_none() && !self.ended && self.ends {
                        return Some(Tag::Open(last.n));
                    }
                    if last.running() {
                        last.ended = Some(now);
                    }
                }
                self.ended = false;
                self.next += 1;
                self.list.push_back(Command { n: self.next, ..Default::default() });
                if self.list.len() > MAX_COMMANDS {
                    self.list.pop_front();
                }
                Some(Tag::Open(self.next))
            }
            Mark::Runs(text) => {
                self.runs = true;
                if let Some(last) = self.list.back_mut() {
                    (last.started, last.ended, last.code) = (Some(now), None, None);
                    last.text = text.or(last.text.take());
                }
                Some(Tag::Close)
            }
            Mark::Ended(code) => {
                (self.ends, self.ended) = (true, true);
                let runs = self.runs;
                if let Some(last) = self.list.back_mut() {
                    // With a shell that says `C`, a prompt nothing ran at (Enter alone, Ctrl+C) has nothing to end.
                    if last.running() || (!runs && last.ended.is_none()) {
                        (last.ended, last.code) = (Some(now), code);
                    }
                }
                Some(Tag::Close)
            }
        }
    }

    pub fn get(&self, n: u64) -> Option<&Command> {
        let first = self.list.front()?.n;
        self.list.get(n.checked_sub(first)? as usize)
    }

    /// The number of the newest prompt.
    pub fn last(&self) -> u64 {
        self.list.back().map_or(0, |c| c.n)
    }

    /// The command running now, or else the last that ran.
    pub fn latest(&self) -> Option<&Command> {
        self.list.iter().rev().find(|c| (c.started.is_some() || c.done()) && c.text.is_some())
    }

    /// The same, also when its line was never read (a program that clears the screen at once takes it away).
    pub fn last_run(&self) -> Option<&Command> {
        self.list.iter().rev().find(|c| c.started.is_some() || c.done())
    }

    pub fn set_text(&mut self, n: u64, text: String) {
        let Some(first) = self.list.front().map(|c| c.n) else { return };
        if let Some(c) = n.checked_sub(first).and_then(|i| self.list.get_mut(i as usize)) {
            c.text = Some(text);
        }
    }

    /// The prompt that waits for a command.
    pub fn waiting(&self) -> Option<u64> {
        self.list.back().filter(|c| c.started.is_none() && !c.done()).map(|c| c.n)
    }

    /// The commands that ran and whose line hasn't been read yet.
    pub fn unread(&self) -> Vec<u64> {
        self.list.iter().rev().take(64).filter(|c| (c.started.is_some() || c.done()) && c.text.is_none()).map(|c| c.n).collect()
    }

    /// The lines of the commands run here, newest first, each once.
    pub fn texts(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        self.list.iter().rev().filter_map(|c| c.text.clone()).filter(|t| !t.is_empty() && seen.insert(t.clone())).collect()
    }
}

/// The command lines in the shell's own history file, newest first: `shell` is the program S-term runs, or empty for the
/// user's login shell. Only the end of a long file is read.
pub fn shell_history(shell: &str) -> Vec<String> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let Some(home) = env("HOME") else { return vec![] };
    let program = shell.split_whitespace().next().map(str::to_string).or_else(|| std::env::var("SHELL").ok()).unwrap_or_default();
    let (file, read): (_, fn(&str) -> Vec<String>) = match program.rsplit('/').next().unwrap_or("") {
        "zsh" => (env("ZDOTDIR").unwrap_or_else(|| home.clone()).join(".zsh_history"), zsh_lines),
        "fish" => (env("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")).join("fish/fish_history"), fish_lines),
        _ => (home.join(".bash_history"), bash_lines),
    };
    let Ok(mut f) = std::fs::File::open(env("HISTFILE").filter(|h| h.is_file()).unwrap_or(file)) else { return vec![] };
    use std::io::{Read, Seek, SeekFrom};
    let len = f.metadata().map_or(0, |m| m.len());
    let mut buf = Vec::new();
    if f.seek(SeekFrom::Start(len.saturating_sub(400_000))).is_err() || f.take(400_000).read_to_end(&mut buf).is_err() {
        return vec![];
    }
    let text = String::from_utf8_lossy(&buf);
    // (Cut into a line, what is left of it isn't a command.)
    let text = if len > 400_000 { text.split_once('\n').map_or("", |t| t.1) } else { &text };
    let mut seen = std::collections::HashSet::new();
    read(text).into_iter().rev().map(|l| clean(&l)).filter(|l| !l.is_empty() && seen.insert(l.clone())).take(3000).collect()
}

/// bash's: a line each, with a "#1700000000" before it when it keeps times.
fn bash_lines(s: &str) -> Vec<String> {
    s.lines().filter(|l| !l.strip_prefix('#').is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))).map(String::from).collect()
}

/// zsh's: ": 1700000000:0;ls", or just "ls"; a backslash at the end goes on to the next line.
fn zsh_lines(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut more = false;
    for l in s.lines() {
        let text = l.strip_prefix(": ").and_then(|r| r.split_once(';')).filter(|(t, _)| t.bytes().all(|b| b.is_ascii_digit() || b == b':')).map_or(l, |t| t.1);
        match out.last_mut().filter(|_| more) {
            Some(last) => *last += &format!("\n{l}"),
            None => out.push(text.to_string()),
        }
        more = l.ends_with('\\');
    }
    out
}

/// fish's: "- cmd: ls" among other lines, with \n for a new line.
fn fish_lines(s: &str) -> Vec<String> {
    s.lines().filter_map(|l| l.strip_prefix("- cmd: ")).map(|l| l.replace("\\n", "\n").replace("\\\\", "\\")).collect()
}

// ---------------------------------------------------------------------------------------------------- the grid

/// The command whose prompt this cell belongs to.
pub fn tag_of(cell: &Cell) -> Option<u64> {
    cell.hyperlink()?.uri().strip_prefix(TAG)?.parse().ok()
}

/// A prompt in the grid: its command's number, its first line, the last line of it that has its tag, and the last line
/// of what was typed there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub n: u64,
    pub top: i32,
    /// The column it begins at: not 0 after output that didn't end its line.
    pub col: usize,
    tagged: i32,
    pub end: i32,
}

/// The tag in line `l`: in its first cell, or with `all`, in any (a prompt after output that didn't end its line).
fn line_tag<T>(term: &Term<T>, l: i32, all: bool) -> Option<(u64, usize)> {
    let row = &term.grid()[Line(l)];
    if !all {
        return tag_of(&row[Column(0)]).map(|n| (n, 0));
    }
    (0..term.grid().columns()).find_map(|c| Some((tag_of(&row[Column(c)])?, c)))
}

/// Whether line `l` is one of a prompt and what was typed at it.
pub fn at_prompt<T>(term: &Term<T>, l: i32) -> bool {
    line_tag(term, l, true).is_some()
}

/// The prompts in lines `from..to`, top first. Only the first cell of each line is looked at, unless `all`.
pub fn prompts<T>(term: &Term<T>, from: i32, to: i32, all: bool) -> Vec<Prompt> {
    let (grid, cols) = (term.grid(), term.grid().columns());
    let wraps = |l: i32| grid[Line(l)][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
    let bottom = grid.screen_lines() as i32;
    let mut out: Vec<Prompt> = Vec::new();
    for l in from..to {
        let Some((n, col)) = line_tag(term, l, all) else { continue };
        let mut end = l;
        while wraps(end) && end + 1 < bottom {
            end += 1;
        }
        match out.last_mut() {
            // The next line of a prompt of two, of a command of several, or of a wrapped one.
            Some(p) if p.n == n && l <= p.end.max(p.tagged) + 1 => (p.tagged, p.end) = (l, end),
            // Drawn again lower down (a resize can leave the old one behind): the last one counts.
            Some(p) if p.n == n => *p = Prompt { n, top: l, col, tagged: l, end },
            _ => out.push(Prompt { n, top: l, col, tagged: l, end }),
        }
    }
    out
}

/// What was typed at `p`: the text after its prompt, to the end of that line.
pub fn typed<T>(term: &Term<T>, p: &Prompt) -> Option<String> {
    let (grid, cols) = (term.grid(), term.grid().columns());
    // The first line of what was typed follows the last tagged cell of the first run of tagged cells.
    let (mut l, mut c) = (p.top, 0);
    while c < cols && tag_of(&grid[Line(l)][Column(c)]) != Some(p.n) {
        c += 1;
    }
    loop {
        while c < cols && tag_of(&grid[Line(l)][Column(c)]) == Some(p.n) {
            c += 1;
        }
        // A prompt as wide as the pane goes on in the next line. Readline writes that line's first character once more by itself,
        // to make the terminal wrap, and that one has no tag.
        if c == cols && l < p.end && grid[Line(l)][Column(cols - 1)].flags.contains(Flags::WRAPLINE) && cols > 1 && tag_of(&grid[Line(l + 1)][Column(1)]) == Some(p.n) {
            (l, c) = (l + 1, 1);
            continue;
        }
        // A prompt of two lines: the typing is on its second.
        let blank = (c..cols).all(|c| grid[Line(l)][Column(c)].c == ' ');
        if blank && l < p.tagged {
            (l, c) = (l + 1, 0);
        } else {
            break;
        }
    }
    let mut s = String::new();
    let full = c == cols;
    loop {
        for col in c..cols {
            let cell = &grid[Line(l)][Column(col)];
            if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                s.push(cell.c);
            }
        }
        // Its other lines have their own prompts (bash's PS2).
        if l >= p.end || !grid[Line(l)][Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
            break;
        }
        (l, c) = (l + 1, 0);
    }
    // A prompt on the right (zsh's RPROMPT, fish's) isn't part of the line: what stands far from it, at the edge, goes.
    let edge = s.trim_end().chars().count() + 2 >= s.chars().count();
    let s = s.trim();
    // When only the end of a prompt goes on in the next line, Readline writes all of that once more, without a tag.
    let s = if full { s.strip_prefix(['❯', '➜', '$', '#', '%', '>']).filter(|r| r.starts_with(' ')).map_or(s, str::trim_start) } else { s };
    let s = s.rfind("        ").filter(|_| edge && l == p.top.max(p.tagged)).map_or(s, |i| s[..i].trim_end());
    let s = clean(s);
    (!s.is_empty()).then(|| if l < p.end && whole(&s) { format!("{s} …") } else { s })
}

// ---------------------------------------------------------------------------------------------------- a click in the command line

/// How far up from the cursor the prompt of what is being typed is looked for.
const TYPED_ROWS: usize = 200;
/// So many blanks before what stands at the right edge make it a prompt on the right (zsh's RPROMPT, fish's).
const RIGHT_GAP: usize = 3;

/// What a shell suggests after what was typed (fish, zsh-autosuggestions) is dim or grey.
fn faint(c: &Cell) -> bool {
    let grey = |r: u8, g: u8, b: u8| {
        let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
        hi <= 0xa8 && hi - lo <= 70
    };
    c.flags.contains(Flags::DIM)
        || match c.fg {
            Color::Named(n) => matches!(n, NamedColor::BrightBlack | NamedColor::DimForeground),
            Color::Indexed(i @ 16..=231) => {
                let level = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
                let i = i - 16;
                grey(level(i / 36), level(i / 6 % 6), level(i % 6))
            }
            Color::Indexed(i) => i == 8 || (232..=248).contains(&i),
            Color::Spec(c) => grey(c.r, c.g, c.b),
        }
}

/// What is being typed at a prompt: the row and column its first character is or will be at, and every place the shell's
/// cursor can stand, in order (the last is after its end). One place to the next is one press of an arrow key.
struct Typing {
    from: (i32, usize),
    stops: Vec<(i32, usize)>,
}

/// Reads what is being typed at prompt `n`, up to the end of the cursor's line. The lines of a command of several that come
/// before the cursor's count with `lines`: only where nothing but what was typed is on them (fish indents them).
fn typing<T>(term: &Term<T>, n: u64, lines: bool) -> Option<Typing> {
    let grid = term.grid();
    let (cols, bottom, cursor) = (grid.columns(), grid.screen_lines() as i32, &grid.cursor);
    let here = (cursor.point.line.0, cursor.point.column.0 + cursor.input_needs_wrap as usize);
    let cell = |(l, c): (i32, usize)| &grid[Line(l)][Column(c)];
    let blank = |at: (i32, usize)| matches!(cell(at).c, ' ' | '\0' | '\t');
    let wraps = |l: i32| cell((l, cols - 1)).flags.contains(Flags::WRAPLINE);
    // It begins after the last cell of the prompt: each line of a command typed at bash's PS2 has its own.
    let top = -(grid.history_size() as i32);
    let (l, c) = (top..=here.0).rev().take(TYPED_ROWS).find_map(|l| Some((l, (0..cols).rev().find(|&c| tag_of(cell((l, c))) == Some(n))?)))?;
    let from = if c + 1 < cols { (l, c + 1) } else { (l + 1, 0) };
    if here < from {
        return None;
    }
    let (mut stops, mut l, mut c) = (Vec::new(), from.0, from.1);
    let end = loop {
        let wrapped = wraps(l) && l + 1 < bottom;
        let mut end = if wrapped { cols } else { (c..cols).rev().find(|&c| !blank((l, c))).map_or(c, |c| c + 1) };
        if l == from.0 && !wrapped && end + 1 >= cols {
            let gap = (c + RIGHT_GAP..=end).rev().find(|&e| (e - RIGHT_GAP..e).all(|c| blank((l, c))));
            end = gap.map_or(end, |e| (c..e).rev().find(|&c| !blank((l, c))).map_or(c, |c| c + 1));
        }
        if l == here.0 {
            end = end.max(here.1);
        }
        stops.extend((c..end.min(cols)).filter(|&c| !cell((l, c)).flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)).map(|c| (l, c)));
        if !wrapped {
            if l >= here.0 {
                break (l, end);
            }
            if lines {
                stops.push((l, end));
            } else {
                // The line before the cursor's is out of reach, and so is what indents this one.
                stops.clear();
                c = (0..cols).find(|&c| !blank((l + 1, c))).unwrap_or(0);
                (l, c) = (l + 1, if l + 1 == here.0 { c.min(here.1) } else { c });
                continue;
            }
        }
        (l, c) = (l + 1, 0);
    };
    // Not what the shell suggests from the cursor on: an arrow at the end of the line would take it.
    let mut end = end;
    while let Some(&s) = stops.last().filter(|&&s| s >= here && faint(cell(s))) {
        end = s;
        stops.pop();
    }
    stops.push(end);
    Some(Typing { from, stops })
}

/// What to send the shell for a click on the cell `to`, at the right half of it with `right`, so that its cursor goes there:
/// arrow keys, or the click itself for a shell that takes it. None when the click isn't in a command being typed, or has
/// nothing to move. Past the end of a line it goes to that end, and on the prompt to the beginning.
pub fn click_keys<T>(term: &Term<T>, log: &Log, to: Point, right: bool) -> Option<Vec<u8>> {
    let n = log.waiting().filter(|_| !term.mode().intersects(TermMode::ALT_SCREEN | TermMode::MOUSE_MODE))?;
    let (grid, cols) = (term.grid(), term.grid().columns());
    let t = typing(term, n, log.own)?;
    let to = (to.line.0, to.column.0.min(cols - 1));
    if log.clicks {
        // Its lines go on under the cursor's, down to the last one with something on it.
        let used = |l: i32| (0..cols).any(|c| !matches!(grid[Line(l)][Column(c)].c, ' ' | '\0'));
        let last = (grid.cursor.point.line.0..grid.screen_lines() as i32).take_while(|&l| l == grid.cursor.point.line.0 || used(l)).last()?;
        if to.0 < t.from.0.max(0) || to.0 > last || (t.stops.len() < 2 && t.from.0 == grid.cursor.point.line.0) {
            return None;
        }
        let next = right && !grid[Line(to.0)][Column(to.1)].flags.contains(Flags::WIDE_CHAR);
        return Some(crate::input::mouse_report(0, to.1 + next as usize, to.0 as usize, crate::input::MouseEnc::Sgr, true));
    }
    let (first, last) = (t.stops[0], t.stops[t.stops.len() - 1]);
    if !(first.0..=last.0).contains(&to.0) {
        return None;
    }
    // The last place at or before a cell: a wide character's second cell is still that character.
    let place = |at: (i32, usize)| t.stops.partition_point(|&s| s <= at).saturating_sub(1);
    let mut there = place(to);
    let stop = t.stops[there];
    let wide = stop.1 < cols && grid[Line(stop.0)][Column(stop.1)].flags.contains(Flags::WIDE_CHAR);
    let past = right && to >= stop && (!wide || to.1 > stop.1);
    if past && there + 1 < t.stops.len() {
        there += 1;
    }
    let cursor = &grid.cursor;
    let here = place((cursor.point.line.0, cursor.point.column.0 + cursor.input_needs_wrap as usize));
    let key = if there < here { egui::Key::ArrowLeft } else { egui::Key::ArrowRight };
    let (press, _) = crate::input::key_to_bytes(key, egui::Modifiers::NONE, term.mode().contains(TermMode::APP_CURSOR))?;
    (there != here).then(|| press.repeat(there.abs_diff(here)))
}

// ---------------------------------------------------------------------------------------------------- folding

/// The lines of the grid that aren't shown, and where the rest are. With nothing folded it changes nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folds {
    /// Runs of hidden lines, `[from, to)`, top first, apart from each other.
    hidden: Vec<(i32, i32)>,
}

impl Folds {
    fn count(&self) -> i32 {
        self.hidden.iter().map(|(a, b)| b - a).sum()
    }

    /// The line shown in place `i`, counting shown lines from the first of the scrollback (`top`).
    fn line_at(&self, i: i32, top: i32) -> i32 {
        let mut l = top + i;
        for &(a, b) in &self.hidden {
            if l >= a {
                l += b - a;
            }
        }
        l
    }

    /// The place among shown lines of line `l` (of the last shown one before it, when it's hidden).
    fn place_of(&self, l: i32, top: i32) -> i32 {
        let before: i32 = self.hidden.iter().map(|&(a, b)| (l.min(b) - a).max(0)).sum();
        let inside = self.hidden.iter().any(|&(a, b)| (a..b).contains(&l));
        l - top - before - inside as i32
    }

    pub fn is_empty(&self) -> bool {
        self.hidden.is_empty()
    }

    pub fn hides(&self, l: i32) -> bool {
        self.hidden.iter().any(|&(a, b)| (a..b).contains(&l))
    }
}

/// What a pane shows this frame: which line of the grid is in each row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// The line in each row, top first. Fewer than the screen's rows when folding leaves nothing to fill them with.
    pub rows: Vec<i32>,
    /// How many shown lines are below the last row, and how many there could be.
    pub offset: i32,
    pub max: i32,
}

impl View {
    pub fn of<T>(term: &Term<T>, folds: &Folds) -> View {
        let (top, screen) = (-(term.grid().history_size() as i32), term.grid().screen_lines() as i32);
        let shown = screen - top - folds.count();
        let bottom = folds.place_of(screen - 1 - term.grid().display_offset() as i32, top);
        let max = (shown - screen).max(0);
        let offset = (shown - 1 - bottom).clamp(0, max);
        let first = (shown - screen - offset).max(0);
        View { rows: (first..(first + screen).min(shown)).map(|i| folds.line_at(i, top)).collect(), offset, max }
    }

    /// The line in row `r` (of the last row, past it).
    pub fn line(&self, r: usize) -> i32 {
        self.rows.get(r).or(self.rows.last()).copied().unwrap_or(0)
    }

    pub fn row_of(&self, l: i32) -> Option<usize> {
        self.rows.binary_search(&l).ok()
    }
}

/// Scrolls so that `want` shown lines are below the last row.
pub fn scroll_to<T: EventListener>(term: &mut Term<T>, folds: &Folds, want: i32) {
    let v = View::of(term, folds);
    let (top, screen) = (-(term.grid().history_size() as i32), term.grid().screen_lines() as i32);
    let shown = screen - top - folds.count();
    let offset = if want <= 0 { 0 } else { screen - 1 - folds.line_at(shown - 1 - want.min(v.max), top) };
    let now = term.grid().display_offset() as i32;
    if offset != now {
        term.scroll_display(Scroll::Delta(offset - now));
    }
}

/// Scrolls by `lines` shown lines, up when positive.
pub fn scroll_by<T: EventListener>(term: &mut Term<T>, folds: &Folds, lines: i32) {
    if folds.hidden.is_empty() {
        term.scroll_display(Scroll::Delta(lines));
    } else {
        let v = View::of(term, folds);
        scroll_to(term, folds, v.offset + lines);
    }
}

/// Scrolls so that line `l` is in row `row`, as near as it goes.
pub fn scroll_line_to<T: EventListener>(term: &mut Term<T>, folds: &Folds, l: i32, row: i32) {
    let (top, screen) = (-(term.grid().history_size() as i32), term.grid().screen_lines() as i32);
    let shown = screen - top - folds.count();
    scroll_to(term, folds, shown - screen - (folds.place_of(l, top) - row));
}

/// Where a pane's commands are in its grid, read again when the grid has changed, and which outputs are folded.
#[derive(Default)]
pub struct Marks {
    prompts: Vec<Prompt>,
    folded: BTreeSet<u64>,
    folds: Folds,
    /// What the grid was when it was read.
    key: Option<(u64, u64, usize, usize, usize, usize)>,
    changed: u64,
}

impl Marks {
    /// Reads the grid if it isn't the one read last: `output` counts what the program has printed, `last` is the newest
    /// prompt's number. With nothing folded, only when `needed`.
    pub fn read<T>(&mut self, term: &Term<T>, output: u64, last: u64, needed: bool) {
        if self.folded.is_empty() && !needed {
            (self.folds, self.key) = (Folds::default(), None);
            return;
        }
        let g = term.grid();
        let key = (output, self.changed, g.history_size(), g.screen_lines(), g.columns(), term.mode().contains(TermMode::ALT_SCREEN) as usize);
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        let (top, bottom) = (-(g.history_size() as i32), g.screen_lines() as i32);
        let mut list = prompts(term, top, bottom, false);
        // A number missing between two: a prompt that began further along its line, or one cleared away.
        let gaps: Vec<(i32, i32)> = list.windows(2).map(|w| (w[0], Some(w[1]))).chain(list.last().map(|&p| (p, None))).filter(|(a, b)| b.map_or(last, |b| b.n - 1) > a.n).map(|(a, b)| (a.end + 1, b.map_or(bottom, |b| b.top))).collect();
        if !gaps.is_empty() {
            for (from, to) in gaps {
                list.extend(prompts(term, from, to, true));
            }
            list.sort_by_key(|p| p.top);
        }
        self.prompts = list;
        let hidden: Vec<(i32, i32)> = self.folded.iter().filter_map(|&n| self.output(term, n)).filter(|(a, b)| a < b).collect();
        self.folds = Folds { hidden };
        self.folds.hidden.sort();
    }

    /// Reads it now, whatever was read before.
    pub fn read_now<T>(&mut self, term: &Term<T>, output: u64, last: u64) {
        self.key = None;
        self.read(term, output, last, true);
    }

    pub fn prompts(&self) -> &[Prompt] {
        &self.prompts
    }

    pub fn folds(&self) -> &Folds {
        &self.folds
    }

    pub fn is_folded(&self, n: u64) -> bool {
        self.folded.contains(&n)
    }

    /// Folds or unfolds a command's output. Read again before the next use.
    pub fn fold(&mut self, n: u64, on: bool) {
        if on { self.folded.insert(n) } else { self.folded.remove(&n) };
        self.changed += 1;
    }

    pub fn unfold_all(&mut self) {
        self.folded.clear();
        self.changed += 1;
    }

    /// The command whose prompt or output line `l` is in.
    pub fn at(&self, l: i32) -> Option<Prompt> {
        self.prompts.iter().rev().find(|p| p.top <= l).copied()
    }

    /// The folded command that hides line `l`.
    pub fn folded_at(&self, l: i32) -> Option<u64> {
        self.folds.hides(l).then(|| self.at(l)).flatten().map(|p| p.n)
    }

    /// The lines of a command's output, `[from, to)`: from under what was typed to the next prompt, or to the last line
    /// with something on it.
    pub fn output<T>(&self, term: &Term<T>, n: u64) -> Option<(i32, i32)> {
        let i = self.prompts.iter().position(|p| p.n == n)?;
        let from = self.prompts[i].end + 1;
        let g = term.grid();
        let mut to = self.prompts.get(i + 1).map_or(g.screen_lines() as i32, |p| p.top);
        let blank = |l: i32| (0..g.columns()).all(|c| matches!(g[Line(l)][Column(c)].c, ' ' | '\0'));
        while to > from && blank(to - 1) {
            to -= 1;
        }
        Some((from, to))
    }

    /// A command's output as text, with what it printed before the next prompt on the same line.
    pub fn output_text<T>(&self, term: &Term<T>, n: u64) -> Option<String> {
        let (from, to) = self.output(term, n)?;
        let next = self.prompts.iter().skip_while(|p| p.n != n).nth(1).filter(|p| p.col > 0 && p.top >= from);
        let mut lines = crate::pane::lines_between(term, from, next.map_or(to, |p| p.top + 1));
        if let (Some(p), Some(last)) = (next, lines.last_mut()) {
            let row = &term.grid()[Line(p.top)];
            let shown = |c: &usize| !row[Column(*c)].flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
            let prompt = (p.col..term.grid().columns()).filter(shown).map(|c| row[Column(c)].c).collect::<String>();
            *last = last.strip_suffix(prompt.trim_end()).unwrap_or(last).to_string();
        }
        // zsh's and fish's marks for output that didn't end its line, and the spaces that took the prompt to the next one.
        let grid = term.grid();
        if next.is_none() && to > from && grid[Line(to - 1)][Column(grid.columns() - 1)].flags.contains(Flags::WRAPLINE) {
            if let Some(last) = lines.last_mut() {
                let s = last.trim_end();
                *last = s.strip_suffix('⏎').or_else(|| s.strip_suffix('%')).unwrap_or(s).to_string();
            }
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

/// "40 ms", "0.4 s", "12 s", "3m 20s", "1h 4m".
pub fn time(d: Duration) -> String {
    match d.as_secs_f32() {
        s if s < 0.1 => format!("{} ms", (s * 1000.0).round().max(1.0)),
        s if s < 9.95 => format!("{s:.1} s"),
        s if s < 60.0 => format!("{s:.0} s"),
        _ => crate::pane::format_secs(d.as_secs()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_put_aside_or_interrupted_has_not_failed() {
        assert!([1, 2, 127, 137, 139, 143].into_iter().all(|c| failure(c) && !suspended(c)));
        assert!([0, 130, 141].into_iter().all(|c| !failure(c) && !suspended(c)));
        assert!((146..=150).all(|c| !failure(c) && suspended(c)));
    }
    use crate::status::tests::Reader;

    const SHELL: u32 = 7;

    /// What S-term's bash script prints round each command, and what the command prints.
    fn run(cmd: &str, out: &str, code: i32) -> String {
        format!("\x1b]133;A;s=7\x07❯ \x1b]133;B\x07{cmd}\r\n\x1b]133;C;s=7\x07{out}\x1b]133;D;{code};s=7\x07")
    }

    fn prompt() -> &'static str {
        "\x1b]133;A;s=7\x07❯ \x1b]133;B\x07"
    }

    fn marks(r: &Reader) -> Marks {
        let mut m = Marks::default();
        m.read_now(&r.term, 0, r.log().last());
        m
    }

    fn text(r: &Reader, (from, to): (i32, i32)) -> String {
        crate::pane::lines_between(&r.term, from, to).join("|")
    }

    #[test]
    fn stopping_or_suspending_is_not_failing() {
        let failed = |code| Command { n: 1, code: Some(code), ..Default::default() }.failed();
        assert_eq!([0, 130, 141, 148, 1, 127, 137].map(failed), [false, false, false, false, true, true, true]);
    }

    #[test]
    fn each_shells_history_is_read() {
        assert_eq!(bash_lines("#1700000000\nls -la\n#not a time\ncargo test"), ["ls -la", "#not a time", "cargo test"]);
        assert_eq!(zsh_lines(": 1700000000:0;ls -la\nplain\n: 1700000001:3;for i in 1; do\\\necho $i; done\n: 1700000002:0;b"), ["ls -la", "plain", "for i in 1; do\\\necho $i; done", "b"]);
        assert_eq!(fish_lines("- cmd: ls -la\n  when: 1700000000\n  paths:\n    - x\n- cmd: echo a\\nb"), ["ls -la", "echo a\nb"]);
        assert!(!whole(&clean("for i in 1; do\necho $i")), "a command of several lines isn't typed again");
    }

    #[test]
    fn marks_say_what_they_are() {
        assert_eq!(parse(b"A"), Some((Mark::Prompt { more: false, clicks: false }, None)));
        assert_eq!(parse(b"A;k=s;s=42"), Some((Mark::Prompt { more: true, clicks: false }, Some(42))));
        assert_eq!(parse(b"A;click_events=1"), Some((Mark::Prompt { more: false, clicks: true }, None)));
        assert_eq!(parse(b"D;130;s=9"), Some((Mark::Ended(Some(130)), Some(9))));
        assert_eq!(parse(b"D"), Some((Mark::Ended(None), None)));
        assert_eq!(parse(b"C;cmdline_url=echo%20%22a%22%0Ab"), Some((Mark::Runs(Some("echo \"a\" …".into())), None)));
        assert_eq!(parse(b"L"), None);
    }

    /// Commands are found in the grid by their prompts, with what was typed, what they printed and how they ended, also
    /// after the lines have scrolled into the history and been wrapped again at another width.
    #[test]
    fn commands_are_found_wherever_the_grid_takes_them() {
        let mut r = Reader::new(20, 6, SHELL);
        r.print(&run("ls", "a.rs\r\nb.rs\r\n", 0));
        r.print(&run("cargo test --workspace --release", "FAILED\r\n", 101));
        r.print(&run("true", "", 0));
        r.print(prompt());
        for cols in [20, 11, 60, 20] {
            r.resize(cols, 6);
            let m = marks(&r);
            let got: Vec<(u64, Option<String>, String)> = m.prompts().iter().map(|p| (p.n, typed(&r.term, p), text(&r, m.output(&r.term, p.n).unwrap()))).collect();
            let want = [(1, Some("ls"), "a.rs|b.rs"), (2, Some("cargo test --workspace --release"), "FAILED"), (3, Some("true"), ""), (4, None, "")];
            assert_eq!(got, want.map(|(n, t, o)| (n, t.map(String::from), o.to_string())), "{cols} columns");
        }
        let log = r.log();
        assert_eq!((log.get(1).unwrap().failed(), log.get(2).unwrap().failed(), log.get(2).unwrap().code), (false, true, Some(101)));
        assert!(log.get(3).unwrap().took().is_some() && !log.get(4).unwrap().running());
    }

    /// The same prompt drawn again (bash after a resize, or Ctrl+L) is the same command; Enter alone, and Ctrl+C at the
    /// prompt, run nothing.
    #[test]
    fn a_prompt_drawn_again_is_the_same_and_enter_alone_runs_nothing() {
        let mut r = Reader::new(40, 8, SHELL);
        r.print(&run("ls", "x\r\n", 0));
        r.print(prompt());
        r.print(&format!("\x1b[H\x1b[2J{}", prompt()));
        assert_eq!(r.log().last(), 2);
        // Enter alone: a new prompt, with the status of the command before.
        r.print(&format!("\r\n\x1b]133;D;1;s=7\x07{}", prompt()));
        let log = r.log();
        assert_eq!((log.last(), log.get(2).unwrap().done(), log.get(2).unwrap().code), (3, false, None));
        assert_eq!(log.latest().map(|c| c.n), None, "its line hasn't been read");
    }

    /// Several lines (bash's PS2) are one command, and a prompt of two lines is one prompt.
    #[test]
    fn a_command_of_several_lines_is_one() {
        let mut r = Reader::new(40, 12, SHELL);
        r.print("\x1b]133;A;s=7\x07❯ \x1b]133;B\x07for i in 1 2; do\r\n\x1b]133;A;k=s;s=7\x07> \x1b]133;B\x07echo $i; done\r\n\x1b]133;C;s=7\x071\r\n2\r\n\x1b]133;D;0;s=7\x07");
        r.print("\x1b]133;A;s=7\x07~/code on main\r\n❯ \x1b]133;B\x07make\r\n\x1b]133;C;s=7\x07built\r\n\x1b]133;D;0;s=7\x07");
        r.print(prompt());
        let m = marks(&r);
        let got: Vec<(Option<String>, String)> = m.prompts().iter().map(|p| (typed(&r.term, p), text(&r, m.output(&r.term, p.n).unwrap()))).collect();
        assert_eq!(got, [(Some("for i in 1 2; do …".to_string()), "1|2".to_string()), (Some("make".into()), "built".into()), (None, "".into())]);
    }

    /// Output that doesn't end its line leaves the prompt in the middle of one; it is still found.
    #[test]
    fn a_prompt_in_the_middle_of_a_line_is_found() {
        let mut r = Reader::new(40, 8, SHELL);
        r.print(&run("printf foo", "foo", 0));
        r.print(&run("ls", "x\r\n", 0));
        r.print(prompt());
        let m = marks(&r);
        assert_eq!(m.prompts().iter().map(|p| (p.n, typed(&r.term, p))).collect::<Vec<_>>(), [(1, Some("printf foo".into())), (2, Some("ls".into())), (3, None)]);
    }

    /// The script fills the line up with spaces before the prompt: a wider window doesn't join the two.
    #[test]
    fn output_without_an_end_of_line_stays_apart_from_the_prompt() {
        let mut r = Reader::new(20, 8, SHELL);
        r.print(&format!("{}printf foo\r\n\x1b]133;C;s=7\x07foo{:20}\r\x1b]133;D;0;s=7\x07{}ls", prompt(), "", prompt()));
        r.resize(50, 8);
        let rows = |r: &Reader| crate::pane::lines_between(&r.term, 0, 4);
        assert_eq!(rows(&r), ["❯ printf foo", "foo", "❯ ls"]);
        // Output that filled its line exactly, too; and what the user types over the edge is still one line.
        r.print(&format!("\r\n\x1b]133;C;s=7\x07{}{:50}\r\x1b]133;D;0;s=7\x07{}{}", "x".repeat(50), "", prompt(), "y".repeat(60)));
        r.resize(80, 8);
        assert_eq!(crate::pane::lines_between(&r.term, 0, 8)[3..], ["x".repeat(50), format!("❯ {}", "y".repeat(60))]);
    }

    /// The marks of a shell started inside the pane's shell are that command's output; a shell that doesn't say who it
    /// is (fish) is taken at its word, unless the pane's own has spoken.
    #[test]
    fn a_nested_shells_marks_are_output() {
        let mut r = Reader::new(40, 10, SHELL);
        r.print("\x1b]133;A;s=7\x07❯ \x1b]133;B\x07bash\r\n\x1b]133;C;s=7\x07");
        r.print("\x1b]133;D;0;s=99\x07\x1b]133;A;s=99\x07❯ \x1b]133;B\x07ls\r\n\x1b]133;C;s=99\x07x\r\n\x1b]133;D;1;s=99\x07\x1b]133;D;1\x07\x1b]133;A\x07");
        let log = r.log();
        assert_eq!((log.last(), log.get(1).unwrap().running()), (1, true));
        drop(log);
        let mut f = Reader::new(40, 10, SHELL);
        f.print("\x1b]133;A\x07> \x1b]133;B\x07ls -l\r\n\x1b]133;C;cmdline_url=ls%20-l\x07x\r\n\x1b]133;D;2\x07\x1b]133;A\x07> ");
        let log = f.log();
        assert_eq!((log.last(), log.get(1).unwrap().text.as_deref(), log.get(1).unwrap().code), (2, Some("ls -l"), Some(2)));
    }

    #[test]
    fn a_prompt_on_the_right_isnt_typed() {
        let mut r = Reader::new(60, 8, SHELL);
        r.print("\x1b]133;A;s=7\x07❯ \x1b]133;B\x07git status\x1b[50Gmain 12:30\r\n\x1b]133;C;s=7\x07x\r\n");
        assert_eq!(typed(&r.term, &marks(&r).prompts()[0]).as_deref(), Some("git status"));
    }

    #[test]
    fn the_rest_of_a_prompt_that_wraps_isnt_typed() {
        // Readline writes the first character of the next line once more, after the prompt's end.
        let mut r = Reader::new(10, 8, SHELL);
        r.print("\x1b]133;A;s=7\x070123456789ab ❯ \x1b]133;B\x07\ra\r\x1b[5Cls -a\r\n\x1b]133;C;s=7\x07x\r\n");
        assert_eq!(typed(&r.term, &marks(&r).prompts()[0]).as_deref(), Some("ls -a"));
        // Of a prompt with only its end there, that end (bash 5.3, at 20 and at 21 columns).
        for (cols, again) in [(20, " ❯ "), (21, "❯ ")] {
            let mut r = Reader::new(cols, 8, SHELL);
            r.print(&format!("\x1b]133;A;s=7\x07{} ❯ \x1b]133;B\x07\r{again}\x1b]133;B\x07ls -a\r\n\x1b]133;C;s=7\x07x\r\n", "x".repeat(20)));
            assert_eq!(typed(&r.term, &marks(&r).prompts()[0]).as_deref(), Some("ls -a"), "{cols}");
        }
    }

    /// Where a click takes the cursor of an unfinished command: the arrow keys it is worth, left when negative.
    fn moved(r: &Reader, line: i32, col: usize) -> i32 {
        let keys = click_keys(&r.term, &r.log(), Point::new(Line(line), Column(col)), false).unwrap_or_default();
        let count = |k: &[u8]| keys.chunks(3).filter(|c| *c == k).count() as i32;
        assert_eq!((count(b"\x1b[C") + count(b"\x1b[D")) as usize * 3, keys.len());
        count(b"\x1b[C") - count(b"\x1b[D")
    }

    #[test]
    fn a_click_moves_the_cursor_in_an_unfinished_command() {
        let mut r = Reader::new(40, 8, SHELL);
        r.print(&run("ls", "a.rs\r\n", 0));
        r.print(&format!("{}git status", prompt()));
        // On a letter the cursor goes before it; on the prompt to the beginning; past the end to the end, where it is.
        assert_eq!([2, 6, 11, 0, 12, 30].map(|c| moved(&r, 2, c)), [-10, -6, -1, -10, 0, 0]);
        // What is above and below isn't the command.
        assert_eq!([(1, 2), (0, 3), (4, 2)].map(|(l, c)| moved(&r, l, c)), [0; 3]);
        // From the middle, both ways.
        r.print("\x1b[6D");
        assert_eq!([2, 6, 9, 30].map(|c| moved(&r, 2, c)), [-4, 0, 3, 6]);
        // At the right half of a letter, for a cursor that stands between two.
        let right = |c| click_keys(&r.term, &r.log(), Point::new(Line(2), Column(c)), true);
        assert_eq!((right(7), right(5), right(30)), (Some(b"\x1b[C\x1b[C".to_vec()), None, Some(b"\x1b[C".repeat(6))));
        // The arrows as the shell asked for them.
        r.print("\x1b[?1h");
        assert_eq!(click_keys(&r.term, &r.log(), Point::new(Line(2), Column(5)), false).as_deref(), Some(&b"\x1bOD"[..]));
        // A command that runs, and a full-screen program, have the pane to themselves.
        r.print("\x1b[?1l\r\n\x1b]133;C;s=7\x07");
        assert_eq!(moved(&r, 2, 5), 0);
    }

    #[test]
    fn a_click_counts_characters_and_follows_wrapped_lines() {
        // A wide character and a letter with an accent of its own are one press each.
        let mut r = Reader::new(40, 8, SHELL);
        r.print(&format!("{}echo 日本 e\u{301}x", prompt()));
        assert_eq!([7, 8, 9, 11, 12, 13].map(|c| moved(&r, 0, c)), [-5, -5, -4, -3, -2, -1]);
        // Twenty columns: "❯ " and 18 letters, then the rest.
        let mut r = Reader::new(20, 8, SHELL);
        r.print(&format!("{}abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG", prompt()));
        assert_eq!([(0, 2), (0, 19), (1, 0), (1, 19), (2, 0), (2, 4), (2, 15)].map(|(l, c)| moved(&r, l, c)), [-43, -26, -25, -6, -5, -1, 0]);
        for cols in [11, 60, 20] {
            r.resize(cols, 8);
        }
        let top = marks(&r).prompts()[0].top;
        assert_eq!((moved(&r, top, 2), moved(&r, top + 1, 0)), (-43, -25), "also wrapped again");
    }

    #[test]
    fn what_the_shell_adds_isnt_typed() {
        // zsh's prompt on the right, a blank from the edge.
        let mut r = Reader::new(40, 8, SHELL);
        r.print(&format!("{}git status\x1b[30Gmain 12:30\x1b[7G", prompt()));
        assert_eq!([20, 32, 2].map(|c| moved(&r, 0, c)), [6, 6, -4]);
        let mut r = Reader::new(40, 8, SHELL);
        r.print(&format!("{}\x1b[30Gmain 12:30\x1b[3G", prompt()));
        assert_eq!(moved(&r, 0, 34), 0, "with nothing typed");
        // What is suggested: an arrow too many would take it.
        for grey in ["90", "2", "38;5;8", "38;5;240", "38;2;85;85;85", "38;2;150;152;150"] {
            let mut r = Reader::new(40, 8, SHELL);
            r.print(&format!("{}git\x1b[{grey}m status --short\x1b[0m\x1b[6G", prompt()));
            assert_eq!([3, 9, 30].map(|c| moved(&r, 0, c)), [-2, 0, 0], "{grey}");
            r.print("\x1b[3G");
            assert_eq!([3, 9, 30].map(|c| moved(&r, 0, c)), [1, 3, 3], "{grey}");
        }
        // What the shell colours isn't grey.
        let mut r = Reader::new(40, 8, SHELL);
        r.print(&format!("{}\x1b[34mgit\x1b[36m status\x1b[0m\x1b[3G", prompt()));
        assert_eq!(moved(&r, 0, 30), 10);
    }

    #[test]
    fn a_click_in_a_command_of_several_lines() {
        // Each line typed at bash's second prompt is finished once the next begins.
        let mut r = Reader::new(40, 8, SHELL);
        r.print(&format!("{}for i in 1 2; do\r\n\x1b]133;A;k=s;s=7\x07> \x1b]133;B\x07echo $i", prompt()));
        assert_eq!([(1, 2), (1, 0), (0, 5)].map(|(l, c)| moved(&r, l, c)), [-7, -7, 0]);
        // Pasted, it is one line to the shell, with a new line in it.
        let mut r = Reader::new(40, 8, SHELL);
        r.print(&format!("{}echo a\r\necho b", prompt()));
        assert_eq!([(1, 5), (1, 0), (0, 8), (0, 7), (0, 2), (0, 30)].map(|(l, c)| moved(&r, l, c)), [-1, -6, -7, -8, -13, -7]);
        // A shell that doesn't say who it is (an old fish) may have indented them: only the cursor's line is sure.
        let mut r = Reader::new(40, 8, SHELL);
        r.print("\x1b]133;A\x07> \x1b]133;B\x07if true\r\n      echo b");
        assert_eq!([(1, 6), (1, 2), (0, 4)].map(|(l, c)| moved(&r, l, c)), [-6, -6, 0]);
    }

    /// fish 4 is told where the click was, and moves its cursor itself.
    #[test]
    fn a_shell_that_takes_clicks_gets_them() {
        let mut r = Reader::new(40, 8, SHELL);
        r.print("\x1b]133;A;click_events=1\x07> \x1b]133;B\x07");
        let click = |r: &Reader, l, c| click_keys(&r.term, &r.log(), Point::new(Line(l), Column(c)), false).map(|k| String::from_utf8(k).unwrap());
        assert_eq!(click(&r, 0, 5), None, "there is nothing to move in");
        r.print("echo abc");
        assert_eq!(click(&r, 0, 7).as_deref(), Some("\x1b[<0;8;1M"));
        assert_eq!((click(&r, 3, 7), click(&r, 7, 0)), (None, None));
    }

    /// Folding a command hides its output and nothing else: the rows show what is above and below it, scrolling goes
    /// over it, and the lines come back when it is unfolded.
    #[test]
    fn a_folded_output_is_hidden_and_scrolled_over() {
        let mut r = Reader::new(20, 5, SHELL);
        r.print(&run("one", "1\r\n", 0));
        r.print(&run("many", &(0..30).map(|i| format!("m{i}\r\n")).collect::<String>(), 0));
        r.print(&run("two", "2\r\n", 0));
        r.print(prompt());
        let shown = |r: &Reader, m: &Marks| View::of(&r.term, m.folds()).rows.iter().map(|&l| text(r, (l, l + 1))).collect::<Vec<_>>().join("|");
        let mut m = marks(&r);
        assert_eq!(shown(&r, &m), "m28|m29|❯ two|2|❯");
        m.fold(2, true);
        m.read(&r.term, 0, 4, false);
        assert_eq!(shown(&r, &m), "1|❯ many|❯ two|2|❯");
        let v = View::of(&r.term, m.folds());
        assert_eq!((v.offset, v.max, v.row_of(v.line(2)), v.row_of(-5)), (0, 1, Some(2), None));
        // One line up is the line above, not one inside the fold; and no further than the top.
        scroll_by(&mut r.term, m.folds(), 1);
        assert_eq!(shown(&r, &m), "❯ one|1|❯ many|❯ two|2");
        scroll_by(&mut r.term, m.folds(), 5);
        assert_eq!((shown(&r, &m).as_str(), View::of(&r.term, m.folds()).offset), ("❯ one|1|❯ many|❯ two|2", 1));
        scroll_by(&mut r.term, m.folds(), -1);
        assert_eq!(shown(&r, &m), "1|❯ many|❯ two|2|❯");
        // Less than a screen left: the rows below stay empty, and nothing scrolls.
        m.fold(1, true);
        m.fold(3, true);
        m.read(&r.term, 0, 4, false);
        assert_eq!(shown(&r, &m), "❯ one|❯ many|❯ two|❯");
        assert_eq!(View::of(&r.term, m.folds()).max, 0);
        m.unfold_all();
        m.read(&r.term, 0, 4, false);
        assert_eq!(shown(&r, &m), "m28|m29|❯ two|2|❯");
    }

    #[test]
    fn a_line_is_scrolled_to_a_row() {
        let mut r = Reader::new(20, 5, SHELL);
        for i in 0..10 {
            r.print(&run(&format!("c{i}"), "x\r\ny\r\n", 0));
        }
        r.print(prompt());
        let m = marks(&r);
        let p = m.prompts()[4];
        scroll_line_to(&mut r.term, m.folds(), p.top, 0);
        assert_eq!(View::of(&r.term, m.folds()).rows[0], p.top);
        scroll_line_to(&mut r.term, m.folds(), p.top, 3);
        assert_eq!(View::of(&r.term, m.folds()).rows[3], p.top);
        assert_eq!(m.at(p.top + 1).map(|p| p.n), Some(5));
    }

    #[test]
    fn times_are_short() {
        let t = |s: f32| time(Duration::from_secs_f32(s));
        assert_eq!([t(0.04), t(2.34), t(9.99), t(59.0), t(200.0), t(3900.0)], ["40 ms", "2.3 s", "10 s", "59 s", "3m 20s", "1h 5m"].map(String::from));
    }

    /// A narrower pane wraps its lines into the blank rows below the prompt first: what was at the top of the screen stays
    /// there, and only what finds no room scrolls. Wide again, everything is where it was, the cursors too.
    #[test]
    fn a_narrower_pane_fills_its_blank_rows_before_it_scrolls() {
        let screen = |r: &Reader| (0..12).map(|l| r.term.grid()[Line(l)].into_iter().map(|c| c.c).collect::<String>()).collect::<Vec<_>>();
        let at = |r: &Reader| (r.term.grid().cursor.point.line.0, r.term.grid().cursor.point.column.0);
        // A history of long lines: what wraps up there takes no blank row from the screen.
        let old = format!("{}\x1b[H\x1b[2J", format!("{}\r\n", "o".repeat(35)).repeat(20));
        // Room for all, just enough, for some of it, and none.
        for (before, n) in [("", 3usize), (old.as_str(), 3), ("", 5), ("", 9), ("", 11)] {
            let lines: Vec<String> = (0..n).map(|i| char::from(b'a' + i as u8).to_string().repeat(35)).collect();
            let mut r = Reader::new(40, 12, SHELL);
            r.print(&format!("{before}{}\r\n{}\x1b7git log --oneline -20", lines.join("\r\n"), prompt()));
            let (first, history) = (screen(&r), r.term.grid().history_size());
            assert_eq!(at(&r), (n as i32, 23));
            for _ in 0..3 {
                r.resize(20, 12);
                let scrolled = (2 * n + 2).saturating_sub(12);
                assert_eq!((r.term.grid().history_size(), at(&r)), (2 * history + scrolled, ((2 * n + 1).min(11) as i32, 3)), "{n} lines");
                let got = crate::pane::lines_between(&r.term, -(scrolled as i32), 12);
                assert_eq!((&got[..n], got[n].as_str(), got.len()), (&lines[..], "❯ git log --oneline -20", n + 1));
                r.resize(40, 12);
                assert_eq!((screen(&r), at(&r), r.term.grid().history_size()), (first.clone(), (n as i32, 23), history), "{n} lines");
            }
            r.print("\x1b8");
            assert_eq!(at(&r), (n as i32, 2), "where the cursor was saved");
        }
    }

    /// Whatever is on the screen and above it, no width loses a letter of it, and the cursor stays by the letter it was at.
    #[test]
    fn no_width_loses_text_or_the_cursor() {
        let mut seed = 7u64;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        let letters = |r: &Reader| {
            let grid = r.term.grid();
            let all = -(grid.history_size() as i32)..grid.screen_lines() as i32;
            all.flat_map(|l| grid[Line(l)].into_iter().map(|c| c.c).collect::<Vec<_>>()).filter(|c| *c != ' ').collect::<String>()
        };
        for round in 0..150 {
            let mut r = Reader::new(20 + next(60), 4 + next(20), SHELL);
            for i in 0..next(40) {
                let c = char::from(b'a' + (i % 26) as u8).to_string();
                r.print(&format!("{}{}\r\n", c.repeat(next(90)), if next(9) == 0 { "漢字" } else { "" }));
                if next(12) == 0 {
                    r.print("\x1b7");
                }
            }
            r.print(&format!("{}@", "-".repeat(next(30))));
            let text = letters(&r);
            for step in 0..12 {
                let (cols, rows) = (12 + next(90), if next(3) == 0 { 4 + next(24) } else { r.term.grid().screen_lines() });
                r.resize(cols, rows);
                let (grid, what) = (r.term.grid(), format!("round {round}, step {step}: {cols} by {rows}"));
                assert_eq!(letters(&r), text, "{what}");
                let at = grid.cursor.point;
                let before = if grid.cursor.input_needs_wrap { grid[at.line][at.column].c } else if at.column.0 > 0 { grid[at.line][at.column - 1].c } else { grid[at.line - 1i32][Column(cols - 1)].c };
                assert_eq!(before, '@', "{what}: the cursor at {at:?}");
                assert!(grid.display_offset() <= grid.history_size() && grid.saved_cursor.point.line < rows as i32, "{what}");
            }
        }
    }
}
