//! Who is in each pane, as the roster and the pane headers name it: a name, the project and branch it works in,
//! an agent's colour (kept while its pane lives) and what it is doing. `STerm::idents` makes it once a frame from
//! what other parts already read (titles, `track_agents`, the History's reads of /proc every 2 s), and reads a
//! repository's HEAD at most every 2 s, so drawing reads nothing itself.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::Color32;

use super::STerm;
use crate::pane::PaneId;
use crate::status::State;

/// How long a repository's branch is trusted before HEAD is read again.
const BRANCH_FOR: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Ident {
    /// What the pane is called: an agent's conversation (its title), else the command that runs, else the last one that
    /// did, else the shell.
    pub name: String,
    /// The command a shell's name is of, when the shell marks its commands: how long it runs, or how it ended.
    pub run: Option<crate::commands::Command>,
    /// A shell that waits at its prompt.
    pub idle: bool,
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
}

impl Idents {
    /// The pane's colour (one of `agent_hue`'s four), given once and kept while the pane lives: the first no
    /// live agent wears, in this window or in `others` (other windows' agents' slots), else the one worn least.
    pub(super) fn slot(&mut self, id: PaneId, others: impl IntoIterator<Item = usize>) -> usize {
        if let Some(&s) = self.hues.get(&id) {
            return s;
        }
        let mut worn = [0usize; 4];
        for s in self.hues.values().copied().chain(others) {
            worn[s % 4] += 1;
        }
        let s = (0..4).min_by_key(|&c| (worn[c], c)).unwrap_or(0);
        self.hues.insert(id, s);
        s
    }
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
            let name = match (agent, run.as_ref().and_then(|c| c.text.clone()), running) {
                (Some(a), ..) => a.name.clone(),
                (None, Some(text), _) => text,
                (None, None, Some(cmd)) => command_line(cmd),
                (None, None, None) => shell.clone(),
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
                idle,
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

    /// A new agent takes the first of the four colours no live agent wears, here or in another window, and keeps
    /// it; when all four are worn, the one worn least.
    #[test]
    fn a_new_agent_takes_a_free_colour_and_keeps_it() {
        let mut ids = Idents::default();
        assert_eq!(ids.slot(1, [0]), 1, "another window's agent wears the first");
        assert_eq!(ids.slot(2, [0]), 2);
        assert_eq!(ids.slot(1, [1, 2, 3]), 1, "kept, whatever the others wear now");
        assert_eq!(ids.slot(3, [4]), 3, "slot 4 is colour 0");
        assert_eq!(ids.slot(4, []), 0, "the one left");
        // Here 0, 1, 2, 3 once each; elsewhere 0 twice, 1 and 2 once, 3 twice: 1 is worn least (then 2).
        assert_eq!(ids.slot(5, [0, 0, 1, 2, 3, 3]), 1);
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
