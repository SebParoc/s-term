//! Branches and worktrees, as far as they concern panes: the dialog that makes a branch with an agent in a folder of its
//! own, going to a worktree's pane, closing the panes of one that is removed, and asking about one whose last pane closed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{pos2, Color32, Id, RichText};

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
    fn line(self) -> Option<String> {
        match self {
            Starts::Claude => Some("claude".into()),
            Starts::Codex => Some("codex".into()),
            Starts::Antigravity => Some("agy".into()),
            Starts::Nothing => None,
        }
    }
}

type Going = Arc<Mutex<(String, Option<Done>)>>;

/// The dialog: a branch's name, where it starts and what starts in it.
#[derive(Default)]
pub struct NewBranch {
    name: String,
    /// None: the main branch.
    from: Option<String>,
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
    /// Opens the dialog, with `name` in it if there is one to go on with.
    pub(super) fn new_branch(&mut self, name: Option<String>) {
        self.palette.open = false;
        self.branching = Some(NewBranch { name: name.unwrap_or_default(), ..Default::default() });
        self.sidebar.want_trees = true;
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
            ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(130));
            close = resp.clicked();
        });
        let repo = self.sidebar.repo();
        let no_repo = self.sidebar.snapshot().is_some_and(|s| s.git.is_none());
        let starters = self.starters();
        let mut starts = self.branch_starts.map_or(starters[0].0, |i| starters.get(i).unwrap_or(&starters[0]).0);
        let width = (screen.width() - 40.0).min(520.0);
        let pos = pos2(screen.center().x - width / 2.0, (screen.center().y - 230.0).max(screen.min.y + 20.0));
        let mut go = false;
        egui::Area::new(Id::new("s-term-new-branch")).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
            crate::glass::frame(ui, &theme, 18.0, theme.panel, crate::glass::Lift::High, 22.0, |ui| {
                ui.set_width(width - 44.0);
                ui.label(s_style::tokens::role::TITLE.rich(ui.ctx(), "New branch with an agent").color(theme.ink.primary));
                let Some(repo) = repo.filter(|_| !no_repo) else {
                    ui.label(RichText::new(if no_repo { "This pane's folder isn't in a git repository." } else { "Looking at the repository…" }).size(13.0).color(theme.ink.secondary));
                    ui.add_space(14.0);
                    close |= form::button(ui, &theme, Kind::Secondary, "Close").clicked();
                    return;
                };
                let base = repo.base.clone().unwrap_or_else(|| "HEAD".into());
                let project = repo.main_path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ui.label(RichText::new(format!("In {project}. It gets a folder of its own, so agents can work on several branches at once.")).size(12.5).color(theme.ink.secondary));
                ui.add_space(12.0);
                // ---- the name; spaces become dashes as they are typed
                let field = form::Field::new(&mut st.name, "Its name, such as fix-login").id_salt("s-term-new-branch-name").show(ui, &theme).response;
                if !std::mem::replace(&mut st.focused, true) {
                    field.request_focus();
                }
                if field.changed() {
                    st.name = worktrees::branch_name(&st.name);
                    st.error = None;
                }
                let name = st.name.trim_end_matches(['-', '/', '.']).to_string();
                go = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(8.0);
                // ---- what there is of that name
                let here = repo.branch(&name);
                let place = here.and_then(|b| b.tree.as_ref());
                let far = repo.remote.iter().find(|(_, short)| *short == name);
                let folder = tilde(&worktrees::folder_for(repo.main_path(), &name));
                let say = |ui: &mut egui::Ui, s: String| {
                    ui.add(egui::Label::new(RichText::new(s).size(12.5).color(theme.ink.secondary)).wrap());
                };
                let new = !name.is_empty() && here.is_none() && far.is_none();
                match (here, place, far) {
                    _ if name.is_empty() => {
                        let free: Vec<_> = repo.branches.iter().filter(|b| b.tree.is_none() && Some(&b.name) != repo.base.as_ref() && !b.done()).take(4).collect();
                        if !free.is_empty() {
                            say(ui, "Or go on with one there is:".into());
                            ui.horizontal_wrapped(|ui| {
                                for b in free {
                                    if form::button(ui, &theme, Kind::Ghost, &b.name).on_hover_text(format!("{}\n{}", b.subject, b.standing(&base))).clicked() {
                                        (st.name, st.focused) = (b.name.clone(), false);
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
                // (Where a pane is open already, nothing is started: it goes to that pane.)
                let open = place.is_some_and(|p| !self.panes_in(p).is_empty());
                if !open {
                    super::settings::row(ui, &theme, "Start in it", "Typed into its pane once the shell is ready.", |ui| {
                        form::segmented(ui, &theme, "Start in it", &mut starts, &starters);
                    });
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
                    let label = match (place, new || name.is_empty()) {
                        (Some(_), _) if open => "Go there",
                        (Some(_), _) => "Open it",
                        (_, true) => "Create it",
                        _ => "Open it",
                    };
                    ui.add_enabled_ui(!name.is_empty(), |ui| go |= form::button(ui, &theme, Kind::Primary, label).clicked());
                    close |= form::button(ui, &theme, Kind::Secondary, "Cancel").clicked();
                });
                go &= !name.is_empty() && st.going.is_none();
                if go {
                    let job = Job::Make { root: repo.root.clone(), name, from: Some(st.from.clone().unwrap_or(base)), run: starts.line() };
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
            });
        });
        self.branch_starts = starters.iter().position(|s| s.0 == starts);
        self.branching = Some(st);
        if close {
            self.close_new_branch();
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

    /// Sends a message the user wrote in the viewer to the agent in `pane`. It is typed into its input box and sent only
    /// once it shows there.
    pub(super) fn tell_agent(&self, pane: PaneId, text: String) {
        let told = self.sidebar.told();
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
