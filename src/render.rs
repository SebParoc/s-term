use std::collections::HashMap;
use std::sync::Arc;

use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::CursorShape;
use egui::{pos2, vec2, Color32, FontFamily, FontId, Galley, Painter, Pos2, Rect, Stroke, Vec2};

use crate::emoji;
use crate::fonts::{MONO_BOLD, MONO_BOLD_ITALIC, MONO_ITALIC, TOFU};
use crate::pane::Listener;
use crate::sprites::{self, Entry, Sprite, Sprites};
use crate::theme::{c32, lerp_rect, TermColors, Theme};

/// Laid-out single glyphs, reused across frames (text layout is the expensive part).
pub struct GlyphCache {
    map: HashMap<(char, bool, bool), Arc<Galley>>,
    size: f32,
    /// Colour emoji and ligatures, which egui can't lay out.
    pub sprites: Sprites,
    /// Characters no installed font has, for the app to find a system font for (`fonts::Fallbacks`).
    pub missing: Vec<char>,
}

impl GlyphCache {
    pub fn new(ctx: &egui::Context, size: f32, faces: sprites::Faces) -> Self {
        Self { map: HashMap::new(), size, sprites: Sprites::new(ctx, faces), missing: Vec::new() }
    }

    pub fn reset(&mut self, size: f32) {
        self.map.clear();
        self.size = size;
    }

    fn font(&self, bold: bool, italic: bool) -> FontId {
        match (bold, italic) {
            (true, true) => FontId::new(self.size, FontFamily::Name(MONO_BOLD_ITALIC.into())),
            (true, false) => FontId::new(self.size, FontFamily::Name(MONO_BOLD.into())),
            (false, true) => FontId::new(self.size, FontFamily::Name(MONO_ITALIC.into())),
            (false, false) => FontId::monospace(self.size),
        }
    }
}

struct GlyphReq {
    pos: Pos2,
    row: usize,
    col: usize,
    span: f32,
    c: char,
    combining: Option<String>,
    color: Color32,
    bold: bool,
    italic: bool,
    /// What is behind it: characters are joined only within one selection or one search match.
    behind: Behind,
    /// An emoji's picture, painted in the place of its characters.
    emoji: Option<Sprite>,
    /// Part of a run whose ligatures are painted at once.
    joined: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Behind {
    Ground,
    Selection,
    Match,
}

impl GlyphReq {
    /// Whether a coding font may join it with others.
    fn joins(&self) -> bool {
        self.combining.is_none() && sprites::joins(self.c)
    }

    /// Whether it goes on with a run of such characters, right after `before` and looking the same.
    fn follows(&self, before: &GlyphReq) -> bool {
        self.joins() && self.row == before.row && self.col == before.col + 1 && (self.color, self.bold, self.italic, self.behind) == (before.color, before.bold, before.italic, before.behind)
    }
}

/// Puts the emoji that begins in column `col` in `text`, and says how many cells its picture takes, if there is one.
fn emoji_at(line: &Row<Cell>, col: usize, cols: usize, text: &mut String) -> Option<usize> {
    let cell = &line[Column(col)];
    let rest = cell.zerowidth().unwrap_or_default();
    let next = (col + 1 < cols).then(|| &line[Column(col + 1)]);
    text.clear();
    // A flag is two letters, each in its cell.
    if emoji::is_flag_letter(cell.c) {
        let other = next.filter(|n| emoji::is_flag_letter(n.c))?;
        text.extend([cell.c, other.c]);
        return Some(2);
    }
    if !emoji::is_emoji(cell.c, rest) {
        return None;
    }
    text.push(cell.c);
    text.extend(rest);
    // ⚠️ and its like move the cursor by one cell only: they are drawn over the blank after them, as large as the others when
    // there is another blank, or else over half of it, so that the word after them stays apart; and small where there is none.
    let blank = |c: usize| c < cols && line[Column(c)].c == ' ' && line[Column(c)].bg == cell.bg && !line[Column(c)].flags.intersects(Flags::INVERSE | Flags::ALL_UNDERLINES);
    Some(match () {
        _ if cell.flags.contains(Flags::WIDE_CHAR) => 2,
        _ if !blank(col + 1) => 1,
        _ if col + 2 >= cols || blank(col + 2) => 2,
        _ => sprites::AND_A_HALF,
    })
}

/// Paints Unicode block elements (U+2580–U+259F) procedurally. Returns false for other chars.
fn paint_block(p: &Painter, cell: Rect, c: char, color: Color32) -> bool {
    // Fractions of the cell: (x0, y0, x1, y1).
    const UL: (f32, f32, f32, f32) = (0.0, 0.0, 0.5, 0.5);
    const UR: (f32, f32, f32, f32) = (0.5, 0.0, 1.0, 0.5);
    const LL: (f32, f32, f32, f32) = (0.0, 0.5, 0.5, 1.0);
    const LR: (f32, f32, f32, f32) = (0.5, 0.5, 1.0, 1.0);
    let n = c as u32;
    if (0x2800..=0x28FF).contains(&n) {
        return paint_braille(p, cell, (n - 0x2800) as u8, color);
    }
    let mut alpha = 1.0;
    let parts: &[(f32, f32, f32, f32)] = match n {
        0x2580 => &[(0.0, 0.0, 1.0, 0.5)],
        0x2581..=0x2588 => {
            let h = (n - 0x2580) as f32 / 8.0;
            return fill(p, cell, &[(0.0, 1.0 - h, 1.0, 1.0)], color);
        }
        0x2589..=0x258F => {
            let w = (0x2590 - n) as f32 / 8.0;
            return fill(p, cell, &[(0.0, 0.0, w, 1.0)], color);
        }
        0x2590 => &[(0.5, 0.0, 1.0, 1.0)],
        0x2591..=0x2593 => {
            alpha = (n - 0x2590) as f32 * 0.25;
            &[(0.0, 0.0, 1.0, 1.0)]
        }
        0x2594 => &[(0.0, 0.0, 1.0, 0.125)],
        0x2595 => &[(0.875, 0.0, 1.0, 1.0)],
        0x2596 => &[LL],
        0x2597 => &[LR],
        0x2598 => &[UL],
        0x2599 => &[UL, LL, LR],
        0x259A => &[UL, LR],
        0x259B => &[UL, UR, LL],
        0x259C => &[UL, UR, LR],
        0x259D => &[UR],
        0x259E => &[UR, LL],
        0x259F => &[UR, LL, LR],
        _ => return false,
    };
    fill(p, cell, parts, color.gamma_multiply(alpha))
}

/// Paints a Braille pattern (U+2800–U+28FF) as a 2×4 dot grid. Many fonts (including the bundled
/// JetBrains Mono) lack these, yet CLI spinners (npm, cargo, …) use them constantly.
fn paint_braille(p: &Painter, cell: Rect, bits: u8, color: Color32) -> bool {
    // Bit → (column, row), per the Unicode dot numbering 1-2-3-7 (left) and 4-5-6-8 (right).
    const DOTS: [(f32, f32); 8] = [(0., 0.), (0., 1.), (0., 2.), (1., 0.), (1., 1.), (1., 2.), (0., 3.), (1., 3.)];
    let (o, s) = (cell.min, cell.size());
    let r = (s.x * 0.14).min(s.y * 0.07).max(0.75);
    for (i, &(col, row)) in DOTS.iter().enumerate() {
        if bits & (1 << i) != 0 {
            let center = o + vec2(s.x * (0.3 + 0.4 * col), s.y * (0.2 + 0.2 * row));
            p.circle_filled(center, r, color);
        }
    }
    true
}

fn fill(p: &Painter, cell: Rect, parts: &[(f32, f32, f32, f32)], color: Color32) -> bool {
    let (o, s) = (cell.min, cell.size());
    for &(x0, y0, x1, y1) in parts {
        // Snap to physical pixels so neighbouring cells/rects tile without seams.
        let r = Rect::from_min_max(o + vec2(x0 * s.x, y0 * s.y), o + vec2(x1 * s.x, y1 * s.y));
        p.rect_filled(p.round_rect_to_pixels(r), 0.0, color);
    }
    true
}

/// Per-pane animated cursor state.
#[derive(Default)]
pub struct CursorAnim {
    /// Leading and trailing edges of the cursor shape; the tail lags to give a smear while it moves.
    head: Option<Rect>,
    tail: Option<Rect>,
    /// Last target shape rect, to notice moves (which restart the blink).
    target: Option<Rect>,
    moved_at: f64,
}

/// Active scrollback search matches to highlight in the painted pane.
pub struct SearchHighlight<'a> {
    pub matches: &'a [crate::search::Match],
    pub current: Option<usize>,
}

pub struct Frame<'a> {
    pub painter: &'a Painter,
    pub origin: Pos2,
    /// The line of the grid in each row (`commands::View`: folded outputs aren't shown).
    pub view: &'a crate::commands::View,
    pub theme: &'a Theme,
    pub cell: Vec2,
    pub focused: bool,
    pub faux_bold: bool,
    pub ligatures: bool,
    /// Smoothing factors for this frame's cursor movement (0..1): leading edge, trailing edge.
    pub cursor_k: f32,
    pub cursor_tail_k: f32,
    /// Forces this cursor shape instead of the one the program asked for.
    pub cursor_shape: Option<CursorShape>,
    /// Seconds since start, for the blink.
    pub time: f64,
    pub blink: bool,
    /// Optional search matches to highlight in this pane.
    pub search: Option<SearchHighlight<'a>>,
    /// Optional hovered link (Ctrl+hover) to underline in this pane.
    pub link: Option<&'a crate::links::LinkMatch>,
    pub pictures: &'a crate::graphics::Pictures,
}

/// Solid for this long after the cursor moves, then fades in and out.
const BLINK_HOLD: f64 = 0.6;
const BLINK_PERIOD: f64 = 1.1;
/// Stop blinking (stay solid) after this long without movement, to let the app go idle.
const BLINK_TIMEOUT: f64 = 15.0;

/// Cursor opacity at `t` seconds since it last moved, and seconds until the next frame is needed.
fn blink_alpha(t: f64) -> (f32, f32) {
    if t < BLINK_HOLD {
        return (1.0, (BLINK_HOLD - t) as f32);
    }
    if t > BLINK_TIMEOUT {
        return (1.0, f32::INFINITY);
    }
    let phase = ((t - BLINK_HOLD) / BLINK_PERIOD).fract();
    let c = (phase * std::f64::consts::TAU).cos() as f32;
    // Smoothstep around the cosine gives a plateau at both ends and a soft fade between.
    let x = ((c + 0.6) / 1.2).clamp(0.0, 1.0);
    let a = x * x * (3.0 - 2.0 * x);
    // Plateaus don't need frames.
    let next = if a == 0.0 || a == 1.0 { 1.0 / 30.0 } else { 0.0 };
    (0.08 + 0.92 * a, next)
}

/// The rect a cursor of `shape` covers inside cell `r`.
fn shape_rect(r: Rect, shape: CursorShape) -> Rect {
    match shape {
        CursorShape::Beam => Rect::from_min_size(r.min, vec2(2.0, r.height())),
        CursorShape::Underline => Rect::from_min_max(pos2(r.min.x, r.max.y - 2.0), r.max),
        _ => r,
    }
}

/// Convex hull of two rects (monotone chain), clockwise in screen space.
fn hull(a: Rect, b: Rect) -> Vec<Pos2> {
    let mut pts: Vec<Pos2> = [a, b].iter().flat_map(|r| [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()]).collect();
    pts.sort_by(|p, q| p.x.total_cmp(&q.x).then(p.y.total_cmp(&q.y)));
    let cross = |o: Pos2, a: Pos2, b: Pos2| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let mut h: Vec<Pos2> = Vec::with_capacity(9);
    for pass in 0..2 {
        let start = h.len();
        let iter: Box<dyn Iterator<Item = &Pos2>> = if pass == 0 { Box::new(pts.iter()) } else { Box::new(pts.iter().rev()) };
        for &p in iter {
            while h.len() >= start + 2 && cross(h[h.len() - 2], h[h.len() - 1], p) <= 0.0 {
                h.pop();
            }
            h.push(p);
        }
        h.pop();
    }
    h
}

/// Paints the grid. Returns seconds until the cursor needs another frame (0 = now, infinity = never).
pub fn paint_terminal(
    f: &Frame,
    term: &Term<Listener>,
    glyphs: &mut GlyphCache,
    cursor_anim: &mut CursorAnim,
) -> f32 {
    let (p, theme, cell) = (f.painter, f.theme, f.cell);
    let content = term.renderable_content();
    let selection = content.selection;
    let mut cursor = content.cursor;
    if let Some(shape) = f.cursor_shape.filter(|_| cursor.shape != CursorShape::Hidden) {
        cursor.shape = shape;
    }
    let colors = content.colors;

    let mut reqs: Vec<GlyphReq> = Vec::with_capacity(4096);
    // (cell rect, index of its glyph in reqs, fg, bg)
    let mut cursor_cell: Option<(Rect, Option<usize>, Color32)> = None;
    let mut match_idx = 0usize;
    glyphs.sprites.begin(p.ctx(), cell, glyphs.size);
    let mut text = String::new();
    // The cell with the second letter of a flag that began in the one before, and whether the flag's picture covers it.
    let mut flag_end: Option<((usize, usize), bool)> = None;
    // The cells that stand for a row of a picture.
    let mut slices: Vec<crate::graphics::Slice> = Vec::new();

    let (grid, cols) = (term.grid(), term.grid().columns());
    let cells = f.view.rows.iter().enumerate().flat_map(|(row, &l)| {
        let line = &grid[Line(l)];
        (0..cols).map(move |c| (row, Point::new(Line(l), Column(c)), &line[Column(c)]))
    });
    for (row, point, c) in cells {
        let mut flags = c.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        if let Some((id, part)) = crate::graphics::tag_of(c) {
            slices.push(crate::graphics::Slice { row, col: point.column.0, id, part });
            // (The line through it is only for alacritty.)
            flags.remove(Flags::STRIKEOUT);
        }

        let bold = flags.contains(Flags::BOLD);
        let italic = flags.contains(Flags::ITALIC);
        let mut fg = theme.resolve(c.fg, colors, bold);
        let mut bg = theme.resolve(c.bg, colors, false);
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if flags.contains(Flags::DIM) {
            fg = crate::theme::dim(theme, fg);
        }
        fg = crate::theme::readable(theme, fg, bg, flags.contains(Flags::DIM), c.c);
        if flags.contains(Flags::HIDDEN) {
            fg = bg;
        }

        let span = if flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 } * cell.x;
        let pos = f.origin + vec2(point.column.0 as f32 * cell.x, row as f32 * cell.y);
        let rect = Rect::from_min_size(pos, vec2(span, cell.y));

        // Search match highlight (matches are sorted in Point order, so advancing `match_idx` is O(1) amortized).
        let search_hit = f.search.as_ref().and_then(|s| {
            while match_idx < s.matches.len() && s.matches[match_idx].end < point {
                match_idx += 1;
            }
            s.matches.get(match_idx).filter(|m| m.contains(point)).map(|_| s.current == Some(match_idx))
        });

        let mut fg32 = c32(fg);
        let mut behind = Behind::Ground;
        if selection.is_some_and(|s| s.contains(point)) {
            p.rect_filled(rect, 0.0, theme.selection);
            behind = Behind::Selection;
        } else if let Some(is_cur) = search_hit {
            behind = Behind::Match;
            if is_cur {
                p.rect_filled(rect, 0.0, theme.accent);
                fg32 = theme.bar;
            } else {
                p.rect_filled(rect, 0.0, theme.accent.gamma_multiply(0.28));
            }
        } else if bg != theme.bg {
            p.rect_filled(rect, 0.0, c32(bg));
        }

        let ul_col = c.underline_color().map(|uc| c32(theme.resolve(uc, colors, false))).unwrap_or(fg32);
        if f.link.is_some_and(|l| l.contains(point)) {
            let y = rect.max.y - 1.5;
            p.line_segment([pos2(rect.min.x, y), pos2(rect.max.x, y)], Stroke::new(1.2_f32, theme.accent));
        } else if flags.contains(Flags::UNDERCURL) {
            let y = rect.max.y - 2.0;
            let amp = 1.4_f32;
            let steps = 4usize;
            let pts: Vec<Pos2> = (0..=steps)
                .map(|i| {
                    let frac = i as f32 / steps as f32;
                    let x = rect.min.x + frac * rect.width();
                    let dy = (frac * std::f32::consts::TAU).sin() * amp;
                    pos2(x, y + dy)
                })
                .collect();
            p.add(egui::Shape::line(pts, Stroke::new(1.1_f32, ul_col)));
        } else if flags.contains(Flags::DOUBLE_UNDERLINE) {
            p.line_segment([pos2(rect.min.x, rect.max.y - 2.8), pos2(rect.max.x, rect.max.y - 2.8)], Stroke::new(0.9_f32, ul_col));
            p.line_segment([pos2(rect.min.x, rect.max.y - 0.9), pos2(rect.max.x, rect.max.y - 0.9)], Stroke::new(0.9_f32, ul_col));
        } else if flags.contains(Flags::DOTTED_UNDERLINE) {
            let y = rect.max.y - 1.5;
            let w = rect.width();
            for frac in [0.18, 0.52, 0.85] {
                p.circle_filled(pos2(rect.min.x + w * frac, y), 0.85, ul_col);
            }
        } else if flags.contains(Flags::DASHED_UNDERLINE) {
            let y = rect.max.y - 1.5;
            let mid = rect.min.x + rect.width() * 0.65;
            p.line_segment([pos2(rect.min.x + 0.5, y), pos2(mid, y)], Stroke::new(1.0_f32, ul_col));
        } else if flags.contains(Flags::UNDERLINE) {
            let y = rect.max.y - 1.5;
            p.line_segment([pos2(rect.min.x, y), pos2(rect.max.x, y)], Stroke::new(1.0_f32, ul_col));
        }
        if flags.contains(Flags::STRIKEOUT) {
            let y = rect.center().y;
            p.line_segment([pos2(rect.min.x, y), pos2(rect.max.x, y)], Stroke::new(1.0_f32, fg32));
        }

        let of_flag = flag_end.take().filter(|&(at, _)| at == (row, point.column.0)).map(|(_, covered)| covered);
        let visible = c.c != ' ' && c.c != '\t' && of_flag != Some(true);
        let mut picture = None;
        if visible && of_flag.is_none() && !flags.contains(Flags::HIDDEN) && (!c.c.is_ascii() || c.extra.is_some()) {
            if let Some(cells) = emoji_at(&grid[point.line], point.column.0, cols, &mut text) {
                picture = match glyphs.sprites.emoji(&text, cells) {
                    // No colour font has it: as text.
                    Entry::Nothing => None,
                    e => Some(e),
                };
                if emoji::is_flag_letter(c.c) {
                    flag_end = Some(((row, point.column.0 + 1), picture.is_some()));
                }
            }
        }
        // While its picture is being made, for a frame or two, there is nothing, rather than an outline that then changes.
        let visible = visible && picture != Some(Entry::Waiting);
        // Block elements are drawn as exact cell-filling rects: font glyphs rarely cover the
        // full cell height (line_height > 1, ascent/descent), which leaves seams between rows.
        let block = visible && paint_block(p, rect, c.c, fg32);
        let is_cursor = point == cursor.point && cursor.shape != CursorShape::Hidden;
        if is_cursor {
            cursor_cell = Some((rect, (visible && !block).then_some(reqs.len()), c32(bg)));
        }
        if visible && !block {
            let emoji = match picture {
                Some(Entry::Ready(s)) => Some(s),
                _ => None,
            };
            reqs.push(GlyphReq {
                pos,
                row,
                col: point.column.0,
                span,
                c: c.c,
                combining: c.zerowidth().filter(|zw| !zw.is_empty()).map(|zw| std::iter::once(c.c).chain(zw.iter().copied()).collect()),
                // (An emoji keeps its own colours, but is faint in faint text.)
                color: if emoji.is_none() { fg32 } else if flags.contains(Flags::DIM) { Color32::WHITE.gamma_multiply(0.6) } else { Color32::WHITE },
                bold,
                italic,
                behind,
                emoji,
                joined: false,
            });
        }
    }

    // Over the ground and the selection, and under the cursor. A picture leaves out the cells with text in them.
    let at = |row: usize, col: usize| Point::new(Line(f.view.rows[row]), Column(col));
    let blank = |row: usize, col: usize| matches!(grid[at(row, col)].c, ' ' | '\t');
    f.pictures.paint(p, f.origin, cell, cols, &slices, f.time, theme.selection, blank, |row, col| selection.is_some_and(|s| s.contains(at(row, col))));

    // Punctuation the font joins (=> != ===): looked for only where two or more of it stand together and look the same,
    // and not under the cursor, where each character has to be seen.
    let mut runs: Vec<(usize, Sprite)> = Vec::new();
    if f.ligatures {
        let under = cursor_cell.and_then(|c| c.1);
        let mut i = 0;
        while i < reqs.len() {
            if !reqs[i].joins() {
                i += 1;
                continue;
            }
            let mut end = i + 1;
            while end < reqs.len() && reqs[end].follows(&reqs[end - 1]) {
                end += 1;
            }
            if (2..=sprites::LONGEST).contains(&(end - i)) && !under.is_some_and(|u| (i..end).contains(&u)) {
                text.clear();
                text.extend(reqs[i..end].iter().map(|r| r.c));
                if let Entry::Ready(s) = glyphs.sprites.run(&text, sprites::style(reqs[i].bold, reqs[i].italic)) {
                    reqs[i..end].iter_mut().for_each(|r| r.joined = true);
                    runs.push((i, s));
                }
            }
            i = end;
        }
    }

    // Resolve all glyphs with one fonts lock; only unseen glyphs get laid out.
    let galleys: Vec<Option<Arc<Galley>>> = p.ctx().fonts(|fonts| {
        reqs.iter()
            .map(|r| match &r.combining {
                _ if r.emoji.is_some() => None,
                Some(s) => {
                    let font = glyphs.font(r.bold, r.italic);
                    if r.c != TOFU && !fonts.has_glyph(&font, r.c) {
                        glyphs.missing.push(r.c);
                    }
                    Some(fonts.layout_no_wrap(s.clone(), font, Color32::WHITE))
                }
                None => {
                    let font = glyphs.font(r.bold, r.italic);
                    let missing = &mut glyphs.missing;
                    let galley = glyphs.map.entry((r.c, r.bold, r.italic)).or_insert_with(|| {
                        if r.c != TOFU && !fonts.has_glyph(&font, r.c) {
                            missing.push(r.c);
                        }
                        fonts.layout_no_wrap(r.c.to_string(), font, Color32::WHITE)
                    });
                    Some(galley.clone())
                }
            })
            .collect()
    });

    let place = |r: &GlyphReq, g: &Arc<Galley>| {
        pos2(r.pos.x + ((r.span - g.size().x) * 0.5).max(0.0), r.pos.y + ((cell.y - g.size().y) * 0.5).max(0.0).round())
    };
    for (r, g) in reqs.iter().zip(&galleys) {
        let Some(g) = g.as_ref().filter(|_| !r.joined) else { continue };
        let at = place(r, g);
        p.galley_with_override_text_color(at, g.clone(), r.color);
        if r.bold && f.faux_bold {
            p.galley_with_override_text_color(at + vec2(0.6, 0.0), g.clone(), r.color);
        }
    }
    // The pictures: emoji from the corner of their cell, runs from where their first character stands on its line, to the
    // physical pixel as egui rounds its own glyphs.
    let ppp = p.ctx().pixels_per_point();
    let px = |v: f32| (v * ppp).round();
    let mut pictures: Vec<(Sprite, Pos2, Color32)> = reqs.iter().filter_map(|r| Some((r.emoji?, pos2(px(r.pos.x), px(r.pos.y)), r.color))).collect();
    for &(i, s) in &runs {
        let (r, Some(g)) = (&reqs[i], &galleys[i]) else { continue };
        let line = g.rows.first().and_then(|row| row.glyphs.first()).map_or(0.0, |first| first.pos.y);
        let at = pos2(px(r.pos.x), px(place(r, g).y) + px(line));
        pictures.push((s, at, r.color));
        if r.bold && f.faux_bold {
            pictures.push((s, at + vec2(px(0.6).max(1.0), 0.0), r.color));
        }
    }
    sprites::paint(p, pictures);

    // ---- cursor
    let Some((cell_rect, glyph, cell_bg)) = cursor_cell else {
        *cursor_anim = CursorAnim::default();
        return f32::INFINITY;
    };
    let cc = c32(theme.cursor);
    let target = shape_rect(cell_rect, cursor.shape);
    if !f.focused {
        *cursor_anim = CursorAnim { head: Some(target), tail: Some(target), target: Some(target), moved_at: f.time };
        p.rect_stroke(cell_rect.shrink(0.5), 2.0, Stroke::new(1.0_f32, cc.gamma_multiply(0.7)));
        return f32::INFINITY;
    }

    if cursor_anim.target != Some(target) {
        cursor_anim.target = Some(target);
        cursor_anim.moved_at = f.time;
    }
    let settle = |cur: Option<Rect>, k: f32| {
        let r = lerp_rect(cur.unwrap_or(target), target, k);
        if (r.min - target.min).length() + (r.max - target.max).length() < 0.5 { target } else { r }
    };
    let head = settle(cursor_anim.head, f.cursor_k);
    let tail = settle(cursor_anim.tail, f.cursor_tail_k);
    cursor_anim.head = Some(head);
    cursor_anim.tail = Some(tail);
    let arrived = head == target && tail == target;

    let (alpha, next) = if f.blink && arrived { blink_alpha(f.time - cursor_anim.moved_at) } else { (1.0, f32::INFINITY) };
    let col = cc.gamma_multiply(alpha);

    if !arrived {
        // Smear: the hull of the leading and trailing edges, slightly faded behind the head.
        let trail = hull(head, tail);
        p.add(egui::Shape::convex_polygon(trail, cc.gamma_multiply(0.55), Stroke::NONE));
        p.rect_filled(head, 1.0, cc);
        return 0.0;
    }

    match cursor.shape {
        CursorShape::HollowBlock => {
            p.rect_stroke(head.shrink(0.5), 2.0, Stroke::new(1.0_f32, col));
        }
        CursorShape::Beam | CursorShape::Underline => {
            p.rect_filled(head, 1.0, col);
        }
        _ => {
            p.rect_filled(head, 2.0, col);
            if let Some(i) = glyph {
                let r = &reqs[i];
                if let Some(galley) = &galleys[i] {
                    // Re-draw the glyph under the block in the cell's background color, fading with the block.
                    let inv = if cell_bg == cc { c32(theme.bg) } else { cell_bg };
                    let g = crate::theme::lerp_color(r.color, inv, alpha);
                    p.galley_with_override_text_color(place(r, galley), galley.clone(), g);
                } else if let Some(s) = r.emoji {
                    sprites::paint(p, vec![(s, pos2(px(r.pos.x), px(r.pos.y)), r.color)]);
                }
            }
        }
    }
    next
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;

    /// The emoji in a line: the column each begins in, its characters, and how many cells its picture takes.
    fn emoji_in(input: &str) -> Vec<(usize, String, usize)> {
        let mut term = Term::new(Config::default(), &crate::pane::GridSize { cols: 12, rows: 2 }, VoidListener);
        let mut parser: Processor = Processor::new();
        for &b in input.as_bytes() {
            parser.advance(&mut term, b);
        }
        let (line, mut text) = (&term.grid()[Line(0)], String::new());
        (0..12).filter_map(|col| emoji_at(line, col, 12, &mut text).map(|cells| (col, text.clone(), cells))).collect()
    }

    #[test]
    fn a_picture_for_each_emoji() {
        assert_eq!(emoji_in("ok ✅ 漢 ✔ ⏺"), [(3, "✅".into(), 2)]);
        assert_eq!(emoji_in("👩‍💻👍🏽"), [(0, "👩‍💻".into(), 2), (2, "👍🏽".into(), 2)]);
        // One cell for the cursor: over the blank after it, or small.
        assert_eq!(emoji_in("⚠️ a ⚠️b"), [(0, "⚠️".into(), sprites::AND_A_HALF), (4, "⚠️".into(), 1)]);
        assert_eq!(emoji_in("⚠️  a")[0].2, 2);
        assert_eq!(emoji_in("1️⃣ 2"), [(0, "1️⃣".into(), sprites::AND_A_HALF)]);
        // In the last column there is nothing after it.
        assert_eq!(emoji_in("           ⚠️"), [(11, "⚠️".into(), 1)]);
    }

    #[test]
    fn a_flag_is_two_letters() {
        assert_eq!(emoji_in("🇮🇹 x")[0], (0, "🇮🇹".into(), 2));
        // A letter alone is text.
        assert!(emoji_in("🇮 x").is_empty());
    }

    #[test]
    fn a_run_is_of_one_look() {
        let req = |c: char, col: usize| GlyphReq { pos: Pos2::ZERO, row: 0, col, span: 8.0, c, combining: None, color: Color32::WHITE, bold: false, italic: false, behind: Behind::Ground, emoji: None, joined: false };
        let first = req('=', 3);
        assert!(req('>', 4).follows(&first));
        assert!(!req('>', 5).follows(&first) && !req('a', 4).follows(&first));
        assert!(!GlyphReq { row: 1, ..req('>', 4) }.follows(&first) && !GlyphReq { bold: true, ..req('>', 4) }.follows(&first));
        assert!(!GlyphReq { color: Color32::RED, ..req('>', 4) }.follows(&first) && !GlyphReq { behind: Behind::Selection, ..req('>', 4) }.follows(&first));
        assert!(!GlyphReq { combining: Some(">\u{301}".into()), ..req('>', 4) }.follows(&first));
    }
}
