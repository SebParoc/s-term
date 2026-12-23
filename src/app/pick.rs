//! Picking text off the screen by the keyboard, as Kitty's hints and WezTerm's Quick Select do: `Ctrl+Shift+Space` puts a letter on
//! every path, address, hash and the like in the focused pane (`links::picks` finds them), and the letter copies it. With
//! Shift it opens it, and with Alt it types it at the prompt. Any other key, a click or another pane ends it.
//!
//! While it is on, the pane goes on living: what it prints is looked through as it comes, and a text keeps its letter wherever
//! it moves, so the letter that was read is the one that counts.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use egui::{pos2, vec2, FontFamily, FontId, Id, Key, Pos2, Rect, Stroke};

use super::look::{self, W};
use super::STerm;
use crate::commands::View;
use crate::links::{self, Known, LinkTarget, Opens, Pick};
use crate::pane::PaneId;
use crate::sidebar::UiAction;

/// The letters, the easiest to reach first: the home row, then those beside it.
const LETTERS: &str = "fjdkslaghrueiwoqptyvmcnbxz";
/// How dark the rest of the pane gets, and how long it takes.
const DIM: f32 = 150.0;
const FADE: f32 = 0.1;

/// While letters are on a pane.
pub(super) struct Picking {
    pane: PaneId,
    since: Instant,
    picks: Vec<Pick>,
    /// Every letter that could be given, the easiest first, and those that are: a text that is gone keeps its own, so that no
    /// letter ever comes to mean something else.
    pool: Vec<String>,
    given: HashMap<String, String>,
    /// The first letter of a label of two.
    typed: String,
    /// What was looked through: how often the pane had printed, its rows and columns. And what each line of it had.
    read: (u64, View, usize),
    known: Known,
    /// When it was last looked through, and how long that took: a pane in full flood isn't at every frame.
    read_at: (Instant, Duration),
}

/// `n` labels or more, none the beginning of another: a letter each while they last, then the letters hardest to reach begin
/// labels of two.
fn labels(n: usize) -> Vec<String> {
    let letters: Vec<char> = LETTERS.chars().collect();
    let all = letters.len();
    let pairs = n.saturating_sub(all).div_ceil(all - 1).min(all);
    let (alone, first) = letters.split_at(all - pairs);
    alone.iter().map(|c| c.to_string()).chain(first.iter().rev().flat_map(|a| letters.iter().map(move |b| format!("{a}{b}")))).collect()
}

/// What a key does to the letters typed so far, with these labels on the screen.
#[derive(Debug, PartialEq)]
enum Typed {
    /// This label, whole.
    Label(String),
    /// The beginning of one, or none again.
    Part(String),
    Leave,
}

fn typed<'a>(so_far: &str, key: Key, labels: impl Iterator<Item = &'a String> + Clone) -> Typed {
    if key == Key::Backspace && !so_far.is_empty() {
        return Typed::Part(String::new());
    }
    let name = key.name();
    if name.len() != 1 || !name.as_bytes()[0].is_ascii_alphabetic() {
        return Typed::Leave;
    }
    let now = format!("{so_far}{}", name.to_ascii_lowercase());
    match labels.clone().any(|l| *l == now) {
        true => Typed::Label(now),
        false if labels.clone().any(|l| l.starts_with(&now)) => Typed::Part(now),
        false => Typed::Leave,
    }
}

impl Picking {
    fn label(&self, p: &Pick) -> Option<&String> {
        self.given.get(&p.text)
    }

    /// Takes in what is on the screen now, and gives each new text a label: the lowest gets the easiest that is left.
    fn take(&mut self, picks: Vec<Pick>) {
        let mut free = self.pool.iter().filter(|l| !self.given.values().any(|g| g == *l)).cloned().collect::<Vec<_>>().into_iter();
        for p in &picks {
            if !self.given.contains_key(&p.text) {
                let Some(l) = free.next() else { break };
                self.given.insert(p.text.clone(), l);
            }
        }
        self.picks = picks;
    }
}

impl STerm {
    /// Puts letters on what can be picked in the focused pane, or takes them away.
    pub(super) fn pick_text(&mut self) {
        if self.picking.take().is_some() {
            return;
        }
        if self.unseen() {
            return self.say_unseen();
        }
        let Some(id) = self.tab().map(|t| t.focus) else { return };
        let mut known = Known::new();
        let began = Instant::now();
        let Some((read, picks)) = self.look_through(id, None, &mut known) else { return };
        if picks.is_empty() {
            self.zoom_hud = Some(("No path, link or hash on this screen".into(), Instant::now()));
            return;
        }
        let mut on = Picking { pane: id, since: began, picks: vec![], pool: labels(picks.len()), given: HashMap::new(), typed: String::new(), read, known, read_at: (Instant::now(), began.elapsed()) };
        on.take(picks);
        self.picking = Some(on);
    }

    /// What can be picked in the rows pane `id` shows. None when they are the ones of `before`.
    fn look_through(&self, id: PaneId, before: Option<&(u64, View, usize)>, known: &mut Known) -> Option<((u64, View, usize), Vec<Pick>)> {
        let pane = self.panes.get(&id)?;
        let (read, shown) = {
            let term = pane.term.lock();
            let read = (pane.output, View::of(&term, pane.marks.folds()), term.grid().columns());
            if before == Some(&read) {
                return None;
            }
            let shown = links::shown(&term, &read.1.rows);
            (read, shown)
        };
        // (Files are looked for on the disk: not with the terminal locked.)
        Some((read, links::picks(&shown, pane.cwd().as_deref(), known)))
    }

    /// The keys while the letters are there: all of them are theirs.
    pub(super) fn pick_keys(&mut self, ctx: &egui::Context, events: &[egui::Event]) {
        for ev in events {
            let Some(on) = &mut self.picking else { return };
            let next = match ev {
                // (The shortcut that brought the letters, still held.)
                egui::Event::Key { repeat: true, .. } => continue,
                egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                    let labels = on.picks.iter().filter_map(|p| on.given.get(&p.text));
                    let latin = |k: &Key| k.name().len() == 1 && k.name().as_bytes()[0].is_ascii_alphabetic();
                    // (On a keyboard with other letters, the key where the label's is.)
                    let key = physical_key.filter(|p| !latin(key) && latin(p)).unwrap_or(*key);
                    if modifiers.ctrl || modifiers.command { (Typed::Leave, *modifiers) } else { (typed(&on.typed, key, labels), *modifiers) }
                }
                // Ctrl+C and the like.
                egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) => (Typed::Leave, egui::Modifiers::NONE),
                _ => continue,
            };
            match next {
                (Typed::Part(t), _) => on.typed = t,
                (Typed::Leave, _) => self.picking = None,
                (Typed::Label(l), mods) => {
                    let pick = on.picks.iter().find(|p| on.label(p) == Some(&l)).cloned();
                    self.picking = None;
                    if let Some(p) = pick {
                        self.picked(ctx, p, mods);
                    }
                }
            }
        }
    }

    /// Copies what was picked, or opens it (Shift), or types it where the keyboard is (Alt).
    fn picked(&mut self, ctx: &egui::Context, p: Pick, mods: egui::Modifiers) {
        let short = super::panes::short(&p.text, 70);
        if mods.alt {
            // A name with blanks in it is one word to a shell only in quotes; an agent wants it as it is.
            let file = matches!(p.opens, Some(Opens::Link(LinkTarget::File { .. } | LinkTarget::Dir(_))));
            let shell = self.focused().is_some_and(|p| p.status.log().waiting().is_some());
            let text = if file && shell && p.text.contains(' ') && !p.text.contains('\\') { crate::sidebar::quote(&p.text) } else { p.text };
            return self.paste(&format!("{text} "));
        }
        if mods.shift {
            match p.opens {
                Some(Opens::Link(LinkTarget::Url(url))) => return self.run_sidebar_actions(ctx, vec![UiAction::OpenUrl(url)]),
                Some(Opens::Link(LinkTarget::File { path, line, .. })) => return self.sidebar.open_preview_at(path, line),
                Some(Opens::Link(LinkTarget::Dir(path))) => return self.sidebar.reveal(&path),
                Some(Opens::Commit) if self.focused_cwd().is_some_and(|d| crate::git::git(&d, &["cat-file", "-t", &p.text]).is_some_and(|t| t.starts_with(b"commit"))) => {
                    // (It is one of this pane's project.)
                    self.sidebar.back_to(self.focused_cwd());
                    return self.sidebar.show_commit(&p.text);
                }
                _ => {}
            }
        }
        ctx.output_mut(|o| o.copied_text = p.text);
        self.zoom_hud = Some((if mods.shift { format!("Copied {short}  ·  nothing opens it") } else { format!("Copied {short}") }, Instant::now()));
    }

    /// The letters, over the pane: the rest of it goes dark, each text keeps its light, and its letter hangs before it.
    pub(super) fn pick_ui(&mut self, ctx: &egui::Context) {
        let Some(mut on) = self.picking.take() else { return };
        // A click, a dialog, or another pane: it was about what was there.
        let gone = self.modal_open() || self.tab().map(|t| t.focus) != Some(on.pane) || !self.rects.iter().any(|r| r.0 == on.pane);
        if gone || ctx.input(|i| i.pointer.any_pressed()) {
            return;
        }
        let Some((body, origin)) = self.text_place(on.pane, ctx.pixels_per_point()) else { return };
        if on.read_at.0.elapsed() >= on.read_at.1 * 4 {
            let began = Instant::now();
            if let Some((read, picks)) = self.look_through(on.pane, Some(&on.read), &mut on.known) {
                on.read = read;
                on.take(picks);
                on.read_at = (Instant::now(), began.elapsed());
            }
        } else {
            ctx.request_repaint_after(on.read_at.1 * 4);
        }
        let t = if self.config.animations { (on.since.elapsed().as_secs_f32() / FADE).min(1.0) } else { 1.0 };
        if t < 1.0 {
            ctx.request_repaint();
        }
        let (look, cell) = (&self.look, self.cell);
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, Id::new("s-term-pick"))).with_clip_rect(body);
        let rows = on.read.1.rows.len();

        // Where each stands: its parts of rows, and its label where it begins.
        let mut parts: Vec<Vec<(f32, f32)>> = vec![Vec::new(); rows];
        let mut chips: Vec<(Pos2, f32, &str)> = Vec::new();
        let term = self.panes.get(&on.pane).map(|p| p.term.lock());
        // How many cells before a text are blank.
        let blanks = |line: i32, from: usize| {
            let Some(grid) = term.as_ref().map(|t| t.grid()) else { return 0 };
            if line < -(grid.history_size() as i32) || line >= grid.screen_lines() as i32 || from > grid.columns() {
                return 0;
            }
            (0..from).rev().take(3).take_while(|c| grid[Line(line)][Column(*c)].c == ' ').count()
        };
        for pick in &on.picks {
            let Some(rest) = on.label(pick).and_then(|l| l.strip_prefix(on.typed.as_str())) else { continue };
            for place in &pick.places {
                let mut first = true;
                for &(line, from, to) in place {
                    let Some(row) = on.read.1.row_of(line) else { continue };
                    let (x0, x1) = (origin.x + from as f32 * cell.x, origin.x + to as f32 * cell.x);
                    parts[row].push((x0, x1));
                    if std::mem::take(&mut first) {
                        // (At the pane's edge there is its margin.)
                        let free = blanks(line, from);
                        chips.push((pos2(x0, origin.y + row as f32 * cell.y), if free == from { x0 - body.min.x } else { free as f32 * cell.x }, rest));
                    }
                }
            }
        }
        drop(term);
        // The rest goes dark, in one piece (a mesh has no soft edges to show between its parts).
        let shade = look.shade((DIM * t) as u8);
        let mut dark = egui::Mesh::default();
        let mut band = |x0: f32, y0: f32, x1: f32, y1: f32| {
            if x1 > x0 && y1 > y0 {
                dark.add_colored_rect(Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)), shade);
            }
        };
        let end = (origin.y + rows as f32 * cell.y).min(body.max.y);
        band(body.min.x, body.min.y, body.max.x, origin.y);
        band(body.min.x, end, body.max.x, body.max.y);
        for (row, parts) in parts.iter_mut().enumerate() {
            parts.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (y0, y1) = (origin.y + row as f32 * cell.y, (origin.y + (row + 1) as f32 * cell.y).min(end));
            let mut x = body.min.x;
            for &(x0, x1) in parts.iter() {
                band(x, y0, x0, y1);
                x = x.max(x1);
            }
            band(x, y0, body.max.x, y1);
        }
        p.add(dark);
        for (row, parts) in parts.iter().enumerate() {
            let y1 = origin.y + (row + 1) as f32 * cell.y;
            for &(x0, x1) in parts {
                p.rect_filled(Rect::from_min_max(pos2(x0, y1 - cell.y), pos2(x1, y1)), 2.0, look.accent.gamma_multiply(0.10 * t));
                p.rect_filled(Rect::from_min_max(pos2(x0, y1 - 1.5), pos2(x1, y1)), 0.0, look.accent.gamma_multiply(0.8 * t));
            }
        }
        // Each label hangs in the blank before its text, as narrow as that makes it; with no room there it lies on the beginning of
        // its own text, never on something else.
        let font = FontId::new((self.config.font_size * 0.88).clamp(10.0, 18.0), FontFamily::Name(crate::fonts::MONO_BOLD.into()));
        for (at, room, label) in chips {
            let g = p.layout_no_wrap(label.to_string(), font.clone(), look.on_accent);
            let least = g.size().x;
            let size = vec2(if room >= least { (least + 6.0).min(room) } else { least + 4.0 }, cell.y.min(g.size().y + 2.0));
            let r = Rect::from_min_size(pos2(if room >= least { at.x - 0.5 - size.x } else { at.x }, at.y + (cell.y - size.y) / 2.0), size);
            p.rect(r.expand(0.5), 4.0, look.accent, Stroke::new(1.0_f32, crate::theme::c32(self.theme.bg)));
            p.galley(r.center() - g.size() / 2.0, g, look.on_accent);
        }
        // What the keys do, where nothing can be picked: at the bottom, or else at the top.
        let mut job = egui::text::LayoutJob::default();
        for (i, (key, what)) in [("Letter", "copies"), ("Shift", "opens"), ("Alt", "types it here"), ("Esc", "")].into_iter().enumerate() {
            let mut add = |s: &str, lead: f32, w: W, color| job.append(s, lead, egui::TextFormat { font_id: look::ui(12.5, w), color, ..Default::default() });
            add(key, if i == 0 { 0.0 } else { 18.0 }, W::SemiBold, look.ink1);
            if !what.is_empty() {
                add(what, 5.0, W::Regular, look.ink2);
            }
        }
        let g = p.layout_job(job);
        let size = g.size() + vec2(28.0, 14.0);
        if body.width() > size.x + 24.0 && body.height() > size.y * 4.0 {
            let low = parts.iter().rposition(|p| !p.is_empty()).map_or(0.0, |r| origin.y + (r + 1) as f32 * cell.y);
            let y = if low + 8.0 < body.max.y - 12.0 - size.y { body.max.y - 12.0 - size.y } else { body.min.y + 10.0 };
            let r = Rect::from_min_size(pos2(body.center().x - size.x / 2.0, y), size);
            crate::glass::float(&p, r, size.y / 2.0, self.theme.elevated, &self.theme);
            p.galley(r.center() - g.size() / 2.0, g, look.ink2);
        }
        self.picking = Some(on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_short_and_never_begin_one_another() {
        assert_eq!(labels(3)[..4], ["f", "j", "d", "k"]);
        for n in [1, 26, 27, 60, 200, 676] {
            let l = labels(n);
            assert!(l.len() >= n, "{n}: {}", l.len());
            assert_eq!(l.iter().collect::<std::collections::HashSet<_>>().len(), l.len());
            assert!(l.iter().all(|a| l.iter().all(|b| a == b || !b.starts_with(a.as_str()))), "{n}");
        }
        assert_eq!((labels(26).iter().all(|l| l.len() == 1), labels(27)[24].as_str(), labels(27)[25].as_str()), (true, "x", "zf"));
    }

    #[test]
    fn a_label_is_typed_letter_by_letter() {
        let l: Vec<String> = ["f", "zf", "zj"].map(String::from).to_vec();
        assert_eq!(typed("", Key::F, l.iter()), Typed::Label("f".into()));
        assert_eq!(typed("", Key::Z, l.iter()), Typed::Part("z".into()));
        assert_eq!(typed("z", Key::J, l.iter()), Typed::Label("zj".into()));
        assert_eq!(typed("z", Key::Backspace, l.iter()), Typed::Part(String::new()));
        for (so_far, key) in [("", Key::Escape), ("", Key::Q), ("z", Key::Q), ("", Key::Backspace), ("", Key::Num1), ("", Key::Enter)] {
            assert_eq!(typed(so_far, key, l.iter()), Typed::Leave, "{key:?}");
        }
    }

    /// While the pane prints, a text keeps its letter, a new one gets one nobody has, and one that went leaves its to no other.
    #[test]
    fn a_letter_never_comes_to_mean_something_else() {
        let pick = |t: &str| Pick { text: t.into(), opens: None, places: vec![vec![(0, 0, 1)]] };
        let read = (0, View::default(), 80);
        let mut on = Picking { pane: 1, since: Instant::now(), picks: vec![], pool: labels(2), given: HashMap::new(), typed: String::new(), read, known: Known::new(), read_at: (Instant::now(), Duration::ZERO) };
        let given = |on: &Picking| on.picks.iter().map(|p| on.label(p).cloned().unwrap_or_default()).collect::<Vec<_>>();
        on.take(vec![pick("low"), pick("high")]);
        assert_eq!(given(&on), ["f", "j"]);
        on.take(vec![pick("new"), pick("low")]);
        assert_eq!(given(&on), ["d", "f"]);
        on.take(vec![pick("newer"), pick("high")]);
        assert_eq!(given(&on), ["k", "j"]);
    }
}
