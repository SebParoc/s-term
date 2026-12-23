//! The roster: the window's left column, which says who is doing what and what waits for the user, each once. Its head
//! (the mark, the name, and how many agents need the user); the sessions in tab order, a row per pane under a heading that
//! says where they work: an agent as a live row (a tile in its colour, what it does, since when, what it has changed), a
//! shell as a short one (what it runs, or ran last). An agent that needs the user has no second place: its row, where it
//! stands, takes the warning's tint and its question, and opens into a card with the answers while there is room
//! (`opened`). Then the agents in other windows. "New session", which files dropped on open tabs at, and "New branch"
//! stay in view under the list, over a foot with the plan, today's cost and the gear. Under `NARROW` it is a rail of
//! icons. Its container is in `regions.rs`.

use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, Id, Pos2, Rect, Stroke};

use super::chrome::Act;
use super::ident::{tool_name, Edits};
use super::look::{self, Kind, Look, W};
use super::{STerm, CLICK};
use crate::icons::{self, Icon};
use crate::pane::PaneId;
use crate::sidebar::Tab as View;
use crate::status::State;
use crate::usage_ui::{tool_glyph, AgentPane};

/// The roster's width, and the rail's under `NARROW`.
pub(super) const ROSTER_W: f32 = 272.0;
pub(super) const RAIL_W: f32 = 56.0;
/// Windows narrower than this get the rail.
pub(super) const NARROW: f32 = 1180.0;
/// The rows' left and right edges inside the roster, and the overlines' left edge.
const EDGE: f32 = 12.0;
const TEXT: f32 = 24.0;
/// An agent's row (and a card that isn't open: the same, so nothing moves when an agent begins to wait), a shell's, and
/// what is between two.
const LIVE_H: f32 = 44.0;
const ROW_H: f32 = 30.0;
const GAP: f32 = 3.0;
/// A heading, and the space over it.
const HEAD_H: f32 = 22.0;
const HEAD_GAP: f32 = 10.0;
/// "New session" and "New branch", under the list.
const NEW_H: f32 = 34.0;
const FOOT_H: f32 = 116.0;
/// An agent's tile, its middle from the row's left edge, and where the rows' text begins.
const TILE: f32 = 28.0;
const TILE_X: f32 = 22.0;
const NAME_X: f32 = 46.0;
/// The ink on a tile: it reads on every `agent_hue`.
const TILE_INK: Color32 = Color32::from_rgb(0x10, 0x12, 0x18);

/// A row, in whichever window (None: this one).
type Key = (Option<u32>, PaneId);

/// One pane (or an agent in another window), as a row.
struct Row {
    window: Option<u32>,
    pane: PaneId,
    name: String,
    /// An agent: its tool and colour, what it does.
    agent: Option<Live>,
    /// Where it works ("s-term ⎇ fix-meter", "~/code"), for the tooltip.
    place: Option<String>,
    /// A shell: what tells it from the others beside its name (`shell_labels`), and the icon (a launcher's run, a
    /// broadcasting tab).
    aside: Option<String>,
    icon: Icon,
    /// A shell whose command has run for a moment, and one named by the command it ran last.
    running: bool,
    was: bool,
    /// It waits at its prompt, whatever it is named by.
    idle: bool,
    focused: bool,
    /// An unseen event there (a bell, a command that ended): its colour.
    attention: Option<Color32>,
    /// Another pane of its tab is maximized over it.
    hidden: bool,
}

struct Live {
    tool: &'static str,
    pgid: u32,
    hue: Color32,
    state: Option<State>,
    /// What it does, for how long, and in which ink.
    say: String,
    time: Option<String>,
    ink: Color32,
    cost: Option<String>,
    edits: Option<Edits>,
    ask: Option<Ask>,
}

/// What an agent needs the user for: it waits on a question, or failed while they weren't looking.
struct Ask {
    said: String,
    failed: bool,
    menu: Option<crate::ctl::Menu>,
    since: Option<i64>,
}

/// A tab's rows (or the other windows'), and the heading over them.
struct Group {
    tab: Option<usize>,
    name: String,
    /// Where a tab with a name of its own works.
    sub: Option<String>,
    /// Under the heading of the tab before it: they work in the same place. And the tab after it is under this one's.
    joined: bool,
    shared: bool,
    broadcast: bool,
    rows: Vec<Row>,
}

/// What drawing the list finds out, for what is done after it.
#[derive(Default)]
struct Found {
    /// The rows of the agents that need the user, on the screen.
    asking: Vec<Rect>,
    /// A click on what an agent changed.
    changes: Option<(PaneId, u32)>,
    /// The closed card the pointer has rested on.
    rested: Option<Key>,
}

/// The foot: the plan's 5-hour use and when it resets (or, with no limits known, the tool's tokens), the week's use and
/// the focused agent's context, what today has cost, and the lines of its tooltip.
#[derive(Clone, Default)]
pub(super) struct Foot {
    pub plan: Option<(f32, Option<i64>)>,
    pub week: Option<f32>,
    pub context: Option<f32>,
    /// The tool and its tokens in the last 5 hours, when it has no limits.
    pub tokens: Option<(&'static str, u64)>,
    /// What today has cost, as `usage_ui::Spend::today` tells it: the figure and the words after it.
    pub today: Option<(String, &'static str)>,
    pub tip: Vec<String>,
}

/// "1:20", "14:12", "1h 02m": how long, as a clock.
fn clock(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3600 { format!("{}h {:02}m", s / 3600, (s % 3600) / 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// "6m", "2h": how long ago, in as little room as there is beside a name.
fn ago(secs: i64) -> String {
    match secs.max(0) {
        0..=59 => "now".into(),
        s @ 60..=3599 => format!("{}m", s / 60),
        s @ 3600..=86399 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

/// "Tue 12:00": a local day and time.
fn weekday_time(ts: i64) -> String {
    let local = ts + crate::usage::local_offset(ts);
    let day = local.div_euclid(86400);
    // 1970-01-01 was a Thursday.
    let wd = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][(day + 3).rem_euclid(7) as usize];
    let s = local.rem_euclid(86400);
    format!("{wd} {:02}:{:02}", s / 3600, (s % 3600) / 60)
}

/// What an agent's row says it does (what it says itself, or its state in a word), since when, and in which ink.
fn caption(look: &Look, tool: &str, state: Option<State>, msg: Option<&str>, since: Option<i64>, now: i64) -> (String, Option<String>, Color32) {
    let msg = msg.map(str::trim).filter(|m| !m.is_empty());
    let held = since.map(|t| now - t);
    let with = |head: &str| msg.map_or(head.to_string(), |m| format!("{head} · {m}"));
    match state {
        Some(State::Blocked) => (msg.unwrap_or("Waits for you").to_string(), held.map(clock), look.warn),
        Some(State::Working) => (msg.unwrap_or("Working").to_string(), held.map(clock), look.ink2),
        Some(State::Done) => (with("Done"), held.map(ago), look.ink2),
        Some(State::Error) => (with("Failed"), held.map(ago), look.bad),
        _ => (if held.is_some() { "Idle" } else { tool_name(tool) }.to_string(), held.map(ago), look.ink2),
    }
}

/// What an agent needs the user for, if anything.
fn asks(a: &AgentPane) -> Option<Ask> {
    use crate::status::Wait;
    let failed = match a.state {
        Some(State::Blocked) => false,
        Some(State::Error) if a.unseen => true,
        _ => return None,
    };
    // Buttons only for a menu whose question is on the screen, and then the card says that question.
    let menu = a.menu.clone().filter(|m| a.window.is_none() && !failed && !m.question.is_empty());
    let said = menu.as_ref().map(|m| crate::ctl::shown_question(a.msg.as_deref(), m)).or_else(|| a.msg.clone()).filter(|m| !m.trim().is_empty()).unwrap_or_else(|| {
        let what = match (failed, a.wait) {
            (true, _) => "Stopped with an error",
            (_, Some(Wait::Permission)) => "Asks for permission",
            (_, Some(Wait::Question)) => "Asks you a question",
            (_, Some(Wait::Auth)) => "Asks you to sign in",
            _ => "Waits for you",
        };
        what.to_string()
    });
    Some(Ask { said, failed, menu, since: a.since })
}

/// Which of the agents that need the user stand open, with the whole question and the answers. `order` is who comes first, and
/// how much taller than its row each card is: they open in turn while there is `room`, the first whatever the room.
/// Those in `kept` stay open (nothing closes, and so nothing moves up, under the pointer).
fn opened(order: &[(Key, f32)], mut room: f32, kept: &[Key]) -> Vec<Key> {
    let mut out: Vec<Key> = Vec::new();
    for (k, extra) in order.iter().filter(|(k, _)| kept.contains(k)) {
        out.push(*k);
        room -= extra;
    }
    for (k, extra) in order.iter().filter(|(k, _)| !kept.contains(k)) {
        if !out.is_empty() && *extra > room {
            break;
        }
        out.push(*k);
        room -= extra;
    }
    out
}

/// A tab as its heading needs it: a name of its own (the user's, a launcher's), and where it works, as shown and as told
/// apart from other places.
struct Works {
    own: Option<String>,
    place: String,
    at: String,
}

/// The heading of each tab, in tab order: its name and, for one with a name of its own, where it works. None for a tab that works
/// where the one before it does: they share a heading, so no two read "main" and "main 2".
fn headings(tabs: &[Works]) -> Vec<Option<(String, Option<String>)>> {
    let mut last: Option<&str> = None;
    let mut out = Vec::new();
    for t in tabs {
        out.push(match &t.own {
            Some(own) => {
                last = None;
                Some((own.clone(), Some(t.place.clone()).filter(|p| !p.is_empty() && p != own)))
            }
            None if last == Some(t.at.as_str()) => None,
            None => {
                last = Some(t.at.as_str());
                Some((t.place.clone(), None))
            }
        });
    }
    out
}

/// A shell as its label needs it: what it runs or ran last (None when nothing was seen to run), its folder ("~/code"),
/// the shell's own name, and whether its heading already says where it is.
struct Shell {
    pane: PaneId,
    ran: Option<String>,
    place: String,
    shell: String,
    home: bool,
}

/// What each shell's row reads: its command, else its folder; and beside it where it is, unless the heading says so. Those
/// that would read the same get a number, by age, so it stays while they live.
fn shell_labels(shells: &[Shell]) -> Vec<(String, Option<String>)> {
    let name = |s: &Shell| s.ran.clone().unwrap_or_else(|| s.place.rsplit('/').find(|p| !p.is_empty()).unwrap_or("/").to_string());
    shells.iter().map(|s| {
        let mine = name(s);
        let same: Vec<PaneId> = shells.iter().filter(|o| o.place == s.place && name(o) == mine).map(|o| o.pane).collect();
        let aside = if same.len() > 1 {
            Some(format!("shell {}", 1 + same.iter().filter(|&&p| p < s.pane).count()))
        } else if s.ran.is_none() {
            Some(s.shell.clone())
        } else {
            Some(s.place.clone()).filter(|_| !s.home)
        };
        (mine, aside)
    }).collect()
}

/// What an agent changed, for its row: "+120" and "−8", or "3 files" when the lines aren't known.
fn figure(e: &Edits) -> (Option<String>, Option<String>, Option<String>) {
    let short = |n: u32| if n < 10_000 { n.to_string() } else { format!("{}k", n / 1000) };
    match e.lines {
        _ if e.files == 0 => (None, None, None),
        Some((a, d)) if a + d > 0 => (Some(a).filter(|a| *a > 0).map(|a| format!("+{}", short(a))), Some(d).filter(|d| *d > 0).map(|d| format!("−{}", short(d))), None),
        _ => (None, None, Some(files(e.files))),
    }
}

fn files(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

/// The same in words, for a tooltip.
fn changed_words(e: &Edits) -> Option<String> {
    match e.lines {
        _ if e.files == 0 => None,
        Some((a, d)) => Some(format!("+{a} −{d} in {} it edited, not committed yet", files(e.files))),
        None => Some(format!("Edited {}", files(e.files))),
    }
}

/// What the rail's agents wear beside their colour when several run the same tool: each one's initial, or its number among them
/// when two begin alike. `who` is each agent's tool and name, in order.
fn rail_tags(who: &[(&str, &str)]) -> Vec<Option<String>> {
    let initial = |name: &str| name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    who.iter().enumerate().map(|(i, (tool, name))| {
        let same: Vec<usize> = (0..who.len()).filter(|&j| who[j].0 == *tool).collect();
        let mine = initial(name);
        match same.len() {
            1 => None,
            _ if !mine.is_empty() && same.iter().all(|&j| j == i || initial(who[j].1) != mine) => Some(mine),
            _ => same.iter().position(|&j| j == i).map(|n| (n + 1).to_string()),
        }
    }).collect()
}

/// An agent's tile: its colour, worn whole so that it is told from the others across the desk, with its tool's glyph in dark
/// ink. An idle agent's is dimmed, the glyph in its colour. The glyphs are pixel art, drawn at whole pixels: these sizes
/// are the ones that leave them air. `tag` is a letter under the glyph.
fn tile(p: &egui::Painter, look: &Look, a: &Live, c: Pos2, d: f32, tag: Option<&str>) {
    let quiet = a.ask.is_none() && matches!(a.state, None | Some(State::Idle));
    let (fill, ink) = if quiet { (crate::theme::lerp_color(look.frame, a.hue, 0.28), a.hue) } else { (a.hue, TILE_INK) };
    p.rect_filled(Rect::from_center_size(c, vec2(d, d)), 8.0, fill);
    let r = if a.tool == "codex" { 7.5 } else { 5.0 };
    tool_glyph(a.tool, p, c - vec2(0.0, if tag.is_some() { 5.0 } else { 0.0 }), r, ink, 0.0);
    if let Some(t) = tag {
        p.text(c + vec2(0.0, 7.5), Align2::CENTER_CENTER, t, look::ui(11.0, W::SemiBold), ink);
    }
}

/// A card's parts when it is open: its question laid out, its answers and the lines they flow into, and how high it is.
struct Open {
    q: Arc<egui::Galley>,
    labels: Vec<String>,
    widths: Vec<f32>,
    lines: Vec<Vec<usize>>,
    h: f32,
}

/// The room for a card's question and answers.
const SPAN: f32 = ROSTER_W - 2.0 * EDGE - NAME_X - 10.0;

fn open_card(p: &egui::Painter, look: &Look, c: &Ask) -> Open {
    // The question, up to three lines.
    let mut job = egui::text::LayoutJob::simple(c.said.clone(), look::mono(12.0), if c.failed { look.bad } else { look.warn }, SPAN);
    job.wrap.max_rows = 3;
    job.wrap.overflow_character = Some('…');
    let q = p.layout_job(job);
    // The answers: the first (allow) and the last (deny) side by side, the others after them, flowing onto more lines
    // when they don't fit.
    let labels: Vec<String> = c.menu.as_ref().map(|m| m.options.iter().map(|o| crate::ctl::answer_label(o)).collect()).unwrap_or_default();
    let widths: Vec<f32> = labels.iter().map(|l| look::button_w(p, l, 24.0)).collect();
    let n = labels.len();
    let order: Vec<usize> = if n > 2 { [0, n - 1].into_iter().chain(1..n - 1).collect() } else { (0..n).collect() };
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut used = f32::INFINITY;
    for &i in &order {
        if used + 6.0 + widths[i] > SPAN {
            lines.push(Vec::new());
            used = -6.0;
        }
        used += 6.0 + widths[i];
        if let Some(l) = lines.last_mut() {
            l.push(i);
        }
    }
    let buttons = if lines.is_empty() { 0.0 } else { 8.0 + lines.len() as f32 * 24.0 + (lines.len() - 1) as f32 * 6.0 };
    let h = (Q_TOP + q.size().y + buttons + 10.0).max(LIVE_H);
    Open { q, labels, widths, lines, h }
}

/// Where a card's question begins: on the line where a row says what its agent does.
const Q_TOP: f32 = 23.0;

/// How long a card takes to open, and how long it must stand still before its answers take a click.
const OPEN_S: f32 = 0.22;
const SETTLE_S: f64 = 0.5;
/// How long the pointer rests on a closed card before it opens.
const REST_S: f64 = 0.25;

/// An agent's row on screen, kept in egui's memory under its id: when it was last drawn, where and how high it was, since when
/// it has stood so, and how high its card was when open.
#[derive(Clone, Copy)]
struct Life {
    seen: f64,
    y: f32,
    h: f32,
    still: f64,
    full: f32,
}

impl Life {
    /// Drawn at `now`, at `y` and `h` high. A row that wasn't there a moment ago is new.
    fn drawn(self, now: f64, y: f32, h: f32) -> Self {
        let moved = now - self.seen > 0.5 || (self.y - y).abs() > 0.5 || (self.h - h).abs() > 0.5;
        Self { seen: now, y, h, still: if moved { now } else { self.still }, ..self }
    }

    /// It has stood still long enough to take a click on an answer: one meant for what was there before is dropped.
    fn settled(&self, now: f64) -> bool {
        now - self.still >= SETTLE_S
    }
}

/// Easing out, from 0 to 1.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// The amber words that say how many agents need the user, and how wide they are.
const PILL_H: f32 = 22.0;

fn pill_w(p: &egui::Painter, words: &str) -> f32 {
    p.layout_no_wrap(words.to_string(), look::ui(12.0, W::SemiBold), Color32::WHITE).size().x + 20.0
}

fn pill(ui: &mut egui::Ui, look: &Look, r: Rect, words: &str, id: Id) -> egui::Response {
    let resp = ui.interact(r, id, CLICK);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, words));
    let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
    let p = ui.painter();
    p.rect_filled(r, PILL_H / 2.0, crate::theme::lerp_color(look.warn, Color32::WHITE, 0.25 * hot));
    p.text(r.center(), Align2::CENTER_CENTER, words, look::ui(12.0, W::SemiBold), look.on_warn);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// `r` from the colour `top` to the colour `bottom`.
fn fade(p: &egui::Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut m = egui::Mesh::default();
    for (y, c) in [(r.min.y, top), (r.max.y, bottom)] {
        m.colored_vertex(pos2(r.min.x, y), c);
        m.colored_vertex(pos2(r.max.x, y), c);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(1, 2, 3);
    p.add(egui::Shape::mesh(m));
}

impl Row {
    /// Its tooltip: who and where, what it does or asks in full, what it changed and cost, and what a click does.
    fn tip(&self) -> String {
        let mut tip = if self.was { format!("Last: {}", self.name) } else { self.name.clone() };
        if let Some(pl) = &self.place {
            tip.push_str(&format!("  ·  {pl}"));
        }
        if self.hidden {
            tip.push_str("  ·  behind the maximized pane");
        }
        if let Some(a) = &self.agent {
            let time = a.time.as_ref().map(|t| format!("  ·  {t}")).unwrap_or_default();
            tip.push_str(&format!("\n{}{time}", a.ask.as_ref().map_or(&a.say, |c| &c.said)));
            if let Some(c) = a.edits.as_ref().and_then(changed_words) {
                tip.push_str(&format!("\n{c}"));
            }
        }
        tip.push_str(if self.window.is_some() { "\nClick to go to it in its window" } else { "\nClick to go to this pane" });
        tip
    }
}

impl STerm {
    /// An agent as its row says it.
    fn live_row(&self, look: &Look, a: &AgentPane, hue: Color32, usage: Option<&crate::usage::Snapshot>, now: i64) -> Live {
        let (say, time, ink) = caption(look, a.tool, a.state, a.msg.as_deref(), a.since, now);
        let edits = self.idents.edits.get(&a.pgid).copied().filter(|e| e.files > 0);
        Live { tool: a.tool, pgid: a.pgid, hue, state: a.state, say, time, ink, cost: self.sidebar.agent_cost(usage, a), edits, ask: asks(a) }
    }

    /// What the roster shows this frame: a group per tab, then the agents of other windows.
    fn roster_model(&self, look: &Look) -> Vec<Group> {
        let now = crate::history::now();
        let usage = self.sidebar.usage.snapshot();
        let works: Vec<Works> = self.tabs.iter().map(|t| {
            let who = self.idents.by_pane.get(&t.focus);
            let (project, branch, folder) = who.map_or((None, None, None), |w| (w.project.as_deref(), w.branch.as_deref(), w.place.as_deref()));
            let (place, at) = match (project, branch) {
                (Some(p), Some(b)) => (format!("{p} · {b}"), format!("{p} · {b}")),
                (p, _) => (folder.filter(|f| *f == "~").or(p).or(folder).unwrap_or("Shell").to_string(), folder.or(p).unwrap_or_default().to_string()),
            };
            // A tab that types into all its panes has a heading of its own too, with the mark that says so.
            let own = t.custom_title.clone().or_else(|| self.launched(t.focus).map(String::from)).or_else(|| t.broadcast.then(|| place.clone()));
            Works { own, place, at }
        }).collect();
        let heads = headings(&works);
        // The shells' labels are made over all of them: two that read the same are told apart in whichever tabs they are.
        let mut shells = Vec::new();
        for t in &self.tabs {
            let mut ids = Vec::new();
            t.root.leaves(&mut ids);
            for id in ids {
                if let Some(w) = self.idents.by_pane.get(&id).filter(|w| w.tool.is_none()) {
                    let place = w.place.clone().unwrap_or_default();
                    let home = w.project.as_ref().is_some_and(|p| place.rsplit('/').next() == Some(p.as_str()));
                    shells.push(Shell { pane: id, ran: (!w.bare).then(|| w.name.clone()), shell: w.name.clone(), home, place });
                }
            }
        }
        let mut labels: std::collections::HashMap<PaneId, (String, Option<String>)> = shells.iter().map(|s| s.pane).zip(shell_labels(&shells)).collect();
        let mut groups: Vec<Group> = Vec::new();
        for (ti, (t, head)) in self.tabs.iter().zip(heads).enumerate() {
            let mut ids = Vec::new();
            t.root.leaves(&mut ids);
            let launched = self.launched(t.focus).is_some();
            let rows = ids
                .into_iter()
                .filter_map(|id| {
                    let p = self.panes.get(&id)?;
                    let who = self.idents.by_pane.get(&id)?;
                    let agent = self.sidebar.agents.iter().find(|a| a.window.is_none() && a.pane == id).map(|a| self.live_row(look, a, who.hue.unwrap_or(look.accent), usage.as_deref(), now));
                    let focused = ti == self.active && t.focus == id;
                    let icon = if t.broadcast {
                        Icon::Broadcast
                    } else if launched && t.focus == id {
                        Icon::Play
                    } else {
                        Icon::Terminal
                    };
                    let (name, aside) = labels.remove(&id).unwrap_or_else(|| (who.name.clone(), None));
                    Some(Row {
                        window: None,
                        pane: id,
                        name,
                        place: if agent.is_some() { who.where_() } else { who.place.clone() },
                        agent,
                        aside,
                        icon,
                        running: who.run.as_ref().is_some_and(|c| c.running() && c.started.is_some_and(|t| t.elapsed().as_millis() > 900)),
                        was: who.was,
                        idle: who.was || who.bare,
                        focused,
                        attention: p.attention.as_ref().filter(|_| !focused).map(|a| super::chrome::attention_color(a, &self.theme)),
                        hidden: t.zoomed.is_some_and(|z| z != id),
                    })
                })
                .collect();
            let joined = head.is_none();
            let (name, sub) = head.unwrap_or_else(|| (works[ti].place.clone(), None));
            groups.push(Group { tab: Some(ti), name, sub, joined, shared: false, broadcast: t.broadcast, rows });
        }
        for i in 1..groups.len() {
            groups[i - 1].shared = groups[i].joined;
        }
        // The agents of other windows, each with the colour and name its window gives it.
        let others: Vec<Row> = self.sidebar.agents.iter().enumerate().filter(|(_, a)| a.window.is_some()).map(|(j, a)| {
            let hue = crate::theme::agent_hue(&self.theme, a.hue.unwrap_or(a.pane as usize + j));
            let name = Some(a.name.clone()).filter(|n| !n.is_empty()).or_else(|| crate::history::clean_title(&a.title).filter(|t| !["claude", "codex", "agy"].contains(&t.to_lowercase().as_str()))).unwrap_or_else(|| tool_name(a.tool).to_string());
            Row {
                window: a.window,
                pane: a.pane,
                name,
                place: Some(format!("other window · tab {}", a.tab + 1)),
                agent: Some(self.live_row(look, a, hue, usage.as_deref(), now)),
                aside: None,
                icon: Icon::Terminal,
                running: false,
                was: false,
                idle: false,
                focused: false,
                attention: None,
                hidden: false,
            }
        }).collect();
        if !others.is_empty() {
            groups.push(Group { tab: None, name: "Other windows".into(), sub: None, joined: false, shared: false, broadcast: false, rows: others });
        }
        groups
    }

    /// The foot's figures, of the AI tools turned on: the meter of the one in the focused pane (or whichever runs),
    /// and what today has cost.
    fn foot(&self) -> Foot {
        if let Some(f) = &self.foot_demo {
            return f.clone();
        }
        let Some(s) = self.sidebar.usage.snapshot() else { return Foot::default() };
        let cfg = &self.config;
        let fg = self.focused().and_then(|p| p.ai_tool());
        let used = [(cfg.show_claude, &s.claude), (cfg.show_codex, &s.codex), (cfg.show_antigravity, &s.agy)];
        let spend = crate::usage_ui::Spend::of(used.into_iter().filter(|(on, _)| *on).filter_map(|(_, t)| t.windows.get(&crate::usage::Window::Today)).flatten());
        let today = cfg.any_ai_tool().then(|| spend.today());
        let notes = spend.notes();
        match crate::usage_ui::meter(&s, cfg, fg) {
            Some(m) => Foot { plan: m.five_hour.map(|l| (l.pct, l.resets_at)), week: m.week.map(|l| l.pct), context: m.context, tokens: m.tokens.map(|(h5, _)| (m.tool, h5)), today, tip: m.tip.into_iter().chain(notes).collect() },
            None => Foot { today, tip: notes, ..Default::default() },
        }
    }

    /// The roster in `ui.max_rect()` (`ROSTER_W` wide, the window's height). Returns what was clicked, for `apply_acts`.
    pub(super) fn roster(&mut self, ui: &mut egui::Ui) -> Vec<Act> {
        let mut acts = Vec::new();
        let look = self.look.clone();
        let full = ui.max_rect();
        let groups = self.roster_model(&look);
        let turn = self.config.animations.then(|| ui.input(|i| i.time));
        if turn.is_some() && groups.iter().flat_map(|g| &g.rows).any(|r| r.running || r.agent.as_ref().is_some_and(|a| a.state == Some(State::Working))) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }

        // ---- head: the mark and the name, and how many agents need the user; its empty space moves the window like the
        // stage's head
        let head = Rect::from_min_size(full.min, vec2(full.width(), 60.0));
        if !self.config.system_titlebar {
            s_style::shell::title_drag(ui, head, self.frame_resizing);
        }
        let p = ui.painter().clone();
        super::chrome::paint_glyph(&p, self.logo.id(), Rect::from_center_size(pos2(full.min.x + 30.0, full.min.y + 34.0), vec2(28.0, 28.0)), look.ink1);
        look::text(&p, pos2(full.min.x + 54.0, full.min.y + 34.0), Align2::LEFT_CENTER, "S-term", look::display(17.0), look.ink1, -0.1);
        let asking = groups.iter().flat_map(|g| &g.rows).filter(|r| r.agent.as_ref().is_some_and(|a| a.ask.is_some())).count();
        let mut next = false;
        if asking > 0 {
            let words = format!("{asking} need{} you", if asking == 1 { "s" } else { "" });
            let w = pill_w(&p, &words);
            let keys = self.keys_for("next-waiting").map(|k| format!(" ({k})")).unwrap_or_default();
            let r = Rect::from_center_size(pos2(full.max.x - EDGE - 4.0 - w / 2.0, full.min.y + 34.0), vec2(w, PILL_H));
            next = pill(ui, &look, r, &words, Id::new("s-term-roster-asking")).on_hover_text(format!("Go to the agent that has waited longest, then to the next{keys}")).clicked();
        }

        // ---- the foot: plan, today's cost, the gear (the gear alone when the usage is off); over it, always in view, what
        // starts something new
        let foot = Rect::from_min_max(pos2(full.min.x, full.max.y - if self.config.status_bar { FOOT_H } else { 56.0 }), full.max);
        self.roster_foot(ui, &look, foot, &mut acts);
        let new = Rect::from_min_max(pos2(full.min.x + EDGE, foot.min.y - 10.0 - NEW_H), pos2(full.max.x - EDGE, foot.min.y - 10.0));
        self.new_row(ui, &look, new, &mut acts);

        // ---- the list, scrolling between them
        let list = Rect::from_min_max(pos2(full.min.x, full.min.y + 60.0), pos2(full.max.x, new.min.y - 8.0));
        let open = self.open_cards(ui, &look, &groups, list);
        let mut found = Found::default();
        let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(list).layout(egui::Layout::top_down(egui::Align::Min)));
        lui.set_clip_rect(list);
        let out = egui::ScrollArea::vertical().id_salt("s-term-roster").auto_shrink(false).drag_to_scroll(false).show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(4.0);
            for (i, g) in groups.iter().enumerate() {
                self.group(ui, &look, g, i == 0, &open, turn, &mut found, &mut acts);
            }
            ui.add_space(8.0);
        });
        self.list_edges(ui, &look, list, out, &found.asking);

        // ---- the closed card the pointer rests on opens, and stays open until the pointer leaves the list
        if let Some(k) = found.rested {
            let mut open = open;
            open.push(k);
            ui.ctx().data_mut(|d| d.insert_temp(Id::new("s-term-roster-open"), open));
            ui.ctx().request_repaint();
        }
        if let Some((pane, pgid)) = found.changes {
            // (The panel shows the project of the pane with the focus.)
            self.focus_pane(pane);
            self.sidebar.show_changes_of(pgid);
        }
        if next {
            self.next_waiting();
        }
        acts
    }

    /// The cards that stand open this frame (`opened`): the focused pane's first, then who has waited longest, then the
    /// failures, as Ctrl+Shift+J goes round them.
    fn open_cards(&self, ui: &egui::Ui, look: &Look, groups: &[Group], list: Rect) -> Vec<Key> {
        let id = Id::new("s-term-roster-open");
        let mut taken = 12.0;
        let mut order = Vec::new();
        for (i, g) in groups.iter().enumerate() {
            taken += if g.joined { 0.0 } else { HEAD_H + if i == 0 { 0.0 } else { HEAD_GAP } };
            for r in &g.rows {
                taken += GAP + if r.agent.is_some() { LIVE_H } else { ROW_H };
                if let Some(c) = r.agent.as_ref().and_then(|a| a.ask.as_ref()) {
                    order.push(((!r.focused, c.failed, c.since.unwrap_or(i64::MAX)), ((r.window, r.pane), open_card(ui.painter(), look, c).h - LIVE_H)));
                }
            }
        }
        order.sort_by_key(|(rank, _)| *rank);
        let order: Vec<(Key, f32)> = order.into_iter().map(|(_, k)| k).collect();
        let over = ui.ctx().pointer_hover_pos().is_some_and(|p| list.contains(p));
        let kept: Vec<Key> = if over { ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default() } else { Vec::new() };
        let open = opened(&order, list.height() - taken, &kept);
        ui.ctx().data_mut(|d| d.insert_temp(id, open.clone()));
        open
    }

    /// The list's edges: where rows are hidden past one, it fades into a hairline, and says how many of the hidden agents
    /// need the user. A click there brings the nearest into view.
    fn list_edges(&self, ui: &mut egui::Ui, look: &Look, list: Rect, out: egui::scroll_area::ScrollAreaOutput<()>, asking: &[Rect]) {
        let (y, end) = (out.state.offset.y, (out.content_size.y - list.height()).max(0.0));
        let p = ui.painter().with_clip_rect(list);
        let line = |y: f32| p.hline(list.min.x + TEXT..=list.max.x - TEXT, y, Stroke::new(1.0_f32, look.line));
        // (Over glass a fade to the frame's colour would show as a band.)
        let matte = crate::glass::level(ui.ctx()) == crate::glass::Level::Off;
        if y > 1.0 {
            if matte {
                fade(&p, Rect::from_min_size(list.min, vec2(list.width(), 18.0)), look.frame, Color32::TRANSPARENT);
            }
            line(list.min.y + 0.5);
        }
        if y < end - 1.0 {
            if matte {
                fade(&p, Rect::from_min_max(pos2(list.min.x, list.max.y - 18.0), list.max), Color32::TRANSPARENT, look.frame);
            }
            line(list.max.y - 0.5);
        }
        // Out of view: less than its name's line shows.
        let above: Vec<&Rect> = asking.iter().filter(|r| r.min.y + 24.0 < list.min.y).collect();
        let below: Vec<&Rect> = asking.iter().filter(|r| r.min.y + 24.0 > list.max.y).collect();
        let mut to = None;
        for (hidden, up) in [(&above, true), (&below, false)] {
            let near = if up { hidden.iter().max_by(|a, b| a.min.y.total_cmp(&b.min.y)) } else { hidden.iter().min_by(|a, b| a.min.y.total_cmp(&b.min.y)) };
            let Some(near) = near else { continue };
            let n = hidden.len();
            let words = format!("{} {n} need{} you", if up { "↑" } else { "↓" }, if n == 1 { "s" } else { "" });
            let at = pos2(list.center().x, if up { list.min.y + 8.0 + PILL_H / 2.0 } else { list.max.y - 8.0 - PILL_H / 2.0 });
            if pill(ui, look, Rect::from_center_size(at, vec2(pill_w(&p, &words), PILL_H)), &words, Id::new(("s-term-roster-hidden", up))).on_hover_text("Show it").clicked() {
                to = Some(if up { y + near.min.y - list.min.y - 40.0 } else { y + near.max.y - list.max.y + 40.0 });
            }
        }
        if let Some(to) = to {
            let mut state = out.state;
            state.offset.y = to.clamp(0.0, end);
            state.store(ui.ctx(), out.id);
            ui.ctx().request_repaint();
        }
    }

    /// A tab's rows (or the other windows' agents) under their heading, if it has one of its own; a split tab's are tied by
    /// a line at their left.
    #[allow(clippy::too_many_arguments)]
    fn group(&mut self, ui: &mut egui::Ui, look: &Look, g: &Group, first: bool, open: &[Key], turn: Option<f64>, found: &mut Found, acts: &mut Vec<Act>) {
        if !g.joined {
            if !first {
                ui.add_space(HEAD_GAP);
            }
            self.heading(ui, look, g, acts);
        }
        let top = ui.cursor().min;
        for row in &g.rows {
            self.row(ui, look, row, g, open.contains(&(row.window, row.pane)), turn, found, acts);
        }
        if g.tab.is_some() && g.rows.len() > 1 {
            let bottom = ui.cursor().min.y - GAP;
            let x = top.x + EDGE / 2.0;
            ui.painter().line_segment([pos2(x, top.y + 8.0), pos2(x, bottom - 8.0)], Stroke::new(2.0_f32, if g.tab == Some(self.active) { look.ink3 } else { look.line }));
        }
    }

    /// Where the tabs under it work, or a tab's own name and then where. A click shows its tab (the first of several: those
    /// are renamed and closed from their rows).
    fn heading(&mut self, ui: &mut egui::Ui, look: &Look, g: &Group, acts: &mut Vec<Act>) {
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEAD_H), egui::Sense::hover());
        let r = Rect::from_min_size(pos2(slot.min.x + EDGE, slot.min.y), vec2(ROSTER_W - 2.0 * EDGE, HEAD_H));
        let p = ui.painter().clone();
        let (x, cy) = (slot.min.x + TEXT, r.center().y - 1.0);
        let mut end = r.max.x - 4.0;
        if g.broadcast {
            icons::draw(&p, Icon::Broadcast, icons::center_rect(pos2(end - 7.0, cy), 13.0), look.accent);
            end -= 18.0;
        }
        let resp = g.tab.map(|ti| (ti, ui.interact(r, Id::new(("s-term-group", self.tabs.get(ti).map(|t| t.id))), CLICK)));
        let hot = resp.as_ref().map_or(0.0, |(_, resp)| ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1));
        let nr = look::overline(&p, pos2(x, cy), &g.name, crate::theme::lerp_color(look.ink3, look.ink2, hot), end - x);
        if let Some(sub) = g.sub.as_ref().filter(|_| end - nr.max.x > 56.0) {
            look::text_cut(&p, pos2(nr.max.x + 8.0, cy), sub, look::ui(11.5, W::Regular), look.ink3, end - nr.max.x - 8.0);
        }
        let Some((ti, resp)) = resp else { return };
        if g.shared {
            if resp.on_hover_text(format!("{}  ·  Click to go to the first tab here", g.name)).clicked() {
                acts.push(Act::Select(ti));
            }
            return;
        }
        let keys = if ti < 9 { format!("  ·  Alt+{}", ti + 1) } else { String::new() };
        let sub = g.sub.as_ref().map(|s| format!("  ·  {s}")).unwrap_or_default();
        let resp = resp.on_hover_text(format!("{}{sub}{keys}  ·  Double-click to rename", g.name));
        if resp.double_clicked() {
            acts.push(Act::Select(ti));
            acts.push(Act::StartRename(ti));
        } else if resp.middle_clicked() {
            acts.push(Act::CloseTab(ti));
        } else if resp.clicked() {
            acts.push(Act::Select(ti));
        }
        resp.context_menu(|ui| self.tab_menu(ui, ti, acts));
    }

    /// A tab's menu: rename, duplicate, move, close.
    fn tab_menu(&self, ui: &mut egui::Ui, ti: usize, acts: &mut Vec<Act>) {
        let n = self.tabs.len();
        if ui.button("Rename tab…").clicked() {
            acts.push(Act::Select(ti));
            acts.push(Act::StartRename(ti));
            ui.close_menu();
        }
        if ui.button("Duplicate tab").clicked() {
            acts.push(Act::DuplicateTab(ti));
            ui.close_menu();
        }
        if ti > 0 && ui.button("Move up").clicked() {
            acts.push(Act::MoveTab(ti, ti - 1));
            ui.close_menu();
        }
        if ti + 1 < n && ui.button("Move down").clicked() {
            acts.push(Act::MoveTab(ti, ti + 1));
            ui.close_menu();
        }
        if n > 1 && ui.button("Close other tabs").clicked() {
            acts.push(Act::CloseOtherTabs(ti));
            ui.close_menu();
        }
        ui.separator();
        if ui.button("Close tab").clicked() {
            acts.push(Act::CloseTab(ti));
            ui.close_menu();
        }
    }

    /// One pane's row: an agent's (44 high; its card, when it needs the user and is `open`) or a shell's (30). The focused
    /// pane's is raised. A click shows it.
    #[allow(clippy::too_many_arguments)]
    fn row(&mut self, ui: &mut egui::Ui, look: &Look, row: &Row, g: &Group, open: bool, turn: Option<f64>, found: &mut Found, acts: &mut Vec<Act>) {
        let ctx = ui.ctx().clone();
        let id = Id::new(("s-term-row", row.window, row.pane));
        let ask = row.agent.as_ref().and_then(|a| a.ask.as_ref());
        let card = ask.map(|c| open_card(ui.painter(), look, c));

        // ---- its height: a card opens and closes smoothly, also when its question has just been answered
        let now = ui.input(|i| i.time);
        let life = ctx.data(|d| d.get_temp::<Life>(id)).unwrap_or(Life { seen: f64::NEG_INFINITY, y: 0.0, h: 0.0, still: now, full: LIVE_H });
        let full = card.as_ref().map_or(life.full, |c| c.h);
        let t = ease(ctx.animate_bool_with_time(id.with("open"), open && ask.is_some(), if self.config.animations { OPEN_S } else { 0.0 }));
        let h = if row.agent.is_some() { (LIVE_H + (full - LIVE_H) * t).round() } else { ROW_H };
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), h + GAP), egui::Sense::hover());
        let r = Rect::from_min_size(pos2(slot.min.x + EDGE, slot.min.y), vec2(ROSTER_W - 2.0 * EDGE, h));
        let life = Life { full, ..life }.drawn(now, r.min.y, h);
        ctx.data_mut(|d| d.insert_temp(id, life));
        if ask.is_some() {
            found.asking.push(r);
            if t > 0.0 && !life.settled(now) {
                ctx.request_repaint();
            }
        }
        // The focus moved (Ctrl+Shift+J, Alt+3, a new tab): its row comes into view.
        if row.focused {
            let fid = Id::new("s-term-roster-focus");
            if ctx.data(|d| d.get_temp::<PaneId>(fid)) != Some(row.pane) {
                ctx.data_mut(|d| d.insert_temp(fid, row.pane));
                ui.scroll_to_rect(r.expand2(vec2(0.0, 12.0)), None);
            }
        }

        // ---- what takes a click: the row, then what lies on it
        let resp = ui.interact(r, id, CLICK);
        let mark = pos2(r.max.x - 17.0, if row.agent.is_some() { r.min.y + 14.0 } else { r.center().y });
        // A pane that is a whole tab closes from its row, as its heading may be other tabs' too: a middle click, or the x of a
        // shell's (an agent has its state there, and too much to lose).
        let alone = g.tab.filter(|_| g.rows.len() == 1 && ask.is_none());
        let x = alone.filter(|_| row.agent.is_none()).map(|ti| (ti, ui.interact(Rect::from_center_size(mark, vec2(20.0, 20.0)), id.with("x"), CLICK)));
        let p = ui.painter().clone();
        let small = look::mono(11.0);
        let (adds, dels, count) = row.agent.as_ref().and_then(|a| a.edits.as_ref()).map(figure).unwrap_or_default();
        let parts: Vec<Arc<egui::Galley>> = [(adds, look.good, &small), (dels, look.bad, &small), (count, look.ink3, &look::ui(11.5, W::Regular))].into_iter().filter_map(|(s, ink, font)| Some(p.layout_no_wrap(s?, font.clone(), ink.gamma_multiply(0.9)))).collect();
        let fig_w = parts.iter().map(|g| g.size().x).sum::<f32>() + 5.0 * parts.len().saturating_sub(1) as f32;
        // On the line that says what the agent does, or on an open card beside the last answers.
        let last_w = card.as_ref().and_then(|c| c.lines.last().map(|l| l.iter().map(|&i| c.widths[i] + 6.0).sum::<f32>()));
        let fig_at = match last_w {
            _ if parts.is_empty() => None,
            _ if ask.is_none() => Some(pos2(r.max.x - 10.0 - fig_w, r.min.y + 31.0)),
            Some(w) if t >= 1.0 && w + fig_w + 6.0 <= SPAN => Some(pos2(r.max.x - 10.0 - fig_w, r.max.y - 22.0)),
            _ => None,
        };
        let fig = fig_at.map(|at| {
            let fr = Rect::from_min_max(pos2(at.x - 4.0, at.y - 8.0), pos2(at.x + fig_w + 4.0, at.y + 8.0));
            (at, fr, row.window.is_none().then(|| ui.interact(fr, id.with("changes"), CLICK)))
        });
        let on_fig = fig.as_ref().is_some_and(|(.., resp)| resp.as_ref().is_some_and(|r| r.hovered()));
        let on_x = x.as_ref().is_some_and(|(_, r)| r.hovered());
        let over = resp.hovered() || on_fig || on_x;
        let hot = ctx.animate_bool_with_time(id.with("h"), over, 0.1);

        // ---- the ground. A card's is solid: with glass its tint lies on a raised surface, never on the frame's light
        // (which would lift the tint, and its ink, past their contrast); matte, on the frame. Its quiet inks keep 4.5:1.
        let (mut ink2, mut ink3) = (look.ink2, look.ink3);
        if let Some(c) = ask {
            let tone = if c.failed { look.bad } else { look.warn };
            let ground = if row.focused { look.raised2 } else if crate::glass::level(&ctx) == crate::glass::Level::Off { look.frame } else { look.raised };
            if ground != look.frame {
                p.rect_filled(r, 8.0, ground);
            }
            (ink2, ink3) = (Look::on_tint(ink2, tone, ground), Look::on_tint(ink3, tone, ground));
            p.rect_filled(r, 8.0, Look::tint(tone).gamma_multiply(1.0 + 0.4 * hot));
            let (w, k) = if row.focused { (1.5_f32, 1.0) } else { (1.0, 0.6) };
            p.rect_stroke(r.shrink(w / 2.0), 8.0, Stroke::new(w, tone.gamma_multiply(k)));
        } else if row.focused {
            p.rect_filled(r, 8.0, look.raised);
            lit_edge(&p, r, 8.0, &self.theme);
        } else if hot > 0.0 {
            p.rect_filled(r, 8.0, look.stage.gamma_multiply(hot));
        }

        let nx = r.min.x + NAME_X;
        let mut picked = None;
        if let Some(a) = &row.agent {
            // ---- an agent: its tile, its name, since when, its state; under them what it does (or asks) and what it changed
            tile(&p, look, a, pos2(r.min.x + TILE_X, r.min.y + LIVE_H / 2.0), TILE, None);
            let idle = a.state.is_none() || a.state == Some(State::Idle);
            let mut end = r.max.x - 10.0;
            if ask.is_some_and(|c| !c.failed) {
                look::wait_disc(&p, look, mark, 16.0);
                end = mark.x - 13.0;
            } else if !idle {
                look::state_mark(&p, look, mark, a.state, a.hue, turn);
                end = mark.x - 13.0;
            } else if let Some(c) = row.attention {
                p.circle_filled(mark, 4.0, c);
                end = mark.x - 10.0;
            }
            let y = r.min.y + 14.0;
            if let Some(t) = &a.time {
                end = p.text(pos2(end, y + 0.5), Align2::RIGHT_CENTER, t, small.clone(), ink3).min.x - 6.0;
            }
            look::text_cut(&p, pos2(nx, y), &row.name, look::ui(13.0, W::SemiBold), look.ink1, end - nx);
            match (ask, &card) {
                (Some(c), Some(card)) => {
                    let tone = if c.failed { look.bad } else { look.warn };
                    if t <= 0.0 {
                        look::text_cut(&p, pos2(nx, r.min.y + 31.0), &c.said.replace('\n', " "), look::mono(12.0), tone, SPAN);
                    } else {
                        // What it opens to shows as far as it has opened.
                        let clip = ui.clip_rect();
                        ui.set_clip_rect(clip.intersect(r));
                        ui.painter().galley(pos2(nx, r.min.y + Q_TOP), card.q.clone(), tone);
                        let mut by = r.min.y + Q_TOP + card.q.size().y + 8.0;
                        for line in &card.lines {
                            let mut bx = nx;
                            for &i in line {
                                let br = Rect::from_min_size(pos2(bx, by), vec2(card.widths[i], 24.0));
                                bx += card.widths[i] + 6.0;
                                let kind = if i == 0 { Kind::Primary } else { Kind::Secondary };
                                let b = look::button(ui, look, br, &card.labels[i], kind, id.with(("answer", i)));
                                let whole = c.menu.as_ref().and_then(|m| m.options.get(i)).cloned().unwrap_or_default();
                                // Only once the card has stood still: a click meant for what was under the pointer is dropped.
                                if b.on_hover_text(whole).clicked() && t >= 1.0 && life.settled(now) {
                                    picked = Some(i);
                                }
                            }
                            by += 30.0;
                        }
                        ui.set_clip_rect(clip);
                    }
                    // The pointer rests on a closed card: it opens where it is.
                    if !open && resp.hovered() {
                        let rid = Id::new("s-term-roster-rest");
                        let key = (row.window, row.pane);
                        let since = ctx.data_mut(|d| {
                            let v = d.get_temp_mut_or_insert_with::<(Key, f64, f64)>(rid, || (key, now, now));
                            if v.0 != key || now - v.2 > 0.5 {
                                *v = (key, now, now);
                            }
                            v.2 = now;
                            v.1
                        });
                        if now - since >= REST_S {
                            found.rested = Some(key);
                        } else {
                            ctx.request_repaint_after(std::time::Duration::from_millis(50));
                        }
                    }
                }
                _ => {
                    let room = fig_at.map_or(r.max.x - 10.0, |at| at.x - 10.0) - nx;
                    look::text_cut(&p, pos2(nx, r.min.y + 31.0), &a.say, look::ui(12.0, W::Regular), a.ink, room);
                }
            }
        } else {
            // ---- a shell: its command, and what tells it from the others
            let cy = r.center().y;
            let ink = if row.focused { look.ink1 } else { look.ink3 };
            icons::draw(&p, row.icon, icons::center_rect(pos2(r.min.x + TILE_X, cy), 16.0), if row.icon == Icon::Broadcast { look.accent } else { ink });
            let mut end = r.max.x - 10.0;
            if let Some(c) = row.attention.filter(|_| !on_x) {
                p.circle_filled(mark, 4.0, c);
                end = mark.x - 10.0;
            } else if row.running && !on_x {
                look::arc(&p, mark, 13.0, look.ink2, turn);
                end = mark.x - 13.0;
            } else if x.is_some() && hot > 0.0 {
                end = mark.x - 14.0;
            }
            // Beside a long command there is still room for its number, or the end of its folder.
            let font = look::ui(12.0, W::Regular);
            let aside_w = row.aside.as_ref().map_or(0.0, |s| (p.layout_no_wrap(s.clone(), font.clone(), look.ink3).size().x + 14.0).min(84.0));
            let nr = look::text_cut(&p, pos2(nx, cy), &row.name, look::ui(13.0, W::Medium), if row.idle { look.ink2 } else { look.ink1 }, end - nx - aside_w);
            if let Some(s) = &row.aside {
                let dot = look::text(&p, pos2(nr.max.x + 5.0, cy + 0.5), Align2::LEFT_CENTER, "· ", font.clone(), look.ink3, 0.0);
                look::place_cut(&p, pos2(dot.max.x, cy + 0.5), s, font, look.ink3, end - dot.max.x);
            }
        }
        if let Some((at, fr, resp)) = &fig {
            if on_fig {
                p.rect_filled(*fr, 5.0, look.raised2);
            }
            let mut gx = at.x;
            for g in &parts {
                p.galley(pos2(gx, at.y - g.size().y / 2.0), g.clone(), ink2);
                gx += g.size().x + 5.0;
            }
            if let Some(resp) = resp {
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("What {} changed", row.name)));
                if on_fig {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let what = row.agent.as_ref().and_then(|a| Some((a.pgid, changed_words(a.edits.as_ref()?)?)));
                if let Some((pgid, what)) = what {
                    if resp.clone().on_hover_text(format!("{what}\nClick to review them")).clicked() {
                        found.changes = Some((row.pane, pgid));
                    }
                }
            }
        }
        if let Some((ti, xr)) = x {
            // Over a mark only with the pointer on it.
            if on_x || (!row.running && row.attention.is_none() && hot > 0.0) {
                if on_x {
                    p.rect_filled(Rect::from_center_size(mark, vec2(20.0, 20.0)), 5.0, look.raised2);
                }
                icons::draw(&p, Icon::Close, icons::center_rect(mark, 10.0), if on_x { look.ink1 } else { look.ink3.gamma_multiply(hot) });
            }
            if xr.on_hover_text("Close tab").clicked() {
                acts.push(Act::CloseTab(ti));
            }
        }
        if row.hidden {
            // Behind the maximized pane: still there, quieter.
            p.rect_filled(r, 8.0, look.frame.gamma_multiply(0.45));
        }

        let known = row.agent.as_ref().and_then(|_| self.sidebar.agents.iter().find(|a| (a.window, a.pane) == (row.window, row.pane)));
        let resp = match known {
            Some(a) => resp.on_hover_ui(|ui| {
                ui.set_max_width(340.0);
                ui.label(row.tip());
                ui.add_space(4.0);
                let snap = self.sidebar.usage.snapshot();
                crate::usage_ui::agent_card(ui, &self.theme, a, crate::usage_ui::data_of(snap.as_deref(), &self.sidebar.usage_ui, a), crate::history::now());
            }),
            None => resp.on_hover_text(row.tip()),
        };
        match (picked, ask.and_then(|c| c.menu.as_ref())) {
            (Some(i), Some(m)) => acts.push(Act::Answer(row.pane, m.clone(), i)),
            _ if resp.clicked() => acts.push(Act::Go(row.window, row.pane)),
            _ if resp.middle_clicked() => acts.extend(alone.map(Act::CloseTab)),
            _ => {}
        }
        if let Some(ti) = g.tab {
            let split = g.rows.len() > 1;
            resp.context_menu(|ui| {
                if split {
                    if ui.button("Close pane").clicked() {
                        acts.push(Act::ClosePane(row.pane));
                        ui.close_menu();
                    }
                    ui.separator();
                }
                self.tab_menu(ui, ti, acts);
            });
        }
    }

    /// "New session" and "New branch" side by side in `r`, always in view. Files and folders dragged onto the first open a tab
    /// each (`plus_rect`); while some are dragged it takes the whole row. The second only while the focused pane is in a
    /// repository.
    fn new_row(&mut self, ui: &mut egui::Ui, look: &Look, r: Rect, acts: &mut Vec<Act>) {
        let dragging = self.sidebar.dragging().is_some() || ui.input(|i| !i.raw.hovered_files.is_empty());
        // (From the roster's own reading: the sidebar's snapshot is gone for a second after each change of pane.)
        let repo = self.tab().and_then(|t| self.idents.by_pane.get(&t.focus)).is_some_and(|w| w.branch.is_some());
        let half = (r.width() - 6.0) / 2.0;
        let (a, b) = if repo && !dragging { (Rect::from_min_size(r.min, vec2(half, r.height())), Some(Rect::from_min_size(pos2(r.max.x - half, r.min.y), vec2(half, r.height())))) } else { (r, None) };
        self.plus_rect = a;
        let button = |ui: &egui::Ui, r: Rect, icon: Icon, label: &str, tip: String, drop: bool, id: &str| {
            let id = Id::new(id);
            let resp = ui.interact(r, id, CLICK);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
            let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
            let p = ui.painter();
            if drop {
                p.rect_filled(r, 8.0, Look::tint(look.accent));
                p.rect_stroke(r.shrink(0.75), 8.0, Stroke::new(1.5_f32, look.accent));
            } else {
                p.rect_filled(r, 8.0, crate::theme::lerp_color(look.stage, look.raised2, hot));
                p.rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0_f32, look.hair));
            }
            let ink = if drop { look.ink1 } else { crate::theme::lerp_color(look.ink2, look.ink1, hot) };
            // The icon and the words together in the middle.
            let g = p.layout_no_wrap(label.to_string(), look::ui(12.5, W::Medium), ink);
            let x = r.center().x - (g.size().x + 20.0) / 2.0;
            icons::draw(p, icon, icons::center_rect(pos2(x + 7.0, r.center().y), 14.0), ink);
            p.galley(pos2(x + 20.0, r.center().y - g.size().y / 2.0), g, ink);
            resp.on_hover_text(tip).clicked()
        };
        let keys = |name: &str| self.keys_for(name).map(|k| format!(" ({k})")).unwrap_or_default();
        let (label, tip) = if dragging { ("Drop to open a new tab here", "Drop to open a new tab here".to_string()) } else { ("New session", format!("New tab{}", keys("new-tab"))) };
        if button(ui, a, Icon::Plus, label, tip, dragging, "s-term-new-session") {
            acts.push(Act::NewTab);
        }
        if let Some(b) = b {
            if button(ui, b, Icon::Git, "New branch", format!("An agent on a branch of its own, in a folder of its own (a git worktree){}", keys("new-branch")), false, "s-term-new-branch-row") {
                acts.push(Act::NewBranch);
            }
        }
    }

    /// The foot in `r`: a hairline; "Plan 41 %" and when it resets, over a 2 px bar; "$1.04 today"; the gear. A
    /// click on the plan or the cost opens the AI view in the inspector.
    fn roster_foot(&mut self, ui: &mut egui::Ui, look: &Look, r: Rect, acts: &mut Vec<Act>) {
        let p = ui.painter().clone();
        let (x0, x1) = (r.min.x + TEXT, r.max.x - TEXT);
        p.hline(x0..=x1, r.min.y + 0.5, Stroke::new(1.0_f32, look.hair));
        let f = if self.config.status_bar { self.foot() } else { Foot::default() };
        let ai = self.config.any_ai_tool() && self.config.status_bar;
        let area = Rect::from_min_max(pos2(r.min.x + EDGE, r.min.y + 8.0), pos2(r.max.x - 48.0, r.max.y - 12.0));
        let id = Id::new("s-term-foot");
        let resp = ui.interact(area, id, CLICK);
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered() && ai, 0.1);
        if hot > 0.0 {
            p.rect_filled(area, 8.0, look.stage.gamma_multiply(hot));
        }
        let now = crate::history::now();
        let mut tip = f.tip.clone();
        let y = r.min.y + 25.0;
        if let Some((pct, resets)) = f.plan {
            let lr = p.text(pos2(x0, y), Align2::LEFT_CENTER, "Plan", look::ui(13.0, W::Medium), look.ink1);
            p.text(pos2(lr.max.x + 6.0, y), Align2::LEFT_CENTER, format!("{pct:.0} %"), look::mono(12.5), look.ink1);
            if let Some(t) = resets.filter(|t| *t > now) {
                p.text(pos2(x1, y), Align2::RIGHT_CENTER, format!("resets {}", weekday_time(t)), look::ui(12.5, W::Regular), look.ink2);
            }
            let bar = Rect::from_min_max(pos2(x0, r.min.y + 43.0), pos2(x1, r.min.y + 45.0));
            p.rect_filled(bar, 1.0, look.line);
            let fill = if pct >= 90.0 { look.bad } else if pct >= 75.0 { look.warn } else { look.ink2 };
            p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * (pct / 100.0).clamp(0.0, 1.0), 2.0)), 1.0, fill);
        } else if let Some((tool, h5)) = f.tokens {
            p.text(pos2(x0, y), Align2::LEFT_CENTER, tool_name(tool), look::ui(13.0, W::Medium), look.ink1);
            p.text(pos2(x1, y), Align2::RIGHT_CENTER, format!("{} in 5 h", crate::usage_ui::tokens(h5)), look::ui(12.5, W::Regular), look.ink2);
        }
        let y = if self.config.status_bar { r.min.y + 69.0 } else { r.center().y };
        if let Some((cost, words)) = &f.today {
            let cr = p.text(pos2(x0, y), Align2::LEFT_CENTER, cost, look::mono(12.5), look.ink1);
            let tr = p.text(pos2(cr.max.x + 6.0, y + 0.5), Align2::LEFT_CENTER, *words, look::ui(12.5, W::Regular), look.ink2);
            // The focused agent's context, else the week's use: what runs out next.
            let more = match (f.context, f.week) {
                (Some(c), _) => Some((format!("· context {c:.0} %"), if c >= 75.0 { look.bad } else if c >= 50.0 { look.warn } else { look.ink3 })),
                (None, Some(w)) => Some((format!("· week {w:.0} %"), if w >= 90.0 { look.bad } else if w >= 75.0 { look.warn } else { look.ink3 })),
                _ => None,
            };
            // (A cost told with its unpriced tokens can take all the room.)
            let room = r.max.x - 48.0 - tr.max.x - 6.0;
            if let Some((t, ink)) = more.filter(|_| room > 56.0) {
                look::text_cut(&p, pos2(tr.max.x + 6.0, y + 0.5), &t, look::ui(12.5, W::Regular), ink, room);
            }
            tip.push("Today's use, at API prices".into());
        } else if !self.config.any_ai_tool() && self.config.status_bar {
            p.text(pos2(x0, y), Align2::LEFT_CENTER, "AI tools off", look::ui(12.5, W::Regular), look.ink3);
        }
        if ai {
            tip.push("Click for AI usage".into());
            if resp.on_hover_text(tip.join("\n")).clicked() {
                acts.push(Act::View(View::Ai));
            }
        }
        // The gear: Settings. Its tooltip says what the status bar said about the look.
        let g = Rect::from_center_size(pos2(r.max.x - 28.0, y - 1.0), vec2(28.0, 28.0));
        let gid = Id::new("s-term-gear");
        let gresp = ui.interact(g, gid, CLICK);
        let ghot = ui.ctx().animate_bool_with_time(gid.with("h"), gresp.hovered() || self.settings_open, 0.1);
        if ghot > 0.0 {
            p.rect_filled(g, 8.0, look.raised.gamma_multiply(ghot));
        }
        icons::draw(&p, Icon::Gear, icons::center_rect(g.center(), 16.0), crate::theme::lerp_color(look.ink2, look.ink1, ghot));
        let theme_name = self.theme.name();
        let keys = self.keys_for("settings").map(|k| format!(" ({k})")).unwrap_or_default();
        if gresp.on_hover_text(format!("Settings{keys}\n{theme_name} · {}px", self.config.font_size)).clicked() {
            acts.push(Act::Settings);
        }
    }

    /// The rail, under `NARROW`: the mark; a tile per agent (in its colour, with a letter under the glyph when several run
    /// the same tool, `rail_tags`) and an icon per shell, a line between places; "+"; the AI view with a count of the agents
    /// that need the user; the gear. Every name is in a tooltip.
    pub(super) fn roster_rail(&mut self, ui: &mut egui::Ui) -> Vec<Act> {
        let mut acts = Vec::new();
        let look = self.look.clone();
        let full = ui.max_rect();
        let groups = self.roster_model(&look);
        let turn = self.config.animations.then(|| ui.input(|i| i.time));
        let cx = full.center().x;
        let head = Rect::from_min_size(full.min, vec2(full.width(), 60.0));
        if !self.config.system_titlebar {
            s_style::shell::title_drag(ui, head, self.frame_resizing);
        }
        let p = ui.painter().clone();
        super::chrome::paint_glyph(&p, self.logo.id(), Rect::from_center_size(pos2(cx, full.min.y + 34.0), vec2(28.0, 28.0)), look.ink1);
        let mut y = full.min.y + 72.0;
        let cell = |y: f32| Rect::from_center_size(pos2(cx, y + 20.0), vec2(40.0, 40.0));
        let bottom = full.max.y - 104.0;
        let who: Vec<(&str, &str)> = groups.iter().flat_map(|g| &g.rows).filter_map(|r| r.agent.as_ref().map(|a| (a.tool, r.name.as_str()))).collect();
        let mut tags = rail_tags(&who).into_iter();
        for (gi, g) in groups.iter().enumerate() {
            if gi > 0 && !g.joined {
                p.hline(cx - 12.0..=cx + 12.0, y + 4.0, Stroke::new(1.0_f32, look.hair));
                y += 9.0;
            }
            for row in &g.rows {
                let tag = row.agent.as_ref().and_then(|_| tags.next()).flatten();
                if y + 40.0 > bottom {
                    break;
                }
                let r = cell(y);
                y += 44.0;
                let id = Id::new(("s-term-rail-row", row.window, row.pane));
                let resp = ui.interact(r, id, CLICK);
                let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
                if row.focused {
                    p.rect_filled(r, 10.0, look.raised);
                    lit_edge(&p, r, 10.0, &self.theme);
                } else if hot > 0.0 {
                    p.rect_filled(r, 10.0, look.stage.gamma_multiply(hot));
                }
                match &row.agent {
                    Some(a) => {
                        tile(&p, &look, a, r.center(), 30.0, tag.as_deref());
                        let corner = r.center() + vec2(14.0, -14.0);
                        match a.state {
                            Some(State::Blocked) => {
                                p.rect_stroke(r.shrink(2.5), 10.0, Stroke::new(1.5_f32, look.warn));
                                look::wait_disc(&p, &look, corner, 14.0);
                            }
                            Some(State::Working) => look::arc(&p, r.center(), 39.0, a.hue, turn),
                            Some(State::Done) => {
                                p.circle_filled(corner, 5.5, look.frame);
                                p.circle_filled(corner, 4.0, look.good);
                            }
                            Some(State::Error) => {
                                p.circle_filled(corner, 5.5, look.frame);
                                p.circle_filled(corner, 4.0, look.bad);
                            }
                            _ => {}
                        }
                    }
                    None => {
                        icons::draw(&p, row.icon, icons::center_rect(r.center(), 18.0), if row.focused { look.ink1 } else { look.ink3 });
                        if let Some(c) = row.attention {
                            p.circle_filled(r.center() + vec2(10.0, -10.0), 4.0, c);
                        }
                    }
                }
                if row.hidden {
                    p.rect_filled(r, 10.0, look.frame.gamma_multiply(0.45));
                }
                if resp.on_hover_text(row.tip()).clicked() {
                    acts.push(Act::Go(row.window, row.pane));
                }
            }
        }
        if turn.is_some() && groups.iter().flat_map(|g| &g.rows).any(|r| r.agent.as_ref().is_some_and(|a| a.state == Some(State::Working))) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }
        // New session: a drop target for files too.
        let r = cell(y.min(bottom - 40.0));
        self.plus_rect = r;
        let id = Id::new("s-term-rail-new");
        let resp = ui.interact(r, id, CLICK);
        let dragging = self.sidebar.dragging().is_some() || ui.input(|i| !i.raw.hovered_files.is_empty());
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
        if dragging {
            p.rect_filled(r, 10.0, Look::tint(look.accent));
            p.rect_stroke(r.shrink(0.75), 10.0, Stroke::new(1.5_f32, look.accent));
        } else if hot > 0.0 {
            p.rect_filled(r, 10.0, look.stage.gamma_multiply(hot));
        }
        icons::draw(&p, Icon::Plus, icons::center_rect(r.center(), 18.0), if dragging { look.ink1 } else { crate::theme::lerp_color(look.ink3, look.ink1, hot) });
        let tip = if dragging { "Drop to open a new tab here".to_string() } else { format!("New session{}", self.keys_for("new-tab").map(|k| format!(" ({k})")).unwrap_or_default()) };
        if resp.on_hover_text(tip).clicked() {
            acts.push(Act::NewTab);
        }
        // The foot: the AI view (with how many agents need the user) and the gear.
        let foot_btn = |icon: Icon, at: Pos2, tip: String, on: bool, idn: &str| {
            let r = Rect::from_center_size(at, vec2(40.0, 40.0));
            let id = Id::new(idn);
            let resp = ui.interact(r, id, CLICK);
            let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered() || on, 0.1);
            if hot > 0.0 {
                p.rect_filled(r, 10.0, look.raised.gamma_multiply(hot));
            }
            icons::draw(&p, icon, icons::center_rect(r.center(), 18.0), crate::theme::lerp_color(look.ink2, look.ink1, hot));
            (r, resp.on_hover_text(tip).clicked())
        };
        if self.config.any_ai_tool() {
            let n = groups.iter().flat_map(|g| &g.rows).filter(|r| r.agent.as_ref().is_some_and(|a| a.ask.is_some())).count();
            let tip = if n > 0 { format!("AI usage: {n} agent{} need{} you", if n == 1 { "" } else { "s" }, if n == 1 { "s" } else { "" }) } else { "AI usage".into() };
            let on = self.sidebar.open && self.sidebar.view() == View::Ai;
            let (r, clicked) = foot_btn(Icon::Sparkle, pos2(cx, full.max.y - 82.0), tip, on, "s-term-rail-ai");
            if n > 0 {
                look::badge(&p, &look, pos2(r.center().x + 2.0, r.min.y + 8.0), &n.min(99).to_string(), true);
            }
            if clicked {
                acts.push(Act::View(View::Ai));
            }
        }
        let keys = self.keys_for("settings").map(|k| format!(" ({k})")).unwrap_or_default();
        let (_, clicked) = foot_btn(Icon::Gear, pos2(cx, full.max.y - 36.0), format!("Settings{keys}"), self.settings_open, "s-term-rail-gear");
        if clicked {
            acts.push(Act::Settings);
        }
        acts
    }
}

/// On glass the frame's light comes near the raised fill, so the current row keeps an edge and catches the light
/// (as s-style's sidebar does); matte, nothing.
fn lit_edge(p: &egui::Painter, r: Rect, round: f32, theme: &crate::theme::Theme) {
    if crate::glass::level(p.ctx()) != crate::glass::Level::Off {
        p.rect_stroke(r.shrink(0.5), round, Stroke::new(1.0_f32, theme.line.subtle));
        crate::glass::paint_rim(p, r, round, theme, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::Wait;

    #[test]
    fn times_read_as_clocks_and_days_as_weekdays() {
        assert_eq!((clock(80), clock(852), clock(3723), clock(-5)), ("1:20".into(), "14:12".into(), "1h 02m".into(), "0:00".into()));
        assert_eq!((ago(30), ago(360), ago(7300), ago(200_000)), ("now".into(), "6m".into(), "2h".into(), "2d".into()));
        // A weekday and a time of day, whatever the zone.
        let s = weekday_time(1_765_800_000);
        let (wd, hm) = s.split_once(' ').unwrap();
        assert!(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].contains(&wd) && hm.len() == 5 && hm.as_bytes()[2] == b':', "{s}");
    }

    #[test]
    fn the_rail_tells_agents_of_one_tool_apart() {
        let t = |who: &[(&str, &str)]| rail_tags(who).into_iter().map(|t| t.unwrap_or_default()).collect::<Vec<_>>().join(",");
        assert_eq!(t(&[("claude", "Fix it"), ("codex", "Codex")]), ",", "one of each needs no letter");
        assert_eq!(t(&[("claude", "Fix it"), ("codex", "Codex"), ("claude", "write docs")]), "F,,W");
        assert_eq!(t(&[("claude", "Claude Code"), ("claude", "Claude Code"), ("claude", "Tests")]), "1,2,T");
    }

    #[test]
    fn a_row_says_what_its_agent_does_and_since_when() {
        let look = Look::default();
        let c = |state, msg, since| caption(&look, "claude", state, msg, since, 1000);
        assert_eq!(c(Some(State::Blocked), Some("Allow Bash(ls)?"), Some(920)), ("Allow Bash(ls)?".into(), Some("1:20".into()), look.warn));
        assert_eq!(c(Some(State::Working), Some("Editing src/tokens.rs"), Some(748)), ("Editing src/tokens.rs".into(), Some("4:12".into()), look.ink2));
        assert_eq!(c(Some(State::Working), Some(" "), None), ("Working".into(), None, look.ink2));
        assert_eq!(c(Some(State::Done), Some("All 41 tests pass"), Some(640)), ("Done · All 41 tests pass".into(), Some("6m".into()), look.ink2));
        assert_eq!(c(Some(State::Error), Some("Model overloaded"), None), ("Failed · Model overloaded".into(), None, look.bad));
        assert_eq!((c(None, None, None).0, c(Some(State::Idle), None, Some(0)).0), ("Claude Code".into(), "Idle".into()));
    }

    fn agent(window: Option<u32>, state: Option<State>, wait: Option<Wait>, msg: Option<&str>, unseen: bool) -> AgentPane {
        AgentPane { window, pane: 1, tool: "claude", pgid: 1, tab: 0, title: String::new(), state, wait, msg: msg.map(String::from), since: Some(5), unseen, hue: None, name: String::new(), menu: None }
    }

    /// Who waits, and who failed unseen, needs the user; its answers are offered only for a question that shows, in this
    /// window.
    #[test]
    fn only_who_waits_or_failed_unseen_asks() {
        let said = |a: &AgentPane| asks(a).map(|c| (c.said, c.failed, c.menu.is_some()));
        assert_eq!(said(&agent(None, Some(State::Blocked), Some(Wait::Permission), None, false)), Some(("Asks for permission".into(), false, false)));
        assert_eq!(said(&agent(None, Some(State::Error), None, Some("Overloaded"), true)), Some(("Overloaded".into(), true, false)));
        assert_eq!(said(&agent(None, Some(State::Error), None, Some("Overloaded"), false)), None, "seen");
        for s in [Some(State::Working), Some(State::Done), Some(State::Idle), None] {
            assert_eq!(said(&agent(None, s, None, None, true)), None);
        }
        let menu = |q: &[&str]| Some(crate::ctl::Menu { options: vec!["Yes".into(), "No".into()], selected: 0, question: q.iter().map(|q| q.to_string()).collect() });
        let with = |window, q: &[&str]| AgentPane { menu: menu(q), ..agent(window, Some(State::Blocked), None, Some("Allow it?"), false) };
        assert_eq!(asks(&with(None, &["Run ls?"])).map(|c| c.menu.is_some()), Some(true));
        assert_eq!(asks(&with(None, &[])).map(|c| c.menu.is_some()), Some(false), "its question isn't on the screen");
        assert_eq!(asks(&with(Some(7), &["Run ls?"])).map(|c| c.menu.is_some()), Some(false), "another window's");
    }

    #[test]
    fn cards_open_in_turn_while_there_is_room() {
        let k = |n: u64| (None, n);
        let order = [(k(1), 80.0), (k(2), 20.0), (k(3), 60.0), (k(4), 10.0)];
        assert_eq!(opened(&order, 500.0, &[]), [k(1), k(2), k(3), k(4)]);
        assert_eq!(opened(&order, 110.0, &[]), [k(1), k(2)], "the third doesn't fit, and the fourth doesn't go before it");
        assert_eq!(opened(&order, -50.0, &[]), [k(1)], "the first always");
        // One opened by resting on it stays, and what was open with it, until the pointer has gone.
        assert_eq!(opened(&order, 0.0, &[k(1), k(3)]), [k(1), k(3)]);
        assert_eq!(opened(&order, 0.0, &[k(9)]), [k(1)], "one that waits no more isn't kept");
        assert!(opened(&[], 100.0, &[k(1)]).is_empty());
    }

    #[test]
    fn tabs_in_one_place_share_a_heading() {
        let w = |own: Option<&str>, at: &str| Works { own: own.map(String::from), place: at.rsplit('/').next().unwrap().into(), at: at.into() };
        let h = headings(&[w(None, "proj · main"), w(None, "proj · main"), w(None, "proj · fix"), w(Some("Server"), "proj · fix"), w(None, "proj · fix"), w(None, "~/a/docs"), w(None, "~/b/docs")]);
        let one = |n: &str| Some((n.to_string(), None));
        assert_eq!(h, [one("proj · main"), None, one("proj · fix"), Some(("Server".into(), Some("proj · fix".into()))), one("proj · fix"), one("docs"), one("docs")]);
    }

    #[test]
    fn no_two_shells_read_the_same() {
        let s = |pane, ran: Option<&str>, place: &str, home| Shell { pane, ran: ran.map(String::from), place: place.into(), shell: "bash".into(), home };
        let l = |shells: &[Shell]| shell_labels(shells).into_iter().map(|(n, a)| a.map_or(n.clone(), |a| format!("{n} · {a}"))).collect::<Vec<_>>();
        assert_eq!(l(&[s(1, Some("cargo test"), "~/proj", true), s(2, Some("git log"), "~/proj/src", false), s(3, None, "~/proj", true)]), ["cargo test", "git log · ~/proj/src", "proj · bash"]);
        // Numbered by age, not by where they stand.
        assert_eq!(l(&[s(8, None, "~/proj", true), s(3, None, "~/proj", true), s(5, None, "~/notes", true)]), ["proj · shell 2", "proj · shell 1", "notes · bash"]);
        assert_eq!(l(&[s(1, Some("ls"), "~/proj", true), s(2, Some("ls"), "~/proj", true)]), ["ls · shell 1", "ls · shell 2"]);
        assert_eq!(l(&[s(1, None, "~", false), s(2, None, "/", false)]), ["~ · bash", "/ · bash"]);
    }

    #[test]
    fn what_an_agent_changed_in_a_few_signs() {
        let f = |files, lines| {
            let (a, d, n) = figure(&Edits { files, lines, at: 0 });
            [a, d, n].into_iter().flatten().collect::<Vec<_>>().join(" ")
        };
        assert_eq!([f(4, Some((120, 8))), f(1, Some((12_345, 0))), f(1, Some((0, 3)))], ["+120 −8", "+12k", "−3"]);
        assert_eq!([f(3, None), f(1, Some((0, 0))), f(0, Some((0, 0)))], ["3 files", "1 file", ""], "a picture has no lines; all committed: nothing");
        assert_eq!(changed_words(&Edits { files: 1, lines: Some((2, 1)), at: 0 }).as_deref(), Some("+2 −1 in 1 file it edited, not committed yet"));
    }

    /// An answer takes a click only once its card has stood still, open, for SETTLE_S: one that appears, opens or slides under
    /// the pointer can't take a click meant for what was there.
    #[test]
    fn a_card_answers_only_once_still() {
        let new = Life { seen: f64::NEG_INFINITY, y: 0.0, h: 0.0, still: 0.0, full: 44.0 };
        let mut l = new.drawn(10.0, 100.0, 44.0);
        assert!(!l.settled(10.2) && l.settled(10.0 + SETTLE_S));
        for i in 1..=60 {
            l = l.drawn(10.0 + i as f64 * 0.016, 100.0, 44.0);
        }
        assert!(l.settled(10.96), "drawn each frame where it was");
        l = l.drawn(10.98, 100.0, 60.0);
        assert!(!l.settled(11.0), "it opens");
        l = l.drawn(11.0, 140.0, 60.0);
        assert_eq!(l.still, 11.0, "it was pushed down");
        assert_eq!(l.drawn(20.0, 140.0, 60.0).still, 20.0, "gone for a while");
        assert_eq!((ease(0.0), ease(1.0)), (0.0, 1.0));
        assert!(ease(0.5) > 0.5, "eases out");
    }
}
