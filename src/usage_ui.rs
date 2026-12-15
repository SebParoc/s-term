//! Drawing for the AI usage tab and the status-bar meter.

use std::collections::HashMap;
use std::f32::consts::PI;

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Mesh, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke};

use crate::theme::{c32, lerp_color, Theme};
use s_style::tokens::{radius, space, text_size};
use s_style::widgets::{chevron, section, text_toggle, thin_bar};
use crate::config::{Config, HeatMetric};
use crate::status::State;
use crate::usage::{civil, weekday, DayStat, Limit, Live, ModelTotal, PaneAgent, Snapshot, ToolStats, Window};

const CLICK: Sense = Sense { click: true, drag: false, focusable: false };

pub const CLAUDE_ORANGE: Color32 = Color32::from_rgb(0xd9, 0x77, 0x57);
const GEMINI_BLUE: Color32 = Color32::from_rgb(0x42, 0x85, 0xf4);
const GEMINI_PURPLE: Color32 = Color32::from_rgb(0x9b, 0x72, 0xcb);
const GEMINI_PINK: Color32 = Color32::from_rgb(0xd9, 0x65, 0x70);
pub const CODEX_TEAL: Color32 = Color32::from_rgb(0x3e, 0xc6, 0xa8);

pub struct UsageUi {
    window: Window,
    /// Heatmap filter: None = all models.
    heat_model: Option<String>,
    /// Screenshot mode's sample agents, shown instead of what the snapshot found.
    pub demo: Option<HashMap<u32, PaneAgent>>,
}

impl Default for UsageUi {
    fn default() -> Self {
        Self { window: Window::Today, heat_model: None, demo: None }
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
    /// The menu its question shows on screen while it waits, which the Now list answers with buttons. This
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

    section(ui, theme, "ACTIVITY", |ui| {
        for (m, label) in [(HeatMetric::Total, "all"), (HeatMetric::Output, "output")] {
            if text_toggle(ui, theme, label, None, *metric == m, Id::new(("s-term-heat-metric", label))).clicked() {
                *metric = m;
            }
        }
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
    match x {
        x if x > 0.0 && x < 0.005 => "<$0.01".into(),
        x if x < 1000.0 => format!("${x:.2}"),
        x if x < 1e6 => {
            let n = x.round() as u64;
            format!("${},{:03}", n / 1000, n % 1000)
        }
        x => format!("${:.2}M", x / 1e6),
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
        CODEX_TEAL
    } else if l.contains("gemini") {
        let h = l.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
        [GEMINI_BLUE, GEMINI_PURPLE, c32(theme.palette[6]), GEMINI_PINK][(h % 4) as usize]
    } else {
        c32(theme.palette[4])
    }
}

fn level_color(pct: f32, theme: &Theme) -> Color32 {
    if pct >= 90.0 {
        c32(theme.palette[1])
    } else if pct >= 75.0 {
        c32(theme.palette[3])
    } else {
        c32(theme.palette[2])
    }
}

fn context_color(pct: f32, theme: &Theme) -> Color32 {
    if pct >= 75.0 {
        c32(theme.palette[1])
    } else if pct >= 50.0 {
        c32(theme.palette[3])
    } else {
        theme.accent2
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
        "codex" => codex_glyph(p, c, r, lerp_color(tint, CODEX_TEAL, vivid)),
        "agy" => agy_logo(p, c, r, tint, vivid),
        _ => return false,
    }
    true
}

/// The Antigravity "A", about 2.6r × 2.2r.
pub fn antigravity_icon(p: &Painter, c: Pos2, r: f32) {
    agy_logo(p, c, r, Color32::TRANSPARENT, 1.0);
}

fn agy_logo(p: &Painter, c: Pos2, r: f32, tint: Color32, vivid: f32) {
    let px = AGY_LOGO.iter().map(|&(x, y, [r, g, b])| (x as usize, y as usize, lerp_color(tint, Color32::from_rgb(r, g, b), vivid)));
    pixel_art(p, c, r * 2.2, (12, 10), px);
}

/// A rounded terminal window with a `>_` prompt.
pub fn codex_icon(p: &Painter, c: Pos2, r: f32) {
    codex_glyph(p, c, r, CODEX_TEAL);
}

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

/// The Now list's groups, in the order they're shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    /// Waiting for the user: a permission, an answer, a sign-in.
    NeedsYou,
    Working,
    /// Finished or failed: its result is there to look at.
    Done,
    Idle,
}

impl Group {
    fn name(self) -> &'static str {
        match self {
            Group::NeedsYou => "Needs you",
            Group::Working => "Working",
            Group::Done => "Done",
            Group::Idle => "Idle",
        }
    }
}

/// The snapshot's entry for an agent, unless another tool has taken its process group's place.
fn entry<'d>(data: &'d HashMap<u32, PaneAgent>, a: &AgentPane) -> Option<&'d PaneAgent> {
    data.get(&a.pgid).filter(|d| d.tool == a.tool)
}

/// What the Now list shows an agent doing: what it reports (OSC 7501), else S-term's guess. Claude Code's
/// title starts with a Braille spinner while it works and with `✳` while it waits; the others replied in
/// the last two minutes.
fn shown_state(a: &AgentPane, live: Option<&Live>, now: i64) -> State {
    if let Some(s) = a.state {
        return s;
    }
    let working = match a.title.chars().next() {
        Some(c) if ('\u{2800}'..='\u{28FF}').contains(&c) => true,
        Some('✳') => false,
        _ => live.is_some_and(|l| now - l.last_ts < 120),
    };
    if working {
        State::Working
    } else {
        State::Idle
    }
}

/// When an idle agent was last active: its idle report, or its last reply, whichever is newer.
fn last_active(a: &AgentPane, live: Option<&Live>) -> Option<i64> {
    a.since.max(live.map(|l| l.last_ts))
}

/// The agents by group, empty groups left out, each group in the order it is read: those that wait, the
/// longest waiting first (the order Ctrl+Shift+J goes in); those working, the longest first; those that
/// finished or failed, the ones the user hasn't looked at first (failures first among them), then the
/// newest; idle ones, the most recently active first. An agent with no time goes last in its group, and
/// ties keep the list's order (this window first, then by tab).
pub fn now_groups<'a>(agents: impl IntoIterator<Item = &'a AgentPane>, data: &HashMap<u32, PaneAgent>, now: i64) -> Vec<(Group, Vec<(&'a AgentPane, State)>)> {
    use std::cmp::Reverse;
    let mut groups: Vec<(Group, Vec<(&AgentPane, State)>)> = [Group::NeedsYou, Group::Working, Group::Done, Group::Idle].into_iter().map(|g| (g, Vec::new())).collect();
    for a in agents {
        let st = shown_state(a, entry(data, a).and_then(|d| d.live.as_ref()), now);
        // A failure the user hasn't seen needs them too (it stopped, maybe half way): it goes with the
        // waiting ones, after them. Once seen, it is one of the finished.
        let g = match st {
            State::Blocked => 0,
            State::Error if a.unseen => 0,
            State::Working => 1,
            State::Done | State::Error => 2,
            State::Idle => 3,
        };
        groups[g].1.push((a, st));
    }
    for (g, rows) in &mut groups {
        match g {
            Group::NeedsYou => rows.sort_by_key(|(a, st)| (*st != State::Blocked, a.since.unwrap_or(i64::MAX))),
            Group::Working => rows.sort_by_key(|(a, _)| a.since.unwrap_or(i64::MAX)),
            Group::Done => rows.sort_by_key(|(a, st)| (!a.unseen, !(a.unseen && *st == State::Error), Reverse(a.since.unwrap_or(i64::MIN)))),
            Group::Idle => rows.sort_by_key(|(a, _)| Reverse(last_active(a, entry(data, a).and_then(|d| d.live.as_ref())).unwrap_or(i64::MIN))),
        }
    }
    groups.retain(|(_, rows)| !rows.is_empty());
    groups
}

/// What an agent's row says it is doing, and in which colour: the question it asks, in amber; what it
/// says it does; what it finished, in green until the user has looked; what failed, in red.
fn said(a: &AgentPane, st: State, theme: &Theme) -> (String, Color32) {
    use crate::status::Wait;
    let msg = a.msg.clone().filter(|m| !m.trim().is_empty());
    let or = |s: &str| msg.clone().unwrap_or_else(|| s.to_string());
    match st {
        State::Blocked => {
            let ask = match a.wait {
                Some(Wait::Permission) => "Asks for permission",
                Some(Wait::Question) => "Asks you a question",
                Some(Wait::Auth) => "Asks you to sign in",
                None => "Waits for you",
            };
            (or(ask), theme.tone.warning.fg)
        }
        // Under "Working", "Working" says nothing: only what the program says it does.
        State::Working => (msg.clone().unwrap_or_default(), theme.ink.secondary),
        State::Done => (or("Finished"), if a.unseen { theme.tone.good.fg } else { theme.ink.secondary }),
        State::Error => (or("Failed"), theme.tone.bad.fg),
        State::Idle => (or("Idle"), theme.ink.tertiary),
    }
}

/// How long an agent has been in its state: `4m` while it waits or works, `6m ago` once it finished,
/// failed or went idle (an idle one that never reported: since its last reply).
fn elapsed(a: &AgentPane, st: State, live: Option<&Live>, now: i64) -> Option<String> {
    match st {
        State::Blocked | State::Working => a.since.map(|t| duration(now - t)),
        State::Done | State::Error => a.since.map(|t| ago(now, t)),
        State::Idle => last_active(a, live).map(|t| ago(now, t)),
    }
}

/// What an agent's conversation has cost so far ("$0.31", or its tokens when no price is known), from the snapshot.
/// Screenshot mode's sample conversations (`UsageUi::demo`) stand in for the snapshot's.
pub fn cost_of(snap: Option<&Snapshot>, ui: &UsageUi, a: &AgentPane) -> Option<String> {
    let data = ui.demo.as_ref().or(snap.map(|s| &s.agents))?;
    entry(data, a).and_then(|d| d.live.as_ref()).and_then(spent).map(|(c, _)| c)
}

/// What an agent's conversation has cost so far at API list prices, or its tokens when none of its
/// models has a known price (then false).
fn spent(l: &Live) -> Option<(String, bool)> {
    let cost = l.totals.iter().filter_map(|m| m.cost.map(|c| c.total())).reduce(|a, b| a + b);
    let toks: u64 = l.totals.iter().map(|m| m.total()).sum();
    match cost {
        Some(c) => Some((usd(c), true)),
        None if toks > 0 => Some((format!("{} tokens", tokens(toks)), false)),
        None => None,
    }
}

/// One line of text, cut with `…` to `width`.
fn line(ui: &egui::Ui, text: String, font: FontId, color: Color32, width: f32, rows: usize) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text, font, color, width.max(10.0));
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = false;
    job.wrap.overflow_character = Some('…');
    ui.fonts(|f| f.layout_job(job))
}


/// What an agent's pane is about: its title (the agents name the pane after the conversation),
/// else the conversation's title, its folder, or its tab.
fn agent_label(a: &AgentPane, d: Option<&PaneAgent>) -> String {
    let generic = |t: &str| ["claude", "claude code", "codex", "agy", "antigravity"].contains(&t.to_lowercase().as_str());
    crate::history::clean_title(&a.title)
        .filter(|t| !generic(t))
        .or_else(|| d.and_then(|d| d.live.as_ref()).map(|l| l.label.clone()).filter(|l| !l.is_empty() && l != "conversation" && l != "session"))
        .or_else(|| d.and_then(|d| d.folder.clone()))
        .unwrap_or_else(|| format!("Tab {}", a.tab + 1))
}

/// A group of the Now list: its name and how many, folding its rows. Returns the agent clicked.
#[allow(clippy::too_many_arguments)]
fn agent_group<'a>(ui: &mut egui::Ui, theme: &Theme, g: Group, rows: &[(&'a AgentPane, State)], data: &HashMap<u32, PaneAgent>, now: i64, focused: Option<u64>, animate: bool) -> Option<Pick<'a>> {
    let id = Id::new(("s-term-now", g.name()));
    let mut fold = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), CLICK);
    if resp.clicked() {
        fold.toggle(ui);
    }
    let open = fold.openness(ui.ctx());
    let hover = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
    let p = ui.painter();
    if hover > 0.0 {
        p.rect_filled(r, radius::S, theme.header.gamma_multiply(0.6 * hover));
    }
    let y = r.center().y;
    // Only the group that wants the user has a colour: the others are told apart by their rows' marks.
    let col = if g == Group::NeedsYou { theme.tone.warning.fg } else { theme.ink.secondary };
    let nr = p.text(pos2(r.min.x + 6.0, y), Align2::LEFT_CENTER, g.name(), FontId::proportional(text_size::CAPTION), col);
    p.text(pos2(nr.max.x + 6.0, y), Align2::LEFT_CENTER, rows.len().to_string(), FontId::proportional(text_size::CAPTION), theme.ink.tertiary);
    chevron(p, pos2(r.max.x - 9.0, y), open, lerp_color(theme.ink.tertiary, theme.ink.primary, hover));
    resp.on_hover_text(if fold.is_open() { "Hide these agents" } else { "Show these agents" });
    let mut go = None;
    fold.show_body_unindented(ui, |ui| {
        for (a, st) in rows {
            if agent_row(ui, theme, a, *st, entry(data, a), now, a.window.is_none() && focused == Some(a.pane), animate).clicked() {
                go = Some(Pick::Go(a));
            }
            if let Some(k) = a.menu.as_ref().filter(|_| *st == State::Blocked).and_then(|m| answers(ui, theme, a.pane, m)) {
                go = Some(Pick::Answer(a, k));
            }
        }
    });
    ui.add_space(space::S);
    go
}

/// One agent, readable without a tooltip: what its pane is about and what its conversation has cost;
/// what it asks, says or finished, and for how long; where it is, its context and its model. Its tool's
/// icon carries the state's mark as the tab does: a turning arc while it works, a dot in amber while it
/// waits, in red when it failed, in green when it finished and the user hasn't looked yet. Idle agents
/// take two lines (the group says what they do).
/// The answers its question offers, as buttons under its row, in the menu's order: the first (allow) is the
/// primary one. Returns the option clicked.
fn answers(ui: &mut egui::Ui, theme: &Theme, pane: u64, menu: &crate::ctl::Menu) -> Option<usize> {
    use s_style::widgets::{button, Kind};
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.add_space(36.0);
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (i, o) in menu.options.iter().enumerate() {
            let kind = if i == 0 { Kind::Primary } else { Kind::Secondary };
            let r = ui.push_id((pane, i), |ui| button(ui, theme, kind, None, &crate::ctl::answer_label(o), true)).inner;
            if r.on_hover_text(o).clicked() {
                picked = Some(i);
            }
        }
    });
    ui.add_space(space::S);
    picked
}

/// "edited panes.rs +3": the name of the file it changed last, and how many others.
fn edited(paths: &[String]) -> String {
    let last = paths.first().map(|p| std::path::Path::new(p).file_name().map_or_else(|| p.clone(), |n| n.to_string_lossy().into_owned())).unwrap_or_default();
    match paths.len() {
        0 | 1 => format!("edited {last}"),
        n => format!("edited {last} +{}", n - 1),
    }
}

#[allow(clippy::too_many_arguments)]
fn agent_row(ui: &mut egui::Ui, theme: &Theme, a: &AgentPane, st: State, d: Option<&PaneAgent>, now: i64, focused: bool, animate: bool) -> egui::Response {
    let live = d.and_then(|d| d.live.as_ref());
    let w = ui.available_width();
    // The text column, and the gap before a right-aligned figure.
    let (tx, gap) = (36.0, 10.0);
    let label = agent_label(a, d);
    // A price in full ink; a token count, which isn't one, in the secondary.
    let cost = live.and_then(spent).map(|(c, priced)| line(ui, c, FontId::proportional(text_size::SMALL), if priced { theme.ink.primary } else { theme.ink.secondary }, w, 1));
    let title = line(ui, label.clone(), FontId::proportional(text_size::BODY), theme.ink.primary, w - tx - cost.as_ref().map_or(0.0, |c| c.size().x + gap) - 4.0, 1);
    let when = elapsed(a, st, live, now).map(|t| line(ui, t, FontId::proportional(text_size::CAPTION), theme.ink.secondary, w, 1));
    let when_w = when.as_ref().map_or(0.0, |t| t.size().x + gap);
    let idle = st == State::Idle;
    let (text, text_col) = said(a, st, theme);
    // What the user has to read (a question, a failure, news) can take two lines.
    let rows = if matches!(st, State::Blocked | State::Error) || (st == State::Done && a.unseen) { 2 } else { 1 };
    let said_g = (!idle && !text.is_empty()).then(|| line(ui, text.clone(), FontId::proportional(text_size::SMALL), text_col, w - tx - when_w - 4.0, rows));
    // Where it is, its context and model: the least needed last, as that is what a narrow panel cuts.
    let place = match a.window {
        _ if focused => "this pane".to_string(),
        Some(_) => format!("other window · tab {}", a.tab + 1),
        None => format!("tab {}", a.tab + 1),
    };
    let mut segs = vec![(place, theme.ink.secondary)];
    // What it changed, before its context and model (a narrow panel cuts those first); but a nearly full
    // context comes before it.
    let files = live.filter(|l| !l.changed.is_empty()).map(|l| (edited(&l.changed), theme.ink.secondary));
    let context = live.and_then(|l| match pct_of(l) {
        Some(v) => Some((format!("{v:.0}% context"), v >= 80.0)),
        None => (l.context_tokens > 0).then(|| (format!("{} context", tokens(l.context_tokens)), false)),
    });
    let full = context.as_ref().is_some_and(|(_, full)| *full);
    if !full {
        segs.extend(files.clone());
    }
    match (context, live, d) {
        // Nearly full: it will compact or stop soon. Brighter, not a colour (amber means it waits).
        (Some((c, full)), ..) => segs.push((c, if full { theme.ink.primary } else { theme.ink.secondary })),
        (None, None, Some(_)) => segs.push(("no reply yet".into(), theme.ink.secondary)),
        (None, None, None) => segs.push(("reading…".into(), theme.ink.secondary)),
        _ => {}
    }
    if full {
        segs.extend(files);
    }
    if let Some(m) = live.map(|l| model_name(&l.model)).filter(|m| !m.is_empty()) {
        segs.push((m, theme.ink.secondary));
    }
    // As many whole parts as fit, the least needed going first; the place alone is cut with `…`.
    let max = (w - tx - if idle { when_w } else { 0.0 } - 4.0).max(10.0);
    let job = |k: usize, wrap: f32| {
        let mut job = egui::text::LayoutJob::default();
        let fmt = |c: Color32| egui::TextFormat::simple(FontId::proportional(text_size::CAPTION), c);
        for (i, (t, c)) in segs.iter().take(k).enumerate() {
            if i > 0 {
                job.append("  ·  ", 0.0, fmt(theme.ink.tertiary));
            }
            job.append(t, 0.0, fmt(*c));
        }
        job.wrap = egui::text::TextWrapping { max_width: wrap, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        job
    };
    let meta = (2..=segs.len()).rev().map(|k| ui.fonts(|f| f.layout_job(job(k, f32::INFINITY)))).find(|g| g.size().x <= max).unwrap_or_else(|| ui.fonts(|f| f.layout_job(job(1, max))));

    let (pad, lead) = (7.0, 2.0);
    let said_h = said_g.as_ref().map_or(0.0, |g| g.size().y + lead);
    let h = pad + title.size().y + lead + said_h + meta.size().y + pad;
    let (r, resp) = ui.allocate_exact_size(vec2(w, h), CLICK);
    let hover = ui.ctx().animate_bool_with_time(Id::new(("s-term-now-agent", a.window, a.pane)), resp.hovered(), 0.1);
    let p = ui.painter();
    let bg = (if focused { 0.5_f32 } else { 0.0 }).max(0.7 * hover);
    if bg > 0.0 {
        p.rect_filled(r, radius::M, theme.header.gamma_multiply(bg));
    }
    let x = r.min.x + tx;
    let mut y = r.min.y + pad;
    // The tool's icon, beside the first line, with its state's mark.
    let c = pos2(r.min.x + 17.0, y + title.size().y / 2.0);
    tool_glyph(a.tool, p, c, 4.6, theme.ink.tertiary, if idle { 0.0 } else { 1.0 });
    match st {
        State::Working => {
            let spin = if animate { ui.input(|i| i.time) as f32 * 4.0 } else { 0.0 };
            p.circle_stroke(c, 10.5, Stroke::new(1.5_f32, theme.ink.tertiary.gamma_multiply(0.35)));
            let arc: Vec<Pos2> = (0..=10).map(|k| c + egui::Vec2::angled(spin + k as f32 * 0.17) * 10.5).collect();
            p.add(Shape::line(arc, Stroke::new(1.5_f32, theme.accent)));
            if animate {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(66));
            }
        }
        State::Blocked | State::Error | State::Done if st != State::Done || a.unseen => {
            let col = match st {
                State::Blocked => theme.tone.warning.fill,
                State::Error => theme.tone.bad.fill,
                _ => theme.tone.good.fill,
            };
            let at = pos2(c.x + 8.0, c.y - 6.0);
            p.circle_filled(at, 4.2, theme.bar);
            p.circle_filled(at, 3.2, col);
        }
        _ => {}
    }
    if let Some(cg) = cost {
        let cw = cg.size().x;
        p.galley(pos2(r.max.x - 4.0 - cw, y + (title.size().y - cg.size().y) / 2.0), cg, theme.ink.primary);
    }
    let th = title.size().y;
    p.galley(pos2(x, y), title, theme.ink.primary);
    y += th + lead;
    if let Some(g) = said_g {
        let gh = g.size().y;
        let first = g.rows.first().map_or(gh, |r| r.rect.height());
        if let Some(t) = when.clone() {
            p.galley(pos2(r.max.x - 4.0 - t.size().x, y + (first - t.size().y) / 2.0), t, theme.ink.secondary);
        }
        p.galley(pos2(x, y), g, text_col);
        y += gh + lead;
    } else if let Some(t) = when.clone() {
        p.galley(pos2(r.max.x - 4.0 - t.size().x, y + (meta.size().y - t.size().y) / 2.0), t, theme.ink.secondary);
    }
    p.galley(pos2(x, y), meta, theme.ink.secondary);

    // The tooltip has what doesn't fit: the whole question, the folder, the tokens.
    let mut tip = vec![label];
    if !idle {
        tip.push(text);
    }
    if let Some(f) = d.and_then(|d| d.folder.as_deref()) {
        tip.push(format!("In {f}{}", if a.window.is_some() { ", in another S-term window" } else { "" }));
    }
    if let Some(l) = live {
        tip.push(format!("{} tokens in this conversation, {} replies; last reply {}", tokens(l.totals.iter().map(|m| m.total()).sum()), l.requests, ago(now, l.last_ts)));
    }
    tip.push(if focused { "This is the focused pane".into() } else { "Click to go to this pane".into() });
    resp.on_hover_text(tip.join("\n"))
}

/// A tool with no agent in S-term's panes: its icon and when it was last used.
fn idle_row(ui: &mut egui::Ui, theme: &Theme, icon: fn(&Painter, Pos2, f32), name: &str, last: Option<i64>, now: i64) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let p = ui.painter();
    icon(p, pos2(r.min.x + 18.0, r.center().y), 5.0);
    // "Last active", not "idle": it may be running outside S-term.
    let when = match last {
        None => "no activity yet".to_string(),
        Some(t) if now - t < 10 => "active now".to_string(),
        Some(t) => format!("last active {}", ago(now, t)),
    };
    p.text(pos2(r.min.x + 44.0, r.center().y), Align2::LEFT_CENTER, format!("{name}  ·  {when}"), FontId::proportional(11.5), theme.muted);
}

fn limit_row(ui: &mut egui::Ui, theme: &Theme, label: &str, l: &Limit, now: i64) {
    let color = level_color(l.pct, theme);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let p = ui.painter();
    let y = r.min.y + 8.0;
    let g = p.layout_no_wrap(label.to_string(), FontId::proportional(11.5), theme.muted);
    let lw = g.size().x;
    p.galley(pos2(r.min.x, y - g.size().y / 2.0), g, theme.muted);
    p.text(pos2(r.min.x + lw + 8.0, y), Align2::LEFT_CENTER, format!("{:.0}%", l.pct), FontId::proportional(12.0), color);
    if let Some(t) = l.resets_at {
        p.text(pos2(r.max.x, y), Align2::RIGHT_CENTER, format!("resets in {}", duration(t - now)), FontId::proportional(10.5), theme.muted);
    }
    thin_bar(p, Rect::from_min_max(pos2(r.min.x, r.max.y - 6.0), pos2(r.max.x, r.max.y - 2.0)), l.pct / 100.0, color, theme);
}

/// A tool's icon and name over its plan-limit rows, and when they were read.
fn limits_head(ui: &mut egui::Ui, theme: &Theme, icon: fn(&Painter, Pos2, f32), name: &str, updated: Option<i64>, now: i64) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    let p = ui.painter();
    icon(p, pos2(r.min.x + 8.0, r.center().y), 4.6);
    p.text(pos2(r.min.x + 19.0, r.center().y), Align2::LEFT_CENTER, name, FontId::proportional(11.5), theme.text);
    if let Some(t) = updated {
        p.text(pos2(r.max.x, r.center().y), Align2::RIGHT_CENTER, format!("updated {}", ago(now, t)), FontId::proportional(10.0), theme.muted.gamma_multiply(0.8));
    }
}

/// One model in the Usage list: its tokens across tools and ids (Antigravity has an id per effort
/// level), under its display name.
struct ModelLine<'a> {
    name: String,
    ids: Vec<&'a str>,
    t: ModelTotal,
}

/// The models of `totals` merged by display name, busiest first.
fn model_lines<'a>(totals: impl Iterator<Item = &'a ModelTotal>) -> Vec<ModelLine<'a>> {
    let mut out: Vec<ModelLine> = Vec::new();
    for m in totals {
        let name = model_name(&m.model);
        let Some(l) = out.iter_mut().find(|l| l.name == name) else {
            out.push(ModelLine { name, ids: vec![&m.model], t: m.clone() });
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
    out.sort_by_key(|l| std::cmp::Reverse(l.t.total()));
    out
}

/// One bar split between the models by their share of the tokens.
fn share_bar(ui: &mut egui::Ui, theme: &Theme, lines: &[ModelLine]) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 3.0, theme.header);
    let total = lines.iter().map(|l| l.t.total()).sum::<u64>().max(1) as f32;
    // Each model gets at least a sliver, so none disappears; a 2px gap separates them.
    let shown: Vec<&ModelLine> = lines.iter().filter(|l| l.t.total() > 0).collect();
    let room = r.width() - 2.0 * shown.len().saturating_sub(1) as f32;
    let mut x = r.min.x;
    for (i, l) in shown.iter().enumerate() {
        let w = (room * l.t.total() as f32 / total).max(3.0).min(r.max.x - x);
        let (first, last) = (i == 0, i + 1 == shown.len());
        let rounding = egui::Rounding { nw: if first { 3.0 } else { 0.0 }, sw: if first { 3.0 } else { 0.0 }, ne: if last { 3.0 } else { 0.0 }, se: if last { 3.0 } else { 0.0 } };
        let w = if last { r.max.x - x } else { w };
        p.rect_filled(Rect::from_min_size(pos2(x, r.min.y), vec2(w, r.height())), rounding, model_color(l.ids[0], theme));
        x += w + 2.0;
    }
}

/// A model: dot, name, tokens and API cost. Hover for the breakdown.
fn model_row(ui: &mut egui::Ui, theme: &Theme, l: &ModelLine, priced: bool) {
    let m = &l.t;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let hover = ui.ctx().animate_bool_with_time(Id::new(("s-term-usage-model", &l.name)), resp.hovered(), 0.1);
    let p = ui.painter();
    if hover > 0.0 {
        p.rect_filled(r.expand2(vec2(6.0, 0.0)), 6.0, theme.header.gamma_multiply(0.5 * hover));
    }
    let y = r.center().y;
    // Fixed columns, so the numbers line up: tokens, then the cost at the right edge.
    let cost_w = if priced { 68.0 } else { 0.0 };
    p.circle_filled(pos2(r.min.x + 4.0, y), 3.0, model_color(l.ids[0], theme));
    p.with_clip_rect(Rect::from_min_max(r.min, pos2(r.max.x - cost_w - 52.0, r.max.y))).text(pos2(r.min.x + 14.0, y), Align2::LEFT_CENTER, &l.name, FontId::proportional(12.0), theme.text);
    p.text(pos2(r.max.x - cost_w, y), Align2::RIGHT_CENTER, tokens(m.total()), FontId::proportional(11.5), theme.muted);
    if let Some(c) = m.cost {
        p.text(pos2(r.max.x, y), Align2::RIGHT_CENTER, usd(c.total()), FontId::proportional(11.5), theme.text);
    } else if priced {
        p.text(pos2(r.max.x, y), Align2::RIGHT_CENTER, "–", FontId::proportional(11.5), theme.muted.gamma_multiply(0.6));
    }
    resp.on_hover_ui(|ui| {
        ui.label(RichText::new(&l.name).strong());
        ui.label(RichText::new(l.ids.join(", ")).size(11.0).color(theme.muted));
        egui::Grid::new("tt").num_columns(3).spacing(vec2(14.0, 4.0)).show(ui, |ui| {
            let c = m.cost.unwrap_or_default();
            for (k, v, cost) in [("input", m.input, c.input), ("cache write", m.cache_write, c.cache_write), ("cache read", m.cache_read, c.cache_read), ("output", m.output, c.output)] {
                ui.label(k);
                ui.label(RichText::new(tokens(v)));
                ui.label(RichText::new(if m.cost.is_some() { usd(cost) } else { String::new() }).color(theme.muted));
                ui.end_row();
            }
            ui.label("requests");
            ui.label(RichText::new(m.requests.to_string()));
            ui.end_row();
        });
        ui.add_space(2.0);
        let note = match m.cost {
            Some(c) => format!("{} at API list prices", usd(c.total())),
            None => "No API price known for this model".into(),
        };
        ui.label(RichText::new(note).size(11.0).color(theme.muted));
    });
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

/// Compact "5h · Today · 7d" picker with the sliding selection pill.
fn window_picker(ui: &mut egui::Ui, theme: &Theme, state: &mut UsageUi) {
    let opts = [(Window::Week, "7d"), (Window::Today, "Today"), (Window::FiveHours, "5h")];
    // Laid out right-to-left by the section header, so allocate the whole strip at once.
    let (rect, _) = ui.allocate_exact_size(vec2(132.0, 22.0), Sense::hover());
    let w = rect.width() / opts.len() as f32;
    let order = [2usize, 1, 0]; // show 5h · Today · 7d left to right
    let slot = |i: usize| Rect::from_min_size(pos2(rect.min.x + w * order[i] as f32, rect.min.y), vec2(w, rect.height()));
    if let Some(i) = opts.iter().position(|(win, _)| state.window == *win) {
        let shown = crate::glass::slide_within(ui.ctx(), Id::new("s-term-usage-win-pick"), slot(i), rect.min, true);
        crate::glass::pick(ui.painter(), shown, theme);
    }
    for (i, (win, label)) in opts.iter().enumerate() {
        let r = slot(i);
        let resp = ui.interact(r, Id::new(("s-term-usage-win", i)), CLICK);
        let on = ui.ctx().animate_bool_with_time(Id::new(("s-term-usage-win-on", i)), state.window == *win, 0.15);
        let col = lerp_color(lerp_color(theme.muted, theme.text, if resp.hovered() { 0.6 } else { 0.0 }), theme.pick_ink, on);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, *label, FontId::proportional(11.0), col);
        if resp.clicked() {
            state.window = *win;
        }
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

/// The AI tab: one flat page in four sections (now, plan limits, usage, activity). No cards.
/// `agents` are the AI CLIs in S-term's panes, this window's first, each window's in tab order;
/// `focused` is this window's focused pane. Returns the agent clicked, to go to its pane.
/// What the user did with an agent in the Now list.
pub enum Pick<'a> {
    /// Clicked its row: show its pane.
    Go(&'a AgentPane),
    /// Clicked one of its question's answers: this option of its menu.
    Answer(&'a AgentPane, usize),
}

pub fn tab<'a>(ui: &mut egui::Ui, theme: &Theme, snap: Option<&Snapshot>, state: &mut UsageUi, cfg: &mut Config, agents: &'a [AgentPane], focused: Option<u64>) -> Option<Pick<'a>> {
    let Some(s) = snap else {
        ui.label(RichText::new("Reading usage…").color(theme.muted));
        return None;
    };
    // A tool is there when its files are, or when it runs in a pane (before its first transcript, say).
    let running = |tool: &str| agents.iter().any(|a| a.tool == tool);
    let claude = (s.claude.installed || running("claude")) && cfg.show_claude;
    let agy = (s.agy.installed || running("agy")) && cfg.show_antigravity;
    let codex = (s.codex.installed || running("codex")) && cfg.show_codex;
    if !claude && !agy && !codex {
        ui.add_space(8.0);
        let msg = if cfg.show_claude || cfg.show_antigravity || cfg.show_codex {
            "No usage data found for the AI tools turned on in Settings → AI tools."
        } else {
            "No AI tools are turned on. Pick the ones you use in Settings → AI tools."
        };
        ui.label(RichText::new(msg).color(theme.muted));
        return None;
    }
    // (stats, name, icon, process name as `AgentPane::tool` has it)
    type Row<'a> = (&'a ToolStats, &'a str, fn(&Painter, Pos2, f32), &'a str);
    let tools: Vec<Row> = [
        (claude, &s.claude, "Claude Code", claude_icon as fn(&Painter, Pos2, f32), "claude"),
        (codex, &s.codex, "Codex", codex_icon as fn(&Painter, Pos2, f32), "codex"),
        (agy, &s.agy, "Antigravity", antigravity_icon as fn(&Painter, Pos2, f32), "agy"),
    ]
    .into_iter()
    .filter(|t| t.0)
    .map(|(_, st, n, i, k)| (st, n, i, k))
    .collect();

    // ---- now: the agents in S-term's panes (any tab, any window) by what they need, then the tools with none
    ui.add_space(-10.0);
    section(ui, theme, "NOW", |_| {});
    let data = state.demo.as_ref().unwrap_or(&s.agents);
    let mut go = None;
    let shown = agents.iter().filter(|a| tools.iter().any(|t| t.3 == a.tool));
    for (g, rows) in now_groups(shown, data, s.now) {
        go = agent_group(ui, theme, g, &rows, data, s.now, focused, cfg.animations).or(go);
    }
    for (st, name, icon, key) in &tools {
        if !running(key) {
            idle_row(ui, theme, *icon, name, st.last_active, s.now);
            ui.add_space(2.0);
        }
    }

    // ---- plan limits: Claude Code's from its status line, Antigravity's from `agy -p /usage`.
    // With both, each tool gets a heading row that says when its limits were read.
    let quota = s.agy_quota.as_deref().filter(|q| agy && !q.groups.is_empty());
    let claude_lim = s.limits.as_ref().filter(|l| l.five_hour.is_some() || l.seven_day.is_some());
    let both = claude && quota.is_some();
    if claude || quota.is_some() {
        let updated = if both { None } else if claude { claude_lim.map(|l| l.updated) } else { quota.map(|q| q.updated) };
        section(ui, theme, "PLAN LIMITS", |ui| {
            if let Some(t) = updated {
                ui.label(RichText::new(format!("updated {}", ago(s.now, t))).size(10.0).color(theme.muted.gamma_multiply(0.8)));
            }
        });
    }
    if claude {
        if both {
            limits_head(ui, theme, claude_icon, "Claude Code", claude_lim.map(|l| l.updated), s.now);
        }
        match claude_lim {
            Some(l) => {
                // A window whose reset time has passed reads 0% until Claude Code reports again.
                if let Some(w) = l.five_hour {
                    limit_row(ui, theme, "5-hour", &w.at(s.now), s.now);
                }
                if let Some(w) = l.seven_day {
                    ui.add_space(4.0);
                    limit_row(ui, theme, "Weekly", &w.at(s.now), s.now);
                }
            }
            None => {
                let msg = if s.statusline_seen {
                    "Plan limits appear after Claude Code's next reply."
                } else {
                    "Set Claude Code's statusLine to `s-term statusline` to see your 5-hour and weekly limits (see README)."
                };
                ui.label(RichText::new(msg).size(11.0).color(theme.muted));
            }
        }
    }
    if let Some(q) = quota {
        if both {
            ui.add_space(8.0);
            limits_head(ui, theme, antigravity_icon, "Antigravity", Some(q.updated), s.now);
        }
        let mut first = true;
        for g in &q.groups {
            for (w, l) in [("5-hour", g.five_hour), ("Weekly", g.weekly)] {
                let Some(l) = l else { continue };
                if !first {
                    ui.add_space(4.0);
                }
                first = false;
                limit_row(ui, theme, &format!("{} · {w}", g.short_name()), &l.at(s.now), s.now);
            }
        }
    }

    // ---- usage: one total, one list of models across tools, one 24h chart
    section(ui, theme, "USAGE", |ui| window_picker(ui, theme, state));
    let models = model_lines(tools.iter().flat_map(|(st, ..)| st.windows.get(&state.window).map(|v| v.iter()).into_iter().flatten()));
    let total: u64 = models.iter().map(|m| m.t.total()).sum();
    let output: u64 = models.iter().map(|m| m.t.output).sum();
    // What the same tokens would cost on the pay-as-you-go APIs, for the models with a known price.
    let cost = models.iter().filter_map(|m| m.t.cost.map(|c| c.total())).reduce(|a, b| a + b);
    let unpriced: Vec<&str> = models.iter().filter(|m| m.t.cost.is_none()).map(|m| m.name.as_str()).collect();
    ui.horizontal(|ui| {
        ui.label(RichText::new(tokens(total)).size(22.0).strong().color(theme.text));
        ui.label(RichText::new("tokens").size(11.0).color(theme.muted));
        if let Some(c) = cost {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tip = format!(
                    "What these tokens would cost on the providers' pay-as-you-go APIs, at Anthropic's, OpenAI's and Google's list prices. Your plan bills differently.{}",
                    if unpriced.is_empty() { String::new() } else { format!("\n\nNo API price known for: {}", unpriced.join(", ")) }
                );
                ui.label(RichText::new(usd(c)).size(22.0).strong().color(theme.text)).on_hover_text(tip);
            });
        }
    });
    ui.add_space(-4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} output", tokens(output))).size(10.5).color(theme.muted));
        if cost.is_some() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new("API equivalent").size(10.5).color(theme.muted));
            });
        }
    });
    ui.add_space(10.0);
    if models.is_empty() {
        ui.label(RichText::new("No usage in this period.").size(11.5).color(theme.muted));
    } else {
        share_bar(ui, theme, &models);
        ui.add_space(6.0);
    }
    for m in &models {
        model_row(ui, theme, m, cost.is_some());
    }
    let (mut hourly, mut hourly_in) = ([0u64; 24], [0u64; 24]);
    for (st, ..) in &tools {
        for i in 0..24 {
            hourly[i] += st.hourly[i];
            hourly_in[i] += st.hourly_in[i];
        }
    }
    let sessions: usize = tools.iter().map(|(st, ..)| st.sessions_today).sum();
    ui.add_space(16.0);
    // Output above the line, input below it, each half to its own scale, so each says its peak.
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
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(format!("{sessions} session{} today", if sessions == 1 { "" } else { "s" })).size(10.5).color(theme.muted));
        });
    });

    // ---- activity
    heatmap(ui, theme, s, state, &mut cfg.heat_metric);
    ui.add_space(12.0);
    go
}

/// Status-bar meter for one AI CLI: the one in the focused pane (`fg` is its foreground program),
/// else whichever is running, Claude Code first, then Codex, then Antigravity. Claude Code shows this
/// pane's context and the 5-hour and weekly plan limits; Antigravity its context and the limits of the
/// live model's group (token use until its quota has been read); Codex its context and recent token
/// use. Only tools turned on in Settings count. Hidden when none is running.
pub fn status_meter(ui: &mut egui::Ui, theme: &Theme, s: &Snapshot, cfg: &Config, fg: Option<&str>, height: f32) -> Option<egui::Response> {
    // (label, value text, bar fill %, color)
    let mut segs: Vec<(&str, String, Option<f32>, Color32)> = Vec::new();
    let mut tip: Vec<String> = Vec::new();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let icon: fn(&Painter, Pos2, f32);
    let pick = meter_tool(fg, [(s.claude.running, cfg.show_claude), (s.codex.running, cfg.show_codex), (s.agy.running, cfg.show_antigravity)]);
    let resets = |l: &Limit| l.resets_at.filter(|t| *t > now).map_or(String::new(), |t| format!("  ·  resets in {}", duration(t - now)));
    let other = match pick {
        Some("codex") => Some((&s.codex, "Codex", codex_icon as fn(&Painter, Pos2, f32), CODEX_TEAL)),
        Some("agy") => Some((&s.agy, "Antigravity", antigravity_icon as fn(&Painter, Pos2, f32), GEMINI_BLUE)),
        _ => None,
    };
    if pick == Some("claude") {
        icon = claude_icon;
        if let Some(l) = s.claude.live.as_ref().filter(|l| l.here) {
            let pct = l.context_pct.or_else(|| l.context_size.map(|sz| l.context_tokens as f32 / sz as f32 * 100.0));
            let used = match l.context_size {
                Some(sz) => format!("{} / {}", tokens(l.context_tokens), tokens(sz)),
                None => tokens(l.context_tokens),
            };
            if let Some(p) = pct {
                segs.push(("Context", format!("{p:.0}%"), Some(p), context_color(p, theme)));
                tip.push(format!("Context window: {p:.0}% used ({used})  ·  {}", model_name(&l.model)));
            } else {
                tip.push(format!("Context window: {used} tokens  ·  {}", model_name(&l.model)));
            }
        }
        let lim = s.limits.as_ref();
        if let Some(f) = lim.and_then(|l| l.five_hour).map(|l| l.at(now)) {
            segs.push(("5h", format!("{:.0}%", f.pct), Some(f.pct), level_color(f.pct, theme)));
            tip.push(format!("5-hour limit: {:.0}% used{}", f.pct, resets(&f)));
        }
        if let Some(w) = lim.and_then(|l| l.seven_day).map(|l| l.at(now)) {
            segs.push(("Week", format!("{:.0}%", w.pct), Some(w.pct), level_color(w.pct, theme)));
            tip.push(format!("Weekly limit: {:.0}% used{}", w.pct, resets(&w)));
        }
    } else if let Some((st, name, ic, color)) = other {
        icon = ic;
        if let Some(l) = st.live.as_ref().filter(|l| l.here) {
            match pct_of(l) {
                Some(p) => {
                    segs.push(("Context", format!("{p:.0}%"), Some(p), context_color(p, theme)));
                    tip.push(format!("Context window: {p:.0}% used ({} tokens)  ·  {}", tokens(l.context_tokens), model_name(&l.model)));
                }
                None => {
                    segs.push(("Context", tokens(l.context_tokens), None, color));
                    tip.push(format!("Context: {} tokens  ·  {}  ·  {}", tokens(l.context_tokens), model_name(&l.model), l.label));
                }
            }
        }
        let group = s.agy_quota.as_ref().filter(|_| pick == Some("agy")).and_then(|q| q.group_for(st.live.as_ref().map(|l| &*l.model), now));
        if let Some(g) = group {
            for (label, long, lim) in [("5h", "5-hour", g.five_hour), ("Week", "Weekly", g.weekly)] {
                if let Some(l) = lim.map(|l| l.at(now)) {
                    segs.push((label, format!("{:.0}%", l.pct), Some(l.pct), level_color(l.pct, theme)));
                    tip.push(format!("{} · {long} limit: {:.0}% used{}", g.name, l.pct, resets(&l)));
                }
            }
        } else {
            let sum = |w: Window| st.windows.get(&w).map_or(0, |v| v.iter().map(|m| m.total()).sum::<u64>());
            let (h5, wk) = (sum(Window::FiveHours), sum(Window::Week));
            segs.push(("5h", tokens(h5), None, color));
            segs.push(("Week", tokens(wk), None, color));
            tip.push(format!("{name} tokens: {} in the last 5 hours  ·  {} in the last 7 days", tokens(h5), tokens(wk)));
        }
    } else {
        return None;
    }
    if segs.is_empty() {
        return None;
    }

    const BAR_W: f32 = 26.0;
    const GAP: f32 = 5.0;
    const SEP: f32 = 13.0;
    let label_font = FontId::proportional(10.5);
    let val_font = FontId::proportional(11.5);
    let laid: Vec<_> = segs
        .iter()
        .map(|(name, val, _, _)| {
            let n = ui.painter().layout_no_wrap(name.to_string(), label_font.clone(), theme.muted);
            let v = ui.painter().layout_no_wrap(val.clone(), val_font.clone(), theme.text);
            (n, v)
        })
        .collect();
    let content: f32 = laid.iter().zip(&segs).map(|((n, v), seg)| n.size().x + GAP + if seg.2.is_some() { BAR_W + GAP } else { 0.0 } + v.size().x).sum::<f32>() + SEP * (laid.len() - 1) as f32;
    let (r, resp) = ui.allocate_exact_size(vec2(25.0 + content + 10.0, height), CLICK);
    let hover = ui.ctx().animate_bool_with_time(ui.id().with("s-term-status-meter"), resp.hovered(), 0.1);
    let p = ui.painter();
    p.rect_filled(r, r.height() / 2.0, lerp_color(theme.header.gamma_multiply(0.6), theme.header, hover));
    icon(p, pos2(r.min.x + 13.0, r.center().y), 4.6);
    let mut x = r.min.x + 25.0;
    let cy = r.center().y;
    for (i, ((n, v), (_, _, pct, col))) in laid.into_iter().zip(&segs).enumerate() {
        if i > 0 {
            let sx = x - SEP / 2.0;
            p.line_segment([pos2(sx, cy - 5.0), pos2(sx, cy + 5.0)], Stroke::new(1.0_f32, theme.border));
        }
        p.galley(pos2(x, cy - n.size().y / 2.0), n.clone(), theme.muted);
        x += n.size().x + GAP;
        if let Some(pct) = pct {
            let bar = Rect::from_min_size(pos2(x, cy - 2.0), vec2(BAR_W, 4.0));
            p.rect_filled(bar, 2.0, theme.bar);
            let f = (pct / 100.0).clamp(0.0, 1.0);
            if f > 0.0 {
                p.rect_filled(Rect::from_min_size(bar.min, vec2((BAR_W * f).max(4.0), 4.0)), 2.0, *col);
            }
            x += BAR_W + GAP;
        }
        let vc = if pct.is_some_and(|p| p >= 75.0) { *col } else { theme.text };
        p.galley(pos2(x, cy - v.size().y / 2.0), v.clone(), vc);
        x += v.size().x + SEP;
    }
    tip.push("Click to open AI usage".into());
    Some(resp.on_hover_text(tip.join("\n")))
}

/// Which tool the status meter follows (`claude`, `codex` or `agy`). `tools` is (running, turned on)
/// for each, in that order. The focused pane's program wins over a tool running elsewhere.
fn meter_tool(fg: Option<&str>, tools: [(bool, bool); 3]) -> Option<&'static str> {
    const NAMES: [&str; 3] = ["claude", "codex", "agy"];
    NAMES.iter().zip(tools).find(|(n, (_, on))| *on && fg == Some(**n)).or_else(|| NAMES.iter().zip(tools).find(|(_, (run, on))| *run && *on)).map(|(n, _)| *n)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::status::State;

    /// A Claude Code agent in this window's pane `pane` (tab order is pane order), reporting `state` since `since`.
    fn agent(pane: u64, state: Option<State>, since: Option<i64>, unseen: bool) -> AgentPane {
        AgentPane { window: None, pane, tool: "claude", pgid: pane as u32, tab: 0, title: "Task".into(), state, wait: None, msg: None, since, unseen, menu: None }
    }

    /// Its conversation, last replied to at `last_ts`.
    fn replied(a: &AgentPane, last_ts: i64) -> (u32, PaneAgent) {
        let live = Live { label: String::new(), model: "claude-opus-5-5".into(), context_tokens: 0, context_size: None, context_pct: None, last_ts, requests: 1, totals: Vec::new(), here: false, changed: Vec::new() };
        (a.pgid, PaneAgent { tool: a.tool, folder: None, live: Some(live) })
    }

    fn panes(groups: &[(Group, Vec<(&AgentPane, State)>)]) -> Vec<(Group, Vec<u64>)> {
        groups.iter().map(|(g, rows)| (*g, rows.iter().map(|(a, _)| a.pane).collect())).collect()
    }

    const NOW: i64 = 1_765_000_000;

    #[test]
    fn now_list_is_grouped_by_what_each_agent_needs() {
        use Group::*;
        // Waiting agents come first, the one that has waited longest at the top (the order Ctrl+Shift+J
        // goes in), then a failure the user hasn't seen; empty groups are left out.
        let agents = [
            agent(1, Some(State::Working), Some(NOW - 60), false),
            agent(2, Some(State::Blocked), Some(NOW - 30), false),
            agent(3, Some(State::Blocked), Some(NOW - 300), false),
            agent(4, Some(State::Error), Some(NOW - 10), true),
        ];
        let g = now_groups(&agents, &HashMap::new(), NOW);
        assert_eq!(panes(&g), vec![(NeedsYou, vec![3, 2, 4]), (Working, vec![1])]);
        assert_eq!(g[0].1[2].1, State::Error);
        // A program that reports idle, or that finished and was seen, never waits for the user.
        let agents = [agent(1, Some(State::Idle), Some(NOW - 5), false), agent(2, Some(State::Done), Some(NOW - 5), false)];
        assert_eq!(panes(&now_groups(&agents, &HashMap::new(), NOW)), vec![(Done, vec![2]), (Idle, vec![1])]);
        assert!(now_groups(&[], &HashMap::new(), NOW).is_empty());
    }

    #[test]
    fn done_shows_what_the_user_hasnt_seen_first() {
        // An unseen failure needs the user (above); of the finished, unseen first, then the ones already
        // seen, newest first.
        let agents = [
            agent(1, Some(State::Done), Some(NOW - 900), false),
            agent(2, Some(State::Done), Some(NOW - 5), false),
            agent(3, Some(State::Done), Some(NOW - 600), true),
            agent(4, Some(State::Error), Some(NOW - 1200), true),
            agent(5, Some(State::Error), Some(NOW - 1), false),
            agent(6, Some(State::Done), Some(NOW - 30), true),
        ];
        assert_eq!(panes(&now_groups(&agents, &HashMap::new(), NOW)), vec![(Group::NeedsYou, vec![4]), (Group::Done, vec![6, 3, 5, 2, 1])]);
    }

    #[test]
    fn agents_that_never_report_are_guessed() {
        use Group::*;
        let mut spinner = agent(1, None, None, false);
        spinner.title = "⠂ Add a dark mode toggle".into();
        let mut ready = agent(2, None, None, false);
        ready.title = "✳ Fix the login redirect".into();
        let mut codex = agent(3, None, None, false);
        codex.tool = "codex";
        let mut quiet = agent(4, None, None, false);
        quiet.tool = "codex";
        // A report beats every guess: idle while it replied a moment ago, working without a spinner.
        let reported_idle = agent(5, Some(State::Idle), Some(NOW - 50), false);
        let mut reported_working = agent(6, Some(State::Working), Some(NOW - 50), false);
        reported_working.title = "✳ Claude Code".into();
        let other = agent(7, None, None, false);
        let agents = [spinner, ready, codex, quiet, reported_idle, reported_working, other];
        // Claude Code's `✳` says it's at its prompt even if it replied a moment ago; the others count as
        // working for two minutes after a reply.
        let mut data: HashMap<u32, PaneAgent> = [replied(&agents[1], NOW - 5), replied(&agents[2], NOW - 30), replied(&agents[3], NOW - 600), replied(&agents[4], NOW - 3)].into_iter().collect();
        // What the snapshot has for another tool in the same process group isn't this agent's reply.
        let (pgid, mut e) = replied(&agents[6], NOW - 5);
        e.tool = "codex";
        data.insert(pgid, e);
        let g = now_groups(&agents, &data, NOW);
        assert_eq!(panes(&g), vec![(Working, vec![6, 1, 3]), (Idle, vec![5, 2, 4, 7])]);
    }

    #[test]
    fn unknown_times_go_last_and_ties_keep_tab_order() {
        use Group::*;
        let agents = [
            agent(1, Some(State::Working), None, false),
            agent(2, Some(State::Working), Some(NOW - 10), false),
            agent(3, Some(State::Working), Some(NOW - 10), false),
            agent(4, Some(State::Blocked), None, false),
            agent(5, Some(State::Blocked), Some(NOW - 1), false),
            agent(6, None, None, false),
            agent(7, Some(State::Idle), Some(NOW - 50), false),
            agent(8, None, None, false),
        ];
        // Idle ones by their last sign of life: an idle report or the last reply, whichever is newer.
        let data: HashMap<u32, PaneAgent> = [replied(&agents[7], NOW - 400)].into_iter().collect();
        assert_eq!(panes(&now_groups(&agents, &data, NOW)), vec![(NeedsYou, vec![5, 4]), (Working, vec![2, 3, 1]), (Idle, vec![7, 8, 6])]);
    }

    #[test]
    fn usd_format() {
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
