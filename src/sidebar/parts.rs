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
