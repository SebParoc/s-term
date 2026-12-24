//! Terminal panes: animated layout, mouse handling and painting.

use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::CursorShape;
use egui::{pos2, vec2, Color32, CursorIcon, FontId, Id, Pos2, Rect, Rounding, Stroke, Vec2};

use super::blocks::BlockAct;
use super::{STerm, CLICK_DRAG, DRAG};
use crate::commands::{self, View};
use crate::config::{CursorStyle, PaneHeaders};
use crate::icons::{self, Icon};
use crate::input;
use crate::layout::{Divider, Orientation};
use crate::pane::{GridSize, Pane, Press};
use crate::render;
use crate::theme::{lerp_color, lerp_rect};

/// A pane's header: who is there, where it works, what it does.
const HEADER_H: f32 = 34.0;
/// Panes meet at a hairline: the gap between them shows the line colour under them.
pub(super) const GAP: f32 = 1.0;
/// The text's distance from a pane's sides, and from its header and bottom.
const PAD: Vec2 = vec2(12.0, 8.0);
/// What a pane needs beside its columns.
pub(super) const SIDES: f32 = 2.0 * PAD.x;
/// The name's part of a header that nothing at its right may take.
const NAME_MIN: f32 = 120.0;
/// The corners of the panes' area (the panes are flush inside it).
const ROUND: f32 = 10.0;
/// Exponential smoothing rates (1/s): higher = snappier.
const LAYOUT_SPEED: f32 = 16.0;
const CURSOR_SPEED: f32 = 38.0;
/// The cursor's trailing edge, slower than the head so moves leave a short smear.
const CURSOR_TAIL_SPEED: f32 = 18.0;
const TAB_FADE_SECS: f32 = 0.15;
/// Lines per second a selection dragged past the top or bottom of the text scrolls: the minimum, how much more for
/// each line's height further out, and the cap.
const EDGE_SCROLL_MIN: f32 = 10.0;
const EDGE_SCROLL_PER_CELL: f32 = 6.0;
const EDGE_SCROLL_MAX: f32 = 200.0;

fn grid_point(pos: Pos2, origin: Pos2, cell: Vec2, size: GridSize, view: &View) -> (Point, Side) {
    let x = ((pos.x - origin.x) / cell.x).max(0.0);
    let y = ((pos.y - origin.y) / cell.y).max(0.0);
    let col = (x as usize).min(size.cols.saturating_sub(1));
    let row = (y as usize).min(size.rows.saturating_sub(1));
    let side = if x.fract() > 0.5 { Side::Right } else { Side::Left };
    (Point::new(Line(view.line(row)), Column(col)), side)
}

/// The (column, row) on screen under `pos`, clamped to the grid so a drag past the pane's edge stays on it.
fn cell_at(pos: Pos2, origin: Pos2, cell: Vec2, size: GridSize) -> (usize, usize) {
    let col = (((pos.x - origin.x) / cell.x).max(0.0) as usize).min(size.cols.saturating_sub(1));
    let row = (((pos.y - origin.y) / cell.y).max(0.0) as usize).min(size.rows.saturating_sub(1));
    (col, row)
}

/// `s` cut with "…" after `max` characters.
pub(super) fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max).chain(['…']).collect() }
}

/// Splits a pane rect into (header, body, terminal text area).
fn pane_parts(r: Rect, header_h: f32) -> (Rect, Rect, Rect) {
    let header = Rect::from_min_size(r.min, vec2(r.width(), header_h));
    let body = Rect::from_min_max(pos2(r.min.x, header.max.y), r.max);
    (header, body, body.shrink2(PAD))
}

/// How long a pane's size must be the same before its program is told, when it changed several times in a row.
const SETTLED: std::time::Duration = std::time::Duration::from_millis(120);

/// With a phone's size a pane may have more rows than there is room for. The ones with the cursor show, so this much of it is
/// above `inner`.
fn rows_above(pane: &Pane, inner: Rect, cell: egui::Vec2) -> f32 {
    let fits = grid_of(inner, cell).rows;
    if !pane.on_phone() || pane.size.rows <= fits {
        return 0.0;
    }
    let row = pane.term.lock().grid().cursor.point.line.0.max(0) as usize;
    (row + 1).saturating_sub(fits) as f32 * cell.y
}

/// How many cells fit in `inner`.
fn grid_of(inner: Rect, cell: egui::Vec2) -> GridSize {
    GridSize { cols: ((inner.width() / cell.x).floor() as usize).max(2), rows: ((inner.height() / cell.y).floor() as usize).max(1) }
}

impl STerm {
    /// Where the tab's panes are, for the keys that go from one to the next. Beside Review, with no room for them all, the
    /// others keep their places in the layout.
    pub(super) fn spread(&self) -> Vec<(crate::pane::PaneId, Rect)> {
        let Some(tab) = self.tab().filter(|_| self.stage.review && !self.stage.whole) else { return self.rects.clone() };
        let mut out = Vec::new();
        tab.root.layout(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0)), GAP, &mut out, &mut Vec::new(), &mut Vec::new());
        out
    }

    /// Where pane `id`'s text is on screen: what it has under its header, and where the first cell begins.
    pub(super) fn text_place(&self, id: crate::pane::PaneId, ppp: f32) -> Option<(Rect, Pos2)> {
        let (_, body, inner) = pane_parts(*self.anim_rects.get(&id)?, self.stage.header);
        let above = self.panes.get(&id).map_or(0.0, |p| rows_above(p, inner, self.cell));
        Some((body, pos2((inner.min.x * ppp).round() / ppp, (inner.min.y * ppp).round() / ppp - above)))
    }

    /// How many cells pane `id` will have in a tab laid out as `root`, before it is drawn there for the first time.
    pub(super) fn size_in(&self, root: &crate::layout::Node, id: crate::pane::PaneId) -> GridSize {
        let mut at = Vec::new();
        if self.central.is_positive() && self.cell.x > 0.0 && self.cell.y > 0.0 {
            root.layout(self.central, GAP, &mut at, &mut Vec::new(), &mut Vec::new());
        }
        let header = match self.config.pane_headers {
            PaneHeaders::Always => HEADER_H,
            PaneHeaders::Splits if at.len() > 1 => HEADER_H,
            _ => 0.0,
        };
        at.iter().find(|p| p.0 == id).map_or(GridSize { cols: 80, rows: 24 }, |(_, r)| grid_of(pane_parts(*r, header).2, self.cell))
    }

    /// No pane shows: something else has the stage's `body`. They keep their size, and nothing finds them under the pointer.
    pub(super) fn no_panes(&mut self, body: Rect) {
        self.central = body;
        self.rects.clear();
        self.stage.peeks.clear();
        self.dragging_divider = false;
        self.hover_link = None;
    }

    pub(super) fn panes_ui(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        self.central = full;
        if ui.input(|i| i.pointer.secondary_clicked()) {
            self.menu_tabs = self.other_tabs();
        }
        let area = full;
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let Some(tab) = self.tabs.get(self.active) else { return };
        let anim = self.config.animations;

        let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 1.0 / 30.0);
        let k = if anim { 1.0 - (-dt * LAYOUT_SPEED).exp() } else { 1.0 };
        let glide = self.config.cursor_glide && anim;
        let cursor_k = if glide { 1.0 - (-dt * CURSOR_SPEED).exp() } else { 1.0 };
        let cursor_tail_k = if glide { 1.0 - (-dt * CURSOR_TAIL_SPEED).exp() } else { 1.0 };
        let time = ctx.input(|i| i.time);
        for p in self.panes.values() {
            p.status.pictures().tidy(time);
        }
        let blink = self.config.cursor_blink && ctx.input(|i| i.focused);
        let mut next_frame = f32::INFINITY;

        let mut targets = Vec::new();
        let mut dividers: Vec<Divider> = Vec::new();
        // Beside Review or a file, without the room for the layout as it is.
        let review = self.stage.review && !self.stage.whole;
        let mut all = Vec::new();
        tab.root.leaves(&mut all);
        self.stage.peeks.clear();
        match tab.zoomed {
            // The pane it is about, and the others as strips under it (`peeks.rs`): the split tree stays as it is, and only
            // that one is resized.
            _ if review => {
                super::peeks::settle(&mut self.stage.slots, self.stage.beside, tab.focus, &all);
                let others = if tab.zoomed.is_none() { all.len().saturating_sub(1) } else { 0 };
                let (n, lines) = super::peeks::share(area.height(), others, self.cell.y);
                let (big, strips) = super::peeks::places(area, n, lines, self.cell.y);
                self.stage.peeks = self.stage.slots.iter().copied().zip(strips).collect();
                targets.push((tab.focus, big));
            }
            Some(z) if self.panes.contains_key(&z) => targets.push((z, area)),
            _ => tab.root.layout(area, GAP, &mut targets, &mut dividers, &mut Vec::new()),
        }
        let focus = tab.focus;
        let broadcast = tab.broadcast;
        let splits = !matches!(tab.root, crate::layout::Node::Leaf(_));
        let multi = targets.len() > 1 || !self.stage.peeks.is_empty();
        // The panes that are out of view, which the header counts (with strips, the last one's does).
        let hidden = if review && tab.zoomed.is_none() && self.stage.peeks.is_empty() { all.len().saturating_sub(1) } else { 0 };
        let header_h = match self.config.pane_headers {
            PaneHeaders::Always => HEADER_H,
            PaneHeaders::Splits if multi || hidden > 0 => HEADER_H,
            _ => 0.0,
        };
        self.stage.header = header_h;
        // Where the stage says the panes work: a header says it only of a pane that works somewhere else.
        let place = self.idents.by_pane.get(&focus).and_then(|w| w.where_());

        // Window resizes, divider drags and tab switches follow exactly; split/close/zoom glide, and so does the pane that
        // stays when Review comes or goes. Another pane beside Review is simply there.
        let switched = self.active != self.last_active;
        let other = review && !self.stage.turned && self.stage.beside != Some(focus);
        let snap = (area != self.last_area && !self.stage.turned) || self.dragging_divider || switched || other;
        self.stage.beside = review.then_some(focus);
        if switched && anim {
            self.tab_fade = 1.0;
        }
        self.last_area = area;
        self.last_active = self.active;

        let mut animating = false;
        let mut shown = Vec::with_capacity(targets.len());
        for &(id, target) in &targets {
            let start = match self.spawn_from.remove(&id) {
                Some(Orientation::SideBySide) => Rect::from_min_max(pos2(target.max.x, target.min.y), target.max),
                Some(Orientation::Stacked) => Rect::from_min_max(pos2(target.min.x, target.max.y), target.max),
                None => target,
            };
            let cur = self.anim_rects.get(&id).copied().unwrap_or(start);
            let mut r = if snap { target } else { lerp_rect(cur, target, k) };
            if (r.min - target.min).length() + (r.max - target.max).length() < 0.5 {
                r = target;
            } else {
                animating = true;
            }
            self.anim_rects.insert(id, r);
            shown.push((id, target, r));
        }
        let panes = &self.panes;
        self.anim_rects.retain(|id, _| panes.contains_key(id));

        // A file is being dragged from the side panel (or the desktop): highlight the pane under the pointer.
        let os_drag = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let drop_pos = if self.sidebar.dragging().is_some() || os_drag { ctx.pointer_latest_pos() } else { None };
        // A single folder dropped on a pane at an empty shell prompt cds there (see `drop_paths`).
        let drag_dir = match self.sidebar.dragging() {
            Some(p) => matches!(p, [d] if d.is_dir()),
            None => ctx.input(|i| matches!(&i.raw.hovered_files[..], [f] if f.path.as_ref().is_some_and(|p| p.is_dir()))),
        };
        let theme = &self.theme;
        let cell = self.cell;
        let painter = ui.painter().clone();

        let mut new_focus = None;
        // egui turns Shift+wheel into horizontal scrolling; here it's still vertical (it bypasses mouse reporting).
        let scroll_y = ui.input(|i| if i.modifiers.shift { i.smooth_scroll_delta.x } else { i.smooth_scroll_delta.y }) * self.config.scroll_speed;
        let cursor_shape = match self.config.cursor_style {
            CursorStyle::App => None,
            CursorStyle::Block => Some(CursorShape::Block),
            CursorStyle::Beam => Some(CursorShape::Beam),
            CursorStyle::Underline => Some(CursorShape::Underline),
        };
        let press_origin = ui.input(|i| i.pointer.press_origin());
        let snap_px = |p: Pos2| pos2((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp);
        let mut copy_text = None;
        // A selection just made (the primary selection), and a pane middle-clicked to paste it into.
        let mut selected_text = None;
        let mut middle_paste = None;
        let mut open_link: Option<crate::links::LinkTarget> = None;
        let mut link_hint: Option<(Rect, String)> = None;
        let mut ctx_action: Option<(crate::pane::PaneId, &'static str)> = None;
        let mut link_acts: Vec<crate::sidebar::UiAction> = vec![];
        let mut block: Option<(crate::pane::PaneId, BlockAct)> = None;
        let mut started: Option<(crate::pane::PaneId, super::start::StartAct)> = None;
        // A header that was dragged, and a pane sent to a tab: another one, or (None) one of its own.
        let mut grabbed = None;
        let mut to_tab: Option<(crate::pane::PaneId, Option<crate::pane::PaneId>)> = None;
        // The panes nothing was typed in yet, which show what one could do there.
        let mut fresh: Vec<crate::pane::PaneId> = vec![];
        let mut unhide = false;
        let (box_keys, dialog, asks) = (self.keys_for("palette"), self.hist.offer.is_some(), self.can_ask());
        let modal = self.modal_open();
        let ctrl_held = ui.input(|i| i.modifiers.ctrl && !i.modifiers.alt);
        if !ctrl_held || modal {
            self.hover_link = None;
        }

        // The line colour under the flush panes shows in the gaps between them.
        painter.rect_filled(area, ROUND, self.look.hair);
        let usage = self.sidebar.usage.snapshot();
        let now = crate::history::now();
        let roster = self.stage.roster;
        for &(id, target, r) in &shown {
            let Some(pane) = self.panes.get_mut(&id) else { continue };
            let focused = id == focus;

            // The PTY is sized from the final layout, so it doesn't reflow on every animation frame.
            let (_, _, target_inner) = pane_parts(target, header_h);
            // While an edge is dragged the size changes with every frame, and each time a shell would draw its prompt again, over
            // what is left of a wrapped one: it hears of the first change at once, and then of where it ends.
            let want = grid_of(target_inner, cell);
            let was = *self.sizing.get(&id).unwrap_or(&(want, std::time::Instant::now(), true));
            let (_, at, first) = if was.0 == want { was } else { (want, std::time::Instant::now(), was.1.elapsed() > SETTLED * 2) };
            self.sizing.insert(id, (want, at, first));
            // (Before its first prompt it hears of each at once: nothing is drawn yet that would be drawn again.)
            let starting = pane.status.log().last() == 0;
            if first || starting || at.elapsed() >= SETTLED || pane.size == want {
                pane.resize(want, cell);
            } else {
                ctx.request_repaint_after(SETTLED);
            }
            let size = pane.size;
            // Which lines are in which rows: with folded outputs, not simply the last ones.
            let newest = pane.status.log().last();
            pane.marks.read(&pane.term.lock(), pane.output, newest, false);

            let (header, body, inner) = pane_parts(r, header_h);
            let origin = snap_px(inner.min) - vec2(0.0, rows_above(pane, inner, cell));

            // ---- mouse
            let resp = ui.interact(r, Id::new(("s-term-pane", id)), CLICK_DRAG);
            let mut hovered_link: Option<crate::links::LinkMatch> = None;
            if ctrl_held && !modal && pane.press.is_none_or(|p| matches!(p, Press::Link)) {
                if let Some(pos) = resp.hover_pos().or(resp.interact_pointer_pos()).filter(|p| body.contains(*p)) {
                    let term = pane.term.lock();
                    let view = View::of(&term, pane.marks.folds());
                    let (pt, _) = grid_point(pos, origin, cell, size, &view);
                    let cached = self.hover_link.as_ref().filter(|(pid, cpt, _)| *pid == id && *cpt == pt);
                    hovered_link = match cached {
                        Some((_, _, m)) => m.clone(),
                        None => {
                            let cwd = pane.cwd();
                            let found = crate::links::link_at(&term, pt, cwd.as_deref());
                            self.hover_link = Some((id, pt, found.clone()));
                            found
                        }
                    };
                }
            }
            // The header is what a pane is moved by (`moving.rs`), when there is another one to move it to.
            let on_header = |p: Pos2| header_h > 0.0 && header.contains(p);
            let movable = multi && !review;
            if resp.hovered() {
                let over = resp.hover_pos().is_some_and(on_header);
                ctx.set_cursor_icon(if hovered_link.is_some() { CursorIcon::PointingHand } else if !over { CursorIcon::Text } else if movable { CursorIcon::Grab } else { CursorIcon::Default });
            }
            if movable && resp.drag_started_by(egui::PointerButton::Primary) && press_origin.is_some_and(on_header) {
                grabbed = Some(id);
            }
            if let Some(l) = &hovered_link {
                let verb = match l.target {
                    crate::links::LinkTarget::Url(_) => "Open",
                    crate::links::LinkTarget::File { .. } => "View",
                    crate::links::LinkTarget::Dir(_) => "Show",
                };
                link_hint = Some((body, format!("{verb} {}", l.display)));
            }
            if resp.clicked() || resp.drag_started() {
                new_focus = Some(id);
            }
            {
                let term = pane.term.lock();
                let mode = *term.mode();
                let mods = ui.input(|i| i.modifiers);
                let sgr = input::MouseEnc::of(mode);
                let app_mouse = mode.intersects(TermMode::MOUSE_MODE);
                let view = View::of(&term, pane.marks.folds());
                let at = |pos| grid_point(pos, origin, cell, size, &view);
                // Bytes for the program, written once the terminal is unlocked.
                let mut out = Vec::new();
                let down = resp.is_pointer_button_down_on();
                let has_sel = term.selection.is_some();

                // Right-click context menu when the foreground app isn't capturing mouse events (or Shift is held).
                let allow_ctx_menu = !app_mouse || mods.shift;
                if resp.secondary_clicked() {
                    let at = resp.interact_pointer_pos().filter(|p| body.contains(*p)).map(|p| at(p).0);
                    self.menu_link = at.and_then(|pt| crate::links::link_at(&term, pt, pane.cwd().as_deref())).map(|l| (id, l.target));
                    self.menu_command = at.filter(|_| !mode.contains(TermMode::ALT_SCREEN)).and_then(|pt| {
                        pane.marks.read_now(&term, pane.output, newest);
                        let p = pane.marks.at(pt.line.0)?;
                        let c = pane.status.log().get(p.n).cloned().filter(|c| c.started.is_some() || c.done())?;
                        Some((id, c, pane.marks.is_folded(p.n)))
                    });
                }
                drop(term);
                if allow_ctx_menu {
                    resp.context_menu(|ui| {
                        let item = |ui: &mut egui::Ui, enabled: bool, label: &str| {
                            let hit = ui.add_enabled(enabled, egui::Button::new(label)).clicked();
                            if hit {
                                ui.close_menu();
                            }
                            hit
                        };
                        if let Some((_, link)) = self.menu_link.as_ref().filter(|(p, _)| *p == id) {
                            link_menu(ui, link, &mut link_acts);
                            ui.separator();
                        }
                        if let Some((_, c, folded)) = self.menu_command.as_ref().filter(|(p, ..)| *p == id) {
                            let name = c.text.as_deref().map_or_else(|| "this command".to_string(), |t| format!("“{}”", short(t, 28)));
                            if item(ui, true, &format!("Copy the output of {name}")) {
                                block = Some((id, BlockAct::Copy(c.n)));
                            }
                            if item(ui, true, if *folded { "Show its output" } else { "Fold its output" }) {
                                block = Some((id, BlockAct::Fold(c.n, !folded)));
                            }
                            if c.text.as_deref().is_some_and(commands::whole) && item(ui, true, "Type it again at the prompt") {
                                block = Some((id, BlockAct::Again(c.n)));
                            }
                            ui.separator();
                        }
                        if item(ui, has_sel, "Copy  (Ctrl+Shift+C)") {
                            ctx_action = Some((id, "copy"));
                        }
                        if item(ui, true, "Paste  (Ctrl+Shift+V)") {
                            ctx_action = Some((id, "paste"));
                        }
                        if item(ui, true, "Copy last command output  (Ctrl+Shift+L)") {
                            ctx_action = Some((id, "copy-last"));
                        }
                        if item(ui, true, "Pick text by its letter  (Ctrl+Shift+Space)") {
                            ctx_action = Some((id, "pick"));
                        }
                        if has_sel && asks && item(ui, true, "Ask S-term about selection  (Ctrl+Shift+A)") {
                            ctx_action = Some((id, "ask-sel"));
                        }
                        ui.separator();
                        if item(ui, true, "Split right  (Ctrl+Shift+E)") {
                            ctx_action = Some((id, "split-r"));
                        }
                        if item(ui, true, "Split down  (Ctrl+Shift+O)") {
                            ctx_action = Some((id, "split-d"));
                        }
                        if item(ui, true, "Find in scrollback…  (Ctrl+Shift+F)") {
                            ctx_action = Some((id, "find"));
                        }
                        if item(ui, true, "Clear scrollback") {
                            ctx_action = Some((id, "clear"));
                        }
                        if splits && item(ui, true, "Move to a new tab") {
                            to_tab = Some((id, None));
                        }
                        if !self.menu_tabs.is_empty() {
                            ui.menu_button("Move to another tab", |ui| {
                                for (tab, name) in &self.menu_tabs {
                                    if item(ui, true, &short(name, 40)) {
                                        to_tab = Some((id, Some(*tab)));
                                    }
                                }
                            });
                        }
                        ui.separator();
                        if item(ui, true, "Close pane  (Ctrl+Shift+W)") {
                            ctx_action = Some((id, "close"));
                        }
                    });
                }
                let mut term = pane.term.lock();

                // Who gets a press is decided when the button goes down. A program that asked for mouse events
                // (Claude Code's fullscreen view, vim, htop...) gets it and does its own selection; Shift keeps it
                // for S-term's selection, which is anchored now so scrolling before the drag can't move it.
                if down && pane.press.is_none() {
                    let pos = press_origin.or(resp.interact_pointer_pos()).unwrap_or(origin);
                    // Presses on the header only focus the pane, and move it: they select nothing.
                    pane.press = Some(if ctrl_held && hovered_link.is_some() && ui.input(|i| i.pointer.primary_down()) && body.contains(pos) {
                        Press::Link
                    } else if app_mouse && !mods.shift && body.contains(pos) {
                        let button = ui.input(|i| if i.pointer.primary_down() { 0 } else if i.pointer.middle_down() { 1 } else { 2 });
                        let (col, row) = cell_at(pos, origin, cell, size);
                        out.extend(input::mouse_report(button | input::mouse_mods(mods), col, row, sgr, true));
                        pane.mouse_cell = Some((col, row));
                        term.selection = None;
                        Press::App { button }
                    } else if ui.input(|i| i.pointer.primary_down()) && !on_header(pos) {
                        let (anchor, side) = at(pos);
                        Press::Select { anchor, side, started: false }
                    } else {
                        // A middle-click the program didn't take pastes the primary selection, as in xterm.
                        if ui.input(|i| i.pointer.middle_down()) && body.contains(pos) {
                            middle_paste = Some(id);
                        }
                        Press::Link
                    });
                }
                let press = pane.press;
                match press {
                    Some(Press::Link) => {
                        if !down && resp.clicked() {
                            open_link = hovered_link.as_ref().map(|l| l.target.clone());
                        }
                    }
                    Some(Press::App { button }) => {
                        // Moves and the release are reported at the nearest cell, even off the pane's edge.
                        let pos = resp.interact_pointer_pos().or(ctx.pointer_latest_pos()).unwrap_or(origin);
                        let here = cell_at(pos, origin, cell, size);
                        if !down {
                            // Not if the program turned mouse reporting off meanwhile (or exited): the shell would get it as typing.
                            if app_mouse {
                                out.extend(input::mouse_report(button | input::mouse_mods(mods), here.0, here.1, sgr, false));
                            }
                        } else if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) && pane.mouse_cell != Some(here) {
                            out.extend(input::mouse_report((button + 32) | input::mouse_mods(mods), here.0, here.1, sgr, true));
                            pane.mouse_cell = Some(here);
                        }
                    }
                    Some(Press::Select { anchor, side, started }) => {
                        if let Some(pos) = resp.interact_pointer_pos() {
                            let (pt, side) = at(pos);
                            if resp.triple_clicked() {
                                term.selection = Some(Selection::new(SelectionType::Lines, pt, side));
                            } else if resp.double_clicked() {
                                term.selection = Some(Selection::new(SelectionType::Semantic, pt, side));
                            } else if resp.clicked() && !started {
                                // In a command being typed, the shell's cursor goes to the click (`commands::click_keys`). Not when
                                // the click only let go of a selection or gave the pane the keyboard, nor where one is typed in
                                // several panes at once. A cursor that is a bar goes to the nearest side of the letter.
                                let selected = term.selection.take().is_some_and(|s| !s.is_empty());
                                if !selected && focused && !broadcast && !modal && mods.is_none() && pane.foreground().1 {
                                    let bar = cursor_shape.unwrap_or(term.cursor_style().shape) == CursorShape::Beam;
                                    out.extend(commands::click_keys(&term, &pane.status.log(), pt, bar && side == Side::Right).unwrap_or_default());
                                }
                            }
                        }
                        if resp.drag_started() && !started {
                            term.selection = Some(Selection::new(SelectionType::Simple, anchor, side));
                            pane.press = Some(Press::Select { anchor, side, started: true });
                        }
                        if resp.dragged() {
                            if let (Some(pos), Some(sel)) = (resp.interact_pointer_pos(), term.selection.as_mut()) {
                                let (pt, side) = at(pos);
                                sel.update(pt, side);
                            }
                        }
                        let made = (!down && (started || resp.drag_stopped())) || resp.double_clicked() || resp.triple_clicked();
                        if made {
                            selected_text = term.selection_to_string().filter(|s| !s.is_empty());
                            if self.config.copy_on_select {
                                copy_text = selected_text.clone();
                            }
                        }
                    }
                    None => {
                        // Mode 1003 also wants moves with no button held.
                        let hover = resp.hover_pos().filter(|p| mode.contains(TermMode::MOUSE_MOTION) && !mods.shift && body.contains(*p));
                        match hover.map(|pos| cell_at(pos, origin, cell, size)) {
                            Some(here) if pane.mouse_cell != Some(here) => {
                                out.extend(input::mouse_report(35 | input::mouse_mods(mods), here.0, here.1, sgr, true));
                                pane.mouse_cell = Some(here);
                            }
                            Some(_) => {}
                            None => pane.mouse_cell = None,
                        }
                    }
                }
                if !down {
                    pane.press = None;
                }

                if resp.contains_pointer() && scroll_y != 0.0 {
                    pane.scroll_accum += scroll_y / cell.y;
                    let lines = pane.scroll_accum.trunc() as i32;
                    pane.scroll_accum -= lines as f32;
                    if lines != 0 {
                        let count = lines.unsigned_abs() as usize;
                        let selecting = matches!(press, Some(Press::Select { .. })) && down;
                        if selecting && !mode.contains(TermMode::ALT_SCREEN) {
                            // The wheel with the button held selects through the scrollback, from where it went
                            // down, even before the pointer has moved.
                            commands::scroll_by(&mut term, pane.marks.folds(), lines);
                            if let Some(Press::Select { anchor, side, started }) = &mut pane.press {
                                if !*started {
                                    term.selection = Some(Selection::new(SelectionType::Simple, *anchor, *side));
                                    *started = true;
                                }
                            }
                            if let Some(pos) = resp.interact_pointer_pos() {
                                let (pt, side) = grid_point(pos, origin, cell, size, &View::of(&term, pane.marks.folds()));
                                if let Some(sel) = term.selection.as_mut() {
                                    sel.update(pt, side);
                                }
                            }
                        } else if selecting && term.selection.is_some() {
                            // A full-screen program has no scrollback, and moving its view would slide other text
                            // under the selection.
                        } else if app_mouse && !mods.shift {
                            // The program asked for mouse events: real wheel events, so it scrolls its own view
                            // (and, mid-drag, its own selection). Shift+wheel bypasses this.
                            let (col, row) = cell_at(resp.hover_pos().unwrap_or(origin), origin, cell, size);
                            let button = (if lines > 0 { 64 } else { 65 }) | input::mouse_mods(mods);
                            out.extend(input::mouse_report(button, col, row, sgr, true).repeat(count));
                        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !mods.shift {
                            // Full-screen apps without mouse support (less, man...) get arrow keys.
                            let app = mode.contains(TermMode::APP_CURSOR);
                            let seq: &[u8] = match (lines > 0, app) {
                                (true, true) => b"\x1bOA",
                                (true, false) => b"\x1b[A",
                                (false, true) => b"\x1bOB",
                                (false, false) => b"\x1b[B",
                            };
                            out.extend(seq.repeat(count));
                        } else {
                            commands::scroll_by(&mut term, pane.marks.folds(), lines);
                        }
                    }
                }

                // Dragging a selection above or below the text scrolls the scrollback, faster the further out.
                let top = origin.y;
                let bottom = origin.y + size.rows as f32 * cell.y;
                let out_by = match (down, pane.press, resp.interact_pointer_pos()) {
                    (true, Some(Press::Select { started: true, .. }), Some(p)) if !mode.contains(TermMode::ALT_SCREEN) => {
                        if p.y < top { p.y - top } else if p.y > bottom { p.y - bottom } else { 0.0 }
                    }
                    _ => 0.0,
                };
                if out_by != 0.0 {
                    let rate = (EDGE_SCROLL_MIN + EDGE_SCROLL_PER_CELL * out_by.abs() / cell.y).min(EDGE_SCROLL_MAX);
                    pane.edge_scroll += rate * ui.input(|i| i.stable_dt).min(0.1);
                    let lines = pane.edge_scroll.trunc() as i32;
                    pane.edge_scroll -= lines as f32;
                    if lines != 0 {
                        commands::scroll_by(&mut term, pane.marks.folds(), if out_by < 0.0 { lines } else { -lines });
                        let view = View::of(&term, pane.marks.folds());
                        if let (Some(pos), Some(sel)) = (resp.interact_pointer_pos(), term.selection.as_mut()) {
                            let (pt, side) = grid_point(pos, origin, cell, size, &view);
                            sel.update(pt, side);
                        }
                    }
                    // Keep going while the pointer stays out there without moving.
                    ctx.request_repaint();
                } else {
                    pane.edge_scroll = 0.0;
                }
                drop(term);
                if !out.is_empty() {
                    pane.write(out);
                }
            }

            // ---- paint: matte and flush, the pane's ground on the line colour, rounded where it meets the area's corners
            let t = if multi { ctx.animate_bool_with_time(Id::new(("s-term-focus", id)), focused, 0.18) } else { 1.0 };
            let corners = corners_of(target, area);
            painter.rect_filled(r, corners, crate::theme::c32(theme.bg));
            let term = pane.term.lock();
            let alt = term.mode().contains(TermMode::ALT_SCREEN);
            // Scrolled back, the command that printed the top row stays in view, so all the prompts have to be known.
            pane.marks.read(&term, pane.output, newest, term.grid().display_offset() > 0 && !alt);
            let view = View::of(&term, pane.marks.folds());
            let offset = view.offset.max(0) as usize;
            if header_h > 0.0 {
                let att = (!focused).then_some(pane.attention.as_ref()).flatten().map(|a| crate::app::chrome::attention_color(a, theme));
                let who = self.idents.by_pane.get(&id);
                let cost = who.filter(|w| w.tool.is_some() && !roster).and_then(|_| self.sidebar.agents.iter().find(|a| a.window.is_none() && a.pane == id)).and_then(|a| crate::usage_ui::cost_of(usage.as_deref(), &self.sidebar.usage_ui, a));
                let elsewhere = who.is_some_and(|w| w.where_() != place);
                // What Review keeps out of view, and the way back to it.
                let more = (hidden > 0).then(|| if header.width() < 420.0 { format!("+{hidden}") } else { format!("Show all {} panes", hidden + 1) });
                let end = header.max.x - 12.0 - more.as_ref().map_or(0.0, |m| painter.layout_no_wrap(m.clone(), super::look::ui(11.5, super::look::W::Medium), self.look.ink2).size().x + 24.0);
                let head = Head { who, focused: t, broadcast, attention: att, cost, elsewhere, state: !roster, end, now, anim };
                if head.paint(&painter.with_clip_rect(header), header, corners, theme, &self.look) {
                    next_frame = next_frame.min(0.05);
                }
                if let Some(m) = more {
                    unhide |= super::blocks::word(ui, &self.look, pos2(header.max.x - 12.0, header.center().y), &m, "There is room for one here. Click to close what is beside it and see them all", Id::new("s-term-hidden-panes")).1;
                }
            }

            let tp = painter.with_clip_rect(body.shrink(1.0));
            let search_hi = self.search.highlight_for(id);
            let frame = render::Frame {
                painter: &tp,
                origin,
                view: &view,
                theme,
                cell,
                focused,
                faux_bold: self.faux_bold,
                ligatures: self.config.ligatures,
                cursor_k,
                cursor_tail_k,
                cursor_shape,
                time,
                blink,
                search: search_hi,
                link: hovered_link.as_ref(),
                pictures: pane.status.pictures(),
            };
            next_frame = next_frame.min(render::paint_terminal(&frame, &term, &mut self.glyphs, &mut pane.cursor_anim));
            let strips = if self.config.command_marks && !alt { super::blocks::strips(&term, &pane.marks, &pane.status.log(), &view, pane.ai_tool().is_some()) } else { Default::default() };
            drop(term);
            let place = super::blocks::Place { id, origin, cell, body, right: body.max.x - 12.0, font: self.config.font_size };
            if let Some(a) = super::blocks::paint(ui, &self.look, &place, &strips) {
                block = Some((id, a));
            }
            // It has a phone's size while it is open there: why it is so narrow, and the way back.
            if pane.on_phone() {
                let y = body.max.y - if offset > 0 { 42.0 } else { 18.0 };
                let grid = format!("Open on your phone, {} × {}. Take it back", size.cols, size.rows);
                if super::blocks::word(ui, &self.look, pos2(body.max.x - 16.0, y), &grid, "Gives it this window's size again. Typing here does too", egui::Id::new(("s-term-on-phone", id))).1 {
                    pane.off_phone();
                    ctx.request_repaint();
                }
            }
            // Scrolled back: how much is below, and the way there.
            if offset > 0 && super::blocks::word(ui, &self.look, pos2(body.max.x - 16.0, body.max.y - 18.0), &format!("↓ {offset} more line{}", if offset == 1 { "" } else { "s" }), "Back to the end", egui::Id::new(("s-term-to-end", id))).1 {
                block = Some((id, BlockAct::End));
            }
            if self.config.start_page && !alt && offset == 0 && !dialog && pane.untouched() && !pane.reopened() {
                let under = { let t = pane.term.lock(); origin.y + (t.grid().cursor.point.line.0 as f32 + 2.6) * cell.y };
                fresh.push(id);
                if let Some(a) = super::start::paint(ui, &self.look, &place, under, box_keys.as_deref(), &self.start, focused) {
                    started = Some((id, a));
                }
            }
            if strips.running {
                next_frame = next_frame.min(1.0);
            }

            if multi && self.config.dim_inactive {
                let bottom = if header_h > 0.0 { Rounding { nw: 0.0, ne: 0.0, ..corners } } else { corners };
                painter.rect_filled(body, bottom, self.look.unfocused(1.0 - t));
            }

            // ---- scrollbar: a thin floating handle over the right padding, like the side panel's.
            {
                let mut term = pane.term.lock();
                // In shown lines: folded outputs take no room on the track.
                let view = View::of(&term, pane.marks.folds());
                let (history, offset) = (view.max.max(0) as usize, view.offset.max(0) as usize);
                let track = Rect::from_min_max(pos2(body.max.x - 9.0, inner.min.y), pos2(body.max.x - 1.0, inner.max.y));
                let bar_id = Id::new(("s-term-pane-bar", id));
                if history > 0 && !alt && track.height() > 20.0 {
                    let bar = ui.interact(track, bar_id, CLICK_DRAG);
                    let total = (history + size.rows) as f32;
                    let handle_h = (track.height() * size.rows as f32 / total).max(24.0).min(track.height());
                    let travel = track.height() - handle_h;
                    let top_frac = (history - offset) as f32 / history as f32;
                    let handle_y = track.min.y + travel * top_frac;
                    let set_top = |term: &mut alacritty_terminal::Term<_>, top: f32| {
                        let frac = if travel > 0.0 { ((top - track.min.y) / travel).clamp(0.0, 1.0) } else { 1.0 };
                        let want = history - (frac * history as f32).round() as usize;
                        commands::scroll_to(term, pane.marks.folds(), want as i32);
                    };
                    let grab_id = bar_id.with("grab");
                    if bar.drag_started() {
                        if let Some(p) = bar.interact_pointer_pos() {
                            // Grab the handle where it was pressed; pressing the track jumps the handle there.
                            let grab = if (handle_y..handle_y + handle_h).contains(&p.y) { p.y - handle_y } else { handle_h / 2.0 };
                            ctx.data_mut(|d| d.insert_temp(grab_id, grab));
                        }
                    }
                    if let Some(p) = bar.interact_pointer_pos() {
                        if bar.dragged() || bar.clicked() {
                            let grab = if bar.dragged() { ctx.data(|d| d.get_temp(grab_id)).unwrap_or(handle_h / 2.0) } else { handle_h / 2.0 };
                            set_top(&mut term, p.y - grab);
                            new_focus = Some(id);
                        }
                    }
                    let offset = View::of(&term, pane.marks.folds()).offset.max(0) as usize;
                    let handle_y = track.min.y + travel * (history - offset) as f32 / history as f32;
                    let hot = bar.hovered() || bar.dragged();
                    let show = ctx.animate_bool_with_time(bar_id.with("show"), hot || resp.hovered() || offset > 0, 0.2);
                    let wide = ctx.animate_bool_with_time(bar_id.with("wide"), hot, 0.12);
                    if show > 0.01 {
                        let w = 3.0 + 3.0 * wide;
                        let handle = Rect::from_min_max(pos2(track.max.x - 2.0 - w, handle_y), pos2(track.max.x - 2.0, handle_y + handle_h));
                        let color = theme.muted.gamma_multiply((0.35 + 0.4 * wide) * show);
                        painter.rect_filled(handle, w / 2.0, color);
                    }
                    if hot {
                        ctx.set_cursor_icon(CursorIcon::Default);
                    }
                }
            }

            let over = drop_pos.is_some_and(|p| r.contains(p));
            let drop_t = ctx.animate_bool_with_time(Id::new(("s-term-drop", id)), over, 0.12);
            if drop_t > 0.01 {
                let label = if drag_dir && pane.at_empty_prompt() { "Drop to cd here" } else { "Drop to insert path" };
                painter.rect_filled(r, corners, theme.accent.gamma_multiply(0.08 * drop_t));
                painter.rect_stroke(r.shrink(1.0), corners, Stroke::new(2.0_f32, theme.accent.gamma_multiply(drop_t)));
                let g = painter.layout_no_wrap(label.into(), FontId::proportional(13.0), theme.text);
                let br = Rect::from_center_size(pos2(r.center().x, r.max.y - 28.0), g.size() + vec2(20.0, 10.0));
                painter.rect_filled(br, 8.0, theme.elevated.gamma_multiply(drop_t));
                painter.galley(br.min + vec2(10.0, 5.0), g, theme.text.gamma_multiply(drop_t));
                animating = true;
            }
        }
        if let Some(s) = copy_text {
            ctx.output_mut(|o| o.copied_text = s);
        }
        if let Some(s) = selected_text {
            self.primary.set(s);
        }
        if let Some((body, label)) = link_hint {
            let lp = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("s-term-link-hint")));
            let g = lp.layout_no_wrap(label, FontId::monospace(11.5), theme.text);
            let br = Rect::from_min_size(pos2(body.min.x + 10.0, body.max.y - g.size().y - 16.0), g.size() + vec2(16.0, 8.0));
            lp.rect_filled(br, 7.0, theme.elevated.gamma_multiply(0.96));
            lp.rect_stroke(br.shrink(0.5), 7.0, Stroke::new(1.0_f32, theme.accent.gamma_multiply(0.55)));
            lp.galley(br.min + vec2(8.0, 4.0), g, theme.text);
        }
        if let Some(target) = open_link {
            match target {
                crate::links::LinkTarget::Url(url) => link_acts.push(crate::sidebar::UiAction::OpenUrl(url)),
                crate::links::LinkTarget::File { path, line, .. } => {
                    self.sidebar.open_preview_at(path, line);
                }
                crate::links::LinkTarget::Dir(p) => self.sidebar.reveal(&p),
            }
        }

        // ---- dividers (drag to resize)
        let mut ratio_updates = Vec::new();
        let mut dragging = false;
        for (i, d) in dividers.iter().enumerate() {
            // The line is a pixel wide; it's grabbed a few pixels either side.
            let r = ui.interact(d.rect.expand(3.0), Id::new(("s-term-div", self.active, i, d.path.clone())), DRAG);
            let hot = ctx.animate_bool_with_time(Id::new(("s-term-div-hot", self.active, i)), r.hovered() || r.dragged(), 0.12);
            if hot > 0.01 {
                let line = match d.orient {
                    Orientation::SideBySide => Rect::from_center_size(d.rect.center(), vec2(2.0, d.rect.height() * 0.3 * hot)),
                    Orientation::Stacked => Rect::from_center_size(d.rect.center(), vec2(d.rect.width() * 0.3 * hot, 2.0)),
                };
                painter.rect_filled(line, 1.0, theme.accent.gamma_multiply(hot));
            }
            if r.hovered() || r.dragged() {
                ctx.set_cursor_icon(match d.orient {
                    Orientation::SideBySide => CursorIcon::ResizeHorizontal,
                    Orientation::Stacked => CursorIcon::ResizeVertical,
                });
            }
            if r.dragged() {
                dragging = true;
                if let Some(pos) = r.interact_pointer_pos() {
                    let ratio = match d.orient {
                        Orientation::SideBySide => (pos.x - d.parent.min.x) / d.parent.width(),
                        Orientation::Stacked => (pos.y - d.parent.min.y) / d.parent.height(),
                    };
                    ratio_updates.push((d.path.clone(), ratio));
                }
            }
        }
        self.dragging_divider = dragging;

        // ---- tab switch fade-in
        if self.tab_fade > 0.0 {
            painter.rect_filled(full, 0.0, theme.bar.gamma_multiply(self.tab_fade));
            self.tab_fade = (self.tab_fade - dt / TAB_FADE_SECS).max(0.0);
            animating = true;
        }

        let tab = &mut self.tabs[self.active];
        for (path, ratio) in ratio_updates {
            tab.root.set_ratio_at(&path, ratio);
        }
        if let Some(f) = new_focus.or(middle_paste) {
            tab.focus = f;
        }
        if middle_paste.is_some() {
            self.paste_primary();
        }
        self.rects = targets;
        self.peeks_ui(ui, area);
        if unhide {
            self.sidebar.undock();
        }
        self.run_sidebar_actions(&ctx, link_acts);
        if let Some((pid, act)) = started {
            self.start_act(pid, act);
        }
        // (Read for the next frame, once there is a new pane to show it.)
        if fresh.is_empty() {
            self.leave_start();
        } else {
            self.read_start(&fresh);
        }
        if let Some((pid, act)) = block {
            self.block_act(&ctx, pid, act);
        }
        if let Some(id) = grabbed {
            self.begin_moving(id);
        }
        match to_tab {
            Some((id, Some(tab))) => self.pane_to_tab(id, tab),
            Some((id, None)) => self.pane_to_new_tab(id),
            None => {}
        }
        if let Some((pid, act)) = ctx_action {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.focus = pid;
            }
            match act {
                "copy" => self.copy_selection(&ctx),
                "paste" => self.paste_from_clipboard(),
                "copy-last" => self.copy_last_output(&ctx),
                "pick" => self.pick_text(),
                "ask-sel" => self.ask_about_selection(),
                "split-r" => self.do_action(input::Action::SplitSideBySide, &ctx),
                "split-d" => self.do_action(input::Action::SplitStacked, &ctx),
                "find" => self.open_search(),
                "clear" => self.clear_scrollback(),
                "close" => self.ask_close(super::closing::What::Pane(pid)),
                _ => {}
            }
        }
        if animating || next_frame <= 0.0 {
            ctx.request_repaint();
        } else if next_frame.is_finite() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f32(next_frame));
        }
    }
}

/// What a pane's right-click menu has for the link under it.
fn link_menu(ui: &mut egui::Ui, link: &crate::links::LinkTarget, acts: &mut Vec<crate::sidebar::UiAction>) {
    use crate::{links::LinkTarget, sidebar::UiAction};
    let mut item = |ui: &mut egui::Ui, label: &str, act: UiAction| {
        if ui.button(label).clicked() {
            acts.push(act);
            ui.close_menu();
        }
    };
    match link {
        LinkTarget::Url(u) => {
            item(ui, "Open link", UiAction::OpenUrl(u.clone()));
            item(ui, "Copy link address", UiAction::Copy(u.clone()));
        }
        LinkTarget::File { path, line, .. } => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            item(ui, &format!("View {name}"), UiAction::ViewAt(path.clone(), *line));
            item(ui, "Edit", UiAction::Edit(path.clone(), *line));
            item(ui, "Open with its program", UiAction::OpenExternal(path.clone()));
            item(ui, "Open its folder in the file manager", UiAction::ShowInFolder(path.clone()));
            item(ui, "Show in Files", UiAction::Reveal(path.clone()));
            item(ui, "Copy full path", UiAction::Copy(link.address()));
        }
        LinkTarget::Dir(path) => {
            item(ui, "Show folder in Files", UiAction::Reveal(path.clone()));
            item(ui, "Open in the file manager", UiAction::OpenExternal(path.clone()));
            item(ui, "Open a terminal there", UiAction::Terminal(path.clone()));
            item(ui, "Copy full path", UiAction::Copy(link.address()));
        }
    }
}

/// A pane's corners: rounded only where it meets a corner of the panes' area.
pub(super) fn corners_of(r: Rect, area: Rect) -> Rounding {
    let near = |a: f32, b: f32| (a - b).abs() < 1.0;
    let (l, t, rt, b) = (near(r.min.x, area.min.x), near(r.min.y, area.min.y), near(r.max.x, area.max.x), near(r.max.y, area.max.y));
    let c = |on: bool| if on { ROUND } else { 0.0 };
    Rounding { nw: c(l && t), ne: c(rt && t), sw: c(l && b), se: c(rt && b) }
}

/// What a pane's header shows.
struct Head<'a> {
    who: Option<&'a super::ident::Ident>,
    /// 1 when the pane has the focus, animated.
    focused: f32,
    broadcast: bool,
    /// The mark of something that happened in a pane out of focus.
    attention: Option<Color32>,
    /// What an agent's conversation has cost.
    cost: Option<String>,
    /// It works somewhere else than the stage's caption says.
    elsewhere: bool,
    /// Says what an agent is doing: nothing else does while the roster is a rail.
    state: bool,
    /// Where it ends at the right.
    end: f32,
    now: i64,
    anim: bool,
}

/// What fits at the right of a header `room` wide beside a name `name` wide: the state as a pill `pill` wide (else as its mark
/// alone) and the cost. The name is cut before either goes, down to `NAME_MIN`.
fn beside_name(room: f32, name: f32, pill: f32, cost: f32) -> (bool, bool) {
    let left = room - name.min(NAME_MIN);
    let whole = pill <= left;
    (whole, cost > 0.0 && cost + if whole { pill } else { 20.0 } <= left)
}

impl Head<'_> {
    /// Paints the header: an agent's tile in its colour, as in its roster row (a terminal icon for a shell), its name, and
    /// "project ⎇ branch" when that isn't the stage's. While the roster is a rail, what it does (a pill) and what it cost at
    /// the right, never over the name. The focused pane's header is raised, with a line in its agent's colour under it; one
    /// whose agent waits has the warning's. Returns true while something on it turns (a working agent's arc).
    fn paint(&self, p: &egui::Painter, h: Rect, corners: Rounding, theme: &crate::theme::Theme, look: &super::look::Look) -> bool {
        use crate::status::State;
        use crate::theme::c32;
        let t = self.focused;
        let semibold = |size: f32| FontId::new(size, egui::FontFamily::Name(s_style::fonts::SEMIBOLD.into()));
        let state = self.who.and_then(|w| w.state);
        let waits = state == Some(State::Blocked);
        let agent = self.who.and_then(|w| w.tool.zip(w.hue));
        let top = Rounding { sw: 0.0, se: 0.0, ..corners };
        let (ink1, ink2, ink3) = (lerp_color(look.ink2, look.ink1, t), lerp_color(look.ink3, look.ink2, t), look.ink3);
        p.rect_filled(h, top, lerp_color(c32(theme.bg), look.raised, t));
        p.rect_filled(Rect::from_min_max(pos2(h.min.x, h.max.y - 1.0), h.max), 0.0, look.hair);
        let under = if waits { look.warn } else { agent.map_or(theme.accent, |a| a.1).gamma_multiply(t) };
        if waits || t > 0.01 {
            p.rect_filled(Rect::from_min_max(pos2(h.min.x, h.max.y - 2.0), h.max), 0.0, under);
        }
        let y = h.center().y;
        let mut x = h.min.x + 12.0;
        // Who: an agent's tile, else the shell's icon.
        match agent {
            Some((tool, hue)) if !self.broadcast => super::look::tile(p, look, tool, hue, matches!(state, None | Some(State::Idle)), pos2(x + 10.0, y), 20.0),
            _ => icons::draw(p, if self.broadcast { Icon::Broadcast } else { Icon::Terminal }, icons::center_rect(pos2(x + 10.0, y), 16.0), if self.broadcast { theme.accent } else { ink2 }),
        }
        x += 28.0;
        let text = |s: &str, font: FontId, color: Color32, room: f32| {
            let mut job = egui::text::LayoutJob::simple_singleline(s.to_string(), font, color);
            job.wrap = egui::text::TextWrapping { max_width: room.max(0.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            p.layout_job(job)
        };
        let name = self.who.map_or_else(|| "shell".to_string(), |w| w.name.clone());
        // (A shell's is only its place: quieter than an agent's task.)
        let name_ink = if agent.is_some() { ink1 } else { ink2 };
        // The right side, as far as the name leaves it room.
        let mut right = self.end;
        let mut turning = false;
        if let Some(dot) = self.attention {
            p.circle_filled(pos2(right - 4.0, y), 4.0, dot);
            right -= 18.0;
        }
        let since = self.who.and_then(|w| w.since).map(|s| crate::words::short(self.now - s)).unwrap_or_default();
        // The state as a pill: working (with its turning arc), waiting, done, failed.
        let pill = match state.filter(|_| self.state) {
            Some(State::Blocked) => Some((format!("Waiting {since}").trim_end().to_string(), theme.tone.warning.soft, theme.tone.warning.fg, false)),
            Some(State::Working) => Some((format!("Working {since}").trim_end().to_string(), look.raised2, look.ink1, true)),
            Some(State::Done) => Some(("Done".to_string(), theme.tone.good.soft, theme.tone.good.fg, false)),
            Some(State::Error) => Some(("Failed".to_string(), theme.tone.bad.soft, theme.tone.bad.fg, false)),
            _ => None,
        };
        let pill = pill.map(|(label, fill, ink, arc)| (p.layout_no_wrap(label, FontId::proportional(12.0), ink), fill, ink, arc));
        let cost = self.cost.as_ref().map(|c| p.layout_no_wrap(c.clone(), FontId::monospace(12.0), ink3));
        let name_w = p.layout_no_wrap(name.clone(), semibold(13.0), name_ink).size().x;
        let (whole, costs) = beside_name(right - x, name_w, pill.as_ref().map_or(0.0, |g| g.0.size().x + 46.0), cost.as_ref().map_or(0.0, |g| g.size().x + 10.0));
        if let Some(g) = cost.filter(|_| costs) {
            right -= g.size().x;
            p.galley(pos2(right, y - g.size().y / 2.0), g, ink3);
            right -= 10.0;
        }
        let hue = agent.map_or(theme.accent, |a| a.1);
        let turn = self.anim.then(|| p.ctx().input(|i| i.time));
        if let Some((g, fill, ink, arc)) = pill {
            turning = arc && self.anim;
            if whole {
                let w = g.size().x + 36.0;
                let pr = Rect::from_min_size(pos2(right - w, y - 11.0), vec2(w, 22.0));
                p.rect_filled(pr, 11.0, fill);
                let c = pos2(pr.min.x + 15.0, y);
                if arc {
                    super::look::arc(p, c, 12.5, hue, turn);
                } else if state == Some(State::Done) {
                    p.add(egui::Shape::line(vec![c + vec2(-3.5, 0.0), c + vec2(-1.0, 2.5), c + vec2(3.5, -2.5)], Stroke::new(1.5_f32, ink)));
                } else {
                    p.circle_filled(c, 3.0, ink);
                }
                p.galley(pos2(pr.min.x + 26.0, y - g.size().y / 2.0), g, ink);
                right = pr.min.x - 10.0;
            } else {
                super::look::state_mark(p, look, pos2(right - 8.0, y), state, hue, turn);
                right -= 24.0;
            }
        }
        // Who, then where it works if that is somewhere else ("s-term ⎇ fix-meter", a shell's folder outside a repository). What
        // an agent asks is on its screen and in the roster.
        let g = text(&name, semibold(13.0), name_ink, right - x);
        p.galley(pos2(x, y - g.size().y / 2.0), g.clone(), ink1);
        x += g.size().x + 8.0;
        if let Some(place) = self.who.filter(|_| self.elsewhere).and_then(|w| if w.branch.is_some() { w.where_() } else { w.place.clone().or_else(|| w.project.clone()) }).filter(|_| right - x > 28.0) {
            super::look::place_cut(p, pos2(x, y), &place, FontId::proportional(12.5), ink3, right - x);
        }
        turning
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header's name is cut before what an agent does goes, and neither is ever over the other.
    #[test]
    fn a_header_never_covers_its_name() {
        // Room for all; a long name gives way; the cost goes first, then the pill's words.
        assert_eq!(beside_name(600.0, 180.0, 90.0, 50.0), (true, true));
        assert_eq!(beside_name(270.0, 400.0, 90.0, 50.0), (true, true));
        assert_eq!(beside_name(230.0, 400.0, 90.0, 50.0), (true, false));
        assert_eq!(beside_name(170.0, 400.0, 90.0, 60.0), (false, false));
        assert_eq!(beside_name(400.0, 60.0, 0.0, 0.0), (true, false));
    }
}
