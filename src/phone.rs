//! The panes on a phone. S-viewer's host, which the phone app talks to, connects to a window's control socket (`peers`) and says
//! `phone`; from there both sides send lines of JSON until one hangs up. The phone gets the list of this window's panes as it
//! changes, one pane's screen as styled lines (only those that changed), and older lines when it asks for them. It sends keys and
//! text, answers what an agent asks, and opens new panes. The messages are in PROTOCOL.md in S-viewer's repository.
//!
//! All of it runs on the socket's own threads: a hidden window, or one behind the lock screen, draws no frames. What a window
//! shows of its panes and what it names them comes from the last frame it drew (`Door::tell`).
//!
//! While a phone shows a pane, the pane has the phone's size (`pane::Fit`).

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use serde_json::{json, Value};

use crate::ctl::{self, Handle, Menu};
use crate::input;
use crate::pane::{self, GridSize, Pane, PaneId};
use crate::status::State;

/// The first line of a phone's connection.
pub const HELLO: &str = "phone";
/// The longest line taken.
const MAX_LINE: u64 = 1 << 20;
/// How often the list is looked over for changes.
const LIST_EVERY: Duration = Duration::from_millis(400);
/// Screens sent and not taken yet: on a slow link the next one waits, and then shows how things are by then.
const IN_FLIGHT: u64 = 2;
/// The least time between two screens.
const FRAME: Duration = Duration::from_millis(25);
/// Lines that went by between two screens and are sent with the second. The phone asks for the others when they are looked at.
const BY_THE_WAY: u64 = 200;
/// The most older lines sent at once.
const MAX_BACK: u64 = 400;
/// How long a pane stays the phone's when the connection is lost: a phone that changes networks comes right back.
const HELD_FOR: Duration = Duration::from_secs(60);
/// A pane for the phone is no smaller and no larger than this.
const COLS: std::ops::RangeInclusive<u64> = 20..=300;
const ROWS: std::ops::RangeInclusive<u64> = 4..=200;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held while the window makes a frame, and while a phone changes a pane's size: the painter goes by the size it began with.
pub fn frame() -> MutexGuard<'static, ()> {
    static FRAME: Mutex<()> = Mutex::new(());
    lock(&FRAME)
}

/// Rung when something happened. Who waits says which ring it knows of already.
#[derive(Default)]
pub struct Bell {
    rung: Mutex<u64>,
    cv: Condvar,
}

impl Bell {
    pub fn ring(&self) {
        *lock(&self.rung) += 1;
        self.cv.notify_all();
    }

    fn now(&self) -> u64 {
        *lock(&self.rung)
    }

    /// The number of the last ring, once it isn't `known` or `max` went by.
    fn wait(&self, known: u64, max: Duration) -> u64 {
        *self.cv.wait_timeout_while(lock(&self.rung), max, |n| *n == known).unwrap_or_else(|e| e.into_inner()).0
    }
}

/// What the window calls one of its panes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Named {
    pub name: String,
    /// The user gave it.
    pub given: bool,
    /// Its colour (`theme::agent_hue`).
    pub hue: Option<usize>,
}

/// What a pane is made with (`Pane::spawn`), for one that is opened from the phone.
pub struct Maker {
    pub tx: Sender<(PaneId, Event)>,
    pub ctx: egui::Context,
    pub desk: Arc<crate::status::Desk>,
    pub hold: bool,
}

/// What a window's panes are to a phone.
#[derive(Default)]
pub struct Door {
    pub handles: Mutex<HashMap<PaneId, Handle>>,
    /// The panes in the order of the tabs, as the window's last frame had them, and the folders worth opening one in.
    named: Mutex<(Vec<(PaneId, Named)>, Vec<PathBuf>)>,
    maker: Mutex<Option<Maker>>,
    /// Panes that were opened from the phone and that the window hasn't put in a tab yet.
    made: Mutex<Vec<(PaneId, Pane)>>,
}

impl Door {
    pub fn set_maker(&self, maker: Maker) {
        *lock(&self.maker) = Some(maker);
    }

    pub fn tell(&self, panes: Vec<(PaneId, Named)>, folders: Vec<PathBuf>) {
        *lock(&self.named) = (panes, folders);
    }

    /// The panes the phone opened since the last call.
    pub fn made(&self) -> Vec<(PaneId, Pane)> {
        std::mem::take(&mut lock(&self.made))
    }

    fn handle(&self, id: PaneId) -> Option<Handle> {
        lock(&self.handles).get(&id).cloned()
    }
}

/// `pid:pane`, as in `S_TERM_PANE`: what the host and the phone know a pane by.
fn place(id: PaneId) -> String {
    format!("{}:{id}", std::process::id())
}

fn pane_of(v: &Value) -> Option<PaneId> {
    let (pid, id) = v.as_str()?.split_once(':')?;
    (pid == std::process::id().to_string()).then_some(())?;
    id.parse().ok()
}

/// The way to the host: a line at a time, from any thread. After an error, or when the host doesn't read, nothing more is sent.
struct Out {
    s: Mutex<UnixStream>,
    gone: AtomicBool,
}

impl Out {
    fn send(&self, v: &Value) {
        if self.gone.load(Ordering::Relaxed) {
            return;
        }
        let mut line = v.to_string();
        line.push('\n');
        let s = &mut *lock(&self.s);
        if s.write_all(line.as_bytes()).is_err() {
            self.gone.store(true, Ordering::Relaxed);
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// The pane a phone shows, between the thread that reads what the phone sends and the one that sends the screen.
struct Shown {
    id: PaneId,
    pane: Handle,
    /// Which phone (a number for each pane opened on one).
    who: u64,
    size: Mutex<GridSize>,
    /// The last screen sent and the last taken.
    sent: AtomicU64,
    taken: AtomicU64,
    over: AtomicBool,
    /// Which lines the phone has.
    has: Mutex<Has>,
}

impl Shown {
    /// The user does something on the phone: the pane has the phone's size, also after it was used at the window.
    fn take(&self) {
        let size = *lock(&self.size);
        if self.pane.fit.phone() != Some(self.who) || self.pane.fit.now() != size {
            self.pane.fit.to_phone(self.who, size);
        }
    }

    fn end(&self) {
        self.over.store(true, Ordering::SeqCst);
        self.pane.fit.status.bell.ring();
    }
}

/// Lines are known to the phone by number (`Grid::scrolled`). The numbers hold while nothing but printing moves lines: a change of
/// size, and going to the alternate screen and back, begin a new count (`epoch`), and everything is sent again.
#[derive(Default)]
struct Has {
    epoch: u64,
    key: Option<Key>,
    /// The number of the screen's first line in the last screen sent, and a hash of each line from there on.
    top: u64,
    lines: VecDeque<u64>,
    /// What else the last screen said.
    rest: Value,
}

/// Columns, rows, the alternate screen, and how often the size changed.
type Key = (usize, usize, bool, u64);

fn key_of<T>(term: &Term<T>, changes: u64) -> Key {
    (term.columns(), term.screen_lines(), term.mode().contains(TermMode::ALT_SCREEN), changes)
}

fn next_number() -> u64 {
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

/// One phone's connection. `rest` is what came after the first line already.
pub fn serve(s: UnixStream, rest: Vec<u8>, door: &Arc<Door>, on: impl Fn() -> bool) {
    let _ = s.set_read_timeout(None);
    let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(writer) = s.try_clone() else { return };
    let out = Arc::new(Out { s: Mutex::new(writer), gone: AtomicBool::new(false) });
    if !on() {
        return out.send(&json!({"t": "term", "is": "off"}));
    }
    out.send(&json!({"t": "term", "is": "ready", "v": 1, "s-term": env!("CARGO_PKG_VERSION")}));
    let _ = std::thread::Builder::new().name("s-term-phone-list".into()).spawn({
        let (door, out) = (door.clone(), out.clone());
        move || watch(&door, &out)
    });
    let mut lines = BufReader::new(std::io::Cursor::new(rest).chain(s));
    let mut shown: Option<Arc<Shown>> = None;
    let mut buf = Vec::new();
    let mut looked = Instant::now();
    loop {
        buf.clear();
        match (&mut lines).take(MAX_LINE).read_until(b'\n', &mut buf) {
            Ok(n) if n > 0 && buf.last() == Some(&b'\n') => {}
            _ => break,
        }
        // Turned off meanwhile: that counts at once, not at the next connection.
        if looked.elapsed() > Duration::from_secs(1) {
            looked = Instant::now();
            if !on() {
                out.send(&json!({"t": "term", "is": "off"}));
                break;
            }
        }
        let Ok(m) = serde_json::from_slice::<Value>(&buf) else { continue };
        ask(&m, door, &out, &mut shown);
        if out.gone.load(Ordering::Relaxed) {
            break;
        }
    }
    out.gone.store(true, Ordering::Relaxed);
    let _ = lock(&out.s).shutdown(std::net::Shutdown::Both);
    if let Some(s) = shown {
        s.end();
        std::thread::sleep(HELD_FOR);
        s.pane.fit.from_phone(s.who);
    }
}

/// Does what one message asks.
fn ask(m: &Value, door: &Arc<Door>, out: &Arc<Out>, shown: &mut Option<Arc<Shown>>) {
    let text = |k: &str| m[k].as_str().unwrap_or_default();
    match text("do") {
        "open" => {
            let id = pane_of(&m["pane"]);
            let Some((id, pane)) = id.and_then(|id| Some((id, door.handle(id)?))).filter(|(_, h)| alive(h)) else {
                return out.send(&json!({"t": "term", "is": "gone", "pane": m["pane"]}));
            };
            if let Some(old) = shown.take() {
                old.end();
                if old.id != id {
                    old.pane.fit.from_phone(old.who);
                }
            }
            let new = Arc::new(Shown { id, pane, who: next_number(), size: Mutex::new(size_of(m)), sent: AtomicU64::new(0), taken: AtomicU64::new(0), over: AtomicBool::new(false), has: Mutex::default() });
            new.take();
            new.pane.fit.status.mark_seen();
            let _ = std::thread::Builder::new().name("s-term-phone-screen".into()).spawn({
                let (new, out) = (new.clone(), out.clone());
                move || show(&new, &out)
            });
            *shown = Some(new);
            return;
        }
        "close" => {
            if let Some(old) = shown.take() {
                old.end();
                old.pane.fit.status.mark_seen();
                old.pane.fit.from_phone(old.who);
            }
            return;
        }
        "new" => {
            let res = open_new(door, m["cwd"].as_str().map(PathBuf::from), m["run"].as_str());
            return out.send(&match res {
                Ok(id) => json!({"t": "term", "is": "opened", "pane": place(id)}),
                Err(e) => json!({"t": "term", "is": "error", "msg": e}),
            });
        }
        // An agent's question, from the list or from its screen. (On a thread of its own: it waits for the agent.)
        "answer" => {
            let Some(h) = pane_of(&m["pane"]).and_then(|id| door.handle(id)) else { return };
            let rows = |v: &Value| v.as_array().map(|a| a.iter().filter_map(|r| Some(r.as_str()?.to_string())).collect()).unwrap_or_default();
            let menu = Menu { options: rows(&m["menu"]["options"]), selected: 0, question: rows(&m["menu"]["question"]) };
            let (pick, out) = (m["pick"].as_u64().unwrap_or(u64::MAX) as usize, out.clone());
            let _ = std::thread::Builder::new().name("s-term-phone-answer".into()).spawn(move || {
                if let Err(e) = h.choose(&menu, pick) {
                    out.send(&json!({"t": "term", "is": "error", "msg": e}));
                }
            });
            return;
        }
        _ => {}
    }
    let Some(s) = shown else { return };
    match text("do") {
        "ack" => {
            s.taken.fetch_max(m["n"].as_u64().unwrap_or(0), Ordering::SeqCst);
            s.pane.fit.status.bell.ring();
        }
        "size" => {
            *lock(&s.size) = size_of(m);
            s.take();
        }
        "back" => back(s, m, out),
        "type" => {
            s.take();
            s.pane.write(typed(text("text")));
        }
        "paste" => {
            s.take();
            paste(&s.pane, text("text"));
        }
        "say" => {
            s.take();
            say(&s.pane, text("text"));
        }
        "key" => {
            s.take();
            let mode = *s.pane.fit.term.lock().mode();
            if let Some(b) = key_bytes(text("key"), m["mods"].as_u64().unwrap_or(0) as u8, mode) {
                s.pane.write(b);
            }
        }
        "wheel" => {
            s.take();
            let mode = *s.pane.fit.term.lock().mode();
            s.pane.write(wheel(m["lines"].as_i64().unwrap_or(0) as i32, cell_of(m), mode));
        }
        "tap" => {
            s.take();
            let mode = *s.pane.fit.term.lock().mode();
            if mode.intersects(TermMode::MOUSE_MODE) {
                let (enc, (col, row)) = (input::MouseEnc::of(mode), cell_of(m));
                s.pane.write([input::mouse_report(0, col, row, enc, true), input::mouse_report(0, col, row, enc, false)].concat());
            }
        }
        _ => {}
    }
}

fn size_of(m: &Value) -> GridSize {
    let n = |k: &str, r: std::ops::RangeInclusive<u64>, d: u64| m[k].as_u64().unwrap_or(d).clamp(*r.start(), *r.end()) as usize;
    GridSize { cols: n("cols", COLS, 50), rows: n("rows", ROWS, 30) }
}

fn cell_of(m: &Value) -> (usize, usize) {
    let n = |k: &str| m[k].as_u64().unwrap_or(0).min(1000) as usize;
    (n("col"), n("row"))
}

/// Its shell runs. (A window that isn't drawn closes the panes that ended when it is seen again.)
fn alive(h: &Handle) -> bool {
    std::fs::read_to_string(format!("/proc/{}/stat", h.fit.shell)).is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, r)| !r.trim_start().starts_with(['Z', 'X'])))
}

// ---------------------------------------------------------------------------------------------- what is typed

/// Text as keys give it: a line break is Enter, and no other control character passes (keys have their own message).
fn typed(s: &str) -> Vec<u8> {
    s.replace("\r\n", "\r").replace('\n', "\r").chars().filter(|&c| c == '\r' || c == '\t' || !c.is_control()).collect::<String>().into_bytes()
}

fn paste(h: &Handle, text: &str) {
    let clean: String = text.chars().filter(|&c| matches!(c, '\r' | '\n' | '\t') || !c.is_control()).collect();
    let bracketed = h.fit.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
    h.write(input::paste_bytes(&clean, bracketed));
}

/// A whole line, with its Enter. What has several lines is pasted, where the program takes that, so that they stay one text; and
/// an agent gets even one line that way, whose first character could otherwise be taken for a key.
fn say(h: &Handle, text: &str) {
    let text = text.trim_end_matches(['\r', '\n']);
    let agent = pane::foreground_pgid_of(h.fit.shell).and_then(pane::ai_tool_of).is_some();
    let bracketed = h.fit.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
    // (A command of the agent's own opens a list as it is typed.)
    let command = text.starts_with(['/', '!', '#']) && !text.contains('\n');
    if !text.is_empty() && bracketed && (text.contains('\n') || agent && !command) {
        paste(h, text);
        std::thread::sleep(ctl::BEFORE_ENTER);
        h.write(b"\r".to_vec());
    } else if agent && !text.is_empty() {
        h.write(typed(text));
        std::thread::sleep(ctl::BEFORE_ENTER);
        h.write(b"\r".to_vec());
    } else {
        h.write([typed(text), b"\r".to_vec()].concat());
    }
}

/// What a key sends. `mods`: 1 Shift, 2 Alt, 4 Ctrl. The names are egui's ("ArrowUp", "Escape", "F5"); a letter or a sign is itself.
fn key_bytes(name: &str, mods: u8, mode: TermMode) -> Option<Vec<u8>> {
    let m = egui::Modifiers { shift: mods & 1 != 0, alt: mods & 2 != 0, ctrl: mods & 4 != 0, command: mods & 4 != 0, mac_cmd: false };
    let mut one = name.chars();
    if let (Some(c), None) = (one.next(), one.next()) {
        // A sign egui has no key for, or none on this layout: Alt puts an escape before it, Ctrl its place in ASCII.
        let b = match c {
            _ if !m.ctrl => c.to_string().into_bytes(),
            '@' | ' ' | '`' => vec![0],
            'a'..='z' | 'A'..='Z' | '[' | '\\' | ']' | '^' | '_' => vec![c as u8 & 0x1f],
            '/' | '-' => vec![0x1f],
            '?' => vec![0x7f],
            _ => return None,
        };
        return (!c.is_control()).then(|| if m.alt { [b"\x1b".to_vec(), b].concat() } else { b });
    }
    input::key_to_bytes(egui::Key::from_name(name)?, m, mode.contains(TermMode::APP_CURSOR)).map(|(b, _)| b)
}

/// The wheel, for a program that takes it: `lines` up (or down, below 0) at a cell. As in `app/panes.rs`.
fn wheel(lines: i32, (col, row): (usize, usize), mode: TermMode) -> Vec<u8> {
    let count = lines.unsigned_abs().min(50) as usize;
    if mode.intersects(TermMode::MOUSE_MODE) {
        input::mouse_report(if lines > 0 { 64 } else { 65 }, col, row, input::MouseEnc::of(mode), true).repeat(count)
    } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        let c = if lines > 0 { 'A' } else { 'B' };
        format!("\x1b{}{c}", if mode.contains(TermMode::APP_CURSOR) { 'O' } else { '[' }).repeat(count).into_bytes()
    } else {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------------------------- a new pane

/// Opens a pane in `cwd` (or at home) and types `run` at its first prompt. The window puts it in a tab at its next frame.
fn open_new(door: &Door, cwd: Option<PathBuf>, run: Option<&str>) -> Result<PaneId, String> {
    // (Far from the numbers the window gives, which it counts by itself.)
    static NEXT: AtomicU64 = AtomicU64::new(1 << 32);
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let cwd = cwd.filter(|d| d.is_dir()).or_else(home);
    let config = crate::config::Config::load();
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (ctx, pane) = {
        let maker = lock(&door.maker);
        let m = maker.as_ref().ok_or("That window can't open one.")?;
        let size = GridSize { cols: 50, rows: 30 };
        let p = Pane::spawn(id, m.tx.clone(), m.ctx.clone(), cwd, size, egui::vec2(8.0, 17.0), &config.shell, config.scrollback, m.desk.clone(), m.hold).map_err(|e| format!("The shell didn't start: {e:#}"))?;
        (m.ctx.clone(), p)
    };
    let handle = pane.handle();
    lock(&door.handles).insert(id, handle.clone());
    lock(&door.made).push((id, pane));
    ctx.request_repaint();
    if let Some(run) = run.map(typed).filter(|r| !r.is_empty()) {
        let _ = std::thread::Builder::new().name("s-term-phone-run".into()).spawn(move || {
            let start = Instant::now();
            // (A shell that marks nothing has had time to start by then.)
            while handle.fit.status.log().waiting().is_none() && start.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(30));
            }
            handle.write([run, b"\r".to_vec()].concat());
        });
    }
    Ok(id)
}

// ---------------------------------------------------------------------------------------------- the list

fn watch(door: &Door, out: &Out) {
    let hues = Hues::new();
    let mut last = Value::Null;
    let mut read = HashMap::new();
    while !out.gone.load(Ordering::Relaxed) {
        // What was run is read off the screen, which the window does only while it is drawn.
        let handles: Vec<(PaneId, Handle)> = lock(&door.handles).iter().map(|(id, h)| (*id, h.clone())).collect();
        for (id, h) in handles {
            let rung = h.fit.status.bell.now();
            if read.insert(id, rung) != Some(rung) {
                h.fit.read_commands();
            }
        }
        let now = list(door, &hues);
        if now != last {
            out.send(&now);
            last = now;
        }
        std::thread::sleep(LIST_EVERY);
    }
}

/// The agents' colours on a dark and on a light theme, as the user picked them.
struct Hues(crate::theme::Theme, crate::theme::Theme);

impl Hues {
    fn new() -> Self {
        let c = crate::config::Config::load();
        let theme = |light: bool| crate::theme::preset(crate::theme::known(c.theme_id(light)));
        let either = |t: crate::theme::Theme, light: bool| if crate::theme::is_light(&t) == light { t } else { crate::theme::preset(crate::theme::known(crate::config::Config::default().theme_id(light))) };
        Self(either(theme(false), false), either(theme(true), true))
    }

    fn of(&self, slot: usize) -> Value {
        let hex = |t| { let c = crate::theme::agent_hue(t, slot); format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b()) };
        json!([hex(&self.0), hex(&self.1)])
    }
}

fn unix(t: Instant) -> Option<i64> {
    std::time::SystemTime::now().checked_sub(t.elapsed())?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| (d.as_millis() as i64 + 500) / 1000)
}

fn list(door: &Door, hues: &Hues) -> Value {
    let (named, folders) = lock(&door.named).clone();
    let handles: HashMap<PaneId, Handle> = lock(&door.handles).clone();
    let mut ids: Vec<PaneId> = named.iter().map(|(id, _)| *id).filter(|id| handles.contains_key(id)).collect();
    let mut new: Vec<PaneId> = handles.keys().copied().filter(|id| !ids.contains(id)).collect();
    new.sort_unstable();
    ids.extend(new);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let panes: Vec<Value> = ids.iter().filter_map(|id| {
        let h = handles.get(id).filter(|h| alive(h))?;
        Some(entry(*id, h, named.iter().find(|(n, _)| n == id).map(|(_, n)| n), home.as_deref(), hues))
    }).collect();
    let folders: Vec<Value> = folders.iter().filter(|d| d.is_dir()).map(|d| {
        let at = crate::projects::place_of(d, home.as_deref());
        json!({"dir": d, "name": at.name, "branch": at.branch})
    }).collect();
    json!({"t": "term", "is": "panes", "panes": panes, "folders": folders})
}

/// One pane, as the phone's list has it.
fn entry(id: PaneId, h: &Handle, named: Option<&Named>, home: Option<&Path>, hues: &Hues) -> Value {
    let status = &h.fit.status;
    let title = status.title();
    let front = pane::foreground_pgid_of(h.fit.shell);
    let tool = front.and_then(pane::ai_tool_of);
    let cwd = std::fs::read_link(format!("/proc/{}/cwd", h.fit.shell)).ok();
    let at = cwd.as_deref().map(|d| crate::projects::place_of(d, home));
    let mut v = json!({"pane": place(id)});
    let inside = cwd.as_deref().zip(at.as_ref()).and_then(|(d, at)| d.strip_prefix(&at.root).ok()).map(|d| d.display().to_string()).filter(|d| !d.is_empty());
    let name = match (named, tool) {
        (Some(n), _) if n.given => n.name.clone(),
        (_, Some(t)) => crate::app::agent_name(t, &title),
        // (What the window calls a shell that was an agent when it was last drawn is that agent's.)
        (Some(n), None) if n.hue.is_none() && !n.name.is_empty() => n.name.clone(),
        _ => inside.clone().unwrap_or_else(|| "Shell".into()),
    };
    v["name"] = json!(name);
    if let Some(d) = &cwd {
        v["dir"] = json!(d);
    }
    if let Some(at) = at {
        (v["place"], v["branch"]) = (json!(at.name), json!(at.branch));
        v["root"] = json!(at.root);
    }
    if let Some(inside) = inside {
        v["in"] = json!(inside);
    }
    if let Some(t) = tool {
        v["tool"] = json!(t);
        if let Some(slot) = named.and_then(|n| n.hue) {
            v["hue"] = hues.of(slot);
        }
        let said = status.summary();
        let spins = title.chars().next().is_some_and(|c| ('\u{2800}'..='\u{28FF}').contains(&c));
        let state = said.as_ref().map(|s| s.state).or((t == "claude" && spins && !status.used()).then_some(State::Working));
        v["state"] = json!(state);
        if let Some(s) = said {
            (v["since"], v["unseen"]) = (json!(unix(s.at)), json!(s.unseen));
            let menu = (s.state == State::Blocked).then(|| ctl::on_screen(&h.fit.term.lock())).flatten();
            v["msg"] = json!(menu.as_ref().map(|m| ctl::shown_question(s.msg.as_deref(), m)).filter(|q| !q.is_empty()).or(s.msg));
            if let Some(m) = menu {
                let labels: Vec<String> = m.options.iter().map(|o| ctl::answer_label(o)).collect();
                v["menu"] = json!({"options": m.options, "question": m.question, "labels": labels});
            }
        }
        return v;
    }
    // A shell: what runs in it, or ran last.
    let run = status.log().latest().cloned();
    let runs = front.is_some();
    let program = || front.and_then(|p| std::fs::read(format!("/proc/{p}/cmdline")).ok()).map(|c| crate::app::command_line(&c.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect::<Vec<_>>()));
    let line = run.as_ref().and_then(|c| c.text.clone()).or_else(|| program().filter(|_| runs));
    if let Some(l) = line {
        v["ran"] = json!(l.chars().filter(|c| !c.is_control()).take(200).collect::<String>());
    }
    v["runs"] = json!(runs);
    if let Some(c) = run {
        if let (Some(code), false) = (c.code, runs) {
            v["code"] = json!(code);
        }
        v["since"] = json!(if runs { c.started } else { c.ended }.and_then(unix));
    }
    v
}

// ---------------------------------------------------------------------------------------------- the screen

/// Sends pane `s` as it changes, until it's over.
fn show(s: &Shown, out: &Out) {
    let bell = &s.pane.fit.status.bell;
    let mut rung = 0;
    let mut last = Instant::now() - FRAME;
    loop {
        if s.over.load(Ordering::SeqCst) || out.gone.load(Ordering::Relaxed) {
            return;
        }
        if !alive(&s.pane) {
            return out.send(&json!({"t": "term", "is": "gone", "pane": place(s.id)}));
        }
        if s.sent.load(Ordering::SeqCst) < s.taken.load(Ordering::SeqCst) + IN_FLIGHT {
            // What a program draws in several goes is mostly there a moment after the first.
            std::thread::sleep(FRAME.saturating_sub(last.elapsed()).max(Duration::from_millis(4)));
            if let Some(mut m) = screen(s) {
                last = Instant::now();
                m["n"] = json!(s.sent.fetch_add(1, Ordering::SeqCst) + 1);
                out.send(&m);
            }
        }
        // (Once a second at least, to see that the shell still runs.)
        rung = bell.wait(rung, Duration::from_secs(1));
    }
}

/// What changed since the last screen, or None.
fn screen(s: &Shown) -> Option<Value> {
    let fit = &s.pane.fit;
    let (changes, held) = (fit.changes(), fit.phone() == Some(s.who));
    let mut has = lock(&s.has);
    let term = fit.term.lock();
    let (grid, mode) = (term.grid(), *term.mode());
    let key = key_of(&term, changes);
    let (rows, top) = (key.1 as u64, grid.scrolled());
    let first = top - (grid.history_size() as u64).min(top);
    if has.key != Some(key) || top < has.top {
        *has = Has { epoch: next_number(), key: Some(key), top, ..Default::default() };
    }
    let mut lines = Vec::new();
    let mut kept = VecDeque::with_capacity(key.1);
    let from = has.top.max(first).max(top.saturating_sub(BY_THE_WAY));
    for n in from..top + rows {
        let line = styled(&term, n, top);
        let hash = hash_of(&line);
        if n.checked_sub(has.top).and_then(|i| has.lines.get(i as usize)) != Some(&hash) {
            lines.push(line);
        }
        if n >= top {
            kept.push_back(hash);
        }
    }
    let at = grid.cursor.point;
    let shape = match term.cursor_style().shape {
        CursorShape::Block | CursorShape::HollowBlock => "block",
        CursorShape::Underline => "line",
        _ => "bar",
    };
    let cursor = mode.contains(TermMode::SHOW_CURSOR).then(|| json!([top + at.line.0.max(0) as u64, at.column.0, shape]));
    let rest = json!({
        "t": "term", "is": "screen", "pane": place(s.id), "epoch": has.epoch, "cols": key.0, "rows": key.1, "top": top, "first": first, "cursor": cursor,
        "alt": key.2, "wheel": mode.intersects(TermMode::MOUSE_MODE) || mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL),
        "tap": mode.intersects(TermMode::MOUSE_MODE), "held": held,
    });
    drop(term);
    (has.top, has.lines) = (top, kept);
    if lines.is_empty() && has.rest == rest {
        return None;
    }
    has.rest = rest.clone();
    let mut m = rest;
    // (Lines between the last screen's top and `from` went by unsent: what the phone has of them is old.)
    (m["from"], m["lines"]) = (json!(from), Value::Array(lines));
    Some(m)
}

/// Older lines the phone asks for: `from` up to `to`, of the count it knows.
fn back(s: &Shown, m: &Value, out: &Out) {
    let (epoch, from, to) = (m["epoch"].as_u64(), m["from"].as_u64().unwrap_or(0), m["to"].as_u64().unwrap_or(0));
    let changes = s.pane.fit.changes();
    let has = lock(&s.has);
    let term = s.pane.fit.term.lock();
    // The lines have other numbers by now: a new screen is on its way, and the phone asks again.
    if epoch != Some(has.epoch) || has.key != Some(key_of(&term, changes)) {
        return;
    }
    let top = term.grid().scrolled();
    let first = top - (term.grid().history_size() as u64).min(top);
    let to = to.min(top);
    let from = from.max(first).max(to.saturating_sub(MAX_BACK));
    let lines: Vec<Value> = (from..to).map(|n| styled(&term, n, top)).collect();
    drop(term);
    out.send(&json!({"t": "term", "is": "back", "pane": place(s.id), "epoch": has.epoch, "from": from, "to": to, "first": first, "lines": lines}));
}

fn hash_of(v: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.to_string().hash(&mut h);
    h.finish()
}

/// Line `n` (the screen's first is `top`): `[n, goes on in the next line (0 or 1), run, run…]`. A run is `[text]`, or
/// `[text, colour, ground, style]`, or with the cells it takes at the end, where that isn't one for each character.
/// Colours: -1 is the theme's, 0 to 255 the palette's, and from 1<<24 on 0xRRGGBB. Style: 1 bold, 2 faint, 4 italic, 8 underlined,
/// 16 swapped colours, 32 struck out.
fn styled<T>(term: &Term<T>, n: u64, top: u64) -> Value {
    let grid = term.grid();
    let row = &grid[Line((n as i64 - top as i64) as i32)];
    let cols = grid.columns();
    let wraps = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
    let blank = |c: &Cell| matches!(c.c, ' ' | '\t') && c.zerowidth().is_none_or(|z| z.is_empty()) && look_of(c, term.colors()) == PLAIN;
    let end = (0..cols).rev().find(|&c| !blank(&row[Column(c)])).map_or(0, |c| c + 1);
    let mut line = vec![json!(n), json!(wraps as u8)];
    // The run being made: its text, how it looks, its cells, and whether each of its characters is one cell.
    let mut run: Option<(String, Look, usize, bool)> = None;
    let push = |line: &mut Vec<Value>, run: Option<(String, Look, usize, bool)>| {
        let Some((text, look, cells, even)) = run else { return };
        let mut v = vec![json!(text)];
        if look != PLAIN || !even {
            v.extend([json!(look.0), json!(look.1), json!(look.2)]);
        }
        if !even {
            v.push(json!(cells));
        }
        line.push(Value::Array(v));
    };
    for c in 0..end {
        let cell = &row[Column(c)];
        if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            // (The second cell of a wide character is in its run; one left over where a wide one didn't fit is a blank.)
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
        }
        let look = look_of(cell, term.colors());
        let hidden = cell.flags.contains(Flags::HIDDEN);
        let ch = if hidden || cell.c.is_control() { ' ' } else { cell.c };
        let wide = cell.flags.contains(Flags::WIDE_CHAR);
        // (A cell with a link has a place for these too, mostly empty.)
        let more = cell.zerowidth().filter(|z| !hidden && !z.is_empty());
        if wide || more.is_some() {
            push(&mut line, run.take());
            push(&mut line, Some((std::iter::once(ch).chain(more.into_iter().flatten().copied()).collect(), look, 1 + wide as usize, false)));
            continue;
        }
        match &mut run {
            Some((text, l, cells, _)) if *l == look => {
                text.push(ch);
                *cells += 1;
            }
            _ => {
                push(&mut line, run.take());
                run = Some((ch.to_string(), look, 1, true));
            }
        }
    }
    push(&mut line, run);
    Value::Array(line)
}

/// Colour, ground and style of a cell, as the messages have them.
type Look = (i64, i64, u8);
const PLAIN: Look = (-1, -1, 0);

fn look_of(cell: &Cell, colors: &Colors) -> Look {
    let index = |i: usize| match colors[i] {
        // (A program gave this colour another value.)
        Some(c) => 1 << 24 | (c.r as i64) << 16 | (c.g as i64) << 8 | c.b as i64,
        None => i as i64,
    };
    let color = |c: Color| match c {
        Color::Spec(c) => 1 << 24 | (c.r as i64) << 16 | (c.g as i64) << 8 | c.b as i64,
        Color::Indexed(i) => index(i as usize),
        Color::Named(n) => match n as usize {
            i @ 0..=15 => index(i),
            i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => index(i - NamedColor::DimBlack as usize),
            _ => -1,
        },
    };
    let flags = [(Flags::BOLD, 1), (Flags::DIM, 2), (Flags::ITALIC, 4), (Flags::ALL_UNDERLINES, 8), (Flags::INVERSE, 16), (Flags::STRIKEOUT, 32)];
    let style = flags.iter().filter(|(f, _)| cell.flags.intersects(*f)).map(|(_, b)| b).sum();
    (color(cell.fg), color(cell.bg), style)
}

#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;
