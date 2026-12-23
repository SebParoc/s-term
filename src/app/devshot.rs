//! Developer aid: `S_TERM_SCREENSHOT=out.png [S_TERM_DEMO=ai,split,settings,palette,files,launch,folder=/some/dir] s-term`
//! sets up the requested views, saves a screenshot of the window as PNG and exits. `S_TERM_RUN` holds
//! command lines, one per line, typed into the focused pane before the shot.

use std::path::PathBuf;

use super::closing::What;
use super::STerm;
use crate::input::Action;
use crate::sidebar::Tab as View;

pub struct DevShot {
    path: PathBuf,
    demo: Vec<String>,
    frame: u32,
    /// The frame the screenshot is taken at: 90, plus about a second per `wait=<s>`, so background
    /// data such as usage can arrive first.
    shot_at: u32,
    requested: bool,
    /// Command lines from `S_TERM_RUN` (one per line), typed into the focused pane one at a time,
    /// each once the shell is back at an empty prompt.
    run: std::collections::VecDeque<String>,
    /// The frame the last line was typed at, so the next waits for its output.
    typed_at: u32,
    /// Keys from `key=<name>` steps (`key=Tab`, `key=ctrl+shift+C`), pressed one at a time as real key
    /// events (`feed`, before egui sees the frame's input), the frame the last went in, and the key to
    /// let go of on the next frame.
    keys: std::collections::VecDeque<(egui::Key, egui::Modifiers)>,
    key_at: u32,
    held: Option<(egui::Key, egui::Modifiers)>,
    /// `S_TERM_STATS=1`: each frame's time from its input to the end of its update, and from the end of the
    /// last one (tessellation, painting and presenting included), from the first `S_TERM_RUN` line typed to
    /// the shot, printed with the memory when the shot is taken.
    stats: Option<Stats>,
    /// `answer=<n>`: the option (from 1) to answer the first of this window's agents to show a menu with, as a
    /// click on its card's button would, once it does; and the frame it was sent at.
    answer: Option<usize>,
    answered_at: u32,
    /// Steps for the end of what `S_TERM_RUN` typed (`fold`, `scroll`), taken one every 20 frames, and the frame of the
    /// last one.
    after: std::collections::VecDeque<String>,
    after_at: u32,
    /// `point=<x>x<y>`: where the pointer rests.
    point: Option<egui::Pos2>,
    /// `until=<file>`: once the window is ready (which is printed), the shot waits for this file, up to two minutes, so that a
    /// script can press keys and click in between.
    until: Option<PathBuf>,
    ready: bool,
}

#[derive(Default)]
struct Stats {
    began: Option<std::time::Instant>,
    ended: Option<std::time::Instant>,
    update: Vec<f32>,
    interval: Vec<f32>,
}

impl Stats {
    fn report(&self) -> String {
        let pct = |v: &[f32]| {
            let mut v = v.to_vec();
            v.sort_by(f32::total_cmp);
            let at = |p: f32| v.get(((v.len() as f32 - 1.0) * p).round() as usize).copied().unwrap_or(0.0);
            format!("p50 {:.1} p95 {:.1} p99 {:.1} max {:.1} ms", at(0.5), at(0.95), at(0.99), at(1.0))
        };
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let kb = |k: &str| status.lines().find_map(|l| l.strip_prefix(k)).map_or(String::new(), |v| v.trim().to_string());
        format!("s-term stats: {} frames; update {}; frame interval {}; VmRSS {}; VmHWM {}", self.update.len(), pct(&self.update), pct(&self.interval), kb("VmRSS:"), kb("VmHWM:"))
    }
}

impl DevShot {
    pub fn from_env() -> Option<Self> {
        let path = std::env::var_os("S_TERM_SCREENSHOT")?;
        let demo = std::env::var("S_TERM_DEMO").unwrap_or_default().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        let demo: Vec<String> = demo;
        let shot_at = demo.iter().find_map(|s| s.strip_prefix("wait=")?.parse::<u32>().ok()).map_or(90, |s| 90 + s * 60);
        let run = std::env::var("S_TERM_RUN").unwrap_or_default().lines().map(str::to_string).filter(|l| !l.trim().is_empty()).collect();
        let keys = demo.iter().filter_map(|s| s.strip_prefix("key=")).filter_map(parse_key).collect();
        let stats = std::env::var_os("S_TERM_STATS").map(|_| Stats::default());
        let answer = demo.iter().find_map(|s| s.strip_prefix("answer=")?.parse::<usize>().ok()).filter(|&n| n > 0);
        let after = demo.iter().filter(|s| ["fold=", "scroll=", "find="].iter().any(|k| s.starts_with(k))).cloned().collect();
        let point = demo.iter().find_map(|s| s.strip_prefix("point=")?.split_once('x')).and_then(|(x, y)| Some(egui::pos2(x.parse().ok()?, y.parse().ok()?)));
        let demo_until = demo.iter().find_map(|s| s.strip_prefix("until=")).map(PathBuf::from);
        Some(Self { path: path.into(), demo, frame: 0, shot_at, requested: false, run, typed_at: 0, keys, key_at: 0, held: None, stats, answer, answered_at: 0, after, after_at: 0, point, until: demo_until, ready: false })
    }

    /// Puts the next `key=` press, or the release of the last, into this frame's input, as egui-winit
    /// would: one key every 10 frames, from frame 10 (after the steps have shown), once the `S_TERM_RUN`
    /// lines have been typed and had half a second to run.
    pub fn feed(&mut self, raw: &mut egui::RawInput) {
        if let Some(s) = &mut self.stats {
            s.began = Some(std::time::Instant::now());
        }
        if let Some(p) = self.point.filter(|_| self.frame > 5) {
            raw.events.retain(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerGone));
            raw.events.push(egui::Event::PointerMoved(p));
        }
        let (key, modifiers, pressed) = if let Some((key, modifiers)) = self.held.take() {
            (key, modifiers, false)
        } else if self.frame >= 10 && self.frame >= self.key_at + 10 && !self.keys.is_empty() && self.run.is_empty() && self.frame >= self.typed_at + 30 {
            let Some((key, modifiers)) = self.keys.pop_front() else { return };
            (self.held, self.key_at) = (Some((key, modifiers)), self.frame);
            (key, modifiers, true)
        } else {
            return;
        };
        raw.modifiers = modifiers;
        raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers });
    }

    /// How many sample agents the demo asks for: `agents` (six, one in each state and two waiting) or
    /// `agents=<n>` (up to ten).
    pub fn agents(&self) -> Option<usize> {
        self.demo.iter().find_map(|s| if s == "agents" { Some(6) } else { s.strip_prefix("agents=")?.parse().ok() })
    }
}

/// `Tab`, `ctrl+shift+C`, `alt+Enter`: egui's key name after any modifiers.
fn parse_key(s: &str) -> Option<(egui::Key, egui::Modifiers)> {
    let mut m = egui::Modifiers::NONE;
    let mut parts: Vec<&str> = s.split('+').collect();
    let key = egui::Key::from_name(parts.pop()?)?;
    for p in parts {
        match p.to_ascii_lowercase().as_str() {
            "ctrl" => (m.ctrl, m.command) = (true, true),
            "shift" => m.shift = true,
            "alt" => m.alt = true,
            _ => return None,
        }
    }
    Some((key, m))
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (n, t) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb88320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    !data.iter().fold(!0u32, |c, &b| table[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8))
}

/// Minimal PNG writer (RGBA8, stored/uncompressed deflate).
fn write_png(path: &std::path::Path, w: usize, h: usize, rgba: &[u8]) -> std::io::Result<()> {
    let mut raw = Vec::with_capacity((w * 4 + 1) * h);
    for row in rgba.chunks(w * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, c) in chunks.iter().enumerate() {
        z.push(u8::from(i + 1 == chunks.len()));
        let len = c.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    std::fs::write(path, out)
}

/// Sample launchers for screenshots (the config is never saved in screenshot mode).
fn demo_launchers() -> Vec<crate::config::Launcher> {
    use crate::config::{Launcher, RunIn};
    let here = std::env::current_dir().map(|d| crate::launchpad::tilde(&d)).unwrap_or_default();
    let l = |id, name: &str, dir: &str, cmds: &[&str], run_in| Launcher { id, name: name.into(), dir: dir.into(), commands: cmds.iter().map(|c| c.to_string()).collect(), run_in, extra: Default::default() };
    vec![
        l(1, "Dev server", &here, &["npm install", "npm run dev"], RunIn::Tab),
        l(2, "Release build", &here, &["cargo build --release", "./scripts/install.sh"], RunIn::Tab),
        l(3, "Ping localhost", "", &["ping -i 2 127.0.0.1"], RunIn::Split),
    ]
}

impl STerm {
    /// `n` sample agents (up to ten): one per pane in tab order, the rest in another
    /// window. The first six are in every state the roster shows: two wait with different questions,
    /// one works, one finished and one failed while the user wasn't looking, one is idle (it never
    /// reported). The next four add a long run with a full context, one with no reply yet, one finished
    /// and seen, and one that says what it does.
    fn agents_demo(&mut self, n: usize) {
        use crate::pricing::Cost;
        use crate::status::{State, Wait};
        use crate::usage::{Live, ModelTotal, PaneAgent};
        use crate::usage_ui::AgentPane;
        let now = crate::history::now();
        // (tool, title, model, context used and size, seconds since its last reply, state, what it waits for,
        // its message, seconds in that state, unseen, API cost, tokens)
        type Sample = (&'static str, &'static str, &'static str, u64, u64, i64, Option<State>, Option<Wait>, Option<&'static str>, i64, bool, Option<f64>, u64);
        let samples: [Sample; 10] = [
            ("claude", "Fix the login redirect", "claude-opus-5-5", 124_000, 200_000, 130, Some(State::Blocked), Some(Wait::Permission), Some("Allow Bash(cargo test --workspace)?"), 120, false, Some(4.12), 2_900_000),
            ("claude", "Add a dark mode toggle", "claude-sonnet-5-5", 36_000, 200_000, 5, Some(State::Working), None, None, 250, false, Some(0.58), 640_000),
            ("codex", "Refactor the config parser", "gpt-5.1-codex", 221_000, 272_000, 370, Some(State::Done), None, Some("Split Config::load into parse and validate; all 41 tests pass"), 360, true, Some(1.93), 3_400_000),
            ("agy", "agy", "gemini-4-neon-high", 48_000, 1_000_000, 70, Some(State::Error), None, Some("Model overloaded (529): stopped after 3 retries"), 65, true, None, 1_900_000),
            ("claude", "Write the release notes", "claude-opus-5-5", 410_000, 1_000_000, 430, Some(State::Blocked), Some(Wait::Question), Some("Which version should this release be: 0.9.0 or 1.0.0?"), 420, false, Some(9.87), 7_300_000),
            ("claude", "✳ Explain the scrollback reflow", "claude-sonnet-5-5", 18_000, 200_000, 1500, None, None, None, 0, false, Some(0.21), 210_000),
            ("claude", "Bump alacritty_terminal to 0.25", "claude-opus-5-5", 166_000, 200_000, 3, Some(State::Working), None, None, 1260, false, Some(2.40), 1_800_000),
            ("codex", "codex", "", 0, 0, 0, None, None, None, 0, false, None, 0),
            ("claude", "Update the shortcut table", "claude-haiku-4-5", 12_000, 200_000, 2400, Some(State::Done), None, Some("Added the Ctrl+Shift+J row to the README"), 2400, false, Some(0.04), 90_000),
            ("agy", "Write the Gemini provider tests", "gemini-4-neon-high", 92_000, 1_000_000, 8, Some(State::Working), None, Some("Running cargo test (3 of 9)"), 140, false, None, 600_000),
        ];
        let here = std::env::current_dir().ok().filter(|d| d.join(".git").exists());
        let real: Vec<String> = here.as_ref().and_then(|d| Some(crate::git::nul_split(&crate::git::git(d, &["status", "--porcelain", "-z", "-uall"])?).iter().filter_map(|l| Some(d.join(l.get(3..)?).to_string_lossy().into_owned())).collect())).unwrap_or_default();
        let (mut list, mut data, mut spent) = (Vec::new(), std::collections::HashMap::new(), Vec::new());
        let mut panes = Vec::new();
        for (ti, tab) in self.tabs.iter().enumerate() {
            let mut leaves = Vec::new();
            tab.root.leaves(&mut leaves);
            panes.extend(leaves.into_iter().map(|id| (None, id, ti)));
        }
        // Made-up process groups, and another window's pid, panes and tabs.
        let other = (0..).map(|j: usize| (Some(4242), 100 + j as u64, j / 2));
        for (i, ((window, id, ti), s)) in panes.into_iter().chain(other).zip(samples).take(n).enumerate() {
            let (tool, title, model, used, size, reply, state, wait, msg, held, unseen, cost, toks) = s;
            let pgid = 990_000 + i as u32;
            let since = state.map(|_| now - held);
            // The permission it waits on, as Claude Code's dialog offers it (this window's panes only).
            let menu = (wait == Some(Wait::Permission) && window.is_none()).then(|| crate::ctl::Menu {
                options: ["Yes", "Yes, and don't ask again for cargo test commands in ~/code/app", "No, and tell Claude what to do differently (esc)"].map(String::from).to_vec(),
                selected: 0,
                question: vec!["Bash command".into(), "cargo test --workspace".into(), "Do you want to proceed?".into()],
            });
            let (hue, name) = (Some(i), super::ident::agent_name(tool, title));
            list.push(AgentPane { window, pane: id, tool, pgid, tab: ti, title: title.into(), state, wait, msg: msg.map(str::to_string), since, unseen, menu, hue, name });
            let label = if title == "agy" { "Port the renderer to wgpu".into() } else { String::new() };
            let totals = vec![ModelTotal { model: model.into(), input: toks, requests: 12, cost: cost.map(|c| Cost { input: c, ..Default::default() }), ..Default::default() }];
            // Files each Claude Code agent edited (two in one repo, different files), the latest first: only its
            // transcripts name them so far.
            let changed: &[&str] = match (tool, i % 3) {
                ("claude", 0) => &["src/app/panes.rs", "src/render.rs", "src/pane.rs", "README.md"],
                ("claude", 1) => &["src/usage_ui.rs"],
                _ => &[],
            };
            // (In a repository with changes, they share those out: the first two of them.)
            let changed: Vec<String> = if real.is_empty() { changed.iter().map(|f| format!("/home/user/s-term/{f}")).collect() } else { real.iter().enumerate().filter(|(k, _)| i < 2 && k % 5 % 2 == i).map(|(_, f)| f.clone()).collect() };
            let changed_at = changed.iter().map(|_| now - 200).collect();
            let live = (!model.is_empty()).then(|| Live { label, model: model.into(), context_tokens: used, context_size: Some(size), context_pct: None, last_ts: now - reply, requests: 12, totals, here: false, changed, changed_at, step: Some(("Editing the settings page".into(), now - 5)) });
            if !model.is_empty() {
                spent.push(crate::usage::Spent { tool, id: pgid.to_string(), last_ts: now - reply, totals: live.as_ref().map(|l: &Live| l.totals.clone()).unwrap_or_default(), ..Default::default() });
            }
            data.insert(pgid, PaneAgent { tool, folder: Some("s-term".into()), conv: Some(pgid.to_string()), live });
        }
        // This window's samples take their colours as `track_agents` gives them: free of the other windows' ones.
        let others: Vec<usize> = list.iter().filter(|a| a.window.is_some()).filter_map(|a| a.hue).collect();
        for a in list.iter_mut().filter(|a| a.window.is_none()) {
            a.hue = Some(self.idents.slot(a.pane, others.iter().copied()));
        }
        // What each changed: lines in the project in view, only the number of files in another.
        let edits = [(0, 4, Some((120, 8))), (1, 1, Some((34, 12))), (2, 6, Some((212, 97))), (4, 1, Some((18, 0))), (6, 3, None), (8, 1, Some((6, 2)))];
        self.idents.edits_demo = Some(edits.map(|(i, files, lines)| (990_000 + i, super::ident::Edits { files, lines, at: now - 200 })).into_iter().collect());
        self.sidebar.usage_ui.demo_spent = spent;
        self.sidebar.agents_demo(list, data, here);
        // (So that those in the other window can be written to as well.)
        self.config.agent_messages = true;
        // The plan: 71 % of its 5 hours gone with 1 h 46 min to go, and 38 % of its week.
        let l = |pct, h: f32| crate::usage::Limit { pct, resets_at: Some(now + (h * 3600.0) as i64) };
        self.sidebar.usage_ui.demo_limits = Some(crate::usage::Limits { five_hour: Some(l(71.0, 1.77)), seven_day: Some(l(38.0, 83.0)), updated: now });
    }

    pub(super) fn devshot(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.devshot.take() else { return };
        d.frame += 1;
        ctx.request_repaint();
        // (It needs the project's changes, which are read in the background.)
        if let Some(i) = d.demo.iter().position(|s| s.starts_with("diff=")).filter(|_| d.frame > 3) {
            if self.sidebar.diff_demo(&d.demo[i][5..]) {
                d.demo.remove(i);
            }
        }
        // (`range=branch` and `range=commit`, after `review`: what the branch has of its own, and the last commit.)
        if let Some(i) = d.demo.iter().position(|s| s.starts_with("range=")).filter(|_| d.frame > 3) {
            if self.sidebar.range_demo(&d.demo[i][6..]) {
                d.demo.remove(i);
            }
        }
        // (So do remarks: `remark=<file>:<n>:<text>`, on its nth added line; `remarking=` is still being written.)
        if let Some(i) = d.demo.iter().position(|s| s.starts_with("remark")).filter(|_| d.frame > 6) {
            let step = d.demo[i].clone();
            let parts: Vec<&str> = step.split_once('=').map_or("", |s| s.1).splitn(3, ':').collect();
            if let [file, n, text] = parts[..] {
                if self.sidebar.remark_demo(file, n.parse().unwrap_or(0), text, step.starts_with("remarking")) {
                    d.demo.remove(i);
                }
            }
        }
        if d.frame == 3 {
            for step in d.demo.clone() {
                match step.as_str() {
                    "ai" => self.sidebar.show_view(View::Ai),
                    "activity" => ["usage/models", "usage/days"].iter().for_each(|k| s_style::panel::set_open(ctx, k, true)),
                    s if s == "agents" || s.starts_with("agents=") => self.agents_demo(d.agents().unwrap_or(6)),
                    "changes" => self.sidebar.show_changes_list(),
                    "review" => self.sidebar.show_review(None),
                    s if s.starts_with("reviewproject=") => self.review_project(PathBuf::from(&s[14..])),
                    // Review filtered to the nth sample agent (after `agents`): its pane is the one beside it.
                    s if s.starts_with("reviewof=") => self.sidebar.show_changes_of(990_000 + s[9..].parse::<u32>().unwrap_or(1).saturating_sub(1)),
                    // The stage's More menu, open.
                    "more" => ctx.memory_mut(|m| m.open_popup(super::stage::more_id())),
                    "files" => self.sidebar.show_view(View::Files),
                    "branches" => self.sidebar.show_branches(false, None),
                    "cleanup" => self.sidebar.show_branches(true, None),
                    s if s.starts_with("removetree=") => self.sidebar.show_branches(false, Some(s[11..].into())),
                    // The dialog for a new task with this typed, and the first finished agent's field with this in it (after `agents`).
                    s if s.starts_with("newtask=") => self.new_task_demo(&s[8..]),
                    s if s.starts_with("reply=") => self.reply_demo(&s[6..]),
                    s if s == "newbranch" || s.starts_with("newbranch=") => self.new_branch(s.strip_prefix("newbranch=").map(String::from)),
                    "launch" => self.sidebar.show_view(View::Launch),
                    "history" => self.sidebar.show_view(View::History),
                    // Sample History entries (in memory), and the startup popup with `restoreoffer`.
                    "historydemo" => {
                        self.history_demo(false, 0);
                        self.sidebar.show_view(View::History);
                    }
                    s if s.starts_with("historydemo=") => {
                        self.history_demo(false, s[12..].parse().unwrap_or(0));
                        self.sidebar.show_view(View::History);
                    }
                    // Another folder under the project's in Files, and the field that adds one.
                    s if s.starts_with("beside=") => self.config.explorer_folders.push(s[7..].into()),
                    "addfolder" => self.sidebar.start_adding(),
                    // The side panel this wide.
                    s if s.starts_with("inspector=") => {
                        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(s[10..].parse().unwrap_or(super::regions::INSPECTOR_W), 100.0));
                        ctx.data_mut(|d| d.insert_persisted(super::regions::inspector_id(), egui::containers::panel::PanelState { rect }));
                    }
                    // What was in the third entry, open under its row.
                    "historyopen" => {
                        if let Some(e) = self.hist.store.entries.get(2) {
                            crate::history::open_row(ctx, e.id);
                        }
                    }
                    "restoreoffer" => self.history_demo(true, 0),
                    // A new pane's page with sample projects, or as somebody new to S-term sees it.
                    "startdemo" => self.start_demo(false),
                    "startdemo=new" => self.start_demo(true),
                    // The note of what the first sample agent did meanwhile (after `agents`).
                    "away" => self.away_demo(),
                    // The question before the active tab closes (`closing=window`: the window), as if each of its panes ran something.
                    s if s == "closing" || s == "closing=window" => {
                        (self.config.confirm_close, self.closing.demo) = (true, true);
                        let tab = self.tab().map(|t| t.id).into_iter().collect();
                        self.ask_close(if s == "closing" { What::Tabs(tab) } else { What::Window });
                    }
                    // The focused pane dragged onto the next one (after `split`), to that side of it or its `middle`.
                    s if s.starts_with("moving=") => self.moving_demo(&s[7..]),
                    // The card of shortcuts, as if Ctrl+Shift were held.
                    "keyhints" => self.hints.demo = true,
                    "launchdemo" => {
                        self.config.launchers = demo_launchers();
                        self.sidebar.show_view(View::Launch);
                    }
                    "launchnew" => {
                        let cwd = self.focused_cwd();
                        self.sidebar.new_launcher(cwd);
                    }
                    // Runs the harmless sample launcher (a ping in a split); needs `launchdemo` first.
                    "launchrun" => self.launch_op(3, crate::launchpad::Op::Run),
                    "settings" => self.settings_open = true,
                    "palette" => self.open_finder(),
                    "setup" => self.setup = Some(Default::default()),
                    s if s.starts_with("setup=") => self.setup = Some(super::setup::Setup::at(s[6..].parse().unwrap_or(0))),
                    "ask" => {
                        self.ask_demo();
                        self.palette.open_ask();
                    }
                    "split" => self.do_action(Action::SplitSideBySide, ctx),
                    "splitdown" => self.do_action(Action::SplitStacked, ctx),
                    "tab" => self.do_action(Action::NewTab, ctx),
                    "zoom" => self.do_action(Action::FontBigger, ctx),
                    s if s.starts_with("search=") => {
                        self.open_search();
                        self.search.query = s[7..].to_string();
                        self.search_refresh(true);
                    }
                    "attention" => {
                        // Mark an inactive tab's pane (or a split pane) as having finished work.
                        let target = self
                            .tabs
                            .iter()
                            .enumerate()
                            .find(|(i, _)| *i != self.active)
                            .map(|(_, t)| t.focus)
                            .or_else(|| self.panes.keys().copied().find(|id| self.tab().is_none_or(|t| t.focus != *id)));
                        if let Some(id) = target {
                            if let Some(p) = self.panes.get_mut(&id) {
                                p.attention = Some(crate::pane::Attention::Done { program: "cargo".into(), secs: 42, exit_code: Some(0) });
                            }
                            self.toasts.push(super::Toast {
                                pane: id,
                                att: crate::pane::Attention::Agent("Antigravity is ready".into()),
                                summary: "Antigravity is ready".into(),
                                body: "~/s-term".into(),
                                age: 1.0,
                                remaining: 3.6,
                            });
                        }
                    }
                    // A file in the viewer, at a line after the last colon (`view=src/app.rs:120`).
                    s if s.starts_with("view=") => {
                        let whole = |p: &str| std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p));
                        match s[5..].rsplit_once(':').and_then(|(p, n)| Some((p, n.parse().ok()?))) {
                            Some((p, n)) => self.sidebar.open_preview_at(whole(p), Some(n)),
                            None => self.sidebar.open_preview(whole(&s[5..])),
                        }
                    }
                    s if s.starts_with("viewfind=") => self.sidebar.viewer_find(&s[9..]),
                    s if s.starts_with("filter=") || s.starts_with("reveal=") || s == "filenotice" || s == "changedonly" => self.sidebar.explorer_demo(s),
                    s if s.starts_with("folder=") => crate::sidebar::Sidebar::add_folder(&mut self.config, PathBuf::from(&s[7..])),
                    s if s.starts_with("theme=") => self.config.wear_theme(&s[6..]),
                    s if s.starts_with("glass=") => {
                        let level = s_style::glass::Level::from_id(&s[6..]).unwrap_or_default();
                        self.config.glass = crate::config::Glass::ALL.into_iter().find(|g| g.level() == level).unwrap_or_default();
                    }
                    s if s.starts_with("section=") => self.settings_section_by_name(&s[8..]),
                    // The window's size in points, e.g. `size=1100x1300` to see all of a long panel.
                    s if s.starts_with("size=") => {
                        if let Some((w, h)) = s[5..].split_once('x').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
                        }
                    }
                    _ => {}
                }
            }
        }
        // Type the next `S_TERM_RUN` line once the shell shows its prompt again, and hold the
        // screenshot (for up to 30 s) until every line has been typed and has had a second to run.
        // A line that starts with `@N ` goes to the window's Nth pane instead (from 0, tab by tab, in layout order).
        if d.frame > 3 && d.frame >= d.typed_at + 30 {
            let next = d.run.front().map(|l| match l.strip_prefix('@').and_then(|r| r.split_once(' ')).and_then(|(n, rest)| Some((n.parse::<usize>().ok()?, rest))) {
                Some((n, rest)) => (Some(n), rest.to_string()),
                None => (None, l.clone()),
            });
            if let Some((n, line)) = next {
                let id = match n {
                    Some(n) => {
                        let mut leaves = Vec::new();
                        for t in &self.tabs {
                            t.root.leaves(&mut leaves);
                        }
                        leaves.get(n).copied()
                    }
                    None => self.tab().map(|t| t.focus),
                };
                if let Some(p) = id.and_then(|id| self.panes.get(&id)).filter(|p| p.at_empty_prompt()) {
                    p.write(format!("{line}\r").into_bytes());
                    d.run.pop_front();
                    d.typed_at = d.frame;
                }
            }
        }
        // `fold=<n>` folds the focused pane's nth command, `scroll=<n>` scrolls it up by n lines.
        if d.run.is_empty() && d.frame >= d.typed_at + 45 && d.frame >= d.after_at + 20 {
            if let (Some(step), Some(p)) = (d.after.pop_front(), self.tabs.get(self.active).and_then(|t| self.panes.get_mut(&t.focus))) {
                match step.split_once('=').map(|(k, v)| (k, v.parse::<i32>().unwrap_or(0))) {
                    Some(("fold", n)) => p.fold(n as u64, true),
                    Some(("scroll", n)) => p.scroll(n),
                    Some(("find", _)) => {
                        self.open_finder();
                        self.finder.query = step[5..].to_string();
                    }
                    _ => {}
                }
                d.after_at = d.frame;
            }
        }
        // `answer=<n>`: the agent's menu is read off its screen (`track_agents`) and answered through the same action a
        // click on the card sends, so the keys are pressed by `Handle::choose` as in use.
        if let Some(n) = d.answer {
            if let Some((pane, menu)) = self.sidebar.agents.iter().filter(|a| a.window.is_none()).find_map(|a| Some((a.pane, a.menu.clone()?))) {
                eprintln!("s-term answer: option {n} of {:?}", menu.options);
                let act = crate::sidebar::UiAction::Answer(pane, menu, n - 1);
                (d.answer, d.answered_at) = (None, d.frame);
                self.run_sidebar_actions(ctx, vec![act]);
            }
        }
        let answering = d.answer.is_some() || (d.answered_at > 0 && d.frame < d.answered_at + 90);
        if d.frame + 1 == d.shot_at && (!d.run.is_empty() || d.frame < d.typed_at + 60 || !d.keys.is_empty() || d.frame < d.key_at + 30 || !d.after.is_empty() || d.frame < d.after_at + 30 || answering) && d.frame < 1800 {
            d.shot_at += 1;
        }
        if d.until.is_some() && d.run.is_empty() && d.after.is_empty() && d.frame >= d.typed_at.max(d.after_at) + 40 && !d.requested {
            if !d.ready {
                d.ready = true;
                eprintln!("s-term: ready");
            }
            let there = d.until.as_ref().is_some_and(|f| f.exists());
            d.shot_at = if there { (d.frame + 10).min(d.shot_at) } else if d.frame < 9000 { d.frame + 20 } else { d.shot_at };
            if there {
                d.until = None;
            }
        }
        // Where each key left the focus: the tab, and the pane as `@N` counts them.
        if d.stats.is_some() && d.key_at > 0 && d.frame == d.key_at + 5 {
            let mut leaves = Vec::new();
            for t in &self.tabs {
                t.root.leaves(&mut leaves);
            }
            let focus = self.tab().map(|t| t.focus);
            let widget = ctx.memory(|m| m.focused()).map(|id| ctx.read_response(id).map_or_else(|| format!("{id:?}"), |r| format!("at {:.0?}", r.rect)));
            eprintln!("s-term key: tab {} pane @{}, widget {}", self.active + 1, leaves.iter().position(|id| Some(*id) == focus).map_or(-1, |i| i as i64), widget.unwrap_or_else(|| "none".into()));
        }
        if let (Some(s), true) = (&mut d.stats, d.typed_at > 0 && !d.requested) {
            let now = std::time::Instant::now();
            if let (Some(b), Some(e)) = (s.began, s.ended) {
                s.update.push(now.duration_since(b).as_secs_f32() * 1000.0);
                s.interval.push(now.duration_since(e).as_secs_f32() * 1000.0);
            }
            s.ended = Some(now);
        }
        if d.frame == d.shot_at && !d.requested {
            if let Some(s) = &d.stats {
                eprintln!("{}", s.report());
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            d.requested = true;
        }
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            match write_png(&d.path, img.size[0], img.size[1], &rgba) {
                Ok(()) => eprintln!("s-term: screenshot saved to {}", d.path.display()),
                Err(e) => eprintln!("s-term: screenshot failed: {e}"),
            }
            // (Whatever still runs in its panes: nobody is there to be asked.)
            self.closing.sure = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.devshot = Some(d);
    }
}
