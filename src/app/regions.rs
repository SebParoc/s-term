//! Where each region of the window goes. `regions` is the one place that picks each region's container (a panel, its
//! side and size, or what a floating area floats over), whether it shows, and the order in which they draw over each
//! other. What a region draws is a method that takes the `Ui` (or the rect) it is given and returns its clicks; the
//! "Regions" section of CLAUDE.md lists them and says how to move or replace one.

use egui::{vec2, Color32, Id, ViewportCommand};
use s_style::chrome::{RAIL_W, STATUS_H, TITLE_H};
use s_style::shell;

use super::{STerm, CLICK};
use crate::theme::c32;

/// The side panel's margin inside its container. Its divider is drawn on the container's own edge, outside the margin.
const SIDE_MARGIN: egui::Margin = egui::Margin { left: 12.0, right: 12.0, top: 10.0, bottom: 8.0 };

impl STerm {
    /// Lays the window out and draws it, after the keyboard (`handle_keyboard`) and before the focus rules at the end of
    /// `update`. egui's panels take their space in the order they are made: the title band across the top, the status
    /// band across the bottom, then the rail and the side panel from the left, and the panes get what is left. What
    /// floats over the panes follows; its egui `Order` decides what is on top. Returns false once the last tab has
    /// closed: the window is closing, and nothing more is drawn.
    pub(super) fn regions(&mut self, ctx: &egui::Context) -> bool {
        self.idents();
        // ---- the window: its edges resize it (frameless), and the backdrop every region sits on
        self.frame_resize(ctx);
        let scene = ctx.layer_painter(egui::LayerId::background());
        crate::glass::backdrop(ctx, &scene, ctx.screen_rect(), self.window_rounding(ctx), &self.theme);

        // ---- title band: across the top, with the tab strip in the slot it leaves between the logo and the omnibox
        let acts = egui::TopBottomPanel::top("s-term-title")
            .exact_height(TITLE_H)
            .show_separator_line(false)
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                let (mut acts, slot) = self.title_band(ui);
                acts.extend(self.tab_strip(ui, slot));
                acts
            })
            .inner;
        self.apply_acts(acts);
        if self.tabs.is_empty() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return false;
        }

        // ---- status band: across the bottom, when it's on
        if self.config.status_bar {
            let acts = egui::TopBottomPanel::bottom("s-term-status")
                .exact_height(STATUS_H)
                .show_separator_line(false)
                .frame(egui::Frame::none().inner_margin(shell::status_margin()))
                .show(ctx, |ui| self.status_band(ui))
                .inner;
            self.apply_acts(acts);
        }

        // ---- rail: the left edge, between the bands
        self.ai_view_fallback();
        let acts = egui::SidePanel::left("s-term-rail").exact_width(RAIL_W).resizable(false).show_separator_line(false).frame(egui::Frame::none()).show(ctx, |ui| self.rail_column(ui)).inner;
        self.apply_acts(acts);

        // ---- side panel: right of the rail, its width dragged by its edge (egui keeps it), sliding open and shut
        self.sidebar.focused_pane = self.tab().map(|t| t.focus);
        self.sidebar.begin(ctx, &self.theme, &self.config);
        let mut actions = Vec::new();
        egui::SidePanel::left("s-term-sidebar")
            .resizable(true)
            .default_width(340.0)
            .width_range(240.0..=900.0)
            .show_separator_line(false)
            // No fill: the panel sits on the same backdrop as the title bar and rail, so there are
            // no hard edges where they meet. A soft divider fades in from both ends on its right.
            .frame(egui::Frame::none().inner_margin(SIDE_MARGIN))
            .show_animated(ctx, self.sidebar.open, |ui| {
                let edge = ui.max_rect() + SIDE_MARGIN;
                crate::glass::fade_line_v(ui.painter(), edge.max.x - 0.5, edge.min.y + 8.0, edge.max.y - 8.0, self.theme.border);
                self.sidebar.panel_ui(ui, &self.theme, &mut self.config, &self.launch_status, &self.hist.store, &mut actions);
            });
        self.sidebar.end(ctx);
        self.run_sidebar_actions(ctx, actions);

        // ---- panes: the rest of the window (`panes_ui` keeps the rect as `self.central`)
        egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| self.panes_ui(ui));
        let terminal = self.central;

        // ---- over the panes. The search bar follows its pane (`self.rects`); settings and setup are centred on the window.
        self.search_bar_ui(ctx);
        // The file and diff viewer: a card over the terminal area, which dims; a click beside the card closes it.
        self.sidebar.take_loaded();
        if self.sidebar.viewer_active() {
            let (mut close, mut actions) = (false, Vec::new());
            egui::Area::new(Id::new("s-term-viewer-backdrop")).order(egui::Order::Middle).fixed_pos(terminal.min).show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(terminal.size(), CLICK);
                ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(140));
                close = resp.clicked();
            });
            let card = terminal.shrink2(vec2((terminal.width() * 0.05).max(16.0), (terminal.height() * 0.05).max(16.0)));
            egui::Area::new(Id::new("s-term-viewer")).order(egui::Order::Foreground).fixed_pos(card.min).show(ctx, |ui| {
                egui::Frame::none()
                    .fill(c32(self.theme.bg))
                    .rounding(18.0)
                    .stroke(egui::Stroke::new(1.0_f32, self.theme.rim))
                    .shadow(egui::epaint::Shadow { offset: vec2(0.0, 8.0), blur: 30.0, spread: 0.0, color: Color32::from_black_alpha(160) })
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        let inner = card.size() - vec2(24.0, 24.0);
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        close |= self.sidebar.viewer_ui(ui, &self.theme, &mut actions);
                    });
            });
            if close {
                self.sidebar.close_viewer();
            }
            self.run_sidebar_actions(ctx, actions);
        }
        // Not regions, but their place in the order counts: they act on this frame's pane rects, and the popups below
        // show what they did in the same frame.
        self.os_file_drops(ctx);
        self.launch_tick(ctx);
        self.history_tick(ctx);
        self.restore_offer(ctx, terminal);
        if self.settings_open {
            self.settings_page(ctx);
        }
        // Not a region either: the Ask's worker and its tool calls, which the palette's Ask view shows.
        self.ask_tick(ctx);
        self.ask_keep_size(ctx);
        if self.palette.open {
            self.palette_ui(ctx);
        } else {
            self.palette.ask_shown = false;
            self.palette.ask_windowed = false;
        }
        if self.setup.is_some() {
            self.setup_ui(ctx);
        }
        self.toasts_ui(ctx, terminal);
        self.zoom_hud(ctx, terminal);
        // ---- the window's rim, over everything
        self.window_border(ctx);
        true
    }
}
