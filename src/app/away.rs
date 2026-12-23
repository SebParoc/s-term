//! What an agent did while its pane was out of sight: a small card in the pane when the user comes back to it, with how
//! long that was, how it stands (what it asks, what it finished), its replies, their cost and the files it edited. Out of
//! sight is another tab, or a window without the keyboard. It goes with the first key typed there. Off with
//! `Config::away_notes`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Id, Rect, Stroke};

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
/// How long the card stays, for one who only reads.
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

    /// The cards, in the panes on screen.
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
            let (act, x) = card(ctx, &look, &theme, id, rect, a.tool, away, says.as_deref(), a.state, &facts, &files);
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
            self.sidebar.show_changes_of(pgid);
        }
        self.run_sidebar_actions(ctx, acts);
    }
}

enum Pick {
    File(String),
    All,
}

#[allow(clippy::too_many_arguments)]
fn card(ctx: &egui::Context, look: &Look, theme: &crate::theme::Theme, id: PaneId, pane: Rect, tool: &str, away: u64, says: Option<&str>, state: Option<State>, facts: &[String], files: &[String]) -> (Option<Pick>, bool) {
    let (mut pick, mut close) = (None, false);
    let w = (pane.width() - 32.0).min(360.0);
    let aid = Id::new(("s-term-away", id));
    egui::Area::new(aid).order(egui::Order::Middle).pivot(Align2::RIGHT_TOP).fixed_pos(pos2(pane.max.x - 16.0, pane.min.y + 44.0)).show(ctx, |ui| {
        crate::glass::frame(ui, theme, 14.0, theme.elevated, crate::glass::Lift::High, egui::Margin { left: 14.0, right: 10.0, top: 10.0, bottom: 12.0 }, |ui| {
            ui.set_width(w - 24.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let (r, _) = ui.allocate_exact_size(vec2(w - 24.0, 24.0), egui::Sense::hover());
            let p = ui.painter().clone();
            crate::usage_ui::tool_glyph(tool, &p, pos2(r.min.x + 8.0, r.center().y), 6.0, look.ink2, 1.0);
            look::text_cut(&p, pos2(r.min.x + 26.0, r.center().y), &format!("While you were away · {}", span(away)), look::ui(12.5, W::Medium), look.ink2, r.width() - 56.0);
            let xr = Rect::from_center_size(pos2(r.max.x - 10.0, r.center().y), vec2(22.0, 22.0));
            let x = ui.interact(xr, aid.with("x"), CLICK);
            x.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close"));
            if x.hovered() {
                p.rect_filled(xr, 6.0, look.raised2);
            }
            icons::draw(&p, Icon::Close, icons::center_rect(xr.center(), 12.0), if x.hovered() { look.ink1 } else { look.ink3 });
            close = x.on_hover_text("Close (typing here closes it too)").clicked();
            if let Some(s) = says {
                ui.add_space(6.0);
                let ink = match state {
                    Some(State::Error) => look.bad,
                    _ => look.ink1,
                };
                let mut job = egui::text::LayoutJob::simple(s.to_string(), look::ui(13.5, W::Medium), ink, w - 28.0);
                job.wrap.max_rows = 3;
                job.wrap.overflow_character = Some('…');
                let g = p.layout_job(job);
                let (r, _) = ui.allocate_exact_size(vec2(w - 24.0, g.size().y), egui::Sense::hover());
                p.galley(r.min, g, ink);
            }
            if !facts.is_empty() {
                ui.add_space(6.0);
                let (r, _) = ui.allocate_exact_size(vec2(w - 24.0, 18.0), egui::Sense::hover());
                look::text_cut(&p, pos2(r.min.x, r.center().y), &facts.join("  ·  "), look::ui(12.0, W::Regular), look.ink3, r.width());
            }
            if !files.is_empty() {
                ui.add_space(8.0);
                // The names, as many as there is room for, then all of them at once.
                let font = look::ui(12.0, W::Medium);
                let (r, _) = ui.allocate_exact_size(vec2(w - 24.0, 26.0), egui::Sense::hover());
                let all = format!("All {} changes", files.len());
                let all_w = p.layout_no_wrap(all.clone(), font.clone(), look.ink1).size().x + 20.0;
                let mut x = r.min.x;
                let chip = |ui: &egui::Ui, r: Rect, s: &str, tip: &str, id: Id| {
                    let resp = ui.interact(r, id, CLICK);
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, s));
                    p.rect(r, 7.0, if resp.hovered() { look.line } else { look.raised2 }, Stroke::NONE);
                    look::text_cut(&p, pos2(r.min.x + 10.0, r.center().y), s, look::ui(12.0, W::Medium), if resp.hovered() { look.ink1 } else { look.ink2 }, r.width() - 18.0);
                    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
                };
                for (i, f) in files.iter().enumerate() {
                    let name = f.rsplit('/').next().unwrap_or(f);
                    let cw = (p.layout_no_wrap(name.to_string(), font.clone(), look.ink1).size().x + 20.0).min(180.0);
                    if x + cw + all_w + 6.0 > r.max.x {
                        break;
                    }
                    if chip(ui, Rect::from_min_size(pos2(x, r.min.y), vec2(cw, 26.0)), name, f, aid.with(("file", i))) {
                        pick = Some(Pick::File(f.clone()));
                    }
                    x += cw + 6.0;
                }
                if chip(ui, Rect::from_min_size(pos2(x, r.min.y), vec2(all_w, 26.0)), &all, "Shows them in Review", aid.with("all")) {
                    pick = Some(Pick::All);
                }
            }
        });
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
