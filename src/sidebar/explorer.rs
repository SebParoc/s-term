//! The Explorer: the focused pane's project as a tree, the folders added under it, the search over their files, and
//! what can be done to files there (`files.rs` does it, on a thread; a notice under the trees says what came of it, with
//! Undo).

use super::parts::{crumbs, tool, Pic};
use super::*;
use crate::files::{Done, Op, Undo};
use crate::icons::{self, Icon};

const EXTRA_HEAD_H: f32 = 30.0;
/// Smallest height an Explorer pane can be dragged down to.
const PANE_MIN_H: f32 = 60.0;
const INDENT: f32 = 14.0;
const MAX_HITS: usize = 200;
/// A closed folder opens when a drag rests on it this long.
const SPRING: Duration = Duration::from_millis(700);

/// Files on their way somewhere, from the Explorer, Source control or a list of matches.
pub(super) struct Drag {
    pub(super) paths: Vec<PathBuf>,
    /// The compositor has it (`dnd.rs`): it left the window with the button held, and may come back.
    pub(super) out: bool,
    /// While `out`: it is over the window now.
    pub(super) over: bool,
    /// While `out`: it was let go over the window, here.
    pub(super) dropped: Option<egui::Pos2>,
}

/// A name being typed into the tree.
struct Edit {
    what: EditKind,
    text: String,
    focus: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum EditKind {
    Rename(PathBuf),
    NewFile(PathBuf),
    NewFolder(PathBuf),
}

/// What the last operation came to.
struct Notice {
    done: Done,
    since: Instant,
}

impl Explorer {
    /// There is something to say (not only something going on).
    pub(super) fn notice_shows(&self) -> bool {
        self.notice.is_some()
    }
}

/// A file that matches the search, best first.
pub(super) struct Hit {
    path: PathBuf,
    rel: String,
    /// The characters of `rel` that match.
    at: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Explorer {
    /// Picked rows, in the order they were picked, and the one Shift extends from.
    selected: Vec<PathBuf>,
    anchor: Option<PathBuf>,
    edit: Option<Edit>,
    notice: Option<Notice>,
    done: Arc<Mutex<Vec<Done>>>,
    /// Operations going on, and what the last one says it is doing.
    pub(super) busy: usize,
    doing: Arc<Mutex<String>>,
    /// A row to scroll to and light up, since when.
    reveal: Option<(PathBuf, Instant)>,
    lit: Option<(PathBuf, Instant)>,
    /// Where files would go if they were let go now.
    pub(super) drop_dir: Option<PathBuf>,
    /// The folder a drag rests on, since when.
    spring: Option<(PathBuf, Instant)>,
    pub(super) filter_focus: bool,
    /// The panel was opened by the key, for this one search: it goes again with the file that is opened.
    only_search: bool,
    /// Its search is in use, so the files are listed.
    searching: bool,
    /// The matches of `filter`, for that query and those lists of files.
    hits: Vec<Hit>,
    hits_for: Option<(String, Vec<usize>)>,
    /// Which match the arrow keys are at.
    at: usize,
}

/// Done once the trees are drawn.
enum Want {
    /// Opens or folds a folder: in the project's tree, or in an extra folder's.
    Toggle(bool, PathBuf),
    Open(PathBuf),
    Act(UiAction),
    Run(Op),
    Type(EditKind),
    Pin(PathBuf),
    Launcher(PathBuf),
}

/// What a click on an extra folder's header asks for.
#[derive(Default)]
struct FolderHead {
    toggle: bool,
    remove: bool,
    action: Option<UiAction>,
}

/// A row of a tree: a file or folder, a name being typed, or a word in place of a folder's contents.
enum RowOf<'a> {
    Entry(&'a Entry),
    Edit,
    Note(&'static str),
}

impl Sidebar {
    // ------------------------------------------------------------------------------- dragging

    /// The files being dragged over the window, if any.
    pub fn dragging(&self) -> Option<&[PathBuf]> {
        self.drag.as_ref().filter(|d| !d.out || d.over).map(|d| &d.paths[..])
    }

    /// Esc lets go of a drag in the window without dropping it.
    pub fn cancel_drag(&mut self) -> bool {
        self.drag.take_if(|d| !d.out).is_some()
    }

    /// The compositor took the drag over, outside the window.
    pub fn drag_went_out(&mut self) {
        if let Some(d) = &mut self.drag {
            (d.out, d.over) = (true, false);
        }
    }

    /// The drag the compositor has: over the window or not, and where it was dropped in it.
    pub fn drag_over(&mut self, over: bool, dropped: Option<egui::Pos2>) {
        if let Some(d) = self.drag.as_mut().filter(|d| d.out) {
            (d.over, d.dropped) = (over, dropped);
        }
    }

    pub fn drag_ended(&mut self) {
        self.drag.take_if(|d| d.out && d.dropped.is_none());
    }

    /// The folder of the Explorer that files dragged now would go into.
    pub fn drop_dir(&self) -> Option<&Path> {
        self.ex.drop_dir.as_deref()
    }

    /// Copies files from another program into a folder.
    pub fn copy_in(&mut self, paths: Vec<PathBuf>, dir: PathBuf) {
        self.run(Op::Copy(paths, dir));
    }

    /// Makes a row a drag source: dragging it carries `path`, or everything picked when it is among that.
    pub(super) fn drag_source(&mut self, resp: &egui::Response, path: &Path) {
        if resp.drag_started_by(egui::PointerButton::Primary) {
            let picked = &self.ex.selected;
            let paths = if picked.iter().any(|p| p == path) { crate::files::outermost(picked) } else { vec![path.to_path_buf()] };
            self.drag = Some(Drag { paths, out: false, over: false, dropped: None });
        }
    }

    /// Floating chip that follows the pointer while files are dragged, saying where they would go.
    pub(super) fn drag_chip(&self, ctx: &egui::Context, theme: &Theme) {
        let (Some(d), Some(pos)) = (self.drag.as_ref().filter(|d| !d.out), ctx.pointer_latest_pos()) else { return };
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let name = chip_label(&d.paths);
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("s-term-drag-chip")));
        let g = p.layout_no_wrap(name, FontId::proportional(13.0), theme.text);
        let to = self.ex.drop_dir.as_ref().map(|dir| {
            let verb = if ctx.input(|i| i.modifiers.ctrl) { "Copy to" } else { "Move to" };
            p.layout_no_wrap(format!("{verb} {}", file_name(dir)), FontId::proportional(11.5), theme.accent)
        });
        let w = to.as_ref().map_or(0.0, |t| t.size().x).max(g.size().x);
        let h = g.size().y + to.as_ref().map_or(0.0, |t| t.size().y + 1.0);
        let r = Rect::from_min_size(pos + vec2(14.0, 10.0), vec2(w + 36.0, h + 10.0));
        p.rect_filled(r, 7.0, theme.elevated);
        p.rect_stroke(r, 7.0, egui::Stroke::new(1.0_f32, theme.accent.gamma_multiply(0.8)));
        let (icon, ic) = file_icon(&d.paths[0], d.paths[0].is_dir(), false, theme);
        icons::draw(&p, icon, icons::center_rect(pos2(r.min.x + 14.0, r.min.y + 5.0 + g.size().y / 2.0), 14.0), ic);
        let y = r.min.y + 5.0;
        let below = y + g.size().y + 1.0;
        p.galley(pos2(r.min.x + 27.0, y), g, theme.text);
        if let Some(t) = to {
            p.galley(pos2(r.min.x + 27.0, below), t, theme.accent);
        }
    }

    /// A drag that was let go this frame: into a folder of the Explorer, or (`UiAction::Drop`) wherever else it was.
    pub(super) fn settle_drag(&mut self, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
        let (down, latest, copy) = ctx.input(|i| (i.pointer.any_down(), i.pointer.latest_pos(), i.modifiers.ctrl));
        let Some(d) = &self.drag else { return };
        let pos = match (d.out, d.dropped) {
            (true, None) => return,
            (true, at) => at,
            (false, _) if down => return,
            (false, _) => latest,
        };
        let paths = self.drag.take().map(|d| d.paths).unwrap_or_default();
        self.ex.spring = None;
        match (self.ex.drop_dir.take(), pos) {
            (Some(dir), _) => self.run(if copy { Op::Copy(paths, dir) } else { Op::Move(paths, dir) }),
            (None, Some(pos)) => actions.push(UiAction::Drop(paths, pos)),
            _ => {}
        }
    }

    // ----------------------------------------------------------------------------- operations

    pub(super) fn run(&mut self, op: Op) {
        let what = match &op {
            Op::Undo(Undo::Trees(_) | Undo::Change(_)) => "Undoing…",
            _ => "Working on the files…",
        };
        self.work(what, move |_| crate::files::run(op));
    }

    /// Does something the user asked for on a thread of its own, one after the other (git locks its index, so two at once
    /// would fail). `job` can tell how far it is; what comes of it is shown in the notice.
    pub(super) fn work(&mut self, what: &str, job: impl FnOnce(&dyn Fn(String)) -> Done + Send + 'static) {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        self.ex.busy += 1;
        self.ex.notice = None;
        *lock(&self.ex.doing) = what.into();
        let (done, doing, ctx, tx, trees) = (self.ex.done.clone(), self.ex.doing.clone(), self.ctx.clone(), self.tx.clone(), self.trees.poke());
        let work = move || {
            let _turn = lock(&ONE_AT_A_TIME);
            let say = |s: String| {
                *lock(&doing) = s;
                ctx.request_repaint();
            };
            // (Whatever happens there, the panel hears of it.)
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&say))).unwrap_or_else(|_| Done { text: "That didn't work".into(), failed: true, ..Default::default() });
            lock(&done).push(res);
            let _ = tx.send(Req::Refresh);
            trees();
            ctx.request_repaint();
        };
        if std::thread::Builder::new().name("s-term-files".into()).spawn(work).is_err() {
            self.ex.busy -= 1;
        }
    }

    /// Shows what came of something done outside the panel, with its Undo.
    pub fn tell(&mut self, done: Done) {
        lock(&self.ex.done).push(done);
        self.ex.busy += 1;
    }

    /// Every frame: what finished, on the notice under the trees. What was renamed or moved keeps its place in the
    /// tree and in the viewer.
    pub(super) fn take_done(&mut self) {
        for (comment, r) in self.view.take_told() {
            let failed = r.is_err();
            if !comment {
                self.remarks_told(!failed);
            }
            let (Ok(text) | Err(text)) = r;
            self.tell(Done { text, failed, ..Default::default() });
        }
        let all = std::mem::take(&mut *lock(&self.ex.done));
        for d in all {
            self.ex.busy = self.ex.busy.saturating_sub(1);
            for (from, to) in &d.moved {
                for set in [&mut self.expanded, &mut self.extra_expanded] {
                    let inside: Vec<PathBuf> = set.iter().filter(|p| p.starts_with(from)).cloned().collect();
                    for p in inside {
                        set.remove(&p);
                        set.insert(p.strip_prefix(from).map_or_else(|_| p.clone(), |r| if r.as_os_str().is_empty() { to.clone() } else { to.join(r) }));
                    }
                }
                self.view.moved(from, to);
            }
            if !d.now.is_empty() {
                self.ex.selected = d.now.clone();
                self.ex.anchor = d.now.first().cloned();
                let first = d.now[0].clone();
                self.expand_to(&first);
                self.ex.reveal = Some((first, Instant::now()));
            }
            if let Some(Undo::Change(crate::changes::Undo::Commit { root, message, .. })) = &d.undo {
                self.draft(&root.clone(), &message.clone(), false);
            }
            self.next.extend(d.next.clone());
            if !d.text.is_empty() {
                self.ex.notice = Some(Notice { done: d, since: Instant::now() });
            }
            self.send_watch();
        }
    }

    /// The folder new files go into: the one picked, or the one the picked file is in, or the focused pane's.
    fn new_in(&self, snap: &Snapshot) -> PathBuf {
        match &self.ex.selected[..] {
            [p] if p.is_dir() => p.clone(),
            [p] if p.parent().is_some_and(|d| d.is_dir()) => p.parent().unwrap().to_path_buf(),
            _ if self.watching == self.cwd && snap.dir.starts_with(&snap.root) => snap.dir.clone(),
            _ => snap.root.clone(),
        }
    }

    fn start_edit(&mut self, what: EditKind) {
        let text = match &what {
            EditKind::Rename(p) => file_name(p),
            _ => String::new(),
        };
        if let EditKind::NewFile(d) | EditKind::NewFolder(d) = &what {
            let d = d.clone();
            self.expand_to(&d.join("x"));
            self.ex.reveal = None;
            self.send_watch();
        }
        self.ex.edit = Some(Edit { what, text, focus: true });
    }

    // ---------------------------------------------------------------------------- where it is

    /// Shows `path` in the tree: opens the folders on the way, scrolls to it and lights it up.
    pub fn reveal(&mut self, path: &Path) {
        // (Shown from Review of another project, the tree is that project's, and what is selected in it too.)
        self.pin = None;
        self.show_view(Tab::Files);
        self.filter.clear();
        let known = self.snapshot().is_some_and(|s| path.starts_with(&s.root)) || lock(&self.extra_snaps).iter().any(|s| path.starts_with(&s.root));
        if !known {
            self.watching = Some(if path.is_dir() { path.to_path_buf() } else { path.parent().unwrap_or(path).to_path_buf() });
        }
        self.expand_to(path);
        if path.is_dir() {
            self.expand_to(&path.join("x"));
        }
        self.ex.selected = vec![path.to_path_buf()];
        self.ex.anchor = Some(path.to_path_buf());
        self.ex.reveal = Some((path.to_path_buf(), Instant::now()));
        self.send_watch();
    }

    /// Opens the folders that `path` is in, in the tree that holds it.
    fn expand_to(&mut self, path: &Path) {
        let main = self.snapshot().map(|s| s.root.clone()).or_else(|| self.watching.clone());
        let extra = lock(&self.extra_snaps).iter().map(|s| s.root.clone()).find(|r| path.starts_with(r));
        let (root, set) = match (main.filter(|r| path.starts_with(r)), extra) {
            (Some(r), _) => (r, &mut self.expanded),
            (None, Some(r)) => (r, &mut self.extra_expanded),
            _ => return,
        };
        set.extend(path.ancestors().skip(1).take_while(|a| *a != root).map(Path::to_path_buf));
    }

    /// A new project: its tree starts folded, but for the way to what is to be shown.
    pub(super) fn fold_all(&mut self) {
        self.expanded.clear();
        if self.ex.reveal.is_none() {
            self.ex.selected.clear();
        }
        if let Some((p, _)) = self.ex.reveal.clone() {
            self.expand_to(&p);
            if p.is_dir() {
                self.expand_to(&p.join("x"));
            }
            self.send_watch();
        }
    }

    /// Shows another folder's tree in place of the focused pane's, until that one changes folder.
    fn browse(&mut self, dir: PathBuf) {
        if self.watching.as_ref() != Some(&dir) {
            self.watching = Some(dir);
            self.ex.selected.clear();
            self.send_watch();
        }
    }

    /// Opens the Explorer with the keyboard in its search.
    pub fn go_to_file(&mut self) {
        self.ex.only_search = !self.open;
        self.show_view(Tab::Files);
        self.ex.filter_focus = true;
    }

    /// Screenshot mode: the search typed, a file picked, or the notice of a move.
    pub fn explorer_demo(&mut self, step: &str) {
        self.show_view(Tab::Files);
        match step.split_once('=') {
            Some(("filter", q)) => self.filter = q.into(),
            Some(("reveal", p)) => self.reveal(Path::new(p)),
            _ => self.ex.notice = Some(Notice { done: Done { text: "Moved notes.md to docs".into(), undo: Some(Undo::MoveBack(vec![])), ..Default::default() }, since: Instant::now() }),
        }
    }

    // ------------------------------------------------------------------------------------- UI

    /// The buttons at the right of the Explorer's heading, from the right.
    pub(super) fn explorer_tools(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: Option<&Snapshot>, cfg: &mut crate::config::Config) {
        let menu = Id::new("s-term-explorer-menu");
        let open = ui.memory(|m| m.is_popup_open(menu));
        let dots = tool(ui, theme, Pic::Dots, "More", (true, open));
        if dots.clicked() {
            ui.memory_mut(|m| m.toggle_popup(menu));
        }
        let top = snap.map(|s| s.root.clone());
        let mut open_in = None;
        egui::popup::popup_below_widget(ui, menu, &dots, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(230.0);
            let tick = |on: bool, s: &str| format!("{}{s}", if on { "✓  " } else { "     " });
            if ui.button("Add a folder…").clicked() {
                self.start_adding();
            }
            if let Some(top) = &top {
                if ui.button("Open this folder in the file manager").clicked() {
                    open_in = Some(UiAction::OpenExternal(top.clone()));
                }
                if ui.button("Open a terminal here").clicked() {
                    open_in = Some(UiAction::Terminal(top.clone()));
                }
            }
            ui.separator();
            if ui.button(tick(cfg.show_hidden, "Show hidden files")).clicked() {
                cfg.show_hidden ^= true;
            }
            if ui.button(tick(!cfg.hide_ignored, "Show files git ignores")).clicked() {
                cfg.hide_ignored ^= true;
            }
        });
        self.later.extend(open_in);
        if tool(ui, theme, Pic::Collapse, "Fold every folder", (!self.expanded.is_empty() || !self.extra_expanded.is_empty(), false)).clicked() {
            self.expanded.clear();
            self.extra_expanded.clear();
            self.send_watch();
        }
        if let Some(s) = snap {
            if tool(ui, theme, Pic::NewFolder, "New folder", (true, false)).clicked() {
                self.filter.clear();
                let d = self.new_in(s);
                self.start_edit(EditKind::NewFolder(d));
            }
            if tool(ui, theme, Pic::NewFile, "New file", (true, false)).clicked() {
                self.filter.clear();
                let d = self.new_in(s);
                self.start_edit(EditKind::NewFile(d));
            }
        }
    }

    /// The Files tab: where the project is, the search, then its tree and one section per extra folder, stacked and
    /// sharing the height, and the notice of what was last done.
    pub(super) fn files(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: Option<&Snapshot>, cfg: &mut crate::config::Config, actions: &mut Vec<UiAction>) {
        if let Some(p) = lock(&self.picked).take() {
            Self::add_folder(cfg, p);
            self.adding = None;
        }
        if self.adding.is_some() {
            self.add_row(ui, theme, cfg);
            ui.add_space(8.0);
        }
        let base = self.cwd.clone().or_else(|| snap.map(|s| s.dir.clone())).unwrap_or_default();
        let extras = lock(&self.extra_snaps).clone();
        let mut want = vec![];
        if let Some(snap) = snap {
            self.place(ui, theme, snap);
            ui.add_space(8.0);
            self.filter_box(ui, theme, &mut want);
            ui.add_space(6.0);
        }
        // The notice's place, under everything.
        let all = ui.available_rect_before_wrap();
        let notice_h = self.notice_height(ui, all.width());
        let mut area = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(all.min, pos2(all.max.x, all.max.y - notice_h))));
        if self.filter.trim().is_empty() {
            self.ex.hits_for = None;
            self.sections(&mut area, theme, snap, &extras, &base, cfg, &mut want);
        } else {
            self.matches(&mut area, theme, snap, &extras, &base, &mut want);
        }
        ui.allocate_rect(all, Sense::hover());
        if notice_h > 0.0 {
            self.notice(ui, theme, Rect::from_min_max(pos2(all.min.x, all.max.y - notice_h + 6.0), all.max));
        }
        for w in want {
            match w {
                Want::Toggle(main, d) => {
                    let set = if main { &mut self.expanded } else { &mut self.extra_expanded };
                    if !set.remove(&d) {
                        set.insert(d);
                    }
                    self.send_watch();
                }
                Want::Open(p) => self.open_preview(p),
                Want::Act(UiAction::Reveal(p)) => self.reveal(&p),
                Want::Act(a) => actions.push(a),
                Want::Run(op) => self.run(op),
                Want::Type(k) => self.start_edit(k),
                Want::Pin(p) => Self::add_folder(cfg, p),
                Want::Launcher(p) => self.new_launcher(Some(p)),
            }
        }
    }

    /// Where the tree is, as a path whose folders open theirs, with the way back to the terminal's, and git's branch.
    fn place(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (r, _) = ui.allocate_exact_size(vec2(20.0, 22.0), Sense::hover());
            icons::draw(ui.painter(), Icon::FolderOpen, icons::center_rect(r.center(), 16.0), theme.accent);
            let away = self.watching != self.cwd && self.cwd.is_some();
            let room = ui.available_width() - if away { 28.0 } else { 0.0 };
            if let Some(d) = crumbs(ui, theme, &snap.root, 13.5, theme.ink.primary, room) {
                self.browse(d);
            }
            if away {
                let tip = format!("Back to the terminal's folder, {}", crate::launchpad::tilde(self.cwd.as_deref().unwrap_or(Path::new(""))));
                if tool(ui, theme, Pic::I(Icon::Terminal), &tip, (true, true)).clicked() {
                    if let Some(c) = self.cwd.clone() {
                        self.browse(c);
                    }
                }
            }
        });
        if let Some(g) = &snap.git {
            Self::branch_line(ui, theme, g);
        }
    }

    /// The search over every file of the project and the extra folders: arrows go through the matches, Enter opens one,
    /// Shift+Enter types its path into the terminal.
    fn filter_box(&mut self, ui: &mut egui::Ui, theme: &Theme, want: &mut Vec<Want>) {
        use egui::{Key, Modifiers};
        let id = Id::new("s-term-files-filter");
        if ui.memory(|m| m.has_focus(id)) && !self.filter.is_empty() {
            let hit = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
            let last = self.ex.hits.len().saturating_sub(1);
            if hit(Modifiers::NONE, Key::ArrowDown) {
                self.ex.at = (self.ex.at + 1).min(last);
            }
            if hit(Modifiers::NONE, Key::ArrowUp) {
                self.ex.at = self.ex.at.saturating_sub(1);
            }
            let insert = hit(Modifiers::SHIFT, Key::Enter);
            if insert || hit(Modifiers::NONE, Key::Enter) {
                if let Some(h) = self.ex.hits.get(self.ex.at) {
                    let base = self.cwd.clone().unwrap_or_default();
                    want.push(if insert { Want::Act(UiAction::Insert(Self::insert_text(&base, &h.path))) } else { Want::Open(h.path.clone()) });
                    // The keys go to the viewer, or back to the terminal.
                    ui.memory_mut(|m| m.surrender_focus(id));
                    if self.ex.only_search {
                        self.filter.clear();
                        self.open = false;
                    }
                }
            }
        }
        let focused = ui.memory(|m| m.has_focus(id));
        self.ex.only_search &= focused || self.ex.filter_focus;
        let line = if focused { theme.accent.gamma_multiply(0.8) } else { theme.border };
        egui::Frame::none().fill(theme.bar).stroke(egui::Stroke::new(1.0_f32, line)).rounding(8.0).inner_margin(egui::Margin::symmetric(8.0, 4.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (ir, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                icons::draw(ui.painter(), Icon::Search, icons::center_rect(ir.center(), 12.0), theme.muted);
                // (Less the field's own margins and the button, or the row would push the panel wider each frame.)
                let clear = !self.filter.is_empty();
                let fw = (ui.available_width() - 12.0 - if !clear { 0.0 } else { 18.0 + ui.spacing().item_spacing.x }).max(40.0);
                let resp = ui.add(egui::TextEdit::singleline(&mut self.filter).id(id).hint_text(RichText::new("Go to file…  Ctrl+Shift+G").color(theme.ink.tertiary)).frame(false).desired_width(fw).font(FontId::proportional(13.0)));
                if std::mem::take(&mut self.ex.filter_focus) {
                    super::viewer::select_all(ui, &resp, &self.filter);
                }
                let has = ui.memory(|m| m.has_focus(resp.id));
                self.typing |= has;
                if resp.changed() {
                    self.ex.at = 0;
                }
                // (egui has already taken the focus from the field when Esc was pressed in it.)
                if (has || resp.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
                    self.filter.clear();
                    resp.surrender_focus();
                }
                if clear && icons::button(ui, Icon::Close, 18.0, theme.muted, theme.header, false, Id::new("s-term-files-filter-x")).clicked() {
                    self.filter.clear();
                }
            });
        });
        // The lists of files are only read while they are searched.
        self.ex.searching = ui.memory(|m| m.has_focus(id)) || !self.filter.is_empty();
        let files = self.ex.searching || self.box_files;
        if files != self.sent.files {
            self.sent.files = files;
            self.send_watch();
        }
    }

    fn matches(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: Option<&Snapshot>, extras: &[Arc<Snapshot>], base: &Path, want: &mut Vec<Want>) {
        let lists: Vec<&Snapshot> = snap.into_iter().chain(extras.iter().map(|s| &**s)).filter(|s| !s.all_files.is_empty()).collect();
        let key = (self.filter.trim().to_string(), lists.iter().map(|s| Arc::as_ptr(&s.all_files) as *const u8 as usize).collect::<Vec<_>>());
        if self.ex.hits_for.as_ref() != Some(&key) {
            self.ex.hits = search(&key.0, &lists);
            self.ex.at = self.ex.at.min(self.ex.hits.len().saturating_sub(1));
            self.ex.hits_for = Some(key);
        }
        let loading = lists.is_empty() && self.sent.files;
        let hits = std::mem::take(&mut self.ex.hits);
        let moved = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })));
        egui::ScrollArea::vertical().id_salt("s-term-files-filtered").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if hits.is_empty() {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(if loading { "Reading the files…" } else { "No file matches" }).color(theme.muted)));
            }
            let (font, small) = (FontId::proportional(13.0), FontId::proportional(11.5));
            for (k, h) in hits.iter().enumerate() {
                let split = h.rel.rfind('/').map_or(0, |i| i + 1);
                let chars_before = h.rel[..split].chars().count();
                let resp = Self::row(ui, theme, Id::new(("s-term-flt", &h.path)), k == self.ex.at, |p, r| {
                    let (icon, ic) = file_icon(&h.path, false, false, theme);
                    icons::draw(p, icon, icons::center_rect(pos2(r.min.x + 12.0, r.center().y), 13.0), ic);
                    // The name with what matched in it lit, then its folder the same way.
                    let mut job = egui::text::LayoutJob::default();
                    let mut put = |s: &str, from: usize, font: &FontId, ink: Color32| {
                        for (i, c) in s.chars().enumerate() {
                            let on = h.at.binary_search(&(from + i)).is_ok();
                            job.append(c.encode_utf8(&mut [0; 4]), 0.0, egui::TextFormat { font_id: font.clone(), color: if on { theme.accent } else { ink }, ..Default::default() });
                        }
                    };
                    put(&h.rel[split..], chars_before, &font, theme.text);
                    put("  ", usize::MAX / 2, &small, theme.muted);
                    put(h.rel[..split].trim_end_matches('/'), 0, &small, theme.muted);
                    job.wrap = egui::text::TextWrapping { max_width: r.width() - 32.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                    let g = p.layout_job(job);
                    p.galley(pos2(r.min.x + 24.0, r.center().y - g.size().y / 2.0), g, theme.text);
                });
                if k == self.ex.at && moved {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    self.ex.at = k;
                    want.push(Want::Open(h.path.clone()));
                }
                if resp.middle_clicked() {
                    want.push(Want::Act(UiAction::Insert(Self::insert_text(base, &h.path))));
                }
                self.drag_source(&resp, &h.path);
                resp.context_menu(|ui| {
                    let mut acts = vec![];
                    Self::path_menu(ui, base, None, &h.path, false, &mut acts);
                    want.extend(acts.into_iter().map(Want::Act));
                });
            }
        });
        self.ex.hits = hits;
    }

    /// The project's tree and the extra folders', each scrolling on its own, with lines between them to drag.
    #[allow(clippy::too_many_arguments)]
    fn sections(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: Option<&Snapshot>, extras: &[Arc<Snapshot>], base: &Path, cfg: &mut crate::config::Config, want: &mut Vec<Want>) {
        let folders = cfg.explorer_folders.clone();
        let gap = 8.0;
        let width = ui.available_width();
        ui.spacing_mut().item_spacing.y = 0.0;
        let heads = folders.len() as f32 * (EXTRA_HEAD_H + gap);
        let main_key = PathBuf::new();
        let open_keys: Vec<PathBuf> = std::iter::once(main_key.clone()).chain(folders.iter().filter(|f| !self.collapsed.contains(*f)).cloned()).collect();
        let trees_h = (ui.available_height() - heads).max(PANE_MIN_H * open_keys.len() as f32);
        let total_w: f32 = open_keys.iter().map(|k| self.pane_weight(k)).sum();
        let height_of = |w: f32| (trees_h * w / total_w).max(PANE_MIN_H);
        let word = |ui: &mut egui::Ui, text: &str| {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.label(RichText::new(text).color(theme.muted)));
            ui.allocate_space(ui.available_size());
        };
        let each = height_of(self.pane_weight(&main_key));
        ui.allocate_ui(vec2(width, each), |ui| match snap {
            Some(snap) => self.tree(ui, theme, snap, true, base, cfg.hide_ignored, want),
            None => word(ui, "Loading…"),
        });

        // ---- extra folders
        let mut remove = None;
        let mut above = main_key;
        for (i, folder) in folders.iter().enumerate() {
            // Splitter between the open pane above and the next open pane below.
            let below = folders[i..].iter().find(|f| !self.collapsed.contains(*f)).cloned();
            let (delta, reset) = Self::pane_splitter(ui, theme, gap, ("s-term-files-split", folder), below.is_some());
            if reset {
                self.pane_weights.clear();
            } else if let (Some(below), true) = (&below, delta != 0.0) {
                let (a, b) = (self.pane_weight(&above), self.pane_weight(below));
                let min_w = PANE_MIN_H * total_w / trees_h;
                if a + b > 2.0 * min_w {
                    let dw = (delta * total_w / trees_h).clamp(min_w - a, b - min_w);
                    self.pane_weights.insert(above.clone(), a + dw);
                    self.pane_weights.insert(below.clone(), b - dw);
                }
            }
            let collapsed = self.collapsed.contains(folder);
            if !collapsed {
                above = folder.clone();
            }
            let fsnap = extras.iter().find(|s| &s.root == folder);
            let head = self.folder_head(ui, theme, folder, fsnap.map(|s| &**s), collapsed);
            if head.toggle && !self.collapsed.remove(folder) {
                self.collapsed.insert(folder.clone());
            }
            if head.remove {
                remove = Some(folder.clone());
            }
            want.extend(head.action.map(Want::Act));
            if collapsed {
                continue;
            }
            let each = height_of(self.pane_weight(folder));
            ui.allocate_ui(vec2(width, each), |ui| match fsnap {
                Some(s) => self.tree(ui, theme, s, false, base, cfg.hide_ignored, want),
                None => word(ui, if folder.is_dir() { "Loading…" } else { "Folder not found" }),
            });
        }
        if let Some(f) = remove {
            cfg.explorer_folders.retain(|x| *x != f);
            self.collapsed.remove(&f);
            self.pane_weights.remove(&f);
        }
    }

    /// A tree's rows, top to bottom, with how deep each is.
    fn rows<'a>(&self, snap: &'a Snapshot, main: bool, hide_ignored: bool) -> Vec<(usize, RowOf<'a>)> {
        let expanded = if main { &self.expanded } else { &self.extra_expanded };
        let new_in = self.ex.edit.as_ref().and_then(|e| match &e.what {
            EditKind::NewFile(d) | EditKind::NewFolder(d) => Some(d.as_path()),
            EditKind::Rename(_) => None,
        });
        let ignored = |p: &Path| snap.git.as_ref().is_some_and(|g| g.ignored.contains(p));
        let mut out = vec![];
        if new_in == Some(&snap.root) {
            out.push((0, RowOf::Edit));
        }
        // Folders being listed, the innermost last: what is left of each.
        let mut stack = vec![snap.tree.get(&snap.root).map(|v| v.iter()).unwrap_or_default()];
        while let Some(it) = stack.last_mut() {
            let Some(e) = it.next() else {
                stack.pop();
                continue;
            };
            if hide_ignored && ignored(&e.path) {
                continue;
            }
            let depth = stack.len() - 1;
            let renamed = matches!(&self.ex.edit, Some(Edit { what: EditKind::Rename(p), .. }) if *p == e.path);
            out.push((depth, if renamed { RowOf::Edit } else { RowOf::Entry(e) }));
            if e.is_dir && expanded.contains(&e.path) {
                if new_in == Some(&e.path) {
                    out.push((depth + 1, RowOf::Edit));
                }
                match snap.tree.get(&e.path) {
                    Some(v) if v.is_empty() && new_in != Some(&e.path) => out.push((depth + 1, RowOf::Note("Empty"))),
                    Some(v) => stack.push(v.iter()),
                    None => out.push((depth + 1, RowOf::Note("…"))),
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn tree(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, main: bool, base: &Path, hide_ignored: bool, want: &mut Vec<Want>) {
        let rows = self.rows(snap, main, hide_ignored);
        let total = snap.tree.get(&snap.root).map_or(0, Vec::len);
        let area = ui.available_rect_before_wrap();
        let ctx = ui.ctx().clone();
        let mut scroll = egui::ScrollArea::vertical().id_salt(("s-term-files", if main { Path::new("") } else { &snap.root })).auto_shrink(false);
        let of = |p: &Path| rows.iter().position(|(_, r)| matches!(r, RowOf::Entry(e) if e.path == p));
        // ---- scroll to a row that is to be shown
        if let Some((p, since)) = self.ex.reveal.clone() {
            if let Some(i) = of(&p) {
                let top = (i as f32 + 0.5) * ROW_H - area.height() * 0.4;
                scroll = scroll.vertical_scroll_offset(top.clamp(0.0, (rows.len() as f32 * ROW_H - area.height()).max(0.0)));
                self.ex.lit = Some((p, Instant::now()));
                self.ex.reveal = None;
            } else if main && since.elapsed() > Duration::from_secs(4) {
                self.ex.reveal = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }
        // ---- what is dragged over it, and the folder it would go into
        let outside: Vec<PathBuf> = ctx.input(|i| i.raw.hovered_files.iter().filter_map(|f| f.path.clone()).chain(i.raw.dropped_files.iter().filter_map(|f| f.path.clone())).collect());
        let own = self.dragging().is_some() || self.drag.as_ref().is_some_and(|d| d.dropped.is_some());
        let carried: Vec<PathBuf> = if own { self.drag.as_ref().map(|d| d.paths.clone()).unwrap_or_default() } else { outside };
        let pointer = ctx.pointer_latest_pos().filter(|p| !carried.is_empty() && area.contains(*p));
        let copy = !own || ctx.input(|i| i.modifiers.ctrl);
        if let Some(p) = pointer {
            // Near the top or the bottom, the tree scrolls on.
            let dy = if p.y < area.min.y + 24.0 { area.min.y + 24.0 - p.y } else if p.y > area.max.y - 24.0 { area.max.y - 24.0 - p.y } else { 0.0 };
            if dy != 0.0 && rows.len() as f32 * ROW_H > area.height() {
                ui.scroll_with_delta(vec2(0.0, dy * 0.4));
                ctx.request_repaint();
            }
        }

        let viewing = self.view.doc.as_ref().map(|d| d.abs.clone());
        let mut picked: Option<(PathBuf, egui::Modifiers)> = None;
        scroll.show_viewport(ui, |ui, vp| {
            let origin = ui.max_rect().min;
            let w = ui.available_width();
            let h = rows.len() as f32 * ROW_H;
            ui.allocate_rect(Rect::from_min_size(origin, vec2(w, h)), Sense::hover());
            if let Some(note) = empty_note(total, rows.len()) {
                let at = Rect::from_min_size(origin + vec2(0.0, 18.0), vec2(w, 60.0));
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(at), |ui| ui.vertical_centered(|ui| ui.label(RichText::new(note).size(12.5).color(theme.ink.secondary))));
            }
            let row_rect = |i: usize| Rect::from_min_size(origin + vec2(0.0, i as f32 * ROW_H), vec2(w, ROW_H));

            // Below the last row: a click picks nothing, the menu is the top folder's.
            let below = Rect::from_min_max(pos2(origin.x, origin.y + h), pos2(origin.x + w, area.max.y));
            if below.height() > 4.0 {
                let resp = ui.interact(below, ui.id().with("s-term-tree-below"), CLICK);
                if resp.clicked() {
                    self.ex.selected.clear();
                }
                resp.context_menu(|ui| {
                    for (label, kind) in [("New file…", EditKind::NewFile(snap.root.clone())), ("New folder…", EditKind::NewFolder(snap.root.clone()))] {
                        if ui.button(label).clicked() {
                            want.push(Want::Type(kind));
                            ui.close_menu();
                        }
                    }
                    ui.separator();
                    let mut acts = vec![];
                    Self::path_menu(ui, base, Some(&snap.root), &snap.root, true, &mut acts);
                    want.extend(acts.into_iter().map(Want::Act));
                });
            }

            // ---- where a drop would go
            if let Some(p) = pointer {
                let row = ((p.y - origin.y) / ROW_H).floor();
                let e = (row >= 0.0).then(|| rows.get(row as usize)).flatten();
                let dir = match e {
                    Some((_, RowOf::Entry(e))) if e.is_dir => e.path.clone(),
                    Some((_, RowOf::Entry(e))) => e.path.parent().unwrap_or(&snap.root).to_path_buf(),
                    _ => snap.root.clone(),
                };
                let there = carried.iter().all(|c| c.parent() == Some(&dir));
                let inside = carried.iter().any(|c| dir.starts_with(c));
                if !inside && (!there || (own && copy)) {
                    let within: Vec<usize> = (0..rows.len()).filter(|&i| matches!(&rows[i].1, RowOf::Entry(e) if e.path.starts_with(&dir))).collect();
                    let r = match (within.first(), within.last()) {
                        (Some(&a), Some(&b)) if dir != snap.root => row_rect(a).union(row_rect(b)),
                        _ => Rect::from_min_max(area.min, area.max),
                    };
                    ui.painter().rect_filled(r, 6.0, theme.accent.gamma_multiply(0.13));
                    ui.painter().rect_stroke(r.shrink(0.5), 6.0, egui::Stroke::new(1.0_f32, theme.accent.gamma_multiply(0.7)));
                    self.ex.drop_dir = Some(dir);
                }
                // A folder the drag rests on opens.
                let closed = e.and_then(|(_, r)| if let RowOf::Entry(e) = r { Some(*e) } else { None }).filter(|e| e.is_dir && !(if main { &self.expanded } else { &self.extra_expanded }).contains(&e.path));
                match (closed, self.ex.spring.take()) {
                    (Some(e), Some((q, since))) if q == e.path => {
                        if since.elapsed() > SPRING {
                            want.push(Want::Toggle(main, q));
                        } else {
                            self.ex.spring = Some((q, since));
                            ctx.request_repaint_after(Duration::from_millis(100));
                        }
                    }
                    (Some(e), _) => {
                        self.ex.spring = Some((e.path.clone(), Instant::now()));
                        ctx.request_repaint_after(SPRING);
                    }
                    _ => {}
                }
            }

            let first = ((vp.min.y / ROW_H).floor().max(0.0) as usize).min(rows.len());
            let last = ((vp.max.y / ROW_H).ceil() as usize + 1).min(rows.len());
            for (i, (depth, row)) in rows.iter().enumerate() {
                let r = row_rect(i);
                let x = r.min.x + 8.0 + *depth as f32 * INDENT;
                let e = match row {
                    // (Drawn out of view too: it has the keyboard.)
                    RowOf::Edit => {
                        self.edit_row(ui, theme, Rect::from_min_max(pos2(x + 8.0, r.min.y), r.max), want);
                        continue;
                    }
                    _ if !(first..last).contains(&i) => continue,
                    RowOf::Note(s) => {
                        ui.painter().text(pos2(x + 27.0, r.center().y), Align2::LEFT_CENTER, *s, FontId::proportional(12.0), theme.ink.tertiary);
                        continue;
                    }
                    RowOf::Entry(e) => *e,
                };
                let is_open = e.is_dir && (if main { &self.expanded } else { &self.extra_expanded }).contains(&e.path);
                let on = self.ex.selected.contains(&e.path);
                let shown = viewing.as_ref() == Some(&e.path);
                let lit = self.ex.lit.as_ref().filter(|l| l.0 == e.path).map(|l| 1.0 - l.1.elapsed().as_secs_f32() / 1.6).filter(|&t| t > 0.0);
                if let Some(t) = lit {
                    ui.painter().rect_filled(r, 5.0, theme.accent.gamma_multiply(0.45 * t));
                    ctx.request_repaint();
                }
                let resp = Self::row_at(ui, theme, r, Id::new(("s-term-tree", &e.path)), on || shown, |p, r| paint_entry(p, theme, snap, e, r, *depth, x, (is_open, shown)));
                if resp.clicked() {
                    let mods = ui.input(|i| i.modifiers);
                    picked = Some((e.path.clone(), mods));
                    if !mods.shift && !mods.command {
                        want.push(if e.is_dir { Want::Toggle(main, e.path.clone()) } else { Want::Open(e.path.clone()) });
                    }
                }
                if resp.middle_clicked() {
                    want.push(Want::Act(UiAction::Insert(Self::insert_text(base, &e.path))));
                }
                self.drag_source(&resp, &e.path);
                if resp.secondary_clicked() && !on {
                    self.ex.selected = vec![e.path.clone()];
                    self.ex.anchor = Some(e.path.clone());
                }
                if !resp.context_menu_opened() && carried.is_empty() {
                    resp.clone().on_hover_ui(|ui| entry_tip(ui, theme, snap, e));
                }
                resp.context_menu(|ui| self.entry_menu(ui, snap, base, e, want));
            }
        });
        // ---- a click picks: that row, with Ctrl one more, with Shift all from the last
        if let Some((p, mods)) = picked {
            let anchor = self.ex.anchor.as_deref().and_then(of);
            match (mods.shift, anchor, of(&p)) {
                (true, Some(a), Some(b)) => {
                    self.ex.selected = rows[a.min(b)..=a.max(b)].iter().filter_map(|(_, r)| if let RowOf::Entry(e) = r { Some(e.path.clone()) } else { None }).collect();
                }
                _ if mods.command => {
                    match self.ex.selected.iter().position(|s| *s == p) {
                        Some(i) => drop(self.ex.selected.remove(i)),
                        None => self.ex.selected.push(p.clone()),
                    }
                    self.ex.anchor = Some(p);
                }
                _ => {
                    self.ex.selected = vec![p.clone()];
                    self.ex.anchor = Some(p);
                }
            }
        }
    }

    /// The field a name is typed in: Enter takes it, Esc or a click elsewhere doesn't.
    fn edit_row(&mut self, ui: &mut egui::Ui, theme: &Theme, r: Rect, want: &mut Vec<Want>) {
        let Some(e) = &mut self.ex.edit else { return };
        let dir = matches!(&e.what, EditKind::NewFolder(_)) || matches!(&e.what, EditKind::Rename(p) if p.is_dir());
        let (icon, ic) = file_icon(Path::new(&e.text), dir, false, theme);
        icons::draw(ui.painter(), icon, icons::center_rect(pos2(r.min.x + 8.0, r.center().y), 13.0), ic);
        let field = Rect::from_min_max(pos2(r.min.x + 17.0, r.min.y + 1.0), pos2(r.max.x - 4.0, r.max.y - 1.0));
        ui.painter().rect(field, 4.0, theme.bar, egui::Stroke::new(1.0_f32, theme.accent));
        let id = Id::new("s-term-tree-edit");
        let hint = match e.what {
            EditKind::NewFile(_) => "name, or folder/name",
            EditKind::NewFolder(_) => "folder name",
            EditKind::Rename(_) => "",
        };
        let edit = egui::TextEdit::singleline(&mut e.text).id(id).hint_text(hint).frame(false).margin(egui::Margin::symmetric(2.0, 0.0)).vertical_align(egui::Align::Center).font(FontId::proportional(13.0));
        let resp = ui.put(field.shrink2(vec2(3.0, 0.0)), edit);
        if std::mem::take(&mut e.focus) {
            // The name without its extension, which is what changes most often.
            let stem = match Path::new(&e.text).file_stem() {
                Some(s) if !dir => s.to_string_lossy().into_owned(),
                _ => e.text.clone(),
            };
            super::viewer::select_all(ui, &resp, &stem);
            resp.scroll_to_me(None);
        }
        self.typing |= ui.memory(|m| m.has_focus(id));
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if enter && !esc {
            let op = match &e.what {
                EditKind::Rename(p) if file_name(p) == e.text.trim() => Ok(None),
                EditKind::Rename(p) => crate::files::check_name(e.text.trim()).map(|()| Some(Op::Rename(p.clone(), e.text.trim().to_string()))),
                EditKind::NewFile(d) => crate::files::new_path(d, &e.text).map(|p| Some(Op::NewFile(p))),
                EditKind::NewFolder(d) => crate::files::new_path(d, &e.text).map(|p| Some(Op::NewFolder(p))),
            };
            match op {
                Ok(op) => {
                    want.extend(op.map(Want::Run));
                    self.ex.edit = None;
                }
                Err(why) => {
                    e.focus = true;
                    self.ex.notice = Some(Notice { done: Done { text: why.into(), failed: true, ..Default::default() }, since: Instant::now() });
                }
            }
        } else if esc || resp.lost_focus() {
            self.ex.edit = None;
        }
    }

    fn entry_menu(&mut self, ui: &mut egui::Ui, snap: &Snapshot, base: &Path, e: &Entry, want: &mut Vec<Want>) {
        let mut add = |ui: &mut egui::Ui, label: &str, w: &mut dyn FnMut() -> Want| {
            if ui.button(label).clicked() {
                want.push(w());
                ui.close_menu();
            }
        };
        let picked = crate::files::outermost(&self.ex.selected);
        if picked.len() > 1 && self.ex.selected.contains(&e.path) {
            let n = picked.len();
            add(ui, &format!("Insert {n} paths into the terminal"), &mut || Want::Act(UiAction::Insert(picked.iter().map(|p| Self::insert_text(base, p)).collect())));
            add(ui, &format!("Copy {n} paths"), &mut || Want::Act(UiAction::Copy(picked.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\n"))));
            ui.separator();
            add(ui, &format!("Move {n} items to the trash"), &mut || Want::Run(Op::Trash(picked.clone())));
            return;
        }
        let dir = if e.is_dir { e.path.clone() } else { e.path.parent().unwrap_or(&snap.root).to_path_buf() };
        if e.is_dir {
            add(ui, "New file…", &mut || Want::Type(EditKind::NewFile(dir.clone())));
            add(ui, "New folder…", &mut || Want::Type(EditKind::NewFolder(dir.clone())));
            ui.separator();
        }
        let mut acts = vec![];
        Self::path_menu(ui, base, Some(&snap.root), &e.path, e.is_dir, &mut acts);
        ui.separator();
        add(ui, "Rename…", &mut || Want::Type(EditKind::Rename(e.path.clone())));
        add(ui, "Duplicate", &mut || Want::Run(Op::Copy(vec![e.path.clone()], e.path.parent().unwrap_or(&snap.root).to_path_buf())));
        add(ui, "Move to the trash", &mut || Want::Run(Op::Trash(vec![e.path.clone()])));
        if e.is_dir {
            ui.separator();
            add(ui, "Add to Files as a section", &mut || Want::Pin(e.path.clone()));
            add(ui, "New launcher for this folder…", &mut || Want::Launcher(e.path.clone()));
        }
        want.extend(acts.into_iter().map(Want::Act));
    }

    /// The text of the notice in a panel this wide: a failure can take several lines, as git's and its hooks' words do.
    fn notice_text(&self, ui: &egui::Ui, n: &Notice, width: f32) -> Arc<egui::Galley> {
        let undo = if n.done.undo.is_some() { 80.0 } else { 0.0 };
        let mut job = egui::text::LayoutJob::simple(n.done.text.clone(), FontId::proportional(12.5), ui.visuals().text_color(), (width - 50.0 - undo).max(40.0));
        (job.wrap.max_rows, job.wrap.overflow_character) = (if n.done.failed { 10 } else { 3 }, Some('…'));
        ui.painter().layout_job(job)
    }

    /// The height the notice needs under a view, with the gap above it; 0 for none.
    pub(super) fn notice_height(&self, ui: &egui::Ui, width: f32) -> f32 {
        match &self.ex.notice {
            Some(n) => (self.notice_text(ui, n, width).size().y + 18.0).max(34.0) + 6.0,
            None if self.ex.busy > 0 => 40.0,
            None => 0.0,
        }
    }

    /// What was last done, with Undo; or that something is going on.
    pub(super) fn notice(&mut self, ui: &mut egui::Ui, theme: &Theme, r: Rect) {
        let hovered = ui.rect_contains_pointer(r);
        let Some(text) = self.ex.notice.as_ref().map(|n| self.notice_text(ui, n, r.width())) else {
            ui.painter().rect_filled(r, 8.0, theme.header);
            let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
            bar.add(egui::Spinner::new().size(14.0).color(theme.accent));
            let what = lock(&self.ex.doing).clone();
            bar.add(egui::Label::new(RichText::new(what).size(12.5).color(theme.ink.secondary)).truncate());
            return;
        };
        let Some(n) = &mut self.ex.notice else { return };
        if hovered {
            n.since = Instant::now();
        }
        // (A long one takes a while to read.)
        let stay = if n.done.failed { 15 + text.rows.len() as u64 * 5 } else if n.done.undo.is_some() { 12 } else { 8 };
        let left = Duration::from_secs(stay).saturating_sub(n.since.elapsed());
        ui.ctx().request_repaint_after(left + Duration::from_millis(30));
        let tone = if n.done.failed { c32(theme.palette[1]) } else { c32(theme.palette[2]) };
        ui.painter().rect_filled(r, 8.0, theme.header);
        ui.painter().rect_filled(Rect::from_min_size(r.min + vec2(0.0, 8.0), vec2(2.5, r.height() - 16.0)), 1.0, tone);
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(r.min, vec2(r.width(), 34.0)).shrink2(vec2(6.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
        bar.spacing_mut().item_spacing.x = 4.0;
        let mut gone = left.is_zero();
        gone |= tool(&mut bar, theme, Pic::I(Icon::Close), "Dismiss", (true, false)).clicked();
        let mut undo = None;
        if n.done.undo.is_some() && super::parts::labelled(&mut bar, theme, Pic::I(Icon::Undo), "Undo", "put it back as it was", false) {
            undo = n.done.undo.take();
        }
        let at = Rect::from_min_size(pos2(r.min.x + 10.0, r.center().y - text.size().y / 2.0), text.size());
        ui.painter().galley(at.min, text, theme.ink.primary);
        let mut resp = ui.interact(at, ui.id().with("s-term-notice"), CLICK).on_hover_text(&n.done.text);
        if n.done.failed {
            resp = resp.on_hover_text("Click to copy it");
            if resp.clicked() {
                self.later.push(UiAction::Copy(n.done.text.clone()));
            }
        }
        if undo.is_some() || gone {
            self.ex.notice = None;
        }
        if let Some(u) = undo {
            if let Undo::Change(crate::changes::Undo::Commit { root, message, .. }) = &u {
                self.draft(&root.clone(), &message.clone(), true);
            }
            self.run(Op::Undo(u));
        }
    }

    fn pane_weight(&self, key: &Path) -> f32 {
        self.pane_weights.get(key).copied().unwrap_or(1.0)
    }

    /// A hairline between two Explorer panes; drag it to resize them, double-click to even them out.
    /// Returns the vertical drag delta and whether a reset was asked for.
    fn pane_splitter(ui: &mut egui::Ui, theme: &Theme, h: f32, id: impl std::hash::Hash, active: bool) -> (f32, bool) {
        let sense = if active { CLICK_DRAG } else { Sense::hover() };
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        // A slightly taller grab zone than the gap itself, so the line is easy to hit.
        let resp = ui.interact(r.expand2(vec2(0.0, 2.0)), Id::new(id), sense);
        let hot = active && (resp.hovered() || resp.dragged());
        let t = ui.ctx().animate_bool_with_time(resp.id, hot, 0.12);
        if hot {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        let y = r.center().y;
        let inset = 10.0 * (1.0 - t);
        let color = lerp_color(theme.border.gamma_multiply(0.55), theme.accent.gamma_multiply(0.8), t);
        ui.painter().hline(r.min.x + inset..=r.max.x - inset, y, egui::Stroke::new(1.0 + t, color));
        if !active {
            return (0.0, false);
        }
        let resp = resp.on_hover_text("Drag to resize · double-click to reset");
        (resp.drag_delta().y, resp.double_clicked())
    }

    /// Adds `p` to the Explorer's extra folders (no duplicates, `~` expanded).
    pub fn add_folder(cfg: &mut crate::config::Config, p: PathBuf) {
        let p = match (p.strip_prefix("~"), std::env::var_os("HOME")) {
            (Ok(rest), Some(h)) => PathBuf::from(h).join(rest),
            _ => p,
        };
        let p = std::fs::canonicalize(&p).unwrap_or(p);
        if !cfg.explorer_folders.contains(&p) {
            cfg.explorer_folders.push(p);
        }
    }

    /// Inline "add folder" field: type a path, or browse.
    fn add_row(&mut self, ui: &mut egui::Ui, theme: &Theme, cfg: &mut crate::config::Config) {
        let Some(text) = self.adding.as_mut() else { return };
        let mut done = false;
        let mut browse = false;
        crate::usage_ui::card(ui, theme, |ui| {
            ui.label(RichText::new("Add a folder to Files").size(12.0).color(theme.text));
            ui.add_space(4.0);
            let r = ui.add(egui::TextEdit::singleline(text).hint_text("~/projects/other").desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
            if std::mem::take(&mut self.adding_focus) {
                r.request_focus();
            }
            self.typing |= ui.memory(|m| m.has_focus(r.id));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let path = PathBuf::from(text.trim());
            let expanded = match (path.strip_prefix("~"), std::env::var_os("HOME")) {
                (Ok(rest), Some(h)) => PathBuf::from(h).join(rest),
                _ => path.clone(),
            };
            let valid = !text.trim().is_empty() && expanded.is_dir();
            if !text.trim().is_empty() && !valid {
                ui.label(RichText::new("Not a folder").size(10.5).color(c32(theme.palette[1])));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(valid, egui::Button::new("Add")).clicked() || (enter && valid) {
                    Self::add_folder(cfg, path.clone());
                    done = true;
                }
                if ui.button("Browse…").clicked() {
                    browse = true;
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    done = true;
                }
            });
        });
        if browse {
            pick_folder("Add a folder to Files", self.picked.clone());
        }
        if done {
            self.adding = None;
        }
    }

    /// Header of an extra Explorer section: fold arrow, folder name, path, branch and a remove button.
    fn folder_head(&self, ui: &mut egui::Ui, theme: &Theme, folder: &Path, snap: Option<&Snapshot>, collapsed: bool) -> FolderHead {
        let mut out = FolderHead::default();
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), EXTRA_HEAD_H), CLICK);
        let hover = ui.ctx().animate_bool_with_time(Id::new(("s-term-xhead", folder)), resp.hovered(), 0.1);
        let p = ui.painter().with_clip_rect(r);
        p.rect_filled(r, 8.0, lerp_color(theme.header.gamma_multiply(0.5), theme.header, hover));
        let y = r.center().y;
        let chev = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
        icons::draw(&p, chev, icons::center_rect(pos2(r.min.x + 12.0, y), 11.0), theme.muted);
        icons::draw(&p, Icon::Folder, icons::center_rect(pos2(r.min.x + 30.0, y), 14.0), theme.accent);
        let close = Rect::from_center_size(pos2(r.max.x - 14.0, y), vec2(20.0, 20.0));
        let nr = p.text(pos2(r.min.x + 44.0, y), Align2::LEFT_CENTER, file_name(folder), FontId::proportional(13.0), theme.text);
        let tail = match snap.and_then(|s| s.git.as_ref()) {
            Some(g) if !g.changes.is_empty() => format!("{} · {} changed", g.branch, g.changes.len()),
            Some(g) => g.branch.clone(),
            None => String::new(),
        };
        p.with_clip_rect(Rect::from_min_max(r.min, pos2(close.min.x - 4.0, r.max.y)))
            .text(pos2(nr.max.x + 8.0, y), Align2::LEFT_CENTER, tail, FontId::monospace(10.5), theme.accent2.gamma_multiply(0.85));
        let x = ui.interact(close, Id::new(("s-term-xhead-rm", folder)), CLICK);
        let xc = if x.hovered() { c32(theme.palette[1]) } else { theme.muted.gamma_multiply(0.4 + 0.6 * hover) };
        icons::draw(&p, Icon::Close, icons::center_rect(close.center(), 12.0), xc);
        if x.on_hover_text("Remove from Files").clicked() {
            out.remove = true;
        } else if resp.clicked() {
            out.toggle = true;
        }
        let resp = resp.on_hover_text(folder.to_string_lossy());
        resp.context_menu(|ui| {
            for (label, a) in [
                ("Open in the file manager", UiAction::OpenExternal(folder.to_path_buf())),
                ("Open a terminal here", UiAction::Terminal(folder.to_path_buf())),
                ("Copy path", UiAction::Copy(folder.to_string_lossy().into_owned())),
            ] {
                if ui.button(label).clicked() {
                    out.action = Some(a);
                    ui.close_menu();
                }
            }
            if ui.button("Remove from Files").clicked() {
                out.remove = true;
                ui.close_menu();
            }
        });
        out
    }
}

pub(super) fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

/// What a drag of `paths` is called.
pub fn chip_label(paths: &[PathBuf]) -> String {
    match paths {
        [one] => file_name(one),
        _ => format!("{} items", paths.len()),
    }
}

/// A file or folder in the tree: its icon and name in git's colour, and at the right git's letter and how long ago it
/// changed, when that is just now.
#[allow(clippy::too_many_arguments)]
fn paint_entry(p: &egui::Painter, theme: &Theme, snap: &Snapshot, e: &Entry, r: Rect, depth: usize, x: f32, (is_open, shown): (bool, bool)) {
    let y = r.center().y;
    let git = snap.git.as_ref();
    let ignored = git.is_some_and(|g| g.ignored.contains(&e.path));
    let kind = git.and_then(|g| g.by_path.get(&e.path).copied());
    let dirty = e.is_dir && kind.is_none() && git.is_some_and(|g| g.dirty.contains(&e.path));
    for d in 0..depth {
        let gx = r.min.x + 11.0 + d as f32 * INDENT;
        p.vline(gx, r.y_range(), egui::Stroke::new(1.0_f32, theme.ink.primary.gamma_multiply(0.08)));
    }
    let mut color = theme.text;
    if let Some(k) = kind {
        color = k.color(theme);
    } else if dirty {
        color = lerp_color(color, c32(theme.palette[3]), 0.6);
    }
    if ignored {
        color = theme.muted.gamma_multiply(0.7);
    }
    if shown {
        p.rect_filled(Rect::from_min_size(r.min + vec2(0.0, 4.0), vec2(2.5, r.height() - 8.0)), 1.0, theme.accent);
    }
    if e.is_dir {
        let chev = if is_open { Icon::ChevronDown } else { Icon::ChevronRight };
        icons::draw(p, chev, icons::center_rect(pos2(x + 3.0, y), 10.0), theme.muted);
    }
    let (icon, ic) = file_icon(&e.path, e.is_dir, is_open, theme);
    let ic = if ignored { color } else { ic.gamma_multiply(0.9) };
    icons::draw(p, icon, icons::center_rect(pos2(x + 16.0, y), 13.0), ic);
    let small = FontId::proportional(11.5);
    let mut right = r.max.x - 8.0;
    if let Some(k) = kind {
        right = p.text(pos2(right, y), Align2::RIGHT_CENTER, k.badge(), FontId::monospace(11.0), k.color(theme)).min.x - 8.0;
    } else if dirty {
        p.circle_filled(pos2(right - 3.0, y), 2.5, c32(theme.palette[3]).gamma_multiply(0.8));
        right -= 14.0;
    }
    let (when, age) = ago(e.mtime);
    let recent = if e.is_dir { 0.0 } else { (1.0 - age / RECENT_SECS).clamp(0.0, 1.0) };
    if recent > 0.0 {
        right = p.text(pos2(right, y), Align2::RIGHT_CENTER, &when, small.clone(), theme.accent.gamma_multiply(recent.max(0.4))).min.x - 8.0;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(e.name.clone(), FontId::proportional(13.0), color);
    job.wrap = egui::text::TextWrapping { max_width: (right - x - 27.0).max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = p.layout_job(job);
    let w = g.size().x;
    p.galley(pos2(x + 27.0, y - g.size().y / 2.0), g, color);
    if e.link && right - (x + 27.0 + w) > 18.0 {
        icons::draw(p, Icon::Link, icons::center_rect(pos2(x + 27.0 + w + 9.0, y), 10.0), theme.ink.tertiary);
    }
}

fn entry_tip(ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, e: &Entry) {
    ui.label(crate::launchpad::tilde(&e.path));
    let mut facts = vec![];
    if !e.is_dir {
        facts.push(crate::files::size(e.size));
    }
    let (when, _) = ago(e.mtime);
    if !when.is_empty() {
        facts.push(if when == "now" { "changed just now".into() } else { format!("changed {when} ago") });
    }
    if let Some(k) = snap.git.as_ref().and_then(|g| g.by_path.get(&e.path)) {
        facts.push(k.word().to_lowercase());
    }
    if e.link {
        facts.push(std::fs::read_link(&e.path).map_or("a link".into(), |t| format!("a link to {}", t.display())));
    }
    ui.label(RichText::new(facts.join("  ·  ")).size(12.0).color(theme.ink.secondary));
}

/// What a folder's tree says when it shows nothing: `total` entries, `shown` of them not hidden as ignored.
pub(super) fn empty_note(total: usize, shown: usize) -> Option<&'static str> {
    match (total, shown) {
        (0, 0) => Some("This folder is empty"),
        (_, 0) => Some("Only files git ignores are here. Settings → Files → Hide ignored files shows them."),
        _ => None,
    }
}

// ------------------------------------------------------------------------------------------ search

/// How many files looked at are kept.
const RECENT: usize = 30;

impl Sidebar {
    /// The box searches the project's files too while it is open: have them listed.
    pub fn list_files(&mut self, on: bool) {
        self.box_files = on;
        let files = on || (self.ex.searching && self.open && self.tab == super::Tab::Files);
        if files != self.sent.files {
            self.sent.files = files;
            self.send_watch();
        }
    }

    /// The files it has listed of the project and of the folders beside it: each one's folder, and what is in it.
    pub fn file_lists(&self) -> Vec<(PathBuf, Arc<Vec<PathBuf>>)> {
        let extras = lock(&self.extra_snaps).clone();
        self.snapshot().iter().chain(&extras).filter(|s| !s.all_files.is_empty()).map(|s| (s.root.clone(), s.all_files.clone())).collect()
    }

    /// The files last looked at, then the project's that changed last.
    pub fn recent_files(&self, max: usize) -> Vec<(PathBuf, String)> {
        let snap = self.snapshot();
        let mut changed: Vec<&super::Change> = snap.iter().filter_map(|s| s.git.as_ref()).flat_map(|g| &g.changes).filter(|c| c.mtime.is_some() && !c.rel.ends_with('/')).collect();
        changed.sort_by_key(|c| std::cmp::Reverse(c.mtime));
        let root = snap.as_ref().map(|s| s.root.clone()).unwrap_or_default();
        let mut out: Vec<PathBuf> = Vec::new();
        for p in self.viewed.iter().cloned().chain(changed.iter().map(|c| root.join(&c.rel))) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
        out.truncate(max);
        out.into_iter().map(|p| { let rel = p.strip_prefix(&root).map_or_else(|_| crate::launchpad::tilde(&p), |r| r.display().to_string()); (p, rel) }).collect()
    }

    /// Remembers that the file was looked at.
    pub(super) fn note_viewed(&mut self, path: &Path) {
        self.viewed.retain(|p| p != path);
        self.viewed.insert(0, path.to_path_buf());
        self.viewed.truncate(RECENT);
    }
}

/// The files of the project at `root` that match `query`, the best first: each with its path from there and the characters
/// that match.
pub fn find_files(query: &str, root: &Path, files: &[PathBuf]) -> Vec<(PathBuf, String, Vec<usize>)> {
    search_in(query, &[(root, files)]).into_iter().map(|h| (h.path, h.rel, h.at)).collect()
}

pub(super) fn search(query: &str, lists: &[&Snapshot]) -> Vec<Hit> {
    search_in(query, &lists.iter().map(|s| (s.root.as_path(), s.all_files.as_slice())).collect::<Vec<_>>())
}

/// The files that match `query`, the best first. Each word of it has to be in the path.
fn search_in(query: &str, lists: &[(&Path, &[PathBuf])]) -> Vec<Hit> {
    let words: Vec<Vec<char>> = query.split_whitespace().map(|w| w.chars().map(fold).collect()).collect();
    if words.is_empty() {
        return vec![];
    }
    let mut seen = HashSet::new();
    let mut found: Vec<(i32, String, &PathBuf, Vec<usize>)> = vec![];
    for (k, &(root, files)) in lists.iter().enumerate() {
        for p in files {
            let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy();
            // (Which folder it is in, for those of another one than the project.)
            let rel = if k == 0 { rel.into_owned() } else { format!("{}/{rel}", file_name(root)) };
            if let Some((score, at)) = score(&words, &rel) {
                // The project's own files come before those of the folders beside it, but for a much better match.
                let score = if k == 0 { score } else { score - 500 * words.len() as i32 };
                if lists.len() == 1 || seen.insert(p) {
                    found.push((score, rel, p, at));
                }
            }
        }
    }
    let best = |a: &(i32, String, &PathBuf, Vec<usize>), b: &(i32, String, &PathBuf, Vec<usize>)| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())).then_with(|| a.1.cmp(&b.1));
    if found.len() > MAX_HITS {
        found.select_nth_unstable_by(MAX_HITS, best);
        found.truncate(MAX_HITS);
    }
    found.sort_by(best);
    found.into_iter().map(|(_, rel, p, at)| Hit { path: p.clone(), rel, at }).collect()
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// How well `words` match `rel`, and the characters that do: best the name's start, then in the name, then in the folders,
/// then letters of it in order ("apprs" finds `app.rs`).
fn score(words: &[Vec<char>], rel: &str) -> Option<(i32, Vec<usize>)> {
    let cs: Vec<char> = rel.chars().map(fold).collect();
    let name = cs.iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
    let starts = |i: usize| i == 0 || !cs[i - 1].is_alphanumeric();
    let (mut total, mut at) = (0, vec![]);
    for w in words {
        let find = |from: usize, to: usize| (from..(to + 1).saturating_sub(w.len())).filter(|&i| cs[i..i + w.len()] == w[..]).max_by_key(|&i| (starts(i), std::cmp::Reverse(i)));
        if let Some(i) = find(name, cs.len()) {
            let whole = i == name && (i + w.len() == cs.len() || cs[i + w.len()] == '.');
            total += 1000 + if i == name { 200 } else if starts(i) { 100 } else { 0 } + if whole { 200 } else { 0 };
            at.extend(i..i + w.len());
        } else if let Some(i) = find(0, cs.len()) {
            total += 500 + if starts(i) { 100 } else { 0 };
            at.extend(i..i + w.len());
        } else {
            // In the name alone if it can be, since that is what one abbreviates.
            let letters = |mut i: usize| {
                let (mut got, mut points) = (vec![], 0);
                for &c in w {
                    let j = (i..cs.len()).find(|&j| cs[j] == c)?;
                    points += if starts(j) { 12 } else if j == i { 6 } else { -((j - i) as i32).min(6) };
                    got.push(j);
                    i = j + 1;
                }
                Some((points, got))
            };
            let (points, got) = letters(name).map(|(p, g)| (p + 100, g)).or_else(|| letters(0))?;
            // Letters strewn about a long path say nothing.
            if w.len() < 2 || points < 0 {
                return None;
            }
            total += 100 + points;
            at.extend(got);
        }
    }
    at.sort_unstable();
    at.dedup();
    Some((total - cs.len() as i32 / 4, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(root: &str, files: &[&str]) -> Snapshot {
        Snapshot { dir: root.into(), root: root.into(), git: None, tree: HashMap::new(), all_files: Arc::new(files.iter().map(|f| Path::new(root).join(f)).collect()) }
    }

    fn names(q: &str, s: &[&Snapshot]) -> Vec<String> {
        search(q, s).into_iter().map(|h| h.rel).collect()
    }

    #[test]
    fn the_best_match_comes_first() {
        let s = snap("/p", &["docs/app-notes.md", "src/app/panes.rs", "src/app.rs", "src/wrapper.rs", "tests/app.rs/x.txt", "src/a/p/p/zzz.c"]);
        let hits = names("app", &[&s]);
        assert_eq!(hits[..2], ["src/app.rs", "docs/app-notes.md"]);
        assert!(hits.contains(&"src/wrapper.rs".into()) && hits.contains(&"src/app/panes.rs".into()));
        // Words in any order, letters in order, capitals or not.
        assert_eq!(names("panes src", &[&s]), ["src/app/panes.rs"]);
        assert_eq!(names("PNS", &[&s])[0], "src/app/panes.rs");
        assert_eq!(names("apprs", &[&s])[0], "src/app.rs");
        assert!(names("qqq", &[&s]).is_empty() && names("  ", &[&s]).is_empty());
        assert_eq!(search("panes", &[&s])[0].at, (8..13).collect::<Vec<_>>());
    }

    #[test]
    fn a_better_match_after_thousands_of_others_is_found() {
        let mut files: Vec<String> = (0..6000).map(|i| format!("gen/main_{i}/helper_main_{i}.txt")).collect();
        files.push("src/main.rs".into());
        let s = snap("/p", &files.iter().map(String::as_str).collect::<Vec<_>>());
        let hits = names("main", &[&s]);
        assert_eq!((hits[0].as_str(), hits.len()), ("src/main.rs", MAX_HITS));
    }

    #[test]
    fn an_extra_folders_files_say_which_folder() {
        let (a, b) = (snap("/p", &["x.rs"]), snap("/q/lib", &["x.rs"]));
        assert_eq!(names("x", &[&a, &b]), ["x.rs", "lib/x.rs"]);
        // A folder inside the project lists its files once.
        let inner = snap("/p/sub", &["y.rs"]);
        let outer = snap("/p", &["sub/y.rs"]);
        assert_eq!(names("y", &[&outer, &inner]), ["sub/y.rs"]);
    }

    /// The panel in a window, driven by real input, on a folder of its own.
    struct Rig {
        ctx: egui::Context,
        sb: Sidebar,
        cfg: crate::config::Config,
        dir: PathBuf,
        acts: Vec<UiAction>,
        mods: egui::Modifiers,
        hovered: Vec<PathBuf>,
        dropped: Vec<PathBuf>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Rig {
        fn new(name: &str, files: &[&str]) -> Self {
            let dir = std::env::temp_dir().join(format!("s-term-rig-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let dir = dir.canonicalize().unwrap();
            for f in files {
                let p = dir.join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, f).unwrap();
            }
            let ctx = egui::Context::default();
            // The app's own spacing.
            Theme::preset("graphite").apply_visuals(&ctx);
            let mut sb = Sidebar::new(ctx.clone());
            sb.show_view(Tab::Files);
            sb.follow(Some(dir.clone()));
            let mut r = Rig { ctx, sb, cfg: Default::default(), dir, acts: vec![], mods: Default::default(), hovered: vec![], dropped: vec![] };
            r.until("the first snapshot", |r| r.sb.snapshot().is_some());
            for _ in 0..4 {
                r.frame(vec![]);
            }
            r
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
                events,
                modifiers: self.mods,
                hovered_files: self.hovered.iter().map(|p| egui::HoveredFile { path: Some(p.clone()), ..Default::default() }).collect(),
                dropped_files: std::mem::take(&mut self.dropped).into_iter().map(|p| egui::DroppedFile { path: Some(p), ..Default::default() }).collect(),
                ..Default::default()
            };
            let theme = Theme::preset("graphite");
            let Rig { ctx, sb, cfg, acts, .. } = self;
            let _ = ctx.run(input, |ctx| {
                sb.begin(ctx, &theme, cfg);
                egui::SidePanel::left("s-term-sidebar").default_width(340.0).show(ctx, |ui| sb.panel_ui(ui, &theme, cfg, &Default::default(), &Default::default(), acts));
                sb.end(ctx, acts);
            });
        }

        fn until(&mut self, what: &str, f: impl Fn(&Rig) -> bool) {
            let t0 = Instant::now();
            while !f(self) {
                assert!(t0.elapsed() < Duration::from_secs(10), "never: {what}");
                std::thread::sleep(Duration::from_millis(15));
                self.frame(vec![]);
            }
        }

        fn row(&self, rel: &str) -> egui::Pos2 {
            self.ctx.read_response(Id::new(("s-term-tree", &self.dir.join(rel))).with("row")).unwrap_or_else(|| panic!("no row for {rel}")).rect.center()
        }

        fn has(&self, rel: &str) -> bool {
            self.ctx.read_response(Id::new(("s-term-tree", &self.dir.join(rel))).with("row")).is_some()
        }

        fn button(&mut self, pos: egui::Pos2, pressed: bool) {
            let e = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: self.mods };
            self.frame(vec![e]);
        }

        fn to(&mut self, pos: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
        }

        fn click(&mut self, rel: &str) {
            let p = self.row(rel);
            self.to(p);
            self.button(p, true);
            self.button(p, false);
            self.frame(vec![]);
        }

        /// Presses on a row and drags it to `to`, still holding it.
        fn drag(&mut self, rel: &str, to: egui::Pos2) {
            let from = self.row(rel);
            self.to(from);
            self.button(from, true);
            for i in 1..=8 {
                self.to(from + (to - from) * (i as f32 / 8.0));
            }
        }

        fn key(&mut self, key: egui::Key) {
            for pressed in [true, false] {
                let e = egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: self.mods };
                self.frame(vec![e]);
            }
        }

        fn text(&mut self, s: &str) {
            self.frame(vec![egui::Event::Text(s.into())]);
        }

        fn there(&self, rel: &str) -> bool {
            self.dir.join(rel).exists()
        }
    }

    #[test]
    fn a_file_let_go_on_a_folder_moves_there_and_back() {
        let mut r = Rig::new("move", &["docs/a.md", "notes.txt"]);
        let docs = r.row("docs");
        r.drag("notes.txt", docs);
        assert_eq!(r.sb.drop_dir(), Some(r.dir.join("docs").as_path()));
        r.button(docs, false);
        r.until("it moves", |r| r.there("docs/notes.txt") && !r.there("notes.txt") && r.sb.ex.notice.is_some());
        assert!(r.sb.dragging().is_none() && !r.acts.iter().any(|a| matches!(a, UiAction::Drop(..))));
        // The folder opens on it, and it is the one picked.
        r.until("its row shows", |r| r.has("docs/notes.txt"));
        assert_eq!(r.sb.ex.selected, [r.dir.join("docs/notes.txt")]);
        let undo = r.sb.ex.notice.as_mut().unwrap().done.undo.take().unwrap();
        r.sb.run(Op::Undo(undo));
        r.until("it is back", |r| r.there("notes.txt") && !r.there("docs/notes.txt"));
    }

    #[test]
    fn a_drop_where_the_file_already_is_does_nothing() {
        let mut r = Rig::new("noop", &["docs/a.md", "b.txt", "notes.txt"]);
        let b = r.row("b.txt");
        r.drag("notes.txt", b);
        assert_eq!(r.sb.drop_dir(), None);
        r.button(b, false);
        // Nor does a folder on itself.
        let docs = r.row("docs");
        r.drag("docs", docs + vec2(9.0, 0.0));
        assert_eq!(r.sb.drop_dir(), None);
        r.button(docs, false);
        assert!(r.sb.ex.busy == 0 && r.there("notes.txt") && r.there("docs/a.md"));
    }

    #[test]
    fn esc_lets_go_of_a_drag() {
        let mut r = Rig::new("esc", &["docs/a.md", "notes.txt"]);
        let docs = r.row("docs");
        r.drag("notes.txt", docs);
        assert!(r.sb.cancel_drag());
        r.button(docs, false);
        assert!(r.sb.ex.busy == 0 && r.there("notes.txt") && !r.sb.cancel_drag());
    }

    #[test]
    fn files_from_another_program_are_copied_into_the_folder_under_them() {
        let mut r = Rig::new("in", &["docs/a.md", "b.txt"]);
        let other = Rig::new("in-src", &["photo.png"]);
        let docs = r.row("docs");
        r.hovered = vec![other.dir.join("photo.png")];
        r.to(docs);
        assert_eq!(r.sb.drop_dir(), Some(r.dir.join("docs").as_path()));
        // Over a file: the folder that file is in.
        let b = r.row("b.txt");
        r.to(b);
        assert_eq!(r.sb.drop_dir(), Some(r.dir.as_path()));
        // Past the panel: none of its folders.
        r.to(pos2(900.0, 300.0));
        assert_eq!(r.sb.drop_dir(), None);
        (r.dropped, r.hovered) = (std::mem::take(&mut r.hovered), vec![]);
        r.to(docs);
        let dir = r.sb.drop_dir().map(Path::to_path_buf).expect("a folder on the frame of the drop");
        r.sb.copy_in(vec![other.dir.join("photo.png")], dir);
        r.until("it is copied", |r| r.there("docs/photo.png"));
        assert!(other.there("photo.png"));
    }

    #[test]
    fn a_drag_that_left_the_window_can_come_back() {
        let mut r = Rig::new("out", &["docs/a.md", "notes.txt"]);
        r.drag("notes.txt", pos2(1199.0, 300.0));
        r.sb.drag_went_out();
        assert!(r.sb.dragging().is_none());
        // egui is told of a release the compositor kept: nothing is dropped by it.
        r.button(pos2(1199.0, 300.0), false);
        assert!(!r.acts.iter().any(|a| matches!(a, UiAction::Drop(..))));
        let docs = r.row("docs");
        r.sb.drag_over(true, None);
        r.to(docs);
        assert!(r.sb.dragging().is_some() && r.sb.drop_dir().is_some());
        r.sb.drag_over(true, Some(docs));
        r.to(docs);
        r.sb.drag_ended();
        r.until("it moves", |r| r.there("docs/notes.txt") && !r.there("notes.txt"));
        assert!(r.sb.dragging().is_none());
        // Let go elsewhere: over.
        r.until("the row", |r| r.has("docs/notes.txt"));
        r.drag("docs/notes.txt", pos2(1199.0, 300.0));
        r.sb.drag_went_out();
        r.button(pos2(1199.0, 300.0), false);
        r.sb.drag_ended();
        assert!(r.sb.drag.is_none());
    }

    #[test]
    fn several_rows_are_picked_and_dragged_together() {
        let mut r = Rig::new("many", &["a.txt", "b.txt", "c.txt", "d.txt"]);
        r.click("a.txt");
        r.mods = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
        r.click("c.txt");
        r.mods = Default::default();
        r.drag("c.txt", pos2(900.0, 300.0));
        r.button(pos2(900.0, 300.0), false);
        let dropped = |r: &Rig| r.acts.iter().rev().find_map(|a| if let UiAction::Drop(p, _) = a { Some(p.clone()) } else { None });
        assert_eq!(dropped(&r), Some(vec![r.dir.join("a.txt"), r.dir.join("c.txt")]));
        // Shift takes all from the last one picked, and a row that isn't picked goes alone.
        r.mods = egui::Modifiers::SHIFT;
        r.click("b.txt");
        assert_eq!(r.sb.ex.selected, [r.dir.join("b.txt"), r.dir.join("c.txt")]);
        r.mods = Default::default();
        r.drag("d.txt", pos2(900.0, 300.0));
        r.button(pos2(900.0, 300.0), false);
        assert_eq!(dropped(&r), Some(vec![r.dir.join("d.txt")]));
    }

    #[test]
    fn a_new_name_is_typed_in_the_tree() {
        let mut r = Rig::new("new", &["docs/a.md", "notes.txt"]);
        let docs = r.dir.join("docs");
        r.sb.start_edit(EditKind::NewFile(docs));
        r.frame(vec![]);
        r.frame(vec![]);
        assert!(r.sb.typing(), "the keys are the field's, not the shell's");
        r.text("sub/b.md");
        r.key(egui::Key::Enter);
        r.until("the file", |r| r.there("docs/sub/b.md"));
        r.until("its row", |r| r.has("docs/sub/b.md"));
        // Renaming starts on the name alone, so that its extension stays.
        let notes = r.dir.join("notes.txt");
        r.sb.start_edit(EditKind::Rename(notes));
        r.frame(vec![]);
        r.frame(vec![]);
        r.text("todo");
        r.key(egui::Key::Enter);
        r.until("the new name", |r| r.there("todo.txt") && !r.there("notes.txt") && r.sb.ex.busy == 0);
        // Esc gives up.
        r.until("the new row", |r| r.has("todo.txt"));
        let todo = r.dir.join("todo.txt");
        r.sb.start_edit(EditKind::Rename(todo));
        r.frame(vec![]);
        r.frame(vec![]);
        r.text("x");
        r.key(egui::Key::Escape);
        r.frame(vec![]);
        assert!(r.sb.ex.edit.is_none() && !r.sb.typing() && r.there("todo.txt") && r.sb.ex.busy == 0);
    }

    #[test]
    fn the_search_is_used_from_the_keyboard() {
        let mut r = Rig::new("find", &["src/panes.rs", "src/app/panel.rs", "docs/pan.md"]);
        let panel = |r: &Rig| egui::containers::panel::PanelState::load(&r.ctx, Id::new("s-term-sidebar")).unwrap().rect.width();
        let before = panel(&r);
        r.sb.go_to_file();
        r.frame(vec![]);
        r.frame(vec![]);
        assert!(r.sb.typing());
        r.text("pan");
        r.until("the matches", |r| r.sb.ex.hits.len() == 3);
        assert_eq!(r.sb.ex.hits[0].rel, "docs/pan.md");
        for _ in 0..20 {
            r.frame(vec![]);
        }
        assert_eq!(panel(&r), before, "the panel grows with the field");
        r.key(egui::Key::ArrowDown);
        assert_eq!(r.sb.ex.at, 1);
        let second = r.sb.ex.hits[1].path.clone();
        r.mods = egui::Modifiers::SHIFT;
        r.key(egui::Key::Enter);
        r.mods = Default::default();
        let rel = second.strip_prefix(&r.dir).unwrap().to_string_lossy().into_owned();
        assert!(r.acts.iter().any(|a| matches!(a, UiAction::Insert(t) if *t == format!("{rel} "))));
        r.sb.go_to_file();
        r.frame(vec![]);
        r.frame(vec![]);
        r.key(egui::Key::Enter);
        assert!(r.sb.viewer_active() && !r.sb.typing());
    }

    #[test]
    fn reveal_opens_the_way_to_a_file() {
        let mut r = Rig::new("reveal", &["a/b/c/deep.txt", "z.txt"]);
        assert!(!r.has("a/b/c/deep.txt"));
        let p = r.dir.join("a/b/c/deep.txt");
        r.sb.reveal(&p);
        r.until("its row", |r| r.has("a/b/c/deep.txt") && r.sb.ex.lit.is_some());
        assert_eq!(r.sb.ex.selected, [p]);
        // Somewhere else altogether: the Explorer goes there.
        let other = Rig::new("reveal-other", &["x/there.txt"]);
        r.sb.reveal(&other.dir.join("x/there.txt"));
        r.until("the other folder", |r| r.ctx.read_response(Id::new(("s-term-tree", &other.dir.join("x/there.txt"))).with("row")).is_some());
    }
}
