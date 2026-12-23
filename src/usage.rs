//! AI usage tracking for Claude Code and the Antigravity CLI.
//!
//! - Claude Code: per-request token usage from session transcripts (`~/.claude/projects/**.jsonl`),
//!   read incrementally (only appended bytes). Plan rate limits (5h / weekly) and the exact context
//!   window come from `s-term statusline`, which Claude Code calls with its status-line JSON.
//! - Antigravity CLI: per-step usage stored as protobuf blobs in its SQLite conversation databases
//!   (`~/.gemini/antigravity-cli/conversations/*.db`), opened read-only. Its plan quota (5-hour and
//!   weekly, per model group) comes from the CLI's own `agy -p /usage --output-format json`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::pricing::{self, Cost};
use crate::usage_ui::Spend;

/// How far back transcripts are read (Claude Code itself keeps ~30 days).
const KEEP_SECS: i64 = 400 * 86400;
const LIVE_SECS: i64 = 30 * 60;
const STATUS_FRESH_SECS: i64 = 15 * 60;
const REFRESH: Duration = Duration::from_secs(3);

// ------------------------------------------------------------------------------------------ model

#[derive(Clone)]
pub struct Rec {
    pub ts: i64,
    pub model: Arc<str>,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `cache_write` that went to the 1-hour cache, and what multiplies the price (fast mode, US-only).
    pub write_1h: u64,
    pub mult: f64,
    /// What the request would cost on the model's API (None if its price isn't known).
    pub cost: Option<Cost>,
    /// That cost is by the price list's own price of the model, so the caches can keep it; one by the user's price or
    /// by a price that stands in is worked out again at the next start.
    pub listed: bool,
    /// How many requests this stands for: 1, or more for an old transcript's requests added up
    /// (`ClaudeFile::fold`).
    pub n: u32,
}

impl Rec {
    fn context(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }

    /// The record with its API cost; see `pricing::request`.
    fn priced(mut self, write_1h: u64, mult: f64) -> Self {
        (self.write_1h, self.mult) = (write_1h, mult);
        self.price();
        self
    }

    fn price(&mut self) {
        let c = pricing::request(self);
        (self.cost, self.listed) = (c.map(|c| c.0), c.is_some_and(|c| c.1));
    }
}

#[derive(Clone, Default)]
pub struct ModelTotal {
    pub model: Arc<str>,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub requests: u32,
    /// The API cost of these requests, None if the model's price isn't known.
    pub cost: Option<Cost>,
    /// The older model whose price that is, when this one has none of its own yet ("claude-opus-5.6").
    pub stand_in: Option<String>,
}

impl ModelTotal {
    pub fn total(&self) -> u64 {
        self.input + self.cache_write + self.cache_read + self.output
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Window {
    FiveHours,
    Today,
    Week,
}

impl Window {
    pub const ALL: [Self; 3] = [Self::FiveHours, Self::Today, Self::Week];

    /// When it began (unix seconds).
    fn since(self, now: i64) -> i64 {
        match self {
            Self::FiveHours => now - 5 * 3600,
            Self::Today => now - (now + local_offset(now)).rem_euclid(86400),
            Self::Week => now - 7 * 86400,
        }
    }
}

pub struct Live {
    /// Project folder name (Claude) or conversation title (Antigravity).
    pub label: String,
    pub model: Arc<str>,
    pub context_tokens: u64,
    /// Known window size and exact percentage (from the status line), if any.
    pub context_size: Option<u64>,
    pub context_pct: Option<f32>,
    pub last_ts: i64,
    pub requests: u32,
    pub totals: Vec<ModelTotal>,
    /// The live session belongs to the focused pane's folder.
    pub here: bool,
    /// The files it edited or wrote (its subagents' too), the latest first.
    pub changed: Vec<String>,
    /// When it edited each of them last (unix seconds).
    pub changed_at: Vec<i64>,
    /// The last thing it set out to do ("Editing model.py"), and when: Claude Code's log names each tool as it is called.
    pub step: Option<(String, i64)>,
}

/// An AI CLI in a pane of any S-term window, as the UI reports it: the tool (`claude`, `codex` or
/// `agy`) and the process group it runs as.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AgentProc {
    pub tool: &'static str,
    pub pgid: u32,
}

/// What one conversation used of a window's tokens, its subagents' included.
#[derive(Clone, Default)]
pub struct Spent {
    pub tool: &'static str,
    /// Its id, as `PaneAgent::conv` has it for one that runs in a pane.
    pub id: String,
    /// What it is about, as its tool names it, and the name of the folder it runs in. Empty when unknown.
    pub title: String,
    pub folder: String,
    pub last_ts: i64,
    pub totals: Vec<ModelTotal>,
}

impl Spent {
    /// What it cost, as far as its models have prices.
    pub fn usd(&self) -> f64 {
        self.totals.iter().filter_map(|t| t.cost).map(|c| c.total()).sum()
    }

    pub fn tokens(&self) -> u64 {
        self.totals.iter().map(|t| t.total()).sum()
    }
}

/// How many conversations of a window are told apart: the dearest. (The rest is what is left of the whole.)
const SPENT_MAX: usize = 12;

/// The conversations that used something since `since`, the dearest first. `sessions`: each one's id and its records, a
/// subagent's under the id of the conversation that started it.
fn spent<'a>(tool: &'static str, sessions: impl Iterator<Item = (String, &'a [Rec])>, since: i64) -> Vec<Spent> {
    let mut by: HashMap<String, Vec<&Rec>> = HashMap::new();
    for (id, recs) in sessions {
        let recs: Vec<&Rec> = recs.iter().filter(|r| r.ts >= since).collect();
        if !recs.is_empty() {
            by.entry(id).or_default().extend(recs);
        }
    }
    let mut out: Vec<Spent> = by.into_iter().map(|(id, recs)| Spent { tool, id, last_ts: recs.iter().map(|r| r.ts).max().unwrap_or(0), totals: aggregate(recs.into_iter()), ..Default::default() }).collect();
    out.sort_by(|a, b| b.usd().total_cmp(&a.usd()).then(b.tokens().cmp(&a.tokens())).then(a.id.cmp(&b.id)));
    out.truncate(SPENT_MAX);
    out
}

/// What the agent in one pane is doing, from its tool's files.
pub struct PaneAgent {
    pub tool: &'static str,
    /// The name of the folder it runs in (`~` for home).
    pub folder: Option<String>,
    /// Its conversation's id, and that one's last reply: None before the first one, or while no conversation is open.
    pub conv: Option<String>,
    pub live: Option<Live>,
}

#[derive(Default)]
pub struct ToolStats {
    pub installed: bool,
    /// A process of the tool (`claude` / `agy`) is currently running.
    pub running: bool,
    pub windows: HashMap<Window, Vec<ModelTotal>>,
    /// The conversations that cost most in each window.
    pub spent: HashMap<Window, Vec<Spent>>,
    pub live: Option<Live>,
    pub last_active: Option<i64>,
    pub sessions_today: usize,
}

#[derive(Clone, Copy)]
pub struct Limit {
    pub pct: f32,
    pub resets_at: Option<i64>,
}

impl Limit {
    /// The limit as of `now`: once its reset time has passed it is back to 0% used.
    pub fn at(self, now: i64) -> Limit {
        if self.resets_at.is_some_and(|t| t <= now) {
            Limit { pct: 0.0, resets_at: None }
        } else {
            self
        }
    }
}

/// One group of Antigravity models that share a 5-hour and a weekly limit.
pub struct QuotaGroup {
    /// As Antigravity names it ("Gemini Models", "Claude and GPT models").
    pub name: String,
    /// The group's models as `model_key`s ("gemini-4-neon", "claude-opus-5-5"), to match model ids.
    pub models: Vec<String>,
    pub five_hour: Option<Limit>,
    pub weekly: Option<Limit>,
}

impl QuotaGroup {
    /// The name without its trailing "models": "Gemini", "Claude and GPT".
    pub fn short_name(&self) -> &str {
        let n = self.name.trim();
        n.strip_suffix(" Models").or_else(|| n.strip_suffix(" models")).unwrap_or(n)
    }

    fn covers(&self, model: &str) -> bool {
        let m = model_key(model);
        self.models.iter().any(|k| !k.is_empty() && m.contains(k.as_str()))
    }
}

/// Antigravity's plan quota, as `agy -p /usage` reports it.
pub struct AgyQuota {
    pub groups: Vec<QuotaGroup>,
    pub updated: i64,
}

impl AgyQuota {
    /// The group `model` belongs to, else the one whose 5-hour limit is most used.
    pub fn group_for(&self, model: Option<&str>, now: i64) -> Option<&QuotaGroup> {
        let used = |g: &QuotaGroup| g.five_hour.map_or(0.0, |l| l.at(now).pct);
        model.and_then(|m| self.groups.iter().find(|g| g.covers(m))).or_else(|| self.groups.iter().max_by(|a, b| used(a).total_cmp(&used(b))))
    }
}

/// Lowercase, with every run of other characters as one dash: "Claude Opus 5.5" -> "claude-opus-5-5".
pub(crate) fn model_key(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

pub struct Limits {
    pub five_hour: Option<Limit>,
    pub seven_day: Option<Limit>,
    pub updated: i64,
}

/// Tokens of one model on one day.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub struct DayStat {
    pub output: u64,
    pub total: u64,
}

/// Local day number (days since 1970-01-01 in local time) -> model id -> tokens.
pub type Daily = BTreeMap<i64, BTreeMap<String, DayStat>>;

pub struct Snapshot {
    pub now: i64,
    /// Today's local day number.
    pub today: i64,
    /// Per-day usage of every model, from S-term's own ledger (outlives transcript cleanup).
    pub daily: Arc<Daily>,
    pub claude: ToolStats,
    pub agy: ToolStats,
    pub codex: ToolStats,
    pub limits: Option<Limits>,
    /// `s-term statusline` has written at least once (the hook is set up).
    pub statusline_seen: bool,
    /// Antigravity's plan quota, once `agy -p /usage` has answered, and whether it does.
    pub agy_quota: Option<Arc<AgyQuota>>,
    pub agy_login: AgyLogin,
    /// The agents running in S-term's panes (see `Usage::set_agents`), by process group.
    pub agents: HashMap<u32, PaneAgent>,
}

// ------------------------------------------------------------------------------------------ helpers

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn mtime_secs(p: &Path) -> Option<i64> {
    let t = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// Which of the given process names (`/proc/*/comm`) are running right now.
fn running_procs(names: &[&str]) -> Vec<bool> {
    let mut found = vec![false; names.len()];
    if let Ok(rd) = std::fs::read_dir("/proc") {
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            if let Ok(comm) = std::fs::read_to_string(e.path().join("comm")) {
                if let Some(i) = names.iter().position(|n| *n == comm.trim_end()) {
                    found[i] = true;
                }
            }
        }
    }
    found
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn status_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".cache")).join("s-term/claude-status")
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// `2026-11-23T17:41:45.674Z` -> unix seconds (UTC; offsets other than Z are ignored).
fn parse_ts(s: &str) -> Option<i64> {
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let days = days_from_civil(n(0, 4)?, n(5, 7)?, n(8, 10)?);
    Some(days * 86400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?)
}

pub fn local_offset(now: i64) -> i64 {
    // SAFETY: localtime_r only writes into the provided struct.
    unsafe {
        let t = now as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff as i64
    }
}

/// Local hour of day (0-23) of a unix time.
pub fn hour_of(ts: i64) -> i64 {
    (ts + local_offset(ts)).rem_euclid(86400) / 3600
}

/// Local day number of a unix time.
pub fn day_of(ts: i64) -> i64 {
    (ts + local_offset(ts)).div_euclid(86400)
}

/// (year, month 1-12, day 1-31) of a day number.
pub fn civil(day: i64) -> (i64, u32, u32) {
    let z = day + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// 0 = Monday … 6 = Sunday.
pub fn weekday(day: i64) -> u32 {
    (day + 3).rem_euclid(7) as u32
}

fn daily_from<'a>(recs: impl Iterator<Item = &'a Rec>) -> Daily {
    let mut d = Daily::new();
    // Requests added up over several days (`ClaudeFile::fold`) belong to no one day; the ledger has those days.
    for r in recs.filter(|r| r.n == 1) {
        let e = d.entry(day_of(r.ts)).or_default().entry(r.model.to_string()).or_default();
        e.output += r.output;
        e.total += r.input + r.cache_write + r.cache_read + r.output;
    }
    d
}

/// Daily totals persisted in `~/.local/share/s-term/usage-daily.json`. They outlive the transcripts
/// (Claude Code deletes those after 30 days), so the file is the only copy of older days: it is never
/// written over unread. Every window keeps one and writes it; each write starts from the file as it is.
struct Ledger {
    days: Daily,
    shared: Arc<Daily>,
    path: PathBuf,
    /// The file exists but couldn't be read: this window shows its days but never writes.
    unreadable: bool,
}

impl Ledger {
    fn path() -> PathBuf {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("s-term/usage-daily.json")
    }

    fn load() -> Self {
        Self::load_from(Self::path())
    }

    fn load_from(path: PathBuf) -> Self {
        let (days, _, unreadable, _) = Self::read(&path);
        Self { shared: Arc::new(days.clone()), days, path, unreadable }
    }

    /// The file's days, the entries this version can't read (kept as they are, to write back), whether the
    /// file exists but couldn't be read, and the file as it was (for the fields a newer version adds to a day).
    /// A file that isn't JSON is moved aside as `.bad-<time>`.
    #[allow(clippy::type_complexity)]
    fn read(path: &Path) -> (Daily, serde_json::Map<String, serde_json::Value>, bool, serde_json::Map<String, serde_json::Value>) {
        let mut days = Daily::new();
        let mut foreign = serde_json::Map::new();
        let mut raw = serde_json::Map::new();
        match std::fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return (days, foreign, true, raw),
            Ok(_) => match crate::config::read_json(path) {
                Some(serde_json::Value::Object(map)) => {
                    raw = map.clone();
                    for (key, v) in map {
                        let models = key.parse::<i64>().ok().zip(v.as_object());
                        let Some((day, models)) = models else {
                            foreign.insert(key, v);
                            continue;
                        };
                        let mut odd = serde_json::Map::new();
                        for (m, st) in models {
                            match serde_json::from_value::<DayStat>(st.clone()) {
                                Ok(st) => _ = days.entry(day).or_default().insert(m.clone(), st),
                                Err(_) => _ = odd.insert(m.clone(), st.clone()),
                            }
                        }
                        if !odd.is_empty() {
                            foreign.insert(key, serde_json::Value::Object(odd));
                        }
                    }
                }
                Some(_) => return (days, foreign, true, raw), // JSON, but not a ledger: leave it alone
                None => {}                                    // not JSON: moved aside by read_json
            },
        }
        (days, foreign, false, raw)
    }

    /// Takes the larger of the stored and freshly computed value for each day/model.
    fn merge(&mut self, fresh: &Daily) {
        let mut dirty = false;
        for (day, models) in fresh {
            let slot = self.days.entry(*day).or_default();
            for (m, st) in models {
                let e = slot.entry(m.clone()).or_default();
                if st.total > e.total || st.output > e.output {
                    *e = DayStat { output: st.output.max(e.output), total: st.total.max(e.total) };
                    dirty = true;
                }
            }
        }
        if dirty {
            self.save();
            self.shared = Arc::new(self.days.clone());
        }
    }

    /// Writes this window's days over the file as it is now: what other windows wrote since is kept (the
    /// larger value of each day and model wins, as in `merge`), and so are entries this version can't read.
    fn save(&mut self) {
        if self.unreadable {
            return;
        }
        let (theirs, foreign, unreadable, raw) = Self::read(&self.path);
        if unreadable {
            self.unreadable = true;
            return;
        }
        for (day, models) in theirs {
            let slot = self.days.entry(day).or_default();
            for (m, st) in models {
                let e = slot.entry(m).or_default();
                *e = DayStat { output: st.output.max(e.output), total: st.total.max(e.total) };
            }
        }
        let mut out = foreign;
        for (day, models) in &self.days {
            let mut m = serde_json::to_value(models).unwrap_or_default();
            // What a newer S-term keeps for a day and model beside these two numbers stays as it wrote it.
            if let (Some(file), Some(m)) = (raw.get(&day.to_string()).and_then(|v| v.as_object()), m.as_object_mut()) {
                for (model, theirs) in file {
                    if let (Some(Value::Object(ours)), Some(theirs)) = (m.get_mut(model), theirs.as_object()) {
                        for (k, v) in theirs {
                            ours.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                    }
                }
            }
            // A model this version couldn't read, on a day it could: written back beside the others.
            if let (Some(odd), Some(m)) = (out.get(&day.to_string()).and_then(|v| v.as_object()).cloned(), m.as_object_mut()) {
                for (k, v) in odd {
                    m.entry(k).or_insert(v);
                }
            }
            out.insert(day.to_string(), m);
        }
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(json) = serde_json::to_vec(&out) else { return };
        let tmp = self.path.with_extension(format!("json.{}.tmp", std::process::id()));
        // A write cut short (a full disk) leaves no half file behind either.
        if std::fs::write(&tmp, json).is_err() || std::fs::rename(&tmp, &self.path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

fn aggregate<'a>(recs: impl Iterator<Item = &'a Rec>) -> Vec<ModelTotal> {
    let mut map: HashMap<Arc<str>, ModelTotal> = HashMap::new();
    for r in recs {
        let t = map.entry(r.model.clone()).or_insert_with(|| ModelTotal { model: r.model.clone(), ..Default::default() });
        t.input += r.input;
        t.output += r.output;
        t.cache_read += r.cache_read;
        t.cache_write += r.cache_write;
        t.requests += r.n;
        if let Some(c) = r.cost {
            *t.cost.get_or_insert_with(Cost::default) += c;
        }
    }
    let mut v: Vec<_> = map.into_values().collect();
    for t in v.iter_mut().filter(|t| t.cost.is_some()) {
        t.stand_in = pricing::stand_in(&t.model);
    }
    v.sort_by_key(|t| std::cmp::Reverse(t.total()));
    v
}

/// Shared stats over a set of sessions (each a list of records).
fn tool_stats<'a>(sessions: impl Iterator<Item = &'a [Rec]> + Clone, now: i64) -> ToolStats {
    let mut st = ToolStats { installed: true, ..Default::default() };
    for w in Window::ALL {
        let s = w.since(now);
        st.windows.insert(w, aggregate(sessions.clone().flatten().filter(|r| r.ts >= s)));
    }
    st.sessions_today = sessions.clone().filter(|s| s.iter().any(|r| r.ts >= Window::Today.since(now))).count();
    st.last_active = sessions.flatten().map(|r| r.ts).max();
    st
}

// ------------------------------------------------------------------------------------- Claude Code

struct ClaudeFile {
    offset: u64,
    ids: HashMap<String, usize>,
    recs: Vec<Rec>,
    /// The files its Edit, Write, MultiEdit and NotebookEdit calls named, with the time of the last, the
    /// latest last (at most `MAX_CHANGED`).
    changed: Vec<(String, i64)>,
    /// Its last tool call in words, and when (not cached: it is of the moment).
    step: Option<(String, i64)>,
}

const MAX_CHANGED: usize = 64;

impl ClaudeFile {
    /// Adds up the requests older than `cutoff`, per model, into one record each, so that the cache and the
    /// memory hold a week of records rather than a year's (a conversation's cost still counts them all). The
    /// newest record stays as it is: it is the conversation's model and context.
    fn fold(&mut self, cutoff: i64) {
        let Some(newest) = self.recs.iter().map(|r| r.ts).max() else { return };
        let old = |r: &Rec| r.ts < cutoff && r.ts < newest;
        if !self.recs.iter().any(old) {
            return;
        }
        let (mut folded, mut keep): (Vec<Rec>, Vec<Rec>) = (Vec::new(), Vec::new());
        let mut moved = vec![None; self.recs.len()];
        for (i, r) in std::mem::take(&mut self.recs).into_iter().enumerate() {
            if !old(&r) {
                moved[i] = Some(keep.len());
                keep.push(r);
                continue;
            }
            match folded.iter_mut().find(|f| f.model == r.model && f.mult == r.mult) {
                Some(f) => {
                    (f.ts, f.n, f.write_1h, f.listed) = (f.ts.max(r.ts), f.n + r.n, f.write_1h + r.write_1h, f.listed && r.listed);
                    (f.input, f.output, f.cache_read, f.cache_write) = (f.input + r.input, f.output + r.output, f.cache_read + r.cache_read, f.cache_write + r.cache_write);
                    f.cost = match (f.cost, r.cost) {
                        (Some(mut a), Some(b)) => {
                            a += b;
                            Some(a)
                        }
                        (a, b) => a.or(b),
                    };
                }
                None => folded.push(r),
            }
        }
        let n = folded.len();
        self.ids = std::mem::take(&mut self.ids).into_iter().filter_map(|(k, i)| moved.get(i).copied().flatten().map(|j| (k, n + j))).collect();
        folded.extend(keep);
        self.recs = folded;
    }
}

/// Records older than this (from the start of that day) are added up when the cache is written.
const FOLD_SECS: i64 = 8 * 86400;
const INDEX_VERSION: u32 = 2;

/// `~/.cache/s-term/usage-claude.json`: how far each transcript was read and what it held, so that a new window
/// reads only what was written since (Claude Code's transcripts run to gigabytes: reading them all again took
/// 20 s and 16 s of CPU at every start). A cache: deleting it costs one full read.
fn index_path() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".cache")).join("s-term/usage-claude.json")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct IndexFile {
    v: u32,
    files: HashMap<String, IndexEntry>,
}

/// One transcript in the cache: which file it was (device and inode), how far it was read, a hash of the bytes
/// just before that (a file written over in place is read again from the start), its records, and the message
/// keys of the last ones (a message's next content block, written later, replaces its record).
#[derive(serde::Serialize, serde::Deserialize)]
struct IndexEntry {
    dev: u64,
    ino: u64,
    offset: u64,
    tail: u64,
    recs: Vec<IndexRec>,
    keys: Vec<(String, usize)>,
    changed: Vec<(String, i64)>,
    /// For the records kept with no cost (their price isn't the list's own, see `Rec::listed`), what it takes to
    /// work it out: which record, its 1-hour cache writes and what multiplies its price. Older versions had none.
    #[serde(default)]
    unpriced: Vec<(usize, u64, f64)>,
}

/// A record: time, model, input, output, cache read, cache write, cost (input, cache write, cache read, output; none
/// unless it is by the price list, see `Rec::listed`), and how many requests it stands for.
#[derive(serde::Serialize, serde::Deserialize)]
struct IndexRec(i64, String, u64, u64, u64, u64, Option<[f64; 4]>, u32);

impl IndexRec {
    fn of(r: &Rec) -> Self {
        IndexRec(r.ts, r.model.to_string(), r.input, r.output, r.cache_read, r.cache_write, r.cost.filter(|_| r.listed).map(|c| [c.input, c.cache_write, c.cache_read, c.output]), r.n)
    }

    fn rec(self, models: &mut HashMap<String, Arc<str>>) -> Rec {
        let IndexRec(ts, model, input, output, cache_read, cache_write, cost, n) = self;
        let model = models.entry(model.clone()).or_insert_with(|| Arc::from(model.as_str())).clone();
        let cost = cost.map(|[input, cache_write, cache_read, output]| Cost { input, cache_write, cache_read, output });
        Rec { ts, model, input, output, cache_read, cache_write, write_1h: 0, mult: 1.0, listed: cost.is_some(), cost, n }
    }
}

/// Writes a cache file whole or not at all (a temp file per process, then rename).
fn write_cache(path: &Path, json: &[u8]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, json).is_err() || std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// FNV-1a of the (up to) 64 bytes before `offset`.
fn tail_hash(path: &Path, offset: u64) -> Option<u64> {
    let start = offset.saturating_sub(64);
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = vec![0; (offset - start) as usize];
    file.read_exact(&mut buf).ok()?;
    Some(buf.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3)))
}

impl IndexEntry {
    fn of(path: &Path, f: &ClaudeFile) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).ok()?;
        let recs = f.recs.iter().map(IndexRec::of).collect();
        let from = f.recs.len().saturating_sub(64);
        let keys = f.ids.iter().filter(|(_, &i)| i >= from).map(|(k, &i)| (k.clone(), i)).collect();
        let unpriced = f.recs.iter().enumerate().filter(|(_, r)| !r.listed).map(|(i, r)| (i, r.write_1h, r.mult)).collect();
        Some(IndexEntry { dev: m.dev(), ino: m.ino(), offset: f.offset, tail: tail_hash(path, f.offset)?, recs, keys, changed: f.changed.clone(), unpriced })
    }

    /// The file as the cache has it, if it is still the same file, grown or not.
    fn restore(self, path: &Path, models: &mut HashMap<String, Arc<str>>) -> Option<ClaudeFile> {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).ok()?;
        if (m.dev(), m.ino()) != (self.dev, self.ino) || m.len() < self.offset || tail_hash(path, self.offset)? != self.tail {
            return None;
        }
        let mut recs: Vec<Rec> = self.recs.into_iter().map(|r| r.rec(models)).collect();
        // (Claude Code writes its cache for an hour, so without a note of it all of it counts as that.)
        for r in &mut recs {
            r.write_1h = r.cache_write;
        }
        for (i, write_1h, mult) in self.unpriced {
            if let Some(r) = recs.get_mut(i) {
                (r.write_1h, r.mult) = (write_1h, mult);
            }
        }
        for r in recs.iter_mut().filter(|r| r.cost.is_none()) {
            r.price();
        }
        let ids = self.keys.into_iter().filter(|(_, i)| *i < recs.len()).collect();
        Some(ClaudeFile { offset: self.offset, ids, recs, changed: self.changed, step: None })
    }
}

#[derive(Default)]
struct ClaudeScanner {
    files: HashMap<PathBuf, ClaudeFile>,
    models: HashMap<String, Arc<str>>,
    /// What the conversations shown by name are called and the folder they run in, and how long the transcript was then.
    names: HashMap<String, (u64, Option<String>, Option<String>)>,
    /// The cache (None: none), what it held for the files not seen yet, whether more was read since it was
    /// written, and when that was.
    index: Option<PathBuf>,
    cached: HashMap<PathBuf, IndexEntry>,
    dirty: bool,
    saved: Option<Instant>,
    /// How much of a file is read at once (0: 256 MiB): the memory a scan takes. A scan still reads each file to
    /// its end, so that `s-term usage` and a window's first numbers count all of a long conversation.
    chunk: u64,
}

/// What a transcript of Claude Code says its conversation is called (the name the user gave it, else the one it gave itself,
/// else the first line of the last prompt), and the name of the folder it runs in: from its end, where they are written
/// again and again.
fn conv_name(path: &Path, len: u64) -> (Option<String>, Option<String>) {
    const TAIL: u64 = 256 << 10;
    let mut buf = Vec::new();
    let read = std::fs::File::open(path).and_then(|mut f| {
        f.seek(SeekFrom::Start(len.saturating_sub(TAIL)))?;
        f.take(TAIL).read_to_end(&mut buf)
    });
    if read.is_err() {
        return (None, None);
    }
    let (mut own, mut given, mut asked, mut folder) = (None, None, None, None);
    let has = |l: &[u8], w: &[u8]| l.windows(w.len()).any(|x| x == w);
    for l in buf.split(|&b| b == b'\n').rev() {
        if own.is_some() && folder.is_some() {
            break;
        }
        // (Long lines, a tool's output, are only read for the folder.)
        let named = l.len() < 8192 && (has(l, b"-title\"") || has(l, b"\"last-prompt\"") || has(l, b"\"summary\""));
        if !named && (folder.is_some() || !has(l, b"\"cwd\":")) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(l) else { continue };
        let text = |k: &str| v[k].as_str().map(|s| s.lines().next().unwrap_or("").trim().to_string()).filter(|s| !s.is_empty());
        match v["type"].as_str() {
            Some("custom-title") => own = own.or(text("customTitle")),
            Some("ai-title") => given = given.or(text("aiTitle")),
            Some("summary") => given = given.or(text("summary")),
            Some("last-prompt") => asked = asked.or(text("lastPrompt")),
            _ => folder = folder.or(v["cwd"].as_str().and_then(|d| Path::new(d).file_name()).map(|n| n.to_string_lossy().into_owned())),
        }
    }
    (own.or(given).or(asked), folder)
}

fn find_jsonl(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && depth > 0 {
            find_jsonl(&p, depth - 1, out);
        } else if ft.is_file() && p.extension().is_some_and(|x| x == "jsonl") {
            out.push(p);
        }
    }
}

impl ClaudeScanner {
    fn root() -> PathBuf {
        std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home().join(".claude")).join("projects")
    }

    /// A scanner that starts from the cache at `index` (a damaged or older one counts as empty), if `trust`: the
    /// cache adds up old requests that only the ledger has by day, so with no ledger it reads them all again.
    fn with_index(index: PathBuf, trust: bool) -> Self {
        let cached = std::fs::read(&index).ok().filter(|_| trust).and_then(|b| serde_json::from_slice::<IndexFile>(&b).ok()).filter(|f| f.v == INDEX_VERSION);
        let cached = cached.map(|f| f.files.into_iter().map(|(k, v)| (PathBuf::from(k), v)).collect()).unwrap_or_default();
        ClaudeScanner { index: Some(index), cached, ..Default::default() }
    }

    /// Writes what was read to the cache, after adding up the records older than `FOLD_SECS`: at most once a
    /// minute unless `now_or_never`, and only when something new was read. Call it after the ledger has taken
    /// this round's days (adding up leaves them out of `daily_from`).
    fn save_index(&mut self, now: i64, now_or_never: bool) {
        let Some(path) = self.index.clone() else { return };
        if !self.dirty || (!now_or_never && self.saved.is_some_and(|t| t.elapsed() < Duration::from_secs(60))) {
            return;
        }
        let from = now - FOLD_SECS;
        let cutoff = from - (from + local_offset(from)).rem_euclid(86400);
        let mut files = HashMap::new();
        for (p, f) in &mut self.files {
            f.fold(cutoff);
            if let (Some(k), Some(e)) = (p.to_str(), IndexEntry::of(p, f)) {
                files.insert(k.to_string(), e);
            }
        }
        (self.saved, self.dirty) = (Some(Instant::now()), false);
        let Ok(json) = serde_json::to_vec(&IndexFile { v: INDEX_VERSION, files }) else { return };
        write_cache(&path, &json);
    }

    fn scan(&mut self, now: i64) -> bool {
        self.scan_in(&Self::root(), now)
    }

    fn scan_in(&mut self, root: &Path, now: i64) -> bool {
        if !root.is_dir() {
            return false;
        }

        let mut found = Vec::new();
        find_jsonl(root, 3, &mut found);
        let mut seen = HashSet::new();
        for p in found {
            if mtime_secs(&p).is_some_and(|t| t >= now - KEEP_SECS) {
                self.update(&p);
                seen.insert(p);
            }
        }
        let before = self.files.len();
        self.files.retain(|p, _| seen.contains(p));
        self.dirty |= self.files.len() != before;
        self.cached.clear();
        true
    }

    fn update(&mut self, path: &Path) {
        if !self.files.contains_key(path) {
            if let Some(f) = self.cached.remove(path).and_then(|e| e.restore(path, &mut self.models)) {
                self.files.insert(path.to_path_buf(), f);
            }
        }
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let f = self.files.entry(path.to_path_buf()).or_insert_with(|| ClaudeFile { offset: 0, ids: HashMap::new(), recs: Vec::new(), changed: Vec::new(), step: None });
        if len < f.offset {
            *f = ClaudeFile { offset: 0, ids: HashMap::new(), recs: Vec::new(), changed: Vec::new(), step: None };
        }
        self.dirty |= len != f.offset;
        if len == f.offset {
            return;
        }
        let Ok(mut file) = std::fs::File::open(path) else { return };
        if file.seek(SeekFrom::Start(f.offset)).is_err() {
            return;
        }
        let chunk = if self.chunk == 0 { 256 << 20 } else { self.chunk };
        let mut buf = Vec::new();
        loop {
            buf.clear();
            if (&mut file).take(chunk).read_to_end(&mut buf).is_err() {
                return;
            }
            // Only consume complete lines; a half-written last line is read next time.
            let Some(end) = buf.iter().rposition(|&b| b == b'\n') else { return };
            for line in buf[..end].split(|&b| b == b'\n') {
                Self::line(&mut self.models, f, line);
            }
            f.offset += end as u64 + 1;
            if (buf.len() as u64) < chunk || file.seek(SeekFrom::Start(f.offset)).is_err() {
                return;
            }
        }
    }

    fn line(models: &mut HashMap<String, Arc<str>>, f: &mut ClaudeFile, line: &[u8]) {
        if !line.windows(8).any(|w| w == b"\"usage\":") {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        if v["type"] != "assistant" {
            return;
        }
        let msg = &v["message"];
        let Some(model) = msg["model"].as_str().filter(|m| !m.starts_with('<')) else { return };
        let u = &msg["usage"];
        let g = |k: &str| u[k].as_u64().unwrap_or(0);
        let model = models.entry(model.to_string()).or_insert_with(|| Arc::from(model)).clone();
        let rec = Rec {
            ts: v["timestamp"].as_str().and_then(parse_ts).unwrap_or(0),
            model,
            input: g("input_tokens"),
            output: g("output_tokens"),
            cache_read: g("cache_read_input_tokens"),
            cache_write: g("cache_creation_input_tokens"),
            write_1h: 0,
            mult: 1.0,
            cost: None,
            listed: false,
            n: 1,
        };
        // Claude Code writes its prompt cache for an hour, which costs more than 5 minutes; fast mode and
        // US-only inference cost more too.
        let mult = if u["speed"] == "fast" { pricing::FAST } else { 1.0 } * if u["inference_geo"] == "us" { pricing::US_ONLY } else { 1.0 };
        let rec = rec.priced(u["cache_creation"]["ephemeral_1h_input_tokens"].as_u64().unwrap_or(0), mult);
        // A message is logged once per content block with the same usage: keep one (the latest).
        // The files it changes (a message's blocks come on lines of their own; the same file again moves last).
        for c in msg["content"].as_array().into_iter().flatten().filter(|c| c["type"] == "tool_use") {
            let name = c["name"].as_str().unwrap_or("");
            let path = &c["input"][if name == "NotebookEdit" { "notebook_path" } else { "file_path" }];
            if let (true, Some(path)) = (["Edit", "Write", "MultiEdit", "NotebookEdit"].contains(&name), path.as_str()) {
                changed_file(&mut f.changed, path.to_string(), rec.ts);
            }
            if let Some(said) = step(name, &c["input"]) {
                f.step = Some((said, rec.ts));
            }
        }
        let key = format!("{}:{}", msg["id"].as_str().unwrap_or(""), v["requestId"].as_str().unwrap_or(""));
        match f.ids.get(&key) {
            Some(&i) => f.recs[i] = rec,
            None => {
                f.ids.insert(key, f.recs.len());
                f.recs.push(rec);
            }
        }
    }

    /// Claude Code's project folder name for a cwd.
    fn project_dir(cwd: &Path) -> String {
        cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
    }

    /// The conversation a transcript is of: its own name, or for a subagent's (`<id>/subagents/*.jsonl`) that of the one that
    /// started it.
    fn conv_of(p: &Path) -> String {
        let sub = p.parent().filter(|d| d.file_name().is_some_and(|n| n == "subagents")).and_then(|d| d.parent()).and_then(|d| d.file_name());
        sub.or(p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The conversations that cost most in each window, by name.
    fn spent(&mut self, now: i64) -> HashMap<Window, Vec<Spent>> {
        let mut out: HashMap<Window, Vec<Spent>> = Window::ALL.into_iter().map(|w| (w, spent("claude", self.files.iter().map(|(p, f)| (Self::conv_of(p), f.recs.as_slice())), w.since(now)))).collect();
        for s in out.values_mut().flatten() {
            let Some(p) = self.files.keys().find(|p| p.file_stem().is_some_and(|n| n.to_string_lossy() == s.id)) else { continue };
            let len = std::fs::metadata(p).map_or(0, |m| m.len());
            let known = self.names.entry(s.id.clone()).or_default();
            if known.0 != len {
                let (title, folder) = conv_name(p, len);
                *known = (len, title.or(known.1.take()), folder.or(known.2.take()));
            }
            (s.title, s.folder) = (known.1.clone().unwrap_or_default(), known.2.clone().unwrap_or_default());
        }
        out
    }

    fn stats(&self, now: i64, focus: Option<&Path>, status: &HashMap<String, (i64, Value)>) -> ToolStats {
        let mut st = tool_stats(self.files.values().map(|f| f.recs.as_slice()), now);
        let want = focus.map(Self::project_dir);
        // Live session: newest active one in the focused folder, else the newest active anywhere.
        let mut best: Option<(&PathBuf, &ClaudeFile, i64, bool)> = None;
        for (p, f) in &self.files {
            if p.parent().and_then(|d| d.file_name()).is_some_and(|n| n == "subagents") {
                continue;
            }
            let Some(last) = f.recs.iter().map(|r| r.ts).max() else { continue };
            if last < now - LIVE_SECS {
                continue;
            }
            let here = want.as_deref().is_some_and(|w| p.parent().and_then(|d| d.file_name()).is_some_and(|n| n == w));
            if best.is_none_or(|(_, _, t, h)| (here, last) > (h, t)) {
                best = Some((p, f, last, here));
            }
        }
        if let Some((p, f, _, here)) = best {
            let session_id = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let sl = status.get(&session_id).filter(|(t, _)| *t >= now - STATUS_FRESH_SECS);
            let label = sl
                .and_then(|(_, v)| v["workspace"]["current_dir"].as_str().or(v["cwd"].as_str()))
                .and_then(|d| Path::new(d).file_name().map(|n| n.to_string_lossy().into_owned()))
                .or_else(|| focus.filter(|_| here).and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            st.live = Self::live(f, sl, label, here);
        }
        st
    }

    /// A session's last reply: its model and context, with the window size from its status line.
    /// The status line's percentage is used only if it was written after that reply and measured
    /// something: a resumed session's first one reports 0% before its first request.
    fn live(f: &ClaudeFile, sl: Option<&(i64, Value)>, label: String, here: bool) -> Option<Live> {
        let latest = f.recs.iter().max_by_key(|r| r.ts)?;
        let cw = sl.map(|(_, v)| &v["context_window"]);
        let measured = cw.is_some_and(|c| ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"].iter().any(|k| c["current_usage"][k].as_u64().unwrap_or(0) > 0));
        let current = measured && sl.is_some_and(|(t, _)| *t >= latest.ts - 60);
        Some(Live {
            label,
            model: latest.model.clone(),
            context_tokens: latest.context(),
            context_size: cw.and_then(|c| c["context_window_size"].as_u64()),
            context_pct: cw.filter(|_| current).and_then(|c| c["used_percentage"].as_f64()).map(|x| x as f32),
            last_ts: latest.ts,
            requests: f.recs.iter().map(|r| r.n).sum(),
            totals: aggregate(f.recs.iter()),
            here,
            changed: f.changed.iter().rev().map(|(p, _)| p.clone()).collect(),
            changed_at: f.changed.iter().rev().map(|(_, t)| *t).collect(),
            step: f.step.clone(),
        })
    }

    /// Session `id` (a transcript's file name), with its status line of any age: an idle session's
    /// last one still has its window size.
    fn session(&self, id: &str, status: &HashMap<String, (i64, Value)>) -> Option<Live> {
        let (path, f) = self.files.iter().find(|(p, _)| p.file_stem().is_some_and(|s| s == id) && !p.parent().and_then(|d| d.file_name()).is_some_and(|n| n == "subagents"))?;
        let mut live = Self::live(f, status.get(id), String::new(), false)?;
        // What its subagents (`<id>/subagents/*.jsonl` beside it) changed counts as its own.
        let subs = path.with_extension("").join("subagents");
        let mut changed: Vec<&(String, i64)> = self.files.iter().filter(|(p, _)| p.parent() == Some(subs.as_path())).flat_map(|(_, s)| s.changed.iter()).chain(f.changed.iter()).collect();
        if changed.len() > f.changed.len() {
            changed.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
            let mut seen = HashSet::new();
            (live.changed, live.changed_at) = changed.into_iter().filter(|(p, _)| seen.insert(p.as_str())).take(MAX_CHANGED).cloned().unzip();
        }
        Some(live)
    }
}

/// Every saved status-line JSON by session id, with its file time; the plan limits from all of
/// them; and whether any exist.
fn read_status_files(now: i64) -> (HashMap<String, (i64, Value)>, Option<Limits>, bool) {
    let mut map = HashMap::new();
    let mut reports: Vec<(i64, i64, Value)> = Vec::new();
    let mut any = false;
    if let Ok(rd) = std::fs::read_dir(status_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            any = true;
            let Some(t) = mtime_secs(&p) else { continue };
            if t < now - KEEP_SECS {
                let _ = std::fs::remove_file(&p);
                continue;
            }
            let Ok(v) = std::fs::read(&p).map_err(|_| ()).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|_| ())) else { continue };
            if !v["rate_limits"].is_null() {
                let read_at = v[LIMITS_AT].as_i64().map_or(t, |r| r.min(t));
                reports.push((read_at, t, v["rate_limits"].clone()));
            }
            if let Some(id) = v["session_id"].as_str() {
                map.insert(id.to_string(), (t, v));
            }
        }
    }
    (map, merge_limits(&reports), any)
}

/// Plan limits from every saved status line, as (time of the reading, file time, `rate_limits`). Each Claude Code
/// session reports the limits from its own last reply, so an idle session rewrites an old reading long
/// after it was true; `s-term statusline` keeps the time each session's reading last changed
/// (`LIMITS_AT`), and the newest reading wins. It can be lower than an older one: a quota can be reset
/// early without its reset time changing. A limit the newest reading leaves out isn't shown at all.
/// Files without a reading time only have their file time, so a newer window (by reset time) still
/// wins over an older one, whatever their times say. `updated` is the last time a status line showed
/// the readings used (a reading that stays the same is still current).
fn merge_limits(reports: &[(i64, i64, Value)]) -> Option<Limits> {
    let lim = |w: &Value| Some(Limit { pct: w["used_percentage"].as_f64()? as f32, resets_at: w["resets_at"].as_i64().or_else(|| w["resets_at"].as_f64().map(|x| x as i64)) });
    let has = |v: &Value, key: &str| lim(&v[key]).is_some();
    // A session before its first reply has no limits to report: it says nothing about them.
    let newest = reports.iter().filter(|(_, _, v)| has(v, "five_hour") || has(v, "seven_day")).max_by_key(|(t, _, _)| *t)?;
    let pick = |key: &str| -> Option<(Limit, i64)> {
        if !has(&newest.2, key) {
            return None;
        }
        let all: Vec<(Limit, i64)> = reports.iter().filter_map(|(t, _, v)| lim(&v[key]).map(|l| (l, *t))).collect();
        let last = all.iter().filter_map(|(l, _)| l.resets_at).max();
        // Reset times of one window can differ by a few seconds between replies.
        let current = all.into_iter().filter(|(l, _)| last.is_none_or(|m| l.resets_at.is_some_and(|r| r >= m - 600)));
        // The newest reading; of two at the same second, the higher.
        current.max_by(|a, b| a.1.cmp(&b.1).then(a.0.pct.total_cmp(&b.0.pct)))
    };
    let (five, week) = (pick("five_hour"), pick("seven_day"));
    let read = five.map(|f| f.1).max(week.map(|w| w.1))?;
    let (five_hour, seven_day) = (five.map(|f| f.0), week.map(|w| w.0));
    let same = |v: &Value| [("five_hour", five_hour), ("seven_day", seven_day)].iter().all(|(k, l)| lim(&v[*k]).map(|x| x.pct) == l.map(|l| l.pct));
    let updated = reports.iter().filter(|(_, _, v)| same(v)).map(|(_, seen, _)| *seen).max().unwrap_or(read).max(read);
    Some(Limits { five_hour, seven_day, updated })
}

/// The key `s-term statusline` adds to each saved status line: when that session's `rate_limits` last
/// changed, in Unix seconds.
const LIMITS_AT: &str = "s_term_limits_at";

/// When the reading in `limits` was taken, given the session's previous saved status line (with its
/// file time): `now` if the limits changed (or there is no earlier one), else the time the earlier one
/// had. Claude Code repeats a session's last reading whenever it redraws the status line, so an
/// unchanged reading is as old as the reply it came from.
fn limits_read_at(previous: Option<(&Value, i64)>, limits: &Value, now: i64) -> i64 {
    match previous {
        Some((p, file_time)) if p["rate_limits"] == *limits => p[LIMITS_AT].as_i64().unwrap_or(file_time).min(now),
        _ => now,
    }
}

// -------------------------------------------------------------------------------- Antigravity CLI

/// Just enough protobuf to walk fields of known messages.
mod pb {
    pub enum V<'a> {
        Int(u64),
        Bytes(&'a [u8]),
    }

    fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut r = 0u64;
        for s in (0..64).step_by(7) {
            let x = *b.get(*i)?;
            *i += 1;
            r |= ((x & 0x7f) as u64) << s;
            if x < 0x80 {
                return Some(r);
            }
        }
        None
    }

    pub fn fields(b: &[u8]) -> Vec<(u64, V<'_>)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            let Some(key) = varint(b, &mut i) else { break };
            let (f, w) = (key >> 3, key & 7);
            match w {
                0 => match varint(b, &mut i) {
                    Some(v) => out.push((f, V::Int(v))),
                    None => break,
                },
                2 => {
                    let Some(n) = varint(b, &mut i) else { break };
                    let Some(s) = b.get(i..i + n as usize) else { break };
                    i += n as usize;
                    out.push((f, V::Bytes(s)));
                }
                1 => i += 8,
                5 => i += 4,
                _ => break,
            }
        }
        out
    }

    pub fn int(b: &[u8], f: u64) -> Option<u64> {
        fields(b).into_iter().find_map(|(k, v)| match v {
            V::Int(x) if k == f => Some(x),
            _ => None,
        })
    }

    pub fn msg(b: &[u8], f: u64) -> Option<&[u8]> {
        fields(b).into_iter().find_map(|(k, v)| match v {
            V::Bytes(x) if k == f => Some(x),
            _ => None,
        })
    }
}

struct AgyConv {
    /// `db_stamp` when it was read.
    stamp: [u64; 6],
    recs: Vec<Rec>,
    /// Antigravity's own view of the context at the last generation: (tokens used, window size).
    context: Option<(u64, u64)>,
}

#[derive(Default)]
struct AgyScanner {
    convs: HashMap<PathBuf, AgyConv>,
    models: HashMap<String, Arc<str>>,
    /// conversation id -> (title, workspace uris)
    meta: HashMap<String, (String, String)>,
    meta_stamp: Option<i64>,
    /// Where the conversations' records are kept between runs (`usage-agy.json`; none: nowhere), the ones it had
    /// that this run hasn't looked at yet, whether `convs` changed since the last save, and when that was.
    cache: Option<PathBuf>,
    cached: HashMap<PathBuf, AgyConv>,
    dirty: bool,
    saved: Option<Instant>,
}

/// The Antigravity cache: each conversation database's stamp, records and context, by path.
#[derive(serde::Serialize, serde::Deserialize)]
struct AgyCacheFile {
    v: u32,
    files: HashMap<String, AgyCacheEntry>,
}

/// One database in the cache: its stamp, its records and Antigravity's context (used, window).
type AgyCacheEntry = ([u64; 6], Vec<IndexRec>, Option<(u64, u64)>);

const AGY_CACHE_VERSION: u32 = 1;

fn agy_cache_path() -> PathBuf {
    index_path().with_file_name("usage-agy.json")
}

/// A database's stamp: its and its write-ahead log's modification time (ns) and size, SQLite's change counter
/// (header bytes 24..28, which each commit outside WAL mode bumps) and the log's salt (bytes 16..20, new each
/// time the log starts over), so a change shows even when a coarse clock keeps the time and pages the size.
/// 0 for a file that isn't there.
fn db_stamp(p: &Path) -> [u64; 6] {
    use std::io::Read;
    let m = |p: &Path, at: usize| -> [u64; 3] {
        let Ok(f) = std::fs::File::open(p) else { return [0; 3] };
        let meta = f.metadata().ok();
        let time = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
        let mut head = Vec::new();
        let _ = f.take(32).read_to_end(&mut head);
        let word = head.get(at..at + 4).map_or(0, |w| u32::from_be_bytes([w[0], w[1], w[2], w[3]]) as u64);
        [time, meta.map_or(0, |m| m.len()), word]
    };
    let ([a, b, c], [d, e, f]) = (m(p, 24), m(&p.with_extension("db-wal"), 16));
    [a, b, c, d, e, f]
}

impl AgyScanner {
    fn root() -> PathBuf {
        home().join(".gemini/antigravity-cli")
    }

    fn open(p: &Path) -> Option<rusqlite::Connection> {
        use rusqlite::OpenFlags;
        let c = rusqlite::Connection::open_with_flags(p, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
        let _ = c.busy_timeout(Duration::from_millis(250));
        Some(c)
    }

    fn intern(&mut self, s: &str) -> Arc<str> {
        self.models.entry(s.to_string()).or_insert_with(|| Arc::from(s)).clone()
    }

    fn load(&mut self, path: &Path) -> Option<AgyConv> {
        let c = Self::open(path)?;
        // Model enum -> name, learned from the generation requests.
        let mut names: HashMap<u64, String> = HashMap::new();
        let mut fallback = None;
        let mut context = None;
        {
            let mut st = c.prepare("select data from gen_metadata order by idx").ok()?;
            let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0)).ok()?;
            for data in rows.flatten() {
                let name = pb::msg(&data, 3).and_then(|req| pb::msg(req, 28)).and_then(|s| std::str::from_utf8(s).ok()).map(String::from);
                let id = pb::msg(&data, 1).and_then(|m| pb::msg(m, 4)).and_then(|u| pb::int(u, 1));
                if let (Some(id), Some(n)) = (id, &name) {
                    names.insert(id, n.clone());
                }
                if name.is_some() {
                    fallback = name;
                }
                // chat_model.chat_start_metadata.context_window_metadata: 1 estimated_tokens_used, 4 max_context_tokens.
                if let Some(cw) = pb::msg(&data, 1).and_then(|m| pb::msg(m, 9)).and_then(|s| pb::msg(s, 10)) {
                    if let (Some(used), Some(max)) = (pb::int(cw, 1), pb::int(cw, 4).filter(|m| *m > 0)) {
                        context = Some((used, max));
                    }
                }
            }
        }
        let mut st = c.prepare("select metadata from steps order by idx").ok()?;
        let rows = st.query_map([], |r| r.get::<_, Option<Vec<u8>>>(0)).ok()?;
        let mut raw = Vec::new();
        for data in rows.flatten().flatten() {
            let Some(u) = pb::msg(&data, 9) else { continue };
            let ts = pb::msg(&data, 1).and_then(|t| pb::int(t, 1)).unwrap_or(0) as i64;
            let g = |f| pb::int(u, f).unwrap_or(0);
            let name = pb::int(u, 1).and_then(|id| names.get(&id).cloned()).or_else(|| fallback.clone()).unwrap_or_else(|| "gemini".into());
            raw.push((ts, name, g(2), g(3), g(5), g(4)));
        }
        let recs = raw.into_iter().map(|(ts, name, input, output, cache_read, cache_write)| Rec { ts, model: self.intern(&name), input, output, cache_read, cache_write, write_1h: 0, mult: 1.0, cost: None, listed: false, n: 1 }.priced(0, 1.0)).collect();
        Some(AgyConv { stamp: [0; 6], recs, context })
    }

    /// A scanner that starts from what `cache` holds: a database whose stamp is the one there isn't read again.
    fn with_cache(cache: PathBuf) -> Self {
        let mut s = Self::default();
        let file = std::fs::read(&cache).ok().and_then(|b| serde_json::from_slice::<AgyCacheFile>(&b).ok()).filter(|f| f.v == AGY_CACHE_VERSION);
        for (p, (stamp, recs, context)) in file.map(|f| f.files).unwrap_or_default() {
            let mut recs: Vec<Rec> = recs.into_iter().map(|r| r.rec(&mut s.models)).collect();
            for r in recs.iter_mut().filter(|r| r.cost.is_none()) {
                r.price();
            }
            s.cached.insert(PathBuf::from(p), AgyConv { stamp, recs, context });
        }
        s.cache = Some(cache);
        s
    }

    /// Writes the cache if the conversations changed, at most once a minute unless `now_or_never`.
    fn save_cache(&mut self, now_or_never: bool) {
        let Some(path) = self.cache.clone() else { return };
        if !self.dirty || (!now_or_never && self.saved.is_some_and(|t| t.elapsed() < Duration::from_secs(60))) {
            return;
        }
        (self.saved, self.dirty) = (Some(Instant::now()), false);
        let files = self.convs.iter().filter_map(|(p, c)| Some((p.to_str()?.to_string(), (c.stamp, c.recs.iter().map(IndexRec::of).collect(), c.context)))).collect();
        let Ok(json) = serde_json::to_vec(&AgyCacheFile { v: AGY_CACHE_VERSION, files }) else { return };
        write_cache(&path, &json);
    }

    fn scan(&mut self, now: i64) -> bool {
        self.scan_in(&Self::root(), now)
    }

    fn scan_in(&mut self, root: &Path, now: i64) -> bool {
        if !root.is_dir() {
            return false;
        }
        let dir = root.join("conversations");
        let mut seen = HashSet::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_none_or(|x| x != "db") {
                    continue;
                }
                let wal = p.with_extension("db-wal");
                if mtime_secs(&p).max(mtime_secs(&wal)).is_none_or(|t| t < now - KEEP_SECS) {
                    continue;
                }
                seen.insert(p.clone());
                let stamp = db_stamp(&p);
                if self.convs.get(&p).is_some_and(|c| c.stamp == stamp) {
                    continue;
                }
                if let Some(c) = self.cached.remove(&p).filter(|c| c.stamp == stamp) {
                    self.convs.insert(p, c);
                    continue;
                }
                self.dirty = true;
                if let Some(conv) = self.load(&p) {
                    self.convs.insert(p, AgyConv { stamp, ..conv });
                } else {
                    self.convs.remove(&p);
                }
            }
        }
        let before = self.convs.len();
        self.convs.retain(|p, _| seen.contains(p));
        // Entries the cache had for databases that are gone go at the next save.
        self.dirty |= self.convs.len() != before || !self.cached.is_empty();
        self.cached.clear();

        let sdb = root.join("conversation_summaries.db");
        let stamp = mtime_secs(&sdb).max(mtime_secs(&sdb.with_extension("db-wal")));
        if stamp != self.meta_stamp {
            self.meta_stamp = stamp;
            if let Some(c) = Self::open(&sdb) {
                if let Ok(mut st) = c.prepare("select conversation_id, title, workspace_uris from conversation_summaries") {
                    if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))) {
                        self.meta = rows.flatten().map(|(id, t, w)| (id, (t, w))).collect();
                    }
                }
            }
        }
        true
    }

    fn stats(&self, now: i64, focus: Option<&Path>) -> ToolStats {
        let mut st = tool_stats(self.convs.values().map(|c| c.recs.as_slice()), now);
        let id = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        for w in Window::ALL {
            let mut v = spent("agy", self.convs.iter().map(|(p, c)| (id(p), c.recs.as_slice())), w.since(now));
            for s in &mut v {
                s.title = self.meta.get(&s.id).map(|(t, _)| t.clone()).unwrap_or_default();
            }
            st.spent.insert(w, v);
        }
        let focus_s = focus.map(|f| f.to_string_lossy().into_owned());
        let mut best: Option<(&PathBuf, &AgyConv, i64, bool)> = None;
        for (p, c) in &self.convs {
            let Some(last) = c.recs.iter().map(|r| r.ts).max() else { continue };
            if last < now - LIVE_SECS {
                continue;
            }
            let id = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let here = focus_s.as_ref().is_some_and(|f| self.meta.get(&id).is_some_and(|(_, w)| w.contains(f.as_str())));
            if best.is_none_or(|(_, _, t, h)| (here, last) > (h, t)) {
                best = Some((p, c, last, here));
            }
        }
        if let Some((p, c, _, here)) = best {
            let id = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            st.live = self.live(&id, c, here);
        }
        st
    }

    /// Conversation `id`'s last step; labeled with its title.
    fn live(&self, id: &str, c: &AgyConv, here: bool) -> Option<Live> {
        let latest = c.recs.iter().max_by_key(|r| r.ts)?;
        let label = self.meta.get(id).map(|(t, _)| t.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| "conversation".into());
        Some(Live {
            label,
            model: latest.model.clone(),
            // Antigravity's own count against its window (what it compacts by), else the last request's input.
            context_tokens: c.context.map_or(latest.context(), |(used, _)| used),
            context_size: c.context.map(|(_, max)| max),
            context_pct: None,
            last_ts: latest.ts,
            requests: c.recs.len() as u32,
            totals: aggregate(c.recs.iter()),
            here,
            changed: Vec::new(),
            changed_at: Vec::new(),
            step: None,
        })
    }

    /// Conversation `id` (its database's file name).
    fn session(&self, id: &str) -> Option<Live> {
        let c = self.convs.get(&Self::root().join("conversations").join(format!("{id}.db")))?;
        self.live(id, c, false)
    }
}

/// Whether Antigravity answers when it is asked for its quota.
#[derive(Clone, PartialEq, Debug, Default)]
pub enum AgyLogin {
    /// Not asked yet.
    #[default]
    Unknown,
    In,
    /// It wanted a sign-in, or said nothing at all.
    Out,
    /// It ended without the quota, and this is what it said (its first line).
    Failed(String),
}

/// Polls Antigravity's plan quota by running `agy -p /usage --output-format json`: the CLI's own report, so S-term
/// never touches its login. Every minute while `agy` runs in a pane (right away when it starts), every 10 minutes
/// otherwise. The child runs in the background, shut in (`shut_in`: without a login `agy` opens a browser to sign in),
/// and is checked on each usage refresh; `--log-file /dev/null` keeps it from leaving a log behind every time. Once it
/// ends with no quota it isn't asked again until the user runs `agy` in a pane or asks for it (`Usage::retry_agy`).
#[derive(Default)]
struct AgyQuotaPoll {
    run: Option<Run>,
    last: Option<Instant>,
    was_in_pane: bool,
    login: AgyLogin,
    quota: Option<Arc<AgyQuota>>,
}

impl AgyQuotaPoll {
    const RUNNING_EVERY: Duration = Duration::from_secs(60);
    const IDLE_EVERY: Duration = Duration::from_secs(600);
    const TIMEOUT: Duration = Duration::from_secs(20);

    fn tick(&mut self, enabled: bool, in_pane: bool, retry: bool) {
        if let Some(said) = self.run.as_mut().and_then(|r| r.step(Self::TIMEOUT)) {
            self.run = None;
            self.take(&said, now_secs());
        }
        let started = in_pane && !self.was_in_pane;
        self.was_in_pane = in_pane;
        if started && self.stopped() {
            // This may be the `agy` the user signs in with: let it be for a minute.
            self.last = Some(Instant::now());
        }
        if enabled && self.run.is_none() && (retry || self.due(in_pane, started, self.last.map(|t| t.elapsed()))) {
            self.last = Some(Instant::now());
            self.run = agy_usage().and_then(Run::start);
        }
    }

    fn stopped(&self) -> bool {
        matches!(self.login, AgyLogin::Out | AgyLogin::Failed(_))
    }

    fn due(&self, in_pane: bool, started: bool, since: Option<Duration>) -> bool {
        let after = |every: Duration| since.is_none_or(|t| t >= every);
        if self.stopped() {
            return in_pane && after(Self::RUNNING_EVERY);
        }
        started || after(if in_pane { Self::RUNNING_EVERY } else { Self::IDLE_EVERY })
    }

    /// Takes in what a run said.
    fn take(&mut self, said: &str, now: i64) {
        if let Some(q) = parse_agy_quota(said, now) {
            (self.quota, self.login) = (Some(Arc::new(q)), AgyLogin::In);
            return;
        }
        let login = no_quota(said);
        // One that has answered before is signed in: without a word about signing in, this was the network.
        if self.login != AgyLogin::In || login == AgyLogin::Out && !said.trim().is_empty() {
            self.login = login;
        }
    }
}

/// What a run that gave no quota says of the login.
fn no_quota(said: &str) -> AgyLogin {
    let l = said.to_lowercase();
    let asks = ["accounts.google.", "oauth", "sign in", "sign-in", "signin", "log in", "logged in", "login", "unauthenticated", "not authenticated", "authentication required", "authenticate with"];
    // An error told as JSON says it in one of these.
    let v: Value = serde_json::from_str(said.trim()).unwrap_or_default();
    let error = [&v["error"]["message"], &v["error"], &v["message"]].into_iter().find_map(|e| e.as_str());
    match error.unwrap_or(said).lines().map(str::trim).find(|l| !l.is_empty()) {
        Some(first) if !asks.iter().any(|a| l.contains(a)) => AgyLogin::Failed(first.chars().filter(|c| !c.is_control()).take(120).collect()),
        _ => AgyLogin::Out,
    }
}

/// A program running in the background with nobody to talk to: in a session of its own (no terminal to ask in), its
/// output gathered as it comes.
struct Run {
    child: Child,
    since: Instant,
    out: Vec<u8>,
    err: Vec<u8>,
}

impl Run {
    fn start(mut cmd: Command) -> Option<Self> {
        use std::os::unix::process::CommandExt;
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // SAFETY: setsid and prctl are async-signal-safe. (The thread that starts it lives as long as S-term, and with
        // S-term gone there would be nobody to end a run that waits forever.)
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong);
                Ok(())
            });
        }
        let child = cmd.spawn().ok()?;
        Some(Run { child, since: Instant::now(), out: Vec::new(), err: Vec::new() })
    }

    /// What it said, once it has ended or run for `limit` (then it and all it started are killed). Its output, or its
    /// errors when it had none. None while it runs.
    fn step(&mut self, limit: Duration) -> Option<String> {
        let ended = !matches!(self.child.try_wait(), Ok(None));
        if !ended && self.since.elapsed() <= limit {
            self.gather();
            return None;
        }
        if !ended {
            self.kill();
        }
        self.gather();
        let said = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        Some(if self.out.trim_ascii().is_empty() { said(&self.err) } else { said(&self.out) })
    }

    /// Reads what there is to read, without waiting: something it started may keep the pipes open after it.
    fn gather(&mut self) {
        use std::os::fd::AsRawFd;
        fn drain(from: &mut (impl Read + AsRawFd), into: &mut Vec<u8>) {
            // SAFETY: fcntl on a descriptor this process owns.
            unsafe {
                let fd = from.as_raw_fd();
                libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
            }
            // (What came before it would block is kept.)
            let _ = from.take(1 << 20).read_to_end(into);
        }
        if let Some(o) = &mut self.child.stdout {
            drain(o, &mut self.out);
        }
        if let Some(e) = &mut self.child.stderr {
            drain(e, &mut self.err);
        }
    }

    fn kill(&mut self) {
        // SAFETY: the group is the child's own (`setsid`), and the child hasn't been waited for yet.
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.kill();
        }
    }
}

/// `agy -p /usage --output-format json`, shut in. None without `agy`, or when it can't be shut in.
fn agy_usage() -> Option<Command> {
    // A desktop launch may not have ~/.local/bin (where agy installs itself) on PATH.
    let paths = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
    let bin = paths.into_iter().chain([home().join(".local/bin")]).map(|d| d.join("agy")).find(|p| p.is_file())?;
    let mut cmd = Command::new(bin);
    cmd.args(["-p", "/usage", "--output-format", "json", "--log-file", "/dev/null"]).current_dir(std::env::temp_dir());
    shut_in(&mut cmd, &index_path().with_file_name("no-browser"))?;
    Some(cmd)
}

/// What programs open a web page with: a page's own opener, the desktop's, or a browser by name. (`gdbus` and
/// `dbus-send` can ask the desktop to.)
const OPENERS: [&str; 28] = [
    "xdg-open", "gio", "gnome-open", "gvfs-open", "kde-open", "kde-open5", "kfmclient", "exo-open", "open", "wslview", "gdbus", "dbus-send", "busctl", "flatpak", "snap",
    "sensible-browser", "x-www-browser", "www-browser", "firefox", "google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "brave-browser", "microsoft-edge", "epiphany", "vivaldi", "opera",
];

/// Makes `cmd` unable to open a window: it has no display, and the programs that open web pages are, for it, ones in
/// `dir` that only fail (links to `false`, made here). D-Bus stays: its login may be in the keyring. None when `dir`
/// can't be made so: then it must not run.
fn shut_in(cmd: &mut Command, dir: &Path) -> Option<()> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let fails = std::env::split_paths(&path).chain([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).map(|d| d.join("false")).find(|p| p.is_absolute() && p.is_file())?;
    std::fs::create_dir_all(dir).ok()?;
    for name in OPENERS {
        let link = dir.join(name);
        if std::fs::read_link(&link).ok().as_ref() != Some(&fails) {
            let _ = std::fs::remove_file(&link);
            let _ = std::os::unix::fs::symlink(&fails, &link);
            // (Another window may have made it in between.)
            if std::fs::read_link(&link).ok().as_ref() != Some(&fails) {
                return None;
            }
        }
    }
    let path = std::env::join_paths([dir.to_path_buf()].into_iter().chain(std::env::split_paths(&path))).ok()?;
    cmd.env("PATH", path).env("BROWSER", dir.join("xdg-open"));
    for var in ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
        cmd.env_remove(var);
    }
    Some(())
}

/// Reads `agy -p /usage --output-format json`: `command.data.groups[]`, each with a `description`
/// listing its models and `buckets` with a `window` ("5h" / "weekly"), `remaining_fraction` and
/// `reset_time`.
fn parse_agy_quota(out: &str, now: i64) -> Option<AgyQuota> {
    let v: Value = serde_json::from_str(out.trim()).ok()?;
    let groups = v["command"]["data"]["groups"].as_array()?;
    let groups: Vec<QuotaGroup> = groups
        .iter()
        .filter_map(|g| {
            let desc = g["description"].as_str().unwrap_or("");
            let models = desc.rsplit(':').next().unwrap_or("").split(',').map(model_key).filter(|k| !k.is_empty()).collect();
            let mut q = QuotaGroup { name: g["name"].as_str()?.to_string(), models, five_hour: None, weekly: None };
            for b in g["buckets"].as_array()? {
                if b["disabled"].as_bool() == Some(true) {
                    continue;
                }
                // A bucket with nothing left may leave out a zero fraction.
                let Some(left) = b["remaining_fraction"].as_f64().or_else(|| b.get("remaining_amount").is_none().then_some(0.0)) else { continue };
                // An untouched bucket's reset time is just its window from now: leave it out.
                let resets_at = b["reset_time"].as_str().and_then(parse_ts).filter(|_| left < 1.0);
                let l = Limit { pct: ((1.0 - left) * 100.0).clamp(0.0, 100.0) as f32, resets_at };
                match b["window"].as_str().unwrap_or("") {
                    "5h" => q.five_hour = Some(l),
                    "weekly" => q.weekly = Some(l),
                    _ => {}
                }
            }
            (q.five_hour.is_some() || q.weekly.is_some()).then_some(q)
        })
        .collect();
    (!groups.is_empty()).then_some(AgyQuota { groups, updated: now })
}

// ------------------------------------------------------------------------------------------- Codex

/// One Codex rollout file (`~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`).
/// A tool call of Claude Code's as its row in the roster says it: "Editing model.py", what the agent itself says a command is
/// for, "Searching for scale_factor". None for the tools that aren't a step of the work (its own list of things to do).
fn step(tool: &str, input: &Value) -> Option<String> {
    let of = |k: &str| input[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.lines().next().unwrap_or(s).chars().take(120).collect::<String>());
    let file = || of("file_path").or_else(|| of("notebook_path")).map(|p| p.rsplit('/').next().unwrap_or(&p).to_string());
    match tool {
        "Edit" | "MultiEdit" | "NotebookEdit" => file().map(|f| format!("Editing {f}")),
        "Write" => file().map(|f| format!("Writing {f}")),
        "Read" => file().map(|f| format!("Reading {f}")),
        "Bash" => of("description").or_else(|| of("command").map(|c| format!("Running {c}"))),
        "Grep" | "Glob" => of("pattern").map(|p| format!("Searching for {p}")),
        "WebSearch" => of("query").map(|q| format!("Searching the web for {q}")),
        "WebFetch" => of("url").map(|u| format!("Reading {}", u.split_once("://").map_or(u.as_str(), |(_, r)| r))),
        "Task" | "Agent" => of("description").map(|d| format!("With a subagent: {d}")),
        _ => tool.strip_prefix("mcp__").and_then(|t| t.rsplit("__").next()).map(|t| format!("Using {}", t.replace('_', " "))),
    }
}

/// Puts a file a session edited last in its list: the same file again moves there.
fn changed_file(list: &mut Vec<(String, i64)>, path: String, ts: i64) {
    list.retain(|(p, _)| *p != path);
    list.push((path, ts));
    if list.len() > MAX_CHANGED {
        list.remove(0);
    }
}

/// The files a patch in Codex's format names (`*** Update File: src/a.rs`), wherever in `v` it is: the tool's input, or
/// one argument of a shell command, which comes as JSON in a string.
fn patched(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) if s.contains("*** Begin Patch") => match serde_json::from_str::<Value>(s) {
            Ok(inner) if !inner.is_string() => patched(&inner, out),
            _ => {
                let names = s.lines().filter_map(|l| ["Update", "Add", "Delete"].iter().find_map(|k| l.strip_prefix(&format!("*** {k} File: "))).or_else(|| l.strip_prefix("*** Move to: ")));
                out.extend(names.map(|n| n.trim().to_string()));
            }
        },
        Value::Array(a) => a.iter().for_each(|v| patched(v, out)),
        Value::Object(o) => o.values().for_each(|v| patched(v, out)),
        _ => {}
    }
}

#[derive(Default)]
struct CodexFile {
    offset: u64,
    recs: Vec<Rec>,
    model: Option<Arc<str>>,
    cwd: Option<String>,
    /// Running total from the last token_count event (repeats of it are skipped).
    last_total: u64,
    context_window: Option<u64>,
    /// The files it edited and when, latest last.
    changed: Vec<(String, i64)>,
}

#[derive(Default)]
struct CodexScanner {
    files: HashMap<PathBuf, CodexFile>,
    models: HashMap<String, Arc<str>>,
}

impl CodexScanner {
    fn root() -> PathBuf {
        std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".codex"))
    }

    fn scan(&mut self, now: i64) -> bool {
        let root = Self::root();
        if !root.is_dir() {
            return false;
        }
        let mut found = Vec::new();
        find_jsonl(&root.join("sessions"), 4, &mut found);
        let mut seen = HashSet::new();
        for p in found {
            if mtime_secs(&p).is_some_and(|t| t >= now - KEEP_SECS) {
                self.update(&p);
                seen.insert(p);
            }
        }
        self.files.retain(|p, _| seen.contains(p));
        true
    }

    fn update(&mut self, path: &Path) {
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let f = self.files.entry(path.to_path_buf()).or_default();
        if len < f.offset {
            *f = CodexFile::default();
        }
        if len == f.offset {
            return;
        }
        let Ok(mut file) = std::fs::File::open(path) else { return };
        if file.seek(SeekFrom::Start(f.offset)).is_err() {
            return;
        }
        let mut buf = Vec::new();
        if file.take(256 * 1024 * 1024).read_to_end(&mut buf).is_err() {
            return;
        }
        let Some(end) = buf.iter().rposition(|&b| b == b'\n') else { return };
        for line in buf[..end].split(|&b| b == b'\n') {
            Self::line(&mut self.models, f, line);
        }
        f.offset += end as u64 + 1;
    }

    fn line(models: &mut HashMap<String, Arc<str>>, f: &mut CodexFile, line: &[u8]) {
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        // Newer rollouts wrap each item as {timestamp, type, payload}.
        let (kind, p) = match v.get("payload") {
            Some(p) => (v["type"].as_str().unwrap_or(""), p),
            None => (v["type"].as_str().unwrap_or(""), &v),
        };
        match kind {
            "session_meta" => f.cwd = p["cwd"].as_str().map(String::from),
            "turn_context" => {
                if let Some(m) = p["model"].as_str() {
                    f.model = Some(models.entry(m.to_string()).or_insert_with(|| Arc::from(m)).clone());
                }
                if f.cwd.is_none() {
                    f.cwd = p["cwd"].as_str().map(String::from);
                }
            }
            // (`apply_patch` is a tool of its own, or a command given to the shell tool.)
            "response_item" | "custom_tool_call" | "function_call" if p["type"] == "custom_tool_call" || p["type"] == "function_call" => {
                let mut names = vec![];
                patched(&p["input"], &mut names);
                patched(&p["arguments"], &mut names);
                let ts = v["timestamp"].as_str().and_then(parse_ts).unwrap_or(0);
                for n in names {
                    // (Relative to its folder; an absolute path stays as it is.)
                    let path = f.cwd.as_deref().map_or_else(|| PathBuf::from(&n), |c| Path::new(c).join(&n));
                    changed_file(&mut f.changed, path.to_string_lossy().into_owned(), ts);
                }
            }
            "event_msg" if p["type"] == "token_count" => {
                let info = &p["info"];
                if info.is_null() {
                    return;
                }
                let total = info["total_token_usage"]["total_tokens"].as_u64().unwrap_or(0);
                if total == 0 || total == f.last_total {
                    return;
                }
                f.last_total = total;
                if let Some(w) = info["model_context_window"].as_u64() {
                    f.context_window = Some(w);
                }
                let u = &info["last_token_usage"];
                let g = |k: &str| u[k].as_u64().unwrap_or(0);
                let cached = g("cached_input_tokens");
                let model = f.model.clone().unwrap_or_else(|| models.entry("codex".into()).or_insert_with(|| Arc::from("codex")).clone());
                f.recs.push(Rec {
                    ts: v["timestamp"].as_str().and_then(parse_ts).unwrap_or(0),
                    model,
                    // OpenAI counts cached tokens inside input_tokens.
                    input: g("input_tokens").saturating_sub(cached),
                    output: g("output_tokens"),
                    cache_read: cached,
                    cache_write: 0,
                    write_1h: 0,
                    mult: 1.0,
                    cost: None,
                    listed: false,
                    n: 1,
                }
                .priced(0, 1.0));
            }
            _ => {}
        }
    }

    fn stats(&self, now: i64, focus: Option<&Path>) -> ToolStats {
        let mut st = tool_stats(self.files.values().map(|f| f.recs.as_slice()), now);
        // (A rollout's name ends with the conversation's id.)
        let id = |p: &Path| p.file_stem().map(|s| s.to_string_lossy()).map(|s| s.chars().skip(s.chars().count().saturating_sub(36)).collect()).unwrap_or_default();
        for w in Window::ALL {
            let mut v = spent("codex", self.files.iter().map(|(p, f)| (id(p), f.recs.as_slice())), w.since(now));
            for s in &mut v {
                let of = self.files.iter().find(|(p, _)| id(p) == s.id).and_then(|(_, f)| f.cwd.as_deref());
                s.folder = of.and_then(|c| Path::new(c).file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            }
            st.spent.insert(w, v);
        }
        let want = focus.map(|f| f.to_string_lossy().into_owned());
        let mut best: Option<(&CodexFile, i64, bool)> = None;
        for f in self.files.values() {
            let Some(last) = f.recs.iter().map(|r| r.ts).max() else { continue };
            if last < now - LIVE_SECS {
                continue;
            }
            let here = want.is_some() && f.cwd == want;
            if best.is_none_or(|(_, t, h)| (here, last) > (h, t)) {
                best = Some((f, last, here));
            }
        }
        if let Some((f, _, here)) = best {
            st.live = Self::live(f, here);
        }
        st
    }

    fn live(f: &CodexFile, here: bool) -> Option<Live> {
        let latest = f.recs.iter().max_by_key(|r| r.ts)?;
        let ctx = latest.context();
        let label = f.cwd.as_deref().and_then(|c| Path::new(c).file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "session".into());
        Some(Live {
            label,
            model: latest.model.clone(),
            context_tokens: ctx,
            context_size: f.context_window,
            context_pct: f.context_window.filter(|w| *w > 0).map(|w| ctx as f32 / w as f32 * 100.0),
            last_ts: latest.ts,
            requests: f.recs.len() as u32,
            totals: aggregate(f.recs.iter()),
            here,
            changed: f.changed.iter().rev().map(|(p, _)| p.clone()).collect(),
            changed_at: f.changed.iter().rev().map(|(_, t)| *t).collect(),
            step: None,
        })
    }

    /// Session `id`: the rollout file whose name ends with it.
    fn session(&self, id: &str) -> Option<Live> {
        let (_, f) = self.files.iter().find(|(p, _)| p.file_stem().is_some_and(|s| s.to_string_lossy().ends_with(id)))?;
        Self::live(f, false)
    }
}

// ------------------------------------------------------------------------------------------- worker

/// The conversation of each agent in S-term's panes: Claude Code's from `sessions/<pid>.json`,
/// Codex's from the rollout file it has open, Antigravity's from the presence lock it holds.
fn pane_agents(procs: &[AgentProc], claude: &ClaudeScanner, codex: &CodexScanner, agy: &AgyScanner, status: &HashMap<String, (i64, Value)>) -> HashMap<u32, PaneAgent> {
    let home = home();
    procs
        .iter()
        .map(|a| {
            let conv = crate::history::conversation(a.tool, a.pgid);
            let live = conv.as_deref().and_then(|id| match a.tool {
                "claude" => claude.session(id, status),
                "codex" => codex.session(id),
                "agy" => agy.session(id),
                _ => None,
            });
            let folder = std::fs::read_link(format!("/proc/{}/cwd", a.pgid)).ok().and_then(|d| if d == home { Some("~".into()) } else { d.file_name().map(|n| n.to_string_lossy().into_owned()) });
            (a.pgid, PaneAgent { tool: a.tool, folder, conv, live })
        })
        .collect()
}

/// Prices again the requests whose model's price isn't what it was with `before` (the user's `prices.json` changed).
fn reprice<'a>(recs: impl Iterator<Item = &'a mut Rec>, before: &pricing::Prices) {
    let mut models: HashMap<Arc<str>, bool> = HashMap::new();
    for r in recs {
        if *models.entry(r.model.clone()).or_insert_with(|| pricing::changed(before, &r.model)) {
            r.price();
        }
    }
}

pub struct Usage {
    shared: Arc<Mutex<Option<Arc<Snapshot>>>>,
    focus: Arc<Mutex<Option<PathBuf>>>,
    /// Antigravity is turned on in Settings, so its quota is polled; and the user asked to try again.
    agy_quota: Arc<AtomicBool>,
    agy_retry: Arc<AtomicBool>,
    agents: Arc<Mutex<Vec<AgentProc>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Usage {
    pub fn new(ctx: egui::Context) -> Self {
        let shared: Arc<Mutex<Option<Arc<Snapshot>>>> = Arc::default();
        let focus: Arc<Mutex<Option<PathBuf>>> = Arc::default();
        let agy_quota: Arc<AtomicBool> = Arc::default();
        let agents: Arc<Mutex<Vec<AgentProc>>> = Arc::default();
        let agy_retry: Arc<AtomicBool> = Arc::default();
        // Tests open side panels, several at once in one process: they must not touch the user's own ledger and caches (and
        // two at once writing one temp file cut the ledger short, which was then set aside as damaged).
        if cfg!(test) {
            return Self { shared, focus, agy_quota, agy_retry, agents };
        }
        let (s2, f2, q2, a2, r2) = (shared.clone(), focus.clone(), agy_quota.clone(), agents.clone(), agy_retry.clone());
        std::thread::Builder::new()
            .name("s-term-usage".into())
            .spawn(move || {
                pricing::reload();
                let mut ledger = Ledger::load();
                let mut claude = ClaudeScanner::with_index(index_path(), !ledger.days.is_empty());
                let mut agy = AgyScanner::with_cache(agy_cache_path());
                let mut codex = CodexScanner::default();
                let mut quota = AgyQuotaPoll::default();
                loop {
                    let now = now_secs();
                    let focus = lock(&f2).clone();
                    let in_panes = lock(&a2).clone();
                    if let Some(before) = pricing::reload() {
                        let all = claude.files.values_mut().flat_map(|f| f.recs.iter_mut());
                        let all = all.chain(agy.convs.values_mut().flat_map(|c| c.recs.iter_mut()));
                        reprice(all.chain(codex.files.values_mut().flat_map(|f| f.recs.iter_mut())), &before);
                    }
                    let (status, limits, seen) = read_status_files(now);
                    let claude_installed = claude.scan(now);
                    let agy_installed = agy.scan(now);
                    let mut c = claude.stats(now, focus.as_deref(), &status);
                    c.installed = claude_installed;
                    c.spent = claude.spent(now);
                    let mut a = agy.stats(now, focus.as_deref());
                    a.installed = agy_installed;
                    let codex_installed = codex.scan(now);
                    let mut x = codex.stats(now, focus.as_deref());
                    x.installed = codex_installed;
                    let procs = running_procs(&["claude", "agy", "codex"]);
                    // (An `agy` may be this window's own check of the quota, or another window's: a pane's is the user's.)
                    let agy_in_pane = in_panes.iter().any(|p| p.tool == "agy");
                    (c.running, a.running, x.running) = (procs[0], agy_in_pane || procs[1] && quota.run.is_none(), procs[2]);
                    // With no files of its own, Antigravity was never used here: there is nothing to ask it.
                    quota.tick(agy_installed && q2.load(Ordering::Relaxed), agy_in_pane, r2.swap(false, Ordering::Relaxed));
                    let fresh = daily_from(
                        claude
                            .files
                            .values()
                            .flat_map(|f| f.recs.iter())
                            .chain(agy.convs.values().flat_map(|c| c.recs.iter()))
                            .chain(codex.files.values().flat_map(|f| f.recs.iter())),
                    );
                    ledger.merge(&fresh);
                    claude.save_index(now, false);
                    agy.save_cache(false);
                    let agents = pane_agents(&in_panes, &claude, &codex, &agy, &status);
                    let snap = Snapshot {
                        now,
                        today: day_of(now),
                        daily: ledger.shared.clone(),
                        claude: c,
                        agy: a,
                        codex: x,
                        limits,
                        statusline_seen: seen,
                        agy_quota: quota.quota.clone(),
                        agy_login: quota.login.clone(),
                        agents,
                    };
                    *lock(&s2) = Some(Arc::new(snap));
                    ctx.request_repaint();
                    // Sleep, but wake early when the focused folder changes or an agent starts or quits.
                    let until = std::time::Instant::now() + REFRESH;
                    while std::time::Instant::now() < until && *lock(&f2) == focus && *lock(&a2) == in_panes && !r2.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .expect("spawn usage thread");
        Self { shared, focus, agy_quota, agy_retry, agents }
    }

    /// The AI CLIs running in S-term's panes (of every window), so the snapshot has each one's
    /// conversation.
    pub fn set_agents(&self, agents: Vec<AgentProc>) {
        *lock(&self.agents) = agents;
    }

    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        lock(&self.shared).clone()
    }

    pub fn set_focus(&self, cwd: Option<PathBuf>) {
        *lock(&self.focus) = cwd;
    }

    /// Whether to poll Antigravity's quota (only while the tool is turned on in Settings).
    pub fn set_agy_quota(&self, on: bool) {
        self.agy_quota.store(on, Ordering::Relaxed);
    }

    /// Asks Antigravity for its quota once more, after it gave none.
    pub fn retry_agy(&self) {
        self.agy_retry.store(true, Ordering::Relaxed);
    }
}

// --------------------------------------------------------------------------------- `s-term statusline`

/// Claude Code status-line command: saves the JSON it is given (rate limits, context window)
/// for S-term to read, and prints a compact status line.
pub fn statusline_main() -> std::io::Result<()> {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input)?;
    let Ok(mut v) = serde_json::from_slice::<Value>(&input) else { return Ok(()) };
    let id: String = v["session_id"].as_str().unwrap_or("unknown").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let dir = status_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{id}.json"));
    if v.is_object() && !v["rate_limits"].is_null() {
        let previous = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let at = limits_read_at(previous.as_ref().zip(mtime_secs(&path)), &v["rate_limits"], now_secs());
        v[LIMITS_AT] = at.into();
    }
    let tmp = dir.join(format!(".{id}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec(&v).unwrap_or(input))?;
    std::fs::rename(&tmp, &path)?;

    let mut parts = Vec::new();
    if let Some(m) = v["model"]["display_name"].as_str() {
        parts.push(m.to_string());
    }
    if let Some(p) = v["context_window"]["used_percentage"].as_f64() {
        parts.push(format!("ctx {p:.0}%"));
    }
    if let Some(p) = v["rate_limits"]["five_hour"]["used_percentage"].as_f64() {
        parts.push(format!("5h {p:.0}%"));
    }
    if let Some(p) = v["rate_limits"]["seven_day"]["used_percentage"].as_f64() {
        parts.push(format!("week {p:.0}%"));
    }
    println!("{}", parts.join(" · "));
    Ok(())
}

/// `s-term usage`: print the same numbers the AI tab shows (handy for checking).
pub fn report_main() {
    let now = now_secs();
    let focus = std::env::current_dir().ok();
    let (status, limits, _) = read_status_files(now);
    pricing::reload();
    let mut ledger = Ledger::load();
    let mut claude = ClaudeScanner::with_index(index_path(), !ledger.days.is_empty());
    let mut agy = AgyScanner::with_cache(agy_cache_path());
    let mut codex = CodexScanner::default();
    let tools = [
        ("Claude Code", claude.scan(now).then(|| claude.stats(now, focus.as_deref(), &status))),
        ("Antigravity", agy.scan(now).then(|| agy.stats(now, focus.as_deref()))),
        ("Codex", codex.scan(now).then(|| codex.stats(now, focus.as_deref()))),
    ];
    // As a window does: the ledger takes the days before the cache adds old records up.
    ledger.merge(&daily_from(claude.files.values().flat_map(|f| f.recs.iter())));
    claude.save_index(now, true);
    agy.save_cache(true);
    for (name, st) in tools {
        let Some(st) = st else {
            println!("{name}: not found\n");
            continue;
        };
        println!("{name}  ({} sessions today)", st.sessions_today);
        if let Some(l) = &st.live {
            println!("  live: {} · {} · {} requests · context {} tokens{}{}", l.label, l.model, l.requests, l.context_tokens, l.context_size.map(|s| format!(" of {s}")).unwrap_or_default(), l.context_pct.map(|p| format!(" ({p:.0}%)")).unwrap_or_default());
        }
        for (w, label) in [(Window::FiveHours, "5h"), (Window::Today, "today"), (Window::Week, "7d")] {
            for m in &st.windows[&w] {
                let cost = m.cost.map_or("no price".into(), |c| format!("{}${:.2}", if m.stand_in.is_some() { "≈" } else { "" }, c.total()));
                println!("  {label:>5}  {:<28} in {:>9}  cache-w {:>9}  cache-r {:>11}  out {:>9}  req {:>5}  api {cost:>9}", m.model, m.input, m.cache_write, m.cache_read, m.output, m.requests);
            }
            if st.windows[&w].len() > 1 {
                println!("  {label:>5}  all: {}", Spend::of(&st.windows[&w]).text());
            }
        }
        for note in Spend::of(&st.windows[&Window::Week]).notes() {
            println!("  {note}");
        }
        println!();
    }
    if let Some(l) = limits {
        let pct = |l: Option<Limit>| l.map_or("-".into(), |l| format!("{:.0}%", l.at(now).pct));
        println!("Claude Code limits: 5h {}  week {}  (updated {}s ago)", pct(l.five_hour), pct(l.seven_day), now - l.updated);
    }
    if let Some(p) = pricing::problem() {
        println!("{}: {p}", pricing::own_path().display());
    }
    let mut poll = AgyQuotaPoll { run: agy_usage().filter(|_| AgyScanner::root().is_dir()).and_then(Run::start), ..Default::default() };
    while let Some(run) = &mut poll.run {
        match run.step(AgyQuotaPoll::TIMEOUT) {
            Some(said) => {
                poll.run = None;
                poll.take(&said, now);
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    match &poll.quota {
        Some(q) => {
            for g in &q.groups {
                let pct = |l: Option<Limit>| l.map_or("-".into(), |l| format!("{:.0}%", l.at(now).pct));
                println!("Antigravity limits, {}: 5h {}  week {}  ({})", g.name, pct(g.five_hour), pct(g.weekly), g.models.join(" "));
            }
        }
        None => match &poll.login {
            AgyLogin::Out => println!("Antigravity limits: not signed in (run `agy` to sign in)"),
            AgyLogin::Failed(why) => println!("Antigravity limits: not available ({why})"),
            _ => println!("Antigravity limits: not available"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("s-term-ledger-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn day(models: &[(&str, u64)]) -> BTreeMap<String, DayStat> {
        models.iter().map(|(m, t)| (m.to_string(), DayStat { output: t / 10, total: *t })).collect()
    }

    #[test]
    fn a_damaged_ledger_is_moved_aside_not_written_over() {
        // The ledger keeps days whose transcripts are gone: a file cut short must not cost them.
        let dir = ledger_dir("cut");
        let p = dir.join("usage-daily.json");
        let cut = br#"{"20000":{"opus":{"output":5,"total":50}},"20001":{"opus":{"outp"#;
        std::fs::write(&p, cut).unwrap();
        let mut l = Ledger::load_from(p.clone());
        assert!(l.days.is_empty());
        l.merge(&BTreeMap::from([(20002, day(&[("opus", 70)]))]));
        let aside: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("usage-daily.json.bad-")).collect();
        assert_eq!(aside.len(), 1, "moved aside");
        assert_eq!(std::fs::read(aside[0].path()).unwrap(), cut);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_bad_day_costs_only_itself() {
        // A newer version's shape, or a hand edit, in one entry: the other days load, and the entry is kept.
        let dir = ledger_dir("entry");
        let p = dir.join("usage-daily.json");
        std::fs::write(&p, r#"{"20000":{"opus":{"output":5,"total":50}},"20001":{"opus":"later"},"next":{"x":1},"20003":{"opus":{"output":1,"total":9},"sonnet":7}}"#).unwrap();
        let mut l = Ledger::load_from(p.clone());
        assert_eq!(l.days.get(&20000).map(|d| d["opus"].total), Some(50));
        assert_eq!(l.days.get(&20003).map(|d| d["opus"].total), Some(9));
        l.merge(&BTreeMap::from([(20004, day(&[("opus", 70)]))]));
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(v["20001"]["opus"], "later");
        assert_eq!(v["next"]["x"], 1);
        assert_eq!(v["20003"]["sonnet"], 7);
        assert_eq!(v["20000"]["opus"]["total"], 50);
        assert_eq!(v["20004"]["opus"]["total"], 70);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_add_to_each_other_s_ledger() {
        // Each window is its own process with its own copy: a write keeps what another window wrote since.
        let dir = ledger_dir("two");
        let p = dir.join("usage-daily.json");
        std::fs::write(&p, r#"{"20000":{"opus":{"output":5,"total":50}}}"#).unwrap();
        let (mut a, mut b) = (Ledger::load_from(p.clone()), Ledger::load_from(p.clone()));
        b.merge(&BTreeMap::from([(20001, day(&[("opus", 60)]))]));
        a.merge(&BTreeMap::from([(20002, day(&[("opus", 70)]))]));
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        for d in ["20000", "20001", "20002"] {
            assert!(v[d]["opus"]["total"].is_u64(), "{d} kept: {v}");
        }
        assert!(a.days.contains_key(&20001), "and the window shows it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_ledger_is_never_written() {
        let dir = ledger_dir("locked");
        let p = dir.join("usage-daily.json");
        std::fs::write(&p, r#"{"20000":{"opus":{"output":5,"total":50}}}"#).unwrap();
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        if std::fs::read(&p).is_ok() {
            return; // running as root: nothing to show
        }
        let mut l = Ledger::load_from(p.clone());
        l.merge(&BTreeMap::from([(20002, day(&[("opus", 70)]))]));
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), r#"{"20000":{"opus":{"output":5,"total":50}}}"#);
        assert_eq!(l.days.get(&20002).map(|d| d["opus"].total), Some(70), "still shown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_token_counts() {
        let mut models = HashMap::new();
        let mut f = CodexFile::default();
        let lines = [
            r#"{"timestamp":"2026-11-23T10:00:00Z","type":"session_meta","payload":{"cwd":"/home/u/proj"}}"#,
            r#"{"timestamp":"2026-11-23T10:00:01Z","type":"turn_context","payload":{"model":"gpt-5-codex"}}"#,
            r#"{"timestamp":"2026-11-23T10:00:05Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":1200},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":600,"output_tokens":200},"model_context_window":272000}}}"#,
            // Repeated with the same total: skipped.
            r#"{"timestamp":"2026-11-23T10:00:06Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":1200},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":600,"output_tokens":200}}}}"#,
            r#"{"timestamp":"2026-11-23T10:00:07Z","type":"event_msg","payload":{"type":"token_count","info":null}}"#,
        ];
        for l in lines {
            CodexScanner::line(&mut models, &mut f, l.as_bytes());
        }
        assert_eq!(f.recs.len(), 1);
        let r = &f.recs[0];
        assert_eq!((&*r.model, r.input, r.cache_read, r.output), ("gpt-5-codex", 400, 600, 200));
        assert_eq!(r.context(), 1000);
        assert_eq!(f.context_window, Some(272000));
        assert_eq!(f.cwd.as_deref(), Some("/home/u/proj"));
    }

    #[test]
    fn codex_sessions_list_the_files_they_patched() {
        let patch = |body: &str| format!("*** Begin Patch\n{body}\n*** End Patch\n");
        let item = |p: Value| serde_json::json!({"timestamp": "2026-11-23T10:00:05Z", "type": "response_item", "payload": p}).to_string();
        let shell = serde_json::json!({"command": ["apply_patch", patch("*** Add File: /srv/new.rs\n+x")]}).to_string();
        let lines = [
            serde_json::json!({"type": "session_meta", "payload": {"cwd": "/home/u/proj"}}).to_string(),
            item(serde_json::json!({"type": "custom_tool_call", "name": "apply_patch", "input": patch("*** Update File: src/a.rs\n@@\n-*** Update File: not this\n+b\n*** Delete File: old.rs")})),
            item(serde_json::json!({"type": "function_call", "name": "shell", "arguments": shell})),
            item(serde_json::json!({"type": "custom_tool_call", "name": "apply_patch", "input": patch("*** Update File: src/a.rs\n*** Move to: src/b.rs")})),
            item(serde_json::json!({"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"ls\"]}"})),
        ];
        let (mut models, mut f) = (HashMap::new(), CodexFile::default());
        for l in &lines {
            CodexScanner::line(&mut models, &mut f, l.as_bytes());
        }
        let files: Vec<&str> = f.changed.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(files, ["/home/u/proj/old.rs", "/srv/new.rs", "/home/u/proj/src/a.rs", "/home/u/proj/src/b.rs"]);
    }

    #[test]
    fn claude_limits_merge() {
        let merge_limits = |r: &[(i64, Value)]| merge_limits(&r.iter().map(|(t, v)| (*t, *t, v.clone())).collect::<Vec<_>>());
        let rl = |five: f64, five_reset: i64, week: f64, week_reset: i64| serde_json::json!({"five_hour": {"used_percentage": five, "resets_at": five_reset}, "seven_day": {"used_percentage": week, "resets_at": week_reset}});
        // An idle session rewrites its older reading (8%, read at 90) after a newer one (9%, read at 100): the newer one stays.
        let r = [(100, rl(9.0, 5000, 91.0, 9000)), (90, rl(8.0, 5000, 90.0, 9000))];
        let l = merge_limits(&r).unwrap();
        assert_eq!((l.five_hour.unwrap().pct, l.seven_day.unwrap().pct, l.updated), (9.0, 91.0, 100));
        // The weekly quota was reset early and kept its reset time (87% at 00:54, 1% at 13:07): the newer reading wins.
        let r = [(54, rl(40.0, 5000, 87.0, 9000)), (1307, rl(3.0, 5000, 1.0, 9000)), (60, rl(41.0, 5000, 87.0, 9000))];
        let l = merge_limits(&r).unwrap();
        assert_eq!((l.five_hour.unwrap().pct, l.seven_day.unwrap().pct, l.updated), (3.0, 1.0, 1307));
        // A new window wins over a fuller old one, even when the old one looks newer (a file from before readings had times).
        let r = [(200, rl(2.0, 20000, 1.0, 600000)), (300, rl(30.0, 5000, 93.0, 9000))];
        let l = merge_limits(&r).unwrap();
        assert_eq!((l.five_hour.unwrap().pct, l.seven_day.unwrap().pct, l.updated), (2.0, 1.0, 200));
        assert!(merge_limits(&[]).is_none());
        // The newest reading has no 5-hour limit: say nothing about it rather than show an old window (or its 0%).
        let week_only = serde_json::json!({"seven_day": {"used_percentage": 16, "resets_at": 9000}});
        let r = [(100, rl(40.0, 5000, 12.0, 9000)), (200, week_only)];
        let l = merge_limits(&r).unwrap();
        assert!(l.five_hour.is_none());
        assert_eq!((l.seven_day.unwrap().pct, l.updated), (16.0, 200));
        // A report with neither limit (a session before its first reply) changes nothing.
        let r = [(100, rl(40.0, 5000, 12.0, 9000)), (200, serde_json::json!({}))];
        let l = merge_limits(&r).unwrap();
        assert_eq!((l.five_hour.unwrap().pct, l.seven_day.unwrap().pct, l.updated), (40.0, 12.0, 100));
        // A reading redrawn later is still current, so `updated` is when it was last shown; an idle session's
        // older, different reading written even later doesn't count.
        let r = [(100, 500, rl(9.0, 5000, 20.0, 9000)), (50, 600, rl(5.0, 5000, 18.0, 9000))];
        let l = super::merge_limits(&r).unwrap();
        assert_eq!((l.five_hour.unwrap().pct, l.seven_day.unwrap().pct, l.updated), (9.0, 20.0, 500));
        // Past its reset time a window reads 0%.
        let week = Limit { pct: 93.0, resets_at: Some(9000) };
        assert_eq!((week.at(8999).pct, week.at(9000).pct), (93.0, 0.0));
    }

    #[test]
    fn statusline_keeps_the_time_of_each_reading() {
        let limits = serde_json::json!({"seven_day": {"used_percentage": 87, "resets_at": 9000}});
        let saved = |at: Option<i64>| {
            let mut v = serde_json::json!({"session_id": "a", "rate_limits": limits.clone()});
            if let Some(at) = at {
                v[LIMITS_AT] = at.into();
            }
            v
        };
        // A first report, and a changed one, are read now.
        assert_eq!(limits_read_at(None, &limits, 500), 500);
        let lower = serde_json::json!({"seven_day": {"used_percentage": 1, "resets_at": 9000}});
        assert_eq!(limits_read_at(Some((&saved(Some(54)), 400)), &lower, 500), 500);
        // The same reading redrawn keeps its time: from the saved key, else (a file from before) the file's time.
        assert_eq!(limits_read_at(Some((&saved(Some(54)), 400)), &limits, 500), 54);
        assert_eq!(limits_read_at(Some((&saved(None), 400)), &limits, 500), 400);
        // Never in the future, whatever the file says.
        assert_eq!(limits_read_at(Some((&saved(Some(9999)), 400)), &limits, 500), 500);
    }

    #[test]
    fn agy_quota() {
        // Trimmed from `agy -p /usage --output-format json` (Antigravity CLI 1.5.16).
        let out = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
            {"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon, Orchestrator (Neon), Gemini 3.8 Flash","buckets":[
                {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.6845,"reset_time":"2026-11-30T22:56:42Z"},
                {"id":"gemini-5h","window":"5h","remaining_fraction":0.0693,"reset_time":"2026-11-24T22:21:18Z"}]},
            {"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, GPT-OSS 120B","buckets":[
                {"id":"3p-weekly","window":"weekly","remaining_fraction":1,"reset_time":"2026-12-01T21:24:38Z"},
                {"id":"3p-5h","window":"5h","reset_time":"2026-11-25T02:24:38Z"},
                {"id":"3p-other","window":"daily","remaining_fraction":0.5,"disabled":true}]}]}}}"#;
        let now = parse_ts("2026-11-24T21:30:00Z").unwrap();
        let q = parse_agy_quota(out, now).unwrap();
        assert_eq!(q.groups.len(), 2);
        let (g, c) = (&q.groups[0], &q.groups[1]);
        assert_eq!(g.short_name(), "Gemini");
        assert_eq!(c.short_name(), "Claude and GPT");
        assert_eq!(g.models, ["gemini-4-neon", "orchestrator-neon", "gemini-3-8-flash"]);
        assert!((g.five_hour.unwrap().pct - 93.07).abs() < 0.01);
        assert!((g.weekly.unwrap().pct - 31.55).abs() < 0.01);
        // A bucket without a fraction has nothing left.
        assert_eq!(c.five_hour.unwrap().pct, 100.0);
        assert_eq!(c.weekly.unwrap().pct, 0.0);
        assert_eq!(c.weekly.unwrap().resets_at, None);
        assert!(g.weekly.unwrap().resets_at.is_some());
        // Model ids find their group; with none, the busiest 5-hour limit is shown.
        let name = |m| q.group_for(m, now).map(|g| g.short_name());
        assert_eq!(name(Some("gemini-4-neon-high")), Some("Gemini"));
        assert_eq!(name(Some("gemini-pro-orchestrator-neon")), Some("Gemini"));
        assert_eq!(name(Some("gemini-3.8-flash-low")), Some("Gemini"));
        assert_eq!(name(Some("claude-opus-5-5-high")), Some("Claude and GPT"));
        assert_eq!(name(Some("gpt-oss-120b-medium")), Some("Claude and GPT"));
        assert_eq!(name(None), Some("Claude and GPT"));
        // After its reset time a limit is back to 0%.
        let later = parse_ts("2026-11-24T22:30:00Z").unwrap();
        assert_eq!(g.five_hour.unwrap().at(later).pct, 0.0);
        assert!(parse_agy_quota("Error: not logged in", now).is_none());
        // An answer is a login; a later run that fails without a word about signing in is the network.
        let mut p = AgyQuotaPoll::default();
        p.take(out, now);
        assert!(p.login == AgyLogin::In && p.quota.is_some());
        p.take("Error: dial tcp: lookup cloudcode-pa.googleapis.com: no such host", now);
        assert_eq!(p.login, AgyLogin::In);
        p.take("", now);
        assert_eq!(p.login, AgyLogin::In);
        p.take("Error: not logged in", now);
        assert_eq!(p.login, AgyLogin::Out);
    }

    #[test]
    fn a_quota_check_that_wants_a_sign_in_is_not_made_again_by_itself() {
        for said in [
            "Open this URL to sign in:\n  https://accounts.google.com/o/oauth2/v2/auth?client_id=1",
            "Error: not logged in",
            "rpc error: code = Unauthenticated desc = no credentials",
            r#"{"status":"ERROR","error":{"message":"Login required"}}"#,
            "", // it said nothing: it waited for a browser until it was stopped
        ] {
            assert_eq!(no_quota(said), AgyLogin::Out, "{said}");
        }
        assert_eq!(no_quota("\n  Error: no such host \nmore"), AgyLogin::Failed("Error: no such host".into()));
        assert_eq!(no_quota(r#"{"error":{"message":"Quota service down"}}"#), AgyLogin::Failed("Quota service down".into()));
        let mut p = AgyQuotaPoll::default();
        let (long, minute, soon) = (Some(Duration::from_secs(86400)), Some(Duration::from_secs(60)), Some(Duration::from_secs(5)));
        // Until it has said, and once it answers: at the start, every ten minutes, and every minute while a pane runs it.
        assert!(p.due(false, false, None) && !p.due(false, false, minute) && p.due(true, false, minute) && p.due(true, true, soon));
        for login in [AgyLogin::Out, AgyLogin::Failed("x".into())] {
            p.login = login;
            // Then only while the user runs `agy` in a pane, and not at the moment they start it (to sign in, maybe).
            assert!(!p.due(false, false, None) && !p.due(false, false, long) && !p.due(true, true, soon) && p.due(true, false, minute));
        }
    }

    #[test]
    fn what_runs_in_the_background_cannot_open_a_window() {
        let dir = std::env::temp_dir().join(format!("s-term-shut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let run = |script: &str, limit: Duration| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]).env("DISPLAY", ":0").env("WAYLAND_DISPLAY", "wayland-0").env("BROWSER", "firefox");
            shut_in(&mut cmd, &dir).expect("the folder of programs that only fail");
            let mut run = Run::start(cmd).unwrap();
            loop {
                if let Some(said) = run.step(limit) {
                    break said;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let ten = Duration::from_secs(10);
        // No display, and each opener is the one that fails; the rest of PATH is there.
        assert_eq!(run("echo \"[$DISPLAY$WAYLAND_DISPLAY]\"; ls / > /dev/null && echo ls", ten), "[]\nls\n");
        for name in OPENERS {
            // (`false` wherever it is; busybox's and the like answer 127 to another name.)
            let said = run(&format!("command -v {name}; {name} https://example.invalid/ > /dev/null 2>&1 && echo opened; \"$BROWSER\" x 2> /dev/null && echo opened; true"), ten);
            assert_eq!(said, format!("{}\n", dir.join(name).display()));
        }
        // Its errors are what it said when it said nothing else, and nobody is there to answer it.
        assert_eq!(run("read x < /dev/tty; echo sign in >&2", ten).lines().last(), Some("sign in"));
        // One that waits forever is stopped, with what it started and what it had said.
        let since = Instant::now();
        assert_eq!(run("echo Open this URL; sleep 60 & wait", Duration::from_millis(300)), "Open this URL\n");
        assert!(since.elapsed() < ten);
        // A folder that can't be made leaves the program unrun.
        std::fs::write(dir.join("file"), "").unwrap();
        assert!(shut_in(&mut Command::new("sh"), &dir.join("file/x")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_cache_leaves_out_costs_that_can_change_and_reads_one_without_them() {
        let rec = |model: &str, cache_write: u64| Rec { ts: 100, model: Arc::from(model), input: 1_000_000, output: 0, cache_read: 0, cache_write, write_1h: 0, mult: 1.0, cost: None, listed: false, n: 1 };
        let dir = std::env::temp_dir().join(format!("s-term-urec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.jsonl");
        std::fs::write(&path, "{}\n").unwrap();
        // Opus 5.6 has its own price; Opus 5.7 goes by it, so its cost is worked out again: 5-minute writes, fast mode.
        let recs = vec![rec("claude-opus-5-6", 0).priced(0, 1.0), rec("claude-opus-5-7", 1_000_000).priced(0, pricing::FAST), rec("claude-saga-1", 0).priced(0, 1.0)];
        let f = ClaudeFile { offset: 3, ids: HashMap::new(), recs, changed: Vec::new(), step: None };
        let entry = serde_json::to_value(IndexEntry::of(&path, &f).unwrap()).unwrap();
        assert!(entry["recs"][0][6].is_array() && entry["recs"][1][6].is_null() && entry["recs"][2][6].is_null());
        let costs = |e: Value| {
            let f = serde_json::from_value::<IndexEntry>(e).unwrap().restore(&path, &mut HashMap::new()).unwrap();
            f.recs.iter().map(|r| r.cost.map(|c| (c.total() * 1e6).round() / 1e6)).collect::<Vec<_>>()
        };
        assert_eq!(costs(entry.clone()), [Some(4.0), Some(2.0 * (4.0 + 5.0)), None]);
        // An older S-term's cache has a model it had no price for with none, and no more about it: its writes count as
        // Claude Code's usual ones, for an hour.
        let mut old = entry;
        old.as_object_mut().unwrap().remove("unpriced");
        assert_eq!(costs(old), [Some(4.0), Some(4.0 + 8.0), None]);
        let t = aggregate(f.recs.iter());
        let of = |m: &str| t.iter().find(|t| &*t.model == m).unwrap();
        assert_eq!((of("claude-opus-5-6").stand_in.clone(), of("claude-opus-5-7").stand_in.as_deref(), of("claude-saga-1").cost), (None, Some("claude-opus-5.6"), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timestamps() {
        assert_eq!(parse_ts("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_ts("2026-11-23T17:41:45.674Z"), Some(1795455705));
    }

    #[test]
    fn calendar() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(weekday(0), 3); // Thursday
        let d = days_from_civil(2026, 11, 24);
        assert_eq!(civil(d), (2026, 11, 24));
        assert_eq!(weekday(d), 1); // Tuesday
        assert_eq!(civil(days_from_civil(2024, 2, 29)), (2024, 2, 29));
    }

    #[test]
    fn claude_dedup() {
        let mut models = HashMap::new();
        let mut f = ClaudeFile { offset: 0, ids: HashMap::new(), recs: Vec::new(), changed: Vec::new(), step: None };
        let line = r#"{"type":"assistant","requestId":"r1","timestamp":"2026-11-23T17:41:45Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":2,"output_tokens":530,"cache_read_input_tokens":100,"cache_creation_input_tokens":50}}}"#;
        ClaudeScanner::line(&mut models, &mut f, line.as_bytes());
        ClaudeScanner::line(&mut models, &mut f, line.as_bytes());
        assert_eq!(f.recs.len(), 1);
        assert_eq!(f.recs[0].context(), 152);
        assert_eq!(&*f.recs[0].model, "claude-opus-5-5");
    }

    #[test]
    fn project_dir_name() {
        assert_eq!(ClaudeScanner::project_dir(Path::new("/home/x/s-term")), "-home-x-s-term");
        assert_eq!(ClaudeScanner::project_dir(Path::new("/a/b.c_d")), "-a-b-c-d");
    }

    #[test]
    fn protobuf_usage() {
        // field 9 { 1: 1532, 2: 3086, 3: 3479, 5: 502260 }
        let mut inner = vec![0x08];
        inner.extend([0xfc, 0x0b]); // 1532
        inner.extend([0x10, 0x8e, 0x18]); // 3086
        inner.extend([0x18, 0x97, 0x1b]); // 3479
        inner.extend([0x28, 0xf4, 0xd3, 0x1e]); // 502260
        let mut msg = vec![0x4a, inner.len() as u8];
        msg.extend(&inner);
        let u = pb::msg(&msg, 9).unwrap();
        assert_eq!(pb::int(u, 1), Some(1532));
        assert_eq!(pb::int(u, 2), Some(3086));
        assert_eq!(pb::int(u, 3), Some(3479));
        assert_eq!(pb::int(u, 5), Some(502260));
    }

    #[test]
    fn a_field_only_a_newer_version_writes_survives_this_one() {
        // A newer S-term counts something more per day and model. This window's write must keep it: the
        // ledger is the only copy of days whose transcripts are gone.
        let dir = ledger_dir("newer-field");
        let p = dir.join("usage-daily.json");
        std::fs::write(&p, r#"{"20000":{"opus":{"output":5,"total":50,"cache_read":900}}}"#).unwrap();
        let mut l = Ledger::load_from(p.clone());
        l.merge(&BTreeMap::from([(20002, day(&[("opus", 70)]))]));
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(v["20002"]["opus"]["total"], 70);
        assert_eq!(v["20000"]["opus"]["cache_read"], 900, "this window dropped what a newer one wrote: {v}");
    }

    #[test]
    fn a_ledger_write_that_fails_half_way_leaves_nothing_behind() {
        let dir = ledger_dir("full");
        let p = dir.join("usage-daily.json");
        std::fs::write(&p, r#"{"20000":{"opus":{"output":5,"total":50}}}"#).unwrap();
        // A full disk: the temp file's writes fail with "no space" (as /dev/full's do).
        let tmp = p.with_extension(format!("json.{}.tmp", std::process::id()));
        std::os::unix::fs::symlink("/dev/full", &tmp).unwrap();
        let mut l = Ledger::load_from(p.clone());
        l.merge(&BTreeMap::from([(20002, day(&[("opus", 70)]))]));
        let left = std::fs::symlink_metadata(&tmp).is_ok();
        let file = std::fs::read_to_string(&p).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!left, "the half-written temp file was left");
        assert_eq!(file, r#"{"20000":{"opus":{"output":5,"total":50}}}"#);
    }

    #[test]
    fn a_ledger_that_is_json_but_not_an_object_is_never_written_over() {
        let dir = ledger_dir("array");
        let p = dir.join("usage-daily.json");
        let body = r#"[{"20000":{"opus":{"output":5,"total":50}}}]"#;
        std::fs::write(&p, body).unwrap();
        let mut l = Ledger::load_from(p.clone());
        l.merge(&BTreeMap::from([(20002, day(&[("opus", 70)]))]));
        // Left in place, or set aside whole.
        let kept = std::fs::read_dir(&dir).unwrap().flatten().any(|e| std::fs::read_to_string(e.path()).is_ok_and(|s| s == body));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(kept);
    }

    /// What the AI view shows from a Claude scanner: each window's totals, the hours, each conversation's model,
    /// context and totals, and the days the cache keeps records for.
    fn summary(s: &ClaudeScanner, now: i64) -> Vec<String> {
        let t = |v: &[ModelTotal]| {
            let mut v: Vec<String> = v.iter().map(|t| format!("{} {} {} {} {} {} {:.6}", t.model, t.input, t.output, t.cache_read, t.cache_write, t.requests, t.cost.map_or(0.0, |c| c.total()))).collect();
            v.sort();
            v.join("; ")
        };
        let st = tool_stats(s.files.values().map(|f| f.recs.as_slice()), now);
        let mut out: Vec<String> = [Window::FiveHours, Window::Today, Window::Week].iter().map(|w| format!("{w:?}: {}", t(&st.windows[w]))).collect();
        out.push(format!("last {:?} today {}", st.last_active, st.sessions_today));
        let mut ids: Vec<String> = s.files.keys().filter_map(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).collect();
        ids.sort();
        for id in ids {
            if let Some(l) = s.session(&id, &HashMap::new()) {
                out.push(format!("{id}: {} {} {} {}", l.model, l.context_tokens, l.requests, t(&l.totals)));
            }
        }
        let days = daily_from(s.files.values().flat_map(|f| f.recs.iter()));
        out.push(format!("{:?}", days.range(day_of(now - FOLD_SECS) + 1..).collect::<Vec<_>>()));
        out
    }

    #[test]
    fn a_window_started_from_the_cache_counts_what_a_full_read_counts() {
        let dir = std::env::temp_dir().join(format!("s-term-uscan-{}", std::process::id()));
        let (root, index) = (dir.join("projects"), dir.join("cache/usage-claude.json"));
        let proj = root.join("-home-x");
        std::fs::create_dir_all(&proj).unwrap();
        let now = parse_ts("2026-12-14T12:00:00Z").unwrap();
        let (old, new) = ("2026-12-01T10:00:00Z", "2026-12-14T11:00:00Z");
        let line = |id: &str, t: &str, model: &str, i: u64, o: u64| {
            format!(r#"{{"type":"assistant","requestId":"r{id}","timestamp":"{t}","message":{{"id":"m{id}","model":"{model}","usage":{{"input_tokens":{i},"output_tokens":{o},"cache_read_input_tokens":7,"cache_creation_input_tokens":3}}}}}}"#) + "\n"
        };
        let write = |name: &str, s: &str| std::fs::write(proj.join(name), s).unwrap();
        let append = |name: &str, s: &str| {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(proj.join(name)).unwrap().write_all(s.as_bytes()).unwrap()
        };
        let (opus, sonnet) = ("claude-opus-5-5", "claude-sonnet-5-5");
        write("a.jsonl", &[line("1", "2026-11-30T10:00:00Z", opus, 10, 20), line("2", old, sonnet, 30, 40), line("3", old, opus, 50, 60), line("4", new, opus, 70, 80)].concat());
        write("b.jsonl", &line("5", new, opus, 1, 2));
        write("c.jsonl", &line("6", new, opus, 3, 4));
        let mut first = ClaudeScanner::with_index(index.clone(), true);
        first.scan_in(&root, now);
        first.save_index(now, true);
        // Then: a grows, with the next content block of its last message (which replaces its record) and a new
        // reply; b is replaced by another file; c is deleted; d is new.
        append("a.jsonl", &[line("4", new, opus, 71, 81), line("7", new, "claude-haiku-5-5", 5, 6)].concat());
        std::fs::remove_file(proj.join("b.jsonl")).unwrap();
        write("b.jsonl", &[line("8", new, opus, 9, 9), line("9", old, opus, 11, 12)].concat());
        std::fs::remove_file(proj.join("c.jsonl")).unwrap();
        write("d.jsonl", &line("10", new, sonnet, 13, 14));
        let counts = |s: &mut ClaudeScanner| {
            s.scan_in(&root, now);
            summary(s, now)
        };
        let (mut warm, mut full) = (ClaudeScanner::with_index(index.clone(), true), ClaudeScanner::default());
        let cold = counts(&mut full);
        assert_eq!(counts(&mut warm), cold);
        // One scan reads each file to its end, a piece at a time.
        assert_eq!(counts(&mut ClaudeScanner { chunk: 300, ..Default::default() }), cold);
        assert!(warm.files[&proj.join("a.jsonl")].recs.len() < 5, "the old replies weren't added up");
        // Replies added up over two days belong to neither: no day may count more than a full read gives it (the
        // ledger takes the larger, and keeps those days from before).
        let (dw, df) = (daily_from(warm.files.values().flat_map(|f| f.recs.iter())), daily_from(full.files.values().flat_map(|f| f.recs.iter())));
        assert!(dw.iter().all(|(d, ms)| ms.iter().all(|(m, st)| st.total <= df[d][m].total)), "{dw:?}");
        warm.save_index(now, true);
        // The cache is what a new window starts from: a's earlier bytes, changed in place here (the bytes the cache
        // checks left as they were), aren't read again...
        let a = std::fs::read_to_string(proj.join("a.jsonl")).unwrap();
        write("a.jsonl", &a.replacen("\"output_tokens\":20", "\"output_tokens\":29", 1));
        assert_eq!(counts(&mut ClaudeScanner::with_index(index.clone(), true)), cold);
        assert_ne!(counts(&mut ClaudeScanner::default()), cold);
        // ...but a change in those bytes reads the whole file again.
        let a = std::fs::read_to_string(proj.join("a.jsonl")).unwrap();
        let at = a.rfind("\"cache_creation_input_tokens\":3").unwrap();
        write("a.jsonl", &format!("{}\"cache_creation_input_tokens\":4{}", &a[..at], &a[at + 31..]));
        let cold = counts(&mut ClaudeScanner::default());
        assert_eq!(counts(&mut ClaudeScanner::with_index(index.clone(), true)), cold);
        // With no ledger, the days the cache added up must be read again.
        assert!(ClaudeScanner::with_index(index.clone(), false).cached.is_empty());
        assert!(!ClaudeScanner::with_index(index.clone(), true).cached.is_empty());
        // A damaged cache counts as none.
        std::fs::write(&index, "{not json").unwrap();
        assert_eq!(counts(&mut ClaudeScanner::with_index(index.clone(), true)), cold);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_session_lists_the_files_it_and_its_subagents_changed_latest_first() {
        let dir = std::env::temp_dir().join(format!("s-term-changed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (root, index) = (dir.join("projects"), dir.join("cache/usage-claude.json"));
        let proj = root.join("-home-x-repo");
        std::fs::create_dir_all(proj.join("s1/subagents")).unwrap();
        let line = |id: &str, t: &str, tool: &str, input: serde_json::Value| {
            let content = serde_json::json!([{"type": "tool_use", "id": format!("t{id}"), "name": tool, "input": input}]);
            serde_json::json!({"type": "assistant", "requestId": format!("r{id}"), "timestamp": t, "cwd": "/home/x/repo",
                "message": {"id": format!("m{id}"), "model": "claude-opus-5-5", "content": content, "usage": {"input_tokens": 1, "output_tokens": 2}}})
            .to_string() + "\n"
        };
        let edit = |f: &str| serde_json::json!({"file_path": format!("/home/x/repo/{f}"), "old_string": "a", "new_string": "b"});
        std::fs::write(proj.join("s1.jsonl"), [
            line("1", "2026-12-14T10:00:00Z", "Edit", edit("a.rs")),
            line("2", "2026-12-14T10:02:00Z", "Write", edit("b.rs")),
            line("3", "2026-12-14T10:03:00Z", "Bash", serde_json::json!({"command": "cargo test"})),
            line("4", "2026-12-14T10:04:00Z", "Edit", edit("a.rs")),
            line("5", "2026-12-14T10:05:00Z", "NotebookEdit", serde_json::json!({"notebook_path": "/home/x/repo/n.ipynb", "new_source": "x"})),
        ].concat()).unwrap();
        std::fs::write(proj.join("s1/subagents/agent-1.jsonl"), line("6", "2026-12-14T10:03:30Z", "MultiEdit", edit("c.rs"))).unwrap();
        // Another agent in the same repo, without subagents, edits d.rs twice.
        std::fs::write(proj.join("s2.jsonl"), [
            line("7", "2026-12-14T10:01:00Z", "Edit", edit("d.rs")),
            line("8", "2026-12-14T10:01:30Z", "Write", edit("e.rs")),
            line("9", "2026-12-14T10:02:00Z", "Edit", edit("d.rs")),
        ].concat()).unwrap();
        let now = parse_ts("2026-12-14T12:00:00Z").unwrap();
        let changed = |s: &ClaudeScanner, id: &str| s.session(id, &HashMap::new()).map(|l| l.changed.iter().map(|p| p.rsplit('/').next().unwrap_or("").to_string()).collect::<Vec<_>>());
        let mut cold = ClaudeScanner::with_index(index.clone(), true);
        cold.scan_in(&root, now);
        let s1 = Some(["n.ipynb", "a.rs", "c.rs", "b.rs"].map(String::from).to_vec());
        assert_eq!(changed(&cold, "s1"), s1);
        assert_eq!(changed(&cold, "s2"), Some(["d.rs", "e.rs"].map(String::from).to_vec()));
        // Its last step, in words.
        assert_eq!(cold.session("s1", &HashMap::new()).and_then(|l| l.step), Some(("Editing n.ipynb".into(), parse_ts("2026-12-14T10:05:00Z").unwrap())));
        let said = |tool: &str, input: serde_json::Value| step(tool, &input);
        assert_eq!(said("Bash", serde_json::json!({"command": "cargo test\necho", "description": "Run the tests"})), Some("Run the tests".into()));
        assert_eq!(said("Bash", serde_json::json!({"command": "cargo test\necho"})), Some("Running cargo test".into()));
        assert_eq!((said("TodoWrite", serde_json::json!({"todos": []})), said("mcp__easel__draw_chart", serde_json::json!({}))), (None, Some("Using draw chart".into())));
        // A window started from the cache knows them too.
        cold.save_index(now, true);
        let mut warm = ClaudeScanner::with_index(index, true);
        warm.scan_in(&root, now);
        assert_eq!(changed(&warm, "s1"), s1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Antigravity's conversations are SQLite databases (about 670 on this PC, 885 MB) that every window read
    /// in full at start. Started from the cache, a window counts what a full read counts without opening a
    /// database it already knows, reads one that changed, and drops one that is gone.
    #[test]
    fn a_window_started_from_the_antigravity_cache_counts_the_same_without_reading_a_known_database() {
        fn varint(mut v: u64, o: &mut Vec<u8>) {
            loop {
                let b = (v & 0x7f) as u8;
                v >>= 7;
                if v == 0 {
                    o.push(b);
                    break;
                }
                o.push(b | 0x80);
            }
        }
        fn int(f: u64, v: u64) -> Vec<u8> {
            let mut o = Vec::new();
            varint(f << 3, &mut o);
            varint(v, &mut o);
            o
        }
        fn msg(f: u64, body: &[u8]) -> Vec<u8> {
            let mut o = Vec::new();
            varint(f << 3 | 2, &mut o);
            varint(body.len() as u64, &mut o);
            o.extend_from_slice(body);
            o
        }
        let dir = std::env::temp_dir().join(format!("s-term-agycache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (root, cache) = (dir.join("agy"), dir.join("cache/usage-agy.json"));
        std::fs::create_dir_all(root.join("conversations")).unwrap();
        let now = now_secs();
        let db = |name: &str, steps: &[(i64, u64, u64)]| {
            let p = root.join(format!("conversations/{name}.db"));
            let _ = std::fs::remove_file(&p);
            let c = rusqlite::Connection::open(&p).unwrap();
            c.execute_batch("create table gen_metadata(idx integer, data blob); create table steps(idx integer, metadata blob);").unwrap();
            let gen = [msg(1, &msg(4, &int(1, 7))), msg(3, &msg(28, b"gemini-test"))].concat();
            c.execute("insert into gen_metadata values (0, ?1)", [&gen]).unwrap();
            for (i, &(ts, input, output)) in steps.iter().enumerate() {
                let m = [msg(1, &int(1, ts as u64)), msg(9, &[int(1, 7), int(2, input), int(3, output)].concat())].concat();
                c.execute("insert into steps values (?1, ?2)", rusqlite::params![i as i64, m]).unwrap();
            }
            p
        };
        let week = |s: &AgyScanner| {
            let st = tool_stats(s.convs.values().map(|c| c.recs.as_slice()), now);
            st.windows[&Window::Week].iter().map(|t| format!("{} {} {} {}", t.model, t.requests, t.input, t.output)).collect::<Vec<_>>().join("; ")
        };
        let a = db("a", &[(now - 100, 10, 1), (now - 50, 20, 2)]);
        db("b", &[(now - 30, 5, 1)]);
        let mut first = AgyScanner::with_cache(cache.clone());
        assert!(first.scan_in(&root, now));
        let want = week(&first);
        assert_eq!(want, "gemini-test 3 35 4");
        first.save_cache(true);

        // `a` now can't be read (all but SQLite's 100-byte header zeroed), but it has the stamp the cache knows:
        // the cache must answer for it.
        let modified = std::fs::metadata(&a).unwrap().modified().unwrap();
        let mut bytes = std::fs::read(&a).unwrap();
        bytes[100..].fill(0);
        std::fs::write(&a, bytes).unwrap();
        std::fs::File::options().write(true).open(&a).unwrap().set_modified(modified).unwrap();
        let mut warm = AgyScanner::with_cache(cache.clone());
        assert!(warm.scan_in(&root, now));
        assert_eq!(week(&warm), want, "a database the cache knew was read again");
        warm.save_cache(true);

        // `b` grew, in the same tick of a coarse clock (its time put back): read again, by its size.
        let b_time = std::fs::metadata(root.join("conversations/b.db")).unwrap().modified().unwrap();
        let b = db("b", &[(now - 30, 5, 1), (now - 10, 7, 3)]);
        std::fs::File::options().write(true).open(&b).unwrap().set_modified(b_time).unwrap();
        let mut grown = AgyScanner::with_cache(cache.clone());
        grown.scan_in(&root, now);
        assert_eq!(week(&grown), "gemini-test 4 42 7", "a database that changed wasn't read again");
        grown.save_cache(true);
        // Then it's gone: not counted, by the window that had it or by a new one.
        std::fs::remove_file(&b).unwrap();
        grown.scan_in(&root, now);
        assert_eq!(week(&grown), "gemini-test 2 30 3", "a database that is gone was still counted");
        grown.save_cache(true);
        let mut gone = AgyScanner::with_cache(cache.clone());
        gone.scan_in(&root, now);
        assert_eq!(week(&gone), "gemini-test 2 30 3");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
