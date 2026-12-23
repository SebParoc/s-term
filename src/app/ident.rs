//! Who is in each pane, as the roster and the pane headers name it: a name, the project and branch it works in,
//! an agent's colour (kept while its pane lives), what it is doing and what it has changed (`Edits`). `STerm::idents`
//! makes it once a frame from what other parts already read (titles, `track_agents`, the History's reads of /proc
//! every 2 s, the last program `Pane::poll_activity` saw), and reads a repository's HEAD at most every 2 s, so drawing
//! reads nothing itself.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::Color32;

use super::STerm;
use crate::pane::PaneId;
use crate::sidebar::Change;
use crate::status::State;
use crate::theme::AGENT_HUES;

/// How long a repository's branch is trusted before HEAD is read again.
const BRANCH_FOR: Duration = Duration::from_secs(2);
/// How often what the agents changed is added up again.
const EDITS_EVERY: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Ident {
    /// What the pane is called: an agent's conversation (its title), else the command that runs, else the last one that
    /// did, else the shell.
    pub name: String,
    /// The command a shell's name is of, when the shell marks its commands: how long it runs, or how it ended.
    pub run: Option<crate::commands::Command>,
    /// A shell that waits at its prompt, named by what it ran last.
    pub was: bool,
    /// A shell nothing was seen to run in: its name is the shell's own.
    pub bare: bool,
    /// The repository's folder name, or the folder's own outside one.
    pub project: Option<String>,
    pub branch: Option<String>,
    /// The folder, with ~ for home ("~/code").
    pub place: Option<String>,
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

/// A repository's name and the branch checked out.
type Repo = (String, Option<String>);

/// An agent's name: the conversation's title (the agents name their terminal after it), else the tool's name.
pub(super) fn agent_name(tool: &str, title: &str) -> String {
    let t = super::chrome::tab_title(title).trim();
    if t.is_empty() || t.eq_ignore_ascii_case(tool) || t == "Claude Code" { tool_name(tool).to_string() } else { t.to_string() }
}

/// The identities, and what makes them: agents' colours and the repositories' branches.
#[derive(Default)]
pub(super) struct Idents {
    pub by_pane: HashMap<PaneId, Ident>,
    hues: HashMap<PaneId, usize>,
    /// Each folder's repository (its name and branch) and when it was read.
    repos: HashMap<PathBuf, (Option<Repo>, Instant)>,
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
}

/// A command as a name: of a path in it only the last part, which is what tells it from others ("python3
/// /home/ana/thesis/train.py" is python3 train.py).
pub(super) fn brief(line: &str) -> String {
    let word = |w: &str| {
        let path = (w.matches('/').count() > 1 || w.starts_with('/')) && !w.contains("://") && !w.contains(['\'', '"', '=', '\\', '$', '`', '(', '|', '>', '<', ';']);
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
        let ids = &mut self.idents;
        ids.hues.retain(|id, _| self.panes.contains_key(id));
        ids.repos.retain(|_, (_, at)| at.elapsed() < BRANCH_FOR * 30);
        let mut by_pane = HashMap::new();
        let usage = self.sidebar.usage.snapshot();
        for (&id, p) in &self.panes {
            let live = self.hist.live.get(&id);
            let agent = self.sidebar.agents.iter().find(|a| a.window.is_none() && a.pane == id);
            let tool = agent.map(|a| a.tool);
            // An agent is named as `track_agents` named it (screenshot mode's samples have their own titles).
            let run = if agent.is_some() { None } else { p.status.log().latest().cloned() };
            let running = live.map(|l| &l.command[..]).filter(|c| !c.is_empty());
            let idle = agent.is_none() && run.as_ref().map_or(running.is_none(), |c| !c.running());
            // A shell that marks nothing is named by the last program seen in it.
            let ran = Some(command_line(&p.ran)).filter(|l| !l.is_empty() && *l != shell);
            let (name, was, bare) = match (agent, run.as_ref().and_then(|c| c.text.clone()), running) {
                (Some(a), ..) => (a.name.clone(), false, false),
                (None, Some(text), _) => (brief(&text), idle, false),
                (None, None, Some(cmd)) => (brief(&command_line(cmd)), false, false),
                (None, None, None) => ran.map_or_else(|| (shell.clone(), false, true), |l| (brief(&l), idle, false)),
            };
            // A pane the History hasn't read yet (it reads every 2 s) is asked once a frame until it has.
            let cwd = live.map_or_else(|| p.cwd(), |l| l.cwd.clone());
            let repo = cwd.as_ref().and_then(|d| {
                let (found, at) = ids.repos.entry(d.clone()).or_insert_with(|| (repo_of(d), Instant::now()));
                if at.elapsed() > BRANCH_FOR {
                    (*found, *at) = (repo_of(d), Instant::now());
                }
                found.clone()
            });
            let hue = agent.map(|a| crate::theme::agent_hue(&self.theme, a.hue.unwrap_or_else(|| ids.slot(id, []))));
            let folder = cwd.as_ref().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned());
            by_pane.insert(id, Ident {
                name,
                run,
                was,
                bare,
                project: repo.as_ref().map(|r| r.0.clone()).or(folder),
                branch: repo.and_then(|r| r.1),
                place: cwd.as_deref().map(|d| tilde(d, home.as_deref())),
                tool,
                hue,
                state: agent.and_then(|a| a.state),
                since: agent.and_then(|a| a.since),
                // What it asks, as its card says it: the question on its screen when it shows a menu.
                msg: agent.and_then(|a| match a.menu.as_ref().filter(|m| !m.question.is_empty()) {
                    Some(m) => Some(crate::ctl::shown_question(a.msg.as_deref(), m)),
                    None => a.msg.clone(),
                }),
                cost: agent.and_then(|a| self.sidebar.agent_cost(usage.as_deref(), a)),
            });
        }
        ids.by_pane = by_pane;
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
pub(super) fn command_line(cmd: &[String]) -> String {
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

/// The repository `dir` is in: its folder's name, and the branch checked out (a short hash when detached). A
/// worktree's `.git` is a file naming its own git folder (`<repo>/.git/worktrees/<name>`), whose HEAD is the
/// worktree's; it is named after the repository it belongs to.
fn repo_of(dir: &Path) -> Option<(String, Option<String>)> {
    let root = dir.ancestors().find(|a| a.join(".git").exists())?;
    let dot = root.join(".git");
    let git = if dot.is_file() {
        let s = std::fs::read_to_string(&dot).ok()?;
        let to = PathBuf::from(s.strip_prefix("gitdir:")?.trim());
        if to.is_absolute() { to } else { root.join(to) }
    } else {
        dot
    };
    let main = git.parent().filter(|w| w.file_name().is_some_and(|n| n == "worktrees")).and_then(Path::parent).and_then(Path::parent);
    let head = std::fs::read_to_string(git.join("HEAD")).ok();
    let branch = head.as_deref().map(str::trim).and_then(|h| match h.strip_prefix("ref: refs/heads/") {
        Some(b) => Some(b.to_string()),
        None => (h.len() >= 7 && h.bytes().all(|b| b.is_ascii_hexdigit())).then(|| h[..7].to_string()),
    });
    let name = main.unwrap_or(root).file_name()?.to_string_lossy().into_owned();
    Some((name, branch))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new agent takes the first of the colours no live agent wears, here or in another window, and keeps it; when all
    /// are worn, the one worn least.
    #[test]
    fn a_path_in_a_command_is_named_by_its_end() {
        let b = super::brief;
        assert_eq!(b("python3 /home/ana/thesis/train.py --lr 0.1"), "python3 train.py --lr 0.1");
        assert_eq!((b("/bin/bash /tmp/tick.sh"), b("cd ~/a/b/")), ("bash tick.sh".into(), "cd b".into()));
        for same in ["cargo test", "vim src/model.py", "curl https://a.org/b/c", "ls /", "grep -r 'a/b/c d' .", "x --out=/a/b/c"] {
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

    #[test]
    fn a_folder_names_its_repository_and_branch() {
        let base = std::env::temp_dir().join(format!("s-term-ident-{}", std::process::id()));
        let repo = base.join("app");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src/deep")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/fix-meter\n").unwrap();
        assert_eq!(repo_of(&repo.join("src/deep")), Some(("app".into(), Some("fix-meter".into()))));
        // Detached.
        std::fs::write(repo.join(".git/HEAD"), "3f9a46b0c1d2e3f4a5b6c7d8e9f00112233445566\n").unwrap();
        assert_eq!(repo_of(&repo), Some(("app".into(), Some("3f9a46b".into()))));
        // A worktree: `.git` is a file naming its git folder, relative or not.
        let wt = base.join("wt-x");
        std::fs::create_dir_all(repo.join(".git/worktrees/wt-x")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(repo.join(".git/worktrees/wt-x/HEAD"), "ref: refs/heads/night-x\n").unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", repo.join(".git/worktrees/wt-x").display())).unwrap();
        assert_eq!(repo_of(&wt), Some(("app".into(), Some("night-x".into()))));
        std::fs::write(wt.join(".git"), "gitdir: ../app/.git/worktrees/wt-x\n").unwrap();
        assert_eq!(repo_of(&wt), Some(("app".into(), Some("night-x".into()))));
        // Outside any repository.
        let plain = base.join("notes");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(repo_of(&plain), None);
        let _ = std::fs::remove_dir_all(&base);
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
}
