//! Roster's look: the surfaces, inks and type of the frame, derived from the theme so that every theme keeps its
//! ground, ink and accent, and the small things the roster and the stage draw with (key hints, badges,
//! buttons, the state marks). Moves to s-style when it has Roster's tokens.

use egui::{pos2, vec2, Align2, Color32, FontFamily, FontId, Painter, Pos2, Rect, Shape, Stroke};
use s_style::color::reach;
use s_style::{c32, Rgb, Theme};

use crate::icons::{self, Icon};

/// The window's surfaces and inks, in steps from the theme's terminal ground: the frame (window and roster) 12 %
/// darker, the stage 4.5 % toward the ink, raised 8.5 %, raised 2 13 %, sunk 30 % darker. The quiet ink is made
/// to read at 4.5:1 on the stage and on raised cards. A light theme (`crate::theme::LIGHT`) names its own steps, the other way
/// round: the panes are the lightest, raised nearly so, and raised 2 (a chip, a hover, a quiet button) is a step darker.
#[derive(Clone, Debug)]
pub(super) struct Look {
    /// The theme it was made from.
    pub id: &'static str,
    pub frame: Color32,
    pub stage: Color32,
    pub raised: Color32,
    pub raised2: Color32,
    /// What lies on a sunk track or floats over the head: the open view's thumb, the island. Raised 2 on dark, white on light.
    pub lifted: Color32,
    pub sunk: Color32,
    pub ink1: Color32,
    pub ink2: Color32,
    pub ink3: Color32,
    pub hair: Color32,
    pub line: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    /// Ink on a disc of `bad`.
    pub on_bad: Color32,
    /// The waiting badge, disc and pill, seen from across the room (`warn` itself on dark; there `warn` is text too, which
    /// a full amber can't be on white), and the dark ink on it.
    pub warn_fill: Color32,
    pub on_warn: Color32,
    /// A light theme: dark ink on a light ground.
    pub light: bool,
    /// The panes' ground, for `ink_of` and `unfocused`.
    theme: Theme,
}

fn rgb_of(c: Color32) -> Rgb {
    Rgb { r: c.r(), g: c.g(), b: c.b() }
}

fn scale(c: Rgb, f: f32) -> Color32 {
    let ch = |x: u8| (x as f32 * f).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(ch(c.r), ch(c.g), ch(c.b))
}

impl Look {
    pub fn of(theme: &Theme) -> Self {
        if crate::theme::is_light(theme) {
            return Self::on_light(theme);
        }
        let bg = theme.bg;
        let ink = rgb_of(theme.ink.primary);
        let toward = |t: f32| s_style::mix(bg, ink, t);
        let (stage, raised, raised2) = (toward(0.045), toward(0.085), toward(0.13));
        let frame = scale(bg, 0.88);
        let quiet = [rgb_of(frame), rgb_of(stage), rgb_of(raised)];
        let ink2 = c32(reach(rgb_of(theme.ink.secondary), &[rgb_of(frame), rgb_of(stage), rgb_of(raised), rgb_of(raised2)], 4.5, true));
        let ink3 = c32(reach(rgb_of(theme.ink.tertiary), &quiet, 4.5, true));
        Self {
            id: theme.id,
            frame,
            stage,
            raised,
            raised2,
            lifted: raised2,
            sunk: scale(bg, 0.70),
            ink1: theme.ink.primary,
            ink2,
            ink3,
            hair: toward(0.09),
            line: toward(0.15),
            accent: theme.tone.accent.fill,
            on_accent: theme.tone.accent.on,
            good: theme.tone.good.fg,
            warn: theme.tone.warning.fg,
            bad: theme.tone.bad.fg,
            on_bad: Color32::from_rgb(0x1A, 0x05, 0x06),
            warn_fill: theme.tone.warning.fg,
            on_warn: Color32::from_rgb(0x1A, 0x13, 0x00),
            light: false,
            theme: theme.clone(),
        }
    }

    /// A light theme's surfaces are its tokens (`theme.rs` makes and tests them): mixing its ground toward the ink would
    /// make each step up darker, the frame a mid grey and the wells nearly black.
    fn on_light(theme: &Theme) -> Self {
        let (s, ink) = (&theme.surface, &theme.ink);
        Self {
            id: theme.id,
            frame: s.window,
            stage: s.stage,
            raised: s.panel,
            raised2: s.hover,
            lifted: s.overlay,
            sunk: s.sunk,
            ink1: ink.primary,
            ink2: ink.secondary,
            ink3: ink.tertiary,
            hair: theme.line.subtle,
            line: crate::theme::lerp_color(theme.line.subtle, theme.line.strong, 0.30),
            accent: theme.tone.accent.fill,
            on_accent: theme.tone.accent.on,
            good: theme.tone.good.fg,
            warn: theme.tone.warning.fg,
            bad: theme.tone.bad.fg,
            on_bad: theme.tone.bad.on,
            warn_fill: theme.tone.warning.fill,
            on_warn: theme.tone.warning.on,
            light: true,
            theme: theme.clone(),
        }
    }

    /// `ink` made to read at 4.5:1 on a card of `tone` (its tint, and the brighter one under the pointer) over
    /// `ground`.
    pub fn on_tint(ink: Color32, tone: Color32, ground: Color32) -> Color32 {
        let on = |k: f32| s_style::color::over(Self::tint(tone).gamma_multiply(k), rgb_of(ground));
        let dark = s_style::color::luminance(rgb_of(ground)) < 0.2;
        c32(reach(rgb_of(ink), &[on(1.0), on(1.4)], 4.5, dark))
    }

    /// A tone as a tint over the surface under it (14 %). One dark enough to be text on a light theme (no dark theme has
    /// any) tints with its lighter relative.
    pub fn tint(c: Color32) -> Color32 {
        if s_style::color::Oklch::from_color(c).l < 0.6 { crate::theme::bright(c).gamma_multiply(crate::theme::SOFT) } else { c.gamma_multiply(0.14) }
    }

    /// Black at `a` for a shadow or behind a dialog; much less, in the ink's colour, on a light theme.
    pub fn shade(&self, a: u8) -> Color32 {
        crate::theme::shade(&self.theme, a)
    }

    /// What lies over a pane that hasn't the focus, by `k` (0 to 1): it darkens, or on a light theme greys toward the frame.
    pub fn unfocused(&self, k: f32) -> Color32 {
        if self.light { self.frame.gamma_multiply(0.18 * k.clamp(0.0, 1.0)) } else { Color32::from_black_alpha((k * 26.0) as u8) }
    }

    /// An agent's colour (or any made for dark ground) as text, a thin line or an icon.
    pub fn ink_of(&self, c: Color32) -> Color32 {
        crate::theme::ink_of(&self.theme, c)
    }

    /// `c` a little brighter, for a filled button or pill under the pointer; darker where its ink is white.
    pub fn lit(&self, c: Color32, k: f32) -> Color32 {
        crate::theme::lerp_color(c, if self.light { Color32::BLACK } else { Color32::WHITE }, k)
    }
}

impl Default for Look {
    fn default() -> Self {
        Self::of(&Theme::preset("neon"))
    }
}

// ---------------------------------------------------------------------------------------------------- type

/// Inter by weight: Regular, Medium (the default face) or SemiBold.
#[derive(Clone, Copy)]
pub(super) enum W {
    Regular,
    Medium,
    SemiBold,
}

pub(super) fn ui(size: f32, w: W) -> FontId {
    let family = match w {
        W::Regular => FontFamily::Name(s_style::fonts::REGULAR.into()),
        W::Medium => FontFamily::Proportional,
        W::SemiBold => FontFamily::Name(s_style::fonts::SEMIBOLD.into()),
    };
    FontId::new(size, family)
}

/// The display face, for the app's name and the stage's title: Red Hat Display Bold (s-style's, installed by
/// `add_weights`).
pub(super) fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(s_style::fonts::DISPLAY.into()))
}

/// Numbers, times, keys and code.
pub(super) fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// Text with extra space between its letters (overlines want room), placed by `align` at `at`. Returns its rect.
pub(super) fn text(p: &Painter, at: Pos2, align: Align2, s: &str, font: FontId, color: Color32, tracking: f32) -> Rect {
    let mut job = egui::text::LayoutJob::default();
    job.append(s, 0.0, egui::TextFormat { font_id: font, color, extra_letter_spacing: tracking, ..Default::default() });
    let g = p.layout_job(job);
    let r = align.anchor_size(at, g.size());
    p.galley(r.min, g, color);
    r
}

/// Text cut with "…" to `max_w`, placed with its left end at `at` (vertically centred). Returns its rect.
pub(super) fn text_cut(p: &Painter, at: Pos2, s: &str, font: FontId, color: Color32, max_w: f32) -> Rect {
    let mut job = egui::text::LayoutJob::simple_singleline(s.to_string(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max_w.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = p.layout_job(job);
    let r = Align2::LEFT_CENTER.anchor_size(at, g.size());
    p.galley(r.min, g, color);
    r
}

/// Where an agent works, "project ⎇ branch", with s-style's branch icon in place of the sign (the fonts draw it
/// badly), cut with "…" to `max_w`; any other place as text. Returns its rect.
pub(super) fn place_cut(p: &Painter, at: Pos2, s: &str, font: FontId, color: Color32, max_w: f32) -> Rect {
    let Some((project, branch)) = s.split_once(" ⎇ ") else { return text_cut(p, at, &path_fit(p, s, &font, max_w), font, color, max_w) };
    let a = text_cut(p, at, project, font.clone(), color, max_w);
    let left = at.x + max_w - a.max.x - 18.0;
    if left < 24.0 {
        return a;
    }
    icons::draw(p, Icon::Git, icons::center_rect(pos2(a.max.x + 9.0, at.y), 12.0), color);
    a.union(text_cut(p, pos2(a.max.x + 18.0, at.y), branch, font, color, left))
}

/// A path that doesn't fit in `max_w` loses its start, at a "/" ("…/s-term/main"), so the folder's own name shows;
/// any other text is returned whole, for a cut at its end.
pub(super) fn path_fit(p: &Painter, s: &str, font: &FontId, max_w: f32) -> String {
    if !(s.starts_with('~') || s.starts_with('/')) {
        return s.to_string();
    }
    let cut = s_style::chrome::elide_title(p, s, font, max_w);
    match cut.strip_prefix('…').and_then(|rest| rest.find('/').map(|i| &rest[i..])) {
        Some(tail) if tail.len() > 1 => format!("…{tail}"),
        _ => cut,
    }
}

/// A section's overline: 11 SemiBold capitals, tracked, in the quiet ink. Returns its rect.
pub(super) fn overline(p: &Painter, at: Pos2, s: &str, color: Color32, max_w: f32) -> Rect {
    let mut job = egui::text::LayoutJob::default();
    job.append(&s.to_uppercase(), 0.0, egui::TextFormat { font_id: ui(11.0, W::SemiBold), color, extra_letter_spacing: 0.6, ..Default::default() });
    job.wrap = egui::text::TextWrapping { max_width: max_w.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = p.layout_job(job);
    let r = Align2::LEFT_CENTER.anchor_size(at, g.size());
    p.galley(r.min, g, color);
    r
}

// ---------------------------------------------------------------------------------------------------- marks

/// A key hint ("Ctrl+Shift+P"): sunk, a hairline, mono. Placed with its right end at `right` (vertically centred).
/// Returns its rect.
pub(super) fn key_hint(p: &Painter, look: &Look, right: Pos2, keys: &str, h: f32) -> Rect {
    let g = p.layout_no_wrap(keys.to_string(), mono(if h < 20.0 { 10.5 } else { 11.0 }), look.ink2);
    let r = Rect::from_min_max(pos2(right.x - g.size().x - 12.0, right.y - h / 2.0), pos2(right.x, right.y + h / 2.0));
    p.rect_filled(r, 5.0, look.sunk);
    p.rect_stroke(r.shrink(0.5), 5.0, Stroke::new(1.0_f32, look.hair));
    p.galley(pos2(r.min.x + 6.0, r.center().y - g.size().y / 2.0), g, look.ink2);
    r
}

/// The waiting mark: a warning disc with a dark "!".
pub(super) fn wait_disc(p: &Painter, look: &Look, c: Pos2, d: f32) {
    p.circle_filled(c, d / 2.0, look.warn_fill);
    p.text(c + vec2(0.0, 0.5), Align2::CENTER_CENTER, "!", ui((d * 0.7).round(), W::SemiBold), look.on_warn);
}

/// The working mark: a faint ring with an arc of `color` turning on it (still when `turn` is None). An agent's colour comes
/// through `Look::ink_of`.
pub(super) fn arc(p: &Painter, c: Pos2, d: f32, color: Color32, turn: Option<f64>) {
    let r = d / 2.0 - 0.75;
    let ring = if p.ctx().style().visuals.dark_mode { Color32::from_white_alpha(28) } else { color.gamma_multiply(0.22) };
    p.circle_stroke(c, r, Stroke::new(1.5_f32, ring));
    let start = turn.map_or(-0.6, |t| (t * 4.0 % std::f64::consts::TAU) as f32);
    let n = 24;
    let pts: Vec<Pos2> = (0..=n).map(|i| start + std::f32::consts::PI * i as f32 / n as f32).map(|a| c + vec2(a.cos(), a.sin()) * r).collect();
    p.add(Shape::line(pts, Stroke::new(1.5_f32, color)));
}

/// What an agent is doing, as one mark: a turning arc while it works, a good tick when it is done, a warning disc
/// while it waits for the user, a bad disc when it failed. Nothing while idle.
pub(super) fn state_mark(p: &Painter, look: &Look, c: Pos2, state: Option<crate::status::State>, hue: Color32, turn: Option<f64>) {
    use crate::status::State;
    match state {
        Some(State::Working) => arc(p, c, 16.0, look.ink_of(hue), turn),
        Some(State::Done) => icons::draw(p, Icon::Check, icons::center_rect(c, 16.0), look.good),
        Some(State::Blocked) => wait_disc(p, look, c, 16.0),
        Some(State::Error) => {
            p.circle_filled(c, 8.0, look.bad);
            p.text(c + vec2(0.0, 0.5), Align2::CENTER_CENTER, "!", ui(11.0, W::SemiBold), look.on_bad);
        }
        _ => {}
    }
}

/// An agent's tile in a pane's header, the roster's made small: its colour with its tool's glyph in dark ink; dimmed, the
/// glyph in the colour, while it is `quiet`. The glyphs are pixel art: at this size they are drawn pixel for pixel.
pub(super) fn tile(p: &Painter, look: &Look, tool: &str, hue: Color32, quiet: bool, c: Pos2, d: f32) {
    let (fill, ink) = if quiet { (crate::theme::lerp_color(look.frame, hue, 0.28), hue) } else { (hue, Color32::from_rgb(0x10, 0x12, 0x18)) };
    p.rect_filled(Rect::from_center_size(c, vec2(d, d)), 6.0, fill);
    crate::usage_ui::tool_glyph(tool, p, c, if tool == "codex" { 5.5 } else { 4.0 }, ink, 0.0);
}

// ---------------------------------------------------------------------------------------------------- controls

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// The one thing to do: the accent fill.
    Primary,
    /// Raised 2, a strong line.
    Secondary,
}

/// How wide a button is for `label`, `h` high (24: small, 32: regular).
pub(super) fn button_w(p: &Painter, label: &str, h: f32) -> f32 {
    let size = if h < 30.0 { 12.0 } else { 13.0 };
    p.layout_no_wrap(label.to_string(), ui(size, W::SemiBold), Color32::WHITE).size().x + if h < 30.0 { 20.0 } else { 28.0 }
}

/// A button in `r` that never takes the keyboard (`CLICK`): Tab, Space and Enter stay with the shell.
pub(super) fn button(ui_: &mut egui::Ui, look: &Look, r: Rect, label: &str, kind: Kind, id: egui::Id) -> egui::Response {
    let resp = ui_.interact(r, id, super::CLICK);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let hot = ui_.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
    let p = ui_.painter();
    let round = if r.height() < 30.0 { 7.0 } else { 8.0 };
    let (fill, ink) = match kind {
        Kind::Primary => (look.lit(look.accent, 0.12 * hot), look.on_accent),
        Kind::Secondary => (crate::theme::lerp_color(look.raised2, look.line, 0.5 * hot), look.ink1),
    };
    if fill.a() > 0 {
        p.rect_filled(r, round, fill);
    }
    if kind == Kind::Secondary {
        p.rect_stroke(r.shrink(0.5), round, Stroke::new(1.0_f32, look.line));
    }
    let size = if r.height() < 30.0 { 12.0 } else { 13.0 };
    p.text(r.center(), Align2::CENTER_CENTER, label, ui(size, W::SemiBold), ink);
    if resp.hovered() {
        ui_.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A dialog's main button, which takes the keyboard's focus as the others of a dialog do, with the key that presses it. While it
/// can't be pressed it is plain, and what it would do still reads.
pub(super) fn main_button(ui_: &mut egui::Ui, theme: &Theme, label: &str, key: Option<&str>, ready: bool) -> egui::Response {
    let tone = &theme.tone.accent;
    let ink = if ready { tone.on } else { theme.ink.secondary };
    let words = ui_.painter().layout_no_wrap(label.to_string(), ui(13.0, W::SemiBold), ink);
    let key = key.map(|k| ui_.painter().layout_no_wrap(k.to_string(), ui(11.0, W::Medium), ink));
    let w = words.size().x + key.as_ref().map_or(0.0, |k| k.size().x + 10.0) + 28.0;
    let (r, resp) = ui_.allocate_exact_size(vec2(w.max(84.0), 32.0), if ready { egui::Sense::click() } else { egui::Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ready, label));
    let hot = ui_.ctx().animate_bool_with_time(resp.id.with("h"), ready && resp.hovered(), 0.1);
    let p = ui_.painter();
    let toward = if crate::theme::is_light(theme) { Color32::BLACK } else { Color32::WHITE };
    p.rect_filled(r, 8.0, if ready { crate::theme::lerp_color(tone.fill, toward, 0.12 * hot) } else { theme.surface.raised });
    if !ready {
        p.rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0_f32, theme.line.subtle));
    }
    let x = if key.is_some() { r.min.x + 14.0 } else { r.center().x - words.size().x / 2.0 };
    p.galley(pos2(x, r.center().y - words.size().y / 2.0), words, ink);
    if let Some(k) = key {
        p.galley(pos2(r.max.x - 14.0 - k.size().x, r.center().y - k.size().y / 2.0 + 0.5), k, ink);
    }
    s_style::focus::ring(ui_, resp.id, r, 8.0, theme);
    if ready { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// The last line of a dialog, the same in all of them: `buttons` from the right end back, the main one first and beside it what
/// changes nothing; `left` has what is left of the line.
pub(super) fn dialog_foot(ui_: &mut egui::Ui, buttons: impl FnOnce(&mut egui::Ui), left: impl FnOnce(&mut egui::Ui)) {
    let (r, _) = ui_.allocate_exact_size(vec2(ui_.available_width(), 32.0), egui::Sense::hover());
    let mut right = ui_.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
    right.spacing_mut().item_spacing.x = 8.0;
    buttons(&mut right);
    let r = r.with_max_x((right.min_rect().min.x - 12.0).max(r.min.x));
    left(&mut ui_.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center))));
}

#[cfg(test)]
mod tests {
    use super::*;
    use s_style::color::contrast;

    /// Every dark theme keeps Roster's order of surfaces (frame < stage < raised < raised 2, sunk under the ground), a light
    /// one the paper's (sunk < frame < stage < raised < ground), and every quiet ink reads at 4.5:1 on the frame, the stage
    /// and raised cards.
    #[test]
    fn surfaces_step_and_the_quiet_ink_reads_in_every_theme() {
        let lum = |c: Color32| s_style::color::luminance(rgb_of(c));
        for (id, _) in crate::theme::presets() {
            let theme = crate::theme::preset(id);
            let (l, ground) = (Look::of(&theme), c32(theme.bg));
            if l.light {
                let ladder = [l.sunk, l.frame, l.stage, l.raised, ground, l.lifted].map(lum);
                assert!(ladder.windows(2).all(|w| w[0] < w[1]), "{id}: {ladder:?}");
                assert!(lum(l.raised2) < lum(l.stage) && lum(l.raised2) > lum(l.frame), "{id}: a chip shows on the stage and on the frame");
            } else {
                assert!(lum(l.sunk) < lum(ground) && lum(l.frame) < lum(ground), "{id}");
                assert!(lum(ground) < lum(l.stage) && lum(l.stage) < lum(l.raised) && lum(l.raised) < lum(l.raised2), "{id}");
                assert_eq!((l.lifted, l.warn_fill), (l.raised2, l.warn), "{id}");
            }
            for s in [l.frame, l.stage, l.raised] {
                assert!(contrast(rgb_of(l.ink3), rgb_of(s)) >= 4.5, "{id}: ink 3 on {s:?}");
                assert!(contrast(rgb_of(l.ink2), rgb_of(s)) >= 4.5, "{id}: ink 2 on {s:?}");
            }
            // The cards that ask, and the discs that say so.
            for tone in [l.warn, l.bad] {
                let on = |ink: Color32| contrast(rgb_of(Look::on_tint(ink, tone, l.raised)), s_style::color::over(Look::tint(tone), rgb_of(l.raised)));
                assert!(on(l.ink3) >= 4.5 && on(l.ink1) >= 4.5, "{id}: a card's inks");
            }
            assert!(contrast(rgb_of(l.on_warn), rgb_of(l.warn_fill)) >= 4.5 && contrast(rgb_of(l.on_bad), rgb_of(l.bad)) >= 4.5, "{id}: the marks");
        }
    }

    /// What was drawn on the dark themes before there were light ones is what is drawn still.
    #[test]
    fn dark_themes_tint_and_dim_as_they_did() {
        for (id, _) in s_style::PRESETS {
            let l = Look::of(&crate::theme::preset(id));
            for c in [l.warn, l.bad, l.good, l.accent] {
                assert_eq!(Look::tint(c), c.gamma_multiply(0.14), "{id}: {c:?}");
            }
            assert_eq!((l.shade(130), l.unfocused(1.0), l.ink_of(l.accent)), (Color32::from_black_alpha(130), Color32::from_black_alpha(26), l.accent), "{id}");
        }
    }

    #[test]
    fn the_neutral_steps_match_the_spec() {
        // The spec's neutral ground #17191C with ink #F3F4F6 gives frame #141619 and stage #212326.
        let mut t = Theme::preset("graphite");
        t.bg = Rgb { r: 0x17, g: 0x19, b: 0x1C };
        t.ink.primary = Color32::from_rgb(0xF3, 0xF4, 0xF6);
        let l = Look::of(&t);
        assert_eq!((l.frame, l.stage, l.raised, l.raised2), (Color32::from_rgb(0x14, 0x16, 0x19), Color32::from_rgb(0x21, 0x23, 0x26), Color32::from_rgb(0x2A, 0x2C, 0x2F), Color32::from_rgb(0x34, 0x35, 0x38)));
    }
}
