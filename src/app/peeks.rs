//! Peeks: the tab's panes that have no room beside Review or a file, each as a strip under the one that has: who is there, how it
//! goes, and the last lines on its screen as they are printed. They keep their own size (what runs there never notices), and a
//! click makes one the big pane; that one then takes its strip, so the others stay where they are.

use alacritty_terminal::index::{Column, Line};
use egui::{pos2, vec2, Color32, Id, Rect};

use super::look::{self, W};
use super::panes::{corners_of, GAP};
use super::{STerm, CLICK};
use crate::commands::View;
use crate::icons::{self, Icon};
use crate::layout::{Node, Orientation};
use crate::pane::PaneId;
use crate::render;
use crate::status::State;
use crate::theme::{c32, lerp_color};

/// A strip's head, and what is under its lines.
const HEAD: f32 = 28.0;
const FOOT: f32 = 8.0;
/// The lines of each: as many as there is room for, between these.
const LINES_LEAST: usize = 3;
const LINES_MOST: usize = 9;
/// How many strips there are at most, and their part of the height: the rest is the pane one works in.
const MOST: usize = 3;
const PART: f32 = 0.45;

/// How wide `node` has to be for each of its panes to be `one` wide or more, in its own layout.
pub(super) fn need(node: &Node, one: f32) -> f32 {
    match node {
        Node::Leaf(_) => one,
        Node::Split { orient: Orientation::Stacked, a, b, .. } => need(a, one).max(need(b, one)),
        // (A pixel more, for the rounding.)
        Node::Split { orient: Orientation::SideBySide, ratio, a, b } => {
            let r = ratio.clamp(0.01, 0.99);
            ((need(a, one) + 1.0) / r).max((need(b, one) + 1.0) / (1.0 - r)).ceil() + GAP
        }
    }
}

/// How many of `panes` get a strip in `room`, and the lines of each, `line` high. The rest are counted.
pub(super) fn share(room: f32, panes: usize, line: f32) -> (usize, usize) {
    let lines = |n: usize| ((room * PART / n as f32 - HEAD - FOOT - GAP) / line).max(0.0) as usize;
    (1..=panes.min(MOST)).rev().map(|n| (n, lines(n).min(LINES_MOST))).find(|(_, l)| *l >= LINES_LEAST).unwrap_or((0, 0))
}

/// The panes beside `big`, in the order they had: the one that was big (`was`) takes the place of the one that is now.
pub(super) fn settle(slots: &mut Vec<PaneId>, was: Option<PaneId>, big: PaneId, all: &[PaneId]) {
    if let Some(i) = slots.iter().position(|s| *s == big) {
        match was.filter(|w| *w != big && !slots.contains(w)) {
            Some(w) => slots[i] = w,
            None => drop(slots.remove(i)),
        }
    }
    slots.retain(|s| *s != big && all.contains(s));
    for id in all {
        if *id != big && !slots.contains(id) {
            slots.push(*id);
        }
    }
}

/// What is left of `area` for the big pane, and where `n` strips of `lines` lines go under it.
pub(super) fn places(area: Rect, n: usize, lines: usize, line: f32) -> (Rect, Vec<Rect>) {
    let h = HEAD + lines as f32 * line + FOOT;
    let top = area.max.y - n as f32 * (h + GAP);
    let strips = (0..n).map(|i| Rect::from_min_size(pos2(area.min.x, top + GAP + i as f32 * (h + GAP)), vec2(area.width(), h))).collect();
    (Rect::from_min_max(area.min, pos2(area.max.x, top)), strips)
}

impl STerm {
    /// Paints the strips `panes_ui` left room for in `area` (`stage.peeks`), and takes their clicks.
    pub(super) fn peeks_ui(&mut self, ui: &mut egui::Ui, area: Rect) {
        let peeks = self.stage.peeks.clone();
        if peeks.is_empty() {
            return;
        }
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let time = ctx.input(|i| i.time);
        let turn = self.config.animations.then_some(time);
        let more = self.stage.slots.len().saturating_sub(peeks.len());
        let (look, cell) = (self.look.clone(), self.cell);
        let theme = &self.theme;
        let bg = c32(theme.bg);
        let (mut go, mut all, mut turning) = (None, false, false);
        let here = self.tab().map(|t| t.focus).and_then(|f| self.idents.by_pane.get(&f)).and_then(|w| w.where_());
        for (i, &(id, r)) in peeks.iter().enumerate() {
            let Some(pane) = self.panes.get_mut(&id) else { continue };
            let resp = ui.interact(r, Id::new(("s-term-peek", id)), CLICK);
            let hot = ctx.animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
            if resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let p = ui.painter().clone();
            let corners = corners_of(r, area);
            p.rect_filled(r, corners, bg);
            // ---- who, and how it goes
            let who = self.idents.by_pane.get(&id);
            let state = who.and_then(|w| w.state);
            let head = Rect::from_min_size(r.min, vec2(r.width(), HEAD));
            p.rect_filled(head, egui::Rounding { sw: 0.0, se: 0.0, ..corners }, lerp_color(lerp_color(bg, look.raised, 0.5), look.raised2, hot));
            if state == Some(State::Blocked) {
                p.rect_filled(Rect::from_min_max(pos2(r.min.x, head.max.y - 2.0), head.max), 0.0, look.warn);
            }
            let y = head.center().y;
            let agent = who.and_then(|w| w.tool.zip(w.hue));
            match agent {
                Some((tool, hue)) => look::tile(&p, &look, tool, hue, matches!(state, None | Some(State::Idle)), pos2(r.min.x + 22.0, y), 18.0),
                None => icons::draw(&p, Icon::Terminal, icons::center_rect(pos2(r.min.x + 22.0, y), 15.0), look.ink3),
            }
            let mut right = r.max.x - 12.0;
            if more > 0 && i + 1 == peeks.len() {
                let (wr, clicked) = super::blocks::word(ui, &look, pos2(right, y), &format!("+{more}"), "Show all of the tab's panes", Id::new("s-term-peeks-more"));
                all |= clicked;
                right = wr.min.x - 10.0;
            }
            let said = match state {
                Some(State::Blocked) => Some(("Waits for you", look.warn)),
                Some(State::Working) => Some(("Working", look.ink3)),
                Some(State::Done) => Some(("Done", look.good)),
                Some(State::Error) => Some(("Failed", look.ink2)),
                _ => None,
            };
            if let Some((words, ink)) = said {
                let hue = agent.map_or(theme.accent, |a| a.1);
                look::state_mark(&p, &look, pos2(right - 8.0, y), state, hue, turn);
                turning |= state == Some(State::Working) && turn.is_some();
                right -= 22.0;
                if r.width() >= 360.0 {
                    right = p.text(pos2(right, y), egui::Align2::RIGHT_CENTER, words, look::ui(12.0, W::Regular), ink).min.x - 10.0;
                }
            } else if let Some(a) = &pane.attention {
                p.circle_filled(pos2(right - 4.0, y), 4.0, super::chrome::attention_color(a, theme));
                right -= 18.0;
            }
            let name = who.map_or("shell", |w| w.name.as_str());
            let end = look::text_cut(&p, pos2(r.min.x + 40.0, y), name, look::ui(13.0, W::Medium), lerp_color(look.ink2, look.ink1, hot), right - r.min.x - 40.0).max.x + 9.0;
            // (Where it works, when that is another place than the head says.)
            if let Some(place) = who.and_then(|w| w.where_()).filter(|p| Some(p) != here.as_ref() && right - end > 28.0) {
                look::place_cut(&p, pos2(end, y), &place, look::ui(12.5, W::Regular), look.ink3, right - end);
            }
            // ---- the last lines on its screen, in its own size
            let body = Rect::from_min_max(pos2(r.min.x + 12.0, head.max.y + 2.0), pos2(r.max.x - 12.0, r.max.y - FOOT + 2.0));
            let newest = pane.status.log().last();
            let term = pane.term.lock();
            pane.marks.read(&term, pane.output, newest, false);
            let view = View::of(&term, pane.marks.folds());
            let cols = pane.size.cols;
            let written = {
                let grid = term.grid();
                let blank = |l: i32| (0..cols.min(alacritty_terminal::grid::Dimensions::columns(grid))).all(|c| matches!(grid[Line(l)][Column(c)].c, ' ' | '\t'));
                view.rows.iter().rposition(|l| !blank(*l)).map_or(1, |i| i + 1)
            };
            let top = (body.max.y - written as f32 * cell.y).min(body.min.y);
            let clip = p.with_clip_rect(body.intersect(ui.clip_rect()));
            let frame = render::Frame {
                painter: &clip,
                origin: pos2((body.min.x * ppp).round() / ppp, (top * ppp).round() / ppp),
                view: &view,
                theme,
                cell,
                focused: false,
                faux_bold: self.faux_bold,
                ligatures: self.config.ligatures,
                cursor_k: 1.0,
                cursor_tail_k: 1.0,
                cursor_shape: None,
                time,
                blink: false,
                search: None,
                link: None,
                pictures: pane.status.pictures(),
            };
            render::paint_terminal(&frame, &term, &mut self.glyphs, &mut pane.cursor_anim);
            drop(term);
            // What is wider than the strip fades out at its right.
            if cols as f32 * cell.x > body.width() + 1.0 {
                let x = body.max.x - 32.0;
                let mut m = egui::Mesh::default();
                for (x, c) in [(x, Color32::TRANSPARENT), (body.max.x, bg)] {
                    m.colored_vertex(pos2(x, body.min.y), c);
                    m.colored_vertex(pos2(x, body.max.y), c);
                }
                m.add_triangle(0, 1, 2);
                m.add_triangle(1, 2, 3);
                p.add(egui::Shape::mesh(m));
            }
            if resp.clicked() {
                go = Some(id);
            }
        }
        if turning {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        // (What is dropped on a strip goes to its pane.)
        self.rects.extend(peeks);
        if all {
            self.sidebar.undock();
        } else if let Some(id) = go {
            self.focus_pane(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(orient: Orientation, ratio: f32, a: Node, b: Node) -> Node {
        Node::Split { orient, ratio, a: Box::new(a), b: Box::new(b) }
    }

    /// What `need` says is enough is enough: every pane is as wide as asked in its own layout, and not in much less.
    #[test]
    fn the_layout_shows_whole_when_each_pane_has_its_columns() {
        use Orientation::*;
        let node = || split(SideBySide, 0.35, Node::Leaf(1), split(Stacked, 0.5, Node::Leaf(2), split(SideBySide, 0.6, Node::Leaf(3), Node::Leaf(4))));
        let narrowest = |w: f32| {
            let mut out = Vec::new();
            node().layout(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, 900.0)), GAP, &mut out, &mut Vec::new(), &mut Vec::new());
            out.iter().map(|(_, r)| r.width()).fold(f32::INFINITY, f32::min)
        };
        for one in [585.0, 640.0, 711.5] {
            let w = need(&node(), one);
            assert!(narrowest(w) >= one, "{} in {w}", narrowest(w));
            assert!(narrowest(w - 12.0) < one);
        }
        assert_eq!(need(&split(Stacked, 0.5, Node::Leaf(1), Node::Leaf(2)), 600.0), 600.0);
    }

    #[test]
    fn the_strips_leave_the_pane_most_of_the_height() {
        for room in [200.0, 500.0, 700.0, 1100.0, 2000.0_f32] {
            for panes in 1..7 {
                let (n, lines) = share(room, panes, 18.0);
                let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(700.0, room));
                let (big, strips) = places(area, n, lines, 18.0);
                assert!(n <= MOST.min(panes) && strips.len() == n && big.height() >= room * (1.0 - PART) - 0.01);
                assert!(n == 0 || (LINES_LEAST..=LINES_MOST).contains(&lines));
                assert!(strips.last().is_none_or(|s| (s.max.y - area.max.y).abs() < 0.01));
            }
        }
        assert_eq!(share(1100.0, 2, 18.0), (2, 9));
        assert_eq!(share(300.0, 2, 18.0), (1, 5), "one, and the other is counted");
        assert_eq!(share(200.0, 2, 18.0), (0, 0));
    }

    /// Going to a strip swaps it with the big pane: the others stay where they are.
    #[test]
    fn the_strips_keep_their_places() {
        let all = [1, 2, 3, 4];
        let mut slots = vec![];
        settle(&mut slots, None, 1, &all);
        assert_eq!(slots, [2, 3, 4]);
        settle(&mut slots, Some(1), 3, &all);
        assert_eq!(slots, [2, 1, 4]);
        settle(&mut slots, Some(3), 3, &all);
        assert_eq!(slots, [2, 1, 4]);
        // One closed, and one is new.
        settle(&mut slots, Some(3), 3, &[1, 3, 4, 9]);
        assert_eq!(slots, [1, 4, 9]);
        // Another tab.
        settle(&mut slots, Some(3), 21, &[20, 21]);
        assert_eq!(slots, [20]);
    }
}
