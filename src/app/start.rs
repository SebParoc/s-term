//! What a new pane offers until something is typed into it, under its prompt: what can be gone on with in the project it is in
//! (its last conversations and closed tabs), what can be started (the agents, a task, the project's launchers), then the other
//! projects, the open ones and those worked in lately. The project itself isn't named: the roster and the prompt say where one
//! is. For somebody new, three things to try instead of the last two. A small pane shows the first of each.
//! Every click only types what one would type oneself (`cd …`, `claude --resume …`), so what it did is in view. Off with
//! `Config::start_page`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, Id, Pos2, Rect, Sense, Stroke};

use super::blocks::Place;
use super::look::{self, Look, W};
use super::{STerm, CLICK};
use crate::history::{self as hist, Entry, Kind, PaneRec};
use crate::icons::{self, Icon};
use crate::input::Action;
use crate::pane::PaneId;

#[derive(Clone, PartialEq, Debug)]
pub(super) enum StartAct {
    /// Type this line and run it.
    Run(String),
    Launcher(u64),
    /// Opened again from the History, when it isn't one pane's conversation.
    Reopen(u64),
    /// The pane where the conversation goes on.
    Pane(PaneId),
    Do(Action),
    /// Don't show this in new panes.
    Never,
}

/// A conversation of a project, closed or open in a pane, or tabs of it that were closed.
#[derive(Clone)]
struct Talk {
    /// The agent's; None: tabs.
    tool: Option<&'static str>,
    /// The colour of an open one.
    hue: Option<Color32>,
    title: String,
    /// When it closed (unix seconds). None: it is open.
    closed: Option<i64>,
    tip: String,
    act: StartAct,
}

/// A project, with what there is of it to go on with, the newest first.
struct Card {
    root: PathBuf,
    name: String,
    /// None outside a repository.
    branch: Option<String>,
    /// The files that aren't committed. None while git hasn't said.
    changed: Option<usize>,
    /// When it was last worked in (unix seconds). None: it is open.
    closed: Option<i64>,
    talks: Vec<Talk>,
}

/// A saved launcher, and the folder it runs in.
struct Launch {
    id: u64,
    name: String,
    tip: String,
    dir: Option<PathBuf>,
}

/// Something to try, for who has no projects here yet.
struct Try {
    icon: Icon,
    title: &'static str,
    words: &'static str,
    keys: Option<String>,
    act: Action,
}

/// What the closed panes tell of a project: its folder, when it was last worked in (unix seconds), its conversations.
struct Past {
    root: PathBuf,
    closed: i64,
    talks: Vec<Talk>,
}

/// What there is to offer, read again every second while a new pane shows it.
#[derive(Default)]
pub(super) struct Start {
    /// The project each new pane on show is in, and the others: the open ones in the roster's order, then the last worked in.
    here: HashMap<PaneId, Card>,
    others: Vec<Card>,
    tries: Vec<Try>,
    /// Screenshot mode's sample, for any pane.
    sample: Option<Card>,
    /// Programs of the agents that are installed, and their names.
    agents: Vec<(&'static str, &'static str)>,
    launchers: Vec<Launch>,
    /// The keys of New task.
    task_keys: Option<String>,
    read: Option<Instant>,
}

const READ_EVERY: Duration = Duration::from_secs(1);

/// How many conversations and other projects the page has, at most.
const MAX_TALKS: usize = 6;
const MAX_TABS: usize = 2;
const MAX_OTHERS: usize = 6;

fn resume_pane(p: &PaneRec) -> Option<String> {
    p.agent.as_ref()?;
    let (line, _) = hist::restore_line(p).filter(|l| l.1)?;
    Some(match p.cwd.as_ref().filter(|d| d.is_dir()) {
        Some(d) => format!("cd {} && {line}", crate::sidebar::quote(&d.to_string_lossy())),
        None => line,
    })
}

/// "just now", "2 h ago"; "open" for what is.
fn when(closed: Option<i64>, now: i64) -> String {
    match closed.map(|t| crate::words::ago(now - t)) {
        None => "open".into(),
        Some(t) if t == "now" => "just now".into(),
        Some(t) => t,
    }
}

/// The line that goes to `dir`.
pub(super) fn cd(dir: &Path) -> String {
    format!("cd {}", crate::sidebar::quote(&dir.to_string_lossy()))
}

/// What a pane's agent talked about, by the title it gave itself.
fn topic(p: &PaneRec, a: &hist::Agent) -> String {
    hist::clean_title(&p.title).unwrap_or_else(|| format!("{} conversation", a.kind.name()))
}

/// The projects among `entries` (the last closed first), the last worked in first: `root` says which one a folder is in. Its
/// conversations each once, but for those in `open`, which go on in a pane, and the last closed tabs that held more than a prompt
/// (`MAX_TABS` of them, so that they push no conversation out). Folders that are gone count for nothing.
fn by_project(entries: &[Entry], open: &HashSet<String>, mut root: impl FnMut(&Path) -> PathBuf) -> Vec<Past> {
    let mut seen = open.clone();
    let mut out: Vec<Past> = Vec::new();
    for e in entries {
        for p in e.panes() {
            let Some(dir) = p.cwd.as_ref().filter(|d| d.is_dir()) else { continue };
            let at = root(dir);
            let i = match out.iter().position(|o| o.root == at) {
                Some(i) => i,
                None => {
                    out.push(Past { root: at, closed: e.closed, talks: vec![] });
                    out.len() - 1
                }
            };
            if let Some((a, line)) = p.agent.as_ref().zip(resume_pane(p)).filter(|(a, _)| seen.insert(a.session.clone())) {
                out[i].talks.push(Talk { tool: Some(a.kind.id()), hue: None, title: topic(p, a), closed: Some(e.closed), tip: line.clone(), act: StartAct::Run(line) });
            }
        }
        // (A tab with one pane at its prompt is only a folder.)
        let panes = e.panes();
        if panes.len() < 2 && panes.iter().all(|p| p.command.is_empty() || p.agent.is_some()) {
            continue;
        }
        let mut roots: Vec<PathBuf> = Vec::new();
        for dir in panes.iter().filter_map(|p| p.cwd.as_ref()).filter(|d| d.is_dir()) {
            let at = root(dir);
            if !roots.contains(&at) {
                roots.push(at);
            }
        }
        for at in &roots {
            if let Some(o) = out.iter_mut().find(|o| o.root == *at).filter(|o| o.talks.iter().filter(|t| t.tool.is_none()).count() < MAX_TABS) {
                o.talks.push(Talk { tool: None, hue: None, title: tabs_said(e, &roots, at), closed: Some(e.closed), tip: "Opens again as it was".into(), act: StartAct::Reopen(e.id) });
            }
        }
    }
    out
}

/// A project's folder: the checkout `dir` is in, or `dir` itself outside any.
fn root_of(projects: &mut crate::projects::Projects, dir: &Path) -> PathBuf {
    let p = projects.place(dir);
    if p.repo { p.root } else { dir.to_path_buf() }
}

/// What closed tabs are called in the project at `here`: the program that ran in the one pane, else how many they were, and the
/// other projects (of `roots`) that come with them.
fn tabs_said(e: &Entry, roots: &[PathBuf], here: &Path) -> String {
    let panes = e.panes();
    if let [p] = panes[..] {
        return super::ident::brief(&super::ident::command_line(&p.command));
    }
    let many = if e.kind == Kind::Session && e.tabs.len() > 1 { format!("A session of {} tabs", e.tabs.len()) } else { format!("A tab with {}", crate::words::count(panes.len(), "pane")) };
    let with: Vec<String> = roots.iter().filter(|r| *r != here).filter_map(|r| Some(r.file_name()?.to_string_lossy().into_owned())).take(3).collect();
    if with.is_empty() { many } else { format!("{many}, with {}", with.join(", ")) }
}

impl STerm {
    /// Reads what there is to offer in the panes `fresh`, if it hasn't been lately (at once for one that is new).
    pub(super) fn read_start(&mut self, fresh: &[PaneId]) {
        let every = if fresh.iter().all(|id| self.start.here.contains_key(id)) { READ_EVERY } else { READ_EVERY / 10 };
        if self.start.sample.is_some() || self.start.read.is_some_and(|t| t.elapsed() < every) {
            return;
        }
        let c = &self.config;
        let agents = [(c.show_claude, "claude", "Claude Code"), (c.show_codex, "codex", "Codex"), (c.show_antigravity, "agy", "Antigravity")];
        let mut start = Start { read: Some(Instant::now()), task_keys: self.keys_for("new-branch"), ..Default::default() };
        start.agents = agents.into_iter().zip(super::setup::on_this_computer()).filter(|(a, here)| a.0 && *here).map(|(a, _)| (a.1, a.2)).collect();
        // (One whose folder is gone can't do what it was made for; the Launchpad says so.)
        let dirs = c.launchers.iter().map(|l| (l, crate::launchpad::expand(&l.dir))).filter(|(_, d)| d.as_ref().is_none_or(|d| d.is_dir()));
        start.launchers = dirs.map(|(l, dir)| Launch { id: l.id, name: l.name.clone(), tip: l.commands.join("\n"), dir }).collect();
        start.tries = self.tries();
        self.read_projects(&mut start, fresh);
        self.start = start;
    }

    /// No new pane is on show: the recent projects needn't be counted.
    pub(super) fn leave_start(&mut self) {
        if self.start.read.take().is_some() {
            self.projects.also(Vec::new());
        }
    }

    /// The projects open here, then those worked in last, for a phone that opens a pane.
    pub(super) fn recent_roots(&mut self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.projects.list().iter().map(|p| p.root.clone()).collect();
        let projects = &mut self.projects;
        for p in by_project(&self.hist.store.entries, &HashSet::new(), |d| root_of(projects, d)) {
            if !out.contains(&p.root) {
                out.push(p.root);
            }
        }
        out.truncate(16);
        out
    }

    /// The project of each of the panes `fresh`, and the others, with their conversations.
    fn read_projects(&mut self, start: &mut Start, fresh: &[PaneId]) {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let fresh: Vec<(PaneId, PathBuf)> = fresh.iter().filter_map(|id| Some((*id, self.panes.get(id)?.cwd()?))).collect();
        // The conversations that go on in a pane are gone to, not opened twice.
        let mut live: Vec<(PaneId, &PaneRec, &hist::Agent)> = self.hist.live.iter().filter(|(id, _)| self.panes.contains_key(*id)).filter_map(|(id, p)| Some((*id, p, p.agent.as_ref()?))).collect();
        live.sort_by_key(|l| l.0);
        let open: HashSet<String> = live.iter().map(|l| l.2.session.clone()).collect();
        let projects = &mut self.projects;
        let past = by_project(&self.hist.store.entries, &open, |d| root_of(projects, d));
        let lately: Vec<PathBuf> = past.iter().map(|p| p.root.clone()).collect();
        let mut going: Vec<(PathBuf, Talk)> = Vec::new();
        for (id, p, a) in live {
            let Some(dir) = &p.cwd else { continue };
            let hue = self.idents.by_pane.get(&id).and_then(|w| w.hue);
            going.push((root_of(projects, dir), Talk { tool: Some(a.kind.id()), hue, title: topic(p, a), closed: None, tip: "It goes on in a pane of this window: go there".into(), act: StartAct::Pane(id) }));
        }
        let card = |projects: &crate::projects::Projects, root: &Path, open: bool| {
            let past = past.iter().find(|p| p.root == root);
            let mine = going.iter().filter(|g| g.0 == root).map(|g| &g.1);
            let talks: Vec<Talk> = mine.chain(past.iter().flat_map(|p| &p.talks)).take(MAX_TALKS).cloned().collect();
            let info = projects.info(root).filter(|p| p.root == root && p.branch.is_some());
            let folder = || if home.as_deref() == Some(root) { "Home".to_string() } else { root.file_name().map_or_else(|| root.display().to_string(), |n| n.to_string_lossy().into_owned()) };
            Card {
                root: root.to_path_buf(),
                name: info.as_ref().map_or_else(folder, |p| p.name.clone()),
                changed: info.as_ref().filter(|p| p.counted).map(|p| p.changed),
                branch: info.and_then(|p| p.branch),
                closed: past.map(|p| p.closed).filter(|_| !open),
                talks,
            }
        };
        for (id, dir) in fresh {
            let root = root_of(projects, &dir);
            start.here.insert(id, card(projects, &root, true));
        }
        let mine: Vec<PathBuf> = start.here.values().map(|c| c.root.clone()).collect();
        let opened: Vec<PathBuf> = projects.list().iter().filter(|p| p.branch.is_some()).map(|p| p.root.clone()).collect();
        let mut roots: Vec<(PathBuf, bool)> = opened.into_iter().map(|r| (r, true)).collect();
        roots.extend(lately.into_iter().map(|r| (r, false)));
        for (root, open) in roots {
            if start.others.len() >= MAX_OTHERS {
                break;
            }
            if !mine.contains(&root) && home.as_ref() != Some(&root) && !start.others.iter().any(|c| c.root == root) {
                start.others.push(card(projects, &root, open));
            }
        }
        projects.also(start.others.iter().filter(|c| c.branch.is_some()).map(|c| c.root.clone()).collect());
    }

    /// The projects to go to: the open ones, then those worked in lately (their folder, name and branch); without the one the
    /// focused pane is in.
    pub(super) fn known_projects(&mut self) -> Vec<(PathBuf, String, Option<String>)> {
        let here = self.focused_cwd().map(|d| self.projects.place(&d).root);
        let mut out: Vec<(PathBuf, String, Option<String>)> = self.projects.list().iter().filter(|p| p.branch.is_some()).map(|p| (p.root.clone(), p.name.clone(), p.branch.clone())).collect();
        let projects = &mut self.projects;
        for past in by_project(&self.hist.store.entries, &HashSet::new(), |d| root_of(projects, d)) {
            let p = projects.place(&past.root);
            if p.repo && !out.iter().any(|o| o.0 == p.root) {
                out.push((p.root, p.name, p.branch));
            }
        }
        out.retain(|p| Some(&p.0) != here.as_ref());
        out
    }

    /// What somebody new can try, with the keys as they are bound now.
    fn tries(&self) -> Vec<Try> {
        let t = |icon, title, words, id: &str, act| Try { icon, title, words, keys: self.keys_for(id), act };
        vec![
            t(Icon::Sparkle, "Give a task", "Say what should be done: an agent works on it on a branch in a folder of its own, and you review what it did.", "new-branch", Action::NewBranch),
            t(Icon::Search, "Find anything", "One box for files, panes, branches, past commands, settings and what was printed.", "palette", Action::OpenPalette),
            t(Icon::SplitRight, "Split the pane", "Two shells side by side, in the same folder. Alt and the arrows go from one to the other.", "split-right", Action::SplitSideBySide),
        ]
    }

    /// Screenshot mode: sample projects; `new`: what somebody who just installed it sees.
    pub(super) fn start_demo(&mut self, new: bool) {
        let mut start = sample(new);
        (start.tries, start.task_keys) = (self.tries(), self.keys_for("new-branch"));
        self.start = start;
    }

    pub(super) fn start_act(&mut self, pane: PaneId, act: StartAct) {
        match act {
            StartAct::Run(line) => {
                if let Some(p) = self.panes.get(&pane).filter(|p| p.at_empty_prompt()) {
                    p.write(format!("{}\r", line.chars().filter(|c| !c.is_control()).collect::<String>()).into_bytes());
                }
                self.hist.typed();
            }
            StartAct::Launcher(id) => self.launch_op(id, crate::launchpad::Op::Run),
            StartAct::Reopen(id) => self.history_op(id, hist::Op::Restore),
            StartAct::Pane(id) => {
                self.focus_pane(id);
            }
            StartAct::Do(a) => {
                let ctx = self.ctx.clone();
                self.do_action(a, &ctx);
            }
            StartAct::Never => {
                self.config.start_page = false;
                self.zoom_hud = Some(("Off: Settings → Appearance has it".into(), Instant::now()));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------- the page

/// No wider than this, so that what a row says and when it was are read together.
const WIDE: f32 = 720.0;
/// A row, a section's title with the room under it, a button, and the room between two sections.
const ROW: f32 = 32.0;
const TITLE: f32 = 32.0;
const BUTTON: f32 = 36.0;
const GAP: f32 = 22.0;
const TRY_H: f32 = 66.0;

/// How many conversations and how many other projects there is room for in `h`, beside what else is there (`rest`): the
/// conversations first, but not the last one before the first project.
fn share(h: f32, rest: f32, talks: usize, others: usize) -> (usize, usize) {
    let high = |t: usize, o: usize| rest + [t, o].into_iter().filter(|n| *n > 0).map(|n| TITLE + ROW * n as f32 + GAP).sum::<f32>();
    let (mut t, mut o) = (0, 0);
    loop {
        let more = [(t + 1, o), (t, o + 1)].map(|(t, o)| t <= talks && o <= others && high(t, o) <= h);
        match more {
            [true, false] => t += 1,
            [false, true] => o += 1,
            // (Three conversations before the first project, then two of them to one.)
            [true, true] if t < 3 || t < 3 + 2 * o => t += 1,
            [true, true] => o += 1,
            _ => return (t, o),
        }
    }
}

/// Draws the page in the pane at `at`, from `top` (under its prompt) down; only what there is room for. Returns what was
/// clicked: nothing unless the pane is `focused`, as the first click in another pane only gives it the keyboard.
pub(super) fn paint(ui: &mut egui::Ui, look: &Look, at: &Place, top: f32, keys: Option<&str>, start: &Start, focused: bool) -> Option<StartAct> {
    let here = start.here.get(&at.id).or(start.sample.as_ref())?;
    // Its two edges are as far from the pane's as the prompt is.
    let room = Rect::from_min_max(pos2(at.origin.x, top + 12.0), pos2(at.body.max.x - (at.origin.x - at.body.min.x).max(16.0), at.body.max.y - 16.0));
    if room.width() < 280.0 || room.height() < 100.0 {
        return None;
    }
    // In by a fade once the pane has stood empty for a moment, so that a tab that is typed into at once shows nothing.
    let id = Id::new(("s-term-start", at.id));
    let now = ui.input(|i| i.time);
    let since = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || now));
    let t = ((now - since) as f32 - 0.25) / 0.2;
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    if t <= 0.0 {
        return None;
    }
    let opacity = ui.opacity();
    ui.multiply_opacity(t.min(1.0));
    let act = page(ui, look, room, id, keys, start, here, if focused { CLICK } else { Sense::hover() });
    ui.set_opacity(opacity);
    act
}

/// The page in `room`, its left edge under the prompt's.
#[allow(clippy::too_many_arguments)]
fn page(ui: &egui::Ui, look: &Look, room: Rect, id: Id, keys: Option<&str>, start: &Start, here: &Card, sense: Sense) -> Option<StartAct> {
    let w = room.width().min(WIDE);
    let (x, now) = (room.min.x, hist::now());
    let others: Vec<&Card> = start.others.iter().filter(|c| c.root != here.root).collect();
    let new = here.talks.is_empty() && others.is_empty() && start.launchers.is_empty();
    let mut act = None;

    // ---- what can be started: the agents, a task, this project's launchers
    let mut offers: Vec<Offer> = start.agents.iter().map(|(bin, name)| Offer { tool: Some(bin), icon: Icon::Terminal, label: name.to_string(), keys: None, tip: format!("Starts {name} in this folder"), act: StartAct::Run(bin.to_string()) }).collect();
    if !new {
        offers.push(Offer { tool: None, icon: Icon::Sparkle, label: "New task".into(), keys: start.task_keys.clone(), tip: "Say what should be done, and an agent starts on it, on a branch of its own".into(), act: StartAct::Do(Action::NewBranch) });
        offers.extend(start.launchers.iter().filter(|l| l.dir.as_ref().is_none_or(|d| d.starts_with(&here.root))).take(3).map(|l| Offer { tool: None, icon: Icon::PlaySolid, label: l.name.clone(), keys: None, tip: l.tip.clone(), act: StartAct::Launcher(l.id) }));
    }
    let places = flow(ui, w, &offers);
    let started = if offers.is_empty() { 0.0 } else { TITLE + places.last().map_or(0.0, |r| r.max.y) + GAP };
    let tries = if new { start.tries.len() } else { 0 };
    let (mut talks, projects) = share(room.height() - 16.0, started, here.talks.len(), others.len());
    if talks == 0 && !offers.is_empty() {
        // (A small pane: what can be gone on with is worth more than all that can be started; one line of that stays.)
        talks = share(room.height() - 16.0, TITLE + BUTTON, here.talks.len(), 0).0;
    }

    let mut y = room.min.y;
    let title = |y: &mut f32, s: &str| {
        look::text_cut(ui.painter(), pos2(x, *y + 10.0), s, look::ui(15.0, W::SemiBold), look.ink1, w);
        *y += TITLE;
    };
    // (What lights up reaches a little past the words, which stand under the prompt.)
    let line = |y: f32| Rect::from_min_max(pos2(x - 8.0, y), pos2(x + w, y + ROW));

    if talks > 0 {
        title(&mut y, "Go on with");
        for (i, t) in here.talks.iter().take(talks).enumerate() {
            if talk(ui, look, line(y), t, now, id.with(("talk", i)), sense) {
                act = Some(t.act.clone());
            }
            y += ROW;
        }
        y += GAP;
    }
    if !offers.is_empty() && y + TITLE + BUTTON <= room.max.y {
        title(&mut y, "Start");
        for (i, (o, r)) in offers.iter().zip(&places).enumerate() {
            let r = r.translate(vec2(x, y));
            if r.max.y <= room.max.y && offer(ui, look, r, o, id.with(("start", i)), sense) {
                act = Some(o.act.clone());
            }
        }
        y += started - TITLE;
    }
    if projects > 0 {
        title(&mut y, "Other projects");
        for (i, c) in others.iter().take(projects).enumerate() {
            if other(ui, look, line(y), c, now, id.with(("other", i)), sense) {
                act = Some(StartAct::Run(cd(&c.root)));
            }
            y += ROW;
        }
        y += GAP;
    }
    if tries > 0 && y + TITLE + TRY_H <= room.max.y {
        title(&mut y, "Three things to try");
        for (i, t) in start.tries.iter().enumerate() {
            // (As high as its words: one line or two.)
            let mut job = egui::text::LayoutJob::simple(t.words.to_string(), look::ui(12.5, W::Regular), look.ink2, w - 38.0);
            job.wrap.max_rows = 2;
            let words = ui.painter().layout_job(job);
            let h = 27.0 + words.size().y + 9.0;
            if y + h <= room.max.y && try_row(ui, look, Rect::from_min_size(pos2(x - 8.0, y), vec2(w + 8.0, h)), t, words, id.with(("try", i)), sense) {
                act = Some(StartAct::Do(t.act));
            }
            y += h + 6.0;
        }
        y += GAP - 8.0;
    }
    if y + 16.0 <= room.max.y && foot(ui, look, pos2(x, y + 6.0), w - 60.0, keys, id, sense) {
        act = Some(StartAct::Never);
    }
    act
}

/// The last line, its left end at `at`: that one may simply type, and the way to have no offers. True when that was clicked.
fn foot(ui: &egui::Ui, look: &Look, at: Pos2, w: f32, keys: Option<&str>, id: Id, sense: Sense) -> bool {
    let p = ui.painter();
    let says = keys.map_or("Or just type".to_string(), |k| format!("Or just type. {k} finds anything"));
    let r = look::text_cut(p, at, &says, look::ui(12.5, W::Regular), look.ink3, w);
    let hide = Rect::from_min_size(pos2(r.max.x + 12.0, at.y - 10.0), vec2(34.0, 20.0));
    let resp = ui.interact(hide, id.with("hide"), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Hide"));
    p.text(hide.center(), Align2::CENTER_CENTER, "Hide", look::ui(12.5, W::Medium), if resp.hovered() && sense.click { look.ink1 } else { look.ink3 });
    resp.on_hover_cursor(if sense.click { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Text }).on_hover_text("Don't show this in new panes").clicked()
}

/// What a row does under the pointer: it lights up, with the hand. Returns the response, and how lit it is.
fn lit(ui: &egui::Ui, look: &Look, r: Rect, name: &str, id: Id, sense: Sense) -> (egui::Response, f32) {
    let resp = ui.interact(r, id, sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let on = resp.hovered() && sense.click;
    let hot = ui.ctx().animate_bool_with_time(id, on, 0.08);
    if hot > 0.0 {
        ui.painter().rect_filled(r, 8.0, look.raised2.gamma_multiply(hot));
    }
    if on {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (resp, hot)
}

/// A conversation (or closed tabs) in `r`: its agent's tile, in its colour while it is open, and what it is about; at the right when it
/// was, or what a click does while the pointer is on it.
fn talk(ui: &egui::Ui, look: &Look, r: Rect, t: &Talk, now: i64, id: Id, sense: Sense) -> bool {
    let (resp, hot) = lit(ui, look, r, &t.title, id, sense);
    let (p, y) = (ui.painter(), r.center().y);
    let c = pos2(r.min.x + 18.0, y);
    match t.tool {
        Some(tool) => look::tile(p, look, tool, t.hue.unwrap_or(look.ink3), t.hue.is_none(), c, 20.0),
        None => icons::draw(p, Icon::History, icons::center_rect(c, 15.0), look.ink3),
    }
    let verb = match t.act {
        StartAct::Pane(_) => "Go there",
        StartAct::Reopen(_) => "Open again",
        _ => "Go on",
    };
    let word = if hot > 0.5 { verb.to_string() } else { when(t.closed, now) };
    let right = p.text(pos2(r.max.x - 8.0, y), Align2::RIGHT_CENTER, word, look::ui(12.5, W::Regular), crate::theme::lerp_color(look.ink3, look.ink1, hot)).min.x;
    look::text_cut(p, pos2(r.min.x + 38.0, y), &t.title, look::ui(13.0, W::Medium), look.ink1, right - r.min.x - 54.0);
    resp.on_hover_text(&t.tip).clicked()
}

/// Another project in `r`, quietly: its name, its branch, what isn't committed there, and when it was last worked in.
fn other(ui: &egui::Ui, look: &Look, r: Rect, c: &Card, now: i64, id: Id, sense: Sense) -> bool {
    let (resp, hot) = lit(ui, look, r, &c.name, id, sense);
    let (p, y, font) = (ui.painter(), r.center().y, || look::ui(12.5, W::Regular));
    icons::draw(p, Icon::Folder, icons::center_rect(pos2(r.min.x + 18.0, y), 15.0), look.ink3);
    let word = if hot > 0.5 { "Go there".to_string() } else { when(c.closed, now) };
    let mut right = p.text(pos2(r.max.x - 8.0, y), Align2::RIGHT_CENTER, word, font(), crate::theme::lerp_color(look.ink3, look.ink1, hot)).min.x.min(r.max.x - 70.0);
    if let Some(n) = c.changed.filter(|n| *n > 0) {
        right = p.text(pos2(right - 16.0, y), Align2::RIGHT_CENTER, crate::words::count(n, "change"), font(), look.ink3).min.x;
    }
    let end = right - 16.0;
    let name = look::text_cut(p, pos2(r.min.x + 38.0, y), &c.name, look::ui(13.0, W::Medium), crate::theme::lerp_color(look.ink2, look.ink1, hot), (end - r.min.x - 38.0).min(280.0)).max.x;
    if let Some(b) = c.branch.as_ref().filter(|_| end - name > 60.0) {
        icons::draw(p, Icon::Git, icons::center_rect(pos2(name + 18.0, y), 12.0), look.ink3);
        look::text_cut(p, pos2(name + 28.0, y), b, font(), look.ink3, end - name - 28.0);
    }
    let line = cd(&c.root);
    resp.on_hover_text(line).clicked()
}

/// Something to try in `r`: what, its keys, and what it is good for.
fn try_row(ui: &egui::Ui, look: &Look, r: Rect, t: &Try, words: std::sync::Arc<egui::Galley>, id: Id, sense: Sense) -> bool {
    let (resp, _) = lit(ui, look, r, t.title, id, sense);
    let p = ui.painter();
    icons::draw(p, t.icon, icons::center_rect(pos2(r.min.x + 18.0, r.min.y + 16.0), 16.0), look.accent);
    let x = r.min.x + 38.0;
    let name = look::text_cut(p, pos2(x, r.min.y + 16.0), t.title, look::ui(13.0, W::SemiBold), look.ink1, r.max.x - x - 8.0);
    if let Some(k) = &t.keys {
        let w = p.layout_no_wrap(k.clone(), look::mono(11.0), look.ink2).size().x + 12.0;
        if name.max.x + 12.0 + w <= r.max.x {
            look::key_hint(p, look, pos2(name.max.x + 12.0 + w, r.min.y + 16.0), k, 20.0);
        }
    }
    p.galley(pos2(x, r.min.y + 27.0), words, look.ink2);
    resp.clicked()
}

/// A button that says what it starts.
struct Offer {
    tool: Option<&'static str>,
    icon: Icon,
    label: String,
    keys: Option<String>,
    tip: String,
    act: StartAct,
}

impl Offer {
    fn width(&self, ui: &egui::Ui) -> f32 {
        let wide = |s: &str, f: egui::FontId| ui.painter().layout_no_wrap(s.to_string(), f, Color32::WHITE).size().x;
        wide(&self.label, look::ui(13.0, W::Medium)) + 52.0 + self.keys.as_ref().map_or(0.0, |k| wide(k, look::mono(11.0)) + 18.0)
    }
}

/// Where buttons stand side by side in `w`, on further lines when they don't fit: from (0, 0) on.
fn flow(ui: &egui::Ui, w: f32, offers: &[Offer]) -> Vec<Rect> {
    let mut at = Pos2::ZERO;
    offers.iter().map(|o| {
        let wide = o.width(ui).min(w);
        if at.x > 0.0 && at.x + wide > w {
            at = pos2(0.0, at.y + BUTTON + 8.0);
        }
        let r = Rect::from_min_size(at, vec2(wide, BUTTON));
        at.x = r.max.x + 8.0;
        r
    }).collect()
}

fn offer(ui: &egui::Ui, look: &Look, r: Rect, o: &Offer, id: Id, sense: Sense) -> bool {
    let resp = ui.interact(r, id, sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &o.label));
    let on = resp.hovered() && sense.click;
    let hot = ui.ctx().animate_bool_with_time(id, on, 0.08);
    let p = ui.painter();
    p.rect(r, 9.0, crate::theme::lerp_color(look.raised, look.raised2, hot), Stroke::new(1.0_f32, look.line));
    let c = pos2(r.min.x + 20.0, r.center().y);
    match o.tool {
        Some(tool) => drop(crate::usage_ui::tool_glyph(tool, p, c, 6.0, look.ink2, 0.0)),
        None => icons::draw(p, o.icon, icons::center_rect(c, 14.0), look.ink2),
    }
    let end = o.keys.as_ref().map_or(r.max.x, |k| look::key_hint(p, look, pos2(r.max.x - 8.0, r.center().y), k, 20.0).min.x);
    look::text_cut(p, pos2(r.min.x + 38.0, r.center().y), &o.label, look::ui(13.0, W::Medium), look.ink1, end - r.min.x - 46.0);
    if on {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(&o.tip).clicked()
}

/// The sample page of the screenshots and the tests; `new`: what somebody who just installed S-term sees.
fn sample(new: bool) -> Start {
    let now = hist::now();
    let (h, d) = (3600, 86400);
    let talk = |tool: &'static str, title: &str, ago: Option<i64>| Talk { tool: Some(tool), hue: ago.is_none().then(|| crate::theme::agent_hue(&crate::theme::preset("neon"), 0)), title: title.into(), closed: ago.map(|s| now - s), tip: format!("{tool} --resume …"), act: if ago.is_none() { StartAct::Pane(1) } else { StartAct::Run(format!("echo {tool}")) } };
    let card = |name: &str, branch: &str, changed: usize, ago: Option<i64>, talks: Vec<Talk>| Card { root: format!("/home/user/code/{name}").into(), name: name.into(), branch: (!branch.is_empty()).then(|| branch.to_string()), changed: Some(changed), closed: ago.map(|s| now - s), talks };
    let agents = vec![("claude", "Claude Code"), ("codex", "Codex"), ("agy", "Antigravity")];
    if new {
        return Start { agents, sample: Some(card("Home", "", 0, None, vec![])), ..Default::default() };
    }
    let tabs = Talk { tool: None, hue: None, title: "A session of 3 tabs, with s-term".into(), closed: Some(now - d), tip: String::new(), act: StartAct::Reopen(0) };
    let launch = |id, name: &str| Launch { id, name: name.into(), tip: name.into(), dir: None };
    Start {
        agents,
        sample: Some(card("tesi-attention", "feat/reranker", 5, None, vec![talk("claude", "Rerank with squared attention weights", None), talk("codex", "Why does the loss go up after epoch 12?", Some(2 * h)), tabs, talk("claude", "Write the related work section", Some(3 * d)), talk("agy", "Plot the ablation as one figure", Some(5 * d))])),
        others: vec![card("guitarra-tuner", "main", 4, None, vec![]), card("s-term", "night", 0, Some(3 * h), vec![]), card("apuntes", "main", 1, Some(d), vec![]), card("s-study", "main", 0, Some(4 * d), vec![]), card("web-del-trio", "gh-pages", 0, Some(6 * d), vec![])],
        launchers: vec![launch(1, "Dev server"), launch(2, "Train on the small set")],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Vec2;
    use crate::history::{Agent, AgentKind, Layout, PaneRec, TabRec};

    fn entry(cwd: &str, agent: Option<&str>) -> Entry {
        let agent = agent.map(|s| Agent { kind: AgentKind::Claude, session: s.into() });
        let command = if agent.is_some() { vec!["claude".into()] } else { vec!["vim".into(), "a b".into()] };
        Entry { tabs: vec![TabRec { layout: Layout::Pane(PaneRec { cwd: Some(cwd.into()), agent, command, ..Default::default() }), focus: 0, title: None }], ..Default::default() }
    }

    /// Closed tabs are named by what one can't see where one is: the other projects that come with them.
    #[test]
    fn closed_tabs_say_what_comes_with_them() {
        let tab = |d: &str| entry(d, None).tabs.remove(0);
        let roots = ["/srv/tesi-attention", "/srv/s-term"].map(PathBuf::from);
        let e = Entry { kind: Kind::Session, tabs: vec![tab("/srv/tesi-attention"), tab("/srv/s-term"), tab("/srv/s-term")], ..Default::default() };
        assert_eq!(tabs_said(&e, &roots, &roots[0]), "A session of 3 tabs, with s-term");
        assert_eq!(tabs_said(&e, &roots[..1], &roots[0]), "A session of 3 tabs");
        assert!(tabs_said(&entry("/srv/s-term", None), &roots, &roots[1]).starts_with("vim "));
    }

    /// The page's own frame, `size` large: what a click at `at` does, and that nothing is drawn outside the page.
    fn page_at(start: &Start, size: Vec2, at: Option<Pos2>, sense: Sense) -> (Option<StartAct>, Vec<(String, Rect)>) {
        use egui::{Event, PointerButton, RawInput};
        let ctx = egui::Context::default();
        let mut fonts = s_style::fonts::definitions();
        s_style::fonts::add_weights(&mut fonts);
        ctx.set_fonts(fonts);
        let look = Look::default();
        let room = Rect::from_min_size(pos2(20.0, 60.0), size);
        let button = |pos: Pos2, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        let (mut act, mut words) = (None, Vec::new());
        for step in 0..4 {
            let events = match (step, at) {
                (1, Some(p)) => vec![Event::PointerMoved(p)],
                (2, Some(p)) => vec![button(p, true)],
                (3, Some(p)) => vec![button(p, false)],
                _ => vec![],
            };
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size + vec2(40.0, 80.0))), events, ..Default::default() };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
                    let here = start.sample.as_ref().unwrap();
                    act = page(ui, &look, room, Id::new("page"), Some("Ctrl+Shift+P"), start, here, sense).or(act.take());
                });
            });
            words = out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) if !t.galley.job.text.trim().is_empty() => Some((t.galley.job.text.clone(), t.visual_bounding_rect())), _ => None }).collect();
            for (w, r) in &words {
                // (The tips over it are egui's.)
                assert!(at.is_some() || room.expand(9.0).contains_rect(*r), "{w:?} at {r:?} in {size:?}");
            }
        }
        (act, words)
    }

    const SIZES: [Vec2; 7] = [vec2(300.0, 110.0), vec2(420.0, 240.0), vec2(600.0, 300.0), vec2(700.0, 420.0), vec2(900.0, 640.0), vec2(1270.0, 860.0), vec2(1600.0, 1100.0)];

    /// Whatever the pane's size, it starts with what can be gone on with and never says the project one is in; the things to try are
    /// only for who has nothing else here.
    #[test]
    fn the_page_begins_with_what_helps_to_begin() {
        for new in [false, true] {
            let start = Start { tries: vec![Try { icon: Icon::Search, title: "Find anything", words: "One box for files, panes, branches, past commands, settings and what was printed.", keys: Some("Ctrl+Shift+P".into()), act: Action::OpenPalette }], ..sample(new) };
            for size in SIZES {
                let (_, words) = page_at(&start, size, None, CLICK);
                assert!(!words.iter().any(|w| w.0.contains("tesi-attention") || w.0 == "Home"), "{size:?}");
                assert_eq!(words.first().map(|w| w.0.as_str()), Some(if new || size.y < 120.0 { "Start" } else { "Go on with" }), "{size:?}");
            }
            let (_, words) = page_at(&start, vec2(1270.0, 860.0), None, CLICK);
            assert_eq!(words.iter().any(|w| w.0 == "guitarra-tuner"), !new);
            assert_eq!(words.iter().any(|w| w.0 == "Find anything"), new);
        }
        // Somebody with history but no other project has nothing to try pushed on them.
        let start = Start { others: vec![], launchers: vec![], tries: sample(true).tries, ..sample(false) };
        assert!(!page_at(&start, vec2(1270.0, 860.0), None, CLICK).1.iter().any(|w| w.0.contains("things to try")));
    }

    /// A row does what it says, with the keyboard in the pane; without, the click only gives it that.
    #[test]
    fn a_click_types_what_its_row_says() {
        let (start, size) = (sample(false), vec2(1270.0, 860.0));
        let (_, words) = page_at(&start, size, None, CLICK);
        let on = |what: &str| words.iter().find(|w| w.0.starts_with(what)).unwrap().1.center();
        for (what, act) in [
            ("s-term", StartAct::Run(cd(Path::new("/home/user/code/s-term")))),
            ("Why does", StartAct::Run("echo codex".into())),
            ("Rerank", StartAct::Pane(1)),
            ("A session", StartAct::Reopen(0)),
            ("Codex", StartAct::Run("codex".into())),
            ("New task", StartAct::Do(Action::NewBranch)),
            ("Dev server", StartAct::Launcher(1)),
            ("Hide", StartAct::Never),
        ] {
            assert_eq!(page_at(&start, size, Some(on(what)), CLICK).0, Some(act), "{what}");
            assert_eq!(page_at(&start, size, Some(on(what)), Sense::hover()).0, None, "{what}");
        }
    }

    #[test]
    fn a_launcher_of_another_project_isnt_offered() {
        let dir = |d: &str| Some(PathBuf::from("/home/user/code").join(d));
        let launch = |id, name: &str, dir| Launch { id, name: name.into(), tip: String::new(), dir };
        let start = Start { launchers: vec![launch(1, "Mine", dir("tesi-attention/web")), launch(2, "Theirs", dir("s-term"))], ..sample(false) };
        let (_, words) = page_at(&start, vec2(1270.0, 860.0), None, CLICK);
        assert!(words.iter().any(|w| w.0 == "Mine") && !words.iter().any(|w| w.0 == "Theirs"));
    }

    #[test]
    fn conversations_come_before_projects_when_there_is_little_room() {
        let h = |t: usize, o: usize| [t, o].iter().filter(|n| **n > 0).map(|n| TITLE + ROW * *n as f32 + GAP).sum::<f32>();
        assert_eq!(share(2000.0, 0.0, 6, 6), (6, 6));
        assert_eq!(share(h(3, 0), 0.0, 6, 6), (3, 0));
        assert_eq!(share(h(3, 1), 0.0, 6, 6), (3, 1));
        assert_eq!(share(h(3, 1), 100.0, 6, 6), (2, 0));
        assert_eq!((share(h(0, 2), 0.0, 0, 6), share(10.0, 0.0, 6, 6)), ((0, 2), (0, 0)));
    }

    /// The conversations of a project come together whatever folder of it they were in, the last first and each once; one that
    /// goes on in a pane isn't offered to be opened again.
    #[test]
    fn the_history_is_told_by_project() {
        let base = std::env::temp_dir().join(format!("s-term-start-projects-{}", std::process::id()));
        for d in ["app/src", "notes"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let e = |d: &str, session: Option<&str>, closed: i64| Entry { closed, ..entry(&base.join(d).to_string_lossy(), session) };
        let entries = [e("app/src", Some("aa-1"), 90), e("gone", Some("aa-9"), 80), e("notes", None, 70), e("app", Some("aa-2"), 60), e("app", Some("aa-1"), 50), e("app", Some("aa-3"), 40)];
        let app = base.join("app");
        let past = by_project(&entries, &HashSet::from(["aa-3".to_string()]), |d| if d.starts_with(&app) { app.clone() } else { d.to_path_buf() });
        assert_eq!(past.iter().map(|p| (p.root.clone(), p.closed, p.talks.len())).collect::<Vec<_>>(), [(app.clone(), 90, 2), (base.join("notes"), 70, 1)]);
        assert!(past[0].talks[0].tip.ends_with("claude --resume aa-1") && past[0].talks[1].tip.ends_with("claude --resume aa-2"));
        assert!(past[1].talks[0].title.starts_with("vim "));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_conversation_goes_on_from_any_folder() {
        let dir = std::env::temp_dir().join(format!("s-term start {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_string_lossy().into_owned();
        let resume = |e: &Entry| resume_pane(e.panes()[0]);
        assert_eq!(resume(&entry(&d, Some("0a1b-2c"))).unwrap(), format!("cd {} && claude --resume 0a1b-2c", crate::sidebar::quote(&d)));
        assert!(crate::sidebar::quote(&d).starts_with('\''), "a folder with a space is quoted");
        assert_eq!(resume(&entry("/no/such/folder", Some("0a1b-2c"))).unwrap(), "claude --resume 0a1b-2c");
        assert_eq!(resume(&entry(&d, None)), None, "a program isn't run again by itself");
        assert_eq!(resume(&entry(&d, Some("x; rm -rf ~"))), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
