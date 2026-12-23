//! A repository's branches and worktrees (the folders `git worktree` makes, so that two agents can work on two
//! branches at once): what there is, what of it is finished, and making, merging and removing them. A thread of its own
//! looks while the Branches view shows. Removing keeps to one rule: what exists nowhere else isn't deleted without the
//! user saying so, uncommitted work goes to a stash first, and what can be undone says how.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::files::Done;
use crate::git::{self, act, git, git_dir, line};

// ----------------------------------------------------------------------------------------- what there is

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub path: PathBuf,
    /// The repository's own folder, which can't be removed.
    pub main: bool,
    pub head: String,
    /// None: no branch (a detached HEAD).
    pub branch: Option<String>,
    /// Why it is locked, perhaps nothing.
    pub locked: Option<String>,
    /// Locked by a Claude Code session that ended without unlocking it, which holds nothing back.
    pub left_locked: bool,
    /// Its folder was deleted; only git's record of it is left.
    pub gone: bool,
    /// Files with changes that aren't committed, and files git doesn't know.
    pub changed: u32,
    pub untracked: u32,
    /// Couldn't be read, so nothing is known of its changes.
    pub unread: bool,
    /// Something git is in the middle of there: a merge, a rebase…
    pub midway: Option<&'static str>,
    /// Programs running in it: process id and name.
    pub busy: Vec<(u32, String)>,
    /// Detached: commits there that no branch, remote or tag has.
    pub adrift: u32,
    /// When it was last committed to, switched or staged in.
    pub last: i64,
    pub weight: Option<Weight>,
}

/// What a worktree takes on disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Weight {
    pub bytes: u64,
    /// Of it, builds and caches that git ignores and a program makes again.
    pub caches: u64,
    /// Other files git ignores, which would be gone for good: path and size, the largest first.
    pub ignored: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Default)]
pub struct Branch {
    pub name: String,
    pub sha: String,
    pub subject: String,
    pub when: i64,
    pub upstream: Option<String>,
    /// Its branch on the remote was deleted, as happens once a pull request is merged.
    pub upstream_gone: bool,
    /// Commits it has and the main branch doesn't, and the other way round. None until they are counted.
    pub apart: Option<(u32, u32)>,
    /// Everything it changed is in the main branch, whether merged, rebased or squashed.
    pub landed: bool,
    /// Commits that are on no other branch, remote or tag.
    pub alone: u32,
    /// The worktree it is checked out in.
    pub tree: Option<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct Repo {
    /// The worktree that was asked about.
    pub root: PathBuf,
    /// The branch the others are measured against: `main`, or whatever the remote calls its first.
    pub base: Option<String>,
    /// The repository's own folder first.
    pub trees: Vec<Tree>,
    /// The latest first.
    pub branches: Vec<Branch>,
    /// Branches only on a remote: the full name and the name it would get here.
    pub remote: Vec<(String, String)>,
    /// Counting isn't finished.
    pub partial: bool,
}

/// Why a worktree isn't simply thrown away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hold {
    /// It can't be.
    Never(String),
    /// It can, if the user says so.
    Look(String),
}

pub fn plural(n: u32, what: &str) -> String {
    let s = match n {
        1 => "",
        _ if what.ends_with("ch") => "es",
        _ => "s",
    };
    format!("{n} {what}{s}")
}

impl Tree {
    pub fn name(&self) -> String {
        self.path.file_name().map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned())
    }

    /// "2 changed files, 1 new file", or nothing.
    pub fn uncommitted(&self) -> String {
        let mut v = vec![];
        if self.changed > 0 {
            v.push(plural(self.changed, "changed file"));
        }
        if self.untracked > 0 {
            v.push(plural(self.untracked, "new file"));
        }
        v.join(", ")
    }

    /// What speaks against removing its folder (its branch stays).
    pub fn holds(&self, now: i64) -> Vec<Hold> {
        let mut v = vec![];
        if self.main {
            v.push(Hold::Never("the repository's own folder".into()));
        }
        if let Some(why) = &self.locked {
            v.push(Hold::Never(if why.is_empty() { "locked".into() } else { format!("locked: {why}") }));
        }
        if let Some(what) = self.midway {
            v.push(Hold::Never(format!("in the middle of a {what}")));
        }
        if !self.busy.is_empty() {
            v.push(Hold::Never(format!("{} running there", names(&self.busy))));
        }
        if self.unread && !self.gone {
            v.push(Hold::Never("git can't read it".into()));
        }
        if self.adrift > 0 {
            v.push(Hold::Never(format!("{} on no branch", plural(self.adrift, "commit"))));
        }
        if self.changed + self.untracked > 0 {
            v.push(Hold::Look(format!("{} not committed", self.uncommitted())));
        }
        match &self.weight {
            Some(w) if !w.ignored.is_empty() => v.push(Hold::Look(format!("holds {}, which git ignores", list(&w.ignored)))),
            _ => {}
        }
        if !self.gone && now - self.last < 24 * 3600 {
            v.push(Hold::Look("used today".into()));
        }
        v
    }

    /// As far as is known by now, nothing in its folder would be missed. Its branch may still have work to finish
    /// (`Repo::finished`).
    pub fn idle(&self, now: i64) -> bool {
        (self.gone || self.weight.is_some()) && self.holds(now).is_empty()
    }

    pub fn removable(&self) -> bool {
        !self.holds(0).iter().any(|h| matches!(h, Hold::Never(_)))
    }
}

/// "node and 2 more".
fn names(busy: &[(u32, String)]) -> String {
    let mut all: Vec<&str> = busy.iter().map(|b| b.1.as_str()).collect();
    all.sort_unstable();
    all.dedup();
    match all.len() {
        0 => String::new(),
        1 | 2 => all.join(" and "),
        n => format!("{} and {} more", all[0], n - 1),
    }
}

/// "out (31 GB), .env (120 B) and 3 more".
pub fn list(items: &[(String, u64)]) -> String {
    let s = items.iter().take(2).map(|(p, b)| format!("{} ({})", p.trim_end_matches('/'), crate::files::size(*b))).collect::<Vec<_>>().join(", ");
    if items.len() > 2 { format!("{s} and {} more", items.len() - 2) } else { s }
}

impl Branch {
    /// How it stands to `base`, in a few words.
    pub fn standing(&self, base: &str) -> String {
        match self.apart {
            _ if self.name == base => String::new(),
            None => "…".into(),
            Some((0, 0)) => format!("same as {base}"),
            Some((0, _)) => format!("in {base}"),
            Some(_) if self.landed => format!("its changes are in {base}"),
            Some((n, _)) => format!("{} not in {base}", plural(n, "commit")),
        }
    }

    /// Deleting it loses nothing.
    pub fn done(&self) -> bool {
        self.landed || self.apart.is_some_and(|(a, _)| a == 0)
    }
}

impl Repo {
    pub fn main_path(&self) -> &Path {
        self.trees.first().map_or(&self.root, |t| &t.path)
    }

    pub fn tree(&self, path: &Path) -> Option<&Tree> {
        self.trees.iter().find(|t| t.path == path)
    }

    pub fn branch(&self, name: &str) -> Option<&Branch> {
        self.branches.iter().find(|b| b.name == name)
    }

    /// The worktrees besides the repository's own folder.
    pub fn linked(&self) -> impl Iterator<Item = &Tree> {
        self.trees.iter().filter(|t| !t.main)
    }

    /// Finished with: nothing in its folder would be missed, and its branch's work is in the main one.
    pub fn finished(&self, t: &Tree, now: i64) -> bool {
        t.idle(now) && t.branch.as_ref().is_none_or(|b| self.branch(b).is_some_and(Branch::done))
    }

    /// Branches whose work is in the main branch and that no worktree has out.
    pub fn done_branches(&self) -> impl Iterator<Item = &Branch> {
        self.branches.iter().filter(|b| b.tree.is_none() && Some(&b.name) != self.base.as_ref() && b.done())
    }
}

// ------------------------------------------------------------------------------------------- looking

fn parse_trees(out: &str) -> Vec<Tree> {
    let mut v: Vec<Tree> = vec![];
    for l in out.lines() {
        let (key, rest) = l.split_once(' ').unwrap_or((l, ""));
        if key == "worktree" {
            v.push(Tree { path: rest.into(), main: v.is_empty(), ..Default::default() });
            continue;
        }
        let Some(t) = v.last_mut() else { continue };
        match key {
            "HEAD" => t.head = rest.into(),
            "branch" => t.branch = Some(rest.strip_prefix("refs/heads/").unwrap_or(rest).into()),
            "locked" if claude_lock(rest).is_some_and(|pid| !Path::new(&format!("/proc/{pid}")).exists()) => t.left_locked = true,
            "locked" => t.locked = Some(rest.into()),
            "prunable" => t.gone = true,
            _ => {}
        }
    }
    v
}

/// The process that locked a worktree, when it was Claude Code: `claude session fix-login (pid 4711 start …)`.
fn claude_lock(why: &str) -> Option<u32> {
    let rest = why.strip_prefix("claude ")?;
    let rest = rest.strip_prefix("agent ").or_else(|| rest.strip_prefix("session "))?;
    let n = rest.rsplit_once(" (pid ")?.1.strip_suffix(')')?;
    n.split(' ').next()?.parse().ok()
}

fn list_trees(dir: &Path) -> Option<Vec<Tree>> {
    let v = parse_trees(&String::from_utf8_lossy(&git(dir, &["worktree", "list", "--porcelain"])?));
    (!v.is_empty()).then_some(v)
}

/// What git is in the middle of in a worktree.
fn midway(dir: &Path) -> Option<&'static str> {
    let g = git_dir(dir)?;
    [("rebase-merge", "rebase"), ("rebase-apply", "rebase"), ("MERGE_HEAD", "merge"), ("CHERRY_PICK_HEAD", "cherry-pick"), ("REVERT_HEAD", "revert"), ("BISECT_LOG", "bisect")]
        .into_iter()
        .find(|(f, _)| g.join(f).exists())
        .map(|(_, what)| what)
}

/// The user's programs by the folder they are in. (The kernel shows only the user's own.)
fn programs() -> Vec<(u32, PathBuf)> {
    let pids = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
    pids.filter_map(|p| Some((p, std::fs::read_link(format!("/proc/{p}/cwd")).ok()?))).collect()
}

fn program_name(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).map_or_else(|_| "a program".into(), |s| s.trim().to_string())
}

fn parent_of(pid: u32) -> Option<u32> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    s.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// Whether `pid` is one of `roots` or was started, however far down, by one.
fn started_by(pid: u32, roots: &[u32]) -> bool {
    let mut p = pid;
    for _ in 0..64 {
        if roots.contains(&p) {
            return true;
        }
        match parent_of(p) {
            Some(up) if up > 1 => p = up,
            _ => return false,
        }
    }
    false
}

/// The programs in each of `trees`: one inside another (Claude Code keeps its own under `.claude/worktrees`) has its own.
fn find_busy(trees: &mut [Tree]) {
    let paths: Vec<PathBuf> = trees.iter().map(|t| t.path.clone()).collect();
    for (pid, cwd) in programs() {
        let at = paths.iter().enumerate().filter(|(_, p)| cwd.starts_with(p)).max_by_key(|(_, p)| p.as_os_str().len()).map(|(i, _)| i);
        if let Some(i) = at {
            trees[i].busy.push((pid, program_name(pid)));
        }
    }
}

/// The state of one worktree's folder: its changes, and what git is doing there.
fn look(t: &mut Tree) {
    if t.gone || !t.path.is_dir() {
        t.gone = true;
        return;
    }
    match git(&t.path, &["status", "--porcelain=v1", "-z", "--untracked-files=all"]) {
        Some(raw) => {
            let mut items = git::nul_split(&raw).into_iter();
            while let Some(s) = items.next() {
                if s.starts_with("??") {
                    t.untracked += 1;
                } else {
                    t.changed += 1;
                }
                if s.starts_with(['R', 'C']) {
                    items.next(); // (the old path)
                }
            }
        }
        None => t.unread = true,
    }
    t.midway = midway(&t.path);
    if let Some(g) = git_dir(&t.path) {
        let at = |f: &str| std::fs::metadata(g.join(f)).map_or(0, |m| m.mtime());
        t.last = at("index").max(at("logs/HEAD"));
    }
}

/// The branch the others are measured against: what the remote calls its first, else the usual names.
fn find_base(dir: &Path, has: impl Fn(&str) -> bool) -> Option<String> {
    let remote = line(dir, &["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"]).and_then(|r| r.split_once('/').map(|(_, b)| b.to_string()));
    remote.into_iter().chain(["main", "master", "trunk", "develop"].map(String::from)).find(|b| has(b))
}

/// How many commits a branch is ahead and behind, and whether its work is in the base all the same.
type Standing = ((u32, u32), bool);

/// What is known of commits, which doesn't change: kept between looks, since counting takes a git call each.
#[derive(Default)]
pub struct Known {
    /// By the commits of the branch and of those it is measured against.
    facts: HashMap<(String, Vec<String>), Standing>,
    /// For one state of all refs: how many commits only that branch has.
    alone: HashMap<(String, String), u32>,
    refs: Vec<u8>,
    weights: HashMap<PathBuf, (Instant, Weight)>,
}

/// Whether merging `sha` into `base` would change nothing: all it did is there, perhaps as one squashed commit. Git
/// writes the merged files to a folder of objects that is thrown away, and runs no merge program of the repository's.
fn adds_nothing(dir: &Path, base: &str, sha: &str) -> bool {
    let Some(common) = line(dir, &["rev-parse", "--git-common-dir"]) else { return false };
    let Some(want) = line(dir, &["rev-parse", &format!("{base}^{{tree}}")]) else { return false };
    let tmp = std::env::temp_dir().join(format!("s-term-objects-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    if std::fs::create_dir_all(&tmp).is_err() {
        return false;
    }
    let env = [("GIT_OBJECT_DIRECTORY", tmp.as_os_str().to_os_string()), ("GIT_ALTERNATE_OBJECT_DIRECTORIES", dir.join(common).join("objects").into_os_string())];
    let out = git::git_env(dir, &env, &["merge-tree", "--write-tree", base, sha]);
    let _ = std::fs::remove_dir_all(&tmp);
    out.is_some_and(|o| String::from_utf8_lossy(&o).lines().next() == Some(want.as_str()))
}

fn count(dir: &Path, args: &[&str]) -> Option<(u32, u32)> {
    let l = line(dir, args)?;
    let mut n = l.split_whitespace().map(|n| n.parse().ok());
    Some((n.next()??, n.next().flatten().unwrap_or(0)))
}

/// What the branch out in a folder has that the main one hasn't: where they part, and how many commits came since.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Own {
    /// What it is measured against: the main branch here or the remote's, whichever has more of it; on the main branch itself
    /// the remote's.
    pub base: String,
    /// The commit they part at.
    pub from: String,
    pub commits: u32,
}

/// `Own`, asked again only when a branch moved or another one is out.
#[derive(Default)]
pub struct OwnWork {
    seen: Option<(PathBuf, Vec<u8>, Vec<u8>)>,
    own: Option<Own>,
}

impl OwnWork {
    /// None when there is nothing of its own, or nothing to measure it against.
    pub fn look(&mut self, root: &Path) -> Option<Own> {
        let head = git(root, &["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"])?;
        let refs = git(root, &["for-each-ref", "--format=%(refname)%00%(objectname)%00%(upstream)", "refs/heads", "refs/remotes"])?;
        if self.seen.as_ref().is_none_or(|s| s.0 != root || s.1 != head || s.2 != refs) {
            self.own = own_work(root, String::from_utf8_lossy(&head).lines().nth(1).unwrap_or(""), &String::from_utf8_lossy(&refs));
            self.seen = Some((root.to_path_buf(), head, refs));
        }
        self.own.clone()
    }
}

/// `here`: the branch that is out, by its whole name; `refs`: a line for each, with its commit and the one it follows.
fn own_work(root: &Path, here: &str, refs: &str) -> Option<Own> {
    let rows: Vec<Vec<&str>> = refs.lines().map(|l| l.split('\0').collect()).collect();
    let base = find_base(root, |b| rows.iter().any(|r| r[0].strip_prefix("refs/heads/") == Some(b)))?;
    let local = format!("refs/heads/{base}");
    let up = rows.iter().find(|r| r[0] == local).and_then(|r| r.get(2)).filter(|u| !u.is_empty()).map(|u| u.to_string());
    // (The main branch here may be behind the remote's, which the work began from.)
    let against = Some(local).filter(|l| l != here).into_iter().chain(up);
    let (commits, base) = against.filter_map(|r| Some((count(root, &["rev-list", "--count", &format!("{r}..HEAD")])?.0, r))).min_by_key(|x| x.0).filter(|x| x.0 > 0)?;
    let from = line(root, &["merge-base", &base, "HEAD"])?;
    let base = base.strip_prefix("refs/heads/").or(base.strip_prefix("refs/remotes/")).unwrap_or(&base).to_string();
    Some(Own { base, from, commits })
}

/// Looks at the repository `root` is in. Counting stops at `until` (the snapshot then says it is partial); what was
/// counted is in `known`, so the next look goes on from there.
pub fn scan(root: &Path, known: &mut Known, until: Instant) -> Option<Repo> {
    let mut trees = list_trees(root)?;
    // A few at a time: each takes a git call or two.
    for some in trees.chunks_mut(6) {
        std::thread::scope(|s| some.iter_mut().for_each(|t| drop(s.spawn(|| look(t)))));
    }
    find_busy(&mut trees);

    let fmt = "--format=%(refname)%00%(objectname)%00%(committerdate:unix)%00%(upstream:short)%00%(upstream:track)%00%(symref)%00%(contents:subject)";
    let raw = git(root, &["for-each-ref", "--sort=-committerdate", fmt, "refs/heads", "refs/remotes", "refs/tags"])?;
    let mut partial = false;
    let (mut branches, mut remote, mut shas) = (vec![], vec![], HashMap::new());
    for l in String::from_utf8_lossy(&raw).lines() {
        let f: Vec<&str> = l.splitn(7, '\0').collect();
        let [name, sha, when, upstream, track, symref, subject] = f[..] else { continue };
        if let Some(n) = name.strip_prefix("refs/remotes/").filter(|_| symref.is_empty()) {
            shas.insert(n.to_string(), sha.to_string());
            if let Some((_, short)) = n.split_once('/') {
                remote.push((n.to_string(), short.to_string()));
            }
        }
        if let Some(n) = name.strip_prefix("refs/heads/") {
            shas.insert(n.to_string(), sha.to_string());
            let tree = trees.iter().find(|t| t.branch.as_deref() == Some(n)).map(|t| t.path.clone());
            branches.push(Branch { name: n.into(), sha: sha.into(), subject: subject.into(), when: when.parse().unwrap_or(0), upstream: (!upstream.is_empty()).then(|| upstream.to_string()), upstream_gone: track == "[gone]", tree, ..Default::default() });
        }
    }
    remote.retain(|(_, short)| !branches.iter().any(|b: &Branch| b.name == *short));
    let base = find_base(root, |b| branches.iter().any(|x| x.name == b));
    if known.refs != raw {
        (known.refs, known.alone) = (raw, HashMap::new());
    }
    // The main branch here may be behind the remote's, where a pull request was merged.
    let bases: Vec<String> = base.iter().flat_map(|b| [shas.get(b.as_str()), branches.iter().find(|x| x.name == *b).and_then(|x| x.upstream.as_ref()).and_then(|u| shas.get(u.as_str()))]).flatten().cloned().collect();
    // Those in a worktree first: they are what is looked at.
    let mut order: Vec<usize> = (0..branches.len()).collect();
    order.sort_by_key(|&i| branches[i].tree.is_none());
    for i in order {
        let b = &mut branches[i];
        let Some(first) = bases.first() else { break };
        let key = (b.sha.clone(), bases.clone());
        if !known.facts.contains_key(&key) {
            if Instant::now() >= until {
                partial = true;
                continue;
            }
            let Some((behind, ahead)) = count(root, &["rev-list", "--left-right", "--count", &format!("{first}...{}", b.sha)]) else { continue };
            let landed = ahead == 0 || bases[1..].iter().any(|u| count(root, &["rev-list", "--count", &format!("{u}..{}", b.sha)]).is_some_and(|n| n.0 == 0)) || bases.iter().any(|base| adds_nothing(root, base, &b.sha));
            known.facts.insert(key.clone(), ((ahead, behind), landed));
        }
        let (apart, landed) = known.facts[&key];
        (b.apart, b.landed) = (Some(apart), landed);
        let key = (b.name.clone(), b.sha.clone());
        b.alone = match known.alone.get(&key) {
            Some(n) => *n,
            None => {
                let n = if apart.0 == 0 { 0 } else { alone(root, &b.sha, Some(&b.name)) };
                known.alone.insert(key, n);
                n
            }
        };
    }
    for t in trees.iter_mut().filter(|t| t.branch.is_none() && !t.gone && !t.head.is_empty()) {
        t.adrift = *known.alone.entry((String::new(), t.head.clone())).or_insert_with(|| alone(root, &t.head, None));
    }
    for t in &mut trees {
        t.weight = known.weights.get(&t.path).map(|w| w.1.clone());
    }
    Some(Repo { root: root.to_path_buf(), base, trees, branches, remote, partial })
}

/// How many commits of `sha` no branch (but `except`), remote or tag has. All of them when git doesn't say.
fn alone(dir: &Path, sha: &str, except: Option<&str>) -> u32 {
    let ex = except.map(|e| format!("--exclude={}", glob_escape(e)));
    let mut args = vec!["rev-list", "--count", sha, "--not"];
    args.extend(ex.as_deref());
    args.extend(["--branches", "--remotes", "--tags"]);
    count(dir, &args).map_or(u32::MAX, |n| n.0)
}

fn glob_escape(s: &str) -> String {
    s.chars().flat_map(|c| ['*', '?', '[', '\\'].contains(&c).then_some('\\').into_iter().chain([c])).collect()
}

// ------------------------------------------------------------------------------------------- weighing

/// Folders and files that a build, a package manager or a tool makes again.
const CACHES: &[&str] = &[
    "target", "node_modules", "bower_components", "build", "dist", "__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache", ".tox", ".nox", ".venv", "venv", ".next", ".nuxt", ".svelte-kit", ".turbo", ".parcel-cache", ".cache",
    ".gradle", ".dart_tool", "Pods", "DerivedData", "coverage", ".coverage", ".nyc_output", ".eslintcache", ".DS_Store", ".zig-cache", "zig-out", "zig-cache", "_build", "deps", "elm-stuff", "cmake-build-debug", "cmake-build-release", ".vite", ".angular",
    "tsconfig.tsbuildinfo", "next-env.d.ts", ".ipynb_checkpoints", ".terraform",
];

fn is_cache(p: &Path) -> bool {
    let name = p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    CACHES.contains(&name.as_ref()) || [".pyc", ".o", ".log", ".tsbuildinfo", ".egg-info"].iter().any(|e| name.ends_with(e)) || p.join("CACHEDIR.TAG").is_file()
}

/// Whether what is at `a` is also at `b`, byte for byte: settings copied from the repository's own folder.
fn same(a: &Path, b: &Path, left: &mut u32) -> bool {
    if *left == 0 {
        return false;
    }
    *left -= 1;
    let (Ok(x), Ok(y)) = (a.symlink_metadata(), b.symlink_metadata()) else { return false };
    if x.is_symlink() && y.is_symlink() {
        return std::fs::read_link(a).ok() == std::fs::read_link(b).ok();
    }
    if x.is_dir() && y.is_dir() {
        return std::fs::read_dir(a).is_ok_and(|d| d.flatten().all(|e| same(&e.path(), &b.join(e.file_name()), left)));
    }
    x.is_file() && y.is_file() && x.len() == y.len() && x.len() <= 1 << 20 && std::fs::read(a).ok().zip(std::fs::read(b).ok()).is_some_and(|(x, y)| x == y)
}

/// The bytes on disk under `p` (a file with several names counts once), without the folders in `skip`.
fn bytes_in(p: &Path, seen: &mut HashSet<(u64, u64)>, skip: &HashSet<PathBuf>) -> u64 {
    let Ok(m) = p.symlink_metadata() else { return 0 };
    if m.nlink() > 1 && !m.is_dir() && !seen.insert((m.dev(), m.ino())) {
        return 0;
    }
    let own = m.blocks() * 512;
    if !m.is_dir() {
        return own;
    }
    own + std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|e| !skip.contains(e)).map(|e| bytes_in(&e, seen, skip)).sum::<u64>()
}

/// What the worktree at `path` holds. `main`: the repository's own folder, to tell copies of its settings.
pub fn weigh(path: &Path, main: &Path) -> Weight {
    let raw = git(path, &["ls-files", "-z", "-o", "-i", "--exclude-standard", "--directory"]).unwrap_or_default();
    let (mut w, mut seen, mut skip) = (Weight::default(), HashSet::new(), HashSet::new());
    for rel in git::nul_split(&raw) {
        let abs = path.join(rel.trim_end_matches('/'));
        let bytes = bytes_in(&abs, &mut seen, &HashSet::new());
        w.bytes += bytes;
        if is_cache(&abs) {
            w.caches += bytes;
        } else if !same(&abs, &main.join(rel.trim_end_matches('/')), &mut 200) && has_files(&abs) {
            w.ignored.push((rel, bytes));
        }
        skip.insert(abs);
    }
    w.bytes += bytes_in(path, &mut seen, &skip);
    w.ignored.sort_by_key(|i| std::cmp::Reverse(i.1));
    w
}

fn has_files(p: &Path) -> bool {
    !p.is_dir() || std::fs::read_dir(p).is_ok_and(|d| d.flatten().any(|e| has_files(&e.path())))
}

// ------------------------------------------------------------------------------------------- the thread

enum Req {
    Watch(Option<PathBuf>),
    /// Something changed: look now.
    Again,
    Weighed(PathBuf, Weight),
}

/// The Branches view's look at the focused pane's repository, kept fresh while the view shows.
pub struct Trees {
    tx: Sender<Req>,
    snap: Arc<Mutex<Option<Arc<Repo>>>>,
    watching: Option<PathBuf>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A worktree's size is measured again after this long.
const WEIGH_AGAIN: Duration = Duration::from_secs(600);

impl Trees {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        let snap: Arc<Mutex<Option<Arc<Repo>>>> = Arc::default();
        let (out, again) = (snap.clone(), tx.clone());
        let work = move || {
            let mut root: Option<PathBuf> = None;
            let mut known = Known::default();
            let mut weighing: HashSet<PathBuf> = HashSet::new();
            let mut wait = Duration::ZERO;
            loop {
                let req = if root.is_some() { rx.recv_timeout(wait) } else { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) };
                match req {
                    Ok(Req::Watch(r)) => root = r,
                    Ok(Req::Again) | Err(RecvTimeoutError::Timeout) => {}
                    Ok(Req::Weighed(p, w)) => {
                        weighing.remove(&p);
                        known.weights.insert(p, (Instant::now(), w));
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                let Some(r) = &root else {
                    *lock(&out) = None;
                    continue;
                };
                let start = Instant::now();
                let repo = scan(r, &mut known, start + Duration::from_millis(1200));
                wait = match &repo {
                    Some(r) if r.partial => Duration::ZERO,
                    // (A repository with many worktrees on a slow disk isn't looked at all the time.)
                    _ => (start.elapsed() * 5).max(Duration::from_secs(3)),
                };
                // One at a time: they are read from one disk, and the sizes come in as they are known.
                if let (Some(repo), true) = (&repo, weighing.is_empty()) {
                    let next = repo.linked().find(|t| !t.gone && known.weights.get(&t.path).is_none_or(|w| w.0.elapsed() > WEIGH_AGAIN));
                    if let Some(t) = next {
                        let (path, main, again) = (t.path.clone(), repo.main_path().to_path_buf(), again.clone());
                        weighing.insert(path.clone());
                        let _ = std::thread::Builder::new().name("s-term-weigh".into()).spawn(move || {
                            let w = weigh(&path, &main);
                            let _ = again.send(Req::Weighed(path, w));
                        });
                    }
                }
                *lock(&out) = repo.map(Arc::new);
                ctx.request_repaint();
            }
        };
        std::thread::Builder::new().name("s-term-worktrees".into()).spawn(work).expect("spawn worktrees thread");
        Self { tx, snap, watching: None }
    }

    /// The repository to look at: None while nothing shows it.
    pub fn watch(&mut self, root: Option<&Path>) {
        if self.watching.as_deref() != root {
            self.watching = root.map(Path::to_path_buf);
            let _ = self.tx.send(Req::Watch(self.watching.clone()));
        }
    }

    /// Makes it look again now, from whatever thread calls it.
    pub fn poke(&self) -> impl Fn() + Send + 'static {
        let tx = self.tx.clone();
        move || drop(tx.send(Req::Again))
    }

    pub fn snapshot(&self) -> Option<Arc<Repo>> {
        lock(&self.snap).clone().filter(|r| Some(&r.root) == self.watching.as_ref())
    }
}

// ------------------------------------------------------------------------------------------- doing

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    /// Branch `name` in a folder of its own beside the repository: made from `from`, or as it is if there is one (here
    /// or on a remote). `run` is typed into the pane opened there.
    Make { root: PathBuf, name: String, from: Option<String>, run: Option<String> },
    /// Checks out a branch in the worktree at `root`.
    Switch { root: PathBuf, branch: String },
    Finish(Finish),
    /// Merges a branch into the main one and leaves everything else.
    Merge { root: PathBuf, branch: String },
    /// Deletes the builds and caches in these worktrees (`Weight::caches`), and nothing else there.
    ClearCaches { root: PathBuf, trees: Vec<PathBuf> },
    /// Removes several, none of which is in use.
    CleanUp { root: PathBuf, trees: Vec<Finish>, branches: Vec<String> },
    DeleteBranch { root: PathBuf, name: String },
    /// Lets a locked one be removed.
    Unlock { root: PathBuf, path: PathBuf },
    Undo(Undo),
}

/// Ending a worktree: its branch merged or not, its folder removed, its branch deleted or kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Finish {
    pub root: PathBuf,
    pub path: PathBuf,
    /// Into the main branch first. Nothing else happens if that fails.
    pub merge: bool,
    pub delete_branch: bool,
    /// Uncommitted work goes to a stash. Without it, uncommitted work means the folder stays.
    pub stash: bool,
    /// The shells of the panes that are in it. They are asked to close once only the removal is left.
    pub mine: Vec<u32>,
    /// What it takes on disk, as was shown.
    pub bytes: u64,
    /// What was merged, when this is the second half.
    pub merged: Option<Merged>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    dir: PathBuf,
    was: String,
    now: String,
    into: String,
}

/// What comes after an operation, for the app to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// A tab in this folder, with this line typed at its prompt.
    Open(PathBuf, Option<String>),
    /// Close the panes in this folder, then do the rest.
    CloseThen(PathBuf, Box<Job>),
}

/// How to bring back what was removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Undo {
    dir: PathBuf,
    trees: Vec<Gone>,
    branches: Vec<GoneBranch>,
    merged: Option<Merged>,
    /// Made, not removed: the folder and branch go again.
    made: Option<(PathBuf, Option<(String, String)>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Gone {
    path: PathBuf,
    /// The branch it had out, or the commit.
    at: Result<String, String>,
    /// The stash its uncommitted work went to.
    stash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GoneBranch {
    name: String,
    sha: String,
    upstream: Option<String>,
}

fn failed(text: impl Into<String>) -> Done {
    Done { text: text.into(), failed: true, ..Default::default() }
}

/// Carries out `job`, telling `say` how far it is. May take minutes: never on the UI thread.
pub fn run(job: Job, say: &dyn Fn(String)) -> Done {
    let res = match job {
        Job::Make { root, name, from, run } => make(&root, &name, from.as_deref(), run, say),
        Job::Switch { root, branch } => switch(&root, &branch),
        Job::Finish(f) => finish(f, say),
        Job::Merge { root, branch } => {
            say(format!("Merging {branch}…"));
            list_trees(&root).ok_or_else(|| "This isn't a git repository any more".to_string()).and_then(|trees| merge(&trees, &root, &branch)).map(|m| {
                let text = if m.was == m.now { format!("{branch} was in {} already", m.into) } else { format!("Merged {branch} into {}", m.into) };
                let undo = (m.was != m.now).then(|| undo(Undo { dir: root, merged: Some(m), ..Default::default() }));
                Done { text, undo, ..Default::default() }
            })
        }
        Job::ClearCaches { root, trees } => clear_caches(&root, &trees, say),
        Job::CleanUp { root, trees, branches } => clean_up(&root, trees, branches, say),
        Job::DeleteBranch { root, name } => drop_branch(&root, &name).map(|b| {
            let text = format!("Deleted {name} (it was at {})", short(&b.sha));
            Done { text, undo: Some(undo(Undo { dir: root, branches: vec![b], ..Default::default() })), ..Default::default() }
        }),
        Job::Unlock { root, path } => act(&root, &["worktree", "unlock", &path.to_string_lossy()]).map(|_| Done { text: format!("Unlocked {}", shown(&path)), ..Default::default() }),
        Job::Undo(u) => bring_back(u),
    };
    res.unwrap_or_else(failed)
}

fn undo(u: Undo) -> crate::files::Undo {
    crate::files::Undo::Trees(Box::new(u))
}

fn shown(p: &Path) -> String {
    p.file_name().map_or_else(|| p.to_string_lossy(), |n| n.to_string_lossy()).into_owned()
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn sha_of(dir: &Path, rev: &str) -> Option<String> {
    line(dir, &["rev-parse", "--verify", "-q", "--end-of-options", &format!("{rev}^{{commit}}")])
}

/// `name` as a branch name: spaces as dashes, and nothing git refuses. Typed names go through it as they are typed, so
/// it keeps an end that may go on (`fix/`).
pub fn branch_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim_start().chars() {
        let c = if c.is_whitespace() { '-' } else { c };
        let bad = c.is_control() || "~^:?*[\\\"'`$&|;<>(){}!#".contains(c) || (c == '-' && out.is_empty()) || (c == '/' && (out.is_empty() || out.ends_with('/'))) || (c == '.' && (out.is_empty() || out.ends_with(['.', '/']))) || (c == '-' && out.ends_with('-'));
        if !bad {
            out.push(c);
        }
    }
    out
}

/// The folder a branch gets: beside the repository's own, named after both, so that what the project reaches through
/// `../` is there for it too.
pub fn folder_for(main: &Path, branch: &str) -> PathBuf {
    let slug: String = branch.chars().map(|c| if c.is_alphanumeric() || "._-".contains(c) { c } else { '-' }).collect();
    main.with_file_name(format!("{}-{}", shown(main), slug.trim_matches(['-', '.'])))
}

fn make(root: &Path, name: &str, from: Option<&str>, run: Option<String>, say: &dyn Fn(String)) -> Result<Done, String> {
    let name = name.trim_end_matches(['-', '/', '.']);
    if name.is_empty() || act(root, &["check-ref-format", "--branch", name]).is_err() {
        return Err(format!("“{name}” can't be a branch name"));
    }
    let trees = list_trees(root).ok_or("This isn't a git repository")?;
    if let Some(t) = trees.iter().find(|t| t.branch.as_deref() == Some(name) && !t.gone) {
        return Ok(Done { text: format!("{name} is already in {}", shown(&t.path)), next: Some(Next::Open(t.path.clone(), run)), ..Default::default() });
    }
    // (Its folder was deleted by hand: git still counts the branch as checked out there.)
    if let Some(t) = trees.iter().find(|t| t.branch.as_deref() == Some(name)) {
        act(root, &["worktree", "remove", &t.path.to_string_lossy()])?;
    }
    let main = trees[0].path.clone();
    let first = folder_for(&main, name);
    let path = std::iter::once(first.clone()).chain((2..100).map(|n| first.with_file_name(format!("{}-{n}", shown(&first))))).find(|p| p.symlink_metadata().is_err()).ok_or("Too many folders with that name")?;
    let dir = path.to_string_lossy().into_owned();
    say(format!("Making {}…", shown(&path)));
    let new = sha_of(root, &format!("refs/heads/{name}")).is_none();
    if !new {
        act(root, &["worktree", "add", &dir, name])?;
    } else if let Some((full, _)) = remote_branches(root).into_iter().find(|(_, short)| short == name) {
        act(root, &["worktree", "add", "--track", "-b", name, &dir, &full])?;
    } else {
        let from = from.unwrap_or("HEAD");
        let at = sha_of(root, from).ok_or_else(|| if from == "HEAD" { "The repository has no commit yet: make one first".to_string() } else { format!("There is no {from} to start from") })?;
        act(root, &["worktree", "add", "--no-track", "-b", name, &dir, &at])?;
    }
    let path = path.canonicalize().unwrap_or(path);
    let brought = bring_settings(&main, &path);
    let sha = sha_of(&path, "HEAD").unwrap_or_default();
    let mut text = format!("{name} is in {}", shown(&path));
    if !brought.is_empty() {
        text += &format!(", with {} copied there", brought.join(", "));
    }
    let made = Some((path.clone(), new.then(|| (name.to_string(), sha))));
    Ok(Done { text, undo: Some(undo(Undo { dir: main, made, ..Default::default() })), next: Some(Next::Open(path, run)), ..Default::default() })
}

fn remote_branches(dir: &Path) -> Vec<(String, String)> {
    let raw = git(dir, &["for-each-ref", "--format=%(refname:lstrip=2)%00%(symref)", "refs/remotes"]).unwrap_or_default();
    let all = String::from_utf8_lossy(&raw).into_owned();
    let mut v: Vec<(String, String)> = all.lines().filter_map(|l| l.split_once('\0')).filter(|(_, sym)| sym.is_empty()).filter_map(|(n, _)| Some((n.to_string(), n.split_once('/')?.1.to_string()))).collect();
    v.sort_by_key(|(n, _)| !n.starts_with("origin/"));
    v
}

/// Copies the settings git ignores into a new worktree, which starts without them: what `.worktreeinclude` names (the
/// file Claude Code reads for its own), else `.env` files and Claude Code's local settings. What was copied.
fn bring_settings(main: &Path, to: &Path) -> Vec<String> {
    const MAX: u64 = 50 << 20;
    let ignored = |extra: &[&str]| git(main, &[&["ls-files", "-z", "-o", "-i"][..], extra].concat()).map(|r| git::nul_split(&r)).unwrap_or_default();
    let all = if main.join(".worktreeinclude").is_file() {
        let really: HashSet<String> = ignored(&["--exclude-standard"]).into_iter().collect();
        ignored(&["--exclude-from=.worktreeinclude"]).into_iter().filter(|p| really.contains(p)).collect()
    } else {
        // (Folders git ignores whole, such as node_modules, aren't gone into.)
        let mut v = ignored(&["--exclude-standard", "--directory"]);
        v.retain(|p| {
            let name = p.rsplit('/').next().unwrap_or("");
            name == ".env" || name.starts_with(".env.") || name == ".envrc"
        });
        v.extend([".claude/settings.local.json".to_string()].into_iter().filter(|p| main.join(p).is_file()));
        v
    };
    let mut done = vec![];
    let mut total = 0;
    for rel in all {
        let (a, b) = (main.join(&rel), to.join(&rel));
        let Ok(m) = a.symlink_metadata() else { continue };
        // (Into the new folder itself, not through a link that leads out of it.)
        let inside = b.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok() && d.canonicalize().is_ok_and(|d| d.starts_with(to)));
        if !m.is_file() || !inside || b.symlink_metadata().is_ok() || total + m.len() > MAX {
            continue;
        }
        if std::fs::copy(&a, &b).is_ok() {
            total += m.len();
            done.push(rel);
        }
    }
    if done.len() > 3 { vec![format!("{} files git ignores", done.len())] } else { done }
}

fn switch(root: &Path, branch: &str) -> Result<Done, String> {
    let was = line(root, &["symbolic-ref", "-q", "--short", "HEAD"]);
    let local = sha_of(root, &format!("refs/heads/{branch}")).is_some();
    let full = remote_branches(root).into_iter().find(|(_, short)| short == branch).map(|r| r.0);
    match (local, full) {
        (false, Some(full)) => act(root, &["switch", "--track", "-c", branch, &full])?,
        _ => act(root, &["switch", branch])?,
    };
    Ok(Done { text: format!("{} is on {branch} now{}", shown(root), was.map(|w| format!(" (it was on {w})")).unwrap_or_default()), ..Default::default() })
}

/// Merges `branch` into the main branch, in the worktree that has that one out. When both changed the same lines,
/// nothing is touched.
fn merge(trees: &[Tree], root: &Path, branch: &str) -> Result<Merged, String> {
    let raw = git(root, &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"]).unwrap_or_default();
    let all = String::from_utf8_lossy(&raw).into_owned();
    let into = find_base(root, |b| all.lines().any(|x| x == b)).ok_or("There is no main branch to merge into")?;
    if into == branch {
        return Err(format!("{branch} is the main branch"));
    }
    let Some(t) = trees.iter().find(|t| t.branch.as_deref() == Some(&into) && !t.gone) else {
        return Err(format!("No folder has {into} checked out. Switch one to it first"));
    };
    if let Some(what) = midway(&t.path) {
        return Err(format!("{} is in the middle of a {what}", shown(&t.path)));
    }
    let was = sha_of(&t.path, "HEAD").ok_or("The main branch has no commit yet")?;
    let clash = conflicts(root, &was, branch);
    if !clash.is_empty() {
        return Err(clash_text(&into, branch, &clash));
    }
    if let Err(e) = act(&t.path, &["merge", "--no-edit", &format!("refs/heads/{branch}"), "-m", &format!("Merge branch '{branch}'")]) {
        if midway(&t.path) == Some("merge") {
            let raw = git(&t.path, &["diff", "--name-only", "--diff-filter=U", "-z"]).unwrap_or_default();
            let files = git::nul_split(&raw);
            act(&t.path, &["merge", "--abort"])?;
            return Err(if files.is_empty() { e } else { clash_text(&into, branch, &files) });
        }
        return Err(e);
    }
    let now = sha_of(&t.path, "HEAD").unwrap_or_default();
    Ok(Merged { dir: t.path.clone(), was, now, into })
}

fn clash_text(into: &str, branch: &str, files: &[String]) -> String {
    let more = if files.len() > 3 { format!(" and {} more", files.len() - 3) } else { String::new() };
    format!("{into} and {branch} changed the same lines in {}{more}. Nothing was merged: merge {into} into {branch} first", files[..files.len().min(3)].join(", "))
}

/// The files merging would leave in conflict. None known when this git can't say without trying.
fn conflicts(dir: &Path, base: &str, branch: &str) -> Vec<String> {
    let mut c = git::git_cmd(dir);
    c.args(["merge-tree", "--write-tree", "--name-only", "--no-messages", "-z", base, &format!("refs/heads/{branch}")]);
    let Ok(out) = c.output() else { return vec![] };
    if out.status.code() != Some(1) {
        return vec![];
    }
    git::nul_split(&out.stdout).into_iter().skip(1).collect()
}

/// The tree at `path` as it is now, and why it can't be ended, if it can't. `mine`: shells whose programs don't count.
fn check(root: &Path, f: &Finish) -> Result<(Vec<Tree>, usize), String> {
    let mut trees = list_trees(root).ok_or("This isn't a git repository any more")?;
    let i = trees.iter().position(|t| t.path == f.path).ok_or_else(|| format!("{} isn't a worktree any more", shown(&f.path)))?;
    look(&mut trees[i]);
    find_busy(&mut trees);
    trees[i].busy.retain(|(pid, _)| !started_by(*pid, &f.mine));
    if trees[i].branch.is_none() && !trees[i].gone {
        trees[i].adrift = alone(root, &trees[i].head.clone(), None);
    }
    let t = &trees[i];
    for h in t.holds(i64::MAX) {
        match h {
            Hold::Never(why) => return Err(format!("{} stays: {why}", t.name())),
            Hold::Look(why) if !f.stash && t.changed + t.untracked > 0 => return Err(format!("{} stays: {why}", t.name())),
            Hold::Look(_) => {}
        }
    }
    Ok((trees, i))
}

fn finish(mut f: Finish, say: &dyn Fn(String)) -> Result<Done, String> {
    // What is left to run git in once the folder has gone.
    let (trees, i) = check(&f.root, &f)?;
    let (main, t) = (trees[0].path.clone(), &trees[i]);
    f.root = main.clone();
    if f.merge {
        let b = t.branch.clone().ok_or("It has no branch to merge")?;
        if t.changed + t.untracked > 0 {
            return Err(format!("{b} has {} not committed: commit that first", t.uncommitted()));
        }
        say(format!("Merging {b}…"));
        f.merged = Some(merge(&trees, &main, &b)?);
        f.merge = false;
    }
    // The panes there are closed by the app, only now that nothing else can fail.
    if !f.mine.is_empty() {
        f.mine.clear();
        return Ok(Done { next: Some(Next::CloseThen(f.path.clone(), Box::new(Job::Finish(f)))), ..Default::default() });
    }
    let (gone, branch) = remove(&f, say)?;
    let mut text = match &f.merged {
        Some(m) if m.was == m.now => format!("{} was in {} already; removed {}", branch_of(&gone), m.into, shown(&f.path)),
        Some(m) => format!("Merged {} into {} and removed {}", branch_of(&gone), m.into, shown(&f.path)),
        None => format!("Removed {}", shown(&f.path)),
    };
    if gone.stash.is_some() {
        text += ". What wasn't committed is in git stash";
    }
    if f.delete_branch && branch.is_none() {
        text += ". Its branch was kept";
    }
    let u = Undo { dir: main, trees: vec![gone], branches: branch.into_iter().collect(), merged: f.merged, ..Default::default() };
    Ok(Done { text, undo: Some(undo(u)), ..Default::default() })
}

fn branch_of(g: &Gone) -> &str {
    g.at.as_deref().unwrap_or_else(|sha| short(sha))
}

/// Removes a worktree's folder, and its branch if asked and nothing is in the way. `f.root` is the main folder.
fn remove(f: &Finish, say: &dyn Fn(String)) -> Result<(Gone, Option<GoneBranch>), String> {
    // The programs of the panes just closed take a moment to end.
    let start = Instant::now();
    let (trees, i) = loop {
        match check(&f.root, f) {
            Err(e) if e.ends_with(" running there") && start.elapsed() < Duration::from_secs(4) => std::thread::sleep(Duration::from_millis(100)),
            r => break r?,
        }
    };
    let t = &trees[i];
    say(format!("Removing {}…", t.name()));
    let mut gone = Gone { path: t.path.clone(), at: t.branch.clone().ok_or(t.head.clone()), stash: None };
    if t.changed + t.untracked > 0 {
        let before = sha_of(&t.path, "refs/stash");
        act(&t.path, &["stash", "push", "-u", "-m", &format!("{} when its worktree {} was removed", branch_of(&gone), t.name())])?;
        gone.stash = sha_of(&t.path, "refs/stash").filter(|s| Some(s) != before.as_ref());
        if gone.stash.is_none() {
            return Err(format!("{} stays: its changes couldn't be put in a stash", t.name()));
        }
    }
    if t.left_locked {
        act(&f.root, &["worktree", "unlock", &t.path.to_string_lossy()])?;
    }
    // (Without --force: git looks for changes once more by itself.)
    let res = act(&f.root, &["worktree", "remove", &t.path.to_string_lossy()]);
    if let Err(e) = res {
        // Back as it was.
        if let Some(s) = gone.stash.filter(|_| t.path.is_dir()) {
            let _ = pop(&t.path, &s);
        }
        return Err(e);
    }
    let branch = t.branch.as_ref().filter(|_| f.delete_branch).and_then(|b| drop_branch(&f.root, b).ok());
    Ok((gone, branch))
}

fn drop_branch(dir: &Path, name: &str) -> Result<GoneBranch, String> {
    let sha = sha_of(dir, &format!("refs/heads/{name}")).ok_or_else(|| format!("There is no {name} any more"))?;
    let upstream = line(dir, &["for-each-ref", "--format=%(upstream:short)", &format!("refs/heads/{name}")]);
    act(dir, &["branch", "-D", "--", name])?;
    Ok(GoneBranch { name: name.into(), sha, upstream })
}

fn clean_up(root: &Path, trees: Vec<Finish>, branches: Vec<String>, say: &dyn Fn(String)) -> Result<Done, String> {
    let main = list_trees(root).ok_or("This isn't a git repository any more")?[0].path.clone();
    let mut u = Undo { dir: main.clone(), ..Default::default() };
    let (mut errors, mut freed, n) = (vec![], 0, trees.len());
    for (i, mut f) in trees.into_iter().enumerate() {
        f.root = main.clone();
        let label = |s: String| say(if n > 1 { format!("{} ({} of {n})", s.trim_end_matches('…'), i + 1) } else { s });
        match remove(&f, &label) {
            Ok((gone, branch)) => {
                freed += f.bytes;
                u.trees.push(gone);
                u.branches.extend(branch);
            }
            Err(e) => errors.push(e),
        }
    }
    for b in branches {
        match drop_branch(&main, &b) {
            Ok(b) => u.branches.push(b),
            Err(e) => errors.push(format!("{b}: {e}")),
        }
    }
    let mut what = vec![];
    if !u.trees.is_empty() {
        what.push(plural(u.trees.len() as u32, "worktree"));
    }
    if !u.branches.is_empty() {
        what.push(plural(u.branches.len() as u32, "branch"));
    }
    let failed = !errors.is_empty();
    let mut text = if what.is_empty() { "Nothing was removed".to_string() } else { format!("Removed {}", what.join(" and ")) };
    if freed > 1 << 20 {
        text += &format!(", {}", crate::files::size(freed));
    }
    if failed {
        text += &format!(".\n{}", errors.join("\n"));
    }
    let undo = (!what.is_empty()).then(|| undo(u));
    Ok(Done { text, failed, undo, ..Default::default() })
}

/// Deletes the folders of builds and caches in `trees`: those git ignores whole and a program makes again. Worktrees
/// where something runs are left alone.
fn clear_caches(root: &Path, trees: &[PathBuf], say: &dyn Fn(String)) -> Result<Done, String> {
    let mut all = list_trees(root).ok_or("This isn't a git repository any more")?;
    find_busy(&mut all);
    let (mut freed, mut n, mut errors) = (0, 0, vec![]);
    for t in all.iter().filter(|t| trees.contains(&t.path) && !t.gone) {
        if !t.busy.is_empty() {
            errors.push(format!("{}: {} running there", t.name(), names(&t.busy)));
            continue;
        }
        say(format!("Deleting the builds in {}…", t.name()));
        let raw = git(&t.path, &["ls-files", "-z", "-o", "-i", "--exclude-standard", "--directory"]).unwrap_or_default();
        let mut some = false;
        for rel in git::nul_split(&raw).iter().filter(|r| r.ends_with('/')) {
            let p = t.path.join(rel.trim_end_matches('/'));
            if !is_cache(&p) || p.is_symlink() {
                continue;
            }
            let bytes = bytes_in(&p, &mut HashSet::new(), &HashSet::new());
            match std::fs::remove_dir_all(&p) {
                Ok(()) => (freed, some) = (freed + bytes, true),
                Err(e) => errors.push(format!("{}: {e}", p.display())),
            }
        }
        n += u32::from(some);
    }
    let mut text = format!("Deleted {} of builds and caches in {}", crate::files::size(freed), plural(n, "worktree"));
    if !errors.is_empty() {
        text += &format!(".\n{}", errors.join("\n"));
    }
    Ok(Done { text, failed: !errors.is_empty(), ..Default::default() })
}

/// Takes the stash `sha` back into the worktree at `dir`.
fn pop(dir: &Path, sha: &str) -> Result<(), String> {
    let raw = git(dir, &["stash", "list", "--format=%H"]).unwrap_or_default();
    let i = String::from_utf8_lossy(&raw).lines().position(|l| l == sha).ok_or("its stash is gone")?;
    act(dir, &["stash", "pop", "--index", &format!("stash@{{{i}}}")]).map(drop)
}

fn bring_back(u: Undo) -> Result<Done, String> {
    let mut errors = vec![];
    if let Some((path, branch)) = &u.made {
        // Made a moment ago: it goes only if nothing was done there.
        let mut f = Finish { root: u.dir.clone(), path: path.clone(), ..Default::default() };
        f.delete_branch = branch.as_ref().is_some_and(|(name, sha)| sha_of(&u.dir, &format!("refs/heads/{name}")).as_ref() == Some(sha));
        return remove(&f, &|_| {}).map(|_| Done { text: format!("Removed {} again", shown(path)), ..Default::default() });
    }
    if let Some(m) = u.merged.as_ref().filter(|m| m.was != m.now) {
        // `--keep` refuses when it would touch files changed since.
        if sha_of(&m.dir, "HEAD").as_ref() != Some(&m.now) {
            errors.push(format!("{} has moved on, so the merge stays", m.into));
        } else if let Err(e) = act(&m.dir, &["reset", "--keep", &m.was]) {
            errors.push(format!("The merge stays: {e}"));
        }
    }
    for b in &u.branches {
        let res = act(&u.dir, &["branch", "--no-track", "--", &b.name, &b.sha]);
        match (res, &b.upstream) {
            (Err(e), _) => errors.push(e),
            (Ok(_), Some(up)) => drop(act(&u.dir, &["branch", &format!("--set-upstream-to={up}"), "--", &b.name])),
            _ => {}
        }
    }
    let mut back = vec![];
    for t in &u.trees {
        let dir = t.path.to_string_lossy();
        let res = match &t.at {
            Ok(b) => act(&u.dir, &["worktree", "add", &dir, b]),
            Err(sha) => act(&u.dir, &["worktree", "add", "--detach", &dir, sha]),
        };
        match res.and_then(|_| t.stash.as_ref().map_or(Ok(()), |s| pop(&t.path, s))) {
            Ok(()) => back.push(shown(&t.path)),
            Err(e) => errors.push(format!("{}: {e}", shown(&t.path))),
        }
    }
    let text = match (&back[..], &u.branches[..]) {
        ([], []) if u.merged.is_some() && errors.is_empty() => "The merge is undone".into(),
        ([], []) => "Nothing was brought back".into(),
        ([], [b]) => format!("{} is back", b.name),
        ([], b) => format!("{} are back", plural(b.len() as u32, "branch")),
        ([t], _) => format!("{t} is back, without the files git ignores"),
        (t, _) => format!("{} are back, without the files git ignores", plural(t.len() as u32, "worktree")),
    };
    if errors.is_empty() { Ok(Done { text, ..Default::default() }) } else { Ok(failed(format!("{text}.\n{}", errors.join("\n")))) }
}

/// For a pane that closed: what is left in the linked worktree `dir` is in, if it is in one and nobody else is there.
pub fn left_behind(dir: &Path) -> Option<(Repo, Tree)> {
    let root = dir.ancestors().find(|a| a.join(".git").exists())?;
    if root.join(".git").is_dir() {
        return None;
    }
    // (What ran in the pane takes a moment to end.)
    std::thread::sleep(Duration::from_millis(1200));
    let repo = scan(&root.canonicalize().ok()?, &mut Known::default(), Instant::now() + Duration::from_secs(5))?;
    let t = repo.trees.iter().find(|t| t.path == repo.root && !t.main && t.busy.is_empty() && t.locked.is_none() && t.midway.is_none())?.clone();
    Some((repo, t))
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::Repo;

    const DAY: i64 = 24 * 3600;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    fn see(r: &Repo) -> super::Repo {
        scan(&r.root(), &mut Known::default(), soon()).unwrap()
    }

    fn go(job: Job) -> Done {
        run(job, &|_| {})
    }

    fn ok(job: Job) -> Done {
        let d = go(job);
        assert!(!d.failed, "{}", d.text);
        d
    }

    fn back(d: &Done) -> Done {
        match d.undo.clone() {
            Some(crate::files::Undo::Trees(u)) => go(Job::Undo(*u)),
            u => panic!("no undo: {u:?}"),
        }
    }

    /// Branch `name` in its own worktree, with `file` committed there unless it is empty.
    fn tree(r: &Repo, name: &str, file: &str) -> PathBuf {
        let d = ok(Job::Make { root: r.root(), name: name.into(), from: Some("main".into()), run: None });
        let Some(Next::Open(p, None)) = d.next else { panic!("{:?}", d.next) };
        if !file.is_empty() {
            std::fs::write(p.join(file), format!("{file}\n")).unwrap();
            r.sh(&format!("cd '{}' && git add . && git commit -qm 'add {file}'", p.display()));
        }
        p
    }

    fn end(r: &Repo, path: &Path) -> Finish {
        Finish { root: r.root(), path: path.into(), delete_branch: true, ..Default::default() }
    }

    #[test]
    fn names_for_branches_and_folders() {
        for (typed, name) in [("fix the login", "fix-the-login"), (" -x", "x"), ("fix/", "fix/"), ("a//b", "a/b"), ("a..b", "a.b"), ("what?*~^: [", "what-"), ("ñandú/día 2", "ñandú/día-2"), ("$(rm) `x`;", "rm-x"), ("a - b", "a-b")] {
            assert_eq!(branch_name(typed), name, "{typed}");
        }
        assert_eq!(folder_for(Path::new("/r/s-term"), "fix/the login"), Path::new("/r/s-term-fix-the-login"));
        assert_eq!((plural(1, "branch"), plural(2, "branch"), plural(0, "file")), ("1 branch".into(), "2 branches".into(), "0 files".into()));
    }

    /// A new branch gets a folder beside the repository's, with the settings git ignores; one that exists is taken as it
    /// is, here or from the remote; one that has a folder is gone to; and names that can't be are refused.
    #[test]
    fn a_branch_gets_a_folder_of_its_own() {
        let r = Repo::new("make");
        r.sh("printf '.env*\\nout\\n.claude/settings.local.json\\n' > .gitignore && git add . && git commit -qm ignore");
        r.write(".env", "KEY=1");
        r.write("out/.env", "no");
        r.write("app/.env.local", "KEY=2");
        r.write(".claude/settings.local.json", "{}");
        let d = ok(Job::Make { root: r.root(), name: "fix/login".into(), from: None, run: Some("claude".into()) });
        let p = r.0.join("repo-fix-login");
        assert_eq!(d.next, Some(Next::Open(p.clone(), Some("claude".into()))));
        let at = |f: &str| std::fs::read_to_string(p.join(f)).ok();
        assert_eq!((at(".env").as_deref(), at("app/.env.local").as_deref(), at(".claude/settings.local.json").as_deref(), at("out/.env")), (Some("KEY=1"), Some("KEY=2"), Some("{}"), None));
        assert!(d.text.contains(".env"), "{}", d.text);
        assert_eq!(r.sh("git -C ../repo-fix-login symbolic-ref --short HEAD"), "fix/login");
        // Undone, folder and branch are gone; but not once something was done there.
        let again = ok(Job::Make { root: r.root(), name: "other".into(), from: None, run: None });
        assert!(!back(&again).failed && !r.0.join("repo-other").exists());
        assert_eq!(r.sh("git branch --list other"), "");
        std::fs::write(p.join("new.txt"), "x").unwrap();
        assert!(back(&d).failed && p.join("new.txt").exists());

        let d = ok(Job::Make { root: p.clone(), name: "fix/login".into(), from: None, run: None });
        assert_eq!(d.next, Some(Next::Open(p.clone(), None)), "it has a folder already");
        r.sh("git branch old && git init -q --bare -b main ../far.git && git remote add origin ../far.git && git push -q origin main:theirs main && git fetch -q");
        ok(Job::Make { root: p.clone(), name: "old".into(), from: None, run: None });
        ok(Job::Make { root: p, name: "theirs".into(), from: Some("main".into()), run: None });
        assert_eq!(r.sh("git -C ../repo-theirs rev-parse --abbrev-ref @{upstream}"), "origin/theirs");
        // A branch from the remote's main doesn't follow it, or a push would go there.
        ok(Job::Make { root: r.root(), name: "mine".into(), from: Some("origin/main".into()), run: None });
        assert!(line(&r.0.join("repo-mine"), &["rev-parse", "--abbrev-ref", "-q", "@{upstream}"]).is_none());
        for bad in ["", "a.lock", "@{-1}", "-d"] {
            assert!(go(Job::Make { root: r.root(), name: bad.into(), from: None, run: None }).failed, "{bad}");
        }
        // Its folder was deleted by hand: the branch gets one again.
        std::fs::remove_dir_all(r.0.join("repo-old")).unwrap();
        ok(Job::Make { root: r.root(), name: "old".into(), from: None, run: None });
        assert!(r.0.join("repo-old/a.txt").exists());
    }

    /// `.worktreeinclude` says what goes along, of what git ignores.
    #[test]
    fn the_project_says_what_goes_along() {
        let r = Repo::new("include");
        r.sh("printf '*.key\\n.env\\ndata/\\n' > .gitignore && printf '*.key\\ndata/small\\na.txt\\nloose\\n' > .worktreeinclude && git add . && git commit -qm i");
        for f in ["x.key", ".env", "data/small", "data/big", "loose"] {
            r.write(f, f);
        }
        r.sh("ln -s /etc/passwd link.key");
        let p = tree(&r, "b", "");
        let there = |f: &str| p.join(f).symlink_metadata().is_ok();
        assert_eq!([there("x.key"), there("data/small"), there("data/big"), there(".env"), there("loose"), there("link.key")], [true, true, false, false, false, false]);
    }

    /// Where each branch stands: with commits of its own, merged, squashed into one commit, rebased, or with its
    /// changes taken back since.
    #[test]
    fn what_is_in_the_main_branch() {
        let r = Repo::new("landed");
        for b in ["open", "merged", "squashed", "rebased", "reverted"] {
            r.sh(&format!("git switch -q -c {b} main && echo {b} > {b}.txt && git add . && git commit -qm '{b} 1' && echo more >> {b}.txt && git commit -qam '{b} 2'"));
        }
        r.sh("git switch -q main && git merge -q --no-edit merged && git merge -q --squash squashed && git commit -qm 'squashed (#1)' && git cherry-pick rebased~1 rebased >/dev/null && git merge -q --no-edit reverted && git revert --no-edit -m 1 HEAD >/dev/null && git branch fresh");
        let mut known = Known::default();
        let s = scan(&r.root(), &mut known, soon()).unwrap();
        assert_eq!(s.base.as_deref(), Some("main"));
        let stand = |b: &str| (s.branch(b).unwrap().standing("main"), s.branch(b).unwrap().done());
        assert_eq!(stand("open"), ("2 commits not in main".into(), false));
        assert_eq!(stand("merged"), ("in main".into(), true));
        assert_eq!(stand("squashed"), ("its changes are in main".into(), true));
        assert_eq!(stand("rebased"), ("its changes are in main".into(), true));
        assert_eq!(stand("reverted"), ("in main".into(), true));
        assert_eq!(stand("fresh"), ("same as main".into(), true));
        assert_eq!((s.branch("open").unwrap().alone, s.branch("merged").unwrap().alone), (2, 0));
        assert!(!s.done_branches().any(|b| ["main", "open"].contains(&b.name.as_str())));
        // Looking changed nothing in the repository, and the next look needs no counting.
        assert_eq!(r.sh("git count-objects | cut -d' ' -f1"), r.sh("git count-objects | cut -d' ' -f1"));
        let s = scan(&r.root(), &mut known, Instant::now()).unwrap();
        assert!(!s.partial && s.branch("squashed").unwrap().landed);
        let s = scan(&r.root(), &mut Known::default(), Instant::now()).unwrap();
        assert!(s.partial && s.branch("open").unwrap().standing("main") == "…" && !s.branch("merged").unwrap().done());
        // Merged on the remote, while the main branch here is still behind.
        r.sh("git init -q --bare -b main ../far.git && git remote add origin ../far.git && git push -q -u origin main && git push -q origin open:main 2>/dev/null || git push -q -f origin open:main; git fetch -q");
        assert!(see(&r).branch("open").unwrap().done());
    }

    /// What holds a worktree back: changes, files git ignores that nothing makes again, programs, a lock, commits on no
    /// branch. A build folder and a copy of the main folder's settings don't.
    #[test]
    fn what_holds_a_work_tree_back() {
        let r = Repo::new("holds");
        r.sh("printf 'target\\nout\\n.env\\n' > .gitignore && git add . && git commit -qm i");
        r.write(".env", "K=1");
        let p = tree(&r, "x", "x.txt");
        let put = |f: &str, n: usize| {
            std::fs::create_dir_all(p.join(f).parent().unwrap()).unwrap();
            std::fs::write(p.join(f), vec![b'x'; n]).unwrap();
        };
        let held = |now: i64| {
            let mut known = Known::default();
            known.weights.insert(p.clone(), (Instant::now(), weigh(&p, &r.root())));
            let s = scan(&r.root(), &mut known, soon()).unwrap();
            let t = s.tree(&p).unwrap().clone();
            (t.holds(now), t.idle(now), t.weight.unwrap())
        };
        let later = now() + 2 * DAY;
        put("target/debug/app", 300_000);
        std::fs::hard_link(p.join("target/debug/app"), p.join("target/debug/same")).unwrap();
        let (h, idle, w) = held(later);
        assert!(h.is_empty() && idle, "{h:?}");
        assert!((300_000..330_000).contains(&w.caches) && w.bytes > w.caches && w.ignored.is_empty(), "a file with two names counts once: {w:?}");
        assert_eq!(held(now()).0, [Hold::Look("used today".into())]);
        put("out/render.png", 5000);
        put(".env", 3);
        let (h, idle, w) = held(later);
        assert!(!idle && matches!(&h[..], [Hold::Look(s)] if s.starts_with("holds out (") && s.contains(".env (")), "{h:?}");
        assert_eq!(w.ignored.len(), 2);
        std::fs::remove_dir_all(p.join("out")).unwrap();
        std::fs::write(p.join(".env"), "K=1").unwrap();
        put("new.txt", 1);
        put("a.txt", 1);
        assert_eq!(held(later).0, [Hold::Look("1 changed file, 1 new file not committed".into())]);
        r.sh(&format!("cd '{}' && git checkout -q a.txt && rm new.txt", p.display()));
        let mut child = std::process::Command::new("sleep").arg("30").current_dir(&p).spawn().unwrap();
        assert_eq!(held(later).0, [Hold::Never("sleep running there".into())]);
        assert!(go(Job::Finish(end(&r, &p))).text.contains("sleep running there") && p.exists());
        child.kill().unwrap();
        child.wait().unwrap();
        r.sh("git worktree lock --reason 'on a stick' ../repo-x");
        assert_eq!(held(later).0, [Hold::Never("locked: on a stick".into())]);
        assert!(go(Job::Finish(end(&r, &p))).failed && p.exists());
        ok(Job::Unlock { root: r.root(), path: p.clone() });
        // Claude Code's own lock holds while that session runs, and not after.
        r.sh(&format!("git worktree lock --reason 'claude session x (pid {} start 12 3)' ../repo-x", std::process::id()));
        assert!(matches!(&held(later).0[..], [Hold::Never(s)] if s.starts_with("locked: claude")));
        r.sh("git worktree unlock ../repo-x && git worktree lock --reason 'claude agent x (pid 4194999)' ../repo-x");
        assert_eq!(held(later).0, []);
        assert!(!ok(Job::Finish(end(&r, &p))).failed && !p.exists());
        r.sh("git branch -q x 2>/dev/null; git worktree add -q ../repo-x x");
        r.sh("cd ../repo-x && git switch -q --detach && git commit -q --allow-empty -m lost");
        assert_eq!(held(later).0, [Hold::Never("1 commit on no branch".into())]);
        assert!(go(Job::Finish(Finish { stash: true, ..end(&r, &p) })).failed && p.exists());
        assert!(go(Job::Finish(Finish { path: r.root(), ..end(&r, &p) })).text.contains("own folder"));
    }

    /// Claude Code's worktrees are inside the repository's own folder: a program in one isn't in the other.
    #[test]
    fn a_program_is_in_the_innermost_work_tree() {
        let r = Repo::new("inner");
        r.sh("git worktree add -q .claude/worktrees/w -b worktree-w");
        let p = r.root().join(".claude/worktrees/w");
        let mut child = std::process::Command::new("sleep").arg("30").current_dir(&p).spawn().unwrap();
        let s = see(&r);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!((s.trees[0].busy.len(), s.tree(&p).unwrap().busy.len()), (0, 1));
    }

    /// Merged and removed in one go; Undo brings back folder, branch, what it followed, and the main branch before the
    /// merge.
    #[test]
    fn merge_and_remove_and_back() {
        let r = Repo::new("finish");
        let p = tree(&r, "x", "x.txt");
        r.sh("git init -q --bare -b main ../far.git && git remote add origin ../far.git && git push -q -u origin x");
        r.sh("echo main > m.txt && git add . && git commit -qm m && echo dirty >> m.txt");
        let was = r.sh("git rev-parse HEAD");
        let d = ok(Job::Finish(Finish { merge: true, ..end(&r, &p) }));
        assert_eq!(d.text, "Merged x into main and removed repo-x");
        assert!(!p.exists() && r.root().join("x.txt").exists() && r.sh("git branch --list x").is_empty());
        assert_eq!(r.sh("git log -1 --format=%s"), "Merge branch 'x'");
        let b = back(&d);
        assert!(!b.failed, "{}", b.text);
        assert!(p.join("x.txt").exists() && !r.root().join("x.txt").exists());
        assert_eq!((r.sh("git rev-parse HEAD"), r.sh("git rev-parse --abbrev-ref x@{upstream}").as_str(), r.read("m.txt").as_str()), (was, "origin/x", "main\ndirty\n"));
    }

    /// Where both changed the same lines nothing happens: no merge, no removal, and no half-merged files.
    #[test]
    fn a_merge_that_would_clash_touches_nothing() {
        let r = Repo::new("clash");
        let p = tree(&r, "x", "a.txt");
        r.write("a.txt", "mine\n");
        r.sh("git commit -qam mine");
        let d = go(Job::Finish(Finish { merge: true, ..end(&r, &p) }));
        assert!(d.failed && d.text.starts_with("main and x changed the same lines in a.txt"), "{}", d.text);
        assert!(p.exists() && midway(&r.root()).is_none() && r.sh("git status --porcelain").is_empty());
        // The main branch must be checked out somewhere, and the branch's own work committed.
        r.sh("git switch -q -c elsewhere");
        assert!(go(Job::Finish(Finish { merge: true, ..end(&r, &p) })).text.contains("No folder has main"));
        std::fs::write(p.join("more.txt"), "").unwrap();
        assert!(go(Job::Finish(Finish { merge: true, stash: true, ..end(&r, &p) })).text.contains("commit that first"));
        assert!(p.join("more.txt").exists());
    }

    /// Only merging; and only deleting builds, which leaves what else git ignores, and worktrees in use.
    #[test]
    fn smaller_steps() {
        let r = Repo::new("steps");
        r.sh("printf 'target\\nout\\nlink\\n' > .gitignore && git add . && git commit -qm i");
        let (p, q) = (tree(&r, "x", "x.txt"), tree(&r, "y", ""));
        let d = ok(Job::Merge { root: p.clone(), branch: "x".into() });
        assert_eq!((d.text.as_str(), r.read("x.txt").as_str(), p.exists()), ("Merged x into main", "x.txt\n", true));
        assert_eq!(back(&d).text, "The merge is undone");
        assert!(r.read("x.txt").is_empty());

        for t in [&p, &q] {
            std::fs::create_dir_all(t.join("crates/a/target/debug")).unwrap();
            std::fs::write(t.join("crates/a/target/debug/app"), vec![1; 2 << 20]).unwrap();
            std::fs::create_dir(t.join("out")).unwrap();
            std::fs::write(t.join("out/render"), "kept").unwrap();
        }
        // A cache that is a link to one shared with others isn't this worktree's to delete.
        std::fs::create_dir(r.0.join("shared")).unwrap();
        std::fs::write(r.0.join("shared/f"), "").unwrap();
        std::os::unix::fs::symlink(r.0.join("shared"), p.join("target")).unwrap();
        let mut child = std::process::Command::new("sleep").arg("30").current_dir(&q).spawn().unwrap();
        let d = go(Job::ClearCaches { root: r.root(), trees: vec![p.clone(), q.clone(), r.root()] });
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(d.failed && d.text.starts_with("Deleted 2.0 MB of builds and caches in 1 worktree.\nrepo-y: sleep running there"), "{}", d.text);
        assert!(!p.join("crates/a/target").exists() && p.join("out/render").exists() && p.join("crates/a").exists() && p.join("a.txt").exists());
        assert!(r.0.join("shared/f").exists() && q.join("crates/a/target/debug/app").exists());
    }

    /// Uncommitted work stays unless the user lets it go, and then it goes to a stash that Undo takes back: changed,
    /// staged and new files alike.
    #[test]
    fn uncommitted_work_is_never_lost() {
        let r = Repo::new("stash");
        let p = tree(&r, "x", "x.txt");
        r.sh("cd ../repo-x && echo edit >> a.txt && echo staged > s.txt && git add s.txt && echo new > n.txt");
        let before = r.sh("git -C ../repo-x status --porcelain");
        assert!(go(Job::Finish(end(&r, &p))).failed && p.join("n.txt").exists());
        let d = ok(Job::Finish(Finish { stash: true, ..end(&r, &p) }));
        assert!(!p.exists() && d.text.ends_with("git stash"), "{}", d.text);
        assert!(r.sh("git stash list").contains("x when its worktree repo-x was removed"));
        assert_eq!(r.sh("git status --porcelain"), "", "the main folder isn't touched");
        let b = back(&d);
        assert!(!b.failed, "{}", b.text);
        assert_eq!((r.sh("git -C ../repo-x status --porcelain"), r.sh("git stash list")), (before, String::new()));
    }

    #[test]
    fn a_new_folder_counts_by_its_files() {
        let r = Repo::new("count");
        let p = tree(&r, "x", "x.txt");
        r.sh("cd ../repo-x && mkdir -p new/deep && echo 1 > new/1 && echo 2 > new/2 && echo 3 > new/deep/3");
        let repo = scan(&r.root(), &mut Known::default(), soon()).unwrap();
        assert_eq!(repo.tree(&p).unwrap().uncommitted(), "3 new files");
    }

    /// With panes there, the first half checks and merges, and says to close them; the second removes.
    #[test]
    fn the_panes_there_close_only_when_nothing_else_can_fail() {
        let r = Repo::new("panes");
        let p = tree(&r, "x", "x.txt");
        let mut shell = std::process::Command::new("sh").args(["-c", "sleep 30 & wait"]).current_dir(&p).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let f = Finish { merge: true, mine: vec![shell.id()], ..end(&r, &p) };
        let d = ok(Job::Finish(f));
        let Some(Next::CloseThen(at, rest)) = d.next else { panic!("{:?}", d.next) };
        assert!(at == p && p.exists() && d.undo.is_none() && d.text.is_empty());
        for pid in programs().into_iter().filter(|(_, c)| c.starts_with(&p)).map(|x| x.0) {
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        }
        shell.wait().unwrap();
        let d = ok(*rest);
        assert_eq!(d.text, "Merged x into main and removed repo-x");
        assert!(!p.exists());
    }

    /// Several at once, with their branches and others; one that can't go doesn't stop the rest, and Undo brings back
    /// all that went. A folder deleted by hand is only forgotten.
    #[test]
    fn a_clean_up_of_several() {
        let r = Repo::new("clean");
        let all: Vec<PathBuf> = ["a", "b", "c", "gone"].iter().map(|n| tree(&r, n, &format!("{n}.new"))).collect();
        std::fs::write(all[1].join("a.txt"), "edited").unwrap();
        std::fs::remove_dir_all(&all[3]).unwrap();
        r.sh("git branch merged");
        let s = see(&r);
        assert!(s.tree(&all[3]).unwrap().gone && s.tree(&all[3]).unwrap().idle(now()));
        let f = |p: &PathBuf, del: bool| Finish { delete_branch: del, bytes: 5 << 20, ..end(&r, p) };
        let d = go(Job::CleanUp { root: all[0].clone(), trees: vec![f(&all[0], true), f(&all[1], true), f(&all[2], false), f(&all[3], false)], branches: vec!["merged".into()] });
        assert!(d.failed && d.text.starts_with("Removed 3 worktrees and 2 branches, 15.0 MB.\nrepo-b stays"), "{}", d.text);
        assert_eq!(r.sh("git branch --format='%(refname:short)'"), "b\nc\ngone\nmain");
        assert_eq!(r.sh("git worktree list | wc -l"), "2");
        let b = back(&d);
        assert!(!b.failed, "{}", b.text);
        assert!(all.iter().all(|p| p.join("a.txt").exists()));
        assert_eq!(r.sh("git branch --format='%(refname:short)'"), "a\nb\nc\ngone\nmain\nmerged");
    }

    #[test]
    fn deleting_and_switching_branches() {
        let r = Repo::new("branches");
        r.sh("git switch -q -c x && git commit -q --allow-empty -m only && git switch -q main");
        let d = ok(Job::DeleteBranch { root: r.root(), name: "x".into() });
        assert!(r.sh("git branch --list x").is_empty());
        assert_eq!(back(&d).text, "x is back");
        assert_eq!(r.sh("git log -1 --format=%s x"), "only");
        assert!(go(Job::DeleteBranch { root: r.root(), name: "main".into() }).failed);
        assert_eq!(ok(Job::Switch { root: r.root(), branch: "x".into() }).text, "repo is on x now (it was on main)");
        r.sh("git switch -q main && git branch y && echo on-y > y.txt && git add . && git commit -qm y && echo mine > y.txt");
        assert!(go(Job::Switch { root: r.root(), branch: "y".into() }).failed && r.read("y.txt") == "mine\n");
    }

    /// The last pane in a worktree closed: what it leaves. Nothing for the repository's own folder.
    #[test]
    fn what_a_closed_pane_leaves() {
        let r = Repo::new("left");
        let p = tree(&r, "x", "x.txt");
        std::fs::create_dir(p.join("sub")).unwrap();
        let (repo, t) = left_behind(&p.join("sub")).unwrap();
        assert!(t.path == p && repo.branch("x").unwrap().standing("main") == "1 commit not in main");
        assert!(left_behind(&r.root()).is_none() && left_behind(&r.0).is_none());
    }

    /// Looking runs nothing a repository brings: not its merge program, not when its attributes name it for every file.
    #[test]
    fn looking_runs_no_program_of_the_repository() {
        let r = Repo::new("hostile");
        let mark = r.0.join("ran");
        r.sh(&format!("git config merge.evil.driver 'touch {0}; true' && git config core.fsmonitor 'touch {0}' && git config filter.evil.clean 'touch {0}; cat' && echo '* merge=evil filter=evil' > .git/info/attributes", mark.display()));
        r.sh("git switch -q -c x && echo x >> a.txt && git commit -qam x && git switch -q main && echo y >> a.txt && git commit -qam y");
        let _ = std::fs::remove_file(&mark);
        let s = see(&r);
        assert!(!s.branch("x").unwrap().landed);
        assert!(!mark.exists(), "looking at the repository ran its program");
        assert!(left_behind(&r.root()).is_none() && !mark.exists());
    }
}
