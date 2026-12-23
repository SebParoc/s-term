//! Source control's other page: the repository's worktrees (who works in each, what it takes on disk, whether its branch is
//! in the main one) and the branches without one, what can be done with each, and the clean-up of those left over.

use super::parts::{button, check, tile, Tone};
use super::source::shell;
use super::*;
use crate::icons::Icon;
use crate::worktrees::{now, plural, Branch, Finish, Hold, Job, Repo, Tree};
use s_style::panel::{self, Action, Empty, Row, Section};
use s_style::widgets::Kind;
use std::cell::RefCell;

#[derive(Default)]
pub(super) struct Branches {
    /// The row that shows its details, and what it asks before doing it.
    open: Option<Item>,
    asking: Option<Ask>,
    clean: Option<Clean>,
    /// How high the clean-up's foot was drawn.
    foot: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    Tree(PathBuf),
    Branch(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    Merge,
    Remove,
}

/// The clean-up list: what is ticked. What is finished with starts ticked, as it comes in.
#[derive(Default)]
struct Clean {
    trees: HashSet<PathBuf>,
    branches: HashSet<String>,
    seen: HashSet<Item2>,
    /// The button was pressed, and what goes for good is named.
    sure: bool,
}

type Item2 = (bool, String);

const SHOWN: usize = 12;

/// How long ago, short; nothing when that isn't known.
fn age(t: i64) -> String {
    if t == 0 { String::new() } else { crate::words::short(now() - t) }
}

fn tilde(p: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_deref().and_then(|h| p.strip_prefix(h).ok()) {
        Some(r) => format!("~/{}", r.display()),
        None => p.display().to_string(),
    }
}

/// A few words that may take several lines.
fn words(ui: &mut egui::Ui, text: &str, ink: Color32) {
    ui.add(egui::Label::new(RichText::new(text).size(12.5).color(ink)).wrap().selectable(false));
}

impl Sidebar {
    /// Runs something the user clicked in Branches, on a thread of its own.
    pub fn branch_job(&mut self, job: Job) {
        self.work("Working…", move |say| crate::worktrees::run(job, say));
    }

    /// Opens the Branches page: with the clean-up list, or with what is asked before removing this worktree.
    pub fn show_branches(&mut self, clean: bool, remove: Option<PathBuf>) {
        self.show_view(Tab::Changes);
        self.source.branches = true;
        self.source.b = Branches { clean: clean.then(Clean::default), asking: remove.is_some().then_some(Ask::Remove), open: remove.map(Item::Tree), foot: 0.0 };
    }

    /// The branches and worktrees of the focused pane's repository, once they were looked at (`want_trees`).
    pub fn repo(&self) -> Option<Arc<Repo>> {
        self.trees.snapshot()
    }

    /// Every frame: the repository is looked at while the page shows, or the dialog for a new branch.
    pub(super) fn follow_trees(&mut self) {
        let shows = self.open && self.tab == Tab::Changes && self.source.branches;
        let root = self.shown.as_ref().filter(|s| (shows || self.want_trees) && s.git.is_some()).map(|s| s.root.clone());
        self.trees.watch(root.as_deref());
        let wanted = shows || self.view.active() || self.reviewing();
        let (dirs, at) = &mut self.agent_dirs;
        if wanted && at.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            *dirs = self.agents.iter().filter_map(|a| Some((a.pgid, std::fs::read_link(format!("/proc/{}/cwd", a.pgid)).ok()?))).collect();
            *at = Some(Instant::now());
        }
    }

    /// The agents that work in the worktree `t` (not those in one inside it).
    fn agents_in(&self, theme: &Theme, repo: &Repo, t: &Tree) -> Vec<(String, &'static str, Color32)> {
        let home = |d: &Path| repo.trees.iter().filter(|t| d.starts_with(&t.path)).max_by_key(|t| t.path.as_os_str().len()).map(|t| &t.path);
        let here = self.agents.iter().filter(|a| self.agent_dirs.0.get(&a.pgid).is_some_and(|d| home(d) == Some(&t.path)));
        here.map(|a| (if a.name.is_empty() { a.tool.to_string() } else { a.name.clone() }, a.tool, crate::theme::agent_hue(theme, a.hue.unwrap_or(0)))).collect()
    }

    pub(super) fn branches_page(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, actions: &mut Vec<UiAction>) {
        let Some(g) = &snap.git else { return };
        let Some(repo) = self.trees.snapshot() else {
            let out = shell("Branches").show(ui, theme, |p| {
                self.pages(p, g);
                p.space(12.0);
                p.loading("Looking at the branches", 4);
            });
            self.open &= !out.closed;
            return;
        };
        if self.source.b.clean.is_some() {
            return self.clean_page(ui, theme, &repo);
        }
        let (answer, note) = standing(&repo, now());
        let out = shell("Branches").answer(&answer).note(&note).show(ui, theme, |p| {
            self.pages(p, g);
            if repo.linked().next().is_some() || repo.done_branches().next().is_some() {
                p.space(4.0);
                if p.buttons(&[(Kind::Secondary, "Clean up…")]).is_some() {
                    self.source.b = Branches { clean: Some(Clean::default()), ..Default::default() };
                }
            }
            p.section(Section::new("Worktrees").key("trees").fixed(), |p| {
                let mut trees: Vec<&Tree> = repo.trees.iter().collect();
                trees.sort_by_key(|t| (!t.main, std::cmp::Reverse(t.last)));
                for t in trees {
                    self.tree_row(p, theme, &repo, t, actions);
                }
            });
            let free: Vec<&Branch> = repo.branches.iter().filter(|b| b.tree.is_none()).collect();
            if !free.is_empty() {
                p.section(Section::new("Other branches").fixed(), |p| p.few("branches", "branches", free.len(), SHOWN, |p, i| self.branch_row(p, theme, snap, &repo, free[i], actions)));
            }
        });
        self.open &= !out.closed;
    }

    /// A row that opens in place when it is clicked; what `add` adds shows under it then. An agent's tile stands before the name.
    fn item(&mut self, p: &mut panel::Body, theme: &Theme, item: &Item, name: &str, right: &str, below: &str, who: Option<(&str, Color32)>, add: impl FnOnce(&mut Self, &mut egui::Ui)) {
        let mut on = self.source.b.open.as_ref() == Some(item);
        let key = ("s-term-branch", matches!(item, Item::Tree(_)), name);
        let r = p.row(Row::new(name).key(key).icon(Icon::Git).value(right).value_ink(theme.ink.secondary).detail(below).open(on));
        if let Some((tool, hue)) = who {
            let at = r.response.rect;
            p.ui(|ui| {
                let c = pos2(at.min.x - panel::INSET + panel::AXIS + 7.0, at.min.y + 16.0);
                ui.painter().rect_filled(Rect::from_center_size(c, vec2(18.0, 18.0)), 6.0, theme.elevated);
                tile(ui.painter(), theme, tool, hue, c, 18.0);
            });
        }
        if r.clicked {
            on = !on;
            (self.source.b.open, self.source.b.asking) = (on.then(|| item.clone()), None);
        }
        if on {
            p.ui(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 7.0);
                egui::Frame::none().inner_margin(egui::Margin { left: 24.0, bottom: 10.0, ..Default::default() }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    add(self, ui);
                });
            });
        }
    }

    fn tree_row(&mut self, p: &mut panel::Body, theme: &Theme, repo: &Repo, t: &Tree, actions: &mut Vec<UiAction>) {
        let base = repo.base.as_deref().unwrap_or("main");
        let amber = theme.tone.warning.fg;
        let branch = t.branch.as_ref().and_then(|b| repo.branch(b));
        let agents = self.agents_in(theme, repo, t);
        // (What needs a look first: the rest may be cut.)
        let mut below: Vec<String> = vec![];
        if t.gone {
            below.push("its folder was deleted".into());
        }
        below.extend(t.midway.map(|m| format!("in a {m}")));
        if t.changed + t.untracked > 0 {
            below.push(t.uncommitted());
        }
        below.extend(agents.iter().map(|a| a.0.clone()));
        if t.main {
            below.push("the main folder".into());
        }
        below.extend(branch.map(|b| b.standing(base)).filter(|s| !s.is_empty()));
        let name = t.branch.clone().unwrap_or_else(|| format!("no branch, at {}", t.head.get(..7).unwrap_or("?")));
        let last = branch.map_or(0, |b| b.when).max(t.last);
        let item = Item::Tree(t.path.clone());
        self.item(p, theme, &item, &name, &age(last), &below.join(" · "), agents.first().map(|a| (a.1, a.2)), |sb, ui| {
            ui.add(egui::Label::new(RichText::new(tilde(&t.path)).monospace().size(11.0).color(theme.ink.secondary)).truncate().selectable(false)).on_hover_text(t.path.to_string_lossy());
            if let Some(b) = branch {
                words(ui, &b.subject, theme.ink.secondary);
            }
            if let Some(w) = t.weight.as_ref().filter(|w| w.bytes > 0) {
                let caches = if w.caches > 0 { format!(", of which {} are builds and caches", crate::files::size(w.caches)) } else { String::new() };
                words(ui, &format!("{}{caches}", crate::files::size(w.bytes)), theme.ink.secondary);
            }
            if let Some(why) = &t.locked {
                words(ui, &format!("Locked{}", if why.is_empty() { String::new() } else { format!(": {why}") }), amber);
            }
            match (sb.source.b.asking, branch) {
                (Some(Ask::Merge), Some(b)) => sb.ask_merge(ui, theme, repo, b, Some(t), actions),
                (Some(Ask::Remove), _) if !t.main => sb.ask_remove(ui, theme, repo, t, branch, actions),
                _ => {
                    ui.horizontal_wrapped(|ui| {
                        if !t.gone && button(ui, theme, "Open", "Go to its pane, or open one there", Tone::Main, true) {
                            actions.push(UiAction::OpenTree(t.path.clone()));
                        }
                        if t.main {
                            return;
                        }
                        if branch.is_some_and(|b| !b.done() && b.name != base) {
                            let free = t.changed + t.untracked == 0;
                            let tip = if free { format!("Puts its commits into {base}") } else { format!("Commit its {} first", t.uncommitted()) };
                            if button(ui, theme, &format!("Merge into {base}…"), &tip, Tone::Plain, free) {
                                sb.source.b.asking = Some(Ask::Merge);
                            }
                        }
                        if t.locked.is_some() {
                            if button(ui, theme, "Unlock", "Lets it be removed (git worktree unlock)", Tone::Plain, t.busy.is_empty()) {
                                sb.branch_job(Job::Unlock { root: repo.root.clone(), path: t.path.clone() });
                            }
                        } else if button(ui, theme, "Remove…", "Deletes the folder, and the branch if you say so", Tone::Plain, true) {
                            sb.source.b.asking = Some(Ask::Remove);
                        }
                    });
                }
            }
        });
    }

    fn branch_row(&mut self, p: &mut panel::Body, theme: &Theme, snap: &Snapshot, repo: &Repo, b: &Branch, actions: &mut Vec<UiAction>) {
        let base = repo.base.as_deref().unwrap_or("main");
        let mut below = vec![b.standing(base)];
        if b.upstream_gone {
            below.push("deleted on the remote".into());
        }
        below.retain(|s| !s.is_empty());
        self.item(p, theme, &Item::Branch(b.name.clone()), &b.name, &age(b.when), &below.join(" · "), None, |sb, ui| {
            words(ui, &b.subject, theme.ink.secondary);
            match sb.source.b.asking {
                Some(Ask::Merge) => sb.ask_merge(ui, theme, repo, b, None, actions),
                Some(Ask::Remove) => {
                    let lost = if b.alone > 0 { format!("{} nowhere else: deleting the branch loses them, unless you take it back with Undo.", exist(b.alone)) } else { format!("Its commits aren't in {base}, but are on another branch or the remote.") };
                    words(ui, &lost, theme.tone.warning.fg);
                    ui.horizontal_wrapped(|ui| {
                        if button(ui, theme, "Delete it", "git branch -D", Tone::Danger, true) {
                            sb.branch_job(Job::DeleteBranch { root: repo.root.clone(), name: b.name.clone() });
                            sb.source.b.open = None;
                        }
                        if button(ui, theme, "Cancel", "", Tone::Plain, true) {
                            sb.source.b.asking = None;
                        }
                    });
                }
                None => {
                    ui.horizontal_wrapped(|ui| {
                        if button(ui, theme, "Work on it…", "Gives it a folder of its own, with an agent started in it", Tone::Main, true) {
                            actions.push(UiAction::NewBranch(Some(b.name.clone())));
                        }
                        let dirty = snap.git.as_ref().is_some_and(|g| !g.changes.is_empty());
                        let tip = format!("Checks it out in {}, where this pane is{}", tilde(&snap.root), if dirty { ". Git refuses if your uncommitted changes are in the way" } else { "" });
                        if button(ui, theme, "Switch to it", &tip, Tone::Plain, true) {
                            sb.branch_job(Job::Switch { root: snap.root.clone(), branch: b.name.clone() });
                            sb.source.b.open = None;
                        }
                        if b.name == base {
                            return;
                        }
                        if !b.done() && button(ui, theme, &format!("Merge into {base}…"), &format!("Puts its commits into {base}"), Tone::Plain, true) {
                            sb.source.b.asking = Some(Ask::Merge);
                        }
                        if button(ui, theme, if b.done() { "Delete" } else { "Delete…" }, if b.done() { "Its work is in the main branch already" } else { "Says first what would be lost" }, Tone::Plain, b.apart.is_some()) {
                            if b.done() {
                                sb.branch_job(Job::DeleteBranch { root: repo.root.clone(), name: b.name.clone() });
                                sb.source.b.open = None;
                            } else {
                                sb.source.b.asking = Some(Ask::Remove);
                            }
                        }
                    });
                }
            }
        });
    }

    /// Before a merge: what goes where, and whether the worktree is kept.
    fn ask_merge(&mut self, ui: &mut egui::Ui, theme: &Theme, repo: &Repo, b: &Branch, t: Option<&Tree>, actions: &mut Vec<UiAction>) {
        let base = repo.base.as_deref().unwrap_or("main");
        let into = repo.trees.iter().find(|t| t.branch.as_deref() == Some(base));
        let n = b.apart.map_or(0, |a| a.0);
        let text = match into {
            Some(i) => format!("Its {} into {base}, in {}. If both changed the same lines, nothing happens.", if n == 1 { "commit goes".into() } else { format!("{n} commits go") }, tilde(&i.path)),
            None => format!("No folder has {base} checked out, so there is nowhere to merge it. Switch one to {base} first."),
        };
        words(ui, &text, theme.ink.secondary);
        ui.horizontal_wrapped(|ui| {
            let can = into.is_some();
            if let Some(t) = t {
                if button(ui, theme, "Merge, and remove the worktree", "The branch too: its work is in the main one then. Panes there are closed", Tone::Main, can && t.locked.is_none()) {
                    actions.push(UiAction::Finish(Finish { root: repo.root.clone(), path: t.path.clone(), merge: true, delete_branch: true, ..Default::default() }));
                    (self.source.b.open, self.source.b.asking) = (None, None);
                }
            }
            if button(ui, theme, if t.is_some() { "Only merge" } else { "Merge" }, "", if t.is_some() { Tone::Plain } else { Tone::Main }, can) {
                self.branch_job(Job::Merge { root: repo.root.clone(), branch: b.name.clone() });
                self.source.b.asking = None;
            }
            if button(ui, theme, "Cancel", "", Tone::Plain, true) {
                self.source.b.asking = None;
            }
        });
    }

    /// Before a worktree is removed: what goes, what stays, and what can't be had back.
    fn ask_remove(&mut self, ui: &mut egui::Ui, theme: &Theme, repo: &Repo, t: &Tree, b: Option<&Branch>, actions: &mut Vec<UiAction>) {
        let base = repo.base.as_deref().unwrap_or("main");
        let amber = theme.tone.warning.fg;
        let size = t.weight.as_ref().map(|w| format!(" ({})", crate::files::size(w.bytes))).unwrap_or_default();
        words(ui, &format!("The folder goes{size}, and the panes in it close."), theme.ink.secondary);
        if t.changed + t.untracked > 0 {
            words(ui, &format!("{} not committed: {} to git stash.", t.uncommitted(), if t.changed + t.untracked == 1 { "it goes" } else { "they go" }), amber);
        }
        if let Some(w) = t.weight.as_ref().filter(|w| !w.ignored.is_empty()) {
            words(ui, &format!("{} for good: git ignores it.", crate::worktrees::list(&w.ignored)), amber);
        }
        if let Some(b) = b {
            let text = match b.alone {
                _ if b.done() => format!("Its branch's work is in {base}."),
                0 => format!("Its branch isn't in {base}, but its commits are on another branch or the remote too."),
                n => format!("{} only on its branch.", exist(n)),
            };
            words(ui, &text, theme.ink.secondary);
        }
        let end = |delete: bool| UiAction::Finish(Finish { root: repo.root.clone(), path: t.path.clone(), delete_branch: delete, stash: true, ..Default::default() });
        ui.horizontal_wrapped(|ui| {
            let done = b.is_none_or(Branch::done);
            let mut go = None;
            if b.is_none() || t.gone {
                go = button(ui, theme, "Remove it", "", Tone::Main, true).then_some(false);
            } else if done {
                if button(ui, theme, "Remove both", "The folder and its branch", Tone::Main, true) {
                    go = Some(true);
                }
                if button(ui, theme, "Keep the branch", "Only the folder goes", Tone::Plain, true) {
                    go = Some(false);
                }
            } else {
                if button(ui, theme, "Remove it, keep the branch", "You can open the branch again later", Tone::Main, true) {
                    go = Some(false);
                }
                if button(ui, theme, "Throw both away", "The branch goes too, with its commits", Tone::Danger, true) {
                    go = Some(true);
                }
            }
            if let Some(delete) = go {
                actions.push(end(delete));
                (self.source.b.open, self.source.b.asking) = (None, None);
            }
            if button(ui, theme, "Cancel", "", Tone::Plain, true) {
                self.source.b.asking = None;
            }
        });
    }

    // ------------------------------------------------------------------------------- cleaning up

    fn clean_page(&mut self, ui: &mut egui::Ui, theme: &Theme, repo: &Repo) {
        let base = repo.base.as_deref().unwrap_or("main").to_string();
        let Some(mut c) = self.source.b.clean.take() else { return };
        let t0 = now();
        // What is finished with is ticked once, when it is first seen to be.
        for t in repo.linked().filter(|t| repo.finished(t, t0)) {
            if c.seen.insert((true, t.path.to_string_lossy().into_owned())) {
                c.trees.insert(t.path.clone());
            }
        }
        let done: Vec<&Branch> = repo.done_branches().collect();
        for b in &done {
            if c.seen.insert((false, b.name.clone())) {
                c.branches.insert(b.name.clone());
            }
        }
        c.trees.retain(|p| repo.tree(p).is_some_and(Tree::removable));
        c.branches.retain(|n| done.iter().any(|b| b.name == *n));

        let busy = self.ex.busy > 0;
        // ---- what is ticked, and the button, under the list
        let picked: Vec<&Tree> = repo.linked().filter(|t| c.trees.contains(&t.path)).collect();
        let bytes: u64 = picked.iter().filter_map(|t| t.weight.as_ref()).map(|w| w.bytes).sum();
        let lost: Vec<(String, u64)> = picked.iter().filter_map(|t| Some((t.name(), t.weight.as_ref()?.ignored.iter().map(|i| i.1).sum::<u64>()))).filter(|l| l.1 > 0).collect();
        let stash = picked.iter().filter(|t| t.changed + t.untracked > 0).count();
        let spare: Vec<&Tree> = repo.linked().filter(|t| t.busy.is_empty() && t.weight.as_ref().is_some_and(|w| w.caches > 10 << 20)).collect();
        let caches: u64 = spare.iter().filter_map(|t| t.weight.as_ref()).map(|w| w.caches).sum();
        let answer = match (picked.len(), c.branches.len()) {
            (0, 0) if repo.linked().next().is_none() && done.is_empty() => "Nothing to clean up".to_string(),
            _ if bytes > 0 => format!("{} can go", crate::files::size(bytes)),
            (0, 0) => "Nothing is ticked".into(),
            _ => "What can go is ticked".into(),
        };
        let foot_h = self.source.b.foot.max(60.0);
        let (mut go, mut back, mut clear, mut foot) = (false, false, false, foot_h);
        let c = RefCell::new(c);
        // (The branches' names stand in for the panel's: it goes back to them.)
        let out = shell("Clean up").answer(&answer).note(&format!("{}A branch stays unless its work is in {base}.", if stash > 0 { "Uncommitted work goes to git stash. " } else { "" })).actions(&[Action::new(Icon::ArrowLeft, "Back to the branches")]).show_with_foot(ui, theme, foot_h, |ui| {
            let mut c = c.borrow_mut();
            let top = ui.cursor().min.y;
            let mut what = vec![];
            if !picked.is_empty() {
                what.push(plural(picked.len() as u32, "worktree"));
            }
            if !c.branches.is_empty() {
                what.push(plural(c.branches.len() as u32, "branch"));
            }
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if c.sure && !picked.is_empty() {
                let gone: u64 = lost.iter().map(|l| l.1).sum();
                words(ui, &format!("{} of files that git ignores go for good, in {}. Undo can't bring those back.", crate::files::size(gone), lost.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join(", ")), theme.tone.warning.fg);
                ui.horizontal(|ui| {
                    c.sure = !button(ui, theme, "Cancel", "", Tone::Plain, true);
                    go = button(ui, theme, "Delete them", "", Tone::Danger, !busy);
                });
            } else {
                c.sure = false;
                let label = if what.is_empty() { "Tick what should go".to_string() } else { format!("Remove {}{}", what.join(" and "), if bytes > 0 { format!(", {}", crate::files::size(bytes)) } else { String::new() }) };
                if button(ui, theme, &label, "", Tone::Main, !busy && !what.is_empty()) {
                    (c.sure, go) = (!lost.is_empty(), lost.is_empty());
                }
                if caches > 0 {
                    clear = button(ui, theme, &format!("Only delete builds, {}", crate::files::size(caches)), &format!("Deletes the build and cache folders (target, node_modules…) in {} where nothing runs, and keeps the rest", plural(spare.len() as u32, "worktree")), Tone::Plain, !busy);
                }
            }
            foot = ui.min_rect().max.y - top + 24.0;
        }, |p| {
            let mut c = c.borrow_mut();
            let mut groups: [(&str, Vec<&Tree>); 4] = [("Finished with", vec![]), ("Safe to remove, the branch stays", vec![]), ("Look first", vec![]), ("In use", vec![])];
            for t in repo.linked() {
                groups[if !t.removable() { 3 } else if repo.finished(t, t0) { 0 } else if t.idle(t0) { 1 } else { 2 }].1.push(t);
            }
            for (title, mut trees) in groups {
                if trees.is_empty() {
                    continue;
                }
                trees.sort_by_key(|t| std::cmp::Reverse(t.weight.as_ref().map_or(0, |w| w.bytes)));
                p.section(Section::new(title).fixed(), |p| p.ui(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for t in trees {
                        let b = t.branch.as_ref().and_then(|b| repo.branch(b));
                        let mut notes: Vec<(String, Color32)> = t.holds(t0).into_iter().map(|h| match h {
                            Hold::Never(s) => (s, theme.ink.secondary),
                            Hold::Look(s) => (s, theme.tone.warning.fg),
                        }).collect();
                        if t.weight.is_none() && !t.gone {
                            notes.push(("measuring…".into(), theme.ink.secondary));
                        }
                        if t.gone {
                            notes.push(("its folder was deleted already".into(), theme.ink.secondary));
                        }
                        notes.extend(b.map(|b| (b.standing(&base), theme.ink.secondary)));
                        let size = t.weight.as_ref().map(|w| crate::files::size(w.bytes)).unwrap_or_default();
                        let on = c.trees.contains(&t.path);
                        let name = t.branch.clone().unwrap_or_else(|| t.name());
                        if check(ui, theme, ("s-term-clean-tree", &t.path), &name, &size, &notes, t.removable().then_some(on)).on_hover_text(tilde(&t.path)).clicked() && t.removable() {
                            if on { c.trees.remove(&t.path) } else { c.trees.insert(t.path.clone()) };
                            c.sure = false;
                        }
                    }
                }));
            }
            if !done.is_empty() {
                p.section(Section::new(&format!("Branches already in {base}")).key("done").fixed(), |p| p.ui(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for b in &done {
                        let on = c.branches.contains(&b.name);
                        if check(ui, theme, ("s-term-clean-branch", &b.name), &b.name, &age(b.when), &[(b.standing(&base), theme.ink.secondary)], Some(on)).on_hover_text(&b.subject).clicked() {
                            if on { c.branches.remove(&b.name) } else { c.branches.insert(b.name.clone()) };
                        }
                    }
                }));
            }
            if repo.linked().next().is_none() && done.is_empty() {
                p.empty(Empty::new("Every branch and worktree is in use").icon(Icon::Check));
            }
        });
        let mut c = c.into_inner();
        if (foot - self.source.b.foot).abs() > 0.5 {
            self.source.b.foot = foot;
            ui.ctx().request_repaint();
        }
        back |= out.action == Some(0);
        self.open &= !out.closed;
        if clear {
            self.branch_job(Job::ClearCaches { root: repo.root.clone(), trees: spare.iter().map(|t| t.path.clone()).collect() });
        }
        if go {
            let end = |t: &&Tree| {
                let done = t.branch.as_ref().and_then(|b| repo.branch(b)).is_some_and(|b| b.done() && Some(&b.name) != repo.base.as_ref());
                Finish { root: repo.root.clone(), path: t.path.clone(), delete_branch: done, stash: true, bytes: t.weight.as_ref().map_or(0, |w| w.bytes), ..Default::default() }
            };
            self.branch_job(Job::CleanUp { root: repo.root.clone(), trees: picked.iter().map(end).collect(), branches: c.branches.iter().cloned().collect() });
            c = Clean { seen: c.seen, ..Default::default() };
        }
        if !back {
            self.source.b.clean = Some(c);
        }
    }
}

/// "3 commits are", "1 commit is".
fn exist(n: u32) -> String {
    format!("{} {}", plural(n, "commit"), if n == 1 { "is" } else { "are" })
}

/// The first line of Branches, and what is said of it: how many there are, and what is left over.
fn standing(repo: &Repo, now: i64) -> (String, String) {
    let (n, all) = (repo.linked().count() as u32, repo.branches.len() as u32);
    let idle = repo.linked().filter(|t| repo.finished(t, now)).count();
    let done = repo.done_branches().count() as u32;
    let answer = if n > 0 { format!("{} besides the main folder", plural(n, "worktree")) } else { plural(all, "branch") };
    let mut v = vec![];
    let bytes: u64 = repo.linked().filter_map(|t| t.weight.as_ref()).map(|w| w.bytes).sum();
    if bytes > 0 {
        v.push(crate::files::size(bytes));
    }
    if idle > 0 {
        v.push(format!("{idle} finished with"));
    }
    if done > 0 {
        v.push(format!("{} already in {}", plural(done, "branch"), repo.base.as_deref().unwrap_or("main")));
    }
    (answer, v.join(" · "))
}
