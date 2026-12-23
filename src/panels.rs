//! What Files, History and Launchpad share beside `s_style::panel`: a text field whose id is the app's own (the panel's field
//! takes one from its place, and loses the keyboard when a part above it comes or goes), and the foot that takes back what
//! was just deleted.

use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align, Align2, FontId, Id, Rect, Response, Sense, Shape, Stroke, TextEdit};
use s_style::panel::{self, Action};
use s_style::tokens::{radius, role};

use crate::icons::{self, Icon};
use crate::theme::Theme;

/// The tip of a panel's ×.
pub const HIDE: &str = "Hide panel (Ctrl+Shift+B)";
/// A one-line field's height.
pub const FIELD_H: f32 = 32.0;
/// The foot with Undo: its height, and how long it stays.
pub const UNDO_H: f32 = 50.0;
pub const UNDO_FOR: Duration = Duration::from_secs(20);

/// A field in `r` with the family's look and the id `id`: `text`, `lines` high (1: Enter leaves it; more, and it grows), in mono
/// for paths and commands.
/// `left` and `right` is the room for what is drawn in it before and after the text.
pub fn field(ui: &mut egui::Ui, theme: &Theme, id: Id, r: Rect, text: &mut String, hint: &str, (lines, mono): (usize, bool), (left, right): (f32, f32)) -> Response {
    let ground = ui.painter().add(Shape::Noop);
    let font = if mono { FontId::monospace(role::SMALL.size) } else { role::BODY.font(ui.ctx()) };
    // Several lines: as high as what is written, and at least `lines`.
    let r = if lines > 1 {
        let (line, all) = ui.fonts(|f| (f.row_height(&font), f.layout(text.clone(), font.clone(), theme.ink.primary, r.width() - left - right).size().y));
        Rect::from_min_size(r.min, vec2(r.width(), all.max(line * lines as f32) + 16.0))
    } else {
        r
    };
    let edit = if lines > 1 { TextEdit::multiline(text).desired_rows(lines) } else { TextEdit::singleline(text).vertical_align(Align::Center) };
    let (above, below) = if lines > 1 { (8.0, 8.0) } else { (0.0, 0.0) };
    let edit = edit.id(id).frame(false).margin(egui::Margin { left, right, top: above, bottom: below }).min_size(r.size()).desired_width(r.width() - left - right).font(font).text_color(theme.ink.primary).hint_text(egui::RichText::new(hint).color(theme.ink.secondary));
    let resp = ui.put(r, edit);
    let on = ui.memory(|m| m.has_focus(id));
    let edge = if on { theme.line.focus } else if resp.hovered() { theme.line.strong } else { theme.line.subtle };
    let width = if on { 1.5 } else { 1.0 };
    let whole = r.union(resp.rect);
    ui.painter().set(ground, Shape::Vec(vec![Shape::rect_filled(whole, radius::M, theme.surface.sunk), Shape::rect_stroke(whole.shrink(width / 2.0), radius::M, Stroke::new(width, edge))]));
    resp
}

/// A field that narrows what is under it: a magnifier, what is typed, a × while there is something, and the key that leads
/// there (`key`) while there is nothing and room for it. Esc empties it and gives the keyboard back.
pub fn search(ui: &mut egui::Ui, theme: &Theme, id: Id, r: Rect, text: &mut String, hint: &str, key: &str) -> Response {
    let clear = !text.is_empty();
    let resp = field(ui, theme, id, r, text, hint, (1, false), (32.0, if clear { 30.0 } else { 8.0 }));
    let on = ui.memory(|m| m.has_focus(id));
    let mid = r.center().y;
    icons::draw(ui.painter(), Icon::Search, icons::center_rect(pos2(r.min.x + 17.0, mid), 14.0), if on { theme.ink.primary } else { theme.ink.secondary });
    if !text.is_empty() {
        let at = Rect::from_center_size(pos2(r.max.x - 16.0, mid), vec2(24.0, 24.0));
        if panel::icon_button(ui, theme, id.with("clear"), at, &Action::new(Icon::Close, "Clear")).clicked() {
            text.clear();
        }
    } else if !on && !key.is_empty() {
        let font = role::CAPTION.font(ui.ctx());
        let (words, said) = (ui.painter().layout_no_wrap(hint.into(), role::BODY.font(ui.ctx()), theme.ink.secondary).size().x, ui.painter().layout_no_wrap(key.into(), font.clone(), theme.ink.secondary).size().x);
        if 32.0 + words + 12.0 + said + 10.0 <= r.width() {
            ui.painter().text(pos2(r.max.x - 10.0, mid), Align2::RIGHT_CENTER, key, font, theme.ink.secondary);
        }
    }
    // (egui has already taken the focus from the field when Esc was pressed in it.)
    if (on || resp.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        text.clear();
        resp.surrender_focus();
    }
    resp
}

/// Whether what went at `since` can still be taken back; the window is drawn again when that ends.
pub fn undo_stands(ctx: &egui::Context, since: Instant) -> bool {
    let left = UNDO_FOR.saturating_sub(since.elapsed());
    if !left.is_zero() {
        ctx.request_repaint_after(left + Duration::from_millis(30));
    }
    !left.is_zero()
}

/// A panel's foot that says what went (`text`) and takes it back. Returns whether Undo was pressed.
pub fn undo(ui: &mut egui::Ui, theme: &Theme, text: &str) -> bool {
    let r = Rect::from_min_size(ui.max_rect().min, vec2(ui.max_rect().width(), 26.0));
    let at = Rect::from_min_max(pos2(r.max.x - 60.0, r.min.y), r.max);
    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::right_to_left(Align::Center)));
    let hit = s_style::widgets::button(&mut right, theme, s_style::widgets::Kind::Secondary, None, "Undo", true).clicked();
    let font = role::SMALL.font(ui.ctx());
    let text = s_style::chrome::elide_title(ui.painter(), text, &font, at.min.x - 12.0 - r.min.x);
    ui.painter().text(pos2(r.min.x, r.center().y), Align2::LEFT_CENTER, &text, font, theme.ink.primary);
    ui.allocate_rect(r, Sense::hover());
    hit
}
