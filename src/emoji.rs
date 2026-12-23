//! Colour emoji: which characters are one, and their pictures, painted from the system's colour emoji font. egui draws
//! only outlines in one colour. `sprites.rs` asks for the pictures, each once, on its own thread.
//!
//! The fonts come in two kinds. Fedora's Noto (COLR, version 1) describes each emoji as shapes filled with gradients,
//! which `Canvas` paints with tiny-skia. Others have a PNG of each (Noto's older CBDT, Apple's sbix), which is scaled.

use std::rc::Rc;

use egui::{Color32, ColorImage};
use rustybuzz::ttf_parser::{self, colr, GlyphId, RasterImageFormat, RgbaColor};
use tiny_skia::{BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, SweepGradient, Transform};
use unicode_properties::{EmojiStatus, UnicodeEmoji as _};

/// After a character that can be either: show it as text, or as an emoji.
const AS_TEXT: char = '\u{fe0e}';
const AS_EMOJI: char = '\u{fe0f}';
const JOINER: char = '\u{200d}';
/// Makes a key of the digit before it (1️⃣).
const KEYCAP: char = '\u{20e3}';

/// Whether `c`, with the zero-width characters after it, is shown as an emoji. Characters that are text unless told
/// otherwise stay text, in the text's colour: digits, ©, ™, ✔, ✳, ⏺, ▶ and arrows.
pub fn is_emoji(c: char, rest: &[char]) -> bool {
    // Nearly every cell ends here: nothing in these ranges is an emoji by itself (box drawing, Braille, CJK, icons).
    if rest.is_empty() && matches!(c, '\0'..='\u{2319}' | '\u{2500}'..='\u{25fc}' | '\u{2800}'..='\u{2b04}' | '\u{3300}'..='\u{1f003}') {
        return false;
    }
    if rest.first() == Some(&AS_TEXT) {
        return false;
    }
    match c.emoji_status() {
        // # * and the digits.
        EmojiStatus::EmojiOtherAndEmojiComponent => rest.contains(&AS_EMOJI) && rest.contains(&KEYCAP),
        EmojiStatus::EmojiOther | EmojiStatus::EmojiModifierBase => rest.iter().any(|&r| r == AS_EMOJI || r == JOINER || ('\u{1f3fb}'..='\u{1f3ff}').contains(&r)),
        // One letter of a flag is no flag: `is_flag_letter`.
        EmojiStatus::EmojiPresentationAndEmojiComponent => !is_flag_letter(c),
        EmojiStatus::EmojiPresentation | EmojiStatus::EmojiPresentationAndModifierBase | EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent => true,
        // Not an emoji (and whatever the enum may learn to tell).
        _ => false,
    }
}

/// One of the letters that make a flag two by two (🇮🇹 is I and T), each in a cell of its own.
pub fn is_flag_letter(c: char) -> bool {
    ('\u{1f1e6}'..='\u{1f1ff}').contains(&c)
}

/// How much of the cells' width an emoji takes at most, so that two in a row don't touch.
const FILL: f32 = 0.96;

/// The system's colour emoji font.
pub struct Font {
    face: rustybuzz::Face<'static>,
}

impl Font {
    /// The first colour font of those fontconfig gives for emoji (the user's own choice comes first there).
    pub fn open() -> Option<Self> {
        let out = std::process::Command::new("fc-match").args(["-s", "-f", "%{file}\t%{index}\n", "emoji:color=true:charset=2705"]).output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().take(8).find_map(|l| {
            let (file, index) = l.split_once('\t')?;
            Self::from_bytes(std::fs::read(file).ok()?, index.parse::<u32>().ok()? & 0xFFFF)
        })
    }

    fn from_bytes(bytes: Vec<u8>, index: u32) -> Option<Self> {
        let face = rustybuzz::Face::from_slice(&bytes, index)?;
        let check = face.glyph_index('\u{2705}')?;
        if !has_picture(&face, check) {
            return None;
        }
        drop(face);
        // It stays for the life of the app, as the other system fonts do (`fonts::Fallbacks`).
        let data: &'static [u8] = Box::leak(bytes.into_boxed_slice());
        Some(Self { face: rustybuzz::Face::from_slice(data, index)? })
    }

    /// The picture of `text`, one emoji of however many characters, in `w` by `h` pixels. `None` when the font lacks it.
    pub fn draw(&self, text: &str, w: usize, h: usize) -> Option<ColorImage> {
        if w == 0 || h == 0 {
            return None;
        }
        let glyphs = self.glyphs(text)?;
        if self.face.is_color_glyph(glyphs[0].0) {
            self.paint(&glyphs, w, h)
        } else {
            self.scale(&glyphs, w, h)
        }
    }

    /// The glyphs `text` makes and how wide each is: one, or the parts side by side when the font doesn't know the sequence.
    fn glyphs(&self, text: &str) -> Option<Vec<(GlyphId, f32)>> {
        let mut chars = text.chars();
        let first = chars.next()?;
        let glyphs: Vec<(GlyphId, f32)> = if chars.next().is_none() {
            let id = self.face.glyph_index(first)?;
            vec![(id, self.face.glyph_hor_advance(id)? as f32)]
        } else {
            let mut buffer = rustybuzz::UnicodeBuffer::new();
            buffer.push_str(text);
            let shaped = rustybuzz::shape(&self.face, &[], buffer);
            // (What is left of joiners and selectors has no width.)
            shaped.glyph_infos().iter().zip(shaped.glyph_positions()).filter(|(_, p)| p.x_advance > 0).map(|(g, p)| (GlyphId(g.glyph_id as u16), p.x_advance as f32)).collect()
        };
        (!glyphs.is_empty() && glyphs.iter().all(|&(id, _)| has_picture(&self.face, id))).then_some(glyphs)
    }

    /// Paints glyphs made of shapes.
    fn paint(&self, glyphs: &[(GlyphId, f32)], w: usize, h: usize) -> Option<ColorImage> {
        // Painted larger and brought down after: at the size of text, the parts of an emoji are finer than a pixel.
        let over = if h <= 64 { 4 } else { 2 };
        let (pw, ph) = ((w * over) as f32, (h * over) as f32);
        let (up, down) = (self.face.ascender() as f32, self.face.descender() as f32);
        let wide: f32 = glyphs.iter().map(|g| g.1).sum();
        if up <= down || wide <= 0.0 {
            return None;
        }
        // The font's own box is what is fitted, not each picture's: a small square stays smaller than a large one.
        let scale = (pw * FILL / wide).min(ph / (up - down));
        let base = (ph - (up - down) * scale) * 0.5 + up * scale;
        let mut x = (pw - wide * scale) * 0.5;
        let mut picture = Pixmap::new((w * over) as u32, (h * over) as u32)?;
        for &(id, advance) in glyphs {
            let mut canvas = Canvas::new(&self.face, Transform::from_row(scale, 0.0, 0.0, -scale, x, base), picture)?;
            // (The colour for parts that take the text's.)
            self.face.paint_color_glyph(id, 0, RgbaColor::new(128, 128, 128, 255), &mut canvas);
            picture = canvas.done();
            x += advance * scale;
        }
        Some(shrink(&picture, over))
    }

    /// Scales glyphs that are PNGs.
    fn scale(&self, glyphs: &[(GlyphId, f32)], w: usize, h: usize) -> Option<ColorImage> {
        let each = w / glyphs.len();
        let mut out = ColorImage::new([w, h], Color32::TRANSPARENT);
        for (i, &(id, _)) in glyphs.iter().enumerate() {
            let raster = self.face.glyph_raster_image(id, u16::MAX)?;
            let mut img = image::load_from_memory_with_format(raster.data, image::ImageFormat::Png).ok()?.into_rgba8();
            // Before scaling, or the colour that clear pixels have would come in at the edges.
            for p in img.pixels_mut() {
                let a = p.0[3] as u32;
                for c in &mut p.0[..3] {
                    *c = ((*c as u32 * a + 127) / 255) as u8;
                }
            }
            let k = (each as f32 * FILL / img.width() as f32).min(h as f32 / img.height() as f32);
            let (iw, ih) = (((img.width() as f32 * k).round() as usize).clamp(1, each.max(1)), ((img.height() as f32 * k).round() as usize).clamp(1, h));
            let small = image::imageops::resize(&img, iw as u32, ih as u32, image::imageops::FilterType::Triangle);
            let (x0, y0) = (i * each + each.saturating_sub(iw) / 2, (h - ih) / 2);
            for (x, y, p) in small.enumerate_pixels() {
                let (x, y) = (x0 + x as usize, y0 + y as usize);
                if x < w && y < h {
                    let [r, g, b, a] = p.0;
                    out.pixels[y * w + x] = Color32::from_rgba_premultiplied(r, g, b, a);
                }
            }
        }
        Some(out)
    }
}

fn has_picture(face: &rustybuzz::Face, id: GlyphId) -> bool {
    id.0 != 0 && (face.is_color_glyph(id) || face.glyph_raster_image(id, u16::MAX).is_some_and(|r| r.format == RasterImageFormat::PNG))
}

/// `picture` at 1/`over` of its size: each pixel the average of those it stands for.
fn shrink(picture: &Pixmap, over: usize) -> ColorImage {
    let (w, h) = (picture.width() as usize / over, picture.height() as usize / over);
    let (data, row, n) = (picture.data(), picture.width() as usize * 4, (over * over) as u32);
    let mut out = ColorImage::new([w, h], Color32::TRANSPARENT);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            for sy in 0..over {
                let at = (y * over + sy) * row + x * over * 4;
                for px in data[at..at + over * 4].chunks_exact(4) {
                    for (s, v) in sum.iter_mut().zip(px) {
                        *s += *v as u32;
                    }
                }
            }
            let [r, g, b, a] = sum.map(|s| ((s + n / 2) / n) as u8);
            out.pixels[y * w + x] = Color32::from_rgba_premultiplied(r, g, b, a);
        }
    }
    out
}

/// A shape that what is painted has to stay in.
struct Clip {
    /// `None`: a glyph with nothing in it, so nothing is painted.
    path: Option<Path>,
    /// The box round the whole emoji: it cuts nothing off.
    whole: bool,
    /// Where the clips around this one let paint through (`None`: everywhere).
    within: Option<Rc<Mask>>,
}

/// Paints what ttf-parser reads from a COLR table: an outline, then what fills it, with transforms, clips and layers that nest.
struct Canvas<'f> {
    face: &'f ttf_parser::Face<'static>,
    /// All of the picture, for paint that nothing holds in.
    sheet: Path,
    /// From the font's units to pixels, with the transforms open now, and what it was before each.
    at: Transform,
    before: Vec<Transform>,
    /// The outline asked for last, in pixels, until it becomes a clip.
    outline: Option<Option<Path>>,
    clips: Vec<Clip>,
    /// The picture, then the layers open over it, each with how it goes onto the one below.
    layers: Vec<(Pixmap, BlendMode)>,
}

impl<'f> Canvas<'f> {
    fn new(face: &'f ttf_parser::Face<'static>, at: Transform, picture: Pixmap) -> Option<Self> {
        let sheet = PathBuilder::from_rect(Rect::from_xywh(0.0, 0.0, picture.width() as f32, picture.height() as f32)?);
        Some(Self { face, sheet, at, before: Vec::new(), outline: None, clips: Vec::new(), layers: vec![(picture, BlendMode::SourceOver)] })
    }

    fn done(mut self) -> Pixmap {
        while self.layers.len() > 1 {
            colr::Painter::pop_layer(&mut self);
        }
        self.layers.swap_remove(0).0
    }

    /// Where the clips open now let paint through, all together.
    fn inside(&self) -> Option<Rc<Mask>> {
        let clip = self.clips.last()?;
        if clip.whole {
            return clip.within.clone();
        }
        let below = &self.layers[0].0;
        let mut mask = Mask::new(below.width(), below.height())?;
        if let Some(path) = &clip.path {
            match &clip.within {
                Some(outer) => {
                    mask = (**outer).clone();
                    mask.intersect_path(path, FillRule::Winding, true, Transform::identity());
                }
                None => mask.fill_path(path, FillRule::Winding, true, Transform::identity()),
            }
        }
        Some(Rc::new(mask))
    }

    fn shader(&self, paint: colr::Paint<'static>) -> Option<Shader<'static>> {
        match paint {
            colr::Paint::Solid(c) => Some(Shader::SolidColor(color(c))),
            colr::Paint::LinearGradient(g) => {
                let (stops, lo, hi) = stops(g.stops(0, &[]))?;
                // The colours go along the part of p0-p1 that is square to p0-p2.
                let (d, q) = ((g.x1 - g.x0, g.y1 - g.y0), (g.x2 - g.x0, g.y2 - g.y0));
                let k = (d.0 * q.0 + d.1 * q.1) / (q.0 * q.0 + q.1 * q.1).max(f32::EPSILON);
                let d = (d.0 - k * q.0, d.1 - k * q.1);
                let on = |t: f32| Point::from_xy(g.x0 + d.0 * t, g.y0 + d.1 * t);
                LinearGradient::new(on(lo), on(hi), stops, spread(g.extend), self.at)
            }
            colr::Paint::RadialGradient(g) => {
                let (stops, lo, hi) = stops(g.stops(0, &[]))?;
                let on = |t: f32| (Point::from_xy(g.x0 + (g.x1 - g.x0) * t, g.y0 + (g.y1 - g.y0) * t), (g.r0 + (g.r1 - g.r0) * t).max(0.0));
                let ((from, r0), (to, r1)) = (on(lo), on(hi));
                RadialGradient::new(from, r0, to, r1, stops, spread(g.extend), self.at)
            }
            colr::Paint::SweepGradient(g) => {
                let (stops, lo, hi) = stops(g.stops(0, &[]))?;
                // A half turn for each 1.0, from -1.0 on. In the font's units, where y goes up, both turn the same way.
                let on = |t: f32| ((g.start_angle + (g.end_angle - g.start_angle) * t) + 1.0) * 180.0;
                let (a, b) = (on(lo), on(hi));
                let (a, b, stops) = if a <= b { (a, b, stops) } else { (b, a, turned(g.stops(0, &[]))?) };
                // tiny-skia knows only 0 to 360 degrees, and takes a sweep that begins at exactly 0 for a whole turn.
                let turn = if a <= 0.0 || b > 360.0 { a - 0.01 } else { 0.0 };
                let at = self.at.pre_rotate_at(turn, g.center_x, g.center_y);
                SweepGradient::new(Point::from_xy(g.center_x, g.center_y), a - turn, b - turn, stops, spread(g.extend), at)
            }
        }
    }
}

impl colr::Painter<'static> for Canvas<'_> {
    fn outline_glyph(&mut self, id: GlyphId) {
        let mut pen = Pen(PathBuilder::new());
        self.face.outline_glyph(id, &mut pen);
        self.outline = Some(pen.0.finish().and_then(|p| p.transform(self.at)));
    }

    fn paint(&mut self, paint: colr::Paint<'static>) {
        let Some(shader) = self.shader(paint) else { return };
        let paint = Paint { shader, ..Paint::default() };
        // Version 0 of the table paints the outline itself; version 1 makes a clip of it first, and that is what gets filled.
        let (path, mask) = match (&self.outline, self.clips.last()) {
            (Some(outline), _) => (outline.as_ref(), self.inside()),
            (None, Some(clip)) => (clip.path.as_ref(), clip.within.clone()),
            (None, None) => (Some(&self.sheet), None),
        };
        if let (Some(path), Some((top, _))) = (path, self.layers.last_mut()) {
            top.fill_path(path, &paint, FillRule::Winding, Transform::identity(), mask.as_deref());
        }
    }

    fn push_clip(&mut self) {
        let within = self.inside();
        let path = self.outline.take().flatten();
        self.clips.push(Clip { path, whole: false, within });
    }

    fn push_clip_box(&mut self, b: colr::ClipBox) {
        let within = self.inside();
        let path = Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max).and_then(|r| PathBuilder::from_rect(r).transform(self.at));
        self.clips.push(Clip { path, whole: true, within });
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn push_layer(&mut self, mode: colr::CompositeMode) {
        let (w, h) = (self.layers[0].0.width(), self.layers[0].0.height());
        // (The first one was made with the same size.)
        if let Some(layer) = Pixmap::new(w, h) {
            self.layers.push((layer, blend(mode)));
        }
    }

    fn pop_layer(&mut self) {
        if self.layers.len() < 2 {
            return;
        }
        let Some((top, blend_mode)) = self.layers.pop() else { return };
        if let Some((below, _)) = self.layers.last_mut() {
            below.draw_pixmap(0, 0, top.as_ref(), &PixmapPaint { blend_mode, ..PixmapPaint::default() }, Transform::identity(), None);
        }
    }

    fn push_transform(&mut self, t: ttf_parser::Transform) {
        self.before.push(self.at);
        self.at = self.at.pre_concat(Transform::from_row(t.a, t.b, t.c, t.d, t.e, t.f));
    }

    fn pop_transform(&mut self) {
        if let Some(t) = self.before.pop() {
            self.at = t;
        }
    }
}

/// Takes a glyph's outline into a path.
struct Pen(PathBuilder);

impl ttf_parser::OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn color(c: RgbaColor) -> Color {
    Color::from_rgba8(c.red, c.green, c.blue, c.alpha)
}

/// A gradient's colours in order, spread over 0 to 1, and where the first and the last are for the font (it may go past both).
fn stops(from: impl Iterator<Item = colr::ColorStop>) -> Option<(Vec<GradientStop>, f32, f32)> {
    let mut all: Vec<colr::ColorStop> = from.collect();
    all.sort_by(|a, b| a.stop_offset.total_cmp(&b.stop_offset));
    let (lo, hi) = (all.first()?.stop_offset, all.last()?.stop_offset);
    let (lo, hi) = if hi - lo > 1e-4 { (lo, hi) } else { (0.0, 1.0) };
    Some((all.iter().map(|s| GradientStop::new((s.stop_offset - lo) / (hi - lo), color(s.color))).collect(), lo, hi))
}

/// The same colours the other way round, for a sweep that turns backwards.
fn turned(from: impl Iterator<Item = colr::ColorStop>) -> Option<Vec<GradientStop>> {
    Some(stops(from.map(|s| colr::ColorStop { stop_offset: -s.stop_offset, color: s.color }))?.0)
}

fn spread(e: colr::GradientExtend) -> SpreadMode {
    match e {
        colr::GradientExtend::Pad => SpreadMode::Pad,
        colr::GradientExtend::Repeat => SpreadMode::Repeat,
        colr::GradientExtend::Reflect => SpreadMode::Reflect,
    }
}

fn blend(m: colr::CompositeMode) -> BlendMode {
    use colr::CompositeMode as C;
    match m {
        C::Clear => BlendMode::Clear,
        C::Source => BlendMode::Source,
        C::Destination => BlendMode::Destination,
        C::SourceOver => BlendMode::SourceOver,
        C::DestinationOver => BlendMode::DestinationOver,
        C::SourceIn => BlendMode::SourceIn,
        C::DestinationIn => BlendMode::DestinationIn,
        C::SourceOut => BlendMode::SourceOut,
        C::DestinationOut => BlendMode::DestinationOut,
        C::SourceAtop => BlendMode::SourceAtop,
        C::DestinationAtop => BlendMode::DestinationAtop,
        C::Xor => BlendMode::Xor,
        C::Plus => BlendMode::Plus,
        C::Screen => BlendMode::Screen,
        C::Overlay => BlendMode::Overlay,
        C::Darken => BlendMode::Darken,
        C::Lighten => BlendMode::Lighten,
        C::ColorDodge => BlendMode::ColorDodge,
        C::ColorBurn => BlendMode::ColorBurn,
        C::HardLight => BlendMode::HardLight,
        C::SoftLight => BlendMode::SoftLight,
        C::Difference => BlendMode::Difference,
        C::Exclusion => BlendMode::Exclusion,
        C::Multiply => BlendMode::Multiply,
        C::Hue => BlendMode::Hue,
        C::Saturation => BlendMode::Saturation,
        C::Color => BlendMode::Color,
        C::Luminosity => BlendMode::Luminosity,
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::index::{Column, Line, Point, Side};
    use alacritty_terminal::selection::{Selection, SelectionType};
    use alacritty_terminal::term::cell::Flags;
    use alacritty_terminal::term::{Config, Term};
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;

    #[test]
    fn what_is_an_emoji() {
        // By themselves.
        for c in ['✅', '❌', '⭐', '⚡', '⏳', '🚀', '👍', '🏽', '⬛', '🀄', '🟢'] {
            assert!(is_emoji(c, &[]), "{c}");
        }
        // Text: Claude Code's marks and spinner, ticks, arrows, digits, box drawing, Braille, CJK, icons.
        for c in ['1', '#', 'a', '©', '™', '✓', '✔', '✳', '✻', '✽', '⏺', '⏸', '▶', '→', '↔', '⚠', '❤', '─', '█', '⠋', '漢', '한', '\u{e0b0}', '\u{1f1ee}'] {
            assert!(!is_emoji(c, &[]), "{c}");
        }
        // Asked for one way or the other.
        assert!(is_emoji('⚠', &['\u{fe0f}']) && is_emoji('✔', &['\u{fe0f}']) && is_emoji('©', &['\u{fe0f}']));
        assert!(!is_emoji('✅', &['\u{fe0e}']) && !is_emoji('⚠', &['\u{fe0e}']));
        // A digit only as a key, and an accent makes no emoji of a letter.
        assert!(is_emoji('1', &['\u{fe0f}', '\u{20e3}']) && !is_emoji('1', &['\u{fe0f}']) && !is_emoji('1', &['\u{20e3}']) && !is_emoji('e', &['\u{301}']));
        // Sequences whose first is text by itself.
        assert!(is_emoji('☝', &['\u{1f3fd}']) && is_emoji('❤', &['\u{fe0f}', '\u{200d}', '🔥']));
    }

    fn term(input: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &crate::pane::GridSize { cols: 20, rows: 4 }, VoidListener);
        let mut parser: Processor = Processor::new();
        for &b in input.as_bytes() {
            parser.advance(&mut term, b);
        }
        term
    }

    /// What is in the cell `col` of the first line: its character, those with it, and whether it is two wide.
    fn cell(t: &Term<VoidListener>, col: usize) -> (char, String, bool) {
        let c = &t.grid()[Line(0)][Column(col)];
        (c.c, c.zerowidth().unwrap_or_default().iter().collect(), c.flags.contains(Flags::WIDE_CHAR))
    }

    /// The vendored `alacritty_terminal` (vendor/alacritty_terminal/README.md): a sequence takes two cells.
    #[test]
    fn a_sequence_takes_the_cells_of_one() {
        let t = term("👩‍💻|");
        assert_eq!(cell(&t, 0), ('👩', "\u{200d}💻".into(), true));
        assert_eq!(cell(&t, 2).0, '|');
        let t = term("👍🏽|");
        assert_eq!(cell(&t, 0), ('👍', "🏽".into(), true));
        assert_eq!(cell(&t, 2).0, '|');
        // Longer ones, with tones and selectors inside.
        let t = term("👩🏽‍🤝‍👩🏻👨‍👩‍👧‍👦❤️‍🔥|");
        assert_eq!(cell(&t, 0), ('👩', "🏽\u{200d}🤝\u{200d}👩🏻".into(), true));
        assert_eq!(cell(&t, 2), ('👨', "\u{200d}👩\u{200d}👧\u{200d}👦".into(), true));
        // (❤ is a cell wide by itself.)
        assert_eq!(cell(&t, 4), ('❤', "\u{fe0f}\u{200d}🔥".into(), false));
        assert_eq!(cell(&t, 5).0, '|');
        // In the last two columns, where the cursor waits to wrap.
        let t = term(&format!("{}👩‍💻", " ".repeat(18)));
        assert_eq!(cell(&t, 18), ('👩', "\u{200d}💻".into(), true));
        assert_eq!(t.grid()[Line(1)][Column(0)].c, ' ');
    }

    #[test]
    fn what_stays_apart() {
        // Emoji side by side, tones by themselves, CJK, and a joiner in a word.
        let t = term("🚀💻🏻🏼漢字");
        assert_eq!((cell(&t, 0).0, cell(&t, 2)), ('🚀', ('💻', "🏻".into(), true)));
        assert_eq!((cell(&t, 4).0, cell(&t, 6).0, cell(&t, 8).0), ('🏼', '漢', '字'));
        let t = term("a🏽b\u{200d}💻");
        assert_eq!((cell(&t, 0).0, cell(&t, 1).0, cell(&t, 3), cell(&t, 4).0), ('a', '🏽', ('b', "\u{200d}".into(), false), '💻'));
        // A flag is two letters of a cell each.
        let t = term("🇮🇹|");
        assert_eq!((cell(&t, 0).0, cell(&t, 1).0, cell(&t, 2).0), ('🇮', '🇹', '|'));
        // The first column has nothing before it, whatever is under the cursor.
        let t = term("👍\r🏽");
        assert_eq!(cell(&t, 0), ('🏽', String::new(), true));
    }

    #[test]
    fn copying_gives_the_whole_sequence() {
        for text in ["👩‍💻", "👍🏽", "🇮🇹", "1️⃣", "⚠️", "👨‍👩‍👧‍👦"] {
            let mut t = term(&format!("a {text} b"));
            let mut selection = Selection::new(SelectionType::Simple, Point::new(Line(0), Column(0)), Side::Left);
            selection.update(Point::new(Line(0), Column(19)), Side::Right);
            t.selection = Some(selection);
            assert_eq!(t.selection_to_string().as_deref().map(str::trim_end), Some(format!("a {text} b").as_str()));
        }
    }

    /// How much of the picture is painted, and its average colour there.
    fn look(img: &ColorImage) -> (f32, [f32; 3]) {
        let (mut n, mut sum) = (0.0, [0.0; 3]);
        for p in img.pixels.iter().filter(|p| p.a() > 128) {
            n += 1.0;
            for (s, v) in sum.iter_mut().zip([p.r(), p.g(), p.b()]) {
                *s += v as f32;
            }
        }
        (n / img.pixels.len() as f32, sum.map(|s| s / f32::max(n, 1.0)))
    }

    /// With the system's colour emoji font. Without one there is nothing to test.
    #[test]
    fn pictures_have_their_colours() {
        let Some(font) = Font::open() else { return };
        for size in [(18, 20), (40, 44), (90, 96)] {
            let (full, [r, g, b]) = look(&font.draw("✅", size.0, size.1).expect("✅"));
            assert!(full > 0.3 && g > r + 10.0 && g > b + 10.0, "✅ at {size:?}: {full} {r} {g} {b}");
            let (full, [r, g, b]) = look(&font.draw("❌", size.0, size.1).expect("❌"));
            assert!(full > 0.1 && r > g + 60.0 && r > b + 60.0, "❌ at {size:?}: {full} {r} {g} {b}");
        }
        let (_, [r, g, b]) = look(&font.draw("🟦", 36, 40).expect("🟦"));
        assert!(b > r + 60.0 && b > g, "🟦: {r} {g} {b}");
        // A letter isn't in it.
        assert!(font.draw("a", 18, 20).is_none());
    }

    #[test]
    fn a_sequence_is_one_picture() {
        let Some(font) = Font::open() else { return };
        for text in ["👩‍💻", "👍🏽", "🇮🇹", "1️⃣", "⚠️", "❤️‍🔥", "👨‍👩‍👧‍👦"] {
            assert_eq!(font.glyphs(text).map(|g| g.len()), Some(1), "{text}");
            assert!(look(&font.draw(text, 36, 40).expect(text)).0 > 0.2, "{text}");
        }
        // One no font has: its parts, side by side.
        assert_eq!(font.glyphs("👩‍🪣‍🧻").map(|g| g.len()), Some(3));
    }
}
