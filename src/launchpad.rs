//! Launchpad: saved series of commands ("launchers") that start with one click.
//!
//! A launcher is a folder and a list of commands. A click on it opens a new tab (or a split, or
//! uses the focused pane) in that folder and types the commands joined with `&&`, so each one runs
//! only if the one before it succeeded. This file draws the panel and edits `Config::launchers`;
//! the app (`app/launch.rs`) owns the panes, types the commands and reports each one's `Status`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use egui::{pos2, vec2, Id, Rect, RichText, Sense};
use s_style::panel::{Action, Body, Empty, Panel, Row, Section};
use s_style::tokens::{role, space};
use s_style::widgets::{self, Kind};

use crate::config::{Config, Launcher, RunIn};
use crate::icons::Icon;
use crate::panels;
use crate::sidebar::UiAction;
use crate::theme::Theme;

/// What the panel asks the app to do with a launcher.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Run,
    /// Ctrl+C in its pane.
    Stop,
    /// Ctrl+C, then run again once the shell is back at its prompt.
    Restart,
    /// Focus its pane.
    Show,
    /// Close its pane.
    Close,
}

#[derive(Clone, PartialEq, Debug)]
pub enum State {
    /// The commands are about to be typed (the new shell's prompt isn't up yet).
    Starting,
    /// This program is in the foreground.
    Running(String),
    /// The shell is back at its prompt.
    Finished,
}

/// What a launcher's pane is doing, as the app last saw it.
#[derive(Clone, PartialEq, Debug)]
pub struct Status {
    pub state: State,
    /// 1-based number of the tab its pane is in.
    pub tab: usize,
    /// When its line was typed.
    pub since: Option<Instant>,
}

impl Status {
    pub fn busy(&self) -> bool {
        self.state != State::Finished
    }
}

/// Launcher id → status, for launchers that have a pane.
pub type Statuses = HashMap<u64, Status>;

// ------------------------------------------------------------------------------------- commands

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// The launcher's folder with `~` expanded, or None when it has none.
pub fn expand(dir: &str) -> Option<PathBuf> {
    let d = dir.trim();
    if d.is_empty() {
        return None;
    }
    match (d.strip_prefix('~'), home()) {
        (Some(rest), Some(h)) if rest.is_empty() || rest.starts_with('/') => Some(h.join(rest.trim_start_matches('/'))),
        _ => Some(PathBuf::from(d)),
    }
}

/// `/home/me/x` → `~/x`.
pub fn tilde(p: &Path) -> String {
    match home().and_then(|h| p.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

/// The commands that run, in order. Blank lines and `#` comments are left out.
pub fn steps(l: &Launcher) -> Vec<&str> {
    l.commands.iter().map(|c| c.trim()).filter(|c| !c.is_empty() && !c.starts_with('#')).collect()
}

/// The line typed at the prompt: `cd <folder> && step && step`. Without `cd` when the shell
/// already starts in the folder.
pub fn command_line(l: &Launcher, cd: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(d) = expand(&l.dir).filter(|_| cd) {
        parts.push(format!("cd {}", crate::sidebar::quote(&d.to_string_lossy())));
    }
    parts.extend(steps(l).into_iter().map(String::from));
    parts.join(" && ")
}

/// An id no launcher has yet.
fn new_id(cfg: &Config) -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64);
    now.max(cfg.launchers.iter().map(|l| l.id).max().unwrap_or(0) + 1)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ------------------------------------------------------------------------------------- UI state

/// A launcher being written or edited.
struct Draft {
    /// The launcher it edits; None for a new one.
    id: Option<u64>,
    name: String,
    dir: String,
    /// One command per line.
    commands: String,
    run_in: RunIn,
    /// Put the cursor in a field on the first frame.
    focus: bool,
    /// What a newer S-term saved in the launcher it edits, written back unchanged.
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Draft {
    fn launcher(&self) -> Launcher {
        let name = match self.name.trim() {
            "" => expand(&self.dir).and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "Launcher".into()),
            n => n.to_string(),
        };
        let commands = self.commands.lines().map(str::trim_end).filter(|c| !c.trim().is_empty()).map(String::from).collect();
        Launcher { id: self.id.unwrap_or(0), name, dir: self.dir.trim().to_string(), commands, run_in: self.run_in, extra: self.extra.clone() }
    }
}

#[derive(Default)]
pub struct LaunchpadUi {
    draft: Option<Draft>,
    /// Folder picked in the system dialog, delivered by its thread.
    picked: Arc<Mutex<Option<PathBuf>>>,
    /// A field in the editor has the keyboard, so keys must not also reach the shell.
    pub typing: bool,
    /// The launchers that stand under "Running". They go there, and back, only while the pointer isn't over the panel: a row
    /// that was just started stays where it was clicked.
    up: Vec<u64>,
    /// The launcher last deleted, where it stood in the list, and when.
    gone: Option<(usize, Launcher, Instant)>,
}

impl LaunchpadUi {
    /// Opens the editor on a new launcher, filled in from `dir` (the focused pane's folder, or a
    /// folder right-clicked in the Explorer).
    pub fn new_draft(&mut self, dir: Option<&Path>) {
        // The home folder or `/` is rarely what a launcher is for.
        let dir = dir.filter(|d| d.parent().is_some() && home().as_deref() != Some(*d));
        let name = dir.and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.draft = Some(Draft { id: None, name, dir: dir.map(tilde).unwrap_or_default(), commands: String::new(), run_in: RunIn::Tab, focus: true, extra: Default::default() });
    }

    fn editing_new(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| d.id.is_none())
    }

    fn edit(&mut self, l: &Launcher) {
        self.draft = Some(Draft { id: Some(l.id), name: l.name.clone(), dir: l.dir.clone(), commands: l.commands.join("\n"), run_in: l.run_in, focus: true, extra: l.extra.clone() });
    }
}

/// A change to the list asked for from a row (applied after the list is drawn).
enum Change {
    Edit(u64),
    Duplicate(u64),
    Swap(u64, u64),
    Delete(u64),
}

enum EditOut {
    Save(Launcher),
    Delete(u64),
    Cancel,
}

// ------------------------------------------------------------------------------------------ panel

/// Where a launcher stands in the panel, in this order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Running,
    Here,
    Elsewhere,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Running => "Running",
            Group::Here => "In this project",
            Group::Elsewhere => "Elsewhere",
        }
    }
}

/// Whether a launcher is about the project `here`: its folder is in it, or it has none and runs wherever one is.
fn is_here(l: &Launcher, here: Option<&Path>) -> bool {
    expand(&l.dir).is_none_or(|d| here.is_some_and(|h| d.starts_with(h)))
}

/// Whether its folder isn't there (any more).
fn folder_gone(l: &Launcher) -> bool {
    expand(&l.dir).is_some_and(|d| !d.is_dir())
}

/// The panel's first line: what runs and for how long, else how many can be started (not those that are `gone`).
fn answer(launchers: &[Launcher], runs: &Statuses, here: Option<&Path>, gone: impl Fn(&Launcher) -> bool) -> (String, String) {
    let busy: Vec<(&Launcher, &Status)> = launchers.iter().filter_map(|l| Some((l, runs.get(&l.id).filter(|s| s.busy())?))).collect();
    match &busy[..] {
        [] => {
            let ready: Vec<&Launcher> = launchers.iter().filter(|l| !gone(l)).collect();
            match (ready.iter().filter(|l| is_here(l, here)).count(), ready.len()) {
                (0, 0) => ("Nothing to start".into(), if launchers.len() == 1 { "Its folder is gone".into() } else { "Their folders are gone".into() }),
                (0, n) => (format!("{n} to start elsewhere"), "None is for this project".into()),
                (n, _) => (format!("{n} to start here"), String::new()),
            }
        }
        [(l, s)] if s.state == State::Starting => (format!("{} starts", l.name), String::new()),
        [(l, s)] => (format!("{} runs{}", l.name, ran(s).map(|t| format!(", {t}")).unwrap_or_default()), String::new()),
        all => (format!("{} run", all.len()), all.iter().map(|(l, _)| l.name.as_str()).collect::<Vec<_>>().join(", ")),
    }
}

/// For how long it has run, from the first minute on.
fn ran(s: &Status) -> Option<String> {
    let secs = s.since?.elapsed().as_secs() as i64;
    (secs >= 60).then(|| crate::words::span(secs))
}

/// The Launchpad view. `cwd` is the focused pane's folder, where new launchers start, and `here` its project. Returns whether
/// the panel is to be hidden.
#[allow(clippy::too_many_arguments)]
pub fn panel(ui: &mut egui::Ui, theme: &Theme, st: &mut LaunchpadUi, cfg: &mut Config, runs: &Statuses, cwd: Option<&Path>, here: Option<&Path>, actions: &mut Vec<UiAction>) -> bool {
    st.typing = false;
    if let Some(p) = lock(&st.picked).take() {
        if let Some(d) = &mut st.draft {
            if d.name.trim().is_empty() {
                d.name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            }
            d.dir = tilde(&p);
        }
    }
    if !ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
        st.up = cfg.launchers.iter().filter(|l| runs.get(&l.id).is_some_and(Status::busy)).map(|l| l.id).collect();
    }
    st.gone.take_if(|g| !panels::undo_stands(ui.ctx(), g.2));
    let gone = st.gone.as_ref().map(|g| format!("Deleted “{}”", g.1.name)).unwrap_or_default();
    let n = cfg.launchers.len();
    let (line, note) = if n > 0 { answer(&cfg.launchers, runs, here, folder_gone) } else { Default::default() };
    let (mut edit_out, mut change, mut put_back) = (None, None, false);
    let add = [Action::new(Icon::Plus, "New launcher")];
    let shell = Panel::new("launchpad", "Launchpad").answer(&line).note(&note).closes(panels::HIDE);
    // (An empty one has its button in the middle.)
    let shell = if n > 0 && !st.editing_new() { shell.actions(&add) } else { shell };
    let foot = if gone.is_empty() { 0.0 } else { panels::UNDO_H };
    let out = shell.show_with_foot(ui, theme, foot, |ui| put_back = panels::undo(ui, theme, &gone), |p| {
        if st.editing_new() {
            edit_out = p.ui(|ui| editor(ui, theme, st));
            p.space(if n > 0 { space::XXL } else { 0.0 });
        } else if n == 0 {
            let label = match cwd.filter(|d| d.parent().is_some() && home().as_deref() != Some(*d)).and_then(|d| d.file_name()) {
                Some(n) => format!("New launcher for {}", n.to_string_lossy()),
                None => "New launcher".into(),
            };
            if p.empty(Empty::new("Start a project in one click").icon(Icon::Play).hint("A launcher keeps a folder and the commands you always run there, and runs them in order in a tab of its own.").button(&label)) {
                st.new_draft(cwd);
            }
        }
        let group = |l: &Launcher, up: &[u64]| if up.contains(&l.id) { Group::Running } else if is_here(l, here) { Group::Here } else { Group::Elsewhere };
        let groups: Vec<(Group, Vec<usize>)> = [Group::Running, Group::Here, Group::Elsewhere].into_iter().map(|g| (g, (0..n).filter(|&i| group(&cfg.launchers[i], &st.up) == g).collect::<Vec<_>>())).filter(|g| !g.1.is_empty()).collect();
        let mut rows = |p: &mut Body, g: Group, these: &[usize]| {
            let id = |k: Option<usize>| k.and_then(|k| these.get(k)).map(|&i| cfg.launchers[i].id);
            for (k, &i) in these.iter().enumerate() {
                let l = &cfg.launchers[i];
                if st.draft.as_ref().is_some_and(|d| d.id == Some(l.id)) {
                    p.space(space::M);
                    edit_out = p.ui(|ui| editor(ui, theme, st));
                    p.space(space::XL);
                } else if let Some(c) = row(p, theme, l, runs.get(&l.id), g, (id(k.checked_sub(1)), id(Some(k + 1))), actions) {
                    change = Some(c);
                }
            }
        };
        match &groups[..] {
            // One kind alone needs no title.
            [(g, these)] => rows(p, *g, these),
            all => {
                for (g, these) in all {
                    p.section(Section::new(g.title()), |p| rows(p, *g, these));
                }
            }
        }
    });
    if out.action.is_some() {
        st.new_draft(cwd);
    }
    if put_back {
        if let Some((i, l, _)) = st.gone.take() {
            cfg.launchers.insert(i.min(cfg.launchers.len()), l);
        }
    }

    let pos = |cfg: &Config, id: u64| cfg.launchers.iter().position(|l| l.id == id);
    let delete = |st: &mut LaunchpadUi, cfg: &mut Config, id: u64| {
        if let Some(i) = pos(cfg, id) {
            st.gone = Some((i, cfg.launchers.remove(i), Instant::now()));
        }
        st.draft.take_if(|d| d.id == Some(id));
    };
    match change {
        Some(Change::Edit(id)) => {
            if let Some(i) = pos(cfg, id) {
                let l = cfg.launchers[i].clone();
                st.edit(&l);
            }
        }
        Some(Change::Duplicate(id)) => {
            if let Some(i) = pos(cfg, id) {
                let mut l = cfg.launchers[i].clone();
                l.id = new_id(cfg);
                l.name = format!("{} copy", l.name);
                cfg.launchers.insert(i + 1, l);
            }
        }
        Some(Change::Swap(a, b)) => {
            if let (Some(i), Some(j)) = (pos(cfg, a), pos(cfg, b)) {
                cfg.launchers.swap(i, j);
            }
        }
        Some(Change::Delete(id)) => delete(st, cfg, id),
        None => {}
    }
    match edit_out {
        Some(EditOut::Save(mut l)) => {
            match pos(cfg, l.id).filter(|_| l.id != 0) {
                Some(i) => cfg.launchers[i] = l,
                None => {
                    // New launchers go on top, where their editor was.
                    l.id = new_id(cfg);
                    cfg.launchers.insert(0, l);
                }
            }
            st.draft = None;
        }
        Some(EditOut::Delete(id)) => delete(st, cfg, id),
        Some(EditOut::Cancel) => st.draft = None,
        None => {}
    }
    out.closed
}

/// One launcher: a click runs it, or goes to it while it runs.
fn row(p: &mut Body, theme: &Theme, l: &Launcher, status: Option<&Status>, group: Group, (above, below): (Option<u64>, Option<u64>), actions: &mut Vec<UiAction>) -> Option<Change> {
    let mut change = None;
    let busy = status.is_some_and(Status::busy);
    let missing = !busy && folder_gone(l);
    let detail = match status {
        Some(Status { state: State::Starting, tab, .. }) => format!("Starts in tab {tab}"),
        Some(Status { state: State::Running(fg), tab, .. }) => format!("{fg} in tab {tab}"),
        _ if missing => format!("Its folder is gone: {}", l.dir.trim()),
        Some(Status { state: State::Finished, tab, .. }) => format!("Finished in tab {tab}"),
        None => steps(l).join("  →  "),
    };
    let value = match status {
        Some(s) if busy => ran(s).unwrap_or_default(),
        // Which folder, for one of another project.
        _ if group == Group::Elsewhere => expand(&l.dir).and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned())).filter(|n| *n != l.name).unwrap_or_default(),
        _ => String::new(),
    };
    let (icon, ink) = if busy { (Icon::Pulse, theme.tone.good.fg) } else if missing { (Icon::Folder, theme.tone.bad.fg) } else { (Icon::PlaySolid, theme.ink.secondary) };
    let show = format!("Go to tab {}", status.map_or(0, |s| s.tab));
    let running = [Action::new(Icon::Stop, "Stop (Ctrl+C)"), Action::new(Icon::ArrowRight, &show)];
    let idle = [Action::new(Icon::Pencil, "Edit"), Action::new(Icon::Trash, "Delete").danger()];
    let out = p.row(Row::new(&l.name).key(l.id).detail(&detail).value(&value).value_ink(theme.ink.secondary).icon(icon).icon_ink(ink).actions(if busy { &running } else { &idle }));
    match (out.action, busy) {
        (Some(0), true) => actions.push(UiAction::Launcher(l.id, Op::Stop)),
        (Some(_), true) => actions.push(UiAction::Launcher(l.id, Op::Show)),
        (Some(0), false) => change = Some(Change::Edit(l.id)),
        (Some(_), false) => change = Some(Change::Delete(l.id)),
        (None, _) if !out.clicked => {}
        _ if missing => change = Some(Change::Edit(l.id)),
        (None, _) => actions.push(UiAction::Launcher(l.id, if busy { Op::Show } else { Op::Run })),
    }
    let resp = out.response.on_hover_ui(|ui| {
        let does = match (busy, missing, l.run_in) {
            (true, ..) => show.as_str(),
            (_, true, _) => "Choose another folder for it",
            _ if status.is_some() => "Run it again in its tab",
            (.., RunIn::Tab) => "Run in a new tab",
            (.., RunIn::Split) => "Run in a split",
            (.., RunIn::Here) => "Run in this pane",
        };
        ui.label(RichText::new(does).strong());
        let folder = if l.dir.trim().is_empty() { "the focused pane's folder" } else { l.dir.trim() };
        ui.label(RichText::new(format!("in {folder}")).color(theme.ink.secondary));
        for (k, s) in steps(l).iter().enumerate() {
            ui.label(RichText::new(format!("{}. {s}", k + 1)).monospace());
        }
    });
    resp.context_menu(|ui| {
        let item = |ui: &mut egui::Ui, enabled: bool, label: &str| {
            let hit = ui.add_enabled(enabled, egui::Button::new(label)).clicked();
            if hit {
                ui.close_menu();
            }
            hit
        };
        if busy {
            if item(ui, true, "Stop (Ctrl+C)") {
                actions.push(UiAction::Launcher(l.id, Op::Stop));
            }
            if item(ui, true, "Restart") {
                actions.push(UiAction::Launcher(l.id, Op::Restart));
            }
        } else if item(ui, true, "Run") {
            actions.push(UiAction::Launcher(l.id, Op::Run));
        }
        if status.is_some() {
            if item(ui, true, "Go to its tab") {
                actions.push(UiAction::Launcher(l.id, Op::Show));
            }
            if item(ui, true, "Close its pane") {
                actions.push(UiAction::Launcher(l.id, Op::Close));
            }
        }
        ui.separator();
        if item(ui, true, "Edit…") {
            change = Some(Change::Edit(l.id));
        }
        if item(ui, true, "Duplicate") {
            change = Some(Change::Duplicate(l.id));
        }
        if item(ui, true, "Copy command line") {
            actions.push(UiAction::Copy(command_line(l, true)));
        }
        // (With the one it stands beside in its section, which needn't be the one beside it in the settings.)
        for (label, other) in [("Move up", above), ("Move down", below)] {
            if item(ui, other.is_some(), label) {
                change = other.map(|o| Change::Swap(l.id, o));
            }
        }
        ui.separator();
        if item(ui, true, "Delete") {
            change = Some(Change::Delete(l.id));
        }
    });
    change
}

/// The launcher's editor, in the row's place: name, folder, commands, where to run them.
fn editor(ui: &mut egui::Ui, theme: &Theme, st: &mut LaunchpadUi) -> Option<EditOut> {
    let d = st.draft.as_mut()?;
    let ids = ["name", "dir", "cmds"].map(|k| Id::new(("s-term-launch-edit", k)));
    let mut out = None;
    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
    let say = |ui: &mut egui::Ui, text: &str| ui.label(RichText::new(text).font(role::SMALL.font(ui.ctx())).color(theme.ink.secondary));
    let next = |ui: &egui::Ui| Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), panels::FIELD_H));
    let title = if d.id.is_some() { "Edit launcher" } else { "New launcher" };
    ui.label(RichText::new(title).font(role::HEADING.font(ui.ctx())).color(theme.ink.primary));
    ui.add_space(6.0);
    say(ui, "Name");
    let name = panels::field(ui, theme, ids[0], next(ui), &mut d.name, "my-app", (1, false), (12.0, 12.0));
    ui.add_space(8.0);
    say(ui, "Folder");
    let r = next(ui);
    let at = Rect::from_min_max(pos2(r.max.x - 84.0, r.min.y), r.max);
    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let browse = widgets::button(&mut right, theme, Kind::Secondary, None, "Browse…", false).clicked();
    let dir = panels::field(ui, theme, ids[1], Rect::from_min_max(r.min, pos2(right.min_rect().min.x - 8.0, r.max.y)), &mut d.dir, "the focused pane's", (1, true), (12.0, 12.0));
    let folder = expand(&d.dir);
    if folder.as_ref().is_some_and(|f| !f.is_dir()) {
        ui.label(RichText::new("There is no such folder").font(role::SMALL.font(ui.ctx())).color(theme.tone.bad.fg));
    }
    ui.add_space(8.0);
    say(ui, "Commands, one on each line");
    let cmds = panels::field(ui, theme, ids[2], next(ui), &mut d.commands, "npm install\nnpm run dev", (4, true), (12.0, 12.0));
    say(ui, "Each runs only if the one before it worked.");
    ui.add_space(8.0);
    say(ui, "Run in");
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    s_style::panel::choice(ui, theme, Id::new("s-term-launch-run-in"), r, &mut d.run_in, &[(RunIn::Tab, "New tab"), (RunIn::Split, "Split"), (RunIn::Here, "This pane")]);
    say(ui, match d.run_in {
        RunIn::Tab => "Opens a new tab in the folder.",
        RunIn::Split => "Opens a pane beside the focused one.",
        RunIn::Here => "Types into the focused pane when it is idle, else opens a new tab.",
    });

    let l = d.launcher();
    let valid = !steps(&l).is_empty();
    if std::mem::take(&mut d.focus) {
        // The name usually comes filled in from the folder; then the commands are what's left to type.
        ui.memory_mut(|m| m.request_focus(if d.name.is_empty() { ids[0] } else { ids[2] }));
    }
    // Enter in a one-line field moves on to the next field (egui would just drop the focus).
    let (enter, cmd_enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.modifiers.command && i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
    if enter && !cmd_enter && name.lost_focus() {
        ui.memory_mut(|m| m.request_focus(ids[1]));
    }
    if enter && !cmd_enter && dir.lost_focus() {
        ui.memory_mut(|m| m.request_focus(ids[2]));
    }
    // Only keys meant for the editor: Esc in a pane must not cancel it.
    let mine = [&name, &dir, &cmds].iter().any(|r| r.has_focus() || r.lost_focus());

    ui.add_space(10.0);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        // (Never greyed out: without a command it isn't the main button yet, and leads to where one is missing.)
        let save = widgets::button(ui, theme, if valid { Kind::Primary } else { Kind::Secondary }, None, "Save", false).on_hover_text(if valid { "Ctrl+Enter" } else { "Write a command first" }).clicked();
        if save && !valid {
            ui.memory_mut(|m| m.request_focus(ids[2]));
        } else if valid && (save || (mine && cmd_enter)) {
            out = Some(EditOut::Save(l.clone()));
        }
        if widgets::button(ui, theme, Kind::Ghost, None, "Cancel", false).on_hover_text("Esc").clicked() || (mine && esc) {
            out = Some(EditOut::Cancel);
        }
        if let Some(id) = d.id {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if widgets::button(ui, theme, Kind::Danger, None, "Delete", false).clicked() {
                    out = Some(EditOut::Delete(id));
                }
            });
        }
    });
    ui.add_space(2.0);
    say(ui, if valid { "Ctrl+Enter saves, Esc cancels." } else { "Write a command, then save it." });
    // Read from memory, not the responses: a focus requested this frame already counts.
    st.typing = out.is_none() && ui.memory(|m| ids.iter().any(|id| m.has_focus(*id)));
    if browse {
        crate::sidebar::pick_folder("Launcher folder", st.picked.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launcher(dir: &str, commands: &[&str]) -> Launcher {
        Launcher { id: 1, name: "x".into(), dir: dir.into(), commands: commands.iter().map(|s| s.to_string()).collect(), run_in: RunIn::Tab, extra: Default::default() }
    }

    #[test]
    fn command_line_joins_steps() {
        let l = launcher("/srv/my app", &["npm install", "", "  # comment", "npm run dev  "]);
        assert_eq!(steps(&l), ["npm install", "npm run dev"]);
        assert_eq!(command_line(&l, true), "cd '/srv/my app' && npm install && npm run dev");
        assert_eq!(command_line(&l, false), "npm install && npm run dev");
        assert_eq!(command_line(&launcher("", &["make"]), true), "make");
    }

    #[test]
    fn home_folder_shorthand() {
        let Some(h) = home() else { return };
        assert_eq!(expand("~/web"), Some(h.join("web")));
        assert_eq!(expand(" ~ "), Some(h.clone()));
        assert_eq!(expand("~other/x"), Some(PathBuf::from("~other/x")));
        assert_eq!(expand("  "), None);
        assert_eq!(tilde(&h.join("a/b")), "~/a/b");
        assert_eq!(tilde(Path::new("/srv")), "/srv");
    }

    #[test]
    fn new_draft_takes_the_folder_but_no_commands() {
        let dir = std::env::temp_dir().join(format!("s-term-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"scripts":{"dev":"astro dev"}}"#).unwrap();
        let mut ui = LaunchpadUi::default();
        ui.new_draft(Some(&dir));
        let d = ui.draft.as_ref().unwrap();
        assert_eq!(d.name, dir.file_name().unwrap().to_string_lossy());
        assert_eq!(expand(&d.dir), Some(dir.clone()));
        assert!(d.commands.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn draft_names_itself_after_the_folder() {
        let d = Draft { id: None, name: " ".into(), dir: "/srv/shop/".into(), commands: "make\n\n  \nmake test".into(), run_in: RunIn::Split, focus: false, extra: Default::default() };
        let l = d.launcher();
        assert_eq!((l.name.as_str(), l.dir.as_str(), l.run_in), ("shop", "/srv/shop/", RunIn::Split));
        assert_eq!(l.commands, ["make", "make test"]);
        let cfg = Config { launchers: vec![Launcher { id: u64::MAX - 1, ..l }], ..Config::default() };
        assert_eq!(new_id(&cfg), u64::MAX);
    }

    /// The panel in a window, driven by real input.
    struct Rig {
        ctx: egui::Context,
        st: LaunchpadUi,
        cfg: Config,
        runs: Statuses,
    }

    impl Rig {
        fn new(launchers: Vec<Launcher>) -> Self {
            let mut r = Rig { ctx: egui::Context::default(), st: LaunchpadUi::default(), cfg: Config { launchers, ..Config::default() }, runs: Statuses::new() };
            for _ in 0..3 {
                r.frame(vec![]);
            }
            r
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(u64, Op)> {
            let mut actions = Vec::new();
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 700.0))), events, ..Default::default() };
            let Rig { ctx, st, cfg, runs } = self;
            let _ = ctx.run(input, |ctx| {
                egui::SidePanel::left("p").exact_width(360.0).frame(egui::Frame::none()).show(ctx, |ui| panel(ui, &Theme::preset("graphite"), st, cfg, runs, None, None, &mut actions));
            });
            actions.into_iter().filter_map(|a| if let UiAction::Launcher(id, op) = a { Some((id, op)) } else { None }).collect()
        }

        fn to(&mut self, pos: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                self.frame(vec![]);
            }
        }

        fn click(&mut self, pos: egui::Pos2) -> Vec<(u64, Op)> {
            let click = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.to(pos);
            self.frame(vec![click(true)]);
            let out = self.frame(vec![click(false)]);
            self.frame(vec![]);
            out
        }

        fn row(id: u64) -> Id {
            Id::new(("s-style-panel", "launchpad")).with(Id::new(id))
        }

        fn at(&self, id: Id) -> egui::Pos2 {
            self.ctx.read_response(id).expect("drawn").rect.center()
        }
    }

    fn running(tab: usize) -> Status {
        Status { state: State::Running("sleep".into()), tab, since: Some(Instant::now()) }
    }

    #[test]
    fn a_click_runs_it_then_goes_to_it_and_its_action_stops_it() {
        let mut r = Rig::new(vec![launcher("", &["sleep 5"]), Launcher { id: 2, ..launcher("", &["ls"]) }]);
        let row = r.at(Rig::row(2)) - vec2(60.0, 0.0);
        assert_eq!(r.click(row), [(2, Op::Run)]);
        r.runs.insert(2, running(2));
        r.frame(vec![]);
        // It stays where it was clicked, so that a second click can't start the one that would come there.
        assert_eq!(r.at(Rig::row(2)) - vec2(60.0, 0.0), row);
        assert_eq!(r.click(row), [(2, Op::Show)]);
        let stop = r.at(Rig::row(2).with(("tool", 0)));
        assert_eq!(r.click(stop), [(2, Op::Stop)]);
        // Once the pointer has gone, what runs stands first.
        r.to(pos2(700.0, 300.0));
        assert!(r.at(Rig::row(2)).y < r.at(Rig::row(1)).y);
    }

    #[test]
    fn a_deleted_launcher_can_be_taken_back() {
        let all = vec![launcher("", &["make"]), Launcher { id: 2, ..launcher("", &["ls"]) }, Launcher { id: 3, ..launcher("", &["top"]) }];
        let mut r = Rig::new(all);
        let row = r.at(Rig::row(2));
        r.to(row);
        let delete = r.at(Rig::row(2).with(("tool", 1)));
        assert_eq!(r.click(delete), []);
        assert_eq!(r.cfg.launchers.iter().map(|l| l.id).collect::<Vec<_>>(), [1, 3]);
        let (i, l, _) = r.st.gone.as_ref().unwrap();
        assert_eq!((*i, l.id), (1, 2));
        // The foot's Undo, at the panel's right axis.
        assert_eq!(r.click(pos2(360.0 - 20.0 - 20.0, 700.0 - panels::UNDO_H + 25.0)), []);
        assert_eq!(r.cfg.launchers.iter().map(|l| l.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(r.st.gone.is_none());
    }

    #[test]
    fn the_first_line_says_what_runs_or_what_there_is_to_start() {
        let l = |id, name: &str, dir: &str| Launcher { id, name: name.into(), ..launcher(dir, &["make"]) };
        let all = [l(1, "Site", "/srv/web/app"), l(2, "Ping", ""), l(3, "API", "/srv/api")];
        let here = Some(Path::new("/srv/web"));
        let says = |runs: &[(u64, Status)]| answer(&all, &runs.iter().cloned().collect(), here, |_| false).0;
        assert_eq!(says(&[]), "2 to start here");
        assert_eq!(answer(&all[2..], &Statuses::new(), here, |_| false).0, "1 to start elsewhere");
        // What can't start isn't counted.
        assert_eq!(answer(&all, &Statuses::new(), here, |l| l.id == 1).0, "1 to start here");
        assert_eq!(answer(&all, &Statuses::new(), here, |_| true), ("Nothing to start".into(), "Their folders are gone".into()));
        assert_eq!(says(&[(3, running(1))]), "API runs");
        assert_eq!(says(&[(3, Status { state: State::Starting, ..running(1) })]), "API starts");
        if let Some(t) = Instant::now().checked_sub(std::time::Duration::from_secs(12 * 60)) {
            assert_eq!(says(&[(1, Status { since: Some(t), ..running(1) })]), "Site runs, 12 min");
        }
        assert_eq!(answer(&all, &[(1, running(1)), (3, running(2))].into(), here, |_| false), ("2 run".into(), "Site, API".into()));
        // One that has finished doesn't run.
        assert_eq!(says(&[(1, Status { state: State::Finished, ..running(1) })]), "2 to start here");
    }

    /// In a resizable panel, anything wider than the room it's given makes the panel grow each frame.
    #[test]
    fn editor_keeps_the_panel_width() {
        let ctx = egui::Context::default();
        let theme = Theme::preset("graphite");
        let mut cfg = Config { launchers: vec![launcher("/srv", &["make"])], ..Config::default() };
        let mut st = LaunchpadUi::default();
        st.new_draft(Some(Path::new("/srv/some-project")));
        ctx.style_mut(|s| s.spacing.button_padding = vec2(10.0, 5.0)); // as in the app (wider buttons)
        let mut width = 0.0;
        for _ in 0..20 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                let r = egui::SidePanel::left("t").resizable(true).default_width(340.0).width_range(240.0..=900.0).show(ctx, |ui| {
                    panel(ui, &theme, &mut st, &mut cfg, &Statuses::new(), None, None, &mut Vec::new());
                });
                width = r.response.rect.width();
            });
        }
        assert!(width < 345.0, "panel grew to {width}");
    }

    /// The editor owns the keyboard from its first frame, so the first key typed doesn't leak to the shell.
    #[test]
    fn editor_takes_the_keyboard_at_once() {
        let ctx = egui::Context::default();
        let theme = Theme::preset("graphite");
        let mut cfg = Config::default();
        let mut st = LaunchpadUi::default();
        st.new_draft(None);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| panel(ui, &theme, &mut st, &mut cfg, &Statuses::new(), None, None, &mut Vec::new()));
        });
        assert!(st.typing);
    }

    #[test]
    fn editing_a_launcher_keeps_what_a_newer_version_saved_in_it() {
        let mut l = launcher("~/shop", &["make"]);
        l.extra.insert("env".into(), serde_json::json!({ "PORT": "3000" }));
        let mut ui = LaunchpadUi::default();
        ui.edit(&l);
        let d = ui.draft.as_mut().unwrap();
        d.commands = "make test".into();
        let edited = d.launcher();
        assert_eq!((edited.commands, edited.extra), (vec!["make test".to_string()], l.extra));
    }
}
