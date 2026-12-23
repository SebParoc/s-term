//! The History (see `crate::history`): records tabs and panes as they close, keeps this window's
//! session file, offers the last session at startup, and reopens entries.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::Term;

use super::{STerm, Tab};
use crate::history::{self as hist, Entry, History, Kind, Layout, Op, PaneRec, TabRec};
use crate::icons::Icon;
use crate::layout::Orientation;
use crate::pane::PaneId;

/// How often open panes are read (folder, program, agent conversation) for the session file.
const PROBE_EVERY: Duration = Duration::from_secs(2);
/// A shell whose prompt the heuristic doesn't recognize counts as ready after this long.
const PROMPT_GRACE: Duration = Duration::from_millis(1500);
/// A line still not typed by then is dropped (the pane never got to a prompt).
const QUEUE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct HistState {
    pub(super) store: History,
    /// Each open pane as last read. A pane whose shell has exited can't be read any more, so its
    /// entry is made from this.
    pub(super) live: HashMap<PaneId, PaneRec>,
    probed: Option<Instant>,
    /// The session the startup popup offers (an entry id).
    pub(super) offer: Option<u64>,
    /// The window's first pane, until something is typed into it: reopening a session replaces it.
    pristine: Option<PaneId>,
    /// Lines to type into reopened panes once their prompt is up: pane, line, run it, since when.
    queued: Vec<(PaneId, String, bool, Instant)>,
}

impl HistState {
    /// Something was typed into a pane: the popup goes, and the first pane is in use.
    pub(super) fn typed(&mut self) {
        self.offer = None;
        self.pristine = None;
    }
}

/// Maximum lines and bytes of scrollback stored per closed pane in `history.json`, and per open one in the session file.
const MAX_SAVED_SCROLL_LINES: usize = 200;
const MAX_SAVED_SCROLL_BYTES: usize = 32 * 1024;

fn clamp_tail(s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut start = s.len() - max_bytes;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    // Advance to the start of the next complete line when possible.
    if let Some(nl) = s[start..].find('\n') {
        start += nl + 1;
    }
    s[start..].to_string()
}

/// The end of a terminal's text with its colours, as an entry keeps it. Only those lines are read, not the whole scrollback.
fn kept_text<T>(term: &Term<T>) -> String {
    let lines = crate::pane::styled_lines_from(term, -(term.grid().history_size().min(MAX_SAVED_SCROLL_LINES) as i32));
    clamp_tail(lines[lines.len().saturating_sub(MAX_SAVED_SCROLL_LINES)..].join("\n"), MAX_SAVED_SCROLL_BYTES)
}

impl STerm {
    /// At startup, once the first tab is open: loads the history, turns the sessions of windows
    /// that are gone into entries, and reopens or offers the last session.
    /// `back`: the window came back with panes that ran on without one, and has no first tab to make way.
    pub(super) fn history_start(&mut self, back: bool) {
        self.hist.pristine = self.tab().map(|t| t.focus).filter(|_| !back);
        // Screenshots keep the history in memory: they never touch the user's files.
        if self.devshot.is_some() {
            return;
        }
        self.hist.store = History::open(hist::default_dir());
        if !self.config.keep_history {
            return;
        }
        self.hist.store.adopt_orphans();
        // Another window is open: this one is a new window, not a fresh start.
        if back || self.hist.store.others_running() {
            return;
        }
        let Some(id) = self.hist.store.offer().map(|e| e.id) else { return };
        if self.config.restore_session {
            self.restore(id, false);
        } else {
            self.hist.offer = Some(id);
            self.hist.store.mark_offered(id);
        }
    }

    /// A pane as it is now, or as last read when it can't be read any more (its shell has exited).
    /// The folder a pane is in, or was in last when its shell has ended.
    pub(super) fn pane_dir(&self, id: PaneId) -> Option<std::path::PathBuf> {
        self.panes.get(&id).and_then(|p| p.cwd()).or_else(|| self.hist.live.get(&id)?.cwd.clone())
    }

    fn pane_rec(&self, id: PaneId, with_scrollback: bool) -> PaneRec {
        self.read_pane(id, with_scrollback).or_else(|| self.hist.live.get(&id).cloned()).unwrap_or_default()
    }

    fn read_pane(&self, id: PaneId, with_scrollback: bool) -> Option<PaneRec> {
        let p = self.panes.get(&id)?;
        let cwd = Some(p.cwd()?);
        let (command, agent) = p.foreground_pgid().map(hist::probe).unwrap_or_default();
        let scrollback = if with_scrollback && agent.is_none() {
            kept_text(&p.term.lock())
        } else {
            String::new()
        };
        Some(PaneRec { cwd, title: p.title.clone(), command, agent, scrollback, name: None })
    }

    fn tab_rec(&self, tab: &Tab, fresh: bool) -> TabRec {
        let mut leaves = Vec::new();
        tab.root.leaves(&mut leaves);
        let mut rec = |id: PaneId| PaneRec { name: self.idents.given.get(&id).cloned(), ..if fresh { self.pane_rec(id, true) } else { self.hist.live.get(&id).cloned().unwrap_or_default() } };
        TabRec { layout: hist::layout_of(&tab.root, &mut rec), focus: leaves.iter().position(|&l| l == tab.focus).unwrap_or(0), title: tab.custom_title.clone() }
    }

    /// Just before pane `id` closes: keeps it in the History, or its whole tab when it's the last
    /// pane there.
    pub(super) fn remember_pane(&mut self, id: PaneId) {
        if !self.config.keep_history || !self.panes.contains_key(&id) {
            return;
        }
        let Some(tab) = self.tabs.iter().find(|t| t.root.contains(id)) else { return };
        let entry = match tab.root {
            crate::layout::Node::Leaf(_) => Entry { kind: Kind::Tab, closed: hist::now(), tabs: vec![self.tab_rec(tab, true)], ..Default::default() },
            _ => Entry { kind: Kind::Pane, closed: hist::now(), tabs: vec![TabRec { layout: Layout::Pane(self.pane_rec(id, true)), focus: 0, title: self.idents.given.get(&id).cloned() }], ..Default::default() },
        };
        self.hist.store.push(entry);
    }

    /// Just before tab `ti` closes: keeps it in the History.
    pub(super) fn remember_tab(&mut self, ti: usize) {
        let Some(tab) = self.tabs.get(ti).filter(|_| self.config.keep_history) else { return };
        let entry = Entry { kind: Kind::Tab, closed: hist::now(), tabs: vec![self.tab_rec(tab, true)], ..Default::default() };
        self.hist.store.push(entry);
    }

    /// The window is closing: its tabs become a session entry.
    pub(super) fn history_exit(&mut self) {
        if self.devshot.is_some() {
            return;
        }
        let tabs = if self.config.keep_history { self.tabs.iter().map(|t| self.tab_rec(t, true)).collect() } else { Vec::new() };
        self.hist.store.end_session(tabs, self.active);
    }

    /// Every frame: types queued lines, picks up other windows' entries, and every couple of
    /// seconds reads the open panes and updates this window's session file.
    pub(super) fn history_tick(&mut self, ctx: &egui::Context) {
        self.type_queued(ctx);
        self.hist.store.refresh();
        if self.hist.probed.is_some_and(|t| t.elapsed() < PROBE_EVERY) {
            return;
        }
        self.hist.probed = Some(Instant::now());
        // Read again on the next round even when nothing else repaints.
        ctx.request_repaint_after(PROBE_EVERY);
        let read: Vec<(PaneId, PaneRec)> = self.panes.keys().filter_map(|&id| Some((id, self.read_pane(id, false)?))).collect();
        let panes = &self.panes;
        self.hist.live.retain(|id, _| panes.contains_key(id));
        self.hist.live.extend(read);
        if self.config.keep_history && self.devshot.is_none() {
            let tabs: Vec<TabRec> = self.tabs.iter().map(|t| self.tab_rec(t, false)).collect();
            let mut ids = Vec::new();
            self.tabs.iter().for_each(|t| t.root.leaves(&mut ids));
            // (Read on the thread that writes the file, every 20 s.)
            let text = |id: PaneId| -> hist::Reader {
                match self.panes.get(&id).map(|p| p.term.clone()) {
                    Some(term) => Arc::new(move || kept_text(&term.lock())),
                    None => Arc::new(String::new),
                }
            };
            let texts = ids.into_iter().map(|id| (id, text(id))).collect();
            self.hist.store.keep_session(tabs, self.active, texts);
        } else {
            self.hist.store.drop_session();
        }
    }

    /// Reopens a History entry. Its tabs come back as new tabs (a single pane can come back as a
    /// split of the focused pane instead), each pane in its folder. Agent conversations resume;
    /// any other program is typed at the prompt, ready to run again.
    pub(super) fn restore(&mut self, id: u64, as_split: bool) {
        let Some(e) = self.hist.store.take(id) else { return };
        self.hist.offer = None;
        let folder = |p: &PaneRec| p.cwd.clone().filter(|d| d.is_dir());
        if as_split && !self.tabs.is_empty() {
            if let [p] = e.panes().as_slice() {
                let p = (*p).clone();
                if let Some(pane) = self.split_at(Orientation::SideBySide, folder(&p)) {
                    if let Some(name) = e.tabs.iter().find_map(|t| t.title.clone()) {
                        self.idents.given.insert(pane, name);
                    }
                    if p.agent.is_none() && !p.scrollback.is_empty() {
                        if let Some(pn) = self.panes.get(&pane) {
                            pn.seed_scrollback(&p.scrollback);
                        }
                    }
                    self.queue_line(pane, &p);
                }
                return;
            }
        }
        // The untouched first pane of a fresh window makes way for what's reopened.
        let replace = self.hist.pristine.take().filter(|p| self.tabs.len() == 1 && matches!(self.tabs[0].root, crate::layout::Node::Leaf(x) if x == *p));
        let first = self.tabs.len();
        for t in &e.tabs {
            let mut started = Vec::new();
            let root = hist::build(&t.layout, &mut |p| {
                let id = self.spawn_pane(folder(p), self.size_in(&crate::layout::Node::Leaf(0), 0))?;
                started.push((id, p.clone()));
                Some(id)
            });
            let Some(root) = root else { continue };
            let mut leaves = Vec::new();
            root.leaves(&mut leaves);
            let focus = leaves.get(t.focus).copied().unwrap_or(leaves[0]);
            self.tabs.push(Tab { id: focus, root, focus, zoomed: None, broadcast: false, custom_title: t.title.clone() });
            for (pane, p) in started {
                if let Some(name) = &p.name {
                    self.idents.given.insert(pane, name.clone());
                }
                if p.agent.is_none() && !p.scrollback.is_empty() {
                    if let Some(pn) = self.panes.get(&pane) {
                        pn.seed_scrollback(&p.scrollback);
                    }
                }
                self.queue_line(pane, &p);
            }
        }
        if self.tabs.len() == first {
            return;
        }
        self.active = first + e.active.min(self.tabs.len() - first - 1);
        if let Some(p) = replace {
            self.drop_pane(p);
        }
    }

    /// Ctrl+Shift+R: reopens the newest entry.
    pub(super) fn reopen_last(&mut self) {
        self.hist.store.refresh();
        if let Some(id) = self.hist.store.entries.first().map(|e| e.id) {
            self.restore(id, false);
        }
    }

    pub(super) fn history_op(&mut self, id: u64, op: Op) {
        match op {
            Op::Restore => self.restore(id, false),
            Op::Split => self.restore(id, true),
            Op::Delete => {
                self.hist.store.forget(id);
                if self.hist.offer == Some(id) {
                    self.hist.offer = None;
                }
            }
            Op::Clear => {
                self.hist.store.clear();
                self.hist.offer = None;
            }
            Op::PutBack => self.hist.store.put_back(),
            Op::Launcher => {
                let dir = self.hist.store.get(id).and_then(|e| e.panes().first().and_then(|p| p.cwd.clone()));
                self.sidebar.new_launcher(dir);
            }
        }
    }

    fn queue_line(&mut self, pane: PaneId, p: &PaneRec) {
        if let Some((line, run)) = hist::restore_line(p) {
            self.hist.queued.push((pane, line, run, Instant::now()));
        }
    }

    fn type_queued(&mut self, ctx: &egui::Context) {
        if self.hist.queued.is_empty() {
            return;
        }
        let now = Instant::now();
        let panes = &self.panes;
        self.hist.queued.retain(|(id, line, run, since)| {
            let Some(p) = panes.get(id) else { return false };
            let waited = now - *since;
            if p.foreground().1 && (waited > PROMPT_GRACE || p.at_empty_prompt()) {
                p.term.lock().scroll_display(Scroll::Bottom);
                p.write(format!("{line}{}", if *run { "\r" } else { "" }).into_bytes());
                return false;
            }
            waited < QUEUE_TIMEOUT
        });
        if !self.hist.queued.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// The popup at the bottom centre of `area` (the terminal) that offers to reopen the last session. It goes
    /// away once something is typed into a pane.
    pub(super) fn restore_offer(&mut self, ctx: &egui::Context, area: egui::Rect) {
        let Some(id) = self.hist.offer else { return };
        let Some(e) = self.hist.store.get(id) else {
            self.hist.offer = None;
            return;
        };
        if self.modal_open() || area == egui::Rect::NOTHING {
            return;
        }
        let theme = &self.theme;
        let n = e.tabs.len();
        let detail = format!("{n} tab{} · {}", if n == 1 { "" } else { "s" }, e.describe().1);
        let card = super::chrome::Offer { id: "s-term-restore-offer", icon: Icon::History, tint: theme.accent, title: "Reopen your last session?", detail: &detail, button: "Reopen", tip: "Reopen its tabs (Ctrl+Shift+R)", no: "Not now (it stays in History)" };
        let (restore, dismiss) = card.show(ctx, theme, area);
        if restore {
            self.restore(id, false);
        } else if dismiss {
            self.hist.offer = None;
        }
    }

    /// Screenshot mode: sample entries (kept in memory), with `more` commands closed before them, and the popup with `offer`.
    pub(super) fn history_demo(&mut self, offer: bool, more: i64) {
        let here = std::env::current_dir().ok();
        let dir = |sub: &str| here.as_ref().map(|h| h.join(sub)).or_else(|| here.clone());
        let pane = |cwd: Option<std::path::PathBuf>, title: &str, command: &[&str]| PaneRec { cwd, title: title.into(), command: command.iter().map(|s| s.to_string()).collect(), agent: None, scrollback: String::new(), name: None };
        let mut claude = pane(here.clone(), "✳ Add a History panel", &["claude"]);
        claude.agent = Some(hist::Agent { kind: hist::AgentKind::Claude, session: "08dbf0dd-5f37-4bb8-b4ed-dc8ec1731037".into() });
        let mut codex = pane(here.as_ref().and_then(|h| h.parent()).map(|p| p.join("api")), "Paginate the list of orders and test its last page", &["codex"]);
        codex.agent = Some(hist::Agent { kind: hist::AgentKind::Codex, session: "0199a213-81c0-7800-8aa1-bbab2a035a53".into() });
        let tab = |layout| TabRec { layout, focus: 0, title: None };
        let split = |a, b| Layout::Split { side_by_side: true, ratio: 0.5, a: Box::new(Layout::Pane(a)), b: Box::new(Layout::Pane(b)) };
        let now = hist::now();
        let entries = [
            (Kind::Tab, now - 9 * 86400, vec![tab(Layout::Pane(pane(dir("docs"), "", &["make", "html"])))]),
            (Kind::Session, now - 26 * 3600, vec![tab(split(pane(here.clone(), "", &[]), pane(dir("src"), "", &["cargo", "watch"]))), tab(Layout::Pane(pane(dir("scripts"), "", &[])))]),
            (Kind::Tab, now - 3 * 3600, vec![tab(split(pane(here.clone(), "", &["npm", "run", "dev"]), pane(dir("assets"), "", &[])))]),
            (Kind::Tab, now - 2 * 3600, vec![tab(Layout::Pane(codex))]),
            (Kind::Pane, now - 40 * 60, vec![tab(Layout::Pane(pane(dir("src"), "", &["cargo", "test"])))]),
            (Kind::Tab, now - 5 * 60, vec![tab(Layout::Pane(claude))]),
        ];
        for i in (0..more).rev() {
            let tabs = vec![tab(Layout::Pane(pane(dir("src"), "", &["python", "-m", "pytest", &format!("tests/test_{i}.py")])))];
            self.hist.store.push(Entry { closed: now - 3600 * (4 + 7 * i), tabs, ..Default::default() });
        }
        for (kind, closed, tabs) in entries {
            self.hist.store.push(Entry { kind, closed, tabs, active: 0, ..Default::default() });
        }
        if offer {
            let tabs = vec![tab(Layout::Pane(pane(here.clone(), "", &[]))), tab(Layout::Pane(pane(dir("src"), "", &[]))), tab(Layout::Pane(pane(dir("scripts"), "", &[])))];
            self.hist.store.push(Entry { kind: Kind::Session, closed: now, tabs, ..Default::default() });
            self.hist.offer = self.hist.store.offer().map(|e| e.id);
        }
    }
}
