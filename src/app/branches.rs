//! Branches and worktrees, as far as they concern panes: the dialog for a new task (what should be done, by which agent, on
//! a branch in a folder of its own or in the focused pane's), going to a worktree's pane, closing the panes of one that is
//! removed, and asking about one whose last pane closed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Id, Rect, RichText, Stroke};

use s_style::form;
use s_style::widgets::Kind;

use super::{STerm, CLICK};
use crate::files::Done;
use crate::icons::Icon;
use crate::pane::PaneId;
use crate::theme::c32;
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

/// The dialog: what should be done, which agent does it, and where: on a branch of its own (its name and where it starts), or
/// in the focused pane's folder.
#[derive(Default)]
pub struct NewBranch {
    task: String,
    /// The branch's name, made from the task until the user writes one.
    name: String,
    named: bool,
    /// None: the main branch.
    from: Option<String>,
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
        self.branching = Some(NewBranch { named: name.is_some(), name: name.unwrap_or_default(), here, ..Default::default() });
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
            self.branching = None;
            self.sidebar.want_trees = false;
        }
    }

    /// The agents that can be started: those on in Settings.
    fn starters(&self) -> Vec<(Starts, &'static str)> {
        let c = &self.config;
        let all = [(c.show_claude, Starts::Claude, "Claude Code"), (c.show_codex, Starts::Codex, "Codex"), (c.show_antigravity, Starts::Antigravity, "Antigravity"), (true, Starts::Nothing, "Only a terminal")];
        all.into_iter().filter(|a| a.0).map(|a| (a.1, a.2)).collect()
    }

    pub(super) fn new_branch_ui(&mut self, ctx: &egui::Context) {
        let Some(mut st) = self.branching.take() else { return };
        // ---- what came of it
        let done = st.going.as_ref().and_then(|g| lock(g).1.take());
        if let Some(d) = done {
            st.going = None;
            if d.failed {
                (st.error, st.focused) = (Some(d.text), false);
                self.telling.first = None;
            } else {
                self.sidebar.tell(d);
                self.sidebar.want_trees = false;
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
        let repo = self.sidebar.repo();
        let no_repo = self.sidebar.snapshot().is_some_and(|s| s.git.is_none());
        let folder_here = self.tab().and_then(|t| self.idents.by_pane.get(&t.focus)).and_then(|w| w.place.clone()).unwrap_or_else(|| "this pane's folder".into());
        let starters = self.starters();
        let mut starts = st.starts.or_else(|| starters.iter().map(|s| s.0).find(|s| s.id() == self.config.task_agent)).unwrap_or(starters[0].0);
        let mut here = no_repo || st.here.unwrap_or(self.config.task_here);
        let width = (screen.width() - 40.0).min(560.0);
        let pos = pos2(screen.center().x - width / 2.0, (screen.center().y - 270.0).max(screen.min.y + 20.0));
        let mut go = false;
        // What it comes to: a job for a branch, or where a pane is open already.
        let (mut job, mut at) = (None, None);
        egui::Area::new(Id::new("s-term-new-branch")).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
            crate::glass::frame(ui, &theme, 18.0, theme.panel, crate::glass::Lift::High, 22.0, |ui| {
                ui.set_width(width - 44.0);
                let say = |ui: &mut egui::Ui, s: String| {
                    ui.add(egui::Label::new(RichText::new(s).size(12.5).color(theme.ink.secondary)).wrap());
                };
                ui.label(s_style::tokens::role::TITLE.rich(ui.ctx(), "New task").color(theme.ink.primary));
                ui.add_space(12.0);
                // ---- what
                let take = !std::mem::replace(&mut st.focused, true);
                let (enter, changed) = task_field(ui, &theme, &mut st.task, "What should it do? Such as: fix the redirect after login", take);
                go = enter;
                if changed {
                    st.error = None;
                }
                ui.add_space(4.0);
                // ---- who
                let what = if starts == Starts::Nothing { "No agent: only a shell there." } else { "It starts with the task, in a new tab." };
                super::settings::row(ui, &theme, "Who", what, |ui| {
                    if form::segmented(ui, &theme, "Who", &mut starts, &starters).changed() {
                        st.starts = Some(starts);
                    }
                });
                // ---- where
                if no_repo {
                    super::settings::row(ui, &theme, "Where", "A branch of its own needs a git repository, and this folder isn't in one.", |ui| {
                        ui.label(RichText::new(&folder_here).size(13.0).color(theme.ink.primary));
                    });
                } else {
                    let what = if here { format!("In {folder_here}, beside whatever else works there.") } else { "In a folder of its own, so that agents can work on several at once.".to_string() };
                    super::settings::row(ui, &theme, "Where", &what, |ui| {
                        if form::segmented(ui, &theme, "Where", &mut here, &[(false, "A branch of its own"), (true, "Here")]).changed() {
                            st.here = Some(here);
                        }
                    });
                }
                let task = st.task.trim().to_string();
                let mut ready = here;
                let mut label = if starts == Starts::Nothing { "Open a tab" } else { "Start" };
                match &repo {
                    _ if here => {}
                    None => {
                        ui.add_space(10.0);
                        say(ui, "Looking at the repository…".into());
                    }
                    Some(repo) => {
                        let base = repo.base.clone().unwrap_or_else(|| "HEAD".into());
                        ui.add_space(12.0);
                        // ---- the branch: named after the task until a name is written; spaces become dashes as they are typed
                        if !st.named && st.going.is_none() {
                            st.name = free_name(name_from(&st.task), |n| repo.branch(n).is_some() || repo.remote.iter().any(|(_, short)| short == n));
                        }
                        let field = form::Field::new(&mut st.name, "The branch's name, such as fix-login").id_salt("s-term-new-branch-name").show(ui, &theme).response;
                        if field.changed() {
                            st.name = worktrees::branch_name(&st.name);
                            st.named = !st.name.is_empty();
                            st.error = None;
                        }
                        let name = st.name.trim_end_matches(['-', '/', '.']).to_string();
                        go |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.add_space(8.0);
                        // ---- what there is of that name
                        let there = repo.branch(&name);
                        let place = there.and_then(|b| b.tree.as_ref());
                        let far = repo.remote.iter().find(|(_, short)| *short == name);
                        let folder = tilde(&worktrees::folder_for(repo.main_path(), &name));
                        let new = !name.is_empty() && there.is_none() && far.is_none();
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
                            (Some(b), None, _) => say(ui, format!("{name} exists ({}). It goes on in {folder}.", b.standing(&base))),
                            (None, _, Some((full, _))) => say(ui, format!("{full} is on the remote. It goes on in {folder}.")),
                            _ => say(ui, format!("In {folder}, with the .env files and Claude Code's local settings copied there.")),
                        }
                        // ---- where it starts
                        let current = repo.tree(&repo.root).and_then(|t| t.branch.clone()).filter(|b| *b != base);
                        let remote = repo.branch(&base).and_then(|b| b.upstream.clone());
                        let mut from = vec![(None, base.clone())];
                        from.extend(remote.map(|r| (Some(r.clone()), format!("{r}, as last fetched"))));
                        from.extend(current.map(|c| (Some(c.clone()), format!("{c}, this pane's branch"))));
                        if from.len() > 1 && (new || name.is_empty()) {
                            super::settings::row(ui, &theme, "Starts from", "The commits it begins with.", |ui| {
                                let options: Vec<(Option<String>, &str)> = from.iter().map(|(v, l)| (v.clone(), l.as_str())).collect();
                                form::select(ui, &theme, "Starts from", &mut st.from, &options);
                            });
                        }
                        // (Where a pane is open already, it goes to that pane; with a task, to its agent.)
                        let open = place.filter(|p| !self.panes_in(p).is_empty());
                        ready = !name.is_empty();
                        label = match (place, new || name.is_empty()) {
                            _ if open.is_some() && task.is_empty() => "Go there",
                            _ if !task.is_empty() && starts != Starts::Nothing => "Start",
                            (None, true) => "Create it",
                            _ => "Open it",
                        };
                        at = open.cloned();
                        job = ready.then(|| Job::Make { root: repo.root.clone(), name, from: Some(st.from.clone().unwrap_or(base)), run: starts.line(&task) });
                    }
                }
                if let Some(e) = &st.error {
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(e).size(12.5).color(c32(theme.palette[1]))).wrap());
                }
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if let Some(g) = &st.going {
                        ui.add(egui::Spinner::new().size(16.0).color(theme.accent));
                        ui.label(RichText::new(lock(g).0.clone()).size(12.5).color(theme.ink.secondary));
                        return;
                    }
                    ui.add_enabled_ui(ready, |ui| go |= form::button(ui, &theme, Kind::Primary, label).clicked());
                    close |= form::button(ui, &theme, Kind::Secondary, "Cancel").clicked();
                    if ready && !task.is_empty() {
                        ui.add_space(6.0);
                        ui.label(RichText::new("Enter starts, Shift+Enter begins a line").size(12.0).color(theme.ink.tertiary));
                    }
                });
                go &= ready && st.going.is_none();
            });
        });
        if go {
            (self.config.task_agent, self.telling.first) = (starts.id().into(), None);
            if !no_repo {
                self.config.task_here = here;
            }
            let task = st.task.trim().to_string();
            // Nothing is left to wait for: a tab here, or a pane that is open there.
            let there = at.map(|p: PathBuf| (self.panes_in(&p), p));
            if here || there.is_some() {
                self.sidebar.want_trees = false;
                match there.filter(|_| !here) {
                    Some((_, path)) if task.is_empty() => self.open_tree(path, None),
                    Some((panes, path)) => match panes.into_iter().find(|id| self.sidebar.agents.iter().any(|a| a.window.is_none() && a.pane == *id)) {
                        // (Its agent has the task in its field, for the user to send: it may be in the middle of something.)
                        Some(id) => self.write_draft(id, task),
                        None => self.start_in(Some(path), starts, &task),
                    },
                    None => {
                        let dir = self.focused_cwd();
                        self.start_in(dir, starts, &task);
                    }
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
