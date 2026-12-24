//! The projects the window's panes work in: a checkout each (a worktree is one of its own), in the order they were first seen,
//! which never changes by itself, those of one repository together. A folder outside any repository belongs to the user's home,
//! or to the first folder of its path. Where a folder belongs is read on the UI thread (two small files, at most every 2 s for
//! each); what isn't committed is counted by a thread, `s-term-projects`, while the window draws: `Projects::list` and `info`
//! have its last count.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A project some pane works in, or one that was asked about (`Projects::also`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    /// The checkout's folder.
    pub root: PathBuf,
    /// The repository's folder name (a worktree goes by its repository's), "Home", or a folder outside both ("/etc").
    pub name: String,
    /// None outside a repository.
    pub branch: Option<String>,
    /// Whether git has said what isn't committed. Until then (or when it can't) nobody may call it clean.
    pub counted: bool,
    /// The files that aren't committed, and the lines added and removed in them.
    pub changed: usize,
    pub adds: u32,
    pub dels: u32,
}

/// Where a folder belongs.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub root: PathBuf,
    pub name: String,
    pub branch: Option<String>,
    /// It is in a repository.
    pub repo: bool,
    /// The repository's main folder: worktrees of one repository share it.
    pub family: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Count {
    changed: usize,
    adds: u32,
    dels: u32,
}

/// How long where a folder belongs is trusted before it is read again.
const PLACE_FOR: Duration = Duration::from_secs(2);
/// How often an open project is counted again (and never more than a twentieth of the time), and one only asked about.
const OPEN_EVERY: Duration = Duration::from_millis(2500);
const ALSO_EVERY: Duration = Duration::from_secs(60);
/// Without a frame for this long nobody looks: nothing is counted.
const SEEN_FOR: Duration = Duration::from_secs(4);

#[derive(Default)]
struct Shared {
    open: Vec<PathBuf>,
    also: Vec<PathBuf>,
    /// What was counted, when, and how long it took.
    counts: HashMap<PathBuf, (Option<Count>, Instant, Duration)>,
    drawn: Option<Instant>,
    stop: bool,
}

pub struct Projects {
    places: HashMap<PathBuf, (Place, Instant)>,
    /// Every project seen since the window opened, with its family: one that is left and opened again is back in its place.
    order: Vec<(PathBuf, PathBuf)>,
    list: Arc<Vec<Project>>,
    also: Vec<PathBuf>,
    shared: Arc<(Mutex<Shared>, Condvar)>,
    /// Screenshot mode's samples, instead of counting.
    pub demo: Option<Vec<Project>>,
}

impl Projects {
    pub fn new(ctx: egui::Context) -> Self {
        let shared: Arc<(Mutex<Shared>, Condvar)> = Arc::default();
        let theirs = shared.clone();
        let _ = std::thread::Builder::new().name("s-term-projects".into()).spawn(move || count_all(&theirs, &ctx));
        Self { places: HashMap::new(), order: Vec::new(), list: Arc::default(), also: Vec::new(), shared, demo: None }
    }

    /// Where `dir` belongs.
    pub fn place(&mut self, dir: &Path) -> Place {
        if let Some((p, at)) = self.places.get(dir) {
            if at.elapsed() < PLACE_FOR {
                return p.clone();
            }
        }
        let p = place_of(dir, std::env::var_os("HOME").map(PathBuf::from).as_deref());
        self.places.retain(|_, (_, at)| at.elapsed() < PLACE_FOR * 30);
        self.places.insert(dir.to_path_buf(), (p.clone(), Instant::now()));
        p
    }

    /// The order another window had them in, for one that takes its panes over.
    pub fn begin_with(&mut self, roots: &[PathBuf]) {
        for root in roots {
            let p = self.place(root);
            if p.root == *root {
                settle(&mut self.order, &p.root, &p.family);
            }
        }
    }

    /// Once a frame: the places the panes work in, in the roster's order of panes.
    pub fn set_open(&mut self, places: &[Place]) {
        for p in places {
            settle(&mut self.order, &p.root, &p.family);
        }
        let mut open: Vec<PathBuf> = Vec::new();
        for (root, _) in &self.order {
            if places.iter().any(|p| p.root == *root) {
                open.push(root.clone());
            }
        }
        let (lock, wake) = &*self.shared;
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        let list: Vec<Project> = open.iter().filter_map(|root| {
            let p = places.iter().find(|p| p.root == *root)?;
            let known = s.counts.get(root).and_then(|c| c.0);
            let c = known.unwrap_or_default();
            Some(Project { root: root.clone(), name: p.name.clone(), branch: p.branch.clone(), counted: known.is_some(), changed: c.changed, adds: c.adds, dels: c.dels })
        }).collect();
        let list = self.demo.clone().unwrap_or(list);
        if *self.list != list {
            self.list = Arc::new(list);
        }
        s.drawn = Some(Instant::now());
        let repos: Vec<PathBuf> = open.into_iter().filter(|r| places.iter().any(|p| p.repo && p.root == *r)).collect();
        if s.open != repos || s.also != self.also {
            (s.open, s.also) = (repos, self.also.clone());
            wake.notify_one();
        }
    }

    /// The open projects, in the roster's order.
    pub fn list(&self) -> Arc<Vec<Project>> {
        self.list.clone()
    }

    /// Reads these folders' projects too (recent ones, for a list of them), about once a minute.
    pub fn also(&mut self, folders: Vec<PathBuf>) {
        let mut roots: Vec<PathBuf> = Vec::new();
        for f in &folders {
            let p = self.place(f);
            if p.repo && !roots.contains(&p.root) {
                roots.push(p.root);
            }
        }
        self.also = roots;
    }

    /// What is known of the project `folder` is in: an open one, or one asked about with `also`. Its count is 0 until it was read.
    pub fn info(&self, folder: &Path) -> Option<Project> {
        if let Some(p) = self.list.iter().find(|p| p.root == folder) {
            return Some(p.clone());
        }
        let p = match self.places.get(folder) {
            Some((p, _)) => p.clone(),
            None => place_of(folder, std::env::var_os("HOME").map(PathBuf::from).as_deref()),
        };
        let s = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        let c = s.counts.get(&p.root).or_else(|| s.counts.get(folder)).and_then(|c| c.0);
        let (counted, c) = (c.is_some(), c.unwrap_or_default());
        Some(Project { root: p.root, name: p.name, branch: p.branch, counted, changed: c.changed, adds: c.adds, dels: c.dels })
    }

    /// The side panel's count of the project it shows, which is fresher: the two never disagree on screen.
    pub fn counted(&mut self, root: &Path, changed: usize, adds: u32, dels: u32) {
        let mut s = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        let took = s.counts.get(root).map_or(Duration::ZERO, |c| c.2);
        s.counts.insert(root.to_path_buf(), (Some(Count { changed, adds, dels }), Instant::now(), took));
    }
}

impl Drop for Projects {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
        self.shared.1.notify_one();
    }
}

/// Gives a project its place among `order`: where it was, else after the last one of its repository, else at the end.
fn settle(order: &mut Vec<(PathBuf, PathBuf)>, root: &Path, family: &Path) {
    if order.iter().any(|(r, _)| r == root) {
        return;
    }
    let at = order.iter().rposition(|(_, f)| f == family).map_or(order.len(), |i| i + 1);
    order.insert(at, (root.to_path_buf(), family.to_path_buf()));
}

/// Counts what is due, for as long as someone looks.
fn count_all(shared: &(Mutex<Shared>, Condvar), ctx: &egui::Context) {
    let (lock, wake) = shared;
    loop {
        let s = lock.lock().unwrap_or_else(|e| e.into_inner());
        if s.stop {
            return;
        }
        let looked = s.drawn.is_some_and(|t| t.elapsed() < SEEN_FOR);
        let due = |s: &Shared, r: &PathBuf, every: Duration| s.counts.get(r).is_none_or(|(_, at, took)| at.elapsed() > every.max(*took * 20));
        let next = looked.then(|| s.open.iter().find(|r| due(&s, r, OPEN_EVERY)).or_else(|| s.also.iter().find(|r| due(&s, r, ALSO_EVERY))).cloned()).flatten();
        let Some(root) = next else {
            // (Also so that a missed wake costs half a second at most.)
            drop(wake.wait_timeout(s, Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()));
            continue;
        };
        drop(s);
        let began = Instant::now();
        let count = count(&root);
        let mut s = lock.lock().unwrap_or_else(|e| e.into_inner());
        let new = s.counts.get(&root).is_none_or(|c| c.0 != count);
        s.counts.insert(root, (count, Instant::now(), began.elapsed()));
        drop(s);
        if new {
            ctx.request_repaint();
        }
    }
}

/// The files that aren't committed in the checkout at `root`, as Review counts them, and their lines. None: no repository.
fn count(root: &Path) -> Option<Count> {
    if !root.join(".git").exists() {
        return None;
    }
    let raw = crate::git::git(root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])?;
    let changed = entries(&crate::git::nul_split(&raw));
    let (adds, dels) = if changed == 0 { (0, 0) } else { crate::git::git(root, &["diff", "--shortstat", "HEAD"]).map_or((0, 0), |o| shortstat(&String::from_utf8_lossy(&o))) };
    Some(Count { changed, adds, dels })
}

/// How many files `git status -z` names: a renamed one is told in two parts.
fn entries(parts: &[String]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i < parts.len() {
        if parts[i].len() > 3 {
            n += 1;
            if parts[i].as_bytes()[..2].iter().any(|b| matches!(b, b'R' | b'C')) {
                i += 1;
            }
        }
        i += 1;
    }
    n
}

/// "3 files changed, 12 insertions(+), 4 deletions(-)": 12 and 4.
fn shortstat(s: &str) -> (u32, u32) {
    let of = |what: &str| s.split(',').find(|p| p.contains(what)).and_then(|p| p.split_whitespace().next()?.parse().ok()).unwrap_or(0);
    (of("insertion"), of("deletion"))
}

/// Where `dir` belongs: the checkout it is in, named after its repository, with the branch checked out (a short hash when
/// detached); else home; else the first folder of its path. A worktree's `.git` is a file naming its own git folder
/// (`<repo>/.git/worktrees/<name>`), whose HEAD is the worktree's.
pub fn place_of(dir: &Path, home: Option<&Path>) -> Place {
    if let Some(p) = repo_of(dir) {
        return p;
    }
    let plain = |root: PathBuf, name: String| Place { family: root.clone(), root, name, branch: None, repo: false };
    match home.filter(|h| dir.starts_with(h)) {
        Some(h) => plain(h.to_path_buf(), "Home".into()),
        None => {
            let root: PathBuf = dir.components().take(2).collect();
            let name = root.display().to_string();
            plain(root, name)
        }
    }
}

fn repo_of(dir: &Path) -> Option<Place> {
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
    let main = main.unwrap_or(root);
    // (`gitdir: ../app/.git/…` leaves the `..` in the path: the same folder must read the same from each worktree.)
    let family = std::fs::canonicalize(main).unwrap_or_else(|_| main.to_path_buf());
    Some(Place { name: family.file_name()?.to_string_lossy().into_owned(), root: root.to_path_buf(), branch, repo: true, family })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_belongs_to_its_checkout_else_to_home() {
        let base = std::env::temp_dir().join(format!("s-term-projects-{}", std::process::id()));
        let repo = base.join("app");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src/deep")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/fix-meter\n").unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        let repo = base.join("app");
        let read = |d: &Path| {
            let p = place_of(d, Some(&base));
            (p.root, p.name, p.branch, p.family)
        };
        assert_eq!(read(&repo.join("src/deep")), (repo.clone(), "app".into(), Some("fix-meter".into()), repo.clone()));
        // Detached.
        std::fs::write(repo.join(".git/HEAD"), "3f9a46b0c1d2e3f4a5b6c7d8e9f00112233445566\n").unwrap();
        assert_eq!(read(&repo).2, Some("3f9a46b".into()));
        // A worktree: `.git` is a file naming its git folder, relative or not. It is a project of its own, of the same family.
        let wt = base.join("wt-x");
        std::fs::create_dir_all(repo.join(".git/worktrees/wt-x")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(repo.join(".git/worktrees/wt-x/HEAD"), "ref: refs/heads/night-x\n").unwrap();
        for dir in [repo.join(".git/worktrees/wt-x").display().to_string(), "../app/.git/worktrees/wt-x".into()] {
            std::fs::write(wt.join(".git"), format!("gitdir: {dir}\n")).unwrap();
            assert_eq!(read(&wt), (wt.clone(), "app".into(), Some("night-x".into()), repo.clone()));
        }
        // Outside any repository: home, or the first folder of its path.
        std::fs::create_dir_all(base.join("notes/may")).unwrap();
        assert_eq!(read(&base.join("notes/may")), (base.clone(), "Home".into(), None, base.clone()));
        let etc = place_of(Path::new("/etc/dnf/x"), Some(&base));
        assert_eq!((etc.root, etc.name.as_str(), etc.repo), (PathBuf::from("/etc"), "/etc", false));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn projects_keep_their_places_and_a_repositorys_stand_together() {
        let mut order = Vec::new();
        let p = PathBuf::from;
        for (root, family) in [("/a", "/a"), ("/b", "/b"), ("/a-fix", "/a"), ("/c", "/c"), ("/a", "/a"), ("/a-two", "/a")] {
            settle(&mut order, &p(root), &p(family));
        }
        let roots: Vec<String> = order.iter().map(|(r, _)| r.display().to_string()).collect();
        assert_eq!(roots, ["/a", "/a-fix", "/a-two", "/b", "/c"]);
    }

    #[test]
    fn what_isnt_committed_is_counted_as_git_says() {
        let parts = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(entries(&parts(&[" M a.rs", "R  new.rs", "old.rs", "?? x y.txt", ""])), 3);
        assert_eq!(shortstat(" 3 files changed, 12 insertions(+), 4 deletions(-)\n"), (12, 4));
        assert_eq!((shortstat(" 1 file changed, 1 deletion(-)\n"), shortstat("")), ((0, 1), (0, 0)));
    }

    #[test]
    fn a_checkouts_count_is_its_uncommitted_files() {
        let r = crate::git::tests::Repo::new("projects-count");
        r.write("a.txt", "one\ntwo\n");
        r.sh("git add . && git commit -qm first");
        assert_eq!(count(&r.root()), Some(Count::default()));
        r.write("a.txt", "one\nthree\nfour\n");
        r.write("new/b.txt", "x\n");
        assert_eq!(count(&r.root()), Some(Count { changed: 2, adds: 2, dels: 1 }));
    }

    #[test]
    fn a_project_nobody_counted_is_not_called_clean() {
        let r = crate::git::tests::Repo::new("projects-known");
        let mut all = Projects::new(egui::Context::default());
        let place = all.place(&r.root());
        all.set_open(std::slice::from_ref(&place));
        assert!(!all.list()[0].counted && !all.info(&r.root()).unwrap().counted);
        all.counted(&r.root(), 0, 0, 0);
        all.set_open(std::slice::from_ref(&place));
        assert!(all.list()[0].counted && all.info(&r.root()).unwrap().counted);
    }
}
