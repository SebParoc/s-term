//! Branches and worktrees, as far as they concern panes: the dialog for a new task (what should be done, by which agent, on
//! a branch in a folder of its own or in the focused pane's), going to a worktree's pane, closing the panes of one that is
//! removed, and asking about one whose last pane closed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Id, Rect, RichText, Stroke};

use s_style::form;
use s_style::tokens::role;
use s_style::widgets::Kind;

use super::{look, STerm, CLICK};
use crate::files::Done;
use crate::icons::Icon;
use crate::pane::PaneId;
use crate::worktrees::{self, Finish, Job, Next, Repo, Tree};

/// What is started in the new pane.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Starts {
    Claude,
    Codex,
    Antigravity,
    Nothing,
}

impl Starts {
    /// The command line that starts it with `task` (empty: none).
    fn line(self, task: &str) -> Option<String> {
        let with = |cmd: &str| if task.trim().is_empty() { cmd.to_string() } else { format!("{cmd} {}", quoted(task)) };
        match self {
            Starts::Claude => Some(with("claude")),
            Starts::Codex => Some(with("codex")),
            // (It is handed its task once it shows its input box: `hands`.)
            Starts::Antigravity => Some("agy".into()),
            Starts::Nothing => None,
        }
    }

    /// Whether the task is typed into it once it runs.
    fn hands(self, task: &str) -> bool {
        self == Starts::Antigravity && !task.trim().is_empty()
    }

    fn name(self) -> &'static str {
        match self {
            Starts::Claude => "Claude Code",
            Starts::Codex => "Codex",
            Starts::Antigravity => "Antigravity",
            Starts::Nothing => "Only a terminal",
        }
    }

    /// Its name in `Config::task_agent`.
    fn id(self) -> &'static str {
        match self {
            Starts::Claude => "claude",
            Starts::Codex => "codex",
            Starts::Antigravity => "agy",
            Starts::Nothing => "none",
        }
    }
}

/// `task` as one argument of a command line that bash, zsh and fish read alike. It is typed at a prompt, so it stays on one
/// line, with no control characters; in fish a backslash means something between single quotes too, so it goes outside them.
fn quoted(task: &str) -> String {
    let flat = task.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    // A dash at the front would make it an option, and a lone word may be a command of the agent's own ("review", "update"): with
    // a space it is neither.
    let flat = if flat.starts_with('-') { format!(" {flat}") } else if flat.contains(' ') { flat } else { format!("{flat} ") };
    let mut q = String::from("'");
    for c in flat.chars() {
        match c {
            '\'' => q.push_str("'\\''"),
            '\\' => q.push_str("'\\\\'"),
            c => q.push(c),
        }
    }
    q.push('\'');
    q
}

/// A branch's name for a task: its first words that say something ("Fix the login redirect" is fix-login-redirect), in ASCII.
/// Empty when it has none.
fn name_from(task: &str) -> String {
    // (The small words of English, Spanish and Italian, without their accents.)
    const SMALL: &str = " a an the to of in on at for from with and or that this it its is are be so please can could you we i my our el la los las un una uno unos unas de del al en con y o que para por se su lo il gli le i di da dal della nel nella che per e ed si ";
    let plain = |c: char| match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        // An apostrophe joins ("don't" is dont).
        '\'' | '’' => '\'',
        c if c.is_ascii_alphanumeric() => c,
        _ => ' ',
    };
    let flat: String = task.to_lowercase().chars().map(plain).filter(|c| *c != '\'').collect();
    let mut out = String::new();
    for w in flat.split_whitespace().filter(|w| !SMALL.contains(&format!(" {w} "))).take(4) {
        if !out.is_empty() && out.len() + w.len() >= 32 {
            break;
        }
        if !out.is_empty() {
            out.push('-');
        }
        out.extend(w.chars().take(32));
    }
    out
}

/// `name`, or with the first number that makes it free.
fn free_name(name: String, taken: impl Fn(&str) -> bool) -> String {
    if name.is_empty() || !taken(&name) {
        return name;
    }
    (2..100).map(|n| format!("{name}-{n}")).find(|n| !taken(n)).unwrap_or(name)
}

type Going = Arc<Mutex<(String, Option<Done>)>>;

/// The dialog: the project, what should be done there, and in one line what is decided already: which agent does it, and where, on
/// a branch of its own (its name and where it starts) or in the project's folder. That line opens to be changed.
#[derive(Default)]
pub struct NewBranch {
    /// The project picked in the title. None: the one the side panel follows, the pane's.
    project: Option<PathBuf>,
    task: String,
    /// Who, where and the branch are open to be changed.
    open: bool,
    /// The agents on this computer that aren't on in Settings.
    found: Vec<Starts>,
    /// The branch's name, made from the task until the user writes one.
    name: String,
    named: bool,
    /// None: the main branch.
    from: Option<String>,
    /// The project `from` was picked in.
    root: Option<PathBuf>,
    /// What was picked here; None: as the last time (the settings).
    starts: Option<Starts>,
    here: Option<bool>,
    focused: bool,
    /// Being made: what it is doing, and what came of it.
    going: Option<Going>,
    error: Option<String>,
}

type Left = (Arc<Repo>, Tree);

/// Worktrees whose last pane closed.
#[derive(Default)]
pub struct Leftovers {
    found: Arc<Mutex<Option<Left>>>,
    pub(super) offer: Option<(Left, Instant)>,
}

/// How long the offer stays.
const OFFERED: Duration = Duration::from_secs(40);

/// The worktree a folder is in: the nearest one up that has a `.git`.
fn tree_of(dir: &Path) -> Option<&Path> {
    dir.ancestors().find(|a| a.join(".git").exists())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl STerm {
    /// Opens the dialog, with the branch `name` in it if there is one to go on with.
    pub(super) fn new_branch(&mut self, name: Option<String>) {
        self.palette.open = false;
        let here = name.is_some().then_some(false);
        // (What was written the last time and not started is still there; a branch to go on with is something else.)
        let mut was = if name.is_none() { self.unsent.take() } else { None };
        // (Its project was closed meanwhile: the task is for the one the title names.)
        if let Some(b) = was.as_mut().filter(|b| b.project.as_ref().is_some_and(|p| !self.projects.list().iter().any(|o| o.root == *p))) {
            b.project = None;
        }
        self.branching = Some(match was {
            Some(was) => NewBranch { found: self.could_turn_on(), focused: false, error: None, ..was },
            None => NewBranch { named: name.is_some(), name: name.unwrap_or_default(), here, found: self.could_turn_on(), ..Default::default() },
        });
        self.sidebar.want_trees = true;
    }

    /// Screenshot mode's `newtask=<text>`: the dialog, with this typed.
    pub(super) fn new_task_demo(&mut self, task: &str) {
        self.new_branch(None);
        if let Some(st) = &mut self.branching {
            st.task = task.to_string();
        }
    }

    pub(super) fn close_new_branch(&mut self) {
        // (What is being made goes on, and shows when it is done.)
        if self.branching.as_ref().is_none_or(|b| b.going.is_none()) {
            if let Some(b) = self.branching.take().filter(|b| !b.task.trim().is_empty()) {
                self.unsent = Some(b);
            }
            self.leave_trees();
        }
    }

    /// The agents that can be started: those on in Settings.
    fn starters(&self) -> Vec<(Starts, &'static str)> {
        let c = &self.config;
        [(c.show_claude, Starts::Claude), (c.show_codex, Starts::Codex), (c.show_antigravity, Starts::Antigravity), (true, Starts::Nothing)].into_iter().filter(|a| a.0).map(|a| (a.1, a.1.name())).collect()
    }

    /// Whether each agent that isn't on in Settings is on this computer: found when the dialog opens, for it to offer.
    fn could_turn_on(&self) -> Vec<Starts> {
        let on = self.starters();
        super::setup::on_this_computer().into_iter().zip([Starts::Claude, Starts::Codex, Starts::Antigravity]).filter(|(here, s)| *here && !on.iter().any(|o| o.0 == *s)).map(|(_, s)| s).collect()
    }

    /// The projects a task can go to: `at`, where it goes unless another is picked, then the others that are open here.
    fn task_projects(&self, at: &crate::projects::Place) -> Vec<(PathBuf, String)> {
        let mut all = vec![(at.root.clone(), if at.repo { at.name.clone() } else { tilde(&at.root) }, at.branch.clone())];
        all.extend(self.projects.list().iter().filter(|p| p.branch.is_some() && p.root != at.root).map(|p| (p.root.clone(), p.name.clone(), p.branch.clone())));
        super::finder::told_apart(all)
    }

    /// The dialog is done with the repository.
    fn leave_trees(&mut self) {
        self.sidebar.want_trees = false;
        if let Some(t) = &mut self.task_trees {
            t.watch(None);
        }
    }

    pub(super) fn new_branch_ui(&mut self, ctx: &egui::Context) {
        let Some(mut st) = self.branching.take() else { return };
        // ---- what came of it
        let done = st.going.as_ref().and_then(|g| lock(g).1.take());
        if let Some(d) = done {
            st.going = None;
            if d.failed {
                (st.error, st.focused, st.open) = (Some(d.text), false, true);
                self.telling.first = None;
            } else {
                self.sidebar.tell(d);
                self.leave_trees();
                return;
            }
        }
        let theme = self.theme.clone();
        let screen = ctx.screen_rect();
        let mut close = false;
        egui::Area::new(Id::new("s-term-new-branch-backdrop")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), CLICK);
            ui.painter().rect_filled(r, 0.0, self.look.shade(130));
            close = resp.clicked();
        });
        // ---- which project: the one the side panel follows (the pane's, or the Branches page's), or another picked in the title
        let pane = self.focused_cwd();
        let usual = self.sidebar.snapshot().filter(|s| s.git.is_some()).map(|s| s.root.clone()).or_else(|| pane.clone()).unwrap_or_else(|| PathBuf::from("/"));
        let usual = self.projects.place(&usual);
        let projects = self.task_projects(&usual);
        let at = match &st.project {
            Some(p) => self.projects.place(p),
            None => usual,
        };
        // (A branch to start from is one of the project it was picked in.)
        if st.root.as_ref().is_some_and(|r| *r != at.root) {
            st.from = None;
        }
        st.root = Some(at.root.clone());
        let repo = if st.project.is_some() {
            let trees = self.task_trees.get_or_insert_with(|| worktrees::Trees::new(ctx.clone()));
            trees.watch(Some(&at.root));
            trees.snapshot()
        } else {
            self.sidebar.repo()
        };
        // Here is the pane's own folder, when the pane is in that project.
        let in_pane = pane.as_ref().is_some_and(|d| self.projects.place(d).root == at.root);
        let folder = if in_pane { pane.clone().unwrap_or_default() } else { at.root.clone() };
        let starters = self.starters();
        let mut starts = st.starts.or_else(|| starters.iter().map(|s| s.0).find(|s| s.id() == self.config.task_agent)).filter(|s| starters.iter().any(|o| o.0 == *s)).unwrap_or(starters[0].0);
        let mut here = !at.repo || st.here.unwrap_or(self.config.task_here);
        let width = (screen.width() - 40.0).min(560.0);
        let pos = pos2(screen.center().x - width / 2.0, (screen.center().y - 270.0).max(screen.min.y + 20.0));
        let mut go = false;
        let mut turn_on = None;
        // What it comes to: a job for a branch, or where a pane is open already.
        let (mut job, mut open_at) = (None, None);
        egui::Area::new(Id::new("s-term-new-branch")).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
            crate::glass::frame(ui, &theme, 18.0, theme.panel, crate::glass::Lift::High, 22.0, |ui| {
                ui.set_width(width - 44.0);
                let say = |ui: &mut egui::Ui, s: String| {
                    ui.add(egui::Label::new(role::SMALL.rich(ui.ctx(), s).color(theme.ink.secondary)).wrap());
                };
                // ---- where to: the project, in the title
                if let Some(i) = title_ui(ui, &theme, &projects, projects.iter().position(|p| p.0 == at.root).unwrap_or(0)) {
                    st.project = (i > 0).then(|| projects[i].0.clone());
                    (st.from, st.error, st.focused) = (None, None, false);
                }
                ui.add_space(12.0);
                // ---- what
                let take = !std::mem::replace(&mut st.focused, true);
                let (enter, changed) = task_field(ui, &theme, &mut st.task, "What should it do? Such as: fix the redirect after login", take);
                go = enter;
                if changed {
                    st.error = None;
                }
                // ---- the branch: named after the task until a name is written
                if let Some(repo) = repo.as_ref().filter(|_| !here && !st.named && st.going.is_none()) {
                    st.name = free_name(name_from(&st.task), |n| repo.branch(n).is_some() || repo.remote.iter().any(|(_, short)| short == n));
                }
                // ---- what is decided already, in a line, and the way to change it
                ui.add_space(8.0);
                let name = st.name.trim_end_matches(['-', '/', '.']).to_string();
                let base = repo.as_ref().and_then(|r| r.base.clone()).unwrap_or_else(|| "HEAD".into());
                let spot = match &repo {
                    _ if !at.repo => Spot::Folder { pane: true, branch: None },
                    _ if here => Spot::Folder { pane: in_pane, branch: at.branch.as_deref() },
                    None => Spot::Looking,
                    Some(r) => match r.branch(&name) {
                        Some(b) => Spot::Old { name: &name, open: b.tree.is_some() },
                        None if r.remote.iter().any(|(_, short)| *short == name) => Spot::Old { name: &name, open: false },
                        None => Spot::New { name: &name, from: st.from.as_deref().unwrap_or(&base) },
                    },
                };
                let who = starters.iter().find(|s| s.0 == starts).map_or("", |s| s.1);
                if line_ui(ui, &theme, &decided(who, &spot), st.open) {
                    st.open ^= true;
                }
                // ---- no agent is on, though there may be one here
                if starters.len() == 1 {
                    ui.add_space(4.0);
                    match st.found.first() {
                        Some(s) => {
                            say(ui, format!("{} is on this computer, but not turned on in S-term.", s.name()));
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                for s in &st.found {
                                    if form::button(ui, &theme, Kind::Secondary, &format!("Turn on {}", s.name())).clicked() {
                                        turn_on = Some(*s);
                                    }
                                }
                            });
                        }
                        None => say(ui, "No agent was found on this computer. Once one is installed, turn it on in Settings, under AI tools.".into()),
                    }
                }
                if st.open {
                    // ---- who
                    if starters.len() > 1 {
                        super::settings::row(ui, &theme, "Who", "", |ui| {
                            if form::segmented(ui, &theme, "Who", &mut starts, &starters).changed() {
                                st.starts = Some(starts);
                            }
                        });
                    }
                    // ---- where
                    if !at.repo {
                        super::settings::row(ui, &theme, "Where", "A branch of its own needs a git repository, and this folder isn't in one.", |ui| {
                            ui.label(role::BODY.rich(ui.ctx(), tilde(&folder)).color(theme.ink.primary));
                        });
                    } else {
                        let what = if here { format!("In {}, beside whatever else works there.", tilde(&folder)) } else { "In a folder of its own, so that agents can work on several at once.".to_string() };
                        super::settings::row(ui, &theme, "Where", &what, |ui| {
                            if form::segmented(ui, &theme, "Where", &mut here, &[(false, "A branch of its own"), (true, if in_pane { "Here" } else { "Its folder" })]).changed() {
                                st.here = Some(here);
                            }
                        });
                    }
                }
                let task = st.task.trim().to_string();
                let mut ready = here;
                let mut label = if starts == Starts::Nothing { "Open a tab" } else { "Start" };
                if let Some(repo) = repo.as_ref().filter(|_| !here) {
                    if st.open {
                        ui.add_space(12.0);
                        // (Spaces become dashes as they are typed.)
                        let field = form::Field::new(&mut st.name, "The branch's name, such as fix-login").id_salt("s-term-new-branch-name").show(ui, &theme).response;
                        if field.changed() {
                            st.name = worktrees::branch_name(&st.name);
                            st.named = !st.name.is_empty();
                            st.error = None;
                        }
                        go |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.add_space(8.0);
                    }
                    // ---- what there is of that name
                    let name = st.name.trim_end_matches(['-', '/', '.']).to_string();
                    let there = repo.branch(&name);
                    let place = there.and_then(|b| b.tree.as_ref());
                    let far = repo.remote.iter().find(|(_, short)| *short == name);
                    let new = !name.is_empty() && there.is_none() && far.is_none();
                    if st.open {
                        // (Its name is enough: it is always beside the project.)
                        let folder = worktrees::folder_for(repo.main_path(), &name).file_name().unwrap_or_default().to_string_lossy().into_owned();
                        match (there, place, far) {
                            _ if name.is_empty() => {
                                let free: Vec<_> = repo.branches.iter().filter(|b| b.tree.is_none() && Some(&b.name) != repo.base.as_ref() && !b.done()).take(4).collect();
                                if !free.is_empty() {
                                    say(ui, "Or go on with one there is:".into());
                                    ui.horizontal_wrapped(|ui| {
                                        for b in free {
                                            if form::button(ui, &theme, Kind::Ghost, &b.name).on_hover_text(format!("{}\n{}", b.subject, b.standing(&base))).clicked() {
                                                (st.name, st.named) = (b.name.clone(), true);
                                            }
                                        }
                                    });
                                }
                            }
                            (Some(_), Some(p), _) => say(ui, format!("{name} is in {} already.", tilde(p))),
                            (Some(b), None, _) => say(ui, format!("{name} exists ({}). It goes on in the folder {folder}.", b.standing(&base))),
                            (None, _, Some((full, _))) => say(ui, format!("{full} is on the remote. It goes on in the folder {folder}.")),
                            _ => say(ui, format!("In the folder {folder}, beside the project. The .env files and Claude Code's local settings are copied there.")),
                        }
                        // ---- where it starts
                        let current = repo.tree(&repo.root).and_then(|t| t.branch.clone()).filter(|b| *b != base);
                        let remote = repo.branch(&base).and_then(|b| b.upstream.clone());
                        // (The list is as wide as its longest name, and stays in the column.)
                        let most = ui.available_width() - 60.0;
                        let mut from = vec![(None, base.clone())];
                        from.extend(remote.map(|r| (Some(r.clone()), cut(ui, &r, ", as last fetched", most))));
                        from.extend(current.map(|c| (Some(c.clone()), cut(ui, &c, if in_pane { ", this pane's branch" } else { ", the one it is on" }, most))));
                        if from.len() > 1 && (new || name.is_empty()) {
                            super::settings::row(ui, &theme, "Starts from", "", |ui| {
                                let options: Vec<(Option<String>, &str)> = from.iter().map(|(v, l)| (v.clone(), l.as_str())).collect();
                                form::select(ui, &theme, "Starts from", &mut st.from, &options);
                            });
                        }
                    }
                    // (Where a pane is open already, it goes to that pane; with a task, to its agent.)
                    let open = place.filter(|p| !self.panes_in(p).is_empty());
                    ready = !name.is_empty();
                    label = match (place, new || name.is_empty()) {
                        _ if open.is_some() && task.is_empty() => "Go there",
                        _ if starts != Starts::Nothing => "Start",
                        (None, true) => "Create it",
                        _ => "Open it",
                    };
                    open_at = open.cloned();
                    job = ready.then(|| Job::Make { root: repo.root.clone(), name, from: Some(st.from.clone().unwrap_or(base.clone())), run: starts.line(&task) });
                }
                if let Some(e) = &st.error {
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(role::SMALL.rich(ui.ctx(), e).color(theme.tone.bad.fg)).wrap());
                }
                // ---- the buttons, and beside them what is still missing
                ui.add_space(18.0);
                let going = st.going.as_ref().map(|g| lock(g).0.clone());
                let (busy, missing) = (going.is_some(), if !here && repo.is_none() { "Looking at the repository…" } else { "Write what it should do" });
                let buttons = |ui: &mut egui::Ui| {
                    if !busy {
                        go |= look::main_button(ui, &theme, label, Some("Enter"), ready).clicked();
                        close |= form::button(ui, &theme, Kind::Secondary, "Cancel").clicked();
                    }
                };
                look::dialog_foot(ui, buttons, |ui| {
                    let said = match going {
                        Some(g) => {
                            ui.add(egui::Spinner::new().size(16.0).color(theme.accent));
                            g
                        }
                        None if !ready => missing.to_string(),
                        None if !task.is_empty() => "Shift+Enter begins a line".into(),
                        None => return,
                    };
                    ui.add(egui::Label::new(role::SMALL.rich(ui.ctx(), said).color(theme.ink.secondary)).truncate());
                });
                go &= ready && !busy;
            });
        });
        if let Some(s) = turn_on {
            match s {
                Starts::Claude => self.config.show_claude = true,
                Starts::Codex => self.config.show_codex = true,
                Starts::Antigravity => self.config.show_antigravity = true,
                Starts::Nothing => {}
            }
            st.found.retain(|f| *f != s);
            (st.starts, st.focused) = (Some(s), false);
        }
        if go {
            (self.config.task_agent, self.telling.first) = (starts.id().into(), None);
            if at.repo {
                self.config.task_here = here;
            }
            let task = st.task.trim().to_string();
            // Nothing is left to wait for: a tab here, or a pane that is open there.
            let there = open_at.map(|p: PathBuf| (self.panes_in(&p), p));
            if here || there.is_some() {
                self.leave_trees();
                match there.filter(|_| !here) {
                    Some((_, path)) if task.is_empty() => self.open_tree(path, None),
                    Some((panes, path)) => match panes.into_iter().find(|id| self.sidebar.agents.iter().any(|a| a.window.is_none() && a.pane == *id)) {
                        // (Its agent has the task in its field, for the user to send: it may be in the middle of something.)
                        Some(id) => self.write_draft(id, task),
                        None => self.start_in(Some(path), starts, &task),
                    },
                    None => self.start_in(Some(folder), starts, &task),
                }
                return;
            }
            if let Some(job) = job {
                self.telling.first = starts.hands(&task).then_some(task);
                let state = Arc::new(Mutex::new((String::new(), None)));
                (st.going, st.error) = (Some(state.clone()), None);
                let ctx = ctx.clone();
                let work = move || {
                    let d = worktrees::run(job, &|s| {
                        lock(&state).0 = s;
                        ctx.request_repaint();
                    });
                    lock(&state).1 = Some(d);
                    ctx.request_repaint();
                };
                let _ = std::thread::Builder::new().name("s-term-worktree".into()).spawn(work);
            }
        }
        self.branching = Some(st);
        if close {
            self.close_new_branch();
        }
    }

    /// A new tab in `dir`, with an agent started in it on `task`.
    fn start_in(&mut self, dir: Option<PathBuf>, starts: Starts, task: &str) {
        let Some(pane) = self.open_tab_at(dir) else { return };
        self.to_type.extend(starts.line(task).map(|l| (pane, l, Instant::now())));
        if starts.hands(task) {
            self.tell((None, pane), task.to_string(), true);
        }
    }

    // ------------------------------------------------------------------------------- panes

    /// This window's panes in the worktree at `path`.
    fn panes_in(&self, path: &Path) -> Vec<PaneId> {
        let mut v: Vec<PaneId> = self.panes.iter().filter(|(_, p)| p.cwd().is_some_and(|d| tree_of(&d) == Some(path))).map(|(id, _)| *id).collect();
        v.sort_unstable();
        v
    }

    /// Goes to a pane in the worktree at `path`, an agent's first, here or in another window; or opens a tab there, with
    /// `run` typed at its prompt.
    pub(super) fn open_tree(&mut self, path: PathBuf, run: Option<String>) {
        // (The task of the agent that starts there, when it can't be on its command line.)
        let first = self.telling.first.take();
        let here = self.panes_in(&path);
        let agent = |id: &PaneId| self.sidebar.agents.iter().any(|a| a.window.is_none() && a.pane == *id);
        if let Some(id) = here.iter().copied().find(agent).or(here.first().copied()) {
            self.focus_pane(id);
            return;
        }
        let away = self.sidebar.agents.iter().find(|a| a.window.is_some() && std::fs::read_link(format!("/proc/{}/cwd", a.pgid)).is_ok_and(|d| tree_of(&d) == Some(&path)));
        if let Some((w, p)) = away.and_then(|a| Some((a.window?, a.pane))) {
            self.peers.focus(w, p);
            return;
        }
        if let Some(pane) = self.open_tab_at(Some(path)) {
            self.to_type.extend(run.map(|r| (pane, r, Instant::now())));
            if let Some(task) = first {
                self.tell((None, pane), task, true);
            }
        }
    }

    /// Ends a worktree. Its panes here don't hold it back: they are closed once all that can fail is done.
    pub(super) fn finish_tree(&mut self, mut f: Finish) {
        f.mine = self.panes_in(&f.path).iter().filter_map(|id| Some(self.panes.get(id)?.shell_pid())).collect();
        self.sidebar.branch_job(Job::Finish(f));
    }

    /// What an operation left for the app to do.
    pub(super) fn next_step(&mut self, next: Next) {
        match next {
            Next::Open(path, run) => self.open_tree(path, run),
            Next::CloseThen(path, job) => {
                let ids = self.panes_in(&path);
                // (The window would close with its last pane.)
                if ids.len() == self.panes.len() {
                    if let Job::Finish(f) = &*job {
                        self.open_tab_at(Some(f.root.clone()));
                    }
                }
                for id in ids {
                    self.remember_pane(id);
                    self.drop_pane(id);
                }
                self.sidebar.branch_job(*job);
            }
        }
    }

    /// Sends a message the user wrote in Review or in the viewer (`comment`) to the agent in `pane`. It is typed into its input
    /// box and sent only once it shows there.
    pub(super) fn tell_agent(&self, pane: PaneId, text: String, comment: bool) {
        let told = self.sidebar.told(comment);
        let Some(p) = self.panes.get(&pane) else { return told(Err("That pane was closed.".into())) };
        let handle = p.handle();
        let _ = std::thread::Builder::new().name("s-term-tell".into()).spawn(move || told(handle.send(&text)));
    }

    // ------------------------------------------------------------------------------- left behind

    /// A pane that was in `dir` closed. If that was the last one in a worktree, what is left there is looked at, and the
    /// user is asked what to do with it.
    pub(super) fn left(&self, dir: Option<PathBuf>) {
        let Some(dir) = dir.filter(|_| self.config.offer_cleanup) else { return };
        let Some(root) = tree_of(&dir).filter(|r| r.join(".git").is_file()).map(Path::to_path_buf) else { return };
        if !self.panes_in(&root).is_empty() {
            return;
        }
        let (found, ctx) = (self.leftovers.found.clone(), self.ctx.clone());
        let _ = std::thread::Builder::new().name("s-term-left".into()).spawn(move || {
            if let Some((repo, t)) = worktrees::left_behind(&root) {
                *lock(&found) = Some((Arc::new(repo), t));
                ctx.request_repaint();
            }
        });
    }

    /// "Finished with fix-login?", at the bottom of the terminal area, after the last pane in that worktree closed.
    pub(super) fn leftover_offer(&mut self, ctx: &egui::Context, area: egui::Rect) {
        if let Some(l) = lock(&self.leftovers.found).take() {
            self.leftovers.offer = Some((l, Instant::now()));
        }
        let Some(((repo, t), since)) = &self.leftovers.offer else { return };
        if self.modal_open() || self.hist.offer.is_some() || area == egui::Rect::NOTHING {
            return;
        }
        // (Opened again, or nobody answered.)
        if since.elapsed() > OFFERED || !self.panes_in(&t.path).is_empty() {
            self.leftovers.offer = None;
            return;
        }
        ctx.request_repaint_after(OFFERED.saturating_sub(since.elapsed()) + Duration::from_millis(50));
        let theme = &self.theme;
        let name = t.branch.clone().unwrap_or_else(|| t.name());
        let base = repo.base.as_deref().unwrap_or("main");
        let mut facts = vec![];
        if t.changed + t.untracked > 0 {
            facts.push(format!("{} not committed", t.uncommitted()));
        }
        facts.extend(t.branch.as_ref().and_then(|b| repo.branch(b)).map(|b| b.standing(base)));
        let path = t.path.clone();
        let detail = std::iter::once("Its worktree is still there".to_string()).chain(facts).collect::<Vec<_>>().join(" · ");
        let card = super::chrome::Offer { id: "s-term-leftover", icon: Icon::Git, tint: theme.accent2, title: &format!("Finished with {name}?"), detail: &detail, button: "Clean up…", tip: "Shows what would go, and asks", no: "Keep it" };
        let (open, dismiss) = card.show(ctx, theme, area);
        if open {
            // The panel shows the repository of the focused pane, which may be another one.
            let elsewhere = self.sidebar.snapshot().and_then(|s| s.git.as_ref().map(|_| s.root.clone())).is_none_or(|r| repo.tree(&r).is_none());
            if elsewhere {
                self.open_tab_at(Some(repo.main_path().to_path_buf()));
            }
            self.sidebar.show_branches(false, Some(path));
        }
        if open || dismiss {
            self.leftovers.offer = None;
        }
    }
}

impl Leftovers {
    /// The offer to clean up is on the screen.
    pub(super) fn offered(&self) -> bool {
        self.offer.is_some()
    }
}

pub(super) fn tilde(p: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.as_deref().and_then(|h| p.strip_prefix(h).ok()).map_or_else(|| p.display().to_string(), |r| format!("~/{}", r.display()))
}

/// Where the task goes, for the line that says it.
enum Spot<'a> {
    /// The pane's folder, or the project's when no pane in view is there; and the branch it is on.
    Folder { pane: bool, branch: Option<&'a str> },
    /// Git is still being asked.
    Looking,
    New { name: &'a str, from: &'a str },
    /// A branch there is; open in a folder already, or not.
    Old { name: &'a str, open: bool },
}

/// What is decided already: "Claude Code · on its own branch fix-login, from main". Each piece, and whether it stands out.
fn decided<'a>(who: &'a str, spot: &Spot<'a>) -> Vec<(&'a str, bool)> {
    let mut v = vec![(who, true), ("  ·  ", false)];
    match *spot {
        Spot::Folder { pane, branch } => {
            v.push((if pane { "here, in this pane's folder" } else { "in the project's folder" }, false));
            v.extend(branch.into_iter().flat_map(|b| [(", on ", false), (b, true)]));
        }
        Spot::Looking => v.push(("on a branch of its own", false)),
        // (The place it starts from keeps to one line.)
        Spot::New { name: "", from } => v.extend([("on a branch of its own, from\u{a0}", false), (from, true)]),
        Spot::New { name, from } => v.extend([("on its own branch\u{a0}", false), (name, true), (", from\u{a0}", false), (from, true)]),
        Spot::Old { name, open } => v.extend([("goes on with ", false), (name, true), (if open { ", in the folder it has" } else { ", in a folder of its own" }, false)]),
    }
    v
}

/// That line, and at its right what opens (or closes) the rest: true when it was pressed.
fn line_ui(ui: &mut egui::Ui, theme: &crate::theme::Theme, said: &[(&str, bool)], open: bool) -> bool {
    let change = ui.painter().layout_no_wrap("Change".into(), look::ui(13.0, look::W::SemiBold), theme.tone.accent.fg);
    let button = vec2(change.size().x + 18.0, 28.0);
    let mut job = egui::text::LayoutJob::default();
    for (words, strong) in said {
        let (font, ink) = if *strong { (look::ui(13.0, look::W::Medium), theme.ink.primary) } else { (look::ui(13.0, look::W::Regular), theme.ink.secondary) };
        job.append(words, 0.0, egui::TextFormat::simple(font, ink));
    }
    job.wrap.max_width = ui.available_width() - button.x - 16.0;
    let words = ui.painter().layout_job(job);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), (words.size().y + 12.0).max(button.y)), egui::Sense::hover());
    ui.painter().galley(pos2(r.min.x, r.min.y + 6.0), words, theme.ink.secondary);
    let b = Rect::from_min_size(pos2(r.max.x - button.x, r.min.y), button);
    let resp = ui.interact(b, Id::new("s-term-new-branch-change"), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, "Change"));
    let ink = if resp.hovered() { theme.ink.primary } else { theme.tone.accent.fg };
    ui.painter().galley_with_override_text_color(pos2(b.min.x, b.center().y - change.size().y / 2.0), change, ink);
    s_style::widgets::chevron(ui.painter(), pos2(b.max.x - 5.0, b.center().y), if open { 3.0 } else { 1.0 }, ink);
    s_style::focus::ring(ui, resp.id, b.expand2(vec2(4.0, 0.0)), 6.0, theme);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Who does it, where, and the branch it starts from").clicked()
}

/// "New task in clasificador ▾": the title, with the project to be picked from the others that are open (`at` is the one it goes to
/// now). Returns the one picked.
fn title_ui(ui: &mut egui::Ui, theme: &crate::theme::Theme, projects: &[(PathBuf, String)], at: usize) -> Option<usize> {
    let font = role::TITLE.font(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), egui::Sense::hover());
    let before = look::text_cut(ui.painter(), pos2(r.min.x, r.center().y), "New task in", font.clone(), theme.ink.secondary, r.width());
    let several = projects.len() > 1;
    let name = projects.get(at).map_or("", |p| p.1.as_str());
    let room = r.max.x - before.max.x - 7.0 - if several { 24.0 } else { 0.0 };
    let shown = look::text_cut(ui.painter(), pos2(before.max.x + 7.0, r.center().y), name, font, theme.ink.primary, room);
    if !several {
        return None;
    }
    let hit = Rect::from_min_max(pos2(shown.min.x - 6.0, r.min.y), pos2(shown.max.x + 24.0, r.max.y));
    let resp = ui.interact(hit, Id::new("s-term-new-branch-project"), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo { current_text_value: Some(name.to_string()), ..egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Project") });
    let popup = resp.id.with("list");
    let was = ui.memory(|m| m.is_popup_open(popup));
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    if resp.hovered() || was {
        ui.painter().rect_filled(hit, 7.0, theme.surface.hover.gamma_multiply(0.6));
        look::text_cut(ui.painter(), shown.left_center(), name, role::TITLE.font(ui.ctx()), theme.ink.primary, room);
    }
    s_style::widgets::chevron(ui.painter(), pos2(shown.max.x + 13.0, r.center().y + 1.0), if was { 3.0 } else { 1.0 }, theme.ink.secondary);
    s_style::focus::ring(ui, resp.id, hit, 7.0, theme);
    let mut picked = None;
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let w = projects.iter().map(|p| ui.painter().layout_no_wrap(p.1.clone(), look::ui(13.0, look::W::Medium), theme.ink.primary).size().x).fold(140.0, f32::max).min(r.width() - 60.0) + 48.0;
        for (i, (root, name)) in projects.iter().enumerate() {
            let (o, resp) = ui.allocate_exact_size(vec2(w, 30.0), egui::Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, i == at, name));
            if !was && i == at {
                resp.request_focus();
            }
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(o, 6.0, theme.surface.hover);
            }
            if i == at {
                crate::icons::draw(ui.painter(), Icon::Check, crate::icons::center_rect(pos2(o.min.x + 14.0, o.center().y), 12.0), theme.tone.accent.fg);
            }
            look::text_cut(ui.painter(), pos2(o.min.x + 30.0, o.center().y), name, look::ui(13.0, look::W::Medium), theme.ink.primary, w - 38.0);
            if resp.on_hover_text(tilde(root)).clicked() {
                picked = Some(i);
            }
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.memory_mut(|m| m.close_popup());
        }
    });
    picked
}

/// `name` and what is said of it, no wider than `most`: the name gives way.
fn cut(ui: &egui::Ui, name: &str, said: &str, most: f32) -> String {
    let wide = |s: &str| ui.painter().layout_no_wrap(s.to_string(), egui::FontId::proportional(13.0), egui::Color32::WHITE).size().x;
    let (mut short, whole) = (name.to_string(), format!("{name}{said}"));
    if wide(&whole) <= most {
        return whole;
    }
    while !short.is_empty() && wide(&format!("{short}…{said}")) > most {
        short.pop();
    }
    format!("{short}…{said}")
}

/// The field for the task: like s-style's, from two lines to six, then it scrolls. Returns whether Enter was pressed in it
/// (Shift+Enter begins a line), and whether it changed.
fn task_field(ui: &mut egui::Ui, theme: &crate::theme::Theme, text: &mut String, hint: &str, take: bool) -> (bool, bool) {
    let id = Id::new("s-term-new-task");
    let font = s_style::tokens::role::BODY.font(ui.ctx());
    let line = ui.fonts(|f| f.row_height(&font));
    let had = ui.memory(|m| m.has_focus(id));
    let enter = had && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, modifiers, .. } if !modifiers.shift)));
    let (pad_x, pad_y) = (12.0, 9.0);
    let w = ui.available_width();
    let rows = ui.painter().layout(text.clone(), font.clone(), theme.ink.primary, w - 2.0 * pad_x).size().y;
    let (r, _) = ui.allocate_exact_size(vec2(w, (rows.clamp(2.0 * line, 6.0 * line) + 2.0 * pad_y).ceil()), egui::Sense::hover());
    let t = ui.ctx().animate_bool_with_time(id.with("on"), had, 0.1);
    let edge = 1.0 + 0.5 * t;
    ui.painter().rect_filled(r, 8.0, theme.surface.sunk);
    ui.painter().rect_stroke(r.shrink(edge / 2.0), 8.0, Stroke::new(edge, crate::theme::lerp_color(theme.line.subtle, theme.line.focus, t)));
    let inner = Rect::from_min_max(r.min + vec2(pad_x, pad_y), r.max - vec2(pad_x, pad_y));
    let mut fui = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    let edit = egui::TextEdit::multiline(text)
        .id(id)
        .frame(false)
        .margin(egui::Margin::ZERO)
        .font(font)
        .text_color(theme.ink.primary)
        .hint_text(RichText::new(hint).color(theme.ink.tertiary))
        .desired_rows(2)
        .desired_width(inner.width())
        .return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter));
    let out = egui::ScrollArea::vertical().id_salt(id.with("scroll")).max_height(inner.height()).min_scrolled_height(0.0).auto_shrink(false).drag_to_scroll(false).show(&mut fui, |ui| ui.add(edit));
    super::dialog_scroll(ui, out.id);
    if take {
        out.inner.request_focus();
    }
    (enter, out.inner.changed())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the user wrote reaches the agent as one argument, whatever is in it, in each shell a pane may run.
    #[test]
    fn a_task_is_one_argument_in_every_shell() {
        assert_eq!(quoted("Fix the login"), "'Fix the login'");
        assert_eq!(quoted("don't"), "'don'\\''t '");
        assert_eq!(quoted(" two\nlines\tand \x1b[2J a \r key "), "'two lines and [2J a key'");
        assert_eq!((quoted("--help me"), quoted("review")), ("' --help me'".into(), "'review '".into()));
        // (Only harmless commands in it: if the quoting is ever wrong, the shell runs them.)
        let task = "Don't `echo a`; $(echo b) $HOME ~ \\ \\\\ \"quotes\" !! 'ñ' * | & \\";
        for shell in ["bash", "zsh", "fish"] {
            let Ok(out) = std::process::Command::new(shell).args(["-c", &format!("printf '%s|' {}", quoted(task))]).output() else { continue };
            assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{task}|"), "{shell}");
        }
        assert_eq!(Starts::Claude.line("a b").as_deref(), Some("claude 'a b'"));
        assert_eq!((Starts::Codex.line(" ").as_deref(), Starts::Nothing.line("a b")), (Some("codex"), None));
        assert_eq!((Starts::Antigravity.line("a b").as_deref(), Starts::Antigravity.hands("a b"), Starts::Antigravity.hands(" "), Starts::Claude.hands("a b")), (Some("agy"), true, false, false));
    }

    /// The line under the task says who, where and from what, and the branch's name once there is one.
    #[test]
    fn what_is_decided_is_said_in_a_line() {
        let said = |s: Spot| decided("Claude Code", &s).iter().map(|p| p.0).collect::<String>().replace('\u{a0}', " ");
        assert_eq!(said(Spot::New { name: "", from: "main" }), "Claude Code  ·  on a branch of its own, from main");
        assert_eq!(said(Spot::New { name: "fix-login", from: "main" }), "Claude Code  ·  on its own branch fix-login, from main");
        assert_eq!(said(Spot::Old { name: "fix-login", open: true }), "Claude Code  ·  goes on with fix-login, in the folder it has");
        assert_eq!(said(Spot::Folder { pane: true, branch: Some("main") }), "Claude Code  ·  here, in this pane's folder, on main");
        assert_eq!(said(Spot::Folder { pane: false, branch: None }), "Claude Code  ·  in the project's folder");
    }

    #[test]
    fn a_branch_is_named_after_its_task() {
        assert_eq!(name_from("Fix the login redirect"), "fix-login-redirect");
        assert_eq!(name_from("Please don't cut names in src/app/roster.rs, and add tests"), "dont-cut-names-src");
        assert_eq!(name_from("Añade un modo oscuro a la página"), "anade-modo-oscuro-pagina");
        assert_eq!(name_from("Correggi il più grave degli errori"), "correggi-piu-grave-degli");
        assert_eq!((name_from(""), name_from("¿?  the")), (String::new(), String::new()));
        let long = name_from("internationalization of supercalifragilistic configuration");
        assert!(long.len() <= 32 && long == "internationalization", "{long}");
        for t in ["Fix the login redirect", "-x --y", "a.lock ../b", "日本語 text"] {
            let n = name_from(t);
            assert_eq!(n, worktrees::branch_name(&n), "git takes it as it is");
        }
        let taken = |n: &str| ["fix", "fix-2"].contains(&n);
        assert_eq!((free_name("fix".into(), taken), free_name("new".into(), taken), free_name(String::new(), |_| true)), ("fix-3".into(), "new".into(), String::new()));
    }
}
