//! Source control's other page: the repository's worktrees (who works in each, what it takes on disk, whether its branch is
//! in the main one) and the branches without one, what can be done with each, and the clean-up of those left over.

use super::parts::{button, check, tool, Pic, Tone};
use super::*;
use crate::icons::{self, Icon};
use crate::worktrees::{now, plural, Branch, Finish, Hold, Job, Repo, Tree};

#[derive(Default)]
pub(super) struct Branches {
    /// The row that shows its details, and what it asks before doing it.
    open: Option<Item>,
    asking: Option<Ask>,
    clean: Option<Clean>,
    /// Every branch is listed, not only the latest.
    all: bool,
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

const SHOWN: usize = 25;

/// How long ago, short: "3h", "2w".
fn age(t: i64) -> String {
    let s = (now() - t).max(0);
    match s {
        _ if t == 0 => String::new(),
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h", s / 3600),
        86400..=1209599 => format!("{}d", s / 86400),
        1209600..=5183999 => format!("{}w", s / 604800),
        _ => format!("{}mo", s / 2592000),
    }
}

fn tilde(p: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_deref().and_then(|h| p.strip_prefix(h).ok()) {
        Some(r) => format!("~/{}", r.display()),
        None => p.display().to_string(),
    }
}

/// One line of pieces in their own colours, cut with "…" at `w`.
fn pieces(p: &egui::Painter, font: FontId, w: f32, parts: &[(String, Color32)]) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    for (i, (s, c)) in parts.iter().filter(|(s, _)| !s.is_empty()).enumerate() {
        if i > 0 {
            job.append("  ·  ", 0.0, egui::TextFormat::simple(font.clone(), c.gamma_multiply(0.5)));
        }
        job.append(s, 0.0, egui::TextFormat::simple(font.clone(), *c));
    }
    job.wrap = egui::text::TextWrapping { max_width: w.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(job)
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
        self.source.b = Branches { clean: clean.then(Clean::default), asking: remove.is_some().then_some(Ask::Remove), open: remove.map(Item::Tree), all: false };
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
    fn agents_in(&self, theme: &Theme, repo: &Repo, t: &Tree) -> Vec<(String, Color32)> {
        let home = |d: &Path| repo.trees.iter().filter(|t| d.starts_with(&t.path)).max_by_key(|t| t.path.as_os_str().len()).map(|t| &t.path);
        let here = self.agents.iter().filter(|a| self.agent_dirs.0.get(&a.pgid).is_some_and(|d| home(d) == Some(&t.path)));
        here.map(|a| (if a.name.is_empty() { a.tool.to_string() } else { a.name.clone() }, crate::theme::agent_ink(theme, a.hue.unwrap_or(0)))).collect()
    }

    pub(super) fn branches_page(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, actions: &mut Vec<UiAction>) {
        let Some(repo) = self.trees.snapshot() else {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Looking at the branches…").color(theme.muted)));
            return;
        };
        if self.source.b.clean.is_some() {
            return self.clean_page(ui, theme, &repo);
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if button(ui, theme, "New task for an agent…", "Say what to do: an agent starts on it, on a branch in a folder of its own", Tone::Main, true) {
                actions.push(UiAction::NewBranch(None));
            }
            ui.add_space(8.0);
            self.leftovers(ui, theme, &repo);
            Self::section(ui, theme, "WORKTREES");
            let mut trees: Vec<&Tree> = repo.trees.iter().collect();
            trees.sort_by_key(|t| (!t.main, std::cmp::Reverse(t.last)));
            for t in trees {
                self.tree_row(ui, theme, &repo, t, actions);
            }
            let free: Vec<&Branch> = repo.branches.iter().filter(|b| b.tree.is_none()).collect();
            if !free.is_empty() {
                Self::section(ui, theme, "OTHER BRANCHES");
                let n = if self.source.b.all { free.len() } else { SHOWN };
                for b in free.iter().take(n) {
                    self.branch_row(ui, theme, snap, &repo, b, actions);
                }
                if free.len() > n && button(ui, theme, &format!("Show all {}", free.len()), "", Tone::Plain, true) {
                    self.source.b.all = true;
                }
            }
        });
    }

    /// What the worktrees take together, and the way to the clean-up.
    fn leftovers(&mut self, ui: &mut egui::Ui, theme: &Theme, repo: &Repo) {
        let n = repo.linked().count() as u32;
        let done = repo.done_branches().count() as u32;
        if n + done == 0 {
            return;
        }
        let bytes: u64 = repo.linked().filter_map(|t| t.weight.as_ref()).map(|w| w.bytes).sum();
        let idle = repo.linked().filter(|t| repo.finished(t, now())).count();
        let mut v = vec![];
        if n > 0 {
            v.push(format!("{} besides the main folder{}", plural(n, "worktree"), if bytes > 0 { format!(", {}", crate::files::size(bytes)) } else { String::new() }));
        }
        if idle > 0 {
            v.push(format!("{idle} finished with"));
        }
        if done > 0 {
            v.push(format!("{} already in {}", plural(done, "branch"), repo.base.as_deref().unwrap_or("main")));
        }
        egui::Frame::none().fill(theme.header.gamma_multiply(0.6)).rounding(8.0).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            words(ui, &format!("{}.", v.join(". ")), theme.ink.secondary);
            ui.add_space(6.0);
            if button(ui, theme, "Clean up…", "Choose what goes. What is finished with is ticked already", Tone::Plain, true) {
                self.source.b = Branches { clean: Some(Clean::default()), ..Default::default() };
            }
        });
    }

    /// A row of two lines that opens when it is clicked.
    fn item(&mut self, ui: &mut egui::Ui, theme: &Theme, item: &Item, (icon, name): (Color32, &str), right: (&str, &str), below: &[(String, Color32)]) -> bool {
        let (_, r) = ui.allocate_space(vec2(ui.available_width(), 42.0));
        let on = self.source.b.open.as_ref() == Some(item);
        let id = Id::new(("s-term-branch", matches!(item, Item::Tree(_)), name));
        let resp = Self::row_at(ui, theme, r, id, on, |p, r| {
            let small = FontId::monospace(11.0);
            let (y1, y2) = (r.min.y + 13.0, r.min.y + 30.0);
            icons::draw(p, Icon::Git, icons::center_rect(pos2(r.min.x + 13.0, y1), 14.0), icon);
            let a = p.text(pos2(r.max.x - 8.0, y1), Align2::RIGHT_CENTER, right.0, small.clone(), theme.ink.secondary);
            let b = p.text(pos2(r.max.x - 8.0, y2), Align2::RIGHT_CENTER, right.1, small, theme.ink.tertiary);
            let x = r.min.x + 27.0;
            let font = FontId::proportional(13.0);
            let name = s_style::chrome::elide_title(p, name, &font, a.min.x - x - 8.0);
            p.text(pos2(x, y1), Align2::LEFT_CENTER, name, font, theme.text);
            let g = pieces(p, FontId::proportional(11.5), b.min.x - x - 8.0, below);
            p.galley(pos2(x, y2 - g.size().y / 2.0), g, theme.ink.secondary);
        });
        if resp.clicked() {
            (self.source.b.open, self.source.b.asking) = (if on { None } else { Some(item.clone()) }, None);
        }
        on && !resp.clicked()
    }

    fn tree_row(&mut self, ui: &mut egui::Ui, theme: &Theme, repo: &Repo, t: &Tree, actions: &mut Vec<UiAction>) {
        let base = repo.base.as_deref().unwrap_or("main");
        let amber = c32(theme.palette[3]);
        let branch = t.branch.as_ref().and_then(|b| repo.branch(b));
        let agents = self.agents_in(theme, repo, t);
        let mut below: Vec<(String, Color32)> = agents.iter().map(|(n, c)| (n.clone(), *c)).collect();
        if t.gone {
            below.push(("its folder was deleted".into(), amber));
        } else if t.main {
            below.push(("the main folder".into(), theme.ink.tertiary));
        }
        if t.changed + t.untracked > 0 {
            below.push((t.uncommitted(), amber));
        }
        if let Some(m) = t.midway {
            below.push((format!("in a {m}"), amber));
        }
        below.extend(branch.map(|b| (b.standing(base), if b.done() { c32(theme.palette[2]) } else { theme.ink.secondary })));
        let name = t.branch.clone().unwrap_or_else(|| format!("no branch, at {}", t.head.get(..7).unwrap_or("?")));
        let size = t.weight.as_ref().map(|w| crate::files::size(w.bytes)).unwrap_or_default();
        let last = branch.map_or(0, |b| b.when).max(t.last);
        let color = agents.first().map_or(theme.accent2, |a| a.1);
        let item = Item::Tree(t.path.clone());
        if !self.item(ui, theme, &item, (color, &name), (&size, &age(last)), &below) {
            return;
        }
        self.details(ui, theme, |sb, ui| {
            ui.add(egui::Label::new(RichText::new(tilde(&t.path)).monospace().size(11.0).color(theme.ink.tertiary)).truncate().selectable(false)).on_hover_text(t.path.to_string_lossy());
            if let Some(b) = branch {
                words(ui, &b.subject, theme.ink.secondary);
            }
            if let Some(w) = t.weight.as_ref().filter(|w| w.caches > 0) {
                words(ui, &format!("{}, of which {} are builds and caches", crate::files::size(w.bytes), crate::files::size(w.caches)), theme.ink.tertiary);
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

    fn branch_row(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, repo: &Repo, b: &Branch, actions: &mut Vec<UiAction>) {
        let base = repo.base.as_deref().unwrap_or("main");
        let green = c32(theme.palette[2]);
        let mut below = vec![(b.standing(base), if b.done() { green } else { theme.ink.secondary })];
        if b.upstream_gone {
            below.push(("deleted on the remote".into(), theme.ink.tertiary));
        }
        let item = Item::Branch(b.name.clone());
        if !self.item(ui, theme, &item, (theme.ink.tertiary, &b.name), ("", &age(b.when)), &below) {
            return;
        }
        self.details(ui, theme, |sb, ui| {
            words(ui, &b.subject, theme.ink.secondary);
            match sb.source.b.asking {
                Some(Ask::Merge) => sb.ask_merge(ui, theme, repo, b, None, actions),
                Some(Ask::Remove) => {
                    let lost = if b.alone > 0 { format!("{} nowhere else: deleting the branch loses them, unless you take it back with Undo.", exist(b.alone)) } else { format!("Its commits aren't in {base}, but are on another branch or the remote.") };
                    words(ui, &lost, c32(theme.palette[3]));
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

    /// What an open row shows under it.
    fn details(&mut self, ui: &mut egui::Ui, theme: &Theme, add: impl FnOnce(&mut Self, &mut egui::Ui)) {
        egui::Frame::none().fill(theme.header.gamma_multiply(0.45)).rounding(8.0).inner_margin(10.0).outer_margin(egui::Margin { top: 2.0, bottom: 6.0, ..Default::default() }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6.0, 7.0);
            add(self, ui);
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
        let amber = c32(theme.palette[3]);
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
        let (t0, mut back) = (now(), false);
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

        ui.horizontal(|ui| {
            back = tool(ui, theme, Pic::I(Icon::ArrowLeft), "Back to the branches", (true, false)).clicked();
            ui.label(RichText::new("Clean up").size(14.0).strong().color(theme.ink.primary));
        });
        ui.add_space(4.0);
        let all = ui.available_rect_before_wrap();
        let busy = self.ex.busy > 0;
        // ---- what is ticked, and the button, under the list
        let picked: Vec<&Tree> = repo.linked().filter(|t| c.trees.contains(&t.path)).collect();
        let bytes: u64 = picked.iter().filter_map(|t| t.weight.as_ref()).map(|w| w.bytes).sum();
        let lost: Vec<(String, u64)> = picked.iter().filter_map(|t| Some((t.name(), t.weight.as_ref()?.ignored.iter().map(|i| i.1).sum::<u64>()))).filter(|l| l.1 > 0).collect();
        let stash = picked.iter().filter(|t| t.changed + t.untracked > 0).count();
        let spare: Vec<&Tree> = repo.linked().filter(|t| t.busy.is_empty() && t.weight.as_ref().is_some_and(|w| w.caches > 10 << 20)).collect();
        let caches: u64 = spare.iter().filter_map(|t| t.weight.as_ref()).map(|w| w.caches).sum();
        let mut foot = ui.new_child(egui::UiBuilder::new().max_rect(all).layout(egui::Layout::bottom_up(egui::Align::Min)));
        foot.spacing_mut().item_spacing.y = 6.0;
        let mut go = false;
        {
            let ui = &mut foot;
            let mut what = vec![];
            if !picked.is_empty() {
                what.push(plural(picked.len() as u32, "worktree"));
            }
            if !c.branches.is_empty() {
                what.push(plural(c.branches.len() as u32, "branch"));
            }
            if c.sure && !picked.is_empty() {
                ui.horizontal(|ui| {
                    go = button(ui, theme, "Delete them", "", Tone::Danger, !busy);
                    c.sure = !button(ui, theme, "Cancel", "", Tone::Plain, true);
                });
                let gone: u64 = lost.iter().map(|l| l.1).sum();
                words(ui, &format!("{} of files that git ignores go for good, in {}. Undo can't bring those back.", crate::files::size(gone), lost.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join(", ")), c32(theme.palette[3]));
            } else {
                c.sure = false;
                let label = if what.is_empty() { "Nothing is ticked".to_string() } else { format!("Remove {}{}", what.join(" and "), if bytes > 0 { format!(", {}", crate::files::size(bytes)) } else { String::new() }) };
                if button(ui, theme, &label, "", Tone::Main, !busy && !what.is_empty()) {
                    (c.sure, go) = (!lost.is_empty(), lost.is_empty());
                }
                if caches > 0 && button(ui, theme, &format!("Only delete builds, {}", crate::files::size(caches)), &format!("Deletes the build and cache folders (target, node_modules…) in {} where nothing runs, and keeps the rest", plural(spare.len() as u32, "worktree")), Tone::Plain, !busy) {
                    self.branch_job(Job::ClearCaches { root: repo.root.clone(), trees: spare.iter().map(|t| t.path.clone()).collect() });
                }
                let note = if stash > 0 { "Uncommitted work goes to git stash. " } else { "" };
                words(ui, &format!("{note}A branch stays unless its work is in {base}."), theme.ink.tertiary);
            }
            ui.add_space(2.0);
        }
        let top = foot.min_rect().min.y - 6.0;
        ui.painter().hline(all.x_range(), top, egui::Stroke::new(1.0_f32, theme.border));
        // ---- the list
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(all.min, pos2(all.max.x, top - 4.0))));
        egui::ScrollArea::vertical().id_salt("s-term-clean").auto_shrink(false).show(&mut list, |ui| {
            let mut groups: [(&str, Vec<&Tree>); 4] = [("FINISHED WITH", vec![]), ("SAFE TO REMOVE, THE BRANCH STAYS", vec![]), ("LOOK FIRST", vec![]), ("IN USE", vec![])];
            for t in repo.linked() {
                groups[if !t.removable() { 3 } else if repo.finished(t, t0) { 0 } else if t.idle(t0) { 1 } else { 2 }].1.push(t);
            }
            for (title, mut trees) in groups {
                if trees.is_empty() {
                    continue;
                }
                trees.sort_by_key(|t| std::cmp::Reverse(t.weight.as_ref().map_or(0, |w| w.bytes)));
                Self::section(ui, theme, title);
                for t in trees {
                    let b = t.branch.as_ref().and_then(|b| repo.branch(b));
                    let mut notes: Vec<(String, Color32)> = t.holds(t0).into_iter().map(|h| match h {
                        Hold::Never(s) => (s, theme.ink.secondary),
                        Hold::Look(s) => (s, c32(theme.palette[3])),
                    }).collect();
                    if t.weight.is_none() && !t.gone {
                        notes.push(("measuring…".into(), theme.ink.tertiary));
                    }
                    if t.gone {
                        notes.push(("its folder was deleted already".into(), theme.ink.tertiary));
                    }
                    notes.extend(b.map(|b| (b.standing(&base), if b.done() { c32(theme.palette[2]) } else { theme.ink.tertiary })));
                    let size = t.weight.as_ref().map(|w| crate::files::size(w.bytes)).unwrap_or_default();
                    let on = c.trees.contains(&t.path);
                    let name = t.branch.clone().unwrap_or_else(|| t.name());
                    if check(ui, theme, ("s-term-clean-tree", &t.path), &name, &size, &notes, t.removable().then_some(on)).on_hover_text(tilde(&t.path)).clicked() && t.removable() {
                        if on { c.trees.remove(&t.path) } else { c.trees.insert(t.path.clone()) };
                        c.sure = false;
                    }
                }
            }
            if !done.is_empty() {
                Self::section(ui, theme, &format!("BRANCHES ALREADY IN {}", base.to_uppercase()));
                for b in &done {
                    let on = c.branches.contains(&b.name);
                    if check(ui, theme, ("s-term-clean-branch", &b.name), &b.name, &age(b.when), &[(b.standing(&base), theme.ink.tertiary)], Some(on)).on_hover_text(&b.subject).clicked() {
                        if on { c.branches.remove(&b.name) } else { c.branches.insert(b.name.clone()) };
                    }
                }
            }
            if repo.linked().next().is_none() && done.is_empty() {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("✓ Nothing to clean up").color(c32(theme.palette[2]))));
            }
        });
        ui.allocate_rect(all, Sense::hover());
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
