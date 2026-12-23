//! Formatted Markdown, for a quick look: the file is cut into blocks once, on the viewer's thread, and drawn here. What
//! `egui_commonmark` can't space, or draws as an error (a diagram, a picture that isn't there, a table), is S-term's own;
//! pictures, quotes, footnotes and the rest still go through it. Reading and editing at length is for another program.

use std::borrow::Cow;
use std::ops::Range;

use egui::text::LayoutJob;
use egui::{FontFamily, Galley, Stroke, TextFormat, UiBuilder, Vec2};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use super::parts::{button, tool, Pic, Tone};
use super::*;
use crate::icons::{self, Icon};
use crate::syntax::{self, Lang};

/// Words that look alike.
#[derive(Clone, Default, PartialEq, Debug)]
pub(super) struct Span {
    text: String,
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    faint: bool,
    link: Option<String>,
}

/// What stands before a list's item.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mark {
    Dot,
    Number(u64),
    /// A task, done or not.
    Task(bool),
}

#[derive(Clone, PartialEq, Debug)]
enum What {
    Heading(u8, Vec<Span>),
    Words(Vec<Span>),
    /// How each column stands, and the rows of cells; the first row is the head.
    Table(Vec<Alignment>, Vec<Vec<Vec<Span>>>),
    /// The language it says, and the code.
    Code(String, String),
    /// A mermaid diagram's source.
    Diagram(String),
    /// A picture that can't be shown: its name, and why.
    NoPicture(String, &'static str),
    Rule,
    /// Markdown for `egui_commonmark`.
    Rest(String),
}

/// A paragraph, a heading, a table …, `depth` lists deep.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Block {
    depth: usize,
    mark: Option<Mark>,
    what: What,
}

/// What a click asks for.
pub(super) enum Click {
    /// To follow a link, as written.
    Link(String),
    /// To open the file in the program for Markdown.
    Open,
}

type Ev<'a> = (Event<'a>, Range<usize>);

/// `md` cut into its blocks; pictures are looked for from `dir`. Reads the disk: not on the UI thread.
pub(super) fn blocks(md: &str, dir: &Path) -> Vec<Block> {
    // (The fonts have no glyph for the mark that asks for an emoji's coloured form.)
    let md: Cow<str> = if md.contains('\u{fe0f}') { md.replace('\u{fe0f}', "").into() } else { md.into() };
    let options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES | Options::ENABLE_DEFINITION_LIST;
    let parser = Parser::new_ext(&md, options);
    // The addresses links are named after, which each piece that goes on as Markdown needs.
    let mut named: Vec<Range<usize>> = parser.reference_definitions().iter().map(|(_, d)| d.span.clone()).collect();
    named.sort_by_key(|r| r.start);
    let named = named.into_iter().map(|r| md[r].trim()).collect::<Vec<_>>().join("\n");
    let events: Vec<Ev> = parser.into_offset_iter().collect();
    let mut cutter = Cutter { md: &md, named, dir, out: vec![] };
    cutter.walk(&events, 0);
    cutter.out
}

/// Where what begins at `i` ends.
fn end_of(ev: &[Ev], i: usize) -> usize {
    let mut open = 0;
    for (j, (e, _)) in ev.iter().enumerate().skip(i) {
        match e {
            Event::Start(_) => open += 1,
            Event::End(_) => open -= 1,
            _ => {}
        }
        if open <= 0 {
            return j;
        }
    }
    ev.len().saturating_sub(1)
}

/// Part of a line of text, not a block of its own.
fn inline(e: &Event) -> bool {
    match e {
        Event::Start(t) => matches!(t, Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }),
        Event::End(_) | Event::Html(_) | Event::Rule => false,
        _ => true,
    }
}

/// The text in `ev`, without its looks.
fn plain(ev: &[Ev]) -> String {
    ev.iter().map(|(e, _)| match e {
        Event::Text(t) | Event::Code(t) => &**t,
        Event::SoftBreak | Event::HardBreak => " ",
        _ => "",
    }).collect()
}

/// Where a picture is.
enum Picture {
    /// Its address for `egui_commonmark`.
    Here(String),
    /// On the web, where S-term doesn't go by itself.
    Web,
    No(&'static str),
}

fn picture(url: &str, dir: &Path) -> Picture {
    let name = match url.split_once("://") {
        Some(("file", p)) => p,
        Some(_) => return Picture::Web,
        None if url.starts_with("data:") => return Picture::No("can't be shown here"),
        None => url,
    };
    // (`my%20plot.png`, and GitHub's `plot.png?raw=true`.)
    let decoded = |s: &str| String::from_utf8_lossy(&crate::files::percent_decode(s)).into_owned();
    let bare = name.split(['?', '#']).next().unwrap_or(name);
    let Some(path) = [name.to_string(), decoded(name), decoded(bare)].iter().map(|n| dir.join(n)).find(|p| p.is_file()) else { return Picture::No("not found") };
    if !super::viewer::shows(&path) {
        return Picture::No("can't be shown here");
    }
    Picture::Here(format!("file://{}", path.display()))
}

/// A piece of a paragraph: words, or a picture among them.
enum Run {
    Words(Span),
    /// The picture, and the words for it where only words fit.
    Picture(What, String),
}

struct Cutter<'a> {
    md: &'a str,
    named: String,
    dir: &'a Path,
    out: Vec<Block>,
}

impl Cutter<'_> {
    fn add(&mut self, depth: usize, what: What) {
        self.out.push(Block { depth, mark: None, what });
    }

    fn walk(&mut self, ev: &[Ev], depth: usize) {
        let mut i = 0;
        while i < ev.len() {
            let (e, at) = &ev[i];
            if inline(e) {
                let mut j = i;
                while j < ev.len() && inline(&ev[j].0) {
                    j = end_of(ev, j) + 1;
                }
                self.words(&ev[i..j], depth, What::Words);
                i = j;
                continue;
            }
            let end = end_of(ev, i);
            let inner = ev.get(i + 1..end).unwrap_or_default();
            match e {
                Event::Start(Tag::Heading { level, .. }) => {
                    let level = *level as u8;
                    self.words(inner, depth, |s| What::Heading(level, s));
                }
                Event::Start(Tag::Paragraph) => self.words(inner, depth, What::Words),
                Event::Start(Tag::List(first)) => self.list(inner, depth, *first),
                Event::Start(Tag::Table(align)) => {
                    let what = self.table(align, inner);
                    self.add(depth, what);
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(l) => l.split([' ', ',', '{']).next().unwrap_or("").to_ascii_lowercase(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    let text = plain(inner).trim_end().to_string();
                    self.add(depth, if lang == "mermaid" { What::Diagram(text) } else { What::Code(lang, text) });
                }
                Event::Rule => self.add(depth, What::Rule),
                // (HTML isn't shown, as in egui_commonmark.)
                Event::Start(Tag::HtmlBlock) | Event::Html(_) | Event::End(_) => {}
                _ => {
                    let rest = self.piece(at);
                    self.add(depth, What::Rest(rest));
                }
            }
            i = end + 1;
        }
    }

    fn list(&mut self, ev: &[Ev], depth: usize, first: Option<u64>) {
        let (mut i, mut n) = (0, first);
        while i < ev.len() {
            let end = end_of(ev, i);
            let item = ev.get(i + 1..end).unwrap_or_default();
            let task = item.iter().take(2).find_map(|(e, _)| if let Event::TaskListMarker(done) = e { Some(*done) } else { None });
            let mark = Some(task.map(Mark::Task).or(n.map(Mark::Number)).unwrap_or(Mark::Dot));
            let at = self.out.len();
            self.walk(item, depth + 1);
            match self.out.get_mut(at) {
                Some(b) if b.depth == depth + 1 && b.mark.is_none() => b.mark = mark,
                // Nothing in it, or another list first.
                _ => self.out.insert(at, Block { depth: depth + 1, mark, what: What::Words(vec![Span::default()]) }),
            }
            n = n.map(|n| n + 1);
            i = end + 1;
        }
    }

    fn table(&self, align: &[Alignment], ev: &[Ev]) -> What {
        let (mut rows, mut row) = (Vec::new(), Vec::new());
        let mut i = 0;
        while i < ev.len() {
            match &ev[i].0 {
                Event::Start(Tag::TableCell) => {
                    let end = end_of(ev, i);
                    row.push(self.runs(ev.get(i + 1..end).unwrap_or_default()).into_iter().map(|r| match r {
                        Run::Words(s) => s,
                        Run::Picture(_, words) => Span { text: words, faint: true, ..Default::default() },
                    }).collect::<Vec<_>>());
                    i = end;
                }
                Event::End(TagEnd::TableHead | TagEnd::TableRow) => rows.push(std::mem::take(&mut row)),
                _ => {}
            }
            i += 1;
        }
        What::Table(align.to_vec(), rows)
    }

    /// The words of `ev` as one block, or several when pictures stand among them.
    fn words(&mut self, ev: &[Ev], depth: usize, make: impl Fn(Vec<Span>) -> What) {
        let mut spans = Vec::new();
        let said = |s: &[Span]| s.iter().any(|s| !s.text.trim().is_empty());
        for r in self.runs(ev) {
            match r {
                Run::Words(mut s) => {
                    if spans.is_empty() {
                        s.text = s.text.trim_start().to_string();
                    }
                    spans.push(s);
                }
                Run::Picture(what, _) => {
                    let before = std::mem::take(&mut spans);
                    if said(&before) {
                        self.add(depth, make(before));
                    }
                    self.add(depth, what);
                }
            }
        }
        if said(&spans) {
            self.add(depth, make(spans));
        }
    }

    fn runs(&self, ev: &[Ev]) -> Vec<Run> {
        let mut out: Vec<Run> = Vec::new();
        let mut now = Span::default();
        let mut i = 0;
        while i < ev.len() {
            let mut say = |text: &str, look: Span| match out.last_mut() {
                Some(Run::Words(s)) if (Span { text: String::new(), ..s.clone() }) == look => s.text.push_str(text),
                _ => out.push(Run::Words(Span { text: text.to_string(), ..look })),
            };
            match &ev[i].0 {
                Event::Start(Tag::Strong) => now.bold = true,
                Event::End(TagEnd::Strong) => now.bold = false,
                Event::Start(Tag::Emphasis) => now.italic = true,
                Event::End(TagEnd::Emphasis) => now.italic = false,
                Event::Start(Tag::Strikethrough) => now.strike = true,
                Event::End(TagEnd::Strikethrough) => now.strike = false,
                Event::Start(Tag::Link { dest_url, .. }) => now.link = Some(dest_url.to_string()),
                Event::End(TagEnd::Link) => now.link = None,
                Event::Start(Tag::Image { dest_url, .. }) => {
                    let end = end_of(ev, i);
                    let alt = plain(ev.get(i + 1..end).unwrap_or_default());
                    let file = dest_url.rsplit('/').next().unwrap_or(dest_url).to_string();
                    let words = if alt.trim().is_empty() { file.clone() } else { alt.trim().to_string() };
                    match picture(dest_url, self.dir) {
                        Picture::Web => say(&words, Span { link: now.link.clone().or_else(|| Some(dest_url.to_string())), ..now.clone() }),
                        Picture::Here(url) => out.push(Run::Picture(What::Rest(format!("![{}](<{url}>)", alt.replace(['[', ']', '\n'], " "))), words)),
                        Picture::No(why) => out.push(Run::Picture(What::NoPicture(file, why), words)),
                    }
                    i = end;
                }
                Event::Text(t) | Event::InlineMath(t) | Event::DisplayMath(t) => say(t, now.clone()),
                Event::Code(t) => say(t, Span { code: true, ..now.clone() }),
                Event::SoftBreak => say(" ", now.clone()),
                Event::HardBreak => say("\n", now.clone()),
                Event::InlineHtml(h) if h.starts_with("<br") => say("\n", now.clone()),
                Event::FootnoteReference(n) => say(&format!("[{n}]"), Span { faint: true, ..now.clone() }),
                _ => {}
            }
            i += 1;
        }
        out
    }

    /// The Markdown at `r` by itself: without the indentation of the list it is in, and with the addresses its links are
    /// named after.
    fn piece(&self, r: &Range<usize>) -> String {
        let line = self.md[..r.start].rfind('\n').map_or(0, |i| i + 1);
        let indent = self.md[line..r.start].chars().count();
        let mut out = String::new();
        for (i, l) in self.md[r.clone()].split('\n').enumerate() {
            let cut = if i == 0 { 0 } else { l.bytes().take(indent).take_while(|b| *b == b' ').count() };
            out.push_str(&l[cut..]);
            out.push('\n');
        }
        out.truncate(out.trim_end().len());
        if !self.named.is_empty() {
            out.push_str("\n\n");
            out.push_str(&self.named);
        }
        out
    }
}

// ------------------------------------------------------------------------------------------------ drawing

/// How far a list's words stand from its marks' edge.
const INDENT: f32 = 26.0;
const SIZE: f32 = 14.0;

/// The room between two blocks: a heading stands nearer to what it is about than to what came before.
fn gap(a: &Block, b: &Block) -> f32 {
    match (&a.what, &b.what) {
        (What::Heading(..), What::Heading(..)) => 14.0,
        (_, What::Heading(1 | 2, _)) => 32.0,
        (_, What::Heading(..)) => 24.0,
        (What::Heading(..), _) => 10.0,
        _ if a.depth > 0 && b.depth > 0 => 6.0,
        _ => 14.0,
    }
}

/// What the blocks' heights hold for: the width, the scale, and which blocks.
type Shape = (u32, u32, usize, usize);

/// Draws `blocks` one under the other, as wide as there is room. `opens_in`: the program for Markdown, when it is one that
/// can be expected to draw a diagram.
pub(super) fn show(ui: &mut egui::Ui, theme: &Theme, cache: &mut egui_commonmark::CommonMarkCache, blocks: &[Block], opens_in: Option<&str>) -> Option<Click> {
    let mut out = None;
    let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
    // How tall each block was when it was drawn: far from the view only that room is kept, so a long file costs no more than a
    // short one. While something is selected all of it is drawn, since what is copied is gathered from what is drawn.
    let id = ui.id().with("s-term-block-heights");
    let shape = (ui.available_width().to_bits(), ui.ctx().pixels_per_point().to_bits(), blocks.as_ptr() as usize, blocks.len());
    let (was, mut heights) = ui.data_mut(|d| d.remove_temp::<(Shape, Vec<f32>)>(id)).unwrap_or_default();
    if was != shape {
        heights = vec![f32::NAN; blocks.len()];
    }
    let near = ui.clip_rect().expand2(vec2(0.0, 600.0));
    let whole = egui::text_selection::LabelSelectionState::load(ui.ctx()).has_selection() || ui.input(|i| i.pointer.any_down());
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            ui.add_space(gap(&blocks[i - 1], b));
        }
        let top = ui.cursor().min.y;
        if !whole && (top > near.max.y || top + heights[i] < near.min.y) && heights[i].is_finite() {
            ui.allocate_space(vec2(ui.available_width(), heights[i]));
            continue;
        }
        let mut room = ui.available_rect_before_wrap();
        room.min.x += INDENT * b.depth as f32;
        if let Some(m) = b.mark {
            mark(ui.painter(), theme, m, b.depth, pos2(room.min.x, room.min.y + (SIZE * 1.5).round() / 2.0));
        }
        let click = ui.allocate_new_ui(UiBuilder::new().max_rect(room).id_salt(("block", i)), |ui| match &b.what {
            What::Heading(n, spans) => {
                let size = [26.0, 20.0, 17.0, 15.0][(*n as usize).clamp(1, 4) - 1];
                words(ui, theme, spans, size, true).map(Click::Link)
            }
            What::Words(spans) => words(ui, theme, spans, SIZE, false).map(Click::Link),
            What::Table(align, rows) => table(ui, theme, align, rows).map(Click::Link),
            What::Code(lang, text) => {
                code(ui, theme, lang, text);
                None
            }
            What::Diagram(text) => diagram(ui, theme, text, opens_in).then_some(Click::Open),
            What::NoPicture(name, why) => {
                no_picture(ui, theme, name, why);
                None
            }
            What::Rule => {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
                ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0_f32, theme.border));
                None
            }
            What::Rest(md) => {
                ui.spacing_mut().item_spacing.y = spacing;
                let w = ui.available_width() as usize;
                egui_commonmark::CommonMarkViewer::new().max_image_width(Some(w)).show(ui, cache, md);
                None
            }
        }).inner;
        heights[i] = ui.cursor().min.y - top;
        out = click.or(out);
    }
    ui.data_mut(|d| d.insert_temp(id, (shape, heights)));
    ui.spacing_mut().item_spacing.y = spacing;
    out
}

/// A list's mark, on the line whose words begin at `at`.
fn mark(p: &egui::Painter, theme: &Theme, m: Mark, depth: usize, at: egui::Pos2) {
    let ink = theme.ink.secondary;
    match m {
        Mark::Dot if depth % 2 == 1 => drop(p.circle_filled(at - vec2(13.0, 0.0), 2.3, ink)),
        Mark::Dot => drop(p.circle_stroke(at - vec2(13.0, 0.0), 2.3, Stroke::new(1.0_f32, ink))),
        Mark::Number(n) => drop(p.text(at - vec2(7.0, 0.0), Align2::RIGHT_CENTER, format!("{n}."), regular(SIZE), ink)),
        Mark::Task(done) => {
            let r = Rect::from_center_size(at - vec2(15.0, 0.0), vec2(15.0, 15.0));
            if done {
                p.rect_filled(r, 4.0, theme.accent);
                icons::draw(p, Icon::Check, icons::center_rect(r.center(), 11.0), theme.bar);
            } else {
                p.rect_stroke(r.shrink(0.5), 4.0, Stroke::new(1.2_f32, theme.ink.tertiary));
            }
        }
    }
}

fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(s_style::fonts::REGULAR.into()))
}

fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(s_style::fonts::SEMIBOLD.into()))
}

/// Links by where they stand among the characters.
type Links = Vec<(Range<usize>, String)>;

/// `spans` laid out, at most `w` wide.
fn layout(ui: &egui::Ui, theme: &Theme, spans: &[Span], size: f32, heading: bool, strong: bool, w: f32) -> (Arc<Galley>, Links) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = w;
    let (mut links, mut n) = (Links::new(), 0);
    for s in spans {
        let font = if s.code {
            FontId::monospace(size - 1.0)
        } else if heading {
            FontId::new(size, FontFamily::Name(s_style::fonts::DISPLAY.into()))
        } else if s.bold || strong {
            semibold(size)
        } else {
            regular(size)
        };
        let ink = if s.link.is_some() {
            theme.accent
        } else if s.faint {
            theme.ink.tertiary
        } else if heading || strong || s.bold || s.code {
            theme.ink.primary
        } else {
            lerp_color(theme.ink.primary, theme.ink.secondary, 0.4)
        };
        let line = |on: bool| if on { Stroke::new(1.0_f32, ink) } else { Stroke::NONE };
        let high = if heading { 1.3 } else { 1.5 };
        job.append(&s.text, 0.0, TextFormat { font_id: font, color: ink, italics: s.italic, strikethrough: line(s.strike), line_height: Some((size * high).round()), background: if s.code { theme.header } else { Color32::TRANSPARENT }, ..Default::default() });
        let to = n + s.text.chars().count();
        links.extend(s.link.clone().map(|l| (n..to, l)));
        n = to;
    }
    if spans.is_empty() {
        job.append("", 0.0, TextFormat { font_id: regular(size), ..Default::default() });
    }
    (ui.fonts(|f| f.layout_job(job)), links)
}

fn words(ui: &mut egui::Ui, theme: &Theme, spans: &[Span], size: f32, heading: bool) -> Option<String> {
    let (g, links) = layout(ui, theme, spans, size, heading, false, ui.available_width());
    let (r, resp) = ui.allocate_exact_size(g.size().max(vec2(0.0, (size * 1.5).round())), CLICK_DRAG);
    lay(ui, theme, r.min, g, resp, &links)
}

/// Paints text that can be selected like any label's. Returns the link that was clicked.
fn lay(ui: &egui::Ui, theme: &Theme, pos: egui::Pos2, g: Arc<Galley>, resp: egui::Response, links: &[(Range<usize>, String)]) -> Option<String> {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, g.text()));
    if !ui.is_rect_visible(resp.rect) {
        return None;
    }
    egui::text_selection::LabelSelectionState::label_text_selection(ui, &resp, pos, g.clone(), theme.ink.primary, Stroke::NONE);
    let at = resp.hover_pos()? - pos;
    g.rows.iter().find(|r| r.rect.contains(at.to_pos2()))?;
    let i = g.cursor_from_pos(at).ccursor.index;
    let url = links.iter().find(|l| (l.0.start..=l.0.end).contains(&i)).map(|l| l.1.clone())?;
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    let clicked = resp.clicked();
    resp.on_hover_text_at_pointer(url.as_str());
    clicked.then_some(url)
}

/// How wide each column is in `room`, from the widths they would like: when that is too much, the narrow ones keep theirs and
/// the wide ones share what is left alike. None goes under a word or so.
fn columns(liked: &[f32], room: f32) -> Vec<f32> {
    let mut out = liked.to_vec();
    if liked.iter().sum::<f32>() <= room {
        return out;
    }
    let mut order: Vec<usize> = (0..liked.len()).collect();
    order.sort_by(|a, b| liked[*a].total_cmp(&liked[*b]));
    let mut left = room;
    for (k, &c) in order.iter().enumerate() {
        out[c] = liked[c].min((left / (liked.len() - k) as f32).max(72.0));
        left -= out[c];
    }
    out
}

fn table(ui: &mut egui::Ui, theme: &Theme, align: &[Alignment], rows: &[Vec<Vec<Span>>]) -> Option<String> {
    const PAD: Vec2 = Vec2::new(12.0, 6.0);
    let n = rows.iter().map(Vec::len).max().filter(|n| *n > 0)?;
    let cell = |ui: &egui::Ui, row: usize, spans: &[Span], w: f32| layout(ui, theme, spans, 13.5, false, row == 0, w);
    let mut liked = vec![8.0_f32; n];
    for (i, row) in rows.iter().enumerate() {
        for (c, spans) in row.iter().enumerate() {
            // (A point more, or rounding could wrap the widest.)
            liked[c] = liked[c].max(cell(ui, i, spans, f32::INFINITY).0.size().x.ceil() + 1.0);
        }
    }
    let wide = columns(&liked, ui.available_width() - 2.0 * PAD.x * n as f32);
    let cells: Vec<Vec<(Arc<Galley>, Links)>> = rows.iter().enumerate().map(|(i, row)| row.iter().zip(&wide).map(|(spans, w)| cell(ui, i, spans, *w)).collect()).collect();
    let high: Vec<f32> = cells.iter().map(|row| row.iter().map(|c| c.0.size().y).fold(20.0, f32::max) + 2.0 * PAD.y).collect();
    let (r, _) = ui.allocate_exact_size(vec2(wide.iter().sum::<f32>() + 2.0 * PAD.x * n as f32, high.iter().sum()), Sense::hover());
    let line = Stroke::new(1.0_f32, theme.border);
    let head = Rect::from_min_size(r.min, vec2(r.width(), high[0]));
    ui.painter().rect_filled(head, egui::Rounding { nw: 9.0, ne: 9.0, sw: 0.0, se: 0.0 }, theme.header);
    let (mut out, mut y) = (None, r.min.y);
    for (i, row) in cells.into_iter().enumerate() {
        if i > 0 {
            ui.painter().hline(r.x_range(), y, line);
        }
        let mut x = r.min.x;
        for (c, (g, links)) in row.into_iter().enumerate() {
            let free = wide[c] - g.size().x;
            let shift = match align.get(c) {
                Some(Alignment::Right) => free,
                Some(Alignment::Center) => free / 2.0,
                _ => 0.0,
            };
            let at = pos2(x + PAD.x + shift, y + PAD.y);
            let resp = ui.interact(Rect::from_min_size(at, g.size()), ui.id().with(("cell", i, c)), CLICK_DRAG);
            out = lay(ui, theme, at, g, resp, &links).or(out);
            x += wide[c] + 2.0 * PAD.x;
        }
        y += high[i];
    }
    ui.painter().rect_stroke(r, 9.0, line);
    out
}

/// Code in a card of its own, which scrolls sideways when a line is long.
fn code(ui: &mut egui::Ui, theme: &Theme, lang: &str, text: &str) {
    let font = FontId::monospace(12.5);
    let row = ui.fonts(|f| f.row_height(&font));
    let pad = vec2(14.0, 11.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), row * text.split('\n').count() as f32 + 2.0 * pad.y), Sense::hover());
    if !ui.is_rect_visible(r) {
        return;
    }
    let ext = match lang {
        "rust" => "rs",
        "python" => "py",
        "javascript" | "typescript" => "js",
        "shell" | "console" => "sh",
        l => l,
    };
    let kind = Lang::from_path(Path::new(&format!("a.{ext}")));
    let mut job = LayoutJob::default();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            job.append("\n", 0.0, TextFormat { font_id: font.clone(), ..Default::default() });
        }
        let l = syntax::layout_line(line, kind, font.clone(), theme);
        for s in &l.sections {
            job.append(&l.text[s.byte_range.clone()], s.leading_space, s.format.clone());
        }
    }
    let g = ui.fonts(|f| f.layout_job(job));
    ui.painter().rect(r, 9.0, theme.bar, Stroke::new(1.0_f32, theme.border));
    let inner = Rect::from_min_max(r.min + pad, r.max - vec2(pad.x, 1.0));
    let mut card = ui.new_child(UiBuilder::new().max_rect(inner).id_salt("code"));
    egui::ScrollArea::horizontal().id_salt("code").auto_shrink(false).show(&mut card, |ui| {
        let (at, resp) = ui.allocate_exact_size(g.size(), CLICK_DRAG);
        lay(ui, theme, at.min, g, resp, &[]);
    });
    if ui.rect_contains_pointer(r) {
        let b = Rect::from_min_size(pos2(r.max.x - 30.0, r.min.y + 5.0), vec2(24.0, 24.0));
        ui.painter().rect_filled(b, 6.0, theme.elevated);
        let mut corner = ui.new_child(UiBuilder::new().max_rect(b).id_salt("copy"));
        if tool(&mut corner, theme, Pic::Copy, "Copy", (true, false)).clicked() {
            ui.ctx().copy_text(text.to_string());
        }
    }
}

/// What a mermaid source draws, in words.
fn diagram_kind(text: &str) -> &'static str {
    match text.split_whitespace().next().unwrap_or("").split('-').next().unwrap_or("") {
        "graph" | "flowchart" => "Flowchart",
        "sequenceDiagram" => "Sequence diagram",
        "classDiagram" => "Class diagram",
        "stateDiagram" => "State diagram",
        "erDiagram" => "Entity diagram",
        "gantt" => "Gantt chart",
        "pie" => "Pie chart",
        "mindmap" => "Mind map",
        "timeline" => "Timeline",
        _ => "Diagram",
    }
}

/// A diagram, which S-term doesn't draw: a card that says what it is, with the way to the program that does (`opens_in`; with
/// none, that S-docs would) and its source, folded. True when that program was asked for.
fn diagram(ui: &mut egui::Ui, theme: &Theme, text: &str, opens_in: Option<&str>) -> bool {
    let id = ui.id().with("source");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let r = card(ui, theme, 52.0);
    let mut side = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(12.0, 12.0))).id_salt("side").layout(egui::Layout::right_to_left(egui::Align::Center)));
    side.spacing_mut().item_spacing.x = 8.0;
    let there = opens_in.is_some_and(|n| button(&mut side, theme, &format!("See it in {n}"), "Opens this file there, where it is drawn", Tone::Plain, true));
    if button(&mut side, theme, if open { "Hide source" } else { "Source" }, "What the diagram is written in", Tone::Plain, true) {
        open ^= true;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    let title = format!("{}, {}", diagram_kind(text), crate::words::count(text.lines().count(), "line"));
    label(ui, theme, r.with_max_x(side.min_rect().min.x - 8.0), Icon::Puzzle, &title, if opens_in.is_some() { "" } else { "S-docs would draw it" });
    if open {
        ui.add_space(6.0);
        code(ui, theme, "", text);
    }
    there
}

fn no_picture(ui: &mut egui::Ui, theme: &Theme, name: &str, why: &str) {
    let r = card(ui, theme, 40.0);
    label(ui, theme, r.shrink2(vec2(8.0, 0.0)).with_min_x(r.min.x), Icon::Image, name, why);
}

/// The ground of a card as wide as there is room.
fn card(ui: &mut egui::Ui, theme: &Theme, h: f32) -> Rect {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    ui.painter().rect(r, 9.0, theme.header.gamma_multiply(0.6), Stroke::new(1.0_f32, theme.border));
    r
}

/// An icon, what it is, and a quieter word on it, in `r`.
fn label(ui: &egui::Ui, theme: &Theme, r: Rect, icon: Icon, title: &str, detail: &str) {
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    icons::draw(&p, icon, icons::center_rect(pos2(r.min.x + 22.0, r.center().y), 15.0), theme.ink.secondary);
    let t = p.text(pos2(r.min.x + 40.0, r.center().y), Align2::LEFT_CENTER, title, semibold(13.0), theme.ink.primary);
    p.text(pos2(t.max.x + 10.0, r.center().y), Align2::LEFT_CENTER, detail, regular(12.5), theme.ink.secondary);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diagram_is_named_as_one_would_say_it() {
        assert_eq!(["flowchart LR\n A-->B", "graph TD", "sequenceDiagram", "stateDiagram-v2", "whatever"].map(diagram_kind), ["Flowchart", "Flowchart", "Sequence diagram", "State diagram", "Diagram"]);
    }

    fn said(spans: &[Span]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    /// Each block in a word or two: its depth, its mark and what it is.
    fn told(md: &str, dir: &Path) -> Vec<String> {
        blocks(md, dir).iter().map(|b| {
            let mark = match b.mark {
                None => "",
                Some(Mark::Dot) => "* ",
                Some(Mark::Number(n)) => ["", "1. ", "2. ", "3. "][n as usize],
                Some(Mark::Task(true)) => "[x] ",
                Some(Mark::Task(false)) => "[ ] ",
            };
            let what = match &b.what {
                What::Heading(n, s) => format!("h{n} {}", said(s)),
                What::Words(s) => said(s),
                What::Table(_, rows) => format!("table {}", rows.iter().map(|r| r.iter().map(|c| said(c)).collect::<Vec<_>>().join(",")).collect::<Vec<_>>().join(";")),
                What::Code(l, t) => format!("code {l}: {t}"),
                What::Diagram(t) => format!("diagram {t}"),
                What::NoPicture(n, why) => format!("{n}: {why}"),
                What::Rule => "rule".into(),
                What::Rest(m) => format!("rest {}", m.trim()),
            };
            format!("{}{mark}{what}", "  ".repeat(b.depth))
        }).collect()
    }

    #[test]
    fn a_file_is_cut_into_its_blocks() {
        let md = "# Tesi\n\nNotas *y* código.\n\n```mermaid\ngraph LR\n A --> B\n```\n\n| a | b |\n|---|--:|\n| 1 | `2` |\n\n---\n\n```rust\nfn main() {}\n```\n\n> quoted\n> more\n";
        assert_eq!(told(md, Path::new("/")), ["h1 Tesi", "Notas y código.", "diagram graph LR\n A --> B", "table a,b;1,2", "rule", "code rust: fn main() {}", "rest > quoted\n> more"]);
    }

    #[test]
    fn lists_say_how_deep_and_what_is_done() {
        let md = "- [x] baseline\n- [ ] perché **così** lento?\n  - inner\n\n1. one\n\n   ```sh\n   ls\n   ```\n2. two\n";
        assert_eq!(told(md, Path::new("/")), ["  [x] baseline", "  [ ] perché così lento?", "    * inner", "  1. one", "  code sh: ls", "  2. two"]);
        // (A loose list, and an item with nothing in it.)
        assert_eq!(told("- [x] a\n\n- [ ] b\n", Path::new("/")), ["  [x] a", "  [ ] b"]);
        assert_eq!(told("- a\n-\n- c\n", Path::new("/")), ["  * a", "  * ", "  * c"]);
    }

    #[test]
    fn a_picture_shows_or_says_why_not() {
        let dir = std::env::temp_dir().join(format!("s-term-formatted-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("my plot.png"), b"").unwrap();
        std::fs::write(dir.join("logo.svg"), b"").unwrap();
        let file = format!("file://{}", dir.join("my plot.png").display());
        assert_eq!(told("![A plot](my%20plot.png)", &dir), [format!("rest ![A plot](<{file}>)")]);
        assert_eq!(told("Before ![x](img/gone.png) after", &dir), ["Before ", "gone.png: not found", "after"]);
        assert_eq!(told("![](logo.svg)", &dir), ["logo.svg: can't be shown here"]);
        // One on the web is a link to it: nothing is fetched. In a badge's link, to where the badge goes.
        let web = blocks("[![Build](https://a.b/badge.svg)](https://a.b/ci)", &dir);
        assert_eq!(web[0].what, What::Words(vec![Span { text: "Build".into(), link: Some("https://a.b/ci".into()), ..Default::default() }]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_piece_for_the_other_renderer_stands_by_itself() {
        assert_eq!(told("- a\n\n  > see [this][x]\n  > too\n\n[x]: https://a.b\n", Path::new("/")), ["  * a", "  rest > see [this][x]\n> too\n\n[x]: https://a.b"]);
    }

    #[test]
    fn wide_columns_share_what_the_narrow_ones_leave() {
        assert_eq!(columns(&[40.0, 60.0], 200.0), [40.0, 60.0]);
        assert_eq!(columns(&[900.0, 40.0, 500.0], 640.0), [300.0, 40.0, 300.0]);
        assert_eq!(columns(&[900.0, 900.0], 50.0), [72.0, 72.0]);
    }

    /// Nothing of a table sticks out of its frame, and all of it is drawn.
    #[test]
    fn a_table_stays_in_its_frame() {
        let ctx = egui::Context::default();
        let mut fonts = s_style::fonts::definitions();
        s_style::fonts::add_weights(&mut fonts);
        ctx.set_fonts(fonts);
        let all = blocks("| Modello | BLEU | Ore |\n|---|--:|:-:|\n| base | 27.1 | 12 |\n| sparse | 26.8 | 5 |\n", Path::new("/"));
        let theme = Theme::preset("graphite");
        let mut cache = egui_commonmark::CommonMarkCache::default();
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
            shapes = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(ui, &theme, &mut cache, &all, None);
                });
            }).shapes;
        }
        let words: Vec<(String, Rect)> = shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())), _ => None }).collect();
        // The frame is the last box drawn; the head's fill and the lines are inside it.
        let boxes: Vec<Rect> = shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Rect(r) if r.rect.width() < 700.0 => Some(r.rect), _ => None }).collect();
        let frame = *boxes.last().unwrap();
        assert!(boxes.iter().all(|b| frame.expand(0.5).contains_rect(*b)), "{boxes:?}");
        for w in ["Modello", "27.1", "sparse", "5"] {
            let (_, r) = words.iter().find(|x| x.0 == w).unwrap_or_else(|| panic!("{w} isn't drawn"));
            assert!(frame.contains_rect(*r), "{w} at {r:?}, the frame {frame:?}");
        }
    }
}
