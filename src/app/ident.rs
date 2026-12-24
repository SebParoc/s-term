//! Who is in each pane, as the roster and the pane headers name it: a name that stays, the project and branch it works in
//! (`projects.rs`), what a shell runs or ran last, an agent's colour (kept while its pane lives), what it is doing and what it has changed (`Edits`). `STerm::idents`
//! makes it once a frame from what other parts already read (titles, `track_agents`, the History's reads of /proc
//! every 2 s, the last program `Pane::poll_activity` saw), so drawing reads nothing itself.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::Color32;

use super::STerm;
use crate::pane::PaneId;
use crate::sidebar::Change;
use crate::status::State;
use crate::theme::AGENT_HUES;

/// How often what the agents changed is added up again.
const EDITS_EVERY: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Ident {
    /// What the pane is called, which no command changes: the name the user gave it, an agent's conversation (its title), its
    /// launcher's, else a shell's place in its project ("Shell", "src", "src 2").
    pub name: String,
    /// The command line a shell runs, or ran last. None when nothing was seen to run.
    pub ran: Option<String>,
    /// That command, when the shell marks its commands: how long it runs, or how it ended.
    pub run: Option<crate::commands::Command>,
    /// A shell that waits at its prompt.
    pub idle: bool,
    /// The project it works in: its folder (what the roster files it under), and the repository's name. None outside one.
    pub root: PathBuf,
    pub project: Option<String>,
    pub branch: Option<String>,
    /// The folder, with ~ for home ("~/code").
    pub place: Option<String>,
    /// The folder within its project ("src/app"); empty at the top.
    pub within: String,
    /// `claude`, `codex` or `agy` while an agent runs there.
    pub tool: Option<&'static str>,
    /// An agent's colour.
    pub hue: Option<Color32>,
    /// What the agent reports (or is guessed) to be doing.
    pub state: Option<State>,
    /// Since when (unix seconds) it is in that state.
    pub since: Option<i64>,
    /// Its own line for that state: the question it waits on, what it finished.
    pub msg: Option<String>,
    /// What an agent's conversation has cost so far ("$0.31", or its tokens when no price is known).
    pub cost: Option<String>,
    /// The line that goes on with the agent's conversation, and whose it is (its process group): the History can't tell any more
    /// once its program has ended.
    pub resume: Option<(u32, String)>,
    /// The agent that ran here last, while nothing else has run since.
    pub ended: Option<Ended>,
}

/// An agent whose program ended: its pane keeps its name and colour until something else runs there.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ended {
    pub tool: &'static str,
    pub hue: Color32,
    name: String,
    /// The number of the command it was, when the shell marks its commands; how it ended, and when (unix seconds).
    run: Option<u64>,
    pub code: Option<i32>,
    pub at: i64,
    /// The line that goes on with its conversation, or when that isn't known the one that started it.
    pub again: Option<String>,
    /// How much had been typed in the pane by then: what was typed since may stand at the prompt.
    pub typed: u32,
    /// Its command line: the History says for up to two seconds more that it runs.
    argv: Vec<String>,
}

/// Whether the agent that ended stays the pane's: until another command is run there. `last`: the number of the shell's last
/// command, when it marks them; `busy`: a program runs in front.
fn still_ended(e: &Ended, last: Option<u64>, busy: bool) -> bool {
    !busy && (last.is_none() || e.run.is_none() || last == e.run)
}

/// Whether a command's line starts its program when it is typed again: all of it is known, and it isn't what only took a program
/// up again that Ctrl+Z had put aside (`fg`, `%1`).
fn starts(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or_default();
    crate::commands::whole(line) && !first.is_empty() && first != "fg" && !first.starts_with('%')
}

impl Ident {
    /// "s-term ⎇ fix-meter", or the folder outside a repository.
    #[allow(dead_code)]
    pub fn where_(&self) -> Option<String> {
        match (&self.project, &self.branch) {
            (Some(p), Some(b)) => Some(format!("{p} ⎇ {b}")),
            (Some(p), None) => Some(p.clone()),
            _ => self.place.clone(),
        }
    }
}

/// What an agent has changed, as its row says it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Edits {
    /// The files it edited that aren't committed yet; or, when its project hasn't been in view since its last edit, all
    /// those it edited so far.
    pub files: usize,
    /// Lines added and removed in those files since the last commit. None for a project that isn't in view.
    pub lines: Option<(u32, u32)>,
    /// When it last edited a file (unix seconds, from its log).
    pub at: i64,
}

/// What `edited` (whole paths, from an agent's log) comes to among the uncommitted changes of the project at `root`. None when
/// it edited nothing there.
fn edits_in(edited: &[String], root: &Path, changes: &[Change]) -> Option<Edits> {
    let mine: HashSet<&Path> = edited.iter().filter_map(|f| Path::new(f).strip_prefix(root).ok()).collect();
    if mine.is_empty() {
        return None;
    }
    let of: Vec<&Change> = changes.iter().filter(|c| mine.contains(Path::new(&c.rel))).collect();
    let lines = (of.iter().filter_map(|c| c.adds).sum(), of.iter().filter_map(|c| c.dels).sum());
    Some(Edits { files: of.len(), lines: Some(lines), at: 0 })
}

/// An agent's name: the conversation's title (the agents name their terminal after it), else the tool's name.
pub(crate) fn agent_name(tool: &str, title: &str) -> String {
    let t = super::chrome::tab_title(title).trim();
    // (A folder is what the shell called the terminal before the agent came.)
    if t.is_empty() || t.starts_with(['/', '~']) || t.eq_ignore_ascii_case(tool) || t == "Claude Code" { tool_name(tool).to_string() } else { t.to_string() }
}

/// The identities, and what makes them: agents' colours and the repositories' branches.
#[derive(Default)]
pub(super) struct Idents {
    pub by_pane: HashMap<PaneId, Ident>,
    hues: HashMap<PaneId, usize>,
    /// The number each shell has among those that read the same, given once: closing the first renames no other.
    numbers: HashMap<PaneId, (String, usize)>,
    /// The names the user gave to panes of a split tab (a tab's own is `Tab::custom_title`).
    pub given: HashMap<PaneId, String>,
    /// The numbers the shells that ran nothing yet go by in this frame.
    fresh: Vec<(String, usize)>,
    /// What each agent (by its process group, other windows' too) has changed, and when that was added up.
    pub edits: HashMap<u32, Edits>,
    edits_read: Option<Instant>,
    /// Screenshot mode's samples, instead of real ones.
    pub edits_demo: Option<HashMap<u32, Edits>>,
}

impl Idents {
    /// The pane's colour (one of `agent_hue`'s ten), given once and kept while the pane lives: the first no
    /// live agent wears, in this window or in `others` (other windows' agents' slots), else the one worn least.
    pub(super) fn slot(&mut self, id: PaneId, others: impl IntoIterator<Item = usize>) -> usize {
        if let Some(&s) = self.hues.get(&id) {
            return s;
        }
        let mut worn = [0usize; AGENT_HUES];
        for s in self.hues.values().copied().chain(others) {
            worn[s % AGENT_HUES] += 1;
        }
        let s = (0..AGENT_HUES).min_by_key(|&c| (worn[c], c)).unwrap_or(0);
        self.hues.insert(id, s);
        s
    }

    /// What the user called the pane `id` of `tab`: the tab's name is that of its one pane.
    pub(super) fn given_name(&self, tab: &super::Tab, id: PaneId) -> Option<String> {
        let alone = matches!(tab.root, crate::layout::Node::Leaf(_));
        tab.custom_title.as_ref().filter(|_| alone).or_else(|| self.given.get(&id)).cloned()
    }

    /// The numbers the shells have, for the window that takes them over; and here they are again.
    pub(super) fn numbered(&self) -> impl Iterator<Item = (PaneId, &(String, usize))> {
        self.numbers.iter().map(|(id, n)| (*id, n))
    }

    pub(super) fn keep_number(&mut self, id: PaneId, number: (String, usize)) {
        self.numbers.insert(id, number);
    }

    /// The name of the shell `id` at `within` its project, told from the others that would read the same by a number it keeps
    /// while it stays there: the lowest that is free. A shell nothing was run in yet (`fresh`) has one for the frame only: most go
    /// somewhere first.
    fn shell_name(&mut self, id: PaneId, root: &Path, within: &str, fresh: bool) -> String {
        let name = if within.is_empty() { "Shell" } else { within };
        let key = format!("{}\n{name}", root.display());
        let n = match self.numbers.get(&id) {
            Some((k, n)) if *k == key => *n,
            _ => {
                let taken: HashSet<usize> = self.numbers.iter().filter(|(p, (k, _))| **p != id && *k == key).map(|(_, (_, n))| *n).chain(self.fresh.iter().filter(|(k, _)| *k == key).map(|(_, n)| *n)).collect();
                let n = (1..).find(|n| !taken.contains(n)).unwrap_or(1);
                if fresh {
                    self.numbers.remove(&id);
                    self.fresh.push((key, n));
                } else {
                    self.numbers.insert(id, (key, n));
                }
                n
            }
        };
        if n == 1 { name.to_string() } else { format!("{name} {n}") }
    }
}

/// A command as a name: of a path in it only the last part, which is what tells it from others ("python3
/// /home/ana/thesis/train.py" is python3 train.py).
pub(super) fn brief(line: &str) -> String {
    let word = |w: &str| {
        let path = w.matches('/').count() > 1 && !w.contains("://") && !w.contains(['\'', '"', '=', '\\', '$', '`', '(', '|', '>', '<', ';']);
        path.then(|| w.trim_end_matches('/').rsplit('/').next().unwrap_or(w).to_string()).filter(|w| !w.is_empty()).unwrap_or_else(|| w.to_string())
    };
    line.split(' ').map(word).collect::<Vec<_>>().join(" ")
}

impl STerm {
    /// Makes `self.idents.by_pane` for this frame.
    pub(super) fn idents(&mut self) {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let shell = std::env::var("SHELL").ok().and_then(|s| Path::new(&s).file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "shell".into());
        for p in self.panes.values_mut() {
            p.read_commands();
        }
        self.note_focus();
        self.read_edits();
        // The names the user gave: a tab's, to its one pane (a split tab says its own over its panes), and the launchers'.
        let mut given: HashMap<PaneId, String> = HashMap::new();
        let mut order = Vec::new();
        for t in &self.tabs {
            let from = order.len();
            t.root.leaves(&mut order);
            given.extend(order[from..].iter().filter_map(|id| Some((*id, self.idents.given_name(t, *id)?))));
        }
        let own = given.clone();
        for id in &order {
            if let Some(name) = self.launched(*id) {
                given.entry(*id).or_insert_with(|| name.to_string());
            }
        }
        let ids = &mut self.idents;
        ids.hues.retain(|id, _| self.panes.contains_key(id));
        ids.numbers.retain(|id, _| self.panes.contains_key(id));
        ids.given.retain(|id, _| self.panes.contains_key(id));
        ids.fresh.clear();
        let mut by_pane = HashMap::new();
        let mut places = Vec::new();
        let usage = self.sidebar.usage.snapshot();
        for &id in &order {
            let Some(p) = self.panes.get(&id) else { continue };
            let live = self.hist.live.get(&id);
            let agent = self.sidebar.agents.iter().find(|a| a.window.is_none() && a.pane == id);
            let run = if agent.is_some() { None } else { p.status.log().latest().cloned() };
            let running = live.map(|l| &l.command[..]).filter(|c| !c.is_empty());
            let idle = agent.is_none() && run.as_ref().map_or(running.is_none(), |c| !c.running());
            // A shell that marks nothing is known by the last program seen in it.
            let ran = match (agent, run.as_ref().and_then(|c| c.text.clone()), running) {
                (Some(_), ..) => None,
                (None, Some(text), _) => Some(brief(&text)),
                (None, None, Some(cmd)) => Some(brief(&command_line(cmd))),
                (None, None, None) => Some(command_line(&p.ran)).filter(|l| !l.is_empty() && *l != shell).map(|l| brief(&l)),
            };
            // An agent that just ended, or did before and nothing ran since.
            let was = ids.by_pane.get(&id);
            let last = p.status.log().last_run().cloned();
            let ended = match (agent, was) {
                (None, Some(w)) => match (w.tool, &w.ended) {
                    (Some(tool), _) => Some(Ended {
                        tool,
                        hue: w.hue.unwrap_or(self.theme.accent),
                        name: w.name.clone(),
                        run: last.as_ref().map(|c| c.n),
                        code: last.as_ref().and_then(|c| c.code),
                        at: crate::history::now(),
                        again: w.resume.as_ref().map(|r| r.1.clone()).or_else(|| last.as_ref().and_then(|c| c.text.clone()).filter(|t| starts(t))),
                        typed: p.typed(),
                        argv: live.map(|l| l.command.clone()).unwrap_or_default(),
                    }),
                    (None, Some(e)) if still_ended(e, last.as_ref().map(|c| c.n), last.as_ref().map_or(running.is_some_and(|c| *c != e.argv), |c| c.running())) => {
                        // (Its exit code can come a moment after it.)
                        let code = e.code.or(last.as_ref().and_then(|c| c.code));
                        Some(Ended { code, ..e.clone() })
                    }
                    _ => None,
                },
                _ => None,
            };
            let known = |a: &crate::usage_ui::AgentPane| live.and_then(|l| crate::history::resume_line(l.agent.as_ref()?, &l.command)).map(|line| (a.pgid, line));
            let resume = agent.and_then(|a| known(a).or_else(|| was.and_then(|w| w.resume.clone()).filter(|r| r.0 == a.pgid)));
            // (One that was put aside with Ctrl+Z hasn't ended: `fg` brings it back, and starting it again would make two.)
            let ended = ended.filter(|e| !e.code.is_some_and(crate::commands::suspended));
            // A pane the History hasn't read yet (it reads every 2 s) is asked once a frame until it has.
            let cwd = live.map_or_else(|| p.cwd(), |l| l.cwd.clone());
            let dir = cwd.clone().or_else(|| home.clone()).unwrap_or_else(|| "/".into());
            let at = self.projects.place(&dir);
            let within = dir.strip_prefix(&at.root).map(|d| d.display().to_string()).unwrap_or_default();
            // An agent is named as `track_agents` named it (screenshot mode's samples have their own titles).
            let name = match agent {
                Some(a) => own.get(&id).cloned().unwrap_or_else(|| a.name.clone()),
                None if ended.is_some() && !own.contains_key(&id) => ended.as_ref().map(|e| e.name.clone()).unwrap_or_default(),
                None => given.remove(&id).unwrap_or_else(|| ids.shell_name(id, &at.root, &within, ran.is_none())),
            };
            let hue = agent.map(|a| crate::theme::agent_hue(&self.theme, a.hue.unwrap_or_else(|| ids.slot(id, []))));
            by_pane.insert(id, Ident {
                name,
                ran,
                run,
                idle,
                root: at.root.clone(),
                project: at.repo.then(|| at.name.clone()),
                branch: at.branch.clone(),
                place: cwd.as_deref().map(|d| tilde(d, home.as_deref())),
                within,
                tool: agent.map(|a| a.tool),
                hue,
                state: agent.and_then(|a| a.state),
                since: agent.and_then(|a| a.since),
                // What it asks, as its card says it: the question on its screen when it shows a menu.
                msg: agent.and_then(|a| match a.menu.as_ref().filter(|m| !m.question.is_empty()) {
                    Some(m) => Some(crate::ctl::shown_question(a.msg.as_deref(), m)),
                    None => a.msg.clone(),
                }),
                cost: agent.and_then(|a| self.sidebar.agent_cost(usage.as_deref(), a)),
                resume,
                ended,
            });
            places.push(at);
        }
        ids.by_pane = by_pane;
        // (The side panel reads its project more often: the roster's count and Review's are the same.)
        if let Some((s, g)) = self.sidebar.snapshot().as_deref().and_then(|s| Some((s, s.git.as_ref()?))) {
            let sum = |of: fn(&Change) -> Option<u32>| g.changes.iter().filter_map(of).sum();
            self.projects.counted(&s.root, g.changes.len(), sum(|c| c.adds), sum(|c| c.dels));
        }
        self.projects.set_open(&places);
    }

    /// Adds up what each agent has changed: the files its log names (the usage snapshot's) among the uncommitted changes of
    /// the project in view (the sidebar's snapshot, which has only that one). An agent of another project keeps the lines
    /// last counted while they still hold; once it has edited again, only how many files is known.
    fn read_edits(&mut self) {
        if let Some(demo) = &self.idents.edits_demo {
            self.idents.edits = demo.clone();
            return;
        }
        if self.idents.edits_read.is_some_and(|t| t.elapsed() < EDITS_EVERY) {
            return;
        }
        self.idents.edits_read = Some(Instant::now());
        let (usage, snap) = (self.sidebar.usage.snapshot(), self.sidebar.snapshot());
        let mut all = HashMap::new();
        for a in &self.sidebar.agents {
            let Some(live) = crate::usage_ui::live_of(usage.as_deref(), &self.sidebar.usage_ui, a).filter(|l| !l.changed.is_empty()) else { continue };
            let at = live.changed_at.iter().copied().max().unwrap_or(0);
            // The project it works in is the one in view. (A worktree can be inside its repository's folder, so where its
            // files are isn't enough.)
            let here = snap.as_deref().and_then(|s| {
                let git = s.git.as_ref()?;
                let cwd = std::fs::read_link(format!("/proc/{}/cwd", a.pgid)).ok();
                let root = cwd.as_deref().and_then(|d| d.ancestors().find(|a| a.join(".git").exists()));
                if root.is_some_and(|r| r != s.root) { None } else { edits_in(&live.changed, &s.root, &git.changes) }
            });
            let kept = self.idents.edits.get(&a.pgid).copied().filter(|e| e.lines.is_some() && e.at == at);
            all.insert(a.pgid, here.map(|e| Edits { at, ..e }).or(kept).unwrap_or(Edits { files: live.changed.len(), lines: None, at }));
        }
        self.idents.edits = all;
    }
}

pub(super) fn tool_name(tool: &str) -> &'static str {
    match tool {
        "claude" => "Claude Code",
        "codex" => "Codex",
        _ => "Antigravity",
    }
}

/// A program's command line as it would be typed: its name without its folder, then its arguments.
pub(crate) fn command_line(cmd: &[String]) -> String {
    let name = cmd.first().map(|c| Path::new(c).file_name().map_or_else(|| c.clone(), |n| n.to_string_lossy().into_owned())).unwrap_or_default();
    let line = std::iter::once(name.as_str()).chain(cmd[1.min(cmd.len())..].iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
    line.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect::<String>().trim_end().to_string()
}

/// `/home/me/code` as `~/code`.
fn tilde(dir: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| dir.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => dir.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_to_start_an_agent_again_starts_one() {
        assert!(["claude", "claude 'fix the login'", "agy --resume x"].into_iter().all(starts));
        assert!(!["fg", "fg %2", "%1", "claude 'a task of …", ""].into_iter().any(starts));
    }

    #[test]
    fn an_agent_goes_by_its_conversation_or_its_tool() {
        assert_eq!(agent_name("claude", "Fix the login redirect"), "Fix the login redirect");
        for title in ["", "claude", "Claude Code", "/etc", "~", "~/code/tesi"] {
            assert_eq!(agent_name("claude", title), "Claude Code", "{title:?}");
        }
    }

    /// A new agent takes the first of the colours no live agent wears, here or in another window, and keeps it; when all
    /// are worn, the one worn least.
    #[test]
    fn a_path_in_a_command_is_named_by_its_end() {
        let b = super::brief;
        assert_eq!(b("python3 /home/ana/thesis/train.py --lr 0.1"), "python3 train.py --lr 0.1");
        assert_eq!((b("/bin/bash /tmp/tick.sh"), b("cd ~/a/b/")), ("bash tick.sh".into(), "cd b".into()));
        for same in ["cargo test", "vim src/model.py", "curl https://a.org/b/c", "ls /", "cd /etc", "grep -r 'a/b/c d' .", "x --out=/a/b/c"] {
            assert_eq!(b(same), same);
        }
    }

    #[test]
    fn a_new_agent_takes_a_free_colour_and_keeps_it() {
        let mut ids = Idents::default();
        assert_eq!(ids.slot(1, [0]), 1, "another window's agent wears the first");
        assert_eq!(ids.slot(2, [0]), 2);
        assert_eq!(ids.slot(1, [1, 2, 3]), 1, "kept, whatever the others wear now");
        assert_eq!(ids.slot(3, [AGENT_HUES]), 3, "the slots go round: that one is colour 0");
        assert_eq!(ids.slot(4, []), 0, "the one left");
        // Ten agents, ten colours; then the one worn least here and elsewhere.
        let mut ids = Idents::default();
        let all: HashSet<usize> = (0..AGENT_HUES as PaneId).map(|p| ids.slot(p, [])).collect();
        assert_eq!(all.len(), AGENT_HUES);
        assert_eq!(ids.slot(99, (0..AGENT_HUES).filter(|&s| s != 6)), 6);
    }

    #[test]
    fn an_agents_changes_are_its_files_among_the_uncommitted_ones() {
        let c = |rel: &str, adds, dels| Change { rel: rel.into(), from: None, kind: crate::sidebar::ChangeKind::Modified, staged: false, unstaged: true, adds, dels, mtime: None };
        let changes = [c("src/a.rs", Some(100), Some(8)), c("src/b.rs", Some(20), None), c("other.rs", Some(7), Some(7)), c("logo.png", None, None)];
        let edited = |f: &[&str]| f.iter().map(|f| f.to_string()).collect::<Vec<_>>();
        let root = Path::new("/p");
        let e = edits_in(&edited(&["/p/src/a.rs", "/p/src/b.rs", "/p/logo.png", "/p/committed.rs", "/q/other.rs"]), root, &changes).unwrap();
        assert_eq!((e.files, e.lines), (3, Some((120, 8))));
        // All it did there is committed: nothing left to show. Another project's agent: nothing known here.
        assert_eq!(edits_in(&edited(&["/p/committed.rs"]), root, &changes).map(|e| (e.files, e.lines)), Some((0, Some((0, 0)))));
        assert_eq!(edits_in(&edited(&["/q/other.rs"]), root, &changes), None);
    }

    /// A shell is called by its place, never by what it runs; the number that tells it from another stays when that one goes.
    #[test]
    fn a_shell_keeps_its_name() {
        let mut ids = Idents::default();
        let p = Path::new("/p");
        assert_eq!([ids.shell_name(7, p, "", false), ids.shell_name(3, p, "", false), ids.shell_name(5, p, "src", false)], ["Shell", "Shell 2", "src"]);
        assert_eq!(ids.shell_name(4, Path::new("/q"), "", false), "Shell", "another project's");
        ids.numbers.remove(&7);
        assert_eq!(ids.shell_name(3, p, "", false), "Shell 2");
        assert_eq!([ids.shell_name(9, p, "", true), ids.shell_name(10, p, "", true)], ["Shell", "Shell 3"], "the free numbers, each its own");
        ids.fresh.clear();
        assert_eq!(ids.shell_name(8, p, "", false), "Shell", "a new one that did nothing yet holds no number");
        assert_eq!([ids.shell_name(3, p, "src", false), ids.shell_name(3, p, "", false)], ["src 2", "Shell 2"]);
    }

    #[test]
    fn a_program_is_named_by_its_command_line() {
        let l = |a: &[&str]| command_line(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!((l(&["/usr/bin/cargo", "test", "--release"]), l(&["vim"]), l(&[])), ("cargo test --release".into(), "vim".into(), String::new()));
    }

    #[test]
    fn a_pane_reads_as_who_and_where() {
        let id = Ident { name: "Fix the login redirect".into(), project: Some("s-term".into()), branch: Some("fix-meter".into()), ..Default::default() };
        assert_eq!(id.where_().as_deref(), Some("s-term ⎇ fix-meter"));
        let shell = Ident { name: "bash".into(), place: Some("~/notes".into()), ..Default::default() };
        assert_eq!(shell.where_().as_deref(), Some("~/notes"));
        assert_eq!(tilde(Path::new("/h/me/code"), Some(Path::new("/h/me"))), "~/code");
        assert_eq!(tilde(Path::new("/h/me"), Some(Path::new("/h/me"))), "~");
        assert_eq!(tilde(Path::new("/srv"), Some(Path::new("/h/me"))), "/srv");
    }

    #[test]
    fn a_pane_stays_its_agents_until_something_else_runs_there() {
        let e = Ended { tool: "claude", hue: Color32::WHITE, name: "Fix the login".into(), run: Some(4), code: Some(1), at: 0, typed: 0, again: None, argv: vec![] };
        assert!(still_ended(&e, Some(4), false));
        assert!(!still_ended(&e, Some(5), false), "another command ran");
        assert!(!still_ended(&e, Some(4), true), "something runs");
        assert!(still_ended(&Ended { run: None, ..e }, None, false), "a shell that marks nothing");
    }
}
