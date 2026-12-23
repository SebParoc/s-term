//! The viewer: a file, a diff, an image or formatted Markdown over the panes. A thread of its own loads what is asked
//! for and, while it shows, loads it again when the file changes. Keys are its own while it is open (`modal_open`).

use super::parts::{button, crumbs, labelled, switch, tool, Pic, Tone};
use super::*;
use crate::changes::{How, Hunk, Side};
use crate::icons::{self, Icon};
use crate::links::LinkTarget;

const MAX_LINES: usize = 100_000;
/// Of a longer file, only the start is shown.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Markdown longer than this opens as source: the formatted view lays all of it out each frame.
const MAX_RENDERED: usize = 400 * 1024;
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// Larger images are downscaled before upload (GPU texture limits, memory).
const MAX_IMAGE_SIDE: u32 = 4096;
/// A line longer than this (minified code) is drawn in pieces, without colours.
const LONG_LINE: usize = 2000;
const MAX_HITS: usize = 10_000;
const FILE_CHECK: Duration = Duration::from_millis(600);

/// The images the viewer can decode.
const DECODABLE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico"];
const MARKDOWN_EXTS: &[&str] = &["md", "markdown", "mdx"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineKind {
    Meta,
    Hunk,
    Add,
    Del,
    Context,
}

/// What the viewer is asked to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum What {
    File(PathBuf),
    /// A change since the last commit: `rel` in the repository at `root`.
    Diff { root: PathBuf, rel: String, untracked: bool },
}

impl What {
    fn abs(&self) -> PathBuf {
        match self {
            What::File(p) => p.clone(),
            What::Diff { root, rel, .. } => root.join(rel),
        }
    }
}

#[derive(Default)]
pub struct FileView {
    pub title: String,
    pub abs: PathBuf,
    pub is_diff: bool,
    pub lines: Vec<(LineKind, String)>,
    /// Each line's length in characters.
    lens: Vec<u32>,
    /// Each line's number in the file (a diff's removed lines: in the old one); 0 for none.
    nums: Vec<u32>,
    pub max_len: usize,
    pub adds: u32,
    pub dels: u32,
    pub note: Option<String>,
    /// Decoded image (image files only); uploaded to a texture by the UI.
    pub image: Option<egui::ColorImage>,
    /// The image's own size in pixels.
    dims: (u32, u32),
    /// Markdown source, for `.md` files (shown formatted when the switch says so).
    pub markdown: Option<String>,
    /// Nothing in it can be shown: a card says what it is.
    binary: bool,
    size: u64,
    mtime: Option<SystemTime>,
    what: Option<What>,
    /// Its characters past ASCII, each once: the fonts may lack some.
    odd: String,
    /// In a diff: the lines that begin a part of it that can be staged or thrown away by itself.
    hunks: Vec<(usize, Side)>,
}

/// Text selection in the viewer: anchor and cursor, each `(line, column)` in chars.
type Sel = ((usize, usize), (usize, usize));

/// A link in a line: its first character, the one after its last, and where it goes.
type Span = (usize, usize, LinkTarget);

/// What tells that a file changed: when it was written and its length; and for a diff, when the index was.
type Stamp = (Option<(Option<SystemTime>, u64)>, Option<SystemTime>);

// ---------------------------------------------------------------------------------------- loading

pub(super) fn classify(lines: impl Iterator<Item = String>, diff: bool) -> FileView {
    let mut v = FileView { is_diff: diff, ..Default::default() };
    // In a diff: the next line's number in the old and the new file, once inside a hunk.
    let mut at: Option<(u32, u32)> = None;
    for (i, l) in lines.take(MAX_LINES).enumerate() {
        let l = if l.contains('\t') { l.replace('\t', "    ") } else { l };
        let (kind, num) = if !diff {
            (LineKind::Context, i as u32 + 1)
        } else if let Some(h) = l.strip_prefix("@@") {
            let n = |sign: char| h.split(sign).nth(1).and_then(|s| s.split([',', ' ']).next()).and_then(|s| s.parse().ok()).unwrap_or(1);
            at = Some((n('-'), n('+')));
            (LineKind::Hunk, 0)
        } else if l.starts_with("diff ") || l.starts_with('\\') {
            at = at.filter(|_| l.starts_with('\\'));
            (LineKind::Meta, 0)
        } else if let Some((old, new)) = &mut at {
            let (kind, n) = match l.as_bytes().first() {
                Some(b'+') => (LineKind::Add, &mut *new),
                Some(b'-') => (LineKind::Del, &mut *old),
                _ => {
                    *old += 1;
                    (LineKind::Context, &mut *new)
                }
            };
            *n += 1;
            (kind, *n - 1)
        } else {
            (if l.starts_with(' ') { LineKind::Context } else { LineKind::Meta }, 0)
        };
        v.adds += u32::from(kind == LineKind::Add);
        v.dels += u32::from(kind == LineKind::Del);
        let len = l.chars().count();
        v.max_len = v.max_len.max(len);
        v.lens.push(len as u32);
        v.nums.push(num);
        v.lines.push((kind, l));
    }
    v
}

enum Content {
    /// The text, and whether more of the file follows.
    Text(String, bool),
    Binary,
}

fn load_text(abs: &Path) -> Result<Content, String> {
    use std::io::Read;
    let meta = std::fs::metadata(abs).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "This file isn't there any more.".into() } else { e.to_string() })?;
    if meta.is_dir() {
        return Err("This is a folder.".into());
    }
    // (Reading a pipe or a device could wait forever.)
    if !meta.is_file() {
        return Err("Not a regular file.".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(abs).and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    let mut cut = bytes.len() as u64 > MAX_BYTES;
    if cut {
        // Whole lines only.
        let end = bytes.iter().rposition(|&b| b == b'\n').unwrap_or(MAX_BYTES as usize);
        bytes.truncate(end);
    }
    let wide = |le: bool| String::from_utf16_lossy(&bytes[2..].as_chunks::<2>().0.iter().map(|b| if le { u16::from_le_bytes(*b) } else { u16::from_be_bytes(*b) }).collect::<Vec<_>>());
    let text = match bytes.get(..2) {
        Some([0xff, 0xfe]) => wide(true),
        Some([0xfe, 0xff]) => wide(false),
        _ if bytes.contains(&0) => return Ok(Content::Binary),
        _ => String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).into_owned(),
    };
    cut |= text.lines().nth(MAX_LINES).is_some();
    Ok(Content::Text(text, cut))
}

pub(super) fn load_diff(root: &Path, rel: &str, untracked: bool) -> FileView {
    let abs = root.join(rel);
    let mut view = if untracked {
        match load_text(&abs) {
            Ok(Content::Text(t, _)) => {
                let header = [format!("new file: {rel}"), format!("@@ -0,0 +1,{} @@", t.lines().count())];
                classify(header.into_iter().chain(t.lines().map(|l| format!("+{l}"))), true)
            }
            Ok(Content::Binary) => FileView { is_diff: true, binary: true, ..Default::default() },
            Err(e) => FileView { is_diff: true, note: Some(e), ..Default::default() },
        }
    } else {
        // What is staged and what isn't, one after the other, as each can be changed by itself.
        let mut halves = vec![];
        for (side, title) in [(Side::Staged, "Staged, for the next commit"), (Side::Unstaged, "Not staged")] {
            let out = crate::changes::diff(root, rel, side).unwrap_or_default();
            let half = classify(out.split_inclusive(|&b| b == b'\n').map(crate::changes::shown), true);
            if !half.lines.is_empty() {
                halves.push((half, side, title));
            }
        }
        let both = halves.len() > 1;
        let mut v = FileView { is_diff: true, ..Default::default() };
        for (half, side, title) in halves {
            if both {
                v.lines.push((LineKind::Meta, title.into()));
                v.lens.push(title.len() as u32);
                v.nums.push(0);
            }
            v.hunks.extend((0..half.lines.len()).filter(|&i| half.lines[i].0 == LineKind::Hunk && half.lines[i].1.starts_with("@@ ")).map(|i| (v.lines.len() + i, side)));
            (v.adds, v.dels, v.max_len) = (v.adds + half.adds, v.dels + half.dels, v.max_len.max(half.max_len).max(title.len()));
            v.lines.extend(half.lines);
            v.lens.extend(half.lens);
            v.nums.extend(half.nums);
        }
        if v.lines.is_empty() {
            v.note = Some("Nothing to compare: the change was committed or undone, or only the file's mode changed.".into());
        }
        v
    };
    view.title = abs.file_name().map_or_else(|| rel.to_string(), |n| n.to_string_lossy().into_owned());
    view.what = Some(What::Diff { root: root.to_path_buf(), rel: rel.to_string(), untracked });
    view.abs = abs;
    view.stat()
}

fn load_image(abs: &Path) -> Result<(egui::ColorImage, (u32, u32)), String> {
    let meta = std::fs::metadata(abs).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Not a regular file.".into());
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(format!("This image is large ({}): open it in another program.", crate::files::size(meta.len())));
    }
    let img = image::ImageReader::open(abs)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| format!("Can't decode image: {e}"))?;
    let dims = (img.width(), img.height());
    let img = if dims.0.max(dims.1) > MAX_IMAGE_SIDE { img.thumbnail(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE) } else { img };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok((egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()), dims))
}

pub(super) fn load_preview(abs: &Path) -> FileView {
    let mut view = if ext_in(abs, DECODABLE_EXTS) {
        match load_image(abs) {
            Ok((img, dims)) => FileView { image: Some(img), dims, ..Default::default() },
            Err(e) => FileView { note: Some(e), ..Default::default() },
        }
    } else {
        match load_text(abs) {
            Ok(Content::Text(t, cut)) => {
                let mut v = classify(t.lines().map(String::from), false);
                v.note = cut.then(|| format!("Only the first {} lines are shown.", v.lines.len()));
                v.markdown = ext_in(abs, MARKDOWN_EXTS).then_some(t);
                v
            }
            Ok(Content::Binary) => FileView { binary: true, ..Default::default() },
            Err(e) => FileView { note: Some(e), ..Default::default() },
        }
    };
    view.title = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    view.abs = abs.to_path_buf();
    view.what = Some(What::File(abs.to_path_buf()));
    view.stat()
}

impl FileView {
    fn stat(mut self) -> Self {
        if let Ok(m) = std::fs::metadata(&self.abs) {
            (self.size, self.mtime) = (m.len(), m.modified().ok());
        }
        let odd: HashSet<char> = self.lines.iter().filter(|(_, l)| !l.is_ascii()).flat_map(|(_, l)| l.chars().filter(|c| !c.is_ascii())).collect();
        self.odd = odd.into_iter().collect();
        self
    }

    #[cfg(test)]
    pub(super) fn dims(&self) -> (u32, u32) {
        self.dims
    }

    /// The part of the diff that begins at line `at`.
    fn hunk(&self, at: usize) -> Option<Hunk> {
        let side = self.hunks.iter().find(|h| h.0 == at)?.1;
        let inside = |l: &&(LineKind, String)| !matches!(l.0, LineKind::Hunk | LineKind::Meta) || l.1.starts_with('\\');
        Some(Hunk { side, lines: self.lines[at..=at].iter().chain(self.lines[at + 1..].iter().take_while(inside)).map(|l| l.1.clone()).collect() })
    }

    fn text(&self) -> String {
        self.markdown.clone().unwrap_or_else(|| self.lines.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n"))
    }

    /// The index of the line numbered `line` in the file as it is now, or the one nearest before it.
    fn index_of(&self, line: usize) -> usize {
        if !self.is_diff {
            return line.saturating_sub(1).min(self.lines.len().saturating_sub(1));
        }
        (0..self.lines.len()).filter(|&i| self.lines[i].0 != LineKind::Del && self.nums[i] > 0).take_while(|&i| self.nums[i] as usize <= line).last().unwrap_or(0)
    }
}

enum Req {
    Show(What, Option<usize>),
    /// The file before (-1) or after (1) this one in its folder.
    Step(PathBuf, i32),
    Again,
    Close,
}

struct Loaded {
    view: FileView,
    line: Option<usize>,
    /// The file on show changed: it stays where it was scrolled to.
    again: bool,
}

/// The file next to `p` in its folder, of those shown the way it is (images go to images).
fn sibling(p: &Path, by: i32) -> Option<PathBuf> {
    let hidden = p.file_name()?.to_string_lossy().starts_with('.');
    let image = ext_in(p, DECODABLE_EXTS);
    let all: Vec<PathBuf> = list_dir(p.parent()?, hidden).into_iter().filter(|e| !e.is_dir).map(|e| e.path).filter(|e| ext_in(e, DECODABLE_EXTS) == image).collect();
    let at = all.iter().position(|e| e == p)? as i32 + by;
    usize::try_from(at).ok().and_then(|i| all.get(i).cloned())
}

fn worker(rx: std::sync::mpsc::Receiver<Req>, out: Arc<Mutex<Option<Loaded>>>, ctx: egui::Context) {
    let load = |w: &What| match w {
        What::File(p) => load_preview(p),
        What::Diff { root, rel, untracked } => load_diff(root, rel, *untracked),
    };
    // (Staging and committing change the index, not the file.)
    let index = |w: &What| match w {
        What::Diff { root, .. } => std::fs::metadata(crate::git::git_dir(root)?.join("index")).ok()?.modified().ok(),
        What::File(_) => None,
    };
    let stamp = |w: &What| (std::fs::metadata(w.abs()).ok().map(|m| (m.modified().ok(), m.len())), index(w));
    let mut cur: Option<(What, Stamp)> = None;
    loop {
        let req = match &cur {
            Some(_) => rx.recv_timeout(FILE_CHECK),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let (what, line, again) = match req {
            // (Only the last of several.)
            Ok(r) => match std::iter::once(r).chain(rx.try_iter()).reduce(|a, b| if matches!(b, Req::Again) { a } else { b }) {
                Some(Req::Show(w, l)) => (w, l, false),
                Some(Req::Step(p, by)) => match sibling(&p, by) {
                    Some(p) => (What::File(p), None, false),
                    None => continue,
                },
                Some(Req::Again) => match &cur {
                    Some((w, _)) => (w.clone(), None, true),
                    None => continue,
                },
                _ => {
                    cur = None;
                    continue;
                }
            },
            Err(RecvTimeoutError::Timeout) => match &cur {
                Some((w, was)) if stamp(w) != *was => (w.clone(), None, true),
                _ => continue,
            },
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let seen = stamp(&what);
        let view = load(&what);
        cur = Some((what, seen));
        *lock(&out) = Some(Loaded { view, line, again });
        ctx.request_repaint();
    }
}

// ------------------------------------------------------------------------------------------ state

/// How the lines fall into rows: one each, or as many as their length needs at `cols` characters a row.
struct Rows {
    cols: usize,
    /// The row each line starts at, and at the end how many there are.
    starts: Vec<u32>,
}

impl Rows {
    fn new(lens: &[u32], cols: usize) -> Self {
        let mut at = 0;
        let mut starts = Vec::with_capacity(lens.len() + 1);
        for &l in lens {
            starts.push(at);
            at += if cols == usize::MAX { 1 } else { (l as usize).div_ceil(cols).max(1) as u32 };
        }
        starts.push(at);
        Self { cols, starts }
    }

    fn total(&self) -> usize {
        *self.starts.last().unwrap_or(&0) as usize
    }

    /// The line that row `row` is part of, and which of its rows it is.
    fn at(&self, row: usize) -> (usize, usize) {
        let line = self.starts.partition_point(|&s| s as usize <= row).saturating_sub(1).min(self.starts.len().saturating_sub(2));
        (line, row - self.starts[line] as usize)
    }
}

#[derive(Default)]
struct Find {
    query: String,
    /// What `hits` is for.
    done: Option<String>,
    /// Line, and the first and the last character after it.
    hits: Vec<(usize, usize, usize)>,
    cur: usize,
    focus: bool,
}

impl Find {
    fn run(&mut self, v: &FileView, from: usize) {
        if self.done.as_ref() == Some(&self.query) {
            return;
        }
        self.hits = find_all(v, &self.query);
        self.cur = self.hits.partition_point(|h| h.0 < from).min(self.hits.len().saturating_sub(1));
        self.done = Some(self.query.clone());
    }
}

/// Where `q` is in the lines; capitals count only if it has some.
fn find_all(v: &FileView, q: &str) -> Vec<(usize, usize, usize)> {
    let mut out = vec![];
    if q.is_empty() {
        return out;
    }
    let exact = q.chars().any(char::is_uppercase);
    let fold = |c: char| if exact { c } else { c.to_lowercase().next().unwrap_or(c) };
    let want: Vec<char> = q.chars().map(fold).collect();
    for (i, (_, l)) in v.lines.iter().enumerate() {
        let cs: Vec<char> = l.chars().map(fold).collect();
        let mut at = 0;
        while at + want.len() <= cs.len() {
            if cs[at..at + want.len()] == want[..] {
                out.push((i, at, at + want.len()));
                at += want.len();
                if out.len() >= MAX_HITS {
                    return out;
                }
            } else {
                at += 1;
            }
        }
    }
    out
}

pub(super) struct Viewer {
    tx: Sender<Req>,
    loaded: Arc<Mutex<Option<Loaded>>>,
    pub(super) doc: Option<FileView>,
    loading: bool,
    /// Where Back and Forward go: what was shown, and the line at its top.
    back: Vec<(What, Option<usize>)>,
    forward: Vec<(What, Option<usize>)>,
    tex: Option<egui::TextureHandle>,
    sel: Option<Sel>,
    /// 1-based line to scroll to once the file has loaded, and the one that stays marked.
    jump: Option<usize>,
    mark: Option<usize>,
    /// Markdown files: show them formatted instead of as source.
    rendered: bool,
    md: egui_commonmark::CommonMarkCache,
    wrap: bool,
    rows: Option<Rows>,
    find: Option<Find>,
    /// Scrolled this far, in points, with this much in view; and where to go next frame.
    offset: f32,
    page: f32,
    go: Option<f32>,
    /// The image's scale (None: as large as fits), and how far it was moved from the middle.
    zoom: Option<f32>,
    pan: egui::Vec2,
    /// The link under the pointer with Ctrl held, by line and column.
    link: Option<((usize, usize), Option<Span>)>,
    copied: Option<Instant>,
    /// A comment on the selected lines, for an agent; whom it is for; and how sending it went.
    comment: String,
    to: Option<crate::pane::PaneId>,
    told: Arc<Mutex<Option<Result<String, String>>>>,
    sending: bool,
    /// The comment has the keyboard.
    commenting: bool,
}

/// An agent a comment can go to.
struct Reader {
    pane: crate::pane::PaneId,
    name: String,
    color: Color32,
    dir: PathBuf,
}

/// What a click in the viewer asks for, done once it is drawn.
enum Do {
    Close,
    Back,
    Forward,
    Step(i32),
    Show(What, Option<usize>),
    Go(LinkTarget),
    /// A link of a Markdown file, as written.
    Link(String),
    /// Show this folder or file in the Explorer.
    Reveal(PathBuf),
    /// Stage, unstage or throw away the part of the diff that begins at this line.
    Part(usize, How),
    Act(UiAction),
}

impl Viewer {
    pub(super) fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        let loaded: Arc<Mutex<Option<Loaded>>> = Arc::default();
        let out = loaded.clone();
        std::thread::Builder::new().name("s-term-viewer".into()).spawn(move || worker(rx, out, ctx)).expect("spawn viewer thread");
        Self {
            tx, loaded, doc: None, loading: false, back: vec![], forward: vec![], tex: None, sel: None, jump: None, mark: None, rendered: true, md: Default::default(),
            wrap: false, rows: None, find: None, offset: 0.0, page: 0.0, go: None, zoom: None, pan: egui::Vec2::ZERO, link: None, copied: None,
            comment: String::new(), to: None, told: Arc::default(), sending: false, commenting: false,
        }
    }

    /// Where the file is scrolled to, as Back keeps it.
    fn here(&self) -> Option<(What, Option<usize>)> {
        let v = self.doc.as_ref()?;
        Some((v.what.clone()?, self.mark))
    }

    pub(super) fn show(&mut self, what: What, line: Option<usize>) {
        let here = self.here().filter(|(w, l)| *w != what || (line.is_some() && *l != line));
        if let Some(h) = here {
            self.back.push(h);
            self.back.drain(..self.back.len().saturating_sub(50));
            self.forward.clear();
        }
        self.load(what, line);
    }

    fn load(&mut self, what: What, line: Option<usize>) {
        self.loading = true;
        let _ = self.tx.send(Req::Show(what, line));
    }

    fn travel(&mut self, back: bool) {
        let Some((what, line)) = (if back { &mut self.back } else { &mut self.forward }).pop() else { return };
        if let Some(h) = self.here() {
            (if back { &mut self.forward } else { &mut self.back }).push(h);
        }
        self.load(what, line);
    }

    pub(super) fn take_loaded(&mut self) {
        let Some(l) = lock(&self.loaded).take() else { return };
        // (Closed while it was being read.)
        if self.doc.is_none() && !self.loading {
            return;
        }
        let same = self.doc.as_ref().is_some_and(|d| d.what == l.view.what);
        if l.again && !same {
            return;
        }
        (self.tex, self.rows, self.link) = (None, None, None);
        self.md = Default::default();
        if !l.again {
            (self.sel, self.loading, self.jump, self.mark) = (None, false, l.line, l.line);
            if !same {
                (self.zoom, self.pan) = (None, egui::Vec2::ZERO);
            }
            if l.line.is_some() || l.view.markdown.as_ref().is_some_and(|m| m.len() > MAX_RENDERED) {
                // A line is only there to see in the source.
                self.rendered = false;
            } else if !same {
                self.rendered = true;
            }
        } else if self.sel.is_some_and(|(a, b)| a.0.max(b.0) >= l.view.lines.len()) {
            self.sel = None;
        }
        if let Some(f) = &mut self.find {
            f.done = None;
        }
        self.doc = Some(l.view);
    }

    /// Reads what shows once more: the index may have changed, which the file doesn't tell.
    pub(super) fn again(&self) {
        let _ = self.tx.send(Req::Again);
    }

    pub(super) fn close(&mut self) {
        let _ = self.tx.send(Req::Close);
        let _ = lock(&self.loaded).take();
        (self.doc, self.loading, self.tex, self.sel, self.jump, self.mark, self.find, self.rows) = (None, false, None, None, None, None, None, None);
        self.back.clear();
        self.forward.clear();
    }

    pub(super) fn active(&self) -> bool {
        self.doc.is_some() || self.loading
    }

    /// A file or folder that was renamed or moved: the one on show is followed.
    pub(super) fn moved(&mut self, from: &Path, to: &Path) {
        let Some(What::File(p)) = self.doc.as_ref().and_then(|d| d.what.clone()) else { return };
        if let Ok(rest) = p.strip_prefix(from) {
            let now = if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) };
            let line = self.mark;
            self.load(What::File(now), line);
        }
    }

    fn formatted(&self) -> bool {
        self.rendered && self.doc.as_ref().is_some_and(|d| d.markdown.is_some())
    }
}

impl Sidebar {
    /// Opens the viewer on `path` (used by the dev screenshot tool).
    pub fn open_preview(&mut self, path: PathBuf) {
        self.open_preview_at(path, None);
    }

    /// Opens the viewer on `path`, optionally scrolling to and highlighting a 1-based `line`.
    pub fn open_preview_at(&mut self, path: PathBuf, line: Option<usize>) {
        self.note_viewed(&path);
        self.view.show(What::File(path), line);
    }

    /// Screenshot mode: the diff of a changed file of the project. False: the project wasn't read yet.
    pub fn diff_demo(&mut self, rel: &str) -> bool {
        let Some(s) = self.snapshot() else { return false };
        let Some(c) = s.git.as_ref().and_then(|g| g.changes.iter().find(|c| c.rel == rel)) else { return false };
        self.open_diff(&s.root, c);
        true
    }

    pub(super) fn open_diff(&mut self, root: &Path, c: &Change) {
        self.view.show(What::Diff { root: root.to_path_buf(), rel: c.rel.clone(), untracked: c.kind == ChangeKind::Untracked }, None);
    }

    pub fn close_viewer(&mut self) {
        self.view.close();
    }

    /// Esc: closes the search in the file first, then the viewer.
    pub fn viewer_escape(&mut self) {
        // (A comment being written keeps its text; the next Esc closes.)
        if !std::mem::take(&mut self.view.commenting) && self.view.find.take().is_none() {
            self.view.close();
        }
    }

    /// Where the app says how sending a comment went.
    pub fn told(&self) -> impl FnOnce(Result<String, String>) + Send + 'static {
        let (told, ctx) = (self.view.told.clone(), self.ctx.clone());
        move |r| {
            *lock(&told) = Some(r);
            ctx.request_repaint();
        }
    }

    /// The agents in this window that work in the project `abs` is in, those that edited it first.
    fn readers(&self, theme: &Theme, abs: &Path) -> Vec<Reader> {
        let root = |p: &Path| p.ancestors().find(|a| a.join(".git").exists()).map(Path::to_path_buf);
        let Some(here) = abs.parent().and_then(root) else { return vec![] };
        let usage = self.usage.snapshot();
        let data = self.usage_ui.demo.as_ref().or(usage.as_deref().map(|u| &u.agents));
        let edited = |a: &crate::usage_ui::AgentPane| data.and_then(|d| d.get(&a.pgid)).and_then(|d| d.live.as_ref()).is_some_and(|l| l.changed.iter().any(|c| Path::new(c) == abs));
        let mut all: Vec<_> = self.agents.iter().filter(|a| a.window.is_none()).filter_map(|a| Some((a, self.agent_dirs.0.get(&a.pgid).filter(|d| root(d).as_ref() == Some(&here))?))).collect();
        all.sort_by_key(|(a, _)| !edited(a));
        all.into_iter().map(|(a, d)| Reader { pane: a.pane, name: if a.name.is_empty() { a.tool.to_string() } else { a.name.clone() }, color: crate::theme::agent_hue(theme, a.hue.unwrap_or(0)), dir: d.clone() }).collect()
    }

    pub fn viewer_active(&self) -> bool {
        self.view.active()
    }

    /// Takes a file or diff that has loaded for the viewer.
    pub fn take_loaded(&mut self) {
        self.view.take_loaded();
    }

    /// The characters past ASCII of a file that has just loaded, for the fonts to have them.
    pub fn new_chars(&mut self) -> String {
        self.view.doc.as_mut().map(|d| std::mem::take(&mut d.odd)).unwrap_or_default()
    }

    /// Screenshot mode: searches the file on show.
    pub fn viewer_find(&mut self, query: &str) {
        self.view.find = Some(Find { query: query.into(), ..Default::default() });
    }

    /// The change git sees in `abs`, as the viewer shows it.
    fn change_of(&self, abs: &Path) -> Option<(What, ChangeKind)> {
        let s = self.shown.as_ref()?;
        let c = s.git.as_ref()?.changes.iter().find(|c| abs.strip_prefix(&s.root).is_ok_and(|r| r.as_os_str() == c.rel.as_str()))?;
        Some((What::Diff { root: s.root.clone(), rel: c.rel.clone(), untracked: c.kind == ChangeKind::Untracked }, c.kind))
    }

    /// The changed file before or after the one whose diff shows.
    fn next_change(&self, abs: &Path, by: i32) -> Option<What> {
        let s = self.shown.as_ref()?;
        let list = &s.git.as_ref()?.changes;
        let at = list.iter().position(|c| s.root.join(&c.rel) == abs)? as i32 + by;
        let c = list.get(usize::try_from(at).ok()?)?;
        Some(What::Diff { root: s.root.clone(), rel: c.rel.clone(), untracked: c.kind == ChangeKind::Untracked })
    }

    /// The viewer's contents in `ui`, sized by its container: what is shown, where it is and what can be done with it, then
    /// the file, diff, image or Markdown. Clicks the app carries out go to `actions`. Returns true when it asks to
    /// be closed.
    pub fn viewer_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, actions: &mut Vec<UiAction>) -> bool {
        if self.view.doc.is_none() {
            ui.centered_and_justified(|ui| ui.label(RichText::new("Loading…").color(theme.muted)));
            return false;
        }
        let mut todo = vec![];
        self.view.keys(ui, &mut todo);
        let change = self.view.doc.as_ref().and_then(|d| self.change_of(&d.abs));
        let base = self.cwd.clone().unwrap_or_default();
        self.view.head(ui, theme, change, &base, &mut todo);
        self.view.find_bar(ui, theme);
        ui.add_space(6.0);
        // ---- under it: what was last done, and the comment on the selected lines
        let all = ui.available_rect_before_wrap();
        let notice_h = if self.ex.notice_shows() { self.notice_height(ui, all.width()) } else { 0.0 };
        let quote = self.view.quote();
        let readers = if quote.is_some() { self.view.doc.as_ref().map(|d| self.readers(theme, &d.abs)).unwrap_or_default() } else { vec![] };
        let bar_h = if readers.is_empty() { 0.0 } else { 42.0 };
        let split = |a: f32, b: f32| Rect::from_min_max(pos2(all.min.x, a), pos2(all.max.x, b));
        let end = all.max.y - notice_h - bar_h;
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(split(all.min.y, end)));
        self.view.body(&mut body, theme, &mut todo);
        match quote.filter(|_| !readers.is_empty()) {
            Some(q) => self.view.comment_bar(ui, theme, split(end + 6.0, end + bar_h), q, &readers, &mut todo),
            None => self.view.commenting = false,
        }
        if notice_h > 0.0 {
            self.notice(ui, theme, split(all.max.y - notice_h + 6.0, all.max.y));
        }
        ui.allocate_rect(all, Sense::hover());
        let mut close = false;
        for d in todo {
            match d {
                Do::Close => close = true,
                Do::Back => self.view.travel(true),
                Do::Forward => self.view.travel(false),
                Do::Show(w, line) => self.view.show(w, line),
                Do::Step(by) => match self.view.doc.as_ref().and_then(|d| d.what.clone()) {
                    Some(What::File(p)) => drop(self.view.tx.send(Req::Step(p, by))),
                    Some(What::Diff { .. }) => {
                        if let Some(w) = self.view.doc.as_ref().and_then(|d| self.next_change(&d.abs, by)) {
                            self.view.load(w, None);
                        }
                    }
                    None => {}
                },
                Do::Go(t) => match t {
                    LinkTarget::Url(u) => actions.push(UiAction::OpenUrl(u)),
                    LinkTarget::File { path, line, .. } => self.view.show(What::File(path), line),
                    LinkTarget::Dir(p) => self.reveal(&p),
                },
                Do::Link(l) => match self.view.resolve_link(&l) {
                    Some(LinkTarget::Dir(p)) => self.reveal(&p),
                    Some(LinkTarget::Url(u)) => actions.push(UiAction::OpenUrl(u)),
                    Some(LinkTarget::File { path, line, .. }) => self.view.show(What::File(path), line),
                    None => {}
                },
                Do::Reveal(p) => self.reveal(&p),
                Do::Part(at, how) => {
                    let part = self.view.doc.as_ref().and_then(|d| Some((d.what.clone()?, d.hunk(at)?)));
                    if let Some((What::Diff { root, rel, .. }, hunk)) = part {
                        self.change(crate::changes::Job::Hunk { root, rel, hunk, how });
                    }
                }
                Do::Act(a) => {
                    close |= matches!(a, UiAction::Insert(_) | UiAction::Edit(..));
                    actions.push(a);
                }
            }
        }
        close
    }
}

// --------------------------------------------------------------------------------------------- UI

impl Viewer {
    fn typing(&self, ui: &egui::Ui) -> bool {
        ui.memory(|m| (self.find.is_some() && m.has_focus(Id::new("s-term-viewer-find"))) || m.has_focus(Id::new("s-term-viewer-comment")))
    }

    /// The selected lines, whole: from where to where in the file (0 when they are all removed ones), and their text.
    fn quote(&self) -> Option<((u32, u32), Vec<String>)> {
        let v = self.doc.as_ref().filter(|_| !self.formatted())?;
        let (a, b) = self.sel.filter(|(a, b)| a != b)?;
        let (a, mut b) = if a <= b { (a, b) } else { (b, a) };
        if b.1 == 0 && b.0 > a.0 {
            b.0 -= 1;
        }
        let lines = v.lines.get(a.0..=b.0)?;
        let mut nums = (a.0..=b.0).filter(|&i| v.lines[i].0 != LineKind::Del).map(|i| v.nums[i]).filter(|&n| n > 0);
        let first = nums.next().unwrap_or(0);
        Some(((first, nums.next_back().unwrap_or(first)), lines.iter().map(|l| l.1.clone()).collect()))
    }

    /// Sending a comment came to something: words for the notice.
    pub(super) fn take_told(&mut self) -> Option<Result<String, String>> {
        let r = lock(&self.told).take()?;
        self.sending = false;
        if r.is_ok() {
            self.comment.clear();
            self.sel = None;
        }
        Some(r)
    }

    /// Under the file while lines of it are selected: a comment on them, sent to the agent that works on the file.
    fn comment_bar(&mut self, ui: &mut egui::Ui, theme: &Theme, r: Rect, (at, lines): ((u32, u32), Vec<String>), readers: &[Reader], todo: &mut Vec<Do>) {
        let Some(v) = &self.doc else { return };
        let who = readers.iter().find(|r| Some(r.pane) == self.to).unwrap_or(&readers[0]);
        ui.painter().rect(r, 9.0, theme.bar, egui::Stroke::new(1.0_f32, if self.commenting { theme.accent } else { theme.border }));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(6.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
        bar.spacing_mut().item_spacing.x = 8.0;
        let ready = !self.comment.trim().is_empty() && !self.sending;
        let mut go = button(&mut bar, theme, if self.sending { "Sending…" } else { "Send" }, "Types it into the agent's input box, with the lines it is about (Enter)", Tone::Main, ready);
        let left = Rect::from_min_max(r.min + vec2(10.0, 0.0), pos2(bar.min_rect().min.x - 8.0, r.max.y));
        let mut row = ui.new_child(egui::UiBuilder::new().id_salt("s-term-comment").max_rect(left).layout(egui::Layout::left_to_right(egui::Align::Center)));
        row.spacing_mut().item_spacing.x = 8.0;
        // ---- for whom; a click goes to the next one
        let font = FontId::proportional(12.5);
        let name = s_style::chrome::elide_title(row.painter(), &who.name, &font, (left.width() * 0.3).min(180.0));
        let g = row.painter().layout_no_wrap(name, font, theme.ink.primary);
        let (wr, resp) = row.allocate_exact_size(vec2(g.size().x + 14.0, 24.0), if readers.len() > 1 { CLICK } else { Sense::hover() });
        row.painter().circle_filled(pos2(wr.min.x + 4.0, wr.center().y), 3.5, who.color);
        row.painter().galley(pos2(wr.min.x + 13.0, wr.center().y - g.size().y / 2.0), g, theme.ink.primary);
        let resp = resp.on_hover_text(if readers.len() > 1 { "Click to write to another agent in this project" } else { "The agent in this project" });
        let to = if resp.clicked() { readers.iter().cycle().skip_while(|r| r.pane != who.pane).nth(1).map(|r| r.pane) } else { Some(who.pane) };
        // ---- the comment
        let id = Id::new("s-term-viewer-comment");
        let hint = match at {
            (0, _) => "Write to it about these lines".to_string(),
            (a, b) if a == b => format!("Write to it about line {a}"),
            (a, b) => format!("Write to it about lines {}–{}", a.min(b), a.max(b)),
        };
        let field = row.add(egui::TextEdit::singleline(&mut self.comment).id(id).hint_text(RichText::new(hint).color(theme.ink.tertiary)).frame(false).desired_width(row.available_width()).font(FontId::proportional(13.0)));
        go |= ready && field.lost_focus() && row.input(|i| i.key_pressed(egui::Key::Enter));
        self.commenting = field.has_focus();
        self.to = to;
        if go {
            let path = v.abs.strip_prefix(&who.dir).unwrap_or(&v.abs).to_string_lossy().into_owned();
            self.sending = true;
            todo.push(Do::Act(UiAction::Tell(who.pane, crate::changes::comment(&path, at, &lines, &self.comment))));
        }
    }

    fn keys(&mut self, ui: &mut egui::Ui, todo: &mut Vec<Do>) {
        use egui::{Key, Modifiers};
        let typing = self.typing(ui);
        let hit = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
        if hit(Modifiers::CTRL, Key::F) {
            let seed = self.doc.as_ref().and_then(|v| sel_text(v, self.sel)).filter(|s| !s.contains('\n') && s.len() < 200);
            let f = self.find.get_or_insert_with(Find::default);
            f.focus = true;
            if let Some(s) = seed {
                f.query = s;
            }
        }
        if hit(Modifiers::ALT, Key::ArrowLeft) {
            todo.push(Do::Back);
        }
        if hit(Modifiers::ALT, Key::ArrowRight) {
            todo.push(Do::Forward);
        }
        if hit(Modifiers::ALT, Key::ArrowUp) {
            todo.push(Do::Step(-1));
        }
        if hit(Modifiers::ALT, Key::ArrowDown) {
            todo.push(Do::Step(1));
        }
        if hit(Modifiers::ALT, Key::Z) {
            self.wrap ^= true;
        }
        if self.find.is_some() {
            let back = hit(Modifiers::SHIFT, Key::F3) || (typing && hit(Modifiers::SHIFT, Key::Enter));
            let on = hit(Modifiers::NONE, Key::F3) || (typing && hit(Modifiers::NONE, Key::Enter));
            if back || on {
                self.next_hit(if back { -1 } else { 1 });
            }
        }
        let mut to = None;
        let (line, page) = (45.0, (self.page - 40.0).max(40.0));
        if hit(Modifiers::NONE, Key::PageDown) {
            to = Some(self.offset + page);
        }
        if hit(Modifiers::NONE, Key::PageUp) {
            to = Some(self.offset - page);
        }
        if !typing {
            if hit(Modifiers::SHIFT, Key::Space) {
                to = Some(self.offset - page);
            }
            for (k, y) in [(Key::ArrowDown, self.offset + line), (Key::ArrowUp, self.offset - line), (Key::Space, self.offset + page), (Key::Home, 0.0), (Key::End, f32::INFINITY)] {
                if hit(Modifiers::NONE, k) {
                    to = Some(y);
                }
            }
        }
        if to.is_some() {
            self.go = to;
        }
    }

    fn next_hit(&mut self, by: i32) {
        let Some(f) = &mut self.find else { return };
        if f.hits.is_empty() {
            return;
        }
        f.cur = (f.cur as i32 + by).rem_euclid(f.hits.len() as i32) as usize;
        self.show_hit();
    }

    /// Brings the match Find is at into view, unless it is already.
    fn show_hit(&mut self) {
        let Some(&(line, ..)) = self.find.as_ref().and_then(|f| f.hits.get(f.cur)) else { return };
        self.rendered = false;
        self.jump = None;
        let row_h = 18.0;
        let y = self.rows.as_ref().map_or(line as f32, |r| r.starts.get(line).copied().unwrap_or(0) as f32) * row_h;
        if y < self.offset + 20.0 || y > self.offset + self.page - 40.0 {
            self.go = Some(f32::NAN); // (worked out in `lines`, which knows the rows' height)
        }
    }

    fn head(&mut self, ui: &mut egui::Ui, theme: &Theme, change: Option<(What, ChangeKind)>, base: &Path, todo: &mut Vec<Do>) {
        let Some(v) = &self.doc else { return };
        let width = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
        let short = width < 860.0;
        let tiny = width < 520.0;
        // ---- the ways to look at it; in a narrow viewer they go under its name
        let low = width < 720.0;
        let md = ext_in(&v.abs, MARKDOWN_EXTS);
        let diff = change.as_ref().map(|c| c.0.clone()).filter(|_| v.image.is_none() && (v.is_diff || !v.binary));
        let mut labels = if md { vec![("Preview", "The Markdown, formatted"), ("Source", "The Markdown as it is written")] } else { vec![("File", "The file as it is now")] };
        if diff.is_some() {
            labels.push(("Diff", "What changed since the last commit"));
        }
        let cur = if v.is_diff { labels.len() - 1 } else { usize::from(md && !self.rendered) };
        let views = (labels.len() > 1).then_some((labels, cur));
        let mut picked = None;
        // ---- what can be done with it, from the right; the name gets the rest
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
        {
            let ui = &mut bar;
            ui.spacing_mut().item_spacing.x = 4.0;
            if tool(ui, theme, Pic::I(Icon::Close), "Close (Esc)", (true, false)).clicked() {
                todo.push(Do::Close);
            }
            if labelled(ui, theme, Pic::External, "Open", "with the program your desktop uses for it", short) {
                todo.push(Do::Act(UiAction::OpenExternal(v.abs.clone())));
            }
            if labelled(ui, theme, Pic::I(Icon::FolderOpen), "Open folder", "in the file manager, with this file selected", tiny) {
                todo.push(Do::Act(UiAction::ShowInFolder(v.abs.clone())));
            }
            let text = v.image.is_none() && !v.binary;
            if text && labelled(ui, theme, Pic::I(Icon::Pencil), "Edit", "in your editor, in a pane beside this one (Settings → Explorer)", short) {
                todo.push(Do::Act(UiAction::Edit(v.abs.clone(), (!self.rendered || v.markdown.is_none()).then(|| self.line_in_view()).flatten())));
            }
            if !tiny {
                if tool(ui, theme, Pic::I(Icon::Terminal), "Type the path into the terminal", (true, false)).clicked() {
                    todo.push(Do::Act(UiAction::Insert(Sidebar::insert_text(base, &v.abs))));
                }
                if text {
                    let sel = if self.formatted() { None } else { sel_text(v, self.sel) };
                    let done = self.copied.is_some_and(|t| t.elapsed() < Duration::from_millis(1400));
                    if done {
                        ui.ctx().request_repaint_after(Duration::from_millis(200));
                    }
                    let tip = if sel.is_some() { "Copy the selection (Ctrl+C)" } else { "Copy the whole text" };
                    if tool(ui, theme, if done { Pic::I(Icon::Check) } else { Pic::Copy }, tip, (true, done)).clicked() {
                        todo.push(Do::Act(UiAction::Copy(sel.unwrap_or_else(|| v.text()))));
                        self.copied = Some(Instant::now());
                    }
                    if !self.formatted() && tool(ui, theme, Pic::Wrap, "Wrap long lines (Alt+Z)", (true, self.wrap)).clicked() {
                        self.wrap ^= true;
                    }
                    if tool(ui, theme, Pic::I(Icon::Search), "Find in this file (Ctrl+F)", (true, self.find.is_some())).clicked() {
                        self.find = if self.find.is_some() { None } else { Some(Find { focus: true, ..Default::default() }) };
                    }
                }
            }
            ui.add_space(4.0);
            if !low {
                picked = views.as_ref().and_then(|(labels, cur)| switch(ui, theme, labels, *cur));
            }
        }
        let left = Rect::from_min_max(r.min, pos2((bar.min_rect().min.x - 10.0).max(r.min.x + 40.0), r.max.y));
        // ---- what it is
        let mut ui2 = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(egui::Layout::left_to_right(egui::Align::Center)));
        ui2.set_clip_rect(left.intersect(ui.clip_rect()));
        ui2.spacing_mut().item_spacing.x = 4.0;
        if !self.back.is_empty() || !self.forward.is_empty() {
            if tool(&mut ui2, theme, Pic::I(Icon::ArrowLeft), "Back (Alt+←)", (!self.back.is_empty(), false)).clicked() {
                todo.push(Do::Back);
            }
            if tool(&mut ui2, theme, Pic::I(Icon::ArrowRight), "Forward (Alt+→)", (!self.forward.is_empty(), false)).clicked() {
                todo.push(Do::Forward);
            }
        }
        let (ir, _) = ui2.allocate_exact_size(vec2(18.0, 20.0), Sense::hover());
        let (icon, ic) = file_icon(&v.abs, false, false, theme);
        icons::draw(ui2.painter(), icon, icons::center_rect(ir.center(), 16.0), ic);
        let font = FontId::new(15.0, egui::FontFamily::Name(s_style::fonts::SEMIBOLD.into()));
        let badge = change.as_ref().map(|(_, k)| *k);
        let counts = if v.is_diff { format!("+{}  −{}", v.adds, v.dels) } else { String::new() };
        let room = left.max.x - ui2.cursor().min.x - if badge.is_some() { 24.0 } else { 0.0 } - counts.len() as f32 * 7.5;
        // (The arrows give way to a name that would hardly be there.)
        let steps = room >= 130.0;
        let room = if steps { room - 60.0 } else { room - 4.0 };
        let mut job = egui::text::LayoutJob::simple_singleline(v.title.clone(), font, theme.ink.primary);
        job.wrap = egui::text::TextWrapping { max_width: room.max(30.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let name = ui2.painter().layout_job(job);
        let (nr, resp) = ui2.allocate_exact_size(name.size(), Sense::hover());
        ui2.painter().galley(nr.min, name, theme.ink.primary);
        resp.on_hover_text(v.abs.to_string_lossy());
        if let Some(k) = badge {
            let (b, resp) = ui2.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui2.painter().rect_filled(b, 5.0, k.color(theme).gamma_multiply(0.18));
            ui2.painter().text(b.center(), Align2::CENTER_CENTER, k.badge(), FontId::monospace(11.0), k.color(theme));
            resp.on_hover_text(k.word());
        }
        if v.is_diff {
            ui2.add_space(4.0);
            ui2.label(RichText::new(format!("+{}", v.adds)).monospace().size(12.0).color(c32(theme.palette[2])));
            ui2.label(RichText::new(format!("−{}", v.dels)).monospace().size(12.0).color(c32(theme.palette[1])));
        }
        let word = if v.is_diff { "changed file" } else if v.image.is_some() { "image in the folder" } else { "file in the folder" };
        if steps && tool(&mut ui2, theme, Pic::I(Icon::ArrowUp), &format!("Previous {word} (Alt+↑)"), (true, false)).clicked() {
            todo.push(Do::Step(-1));
        }
        if steps && tool(&mut ui2, theme, Pic::I(Icon::ArrowDown), &format!("Next {word} (Alt+↓)"), (true, false)).clicked() {
            todo.push(Do::Step(1));
        }
        // ---- where it is: each folder shows itself in the Explorer
        let (below, _) = ui.allocate_exact_size(vec2(width, if low && views.is_some() { 26.0 } else { 18.0 }), Sense::hover());
        let mut end = below.max.x;
        if let Some((labels, cur)) = views.as_ref().filter(|_| low) {
            let mut right = ui.new_child(egui::UiBuilder::new().max_rect(below).layout(egui::Layout::right_to_left(egui::Align::Center)));
            picked = switch(&mut right, theme, labels, *cur);
            end = right.min_rect().min.x - 10.0;
        }
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(Rect::from_min_max(below.min, pos2(end, below.max.y))).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let mut facts = vec![];
            if v.image.is_some() {
                facts.push(format!("{}×{}", v.dims.0, v.dims.1));
            } else if !v.lines.is_empty() && !v.is_diff {
                facts.push(format!("{} line{}", v.lines.len(), if v.lines.len() == 1 { "" } else { "s" }));
            }
            facts.push(crate::files::size(v.size));
            let (when, _) = ago(v.mtime);
            if !when.is_empty() {
                facts.push(if when == "now" { "changed just now".into() } else { format!("changed {when} ago") });
            }
            let lay = |s: &[String]| ui.painter().layout_no_wrap(s.join("  ·  "), FontId::proportional(12.0), theme.ink.tertiary);
            let mut facts_g = lay(&facts);
            // (The last ones go first when there is no room.)
            while facts.len() > 1 && facts_g.size().x > ui.available_width() * 0.5 {
                facts.pop();
                facts_g = lay(&facts);
            }
            let facts = facts_g;
            if let Some(dir) = v.abs.parent() {
                let room = (ui.available_width() - facts.size().x - 20.0).max(80.0);
                if let Some(d) = crumbs(ui, theme, dir, 12.0, theme.ink.secondary, room) {
                    todo.push(Do::Reveal(if d == dir { v.abs.clone() } else { d }));
                }
            }
            let (fr, _) = ui.allocate_exact_size(facts.size(), Sense::hover());
            ui.painter().galley(fr.min, facts, theme.ink.tertiary);
        });
        if let Some(i) = picked {
            let line = self.line_in_view().filter(|&l| l > 1);
            match diff.filter(|_| i + 1 == views.map_or(0, |v| v.0.len())) {
                Some(what) => todo.push(Do::Show(what, line)),
                None => {
                    if md {
                        self.rendered = i == 0;
                        self.sel = None;
                    }
                    if v.is_diff {
                        todo.push(Do::Show(What::File(v.abs.clone()), line));
                    }
                }
            }
        }
    }

    fn find_bar(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let (Some(f), Some(v)) = (&mut self.find, &self.doc) else { return };
        ui.add_space(6.0);
        let (mut step, mut close) = (0, false);
        let id = Id::new("s-term-viewer-find");
        egui::Frame::none().fill(theme.bar).stroke(egui::Stroke::new(1.0_f32, theme.border)).rounding(8.0).inner_margin(egui::Margin::symmetric(8.0, 2.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let (ir, _) = ui.allocate_exact_size(vec2(16.0, 24.0), Sense::hover());
                icons::draw(ui.painter(), Icon::Search, icons::center_rect(ir.center(), 13.0), theme.ink.tertiary);
                let w = (ui.available_width() - 170.0).clamp(80.0, 420.0);
                let resp = ui.add(egui::TextEdit::singleline(&mut f.query).id(id).hint_text("Find in this file").frame(false).desired_width(w).font(FontId::proportional(13.0)));
                if std::mem::take(&mut f.focus) {
                    select_all(ui, &resp, &f.query);
                }
                let n = f.hits.len();
                let (text, ink) = match (f.query.is_empty(), n) {
                    (true, _) => (String::new(), theme.ink.tertiary),
                    (_, 0) => ("No matches".into(), c32(theme.palette[1])),
                    _ => (format!("{} of {n}{}", f.cur + 1, if n == MAX_HITS { "+" } else { "" }), theme.ink.secondary),
                };
                let g = ui.painter().layout_no_wrap(text, FontId::proportional(12.0), ink);
                let (gr, _) = ui.allocate_exact_size(vec2(84.0, 20.0), Sense::hover());
                ui.painter().galley(pos2(gr.max.x - g.size().x, gr.center().y - g.size().y / 2.0), g, ink);
                if tool(ui, theme, Pic::I(Icon::ArrowUp), "Previous match (Shift+Enter)", (n > 0, false)).clicked() {
                    step = -1;
                }
                if tool(ui, theme, Pic::I(Icon::ArrowDown), "Next match (Enter)", (n > 0, false)).clicked() {
                    step = 1;
                }
                close = tool(ui, theme, Pic::I(Icon::Close), "Close (Esc)", (true, false)).clicked();
            });
        });
        if f.done.as_ref() != Some(&f.query) {
            let first = f.done.is_some() || !f.query.is_empty();
            let from = self.rows.as_ref().map_or(0, |r| r.at(((self.offset / 18.0) as usize).min(r.total().saturating_sub(1))).0);
            f.run(v, from);
            if first {
                self.show_hit();
            }
        }
        if step != 0 {
            self.next_hit(step);
        }
        if close {
            self.find = None;
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, theme: &Theme, todo: &mut Vec<Do>) {
        let formatted = self.formatted();
        let Some(v) = &self.doc else { return };
        if v.binary || (v.note.is_some() && v.lines.is_empty()) {
            return card(ui, theme, v, todo);
        }
        if let Some(n) = &v.note {
            ui.horizontal(|ui| {
                ui.label(RichText::new(n).size(12.5).color(theme.ink.secondary));
                if ui.add(egui::Label::new(RichText::new("Open all of it").size(12.5).color(theme.accent)).sense(CLICK)).clicked() {
                    todo.push(Do::Act(UiAction::OpenExternal(v.abs.clone())));
                }
            });
            ui.add_space(4.0);
        }
        if v.image.is_some() {
            return self.image(ui, theme);
        }
        match (&v.markdown, formatted) {
            (Some(md), true) => {
                let go = self.go.take();
                let (link, offset, page) = markdown(ui, theme, &mut self.md, md, &v.abs, go.map(|y| if y.is_nan() { 0.0 } else { y }));
                (self.offset, self.page) = (offset, page);
                todo.extend(link.map(Do::Link));
            }
            _ if v.lines.is_empty() => {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("This file is empty").color(theme.ink.secondary)));
            }
            _ => self.lines(ui, theme, todo),
        }
    }

    /// The image as large as fits (never past twice its size), or as the wheel scaled it, on a checkerboard.
    fn image(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let Some(img) = self.doc.as_ref().and_then(|v| v.image.as_ref()) else { return };
        let dims = self.doc.as_ref().map_or((1, 1), |v| v.dims);
        let tex = self.tex.get_or_insert_with(|| ui.ctx().load_texture("s-term-viewer-image", img.clone(), egui::TextureOptions::LINEAR));
        let avail = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(avail, CLICK_DRAG);
        // One pixel of the image is one of the screen at 100 %.
        let size = vec2(dims.0.max(1) as f32, dims.1.max(1) as f32) / ui.ctx().pixels_per_point();
        let fit = (avail.width() / size.x).min(avail.height() / size.y).min(2.0);
        let mut scale = self.zoom.unwrap_or(fit);
        if resp.double_clicked() {
            self.zoom = if self.zoom.is_some() { None } else { Some(1.0) };
            self.pan = egui::Vec2::ZERO;
            scale = self.zoom.unwrap_or(fit);
        } else if let Some(at) = resp.hover_pos() {
            let by = ui.input(|i| i.zoom_delta() * (i.smooth_scroll_delta.y / 240.0).exp());
            if (by - 1.0).abs() > 0.0005 {
                let to = (scale * by).clamp(fit.min(0.05), 32.0_f32.max(fit));
                // What is under the pointer stays under it.
                let from_middle = at - avail.center();
                self.pan = from_middle - (from_middle - self.pan) * (to / scale);
                self.zoom = Some(to);
                scale = to;
            }
        }
        let shown = size * scale;
        let slack = ((shown - avail.size()) / 2.0).max(egui::Vec2::ZERO);
        if resp.dragged() {
            self.pan += resp.drag_delta();
        }
        self.pan = self.pan.clamp(-slack, slack);
        if slack != egui::Vec2::ZERO && resp.hovered() {
            ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
        let r = Rect::from_center_size(avail.center() + self.pan, shown);
        let p = ui.painter().with_clip_rect(avail);
        // Checkerboard so transparency is visible.
        let cell = 10.0;
        let (a, b) = (lerp_color(theme.ink.primary, c32(theme.bg), 0.90), lerp_color(theme.ink.primary, c32(theme.bg), 0.84));
        let seen = r.intersect(avail);
        p.rect_filled(seen, 0.0, a);
        let first = |from: f32, to: f32| ((from - to) / cell).floor() as i32;
        for j in first(seen.min.y, r.min.y)..=first(seen.max.y, r.min.y) {
            for i in (first(seen.min.x, r.min.x)..=first(seen.max.x, r.min.x)).filter(|i| (i + j) % 2 != 0) {
                p.rect_filled(Rect::from_min_size(r.min + vec2(i as f32 * cell, j as f32 * cell), vec2(cell, cell)).intersect(seen), 0.0, b);
            }
        }
        p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        p.rect_stroke(r, 0.0, egui::Stroke::new(1.0_f32, theme.rim));
        let g = p.layout_no_wrap(format!("{:.0}%", scale * 100.0), FontId::proportional(12.0), theme.ink.primary);
        let b = Rect::from_min_size(avail.max - g.size() - vec2(24.0, 18.0), g.size() + vec2(16.0, 8.0));
        p.rect_filled(b, 7.0, theme.elevated.gamma_multiply(0.92));
        p.galley(b.min + vec2(8.0, 4.0), g, theme.ink.primary);
        resp.on_hover_text_at_pointer("Scroll to zoom, drag to move, double-click for its real size");
    }

    /// The number in the file of the line at the top of the view (the marked one while it shows), for the editor and
    /// for switching between file and diff.
    fn line_in_view(&self) -> Option<usize> {
        let (v, rows) = (self.doc.as_ref()?, self.rows.as_ref()?);
        if rows.total() == 0 {
            return None;
        }
        let row = |y: f32| rows.at(((y.max(0.0) / ROW) as usize).min(rows.total() - 1)).0;
        let (top, end) = (row(self.offset), row(self.offset + self.page));
        if let Some(m) = self.mark.filter(|&m| (top..=end).contains(&v.index_of(m))) {
            return Some(m);
        }
        (top..=end).find(|&i| v.nums[i] > 0 && v.lines[i].0 != LineKind::Del).map(|i| v.nums[i] as usize)
    }

    /// File or diff lines with mouse selection (drag, double-click word, triple-click line, shift-click to extend,
    /// Ctrl+A), links to Ctrl+click, and the matches of Find.
    fn lines(&mut self, ui: &mut egui::Ui, theme: &Theme, todo: &mut Vec<Do>) {
        let Some(v) = &self.doc else { return };
        let font = FontId::monospace(13.0);
        // (egui puts each character on a whole pixel.)
        let ppp = ui.ctx().pixels_per_point();
        let cw = (ui.fonts(|f| f.glyph_width(&font, 'M')) * ppp).round() / ppp;
        let n = v.lines.len();
        let digits = v.nums.iter().rev().take(2000).max().copied().unwrap_or(1).max(1).ilog10() as f32 + 1.0;
        let gutter = cw * (digits + 2.0) + 8.0;
        let len = |i: usize| v.lens[i] as usize;
        let room = ui.available_width() - gutter - 28.0;
        let cols = if self.wrap { ((room / cw) as usize).max(16) } else { usize::MAX };
        if self.rows.as_ref().is_none_or(|r| r.cols != cols) {
            // (The line at the top stays there when the wrapping changes.)
            let top = self.rows.as_ref().filter(|r| r.total() > 0).map(|r| r.at(((self.offset / ROW) as usize).min(r.total() - 1)).0);
            let rows = Rows::new(&v.lens, cols);
            if let Some(t) = top.filter(|_| self.go.is_none()) {
                self.go = Some(rows.starts[t.min(n - 1)] as f32 * ROW);
            }
            self.rows = Some(rows);
        }
        let Some(rows) = &self.rows else { return };
        let content_w = if self.wrap { ui.available_width() } else { (gutter + v.max_len as f32 * cw + 24.0).max(ui.available_width()) };

        let typing = self.typing(ui);
        let (copy_ev, all, mods) = ui.input(|i| (i.events.iter().any(|e| matches!(e, egui::Event::Copy)), i.modifiers.command && i.key_pressed(egui::Key::A), i.modifiers));
        if all && !typing {
            self.sel = Some(((0, 0), (n - 1, len(n - 1))));
        }
        if copy_ev && !typing {
            todo.extend(sel_text(v, self.sel).map(|t| Do::Act(UiAction::Copy(t))));
        }

        let view_h = ui.available_height();
        let third = |line: usize| rows.starts[line.min(n - 1)] as f32 * ROW - view_h * 0.3;
        let to = match (self.jump.take(), self.go.take()) {
            (Some(l), _) => Some(third(v.index_of(l))),
            (_, Some(y)) if y.is_nan() => self.find.as_ref().and_then(|f| f.hits.get(f.cur)).map(|h| third(h.0)),
            (_, y) => y,
        };
        let mut scroll = egui::ScrollArea::both().id_salt(("s-term-viewer-lines", &v.abs, v.is_diff)).auto_shrink(false).drag_to_scroll(false);
        if let Some(y) = to {
            scroll = scroll.vertical_scroll_offset(y.clamp(0.0, (rows.total() as f32 * ROW - view_h + 12.0).max(0.0)));
        }
        let (sel, link) = (&mut self.sel, &mut self.link);
        let (mark, find) = (self.mark.filter(|_| !v.is_diff), self.find.as_ref());
        let out = scroll.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            let total = vec2(content_w, ROW * rows.total() as f32);
            ui.allocate_rect(Rect::from_min_size(origin, total), Sense::hover());
            let hit_rect = Rect::from_min_size(origin, total.max(viewport.max.to_vec2()));
            let resp = ui.interact(hit_rect, ui.id().with("s-term-viewer-sel"), CLICK_DRAG);
            let hit = |p: egui::Pos2, round: f32| -> (usize, usize) {
                let y = p.y - origin.y;
                if y < 0.0 {
                    return (0, 0);
                }
                let row = (y / ROW) as usize;
                if row >= rows.total() {
                    return (n - 1, len(n - 1));
                }
                let (line, sub) = rows.at(row);
                let x = ((p.x - origin.x - gutter) / cw + round).floor().max(0.0) as usize;
                let before = if sub == 0 { 0 } else { sub * rows.cols };
                (line, (before + x.min(rows.cols)).min(len(line)))
            };

            // ---- a link under the pointer, with Ctrl
            let over = resp.hover_pos().filter(|_| mods.ctrl && !mods.alt).map(|p| hit(p, 0.0)).filter(|&(l, c)| c < len(l) && len(l) <= LONG_LINE);
            if let Some(at) = over.filter(|at| link.as_ref().is_none_or(|l| l.0 != *at)) {
                let cs: Vec<char> = v.lines[at.0].1.chars().collect();
                *link = Some((at, crate::links::detect_in_line(&cs, at.1, v.abs.parent()).map(|(a, b, t, _)| (a, b + 1, t))));
            }
            let target = link.as_ref().filter(|l| Some(l.0) == over).and_then(|l| l.1.as_ref().map(|t| (l.0 .0, t)));
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(if target.is_some() { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Text });
            }
            if let (Some((_, (.., t))), true) = (target, resp.clicked()) {
                todo.push(Do::Go(t.clone()));
            } else if let Some(pos) = resp.interact_pointer_pos().filter(|_| !resp.secondary_clicked() && !ui.input(|i| i.pointer.secondary_down())) {
                let at = hit(pos, 0.5);
                if resp.triple_clicked() {
                    *sel = Some(((at.0, 0), (at.0, len(at.0))));
                } else if resp.double_clicked() {
                    let (a, b) = word_at(&v.lines[at.0].1, hit(pos, 0.0).1);
                    *sel = Some(((at.0, a), (at.0, b)));
                } else if resp.drag_started() {
                    let from = ui.input(|i| i.pointer.press_origin()).map(|p| hit(p, 0.5)).unwrap_or(at);
                    let anchor = match *sel {
                        Some((a, _)) if mods.shift => a,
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
                        Some((a, _)) if mods.shift => Some((a, at)),
                        _ => None,
                    };
                }
            }

            let ordered = sel.map(|(a, b)| if a <= b { (a, b) } else { (b, a) }).filter(|(a, b)| a != b);
            let first = ((viewport.min.y / ROW).floor().max(0.0) as usize).min(rows.total());
            let last = ((viewport.max.y / ROW).ceil() as usize + 1).min(rows.total());
            let lang = if v.is_diff { crate::syntax::Lang::Plain } else { crate::syntax::Lang::from_path(&v.abs) };
            let (green, red) = (c32(theme.palette[2]), c32(theme.palette[1]));
            let p = ui.painter();
            // Characters `a..b` (a fraction past the end counts) of line `i`, as a rect for each of its rows in view.
            let spans = |i: usize, a: f32, b: f32, paint: &mut dyn FnMut(Rect)| {
                let start = rows.starts[i] as usize;
                for row in start.max(first)..(rows.starts[i + 1] as usize).min(last) {
                    let from = if row == start { 0.0 } else { ((row - start) * rows.cols) as f32 };
                    let to = if row + 1 == rows.starts[i + 1] as usize { f32::INFINITY } else { from + rows.cols as f32 };
                    let (x0, x1) = (a.max(from), b.min(to));
                    if x1 > x0 {
                        let y = origin.y + row as f32 * ROW;
                        let x = origin.x + gutter - from * cw;
                        paint(Rect::from_min_max(pos2(x + x0 * cw, y), pos2(x + x1 * cw, y + ROW)));
                    }
                }
            };
            if first >= last {
                return;
            }
            for i in rows.at(first).0..=rows.at(last - 1).0 {
                let (kind, text) = &v.lines[i];
                let start = rows.starts[i] as usize;
                let r = Rect::from_min_size(origin + vec2(0.0, start as f32 * ROW), vec2(content_w, (rows.starts[i + 1] as usize - start) as f32 * ROW));
                let (bg, fg) = match kind {
                    LineKind::Add => (Some(green.gamma_multiply(0.12)), lerp_color(green, theme.ink.primary, 0.35)),
                    LineKind::Del => (Some(red.gamma_multiply(0.12)), lerp_color(red, theme.ink.primary, 0.35)),
                    LineKind::Hunk => (Some(theme.accent2.gamma_multiply(0.08)), theme.accent2),
                    LineKind::Meta => (None, theme.muted),
                    LineKind::Context => (None, theme.text),
                };
                let marked = mark.is_some_and(|m| m == i + 1);
                if let Some(bg) = bg {
                    p.rect_filled(r, 0.0, bg);
                } else if marked {
                    p.rect_filled(r, 0.0, theme.accent.gamma_multiply(0.16));
                }
                if let Some(((sl, sc), (el, ec))) = ordered.filter(|(a, b)| (a.0..=b.0).contains(&i)) {
                    let a = if i == sl { sc } else { 0 } as f32;
                    // Past the line end, a half cell stands for the selected newline.
                    let b = if i == el { ec as f32 } else { len(i) as f32 + 0.5 };
                    spans(i, a, b, &mut |r| { p.rect_filled(r, 0.0, theme.accent.gamma_multiply(0.32)); });
                }
                if let Some(f) = find {
                    let from = f.hits.partition_point(|h| h.0 < i);
                    for (k, h) in f.hits[from..].iter().enumerate().take_while(|(_, h)| h.0 == i) {
                        let on = from + k == f.cur;
                        spans(i, h.1 as f32, h.2 as f32, &mut |r| { p.rect_filled(r, 2.0, c32(theme.palette[3]).gamma_multiply(if on { 0.6 } else { 0.25 })); });
                    }
                }
                if v.nums[i] > 0 {
                    let ink = if marked { theme.accent } else { theme.muted.gamma_multiply(0.7) };
                    p.text(pos2(r.min.x + gutter - 12.0, r.min.y + ROW / 2.0), Align2::RIGHT_CENTER, v.nums[i].to_string(), font.clone(), ink);
                }
                if len(i) <= LONG_LINE {
                    let mut job = if lang == crate::syntax::Lang::Plain { egui::text::LayoutJob::simple_singleline(text.clone(), font.clone(), fg) } else { crate::syntax::layout_line(text, lang, font.clone(), theme) };
                    job.sections.iter_mut().for_each(|s| s.format.line_height = Some(ROW));
                    job.break_on_newline = false;
                    if rows.cols != usize::MAX {
                        job.wrap = egui::text::TextWrapping { max_width: (rows.cols as f32 + 0.5) * cw, break_anywhere: true, ..Default::default() };
                    }
                    let g = p.layout_job(job);
                    p.with_clip_rect(r.intersect(p.clip_rect())).galley(pos2(r.min.x + gutter, r.min.y - 1.0), g, fg);
                } else {
                    // Only what is in view of it. (A line of single bytes is cut without counting.)
                    for row in start.max(first)..(rows.starts[i + 1] as usize).min(last) {
                        let (from, count) = match rows.cols {
                            usize::MAX => (((viewport.min.x - gutter) / cw).floor().max(0.0) as usize, (viewport.width() / cw) as usize + 2),
                            cols => ((row - start) * cols, cols),
                        };
                        let part: String = if len(i) == text.len() { text[from.min(text.len())..(from + count).min(text.len())].to_string() } else { text.chars().skip(from).take(count).collect() };
                        let x = if rows.cols == usize::MAX { from as f32 * cw } else { 0.0 };
                        p.text(pos2(r.min.x + gutter + x, origin.y + (row as f32 + 0.5) * ROW), Align2::LEFT_CENTER, part, font.clone(), fg);
                    }
                }
                if let Some((_, (a, b, _))) = target.filter(|t| t.0 == i) {
                    spans(i, *a as f32, *b as f32, &mut |r| { p.hline(r.x_range(), r.max.y - 2.0, egui::Stroke::new(1.0_f32, theme.accent)); });
                }
            }
            // ---- what can be done with one part of a diff, at the right end of its first line
            for &(at, side) in v.hunks.iter().filter(|h| (first..last).contains(&(rows.starts[h.0] as usize))) {
                let y = origin.y + rows.starts[at] as f32 * ROW;
                let mut x = origin.x + viewport.max.x - 8.0;
                let all: &[(&str, How, &str)] = match side {
                    Side::Unstaged => &[("Discard", How::Discard, "Throws away this part of the changes"), ("Stage", How::Stage, "Puts this part in the next commit")],
                    Side::Staged => &[("Unstage", How::Unstage, "Takes this part out of the next commit")],
                };
                for (label, how, tip) in all {
                    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(11.5), theme.ink.primary);
                    let r = Rect::from_min_max(pos2(x - g.size().x - 14.0, y + 0.5), pos2(x, y + ROW - 0.5));
                    x = r.min.x - 5.0;
                    let b = ui.interact(r, ui.id().with(("s-term-hunk", at, label)), CLICK);
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, *label));
                    ui.painter().rect_filled(r, 5.0, if b.hovered() { lerp_color(theme.header_focused, theme.ink.primary, 0.12) } else { theme.header_focused });
                    ui.painter().galley(pos2(r.min.x + 7.0, r.center().y - g.size().y / 2.0), g, if *how == How::Discard { lerp_color(red, theme.ink.primary, 0.35) } else { theme.ink.primary });
                    if b.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if b.on_hover_text(*tip).clicked() {
                        todo.push(Do::Part(at, *how));
                    }
                }
            }
            let text = sel_text(v, *sel);
            resp.context_menu(|ui| {
                let at = ui.input(|i| i.pointer.press_origin()).unwrap_or(origin);
                let menu = ui.id().with("line");
                // The line the menu was opened on, not the one under the pointer now.
                let line = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(menu, || hit(at, 0.0).0));
                let num = v.nums.get(line).copied().filter(|&x| x > 0).map(|x| x as usize);
                let mut item = |ui: &mut egui::Ui, on: bool, label: &str, act: &mut dyn FnMut() -> Do| {
                    if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                        todo.push(act());
                        ui.close_menu();
                    }
                };
                item(ui, text.is_some(), "Copy  (Ctrl+C)", &mut || Do::Act(UiAction::Copy(text.clone().unwrap_or_default())));
                item(ui, true, "Copy all", &mut || Do::Act(UiAction::Copy(v.text())));
                ui.separator();
                if let Some(l) = num {
                    item(ui, true, &format!("Edit at line {l}"), &mut || Do::Act(UiAction::Edit(v.abs.clone(), Some(l))));
                    item(ui, true, "Copy path and line", &mut || Do::Act(UiAction::Copy(format!("{}:{l}", v.abs.display()))));
                }
                item(ui, true, "Open folder", &mut || Do::Act(UiAction::ShowInFolder(v.abs.clone())));
                item(ui, true, "Show in Explorer", &mut || Do::Reveal(v.abs.clone()));
            });
            if !resp.context_menu_opened() {
                let menu = ui.id().with("line");
                ui.data_mut(|d| d.remove::<usize>(menu));
            }
        });
        (self.offset, self.page) = (out.state.offset.y, out.inner_rect.height());
    }

    /// Where a link in the Markdown file on show goes: an address, a file or folder beside it, or a heading in it.
    fn resolve_link(&mut self, link: &str) -> Option<LinkTarget> {
        if crate::links::is_web(link) {
            return Some(LinkTarget::Url(link.into()));
        }
        let v = self.doc.as_ref()?;
        let (path, anchor) = link.split_once('#').map_or((link, None), |(p, a)| (p, Some(a)));
        let abs = if path.is_empty() {
            v.abs.clone()
        } else if path.starts_with("file:") {
            crate::files::from_uri(path)?
        } else {
            // (Written as in an address: `my%20file.md`.)
            let path = crate::files::from_uri(&format!("file:///{path}"))?;
            let path = path.strip_prefix("/").unwrap_or(&path);
            let dir = v.abs.parent()?;
            // `/docs/a.md` starts at the repository, as GitHub reads it.
            let root = dir.ancestors().find(|d| d.join(".git").exists()).unwrap_or(dir);
            if link.starts_with('/') && !link.starts_with("//") { root.join(path.strip_prefix("/").unwrap_or(path)) } else { dir.join(path) }
        };
        let abs = tidy(&abs);
        if abs.is_dir() {
            return Some(LinkTarget::Dir(abs));
        }
        if !abs.exists() {
            return None;
        }
        let line = anchor.filter(|a| !a.is_empty()).and_then(|a| {
            a.strip_prefix('L').and_then(|l| l.split('-').next()?.parse().ok()).or_else(|| heading_line(&std::fs::read_to_string(&abs).ok()?, a))
        });
        Some(LinkTarget::File { path: abs, line, col: None })
    }
}

/// A row of text, in points. (Whole, so that rows meet without seams.)
const ROW: f32 = 18.0;

/// `a/b/../c` as `a/c`, without asking the disk.
fn tidy(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => drop(out.pop()),
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// The line of the heading that `#anchor` names, as GitHub makes anchors: lower case, `-` for spaces, no punctuation.
fn heading_line(md: &str, anchor: &str) -> Option<usize> {
    let slug = |s: &str| s.trim().to_lowercase().chars().filter_map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { Some(c) } else if c == ' ' { Some('-') } else { None }).collect::<String>();
    let want = anchor.to_lowercase();
    let mut fenced = false;
    md.lines().position(|l| {
        fenced ^= l.trim_start().starts_with("```");
        !fenced && l.starts_with('#') && slug(l.trim_start_matches('#')) == want
    }).map(|i| i + 1)
}

/// What can't be shown, said: what it is, how large, and what else can open it.
fn card(ui: &mut egui::Ui, theme: &Theme, v: &FileView, todo: &mut Vec<Do>) {
    let h = ui.available_height();
    ui.vertical_centered(|ui| {
        ui.add_space((h * 0.5 - 110.0).max(16.0));
        let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
        let (icon, ic) = file_icon(&v.abs, false, false, theme);
        ui.painter().rect_filled(r, 16.0, theme.header);
        icons::draw(ui.painter(), icon, icons::center_rect(r.center(), 34.0), ic);
        ui.add_space(10.0);
        ui.label(RichText::new(&v.title).size(15.0).strong().color(theme.ink.primary));
        let kind = v.abs.extension().and_then(|e| e.to_str()).filter(|e| e.len() <= 5).map_or("Binary file".into(), |e| format!("{} file", e.to_uppercase()));
        let text = v.note.clone().unwrap_or_else(|| format!("{kind}, {}. S-term can't show what is in it.", crate::files::size(v.size)));
        ui.label(RichText::new(text).size(13.0).color(theme.ink.secondary));
        ui.add_space(12.0);
        ui.allocate_ui_with_layout(vec2(330.0, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            if v.abs.exists() && labelled(ui, theme, Pic::External, "Open with its program", "the one your desktop uses for it", false) {
                todo.push(Do::Act(UiAction::OpenExternal(v.abs.clone())));
            }
            if labelled(ui, theme, Pic::I(Icon::FolderOpen), "Open folder", "in the file manager", false) {
                todo.push(Do::Act(UiAction::ShowInFolder(v.abs.clone())));
            }
        });
    });
}

/// Formatted Markdown in a readable centered column; its text is selectable like any label.
/// A code line or table row wider than the column scrolls sideways inside the viewer instead of widening it.
/// Returns the link clicked, as written, and how far it is scrolled with how much in view.
pub(super) fn markdown(ui: &mut egui::Ui, theme: &Theme, cache: &mut egui_commonmark::CommonMarkCache, md: &str, file: &Path, go: Option<f32>) -> (Option<String>, f32, f32) {
    // (The fonts have no glyph for the mark that asks for an emoji's coloured form.)
    let md = &if md.contains('\u{fe0f}') { std::borrow::Cow::Owned(md.replace('\u{fe0f}', "")) } else { md.into() };
    let opened = ui.ctx().output(|o| o.open_url.is_some());
    let mut scroll = egui::ScrollArea::both().id_salt(("s-term-viewer-md", file)).auto_shrink(false);
    if let Some(y) = go {
        // (egui holds it to the end.)
        scroll = scroll.vertical_scroll_offset(y.clamp(0.0, 1e7));
    }
    let out = scroll.show(ui, |ui| {
        let avail = ui.available_width();
        let w = avail.min(920.0);
        ui.horizontal_top(|ui| {
            ui.add_space(((avail - w) / 2.0).max(0.0));
            ui.vertical(|ui| {
                ui.set_width(w);
                let style = ui.style_mut();
                style.interaction.selectable_labels = true;
                style.url_in_tooltip = true;
                // Bold and headings in the full ink, over text a little quieter: egui has no bold face to switch to.
                style.visuals.widgets.noninteractive.fg_stroke.color = lerp_color(theme.ink.primary, theme.ink.secondary, 0.55);
                style.visuals.widgets.active.fg_stroke.color = theme.ink.primary;
                style.visuals.hyperlink_color = theme.accent;
                // Pictures are named from the file's folder.
                let dir = file.parent().map(|d| format!("file://{}/", d.display())).unwrap_or_else(|| "file://".into());
                egui_commonmark::CommonMarkViewer::new().default_implicit_uri_scheme(dir).max_image_width(Some(w as usize)).show(ui, cache, md);
                ui.add_space(24.0);
            });
        });
    });
    // A link is for the viewer to follow: egui would hand `docs/setup.md` to the browser.
    let link = if opened { None } else { ui.ctx().output_mut(|o| o.open_url.take()).map(|o| o.url) };
    (link, out.state.offset.y, out.inner_rect.height())
}

/// Puts the keyboard in a text field, all of it selected.
pub(super) fn select_all(ui: &egui::Ui, resp: &egui::Response, text: &str) {
    resp.request_focus();
    let mut st = egui::TextEdit::load_state(ui.ctx(), resp.id).unwrap_or_default();
    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()))));
    st.store(ui.ctx(), resp.id);
}

/// The selected text, or `None` when nothing is selected.
pub(super) fn sel_text(v: &FileView, sel: Option<Sel>) -> Option<String> {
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
pub(super) fn word_at(line: &str, col: usize) -> (usize, usize) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn view(lines: &[&str], diff: bool) -> FileView {
        classify(lines.iter().map(|l| l.to_string()), diff)
    }

    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("s-term-view-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    #[test]
    fn long_lines_wrap_into_rows() {
        let r = Rows::new(&[0, 10, 11, 25], 10);
        assert_eq!(r.total(), 1 + 1 + 2 + 3);
        assert_eq!((r.at(0), r.at(1), r.at(2), r.at(3), r.at(6)), ((0, 0), (1, 0), (2, 0), (2, 1), (3, 2)));
        let one = Rows::new(&[0, 10, 11, 25], usize::MAX);
        assert_eq!((one.total(), one.at(3)), (4, (3, 0)));
    }

    #[test]
    fn a_diff_knows_the_lines_numbers() {
        let v = view(&["diff --git a/x b/x", "--- a/x", "+++ b/x", "@@ -10,3 +10,4 @@ fn f()", " one", "-two", "+TWO", "++more", " three", "\\ No newline at end of file"], true);
        assert_eq!(v.nums, [0, 0, 0, 0, 10, 11, 11, 12, 13, 0]);
        // A line of a file that starts with signs is no header once the hunk began.
        assert_eq!((v.adds, v.dels, v.lines[1].0, v.lines[7].0), (2, 1, LineKind::Meta, LineKind::Add));
        assert_eq!((v.index_of(12), v.index_of(13), v.index_of(99), v.index_of(1)), (7, 8, 8, 0));
    }

    #[test]
    fn find_minds_capitals_only_when_there_are_some() {
        let v = view(&["Foo foo", "xfoofoo", "é Foo"], false);
        assert_eq!(find_all(&v, "foo"), [(0, 0, 3), (0, 4, 7), (1, 1, 4), (1, 4, 7), (2, 2, 5)]);
        assert_eq!(find_all(&v, "Foo"), [(0, 0, 3), (2, 2, 5)]);
        assert!(find_all(&v, "").is_empty());
    }

    #[test]
    fn a_heading_is_found_by_its_anchor() {
        let md = "# Title\n\n```\n# Setup\n```\n\n## Setup & use\n\n## Setup\n";
        assert_eq!((heading_line(md, "title"), heading_line(md, "setup--use"), heading_line(md, "setup"), heading_line(md, "no")), (Some(1), Some(7), Some(9), None));
    }

    #[test]
    fn next_and_previous_keep_to_the_same_kind() {
        let d = dir("next");
        for f in ["a.txt", "b.png", "c.txt", "d.png", ".hid"] {
            std::fs::write(d.0.join(f), "x").unwrap();
        }
        assert_eq!(sibling(&d.0.join("a.txt"), 1), Some(d.0.join("c.txt")));
        assert_eq!(sibling(&d.0.join("d.png"), -1), Some(d.0.join("b.png")));
        assert_eq!((sibling(&d.0.join("c.txt"), 1), sibling(&d.0.join("a.txt"), -1)), (None, None));
    }

    #[test]
    fn what_cant_be_shown_says_so() {
        let d = dir("odd");
        std::fs::write(d.0.join("bin"), b"ab\0cd").unwrap();
        assert!(load_preview(&d.0.join("bin")).binary);
        assert!(Command::new("mkfifo").arg(d.0.join("pipe")).status().unwrap().success());
        assert_eq!(load_preview(&d.0.join("pipe")).note.as_deref(), Some("Not a regular file."));
        assert_eq!(load_preview(&d.0).note.as_deref(), Some("This is a folder."));
        assert_eq!(load_preview(&d.0.join("gone")).note.as_deref(), Some("This file isn't there any more."));
        std::fs::write(d.0.join("wide.txt"), b"\xff\xfeh\0i\0\n\0").unwrap();
        assert_eq!(load_preview(&d.0.join("wide.txt")).lines[0].1, "hi");
        std::fs::write(d.0.join("bom.txt"), b"\xef\xbb\xbfhi").unwrap();
        assert_eq!(load_preview(&d.0.join("bom.txt")).lines[0].1, "hi");
        std::fs::write(d.0.join("long.txt"), "x\n".repeat(MAX_LINES + 5)).unwrap();
        let v = load_preview(&d.0.join("long.txt"));
        assert!(v.lines.len() == MAX_LINES && v.note.is_some());
    }

    fn wait(v: &mut Viewer, what: &str, f: impl Fn(&Viewer) -> bool) {
        let t0 = Instant::now();
        while !f(v) {
            assert!(t0.elapsed() < Duration::from_secs(10), "never: {what}");
            std::thread::sleep(Duration::from_millis(15));
            v.take_loaded();
        }
    }

    #[test]
    fn the_file_on_show_is_read_again_when_it_changes() {
        let d = dir("live");
        let (a, b) = (d.0.join("a.txt"), d.0.join("b.txt"));
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(&b, "bee\n").unwrap();
        let first = |v: &Viewer| v.doc.as_ref().and_then(|d| d.lines.first().map(|l| l.1.clone())).unwrap_or_default();
        let mut v = Viewer::new(egui::Context::default());
        v.show(What::File(a.clone()), Some(1));
        wait(&mut v, "the file", |v| first(v) == "one");
        std::fs::write(&a, "two lines\nnow\n").unwrap();
        wait(&mut v, "the change", |v| first(v) == "two lines");
        assert_eq!(v.mark, Some(1), "it stays at its line");
        // Back and forward.
        v.show(What::File(b.clone()), None);
        wait(&mut v, "the other", |v| first(v) == "bee");
        v.travel(true);
        wait(&mut v, "back", |v| first(v) == "two lines");
        v.travel(false);
        wait(&mut v, "forward", |v| first(v) == "bee");
        // It is followed where it is moved to.
        std::fs::rename(&b, d.0.join("c.txt")).unwrap();
        v.moved(&b, &d.0.join("c.txt"));
        wait(&mut v, "the new name", |v| v.doc.as_ref().is_some_and(|x| x.title == "c.txt"));
        // Closed while it loads, it stays closed.
        v.show(What::File(a), None);
        v.close();
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(10));
            v.take_loaded();
        }
        assert!(!v.active());
    }

    /// Selections, matches and links are placed by column: each has to be where egui draws the character.
    #[test]
    fn columns_are_where_the_characters_are() {
        for ppp in [1.0f32, 1.25, 1.5, 2.0] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(ppp);
            for _ in 0..2 {
                let _ = ctx.run(Default::default(), |ctx| {
                    let font = FontId::monospace(13.0);
                    let cw = (ctx.fonts(|f| f.glyph_width(&font, 'M')) * ppp).round() / ppp;
                    let w = ctx.fonts(|f| f.layout_no_wrap("x".repeat(100), font, Color32::WHITE)).size().x;
                    assert!((w - 100.0 * cw).abs() < 1.0, "{w} for 100 columns of {cw} at {ppp}");
                });
            }
        }
    }
}
