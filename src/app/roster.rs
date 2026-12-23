//! The roster: the window's left column, which says who is doing what and what waits for the user. Its head (the
//! mark and the name); "Needs you", a card per agent that waits (its question, and the answers when its menu is
//! known); the sessions, a group per tab in tab order, a row per pane (an agent as a live row with its colour, what
//! it does and for how long, and what it has cost; a shell as a short row with its folder); the agents in other
//! windows; "New session", which files dropped on open tabs at; and a foot with the plan, today's cost and the gear.
//! Under `NARROW` it is a rail of icons. Its container is in `regions.rs`.

use egui::{pos2, vec2, Align2, Color32, Id, Pos2, Rect, Stroke};

use super::chrome::Act;
use super::ident::tool_name;
use super::look::{self, Kind, Look, W};
use super::{STerm, CLICK};
use crate::icons::{self, Icon};
use crate::pane::PaneId;
use crate::sidebar::Tab as View;
use crate::status::State;
use crate::usage_ui::tool_glyph;

/// The roster's width, and the rail's under `NARROW`.
pub(super) const ROSTER_W: f32 = 272.0;
pub(super) const RAIL_W: f32 = 56.0;
/// Windows narrower than this get the rail.
pub(super) const NARROW: f32 = 1180.0;
/// The rows' left and right edges inside the roster, and the overlines' left edge.
const EDGE: f32 = 12.0;
const TEXT: f32 = 24.0;
const LIVE_H: f32 = 52.0;
const ROW_H: f32 = 34.0;
const FOOT_H: f32 = 116.0;
/// An agent's icon (its tool's, `tool_glyph`'s `r`).
const ICON: f32 = 9.0;

/// One pane (or an agent in another window), as a row.
struct Row {
    window: Option<u32>,
    pane: PaneId,
    name: String,
    /// An agent: its tool and colour, what it does.
    agent: Option<Live>,
    /// A shell: its folder ("~/code"), and the icon (a launcher's run, a broadcasting tab).
    place: Option<String>,
    icon: Icon,
    /// A shell whose command has run for a moment, and one that waits at its prompt: its name is of what it did last.
    running: bool,
    idle: bool,
    focused: bool,
    /// An unseen event there (a bell, a command that ended): its colour.
    attention: Option<Color32>,
    /// Another pane of its tab is maximized over it.
    hidden: bool,
}

struct Live {
    tool: &'static str,
    hue: Color32,
    state: Option<State>,
    caption: String,
    ink: Color32,
}

/// An agent that needs the user: it waits on a question, or failed while they weren't looking.
struct Card {
    window: Option<u32>,
    pane: PaneId,
    tool: &'static str,
    hue: Color32,
    name: String,
    place: Option<String>,
    said: String,
    failed: bool,
    menu: Option<crate::ctl::Menu>,
    waited: Option<String>,
}

struct Group {
    tab: Option<usize>,
    name: String,
    broadcast: bool,
    rows: Vec<Row>,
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

/// "1:20", "4:12", "1:02:03": how long, as a clock.
fn clock(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// "6m ago", "2h ago".
fn ago(secs: i64) -> String {
    match secs.max(0) {
        0..=59 => "just now".into(),
        s @ 60..=3599 => format!("{}m ago", s / 60),
        s @ 3600..=86399 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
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

/// What an agent's live row says it does, and in which ink: what it says it does (or its state) and for how long, and
/// what its conversation has cost.
fn caption(look: &Look, tool: Option<&str>, state: Option<State>, msg: Option<&str>, since: Option<i64>, cost: Option<&str>, now: i64) -> (String, Color32) {
    let msg = msg.map(str::trim).filter(|m| !m.is_empty());
    let held = since.map(|t| now - t);
    let (head, ink) = match state {
        // Its card above says it out loud; its row only says so.
        Some(State::Blocked) => (format!("Waiting {}", held.map(clock).unwrap_or_default()).trim().to_string(), look.ink2),
        Some(State::Working) => {
            let what = msg.unwrap_or("Working");
            (held.map_or_else(|| what.to_string(), |h| format!("{what} · {}", clock(h))), look.ink2)
        }
        Some(State::Done) => (msg.unwrap_or("Done").to_string(), look.ink2),
        Some(State::Error) => (format!("Failed{}", msg.map(|m| format!(" · {m}")).unwrap_or_default()), look.bad),
        _ => (held.map_or_else(|| tool.map_or("Idle", tool_name).to_string(), |h| format!("Idle · {}", ago(h))), look.ink2),
    };
    match cost {
        Some(c) if state != Some(State::Blocked) => (format!("{head} · {c}"), ink),
        _ => (head, ink),
    }
}

/// What tells the rail's agents apart when several run the same tool: each one's initial, or its number among them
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

impl STerm {
    /// What the roster shows this frame: the cards, the groups, the foot.
    fn roster_model(&self, look: &Look) -> (Vec<Card>, Vec<Group>) {
        let now = crate::history::now();
        let usage = self.sidebar.usage.snapshot();
        let mut groups = Vec::new();
        let mut cards: Vec<(u8, i64, Card)> = Vec::new();
        for (ti, t) in self.tabs.iter().enumerate() {
            let mut ids = Vec::new();
            t.root.leaves(&mut ids);
            let launched = self.launched(t.focus).is_some();
            let rows = ids
                .into_iter()
                .filter_map(|id| {
                    let p = self.panes.get(&id)?;
                    let who = self.idents.by_pane.get(&id)?;
                    let agent = who.tool.map(|tool| {
                        let (caption, ink) = caption(look, Some(tool), who.state, who.msg.as_deref(), who.since, who.cost.as_deref(), now);
                        Live { tool, hue: who.hue.unwrap_or(look.accent), state: who.state, caption, ink }
                    });
                    let focused = ti == self.active && t.focus == id;
                    let icon = if t.broadcast {
                        Icon::Broadcast
                    } else if launched && t.focus == id {
                        Icon::Play
                    } else {
                        Icon::Terminal
                    };
                    Some(Row {
                        window: None,
                        pane: id,
                        name: who.name.clone(),
                        agent,
                        place: who.place.clone(),
                        icon,
                        running: who.run.as_ref().is_some_and(|c| c.running() && c.started.is_some_and(|t| t.elapsed().as_millis() > 900)),
                        idle: who.idle && who.run.is_some(),
                        focused,
                        attention: p.attention.as_ref().filter(|_| !focused).map(|a| super::chrome::attention_color(a, &self.theme)),
                        hidden: t.zoomed.is_some_and(|z| z != id),
                    })
                })
                .collect();
            groups.push(Group { tab: Some(ti), name: self.tab_name(ti), broadcast: t.broadcast, rows });
        }
        // Every agent that needs the user, in this window and the others.
        let mut others = Vec::new();
        for (j, a) in self.sidebar.agents.iter().enumerate() {
            let mine = a.window.is_none();
            let who = if mine { self.idents.by_pane.get(&a.pane) } else { None };
            // Another window's agent has the colour and name its window gives it.
            let hue = who.and_then(|w| w.hue).unwrap_or_else(|| crate::theme::agent_hue(&self.theme, a.hue.unwrap_or(a.pane as usize + j)));
            let name = who.map(|w| w.name.clone()).or_else(|| (!a.name.is_empty()).then(|| a.name.clone())).or_else(|| crate::history::clean_title(&a.title).filter(|t| !["claude", "codex", "agy"].contains(&t.to_lowercase().as_str()))).unwrap_or_else(|| tool_name(a.tool).to_string());
            let place = match who {
                Some(w) => w.where_(),
                None => Some(format!("other window · tab {}", a.tab + 1)),
            };
            let needs = match a.state {
                Some(State::Blocked) => Some(0),
                Some(State::Error) if a.unseen => Some(1),
                _ => None,
            };
            if let Some(rank) = needs {
                let failed = rank == 1;
                // Buttons only for a menu whose question is on the screen, and then the card says that question.
                let menu = a.menu.clone().filter(|m| mine && !failed && !m.question.is_empty());
                let said = menu.as_ref().map(|m| crate::ctl::shown_question(a.msg.as_deref(), m)).or_else(|| a.msg.clone()).filter(|m| !m.trim().is_empty()).unwrap_or_else(|| {
                    use crate::status::Wait;
                    match (failed, a.wait) {
                        (true, _) => "Stopped with an error".into(),
                        (_, Some(Wait::Permission)) => "Asks for permission".into(),
                        (_, Some(Wait::Question)) => "Asks you a question".into(),
                        (_, Some(Wait::Auth)) => "Asks you to sign in".into(),
                        _ => "Waits for you".into(),
                    }
                });
                let waited = a.since.map(|t| if failed { ago(now - t) } else { clock(now - t) });
                cards.push((rank, a.since.unwrap_or(i64::MAX), Card { window: a.window, pane: a.pane, tool: a.tool, hue, name: name.clone(), place: place.clone(), said, failed, menu, waited }));
            }
            if !mine {
                let cost = self.sidebar.agent_cost(usage.as_deref(), a);
                let (caption, ink) = caption(look, Some(a.tool), a.state, a.msg.as_deref(), a.since, cost.as_deref(), now);
                others.push(Row {
                    window: a.window,
                    pane: a.pane,
                    name,
                    agent: Some(Live { tool: a.tool, hue, state: a.state, caption, ink }),
                    place,
                    icon: Icon::Terminal,
                    running: false,
                    idle: false,
                    focused: false,
                    attention: None,
                    hidden: false,
                });
            }
        }
        if !others.is_empty() {
            groups.push(Group { tab: None, name: "Other windows".into(), broadcast: false, rows: others });
        }
        cards.sort_by_key(|(rank, since, _)| (*rank, *since));
        (cards.into_iter().map(|(.., c)| c).collect(), groups)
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
        let (cards, groups) = self.roster_model(&look);
        let turn = self.config.animations.then(|| ui.input(|i| i.time));
        if turn.is_some() && groups.iter().flat_map(|g| &g.rows).any(|r| r.running || r.agent.as_ref().is_some_and(|a| a.state == Some(State::Working))) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }

        // ---- head: the mark and the name; its empty space moves the window like the stage's head
        let head = Rect::from_min_size(full.min, vec2(full.width(), 60.0));
        if !self.config.system_titlebar {
            s_style::shell::title_drag(ui, head, self.frame_resizing);
        }
        let p = ui.painter().clone();
        super::chrome::paint_glyph(&p, self.logo.id(), Rect::from_center_size(pos2(full.min.x + 30.0, full.min.y + 34.0), vec2(28.0, 28.0)), look.ink1);
        look::text(&p, pos2(full.min.x + 54.0, full.min.y + 34.0), Align2::LEFT_CENTER, "S-term", look::display(17.0), look.ink1, -0.1);

        // ---- the foot: plan, today's cost, the gear (the gear alone when the usage is off)
        let foot = Rect::from_min_max(pos2(full.min.x, full.max.y - if self.config.status_bar { FOOT_H } else { 56.0 }), full.max);
        self.roster_foot(ui, &look, foot, &mut acts);

        // ---- the list, scrolling between the head and the foot
        let list = Rect::from_min_max(pos2(full.min.x, full.min.y + 64.0), pos2(full.max.x, foot.min.y - 8.0));
        let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(list).layout(egui::Layout::top_down(egui::Align::Min)));
        lui.set_clip_rect(list);
        egui::ScrollArea::vertical().id_salt("s-term-roster").auto_shrink(false).drag_to_scroll(false).show(&mut lui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(8.0);
            if !cards.is_empty() {
                self.needs_you(ui, &look, &cards, &mut acts);
                ui.add_space(20.0);
            }
            for g in &groups {
                self.group(ui, &look, g, turn, &mut acts);
                ui.add_space(16.0);
            }
            self.new_session_row(ui, &look, &mut acts);
            if self.sidebar.snapshot().is_some_and(|s| s.git.is_some()) {
                self.new_branch_row(ui, &look, &mut acts);
            }
            ui.add_space(8.0);
        });
        acts
    }

    /// "NEEDS YOU", its count and Ctrl+Shift+J's keys, then a card per agent.
    fn needs_you(&mut self, ui: &mut egui::Ui, look: &Look, cards: &[Card], acts: &mut Vec<Act>) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), egui::Sense::hover());
        let p = ui.painter();
        let x0 = r.min.x;
        let or = look::overline(p, pos2(x0 + TEXT, r.center().y), "Needs you", look.ink3, 120.0);
        look::badge(p, look, pos2(or.max.x + 8.0, r.center().y), &cards.len().to_string(), true);
        if let Some(k) = self.keys_for("next-waiting") {
            look::key_hint(p, look, pos2(x0 + ROSTER_W - TEXT, r.center().y), &k, 18.0);
        }
        ui.add_space(6.0);
        for (i, c) in cards.iter().enumerate() {
            if i > 0 {
                ui.add_space(8.0);
            }
            self.card(ui, look, c, acts);
        }
    }

    /// One agent that needs the user: its tool's icon, its name and where it works; its question (or failure) in the warning
    /// ink; the answers its menu offers, when known; how long it has waited. A click beside the buttons shows it.
    fn card(&mut self, ui: &mut egui::Ui, look: &Look, c: &Card, acts: &mut Vec<Act>) {
        let id = Id::new(("s-term-card", c.window, c.pane));
        let x0 = ui.max_rect().min.x + EDGE;
        let w = ROSTER_W - 2.0 * EDGE;
        let text_x = 44.0;
        let tone = if c.failed { look.bad } else { look.warn };
        let p = ui.painter().clone();
        // The question, up to three lines.
        let mut job = egui::text::LayoutJob::simple(c.said.clone(), look::mono(12.0), tone, w - text_x - 10.0);
        job.wrap.max_rows = 3;
        job.wrap.overflow_character = Some('…');
        let q = p.layout_job(job);
        // The answers: the first (allow) and the last (deny) side by side, the others after them, flowing onto more
        // lines when they don't fit.
        let labels: Vec<String> = c.menu.as_ref().map(|m| m.options.iter().map(|o| crate::ctl::answer_label(o)).collect()).unwrap_or_default();
        let bw: Vec<f32> = labels.iter().map(|l| look::button_w(&p, l, 24.0)).collect();
        let n = labels.len();
        let order: Vec<usize> = if n > 2 { [0, n - 1].into_iter().chain(1..n - 1).collect() } else { (0..n).collect() };
        let span = w - text_x - 10.0;
        let mut lines: Vec<Vec<usize>> = Vec::new();
        let mut used = f32::INFINITY;
        for &i in &order {
            if used + 6.0 + bw[i] > span {
                lines.push(Vec::new());
                used = -6.0;
            }
            used += 6.0 + bw[i];
            if let Some(l) = lines.last_mut() {
                l.push(i);
            }
        }
        let time_w = c.waited.as_ref().map_or(0.0, |t| p.layout_no_wrap(t.clone(), look::ui(12.0, W::Regular), look.ink3).size().x);
        let last_used: f32 = lines.last().map_or(0.0, |l| l.iter().map(|&i| bw[i] + 6.0).sum());
        let time_own_line = !lines.is_empty() && last_used + time_w + 8.0 > span;
        let buttons_h = if lines.is_empty() { 0.0 } else { 8.0 + lines.len() as f32 * 24.0 + (lines.len() - 1) as f32 * 6.0 };
        let time_h = if lines.is_empty() || time_own_line { if c.waited.is_some() { 4.0 + 17.0 } else { 0.0 } } else { 0.0 };
        let h = 10.0 + 24.0 + 6.0 + q.size().y + buttons_h + time_h + 10.0;
        // A new card grows in (the cards under it slide down) and fades in. Its life: when it appeared, when it was
        // last drawn (a card gone for half a second is new when it comes back), where it was and when it last moved.
        let now = ui.input(|i| i.time);
        let life = ui.ctx().data_mut(|d| {
            let l = d.get_temp_mut_or_insert_with(id.with("life"), || Life { born: now, seen: now, y: f32::NAN, moved: now });
            if now - l.seen > 0.5 {
                *l = Life { born: now, seen: now, y: f32::NAN, moved: now };
            }
            l.seen = now;
            *l
        });
        let grow = arrival(now - life.born);
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), (h * grow).round()), egui::Sense::hover());
        let moved = ui.ctx().data_mut(|d| {
            let l = d.get_temp_mut_or_insert_with(id.with("life"), || life);
            if l.y.is_nan() || (l.y - slot.min.y).abs() > 0.5 {
                if !l.y.is_nan() {
                    l.moved = now;
                }
                l.y = slot.min.y;
            }
            l.moved
        });
        let still = settled(now, life.born, moved);
        if grow < 1.0 || !still {
            ui.ctx().request_repaint();
        }
        let (clip, opacity) = (ui.clip_rect(), ui.opacity());
        ui.set_clip_rect(clip.intersect(slot.expand2(vec2(EDGE, 0.0))));
        ui.multiply_opacity(grow);
        let p = ui.painter().clone();
        let r = Rect::from_min_size(pos2(x0, slot.min.y), vec2(w, h));
        let resp = ui.interact(r, id, CLICK);
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
        // A card is solid: with glass its tint lies on a raised surface, never on the frame's light (which would lift
        // the tint, and its ink, past their contrast); matte, on the frame. Its quiet inks keep 4.5:1 on the tint.
        let ground = if crate::glass::level(ui.ctx()) == crate::glass::Level::Off { look.frame } else { look.raised };
        if ground != look.frame {
            p.rect_filled(r, 10.0, ground);
        }
        let (ink2, ink3) = (Look::on_tint(look.ink2, tone, ground), Look::on_tint(look.ink3, tone, ground));
        p.rect_filled(r, 10.0, Look::tint(tone).gamma_multiply(1.0 + 0.4 * hot));
        p.rect_stroke(r.shrink(0.5), 10.0, Stroke::new(1.0_f32, tone.gamma_multiply(0.6)));
        let top = r.min.y + 10.0 + 12.0;
        tool_glyph(c.tool, &p, pos2(r.min.x + 10.0 + 12.0, top), ICON, look.ink2, 1.0);
        let nr = look::text_cut(&p, pos2(r.min.x + text_x, top), &c.name, look::ui(13.0, W::SemiBold), look.ink1, r.max.x - 36.0 - (r.min.x + text_x));
        // Where it works, when there is room for more than a few letters of it.
        let room = r.max.x - 36.0 - nr.max.x - 8.0;
        if let Some(pl) = c.place.as_ref().filter(|_| room >= 56.0) {
            look::place_cut(&p, pos2(nr.max.x + 8.0, top + 0.5), pl, look::ui(12.0, W::Regular), ink2, room);
        }
        if c.failed {
            look::state_mark(&p, look, pos2(r.max.x - 18.0, top), Some(State::Error), c.hue, None);
        } else {
            look::wait_disc(&p, look, pos2(r.max.x - 18.0, top), 16.0);
        }
        let qy = r.min.y + 10.0 + 24.0 + 6.0;
        p.galley(pos2(r.min.x + text_x, qy), q.clone(), tone);
        let mut y = qy + q.size().y + 8.0;
        let mut picked = None;
        for (li, line) in lines.iter().enumerate() {
            let mut x = r.min.x + text_x;
            for &i in line {
                let br = Rect::from_min_size(pos2(x, y), vec2(bw[i], 24.0));
                x += bw[i] + 6.0;
                let kind = if i == 0 { Kind::Primary } else { Kind::Secondary };
                let b = look::button(ui, look, br, &labels[i], kind, id.with(("answer", i)));
                let full = c.menu.as_ref().and_then(|m| m.options.get(i)).cloned().unwrap_or_default();
                // Only once the card has stood still: a click meant for what was under the pointer is dropped.
                if b.on_hover_text(full).clicked() && still {
                    picked = Some(i);
                }
            }
            if li + 1 < lines.len() {
                y += 30.0;
            }
        }
        if let Some(t) = &c.waited {
            let at = if lines.is_empty() || time_own_line { pos2(r.max.x - 10.0, r.max.y - 10.0 - 8.5) } else { pos2(r.max.x - 10.0, y + 12.0) };
            p.text(at, Align2::RIGHT_CENTER, t, look::ui(12.0, W::Regular), ink3);
        }
        let tip = if c.failed { format!("{}: {}\nClick to go to its pane", c.name, c.said) } else { format!("{} waits: {}\nClick to go to its pane", c.name, c.said) };
        match (picked, &c.menu) {
            (Some(i), Some(m)) => acts.push(Act::Answer(c.pane, m.clone(), i)),
            _ if resp.on_hover_text(tip).clicked() => acts.push(Act::Go(c.window, c.pane)),
            _ => {}
        }
        ui.set_clip_rect(clip);
        ui.set_opacity(opacity);
    }

    /// A tab's group (or the other windows'): its name as an overline, then a row per pane.
    fn group(&mut self, ui: &mut egui::Ui, look: &Look, g: &Group, turn: Option<f64>, acts: &mut Vec<Act>) {
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), egui::Sense::hover());
        let x0 = slot.min.x;
        let r = Rect::from_min_size(pos2(x0 + EDGE, slot.min.y), vec2(ROSTER_W - 2.0 * EDGE, 20.0));
        let p = ui.painter().clone();
        let cy = r.center().y;
        if let Some(ti) = g.tab {
            let id = Id::new(("s-term-group", self.tabs.get(ti).map(|t| t.id)));
            let resp = ui.interact(r, id, CLICK);
            let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
            let mut end = r.max.x - 4.0;
            // Close, on hover.
            let xr = Rect::from_center_size(pos2(end - 8.0, cy), vec2(18.0, 18.0));
            let xresp = ui.interact(xr, id.with("x"), CLICK);
            if hot > 0.0 || xresp.hovered() {
                if xresp.hovered() {
                    p.rect_filled(xr, 5.0, look.raised);
                }
                icons::draw(&p, Icon::Close, icons::center_rect(xr.center(), 10.0), (if xresp.hovered() { look.ink1 } else { look.ink3 }).gamma_multiply(hot.max(0.6)));
                end = xr.min.x - 4.0;
            }
            if g.broadcast {
                icons::draw(&p, Icon::Broadcast, icons::center_rect(pos2(end - 7.0, cy), 13.0), look.accent);
                end -= 18.0;
            }
            let ink = crate::theme::lerp_color(look.ink3, look.ink2, hot);
            look::overline(&p, pos2(x0 + TEXT, cy), &g.name, ink, end - (x0 + TEXT) - 4.0);
            if xresp.on_hover_text("Close tab").clicked() {
                acts.push(Act::CloseTab(ti));
            } else {
                let n = g.rows.len();
                let keys = if ti < 9 { format!("  ·  Alt+{}", ti + 1) } else { String::new() };
                let tip = format!("{}  ·  {n} pane{}{keys}  ·  Double-click to rename", g.name, if n == 1 { "" } else { "s" });
                let resp = resp.on_hover_text(tip);
                if resp.double_clicked() {
                    acts.push(Act::Select(ti));
                    acts.push(Act::StartRename(ti));
                } else if resp.middle_clicked() {
                    acts.push(Act::CloseTab(ti));
                } else if resp.clicked() {
                    acts.push(Act::Select(ti));
                }
                self.tab_menu(&resp, ti, acts);
            }
        } else {
            look::overline(&p, pos2(x0 + TEXT, cy), &g.name, look.ink3, r.width() - 2.0 * EDGE);
        }
        for row in &g.rows {
            self.row(ui, look, row, g.tab, turn, acts);
        }
    }

    /// A tab's menu: rename, duplicate, move, close.
    fn tab_menu(&self, resp: &egui::Response, ti: usize, acts: &mut Vec<Act>) {
        let n = self.tabs.len();
        resp.context_menu(|ui| {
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
        });
    }

    /// One pane's row: an agent's live row (52 high) or a shell's (34). The focused pane's is raised. A click shows it.
    fn row(&mut self, ui: &mut egui::Ui, look: &Look, row: &Row, tab: Option<usize>, turn: Option<f64>, acts: &mut Vec<Act>) {
        let h = if row.agent.is_some() { LIVE_H } else { ROW_H };
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), egui::Sense::hover());
        let r = Rect::from_min_size(pos2(slot.min.x + EDGE, slot.min.y), vec2(ROSTER_W - 2.0 * EDGE, h));
        let id = Id::new(("s-term-row", row.window, row.pane));
        let resp = ui.interact(r, id, CLICK);
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
        let p = ui.painter().clone();
        if row.focused {
            p.rect_filled(r, 8.0, look.raised);
            lit_edge(&p, r, 8.0, &self.theme);
        } else if hot > 0.0 {
            p.rect_filled(r, 8.0, look.stage.gamma_multiply(hot));
        }
        let right = r.max.x - 16.0;
        match &row.agent {
            Some(a) => {
                let cy = r.center().y;
                tool_glyph(a.tool, &p, pos2(r.min.x + 10.0 + 12.0, cy), ICON, look.ink2, 1.0);
                let mark = pos2(right, r.min.y + 18.0);
                look::text_cut(&p, pos2(r.min.x + 44.0, r.min.y + 17.5), &row.name, look::ui(13.0, W::SemiBold), look.ink1, mark.x - 14.0 - (r.min.x + 44.0));
                look::text_cut(&p, pos2(r.min.x + 44.0, r.min.y + 35.0), &a.caption, look::ui(12.0, W::Regular), a.ink, r.max.x - 10.0 - (r.min.x + 44.0));
                if a.state == Some(State::Blocked) {
                    p.circle_filled(mark, 4.0, look.warn);
                } else {
                    look::state_mark(&p, look, mark, a.state, a.hue, turn);
                }
                if a.state.is_none() || a.state == Some(State::Idle) {
                    if let Some(c) = row.attention {
                        p.circle_filled(mark, 4.0, c);
                    }
                }
            }
            None => {
                let cy = r.center().y;
                let ink = if row.focused { look.ink1 } else { look.ink3 };
                icons::draw(&p, row.icon, icons::center_rect(pos2(r.min.x + 20.0, cy), 16.0), if row.icon == Icon::Broadcast { look.accent } else { ink });
                let nr = look::text_cut(&p, pos2(r.min.x + 38.0, cy), &row.name, look::ui(13.0, W::Medium), if row.idle { look.ink2 } else { look.ink1 }, 130.0);
                if let Some(pl) = &row.place {
                    let (font, room) = (look::ui(12.5, W::Regular), right - 12.0 - nr.max.x - 6.0);
                    let dot = look::text(&p, pos2(nr.max.x + 6.0, cy + 0.5), Align2::LEFT_CENTER, "· ", font.clone(), look.ink3, 0.0);
                    look::place_cut(&p, pos2(dot.max.x, cy + 0.5), pl, font, look.ink3, room - dot.width());
                }
                if let Some(c) = row.attention {
                    p.circle_filled(pos2(right, cy), 4.0, c);
                } else if row.running {
                    look::arc(&p, pos2(right, cy), 13.0, look.ink2, turn);
                }
            }
        }
        if row.hidden {
            // Behind the maximized pane: still there, quieter.
            p.rect_filled(r, 8.0, look.frame.gamma_multiply(0.45));
        }
        let mut tip = if row.idle { format!("Last: {}", row.name) } else { row.name.clone() };
        if let Some(pl) = &row.place {
            tip.push_str(&format!("  ·  {pl}"));
        }
        if row.hidden {
            tip.push_str("  ·  behind the maximized pane");
        }
        if let Some(a) = &row.agent {
            tip.push_str(&format!("\n{}", a.caption));
        }
        tip.push_str(if row.window.is_some() { "\nClick to go to it in its window" } else { "\nClick to go to this pane" });
        let resp = resp.on_hover_text(tip);
        if resp.clicked() {
            acts.push(Act::Go(row.window, row.pane));
        }
        if row.window.is_none() {
            let pane = row.pane;
            resp.context_menu(|ui| {
                if ui.button("Close pane").clicked() {
                    acts.push(Act::ClosePane(pane));
                    ui.close_menu();
                }
                if let Some(ti) = tab {
                    if ui.button("Close tab").clicked() {
                        acts.push(Act::CloseTab(ti));
                        ui.close_menu();
                    }
                }
            });
        }
    }

    /// "+ New session" and its keys. Files and folders dragged onto it open a tab each (`plus_rect`).
    fn new_session_row(&mut self, ui: &mut egui::Ui, look: &Look, acts: &mut Vec<Act>) {
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), egui::Sense::hover());
        let r = Rect::from_min_size(pos2(slot.min.x + EDGE, slot.min.y), vec2(ROSTER_W - 2.0 * EDGE, ROW_H));
        self.plus_rect = r;
        let id = Id::new("s-term-new-session");
        let resp = ui.interact(r, id, CLICK);
        let dragging = self.sidebar.dragging().is_some() || ui.input(|i| !i.raw.hovered_files.is_empty());
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
        let p = ui.painter();
        if dragging {
            p.rect_filled(r, 8.0, Look::tint(look.accent));
            p.rect_stroke(r.shrink(0.75), 8.0, Stroke::new(1.5_f32, look.accent));
        } else if hot > 0.0 {
            p.rect_filled(r, 8.0, look.stage.gamma_multiply(hot));
        }
        let ink = if dragging { look.ink1 } else { crate::theme::lerp_color(look.ink3, look.ink1, hot) };
        let cy = r.center().y;
        icons::draw(p, Icon::Plus, icons::center_rect(pos2(r.min.x + 20.0, cy), 16.0), ink);
        p.text(pos2(r.min.x + 38.0, cy), Align2::LEFT_CENTER, if dragging { "Drop to open a new tab here" } else { "New session" }, look::ui(13.0, W::Medium), ink);
        if let Some(k) = self.keys_for("new-tab").filter(|_| !dragging) {
            p.text(pos2(r.max.x - 10.0, cy), Align2::RIGHT_CENTER, k, look::mono(10.5), look.off);
        }
        let tip = if dragging { "Drop to open a new tab here".to_string() } else { format!("New tab{}", self.keys_for("new-tab").map(|k| format!(" ({k})")).unwrap_or_default()) };
        if resp.on_hover_text(tip).clicked() {
            acts.push(Act::NewTab);
        }
    }

    /// "New branch", under "New session" while the focused pane is in a repository: an agent in a worktree of its own.
    fn new_branch_row(&mut self, ui: &mut egui::Ui, look: &Look, acts: &mut Vec<Act>) {
        let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), egui::Sense::hover());
        let r = Rect::from_min_size(pos2(slot.min.x + EDGE, slot.min.y), vec2(ROSTER_W - 2.0 * EDGE, ROW_H));
        let id = Id::new("s-term-new-branch-row");
        let resp = ui.interact(r, id, CLICK);
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
        let p = ui.painter();
        p.rect_filled(r, 8.0, look.stage.gamma_multiply(hot));
        let ink = crate::theme::lerp_color(look.ink3, look.ink1, hot);
        let cy = r.center().y;
        icons::draw(p, Icon::Git, icons::center_rect(pos2(r.min.x + 20.0, cy), 15.0), ink);
        p.text(pos2(r.min.x + 38.0, cy), Align2::LEFT_CENTER, "New branch", look::ui(13.0, W::Medium), ink);
        if let Some(k) = self.keys_for("new-branch") {
            p.text(pos2(r.max.x - 10.0, cy), Align2::RIGHT_CENTER, k, look::mono(10.5), look.off);
        }
        if resp.on_hover_text("An agent on a branch of its own, in a folder of its own (a git worktree)").clicked() {
            acts.push(Act::NewBranch);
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

    /// The rail, under `NARROW`: the mark; an icon per agent (its tool's, with a letter beside it when several run the
    /// same one, `rail_tags`) and per shell, a group per tab; "+"; the AI view
    /// with a count of the agents that need the user; the gear. Every name is in a tooltip.
    pub(super) fn roster_rail(&mut self, ui: &mut egui::Ui) -> Vec<Act> {
        let mut acts = Vec::new();
        let look = self.look.clone();
        let full = ui.max_rect();
        let (cards, groups) = self.roster_model(&look);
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
            if gi > 0 {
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
                        tool_glyph(a.tool, &p, r.center() - vec2(0.0, if tag.is_some() { 5.0 } else { 0.0 }), 6.0, look.ink2, 1.0);
                        if let Some(t) = tag {
                            p.text(r.center() + vec2(0.0, 8.0), Align2::CENTER_CENTER, t, look::ui(10.0, W::SemiBold), if row.focused { look.ink1 } else { look.ink2 });
                        }
                        let corner = r.center() + vec2(10.0, -10.0);
                        match a.state {
                            Some(State::Blocked) => {
                                p.circle_stroke(r.center(), 15.0, Stroke::new(1.5_f32, look.warn));
                                look::wait_disc(&p, &look, corner, 12.0);
                            }
                            Some(State::Working) => look::arc(&p, r.center(), 31.0, a.hue, turn),
                            Some(State::Done) => {
                                p.circle_filled(corner, 4.0, look.good);
                            }
                            Some(State::Error) => {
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
                let mut tip = format!("{}  ·  {}", row.name, g.name);
                if let Some(a) = &row.agent {
                    tip.push_str(&format!("\n{}", a.caption));
                }
                if resp.on_hover_text(tip).clicked() {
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
            let n = cards.len();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_clocks_and_days_as_weekdays() {
        assert_eq!((clock(80), clock(252), clock(3723), clock(-5)), ("1:20".into(), "4:12".into(), "1:02:03".into(), "0:00".into()));
        assert_eq!((ago(30), ago(360), ago(7300)), ("just now".into(), "6m ago".into(), "2h ago".into()));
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
    fn a_waiting_agent_says_how_long_and_a_working_one_what_and_what_it_cost() {
        let look = Look::default();
        let (c, ink) = caption(&look, Some("claude"), Some(State::Blocked), Some("Allow Bash(ls)?"), Some(100), Some("$0.31"), 180);
        assert_eq!((c.as_str(), ink), ("Waiting 1:20", look.ink2), "its card is the loud one");
        let (c, _) = caption(&look, Some("claude"), Some(State::Working), Some("Editing src/tokens.rs"), Some(0), Some("$0.31"), 252);
        assert_eq!(c, "Editing src/tokens.rs · 4:12 · $0.31");
        let (c, ink) = caption(&look, Some("agy"), Some(State::Error), Some("Model overloaded"), None, None, 0);
        assert_eq!((c.as_str(), ink), ("Failed · Model overloaded", look.bad));
        assert_eq!(caption(&look, Some("codex"), None, None, None, Some("$1.93"), 0).0, "Codex · $1.93");
    }
}

/// How long a new Needs-you card takes to grow in, and how long a card must stand still before its answers take a
/// click.
const GROW_S: f64 = 0.28;
const SETTLE_S: f64 = 0.5;

/// A card's life on screen, kept in egui's memory under the card's id.
#[derive(Clone, Copy)]
struct Life {
    born: f64,
    seen: f64,
    y: f32,
    moved: f64,
}

/// How far a card `age` seconds old has grown in, from 0 to 1, easing out.
fn arrival(age: f64) -> f32 {
    let t = (age / GROW_S).clamp(0.0, 1.0) as f32;
    1.0 - (1.0 - t).powi(3)
}

/// Whether a card that appeared at `born` and last moved at `moved` has stood still long enough to take a click.
fn settled(now: f64, born: f64, moved: f64) -> bool {
    now - born.max(moved) >= SETTLE_S
}

#[cfg(test)]
mod arrival_tests {
    use super::*;

    /// A card grows in over GROW_S, easing out; its answers take clicks only once it has been still for SETTLE_S, so
    /// a card that appears or slides under the pointer can't take a click meant for what was there.
    #[test]
    fn a_new_card_grows_in_and_answers_only_once_still() {
        assert_eq!(arrival(0.0), 0.0);
        assert_eq!(arrival(GROW_S), 1.0);
        assert_eq!(arrival(10.0), 1.0);
        assert!(arrival(GROW_S / 2.0) > 0.5, "eases out");
        assert!(!settled(10.2, 10.0, 10.0));
        assert!(settled(10.0 + SETTLE_S, 10.0, 10.0));
        assert!(!settled(20.0, 10.0, 19.8), "moved a moment ago");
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
