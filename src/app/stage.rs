//! The stage's head: what the focused pane is about (its project and branch, the roster says); the island (the command field that opens
//! the palette and Ask S-term) in the middle of the stage whatever runs, Files and Review, the menu of the
//! other views, and the window buttons. Its empty space moves the frameless window and a double click maximizes it. Its
//! container is in `regions.rs`. And how the stage is shared (`Staging`): all of the tab's panes, or Review or a file with the
//! one it is about.

use std::time::Instant;

use egui::{pos2, vec2, Align2, Color32, Id, Rect, Stroke};

use super::chrome::Act;
use super::look::{self, Look, W};
use super::{STerm, CLICK};
use crate::icons::{self, Icon};
use crate::pane::PaneId;
use crate::sidebar::Tab as View;

/// The head's height, above the panes.
pub(super) const HEAD_H: f32 = 56.0;
/// The island at rest.
const ISLAND: egui::Vec2 = egui::vec2(420.0, 36.0);
/// The room the place always has at the island's left.
const TITLE_MIN: f32 = 190.0;
/// Each window button.
const WB: egui::Vec2 = egui::vec2(36.0, 28.0);

/// The views in daily use, as the segmented control names them. The others are under More.
const VIEWS: [(View, &str, Icon); 2] = [(View::Files, "Files", Icon::Files), (View::Changes, "Review", Icon::Git)];
/// The More button.
const MORE_W: f32 = 32.0;

/// The columns the pane beside Review (or a file) never goes under, and those it has at most until the user drags the edge.
const COLS_MIN: f32 = 80.0;
const COLS_MOST: f32 = 100.0;
/// Its part of the stage between those two, and what Review needs to be of use.
const PANE_PART: f32 = 0.45;
const REVIEW_MIN: f32 = 420.0;

/// The More menu's popup.
pub(super) fn more_id() -> Id {
    Id::new("s-term-more-menu")
}

/// How the stage is shared, kept from frame to frame.
#[derive(Default)]
pub(super) struct Staging {
    /// The full roster shows, not the rail: what it says of each agent needs no saying in the panes' headers.
    pub roster: bool,
    /// Review, or a file, is on the stage, with the tab's panes beside it if they fit (`whole`), or else one of them: the others
    /// keep their size, and show as strips (`peeks`).
    pub review: bool,
    /// It came or went this frame: the panes glide to their places.
    pub turned: bool,
    /// It has the stage to itself, for want of room, since this pane had the focus.
    pub alone: Option<PaneId>,
    /// The pane beside it in the last frame.
    pub beside: Option<PaneId>,
    /// There is room beside it for all of the tab's panes, in their own layout.
    pub whole: bool,
    /// The panes with no room beside it that show as strips under the one that has, and where; and all of them, in their order.
    pub peeks: Vec<(PaneId, Rect)>,
    pub slots: Vec<PaneId>,
    /// Where a file is on show, for what is dropped on it.
    pub file: Option<Rect>,
    /// The pane of the agent Review was last filtered to.
    only: Option<PaneId>,
    /// The columns of the pane beside Review while its edge is dragged.
    pub cols: Option<f32>,
    /// The height of the panes' headers (0: none).
    pub header: f32,
    /// Under the head: the room for the panes, and for the inspector or Review.
    pub body: Option<Rect>,
}

/// What `share_stage` decided: which of the two is on the stage, how wide the pane beside it is (None: no room for one), and
/// whether the inspector is at its right, and up to what width.
#[derive(Clone, Copy, Default)]
pub(super) struct Shares {
    pub review: bool,
    pub file: bool,
    pub pane: Option<f32>,
    pub inspector: Option<f32>,
}

/// The width of the pane beside Review in `room` (the stage's body), with cells `cell` wide, `gap` between the two, and `cols`
/// columns if the user chose (else 0). None when there is no room for a pane that reads well and a Review that is of use.
pub(super) fn review_split(room: f32, cell: f32, gap: f32, cols: f32) -> Option<f32> {
    // (Half a pixel more, so that rounding never costs the last column.)
    let wide = |cols: f32| (cols * cell + super::panes::SIDES + 0.5).ceil();
    let most = room - gap - REVIEW_MIN;
    let least = wide(COLS_MIN);
    let want = if cols > 0.0 { wide(cols) } else { (room * PANE_PART).min(wide(COLS_MOST)) };
    (most >= least).then(|| want.clamp(least, most))
}

/// The columns a pane `width` wide beside Review has, for the edge under the pointer.
pub(super) fn review_cols(width: f32, room: f32, cell: f32, gap: f32) -> f32 {
    let most = room - gap - REVIEW_MIN;
    ((width.min(most) - super::panes::SIDES - 0.5) / cell).floor().max(COLS_MIN)
}

impl STerm {
    /// Decides, before anything of the stage is drawn, whether Review or a file shares it and the width of the pane beside it.
    /// That pane is the focused one, so the keyboard is always where one looks; Review filtered to an agent
    /// moves the focus to that agent's pane, and a focus that moves on takes the filter along. A file is in Review's place while
    /// both are open, and leaves the inspector its own while there is room for the three (else it is in that one's place, unless
    /// the inspector was asked for last).
    pub(super) fn share_stage(&mut self, room: f32, gap: f32) -> Shares {
        let mut review = self.sidebar.reviewing();
        let mut only = if review { self.sidebar.review_of() } else { None };
        let was = self.tab().map(|t| t.focus);
        if let Some(id) = only {
            if only != self.stage.only {
                self.focus_pane(id);
                self.stage.alone = None;
            } else if was != only {
                self.sidebar.review_only(was);
                only = self.sidebar.review_of();
            }
        }
        self.stage.only = only;
        let here = self.tab().map(|t| t.focus);
        let mut file = self.sidebar.viewer_active();
        if file && review && !self.sidebar.file_last() {
            self.sidebar.close_viewer();
            file = false;
        }
        let split = |room: f32| review_split(room, self.cell.x, gap, self.stage.cols.unwrap_or(self.config.review_cols));
        let mut inspector = (self.sidebar.open && !review).then_some(room);
        let mut beside = None;
        let mut shared_room = room;
        if let (true, Some(_)) = (file, inspector) {
            let wide = egui::containers::panel::PanelState::load(&self.ctx, super::regions::inspector_id()).map_or(super::regions::INSPECTOR_W, |s| s.rect.width());
            beside = split(room - wide);
            if beside.is_some() {
                shared_room = room - wide;
            }
            // (As wide as it can be dragged with the other two still there.)
            inspector = beside.map(|_| room - gap - REVIEW_MIN - (COLS_MIN * self.cell.x + super::panes::SIDES + 0.5).ceil());
            if beside.is_none() && !self.sidebar.file_last() {
                self.sidebar.close_viewer();
                (file, inspector) = (false, Some(room));
            }
        }
        if beside.is_none() && (review || file) {
            beside = split(room);
        }
        // All of the tab's panes, if each has its columns in the layout as it is.
        let one = (COLS_MIN * self.cell.x + super::panes::SIDES + 0.5).ceil();
        let all = self.tab().filter(|t| t.zoomed.is_none() && !matches!(t.root, crate::layout::Node::Leaf(_))).map(|t| super::peeks::need(&t.root, one));
        let all = all.filter(|w| beside.is_some() && *w <= shared_room - gap - REVIEW_MIN);
        self.stage.whole = all.is_some();
        beside = beside.map(|w| w.max(all.unwrap_or(0.0)));
        let mut alone = (review || file) && beside.is_none();
        if alone && self.stage.alone.is_some() && self.stage.alone != here {
            // Going to another pane is asking to see it.
            self.sidebar.undock();
            (review, file, alone, inspector) = (false, false, false, self.sidebar.open.then_some(room));
        }
        self.stage.alone = if alone { self.stage.alone.or(here) } else { None };
        self.sidebar.review_alone(alone);
        let quiet = self.modal_open() || self.search.typing || self.tab_typing || self.telling.typing();
        self.sidebar.viewer_place(alone && file, file && self.sidebar.open && inspector.is_none(), quiet);
        let shared = review || file;
        self.stage.whole &= shared;
        self.stage.turned = shared != self.stage.review;
        self.stage.review = shared;
        if beside.is_none() {
            self.stage.beside = None;
        }
        Shares { review: review && !file, file, pane: beside, inspector }
    }

    /// Review of the project at `root`, whatever pane has the focus: that one stays where it is.
    pub(super) fn review_project(&mut self, root: std::path::PathBuf) {
        self.sidebar.pin_review(root);
    }

    /// No pane is in sight: Review or a file has the whole stage.
    pub(super) fn unseen(&self) -> bool {
        self.stage.alone.is_some() && (self.sidebar.reviewing() || self.sidebar.viewer_active())
    }

    /// Something was typed with no pane in sight. It goes nowhere, and that is said.
    pub(super) fn say_unseen(&mut self) {
        self.zoom_hud = Some(("Esc: back to the panes".into(), Instant::now()));
    }

    /// The keys bound to an action (by its id in `input::BINDABLE_ACTIONS`), as the user set them; None when unbound.
    pub(super) fn keys_for(&self, id: &str) -> Option<String> {
        match self.config.keybindings.get(id) {
            Some(k) if k.is_empty() => None,
            Some(k) => Some(k.clone()),
            None => crate::input::BINDABLE_ACTIONS.iter().find(|b| b.0 == id).map(|b| b.2.to_string()),
        }
    }

    /// The stage's head in `head` (`HEAD_H` high, the stage's width). Returns what was clicked, for `apply_acts`.
    pub(super) fn stage_head(&mut self, ui: &mut egui::Ui, head: Rect) -> Vec<Act> {
        let mut acts = Vec::new();
        let look = self.look.clone();
        // A rename of a tab that is no longer the one shown
        // keeps what was typed.
        if let Some((ri, draft, _)) = self.renaming_tab.take_if(|(i, ..)| *i != self.active) {
            self.give_name(ri, draft.trim());
        }
        let frameless = !self.config.system_titlebar;
        // Empty head space moves and maximizes the window: made first, so the widgets on it win.
        if frameless {
            s_style::shell::title_drag(ui, head, self.frame_resizing);
        }
        let cy = head.center().y;

        // ---- window buttons, on the right
        let mut right = head.max.x - 8.0;
        if frameless {
            right = self.window_buttons(ui, &look, pos2(right, cy));
            right -= 20.0;
        }

        // ---- the views: Files and Review, and the others under More
        let open = self.sidebar.open.then(|| self.sidebar.view());
        let changes = self.sidebar.snapshot().and_then(|s| s.git.as_ref().map(|g| g.changes.len())).unwrap_or(0);
        let more = Rect::from_min_max(pos2(right - MORE_W, cy - 16.0), pos2(right, cy + 16.0));
        self.more_menu(ui, &look, more, open, &mut acts);
        right = more.min.x - 6.0;
        let p = ui.painter().clone();
        // (How many changes there are the roster says beside the project; the rail has no room for it.)
        let count = if self.stage.roster { 14.0 } else { 24.0 };
        let full: Vec<f32> = VIEWS.iter().map(|(v, name, _)| p.layout_no_wrap(name.to_string(), look::ui(13.0, W::Medium), look.ink2).size().x + 20.0 + if *v == View::Changes { count } else { 0.0 }).collect();
        // The title is what the focused pane is about, and then the folder in the project. The project and its branch are said
        // only beside the rail, which has no names. Settings is a page on the stage.
        let tab = self.tab();
        let who = tab.and_then(|t| self.idents.by_pane.get(&t.focus));
        let (title, place) = match who {
            _ if self.settings_open => ("Settings".to_string(), String::new()),
            Some(w) => {
                let named = tab.is_some_and(|t| w.tool.is_some() || self.idents.given_name(t, t.focus).is_some() || self.launched(t.focus).is_some());
                about(w, named, self.stage.roster)
            }
            None => (String::new(), String::new()),
        };
        let mut notes = Vec::new();
        if self.settings_open {
            // (A dialog, in a window too small for the page, says it itself.)
            notes.extend(self.settings_on_stage().then_some("Changes apply and save as you make them"));
        } else {
            if tab.is_some_and(|t| t.zoomed.is_some() && !matches!(t.root, crate::layout::Node::Leaf(_))) && !self.stage.review {
                notes.push("one maximized");
            }
            if tab.is_some_and(|t| t.broadcast) {
                notes.push("broadcasting");
            }
        }
        let notes = notes.join(" · ");
        let who_tip = who.and_then(|w| w.place.clone()).filter(|_| !self.settings_open);
        let left = head.min.x + 32.0;
        // Words while there is room for a useful island beside them, icons after that.
        let words = head.width() >= 820.0;
        let widths: Vec<f32> = if words { full } else { vec![32.0; VIEWS.len()] };
        let seg_w: f32 = widths.iter().sum::<f32>() + 2.0 * (VIEWS.len() - 1) as f32 + 4.0;
        let seg = Rect::from_min_max(pos2(right - seg_w, cy - 16.0), pos2(right, cy + 16.0));
        p.rect_filled(seg, 10.0, look.sunk);
        let mut x = seg.min.x + 2.0;
        let rects: Vec<Rect> = widths
            .iter()
            .map(|w| {
                let r = Rect::from_min_size(pos2(x, seg.min.y + 2.0), vec2(*w, 28.0));
                x += w + 2.0;
                r
            })
            .collect();
        // The open view's pill slides to the segment picked, and fades out where it was when the inspector closes.
        let pid = Id::new("s-term-seg-pill");
        let target = VIEWS.iter().position(|(v, ..)| open == Some(*v)).map(|i| rects[i]);
        if let Some(t) = target {
            ui.ctx().data_mut(|d| d.insert_temp(pid.with("last"), t));
        }
        let at = target.or_else(|| ui.ctx().data(|d| d.get_temp::<Rect>(pid.with("last"))));
        let t = if self.config.animations { 0.18 } else { 0.0 };
        let shown = ui.ctx().animate_bool_with_time(pid.with("a"), target.is_some(), t);
        if let Some(at) = at {
            let x0 = ui.ctx().animate_value_with_time(pid.with("x0"), at.min.x, t);
            let x1 = ui.ctx().animate_value_with_time(pid.with("x1"), at.max.x, t);
            if shown > 0.0 {
                p.rect_filled(Rect::from_min_max(pos2(x0, at.min.y), pos2(x1, at.max.y)), 8.0, look.lifted.gamma_multiply(shown));
            }
        }
        for (i, (view, name, icon)) in VIEWS.iter().enumerate() {
            let r = rects[i];
            let id = Id::new(("s-term-seg", i));
            let resp = ui.interact(r, id, CLICK);
            let on = open == Some(*view);
            let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
            if !on && hot > 0.0 {
                p.rect_filled(r, 8.0, look.raised.gamma_multiply(hot));
            }
            let ink = if on { look.ink1 } else { crate::theme::lerp_color(look.ink2, look.ink1, hot) };
            if words {
                let tr = p.text(pos2(r.min.x + 10.0, r.center().y), Align2::LEFT_CENTER, *name, look::ui(13.0, W::Medium), ink);
                if *view == View::Changes && self.stage.roster {
                    if changes > 0 {
                        p.circle_filled(pos2(tr.max.x + 9.0, r.center().y), 2.5, look.accent);
                    }
                } else if *view == View::Changes && changes > 0 {
                    p.text(pos2(tr.max.x + 6.0, r.center().y), Align2::LEFT_CENTER, changes.min(999).to_string(), look::ui(11.0, W::Medium), look.ink3);
                } else if *view == View::Changes {
                    // (Its place is kept, so that nothing beside it moves with the count.)
                    p.circle_filled(pos2(tr.max.x + 13.0, r.center().y), 1.5, look.ink3.gamma_multiply(0.7));
                }
            } else {
                icons::draw(&p, *icon, icons::center_rect(r.center(), 16.0), ink);
                if *view == View::Changes && changes > 0 {
                    p.circle_filled(pos2(r.max.x - 7.0, r.min.y + 7.0), 3.0, look.accent);
                }
            }
            let tip = match view {
                View::Changes => format!("Review{}: what changed, beside the pane that changed it", self.keys_for("review").map(|k| format!(" ({k})")).unwrap_or_default()),
                _ => format!("{name}{}", self.keys_for("toggle-sidebar").map(|k| format!(" ({k})")).unwrap_or_default()),
            };
            let tip = if on { format!("{tip}  ·  Click to close") } else { tip };
            if resp.on_hover_text(tip).clicked() {
                acts.push(Act::View(*view));
            }
        }

        // ---- the island: in the middle of the stage, always as wide and in the same place whatever runs; in a narrow window
        // its icon alone, beside the views
        let (c, hi) = (head.center().x, seg.min.x - 16.0);
        let w = ISLAND.x.min(2.0 * (hi - c)).min(2.0 * (c - left - TITLE_MIN));
        let island = if w >= 200.0 { Rect::from_center_size(pos2(c, cy), vec2(w.floor(), ISLAND.y)) } else { Rect::from_min_size(pos2(hi - ISLAND.y, cy - ISLAND.y / 2.0), vec2(ISLAND.y, ISLAND.y)) };
        if island.min.x > left + 40.0 && self.island(ui, &look, island) {
            acts.push(Act::Ask);
        }

        // ---- the place; or, with the rail, the field that renames the tab; or, with no pane in sight, the way back to them
        let room = (island.min.x - 16.0 - left).max(40.0);
        let renaming = !self.stage.roster && self.renaming_tab.as_ref().is_some_and(|(i, ..)| *i == self.active);
        if self.stage.alone.is_some() && !self.settings_open {
            let label = "Back to the panes";
            let r = Rect::from_min_size(pos2(left - 8.0, cy - 16.0), vec2(look::button_w(&p, label, 32.0).min(room), 32.0));
            if look::button(ui, &look, r, label, look::Kind::Secondary, Id::new("s-term-back")).on_hover_text("There is no room for a pane beside this in a window this narrow (Esc)").clicked() {
                self.sidebar.undock();
            }
        } else if renaming {
            self.rename_field(ui, &look, Rect::from_min_max(pos2(left - 4.0, cy - 16.0), pos2(left + room.min(360.0), cy + 16.0)));
        } else {
            let (big, small) = (look::display(17.0), look::ui(13.0, W::Regular));
            let place_w = p.layout_no_wrap(place.clone(), small.clone(), look.ink2).size().x;
            // The title whole if it can be, then as much of the place as there is room for.
            let most = if place.is_empty() { room } else { (room - place_w.min(90.0)).max(room * 0.5) };
            let mut hit = if title.is_empty() { Rect::from_min_size(pos2(left, cy), egui::Vec2::ZERO) } else { look::text_cut(&p, pos2(left, cy), &title, big, look.ink1, most) };
            let mut x = if title.is_empty() { left } else { hit.max.x + 12.0 };
            let end = left + room;
            for (said, ink) in [(&place, look.ink2), (&notes, look.ink3)] {
                if said.is_empty() || end - x < 36.0 {
                    continue;
                }
                let r = look::place_cut(&p, pos2(x, cy + 1.0), said, small.clone(), ink, end - x);
                hit = hit.union(r);
                x = r.max.x + 14.0;
            }
            let resp = ui.interact(hit, Id::new("s-term-stage-title"), CLICK);
            if resp.double_clicked() {
                acts.push(Act::StartRename(self.active));
            }
            let grid = self.focused().map(|p| format!("  ·  {}×{}", p.size.cols, p.size.rows)).unwrap_or_default();
            let whole = who_tip.into_iter().fold(title.clone(), |t, place| if t.is_empty() { place } else { format!("{t}\n{place}") });
            resp.on_hover_text(format!("{whole}{grid}  ·  Double-click to rename this tab"));
        }
        acts
    }

    /// The island in `r`: today's command field. A click opens the palette (or Ask S-term, while a conversation goes
    /// on). Says what the assistant is doing when it is, and the palette's keys. True when clicked.
    fn island(&mut self, ui: &mut egui::Ui, look: &Look, r: Rect) -> bool {
        let id = Id::new("s-term-island");
        self.island_rect = r;
        let resp = ui.interact(r, id, CLICK);
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered() || self.palette.open, 0.12);
        let p = ui.painter();
        let round = r.height() / 2.0;
        // What floats over the head band: s-style's float (its shadow, and with glass the band's light through it,
        // the sheen and the rim).
        crate::glass::float(p, r, round, crate::theme::lerp_color(look.lifted, look.line, 0.35 * hot), &self.theme);
        let (said, ink) = if self.ask.needs_attention() {
            ("S-term is waiting for your OK", look.warn)
        } else if self.ask.busy() {
            ("S-term is working…", look.ink2)
        } else {
            (super::finder::prompt_words(self.can_ask()), look.ink3)
        };
        let ic = pos2(r.min.x + 20.0, r.center().y);
        if self.ask.needs_attention() {
            look::wait_disc(p, look, ic, 16.0);
        } else if self.ask.busy() {
            look::arc(p, ic, 16.0, look.accent, self.config.animations.then(|| ui.input(|i| i.time)));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        } else {
            icons::draw(p, Icon::Search, icons::center_rect(ic, 16.0), crate::theme::lerp_color(look.ink3, look.ink2, hot));
        }
        if r.width() > 60.0 {
            let keys = self.keys_for("palette");
            let kr = keys.as_deref().filter(|_| r.width() > 300.0).map(|k| look::key_hint(p, look, pos2(r.max.x - 8.0, r.center().y), k, 20.0));
            let end = kr.map_or(r.max.x - 14.0, |k| k.min.x - 8.0);
            // The words type themselves in when the window opens.
            let age = ui.input(|i| i.time) as f32;
            let n = ((age - 0.25).max(0.0) / 0.026) as usize;
            if n <= said.chars().count() {
                ui.ctx().request_repaint();
            }
            let shown: String = said.chars().take(n).collect();
            look::text_cut(p, pos2(r.min.x + 40.0, r.center().y), &shown, look::ui(13.0, W::Medium), crate::theme::lerp_color(ink, look.ink2, 0.5 * hot), end - r.min.x - 40.0);
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let tip = "Panes, files, commands, settings and what your panes printed, in one search";
        let tip = match self.keys_for("palette") {
            Some(k) => format!("{tip} ({k})"),
            None => tip.to_string(),
        };
        resp.on_hover_text(tip).clicked()
    }

    /// More, in `r`: the views opened now and then, and Settings where the roster's foot doesn't have it. Lit while one of those views is open, with a green dot while
    /// a launcher runs.
    fn more_menu(&self, ui: &mut egui::Ui, look: &Look, r: Rect, open: Option<View>, acts: &mut Vec<Act>) {
        let id = Id::new("s-term-more");
        let menu = more_id();
        let resp = ui.interact(r, id, CLICK);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "More"));
        let shown = ui.memory(|m| m.is_popup_open(menu));
        let on = shown || self.settings_open || matches!(open, Some(View::History | View::Launch | View::Ai));
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
        let p = ui.painter();
        if on || hot > 0.0 {
            p.rect_filled(r, 10.0, if on { look.raised2 } else { look.raised.gamma_multiply(hot) });
        }
        let ink = if on { look.ink1 } else { crate::theme::lerp_color(look.ink2, look.ink1, hot) };
        for dx in [-5.0, 0.0, 5.0] {
            p.circle_filled(r.center() + vec2(dx, 0.0), 1.6, ink);
        }
        let launching = self.any_launch_busy();
        if launching {
            p.circle_filled(pos2(r.max.x - 6.0, r.min.y + 6.0), 3.0, look.good);
        }
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(menu));
        }
        let key = |id: &str| self.keys_for(id).unwrap_or_default();
        let mut rows = vec![(Icon::History, "History", key("history"), open == Some(View::History), Act::View(View::History)), (Icon::Play, "Launchpad", key("launchpad"), open == Some(View::Launch), Act::View(View::Launch))];
        if self.config.any_ai_tool() {
            rows.push((Icon::Pulse, "AI usage", key("usage"), open == Some(View::Ai), Act::View(View::Ai)));
        }
        // (The roster's foot has the gear for it.)
        if !self.stage.roster || !self.config.status_bar {
            rows.push((Icon::Gear, "Settings", key("settings"), self.settings_open, Act::Settings));
        }
        // Its right end under the button's: it would touch the window's edge if it began there.
        let mut under = resp.clone();
        under.rect = Rect::from_min_max(pos2(r.max.x - 242.0, r.min.y), pos2(r.max.x, r.max.y + 4.0));
        egui::popup::popup_below_widget(ui, menu, &under, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(228.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            for (icon, name, keys, on, act) in rows {
                let (r, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), CLICK);
                hit.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name));
                let p = ui.painter();
                if on || hit.hovered() {
                    p.rect_filled(r, 7.0, look.ink1.gamma_multiply(if hit.hovered() { 0.10 } else { 0.05 }));
                }
                icons::draw(p, icon, icons::center_rect(pos2(r.min.x + 17.0, r.center().y), 15.0), if on { look.accent } else { look.ink2 });
                let end = if keys.is_empty() { r.max.x - 8.0 } else { look::key_hint(p, look, pos2(r.max.x - 6.0, r.center().y), &keys, 20.0).min.x - 8.0 };
                let tr = look::text_cut(p, pos2(r.min.x + 34.0, r.center().y), name, look::ui(13.0, W::Medium), look.ink1, end - r.min.x - 34.0);
                if launching && name == "Launchpad" {
                    p.circle_filled(pos2(tr.max.x + 10.0, r.center().y), 3.0, look.good);
                }
                if hit.clicked() {
                    acts.push(act);
                }
            }
        });
        if !shown {
            resp.on_hover_text(if launching { "More: a launcher is running" } else { "More: History, Launchpad and AI usage" });
        }
    }

    /// Minimize, maximize and close, 36 by 28 each, ending at `right`. Returns where they begin.
    fn window_buttons(&self, ui: &mut egui::Ui, look: &Look, right: egui::Pos2) -> f32 {
        let ctx = ui.ctx().clone();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let mut buttons = vec![(Icon::Close, "close")];
        if self.config.window_buttons {
            buttons.push((if maximized { Icon::Restore } else { Icon::Maximize }, "max"));
            buttons.push((Icon::Minimize, "min"));
        }
        let mut x = right.x;
        for (icon, name) in buttons {
            let r = Rect::from_min_max(pos2(x - WB.x, right.y - WB.y / 2.0), pos2(x, right.y + WB.y / 2.0));
            x -= WB.x;
            let id = Id::new(("s-term-wb", name));
            let resp = ui.interact(r, id, CLICK);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, icon.name()));
            let hot = ctx.animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
            let close = icon == Icon::Close;
            let fill = if close { Color32::from_rgb(0xe5, 0x5a, 0x45) } else { look.raised };
            if hot > 0.0 {
                ui.painter().rect_filled(r, 8.0, fill.gamma_multiply(hot));
            }
            let ink = if close { crate::theme::lerp_color(look.ink2, Color32::WHITE, hot) } else { crate::theme::lerp_color(look.ink2, look.ink1, hot) };
            icons::draw(ui.painter(), icon, icons::center_rect(r.center(), if icon == Icon::Close { 13.0 } else { 14.0 }), ink);
            if resp.clicked() {
                ctx.send_viewport_cmd(match name {
                    "close" => egui::ViewportCommand::Close,
                    "max" => egui::ViewportCommand::Maximized(!maximized),
                    _ => egui::ViewportCommand::Minimized(true),
                });
            }
        }
        x
    }

    /// The field that renames the active tab, over its title: the whole name selected at first, Enter or a click
    /// elsewhere keeps what is typed (empty goes back to the automatic name), Esc keeps the old one. Sets
    /// `tab_typing`, which keeps its keys from the shell.
    pub(super) fn rename_field(&mut self, ui: &mut egui::Ui, look: &Look, r: Rect) {
        let mut done: Option<Option<String>> = None;
        let Some((ri, draft, focus_once)) = self.renaming_tab.as_mut() else { return };
        let ri = *ri;
        // (By the tab, not by its place: that changes when one before it closes, and the field would lose the keyboard.)
        let tab = self.tabs.get(ri).map(|t| t.id);
        ui.painter().rect_filled(r, 8.0, look.sunk);
        ui.painter().rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0_f32, look.accent));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(r.shrink2(vec2(6.0, 0.0))), |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let edit = egui::TextEdit::singleline(draft).id(Id::new(("s-term-tab-rename", tab))).frame(false).font(look::ui(14.0, W::Medium)).text_color(look.ink1).desired_width(r.width() - 12.0);
                let resp = ui.add(edit);
                if std::mem::take(focus_once) {
                    resp.request_focus();
                    if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
                        let end = draft.chars().count();
                        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(end))));
                        st.store(ui.ctx(), resp.id);
                    }
                }
                let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
                self.tab_typing = ui.memory(|m| m.has_focus(resp.id));
                if esc {
                    done = Some(None);
                } else if resp.lost_focus() || enter {
                    done = Some(Some(draft.trim().to_string()));
                }
            });
        });
        if let Some(res) = done {
            self.renaming_tab = None;
            if let Some(name) = res {
                self.give_name(ri, &name);
            }
        }
    }

    /// The name from the field: the tab's (which is its pane's, when it has one), or that of the pane it was opened for. An
    /// empty one gives the own name back.
    fn give_name(&mut self, tab: usize, name: &str) {
        match (self.renaming_pane.take(), self.tabs.get_mut(tab)) {
            (Some(id), _) if name.is_empty() => drop(self.idents.given.remove(&id)),
            (Some(id), _) => drop(self.idents.given.insert(id, name.to_string())),
            (None, Some(t)) => {
                t.custom_title = (!name.is_empty()).then(|| name.to_string());
                // (Left alone in its tab, a pane goes by the tab's name: its own from before gives way.)
                if let crate::layout::Node::Leaf(id) = t.root {
                    self.idents.given.remove(&id);
                }
            }
            _ => {}
        }
    }
}

/// The head's title and what stands beside it, for a pane: what it is about (`named`: an agent's task, a launcher, a name the user
/// gave; a shell is about nothing), and the folder in its project. With no roster in view (the rail) also a shell's name, the project
/// and its branch.
fn about(w: &super::ident::Ident, named: bool, roster: bool) -> (String, String) {
    let name = super::panes::short(&w.name, 60);
    if !roster {
        return (name, w.where_().unwrap_or_default());
    }
    let within = if w.project.is_some() { w.within.clone() } else { String::new() };
    (if named { name } else { String::new() }, within)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Beside the roster the head never says the project or its branch again; beside the rail it does.
    #[test]
    fn the_head_says_what_the_roster_doesnt() {
        let w = |name: &str, within: &str| super::super::ident::Ident { name: name.into(), project: Some("tesi".into()), branch: Some("main".into()), place: Some("~/tesi".into()), within: within.into(), ..Default::default() };
        let of = |w: &super::super::ident::Ident, named, roster| { let (a, b) = about(w, named, roster); (a, b) };
        assert_eq!(of(&w("Fix the login", ""), true, true), ("Fix the login".into(), String::new()));
        assert_eq!(of(&w("Shell", ""), false, true), (String::new(), String::new()));
        assert_eq!(of(&w("src", "src"), false, true), (String::new(), "src".into()));
        assert_eq!(of(&w("Shell", ""), false, false), ("Shell".into(), "tesi ⎇ main".into()));
    }

    /// Beside Review a pane has eighty columns or more, whatever the window and the cell, or it isn't there at all.
    #[test]
    fn the_pane_beside_review_reads_well() {
        for cell in [6.0, 7.0, 7.2, 8.4, 9.6, 14.0] {
            for room in 600..2600 {
                let room = room as f32;
                for asked in [0.0, 60.0, 90.0, 400.0] {
                    match review_split(room, cell, 8.0, asked) {
                        Some(w) => {
                            let cols = ((w - super::super::panes::SIDES) / cell).floor();
                            assert!(cols >= COLS_MIN && (asked > 0.0 || cols <= COLS_MOST + 1.0), "{cols} columns of {cell} in {room}");
                            assert!(room - w - 8.0 >= REVIEW_MIN - 0.01);
                        }
                        None => assert!(room < COLS_MIN * cell + super::super::panes::SIDES + 8.0 + REVIEW_MIN + 2.0, "there was room: {room} at {cell}"),
                    }
                }
            }
        }
    }

    /// The edge goes where it is dragged, as far as both sides allow, and what it is remembered as gives the same edge.
    #[test]
    fn the_edge_is_kept_in_columns() {
        let (room, cell) = (1624.0, 7.0);
        let cols = review_cols(745.0, room, cell, 8.0);
        assert_eq!(cols, 102.0);
        let w = review_split(room, cell, 8.0, cols).unwrap();
        assert!((w - 745.0).abs() <= cell + 1.0);
        assert_eq!(review_cols(100.0, room, cell, 8.0), COLS_MIN);
        assert!(review_split(room, cell, 8.0, review_cols(9000.0, room, cell, 8.0)).unwrap() <= room - 8.0 - REVIEW_MIN);
    }
}
