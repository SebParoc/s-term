//! The box (Ctrl+Shift+P, or a click on the island): one place to go anywhere. Empty, it offers what is likely next: the
//! agents that wait, the other panes (the last used first), recent files and commands. With something typed it searches the
//! panes, the repository's branches and last commits, files, folders, commands and settings, recent command lines, closed
//! tabs and what the panes have printed, all at once, and the best group comes first. "Ask S-term" is always one of the
//! rows; with nothing found for a single word it is there to be chosen, but Enter alone doesn't take it.
//!
//! What it shows is made again when the query changes and a few times a second (`STerm::find`); the panes' text is searched
//! on a thread of its own, since a long scrollback takes a while, and another asks git when the box opens.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Color32, Id, Key, Modifiers, Rect, Stroke};

use super::look::{self, Look, W};
use super::palette::{entries, fuzzy, Cmd};
use super::{STerm, CLICK};
use crate::icons::{self, Icon};
use crate::pane::PaneId;
use crate::status::State;

/// Where a row leads.
#[derive(Clone, PartialEq)]
pub(super) enum Go {
    Ask,
    Cmd(Cmd),
    Pane(Option<u32>, PaneId),
    File(PathBuf),
    /// A tab in this folder.
    Folder(PathBuf),
    /// A command line, typed for the user to look at and run.
    Line(String),
    /// A History entry, opened again.
    Closed(u64),
    /// A line a pane printed: its place in the pane's grid.
    Text(PaneId, i32),
    /// The worktree that has a branch out, and whether a pane works in it.
    Tree(PathBuf, bool),
    /// A branch no worktree has out, for the one at this path to switch to.
    Switch(PathBuf, String),
    /// A commit, by its hash.
    Commit(String),
}

impl Go {
    /// What Enter does, at the end of the chosen row.
    fn verb(&self) -> &'static str {
        match self {
            Go::Ask => "ask",
            Go::Cmd(_) => "run",
            Go::Pane(..) => "go there",
            Go::File(_) => "open",
            Go::Folder(_) => "open a tab there",
            Go::Line(_) => "type it at the prompt",
            Go::Closed(_) => "reopen",
            Go::Text(..) => "show it",
            Go::Tree(_, true) => "go to its pane",
            Go::Tree(_, false) => "open its folder in a new tab",
            Go::Switch(..) => "switch to it",
            Go::Commit(_) => "read it",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub(super) enum Kind {
    Waiting,
    Panes,
    Branches,
    Commands,
    Files,
    Folders,
    Lines,
    Commits,
    Closed,
    Text,
}

impl Kind {
    fn title(self, empty: bool) -> &'static str {
        match self {
            Kind::Waiting => "Waiting for you",
            Kind::Panes => if empty { "Open" } else { "Panes" },
            Kind::Commands => if empty { "Commands" } else { "Commands and settings" },
            Kind::Files => if empty { "Recent files" } else { "Files" },
            Kind::Folders => "Folders",
            Kind::Branches => "Branches",
            Kind::Commits => "Commits",
            Kind::Lines => "Recent commands",
            Kind::Closed => "Closed",
            Kind::Text => "Printed in a pane",
        }
    }

    /// How many rows it has among the others.
    fn room(self, empty: bool) -> usize {
        match self {
            Kind::Waiting => 4,
            Kind::Panes => if empty { 6 } else { 5 },
            Kind::Commands | Kind::Files => if empty { 4 } else { 6 },
            Kind::Folders | Kind::Closed => 3,
            Kind::Lines => if empty { 4 } else { 5 },
            Kind::Text | Kind::Branches | Kind::Commits => 5,
        }
    }
}

#[derive(Clone, PartialEq)]
enum Mark {
    Icon(Icon),
    Tool(&'static str),
}

#[derive(Clone, PartialEq)]
struct Hit {
    label: String,
    /// Beside it, quieter: the place, the folder, the question.
    detail: String,
    /// At the right: keys, or a word on its state and its ink.
    keys: String,
    state: Option<State>,
    mark: Mark,
    /// The characters of the label that match.
    at: Vec<usize>,
    score: f32,
    go: Go,
}

impl Hit {
    fn new(label: impl Into<String>, detail: impl Into<String>, mark: Mark, go: Go) -> Self {
        Hit { label: label.into(), detail: detail.into(), keys: String::new(), state: None, mark, at: vec![], score: 0.0, go }
    }
}

pub(super) struct Section {
    kind: Kind,
    hits: Vec<Hit>,
    /// How many there are in all.
    total: usize,
}

/// A line found in a pane: the pane, its line in the grid, its words.
type Printed = (PaneId, i32, String);

/// The repository the focused pane works in, as the box searches it.
#[derive(Default)]
struct Repo {
    root: PathBuf,
    /// The latest first.
    branches: Vec<Branch>,
    /// The last commits: hash, subject, how long ago.
    commits: Vec<[String; 3]>,
}

struct Branch {
    name: String,
    /// The worktree that has it out.
    tree: Option<PathBuf>,
    when: String,
    subject: String,
}

/// How many commits back the box looks.
const COMMITS: &str = "-300";

/// Asks git for the branches and the last commits of the repository `dir` is in; nothing outside one.
fn read_repo(dir: &Path) -> Repo {
    use crate::git::{git, line, nul_split};
    let Some(root) = line(dir, &["rev-parse", "--show-toplevel"]).map(PathBuf::from) else { return Repo::default() };
    let format = "--format=%(refname:lstrip=2)%00%(worktreepath)%00%(committerdate:relative)%00%(contents:subject)";
    let refs = git(&root, &["for-each-ref", "--sort=-committerdate", "--count=500", format, "refs/heads"]).unwrap_or_default();
    let refs = String::from_utf8_lossy(&refs).into_owned();
    let branches = refs.lines().filter_map(|l| {
        let mut f = l.splitn(4, '\0').map(str::to_string);
        Some(Branch { name: f.next().filter(|n| !n.is_empty())?, tree: f.next().filter(|t| !t.is_empty()).map(PathBuf::from), when: f.next().unwrap_or_default(), subject: f.next().unwrap_or_default() })
    });
    let branches = branches.collect();
    let log = git(&root, &["log", COMMITS, "-z", "--format=%h%x1f%s%x1f%cr"]).unwrap_or_default();
    let log = nul_split(&log);
    let commits = log.iter().filter_map(|c| {
        let mut f = c.trim_start_matches('\n').splitn(3, '\x1f').map(str::to_string);
        Some([f.next()?, f.next()?, f.next()?])
    });
    let commits = commits.collect();
    Repo { root, branches, commits }
}

#[derive(Default)]
pub(super) struct Finder {
    pub query: String,
    selected: usize,
    pub just_opened: bool,
    opened: Option<Instant>,
    /// An Enter that waits for the project's files to be listed.
    enter: bool,
    /// The one group shown, all of it: a click on its count.
    only: Option<Kind>,
    sections: Vec<Section>,
    made: Option<(String, Instant)>,
    /// The panes' text: what was asked for and when it may be, and what came back.
    text_due: Option<Instant>,
    text_for: String,
    text: Arc<Mutex<(String, Vec<Printed>)>>,
    /// The shell's own history, read when the box opens.
    shell: Arc<Mutex<Vec<String>>>,
    /// The repository, read when the box opens; None until then.
    repo: Arc<Mutex<Option<Repo>>>,
    /// The user went to a row (with an arrow or the pointer) since the words last changed.
    picked: bool,
}

impl Finder {
    pub fn open(&mut self) {
        *self = Finder { just_opened: true, opened: Some(Instant::now()), shell: self.shell.clone(), ..Default::default() };
    }

    fn rows(&self) -> impl Iterator<Item = &Hit> {
        self.sections.iter().flat_map(|s| &s.hits)
    }
}

/// How well `text` answers `query`: 3 begins with it, 2.5 a word of it does, 2 has it, 1.5 has each of its words, 1 its
/// letters begin words in order; a little less for longer ones. And the characters that match.
fn rate(query: &str, text: &str) -> Option<(f32, Vec<usize>)> {
    let fold = |s: &str| s.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect::<Vec<char>>();
    let (q, t) = (fold(query.trim()), fold(text));
    if q.is_empty() {
        return Some((0.0, vec![]));
    }
    let long = t.len().min(200) as f32 / 1000.0;
    let starts = |i: usize| i == 0 || !t[i - 1].is_alphanumeric();
    let find = |w: &[char]| (0..(t.len() + 1).saturating_sub(w.len())).filter(|&i| t[i..i + w.len()] == *w).max_by_key(|&i| (starts(i), std::cmp::Reverse(i)));
    if let Some(i) = find(&q) {
        let s = if i == 0 { 3.0 } else if starts(i) { 2.5 } else { 2.0 };
        // (A word of it, to the end, is better than the start of a longer one.)
        let whole = i + q.len() == t.len() || !t[i + q.len()].is_alphanumeric();
        return Some((s + if whole { 0.3 } else { 0.0 } - long, (i..i + q.len()).collect()));
    }
    let words: Vec<&[char]> = q.split(|c| c.is_whitespace()).filter(|w| !w.is_empty()).collect();
    if words.len() > 1 {
        let found: Option<Vec<usize>> = words.iter().map(|w| find(w)).collect();
        if let Some(found) = found {
            let mut at: Vec<usize> = words.iter().zip(&found).flat_map(|(w, &i)| i..i + w.len()).collect();
            at.sort_unstable();
            at.dedup();
            return Some((if found.iter().all(|&i| starts(i)) { 1.8 } else { 1.5 } - long, at));
        }
    }
    fuzzy(query, text).map(|s| (1.0 + (s as f32 / 1000.0).clamp(0.0, 0.4) - long, vec![]))
}

/// The best of what `query` finds in the label, or, for less, in the other words of it.
fn rate_all(query: &str, label: &str, others: &str) -> Option<(f32, Vec<usize>)> {
    let a = rate(query, label);
    if a.as_ref().is_some_and(|a| a.0 >= 2.0) {
        return a;
    }
    let b = rate(query, &format!("{label} {others}")).map(|(s, at)| (s - 0.6, at.into_iter().filter(|&i| i < label.chars().count()).collect::<Vec<_>>()));
    match (a, b) {
        (Some(a), Some(b)) => Some(if a.0 >= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

/// A question or a sentence, for the assistant rather than for a search.
fn asks(q: &str) -> bool {
    q.ends_with('?') || q.split_whitespace().count() >= 4
}

/// Words that aren't a question may be a name with a slip in it: when nothing is found for a single one, Enter doesn't send
/// it to the assistant, which costs money.
fn may_be_a_name(q: &str) -> bool {
    !asks(q) && q.split_whitespace().count() == 1
}

/// Only the best `room` of them, best first; `None` when nothing is left.
fn section(kind: Kind, mut hits: Vec<Hit>, room: usize) -> Option<Section> {
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    let total = hits.len();
    hits.truncate(room);
    (total > 0).then_some(Section { kind, hits, total })
}

/// The lines of `term`'s grid that have `query`, newest first, at most `max`.
fn printed<T>(term: &alacritty_terminal::term::Term<T>, query: &str, max: usize) -> Vec<(i32, String)> {
    let mut out: Vec<(i32, String)> = Vec::new();
    for m in crate::search::find_in_term(term, query, false).iter().rev() {
        let l = m.start.line.0;
        // (A command line is among the recent commands.)
        if out.last().is_some_and(|o| o.0 == l) || crate::commands::at_prompt(term, l) {
            continue;
        }
        let Some(line) = crate::pane::lines_between(term, l, l + 1).pop() else { continue };
        let line = line.trim().to_string();
        // (The same line printed many times, as a progress bar does, is one.)
        if !out.iter().any(|o| o.1 == line) {
            out.push((l, line));
        }
        if out.len() >= max {
            break;
        }
    }
    out
}

/// `line` from a little before `query` on, so that what was found is in view.
fn around(line: &str, query: &str) -> String {
    let cs: Vec<char> = line.chars().collect();
    let at = rate(query, line).and_then(|(_, at)| at.first().copied()).unwrap_or(0);
    if at <= 40 { line.to_string() } else { std::iter::once('…').chain(cs[at - 24..].iter().copied()).collect() }
}

/// The words in the field and the island while nothing is typed.
pub(super) fn prompt_words(can_ask: bool) -> &'static str {
    if can_ask { "Go to, run or ask anything…" } else { "Go to or run anything…" }
}

impl STerm {
    /// Opens the box.
    pub(super) fn open_finder(&mut self) {
        self.palette.open_commands();
        self.finder.open();
        let (out, dir, ctx) = (self.finder.repo.clone(), self.focused_cwd(), self.ctx.clone());
        let _ = std::thread::Builder::new().name("s-term-box-git".into()).spawn(move || {
            let repo = dir.map(|d| read_repo(&d)).unwrap_or_default();
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(repo);
            ctx.request_repaint();
        });
        // (The user's own command lines have no place in a screenshot.)
        if std::env::var_os("S_TERM_SCREENSHOT").is_none() {
            let (out, shell, ctx) = (self.finder.shell.clone(), self.config.shell.clone(), self.ctx.clone());
            let _ = std::thread::Builder::new().name("s-term-shell-history".into()).spawn(move || {
                let lines = crate::commands::shell_history(&shell);
                *out.lock().unwrap_or_else(|e| e.into_inner()) = lines;
                ctx.request_repaint();
            });
        }
    }

    /// Ctrl+Shift+P: opens it, over the Ask popup too, or closes it.
    pub(super) fn toggle_finder(&mut self) {
        if self.palette.open && self.palette.mode == super::palette::Mode::Commands {
            self.palette.open = false;
        } else {
            self.open_finder();
        }
    }

    /// Keeps the panes in the order they were last used.
    pub(super) fn note_focus(&mut self) {
        let Some(id) = self.tab().map(|t| t.focus) else { return };
        if self.used.first() != Some(&id) {
            self.used.retain(|&u| u != id && self.panes.contains_key(&u));
            self.used.insert(0, id);
        }
    }

    /// Folders worked in lately: those of the other panes, then of what closed, the last first; without the focused
    /// pane's own and the home folder.
    pub(super) fn recent_folders(&self) -> Vec<PathBuf> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let here = self.focused_cwd();
        let mut out: Vec<PathBuf> = Vec::new();
        let open = self.used.iter().skip(1).filter_map(|id| self.panes.get(id)?.cwd());
        let closed = self.hist.store.entries.iter().flat_map(|e| e.panes()).filter_map(|p| p.cwd.clone());
        for d in open.chain(closed) {
            if Some(&d) != home.as_ref() && Some(&d) != here.as_ref() && !out.contains(&d) {
                out.push(d);
            }
            if out.len() >= 40 {
                break;
            }
        }
        out.retain(|d| d.is_dir());
        out
    }

    /// The command lines run in this window's panes, then those of the shell's history, the last first.
    fn recent_lines(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut add = |t: String| {
            if t.chars().count() > 1 && crate::commands::whole(&t) && seen.insert(t.clone()) {
                out.push(t);
            }
        };
        self.used.iter().filter_map(|id| self.panes.get(id)).for_each(|p| p.status.log().texts().into_iter().for_each(&mut add));
        self.finder.shell.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().for_each(&mut add);
        out
    }

    /// The panes of this window but the focused one, the last used first, and then the other windows' agents.
    fn pane_hits(&self, query: &str) -> Vec<Hit> {
        let mut out = Vec::new();
        let here = self.tab().map(|t| t.focus);
        let mut ids: Vec<PaneId> = self.used.clone();
        for t in &self.tabs {
            let mut leaves = Vec::new();
            t.root.leaves(&mut leaves);
            leaves.retain(|l| !ids.contains(l));
            ids.extend(leaves);
        }
        for id in ids {
            let Some(who) = self.idents.by_pane.get(&id).filter(|_| here != Some(id)) else { continue };
            let tab = self.tabs.iter().position(|t| t.root.contains(id)).map(|i| self.tab_name(i)).unwrap_or_default();
            let place = who.where_().unwrap_or_default();
            let mark = who.tool.map_or(Mark::Icon(Icon::Terminal), Mark::Tool);
            let mut h = Hit::new(who.name.clone(), place.clone(), mark, Go::Pane(None, id));
            h.state = who.state;
            if who.state == Some(State::Blocked) {
                h.detail = who.msg.clone().unwrap_or(place.clone());
            }
            if let Some((score, at)) = rate_all(query, &who.name, &format!("{place} {tab} {} pane", who.tool.map(super::ident::tool_name).unwrap_or("shell"))) {
                (h.score, h.at) = (score, at);
                out.push(h);
            }
        }
        for a in self.sidebar.agents.iter().filter(|a| a.window.is_some()) {
            let name = if a.name.is_empty() { super::ident::agent_name(a.tool, &a.title) } else { a.name.clone() };
            let mut h = Hit::new(name.clone(), if a.state == Some(State::Blocked) { a.msg.clone().unwrap_or_default() } else { "in another window".into() }, Mark::Tool(a.tool), Go::Pane(a.window, a.pane));
            h.state = a.state;
            if let Some((score, at)) = rate_all(query, &name, &format!("{} pane window", super::ident::tool_name(a.tool))) {
                (h.score, h.at) = (score, at);
                out.push(h);
            }
        }
        out
    }

    /// The repository's branches with `query` in their name, and its last commits with it in their subject (or their hash): a
    /// branch leads to the pane or the folder that has it, or is switched to.
    fn repo_hits(&self, query: &str) -> (Vec<Hit>, Vec<Hit>) {
        let repo = self.finder.repo.lock().unwrap_or_else(|e| e.into_inner());
        let Some(repo) = repo.as_ref() else { return Default::default() };
        // Who works in a worktree, an agent first; a worktree inside another is its own.
        let trees: Vec<&PathBuf> = repo.branches.iter().filter_map(|b| b.tree.as_ref()).collect();
        let home = |dir: &Path| trees.iter().copied().filter(|t| dir.starts_with(t)).max_by_key(|t| t.as_os_str().len());
        let at_work: Vec<(&PathBuf, &super::ident::Ident)> = self.used.iter().filter_map(|id| Some((home(self.hist.live.get(id)?.cwd.as_deref()?)?, self.idents.by_pane.get(id)?))).collect();
        let branches = repo.branches.iter().filter_map(|b| {
            let (s, at) = rate_all(query, &b.name, "branch").filter(|r| r.0 >= 1.0)?;
            let who = b.tree.as_ref().map(|t| at_work.iter().filter(|w| w.0 == t).map(|w| w.1).min_by_key(|w| w.tool.is_none()));
            let (detail, go) = match (&b.tree, who.flatten()) {
                (Some(t), Some(w)) => (w.name.clone(), Go::Tree(t.clone(), true)),
                (Some(t), None) => (super::branches::tilde(t), Go::Tree(t.clone(), false)),
                (None, _) => (b.subject.clone(), Go::Switch(repo.root.clone(), b.name.clone())),
            };
            let mut h = Hit::new(b.name.clone(), detail, Mark::Icon(Icon::Git), go);
            (h.keys, h.score, h.at) = (b.when.clone(), s, at);
            Some(h)
        });
        let branches = branches.collect();
        let commits = repo.commits.iter().enumerate().filter_map(|(i, [hash, subject, when])| {
            let (s, at) = match rate(query, subject).filter(|r| r.0 >= 1.4) {
                Some(r) => r,
                None if query.len() >= 4 && hash.starts_with(&query.to_lowercase()) => (3.0, vec![]),
                None => return None,
            };
            let mut h = Hit::new(subject.clone(), hash.clone(), Mark::Icon(Icon::Clock), Go::Commit(hash.clone()));
            // (After the branches, and after files and commands as good.)
            (h.keys, h.score, h.at) = (when.clone(), s - 0.8 - i as f32 * 0.0005, at);
            Some(h)
        });
        let commits = commits.collect();
        (branches, commits)
    }

    /// What the box shows for `query`.
    fn find(&self, query: &str) -> Vec<Section> {
        let only = self.finder.only;
        let empty = query.is_empty();
        let room = |k: Kind| if only == Some(k) { 200 } else { k.room(empty) };
        let mut out: Vec<Section> = Vec::new();
        let (waiting, panes): (Vec<Hit>, Vec<Hit>) = self.pane_hits(query).into_iter().partition(|h| h.state == Some(State::Blocked));
        out.extend(section(Kind::Waiting, waiting, room(Kind::Waiting)));
        out.extend(section(Kind::Panes, panes, room(Kind::Panes)));

        // Files: with nothing typed, those last looked at and then those last changed.
        let file = |p: &Path, rel: String, at: &[usize], score: f32| {
            let dir = rel.rfind('/').map_or(0, |i| rel[..i].chars().count() + 1);
            let name: String = rel.chars().skip(dir).collect();
            let mut h = Hit::new(name, rel.chars().take(dir.saturating_sub(1)).collect::<String>(), Mark::Icon(Icon::File), Go::File(p.to_path_buf()));
            h.at = at.iter().filter(|&&i| i >= dir).map(|i| i - dir).collect();
            h.score = score;
            h
        };
        let files: Vec<Hit> = if empty {
            self.sidebar.recent_files(12).into_iter().enumerate().map(|(i, (p, rel))| file(&p, rel, &[], -(i as f32))).collect()
        } else {
            self.sidebar.find_files(query).into_iter().enumerate().map(|(i, (p, rel, at))| {
                // Their own order stands; how good the group is, the best one's name says.
                let name = rel.rsplit('/').next().unwrap_or(&rel);
                let s = rate(query, name).map_or(1.2, |r| r.0.max(1.2));
                file(&p, rel, &at, s.min(3.4) - i as f32 * 0.01)
            }).collect()
        };
        out.extend(section(Kind::Files, files, room(Kind::Files)));

        let commands: Vec<Hit> = entries(self).into_iter().filter_map(|e| {
            let mut h = Hit::new(e.label.clone(), e.group, Mark::Icon(e.icon), Go::Cmd(e.cmd.clone()));
            h.keys = e.keys.to_string();
            if empty {
                let at = FIRST.iter().position(|f| *f == e.label)?;
                h.score = -(at as f32);
            } else {
                (h.score, h.at) = rate_all(query, &e.label, &format!("{} {}", e.group, e.search))?;
                // Themes and single settings give way to commands as good.
                h.score -= match e.cmd { Cmd::SettingsAt(_) => 0.05, Cmd::Theme(_) => 0.08, _ => 0.0 };
            }
            Some(h)
        }).collect();
        out.extend(section(Kind::Commands, commands, room(Kind::Commands)));

        let lines = self.recent_lines().into_iter().enumerate().filter_map(|(i, l)| {
            let (s, at) = rate(query, &l).filter(|r| empty || r.0 >= 1.4)?;
            let mut h = Hit::new(l.clone(), "", Mark::Icon(Icon::Terminal), Go::Line(l));
            (h.score, h.at) = (if empty { 0.0 } else { (s * 4.0).round() / 4.0 } - i as f32 * 0.0001, at);
            Some(h)
        }).collect();
        out.extend(section(Kind::Lines, lines, room(Kind::Lines)));

        if !empty {
            let (branches, commits) = self.repo_hits(query);
            out.extend(section(Kind::Branches, branches, room(Kind::Branches)));
            out.extend(section(Kind::Commits, commits, room(Kind::Commits)));
            let folders = self.recent_folders().into_iter().filter_map(|d| {
                let name = d.file_name()?.to_string_lossy().into_owned();
                let (s, at) = rate_all(query, &name, &super::branches::tilde(&d))?;
                let mut h = Hit::new(name, super::branches::tilde(&d), Mark::Icon(Icon::Folder), Go::Folder(d));
                (h.score, h.at) = (s, at);
                Some(h)
            }).collect();
            out.extend(section(Kind::Folders, folders, room(Kind::Folders)));
            let closed = self.hist.store.entries.iter().filter_map(|e| {
                let (title, detail) = e.describe();
                let (s, at) = rate_all(query, &title, &detail).filter(|r| r.0 >= 0.9)?;
                let mark = e.panes().iter().find_map(|p| p.agent.as_ref()).map_or(Mark::Icon(Icon::History), |a| Mark::Tool(a.kind.id()));
                let mut h = Hit::new(title, detail, mark, Go::Closed(e.id));
                (h.score, h.at) = (s - 0.3, at);
                Some(h)
            }).collect();
            out.extend(section(Kind::Closed, closed, room(Kind::Closed)));
            let text = self.finder.text.lock().unwrap_or_else(|e| e.into_inner());
            if text.0 == query {
                let found = text.1.iter().enumerate().map(|(i, (id, line, words))| {
                    let label = around(words, query);
                    let who = self.idents.by_pane.get(id).map(|w| w.name.clone()).unwrap_or_default();
                    let mut h = Hit::new(label.clone(), "", Mark::Icon(Icon::Text), Go::Text(*id, *line));
                    (h.keys, h.at) = (super::panes::short(&who, 24), rate(query, &label).map(|r| r.1).unwrap_or_default());
                    // (It has the very words, which is worth more than letters here and there in a name.)
                    h.score = 1.6 - i as f32 * 0.001;
                    h
                }).collect();
                out.extend(section(Kind::Text, found, room(Kind::Text)));
            }
            // The group with the best row first.
            out.sort_by(|a, b| {
                let best = |s: &Section| (s.hits[0].score * 4.0).round() + if s.kind == Kind::Waiting { 100.0 } else { 0.0 };
                best(b).total_cmp(&best(a)).then(a.kind.cmp(&b.kind))
            });
        }
        if let Some(k) = only {
            out.retain(|s| s.kind == k);
        }
        out
    }

    /// Searches what the panes printed, on a thread, once the typing has paused.
    fn find_text(&mut self, query: &str) {
        let f = &mut self.finder;
        if f.text_for != query {
            f.text_for = query.to_string();
            f.text_due = (query.chars().count() >= 3).then(|| Instant::now() + Duration::from_millis(160));
        }
        let Some(due) = f.text_due else { return };
        if let Some(wait) = due.checked_duration_since(Instant::now()).filter(|w| !w.is_zero()) {
            self.ctx.request_repaint_after(wait);
            return;
        }
        f.text_due = None;
        let (out, query, ctx) = (f.text.clone(), query.to_string(), self.ctx.clone());
        // (Those nobody was in yet too: after a restart that is most of them.)
        let others = self.panes.keys().filter(|id| !self.used.contains(id));
        let terms: Vec<_> = self.used.iter().chain(others).filter_map(|id| Some((*id, self.panes.get(id)?.term.clone()))).collect();
        let _ = std::thread::Builder::new().name("s-term-find".into()).spawn(move || {
            let mut found = Vec::new();
            for (id, term) in terms {
                let lines = printed(&term.lock(), &query, 12);
                found.extend(lines.into_iter().map(|(l, s)| (id, l, s)));
            }
            *out.lock().unwrap_or_else(|e| e.into_inner()) = (query, found);
            ctx.request_repaint();
        });
    }

    pub(super) fn finder_ui(&mut self, ctx: &egui::Context) {
        let query = self.finder.query.trim().to_string();
        self.find_text(&query);
        let listed = self.sidebar.files_listed() && self.finder.repo.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        let stale = self.finder.enter || self.finder.made.as_ref().is_none_or(|(q, at)| *q != query || at.elapsed() > Duration::from_millis(300));
        if stale {
            let was = self.finder.rows().nth(self.finder.selected).map(|h| h.go.clone()).filter(|_| self.finder.selected > 0 && self.finder.made.as_ref().is_some_and(|m| m.0 == query));
            self.finder.sections = self.find(&query);
            self.finder.made = Some((query.clone(), Instant::now()));
            // The row the user is on stays theirs when others come in above it.
            if let Some(i) = was.and_then(|go| self.finder.rows().position(|h| h.go == go)) {
                self.finder.selected = i;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(320));
        // "Ask S-term": first for a question, else last.
        let can_ask = !query.is_empty() && self.finder.only.is_none();
        let best = self.finder.sections.first().map_or(0.0, |s| s.hits[0].score);
        let ask_first = can_ask && (best == 0.0 || (asks(&query) && best < 1.9));
        let n = self.finder.rows().count() + usize::from(can_ask);
        // Nothing has the word: that is said, and Enter waits for the user to go to the one row there is.
        let nothing = can_ask && self.finder.sections.is_empty();
        let looking = nothing && query.chars().count() >= 3 && self.finder.text.lock().unwrap_or_else(|e| e.into_inner()).0 != query;
        // (A slow frame can hold several presses of an arrow: each is a step.)
        let (down, up, enter) = ctx.input_mut(|i| (i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown), i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp), i.consume_key(Modifiers::NONE, Key::Enter)));
        let (pg_down, pg_up) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::PageDown), i.consume_key(Modifiers::NONE, Key::PageUp)));
        let keyed = down > 0 || up > 0 || pg_down || pg_up;
        self.finder.picked |= keyed;
        let idle = nothing && may_be_a_name(&query) && !self.finder.picked;
        if n > 0 {
            let s = self.finder.selected.min(n - 1);
            self.finder.selected = if down != up { (s + down + n - up % n) % n } else if pg_down { (s + 8).min(n - 1) } else if pg_up { s.saturating_sub(8) } else { s };
        }
        // Words and Enter typed as fast as the box opens come before the project's files are listed: Enter waits for them a
        // moment, unless what it would open has the words already.
        let enter = enter || self.finder.enter;
        self.finder.enter = enter && !listed && !query.is_empty() && best < 2.0 && self.finder.opened.is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
        let enter = enter && !self.finder.enter;

        let look = self.look.clone();
        let screen = ctx.screen_rect();
        let width = (screen.width() - 40.0).min(660.0);
        let pos = self.island_pos(screen, width);
        let (mut close, mut run) = (false, None::<Go>);
        egui::Area::new(Id::new("s-term-palette-backdrop")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), CLICK);
            ui.painter().rect_filled(r, 0.0, self.look.shade(90));
            close = resp.clicked();
        });
        let theme = self.theme.clone();
        let words = prompt_words(self.can_ask());
        let logo = self.logo.id();
        let turn = self.config.animations.then(|| ctx.input(|i| i.time));
        egui::Area::new(Id::new("s-term-palette")).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
            crate::glass::frame(ui, &theme, 18.0, theme.elevated, crate::glass::Lift::High, 10.0, |ui| {
                ui.set_width(width - 20.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(22.0, 28.0), egui::Sense::hover());
                    icons::draw(ui.painter(), Icon::Search, icons::center_rect(r.center(), 15.0), theme.accent);
                    let edit = egui::TextEdit::singleline(&mut self.finder.query).hint_text(words).frame(false).font(look::ui(15.0, W::Regular)).desired_width(f32::INFINITY);
                    let resp = ui.add(edit);
                    if self.finder.just_opened {
                        resp.request_focus();
                        self.finder.just_opened = false;
                    }
                    if resp.changed() {
                        (self.finder.selected, self.finder.only, self.finder.enter, self.finder.picked) = (0, None, false, false);
                    }
                });
                ui.add_space(4.0);
                let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
                ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0_f32, look.line));
                let tall = (screen.max.y - pos.y - 110.0).clamp(160.0, 520.0);
                let mut only = self.finder.only;
                let mut over = None;
                egui::ScrollArea::vertical().max_height(tall).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let ask = Hit::new(format!("Ask S-term: “{query}”"), "", Mark::Icon(Icon::Sparkle), Go::Ask);
                    let mut i = 0;
                    let mut row = |ui: &mut egui::Ui, h: &Hit, i: &mut usize| {
                        let sel = *i == self.finder.selected && !idle;
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), CLICK);
                        if resp.hovered() && ui.input(|i| i.pointer.delta().length() > 0.0) {
                            over = Some(*i);
                        }
                        if sel && keyed {
                            ui.scroll_to_rect(r.expand2(vec2(0.0, 24.0)), None);
                        }
                        let t = ui.ctx().animate_bool_with_time(Id::new(("s-term-find-sel", *i)), sel, 0.08);
                        paint_row(ui.painter(), &look, h, r, t, resp.hovered(), logo, turn);
                        if resp.clicked() {
                            run = Some(h.go.clone());
                        }
                        *i += 1;
                    };
                    if nothing {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), egui::Sense::hover());
                        let said = if looking { "Looking…".to_string() } else { format!("Nothing named “{query}”") };
                        look::text_cut(ui.painter(), pos2(r.min.x + 12.0, r.center().y + 3.0), &said, look::ui(13.5, W::Regular), look.ink2, r.width() - 24.0);
                    }
                    if ask_first {
                        ui.add_space(6.0);
                        row(ui, &ask, &mut i);
                    }
                    for s in &self.finder.sections {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), egui::Sense::hover());
                        look::overline(ui.painter(), pos2(r.min.x + 10.0, r.max.y - 10.0), s.kind.title(query.is_empty()), if s.kind == Kind::Waiting { look.warn } else { look.ink3 }, r.width() * 0.6);
                        if s.total > s.hits.len() || only == Some(s.kind) {
                            let label = if only.is_some() { "Back to everything".to_string() } else { format!("All {}", s.total) };
                            let w = ui.painter().layout_no_wrap(label.clone(), look::ui(11.5, W::Medium), look.ink3).size().x;
                            let hr = Rect::from_min_max(pos2(r.max.x - w - 18.0, r.max.y - 21.0), pos2(r.max.x - 4.0, r.max.y - 1.0));
                            let resp = ui.interact(hr, Id::new(("s-term-find-all", s.kind as u8)), CLICK);
                            ui.painter().text(pos2(hr.max.x - 6.0, r.max.y - 10.0), egui::Align2::RIGHT_CENTER, label, look::ui(11.5, W::Medium), if resp.hovered() { look.ink1 } else { look.ink3 });
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                only = if only.is_some() { None } else { Some(s.kind) };
                            }
                        }
                        s.hits.iter().for_each(|h| row(ui, h, &mut i));
                    }
                    if can_ask && !ask_first {
                        ui.add_space(8.0);
                        row(ui, &ask, &mut i);
                    }
                    ui.add_space(4.0);
                });
                if only != self.finder.only {
                    (self.finder.only, self.finder.made, self.finder.selected, self.finder.just_opened) = (only, None, 0, true);
                }
                if let Some(i) = over {
                    (self.finder.selected, self.finder.picked) = (i, true);
                }
                let (f, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), egui::Sense::hover());
                ui.painter().hline(f.x_range(), f.min.y, Stroke::new(1.0_f32, look.line));
                look::text_cut(ui.painter(), pos2(f.min.x + 10.0, f.max.y - 8.0), "↑↓ move    esc close", look::ui(11.5, W::Regular), look.ink3, f.width() - 20.0);
            });
        });
        if enter && n > 0 && !idle {
            let s = self.finder.selected;
            run = match (ask_first, s) {
                (true, 0) => Some(Go::Ask),
                _ => Some(self.finder.rows().nth(s - usize::from(ask_first)).map_or(Go::Ask, |h| h.go.clone())),
            };
        }
        if let Some(go) = run {
            self.palette.open = false;
            self.go(go, query, ctx);
        } else if close {
            self.palette.open = false;
        }
    }

    /// There is an assistant to ask.
    pub(super) fn can_ask(&mut self) -> bool {
        self.ask.has_key(self.config.ai_provider) || !self.ask.history.is_empty() || self.ask.busy()
    }

    fn go(&mut self, go: Go, query: String, ctx: &egui::Context) {
        use crate::sidebar::UiAction;
        match go {
            Go::Ask => {
                self.palette.open_ask();
                if self.ask.busy() {
                    self.ask.input = query;
                } else {
                    self.ask_send(query);
                }
            }
            Go::Cmd(c) => self.run_cmd(c, ctx),
            Go::Pane(w, id) => self.run_sidebar_actions(ctx, vec![UiAction::FocusPane(w, id)]),
            Go::File(p) => self.run_sidebar_actions(ctx, vec![UiAction::ViewAt(p, None)]),
            Go::Folder(d) => drop(self.open_tab_at(Some(d))),
            Go::Line(l) => self.type_command(&l),
            Go::Closed(id) => self.history_op(id, crate::history::Op::Restore),
            Go::Text(id, line) => {
                self.focus_pane(id);
                self.find_at(&query, line);
            }
            Go::Tree(path, _) => self.run_sidebar_actions(ctx, vec![UiAction::OpenTree(path)]),
            // (As in Source control: git refuses when it would lose changes, and the notice there says so.)
            Go::Switch(root, branch) => {
                self.sidebar.show_branches(false, None);
                self.sidebar.branch_job(crate::worktrees::Job::Switch { root, branch });
            }
            Go::Commit(hash) => {
                // (It is one of the focused pane's project.)
                self.sidebar.unpin();
                self.sidebar.show_commit(&hash);
            }
        }
    }
}

/// The commands offered before anything is typed.
const FIRST: [&str; 4] = ["New tab", "Split right", "New task for an agent…", "Open settings"];

const ROW_H: f32 = 34.0;

/// The fill of the row Enter opens: the accent in the panel's own colour, to be found at arm's length. (Raised 2, the
/// frame's usual step up, is the colour of the box itself.)
fn chosen(look: &Look) -> Color32 {
    crate::theme::lerp_color(look.raised2, look.accent, 0.26)
}

/// A row, chosen by `t`; `hover` when the pointer is on it, which shows far less.
#[allow(clippy::too_many_arguments)]
fn paint_row(p: &egui::Painter, look: &Look, h: &Hit, r: Rect, t: f32, hover: bool, logo: egui::TextureId, turn: Option<f64>) {
    let fill = r.shrink2(vec2(2.0, 1.0));
    if hover && t < 1.0 {
        p.rect_filled(fill, 8.0, look.ink1.gamma_multiply(0.05));
    }
    if t > 0.0 {
        p.rect_filled(fill, 8.0, chosen(look).gamma_multiply(t));
        p.rect_filled(Rect::from_min_size(fill.min + vec2(2.0, 5.0), vec2(3.0, fill.height() - 10.0)), 1.5, look.accent.gamma_multiply(t));
    }
    // The quiet ink is made for the frame's grounds: on the accent's tint it takes a step up.
    let quiet = crate::theme::lerp_color(look.ink3, look.ink1, 0.6 * t);
    let y = r.center().y;
    let c = pos2(r.min.x + 22.0, y);
    let ink = crate::theme::lerp_color(look.ink3, look.ink1, t);
    match (&h.mark, &h.go) {
        (_, Go::Ask) => super::chrome::paint_glyph(p, logo, icons::center_rect(c, 18.0), ink),
        (Mark::Tool(tool), _) => drop(crate::usage_ui::tool_glyph(tool, p, c, 7.0, look.ink2, 1.0)),
        (Mark::Icon(i), _) => icons::draw(p, *i, icons::center_rect(c, 14.0), ink),
    }
    let mut right = r.max.x - 12.0;
    if t > 0.5 {
        right = look::key_hint(p, look, pos2(right, y), &format!("⏎ {}", h.go.verb()), 20.0).min.x - 10.0;
    }
    if let Some(s) = h.state {
        let (word, ink) = match s {
            State::Blocked => ("waiting", look.warn),
            State::Working => ("working", look.ink2),
            State::Done => ("done", look.good),
            State::Error => ("failed", look.bad),
            State::Idle => ("", look.ink3),
        };
        if !word.is_empty() {
            right = p.text(pos2(right, y), egui::Align2::RIGHT_CENTER, word, look::ui(12.0, W::Medium), ink).min.x - 8.0;
            look::state_mark(p, look, pos2(right - 4.0, y), h.state, ink, turn);
            right -= 18.0;
        }
    } else if matches!(h.go, Go::Cmd(_)) && !h.keys.is_empty() {
        right = look::key_hint(p, look, pos2(right, y), &h.keys, 20.0).min.x - 10.0;
    } else if !h.keys.is_empty() {
        right = p.text(pos2(right, y), egui::Align2::RIGHT_CENTER, &h.keys, look::ui(12.0, W::Regular), quiet).min.x - 10.0;
    }
    let x = r.min.x + 42.0;
    let mono = matches!(h.go, Go::Line(_) | Go::Text(..));
    let font = if mono { look::mono(12.5) } else { look::ui(13.5, W::Medium) };
    let (ink, hit) = (crate::theme::lerp_color(if h.at.is_empty() { look.ink1 } else { look.ink2 }, look.ink1, t), crate::theme::lerp_color(look.accent, look.ink1, 0.35 * t));
    // The label with what matched in the accent.
    let mut job = egui::text::LayoutJob::default();
    let mut at = h.at.iter().peekable();
    let mut run = String::new();
    let mut lit = false;
    for (i, ch) in h.label.chars().enumerate() {
        let on = at.next_if(|&&a| a == i).is_some();
        if on != lit && !run.is_empty() {
            job.append(&std::mem::take(&mut run), 0.0, egui::TextFormat::simple(font.clone(), if lit { hit } else { ink }));
        }
        lit = on;
        run.push(ch);
    }
    job.append(&run, 0.0, egui::TextFormat::simple(font, if lit { hit } else { ink }));
    job.wrap = egui::text::TextWrapping { max_width: (right - x).max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = p.layout_job(job);
    let w = g.size().x;
    p.galley(pos2(x, y - g.size().y / 2.0), g, ink);
    if right - x - w > 40.0 && !h.detail.is_empty() {
        look::place_cut(p, pos2(x + w + 10.0, y), &h.detail, look::ui(12.0, W::Regular), quiet, right - x - w - 10.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_answer_wins() {
        let r = |q: &str, t: &str| rate(q, t).map_or(0.0, |r| r.0);
        assert!(r("split", "Split right") > r("split", "Toggle split view"));
        assert!(r("status", "git status") > r("status", "status-line.sh helper") - 1.0);
        assert!(r("git st", "git status") > r("git st", "a digit story"));
        assert!(r("right split", "Split right") > 1.4, "its words in any order");
        assert_eq!(rate("right split", "Split right").unwrap().1, (0..5).chain(6..11).collect::<Vec<_>>());
        assert!(rate("xyz", "Split right").is_none());
        assert_eq!(rate("iß", "Weiß").unwrap().1, vec![2, 3]);
    }

    /// Words that are only in the other fields find a row too, after those with them in their name.
    #[test]
    fn a_place_finds_a_pane() {
        let (by_name, by_place) = (rate_all("shop", "shop", "").unwrap().0, rate_all("shop", "cargo test", "shop ⎇ main").unwrap());
        assert!(by_name > by_place.0);
        assert!(by_place.1.is_empty(), "nothing of its name is lit");
    }

    /// The row Enter opens stands off the box in every theme, and its words read on it.
    #[test]
    fn the_chosen_row_shows_in_every_theme() {
        let rgb = |c: Color32| s_style::Rgb { r: c.r(), g: c.g(), b: c.b() };
        for (id, _) in crate::theme::presets() {
            let theme = crate::theme::preset(id);
            let look = Look::of(&theme);
            let fill = chosen(&look);
            let (off, ink) = (s_style::color::contrast(rgb(fill), rgb(theme.elevated)), s_style::color::contrast(rgb(look.ink1), rgb(fill)));
            assert!(off >= 1.35, "{id}: {off} on the box");
            assert!(ink >= 4.5, "{id}: its words at {ink}");
            let quiet = s_style::color::contrast(rgb(crate::theme::lerp_color(look.ink3, look.ink1, 0.6)), rgb(fill));
            assert!(quiet >= 3.0, "{id}: its place at {quiet}");
        }
    }

    /// Branches come with the worktree that has them out, and commits the last first; a folder outside git has neither.
    #[test]
    fn the_repository_is_read_for_the_box() {
        let r = crate::git::tests::Repo::new("box");
        r.sh("git branch feat/reranker && git worktree add -q -b wip ../wip && echo x >> a.txt && git commit -qam 'Rerank with squared weights'");
        std::fs::create_dir_all(r.root().join("src")).unwrap();
        let repo = read_repo(&r.root().join("src"));
        let of = |n: &str| repo.branches.iter().find(|b| b.name == n).unwrap();
        assert_eq!(repo.branches.len(), 3);
        assert_eq!((of("main").tree.as_deref(), of("feat/reranker").tree.as_deref(), of("wip").tree.as_deref()), (Some(r.root().as_path()), None, Some(r.0.join("wip").as_path())));
        assert_eq!((of("wip").subject.as_str(), of("main").subject.as_str()), ("first", "Rerank with squared weights"));
        assert_eq!(repo.commits.iter().map(|c| c[1].as_str()).collect::<Vec<_>>(), ["Rerank with squared weights", "first"]);
        assert!(rate_all("rerank", "feat/reranker", "branch").unwrap().0 > 2.0);
        assert!(read_repo(Path::new("/")).branches.is_empty());
    }

    #[test]
    fn a_word_nobody_has_isnt_sent_to_the_assistant() {
        assert!(may_be_a_name("rerank") && may_be_a_name("feat/x"));
        assert!(!may_be_a_name("why?") && !may_be_a_name("undo commit") && !may_be_a_name("how do I undo a commit"));
    }

    #[test]
    fn a_question_is_for_the_assistant() {
        assert!(asks("why?") && asks("how do I undo a commit") && !asks("git status") && !asks("split right"));
    }

    #[test]
    fn printed_lines_are_found_newest_first() {
        let mut r = crate::status::tests::Reader::new(40, 5, 7);
        for i in 0..20 {
            r.print(&format!("line {i}\r\n"));
        }
        r.print("same error\r\nsame error\r\nan Error here");
        assert_eq!(printed(&r.term, "error", 5).iter().map(|f| f.1.as_str()).collect::<Vec<_>>(), ["an Error here", "same error"]);
        assert_eq!(printed(&r.term, "line", 3).iter().map(|f| f.1.as_str()).collect::<Vec<_>>(), ["line 19", "line 18", "line 17"]);
        let long = format!("{}needle{}", "x".repeat(90), "y".repeat(10));
        assert!(around(&long, "needle").starts_with("…x") && around(&long, "needle").chars().count() < 50);
    }
}
