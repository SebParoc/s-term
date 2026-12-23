//! Closing what still runs. A pane, tabs or the window go at once when all that is in them is idle shells and programs that
//! hold nothing (a pager, `top`); otherwise a dialog names what would end with them, and asks once
//! (`Config::confirm_close`). What the user closes comes through `STerm::ask_close`, and the window's own × through
//! `STerm::close_requested`; a pane whose program ended by itself goes straight to `close_pane`.
//!
//! What runs in a window needn't end with it (`crate::hold`): the first answer then keeps it running, and the next S-term
//! window opens with it. The button that has the keyboard is always one that loses nothing.

use std::path::Path;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, Id, Stroke, ViewportCommand};

use s_style::form;
use s_style::tokens::role;
use s_style::widgets::Kind;

use super::ident::tool_name;
use super::look::{self, Look, W};
use super::{STerm, CLICK};
use crate::config::WindowClose;
use crate::history as hist;
use crate::icons::{self, Icon};
use crate::input::{Keybind, BINDABLE_ACTIONS};
use crate::pane::PaneId;
use crate::status::State;
use crate::usage_ui::{tool_glyph, AgentPane};

/// How often what runs is looked at again while the question shows.
const READ_EVERY: Duration = Duration::from_millis(500);
/// A click beside the dialog so soon after it came is the rest of a double-click on the ×.
const SETTLE: Duration = Duration::from_millis(400);
const ROW_H: f32 = 48.0;

/// What is to be closed.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum What {
    Pane(PaneId),
    /// Tabs by their ids, in the order they close.
    Tabs(Vec<PaneId>),
    Window,
}

/// One thing that would end, as its row says it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    /// An agent's tool.
    tool: Option<&'static str>,
    name: String,
    /// What it does and for how long: "Claude Code · working 4 min", "running 12 min".
    does: String,
    /// Where: "s-term ⎇ fix-meter".
    place: Option<String>,
    /// An agent's state and colour, for its mark.
    state: Option<State>,
    hue: Option<Color32>,
    /// Nothing is in progress: an agent at its input box, a program stopped with Ctrl+Z.
    idle: bool,
    /// An agent's conversation that Reopen brings back.
    reopens: bool,
}

struct Question {
    what: What,
    rows: Vec<Row>,
    since: Instant,
    read: Instant,
    /// Reads in a row that found nothing running: between the two of `a && b` nothing does for a moment.
    empty: u8,
    /// Drawn before, so its button has the keyboard.
    shown: bool,
    /// The answer is to hold for each time.
    always: bool,
}

#[derive(Default)]
pub(super) struct Closing {
    asked: Option<Question>,
    /// The window closes whatever runs in it: the user said so, or screenshot mode is done.
    pub(super) sure: bool,
    /// Screenshot mode: sample agents and programs instead of what runs.
    pub(super) demo: bool,
}

impl Closing {
    pub(super) fn open(&self) -> bool {
        self.asked.is_some()
    }

    /// Esc: everything stays open.
    pub(super) fn keep(&mut self) {
        self.asked = None;
    }
}

impl STerm {
    /// Closes what the user asked to close: at once when nothing would be lost, else once they have said so.
    pub(super) fn ask_close(&mut self, what: What) {
        if !self.ask_first(&what) {
            self.close_now(what);
        }
    }

    /// Every frame: the window was asked to close (its ×, Ctrl+Shift+Q, the compositor). While something runs, it stays and
    /// the question comes up.
    pub(super) fn close_requested(&mut self, ctx: &egui::Context) {
        if self.closing.sure || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let asked = self.closing.asked.as_ref().is_some_and(|q| q.what == What::Window);
        if asked || self.ask_first(&What::Window) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
    }

    /// On the way out: whether the window goes with something running in it that the user was never asked about.
    pub(super) fn ends_unasked(&self) -> bool {
        !self.closing.sure && self.config.window_close != WindowClose::End && !self.running_in(&What::Window).is_empty()
    }

    /// Opens the question if closing `what` would end something; false when there is nothing to ask.
    fn ask_first(&mut self, what: &What) -> bool {
        let window = *what == What::Window;
        let how = self.config.window_close;
        if window && how == WindowClose::End || !window && !self.config.confirm_close {
            return false;
        }
        let rows = self.running_in(what);
        if rows.is_empty() {
            return false;
        }
        if window && how == WindowClose::Keep && self.can_leave() {
            self.holding.leave = true;
            return false;
        }
        self.palette.open = false;
        self.closing.asked = Some(Question { what: what.clone(), rows, since: Instant::now(), read: Instant::now(), empty: 0, shown: false, always: false });
        true
    }

    fn close_now(&mut self, what: What) {
        match what {
            What::Pane(id) => self.close_pane(id),
            What::Tabs(ids) => {
                for id in ids {
                    if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                        self.close_tab(i);
                    }
                }
            }
            What::Window => {
                self.closing.sure = true;
                self.ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    /// The panes that would go.
    fn panes_of(&self, what: &What) -> Vec<PaneId> {
        let mut ids = Vec::new();
        match what {
            What::Pane(id) => ids.extend(self.panes.contains_key(id).then_some(*id)),
            What::Tabs(tabs) => self.tabs.iter().filter(|t| tabs.contains(&t.id)).for_each(|t| t.root.leaves(&mut ids)),
            What::Window => self.tabs.iter().for_each(|t| t.root.leaves(&mut ids)),
        }
        ids
    }

    // ------------------------------------------------------------------------------- what runs

    /// What runs in those panes and would end with them.
    fn running_in(&self, what: &What) -> Vec<Row> {
        let panes = self.panes_of(what);
        if self.closing.demo {
            return self.demo_rows(&panes);
        }
        if panes.is_empty() {
            return Vec::new();
        }
        let (procs, up) = (procs(), uptime());
        panes.into_iter().flat_map(|id| self.pane_rows(id, &procs, up)).collect()
    }

    fn pane_rows(&self, id: PaneId, procs: &[Proc], up: f64) -> Vec<Row> {
        let Some(p) = self.panes.get(&id) else { return Vec::new() };
        let who = self.idents.by_pane.get(&id);
        let place = who.and_then(|w| w.where_());
        let running = p.status.log().latest().filter(|c| c.running()).cloned();
        let typed = running.as_ref().and_then(|c| c.text.clone());
        let front = p.foreground_pgid();
        let mut rows = Vec::new();
        for j in jobs(procs, p.shell_pid(), front, &hist::cmdline) {
            if !j.front && outlives(j.pid) {
                continue;
            }
            if let Some(tool) = crate::pane::ai_tool_of(j.pid) {
                let a = self.sidebar.agents.iter().find(|a| a.window.is_none() && a.pane == id && j.front);
                let state = a.and_then(|a| a.state).or_else(|| p.agent_state().filter(|_| j.front));
                // As the History will record it: by the process group in front.
                let reopens = self.config.keep_history && j.front && matches!(front.map(hist::probe), Some((argv, Some(agent))) if hist::resume_line(&agent, &argv).is_some());
                let known = tool == "claude" || p.status.used();
                let mut row = agent_row(tool, a, state, known, who.and_then(|w| w.hue), hist::now());
                (row.place, row.reopens) = (place.clone(), reopens);
                if j.stopped {
                    (row.does, row.idle) = (SUSPENDED.into(), true);
                }
                rows.push(row);
                continue;
            }
            let line = super::ident::brief(&typed.clone().filter(|_| j.typed).unwrap_or_else(|| super::ident::command_line(&j.argv)));
            let secs = (up - j.start as f64 / ticks()).max(0.0) as i64;
            let does = match (j.stopped, j.front) {
                (true, _) => SUSPENDED.to_string(),
                (_, true) => format!("running {}", lasting(secs)),
                _ => format!("in the background {}", lasting(secs)),
            };
            // A launcher's run goes by the launcher's name.
            let (name, does) = match self.launched(id).filter(|_| j.front) {
                Some(n) => (n.to_string(), format!("{line} · {does}")),
                None => (line, does),
            };
            rows.push(Row { name, does, place: place.clone(), idle: j.stopped, ..Default::default() });
        }
        // The shell itself is at it: a loop, a function (what they start is in front only for moments).
        if let (true, None, Some(c)) = (rows.is_empty(), front, running) {
            if !p.at_empty_prompt() {
                let secs = c.started.map_or(0, |t| t.elapsed().as_secs() as i64);
                rows.push(Row { name: typed.unwrap_or_else(|| "A command".into()), does: format!("running {}", lasting(secs)), place, ..Default::default() });
            }
        }
        rows
    }

    /// Screenshot mode's `closing`: the sample agents in those panes, and sample programs in the others.
    fn demo_rows(&self, panes: &[PaneId]) -> Vec<Row> {
        let programs = [("python train.py --epochs 40", "running 12 min"), ("npm run dev", "in the background 1 h 5 min"), ("nvim notes.md", SUSPENDED)];
        let row = |(i, id): (usize, &PaneId)| {
            let who = self.idents.by_pane.get(id);
            let mut row = match self.sidebar.agents.iter().find(|a| a.window.is_none() && a.pane == *id) {
                Some(a) => Row { reopens: true, ..agent_row(a.tool, Some(a), a.state, true, who.and_then(|w| w.hue), hist::now()) },
                None => Row { name: programs[i % 3].0.into(), does: programs[i % 3].1.into(), idle: i % 3 == 2, ..Default::default() },
            };
            row.place = who.and_then(|w| w.where_());
            row
        };
        panes.iter().enumerate().map(row).collect()
    }

    /// The keys that reopen what was closed, as they are bound now.
    fn reopen_keys(&self) -> Option<String> {
        let spec = match self.config.keybindings.get("reopen-closed") {
            Some(s) => s.as_str(),
            None => BINDABLE_ACTIONS.iter().find(|b| b.0 == "reopen-closed")?.2,
        };
        Keybind::parse(spec).map(Keybind::format)
    }

    // ------------------------------------------------------------------------------- the question

    /// The question, while there is one. Its rows follow what runs: when all of it has ended, it closes what was to be closed.
    pub(super) fn closing_ui(&mut self, ctx: &egui::Context) {
        let Some(mut q) = self.closing.asked.take() else { return };
        let panes = self.panes_of(&q.what).len();
        if panes == 0 {
            return;
        }
        if q.read.elapsed() >= READ_EVERY {
            q.read = Instant::now();
            let rows = self.running_in(&q.what);
            if rows.is_empty() {
                q.empty += 1;
            } else {
                (q.rows, q.empty) = (rows, 0);
            }
            if q.empty > 1 {
                return self.close_now(q.what);
            }
        }
        ctx.request_repaint_after(READ_EVERY);
        let (theme, look) = (self.theme.clone(), self.look.clone());
        let turn = self.config.animations.then(|| ctx.input(|i| i.time));
        if turn.is_some() && q.rows.iter().any(|r| r.turns()) {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        let screen = ctx.screen_rect();
        let (mut keep, mut end, mut stay) = (false, false, false);
        // A window's programs can do without it.
        let can_stay = q.what == What::Window && (self.can_leave() || self.closing.demo);
        egui::Area::new(Id::new("s-term-closing-backdrop")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), CLICK);
            ui.painter().rect_filled(r, 0.0, self.look.shade(130));
            keep = resp.clicked() && q.since.elapsed() > SETTLE;
        });
        // The last panes there are: the window goes with them.
        let whole = panes == self.panes.len();
        let thing = match &q.what {
            _ if whole => "this window".to_string(),
            What::Tabs(t) if t.len() > 1 => format!("{} tabs", t.len()),
            What::Tabs(_) => "this tab".into(),
            _ => "this pane".into(),
        };
        let back = comes_back(&q.rows, whole, self.reopen_keys().as_deref());
        let width = (screen.width() - 40.0).min(520.0);
        egui::Area::new(Id::new("s-term-closing")).order(egui::Order::Foreground).pivot(Align2::CENTER_CENTER).fixed_pos(screen.center()).show(ctx, |ui| {
            crate::glass::frame(ui, &theme, 18.0, theme.panel, crate::glass::Lift::High, 22.0, |ui| {
                ui.set_width(width - 44.0);
                ui.add(egui::Label::new(role::TITLE.rich(ui.ctx(), title(&thing, &q.rows)).color(theme.ink.primary)).wrap());
                ui.add_space(12.0);
                let room = (screen.height() - 260.0).clamp(ROW_H * 1.5, ROW_H * 6.5);
                let list = egui::ScrollArea::vertical().id_salt("s-term-closing-rows").max_height(room).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for r in &q.rows {
                        row_ui(ui, &look, r, turn);
                    }
                });
                super::dialog_scroll(ui, list.id);
                let back = if can_stay { Some(goes_on(q.rows.len())) } else { back };
                if let Some(back) = back {
                    ui.add_space(10.0);
                    ui.add(egui::Label::new(role::SMALL.rich(ui.ctx(), back).color(theme.ink.secondary)).wrap());
                }
                ui.add_space(18.0);
                ui.horizontal(|ui| {
                    let several = matches!(&q.what, What::Tabs(t) if t.len() > 1);
                    // The first button loses nothing, and has the keyboard from the start, and again when a click beside the
                    // buttons took it away: Enter, the terminal's reflex, is its.
                    let safe = form::button(ui, &theme, Kind::Primary, if can_stay && q.rows.len() > 1 { "Keep them running" } else if can_stay { "Keep it running" } else if several { "Keep them open" } else { "Keep it open" });
                    let first = !std::mem::replace(&mut q.shown, true);
                    if first || ui.memory(|m| m.focused()).is_none() {
                        safe.request_focus();
                    }
                    let ends = form::button(ui, &theme, Kind::Secondary, &end_label(q.rows.len(), can_stay));
                    let back = can_stay && form::button(ui, &theme, Kind::Ghost, "Cancel").clicked();
                    // An Enter held down since before the question came (it was picked in the box, say) doesn't answer it.
                    let held = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, repeat: true, .. })));
                    let answered = !first && !held;
                    end = answered && ends.clicked();
                    (stay, keep) = (can_stay && answered && safe.clicked(), keep || !held && (back || !can_stay && safe.clicked()));
                });
                if can_stay {
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        form::switch(ui, &theme, "Do this every time, without asking", &mut q.always);
                        ui.add_space(6.0);
                        ui.label(role::SMALL.rich(ui.ctx(), "Do this every time, without asking").color(theme.ink.secondary));
                    });
                }
            });
        });
        if (end || stay) && q.always {
            self.config.window_close = if stay { WindowClose::Keep } else { WindowClose::End };
        }
        if end || stay {
            self.holding.leave = stay && !self.closing.demo;
            self.close_now(q.what);
        } else if !keep {
            self.closing.asked = Some(q);
        }
    }
}

const SUSPENDED: &str = "suspended with Ctrl+Z";

impl Row {
    /// Its mark turns: it is at work.
    fn turns(&self) -> bool {
        if self.tool.is_some() { self.state == Some(State::Working) } else { !self.idle }
    }
}

/// An agent's row: what it is called and what it does. `known` is whether no state means that it does nothing.
fn agent_row(tool: &'static str, a: Option<&AgentPane>, state: Option<State>, known: bool, hue: Option<Color32>, now: i64) -> Row {
    let name = a.map(|a| a.name.trim()).filter(|n| !n.is_empty()).unwrap_or(tool_name(tool)).to_string();
    let held = a.and_then(|a| a.since).map(|t| lasting(now - t));
    let (does, idle) = match state {
        Some(State::Working) => ("working", false),
        Some(State::Blocked) => ("waiting for you", false),
        Some(State::Error) => ("stopped with an error", true),
        None if !known => ("running", false),
        _ => ("idle", true),
    };
    let does = match held {
        Some(h) if state != Some(State::Error) => format!("{does} {h}"),
        _ => does.to_string(),
    };
    let does = if name == tool_name(tool) { does } else { format!("{} · {does}", tool_name(tool)) };
    Row { tool: Some(tool), name, does, state, hue, idle, ..Default::default() }
}

/// One row: the tool's icon, its name, and under it what it does and where; its mark at the right, as in the roster.
fn row_ui(ui: &mut egui::Ui, look: &Look, r: &Row, turn: Option<f64>) {
    let (s, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{}, {}", r.name, r.does)));
    let p = ui.painter();
    let (icon, x, cy) = (pos2(s.min.x + 14.0, s.center().y), s.min.x + 36.0, s.center().y);
    p.hline(s.x_range(), s.min.y + 0.5, Stroke::new(1.0_f32, look.hair));
    if !r.tool.is_some_and(|t| tool_glyph(t, p, icon, 9.0, look.ink2, 1.0)) {
        icons::draw(p, Icon::Terminal, icons::center_rect(icon, 16.0), look.ink2);
    }
    let mark = pos2(s.max.x - 14.0, cy);
    let room = mark.x - 16.0 - x;
    look::text_cut(p, pos2(x, cy - 9.0), &r.name, look::ui(13.0, W::SemiBold), look.ink1, room);
    let font = look::ui(12.0, W::Regular);
    let does = look::text_cut(p, pos2(x, cy + 9.0), &r.does, font.clone(), look.ink2, room);
    if let Some(place) = r.place.as_ref().filter(|_| room - does.width() > 60.0) {
        let dot = look::text(p, pos2(does.max.x, cy + 9.0), Align2::LEFT_CENTER, " · ", font.clone(), look.ink3, 0.0);
        look::place_cut(p, pos2(dot.max.x, cy + 9.0), place, font, look.ink3, x + room - dot.max.x);
    }
    if r.tool.is_some() {
        look::state_mark(p, look, mark, r.state, r.hue.unwrap_or(look.ink2), turn);
    } else if r.turns() {
        look::arc(p, mark, 13.0, look.ink2, turn);
    }
}

// ------------------------------------------------------------------------------------------------ the words

/// "Close this pane? 1 program is still running": what closes, and what ends with it.
fn title(thing: &str, rows: &[Row]) -> String {
    let what = if rows.iter().all(|r| r.tool.is_some()) { "agent" } else { "program" };
    let how = if rows.iter().all(|r| r.idle) { "open" } else { "running" };
    match rows.len() {
        1 => format!("Close {thing}? 1 {what} is still {how}"),
        n => format!("Close {thing}? {n} {what}s are still {how}"),
    }
}

/// `short`: beside "Keep them running", which closes too.
fn end_label(n: usize, short: bool) -> String {
    let end = match n {
        1 => "end it".to_string(),
        2 => "end both".into(),
        n => format!("end all {n}"),
    };
    if short { format!("E{}", &end[1..]) } else { format!("Close and {end}") }
}

fn goes_on(n: usize) -> String {
    let (they, go) = if n == 1 { ("It goes", "it is") } else { ("They go", "they are") };
    format!("{they} on without a window. Open S-term again and {go} back in the same panes.")
}

/// What Reopen brings back of what would end, when there are conversations among it.
fn comes_back(rows: &[Row], window: bool, keys: Option<&str>) -> Option<String> {
    let (n, agents) = (rows.iter().filter(|r| r.reopens).count(), rows.iter().filter(|r| r.tool.is_some()).count());
    let whose = match n {
        0 => return None,
        1 if rows.len() == 1 => "Its conversation".to_string(),
        1 if agents == 1 => "The agent's conversation".into(),
        n if n == rows.len() => "Their conversations".into(),
        n if n == agents => "The agents' conversations".into(),
        n => format!("{n} of the {agents} agents' conversations"),
    };
    let how = keys.map_or("from History".to_string(), |k| format!("with {k}"));
    let next = if window { " in the next window" } else { "" };
    let busy = rows.iter().any(|r| r.reopens && !r.idle);
    let stops = match (busy, n) {
        (false, _) => ".",
        (_, 1) => "; what it is doing now would stop.",
        _ => "; what they are doing now would stop.",
    };
    Some(format!("{whose} can be reopened {how}{next}{stops}"))
}

/// "40 s", "12 min", "1 h 5 min", "2 days 3 h": how long, in words.
fn lasting(secs: i64) -> String {
    let s = secs.max(0);
    let two = |a: String, b: i64, unit: &str| if b > 0 { format!("{a} {b} {unit}") } else { a };
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        3600..=86_399 => two(format!("{} h", s / 3600), s % 3600 / 60, "min"),
        _ => two(format!("{} day{}", s / 86_400, if s < 2 * 86_400 { "" } else { "s" }), s % 86_400 / 3600, "h"),
    }
}

// ------------------------------------------------------------------------------------------------ what runs

/// Programs that hold nothing: opening them again brings back all there was. The last three only show what a server of
/// their own keeps running.
const HARMLESS: &[&str] = &["less", "more", "most", "pager", "man", "info", "bat", "batcat", "cat", "tail", "watch", "top", "htop", "btop", "btm", "atop", "iotop", "nvtop", "journalctl", "dmesg", "tig", "gitstatusd", "tmux", "screen", "zellij"];

fn base(program: &str) -> &str {
    Path::new(program).file_name().and_then(|n| n.to_str()).unwrap_or(program)
}

/// A shell started with nothing but options: what runs in it counts by itself.
fn bare_shell(argv: &[String]) -> bool {
    let Some((name, args)) = argv.split_first() else { return false };
    matches!(base(name).trim_start_matches('-'), "bash" | "zsh" | "fish" | "sh" | "dash" | "ksh" | "nu") && args.iter().all(|a| a.starts_with("--") || (a.starts_with('-') && !a.contains('c')))
}

/// Whether a command line is of a program that loses nothing when it ends, so that nobody needs to be asked. Editors, REPLs,
/// ssh and whatever isn't known here do ask.
fn harmless(argv: &[String]) -> bool {
    // Past what only starts another program (`sudo -E less x`).
    let mut a = argv;
    while a.first().is_some_and(|f| matches!(base(f), "sudo" | "doas" | "env" | "nice" | "time" | "command" | "stdbuf")) {
        a = &a[1 + a[1..].iter().take_while(|x| x.starts_with('-') || x.contains('=')).count()..];
    }
    let Some((name, args)) = a.split_first() else { return false };
    if base(name) == "git" {
        // `git log` and the like wait on their pager.
        let mut args = args.iter();
        while let Some(x) = args.next() {
            match x.as_str() {
                "-C" | "-c" => drop(args.next()),
                x if x.starts_with('-') => {}
                x => return matches!(x, "log" | "show" | "diff" | "blame" | "reflog" | "shortlog" | "status" | "grep" | "help"),
            }
        }
        return false;
    }
    HARMLESS.contains(&base(name)) || bare_shell(a)
}

/// A process, as /proc/<pid>/stat has it.
#[derive(Clone, Debug, PartialEq)]
struct Proc {
    pid: u32,
    parent: u32,
    group: u32,
    session: u32,
    /// Stopped, as by Ctrl+Z.
    stopped: bool,
    /// When it began, in clock ticks since the computer did.
    start: u64,
}

/// Reads "pid (comm) state ppid pgrp session tty_nr … starttime …"; comm may hold spaces and brackets. None for one that has
/// ended.
fn parse_stat(s: &str) -> Option<Proc> {
    let (head, rest) = s.rsplit_once(')')?;
    let f: Vec<&str> = rest.split_whitespace().collect();
    let n = |i: usize| f.get(i)?.parse::<u32>().ok();
    if matches!(*f.first()?, "Z" | "X") {
        return None;
    }
    Some(Proc { pid: head.split_once(' ')?.0.parse().ok()?, parent: n(1)?, group: n(2)?, session: n(3)?, stopped: f[0] == "T", start: f.get(19)?.parse().ok()? })
}

fn procs() -> Vec<Proc> {
    let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
    let pids = rd.flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())));
    pids.filter_map(|e| parse_stat(&std::fs::read_to_string(e.path().join("stat")).ok()?)).collect()
}

/// Seconds since the computer started, and the clock ticks in one.
fn uptime() -> f64 {
    std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split_whitespace().next()?.parse().ok()).unwrap_or(0.0)
}

fn ticks() -> f64 {
    // SAFETY: sysconf only reads a constant of the system.
    match unsafe { libc::sysconf(libc::_SC_CLK_TCK) } {
        t if t > 0 => t as f64,
        _ => 100.0,
    }
}

/// Whether a process stays when its terminal goes (`nohup`): it ignores SIGHUP.
fn outlives(pid: u32) -> bool {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status.lines().find_map(|l| u64::from_str_radix(l.strip_prefix("SigIgn:")?.trim(), 16).ok()).is_some_and(|mask| mask & 1 != 0)
}

/// What a shell runs, by the process to name it after.
#[derive(Clone, Debug, PartialEq)]
struct Job {
    pid: u32,
    argv: Vec<String>,
    front: bool,
    /// In front, and started by the pane's own shell: the line typed there is its.
    typed: bool,
    stopped: bool,
    start: u64,
}

/// The jobs of the pane whose shell is `shell` that would be missed: the one in front (process group `front`), then those in
/// the background (`&`, Ctrl+Z). A shell gives each of its jobs a process group, so a program's helpers don't count on their
/// own, nor does what the prompt runs; and what was started with `setsid` is in another session, and stays.
fn jobs(procs: &[Proc], shell: u32, front: Option<u32>, argv: &dyn Fn(u32) -> Vec<String>) -> Vec<Job> {
    let here: Vec<&Proc> = procs.iter().filter(|p| p.session == shell).collect();
    // A shell inside the pane's own has jobs too, and a subshell (`(cd web; npm start)`) what it runs.
    let mut shells = vec![shell];
    shells.extend(here.iter().filter(|p| p.pid != shell && bare_shell(&argv(p.pid))).map(|p| p.pid));
    // What the program in front runs inside of is no job beside it.
    let mut around: Vec<u32> = Vec::new();
    let mut at = here.iter().find(|p| Some(p.group) == front).map(|p| p.parent);
    while let Some(pid) = at.filter(|pid| *pid != shell && !around.contains(pid)) {
        around.push(pid);
        at = here.iter().find(|p| p.pid == pid).map(|p| p.parent);
    }
    let mut groups: Vec<u32> = front.into_iter().collect();
    for p in here.iter().filter(|p| p.group != shell && shells.contains(&p.parent)) {
        if !groups.contains(&p.group) {
            groups.push(p.group);
        }
    }
    let mut out = Vec::new();
    for g in groups {
        let all: Vec<&Proc> = here.iter().copied().filter(|p| p.group == g).collect();
        let in_front = Some(g) == front;
        if !in_front && all.iter().any(|p| around.contains(&p.pid)) {
            continue;
        }
        // A pipeline goes by the first of its parts that would be missed (`cat x | python y`). What a part started itself
        // is that part's own: the pager of `man`.
        let parts = all.iter().any(|p| shells.contains(&p.parent));
        let one = all.iter().filter(|p| !parts || shells.contains(&p.parent)).map(|p| (p, argv(p.pid))).find(|(_, line)| !line.is_empty() && !harmless(line));
        let Some((one, line)) = one else { continue };
        out.push(Job { pid: one.pid, argv: line, front: in_front, typed: in_front && all.iter().any(|p| p.parent == shell), stopped: one.stopped, start: one.start });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn only_what_would_be_missed_asks() {
        for line in ["less README.md", "/usr/bin/man ls", "htop", "btop", "watch -n 1 df", "tail -f app.log", "git log --oneline", "git -C /srv diff HEAD", "sudo less /etc/hosts", "env LESS=-R less x", "bash", "-bash", "zsh -l", "tmux attach"] {
            assert!(harmless(&argv(line)), "{line} asked");
        }
        for line in ["vim notes.md", "nvim", "nano x", "hx", "micro", "emacs -nw", "python train.py", "python", "npm run dev", "cargo test", "sleep 900", "ssh box", "git commit", "git rebase -i", "git push", "sudo dnf upgrade", "sudo", "claude", "bash build.sh", "bash -lc make", "node less"] {
            assert!(!harmless(&argv(line)), "{line} didn't ask");
        }
        assert!(!harmless(&[]));
    }

    #[test]
    fn a_process_is_read_whatever_its_name() {
        let line = |name: &str, state: &str| format!("4242 ({name}) {state} 40 4242 40 34816 4242 4194304 100 0 0 0 1 2 0 0 20 0 1 0 987654 12345 99 18446744073709551615");
        let want = Proc { pid: 4242, parent: 40, group: 4242, session: 40, stopped: false, start: 987_654 };
        assert_eq!(parse_stat(&line("python", "S")), Some(want.clone()));
        assert_eq!(parse_stat(&line("a) b (c", "T")), Some(Proc { stopped: true, ..want }));
        assert_eq!(parse_stat(&line("gone", "Z")), None);
        assert_eq!(parse_stat("4242 (cut"), None);
        // This one, for real: it is there, and it began after the computer did.
        let me = procs().into_iter().find(|p| p.pid == std::process::id()).expect("this process");
        assert!(uptime() >= me.start as f64 / ticks());
        assert!(!outlives(u32::MAX));
    }

    #[test]
    fn a_shells_jobs_are_told_from_its_helpers() {
        let p = |pid, parent, group, session| Proc { pid, parent, group, session, stopped: false, start: 0 };
        let names = |pid: u32| argv(match pid {
            10 | 60 | 61 => "bash",
            20 => "npm run dev",
            21 => "node vite",
            30 => "vim notes.md",
            40 => "less",
            41 => "cargo build",
            42 => "cat data.csv",
            50 => "man ls",
            70 => "python train.py",
            _ => "helper",
        });
        let read = |procs: &[Proc], front| jobs(procs, 10, front, &names).into_iter().map(|j| (j.pid, j.front, j.stopped)).collect::<Vec<_>>();
        let shell = p(10, 1, 10, 10);
        let none: Vec<(u32, bool, bool)> = Vec::new();
        // At its prompt, with a helper of the prompt's in the shell's own group, and another pane's shell with a job.
        assert_eq!(read(&[shell.clone(), p(11, 10, 10, 10), p(90, 1, 90, 90), p(91, 90, 91, 90)], None), none);
        // npm in front, with what it started (also in a group of its own); vim behind, stopped.
        let vim = Proc { stopped: true, ..p(30, 10, 30, 10) };
        assert_eq!(read(&[shell.clone(), p(20, 10, 20, 10), p(21, 20, 20, 10), p(22, 21, 22, 10), vim], Some(20)), [(20, true, false), (30, false, true)]);
        // `dmesg | less`, whose dmesg has ended; `cargo build | less`, whose cargo hasn't; `cat data.csv | python train.py`; a
        // pager that `man` started.
        assert_eq!(read(&[shell.clone(), p(40, 10, 39, 10)], Some(39)), none);
        assert_eq!(read(&[shell.clone(), p(41, 10, 41, 10), p(40, 10, 41, 10)], Some(41)), [(41, true, false)]);
        assert_eq!(read(&[shell.clone(), p(42, 10, 42, 10), p(70, 10, 42, 10)], Some(42)), [(70, true, false)]);
        assert_eq!(read(&[shell.clone(), p(50, 10, 50, 10), p(51, 50, 50, 10)], Some(50)), none);
        // `(cd web; npm run dev)`: the subshell is a bash too, and what it runs is in its group.
        assert_eq!(read(&[shell.clone(), p(61, 10, 61, 10), p(20, 61, 61, 10)], Some(61)), [(20, true, false)]);
        // A shell inside the shell: idle it doesn't count, and a job of its own does.
        assert_eq!(read(&[shell.clone(), p(60, 10, 60, 10)], Some(60)), none);
        assert_eq!(read(&[shell.clone(), p(60, 10, 60, 10), p(70, 60, 70, 10)], Some(60)), [(70, false, false)]);
        assert_eq!(read(&[shell, p(60, 10, 60, 10), p(70, 60, 70, 10)], Some(70)), [(70, true, false)]);
    }

    #[test]
    fn it_says_how_long() {
        let said: Vec<String> = [0, 40, 60, 250, 720, 3600, 3900, 86_400, 86_400 * 2 + 3 * 3600, -5].into_iter().map(lasting).collect();
        assert_eq!(said, ["0 s", "40 s", "1 min", "4 min", "12 min", "1 h", "1 h 5 min", "1 day", "2 days 3 h", "0 s"]);
    }

    #[test]
    fn the_question_names_what_ends() {
        let program = Row { name: "npm run dev".into(), ..Default::default() };
        let busy = Row { reopens: true, ..agent_row("claude", None, Some(State::Working), true, None, 0) };
        let idle = Row { reopens: true, ..agent_row("codex", None, Some(State::Done), true, None, 0) };
        let gone = Row { reopens: false, ..busy.clone() };
        assert_eq!((busy.does.as_str(), idle.does.as_str(), idle.idle, busy.name.as_str()), ("working", "idle", true, "Claude Code"));
        assert_eq!(agent_row("codex", None, None, false, None, 0).does, "running", "an agent that never says what it does");
        assert_eq!(title("this pane", &[program.clone()]), "Close this pane? 1 program is still running");
        assert_eq!(title("this window", &[program.clone(), busy.clone(), idle.clone()]), "Close this window? 3 programs are still running");
        assert_eq!(title("this tab", &[idle.clone()]), "Close this tab? 1 agent is still open");
        assert_eq!([1, 2, 3].map(|n| end_label(n, false)), ["Close and end it", "Close and end both", "Close and end all 3"]);
        assert_eq!([1, 2, 3].map(|n| end_label(n, true)), ["End it", "End both", "End all 3"]);
        let back = |rows: &[&Row], window| comes_back(&rows.iter().map(|r| (*r).clone()).collect::<Vec<_>>(), window, Some("Ctrl+Shift+R"));
        assert_eq!(back(&[&program, &gone], false), None);
        assert_eq!(back(&[&busy], false).as_deref(), Some("Its conversation can be reopened with Ctrl+Shift+R; what it is doing now would stop."));
        assert_eq!(back(&[&idle], false).as_deref(), Some("Its conversation can be reopened with Ctrl+Shift+R."));
        assert_eq!(back(&[&busy, &idle], true).as_deref(), Some("Their conversations can be reopened with Ctrl+Shift+R in the next window; what they are doing now would stop."));
        assert_eq!(back(&[&idle, &program], false).as_deref(), Some("The agent's conversation can be reopened with Ctrl+Shift+R."));
        assert_eq!(back(&[&busy, &gone, &idle], false).as_deref(), Some("2 of the 3 agents' conversations can be reopened with Ctrl+Shift+R; what they are doing now would stop."));
        assert_eq!(comes_back(&[idle], false, None).as_deref(), Some("Its conversation can be reopened from History."));
    }
}
