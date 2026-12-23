//! What a pane shows that egui can't draw: colour emoji (`emoji.rs`), and punctuation that a coding font joins (=> != ===).
//! Each is made once, on the `s-term-glyphs` thread, and kept in a few shared textures until the size or the font of the
//! text changes. `render.rs` asks for them and paints them.
//!
//! egui lays out one glyph per character and draws by character, so it can't show the glyphs a font puts in the place of
//! several. Those are drawn here as egui draws its own (the same scale, the same outlines, the same weight), for the
//! whole run at once, in white, and take the text's colour when painted.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::{pos2, vec2, Color32, ColorImage, Mesh, Painter, Pos2, Rect, Shape, TextureHandle, TextureId, TextureOptions, Vec2};

use crate::emoji;

/// A font file and the face in it.
#[derive(Clone, PartialEq)]
pub struct Face {
    pub data: Cow<'static, [u8]>,
    pub index: u32,
}

/// The first font of each of the terminal's styles, by [`style`].
pub type Faces = [Option<Face>; 4];

pub fn style(bold: bool, italic: bool) -> usize {
    bold as usize + 2 * italic as usize
}

/// As the number of an emoji's cells: its own, and half of the blank after it.
pub const AND_A_HALF: usize = 3;
/// The most characters looked at together: longer runs are rules and borders, which no font joins.
pub const LONGEST: usize = 24;

/// Whether a coding font may join `c` with others like it.
pub fn joins(c: char) -> bool {
    matches!(c, '!' | '#' | '$' | '%' | '&' | '*' | '+' | '-' | '.' | '/' | ':' | ';' | '<' | '=' | '>' | '?' | '[' | '\\' | ']' | '^' | '_' | '{' | '|' | '}' | '~')
}

/// A picture in one of the textures. Its place and size are in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprite {
    page: TextureId,
    uv: Rect,
    /// From the point it is painted at: the corner of the cell for an emoji, where the first character stands on its line for a run.
    offset: Vec2,
    size: Vec2,
}

/// What there is to show for some characters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Entry {
    /// It is being made.
    Waiting,
    /// Nothing: the text is drawn as text.
    Nothing,
    Ready(Sprite),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// In a picture this many cells wide (1, 2, or `AND_A_HALF`).
    Emoji(usize),
    /// In this [`style`].
    Run(usize),
}

/// What pictures are made for: when it changes, all are made again.
#[derive(Clone)]
struct Setup {
    /// Counts the changes, to tell pictures made for an earlier one.
    age: u32,
    /// A cell, in physical pixels.
    cell: [usize; 2],
    /// The font's size in physical pixels, as egui takes it.
    font: f32,
    faces: Arc<Faces>,
}

enum Msg {
    Setup(Setup),
    Draw(Kind, String),
}

struct Made {
    age: u32,
    kind: Kind,
    text: String,
    /// The picture, and its [`Sprite::offset`].
    image: Option<(ColorImage, [f32; 2])>,
}

const PAGE: [usize; 2] = [1024, 512];
/// A screen full of different emoji takes one or two at the usual sizes. Beyond this all are forgotten and made again as they are met.
const PAGES: usize = 6;
/// The most characters and sequences to remember, for a flood of ones that are all different.
const KEPT: usize = 8192;

/// A texture being filled, row by row.
struct Page {
    texture: TextureHandle,
    x: usize,
    y: usize,
    row: usize,
}

pub struct Sprites {
    tx: Sender<Msg>,
    made: Receiver<Made>,
    setup: Setup,
    /// By how many cells wide (`Kind::Emoji`), less one.
    emoji: [HashMap<String, Entry>; 3],
    /// By [`style`].
    runs: [HashMap<String, Entry>; 4],
    waiting: usize,
    pages: Vec<Page>,
}

impl Sprites {
    pub fn new(ctx: &egui::Context, faces: Faces) -> Self {
        let (tx, asked) = channel();
        let (done, made) = channel();
        let ctx = ctx.clone();
        // Without the thread nothing can be asked for, and all text is drawn as text (`get`).
        let _ = std::thread::Builder::new().name("s-term-glyphs".into()).spawn(move || work(asked, done, ctx));
        let setup = Setup { age: 0, cell: [0, 0], font: 0.0, faces: Arc::new(faces) };
        Self { tx, made, setup, emoji: Default::default(), runs: Default::default(), waiting: 0, pages: Vec::new() }
    }

    /// The fonts the text is drawn with now.
    pub fn set_faces(&mut self, faces: Faces) {
        if *self.setup.faces != faces {
            self.setup.faces = Arc::new(faces);
            self.renew();
        }
    }

    /// Before anything is asked for in a frame: takes in the size of the text, and what the thread has made.
    pub fn begin(&mut self, ctx: &egui::Context, cell: Vec2, font: f32) {
        let ppp = ctx.pixels_per_point();
        let (cell, font) = ([(cell.x * ppp).round() as usize, (cell.y * ppp).round() as usize], font * ppp);
        if (self.setup.cell, self.setup.font) != (cell, font) {
            (self.setup.cell, self.setup.font) = (cell, font);
            self.renew();
        }
        while self.waiting > 0 {
            let Ok(m) = self.made.try_recv() else { break };
            if m.age != self.setup.age {
                continue;
            }
            self.waiting -= 1;
            let sprite = m.image.and_then(|(image, offset)| self.keep(ctx, image, offset));
            self.shelf(m.kind).insert(m.text, sprite.map_or(Entry::Nothing, Entry::Ready));
        }
    }

    /// An emoji of one or more characters, `cells` wide. `Nothing` when the font hasn't it, or there is no such font.
    pub fn emoji(&mut self, text: &str, cells: usize) -> Entry {
        self.get(Kind::Emoji(cells.clamp(1, 3)), text)
    }

    /// Punctuation in a [`style`]. `Nothing` when the font leaves each character as it is.
    pub fn run(&mut self, text: &str, style: usize) -> Entry {
        self.get(Kind::Run(style), text)
    }

    fn get(&mut self, kind: Kind, text: &str) -> Entry {
        if let Some(e) = self.shelf(kind).get(text) {
            return *e;
        }
        if self.shelf(kind).len() >= KEPT {
            self.forget();
        }
        let e = if self.tx.send(Msg::Draw(kind, text.to_string())).is_ok() {
            self.waiting += 1;
            Entry::Waiting
        } else {
            Entry::Nothing
        };
        self.shelf(kind).insert(text.to_string(), e);
        e
    }

    fn shelf(&mut self, kind: Kind) -> &mut HashMap<String, Entry> {
        match kind {
            Kind::Emoji(cells) => &mut self.emoji[cells - 1],
            Kind::Run(style) => &mut self.runs[style],
        }
    }

    fn renew(&mut self) {
        self.setup.age = self.setup.age.wrapping_add(1);
        self.emoji.iter_mut().chain(&mut self.runs).for_each(HashMap::clear);
        self.pages.clear();
        self.waiting = 0;
        let _ = self.tx.send(Msg::Setup(self.setup.clone()));
    }

    /// Lets go of all that is made, but not of what is on its way. (Textures painted in this frame are freed after it.)
    fn forget(&mut self) {
        self.emoji.iter_mut().chain(&mut self.runs).for_each(|m| m.retain(|_, e| *e == Entry::Waiting));
        self.pages.clear();
    }

    fn keep(&mut self, ctx: &egui::Context, image: ColorImage, offset: [f32; 2]) -> Option<Sprite> {
        let [w, h] = image.size;
        if w == 0 || h == 0 || w >= PAGE[0] || h >= PAGE[1] {
            return None;
        }
        let at = match self.pages.last_mut().and_then(|p| room(&mut p.x, &mut p.y, &mut p.row, w, h)) {
            Some(at) => at,
            None => {
                if self.pages.len() >= PAGES {
                    self.forget();
                }
                let texture = ctx.load_texture("s-term-glyphs", ColorImage::new(PAGE, Color32::TRANSPARENT), TextureOptions::LINEAR);
                let mut p = Page { texture, x: 0, y: 0, row: 0 };
                let at = room(&mut p.x, &mut p.y, &mut p.row, w, h)?;
                self.pages.push(p);
                at
            }
        };
        let page = self.pages.last_mut()?;
        page.texture.set_partial(at, image, TextureOptions::LINEAR);
        let whole = vec2(PAGE[0] as f32, PAGE[1] as f32);
        let (from, size) = (vec2(at[0] as f32, at[1] as f32), vec2(w as f32, h as f32));
        let uv = Rect::from_min_max((from / whole).to_pos2(), ((from + size) / whole).to_pos2());
        Some(Sprite { page: page.texture.id(), uv, offset: offset.into(), size })
    }
}

/// A place for a picture of `w` by `h` after those already on the page, a clear pixel away from them.
fn room(x: &mut usize, y: &mut usize, row: &mut usize, w: usize, h: usize) -> Option<[usize; 2]> {
    if *x + w > PAGE[0] {
        (*x, *y, *row) = (0, *y + *row, 0);
    }
    if *y + h > PAGE[1] {
        return None;
    }
    let at = [*x, *y];
    *x += w + 1;
    *row = (*row).max(h + 1);
    Some(at)
}

/// Paints sprites, each from a point in physical pixels, with one mesh per texture.
pub fn paint(p: &Painter, mut all: Vec<(Sprite, Pos2, Color32)>) {
    let ppp = p.ctx().pixels_per_point();
    all.sort_by_key(|s| s.0.page);
    for group in all.chunk_by(|a, b| a.0.page == b.0.page) {
        let mut mesh = Mesh::with_texture(group[0].0.page);
        for (s, at, tint) in group {
            let min = *at + s.offset;
            mesh.add_rect_with_uv(Rect::from_min_size(pos2(min.x / ppp, min.y / ppp), s.size / ppp), s.uv, *tint);
        }
        p.add(Shape::mesh(mesh));
    }
}

/// The `s-term-glyphs` thread.
fn work(asked: Receiver<Msg>, done: Sender<Made>, ctx: egui::Context) {
    let mut setup: Option<Setup> = None;
    // Looked for when the first emoji is met: most panes never show one.
    let mut font: Option<Option<emoji::Font>> = None;
    while let Ok(first) = asked.recv() {
        let mut todo = Vec::new();
        for m in std::iter::once(first).chain(asked.try_iter()) {
            match m {
                Msg::Setup(s) => {
                    setup = Some(s);
                    todo.clear();
                }
                Msg::Draw(kind, text) => todo.push((kind, text)),
            }
        }
        let Some(s) = &setup else { continue };
        let count = todo.len();
        for (i, (kind, text)) in todo.into_iter().enumerate() {
            // (A broken font may make a reader panic: its text is then drawn as text.)
            let image = crate::graphics::safely(|| match kind {
                Kind::Emoji(cells) => font.get_or_insert_with(emoji::Font::open).as_ref()?.draw(&text, if cells == AND_A_HALF { s.cell[0] * 3 / 2 } else { s.cell[0] * cells }, s.cell[1]).map(|i| (i, [0.0, 0.0])),
                Kind::Run(style) => draw_run(s.faces[style].as_ref()?, &text, s.font, s.cell[0]),
            });
            if done.send(Made { age: s.age, kind, text, image }).is_err() {
                return;
            }
            // A screen of new ones comes in a few steps, not one frame each.
            if i % 32 == 31 || i + 1 == count {
                ctx.request_repaint();
            }
        }
    }
}

/// `text` as the font joins it, in cells of `cell` pixels, or `None` when it leaves each character as it is.
fn draw_run(face: &Face, text: &str, size: f32, cell: usize) -> Option<(ColorImage, [f32; 2])> {
    use ab_glyph::{Font as _, PxScale};
    let shaper = rustybuzz::Face::from_slice(&face.data, face.index)?;
    let alone: Vec<u16> = text.chars().map(|c| shaper.glyph_index(c).map(|g| g.0)).collect::<Option<_>>()?;
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(text);
    let shaped = rustybuzz::shape(&shaper, &[], buffer);
    let (glyphs, places) = (shaped.glyph_infos(), shaped.glyph_positions());
    if glyphs.iter().map(|g| g.glyph_id as u16).eq(alone.iter().copied()) {
        return None;
    }
    // Joined or not, it has to take the characters' cells.
    let advance = shaper.glyph_hor_advance(rustybuzz::ttf_parser::GlyphId(*alone.first()?))? as f32;
    let wide: i32 = places.iter().map(|p| p.x_advance).sum();
    if advance <= 0.0 || (wide as f32 - advance * alone.len() as f32).abs() > advance * 0.02 {
        return None;
    }

    // The scale egui rounds to (`epaint`'s `FontImplCache` and `FontImpl::new`), and across, what fills the cells: they are whole pixels.
    let font = ab_glyph::FontRef::try_from_slice_and_index(&face.data, face.index).ok()?;
    let tall = font.height_unscaled();
    let scale = (size * tall / font.units_per_em()?).round();
    let (across, up) = (cell as f32 / advance, scale / tall);
    let mut pen = 0.0;
    let mut outlines = Vec::new();
    for (g, p) in glyphs.iter().zip(places) {
        let at = ab_glyph::point((pen + p.x_offset as f32) * across, -(p.y_offset as f32) * up);
        outlines.extend(font.outline_glyph(ab_glyph::GlyphId(g.glyph_id as u16).with_scale_and_position(PxScale { x: across * tall, y: scale }, at)));
        pen += p.x_advance as f32;
    }
    let bounds: Vec<ab_glyph::Rect> = outlines.iter().map(|o| o.px_bounds()).collect();
    let min = |of: fn(&ab_glyph::Rect) -> f32| bounds.iter().map(of).fold(f32::INFINITY, f32::min);
    let (left, top, right, bottom) = (min(|b| b.min.x), min(|b| b.min.y), -min(|b| -b.max.x), -min(|b| -b.max.y));
    if !(right > left && bottom > top) {
        return None;
    }
    let (w, h) = ((right - left) as usize, (bottom - top) as usize);
    if w >= PAGE[0] || h >= PAGE[1] {
        return None;
    }
    let mut cover = vec![0.0f32; w * h];
    for (o, b) in outlines.iter().zip(&bounds) {
        let (x0, y0) = ((b.min.x - left) as usize, (b.min.y - top) as usize);
        o.draw(|x, y, v| {
            if let Some(c) = cover.get_mut((y0 + y as usize) * w + x0 + x as usize) {
                *c = (*c + v).min(1.0);
            }
        });
    }
    let mut image = ColorImage::new([w, h], Color32::TRANSPARENT);
    for (px, c) in image.pixels.iter_mut().zip(cover) {
        // The curve egui gives its own glyphs (`FontImage::srgba_pixels`), or these would look thinner.
        let a = (c.max(0.0).powf(0.55) * 255.0).round() as u8;
        *px = Color32::from_rgba_premultiplied(a, a, a, a);
    }
    Some((image, [left, top]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled() -> Face {
        Face { data: Cow::Borrowed(s_style::fonts::JB_REGULAR), index: 0 }
    }

    #[test]
    fn the_bundled_font_joins_these() {
        for text in ["=>", "!=", "===", "->", "--", "||", "::", "<!--", "<=>"] {
            let (img, at) = draw_run(&bundled(), text, 14.0, 8).unwrap_or_else(|| panic!("{text}"));
            // In its cells (a pixel over at most), above and below the line the letters stand on.
            let cells = (text.len() * 8) as f32;
            assert!(at[0] >= -1.0 && at[0] + img.size[0] as f32 <= cells + 1.0, "{text}: {at:?} {:?}", img.size);
            assert!(at[1] < 0.0 && img.size[1] < 24, "{text}: {at:?} {:?}", img.size);
            assert!(img.pixels.iter().any(|p| p.a() > 200), "{text}");
        }
    }

    #[test]
    fn and_leaves_these() {
        for text in ["[]", "{}", "=====", "-", "=!"] {
            assert!(draw_run(&bundled(), text, 14.0, 8).is_none(), "{text}");
        }
        // A character it lacks.
        assert!(draw_run(&bundled(), "=漢", 14.0, 8).is_none());
    }

    #[test]
    fn a_page_fills_row_by_row() {
        let (mut x, mut y, mut row) = (0, 0, 0);
        let mut place = |w, h| room(&mut x, &mut y, &mut row, w, h);
        assert_eq!((place(500, 20), place(500, 30), place(500, 10)), (Some([0, 0]), Some([501, 0]), Some([0, 31])));
        assert_eq!((place(1000, 470), place(1000, 10)), (Some([0, 42]), None));
    }

    #[test]
    fn asked_for_once_and_made_once() {
        let ctx = egui::Context::default();
        let mut s = Sprites::new(&ctx, [Some(bundled()), None, None, None]);
        let (cell, mut seen) = (vec2(8.0, 18.0), (Entry::Waiting, Entry::Waiting));
        for _ in 0..500 {
            s.begin(&ctx, cell, 14.0);
            seen = (s.run("=>", 0), s.run("[]", 0));
            assert!(s.waiting <= 2);
            if seen.0 != Entry::Waiting && seen.1 != Entry::Waiting {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(matches!(seen, (Entry::Ready(_), Entry::Nothing)), "{seen:?}");
        // No font for bold here, so nothing to join, and another size makes them again.
        s.begin(&ctx, cell, 20.0);
        assert_eq!((s.run("=>", 0), s.waiting, s.pages.len()), (Entry::Waiting, 1, 0));
    }
}
