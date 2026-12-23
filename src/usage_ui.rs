//! Drawing for the AI usage tab and the status-bar meter.

use std::collections::HashMap;
use std::f32::consts::PI;

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Mesh, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke};

use crate::theme::{c32, lerp_color, Theme};
use s_style::tokens::text_size;
use s_style::panel::{self, Empty, Figure, Meter, Notice, Panel, Row, Section, Standing};
use s_style::widgets::text_toggle;
use crate::config::{Config, HeatMetric};
use crate::usage::{civil, weekday, AgyLogin, DayStat, Limit, Live, ModelTotal, PaneAgent, Snapshot, ToolStats, Window};

pub const CLAUDE_ORANGE: Color32 = Color32::from_rgb(0xd9, 0x77, 0x57);
const GEMINI_BLUE: Color32 = Color32::from_rgb(0x42, 0x85, 0xf4);
const GEMINI_PURPLE: Color32 = Color32::from_rgb(0x9b, 0x72, 0xcb);
const GEMINI_PINK: Color32 = Color32::from_rgb(0xd9, 0x65, 0x70);
pub const CODEX_TEAL: Color32 = Color32::from_rgb(0x3e, 0xc6, 0xa8);

pub struct UsageUi {
    window: Window,
    /// The Activity part (the last 24 hours, the heatmap) is open.
    pub activity: bool,
    /// Heatmap filter: None = all models.
    heat_model: Option<String>,
    /// Screenshot mode's sample agents, shown instead of what the snapshot found.
    pub demo: Option<HashMap<u32, PaneAgent>>,
}

impl Default for UsageUi {
    fn default() -> Self {
        Self { window: Window::Today, activity: false, heat_model: None, demo: None }
    }
}

/// An AI CLI running in a pane of this S-term window or of another one, as the UI sees it
/// (refreshed every 500 ms). Its conversation is in `Snapshot::agents`, by process group.
#[derive(Clone, PartialEq, Debug)]
pub struct AgentPane {
    /// The other window's pid; None for this window.
    pub window: Option<u32>,
    pub pane: u64,
    /// `claude`, `codex` or `agy`.
    pub tool: &'static str,
    /// The process group it runs as.
    pub pgid: u32,
    /// Its tab in its window, from 0.
    pub tab: usize,
    /// The pane's title: the agents name it after what the conversation is about.
    pub title: String,
    /// What it reports about itself (OSC 7501), when it does: working, waiting for the user…
    pub state: Option<crate::status::State>,
    /// What it waits for, while it waits: a permission, an answer, a sign-in.
    pub wait: Option<crate::status::Wait>,
    /// Its own line with that state: the question it asks, what it finished.
    pub msg: Option<String>,
    /// Since when (unix seconds) it has been in that state: since it began to wait or work, or when it
    /// finished. For Claude Code before it reports, since its title's spinner began. None when unknown.
    pub since: Option<i64>,
    /// It finished or failed and the user hasn't looked at its pane since.
    pub unseen: bool,
    /// Its colour slot in its own window (`theme::agent_hue`), so it has the same colour wherever it
    /// shows. None until its window gives it one, and from an older S-term.
    pub hue: Option<usize>,
    /// Its name as its own window shows it: the conversation's title, else the tool's name. Empty when unknown.
    pub name: String,
    /// The menu its question shows on screen while it waits, which its Needs-you card answers with buttons. This
    /// window's panes only.
    pub menu: Option<crate::ctl::Menu>,
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn day_label(day: i64) -> String {
    let (y, m, d) = civil(day);
    format!("{}, {} {d} {y}", WEEKDAYS[weekday(day) as usize], MONTHS[(m - 1) as usize])
}

fn metric_of(st: &DayStat, m: HeatMetric) -> u64 {
    match m {
        HeatMetric::Output => st.output,
        HeatMetric::Total => st.total,
    }
}

/// GitHub-style calendar of daily usage. In "All" mode each day takes the color of its busiest model.
fn heatmap(ui: &mut egui::Ui, theme: &Theme, s: &Snapshot, state: &mut UsageUi, metric: &mut HeatMetric) {
    let horizon = s.today - 371;
    // Models go by display name, like the Usage list: one Antigravity model has an id per effort level.
    let mut names: HashMap<&str, String> = HashMap::new();
    for (_, models) in s.daily.range(horizon..=s.today) {
        for k in models.keys() {
            names.entry(k.as_str()).or_insert_with(|| model_name(k));
        }
    }
    // (display name, its busiest id for the color, total)
    let mut totals: Vec<(String, &str, u64)> = Vec::new();
    for (_, models) in s.daily.range(horizon..=s.today) {
        for (k, v) in models {
            let name = &names[k.as_str()];
            match totals.iter_mut().find(|t| &t.0 == name) {
                Some(t) => t.2 += metric_of(v, *metric),
                None => totals.push((name.clone(), k.as_str(), metric_of(v, *metric))),
            }
        }
    }
    totals.sort_by_key(|t| std::cmp::Reverse(t.2));
    if state.heat_model.as_ref().is_some_and(|m| !totals.iter().any(|t| &t.0 == m)) {
        state.heat_model = None;
    }

    ui.horizontal(|ui| {
        ui.label(RichText::new("Tokens per day").size(10.5).color(theme.muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (m, label) in [(HeatMetric::Total, "all"), (HeatMetric::Output, "output")] {
                if text_toggle(ui, theme, label, None, *metric == m, Id::new(("s-term-heat-metric", label))).clicked() {
                    *metric = m;
                }
            }
        });
    });

    let value = |day: i64| -> (u64, Option<&str>) {
        let Some(models) = s.daily.get(&day) else { return (0, None) };
        match &state.heat_model {
            Some(m) => {
                let mine = models.iter().filter(|(k, _)| names.get(k.as_str()) == Some(m));
                (mine.clone().map(|(_, v)| metric_of(v, *metric)).sum(), mine.max_by_key(|(_, v)| metric_of(v, *metric)).map(|(k, _)| k.as_str()))
            }
            None => {
                let sum = models.values().map(|v| metric_of(v, *metric)).sum();
                let top = models.iter().max_by_key(|(_, v)| metric_of(v, *metric)).map(|(k, _)| k.as_str());
                (sum, top)
            }
        }
    };

    let label_w = 28.0;
    let (cell, gap) = (11.0, 3.0);
    let avail = ui.available_width();
    let weeks = (((avail - label_w + gap) / (cell + gap)).floor() as i64).clamp(6, 53);
    let grid_w = label_w + weeks as f32 * (cell + gap) - gap;
    let (rect, resp) = ui.allocate_exact_size(vec2(grid_w.min(avail), 16.0 + 7.0 * (cell + gap)), Sense::hover());
    let p = ui.painter();
    let end_monday = s.today - weekday(s.today) as i64;
    let start = end_monday - (weeks - 1) * 7;

    let mut vals: Vec<u64> = (start..=s.today).map(|d| value(d).0).filter(|&v| v > 0).collect();
    vals.sort_unstable();
    let q = |f: f32| vals.get(((vals.len() as f32 - 1.0) * f).round() as usize).copied().unwrap_or(0);
    let (q1, q2, q3) = (q(0.25), q(0.5), q(0.75));
    let level = |v: u64| match v {
        0 => 0,
        v if v <= q1 => 1,
        v if v <= q2 => 2,
        v if v <= q3 => 3,
        _ => 4,
    };
    let empty = lerp_color(theme.header, theme.border, 0.8);
    let shade = |lvl: usize, c: Color32| if lvl == 0 { empty } else { lerp_color(empty, c, [0.0, 0.32, 0.55, 0.78, 1.0][lvl]) };

    for (i, name) in [(0usize, "Mon"), (2, "Wed"), (4, "Fri")] {
        p.text(pos2(rect.min.x, rect.min.y + 16.0 + i as f32 * (cell + gap) + cell / 2.0), Align2::LEFT_CENTER, name, FontId::proportional(9.5), theme.muted);
    }
    let mut last_month = 0;
    let mut last_label_col = -10i64;
    let mut hovered: Option<i64> = None;
    let hover_pos = resp.hover_pos();
    for w in 0..weeks {
        let monday = start + w * 7;
        let x = rect.min.x + label_w + w as f32 * (cell + gap);
        let (_, m, _) = civil(monday);
        if m != last_month && w - last_label_col >= 3 {
            p.text(pos2(x, rect.min.y + 6.0), Align2::LEFT_CENTER, MONTHS[(m - 1) as usize], FontId::proportional(9.5), theme.muted);
            last_label_col = w;
        }
        last_month = m;
        for d in 0..7 {
            let day = monday + d;
            if day > s.today {
                continue;
            }
            let r = Rect::from_min_size(pos2(x, rect.min.y + 16.0 + d as f32 * (cell + gap)), vec2(cell, cell));
            let (v, top) = value(day);
            let color = top.map_or(theme.accent, |m| model_color(m, theme));
            p.rect_filled(r, 3.0, shade(level(v), color));
            if day == s.today {
                p.rect_stroke(r.expand(1.0), 3.5, Stroke::new(1.0_f32, theme.text.gamma_multiply(0.6)));
            }
            if hover_pos.is_some_and(|hp| r.expand(gap / 2.0).contains(hp)) {
                hovered = Some(day);
                p.rect_stroke(r.expand(1.0), 3.5, Stroke::new(1.5_f32, theme.text));
            }
        }
    }
    if let Some(day) = hovered {
        resp.on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(day_label(day)).strong());
            match s.daily.get(&day) {
                Some(models) if !models.is_empty() => {
                    // (name, id for the color, day's tokens)
                    let mut v: Vec<(String, &str, DayStat)> = Vec::new();
                    for (k, st) in models {
                        let name = model_name(k);
                        match v.iter_mut().find(|e| e.0 == name) {
                            Some(e) => (e.2.output, e.2.total) = (e.2.output + st.output, e.2.total + st.total),
                            None => v.push((name, k.as_str(), *st)),
                        }
                    }
                    v.sort_by_key(|e| std::cmp::Reverse(metric_of(&e.2, *metric)));
                    for (name, id, st) in v {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 3.5, model_color(id, theme));
                            ui.label(name);
                            ui.label(RichText::new(format!("{} out · {} total", tokens(st.output), tokens(st.total))).color(theme.muted));
                        });
                    }
                }
                _ => {
                    ui.label(RichText::new("No usage").color(theme.muted));
                }
            }
        });
    }

    // Legend + stats
    let days: Vec<(i64, u64)> = (start..=s.today).map(|d| (d, value(d).0)).collect();
    let active = days.iter().filter(|d| d.1 > 0).count();
    let busiest = days.iter().max_by_key(|d| d.1).filter(|d| d.1 > 0);
    // Like GitHub: today not used yet doesn't break the streak.
    let mut streak = 0;
    let mut it = days.iter().rev().peekable();
    if it.peek().is_some_and(|d| d.1 == 0) {
        it.next();
    }
    for (_, v) in it {
        if *v == 0 {
            break;
        }
        streak += 1;
    }
    // Model filter: quiet text toggles under the grid.
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        if text_toggle(ui, theme, "All", None, state.heat_model.is_none(), Id::new("s-term-heat-all")).clicked() {
            state.heat_model = None;
        }
        for (name, id, _) in &totals {
            let on = state.heat_model.as_deref() == Some(name.as_str());
            if text_toggle(ui, theme, name, Some(model_color(id, theme)), on, Id::new(("s-term-heat-m", name))).clicked() {
                state.heat_model = if on { None } else { Some(name.clone()) };
            }
        }
    });
    // One line of stats instead of a block.
    let total: u64 = days.iter().map(|d| d.1).sum();
    let mut parts = vec![tokens(total), format!("{active} active day{}", if active == 1 { "" } else { "s" })];
    if let Some((d, _)) = busiest {
        let (_, m, dd) = civil(*d);
        parts.push(format!("busiest {} {dd}", MONTHS[(m - 1) as usize]));
    }
    if streak > 1 {
        parts.push(format!("{streak}-day streak"));
    }
    ui.add_space(4.0);
    ui.label(RichText::new(parts.join(" · ")).size(10.5).color(theme.muted));
}

// ------------------------------------------------------------------------------------------ format

pub fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => trim(format!("{:.1}k", n as f64 / 1e3)),
        1_000_000..=999_999_999 => trim(format!("{:.1}M", n as f64 / 1e6)),
        _ => trim(format!("{:.2}B", n as f64 / 1e9)),
    }
}

fn trim(s: String) -> String {
    s.replace(".0k", "k").replace(".0M", "M")
}

/// `$0.42`, `$140.58`, `$1,234`, `$1.23M`; `<$0.01` for less than a cent.
pub fn usd(x: f64) -> String {
    // (The sum of nothing is -0.0.)
    match x + 0.0 {
        x if x > 0.0 && x < 0.005 => "<$0.01".into(),
        x if x < 1000.0 => format!("${x:.2}"),
        x if x < 1e6 => {
            let n = x.round() as u64;
            format!("${},{:03}", n / 1000, n % 1000)
        }
        x => format!("${:.2}M", x / 1e6),
    }
}

/// What requests would cost at API prices, told as far as it is known: the sum for the models with a price, the tokens
/// of those with none, and which prices stand in for a newer model's. A figure with one of those in it has a `≈`, and
/// one that leaves tokens out says so.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Spend {
    usd: Option<f64>,
    tokens: u64,
    unpriced: u64,
    /// The models (by name) with no price, and those with another's (the model, the one whose price it is).
    no_price: Vec<String>,
    stand_ins: Vec<(String, String)>,
}

impl Spend {
    pub fn of<'a>(totals: impl IntoIterator<Item = &'a ModelTotal>) -> Self {
        let mut s = Self::default();
        for t in totals {
            s.tokens += t.total();
            match (t.cost, &t.stand_in) {
                (None, _) if t.total() == 0 => {}
                (None, _) => {
                    s.unpriced += t.total();
                    s.no_price.push(model_name(&t.model));
                }
                (Some(c), by) => {
                    *s.usd.get_or_insert(0.0) += c.total();
                    s.stand_ins.extend(by.as_ref().map(|by| (model_name(&t.model), model_name(by))));
                }
            }
        }
        // (One model can have several ids: Antigravity's has one per effort level.)
        s.no_price.sort();
        s.no_price.dedup();
        s.stand_ins.sort();
        s.stand_ins.dedup();
        s
    }

    /// `x` dollars of it, as an amount: `≈` when a price stood in for another. None when some of it has no price, as
    /// an amount alone would read as all of it.
    pub fn amount(&self, x: f64) -> Option<String> {
        (self.unpriced == 0).then(|| self.mark(x))
    }

    fn mark(&self, x: f64) -> String {
        format!("{}{}", if self.stand_ins.is_empty() { "" } else { "≈" }, usd(x))
    }

    /// `$0.02`, `≈$0.02`, `$0.02 + 2.7M tokens unpriced` or `5.3M tokens, no price yet`.
    pub fn text(&self) -> String {
        match self.usd {
            Some(x) if self.unpriced > 0 => format!("{} + {} tokens unpriced", self.mark(x), tokens(self.unpriced)),
            None if self.unpriced > 0 => format!("{} tokens, no price yet", tokens(self.unpriced)),
            x => self.mark(x.unwrap_or(0.0)),
        }
    }

    /// The same where there is little room: `$0.02 + 2.7M tokens`, `5.3M tokens`. None when nothing was used.
    pub fn short(&self) -> Option<String> {
        match self.usd {
            Some(x) if self.unpriced > 0 => Some(format!("{} + {} tokens", self.mark(x), tokens(self.unpriced))),
            Some(x) => Some(self.mark(x)),
            None => (self.unpriced > 0).then(|| format!("{} tokens", tokens(self.unpriced))),
        }
    }

    /// Today's, for the roster's foot: the figure, and the words after it.
    pub fn today(&self) -> (String, &'static str) {
        let words = if self.usd.is_none() && self.unpriced > 0 { "today, no price yet" } else { "today" };
        (self.short().unwrap_or_else(|| usd(0.0)), words)
    }

    /// Which price stands in for which model's, and which models have none: a line each, for a tooltip.
    pub fn notes(&self) -> Vec<String> {
        let mut out: Vec<String> = self.stand_ins.iter().map(|(m, by)| format!("≈ {m} has no price here yet: {by}'s stands in for it")).collect();
        if !self.no_price.is_empty() {
            out.push(format!("No price yet for {} ({} tokens)", self.no_price.join(", "), tokens(self.unpriced)));
        }
        out
    }
}

fn duration(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h {}m", s / 3600, (s % 3600) / 60),
        _ => format!("{}d {}h", s / 86400, (s % 86400) / 3600),
    }
}

fn ago(now: i64, t: i64) -> String {
    if now - t < 10 {
        "now".into()
    } else {
        format!("{} ago", duration(now - t))
    }
}

/// `claude-opus-5-5` -> `Opus 5.5`, `gemini-4-neon-high` -> `Gemini 4 Neon` (Antigravity puts the
/// effort level in the id; it isn't a different model).
pub fn model_name(id: &str) -> String {
    let id = id.split('[').next().unwrap_or(id);
    if let Some(rest) = id.strip_prefix("claude-") {
        let mut parts = rest.split('-').filter(|p| !(p.len() == 8 && p.chars().all(|c| c.is_ascii_digit())));
        let family = parts.next().unwrap_or("");
        let version: Vec<&str> = parts.collect();
        return format!("{}{} {}", family[..1.min(family.len())].to_uppercase(), family.get(1..).unwrap_or(""), version.join(".")).trim().to_string();
    }
    if id == "gemini" || id.starts_with("gemini-") {
        let tiers = ["low", "medium", "high", "xhigh", "max"];
        let words: Vec<String> = id.split('-').skip(1).filter(|w| !tiers.contains(w)).map(|w| format!("{}{}", w[..1.min(w.len())].to_uppercase(), w.get(1..).unwrap_or(""))).collect();
        return format!("Gemini {}", words.join(" ")).trim_end().to_string();
    }
    if let Some(rest) = id.strip_prefix("gpt-") {
        // gpt-5.1-codex-mini -> GPT-5.1 Codex Mini
        let mut parts = rest.split('-');
        let ver = parts.next().unwrap_or("");
        let words: Vec<String> = parts.map(|w| format!("{}{}", w[..1.min(w.len())].to_uppercase(), w.get(1..).unwrap_or(""))).collect();
        return format!("GPT-{ver} {}", words.join(" ")).trim().to_string();
    }
    id.to_string()
}

pub fn model_color(id: &str, theme: &Theme) -> Color32 {
    let l = id.to_lowercase();
    if l.contains("opus") {
        CLAUDE_ORANGE
    } else if l.contains("sonnet") {
        c32(theme.palette[5])
    } else if l.contains("haiku") {
        c32(theme.palette[2])
    } else if l.contains("fable") {
        c32(theme.palette[3])
    } else if l.starts_with("gpt") || l.contains("codex") {
        crate::theme::ink_of(theme, CODEX_TEAL)
    } else if l.contains("gemini") {
        let h = l.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
        [GEMINI_BLUE, GEMINI_PURPLE, c32(theme.palette[6]), GEMINI_PINK][(h % 4) as usize]
    } else {
        c32(theme.palette[4])
    }
}

// ------------------------------------------------------------------------------------------- icons

/// Clawd, Claude Code's mascot, as its banner draws him (quadrant blocks, so each row is doubled
/// here to keep square pixels). `o` is an eye.
const CLAWD: [&str; 10] = [
    "..############..",
    "..############..",
    "..##o######o##..",
    "..##o######o##..",
    "################",
    "################",
    "..############..",
    "..############..",
    "...#.#....#.#...",
    "...#.#....#.#...",
];
/// Claude Code's `clawd_body` color, and the black its eyes show through.
const CLAWD_BODY: Color32 = Color32::from_rgb(215, 119, 87);
const CLAWD_EYE: Color32 = Color32::from_rgb(20, 20, 20);

/// The Antigravity CLI's logo, a 12×10 pixel "A", as (x, y, color) from its own banner.
const AGY_LOGO: [(u8, u8, [u8; 3]); 50] = [
    (5, 0, [242, 146, 46]), (6, 0, [240, 114, 54]), (4, 1, [219, 177, 49]), (5, 1, [246, 145, 46]), (6, 1, [243, 115, 55]), (7, 1, [240, 88, 59]),
    (3, 2, [158, 195, 69]), (4, 2, [181, 180, 62]), (5, 2, [226, 153, 61]), (6, 2, [246, 122, 52]), (7, 2, [248, 106, 53]), (8, 2, [239, 84, 66]),
    (3, 3, [134, 198, 78]), (4, 3, [117, 180, 94]), (5, 3, [204, 149, 77]), (6, 3, [239, 121, 71]), (7, 3, [225, 102, 82]), (8, 3, [225, 79, 89]),
    (2, 4, [124, 194, 81]), (3, 4, [113, 194, 92]), (4, 4, [92, 169, 143]), (5, 4, [92, 145, 179]), (6, 4, [131, 115, 176]), (7, 4, [116, 111, 195]),
    (8, 4, [153, 93, 168]), (9, 4, [156, 91, 151]), (2, 5, [128, 198, 84]), (3, 5, [84, 184, 129]), (4, 5, [64, 151, 222]), (7, 5, [74, 126, 228]),
    (8, 5, [112, 110, 206]), (9, 5, [143, 100, 180]), (2, 6, [97, 195, 125]), (3, 6, [67, 174, 171]), (8, 6, [74, 128, 234]), (9, 6, [108, 115, 216]),
    (1, 7, [109, 198, 148]), (2, 7, [98, 186, 213]), (3, 7, [71, 168, 220]), (8, 7, [61, 137, 251]), (9, 7, [74, 129, 240]), (10, 7, [101, 121, 225]),
    (1, 8, [107, 199, 163]), (2, 8, [100, 182, 246]), (9, 8, [56, 134, 251]), (10, 8, [72, 129, 244]), (0, 9, [103, 185, 244]), (1, 9, [100, 182, 246]),
    (10, 9, [56, 131, 249]), (11, 9, [61, 133, 252]),
];

/// Pixel art centered on `c`, about `height` tall. Pixels are whole physical pixels so it stays crisp.
fn pixel_art(p: &Painter, c: Pos2, height: f32, (w, h): (usize, usize), px: impl Iterator<Item = (usize, usize, Color32)>) {
    let ppp = p.ctx().pixels_per_point();
    let s = (height / h as f32 * ppp).round().max(1.0) / ppp;
    let snap = |v: f32| (v * ppp).round() / ppp;
    let o = pos2(snap(c.x - w as f32 * s / 2.0), snap(c.y - h as f32 * s / 2.0));
    for (x, y, col) in px {
        p.rect_filled(Rect::from_min_size(o + vec2(x as f32 * s, y as f32 * s), vec2(s, s)), 0.0, col);
    }
}

/// Clawd. He's wider than tall: about 3.5r × 2.2r.
pub fn claude_icon(p: &Painter, c: Pos2, r: f32) {
    clawd(p, c, r, Color32::TRANSPARENT, 1.0);
}

/// Clawd, blended from `tint` (eyes left open) at `vivid` 0 to his own colors at 1.
fn clawd(p: &Painter, c: Pos2, r: f32, tint: Color32, vivid: f32) {
    let px = CLAWD.iter().enumerate().flat_map(|(y, row)| {
        row.bytes().enumerate().filter_map(move |(x, b)| match b {
            b'#' => Some((x, y, lerp_color(tint, CLAWD_BODY, vivid))),
            b'o' if vivid > 0.0 => Some((x, y, CLAWD_EYE.gamma_multiply(vivid))),
            _ => None,
        })
    });
    pixel_art(p, c, r * 2.2, (CLAWD[0].len(), CLAWD.len()), px);
}

/// An AI CLI's icon for the tab strip and pane title bars: in `tint`, like the icons around it, at
/// `vivid` 0, and in its own colors at 1 (the selected tab, the focused pane). `tool` is its process
/// name (`claude`, `codex`, `agy`); false when it isn't one of them.
pub fn tool_glyph(tool: &str, p: &Painter, c: Pos2, r: f32, tint: Color32, vivid: f32) -> bool {
    let vivid = vivid.clamp(0.0, 1.0);
    match tool {
        "claude" => clawd(p, c, r, tint, vivid),
        "codex" => codex_glyph(p, c, r, lerp_color(tint, if p.ctx().style().visuals.dark_mode { CODEX_TEAL } else { Color32::from_rgb(0x0d, 0x86, 0x70) }, vivid)),
        "agy" => agy_logo(p, c, r, tint, vivid),
        _ => return false,
    }
    true
}

fn agy_logo(p: &Painter, c: Pos2, r: f32, tint: Color32, vivid: f32) {
    let px = AGY_LOGO.iter().map(|&(x, y, [r, g, b])| (x as usize, y as usize, lerp_color(tint, Color32::from_rgb(r, g, b), vivid)));
    pixel_art(p, c, r * 2.2, (12, 10), px);
}

/// A rounded terminal window with a `>_` prompt.
fn codex_glyph(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let rect = Rect::from_center_size(c, vec2(r * 2.0, r * 1.7));
    let w = (r * 0.2).max(1.0);
    p.rect_stroke(rect, r * 0.35, Stroke::new(w, color));
    let s = Stroke::new(w, color);
    let a = pos2(c.x - r * 0.55, c.y - r * 0.35);
    p.line_segment([a, pos2(c.x - r * 0.15, c.y)], s);
    p.line_segment([pos2(c.x - r * 0.15, c.y), pos2(c.x - r * 0.55, c.y + r * 0.35)], s);
    p.line_segment([pos2(c.x + r * 0.05, c.y + r * 0.4), pos2(c.x + r * 0.55, c.y + r * 0.4)], s);
}

/// Four-point sparkle with a blue → purple → pink gradient.
pub fn gemini_icon(p: &Painter, c: Pos2, r: f32) {
    let mut mesh = Mesh::default();
    let color_at = |pt: Pos2| {
        let t = ((pt.x - c.x) + (pt.y - c.y) + 2.0 * r) / (4.0 * r);
        if t < 0.5 {
            lerp_color(GEMINI_BLUE, GEMINI_PURPLE, t * 2.0)
        } else {
            lerp_color(GEMINI_PURPLE, GEMINI_PINK, (t - 0.5) * 2.0)
        }
    };
    mesh.colored_vertex(c, color_at(c));
    let steps = 14;
    let mut ring = Vec::new();
    for k in 0..4 {
        let a0 = k as f32 * PI / 2.0 - PI / 2.0;
        let a1 = a0 + PI / 2.0;
        let tip0 = c + vec2(a0.cos(), a0.sin()) * r;
        let tip1 = c + vec2(a1.cos(), a1.sin()) * r;
        let am = (a0 + a1) / 2.0;
        let ctrl = c + vec2(am.cos(), am.sin()) * r * 0.08;
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let q = tip0.to_vec2() * (1.0 - t) * (1.0 - t) + ctrl.to_vec2() * 2.0 * t * (1.0 - t) + tip1.to_vec2() * t * t;
            ring.push(q.to_pos2());
        }
    }
    for pt in &ring {
        mesh.colored_vertex(*pt, color_at(*pt));
    }
    let n = ring.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    p.add(Shape::mesh(mesh));
}

// ------------------------------------------------------------------------------------------ pieces

/// How full an agent's context window is, in percent, when its size is known.
fn pct_of(live: &Live) -> Option<f32> {
    live.context_pct.or_else(|| live.context_size.map(|s| live.context_tokens as f32 / s as f32 * 100.0))
}

/// The snapshot's entry for an agent, unless another tool has taken its process group's place.
fn entry<'d>(data: &'d HashMap<u32, PaneAgent>, a: &AgentPane) -> Option<&'d PaneAgent> {
    data.get(&a.pgid).filter(|d| d.tool == a.tool)
}

/// What an agent's conversation has cost so far ("$0.31", or its tokens when no price is known), from the snapshot.
/// Screenshot mode's sample conversations (`UsageUi::demo`) stand in for the snapshot's.
pub fn cost_of(snap: Option<&Snapshot>, ui: &UsageUi, a: &AgentPane) -> Option<String> {
    let data = ui.demo.as_ref().or(snap.map(|s| &s.agents))?;
    entry(data, a).and_then(|d| d.live.as_ref()).and_then(spent)
}

/// What is known of an agent, from the snapshot (or the samples, as in `cost_of`): for `agent_card`.
pub fn data_of<'a>(snap: Option<&'a Snapshot>, ui: &'a UsageUi, a: &AgentPane) -> Option<&'a PaneAgent> {
    entry(ui.demo.as_ref().or(snap.map(|s| &s.agents))?, a)
}

/// An agent's conversation, from the same.
pub fn live_of<'a>(snap: Option<&'a Snapshot>, ui: &'a UsageUi, a: &AgentPane) -> Option<&'a Live> {
    data_of(snap, ui, a)?.live.as_ref()
}

/// What an agent's conversation has cost so far at API list prices; its tokens where no price is known.
fn spent(l: &Live) -> Option<String> {
    Spend::of(&l.totals).short()
}

/// What an agent's conversation has cost so far ("$0.31", or its tokens when no price is known), from `data` (a
/// snapshot's agents, or screenshot mode's samples).
pub fn cost_in(data: &HashMap<u32, PaneAgent>, a: &AgentPane) -> Option<String> {
    entry(data, a).and_then(|d| d.live.as_ref()).and_then(spent)
}

/// The files an agent edited, the latest first: the names of three, and how many more.
fn edited(paths: &[String]) -> String {
    let names: Vec<&str> = paths.iter().take(3).map(|p| p.rsplit('/').next().unwrap_or(p)).collect();
    match paths.len() {
        n if n > 3 => format!("{} +{}", names.join(", "), n - 3),
        _ => names.join(", "),
    }
}

/// What S-term knows of an agent beyond what the roster shows, as (what, value) lines: its model, how full its context
/// is, what it cost and in how many replies, the files it edited, its folder. `now` is unix seconds.
pub fn agent_facts(data: &PaneAgent, now: i64) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(l) = &data.live {
        if !l.model.is_empty() {
            out.push(("Model", model_name(&l.model)));
        }
        match (pct_of(l), l.context_size) {
            (Some(p), Some(size)) => out.push(("Context", format!("{p:.0}% of {}", tokens(size)))),
            (Some(p), None) => out.push(("Context", format!("{p:.0}% ({} tokens)", tokens(l.context_tokens)))),
            (None, _) if l.context_tokens > 0 => out.push(("Context", format!("{} tokens", tokens(l.context_tokens)))),
            _ => {}
        }
        let (spend, all) = (Spend::of(&l.totals), l.totals.iter().map(|m| m.total()).sum::<u64>());
        if all > 0 {
            out.push(("Cost", spend.text()));
            out.push(("Used", format!("{} tokens in {} repl{}", tokens(all), l.requests, if l.requests == 1 { "y" } else { "ies" })));
        }
        if !l.changed.is_empty() {
            out.push(("Edited", edited(&l.changed)));
        }
        out.push(("Last reply", ago(now, l.last_ts)));
    }
    out.extend(data.folder.clone().map(|f| ("Folder", f)));
    out
}

/// `agent_facts` as the lower part of an agent's hover card in the roster. `data` is what `data_of` gives (None: its
/// files weren't read yet).
pub fn agent_card(ui: &mut egui::Ui, theme: &Theme, a: &AgentPane, data: Option<&PaneAgent>, now: i64) {
    let facts = data.map(|d| agent_facts(d, now)).unwrap_or_default();
    egui::Grid::new(("s-term-agent-tip", a.window, a.pane)).num_columns(2).spacing(vec2(14.0, 3.0)).show(ui, |ui| {
        for (what, value) in &facts {
            ui.label(RichText::new(*what).size(text_size::CAPTION).color(theme.ink.tertiary));
            ui.label(RichText::new(value).size(text_size::CAPTION).color(theme.ink.primary));
            ui.end_row();
        }
    });
    let live = data.and_then(|d| d.live.as_ref());
    let notes = match live {
        Some(l) => Spend::of(&l.totals).notes(),
        None => vec![if data.is_some() { "No reply yet".to_string() } else { "Reading its conversation…".to_string() }],
    };
    for n in notes {
        ui.label(RichText::new(n).size(text_size::CAPTION).color(theme.ink.tertiary));
    }
}

/// One model in the Usage list: its tokens across tools and ids (Antigravity has an id per effort
/// level), under its display name.
struct ModelLine<'a> {
    name: String,
    ids: Vec<&'a str>,
    t: ModelTotal,
    spend: Spend,
}

/// The models of `totals` merged by display name, busiest first.
fn model_lines<'a>(totals: impl Iterator<Item = &'a ModelTotal> + Clone) -> Vec<ModelLine<'a>> {
    let mut out: Vec<ModelLine> = Vec::new();
    let all = totals.clone();
    for m in totals {
        let name = model_name(&m.model);
        let Some(l) = out.iter_mut().find(|l| l.name == name) else {
            out.push(ModelLine { name, ids: vec![&m.model], t: m.clone(), spend: Spend::default() });
            continue;
        };
        l.ids.push(&m.model);
        let t = &mut l.t;
        (t.input, t.output, t.cache_read, t.cache_write, t.requests) = (t.input + m.input, t.output + m.output, t.cache_read + m.cache_read, t.cache_write + m.cache_write, t.requests + m.requests);
        t.cost = match (t.cost, m.cost) {
            (Some(mut a), Some(b)) => {
                a += b;
                Some(a)
            }
            (a, b) => a.or(b),
        };
    }
    for l in &mut out {
        l.spend = Spend::of(all.clone().filter(|m| l.ids.contains(&&*m.model)));
    }
    out.sort_by_key(|l| std::cmp::Reverse(l.t.total()));
    out
}

/// Tokens per hour for the last 24 hours (index 23 = this hour), mirrored around one baseline:
/// output above it, input (cache included) right below it. Input is hundreds of times output, so
/// each half has its own scale, and the caller labels each with its peak. Hover an hour for its
/// numbers.
fn hour_chart(ui: &mut egui::Ui, theme: &Theme, output: &[u64; 24], input: &[u64; 24]) {
    let half = 22.0;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 2.0 * half + 1.0), Sense::hover());
    let p = ui.painter();
    let mid = r.min.y + half + 0.5;
    let w = r.width() / 24.0;
    let hover = resp.hover_pos().map(|pos| (((pos.x - r.min.x) / w) as usize).min(23));
    p.line_segment([pos2(r.min.x, mid), pos2(r.max.x, mid)], Stroke::new(1.0_f32, theme.header));
    for (vals, color, up) in [(output, theme.accent, true), (input, theme.accent2, false)] {
        let max = *vals.iter().max().unwrap_or(&0);
        for (i, &v) in vals.iter().enumerate() {
            if v == 0 || max == 0 {
                continue;
            }
            let f = v as f32 / max as f32;
            let h = (f * (half - 1.5)).max(2.0);
            let x = r.min.x + i as f32 * w;
            let c = if hover == Some(i) { theme.text } else { color.gamma_multiply(0.35 + 0.65 * f) };
            let (top, bottom) = if up { (mid - 1.5 - h, mid - 1.5) } else { (mid + 1.5, mid + 1.5 + h) };
            p.rect_filled(Rect::from_min_max(pos2(x + 1.5, top), pos2(x + w - 1.5, bottom)), 1.5, c);
        }
    }
    if let Some(i) = hover {
        let hours_ago = 23 - i as i64;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let h = crate::usage::hour_of(now - hours_ago * 3600);
        let when = if hours_ago == 0 { format!("{h:02}:00 (this hour)") } else { format!("{h:02}:00") };
        // One widget spans all 24 bars, so anchor the tooltip to the hovered column, not the widget's left edge.
        let col = Rect::from_min_max(pos2(r.min.x + i as f32 * w, r.min.y), pos2(r.min.x + (i + 1) as f32 * w, r.max.y));
        egui::show_tooltip_for(ui.ctx(), ui.layer_id(), resp.id.with(i), &col, |ui| {
            ui.label(RichText::new(when).strong());
            ui.label(format!("{} output tokens", tokens(output[i])));
            ui.label(format!("{} input tokens", tokens(input[i])));
        });
    }
}

pub fn card(ui: &mut egui::Ui, theme: &Theme, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none().fill(theme.elevated).stroke(Stroke::new(1.0_f32, theme.border)).rounding(12.0).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    ui.add_space(8.0);
}

// ------------------------------------------------------------------------------------------- public

/// What the user asked for in the AI view.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    /// Sign in to Antigravity: its CLI, in a new pane.
    SignIn,
    /// Ask Antigravity for its limits again.
    AskAgain,
    /// The settings' AI tools, where Claude Code's status line is set up.
    SetUp,
}

/// One plan limit as the panel tells it.
struct Left {
    /// Whose, and over how long: "Claude, 5 hours".
    label: String,
    /// The tool alone, for the head's sentence.
    who: String,
    used: f32,
    hours: f32,
    /// Seconds until it starts again.
    resets: Option<(i64, String)>,
    /// When it is gone at the pace so far.
    gone: Option<String>,
}

impl Left {
    fn new(who: &str, hours: f32, l: Limit, now: i64) -> Self {
        let l = l.at(now);
        let label = format!("{who}, {}", if hours < 24.0 { "5 hours" } else { "this week" });
        let used = (l.pct / 100.0).clamp(0.0, 1.0);
        let gone = l.resets_at.filter(|_| used > 0.0).map(|t| {
            let been = (hours * 3600.0) as i64 - (t - now);
            when(now + (been.max(0) as f32 * (1.0 - used) / used) as i64, now)
        });
        Self { label, who: who.to_owned(), used, hours, resets: l.resets_at.map(|t| (t - now, when(t, now))), gone }
    }
    fn elapsed(&self) -> Option<f32> {
        self.resets.as_ref().map(|(s, _)| (1.0 - *s as f32 / (self.hours * 3600.0)).clamp(0.0, 1.0))
    }
    fn standing(&self) -> panel::Standing {
        panel::standing(self.used, self.elapsed())
    }
    /// How much it presses: used up first, then what runs out earliest, then what has least left.
    fn pressing(&self) -> (u8, f32) {
        match self.standing() {
            Standing::Out => (3, self.used),
            Standing::Short(part) => (2, part * self.hours),
            Standing::Low => (1, self.used),
            Standing::Fine => (0, self.used),
        }
    }
}

/// A time to come, by how far it is: "14:00", "tomorrow 09:00", "Tue 12:00".
fn when(t: i64, now: i64) -> String {
    let local = t + crate::usage::local_offset(t);
    let clock = format!("{}:{:02}", local.rem_euclid(86400) / 3600, local.rem_euclid(3600) / 60);
    match crate::usage::day_of(t) - crate::usage::day_of(now) {
        0 => clock,
        1 => format!("tomorrow {clock}"),
        _ => format!("{} {clock}", WEEKDAYS[weekday(crate::usage::day_of(t)) as usize]),
    }
}

/// The panel's answer, what stands under it, and whether it warns: what is left, by the limit that presses most, over
/// today's cost; the cost alone where no limit is known.
fn answer(left: &[Left], today: &Spend) -> (String, String, bool) {
    // Tokens without a price are never left out in silence.
    let cost = match (today.usd, today.unpriced) {
        (None, 0) => "nothing used today".into(),
        (Some(x), 0) => format!("{} today", today.mark(x)),
        (Some(x), _) => format!("over {} today", today.mark(x)),
        (None, _) => format!("{} tokens today, no price yet", tokens(today.unpriced)),
    };
    let first = |s: String| s[..1].to_uppercase() + &s[1..];
    let Some(l) = left.iter().max_by(|a, b| a.pressing().partial_cmp(&b.pressing()).unwrap_or(std::cmp::Ordering::Equal)) else { return (first(cost), String::new(), false) };
    let until = l.resets.as_ref().map_or(String::new(), |(_, t)| format!(" until {t}"));
    let some = format!("{} % of {} left{until}", ((1.0 - l.used) * 100.0).round(), l.who);
    match l.standing() {
        Standing::Out => (format!("{} is used up{until}", l.who), first(cost), true),
        Standing::Short(part) => {
            let at = l.gone.as_ref().map_or(" before it resets".into(), |t| format!(" at {t}"));
            (format!("{} runs out{at}", l.who), format!("{} before it resets  \u{b7}  {cost}", panel::span(part * l.hours)), true)
        }
        Standing::Low => (some, first(cost), true),
        Standing::Fine => (some, first(cost), false),
    }
}

/// Today against the usual day: the tokens of the last 14 days, and the middle one of those with any. (What a day cost
/// isn't kept, only its tokens.)
fn days(s: &Snapshot) -> (Vec<f32>, Option<f32>) {
    let day = |d: i64| s.daily.get(&d).map_or(0, |m| m.values().map(|v| v.total).sum::<u64>()) as f32;
    let all: Vec<f32> = (s.today - 13..=s.today).map(day).collect();
    let mut before: Vec<f32> = all[..13].iter().copied().filter(|v| *v > 0.0).collect();
    before.sort_by(f32::total_cmp);
    // Under four days there is no "usual" yet.
    let usual = (before.len() >= 4).then(|| before[before.len() / 2]);
    (all, usual)
}

/// The AI usage panel, over the whole of `ui`: what is left of the plans, then what the tokens would cost and which
/// model takes it, then the activity, folded. (Who runs and what each one does is the roster's.) `agents` are the AI
/// CLIs in S-term's panes. The second answer: × was pressed.
pub fn tab(ui: &mut egui::Ui, theme: &Theme, snap: Option<&Snapshot>, state: &mut UsageUi, cfg: &mut Config, agents: &[AgentPane]) -> (Option<Pick>, bool) {
    let shell = Panel::new("usage", "AI usage").closes("Hide panel (Ctrl+Shift+B)");
    let Some(s) = snap else {
        let out = shell.show(ui, theme, |p| p.loading("Reading what your AI tools wrote down", 5));
        return (None, out.closed);
    };
    // A tool is there when its files are, or when it runs in a pane (before its first transcript, say).
    let running = |tool: &str| agents.iter().any(|a| a.tool == tool);
    let claude = (s.claude.installed || running("claude")) && cfg.show_claude;
    let agy = (s.agy.installed || running("agy")) && cfg.show_antigravity;
    let codex = (s.codex.installed || running("codex")) && cfg.show_codex;
    if !claude && !agy && !codex {
        let e = if cfg.show_claude || cfg.show_antigravity || cfg.show_codex {
            Empty::new("No session yet").hint("What your AI tools cost, and how much of their plans is left, shows here from their first session on.")
        } else {
            Empty::new("Choose your AI tools").hint("Turn on the ones you use in Settings \u{2192} AI tools. Then this panel says what they cost and how much of their plans is left.")
        };
        let out = shell.show(ui, theme, |p| p.empty(e.icon(s_style::icons::Icon::Sparkle)));
        return (None, out.closed);
    }
    let tools: Vec<&ToolStats> = [(claude, &s.claude), (codex, &s.codex), (agy, &s.agy)].into_iter().filter(|t| t.0).map(|t| t.1).collect();

    // ---- what is left: Claude Code's from its status line, Antigravity's from `agy -p /usage`
    let mut left: Vec<Left> = Vec::new();
    let claude_lim = s.limits.as_ref().filter(|l| claude && (l.five_hour.is_some() || l.seven_day.is_some()));
    if let Some(l) = claude_lim {
        left.extend([(5.0, l.five_hour), (168.0, l.seven_day)].into_iter().filter_map(|(h, w)| Some(Left::new("Claude", h, w?, s.now))));
    }
    // Antigravity, when it can't say: it isn't signed in, or it failed. S-term doesn't ask it again by itself.
    let quota = s.agy_quota.as_deref().filter(|q| agy && !q.groups.is_empty() && s.agy_login != AgyLogin::Out);
    for g in quota.map_or(&[][..], |q| &q.groups) {
        left.extend([(5.0, g.five_hour), (168.0, g.weekly)].into_iter().filter_map(|(h, w)| Some(Left::new(g.short_name(), h, w?, s.now))));
    }
    let read = claude_lim.map(|l| l.updated).into_iter().chain(quota.map(|q| q.updated)).min();

    let of = |w: Window| tools.iter().filter_map(move |st| st.windows.get(&w)).flatten();
    let today = Spend::of(of(Window::Today));
    let (line, note, warns) = answer(&left, &today);
    if std::mem::take(&mut state.activity) {
        panel::set_open(ui.ctx(), "usage/Activity", true);
    }
    let shell = shell.answer(&line).note(&note);
    let shell = if warns { shell.answer_ink(theme.tone.warning.fg) } else { shell };
    let mut pick = None;
    let out = shell.show(ui, theme, |p| {
        // ---- what needs the user
        if agy && s.agy_login == AgyLogin::Out {
            match p.notice(Notice::warning("Antigravity is signed out").text("Its limits show a minute after you sign in.").buttons(&["Sign in", "Try again"])) {
                Some(0) => pick = Some(Pick::SignIn),
                Some(_) => pick = Some(Pick::AskAgain),
                None => {}
            }
        } else if let (true, None, AgyLogin::Failed(why)) = (agy, quota, &s.agy_login) {
            if p.notice(Notice::failed("Antigravity didn't give its limits").text(why).buttons(&["Try again"])).is_some() {
                pick = Some(Pick::AskAgain);
            }
        }
        if let Some(problem) = crate::pricing::problem() {
            p.notice(Notice::warning("prices.json can't be used").text(&format!("{problem}. The built-in prices stand in. It is at {}", crate::pricing::own_path().display())));
        }

        if !left.is_empty() || claude {
            let note = read.map_or(String::new(), |t| format!("read {}", ago(s.now, t)));
            p.section(Section::new("What is left").note(&note).fixed(), |p| {
                for l in &left {
                    let m = Meter::new(&l.label, l.used).hours(l.hours);
                    let m = l.elapsed().map_or(m, |e| m.elapsed(e));
                    p.meter(match &l.resets {
                        Some((_, t)) => m.resets(t),
                        None => m.line("Starts with the next message"),
                    });
                }
                if claude && claude_lim.is_none() {
                    p.meter(Meter::unknown("Claude", if s.statusline_seen { "Shows after Claude Code's next reply" } else { "Claude Code says it in its status line, once that is set up" }));
                    if !s.statusline_seen && p.buttons(&[(s_style::widgets::Kind::Secondary, "Set it up")]).is_some() {
                        pick = Some(Pick::SetUp);
                    }
                }
                if codex {
                    p.meter(Meter::unknown("Codex", "Codex doesn't say how much is left"));
                }
            });
        }

        // ---- what it costs, and which model takes it
        p.section(Section::new("Cost").note(if left.is_empty() { "at API prices" } else { "API prices, not your bill" }).fixed(), |p| {
            p.choice(&mut state.window, &[(Window::FiveHours, "5 hours"), (Window::Today, "Today"), (Window::Week, "7 days")]);
            p.space(6.0);
            cost(p, theme, s, state.window, &Spend::of(of(state.window)), model_lines(of(state.window)));
        });

        // ---- the last 24 hours and the days
        let sessions: usize = tools.iter().map(|st| st.sessions_today).sum();
        let closed = format!("{sessions} session{} today", if sessions == 1 { "" } else { "s" });
        p.section(Section::new("Activity").closed().note(&closed), |p| {
            p.ui(|ui| {
                hours(ui, theme, &tools);
                ui.add_space(10.0);
                heatmap(ui, theme, s, state, &mut cfg.heat_metric);
            });
        });
    });
    (pick, out.closed)
}

/// The cost of a window: the sum with what it means, and a row a model, the dearest first, that opens to its tokens.
fn cost(p: &mut panel::Body, theme: &Theme, s: &Snapshot, w: Window, spend: &Spend, mut models: Vec<ModelLine>) {
    let unit = match w {
        Window::FiveHours => "in 5 hours",
        Window::Today => "today",
        Window::Week => "in 7 days",
    };
    if models.is_empty() {
        p.text(&format!("Nothing used {unit}."));
        return;
    }
    // Never a sum that leaves tokens out in silence.
    let missing = (spend.unpriced > 0).then(|| match &spend.no_price[..] {
        [one] => format!("Without {one}, no price yet"),
        more => format!("Without {} models, no price yet", more.len()),
    });
    let (days, usual) = days(s);
    let of_usual = usual.filter(|_| w == Window::Today).zip(days.last()).map(|(u, d)| match d / u {
        r if r < 0.7 => "Fewer tokens than on a usual day",
        r if r <= 1.4 => "About a usual day's tokens",
        r if r < 2.5 => "More tokens than on a usual day",
        _ => "Far more tokens than on a usual day",
    });
    let meaning = missing.clone().or(of_usual.map(String::from)).unwrap_or_else(|| format!("{} tokens; your plan bills differently", tokens(spend.tokens)));
    let sum = spend.usd.map(|x| spend.mark(x));
    let f = match &sum {
        Some(x) => Figure::new(x, "").meaning(&meaning).days(&days).days_are("tokens, 14 days"),
        None => Figure::unknown("No price yet", &meaning),
    };
    p.figure(if let Some(u) = usual { f.usual(u) } else { f }).on_hover_text(std::iter::once("What these tokens would cost at the providers' pay-as-you-go prices. Your plan bills differently. The bars are the tokens of the last 14 days, the line a usual day.".to_string()).chain(spend.notes()).collect::<Vec<_>>().join("\n\n"));
    p.space(6.0);
    let price = |l: &ModelLine| l.t.cost.map(|c| c.total());
    models.sort_by(|a, b| price(b).unwrap_or(f64::MAX).total_cmp(&price(a).unwrap_or(f64::MAX)));
    let all = spend.usd.unwrap_or(0.0).max(1e-9);
    p.few("models", "models", models.len(), 4, |p, i| {
        let l = &models[i];
        let value = price(l).map_or("no price yet".to_owned(), |x| l.spend.mark(x));
        let row = Row::new(&l.name).value(&value);
        let row = match price(l) {
            Some(x) => row.share((x / all) as f32),
            None => row.value_ink(theme.ink.secondary),
        };
        p.fold_row(&l.name, row, |p| {
            let c = l.t.cost;
            for (what, n, x) in [("Written", l.t.output, c.map(|c| c.output)), ("Read", l.t.input, c.map(|c| c.input)), ("Read again from the cache", l.t.cache_read, c.map(|c| c.cache_read)), ("Kept in the cache", l.t.cache_write, c.map(|c| c.cache_write))] {
                p.fact(what, &x.map_or(tokens(n), |x| format!("{}  \u{b7}  {}", tokens(n), l.spend.mark(x))));
            }
            p.fact("Replies", &l.t.requests.to_string());
        });
    });
}

/// The last 24 hours: output above the line, input below it, each half to its own scale, so each says its peak.
fn hours(ui: &mut egui::Ui, theme: &Theme, tools: &[&ToolStats]) {
    let (mut hourly, mut hourly_in) = ([0u64; 24], [0u64; 24]);
    for st in tools {
        for i in 0..24 {
            hourly[i] += st.hourly[i];
            hourly_in[i] += st.hourly_in[i];
        }
    }
    let peak = |v: &[u64; 24]| tokens(v.iter().copied().max().unwrap_or(0));
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Output · peak {}", peak(&hourly))).size(10.5).color(theme.muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new("last 24 hours").size(10.5).color(theme.muted));
        });
    });
    ui.add_space(2.0);
    hour_chart(ui, theme, &hourly, &hourly_in);
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Input · peak {}", peak(&hourly_in))).size(10.5).color(theme.muted));
    });
}

/// What the roster's foot shows of one AI tool: the focused pane's (or, when it runs none, whichever runs). Its plan's
/// 5-hour and weekly use (Claude Code's from its status line, Antigravity's from `agy -p /usage` for the model in use),
/// or, with no limits known, its tokens in the last 5 hours and 7 days; its context window, when its live
/// conversation is in the focused pane's folder; and the lines of the foot's tooltip.
pub struct FootMeter {
    pub tool: &'static str,
    pub five_hour: Option<Limit>,
    pub week: Option<Limit>,
    pub tokens: Option<(u64, u64)>,
    pub context: Option<f32>,
    pub tip: Vec<String>,
}

pub fn meter(s: &Snapshot, cfg: &Config, fg: Option<&str>) -> Option<FootMeter> {
    let now = s.now;
    let pick = meter_tool(fg, [(s.claude.running, cfg.show_claude), (s.codex.running, cfg.show_codex), (s.agy.running, cfg.show_antigravity)])?;
    let resets = |l: &Limit| l.resets_at.filter(|t| *t > now).map_or(String::new(), |t| format!("  ·  resets in {}", duration(t - now)));
    let (st, name) = match pick {
        "codex" => (&s.codex, "Codex"),
        "agy" => (&s.agy, "Antigravity"),
        _ => (&s.claude, "Claude Code"),
    };
    let mut m = FootMeter { tool: pick, five_hour: None, week: None, tokens: None, context: None, tip: Vec::new() };
    if let Some(l) = st.live.as_ref().filter(|l| l.here) {
        m.context = pct_of(l);
        match m.context {
            Some(p) => m.tip.push(format!("{name} · context window: {p:.0}% used ({} tokens)  ·  {}", tokens(l.context_tokens), model_name(&l.model))),
            None => m.tip.push(format!("{name} · context: {} tokens  ·  {}", tokens(l.context_tokens), model_name(&l.model))),
        }
    }
    let (five, week, group) = match pick {
        "claude" => (s.limits.as_ref().and_then(|l| l.five_hour), s.limits.as_ref().and_then(|l| l.seven_day), None),
        "agy" => match s.agy_quota.as_ref().and_then(|q| q.group_for(st.live.as_ref().map(|l| &*l.model), now)) {
            Some(g) => (g.five_hour, g.weekly, Some(g.name.clone())),
            None => (None, None, None),
        },
        _ => (None, None, None),
    };
    let of = group.map(|g| format!("{g} · ")).unwrap_or_default();
    m.five_hour = five.map(|l| l.at(now));
    m.week = week.map(|l| l.at(now));
    if let Some(f) = m.five_hour {
        m.tip.push(format!("{of}5-hour limit: {:.0}% used{}", f.pct, resets(&f)));
    }
    if let Some(w) = m.week {
        m.tip.push(format!("{of}Weekly limit: {:.0}% used{}", w.pct, resets(&w)));
    }
    if m.five_hour.is_none() && m.week.is_none() {
        let sum = |w: Window| st.windows.get(&w).map_or(0, |v| v.iter().map(|m| m.total()).sum::<u64>());
        let (h5, wk) = (sum(Window::FiveHours), sum(Window::Week));
        m.tokens = Some((h5, wk));
        m.tip.push(format!("{name} tokens: {} in the last 5 hours  ·  {} in the last 7 days", tokens(h5), tokens(wk)));
    }
    Some(m)
}

/// Which tool the foot's meter follows (`claude`, `codex` or `agy`). `tools` is (running, turned on)
/// for each, in that order. The focused pane's program wins over a tool running elsewhere.
fn meter_tool(fg: Option<&str>, tools: [(bool, bool); 3]) -> Option<&'static str> {
    const NAMES: [&str; 3] = ["claude", "codex", "agy"];
    NAMES.iter().zip(tools).find(|(n, (_, on))| *on && fg == Some(**n)).or_else(|| NAMES.iter().zip(tools).find(|(_, (run, on))| *run && *on)).map(|(n, _)| *n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(model: &str, tokens: u64, dollars: Option<f64>, stand_in: Option<&str>) -> ModelTotal {
        ModelTotal { model: model.into(), input: tokens, requests: 1, cost: dollars.map(|input| crate::pricing::Cost { input, ..Default::default() }), stand_in: stand_in.map(String::from), ..Default::default() }
    }

    #[test]
    fn the_panels_first_line_says_what_presses_most_and_leaves_no_token_out() {
        let now = 1_766_500_000;
        let left = |hours: f32, pct: f32, resets_in: f32| Left::new("Claude", hours, Limit { pct, resets_at: Some(now + (resets_in * 3600.0) as i64) }, now);
        let spend = Spend { usd: Some(3.4), ..Default::default() };
        // 78 % gone with 3 of 5 hours: 22 % more lasts 51 minutes of the 2 hours left.
        let (line, note, warns) = answer(&[left(5.0, 78.0, 2.0), left(168.0, 41.0, 74.0)], &spend);
        assert!(line.starts_with("Claude runs out at ") && warns, "{line}");
        assert!(note.contains("before it resets") && note.ends_with("$3.40 today"), "{note}");
        let (line, _, warns) = answer(&[left(5.0, 30.0, 2.0), left(168.0, 41.0, 74.0)], &spend);
        assert!(line.starts_with("59 % of Claude left until ") && !warns, "{line}");
        let (line, _, warns) = answer(&[left(5.0, 100.0, 2.0)], &spend);
        assert!(line.starts_with("Claude is used up until ") && warns, "{line}");
        assert_eq!(answer(&[], &spend).0, "$3.40 today");
        assert_eq!(answer(&[], &Spend { usd: Some(3.4), unpriced: 9, ..Default::default() }).0, "Over $3.40 today");
        assert_eq!(answer(&[], &Spend::default()).0, "Nothing used today");
    }

    #[test]
    fn a_cost_never_leaves_tokens_out_in_silence() {
        let opus = used("claude-opus-5-6", 3_000_000, Some(4.12), None);
        let saga = used("claude-saga-1", 2_700_000, None, None);
        let newer = used("claude-opus-5-7", 100_000, Some(0.40), Some("claude-opus-5.6"));
        let told = |t: &[&ModelTotal]| {
            let s = Spend::of(t.iter().copied());
            (s.text(), s.short(), s.today().0, s.notes().len())
        };
        assert_eq!(told(&[&opus]), ("$4.12".into(), Some("$4.12".into()), "$4.12".into(), 0));
        assert_eq!(told(&[&opus, &saga]), ("$4.12 + 2.7M tokens unpriced".into(), Some("$4.12 + 2.7M tokens".into()), "$4.12 + 2.7M tokens".into(), 1));
        assert_eq!(told(&[&saga]), ("2.7M tokens, no price yet".into(), Some("2.7M tokens".into()), "2.7M tokens".into(), 1));
        // One that stands in marks every sum it is in.
        assert_eq!(told(&[&newer]), ("≈$0.40".into(), Some("≈$0.40".into()), "≈$0.40".into(), 1));
        assert_eq!(told(&[&opus, &newer, &saga]).0, "≈$4.52 + 2.7M tokens unpriced");
        assert_eq!(told(&[]), ("$0.00".into(), None, "$0.00".into(), 0));
        assert_eq!(Spend::of([&saga]).today().1, "today, no price yet");
        assert_eq!(Spend::of([&newer, &newer]).notes(), ["≈ Opus 5.7 has no price here yet: Opus 5.6's stands in for it"]);
        assert_eq!(Spend::of([&saga]).notes(), ["No price yet for Saga 1 (2.7M tokens)"]);
        // A part of it (what an agent cost while the user was away) is told only when all of it has a price.
        assert_eq!((Spend::of([&opus]).amount(0.5), Spend::of([&newer]).amount(0.1), Spend::of([&opus, &saga]).amount(0.5)), (Some("$0.50".into()), Some("≈$0.10".into()), None));
        // A model with nothing used isn't missing a price.
        assert_eq!(told(&[&used("claude-saga-1", 0, None, None)]).0, "$0.00");
    }

    #[test]
    fn models_of_one_name_are_one_line_with_one_cost() {
        let t = [used("gemini-5-neon-high", 10, Some(1.0), Some("gemini-4-neon")), used("claude-opus-5-6", 50, Some(2.0), None), used("gemini-5-neon-low", 30, Some(0.5), Some("gemini-4-neon"))];
        let l = model_lines(t.iter());
        assert_eq!(l.iter().map(|l| (l.name.as_str(), l.t.total(), l.spend.text())).collect::<Vec<_>>(), [("Opus 5.6", 50, "$2.00".to_string()), ("Gemini 5 Neon", 40, "≈$1.50".to_string())]);
    }

    #[test]
    fn an_agent_s_card_has_what_the_roster_does_not_show() {
        const NOW: i64 = 1_765_000_000;
        let live = |size: Option<u64>, totals: Vec<ModelTotal>, files: &[&str]| Live { label: String::new(), model: "claude-opus-5-6".into(), context_tokens: 124_000, context_size: size, context_pct: None, last_ts: NOW - 130, requests: 12, totals, here: false, changed: files.iter().map(|f| f.to_string()).collect(), changed_at: files.iter().map(|_| 0).collect(), step: None };
        let facts = |live: Option<Live>| agent_facts(&PaneAgent { tool: "claude", folder: Some("s-term".into()), live }, NOW).into_iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>();
        let full = live(Some(200_000), vec![used("claude-opus-5-6", 2_900_000, Some(4.12), None)], &["/p/src/a.rs", "/p/b.rs", "/p/c.rs", "/p/d.rs"]);
        assert_eq!(facts(Some(full)), ["Model: Opus 5.6", "Context: 62% of 200k", "Cost: $4.12", "Used: 2.9M tokens in 12 replies", "Edited: a.rs, b.rs, c.rs +1", "Last reply: 2m ago", "Folder: s-term"]);
        assert_eq!(facts(Some(live(None, vec![], &["/p/b.rs"]))), ["Model: Opus 5.6", "Context: 124k tokens", "Edited: b.rs", "Last reply: 2m ago", "Folder: s-term"]);
        assert_eq!(facts(None), ["Folder: s-term"]);
    }

    #[test]
    fn usd_format() {
        assert_eq!(usd(Vec::<f64>::new().iter().sum()), "$0.00");
        assert_eq!(usd(0.0), "$0.00");
        assert_eq!(usd(0.0039), "<$0.01");
        assert_eq!(usd(0.72), "$0.72");
        assert_eq!(usd(140.584), "$140.58");
        assert_eq!(usd(1234.4), "$1,234");
        assert_eq!(usd(20_005.0), "$20,005");
        assert_eq!(usd(2_500_000.0), "$2.50M");
    }

    #[test]
    fn meter_follows_focused_pane() {
        let all = [(true, true); 3];
        // Claude runs elsewhere, but the focused pane runs agy.
        assert_eq!(meter_tool(Some("agy"), all), Some("agy"));
        assert_eq!(meter_tool(Some("codex"), all), Some("codex"));
        // A shell or another program in the focused pane: Claude, then Codex, then Antigravity.
        assert_eq!(meter_tool(Some("vim"), all), Some("claude"));
        assert_eq!(meter_tool(None, [(false, true), (false, true), (true, true)]), Some("agy"));
        // A tool turned off in Settings is never shown, even in the focused pane.
        assert_eq!(meter_tool(Some("agy"), [(true, true), (false, true), (true, false)]), Some("claude"));
        assert_eq!(meter_tool(None, [(false, true); 3]), None);
    }
}
