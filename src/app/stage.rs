//! The stage's head: the tab's name and how many panes it has, the island (the command field that opens the palette
//! and Ask S-term) centred on the stage, the segmented control that opens the inspector's views, and the window
//! buttons. Its empty space moves the frameless window and a double click maximizes it. Its container is in
//! `regions.rs`.

use egui::{pos2, vec2, Align2, Color32, Id, Rect, Stroke};

use super::chrome::Act;
use super::look::{self, Look, W};
use super::{STerm, CLICK};
use crate::icons::{self, Icon};
use crate::sidebar::Tab as View;

/// The head's height, above the panes.
pub(super) const HEAD_H: f32 = 56.0;
/// The island at rest.
const ISLAND: egui::Vec2 = egui::vec2(420.0, 36.0);
/// Each window button.
const WB: egui::Vec2 = egui::vec2(36.0, 28.0);

/// The inspector's views, as the segmented control names them.
const VIEWS: [(View, &str, Icon); 4] = [(View::Files, "Files", Icon::Files), (View::Changes, "Review", Icon::Git), (View::History, "History", Icon::History), (View::Launch, "Launchpad", Icon::Play)];

impl STerm {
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
        // Set again by the rename field while it has the keyboard. A rename of a tab that is no longer the one shown
        // keeps what was typed.
        self.tab_typing = false;
        if let Some((ri, draft, _)) = self.renaming_tab.take_if(|(i, ..)| *i != self.active) {
            let name = draft.trim().to_string();
            if let Some(t) = self.tabs.get_mut(ri) {
                t.custom_title = (!name.is_empty()).then_some(name);
            }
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

        // ---- the segmented control: the inspector's views
        let open = self.sidebar.open.then(|| self.sidebar.view());
        let changes = self.sidebar.snapshot().and_then(|s| s.git.as_ref().map(|g| g.changes.len())).unwrap_or(0);
        let launching = self.any_launch_busy();
        let p = ui.painter().clone();
        let full: Vec<f32> = VIEWS.iter().map(|(v, name, _)| p.layout_no_wrap(name.to_string(), look::ui(13.0, W::Medium), look.ink2).size().x + 20.0 + if *v == View::Changes && changes > 0 { 22.0 } else { 0.0 }).collect();
        let full_w: f32 = full.iter().sum::<f32>() + 2.0 * (VIEWS.len() - 1) as f32 + 4.0;
        // Settings is a page on the stage: the stage is titled after it while it is open.
        let alone = self.tab().filter(|t| t.custom_title.is_none() && matches!(t.root, crate::layout::Node::Leaf(_)) && self.launched(t.focus).is_none()).and_then(|t| self.idents.by_pane.get(&t.focus)).filter(|w| w.tool.is_some() || w.run.is_some());
        // One pane at work: the stage is titled after it, and where it works comes under that.
        let place = self.base_tab_name(self.active);
        let title = if self.settings_open { "Settings".to_string() } else { alone.map_or_else(|| place.clone(), |w| super::panes::short(&w.name, 60)) };
        let n = self.tab().map(|t| {
            let mut v = Vec::new();
            t.root.leaves(&mut v);
            v.len()
        });
        let left = head.min.x + 32.0;
        let title_w = p.layout_no_wrap(title.clone(), look::display(22.0), look.ink1).size().x + 90.0;
        // Words while there is room for a useful island beside them, icons after that.
        let words = right - full_w - 16.0 - (left + title_w.min(260.0) + 16.0) >= 280.0;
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
                p.rect_filled(Rect::from_min_max(pos2(x0, at.min.y), pos2(x1, at.max.y)), 8.0, look.raised2.gamma_multiply(shown));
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
                if *view == View::Changes && changes > 0 {
                    p.text(pos2(tr.max.x + 6.0, r.center().y), Align2::LEFT_CENTER, changes.min(999).to_string(), look::mono(11.0), look.ink3);
                }
            } else {
                icons::draw(&p, *icon, icons::center_rect(r.center(), 16.0), ink);
                if *view == View::Changes && changes > 0 {
                    p.circle_filled(pos2(r.max.x - 7.0, r.min.y + 7.0), 3.0, look.accent);
                }
            }
            if *view == View::Launch && launching {
                p.circle_filled(pos2(r.max.x - 6.0, r.min.y + 6.0), 3.0, look.good);
            }
            let key = match view {
                View::History => self.keys_for("history").map(|k| format!(" ({k})")).unwrap_or_default(),
                _ => String::new(),
            };
            let tip = match view {
                View::Changes => format!("Review{}: what changed, beside the panes", self.keys_for("review").map(|k| format!(" ({k})")).unwrap_or_default()),
                View::Launch if launching => "Launchpad: a launcher is running".into(),
                _ => format!("{name}{key}"),
            };
            let tip = if on { format!("{tip}  ·  Click to close") } else { tip };
            if resp.on_hover_text(tip).clicked() {
                acts.push(Act::View(*view));
            }
        }

        // ---- the title: the tab's name, and how many panes, or the field that renames it
        let caption = match n {
            Some(1) if alone.is_some() => place,
            Some(1) | None => "1 pane".to_string(),
            Some(n) => format!("{n} panes"),
        };
        let tab = self.tab();
        let caption = match tab {
            Some(t) if t.zoomed.is_some() && n.unwrap_or(1) > 1 => format!("{caption} · one maximized"),
            _ => caption,
        };
        let caption = if tab.is_some_and(|t| t.broadcast) { format!("{caption} · broadcasting") } else { caption };
        let caption = if self.settings_open { "Changes apply and save as you make them".to_string() } else { caption };
        let room = (seg.min.x - 16.0 - left).max(40.0);
        // The island takes what is left between the title and the segmented control, centred on the stage if it can.
        let renaming = self.renaming_tab.as_ref().is_some_and(|(i, ..)| *i == self.active);
        let tr = if renaming {
            self.rename_field(ui, &look, Rect::from_min_max(pos2(left - 4.0, cy - 16.0), pos2(left + room.min(360.0), cy + 16.0)));
            Rect::from_min_max(pos2(left, cy - 14.0), pos2(left + room.min(360.0), cy + 14.0))
        } else {
            let tmax = (room * 0.45).clamp(40.0, 420.0);
            let tr = look::text_cut(&p, pos2(left, cy), &title, look::display(22.0), look.ink1, tmax);
            let cr = look::text_cut(&p, pos2(tr.max.x + 12.0, cy + 2.0), &caption, look::ui(12.5, W::Regular), look.ink2, (room - tr.width() - 12.0).max(0.0));
            let hit = tr.union(cr);
            let resp = ui.interact(hit, Id::new("s-term-stage-title"), CLICK);
            let grid = self.focused().map(|p| format!("  ·  {}×{}", p.size.cols, p.size.rows)).unwrap_or_default();
            if resp.double_clicked() {
                acts.push(Act::StartRename(self.active));
            }
            resp.on_hover_text(format!("{title}  ·  {caption}{grid}  ·  Double-click to rename"));
            hit
        };

        // ---- the island: centred on the stage, a little narrower rather than off centre; moved aside, then shrunk,
        // when the title and the views leave less room
        let lo = tr.max.x + 24.0;
        let hi = seg.min.x - 16.0;
        let c = head.center().x;
        let centred = 2.0 * (c - lo).min(hi - c);
        let w = if centred >= 340.0 { ISLAND.x.min(centred) } else { ISLAND.x.min(hi - lo) };
        if w >= 36.0 {
            let w = if w < 160.0 { 36.0 } else { w };
            let x0 = (c - w / 2.0).clamp(lo, (hi - w).max(lo));
            let r = Rect::from_min_size(pos2(x0, cy - ISLAND.y / 2.0), vec2(w, ISLAND.y));
            if self.island(ui, &look, r) {
                acts.push(Act::Ask);
            }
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
        crate::glass::float(p, r, round, crate::theme::lerp_color(look.raised2, look.line, 0.35 * hot), &self.theme);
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
    fn rename_field(&mut self, ui: &mut egui::Ui, look: &Look, r: Rect) {
        let mut done: Option<Option<String>> = None;
        let Some((ri, draft, focus_once)) = self.renaming_tab.as_mut() else { return };
        let ri = *ri;
        ui.painter().rect_filled(r, 8.0, look.sunk);
        ui.painter().rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0_f32, look.accent));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(r.shrink2(vec2(6.0, 0.0))), |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let edit = egui::TextEdit::singleline(draft).id(Id::new(("s-term-tab-rename", ri))).frame(false).font(look::display(20.0)).text_color(look.ink1).desired_width(r.width() - 12.0);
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
            self.tab_typing = false;
            if let (Some(name), Some(t)) = (res, self.tabs.get_mut(ri)) {
                t.custom_title = (!name.is_empty()).then_some(name);
            }
        }
    }
}
