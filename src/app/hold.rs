//! A window that goes and comes back (see `crate::hold`): the panes of a window that is gone are taken over at startup, what
//! this window's holder has to know is sent as it changes, and S-term starts again for a new build with everything running on.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{vec2, ViewportCommand};
use serde::{Deserialize, Serialize};

use super::{resolve_self_exe, STerm, Tab};
use crate::hold::{self, Holder};
use crate::icons::Icon;
use crate::layout::{Node, Orientation};
use crate::pane::{Pane, PaneId};

/// How often the holder learns of the tabs, and how often the program's file is looked at.
const TELL_EVERY: Duration = Duration::from_millis(500);
const BUILD_EVERY: Duration = Duration::from_secs(3);
/// A new build counts once its file has been left alone for so long: the linker writes it for a while.
const SETTLED: Duration = Duration::from_secs(4);
/// A window that has shown what it took over for so long isn't brought down by it.
const STOOD: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Holding {
    /// This window's holder; None in screenshot mode, or when it couldn't start.
    holder: Option<Holder>,
    /// The window goes and what is in it stays.
    pub(super) leave: bool,
    told: Option<Instant>,
    /// When it took panes over, until it has stood for a while (`hold::stood`).
    took: Option<Instant>,
    looked: Option<Instant>,
    /// The program's file is another than the one that runs: its inode, once it is settled. And one that was refused.
    build: Option<u64>,
    refused: Option<u64>,
}

/// A window's tabs, as the next window has them again. A pane is its shell's pid.
#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default)]
struct Kept {
    tabs: Vec<KeptTab>,
    active: usize,
    size: Option<[f32; 2]>,
    maximized: bool,
    /// Titles, for one set too long ago to be in what is kept of the output.
    titles: Vec<(u32, String)>,
    /// What the user called panes of split tabs, the number each shell goes by among those of its place, and the projects in
    /// the roster's order: a window that takes over looks as the one before did.
    names: Vec<(u32, String)>,
    numbers: Vec<(u32, (String, usize))>,
    projects: Vec<std::path::PathBuf>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct KeptTab {
    root: Tree,
    focus: u32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    zoomed: bool,
    #[serde(default)]
    broadcast: bool,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum Tree {
    Pane(u32),
    Split { beside: bool, ratio: f32, a: Box<Tree>, b: Box<Tree> },
}

fn tree_of(node: &Node, shell: &dyn Fn(PaneId) -> u32) -> Tree {
    match node {
        Node::Leaf(id) => Tree::Pane(shell(*id)),
        Node::Split { orient, ratio, a, b } => Tree::Split { beside: *orient == Orientation::SideBySide, ratio: if ratio.is_finite() { *ratio } else { 0.5 }, a: Box::new(tree_of(a, shell)), b: Box::new(tree_of(b, shell)) },
    }
}

/// The tree with the panes that are still there; None when none of them is.
fn node_of(tree: &Tree, pane: &mut dyn FnMut(u32) -> Option<PaneId>) -> Option<Node> {
    match tree {
        Tree::Pane(shell) => pane(*shell).map(Node::Leaf),
        Tree::Split { beside, ratio, a, b } => match (node_of(a, pane), node_of(b, pane)) {
            (Some(a), Some(b)) => Some(Node::Split { orient: if *beside { Orientation::SideBySide } else { Orientation::Stacked }, ratio: ratio.clamp(0.05, 0.95), a: Box::new(a), b: Box::new(b) }),
            (a, b) => a.or(b),
        },
    }
}

impl STerm {
    /// At startup: starts this window's holder, and takes over the panes of windows that are gone. True when there were any.
    pub(super) fn take_held(&mut self) -> bool {
        if self.devshot.is_some() {
            return false;
        }
        self.holding.holder = Holder::start().inspect_err(|e| eprintln!("s-term: panes end with the window: {e}")).ok();
        for mut w in hold::windows(hold::after()) {
            let kept: Kept = serde_json::from_str(&w.state).unwrap_or_default();
            let mut ids: HashMap<u32, PaneId> = HashMap::new();
            let mut order = Vec::new();
            // (All of them are read again before the first is this window's: if that brings it down, their holder still has each.)
            let taken: Vec<_> = std::mem::take(&mut w.panes).into_iter().map(|held| {
                let (id, shell) = (self.next_id, held.info.shell);
                self.next_id += 1;
                (id, shell, Pane::take(id, self.tx.clone(), self.ctx.clone(), held, self.cell, self.config.scrollback, self.desk.clone()))
            }).collect();
            for (id, shell, pane) in taken {
                match pane {
                    Ok(mut p) => {
                        if let Some((_, t)) = kept.titles.iter().find(|(s, _)| *s == shell) {
                            p.title = t.clone();
                        }
                        if let Some((_, n)) = kept.names.iter().find(|(s, _)| *s == shell) {
                            self.idents.given.insert(id, n.clone());
                        }
                        if let Some((_, n)) = kept.numbers.iter().find(|(s, _)| *s == shell) {
                            self.idents.keep_number(id, n.clone());
                        }
                        hold::moved(p.place(), id);
                        self.add_pane(id, p);
                        ids.insert(shell, id);
                        order.push(shell);
                    }
                    Err(e) => eprintln!("s-term: a pane couldn't be taken over: {e:#}"),
                }
            }
            self.projects.begin_with(&kept.projects);
            let first = self.tabs.len();
            for t in &kept.tabs {
                let mut there = Vec::new();
                let Some(root) = node_of(&t.root, &mut |shell| ids.remove(&shell).inspect(|id| there.push((shell, *id)))) else { continue };
                let focus = there.iter().find(|(s, _)| *s == t.focus).map_or(root.first_leaf(), |(_, id)| *id);
                self.tabs.push(Tab { id: focus, root, focus, zoomed: t.zoomed.then_some(focus), broadcast: t.broadcast, custom_title: t.name.clone() });
            }
            // Opened in the window's last moment, before its holder heard of the tab.
            for id in order.iter().filter_map(|s| ids.remove(s)) {
                self.tabs.push(Tab { id, root: Node::Leaf(id), focus: id, zoomed: None, broadcast: false, custom_title: None });
            }
            if self.tabs.len() > first {
                self.active = first + kept.active.min(self.tabs.len() - first - 1);
            }
            if kept.maximized {
                self.ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            } else if let Some([w, h]) = kept.size.filter(|s| s.iter().all(|v| v.is_finite() && *v >= 200.0)) {
                self.ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(w, h)));
            }
            // Its session file would offer the same again.
            crate::history::forget_session(w.pid);
            w.taken();
            self.holding.took = Some(Instant::now());
        }
        if hold::LEFT_ALONE.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.say("Your panes run on, but aren't shown", "S-term fell twice opening them. Open it again to retry");
        }
        !self.tabs.is_empty()
    }

    /// Puts a pane in the window: its control socket and its holder know it from here.
    pub(super) fn add_pane(&mut self, id: PaneId, mut p: Pane) {
        self.peers.add_pane(id, p.handle());
        if let Some(h) = &self.holding.holder {
            p.held(h);
        }
        self.panes.insert(id, p);
    }

    /// The pane whose shell this is closed.
    pub(super) fn unhold(&self, shell: u32) {
        if let Some(h) = &self.holding.holder {
            h.remove(shell);
        }
    }

    /// Whether what runs here can go on without the window.
    pub(super) fn can_leave(&self) -> bool {
        self.holding.holder.as_ref().is_some_and(|h| h.alive())
    }

    fn kept(&self) -> Kept {
        let shell = |id: PaneId| self.panes.get(&id).map_or(0, |p| p.shell_pid());
        let tab = |t: &Tab| KeptTab { root: tree_of(&t.root, &shell), focus: shell(t.focus), name: t.custom_title.clone(), zoomed: t.zoomed.is_some(), broadcast: t.broadcast };
        let (size, maximized) = self.ctx.input(|i| (i.viewport().inner_rect.map(|r| [r.width(), r.height()]).or(Some([i.screen_rect().width(), i.screen_rect().height()])), i.viewport().maximized.unwrap_or(false)));
        let mut titles: Vec<_> = self.panes.values().map(|p| (p.shell_pid(), p.title.clone())).collect();
        titles.sort();
        let mut names: Vec<_> = self.idents.given.iter().map(|(id, n)| (shell(*id), n.clone())).collect();
        names.sort();
        let mut numbers: Vec<_> = self.idents.numbered().map(|(id, n)| (shell(id), n.clone())).collect();
        numbers.sort();
        let projects = self.projects.list().iter().map(|p| p.root.clone()).collect();
        Kept { tabs: self.tabs.iter().map(tab).collect(), active: self.active, size, maximized, titles, names, numbers, projects }
    }

    fn tell_holder(&mut self) -> bool {
        let state = serde_json::to_string(&self.kept()).unwrap_or_default();
        self.holding.told = Some(Instant::now());
        self.holding.holder.as_mut().is_some_and(|h| h.state(state))
    }

    /// Every frame: the holder hears of the tabs, and a new build of S-term is noticed.
    pub(super) fn hold_tick(&mut self, ctx: &egui::Context) {
        if self.holding.holder.is_none() {
            return;
        }
        if self.holding.took.take_if(|t| t.elapsed() >= STOOD).is_some() {
            hold::stood();
        }
        if self.holding.told.is_none_or(|t| t.elapsed() >= TELL_EVERY) {
            self.tell_holder();
        }
        if self.holding.looked.is_none_or(|t| t.elapsed() >= BUILD_EVERY) {
            self.holding.looked = Some(Instant::now());
            self.holding.build = new_build();
            ctx.request_repaint_after(BUILD_EVERY);
        }
    }

    /// On the way out: true when all in the window goes on without it.
    pub(super) fn leave_running(&mut self) -> bool {
        if self.holding.took.take().is_some() {
            hold::stood();
        }
        let stays = self.holding.leave && self.tell_holder();
        if let (false, Some(h)) = (stays, &self.holding.holder) {
            h.end();
        }
        stays
    }

    /// Starts S-term again: the new window takes over all that is in this one.
    pub(super) fn restart(&mut self) {
        if !self.can_leave() {
            return self.say("S-term can't restart with its panes", "What keeps them open is gone. Closing the window ends them.");
        }
        let exe = resolve_self_exe(std::env::current_exe().ok(), std::env::args_os().next());
        let mut cmd = std::process::Command::new(exe);
        cmd.env("S_TERM_AFTER", std::process::id().to_string()).current_dir(std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from));
        // What lets the new window come to the front, as this one is in.
        if let Some(t) = self.activator.as_ref().and_then(|a| a.token()) {
            cmd.env("XDG_ACTIVATION_TOKEN", t);
        }
        match cmd.spawn() {
            Ok(_) => {
                (self.holding.leave, self.closing.sure) = (true, true);
                self.ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Err(e) => self.say("S-term couldn't start again", &e.to_string()),
        }
    }

    fn say(&mut self, summary: &str, body: &str) {
        self.toasts.push(super::Toast { pane: super::NO_PANE, att: crate::pane::Attention::Agent(summary.into()), summary: summary.into(), body: body.into(), age: 0.0, remaining: 6.0 });
    }

    /// "A new build of S-term is ready", at the bottom of the terminal area once its file has changed.
    pub(super) fn build_offer(&mut self, ctx: &egui::Context, area: egui::Rect) {
        let Some(build) = self.holding.build.filter(|b| Some(*b) != self.holding.refused) else { return };
        if self.modal_open() || self.hist.offer.is_some() || self.leftovers.offered() || area == egui::Rect::NOTHING {
            return;
        }
        let theme = &self.theme;
        let card = super::chrome::Offer { id: "s-term-new-build", icon: Icon::Sync, tint: theme.accent, title: "S-term was rebuilt", detail: "Start the new one: everything in your panes runs on", button: "Restart", tip: "Opens the new build with these same panes. Nothing in them stops.", no: "Later (Restart S-term is in the box)" };
        let (yes, no) = card.show(ctx, theme, area);
        if yes {
            self.restart();
        } else if no {
            self.holding.refused = Some(build);
        }
    }
}

/// The inode of the program's file when it is another build than the one that runs, and it is settled.
fn new_build() -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let mine = std::fs::metadata("/proc/self/exe").ok()?;
    let there = std::fs::metadata(resolve_self_exe(std::env::current_exe().ok(), None)).ok()?;
    let still = there.modified().ok()?.elapsed().is_ok_and(|t| t >= SETTLED);
    ((mine.dev(), mine.ino()) != (there.dev(), there.ino()) && there.len() > 0 && still).then(|| there.ino())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_comes_back_with_the_panes_that_are_left() {
        let mut root = Node::Leaf(1);
        root.split(1, 2, Orientation::SideBySide);
        root.split(2, 3, Orientation::Stacked);
        let tree = tree_of(&root, &|id| id as u32 * 100);
        let json = serde_json::to_string(&KeptTab { root: tree, focus: 200, name: None, zoomed: false, broadcast: false }).unwrap();
        let back: KeptTab = serde_json::from_str(&json).unwrap();
        // The new window numbers them anew; the pane of shell 200 has ended meanwhile.
        let node = node_of(&back.root, &mut |s| (s != 200).then_some(s as PaneId / 100 + 10)).unwrap();
        let mut ids = Vec::new();
        node.leaves(&mut ids);
        assert_eq!(ids, [11, 13]);
        assert!(matches!(node, Node::Split { orient: Orientation::SideBySide, .. }));
        assert!(node_of(&back.root, &mut |_| None).is_none());
    }

    #[test]
    fn a_state_of_another_version_still_opens() {
        assert_eq!(serde_json::from_str::<Kept>(r#"{"active":2,"new":true}"#).unwrap().active, 2);
        assert_eq!(serde_json::from_str::<Kept>("").unwrap_or_default(), Kept::default());
    }
}
