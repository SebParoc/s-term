//! What a new pane offers until something is typed into it. With room for it, a page under the prompt: the project the pane
//! is in, with the agents to start there and its last conversations, then the other projects as cards, the open ones and those
//! worked in lately (from the History), each with its branch, what isn't committed and what was talked about last; for
//! somebody new, three things to try instead. In a small pane, a short form: agents, conversations, folders, launchers.
//! Every click only types what one would type oneself (`cd …`, `claude --resume …`), so what it did is in view. Off with
//! `Config::start_page`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Id, Pos2, Rect, Sense, Stroke};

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

struct Row {
    tool: Option<&'static str>,
    icon: Icon,
    label: String,
    detail: String,
    tip: String,
    act: StartAct,
}

/// A conversation of a project: closed, to go on with, or open in a pane.
#[derive(Clone)]
struct Talk {
    tool: &'static str,
    title: String,
    /// "2h ago", or "open".
    when: String,
    tip: String,
    act: StartAct,
}

/// A project on the page.
struct Card {
    root: PathBuf,
    name: String,
    /// Its folder, from home.
    path: String,
    /// None outside a repository.
    branch: Option<String>,
    /// None while git hasn't said.
    changed: Option<usize>,
    lines: (u32, u32),
    /// When it was last worked in: "open", "2h ago".
    when: String,
    talks: Vec<Talk>,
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
    cards: Vec<Card>,
    tries: Vec<Try>,
    /// Screenshot mode's sample, for any pane.
    sample: Option<Card>,
    /// Programs of the agents that are installed, and their names.
    agents: Vec<(&'static str, &'static str)>,
    talks: Vec<Row>,
    folders: Vec<Row>,
    launchers: Vec<Row>,
    read: Option<Instant>,
}

const ROW: f32 = 28.0;
const READ_EVERY: Duration = Duration::from_secs(1);

/// How many projects the page has, at most.
const MAX_CARDS: usize = 12;

/// The line that goes on with `e`'s conversation from any folder, when it is a single pane's.
fn resume(e: &Entry) -> Option<String> {
    let [p] = e.panes()[..] else { return None };
    resume_pane(p)
}

fn resume_pane(p: &PaneRec) -> Option<String> {
    p.agent.as_ref()?;
    let (line, _) = hist::restore_line(p).filter(|l| l.1)?;
    Some(match p.cwd.as_ref().filter(|d| d.is_dir()) {
        Some(d) => format!("cd {} && {line}", crate::sidebar::quote(&d.to_string_lossy())),
        None => line,
    })
}

fn ago_words(closed: i64) -> String {
    match hist::ago(closed) {
        now if now == "now" => "just now".to_string(),
        t => format!("{t} ago"),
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
/// conversations each once, but for those in `open`, which go on in a pane. Folders that are gone count for nothing.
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
                out[i].talks.push(Talk { tool: a.kind.id(), title: topic(p, a), when: ago_words(e.closed), tip: line.clone(), act: StartAct::Run(line) });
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

/// A session's two parts: the folders its panes were in, then how many tabs it had and when it closed.
fn session_words(e: &Entry, ago: &str) -> (String, String) {
    (e.describe().1, format!("{} · {ago}", hist::plural(e.tabs.len(), "tab")))
}

impl STerm {
    /// Reads what there is to offer in the panes `fresh`, if it hasn't been lately (at once for one that is new).
    pub(super) fn read_start(&mut self, fresh: &[PaneId]) {
        let every = if fresh.iter().all(|id| self.start.here.contains_key(id)) { READ_EVERY } else { READ_EVERY / 10 };
        if self.start.sample.is_some() || self.start.read.is_some_and(|t| t.elapsed() < every) {
            return;
        }
        // Started from the desktop, S-term may not have the shell's PATH: a tool that was used here counts too.
        let paths: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        let (claude, codex, agy) = super::setup::installed();
        let c = &self.config;
        let agents = [(c.show_claude, claude, "claude", "Claude Code"), (c.show_codex, codex, "codex", "Codex"), (c.show_antigravity, agy, "agy", "Antigravity")];
        let mut start = Start { read: Some(Instant::now()), ..Default::default() };
        start.agents = agents.into_iter().filter(|a| a.0 && (a.1 || paths.iter().any(|d| d.join(a.2).is_file()))).map(|a| (a.2, a.3)).collect();
        for e in self.hist.store.entries.iter() {
            let (label, detail) = e.describe();
            let ago = ago_words(e.closed);
            if let Some(line) = resume(e) {
                let tool = e.panes()[0].agent.as_ref().map(|a| a.kind.id());
                start.talks.push(Row { tool, icon: Icon::History, label, detail: ago, tip: format!("{detail}\n{line}"), act: StartAct::Run(line) });
            } else if e.kind == Kind::Session {
                // Its folders name it, as they do in the History panel; how much it was comes after.
                let (label, detail) = session_words(e, &ago);
                start.talks.push(Row { tool: None, icon: Icon::History, tip: format!("{label}\nOpens its tabs again"), label, detail, act: StartAct::Reopen(e.id) });
            }
            if start.talks.len() >= 5 {
                break;
            }
        }
        start.folders = self.recent_folders().into_iter().take(5).map(|d| {
            let line = cd(&d);
            let place = super::branches::tilde(&d);
            let (up, name) = place.rsplit_once('/').unwrap_or(("", &place));
            Row { tool: None, icon: Icon::Folder, label: name.to_string(), detail: up.to_string(), tip: line.clone(), act: StartAct::Run(line) }
        }).collect();
        // (One whose folder is gone can't do what it was made for; the Launchpad says so.)
        start.launchers = c.launchers.iter().filter(|l| crate::launchpad::expand(&l.dir).is_none_or(|d| d.is_dir())).take(4).map(|l| Row { tool: None, icon: Icon::PlaySolid, label: l.name.clone(), detail: String::new(), tip: l.commands.join("\n"), act: StartAct::Launcher(l.id) }).collect();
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
            going.push((root_of(projects, dir), Talk { tool: a.kind.id(), title: topic(p, a), when: "open".into(), tip: "It goes on in a pane of this window: go there".into(), act: StartAct::Pane(id) }));
        }
        let card = |projects: &crate::projects::Projects, root: &Path, when: Option<&str>| {
            let past = past.iter().find(|p| p.root == root);
            let mine = going.iter().filter(|g| g.0 == root).map(|g| &g.1);
            let talks: Vec<Talk> = mine.chain(past.iter().flat_map(|p| &p.talks)).take(5).cloned().collect();
            let info = projects.info(root).filter(|p| p.root == root && p.branch.is_some());
            let folder = || if home.as_deref() == Some(root) { "Home".to_string() } else { root.file_name().map_or_else(|| root.display().to_string(), |n| n.to_string_lossy().into_owned()) };
            Card {
                root: root.to_path_buf(),
                name: info.as_ref().map_or_else(folder, |p| p.name.clone()),
                path: crate::launchpad::tilde(root),
                changed: info.as_ref().filter(|p| p.counted).map(|p| p.changed),
                lines: info.as_ref().map_or((0, 0), |p| (p.adds, p.dels)),
                branch: info.and_then(|p| p.branch),
                when: when.map(String::from).or(past.map(|p| ago_words(p.closed))).unwrap_or_default(),
                talks,
            }
        };
        for (id, dir) in fresh {
            let root = root_of(projects, &dir);
            start.here.insert(id, card(projects, &root, Some("open")));
        }
        let mine: Vec<PathBuf> = start.here.values().map(|c| c.root.clone()).collect();
        let opened: Vec<PathBuf> = projects.list().iter().filter(|p| p.branch.is_some()).map(|p| p.root.clone()).collect();
        let mut roots: Vec<(PathBuf, bool)> = opened.into_iter().map(|r| (r, true)).collect();
        roots.extend(lately.into_iter().map(|r| (r, false)));
        for (root, open) in roots {
            if start.cards.len() >= MAX_CARDS {
                break;
            }
            if !mine.contains(&root) && home.as_ref() != Some(&root) && !start.cards.iter().any(|c| c.root == root) {
                start.cards.push(card(projects, &root, open.then_some("open")));
            }
        }
        projects.also(start.cards.iter().filter(|c| c.branch.is_some()).map(|c| c.root.clone()).collect());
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
            t(Icon::Sparkle, "Start a task", "Say what should be done: an agent works on it on a branch in a folder of its own, and you review what it did.", "new-branch", Action::NewBranch),
            t(Icon::Search, "Find anything", "One box for files, panes, branches, past commands, settings and what was printed.", "palette", Action::OpenPalette),
            t(Icon::SplitRight, "Split the pane", "Two shells side by side, in the same folder. Alt and the arrows go from one to the other.", "split-right", Action::SplitSideBySide),
        ]
    }

    /// Screenshot mode: sample projects; `new`: what somebody who just installed it sees.
    pub(super) fn start_demo(&mut self, new: bool) {
        let mut start = sample(new);
        start.tries = self.tries();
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

/// One row in `r`. Only its icon and words are clickable, with a little room around them: the rest of the pane is for giving
/// it the keyboard. With `sense` a hover (the pane doesn't have the keyboard yet), the click goes through to the pane.
fn row(ui: &egui::Ui, look: &Look, r: Rect, w: &Row, id: Id, sense: Sense) -> bool {
    let wide = |s: &str, font: egui::FontId| ui.painter().layout_no_wrap(s.to_string(), font, look.ink1).size().x;
    let dw = if w.detail.is_empty() { 0.0 } else { (wide(&w.detail, look::ui(12.0, W::Regular)) + 10.0).min(r.width() * 0.45) };
    let r = r.with_max_x((r.min.x + 34.0 + wide(&w.label, look::ui(13.0, W::Medium)) + dw + 12.0).min(r.max.x));
    let resp = ui.interact(r, id, sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &w.label));
    let t = ui.ctx().animate_bool_with_time(id, resp.hovered() && sense.click, 0.08);
    let p = ui.painter();
    if t > 0.0 {
        p.rect_filled(r, 7.0, look.raised2.gamma_multiply(t));
    }
    let c = pos2(r.min.x + 16.0, r.center().y);
    match w.tool {
        Some(tool) => drop(crate::usage_ui::tool_glyph(tool, p, c, 6.0, look.ink2, 1.0)),
        None => icons::draw(p, w.icon, icons::center_rect(c, 13.0), crate::theme::lerp_color(look.ink3, look.ink1, t)),
    }
    let x = r.min.x + 34.0;
    let l = look::text_cut(p, pos2(x, r.center().y), &w.label, look::ui(13.0, W::Medium), crate::theme::lerp_color(look.ink2, look.ink1, t), r.max.x - 8.0 - x - dw);
    look::text_cut(p, pos2(l.max.x + 10.0, r.center().y), &w.detail, look::ui(12.0, W::Regular), look.ink3, r.max.x - 8.0 - l.max.x - 10.0);
    if resp.hovered() && sense.click {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(&w.tip).clicked()
}

/// Draws the offers in the pane at `at`, from `top` (under its prompt) down; only what there is room for. Returns what was
/// clicked: nothing unless the pane is `focused`, as the first click in another pane only gives it the keyboard.
pub(super) fn paint(ui: &mut egui::Ui, look: &Look, at: &Place, top: f32, keys: Option<&str>, start: &Start, focused: bool) -> Option<StartAct> {
    let sense = if focused { CLICK } else { Sense::hover() };
    let room = Rect::from_min_max(pos2(at.origin.x - 4.0, top), pos2(at.body.max.x - 16.0, at.body.max.y - 16.0));
    let here = start.here.get(&at.id).or(start.sample.as_ref());
    // The page's two edges are as far from the pane's as the prompt is.
    let full = Rect::from_min_max(pos2(at.origin.x, top + 12.0), pos2(at.body.max.x - (at.origin.x - at.body.min.x).max(16.0), room.max.y));
    let page_fits = here.is_some() && full.width() >= 600.0 && full.height() >= 300.0;
    if !page_fits && (room.width() < 300.0 || room.height() < 120.0 || (start.agents.is_empty() && start.talks.is_empty() && start.folders.is_empty() && start.launchers.is_empty())) {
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
    if let Some(here) = here.filter(|_| page_fits) {
        let act = page(ui, look, full, id, keys, start, here, sense);
        ui.set_opacity(opacity);
        return act;
    }
    let mut act = None;
    let wide = room.width().min(760.0);
    let two = wide >= 560.0;
    let col = if two { (wide - 24.0) / 2.0 } else { wide };
    let mut y = room.min.y;

    // ---- an agent, here
    let mut x = room.min.x;
    if !start.agents.is_empty() {
        look::overline(ui.painter(), pos2(x + 8.0, y + 8.0), "Start here", look.ink3, col);
        y += 24.0;
    }
    for (bin, name) in &start.agents {
        let w = ui.painter().layout_no_wrap(name.to_string(), look::ui(13.0, W::Medium), look.ink1).size().x + 50.0;
        if x + w > room.max.x {
            break;
        }
        let r = Rect::from_min_size(pos2(x, y), vec2(w, 34.0));
        let bid = id.with(("agent", *bin));
        let resp = ui.interact(r, bid, sense);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, *name));
        let hot = ui.ctx().animate_bool_with_time(bid, resp.hovered() && focused, 0.08);
        ui.painter().rect(r, 9.0, crate::theme::lerp_color(look.raised, look.raised2, hot), Stroke::new(1.0_f32, look.line));
        crate::usage_ui::tool_glyph(bin, ui.painter(), pos2(r.min.x + 20.0, r.center().y), 6.0, look.ink2, 1.0);
        ui.painter().text(pos2(r.min.x + 38.0, r.center().y), Align2::LEFT_CENTER, name, look::ui(13.0, W::Medium), crate::theme::lerp_color(look.ink2, look.ink1, hot));
        if resp.hovered() && focused {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.on_hover_text(format!("Start {name} in this folder")).clicked() {
            act = Some(StartAct::Run(bin.to_string()));
        }
        x = r.max.x + 8.0;
    }
    if !start.agents.is_empty() {
        y += 34.0 + 18.0;
    }

    // ---- the lists: side by side where there is room
    let mut list = |ui: &egui::Ui, min: Pos2, title: &str, rows: &[Row]| -> f32 {
        let fit = ((room.max.y - min.y - 22.0 - 26.0) / ROW).floor().max(0.0) as usize;
        if rows.is_empty() || fit == 0 {
            return min.y;
        }
        look::overline(ui.painter(), pos2(min.x + 8.0, min.y + 8.0), title, look.ink3, col);
        let mut y = min.y + 22.0;
        for (i, r) in rows.iter().take(fit).enumerate() {
            if row(ui, look, Rect::from_min_size(pos2(min.x, y), vec2(col, ROW)), r, id.with((title, i)), sense) {
                act = Some(r.act.clone());
            }
            y += ROW;
        }
        y + 14.0
    };
    let left = list(ui, pos2(room.min.x, y), "Go on with", &start.talks);
    let (x2, y2) = if two && left > y { (room.min.x + col + 24.0, y) } else { (room.min.x, left) };
    let right = list(ui, pos2(x2, y2), "Folders", &start.folders);
    let right = list(ui, pos2(x2, right), "Launchers", &start.launchers);
    y = left.max(right);

    if y + 16.0 <= room.max.y && foot(ui, look, pos2(room.min.x + 8.0, y + 6.0), room.width() - 90.0, keys, id, sense) {
        act = Some(StartAct::Never);
    }
    ui.set_opacity(opacity);
    act
}

/// The last line, its left end at `at`: that one may simply type, and the way to have no offers. True when that was clicked.
fn foot(ui: &egui::Ui, look: &Look, at: Pos2, w: f32, keys: Option<&str>, id: Id, sense: Sense) -> bool {
    let p = ui.painter();
    let says = keys.map_or("Just type to start".to_string(), |k| format!("Just type to start, or {k} to find anything"));
    let r = look::text_cut(p, at, &says, look::ui(12.0, W::Regular), look.ink3, w);
    let hide = Rect::from_min_size(pos2(r.max.x + 12.0, at.y - 10.0), vec2(34.0, 20.0));
    let resp = ui.interact(hide, id.with("hide"), sense);
    p.text(hide.center(), Align2::CENTER_CENTER, "Hide", look::ui(12.0, W::Medium), if resp.hovered() && sense.click { look.ink1 } else { look.ink3 });
    resp.on_hover_cursor(if sense.click { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Text }).on_hover_text("Don't show this in new panes").clicked()
}

// ---------------------------------------------------------------------------------------------------- the page

/// Between two cards, and between a card's edge and its words.
const GAP: f32 = 12.0;
const PAD: f32 = 16.0;
/// A card's head (its name and how it stands), a conversation on it, and the room round those.
const HEAD: f32 = 70.0;
const TALK: f32 = 30.0;
const ROUND: f32 = 12.0;

/// How many cards stand side by side in `w`.
fn columns(w: f32) -> usize {
    match w {
        w if w >= 1240.0 => 4,
        w if w >= 880.0 => 3,
        w if w >= 560.0 => 2,
        _ => 1,
    }
}

/// How high a card with `talks` conversations is.
fn card_h(talks: usize) -> f32 {
    HEAD + 12.0 + TALK * talks as f32
}

/// How many conversations each card shows (`most` at most) and how many lines of cards there is room for in `h`: more of the
/// last ones where it is high, fewer lines only when even one conversation each doesn't fit.
fn fill(lines: usize, most: usize, h: f32) -> (usize, usize) {
    let high = |n: usize| card_h(n) + GAP;
    let talks = (1..=most.max(1)).rev().find(|&n| lines as f32 * high(n) - GAP <= h).unwrap_or(1);
    (talks, lines.min(((h + GAP) / high(talks)).floor().max(0.0) as usize))
}

/// The page in `room`, its left edge under the prompt's: the project here, the others as cards on one grid with it, what else
/// can be started.
#[allow(clippy::too_many_arguments)]
fn page(ui: &egui::Ui, look: &Look, room: Rect, id: Id, keys: Option<&str>, start: &Start, here: &Card, sense: Sense) -> Option<StartAct> {
    let others: Vec<&Card> = start.cards.iter().filter(|c| c.root != here.root).collect();
    let fit = columns(room.width());
    let cols = if others.is_empty() { fit.min(3) } else { fit.min(others.len().max(2)) };
    let col = (room.width() - GAP * (cols - 1) as f32) / cols as f32;
    let span = |n: usize| (col + GAP) * n as f32 - GAP;
    let x = room.min.x;
    let mut act = None;

    // ---- the project here: its name, how it stands, the agents to start in it; beside them, its last conversations
    let left = cols.div_ceil(2);
    let beside = cols > 1 && !here.talks.is_empty();
    let w = if beside { span(left) - GAP } else { room.width() };
    let mut y = room.min.y;
    look::text_cut(ui.painter(), pos2(x, y + 17.0), &here.name, look::display(28.0), look.ink1, w);
    facts(ui.painter(), look, pos2(x, y + 48.0), here, 13.0, w, true);
    y += 70.0;
    if !start.agents.is_empty() {
        let offers = |long: bool| start.agents.iter().map(|(bin, name)| Offer { tool: Some(*bin), icon: Icon::Terminal, label: if long { format!("Start {name}") } else { name.to_string() }, tip: format!("Start {name} in this folder"), act: StartAct::Run(bin.to_string()) }).collect::<Vec<_>>();
        let all = offers(true);
        let all = if all.iter().map(|o| o.width(ui) + 8.0).sum::<f32>() - 8.0 <= w { all } else { offers(false) };
        y = flow(ui, look, pos2(x, y), w, room.max.y, &all, id.with("agents"), sense, &mut act);
    }
    if !here.talks.is_empty() {
        let (min, w) = if beside { (pos2(x + span(left) + GAP, room.min.y), span(cols - left)) } else { (pos2(x, y + 18.0), room.width()) };
        look::text_cut(ui.painter(), pos2(min.x, min.y + 17.0), "Go on with", look::ui(13.0, W::Regular), look.ink3, w);
        let mut ty = min.y + 34.0;
        for (i, t) in here.talks.iter().take(if room.height() >= 640.0 { 4 } else { 3 }).enumerate() {
            // (The glyphs stand on the grid's line; what lights up reaches a little past it.)
            if talk(ui, look, Rect::from_min_max(pos2(min.x - 8.0, ty), pos2(min.x + w, ty + TALK - 2.0)), t, false, id.with(("here", i)), sense) {
                act = Some(t.act.clone());
            }
            ty += TALK;
        }
        y = y.max(ty);
    }
    y += 30.0;

    // ---- the other projects, or what to try
    let mut more: Vec<Offer> = start.launchers.iter().map(Offer::of).collect();
    more.extend(start.talks.iter().filter(|r| matches!(r.act, StartAct::Reopen(_))).take(2).map(Offer::of));
    let end = room.max.y - 30.0 - if more.is_empty() { 0.0 } else { 74.0 };
    if y + 24.0 + card_h(1) <= end {
        look::overline(ui.painter(), pos2(x, y + 6.0), if others.is_empty() { "Three things to try" } else { "Projects" }, look.ink3, room.width());
        y += 24.0;
        let place = |i: usize, h: f32| Rect::from_min_size(pos2(x + (col + GAP) * (i % cols) as f32, y + (h + GAP) * (i / cols) as f32), vec2(col, h));
        if others.is_empty() {
            let shown = start.tries.len().min(((end - y + GAP) / (TRY_H + GAP)).floor() as usize * cols);
            for (i, t) in start.tries.iter().take(shown).enumerate() {
                if try_card(ui, look, place(i, TRY_H), t, id.with(("try", i)), sense) {
                    act = Some(StartAct::Do(t.act));
                }
            }
            y += shown.div_ceil(cols) as f32 * (TRY_H + GAP);
        } else {
            let most = others.iter().map(|c| c.talks.len()).max().unwrap_or(0).min(3);
            let (talks, lines) = fill(others.len().div_ceil(cols), most, end - y);
            for (i, c) in others.iter().take(lines * cols).enumerate() {
                if let Some(a) = card(ui, look, place(i, card_h(talks)), c, talks, id.with(("card", i)), sense) {
                    act = Some(a);
                }
            }
            y += lines as f32 * (card_h(talks) + GAP);
        }
        y += 14.0;
    }

    // ---- launchers, and the last sessions
    if !more.is_empty() && y + 58.0 <= room.max.y {
        look::overline(ui.painter(), pos2(x, y + 6.0), if start.launchers.is_empty() { "Open again" } else { "Run" }, look.ink3, room.width());
        y = flow(ui, look, pos2(x, y + 22.0), room.width(), room.max.y, &more, id.with("more"), sense, &mut act) + 18.0;
    }
    if y + 16.0 <= room.max.y && foot(ui, look, pos2(x, y + 6.0), room.width() - 60.0, keys, id, sense) {
        act = Some(StartAct::Never);
    }
    act
}

/// Where a project is and how it stands, from `at` on, at most `w` wide: "~/code/tesi  ⎇ main  5 changed". `whole`: with its
/// folder, and the lines added and removed.
fn facts(p: &egui::Painter, look: &Look, at: Pos2, c: &Card, size: f32, w: f32, whole: bool) {
    let (mut x, end) = (at.x, at.x + w);
    let font = || look::ui(size, W::Regular);
    if whole || c.branch.is_none() {
        let room = if c.branch.is_some() { w * 0.45 } else { w };
        x = look::text_cut(p, at, &look::path_fit(p, &c.path, &font(), room), font(), look.ink3, room).max.x + 16.0;
    }
    let Some(branch) = &c.branch else { return };
    let changed = match c.changed {
        None => String::new(),
        Some(0) => "clean".to_string(),
        Some(n) => format!("{n} changed"),
    };
    let need = p.layout_no_wrap(changed.clone(), font(), look.ink2).size().x + 14.0;
    icons::draw(p, Icon::Git, icons::center_rect(pos2(x + 6.0, at.y), 12.0), look.ink3);
    x = look::text_cut(p, pos2(x + 17.0, at.y), branch, font(), look.ink2, end - need - x - 17.0).max.x + 14.0;
    x = look::text_cut(p, pos2(x, at.y), &changed, font(), if c.changed == Some(0) { look.ink3 } else { look.ink1 }, end - x).max.x + 10.0;
    if whole && c.changed.is_some_and(|n| n > 0) {
        for (n, sign, ink) in [(c.lines.0, '+', look.good), (c.lines.1, '−', look.bad)] {
            if n > 0 && x + 60.0 <= end {
                x = look::text_cut(p, pos2(x, at.y), &format!("{sign}{n}"), font(), ink, end - x).max.x + 8.0;
            }
        }
    }
}

/// A conversation in `r`: its agent's glyph and what it is about; at the right when it was, or what a click does while the
/// pointer is on it (or always, with `say`).
fn talk(ui: &egui::Ui, look: &Look, r: Rect, t: &Talk, say: bool, id: Id, sense: Sense) -> bool {
    let resp = ui.interact(r, id, sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &t.title));
    let hot = ui.ctx().animate_bool_with_time(id, resp.hovered() && sense.click, 0.08);
    let p = ui.painter();
    if hot > 0.0 {
        p.rect_filled(r, 7.0, crate::theme::lerp_color(look.raised2, look.line, 0.4).gamma_multiply(hot));
    }
    let y = r.center().y;
    crate::usage_ui::tool_glyph(t.tool, p, pos2(r.min.x + 15.0, y), 6.0, look.ink2, 1.0);
    let on = resp.hovered() && sense.click;
    let verb = if matches!(t.act, StartAct::Pane(_)) { "Go there" } else { "Go on" };
    let (word, ink) = if on { (verb, look.ink1) } else if say { (verb, look.ink2) } else { (t.when.as_str(), look.ink3) };
    let right = p.text(pos2(r.max.x - 8.0, y), Align2::RIGHT_CENTER, word, look::ui(12.5, if on || say { W::SemiBold } else { W::Regular }), ink).min.x;
    let x = r.min.x + 30.0;
    look::text_cut(p, pos2(x, y), &t.title, look::ui(12.5, W::Medium), crate::theme::lerp_color(look.ink2, look.ink1, if say { hot } else { 0.5 + 0.5 * hot }), right - 12.0 - x);
    if on {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(&t.tip).clicked()
}

/// A project's card in `r`: a click goes to it, one on a conversation goes on with that.
fn card(ui: &egui::Ui, look: &Look, r: Rect, c: &Card, talks: usize, id: Id, sense: Sense) -> Option<StartAct> {
    let resp = ground(ui, look, r, &c.name, id, sense);
    let p = ui.painter();
    let (x, w) = (r.min.x + PAD, r.width() - 2.0 * PAD);
    let when = p.text(pos2(r.max.x - PAD, r.min.y + 26.0), Align2::RIGHT_CENTER, &c.when, look::ui(12.5, W::Regular), look.ink3).min.x;
    look::text_cut(p, pos2(x, r.min.y + 26.0), &c.name, look::display(17.0), look.ink1, when - 12.0 - x);
    facts(p, look, pos2(x, r.min.y + 50.0), c, 12.5, w, false);
    p.hline(x..=x + w, r.min.y + HEAD, Stroke::new(1.0_f32, look.line));
    let line = cd(&c.root);
    let mut act = resp.on_hover_text(&line).clicked().then_some(StartAct::Run(line));
    for (i, t) in c.talks.iter().take(talks).enumerate() {
        let min = pos2(r.min.x + 9.0, r.min.y + HEAD + 7.0 + TALK * i as f32);
        if talk(ui, look, Rect::from_min_size(min, vec2(r.width() - 18.0, TALK - 2.0)), t, i == 0, id.with(i), sense) {
            act = Some(t.act.clone());
        }
    }
    if c.talks.is_empty() {
        look::text_cut(ui.painter(), pos2(x, r.min.y + HEAD + 7.0 + TALK / 2.0 - 1.0), "No conversations yet", look::ui(12.5, W::Regular), look.ink3, w);
    }
    act
}

const TRY_H: f32 = 112.0;

/// Something to try in `r`: what, its keys, and what it is good for.
fn try_card(ui: &egui::Ui, look: &Look, r: Rect, t: &Try, id: Id, sense: Sense) -> bool {
    let resp = ground(ui, look, r, t.title, id, sense);
    let p = ui.painter();
    icons::draw(p, t.icon, icons::center_rect(pos2(r.min.x + PAD + 8.0, r.min.y + 27.0), 16.0), look.accent);
    let keys = t.keys.as_ref().map_or(r.max.x - PAD, |k| look::key_hint(p, look, pos2(r.max.x - PAD, r.min.y + 27.0), k, 20.0).min.x - 10.0);
    let x = r.min.x + PAD + 26.0;
    look::text_cut(p, pos2(x, r.min.y + 26.0), t.title, look::display(15.0), look.ink1, keys - x);
    let mut job = egui::text::LayoutJob::simple(t.words.to_string(), look::ui(12.5, W::Regular), look.ink2, r.width() - 2.0 * PAD);
    job.wrap.max_rows = 3;
    let g = p.layout_job(job);
    p.galley(pos2(r.min.x + PAD, r.min.y + 48.0), g, look.ink2);
    resp.clicked()
}

/// A solid card under what can be clicked whole.
fn ground(ui: &egui::Ui, look: &Look, r: Rect, name: &str, id: Id, sense: Sense) -> egui::Response {
    let resp = ui.interact(r, id, sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let on = resp.hovered() && sense.click;
    let hot = ui.ctx().animate_bool_with_time(id, on, 0.1);
    ui.painter().rect(r, ROUND, crate::theme::lerp_color(look.raised, look.raised2, 0.6 * hot), Stroke::new(1.0_f32, crate::theme::lerp_color(look.line, look.ink3, 0.5 * hot)));
    if on {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A button that says what it starts.
struct Offer {
    tool: Option<&'static str>,
    icon: Icon,
    label: String,
    tip: String,
    act: StartAct,
}

impl Offer {
    fn of(r: &Row) -> Self {
        let label = if r.detail.is_empty() { r.label.clone() } else { format!("{} · {}", r.label, r.detail) };
        Offer { tool: r.tool, icon: r.icon, label, tip: r.tip.clone(), act: r.act.clone() }
    }

    fn width(&self, ui: &egui::Ui) -> f32 {
        ui.painter().layout_no_wrap(self.label.clone(), look::ui(13.0, W::Medium), egui::Color32::WHITE).size().x + 52.0
    }
}

/// Buttons side by side from `min`, on further lines when they don't fit in `w`, and none below `bottom`. Returns where they end.
#[allow(clippy::too_many_arguments)]
fn flow(ui: &egui::Ui, look: &Look, min: Pos2, w: f32, bottom: f32, offers: &[Offer], id: Id, sense: Sense, act: &mut Option<StartAct>) -> f32 {
    const H: f32 = 36.0;
    let mut at = min;
    for (i, o) in offers.iter().enumerate() {
        let wide = o.width(ui).min(w);
        if at.x > min.x && at.x + wide > min.x + w {
            at = pos2(min.x, at.y + H + 8.0);
        }
        if at.y + H > bottom {
            return at.y - 8.0;
        }
        let r = Rect::from_min_size(at, vec2(wide, H));
        let oid = id.with(i);
        let resp = ui.interact(r, oid, sense);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &o.label));
        let on = resp.hovered() && sense.click;
        let hot = ui.ctx().animate_bool_with_time(oid, on, 0.08);
        let p = ui.painter();
        p.rect(r, 9.0, crate::theme::lerp_color(look.raised, look.raised2, hot), Stroke::new(1.0_f32, look.line));
        let c = pos2(r.min.x + 20.0, r.center().y);
        match o.tool {
            Some(tool) => drop(crate::usage_ui::tool_glyph(tool, p, c, 6.0, look.ink2, 1.0)),
            None => icons::draw(p, o.icon, icons::center_rect(c, 13.0), look.ink3),
        }
        look::text_cut(p, pos2(r.min.x + 38.0, r.center().y), &o.label, look::ui(13.0, W::Medium), crate::theme::lerp_color(look.ink2, look.ink1, hot), r.width() - 50.0);
        if on {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.on_hover_text(&o.tip).clicked() {
            *act = Some(o.act.clone());
        }
        at.x = r.max.x + 8.0;
    }
    at.y + H
}

/// The sample page of the screenshots and the tests; `new`: what somebody who just installed S-term sees.
fn sample(new: bool) -> Start {
    let talk = |tool: &'static str, title: &str, when: &str| Talk { tool, title: title.into(), when: when.into(), tip: format!("{tool} --resume …"), act: if when == "open" { StartAct::Pane(1) } else { StartAct::Run(format!("echo {tool}")) } };
    let card = |name: &str, branch: &str, changed: usize, lines: (u32, u32), when: &str, talks: Vec<Talk>| Card {
        root: format!("/home/user/code/{name}").into(), name: name.into(), path: format!("~/code/{name}"), branch: (!branch.is_empty()).then(|| branch.to_string()), changed: Some(changed), lines, when: when.into(), talks,
    };
    let agents = vec![("claude", "Claude Code"), ("codex", "Codex"), ("agy", "Antigravity")];
    if new {
        return Start { agents, sample: Some(Card { path: "~".into(), ..card("Home", "", 0, (0, 0), "open", vec![]) }), ..Default::default() };
    }
    let row = |icon, label: &str, detail: &str, act| Row { tool: None, icon, label: label.into(), detail: detail.into(), tip: label.into(), act };
    Start {
        agents,
        sample: Some(card("tesi-attention", "feat/reranker", 5, (120, 8), "open", vec![talk("claude", "Rerank with squared attention weights", "2h ago"), talk("codex", "Why does the loss go up after epoch 12?", "1d ago"), talk("claude", "Write the related work section", "3d ago"), talk("agy", "Plot the ablation as one figure", "5d ago")])),
        cards: vec![
            card("guitarra-tuner", "main", 4, (61, 12), "open", vec![talk("claude", "Fix the octave jumps on the low E", "open"), talk("claude", "Show cents beside the needle", "6h ago")]),
            card("s-term", "night", 0, (0, 0), "3h ago", vec![talk("claude", "The first screen is worth looking at", "3h ago"), talk("codex", "Speed up the glyph cache", "2d ago"), talk("claude", "Drag a pane to another tab", "4d ago")]),
            card("apuntes", "main", 1, (14, 0), "1d ago", vec![talk("agy", "Summarise the lecture on state space models", "1d ago")]),
            card("s-study", "main", 0, (0, 0), "4d ago", vec![talk("claude", "Cards that come back when they are due", "4d ago")]),
            card("web-del-trio", "gh-pages", 0, (0, 0), "6d ago", vec![]),
        ],
        talks: vec![row(Icon::History, "tesi-attention, s-term", "3 tabs · 1d ago", StartAct::Reopen(0))],
        launchers: vec![row(Icon::PlaySolid, "Dev server", "", StartAct::Launcher(1)), row(Icon::PlaySolid, "Train on the small set", "", StartAct::Launcher(2))],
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

    #[test]
    fn a_session_is_named_by_its_folders() {
        let tab = |d: &str| entry(d, None).tabs.remove(0);
        let e = Entry { kind: Kind::Session, tabs: vec![tab("/srv/tesi-attention"), tab("/srv/s-term"), tab("/srv/s-term")], ..Default::default() };
        assert_eq!(session_words(&e, "1d ago"), ("tesi-attention, s-term".into(), "3 tabs · 1d ago".into()));
    }

    /// Real egui frames: a click beside a row's words isn't the row's, and in a pane without the keyboard none is.
    #[test]
    fn only_the_words_of_a_row_react() {
        use egui::{Event, PointerButton, RawInput};
        let ctx = egui::Context::default();
        let mut fonts = s_style::fonts::definitions();
        s_style::fonts::add_weights(&mut fonts);
        ctx.set_fonts(fonts);
        let look = Look::default();
        let w = Row { tool: None, icon: Icon::PlaySolid, label: "HMI".into(), detail: String::new(), tip: "make".into(), act: StartAct::Launcher(1) };
        let r = Rect::from_min_size(pos2(10.0, 10.0), vec2(370.0, ROW));
        let frame = |events: Vec<Event>, sense: Sense| {
            let mut hit = false;
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))), events, ..Default::default() };
            let _ = ctx.run(input, |ctx| drop(egui::CentralPanel::default().show(ctx, |ui| hit |= row(ui, &look, r, &w, Id::new("row"), sense))));
            hit
        };
        let click = |x: f32, sense: Sense| {
            let pos = pos2(x, r.center().y);
            let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(vec![Event::PointerMoved(pos)], sense);
            frame(vec![button(true)], sense);
            frame(vec![button(false)], sense)
        };
        assert!(click(r.min.x + 40.0, CLICK), "on its words");
        assert!(!click(r.min.x + 300.0, CLICK), "far to the right of them");
        assert!(!click(r.min.x + 40.0, Sense::hover()), "the pane hasn't the keyboard");
    }

    /// The page's own frame, `size` large: what a click at `at` does, and that nothing is drawn outside the page.
    fn page_at(start: &Start, size: Vec2, at: Option<Pos2>) -> (Option<StartAct>, Vec<(String, Rect)>) {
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
                    act = page(ui, &look, room, Id::new("page"), Some("Ctrl+Shift+P"), start, here, CLICK).or(act.take());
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

    #[test]
    fn the_page_keeps_to_its_room_at_any_size() {
        for new in [false, true] {
            let start = Start { tries: vec![Try { icon: Icon::Search, title: "Find anything", words: "One box for files, panes, branches, past commands, settings and what was printed.", keys: Some("Ctrl+Shift+P".into()), act: Action::OpenPalette }], ..sample(new) };
            for size in [vec2(600.0, 300.0), vec2(700.0, 420.0), vec2(900.0, 640.0), vec2(1270.0, 860.0), vec2(1600.0, 1100.0)] {
                let (_, words) = page_at(&start, size, None);
                assert!(words.iter().any(|w| w.0.starts_with(if new { "Home" } else { "tesi" })), "{size:?}");
            }
            let (_, words) = page_at(&start, vec2(1270.0, 860.0), None);
            assert_eq!(words.iter().any(|w| w.0 == "guitarra-tuner"), !new);
            assert_eq!(words.iter().any(|w| w.0 == "Find anything"), new);
        }
    }

    /// On a card: its project; on the conversation in it: that.
    #[test]
    fn a_card_goes_to_its_project_and_its_row_on_with_the_talk() {
        let start = sample(false);
        let size = vec2(1270.0, 860.0);
        let (_, words) = page_at(&start, size, None);
        let on = |what: &str| words.iter().find(|w| w.0.starts_with(what)).unwrap().1.center();
        assert_eq!(page_at(&start, size, Some(on("s-term"))).0, Some(StartAct::Run(cd(Path::new("/home/user/code/s-term")))));
        assert_eq!(page_at(&start, size, Some(on("The first screen"))).0, Some(StartAct::Run("echo claude".into())));
        assert_eq!(page_at(&start, size, Some(on("Fix the octave"))).0, Some(StartAct::Pane(1)));
        assert_eq!(page_at(&start, size, Some(on("Start Codex"))).0, Some(StartAct::Run("codex".into())));
    }

    #[test]
    fn cards_grow_with_the_room_and_lines_go_last() {
        assert_eq!((columns(1270.0), columns(900.0), columns(600.0), columns(400.0)), (4, 3, 2, 1));
        assert_eq!(fill(2, 3, 2.0 * card_h(3) + GAP), (3, 2));
        assert_eq!(fill(2, 3, 2.0 * card_h(3) + GAP - 1.0), (2, 2));
        assert_eq!(fill(3, 2, 2.0 * card_h(1) + GAP), (1, 2));
        assert_eq!(fill(1, 0, 10.0), (1, 0));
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
        assert_eq!(past.iter().map(|p| (p.root.clone(), p.closed, p.talks.len())).collect::<Vec<_>>(), [(app.clone(), 90, 2), (base.join("notes"), 70, 0)]);
        assert!(past[0].talks[0].tip.ends_with("claude --resume aa-1") && past[0].talks[1].tip.ends_with("claude --resume aa-2"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_conversation_goes_on_from_any_folder() {
        let dir = std::env::temp_dir().join(format!("s-term start {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_string_lossy().into_owned();
        assert_eq!(resume(&entry(&d, Some("0a1b-2c"))).unwrap(), format!("cd {} && claude --resume 0a1b-2c", crate::sidebar::quote(&d)));
        assert!(crate::sidebar::quote(&d).starts_with('\''), "a folder with a space is quoted");
        assert_eq!(resume(&entry("/no/such/folder", Some("0a1b-2c"))).unwrap(), "claude --resume 0a1b-2c");
        assert_eq!(resume(&entry(&d, None)), None, "a program isn't run again by itself");
        assert_eq!(resume(&entry(&d, Some("x; rm -rf ~"))), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
