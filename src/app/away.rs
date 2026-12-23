//! What an agent did while its pane was out of sight: a line along the top of the pane when the user comes back to it, with how
//! long that was, how it stands (what it asks, what it finished), its replies, their cost and the files it edited. Out of
//! sight is another tab, or a window without the keyboard. It goes with the first key typed there. Off with
//! `Config::away_notes`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Id, Rect, Stroke};

use super::look::{self, Look, W};
use super::{STerm, CLICK};
use crate::icons::{self, Icon};
use crate::pane::PaneId;
use crate::sidebar::UiAction;
use crate::status::State;
use crate::usage::Live;

/// Shorter than this isn't away.
const AWAY: Duration = Duration::from_secs(90);
/// Passing through a tab for less than this isn't coming back.
const GLANCE: Duration = Duration::from_secs(4);
/// How long the line stays, for one who only reads.
const SHOWN: Duration = Duration::from_secs(90);

/// How an agent's conversation stood.
#[derive(Clone, Debug)]
struct Left {
    pgid: u32,
    at: Instant,
    /// The same in unix seconds, as the agents' logs have it.
    time: i64,
    requests: u32,
    cost: Option<f64>,
}

struct Back {
    left: Left,
    since: Instant,
    /// What had been typed into the pane by then.
    typed: u32,
}

#[derive(Default)]
pub(super) struct Away {
    left: HashMap<PaneId, Left>,
    back: HashMap<PaneId, Back>,
}

/// What happened since.
#[derive(Debug, PartialEq)]
struct Since {
    replies: u32,
    cost: Option<f64>,
    /// The latest first, as the log has them.
    files: Vec<String>,
}

fn cost(l: &Live) -> Option<f64> {
    l.totals.iter().filter_map(|m| m.cost.map(|c| c.total())).reduce(|a, b| a + b)
}

fn stood(pgid: u32, live: Option<&Live>) -> Left {
    Left { pgid, at: Instant::now(), time: crate::history::now(), requests: live.map_or(0, |l| l.requests), cost: live.and_then(cost) }
}

/// What the conversation has that it hadn't at `left`. Another one by now (it has fewer replies) is told from its start.
fn since(left: &Left, live: &Live) -> Since {
    let (requests, spent) = if live.requests >= left.requests { (left.requests, left.cost.unwrap_or(0.0)) } else { (0, 0.0) };
    Since {
        replies: live.requests - requests,
        cost: cost(live).map(|c| c - spent).filter(|c| *c >= 0.005),
        files: live.changed.iter().zip(&live.changed_at).filter(|(_, &t)| t >= left.time).map(|(f, _)| f.clone()).collect(),
    }
}

/// "12 min", "2 h 5 min".
fn span(secs: u64) -> String {
    match secs / 60 {
        m if m < 60 => format!("{} min", m.max(1)),
        m if m % 60 == 0 => format!("{} h", m / 60),
        m => format!("{} h {} min", m / 60, m % 60),
    }
}

/// How it stands now, in a few words.
fn stands(state: Option<State>, msg: Option<&str>, held: Option<i64>) -> Option<String> {
    let msg = msg.map(str::trim).filter(|m| !m.is_empty());
    let ago = |s: Option<i64>| match s {
        Some(s) if s >= 60 => format!(" {} ago", span(s as u64)),
        Some(_) => " just now".to_string(),
        None => String::new(),
    };
    let with = |head: String| msg.map_or(head.clone(), |m| format!("{head}: {m}"));
    Some(match state? {
        State::Blocked => with("It waits for you".into()),
        State::Done => with(format!("Finished{}", ago(held))),
        State::Error => with(format!("Failed{}", ago(held))),
        State::Working => with("Still working".into()),
        State::Idle => return None,
    })
}

impl STerm {
    /// The panes on screen, when the window has the keyboard.
    fn in_sight(&self, ctx: &egui::Context) -> Vec<PaneId> {
        let mut out = Vec::new();
        // (A screenshot's window may not have it.)
        if ctx.input(|i| i.focused) || self.devshot.is_some() {
            if let Some(t) = self.tab() {
                match t.zoomed {
                    _ if self.stage.review && !self.stage.whole => out.extend(self.stage.beside),
                    Some(z) => out.push(z),
                    None => t.root.leaves(&mut out),
                }
            }
        }
        out
    }

    /// Notes how each agent stands when it goes out of sight, and when it is back.
    pub(super) fn away_tick(&mut self, ctx: &egui::Context) {
        let seen = self.in_sight(ctx);
        let snap = self.sidebar.usage.snapshot();
        let agents: Vec<_> = self.sidebar.agents.iter().filter(|a| a.window.is_none()).map(|a| (a.pane, a.pgid, crate::usage_ui::live_of(snap.as_deref(), &self.sidebar.usage_ui, a).map(|l| stood(a.pgid, Some(l))))).collect();
        self.away.left.retain(|id, l| agents.iter().any(|a| a.0 == *id && a.1 == l.pgid));
        let typed = |id: &PaneId| self.panes.get(id).map_or(0, |p| p.typed());
        self.away.back.retain(|id, b| agents.iter().any(|a| a.0 == *id && a.1 == b.left.pgid) && (typed(id) == b.typed) && b.since.elapsed() < SHOWN);
        for (id, pgid, now) in agents {
            if seen.contains(&id) {
                if let Some(left) = self.away.left.remove(&id).filter(|l| l.at.elapsed() >= AWAY) {
                    self.away.back.insert(id, Back { left, since: Instant::now(), typed: typed(&id) });
                }
            } else {
                // A glance on the way to another tab doesn't count as having been back.
                let glanced = self.away.back.remove(&id).filter(|b| b.since.elapsed() < GLANCE).map(|b| b.left);
                self.away.left.entry(id).or_insert_with(|| glanced.or(now).unwrap_or_else(|| stood(pgid, None)));
            }
        }
    }

    /// Screenshot mode: as if the first agent here had been out of sight for twelve minutes.
    pub(super) fn away_demo(&mut self) {
        if let Some(a) = self.sidebar.agents.iter().find(|a| a.window.is_none()) {
            let left = Left { pgid: a.pgid, at: Instant::now().checked_sub(Duration::from_secs(740)).unwrap_or_else(Instant::now), time: crate::history::now() - 740, requests: 3, cost: Some(2.9) };
            self.away.back.insert(a.pane, Back { left, since: Instant::now(), typed: self.panes.get(&a.pane).map_or(0, |p| p.typed()) });
        }
    }

    /// The lines, in the panes on screen.
    pub(super) fn away_ui(&mut self, ctx: &egui::Context) {
        self.away_tick(ctx);
        if !self.config.away_notes || self.modal_open() || self.away.back.is_empty() {
            return;
        }
        let (look, theme) = (self.look.clone(), self.theme.clone());
        let snap = self.sidebar.usage.snapshot();
        let now = crate::history::now();
        let (mut acts, mut close, mut all) = (Vec::new(), Vec::new(), None);
        for (id, rect) in self.rects.clone() {
            let (Some(back), Some(a)) = (self.away.back.get(&id), self.sidebar.agents.iter().find(|a| a.window.is_none() && a.pane == id)) else { continue };
            if self.search.open && self.search.pane == Some(id) || rect.width() < 320.0 || rect.height() < 220.0 {
                continue;
            }
            let live = crate::usage_ui::live_of(snap.as_deref(), &self.sidebar.usage_ui, a);
            let what = live.map(|l| since(&back.left, l)).filter(|w| w.replies > 0 || !w.files.is_empty());
            let changed_state = matches!(a.state, Some(State::Done | State::Error)) && a.since.is_some_and(|s| s >= back.left.time);
            // Nothing happened: nothing to tell.
            if what.is_none() && !changed_state {
                continue;
            }
            // (What it asks is on its screen and in the roster, with the answers.)
            let says = stands(a.state, a.msg.as_deref().filter(|_| a.state != Some(State::Blocked)), a.since.map(|s| now - s));
            let mut facts = Vec::new();
            if let Some(w) = &what {
                if w.replies > 0 {
                    facts.push(format!("{} repl{}", w.replies, if w.replies == 1 { "y" } else { "ies" }));
                }
                facts.extend(w.cost.and_then(|c| crate::usage_ui::Spend::of(&live?.totals).amount(c)));
            }
            let files = what.map(|w| w.files).unwrap_or_default();
            let away = back.since.duration_since(back.left.at).as_secs();
            let (act, x) = line(ctx, &look, &theme, id, rect, self.stage.header, a.tool, away, says.as_deref(), a.state, &facts, &files);
            if x || act.is_some() {
                close.push(id);
            }
            match act {
                Some(Pick::File(f)) => acts.push(UiAction::ViewAt(f.into(), None)),
                Some(Pick::All) => all = Some((id, a.pgid)),
                None => {}
            }
        }
        for id in close {
            self.away.back.remove(&id);
        }
        // (The panel shows the project of the pane with the focus.)
        if let Some((id, pgid)) = all {
            self.focus_pane(id);
            self.sidebar.back_to(self.focused_cwd());
            self.sidebar.show_changes_of(pgid);
        }
        self.run_sidebar_actions(ctx, acts);
    }
}

enum Pick {
    File(String),
    All,
}

/// One line along the top of the pane, under its header (`top`): the least of what the agent printed is covered. A narrow pane
/// takes a second line for the figures and the files.
#[allow(clippy::too_many_arguments)]
fn line(ctx: &egui::Context, look: &Look, theme: &crate::theme::Theme, id: PaneId, pane: Rect, top: f32, tool: &str, away: u64, says: Option<&str>, state: Option<State>, facts: &[String], files: &[String]) -> (Option<Pick>, bool) {
    let (mut pick, mut close) = (None, false);
    let r = Rect::from_min_size(pos2(pane.min.x + 8.0, pane.min.y + top + 6.0), vec2(pane.width() - 16.0, 36.0));
    let two = r.width() < 640.0 && !(facts.is_empty() && files.is_empty());
    let aid = Id::new(("s-term-away", id));
    egui::Area::new(aid).order(egui::Order::Middle).fixed_pos(r.min).show(ctx, |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(r.width(), if two { 66.0 } else { 36.0 }), egui::Sense::hover());
        let p = ui.painter().clone();
        crate::glass::float(&p, r, 10.0, theme.elevated, theme);
        let y = r.min.y + 18.0;
        let xr = Rect::from_center_size(pos2(r.max.x - 18.0, y), vec2(22.0, 22.0));
        let x = ui.interact(xr, aid.with("x"), CLICK);
        x.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close"));
        if x.hovered() {
            p.rect_filled(xr, 6.0, look.raised2);
        }
        icons::draw(&p, Icon::Close, icons::center_rect(xr.center(), 12.0), if x.hovered() { look.ink1 } else { look.ink3 });
        close = x.on_hover_text("Close (typing here closes it too)").clicked();
        // ---- the files and the figures: from the right end back, or on the second line
        let font = look::ui(12.0, W::Medium);
        let wide = |s: &str, f: &egui::FontId| p.layout_no_wrap(s.to_string(), f.clone(), look.ink1).size().x;
        let facts = facts.join("  ·  ");
        let facts_w = if facts.is_empty() { 0.0 } else { wide(&facts, &look::ui(12.0, W::Regular)) + 14.0 };
        let all = if files.len() == 1 { files[0].rsplit('/').next().unwrap_or(&files[0]).to_string() } else { format!("All {} changes", files.len()) };
        let mut chips: Vec<(String, f32, Option<&String>)> = Vec::new();
        if !files.is_empty() {
            chips.push((all.clone(), (wide(&all, &font) + 20.0).min(200.0), files.first().filter(|_| files.len() == 1)));
            // (Names too, as many as there is room for.)
            let mut room = if two { r.width() - 32.0 - facts_w } else { r.width() * 0.45 - facts_w } - chips[0].1;
            for f in files.iter().filter(|_| files.len() > 1) {
                let name = f.rsplit('/').next().unwrap_or(f).to_string();
                let w = (wide(&name, &font) + 20.0).min(180.0);
                room -= w + 6.0;
                if room < 0.0 {
                    break;
                }
                chips.insert(chips.len() - 1, (name, w, Some(f)));
            }
        }
        let chips_w: f32 = chips.iter().map(|c| c.1 + 6.0).sum();
        let (mut at, cy) = if two { (r.min.x + 14.0, y + 28.0) } else { (xr.min.x - 6.0 - chips_w - facts_w, y) };
        let end = if two { xr.min.x } else { at } - 12.0;
        if facts_w > 0.0 {
            look::text_cut(&p, pos2(at, cy), &facts, look::ui(12.0, W::Regular), look.ink3, facts_w);
            at += facts_w;
        }
        for (i, (name, w, file)) in chips.iter().enumerate() {
            let c = Rect::from_min_size(pos2(at, cy - 12.0), vec2(*w, 24.0));
            let resp = ui.interact(c, aid.with(("chip", i)), CLICK);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
            p.rect(c, 7.0, if resp.hovered() { look.line } else { look.raised2 }, Stroke::NONE);
            look::text_cut(&p, pos2(c.min.x + 10.0, cy), name, font.clone(), if resp.hovered() { look.ink1 } else { look.ink2 }, w - 18.0);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(file.map_or("Shows them in Review", |f| f.as_str())).clicked() {
                pick = Some(file.map_or(Pick::All, |f| Pick::File(f.clone())));
            }
            at += w + 6.0;
        }
        // ---- how long, and how it stands
        crate::usage_ui::tool_glyph(tool, &p, pos2(r.min.x + 18.0, y), 6.0, look.ink2, 1.0);
        let from = look::text_cut(&p, pos2(r.min.x + 34.0, y), &format!("Away {}", span(away)), look::ui(12.5, W::Regular), look.ink3, end - r.min.x - 34.0).max.x + 12.0;
        if let Some(s) = says.filter(|_| end - from > 40.0) {
            let ink = if state == Some(State::Error) { look.bad } else { look.ink1 };
            let got = look::text_cut(&p, pos2(from, y), s.lines().next().unwrap_or(s), look::ui(13.0, W::Medium), ink, end - from);
            ui.interact(got, aid.with("says"), egui::Sense::hover()).on_hover_text(s);
        }
    });
    (pick, close)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(requests: u32, dollars: f64, files: &[(&str, i64)]) -> Live {
        let totals = vec![crate::usage::ModelTotal { model: "claude-opus-5-5".into(), input: 1, requests: requests as _, cost: Some(crate::pricing::Cost { input: dollars, ..Default::default() }), ..Default::default() }];
        Live { label: String::new(), model: "claude-opus-5-5".into(), context_tokens: 0, context_size: None, context_pct: None, last_ts: 0, requests, totals, here: false, changed: files.iter().map(|f| f.0.to_string()).collect(), changed_at: files.iter().map(|f| f.1).collect(), step: None }
    }

    #[test]
    fn only_what_happened_since_is_told() {
        let left = Left { pgid: 1, at: Instant::now(), time: 1000, requests: 10, cost: Some(2.0) };
        let w = since(&left, &live(14, 2.5, &[("/p/b.rs", 1200), ("/p/a.rs", 1000), ("/p/old.rs", 900)]));
        assert_eq!((w.replies, w.files), (4, vec!["/p/b.rs".to_string(), "/p/a.rs".into()]));
        assert!((w.cost.unwrap() - 0.5).abs() < 1e-9);
        assert_eq!(since(&left, &live(10, 2.0, &[])), Since { replies: 0, cost: None, files: vec![] });
        // Another conversation since (`/clear`): all of it is new.
        assert_eq!(since(&left, &live(3, 0.3, &[])), Since { replies: 3, cost: Some(0.3), files: vec![] });
    }

    #[test]
    fn it_says_how_the_agent_stands() {
        assert_eq!(stands(Some(State::Done), Some("All tests pass"), Some(200)).unwrap(), "Finished 3 min ago: All tests pass");
        assert_eq!(stands(Some(State::Done), None, Some(5)).unwrap(), "Finished just now");
        assert_eq!(stands(Some(State::Blocked), Some("Allow Bash(ls)?"), Some(5)).unwrap(), "It waits for you: Allow Bash(ls)?");
        assert_eq!(stands(Some(State::Working), Some(" "), None).unwrap(), "Still working");
        assert_eq!([61, 3600, 7500].map(span), ["1 min", "1 h", "2 h 5 min"]);
        assert_eq!((stands(Some(State::Idle), None, None), stands(None, Some("x"), None)), (None, None));
    }
}
