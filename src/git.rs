//! Git, run two ways. `git` reads: the sidebar runs it by itself in whatever folder the focused pane is in, so it
//! never lets a repository run programs of its own. `act` does what the user clicked (commit, push, merge…), as their
//! shell would: hooks, filters and signing run, but nothing may wait for a terminal.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// --------------------------------------------------------------------------------------- reading

/// Git, kept from running a repository's own programs. The sidebar runs git in whatever folder the focused
/// pane is in, often a repository just cloned or unpacked: its config may name an fsmonitor, hooks or
/// signature checks, and a bare repository buried in a clone (its files are plain tracked files) brings its
/// config along. Settings given here win over the repository's.
pub fn git_cmd(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "safe.bareRepository=explicit", "-c", "log.showSignature=false"])
        .arg("-C")
        .arg(dir)
        // Never take index.lock: don't fight with git commands the agent runs.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    c
}

pub fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    git_env(dir, &[], args)
}

/// `git`, with more environment.
pub fn git_env(dir: &Path, env: &[(&str, std::ffi::OsString)], args: &[&str]) -> Option<Vec<u8>> {
    let mut cmd = git_cmd(dir);
    cmd.envs(env.iter().map(|(k, v)| (k, v)));
    let (sub, rest) = args.split_first()?;
    // status and diff read work-tree files through the clean filters .gitattributes names: those the
    // repository's own config defines are switched off (the user's own, git-lfs say, stay), and diff runs
    // no external diff or textconv program.
    // merge-tree would merge files with the programs the repository names for them: those fail instead.
    if matches!(*sub, "status" | "diff" | "merge-tree") {
        let local = local_filters(dir);
        cmd.env("GIT_CONFIG_COUNT", local.len().to_string());
        for (i, key) in local.iter().enumerate() {
            let key8 = std::os::unix::ffi::OsStrExt::as_bytes(key.as_os_str());
            let off = if key8.ends_with(b".required") || key8.ends_with(b".driver") { "false" } else { "" };
            cmd.env(format!("GIT_CONFIG_KEY_{i}"), key).env(format!("GIT_CONFIG_VALUE_{i}"), off);
        }
    }
    cmd.arg(sub);
    if *sub == "diff" {
        cmd.args(["--no-ext-diff", "--no-textconv"]);
    }
    // A submodule's own worktree is checked by a git inside it, which reads that submodule's config (and
    // its filters): only a submodule moved to another commit shows.
    if matches!(*sub, "status" | "diff") {
        cmd.arg("--ignore-submodules=dirty");
    }
    run_for(cmd.args(rest), GIT_TIMEOUT)
}

/// The longest a sidebar git call may take. Git has no timeout of its own, and one folder can make it wait
/// forever (a FIFO where `.git/info/exclude` should be): the sidebar thread would stop for good.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(20);

/// Runs `cmd` and returns its output if it succeeds within `limit`; otherwise kills it.
pub fn run_for(cmd: &mut Command, limit: Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = cmd.stdout(Stdio::piped()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::Builder::new().name("s-term-git-out".into()).spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    let mut nap = Duration::from_micros(500);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < limit => {
                std::thread::sleep(nap);
                nap = (nap * 2).min(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None; // the reader ends once whatever holds the pipe goes
            }
        }
    };
    let out = reader.ok()?.join().ok()?;
    status.success().then_some(out)
}

/// The filter settings (`filter.<name>.clean`, `smudge`, `process`, `required`) and merge programs
/// (`merge.<name>.driver`) that the repository's own config sets, or a file it includes.
pub fn local_filters(dir: &Path) -> Vec<std::ffi::OsString> {
    use std::os::unix::ffi::OsStrExt;
    let args = ["config", "--includes", "--show-scope", "--name-only", "-z", "--get-regexp", r"^(filter\..*\.(clean|smudge|process|required)|merge\..*\.driver)$"];
    // (`git config` exits 1 when nothing matches: the output is read either way.)
    let out = run_for(git_cmd(dir).args(args), GIT_TIMEOUT).unwrap_or_default();
    let mut parts = out.split(|&b| b == 0);
    let mut keys = vec![];
    while let (Some(scope), Some(key)) = (parts.next(), parts.next()) {
        if !matches!(scope, b"global" | b"system") && !key.is_empty() {
            keys.push(std::ffi::OsStr::from_bytes(key).to_os_string());
        }
    }
    keys
}

pub fn nul_split(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect()
}

/// The git folder of the worktree at `root`: `.git`, or where that file says for a linked worktree.
pub fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let s = std::fs::read_to_string(&dot).ok()?;
    Some(root.join(s.strip_prefix("gitdir:")?.trim()))
}

/// What the first line of a git command's output says, as text.
pub fn line(dir: &Path, args: &[&str]) -> Option<String> {
    let out = git(dir, args)?;
    let s = String::from_utf8_lossy(&out).lines().next()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

// ---------------------------------------------------------------------------------------- acting

/// Hooks can run a test suite, a push can be large, and a worktree can hold gigabytes to delete.
const ACT_TIMEOUT: Duration = Duration::from_secs(900);

/// Runs git as the user would in their shell, for something they clicked. What it printed, or why it failed.
pub fn act(dir: &Path, args: &[&str]) -> Result<String, String> {
    act_with(dir, args, &[], None)
}

/// `act`, with more environment and something on its standard input.
pub fn act_with(dir: &Path, args: &[&str], env: &[(&str, &std::ffi::OsStr)], input: Option<&[u8]>) -> Result<String, String> {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(args);
    // No terminal to ask in, and no editor: git fails and says so instead of waiting for an answer nobody can give.
    c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true").env("GIT_MERGE_AUTOEDIT", "no").envs(env.iter().copied());
    run_act(c, input, ACT_TIMEOUT).map_err(|e| why(&e))
}

fn run_act(mut c: Command, input: Option<&[u8]>, limit: Duration) -> Result<String, String> {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe. Without it git, ssh and hooks started from an S-term that was itself
    // started in a terminal would ask for a password there.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    // One pipe for what it prints and what it complains about, in order.
    let (mut from, to) = std::io::pipe().map_err(|e| e.to_string())?;
    c.stdout(to.try_clone().map_err(|e| e.to_string())?).stderr(to).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = c.spawn().map_err(|e| format!("git didn't start: {e}"))?;
    drop(c); // (our end of the pipe, or the reader would never see it end)
    let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (said2, (done, finished)) = (said.clone(), std::sync::mpsc::channel::<()>());
    std::thread::spawn(move || {
        let mut buf = [0; 8192];
        while let Ok(n @ 1..) = from.read(&mut buf) {
            let mut s = said2.lock().unwrap_or_else(|e| e.into_inner());
            // (A hook can print without end.)
            if s.len() < 1 << 20 {
                s.extend_from_slice(&buf[..n]);
            }
        }
        drop(done);
    });
    if let (Some(mut to), Some(text)) = (child.stdin.take(), input.map(<[u8]>::to_vec)) {
        std::thread::spawn(move || to.write_all(&text));
    }
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                // Its hooks and helpers too: they are its session's.
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("git took more than {} minutes and was stopped", limit.as_secs().div_ceil(60)));
            }
        }
    };
    // (Something it left running in the background may hold the pipe open: what came by now is all there is.)
    let _ = finished.recv_timeout(Duration::from_millis(500));
    let out = String::from_utf8_lossy(&said.lock().unwrap_or_else(|e| e.into_inner())).trim().to_string();
    if status.success() { Ok(out) } else { Err(out) }
}

/// Git's complaint without its hints, its prefixes and the colours of hooks.
fn why(said: &str) -> String {
    let mut plain = String::with_capacity(said.len());
    let mut cs = said.chars().peekable();
    while let Some(c) = cs.next() {
        match c {
            '\x1b' => {
                if cs.next_if_eq(&'[').is_some() {
                    while cs.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
                }
            }
            // (Progress writes over its own line.)
            '\r' if cs.peek() != Some(&'\n') => plain.truncate(plain.rfind('\n').map_or(0, |i| i + 1)),
            c if c == '\n' || c == '\t' || !c.is_control() => plain.push(c),
            _ => {}
        }
    }
    let lines: Vec<&str> = plain.lines().filter(|l| !l.starts_with("hint:") && !l.trim().is_empty()).map(|l| ["fatal: ", "error: "].iter().find_map(|p| l.strip_prefix(p)).unwrap_or(l).trim_end()).collect();
    // A long one (a hook's tests) ends with what matters.
    let s = lines[lines.len().saturating_sub(12)..].join("\n");
    if s.is_empty() { "git gave no reason".into() } else { s }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A repository in a folder of its own, gone at the end: `main`, with one commit of `a.txt` (ten lines).
    pub struct Repo(pub PathBuf);

    impl Repo {
        pub fn new(name: &str) -> Self {
            let top = std::env::temp_dir().join(format!("s-term-git-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&top);
            std::fs::create_dir_all(top.join("repo")).unwrap();
            let r = Self(top.canonicalize().unwrap());
            r.sh("git init -q -b main . && git config user.name T && git config user.email t@example.com && git config commit.gpgsign false && seq 1 10 > a.txt && git add . && git commit -qm first");
            r
        }

        pub fn root(&self) -> PathBuf {
            self.0.join("repo")
        }

        /// Runs a shell line in the repository; what it printed.
        pub fn sh(&self, line: &str) -> String {
            let out = Command::new("sh").arg("-c").arg(line).current_dir(self.root()).env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(out.status.success(), "{line}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim_end().to_string()
        }

        pub fn write(&self, rel: &str, text: &str) {
            let p = self.root().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }

        pub fn read(&self, rel: &str) -> String {
            std::fs::read_to_string(self.root().join(rel)).unwrap_or_default()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_complaint_is_git_s_own_words() {
        assert_eq!(why("hint: use --force\nfatal: not a branch\nerror: \x1b[31mred\x1b[0m thing\n"), "not a branch\nred thing");
        assert_eq!(why("Writing 10%\rWriting 100%\r\nerror: rejected"), "Writing 100%\nrejected");
        assert_eq!(why("  \n"), "git gave no reason");
        assert_eq!(why(&(1..40).map(|i| format!("l{i}\n")).collect::<String>()).lines().count(), 12);
    }

    /// What the user clicked runs their hooks and says what those said; it can't hang on a question or on a program a
    /// hook leaves behind, and one that never ends is stopped with all it started.
    #[test]
    fn an_act_runs_hooks_and_never_hangs() {
        let r = Repo::new("act");
        r.sh("printf '#!/bin/sh\\necho no tabs please\\nexit 1\\n' > .git/hooks/pre-commit && chmod +x .git/hooks/pre-commit && echo b > b.txt && git add b.txt");
        assert_eq!(act_with(&r.root(), &["commit", "-F", "-"], &[], Some(b"second")), Err("no tabs please".into()));
        r.sh("printf '#!/bin/sh\\nsleep 30 &\\nif [ -t 0 ] || (: < /dev/tty) 2>/dev/null; then echo has a terminal; exit 1; fi\\n' > .git/hooks/pre-commit");
        let t = Instant::now();
        act_with(&r.root(), &["commit", "-F", "-"], &[], Some(b"second")).unwrap();
        assert!(t.elapsed() < Duration::from_secs(10), "waited for what the hook left running");
        assert_eq!(r.sh("git log -1 --format=%s"), "second");
        let mut c = Command::new("sh");
        c.args(["-c", "echo working; sleep 60 & wait"]);
        let t = Instant::now();
        assert!(run_act(c, None, Duration::from_millis(300)).unwrap_err().contains("was stopped"));
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
