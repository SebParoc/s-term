//! Floating scrollback search bar (`Ctrl+Shift+F`).

use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions as _, Scroll};
use egui::{pos2, vec2, Align2, Color32, FontId, Id, Key, Sense, Stroke};

use super::STerm;
use crate::glass::{self, Lift};
use crate::icons::{self, Icon};
use crate::pane::PaneId;
use crate::search::{self, Match};
use crate::theme::{c32, lerp_color};

/// Throttle live search rescans while a pane is actively printing output.
const REFRESH_INTERVAL: Duration = Duration::from_millis(150);

#[derive(Default)]
pub struct Search {
    pub open: bool,
    pub pane: Option<PaneId>,
    pub query: String,
    pub case_sensitive: bool,
    pub matches: Vec<Match>,
    pub current: usize,
    pub focus_input: bool,
    /// True while the search field has keyboard focus, so keys don't also go to the shell.
    pub typing: bool,
    pub dirty: bool,
    last_refresh: Option<Instant>,
}

impl Search {
    pub fn close(&mut self) {
        self.open = false;
        self.typing = false;
        self.matches.clear();
        self.current = 0;
        self.dirty = false;
    }

    pub fn highlight_for(&self, id: PaneId) -> Option<crate::render::SearchHighlight<'_>> {
        if !self.open || self.pane != Some(id) || self.matches.is_empty() {
            return None;
        }
        Some(crate::render::SearchHighlight {
            matches: &self.matches,
            current: (self.current < self.matches.len()).then_some(self.current),
        })
    }
}

impl STerm {
    /// Opens (or re-focuses) the scrollback search bar on the focused pane.
    pub(super) fn open_search(&mut self) {
        let Some(id) = self.tab().map(|t| t.focus) else { return };
        // Seed from a short single-line selection when available.
        if let Some(sel) = self.panes.get(&id).and_then(|p| p.term.lock().selection_to_string()) {
            let trimmed = sel.trim();
            if !trimmed.is_empty() && !trimmed.contains('\n') && trimmed.chars().count() <= 120 {
                self.search.query = trimmed.to_string();
            }
        }
        self.search.open = true;
        self.search.pane = Some(id);
        self.search.focus_input = true;
        self.search.dirty = true;
        self.search_refresh(true);
    }

    /// Opens the search on `query` at the match in grid line `line` of the focused pane.
    pub(super) fn find_at(&mut self, query: &str, line: i32) {
        self.open_search();
        self.search.query = query.to_string();
        self.search_refresh(false);
        if let Some(i) = self.search.matches.iter().position(|m| m.start.line.0 == line) {
            self.search.current = i;
            self.scroll_to_match();
        }
    }

    /// Recomputes search matches on the active pane. When `jump` is true, picks the match nearest
    /// to the current viewport and scrolls to it.
    pub(super) fn search_refresh(&mut self, jump: bool) {
        let Some(id) = self.search.pane else { return };
        let Some(pane) = self.panes.get(&id) else {
            self.search.close();
            return;
        };
        let (matches, top, bottom) = {
            let term = pane.term.lock();
            let offset = term.grid().display_offset() as i32;
            let screen = term.grid().screen_lines() as i32;
            let top = -offset;
            let bottom = screen - 1 - offset;
            (search::find_in_term(&term, &self.search.query, self.search.case_sensitive), top, bottom)
        };
        self.search.matches = matches;
        self.search.dirty = false;
        self.search.last_refresh = Some(Instant::now());
        if self.search.matches.is_empty() {
            self.search.current = 0;
            return;
        }
        if jump {
            self.search.current = search::nearest_match(&self.search.matches, top, bottom);
            self.scroll_to_match();
        } else if self.search.current >= self.search.matches.len() {
            self.search.current = self.search.matches.len() - 1;
        }
    }

    /// Steps to the next (+1) or previous (-1) match, wrapping around.
    pub(super) fn search_step(&mut self, delta: isize) {
        if self.search.dirty {
            self.search_refresh(false);
        }
        let n = self.search.matches.len();
        if n == 0 {
            return;
        }
        self.search.current = (self.search.current as isize + delta).rem_euclid(n as isize) as usize;
        self.scroll_to_match();
    }

    fn scroll_to_match(&mut self) {
        let Some(id) = self.search.pane else { return };
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let Some(m) = self.search.matches.get(self.search.current) else { return };
        // A match in a folded output shows it again.
        pane.read_marks();
        if let Some(n) = pane.marks.folded_at(m.start.line.0) {
            pane.marks.fold(n, false);
            pane.read_marks();
        }
        let mut term = pane.term.lock();
        let history = term.grid().history_size();
        let screen = term.grid().screen_lines();
        let want = search::scroll_offset_for(m.start.line, history, screen);
        if pane.marks.folds().is_empty() {
            let now = term.grid().display_offset();
            term.scroll_display(Scroll::Delta(want as i32 - now as i32));
        } else {
            crate::commands::scroll_line_to(&mut term, pane.marks.folds(), m.start.line.0, screen as i32 / 2);
        }
    }

    /// Keeps search synced to the focused pane and refreshes throttled live matches.
    pub(super) fn search_tick(&mut self) {
        if !self.search.open {
            self.search.typing = false;
            return;
        }
        let focus = self.tab().map(|t| t.focus);
        if focus != self.search.pane {
            self.search.pane = focus;
            self.search.dirty = true;
            self.search_refresh(true);
            return;
        }
        if self.search.dirty && self.search.last_refresh.is_none_or(|t| t.elapsed() >= REFRESH_INTERVAL) {
            self.search_refresh(false);
        }
    }

    /// Draws the floating glass search bar in the top-right corner of the searched pane.
    pub(super) fn search_bar_ui(&mut self, ctx: &egui::Context) {
        if !self.search.open {
            self.search.typing = false;
            return;
        }
        let Some(id) = self.search.pane else {
            self.search.close();
            return;
        };
        let Some((_, pane_rect)) = self.rects.iter().find(|(pid, _)| *pid == id).copied() else {
            return;
        };
        let multi = self.rects.len() > 1;
        let header_h = match self.config.pane_headers {
            crate::config::PaneHeaders::Always => 40.0,
            crate::config::PaneHeaders::Splits if multi => 40.0,
            _ => 0.0,
        };
        let margin = 6.0;
        let inner_w = 336.0_f32.min((pane_rect.width() - 40.0).max(220.0));
        let outer_w = inner_w + margin * 2.0;
        let top_y = pane_rect.min.y + header_h + 10.0;
        let pos = pos2((pane_rect.max.x - outer_w - 12.0).max(pane_rect.min.x + 8.0), top_y);

        let theme = self.theme.clone();
        let mut changed = false;
        let mut step: isize = 0;
        let mut close = false;
        let mut typing = false;

        egui::Area::new(Id::new("s-term-search-bar"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                glass::frame(ui, &theme, 12.0, theme.panel, Lift::High, margin, |ui| {
                    ui.set_width(inner_w);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.add_space(2.0);
                        let (ir, _) = ui.allocate_exact_size(vec2(18.0, 26.0), Sense::hover());
                        icons::draw(ui.painter(), Icon::Search, icons::center_rect(ir.center(), 14.0), theme.muted);

                        // Reserve exact space for: icon(24) + count(46) + Aa(26) + up/down/close(3*24) + spacing(6*4) = 192.
                        let field_w = (inner_w - 196.0).max(70.0);
                        let edit = egui::TextEdit::singleline(&mut self.search.query)
                            .id(Id::new("s-term-search-input"))
                            .hint_text("Find in scrollback…")
                            .frame(false)
                            .desired_width(field_w)
                            .font(FontId::monospace(12.5));
                        let resp = ui.add(edit);
                        if std::mem::take(&mut self.search.focus_input) {
                            resp.request_focus();
                            if let Some(mut state) = egui::TextEdit::load_state(ctx, resp.id) {
                                let end = self.search.query.chars().count();
                                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(end),
                                )));
                                state.store(ctx, resp.id);
                            }
                        }
                        if resp.changed() {
                            changed = true;
                        }
                        let (enter, shift, esc) = ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape)));
                        if resp.lost_focus() && enter {
                            step = if shift { -1 } else { 1 };
                            resp.request_focus();
                        }
                        if esc && (resp.has_focus() || resp.lost_focus()) {
                            close = true;
                        }
                        typing = ui.memory(|m| m.has_focus(resp.id));

                        // Match count
                        let count_text = if self.search.query.is_empty() {
                            String::new()
                        } else if self.search.matches.is_empty() {
                            "0/0".into()
                        } else {
                            format!("{}/{}", self.search.current + 1, self.search.matches.len())
                        };
                        let count_color = if !self.search.query.is_empty() && self.search.matches.is_empty() {
                            c32(theme.palette[1])
                        } else {
                            theme.muted
                        };
                        let (cr, _) = ui.allocate_exact_size(vec2(46.0, 26.0), Sense::hover());
                        ui.painter().text(pos2(cr.max.x - 2.0, cr.center().y), Align2::RIGHT_CENTER, count_text, FontId::monospace(11.0), count_color);

                        // Case-sensitive toggle ("Aa")
                        let (ar, aresp) = ui.allocate_exact_size(vec2(26.0, 24.0), crate::app::CLICK);
                        let on = self.search.case_sensitive;
                        let bg = if on {
                            theme.accent.gamma_multiply(0.22)
                        } else if aresp.hovered() {
                            theme.header_focused
                        } else {
                            Color32::TRANSPARENT
                        };
                        ui.painter().rect_filled(ar, 6.0, bg);
                        if on {
                            ui.painter().rect_stroke(ar.shrink(0.5), 6.0, Stroke::new(1.0_f32, theme.accent.gamma_multiply(0.7)));
                        }
                        let acol = if on { theme.accent } else { lerp_color(theme.muted, theme.text, if aresp.hovered() { 0.8 } else { 0.0 }) };
                        ui.painter().text(ar.center(), Align2::CENTER_CENTER, "Aa", FontId::proportional(11.5), acol);
                        if aresp.on_hover_text("Match case").clicked() {
                            self.search.case_sensitive ^= true;
                            changed = true;
                        }

                        // Previous / older match
                        let has = !self.search.matches.is_empty();
                        let ic = if has { theme.text } else { theme.muted.gamma_multiply(0.45) };
                        if icons::button(ui, Icon::ArrowUp, 24.0, ic, theme.header_focused, false, Id::new("s-term-search-prev"))
                            .on_hover_text("Previous match (Shift+Enter)")
                            .clicked()
                            && has
                        {
                            step = -1;
                        }
                        if icons::button(ui, Icon::ArrowDown, 24.0, ic, theme.header_focused, false, Id::new("s-term-search-next"))
                            .on_hover_text("Next match (Enter)")
                            .clicked()
                            && has
                        {
                            step = 1;
                        }
                        if icons::button(ui, Icon::Close, 24.0, theme.muted, theme.header_focused, false, Id::new("s-term-search-close"))
                            .on_hover_text("Close (Esc)")
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });

        self.search.typing = typing;
        if changed {
            self.search_refresh(true);
        }
        if step != 0 {
            self.search_step(step);
        }
        if close {
            self.search.close();
        }
    }
}
