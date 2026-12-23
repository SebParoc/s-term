//! Floating scrollback search bar (`Ctrl+Shift+F`). With nothing found in the focused pane it looks in the others, on a
//! thread, and offers the first that has it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions as _, Scroll};
use egui::{pos2, vec2, Align2, Color32, FontId, Id, Key, Sense, Stroke};

use super::look::{self, W};
use super::STerm;
use crate::glass::{self, Lift};
use crate::icons::{self, Icon};
use crate::pane::PaneId;
use crate::search::{self, Match};
use crate::theme::lerp_color;

/// Throttle live search rescans while a pane is actively printing output.
const REFRESH_INTERVAL: Duration = Duration::from_millis(150);
/// How long the typing pauses before the other panes are searched.
const PAUSE: Duration = Duration::from_millis(160);
/// How often they are searched again while none has it.
const AGAIN: Duration = Duration::from_secs(2);
/// The bar's height with one line, and the room its commands' times are left at the right of a pane without a header.
const BAR_H: f32 = 38.0;
const TIMES_W: f32 = 118.0;

/// What was looked for in the other panes (the words, and whether capitals count), and each that has it with how often.
type Elsewhere = (String, bool, Vec<(PaneId, usize)>);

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
    /// The other panes: what is looked for there, since when it may be, and what came back.
    other_for: Option<(String, bool)>,
    other_due: Option<Instant>,
    others: Arc<Mutex<Elsewhere>>,
}

impl Search {
    pub fn close(&mut self) {
        self.open = false;
        self.typing = false;
        self.matches.clear();
        self.current = 0;
        self.dirty = false;
        (self.other_for, self.other_due) = (None, None);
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

/// The first pane in what came back that is still there (`alive`) and isn't the one searched (`here`), if it is about `want`.
fn first_other(found: &Elsewhere, want: &(String, bool), here: Option<PaneId>, alive: impl Fn(PaneId) -> bool) -> Option<(PaneId, usize)> {
    if found.0 != want.0 || found.1 != want.1 {
        return None;
    }
    found.2.iter().copied().find(|(id, _)| Some(*id) != here && alive(*id))
}

impl STerm {
    /// Opens (or re-focuses) the scrollback search bar on the focused pane.
    pub(super) fn open_search(&mut self) {
        let Some(id) = self.tab().map(|t| t.focus) else { return };
        // (What is looked for has to be in sight.)
        if self.sidebar.viewer_search() {
            return;
        }
        if self.unseen() {
            self.sidebar.undock();
        }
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

    /// With no match in this pane: the first of the others that has some (the last used first), and how many. They are
    /// searched off the UI thread, once the typing pauses.
    fn elsewhere(&mut self) -> Option<(PaneId, usize)> {
        let s = &mut self.search;
        if s.query.trim().chars().count() < 2 || !s.matches.is_empty() {
            (s.other_for, s.other_due) = (None, None);
            return None;
        }
        let want = (s.query.clone(), s.case_sensitive);
        if s.other_for.as_ref() != Some(&want) {
            (s.other_for, s.other_due) = (Some(want.clone()), Some(Instant::now() + PAUSE));
        }
        if let Some(due) = s.other_due {
            let wait = due.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                self.ctx.request_repaint_after(wait);
                return None;
            }
            s.other_due = None;
            let mut ids = self.used.clone();
            let mut all = Vec::new();
            self.tabs.iter().for_each(|t| t.root.leaves(&mut all));
            all.retain(|id| !ids.contains(id));
            ids.extend(all);
            let here = self.search.pane;
            let terms: Vec<_> = ids.into_iter().filter(|id| Some(*id) != here).filter_map(|id| Some((id, self.panes.get(&id)?.term.clone()))).collect();
            let (out, ctx, (query, case)) = (self.search.others.clone(), self.ctx.clone(), want.clone());
            let _ = std::thread::Builder::new().name("s-term-find".into()).spawn(move || {
                let found = terms.into_iter().filter_map(|(id, term)| {
                    let n = search::find_in_term(&term.lock(), &query, case).len();
                    (n > 0).then_some((id, n))
                });
                let found = found.collect();
                *out.lock().unwrap_or_else(|e| e.into_inner()) = (query, case, found);
                ctx.request_repaint();
            });
        }
        let (hit, none) = {
            let found = self.search.others.lock().unwrap_or_else(|e| e.into_inner());
            let hit = first_other(&found, &want, self.search.pane, |id| self.panes.contains_key(&id));
            (hit, found.0 == want.0 && found.1 == want.1 && hit.is_none())
        };
        if none {
            // They may print it yet.
            self.search.other_due = Some(Instant::now() + AGAIN);
            self.ctx.request_repaint_after(AGAIN);
        }
        hit
    }

    /// Goes to the pane `id` with the same search.
    fn find_there(&mut self, id: PaneId) {
        if self.focus_pane(id) {
            self.search.pane = Some(id);
            self.search.focus_input = true;
            self.search_refresh(true);
        }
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
            self.search.typing = false;
            return;
        };
        let other = self.elsewhere();
        let there = other.map(|(id, n)| (id, n, self.idents.by_pane.get(&id).map_or_else(|| "another pane".to_string(), |w| w.name.clone())));
        let header_h = self.stage.header;
        let margin = 6.0;
        let inner_w = 336.0_f32.min((pane_rect.width() - 40.0).max(220.0));
        let outer_w = inner_w + margin * 2.0;
        // Over the pane's header, clear of the first line and the time at its end; without a header, beside that time.
        let top_y = pane_rect.min.y + if header_h > 0.0 { (header_h + 6.0 - BAR_H).max(2.0) } else { 10.0 };
        let aside = if header_h > 0.0 || pane_rect.width() < outer_w + TIMES_W + 260.0 { 12.0 } else { TIMES_W };
        let pos = pos2((pane_rect.max.x - outer_w - aside).max(pane_rect.min.x + 8.0), top_y);

        let look = self.look.clone();
        let theme = self.theme.clone();
        let mut changed = false;
        let mut step: isize = 0;
        let mut close = false;
        let mut typing = false;
        let mut go = None;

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

                        // Reserve exact space for: icon(24) + count(54) + Aa(26) + up/down/close(3*24) + spacing(6*4) = 200.
                        let field_w = (inner_w - 204.0).max(70.0);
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
                            // (With no match here, Enter goes where there is one.)
                            match &there {
                                Some((id, ..)) if self.search.matches.is_empty() => go = Some(*id),
                                _ => step = if shift { -1 } else { 1 },
                            }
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
                            "Not here".into()
                        } else {
                            format!("{}/{}", self.search.current + 1, self.search.matches.len())
                        };
                        let (cr, _) = ui.allocate_exact_size(vec2(54.0, 26.0), Sense::hover());
                        let font = if self.search.matches.is_empty() { FontId::proportional(11.5) } else { FontId::monospace(11.0) };
                        ui.painter().text(pos2(cr.max.x - 2.0, cr.center().y), Align2::RIGHT_CENTER, count_text, font, look.ink2);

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
                    // Another pane that has it, and the way there.
                    if let Some((id, n, name)) = &there {
                        ui.add_space(2.0);
                        let (r, resp) = ui.allocate_exact_size(vec2(inner_w, 28.0), crate::app::CLICK);
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{n} in {name}")));
                        let p = ui.painter();
                        p.rect_filled(r, 7.0, look.ink1.gamma_multiply(if resp.hovered() { 0.10 } else { 0.05 }));
                        icons::draw(p, Icon::ChevronRight, icons::center_rect(pos2(r.min.x + 13.0, r.center().y), 10.0), look.ink2);
                        let count = p.text(pos2(r.min.x + 26.0, r.center().y), Align2::LEFT_CENTER, format!("{n} in"), look::ui(12.5, W::Regular), look.ink2);
                        let end = look::key_hint(p, &look, pos2(r.max.x - 5.0, r.center().y), "⏎", 18.0).min.x - 8.0;
                        look::text_cut(p, pos2(count.max.x + 5.0, r.center().y), name, look::ui(12.5, W::Medium), look.ink1, end - count.max.x - 5.0);
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Go to that pane with this search (Enter)").clicked() {
                            go = Some(*id);
                        }
                    }
                });
            });

        self.search.typing = typing;
        if changed {
            self.search_refresh(true);
        }
        if step != 0 {
            self.search_step(step);
        }
        if let Some(id) = go {
            self.find_there(id);
        }
        if close {
            self.search.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What came back is offered only for the words in the field now, and only a pane that is still there.
    #[test]
    fn the_offer_is_for_what_is_typed() {
        let found: Elsewhere = ("token".into(), false, vec![(3, 2), (5, 7)]);
        let want = |q: &str, case| (q.to_string(), case);
        assert_eq!(first_other(&found, &want("token", false), Some(1), |_| true), Some((3, 2)));
        assert_eq!(first_other(&found, &want("token", false), Some(3), |_| true), Some((5, 7)));
        assert_eq!(first_other(&found, &want("token", false), Some(1), |id| id != 3), Some((5, 7)));
        assert_eq!(first_other(&found, &want("tokens", false), Some(1), |_| true), None);
        assert_eq!(first_other(&found, &want("token", true), Some(1), |_| true), None);
    }
}
