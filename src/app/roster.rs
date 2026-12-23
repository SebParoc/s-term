//! The roster: the window's left column, who is where and what they do, each once. Its question is "who needs me?": under its
//! head (the mark, the name, and how many need the user) the agents that wait or failed stand first, whichever project or
//! window they are in, as cards with their question and its answers (`who_first`, `raise`), the one that has waited longest
//! on top; `Ctrl+Shift+1` to `3` answer that one from any pane. A failed one stays until it is answered or dismissed. Under
//! them a map: a section per project, in an order that never changes by itself: the project, its branch, what isn't committed
//! there (a click reviews it) and a `+` that opens a session in it, over a row per pane that works there, in tab order. A row
//! is a name that no command changes (an agent's task, a shell's place in the project, the name the user gave) and under it
//! the latest thing that happened. An agent whose program ended keeps its row, with "Start again", until something else runs
//! there. The panes of one split tab are tied by a line. Then the agents in other windows. Cards open while there is room
//! (`opened`); nothing goes up or down the list while the pointer moves over it. An agent is told what to do from here too: a
//! question with a free answer has a field in its card, and any other agent's row opens into one ("Reply"); what is written
//! goes to it off the UI thread, with the checks of `ctl::Handle::send`, and stays in the field, with the reason, when it
//! can't (`Telling`). "New session", which files dropped on open tabs at, and "New task" stay in view under the list, over a
//! foot with what is left of the plan, today's cost and the gear. The right edge is dragged to make it wider. In a narrow
//! window (`roster_narrow`) it is a rail of icons, where an agent's whole row floats beside its tile. Its container is in
//! `regions.rs`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, Id, Pos2, Rect, Stroke};

use super::chrome::Act;
use super::ident::{tool_name, Edits};
use super::look::{self, Kind, Look, W};
use super::{STerm, CLICK, CLICK_DRAG};
use crate::projects::Project;
use crate::icons::{self, Icon};
use crate::pane::PaneId;
use crate::sidebar::Tab as View;
use crate::status::State;
use crate::usage_ui::{tool_glyph, AgentPane, Left};
use crate::words;

/// How narrow and how wide the roster's edge can be dragged (`Config::roster_width` is where it was left), and the rail.
const ROSTER_MIN: f32 = crate::config::ROSTER_W.0;
const ROSTER_MAX: f32 = crate::config::ROSTER_W.1;
const RAIL_W: f32 = 56.0;
/// Windows narrower than this get the rail: the first while the inspector or Review takes its part, else the second (half of
/// a 1920 screen keeps the whole roster).
const NARROW_BESIDE: f32 = 1180.0;
const NARROW: f32 = 940.0;
/// The card beside the rail.
const CARD_W: f32 = 300.0;
/// The rows' left and right edges inside the roster, and the overlines' left edge.
const EDGE: f32 = 12.0;
const TEXT: f32 = 24.0;
/// A row (and a card that isn't open), and what is between two.
const LIVE_H: f32 = 44.0;
const GAP: f32 = 2.0;
/// What a card that needs the user has more between it and the next.
const CARD_GAP: f32 = 4.0;
/// A heading: its name's line, and its branch's under it; the space over it, and under it.
const HEAD_H: f32 = 24.0;
const BRANCH_H: f32 = 18.0;
const HEAD_GAP: f32 = 16.0;
const HEAD_UNDER: f32 = 4.0;
/// The name of a split tab, over its rows.
const TIE_H: f32 = 18.0;
/// "New session" and "New task", under the list.
const NEW_H: f32 = 34.0;
const FOOT_H: f32 = 112.0;
/// The line of a card that says which project its agent works in and how long it has waited.
const FROM_H: f32 = 17.0;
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
    icon: Icon,
    /// A shell: the command it runs or ran last, and its shell's name while it ran none.
    did: String,
    /// Its command has run for a moment.
    running: bool,
    /// It waits at its prompt.
    idle: bool,
    focused: bool,
    /// An unseen event there (a bell, a command that ended): its colour.
    attention: Option<Color32>,
    /// Another pane of its tab is maximized over it.
    hidden: bool,
    /// A shell: how its last command failed, and how long the one that runs has, or how long ago it ended.
    exit: Option<i32>,
    time: Option<String>,
    /// Its tab, whether that has other panes, and what is said over them: the tab's own name, or that all are typed into.
    tab: Option<usize>,
    split: bool,
    tie: Option<(String, bool)>,
    /// It stands among those that need the user, over the projects, and the project it works in when there are several.
    raised: bool,
    from: Option<String>,
}

impl Row {
    fn key(&self) -> Key {
        (self.window, self.pane)
    }

    /// What its field asks for, when the agent can be told something from here. Not while it shows a menu or a dialog, which
    /// take a choice and not words; and in another window only when agents may be written to from outside (`others`:
    /// `Config::agent_messages`, which that window goes by too).
    fn hint(&self, others: bool) -> Option<&'static str> {
        let a = self.agent.as_ref().filter(|a| (self.window.is_none() || others) && a.ended.is_none())?;
        match &a.ask {
            Some(c) if c.failed => Some("Tell it what to do"),
            Some(c) => c.free.then_some("Your answer"),
            None if a.state == Some(State::Working) => Some("Tell it something more"),
            None => Some("Tell it what's next"),
        }
    }
}

struct Live {
    tool: &'static str,
    pgid: u32,
    hue: Color32,
    state: Option<State>,
    /// What it does, for how long, and in which ink.
    say: String,
    ink: Color32,
    edits: Option<Edits>,
    ask: Option<Ask>,
    /// Its program ended; the line that starts it again, when that is known.
    ended: Option<Option<String>>,
}

/// What an agent needs the user for: it waits on a question, or failed.
struct Ask {
    said: String,
    failed: bool,
    menu: Option<crate::ctl::Menu>,
    /// The answer is written, not picked.
    free: bool,
    since: Option<i64>,
}

/// What the user writes to agents from their rows, and how it went.
#[derive(Default)]
pub(super) struct Telling {
    /// The row opened to write in (the card of a question with a free answer has its field anyway), and the one whose field
    /// gets the keyboard next.
    open: Option<Key>,
    take: Option<Key>,
    /// What is written to each, kept until it has arrived.
    drafts: HashMap<Key, String>,
    /// On its way, and what came of it: None when it was sent, else why it wasn't.
    going: HashSet<Key>,
    said: HashMap<Key, (Option<String>, Instant)>,
    /// What is on its way to these is a button's words: what is written to them stays.
    aside: HashSet<Key>,
    /// The one that was started again last: its row stays for a moment, and the key repeats.
    again: Option<(Key, Instant)>,
    back: Arc<Mutex<Vec<(Key, Result<String, String>)>>>,
    /// The field that had the keyboard when it was last drawn: its keys aren't the shell's.
    typing: Option<Key>,
    /// The one that had it in the last frame: it stays while it is written in, whatever its agent begins to ask meanwhile.
    had: Option<Key>,
    /// The task of an agent about to start that takes none on its command line (`STerm::open_tree`).
    pub first: Option<String>,
    /// The roster's width while its edge is dragged; the settings get it once it is let go.
    width: Option<f32>,
    /// The card beside the rail.
    peek: Option<Peek>,
    /// The failures the user has put away, by when each happened: a later one of the same agent asks again.
    dismissed: HashMap<Key, Option<i64>>,
    /// Those that stand first, in their order, and since when the top one has been there with its question (`answer_top`).
    needing: Vec<Key>,
    top: Option<(Key, String, Instant)>,
    /// A card is scrolled out of view above, and the head was clicked to see it.
    above: bool,
    to_top: bool,
    /// When something in the list was last clicked, while the pointer has not left it.
    clicked: Option<Instant>,
}

impl Telling {
    /// Whether a field has the keyboard, or is about to.
    pub(super) fn typing(&self) -> bool {
        self.typing.is_some()
    }

    pub(super) fn opening(&self) -> bool {
        self.take.is_some()
    }

    /// Opens the row of the agent at `key` with its field in it, and the keyboard there.
    fn write_to(&mut self, key: Key) {
        if self.sent(key) {
            self.said.remove(&key);
        }
        (self.open, self.take) = (Some(key), Some(key));
    }

    /// Somebody needs the user.
    pub(super) fn needed(&self) -> bool {
        !self.needing.is_empty()
    }

    /// Whether the list in `r` holds still: while the pointer moves over it and, after a click there, for as long as the pointer
    /// stays (but not for ever). The next card doesn't come under a finger that is about to click again.
    fn holds(&mut self, ui: &egui::Ui, r: Rect) -> bool {
        let (inside, still, pressed) = ui.input(|i| (i.pointer.hover_pos().is_some_and(|p| r.contains(p)), i.pointer.time_since_last_movement(), i.pointer.any_pressed()));
        self.clicked = if !inside { None } else if pressed { Some(Instant::now()) } else { self.clicked };
        let clicked = self.clicked.is_some_and(|t| t.elapsed().as_secs_f32() < CLICKED_S);
        if clicked {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        inside && (still < HELD_S || clicked)
    }

    /// Whether the one at `key` does.
    pub(super) fn needs(&self, key: Key) -> bool {
        self.needing.contains(&key)
    }

    /// `Ctrl+Shift+1` to `3` answer this one.
    fn answers(&self, key: Key) -> bool {
        self.top.as_ref().is_some_and(|t| t.0 == key)
    }

    /// How many of this window's do.
    pub(super) fn needed_here(&self) -> usize {
        self.needing.iter().filter(|k| k.0.is_none()).count()
    }

    /// The failure of the agent at `key`, which happened at `since`, was put away.
    pub(super) fn put_away(&self, key: Key, since: Option<i64>) -> bool {
        self.dismissed.get(&key) == Some(&since)
    }

    /// It was sent a moment ago.
    fn sent(&self, key: Key) -> bool {
        self.said.get(&key).is_some_and(|(why, at)| why.is_none() && at.elapsed() < SENT)
    }
}

/// The agent whose row floats beside the rail: since when, when the pointer was last on its tile or the card, and where the
/// card was drawn.
struct Peek {
    key: Key,
    since: f64,
    seen: f64,
    card: Rect,
}

/// How long a row says "Sent".
const SENT: Duration = Duration::from_secs(3);
/// How long a message that wasn't sent shows beside the rail by itself.
const UNDONE: Duration = Duration::from_secs(8);
/// How long the pointer rests on a tile of the rail before its card shows, and how long the card stays once it has left.
const PEEK_S: f64 = 0.12;
const LEAVE_S: f64 = 0.3;

/// Why a message wasn't sent, for the row: the advice to look with `s-term read` is for agents.
fn plain(why: &str) -> String {
    let cut = why.find("; check with `").or_else(|| why.find(" Check with `")).unwrap_or(why.len());
    let s = why[..cut].trim_end();
    if s.ends_with('.') || s.is_empty() { s.to_string() } else { format!("{s}.") }
}

/// Whom the shortcut writes to: of the agents that can be told something, the first with a question to answer, else one that
/// failed or finished, the one that has waited longest; then those that idle, and those that work. The focused pane's comes
/// last, since the keyboard is there already. `who`: each one's key, whether it is focused, whether it asks, its state, and
/// since when.
fn whom(who: &[(Key, bool, bool, Option<State>, Option<i64>)]) -> Option<Key> {
    let rank = |asks: bool, s: Option<State>| match s {
        Some(State::Blocked) if asks => 0,
        Some(State::Error | State::Done) => 1,
        Some(State::Working) => 3,
        _ => 2,
    };
    who.iter().min_by_key(|(_, focused, asks, s, since)| (*focused, rank(*asks, *s), since.unwrap_or(i64::MAX))).map(|w| w.0)
}

/// Whether a row has its field: when its agent can be told something, and it was asked for. One that is being written in keeps
/// it, for without it the next keys would be the pane's.
fn has_field(can: bool, sent: bool, asked: bool, had: bool) -> bool {
    !sent && (had || can && asked)
}

/// What drawing the rows goes by: the list's cards that stand open, and how wide it is.
struct List<'a> {
    look: &'a Look,
    open: &'a [Key],
    turn: Option<f64>,
    w: f32,
    /// One row in the card beside the rail, with all it can open to.
    float: bool,
    /// While Alt is held: the tabs in the order Alt+1 to Alt+9 go by.
    keys: Vec<usize>,
}

/// A project's rows (or the other windows'), and the heading over them.
struct Group {
    /// None: the agents of other windows, or (with no name) those that need the user.
    project: Option<Project>,
    name: String,
    rows: Vec<Row>,
}

impl Group {
    fn head_h(&self) -> f32 {
        if self.name.is_empty() {
            return 0.0;
        }
        HEAD_UNDER + HEAD_H + if self.project.as_ref().is_some_and(|p| p.branch.is_some()) { BRANCH_H } else { 0.0 }
    }

    /// Whether the row at `i` is the first of a split tab's here, and has the tab's name over it.
    fn tied(&self, i: usize) -> Option<&(String, bool)> {
        self.rows[i].tie.as_ref().filter(|_| i == 0 || self.rows[i - 1].tab != self.rows[i].tab)
    }
}

/// Where the tab `from` goes when it is let go before the `slot`th of `tabs` (a section's, in their order): its new index
/// among all tabs, or None where it stays.
fn slot_of(tabs: &[usize], from: usize, slot: usize) -> Option<usize> {
    let own = tabs.iter().position(|&t| t == from)?;
    if slot == own || slot == own + 1 {
        return None;
    }
    let to = match tabs.get(slot) {
        Some(&next) => if from < next { next - 1 } else { next },
        None => *tabs.last()?,
    };
    Some(to)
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
    /// The rows of this window's tabs: the section each is in, and where it was drawn. And the tab whose row is being
    /// dragged, or was just let go (true).
    rows: Vec<(usize, usize, Rect)>,
    section: usize,
    drag: Option<(usize, bool)>,
}

/// The foot: the plan limit that presses most, told as the AI usage panel does (what is left of it), what today has cost, and
/// the lines of its tooltip.
#[derive(Default)]
struct Foot {
    limit: Option<Left>,
    /// What today has cost, as `usage_ui::Spend::today` tells it: the figure and the words after it.
    today: Option<(String, String)>,
    tip: Vec<String>,
}

/// What an agent's row says it does (what it says itself, or its state in a word) and since when, and in which ink. The time is in
/// the words, once it has been a minute: beside the name it took the room the name needs, and said of what it was the time to nobody.
fn caption(look: &Look, tool: &str, state: Option<State>, msg: Option<&str>, since: Option<i64>, now: i64) -> (String, Color32) {
    let msg = msg.map(str::trim).filter(|m| !m.is_empty());
    let held = since.map(|t| now - t).filter(|s| *s >= 60).map(words::short);
    let with = |head: String| msg.map_or(head.clone(), |m| format!("{head} · {m}"));
    let ago = |head: &str| held.as_ref().map_or(head.to_string(), |t| format!("{head} {t} ago"));
    match state {
        Some(State::Blocked) => (msg.map_or_else(|| waits(false, held.as_deref()), |m| held.as_ref().map_or(m.to_string(), |t| format!("{t} · {m}"))), look.warn),
        Some(State::Working) => (match (&held, msg) {
            (Some(t), Some(m)) => format!("{t} · {m}"),
            (Some(t), None) => format!("Working {t}"),
            (None, m) => m.unwrap_or("Working").to_string(),
        }, look.ink2),
        // (Its mark is a tick: with the time that is enough.)
        Some(State::Done) => (match (&held, msg) {
            (Some(t), Some(m)) => format!("{t} ago · {m}"),
            _ => with(ago("Done")),
        }, look.ink2),
        Some(State::Error) => (with(ago("Failed")), look.ink2),
        _ => (held.map_or_else(|| if since.is_some() { "Idle" } else { tool_name(tool) }.to_string(), |t| format!("Idle {t}")), look.ink2),
    }
}

/// How long a card has been there, as its second line says it.
fn waits(failed: bool, held: Option<&str>) -> String {
    match (failed, held) {
        (false, Some(t)) => format!("Waiting {t}"),
        (false, None) => "Waiting for you".into(),
        (true, Some(t)) => format!("Failed {t} ago"),
        (true, None) => "Failed just now".into(),
    }
}

/// What an agent needs the user for, if anything.
/// `away`: its failure was put away.
fn asks(a: &AgentPane, away: bool) -> Option<Ask> {
    use crate::status::Wait;
    let failed = match a.state {
        Some(State::Blocked) => false,
        Some(State::Error) if !away => true,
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
    // (A menu that isn't told whole, and a dialog, need the pane.)
    let free = !failed && a.menu.is_none() && !matches!(a.wait, Some(Wait::Permission | Wait::Auth));
    Some(Ask { said, failed, menu, free, since: a.since })
}

/// The agents that need the user, in the order they stand in: those that wait before those that failed, each by how long, so
/// that a new one comes under those that were there. `asking`: each one's key, whether it failed, and since when. While the list
/// is held (the pointer moves over it) it stays as it `was`: nobody comes, and one that was just answered doesn't go.
fn who_first(mut asking: Vec<(Key, bool, Option<i64>)>, was: &[Key], held: bool) -> Vec<Key> {
    if held {
        return was.to_vec();
    }
    asking.sort_by_key(|(key, failed, since)| (*failed, since.unwrap_or(i64::MAX), *key));
    asking.into_iter().map(|a| a.0).collect()
}

/// The groups with the rows of `first` taken out of their sections and put before them, each with the project it works in when
/// there are several. A section stays, also when it has no other row: its branch and its changes are still there.
fn raise(mut groups: Vec<Group>, first: &[Key]) -> Vec<Group> {
    let several = groups.len() > 1;
    let mut up: Vec<Row> = Vec::new();
    for key in first {
        for g in &mut groups {
            if let Some(i) = g.rows.iter().position(|r| r.key() == *key) {
                let row = g.rows.remove(i);
                let from = several.then(|| if g.project.is_some() { g.name.clone() } else { "In another window".into() });
                up.push(Row { raised: true, tie: None, from, ..row });
            }
        }
    }
    groups.retain(|g| g.project.is_some() || !g.rows.is_empty());
    if !up.is_empty() {
        groups.insert(0, Group { project: None, name: String::new(), rows: up });
    }
    groups
}

/// How long the pointer has to rest on the list before it counts as gone: then who needs the user may come and go again.
const HELD_S: f32 = 1.5;
/// And after a click in it, while the pointer stays.
const CLICKED_S: f32 = 8.0;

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

/// The latest thing that happened in a shell, for its row: the command and, once it has run for a moment, since when; or how
/// long ago it ended.
fn did(who: &super::ident::Ident, shell: &str) -> (String, bool, Option<String>) {
    let said = who.ran.clone().unwrap_or_else(|| shell.to_string());
    let Some(run) = who.run.as_ref().filter(|_| who.ran.is_some()) else { return (said, false, None) };
    match (run.running(), run.started, run.ended) {
        (true, Some(t), _) if t.elapsed().as_millis() > 900 => (said, true, Some(words::short(t.elapsed().as_secs() as i64))),
        (false, _, Some(t)) => (said, false, Some(words::ago(t.elapsed().as_secs() as i64)).filter(|_| t.elapsed().as_secs() >= 60)),
        _ => (said, false, None),
    }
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

/// A project's name on the rail: the word of it that says most ("guitar" of "s-guitar-tabs"), as much as fits.
fn rail_name(name: &str) -> String {
    let word = name.split(|c: char| !c.is_alphanumeric()).find(|w| w.chars().count() > 2).unwrap_or(name);
    if word.chars().count() <= 8 { word.to_string() } else { word.chars().take(6).chain(['…']).collect() }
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
    let (fill, ink) = if quiet { (crate::theme::lerp_color(look.frame, a.hue, 0.28), look.ink_of(a.hue)) } else { (a.hue, TILE_INK) };
    p.rect_filled(Rect::from_center_size(c, vec2(d, d)), 8.0, fill);
    let r = if a.tool == "codex" { 7.5 } else { 5.0 };
    tool_glyph(a.tool, p, c - vec2(0.0, if tag.is_some() { 5.0 } else { 0.0 }), r, ink, 0.0);
    if let Some(t) = tag {
        p.text(c + vec2(0.0, 7.5), Align2::CENTER_CENTER, t, look::ui(11.0, W::SemiBold), ink);
    }
}

/// What starts an agent whose program ended again.
const AGAIN: &str = "Start again";

/// An agent's row laid out: its name, and what it opens to, from the top: the question, the answers and the lines they flow
/// into, the field, and what is said under it.
struct Lay {
    name: Arc<egui::Galley>,
    /// What the name's second line adds to the row; how high it is as a row, and open.
    more: f32,
    shut: f32,
    h: f32,
    q: Option<Arc<egui::Galley>>,
    labels: Vec<String>,
    widths: Vec<f32>,
    lines: Vec<Vec<usize>>,
    /// The field's top and height.
    field: Option<(f32, f32)>,
    note: Option<(f32, Arc<egui::Galley>)>,
}

/// The field: its font, the room over and under its text, what its text leaves at the left and right (for the arrow), and
/// how many lines it grows to.
const FIELD_PAD: f32 = 6.5;
const FIELD_L: f32 = 9.0;
const FIELD_R: f32 = 29.0;
const FIELD_ROWS: f32 = 5.0;

fn field_font() -> egui::FontId {
    look::ui(12.5, W::Regular)
}

/// How high the field is for `text`, `w` wide.
fn field_h(p: &egui::Painter, text: &str, w: f32) -> f32 {
    let line = p.fonts(|f| f.row_height(&field_font()));
    let h = p.layout(text.to_string(), field_font(), Color32::WHITE, w - FIELD_L - FIELD_R).size().y;
    (h.clamp(line, line * FIELD_ROWS) + 2.0 * FIELD_PAD).ceil()
}

/// What the user did in the field.
struct Typed {
    /// It has the keyboard.
    on: bool,
    send: bool,
    /// Esc, or left with nothing in it.
    done: bool,
    changed: bool,
}

/// The field in `r`, for what is written to an agent: Enter sends, Shift+Enter begins a line. `take` gives it the keyboard;
/// while `busy` (it is on its way) it can't be changed.
#[allow(clippy::too_many_arguments)]
fn compose(ui: &mut egui::Ui, look: &Look, r: Rect, id: Id, text: &mut String, hint: &str, take: bool, busy: bool) -> Typed {
    let had = ui.memory(|m| m.has_focus(id));
    // (Shift+Enter is the text edit's own: `Modifiers::matches_logically` would take it for Enter.)
    let (enter, esc) = ui.input(|i| {
        let pressed = |k: egui::Key| i.events.iter().any(|e| matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. } if *key == k && !modifiers.shift));
        (pressed(egui::Key::Enter), pressed(egui::Key::Escape))
    });
    let t = ui.ctx().animate_bool_with_time(id.with("on"), had && !busy, 0.1);
    let hot = ui.ctx().animate_bool_with_time(id.with("h"), ui.rect_contains_pointer(r), 0.1);
    let p = ui.painter().clone();
    p.rect_filled(r, 7.0, look.sunk);
    let w = 1.0 + 0.5 * t;
    let edge = crate::theme::lerp_color(crate::theme::lerp_color(look.line, look.ink3, 0.5 * hot), look.accent, t);
    p.rect_stroke(r.shrink(w / 2.0), 7.0, Stroke::new(w, edge));
    let inner = Rect::from_min_max(pos2(r.min.x + FIELD_L, r.min.y + FIELD_PAD), pos2(r.max.x - FIELD_R, r.max.y - FIELD_PAD));
    let mut fui = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    fui.set_clip_rect(ui.clip_rect().intersect(r.shrink(1.0)));
    let edit = egui::TextEdit::multiline(text)
        .id(id)
        .frame(false)
        .margin(egui::Margin::ZERO)
        .font(field_font())
        .text_color(if busy { look.ink3 } else { look.ink1 })
        .hint_text(egui::RichText::new(hint).color(look.ink3))
        .desired_rows(1)
        .desired_width(inner.width())
        .return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter))
        .interactive(!busy);
    let resp = egui::ScrollArea::vertical().id_salt(id.with("scroll")).max_height(inner.height()).min_scrolled_height(0.0).auto_shrink(false).drag_to_scroll(false).show(&mut fui, |ui| ui.add(edit)).inner;
    if take && !busy {
        resp.request_focus();
        // (After what is there already.)
        if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(text.chars().count()))));
            st.store(ui.ctx(), id);
        }
    }
    let empty = text.trim().is_empty();
    let left = resp.lost_focus();
    // The arrow sends as well; it is filled only once there is something to send.
    let a = Rect::from_center_size(pos2(r.max.x - 15.0, r.max.y - r.height().min(28.0) / 2.0), vec2(20.0, 20.0));
    let mut send = had && enter;
    if busy {
        look::arc(&p, a.center(), 13.0, look.ink2, Some(ui.input(|i| i.time)));
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    } else {
        let b = ui.interact(a, id.with("send"), CLICK);
        b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !empty, "Send"));
        if !empty {
            p.rect_filled(a, 6.0, crate::theme::lerp_color(look.accent, Color32::WHITE, if b.hovered() { 0.12 } else { 0.0 }));
            if b.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }
        icons::draw(&p, Icon::ArrowUp, icons::center_rect(a.center(), 12.0), if empty { look.ink3.gamma_multiply(0.6) } else { look.on_accent });
        send |= b.on_hover_text("Send (Enter). Shift+Enter begins a line, Esc closes").clicked();
    }
    send &= !empty && !busy;
    // (egui lets go of the focus by itself on Esc.)
    let done = !send && ((esc && (had || left)) || (left && empty));
    if send || (done && had) {
        ui.memory_mut(|m| m.surrender_focus(id));
    }
    Typed { on: ui.memory(|m| m.has_focus(id)), send, done, changed: resp.changed() }
}

/// Where a card's question begins: on the line where a row says what its agent does.
const Q_TOP: f32 = 23.0;

/// Where the field of an agent that asks nothing begins: under the line that says what it does.
const SAID_H: f32 = 38.0;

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
    p.rect_filled(r, PILL_H / 2.0, look.lit(look.warn_fill, 0.25 * hot));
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
        let mut tip = self.name.clone();
        if let Some(pl) = &self.place {
            tip.push_str(&format!("  ·  {pl}"));
        }
        if self.hidden {
            tip.push_str("  ·  behind the maximized pane");
        }
        if self.agent.is_none() && self.time.is_some() {
            tip.push_str(&format!("\n{}: {}", if self.idle { "Last" } else { "Runs" }, self.did));
        }
        if let Some(code) = self.exit {
            tip.push_str(&format!("\nIt failed: exit {code}"));
        }
        if let Some(a) = &self.agent {
            tip.push_str(&format!("\n{}", a.ask.as_ref().map_or(&a.say, |c| &c.said)));
            if let Some(c) = a.edits.as_ref().and_then(changed_words) {
                tip.push_str(&format!("\n{c}"));
            }
        }
        tip.push_str(if self.window.is_some() { "\nClick to go to it in its window" } else { "\nDouble-click to rename, drag to move" });
        tip
    }
}

impl STerm {
    /// An agent as its row says it.
    fn live_row(&self, look: &Look, a: &AgentPane, hue: Color32, now: i64) -> Live {
        // One that works and says nothing of it: the last thing its log names, if that is of this turn.
        let snap = self.sidebar.usage.snapshot();
        let step = crate::usage_ui::live_of(snap.as_deref(), &self.sidebar.usage_ui, a).and_then(|l| l.step.as_ref()).filter(|(_, at)| a.state == Some(State::Working) && a.since.is_none_or(|t| *at >= t - 2));
        let msg = a.msg.as_deref().filter(|m| !m.trim().is_empty()).or(step.map(|s| s.0.as_str()));
        let (say, ink) = caption(look, a.tool, a.state, msg, a.since, now);
        let edits = self.idents.edits.get(&a.pgid).copied().filter(|e| e.files > 0);
        let away = self.telling.put_away((a.window, a.pane), a.since);
        Live { tool: a.tool, pgid: a.pgid, hue, state: a.state, say, ink, edits, ask: asks(a, away), ended: None }
    }

    /// An agent whose program ended, in the pane it ran in: its row stays as it was called and coloured. One that quit with an
    /// error needs the user, as one that failed does.
    fn ended_row(&self, look: &Look, pane: PaneId, e: &super::ident::Ended, now: i64) -> Live {
        let bad = e.code.filter(|c| crate::commands::failure(*c) && !self.telling.put_away((None, pane), Some(e.at)));
        let ask = bad.map(|c| Ask { said: format!("Its program ended with exit {c}"), failed: true, menu: None, free: false, since: Some(e.at) });
        let state = if ask.is_some() { Some(State::Error) } else { Some(State::Idle) };
        Live { tool: e.tool, pgid: 0, hue: e.hue, state, say: format!("Ended {}", words::ago(now - e.at)).replace("Ended now", "Ended"), ink: look.ink3, edits: None, ask, ended: Some(e.again.clone()) }
    }

    /// The tabs in the order the roster lists them, which is what Alt+1 to Alt+9 and the next and previous tab go by: by the
    /// first section a pane of each is in.
    pub(super) fn tab_order(&self) -> Vec<usize> {
        let list = self.projects.list();
        let first = |t: &super::Tab| {
            let mut ids = Vec::new();
            t.root.leaves(&mut ids);
            ids.iter().filter_map(|id| self.idents.by_pane.get(id)).filter_map(|w| list.iter().position(|p| p.root == w.root)).min().unwrap_or(usize::MAX)
        };
        let mut order: Vec<usize> = (0..self.tabs.len()).collect();
        order.sort_by_key(|&i| (first(&self.tabs[i]), i));
        order
    }

    /// What the roster shows this frame: a group per project, then the agents of other windows.
    fn roster_model(&self, look: &Look) -> Vec<Group> {
        let now = crate::history::now();
        let shell = std::env::var("SHELL").ok().and_then(|s| s.rsplit('/').next().map(String::from)).unwrap_or_else(|| "shell".into());
        let mut groups: Vec<Group> = self.projects.list().iter().map(|p| Group { project: Some(p.clone()), name: p.name.clone(), rows: Vec::new() }).collect();
        for (ti, t) in self.tabs.iter().enumerate() {
            let mut ids = Vec::new();
            t.root.leaves(&mut ids);
            let split = ids.len() > 1;
            let tie = match (&t.custom_title, t.broadcast) {
                (name, true) if split => Some((name.clone().unwrap_or_else(|| "Typing goes to all of these".into()), true)),
                (Some(name), _) if split => Some((name.clone(), false)),
                _ => None,
            };
            for id in ids {
                let (Some(p), Some(who)) = (self.panes.get(&id), self.idents.by_pane.get(&id)) else { continue };
                let agent = self.sidebar.agents.iter().find(|a| a.window.is_none() && a.pane == id).map(|a| self.live_row(look, a, who.hue.unwrap_or(look.accent), now));
                let agent = agent.or_else(|| who.ended.as_ref().map(|e| self.ended_row(look, id, e, now)));
                let focused = ti == self.active && t.focus == id;
                let (did, running, time) = did(who, &shell);
                let row = Row {
                    window: None,
                    pane: id,
                    name: who.name.clone(),
                    place: if who.branch.is_some() { who.where_() } else { who.place.clone() },
                    agent,
                    icon: if t.broadcast { Icon::Broadcast } else if self.launched(id).is_some() { Icon::Play } else { Icon::Terminal },
                    did,
                    running,
                    idle: who.idle,
                    focused,
                    attention: p.attention.as_ref().filter(|_| !focused).map(|a| super::chrome::attention_color(a, &self.theme)),
                    hidden: t.zoomed.is_some_and(|z| z != id),
                    exit: who.run.as_ref().filter(|c| !c.running() && c.failed()).and_then(|c| c.code),
                    time,
                    tab: Some(ti),
                    split,
                    tie: tie.clone(),
                    raised: false,
                    from: None,
                };
                match groups.iter_mut().find(|g| g.project.as_ref().is_some_and(|p| p.root == who.root)) {
                    Some(g) => g.rows.push(row),
                    None => {
                        let name = who.project.clone().or_else(|| who.place.clone()).unwrap_or_default();
                        groups.push(Group { project: Some(Project { root: who.root.clone(), name: name.clone(), branch: who.branch.clone(), ..Default::default() }), name, rows: vec![row] });
                    }
                }
            }
        }
        groups.retain(|g| !g.rows.is_empty());
        // The agents of other windows, each with the colour and name its window gives it.
        let others: Vec<Row> = self.sidebar.agents.iter().enumerate().filter(|(_, a)| a.window.is_some()).map(|(j, a)| {
            let hue = crate::theme::agent_hue(&self.theme, a.hue.unwrap_or(a.pane as usize + j));
            let name = Some(a.name.clone()).filter(|n| !n.is_empty()).or_else(|| crate::history::clean_title(&a.title).filter(|t| !["claude", "codex", "agy"].contains(&t.to_lowercase().as_str()))).unwrap_or_else(|| tool_name(a.tool).to_string());
            Row {
                window: a.window,
                pane: a.pane,
                name,
                place: Some(format!("other window · tab {}", a.tab + 1)),
                agent: Some(self.live_row(look, a, hue, now)),
                icon: Icon::Terminal,
                did: String::new(),
                running: false,
                idle: false,
                focused: false,
                attention: None,
                hidden: false,
                exit: None,
                time: None,
                tab: None,
                split: false,
                tie: None,
                raised: false,
                from: None,
            }
        }).collect();
        if !others.is_empty() {
            groups.push(Group { project: None, name: "Other windows".into(), rows: others });
        }
        groups
    }

    /// The foot's figures, of the AI tools turned on: the plan limit that presses most, and what today has cost.
    fn foot(&self) -> Foot {
        let Some(s) = self.sidebar.usage.snapshot().filter(|_| self.config.any_ai_tool()) else { return Foot::default() };
        let (cfg, state) = (&self.config, &self.sidebar.usage_ui);
        let tools: Vec<_> = [(cfg.show_claude, &s.claude), (cfg.show_codex, &s.codex), (cfg.show_antigravity, &s.agy)].into_iter().filter(|t| t.0).map(|t| t.1).collect();
        let spend = crate::usage_ui::spent_in(state, crate::usage::Window::Today, &tools);
        let mut limits = crate::usage_ui::limits(&s, state, cfg);
        let mut tip: Vec<String> = limits.iter().map(|l| [Some(format!("{}: {}", l.label, l.left())), l.resets()].into_iter().flatten().collect::<Vec<_>>().join(", ")).collect();
        tip.extend(spend.notes());
        let at = crate::usage_ui::pressing(&limits).and_then(|l| limits.iter().position(|x| std::ptr::eq(x, l)));
        Foot { limit: at.map(|i| limits.swap_remove(i)), today: Some(spend.today()), tip }
    }

    /// Whether a window `width` wide has the rail in place of the roster: an open inspector or Review needs the room sooner.
    pub(super) fn roster_narrow(&self, width: f32) -> bool {
        width < if self.sidebar.open || self.sidebar.viewer_active() { NARROW_BESIDE } else { NARROW }
    }

    /// The roster's width, as it was dragged (never most of the window), or the rail's.
    pub(super) fn roster_width(&self, narrow: bool) -> f32 {
        if narrow {
            return RAIL_W;
        }
        self.telling.width.unwrap_or(self.config.roster_width).min(self.ctx.screen_rect().width() * 0.45).clamp(ROSTER_MIN, ROSTER_MAX)
    }

    /// The roster's right edge: a drag makes it wider or narrower, a double click puts back the width it had at first.
    fn roster_edge(&mut self, ui: &mut egui::Ui, look: &Look, full: Rect) {
        let r = Rect::from_min_max(pos2(full.max.x - 7.0, full.min.y + 60.0), full.max);
        let id = Id::new("s-term-roster-edge");
        let resp = ui.interact(r, id, CLICK_DRAG);
        let held = resp.dragged();
        let t = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered() || held, 0.12);
        if t > 0.0 {
            ui.painter().rect_filled(Rect::from_min_max(pos2(full.max.x - 4.0, r.min.y + 8.0), pos2(full.max.x - 2.0, r.max.y - 16.0)), 1.0, if held { look.accent } else { look.ink3.gamma_multiply(t) });
        }
        if resp.hovered() || held {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if resp.double_clicked() {
            self.telling.width = None;
            self.config.roster_width = crate::config::Config::default().roster_width;
        } else if held {
            if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.drag_delta().x != 0.0 || self.telling.width.is_some()) {
                self.telling.width = Some((p.x - full.min.x + 3.0).round().clamp(ROSTER_MIN, ROSTER_MAX));
            }
        } else if let Some(w) = self.telling.width.take() {
            // (Only now: each change of a setting is saved.)
            self.config.roster_width = w;
        }
    }

    // ------------------------------------------------------------------------------- telling agents

    /// Types `text` into the agent at `key` and sends it, off this thread: `Handle::send` waits until the agent's input box
    /// shows it. `starting`: the agent was just started, and gets a while to be ready. `told_back` takes in what came of it.
    pub(super) fn tell(&mut self, key: (Option<u32>, PaneId), text: String, starting: bool) {
        let handle = self.panes.get(&key.1).filter(|_| key.0.is_none()).map(|p| p.handle());
        self.telling.said.remove(&key);
        self.telling.going.insert(key);
        if !self.telling.aside.contains(&key) {
            self.telling.drafts.insert(key, text.clone());
        }
        let (back, ctx) = (self.telling.back.clone(), self.ctx.clone());
        let work = move || {
            let r = match (key.0, handle) {
                // (That window goes by its own setting, and says so when it doesn't take it.)
                (Some(window), _) => crate::peers::request(window, &format!("send {}\n{text}", key.1)),
                (None, Some(h)) if starting => h.send_first(&text),
                (None, Some(h)) => h.send(&text),
                (None, None) => Err("That pane was closed.".into()),
            };
            back.lock().unwrap_or_else(|e| e.into_inner()).push((key, r));
            ctx.request_repaint();
        };
        let _ = std::thread::Builder::new().name("s-term-tell".into()).spawn(work);
    }

    /// Takes in what came of the messages: one that arrived leaves its field, one that didn't stays there, with why.
    fn told_back(&mut self) {
        let back = std::mem::take(&mut *self.telling.back.lock().unwrap_or_else(|e| e.into_inner()));
        let t = &mut self.telling;
        for (key, r) in back {
            t.going.remove(&key);
            let aside = t.aside.remove(&key);
            match r {
                Ok(_) => {
                    if !aside {
                        t.drafts.remove(&key);
                    }
                    t.said.insert(key, (None, Instant::now()));
                    if t.open == Some(key) {
                        t.open = None;
                    }
                }
                Err(why) => {
                    t.said.insert(key, (Some(plain(&why)), Instant::now()));
                    t.open = Some(key);
                }
            }
        }
    }

    /// The shortcut: opens the field of the agent that most needs a word (`whom`).
    pub(super) fn write_to_agent(&mut self) {
        let look = self.look.clone();
        let others = self.config.agent_messages;
        let who: Vec<_> = self.roster_model(&look).iter().flat_map(|g| &g.rows).filter(|r| r.hint(others).is_some()).filter_map(|r| {
            let a = r.agent.as_ref()?;
            let since = self.sidebar.agents.iter().find(|p| (p.window, p.pane) == r.key()).and_then(|p| p.since);
            Some((r.key(), r.focused, a.ask.is_some(), a.state, since))
        }).collect();
        match whom(&who) {
            Some(key) => self.telling.write_to(key),
            None => self.zoom_hud = Some(("No agent to write to".into(), Instant::now())),
        }
    }

    /// Opens the field of the agent in `pane` with `text` in it, unsent.
    pub(super) fn write_draft(&mut self, pane: PaneId, text: String) {
        // (Under what was being written to it, if there was something.)
        let d = self.telling.drafts.entry((None, pane)).or_default();
        *d = if d.trim().is_empty() || *d == text { text } else { format!("{}\n{text}", d.trim_end()) };
        self.telling.write_to((None, pane));
    }

    /// Screenshot mode's `reply=<text>`: the field of the first agent that finished, with this typed.
    pub(super) fn reply_demo(&mut self, text: &str) {
        let done = self.sidebar.agents.iter().find(|a| a.window.is_none() && a.state == Some(State::Done)).or_else(|| self.sidebar.agents.iter().find(|a| a.state == Some(State::Done))).map(|a| (a.window, a.pane));
        if let Some(key) = done {
            self.telling.drafts.insert(key, text.to_string());
            self.telling.write_to(key);
        }
    }

    /// An agent's row laid out, `w` wide: its name on two lines before it is cut, and all it can open to. `float`: in the card
    /// beside the rail, where the field always shows.
    fn lay(&self, p: &egui::Painter, look: &Look, row: &Row, w: f32, float: bool) -> Option<Lay> {
        let a = row.agent.as_ref()?;
        let key = row.key();
        let span = w - NAME_X - 10.0;
        let quiet = a.ask.is_none() && matches!(a.state, None | Some(State::Idle));
        let mark = if !quiet { 30.0 } else if row.attention.is_some() { 27.0 } else { 10.0 };
        let cut = |s: &str, font, ink, w: f32, rows| {
            let mut job = egui::text::LayoutJob::simple(s.to_string(), font, ink, w.max(24.0));
            (job.wrap.max_rows, job.wrap.overflow_character) = (rows, Some('…'));
            p.layout_job(job)
        };
        let name = cut(&row.name, look::ui(13.0, W::SemiBold), look.ink1, w - NAME_X - mark, 2);
        let more = if name.rows.len() > 1 { (name.size().y - name.rows[0].height()).round() } else { 0.0 };
        let shut = LIVE_H + more;
        // ---- the question, up to three lines
        let q = a.ask.as_ref().map(|c| cut(&c.said, look::ui(13.0, W::Regular), look.ink1, span, 3));
        let mut y = q.as_ref().map_or(SAID_H, |q| Q_TOP + FROM_H + q.size().y) + more;
        // ---- the answers, in the menu's order, so that `Ctrl+Shift+2` is the second one seen, flowing onto more lines when
        // they don't fit. One that failed is told to try again, or something else; one whose program ended starts again.
        let hint = row.hint(self.config.agent_messages);
        let asked = float || self.telling.open == Some(key) || a.ask.as_ref().is_some_and(|c| c.free);
        let writes = has_field(hint.is_some(), self.telling.sent(key), asked, self.telling.had == Some(key));
        let labels: Vec<String> = match &a.ask {
            Some(c) if c.failed => match &a.ended {
                Some(again) => again.iter().map(|_| AGAIN.to_string()).collect(),
                None => hint.filter(|_| !writes).map(|_| ["Try again", "Reply"].map(String::from)).into_iter().flatten().collect(),
            },
            Some(c) => c.menu.as_ref().map(|m| m.options.iter().map(|o| crate::ctl::answer_label(o)).collect()).unwrap_or_default(),
            None => Vec::new(),
        };
        let widths: Vec<f32> = labels.iter().map(|l| look::button_w(p, l, 24.0).min(span)).collect();
        // (A failure's × stands at the end of its buttons' line.)
        let x_w = if a.ask.as_ref().is_some_and(|c| c.failed) { 30.0 } else { 0.0 };
        let n = labels.len();
        let mut lines: Vec<Vec<usize>> = Vec::new();
        let mut used = f32::INFINITY;
        for i in 0..n {
            if used + 6.0 + widths[i] > span - x_w {
                lines.push(Vec::new());
                used = -6.0;
            }
            used += 6.0 + widths[i];
            if let Some(l) = lines.last_mut() {
                l.push(i);
            }
        }
        if lines.is_empty() && x_w > 0.0 && !writes {
            lines.push(Vec::new());
        }
        if !lines.is_empty() {
            y += 8.0 + lines.len() as f32 * 24.0 + (lines.len() - 1) as f32 * 6.0;
        }
        // ---- the field, and under it why what was written didn't arrive
        let field = writes.then(|| {
            let at = y + 8.0;
            let h = field_h(p, self.telling.drafts.get(&key).map(String::as_str).unwrap_or(""), span);
            y = at + h;
            (at, h)
        });
        let why = self.telling.said.get(&key).and_then(|(why, _)| why.as_deref()).filter(|_| writes).map(|why| (why, look.bad));
        // (Until the agent says it goes on, its card says that the answer went.)
        let note = why.or((q.is_some() && self.telling.sent(key)).then_some(("Sent", look.good))).map(|(said, ink)| {
            let g = cut(said, look::ui(12.0, W::Regular), ink, span, 4);
            let at = y + 6.0;
            y = at + g.size().y;
            (at, g)
        });
        let h = if q.is_none() && field.is_none() { shut } else { (y + 10.0).max(shut).ceil() };
        Some(Lay { name, more, shut, h, q, labels, widths, lines, field, note })
    }

    /// The roster in `ui.max_rect()` (as wide as `roster_width`, the window's height). Returns what was clicked, for `apply_acts`.
    pub(super) fn roster(&mut self, ui: &mut egui::Ui) -> Vec<Act> {
        let mut acts = Vec::new();
        let look = self.look.clone();
        let full = ui.max_rect();
        self.told_back();
        let was = self.telling.typing.take();
        self.telling.had = was;
        self.telling.peek = None;
        let head = Rect::from_min_size(full.min, vec2(full.width(), 60.0));
        let over = self.telling.holds(ui, Rect::from_min_max(pos2(full.min.x, head.max.y), full.max));
        if over {
            ui.ctx().request_repaint_after(Duration::from_secs_f32(HELD_S));
        }
        let groups = self.needing_first(self.roster_model(&look), over);
        let turn = self.config.animations.then(|| ui.input(|i| i.time));
        if turn.is_some() && groups.iter().flat_map(|g| &g.rows).any(|r| r.running || r.agent.as_ref().is_some_and(|a| a.state == Some(State::Working))) {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        } else if groups.iter().flat_map(|g| &g.rows).any(|r| r.running) {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }

        // ---- head: the mark and the name, and how many agents need the user; its empty space moves the window like the
        // stage's head
        if !self.config.system_titlebar {
            s_style::shell::title_drag(ui, head, self.frame_resizing);
        }
        let p = ui.painter().clone();
        super::chrome::paint_glyph(&p, self.logo.id(), Rect::from_center_size(pos2(full.min.x + 30.0, full.min.y + 34.0), vec2(28.0, 28.0)), look.ink1);
        look::text(&p, pos2(full.min.x + 54.0, full.min.y + 34.0), Align2::LEFT_CENTER, "S-term", look::display(17.0), look.ink1, -0.1);
        let asking = groups.iter().flat_map(|g| &g.rows).filter(|r| r.agent.as_ref().is_some_and(|a| a.ask.is_some())).count();
        let mut next = false;
        if asking > 0 {
            let words = format!("{}{asking} need{} you", if self.telling.above { "↑ " } else { "" }, if asking == 1 { "s" } else { "" });
            let w = pill_w(&p, &words);
            let keys = self.keys_for("next-waiting").map(|k| format!(" ({k})")).unwrap_or_default();
            let r = Rect::from_center_size(pos2(full.max.x - EDGE - 4.0 - w / 2.0, full.min.y + 34.0), vec2(w, PILL_H));
            let tip = if self.telling.above { "Show them".to_string() } else { format!("Go to the agent that has waited longest, then to the next{keys}") };
            if pill(ui, &look, r, &words, Id::new("s-term-roster-asking")).on_hover_text(tip).clicked() {
                (self.telling.to_top, next) = (self.telling.above, !self.telling.above);
            }
        }

        // ---- the foot: plan, today's cost, the gear (the gear alone when the usage is off); over it, always in view, what
        // starts something new
        let figures = if self.config.status_bar { self.foot() } else { Foot::default() };
        // (Nothing known to show there, once the logs had time to be read: then it is as low as the gear.)
        let read = self.sidebar.usage.snapshot().is_some() || ui.input(|i| i.time) > 8.0;
        let bare = !self.config.status_bar || read && figures.limit.is_none();
        let foot = Rect::from_min_max(pos2(full.min.x, full.max.y - if bare { 56.0 } else { FOOT_H }), full.max);
        self.roster_foot(ui, &look, foot, figures, &mut acts);
        let new = Rect::from_min_max(pos2(full.min.x + EDGE, foot.min.y - 10.0 - NEW_H), pos2(full.max.x - EDGE, foot.min.y - 10.0));
        self.new_row(ui, &look, new, &mut acts);

        // ---- the list, scrolling between them
        let list = Rect::from_min_max(pos2(full.min.x, full.min.y + 60.0), pos2(full.max.x, new.min.y - 8.0));
        let open = self.open_cards(ui, &look, &groups, list, was);
        let l = List { look: &look, open: &open, turn, w: full.width(), float: false, keys: self.alt_keys(ui.ctx()) };
        let mut found = Found::default();
        let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(list).layout(egui::Layout::top_down(egui::Align::Min)));
        lui.set_clip_rect(list);
        let out = egui::ScrollArea::vertical().id_salt("s-term-roster").auto_shrink(false).drag_to_scroll(false).show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(4.0);
            for (i, g) in groups.iter().enumerate() {
                // (The first section of the map keeps its room under those that need the user.)
                found.section = i;
                self.group(ui, &l, g, i == 0, &mut found, &mut acts);
            }
            // ---- a row that is dragged goes where the line shows, among the tabs of its project
            if let (Some((from, dropped)), Some(at)) = (found.drag, ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()))) {
                let section = found.rows.iter().find(|r| r.1 == from).map(|r| r.0);
                let mut tabs: Vec<(usize, Rect)> = Vec::new();
                for (_, ti, r) in found.rows.iter().filter(|r| Some(r.0) == section) {
                    match tabs.iter_mut().find(|t| t.0 == *ti) {
                        Some(t) => t.1 = t.1.union(*r),
                        None => tabs.push((*ti, *r)),
                    }
                }
                let slot = tabs.iter().filter(|(_, r)| r.center().y < at.y).count();
                if let Some(to) = slot_of(&tabs.iter().map(|t| t.0).collect::<Vec<_>>(), from, slot) {
                    if dropped {
                        acts.push(Act::MoveTab(from, to));
                    } else {
                        let y = tabs.get(slot).map_or_else(|| tabs[slot - 1].1.max.y + GAP / 2.0, |t| t.1.min.y - GAP / 2.0);
                        ui.painter().hline(tabs[0].1.x_range(), y, Stroke::new(2.0_f32, look.accent));
                    }
                }
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            ui.add_space(8.0);
        });
        self.list_edges(ui, &look, list, out, &found.asking);

        // ---- the closed card the pointer rests on opens, and stays open until the pointer leaves the list
        if let Some(k) = found.rested {
            let mut open = open.clone();
            open.push(k);
            ui.ctx().data_mut(|d| d.insert_temp(Id::new("s-term-roster-open"), open));
            ui.ctx().request_repaint();
        }
        self.roster_rows = found.rows.iter().map(|(_, ti, r)| (*ti, r.intersect(list))).filter(|(_, r)| r.is_positive()).collect();
        if let Some((pane, pgid)) = found.changes {
            // (The panel shows the project of the pane with the focus.)
            self.settings_open = false;
            self.focus_pane(pane);
            self.sidebar.back_to(self.focused_cwd());
            self.sidebar.show_changes_of(pgid);
        }
        if next {
            self.settings_open = false;
            self.next_waiting();
        }
        self.forget_take(&groups);
        self.roster_edge(ui, &look, full);
        acts
    }

    /// `groups` with the agents that need the user first (`who_first`, `raise`). `held`: the pointer moves over the list.
    fn needing_first(&mut self, groups: Vec<Group>, held: bool) -> Vec<Group> {
        let rows = || groups.iter().flat_map(|g| &g.rows);
        let asking: Vec<_> = rows().filter_map(|r| Some((r.key(), r.agent.as_ref()?.ask.as_ref()?))).map(|(k, c)| (k, c.failed, c.since)).collect();
        let was: Vec<Key> = self.telling.needing.iter().copied().filter(|k| rows().any(|r| r.key() == *k)).collect();
        let first = who_first(asking.clone(), &was, held);
        let now = who_first(asking, &[], false);
        // What the keys answer: the top one, once it has been there for a moment with the question it has now. (In a list that is
        // held, one that was answered still stands, and one that has begun to ask isn't up there yet.)
        let top = first.iter().find(|k| now.contains(k)).or(now.first()).and_then(|k| rows().find(|r| r.key() == *k)).and_then(|r| Some((r.key(), r.agent.as_ref()?.ask.as_ref()?.said.clone())));
        if top.as_ref() != self.telling.top.as_ref().map(|(k, said, _)| (*k, said.clone())).as_ref() {
            self.telling.top = top.map(|(k, said)| (k, said, Instant::now()));
        }
        self.telling.dismissed.retain(|k, _| rows().any(|r| r.key() == *k));
        self.telling.needing = first;
        raise(groups, &self.telling.needing)
    }

    /// `Ctrl+Shift+1` to `3`: the nth answer of the agent at the top of the list, from any pane, which keeps the keyboard. A
    /// question with a free answer opens its field.
    pub(super) fn answer_top(&mut self, n: usize) {
        let look = self.look.clone();
        let say = |s: &mut Self, words: String| s.zoom_hud = Some((words, Instant::now()));
        let Some((key, _, at)) = self.telling.top.clone() else { return say(self, "No agent needs you".into()) };
        // (A question that has just come up isn't the one the key was pressed for.)
        if at.elapsed().as_secs_f64() < SETTLE_S {
            return;
        }
        let Some(row) = self.roster_model(&look).into_iter().flat_map(|g| g.rows).find(|r| r.key() == key) else { return };
        let Some((a, c)) = row.agent.as_ref().and_then(|a| Some((a, a.ask.as_ref()?))) else { return };
        match &c.menu {
            Some(m) => {
                let Some(o) = m.options.get(n) else { return say(self, format!("It has no answer {}", n + 1)) };
                say(self, format!("{}: {}", row.name, crate::ctl::answer_label(o)));
                self.apply_acts(vec![Act::Answer(row.pane, m.clone(), n)]);
            }
            None if c.failed && n == 0 && (matches!(a.ended, Some(Some(_))) || row.hint(self.config.agent_messages).is_some()) => {
                say(self, format!("{}: {}", row.name, if a.ended.is_some() { AGAIN } else { "Try again" }));
                self.try_again(&row);
            }
            None if row.hint(self.config.agent_messages).is_some() => self.telling.write_to(key),
            // (A dialog that isn't told whole, or another window's question.)
            None => self.apply_acts(vec![Act::Go(row.window, row.pane)]),
        }
    }

    /// Something was typed in `pane` since its agent ended, and may still stand at the prompt.
    fn half_typed(&self, pane: PaneId) -> bool {
        let then = self.idents.by_pane.get(&pane).and_then(|w| w.ended.as_ref()).map(|e| e.typed);
        self.panes.get(&pane).is_some_and(|p| then.is_some_and(|n| n != p.typed()) && !p.at_empty_prompt())
    }

    /// A failed agent is told to go on; one whose program ended is started again, in the same conversation.
    fn try_again(&mut self, row: &Row) {
        match row.agent.as_ref().and_then(|a| a.ended.as_ref()) {
            Some(_) if self.telling.again.is_some_and(|(k, at)| k == row.key() && at.elapsed() < SENT) => {}
            // (Its line would be run with what stands at the prompt before it.)
            Some(_) if self.half_typed(row.pane) => {
                self.settings_open = false;
                self.focus_pane(row.pane);
                self.zoom_hud = Some(("Something is typed in its shell: run it or clear it first".into(), Instant::now()));
            }
            Some(again) => {
                self.telling.again = Some((row.key(), Instant::now()));
                self.to_type.extend(again.clone().map(|line| (row.pane, line, Instant::now())));
            }
            // (Once: the card stays until the agent works again, and the key repeats.)
            None if self.telling.going.contains(&row.key()) || self.telling.sent(row.key()) => {}
            None => {
                self.telling.aside.insert(row.key());
                self.tell(row.key(), "Try again".into(), false);
            }
        }
    }

    /// A field that was to have the keyboard, but whose agent is gone or can't be told anything any more.
    fn forget_take(&mut self, groups: &[Group]) {
        let others = self.config.agent_messages;
        if self.telling.take.is_some_and(|k| !groups.iter().flat_map(|g| &g.rows).any(|r| r.key() == k && r.hint(others).is_some())) {
            self.telling.take = None;
        }
    }

    /// The cards that stand open this frame (`opened`), in the order they stand in. The card written in (`was`: its field had the keyboard) stays, and one with
    /// something unsent in it.
    fn open_cards(&self, ui: &egui::Ui, look: &Look, groups: &[Group], list: Rect, was: Option<Key>) -> Vec<Key> {
        let id = Id::new("s-term-roster-open");
        let mut taken = 12.0;
        let mut order = Vec::new();
        for (i, g) in groups.iter().enumerate() {
            taken += g.head_h() + if i == 0 { 0.0 } else { HEAD_GAP } + TIE_H * (0..g.rows.len()).filter(|&i| g.tied(i).is_some()).count() as f32;
            for r in &g.rows {
                let lay = self.lay(ui.painter(), look, r, list.width() - 2.0 * EDGE, false);
                match (r.agent.as_ref().and_then(|a| a.ask.as_ref()), &lay) {
                    (Some(c), Some(l)) => {
                        taken += GAP + CARD_GAP + l.shut;
                        order.push(((c.failed, c.since.unwrap_or(i64::MAX)), (r.key(), l.h - l.shut)));
                    }
                    (_, l) => taken += GAP + l.as_ref().map_or(LIVE_H, |l| l.h),
                }
            }
        }
        order.sort_by_key(|(rank, _)| *rank);
        let order: Vec<(Key, f32)> = order.into_iter().map(|(_, k)| k).collect();
        let over = ui.ctx().pointer_hover_pos().is_some_and(|p| list.contains(p));
        let mut kept: Vec<Key> = if over { ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default() } else { Vec::new() };
        kept.extend(self.telling.open.into_iter().chain(was).chain(self.telling.drafts.iter().filter(|d| !d.1.trim().is_empty()).map(|d| *d.0)));
        let open = opened(&order, list.height() - taken, &kept);
        ui.ctx().data_mut(|d| d.insert_temp(id, open.clone()));
        open
    }

    /// The list's edges: where rows are hidden past one, it fades into a hairline, and says how many of the hidden agents
    /// need the user. A click there brings the nearest into view.
    fn list_edges(&mut self, ui: &mut egui::Ui, look: &Look, list: Rect, out: egui::scroll_area::ScrollAreaOutput<()>, asking: &[Rect]) {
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
        // Out of view: less than its name's line shows. Those above are told by the head's own count (an arrow in it), those below by
        // a mark at the list's end.
        let above = asking.iter().any(|r| r.min.y + 24.0 < list.min.y);
        let below: Vec<&Rect> = asking.iter().filter(|r| r.min.y + 24.0 > list.max.y).collect();
        let mut to = None;
        if let Some(near) = below.iter().min_by(|a, b| a.min.y.total_cmp(&b.min.y)) {
            let n = below.len();
            let words = format!("↓ {n} need{} you", if n == 1 { "s" } else { "" });
            let at = pos2(list.center().x, list.max.y - 8.0 - PILL_H / 2.0);
            if pill(ui, look, Rect::from_center_size(at, vec2(pill_w(&p, &words), PILL_H)), &words, Id::new("s-term-roster-below")).on_hover_text("Show it").clicked() {
                to = Some(y + near.max.y - list.max.y + 40.0);
            }
        }
        if std::mem::take(&mut self.telling.to_top) {
            to = Some(0.0);
        }
        if above != self.telling.above {
            self.telling.above = above;
            ui.ctx().request_repaint();
        }
        if let Some(to) = to {
            let mut state = out.state;
            state.offset.y = to.clamp(0.0, end);
            state.store(ui.ctx(), out.id);
            ui.ctx().request_repaint();
        }
    }

    /// A project's rows (or the other windows' agents) under their heading; a split tab's are tied by a line at their left, and
    /// have its name over them when it has one.
    fn group(&mut self, ui: &mut egui::Ui, l: &List, g: &Group, first: bool, found: &mut Found, acts: &mut Vec<Act>) {
        let look = l.look;
        if !first {
            ui.add_space(HEAD_GAP);
        }
        if !g.name.is_empty() {
            self.heading(ui, look, l.w, g, acts);
        }
        // The first row of the split tab being drawn, where its line begins.
        let mut from: Option<f32> = None;
        for (i, row) in g.rows.iter().enumerate() {
            if let Some((name, all)) = g.tied(i) {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), TIE_H), egui::Sense::hover());
                let (mut x, cy) = (r.min.x + TEXT, r.center().y);
                if *all {
                    icons::draw(ui.painter(), Icon::Broadcast, icons::center_rect(pos2(x + 6.0, cy), 12.0), look.accent);
                    x += 18.0;
                }
                look::text_cut(ui.painter(), pos2(x, cy), name, look::ui(11.5, W::Medium), if *all { look.accent } else { look.ink3 }, l.w - EDGE - (x - r.min.x));
            }
            let top = ui.cursor().min;
            let from_y = *from.get_or_insert(top.y);
            // (Its name is being changed: the field takes the row's place.)
            let renaming = self.renaming_tab.as_ref().is_some_and(|(ti, ..)| Some(*ti) == row.tab && self.renaming_pane.map_or(row.focused, |id| id == row.pane));
            if renaming {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), LIVE_H + GAP), egui::Sense::hover());
                self.rename_field(ui, look, Rect::from_min_size(pos2(r.min.x + EDGE, r.min.y + 5.0), vec2(l.w - 2.0 * EDGE, LIVE_H - 10.0)));
            } else {
                self.row(ui, l, row, found, acts);
            }
            if g.rows.get(i + 1).is_none_or(|n| n.tab != row.tab) {
                if row.split && row.tab.is_some() && !row.raised {
                    let (x, bottom) = (top.x + EDGE / 2.0, ui.cursor().min.y - GAP);
                    ui.painter().line_segment([pos2(x, from_y + 8.0), pos2(x, bottom - 8.0)], Stroke::new(2.0_f32, if row.tab == Some(self.active) { look.accent } else { look.line }));
                }
                from = None;
            }
        }
    }

    /// The number that goes to the row's tab, over its tile, while Alt is held.
    fn alt_key(&self, p: &egui::Painter, l: &List, row: &Row, tile: Rect) {
        let first = |ti: usize| self.tabs.get(ti).is_some_and(|t| t.focus == row.pane);
        if let Some(n) = row.tab.filter(|ti| first(*ti)).and_then(|ti| l.keys.iter().position(|t| *t == ti)) {
            p.rect_filled(tile, 8.0, l.look.accent);
            p.text(tile.center(), Align2::CENTER_CENTER, (n + 1).to_string(), look::mono(14.0), l.look.on_accent);
        }
    }

    /// The pane of the project at `root` that was used last.
    pub(super) fn pane_in(&self, root: &Path) -> Option<PaneId> {
        let there = |id: &&PaneId| self.idents.by_pane.get(*id).is_some_and(|w| w.root == root);
        self.used.iter().find(there).or_else(|| self.idents.by_pane.keys().filter(there).min()).copied()
    }

    /// The tabs as Alt+1 to Alt+9 go to them, once Alt alone has been held for a moment: their rows then show the numbers.
    fn alt_keys(&self, ctx: &egui::Context) -> Vec<usize> {
        const WAIT: f64 = 0.35;
        let id = Id::new("s-term-alt-held");
        let (held, now) = ctx.input(|i| (i.focused && i.modifiers.alt && !i.modifiers.ctrl && !i.modifiers.shift && !i.modifiers.command, i.time));
        if !held {
            ctx.data_mut(|d| d.remove::<f64>(id));
            return Vec::new();
        }
        let since = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || now));
        if now - since < WAIT {
            ctx.request_repaint_after(Duration::from_secs_f64(WAIT - (now - since)));
            return Vec::new();
        }
        self.tab_order().into_iter().take(9).collect()
    }

    /// A project over its rows: its name, with `+` for a session there; under it the branch, and how many files aren't
    /// committed, which opens Review on them. A click on the rest goes to the pane last used there.
    fn heading(&mut self, ui: &mut egui::Ui, look: &Look, w: f32, g: &Group, acts: &mut Vec<Act>) {
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.head_h()), egui::Sense::hover());
        let r = Rect::from_min_size(pos2(slot.min.x + EDGE, slot.min.y), vec2(w - 2.0 * EDGE, g.head_h() - HEAD_UNDER));
        let p = ui.painter().clone();
        let (x, cy) = (slot.min.x + TEXT, slot.min.y + HEAD_H / 2.0);
        let Some(project) = &g.project else {
            look::text_cut(&p, pos2(x, cy), &g.name, look::ui(13.0, W::SemiBold), look.ink3, r.max.x - x);
            return;
        };
        let id = Id::new(("s-term-project", &project.root));
        let resp = ui.interact(r, id, CLICK);
        let here = g.rows.iter().any(|r| r.focused);
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
        // ---- "+", quiet until the pointer is on the heading
        let plus = Rect::from_center_size(pos2(r.max.x - 13.0, cy), vec2(22.0, 22.0));
        let presp = ui.interact(plus, id.with("new"), CLICK);
        presp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("New session in {}", g.name)));
        if presp.hovered() {
            p.rect_filled(plus, 6.0, look.raised2);
        }
        icons::draw(&p, Icon::Plus, icons::center_rect(plus.center(), 12.0), if presp.hovered() { look.ink1 } else { crate::theme::lerp_color(look.ink3, look.ink2, hot) });
        let ink = crate::theme::lerp_color(if here { look.ink1 } else { look.ink2 }, look.ink1, hot);
        look::text_cut(&p, pos2(x, cy), &g.name, look::display(14.0), ink, plus.min.x - 6.0 - x);
        // ---- the branch, whole while it can be, and what isn't committed
        let mut end = r.max.x - 4.0;
        let by = slot.min.y + HEAD_H + BRANCH_H / 2.0 - 2.0;
        if let Some(branch) = &project.branch {
            if project.changed > 0 {
                let words = if project.changed == 1 { "1 change".to_string() } else { format!("{} changes", project.changed.min(9999)) };
                let gal = p.layout_no_wrap(words, look::ui(11.5, W::Medium), Color32::PLACEHOLDER);
                let cr = Rect::from_min_max(pos2(end - gal.size().x - 12.0, by - 9.0), pos2(end, by + 9.0));
                let c = ui.interact(cr, id.with("changes"), CLICK);
                c.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Review {}", g.name)));
                p.rect_filled(cr, 9.0, if c.hovered() { look.raised2 } else { look.raised.gamma_multiply(0.8) });
                p.galley_with_override_text_color(pos2(cr.min.x + 6.0, by - gal.size().y / 2.0), gal, if c.hovered() { look.ink1 } else { look.ink2 });
                let lines = if project.adds + project.dels > 0 { format!("+{} −{} in {}, not committed yet", project.adds, project.dels, files(project.changed)) } else { format!("{} not committed yet", files(project.changed)) };
                if c.on_hover_text(format!("{lines}\nClick to review them")).clicked() {
                    acts.push(Act::ReviewOf(project.root.clone()));
                }
                end = cr.min.x - 6.0;
            }
            icons::draw(&p, Icon::Git, icons::center_rect(pos2(x + 5.0, by), 11.0), look.ink3);
            look::text_cut(&p, pos2(x + 15.0, by), branch, look::ui(12.0, W::Regular), look.ink3, end - x - 15.0);
        }
        // ---- the clicks
        let keys = self.keys_for("new-tab").map(|k| format!("  ·  {k}: where the pane with the keyboard is")).unwrap_or_default();
        if presp.on_hover_text(format!("New session in {}{keys}", g.name)).clicked() {
            acts.push(Act::OpenAt(project.root.clone()));
        }
        let branch = project.branch.as_ref().map(|b| format!("  ·  {b}")).unwrap_or_default();
        let resp = resp.on_hover_text(format!("{}{branch}\n{}", g.name, project.root.display()));
        if resp.clicked() {
            let last = self.pane_in(&project.root).or(g.rows.first().map(|r| r.pane));
            acts.extend(last.map(|id| Act::Go(None, id)));
        }
        resp.context_menu(|ui| {
            if ui.button("New session here").clicked() {
                acts.push(Act::OpenAt(project.root.clone()));
                ui.close_menu();
            }
            if project.branch.is_some() && ui.button("Review its changes").clicked() {
                acts.push(Act::ReviewOf(project.root.clone()));
                ui.close_menu();
            }
            if ui.button("Copy its path").clicked() {
                ui.ctx().copy_text(project.root.display().to_string());
                ui.close_menu();
            }
        });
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
        // (Among those of its project: the sections keep their order.)
        let root = |i: usize| self.tabs.get(i).and_then(|t| self.idents.by_pane.get(&t.focus)).map(|w| &w.root);
        let near: Vec<usize> = (0..n).filter(|&i| root(i) == root(ti)).collect();
        let at = near.iter().position(|&i| i == ti).unwrap_or(0);
        if at > 0 && ui.button("Move up").clicked() {
            acts.push(Act::MoveTab(ti, near[at - 1]));
            ui.close_menu();
        }
        if at + 1 < near.len() && ui.button("Move down").clicked() {
            acts.push(Act::MoveTab(ti, near[at + 1]));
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

    /// One pane's row, 44 high: an agent's (60 with a name on two lines; its card, when it needs the user and is open, or when
    /// something is written to it) or a shell's. The focused pane's is raised. A click shows it.
    fn row(&mut self, ui: &mut egui::Ui, l: &List, row: &Row, found: &mut Found, acts: &mut Vec<Act>) {
        let (look, turn, key) = (l.look, l.turn, row.key());
        let ctx = ui.ctx().clone();
        let id = Id::new(("s-term-row", row.window, row.pane));
        let ask = row.agent.as_ref().and_then(|a| a.ask.as_ref());
        let lay = self.lay(ui.painter(), look, row, l.w - 2.0 * EDGE, l.float);
        let writes = lay.as_ref().is_some_and(|l| l.field.is_some());
        let open = if ask.is_some() { l.open.contains(&key) || self.telling.open == Some(key) } else { writes };

        // ---- its height: a card opens and closes smoothly, also when its question has just been answered
        let now = ui.input(|i| i.time);
        let life = ctx.data(|d| d.get_temp::<Life>(id)).unwrap_or(Life { seen: f64::NEG_INFINITY, y: 0.0, h: 0.0, still: now, full: LIVE_H });
        let full = lay.as_ref().filter(|_| ask.is_some() || writes).map_or(life.full, |l| l.h);
        let t = ease(ctx.animate_bool_with_time(id.with(("open", row.raised)), open, if self.config.animations && !l.float { OPEN_S } else { 0.0 }));
        let h = lay.as_ref().map_or(LIVE_H, |l| (l.shut + (full.max(l.shut) - l.shut) * t).round());
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), h + GAP + if row.raised { CARD_GAP } else { 0.0 }), egui::Sense::hover());
        let r = Rect::from_min_size(pos2(slot.min.x + EDGE, slot.min.y), vec2(l.w - 2.0 * EDGE, h));
        let life = Life { full, ..life }.drawn(now, r.min.y, h);
        ctx.data_mut(|d| d.insert_temp(id, life));
        if ask.is_some() {
            found.asking.push(r);
            if t > 0.0 && !life.settled(now) {
                ctx.request_repaint();
            }
        }
        // The focus moved (Ctrl+Shift+J, Alt+3, a new tab), or its field gets the keyboard: its row comes into view.
        if !l.float {
            if row.focused {
                let fid = Id::new("s-term-roster-focus");
                if ctx.data(|d| d.get_temp::<PaneId>(fid)) != Some(row.pane) {
                    ctx.data_mut(|d| d.insert_temp(fid, row.pane));
                    // (Not past the cards of those that need the user: the stage says where the focus is, only they say who waits.)
                    if row.raised || !self.telling.needed() {
                        ui.scroll_to_rect(r.expand2(vec2(0.0, 12.0)), None);
                    }
                }
            }
            if self.telling.take == Some(key) {
                ui.scroll_to_rect(Rect::from_min_size(r.min, vec2(r.width(), full)).expand2(vec2(0.0, 12.0)), None);
            }
        }

        // ---- what takes a click: the row, then what lies on it
        let resp = ui.interact(r, id, if row.tab.is_some() && !l.float && !row.raised { CLICK_DRAG } else { CLICK });
        if let Some(ti) = row.tab {
            found.rows.push((found.section, ti, r));
            if resp.dragged() || resp.drag_stopped() {
                found.drag = Some((ti, resp.drag_stopped()));
            }
        }
        let more = lay.as_ref().map_or(0.0, |l| l.more);
        let says_y = r.min.y + 31.0 + more;
        let mark = pos2(r.max.x - 17.0, r.min.y + 14.0);
        // A pane that is a whole tab closes from its row: a middle click, or the x of a shell's (an agent has its state there,
        // and too much to lose).
        let alone = row.tab.filter(|_| !row.split && ask.is_none());
        let x = alone.filter(|_| row.agent.is_none()).map(|ti| (ti, ui.interact(Rect::from_center_size(mark, vec2(20.0, 20.0)), id.with("x"), CLICK)));
        let p = ui.painter().clone();
        let small = look::ui(12.0, W::Regular);
        let (adds, dels, count) = row.agent.as_ref().and_then(|a| a.edits.as_ref()).map(figure).unwrap_or_default();
        let parts: Vec<Arc<egui::Galley>> = [(adds, look.good, &small), (dels, look.bad, &small), (count, look.ink3, &look::ui(11.5, W::Regular))].into_iter().filter_map(|(s, ink, font)| Some(p.layout_no_wrap(s?, font.clone(), ink.gamma_multiply(0.9)))).collect();
        let fig_w = parts.iter().map(|g| g.size().x).sum::<f32>() + 5.0 * parts.len().saturating_sub(1) as f32;
        // On the line that says what the agent does, or on an open card beside the last answers.
        let last_w = lay.as_ref().filter(|l| l.field.is_none()).and_then(|l| l.lines.last().map(|line| line.iter().map(|&i| l.widths[i] + 6.0).sum::<f32>()));
        let span = r.width() - NAME_X - 10.0;
        let fig_at = match last_w {
            _ if parts.is_empty() => None,
            _ if ask.is_none() => Some(pos2(r.max.x - 10.0 - fig_w, says_y)),
            Some(w) if t >= 1.0 && w + fig_w + 6.0 <= span => Some(pos2(r.max.x - 10.0 - fig_w, r.max.y - 22.0)),
            _ => None,
        };
        let fig = fig_at.map(|at| {
            let fr = Rect::from_min_max(pos2(at.x - 4.0, at.y - 8.0), pos2(at.x + fig_w + 4.0, at.y + 8.0));
            (at, fr, row.window.is_none().then(|| ui.interact(fr, id.with("changes"), CLICK)))
        });
        let on_fig = fig.as_ref().is_some_and(|(.., resp)| resp.as_ref().is_some_and(|r| r.hovered()));
        // "Reply" (or "Start again"), on the same line: always beside an agent that finished, and beside one that idles under the pointer.
        let hint = row.hint(self.config.agent_messages);
        let state = row.agent.as_ref().and_then(|a| a.state);
        let ended = row.agent.as_ref().and_then(|a| a.ended.as_ref());
        let reply = Some(()).filter(|_| (hint.is_some() || ended.is_some_and(|a| a.is_some())) && ask.is_none() && !writes && state != Some(State::Working) && !self.telling.sent(key)).map(|_| {
            // (What was written and not sent waits there.)
            let words = if ended.is_some() { AGAIN } else if self.telling.drafts.contains_key(&key) { "Draft" } else { "Reply" };
            let g = p.layout_no_wrap(words.into(), look::ui(12.0, W::Medium), Color32::PLACEHOLDER);
            let right = fig_at.map_or(r.max.x - 10.0, |at| at.x - 12.0);
            let rr = Rect::from_min_max(pos2(right - g.size().x - 6.0, says_y - 9.0), pos2(right + 6.0, says_y + 9.0));
            let resp = ui.interact(rr, id.with("reply"), CLICK);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{words}: {}", row.name)));
            (g, rr, resp)
        });
        let on_reply = reply.as_ref().is_some_and(|(.., r)| r.hovered());
        let on_x = x.as_ref().is_some_and(|(_, r)| r.hovered());
        let over = resp.hovered() || on_fig || on_x || on_reply;
        let hot = ctx.animate_bool_with_time(id.with("h"), over, 0.1);
        // (Beside words it would cut it waits for the pointer: what the agent did is read first.)
        let fits = |rr: &Rect| row.agent.as_ref().is_some_and(|a| p.layout_no_wrap(a.say.clone(), look::ui(12.0, W::Regular), Color32::PLACEHOLDER).size().x <= rr.min.x - 2.0 - r.min.x - NAME_X);
        let reply = reply.filter(|(_, rr, _)| over || ended.is_some() || state == Some(State::Done) && fits(rr) || self.telling.drafts.contains_key(&key));

        // ---- the ground. A card's is solid: with glass its tint lies on a raised surface, never on the frame's light
        // (which would lift the tint, and its ink, past their contrast); matte, on the frame. Its quiet inks keep 4.5:1.
        let (mut ink2, mut ink3) = (look.ink2, look.ink3);
        if let Some(c) = ask {
            let tone = if c.failed { look.bad } else { look.warn };
            let ground = if row.focused { look.lifted } else if crate::glass::level(&ctx) == crate::glass::Level::Off && !l.float { look.frame } else { look.stage };
            if ground != look.frame {
                p.rect_filled(r, 8.0, ground);
            }
            (ink2, ink3) = (Look::on_tint(ink2, tone, ground), Look::on_tint(ink3, tone, ground));
            // (Quiet: the mark, the edge and its place say that it needs somebody; the question is what is to be read.)
            p.rect_filled(r, 8.0, Look::tint(tone).gamma_multiply(0.35 + 0.35 * hot));
            let (w, k) = if row.focused { (1.5_f32, 0.9) } else { (1.0, 0.45) };
            p.rect_stroke(r.shrink(w / 2.0), 8.0, Stroke::new(w, tone.gamma_multiply(k)));
        } else if row.focused {
            p.rect_filled(r, 8.0, look.raised);
            lit_edge(&p, r, 8.0, &self.theme);
        } else if t > 0.0 && !l.float {
            // Written to: a card like the others, with no tone of its own.
            p.rect_filled(r, 8.0, look.raised.gamma_multiply(t));
            p.rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0_f32, look.line.gamma_multiply(t)));
        } else if hot > 0.0 {
            let lit = if l.float { look.raised2 } else { look.stage };
            p.rect_filled(r, 8.0, lit.gamma_multiply(hot));
        }

        let nx = r.min.x + NAME_X;
        let mut picked = None;
        if let (Some(a), Some(lay)) = (&row.agent, &lay) {
            // ---- an agent: its tile, its name, its state; under them since when, what it does (or asks) and what it changed
            tile(&p, look, a, pos2(r.min.x + TILE_X, r.min.y + LIVE_H / 2.0), TILE, None);
            let idle = a.state.is_none() || a.state == Some(State::Idle);
            if ask.is_some_and(|c| !c.failed) {
                look::wait_disc(&p, look, mark, 16.0);
            } else if ask.is_none() && a.state == Some(State::Error) {
                // (A failure that was put away is told in words only.)
            } else if !idle {
                look::state_mark(&p, look, mark, a.state, a.hue, turn);
            } else if let Some(c) = row.attention {
                p.circle_filled(mark, 4.0, c);
            }
            let line = lay.name.rows.first().map_or(16.0, |r| r.height());
            p.galley(pos2(nx, r.min.y + 14.0 - line / 2.0), lay.name.clone(), look.ink1);
            let sent = self.telling.sent(key);
            if sent {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
            // What it opens to shows as far as it has opened.
            let clip = ui.clip_rect();
            match (ask, &lay.q) {
                (Some(c), Some(q)) => {
                    let tone = if c.failed { look.bad } else { look.warn };
                    if t <= 0.0 {
                        look::text_cut(&p, pos2(nx, says_y), &if sent { "Sent".to_string() } else { c.said.replace('\n', " ") }, look::ui(12.0, W::Medium), tone, span);
                    } else {
                        ui.set_clip_rect(clip.intersect(r));
                        let held = c.since.map(|t| crate::history::now() - t).filter(|s| *s >= 60).map(words::short);
                        let line = match (&row.from, waits(c.failed, held.as_deref())) {
                            (Some(from), w) => format!("{from} · {}", w.to_lowercase()),
                            (None, w) => w,
                        };
                        look::text_cut(ui.painter(), pos2(nx, says_y), &line, look::ui(12.0, W::Regular), ink3, span);
                        let q_top = r.min.y + Q_TOP + FROM_H + more;
                        ui.painter().galley(pos2(nx, q_top), q.clone(), look.ink1);
                        let mut by = q_top + q.size().y + 8.0;
                        // The number that `Ctrl+Shift` takes to each answer of the first card, shown while they are held.
                        let numbered = self.telling.answers(key) && ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && !i.modifiers.alt);
                        if c.failed {
                            // ---- put away: at the end of the last line of buttons
                            let xr = Rect::from_min_size(pos2(r.max.x - 10.0 - 24.0, by + 30.0 * lay.lines.len().saturating_sub(1) as f32), vec2(24.0, 24.0));
                            if !lay.lines.is_empty() {
                                let b = ui.interact(xr, id.with("away"), CLICK);
                                b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Dismiss"));
                                if b.hovered() {
                                    ui.painter().rect_filled(xr, 6.0, look.raised2);
                                }
                                icons::draw(ui.painter(), Icon::Close, icons::center_rect(xr.center(), 11.0), if b.hovered() { look.ink1 } else { ink2 });
                                if b.on_hover_text("Dismiss: it goes back to its place in the list").clicked() {
                                    self.telling.dismissed.insert(key, c.since);
                                    self.telling.needing.retain(|k| *k != key);
                                    ctx.request_repaint();
                                }
                            }
                        }
                        for line in &lay.lines {
                            let mut bx = nx;
                            for &i in line {
                                let br = Rect::from_min_size(pos2(bx, by), vec2(lay.widths[i], 24.0));
                                bx += lay.widths[i] + 6.0;
                                let kind = if i == 0 && !c.failed { Kind::Primary } else { Kind::Secondary };
                                let b = look::button(ui, look, br, &lay.labels[i], kind, id.with(("answer", i)));
                                let key_of = Some(i + 1).filter(|n| *n <= 3 && (c.menu.is_some() || i == 0));
                                if let Some(n) = key_of.filter(|_| numbered) {
                                    let chip = Rect::from_center_size(pos2(br.max.x - 3.0, br.min.y + 2.0), vec2(15.0, 15.0));
                                    ui.painter().rect_filled(chip, 4.0, look.ink1);
                                    ui.painter().text(chip.center(), Align2::CENTER_CENTER, n.to_string(), look::ui(11.0, W::SemiBold), look.frame);
                                }
                                let whole = c.menu.as_ref().and_then(|m| m.options.get(i)).cloned().unwrap_or_else(|| match lay.labels[i].as_str() {
                                    AGAIN => a.ended.iter().flatten().next().map_or(String::new(), |line| format!("Runs: {line}")),
                                    "Reply" => "Write to it from here".into(),
                                    _ => "Tells it: Try again".into(),
                                });
                                let keys = key_of.filter(|_| self.telling.answers(key)).and_then(|n| self.keys_for(["answer-1", "answer-2", "answer-3"][n - 1]));
                                let whole = keys.map_or(whole.clone(), |k| format!("{whole}\n{k} from any pane"));
                                // Only once the card has stood still: a click meant for what was under the pointer is dropped.
                                // The second click of a double one isn't an answer either: it could be one to the agent's next question.
                                let b = b.on_hover_text(whole);
                                if b.clicked() && !b.double_clicked() && !b.triple_clicked() && t >= 1.0 && life.settled(now) {
                                    picked = Some(i);
                                }
                            }
                            by += 30.0;
                        }
                    }
                    // The pointer rests on a closed card: it opens where it is.
                    if !open && resp.hovered() {
                        let rid = Id::new("s-term-roster-rest");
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
                            ctx.request_repaint_after(Duration::from_millis(50));
                        }
                    }
                }
                _ => {
                    let room = reply.as_ref().map(|(_, rr, _)| rr.min.x - 2.0).or(fig_at.map(|at| at.x - 10.0)).unwrap_or(r.max.x - 10.0) - nx;
                    let (say, ink) = if sent { ("Sent", look.good) } else { (a.say.as_str(), a.ink) };
                    look::text_cut(&p, pos2(nx, says_y), say, look::ui(12.0, W::Regular), ink, room);
                }
            }
            // ---- the field, and under it why what was written didn't arrive
            if t > 0.0 {
                ui.set_clip_rect(clip.intersect(r));
                if let Some((top, h)) = lay.field {
                    self.field(ui, look, key, Rect::from_min_size(pos2(nx, r.min.y + top), vec2(span, h)), hint.unwrap_or(""));
                }
                if let Some((top, g)) = &lay.note {
                    ui.painter().galley(pos2(nx, r.min.y + top), g.clone(), look.bad);
                }
            }
            ui.set_clip_rect(clip);
        } else {
            // ---- a shell: its name, which stays, and under it the command that runs or ran last, how it ended and when
            let tr = Rect::from_center_size(pos2(r.min.x + TILE_X, r.min.y + LIVE_H / 2.0), vec2(TILE, TILE));
            p.rect_filled(tr, 8.0, if row.focused { look.raised2 } else { look.raised });
            let ink = if row.icon == Icon::Broadcast { look.accent } else if row.icon == Icon::Play { look.good } else if row.focused || row.running { look.ink1 } else { look.ink3 };
            icons::draw(&p, row.icon, icons::center_rect(tr.center(), 15.0), ink);
            self.alt_key(&p, l, row, tr);
            let mut end = r.max.x - 10.0;
            let closing = x.is_some() && hot > 0.0 && (!row.running || on_x);
            if let Some(c) = row.attention.filter(|_| !on_x) {
                p.circle_filled(mark, 4.0, c);
                end = mark.x - 10.0;
            } else if row.running && !on_x {
                look::arc(&p, mark, 13.0, look.ink2, turn);
                end = mark.x - 13.0;
            } else if closing {
                end = mark.x - 14.0;
            }
            if let Some(t) = &row.time {
                end = p.text(pos2(end, r.min.y + 14.5), Align2::RIGHT_CENTER, t, small.clone(), ink3).min.x - 8.0;
            }
            look::text_cut(&p, pos2(nx, r.min.y + 14.0), &row.name, look::ui(13.0, W::SemiBold), if row.focused || row.running { look.ink1 } else { look.ink2 }, end - nx);
            let mut end = r.max.x - 10.0;
            if let Some(code) = row.exit {
                end = p.text(pos2(end, says_y), Align2::RIGHT_CENTER, format!("exit {code}"), small.clone(), look.bad).min.x - 8.0;
            }
            look::text_cut(&p, pos2(nx, says_y), &row.did, look::mono(11.5), if row.running { look.ink2 } else { look.ink3 }, end - nx);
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
        if let Some((g, rr, resp)) = reply {
            if on_reply {
                p.rect_filled(rr, 6.0, look.raised2);
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            p.galley_with_override_text_color(pos2(rr.min.x + 6.0, rr.center().y - g.size().y / 2.0), g, if on_reply { look.ink1 } else { crate::theme::lerp_color(look.ink3, look.ink2, hot) });
            let keys = self.keys_for("write-to-agent").map(|k| format!("\n{k} writes to the agent that has waited longest")).unwrap_or_default();
            let tip = if let Some(Some(line)) = ended { format!("Runs: {line}") } else { format!("Tell it what's next without leaving this pane{keys}") };
            if resp.on_hover_text(tip).clicked() {
                if ended.is_some() {
                    self.try_again(row);
                } else {
                    self.telling.write_to(key);
                }
                ctx.request_repaint();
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

        // (Not over a field: it would lie on what is written. Beside the list, where it covers no other row.)
        let aside = resp.clone().with_new_rect(Rect::from_min_size(pos2(r.max.x + EDGE + 2.0, r.min.y - 6.0), vec2(1.0, 1.0)));
        let known = row.agent.as_ref().and_then(|_| self.sidebar.agents.iter().find(|a| (a.window, a.pane) == key));
        let resp = match known {
            _ if writes || l.float => resp,
            Some(a) => aside.on_hover_ui(|ui| {
                ui.set_max_width(340.0);
                ui.label(row.tip());
                ui.add_space(4.0);
                let snap = self.sidebar.usage.snapshot();
                crate::usage_ui::agent_card(ui, &self.theme, a, crate::usage_ui::data_of(snap.as_deref(), &self.sidebar.usage_ui, a), crate::history::now());
            }),
            None => aside.on_hover_text(row.tip()),
        };
        let resp = resp.with_new_rect(r);
        match (picked, ask.and_then(|c| c.menu.as_ref())) {
            (Some(i), Some(m)) => acts.push(Act::Answer(row.pane, m.clone(), i)),
            (Some(0), None) => self.try_again(row),
            (Some(_), None) => self.telling.write_to(key),
            _ if resp.double_clicked() && !l.float && row.tab.is_some() => acts.extend(row.tab.map(|ti| if row.split { Act::RenamePane(row.pane) } else { Act::StartRename(ti) })),
            _ if resp.clicked() => {
                // (There, the keyboard writes to it.)
                if self.telling.open == Some(key) {
                    self.telling.open = None;
                }
                acts.push(Act::Go(row.window, row.pane));
            }
            _ if resp.middle_clicked() => acts.extend(alone.map(Act::CloseTab)),
            _ => {}
        }
        if let Some(ti) = row.tab.filter(|_| !l.float) {
            let split = row.split;
            let mut write = false;
            resp.context_menu(|ui| {
                if hint.is_some() && !writes {
                    if ui.button("Write to it…").clicked() {
                        write = true;
                        ui.close_menu();
                    }
                    ui.separator();
                }
                if split {
                    if ui.button("Close pane").clicked() {
                        acts.push(Act::ClosePane(row.pane));
                        ui.close_menu();
                    }
                    ui.separator();
                }
                self.tab_menu(ui, ti, acts);
            });
            if write {
                self.telling.write_to(key);
            }
        }
    }

    /// The field an agent is told something in, in `r`: what is typed is kept while it isn't sent, and goes on its way with
    /// Enter, which gives the keyboard back to the pane, as Esc does.
    fn field(&mut self, ui: &mut egui::Ui, look: &Look, key: Key, r: Rect, hint: &str) {
        let busy = self.telling.going.contains(&key);
        let take = self.telling.take == Some(key);
        if take {
            self.telling.take = None;
        }
        let mut text = self.telling.drafts.remove(&key).unwrap_or_default();
        let did = compose(ui, look, r, Id::new(("s-term-tell", key)), &mut text, hint, take, busy);
        if did.on {
            self.telling.typing = Some(key);
        }
        if did.changed && !busy {
            self.telling.said.remove(&key);
        }
        if did.send {
            self.tell(key, text, false);
            return;
        }
        if !text.is_empty() {
            self.telling.drafts.insert(key, text);
        }
        if did.done && self.telling.open == Some(key) {
            self.telling.open = None;
        }
    }

    /// "New session" and "New task" side by side in `r`, always in view. Files and folders dragged onto the first open a tab
    /// each (`plus_rect`); while some are dragged it takes the whole row. The second only where there is an agent to give a
    /// task to, or a repository to branch.
    fn new_row(&mut self, ui: &mut egui::Ui, look: &Look, r: Rect, acts: &mut Vec<Act>) {
        let dragging = self.sidebar.dragging().is_some() || ui.input(|i| !i.raw.hovered_files.is_empty());
        // (From the roster's own reading: the sidebar's snapshot is gone for a second after each change of pane.)
        let repo = self.tab().and_then(|t| self.idents.by_pane.get(&t.focus)).is_some_and(|w| w.branch.is_some());
        let half = (r.width() - 6.0) / 2.0;
        let (a, b) = if (repo || self.config.any_ai_tool()) && !dragging { (Rect::from_min_size(r.min, vec2(half, r.height())), Some(Rect::from_min_size(pos2(r.max.x - half, r.min.y), vec2(half, r.height())))) } else { (r, None) };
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
            let icon_w = if r.width() < g.size().x + 32.0 { 0.0 } else { 20.0 };
            let x = r.center().x - (g.size().x + icon_w) / 2.0;
            if icon_w > 0.0 {
                icons::draw(p, icon, icons::center_rect(pos2(x + 7.0, r.center().y), 14.0), ink);
            }
            p.galley(pos2(x + icon_w, r.center().y - g.size().y / 2.0), g, ink);
            resp.on_hover_text(tip).clicked()
        };
        let keys = |name: &str| self.keys_for(name).map(|k| format!(" ({k})")).unwrap_or_default();
        let (label, tip) = if dragging { ("Drop to open a new tab here", "Drop to open a new tab here".to_string()) } else { ("New session", format!("New tab{}", keys("new-tab"))) };
        if button(ui, a, Icon::Plus, label, tip, dragging, "s-term-new-session") {
            acts.push(Act::NewTab);
        }
        if let Some(b) = b {
            if button(ui, b, Icon::Sparkle, "New task", format!("Say what should be done, and an agent starts on it: on a branch of its own, or here{}", keys("new-branch")), false, "s-term-new-branch-row") {
                acts.push(Act::NewBranch);
            }
        }
    }

    /// The foot in `r`: a hairline; "Claude 29 % left" and when it resets, over a bar that drains, as in the AI usage panel;
    /// "$5.25 today"; the gear. A click on the plan or the cost opens that panel.
    fn roster_foot(&mut self, ui: &mut egui::Ui, look: &Look, r: Rect, f: Foot, acts: &mut Vec<Act>) {
        let p = ui.painter().clone();
        let (x0, x1) = (r.min.x + TEXT, r.max.x - TEXT);
        p.hline(x0..=x1, r.min.y + 0.5, Stroke::new(1.0_f32, look.hair));
        let ai = self.config.any_ai_tool() && self.config.status_bar;
        let area = Rect::from_min_max(pos2(r.min.x + EDGE, r.min.y + 8.0), pos2(r.max.x - EDGE, r.max.y - 12.0));
        let id = Id::new("s-term-foot");
        let resp = ui.interact(area, id, CLICK);
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered() && ai, 0.1);
        if hot > 0.0 {
            p.rect_filled(area, 8.0, look.stage.gamma_multiply(hot));
        }
        let mut tip = f.tip.clone();
        let y = r.min.y + 25.0;
        if let Some(l) = &f.limit {
            use s_style::panel::Standing;
            let ink = match l.standing() {
                Standing::Fine => None,
                Standing::Short(_) | Standing::Low => Some(look.warn),
                Standing::Out => Some(look.bad),
            };
            let who = l.label.split(',').next().unwrap_or_default();
            let resets = l.resets().map(|t| p.layout_no_wrap(t, look::ui(12.5, W::Regular), look.ink2));
            let left = p.layout_no_wrap(l.left(), look::ui(13.0, W::SemiBold), ink.unwrap_or(look.ink1));
            // (In a narrow roster whose limit it is gives way first.)
            let room = x1 - x0 - left.size().x - 6.0 - resets.as_ref().map_or(0.0, |g| g.size().x + 10.0);
            let name = p.layout_no_wrap(who.into(), look::ui(13.0, W::Medium), look.ink1);
            let mut x = x0;
            if name.size().x <= room {
                let w = name.size().x;
                p.galley(pos2(x, y - name.size().y / 2.0), name, look.ink1);
                x += w + 6.0;
            }
            let end = x + left.size().x;
            p.galley(pos2(x, y - left.size().y / 2.0), left, look.ink1);
            if let Some(g) = resets.filter(|g| end + 10.0 + g.size().x <= x1) {
                p.galley(pos2(x1 - g.size().x, y - g.size().y / 2.0), g, look.ink2);
            }
            let bar = Rect::from_min_max(pos2(x0, r.min.y + 42.0), pos2(x1, r.min.y + 45.0));
            p.rect_filled(bar, 1.5, look.line);
            p.rect_filled(Rect::from_min_size(bar.min, vec2((bar.width() * l.part()).max(if l.part() > 0.0 { 3.0 } else { 0.0 }), bar.height())), 1.5, ink.unwrap_or(look.ink2));
        }
        let y = if r.height() > 60.0 { r.min.y + 69.0 } else { r.center().y };
        if let Some((cost, words)) = &f.today {
            let cr = p.text(pos2(x0, y), Align2::LEFT_CENTER, cost, look::ui(13.0, W::Medium), look.ink1);
            // (Never cut: with a long sum it says less; the tooltip and the panel have how much.)
            let (font, room) = (look::ui(12.5, W::Regular), r.max.x - 48.0 - cr.max.x - 5.0);
            let long = p.layout_no_wrap(words.clone(), font.clone(), look.ink2).size().x > room;
            let words = if long && words.contains("unpriced") { "today, part unpriced" } else { words.as_str() };
            look::text_cut(&p, pos2(cr.max.x + 5.0, y), words, font, look.ink2, room);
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
        let theme_name = crate::theme::name(&self.theme);
        let keys = self.keys_for("settings").map(|k| format!(" ({k})")).unwrap_or_default();
        if gresp.on_hover_text(format!("Settings{keys}\n{theme_name} · {}px", self.config.font_size)).clicked() {
            acts.push(Act::Settings);
        }
    }

    /// The rail, in a narrow window: the mark, and how many agents need the user; a tile per agent (in its colour, with a
    /// letter under the glyph when several run the same tool, `rail_tags`) and an icon per shell, a line between places; "+";
    /// the AI view; the gear. An agent's whole row shows beside its tile while the pointer is there (`rail_card`); a shell's
    /// name is in a tooltip.
    pub(super) fn roster_rail(&mut self, ui: &mut egui::Ui) -> Vec<Act> {
        let mut acts = Vec::new();
        let look = self.look.clone();
        let full = ui.max_rect();
        self.told_back();
        let was = self.telling.typing.take();
        self.telling.had = was;
        let over = self.telling.holds(ui, full);
        let groups = self.needing_first(self.roster_model(&look), over || self.telling.peek.is_some());
        let turn = self.config.animations.then(|| ui.input(|i| i.time));
        let cx = full.center().x;
        let head = Rect::from_min_size(full.min, vec2(full.width(), 60.0));
        if !self.config.system_titlebar {
            s_style::shell::title_drag(ui, head, self.frame_resizing);
        }
        let p = ui.painter().clone();
        super::chrome::paint_glyph(&p, self.logo.id(), Rect::from_center_size(pos2(cx, full.min.y + 34.0), vec2(28.0, 28.0)), look.ink1);
        let mut y = full.min.y + 72.0;
        let asking = groups.iter().flat_map(|g| &g.rows).filter(|r| r.agent.as_ref().is_some_and(|a| a.ask.is_some())).count();
        let mut next = false;
        if asking > 0 {
            let words = asking.min(99).to_string();
            let keys = self.keys_for("next-waiting").map(|k| format!(" ({k})")).unwrap_or_default();
            let tip = format!("{asking} agent{} need{} you. Go to the one that has waited longest, then to the next{keys}", if asking == 1 { "" } else { "s" }, if asking == 1 { "s" } else { "" });
            next = pill(ui, &look, Rect::from_center_size(pos2(cx, y - 2.0), vec2(pill_w(&p, &words).max(32.0), PILL_H)), &words, Id::new("s-term-rail-asking")).on_hover_text(tip).clicked();
            y += 20.0;
        }
        let mut tiles: Vec<(Key, Rect)> = Vec::new();
        let cell = |y: f32| Rect::from_center_size(pos2(cx, y + 20.0), vec2(40.0, 40.0));
        let figures = if self.config.status_bar { self.foot() } else { Foot::default() };
        let bottom = full.max.y - if figures.limit.is_some() { 122.0 } else { 104.0 };
        let who: Vec<(&str, &str)> = groups.iter().flat_map(|g| &g.rows).filter_map(|r| r.agent.as_ref().map(|a| (a.tool, r.name.as_str()))).collect();
        let mut tags = rail_tags(&who).into_iter();
        for (gi, g) in groups.iter().enumerate() {
            if g.rows.is_empty() {
                continue;
            }
            // Which project the tiles under it are of, in the word that says most of its name; a line where there is none.
            if g.project.is_some() && y + 60.0 < bottom {
                if gi > 0 && groups[gi - 1].project.is_none() {
                    // (Those that need the user are of any project: the name under them isn't theirs.)
                    p.hline(cx - 12.0..=cx + 12.0, y + 3.0, Stroke::new(1.0_f32, look.hair));
                    y += 10.0;
                }
                p.text(pos2(cx, y + 6.0), Align2::CENTER_CENTER, rail_name(&g.name), look::ui(11.0, W::Medium), look.ink2);
                y += 17.0;
            } else if gi > 0 {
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
                        tiles.push((row.key(), r));
                        tile(&p, &look, a, r.center(), 30.0, tag.as_deref());
                        let corner = r.center() + vec2(14.0, -14.0);
                        match a.state {
                            Some(State::Blocked) => {
                                p.rect_stroke(r.shrink(2.5), 10.0, Stroke::new(1.5_f32, look.warn));
                                look::wait_disc(&p, &look, corner, 14.0);
                            }
                            Some(State::Working) => look::arc(&p, r.center(), 39.0, look.ink_of(a.hue), turn),
                            Some(State::Done) => {
                                p.circle_filled(corner, 5.5, look.frame);
                                p.circle_filled(corner, 4.0, look.good);
                            }
                            Some(State::Error) if a.ask.is_some() => {
                                p.rect_stroke(r.shrink(2.5), 10.0, Stroke::new(1.5_f32, look.bad));
                                look::state_mark(&p, &look, corner, a.state, a.hue, None);
                            }
                            _ => {}
                        }
                    }
                    None => {
                        // (Its number among the shells of its project, when there are several.)
                        let ink = if row.focused { look.ink1 } else { look.ink2 };
                        let number = row.name.rsplit(' ').next().filter(|n| n.bytes().all(|b| b.is_ascii_digit())).unwrap_or("");
                        icons::draw(&p, row.icon, icons::center_rect(r.center() - vec2(if number.is_empty() { 0.0 } else { 5.0 }, 0.0), 17.0), ink);
                        p.text(r.center() + vec2(11.0, 0.5), Align2::CENTER_CENTER, number, look::ui(12.0, W::SemiBold), ink);
                        if let Some(c) = row.exit.map(|_| look.bad).or(row.attention) {
                            p.circle_filled(r.center() + vec2(10.0, -10.0), 4.0, c);
                        }
                    }
                }
                if row.hidden {
                    p.rect_filled(r, 10.0, look.frame.gamma_multiply(0.45));
                }
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &row.name));
                let resp = if row.agent.is_some() { resp } else { resp.on_hover_text(row.tip()) };
                if resp.clicked() {
                    acts.push(Act::Go(row.window, row.pane));
                }
            }
        }
        if turn.is_some() && groups.iter().flat_map(|g| &g.rows).any(|r| r.agent.as_ref().is_some_and(|a| a.state == Some(State::Working))) {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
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
        // The foot: the AI view and the gear; and under New session, New task.
        let foot_btn = |icon: Icon, at: Pos2, tip: String, on: bool, idn: &str| {
            let r = Rect::from_center_size(at, vec2(40.0, 40.0));
            let id = Id::new(idn);
            let resp = ui.interact(r, id, CLICK);
            let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered() || on, 0.1);
            if hot > 0.0 {
                p.rect_filled(r, 10.0, look.raised.gamma_multiply(hot));
            }
            icons::draw(&p, icon, icons::center_rect(r.center(), 18.0), crate::theme::lerp_color(look.ink2, look.ink1, hot));
            resp.on_hover_text(tip).clicked()
        };
        let task = r.translate(vec2(0.0, 42.0));
        if task.max.y <= bottom {
            let keys = self.keys_for("new-branch").map(|k| format!(" ({k})")).unwrap_or_default();
            if foot_btn(Icon::Sparkle, task.center(), format!("New task{keys}"), false, "s-term-rail-task") {
                acts.push(Act::NewBranch);
            }
        }
        if self.config.any_ai_tool() {
            let on = self.sidebar.open && self.sidebar.view() == View::Ai;
            let tip = figures.tip.iter().cloned().chain(figures.today.iter().map(|(cost, words)| format!("{cost} {words}, at API prices"))).chain(["Click for AI usage".into()]).collect::<Vec<_>>().join("\n");
            // What is left of the plan, over its bar, and what today has cost: the list's foot, made narrow.
            let clicked = match &figures.limit {
                Some(l) => {
                    let r = Rect::from_center_size(pos2(cx, full.max.y - 84.0), vec2(48.0, 48.0));
                    let resp = ui.interact(r, Id::new("s-term-rail-ai"), CLICK);
                    let hot = ui.ctx().animate_bool_with_time(Id::new("s-term-rail-ai-h"), resp.hovered() || on, 0.1);
                    p.rect_filled(r, 10.0, look.raised.gamma_multiply(hot));
                    let ink = if l.standing() == s_style::panel::Standing::Fine { None } else { Some(look.warn) };
                    p.text(r.center() - vec2(0.0, 12.0), Align2::CENTER_CENTER, words::percent(l.part() * 100.0), look::ui(12.5, W::SemiBold), ink.unwrap_or(look.ink1));
                    let bar = Rect::from_center_size(r.center() + vec2(0.0, 0.5), vec2(36.0, 3.0));
                    p.rect_filled(bar, 1.5, look.line);
                    p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * l.part(), 3.0)), 1.5, ink.unwrap_or(look.ink2));
                    if let Some((cost, words)) = &figures.today {
                        // (With tokens that have no price yet: "$5.62+".)
                        let short = if words.contains("unpriced") { format!("{cost}+") } else { cost.clone() };
                        p.text(r.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, short, look::ui(11.0, W::Medium), look.ink2);
                    }
                    resp.on_hover_text(tip).clicked()
                }
                None => foot_btn(Icon::Pulse, pos2(cx, full.max.y - 82.0), tip, on, "s-term-rail-ai"),
            };
            if clicked {
                acts.push(Act::View(View::Ai));
            }
        }
        let keys = self.keys_for("settings").map(|k| format!(" ({k})")).unwrap_or_default();
        if foot_btn(Icon::Gear, pos2(cx, full.max.y - 36.0), format!("Settings{keys}"), self.settings_open, "s-term-rail-gear") {
            acts.push(Act::Settings);
        }
        self.rail_card(ui.ctx(), &look, &groups, &tiles, turn, was, &mut acts);
        self.forget_take(&groups);
        if next {
            self.settings_open = false;
            self.next_waiting();
        }
        acts
    }

    /// Beside the rail, the whole row of the agent whose tile the pointer rests on: its name, what it asks, the answers, and
    /// the field to tell it something. It stays while the pointer is on the tile, on the card or on its way between them, and
    /// while its field is written in (`was`). The shortcut that writes to an agent opens it too.
    #[allow(clippy::too_many_arguments)]
    fn rail_card(&mut self, ctx: &egui::Context, look: &Look, groups: &[Group], tiles: &[(Key, Rect)], turn: Option<f64>, was: Option<Key>, acts: &mut Vec<Act>) {
        let (now, pointer, held) = ctx.input(|i| (i.time, i.pointer.hover_pos(), i.pointer.any_down()));
        let mut peek = self.telling.peek.take().filter(|_| !self.modal_open());
        let on_tile = pointer.and_then(|at| tiles.iter().find(|(_, r)| r.contains(at))).map(|t| t.0);
        let shown = peek.as_ref().is_some_and(|k| k.card.is_positive());
        // (What couldn't be sent shows for a while by itself, with why.)
        let undone = self.telling.open.filter(|k| on_tile.is_none() && self.telling.said.get(k).is_some_and(|(why, at)| why.is_some() && at.elapsed() < UNDONE));
        if let Some(key) = self.telling.take.or(was).or(undone) {
            match &mut peek {
                Some(k) if k.key == key => k.seen = now,
                _ => peek = Some(Peek { key, since: f64::NEG_INFINITY, seen: now, card: Rect::NOTHING }),
            }
        } else if let Some(key) = on_tile.filter(|_| !self.modal_open() && (shown || !held)) {
            match &mut peek {
                Some(k) if k.key == key => k.seen = now,
                // (With one open, going down the tiles shows each at once.)
                _ => peek = Some(Peek { key, since: if shown { f64::NEG_INFINITY } else { now }, seen: now, card: Rect::NOTHING }),
            }
        } else if let Some(k) = &mut peek {
            if shown && pointer.is_some_and(|at| k.card.expand(14.0).contains(at)) {
                k.seen = now;
            }
        }
        let Some(mut peek) = peek.filter(|k| now - k.seen < LEAVE_S) else { return };
        let row = groups.iter().find_map(|g| Some((g, g.rows.iter().find(|r| r.key() == peek.key && r.agent.is_some())?)));
        // (One with no room for its tile on the rail shows beside the last there is.)
        let (Some((g, row)), Some((_, tile))) = (row, tiles.iter().find(|t| t.0 == peek.key).or(tiles.last())) else { return };
        ctx.request_repaint_after(Duration::from_millis(80));
        if now - peek.since >= PEEK_S {
            let (theme, screen) = (self.theme.clone(), ctx.screen_rect());
            // (As high as it was last drawn; the first frame's guess is a card with a field.)
            let h = if peek.card.is_positive() { peek.card.height() } else { 130.0 };
            let y = (tile.min.y - 30.0).min(screen.max.y - 10.0 - h).max(screen.min.y + 10.0);
            let mut found = Found::default();
            let l = List { look, open: &[peek.key], turn, w: CARD_W, float: true, keys: Vec::new() };
            let out = egui::Area::new(Id::new("s-term-rail-card")).order(egui::Order::Middle).fixed_pos(pos2(screen.min.x + RAIL_W + 2.0, y)).show(ctx, |ui| {
                crate::glass::frame(ui, &theme, 14.0, look.raised, crate::glass::Lift::High, egui::Margin { left: 0.0, right: 0.0, top: 10.0, bottom: 8.0 }, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    ui.set_width(CARD_W);
                    // (A card of one that needs the user says where it works itself.)
                    if !row.raised {
                        let (r, _) = ui.allocate_exact_size(vec2(CARD_W, HEAD_H - 4.0), egui::Sense::hover());
                        look::text_cut(ui.painter(), pos2(r.min.x + TEXT, r.center().y - 2.0), row.place.as_deref().unwrap_or(&g.name).replace(" ⎇ ", " · ").as_str(), look::ui(12.0, W::Medium), look.ink2, CARD_W - 2.0 * TEXT);
                    }
                    self.row(ui, &l, row, &mut found, acts);
                });
            });
            peek.card = out.response.rect;
            if let Some((pane, pgid)) = found.changes {
                self.focus_pane(pane);
                self.sidebar.back_to(self.focused_cwd());
                self.sidebar.show_changes_of(pgid);
            }
        }
        self.telling.peek = Some(peek);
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

    #[test]
    fn a_field_written_in_stays_when_its_agent_asks() {
        assert!(has_field(false, false, false, true), "it began to ask for a permission in the middle of a word");
        assert!(has_field(true, false, true, false));
        assert!(!has_field(false, false, true, false), "a menu takes a choice: no field opens on it");
        assert!(!has_field(true, true, true, true), "it was sent");
    }
    use crate::status::Wait;

    #[test]
    fn who_needs_the_user_stands_first_by_how_long() {
        let k = |n: u64| (None, n);
        let asking = vec![(k(4), true, Some(10)), (k(1), false, Some(90)), (k(2), false, Some(50)), (k(3), false, None)];
        assert_eq!(who_first(asking.clone(), &[], false), [k(2), k(1), k(3), k(4)], "those that wait, the longest first, then the failures");
        // While the pointer moves over the list nobody comes up it, and one that was answered doesn't go from under it.
        assert_eq!(who_first(asking, &[k(9), k(1)], true), [k(9), k(1)]);
    }

    #[test]
    fn they_leave_their_sections_and_say_which_project() {
        let row = |pane, tab| Row { pane, tab: Some(tab), ..blank() };
        let g = |name: &str, rows| Group { project: Some(Project { name: name.into(), ..Default::default() }), name: name.into(), rows };
        let names = |g: &[Group]| g.iter().map(|g| format!("{}:{}", g.name, g.rows.iter().map(|r| r.pane.to_string()).collect::<Vec<_>>().join(","))).collect::<Vec<_>>();
        let up = raise(vec![g("thesis", vec![row(1, 0), row(2, 1)]), g("api", vec![row(3, 2)])], &[(None, 3), (None, 1)]);
        assert_eq!(names(&up), [":3,1", "thesis:2", "api:"], "a section stays without its rows: its changes are still there");
        assert_eq!(up[0].rows.iter().map(|r| (r.raised, r.from.as_deref())).collect::<Vec<_>>(), [(true, Some("api")), (true, Some("thesis"))]);
        assert_eq!(up[0].head_h(), 0.0);
        // With one project there is nothing to tell apart; with nobody waiting nothing changes.
        assert_eq!(raise(vec![g("thesis", vec![row(1, 0)])], &[(None, 1)])[0].rows[0].from, None);
        assert_eq!(names(&raise(vec![g("thesis", vec![row(1, 0)])], &[])), ["thesis:1"]);
    }

    fn blank() -> Row {
        Row { window: None, pane: 1, name: String::new(), agent: None, place: None, icon: Icon::Terminal, did: String::new(), running: false, idle: false, focused: false, attention: None, hidden: false, exit: None, time: None, tab: None, split: false, tie: None, raised: false, from: None }
    }

    #[test]
    fn a_project_on_the_rail_is_the_word_that_says_most() {
        assert_eq!(["s-guitar-tabs", "clasificador-de-señales", "s-term", "ab"].map(rail_name), ["guitar", "clasif…", "term", "ab"]);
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
        assert_eq!(c(Some(State::Blocked), Some("Allow Bash(ls)?"), Some(920)), ("1 min · Allow Bash(ls)?".into(), look.warn));
        assert_eq!(c(Some(State::Working), Some("Editing src/tokens.rs"), Some(748)), ("4 min · Editing src/tokens.rs".into(), look.ink2));
        assert_eq!(c(Some(State::Working), Some("Editing src/tokens.rs"), Some(960)).0, "Editing src/tokens.rs", "nothing ticks in the first minute");
        assert_eq!((c(Some(State::Working), Some(" "), None).0, c(Some(State::Working), None, Some(400)).0), ("Working".into(), "Working 10 min".into()));
        assert_eq!(c(Some(State::Done), Some("All 41 tests pass"), Some(640)), ("6 min ago · All 41 tests pass".into(), look.ink2));
        assert_eq!((c(Some(State::Done), Some("All pass"), Some(990)).0, c(Some(State::Done), None, Some(640)).0), ("Done · All pass".into(), "Done 6 min ago".into()));
        assert_eq!(c(Some(State::Error), Some("Model overloaded"), Some(640)), ("Failed 6 min ago · Model overloaded".into(), look.ink2));
        assert_eq!((c(None, None, None).0, c(Some(State::Idle), None, Some(0)).0, c(Some(State::Idle), None, Some(990)).0), ("Claude Code".into(), "Idle 16 min".into(), "Idle".into()));
        assert_eq!([waits(false, None), waits(false, Some("3 min")), waits(true, None), waits(true, Some("2 h"))], ["Waiting for you", "Waiting 3 min", "Failed just now", "Failed 2 h ago"]);
    }

    /// The shortcut writes to who asks first, then to who finished or failed, by how long; the focused pane's agent only when there is no
    /// other.
    #[test]
    fn it_writes_to_who_most_needs_a_word() {
        let k = |n: u64| (None, n);
        let (ask, done, idle, work, fail) = (Some(State::Blocked), Some(State::Done), Some(State::Idle), Some(State::Working), Some(State::Error));
        assert_eq!(whom(&[(k(1), false, false, work, Some(1)), (k(2), false, false, done, Some(50)), (k(3), false, true, ask, Some(90))]), Some(k(3)));
        assert_eq!(whom(&[(k(1), false, false, idle, Some(1)), (k(2), false, false, done, Some(50)), (k(3), false, true, fail, Some(40))]), Some(k(3)));
        assert_eq!(whom(&[(k(1), true, true, ask, Some(1)), (k(2), false, false, None, None)]), Some(k(2)), "the keyboard is at the first already");
        assert_eq!((whom(&[(k(1), true, false, done, None)]), whom(&[])), (Some(k(1)), None));
    }

    /// A menu and a dialog take a choice, never words; another window's agent only when agents may be written to.
    #[test]
    fn a_field_only_where_words_are_an_answer() {
        let row = |window, state, wait, menu: bool| {
            let mut a = agent(window, state, wait, None, true);
            a.menu = menu.then(|| crate::ctl::Menu { options: vec!["Yes".into(), "No".into()], selected: 0, question: Vec::new() });
            let agent = Some(Live { tool: "claude", pgid: 1, hue: Color32::WHITE, state, say: String::new(), ink: Color32::WHITE, edits: None, ask: asks(&a, false), ended: None });
            Row { window, agent, ..blank() }
        };
        let (blocked, done) = (Some(State::Blocked), Some(State::Done));
        assert_eq!(row(None, blocked, Some(Wait::Question), false).hint(false), Some("Your answer"));
        assert_eq!(row(None, blocked, Some(Wait::Question), true).hint(true), None, "it is picked");
        assert_eq!(row(None, blocked, Some(Wait::Permission), false).hint(true), None);
        assert_eq!(row(None, done, None, false).hint(false), Some("Tell it what's next"));
        assert_eq!(row(None, Some(State::Error), None, false).hint(false), Some("Tell it what to do"));
        assert_eq!((row(Some(7), done, None, false).hint(false), row(Some(7), done, None, false).hint(true)), (None, Some("Tell it what's next")));
    }

    #[test]
    fn why_it_wasnt_sent_without_the_advice_for_agents() {
        assert_eq!(plain("Not sent: Codex's screen changed before Enter was pressed. Check with `s-term read`."), "Not sent: Codex's screen changed before Enter was pressed.");
        assert_eq!(plain("Not sent: it didn't show up. It may be asking something; check with `s-term read`."), "Not sent: it didn't show up. It may be asking something.");
        assert_eq!(plain("No agent is running in that pane."), "No agent is running in that pane.");
    }

    fn agent(window: Option<u32>, state: Option<State>, wait: Option<Wait>, msg: Option<&str>, unseen: bool) -> AgentPane {
        AgentPane { window, pane: 1, tool: "claude", pgid: 1, tab: 0, title: String::new(), state, wait, msg: msg.map(String::from), since: Some(5), unseen, hue: None, name: String::new(), menu: None }
    }

    /// Who waits, and who failed until that is put away, needs the user; its answers are offered only for a question that shows, in this
    /// window.
    #[test]
    fn only_who_waits_or_failed_asks() {
        let said = |a: &AgentPane| asks(a, false).map(|c| (c.said, c.failed, c.menu.is_some()));
        assert_eq!(said(&agent(None, Some(State::Blocked), Some(Wait::Permission), None, false)), Some(("Asks for permission".into(), false, false)));
        assert_eq!(said(&agent(None, Some(State::Error), None, Some("Overloaded"), true)), Some(("Overloaded".into(), true, false)));
        assert_eq!(said(&agent(None, Some(State::Error), None, Some("Overloaded"), false)).map(|c| c.1), Some(true), "also when its pane was looked at");
        assert!(asks(&agent(None, Some(State::Error), None, None, true), true).is_none(), "put away");
        for s in [Some(State::Working), Some(State::Done), Some(State::Idle), None] {
            assert_eq!(said(&agent(None, s, None, None, true)), None);
        }
        let menu = |q: &[&str]| Some(crate::ctl::Menu { options: vec!["Yes".into(), "No".into()], selected: 0, question: q.iter().map(|q| q.to_string()).collect() });
        let with = |window, q: &[&str]| AgentPane { menu: menu(q), ..agent(window, Some(State::Blocked), None, Some("Allow it?"), false) };
        assert_eq!(asks(&with(None, &["Run ls?"]), false).map(|c| c.menu.is_some()), Some(true));
        assert_eq!(asks(&with(None, &[]), false).map(|c| c.menu.is_some()), Some(false), "its question isn't on the screen");
        assert_eq!(asks(&with(Some(7), &["Run ls?"]), false).map(|c| c.menu.is_some()), Some(false), "another window's");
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

    /// A shell's second line: the command, running since, or ended a while ago; before any, its shell's name.
    #[test]
    fn a_shells_row_says_the_last_thing_that_happened() {
        let back = |s: u64| Some(Instant::now() - Duration::from_secs(s));
        let who = |ran: Option<&str>, started, ended| super::super::ident::Ident {
            ran: ran.map(String::from),
            run: ran.map(|r| crate::commands::Command { n: 1, text: Some(r.into()), started, ended, code: None }),
            ..Default::default()
        };
        assert_eq!(did(&who(None, None, None), "zsh"), ("zsh".into(), false, None));
        assert_eq!(did(&who(Some("ls"), back(200), back(190)), "zsh"), ("ls".into(), false, Some("3 min ago".into())));
        assert_eq!(did(&who(Some("cargo test"), back(80), None), "zsh"), ("cargo test".into(), true, Some("1 min".into())));
        assert_eq!(did(&who(Some("ls"), back(0), None), "zsh"), ("ls".into(), false, None), "nothing blinks for a quick one");
        assert_eq!(did(&who(Some("ls"), back(20), back(19)), "zsh"), ("ls".into(), false, None), "just now needs no time");
    }

    #[test]
    fn a_dragged_row_lands_where_the_line_showed() {
        // The section's tabs are the 0th, 2nd and 5th of all.
        let tabs = [0, 2, 5];
        assert_eq!([0, 1, 2, 3].map(|slot| slot_of(&tabs, 2, slot)), [Some(0), None, None, Some(5)]);
        assert_eq!([0, 1, 2, 3].map(|slot| slot_of(&tabs, 0, slot)), [None, None, Some(4), Some(5)]);
        assert_eq!([0, 1, 2, 3].map(|slot| slot_of(&tabs, 5, slot)), [Some(0), Some(2), None, None]);
    }

    #[test]
    fn a_split_tab_says_its_name_once_in_each_project() {
        let row = |tab, tie: Option<&str>| Row { idle: true, tab: Some(tab), split: tie.is_some(), tie: tie.map(|t| (t.to_string(), false)), ..blank() };
        let g = Group { project: None, name: String::new(), rows: vec![row(0, None), row(1, Some("Thesis")), row(1, Some("Thesis")), row(2, Some("Server"))] };
        assert_eq!((0..4).map(|i| g.tied(i).is_some()).collect::<Vec<_>>(), [false, true, false, true]);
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
