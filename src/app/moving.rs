//! Moving panes. One is dragged by its header onto another: near a side it takes that half of the other's place, in the middle
//! the two change places, and what letting go would do shows while it is dragged. `Alt+Shift+arrows` do it from the keyboard, and
//! a pane can go to a tab of its own or to another tab. Only the split tree changes (`layout::Node`): what runs is never touched.

use egui::{pos2, vec2, CursorIcon, Id, Key, Pos2, Rect, Stroke};

use super::look::{self, W};
use super::{STerm, Tab};
use crate::icons::{self, Icon};
use crate::input::Dir;
use crate::layout::{Edge, Node, Zone};
use crate::pane::PaneId;
use crate::theme::lerp_rect;

/// How fast the drop zone goes from one place to the next.
const SPEED: f32 = 24.0;

/// A pane being dragged by its header.
pub(super) struct Moving {
    id: PaneId,
    /// Where the drop zone is painted, on its way to where it belongs.
    zone: Option<Rect>,
    /// Screenshot mode: as if the pointer were there on the next pane.
    demo: Option<Zone>,
}

impl STerm {
    /// The pane's header was dragged.
    pub(super) fn begin_moving(&mut self, id: PaneId) {
        self.moving = Some(Moving { id, zone: None, demo: None });
    }

    pub(super) fn moving_demo(&mut self, place: &str) {
        let zone = match place {
            "left" => Zone::Beside(Edge::Left),
            "right" => Zone::Beside(Edge::Right),
            "top" => Zone::Beside(Edge::Top),
            "bottom" => Zone::Beside(Edge::Bottom),
            _ => Zone::Swap,
        };
        self.moving = self.tab().map(|t| Moving { id: t.focus, zone: None, demo: Some(zone) });
    }

    /// While a pane is dragged the keyboard waits: Esc leaves the pane where it was, and nothing reaches the shell.
    pub(super) fn moving_keys(&mut self, events: &[egui::Event]) {
        if events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. })) {
            self.moving = None;
        }
    }

    /// What letting go would do, and the pane's name by the pointer; once the button is up, it is done.
    pub(super) fn moving_ui(&mut self, ctx: &egui::Context) {
        let Some(mut m) = self.moving.take() else { return };
        let from = self.rects.iter().find(|r| r.0 == m.id).map(|r| r.1);
        let Some(from) = from.filter(|_| !self.strips() && !self.modal_open()) else { return };
        let own = m.id;
        let others = || self.rects.iter().filter(move |r| r.0 != own).copied();
        let pos = match m.demo {
            Some(z) => others().next().map(|(_, r)| z.rect(r).center()),
            None => ctx.pointer_latest_pos(),
        };
        let to: Option<(PaneId, Rect, Zone)> = pos.and_then(|p| others().find(|(_, r)| r.contains(p)).map(|(id, r)| (id, r, Zone::at(r, p))));
        // Over a row of the roster: to the tab it is in.
        let row = pos.filter(|_| to.is_none()).and_then(|p| self.roster_rows.iter().find(|(ti, r)| *ti != self.active && r.contains(p)).copied());
        if m.demo.is_none() && !ctx.input(|i| i.pointer.primary_down()) {
            if let Some(tab) = row.and_then(|(ti, _)| self.tabs.get(ti)).map(|t| t.id) {
                self.pane_to_tab(m.id, tab);
            }
            if let (Some((target, _, zone)), Some(tab)) = (to, self.tabs.get_mut(self.active)) {
                if tab.root.dock(m.id, target, zone) {
                    tab.focus = m.id;
                }
                ctx.request_repaint();
            }
            return;
        }
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let look = &self.look;
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, Id::new("s-term-moving"))).with_clip_rect(self.central);
        // The pane that goes is dimmed where it was.
        p.rect_filled(from, super::panes::corners_of(from, self.central), look.shade(80));
        let edge = |k: f32| Stroke::new(1.5_f32, look.accent.gamma_multiply(k));
        m.zone = to.map(|(_, r, zone)| {
            let want = zone.rect(r).shrink(4.0);
            let k = if self.config.animations { 1.0 - (-ctx.input(|i| i.stable_dt).min(1.0 / 30.0) * SPEED).exp() } else { 1.0 };
            let at = lerp_rect(m.zone.unwrap_or(want.shrink(8.0)), want, k);
            if (at.min - want.min).length() + (at.max - want.max).length() < 0.5 {
                return want;
            }
            ctx.request_repaint();
            at
        });
        if let Some(at) = m.zone {
            p.rect(at, 8.0, look.accent.gamma_multiply(0.18), edge(1.0));
        }
        if let Some((_, _, Zone::Swap)) = to {
            p.rect_stroke(from.shrink(4.0), 8.0, edge(0.6));
        }
        if let Some((_, r)) = row {
            ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, Id::new("s-term-moving-row"))).rect(r, 8.0, look.accent.gamma_multiply(0.18), edge(1.0));
        }
        // Its name goes with the pointer, and says what letting go does.
        if let Some(at) = pos {
            let name = |id: PaneId| self.idents.by_pane.get(&id).map_or("shell", |w| w.name.as_str());
            let says = match to {
                Some((t, _, Zone::Swap)) => format!("change places with {}", super::panes::short(name(t), 28)),
                Some((t, _, Zone::Beside(e))) => {
                    let side = match e {
                        Edge::Left => "left of",
                        Edge::Right => "right of",
                        Edge::Top => "above",
                        Edge::Bottom => "below",
                    };
                    format!("{side} {}", super::panes::short(name(t), 28))
                }
                None => match row {
                    Some((ti, _)) => format!("to the tab of {}", super::panes::short(&self.tabs.get(ti).map(|t| name(t.focus).to_string()).unwrap_or_default(), 28)),
                    None => "let go over another pane, or a row of the list".to_string(),
                },
            };
            let tip = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("s-term-moving-chip")));
            let title = tip.layout_no_wrap(super::panes::short(name(m.id), 32), look::ui(13.0, W::SemiBold), look.ink1);
            let says = tip.layout_no_wrap(says, look::ui(12.5, W::Regular), look.ink2);
            let size = vec2(38.0 + title.size().x + 10.0 + says.size().x + 14.0, 34.0);
            let room = ctx.screen_rect().shrink(8.0);
            let min = pos2((at.x + 14.0).min(room.max.x - size.x).max(room.min.x), (at.y + 16.0).min(room.max.y - size.y).max(room.min.y));
            let r = Rect::from_min_size(min, size);
            crate::glass::float(&tip, r, 10.0, self.theme.elevated, &self.theme);
            let c: Pos2 = pos2(r.min.x + 20.0, r.center().y);
            match self.idents.by_pane.get(&m.id).and_then(|w| w.tool.zip(w.hue)) {
                Some((tool, hue)) => look::tile(&tip, look, tool, hue, false, c, 20.0),
                None => icons::draw(&tip, Icon::Terminal, icons::center_rect(c, 16.0), look.ink2),
            }
            let (x, w) = (r.min.x + 38.0, title.size().x);
            tip.galley(pos2(x, c.y - title.size().y / 2.0), title, look.ink1);
            tip.galley(pos2(x + w + 10.0, c.y - says.size().y / 2.0), says, look.ink2);
        }
        self.moving = Some(m);
    }

    /// One pane shows beside Review or a file, and the others are strips: there are no places to move to.
    fn strips(&self) -> bool {
        self.stage.review && !self.stage.whole
    }

    /// The focused pane changes places with its neighbour that way; with none there, it goes along that whole edge of the tab.
    pub(super) fn move_pane(&mut self, dir: Dir) {
        if self.unseen() {
            return self.say_unseen();
        }
        // (Nobody would see it: the panes aren't in their places.)
        if self.strips() || self.tab().is_some_and(|t| t.zoomed.is_some()) {
            let why = if self.strips() { "Beside Review or a file the panes aren't in their places" } else { "Maximized: the other panes are out of sight" };
            self.zoom_hud = Some((why.into(), std::time::Instant::now()));
            return;
        }
        let next = self.neighbor(dir);
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let edge = match dir {
            Dir::Left => Edge::Left,
            Dir::Right => Edge::Right,
            Dir::Up => Edge::Top,
            Dir::Down => Edge::Bottom,
        };
        match next {
            Some(n) => tab.root.swap(tab.focus, n),
            None => tab.root.to_edge(tab.focus, edge),
        };
    }

    /// Takes pane `id` out of its tab `ti`, which stays with the others. False when it is the only one there.
    fn leave_tab(&mut self, ti: usize, id: PaneId) -> bool {
        let tab = &mut self.tabs[ti];
        if !tab.root.take_out(id) {
            return false;
        }
        if tab.focus == id {
            tab.focus = tab.root.first_leaf();
        }
        tab.zoomed = tab.zoomed.filter(|z| *z != id);
        true
    }

    /// Pane `id` to a tab of its own, right after the one it was in.
    pub(super) fn pane_to_new_tab(&mut self, id: PaneId) {
        let Some(ti) = self.tabs.iter().position(|t| t.root.contains(id)) else { return };
        if !self.leave_tab(ti, id) {
            self.zoom_hud = Some(("It has a tab of its own already".into(), std::time::Instant::now()));
            return;
        }
        // (The tab it left may go by the pane's own number.)
        let tab = self.next_id;
        self.next_id += 1;
        self.tabs.insert(ti + 1, Tab { id: tab, root: Node::Leaf(id), focus: id, zoomed: None, broadcast: false, custom_title: None });
        self.active = ti + 1;
    }

    /// Pane `id` to the tab `to` (its `Tab::id`), at the right of the pane that has the focus there.
    pub(super) fn pane_to_tab(&mut self, id: PaneId, to: PaneId) {
        let Some(from) = self.tabs.iter().position(|t| t.root.contains(id)) else { return };
        if self.tabs[from].id == to || !self.tabs.iter().any(|t| t.id == to) {
            return;
        }
        if !self.leave_tab(from, id) {
            // It was the only one: nothing is left of its tab, but the name it had there.
            if let Some(name) = self.tabs.remove(from).custom_title {
                self.idents.given.insert(id, name);
            }
        }
        let Some(ti) = self.tabs.iter().position(|t| t.id == to) else { return };
        let tab = &mut self.tabs[ti];
        tab.root.insert_beside(tab.focus, id, Edge::Right);
        (tab.focus, tab.zoomed) = (id, None);
        self.active = ti;
    }

    /// The other tabs, by their `Tab::id` and name, for a pane to go to.
    pub(super) fn other_tabs(&self) -> Vec<(PaneId, String)> {
        (0..self.tabs.len()).filter(|&i| i != self.active).map(|i| (self.tabs[i].id, self.tab_name(i))).collect()
    }
}
