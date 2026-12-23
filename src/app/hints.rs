//! The shortcuts, for one who doesn't know them by heart: holding Ctrl+Shift for a moment shows what each key does with
//! them, as they are bound now. Any key, click or turn of the wheel puts the card away until they are held again. It only
//! paints: no key is kept from the shell. Off with `Config::key_hints`.

use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Event, Id, Rect, Stroke};

use super::look::{self, Look, W};
use super::STerm;
use crate::config::Config;
use crate::input::{Keybind, BINDABLE_ACTIONS};

/// How long the keys are held before the card shows: longer than anyone takes to press a shortcut.
const HOLD: Duration = Duration::from_millis(650);
const ROW: f32 = 27.0;
const COL_W: f32 = 232.0;

#[derive(Default)]
pub(super) struct Hints {
    /// Ctrl+Shift, and nothing else, held since.
    since: Option<Instant>,
    /// Something was done with them: nothing to show until both are let go.
    spent: bool,
    /// Screenshot mode: as if they were held.
    pub(super) demo: bool,
}

/// What they do, in the words of the card. The actions left out here come last, under their names in Settings.
const GROUPS: [(&str, &[(&str, &str)]); 6] = [
    ("Go to", &[("palette", "Anything: search or run"), ("go-to-file", "A file")]),
    ("Agents", &[("answer-1", "Answer who waits: 1, 2 or 3"), ("next-waiting", "Go to who waits"), ("write-to-agent", "Write to one"), ("new-branch", "New task")]),
    ("Panes", &[("new-tab", "New tab"), ("split-right", "Split right"), ("split-down", "Split down"), ("zoom-pane", "Maximize, or back"), ("close-pane", "Close"), ("reopen-closed", "Reopen the last closed")]),
    ("In this pane", &[("find", "Find in the output"), ("copy-last-output", "Copy the last output"), ("pick-text", "Pick text by a letter"), ("ask-selection", "Ask about the selection")]),
    ("Beside the panes", &[("toggle-sidebar", "Files"), ("review", "Review"), ("review-next", "Review: the next change"), ("review-prev", "Review: the one before"), ("commit-message", "Review: write the message"), ("history", "History"), ("usage", "AI usage"), ("launchpad", "Launchpad"), ("file", "The file, away or back")]),
    ("Window", &[("new-window", "New window"), ("quit", "Quit S-term")]),
];

/// The key `id` has with Ctrl+Shift, if that is how it is bound now.
fn cap(config: &Config, id: &str) -> Option<String> {
    let spec = match config.keybindings.get(id) {
        Some(s) => s.as_str(),
        None => BINDABLE_ACTIONS.iter().find(|b| b.0 == id)?.2,
    };
    let k = Keybind::parse(spec).filter(|k| k.ctrl && k.shift && !k.alt)?;
    k.format().rsplit('+').next().filter(|s| !s.is_empty()).map(str::to_string)
}

/// The groups as they are bound now: what is on other keys isn't here. `skip` says what can't be done at the moment.
fn groups(config: &Config, skip: impl Fn(&str) -> bool) -> Vec<(&'static str, Vec<(String, &'static str)>)> {
    let mut out: Vec<(&'static str, Vec<(String, &'static str)>)> = GROUPS.iter().map(|(name, rows)| (*name, rows.iter().filter(|r| !skip(r.0)).filter_map(|r| Some((cap(config, r.0)?, r.1))).collect())).collect();
    out[2].1.push(("Arrows".to_string(), "Resize the pane"));
    let here = &mut out[3].1;
    here.extend([("C".to_string(), "Copy the selection"), ("V".to_string(), "Paste")]);
    let known = |id: &str| GROUPS.iter().any(|g| g.1.iter().any(|r| r.0 == id));
    here.extend(BINDABLE_ACTIONS.iter().filter(|b| !known(b.0) && !skip(b.0)).filter_map(|b| Some((cap(config, b.0)?, b.1))));
    out.retain(|g| !g.1.is_empty());
    out
}

impl Hints {
    /// Takes in this frame's events; true while the card shows. `wake` is when to look again.
    fn step(&mut self, held: bool, used: bool, now: Instant) -> (bool, Option<Duration>) {
        if !held {
            (self.since, self.spent) = (None, false);
            return (false, None);
        }
        self.spent |= used;
        if self.spent {
            self.since = None;
            return (false, None);
        }
        let wait = HOLD.saturating_sub(now.duration_since(*self.since.get_or_insert(now)));
        (wait.is_zero(), (!wait.is_zero()).then_some(wait))
    }
}

impl STerm {
    pub(super) fn hints_ui(&mut self, ctx: &egui::Context, area: Rect) {
        let (held, used) = ctx.input(|i| {
            let m = i.modifiers;
            let used = i.pointer.any_down() || i.raw.events.iter().any(|e| matches!(e, Event::Key { .. } | Event::Text(_) | Event::Copy | Event::Cut | Event::Paste(_) | Event::PointerButton { .. } | Event::MouseWheel { .. }));
            (i.focused && m.ctrl && m.shift && !m.alt, used)
        });
        let (mut show, wake) = self.hints.step(held, used, Instant::now());
        if let Some(d) = wake {
            ctx.request_repaint_after(d);
        }
        show = (show && self.config.key_hints && !self.modal_open()) || self.hints.demo;
        let t = ctx.animate_bool_with_time(Id::new("s-term-hints"), show, if self.config.animations { 0.12 } else { 0.0 });
        if t <= 0.0 || area.width() < 300.0 {
            return;
        }
        let repo = self.sidebar.snapshot().is_some_and(|s| s.git.is_some());
        let (asks, picked) = (self.can_ask(), self.focused().is_some_and(|p| p.term.lock().selection.as_ref().is_some_and(|s| !s.is_empty())));
        let gs = groups(&self.config, |id| match id {
            "new-branch" => !repo && !self.config.any_ai_tool(),
            "ask-selection" => !asks || !picked,
            // (One row tells the three keys.)
            "answer-1" => !self.telling.needed(),
            "answer-2" | "answer-3" => true,
            _ => false,
        });
        card(ctx, &self.look, &self.theme, area, &gs, t);
    }
}

fn card(ctx: &egui::Context, look: &Look, theme: &crate::theme::Theme, area: Rect, gs: &[(&'static str, Vec<(String, &'static str)>)], t: f32) {
    let cols = (((area.width() - 60.0) / COL_W) as usize).clamp(1, gs.len().max(1));
    // Side by side while they fit; below each other in a narrow window.
    let mut heights = vec![0.0_f32; cols];
    let places: Vec<(usize, f32)> = gs.iter().enumerate().map(|(i, g)| {
        // (Those that don't fit beside the others go under the shortest.)
        let c = if i < cols { i } else { (0..cols).min_by(|a, b| heights[*a].total_cmp(&heights[*b])).unwrap_or(0) };
        let y = heights[c];
        heights[c] += 28.0 + g.1.len() as f32 * ROW + 10.0;
        (c, y)
    }).collect();
    let size = vec2(cols as f32 * COL_W, heights.iter().fold(0.0_f32, |a, b| a.max(*b)) + 22.0);
    egui::Area::new(Id::new("s-term-hints-card")).order(egui::Order::Tooltip).interactable(false).pivot(Align2::CENTER_BOTTOM).fixed_pos(pos2(area.center().x, area.max.y - 20.0 + (1.0 - t) * 6.0)).show(ctx, |ui| {
        ui.set_opacity(t);
        crate::glass::frame(ui, theme, 16.0, theme.elevated, crate::glass::Lift::High, egui::Margin { left: 18.0, right: 8.0, top: 14.0, bottom: 12.0 }, |ui| {
            let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let p = ui.painter();
            for ((name, rows), (c, y)) in gs.iter().zip(places) {
                let at = r.min + vec2(c as f32 * COL_W, y);
                look::text_cut(p, at + vec2(0.0, 8.0), name, look::ui(13.0, W::SemiBold), look.ink1, COL_W - 12.0);
                for (i, (key, what)) in rows.iter().enumerate() {
                    let cy = at.y + 28.0 + (i as f32 + 0.5) * ROW;
                    let g = p.layout_no_wrap(key.clone(), look::mono(11.0), look.ink1);
                    let k = Rect::from_min_size(pos2(at.x, cy - 10.5), vec2((g.size().x + 12.0).max(22.0), 21.0));
                    p.rect(k, 5.0, look.sunk, Stroke::new(1.0_f32, look.line));
                    p.galley(k.center() - g.size() / 2.0, g, look.ink1);
                    let x = k.max.x.max(at.x + 22.0) + 10.0;
                    look::text_cut(p, pos2(x, cy), what, look::ui(13.0, W::Regular), look.ink2, at.x + COL_W - 12.0 - x);
                }
            }
            look::text_cut(p, pos2(r.min.x, r.max.y - 8.0), "Alt+arrows: the next pane, with Shift to move it there   ·   Alt+1 to 9: a tab   ·   Ctrl+Alt+Up and Down: from command to command", look::ui(12.5, W::Regular), look.ink3, r.width() - 10.0);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_shows_once_they_are_held_and_not_after_a_shortcut() {
        let (mut h, t) = (Hints::default(), Instant::now());
        let ms = |n| t + Duration::from_millis(n);
        assert_eq!(h.step(true, false, t), (false, Some(HOLD)));
        assert_eq!(h.step(true, false, ms(300)).0, false);
        assert_eq!(h.step(true, false, ms(700)), (true, None));
        // A shortcut, and they stay down.
        assert_eq!(h.step(true, true, ms(800)), (false, None));
        assert_eq!(h.step(true, false, ms(3000)), (false, None));
        assert_eq!(h.step(false, false, ms(3100)), (false, None));
        assert_eq!(h.step(true, false, ms(3200)).0, false);
        assert_eq!(h.step(true, false, ms(3900)).0, true);
    }

    #[test]
    fn it_tells_the_keys_as_they_are_bound_now() {
        let mut c = Config::default();
        c.keybindings.insert("split-right".into(), "Ctrl+Shift+D".into());
        c.keybindings.insert("split-down".into(), "Alt+D".into());
        c.keybindings.insert("close-pane".into(), String::new());
        let gs = groups(&c, |id| id == "new-branch");
        let all: Vec<(&str, &str)> = gs.iter().flat_map(|g| g.1.iter().map(|r| (r.0.as_str(), r.1))).collect();
        assert!(all.contains(&("D", "Split right")) && all.contains(&("P", "Anything: search or run")) && all.contains(&("Q", "Quit S-term")), "{all:?}");
        assert!(!all.iter().any(|r| ["Split down", "Close", "New task", "Settings"].contains(&r.1)), "{all:?}");
        // One name for one thing, the same as in the menu.
        for name in ["Files", "Review", "History", "AI usage", "Launchpad"] {
            assert!(all.iter().any(|r| r.1 == name) && BINDABLE_ACTIONS.iter().any(|b| b.1 == name), "{name}");
        }
        // Every action the card names is one that can be bound.
        assert!(GROUPS.iter().flat_map(|g| g.1).all(|r| BINDABLE_ACTIONS.iter().any(|b| b.0 == r.0)));
    }
}
