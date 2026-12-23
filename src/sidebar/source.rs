//! Source control: what changed in the focused pane's project and which agent changed it, the commit box, push and pull,
//! and the last commits. The list of changed files (`List`) is the one Review shows too, at its side or at its top. Its
//! other page, the branches and worktrees, is `branches.rs`. Git runs on a thread for each click (`changes.rs`), and the
//! notice under the page says what came of it.

use super::parts::{button, main_button, tile, tool, Pic, Tone};
use super::*;
use crate::changes::{self, Which};
use crate::icons::Icon;
use crate::worktrees::plural;
use s_style::panel::{self, Action, Empty, Panel, Row, Section};
use s_style::widgets::Kind;
use std::borrow::Cow;
use std::cell::RefCell;

#[derive(Default)]
pub(super) struct Source {
    /// Shows the branches instead of the changes.
    pub(super) branches: bool,
    pub(super) b: super::branches::Branches,
    /// The commit message being written, for each project.
    drafts: HashMap<PathBuf, String>,
    /// The cursor goes to the message as soon as its field is there.
    write: bool,
    /// How high the foot with the commit box was drawn.
    foot: f32,
    /// Only the files of this agent (its process group), or with None those of no agent.
    pub(super) only: Option<Option<u32>>,
}

impl Sidebar {
    /// Opens Review on the changes of this agent (its process group).
    pub fn show_changes_of(&mut self, pgid: u32) {
        self.source.only = Some(Some(pgid));
        self.show_review(None);
    }

    /// The key for it: the cursor goes to the commit message, in the list of changes when that is what shows, else in Review.
    pub fn write_commit(&mut self) {
        if !(self.open && self.tab == Tab::Changes && !self.source.branches && !self.review.open) {
            if !self.reviewing() {
                self.back_to(None);
                self.source.only = None;
            }
            self.show_review(None);
        }
        self.source.write = true;
        self.ctx.request_repaint();
    }

    /// The message's field is about to have the keyboard: what is typed meanwhile is for it.
    pub fn commit_opening(&self) -> bool {
        self.source.write && self.snapshot().is_none_or(|s| s.git.as_ref().is_some_and(|g| !g.changes.is_empty()))
    }

    /// There is nothing to commit, so no field to write in.
    pub(super) fn no_commit(&mut self) {
        self.source.write = false;
    }
}

/// An agent that changed files which aren't committed yet.
pub(super) struct Author {
    pub(super) pgid: u32,
    pub(super) tool: &'static str,
    pub(super) name: String,
    pub(super) color: Color32,
    /// From the project's folder.
    pub(super) files: HashSet<String>,
}

impl Author {
    /// Its tile, with its middle at `c`.
    pub(super) fn tile(&self, p: &egui::Painter, theme: &Theme, c: egui::Pos2, d: f32) {
        tile(p, theme, self.tool, self.color, c, d);
    }
}

/// What was clicked in the list of changed files.
pub(super) enum Hit {
    /// Read this file in Review.
    Show(String),
    File(String, Click),
    /// All of these go in the next commit, or stay out of it.
    Stage(Vec<String>, bool),
    Only(Option<Option<u32>>),
    Drag(PathBuf),
    Insert(PathBuf),
    Act(UiAction),
}

/// The changed files as a list shows them: each agent's together, else what the next commit takes first. It is gathered before
/// it is drawn, since Review draws it amid its own scroll.
pub(super) struct List<'a> {
    pub(super) root: &'a Path,
    /// Paths are typed as they are from here.
    pub(super) base: PathBuf,
    /// The files, and whether each was read.
    pub(super) files: Vec<(Cow<'a, Change>, bool)>,
    pub(super) authors: &'a [Author],
    pub(super) only: Option<Option<u32>>,
    /// What is staged stands apart from the rest; else a file says so itself, and stays in its place when it is staged.
    pub(super) halves: bool,
    /// Only so many show until the others are asked for.
    pub(super) few: Option<usize>,
    /// There are more than these.
    pub(super) cut: bool,
}

/// What is said of a file beside its name: where it is, what became of it, how much of it is in the next commit, and the
/// other agents that edited it.
fn about(c: &Change, others: &[&Author], halves: bool) -> String {
    let mut v = vec![];
    v.extend(c.rel.rsplit_once('/').map(|(dir, _)| dir.to_string()));
    v.extend(c.kind.news().map(String::from));
    if c.staged && (c.unstaged || !halves) {
        v.push(if c.unstaged { "partly staged" } else { "staged" }.into());
    }
    v.extend(others.iter().map(|a| format!("also {}", a.name)));
    v.join(" · ")
}

/// "+12 −3", as far as it is known.
pub(super) fn lines_words(adds: Option<u32>, dels: Option<u32>) -> String {
    let one = |sign: &str, n: Option<u32>| n.filter(|&n| n > 0).map(|n| format!("{sign}{n}"));
    [one("+", adds), one("−", dels)].into_iter().flatten().collect::<Vec<_>>().join(" ")
}

impl List<'_> {
    /// The files of each agent that has some, and last those of nobody: the agent's place in `authors`, and the files. With one
    /// agent asked for, all it edited are its own; else a file is with the first one that did.
    fn by_author(&self) -> Vec<(usize, Vec<usize>)> {
        let n = self.authors.len();
        let first = |c: &Change| self.authors.iter().position(|a| a.files.contains(&c.rel)).unwrap_or(n);
        (0..=n).map(|k| {
            let asked = self.authors.get(k).is_some_and(|a| self.only == Some(Some(a.pgid)));
            let its = |c: &Change| if asked { self.authors[k].files.contains(&c.rel) } else { first(c) == k };
            (k, (0..self.files.len()).filter(|&i| its(&self.files[i].0)).collect::<Vec<_>>())
        }).filter(|(_, f)| !f.is_empty()).collect()
    }

    /// Draws it; `at`: the file Review has in view. In a wide place a file's folder stands on its line, else under its name.
    pub(super) fn show(&self, p: &mut panel::Body, theme: &Theme, at: Option<&str>) -> Vec<Hit> {
        let mut out = vec![];
        if !self.authors.is_empty() {
            for (k, files) in self.by_author() {
                let who = self.authors.get(k);
                let me = Some(who.map(|a| a.pgid));
                let on = self.only == me;
                if who_row(p, theme, who, files.len(), on, self.only.is_some() && !on) {
                    out.push(Hit::Only(if on { None } else { me }));
                }
                if self.only.is_none() || on {
                    self.rows(p, theme, &format!("files-{k}"), &files, who, at, &mut out);
                }
                p.space(6.0);
            }
        } else if self.halves && self.files.iter().any(|f| f.0.staged) {
            for (title, staged) in [("Staged", true), ("Not staged", false)] {
                let files: Vec<usize> = (0..self.files.len()).filter(|&i| self.files[i].0.staged == staged).collect();
                if files.is_empty() {
                    continue;
                }
                let note = if staged { "in the next commit".to_string() } else { files.len().to_string() };
                let acts = [if staged { Action::new(Icon::Close, "Take them all out of the next commit") } else { Action::new(Icon::Plus, "Stage them all") }];
                let s = p.section(Section::new(title).note(&note).actions(&acts), |p| self.rows(p, theme, title, &files, None, at, &mut out));
                if s.action.is_some() {
                    out.push(Hit::Stage(files.iter().flat_map(|&i| self.files[i].0.paths()).collect(), !staged));
                }
            }
        } else {
            self.rows(p, theme, "files", &(0..self.files.len()).collect::<Vec<_>>(), None, at, &mut out);
        }
        if self.cut {
            p.text(&format!("Only the first {} are listed.", self.files.len()));
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn rows(&self, p: &mut panel::Body, theme: &Theme, key: &str, files: &[usize], under: Option<&Author>, at: Option<&str>, out: &mut Vec<Hit>) {
        match self.few {
            Some(n) => p.few(key, "files", files.len(), n, |p, i| self.row(p, theme, files[i], under, at, out)),
            None => files.iter().for_each(|&i| self.row(p, theme, i, under, at, out)),
        }
    }

    /// A changed file: its name, where it is, its lines; what can be done with it comes under the pointer, throwing it away last.
    fn row(&self, p: &mut panel::Body, theme: &Theme, i: usize, under: Option<&Author>, at: Option<&str>, out: &mut Vec<Hit>) {
        let (c, read) = &self.files[i];
        let by: Vec<&Author> = self.authors.iter().filter(|a| a.files.contains(&c.rel)).collect();
        let others: Vec<&Author> = by.iter().copied().filter(|a| under.is_none_or(|u| u.pgid != a.pgid)).collect();
        let name = c.rel.rsplit('/').next().unwrap_or(&c.rel);
        let (about, lines) = (about(c, &others, self.halves), lines_words(c.adds, c.dels));
        let (icon, ink) = if *read { (Icon::Check, theme.ink.secondary) } else { file_icon(Path::new(&c.rel), false, false, theme) };
        let mut acts = vec![];
        if c.unstaged {
            acts.push((Action::new(Icon::Plus, "Stage it for the next commit"), Click::Stage(true)));
        } else if c.staged {
            acts.push((Action::new(Icon::Close, "Take it out of the next commit"), Click::Stage(false)));
        }
        if c.kind == ChangeKind::Untracked {
            acts.push((Action::new(Icon::Trash, "Move it to the trash").danger(), Click::Trash));
        } else if c.can_discard() {
            acts.push((Action::new(Icon::Undo, "Discard its changes (Undo brings them back)").danger(), Click::Discard));
        }
        let shown: Vec<Action> = acts.iter().map(|a| a.0).collect();
        let wide = p.width() > 460.0;
        let value = if wide && !about.is_empty() { format!("{about}   {lines}") } else { lines };
        let row = Row::new(name).key(("change", &c.rel)).icon(icon).icon_ink(ink).value(&value).value_ink(theme.ink.secondary).actions(&shown).quiet(*read).current(at == Some(c.rel.as_str()));
        let r = p.row(if wide { row } else { row.detail(&about) });
        if r.clicked {
            out.push(Hit::Show(c.rel.clone()));
        }
        if let Some(i) = r.action {
            out.push(Hit::File(c.rel.clone(), acts[i].1));
        }
        let abs = self.root.join(&c.rel);
        let resp = r.response.interact(CLICK_DRAG);
        if resp.drag_started_by(egui::PointerButton::Primary) {
            out.push(Hit::Drag(abs.clone()));
        }
        if resp.middle_clicked() {
            out.push(Hit::Insert(abs.clone()));
        }
        let mut tip = format!("{}\n{}", c.rel, c.kind.word());
        if let Some(old) = &c.from {
            tip += &format!(", was {old}");
        }
        if let Some(t) = c.mtime.and_then(|t| t.elapsed().ok()) {
            tip += &format!(", changed {}", crate::words::ago(t.as_secs() as i64));
        }
        by.iter().for_each(|a| tip += &format!("\nEdited by {}", a.name));
        let resp = resp.on_hover_text(tip);
        resp.context_menu(|ui| {
            let mut item = |ui: &mut egui::Ui, on: bool, label: &str, what: Click| {
                if on && ui.button(label).clicked() {
                    out.push(Hit::File(c.rel.clone(), what));
                    ui.close_menu();
                }
            };
            item(ui, c.unstaged, "Stage file  (git add)", Click::Stage(true));
            item(ui, c.staged, "Unstage file", Click::Stage(false));
            item(ui, c.kind == ChangeKind::Untracked, "Move to the trash", Click::Trash);
            item(ui, c.can_discard(), "Discard its changes", Click::Discard);
            if c.unstaged || c.staged {
                ui.separator();
            }
            let mut acts = vec![];
            Sidebar::path_menu(ui, &self.base, None, &abs, false, &mut acts);
            out.extend(acts.into_iter().map(Hit::Act));
        });
    }
}

/// Whose files come under it: an agent by its tile and name, or nobody's. A click shows only those (`on`), which are then what
/// a commit takes; `off`: another one's are what shows. True when it was clicked.
fn who_row(p: &mut panel::Body, theme: &Theme, who: Option<&Author>, n: usize, on: bool, off: bool) -> bool {
    let (name, tip) = match who {
        Some(a) => (a.name.as_str(), if on { "Shows everybody's changes again".to_string() } else { format!("Only what {} edited, here and in the commit", a.name) }),
        None => ("No agent", "Files no agent in a pane edited, as far as S-term can tell: yours, or made by a command".into()),
    };
    let axis = p.place(34.0);
    let r = axis.expand2(vec2(panel::AXIS - panel::INSET, -1.0));
    p.ui(|ui| {
        let resp = ui.interact(r, Id::new(("s-term-who", who.map(|a| a.pgid))), CLICK);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, name));
        let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
        let painter = ui.painter();
        painter.rect_filled(r, 8.0, if on { theme.surface.raised } else { theme.surface.hover.gamma_multiply(0.55 * hover) });
        let cy = r.center().y;
        let mut x = axis.min.x;
        if let Some(a) = who {
            a.tile(painter, theme, pos2(x + 8.0, cy), 18.0);
            x += 24.0;
        }
        let small = FontId::proportional(12.5);
        let what = if on { format!("{}, only these", plural(n as u32, "file")) } else { plural(n as u32, "file") };
        let right = painter.text(pos2(axis.max.x, cy), Align2::RIGHT_CENTER, what, small, theme.ink.secondary);
        let semi = FontId::new(13.0, egui::FontFamily::Name(s_style::fonts::SEMIBOLD.into()));
        let shown = s_style::chrome::elide_title(painter, name, &semi, right.min.x - x - 10.0);
        painter.text(pos2(x, cy), Align2::LEFT_CENTER, shown, semi, if off { theme.ink.secondary } else { theme.ink.primary });
        resp.on_hover_text(tip).clicked()
    })
}

impl Sidebar {
    /// Runs something the user clicked in Source control, on a thread of its own.
    pub fn change(&mut self, job: changes::Job) {
        self.work("Working…", move |say| changes::run(job, say));
    }

    /// The agents that edited files of this project that aren't committed, in the order of their panes.
    pub(super) fn authors(&self, theme: &Theme, snap: &Snapshot) -> Vec<Author> {
        let Some(g) = &snap.git else { return vec![] };
        let usage = self.usage.snapshot();
        let Some(data) = self.usage_ui.demo.as_ref().or(usage.as_deref().map(|s| &s.agents)) else { return vec![] };
        let of = |a: &crate::usage_ui::AgentPane| {
            let live = data.get(&a.pgid).filter(|d| d.tool == a.tool)?.live.as_ref()?;
            let edited: HashSet<&Path> = live.changed.iter().filter_map(|p| Path::new(p).strip_prefix(&snap.root).ok()).collect();
            let files: HashSet<String> = g.changes.iter().filter(|c| edited.contains(Path::new(&c.rel))).map(|c| c.rel.clone()).collect();
            let name = if a.name.is_empty() { a.tool.to_string() } else { a.name.clone() };
            (!files.is_empty()).then(|| Author { pgid: a.pgid, tool: a.tool, name, color: crate::theme::agent_hue(theme, a.hue.unwrap_or(0)), files })
        };
        self.agents.iter().filter_map(of).collect()
    }

    /// Source control, over the whole of `ui`: its page, and under it the notice of what was done last.
    pub(super) fn source(&mut self, ui: &mut egui::Ui, theme: &Theme, actions: &mut Vec<UiAction>) {
        let all = ui.available_rect_before_wrap();
        let notice_h = self.notice_height(ui, all.width() - 24.0);
        if notice_h > 0.0 {
            self.notice(ui, theme, Rect::from_min_max(pos2(all.min.x + 12.0, all.max.y - notice_h - 6.0), all.max - vec2(12.0, 12.0)));
        }
        let mut page = ui.new_child(egui::UiBuilder::new().max_rect(all.with_max_y(all.max.y - if notice_h > 0.0 { notice_h + 12.0 } else { 0.0 })));
        let snap = self.shown.clone();
        match snap.as_deref().map(|s| (s, s.git.as_ref())) {
            None => self.open &= !shell("Changes").show(&mut page, theme, |p| p.loading("Reading the changes", 4)).closed,
            Some((_, None)) => {
                self.no_commit();
                let e = Empty::new("Not a git repository").hint("There is nothing to compare its files with. Files shows them.").icon(Icon::Git);
                self.open &= !shell("Changes").show(&mut page, theme, |p| p.empty(e)).closed;
            }
            Some((snap, Some(_))) if self.source.branches => self.branches_page(&mut page, theme, snap, actions),
            Some((snap, Some(g))) => self.changes_page(&mut page, theme, snap, g, actions),
        }
        ui.allocate_rect(all, Sense::hover());
    }

    /// The two pages of it, under the panel's first line.
    pub(super) fn pages(&mut self, p: &mut panel::Body, g: &GitInfo) {
        let trees = if g.worktrees > 0 { format!("Branches · {}", plural(g.worktrees as u32, "worktree")) } else { "Branches".into() };
        if p.choice(&mut self.source.branches, &[(false, "Changes"), (true, &trees)]) {
            self.source.b = Default::default();
        }
    }

    /// The branch, how far it is from its remote, and how many files changed.
    pub(super) fn branch_line(ui: &mut egui::Ui, theme: &Theme, g: &GitInfo) {
        // Right side (change count, ahead/behind) is placed first; the branch gets the space that's
        // left and ends in "…" when it doesn't fit, so a long branch name never runs into it.
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        let p = ui.painter();
        let cy = r.center().y;
        let n = g.changes.len();
        let (txt, col) = if n == 0 { ("clean".to_string(), c32(theme.palette[2])) } else { (format!("{n} changed"), c32(theme.palette[3])) };
        let rg = p.layout_no_wrap(txt, FontId::proportional(11.0), col);
        let mut x = r.max.x - rg.size().x;
        p.galley(pos2(x, cy - rg.size().y / 2.0), rg, col);
        let mut ab = Vec::new();
        if g.ahead > 0 {
            ab.push(format!("↑{}", g.ahead));
        }
        if g.behind > 0 {
            ab.push(format!("↓{}", g.behind));
        }
        if !ab.is_empty() {
            let ag = p.layout_no_wrap(ab.join(" "), FontId::monospace(11.5), theme.muted);
            x -= ag.size().x + 8.0;
            p.galley(pos2(x, cy - ag.size().y / 2.0), ag, theme.muted);
        }
        crate::icons::draw(p, crate::icons::Icon::Git, crate::icons::center_rect(pos2(r.min.x + 7.0, cy), 14.0), theme.accent2);
        let mut job = egui::text::LayoutJob::simple_singleline(g.branch.clone(), FontId::monospace(12.0), theme.accent2);
        job.wrap = egui::text::TextWrapping { max_width: (x - 12.0 - (r.min.x + 20.0)).max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let bg = p.layout_job(job);
        p.galley(pos2(r.min.x + 20.0, cy - bg.size().y / 2.0), bg, theme.accent2);
        resp.on_hover_text(&g.branch);
    }

    /// The changes alone, in the narrow panel: how much changed, the files, the last commits closed under them, and the commit
    /// box as its foot.
    fn changes_page(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, g: &GitInfo, actions: &mut Vec<UiAction>) {
        let authors = self.authors(theme, snap);
        self.keep_only(g, &authors);
        let shown = self.shown_changes(g, &authors);
        let n = g.changes.len();
        let (adds, dels) = shown.iter().fold((0, 0), |s, c| (s.0 + c.adds.unwrap_or(0), s.1 + c.dels.unwrap_or(0)));
        let staged = g.changes.iter().filter(|c| c.staged).count();
        let answer = match n {
            0 => "Everything is committed".to_string(),
            _ if g.truncated => format!("More than {n} files changed"),
            _ => format!("{} changed", crate::words::count(n, "file")),
        };
        let lines = lines_words(Some(adds), Some(dels));
        let note = [lines, if staged > 0 { format!("{staged} staged") } else { String::new() }].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        let foot_h = if n > 0 || g.remote { self.source.foot.max(40.0) } else { 0.0 };
        let mut hits = vec![];
        let list = self.list(snap, g, &authors, &g.changes.iter().collect::<Vec<_>>());
        // (The foot and the page are drawn one after the other, each with all of it.)
        let me = RefCell::new(self);
        let out = shell("Changes").answer(&answer).note(&note).show_with_foot(ui, theme, foot_h, |ui| {
            let mut me = me.borrow_mut();
            let top = ui.cursor().min.y;
            if n > 0 {
                let who = me.only_name(&authors);
                me.commit_box(ui, theme, snap, g, &shown, who.as_deref(), 2, Tone::Main);
            }
            if g.remote {
                me.sync_row(ui, theme, snap, g);
            }
            let h = ui.min_rect().max.y - top + 24.0;
            if (h - me.source.foot).abs() > 0.5 {
                me.source.foot = h;
                ui.ctx().request_repaint();
            }
        }, |p| {
            let mut me = me.borrow_mut();
            me.pages(p, g);
            if n == 0 {
                me.no_commit();
                p.empty(Empty::new("Nothing to review").hint("What you or an agent changes shows here by itself.").icon(Icon::Check));
            } else {
                p.space(4.0);
                if p.buttons(&[(Kind::Secondary, "Read them in Review")]).is_some() {
                    me.show_review(None);
                }
                p.space(8.0);
                hits = list.show(p, theme, None);
            }
            me.commit_list(p, theme, g, actions);
        });
        let me = me.into_inner();
        me.open &= !out.closed;
        me.list_hits(snap, hits, actions);
    }

    /// The changes as a list: `files` in this order.
    pub(super) fn list<'a>(&self, snap: &'a Snapshot, g: &'a GitInfo, authors: &'a [Author], files: &[&'a Change]) -> List<'a> {
        let read = |c: &Change| !self.review.ranged() && self.review.has_read(&c.rel);
        List { root: &snap.root, base: self.cwd.clone().unwrap_or_else(|| snap.dir.clone()), files: files.iter().map(|c| (Cow::Borrowed(*c), read(c))).collect(), authors, only: self.source.only, halves: true, few: None, cut: g.truncated }
    }

    /// Does what was clicked in a list of changed files.
    pub(super) fn list_hits(&mut self, snap: &Snapshot, hits: Vec<Hit>, actions: &mut Vec<UiAction>) {
        for h in hits {
            match h {
                Hit::Show(rel) => self.show_file(rel),
                Hit::File(rel, what) => self.change_file(snap, &rel, what),
                Hit::Stage(paths, on) => self.change(changes::Job::Stage { root: snap.root.clone(), paths, on }),
                Hit::Only(who) => self.source.only = who,
                Hit::Drag(abs) => self.drag = Some(super::explorer::Drag { paths: vec![abs], out: false, over: false, dropped: None }),
                Hit::Insert(abs) => {
                    let base = self.cwd.clone().unwrap_or_else(|| snap.dir.clone());
                    actions.push(UiAction::Insert(Self::insert_text(&base, &abs)));
                }
                Hit::Act(a) => actions.push(a),
            }
        }
    }

    /// The changes of whom they are asked of.
    pub(super) fn shown_changes<'a>(&self, g: &'a GitInfo, authors: &[Author]) -> Vec<&'a Change> {
        g.changes.iter().filter(|c| match self.source.only.filter(|_| !authors.is_empty()) {
            None => true,
            Some(None) => !authors.iter().any(|a| a.files.contains(&c.rel)),
            Some(Some(pgid)) => authors.iter().any(|a| a.pgid == pgid && a.files.contains(&c.rel)),
        }).collect()
    }

    /// Does what was clicked for a changed file.
    pub(super) fn change_file(&mut self, snap: &Snapshot, rel: &str, what: Click) {
        let root = snap.root.clone();
        let paths = || snap.git.iter().flat_map(|g| &g.changes).find(|c| c.rel == rel).map(Change::paths).unwrap_or_default();
        match what {
            Click::Stage(on) => self.change(changes::Job::Stage { root, paths: paths(), on }),
            Click::Discard => self.change(changes::Job::Discard { root, paths: vec![rel.into()] }),
            Click::Trash => self.run(crate::files::Op::Trash(vec![root.join(rel)])),
        }
    }

    /// An agent that ended, or whose files were all committed, isn't asked for any more.
    pub(super) fn keep_only(&mut self, g: &GitInfo, authors: &[Author]) {
        self.source.only = self.source.only.filter(|w| match w {
            Some(pgid) => authors.iter().any(|a| a.pgid == *pgid),
            None => !authors.is_empty() && g.changes.iter().any(|c| !authors.iter().any(|a| a.files.contains(&c.rel))),
        });
    }

    /// Whose changes are asked for, by name.
    pub(super) fn only_name(&self, authors: &[Author]) -> Option<String> {
        let who = self.source.only.filter(|_| !authors.is_empty())?;
        Some(who.and_then(|pgid| authors.iter().find(|a| a.pgid == pgid)).map_or("No agent".into(), |a| a.name.clone()))
    }

    /// The message (`rows` lines high at first), what the commit takes, and Commit. Ctrl+Enter commits too. `tone`: how much the
    /// button stands out, while something else is the main thing to do.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn commit_box(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, g: &GitInfo, shown: &[&Change], who: Option<&str>, rows: usize, tone: Tone) {
        let staged = g.changes.iter().filter(|c| c.staged).count();
        let files = |n: usize| plural(n as u32, "file");
        let (which, what, tip) = match who {
            Some(name) => (Which::Only(shown.iter().flat_map(|c| c.paths()).collect()), format!("{name}: {}", files(shown.len())), "Commits the files listed as theirs and leaves the others as they are"),
            None if staged > 0 => (Which::Staged, format!("{} staged", files(staged)), "Commits what is staged, and nothing else"),
            None if g.changes.len() == 1 => (Which::All, "The changed file".into(), "Commits every change"),
            None if g.truncated => (Which::All, format!("Every change, more than {}", files(g.changes.len())), "Commits every change, those that aren't listed and new files too"),
            None => {
                // (What git doesn't know yet goes in too, a log as well as a source file: that is said.)
                let new = g.changes.iter().filter(|c| c.kind == ChangeKind::Untracked).count();
                let new = if new > 0 { format!(", {new} new") } else { String::new() };
                (Which::All, format!("All {}{new}", files(g.changes.len())), "Commits every change, new files too. Stage some files first to commit only those")
            }
        };
        let clash = g.changes.iter().any(|c| c.kind == ChangeKind::Conflict);
        let id = Id::new("s-term-commit-message");
        let busy = self.ex.busy > 0;
        if std::mem::take(&mut self.source.write) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let draft = self.source.drafts.entry(snap.root.clone()).or_default();
        let focused = ui.memory(|m| m.has_focus(id));
        let mut go = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter));
        let stroke = egui::Stroke::new(1.0_f32, if focused { theme.accent } else { theme.line.strong });
        let mut write = false;
        egui::Frame::none().fill(theme.bar).stroke(stroke).rounding(8.0).inner_margin(egui::Margin::symmetric(9.0, 7.0)).outer_margin(1.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let top = ui.cursor().min;
            egui::ScrollArea::vertical().id_salt("s-term-commit-scroll").max_height(150.0).show(ui, |ui| {
                let hint = RichText::new("What changed, and why").color(theme.ink.secondary);
                ui.add(egui::TextEdit::multiline(draft).id(id).hint_text(hint).frame(false).desired_rows(rows).desired_width(f32::INFINITY).margin(egui::Margin::ZERO).font(FontId::proportional(13.0)));
            });
            if draft.is_empty() && !focused && ui.available_width() > 280.0 {
                ui.painter().text(pos2(ui.max_rect().max.x, top.y + 8.0), Align2::RIGHT_CENTER, "Ctrl+Shift+Enter", FontId::monospace(11.0), theme.ink.secondary);
            }
            ui.add_space(6.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
            let mut right = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
            // What keeps it from being pressed is what it says; without a message, it leads to the field.
            if clash {
                main_button(&mut right, theme, "Resolve the conflicts first", "", "git can't commit files that are in conflict", tone, false);
            } else if draft.trim().is_empty() {
                write = main_button(&mut right, theme, "Write a message first", "", "Puts the cursor there (Ctrl+Shift+Enter)", Tone::Plain, true);
            } else if busy {
                main_button(&mut right, theme, "Working…", "", "", tone, false);
            } else {
                go |= main_button(&mut right, theme, "Commit", "Ctrl+Enter", tip, tone, true);
            }
            go &= !draft.trim().is_empty() && !busy && !clash;
            let font = FontId::proportional(12.5);
            let left = Rect::from_min_max(r.min, pos2(right.min_rect().min.x - 8.0, r.max.y));
            let text = s_style::chrome::elide_title(ui.painter(), &what, &font, left.width());
            ui.painter().text(left.left_center(), Align2::LEFT_CENTER, text, font, theme.ink.secondary);
            ui.interact(left, id.with("what"), Sense::hover()).on_hover_text(format!("{what}. {tip}"));
        });
        if write {
            ui.memory_mut(|m| m.request_focus(id));
        }
        self.typing |= ui.memory(|m| m.has_focus(id));
        if go {
            let message = draft.clone();
            // (That was the last of it: the pane has the keyboard again.)
            ui.memory_mut(|m| m.surrender_focus(id));
            self.change(changes::Job::Commit { root: snap.root.clone(), message, which });
        }
    }

    /// A commit went through, or was undone: its message leaves the box, or comes back to it.
    pub(super) fn draft(&mut self, root: &Path, message: &str, back: bool) {
        let d = self.source.drafts.entry(root.to_path_buf()).or_default();
        if back && d.trim().is_empty() {
            *d = message.into();
        } else if !back && d == message {
            d.clear();
        }
    }

    /// How the branch stands to the remote's, and what brings them together.
    pub(super) fn sync_row(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, g: &GitInfo) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
        right.spacing_mut().item_spacing.x = 6.0;
        let free = self.ex.busy == 0;
        let root = || snap.root.clone();
        let mut job = None;
        if tool(&mut right, theme, Pic::Refresh, "Look for new commits on the remote (git fetch)", (free, false)).clicked() {
            job = Some(changes::Job::Fetch { root: root() });
        }
        let text = match &g.upstream {
            None => {
                if !g.commits.is_empty() && button(&mut right, theme, "Publish", "Puts this branch on the remote (git push -u)", Tone::Plain, free) {
                    job = Some(changes::Job::Push { root: root() });
                }
                "Only on this computer".to_string()
            }
            Some(up) => {
                if g.ahead > 0 && button(&mut right, theme, &format!("Push {}", g.ahead), &format!("Sends {} to {up}", plural(g.ahead, "commit")), Tone::Plain, free) {
                    job = Some(changes::Job::Push { root: root() });
                }
                if g.behind > 0 && button(&mut right, theme, &format!("Pull {}", g.behind), &format!("Takes {} from {up}", plural(g.behind, "new commit")), Tone::Plain, free) {
                    job = Some(changes::Job::Pull { root: root() });
                }
                match (g.ahead, g.behind) {
                    (0, 0) => format!("Same as {up}"),
                    (a, 0) => format!("{} to push", plural(a, "commit")),
                    (0, b) => format!("{} to pull", plural(b, "commit")),
                    (a, b) => format!("{a} to push, {b} to pull"),
                }
            }
        };
        let font = FontId::proportional(12.5);
        let room = right.min_rect().min.x - r.min.x - 10.0;
        ui.painter().text(pos2(r.min.x, r.center().y), Align2::LEFT_CENTER, s_style::chrome::elide_title(ui.painter(), &text, &font, room), font, theme.ink.secondary);
        if let Some(j) = job {
            self.change(j);
        }
    }

    /// The last commits, closed until they are wanted; a click on one reads it in Review.
    pub(super) fn commit_list(&mut self, p: &mut panel::Body, theme: &Theme, g: &GitInfo, actions: &mut Vec<UiAction>) {
        let Some(last) = g.commits.first() else { return };
        let mut open = None;
        let now = self.review.commit().filter(|_| self.reviewing()).map(String::from);
        p.section(Section::new("Recent commits").closed().closed_note(&format!("last {}", since(&last.when))), |p| {
            for c in &g.commits {
                let by = c.agent().map_or("", |a| if a == Agent::Claude { "Claude · " } else { "Gemini · " });
                let when = format!("{by}{}", short_age(&c.when));
                let r = p.row(Row::new(&c.subject).key(("commit", &c.hash)).value(&when).value_ink(theme.ink.secondary).quiet(now.is_some() && now.as_deref() != Some(c.hash.as_str())));
                let resp = r.response.on_hover_ui(|ui| {
                    ui.label(RichText::new(&c.subject).strong());
                    ui.label(format!("{} <{}>", c.author, c.email));
                    for a in &c.coauthors {
                        ui.label(format!("Co-authored-by: {a}"));
                    }
                    ui.label(format!("{} · {}", c.hash, c.date));
                    ui.label(RichText::new("Click: read it in Review · middle-click: insert hash · right-click: copy").size(11.0));
                });
                if r.clicked {
                    open = Some(&c.hash);
                }
                if resp.middle_clicked() {
                    actions.push(UiAction::Insert(format!("{} ", c.hash)));
                }
                resp.context_menu(|ui| {
                    let mut item = |label: &str, a: UiAction| {
                        if ui.button(label).clicked() {
                            actions.push(a);
                            ui.close_menu();
                        }
                    };
                    item("Insert hash into terminal", UiAction::Insert(format!("{} ", c.hash)));
                    item("Copy hash", UiAction::Copy(c.hash.clone()));
                    item("Copy author", UiAction::Copy(format!("{} <{}>", c.author, c.email)));
                });
            }
        });
        if let Some(hash) = open {
            self.show_commit(hash);
        }
    }
}

/// The panel of either page.
pub(super) fn shell(title: &str) -> Panel<'_> {
    Panel::new("changes", title).closes("Hide panel (Ctrl+Shift+B)")
}

/// "22 min ago", of git's "22 minutes ago".
fn since(when: &str) -> String {
    match short_age(when) {
        s if s == "now" => s,
        s => format!("{s} ago"),
    }
}

/// What was clicked for a changed file.
#[derive(Clone, Copy)]
pub(super) enum Click {
    Stage(bool),
    Discard,
    Trash,
}

impl ChangeKind {
    /// What a file is besides changed, in a word.
    pub(super) fn news(self) -> Option<&'static str> {
        match self {
            Self::Untracked | Self::Added => Some("new"),
            Self::Deleted => Some("deleted"),
            Self::Renamed => Some("renamed"),
            Self::Conflict => Some("in conflict"),
            Self::Modified | Self::Other => None,
        }
    }
}

impl Change {
    /// The names git knows it by: a renamed file's old one too.
    pub(super) fn paths(&self) -> Vec<String> {
        std::iter::once(self.rel.clone()).chain(self.from.clone()).collect()
    }

    /// Whether its changes can be thrown away, back to what is staged or committed.
    pub(super) fn can_discard(&self) -> bool {
        self.unstaged && !matches!(self.kind, ChangeKind::Untracked | ChangeKind::Conflict)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::Repo;
    use crate::usage::{Live, PaneAgent};
    use crate::usage_ui::AgentPane;

    /// The panel and the viewer in a window, driven by real input, on a repository of their own. What is clicked is found
    /// by its words on the screen.
    struct Rig {
        repo: Repo,
        ctx: egui::Context,
        sb: Sidebar,
        cfg: crate::config::Config,
        acts: Vec<UiAction>,
        words: Vec<(String, Rect)>,
        /// Programs standing in for agents: only their folder counts.
        agents: Vec<std::process::Child>,
        /// How wide the window is.
        wide: f32,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            for a in &mut self.agents {
                let _ = a.kill();
                let _ = a.wait();
            }
        }
    }

    fn words(s: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
        match s {
            egui::Shape::Text(t) if clip.intersects(t.visual_bounding_rect()) => out.push((t.galley.text().to_string(), t.visual_bounding_rect().intersect(clip))),
            egui::Shape::Vec(v) => v.iter().for_each(|s| words(s, clip, out)),
            _ => {}
        }
    }

    impl Rig {
        fn new(name: &str, setup: &str) -> Self {
            let repo = Repo::new(name);
            repo.sh(setup);
            let ctx = egui::Context::default();
            let mut fonts = s_style::fonts::definitions();
            s_style::fonts::add_weights(&mut fonts);
            ctx.set_fonts(fonts);
            Theme::preset("graphite").apply_visuals(&ctx);
            let mut sb = Sidebar::new(ctx.clone());
            sb.show_view(Tab::Changes);
            sb.review.open = false;
            sb.follow(Some(repo.root()));
            let mut r = Rig { repo, ctx, sb, cfg: Default::default(), acts: vec![], words: vec![], agents: vec![], wide: 1300.0 };
            r.until("the first snapshot", |r| r.sb.snapshot().is_some());
            r.settle();
            r
        }

        /// An agent in a pane of this window, in the repository, that edited `files`.
        fn agent(&mut self, name: &str, files: &[&str]) {
            let child = std::process::Command::new("sleep").arg("60").current_dir(self.repo.root()).spawn().unwrap();
            let (pgid, pane) = (child.id(), 10 + self.agents.len() as u64);
            self.agents.push(child);
            let changed = files.iter().map(|f| self.repo.root().join(f).to_string_lossy().into_owned()).collect();
            let live = Live { label: String::new(), model: "m".into(), context_tokens: 0, context_size: None, context_pct: None, last_ts: 0, requests: 1, totals: vec![], here: true, changed, changed_at: vec![], step: None };
            let mut agents = self.sb.agents.clone();
            agents.push(AgentPane { window: None, pane, tool: "claude", pgid, tab: 0, title: name.into(), state: None, wait: None, msg: None, since: None, unseen: false, menu: None, hue: Some(agents.len()), name: name.into() });
            let mut data = self.sb.usage_ui.demo.take().unwrap_or_default();
            data.insert(pgid, PaneAgent { tool: "claude", folder: None, live: Some(live) });
            self.sb.agents_demo(agents, data, None);
        }

        fn frame(&mut self, events: Vec<egui::Event>, modifiers: egui::Modifiers) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(self.wide, 900.0))), events, modifiers, ..Default::default() };
            let theme = Theme::preset("graphite");
            let Rig { ctx, sb, cfg, acts, .. } = self;
            let esc = input.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::Escape, pressed: true, .. }));
            let out = ctx.run(input, |ctx| {
                // (As `handle_keyboard` does, before anything is drawn.)
                if esc && !sb.typing() && sb.viewer_active() {
                    sb.viewer_escape();
                }
                sb.begin(ctx, &theme, cfg);
                let review = sb.reviewing();
                if !review {
                    egui::SidePanel::left("s-term-sidebar").default_width(380.0).show(ctx, |ui| sb.panel_ui(ui, &theme, cfg, &Default::default(), &Default::default(), acts));
                }
                sb.take_loaded();
                egui::CentralPanel::default().show(ctx, |ui| {
                    if review {
                        sb.review_ui(ui, &theme, acts);
                    } else if sb.viewer_active() && sb.viewer_ui(ui, &theme, acts) {
                        sb.close_viewer();
                    }
                });
                sb.end(ctx, acts);
            });
            self.words.clear();
            for s in &out.shapes {
                words(&s.shape, s.clip_rect, &mut self.words);
            }
        }

        fn settle(&mut self) {
            for _ in 0..4 {
                self.frame(vec![], Default::default());
            }
        }

        fn until(&mut self, what: &str, f: impl Fn(&Rig) -> bool) {
            let t0 = std::time::Instant::now();
            while !f(self) {
                // (Long: with the PC full of builds, git alone can take seconds.)
                assert!(t0.elapsed() < std::time::Duration::from_secs(30), "never: {what}\n{:?}", self.words.iter().map(|w| &w.0).collect::<Vec<_>>());
                std::thread::sleep(std::time::Duration::from_millis(15));
                self.frame(vec![], Default::default());
            }
        }

        fn sees(&self, text: &str) -> bool {
            self.words.iter().any(|w| w.0.contains(text))
        }

        fn click_at(&mut self, pos: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)], Default::default());
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }], Default::default());
            }
            self.settle();
        }

        /// Clicks the `n`th of the words that are just `text`, once they show.
        fn click(&mut self, text: &str, n: usize) {
            self.until(text, |r| r.words.iter().filter(|w| w.0 == text).count() > n);
            let at = self.words.iter().filter(|w| w.0 == text).nth(n).unwrap().1.center();
            self.click_at(at);
        }

        /// Rests the pointer on the first of the words that are just `text`.
        fn hover(&mut self, text: &str) {
            self.until(text, |r| r.has(text));
            let at = self.at(text).center();
            for _ in 0..12 {
                self.frame(vec![egui::Event::PointerMoved(at)], Default::default());
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }

        /// There are words that are just `text`.
        fn has(&self, text: &str) -> bool {
            self.words.iter().any(|w| w.0 == text)
        }

        fn at(&self, text: &str) -> Rect {
            self.words.iter().find(|w| w.0 == text).unwrap_or_else(|| panic!("no {text}: {:?}", self.words)).1
        }

        fn text(&mut self, s: &str) {
            self.frame(vec![egui::Event::Text(s.into())], Default::default());
            self.settle();
        }

        fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }], modifiers);
            }
        }
    }

    #[test]
    fn a_commit_from_the_panel_and_its_undo() {
        let mut r = Rig::new("ui-commit", "echo 11 >> a.txt; echo new > b.txt");
        assert!(r.sees("2 files changed") && r.sees("All 2 files, 1 new"));
        // Nothing is committed without a message: the button says so, and leads to it.
        r.key(egui::Key::Enter, egui::Modifiers::CTRL);
        assert!(!r.has("Commit"));
        r.click("Write a message first", 0);
        assert_eq!(r.repo.sh("git log --format=%s"), "first");
        assert!(r.sb.typing(), "the keys would reach the shell");
        r.text("Two files");
        r.key(egui::Key::Enter, egui::Modifiers::CTRL);
        assert!(!r.sb.typing(), "the pane has the keyboard again");
        r.until("the commit", |r| r.sees("Undo"));
        assert_eq!((r.repo.sh("git log --format=%s -1").as_str(), r.repo.sh("git status --short").as_str()), ("Two files", ""));
        r.until("an empty box", |r| r.sees("Everything is committed") && !r.sees("What changed, and why"));
        r.click("Undo", 0);
        r.until("the changes are back", |r| r.sees("b.txt") && r.sees("a.txt"));
        assert_eq!(r.repo.sh("git log --format=%s"), "first");
        assert!(r.sees("Two files"), "the message was lost");
    }

    #[test]
    fn two_agents_work_is_committed_one_at_a_time() {
        let mut r = Rig::new("ui-agents", "echo 11 >> a.txt; echo login > login.rs; echo cart > cart.rs; echo mine > mine.txt");
        r.agent("Fix the login", &["login.rs", "a.txt"]);
        r.agent("Build the cart", &["cart.rs"]);
        r.settle();
        r.click("Build the cart", 0);
        assert!(r.sees("cart.rs") && !r.sees("login.rs") && !r.sees("mine.txt"));
        r.click("No agent", 0);
        assert!(r.sees("mine.txt") && !r.sees("cart.rs"));
        r.click("Fix the login", 0);
        r.click("Write a message first", 0);
        r.text("Sign in");
        r.click("Commit", 0);
        r.until("the commit", |r| r.sees("Undo"));
        assert_eq!(r.repo.sh("git show --format= --name-only | sort"), "a.txt\nlogin.rs");
        assert_eq!(r.repo.sh("git status --short"), "?? cart.rs\n?? mine.txt");
    }

    #[test]
    fn one_part_of_a_diff_is_staged_or_thrown_away() {
        let mut r = Rig::new("ui-hunks", "seq 1 40 > a.txt; git commit -qam long; sed -i 's/^3$/three/; s/^33$/last/' a.txt");
        r.click("a.txt", 0);
        r.until("the diff", |r| r.has("three") && r.has("last"));
        r.settle();
        // At rest a file has one control, and nothing to throw it away with.
        assert!(r.words.iter().all(|w| !w.0.starts_with("Stage") && !w.0.starts_with("Discard")) && r.words.iter().filter(|w| w.0 == "Read").count() == 1, "{:?}", r.words);
        // On the change under the pointer: staging it, and last, apart, throwing it away.
        let line = r.at("line 1");
        r.hover("three");
        assert!(r.words.iter().filter(|w| w.0 == "Stage").count() == 1 && !r.has("Stage file"));
        assert!(r.at("Stage").max.x + 14.0 < r.at("Discard").min.x && r.at("line 1") == line);
        r.click("Stage", 0);
        r.until("both halves", |r| r.sees("Staged, for the next commit") && r.sees("Not staged"));
        assert_eq!(r.repo.sh("git diff --cached -U0 | grep '^[-+][^-+]'"), "-3\n+three");
        r.hover("last");
        r.click("Discard", 0);
        r.until("it is gone", |r| !r.sees("Not staged") && !r.has("last"));
        assert_eq!(r.repo.sh("git diff; sed -n 33p a.txt"), "33");
        r.click("Undo", 0);
        r.until("it is back", |r| r.has("last"));
        assert_eq!(r.repo.sh("sed -n 33p a.txt"), "last");
        r.hover("three");
        r.click("Unstage", 0);
        r.until("nothing is staged", |r| !r.sees("Staged, for the next commit"));
        assert_eq!(r.repo.sh("git diff --cached"), "");
        // On the file's heading: the same for all of it.
        let name = r.words.iter().filter(|w| w.0 == "a.txt").map(|w| w.1).max_by(|a, b| a.min.x.total_cmp(&b.min.x)).unwrap();
        for _ in 0..12 {
            r.frame(vec![egui::Event::PointerMoved(name.center())], Default::default());
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(r.at("Stage file").max.x < r.at("Discard file").min.x && r.at("Discard file").max.x < r.at("Read").min.x && !r.has("Stage"));
    }

    #[test]
    fn the_keys_go_from_change_to_change_and_show_what_can_be_done() {
        let mut r = Rig::new("ui-steps", "seq 1 40 > a.txt; git commit -qam long; sed -i 's/^3$/three/; s/^33$/last/' a.txt; echo new > b.txt");
        r.sb.toggle_review();
        r.until("the diff", |r| r.has("three"));
        r.settle();
        for (want, n) in [(Some(0), 1), (Some(1), 1), (None, 1), (Some(1), -1)] {
            r.sb.step_review(n);
            r.settle();
            std::thread::sleep(std::time::Duration::from_millis(120));
            r.settle();
            let hunks: Vec<usize> = r.sb.review.hunks_of("a.txt");
            assert_eq!(r.sb.review.reached().map(|(f, i)| (f, i.and_then(|i| hunks.iter().position(|h| *h == i)))), Some((if want.is_some() { "a.txt" } else { "b.txt" }.to_string(), want)));
            assert_eq!((r.words.iter().filter(|w| w.0 == "Stage").count(), r.has("Stage file")), if want.is_some() { (1, false) } else { (0, true) });
        }
    }

    #[test]
    fn a_key_reaches_the_commit_message_from_anywhere() {
        let mut r = Rig::new("ui-key", "echo 11 >> a.txt");
        r.sb.open = false;
        r.settle();
        assert!(!r.sb.commit_opening());
        r.sb.write_commit();
        assert!(r.sb.commit_opening(), "the words after it would be the shell's");
        r.until("the field", |r| r.sb.typing());
        assert!(!r.sb.commit_opening() && r.sb.reviewing());
        r.text("One more");
        r.key(egui::Key::Enter, egui::Modifiers::CTRL);
        r.until("the commit", |r| r.sees("Undo"));
        assert_eq!(r.repo.sh("git log --format=%s -1"), "One more");
        // With nothing to commit there is no field, and the keys stay the shell's.
        r.until("the clean project", |r| r.sees("Nothing to review") || r.sees("Everything is committed"));
        r.sb.write_commit();
        r.settle();
        assert!(!r.sb.typing() && !r.sb.commit_opening());
    }

    #[test]
    fn a_narrow_review_begins_with_the_list_of_its_files() {
        let mut r = Rig::new("ui-top", "seq 200 > long.txt; mkdir src; echo b > src/b.rs; echo 11 >> a.txt");
        r.wide = 700.0;
        r.sb.toggle_review();
        r.until("the diffs", |r| r.sees("3 files changed") && r.has("11"));
        r.settle();
        // Their names over the first file's heading, in the order of the diffs.
        let y = |t: &str, k: usize| r.words.iter().filter(|w| w.0 == t).map(|w| w.1.min.y).nth(k);
        let head = y("Read", 0).unwrap();
        assert!(y("a.txt", 0) < y("b.rs", 0) && y("long.txt", 0) < Some(head), "{:?}", r.words);
        // (The last one that is long enough to come to the top.)
        r.click("long.txt", 0);
        r.until("it is at the top", |r| r.sb.review.at.as_deref() == Some("long.txt"));
    }

    #[test]
    fn a_file_is_with_the_first_agent_that_edited_it_or_with_the_one_asked_for() {
        let c = |rel: &str, kind| Change { rel: rel.into(), from: None, kind, staged: rel == "s", unstaged: true, adds: Some(2), dels: Some(0), mtime: None };
        let a = |pgid, files: &[&str]| Author { pgid, tool: "claude", name: format!("agent {pgid}"), color: Color32::RED, files: files.iter().map(|f| f.to_string()).collect() };
        let authors = [a(1, &["x/a"]), a(2, &["x/a", "b"])];
        let files = [c("x/a", ChangeKind::Modified), c("b", ChangeKind::Untracked), c("s", ChangeKind::Modified)];
        let mut l = List { root: Path::new("/"), base: PathBuf::new(), files: files.iter().map(|c| (Cow::Borrowed(c), false)).collect(), authors: &authors, only: None, halves: true, few: None, cut: false };
        assert_eq!(l.by_author(), [(0, vec![0]), (1, vec![1]), (2, vec![2])]);
        l.only = Some(Some(2));
        assert_eq!(l.by_author(), [(0, vec![0]), (1, vec![0, 1]), (2, vec![2])]);
        // What is said beside a name, and its lines.
        assert_eq!((about(&files[0], &[&authors[1]], true), about(&files[1], &[], true), about(&files[2], &[], true)), ("x · also agent 2".into(), "new".into(), "partly staged".into()));
        assert_eq!((lines_words(Some(2), Some(0)), lines_words(Some(12), Some(3)), lines_words(None, None)), ("+2".into(), "+12 −3".into(), String::new()));
    }

    #[test]
    fn remarks_on_lines_go_to_the_agent_that_wrote_them() {
        let mut r = Rig::new("ui-tell", "sed -i 's/^3$/three/' a.txt; echo new > b.txt");
        r.agent("Another task", &["b.txt"]);
        r.agent("Fix the login", &["a.txt"]);
        r.settle();
        r.click("a.txt", 0);
        r.until("the diff", |r| r.sees("three"));
        assert!(!r.sees("Send to"), "there is nothing to send yet");
        // Dragging over the changed line selects it.
        let at = r.words.iter().find(|w| w.0.contains("three")).unwrap().1;
        for (i, pos) in [at.left_center(), at.right_center() + vec2(30.0, 0.0)].into_iter().enumerate() {
            r.frame(vec![egui::Event::PointerMoved(pos)], Default::default());
            r.frame(vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: i == 0, modifiers: Default::default() }], Default::default());
        }
        r.settle();
        assert_eq!(r.sb.review_selection().as_deref(), Some("three"));
        assert!(!r.sb.typing(), "selecting takes the keyboard from the shell");
        r.click("Write a remark", 0);
        r.until("the field", |r| r.sees("What should be different here?"));
        assert!(r.sb.typing(), "the keys would reach the shell");
        r.text("why not four?");
        r.key(egui::Key::Enter, Default::default());
        r.until("it is kept", |r| r.sees("1 remark") && r.sees("Send to Fix the login"));
        assert!(!r.sb.typing() && r.acts.iter().all(|a| !matches!(a, UiAction::Tell(..))), "it was sent before the user said so");
        // The file changes above it: the remark stays with its line.
        r.repo.sh("sed -i '1i zero' a.txt");
        r.until("the new diff", |r| r.sees("zero"));
        assert!(r.sees("why not four?") && !r.sees("On lines that changed since"));
        r.click("Send to Fix the login", 0);
        let told = r.acts.iter().find_map(|a| if let UiAction::Tell(p, t, false) = a { Some((*p, t.clone())) } else { None }).expect("nothing was sent");
        assert!(told.0 == 11 && told.1.contains("a.txt, line 4") && told.1.contains("three") && told.1.contains("why not four?"), "{told:?}");
        // Not sent: it stays. Sent: it goes.
        r.sb.told(false)(Err("It is busy.".into()));
        r.settle();
        assert!(r.sees("It is busy.") && r.sees("why not four?"));
        r.click("Send to Fix the login", 0);
        r.sb.told(false)(Ok("Sent.".into()));
        r.settle();
        assert!(r.sees("Sent.") && !r.sees("why not four?") && !r.sees("1 remark"));
    }

    #[test]
    fn the_plus_beside_a_line_opens_a_remark_on_it() {
        let mut r = Rig::new("ui-plus", "sed -i 's/^3$/three/' a.txt");
        r.sb.toggle_review();
        r.until("the diff", |r| r.sees("three"));
        let at = r.words.iter().find(|w| w.0 == "three").unwrap().1;
        // The pointer rests on the line, then goes to its left edge, as a hand does.
        let left = r.words.iter().filter(|w| (w.1.center().y - at.center().y).abs() < 6.0 && w.1.min.x > 300.0).map(|w| w.1.min.x).fold(f32::INFINITY, f32::min);
        for x in [at.center().x, left - 12.0] {
            for _ in 0..5 {
                r.frame(vec![egui::Event::PointerMoved(pos2(x, at.center().y))], Default::default());
            }
        }
        r.click_at(pos2(left - 12.0, at.center().y));
        assert!(r.sees("What should be different here?") && r.sb.typing(), "{:?}", r.words);
    }

    #[test]
    fn review_looks_at_another_project_while_the_pane_stays() {
        let mut r = Rig::new("ui-pin", "sed -i 's/^3$/three/' a.txt; git worktree add -q -b wip ../wip; echo other >> ../wip/a.txt");
        let (here, there) = (r.repo.root(), r.repo.0.join("wip"));
        r.sb.toggle_review();
        r.until("the diff", |r| r.sees("three"));
        r.sb.pin_review(there.clone());
        r.until("the other project", |r| r.sees("other") && !r.sees("three"));
        // The pane is where it was, which is said twice a second.
        r.sb.follow(Some(here.clone()));
        r.settle();
        assert!(r.sees("other") && r.sb.pin.is_some());
        // Closing Review ends it.
        r.sb.toggle_review();
        r.settle();
        r.sb.toggle_review();
        r.until("the pane's own", |r| r.sees("three"));
        // So does going to a pane of another project, and one of the pane's own needs no pin.
        r.sb.pin_review(there.clone());
        r.sb.follow(Some(there));
        assert!(r.sb.pin.is_none());
        r.sb.follow(Some(here.clone()));
        r.sb.pin_review(here);
        assert!(r.sb.pin.is_none());
        r.until("the pane's again", |r| r.sees("three"));
    }

    #[test]
    fn a_remark_being_written_stays_with_its_line_and_keeps_the_keyboard() {
        let mut r = Rig::new("ui-draft", "seq 1 300 > a.txt; git commit -qam long; sed -i 's/^3$/three/; s/^[12].*5$/&x/' a.txt");
        r.agent("Fix the login", &["a.txt"]);
        r.sb.toggle_review();
        r.until("the diff", |r| r.sees("three"));
        assert!(r.sb.remark_demo("a.txt", 0, "why not four?", true));
        r.settle();
        assert!(r.sb.typing());
        // Scrolled out of view, its field still has the keyboard: the next word isn't the agent's.
        for _ in 0..3 {
            r.frame(vec![egui::Event::PointerMoved(pos2(700.0, 500.0)), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -900.0), modifiers: Default::default() }], Default::default());
        }
        r.settle();
        assert!(!r.sees("why not four?") && r.sb.typing());
        // Its agent goes on above it.
        r.repo.sh("sed -i '1i zero' a.txt");
        for _ in 0..3 {
            r.frame(vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, 1500.0), modifiers: Default::default() }], Default::default());
        }
        r.until("the new diff", |r| r.sees("zero"));
        r.settle();
        r.key(egui::Key::Enter, Default::default());
        r.settle();
        r.click("Send to Fix the login", 0);
        let told = r.acts.iter().find_map(|a| if let UiAction::Tell(_, t, false) = a { Some(t.clone()) } else { None }).expect("nothing was sent");
        assert!(told.contains("line 4") && told.contains("three") && told.contains("why not four?"), "{told}");
    }

    #[test]
    fn escape_drops_a_remark_with_nothing_in_it_and_keeps_one_with_words() {
        let mut r = Rig::new("ui-esc", "sed -i 's/^3$/three/' a.txt");
        r.sb.toggle_review();
        r.until("the diff", |r| r.sees("three"));
        for (text, kept) in [("", false), ("why three?", true)] {
            assert!(r.sb.remark_demo("a.txt", 0, text, true));
            r.settle();
            assert!(r.sb.typing());
            r.key(egui::Key::Escape, Default::default());
            r.settle();
            assert_eq!((r.sb.typing(), r.sees("Add remark")), (false, kept), "{text}");
        }
    }

    #[test]
    fn a_filter_whose_agent_is_gone_does_not_change_what_a_commit_takes() {
        let mut r = Rig::new("ui-stale", "echo 11 >> a.txt; echo b > b.txt; git add a.txt");
        r.wide = 800.0;
        r.agent("Fix the login", &["b.txt"]);
        let pgid = r.agents[0].id();
        r.sb.show_changes_of(pgid);
        r.until("its files", |r| r.sees("Fix the login: 1 file"));
        // It ended, and nobody else edited anything.
        r.sb.usage_ui.demo = Some(Default::default());
        r.settle();
        assert!(r.sees("1 file staged") && !r.sees("No agent"), "{:?}", r.words.iter().map(|w| &w.0).collect::<Vec<_>>());
    }

    #[test]
    fn review_opens_on_the_panes_project_wherever_files_was_looking() {
        let mut r = Rig::new("ui-back", "echo 11 >> a.txt; git worktree add -q -b wip ../wip; echo other >> ../wip/a.txt");
        let (here, there) = (r.repo.root(), r.repo.0.join("wip"));
        r.agent("Fix the login", &["a.txt"]);
        r.sb.watching = Some(there.clone());
        r.sb.send_watch();
        r.until("the other folder", |r| r.sb.snapshot().is_some_and(|s| s.dir == there));
        let pgid = r.agents[0].id();
        r.sb.back_to(Some(here));
        r.sb.show_changes_of(pgid);
        r.until("its changes", |r| r.sees("11"));
        r.settle();
        assert_eq!(r.sb.source.only, Some(Some(pgid)));
    }

    #[test]
    fn a_new_task_goes_where_the_pane_is_wherever_files_was_looking() {
        let mut r = Rig::new("ui-task", "git worktree add -q -b wip ../wip; echo other >> ../wip/a.txt");
        let (here, there) = (r.repo.root(), r.repo.0.join("wip"));
        r.sb.reveal(&there.join("a.txt"));
        r.sb.want_trees = true;
        r.until("the other project's branches", |r| r.sb.repo().is_some_and(|b| b.root == there));
        // (What New task does before its dialog opens.)
        r.sb.back_to(Some(here.clone()));
        r.until("those of the pane's", |r| r.sb.repo().is_some_and(|b| b.root == here));
        assert!(r.sb.watching.as_ref() == Some(&here) && r.sb.pin.is_none());
    }

    #[test]
    fn remarks_that_were_sent_leave_the_comment_being_written() {
        let mut r = Rig::new("ui-told", "sed -i 's/^3$/three/' a.txt");
        r.sb.view.comment = "half a thou".into();
        r.sb.told(false)(Ok("Sent.".into()));
        r.settle();
        assert_eq!(r.sb.view.comment, "half a thou");
        r.sb.told(true)(Ok("Sent.".into()));
        r.settle();
        assert_eq!(r.sb.view.comment, "");
    }

    #[test]
    fn long_new_files_are_kept_by_their_beginning() {
        let mut r = Rig::new("ui-long", "seq 60000 | sed 's/^/row /' > data.csv");
        r.sb.toggle_review();
        r.until("how long it is", |r| r.sees("60000 lines, folded"));
        r.click("60000 lines, folded", 0);
        r.until("its beginning", |r| r.sees("A long new file: its first 5000 lines here."));
        assert!(r.sees("+60000") && r.sees("row 1"), "{:?}", r.words.iter().map(|w| &w.0).take(60).collect::<Vec<_>>());
    }

    #[test]
    fn remarks_wait_in_their_own_project() {
        let mut r = Rig::new("ui-two", "sed -i 's/^3$/three/' a.txt; git worktree add -q -b wip ../wip; echo other >> ../wip/a.txt");
        r.sb.toggle_review();
        r.until("the diff", |r| r.sees("three"));
        assert!(r.sb.remark_demo("a.txt", 0, "why three?", false));
        r.until("the remark", |r| r.sees("why three?"));
        // The pane with the focus is in another worktree now.
        let (here, there) = (r.repo.root(), r.repo.0.join("wip"));
        r.sb.follow(Some(there));
        r.until("the other project", |r| r.sees("other"));
        assert!(!r.sees("why three?") && !r.sees("1 remark"));
        r.sb.follow(Some(here));
        r.until("the first one again", |r| r.sees("three") && r.sees("why three?"));
        // What git touches without changing anything leaves the selection alone.
        let at = r.words.iter().find(|w| w.0 == "three").unwrap().1;
        for (i, pos) in [at.left_center(), at.right_center() + vec2(30.0, 0.0)].into_iter().enumerate() {
            r.frame(vec![egui::Event::PointerMoved(pos)], Default::default());
            r.frame(vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: i == 0, modifiers: Default::default() }], Default::default());
        }
        r.repo.sh("touch .git/index");
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(15));
            r.frame(vec![], Default::default());
        }
        assert_eq!(r.sb.review_selection().as_deref(), Some("three"));
    }

    #[test]
    fn review_puts_each_agents_files_together_and_folds_what_was_read() {
        let mut r = Rig::new("ui-review", "echo 11 >> a.txt; echo login > login.rs; echo cart > cart.rs");
        r.agent("Build the cart", &["cart.rs"]);
        r.agent("Fix the login", &["login.rs", "a.txt"]);
        r.settle();
        r.sb.toggle_review();
        r.until("every change", |r| r.sees("login") && r.sees("cart") && r.sees("11"));
        // By agent, not by name.
        let y = |r: &Rig, t: &str| r.words.iter().filter(|w| w.0 == t).map(|w| w.1).max_by(|a, b| a.min.x.total_cmp(&b.min.x)).unwrap().min.y;
        assert!(y(&r, "cart.rs") < y(&r, "a.txt") && y(&r, "a.txt") < y(&r, "login.rs"), "{:?}", r.words);
        r.click("Read", 0);
        r.until("it folds", |r| r.sees("3 files changed, 1 read") && !r.words.iter().any(|w| w.0 == "cart"));
        // An agent goes on with it: there is something to read again.
        r.repo.sh("echo more >> cart.rs");
        r.until("it is back", |r| r.sees("changed since you read it") && r.words.iter().any(|w| w.0 == "more"));
        assert!(r.has("3 files changed"));
    }

    /// What an agent committed is read as what it didn't: all of the branch, or one commit, with nothing to stage there.
    #[test]
    fn what_was_committed_is_read_too() {
        let mut r = Rig::new("ui-range", "git switch -q -c wip; sed -i 's/^3$/three/' a.txt; git commit -qam 'Three in words'; echo b > b.txt; git add b.txt; git commit -qm 'A second file'");
        r.agent("Fix the login", &["a.txt"]);
        r.sb.toggle_review();
        r.until("the way to the commits", |r| r.sees("wip has 2 commits that main hasn't."));
        r.click("Read the branch's 2 commits", 0);
        let has = |r: &Rig, t: &str| r.words.iter().any(|w| w.0 == t);
        r.until("all of the branch", |r| r.sees("This branch · 2 commits") && has(r, "three") && has(r, "b.txt"));
        r.repo.sh("echo unsaid >> b.txt");
        r.until("what isn't committed too", |r| has(r, "unsaid"));
        assert!(!r.sees("Stage") && !r.sees("Discard") && !r.sees("What changed, and why") && !has(&r, "Commit"));
        // A remark says which branch it is about.
        assert!(r.sb.remark_demo("a.txt", 0, "why three?", false));
        r.click("Send to Fix the login", 0);
        let told = r.acts.iter().find_map(|a| if let UiAction::Tell(_, t, false) = a { Some(t.clone()) } else { None }).expect("nothing was sent");
        assert!(told.starts_with("A remark on the branch wip:\n\nAbout a.txt, line 3:"), "{told}");
        // One of its commits, from the list; and back to what isn't committed.
        r.click("Recent commits", 0);
        r.click("Three in words", 0);
        r.until("the commit", |r| r.sees(" · Three in words") && has(r, "three") && !has(r, "b.txt"));
        assert!(!r.sees("why three?") && !r.sees("Stage"));
        let pill = r.words.iter().find(|w| w.0.contains(" · Three in words")).unwrap().1.center();
        r.click_at(pill);
        r.click("Not committed · 1 file", 0);
        r.until("what isn't committed", |r| has(r, "unsaid") && r.sees("1 file changed") && !has(r, "three"));
    }

    #[test]
    fn cleaning_up_takes_what_is_finished_with_and_nothing_else() {
        let mut r = Rig::new("ui-clean", "git worktree add -q -b done ../done && git worktree add -q -b wip ../wip && cd ../wip && echo w > w.txt && git add . && git commit -qm wip && echo more > more.txt && cd ../repo && git branch old && touch -d '3 days ago' .git/worktrees/done/index .git/worktrees/done/logs/HEAD && git worktree add -q -b own ../own && cd ../own && echo o > o.txt && git add . && git commit -qm own && touch -d '3 days ago' ../repo/.git/worktrees/own/index ../repo/.git/worktrees/own/logs/HEAD");
        r.click("Branches · 3 worktrees", 0);
        r.click("Clean up…", 0);
        r.until("the list", |r| r.sees("Finished with") && r.sees("Safe to remove") && r.sees("Look first") && r.words.iter().any(|w| w.0.starts_with("Remove 1 worktree and 1 branch")));
        let button = r.words.iter().find(|w| w.0.starts_with("Remove 1 worktree")).unwrap().0.clone();
        r.click(&button, 0);
        r.until("they are gone", |r| r.sees("Undo"));
        assert!(!r.repo.0.join("done").exists() && r.repo.0.join("wip/more.txt").exists());
        assert_eq!(r.repo.sh("git branch --format='%(refname:short)'"), "main\nown\nwip");
        assert!(r.repo.0.join("own/o.txt").exists(), "one with commits of its own was ticked");
        r.click("Undo", 0);
        r.until("they are back", |r| r.repo.0.join("done/a.txt").exists());
        assert_eq!(r.repo.sh("git branch --format='%(refname:short)'"), "done\nmain\nold\nown\nwip");
    }

    #[test]
    fn a_worktree_asks_before_it_goes() {
        let mut r = Rig::new("ui-remove", "git worktree add -q -b wip ../wip && echo w > ../wip/w.txt");
        r.sb.show_branches(false, Some(r.repo.0.join("wip")));
        r.until("the question", |r| r.sees("1 new file not committed: it goes to git stash"));
        assert!(!r.acts.iter().any(|a| matches!(a, UiAction::Finish(_))));
        r.click("Cancel", 0);
        assert!(!r.sees("to git stash") && r.repo.0.join("wip/w.txt").exists());
    }
}
