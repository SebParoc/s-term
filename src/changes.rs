//! What Source control does to the focused pane's repository when the user clicks: stage, commit, push, pull, and
//! stage or throw away a file's changes or one part of them. What is thrown away can be had back with Undo.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::files::Done;
use crate::git::{self, act, act_with, git_env, line};

/// Which half of a file's changes: what the next commit takes, or what it doesn't yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Staged,
    Unstaged,
}

/// What a commit takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Which {
    Staged,
    All,
    /// These files, whatever else is staged (from the root; a renamed one with its old name).
    Only(Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Stage,
    Unstage,
    Discard,
}

/// One part of a file's diff, as the viewer shows it: its `@@` line and what follows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub side: Side,
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Stage { root: PathBuf, paths: Vec<String>, on: bool },
    Commit { root: PathBuf, message: String, which: Which },
    Push { root: PathBuf },
    Pull { root: PathBuf },
    Fetch { root: PathBuf },
    /// Puts files git knows back as they were last staged or committed.
    Discard { root: PathBuf, paths: Vec<String> },
    Hunk { root: PathBuf, rel: String, hunk: Hunk, how: How },
    Undo(Undo),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undo {
    /// Back to the commit before, with its changes as they were. The message is for the box it was typed in.
    Commit { root: PathBuf, was: Option<String>, now: String, index: Option<String>, message: String },
    Files { root: PathBuf, files: Vec<Was> },
    /// Puts back a part of a file's changes.
    Patch { root: PathBuf, patch: Vec<u8> },
}

/// A file before its changes were thrown away, and after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Was {
    rel: String,
    was: Held,
    now: Held,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Held {
    Nothing,
    File(Vec<u8>, u32),
    Link(PathBuf),
}

/// More than this isn't kept for Undo, so it isn't thrown away either.
const MAX_HELD: u64 = 64 << 20;

/// Names are names, not patterns.
const LITERAL: [(&str, &str); 1] = [("GIT_LITERAL_PATHSPECS", "1")];

fn act_on(root: &Path, args: &[&str], paths: &[String], input: Option<&[u8]>) -> Result<String, String> {
    let mut all = args.to_vec();
    if !paths.is_empty() {
        all.push("--");
        all.extend(paths.iter().map(String::as_str));
    }
    act_with(root, &all, &LITERAL.map(|(k, v)| (k, v.as_ref())), input)
}

pub fn run(job: Job, say: &dyn Fn(String)) -> Done {
    let res = match job {
        Job::Stage { root, paths, on } => stage(&root, &paths, on).map(|()| Done::default()),
        Job::Commit { root, message, which } => {
            say("Committing…".into());
            commit(&root, &message, &which)
        }
        Job::Push { root } => {
            say("Pushing…".into());
            push(&root)
        }
        Job::Pull { root } => {
            say("Pulling…".into());
            pull(&root)
        }
        Job::Fetch { root } => {
            say("Looking at the remote…".into());
            act(&root, &["fetch", "--prune"]).map(|_| Done { text: "The remote's branches are up to date here".into(), ..Default::default() })
        }
        Job::Discard { root, paths } => discard(&root, &paths),
        Job::Hunk { root, rel, hunk, how } => part(&root, &rel, &hunk, how),
        Job::Undo(u) => undo(u),
    };
    res.unwrap_or_else(|e| Done { text: e, failed: true, ..Default::default() })
}

fn head(root: &Path) -> Option<String> {
    line(root, &["rev-parse", "--verify", "-q", "HEAD"])
}

fn stage(root: &Path, paths: &[String], on: bool) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    if on {
        return add(root, paths);
    }
    let args: &[&str] = if head(root).is_some() { &["reset", "-q", "HEAD"] } else { &["rm", "-r", "-q", "--cached"] };
    act_on(root, args, paths, None).map(drop)
}

/// Stages `paths`. The old name of a file whose renaming is staged already is in neither the folder nor the index, which
/// `git add` takes for a mistake.
fn add(root: &Path, paths: &[String]) -> Result<(), String> {
    let mut args = vec!["ls-files", "-z", "--"];
    args.extend(paths.iter().map(String::as_str));
    let known = git_env(root, &LITERAL.map(|(k, v)| (k, v.into())), &args).map(|o| git::nul_split(&o)).unwrap_or_default();
    let there: Vec<String> = paths.iter().filter(|p| root.join(p).symlink_metadata().is_ok() || known.contains(p)).cloned().collect();
    if there.is_empty() { Ok(()) } else { act_on(root, &["add", "-A"], &there, None).map(drop) }
}

fn commit(root: &Path, message: &str, which: &Which) -> Result<Done, String> {
    if message.trim().is_empty() {
        return Err("Write a message first".into());
    }
    let was = head(root);
    // What is staged now, to go back to if the commit fails (a hook says no) or is undone.
    let index = act(root, &["write-tree"]).ok().filter(|t| t.len() >= 40 && t.bytes().all(|b| b.is_ascii_hexdigit()));
    let res = match which {
        Which::Staged => act_on(root, &["commit", "-F", "-"], &[], Some(message.as_bytes())),
        Which::All => act(root, &["add", "-A"]).and_then(|_| act_on(root, &["commit", "-F", "-"], &[], Some(message.as_bytes()))),
        Which::Only(paths) if paths.is_empty() => Err("No files to commit".into()),
        Which::Only(paths) => add(root, paths).and_then(|()| act_on(root, &["commit", "-F", "-", "--only"], paths, Some(message.as_bytes()))),
    };
    if let Err(e) = res {
        if let Some(t) = index.filter(|_| head(root) == was) {
            let _ = act(root, &["read-tree", &t]);
        }
        return Err(e);
    }
    let now = head(root).ok_or("git made no commit")?;
    let subject = message.trim().lines().next().unwrap_or("");
    let text = format!("Committed {}: {subject}", &now[..7.min(now.len())]);
    let undo = Undo::Commit { root: root.into(), was, now, index, message: message.into() };
    Ok(Done { text, undo: Some(crate::files::Undo::Change(undo)), ..Default::default() })
}

fn branch(root: &Path) -> Result<String, String> {
    line(root, &["symbolic-ref", "-q", "--short", "HEAD"]).ok_or_else(|| "No branch is checked out here".into())
}

fn push(root: &Path) -> Result<Done, String> {
    let b = branch(root)?;
    let up = line(root, &["rev-parse", "--abbrev-ref", "-q", "@{upstream}"]);
    let text = match up {
        Some(up) => {
            let n = line(root, &["rev-list", "--count", "@{upstream}..HEAD"]).and_then(|n| n.parse().ok()).unwrap_or(0);
            act(root, &["push"])?;
            format!("Pushed {} to {up}", crate::worktrees::plural(n, "commit"))
        }
        None => {
            let remotes = act(root, &["remote"])?;
            let to = remotes.lines().find(|r| *r == "origin").or(remotes.lines().next()).ok_or("This repository has no remote to push to")?;
            act(root, &["push", "-u", to, &format!("refs/heads/{b}:refs/heads/{b}")])?;
            format!("Published {b} on {to}")
        }
    };
    Ok(Done { text, ..Default::default() })
}

fn pull(root: &Path) -> Result<Done, String> {
    let was = head(root);
    act(root, &["pull", "--ff-only"]).map_err(|e| if e.contains("ast-forward") { "This branch and the remote's both have new commits: merge or rebase them in the terminal".into() } else { e })?;
    let n = was.and_then(|w| line(root, &["rev-list", "--count", &format!("{w}..HEAD")])).and_then(|n| n.parse().ok()).unwrap_or(0);
    Ok(Done { text: if n == 0 { "Nothing new to pull".into() } else { format!("Pulled {}", crate::worktrees::plural(n, "commit")) }, ..Default::default() })
}

fn hold(p: &Path) -> Result<Held, String> {
    let m = match p.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Held::Nothing),
        Err(e) => return Err(e.to_string()),
    };
    if m.is_symlink() {
        return std::fs::read_link(p).map(Held::Link).map_err(|e| e.to_string());
    }
    if !m.is_file() || m.len() > MAX_HELD {
        return Err("too large to be had back with Undo, so it stays. Use git restore in the terminal".into());
    }
    Ok(Held::File(std::fs::read(p).map_err(|e| e.to_string())?, m.permissions().mode()))
}

fn put(p: &Path, held: &Held) -> std::io::Result<()> {
    if p.symlink_metadata().is_ok() {
        std::fs::remove_file(p)?;
    }
    match held {
        Held::Nothing => Ok(()),
        Held::Link(to) => std::os::unix::fs::symlink(to, p),
        Held::File(bytes, mode) => {
            std::fs::write(p, bytes)?;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(*mode))
        }
    }
}

fn discard(root: &Path, paths: &[String]) -> Result<Done, String> {
    let held: Vec<(String, Held)> = paths.iter().map(|r| hold(&root.join(r)).map(|h| (r.clone(), h)).map_err(|e| format!("{r}: {e}"))).collect::<Result<_, _>>()?;
    act_on(root, &["restore"], paths, None)?;
    let files: Vec<Was> = held.into_iter().filter_map(|(rel, was)| Some(Was { now: hold(&root.join(&rel)).ok()?, rel, was })).collect();
    let text = match paths {
        [p] => format!("Threw away the changes in {}", name(p)),
        p => format!("Threw away the changes in {} files", p.len()),
    };
    Ok(Done { text, undo: Some(crate::files::Undo::Change(Undo::Files { root: root.into(), files })), ..Default::default() })
}

fn name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// A file's changes on one side, as git prints them.
pub fn diff(root: &Path, rel: &str, side: Side) -> Option<Vec<u8>> {
    let mut args = vec!["diff", "--no-color", "-U3", "--src-prefix=a/", "--dst-prefix=b/"];
    args.extend((side == Side::Staged).then_some("--cached"));
    args.extend(["--", rel]);
    git_env(root, &LITERAL.map(|(k, v)| (k, v.into())), &args)
}

/// A line of a diff as the viewer holds it.
pub fn shown(line: &[u8]) -> String {
    let l = line.strip_suffix(b"\n").unwrap_or(line);
    String::from_utf8_lossy(l.strip_suffix(b"\r").unwrap_or(l)).replace('\t', "    ")
}

/// The patch of the one part of `diff` that the viewer shows as `lines`.
fn cut(diff: &[u8], lines: &[String]) -> Option<Vec<u8>> {
    let all: Vec<&[u8]> = diff.split_inclusive(|&b| b == b'\n').collect();
    let starts: Vec<usize> = (0..all.len()).filter(|&i| all[i].starts_with(b"@@ ")).collect();
    let i = starts.iter().position(|&s| {
        let end = starts.iter().copied().find(|&e| e > s).unwrap_or(all.len());
        end - s == lines.len() && all[s..end].iter().zip(lines).all(|(a, b)| shown(a) == *b)
    })?;
    let (head, end) = (starts[0], starts.get(i + 1).copied().unwrap_or(all.len()));
    Some([&all[..head], &all[starts[i]..end]].concat().concat())
}

fn part(root: &Path, rel: &str, hunk: &Hunk, how: How) -> Result<Done, String> {
    let moved = || format!("{} changed meanwhile: look at it again", name(rel));
    let now = diff(root, rel, hunk.side).ok_or("git can't read that file's changes")?;
    let patch = cut(&now, &hunk.lines).ok_or_else(moved)?;
    let args: &[&str] = match how {
        How::Stage => &["apply", "--whitespace=nowarn", "--cached", "-"],
        How::Unstage => &["apply", "--whitespace=nowarn", "--cached", "-R", "-"],
        How::Discard => &["apply", "--whitespace=nowarn", "-R", "-"],
    };
    act_with(root, args, &[], Some(&patch)).map_err(|_| moved())?;
    Ok(match how {
        How::Discard => Done { text: format!("Threw away one part of {}", name(rel)), undo: Some(crate::files::Undo::Change(Undo::Patch { root: root.into(), patch })), ..Default::default() },
        _ => Done::default(),
    })
}

fn undo(u: Undo) -> Result<Done, String> {
    match u {
        Undo::Commit { root, was, now, index, .. } => {
            if head(&root).as_ref() != Some(&now) {
                return Err("There are newer commits, so this one stays".into());
            }
            let pushed = git::git(&root, &["for-each-ref", "--count=1", "--contains", &now, "refs/remotes"]).is_some_and(|o| !o.is_empty());
            if pushed {
                return Err("It was pushed already, so it stays. `git revert` takes it back with a new commit".into());
            }
            match &was {
                Some(w) => act(&root, &["reset", "--soft", w])?,
                None => act(&root, &["update-ref", "-d", "HEAD"])?,
            };
            if let Some(t) = index {
                act(&root, &["read-tree", &t])?;
            }
            Ok(Done { text: "The commit is undone; its changes are still here".into(), ..Default::default() })
        }
        Undo::Files { root, files } => {
            let mut errors = vec![];
            for f in &files {
                let p = root.join(&f.rel);
                if hold(&p).as_ref() != Ok(&f.now) {
                    errors.push(format!("{} changed since, so it stays as it is", name(&f.rel)));
                } else if let Err(e) = put(&p, &f.was) {
                    errors.push(format!("{}: {e}", name(&f.rel)));
                }
            }
            if errors.is_empty() { Ok(Done { text: "The changes are back".into(), ..Default::default() }) } else { Err(errors.join("\n")) }
        }
        Undo::Patch { root, patch } => {
            act_with(&root, &["apply", "--whitespace=nowarn", "-"], &[], Some(&patch)).map_err(|_| "That place in the file changed since, so it can't be put back".to_string())?;
            Ok(Done { text: "The changes are back".into(), ..Default::default() })
        }
    }
}

/// A comment on lines of a file, as it is sent to the agent that works on it: where, the lines, and what to do.
pub fn comment(rel: &str, (first, last): (u32, u32), lines: &[String], text: &str) -> String {
    const MAX: usize = 40;
    let at = match (first, last) {
        (0, _) | (_, 0) => String::new(),
        (a, b) if a == b => format!(", line {a}"),
        (a, b) => format!(", lines {}-{}", a.min(b), a.max(b)),
    };
    let mut quoted = lines.iter().take(MAX).map(|l| format!("> {l}\n")).collect::<String>();
    if lines.len() > MAX {
        quoted += &format!("> … ({} more lines)\n", lines.len() - MAX);
    }
    format!("About {rel}{at}:\n{quoted}\n{}", text.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::Repo;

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
            Some(crate::files::Undo::Change(u)) => go(Job::Undo(u)),
            u => panic!("no undo: {u:?}"),
        }
    }

    fn message(r: &Repo, which: Which) -> Done {
        go(Job::Commit { root: r.root(), message: "Second\n\nwhy".into(), which })
    }

    /// A commit takes what it says: what is staged, all there is, or one agent's files and nothing of the other's, even
    /// what that one has staged. Undo leaves the files and what was staged as they were.
    #[test]
    fn a_commit_takes_what_it_says_and_can_be_undone() {
        let r = Repo::new("commit");
        r.write("b.txt", "b\n");
        r.write("c [1].txt", "c\n");
        r.write("a.txt", "changed\n");
        r.sh("git add b.txt");
        let before = r.sh("git status --porcelain");
        let d = message(&r, Which::Staged);
        assert!(!d.failed && d.text.ends_with(": Second"), "{}", d.text);
        assert_eq!(r.sh("git show --format=%B --name-only HEAD"), "Second\n\nwhy\n\n\nb.txt");
        assert!(!back(&d).failed);
        assert_eq!(r.sh("git status --porcelain"), before);

        let d = message(&r, Which::Only(vec!["c [1].txt".into(), "a.txt".into()]));
        assert_eq!(r.sh("git show --format= --name-only HEAD"), "a.txt\nc [1].txt", "{}", d.text);
        assert_eq!(r.sh("git status --porcelain"), "A  b.txt", "the other agent's file is still staged");
        assert!(!back(&d).failed);
        assert_eq!(r.sh("git status --porcelain"), before);

        let d = message(&r, Which::All);
        assert_eq!(r.sh("git show --format= --name-only HEAD").lines().count(), 3);
        assert_eq!(r.sh("git status --porcelain"), "");
        r.sh("git commit -q --allow-empty -m third");
        assert!(back(&d).failed, "a commit under another one stays");
        assert!(go(Job::Commit { root: r.root(), message: "  ".into(), which: Which::All }).failed);
    }

    /// A renamed file goes with its old name, and a commit a hook refuses leaves nothing staged that wasn't.
    #[test]
    fn a_refused_commit_leaves_the_index_alone() {
        let r = Repo::new("refused");
        r.sh("git mv a.txt z.txt");
        r.write("new.txt", "n\n");
        r.write(".git/hooks/pre-commit", "#!/bin/sh\necho 'fix the tests'\nexit 1\n");
        r.sh("chmod +x .git/hooks/pre-commit");
        let before = r.sh("git status --porcelain");
        for which in [Which::All, Which::Staged, Which::Only(vec!["new.txt".into()])] {
            let d = message(&r, which);
            assert_eq!((d.failed, d.text.as_str()), (true, "fix the tests"));
            assert_eq!(r.sh("git status --porcelain"), before);
        }
        r.sh("rm .git/hooks/pre-commit");
        let d = message(&r, Which::Only(vec!["z.txt".into(), "a.txt".into()]));
        assert_eq!(r.sh("git show --format= --name-status -M HEAD"), "R100\ta.txt\tz.txt", "{}", d.text);
        assert_eq!(r.sh("git status --porcelain"), "?? new.txt");
    }

    /// The first commit of all, and taking a file out of it again.
    #[test]
    fn a_repository_without_commits() {
        let r = Repo::new("fresh");
        r.sh("rm -rf .git && git init -q -b main . && git config user.name T && git config user.email t@example.com");
        ok(Job::Stage { root: r.root(), paths: vec!["a.txt".into()], on: true });
        assert_eq!(r.sh("git status --porcelain"), "A  a.txt");
        ok(Job::Stage { root: r.root(), paths: vec!["a.txt".into()], on: false });
        assert_eq!(r.sh("git status --porcelain"), "?? a.txt");
        let d = message(&r, Which::All);
        assert!(!d.failed, "{}", d.text);
        assert!(!back(&d).failed);
        assert_eq!((r.sh("git status --porcelain").as_str(), r.read("a.txt").lines().count()), ("?? a.txt", 10));
    }

    fn hunks(r: &Repo, rel: &str, side: Side) -> Vec<Hunk> {
        let d = diff(&r.root(), rel, side).unwrap();
        let lines: Vec<String> = d.split_inclusive(|&b| b == b'\n').map(shown).collect();
        let starts: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].starts_with("@@ ")).collect();
        starts.iter().enumerate().map(|(n, &s)| Hunk { side, lines: lines[s..starts.get(n + 1).copied().unwrap_or(lines.len())].to_vec() }).collect()
    }

    /// Two changes far apart in one file: each can be staged, taken back and thrown away without the other, with the
    /// line ends, tabs and bytes that aren't text as they are.
    #[test]
    fn one_part_of_a_file_at_a_time() {
        let r = Repo::new("hunks");
        let text = |a: &str, b: &str| format!("{a}\r\n{}{b}", (1..20).map(|i| format!("\tline {i}\r\n")).collect::<String>()).into_bytes();
        let bad = |mut v: Vec<u8>| {
            v.extend(b"\xff\xfe end");
            v
        };
        let p = r.root().join("t [x].txt");
        std::fs::write(&p, bad(text("one", "two"))).unwrap();
        r.sh("git add . && git commit -qm t");
        let edited = bad(text("ONE", "TWO\t"));
        std::fs::write(&p, &edited).unwrap();
        let (root, rel) = (r.root(), "t [x].txt".to_string());
        let all = hunks(&r, &rel, Side::Unstaged);
        assert_eq!(all.len(), 2);
        let on = |h: &Hunk, how| Job::Hunk { root: root.clone(), rel: rel.clone(), hunk: h.clone(), how };

        ok(on(&all[1], How::Stage));
        assert_eq!((hunks(&r, &rel, Side::Staged).len(), hunks(&r, &rel, Side::Unstaged).len()), (1, 1));
        assert!(go(on(&all[1], How::Stage)).failed, "it isn't there any more");
        ok(on(&hunks(&r, &rel, Side::Staged)[0], How::Unstage));
        assert_eq!(hunks(&r, &rel, Side::Staged).len(), 0);
        assert_eq!(std::fs::read(&p).unwrap(), edited, "staging leaves the file alone");

        let d = ok(on(&all[0], How::Discard));
        assert_eq!(std::fs::read(&p).unwrap(), bad(text("one", "TWO\t")));
        assert!(!back(&d).failed);
        assert_eq!(std::fs::read(&p).unwrap(), edited);
    }

    /// A discarded file comes back whole: one that was edited, deleted, or made executable; and not over what was
    /// written to it since.
    #[test]
    fn what_is_thrown_away_can_be_had_back() {
        let r = Repo::new("discard");
        r.sh("cp a.txt b.txt; cp a.txt c.txt; ln -s a.txt l; git add . && git commit -qm more");
        r.sh("printf 'x\\0y' > a.txt; chmod +x a.txt; rm b.txt; ln -sf b.txt l");
        let before = r.sh("git status --porcelain; git diff | cat");
        let all: Vec<String> = ["a.txt", "b.txt", "l"].map(String::from).to_vec();
        let d = ok(Job::Discard { root: r.root(), paths: all.clone() });
        assert_eq!(r.sh("git status --porcelain"), "");
        assert!(!back(&d).failed);
        assert_eq!(r.sh("git status --porcelain; git diff | cat"), before);
        let d = ok(Job::Discard { root: r.root(), paths: all });
        r.write("a.txt", "mine\n");
        let b = back(&d);
        assert!(b.failed && b.text.starts_with("a.txt changed since"), "{}", b.text);
        assert_eq!((r.read("a.txt").as_str(), r.root().join("b.txt").exists()), ("mine\n", false));
        // What is staged stays staged.
        r.sh("git checkout -q . ; echo staged >> c.txt; git add c.txt; echo more >> c.txt");
        ok(Job::Discard { root: r.root(), paths: vec!["c.txt".into()] });
        assert!(r.read("c.txt").ends_with("10\nstaged\n"));
    }

    /// Publish, push, and pull, and what is said when the two sides went apart.
    #[test]
    fn push_and_pull() {
        let r = Repo::new("push");
        assert!(go(Job::Push { root: r.root() }).text.contains("no remote"));
        r.sh("git init -q --bare -b main ../far.git && git remote add origin ../far.git");
        assert_eq!(ok(Job::Push { root: r.root() }).text, "Published main on origin");
        r.write("b.txt", "b\n");
        let d = message(&r, Which::All);
        assert_eq!(ok(Job::Push { root: r.root() }).text, "Pushed 1 commit to origin/main");
        assert!(back(&d).text.starts_with("It was pushed already"));
        r.sh("git clone -q ../far.git ../other && cd ../other && git config user.name O && git config user.email o@example.com && echo c > c.txt && git add . && git commit -qm theirs && git push -q");
        assert_eq!(ok(Job::Pull { root: r.root() }).text, "Pulled 1 commit");
        assert_eq!(ok(Job::Pull { root: r.root() }).text, "Nothing new to pull");
        r.sh("cd ../other && git commit -q --allow-empty -m a && git push -q; cd ../repo && git commit -q --allow-empty -m b");
        assert!(go(Job::Push { root: r.root() }).failed);
        assert!(go(Job::Pull { root: r.root() }).text.contains("both have new commits"));
    }

    #[test]
    fn a_comment_says_where_it_is_about() {
        let l = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(comment("src/a.rs", (3, 4), &l(&["-x", "+y"]), " Why? \n"), "About src/a.rs, lines 3-4:\n> -x\n> +y\n\nWhy?");
        assert_eq!(comment("a", (3, 3), &l(&["+y"]), "ok"), "About a, line 3:\n> +y\n\nok");
        assert!(comment("a", (1, 50), &vec!["+".into(); 50], "ok").contains("> … (10 more lines)\n"));
    }
}
