//! The other S-term windows. Each window is its own process. It publishes the AI agents running in
//! its panes to `<dir>/<pid>.json` (`dir` is `$XDG_RUNTIME_DIR/s-term/windows`), so every window's
//! AI view lists the agents of all of them, and listens on `<dir>/<pid>.sock` for `focus <pane>`
//! and `raise <token>`, sent by a window whose list was clicked: the pane to show, and what lets this
//! window come to the front on Wayland, where only the program the user is in can allow that. A thread rewrites this window's file when its agents
//! change, reads the others' every 400 ms, and deletes the files of windows that are gone.
//!
//! The socket also answers `read <pane> <lines>` and `send <pane>` (the text follows on the next
//! lines) for the agents in this window's panes, while `Config::agent_messages` is on: see `ctl`. A connection that begins with
//! `phone` stays open and is `phone`'s, while `Config::phone_panes` is on.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::ctl::{self, Handle};
use crate::notify::WaylandActivator;
use crate::phone::Door;
use crate::usage_ui::AgentPane;

const POLL: Duration = Duration::from_millis(400);

/// An agent pane as a window's file has it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Wire {
    pane: u64,
    tool: String,
    pgid: u32,
    tab: usize,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    state: Option<crate::status::State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    msg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    wait: Option<crate::status::Wait>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    since: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unseen: bool,
    /// Its colour slot and name in this window: what S-browser reads too, to show the agent the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hue: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

/// A state or wait this version doesn't know (a newer window's) reads as none, rather than hiding the whole window.
fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    let v: Option<serde_json::Value> = serde::Deserialize::deserialize(d)?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()))
}

impl Wire {
    fn of(a: &AgentPane) -> Self {
        let name = (!a.name.is_empty()).then(|| a.name.clone());
        Wire { pane: a.pane, tool: a.tool.to_string(), pgid: a.pgid, tab: a.tab, title: a.title.clone(), state: a.state, msg: a.msg.clone(), wait: a.wait, since: a.since, unseen: a.unseen, hue: a.hue, name }
    }

    /// The pane, as an agent of window `pid`. Only the tools S-term knows are kept.
    fn pane_of(&self, pid: u32) -> Option<AgentPane> {
        let tool = ["claude", "codex", "agy"].into_iter().find(|t| *t == self.tool)?;
        let msg = self.msg.as_ref().map(|m| m.chars().filter(|c| !c.is_control()).take(300).collect());
        let (wait, since, unseen, hue) = (self.wait, self.since, self.unseen, self.hue);
        let name = self.name.as_deref().unwrap_or("").chars().filter(|c| !c.is_control()).take(300).collect();
        Some(AgentPane { window: Some(pid), pane: self.pane, tool, pgid: self.pgid, tab: self.tab, title: self.title.chars().take(300).collect(), state: self.state, wait, msg, since, unseen, menu: None, hue, name })
    }
}

pub struct Peers {
    /// None when off (screenshot mode) or when the folder can't be made.
    dir: Option<PathBuf>,
    mine: Arc<Mutex<Vec<Wire>>>,
    others: Arc<Mutex<Arc<Vec<AgentPane>>>>,
    focus: Receiver<u64>,
    /// This window's panes, for the socket's threads.
    pub door: Arc<Door>,
    /// None on X11, where a window may raise itself.
    activator: Option<WaylandActivator>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn windows_dir() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    let base = runtime.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("s-term/windows"))
}

fn comm(pid: &str) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|c| c.trim_end().to_string())
}

/// Writes `bytes` to `path` through a temporary file, readable only by the user (titles and
/// folders are private).
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?.write_all(bytes)?;
    std::fs::rename(tmp, path)
}

impl Peers {
    /// `on` is false in screenshot mode: then nothing is published, read or listened to.
    pub fn new(ctx: egui::Context, on: bool, activator: Option<WaylandActivator>) -> Self {
        let (tx, focus) = channel();
        let mine: Arc<Mutex<Vec<Wire>>> = Arc::default();
        let others: Arc<Mutex<Arc<Vec<AgentPane>>>> = Arc::default();
        let door: Arc<Door> = Arc::default();
        let dir = windows_dir().filter(|d| on && std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d).is_ok());
        if let Some(d) = &dir {
            let me = std::process::id();
            let sock = d.join(format!("{me}.sock"));
            // A file left by an earlier process with this pid.
            let _ = std::fs::remove_file(&sock);
            if let Ok(listener) = UnixListener::bind(&sock) {
                let (ctx, door, activator) = (ctx.clone(), door.clone(), activator.clone());
                let _ = std::thread::Builder::new().name("s-term-peers-listen".into()).spawn(move || {
                    for stream in listener.incoming().flatten() {
                        // Sending a message takes a moment, and must not hold up the next request.
                        let (tx, ctx, door, activator) = (tx.clone(), ctx.clone(), door.clone(), activator.clone());
                        let _ = std::thread::Builder::new().name("s-term-peers-serve".into()).spawn(move || serve(stream, &tx, &ctx, &door, activator.as_ref()));
                    }
                });
            }
            let (d, m, o) = (d.clone(), mine.clone(), others.clone());
            let _ = std::thread::Builder::new().name("s-term-peers".into()).spawn(move || poll(d, me, m, o, ctx));
        }
        Self { dir, mine, others, focus, door, activator }
    }

    /// Makes a new pane reachable by agents in other panes.
    pub fn add_pane(&self, id: u64, handle: Handle) {
        lock(&self.door.handles).insert(id, handle);
    }

    pub fn remove_pane(&self, id: u64) {
        lock(&self.door.handles).remove(&id);
    }

    /// This window's agent panes, for the other windows.
    pub fn set_mine(&self, agents: &[AgentPane]) {
        *lock(&self.mine) = agents.iter().map(Wire::of).collect();
    }

    /// The agent panes of the other windows: the oldest window first, each in tab order.
    pub fn others(&self) -> Arc<Vec<AgentPane>> {
        lock(&self.others).clone()
    }

    /// A pane another window asked this one to show.
    pub fn focus_request(&self) -> Option<u64> {
        self.focus.try_recv().ok()
    }

    /// Asks window `pid` to show its pane `pane` and come to the front. The user just clicked or pressed a key in this one.
    pub fn focus(&self, pid: u32, pane: u64) {
        let Some(sock) = self.dir.as_ref().map(|d| d.join(format!("{pid}.sock"))) else { return };
        let activator = self.activator.clone();
        let _ = std::thread::Builder::new().name("s-term-peers-send".into()).spawn(move || {
            let send = |req: String| {
                if let Ok(mut s) = UnixStream::connect(&sock) {
                    let _ = s.set_write_timeout(Some(Duration::from_secs(1)));
                    let _ = s.write_all(req.as_bytes());
                }
            };
            // Two requests: a window of an older version knows only the first.
            send(format!("focus {pane}\n"));
            if let Some(token) = activator.and_then(|a| a.token()) {
                send(format!("raise {token}\n"));
            }
        });
    }
}

impl Drop for Peers {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Peers {
    /// The window goes: the others don't list it any more.
    pub fn leave(&self) {
        if let Some(d) = &self.dir {
            let me = std::process::id();
            let _ = std::fs::remove_file(d.join(format!("{me}.json")));
            let _ = std::fs::remove_file(d.join(format!("{me}.sock")));
        }
    }
}

#[derive(Debug, PartialEq)]
enum Request {
    Focus(u64),
    Raise(String),
    Read { pane: u64, lines: usize },
    Send { pane: u64, text: String },
}

/// Answers one connection: `focus` and `raise` get no reply, the others `ok` and their output or `error` and why.
fn serve(mut s: UnixStream, focus: &Sender<u64>, ctx: &egui::Context, door: &Arc<Door>, activator: Option<&WaylandActivator>) {
    let req = match read_request(&mut s) {
        Some(Asked::Once(req)) => req,
        Some(Asked::Phone(rest)) => return crate::phone::serve(s, rest, door, || crate::config::Config::load().phone_panes),
        None => return,
    };
    let pane = match req {
        Request::Focus(pane) => {
            if focus.send(pane).is_ok() {
                ctx.request_repaint();
            }
            return;
        }
        // Not left to the UI thread: a hidden window draws no frames, and it is being shown that starts them.
        Request::Raise(token) => {
            if let Some(a) = activator {
                a.activate(&token);
            }
            return;
        }
        Request::Read { pane, .. } | Request::Send { pane, .. } => pane,
    };
    let handle = lock(&door.handles).get(&pane).cloned();
    // The setting is read from the file, so turning it off in one window turns it off in all of them.
    let res = if !crate::config::Config::load().agent_messages {
        Err("This is off. The user can turn on \"Let agents message each other\" in S-term's Settings > AI tools.".to_string())
    } else {
        match (handle, req) {
            (Some(h), Request::Read { lines, .. }) => h.read(lines),
            (Some(h), Request::Send { text, .. }) => h.send(&text),
            _ => Err(format!("There is no pane {pane} in that window.")),
        }
    };
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = s.write_all(match res { Ok(out) => format!("ok\n{out}"), Err(e) => format!("error\n{e}") }.as_bytes());
}

/// What a connection is for.
enum Asked {
    Once(Request),
    /// A phone's, with what it sent after its first line already.
    Phone(Vec<u8>),
}

/// Reads a request, which ends where the client stops writing; a phone's connection begins at its first line.
fn read_request(s: &mut UnixStream) -> Option<Asked> {
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    let max = ctl::MAX_TEXT + 64;
    let hello = format!("{}\n", crate::phone::HELLO);
    let (mut buf, mut part) = (Vec::new(), [0; 4096]);
    loop {
        let n = s.read(&mut part).ok()?;
        buf.extend_from_slice(&part[..n]);
        if buf.starts_with(hello.as_bytes()) {
            return Some(Asked::Phone(buf.split_off(hello.len())));
        }
        if buf.len() > max {
            return None;
        }
        if n == 0 {
            return parse_request(std::str::from_utf8(&buf).ok()?).map(Asked::Once);
        }
    }
}

fn parse_request(s: &str) -> Option<Request> {
    let (line, rest) = s.split_once('\n').unwrap_or((s, ""));
    let (verb, args) = line.split_once(' ')?;
    match verb {
        "send" => Some(Request::Send { pane: args.parse().ok()?, text: rest.to_string() }),
        _ if !rest.is_empty() => None,
        "focus" => Some(Request::Focus(args.parse().ok()?)),
        "raise" => (!args.is_empty() && args.len() <= 256 && args.bytes().all(|b| b.is_ascii_graphic())).then(|| Request::Raise(args.to_string())),
        "read" => {
            let (pane, lines) = args.split_once(' ')?;
            Some(Request::Read { pane: pane.parse().ok()?, lines: lines.parse().ok()? })
        }
        _ => None,
    }
}

/// Sends window `pid` a request and returns its answer (for the `s-term` commands).
pub fn request(pid: u32, req: &str) -> Result<String, String> {
    let sock = windows_dir().ok_or("XDG_RUNTIME_DIR isn't set.")?.join(format!("{pid}.sock"));
    let mut s = UnixStream::connect(sock).map_err(|e| format!("Can't reach S-term window {pid}: {e}"))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    let mut out = String::new();
    s.write_all(req.as_bytes())
        .and_then(|_| s.shutdown(std::net::Shutdown::Write))
        .and_then(|_| s.read_to_string(&mut out))
        .map_err(|e| format!("No answer from S-term window {pid}: {e}"))?;
    match out.split_once('\n') {
        Some(("ok", out)) => Ok(out.to_string()),
        Some(("error", e)) => Err(e.to_string()),
        // A window started before S-term could do this hangs up on requests it doesn't know.
        _ => Err(format!("S-term window {pid} runs an older version. Restart it to use this.")),
    }
}

/// The agents in every open window's panes, from the windows' files (for the `s-term` commands).
pub fn list() -> Vec<AgentPane> {
    let name = comm("self").unwrap_or_else(|| "s-term".into());
    let mut out = Vec::new();
    for e in windows_dir().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        let p = e.path();
        let Some(pid) = p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<u32>().ok()) else { continue };
        if p.extension().is_none_or(|x| x != "json") || comm(&pid.to_string()).as_ref() != Some(&name) {
            continue;
        }
        let wires: Vec<Wire> = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        out.extend(wires.iter().filter_map(|w| w.pane_of(pid)));
    }
    out.sort_by_key(|a| (a.window, a.tab, a.pane));
    out
}

fn poll(dir: PathBuf, me: u32, mine: Arc<Mutex<Vec<Wire>>>, others: Arc<Mutex<Arc<Vec<AgentPane>>>>, ctx: egui::Context) {
    let own = dir.join(format!("{me}.json"));
    // Another window is one whose process has this one's name (a pid can be reused by anything).
    let name = comm("self").unwrap_or_else(|| "s-term".into());
    let mut written: Option<Vec<Wire>> = None;
    let mut read: HashMap<u32, (SystemTime, Vec<Wire>)> = HashMap::new();
    loop {
        let cur = lock(&mine).clone();
        if written.as_ref() != Some(&cur) && write_atomic(&own, &serde_json::to_vec(&cur).unwrap_or_default()).is_ok() {
            written = Some(cur);
        }
        let mut seen = Vec::new();
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            let Some(pid) = p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<u32>().ok()) else { continue };
            if pid == me {
                continue;
            }
            if comm(&pid.to_string()).as_ref() != Some(&name) {
                // The window is gone: its `.json` and `.sock` (and any `.json.tmp`) go too.
                let _ = std::fs::remove_file(&p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            seen.push(pid);
            let Ok(t) = e.metadata().and_then(|m| m.modified()) else { continue };
            if read.get(&pid).is_some_and(|(at, _)| *at == t) {
                continue;
            }
            if let Some(v) = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<Vec<Wire>>(&b).ok()) {
                read.insert(pid, (t, v));
            }
        }
        read.retain(|pid, _| seen.contains(pid));
        let mut pids: Vec<u32> = read.keys().copied().collect();
        pids.sort_unstable();
        let list: Vec<AgentPane> = pids.iter().flat_map(|pid| read[pid].1.iter().filter_map(|w| w.pane_of(*pid))).collect();
        let mut shown = lock(&others);
        if **shown != list {
            *shown = Arc::new(list);
            ctx.request_repaint();
        }
        drop(shown);
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phones_connection_begins_at_its_first_line() {
        let read = |sent: &[&[u8]], end: bool| {
            let (mut a, mut b) = UnixStream::pair().unwrap();
            sent.iter().for_each(|s| a.write_all(s).unwrap());
            if end {
                a.shutdown(std::net::Shutdown::Write).unwrap();
            }
            match read_request(&mut b) { Some(Asked::Phone(rest)) => format!("phone {}", String::from_utf8(rest).unwrap()), Some(Asked::Once(r)) => format!("{r:?}"), None => "none".into() }
        };
        assert_eq!(read(&[b"phone\n"], false), "phone ", "it stays open");
        assert_eq!(read(&[b"pho", b"ne\n{\"do\":\"close\"}\n"], false), "phone {\"do\":\"close\"}\n");
        assert_eq!(read(&[b"focus 12\n"], true), "Focus(12)");
        assert_eq!([read(&[b"focus 12\n"], false), read(&[b"phone"], true)], ["none", "none"]);
    }

    #[test]
    fn requests_and_files() {
        assert_eq!(parse_request("focus 12\n"), Some(Request::Focus(12)));
        assert_eq!(parse_request("focus 12"), Some(Request::Focus(12)));
        assert_eq!(parse_request("raise 6f1a-2_TIME99\n"), Some(Request::Raise("6f1a-2_TIME99".into())));
        assert_eq!([parse_request("raise \n"), parse_request("raise a b\n"), parse_request(&format!("raise {}\n", "a".repeat(300)))], [None, None, None]);
        assert_eq!(parse_request("focus -1\n"), None);
        assert_eq!(parse_request("focus 1; rm -rf\n"), None);
        assert_eq!(parse_request("focus 1\nfocus 2\n"), None);
        assert_eq!(parse_request("close 3\n"), None);
        assert_eq!(parse_request("read 3 40\n"), Some(Request::Read { pane: 3, lines: 40 }));
        assert_eq!(parse_request("read 3\n"), None);
        assert_eq!(parse_request("send 3\nhi\nthere"), Some(Request::Send { pane: 3, text: "hi\nthere".into() }));
        assert_eq!(parse_request("send x\nhi"), None);
        let w = Wire { pane: 4, tool: "claude".into(), pgid: 99, tab: 1, title: "✳ Fix it".into(), state: None, msg: None, wait: None, since: None, unseen: false, hue: None, name: None };
        let back: Vec<Wire> = serde_json::from_slice(&serde_json::to_vec(&vec![w.clone()]).unwrap()).unwrap();
        let a = back[0].pane_of(7).unwrap();
        assert_eq!((a.window, a.pane, a.tool, a.pgid, a.tab), (Some(7), 4, "claude", 99, 1));
        assert!(Wire { tool: "vim".into(), ..w.clone() }.pane_of(7).is_none());
        // A newer window's state this version doesn't know: the window still shows, without it.
        let newer: Vec<Wire> = serde_json::from_str(r#"[{"pane":4,"tool":"claude","pgid":99,"tab":1,"title":"x","state":"reviewing","msg":"m"}]"#).unwrap();
        assert_eq!(newer[0].state, None);
        assert_eq!(newer[0].msg.as_deref(), Some("m"));

        // What a waiting agent says reaches the other windows' rosters whole: what it waits for and since when.
        use crate::status::{State, Wait};
        let waits = Wire { state: Some(State::Blocked), msg: Some("Allow Bash(cargo test)?".into()), wait: Some(Wait::Permission), since: Some(1_765_000_000), ..w.clone() };
        let done = Wire { state: Some(State::Done), since: Some(1_765_000_100), unseen: true, ..w.clone() };
        let back: Vec<Wire> = serde_json::from_slice(&serde_json::to_vec(&vec![waits, done]).unwrap()).unwrap();
        let (a, b) = (back[0].pane_of(7).unwrap(), back[1].pane_of(7).unwrap());
        assert_eq!((a.state, a.wait, a.since, a.unseen, a.msg.as_deref()), (Some(State::Blocked), Some(Wait::Permission), Some(1_765_000_000), false, Some("Allow Bash(cargo test)?")));
        assert_eq!((b.state, b.since, b.unseen), (Some(State::Done), Some(1_765_000_100), true));
        // A window of an older S-term writes none of them; a newer one may write fields this one doesn't know.
        let old: Vec<Wire> = serde_json::from_str(r#"[{"pane":4,"tool":"claude","pgid":99,"tab":1,"title":"x","state":"blocked","later":1}]"#).unwrap();
        let a = old[0].pane_of(7).unwrap();
        assert_eq!((a.state, a.wait, a.since, a.unseen), (Some(State::Blocked), None, None, false));
        // A wait kind this version doesn't know, from a newer window: the agent still shows, waiting.
        let newer: Vec<Wire> = serde_json::from_str(r#"[{"pane":4,"tool":"claude","pgid":99,"tab":1,"title":"x","state":"blocked","wait":"payment"}]"#).unwrap();
        assert_eq!((newer[0].state, newer[0].wait), (Some(State::Blocked), None));

        // Its colour slot and its name as its own window shows them, so the other windows (and S-browser, which reads
        // these files) show the agent the same way. An older window's file has neither, and a name is cleaned.
        let named = Wire { hue: Some(6), name: Some("Fix it\x1b[2J".into()), ..w.clone() };
        let back: Vec<Wire> = serde_json::from_slice(&serde_json::to_vec(&vec![named]).unwrap()).unwrap();
        let a = back[0].pane_of(7).unwrap();
        assert_eq!((a.hue, a.name.as_str()), (Some(6), "Fix it[2J"));
        let a = old[0].pane_of(7).unwrap();
        assert_eq!((a.hue, a.name.as_str()), (None, ""));
        let mine = AgentPane { hue: Some(2), name: "Fix it".into(), ..back[0].pane_of(7).unwrap() };
        assert_eq!((Wire::of(&mine).hue, Wire::of(&mine).name.as_deref()), (Some(2), Some("Fix it")));
    }
}
