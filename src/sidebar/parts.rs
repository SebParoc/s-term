//! What the Explorer and the viewer are drawn with: icon buttons, the few icons s-style doesn't have, the clickable
//! path, and the switch between two views of a file.

use super::*;
use crate::icons::{self, Icon};

/// An icon of s-style's, or one drawn here on the same 16×16 grid.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pic {
    I(Icon),
    /// Opens in another program.
    External,
    Copy,
    Wrap,
    /// More: a menu.
    Dots,
    NewFile,
    NewFolder,
    /// Folds every folder.
    Collapse,
    Minus,
    Refresh,
}

pub(super) fn pic(p: &egui::Painter, pic: Pic, r: Rect, color: Color32) {
    let s = r.width() / 16.0;
    let at = |x: f32, y: f32| r.min + vec2(x, y) * s;
    let stroke = egui::Stroke::new(1.3 * s, color);
    let line = |pts: &[(f32, f32)]| {
        p.add(egui::Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), stroke));
    };
    let plus = |x: f32, y: f32| {
        line(&[(x - 2.4, y), (x + 2.4, y)]);
        line(&[(x, y - 2.4), (x, y + 2.4)]);
    };
    match pic {
        Pic::I(i) => icons::draw(p, i, r, color),
        Pic::External => {
            line(&[(7.0, 3.5), (3.5, 3.5), (3.5, 12.5), (12.5, 12.5), (12.5, 9.0)]);
            line(&[(9.6, 2.8), (13.2, 2.8), (13.2, 6.4)]);
            line(&[(13.0, 3.0), (7.8, 8.2)]);
        }
        Pic::Copy => {
            p.rect_stroke(Rect::from_min_max(at(5.5, 5.5), at(13.5, 13.5)), 1.5 * s, stroke);
            line(&[(3.6, 10.5), (2.5, 10.5), (2.5, 2.5), (10.5, 2.5), (10.5, 3.6)]);
        }
        Pic::Wrap => {
            line(&[(2.5, 4.0), (13.5, 4.0)]);
            line(&[(2.5, 8.0), (11.5, 8.0), (13.2, 9.0), (13.2, 11.0), (11.5, 12.0), (7.6, 12.0)]);
            line(&[(9.6, 10.0), (7.4, 12.0), (9.6, 14.0)]);
            line(&[(2.5, 12.0), (5.0, 12.0)]);
        }
        Pic::Dots => {
            for x in [4.0, 8.0, 12.0] {
                p.circle_filled(at(x, 8.0), 1.25 * s, color);
            }
        }
        Pic::NewFile => {
            line(&[(7.5, 14.0), (3.0, 14.0), (3.0, 2.0), (8.5, 2.0), (11.5, 5.0), (11.5, 8.0)]);
            line(&[(8.5, 2.0), (8.5, 5.0), (11.5, 5.0)]);
            plus(11.5, 12.0);
        }
        Pic::NewFolder => {
            line(&[(7.5, 12.5), (2.0, 12.5), (2.0, 3.5), (6.0, 3.5), (7.5, 5.0), (14.0, 5.0), (14.0, 8.0)]);
            plus(12.0, 12.0);
        }
        Pic::Minus => line(&[(3.5, 8.0), (12.5, 8.0)]),
        Pic::Refresh => {
            let arc = |from: f32, to: f32| (0..=14).map(|i| from + (to - from) * i as f32 / 14.0).map(|a| (8.0 + 5.0 * a.cos(), 8.0 + 5.0 * a.sin())).collect::<Vec<_>>();
            line(&arc(-2.6, 0.5));
            line(&arc(0.55, 3.65));
            line(&[(12.9, 6.9), (12.4, 10.4), (9.2, 9.2)]);
            line(&[(3.1, 9.1), (3.6, 5.6), (6.8, 6.8)]);
        }
        Pic::Collapse => {
            line(&[(4.5, 6.8), (8.0, 3.4), (11.5, 6.8)]);
            line(&[(4.5, 12.6), (8.0, 9.2), (11.5, 12.6)]);
        }
    }
}

/// A square icon button with a tooltip. `on`: lit. Not `enabled`: dim, and clicks do nothing.
pub(super) fn tool(ui: &mut egui::Ui, theme: &Theme, icon: Pic, tip: &str, (enabled, on): (bool, bool)) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), if enabled { CLICK } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, on, tip));
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), enabled && (resp.hovered() || on), 0.1);
    if hover > 0.0 {
        ui.painter().rect_filled(r, 6.0, theme.header_focused.gamma_multiply(hover));
    }
    let ink = if !enabled { theme.ink.tertiary.gamma_multiply(0.45) } else if on { theme.accent } else { lerp_color(theme.ink.secondary, theme.ink.primary, hover) };
    pic(ui.painter(), icon, icons::center_rect(r.center(), 15.0), ink);
    resp.on_hover_text(tip)
}

/// A button with an icon and a word (only the icon when `short`).
pub(super) fn labelled(ui: &mut egui::Ui, theme: &Theme, icon: Pic, label: &str, tip: &str, short: bool) -> bool {
    if short {
        return tool(ui, theme, icon, &format!("{label}: {tip}"), (true, false)).clicked();
    }
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(12.5), theme.ink.primary);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 36.0, 26.0), CLICK);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
    ui.painter().rect_filled(r, 7.0, lerp_color(theme.header, theme.header_focused, hover));
    pic(ui.painter(), icon, icons::center_rect(pos2(r.min.x + 15.0, r.center().y), 14.0), theme.ink.secondary);
    ui.painter().galley(pos2(r.min.x + 27.0, r.center().y - g.size().y / 2.0), g, theme.ink.primary);
    resp.on_hover_text(tip).clicked()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Plain,
    /// The one most likely wanted.
    Main,
    /// Something goes for good.
    Danger,
}

/// A button with a word or two. Not `enabled`: dim, with `tip` saying why, and clicks do nothing.
pub(super) fn button(ui: &mut egui::Ui, theme: &Theme, label: &str, tip: &str, tone: Tone, enabled: bool) -> bool {
    let (fill, ink) = match tone {
        Tone::Plain => (theme.header_focused, theme.ink.primary),
        Tone::Main => (theme.accent, theme.bar),
        Tone::Danger => (c32(theme.palette[1]).gamma_multiply(0.22), lerp_color(c32(theme.palette[1]), theme.ink.primary, 0.35)),
    };
    let dim = |c: Color32| if enabled { c } else { c.gamma_multiply(0.4) };
    let ink = if !enabled && tone == Tone::Main { theme.ink.tertiary } else { dim(ink) };
    let fill = if !enabled && tone == Tone::Main { theme.header } else { dim(fill) };
    let font = FontId::new(12.5, if tone == Tone::Main { egui::FontFamily::Name(s_style::fonts::SEMIBOLD.into()) } else { egui::FontFamily::Proportional });
    let mut job = egui::text::LayoutJob::simple_singleline(label.into(), font, ink);
    job.wrap = egui::text::TextWrapping { max_width: (ui.available_width() - 22.0).max(60.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = ui.painter().layout_job(job);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 22.0, 26.0), if enabled { CLICK } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), enabled && resp.hovered(), 0.1);
    ui.painter().rect_filled(r, 7.0, lerp_color(fill, lerp_color(fill, theme.ink.primary, 0.16), hover));
    ui.painter().galley(r.center() - g.size() / 2.0, g, ink);
    let resp = if tip.is_empty() { resp } else { resp.on_hover_text(tip) };
    resp.clicked()
}

/// The button of a box that ends in one act: its label, with its `key` beside it where there is one. Not `enabled`, the label
/// says what is missing, as readable as any other.
pub(super) fn main_button(ui: &mut egui::Ui, theme: &Theme, label: &str, key: &str, tip: &str, tone: Tone, enabled: bool) -> bool {
    let main = tone == Tone::Main && enabled;
    let (fill, ink) = if main { (theme.accent, theme.bar) } else { (theme.header_focused, if enabled { theme.ink.primary } else { theme.ink.secondary }) };
    let g = ui.painter().layout_no_wrap(label.into(), FontId::new(13.0, egui::FontFamily::Name(s_style::fonts::SEMIBOLD.into())), ink);
    let k = (!key.is_empty()).then(|| ui.painter().layout_no_wrap(key.into(), FontId::monospace(11.0), ink));
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + k.as_ref().map_or(0.0, |k| k.size().x + 10.0) + 24.0, 28.0), if enabled { CLICK } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), enabled && resp.hovered(), 0.1);
    ui.painter().rect_filled(r, 8.0, lerp_color(fill, lerp_color(fill, theme.ink.primary, 0.16), hover));
    let y = r.center().y;
    if let Some(k) = k {
        ui.painter().galley(pos2(r.max.x - 12.0 - k.size().x, y - k.size().y / 2.0), k, ink);
    }
    ui.painter().galley(pos2(r.min.x + 12.0, y - g.size().y / 2.0), g, ink);
    let resp = if tip.is_empty() { resp } else { resp.on_hover_text(tip) };
    resp.clicked()
}

/// An agent's tile, the roster's made small: its colour with its tool's glyph, its middle at `c`.
pub(super) fn tile(p: &egui::Painter, theme: &Theme, tool: &str, hue: Color32, c: egui::Pos2, d: f32) {
    crate::app::look::tile(p, &crate::app::look::Look::of(theme), tool, hue, false, c, d);
}

/// A row of a list to tick, with what is known of it under its name. `on` is None for one that can't be ticked.
pub(super) fn check(ui: &mut egui::Ui, theme: &Theme, id: impl std::hash::Hash, name: &str, right: &str, notes: &[(String, Color32)], on: Option<bool>) -> egui::Response {
    let w = ui.available_width();
    let mut job = egui::text::LayoutJob::default();
    let font = FontId::proportional(12.5);
    for (i, (s, c)) in notes.iter().enumerate() {
        if i > 0 {
            job.append("\n", 0.0, egui::TextFormat::simple(font.clone(), *c));
        }
        job.append(s, 0.0, egui::TextFormat::simple(font.clone(), *c));
    }
    job.wrap.max_width = w - 24.0;
    let below = ui.painter().layout_job(job);
    let (_, r) = ui.allocate_space(vec2(w, 33.0 + below.size().y));
    let resp = ui.interact(r, Id::new(id), if on.is_some() { CLICK } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, on.is_some(), on == Some(true), name));
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), on.is_some() && resp.hovered(), 0.1);
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    ui.painter().rect_filled(r.expand2(vec2(12.0, 0.0)), 8.0, theme.header.gamma_multiply(hover));
    if let Some(on) = on {
        let b = Rect::from_center_size(pos2(r.min.x + 7.5, r.min.y + 16.0), vec2(15.0, 15.0));
        if on {
            p.rect_filled(b, 4.0, theme.accent);
            icons::draw(&p, Icon::Check, b.shrink(1.5), theme.bar);
        } else {
            p.rect_stroke(b, 4.0, egui::Stroke::new(1.2_f32, theme.ink.tertiary));
        }
    }
    let x = r.min.x + 24.0;
    let a = p.text(pos2(r.max.x, r.min.y + 16.0), Align2::RIGHT_CENTER, right, FontId::proportional(12.5), theme.ink.secondary);
    let font = FontId::proportional(13.0);
    let name = s_style::chrome::elide_title(&p, name, &font, a.min.x - x - 8.0);
    p.text(pos2(x, r.min.y + 16.0), Align2::LEFT_CENTER, name, font, if on.is_some() { theme.text } else { theme.ink.secondary });
    p.galley(pos2(x, r.min.y + 26.0), below, theme.ink.secondary);
    resp
}

/// A switch between views: `labels` side by side, `cur` lit. The one clicked, if it is another.
pub(super) fn switch(ui: &mut egui::Ui, theme: &Theme, labels: &[(&str, &str)], cur: usize) -> Option<usize> {
    let font = FontId::proportional(12.0);
    let gs: Vec<_> = labels.iter().map(|(l, _)| ui.painter().layout_no_wrap(l.to_string(), font.clone(), theme.ink.primary)).collect();
    let w: f32 = gs.iter().map(|g| g.size().x + 18.0).sum::<f32>() + 4.0;
    let (r, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
    ui.painter().rect_filled(r, 7.0, theme.header.gamma_multiply(0.7));
    let (mut x, mut out) = (r.min.x + 2.0, None);
    for (i, g) in gs.into_iter().enumerate() {
        let b = Rect::from_min_size(pos2(x, r.min.y + 2.0), vec2(g.size().x + 18.0, 20.0));
        x = b.max.x;
        let resp = ui.interact(b, ui.id().with(("s-term-switch", labels[i].0)), CLICK);
        let ink = if i == cur {
            ui.painter().rect_filled(b, 5.0, theme.header_focused);
            theme.ink.primary
        } else if resp.hovered() {
            theme.ink.primary
        } else {
            theme.ink.secondary
        };
        ui.painter().galley_with_override_text_color(b.center() - g.size() / 2.0, g, ink);
        if resp.on_hover_text(labels[i].1).clicked() && i != cur {
            out = Some(i);
        }
    }
    out
}

/// The folders of `path` as a path to click on, the home folder as `~`, in `max_w`: what doesn't fit is left out from
/// the start. `last`: how the last part is drawn. Returns the folder clicked.
pub(super) fn crumbs(ui: &mut egui::Ui, theme: &Theme, path: &Path, size: f32, last: Color32, max_w: f32) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.parent().is_some());
    let mut parts: Vec<(String, PathBuf)> = vec![];
    for a in path.ancestors() {
        if home.as_deref() == Some(a) {
            parts.push(("~".into(), a.to_path_buf()));
            break;
        }
        parts.push((a.file_name().map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned()), a.to_path_buf()));
    }
    let font = FontId::proportional(size);
    let (gap, h) = (9.0, size + 7.0);
    // (From the last part back, as many as fit.)
    let mut shown = vec![];
    let mut w = 0.0;
    for (i, (name, p)) in parts.into_iter().enumerate() {
        let mut job = egui::text::LayoutJob::simple_singleline(name, font.clone(), if i == 0 { last } else { theme.ink.tertiary });
        job.wrap = egui::text::TextWrapping { max_width: if i == 0 { max_w } else { 220.0 }, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let g = ui.painter().layout_job(job);
        if i > 0 && w + gap + g.size().x + 14.0 > max_w {
            shown.push((None, p));
            break;
        }
        w += g.size().x + gap;
        shown.push((Some(g), p));
    }
    shown.reverse();
    let (r, _) = ui.allocate_exact_size(vec2(max_w.min(w + 14.0), h), Sense::hover());
    let (mut x, mut out) = (r.min.x, None);
    let n = shown.len();
    for (i, (g, p)) in shown.into_iter().enumerate() {
        let g = g.unwrap_or_else(|| ui.painter().layout_no_wrap("…".into(), font.clone(), theme.ink.tertiary));
        let b = Rect::from_min_size(pos2(x, r.min.y), vec2(g.size().x, h));
        let resp = ui.interact(b.expand2(vec2(2.0, 0.0)), ui.id().with(("s-term-crumb", &p)), CLICK);
        let at = pos2(x, b.center().y - g.size().y / 2.0);
        if resp.hovered() {
            ui.painter().galley_with_override_text_color(at, g, theme.accent);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        } else {
            let ink = if i + 1 == n { last } else { theme.ink.tertiary };
            ui.painter().galley(at, g, ink);
        }
        x = b.max.x + gap;
        if i + 1 < n {
            icons::draw(ui.painter(), Icon::ChevronRight, icons::center_rect(pos2(b.max.x + gap / 2.0, b.center().y + 0.5), 7.0), theme.ink.tertiary.gamma_multiply(0.7));
        }
        if resp.on_hover_text(p.to_string_lossy()).clicked() {
            out = Some(p);
        }
    }
    out
}
