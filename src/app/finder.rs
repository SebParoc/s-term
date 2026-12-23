//! The box (Ctrl+Shift+P, or a click on the island): one place to go anywhere. Empty, it offers what is likely next: the
//! agents that wait, the other panes (the last used first), recent files and commands. With something typed it searches the
//! panes, the projects, the files of every open one, the repository's branches and last commits, folders, commands, settings, recent
//! command lines, closed tabs and what the panes have printed, all at once, and the best group comes first. How well a row
//! answers is one table for all of them (`rank`: how the words name it, `Fit`, and what that is `worth` for its kind). With
//! an assistant to ask, "Ask S-term" is one of the rows too; with nothing found for a single word it is there to be chosen,
//! but Enter alone doesn't take it.
//!
//! What it shows is made again when the query changes and a few times a second (`STerm::find`); the panes' text is searched
//! on a thread of its own, since a long scrollback takes a while, another asks git when the box opens, and a third lists the
//! projects' files then (`listed`, kept from one time to the next).

use std::collections::{HashMap, HashSet};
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
    /// A project: the pane goes there if nothing was typed in it yet, else a tab opens in it.
    Project(PathBuf),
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
            Go::Project(_) => "go to the project",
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
    Projects,
    Branches,
    Commands,
    Files,
    Folders,
    Lines,
    Commits,
    Closed,
    Settings,
    Text,
}

impl Kind {
    fn title(self, empty: bool) -> &'static str {
        match self {
            Kind::Waiting => "Waiting for you",
            Kind::Panes => if empty { "Open" } else { "Panes" },
            Kind::Commands => "Commands",
            Kind::Settings => "Settings and themes",
            Kind::Files => if empty { "Recent files" } else { "Files" },
            Kind::Projects => "Projects",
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
            Kind::Settings => 4,
            Kind::Projects => 4,
            Kind::Folders | Kind::Closed => 3,
            Kind::Lines => if empty { 4 } else { 5 },
            Kind::Text | Kind::Branches | Kind::Commits => 5,
        }
    }
}

#[derive(Clone, PartialEq)]
enum Mark {
    Icon(Icon),
    /// An agent, by its tile, as in the roster: in its colour, quieter while it has nothing to do (`true`), grey once it is closed.
    Agent(&'static str, Option<Color32>, bool),
}

/// An agent in this state has nothing to do, or doesn't say: its tile is quiet, as in the roster.
fn idle(state: Option<State>) -> bool {
    matches!(state, None | Some(State::Idle))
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
    /// How well it answers (`rank`), and its place among those as good: the lower the sooner.
    score: f32,
    fine: f32,
    go: Go,
}

impl Hit {
    fn new(label: impl Into<String>, detail: impl Into<String>, mark: Mark, go: Go) -> Self {
        Hit { label: label.into(), detail: detail.into(), keys: String::new(), state: None, mark, at: vec![], score: 0.0, fine: 0.0, go }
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

/// The files of one project.
type Files = Arc<Vec<PathBuf>>;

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
        Some(Branch { name: f.next().filter(|n| !n.is_empty())?, tree: f.next().filter(|t| !t.is_empty()).map(PathBuf::from), when: f.next().map(|w| crate::sidebar::since(&w)).unwrap_or_default(), subject: f.next().unwrap_or_default() })
    });
    let branches = branches.collect();
    let log = git(&root, &["log", COMMITS, "-z", "--format=%h%x1f%s%x1f%cr"]).unwrap_or_default();
    let log = nul_split(&log);
    let commits = log.iter().filter_map(|c| {
        let mut f = c.trim_start_matches('\n').splitn(3, '\x1f').map(str::to_string);
        Some([f.next()?, f.next()?, crate::sidebar::since(&f.next()?)])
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
    /// The folders whose files it searches, the focused pane's first, and the name of each; and what is in them, read again
    /// each time the box opens.
    folders: Vec<(PathBuf, String)>,
    listed: Arc<Mutex<HashMap<PathBuf, Files>>>,
    /// The files found: for which words, in which lists.
    files: (String, Vec<Files>, Vec<Hit>),
    /// The projects to go to, read when the box opens: their folder, name and branch.
    projects: Vec<(PathBuf, String, Option<String>)>,
    /// The user went to a row (with an arrow or the pointer) since the words last changed.
    picked: bool,
}

impl Finder {
    pub fn open(&mut self) {
        *self = Finder { just_opened: true, opened: Some(Instant::now()), shell: self.shell.clone(), listed: self.listed.clone(), ..Default::default() };
    }

    fn rows(&self) -> impl Iterator<Item = &Hit> {
        self.sections.iter().flat_map(|s| &s.hits)
    }
}

/// How the words typed name a thing, the worst first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Fit {
    /// Its letters begin words, in order ("sr" for "Split right").
    Letters,
    /// It is in the other words the thing goes by: its folder, its place, what a setting is also called.
    Elsewhere,
    /// Each word begins one of the name's, in any order.
    Words,
    /// They are in it: somewhere, from the start of a word, as a whole word.
    Inside,
    WordStart,
    Word,
    /// It begins with them: with the start of a longer word, or with whole ones.
    Start,
    StartWord,
    Exact,
}

/// How `query` names `text`, and the characters that match.
fn fit(query: &str, text: &str) -> Option<(Fit, Vec<usize>)> {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let (q, cs) = (query.trim().chars().map(low).collect::<Vec<char>>(), text.chars().collect::<Vec<char>>());
    let t: Vec<char> = cs.iter().map(|&c| low(c)).collect();
    if q.is_empty() {
        return Some((Fit::Letters, vec![]));
    }
    // Between two words, also in `LoginForm` and `test_model`.
    let edge = |i: usize| i == 0 || i == t.len() || !t[i - 1].is_alphanumeric() || !t[i].is_alphanumeric() || (cs[i - 1].is_lowercase() && cs[i].is_uppercase());
    let find = |w: &[char]| (0..(t.len() + 1).saturating_sub(w.len())).filter(|&i| t[i..i + w.len()] == *w).max_by_key(|&i| (i == 0, edge(i) && edge(i + w.len()), edge(i), std::cmp::Reverse(i)));
    if let Some(i) = find(&q) {
        let end = i + q.len();
        let f = match (i == 0, edge(i), edge(end)) {
            (true, ..) if end == t.len() => Fit::Exact,
            (true, _, true) => Fit::StartWord,
            (true, ..) => Fit::Start,
            (_, true, true) => Fit::Word,
            (_, true, _) => Fit::WordStart,
            _ => Fit::Inside,
        };
        return Some((f, (i..end).collect()));
    }
    let words: Vec<&[char]> = q.split(|c| c.is_whitespace()).filter(|w| !w.is_empty()).collect();
    if words.len() > 1 {
        let found: Option<Vec<usize>> = words.iter().map(|w| find(w)).collect();
        if let Some(found) = found {
            let mut at: Vec<usize> = words.iter().zip(&found).flat_map(|(w, &i)| i..i + w.len()).collect();
            at.sort_unstable();
            at.dedup();
            return Some((if found.iter().all(|&i| edge(i)) { Fit::Words } else { Fit::Elsewhere }, at));
        }
    }
    fuzzy(query, text).map(|_| (Fit::Letters, vec![]))
}

/// How the words name the file `rel` (its path from its project's folder): by its name, with or without what comes after the
/// last dot, by the end of its path when they have a "/", else by its folders.
fn fit_file(query: &str, rel: &str) -> Fit {
    fn stem(s: &str) -> &str {
        let name = s.rfind('/').map_or(0, |i| i + 1);
        s.rfind('.').filter(|&i| i > name).map_or(s, |i| &s[..i])
    }
    let (q, low) = (query.trim().to_lowercase(), rel.to_lowercase());
    // (A dot in front counts as little: `gitignore`.)
    let is = |s: &str| s.strip_suffix(q.as_str()).is_some_and(|dir| dir.is_empty() || dir.ends_with('/') || dir == "." || dir.ends_with("/."));
    if !q.is_empty() && (is(&low) || is(stem(&low))) {
        return Fit::Exact;
    }
    if !q.contains('/') {
        if let Some((f, _)) = fit(query, rel.rsplit('/').next().unwrap_or(rel)).filter(|f| f.0 >= Fit::Words) {
            return f;
        }
    }
    match fit(query, rel) {
        Some((f, _)) if q.contains('/') => f.min(Fit::Start),
        Some((f, _)) if f > Fit::Letters => Fit::Elsewhere,
        _ => Fit::Letters,
    }
}

/// What naming a row of `kind` so is worth, the more the sooner; None: not enough to show it. An exact file name beats
/// everything. Panes, commands and files go by how well they are named alone, and what they tie in, `Kind`'s order settles.
/// Settings and themes stay under a file whose name begins with the words, however well they are named themselves: with
/// `model`, Enter opens `model.py`, and *Settings → Model* is there under it.
fn worth(kind: Kind, fit: Fit) -> Option<f32> {
    let plain = 1.0 + fit as u8 as f32;
    Some(match (kind, fit) {
        (Kind::Files, Fit::Exact) => EXACT_FILE,
        // The project or the tab a pane is in is as much its name as what runs there.
        (Kind::Waiting | Kind::Panes, Fit::Elsewhere) => 6.25,
        (Kind::Lines | Kind::Commits | Kind::Closed, Fit::Letters) => return None,
        (Kind::Settings, Fit::Letters) => 0.6,
        (Kind::Settings, _) => plain * 0.72 + 0.3,
        (Kind::Lines, _) => plain - 0.5,
        (Kind::Closed, _) => plain - 1.5,
        (Kind::Commits, _) => plain * 0.6,
        // (It has the very words, which is worth more than letters here and there in a name.)
        (Kind::Text, _) => 1.5,
        _ => plain,
    })
}

const EXACT_FILE: f32 = 9.5;

/// What a command or a setting is about, and how many characters come before it: "settings" for "Open settings", since nobody
/// types the verb.
fn about(label: &str) -> (&str, usize) {
    const VERBS: [&str; 6] = ["Switch to the ", "Toggle ", "Open ", "Show ", "Go to ", "Files: "];
    VERBS.iter().find_map(|v| Some((label.strip_prefix(v)?, v.len()))).unwrap_or((label, 0))
}

/// How well a row of `kind` answers `query`: by its name, or by the `others` words it goes by. And the characters of the name
/// that match.
fn rank(kind: Kind, query: &str, name: &str, others: &str) -> Option<(f32, Vec<usize>)> {
    if query.trim().is_empty() {
        return Some((0.0, vec![]));
    }
    let bare = match kind {
        Kind::Commands | Kind::Settings => Some(about(name)).filter(|a| a.1 > 0).and_then(|(rest, lead)| fit(query, rest).map(|(f, at)| (f, at.into_iter().map(|i| i + lead).collect()))),
        _ => None,
    };
    let elsewhere = (!others.is_empty()).then(|| fit(query, &format!("{name} {others}"))).flatten().filter(|f| f.0 > Fit::Letters);
    let elsewhere = elsewhere.map(|(_, at)| (Fit::Elsewhere, at.into_iter().filter(|&i| i < name.chars().count()).collect()));
    let ways = [fit(query, name), bare, elsewhere];
    ways.into_iter().flatten().filter_map(|(f, at): (Fit, Vec<usize>)| Some((worth(kind, f)?, at))).reduce(|a, b| if b.0 > a.0 { b } else { a })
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
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.fine.total_cmp(&b.fine)));
    let total = hits.len();
    hits.truncate(room);
    (total > 0).then_some(Section { kind, hits, total })
}

/// The group with the best row first; of two as good, the one that comes first in `Kind`.
fn put_in_order(sections: &mut [Section]) {
    sections.sort_by(|a, b| b.hits[0].score.total_cmp(&a.hits[0].score).then(a.kind.cmp(&b.kind)));
}

/// The row of the file at `path`: its name, its folder in the project (`rel` is its path there, `at` the characters of that that
/// match), and the `project` when it is another than the focused pane's.
fn file_row(path: PathBuf, rel: &str, at: &[usize], project: &str) -> Hit {
    let dir = rel.rfind('/').map_or(0, |i| rel[..i].chars().count() + 1);
    let mut h = Hit::new(rel.chars().skip(dir).collect::<String>(), rel.chars().take(dir.saturating_sub(1)).collect::<String>(), Mark::Icon(Icon::File), Go::File(path));
    h.at = at.iter().filter(|&&i| i >= dir).map(|i| i - dir).collect();
    h.keys = super::panes::short(project, 28);
    h
}

/// A file of the focused pane's project (`own`) says so when another project has one of that name.
fn tell_apart(files: &mut [Hit], own: &str) {
    let theirs: HashSet<String> = files.iter().filter(|h| !h.keys.is_empty()).map(|h| h.label.clone()).collect();
    files.iter_mut().filter(|h| h.keys.is_empty() && theirs.contains(&h.label)).for_each(|h| h.keys = super::panes::short(own, 28));
}

/// Projects of one name (a repository's worktrees) told apart by their branch.
pub(super) fn told_apart(found: Vec<(PathBuf, String, Option<String>)>) -> Vec<(PathBuf, String)> {
    let twice = |n: &str| found.iter().filter(|f| f.1 == n).count() > 1;
    found.iter().map(|(root, name, branch)| (root.clone(), match branch { Some(b) if twice(name) => format!("{name} · {b}"), _ => name.clone() })).collect()
}

/// A preference or a theme, which a file or a command goes before.
fn is_setting(e: &super::palette::Entry) -> bool {
    matches!(e.cmd, Cmd::SettingsAt(_) | Cmd::Theme(_) | Cmd::FlipTheme) || (e.group == "Preferences" && e.cmd != Cmd::Settings)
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
    let at = fit(query, line).and_then(|(_, at)| at.first().copied()).unwrap_or(0);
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
        self.finder.folders = self.box_folders();
        self.finder.projects = self.known_projects();
        let (out, folders, hidden, ctx) = (self.finder.listed.clone(), self.finder.folders.clone(), self.config.show_hidden, self.ctx.clone());
        let _ = std::thread::Builder::new().name("s-term-box-files".into()).spawn(move || {
            out.lock().unwrap_or_else(|e| e.into_inner()).retain(|root, _| folders.iter().any(|f| f.0 == *root));
            for (root, _) in folders {
                let files = Arc::new(crate::sidebar::project_files(&root, hidden));
                let mut all = out.lock().unwrap_or_else(|e| e.into_inner());
                // (The same list again leaves what was found in it as it is.)
                if all.get(&root).is_none_or(|f| *f != files) {
                    all.insert(root, files);
                }
                drop(all);
                ctx.request_repaint();
            }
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

    /// The folders whose files the box searches: the checkouts the window's panes work in and, for a pane outside any, its own
    /// folder; the focused pane's first, then the last used.
    fn box_folders(&mut self) -> Vec<(PathBuf, String)> {
        let here = self.tab().map(|t| t.focus);
        let ids = here.into_iter().chain(self.used.iter().copied()).chain(self.panes.keys().copied());
        let dirs: Vec<PathBuf> = ids.filter_map(|id| self.panes.get(&id)?.cwd()).collect();
        let mut out: Vec<(PathBuf, String, Option<String>)> = Vec::new();
        for dir in dirs {
            let p = self.projects.place(&dir);
            let (root, name) = if p.repo { (p.root, p.name) } else { (dir.clone(), crate::launchpad::tilde(&dir)) };
            if !out.iter().any(|o| o.0 == root) {
                out.push((root, name, p.branch));
            }
        }
        // (An agent may work in another checkout than its pane's folder.)
        for p in self.projects.list().iter().filter(|p| p.branch.is_some()) {
            if !out.iter().any(|o| o.0 == p.root) {
                out.push((p.root.clone(), p.name.clone(), p.branch.clone()));
            }
        }
        told_apart(out)
    }

    /// Finds `query` in the files of every open project; again only when the words or the lists are others.
    fn find_files(&mut self, query: &str) {
        if query.is_empty() {
            return;
        }
        let here = self.finder.folders.first().map(|f| f.0.clone());
        // The side panel's own lists are the newest, and have the folders it shows beside the project.
        let mut lists = self.sidebar.file_lists();
        {
            let known = self.finder.listed.lock().unwrap_or_else(|e| e.into_inner());
            for (root, _) in &self.finder.folders {
                if let Some(files) = known.get(root).filter(|_| !lists.iter().any(|l| l.0 == *root)) {
                    lists.push((root.clone(), files.clone()));
                }
            }
        }
        lists.sort_by_key(|l| here.as_ref() != Some(&l.0));
        let f = &self.finder;
        if f.files.0 == query && f.files.1.len() == lists.len() && f.files.1.iter().zip(&lists).all(|(a, b)| Arc::ptr_eq(a, &b.1)) {
            return;
        }
        let (mut seen, mut hits) = (HashSet::new(), Vec::new());
        for (root, files) in &lists {
            let own = here.as_ref() == Some(root);
            let name = f.folders.iter().find(|f| f.0 == *root).map_or_else(|| crate::launchpad::tilde(root), |f| f.1.clone());
            for (i, (path, rel, at)) in crate::sidebar::find_files(query, root, files).into_iter().enumerate() {
                let Some(score) = worth(Kind::Files, fit_file(query, &rel)).filter(|_| seen.insert(path.clone())) else { continue };
                let mut h = file_row(path, &rel, &at, if own { "" } else { &name });
                // (At equal match the focused project's come first, each project's in the order they were found.)
                (h.score, h.fine) = (score, i as f32 + if own { 0.0 } else { 1000.0 });
                hits.push(h);
            }
        }
        tell_apart(&mut hits, f.folders.first().map_or("", |f| f.1.as_str()));
        self.finder.files = (query.to_string(), lists.into_iter().map(|l| l.1).collect(), hits);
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
            let mark = who.tool.map_or(Mark::Icon(Icon::Terminal), |t| Mark::Agent(t, who.hue, idle(who.state)));
            let mut h = Hit::new(who.name.clone(), place.clone(), mark, Go::Pane(None, id));
            h.state = who.state;
            // (A shell's name is only its place: the row says what it runs or ran last too.)
            if let Some(ran) = &who.ran {
                h.detail = format!("{ran}  ·  {place}");
            }
            if who.state == Some(State::Blocked) {
                h.detail = who.msg.clone().unwrap_or(place.clone());
            }
            if let Some((score, at)) = rank(Kind::Panes, query, &who.name, &format!("{place} {tab} {} {} pane", who.ran.as_deref().unwrap_or(""), who.tool.map(super::ident::tool_name).unwrap_or("shell"))) {
                (h.score, h.at) = (score, at);
                out.push(h);
            }
        }
        for a in self.sidebar.agents.iter().filter(|a| a.window.is_some()) {
            let name = if a.name.is_empty() { super::ident::agent_name(a.tool, &a.title) } else { a.name.clone() };
            let mut h = Hit::new(name.clone(), if a.state == Some(State::Blocked) { a.msg.clone().unwrap_or_default() } else { "in another window".into() }, Mark::Agent(a.tool, a.hue.map(|s| crate::theme::agent_hue(&self.theme, s)), idle(a.state)), Go::Pane(a.window, a.pane));
            h.state = a.state;
            if let Some((score, at)) = rank(Kind::Panes, query, &name, &format!("{} pane window", super::ident::tool_name(a.tool))) {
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
            let (s, at) = rank(Kind::Branches, query, &b.name, "branch")?;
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
        let commits = repo.commits.iter().filter_map(|[hash, subject, when]| {
            let (s, at) = match rank(Kind::Commits, query, subject, "") {
                Some(r) => r,
                None if query.len() >= 4 && hash.starts_with(&query.to_lowercase()) => (7.0, vec![]),
                None => return None,
            };
            let mut h = Hit::new(subject.clone(), hash.clone(), Mark::Icon(Icon::Clock), Go::Commit(hash.clone()));
            (h.keys, h.score, h.at) = (when.clone(), s, at);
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

        // Files: with nothing typed, those last looked at and then those last changed; else `find_files` has them.
        let files: Vec<Hit> = if empty {
            self.sidebar.recent_files(12).into_iter().enumerate().map(|(i, (p, rel))| Hit { fine: i as f32, ..file_row(p, &rel, &[], "") }).collect()
        } else {
            self.finder.files.2.clone()
        };
        out.extend(section(Kind::Files, files, room(Kind::Files)));

        let (mut commands, mut settings) = (Vec::new(), Vec::new());
        for e in entries(self) {
            let kind = if is_setting(&e) { Kind::Settings } else { Kind::Commands };
            let mut h = Hit::new(e.label.clone(), e.group, Mark::Icon(e.icon), Go::Cmd(e.cmd.clone()));
            h.keys = e.keys.to_string();
            if empty {
                let Some(at) = FIRST.iter().position(|f| *f == e.label) else { continue };
                h.fine = at as f32;
            } else {
                let Some((score, at)) = rank(kind, query, &e.label, &format!("{} {}", e.group, e.search)) else { continue };
                (h.score, h.at) = (score, at);
                // (Settings itself before what changes it at once, but for the theme, which one wants to see change.)
                h.fine = match e.cmd { Cmd::FlipTheme => 0.0, Cmd::SettingsAt(_) => 1.0, _ => 2.0 };
            }
            if kind == Kind::Settings { settings.push(h) } else { commands.push(h) }
        }
        out.extend(section(Kind::Commands, commands, room(Kind::Commands)));
        if !empty {
            out.extend(section(Kind::Settings, settings, room(Kind::Settings)));
        }

        let lines = self.recent_lines().into_iter().enumerate().filter_map(|(i, l)| {
            let (s, at) = rank(Kind::Lines, query, &l, "")?;
            let mut h = Hit::new(l.clone(), "", Mark::Icon(Icon::Terminal), Go::Line(l));
            (h.score, h.fine, h.at) = (s, i as f32, at);
            Some(h)
        }).collect();
        out.extend(section(Kind::Lines, lines, room(Kind::Lines)));

        if !empty {
            let (branches, commits) = self.repo_hits(query);
            out.extend(section(Kind::Branches, branches, room(Kind::Branches)));
            out.extend(section(Kind::Commits, commits, room(Kind::Commits)));
            let projects = self.finder.projects.iter().filter_map(|(root, name, branch)| {
                let place = crate::launchpad::tilde(root) + &branch.as_ref().map(|b| format!(" ⎇ {b}")).unwrap_or_default();
                let (s, at) = rank(Kind::Projects, query, name, &format!("go to project {place}"))?;
                let mut h = Hit::new(name.clone(), place, Mark::Icon(Icon::FolderOpen), Go::Project(root.clone()));
                (h.score, h.at) = (s, at);
                Some(h)
            }).collect();
            out.extend(section(Kind::Projects, projects, room(Kind::Projects)));
            let folders = self.recent_folders().into_iter().filter(|d| !self.finder.projects.iter().any(|p| p.0 == *d)).filter_map(|d| {
                let name = d.file_name()?.to_string_lossy().into_owned();
                let (s, at) = rank(Kind::Folders, query, &name, &super::branches::tilde(&d))?;
                let mut h = Hit::new(name, super::branches::tilde(&d), Mark::Icon(Icon::Folder), Go::Folder(d));
                (h.score, h.at) = (s, at);
                Some(h)
            }).collect();
            out.extend(section(Kind::Folders, folders, room(Kind::Folders)));
            let closed = self.hist.store.entries.iter().filter_map(|e| {
                let (title, detail) = e.describe();
                let (s, at) = rank(Kind::Closed, query, &title, &detail)?;
                let mark = e.panes().iter().find_map(|p| p.agent.as_ref()).map_or(Mark::Icon(Icon::History), |a| Mark::Agent(a.kind.id(), None, true));
                let mut h = Hit::new(title, detail, mark, Go::Closed(e.id));
                (h.score, h.at) = (s, at);
                Some(h)
            }).collect();
            out.extend(section(Kind::Closed, closed, room(Kind::Closed)));
            let text = self.finder.text.lock().unwrap_or_else(|e| e.into_inner());
            if text.0 == query {
                let found = text.1.iter().enumerate().map(|(i, (id, line, words))| {
                    let label = around(words, query);
                    let who = self.idents.by_pane.get(id).map(|w| w.name.clone()).unwrap_or_default();
                    let mut h = Hit::new(label.clone(), "", Mark::Icon(Icon::Text), Go::Text(*id, *line));
                    (h.keys, h.at) = (super::panes::short(&who, 24), fit(query, &label).map(|r| r.1).unwrap_or_default());
                    (h.score, h.fine) = (worth(Kind::Text, Fit::Inside).unwrap_or_default(), i as f32);
                    h
                }).collect();
                out.extend(section(Kind::Text, found, room(Kind::Text)));
            }
            put_in_order(&mut out);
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
        let known = |f: &Finder| { let l = f.listed.lock().unwrap_or_else(|e| e.into_inner()); f.folders.iter().all(|f| l.contains_key(&f.0)) };
        let listed = known(&self.finder) && self.finder.repo.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        let stale = self.finder.enter || self.finder.made.as_ref().is_none_or(|(q, at)| *q != query || at.elapsed() > Duration::from_millis(300));
        if stale {
            let was = self.finder.rows().nth(self.finder.selected).map(|h| h.go.clone()).filter(|_| self.finder.selected > 0 && self.finder.made.as_ref().is_some_and(|m| m.0 == query));
            self.find_files(&query);
            self.finder.sections = self.find(&query);
            self.finder.made = Some((query.clone(), Instant::now()));
            // The row the user is on stays theirs when others come in above it.
            if let Some(i) = was.and_then(|go| self.finder.rows().position(|h| h.go == go)) {
                self.finder.selected = i;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(320));
        // "Ask S-term", when there is one to ask: first for a question, else last.
        let all = !query.is_empty() && self.finder.only.is_none();
        let can_ask = all && self.can_ask();
        let best = self.finder.sections.first().map_or(0.0, |s| s.hits[0].score);
        let ask_first = can_ask && (best == 0.0 || (asks(&query) && Some(best) < worth(Kind::Panes, Fit::Inside)));
        let n = self.finder.rows().count() + usize::from(can_ask);
        // Nothing has the word: that is said, and Enter waits for the user to go to the one row there is.
        let nothing = all && self.finder.sections.is_empty();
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
        // Words and Enter typed as fast as the box opens come before the projects' files are listed: Enter waits for them a
        // moment, unless nothing in them could be better, so that it opens the same thing however fast one types.
        let enter = enter || self.finder.enter;
        self.finder.enter = enter && !listed && !query.is_empty() && !self.finder.picked && best < EXACT_FILE && self.finder.opened.is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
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
                        look::text_cut(ui.painter(), pos2(r.min.x + 12.0, r.center().y + 3.0), &said, look::ui(13.0, W::Regular), look.ink2, r.width() - 24.0);
                    }
                    if ask_first {
                        ui.add_space(6.0);
                        row(ui, &ask, &mut i);
                    }
                    for s in &self.finder.sections {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), egui::Sense::hover());
                        look::text_cut(ui.painter(), pos2(r.min.x + 12.0, r.max.y - 10.0), s.kind.title(query.is_empty()), look::ui(12.5, W::SemiBold), if s.kind == Kind::Waiting { look.warn } else { look.ink3 }, r.width() * 0.6);
                        if s.total > s.hits.len() || only == Some(s.kind) {
                            let label = if only.is_some() { "Back to everything".to_string() } else { format!("All {}", s.total) };
                            let w = ui.painter().layout_no_wrap(label.clone(), look::ui(12.5, W::Medium), look.ink3).size().x;
                            let hr = Rect::from_min_max(pos2(r.max.x - w - 18.0, r.max.y - 21.0), pos2(r.max.x - 4.0, r.max.y - 1.0));
                            let resp = ui.interact(hr, Id::new(("s-term-find-all", s.kind as u8)), CLICK);
                            ui.painter().text(pos2(hr.max.x - 6.0, r.max.y - 10.0), egui::Align2::RIGHT_CENTER, label, look::ui(12.5, W::Medium), if resp.hovered() { look.ink1 } else { look.ink3 });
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
                look::text_cut(ui.painter(), pos2(f.min.x + 10.0, f.max.y - 8.0), "↑↓ move    esc close", look::ui(12.5, W::Regular), look.ink3, f.width() - 20.0);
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
    pub(super) fn can_ask(&self) -> bool {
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
            // (To where one worked in it last; a pane of its own only where there is none.)
            Go::Project(d) if self.pane_in(&d).is_some() => {
                if let Some(id) = self.pane_in(&d) {
                    self.focus_pane(id);
                }
            }
            Go::Project(d) => match self.tab().map(|t| t.focus).filter(|id| self.panes.get(id).is_some_and(|p| p.untouched())) {
                Some(id) => self.start_act(id, super::start::StartAct::Run(super::start::cd(&d))),
                None => drop(self.open_tab_at(Some(d))),
            },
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
                self.sidebar.back_to(self.focused_cwd());
                self.sidebar.show_commit(&hash);
            }
        }
    }
}

/// The commands offered before anything is typed.
const FIRST: [&str; 4] = ["New session", "Split right", "New task", "Open settings"];

const ROW_H: f32 = 34.0;

/// The fill of the row Enter opens: the accent in the panel's own colour, to be found at arm's length. (Raised 2, the
/// frame's usual step up, is the colour of the box itself.)
fn chosen(look: &Look) -> Color32 {
    crate::theme::lerp_color(look.raised2, look.accent, 0.26)
}

/// A row, chosen by `t`; `hover` when the pointer is on it, which shows far less.
#[allow(clippy::too_many_arguments)]
/// How many characters show before what matched in a line that is cut at its beginning.
const BEFORE: usize = 14;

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
        (Mark::Agent(tool, hue, quiet), _) => look::tile(p, look, tool, hue.unwrap_or(look.ink3), *quiet, c, 20.0),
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
    let font = if mono { look::mono(12.5) } else { look::ui(13.0, W::Medium) };
    let (ink, hit) = (crate::theme::lerp_color(if h.at.is_empty() { look.ink1 } else { look.ink2 }, look.ink1, t), crate::theme::lerp_color(look.accent, look.ink1, 0.35 * t));
    // The label with what matched in the accent.
    let mut job = egui::text::LayoutJob::default();
    let mut at = h.at.iter().peekable();
    let mut run = String::new();
    let mut lit = false;
    // (A long line begins shortly before what matched, when that would be cut off its end.)
    let shown = |to: usize| p.layout_no_wrap(h.label.chars().take(to).collect(), font.clone(), ink).size().x;
    let from = h.at.first().filter(|_| h.at.last().is_some_and(|&last| shown(last + 1) > right - x - 12.0)).map_or(0, |&first| first.saturating_sub(BEFORE));
    if from > 0 {
        run.push('…');
    }
    for (i, ch) in h.label.chars().enumerate().skip(from) {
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
    fn words_name_a_thing_well_or_less_well() {
        let f = |q: &str, t: &str| fit(q, t).map(|f| f.0);
        assert_eq!(f("split", "Split"), Some(Fit::Exact));
        assert_eq!((f("split", "Split right"), f("spl", "Split right")), (Some(Fit::StartWord), Some(Fit::Start)));
        assert_eq!((f("form", "LoginForm.tsx"), f("mod", "test_model"), f("ode", "model")), (Some(Fit::Word), Some(Fit::WordStart), Some(Fit::Inside)));
        assert_eq!(fit("right split", "Split right"), Some((Fit::Words, (0..5).chain(6..11).collect())), "its words in any order");
        assert_eq!((f("sr", "Split right"), f("xyz", "Split right")), (Some(Fit::Letters), None));
        assert_eq!(fit("iß", "Weiß").unwrap().1, vec![2, 3]);
    }

    #[test]
    fn a_file_is_named_with_or_without_its_end() {
        let f = fit_file;
        for q in ["model", "Model.py", "src/model.py", "src/model"] {
            assert_eq!(f(q, "src/model.py"), Fit::Exact, "{q}");
        }
        assert_eq!((f("gitignore", ".gitignore"), f("gitignore", "web/.gitignore"), f("del", "src/model.py")), (Fit::Exact, Fit::Exact, Fit::Inside));
        assert_eq!((f("model", "src/model_notes.md"), f("model", "src/models.py"), f("model", "tests/test_model.py")), (Fit::StartWord, Fit::Start, Fit::Word));
        assert_eq!((f("model", "model/base.py"), f("rc/mod", "src/model.py"), f("mpy", "src/model.py")), (Fit::Elsewhere, Fit::Inside, Fit::Letters));
        assert_eq!(f("base model", "model/base.py"), Fit::Elsewhere, "its folder and its name");
    }

    /// The first row for `query` in a window with a thesis (the focused pane's) and a tuner: what Enter would do.
    fn first(query: &str) -> String {
        let row = |kind: Kind, name: &str, others: &str| {
            let (score, at) = rank(kind, query, name, others)?;
            let mut h = Hit::new(name, "", Mark::Icon(Icon::File), Go::Ask);
            (h.score, h.at) = (score, at);
            Some(h)
        };
        let all = |kind: Kind, rows: &[(&str, &str)]| section(kind, rows.iter().filter_map(|r| row(kind, r.0, r.1)).collect(), 50);
        let settings: Vec<(&str, &str)> = [("Switch to the light theme", "Theme light and dark mode bright daylight lecture sun night"), ("Theme: Ember", "Theme")].into_iter().chain(super::super::settings::SETTINGS_INDEX.iter().map(|s| (s.2, s.3))).collect();
        let files = [("tesi", "src/train.py"), ("tesi", "docs/model_notes.md"), ("tesi", "src/main.py"), ("tesi", "src/highlight.py"), ("tesi", "README.md"), ("tuner", "README.md"), ("tuner", "src/model.py"), ("tuner", "src/pitch.rs")];
        let files = files.iter().enumerate().filter_map(|(i, (project, rel))| {
            crate::sidebar::find_files(query, Path::new("/p"), &[Path::new("/p").join(rel)]).pop()?;
            let mut h = file_row(rel.into(), rel, &[], project);
            (h.score, h.fine, h.label) = (worth(Kind::Files, fit_file(query, rel))?, i as f32, format!("{project}/{rel}"));
            Some(h)
        });
        let mut out: Vec<Section> = vec![];
        out.extend(all(Kind::Panes, &[("cargo test", "tuner ⎇ main shell pane"), ("Fix the login redirect", "tesi ⎇ main Claude Code pane")]));
        out.extend(all(Kind::Projects, &[("tuner", "go to project ~/code/tuner ⎇ main"), ("apuntes", "go to project ~/uni/apuntes ⎇ main")]));
        out.extend(all(Kind::Branches, &[("main", "branch"), ("feat/reranker", "branch")]));
        out.extend(all(Kind::Commands, &[("New session", "Terminal"), ("Split right", "Terminal"), ("Split down", "Terminal"), ("Open settings", "Preferences"), ("History", "View show closed tabs"), ("Files", "View show explorer tree folder"), ("New task", "Branches agent start")]));
        out.extend(section(Kind::Files, files.collect(), 50));
        out.extend(all(Kind::Lines, &[("cargo test --workspace", ""), ("git checkout main", ""), ("python3 src/model.py", "")]));
        out.extend(all(Kind::Settings, &settings));
        put_in_order(&mut out);
        out.first().map(|s| s.hits[0].label.clone()).unwrap_or_default()
    }

    /// What Enter opens for what one really types.
    #[test]
    fn the_first_row_is_what_was_meant() {
        for (query, want) in [
            ("model", "tuner/src/model.py"),
            ("model.py", "tuner/src/model.py"),
            ("readme", "tesi/README.md"),
            ("main", "tesi/src/main.py"),
            ("pitch", "tuner/src/pitch.rs"),
            ("src/train", "tesi/src/train.py"),
            ("model_n", "tesi/docs/model_notes.md"),
            ("settings", "Open settings"),
            ("history", "History"),
            ("show history", "History"),
            ("new task", "New task"),
            ("theme", "Theme"),
            ("font size", "Font size"),
            ("light", "Switch to the light theme"),
            ("split", "Split right"),
            ("new", "New session"),
            ("cargo test", "cargo test"),
            ("cargo test --w", "cargo test --workspace"),
            ("fix the login", "Fix the login redirect"),
            ("login", "Fix the login redirect"),
            ("claude", "Fix the login redirect"),
            ("reranker", "feat/reranker"),
            ("apuntes", "apuntes"),
            ("go to project tun", "tuner"),
        ] {
            assert_eq!(first(query), want, "for {query}");
        }
    }

    /// Settings and themes never stand over a file whose name begins with the words.
    #[test]
    fn no_setting_goes_before_a_files_name() {
        let best = worth(Kind::Settings, Fit::Exact).unwrap();
        assert!(best < worth(Kind::Files, Fit::Start).unwrap() && best < worth(Kind::Commands, Fit::Start).unwrap());
        assert!(best > worth(Kind::Files, Fit::Word).unwrap(), "a setting's own title still says it is meant");
    }

    /// Words that are only in the other fields find a row too, after those with them in their name.
    #[test]
    fn a_place_finds_a_pane() {
        let (by_name, by_place) = (rank(Kind::Panes, "shop", "shop", "").unwrap().0, rank(Kind::Panes, "shop", "cargo test", "shop ⎇ main").unwrap());
        assert!(by_name > by_place.0);
        assert!(by_place.1.is_empty(), "nothing of its name is lit");
        assert_eq!(rank(Kind::Commands, "settings", "Open settings", "").unwrap().1, (5..13).collect::<Vec<_>>());
    }

    /// Of files with one name, each says its project, the pane's own too; one that is alone in having it says nothing.
    #[test]
    fn files_of_one_name_say_their_project() {
        let mut hits = [("src/main.py", ""), ("src/pitch.rs", ""), ("app/main.py", "tuner")].map(|(rel, project)| file_row(rel.into(), rel, &[], project));
        tell_apart(&mut hits, "tesi");
        assert_eq!(hits.map(|h| h.keys), ["tesi", "", "tuner"]);
    }

    #[test]
    fn worktrees_are_told_apart_by_their_branch() {
        let p = |root: &str, name: &str, branch: &str| (PathBuf::from(root), name.to_string(), Some(branch.to_string()));
        let names: Vec<String> = told_apart(vec![p("/a", "app", "main"), p("/a-fix", "app", "fix"), p("/b", "tuner", "main")]).into_iter().map(|p| p.1).collect();
        assert_eq!(names, ["app · main", "app · fix", "tuner"]);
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
        assert_eq!(fit("rerank", "feat/reranker").unwrap().0, Fit::WordStart);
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
