//! What the Explorer and the viewer do to files: make, rename, move, copy, send to the trash, and undo it. Nothing
//! here writes over a file that exists or deletes one for good: a move or a rename to a taken name fails, a copy gets
//! a free name, and what is removed goes to the desktop's trash. Also file URIs, and opening files in other programs.

use std::ffi::{CString, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

// ------------------------------------------------------------------------------------------ operations

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    /// A new name in the same folder.
    Rename(PathBuf, String),
    /// Into a folder.
    Move(Vec<PathBuf>, PathBuf),
    Copy(Vec<PathBuf>, PathBuf),
    Trash(Vec<PathBuf>),
    Undo(Undo),
}

/// How to take an operation back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undo {
    /// Moved or renamed: (from, to).
    MoveBack(Vec<(PathBuf, PathBuf)>),
    /// Made or copied: they go to the trash.
    Discard(Vec<PathBuf>),
    /// Sent to the trash from these places.
    Restore(Vec<PathBuf>),
    /// What Source control did, or the Branches view.
    Change(crate::changes::Undo),
    Trees(Box<crate::worktrees::Undo>),
}

/// What came of an operation, for the side panel's notice.
#[derive(Clone, Debug, Default)]
pub struct Done {
    pub text: String,
    pub failed: bool,
    pub undo: Option<Undo>,
    /// The files as they now are, for the Explorer to show and select.
    pub now: Vec<PathBuf>,
    /// Where files went from and to, so that the viewer can follow the one it shows.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// What the app does next: a pane opened in a new work tree, or closed before one goes.
    pub next: Option<crate::worktrees::Next>,
}

impl Done {
    fn failed(text: impl Into<String>) -> Self {
        Self { text: text.into(), failed: true, ..Default::default() }
    }
}

/// Carries out `op`. May take long (copying a big folder): never on the UI thread.
pub fn run(op: Op) -> Done {
    match op {
        Op::NewFile(p) => made(&p, parents(&p).and_then(|()| std::fs::OpenOptions::new().write(true).create_new(true).open(&p).map(drop))),
        Op::NewFolder(p) => made(&p, parents(&p).and_then(|()| std::fs::create_dir(&p))),
        Op::Rename(from, name) => {
            if let Err(e) = check_name(&name) {
                return Done::failed(e);
            }
            let to = from.with_file_name(&name);
            match rename_new(&from, &to) {
                Ok(()) => Done { text: format!("Renamed {} to {name}", shown(&from)), undo: Some(Undo::MoveBack(vec![(from.clone(), to.clone())])), now: vec![to.clone()], moved: vec![(from, to)], ..Default::default() },
                Err(e) => Done::failed(format!("Can't rename {}: {}", shown(&from), why(&e, &to))),
            }
        }
        Op::Move(paths, dir) => move_into(paths, &dir),
        Op::Copy(paths, dir) => copy_into(paths, &dir),
        Op::Trash(paths) => trash(paths),
        Op::Undo(u) => undo(u),
    }
}

fn parents(p: &Path) -> std::io::Result<()> {
    p.parent().map_or(Ok(()), std::fs::create_dir_all)
}

fn made(p: &Path, res: std::io::Result<()>) -> Done {
    match res {
        Ok(()) => Done { text: format!("Created {}", shown(p)), undo: Some(Undo::Discard(vec![p.to_path_buf()])), now: vec![p.to_path_buf()], ..Default::default() },
        Err(e) => Done::failed(format!("Can't create {}: {}", shown(p), why(&e, p))),
    }
}

fn move_into(paths: Vec<PathBuf>, dir: &Path) -> Done {
    let (mut moved, mut errors, mut kept) = (vec![], vec![], 0);
    for from in paths {
        let Some(name) = from.file_name() else { continue };
        let to = dir.join(name);
        if to == from {
            continue;
        }
        if is_inside(dir, &from) {
            errors.push(format!("{} can't go into itself", shown(&from)));
            continue;
        }
        match rename_new(&from, &to) {
            Ok(()) => moved.push((from, to)),
            // Another disk: copied, and what was there goes to the trash, so that nothing is lost if this stops halfway.
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => match copy_new(&from, &to) {
                Ok(()) => {
                    if trash_one(&from).is_err() {
                        kept += 1;
                    }
                    moved.push((from, to));
                }
                Err(e) => errors.push(format!("{}: {}", shown(&from), why(&e, &to))),
            },
            Err(e) => errors.push(format!("{}: {}", shown(&from), why(&e, &to))),
        }
    }
    let mut text = format!("Moved {} to {}", count(moved.iter().map(|(_, t)| t)), shown(dir));
    if kept > 0 {
        text += " (the originals couldn't be removed)";
    }
    let now = moved.iter().map(|(_, t)| t.clone()).collect();
    finish(text, "move", errors, (!moved.is_empty()).then(|| Undo::MoveBack(moved.clone())), now, moved)
}

fn copy_into(paths: Vec<PathBuf>, dir: &Path) -> Done {
    let (mut copies, mut errors) = (vec![], vec![]);
    for from in paths {
        let Some(name) = from.file_name() else { continue };
        if is_inside(dir, &from) && dir != from.parent().unwrap_or(dir) {
            errors.push(format!("{} can't be copied into itself", shown(&from)));
            continue;
        }
        // A taken name gets a free one next to it; another program taking that one meanwhile only means one more try.
        let mut last = None;
        for _ in 0..20 {
            let to = free_name(dir, Path::new(name));
            match copy_new(&from, &to) {
                Ok(()) => {
                    copies.push(to);
                    last = None;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some((e, to)),
                Err(e) => {
                    last = Some((e, to));
                    break;
                }
            }
        }
        if let Some((e, to)) = last {
            errors.push(format!("{}: {}", shown(&from), why(&e, &to)));
        }
    }
    let text = match &copies[..] {
        [one] => format!("Copied {} to {}", shown(one), shown(dir)),
        _ => format!("Copied {} to {}", count(copies.iter()), shown(dir)),
    };
    finish(text, "copy", errors, (!copies.is_empty()).then(|| Undo::Discard(copies.clone())), copies, vec![])
}

fn trash(paths: Vec<PathBuf>) -> Done {
    let (mut gone, mut errors) = (vec![], vec![]);
    for p in paths {
        match trash_one(&p) {
            Ok(()) => gone.push(p),
            Err(e) => errors.push(format!("{}: {e}", shown(&p))),
        }
    }
    let text = format!("Moved {} to the trash", count(gone.iter()));
    finish(text, "trash", errors, (!gone.is_empty()).then_some(Undo::Restore(gone)), vec![], vec![])
}

fn undo(u: Undo) -> Done {
    let (mut now, mut moved, mut errors) = (vec![], vec![], vec![]);
    match u {
        Undo::Change(u) => return crate::changes::run(crate::changes::Job::Undo(u), &|_| {}),
        Undo::Trees(u) => return crate::worktrees::run(crate::worktrees::Job::Undo(*u), &|_| {}),
        Undo::MoveBack(list) => {
            for (from, to) in list.into_iter().rev() {
                let res = rename_new(&to, &from).or_else(|e| if e.raw_os_error() == Some(libc::EXDEV) { copy_new(&to, &from).and_then(|()| trash_one(&to).map_err(std::io::Error::other)) } else { Err(e) });
                match res {
                    Ok(()) => {
                        now.push(from.clone());
                        moved.push((to, from));
                    }
                    Err(e) => errors.push(format!("{}: {}", shown(&to), why(&e, &from))),
                }
            }
        }
        Undo::Discard(list) => {
            for p in list {
                if let Err(e) = trash_one(&p) {
                    errors.push(format!("{}: {e}", shown(&p)));
                }
            }
        }
        Undo::Restore(list) => {
            let found = trashed();
            for p in list {
                // (The newest, if a file of that name was trashed before.)
                let Some((uri, _)) = found.iter().rfind(|(_, orig)| *orig == p) else {
                    errors.push(format!("{} isn't in the trash any more", shown(&p)));
                    continue;
                };
                if p.symlink_metadata().is_ok() {
                    errors.push(format!("{} exists again", shown(&p)));
                    continue;
                }
                match quiet(Command::new("gio").args(["trash", "--restore", uri])) {
                    Ok(()) => now.push(p),
                    Err(e) => errors.push(format!("{}: {e}", shown(&p))),
                }
            }
        }
    }
    finish("Undone".into(), "undo", errors, None, now, moved)
}

/// The notice of an operation on several files, some of which may have failed.
fn finish(text: String, verb: &str, errors: Vec<String>, undo: Option<Undo>, now: Vec<PathBuf>, moved: Vec<(PathBuf, PathBuf)>) -> Done {
    if errors.is_empty() {
        return Done { text, undo, now, moved, ..Default::default() };
    }
    let more = if errors.len() > 1 { format!(" (and {} more)", errors.len() - 1) } else { String::new() };
    Done { text: format!("Couldn't {verb} {}{more}", errors[0]), failed: true, undo, now, moved, next: None }
}

fn shown(p: &Path) -> String {
    p.file_name().map_or_else(|| p.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

fn count<'a>(mut paths: impl ExactSizeIterator<Item = &'a PathBuf>) -> String {
    match paths.len() {
        1 => shown(paths.next().unwrap()),
        n => format!("{n} items"),
    }
}

fn why(e: &std::io::Error, to: &Path) -> String {
    match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("{} already has a “{}”", to.parent().map(shown).unwrap_or_default(), shown(to)),
        std::io::ErrorKind::PermissionDenied => "no permission".into(),
        std::io::ErrorKind::NotFound => "it isn't there any more".into(),
        _ => e.to_string(),
    }
}

/// Whether a name typed for a new or renamed file can be one.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    match name {
        "" => Err("Type a name"),
        "." | ".." => Err("That name means a folder"),
        n if n.contains('/') => Err("A name can't have a / in it"),
        n if n.chars().any(char::is_control) => Err("A name can't have control characters"),
        n if n.len() > 255 => Err("That name is too long"),
        _ => Ok(()),
    }
}

/// The path of a new file typed as `name` in `dir`: folders in it (`a/b.rs`) are made on the way. Nothing that leads out
/// of `dir`.
pub fn new_path(dir: &Path, name: &str) -> Result<PathBuf, &'static str> {
    let name = name.trim().trim_end_matches('/');
    if name.is_empty() {
        return Err("Type a name");
    }
    let rel = Path::new(name);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err("Type a name, or a path inside this folder");
    }
    name.split('/').try_for_each(check_name)?;
    Ok(dir.join(rel))
}

/// Whether `p` is `dir` or in it.
pub fn is_inside(p: &Path, dir: &Path) -> bool {
    p.starts_with(dir)
}

/// Paths that another of them already contains left out: moving a folder moves what is in it.
pub fn outermost(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths.iter().filter(|p| !paths.iter().any(|q| q != *p && p.starts_with(q))).cloned().collect()
}

/// Renames without ever replacing what is at `to` (`rename` would), even if it appeared just now.
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput));
    let (a, b) = (c(from)?, c(to)?);
    // Safety: two NUL-terminated paths that outlive the call.
    if unsafe { libc::renameat2(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE) } == 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    // A file system without the flag (some network ones).
    if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)) {
        if to.symlink_metadata().is_ok() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        return std::fs::rename(from, to);
    }
    Err(e)
}

/// Copies a file, a link (as a link) or a folder with all that is in it to `to`, which must not exist.
fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = from.symlink_metadata()?;
    if meta.is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
    }
    if meta.is_dir() {
        std::fs::create_dir(to)?;
        // (Read whole first, so that a copy made inside the folder isn't copied again.)
        for e in std::fs::read_dir(from)?.collect::<Result<Vec<_>, _>>()? {
            if e.path() != to {
                copy_new(&e.path(), &to.join(e.file_name()))?;
            }
        }
        return std::fs::set_permissions(to, meta.permissions());
    }
    if !meta.is_file() {
        return Err(std::io::Error::other("not a file or a folder"));
    }
    let mut src = std::fs::File::open(from)?;
    let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    std::io::copy(&mut src, &mut dst)?;
    dst.set_permissions(meta.permissions())
}

/// `name` in `dir`, or the first of `name (2)`, `name (3)`… that isn't taken, before the extension.
fn free_name(dir: &Path, name: &Path) -> PathBuf {
    let first = dir.join(name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    let (stem, ext) = match (name.file_stem(), name.extension()) {
        (Some(s), Some(e)) => (s.to_os_string(), Some(e.to_os_string())),
        _ => (name.as_os_str().to_os_string(), None),
    };
    (2..).map(|i| {
        let mut n: OsString = stem.clone();
        n.push(format!(" ({i})"));
        if let Some(e) = &ext {
            n.push(".");
            n.push(e);
        }
        dir.join(n)
    }).find(|p| p.symlink_metadata().is_err()).unwrap()
}

/// Runs a command for its effect: its own words when it fails.
fn quiet(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| format!("{}: {e}", cmd.get_program().to_string_lossy()))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(said.lines().next().map(|l| l.rsplit(": ").next().unwrap_or(l).to_string()).filter(|l| !l.is_empty()).unwrap_or_else(|| "it failed".into()))
}

fn trash_one(p: &Path) -> Result<(), String> {
    quiet(Command::new("gio").arg("trash").arg("--").arg(p))
}

/// What is in the trash: each file's URI there and where it was.
fn trashed() -> Vec<(String, PathBuf)> {
    let out = Command::new("gio").args(["trash", "--list"]).stdin(Stdio::null()).output().map(|o| o.stdout).unwrap_or_default();
    out.split(|&b| b == b'\n').filter_map(|l| {
        let tab = l.iter().position(|&b| b == b'\t')?;
        Some((String::from_utf8_lossy(&l[..tab]).into_owned(), PathBuf::from(OsString::from_vec(l[tab + 1..].to_vec()))))
    }).collect()
}

// ------------------------------------------------------------------------------------------ URIs

/// `file:///home/me/a%20b.txt`
pub fn to_uri(p: &Path) -> String {
    let mut s = String::from("file://");
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// The path of a `file:` URI on this computer. None for another scheme or another host.
pub fn from_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file:")?;
    let path = match rest.strip_prefix("//") {
        Some(r) => {
            let (host, _) = r.split_once('/')?;
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") && !host.eq_ignore_ascii_case(&hostname()) {
                return None;
            }
            &r[host.len()..]
        }
        None => rest,
    };
    let path = percent_decode(path);
    (path.first() == Some(&b'/') && !path.contains(&0)).then(|| PathBuf::from(OsString::from_vec(path)))
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string()
}

pub fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

pub fn uri_list(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| to_uri(p) + "\r\n").collect()
}

pub fn parse_uri_list(s: &str) -> Vec<PathBuf> {
    s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).filter_map(from_uri).collect()
}

// ------------------------------------------------------------------------------------------ other programs

/// Lets the program it is given to come to the front (a token of `notify::WaylandActivator::token`).
pub type Token = Option<String>;

fn with_token(cmd: &mut Command, token: Token) -> &mut Command {
    if let Some(t) = token {
        cmd.env("XDG_ACTIVATION_TOKEN", &t).env("DESKTOP_STARTUP_ID", t);
    }
    cmd
}

/// Opens a file, a folder or a URL in the desktop's default program for it. Waits for `xdg-open`: not on the UI thread.
pub fn open_external(what: &std::ffi::OsStr, token: Token) {
    if let Err(e) = with_token(Command::new("xdg-open").arg(what).stdin(Stdio::null()), token).status() {
        eprintln!("s-term: xdg-open {}: {e}", what.to_string_lossy());
    }
}

/// S-docs, the family's program for Markdown, which draws its diagrams: its command and its name.
pub const DOCS: (&str, &str) = ("s-docs", "S-docs");

/// Whether `name` is a program that can be run.
pub fn on_path(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: PathBuf| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    std::env::var_os("PATH").is_some_and(|all| std::env::split_paths(&all).any(|d| runs(d.join(name))))
}

/// Opens a file in S-docs. Waits for it: not on the UI thread.
pub fn open_in_docs(file: &Path, token: Token) {
    if let Err(e) = with_token(Command::new(DOCS.0).arg(file).stdin(Stdio::null()), token).status() {
        eprintln!("s-term: {} {}: {e}", DOCS.0, file.display());
    }
}

/// The name of the program the desktop opens the first of `mimes` with that has one, from the lists xdg-open goes by: the
/// user's and the system's choices (mimeapps.list), then what the installed programs say they open (mimeinfo.cache). Reads a
/// few files: not on the UI thread.
pub fn default_app(mimes: &[&str]) -> Option<String> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    let home = var("HOME").map(PathBuf::from)?;
    let list = |k: &str, or: &str| std::env::split_paths(&var(k).unwrap_or_else(|| or.into())).collect::<Vec<_>>();
    let config: Vec<PathBuf> = std::iter::once(var("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from)).chain(list("XDG_CONFIG_DIRS", "/etc/xdg")).collect();
    let apps: Vec<PathBuf> = std::iter::once(var("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from)).chain(list("XDG_DATA_DIRS", "/usr/local/share:/usr/share")).map(|d| d.join("applications")).collect();
    let desktop = var("XDG_CURRENT_DESKTOP").map(|d| d.to_string_lossy().to_lowercase()).unwrap_or_default();
    let names: Vec<String> = desktop.split(':').filter(|d| !d.is_empty()).map(|d| format!("{d}-mimeapps.list")).chain(["mimeapps.list".to_string()]).collect();
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let mut chosen: Vec<String> = config.iter().chain(&apps).flat_map(|d| names.iter().map(move |n| read(d.join(n)))).collect();
    chosen.retain(|s| !s.is_empty());
    let known: Vec<String> = apps.iter().map(|d| read(d.join("mimeinfo.cache"))).collect();
    let name = |id: String| apps.iter().find_map(|d| app_name(&read(d.join(&id))));
    mimes.iter().find_map(|mime| {
        let picked = chosen.iter().flat_map(|s| apps_for(s, "Default Applications", mime));
        let added = chosen.iter().flat_map(|s| apps_for(s, "Added Associations", mime));
        picked.chain(added).chain(known.iter().flat_map(|s| apps_for(s, "MIME Cache", mime))).find_map(name)
    })
}

/// The desktop entries `mime` has in a group of a mimeapps.list or mimeinfo.cache.
fn apps_for(list: &str, group: &str, mime: &str) -> Vec<String> {
    let mut lines = list.lines().map(str::trim).skip_while(|l| l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) != Some(group)).skip(1).take_while(|l| !l.starts_with('['));
    let ids = lines.find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == mime)).map_or("", |(_, v)| v);
    ids.split(';').map(str::trim).filter(|id| !id.is_empty()).map(String::from).collect()
}

/// The program's name in its desktop entry.
fn app_name(entry: &str) -> Option<String> {
    let mut lines = entry.lines().map(str::trim).skip_while(|l| *l != "[Desktop Entry]").skip(1).take_while(|l| !l.starts_with('['));
    lines.find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == "Name")).map(|(_, v)| v.trim().to_string()).filter(|n| !n.is_empty())
}

/// Opens the folder of `p` in the file manager with `p` selected in it, or just the folder when the file manager can't
/// select (no org.freedesktop.FileManager1). Waits for it: not on the UI thread.
pub fn show_in_folder(p: &Path, token: Token) {
    // (A URI has no quote in it: `to_uri` encodes them.)
    let uris = format!("['{}']", to_uri(p));
    let call = ["call", "--session", "--timeout", "10", "--dest", "org.freedesktop.FileManager1", "--object-path", "/org/freedesktop/FileManager1", "--method", "org.freedesktop.FileManager1.ShowItems"];
    let shown = Command::new("gdbus").args(call).arg(uris).arg(token.clone().unwrap_or_default()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if !shown.is_ok_and(|s| s.success()) {
        open_external(p.parent().unwrap_or(p).as_os_str(), token);
    }
}

/// Runs the command line of an editor with a window of its own.
pub fn run_editor(line: &str, token: Token) {
    if let Err(e) = with_token(Command::new("sh").arg("-c").arg(line).stdin(Stdio::null()), token).status() {
        eprintln!("s-term: {line}: {e}");
    }
}

/// How an editor is told the line to open at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LineArg {
    /// `+12 file`
    Plus,
    /// `file:12`
    Colon,
    /// `-g file:12`
    GotoColon,
    None,
}

/// The command line that opens `p` in `editor` (a command with its arguments), and whether it opens a window of its own
/// instead of running in the terminal.
pub fn editor_command(editor: &str, p: &Path, line: Option<usize>) -> (String, bool) {
    let editor = editor.trim();
    let word = editor.split_whitespace().next().unwrap_or("");
    let name = Path::new(word).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (how, window) = match name.as_str() {
        "code" | "codium" | "code-insiders" | "cursor" | "windsurf" => (LineArg::GotoColon, true),
        "zed" | "zeditor" | "subl" => (LineArg::Colon, true),
        "gedit" | "gnome-text-editor" | "kate" | "kwrite" | "mousepad" | "xed" => (LineArg::None, true),
        "hx" | "helix" => (LineArg::Colon, false),
        "vi" | "vim" | "nvim" | "nano" | "emacs" | "micro" | "kak" | "joe" | "ne" => (LineArg::Plus, false),
        _ => (LineArg::None, false),
    };
    let path = p.to_string_lossy();
    let q = crate::sidebar::quote(&path);
    let line = match (how, line) {
        (LineArg::Plus, Some(l)) => format!("{editor} +{l} {q}"),
        (LineArg::Colon, Some(l)) => format!("{editor} {}", crate::sidebar::quote(&format!("{path}:{l}"))),
        (LineArg::GotoColon, Some(l)) => format!("{editor} -g {}", crate::sidebar::quote(&format!("{path}:{l}"))),
        _ => format!("{editor} {q}"),
    };
    (line, window)
}

/// The editor to use: the setting, `$VISUAL`, `$EDITOR`, or the first common one installed.
pub fn editor(setting: &str) -> String {
    let set = |s: String| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    set(setting.to_string())
        .or_else(|| std::env::var("VISUAL").ok().and_then(set))
        .or_else(|| std::env::var("EDITOR").ok().and_then(set))
        .or_else(|| ["nano", "nvim", "vim", "vi"].iter().find(|b| on_path(b)).map(|b| b.to_string()))
        .unwrap_or_else(|| "vi".into())
}

/// `1.2 MB`
pub fn size(bytes: u64) -> String {
    const K: f64 = 1024.0;
    let b = bytes as f64;
    match bytes {
        0..=1023 => format!("{bytes} B"),
        _ if b < 10.0 * K => format!("{:.1} KB", b / K),
        _ if b < K * K => format!("{:.0} KB", b / K),
        _ if b < K * K * K => format!("{:.1} MB", b / K / K),
        _ => format!("{:.1} GB", b / K / K / K),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("s-term-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn a_program_is_found_by_what_it_opens() {
        let list = "[Added Associations]\ntext/markdown=code.desktop;\n\n[Default Applications]\ntext/plain=org.gnome.TextEditor.desktop\ntext/markdown = s-docs.desktop;gedit.desktop;\n[Other]\ntext/html=x.desktop\n";
        assert_eq!(apps_for(list, "Default Applications", "text/markdown"), ["s-docs.desktop", "gedit.desktop"]);
        assert_eq!(apps_for(list, "Added Associations", "text/markdown"), ["code.desktop"]);
        assert!(apps_for(list, "Default Applications", "text/html").is_empty(), "that is another group's");
        assert_eq!(app_name("[Desktop Entry]\nType=Application\nName[it]=S-docs it\nName=S-docs\n[Desktop Action new]\nName=New"), Some("S-docs".into()));
        assert_eq!(app_name("[Desktop Action new]\nName=New"), None);
    }

    #[test]
    fn a_move_never_replaces_a_file_and_is_undone() {
        let d = tmp("move");
        std::fs::create_dir(d.join("in")).unwrap();
        for (f, t) in [("a", "from a"), ("b", "from b"), ("in/b", "already here")] {
            std::fs::write(d.join(f), t).unwrap();
        }
        let done = run(Op::Move(vec![d.join("a"), d.join("b")], d.join("in")));
        assert!(done.failed && done.text.contains("already has a “b”"), "{}", done.text);
        assert_eq!((read(&d.join("in/a")), read(&d.join("in/b")), read(&d.join("b"))), ("from a".into(), "already here".into(), "from b".into()));
        assert_eq!(done.moved, vec![(d.join("a"), d.join("in/a"))]);
        // What did move goes back.
        let back = run(Op::Undo(done.undo.unwrap()));
        assert!(!back.failed && read(&d.join("a")) == "from a" && !d.join("in/a").exists());
        // Undoing doesn't replace a file made meanwhile either.
        let done = run(Op::Move(vec![d.join("a")], d.join("in")));
        std::fs::write(d.join("a"), "new").unwrap();
        let back = run(Op::Undo(done.undo.unwrap()));
        assert!(back.failed && read(&d.join("a")) == "new" && read(&d.join("in/a")) == "from a");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_never_goes_into_itself() {
        let d = tmp("itself");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        for op in [Op::Move(vec![d.join("a")], d.join("a/b")), Op::Move(vec![d.join("a")], d.join("a")), Op::Copy(vec![d.join("a")], d.join("a/b"))] {
            let done = run(op);
            assert!(done.failed && done.undo.is_none(), "{}", done.text);
        }
        assert!(d.join("a/b").is_dir() && !d.join("a/b/a").exists());
        // Dropped where it already is: nothing to do, and nothing to undo.
        let done = run(Op::Move(vec![d.join("a")], d.clone()));
        assert!(!done.failed && done.undo.is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_copy_gets_a_free_name_and_keeps_links_and_modes() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("copy");
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::write(d.join("src/deep/run.sh"), "echo").unwrap();
        std::fs::set_permissions(d.join("src/deep/run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("/nowhere", d.join("src/link")).unwrap();
        std::fs::write(d.join("note.tar.gz"), "1").unwrap();
        std::fs::write(d.join(".env"), "2").unwrap();
        // In the same folder: a duplicate.
        let done = run(Op::Copy(vec![d.join("src"), d.join("note.tar.gz"), d.join(".env")], d.clone()));
        assert!(!done.failed, "{}", done.text);
        assert_eq!(done.now, vec![d.join("src (2)"), d.join("note.tar (2).gz"), d.join(".env (2)")]);
        assert_eq!(std::fs::metadata(d.join("src (2)/deep/run.sh")).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(std::fs::read_link(d.join("src (2)/link")).unwrap(), Path::new("/nowhere"));
        assert_eq!(run(Op::Copy(vec![d.join(".env")], d.clone())).now, vec![d.join(".env (3)")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn new_and_renamed_files_leave_others_alone() {
        let d = tmp("new");
        assert!(!run(Op::NewFile(d.join("a"))).failed);
        std::fs::write(d.join("a"), "kept").unwrap();
        assert!(run(Op::NewFile(d.join("a"))).failed && run(Op::NewFolder(d.join("a"))).failed);
        assert!(!run(Op::NewFolder(d.join("f"))).failed);
        assert!(run(Op::Rename(d.join("f"), "a".into())).failed);
        assert!(run(Op::Rename(d.join("a"), "../x".into())).failed && run(Op::Rename(d.join("a"), "".into())).failed);
        assert_eq!(read(&d.join("a")), "kept");
        let done = run(Op::Rename(d.join("a"), "b c".into()));
        assert_eq!((done.failed, read(&d.join("b c"))), (false, "kept".into()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn typed_names_stay_in_their_folder() {
        let d = Path::new("/p");
        assert_eq!(new_path(d, " a b.rs "), Ok(PathBuf::from("/p/a b.rs")));
        assert_eq!(new_path(d, "x/y.rs"), Ok(PathBuf::from("/p/x/y.rs")));
        for bad in ["", "  ", "/etc/passwd", "../up", "a/../../b", "a\nb", "."] {
            assert!(new_path(d, bad).is_err(), "{bad:?}");
        }
        assert_eq!(outermost(&["/a/b".into(), "/a".into(), "/ab".into()]), vec![PathBuf::from("/a"), PathBuf::from("/ab")]);
    }

    #[test]
    fn uris_round_trip_any_name() {
        let odd = PathBuf::from(OsString::from_vec(b"/tmp/a b/100%/it's \xff\n#?.txt".to_vec()));
        let uri = to_uri(&odd);
        assert!(uri.is_ascii() && !uri.contains(['\'', ' ', '\n', '#', '?']), "{uri}");
        assert_eq!(from_uri(&uri), Some(odd.clone()));
        assert_eq!(parse_uri_list(&uri_list(&[odd.clone(), "/x".into()])), vec![odd, "/x".into()]);
        assert_eq!(parse_uri_list("# a comment\r\nhttps://x.y/z\r\nfile://elsewhere.example/etc\r\nfile://localhost/a%20b\r\nfile:/c\r\n"), vec![PathBuf::from("/a b"), PathBuf::from("/c")]);
        assert_eq!(from_uri("file:///50%"), Some(PathBuf::from("/50%")));
    }

    #[test]
    fn editors_get_the_line_their_own_way() {
        let p = Path::new("/a b/x.rs");
        assert_eq!(editor_command("nvim", p, Some(12)), ("nvim +12 '/a b/x.rs'".into(), false));
        assert_eq!(editor_command("/usr/bin/code --wait", p, Some(12)), ("/usr/bin/code --wait -g '/a b/x.rs:12'".into(), true));
        assert_eq!(editor_command("hx", Path::new("/x.rs"), Some(3)), ("hx /x.rs:3".into(), false));
        assert_eq!(editor_command("my-editor", p, Some(12)), ("my-editor '/a b/x.rs'".into(), false));
        assert_eq!(editor(" vim "), "vim");
    }

    #[test]
    fn sizes_read_as_people_write_them() {
        assert_eq!([0, 900, 1536, 20_480, 5 * 1024 * 1024].map(size), ["0 B", "900 B", "1.5 KB", "20 KB", "5.0 MB"]);
    }
}
