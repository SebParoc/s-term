use std::cell::Cell;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, Notify, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, Notifier};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::CursorShape;
use alacritty_terminal::tty;

use crate::hold::Ring;

pub type PaneId = u64;

/// Forwards terminal events (title changes, child exit, replies...) to the UI thread.
#[derive(Clone)]
pub struct Listener {
    id: PaneId,
    tx: Sender<(PaneId, Event)>,
    ctx: egui::Context,
    status: Arc<crate::status::Shared>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        self.status.bell.ring();
        // Printed again for a window that took the pane over: the bell rang then, and the clipboard has moved on.
        if self.status.replaying() && !matches!(event, Event::Title(_) | Event::ResetTitle) {
            return;
        }
        match &event {
            // Answers to the program's queries (device attributes, cursor position) go straight back from
            // here, the pane's I/O thread, so a window that isn't drawn still answers them.
            Event::PtyWrite(s) if self.status.write(s.as_bytes()) => return,
            // In order with those: a colour query's answer before the DA1 sent after it (see `status::Colors`).
            Event::ColorRequest(i, fmt) => {
                if let Some(c) = self.status.color_answer(*i) {
                    if self.status.write(fmt(c).as_bytes()) {
                        return;
                    }
                }
            }
            Event::TextAreaSizeRequest(fmt) => {
                if let Some(size) = self.status.size() {
                    if self.status.write(fmt(size).as_bytes()) {
                        return;
                    }
                }
            }
            Event::Title(t) => self.status.set_title(t),
            Event::ResetTitle => self.status.set_title("shell"),
            _ => {}
        }
        let _ = self.tx.send((self.id, event));
        self.ctx.request_repaint();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// A mouse button held down on a pane, and who it belongs to (decided when it goes down; see `app/panes.rs`).
#[derive(Clone, Copy, Debug)]
pub enum Press {
    /// Reported to the program, which asked for mouse events: 0, 1 or 2 for the left, middle or right button.
    App { button: u8 },
    /// S-term's own selection, anchored in grid lines where the button went down so scrolling can't move it.
    /// `started` once a drag or the wheel has made the selection.
    Select { anchor: alacritty_terminal::index::Point, side: alacritty_terminal::index::Side, started: bool },
    /// Ctrl+click on a URL or local file path (handled on release without selecting text).
    Link,
}

/// Why an inactive pane or tab is asking for the user's attention.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attention {
    /// Terminal bell (`\x07`) rang.
    Bell,
    /// A long-running command finished and returned to the shell prompt.
    Done { program: String, secs: u64, exit_code: Option<i32> },
    /// An AI coding agent finished working and is ready for input.
    Agent(String),
    /// A program reported (OSC 7501) that it waits for the user, finished or failed: `title` says
    /// which, `msg` is its own line (the question it asks, say), `seq` which report it was.
    Status { title: String, msg: Option<String>, waits: bool, error: bool, seq: u64 },
}

impl Attention {
    pub fn is_error(&self) -> bool {
        matches!(self, Attention::Done { exit_code: Some(c), .. } if *c != 0) || matches!(self, Attention::Status { error: true, .. })
    }

    /// A program waits for the user's answer.
    pub fn waits(&self) -> bool {
        matches!(self, Attention::Status { waits: true, .. })
    }

    pub fn label(&self) -> String {
        match self {
            Attention::Bell => "Bell".into(),
            Attention::Done { program, secs, exit_code: Some(c) } if *c != 0 => {
                format!("{program} failed (exit {c} · {})", format_secs(*secs))
            }
            Attention::Done { program, secs, .. } => {
                if *secs > 0 {
                    format!("{program} finished ({})", format_secs(*secs))
                } else {
                    format!("{program} finished")
                }
            }
            Attention::Agent(msg) => msg.clone(),
            Attention::Status { title, .. } => title.clone(),
        }
    }

    /// What a program's new state asks of the user, if anything: waiting, done or failed.
    /// `program` is what runs in the pane's foreground, as `foreground_of` finds it (None at the shell).
    pub fn from_status(s: &crate::status::Summary, program: Option<(Option<&str>, &str)>) -> Option<Self> {
        use crate::status::{State, Wait};
        let name = speaker(s.app.as_deref(), program);
        let (title, waits, error) = match (s.state, s.wait) {
            (State::Blocked, Some(Wait::Permission)) => (format!("{name} asks for permission"), true, false),
            (State::Blocked, Some(Wait::Question)) => (format!("{name} asks a question"), true, false),
            (State::Blocked, Some(Wait::Auth)) => (format!("{name} needs you to sign in"), true, false),
            (State::Blocked, None) => (format!("{name} waits for you"), true, false),
            (State::Done, _) => (format!("{name} is done"), false, false),
            (State::Error, _) => (format!("{name} stopped with an error"), false, true),
            (State::Working | State::Idle, _) => return None,
        };
        Some(Attention::Status { title, msg: s.msg.clone(), waits, error, seq: s.seq })
    }
}

pub fn format_secs(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

/// Minimum seconds a foreground program must run before its completion raises an attention badge.
const LONG_CMD_SECS: u64 = 5;
/// Minimum milliseconds an AI agent spinner must run before returning to idle raises an attention badge.
const AGENT_WORK_MS: u64 = 1500;
/// Milliseconds of PTY quiet after output before an `agy`/`codex` turn counts as finished.
const AGENT_QUIET_MS: u64 = 1800;

fn window_size(size: GridSize, cell: egui::Vec2) -> WindowSize {
    WindowSize {
        num_lines: size.rows as u16,
        num_cols: size.cols as u16,
        cell_width: cell.x.round() as u16,
        cell_height: cell.y.round() as u16,
    }
}

/// A pane's size. Its window sets it; while a phone shows the pane (`phone.rs`) it is the phone's, and what the window wants
/// waits, so that programs draw for the screen that is looked at.
pub struct Fit {
    pub term: Arc<FairMutex<Term<Listener>>>,
    pub io: EventLoopSender,
    pub status: Arc<crate::status::Shared>,
    pub shell: u32,
    ring: Option<Arc<Mutex<Ring>>>,
    at: Mutex<Sizes>,
}

#[derive(Clone, Copy)]
struct Sizes {
    now: GridSize,
    cell: egui::Vec2,
    /// What the window last asked for.
    window: GridSize,
    /// Which phone has the pane.
    phone: Option<u64>,
    /// How often the size changed: lines are in other rows then.
    changes: u64,
}

impl Fit {
    fn at(&self) -> std::sync::MutexGuard<'_, Sizes> {
        self.at.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn now(&self) -> GridSize {
        self.at().now
    }

    /// The lines of the commands `want`, as far as they are in the grid.
    fn commands(&self, want: &[u64]) -> Vec<(u64, String)> {
        let term = self.term.lock();
        let bottom = term.grid().screen_lines() as i32;
        let from = -(term.grid().history_size() as i32).min(2000);
        // Enter has been printed once the cursor is under the line (the marks are read before the grid takes them).
        let below = term.grid().cursor.point.line.0;
        crate::commands::prompts(&term, from, bottom, false).iter().filter(|p| want.contains(&p.n) && below > p.end).filter_map(|p| Some((p.n, crate::commands::typed(&term, p)?))).collect()
    }

    /// Reads the lines of new commands into the log (`Pane::read_commands`), for a window that draws no frames.
    pub fn read_commands(&self) {
        let want = self.status.log().unread();
        if !want.is_empty() {
            let found = self.commands(&want);
            let mut log = self.status.log();
            found.into_iter().for_each(|(n, text)| log.set_text(n, text));
        }
    }

    pub fn changes(&self) -> u64 {
        self.at().changes
    }

    /// Which phone has the pane, if one has.
    pub fn phone(&self) -> Option<u64> {
        self.at().phone
    }

    fn window_size(&self) -> WindowSize {
        let at = self.at();
        window_size(at.now, at.cell)
    }

    /// The window lays the pane out in `size`.
    fn window(&self, size: GridSize, cell: egui::Vec2) {
        let mut at = self.at();
        at.window = size;
        let size = if at.phone.is_some() { at.now } else { size };
        self.set(&mut at, size, cell);
    }

    /// Phone `who` shows the pane, on a screen of `size`. (Not while the window draws: see `phone::frame`.)
    pub fn to_phone(&self, who: u64, size: GridSize) {
        let _frame = crate::phone::frame();
        let mut at = self.at();
        at.phone = Some(who);
        let cell = at.cell;
        self.set(&mut at, size, cell);
    }

    /// Phone `who` doesn't show it any more: the window has its size back, unless another phone took it meanwhile.
    pub fn from_phone(&self, who: u64) {
        let _frame = crate::phone::frame();
        if self.phone() == Some(who) {
            self.to_window();
        }
    }

    /// The user is at the window again. (Called by the window, or by who holds `phone::frame`.)
    pub fn to_window(&self) {
        let mut at = self.at();
        if at.phone.take().is_some() {
            let (size, cell) = (at.window, at.cell);
            self.set(&mut at, size, cell);
            drop(at);
            // Its phone hears of it, also when the size stays.
            self.status.bell.ring();
        }
    }

    fn set(&self, at: &mut Sizes, size: GridSize, cell: egui::Vec2) {
        if size == at.now && cell == at.cell {
            return;
        }
        let below = if size.cols != at.now.cols { self.rows_below_prompt() } else { None };
        (at.now, at.cell) = (size, cell);
        at.changes += 1;
        self.status.set_size(window_size(size, cell));
        self.term.lock().resize(size);
        if let Some(r) = &self.ring {
            r.lock().unwrap_or_else(|e| e.into_inner()).resized(size.cols, size.rows);
        }
        if let Some((n, rows)) = below {
            self.room_for_prompt(n, rows);
        }
        let _ = self.io.send(Msg::Resize(window_size(size, cell)));
        self.status.bell.ring();
    }

    /// Bash waits at a prompt of one line, wrapped or not: which one, and how many rows under its first the cursor stands.
    fn rows_below_prompt(&self) -> Option<(u64, i32)> {
        let n = self.status.log().waiting()?;
        if foreground_of(self.shell) != ("bash".to_string(), true) {
            return None;
        }
        let term = self.term.lock();
        let (grid, last) = (term.grid(), term.grid().columns() - 1);
        if term.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN) || grid.display_offset() != 0 {
            return None;
        }
        let at = grid.cursor.point.line.0;
        let p = crate::commands::prompts(&term, 0, grid.screen_lines() as i32, false).into_iter().rev().find(|p| p.n == n && p.col == 0)?;
        use alacritty_terminal::index::{Column, Line};
        let wraps = |l: i32| grid[Line(l)][Column(last)].flags.contains(alacritty_terminal::term::cell::Flags::WRAPLINE);
        (at >= p.top && (p.top..at).all(wraps)).then_some((n, at - p.top))
    }

    /// Bash draws prompt `n` again when it hears of a new width, from as many rows above the cursor as there were in the old one
    /// (`rows`): with fewer now it would write over the output above, with more it would leave its beginning there. So the
    /// place is made as bash takes it to be: nothing from the prompt's first row on, and the cursor `rows` under that. On a full
    /// screen what stands above goes up for it, into the scrollback.
    fn room_for_prompt(&self, n: u64, rows: i32) {
        let mut term = self.term.lock();
        let lines = term.grid().screen_lines() as i32;
        let Some(top) = crate::commands::prompts(&term, 0, lines, false).into_iter().rev().find(|p| p.n == n && p.col == 0).map(|p| p.top) else { return };
        if rows >= lines {
            return;
        }
        let up = (top + rows + 1 - lines).max(0);
        let text = format!("\x1b[{};1H\x1b[J\x1b[{lines};1H{}\x1b[{};1H", top + 1, "\n".repeat(up as usize), top - up + rows + 1);
        let mut proc: alacritty_terminal::vte::ansi::Processor = Default::default();
        for &b in text.as_bytes() {
            proc.advance(&mut *term, b);
        }
        if let Some(r) = &self.ring {
            r.lock().unwrap_or_else(|e| e.into_inner()).append(text.as_bytes());
        }
    }
}

/// One terminal session: a shell on a PTY plus its emulator state.
pub struct Pane {
    pub term: Arc<FairMutex<Term<Listener>>>,
    notifier: Notifier,
    pub title: String,
    /// As it was when this frame began (`Fit` has it, and a phone may change it between two).
    pub size: GridSize,
    fit: Arc<Fit>,
    child_pid: u32,
    /// Fractional wheel scroll not yet applied, in lines.
    pub scroll_accum: f32,
    /// Fractional lines not yet scrolled while a selection is dragged past the top or bottom.
    pub edge_scroll: f32,
    pub press: Option<Press>,
    /// The cell the last mouse report to the program was for, so moving within one cell sends nothing.
    pub mouse_cell: Option<(usize, usize)>,
    pub cursor_anim: crate::render::CursorAnim,
    /// `ai_tool`'s last answer and when it was read.
    ai: Cell<(Option<std::time::Instant>, Option<&'static str>)>,
    /// Unseen attention event (bell, finished command, agent ready); cleared when the pane is focused.
    pub attention: Option<Attention>,
    /// Foreground program tracking for "command finished" detection: (name, is_shell, busy_since).
    last_fg: Option<(String, bool)>,
    busy_since: Option<std::time::Instant>,
    /// Pending finished command waiting one extra idle tick so `a && b` chains don't fire early.
    pending_done: Option<(String, u64)>,
    /// Per-pane file where `s-term-prompt.sh` writes the last command's exit code.
    exit_file: Option<PathBuf>,
    /// Claude Code spinner tracking: when the current working turn started.
    agent_working_since: Option<std::time::Instant>,
    /// When the program's run of `working` reports began, for the AI view.
    reported_working_since: Option<std::time::Instant>,
    /// Recent PTY output burst tracking (for `agy` / `codex` turn completion).
    out_burst_start: Option<std::time::Instant>,
    out_last: Option<std::time::Instant>,
    out_events: u32,
    /// Last time a desktop notification was sent for this pane (rate limit).
    pub last_notified: Option<std::time::Instant>,
    /// What the programs in this pane report about themselves (OSC 7501), read on its I/O thread.
    pub status: Arc<crate::status::Shared>,
    /// The status report `poll_activity` last looked at.
    status_seq: u64,
    /// Where the commands run here are in the grid, and which outputs are folded.
    pub marks: crate::commands::Marks,
    /// How often the program has printed, and what of the log and the output `read_commands` last looked at.
    pub output: u64,
    /// How often something was typed here (`typed`).
    used: std::cell::Cell<u32>,
    /// It was opened with the text of a pane that was closed: work goes on here.
    seeded: std::cell::Cell<bool>,
    /// The last line entered at a prompt, by the prompt's number.
    entered: std::cell::RefCell<Option<(u64, String)>>,
    commands_read: (u64, u64),
    /// The command line of the program that runs here, or ran last, as `poll_activity` saw it (empty: none yet). What a
    /// shell that doesn't mark its commands is named by.
    pub ran: Vec<String>,
    /// What it printed, for a window after this one (`hold.rs`), a second handle on its terminal for this window's holder,
    /// taken by `held`, and what its programs know it by (`S_TERM_PANE`).
    ring: Option<Arc<Mutex<Ring>>>,
    master: Option<OwnedFd>,
    place: String,
}

/// What a pane is made around.
struct Core {
    id: PaneId,
    size: GridSize,
    cell: egui::Vec2,
    shell: u32,
    exit_file: Option<PathBuf>,
    status: Arc<crate::status::Shared>,
    ring: Option<Arc<Mutex<Ring>>>,
    master: Option<OwnedFd>,
    place: String,
}

impl Pane {
    // One caller (`STerm::spawn_pane`), which has each of these at hand: a struct for them would only move them.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        id: PaneId,
        tx: Sender<(PaneId, Event)>,
        ctx: egui::Context,
        cwd: Option<PathBuf>,
        size: GridSize,
        cell: egui::Vec2,
        shell: &str,
        scrollback: usize,
        desk: Arc<crate::status::Desk>,
        hold: bool,
    ) -> anyhow::Result<Self> {
        let mut opts = tty::Options { working_directory: cwd, ..Default::default() };
        // Started so that it reads S-term's prompt and marks after the user's own files (OSC 133).
        if let Some(start) = crate::shell::start(shell) {
            opts.shell = Some(tty::Shell::new(start.program, start.args));
            opts.env.extend(start.env);
        }
        opts.env.insert("TERM".into(), "xterm-256color".into());
        opts.env.insert("COLORTERM".into(), "truecolor".into());
        opts.env.insert("TERM_PROGRAM".into(), "s-term".into());
        // Where `s-term send` and `s-term read` run from (see `ctl.rs`).
        let place = format!("{}:{id}", std::process::id());
        opts.env.insert("S_TERM_PANE".into(), place.clone());
        let exit_file = exit_file_path(id);
        if let Some(p) = &exit_file {
            opts.env.insert("S_TERM_EXIT_FILE".into(), p.to_string_lossy().into_owned());
        }

        let pty = tty::new(&opts, window_size(size, cell), id)?;
        let child_pid = pty.child().id();

        // Programs report their state through this pane's PTY, read on its I/O thread.
        let status = crate::status::Shared::new(ctx.clone(), id, desk);
        status.set_shell(child_pid);
        status.set_size(window_size(size, cell));
        let ring = hold.then(Ring::new).and_then(|r| r.inspect_err(|e| eprintln!("s-term: a pane can't outlive the window: {e}")).ok()).map(|mut r| {
            r.resized(size.cols, size.rows);
            Arc::new(Mutex::new(r))
        });
        let master = ring.as_ref().and_then(|_| pty.file().try_clone().ok()).map(OwnedFd::from);
        let pty = crate::status::ScanPty::new(pty, status.clone(), ring.clone())?;
        let core = Core { id, size, cell, shell: child_pid, exit_file, status, ring, master, place };
        Self::over(core, pty, tx, ctx, scrollback, false)
    }

    /// Takes over a pane of a window that is gone, with all it printed; its programs never notice.
    pub fn take(id: PaneId, tx: Sender<(PaneId, Event)>, ctx: egui::Context, held: crate::hold::Held, cell: egui::Vec2, scrollback: usize, desk: Arc<crate::status::Desk>) -> anyhow::Result<Self> {
        let crate::hold::Held { info, master, ring } = held;
        let size = GridSize { cols: 80, rows: 24 };
        let status = crate::status::Shared::new(ctx.clone(), id, desk);
        status.set_shell(info.shell);
        status.set_size(window_size(size, cell));
        let ring = Arc::new(Mutex::new(ring));
        let second = master.try_clone()?;
        let pty = crate::status::ScanPty::taken(master, info.shell, status.clone(), ring.clone())?;
        let core = Core { id, size, cell, shell: info.shell, exit_file: info.exit_file, status, ring: Some(ring), master: Some(second), place: info.place };
        Self::over(core, pty, tx, ctx, scrollback, true)
    }

    /// The pane over its terminal, whose I/O thread starts here. `again`: what it printed for an earlier window comes first.
    fn over(core: Core, mut pty: crate::status::ScanPty, tx: Sender<(PaneId, Event)>, ctx: egui::Context, scrollback: usize, again: bool) -> anyhow::Result<Self> {
        let Core { id, mut size, cell, shell: child_pid, exit_file, status, ring, master, place } = core;
        let listener = Listener { id, tx, ctx, status: status.clone() };
        let mut term = Term::new(Config {
                scrolling_history: scrollback,
                // Shown in "Auto" cursor mode when the program doesn't ask for a shape.
                default_cursor_style: alacritty_terminal::vte::ansi::CursorStyle { shape: CursorShape::Beam, blinking: false },
                ..Config::default()
            }, &size, listener.clone());
        if again {
            pty.replay(&mut term);
            size = GridSize { cols: term.columns(), rows: term.screen_lines() };
            // Only its end was kept: the screen may lack what was drawn before. A size of its own for a moment, until the
            // layout gives it the right one, has a full-screen program draw it all.
            let cut = ring.as_ref().is_some_and(|r| r.lock().unwrap_or_else(|e| e.into_inner()).cut());
            if cut && size.rows > 2 {
                size.rows -= 1;
                term.resize(size);
                pty.on_resize(window_size(size, cell));
            }
        }
        let term = Arc::new(FairMutex::new(term));
        // (What its agent said last was heard in the window before.)
        let status_seq = if again { status.summary().map_or(0, |s| s.seq) } else { 0 };

        let event_loop = EventLoop::new(term.clone(), listener, pty, false, false)?;
        let notifier = Notifier(event_loop.channel());
        status.set_reply(event_loop.channel());
        event_loop.spawn();
        let at = Sizes { now: size, cell, window: size, phone: None, changes: 0 };
        let fit = Arc::new(Fit { term: term.clone(), io: notifier.0.clone(), status: status.clone(), shell: child_pid, ring: ring.clone(), at: Mutex::new(at) });

        Ok(Self {
            term,
            notifier,
            title: "shell".into(),
            size,
            fit,
            child_pid,
            scroll_accum: 0.0,
            edge_scroll: 0.0,
            press: None,
            mouse_cell: None,
            cursor_anim: Default::default(),
            ai: Cell::new((None, None)),
            attention: None,
            last_fg: None,
            busy_since: None,
            pending_done: None,
            exit_file,
            agent_working_since: None,
            reported_working_since: None,
            out_burst_start: None,
            out_last: None,
            out_events: 0,
            last_notified: None,
            status,
            status_seq,
            marks: Default::default(),
            output: 0,
            // (One that was taken over is in use: it offers nothing to start.)
            used: std::cell::Cell::new(again as u32),
            seeded: Default::default(),
            commands_read: (0, 0),
            entered: Default::default(),
            ran: Vec::new(),
            ring,
            master,
            place,
        })
    }

    /// Hands the pane to this window's holder, which keeps its terminal open when the window goes.
    pub fn held(&mut self, holder: &crate::hold::Holder) -> bool {
        let (Some(master), Some(ring)) = (self.master.take(), &self.ring) else { return false };
        let info = crate::hold::PaneInfo { shell: self.child_pid, place: self.place.clone(), exit_file: self.exit_file.clone() };
        let ring = ring.lock().unwrap_or_else(|e| e.into_inner()).fd();
        holder.add(&info, master.as_raw_fd(), ring)
    }

    /// What its programs know it by (`S_TERM_PANE`), from the window that opened it.
    pub fn place(&self) -> &str {
        &self.place
    }

    pub fn write(&self, bytes: Vec<u8>) {
        self.used.set(self.used.get() + 1);
        if let Some(end) = bytes.iter().position(|&b| b == b'\r') {
            self.note_entered(&bytes[..end]);
        }
        self.notifier.notify(bytes);
    }

    /// Enter goes to a prompt: what stands there, with `more` typed at the end, is the command's line in case its output pushes
    /// the prompt out of the scrollback before `read_commands` sees it.
    fn note_entered(&self, more: &[u8]) {
        let Some(n) = self.status.log().waiting() else { return };
        let term = self.term.lock();
        let bottom = term.grid().screen_lines() as i32;
        let there = crate::commands::prompts(&term, 0, bottom, false).iter().rev().find(|p| p.n == n).and_then(|p| crate::commands::typed(&term, p));
        let line = format!("{}{}", there.unwrap_or_default(), String::from_utf8_lossy(more));
        let line = line.trim();
        if !line.is_empty() && !line.contains(char::is_control) {
            self.entered.replace(Some((n, line.to_string())));
        }
    }

    /// Writes what the program asked the terminal for, which nobody typed.
    pub fn answer(&self, bytes: Vec<u8>) {
        self.notifier.notify(bytes);
    }

    /// How often something was typed here: it tells whether something was since.
    pub fn typed(&self) -> u32 {
        self.used.get()
    }

    /// It has the text of the closed pane it was reopened from.
    pub fn reopened(&self) -> bool {
        self.seeded.get()
    }

    /// Nothing was ever typed here, and the shell waits at its first prompt.
    pub fn untouched(&self) -> bool {
        self.used.get() == 0 && self.status.log().last() <= 1 && self.term.lock().grid().history_size() == 0 && self.at_empty_prompt()
    }

    /// Tells the program it got or lost the keyboard (CSI I / CSI O), if it asked to know (mode 1004).
    pub fn focus_changed(&self, focused: bool) {
        if self.term.lock().mode().contains(alacritty_terminal::term::TermMode::FOCUS_IN_OUT) {
            self.answer(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
        }
    }

    /// What the control socket's threads need to read this pane and type into it.
    pub fn handle(&self) -> crate::ctl::Handle {
        crate::ctl::Handle::new(self.fit.clone())
    }

    pub fn window_size(&self) -> WindowSize {
        self.fit.window_size()
    }

    #[cfg(test)]
    pub fn fit_for_tests(&self) -> &Fit {
        &self.fit
    }

    /// It is open on a phone, and has its size.
    pub fn on_phone(&self) -> bool {
        self.fit.phone().is_some()
    }

    /// The user is at this window again.
    pub fn off_phone(&mut self) {
        self.fit.to_window();
        self.size = self.fit.now();
    }

    /// A frame begins: a phone may have changed the size since the last one.
    pub fn new_frame(&mut self) {
        self.size = self.fit.now();
    }

    pub fn resize(&mut self, size: GridSize, cell: egui::Vec2) {
        self.fit.window(size, cell);
        self.size = self.fit.now();
    }

    pub fn shell_pid(&self) -> u32 {
        self.child_pid
    }

    /// Current working directory of the shell (used so new splits/tabs open in the same place).
    pub fn cwd(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.child_pid)).ok()
    }

    /// The program in the foreground of this pane: its name, and whether it is the shell itself
    /// (i.e. the pane is idle at a prompt).
    pub fn foreground(&self) -> (String, bool) {
        foreground_of(self.child_pid)
    }

    /// The AI coding CLI in the foreground of this pane: `claude`, `codex` or `agy`. Tabs, pane headers
    /// and the status meter ask every frame, so /proc is read at most every 500 ms.
    pub fn ai_tool(&self) -> Option<&'static str> {
        let (at, tool) = self.ai.get();
        if at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(500)) {
            return tool;
        }
        let tool = self.foreground_pgid().and_then(ai_tool_of);
        self.ai.set((Some(std::time::Instant::now()), tool));
        tool
    }

    /// Records PTY output (`TermEvent::Wakeup`) for agent turn-completion detection.
    pub fn note_output(&mut self) {
        self.output += 1;
        let now = std::time::Instant::now();
        let fresh = self.out_last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(AGENT_QUIET_MS + 500));
        if fresh {
            self.out_burst_start = Some(now);
            self.out_events = 1;
        } else {
            self.out_events = self.out_events.saturating_add(1);
        }
        self.out_last = Some(now);
    }

    /// Checks whether a long-running command or AI agent turn just finished in this pane.
    /// Called every ~500 ms on every open pane.
    pub fn poll_activity(&mut self) -> Option<Attention> {
        let mut out = None;
        let (fg_name, is_shell) = self.foreground();
        if let Some(cmd) = self.foreground_pgid().and_then(|g| std::fs::read(format!("/proc/{g}/cmdline")).ok()) {
            let argv: Vec<String> = cmd.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
            if !argv.is_empty() {
                self.ran = argv;
            }
        }
        let now = std::time::Instant::now();
        if let Some((prev_name, prev_shell)) = &self.last_fg {
            if !*prev_shell && is_shell {
                if let Some(secs) = self.busy_since.map(|t| t.elapsed().as_secs()).filter(|&s| s >= LONG_CMD_SECS) {
                    let name = if prev_name.is_empty() { "Command".into() } else { prev_name.clone() };
                    // Wait one extra idle tick so `a && b` chains don't fire between steps.
                    self.pending_done = Some((name, secs));
                }
                self.busy_since = None;
            } else if *prev_shell && !is_shell {
                // Another command started right away (e.g. second half of `a && b`): keep original timer.
                if let Some((_, secs)) = self.pending_done.take() {
                    self.busy_since = Some(now - std::time::Duration::from_secs(secs));
                } else {
                    self.busy_since = Some(now);
                }
            } else if is_shell {
                if let Some((program, secs)) = self.pending_done.take() {
                    let exit_code = self.read_exit_code();
                    out = Some(Attention::Done { program, secs, exit_code });
                }
            } else if prev_name != &fg_name {
                self.busy_since.get_or_insert(now);
            }
        } else if !is_shell {
            self.busy_since = Some(now);
        }
        self.last_fg = Some((fg_name, is_shell));

        if is_shell {
            // For shells that don't mark their prompt (OSC 133): the program that reported is gone.
            self.status.program_ended();
        }
        if let Some(s) = self.status.summary() {
            if s.seq != self.status_seq {
                self.status_seq = s.seq;
                let (name, shell) = self.foreground();
                let program = (!shell).then(|| (self.ai_tool(), name.as_str()));
                if let Some(a) = Attention::from_status(&s, program) {
                    out = Some(a);
                }
            }
        }

        // A program that reports its state is taken at its word; the guesses below are for the others.
        let guess = if self.status.used() { None } else { self.ai_tool() };
        match guess {
            // Claude Code prefixes its title with a Braille spinner while working and "✳ " when ready.
            Some("claude") => {
                let first = self.title.chars().next();
                let spinning = first.is_some_and(|c| ('\u{2800}'..='\u{28FF}').contains(&c));
                if spinning {
                    self.agent_working_since.get_or_insert(now);
                } else if let Some(since) = self.agent_working_since.take() {
                    if first == Some('✳') && since.elapsed() >= std::time::Duration::from_millis(AGENT_WORK_MS) {
                        out = Some(Attention::Agent("Claude Code is ready".into()));
                    }
                }
            }
            // Antigravity (`agy`) and Codex don't swap a title spinner, so detect an active output
            // burst followed by quiet at their prompt.
            Some(tool @ ("agy" | "codex")) => {
                self.agent_working_since = None;
                if let (Some(start), Some(last)) = (self.out_burst_start, self.out_last) {
                    if last.elapsed() >= std::time::Duration::from_millis(AGENT_QUIET_MS) {
                        self.out_burst_start = None;
                        self.out_last = None;
                        let evs = std::mem::take(&mut self.out_events);
                        if evs >= 3 || last.saturating_duration_since(start) >= std::time::Duration::from_millis(800) {
                            let name = if tool == "agy" { "Antigravity" } else { "Codex" };
                            out = Some(Attention::Agent(format!("{name} is ready")));
                        }
                    }
                }
            }
            _ => {
                self.agent_working_since = None;
                self.out_burst_start = None;
                self.out_last = None;
                self.out_events = 0;
            }
        }
        out
    }

    /// What the program in this pane is doing, for the tab and the AI view: what it reports (OSC 7501) or,
    /// for Claude Code before it does, its title's spinner. Done and error count only until the user has
    /// seen the pane.
    pub fn agent_state(&self) -> Option<crate::status::State> {
        use crate::status::State;
        if let Some(s) = self.status.summary() {
            return match s.state {
                State::Done | State::Error if !s.unseen => None,
                State::Idle => None,
                st => Some(st),
            };
        }
        let spinner = self.title.chars().next().is_some_and(|c| ('\u{2800}'..='\u{28FF}').contains(&c));
        (!self.status.used() && spinner && self.ai_tool() == Some("claude")).then_some(State::Working)
    }

    /// Since when the program has been in the state it reports, for the AI view; for Claude Code before it
    /// reports, since its title's spinner began. Working keeps the start of the turn while the program says
    /// what it's doing (each new line is a new report with its own time); a new question starts a new wait.
    pub fn agent_since(&mut self) -> Option<std::time::Instant> {
        use crate::status::State;
        let Some(s) = self.status.summary() else {
            self.reported_working_since = None;
            return self.agent_working_since;
        };
        let start = match self.reported_working_since {
            Some(t) if s.state == State::Working => t,
            _ => s.at,
        };
        self.reported_working_since = (s.state == State::Working).then_some(start);
        Some(start)
    }

    /// The process group in the foreground of the terminal when it isn't the shell's own: the
    /// program running in this pane (its group leader's pid).
    pub fn foreground_pgid(&self) -> Option<u32> {
        foreground_pgid_of(self.child_pid)
    }

    /// The shell is in the foreground and nothing is typed at its prompt: the text before the
    /// cursor ends in a prompt character (❯ $ # % >) and nothing follows the cursor.
    /// A heuristic (there is no prompt marker to go by); when unsure it says no.
    pub fn at_empty_prompt(&self) -> bool {
        use alacritty_terminal::index::Column;
        if !self.foreground().1 {
            return false;
        }
        let term = self.term.lock();
        let grid = term.grid();
        let cur = grid.cursor.point;
        let row = &grid[cur.line];
        let cols = grid.columns();
        let text = |a: usize, b: usize| (a..b).map(|c| row[Column(c)].c).collect::<String>();
        let col = cur.column.0.min(cols);
        let before = text(0, col);
        let after = text(col, cols);
        after.trim().is_empty() && before.trim_end().ends_with(['❯', '$', '#', '%', '>'])
    }

    /// The last `max_lines` lines of the pane (scrollback included), as plain text with trailing
    /// blank lines removed.
    pub fn text_tail(&self, max_lines: usize) -> String {
        text_tail_of(&self.term.lock(), max_lines)
    }

    /// Feeds saved scrollback lines into the terminal grid, in the colours they had, with a subtle separator, without touching
    /// the PTY. Used when reopening closed panes from History.
    pub fn seed_scrollback(&self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.seeded.set(true);
        let mut term = self.term.lock();
        let mut proc: alacritty_terminal::vte::ansi::Processor = Default::default();
        let text = format!("{}\x1b[0;2m─── restored from history ───\x1b[0m\r\n", text.lines().flat_map(|l| [l, "\r\n"]).collect::<String>());
        for &b in text.as_bytes() {
            proc.advance(&mut *term, b);
        }
        if let Some(r) = &self.ring {
            r.lock().unwrap_or_else(|e| e.into_inner()).append(text.as_bytes());
        }
    }

    /// Forgets what scrolled away, also for a window that takes the pane over.
    pub fn clear_scrollback(&self) {
        let mut term = self.term.lock();
        term.grid_mut().clear_history();
        if let Some(r) = &self.ring {
            r.lock().unwrap_or_else(|e| e.into_inner()).append(b"\x1b[3J");
        }
    }

    /// Reads the last command's exit code recorded by `s-term-prompt.sh` (or zsh/fish), if present.
    pub fn read_exit_code(&self) -> Option<i32> {
        let p = self.exit_file.as_ref()?;
        std::fs::read_to_string(p).ok()?.trim().parse::<i32>().ok()
    }

    /// Reads the lines of the commands that began since the last call off the grid, into the log.
    pub fn read_commands(&mut self) {
        let want = {
            let log = self.status.log();
            if self.commands_read == (log.changes, self.output) {
                return;
            }
            self.commands_read = (log.changes, self.output);
            log.unread()
        };
        if want.is_empty() {
            return;
        }
        let mut found = self.fit.commands(&want);
        // Its prompt is gone from the grid: the line as it was when Enter was pressed.
        if let Some((n, line)) = self.entered.borrow().as_ref().filter(|(n, _)| want.contains(n) && found.iter().all(|f| f.0 != *n)) {
            let term = self.term.lock();
            let (from, bottom) = (-(term.grid().history_size() as i32), term.grid().screen_lines() as i32);
            if term.grid().history_size() > 2000 && !crate::commands::prompts(&term, from.max(-4000), bottom, false).iter().any(|p| p.n == *n) {
                found.push((*n, line.clone()));
            }
        }
        let mut log = self.status.log();
        for (n, text) in found {
            log.set_text(n, text);
        }
    }

    /// Finds the pane's commands in its grid, as it is now.
    pub fn read_marks(&mut self) {
        let last = self.status.log().last();
        self.marks.read_now(&self.term.lock(), self.output, last);
    }

    /// Scrolls by `lines` of what is shown (folded outputs aren't), up when positive.
    pub fn scroll(&mut self, lines: i32) {
        let last = self.status.log().last();
        let mut term = self.term.lock();
        self.marks.read(&term, self.output, last, false);
        crate::commands::scroll_by(&mut term, self.marks.folds(), lines);
    }

    /// Folds the output of command `n`, or shows it again; the command stays in its row when it can.
    pub fn fold(&mut self, n: u64, on: bool) {
        self.read_marks();
        let last = self.status.log().last();
        let mut term = self.term.lock();
        let Some(top) = self.marks.prompts().iter().find(|p| p.n == n).map(|p| p.top) else { return };
        let row = crate::commands::View::of(&term, self.marks.folds()).row_of(top).unwrap_or(0);
        self.marks.fold(n, on);
        self.marks.read_now(&term, self.output, last);
        crate::commands::scroll_line_to(&mut term, self.marks.folds(), top, row as i32);
    }

    /// Folds every finished command's output, or shows all of it again.
    pub fn fold_all(&mut self, on: bool) {
        self.read_marks();
        if on {
            let done: Vec<u64> = { let log = self.status.log(); self.marks.prompts().iter().map(|p| p.n).filter(|&n| log.get(n).is_some_and(|c| c.done())).collect() };
            done.into_iter().for_each(|n| self.marks.fold(n, true));
        } else {
            self.marks.unfold_all();
        }
        self.read_marks();
        self.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom);
    }

    /// Scrolls to command `n`.
    pub fn show_command(&mut self, n: u64) {
        self.read_marks();
        let mut term = self.term.lock();
        if let Some(p) = self.marks.prompts().iter().find(|p| p.n == n) {
            crate::commands::scroll_line_to(&mut term, self.marks.folds(), p.top, 0);
        }
    }

    /// The output of command `n` as plain text.
    pub fn command_output(&mut self, n: u64) -> Option<String> {
        self.read_marks();
        let term = self.term.lock();
        self.marks.output_text(&term, n)
    }

    /// The lines of the pane's prompts, oldest first: by the shell's marks, or by how they look without any.
    pub fn prompt_lines(&mut self) -> Vec<i32> {
        self.read_marks();
        if self.marks.prompts().is_empty() { self.prompts_by_look() } else { self.marks.prompts().iter().map(|p| p.top).collect() }
    }

    /// Grid line numbers (`-history..screen`) that look like shell prompts, ordered oldest to newest.
    fn prompts_by_look(&self) -> Vec<i32> {
        use alacritty_terminal::index::{Column, Line};
        use alacritty_terminal::term::cell::Flags;
        let term = self.term.lock();
        let grid = term.grid();
        let history = grid.history_size() as i32;
        let screen = grid.screen_lines() as i32;
        let cols = grid.columns();
        let mut out = Vec::new();
        for l in -history..screen {
            if l > -history && grid[Line(l - 1)][Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
                continue;
            }
            let row = &grid[Line(l)];
            let mut s = String::with_capacity(cols.min(120));
            for c in 0..cols.min(120) {
                let cell = &row[Column(c)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                s.push(cell.c);
            }
            if is_prompt_line(s.trim_end()) {
                out.push(l);
            }
        }
        out
    }

    /// Extracts the plain text output of the most recent completed command (between the last two
    /// shell prompts), or `None` if fewer than two prompts exist.
    pub fn last_command_output(&mut self) -> Option<String> {
        self.read_marks();
        if let Some(n) = {
            let log = self.status.log();
            self.marks.prompts().iter().rev().map(|p| p.n).find(|&n| log.get(n).is_some_and(|c| c.started.is_some() || c.done()))
        } {
            return self.command_output(n);
        }
        let prompts = self.prompt_lines();
        if prompts.len() < 2 {
            return None;
        }
        let start = prompts[prompts.len() - 2] + 1;
        let end = prompts[prompts.len() - 1];
        if start >= end {
            return None;
        }
        let lines = lines_between(&self.term.lock(), start, end);
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

/// `Pane::text_tail` of a terminal.
pub fn text_tail_of<T>(term: &Term<T>, max_lines: usize) -> String {
    let lines = lines_from(term, -(term.grid().history_size() as i32));
    let tail: Vec<String> = lines[lines.len().saturating_sub(max_lines)..].iter().map(|l| last_chars(l, TAIL_LINE)).collect();
    last_chars(&tail.join("\n"), TAIL_TOTAL)
}

/// The most of one line, and of all of them, that `text_tail_of` gives: the assistant sends it with each
/// step of a conversation, and a program can print a line of megabytes.
const TAIL_LINE: usize = 2_000;
const TAIL_TOTAL: usize = 32_000;

/// The end of `s`, at most `max` characters, starting with "…" when cut.
fn last_chars(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    std::iter::once('…').chain(s.chars().skip(n + 1 - max)).collect()
}

/// The longest title a program can give its pane. Titles go into tab labels, the window title, the
/// sessions and History files, other windows (`peers`) and each message to the assistant.
pub const MAX_TITLE: usize = 256;

/// A title a program set (OSC 0/2), as S-term keeps it: no control characters, at most `MAX_TITLE`.
pub fn title_from(t: String) -> String {
    if t.len() <= MAX_TITLE && !t.chars().any(char::is_control) {
        return t;
    }
    t.chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect()
}

/// A terminal's lines from grid line `from` (0 is the top of the screen, below 0 is scrollback) to the
/// bottom, as plain text: wrapped lines joined, trailing blank lines removed.
pub fn lines_from<T>(term: &Term<T>, from: i32) -> Vec<String> {
    lines_between(term, from, term.grid().screen_lines() as i32)
}

/// Grid lines `from..to` as plain text: wrapped lines joined, trailing blank lines removed. The end of
/// a row is trimmed only where a line really ends: a row that wraps keeps its last spaces, which are
/// part of the line ("aaaa bbbb cccc" wrapped after "bbbb " must not come back as "aaaa bbbbcccc").
pub fn lines_between<T>(term: &Term<T>, from: i32, to: i32) -> Vec<String> {
    lines_in(term, from, to, false)
}

/// `lines_from` with the colours and styles as the escape codes that print them; each row stands by itself.
pub fn styled_lines_from<T>(term: &Term<T>, from: i32) -> Vec<String> {
    lines_in(term, from, term.grid().screen_lines() as i32, true)
}

/// What turns a cell's colours and style on, after a reset: "31;1", or nothing for plain text.
fn sgr(cell: &alacritty_terminal::term::cell::Cell) -> String {
    use alacritty_terminal::term::cell::Flags;
    use alacritty_terminal::vte::ansi::{Color, NamedColor};
    let mut codes: Vec<String> = [(Flags::BOLD, "1"), (Flags::DIM, "2"), (Flags::ITALIC, "3"), (Flags::UNDERLINE, "4"), (Flags::INVERSE, "7"), (Flags::HIDDEN, "8"), (Flags::STRIKEOUT, "9")]
        .iter()
        .filter(|(f, _)| cell.flags.contains(*f))
        .map(|(_, code)| code.to_string())
        .collect();
    for (color, plain, base) in [(cell.fg, NamedColor::Foreground, 30), (cell.bg, NamedColor::Background, 40)] {
        match color {
            Color::Named(n) if n == plain => {}
            Color::Named(n) => match n as usize {
                i @ 0..=7 => codes.push((base + i).to_string()),
                i @ 8..=15 => codes.push((base + 60 + i - 8).to_string()),
                _ => {}
            },
            Color::Indexed(i) => codes.push(format!("{};5;{i}", base + 8)),
            Color::Spec(c) => codes.push(format!("{};2;{};{};{}", base + 8, c.r, c.g, c.b)),
        }
    }
    codes.join(";")
}

fn lines_in<T>(term: &Term<T>, from: i32, to: i32, styled: bool) -> Vec<String> {
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::term::cell::Flags;
    let grid = term.grid();
    let cols = grid.columns();
    let mut lines: Vec<String> = Vec::new();
    for l in from..to {
        let row = &grid[Line(l)];
        let wrapped = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        let end = if wrapped { cols } else { (0..cols).rev().find(|&c| !row[Column(c)].c.is_whitespace()).map_or(0, |c| c + 1) };
        let mut s = String::with_capacity(end);
        let mut on = String::new();
        let mut c = 0;
        while c < end {
            let cell = &row[Column(c)];
            c += 1;
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            if styled {
                let now = sgr(cell);
                if now != on {
                    s.push_str(&if now.is_empty() { "\x1b[0m".to_string() } else { format!("\x1b[0;{now}m") });
                    on = now;
                }
            }
            s.push(cell.c);
            if let Some(zw) = cell.zerowidth() {
                s.extend(zw);
            }
            // (A tab is in the first of the cells it went over: the blanks after it are the tab's.)
            while cell.c == '\t' && c < end && c % 8 != 0 && row[Column(c)].c == ' ' {
                c += 1;
            }
        }
        if !on.is_empty() {
            s.push_str("\x1b[0m");
        }
        match lines.last_mut() {
            Some(prev) if prev.ends_with('\u{0}') => {
                prev.pop();
                prev.push_str(&s);
            }
            _ => lines.push(s),
        }
        if wrapped {
            if let Some(last) = lines.last_mut() {
                last.push('\u{0}');
            }
        }
    }
    for l in &mut lines {
        if l.ends_with('\u{0}') {
            l.pop();
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

/// `Pane::foreground_pgid` of the shell `shell_pid`.
/// The name of the program in the foreground of the shell `shell_pid` (from `/proc`), and whether that is
/// the shell itself.
pub fn foreground_of(shell_pid: u32) -> (String, bool) {
    let comm = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|s| s.trim_end().to_string()).unwrap_or_default();
    match foreground_pgid_of(shell_pid) {
        Some(pg) => {
            let name = comm(pg);
            if name.is_empty() {
                (comm(shell_pid), true)
            } else {
                (name, false)
            }
        }
        None => (comm(shell_pid), true),
    }
}

/// Who a status report speaks for, as notifications and the toast name it. A program names itself
/// (`app=`), and any program can claim to be Claude Code: so the agent S-term finds in the foreground wins,
/// and another program's claim comes with its real name ("Claude Code (cat) asks for permission").
/// `program` is (the agent found, the foreground program's name), None while the shell is in front.
pub fn speaker(app: Option<&str>, program: Option<(Option<&str>, &str)>) -> String {
    let pretty = |n: &str| match n {
        "claude" | "claude-code" => "Claude Code".to_string(),
        "agy" | "antigravity" => "Antigravity".to_string(),
        "codex" => "Codex".to_string(),
        n => n.to_string(),
    };
    match (app, program) {
        (_, Some((Some(agent), _))) => pretty(agent),
        (Some(app), Some((None, prog))) if !prog.is_empty() && prog != app => format!("{} ({prog})", pretty(app)),
        (Some(app), _) => pretty(app),
        (None, Some((None, prog))) if !prog.is_empty() => prog.to_string(),
        (None, _) => "The program".to_string(),
    }
}

pub fn foreground_pgid_of(shell_pid: u32) -> Option<u32> {
    // /proc/<pid>/stat: "pid (comm) state ppid pgrp session tty_nr tpgid ..."; comm may contain spaces.
    let tpgid = std::fs::read_to_string(format!("/proc/{shell_pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(')').map(|(_, rest)| rest.to_string()))
        .and_then(|rest| rest.split_whitespace().nth(5).and_then(|t| t.parse::<i64>().ok()))?;
    (tpgid > 0 && tpgid as u32 != shell_pid).then_some(tpgid as u32)
}

fn exit_file_path(id: PaneId) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from)?;
    let dir = base.join("s-term/exits");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(format!("{}-{id}", std::process::id())))
}

/// Heuristic for recognizing a shell prompt line in scrollback (S-term's `❯`, or `user@host:dir$ `).
fn is_prompt_line(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("❯") || t.contains(" ❯") {
        return true;
    }
    // Standard bash/zsh `user@host:path$ ` or `user@host:path# `
    if let Some((left, _)) = t.split_once("$ ").or_else(|| t.split_once("# ")) {
        if left.contains('@') && left.contains(':') && !left.contains(' ') {
            return true;
        }
    }
    false
}

impl Drop for Pane {
    fn drop(&mut self) {
        // The window is falling: what runs here outlives it (`hold.rs`), so nothing may hang it up on the way down.
        if std::thread::panicking() {
            // (Without its channel the I/O thread would fall too, and hang the shell up.)
            std::mem::forget(self.notifier.0.clone());
            return;
        }
        // Stops the IO thread; dropping the PTY there hangs up the shell.
        let _ = self.notifier.0.send(Msg::Shutdown);
        if let Some(p) = &self.exit_file {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Which AI coding CLI process `pid` is: by its name, or for a script runner (an npm install runs
/// `node …/@anthropic-ai/claude-code/cli.js` or `node …/@openai/codex/bin/codex.js`) by its script.
pub fn ai_tool_of(pid: u32) -> Option<&'static str> {
    const TOOLS: [&str; 3] = ["claude", "codex", "agy"];
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let comm = comm.trim_end();
    if let Some(t) = TOOLS.iter().find(|t| **t == comm) {
        return Some(t);
    }
    if !matches!(comm, "node" | "bun" | "deno") {
        return None;
    }
    let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    cmd.split(|b| *b == 0).skip(1).take(3).find_map(|a| {
        let a = String::from_utf8_lossy(a).to_ascii_lowercase();
        if a.contains("claude-code") || a.ends_with("/claude") {
            Some("claude")
        } else if a.contains("@openai/codex") || a.ends_with("/codex") || a.ends_with("/codex.js") {
            Some("codex")
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    fn term(cols: usize, rows: usize, input: &str) -> Term<VoidListener> {
        struct Dims(usize, usize);
        impl Dimensions for Dims {
            fn total_lines(&self) -> usize { self.1 }
            fn screen_lines(&self) -> usize { self.1 }
            fn columns(&self) -> usize { self.0 }
        }
        let mut term = Term::new(Config::default(), &Dims(cols, rows), VoidListener);
        let mut proc: Processor = Processor::new();
        for &b in input.as_bytes() {
            proc.advance(&mut term, b);
        }
        term
    }

    /// A panic on the window's thread drops the panes on its way out: what runs in them must not notice.
    #[test]
    fn a_falling_window_hangs_nobody_up() {
        // (One that prints, so its I/O thread wakes up all the time.)
        let sh = std::env::temp_dir().join(format!("s-term-falling-{}.sh", std::process::id()));
        std::fs::write(&sh, "for i in $(seq 300); do echo $i; sleep 0.05; done\n").unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let p = Pane::spawn(77_002, tx, egui::Context::default(), None, GridSize { cols: 40, rows: 5 }, egui::vec2(8.0, 16.0), &format!("sh {}", sh.display()), 100, Default::default(), false).unwrap();
        let pid = p.child_pid;
        std::thread::sleep(std::time::Duration::from_millis(200));
        let fell = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _p = p;
            panic!("(as a test)");
        }));
        assert!(fell.is_err());
        std::thread::sleep(std::time::Duration::from_millis(300));
        let there = std::path::Path::new(&format!("/proc/{pid}/exe")).exists();
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        let _ = std::fs::remove_file(&sh);
        assert!(there);
    }

    /// A real bash with S-term's prompt script in a real PTY: what ran, how it ended, its output, and folding it.
    #[test]
    fn a_shells_commands_are_read_back() {
        let dir = std::env::temp_dir().join(format!("s-term-commands-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rc = dir.join("rc");
        std::fs::write(&rc, format!("PS1='$ '\nTERM_PROGRAM=s-term\nHISTFILE=\nsource {}/scripts/s-term-prompt.sh\n", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let shell = format!("bash --noprofile --rcfile {} -i", rc.display());
        let mut p = Pane::spawn(77_001, tx, egui::Context::default(), Some(dir.clone()), GridSize { cols: 60, rows: 12 }, egui::vec2(8.0, 16.0), &shell, 1000, Default::default(), false).unwrap();
        let wait = |p: &mut Pane, what: &str, ok: &dyn Fn(&mut Pane) -> bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !ok(p) {
                assert!(std::time::Instant::now() < until, "no {what}: {:?}", p.status.log().latest());
                std::thread::sleep(std::time::Duration::from_millis(15));
                p.output += 1;
                p.read_commands();
            }
        };
        wait(&mut p, "prompt", &|p| p.status.log().last() == 1 && p.at_empty_prompt());
        for (i, line) in ["seq 1 30", "ls /no/such/file", "printf 'a\\nb'"].iter().enumerate() {
            p.write(format!("{line}\r").into_bytes());
            wait(&mut p, line, &|p| { let l = p.status.log(); l.get(i as u64 + 1).is_some_and(|c| c.done() && c.text.is_some()) && l.last() == i as u64 + 2 });
        }
        wait(&mut p, "next prompt", &|p| p.at_empty_prompt());
        let said: Vec<(String, Option<i32>, bool)> = (1..=3).map(|n| { let l = p.status.log(); let c = l.get(n).unwrap(); (c.text.clone().unwrap(), c.code, c.failed()) }).collect();
        assert_eq!(said, [("seq 1 30".into(), Some(0), false), ("ls /no/such/file".into(), Some(2), true), ("printf 'a\\nb'".into(), Some(0), false)]);
        assert_eq!(p.command_output(1).unwrap().lines().count(), 30);
        assert!(p.command_output(2).unwrap().contains("No such file"));
        assert_eq!(p.command_output(3).as_deref(), Some("a\nb"), "what it printed before the prompt on the same line is there too");
        assert_eq!(p.last_command_output(), p.command_output(3));
        // Folded, the thirty lines take no room: everything fits on the screen.
        p.fold(1, true);
        let hist = crate::commands::View::of(&p.term.lock(), p.marks.folds()).max;
        assert_eq!(hist, 0);
        assert_eq!(p.command_output(1).unwrap().lines().count(), 30, "it can still be copied");
        p.fold_all(false);
        assert!(crate::commands::View::of(&p.term.lock(), p.marks.folds()).max > 0);
        drop(p);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrapped_prompt_survives_a_change_of_width() {
        // A real bash, whose prompt takes one row at first, then three, then one.
        let dir = std::env::temp_dir().join(format!("s-term-width-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rc = dir.join("rc");
        std::fs::write(&rc, format!("PS1='{}❯ '\n. '{}/scripts/s-term-prompt.sh'\n", "x".repeat(50), env!("CARGO_MANIFEST_DIR"))).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let size = |cols| GridSize { cols, rows: 14 };
        let mut p = Pane::spawn(77_003, tx, egui::Context::default(), Some(dir.clone()), size(90), egui::vec2(8.0, 16.0), &format!("bash --noprofile --rcfile {} -i", rc.display()), 1000, Default::default(), false).unwrap();
        // What stands on the screen: how many prompts, and whether the output above them is whole.
        let seen = |p: &Pane| { let t = text_tail_of(&p.term.lock(), 14); (t.matches('❯').count(), t.lines().any(|l| l.trim() == "one") && t.lines().any(|l| l.trim() == "two"), t.trim_end().ends_with("ls -a")) };
        let wait = |p: &mut Pane, ok: &dyn Fn(&Pane) -> bool| (0..1000).any(|_| ok(p) || { std::thread::sleep(std::time::Duration::from_millis(10)); p.output += 1; p.read_commands(); false });
        assert!(wait(&mut p, &|p| p.status.log().last() == 1 && p.at_empty_prompt()));
        p.write(b"printf 'one\\ntwo\\n'\r".to_vec());
        assert!(wait(&mut p, &|p| p.status.log().last() == 2 && p.at_empty_prompt()));
        p.write(b"ls -a".to_vec());
        assert!(wait(&mut p, &|p| seen(p) == (2, true, true)), "{:?}", seen(&p));
        for cols in [22, 90, 30, 26, 70] {
            p.resize(size(cols), egui::vec2(8.0, 16.0));
            // (Bash needs a moment to draw it again; then it stays so.)
            std::thread::sleep(std::time::Duration::from_millis(120));
            assert!(wait(&mut p, &|p| seen(p) == (2, true, true)), "{cols} wide: {:?}\n{}", seen(&p), text_tail_of(&p.term.lock(), 14));
        }
        drop(p);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_line_on_a_full_screen_takes_no_output_with_it_when_the_pane_gets_wider() {
        let dir = std::env::temp_dir().join(format!("s-term-full-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rc = dir.join("rc");
        std::fs::write(&rc, format!("PS1='❯ '\n. '{}/scripts/s-term-prompt.sh'\n", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let size = |cols| GridSize { cols, rows: 14 };
        let mut p = Pane::spawn(77_004, tx, egui::Context::default(), Some(dir.clone()), size(22), egui::vec2(8.0, 16.0), &format!("bash --noprofile --rcfile {} -i", rc.display()), 1000, Default::default(), false).unwrap();
        let wait = |p: &mut Pane, ok: &dyn Fn(&Pane) -> bool| (0..1000).any(|_| ok(p) || { std::thread::sleep(std::time::Duration::from_millis(10)); p.output += 1; p.read_commands(); false });
        assert!(wait(&mut p, &|p| p.status.log().last() == 1 && p.at_empty_prompt()));
        p.write(b"seq 101 130\r".to_vec());
        assert!(wait(&mut p, &|p| p.status.log().last() == 2 && p.at_empty_prompt()));
        let long = format!("echo {}", "y".repeat(45));
        p.write(long.clone().into_bytes());
        // Every line that was printed, once, and what is typed, once and whole.
        let whole = |p: &Pane| {
            let t = text_tail_of(&p.term.lock(), 200);
            let typed: String = t.rsplit('❯').next().unwrap_or_default().split_whitespace().collect();
            (101..=130).all(|n| t.lines().filter(|l| l.trim() == n.to_string()).count() == 1) && typed == long.replace(' ', "")
        };
        assert!(wait(&mut p, &whole));
        for cols in [90, 24, 60, 22, 90] {
            p.resize(size(cols), egui::vec2(8.0, 16.0));
            std::thread::sleep(std::time::Duration::from_millis(120));
            assert!(wait(&mut p, &whole), "{cols} wide:\n{}", text_tail_of(&p.term.lock(), 40));
        }
        drop(p);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn focus_reports_reach_only_a_program_that_asked() {
        // Real programs in real PTYs: one turns focus reporting (DECSET 1004) on, the other doesn't; each saves the
        // first six bytes it reads.
        let dir = std::env::temp_dir().join(format!("s-term-focus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let pane = |id: PaneId, asks: bool| {
            let (sh, out) = (dir.join(format!("{id}.sh")), dir.join(format!("{id}.out")));
            let on = if asks { "printf '\\033[?1004h'\n" } else { "" };
            std::fs::write(&sh, format!("stty raw -echo\n{on}printf ready\nexec dd bs=1 count=6 of='{}' 2>/dev/null\n", out.display())).unwrap();
            let p = Pane::spawn(id, tx.clone(), egui::Context::default(), None, GridSize { cols: 40, rows: 5 }, egui::vec2(8.0, 16.0), &format!("sh {}", sh.display()), 100, Default::default(), false).unwrap();
            (p, out)
        };
        let ((asks, asks_out), (quiet, quiet_out)) = (pane(1, true), pane(2, false));
        let ready = |p: &Pane| (0..500).any(|_| text_tail_of(&*p.term.lock(), 5).contains("ready") || { std::thread::sleep(std::time::Duration::from_millis(10)); false });
        assert!(ready(&asks) && ready(&quiet), "the programs didn't start");
        for p in [&asks, &quiet] {
            p.focus_changed(true);
            p.focus_changed(false);
            p.write(b"zzzzzz".to_vec());
        }
        let read = |out: &std::path::Path| {
            (0..500).find_map(|_| std::fs::read(out).ok().filter(|b| b.len() == 6).or_else(|| { std::thread::sleep(std::time::Duration::from_millis(10)); None })).unwrap_or_default()
        };
        assert_eq!(String::from_utf8_lossy(&read(&asks_out)), "\x1b[I\x1b[O", "CSI I on focus in, CSI O on focus out");
        assert_eq!(String::from_utf8_lossy(&read(&quiet_out)), "zzzzzz", "nothing for a program that didn't ask");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_colour_query_is_answered_before_the_da1_that_follows_it() {
        // A program asks for the background colour, then sends DA1 to know when to stop waiting (as programs that
        // pick a light or dark look do), and saves what comes back. No UI runs here, as in a hidden window.
        let dir = std::env::temp_dir().join(format!("s-term-fence-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (sh, out) = (dir.join("fence.sh"), dir.join("fence.out"));
        let theme = crate::theme::Theme::preset(&crate::config::Config::default().theme);
        let bg = theme.bg;
        let answer = format!("\x1b]11;rgb:{0:02x}{0:02x}/{1:02x}{1:02x}/{2:02x}{2:02x}\x07\x1b[?6c", bg.r, bg.g, bg.b);
        std::fs::write(&sh, format!("stty raw -echo\nprintf '\\033]11;?\\007\\033[c'\nexec dd bs=1 count={} of='{}' 2>/dev/null\n", answer.len(), out.display())).unwrap();
        let desk: Arc<crate::status::Desk> = Default::default();
        desk.set_theme(&theme);
        let (tx, _rx) = std::sync::mpsc::channel();
        let _p = Pane::spawn(1, tx, egui::Context::default(), None, GridSize { cols: 40, rows: 5 }, egui::vec2(8.0, 16.0), &format!("sh {}", sh.display()), 100, desk, false).unwrap();
        let got = (0..300).find_map(|_| std::fs::read(&out).ok().filter(|b| b.len() == answer.len()).or_else(|| { std::thread::sleep(std::time::Duration::from_millis(10)); None }));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.map(|b| String::from_utf8_lossy(&b).into_owned()), Some(answer));
    }

    #[test]
    fn wrapped_lines_keep_the_space_at_the_wrap() {
        // 10 columns: "aaaa bbbb " fills the first row exactly, so the space before "cccc" ends it.
        let t = term(10, 4, "aaaa bbbb cccc\r\nnext   \r\n");
        assert_eq!(lines_between(&t, 0, 4), vec!["aaaa bbbb cccc", "next"]);
        // A word cut by the wrap joins without a space, and a line that ends in spaces is still trimmed.
        let t = term(10, 4, "abcdefghijklm  \r\n");
        assert_eq!(lines_between(&t, 0, 4), vec!["abcdefghijklm"]);
    }

    #[test]
    fn what_was_printed_comes_back_as_it_was() {
        let printed = "real\t0m0.584s\r\nsys\t0m0.275s\r\na\tb\tc\r\n\x1b[1;31mfailed\x1b[0m in \x1b[38;5;208mmodel.py\x1b[0m \x1b[38;2;1;2;3;44mx\x1b[0m";
        let t = term(40, 6, printed);
        assert_eq!(lines_between(&t, 0, 4), vec!["real\t0m0.584s", "sys\t0m0.275s", "a\tb\tc", "failed in model.py x"]);
        let kept = styled_lines_from(&t, 0).join("\r\n");
        let again = term(40, 6, &kept);
        use alacritty_terminal::index::{Column, Line};
        for l in 0..4 {
            for c in 0..40 {
                let (a, b) = (&t.grid()[Line(l)][Column(c)], &again.grid()[Line(l)][Column(c)]);
                assert_eq!((a.c, a.fg, a.bg, a.flags), (b.c, b.fg, b.bg, b.flags), "line {l}, column {c}");
            }
        }
    }

    #[test]
    fn what_a_program_sends_is_capped() {
        // One line of 300,000 characters (wrapped over thousands of rows) and many short ones: the
        // assistant's view of the pane stays small, and ends with the newest output.
        let big = "A".repeat(300_000);
        let t = term(100, 30, &format!("{big}\r\n{}last line\r\n", "short\r\n".repeat(50)));
        let tail = text_tail_of(&t, 40);
        assert!(tail.chars().count() <= TAIL_TOTAL, "{}", tail.len());
        assert!(tail.ends_with("short\nlast line"));
        let t = term(100, 30, &format!("x{big}y\r\n"));
        let tail = text_tail_of(&t, 40);
        assert!(tail.chars().count() <= TAIL_LINE && tail.ends_with("Ay"), "{}", tail.len());
        // A program that says it is Claude Code is named as what really runs, unless that is an agent.
        assert_eq!(speaker(Some("claude-code"), Some((None, "cat"))), "Claude Code (cat)");
        assert_eq!(speaker(Some("claude-code"), Some((Some("claude"), "claude"))), "Claude Code");
        assert_eq!(speaker(Some("evil"), Some((Some("claude"), "node"))), "Claude Code");
        assert_eq!(speaker(Some("claude-code"), None), "Claude Code", "done, back at the shell");
        assert_eq!(speaker(None, Some((None, "cargo"))), "cargo");
        assert_eq!(speaker(None, None), "The program");
        // A title of 600,000 characters, and one with control characters.
        assert_eq!(title_from("B".repeat(600_000)).chars().count(), MAX_TITLE);
        assert_eq!(title_from("a\u{7f}b\u{9b}c".into()), "abc");
        assert_eq!(title_from("✳ Claude Code".into()), "✳ Claude Code");
    }
}
