//! History: closed tabs and panes, and the windows' last sessions, kept so they can be reopened.
//!
//! A closed pane can't come back to life (closing it hangs up its shell), so an entry keeps what it
//! takes to start it again: the split layout, and for each pane its folder, title and the program
//! that was running. For Claude Code and Codex that includes the conversation id, so reopening
//! resumes the conversation. Any other program is typed at the new prompt but not run.
//!
//! Files, in `~/.local/share/s-term/` and shared by every S-term window:
//! - `history.json`: the entries, newest first. Each change re-reads the file first, so windows
//!   don't drop each other's entries.
//! - `sessions/<pid>.json`: each open window's tabs, rewritten as they change, and their panes' text as
//!   it was at most `TEXTS_EVERY` ago. At startup the files of windows that are gone (a crash, a logout)
//!   become session entries, like a normal quit.
//!
//! This file holds the data, the files and the panel. The app (`app/history.rs`) records panes as
//! they close, keeps the session file, and restores entries.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{pos2, vec2, Color32, Id, Rect, Sense};
use s_style::panel::{Action, Body, Empty, Notice, Panel, Row, Section};
use s_style::tokens::{role, space};
use s_style::widgets;
use serde::{Deserialize, Serialize};

use crate::icons::Icon;
use crate::layout::{Node, Orientation};
use crate::pane::PaneId;
use crate::panels;
use crate::sidebar::UiAction;
use crate::theme::Theme;

/// Entries kept; the oldest go first.
const MAX_ENTRIES: usize = 60;
/// How often the file is checked for entries other windows added.
const RELOAD_EVERY: Duration = Duration::from_secs(2);
/// A change of titles alone (Claude Code animates its own) is written at most this often.
const TITLES_EVERY: Duration = Duration::from_secs(30);
/// How often the open panes' text is read again for the session file.
const TEXTS_EVERY: Duration = Duration::from_secs(20);
/// Longer command lines aren't typed again.
const MAX_COMMAND: usize = 400;

// ------------------------------------------------------------------------------------------- data

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum AgentKind {
    Claude,
    Codex,
    Antigravity,
}

impl AgentKind {
    /// As the rest of S-term calls it: its program.
    pub fn id(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Antigravity => "agy",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Antigravity => "Antigravity",
        }
    }
}

/// An AI agent's conversation, resumed on restore.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct Agent {
    pub kind: AgentKind,
    /// The conversation id (`claude --resume <id>`, `codex resume <id>`, `agy --resume <id>`).
    pub session: String,
}

/// One pane, as it was when it closed.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct PaneRec {
    pub cwd: Option<PathBuf>,
    /// The title the shell or the program gave it.
    pub title: String,
    /// The foreground program's command line; empty when the shell was at its prompt.
    pub command: Vec<String>,
    pub agent: Option<Agent>,
    /// Recent scrollback lines saved when the pane closed (restored above the new prompt), with escape codes for their colours.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scrollback: String,
    /// What the user called it, in a split tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A tab's split tree.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Layout {
    Pane(PaneRec),
    Split {
        side_by_side: bool,
        #[serde(with = "finite_ratio")]
        ratio: f32,
        a: Box<Layout>,
        b: Box<Layout>,
    },
}

/// A split's ratio as a number, always: serde_json writes NaN as `null` and can't read an f32 back from
/// it, which would make the whole entry unreadable. Anything not a number between 0 and 1 is an even split.
mod finite_ratio {
    use serde::{Deserialize, Deserializer, Serializer};

    fn fix(r: f32) -> f32 {
        if r.is_finite() && r > 0.0 && r < 1.0 {
            r
        } else {
            0.5
        }
    }

    pub fn serialize<S: Serializer>(r: &f32, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f32(fix(*r))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
        Ok(fix(Option::<f32>::deserialize(d)?.unwrap_or(0.5)))
    }
}

impl Layout {
    pub fn panes(&self) -> Vec<&PaneRec> {
        fn walk<'a>(l: &'a Layout, out: &mut Vec<&'a PaneRec>) {
            match l {
                Layout::Pane(p) => out.push(p),
                Layout::Split { a, b, .. } => {
                    walk(a, out);
                    walk(b, out);
                }
            }
        }
        let mut v = Vec::new();
        walk(self, &mut v);
        v
    }

    fn each_mut(&mut self, f: &mut impl FnMut(&mut PaneRec)) {
        match self {
            Layout::Pane(p) => f(p),
            Layout::Split { a, b, .. } => {
                a.each_mut(f);
                b.each_mut(f);
            }
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub struct TabRec {
    pub layout: Layout,
    /// The focused pane, counted in layout order.
    #[serde(default)]
    pub focus: usize,
    /// What the user called it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A whole tab (or the last pane of one).
    #[default]
    Tab,
    /// One pane of a split tab.
    Pane,
    /// All the tabs of a window that closed.
    Session,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Entry {
    pub id: u64,
    pub kind: Kind,
    /// When it closed (unix seconds).
    pub closed: i64,
    pub tabs: Vec<TabRec>,
    /// The tab that was active (sessions).
    pub active: usize,
    /// The startup popup offered this session already.
    pub offered: bool,
}

impl Entry {
    pub fn panes(&self) -> Vec<&PaneRec> {
        self.tabs.iter().flat_map(|t| t.layout.panes()).collect()
    }

    /// A lone shell at its prompt in the home folder isn't worth keeping.
    fn trivial(&self) -> bool {
        match self.panes().as_slice() {
            [] => true,
            [p] => p.command.is_empty() && p.agent.is_none() && p.cwd.as_deref().is_none_or(|d| d.parent().is_none() || home().as_deref() == Some(d)),
            _ => false,
        }
    }

    /// What it holds, titles and scrollback aside. Of two entries alike, only the newer is kept.
    fn signature(&self) -> String {
        let mut tabs = self.tabs.clone();
        for t in &mut tabs {
            t.layout.each_mut(&mut |p| {
                p.title.clear();
                p.scrollback.clear();
            });
        }
        serde_json::to_string(&tabs).unwrap_or_default()
    }

    /// Its panes' folder names, each once, in order.
    pub fn folders(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for p in self.panes() {
            let n = folder_name(p.cwd.as_deref());
            if !v.contains(&n) {
                v.push(n);
            }
        }
        v
    }

    /// The panel's two lines: what it is, and what was in it.
    pub fn describe(&self) -> (String, String) {
        let folders = self.folders();
        let list = |n: usize, sep: &str| {
            let mut s = folders.iter().take(n).cloned().collect::<Vec<_>>().join(sep);
            if folders.len() > n {
                s += &format!(" +{}", folders.len() - n);
            }
            s
        };
        let panes = self.panes();
        match (self.kind, panes.as_slice()) {
            (Kind::Session, _) => (format!("Session · {}", plural(self.tabs.len(), "tab")), list(4, ", ")),
            (_, [p]) => pane_lines(p),
            (_, ps) => {
                let mut progs: Vec<String> = Vec::new();
                for p in ps {
                    if let Some(n) = program(p).filter(|n| !progs.contains(n)) {
                        progs.push(n);
                    }
                }
                let what = if progs.is_empty() { String::new() } else { format!(" · {}", progs.join(", ")) };
                (list(3, " + "), format!("{}{what}", plural(ps.len(), "pane")))
            }
        }
    }
}

pub(crate) fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// `s-term` for `~/s-term`, `~` for the home folder.
fn folder_name(cwd: Option<&Path>) -> String {
    match cwd {
        None => "terminal".into(),
        Some(d) if home().as_deref() == Some(d) => "~".into(),
        Some(d) => d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| d.display().to_string()),
    }
}

/// A title worth showing: without the spinner or status mark in front (Claude Code's `✳`), and
/// not just the shell's `user@host:folder`.
pub fn clean_title(t: &str) -> Option<String> {
    let t = t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim();
    let plain = t.is_empty() || t == "shell" || (t.contains('@') && t.contains(':'));
    (!plain).then(|| t.to_string())
}

/// The short name of what a pane was running, for lists.
fn program(p: &PaneRec) -> Option<String> {
    if let Some(a) = &p.agent {
        return Some(match a.kind {
            AgentKind::Claude => "claude".into(),
            AgentKind::Codex => "codex".into(),
            AgentKind::Antigravity => "agy".into(),
        });
    }
    let first = p.command.first()?;
    Some(Path::new(first).file_name().map_or_else(|| first.clone(), |n| n.to_string_lossy().into_owned()))
}

/// A single pane's second line: the agent and its topic, the command, or the folder.
/// A pane's two lines in the History: what ran there (an agent's conversation, a command), then where it ran (and
/// which agent); a pane that ran nothing is its folder, then the folder's path.
fn pane_lines(p: &PaneRec) -> (String, String) {
    let folder = folder_name(p.cwd.as_deref());
    match (&p.agent, nothing_to_type(&p.command)) {
        (Some(a), _) => match clean_title(&p.title) {
            Some(t) => (t, format!("{} · {folder}", a.kind.name())),
            None => (format!("{} conversation", a.kind.name()), folder),
        },
        (None, false) => (command_line(&p.command), folder),
        (None, true) => (folder, p.cwd.as_deref().map(crate::launchpad::tilde).unwrap_or_default()),
    }
}

// ------------------------------------------------------------------------------- split tree

/// The layout of a split tree, with `rec` describing each pane.
pub fn layout_of(node: &Node, rec: &mut impl FnMut(PaneId) -> PaneRec) -> Layout {
    match node {
        Node::Leaf(id) => Layout::Pane(rec(*id)),
        Node::Split { orient, ratio, a, b } => {
            Layout::Split { side_by_side: *orient == Orientation::SideBySide, ratio: *ratio, a: Box::new(layout_of(a, rec)), b: Box::new(layout_of(b, rec)) }
        }
    }
}

/// A split tree shaped like `layout`, with a pane from `spawn` for each of its panes. A pane that
/// doesn't start leaves its sibling in its place; None when none started.
pub fn build(layout: &Layout, spawn: &mut impl FnMut(&PaneRec) -> Option<PaneId>) -> Option<Node> {
    match layout {
        Layout::Pane(p) => spawn(p).map(Node::Leaf),
        Layout::Split { side_by_side, ratio, a, b } => match (build(a, spawn), build(b, spawn)) {
            (Some(a), Some(b)) => {
                let orient = if *side_by_side { Orientation::SideBySide } else { Orientation::Stacked };
                Some(Node::Split { orient, ratio: ratio.clamp(0.05, 0.95), a: Box::new(a), b: Box::new(b) })
            }
            (x, None) | (None, x) => x,
        },
    }
}

// ---------------------------------------------------------------------------- what's running

/// What a pane's foreground process group `pgid` runs: its leader's command line, and the agent
/// conversation in it, if there is one.
pub fn probe(pgid: u32) -> (Vec<String>, Option<Agent>) {
    let argv = cmdline(pgid);
    // `claude`, `codex`, `agy`, or a wrapper running them (`node …/claude-code/cli.js`, `npx codex`).
    let first_name = argv.first().and_then(|a| Path::new(a).file_name()).and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let head = argv.iter().take(2).map(|a| a.to_ascii_lowercase()).collect::<Vec<_>>().join(" ");
    let agent = if head.contains("claude") {
        in_group(pgid, claude_session).map(|session| Agent { kind: AgentKind::Claude, session })
    } else if head.contains("codex") {
        in_group(pgid, codex_session).map(|session| Agent { kind: AgentKind::Codex, session })
    } else if first_name == "agy" || head.contains("antigravity") {
        in_group(pgid, agy_session).map(|session| Agent { kind: AgentKind::Antigravity, session })
    } else {
        None
    };
    (argv, agent)
}

/// A process's command line, split into arguments.
pub fn cmdline(pid: u32) -> Vec<String> {
    let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) else { return Vec::new() };
    let argv: Vec<String> = raw.split(|&b| b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    retitled(argv)
}

/// A program that renamed itself (`npm` shows `npm run dev` as a single argument) is split back.
fn retitled(argv: Vec<String>) -> Vec<String> {
    match argv.as_slice() {
        [one] if one.contains(' ') => one.split_whitespace().map(String::from).collect(),
        _ => argv,
    }
}

/// `find` on the group's leader, else on the other processes in the group.
fn in_group(pgid: u32, find: fn(u32) -> Option<String>) -> Option<String> {
    find(pgid).or_else(|| group(pgid).into_iter().find_map(find))
}

/// The other processes in process group `pgid`.
fn group(pgid: u32) -> Vec<u32> {
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else { return v };
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        // /proc/<pid>/stat: "pid (comm) state ppid pgrp ..."; comm may contain spaces.
        let pg = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| s.rsplit_once(')')?.1.split_whitespace().nth(2)?.parse::<u32>().ok());
        if pid != pgid && pg == Some(pgid) {
            v.push(pid);
        }
    }
    v
}

fn claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).or_else(|| home().map(|h| h.join(".claude")))
}

/// The conversation of the Claude Code process `pid`: Claude Code keeps `sessions/<pid>.json` up
/// to date while it runs (read only, never written).
fn claude_session(pid: u32) -> Option<String> {
    let raw = std::fs::read(claude_dir()?.join("sessions").join(format!("{pid}.json"))).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    v["sessionId"].as_str().filter(|s| valid_id(s)).map(String::from)
}

/// The conversation of the Codex process `pid`: the `rollout-…-<uuid>.jsonl` it has open.
fn codex_session(pid: u32) -> Option<String> {
    std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?.flatten().find_map(|e| rollout_id(&std::fs::read_link(e.path()).ok()?))
}

/// The conversation of the Antigravity process `pid`: it holds a lock on `presence/<id>.lock`
/// while a conversation is open (none on its start screen).
fn agy_session(pid: u32) -> Option<String> {
    std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?.flatten().find_map(|e| {
        let p = std::fs::read_link(e.path()).ok()?;
        let in_presence = p.parent().is_some_and(|d| d.ends_with("antigravity-cli/presence"));
        let id = p.file_name()?.to_str()?.strip_suffix(".lock")?;
        (in_presence && valid_id(id)).then(|| id.to_string())
    })
}

/// The conversation an AI CLI (`claude`, `codex` or `agy`, as `Pane::ai_tool` names it) has open in
/// process group `pgid`.
pub fn conversation(tool: &str, pgid: u32) -> Option<String> {
    match tool {
        "claude" => in_group(pgid, claude_session),
        "codex" => in_group(pgid, codex_session),
        "agy" => in_group(pgid, agy_session),
        _ => None,
    }
}

fn rollout_id(p: &Path) -> Option<String> {
    let name = p.file_name()?.to_str()?;
    let stem = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    let id = stem.get(stem.len().checked_sub(36)?..)?;
    (valid_id(id) && id.matches('-').count() == 4).then(|| id.to_string())
}

/// Conversation ids are typed into a shell, so only plain uuid-like ones are used.
fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

pub fn command_line(argv: &[String]) -> String {
    argv.iter().map(|a| crate::sidebar::quote(a)).collect::<Vec<_>>().join(" ")
}

/// The command that resumes `agent`'s conversation, keeping the flags it ran with that still
/// apply (model, permission mode). A prompt given on the command line isn't sent again.
pub fn resume_line(agent: &Agent, argv: &[String]) -> Option<String> {
    if !valid_id(&agent.session) {
        return None;
    }
    let mut out: Vec<String> = match agent.kind {
        AgentKind::Claude => vec!["claude".into(), "--resume".into(), agent.session.clone()],
        AgentKind::Codex => return Some(format!("codex resume {}", agent.session)),
        AgentKind::Antigravity => vec!["agy".into(), "--resume".into(), agent.session.clone()],
    };
    let mut args = argv.iter().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--dangerously-skip-permissions" => out.push(a.clone()),
            "--model" | "--permission-mode" if agent.kind == AgentKind::Claude => {
                if let Some(v) = args.next() {
                    out.extend([a.clone(), v.clone()]);
                }
            }
            "--model" | "--mode" | "--effort" if agent.kind == AgentKind::Antigravity => {
                if let Some(v) = args.next() {
                    out.extend([a.clone(), v.clone()]);
                }
            }
            s if agent.kind == AgentKind::Claude && (s.starts_with("--model=") || s.starts_with("--permission-mode=")) => out.push(a.clone()),
            s if agent.kind == AgentKind::Antigravity && (s.starts_with("--model=") || s.starts_with("--mode=") || s.starts_with("--effort=")) => out.push(a.clone()),
            _ => {}
        }
    }
    Some(command_line(&out))
}

/// Whether what a pane had in front is nothing to run again: no program, a shell by itself (the new pane is one), or the
/// distribution's helper that offers to install a command that isn't there.
fn nothing_to_type(argv: &[String]) -> bool {
    let base = |a: &String| Path::new(a).file_name().map_or_else(|| a.clone(), |n| n.to_string_lossy().into_owned());
    let Some((name, args)) = argv.split_first() else { return true };
    let shell = matches!(base(name).trim_start_matches('-'), "bash" | "zsh" | "fish" | "sh" | "dash" | "ksh" | "nu") && args.iter().all(|a| a.starts_with("--") || (a.starts_with('-') && !a.contains('c')));
    // (A helper that is a script comes after its interpreter.)
    shell || argv.iter().take(2).any(|a| matches!(base(a).as_str(), "pk-command-not-found" | "command-not-found" | "cnf-lookup" | "cnf"))
}

/// What to type into a restored pane, and whether to run it. An agent's conversation resumes;
/// any other program is only typed at the prompt, so it doesn't run again by surprise.
pub fn restore_line(p: &PaneRec) -> Option<(String, bool)> {
    let (line, run) = match p.agent.as_ref().and_then(|a| resume_line(a, &p.command)) {
        Some(l) => (l, true),
        None if nothing_to_type(&p.command) => return None,
        None => (command_line(&p.command), false),
    };
    // A control character (a newline) would run the line on its own. Quoting escapes them now, but a
    // command whose arguments hold any isn't one to offer again.
    let odd = p.command.iter().any(|a| a.chars().any(char::is_control));
    (!odd && !line.is_empty() && line.len() <= MAX_COMMAND && !line.chars().any(char::is_control)).then_some((line, run))
}

// ------------------------------------------------------------------------------------------ files

#[derive(Deserialize, Default)]
struct HistoryFile {
    #[serde(default)]
    entries: Vec<serde_json::Value>,
}

#[derive(Serialize)]
struct HistoryOut {
    entries: Vec<serde_json::Value>,
}

/// Holds `history.lock` in `dir` (made if missing) while it lives, so that one window's read, change and
/// write of `history.json` doesn't interleave with another's.
pub(crate) struct FileLock {
    /// The lock is let go when the file closes, with the window or at the end of the change.
    _file: Option<std::fs::File>,
}

impl FileLock {
    fn take(dir: &Path) -> Self {
        Self::at(&dir.join("history.lock"))
    }

    /// Holds `path` (created if needed) locked against the other windows until dropped.
    pub(crate) fn at(path: &Path) -> Self {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path).ok();
        if let Some(f) = &f {
            use std::os::unix::io::AsRawFd;
            // Waits for the other windows' changes while they get on: each write renames a file into the folder, which its time shows,
            // and on a busy disk one can take a second or two. This runs on the UI thread, and a window stopped while it holds the
            // lock must not freeze every other one: after two and a half seconds in which nothing changed, or ten in all (and if
            // locking fails), it goes on without the lock, as it always did.
            let stamp = || path.parent().and_then(|d| d.metadata().ok()?.modified().ok());
            let (mut seen, mut idle) = (stamp(), 0);
            for _ in 0..1000 {
                if idle == 250 || unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
                let now = stamp();
                idle = if now == seen { idle + 1 } else { 0 };
                seen = now;
            }
        }
        FileLock { _file: f }
    }
}

#[derive(Serialize, Deserialize)]
struct SessionFile {
    pid: u32,
    updated: i64,
    #[serde(default)]
    active: usize,
    #[serde(default)]
    tabs: Vec<TabRec>,
}

/// `~/.local/share/s-term`.
pub fn default_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()).map(PathBuf::from).or_else(|| home().map(|h| h.join(".local/share")))?;
    Some(base.join("s-term"))
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Writes the file whole (a temp file, then a rename), readable by the user only: it holds folder
/// names and command lines.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(bytes)?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// The window `pid` is gone, but its panes aren't (`hold.rs`): its session file goes, so that nothing offers them again.
pub fn forget_session(pid: u32) {
    if let Some(d) = default_dir() {
        let _ = std::fs::remove_file(d.join(format!("sessions/{pid}.json")));
    }
}

/// Whether `pid` is a running S-term.
fn s_term_alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim_end() == "s-term")
}

/// Reads the end of a pane's text, as its entry keeps it, from any thread.
pub type Reader = Arc<dyn Fn() -> String + Send + Sync>;

/// This window's open tabs, as the session file is to have them.
#[derive(Default)]
struct Open {
    tabs: Vec<TabRec>,
    active: usize,
    /// Each pane, tab by tab in layout order.
    panes: Vec<(PaneId, Reader)>,
    /// The tabs changed since they were last written.
    fresh: bool,
}

/// What the window shares with the thread that writes its session file. The thread reads the panes' text itself, so that a
/// window that isn't drawn (which runs no `update()`) keeps what its panes print too.
struct Keeper {
    open: Mutex<Open>,
    wake: Condvar,
    /// The file is gone for good: the window is closing, or its tabs aren't to be kept. Held during each write.
    over: Mutex<bool>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Keeper {
    fn start(file: PathBuf) -> Arc<Self> {
        let keeper = Arc::new(Keeper { open: Default::default(), wake: Condvar::new(), over: Mutex::new(false) });
        let me = keeper.clone();
        if let Err(e) = std::thread::Builder::new().name("s-term-session".into()).spawn(move || me.run(&file)) {
            eprintln!("s-term: history: the session file isn't kept: {e}");
        }
        keeper
    }

    /// Writes the file when the tabs change, and every `TEXTS_EVERY` when a pane's text did.
    fn run(&self, file: &Path) {
        let mut texts: HashMap<PaneId, String> = HashMap::new();
        let mut read: Option<Instant> = None;
        let mut written: Option<(Vec<TabRec>, usize)> = None;
        loop {
            let left = read.map_or(TEXTS_EVERY, |t| TEXTS_EVERY.saturating_sub(t.elapsed()));
            let (mut tabs, active, panes) = {
                let (mut open, _) = self.wake.wait_timeout_while(lock(&self.open), left, |o| !o.fresh).unwrap_or_else(|e| e.into_inner());
                open.fresh = false;
                (open.tabs.clone(), open.active, open.panes.clone())
            };
            if *lock(&self.over) {
                return;
            }
            if read.is_none_or(|t| t.elapsed() >= TEXTS_EVERY) {
                texts = panes.iter().map(|(id, text)| (*id, text())).collect();
                read = Some(Instant::now());
            }
            let mut order = panes.iter();
            for t in &mut tabs {
                t.layout.each_mut(&mut |p| {
                    let text = order.next().and_then(|(id, _)| texts.get(id));
                    // (An agent's conversation comes back itself, as when its pane is closed.)
                    if p.agent.is_none() {
                        p.scrollback = text.cloned().unwrap_or_default();
                    }
                });
            }
            let now_open = (tabs, active);
            if now_open.0.is_empty() || written.as_ref() == Some(&now_open) {
                continue;
            }
            let over = lock(&self.over);
            if *over {
                return;
            }
            let json = serde_json::to_vec(&SessionFile { pid: std::process::id(), updated: now(), active, tabs: now_open.0.clone() }).unwrap_or_default();
            if let Err(e) = write_private(file, &json) {
                eprintln!("s-term: history: {}: {e}", file.display());
            }
            drop(over);
            written = Some(now_open);
        }
    }

    /// Nothing is written any more once this returns.
    fn stop(&self) {
        *lock(&self.over) = true;
        lock(&self.open).fresh = true;
        self.wake.notify_all();
    }
}

fn new_id(v: &[Entry]) -> u64 {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64);
    ms.max(v.iter().map(|e| e.id).max().unwrap_or(0) + 1)
}

/// The entries, and this window's session file.
#[derive(Default)]
pub struct History {
    /// Newest first.
    pub entries: Vec<Entry>,
    /// Entries in the file that this version can't read (a newer S-term wrote them): kept as they are
    /// and written back, so an older window never drops them.
    foreign: Vec<serde_json::Value>,
    /// The file exists but couldn't be read (not a missing file): nothing is written over it.
    unreadable: bool,
    /// Where the files are. None keeps everything in memory (screenshots, tests).
    dir: Option<PathBuf>,
    /// `history.json`'s modification time when last read or written.
    seen: Option<SystemTime>,
    checked: Option<Instant>,
    /// Writes this window's session file.
    keeper: Option<Arc<Keeper>>,
    /// The session as last handed to it: in full, without titles, and when.
    session_full: String,
    session_key: String,
    session_at: Option<Instant>,
    /// What was last deleted here, until it can't be taken back any more (`panels::undo_stands`).
    gone: Option<Gone>,
}

/// Entries that were deleted, with those this version can't read when all of them were.
struct Gone {
    entries: Vec<Entry>,
    foreign: Vec<serde_json::Value>,
    since: Instant,
}

impl Gone {
    /// What the foot with Undo says.
    fn words(&self) -> String {
        match &self.entries[..] {
            [one] => format!("Deleted “{}”", named(one, None).0),
            all => format!("Cleared {} things you closed", all.len()),
        }
    }
}

impl History {
    /// The history kept in `dir` (None: in memory only).
    pub fn open(dir: Option<PathBuf>) -> Self {
        let mut h = Self { dir, ..Default::default() };
        h.reload();
        h
    }

    fn file(&self) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join("history.json"))
    }

    fn sessions_dir(&self) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join("sessions"))
    }

    /// This window's session file.
    fn session_file(&self) -> Option<PathBuf> {
        Some(self.sessions_dir()?.join(format!("{}.json", std::process::id())))
    }

    /// Reads the file. Each entry is read on its own, so one this version can't read costs only itself
    /// (it's kept as it is, in `foreign`). A file that isn't JSON at all (cut short, say) is moved aside
    /// as `history.json.bad-<time>` rather than written over; one that can't be read at all is left alone.
    fn reload(&mut self) {
        let Some(p) = self.file() else { return };
        self.seen = mtime(&p);
        (self.entries, self.foreign, self.unreadable) = (Vec::new(), Vec::new(), false);
        let bytes = match std::fs::read(&p) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                eprintln!("s-term: history: {}: {e}; not saving History until it can be read", p.display());
                self.unreadable = true;
                return;
            }
        };
        match serde_json::from_slice::<HistoryFile>(&bytes) {
            Ok(f) => {
                for v in f.entries {
                    match serde_json::from_value::<Entry>(v.clone()) {
                        Ok(e) => self.entries.push(e),
                        Err(_) => self.foreign.push(v),
                    }
                }
            }
            Err(e) => {
                let aside = p.with_extension(format!("json.bad-{}", now()));
                eprintln!("s-term: history: {}: {e}; moved to {}", p.display(), aside.display());
                if std::fs::rename(&p, &aside).is_err() {
                    self.unreadable = true;
                }
            }
        }
    }

    /// Makes a change on top of what's on disk (another window may have written since) and saves it.
    fn change(&mut self, f: impl FnOnce(&mut Vec<Entry>)) {
        self.change_all(|v, _| f(v));
    }

    /// `change`, with the entries this version can't read too.
    fn change_all(&mut self, f: impl FnOnce(&mut Vec<Entry>, &mut Vec<serde_json::Value>)) {
        let _lock = self.dir.as_deref().map(FileLock::take);
        self.reload();
        f(&mut self.entries, &mut self.foreign);
        // Newest first, the ones this version can't read in their place by time. Stable: a new entry stays
        // above older ones from the same second.
        let closed = |v: &serde_json::Value| v["closed"].as_i64().unwrap_or(0);
        let mut all: Vec<(i64, Result<Entry, serde_json::Value>)> =
            self.entries.drain(..).map(|e| (e.closed, Ok(e))).chain(self.foreign.drain(..).map(|v| (closed(&v), Err(v)))).collect();
        all.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
        all.truncate(MAX_ENTRIES);
        let entries: Vec<serde_json::Value> = all.iter().map(|(_, e)| e.as_ref().map_or_else(|v| v.clone(), |e| serde_json::to_value(e).unwrap_or_default())).collect();
        for (_, e) in all {
            match e {
                Ok(e) => self.entries.push(e),
                Err(v) => self.foreign.push(v),
            }
        }
        let Some(p) = self.file() else { return };
        if self.unreadable {
            return;
        }
        let json = serde_json::to_vec_pretty(&HistoryOut { entries }).unwrap_or_default();
        if let Err(e) = write_private(&p, &json) {
            eprintln!("s-term: history: {}: {e}", p.display());
        }
        self.seen = mtime(&p);
    }

    /// Picks up entries other windows added (checks the file every couple of seconds).
    pub fn refresh(&mut self) {
        self.let_go();
        if self.checked.is_some_and(|t| t.elapsed() < RELOAD_EVERY) {
            return;
        }
        self.checked = Some(Instant::now());
        if self.file().is_some_and(|p| mtime(&p) != self.seen) {
            self.reload();
        }
    }

    /// Adds an entry on top (and drops an older one just like it). A lone idle shell at home isn't kept.
    pub fn push(&mut self, mut e: Entry) {
        if e.trivial() {
            return;
        }
        let sig = e.signature();
        self.change(|v| {
            e.id = new_id(v);
            v.retain(|x| x.signature() != sig);
            v.insert(0, e);
        });
    }

    /// Removes an entry and hands it over (to be restored).
    pub fn take(&mut self, id: u64) -> Option<Entry> {
        let mut out = None;
        self.change(|v| {
            if let Some(i) = v.iter().position(|e| e.id == id) {
                out = Some(v.remove(i));
            }
        });
        out
    }

    /// Deletes an entry; `put_back` brings it back for a while.
    pub fn forget(&mut self, id: u64) {
        if let Some(e) = self.take(id) {
            self.gone = Some(Gone { entries: vec![e], foreign: vec![], since: Instant::now() });
        }
    }

    /// Deletes all of them; `put_back` brings them back for a while.
    pub fn clear(&mut self) {
        let mut gone = Gone { entries: vec![], foreign: vec![], since: Instant::now() };
        self.change_all(|v, foreign| (gone.entries, gone.foreign) = (std::mem::take(v), std::mem::take(foreign)));
        self.gone = Some(gone);
    }

    /// Takes back the last `forget` or `clear`: each entry where its time puts it, unless one like it was closed since.
    pub fn put_back(&mut self) {
        let Some(gone) = self.gone.take() else { return };
        self.change_all(|v, foreign| {
            let there: Vec<String> = v.iter().map(Entry::signature).collect();
            v.extend(gone.entries.into_iter().filter(|e| !there.contains(&e.signature())));
            foreign.extend(gone.foreign);
        });
    }

    /// What was deleted is let go for good once its Undo has gone.
    fn let_go(&mut self) {
        self.gone.take_if(|g| g.since.elapsed() > panels::UNDO_FOR);
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// The session to offer at startup: the newest entry, if it's a window's session not offered before.
    pub fn offer(&self) -> Option<&Entry> {
        self.entries.first().filter(|e| e.kind == Kind::Session && !e.offered)
    }

    pub fn mark_offered(&mut self, id: u64) {
        self.change(|v| v.iter_mut().filter(|e| e.id == id).for_each(|e| e.offered = true));
    }

    /// The session files of windows that are gone (a crash, a logout) become session entries.
    pub fn adopt_orphans(&mut self) {
        let Some(dir) = self.sessions_dir() else { return };
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let me = std::process::id();
        let mut found = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Some(pid) = p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<u32>().ok()) else { continue };
            // (Nor one whose panes run on without it: they come back themselves.)
            if pid == me || s_term_alive(pid) || crate::hold::held(pid) {
                continue;
            }
            if let Some(s) = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<SessionFile>(&b).ok()) {
                found.push(Entry { kind: Kind::Session, closed: s.updated, tabs: s.tabs, active: s.active, ..Default::default() });
            }
            let _ = std::fs::remove_file(&p);
        }
        for e in found {
            self.push(e);
        }
    }

    /// Whether another S-term window is open.
    pub fn others_running(&self) -> bool {
        let me = std::process::id();
        let Some(Ok(rd)) = self.sessions_dir().map(std::fs::read_dir) else { return false };
        rd.flatten().filter_map(|e| e.path().file_stem()?.to_str()?.parse::<u32>().ok()).any(|pid| pid != me && s_term_alive(pid))
    }

    /// Keeps this window's session file up to date, with the text of its `panes` (each one, tab by tab in layout order).
    /// Cheap to call often: the file is written on a thread of its own, and only on change.
    pub fn keep_session(&mut self, tabs: Vec<TabRec>, active: usize, panes: Vec<(PaneId, Reader)>) {
        let Some(file) = self.session_file() else { return };
        let full = serde_json::to_string(&(&tabs, active)).unwrap_or_default();
        let fresh = full != self.session_full && {
            let mut untitled = tabs.clone();
            for t in &mut untitled {
                t.layout.each_mut(&mut |p| p.title.clear());
            }
            let key = serde_json::to_string(&(&untitled, active)).unwrap_or_default();
            let due = key != self.session_key || self.session_at.is_none_or(|t| t.elapsed() >= TITLES_EVERY);
            self.session_key = key;
            due
        };
        let keeper = self.keeper.get_or_insert_with(|| Keeper::start(file));
        let mut open = lock(&keeper.open);
        open.panes = panes;
        if fresh {
            (open.tabs, open.active, open.fresh) = (tabs, active, true);
            keeper.wake.notify_one();
            (self.session_full, self.session_at) = (full, Some(Instant::now()));
        }
    }

    /// This window's session file goes, until `keep_session` is called again.
    pub fn drop_session(&mut self) {
        let Some(keeper) = self.keeper.take() else { return };
        keeper.stop();
        (self.session_full, self.session_key, self.session_at) = (String::new(), String::new(), None);
        if let Some(p) = self.session_file() {
            let _ = std::fs::remove_file(p);
        }
    }

    /// The window goes and its panes run on: its session file stays, for when they end before another window has them (the PC is
    /// turned off). The window that takes them over removes it (`forget_session`).
    pub fn leave_session(&mut self) {
        if let Some(k) = self.keeper.take() {
            k.stop();
        }
    }

    /// The window is closing: its session file goes, and its open tabs become a session entry.
    pub fn end_session(&mut self, tabs: Vec<TabRec>, active: usize) {
        self.push(Entry { kind: Kind::Session, closed: now(), tabs, active, ..Default::default() });
        self.drop_session();
    }
}

// ------------------------------------------------------------------------------------------ panel

/// What the panel asks the app to do with an entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    /// Reopen it as new tabs.
    Restore,
    /// Reopen a single pane as a split of the focused one.
    Split,
    /// Open the Launchpad's editor on a launcher for its folder.
    Launcher,
    Delete,
    /// Delete every entry (the id doesn't matter).
    Clear,
    /// Take back the last Delete or Clear (the id doesn't matter).
    PutBack,
}

#[derive(Default)]
pub struct HistoryUi {
    /// What is looked for among what was closed.
    find: String,
    /// The search has the keyboard, so keys must not also reach the shell.
    pub typing: bool,
}

/// With more entries than this there is a search.
const SEARCH_OVER: usize = 10;

/// The History view: the last thing closed and its button, then the rest by day. `here` is the project the focused pane
/// works in, whose name goes without saying. Returns whether the panel is to be hidden.
pub fn panel(ui: &mut egui::Ui, theme: &Theme, st: &mut HistoryUi, hist: &History, here: Option<&Path>, actions: &mut Vec<UiAction>) -> bool {
    st.typing = false;
    let now = now();
    let gone = hist.gone.as_ref().filter(|g| panels::undo_stands(ui.ctx(), g.since)).map(Gone::words);
    let last = hist.entries.first();
    let answer = last.map_or(String::new(), |e| {
        let name = named(e, here).0;
        match crate::words::ago(now - e.closed) {
            just if just == "now" => format!("Just closed: {name}"),
            ago => format!("Closed {ago}: {name}"),
        }
    });
    let note = last.map_or(String::new(), |e| about(e, here));
    let mut put_back = false;
    let foot = if gone.is_some() { panels::UNDO_H } else { 0.0 };
    let out = Panel::new("history", "History").answer(&answer).note(&note).closes(panels::HIDE).show_with_foot(ui, theme, foot, |ui| put_back = panels::undo(ui, theme, gone.as_deref().unwrap_or_default()), |p| {
        if hist.unreadable {
            p.notice(Notice::failed("The history can't be read").text("What you close now is kept only until this window closes. Its file is ~/.local/share/s-term/history.json."));
        }
        let Some(last) = last else {
            p.empty(Empty::new("Nothing closed yet").icon(Icon::History).hint("What you close waits here: its folders and splits come back, and Claude Code and Codex conversations go on where they were."));
            return;
        };
        reopen_last(p, theme, last, actions);
        let many = hist.entries.len() > SEARCH_OVER;
        if many {
            p.space(space::L);
            p.ui(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), panels::FIELD_H), Sense::hover());
                let id = Id::new("s-term-history-find");
                panels::search(ui, theme, id, r, &mut st.find, "Find what you closed", "");
                st.typing = ui.memory(|m| m.has_focus(id));
            });
        } else {
            st.find.clear();
        }
        let words: Vec<String> = st.find.split_whitespace().map(folded).collect();
        if !words.is_empty() {
            let hits: Vec<&Entry> = hist.entries.iter().filter(|e| matches(e, &words)).collect();
            p.space(space::M);
            for e in &hits {
                row(p, theme, e, here, &crate::words::ago(now - e.closed), actions);
            }
            if hits.is_empty() {
                p.text("Nothing you closed has these words.");
            }
            return;
        }
        let today = crate::usage::day_of(now);
        let mut rest = &hist.entries[1..];
        while let Some(first) = rest.first() {
            let day = day_name(today - crate::usage::day_of(first.closed));
            let n = rest.iter().position(|e| day_name(today - crate::usage::day_of(e.closed)) != day).unwrap_or(rest.len());
            let (these, later) = rest.split_at(n);
            rest = later;
            let count = n.to_string();
            let s = Section::new(day).closed_note(&count);
            p.section(if day == "Older" { s.closed() } else { s }, |p| {
                for e in these {
                    let when = match day {
                        "Yesterday" => crate::words::when(e.closed, now).split(' ').next_back().unwrap_or_default().to_string(),
                        "This week" => crate::words::when(e.closed, now),
                        _ => crate::words::ago(now - e.closed),
                    };
                    row(p, theme, e, here, &when, actions);
                }
            });
        }
        p.space(space::XL);
        if p.row(Row::new("Clear history").key("clear").icon(Icon::Trash).quiet(true)).clicked {
            actions.push(UiAction::History(0, Op::Clear));
        }
    });
    if put_back {
        actions.push(UiAction::History(0, Op::PutBack));
    }
    out.closed
}

/// The heading of what was closed `days` ago.
fn day_name(days: i64) -> &'static str {
    match days {
        ..=0 => "Today",
        1 => "Yesterday",
        2..=6 => "This week",
        _ => "Older",
    }
}

/// The panel's main button: the last thing closed comes back; its key beside it, and at the right the way to forget it.
fn reopen_last(p: &mut Body, theme: &Theme, e: &Entry, actions: &mut Vec<UiAction>) {
    let label = if e.kind == Kind::Session { format!("Reopen its {}", crate::words::count(e.tabs.len(), "tab")) } else { "Reopen".into() };
    let (resp, forget) = p.ui(|ui| {
        ui.horizontal(|ui| {
            let resp = widgets::button(ui, theme, widgets::Kind::Primary, None, &label, false);
            let r = Rect::from_center_size(pos2(ui.max_rect().max.x - 7.0, resp.rect.center().y), vec2(26.0, 26.0));
            let font = role::SMALL.font(ui.ctx());
            let key = ui.painter().layout_no_wrap("Ctrl+Shift+R".into(), font, theme.ink.secondary);
            if resp.rect.max.x + 10.0 + key.size().x < r.min.x {
                ui.painter().galley(pos2(resp.rect.max.x + 10.0, resp.rect.center().y - key.size().y / 2.0), key, theme.ink.secondary);
            }
            (resp, s_style::panel::icon_button(ui, theme, Id::new("s-term-history-forget"), r, &Action::new(Icon::Trash, "Delete it from the history").danger()).clicked())
        })
        .inner
    });
    if resp.clicked() {
        actions.push(UiAction::History(e.id, Op::Restore));
    }
    if forget {
        actions.push(UiAction::History(e.id, Op::Delete));
    }
    menu(&resp, e, actions);
}

/// One entry: what it was, where (when that isn't here), and when it closed; what was in it opens under it.
fn row(p: &mut Body, theme: &Theme, e: &Entry, here: Option<&Path>, when: &str, actions: &mut Vec<UiAction>) {
    let (name, place) = named(e, here);
    let agent = lone_agent(e);
    let acts = [Action::new(Icon::Undo, if e.kind == Kind::Session { "Reopen its tabs" } else { "Reopen in a new tab" }), Action::new(Icon::Trash, "Delete").danger()];
    let icon = match e.kind {
        Kind::Session => Icon::Restore,
        _ if e.panes().len() > 1 => Icon::SplitRight,
        _ => Icon::Terminal,
    };
    let r = Row::new(&name).detail(&place).value(when).value_ink(theme.ink.secondary).icon(icon).actions(&acts);
    let r = if agent.is_some() { r.icon_ink(Color32::TRANSPARENT) } else { r };
    let painter = p.ui(|ui| ui.painter().clone());
    let mut reopen = None;
    let single = e.panes().len() == 1;
    let out = p.fold_row(&e.id.to_string(), r, |p| {
        const SHOWN: usize = 6;
        let panes = e.panes();
        for x in panes.iter().take(SHOWN) {
            let what = match (&x.agent, nothing_to_type(&x.command)) {
                (Some(a), _) => format!("{} goes on", a.kind.name()),
                (None, false) => command_line(&x.command),
                (None, true) => "a shell".into(),
            };
            p.fact(&place_of(x, None), &what);
        }
        if panes.len() > SHOWN {
            p.text(&format!("and {} more", panes.len() - SHOWN));
        }
        if panes.iter().any(|x| x.agent.is_none() && !nothing_to_type(&x.command)) {
            p.text("A command is typed at the prompt, not run.");
        }
        p.space(space::S);
        reopen = p.buttons(if single { &[(widgets::Kind::Secondary, "Reopen"), (widgets::Kind::Ghost, "As a split")] } else { &[(widgets::Kind::Secondary, "Reopen")] });
    });
    // An agent's conversation has its tile, in no colour: its own went back when its pane closed.
    if let Some(a) = agent {
        let c = pos2(out.response.rect.min.x - s_style::panel::INSET + s_style::panel::AXIS + 7.0, out.response.rect.min.y + 16.0);
        painter.rect_filled(Rect::from_center_size(c, vec2(18.0, 18.0)), 5.0, theme.surface.overlay);
        crate::usage_ui::tool_glyph(a.id(), &painter, c, if a == AgentKind::Codex { 5.5 } else { 4.0 }, theme.ink.primary, 0.0);
    }
    match (out.action, reopen) {
        (Some(0), _) | (_, Some(0)) => actions.push(UiAction::History(e.id, Op::Restore)),
        (Some(_), _) => actions.push(UiAction::History(e.id, Op::Delete)),
        (_, Some(_)) => actions.push(UiAction::History(e.id, Op::Split)),
        _ if out.response.double_clicked() => actions.push(UiAction::History(e.id, Op::Restore)),
        _ => {}
    }
    menu(&out.response, e, actions);
}

/// Screenshot mode: what was in an entry shows, as after a click on its row.
pub fn open_row(ctx: &egui::Context, id: u64) {
    ctx.data_mut(|d| d.insert_temp(Id::new(("s-style-panel", "history")).with(("fold-row", id.to_string().as_str())), true));
}

/// What can be done with an entry, by the right button.
fn menu(resp: &egui::Response, e: &Entry, actions: &mut Vec<UiAction>) {
    resp.context_menu(|ui| {
        let mut item = |ui: &mut egui::Ui, label: &str, act: UiAction| {
            if ui.button(label).clicked() {
                actions.push(act);
                ui.close_menu();
            }
        };
        let panes = e.panes();
        item(ui, if e.kind == Kind::Session { "Reopen its tabs" } else { "Reopen in a new tab" }, UiAction::History(e.id, Op::Restore));
        if panes.len() == 1 {
            item(ui, "Reopen as a split", UiAction::History(e.id, Op::Split));
        }
        if let Some(d) = panes.first().and_then(|p| p.cwd.as_ref()) {
            item(ui, "Copy folder path", UiAction::Copy(d.to_string_lossy().into_owned()));
            if e.folders().len() == 1 {
                item(ui, "New launcher for this folder…", UiAction::History(e.id, Op::Launcher));
            }
        }
        ui.separator();
        item(ui, "Delete", UiAction::History(e.id, Op::Delete));
    });
}

/// The agent of an entry that is one pane with a conversation.
fn lone_agent(e: &Entry) -> Option<AgentKind> {
    match e.panes()[..] {
        [p] => p.agent.as_ref().map(|a| a.kind),
        _ => None,
    }
}

/// Where a pane was: nothing for the top of the project `here`, a folder in it by its path from there, any other by its name.
fn place_of(p: &PaneRec, here: Option<&Path>) -> String {
    match (p.cwd.as_deref(), here) {
        (Some(d), Some(h)) if d.starts_with(h) => d.strip_prefix(h).map(|r| r.display().to_string()).unwrap_or_default(),
        (d, _) if d.is_some() && d == home().as_deref() => "Home folder".into(),
        (d, _) => folder_name(d),
    }
}

/// An entry's name in the panel (what the user called it, an agent's task, a command) and where it was.
fn named(e: &Entry, here: Option<&Path>) -> (String, String) {
    let given = e.tabs.first().filter(|_| e.tabs.len() == 1 && e.kind != Kind::Session).and_then(|t| t.title.clone());
    match (e.kind, e.panes().as_slice()) {
        (Kind::Session, _) => (format!("A window with {}", crate::words::count(e.tabs.len(), "tab")), e.describe().1),
        (_, [p]) => {
            let place = place_of(p, here);
            let name = given.or_else(|| p.name.clone());
            match (&p.agent, nothing_to_type(&p.command)) {
                (Some(a), _) => (name.or_else(|| clean_title(&p.title)).unwrap_or_else(|| format!("{} conversation", a.kind.name())), place),
                (None, false) => (name.unwrap_or_else(|| command_line(&p.command)), place),
                (None, true) => (name.unwrap_or_else(|| format!("Shell in {}", folder_name(p.cwd.as_deref()))), String::new()),
            }
        }
        (_, ps) => {
            let (folders, _) = e.describe();
            let mut progs: Vec<String> = vec![];
            for n in ps.iter().filter_map(|p| program(p)) {
                if !progs.contains(&n) {
                    progs.push(n);
                }
            }
            let panes = crate::words::count(ps.len(), "pane");
            (given.unwrap_or(folders), if progs.is_empty() { panes } else { format!("{panes}: {}", progs.join(", ")) })
        }
    }
}

/// What is said of the last thing closed under its name: whose conversation it is, and where it was.
fn about(e: &Entry, here: Option<&Path>) -> String {
    let place = named(e, here).1;
    match lone_agent(e) {
        Some(a) if place.is_empty() => a.name().into(),
        Some(a) => format!("{} in {place}", a.name()),
        None => place,
    }
}

/// A text as the search compares it: small letters, without their accents.
fn folded(s: &str) -> String {
    s.chars().map(crate::sidebar::fold).collect()
}

/// Whether every word (`folded`) is somewhere in what an entry was: its name, commands, folders.
fn matches(e: &Entry, words: &[String]) -> bool {
    let mut all = named(e, None).0;
    for t in &e.tabs {
        all += &format!(" {}", t.title.as_deref().unwrap_or_default());
        for p in t.layout.panes() {
            all += &format!(" {} {} {} {} {}", p.name.as_deref().unwrap_or_default(), clean_title(&p.title).unwrap_or_default(), command_line(&p.command), p.cwd.as_deref().map(crate::launchpad::tilde).unwrap_or_default(), p.agent.as_ref().map_or("", |a| a.kind.name()));
        }
    }
    let all = folded(&all);
    words.iter().all(|w| all.contains(w))
}

pub fn ago(closed: i64) -> String {
    match (now() - closed).max(0) {
        0..=59 => "now".into(),
        s @ 60..=3599 => format!("{}m", s / 60),
        s @ 3600..=86399 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(cwd: &str, command: &[&str]) -> PaneRec {
        PaneRec { cwd: Some(PathBuf::from(cwd)), title: String::new(), command: command.iter().map(|s| s.to_string()).collect(), agent: None, scrollback: String::new(), name: None }
    }

    fn entry(kind: Kind, closed: i64, panes: Vec<PaneRec>) -> Entry {
        let mut it = panes.into_iter();
        let mut layout = Layout::Pane(it.next().unwrap());
        for p in it {
            layout = Layout::Split { side_by_side: true, ratio: 0.5, a: Box::new(layout), b: Box::new(Layout::Pane(p)) };
        }
        Entry { kind, closed, tabs: vec![TabRec { layout, focus: 0, title: None }], ..Default::default() }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("s-term-hist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn layout_round_trips_through_a_split_tree() {
        let mut root = Node::Leaf(1);
        root.split(1, 2, Orientation::SideBySide);
        root.split(2, 3, Orientation::Stacked);
        let l = layout_of(&root, &mut |id| pane(&format!("/srv/{id}"), &[]));
        let back: Layout = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        let dirs: Vec<_> = l.panes().iter().map(|p| p.cwd.clone().unwrap()).collect();
        assert_eq!(dirs, [PathBuf::from("/srv/1"), PathBuf::from("/srv/2"), PathBuf::from("/srv/3")]);

        // Pane "2" doesn't start: "3" takes its place next to "1".
        let mut next = 10;
        let node = build(&l, &mut |p| {
            next += 1;
            (p.cwd.as_deref() != Some(Path::new("/srv/2"))).then_some(next)
        })
        .unwrap();
        let mut ids = Vec::new();
        node.leaves(&mut ids);
        assert_eq!(ids, [11, 13]);
        assert!(matches!(node, Node::Split { orient: Orientation::SideBySide, .. }));
        assert!(build(&l, &mut |_| None).is_none());
    }

    #[test]
    fn old_and_partial_files_load() {
        let f: HistoryFile = serde_json::from_str(r#"{"entries":[{"id":3,"tabs":[{"layout":{"pane":{"cwd":"/srv"}}}]}]}"#).unwrap();
        let e: &Entry = &serde_json::from_value(f.entries[0].clone()).unwrap();
        assert_eq!((e.id, e.kind, e.offered), (3, Kind::Tab, false));
        assert_eq!(e.panes()[0].cwd.as_deref(), Some(Path::new("/srv")));
        assert!(serde_json::from_str::<HistoryFile>("{}").unwrap().entries.is_empty());
    }

    #[test]
    fn a_damaged_file_is_set_aside_not_overwritten() {
        let dir = temp_dir("damaged");
        std::fs::create_dir_all(&dir).unwrap();
        let cut = br#"{"entries":[{"id":3,"kind":"tab","closed":100,"tabs":[{"layout":{"pane":{"cwd":"/srv"#;
        std::fs::write(dir.join("history.json"), cut).unwrap();
        let mut h = History::open(Some(dir.clone()));
        assert!(h.entries.is_empty());
        h.push(entry(Kind::Tab, 200, vec![pane("/srv/web", &[])]));
        assert_eq!(History::open(Some(dir.clone())).entries.len(), 1);
        // What couldn't be read is still there, byte for byte, beside the new file.
        let aside: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("history.json.bad-")).collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(aside[0].path()).unwrap(), cut);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn entries_this_version_cant_read_are_kept() {
        let dir = temp_dir("foreign");
        std::fs::create_dir_all(&dir).unwrap();
        // A newer S-term wrote a kind this one doesn't know, next to an ordinary entry.
        let newer = serde_json::json!({"id": 9, "kind": "window", "closed": 300, "tabs": [], "screens": 2});
        let file = serde_json::json!({"entries": [newer, {"id": 3, "kind": "tab", "closed": 100, "tabs": [{"layout": {"pane": {"cwd": "/srv/a"}}}]}]});
        std::fs::write(dir.join("history.json"), serde_json::to_vec(&file).unwrap()).unwrap();
        let mut h = History::open(Some(dir.clone()));
        assert_eq!(h.entries.iter().map(|e| e.id).collect::<Vec<_>>(), [3]);
        h.push(entry(Kind::Tab, 200, vec![pane("/srv/web", &[])]));
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("history.json")).unwrap()).unwrap();
        let saved = saved["entries"].as_array().unwrap();
        assert_eq!(saved.len(), 3);
        assert_eq!(saved[0], newer, "kept as it was, in its place (newest first)");
        // "Clear history" clears those too.
        h.clear();
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("history.json")).unwrap()).unwrap();
        assert!(saved["entries"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cant_be_read_is_never_written() {
        let dir = temp_dir("unreadable");
        std::fs::create_dir_all(dir.join("history.json")).unwrap();
        let mut h = History::open(Some(dir.clone()));
        h.push(entry(Kind::Tab, 200, vec![pane("/srv/web", &[])]));
        assert!(dir.join("history.json").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_ratios_are_always_numbers() {
        // serde_json writes NaN as null, and an f32 can't be read back from null.
        let mut e = entry(Kind::Tab, 1, vec![pane("/srv/a", &[]), pane("/srv/b", &[])]);
        if let Layout::Split { ratio, .. } = &mut e.tabs[0].layout {
            *ratio = f32::NAN;
        }
        let json = serde_json::to_string(&e).unwrap();
        let back: Entry = serde_json::from_str(&json).unwrap();
        assert!(matches!(back.tabs[0].layout, Layout::Split { ratio, .. } if ratio == 0.5));
        let old = r#"{"id":1,"tabs":[{"layout":{"split":{"side_by_side":true,"ratio":null,"a":{"pane":{}},"b":{"pane":{}}}}}]}"#;
        let back: Entry = serde_json::from_str(old).unwrap();
        assert!(matches!(back.tabs[0].layout, Layout::Split { ratio, .. } if ratio == 0.5));
    }

    #[test]
    fn a_window_stuck_holding_the_lock_freezes_no_other() {
        use std::os::unix::io::AsRawFd;
        let dir = temp_dir("stuck");
        std::fs::create_dir_all(&dir).unwrap();
        let held = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(dir.join("history.lock")).unwrap();
        assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let d = dir.clone();
        std::thread::spawn(move || {
            History::open(Some(d)).push(entry(Kind::Tab, 200, vec![pane("/srv/web", &[])]));
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok(), "push waited for a lock nobody lets go");
        assert_eq!(History::open(Some(dir.clone())).entries.len(), 1);
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_come_back_and_entries_from_before_them_still_open() {
        let old = r#"{"layout":{"pane":{"cwd":"/srv/web","title":"","command":[],"agent":null}},"focus":0}"#;
        let mut t: TabRec = serde_json::from_str(old).unwrap();
        assert!(t.title.is_none() && !serde_json::to_string(&t).unwrap().contains("name"));
        t.title = Some("thesis".into());
        if let Layout::Pane(p) = &mut t.layout {
            p.name = Some("training".into());
        }
        assert_eq!(serde_json::from_str::<TabRec>(&serde_json::to_string(&t).unwrap()).unwrap(), t);
    }

    #[test]
    fn windows_closing_panes_at_once_lose_nothing() {
        let dir = temp_dir("race");
        let workers: Vec<_> = (0..4)
            .map(|w| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    let mut h = History::open(Some(dir));
                    for i in 0..12 {
                        h.push(entry(Kind::Tab, 100 + i, vec![pane(&format!("/srv/w{w}-{i}"), &[])]));
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        assert_eq!(History::open(Some(dir.clone())).entries.len(), 48);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn idle_shell_at_home_is_not_kept() {
        let Some(h) = home() else { return };
        let at_home = entry(Kind::Tab, 1, vec![pane(&h.to_string_lossy(), &[])]);
        assert!(at_home.trivial());
        assert!(entry(Kind::Tab, 1, vec![pane("/", &[])]).trivial());
        assert!(!entry(Kind::Tab, 1, vec![pane(&h.to_string_lossy(), &["htop"])]).trivial());
        assert!(!entry(Kind::Tab, 1, vec![pane("/srv/web", &[])]).trivial());
        assert!(!entry(Kind::Tab, 1, vec![pane(&h.to_string_lossy(), &[]), pane(&h.to_string_lossy(), &[])]).trivial());
    }

    #[test]
    fn push_dedups_caps_and_survives_other_windows() {
        let dir = temp_dir("push");
        let mut a = History::open(Some(dir.clone()));
        a.push(entry(Kind::Tab, 100, vec![pane("/srv/web", &[])]));
        a.push(entry(Kind::Tab, 200, vec![pane("/srv/api", &["cargo", "run"])]));
        // Another window adds one; this window's next change keeps it.
        let mut b = History::open(Some(dir.clone()));
        b.push(entry(Kind::Pane, 300, vec![pane("/srv/docs", &[])]));
        let mut same = entry(Kind::Tab, 400, vec![pane("/srv/web", &[])]);
        same.tabs[0].layout.each_mut(&mut |p| p.title = "a new title".into());
        a.push(same);
        let dirs: Vec<_> = a.entries.iter().map(|e| e.folders().join(",")).collect();
        assert_eq!(dirs, ["web", "docs", "api"]);
        assert_eq!(a.entries[0].closed, 400);

        let id = a.entries[1].id;
        assert_eq!(a.take(id).map(|e| e.kind), Some(Kind::Pane));
        assert!(a.take(id).is_none());
        b.refresh();
        assert_eq!(b.entries.len(), 2);

        for i in 0..(MAX_ENTRIES as i64 + 5) {
            a.push(entry(Kind::Tab, 1000 + i, vec![pane(&format!("/srv/p{i}"), &[])]));
        }
        assert_eq!(a.entries.len(), MAX_ENTRIES);
        assert_eq!(a.entries[0].closed, 1000 + MAX_ENTRIES as i64 + 4);
        a.clear();
        assert!(History::open(Some(dir.clone())).entries.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sessions_of_closed_windows_are_offered_once() {
        let dir = temp_dir("orphans");
        let mut h = History::open(Some(dir.clone()));
        h.push(entry(Kind::Tab, 50, vec![pane("/srv/old", &[])]));
        assert!(h.offer().is_none());
        // A window that's gone (no such pid) left its session file behind.
        let tabs = vec![TabRec { layout: Layout::Pane(pane("/srv/web", &[])), focus: 0, title: None }, TabRec { layout: Layout::Pane(pane("/srv/api", &[])), focus: 0, title: None }];
        let orphan = SessionFile { pid: 999_999_999, updated: 60, active: 1, tabs };
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        std::fs::write(dir.join("sessions/999999999.json"), serde_json::to_vec(&orphan).unwrap()).unwrap();
        assert!(!h.others_running());
        h.adopt_orphans();
        assert!(!dir.join("sessions/999999999.json").exists());
        let e = h.offer().expect("offered").clone();
        assert_eq!((e.kind, e.active, e.tabs.len(), e.closed), (Kind::Session, 1, 2, 60));
        assert_eq!(e.describe(), ("Session · 2 tabs".into(), "web, api".into()));
        h.mark_offered(e.id);
        assert!(History::open(Some(dir.clone())).offer().is_none());

        // This window's own session file comes and goes with it.
        let mine = dir.join(format!("sessions/{}.json", std::process::id()));
        h.keep_session(e.tabs.clone(), 0, Vec::new());
        assert!(soon(|| mine.exists()));
        h.end_session(e.tabs.clone(), 0);
        assert!(!mine.exists());
        assert_eq!(h.offer().map(|x| x.tabs.len()), Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The thread that writes the session file has got to it.
    fn soon(ok: impl Fn() -> bool) -> bool {
        (0..500).any(|_| {
            ok() || {
                std::thread::sleep(Duration::from_millis(10));
                false
            }
        })
    }

    /// Killed, not closed: a window's session file has what its panes showed, so its session comes back with it. An agent's
    /// screen isn't kept, since its conversation is. And a file from before there was any text still loads.
    #[test]
    fn a_killed_window_comes_back_with_its_text() {
        let says = |s: &'static str| -> Reader { Arc::new(move || s.to_string()) };
        let dir = temp_dir("text");
        let mut h = History::open(Some(dir.clone()));
        let mut claude = pane("/srv/web", &["claude"]);
        claude.agent = Some(Agent { kind: AgentKind::Claude, session: "08dbf0dd-5f37-4bb8-b4ed-dc8ec1731037".into() });
        let split = Layout::Split { side_by_side: true, ratio: 0.5, a: Box::new(Layout::Pane(claude)), b: Box::new(Layout::Pane(pane("/srv/api", &["npm", "run", "dev"]))) };
        let tabs = vec![TabRec { layout: split, focus: 1, title: None }, TabRec { layout: Layout::Pane(pane("/srv/notes", &[])), focus: 0, title: None }];
        h.keep_session(tabs, 1, vec![(7, says("an agent's screen")), (3, says("ready on :3000")), (9, says("$ make\nok"))]);
        let mine = dir.join(format!("sessions/{}.json", std::process::id()));
        assert!(soon(|| mine.exists()));
        // The same file, left behind by a process that is gone.
        std::fs::copy(&mine, dir.join("sessions/999999999.json")).unwrap();
        let mut next = History::open(Some(dir.clone()));
        next.adopt_orphans();
        let e = next.offer().expect("offered").clone();
        let texts: Vec<&str> = e.panes().iter().map(|p| p.scrollback.as_str()).collect();
        assert_eq!((texts, e.active, e.tabs[0].focus), (vec!["", "ready on :3000", "$ make\nok"], 1, 1));
        // Closed with all of it running on: the file stays, should the PC be turned off before another window has the panes.
        h.leave_session();
        assert!(mine.exists());
        h.keep_session(vec![TabRec { layout: Layout::Pane(pane("/srv/web", &[])), focus: 0, title: None }], 0, vec![]);
        // Not to be kept any more (Settings): the file goes, and nothing writes it again.
        h.drop_session();
        std::thread::sleep(Duration::from_millis(50));
        assert!(!mine.exists());
        let old: SessionFile = serde_json::from_str(r#"{"pid":5,"updated":9,"tabs":[{"layout":{"pane":{"cwd":"/srv"}}}]}"#).unwrap();
        assert_eq!(old.tabs[0].layout.panes()[0].scrollback, "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_keeps_safe_flags_only() {
        let claude = Agent { kind: AgentKind::Claude, session: "08dbf0dd-5f37-4bb8-b4ed-dc8ec1731037".into() };
        let argv: Vec<String> = ["claude", "--model", "opus", "--dangerously-skip-permissions", "fix the login bug", "--permission-mode=plan", "-c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            resume_line(&claude, &argv).unwrap(),
            "claude --resume 08dbf0dd-5f37-4bb8-b4ed-dc8ec1731037 --model opus --dangerously-skip-permissions --permission-mode=plan"
        );
        let codex = Agent { kind: AgentKind::Codex, session: "5973b6c0-94b8-487b-a530-2aeb6098ae0e".into() };
        assert_eq!(resume_line(&codex, &[]).unwrap(), "codex resume 5973b6c0-94b8-487b-a530-2aeb6098ae0e");
        let agy = Agent { kind: AgentKind::Antigravity, session: "0dd0e566-172e-4dc6-abea-92f83f95a93e".into() };
        let agy_argv: Vec<String> = ["agy", "--model", "gemini-4-neon-high", "--effort=high", "--mode", "auto", "hi"].iter().map(|s| s.to_string()).collect();
        assert_eq!(resume_line(&agy, &agy_argv).unwrap(), "agy --resume 0dd0e566-172e-4dc6-abea-92f83f95a93e --model gemini-4-neon-high --effort=high --mode auto");
        assert!(resume_line(&Agent { kind: AgentKind::Claude, session: "x; rm -rf ~".into() }, &[]).is_none());

        let mut p = PaneRec { agent: Some(claude), command: vec!["claude".into()], ..Default::default() };
        assert_eq!(restore_line(&p).map(|(_, run)| run), Some(true));
        p.agent = None;
        p.command = vec!["npm".into(), "run".into(), "dev".into()];
        assert_eq!(restore_line(&p), Some(("npm run dev".into(), false)));
        p.command = vec!["echo".into(), "a\nrm -rf ~".into()];
        assert_eq!(restore_line(&p), None);
        p.command.clear();
        assert_eq!(restore_line(&p), None);
    }

    #[test]
    fn reads_what_is_running() {
        assert_eq!(retitled(vec!["npm run dev".into()]), ["npm", "run", "dev"]);
        assert_eq!(retitled(vec!["vim".into(), "a b.txt".into()]), ["vim", "a b.txt"]);
        let p = Path::new("/home/u/.codex/sessions/2026/11/24/rollout-2026-11-24T10-02-03-5973b6c0-94b8-487b-a530-2aeb6098ae0e.jsonl");
        assert_eq!(rollout_id(p).as_deref(), Some("5973b6c0-94b8-487b-a530-2aeb6098ae0e"));
        assert_eq!(rollout_id(Path::new("/tmp/rollout-x.jsonl")), None);
        // This test process: not an agent, and its own command line comes back.
        let (argv, agent) = probe(std::process::id());
        assert!(!argv.is_empty() && agent.is_none());
        assert_eq!(clean_title("✳ Fix the login bug").as_deref(), Some("Fix the login bug"));
        assert_eq!(clean_title("me@box:~/s-term"), None);
        assert_eq!(clean_title("shell"), None);
    }

    /// Needs a Claude Code running on this machine: its pane would resume the same conversation.
    #[test]
    #[ignore]
    fn live_probe_finds_running_claude() {
        let pids = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
        let claude = pids.filter(|&p| std::fs::read_to_string(format!("/proc/{p}/comm")).is_ok_and(|c| c.trim_end() == "claude")).find(|&p| claude_session(p).is_some());
        let pid = claude.expect("no running Claude Code with a sessions/<pid>.json");
        let (argv, agent) = probe(pid);
        let agent = agent.expect("agent found");
        assert_eq!(agent.kind, AgentKind::Claude);
        let line = restore_line(&PaneRec { command: argv.clone(), agent: Some(agent.clone()), ..Default::default() }).unwrap();
        eprintln!("pid {pid}: {argv:?} -> {line:?}");
        assert_eq!(line, (format!("claude --resume {}", agent.session), true));
    }

    #[test]
    fn describes_entries() {
        let mut p = pane("/srv/web", &["npm", "run", "dev"]);
        // What ran leads, where it ran follows.
        assert_eq!(entry(Kind::Tab, 0, vec![p.clone()]).describe(), ("npm run dev".into(), "web".into()));
        assert_eq!(entry(Kind::Tab, 0, vec![pane("/srv/web", &[])]).describe(), ("web".into(), "/srv/web".into()));
        p.agent = Some(Agent { kind: AgentKind::Claude, session: "ab-12".into() });
        assert_eq!(entry(Kind::Pane, 0, vec![p.clone()]).describe(), ("Claude Code conversation".into(), "web".into()));
        p.title = "⠂ Fix the login bug".into();
        assert_eq!(entry(Kind::Pane, 0, vec![p.clone()]).describe(), ("Fix the login bug".into(), "Claude Code · web".into()));
        let split = entry(Kind::Tab, 0, vec![p, pane("/srv/api", &["cargo", "run"]), pane("/srv/web", &[])]);
        assert_eq!(split.describe(), ("web + api".into(), "3 panes · claude, cargo".into()));
    }

    /// A pane closed at its prompt, or while Fedora offered to install a command, comes back with an empty prompt.
    #[test]
    fn a_shell_or_the_missing_command_helper_is_not_typed() {
        for argv in [&["/bin/bash"][..], &["-bash"], &["bash", "--login", "-i"], &["/usr/libexec/pk-command-not-found", "sl"], &["/bin/bash", "/usr/libexec/pk-command-not-found", "sl"], &["/usr/bin/python3", "/usr/lib/command-not-found", "--", "sl"], &[]] {
            assert_eq!(restore_line(&pane("/srv/web", argv)), None, "{argv:?}");
            assert_eq!(entry(Kind::Pane, 0, vec![pane("/srv/web", argv)]).describe().0, "web", "{argv:?}");
        }
        for argv in [&["bash", "build.sh"][..], &["bash", "-c", "make"], &["vim", "cnf.md"]] {
            assert!(restore_line(&pane("/srv/web", argv)).is_some(), "{argv:?}");
        }
    }

    /// Drives real egui frames: a click on a row reopens it, its × deletes it.
    /// The panel in a window, driven by real input.
    struct Rig {
        ctx: egui::Context,
        st: HistoryUi,
        hist: History,
        here: PathBuf,
    }

    impl Rig {
        fn new(entries: Vec<Entry>) -> Self {
            let mut hist = History::open(None);
            entries.into_iter().for_each(|e| hist.push(e));
            let mut r = Rig { ctx: egui::Context::default(), st: HistoryUi::default(), hist, here: "/srv/web".into() };
            for _ in 0..3 {
                r.frame(vec![]);
            }
            r
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(u64, Op)> {
            let mut actions = Vec::new();
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(360.0, 900.0))), events, ..Default::default() };
            let Rig { ctx, st, hist, here } = self;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| panel(ui, &Theme::preset("graphite"), st, hist, Some(here), &mut actions));
            });
            actions.into_iter().filter_map(|a| if let UiAction::History(id, op) = a { Some((id, op)) } else { None }).collect()
        }

        fn click(&mut self, pos: egui::Pos2) -> Vec<(u64, Op)> {
            let click = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(10));
                self.frame(vec![]);
            }
            self.frame(vec![click(true)]);
            let out = self.frame(vec![click(false)]);
            self.frame(vec![]);
            out
        }

        fn row(&self, id: u64) -> Id {
            Id::new(("s-style-panel", "history")).with(Id::new(("fold-row", id.to_string().as_str())))
        }

        fn at(&self, id: Id) -> egui::Pos2 {
            self.ctx.read_response(id).expect("drawn").rect.center()
        }
    }

    #[test]
    fn a_row_opens_in_place_and_its_actions_reopen_and_delete() {
        let mut r = Rig::new(vec![entry(Kind::Tab, now() - 60, vec![pane("/srv/web", &["make"])]), entry(Kind::Tab, now(), vec![pane("/srv/api", &["cargo", "run"])])]);
        // The last thing closed is the head's, not a row's.
        let (last, id) = (r.hist.entries[0].id, r.hist.entries[1].id);
        assert!(r.ctx.read_response(r.row(last)).is_none());
        let row = r.row(id);
        let at = r.at(row) - vec2(60.0, 0.0);
        assert_eq!(r.click(at), [], "a click shows what was in it");
        assert!(r.ctx.data(|d| d.get_temp::<bool>(Id::new(("s-style-panel", "history")).with(("fold-row", id.to_string().as_str())))).unwrap());
        for (i, op) in [Op::Restore, Op::Delete].into_iter().enumerate() {
            let tool = r.at(row.with(("tool", i)));
            assert_eq!(r.click(tool), [(id, op)]);
        }
        let forget = r.at(Id::new("s-term-history-forget"));
        assert_eq!(r.click(forget), [(last, Op::Delete)]);
    }

    #[test]
    fn what_is_deleted_can_be_taken_back() {
        let mut h = History::open(None);
        for (t, c) in [(10, "make"), (20, "ls"), (30, "top")] {
            h.push(entry(Kind::Tab, t, vec![pane("/srv/web", &[c])]));
        }
        let names = |h: &History| h.entries.iter().map(|e| e.describe().0).collect::<Vec<_>>();
        let id = h.entries[1].id;
        h.forget(id);
        assert_eq!((names(&h), h.gone.as_ref().unwrap().words()), (vec!["top".to_string(), "make".into()], "Deleted “ls”".into()));
        h.put_back();
        assert_eq!(names(&h), ["top", "ls", "make"], "where its time puts it");
        h.clear();
        assert!(h.entries.is_empty() && h.gone.as_ref().unwrap().words() == "Cleared 3 things you closed");
        // One like it was closed since: not twice.
        h.push(entry(Kind::Tab, 40, vec![pane("/srv/web", &["ls"])]));
        h.put_back();
        assert_eq!(names(&h), ["ls", "top", "make"]);
        h.put_back();
        assert_eq!(h.entries.len(), 3);
    }

    #[test]
    fn a_row_says_where_only_when_that_is_elsewhere() {
        let here = Some(Path::new("/srv/web"));
        let one = |cwd: &str, cmd: &[&str]| entry(Kind::Tab, 0, vec![pane(cwd, cmd)]);
        assert_eq!(named(&one("/srv/web", &["make"]), here), ("make".into(), String::new()));
        assert_eq!(named(&one("/srv/web/src/app", &["make"]), here), ("make".into(), "src/app".into()));
        assert_eq!(named(&one("/srv/api", &["make"]), here), ("make".into(), "api".into()));
        assert_eq!(named(&one("/srv/api", &[]), here), ("Shell in api".into(), String::new()));
        let mut p = pane("/srv/api", &["claude"]);
        p.agent = Some(Agent { kind: AgentKind::Claude, session: "ab-12".into() });
        p.title = "✳ Fix the login".into();
        let e = entry(Kind::Tab, 0, vec![p]);
        assert_eq!((named(&e, here), about(&e, here)), (("Fix the login".into(), "api".into()), "Claude Code in api".into()));
        let mut e = one("/srv/web", &["npm", "run", "dev"]);
        e.tabs[0].title = Some("Site".into());
        assert_eq!(named(&e, here).0, "Site", "what the user called it");
        assert!(matches(&e, &["dev".into(), "site".into()]) && !matches(&e, &["cargo".into()]));
        assert!(matches(&one("/srv/paginación", &["make"]), &[folded("Paginacion")]));
        assert_eq!([0, 1, 2, 6, 7].map(day_name), ["Today", "Yesterday", "This week", "This week", "Older"]);
    }
}
