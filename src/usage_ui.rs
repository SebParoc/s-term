//! Drawing for the AI usage tab and the status-bar meter.

use std::collections::HashMap;
use std::f32::consts::PI;

use egui::{pos2, vec2, Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke};

use crate::theme::{c32, lerp_color, Theme};
use s_style::tokens::text_size;
use s_style::icons::Icon;
use s_style::panel::{self, Action, Empty, Figure, Meter, Notice, Panel, Row, Section, Standing};
use crate::words;
use crate::config::{Config, HeatMetric};
use crate::usage::{civil, weekday, AgyLogin, DayStat, Limit, Live, ModelTotal, PaneAgent, Snapshot, Spent, ToolStats, Window};

pub const CLAUDE_ORANGE: Color32 = Color32::from_rgb(0xd9, 0x77, 0x57);
const GEMINI_BLUE: Color32 = Color32::from_rgb(0x42, 0x85, 0xf4);
const GEMINI_PURPLE: Color32 = Color32::from_rgb(0x9b, 0x72, 0xcb);
const GEMINI_PINK: Color32 = Color32::from_rgb(0xd9, 0x65, 0x70);
pub const CODEX_TEAL: Color32 = Color32::from_rgb(0x3e, 0xc6, 0xa8);

pub struct UsageUi {
    window: Window,
    /// Screenshot mode's sample agents, shown instead of what the snapshot found.
    pub demo: Option<HashMap<u32, PaneAgent>>,
    /// And what each of their conversations used.
    pub demo_spent: Vec<Spent>,
    /// And the plan's limits.
    pub demo_limits: Option<crate::usage::Limits>,
}

impl Default for UsageUi {
    fn default() -> Self {
        Self { window: Window::Today, demo: None, demo_spent: Vec::new(), demo_limits: None }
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

/// A calendar of what each day used, a column a week, in the colour of the day's busiest model. What it measures is set in
/// Settings (`HeatMetric`); the pointer on a day says it in figures.
fn calendar(ui: &mut egui::Ui, theme: &Theme, s: &Snapshot, metric: HeatMetric) {
    let value = |day: i64| -> (u64, Option<&str>) {
        let Some(models) = s.daily.get(&day) else { return (0, None) };
        (models.values().map(|v| metric_of(v, metric)).sum(), models.iter().max_by_key(|(_, v)| metric_of(v, metric)).map(|(k, _)| k.as_str()))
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
        p.text(pos2(rect.min.x, rect.min.y + 16.0 + i as f32 * (cell + gap) + cell / 2.0), Align2::LEFT_CENTER, name, FontId::proportional(text_size::CAPTION), theme.muted);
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
            p.text(pos2(x, rect.min.y + 6.0), Align2::LEFT_CENTER, MONTHS[(m - 1) as usize], FontId::proportional(text_size::CAPTION), theme.muted);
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
                    v.sort_by_key(|e| std::cmp::Reverse(metric_of(&e.2, metric)));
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
        (self.short().unwrap_or_else(|| "Nothing used".into()), words)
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

/// `claude-opus-5-5` -> `Opus 5.5`, `gemini-4-neon-high` -> `Gemini 4 Neon` (Antigravity puts the
/// effort level in the id; it isn't a different model).
pub fn model_name(id: &str) -> String {
    let id = id.split('[').next().unwrap_or(id);
    if let Some(rest) = id.strip_prefix("claude-") {
        let mut parts = rest.split('-').filter(|p| !(p.len() == 8 && p.chars().all(|c| c.is_ascii_digit())));
        let family = parts.next().unwrap_or("");
        let (version, words): (Vec<&str>, Vec<&str>) = parts.partition(|p| p.bytes().all(|c| c.is_ascii_digit()));
        let family = format!("{}{}", family[..1.min(family.len())].to_uppercase(), family.get(1..).unwrap_or(""));
        return [vec![&*family], vec![&*version.join(".")], words].concat().into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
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
            (Some(p), Some(size)) => out.push(("Context", format!("{} of {}", words::percent(p), tokens(size)))),
            (Some(p), None) => out.push(("Context", format!("{} ({} tokens)", words::percent(p), tokens(l.context_tokens)))),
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
        out.push(("Last reply", words::ago(now - l.last_ts)));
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
    /// Go to an agent's pane.
    Go(Option<u32>, u64),
}

/// One plan limit, as the panel and the roster's foot tell it: both count what is left.
pub struct Left {
    /// Whose, and over how long: "Claude, 5 hours".
    pub label: String,
    /// The tool alone, for the panel's first line.
    who: String,
    used: f32,
    hours: f32,
    /// Seconds until it starts again, and that time in words.
    resets: Option<(i64, String)>,
    /// When it is gone at the pace so far.
    gone: Option<String>,
}

impl Left {
    pub fn new(who: &str, hours: f32, l: Limit, now: i64) -> Self {
        let l = l.at(now);
        let label = format!("{who}, {}", if hours < 24.0 { "5 hours" } else { "this week" });
        let used = (l.pct / 100.0).clamp(0.0, 1.0);
        let gone = l.resets_at.filter(|_| used > 0.0).map(|t| {
            let been = (hours * 3600.0) as i64 - (t - now);
            words::when(now + (been.max(0) as f32 * (1.0 - used) / used) as i64, now)
        });
        Self { label, who: who.to_owned(), used, hours, resets: l.resets_at.map(|t| (t - now, words::when(t, now))), gone }
    }

    fn elapsed(&self) -> Option<f32> {
        self.resets.as_ref().map(|(s, _)| (1.0 - *s as f32 / (self.hours * 3600.0)).clamp(0.0, 1.0))
    }

    pub fn standing(&self) -> Standing {
        panel::standing(self.used, self.elapsed())
    }

    /// Its pace was judged: enough of its time and of itself is gone to say whether it lasts.
    fn judged(&self) -> bool {
        self.used >= 0.2 && self.elapsed().is_some_and(|e| e >= 0.1)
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

    /// What is left of it, 0 to 1, and in words: "29 % left".
    pub fn part(&self) -> f32 {
        1.0 - self.used
    }

    pub fn left(&self) -> String {
        format!("{} left", words::percent(self.part() * 100.0))
    }

    /// "resets 12:34".
    pub fn resets(&self) -> Option<String> {
        self.resets.as_ref().map(|(_, t)| format!("resets {t}"))
    }
}

/// The plan limits that are known, of the tools turned on: Claude Code's from its status line, Antigravity's from
/// `agy -p /usage`.
pub fn limits(s: &Snapshot, state: &UsageUi, cfg: &Config) -> Vec<Left> {
    let mut left: Vec<Left> = Vec::new();
    let two = |who: &str, five: Option<Limit>, week: Option<Limit>| [(5.0, five), (168.0, week)].into_iter().filter_map(|(h, w)| Some(Left::new(who, h, w?, s.now))).collect::<Vec<_>>();
    if let Some(l) = state.demo_limits.as_ref().or(s.limits.as_ref()).filter(|_| cfg.show_claude) {
        left.extend(two("Claude", l.five_hour, l.seven_day));
    }
    for g in s.agy_quota.iter().filter(|_| cfg.show_antigravity && s.agy_login != AgyLogin::Out).flat_map(|q| &q.groups) {
        left.extend(two(g.short_name(), g.five_hour, g.weekly));
    }
    left
}

/// The limit that presses most: the one the roster's foot shows and the panel's first line speaks of.
pub fn pressing(left: &[Left]) -> Option<&Left> {
    left.iter().rev().max_by(|a, b| a.pressing().partial_cmp(&b.pressing()).unwrap_or(std::cmp::Ordering::Equal))
}

/// The panel's answer, "can I go on?", and whether it warns: whether the plans last at this pace, by the limit that presses
/// most; today's cost where no limit is known.
fn answer(left: &[Left], today: &Spend) -> (String, bool) {
    let Some(l) = pressing(left) else {
        // Tokens without a price are never left out in silence.
        let cost = match (today.usd, today.unpriced) {
            (None, 0) => "Nothing used today".into(),
            (Some(x), 0) => format!("{} today", today.mark(x)),
            (Some(x), _) => format!("Over {} today", today.mark(x)),
            (None, _) => format!("{} tokens today", tokens(today.unpriced)),
        };
        return (cost, false);
    };
    let until = l.resets.as_ref().map_or(String::new(), |(_, t)| format!(" until {t}"));
    let some = format!("{} of {} left{until}", words::percent(l.part() * 100.0), l.who);
    match l.standing() {
        Standing::Out => (format!("{} is used up{until}", l.who), true),
        Standing::Short(_) => (l.gone.as_ref().map_or(format!("{} runs out before it resets", l.who), |t| format!("{} runs out at {t}", l.who)), true),
        Standing::Low => (some, true),
        // One tool is named; several are told together.
        Standing::Fine if left.iter().any(|x| x.judged()) => {
            let one = left.iter().all(|x| x.who == l.who);
            (if one { format!("{} lasts until it resets", l.who) } else { "Your plans last until they reset".into() }, false)
        }
        Standing::Fine if left.iter().all(|x| x.used < 0.2) => (format!("Plenty of {} left", l.who), false),
        Standing::Fine => (some, false),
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

/// A conversation and what it used, for its row: what it is called, and the pane it runs in when it does.
struct Eater<'a> {
    spent: &'a Spent,
    pane: Option<&'a AgentPane>,
    name: String,
    spend: Spend,
}

/// The conversations that used most in `w`, the dearest first. One in a pane has the name and colour it has in the roster.
fn eaters<'a>(s: &'a Snapshot, tools: &[&'a ToolStats], w: Window, state: &'a UsageUi, agents: &'a [AgentPane]) -> Vec<Eater<'a>> {
    let data = state.demo.as_ref().unwrap_or(&s.agents);
    let all: Vec<&Spent> = if state.demo.is_some() { state.demo_spent.iter().collect() } else { tools.iter().filter_map(|t| t.spent.get(&w)).flatten().collect() };
    let mut out: Vec<Eater> = all.into_iter().map(|x| {
        let pane = agents.iter().find(|a| a.tool == x.tool && entry(data, a).is_some_and(|d| d.conv.as_deref() == Some(&x.id)));
        let name = pane.map(|a| a.name.clone()).into_iter().chain([x.title.clone(), x.folder.clone()]).find(|n| !n.is_empty()).unwrap_or_else(|| "Without a name".into());
        Eater { spent: x, pane, name, spend: Spend::of(&x.totals) }
    }).collect();
    out.sort_by(|a, b| b.spent.usd().total_cmp(&a.spent.usd()).then(b.spent.tokens().cmp(&a.spent.tokens())));
    out
}

/// What `tools` used in `w` (or screenshot mode's samples did).
pub fn spent_in(state: &UsageUi, w: Window, tools: &[&ToolStats]) -> Spend {
    if state.demo.is_some() { Spend::of(state.demo_spent.iter().flat_map(|x| &x.totals)) } else { Spend::of(tools.iter().filter_map(|t| t.windows.get(&w)).flatten()) }
}

/// How many conversations show before the rest is one row.
const EATERS: usize = 4;

/// The AI usage panel, over the whole of `ui`. Its question is "can I go on, and what is eating it?": the first line says
/// whether the plans last, then the limits, then what the tokens went on, a row a conversation, the dearest first; the models
/// and the days are folded. (What each agent does is the roster's.) `agents` are the AI CLIs in S-term's panes. The second
/// answer: × was pressed.
pub fn tab(ui: &mut egui::Ui, theme: &Theme, snap: Option<&Snapshot>, state: &mut UsageUi, cfg: &Config, agents: &[AgentPane]) -> (Option<Pick>, bool) {
    let shell = Panel::new("usage", "AI usage").closes("Close (Ctrl+Shift+B)");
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
        let on = cfg.show_claude || cfg.show_antigravity || cfg.show_codex;
        let e = if on {
            Empty::new("No session yet").hint("How much of your plans is left, and which conversation costs what, shows here from the first one on.")
        } else {
            Empty::new("Choose your AI tools").hint("Then this panel says how much of their plans is left, and which conversation costs what.").button("Choose them")
        };
        let out = shell.show(ui, theme, |p| p.empty(e.icon(Icon::Sparkle)));
        return (out.body.then_some(Pick::SetUp), out.closed);
    }
    let tools: Vec<&ToolStats> = [(claude, &s.claude), (codex, &s.codex), (agy, &s.agy)].into_iter().filter(|t| t.0).map(|t| t.1).collect();
    let left = limits(s, state, cfg);
    let quota = s.agy_quota.as_deref().filter(|q| agy && !q.groups.is_empty() && s.agy_login != AgyLogin::Out);
    let claude_known = state.demo_limits.as_ref().or(s.limits.as_ref()).is_some_and(|l| l.five_hour.is_some() || l.seven_day.is_some());

    let of = |w: Window| tools.iter().filter_map(move |st| st.windows.get(&w)).flatten();
    let (line, warns) = answer(&left, &spent_in(state, Window::Today, &tools));
    let mut window = state.window;
    let who = eaters(s, &tools, window, state, agents);
    let shell = if warns { shell.answer(&line).answer_ink(theme.tone.warning.fg) } else { shell.answer(&line) };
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

        // ---- whether it lasts: a bar a limit, right under the sentence they are the reason for
        for l in &left {
            let m = Meter::new(&l.label, l.used).hours(l.hours);
            let m = l.elapsed().map_or(m, |e| m.elapsed(e));
            p.meter(match &l.resets {
                Some((_, t)) => m.resets(t),
                None => m.line("Starts with the next message"),
            });
        }
        if claude && !claude_known {
            p.meter(Meter::unknown("Claude", if s.statusline_seen { "Shows after Claude Code's next reply" } else { "Claude Code says how much is left in its status line, once that is set up" }));
            if !s.statusline_seen && p.buttons(&[(s_style::widgets::Kind::Secondary, "Set it up")]).is_some() {
                pick = Some(Pick::SetUp);
            }
        }
        if codex {
            p.meter(Meter::unknown("Codex", "Codex doesn't say how much is left"));
        }

        // ---- what it went on: the one thing here that one can stop
        p.section(Section::new("Where it went").note("at API prices").fixed().key("cost"), |p| {
            p.choice(&mut window, &[(Window::FiveHours, "5 hours"), (Window::Today, "Today"), (Window::Week, "7 days")]);
            p.space(6.0);
            let total = spent_in(state, state.window, &tools);
            if total.tokens == 0 {
                p.text(match state.window {
                    Window::FiveHours => "Nothing used in the last 5 hours.",
                    Window::Today => "Nothing used today.",
                    Window::Week => "Nothing used in the last 7 days.",
                });
                return;
            }
            sum(p, s, state.window, &total);
            p.space(4.0);
            for e in who.iter().take(EATERS) {
                eater(p, theme, s, state, e, &total, &mut pick);
            }
            rest(p, theme, &who, &total, |p, e| eater(p, theme, s, state, e, &total, &mut pick));
        });

        // ---- what is looked at now and then, folded
        let mut models = if state.demo.is_some() { model_lines(state.demo_spent.iter().flat_map(|x| &x.totals)) } else { model_lines(of(state.window)) };
        let price = |l: &ModelLine| l.t.cost.map(|c| c.total());
        models.sort_by(|a, b| price(b).unwrap_or(-1.0).total_cmp(&price(a).unwrap_or(-1.0)));
        let told = |l: &ModelLine| price(l).map_or("no price yet".to_owned(), |x| l.spend.mark(x));
        if let Some(first) = models.first() {
            let closed = if models.len() > 1 { format!("mostly {}", first.name) } else { first.name.clone() };
            p.section(Section::new("By model").key("models").closed().closed_note(&closed), |p| {
                p.few("models", "models", models.len(), 5, |p, i| model(p, theme, &models[i], &told(&models[i])));
            });
        }
        p.section(Section::new("By day").key("days").closed().closed_note("the last months"), |p| {
            p.ui(|ui| calendar(ui, theme, s, cfg.heat_metric));
            p.text(match cfg.heat_metric {
                HeatMetric::Output => "Tokens written a day, in the colour of the day's busiest model.",
                HeatMetric::Total => "All tokens a day, in the colour of the day's busiest model.",
            });
        });
    });
    state.window = window;
    (pick, out.closed)
}

/// What a window's tokens would cost, with what that means.
fn sum(p: &mut panel::Body, s: &Snapshot, w: Window, spend: &Spend) {
    // Never a sum that leaves tokens out in silence.
    let missing = (spend.unpriced > 0).then(|| match &spend.no_price[..] {
        [one] => format!("Without {one}: no price yet for its {} tokens", tokens(spend.unpriced)),
        more => format!("Without {} models: no price yet for their {} tokens", more.len(), tokens(spend.unpriced)),
    });
    let (days, usual) = days(s);
    let of_usual = usual.filter(|_| w == Window::Today).zip(days.last()).map(|(u, d)| match d / u {
        r if r < 0.7 => "Less than on a usual day",
        r if r <= 1.4 => "About a usual day",
        r if r < 2.5 => "More than on a usual day",
        _ => "Far more than on a usual day",
    });
    let meaning = missing.or(of_usual.map(String::from)).unwrap_or_else(|| "Your plan bills differently".into());
    let sum = spend.usd.map(|x| spend.mark(x));
    let f = match &sum {
        Some(x) => Figure::new(x, "").meaning(&meaning).days(&days).days_are("tokens, 14 days"),
        None => Figure::unknown("No price yet", &meaning),
    };
    p.figure(if let Some(u) = usual { f.usual(u) } else { f }).on_hover_text(std::iter::once(format!("What these {} tokens would cost at the providers' pay-as-you-go prices. Your plan bills differently. The bars are the tokens of the last 14 days, the line a usual day.", tokens(spend.tokens))).chain(spend.notes()).collect::<Vec<_>>().join("\n\n"));
}

/// A conversation: its agent's tile, what it is about and what it cost; under it, once opened, what it is. The tile is
/// dimmed when it runs in no pane.
fn eater(p: &mut panel::Body, theme: &Theme, s: &Snapshot, state: &UsageUi, e: &Eater, total: &Spend, pick: &mut Option<Pick>) {
    let cost = e.spend.short().filter(|_| e.spend.usd.is_some()).unwrap_or_else(|| "no price yet".into());
    let go = [Action::new(Icon::ArrowRight, "Go to its pane")];
    let row = Row::new(&e.name).icon(Icon::Sparkle).icon_ink(Color32::TRANSPARENT).value(&cost).actions(if e.pane.is_some() { &go } else { &[] });
    let row = match (e.spend.usd, total.usd) {
        (Some(x), Some(all)) => row.share((x / all.max(1e-9)) as f32),
        _ => row.value_ink(theme.ink.secondary),
    };
    let data = state.demo.as_ref().unwrap_or(&s.agents);
    let out = p.fold_row(&format!("{} {}", e.spent.tool, e.spent.id), row, |p| {
        let known = e.pane.and_then(|a| entry(data, a)).map(|d| agent_facts(d, s.now));
        for (what, value) in known.unwrap_or_else(|| {
            let mut models: Vec<String> = e.spent.totals.iter().map(|t| model_name(&t.model)).collect();
            models.dedup();
            let folder = Some(e.spent.folder.clone()).filter(|f| !f.is_empty()).map(|f| ("Folder", f));
            [("Model", models.join(", ")), ("Used", format!("{} tokens", tokens(e.spent.tokens()))), ("Last reply", words::ago(s.now - e.spent.last_ts))].into_iter().chain(folder).collect()
        }) {
            // (The row says the cost.)
            if what != "Cost" {
                p.fact(what, &value);
            }
        }
    });
    if let (Some(0), Some(a)) = (out.action, e.pane) {
        *pick = Some(Pick::Go(a.window, a.pane));
    }
    let r = out.response.rect;
    let c = pos2(r.min.x - panel::INSET + panel::AXIS + 7.0, r.min.y + panel::ROW_H / 2.0);
    let hue = e.pane.map_or(theme.ink.secondary, |a| crate::theme::agent_hue(theme, a.hue.unwrap_or(a.pane as usize)));
    tile(&out.response.ctx.layer_painter(out.response.layer_id).with_clip_rect(out.response.interact_rect), theme.bar, e.spent.tool, hue, e.pane.is_none(), c, 18.0);
}

/// What the conversations not shown used, as one row that opens to the next of them.
fn rest(p: &mut panel::Body, theme: &Theme, who: &[Eater], total: &Spend, mut add: impl FnMut(&mut panel::Body, &Eater)) {
    let shown = &who[..who.len().min(EATERS)];
    let of = |f: fn(&Spend) -> u64| f(total).saturating_sub(shown.iter().map(|e| f(&e.spend)).sum());
    let usd = total.usd.map(|x| (x - shown.iter().filter_map(|e| e.spend.usd).sum::<f64>()).max(0.0)).filter(|x| *x >= 0.005);
    let left = Spend { usd, tokens: of(|s| s.tokens), unpriced: of(|s| s.unpriced), ..total.clone() };
    let Some(value) = left.short() else { return };
    let row = Row::new("Everything else").value(&value).quiet(true);
    if who.len() > EATERS {
        p.fold_row("rest", row, |p| who[EATERS..].iter().take(8).for_each(|e| add(p, e)));
    } else {
        p.row(row.value_ink(theme.ink.secondary));
    }
}

/// A model: what it cost, and once opened its tokens.
fn model(p: &mut panel::Body, theme: &Theme, l: &ModelLine, value: &str) {
    let row = Row::new(&l.name).dot(model_color(l.ids[0], theme)).value(value);
    p.fold_row(&l.name, if l.t.cost.is_none() { row.value_ink(theme.ink.secondary) } else { row }, |p| {
        let c = l.t.cost;
        for (what, n, x) in [("Written", l.t.output, c.map(|c| c.output)), ("Read", l.t.input, c.map(|c| c.input)), ("Read again from the cache", l.t.cache_read, c.map(|c| c.cache_read)), ("Kept in the cache", l.t.cache_write, c.map(|c| c.cache_write))] {
            p.fact(what, &x.map_or(tokens(n), |x| format!("{}  \u{b7}  {}", tokens(n), l.spend.mark(x))));
        }
        p.fact("Replies", &l.t.requests.to_string());
    });
}

/// An agent's tile: its colour, worn whole so that it is told from the others across the desk, with its tool's glyph in dark
/// ink; dimmed towards `ground`, the glyph in the colour, while it is `quiet`. The glyphs are pixel art, drawn at whole pixels.
pub fn tile(p: &Painter, ground: Color32, tool: &str, hue: Color32, quiet: bool, c: Pos2, d: f32) {
    let (fill, ink) = if quiet { (lerp_color(ground, hue, 0.28), hue) } else { (hue, Color32::from_rgb(0x10, 0x12, 0x18)) };
    p.rect_filled(Rect::from_center_size(c, vec2(d, d)), if d < 22.0 { 5.0 } else { 6.0 }, fill);
    let r = if d < 19.0 { 3.0 } else { 4.0 };
    tool_glyph(tool, p, c, if tool == "codex" { r + 1.5 } else { r }, ink, 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(model: &str, tokens: u64, dollars: Option<f64>, stand_in: Option<&str>) -> ModelTotal {
        ModelTotal { model: model.into(), input: tokens, requests: 1, cost: dollars.map(|input| crate::pricing::Cost { input, ..Default::default() }), stand_in: stand_in.map(String::from), ..Default::default() }
    }

    #[test]
    fn the_panels_first_line_says_whether_the_plans_last() {
        let now = 1_766_500_000;
        let left = |who: &str, hours: f32, pct: f32, resets_in: f32| Left::new(who, hours, Limit { pct, resets_at: Some(now + (resets_in * 3600.0) as i64) }, now);
        let spend = Spend { usd: Some(3.4), ..Default::default() };
        // 78 % gone with 3 of 5 hours: 22 % more lasts 51 minutes of the 2 hours left.
        let (line, warns) = answer(&[left("Claude", 5.0, 78.0, 2.0), left("Claude", 168.0, 41.0, 74.0)], &spend);
        assert!(line.starts_with("Claude runs out at ") && warns, "{line}");
        assert_eq!(answer(&[left("Claude", 5.0, 30.0, 2.0), left("Claude", 168.0, 41.0, 74.0)], &spend), ("Claude lasts until it resets".into(), false));
        assert_eq!(answer(&[left("Claude", 5.0, 30.0, 2.0), left("Gemini", 168.0, 41.0, 74.0)], &spend).0, "Your plans last until they reset");
        let (line, warns) = answer(&[left("Claude", 5.0, 100.0, 2.0)], &spend);
        assert!(line.starts_with("Claude is used up until ") && warns, "{line}");
        // Too early to judge a pace: what is left, or that there is plenty.
        assert_eq!(answer(&[left("Claude", 5.0, 4.0, 4.9)], &spend).0, "Plenty of Claude left");
        assert!(answer(&[left("Claude", 5.0, 30.0, 4.9)], &spend).0.starts_with("70 % of Claude left until "));
        // No limit known: what it cost, and no token left out in silence.
        assert_eq!(answer(&[], &spend).0, "$3.40 today");
        assert_eq!(answer(&[], &Spend { usd: Some(3.4), unpriced: 9, ..Default::default() }).0, "Over $3.40 today");
        assert_eq!((answer(&[], &Spend { unpriced: 9, ..Default::default() }).0, answer(&[], &Spend::default()).0), ("9 tokens today".into(), "Nothing used today".into()));
    }

    /// The foot and the panel speak of the same limit, and count what is left of it.
    #[test]
    fn the_limit_that_presses_most_is_the_one_told() {
        let now = 1_766_500_000;
        let left = |hours: f32, pct: f32, resets_in: f32| Left::new("Claude", hours, Limit { pct, resets_at: Some(now + (resets_in * 3600.0) as i64) }, now);
        let told = |l: &[Left]| pressing(l).map(|l| (l.label.clone(), l.left()));
        assert_eq!(told(&[left(5.0, 71.0, 1.7), left(168.0, 38.0, 83.0)]), Some(("Claude, 5 hours".into(), "29 % left".into())));
        assert_eq!(told(&[left(5.0, 20.0, 1.7), left(168.0, 97.0, 83.0)]), Some(("Claude, this week".into(), "3 % left".into())));
        assert_eq!(told(&[left(5.0, 0.0, 5.0), left(168.0, 0.0, 168.0)]).map(|t| t.0), Some("Claude, 5 hours".into()), "the nearer one of two alike");
        assert!(told(&[]).is_none());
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
        assert_eq!(told(&[]), ("$0.00".into(), None, "Nothing used".into(), 0));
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
        let facts = |live: Option<Live>| agent_facts(&PaneAgent { tool: "claude", folder: Some("s-term".into()), conv: None, live }, NOW).into_iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>();
        let full = live(Some(200_000), vec![used("claude-opus-5-6", 2_900_000, Some(4.12), None)], &["/p/src/a.rs", "/p/b.rs", "/p/c.rs", "/p/d.rs"]);
        assert_eq!(facts(Some(full)), ["Model: Opus 5.6", "Context: 62 % of 200k", "Cost: $4.12", "Used: 2.9M tokens in 12 replies", "Edited: a.rs, b.rs, c.rs +1", "Last reply: 2 min ago", "Folder: s-term"]);
        assert_eq!(facts(Some(live(None, vec![], &["/p/b.rs"]))), ["Model: Opus 5.6", "Context: 124k tokens", "Edited: b.rs", "Last reply: 2 min ago", "Folder: s-term"]);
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
}
