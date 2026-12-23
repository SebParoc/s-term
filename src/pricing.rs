//! API list prices, so the AI view can show what the tokens would have cost on each provider's
//! pay-as-you-go API, in USD. Plans (Claude Pro/Max, ChatGPT, Google AI) bill differently, so it's
//! only an equivalent. Rates are USD per million tokens as published on 2026-11-24 (Claude Opus 5.6, Claude
//! Sonnet 5.6 and GPT-6.3 Astra: on 2026-12-23):
//!
//! - Anthropic: <https://platform.claude.com/docs/en/about-claude/pricing>
//! - OpenAI: <https://developers.openai.com/api/docs/pricing> (Standard tier)
//! - Google: <https://aistudio.google.com/docs/pricing> (Standard paid tier)
//!
//! The user's own prices, in `~/.config/s-term/prices.json`, win over these. A model with neither (one newer than
//! this list) is priced like the nearest older model of its line, and what is shown says so: see `stand_in`.
//!
//! Each request is priced when it's read, at the rates of its own time and prompt length, because
//! some prices depend on them (Claude Haiku 5.5 over 100k prompt tokens, GPT over 272k, Gemini Pro
//! over 200k; Gemini 4 Carbon's introductory price ends on 2026-12-01).

use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, RwLock, RwLockReadGuard};
use std::time::SystemTime;

use serde_json::Value;

use crate::usage::{model_key, Rec};

/// Claude Code's fast mode costs twice the standard price, on every kind of token.
pub const FAST: f64 = 2.0;
/// US-only inference (`inference_geo: "us"`) costs 1.1 times the standard price.
pub const US_ONLY: f64 = 1.1;

/// USD per million tokens.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Rates {
    input: f64,
    write_5m: f64,
    write_1h: f64,
    read: f64,
    output: f64,
}

/// Anthropic's rates: input, 5-minute and 1-hour cache writes, cache reads, output.
const fn claude(input: f64, write_5m: f64, write_1h: f64, read: f64, output: f64) -> Rates {
    Rates { input, write_5m, write_1h, read, output }
}

/// OpenAI's and Google's rates: input, cached input, output. Their caching is implicit and the tools don't report
/// writes apart from input (GPT-6.3 Astra has a price of its own for them, $10), so a cache write costs what input does.
const fn cached(input: f64, read: f64, output: f64) -> Rates {
    Rates { input, write_5m: input, write_1h: input, read, output }
}

/// One model's prices. `key` is a `model_key` ("claude-opus-5-5", "gpt-5-3-codex"); `from` is the
/// unix time they apply from (0 = always); `long` holds the prices for a request whose prompt (all
/// its input tokens, cached or not) has more than that many tokens.
struct Price {
    key: &'static str,
    from: i64,
    base: Rates,
    long: Option<(u64, Rates)>,
}

const fn p(key: &'static str, base: Rates) -> Price {
    Price { key, from: 0, base, long: None }
}

const fn tiered(key: &'static str, base: Rates, over: u64, long: Rates) -> Price {
    Price { key, from: 0, base, long: Some((over, long)) }
}

const fn since(key: &'static str, from: i64, base: Rates) -> Price {
    Price { key, from, base, long: None }
}

/// 2026-12-01 and 2027-01-01, 00:00 UTC.
const DEC_2026: i64 = 1_796_083_200;
const JAN_2027: i64 = 1_798_761_600;

const OPUS_5: Rates = claude(5.0, 6.25, 10.0, 0.50, 25.0);
const OPUS_4: Rates = claude(15.0, 18.75, 30.0, 1.50, 75.0);
const SONNET_4: Rates = claude(3.0, 3.75, 6.0, 0.30, 15.0);
const FABLE_5_1: Rates = claude(10.0, 12.5, 20.0, 0.25, 50.0);
const FABLE_5: Rates = claude(10.0, 12.5, 20.0, 1.0, 50.0);
const FABLE_5_2: Rates = claude(8.0, 10.0, 16.0, 0.20, 40.0);

#[rustfmt::skip]
static PRICES: &[Price] = &[
    // ---- Anthropic
    p("claude-fable-5-2", FABLE_5_2),
    p("claude-mythos-5-2", FABLE_5_2),
    p("claude-fable-5-1", FABLE_5_1),
    p("claude-mythos-5-1", FABLE_5_1),
    p("claude-fable-5", FABLE_5),
    p("claude-mythos-5", FABLE_5),
    p("claude-opus-5-6", claude(4.0, 5.0, 8.0, 0.20, 20.0)),
    p("claude-opus-5-5", claude(4.0, 5.0, 8.0, 0.20, 20.0)),
    p("claude-opus-5", OPUS_5),
    p("claude-opus-4-8", OPUS_5),
    p("claude-opus-4-7", OPUS_5),
    p("claude-opus-4-6", OPUS_5),
    p("claude-opus-4-5", OPUS_5),
    p("claude-opus-4-1", OPUS_4),
    p("claude-opus-4", OPUS_4),
    p("claude-sonnet-5-6", claude(2.0, 2.5, 4.0, 0.10, 10.0)),
    p("claude-sonnet-5-5", claude(2.0, 2.5, 4.0, 0.10, 10.0)),
    p("claude-sonnet-5", claude(2.0, 2.5, 4.0, 0.20, 10.0)),
    p("claude-sonnet-4-6", SONNET_4),
    p("claude-sonnet-4-5", SONNET_4),
    p("claude-sonnet-4", SONNET_4),
    tiered("claude-haiku-5-5", claude(0.10, 0.125, 0.20, 0.01, 0.50), 100_000, claude(0.50, 0.625, 1.0, 0.05, 2.50)),
    p("claude-haiku-4-5", claude(1.0, 1.25, 2.0, 0.10, 5.0)),
    // ---- OpenAI (Codex)
    tiered("gpt-6-3-astra", cached(8.0, 0.40, 40.0), 272_000, cached(16.0, 0.80, 60.0)),
    tiered("gpt-6-2-astra", cached(8.0, 0.40, 40.0), 272_000, cached(16.0, 0.80, 60.0)),
    tiered("gpt-6-2-sol", cached(2.0, 0.10, 10.0), 272_000, cached(4.0, 0.20, 15.0)),
    tiered("gpt-6-1-sol", cached(2.0, 0.10, 10.0), 272_000, cached(4.0, 0.20, 15.0)),
    tiered("gpt-6-1-terra", cached(1.0, 0.05, 5.0), 272_000, cached(2.0, 0.10, 7.5)),
    tiered("gpt-6-astra", cached(10.0, 1.0, 50.0), 272_000, cached(20.0, 2.0, 75.0)),
    tiered("gpt-6-sol", cached(2.0, 0.20, 10.0), 272_000, cached(4.0, 0.40, 15.0)),
    tiered("gpt-6-luna", cached(0.10, 0.01, 0.50), 272_000, cached(0.20, 0.02, 0.75)),
    tiered("gpt-5-6-sol", cached(4.0, 0.40, 20.0), 272_000, cached(8.0, 0.80, 30.0)),
    tiered("gpt-5-6-terra", cached(2.0, 0.20, 12.0), 272_000, cached(4.0, 0.40, 18.0)),
    tiered("gpt-5-6-luna", cached(0.20, 0.02, 1.20), 272_000, cached(0.40, 0.04, 1.80)),
    tiered("gpt-5-5-pro", cached(30.0, 30.0, 180.0), 272_000, cached(60.0, 60.0, 270.0)),
    tiered("gpt-5-5", cached(5.0, 0.50, 30.0), 272_000, cached(10.0, 1.0, 45.0)),
    tiered("gpt-5-4-pro", cached(30.0, 30.0, 180.0), 272_000, cached(60.0, 60.0, 270.0)),
    tiered("gpt-5-4", cached(2.5, 0.25, 15.0), 272_000, cached(5.0, 0.50, 22.5)),
    p("gpt-5-4-mini", cached(0.75, 0.075, 4.5)),
    p("gpt-5-4-nano", cached(0.20, 0.02, 1.25)),
    p("gpt-5-3-codex", cached(1.75, 0.175, 14.0)),
    p("gpt-5-2-pro", cached(21.0, 21.0, 168.0)),
    p("gpt-5-2", cached(1.75, 0.175, 14.0)),
    // No longer on the page; this is its last listed price (it was priced like gpt-5-mini).
    p("gpt-5-1-codex-mini", cached(0.25, 0.025, 2.0)),
    p("gpt-5-1", cached(1.25, 0.125, 10.0)),
    p("gpt-5-pro", cached(15.0, 15.0, 120.0)),
    p("gpt-5-mini", cached(0.25, 0.025, 2.0)),
    p("gpt-5-nano", cached(0.05, 0.005, 0.40)),
    p("gpt-5", cached(1.25, 0.125, 10.0)),
    // ---- Google (Antigravity)
    p("gemini-4-neon", cached(3.0, 0.15, 15.0)),
    p("gemini-4-hydrogen", cached(1.5, 0.075, 7.5)),
    p("gemini-4-carbon", cached(2.0, 0.10, 10.0)),
    since("gemini-4-carbon", DEC_2026, cached(4.0, 0.20, 20.0)),
    p("gemini-4-argon", cached(2.0, 0.10, 10.0)),
    since("gemini-4-argon", DEC_2026, cached(4.0, 0.20, 20.0)),
    p("gemini-3-8-flash", cached(0.75, 0.075, 3.75)),
    since("gemini-3-8-flash", JAN_2027, cached(1.5, 0.15, 7.5)),
    p("gemini-3-6-flash", cached(0.75, 0.075, 3.75)),
    since("gemini-3-6-flash", JAN_2027, cached(1.5, 0.15, 7.5)),
    p("gemini-3-5-flash-lite", cached(0.30, 0.03, 2.50)),
    tiered("gemini-3-1-pro", cached(2.0, 0.20, 12.0), 200_000, cached(4.0, 0.40, 18.0)),
    p("gemini-3-1-flash-lite", cached(0.25, 0.025, 1.50)),
    p("gemini-3-flash", cached(0.50, 0.05, 3.0)),
    tiered("gemini-2-5-pro", cached(1.25, 0.125, 10.0), 200_000, cached(2.5, 0.25, 15.0)),
    p("gemini-2-5-flash-lite", cached(0.10, 0.01, 0.40)),
    p("gemini-2-5-flash", cached(0.30, 0.03, 2.50)),
];

/// What tokens cost on the API, by kind of token (USD).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Cost {
    pub input: f64,
    pub cache_write: f64,
    pub cache_read: f64,
    pub output: f64,
}

impl Cost {
    pub fn total(&self) -> f64 {
        self.input + self.cache_write + self.cache_read + self.output
    }
}

impl std::ops::AddAssign for Cost {
    fn add_assign(&mut self, o: Cost) {
        self.input += o.input;
        self.cache_write += o.cache_write;
        self.cache_read += o.cache_read;
        self.output += o.output;
    }
}

/// `key` names the model `id`: `id` is `key`, or `key` and a suffix that isn't another version
/// ("-20250514", "-high", "-codex", "-preview" fit; "claude-opus-5" doesn't name "claude-opus-5-5").
fn names(id: &str, key: &str) -> bool {
    match id.strip_prefix(key) {
        Some("") => true,
        Some(rest) => rest.strip_prefix('-').is_some_and(|r| {
            let seg = r.split('-').next().unwrap_or("");
            !(seg.bytes().all(|b| b.is_ascii_digit()) && seg.len() < 8)
        }),
        None => false,
    }
}

/// The list's prices of `model` at time `ts`: the longest key that names it, its latest dated prices.
fn listed(model: &str, ts: i64) -> Option<&'static Price> {
    let id = model_key(model);
    PRICES.iter().filter(|p| p.from <= ts && names(&id, p.key)).max_by_key(|p| (p.key.len(), p.from))
}

/// A price's key (or a model's id) with the words of its line and its version: "claude-opus-5-6" is of
/// `["claude", "opus"]`, version `[5, 6]`; "gpt-6-3-astra" of `["gpt", "astra"]`, version `[6, 3]`.
type Line<'a> = (&'a str, Vec<&'a str>, Vec<u32>);

fn line(id: &str) -> Line<'_> {
    let (mut words, mut version) = (Vec::new(), Vec::new());
    for s in id.split('-').filter(|s| !s.is_empty()) {
        match s.parse::<u32>() {
            Ok(n) if s.len() < 8 => version.push(n),
            Ok(_) => {} // a snapshot's date
            Err(_) => words.push(s),
        }
    }
    (id, words, version)
}

/// "gpt-6-3-astra" as the providers write it, for people to read: "gpt-6.3-astra".
fn dotted(key: &str) -> String {
    let (mut out, mut after_number) = (String::new(), false);
    for s in key.split('-') {
        let number = s.bytes().all(|b| b.is_ascii_digit());
        if !out.is_empty() {
            out.push(if number && after_number { '.' } else { '-' });
        }
        out.push_str(s);
        after_number = number;
    }
    out
}

/// The price of a model: its rates and, when it has none of its own, the model they are really of.
#[derive(Clone, PartialEq, Debug)]
struct Found {
    base: Rates,
    long: Option<(u64, Rates)>,
    stand_in: Option<String>,
    /// From the user's `prices.json`.
    own: bool,
}

/// One entry of `prices.json`. With `all`, `key` is the start of the ids it is for.
#[derive(Clone, PartialEq, Debug)]
struct Own {
    key: String,
    all: bool,
    rates: Rates,
}

/// The user's prices (`~/.config/s-term/prices.json`), over the list's. The file is an object with a model's id, or the
/// start of one and `*`, for each price in USD per million tokens:
/// `{"claude-opus-5-6": {"input": 4, "output": 20, "cache_write": 8, "cache_read": 0.2}, "claude-haiku-*": {…}}`.
/// An entry that can't be read is left out, and `problem` says which.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Prices {
    own: Vec<Own>,
    problem: Option<String>,
}

impl Prices {
    fn parse(text: &str) -> Self {
        let map = match serde_json::from_str(text) {
            Ok(Value::Object(m)) => m,
            Ok(_) => return Self::bad("it isn't an object with a price for each model".into()),
            Err(e) => return Self::bad(format!("it isn't valid JSON: {e}")),
        };
        let mut out = Self::default();
        for (id, e) in &map {
            match Own::parse(id, e) {
                Ok(o) => out.own.push(o),
                Err(why) => out.problem = out.problem.or(Some(format!("{id} left out: {why}"))),
            }
        }
        out
    }

    fn bad(why: String) -> Self {
        Self { own: Vec::new(), problem: Some(format!("not used: {why}")) }
    }

    /// The price of `model` for a request made at `ts`: the user's, else the list's, else what stands in for it.
    fn find(&self, model: &str, ts: i64) -> Option<Found> {
        let id = model_key(model);
        self.known(&id, ts).or_else(|| {
            let older = self.older(&id)?;
            Some(Found { stand_in: Some(dotted(&older)), ..self.known(&older, ts)? })
        })
    }

    fn known(&self, id: &str, ts: i64) -> Option<Found> {
        // The longest key that fits is the closest; an id itself is closer than the same with a `*`.
        if let Some(o) = self.own.iter().filter(|o| o.fits(id)).max_by_key(|o| (o.key.len(), !o.all)) {
            return Some(Found { base: o.rates, long: None, stand_in: None, own: true });
        }
        listed(id, ts).map(|p| Found { base: p.base, long: p.long, stand_in: None, own: false })
    }

    /// The newest model with a price of `id`'s line that isn't newer than it. Words at its end that name no line
    /// ("gemini-5-neon-high") are left out one by one, but never the line's own.
    fn older(&self, id: &str) -> Option<String> {
        static LIST: LazyLock<Vec<Line<'static>>> = LazyLock::new(|| PRICES.iter().map(|p| line(p.key)).collect());
        let (_, mut words, version) = line(id);
        let own: Vec<Line> = self.own.iter().filter(|o| !o.all).map(|o| line(&o.key)).collect();
        loop {
            let mut best: Option<&Line> = None;
            for l in own.iter().chain(LIST.iter()) {
                if l.1 == words && !l.2.is_empty() && l.2 <= version && best.is_none_or(|b| l.2 > b.2) {
                    best = Some(l);
                }
            }
            if let Some(l) = best {
                return Some(l.0.to_string());
            }
            if words.len() <= 2 {
                return None;
            }
            words.pop();
        }
    }
}

impl Own {
    fn parse(id: &str, e: &Value) -> Result<Self, String> {
        let price = |k: &str| match &e[k] {
            Value::Null => Ok(None),
            v => v.as_f64().filter(|x| x.is_finite() && *x >= 0.0).map(Some).ok_or(format!("{k} isn't a price")),
        };
        let need = |k: &str| price(k)?.ok_or(format!("{k} is missing"));
        let key = model_key(id);
        if key.is_empty() {
            return Err("names no model".into());
        }
        let input = need("input")?;
        let write = price("cache_write")?.unwrap_or(input);
        let rates = Rates { input, write_5m: write, write_1h: write, read: need("cache_read")?, output: need("output")? };
        // ("claude-opus" alone has no version: it can only mean all of them.)
        Ok(Own { all: id.trim_end().ends_with('*') || !key.bytes().any(|b| b.is_ascii_digit()), key, rates })
    }

    fn fits(&self, id: &str) -> bool {
        if self.all { id.starts_with(&self.key) } else { names(id, &self.key) }
    }
}

/// The user's prices as last read, and the file they were read from (its time and size; None: no file).
static OWN: RwLock<Prices> = RwLock::new(Prices { own: Vec::new(), problem: None });
type Stamp = Option<(SystemTime, u64)>;
static READ: Mutex<Option<Stamp>> = Mutex::new(None);

fn own() -> RwLockReadGuard<'static, Prices> {
    OWN.read().unwrap_or_else(|e| e.into_inner())
}

pub fn own_path() -> PathBuf {
    crate::config::Config::path().with_file_name("prices.json")
}

/// Reads the user's prices again if their file changed. When that changes a price, gives the ones that held until now.
pub fn reload() -> Option<Prices> {
    let path = own_path();
    let stamp: Stamp = std::fs::metadata(&path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    {
        let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
        if *read == Some(stamp) {
            return None;
        }
        *read = Some(stamp);
    }
    let new = match std::fs::read_to_string(&path) {
        Ok(text) => Prices::parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Prices::default(),
        Err(e) => Prices::bad(e.to_string()),
    };
    let mut now = OWN.write().unwrap_or_else(|e| e.into_inner());
    (*now != new).then(|| std::mem::replace(&mut *now, new))
}

/// What is wrong with the user's `prices.json`, if anything.
pub fn problem() -> Option<String> {
    own().problem.clone()
}

/// Whether `model`'s price isn't what it was with `before`.
pub fn changed(before: &Prices, model: &str) -> bool {
    before.find(model, i64::MAX) != own().find(model, i64::MAX)
}

/// The model whose price stands in for `model`'s, which has none of its own yet ("claude-opus-5.6" for Opus 5.7).
pub fn stand_in(model: &str) -> Option<String> {
    own().find(model, i64::MAX)?.stand_in
}

/// What request `r` would cost on the API, and whether that is the list's own price (neither the user's nor one that
/// stands in, which can change under a request already read). None for a model with no known price.
pub fn request(r: &Rec) -> Option<(Cost, bool)> {
    let p = own().find(&r.model, r.ts)?;
    Some((p.cost(r), !p.own && p.stand_in.is_none()))
}

impl Found {
    fn cost(&self, r: &Rec) -> Cost {
        // (Requests added up go by their average length.)
        let prompt = (r.input + r.cache_read + r.cache_write) / u64::from(r.n.max(1));
        let rt = match self.long {
            Some((over, long)) if prompt > over => long,
            _ => self.base,
        };
        let m = r.mult / 1e6;
        let w1h = r.write_1h.min(r.cache_write);
        Cost {
            input: r.input as f64 * rt.input * m,
            cache_write: ((r.cache_write - w1h) as f64 * rt.write_5m + w1h as f64 * rt.write_1h) * m,
            cache_read: r.cache_read as f64 * rt.read * m,
            output: r.output as f64 * rt.output * m,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn rec(model: &str, ts: i64, input: u64, output: u64, cache_read: u64, cache_write: u64) -> Rec {
        Rec { ts, model: Arc::from(model), input, output, cache_read, cache_write, write_1h: 0, mult: 1.0, cost: None, listed: false, n: 1 }
    }

    fn total(model: &str, ts: i64, t: (u64, u64, u64, u64), write_1h: u64) -> Option<f64> {
        request(&Rec { write_1h, ..rec(model, ts, t.0, t.1, t.2, t.3) }).map(|(c, _)| (c.total() * 1e6).round() / 1e6)
    }

    fn known(model: &str) -> bool {
        listed(model, i64::MAX).is_some()
    }

    #[test]
    fn claude_rates() {
        let m = 1_000_000;
        // Opus 5.5: $4 input, $20 output, $0.20 cache reads, $8 1-hour writes.
        assert_eq!(total("claude-opus-5-5", 0, (m, m, m, m), m), Some(4.0 + 20.0 + 0.2 + 8.0));
        // Without the 1-hour split a write is a 5-minute one ($5).
        assert_eq!(total("claude-opus-5-5", 0, (0, 0, 0, m), 0), Some(5.0));
        // Fast mode doubles everything.
        let fast = request(&Rec { mult: FAST, ..rec("claude-opus-5-5", 0, m, m, 0, 0) }).unwrap().0.total();
        assert!((fast - 48.0).abs() < 1e-9);
        // Haiku 5.5 is priced by prompt length, cache reads and writes included.
        assert_eq!(total("claude-haiku-5-5", 0, (50_000, m, 50_000, 0), 0), Some(0.005 + 0.5 + 0.0005));
        assert_eq!(total("claude-haiku-5-5", 0, (50_000, m, 50_001, 0), 0), Some(2.5275)); // 0.025 + 2.5 + 0.0025
        // The models of December 2026 (Opus 5.6: $4, $20, $0.20, $8; Sonnet 5.6: $2, $10, $0.10, $4), by their own price.
        assert_eq!(total("claude-opus-5-6", 0, (m, m, m, m), m), Some(32.2));
        assert_eq!(total("claude-sonnet-5-6", 0, (m, m, m, m), m), Some(16.1));
        assert!(request(&rec("claude-opus-5-6", 0, 1, 1, 0, 0)).unwrap().1);
        assert_eq!((stand_in("claude-opus-5-6"), stand_in("claude-sonnet-5-6"), stand_in("gpt-6.3-astra")), (None, None, None));
        // Requests added up go by their average length: two of 60k tokens aren't one over 100k.
        assert_eq!(total("claude-haiku-5-5", 0, (120_000, 0, 0, 0), 0), Some(0.06));
        assert!((request(&Rec { n: 2, ..rec("claude-haiku-5-5", 0, 120_000, 0, 0, 0) }).unwrap().0.total() - 0.012).abs() < 1e-9);
    }

    #[test]
    fn a_model_with_no_price_takes_the_nearest_older_one_of_its_line() {
        let m = 1_000_000;
        for (model, stands) in [
            ("claude-opus-5-7", "claude-opus-5.6"),
            ("claude-opus-6-20270301", "claude-opus-5.6"),
            ("claude-opus-4-9", "claude-opus-4.8"),
            ("claude-haiku-5", "claude-haiku-4.5"),
            ("gpt-6.4-astra", "gpt-6.3-astra"),
            ("gpt-6.4-sol-high", "gpt-6.2-sol"),
            ("gpt-5.7-codex", "gpt-5.3-codex"),
            ("gemini-5-neon-high", "gemini-4-neon"),
            ("Claude Opus 5.7 (Thinking)", "claude-opus-5.6"),
        ] {
            assert_eq!(stand_in(model).as_deref(), Some(stands), "{model}");
            assert!(!request(&rec(model, 0, 1, 1, 0, 0)).unwrap().1, "{model}: not the list's own price");
        }
        assert_eq!(total("claude-opus-5-7", 0, (0, m, 0, 0), 0), Some(20.0));
        // The rates of the request's time and length, as for the model that stands in.
        assert_eq!(total("gemini-5-carbon", DEC_2026, (0, m, 0, 0), 0), Some(20.0));
        assert_eq!(total("claude-haiku-5-6", 0, (100_002, m, 0, 0), 0), Some(2.550001)); // 0.050001 + 2.5
        // No line to take from, or nothing older in it: no price.
        for model in ["claude-saga-1", "gpt-7-nova", "claude-opus-3", "mistral-large-3", "gemini", "codex", ""] {
            assert_eq!((stand_in(model), total(model, 0, (m, m, 0, 0), 0)), (None, None), "{model}");
        }
    }

    #[test]
    fn the_user_s_prices_win() {
        let p = Prices::parse(r#"{
            "claude-opus-5-6": {"input": 3, "output": 15, "cache_write": 6, "cache_read": 0.15},
            "gpt-6*": {"input": 1, "output": 2, "cache_read": 0.5},
            "gpt-6.3-astra": {"input": 9, "output": 9, "cache_read": 9},
            "claude-saga-1": {"input": 7, "output": 70, "cache_write": 14, "cache_read": 0.7},
            "claude-haiku": {"input": 0.2, "output": 1, "cache_read": 0.02}
        }"#);
        assert_eq!(p.problem, None);
        let of = |m: &str| p.find(m, i64::MAX).map(|f| (f.base.input, f.stand_in, f.own));
        assert_eq!(of("claude-opus-5-6-20261221"), Some((3.0, None, true)));
        // The next version isn't it, and takes from it; the one before keeps the list's.
        assert_eq!(of("claude-opus-5-7"), Some((3.0, Some("claude-opus-5.6".into()), true)));
        assert_eq!(of("claude-opus-5-5"), Some((4.0, None, false)));
        // The start of an id, with a star, or a line with no version; the closest key wins.
        assert_eq!(of("gpt-6.1-sol"), Some((1.0, None, true)));
        assert_eq!(of("gpt-6.3-astra"), Some((9.0, None, true)));
        assert_eq!(of("gpt-5.5"), Some((5.0, None, false)));
        assert_eq!(of("claude-haiku-5-5"), Some((0.2, None, true)));
        // A line the list doesn't have.
        assert_eq!(of("claude-saga-1"), Some((7.0, None, true)));
        assert_eq!(of("claude-saga-2"), Some((7.0, Some("claude-saga-1".into()), true)));
        // Its cache writes cost what it says, for an hour or for five minutes; with none, what input does.
        let f = p.find("claude-opus-5-6", 0).unwrap();
        assert_eq!(f.cost(&Rec { write_1h: 500_000, ..rec("claude-opus-5-6", 0, 0, 0, 0, 1_000_000) }).total(), 6.0);
        assert_eq!(p.find("gpt-6-luna", 0).unwrap().base.write_1h, 1.0);
        // What changed with them is known, to price those requests again (the user's prices here are none).
        assert!(changed(&p, "claude-opus-5-6") && changed(&p, "claude-opus-5-7") && !changed(&p, "claude-opus-5-5"));
    }

    #[test]
    fn a_bad_price_file_costs_only_what_is_bad_in_it() {
        assert_eq!(Prices::parse("{}"), Prices::default());
        let p = Prices::parse("{\"claude-opus-5-6\": {\"input\": 3,}}");
        assert!(p.own.is_empty() && p.problem.unwrap().contains("isn't valid JSON"));
        assert!(Prices::parse("[1, 2]").problem.is_some());
        let one = |s: &str| {
            let p = Prices::parse(&format!(r#"{{"gpt-9": {s}, "gpt-8": {{"input": 1, "output": 2, "cache_read": 0}}}}"#));
            assert!(p.find("gpt-8", 0).is_some_and(|f| f.own), "the good entry went with the bad one: {s}");
            p.problem.unwrap()
        };
        assert_eq!(one(r#"{"input": 1, "cache_read": 0.1}"#), "gpt-9 left out: output is missing");
        assert_eq!(one(r#"{"input": "1", "output": 2, "cache_read": 0.1}"#), "gpt-9 left out: input isn't a price");
        assert_eq!(one(r#"{"input": 1, "output": -2, "cache_read": 0.1}"#), "gpt-9 left out: output isn't a price");
        assert_eq!(one("5"), "gpt-9 left out: input is missing");
        assert_eq!(Prices::parse(r#"{"*": {"input": 1, "output": 2, "cache_read": 0}}"#).problem.as_deref(), Some("* left out: names no model"));
    }

    #[test]
    fn model_ids() {
        // A dated snapshot is its model; the next version isn't.
        assert!(std::ptr::eq(listed("claude-opus-4-20250514", 0).unwrap(), listed("claude-opus-4", 0).unwrap()));
        assert_eq!(listed("claude-opus-4-1-20250805", 0).unwrap().key, "claude-opus-4-1");
        assert_eq!(listed("claude-opus-5-5", 0).unwrap().key, "claude-opus-5-5");
        assert_eq!(listed("claude-sonnet-4-5-20250929", 0).unwrap().key, "claude-sonnet-4-5");
        assert_eq!(listed("Claude Opus 5.5 (Thinking)", 0).unwrap().key, "claude-opus-5-5");
        // Codex and effort suffixes fall back to the base model; unknown versions get no price.
        assert_eq!(listed("gpt-5.2-codex", 0).unwrap().key, "gpt-5-2");
        assert_eq!(listed("gpt-5.1-codex-mini", 0).unwrap().key, "gpt-5-1-codex-mini");
        assert_eq!(listed("gemini-4-neon-high", 0).unwrap().key, "gemini-4-neon");
        assert_eq!(listed("gemini-3.1-pro-preview", 0).unwrap().key, "gemini-3-1-pro");
        assert!(!known("gpt-5.7"));
        assert!(!known("claude-opus-6"));
        assert!(!known("gemini"));
        assert!(!known("codex"));
    }

    #[test]
    fn dated_and_long_prices() {
        let m = 1_000_000;
        assert_eq!(total("gemini-4-carbon", DEC_2026 - 1, (0, m, 0, 0), 0), Some(10.0));
        assert_eq!(total("gemini-4-carbon", DEC_2026, (0, m, 0, 0), 0), Some(20.0));
        // GPT-5.5 above 272k prompt tokens (uncached + cached).
        assert_eq!(total("gpt-5.5", 0, (200_000, 0, 72_000, 0), 0), Some(1.0 + 0.036));
        assert_eq!(total("gpt-5.5", 0, (200_001, 0, 72_000, 0), 0), Some(2.00001 + 0.072));
    }
}
