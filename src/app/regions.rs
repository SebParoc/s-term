//! Where each region of the window goes. `regions` is the one place that picks each region's container (a panel, its
//! side and size, or what a floating area floats over), whether it shows, and the order in which they draw over each
//! other. What a region draws is a method that takes the `Ui` (or the rect) it is given and returns its clicks; the
//! "Regions" section of CLAUDE.md lists them and says how to move or replace one.

use egui::{pos2, vec2, Align2, FontId, Id, Rect, ViewportCommand};

use super::stage::HEAD_H;
use super::{STerm, CLICK_DRAG};
use crate::theme::c32;

/// The stage's distance from the window's edges (its left edge is the roster's), and the panes' from the stage's.
const INSET: f32 = 8.0;
/// The inspector: its width at first and the range it can be dragged to (egui keeps it under the panel's id).
pub(super) const INSPECTOR_W: f32 = 360.0;

/// The panel egui keeps the inspector's width under.
pub(super) fn inspector_id() -> Id {
    Id::new("s-term-sidebar")
}

impl STerm {
    /// Lays the window out and draws it, after the keyboard (`handle_keyboard`) and before the focus rules at the end of
    /// `update`. The window is the frame colour; the roster takes its left edge (a rail when the window is narrow), and
    /// the stage, one lighter sheet inset from the window, takes the rest: its head across the top, the inspector at
    /// its right when open, the panes in what is left; or Review or a file, with one pane at its left. What floats over the panes
    /// follows; its egui `Order` decides what is on top. Returns false once the last tab has closed: the window is closing, and nothing more is drawn.
    pub(super) fn regions(&mut self, ctx: &egui::Context) -> bool {
        self.idents();
        if self.look.id != self.theme.id {
            self.look = super::look::Look::of(&self.theme);
        }
        // ---- the window: its edges resize it (frameless), and the frame colour every region sits on
        self.frame_resize(ctx);
        let screen = ctx.screen_rect();
        // The frame's colour and, with glass (Settings → Appearance), its light and grain: s-style's, never our own.
        crate::glass::backdrop(ctx, &ctx.layer_painter(egui::LayerId::background()), screen, self.window_rounding(ctx), &self.theme);

        // ---- the roster: the window's left edge, full height; a rail of discs and icons when the window is narrow
        self.ai_view_fallback();
        // (Set again by the rename field, here or in the stage's head, while it has the keyboard.)
        self.tab_typing = false;
        // (The rail has none.)
        self.roster_rows.clear();
        let narrow = self.roster_narrow(screen.width());
        let acts = egui::SidePanel::left("s-term-roster")
            .exact_width(self.roster_width(narrow))
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::none())
            .show(ctx, |ui| if narrow { self.roster_rail(ui) } else { self.roster(ui) })
            .inner;
        self.apply_acts(acts);
        self.stage.roster = !narrow;
        if self.tabs.is_empty() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return false;
        }

        // ---- the stage: the rest of the window, inset; its head, then the inspector and the panes inside it
        self.sidebar.projects = self.projects.list();
        self.sidebar.begin(ctx, &self.theme, &self.config);
        let mut actions = Vec::new();
        let acts = egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                let stage = Rect::from_min_max(pos2(ui.max_rect().min.x, screen.min.y + INSET), screen.max - vec2(INSET, INSET));
                // The stage: solid where the panes are; with glass its head band is glass over the frame's light.
                // s-style paints it, in Roster's stage colour for this app (`Look::stage`, a step lighter than the
                // family's token here); the frame's light stays bounded by the token, under the panes' ground.
                let mut sheet = self.theme.clone();
                sheet.surface.stage = self.look.stage;
                s_style::stage::paint(ui.painter(), &sheet, stage);
                let head = Rect::from_min_size(stage.min, vec2(stage.width(), HEAD_H));
                let body = Rect::from_min_max(pos2(stage.min.x + INSET, head.max.y + INSET), stage.max - vec2(INSET, INSET));
                // Review, or a file, is a state of the stage: it shares it with one pane, and the tab's others keep their size out
                // of view.
                let shares = self.share_stage(body.width(), INSET);
                self.stage.body = Some(body);
                let acts = self.stage_head(ui, head);
                let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body));
                // The inspector: the side panel's views as a sheet at the stage's right, its width dragged by its
                // left edge (in the gap before the panes) and kept by egui. A file goes between it and the panes, or in its place.
                let look = self.look.clone();
                if shares.inspector.is_some() || !(shares.review || shares.file) {
                    let most = shares.inspector.unwrap_or(f32::INFINITY).min(900.0).min(body.width() * 0.7).max(280.0);
                    let sheet = egui::Frame::none().fill(look.raised).rounding(10.0).inner_margin(egui::Margin { left: 14.0, right: 14.0, top: 12.0, bottom: 10.0 }).outer_margin(egui::Margin { left: INSET, ..Default::default() });
                    egui::SidePanel::right(inspector_id())
                        .resizable(true)
                        .default_width(INSPECTOR_W)
                        .width_range(280.0..=most)
                        .show_separator_line(false)
                        .frame(sheet)
                        .show_animated_inside(&mut body_ui, self.sidebar.open, |ui| {
                            self.sidebar.panel_ui(ui, &self.theme, &mut self.config, &self.launch_status, &self.hist.store, &mut actions);
                        });
                }
                let left = Rect::from_min_max(body.min, pos2(body_ui.available_rect_before_wrap().max.x, body.max.y));
                let shared = shares.review || shares.file;
                let rest = if shared { shares.pane.map(|w| Rect::from_min_size(left.min, vec2(w, left.height()))) } else { Some(left) };
                // ---- panes: what the inspector, Review or the file leaves (`panes_ui` keeps the rect as `self.central`)
                match rest {
                    Some(rest) => {
                        let mut panes_ui = ui.new_child(egui::UiBuilder::new().max_rect(rest));
                        self.panes_ui(&mut panes_ui);
                    }
                    None => self.no_panes(body),
                }
                // ---- Review or the file, after the panes: the one that stays glides to its place from under it. It reads like a
                // pane, on the panes' own ground, and leaves the pane beside it the keyboard.
                self.stage.file = None;
                if shared {
                    let r = Rect::from_min_max(pos2(rest.map_or(left.min.x, |p| p.max.x + INSET), left.min.y), left.max);
                    ui.painter().rect_filled(r, 10.0, c32(self.theme.bg));
                    let inner = Rect::from_min_max(r.min + vec2(14.0, 12.0), r.max - vec2(14.0, 10.0));
                    let mut dock = ui.new_child(egui::UiBuilder::new().id_salt(if shares.file { "s-term-file" } else { "s-term-review-2" }).max_rect(inner));
                    dock.set_clip_rect(r.intersect(ui.clip_rect()));
                    if shares.file {
                        self.stage.file = Some(r);
                        let keys = self.keys_for("file").unwrap_or_default();
                        self.sidebar.set_close_keys(keys);
                        if self.sidebar.viewer_ui(&mut dock, &self.theme, &mut actions) {
                            self.sidebar.undock();
                        }
                        // Files dragged over it: letting go shows them here.
                        let dragged = self.sidebar.dragging().is_some() || ui.input(|i| !i.raw.hovered_files.is_empty());
                        if dragged && ui.ctx().pointer_latest_pos().is_some_and(|p| r.contains(p)) {
                            ui.painter().rect(r, 10.0, c32(self.theme.bg).gamma_multiply(0.8), egui::Stroke::new(2.0_f32, self.theme.accent));
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, "Drop to view it here", FontId::proportional(18.0), self.theme.ink.primary);
                        }
                    } else {
                        self.sidebar.review_ui(&mut dock, &self.theme, &mut actions);
                    }
                    if let Some(rest) = rest {
                        self.review_edge(ui, left, rest);
                    }
                }
                acts
            })
            .inner;
        self.sidebar.end(ctx, &mut actions);
        self.apply_acts(acts);
        self.run_sidebar_actions(ctx, actions);
        let terminal = self.central;

        // ---- over the panes. The search bar follows its pane (`self.rects`); settings and setup are centred on the window.
        self.search_bar_ui(ctx);
        self.pick_ui(ctx);
        self.moving_ui(ctx);
        // Not regions, but their place in the order counts: they act on this frame's pane rects, and the popups below
        // show what they did in the same frame.
        self.os_file_drops(ctx);
        self.drag_out(ctx);
        self.launch_tick(ctx);
        self.type_tick(ctx);
        self.history_tick(ctx);
        self.restore_offer(ctx, terminal);
        self.leftover_offer(ctx, terminal);
        self.hold_tick(ctx);
        self.build_offer(ctx, terminal);
        self.away_ui(ctx);
        if self.settings_open {
            self.settings_page(ctx);
        }
        // Not a region either: the Ask's worker and its tool calls, which the palette's Ask view shows.
        self.ask_tick(ctx);
        self.ask_keep_size(ctx);
        self.sidebar.list_files(self.palette.open && self.palette.mode == super::palette::Mode::Commands);
        if self.palette.open {
            self.palette_ui(ctx);
        } else {
            self.palette.ask_shown = false;
            self.palette.ask_windowed = false;
        }
        self.new_branch_ui(ctx);
        if self.setup.is_some() {
            self.setup_ui(ctx);
        }
        self.closing_ui(ctx);
        self.toasts_ui(ctx, terminal);
        self.zoom_hud(ctx, terminal);
        self.hints_ui(ctx, terminal);
        // ---- the window's rim, over everything
        self.window_border(ctx);
        true
    }

    /// The edge between Review (or a file) and the pane beside it, in the gap between the two: dragged, it gives the pane more columns or
    /// fewer (kept in the settings once it is let go); a double click goes back to the size it had at first.
    fn review_edge(&mut self, ui: &mut egui::Ui, body: Rect, pane: Rect) {
        let gap = Rect::from_min_max(pos2(pane.max.x, body.min.y), pos2(pane.max.x + INSET, body.max.y));
        let resp = ui.interact(gap, Id::new("s-term-review-edge"), CLICK_DRAG);
        let hot = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() || resp.dragged(), 0.12);
        if hot > 0.01 {
            ui.painter().rect_filled(Rect::from_center_size(gap.center(), vec2(2.0, gap.height() * 0.3 * hot)), 1.0, self.theme.accent.gamma_multiply(hot));
        }
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
            self.stage.cols = Some(super::stage::review_cols(p.x - INSET / 2.0 - body.min.x, body.width(), self.cell.x, INSET));
        }
        if resp.drag_stopped() {
            if let Some(cols) = self.stage.cols.take() {
                self.config.review_cols = cols;
            }
        }
        if resp.double_clicked() {
            (self.stage.cols, self.config.review_cols) = (None, 0.0);
        }
    }
}
