use egui::{pos2, vec2, Pos2, Rect};

use crate::pane::PaneId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    /// Panes left | right (Terminator "split vertically", Ctrl+Shift+E).
    SideBySide,
    /// Panes top / bottom (Terminator "split horizontally", Ctrl+Shift+O).
    Stacked,
}

/// A side of a pane, or of the whole tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    fn orient(self) -> Orientation {
        if matches!(self, Edge::Left | Edge::Right) { Orientation::SideBySide } else { Orientation::Stacked }
    }

    /// Whether what is at this edge comes first in its split.
    fn first(self) -> bool {
        matches!(self, Edge::Left | Edge::Top)
    }
}

/// What letting go of a pane over another one does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// It takes that half of the other's place.
    Beside(Edge),
    /// The two change places.
    Swap,
}

impl Zone {
    /// By where in the other pane `r` the pointer is: the middle third swaps, and around it the nearest side counts.
    pub fn at(r: Rect, pos: Pos2) -> Zone {
        let v = (pos - r.center()) / r.size().max(vec2(1.0, 1.0));
        if v.x.abs() < 1.0 / 6.0 && v.y.abs() < 1.0 / 6.0 {
            Zone::Swap
        } else if v.x.abs() > v.y.abs() {
            Zone::Beside(if v.x < 0.0 { Edge::Left } else { Edge::Right })
        } else {
            Zone::Beside(if v.y < 0.0 { Edge::Top } else { Edge::Bottom })
        }
    }

    /// The part of the other pane `r` it stands for.
    pub fn rect(self, r: Rect) -> Rect {
        let c = r.center();
        match self {
            Zone::Swap => r,
            Zone::Beside(Edge::Left) => Rect::from_min_max(r.min, pos2(c.x, r.max.y)),
            Zone::Beside(Edge::Right) => Rect::from_min_max(pos2(c.x, r.min.y), r.max),
            Zone::Beside(Edge::Top) => Rect::from_min_max(r.min, pos2(r.max.x, c.y)),
            Zone::Beside(Edge::Bottom) => Rect::from_min_max(pos2(r.min.x, c.y), r.max),
        }
    }
}

/// The split tree of one tab.
#[derive(Clone)]
pub enum Node {
    Leaf(PaneId),
    Split { orient: Orientation, ratio: f32, a: Box<Node>, b: Box<Node> },
}

/// A draggable separator between two children of a split.
pub struct Divider {
    pub path: Vec<bool>,
    pub orient: Orientation,
    pub rect: Rect,
    pub parent: Rect,
}

impl Node {
    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            Node::Leaf(x) => *x == id,
            Node::Split { a, b, .. } => a.contains(id) || b.contains(id),
        }
    }

    pub fn leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(x) => out.push(*x),
            Node::Split { a, b, .. } => {
                a.leaves(out);
                b.leaves(out);
            }
        }
    }

    pub fn first_leaf(&self) -> PaneId {
        match self {
            Node::Leaf(x) => *x,
            Node::Split { a, .. } => a.first_leaf(),
        }
    }

    /// Replace leaf `target` with a split holding `target` and `new`.
    pub fn split(&mut self, target: PaneId, new: PaneId, orient: Orientation) -> bool {
        self.insert_beside(target, new, if orient == Orientation::SideBySide { Edge::Right } else { Edge::Bottom })
    }

    /// Puts `new` at the `edge` of leaf `target`, in half of its place. False when there is no such leaf.
    pub fn insert_beside(&mut self, target: PaneId, new: PaneId, edge: Edge) -> bool {
        match self {
            Node::Leaf(x) if *x == target => {
                let (a, b) = if edge.first() { (new, target) } else { (target, new) };
                *self = Node::Split { orient: edge.orient(), ratio: 0.5, a: Box::new(Node::Leaf(a)), b: Box::new(Node::Leaf(b)) };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.insert_beside(target, new, edge) || b.insert_beside(target, new, edge),
        }
    }

    /// Two leaves change places; the splits stay as they are. False unless both are here.
    pub fn swap(&mut self, x: PaneId, y: PaneId) -> bool {
        let both = x != y && self.contains(x) && self.contains(y);
        if both {
            self.rename(x, y);
        }
        both
    }

    fn rename(&mut self, x: PaneId, y: PaneId) {
        match self {
            Node::Leaf(l) if *l == x => *l = y,
            Node::Leaf(l) if *l == y => *l = x,
            Node::Leaf(_) => {}
            Node::Split { a, b, .. } => {
                a.rename(x, y);
                b.rename(x, y);
            }
        }
    }

    /// Moves leaf `id` to where `zone` says on leaf `target`. False, and nothing changes, unless both are here.
    pub fn dock(&mut self, id: PaneId, target: PaneId, zone: Zone) -> bool {
        if id == target || !self.contains(id) || !self.contains(target) {
            return false;
        }
        let Zone::Beside(edge) = zone else { return self.swap(id, target) };
        self.turn(id, target, edge) || (self.take_out(id) && self.insert_beside(target, id, edge))
    }

    /// Where the two share a split that goes that way already, only their order may change, and each keeps its size.
    fn turn(&mut self, id: PaneId, target: PaneId, edge: Edge) -> bool {
        let Node::Split { orient, ratio, a, b } = self else { return false };
        let pair = match (&**a, &**b) {
            (Node::Leaf(x), Node::Leaf(y)) => Some((*x, *y)),
            _ => None,
        };
        let first = pair == Some((id, target));
        if *orient == edge.orient() && (first || pair == Some((target, id))) {
            if first != edge.first() {
                std::mem::swap(a, b);
                *ratio = 1.0 - *ratio;
            }
            return true;
        }
        a.turn(id, target, edge) || b.turn(id, target, edge)
    }

    /// Takes leaf `id` out, whose sibling gets its place. False, and nothing changes, when it isn't here or is the only one.
    pub fn take_out(&mut self, id: PaneId) -> bool {
        if matches!(self, Node::Leaf(_)) || !self.contains(id) {
            return false;
        }
        // (Something is left: a split has two leaves or more.)
        if let Some(rest) = std::mem::replace(self, Node::Leaf(id)).remove(id) {
            *self = rest;
        }
        true
    }

    /// Moves leaf `id` to that edge of the whole tab, along all of it, as wide as each of the others across. False when it is
    /// there already, or alone.
    pub fn to_edge(&mut self, id: PaneId, edge: Edge) -> bool {
        if let Node::Split { orient, a, b, .. } = self {
            let there = if edge.first() { &**a } else { &**b };
            if *orient == edge.orient() && matches!(there, Node::Leaf(x) if *x == id) {
                return false;
            }
        }
        if !self.take_out(id) {
            return false;
        }
        let rest = std::mem::replace(self, Node::Leaf(id));
        let share = 1.0 / (rest.across(edge.orient()) + 1) as f32;
        let (rest, leaf) = (Box::new(rest), Box::new(Node::Leaf(id)));
        *self = match edge.first() {
            true => Node::Split { orient: edge.orient(), ratio: share, a: leaf, b: rest },
            false => Node::Split { orient: edge.orient(), ratio: 1.0 - share, a: rest, b: leaf },
        };
        true
    }

    /// How many panes stand in a row that way, at most.
    fn across(&self, way: Orientation) -> usize {
        match self {
            Node::Leaf(_) => 1,
            Node::Split { orient, a, b, .. } if *orient == way => a.across(way) + b.across(way),
            Node::Split { a, b, .. } => a.across(way).max(b.across(way)),
        }
    }

    /// Remove a leaf; its sibling takes the parent's place. `None` if the tree became empty.
    pub fn remove(self, target: PaneId) -> Option<Node> {
        match self {
            Node::Leaf(x) => (x != target).then_some(Node::Leaf(x)),
            Node::Split { orient, ratio, a, b } => match (a.remove(target), b.remove(target)) {
                (Some(a), Some(b)) => Some(Node::Split { orient, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }

    /// Move the nearest enclosing divider of the given orientation.
    pub fn adjust(&mut self, target: PaneId, orient: Orientation, delta: f32) -> bool {
        let Node::Split { orient: o, ratio, a, b } = self else { return false };
        if !(a.contains(target) || b.contains(target)) {
            return false;
        }
        if a.adjust(target, orient, delta) || b.adjust(target, orient, delta) {
            return true;
        }
        if *o == orient {
            *ratio = (*ratio + delta).clamp(0.05, 0.95);
            return true;
        }
        false
    }

    pub fn set_ratio_at(&mut self, path: &[bool], value: f32) {
        match (self, path.split_first()) {
            (Node::Split { ratio, .. }, None) => *ratio = value.clamp(0.05, 0.95),
            (Node::Split { a, b, .. }, Some((&right, rest))) => {
                if right { b.set_ratio_at(rest, value) } else { a.set_ratio_at(rest, value) }
            }
            _ => {}
        }
    }

    pub fn layout(
        &self,
        rect: Rect,
        gap: f32,
        panes: &mut Vec<(PaneId, Rect)>,
        dividers: &mut Vec<Divider>,
        path: &mut Vec<bool>,
    ) {
        match self {
            Node::Leaf(id) => panes.push((*id, rect)),
            Node::Split { orient, ratio, a, b } => {
                let (ra, rd, rb) = match orient {
                    Orientation::SideBySide => {
                        let wa = ((rect.width() - gap) * ratio).round();
                        (
                            Rect::from_min_size(rect.min, vec2(wa, rect.height())),
                            Rect::from_min_size(pos2(rect.min.x + wa, rect.min.y), vec2(gap, rect.height())),
                            Rect::from_min_max(pos2(rect.min.x + wa + gap, rect.min.y), rect.max),
                        )
                    }
                    Orientation::Stacked => {
                        let ha = ((rect.height() - gap) * ratio).round();
                        (
                            Rect::from_min_size(rect.min, vec2(rect.width(), ha)),
                            Rect::from_min_size(pos2(rect.min.x, rect.min.y + ha), vec2(rect.width(), gap)),
                            Rect::from_min_max(pos2(rect.min.x, rect.min.y + ha + gap), rect.max),
                        )
                    }
                };
                dividers.push(Divider { path: path.clone(), orient: *orient, rect: rd, parent: rect });
                path.push(false);
                a.layout(ra, gap, panes, dividers, path);
                path.pop();
                path.push(true);
                b.layout(rb, gap, panes, dividers, path);
                path.pop();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_remove() {
        let mut root = Node::Leaf(1);
        assert!(root.split(1, 2, Orientation::SideBySide));
        assert!(root.split(2, 3, Orientation::Stacked));
        let mut v = vec![];
        root.leaves(&mut v);
        assert_eq!(v, vec![1, 2, 3]);

        let root = root.remove(2).unwrap();
        let mut v = vec![];
        root.leaves(&mut v);
        assert_eq!(v, vec![1, 3]);

        let root = root.remove(1).unwrap();
        assert!(matches!(root, Node::Leaf(3)));
        assert!(root.remove(3).is_none());
    }

    /// 1 at the left, 2 over 3 at the right.
    fn three() -> Node {
        let mut root = Node::Leaf(1);
        root.split(1, 2, Orientation::SideBySide);
        root.split(2, 3, Orientation::Stacked);
        root.set_ratio_at(&[], 0.3);
        root
    }

    fn leaves(n: &Node) -> Vec<PaneId> {
        let mut v = vec![];
        n.leaves(&mut v);
        v
    }

    /// Where each pane is in a tab of 100 by 100, in whole numbers.
    fn places(n: &Node) -> Vec<(PaneId, [i32; 4])> {
        let mut v = vec![];
        n.layout(Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0)), 0.0, &mut v, &mut vec![], &mut vec![]);
        v.sort_by_key(|p| p.0);
        v.into_iter().map(|(id, r)| (id, [r.min.x, r.min.y, r.max.x, r.max.y].map(|x| x.round() as i32))).collect()
    }

    #[test]
    fn the_zone_is_the_side_nearest_to_the_pointer() {
        let r = Rect::from_min_size(pos2(100.0, 50.0), vec2(300.0, 90.0));
        for (x, y, zone) in [(250.0, 95.0, Zone::Swap), (110.0, 95.0, Zone::Beside(Edge::Left)), (390.0, 100.0, Zone::Beside(Edge::Right)), (250.0, 52.0, Zone::Beside(Edge::Top)), (240.0, 138.0, Zone::Beside(Edge::Bottom))] {
            assert_eq!(Zone::at(r, pos2(x, y)), zone, "{x} {y}");
            // Letting go in the middle of what it shows does what it shows.
            assert_eq!(Zone::at(r, zone.rect(r).center()), zone);
        }
        assert_eq!(Zone::Beside(Edge::Bottom).rect(r), Rect::from_min_max(pos2(100.0, 95.0), pos2(400.0, 140.0)));
    }

    #[test]
    fn panes_change_places_in_the_same_splits() {
        let mut n = three();
        assert!(n.swap(1, 3));
        assert_eq!(places(&n), [(1, [30, 50, 100, 100]), (2, [30, 0, 100, 50]), (3, [0, 0, 30, 100])]);
        assert!(!n.swap(1, 9) && !n.swap(2, 2) && !Node::Leaf(1).swap(1, 2));
        assert_eq!(leaves(&n), [3, 2, 1]);
    }

    #[test]
    fn a_pane_docks_beside_another_and_none_is_lost() {
        // From the left to under 3: what it leaves is filled.
        let mut n = three();
        assert!(n.dock(1, 3, Zone::Beside(Edge::Bottom)));
        assert_eq!(places(&n), [(1, [0, 75, 100, 100]), (2, [0, 0, 100, 50]), (3, [0, 50, 100, 75])]);
        // Every pane to every place on every other.
        for id in 1..=3 {
            for target in 1..=3 {
                for zone in [Zone::Swap, Zone::Beside(Edge::Left), Zone::Beside(Edge::Right), Zone::Beside(Edge::Top), Zone::Beside(Edge::Bottom)] {
                    let mut n = three();
                    assert_eq!(n.dock(id, target, zone), id != target);
                    let mut all = leaves(&n);
                    all.sort();
                    assert_eq!(all, [1, 2, 3], "{id} on {target}: {zone:?}");
                }
            }
        }
        // Not here: nothing changes.
        let mut n = three();
        assert!(!n.dock(1, 9, Zone::Swap) && !n.dock(9, 1, Zone::Beside(Edge::Left)));
        assert_eq!(leaves(&n), [1, 2, 3]);
        assert!(!Node::Leaf(1).dock(1, 2, Zone::Beside(Edge::Left)));
    }

    /// Two panes that only change their order keep their sizes, and one dropped where it is stays as it is.
    #[test]
    fn two_side_by_side_keep_their_sizes() {
        let two = || {
            let mut n = Node::Leaf(1);
            n.split(1, 2, Orientation::SideBySide);
            n.set_ratio_at(&[], 0.3);
            n
        };
        let mut n = two();
        assert!(n.dock(1, 2, Zone::Beside(Edge::Left)));
        assert_eq!(places(&n), [(1, [0, 0, 30, 100]), (2, [30, 0, 100, 100])]);
        assert!(n.dock(1, 2, Zone::Beside(Edge::Right)));
        assert_eq!(places(&n), [(1, [70, 0, 100, 100]), (2, [0, 0, 70, 100])]);
        assert!(n.dock(1, 2, Zone::Beside(Edge::Top)));
        assert_eq!(places(&n), [(1, [0, 0, 100, 50]), (2, [0, 50, 100, 100])]);
    }

    #[test]
    fn a_pane_goes_to_an_edge_of_the_tab() {
        // 3 along the bottom, under both.
        let mut n = three();
        assert!(n.to_edge(3, Edge::Bottom));
        assert_eq!(places(&n), [(1, [0, 0, 30, 50]), (2, [30, 0, 100, 50]), (3, [0, 50, 100, 100])]);
        assert!(!n.to_edge(3, Edge::Bottom));
        // To the right of two columns: a third of the width.
        assert!(n.to_edge(3, Edge::Right));
        assert_eq!(places(&n)[2], (3, [67, 0, 100, 100]));
        assert!(!Node::Leaf(1).to_edge(1, Edge::Left) && !three().to_edge(1, Edge::Left) && !three().to_edge(9, Edge::Left));
    }

    #[test]
    fn a_pane_is_taken_out_unless_it_is_the_only_one() {
        let mut n = three();
        assert!(n.take_out(1) && !n.take_out(1));
        assert_eq!(leaves(&n), [2, 3]);
        assert!(n.take_out(3) && !n.take_out(2));
        assert_eq!(leaves(&n), [2]);
    }

    #[test]
    fn layout_fills_rect() {
        let mut root = Node::Leaf(1);
        root.split(1, 2, Orientation::SideBySide);
        let (mut p, mut d) = (vec![], vec![]);
        root.layout(Rect::from_min_size(pos2(0.0, 0.0), vec2(104.0, 50.0)), 4.0, &mut p, &mut d, &mut vec![]);
        assert_eq!(p.len(), 2);
        assert_eq!(d.len(), 1);
        assert_eq!(p[0].1.width(), 50.0);
        assert_eq!(p[1].1.min.x, 54.0);
    }
}
