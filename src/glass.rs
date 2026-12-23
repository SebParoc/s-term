//! Glass surfaces: shared with S-study, in the `s-style` crate (../s-style/src/glass.rs). Its backdrop, stage and rim suit a
//! light theme as they are (the frame's light becomes a wash of colour at the frame's own lightness). Not what floats: a black
//! shadow made for a dark window is a smudge on a white one, so on a light theme `float` and `frame` are painted here, as
//! white, slightly frosted sheets with a soft shadow in the ink's colour.

use egui::epaint::Shadow;
use egui::{vec2, Color32, Context, Margin, Painter, Rect, Shape, Stroke};

use crate::theme::{is_light, Theme};

pub use s_style::glass::*;

/// The frame's ground and its light. On light themes the light is lighter than the frame, so at full strength it is seen
/// as stains: a veil of the frame's colour leaves a hint of it (warm light needs more of one).
pub fn backdrop(ctx: &Context, p: &Painter, screen: Rect, rounding: f32, theme: &Theme) {
    s_style::glass::backdrop(ctx, p, screen, rounding, theme);
    if is_light(theme) {
        p.rect_filled(screen, rounding, theme.bar.gamma_multiply(if theme.id == "paper" { 0.72 } else { 0.3 }));
    }
}

/// What floats over the content, in `fill`: s-style's `float`, or its counterpart on a light theme.
pub fn float(p: &Painter, r: Rect, rounding: f32, fill: Color32, theme: &Theme) {
    if is_light(theme) {
        p.extend(light_float(p.ctx(), r, rounding, fill, theme, Lift::High));
    } else {
        s_style::glass::float(p, r, rounding, fill, theme);
    }
}

/// A frame with a surface painted behind its contents once their size is known: s-style's `frame`, or its counterpart.
pub fn frame<R>(ui: &mut egui::Ui, theme: &Theme, rounding: f32, fill: Color32, lift: Lift, margin: impl Into<Margin>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    if !is_light(theme) || lift == Lift::Flat {
        return s_style::glass::frame(ui, theme, rounding, fill, lift, margin, add);
    }
    let back = ui.painter().add(Shape::Noop);
    let out = egui::Frame::none().inner_margin(margin).show(ui, add);
    ui.painter().set(back, Shape::Vec(light_float(ui.ctx(), out.response.rect, rounding, fill, theme, lift)));
    out.inner
}

/// The shapes of what floats on a light theme, back to front: a wide soft shadow and a tight one at its foot, the fill (less
/// frosted than on dark: what shows through a white sheet is dark text), and a hairline. A fading `fill` takes its shadow along.
fn light_float(ctx: &Context, r: Rect, rounding: f32, fill: Color32, theme: &Theme, lift: Lift) -> Vec<Shape> {
    let solid = match level(ctx) {
        // (The box and dialogs lie over titles and text: those would be read through a white sheet.)
        _ if r.height() >= 60.0 => 1.0,
        Level::Off => 1.0,
        Level::Touch => 0.985,
        Level::Middle => 0.965,
        Level::Rich => 0.93,
    };
    let seen = fill.a() as f32 / 255.0;
    let ink = |a: f32| crate::theme::c32(theme.fg).gamma_multiply(a * seen);
    // The island and other small things lie close to the ground; a dialog stands well over it.
    let (down, blur, dark) = if lift == Lift::Float { (4.0, 14.0, 0.16) } else if r.height() < 60.0 { (2.0, 10.0, 0.11) } else { (10.0, 32.0, 0.20) };
    vec![
        Shadow { offset: vec2(0.0, down), blur, spread: 0.0, color: ink(dark) }.as_shape(r, rounding).into(),
        Shadow { offset: vec2(0.0, 1.0), blur: 3.0, spread: 0.0, color: ink(0.12) }.as_shape(r, rounding).into(),
        Shape::rect_filled(r, rounding, fill.gamma_multiply(solid)),
        Shape::rect_stroke(r.shrink(0.5), rounding, Stroke::new(1.0_f32, theme.line.subtle.gamma_multiply(seen))),
    ]
}
