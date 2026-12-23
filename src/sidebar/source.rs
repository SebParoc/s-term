//! Source control: what changed in the focused pane's project and which agent changed it, the commit box, push and pull,
//! and the last commits. Its other page, the branches and worktrees, is `branches.rs`. Git runs on a thread for each
//! click (`changes.rs`), and the notice under the page says what came of it.

use super::parts::{button, switch, tool, Pic, Tone};
use super::*;
use crate::changes::{self, Which};
use crate::icons::Icon;
use crate::worktrees::plural;

#[derive(Default)]
pub(super) struct Source {
    /// Shows the branches instead of the changes.
    pub(super) branches: bool,
    pub(super) b: super::branches::Branches,
    /// The commit message being written, for each project.
    drafts: HashMap<PathBuf, String>,
    /// Only the files of this agent (its process group), or with None those of no agent.
    pub(super) only: Option<Option<u32>>,
}

impl Sidebar {
    /// Opens Review on the changes of this agent (its process group).
    pub fn show_changes_of(&mut self, pgid: u32) {
        self.source.only = Some(Some(pgid));
        self.show_review(None);
    }
}

/// An agent that changed files which aren't committed yet.
pub(super) struct Author {
    pub(super) pgid: u32,
    pub(super) name: String,
    pub(super) color: Color32,
    /// From the project's folder.
    pub(super) files: HashSet<String>,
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
            (!files.is_empty()).then(|| Author { pgid: a.pgid, name, color: crate::theme::agent_ink(theme, a.hue.unwrap_or(0)), files })
        };
        self.agents.iter().filter_map(of).collect()
    }

    /// Source control, in the panel under its heading.
    pub(super) fn source(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, actions: &mut Vec<UiAction>) {
        self.header(ui, theme, snap);
        ui.add_space(8.0);
        let Some(g) = &snap.git else {
            ui.add_space(4.0);
            ui.label(RichText::new("Not a git repository.\nThe Files tab still works.").color(theme.muted));
            return;
        };
        let count = |what: &str, n: usize| if n > 0 { format!("{what}  {n}") } else { what.to_string() };
        let trees = if g.worktrees > 0 { format!("Branches · {}", plural(g.worktrees as u32, "worktree")) } else { "Branches".into() };
        let labels = [count("Changes", g.changes.len()), trees];
        let tips = ["What changed since the last commit", "The branches, and the worktrees that let agents work on several at once"];
        if let Some(i) = switch(ui, theme, &[(&labels[0], tips[0]), (&labels[1], tips[1])], usize::from(self.source.branches)) {
            self.source.branches = i == 1;
            self.source.b = Default::default();
        }
        ui.add_space(8.0);
        // The notice's place, under everything.
        let all = ui.available_rect_before_wrap();
        let notice_h = self.notice_height(ui, all.width());
        let area = Rect::from_min_max(all.min, pos2(all.max.x, all.max.y - notice_h));
        let mut page = ui.new_child(egui::UiBuilder::new().max_rect(area));
        if self.source.branches {
            self.branches_page(&mut page, theme, snap, actions);
        } else {
            egui::ScrollArea::vertical().auto_shrink(false).show(&mut page, |ui| self.changes_page(ui, theme, snap, g, actions));
        }
        ui.allocate_rect(all, Sense::hover());
        if notice_h > 0.0 {
            self.notice(ui, theme, Rect::from_min_max(pos2(all.min.x, all.max.y - notice_h + 6.0), all.max));
        }
    }

    /// Project card: folder icon, name, branch chip, path.
    fn header(&self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot) {
        let name = snap.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        let home = std::env::var("HOME").unwrap_or_default();
        let mut shown = snap.dir.to_string_lossy().into_owned();
        if !home.is_empty() && shown.starts_with(&home) {
            shown = format!("~{}", &shown[home.len()..]);
        }
        crate::usage_ui::card(ui, theme, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                ui.painter().rect_filled(r, 8.0, theme.header_focused);
                crate::icons::draw(ui.painter(), crate::icons::Icon::Folder, crate::icons::center_rect(r.center(), 16.0), theme.accent);
                ui.vertical(|ui| {
                    ui.label(RichText::new(name).size(14.0).strong().color(theme.text));
                    ui.label(RichText::new(shown).monospace().size(10.5).color(theme.muted));
                });
            });
            if let Some(g) = &snap.git {
                ui.add_space(6.0);
                Self::branch_line(ui, theme, g);
            }
        });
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

    pub(super) fn section(ui: &mut egui::Ui, theme: &Theme, text: &str) {
        ui.add_space(8.0);
        ui.label(RichText::new(text).monospace().size(10.5).color(theme.muted));
        ui.add_space(2.0);
    }

    fn changes_page(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, g: &GitInfo, actions: &mut Vec<UiAction>) {
        let authors = self.authors(theme, snap);
        let who = self.author_chips(ui, theme, g, &authors);
        let shown = self.shown_changes(g, &authors);
        if g.changes.is_empty() {
            ui.add_space(8.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("✓ Working tree clean").color(c32(theme.palette[2]))));
            ui.add_space(8.0);
        } else {
            let (adds, dels) = shown.iter().fold((0, 0), |s, c| (s.0 + c.adds.unwrap_or(0), s.1 + c.dels.unwrap_or(0)));
            if button(ui, theme, &format!("Review {}   +{adds} −{dels}", plural(shown.len() as u32, "file")), "Every change in one scroll, beside the panes (Ctrl+Shift+D)", Tone::Main, true) {
                self.show_review(None);
            }
            ui.add_space(8.0);
            let name = who.map(|w| w.and_then(|pgid| authors.iter().find(|a| a.pgid == pgid)).map_or("The others", |a| a.name.as_str()));
            self.commit_box(ui, theme, snap, g, &shown, name, 2);
        }
        if g.remote {
            self.sync_row(ui, theme, snap, g);
        }
        ui.add_space(4.0);
        self.change_list(ui, theme, snap, g, &shown, &authors, actions);
        if !g.commits.is_empty() {
            Self::section(ui, theme, "RECENT COMMITS");
            self.commit_list(ui, theme, g, actions);
        }
    }

    /// The changes the chips let through.
    pub(super) fn shown_changes<'a>(&self, g: &'a GitInfo, authors: &[Author]) -> Vec<&'a Change> {
        g.changes.iter().filter(|c| match self.source.only.filter(|_| !authors.is_empty()) {
            None => true,
            Some(None) => !authors.iter().any(|a| a.files.contains(&c.rel)),
            Some(Some(pgid)) => authors.iter().any(|a| a.pgid == pgid && a.files.contains(&c.rel)),
        }).collect()
    }

    /// A row for each changed file, which shows it in Review.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn change_list(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, g: &GitInfo, shown: &[&Change], authors: &[Author], actions: &mut Vec<UiAction>) {
        let mut job = None;
        // (Paths are typed as they are from the pane's folder, whatever project shows.)
        let base = self.cwd.clone().unwrap_or_else(|| snap.dir.clone());
        for &c in shown {
            let resp = self.change_row(ui, theme, c, authors);
            let abs = snap.root.join(&c.rel);
            if resp.clicked() {
                self.show_review(Some(c.rel.clone()));
            }
            if resp.middle_clicked() {
                actions.push(UiAction::Insert(Self::insert_text(&base, &abs)));
            }
            self.drag_source(&resp, &abs);
            job = job.or(self.change_tools(ui, theme, &resp, c));
            resp.context_menu(|ui| {
                let mut item = |ui: &mut egui::Ui, on: bool, label: &str, what: Click| {
                    if on && ui.button(label).clicked() {
                        job = Some((c.rel.clone(), what));
                        ui.close_menu();
                    }
                };
                item(ui, c.unstaged, "Stage file  (git add)", Click::Stage(true));
                item(ui, c.staged, "Unstage file", Click::Stage(false));
                item(ui, c.kind == ChangeKind::Untracked, "Move to the trash", Click::Trash);
                item(ui, c.can_discard(), "Throw away its changes", Click::Discard);
                ui.separator();
                Self::path_menu(ui, &base, None, &abs, false, actions);
            });
        }
        if let Some((rel, what)) = job {
            self.change_file(snap, &rel, what);
        }
        if g.truncated {
            ui.label(RichText::new(format!("… showing first {MAX_CHANGES}")).color(theme.muted));
        }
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

    /// Whose changes to show, when agents in this project have some: all, one agent's, or those no agent made. Two agents
    /// in one folder can be looked at, and committed, one at a time.
    pub(super) fn author_chips(&mut self, ui: &mut egui::Ui, theme: &Theme, g: &GitInfo, authors: &[Author]) -> Option<Option<u32>> {
        let others = g.changes.iter().filter(|c| !authors.iter().any(|a| a.files.contains(&c.rel))).count();
        // (An agent that ended, or whose files were all committed, isn't filtered by any more.)
        self.source.only = self.source.only.filter(|w| match w {
            Some(pgid) => authors.iter().any(|a| a.pgid == *pgid),
            None => others > 0 && !authors.is_empty(),
        });
        if authors.is_empty() {
            return None;
        }
        let mut all = vec![(None, "All".to_string(), None, g.changes.len(), "Every change in this project".to_string())];
        all.extend(authors.iter().map(|a| (Some(Some(a.pgid)), a.name.clone(), Some(a.color), a.files.len(), format!("Only the files {} edited", a.name))));
        if others > 0 {
            all.push((Some(None), "Others".into(), None, others, "Files no agent in a pane edited, as far as S-term can tell: yours, or made by a command".into()));
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (who, name, color, n, tip) in all {
                let font = FontId::proportional(12.0);
                let on = self.source.only == who;
                let ink = if on { theme.ink.primary } else { theme.ink.secondary };
                let name = s_style::chrome::elide_title(ui.painter(), &name, &font, 130.0);
                let g = ui.painter().layout_no_wrap(format!("{name}  {n}"), font, ink);
                let dot = if color.is_some() { 12.0 } else { 0.0 };
                let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + dot + 18.0, 24.0), CLICK);
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, &name));
                let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() || on, 0.1);
                ui.painter().rect_filled(r, 12.0, lerp_color(theme.header.gamma_multiply(0.6), theme.header_focused, hover));
                if let Some(c) = color {
                    ui.painter().circle_filled(pos2(r.min.x + 12.0, r.center().y), 3.5, c);
                }
                ui.painter().galley(pos2(r.min.x + 9.0 + dot, r.center().y - g.size().y / 2.0), g, ink);
                if resp.on_hover_text(tip).clicked() {
                    self.source.only = who;
                }
            }
        });
        ui.add_space(8.0);
        self.source.only
    }

    /// The message (`rows` lines high at first), what the commit takes, and Commit. Ctrl+Enter commits too.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn commit_box(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, g: &GitInfo, shown: &[&Change], who: Option<&str>, rows: usize) {
        let staged = g.changes.iter().filter(|c| c.staged).count();
        let files = |n: usize| plural(n as u32, "file");
        let (which, what, tip) = match who {
            Some(name) => (Which::Only(shown.iter().flat_map(|c| c.paths()).collect()), format!("{name}: {}", files(shown.len())), "Commits the files listed below and leaves the others as they are"),
            None if staged > 0 => (Which::Staged, format!("{} staged", files(staged)), "Commits what is staged (the green dots), and nothing else"),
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
        let draft = self.source.drafts.entry(snap.root.clone()).or_default();
        let focused = ui.memory(|m| m.has_focus(id));
        let mut go = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter));
        let stroke = egui::Stroke::new(1.0_f32, if focused { theme.accent } else { theme.border });
        egui::Frame::none().fill(theme.bar).stroke(stroke).rounding(8.0).inner_margin(egui::Margin::symmetric(10.0, 8.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("s-term-commit-scroll").max_height(150.0).show(ui, |ui| {
                let hint = RichText::new("What changed, and why").color(theme.ink.tertiary);
                ui.add(egui::TextEdit::multiline(draft).id(id).hint_text(hint).frame(false).desired_rows(rows).desired_width(f32::INFINITY).margin(egui::Margin::ZERO).font(FontId::proportional(13.0)));
            });
            ui.add_space(6.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
            let mut right = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
            let ready = !draft.trim().is_empty() && !busy && !clash;
            let why = if clash { "Resolve the conflicts first" } else if draft.trim().is_empty() { "Write a message first" } else { "Ctrl+Enter" };
            go &= ready;
            go |= button(&mut right, theme, "Commit", why, Tone::Main, ready);
            let font = FontId::proportional(12.0);
            let left = Rect::from_min_max(r.min, pos2(right.min_rect().min.x - 8.0, r.max.y));
            let text = s_style::chrome::elide_title(ui.painter(), &what, &font, left.width());
            ui.painter().text(left.left_center(), Align2::LEFT_CENTER, text, font, theme.ink.secondary);
            ui.interact(left, id.with("what"), Sense::hover()).on_hover_text(format!("{what}. {tip}"));
        });
        self.typing |= ui.memory(|m| m.has_focus(id));
        if go {
            let message = draft.clone();
            self.change(changes::Job::Commit { root: snap.root.clone(), message, which });
        }
        ui.add_space(6.0);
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
        let font = FontId::proportional(12.0);
        let room = right.min_rect().min.x - r.min.x - 10.0;
        ui.painter().text(pos2(r.min.x + 2.0, r.center().y), Align2::LEFT_CENTER, s_style::chrome::elide_title(ui.painter(), &text, &font, room), font, theme.ink.tertiary);
        if let Some(j) = job {
            self.change(j);
        }
    }

    /// A changed file: its kind, name and folder, its lines and its age, and a dot for each agent that edited it.
    pub(super) fn change_row(&self, ui: &mut egui::Ui, theme: &Theme, c: &Change, authors: &[Author]) -> egui::Response {
        // (Neither staged nor not: a file of commits, listed beside them.)
        let open = c.staged || c.unstaged;
        let read = self.review.ranged() != open && self.review.has_read(&c.rel);
        // Names in the interface's face; the badges, counts and ages stay monospace, as figures.
        let font = FontId::proportional(13.0);
        let small = FontId::monospace(11.0);
        let (when, age) = ago(c.mtime);
        let recent = (1.0 - age / RECENT_SECS).clamp(0.0, 1.0);
        let (dir, name) = match c.rel.rsplit_once('/') {
            Some((d, n)) => (format!("{d}/"), n.to_string()),
            None => (String::new(), c.rel.clone()),
        };
        let resp = Self::row(ui, theme, Id::new(("s-term-ch", &c.rel)), self.reviewing() && self.review.at.as_deref() == Some(c.rel.as_str()), |p, r| {
            let kc = c.kind.color(theme);
            let badge = Rect::from_min_size(pos2(r.min.x + 6.0, r.center().y - 8.0), vec2(16.0, 16.0));
            p.rect_filled(badge, 4.0, kc.gamma_multiply(0.18));
            p.text(badge.center(), Align2::CENTER_CENTER, c.kind.badge(), small.clone(), kc);
            if c.staged {
                p.circle_filled(pos2(badge.max.x, badge.min.y + 1.0), 2.5, c32(theme.palette[2]));
            }

            // Right side: +adds −dels and age.
            let mut x = r.max.x - 6.0;
            let rr = p.text(pos2(x, r.center().y), Align2::RIGHT_CENTER, &when, small.clone(), lerp_color(theme.muted, theme.accent, recent));
            x = rr.min.x - 8.0;
            if let Some(d) = c.dels.filter(|&d| d > 0) {
                let rr = p.text(pos2(x, r.center().y), Align2::RIGHT_CENTER, format!("−{d}"), small.clone(), c32(theme.palette[1]));
                x = rr.min.x - 4.0;
            }
            if let Some(a) = c.adds.filter(|&a| a > 0) {
                let rr = p.text(pos2(x, r.center().y), Align2::RIGHT_CENTER, format!("+{a}"), small.clone(), c32(theme.palette[2]));
                x = rr.min.x - 4.0;
            }

            let text_clip = p.with_clip_rect(Rect::from_min_max(r.min, pos2(x - 4.0, r.max.y)));
            let mut x0 = badge.max.x + 8.0;
            for a in authors.iter().filter(|a| a.files.contains(&c.rel)).take(3) {
                p.circle_filled(pos2(x0 + 2.0, r.center().y), 3.0, a.color);
                x0 += 10.0;
            }
            // The name keeps what room there is, cut with "…"; its folder takes what is left, losing its start.
            let room = x - 4.0 - x0;
            let name = s_style::chrome::elide_title(p, &name, &font, room);
            let nr = text_clip.text(pos2(x0, r.center().y), Align2::LEFT_CENTER, name, font.clone(), if read { theme.ink.tertiary } else { theme.text });
            if !dir.is_empty() && x - 4.0 - (nr.max.x + 6.0) > 24.0 {
                let dir = s_style::chrome::elide_title(p, &format!("/{dir}"), &small, x - 4.0 - (nr.max.x + 6.0));
                text_clip.text(pos2(nr.max.x + 6.0, r.center().y), Align2::LEFT_CENTER, dir.strip_prefix('/').unwrap_or(&dir), small.clone(), theme.muted);
            }
            if recent > 0.0 {
                p.circle_filled(pos2(r.min.x + 2.0, r.center().y), 2.5, theme.accent.gamma_multiply(recent));
            }
        });
        let mut tip = format!("{}  ·  {}", c.rel, match (c.staged, c.unstaged) {
            (true, true) => "partly staged",
            (true, false) => "staged",
            (false, true) => "not staged",
            _ => c.kind.word(),
        });
        if let Some(old) = c.from.as_ref().filter(|_| !open) {
            tip += &format!("\nIt was {old}");
        }
        for a in authors.iter().filter(|a| a.files.contains(&c.rel)) {
            tip += &format!("\nEdited by {}", a.name);
        }
        resp.on_hover_text(tip)
    }

    /// What can be done with the file under the pointer, at the end of its row.
    fn change_tools(&self, ui: &mut egui::Ui, theme: &Theme, row: &egui::Response, c: &Change) -> Option<(String, Click)> {
        if !ui.rect_contains_pointer(row.rect) || self.drag.is_some() {
            return None;
        }
        let mut all = vec![];
        if c.unstaged {
            all.push((Pic::I(Icon::Plus), "Stage it for the next commit", Click::Stage(true)));
        }
        if c.staged {
            all.push((Pic::Minus, "Take it out of the next commit", Click::Stage(false)));
        }
        if c.kind == ChangeKind::Untracked {
            all.push((Pic::I(Icon::Trash), "Move it to the trash", Click::Trash));
        } else if c.can_discard() {
            all.push((Pic::I(Icon::Undo), "Throw away its changes", Click::Discard));
        }
        let r = Rect::from_min_max(pos2(row.rect.max.x - 24.0 * all.len() as f32 - 6.0, row.rect.min.y), row.rect.max);
        ui.painter().rect_filled(r, 5.0, theme.header);
        let mut bar = ui.new_child(egui::UiBuilder::new().id_salt(("s-term-ch-tools", &c.rel)).max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
        bar.spacing_mut().item_spacing.x = 0.0;
        let mut out = None;
        for (icon, tip, what) in all {
            if tool(&mut bar, theme, icon, tip, (true, false)).clicked() {
                out = Some((c.rel.clone(), what));
            }
        }
        out
    }

    /// The last commits; a click on one reads it in Review.
    pub(super) fn commit_list(&mut self, ui: &mut egui::Ui, theme: &Theme, g: &GitInfo, actions: &mut Vec<UiAction>) {
        let mut open = None;
        for c in &g.commits {
            let lit = self.reviewing() && self.review.commit() == Some(c.hash.as_str());
            if Self::commit_row(ui, theme, c, lit, actions) {
                open = Some(&c.hash);
            }
        }
        if let Some(hash) = open {
            self.show_commit(hash);
        }
    }

    /// Two-line commit row: avatar, subject, then author · hash · age, with an AI badge. `lit`: it is the one on show.
    /// Returns whether it was clicked.
    fn commit_row(ui: &mut egui::Ui, theme: &Theme, c: &Commit, lit: bool, actions: &mut Vec<UiAction>) -> bool {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), CLICK);
        let hover = ui.ctx().animate_bool_with_time(Id::new(("s-term-commit", &c.hash)), resp.hovered() || lit, 0.1);
        if hover > 0.0 {
            ui.painter().rect_filled(r, 5.0, lerp_color(Color32::TRANSPARENT, theme.header, hover));
        }
        let p = ui.painter().with_clip_rect(r);
        let small = FontId::monospace(11.0);
        let col = author_color(&c.author);

        let ac = pos2(r.min.x + 16.0, r.center().y);
        p.circle_filled(ac, 11.0, col.gamma_multiply(0.25));
        p.circle_stroke(ac, 11.0, egui::Stroke::new(1.0_f32, col.gamma_multiply(0.7)));
        p.text(ac, Align2::CENTER_CENTER, initials(&c.author), FontId::proportional(10.5), col);
        if let Some(agent) = c.agent() {
            // Badge on the avatar's corner (Clawd is wider than tall).
            match agent {
                Agent::Claude => {
                    let bc = ac + vec2(10.0, 8.0);
                    p.rect_filled(Rect::from_center_size(bc, vec2(20.0, 14.0)), 4.0, theme.bar);
                    crate::usage_ui::claude_icon(&p, bc, 4.0);
                }
                Agent::Gemini => {
                    let bc = ac + vec2(8.5, 8.0);
                    p.circle_filled(bc, 6.0, theme.bar);
                    crate::usage_ui::gemini_icon(&p, bc, 5.0);
                }
            }
        }

        let x = r.min.x + 34.0;
        let top = r.min.y + 11.0;
        let bottom = r.min.y + 27.0;
        let wr = p.text(pos2(r.max.x - 6.0, top), Align2::RIGHT_CENTER, short_age(&c.when), small.clone(), theme.muted);
        // The subject is prose: the interface's face, cut with "…" before the age.
        let font = FontId::proportional(13.0);
        let subject = s_style::chrome::elide_title(&p, &c.subject, &font, wr.min.x - 8.0 - x);
        p.with_clip_rect(Rect::from_min_max(r.min, pos2(wr.min.x - 6.0, r.max.y))).text(pos2(x, top), Align2::LEFT_CENTER, subject, font, theme.text);
        let ar = p.text(pos2(x, bottom), Align2::LEFT_CENTER, &c.author, FontId::proportional(11.5), col);
        let mut tail = format!("  {}", c.hash);
        if !c.coauthors.is_empty() {
            let names: Vec<&str> = c.coauthors.iter().map(|a| a.split(" <").next().unwrap_or(a)).collect();
            tail = format!(" + {}{tail}", names.join(", "));
        }
        p.text(pos2(ar.max.x, bottom), Align2::LEFT_CENTER, tail, small, theme.muted);

        let resp = resp.on_hover_ui(|ui| {
            ui.label(RichText::new(&c.subject).strong());
            ui.label(RichText::new(format!("{} <{}>", c.author, c.email)).color(col));
            for a in &c.coauthors {
                ui.label(RichText::new(format!("Co-authored-by: {a}")).color(theme.muted));
            }
            ui.label(RichText::new(format!("{} · {} ({})", c.hash, c.date, c.when)).monospace().color(theme.muted));
            ui.label(RichText::new("Click: read it in Review · middle-click: insert hash · right-click: copy").size(10.5).color(theme.muted));
        });
        if resp.middle_clicked() {
            actions.push(UiAction::Insert(format!("{} ", c.hash)));
        }
        resp.context_menu(|ui| {
            if ui.button("Insert hash into terminal").clicked() {
                actions.push(UiAction::Insert(format!("{} ", c.hash)));
                ui.close_menu();
            }
            if ui.button("Copy hash").clicked() {
                actions.push(UiAction::Copy(c.hash.clone()));
                ui.close_menu();
            }
            if ui.button("Copy author").clicked() {
                actions.push(UiAction::Copy(format!("{} <{}>", c.author, c.email)));
                ui.close_menu();
            }
        });
        resp.clicked()
    }
}

/// What was clicked for a changed file.
#[derive(Clone, Copy)]
pub(super) enum Click {
    Stage(bool),
    Discard,
    Trash,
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
            data.insert(pgid, PaneAgent { tool: "claude", folder: None, conv: None, live: Some(live) });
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
        // Nothing is committed without a message.
        r.click("Commit", 0);
        assert_eq!(r.repo.sh("git log --format=%s"), "first");
        r.click("What changed, and why", 0);
        assert!(r.sb.typing(), "the keys would reach the shell");
        r.text("Two files");
        r.key(egui::Key::Enter, egui::Modifiers::CTRL);
        r.until("the commit", |r| r.sees("Undo"));
        assert_eq!((r.repo.sh("git log --format=%s -1").as_str(), r.repo.sh("git status --short").as_str()), ("Two files", ""));
        r.until("an empty box", |r| r.sees("Working tree clean") && !r.sees("What changed, and why"));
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
        r.click("Build the cart  1", 0);
        assert!(r.sees("cart.rs") && !r.sees("login.rs") && !r.sees("mine.txt"));
        r.click("Others  1", 0);
        assert!(r.sees("mine.txt") && !r.sees("cart.rs"));
        r.click("Fix the login  2", 0);
        r.click("What changed, and why", 0);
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
        r.until("both parts", |r| r.words.iter().filter(|w| w.0 == "Stage").count() == 2);
        r.click("Stage", 0);
        r.until("both halves", |r| r.sees("Staged, for the next commit") && r.sees("Not staged"));
        assert_eq!(r.repo.sh("git diff --cached -U0 | grep '^[-+][^-+]'"), "-3\n+three");
        r.click("Discard", 0);
        r.until("it is gone", |r| !r.sees("Not staged") && r.sees("Unstage"));
        assert_eq!(r.repo.sh("git diff; sed -n 33p a.txt"), "33");
        r.click("Undo", 0);
        r.until("it is back", |r| r.words.iter().any(|w| w.0 == "Discard"));
        assert_eq!(r.repo.sh("sed -n 33p a.txt"), "last");
        r.click("Unstage", 0);
        r.until("nothing is staged", |r| r.words.iter().filter(|w| w.0 == "Stage").count() == 2);
        assert_eq!(r.repo.sh("git diff --cached"), "");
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
        let left = r.words.iter().filter(|w| (w.1.center().y - at.center().y).abs() < 6.0 && w.1.min.x > 270.0).map(|w| w.1.min.x).fold(f32::INFINITY, f32::min);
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
        assert!(r.sees("1 file staged") && !r.sees("The others"), "{:?}", r.words.iter().map(|w| &w.0).collect::<Vec<_>>());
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
        r.until("it folds", |r| r.sees("1 of 3 read") && !r.words.iter().any(|w| w.0 == "cart"));
        // An agent goes on with it: there is something to read again.
        r.repo.sh("echo more >> cart.rs");
        r.until("it is back", |r| r.sees("changed since you read it") && r.words.iter().any(|w| w.0 == "more"));
        assert!(!r.sees("of 3 read"));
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
        r.click("Three in words", 0);
        r.until("the commit", |r| r.sees(" · Three in words") && has(r, "three") && !has(r, "b.txt"));
        assert!(!r.sees("why three?") && !r.sees("Stage"));
        let pill = r.words.iter().find(|w| w.0.contains(" · Three in words")).unwrap().1.center();
        r.click_at(pill);
        r.click("Not committed · 1 file", 0);
        r.until("what isn't committed", |r| has(r, "unsaid") && has(r, "Stage") && !has(r, "three"));
    }

    #[test]
    fn cleaning_up_takes_what_is_finished_with_and_nothing_else() {
        let mut r = Rig::new("ui-clean", "git worktree add -q -b done ../done && git worktree add -q -b wip ../wip && cd ../wip && echo w > w.txt && git add . && git commit -qm wip && echo more > more.txt && cd ../repo && git branch old && touch -d '3 days ago' .git/worktrees/done/index .git/worktrees/done/logs/HEAD && git worktree add -q -b own ../own && cd ../own && echo o > o.txt && git add . && git commit -qm own && touch -d '3 days ago' ../repo/.git/worktrees/own/index ../repo/.git/worktrees/own/logs/HEAD");
        r.click("Branches · 3 worktrees", 0);
        r.click("Clean up…", 0);
        r.until("the list", |r| r.sees("FINISHED WITH") && r.sees("SAFE TO REMOVE") && r.sees("LOOK FIRST") && r.words.iter().any(|w| w.0.starts_with("Remove 1 worktree and 1 branch")));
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
