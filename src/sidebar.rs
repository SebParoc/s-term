//! Side panel: the file tree (`explorer.rs`) and git changes of the focused pane's folder, and the viewer for files and
//! diffs (`viewer.rs`), plus the Launchpad, History and AI usage views (drawn by `launchpad.rs`, `history.rs`
//! and `usage_ui.rs`).
//!
//! All filesystem and git work happens on background threads: one refreshes the snapshot about once a second, the
//! viewer has its own, and each file operation runs on one. The UI only reads what they leave, so it never waits.

mod branches;
mod explorer;
mod formatted;
mod parts;
mod review;
mod source;
mod viewer;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, RichText, Sense};

use crate::git::{git, nul_split};
#[cfg(test)]
use crate::git::{git_cmd, run_for};
use crate::theme::{c32, lerp_color, Theme};

pub use explorer::{chip_label, find_files};
#[cfg(test)]
use viewer::{classify, load_diff, load_preview, sel_text, word_at, LineKind};

const CLICK: Sense = Sense { click: true, drag: false, focusable: false };
const CLICK_DRAG: Sense = Sense { click: true, drag: true, focusable: false };
const ROW_H: f32 = 22.0;
const RECENT_SECS: f32 = 90.0;
const MAX_CHANGES: usize = 500;
const MAX_DIR_ENTRIES: usize = 2000;
/// Untracked files up to this long have their lines counted.
const MAX_COUNTED_BYTES: u64 = 512 * 1024;
/// Files the search looks through: in a repository, and in a plain folder (which may be the home folder).
const MAX_FILES: usize = 50_000;
const MAX_FILES_PLAIN: usize = 20_000;
/// Of a project that isn't the one on show, for the box.
const MAX_FILES_OTHER: usize = 20_000;

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "tif", "tiff", "avif", "heic"];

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
        _ => (Icon::File, theme.muted),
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

    fn word(self) -> &'static str {
        match self {
            Self::Modified => "Modified",
            Self::Added => "Added",
            Self::Deleted => "Deleted",
            Self::Renamed => "Renamed",
            Self::Untracked => "New, not in git yet",
            Self::Conflict => "In conflict",
            Self::Other => "Changed",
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
    /// The old path of a renamed file.
    pub from: Option<String>,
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
    /// The remote branch it follows.
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// There is a remote to push to.
    pub remote: bool,
    /// Worktrees besides the repository's own folder.
    pub worktrees: usize,
    pub changes: Vec<Change>,
    pub truncated: bool,
    pub commits: Vec<Commit>,
    /// Absolute paths of ignored files/dirs (dimmed in the tree).
    pub ignored: HashSet<PathBuf>,
    /// Absolute path -> change kind (colors the tree).
    pub by_path: HashMap<PathBuf, ChangeKind>,
    /// Folders with a change somewhere in them.
    pub dirty: HashSet<PathBuf>,
}

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub link: bool,
    pub size: u64,
    pub mtime: Option<SystemTime>,
}

pub struct Snapshot {
    /// The folder being followed (focused pane's cwd).
    pub dir: PathBuf,
    /// Repo root, or `dir` when not in a repo.
    pub root: PathBuf,
    pub git: Option<GitInfo>,
    pub tree: HashMap<PathBuf, Vec<Entry>>,
    /// Every file under `root`, while the Explorer's search is in use (`Watch::files`).
    pub all_files: Arc<Vec<PathBuf>>,
}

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
    /// List every file too, for the Explorer's search.
    files: bool,
}

enum Req {
    Watch(Watch),
    /// Look again now: something was changed from the panel.
    Refresh,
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
    if !meta.is_file() || meta.len() > MAX_COUNTED_BYTES {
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
    let (mut branch, mut ahead, mut behind, mut upstream) = (String::from("?"), 0, 0, None);
    let mut entries = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let s = &items[i];
        if let Some(h) = s.strip_prefix("## ") {
            (branch, ahead, behind) = parse_branch(h);
            // (A branch the remote deleted is followed no more: it can be published again.)
            upstream = h.split_once("...").map(|(_, u)| u.split(" [").next().unwrap_or(u).to_string()).filter(|_| !h.ends_with("[gone]"));
        } else if s.len() > 3 {
            let mut cs = s.chars();
            let (x, y) = (cs.next().unwrap_or(' '), cs.next().unwrap_or(' '));
            let staged = x != ' ' && x != '?';
            let unstaged = y != ' ' || x == '?';
            let mut from = None;
            let rel = s[3..].to_string();
            if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
                i += 1; // the old path
                from = items.get(i).filter(|_| x == 'R' || y == 'R').cloned();
            }
            entries.push((ChangeKind::from_xy(x, y), staged, unstaged, rel, from));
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
        .map(|(kind, staged, unstaged, rel, from)| {
            let abs = root.join(&rel);
            by_path.insert(abs.clone(), kind);
            let (adds, dels) = match stats.get(&rel) {
                Some(&(a, d)) => (a, d),
                None if kind == ChangeKind::Untracked => (count_lines(&abs), Some(0)),
                None => (None, None),
            };
            let mtime = std::fs::metadata(&abs).and_then(|m| m.modified()).ok();
            Change { rel, from, kind, staged, unstaged, adds, dels, mtime }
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

    let dirty = by_path.keys().flat_map(|p| p.ancestors().skip(1).take_while(|a| *a != root)).map(Path::to_path_buf).collect();
    let remote = upstream.is_some() || git(root, &["remote"]).is_some_and(|o| !o.is_empty());
    let common = crate::git::git_dir(root).map(|g| if g.join("commondir").is_file() { g.join("../..") } else { g });
    let worktrees = common.and_then(|c| std::fs::read_dir(c.join("worktrees")).ok()).map_or(0, |d| d.count());
    Some(GitInfo { branch, upstream, ahead, behind, remote, worktrees, changes, truncated, commits, ignored, by_path, dirty })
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
                link: e.file_type().is_ok_and(|t| t.is_symlink()),
                size: meta.as_ref().map_or(0, |m| m.len()),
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

/// Every file under `root`, for the Explorer's search: what git lists (nothing ignored) in a repository.
fn collect_all_files(root: &Path, is_repo: bool, show_hidden: bool) -> Vec<PathBuf> {
    if is_repo {
        if let Some(raw) = git(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]) {
            return nul_split(&raw).into_iter().take(MAX_FILES).map(|p| root.join(p)).collect();
        }
    }
    // The nearest folders first, so that a limit cuts the deepest. (Links aren't followed: they may go round.)
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0usize)]);
    while let Some((dir, depth)) = queue.pop_front() {
        if out.len() >= MAX_FILES_PLAIN {
            break;
        }
        for e in list_dir(&dir, show_hidden) {
            if !e.is_dir {
                out.push(e.path);
            } else if depth < 8 && !e.link && !matches!(e.name.as_str(), "node_modules" | "target" | ".cache") {
                queue.push_back((e.path, depth + 1));
            }
        }
    }
    out
}

/// The files of any open project, for the box: what git lists in a repository, else those of the folder itself (it may be
/// home, with everything in it).
pub fn project_files(root: &Path, show_hidden: bool) -> Vec<PathBuf> {
    let listed = if root.join(".git").exists() { git(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]) } else { None };
    match listed {
        Some(raw) => nul_split(&raw).into_iter().take(MAX_FILES_OTHER).map(|p| root.join(p)).collect(),
        None => list_dir(root, show_hidden).into_iter().filter(|e| !e.is_dir).map(|e| e.path).collect(),
    }
}

/// The followed folder: its tree starts at the repository root.
fn build_snapshot(dir: &Path, w: &Watch) -> Snapshot {
    let repo = repo_root(dir);
    let git = repo.as_deref().and_then(git_info);
    let is_repo = repo.is_some();
    let root = repo.unwrap_or_else(|| dir.to_path_buf());
    let tree = list_tree(&root, &w.expanded, w.show_hidden);
    let all_files = if w.files { collect_all_files(&root, is_repo, w.show_hidden) } else { vec![] };
    Snapshot { dir: dir.to_path_buf(), root, git, tree, all_files: all_files.into() }
}

/// An extra Explorer folder: its tree starts at the folder itself, colored by its repo's status.
fn build_folder(root: &Path, w: &Watch) -> Snapshot {
    let repo = repo_root(root);
    let git = repo.as_deref().and_then(git_info);
    let tree = list_tree(root, &w.expanded, w.show_hidden);
    let all_files = if w.files { collect_all_files(root, repo.is_some(), w.show_hidden) } else { vec![] };
    Snapshot { dir: root.to_path_buf(), root: root.to_path_buf(), git, tree, all_files: all_files.into() }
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
    /// A section of the settings, by its name.
    Settings(&'static str),
    /// Type text into the focused terminal.
    Insert(String),
    Copy(String),
    /// Open a file or folder in the desktop's program for it.
    OpenExternal(PathBuf),
    /// Open a web address.
    OpenUrl(String),
    /// Open the file manager where this file is, with it selected.
    ShowInFolder(PathBuf),
    /// Open a file in the user's editor, at a line.
    Edit(PathBuf, Option<usize>),
    /// Show a file in the viewer, at a line.
    ViewAt(PathBuf, Option<usize>),
    /// Show a file or folder in the Explorer.
    Reveal(PathBuf),
    /// A shell in this folder, beside the focused pane.
    Terminal(PathBuf),
    /// A shell beside the focused pane that runs this command line.
    Run(String),
    /// Files were dragged out of the panel and released at this screen position.
    Drop(Vec<PathBuf>, egui::Pos2),
    /// Run, stop, show… a Launchpad launcher (by id).
    Launcher(u64, crate::launchpad::Op),
    /// Reopen, delete… a History entry (by id).
    History(u64, crate::history::Op),
    /// Go to a pane (and its tab): in this window (None) or in another S-term window (its pid).
    FocusPane(Option<u32>, crate::pane::PaneId),
    /// Answer the question an agent in this window waits on: pick this option of its menu.
    Answer(crate::pane::PaneId, crate::ctl::Menu, usize),
    /// Show the dialog for a new branch with an agent, with this name in it.
    NewBranch(Option<String>),
    /// Go to a pane in this worktree, or open a tab there.
    OpenTree(PathBuf),
    /// Merge and remove, or remove, a worktree: the panes in it are known to the app.
    Finish(crate::worktrees::Finish),
    /// What an operation leaves to do: open a tab in a new worktree, close the panes in one that goes.
    Next(crate::worktrees::Next),
    /// Send a message to the agent in a pane of this window: the viewer's comment (true) or Review's remarks, which hears how
    /// that went (`Sidebar::told`).
    Tell(crate::pane::PaneId, String, bool),
}

pub struct Sidebar {
    ctx: egui::Context,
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
    /// Review looks at another project than the pane's.
    pin: Option<Pin>,
    /// The projects the window's panes work in (`projects.rs`), for Review to go to.
    pub projects: Arc<Vec<crate::projects::Project>>,
    watched_root: Option<PathBuf>,
    /// The snapshot this frame's panel shows, taken in `begin`.
    shown: Option<Arc<Snapshot>>,
    last_follow: Instant,
    tx: Sender<Req>,
    snap: Arc<Mutex<Option<Arc<Snapshot>>>>,
    /// The Explorer's own: what is picked, typed, searched and done there.
    ex: explorer::Explorer,
    /// Source control's: the message being written, whose changes show, what is open in Branches.
    source: source::Source,
    /// The repository's branches and worktrees, looked at while something shows them.
    trees: crate::worktrees::Trees,
    /// Something outside the panel wants them: the dialog for a new branch.
    pub want_trees: bool,
    /// The box is open and searches the files (`list_files`).
    box_files: bool,
    /// The files last looked at, the last first.
    viewed: Vec<PathBuf>,
    /// The folder each agent in a pane runs in, and when that was looked up.
    agent_dirs: (HashMap<u32, PathBuf>, Option<Instant>),
    view: viewer::Viewer,
    /// The file on show is in the place of what else is open here (`viewer_place`).
    covered: bool,
    /// The file was asked for after the view: it has the room when there is none for both.
    file_last: bool,
    review: review::Review,
    /// Files being dragged out of the panel (towards a pane, a folder, or another window).
    drag: Option<explorer::Drag>,
    /// Clicks in the panel's heading, for `panel_ui` to hand on.
    later: Vec<UiAction>,
    /// What finished operations leave for the app to do.
    next: Vec<crate::worktrees::Next>,
    pub usage: crate::usage::Usage,
    pub usage_ui: crate::usage_ui::UsageUi,
    /// The AI CLIs in S-term's panes, this window's first, for the AI view (kept up to date by the app).
    pub agents: Vec<crate::usage_ui::AgentPane>,
    launchpad: crate::launchpad::LaunchpadUi,
    history_ui: crate::history::HistoryUi,
}

/// Review stays at the project it was opened for (`Sidebar::watching`) while the panes one goes to are of the project it was
/// chosen from.
struct Pin {
    from: Option<PathBuf>,
}

/// The checkout a folder is in, or the folder itself outside one.
fn project_of(dir: &Path) -> PathBuf {
    dir.ancestors().find(|a| a.join(".git").exists()).unwrap_or(dir).to_path_buf()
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

impl Sidebar {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel::<Req>();
        let snap: Arc<Mutex<Option<Arc<Snapshot>>>> = Arc::default();
        let usage = crate::usage::Usage::new(ctx.clone());
        let extra_snaps: Arc<Mutex<Vec<Arc<Snapshot>>>> = Arc::default();
        let (snap2, extra2, view, review) = (snap.clone(), extra_snaps.clone(), viewer::Viewer::new(ctx.clone()), review::Review::new(ctx.clone()));
        let (ctx2, trees) = (ctx.clone(), crate::worktrees::Trees::new(ctx.clone()));
        std::thread::Builder::new()
            .name("s-term-sidebar".into())
            .spawn(move || {
                let mut w = Watch::default();
                loop {
                    match rx.recv_timeout(Duration::from_millis(1200)) {
                        Ok(Req::Watch(new)) => w = new,
                        Ok(Req::Refresh) => {}
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    if let Some(d) = &w.dir {
                        let mut s = build_snapshot(d, &w);
                        let mut now = lock(&snap2);
                        // (The same list keeps its address, so that the search isn't run again for nothing.)
                        if let Some(old) = now.as_ref().filter(|o| *o.all_files == *s.all_files) {
                            s.all_files = old.all_files.clone();
                        }
                        *now = Some(Arc::new(s));
                        drop(now);
                        ctx.request_repaint();
                    }
                    let extras: Vec<Arc<Snapshot>> = w.extras.iter().filter(|f| f.is_dir()).map(|f| Arc::new(build_folder(f, &w))).collect();
                    if !extras.is_empty() || !lock(&extra2).is_empty() {
                        *lock(&extra2) = extras;
                        ctx.request_repaint();
                    }
                }
            })
            .expect("spawn sidebar thread");

        Self {
            ctx: ctx2,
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
            pin: None,
            projects: Arc::default(),
            watched_root: None,
            shown: None,
            last_follow: Instant::now() - Duration::from_secs(10),
            tx,
            snap,
            ex: Default::default(),
            source: Default::default(),
            trees,
            want_trees: false,
            box_files: false,
            viewed: vec![],
            agent_dirs: Default::default(),
            view,
            covered: false,
            file_last: false,
            review,
            drag: None,
            later: Vec::new(),
            next: Vec::new(),
            usage,
            usage_ui: Default::default(),
            agents: Vec::new(),
            launchpad: Default::default(),
            history_ui: Default::default(),
        }
    }

    /// The side panel's key: closes whatever is open there, Review too, or opens Files. What a file stands in the place of
    /// shows again.
    pub fn toggle(&mut self) {
        if self.open && self.covered {
            self.file_last = false;
        } else if self.open {
            self.open = false;
        } else {
            self.show_view(Tab::Files);
        }
    }

    pub fn view(&self) -> Tab {
        self.tab
    }

    /// Rail click: open on `tab`, or close if it is already showing.
    pub fn toggle_view(&mut self, tab: Tab) {
        if self.open && self.covered && self.tab == tab {
            self.file_last = false;
        } else if self.open && self.tab == tab {
            self.open = false;
        } else {
            self.file_last = false;
            // (Review opened by itself is about everything that isn't committed.)
            self.source.only = None;
            self.review.next = Some(Default::default());
            self.open = true;
            self.tab = tab;
        }
    }

    pub fn show_view(&mut self, tab: Tab) {
        self.file_last = false;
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

    /// Screenshot mode: sample agents, in place of the real ones; those of this window work in `dir`.
    pub fn agents_demo(&mut self, agents: Vec<crate::usage_ui::AgentPane>, data: HashMap<u32, crate::usage::PaneAgent>, dir: Option<PathBuf>) {
        if let Some(d) = dir {
            // (Not looked up again: there are no such processes.)
            self.agent_dirs = (agents.iter().map(|a| (a.pgid, d.clone())).collect(), Some(Instant::now() + Duration::from_secs(1_000_000)));
        }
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
        // Going to a pane of another project ends Review's look at one of them.
        let mut left = false;
        if let (Some(pin), Some(now)) = (&mut self.pin, cwd.as_deref().map(project_of)) {
            left = *pin.from.get_or_insert_with(|| now.clone()) != now;
        }
        // A new cwd ends any browsing above it: the Explorer jumps back to the pane's folder.
        if cwd.is_some() && cwd != self.cwd {
            self.cwd = cwd.clone();
            if cwd != self.watching && self.pin.is_none() {
                self.watching = cwd;
                self.send_watch();
            }
        }
        if left {
            self.unpin();
        }
    }

    /// Shows Review of the project at `root` while the focus stays in its pane, until Review closes or a pane of another
    /// project than this one's gets the focus.
    pub fn pin_review(&mut self, root: PathBuf) {
        self.source.only = None;
        self.show_review(None);
        let from = self.cwd.as_deref().map(project_of);
        if from.as_ref() == Some(&root) {
            self.pin = None;
            // (Also when it was browsed away from in Files.)
            if self.watching != self.cwd {
                self.watching = self.cwd.clone();
                self.send_watch();
            }
            return;
        }
        if self.watching.as_ref() != Some(&root) {
            self.watching = Some(root.clone());
            self.send_watch();
        }
        self.pin = Some(Pin { from });
    }

    /// Looks at the project of the pane one is in again (`cwd`, when that has just changed), whatever Files or Review went
    /// to look at meanwhile: before Review opens on what is that pane's.
    pub fn back_to(&mut self, cwd: Option<PathBuf>) {
        if cwd.is_some() {
            self.follow(cwd);
        }
        self.pin = None;
        if self.watching != self.cwd {
            self.watching = self.cwd.clone();
            self.send_watch();
        }
    }

    /// Review follows the panes again.
    pub fn unpin(&mut self) {
        if self.pin.take().is_some() && self.watching != self.cwd {
            self.watching = self.cwd.clone();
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

    /// Path to type into the terminal: relative to the followed folder when possible.
    fn insert_text(base: &Path, abs: &Path) -> String {
        let p = abs.strip_prefix(base).map(|p| p.to_path_buf()).unwrap_or_else(|_| abs.to_path_buf());
        let p = p.to_string_lossy();
        // A name starting with `-` would be read as an option (`rm -rf`): `./-rf` is the same file.
        let p = if p.starts_with('-') { format!("./{p}") } else { p.into_owned() };
        format!("{} ", quote(&p))
    }

    /// What the right-click menu of every file and folder has, wherever it is listed. `root`: its project, for the
    /// path from there.
    fn path_menu(ui: &mut egui::Ui, base: &Path, root: Option<&Path>, abs: &Path, is_dir: bool, actions: &mut Vec<UiAction>) {
        let mut item = |ui: &mut egui::Ui, label: &str, act: UiAction| {
            if ui.button(label).clicked() {
                actions.push(act);
                ui.close_menu();
            }
        };
        let p = || abs.to_path_buf();
        if is_dir {
            item(ui, "Open in the file manager", UiAction::OpenExternal(p()));
            item(ui, "Open a terminal here", UiAction::Terminal(p()));
        } else {
            item(ui, "View", UiAction::ViewAt(p(), None));
            item(ui, "Edit", UiAction::Edit(p(), None));
            item(ui, "Open with its program", UiAction::OpenExternal(p()));
            item(ui, "Open its folder in the file manager", UiAction::ShowInFolder(p()));
            match root {
                // (Listed outside the tree: the way to it there.)
                None => item(ui, "Show in Files", UiAction::Reveal(p())),
                Some(_) => item(ui, "Open a terminal in its folder", UiAction::Terminal(abs.parent().unwrap_or(abs).to_path_buf())),
            }
        }
        ui.separator();
        item(ui, "Insert path into the terminal", UiAction::Insert(Self::insert_text(base, abs)));
        item(ui, "Copy path", UiAction::Copy(abs.to_string_lossy().into_owned()));
        if let Some(rel) = root.and_then(|r| abs.strip_prefix(r).ok()).filter(|r| !r.as_os_str().is_empty()) {
            item(ui, "Copy path from the project", UiAction::Copy(rel.to_string_lossy().into_owned()));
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
        self.take_done();
        self.drag_chip(ctx, theme);
        self.ex.drop_dir = None;
        self.sync_settings(cfg);
        if !(self.open && self.tab == Tab::Changes && (self.review.open || self.source.branches)) {
            self.unpin();
        }
        self.shown = self.snapshot();
        self.follow_trees();
        if let Some(s) = &self.shown {
            // (Not one Review looks at meanwhile: the pane's is as it was afterwards.)
            if self.pin.is_none() && self.watched_root.as_ref() != Some(&s.root) {
                // New project: start with a collapsed tree.
                self.watched_root = Some(s.root.clone());
                self.fold_all();
                // (What was looked for was of the other one.)
                if !self.ex.filter_focus {
                    self.filter.clear();
                }
            }
        }
    }

    /// The panel's contents in `ui`: the view's heading and its buttons, then the view (`Tab`). `runs` is what each
    /// Launchpad launcher's pane is doing; `hist` is the History. Clicks that the app carries out go to `actions`.
    pub fn panel_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, cfg: &mut crate::config::Config, runs: &crate::launchpad::Statuses, hist: &crate::history::History, actions: &mut Vec<UiAction>) {
        if self.tab == Tab::Ai {
            actions.append(&mut self.later);
            let usage = self.usage.snapshot();
            // The panel stands on its own axes: it takes the frame's margins too.
            let mut full = ui.new_child(egui::UiBuilder::new().max_rect(ui.clip_rect().intersect(ui.max_rect().expand2(egui::vec2(14.0, 12.0)))));
            ui.allocate_rect(ui.max_rect(), egui::Sense::hover());
            let (pick, closed) = crate::usage_ui::tab(&mut full, theme, usage.as_deref(), &mut self.usage_ui, cfg, &self.agents);
            match pick {
                Some(crate::usage_ui::Pick::SignIn) => actions.push(UiAction::Run("agy".into())),
                Some(crate::usage_ui::Pick::AskAgain) => self.usage.retry_agy(),
                Some(crate::usage_ui::Pick::SetUp) => actions.push(UiAction::Settings("ai")),
                Some(crate::usage_ui::Pick::Go(window, pane)) => actions.push(UiAction::FocusPane(window, pane)),
                None => {}
            }
            self.open &= !closed;
            return;
        }
        let snap = self.shown.clone();
        let (title, count) = match self.tab {
            Tab::Changes => (if self.source.branches { "BRANCHES" } else { "REVIEW" }, snap.as_ref().and_then(|s| s.git.as_ref()).map(|g| g.changes.len())),
            Tab::Files => ("FILES", None),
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
                    self.explorer_tools(ui, theme, snap.as_deref(), cfg);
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
            });
        });
        ui.add_space(8.0);
        actions.append(&mut self.later);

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
        self.source(ui, theme, &snap, actions);
    }

    /// Every frame, after the panel's contents: a drag that was let go goes where it was let go, whether or not the row
    /// it began on is still there.
    pub fn end(&mut self, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
        self.settle_drag(ctx, actions);
        actions.extend(std::mem::take(&mut self.next).into_iter().map(UiAction::Next));
    }

    fn row(ui: &mut egui::Ui, theme: &Theme, id: Id, on: bool, paint: impl FnOnce(&egui::Painter, Rect)) -> egui::Response {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW_H));
        Self::row_at(ui, theme, rect, id, on, paint)
    }

    /// A list row in `rect`; `on`: picked.
    fn row_at(ui: &mut egui::Ui, theme: &Theme, rect: Rect, id: Id, on: bool, paint: impl FnOnce(&egui::Painter, Rect)) -> egui::Response {
        // Stable id (not a positional one) so a drag survives the tree refreshing under it.
        let resp = ui.interact(rect, id.with("row"), CLICK_DRAG);
        let hover = ui.ctx().animate_bool_with_time(id, resp.hovered(), 0.1);
        if on {
            ui.painter().rect_filled(rect, 5.0, lerp_color(theme.header_focused.gamma_multiply(0.8), theme.header_focused, hover));
        } else if hover > 0.0 {
            ui.painter().rect_filled(rect, 5.0, lerp_color(Color32::TRANSPARENT, theme.header, hover));
        }
        let clip = rect.intersect(ui.clip_rect());
        paint(&ui.painter().with_clip_rect(clip), rect);
        resp
    }
}

#[cfg(test)]
mod tests {
    /// A folder that shows nothing says why, instead of an empty panel.
    #[test]
    fn an_empty_tree_says_why() {
        use explorer::empty_note;
        assert_eq!(empty_note(0, 0), Some("This folder is empty"));
        assert_eq!(empty_note(3, 0), Some("Only files git ignores are here. Settings → Files → Hide ignored files shows them."));
        assert_eq!(empty_note(3, 1), None);
    }

    /// A Markdown file with a code line or table row wider than the viewer scrolls sideways in it: it must not
    /// widen the card, or egui moves the card's Area left until it fits the window, over the roster.
    #[test]
    fn wide_markdown_stays_in_its_card() {
        let ctx = egui::Context::default();
        let mut fonts = s_style::fonts::definitions();
        s_style::fonts::add_weights(&mut fonts);
        ctx.set_fonts(fonts);
        let mut cache = egui_commonmark::CommonMarkCache::default();
        let wide = "x".repeat(400);
        let md = format!("# Title\n\nSome text.\n\n```\n{wide}\n```\n\n| a | b |\n|---|---|\n| {wide} | {wide} |\n");
        let blocks = formatted::blocks(&md, Path::new("/"));
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0));
        let mut used = Rect::NOTHING;
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::Area::new(Id::new("card")).fixed_pos(pos2(100.0, 50.0)).show(ctx, |ui| {
                    ui.set_min_size(vec2(500.0, 400.0));
                    ui.set_max_size(vec2(500.0, 400.0));
                    viewer::markdown(ui, &Theme::preset("graphite"), &mut cache, &blocks, Path::new("a.md"), None, None);
                    used = ui.min_rect();
                });
            });
        }
        assert!(used.width() <= 500.5 && used.min.x >= 99.5, "the card grew to {used:?}");
    }

    use super::*;

    /// Everything the worker can be asked for.
    fn all_of() -> Watch {
        Watch { show_hidden: true, files: true, ..Default::default() }
    }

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

        let snap = build_snapshot(&dir.join("src"), &all_of());
        assert_eq!(snap.root.canonicalize().unwrap(), dir.canonicalize().unwrap());
        let g = snap.git.as_ref().unwrap();
        assert_eq!(g.branch, "main");
        let a = g.changes.iter().find(|c| c.rel == "src/a.rs").unwrap();
        assert!(a.kind == ChangeKind::Modified && a.adds == Some(2) && a.dels == Some(1));
        let n = g.changes.iter().find(|c| c.rel == "new file.txt").unwrap();
        assert!(n.kind == ChangeKind::Untracked && n.adds == Some(2));
        assert_eq!(g.commits[0].subject, "first commit");
        assert!(g.ignored.iter().any(|p| p.ends_with("target")));
        assert!(g.dirty.contains(&snap.root.join("src")) && !g.dirty.contains(&snap.root));
        assert!(snap.all_files.contains(&snap.root.join("new file.txt")) && snap.all_files.contains(&snap.root.join("src/a.rs")));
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
        let v = load_preview(&path);
        assert_eq!(v.dims(), (3, 2));
        let img = v.image.expect("decoded");
        assert_eq!(img.size, [3, 2]);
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
                sb.end(ctx, all);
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
        assert_eq!(drops[0].0, [file]);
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
        let _ = build_snapshot(&bare, &all_of());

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
        let snap = build_snapshot(&repo, &all_of());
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
        let _ = build_snapshot(&sup, &all_of());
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
