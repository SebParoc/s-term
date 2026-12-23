//! Review: everything that changed in the project in one scroll, beside the panes, which stay in view and keep the
//! keyboard. The files of each agent come together, in the colours of their language, with the words that changed marked;
//! a remark can be left on any line, and all of them go to the agent as one message; a file that was read folds away and
//! comes back when it changes again. Source control's list and commit box are part of it. What it shows has a range
//! (`Range`): what isn't committed, all the branch has of its own, or one commit; the last two are only read, never staged,
//! thrown away or committed. A thread of its own finds the files of the range and reads the diffs (`viewer::load_diff`,
//! `load_between`), only those that changed.

use super::parts::{button, tile, tool, Pic, Tone};
use super::source::{Author, Click, Hit, List};
use super::viewer::{load_between, load_diff, load_image_at, FileView, LineKind};
use super::*;
use crate::changes::{How, Side};
use crate::icons::{self, Icon};
use crate::pane::PaneId;
use crate::worktrees::{plural, Own, OwnWork};

const ROW: f32 = 19.0;
const HUNK_H: f32 = 30.0;
const FILE_H: f32 = 36.0;
const GROUP_H: f32 = 34.0;
const MSG_H: f32 = 40.0;
/// Between a file and the next.
const GAP: f32 = 12.0;
/// A diff longer than this starts folded; and one of a log, a lock file or data already when it is longer than `LONG_DATA`.
const LONG: usize = 600;
const LONG_DATA: usize = 80;
/// From this width on, the list of files and the commit box stand beside the diffs; under it the list is at their top.
const INDEX_FROM: f32 = 860.0;
const INDEX_W: f32 = 284.0;
/// The files the list at the top shows at first.
const FEW: usize = 8;
/// What `Review::heights` has that list's height under.
const LIST: u64 = u64::MAX;
const MAX_PICTURE_H: f32 = 340.0;

/// What Review shows the changes of.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Range {
    /// What isn't committed.
    #[default]
    Open,
    /// All the branch has that the main one hasn't: its commits, and what isn't committed.
    Branch,
    /// One commit, by its hash; a merge against the branch it was merged into.
    Commit(String),
}

/// A changed file as it is shown.
struct Diff {
    rel: String,
    /// In a range of commits: what became of it, and its name before when that was another. (What isn't committed is in the
    /// snapshot, as staged as it is.)
    kind: Option<ChangeKind>,
    old: Option<String>,
    v: FileView,
    /// Of each line: the characters that differ from the line it replaces, or was replaced by.
    words: Vec<Vec<(u32, u32)>>,
    /// Tells one state of it from another, for "read".
    hash: u64,
    picture: Option<egui::ColorImage>,
}

impl Diff {
    /// Too long to be in the way of the others unasked.
    fn long(&self) -> bool {
        use crate::syntax::Lang;
        let data = matches!(Lang::from_path(&self.v.abs), Lang::Plain | Lang::Json) && !ext_in(&self.v.abs, &["md", "markdown", "mdx", "txt", "tex", "rst", "html", "css"]);
        self.v.lines.len() > if data { LONG_DATA } else { LONG }
    }
}

/// What tells that a diff has to be read again.
#[derive(Clone, PartialEq)]
struct Key {
    item: Item,
    stamp: Option<(Option<SystemTime>, u64)>,
    index: Option<SystemTime>,
    head: String,
}

/// A file of the range.
#[derive(Clone, PartialEq)]
struct Item {
    rel: String,
    old: Option<String>,
    kind: Option<ChangeKind>,
    untracked: bool,
}

struct Want {
    root: PathBuf,
    head: String,
    /// What isn't committed, and whether git doesn't know it yet.
    files: Vec<(String, bool)>,
    range: Range,
    /// There is nothing to show yet: what is known is sent, though it is the same as before.
    fresh: bool,
}

struct Ready {
    root: PathBuf,
    range: Range,
    files: Vec<Arc<Diff>>,
    /// What the branch has of its own.
    own: Option<Own>,
    /// The commit's subject.
    name: String,
    /// It has more files than are read.
    cut: bool,
    /// The commit isn't there any more, or the branch has nothing of its own.
    gone: bool,
}

/// The files of a range, and what they are compared between.
#[derive(Clone, Default)]
struct Plan {
    items: Vec<Item>,
    /// None: what isn't committed, by halves. Else from a commit to another, or to the disk.
    sides: Option<(String, Option<String>)>,
    name: String,
    cut: bool,
}

enum Found {
    Plan(Plan),
    Gone,
    /// Git didn't say, this time.
    Failed,
}

/// A remark on some lines, until it is sent.
struct Note {
    id: u64,
    rel: String,
    /// The lines in the file's diff now, and in the file; what they say, which is how they are found again.
    at: (usize, usize),
    nums: (u32, u32),
    lines: Vec<String>,
    text: String,
    /// Whom it goes to, when that isn't the first who edited the file.
    to: Option<PaneId>,
    /// Those lines changed since.
    lost: bool,
}

struct Draft {
    rel: String,
    /// As a remark's (`Note`): it stays with its lines while an agent goes on with the file.
    at: (usize, usize),
    nums: (u32, u32),
    lines: Vec<String>,
    text: String,
    focus: bool,
    /// Its field had the keyboard when it was drawn last.
    had: bool,
    /// The remark it changes.
    of: Option<u64>,
}

/// What is kept of a project while another one shows: the pane with the focus decides which one that is.
#[derive(Default)]
struct Kept {
    read: HashMap<String, u64>,
    folds: HashMap<String, bool>,
    notes: Vec<Note>,
    draft: Option<Draft>,
    offset: f32,
}

/// Lines `a.0..=b.0` of a file, from character `a.1` to `b.1`.
#[derive(Clone, PartialEq)]
struct Picked {
    rel: String,
    a: (usize, usize),
    b: (usize, usize),
}

impl Picked {
    fn ordered(&self) -> ((usize, usize), (usize, usize)) {
        if self.a <= self.b { (self.a, self.b) } else { (self.b, self.a) }
    }
}

pub(super) struct Review {
    /// Source control shows as Review, not as a list alone.
    pub(super) open: bool,
    /// It has the stage to itself: it says the project and the branch, which nothing beside it does then.
    alone: bool,
    tx: Sender<Want>,
    ready: Arc<Mutex<Option<Ready>>>,
    root: PathBuf,
    range: Range,
    /// The range to go to, from the next frame on.
    pub(super) next: Option<Range>,
    /// What the branch has of its own, which is what `Range::Branch` shows.
    own: Option<Own>,
    /// The subject of the commit on show.
    name: String,
    /// Only the first files of the range are here.
    cut: bool,
    files: Vec<Arc<Diff>>,
    loaded: bool,
    kept: HashMap<(PathBuf, Range), Kept>,
    /// The range it asked for last.
    sent: Range,
    /// The list it asked for last.
    asked: Option<Arc<Snapshot>>,
    /// Files that were read, by the state they were read in.
    read: HashMap<String, u64>,
    /// Folded by hand, or opened though they are long.
    folds: HashMap<String, bool>,
    notes: Vec<Note>,
    next_note: u64,
    draft: Option<Draft>,
    /// The remarks being sent.
    sending: Vec<u64>,
    /// Asked whether to delete them all.
    clearing: bool,
    picked: Option<Picked>,
    copied: Option<Instant>,
    hash_copied: Option<Instant>,
    /// The file at the top of the view, and where to go once it is there.
    pub(super) at: Option<String>,
    /// How far that file's heading is above the view's top.
    past: f32,
    go: Option<Go>,
    /// The change the keys went to last (the line of the diff it begins at, or none for a file without), until the pointer
    /// moves: it shows what can be done with it.
    reached: Option<(String, Option<usize>)>,
    offset: f32,
    page: f32,
    /// How high remarks and the draft were drawn (the draft is 0).
    heights: HashMap<u64, f32>,
    pictures: HashMap<(String, u64), egui::TextureHandle>,
}

#[derive(Clone, PartialEq)]
enum Go {
    File(String),
    /// The change after (1) or before (-1) the one at the top.
    Change(i32),
    Y(f32),
    /// This far below the top of a file.
    Near(String, f32),
}

/// A strip of the scroll.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    /// The list of the files, where it doesn't stand beside them.
    List,
    Group(usize),
    File(usize),
    /// Why there is nothing to read of it.
    Msg(usize),
    Picture(usize),
    /// Where one change begins (a line of the diff), and which part of the file that is.
    Hunk(usize, usize),
    /// "Staged" and "Not staged", when a file has both.
    Half(usize, usize),
    Line(usize, usize),
    Note(usize),
    Draft,
}

struct Strip {
    y: f32,
    h: f32,
    part: Part,
}

/// Files that belong together: an agent's (its place among the authors), or nobody's.
struct Group {
    who: Option<usize>,
    files: usize,
    adds: u32,
    dels: u32,
}

enum Do {
    Fold(String, bool),
    Read(String, bool),
    Part(usize, usize, How),
    File(String, Click),
    View(PathBuf),
    Edit(PathBuf, Option<usize>),
    Open(PathBuf),
    /// Write a remark on these lines.
    Write(String, (usize, usize)),
    Change(u64),
    Drop(u64),
    To(u64, PaneId),
    /// The draft is done.
    Add,
    Cancel,
    Copy(String),
}

// ---------------------------------------------------------------------------------------- loading

/// The pieces two versions of a line are compared by: words, and every other character by itself.
fn tokens(s: &str) -> Vec<(u32, u32, &str)> {
    let mut out: Vec<(u32, u32, &str)> = vec![];
    let (mut start, mut n, mut wordy) = (0, 0u32, false);
    let mut from = 0;
    for (i, c) in s.char_indices() {
        let w = c.is_alphanumeric() || c == '_';
        if !(w && wordy) && i > start {
            out.push((from, n, &s[start..i]));
            (start, from) = (i, n);
        }
        wordy = w;
        n += 1;
    }
    if start < s.len() {
        out.push((from, n, &s[start..]));
    }
    out
}

/// What differs between a line and the one that replaced it, as characters of each; None when they have too little in
/// common for that to say anything.
#[allow(clippy::type_complexity)]
fn differing(old: &str, new: &str) -> Option<(Vec<(u32, u32)>, Vec<(u32, u32)>)> {
    let (a, b) = (tokens(old), tokens(new));
    if a.len() > 240 || b.len() > 240 {
        return None;
    }
    // The longest common run of pieces.
    let w = b.len() + 1;
    let mut best = vec![0u32; (a.len() + 1) * w];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            best[i * w + j] = if a[i].2 == b[j].2 { best[(i + 1) * w + j + 1] + a[i].2.trim().len() as u32 + 1 } else { best[(i + 1) * w + j].max(best[i * w + j + 1]) };
        }
    }
    let (mut i, mut j, mut same) = (0, 0, 0);
    let (mut x, mut y): (Vec<(u32, u32)>, Vec<(u32, u32)>) = (vec![], vec![]);
    let push = |v: &mut Vec<(u32, u32)>, t: &(u32, u32, &str)| match v.last_mut() {
        Some(l) if l.1 == t.0 => l.1 = t.1,
        _ => v.push((t.0, t.1)),
    };
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i].2 == b[j].2 {
            same += a[i].2.trim().len();
            (i, j) = (i + 1, j + 1);
        } else if j == b.len() || (i < a.len() && best[(i + 1) * w + j] >= best[i * w + j + 1]) {
            push(&mut x, &a[i]);
            i += 1;
        } else {
            push(&mut y, &b[j]);
            j += 1;
        }
    }
    let ink = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count();
    (same > 2 && same * 5 >= ink(old).min(ink(new)) * 3).then_some((x, y))
}

/// Each line's characters that changed: a removed line is set against the added one after it that is most like it.
fn changed_words(v: &FileView) -> Vec<Vec<(u32, u32)>> {
    let mut out = vec![vec![]; v.lines.len()];
    let mut i = 0;
    while i < v.lines.len() {
        if v.lines[i].0 != LineKind::Del {
            i += 1;
            continue;
        }
        let run = |from: usize, kind: LineKind| from + v.lines[from..].iter().take_while(|l| l.0 == kind).count();
        let mid = run(i, LineKind::Del);
        let end = run(mid, LineKind::Add);
        // (A long run is a rewrite.)
        if mid - i <= 30 && end - mid <= 60 {
            let mut next = mid;
            for d in i..mid {
                let found = (next..end).find_map(|k| differing(&v.lines[d].1[1..], &v.lines[k].1[1..]).map(|x| (k, x)));
                if let Some((k, (x, y))) = found {
                    (out[d], out[k]) = (x, y);
                    next = k + 1;
                }
            }
        }
        i = end.max(i + 1);
    }
    out
}

/// The files that differ between two commits, or a commit and the disk.
fn differing_files(root: &Path, from: &str, to: Option<&str>) -> Option<Vec<Item>> {
    let mut args = vec!["diff", "--name-status", "-z", "-M", from];
    args.extend(to);
    args.push("--");
    let raw = nul_split(&git(root, &args)?);
    let (mut out, mut seen, mut words) = (vec![], HashSet::new(), raw.into_iter());
    while let (Some(what), Some(name)) = (words.next(), words.next()) {
        let c = what.chars().next().unwrap_or(' ');
        // (A renamed one has both its names: "R096", the old, the new.)
        let (old, rel) = if matches!(c, 'R' | 'C') { (Some(name), words.next()?) } else { (None, name) };
        // (One in conflict comes twice.)
        if seen.insert(rel.clone()) {
            out.push(Item { rel, old, kind: Some(ChangeKind::from_xy(c, ' ')), untracked: false });
        }
    }
    Some(out)
}

/// What there is to read of what is wanted. `kept`: the commit found last, which doesn't change.
fn find_range(w: &Want, own: Option<&Own>, kept: &mut Option<(String, Plan)>) -> Found {
    let plan = |mut items: Vec<Item>, sides: (String, Option<String>), name: String| {
        let cut = items.len() > MAX_CHANGES;
        items.truncate(MAX_CHANGES);
        Plan { items, sides: Some(sides), name, cut }
    };
    match &w.range {
        Range::Open => Found::Plan(Plan { items: w.files.iter().map(|(rel, untracked)| Item { rel: rel.clone(), old: None, kind: None, untracked: *untracked }).collect(), ..Default::default() }),
        Range::Branch => {
            let Some(own) = own else { return Found::Gone };
            let Some(mut items) = differing_files(&w.root, &own.from, None) else { return Found::Failed };
            // (Git compares only what it knows.)
            let new: Vec<Item> = w.files.iter().filter(|f| f.1 && !items.iter().any(|i| i.rel == f.0)).map(|f| Item { rel: f.0.clone(), old: None, kind: Some(ChangeKind::Untracked), untracked: true }).collect();
            items.extend(new);
            items.sort_by(|a, b| a.rel.cmp(&b.rel));
            Found::Plan(plan(items, (own.from.clone(), None), String::new()))
        }
        Range::Commit(hash) => {
            if let Some((_, p)) = kept.as_ref().filter(|k| k.0 == *hash) {
                let there = p.sides.as_ref().and_then(|s| s.1.as_deref()).is_some_and(|c| git(&w.root, &["cat-file", "-e", c]).is_some());
                return if there { Found::Plan(p.clone()) } else { Found::Gone };
            }
            let Some(raw) = git(&w.root, &["log", "-1", "--format=%H%x00%P%x00%s", hash, "--"]) else { return Found::Gone };
            let raw = String::from_utf8_lossy(&raw).into_owned();
            let mut f = raw.trim_end().splitn(3, '\0');
            let (Some(full), Some(parents)) = (f.next().filter(|h| !h.is_empty()), f.next()) else { return Found::Gone };
            let name = f.next().unwrap_or("").to_string();
            // (The first commit of all has nothing before it: that is a tree with nothing in it.)
            let from = match parents.split(' ').next().filter(|p| !p.is_empty()) {
                Some(p) => Some(p.to_string()),
                None => crate::git::line(&w.root, &["hash-object", "-t", "tree", "--stdin"]),
            };
            let Some(from) = from else { return Found::Failed };
            let Some(items) = differing_files(&w.root, &from, Some(full)) else { return Found::Failed };
            let p = plan(items, (from, Some(full.to_string())), name);
            *kept = Some((hash.clone(), p.clone()));
            Found::Plan(p)
        }
    }
}

fn read_diff(root: &Path, item: &Item, sides: Option<&(String, Option<String>)>) -> Diff {
    use std::hash::{Hash, Hasher};
    let rel = item.rel.as_str();
    let mut v = match sides {
        Some((from, to)) if !item.untracked => load_between(root, rel, item.old.as_deref(), from, to.as_deref()),
        _ => load_diff(root, rel, item.untracked),
    };
    // (The commit it is in, else it is the one on disk.)
    let commit = sides.and_then(|s| s.1.as_deref());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    // (Which half a line is in, staged or not, doesn't make it another change to read.)
    v.lines.iter().filter(|l| matches!(l.0, LineKind::Add | LineKind::Del)).for_each(|l| l.1.hash(&mut h));
    let picture = v.is_binary().then(|| commit.map_or_else(|| load_preview_image(&root.join(rel)), |c| load_image_at(root, c, rel))).flatten().map(small);
    if picture.is_some() {
        v.note = None;
    }
    if v.is_binary() {
        match commit {
            Some(c) => c.hash(&mut h),
            None => std::fs::metadata(root.join(rel)).ok().and_then(|m| m.modified().ok()).hash(&mut h),
        }
    }
    if item.untracked {
        shorten(&mut v);
    }
    let words = changed_words(&v);
    Diff { rel: rel.into(), kind: item.kind, old: item.old.clone(), words, hash: h.finish(), picture, v }
}

/// The most lines, and bytes of them, kept of a new file: there may be hundreds (data, logs), and all are kept.
const NEW_LINES: usize = 5_000;
const NEW_BYTES: usize = 512 * 1024;

/// Cuts a long new file to its beginning, and says so. (How many lines it has was counted before.)
fn shorten(v: &mut FileView) {
    let mut bytes = 0;
    // (The first two are the heading's, and one line shows whatever its length.)
    let n = v.lines.iter().take(NEW_LINES + 2).take_while(|l| {
        let room = bytes <= NEW_BYTES;
        bytes += l.1.len();
        room
    }).count();
    if n < v.lines.len() {
        v.cut(n);
        v.note = Some(format!("A long new file: its first {} here.", crate::worktrees::plural(n.saturating_sub(2) as u32, "line")));
    }
}

/// A picture as large as Review shows it, and half as large again for a finer screen: there may be hundreds of them, and all
/// are kept.
fn small(img: egui::ColorImage) -> egui::ColorImage {
    let [w, h] = img.size;
    let k = (1200.0 / w as f32).min(MAX_PICTURE_H * 1.5 / h as f32);
    if k >= 1.0 {
        return img;
    }
    let to = [((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1)];
    let raw = img.pixels.iter().flat_map(|p| p.to_array()).collect();
    let Some(all) = image::RgbaImage::from_raw(w as u32, h as u32, raw) else { return img };
    let less = image::imageops::thumbnail(&all, to[0], to[1]);
    egui::ColorImage::from_rgba_premultiplied([to[0] as usize, to[1] as usize], less.as_raw())
}

fn load_preview_image(p: &Path) -> Option<egui::ColorImage> {
    super::viewer::load_preview(p).image
}

fn worker(rx: std::sync::mpsc::Receiver<Want>, out: Arc<Mutex<Option<Ready>>>, ctx: egui::Context) {
    // What was read of each range, for going from one to another.
    let mut read_of: HashMap<Range, HashMap<PathBuf, (Key, Arc<Diff>)>> = HashMap::new();
    let mut last: (PathBuf, Range, Vec<String>, Option<Own>) = Default::default();
    let (mut own_work, mut commit) = (OwnWork::default(), None);
    while let Ok(first) = rx.recv() {
        // (Only the last of several.)
        let w = rx.try_iter().last().unwrap_or(first);
        if last.0 != w.root {
            read_of.clear();
            commit = None;
        }
        let own = own_work.look(&w.root);
        let p = match find_range(&w, own.as_ref(), &mut commit) {
            Found::Plan(p) => p,
            Found::Failed => continue,
            Found::Gone => {
                (last, commit) = (Default::default(), None);
                *lock(&out) = Some(Ready { root: w.root, range: w.range, files: vec![], own, name: String::new(), cut: false, gone: true });
                ctx.request_repaint();
                continue;
            }
        };
        // (Of commits, only the last one's diffs are kept.)
        read_of.retain(|r, _| !matches!(r, Range::Commit(_)) || *r == w.range);
        let have = read_of.entry(w.range.clone()).or_default();
        // What a diff depends on: a commit's on nothing that changes, the branch's on the file, and what isn't committed on what
        // is staged as well.
        let on_disk = p.sides.as_ref().is_none_or(|s| s.1.is_none());
        let (index, head) = match &p.sides {
            None => (crate::git::git_dir(&w.root).and_then(|d| std::fs::metadata(d.join("index")).ok()?.modified().ok()), w.head.clone()),
            Some((from, _)) => (None, from.clone()),
        };
        let keys: Vec<Key> = p.items.iter().map(|i| Key {
            item: i.clone(),
            stamp: std::fs::metadata(w.root.join(&i.rel)).ok().filter(|_| on_disk).map(|m| (m.modified().ok(), m.len())),
            index,
            head: head.clone(),
        }).collect();
        let todo: Vec<&Key> = keys.iter().filter(|k| have.get(Path::new(&k.item.rel)).is_none_or(|h| h.0 != **k)).collect();
        let names: Vec<String> = p.items.iter().map(|i| i.rel.clone()).collect();
        let first_time = w.fresh || last.0 != w.root || last.1 != w.range;
        if todo.is_empty() && !first_time && last.2 == names && last.3 == own {
            continue;
        }
        // Several at a time: each asks git twice.
        let lanes = todo.len().clamp(1, 6);
        let read: Vec<(Key, Arc<Diff>)> = std::thread::scope(|s| {
            let hands: Vec<_> = (0..lanes)
                .map(|n| {
                    let (todo, root, sides) = (&todo, &w.root, p.sides.as_ref());
                    s.spawn(move || todo.iter().skip(n).step_by(lanes).map(|k| ((*k).clone(), Arc::new(read_diff(root, &k.item, sides)))).collect::<Vec<_>>())
                })
                .collect();
            hands.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        have.retain(|at, _| p.items.iter().any(|i| Path::new(&i.rel) == at));
        let mut news = first_time || last.2 != names || last.3 != own;
        for (k, d) in read {
            // (Any git command may touch the index, and most find the same after it: that one stays, and so does what is
            // selected in it.)
            let at = PathBuf::from(&k.item.rel);
            let d = have.get(&at).map(|h| h.1.clone()).filter(|old| old.hash == d.hash && old.kind == d.kind && old.v.same(&d.v)).unwrap_or_else(|| {
                news = true;
                d
            });
            have.insert(at, (k, d));
        }
        last = (w.root.clone(), w.range.clone(), names, own.clone());
        if !news {
            continue;
        }
        let files = p.items.iter().filter_map(|i| have.get(Path::new(&i.rel)).map(|h| h.1.clone())).collect();
        *lock(&out) = Some(Ready { root: w.root, range: w.range, files, own, name: p.name, cut: p.cut, gone: false });
        ctx.request_repaint();
    }
}

// ------------------------------------------------------------------------------------------ state

impl Review {
    pub(super) fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        let ready: Arc<Mutex<Option<Ready>>> = Arc::default();
        let out = ready.clone();
        std::thread::Builder::new().name("s-term-review".into()).spawn(move || worker(rx, out, ctx)).expect("spawn review thread");
        Self {
            open: true, alone: false, tx, ready, root: PathBuf::new(), range: Range::Open, next: None, own: None, name: String::new(), cut: false, files: vec![], loaded: false, kept: HashMap::new(), sent: Range::Open, asked: None, read: HashMap::new(), folds: HashMap::new(), notes: vec![], next_note: 1, draft: None,
            sending: vec![], clearing: false, picked: None, copied: None, hash_copied: None, at: None, past: 0.0, go: None, reached: None, offset: 0.0, page: 0.0, heights: HashMap::new(), pictures: HashMap::new(),
        }
    }

    /// Shows more than what isn't committed: nothing in it can be staged, thrown away or committed.
    pub(super) fn ranged(&self) -> bool {
        self.range != Range::Open
    }

    /// The commit on show, by its hash.
    pub(super) fn commit(&self) -> Option<&str> {
        if let Range::Commit(h) = &self.range { Some(h) } else { None }
    }

    /// Goes to the project and the range that are wanted, takes the diffs that were read, and asks for those of what `snap`
    /// lists.
    fn follow(&mut self, snap: &Arc<Snapshot>) {
        let next = self.next.take();
        if self.root != snap.root {
            // (Another project begins with what isn't committed.)
            self.own = None;
            self.turn_to(snap.root.clone(), next.unwrap_or_default());
        } else if let Some(r) = next.filter(|r| *r != self.range) {
            self.turn_to(snap.root.clone(), r);
        }
        self.take_ready();
        if self.sent != self.range || self.asked.as_ref().is_none_or(|a| !Arc::ptr_eq(a, snap)) {
            (self.asked, self.sent) = (Some(snap.clone()), self.range.clone());
            if let Some(g) = &snap.git {
                let files = g.changes.iter().map(|c| (c.rel.clone(), c.kind == ChangeKind::Untracked)).collect();
                let head = g.commits.first().map(|c| c.hash.clone()).unwrap_or_default();
                let _ = self.tx.send(Want { root: snap.root.clone(), head, files, range: self.range.clone(), fresh: !self.loaded });
            }
        }
    }

    /// Shows another project, or another range of it. What was read, folded and remarked waits with the one it leaves.
    fn turn_to(&mut self, root: PathBuf, range: Range) {
        let was = Kept { read: std::mem::take(&mut self.read), folds: std::mem::take(&mut self.folds), notes: std::mem::take(&mut self.notes), draft: self.draft.take(), offset: self.offset };
        let left = (std::mem::replace(&mut self.root, root.clone()), std::mem::replace(&mut self.range, range.clone()));
        self.kept.insert(left, was);
        let now = self.kept.remove(&(root, range)).unwrap_or_default();
        (self.read, self.folds, self.notes, self.draft) = (now.read, now.folds, now.notes, now.draft);
        if self.go.is_none() {
            self.go = Some(Go::Y(now.offset));
        }
        self.files.clear();
        self.name.clear();
        (self.loaded, self.cut, self.picked, self.clearing, self.reached) = (false, false, None, false, None);
    }

    /// Takes the diffs that were read.
    fn take_ready(&mut self) {
        let Some(r) = lock(&self.ready).take().filter(|r| r.root == self.root) else { return };
        self.own = r.own;
        if r.range != self.range {
            return;
        }
        if r.gone {
            return self.turn_to(self.root.clone(), Range::Open);
        }
        (self.name, self.cut) = (r.name, r.cut);
        let picked = |fs: &[Arc<Diff>], p: &Picked| fs.iter().find(|d| d.rel == p.rel).cloned();
        let same = self.picked.as_ref().is_some_and(|p| matches!((picked(&self.files, p), picked(&r.files, p)), (Some(a), Some(b)) if Arc::ptr_eq(&a, &b)));
        if !same {
            self.picked = None;
        }
        // (What agents change above it doesn't move what is being read.)
        if let (None, Some(at), true, true) = (&self.go, &self.at, self.loaded, self.offset > 1.0) {
            self.go = Some(Go::Near(at.clone(), self.past));
        }
        (self.files, self.loaded) = (r.files, true);
        let files = &self.files;
        // Remarks stay with their lines, wherever those are now.
        for n in &mut self.notes {
            let Some(d) = files.iter().find(|d| d.rel == n.rel) else {
                n.lost = true;
                continue;
            };
            match find_again(&d.v, &n.lines, n.at.0) {
                Some(at) => (n.at, n.nums, n.lost) = ((at, at + n.lines.len() - 1), d.v.numbers(at, at + n.lines.len() - 1), false),
                None => n.lost = true,
            }
        }
        if let Some(dr) = &mut self.draft {
            if let Some(d) = files.iter().find(|d| d.rel == dr.rel) {
                let last = d.v.lines.len().saturating_sub(1);
                match find_again(&d.v, &dr.lines, dr.at.0) {
                    Some(at) if !dr.lines.is_empty() => (dr.at, dr.nums) = ((at, at + dr.lines.len() - 1), d.v.numbers(at, at + dr.lines.len() - 1)),
                    // (Its lines changed: the field stays about where it was, and the remark goes out with what they said.)
                    _ => {
                        let at = near(&d.v, dr.at.1.min(last));
                        dr.at = (dr.at.0.min(at), at);
                    }
                }
            }
        }
        self.pictures.retain(|(rel, hash), _| files.iter().any(|d| d.rel == *rel && d.hash == *hash));
    }

    fn is_read(&self, d: &Diff) -> bool {
        self.read.get(&d.rel) == Some(&d.hash)
    }

    /// Tests: the change the keys are at, and where those of a file begin.
    #[cfg(test)]
    pub(super) fn reached(&self) -> Option<(String, Option<usize>)> {
        self.reached.clone()
    }

    #[cfg(test)]
    pub(super) fn hunks_of(&self, rel: &str) -> Vec<usize> {
        let d = self.files.iter().find(|d| d.rel == rel);
        d.map_or(vec![], |d| (0..d.v.lines.len()).filter(|&i| d.v.lines[i].0 == LineKind::Hunk).collect())
    }

    pub(super) fn has_read(&self, rel: &str) -> bool {
        self.files.iter().any(|d| d.rel == rel && self.is_read(d))
    }

    fn folded(&self, d: &Diff) -> bool {
        self.folds.get(&d.rel).copied().unwrap_or_else(|| self.is_read(d) || d.long())
    }

    fn picked_text(&self) -> Option<String> {
        let p = self.picked.as_ref()?;
        let d = self.files.iter().find(|d| d.rel == p.rel)?;
        let (a, b) = p.ordered();
        let cut = |i: usize| {
            let l = d.v.lines[i].1.get(1..).unwrap_or("");
            let (from, to) = (if i == a.0 { a.1 } else { 0 }, if i == b.0 { b.1 } else { usize::MAX });
            l.chars().take(to).skip(from).collect::<String>()
        };
        let text = (a.0..=b.0.min(d.v.lines.len().checked_sub(1)?)).filter(|&i| is_code(d.v.lines[i].0)).map(cut).collect::<Vec<_>>().join("\n");
        (!text.is_empty()).then_some(text)
    }

    /// The strips of the scroll, from the top, for text `cols` characters wide. `list`: how high the list over them is.
    fn strips(&self, order: &[usize], starts: &[(usize, usize)], cols: usize, list: Option<f32>) -> (Vec<Strip>, f32) {
        let (mut out, mut y) = (vec![], 0.0f32);
        let mut push = |y: &mut f32, h: f32, part: Part| {
            out.push(Strip { y: *y, h, part });
            *y += h;
        };
        if let Some(h) = list {
            push(&mut y, h + GAP, Part::List);
        }
        for (k, &f) in order.iter().enumerate() {
            if let Some(&(_, g)) = starts.iter().find(|s| s.0 == k) {
                push(&mut y, GROUP_H, Part::Group(g));
            }
            let d = &self.files[f];
            push(&mut y, FILE_H, Part::File(f));
            if self.folded(d) {
                y += GAP;
                continue;
            }
            let notes = || self.notes.iter().enumerate().filter(|(_, n)| n.rel == d.rel);
            for (i, n) in notes().filter(|(_, n)| n.lost) {
                push(&mut y, self.heights.get(&n.id).copied().unwrap_or(70.0), Part::Note(i));
            }
            if d.picture.is_some() {
                push(&mut y, picture_size(d, f32::INFINITY).y + 24.0, Part::Picture(f));
            } else if d.v.is_binary() || d.v.note.is_some() {
                push(&mut y, MSG_H, Part::Msg(f));
            }
            let plain_new = d.kind == Some(ChangeKind::Added) || d.v.lines.first().is_some_and(|l| l.1.starts_with("new file:"));
            for i in 0..d.v.lines.len() {
                match d.v.lines[i].0 {
                    LineKind::Hunk if plain_new => continue,
                    LineKind::Hunk => push(&mut y, HUNK_H, Part::Hunk(f, i)),
                    LineKind::Meta if d.v.lines[i].1.starts_with("Staged,") || d.v.lines[i].1 == "Not staged" => push(&mut y, 26.0, Part::Half(f, i)),
                    LineKind::Meta => continue,
                    _ => {
                        let rows = (d.v.len(i).saturating_sub(1)).div_ceil(cols).max(1);
                        push(&mut y, rows as f32 * ROW, Part::Line(f, i));
                    }
                }
                for (k, n) in notes().filter(|(_, n)| !n.lost && n.at.1 == i && self.draft.as_ref().is_none_or(|d| d.of != Some(n.id))) {
                    push(&mut y, self.heights.get(&n.id).copied().unwrap_or(70.0), Part::Note(k));
                }
                if self.draft.as_ref().is_some_and(|dr| dr.rel == d.rel && dr.at.1 == i) {
                    push(&mut y, self.heights.get(&0).copied().unwrap_or(104.0), Part::Draft);
                }
            }
            y += GAP;
        }
        (out, y)
    }
}

fn is_code(k: LineKind) -> bool {
    matches!(k, LineKind::Add | LineKind::Del | LineKind::Context)
}

/// Where `lines` are in the diff now: the place nearest to `was`.
pub(super) fn find_again(v: &FileView, lines: &[String], was: usize) -> Option<usize> {
    let n = lines.len();
    (0..(v.lines.len() + 1).saturating_sub(n)).filter(|&i| v.lines[i..i + n].iter().zip(lines).all(|(a, b)| a.1 == *b)).min_by_key(|&i| i.abs_diff(was))
}

/// The line of the file nearest to `at`, from there up, else down: what git says about the file shows no remark under it.
fn near(v: &FileView, at: usize) -> usize {
    let line = |l: &(LineKind, String)| !matches!(l.0, LineKind::Meta | LineKind::Hunk);
    (0..v.lines.len().min(at + 1)).rfind(|&i| line(&v.lines[i])).or_else(|| (at..v.lines.len()).find(|&i| line(&v.lines[i]))).unwrap_or(at)
}

fn picture_size(d: &Diff, max_w: f32) -> egui::Vec2 {
    let Some(p) = &d.picture else { return egui::Vec2::ZERO };
    let s = vec2(p.width().max(1) as f32, p.height().max(1) as f32);
    s * (MAX_PICTURE_H / s.y).min(max_w / s.x).min(1.0)
}

/// The function or heading git names after a change's line numbers, and the line it begins at.
fn hunk_words(l: &str) -> (String, String) {
    let mut parts = l.splitn(3, "@@");
    let (nums, what) = (parts.nth(1).unwrap_or(""), parts.next().unwrap_or("").trim());
    let line = nums.split('+').nth(1).and_then(|s| s.split([',', ' ']).next()).unwrap_or("");
    (what.to_string(), if line.is_empty() || line == "0" { String::new() } else { format!("line {line}") })
}

/// Every remark for one agent, as one message. `about`: the commit or the branch they are on; nothing for what isn't
/// committed.
fn letter(notes: &[(String, (u32, u32), Vec<String>, String)], about: &str) -> String {
    let one = |n: &(String, (u32, u32), Vec<String>, String)| crate::changes::comment(&n.0, n.1, &n.2, &n.3);
    match notes {
        [n] if about.is_empty() => one(n),
        [n] => format!("A remark on {about}:\n\n{}", one(n)),
        _ => format!("{} remarks on {}:\n\n{}", notes.len(), if about.is_empty() { "your changes" } else { about }, notes.iter().enumerate().map(|(i, n)| format!("{}. {}", i + 1, one(n))).collect::<Vec<_>>().join("\n\n")),
    }
}

/// "s-term · fix-meter", or the name alone when the branch says nothing more.
fn project_words(p: &crate::projects::Project) -> String {
    match p.branch.as_deref() {
        Some(b) if !b.is_empty() => format!("{} · {b}", p.name),
        _ => p.name.clone(),
    }
}

impl Sidebar {
    /// The inspector shows Review: it wants the room for it.
    pub fn reviewing(&self) -> bool {
        self.open && self.tab == Tab::Changes && self.review.open && !self.source.branches
    }

    /// The pane, in this window, of the agent Review is filtered to.
    pub fn review_of(&self) -> Option<PaneId> {
        let pgid = self.source.only??;
        self.agents.iter().find(|a| a.window.is_none() && a.pgid == pgid).map(|a| a.pane)
    }

    /// Whether Review has the stage to itself (no pane beside it).
    pub fn review_alone(&mut self, on: bool) {
        self.review.alone = on;
    }

    /// Filters Review to the agent in this pane; with none there, shows every change.
    pub fn review_only(&mut self, pane: Option<PaneId>) {
        self.source.only = self.agents.iter().find(|a| a.window.is_none() && Some(a.pane) == pane).map(|a| Some(a.pgid));
    }

    /// Shows a commit in Review.
    pub fn show_commit(&mut self, hash: &str) {
        self.show_review(None);
        self.show_range(Range::Commit(hash.into()));
    }

    fn show_range(&mut self, range: Range) {
        self.review.next = Some(range);
        self.ctx.request_repaint();
    }

    /// Screenshot mode: all of the `branch`, or its last commit. False: the project wasn't read yet.
    pub fn range_demo(&mut self, what: &str) -> bool {
        if what == "branch" {
            self.show_range(Range::Branch);
            return true;
        }
        let last = self.snapshot().and_then(|s| Some(s.git.as_ref()?.commits.first()?.hash.clone()));
        last.map(|h| self.show_commit(&h)).is_some()
    }

    /// Shows Review of what isn't committed, at this file of the project (its path from the project's folder) if there is one.
    pub fn show_review(&mut self, rel: Option<String>) {
        self.show_view(Tab::Changes);
        self.source.branches = false;
        self.review.open = true;
        self.review.next = Some(Range::Open);
        if let Some(rel) = rel {
            // (A file that was read is looked at again.)
            self.review.folds.insert(rel.clone(), false);
            self.review.go = Some(Go::File(rel));
        }
    }

    /// Goes to a file of the range on show, opened though it was read; shows Review first when it isn't there.
    pub(super) fn show_file(&mut self, rel: String) {
        if !self.reviewing() || self.covered {
            return self.show_review(Some(rel));
        }
        self.review.folds.insert(rel.clone(), false);
        self.review.go = Some(Go::File(rel));
    }

    /// Shows the list of changes alone, in the narrow panel.
    pub fn show_changes_list(&mut self) {
        self.show_view(Tab::Changes);
        self.review.open = false;
    }

    /// The key for it: opens Review, or closes it with the panel.
    pub fn toggle_review(&mut self) {
        if self.reviewing() && self.covered {
            // (The file it was left for goes, and it is as it was.)
            self.file_last = false;
        } else if self.reviewing() {
            self.open = false;
        } else {
            // (Opened by itself it is about everything, and stays by the pane one is in, wherever Files was looking.)
            self.back_to(None);
            self.source.only = None;
            self.show_review(None);
        }
    }

    /// Scrolls Review to the change after (1) or before (-1) the one at its top; opens it if it isn't.
    pub fn step_review(&mut self, by: i32) {
        if self.reviewing() && !self.covered {
            self.review.go = Some(Go::Change(by));
        } else {
            self.toggle_review();
        }
    }

    /// The text selected in Review.
    pub fn review_selection(&self) -> Option<String> {
        self.review.picked_text().filter(|_| self.reviewing() && !self.covered)
    }

    /// The same, let go of.
    pub fn take_review_selection(&mut self) -> Option<String> {
        let t = self.review_selection();
        self.review.picked = None;
        t
    }

    /// Screenshot mode: a remark on the `n`th added line of a file; written, or (`open`) still being written.
    pub fn remark_demo(&mut self, rel: &str, n: usize, text: &str, open: bool) -> bool {
        // (The range it is for comes first.)
        if self.review.next.is_some() {
            return false;
        }
        let Some(d) = self.review.files.iter().find(|d| d.rel == rel) else { return false };
        let Some(i) = (0..d.v.lines.len()).filter(|&i| d.v.lines[i].0 == LineKind::Add).nth(n) else { return false };
        self.review.draft = Some(self.review.draft_at(rel.into(), (i, i), text.into(), open));
        if !open {
            self.review.add_note();
        }
        true
    }

    /// Sending remarks came to something: those that arrived go.
    pub(super) fn remarks_told(&mut self, ok: bool) {
        let sent = std::mem::take(&mut self.review.sending);
        if ok {
            // (Another project may show by now.)
            let all = self.review.kept.values_mut().map(|k| &mut k.notes).chain([&mut self.review.notes]);
            all.for_each(|notes| notes.retain(|n| !sent.contains(&n.id)));
        }
    }

    /// Review, in `ui`: its heading, the list and the commit box beside the diffs (under them when it is narrow), and
    /// what was remarked. Clicks the app carries out go to `actions`.
    pub fn review_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, actions: &mut Vec<UiAction>) {
        actions.append(&mut self.later);
        let Some(snap) = self.shown.clone() else {
            ui.centered_and_justified(|ui| ui.label(RichText::new("Loading…").color(theme.muted)));
            return;
        };
        self.review.follow(&snap);
        let Some(g) = &snap.git else {
            self.no_commit();
            self.review_head(ui, theme, &snap, &[], &[], actions);
            ui.add_space(24.0);
            let mut to = None;
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("This folder isn't in a git repository, so there are no changes to review.").color(theme.ink.secondary));
                to = self.other_projects(ui, theme, &snap.root);
            });
            if let Some(root) = to {
                self.pin_review(root);
            }
            return;
        };
        let ranged = self.review.ranged();
        let sync = self.review.commit().is_none();
        // (Whose a change is, is known of what isn't committed.)
        let authors = if ranged { vec![] } else { self.authors(theme, &snap) };
        if !ranged {
            self.keep_only(g, &authors);
        }
        // The files shown, those of each agent together, in the order of the list.
        let (order, starts, groups) = if ranged { ((0..self.review.files.len()).collect(), vec![], vec![]) } else { self.in_groups(g, &authors) };
        let list = if ranged { self.range_list(&snap, &order) } else { self.open_list(&snap, g, &authors) };
        self.review_head(ui, theme, &snap, &order, &authors, actions);
        ui.add_space(8.0);
        let all = ui.available_rect_before_wrap();
        ui.allocate_rect(all, Sense::hover());
        let notice_h = self.notice_height(ui, all.width());
        if notice_h > 0.0 {
            self.notice(ui, theme, Rect::from_min_max(pos2(all.min.x, all.max.y - notice_h + 6.0), all.max));
        }
        let mut area = Rect::from_min_max(all.min, pos2(all.max.x, all.max.y - notice_h));
        let beside = all.width() >= INDEX_FROM;
        let mut hits = vec![];
        // (With remarks to send, that is the main thing to do.)
        let tone = if self.review.notes.is_empty() { Tone::Main } else { Tone::Plain };
        if beside {
            let index = Rect::from_min_max(area.min, pos2(area.min.x + INDEX_W, area.max.y));
            area.min.x = index.max.x + 16.0;
            let mut col = ui.new_child(egui::UiBuilder::new().id_salt("s-term-review-index").max_rect(index));
            self.review_index(&mut col, theme, &snap, g, &authors, &list, tone, &mut hits, actions);
        } else {
            // The commit box, under the diffs.
            let foot = egui::TopBottomPanel::bottom("s-term-review-foot").frame(egui::Frame::none().inner_margin(egui::Margin { top: 8.0, ..Default::default() })).show_separator_line(false).resizable(false);
            let mut low = ui.new_child(egui::UiBuilder::new().id_salt("s-term-review-low").max_rect(area));
            foot.show_inside(&mut low, |ui| {
                if !g.changes.is_empty() && !ranged {
                    let shown = self.shown_changes(g, &authors);
                    self.commit_box(ui, theme, &snap, g, &shown, self.only_name(&authors).as_deref(), 1, tone);
                }
                // (With nothing to send or to take, its line isn't worth the room here.)
                if sync && g.remote && (g.ahead > 0 || g.behind > 0 || g.upstream.is_none()) {
                    self.sync_row(ui, theme, &snap, g);
                }
            });
            area = low.available_rect_before_wrap();
        }
        // ---- the remarks waiting to be sent, under the diffs
        if !self.review.notes.is_empty() {
            let bar = Rect::from_min_max(pos2(area.min.x, area.max.y - 42.0), area.max);
            area.max.y = bar.min.y - 8.0;
            let about = self.review.about(&g.branch);
            self.remarks_bar(ui, theme, bar, &about, actions);
        }
        if g.changes.is_empty() && !ranged {
            self.no_commit();
            return self.nothing_open(ui, theme, &snap.root, g, area);
        }
        if !self.review.loaded {
            let mut mid = ui.new_child(egui::UiBuilder::new().max_rect(area));
            mid.centered_and_justified(|ui| ui.label(RichText::new("Reading the changes…").color(theme.muted)));
            return;
        }
        if ranged && order.is_empty() {
            let mut mid = ui.new_child(egui::UiBuilder::new().max_rect(area));
            let words = if sync { "All in all, the branch changes nothing." } else { "This commit changes no file." };
            mid.centered_and_justified(|ui| ui.label(RichText::new(words).color(theme.ink.secondary)));
            return;
        }
        let mut body = ui.new_child(egui::UiBuilder::new().id_salt("s-term-review-body").max_rect(area));
        body.set_clip_rect(area.expand2(vec2(1.0, 0.0)).intersect(ui.clip_rect()));
        let mut todo = vec![];
        // (It may not push the reading out of sight: with several agents, a few of each.)
        let list = List { few: Some((FEW / groups.len().max(1)).max(2)), ..list };
        let top = (!beside && list.files.len() > 1).then_some(&list);
        self.diffs(&mut body, theme, &snap, &authors, &order, &starts, &groups, top, &mut todo, &mut hits);
        self.carry_out(&snap, todo, actions);
        self.list_hits(&snap, hits, actions);
    }

    /// Everything is committed: what the branch has of its own is there to read, or else the last commit.
    fn nothing_open(&mut self, ui: &mut egui::Ui, theme: &Theme, root: &Path, g: &GitInfo, area: Rect) {
        let (title, words, label, tip, to) = match (&self.review.own, g.commits.first()) {
            (Some(o), _) => {
                let n = plural(o.commits, "commit");
                let label = if o.commits == 1 { "Read the branch's commit".to_string() } else { format!("Read the branch's {n}") };
                ("Everything is committed", format!("{} has {n} that {} hasn't.", g.branch, o.base), label, "All they changed, as one".to_string(), Some(Range::Branch))
            }
            (None, Some(c)) => ("Nothing to review", "What you or an agent changes shows up here by itself.".into(), "Read the last commit".into(), c.subject.clone(), Some(Range::Commit(c.hash.clone()))),
            (None, None) => ("Nothing to review", "What you or an agent changes shows up here by itself.".into(), String::new(), String::new(), None),
        };
        let mut mid = ui.new_child(egui::UiBuilder::new().max_rect(area));
        mid.add_space(area.height() * 0.3);
        let (mut go, mut other) = (false, None);
        mid.vertical_centered(|ui| {
            ui.label(s_style::tokens::role::HEADING.rich(ui.ctx(), title).color(theme.ink.primary));
            ui.add_space(4.0);
            ui.label(RichText::new(words).size(12.5).color(theme.ink.secondary));
            // (Whether the branch has something of its own is known in a moment.)
            if to.is_some() && self.review.loaded {
                ui.add_space(14.0);
                go = button(ui, theme, &label, &tip, Tone::Plain, true);
            }
            other = self.other_projects(ui, theme, root);
        });
        if let Some(to) = to.filter(|_| go) {
            self.show_range(to);
        }
        if let Some(root) = other {
            self.pin_review(root);
        }
    }

    /// The open projects, but the one at `root`, where something isn't committed, as buttons: with nothing to review here, that is
    /// what there is. Returns the one clicked.
    fn other_projects(&self, ui: &mut egui::Ui, theme: &Theme, root: &Path) -> Option<PathBuf> {
        let mut to = None;
        let others: Vec<_> = self.projects.iter().filter(|p| p.changed > 0 && p.root != root).take(6).collect();
        if !others.is_empty() {
            ui.add_space(28.0);
            ui.label(RichText::new("Not committed in the other projects").size(12.5).color(theme.ink.secondary));
        }
        for p in others {
            ui.add_space(6.0);
            let lines = if p.adds + p.dels > 0 { format!(", +{} −{}", p.adds, p.dels) } else { String::new() };
            if button(ui, theme, &format!("{} · {}{lines}", project_words(p), plural(p.changed as u32, "file")), "Its Review, here: the pane beside it stays", Tone::Plain, true) {
                to = Some(p.root.clone());
            }
        }
        to
    }

    /// The changes as Review has them: each agent's together, by name. (By time, they would trade places while an agent works
    /// and the user reads.)
    fn in_order<'a>(&self, g: &'a GitInfo, authors: &[Author]) -> Vec<&'a Change> {
        let mut all = self.shown_changes(g, authors);
        all.sort_by(|a, b| (author_of(authors, &a.rel), &a.rel).cmp(&(author_of(authors, &b.rel), &b.rel)));
        all
    }

    #[allow(clippy::type_complexity)]
    fn in_groups(&self, g: &GitInfo, authors: &[Author]) -> (Vec<usize>, Vec<(usize, usize)>, Vec<Group>) {
        let shown = self.in_order(g, authors);
        let order: Vec<(usize, usize)> = shown.iter().filter_map(|c| Some((author_of(authors, &c.rel), self.review.files.iter().position(|d| d.rel == c.rel)?))).collect();
        let (mut starts, mut groups) = (vec![], vec![]);
        if !authors.is_empty() {
            for (k, &(a, f)) in order.iter().enumerate() {
                if k == 0 || order[k - 1].0 != a {
                    starts.push((k, groups.len()));
                    groups.push(Group { who: (a < authors.len()).then_some(a), files: 0, adds: 0, dels: 0 });
                }
                let (g, d) = (groups.last_mut().unwrap(), &self.review.files[f]);
                (g.files, g.adds, g.dels) = (g.files + 1, g.adds + d.v.adds, g.dels + d.v.dels);
            }
        }
        (order.into_iter().map(|o| o.1).collect(), starts, groups)
    }

    /// What Review shows the changes of, and the way to the others, those of the open projects too: a pill from `at` (its left,
    /// middle) on, before `end`. It names the project when that isn't the pane's. Where it ends.
    fn range_pill(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, g: &GitInfo, at: egui::Pos2, end: f32) -> f32 {
        fn of_branch(o: &Own) -> String {
            format!("This branch · {}", plural(o.commits, "commit"))
        }
        let (now, own) = (self.review.range.clone(), self.review.own.clone());
        let (label, tip) = match &now {
            Range::Open => ("Not committed".to_string(), "What isn't committed yet. Click for the branch's commits, or one of them".to_string()),
            Range::Branch => (own.as_ref().map_or("This branch".into(), of_branch), own.as_ref().map_or(String::new(), |o| format!("All that {} has and {} hasn't, what isn't committed too", g.branch, o.base))),
            Range::Commit(h) if self.review.name.is_empty() => (format!("Commit {h}"), h.clone()),
            Range::Commit(h) => (format!("{h} · {}", self.review.name), format!("{}\n{h}", self.review.name)),
        };
        let pinned = self.pin.is_some();
        let (said, tip) = if pinned { (format!("{} · {label}", self.project_name(snap)), format!("{tip}\nThe pane you are in works in another project: closing Review goes back to that one")) } else { (label.clone(), tip) };
        let font = FontId::proportional(12.5);
        let text = s_style::chrome::elide_title(ui.painter(), &said, &font, (end - at.x - 34.0).max(20.0));
        let text = ui.painter().layout_no_wrap(text, font.clone(), if pinned { theme.accent } else { theme.ink.primary });
        let r = Rect::from_min_size(pos2(at.x, at.y - 12.0), vec2(text.size().x + 32.0, 24.0));
        let menu = Id::new("s-term-review-range");
        let open = ui.memory(|m| m.is_popup_open(menu));
        let resp = ui.interact(r, menu.with("pill"), CLICK);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &said));
        let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() || open, 0.1);
        ui.painter().rect_filled(r, 7.0, lerp_color(theme.header, theme.header_focused, hover));
        ui.painter().galley(pos2(r.min.x + 10.0, at.y - text.size().y / 2.0), text, theme.ink.primary);
        icons::draw(ui.painter(), Icon::ChevronDown, icons::center_rect(pos2(r.max.x - 13.0, at.y), 9.0), theme.ink.secondary);
        let resp = resp.on_hover_text(tip);
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(menu));
        }
        let (mut to, mut project) = (None, None);
        egui::popup::popup_below_widget(ui, menu, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(300.0);
            let mut item = |ui: &mut egui::Ui, text: String, range: Range| {
                let text = s_style::chrome::elide_title(ui.painter(), &text, &font, 280.0);
                if ui.selectable_label(now == range, RichText::new(text).size(12.5)).clicked() {
                    to = Some(range);
                }
            };
            item(ui, if g.changes.is_empty() { "Not committed · nothing".into() } else { format!("Not committed · {}", plural(g.changes.len() as u32, "file")) }, Range::Open);
            if let Some(o) = &own {
                item(ui, of_branch(o), Range::Branch);
            }
            // One that was opened from the box may be older than the last ones.
            let older = matches!(&now, Range::Commit(h) if !g.commits.iter().any(|c| c.hash == *h));
            if older {
                item(ui, label.clone(), now.clone());
            }
            if !g.commits.is_empty() {
                ui.separator();
                g.commits.iter().take(8).for_each(|c| item(ui, format!("{} · {}", c.hash, c.subject), Range::Commit(c.hash.clone())));
            }
            let others: Vec<_> = self.projects.iter().filter(|p| p.root != snap.root).collect();
            if !others.is_empty() {
                ui.separator();
                ui.label(RichText::new("Another project, from here").size(11.0).color(theme.ink.secondary));
            }
            for p in others {
                let count = if p.changed == 0 { "nothing".to_string() } else { plural(p.changed as u32, "file") };
                let text = s_style::chrome::elide_title(ui.painter(), &format!("{} · {count}", project_words(p)), &font, 280.0);
                if ui.selectable_label(false, RichText::new(text).size(12.5).color(if p.changed == 0 { theme.ink.secondary } else { theme.ink.primary })).on_hover_text("The pane beside it stays").clicked() {
                    project = Some(p.root.clone());
                }
            }
        });
        if let Some(to) = to {
            self.show_range(to);
        }
        if let Some(root) = project {
            self.pin_review(root);
        }
        r.max.x
    }

    fn project_name(&self, snap: &Snapshot) -> String {
        let here = self.projects.iter().find(|p| p.root == snap.root).map(|p| p.name.clone());
        here.unwrap_or_else(|| snap.root.file_name().map_or_else(|| snap.root.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned()))
    }

    /// Review's head: its answer first (how many files, whose, how many were read, their lines), under it what that is of, and
    /// the way from one change to the next.
    fn review_head(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, order: &[usize], authors: &[Author], actions: &mut Vec<UiAction>) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
        bar.spacing_mut().item_spacing.x = 4.0;
        if tool(&mut bar, theme, Pic::I(Icon::Close), "Close (Ctrl+Shift+D)", (true, false)).clicked() {
            self.open = false;
        }
        if tool(&mut bar, theme, Pic::I(Icon::Panel), "Only the list, in a narrow panel", (true, false)).clicked() {
            self.review.open = false;
        }
        if tool(&mut bar, theme, Pic::I(Icon::Git), "Branches and worktrees", (true, false)).clicked() {
            self.source.branches = true;
            self.source.b = Default::default();
        }
        let end = bar.min_rect().min.x - 10.0;
        let git = snap.git.as_ref();
        let n = if self.review.loaded || self.review.ranged() { order.len() } else { git.map_or(0, |g| self.shown_changes(g, authors).len()) };
        let read = order.iter().filter(|&&f| self.review.is_read(&self.review.files[f])).count();
        let who = self.only_name(authors).map(|w| if self.source.only == Some(None) { "no agent".into() } else { w });
        let words = match n {
            0 => "Review".to_string(),
            _ => answer(n, read, who.as_deref().filter(|_| !self.review.ranged()), self.review.cut || git.is_some_and(|g| g.truncated && !self.review.ranged())),
        };
        let role = s_style::tokens::role::ANSWER;
        let p = ui.painter().with_clip_rect(Rect::from_min_max(r.min, pos2(end, r.max.y)));
        let words = s_style::chrome::elide_title(&p, &words, &role.font(ui.ctx()), end - r.min.x);
        let x = p.text(r.left_center(), Align2::LEFT_CENTER, words, role.font(ui.ctx()), theme.ink.primary).max.x + 14.0;
        let (adds, dels) = order.iter().map(|&f| &self.review.files[f].v).fold((0, 0), |s, v| (s.0 + v.adds, s.1 + v.dels));
        // (Half a number says something else.)
        if x + 7.4 * (format!("{adds}{dels}").len() + 2) as f32 + 6.0 < end {
            counts(&p, theme, pos2(x, r.center().y + 1.0), adds, dels);
        }
        // ---- what of, and from one change to the next
        ui.add_space(4.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        let mut bar = ui.new_child(egui::UiBuilder::new().id_salt("s-term-review-steps").max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
        bar.spacing_mut().item_spacing.x = 4.0;
        if !order.is_empty() {
            if tool(&mut bar, theme, Pic::I(Icon::ArrowDown), "Next change (Ctrl+Shift+PageDown)", (true, false)).clicked() {
                self.review.go = Some(Go::Change(1));
            }
            if tool(&mut bar, theme, Pic::I(Icon::ArrowUp), "Previous change (Ctrl+Shift+PageUp)", (true, false)).clicked() {
                self.review.go = Some(Go::Change(-1));
            }
            let open = order.iter().any(|&f| !self.review.folded(&self.review.files[f]));
            if tool(&mut bar, theme, Pic::Collapse, if open { "Fold every file" } else { "Open every file" }, (true, false)).clicked() {
                for &f in order {
                    let rel = self.review.files[f].rel.clone();
                    self.review.folds.insert(rel, open);
                }
            }
        }
        if let Some(hash) = self.review.commit().map(String::from) {
            let copied = self.review.hash_copied.is_some_and(|t| t.elapsed() < Duration::from_millis(1400));
            if tool(&mut bar, theme, if copied { Pic::I(Icon::Check) } else { Pic::Copy }, if copied { "Copied" } else { "Copy hash" }, (true, false)).clicked() {
                actions.push(UiAction::Copy(hash));
                self.review.hash_copied = Some(Instant::now());
                ui.ctx().request_repaint_after(Duration::from_millis(1500));
            }
        }
        let end = bar.min_rect().min.x - 10.0;
        let Some(g) = git else { return };
        let x = self.range_pill(ui, theme, snap, g, pos2(r.min.x, r.center().y), end) + 12.0;
        if self.review.alone && end - x > 60.0 {
            let font = FontId::proportional(12.5);
            let what = if self.pin.is_some() { g.branch.clone() } else { format!("{} · {}", self.project_name(snap), g.branch) };
            ui.painter().text(pos2(x, r.center().y), Align2::LEFT_CENTER, s_style::chrome::elide_title(ui.painter(), &what, &font, end - x), font, theme.ink.secondary);
        }
    }

    /// What isn't committed as the list has it: in the order the diffs are in.
    fn open_list<'a>(&self, snap: &'a Snapshot, g: &'a GitInfo, authors: &'a [Author]) -> List<'a> {
        let mut files: Vec<&Change> = g.changes.iter().collect();
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        List { halves: false, ..self.list(snap, g, authors, &files) }
    }

    /// The files of a range of commits as the list has them.
    fn range_list<'a>(&self, snap: &'a Snapshot, order: &[usize]) -> List<'a> {
        let one = |&f: &usize| {
            let d = &self.review.files[f];
            let c = Change { rel: d.rel.clone(), from: d.old.clone(), kind: d.kind.unwrap_or(ChangeKind::Modified), staged: false, unstaged: false, adds: Some(d.v.adds), dels: Some(d.v.dels), mtime: None };
            (std::borrow::Cow::Owned(c), self.review.is_read(d))
        };
        List { root: &snap.root, base: self.cwd.clone().unwrap_or_else(|| snap.dir.clone()), files: order.iter().map(one).collect(), authors: &[], only: None, halves: false, few: None, cut: self.review.cut }
    }

    /// The list of files with whose they are, and the commit box under it.
    #[allow(clippy::too_many_arguments)]
    fn review_index(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, g: &GitInfo, authors: &[Author], list: &List, tone: Tone, hits: &mut Vec<Hit>, actions: &mut Vec<UiAction>) {
        egui::TopBottomPanel::bottom("s-term-review-commit").frame(egui::Frame::none()).show_separator_line(false).resizable(false).show_inside(ui, |ui| {
            ui.add_space(10.0);
            if !g.changes.is_empty() && !self.review.ranged() {
                let shown = self.shown_changes(g, authors);
                self.commit_box(ui, theme, snap, g, &shown, self.only_name(authors).as_deref(), 3, tone);
            }
            if g.remote && self.review.commit().is_none() {
                self.sync_row(ui, theme, snap, g);
            }
        });
        // (Its names stand under the first line's: the rows reach a little past them on both sides.)
        let r = ui.available_rect_before_wrap();
        let mut col = ui.new_child(egui::UiBuilder::new().id_salt("s-term-review-files").max_rect(Rect::from_min_max(r.min - vec2(14.0, 0.0), r.max + vec2(8.0, 0.0))));
        egui::ScrollArea::vertical().id_salt("s-term-review-list").auto_shrink(false).show(&mut col, |ui| {
            let at = self.review.at.clone();
            s_style::panel::body(ui, theme, "review", |p| {
                hits.extend(list.show(p, theme, at.as_deref()));
                self.commit_list(p, theme, g, actions);
                p.space(12.0);
            });
        });
    }

    /// The remarks that wait, and whom they go to. `about`: what they are on, for the message (see `letter`).
    fn remarks_bar(&mut self, ui: &mut egui::Ui, theme: &Theme, r: Rect, about: &str, actions: &mut Vec<UiAction>) {
        let mut to: Vec<(PaneId, String, (&str, Color32), Vec<u64>, PathBuf)> = vec![];
        let mut nobody = 0;
        for n in &self.review.notes {
            let readers = self.readers(theme, &self.review.root.join(&n.rel));
            let Some(who) = readers.iter().find(|r| Some(r.pane) == n.to).or(readers.first()) else {
                nobody += 1;
                continue;
            };
            match to.iter_mut().find(|t| t.0 == who.pane) {
                Some(t) => t.3.push(n.id),
                None => to.push((who.pane, who.name.clone(), (who.tool, who.color), vec![n.id], who.dir.clone())),
            }
        }
        ui.painter().rect_filled(r, 10.0, theme.header);
        let mut bar = ui.new_child(egui::UiBuilder::new().id_salt("s-term-remarks").max_rect(r.shrink2(vec2(8.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
        bar.spacing_mut().item_spacing.x = 8.0;
        let free = self.review.sending.is_empty();
        let mut send = None;
        for (i, (pane, name, (tool, color), ids, dir)) in to.iter().enumerate() {
            let short = s_style::chrome::elide_title(bar.painter(), name, &FontId::proportional(12.5), 180.0);
            let label = if !free { "Sending…".into() } else if to.len() > 1 { format!("Send {} to {short}", ids.len()) } else { format!("Send to {short}") };
            if button(&mut bar, theme, &label, "Types them into the agent's input box as one message, each with its file and lines", if i == 0 { Tone::Main } else { Tone::Plain }, free) {
                send = Some((*pane, ids.clone(), dir.clone()));
            }
            let (at, _) = bar.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            tile(bar.painter(), theme, tool, *color, at.center(), 18.0);
        }
        let copied = self.review.copied.is_some_and(|t| t.elapsed() < Duration::from_millis(1400));
        if button(&mut bar, theme, if copied { "Copied" } else { "Copy" }, "Copies them as one message, each with its file and lines", if to.is_empty() { Tone::Main } else { Tone::Plain }, true) {
            let all: Vec<_> = self.review.notes.iter().map(|n| (n.rel.clone(), n.nums, n.lines.clone(), n.text.clone())).collect();
            actions.push(UiAction::Copy(letter(&all, about)));
            self.review.copied = Some(Instant::now());
            ui.ctx().request_repaint_after(Duration::from_millis(1500));
        }
        if self.review.clearing {
            if button(&mut bar, theme, "Keep", "", Tone::Plain, true) {
                self.review.clearing = false;
            }
            if button(&mut bar, theme, "Delete all", "They are gone for good", Tone::Danger, free) {
                self.review.notes.clear();
                self.review.clearing = false;
            }
        } else if tool(&mut bar, theme, Pic::I(Icon::Trash), "Delete them all…", (free, false)).clicked() {
            self.review.clearing = true;
        }
        let left = Rect::from_min_max(r.min + vec2(14.0, 0.0), pos2(bar.min_rect().min.x - 8.0, r.max.y));
        let n = self.review.notes.len() as u32;
        let words = format!("{}{}", crate::worktrees::plural(n, "remark"), if nobody > 0 && to.is_empty() { " · no agent works in this project" } else { "" });
        let font = FontId::proportional(13.0);
        ui.painter().text(left.left_center(), Align2::LEFT_CENTER, s_style::chrome::elide_title(ui.painter(), &words, &font, left.width()), font, theme.ink.primary);
        if let Some((pane, ids, dir)) = send {
            let path = |rel: &str| self.review.root.join(rel).strip_prefix(&dir).map_or(rel.to_string(), |p| p.to_string_lossy().into_owned());
            let all: Vec<_> = self.review.notes.iter().filter(|n| ids.contains(&n.id)).map(|n| (path(&n.rel), n.nums, n.lines.clone(), n.text.clone())).collect();
            actions.push(UiAction::Tell(pane, letter(&all, about), false));
            self.review.sending = ids;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn diffs(&mut self, ui: &mut egui::Ui, theme: &Theme, snap: &Snapshot, authors: &[Author], order: &[usize], starts: &[(usize, usize)], groups: &[Group], list: Option<&List>, todo: &mut Vec<Do>, hits: &mut Vec<Hit>) {
        let font = FontId::monospace(13.0);
        let ppp = ui.ctx().pixels_per_point();
        let cw = (ui.fonts(|f| f.glyph_width(&font, 'M')) * ppp).round() / ppp;
        let width = ui.available_width() - 10.0;
        let most = order.iter().flat_map(|&f| self.review.files[f].v.last_number()).max().unwrap_or(1).max(1);
        // The numbers, the sign, then the code.
        let gutter = cw * (most.ilog10() as f32 + 1.0) + 40.0;
        let cols = (((width - gutter - 10.0) / cw) as usize).max(20);
        let list_h = list.map(|l| self.review.heights.get(&LIST).copied().unwrap_or(l.files.len().min(FEW) as f32 * s_style::panel::ROW_H));
        let (strips, total) = self.review.strips(order, starts, cols, list_h);
        let view_h = ui.available_height();
        // ---- where to go
        let head = |rel: &str| strips.iter().find(|s| matches!(s.part, Part::File(f) if self.review.files[f].rel == rel)).map(|s| s.y);
        let to = match &self.review.go {
            Some(Go::File(rel)) => head(rel),
            Some(Go::Y(y)) => Some(*y),
            Some(Go::Near(rel, by)) => head(rel).map(|y| y + by),
            Some(Go::Change(by)) => {
                // (The line the heading of the file leaves free.)
                let line = self.review.offset + FILE_H;
                let place = |(i, s): (usize, &Strip)| match (s.part, strips.get(i + 1).map(|n| n.part)) {
                    (Part::Hunk(f, i), _) => Some((s.y, f, Some(i))),
                    (Part::File(_), Some(Part::Hunk(..) | Part::Half(..))) => None,
                    (Part::File(f), _) => Some((s.y + FILE_H, f, None)),
                    _ => None,
                };
                let all: Vec<_> = strips.iter().enumerate().filter_map(place).collect();
                // (From the one the keys are at, when it is still about where they left it: the last ones can't come to the top.)
                let now = self.review.reached.as_ref().and_then(|(rel, h)| all.iter().position(|&(_, f, i)| self.review.files[f].rel == *rel && i == *h));
                let next = match now {
                    Some(k) => if *by > 0 { all.get(k + 1) } else { k.checked_sub(1).and_then(|k| all.get(k)) },
                    None if *by > 0 => all.iter().find(|p| p.0 > line - 2.0),
                    None => all.iter().rev().find(|p| p.0 < line - 2.0),
                }.copied();
                if let Some((_, f, i)) = next {
                    self.review.reached = Some((self.review.files[f].rel.clone(), i));
                }
                next.map(|p| p.0 - FILE_H)
            }
            None => None,
        };
        // (A file whose diff isn't read yet is waited for.)
        if to.is_some() || !matches!(self.review.go, Some(Go::File(_))) || self.review.loaded && (self.review.ranged() || snap.git.as_ref().is_none_or(|g| g.changes.len() == self.review.files.len())) {
            self.review.go = None;
        }
        let room = view_h * 0.6;
        let readers: HashMap<u64, Vec<super::viewer::Reader>> = self.review.notes.iter().map(|n| (n.id, self.readers(theme, &self.review.root.join(&n.rel)))).collect();
        let mut scroll = egui::ScrollArea::vertical().id_salt("s-term-review-scroll").auto_shrink(false).drag_to_scroll(false);
        if let Some(y) = to {
            scroll = scroll.vertical_scroll_offset(y.clamp(0.0, (total + room - view_h).max(0.0)));
        }
        let mods = ui.input(|i| i.modifiers);
        let review = &mut self.review;
        let mut heights: Vec<(u64, f32)> = vec![];
        let mut typing = false;
        let (mut at, mut past) = (None, 0.0);
        let mut picked = review.picked.clone();
        let mut draft = review.draft.take();
        let out = scroll.show_viewport(ui, |ui, vp| {
            let origin = ui.max_rect().min;
            // (Room under the last file, for it to reach the top.)
            ui.allocate_rect(Rect::from_min_size(origin, vec2(width, total + if order.len() > 1 { room } else { 0.0 })), Sense::hover());
            let whole = Rect::from_min_size(origin, vec2(width, total.max(vp.max.y)));
            let resp = ui.interact(whole, ui.id().with("s-term-review-text"), CLICK_DRAG);
            let strip_at = |y: f32| strips.partition_point(|s| s.y <= y).checked_sub(1).map(|i| &strips[i]).filter(|s| y < s.y + s.h);
            let char_at = |p: egui::Pos2, round: f32| match strip_at(p.y - origin.y) {
                Some(s) => match s.part {
                    Part::Line(f, i) => {
                        let row = ((p.y - origin.y - s.y) / ROW) as usize;
                        let x = ((p.x - origin.x - gutter) / cw + round).floor().max(0.0) as usize;
                        Some((f, i, (row * cols + x.min(cols)).min(review.files[f].v.len(i).saturating_sub(1))))
                    }
                    _ => None,
                },
                None => None,
            };
            // ---- selecting text, within a file
            if let Some(pos) = resp.interact_pointer_pos() {
                let here = char_at(pos, 0.5);
                if resp.triple_clicked() {
                    picked = here.map(|(f, i, _)| Picked { rel: review.files[f].rel.clone(), a: (i, 0), b: (i, review.files[f].v.len(i).saturating_sub(1)) });
                } else if resp.double_clicked() {
                    picked = char_at(pos, 0.0).map(|(f, i, c)| {
                        let (a, b) = super::viewer::word_at(review.files[f].v.lines[i].1.get(1..).unwrap_or(""), c);
                        Picked { rel: review.files[f].rel.clone(), a: (i, a), b: (i, b) }
                    });
                } else if resp.drag_started() {
                    let from = ui.input(|i| i.pointer.press_origin()).and_then(|p| char_at(p, 0.5));
                    picked = from.map(|(f, i, c)| Picked { rel: review.files[f].rel.clone(), a: (i, c), b: here.filter(|h| h.0 == f).map_or((i, c), |h| (h.1, h.2)) });
                } else if resp.dragged() {
                    if let (Some(p), Some((f, i, c))) = (&mut picked, here) {
                        if review.files[f].rel == p.rel {
                            p.b = (i, c);
                        }
                    }
                    let clip = ui.clip_rect();
                    let dy = if pos.y < clip.top() { clip.top() - pos.y } else if pos.y > clip.bottom() { clip.bottom() - pos.y } else { 0.0 };
                    if dy != 0.0 {
                        ui.scroll_with_delta(vec2(0.0, dy.clamp(-60.0, 60.0)));
                        ui.ctx().request_repaint();
                    }
                } else if resp.clicked() {
                    picked = match (picked.take(), here) {
                        (Some(mut p), Some((f, i, c))) if mods.shift && review.files[f].rel == p.rel => {
                            p.b = (i, c);
                            Some(p)
                        }
                        _ => None,
                    };
                }
            } else if ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !ui.clip_rect().contains(p))) {
                // (Something is clicked elsewhere: a pane, most likely.)
                picked = None;
            }
            // (The text isn't "hovered" while the pointer is on the + over it.)
            let pointer = ui.ctx().pointer_latest_pos().filter(|_| resp.contains_pointer());
            let over = pointer.and_then(|p| strip_at(p.y - origin.y)).and_then(|s| if let Part::Line(f, i) = s.part { Some((f, i)) } else { None });
            // ---- the change under the pointer, or the one the keys went to: only that one says what can be done with it
            if pointer.is_some() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                review.reached = None;
            }
            let reached = review.reached.as_ref().and_then(|(rel, i)| Some((review.files.iter().position(|d| d.rel == *rel)?, *i)));
            let hot = match reached {
                Some((f, i)) => i.map(|i| (f, i)),
                // (Not through the heading held at the top.)
                None => pointer.filter(|p| p.y > ui.clip_rect().min.y + if vp.min.y > 0.5 { FILE_H } else { 0.0 }).and_then(|p| {
                    let k = strips.partition_point(|s| s.y <= p.y - origin.y).checked_sub(1).filter(|&k| p.y - origin.y < strips[k].y + strips[k].h)?;
                    strips[..=k].iter().rev().take_while(|s| !matches!(s.part, Part::File(_) | Part::Group(_) | Part::List)).find_map(|s| if let Part::Hunk(f, i) = s.part { Some((f, i)) } else { None })
                }),
            };
            if over.is_some() && resp.hover_pos().is_some_and(|p| p.x > origin.x + gutter - 8.0) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
            let sel = picked.as_ref().filter(|p| p.a != p.b).and_then(|p| Some((review.files.iter().position(|d| d.rel == p.rel)?, p.ordered())));

            // ---- the file at the top keeps its heading there
            let top = strips.iter().take_while(|s| s.y <= vp.min.y + 0.5).filter(|s| matches!(s.part, Part::File(_) | Part::Group(_))).last().and_then(|s| if let Part::File(f) = s.part { Some(f) } else { None });
            let first_file = top.or_else(|| strips.iter().find_map(|s| if let Part::File(f) = s.part { Some(f) } else { None }));
            at = first_file.map(|f| review.files[f].rel.clone());
            past = first_file.and_then(|f| strips.iter().find(|s| s.part == Part::File(f))).map_or(0.0, |s| vp.min.y - s.y);
            let first = strips.partition_point(|s| s.y + s.h <= vp.min.y);
            let last = strips.partition_point(|s| s.y < vp.max.y);
            let (green, red) = (c32(theme.palette[2]), c32(theme.palette[1]));
            let p = ui.painter().clone();
            let x0 = origin.x;
            // (What is being written is drawn wherever it is: a field that isn't loses the keyboard, and the next word would be the pane's.)
            for s in strips.iter().enumerate().filter(|(i, s)| (first..last).contains(i) || s.part == Part::Draft).map(|s| s.1) {
                let r = Rect::from_min_size(pos2(x0, origin.y + s.y), vec2(width, s.h));
                match s.part {
                    Part::Line(f, i) => {
                        let d = &review.files[f];
                        let (kind, text) = &d.v.lines[i];
                        let text = text.get(1..).unwrap_or("");
                        let tone = match kind {
                            LineKind::Add => Some((green, "+")),
                            LineKind::Del => Some((red, "−")),
                            _ => None,
                        };
                        if let Some((c, sign)) = tone {
                            p.rect_filled(r, 0.0, c.gamma_multiply(0.10));
                            p.text(pos2(x0 + gutter - 16.0, r.min.y + ROW / 2.0), Align2::CENTER_CENTER, sign, font.clone(), c);
                        }
                        let span = |a: f32, b: f32, color: Color32, round: f32| {
                            let n = (s.h / ROW).round() as usize;
                            for row in 0..n {
                                let from = (row * cols) as f32;
                                let (x, y) = (a.max(from), b.min(if row + 1 == n { f32::INFINITY } else { from + cols as f32 }));
                                if y > x {
                                    let at = pos2(x0 + gutter + (x - from) * cw, r.min.y + row as f32 * ROW);
                                    p.rect_filled(Rect::from_min_size(at, vec2((y - x) * cw, ROW)), round, color);
                                }
                            }
                        };
                        if let Some((c, _)) = tone {
                            for &(a, b) in &d.words[i] {
                                span(a as f32, b as f32, c.gamma_multiply(0.26), 3.0);
                            }
                        }
                        if let Some((_, (a, b))) = sel.filter(|(sf, (a, b))| *sf == f && (a.0..=b.0).contains(&i)) {
                            let from = if i == a.0 { a.1 as f32 } else { 0.0 };
                            let to = if i == b.0 { b.1 as f32 } else { d.v.len(i) as f32 - 0.5 };
                            span(from, to, theme.accent.gamma_multiply(0.34), 0.0);
                        }
                        let noted = review.notes.iter().any(|n| !n.lost && n.rel == d.rel && (n.at.0..=n.at.1).contains(&i)) || draft.as_ref().is_some_and(|n| n.rel == d.rel && (n.at.0..=n.at.1).contains(&i));
                        if noted {
                            p.rect_filled(Rect::from_min_size(r.min, vec2(3.0, r.height())), 0.0, theme.accent);
                        }
                        let num = d.v.number(i);
                        if num > 0 {
                            p.text(pos2(x0 + gutter - 26.0, r.min.y + ROW / 2.0), Align2::RIGHT_CENTER, num.to_string(), FontId::monospace(11.0), theme.ink.tertiary);
                        }
                        let lang = crate::syntax::Lang::from_path(&d.v.abs);
                        let mut job = if lang == crate::syntax::Lang::Plain || text.len() > 2000 { egui::text::LayoutJob::simple_singleline(text.to_string(), font.clone(), theme.text) } else { crate::syntax::layout_line(text, lang, font.clone(), theme) };
                        job.sections.iter_mut().for_each(|s| s.format.line_height = Some(ROW));
                        job.break_on_newline = false;
                        job.wrap = egui::text::TextWrapping { max_width: (cols as f32 + 0.5) * cw, break_anywhere: true, ..Default::default() };
                        let g = p.layout_job(job);
                        p.galley(pos2(x0 + gutter, r.min.y - 0.5), g, theme.text);
                        // The way to a remark, on the line under the pointer.
                        if over == Some((f, i)) && !resp.dragged() {
                            let b = Rect::from_center_size(pos2(x0 + 11.0, r.min.y + ROW / 2.0), vec2(18.0, 18.0));
                            let hit = ui.interact(b.expand(2.0), ui.id().with(("s-term-review-add", f, i)), CLICK);
                            hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Remark"));
                            p.rect_filled(b, 5.0, if hit.hovered() { theme.accent } else { theme.header_focused });
                            icons::draw(&p, Icon::Plus, b.shrink(3.0), if hit.hovered() { theme.bar } else { theme.ink.primary });
                            let lines = sel.filter(|(sf, (a, b))| *sf == f && (a.0..=b.0).contains(&i)).map_or((i, i), |(_, (a, b))| (a.0, b.0));
                            if hit.on_hover_text(if lines.0 < lines.1 { "Write a remark on the selected lines" } else { "Write a remark on this line" }).clicked() {
                                todo.push(Do::Write(d.rel.clone(), lines));
                            }
                        }
                    }
                    Part::Hunk(f, i) => {
                        let d = &review.files[f];
                        let (what, line) = hunk_words(&d.v.lines[i].1);
                        let cy = r.center().y;
                        p.hline(egui::Rangef::new(x0, x0 + width), r.min.y + 1.0, egui::Stroke::new(1.0_f32, theme.border.gamma_multiply(0.6)));
                        // At rest only where it is; what can be done comes with the pointer or the keys, in room that is kept.
                        let acts: &[(&str, How, &str)] = match d.v.side(i) {
                            Some(Side::Unstaged) => &[("Discard", How::Discard, "Throws away this change (Undo brings it back)"), ("Stage", How::Stage, "Puts this change in the next commit")],
                            Some(Side::Staged) => &[("Unstage", How::Unstage, "Takes this change out of the next commit")],
                            None => &[],
                        };
                        let id = ui.id().with(("s-term-review-part", &d.rel, i));
                        let on = hot == Some((f, i));
                        let k = ui.ctx().animate_bool_with_time(id, on, 0.1);
                        let mut x = r.max.x - 6.0;
                        for (label, how, tip) in acts {
                            let danger = *how == How::Discard;
                            let (left, clicked) = act(ui, theme, id.with(*label), pos2(x, cy), label, tip, k, false, danger);
                            // (Throwing away stands apart.)
                            x = left - if danger { 14.0 } else { 2.0 };
                            if clicked {
                                todo.push(Do::Part(f, i, *how));
                            }
                        }
                        if reached == Some((f, Some(i))) {
                            p.rect_filled(Rect::from_min_size(r.min + vec2(0.0, 7.0), vec2(3.0, r.height() - 12.0)), 1.5, theme.accent);
                        }
                        let small = FontId::monospace(11.0);
                        let a = p.text(pos2(x0 + gutter, cy), Align2::LEFT_CENTER, &line, small.clone(), theme.ink.secondary);
                        if !what.is_empty() {
                            let room = x - a.max.x - 20.0;
                            p.text(pos2(a.max.x + 10.0, cy), Align2::LEFT_CENTER, s_style::chrome::elide_title(&p, &what, &small, room.max(20.0)), small, theme.ink.secondary);
                        }
                    }
                    Part::Half(f, i) => {
                        let on = review.files[f].v.lines[i].1.starts_with("Staged");
                        let c = if on { green } else { theme.ink.tertiary };
                        p.circle_filled(pos2(x0 + gutter + 4.0, r.center().y), 3.0, c);
                        p.text(pos2(x0 + gutter + 14.0, r.center().y), Align2::LEFT_CENTER, &review.files[f].v.lines[i].1, FontId::proportional(12.5), theme.ink.secondary);
                    }
                    Part::Msg(f) => {
                        let d = &review.files[f];
                        let words = d.v.note.clone().unwrap_or_else(|| "Not text: open it to see it.".into());
                        p.text(pos2(x0 + gutter, r.center().y), Align2::LEFT_CENTER, words, FontId::proportional(12.5), theme.ink.secondary);
                    }
                    Part::Picture(f) => {
                        let d = &review.files[f];
                        let Some(img) = &d.picture else { continue };
                        let tex = review.pictures.entry((d.rel.clone(), d.hash)).or_insert_with(|| ui.ctx().load_texture("s-term-review-image", img.clone(), egui::TextureOptions::LINEAR));
                        let size = picture_size(d, width - 24.0);
                        let at = Rect::from_min_size(pos2(x0 + 12.0, r.min.y + 12.0), size);
                        p.image(tex.id(), at, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        p.rect_stroke(at, 0.0, egui::Stroke::new(1.0_f32, theme.border));
                    }
                    Part::Group(g) => {
                        let g = &groups[g];
                        let cy = r.max.y - 14.0;
                        let mut x = x0 + 4.0;
                        let who = g.who.map(|i| &authors[i]);
                        if let Some(a) = who {
                            a.tile(&p, theme, pos2(x + 9.0, cy), 18.0);
                            x += 26.0;
                        }
                        let semi = FontId::new(13.0, egui::FontFamily::Name(s_style::fonts::SEMIBOLD.into()));
                        let name = s_style::chrome::elide_title(&p, who.map_or("No agent", |a| &a.name), &semi, width * 0.6);
                        let a = p.text(pos2(x, cy), Align2::LEFT_CENTER, name, semi, theme.ink.primary);
                        let b = p.text(pos2(a.max.x + 10.0, cy), Align2::LEFT_CENTER, plural(g.files as u32, "file"), FontId::proportional(12.5), theme.ink.secondary);
                        counts(&p, theme, pos2(b.max.x + 10.0, cy), g.adds, g.dels);
                    }
                    Part::List => {
                        let Some(l) = list else { continue };
                        // (Its names stand under the first line's: the rows reach a little past them.)
                        let at = Rect::from_min_max(r.min - vec2(14.0, 0.0), r.max + vec2(10.0, 0.0));
                        let mut col = ui.new_child(egui::UiBuilder::new().id_salt("s-term-review-top").max_rect(at));
                        s_style::panel::body(&mut col, theme, "review", |p| hits.extend(l.show(p, theme, None)));
                        heights.push((LIST, col.min_rect().height()));
                    }
                    Part::Note(k) => {
                        let n = &review.notes[k];
                        let h = note_card(ui, theme, r, gutter, n, readers.get(&n.id).map_or(&[], |r| r), todo);
                        heights.push((n.id, h));
                    }
                    Part::Draft => {
                        if let Some(d) = &mut draft {
                            let (h, on) = draft_card(ui, theme, r, gutter, d, todo);
                            heights.push((0, h));
                            typing |= on;
                        }
                    }
                    // (Drawn after the lines, which pass under them.)
                    Part::File(_) => {}
                }
            }
            for (k, s) in strips.iter().enumerate().skip(first).take(last - first) {
                if let Part::File(f) = s.part {
                    if top != Some(f) {
                        let more = !review.folded(&review.files[f]) && strips.get(k + 1).is_some();
                        file_head(ui, theme, Rect::from_min_size(pos2(x0, origin.y + s.y), vec2(width, FILE_H)), review, f, authors, snap, more, (reached.is_some(), reached == Some((f, None))), todo);
                    }
                }
            }
            if let Some(f) = top {
                let next = strips.iter().find(|s| s.y > vp.min.y + 0.5 && matches!(s.part, Part::File(_) | Part::Group(_))).map_or(f32::INFINITY, |s| s.y);
                let own = strips.iter().find(|s| s.part == Part::File(f)).map_or(0.0, |s| s.y);
                // (A folded one goes with the scroll.)
                let y = if review.folded(&review.files[f]) { own } else { vp.min.y.min(next - FILE_H - GAP).max(own) };
                let r = Rect::from_min_size(pos2(x0, origin.y + y), vec2(width, FILE_H));
                if y > own {
                    p.rect_filled(r.expand2(vec2(1.0, 0.0)), 0.0, c32(theme.bg));
                }
                file_head(ui, theme, r, review, f, authors, snap, true, (reached.is_some(), reached == Some((f, None))), todo);
            }

            // ---- what can be done with the selection, by its end
            if let Some((f, (a, b))) = sel.filter(|_| !resp.dragged()) {
                let end = strips.iter().find(|s| s.part == Part::Line(f, b.0)).map(|s| s.y + s.h);
                if let Some(y) = end.filter(|y| (vp.min.y..vp.max.y).contains(y)) {
                    let at = pos2(x0 + gutter, (origin.y + y + 4.0).min(ui.clip_rect().max.y - 34.0));
                    let mut pill = ui.new_child(egui::UiBuilder::new().id_salt("s-term-review-pill").max_rect(Rect::from_min_size(at, vec2(260.0, 32.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    let back = pill.painter().add(egui::Shape::Noop);
                    pill.spacing_mut().item_spacing.x = 4.0;
                    pill.add_space(4.0);
                    if button(&mut pill, theme, "Write a remark", "On the selected lines, for the agent", Tone::Main, true) {
                        todo.push(Do::Write(review.files[f].rel.clone(), (a.0, b.0)));
                    }
                    if button(&mut pill, theme, "Copy", "Copy the selected text (Ctrl+C)", Tone::Plain, true) {
                        todo.extend(review.picked_text().map(Do::Copy));
                    }
                    let r = pill.min_rect().expand2(vec2(4.0, 3.0));
                    pill.painter().set(back, egui::epaint::RectShape::new(r, 9.0, theme.elevated, egui::Stroke::new(1.0_f32, theme.border)));
                }
            }
        });
        (review.offset, review.page) = (out.state.offset.y, out.inner_rect.height());
        (review.at, review.past) = (at, past);
        review.picked = picked;
        // (A draft whose file isn't there any more, or is folded, is kept.)
        review.draft = draft;
        for (id, h) in heights {
            if review.heights.insert(id, h) != Some(h) {
                ui.ctx().request_repaint();
            }
        }
        self.typing |= typing;
    }

    fn carry_out(&mut self, snap: &Snapshot, todo: Vec<Do>, actions: &mut Vec<UiAction>) {
        for d in todo {
            match d {
                Do::Fold(rel, on) => {
                    self.review.keep_head(&rel);
                    self.review.folds.insert(rel, on);
                }
                Do::Read(rel, on) => {
                    let Some(hash) = self.review.files.iter().find(|d| d.rel == rel).map(|d| d.hash) else { continue };
                    self.review.keep_head(&rel);
                    self.review.folds.remove(&rel);
                    if on {
                        self.review.read.insert(rel, hash);
                    } else {
                        self.review.read.remove(&rel);
                        self.review.folds.insert(rel, false);
                    }
                }
                Do::Part(f, i, how) => {
                    let d = &self.review.files[f];
                    if let Some(hunk) = d.v.hunk(i) {
                        self.change(crate::changes::Job::Hunk { root: snap.root.clone(), rel: d.rel.clone(), hunk, how });
                    }
                }
                Do::File(rel, what) => self.change_file(snap, &rel, what),
                Do::View(p) => actions.push(UiAction::ViewAt(p, None)),
                Do::Edit(p, line) => actions.push(UiAction::Edit(p, line)),
                Do::Open(p) => actions.push(UiAction::OpenExternal(p)),
                Do::Write(rel, at) => {
                    // (One at a time: what was being written is kept as a remark.)
                    self.review.add_note();
                    self.review.draft = Some(self.review.draft_at(rel, at, String::new(), true));
                    self.review.picked = None;
                }
                Do::Change(id) => {
                    self.review.add_note();
                    if let Some(n) = self.review.notes.iter().find(|n| n.id == id) {
                        self.review.draft = Some(Draft { rel: n.rel.clone(), at: n.at, nums: n.nums, lines: n.lines.clone(), text: n.text.clone(), focus: true, had: false, of: Some(id) });
                    }
                }
                Do::Drop(id) => self.review.notes.retain(|n| n.id != id),
                Do::To(id, pane) => {
                    if let Some(n) = self.review.notes.iter_mut().find(|n| n.id == id) {
                        n.to = Some(pane);
                    }
                }
                Do::Add => self.review.add_note(),
                Do::Cancel => self.review.draft = None,
                Do::Copy(s) => actions.push(UiAction::Copy(s)),
            }
        }
    }
}

impl Review {
    /// What remarks here are on, in the message to the agent; nothing for what isn't committed.
    fn about(&self, branch: &str) -> String {
        match &self.range {
            Range::Open => String::new(),
            Range::Branch if branch.starts_with("HEAD") => "the commits here".into(),
            Range::Branch => format!("the branch {branch}"),
            Range::Commit(h) if self.name.is_empty() => format!("commit {h}"),
            Range::Commit(h) => format!("commit {h} ({})", self.name),
        }
    }

    /// What is being written becomes a remark (or changes the one it was).
    fn add_note(&mut self) {
        let Some(d) = self.draft.take() else { return };
        let text = d.text.trim().to_string();
        if let Some(n) = d.of.and_then(|id| self.notes.iter_mut().find(|n| n.id == id)) {
            if !text.is_empty() {
                n.text = text;
            }
            return;
        }
        if text.is_empty() {
            return;
        }
        let here = self.files.iter().find(|f| f.rel == d.rel).and_then(|f| f.v.lines.get(d.at.0..=d.at.1)).is_some_and(|l| l.iter().map(|l| &l.1).eq(&d.lines));
        self.notes.push(Note { id: self.next_note, rel: d.rel, at: d.at, nums: d.nums, lines: d.lines, text, to: None, lost: !here });
        self.next_note += 1;
    }

    /// A remark to write on lines `at` of the diff of `rel`.
    fn draft_at(&self, rel: String, at: (usize, usize), text: String, focus: bool) -> Draft {
        let f = self.files.iter().find(|f| f.rel == rel);
        let lines = f.and_then(|f| f.v.lines.get(at.0..=at.1)).unwrap_or_default().iter().map(|l| l.1.clone()).collect();
        Draft { nums: f.map_or((0, 0), |f| f.v.numbers(at.0, at.1)), rel, at, lines, text, focus, had: false, of: None }
    }

    /// The file is about to fold while its heading is held at the top: it stays in view.
    fn keep_head(&mut self, rel: &str) {
        if self.at.as_deref() == Some(rel) {
            self.go = Some(Go::File(rel.into()));
        }
    }
}

/// The first agent that edited a file; past the last one for none.
fn author_of(authors: &[Author], rel: &str) -> usize {
    authors.iter().position(|a| a.files.contains(rel)).unwrap_or(authors.len())
}

/// Review's first line: how many files, whose, and how many of them were read.
fn answer(n: usize, read: usize, who: Option<&str>, cut: bool) -> String {
    let files = match who {
        Some(w) => format!("{} by {w}", crate::words::count(n, "file")),
        None if cut => format!("The first {n} files"),
        None => format!("{} changed", crate::words::count(n, "file")),
    };
    match read {
        0 => files,
        r if r < n => format!("{files}, {r} read"),
        _ if n == 1 => format!("{files}, read"),
        _ => format!("{files}, all read"),
    }
}

/// "+12 −3" from `at` (its left, middle) on; where it ends.
fn counts(p: &egui::Painter, theme: &Theme, at: egui::Pos2, adds: u32, dels: u32) -> f32 {
    let font = FontId::proportional(12.5);
    let mut x = at.x;
    for (n, sign, c) in [(adds, "+", theme.palette[2]), (dels, "−", theme.palette[1])] {
        if n > 0 {
            x = p.text(pos2(x, at.y), Align2::LEFT_CENTER, format!("{sign}{n}"), font.clone(), c32(c)).max.x + 6.0;
        }
    }
    x - 6.0
}

/// A word to click on a file's heading (`solid`: with a ground of its own) or on a change, which is quieter; `k`: how far it
/// shows. It ends at `end` (its right, middle). Where it begins, whether it shows or not, and whether it was clicked.
#[allow(clippy::too_many_arguments)]
fn act(ui: &egui::Ui, theme: &Theme, id: Id, end: egui::Pos2, label: &str, tip: &str, k: f32, solid: bool, danger: bool) -> (f32, bool) {
    let family = if solid { egui::FontFamily::Name(s_style::fonts::SEMIBOLD.into()) } else { egui::FontFamily::Proportional };
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::new(12.5, family), theme.ink.secondary);
    let pad = if solid { 9.0 } else { 7.0 };
    let r = Rect::from_min_max(pos2(end.x - g.size().x - 2.0 * pad, end.y - 11.0), pos2(end.x, end.y + 11.0));
    if k <= 0.0 {
        return (r.min.x, false);
    }
    let hit = ui.interact(r, id, CLICK);
    hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let bad = theme.tone.bad;
    let (fill, ink) = match (hit.hovered(), danger) {
        (true, true) => (bad.soft, bad.fg),
        (true, false) => (lerp_color(theme.header_focused, theme.ink.primary, 0.12), theme.ink.primary),
        (false, _) => (if solid { theme.header_focused } else { Color32::TRANSPARENT }, if solid { theme.ink.primary } else { theme.ink.secondary }),
    };
    if hit.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().rect_filled(r, 6.0, fill.gamma_multiply(k));
    ui.painter().galley_with_override_text_color(pos2(r.min.x + pad, end.y - g.size().y / 2.0), g, ink.gamma_multiply(k));
    (r.min.x, hit.on_hover_text(tip).clicked())
}

/// A file's heading: folds it, says what it is and whose, and whether it was read. What can be done with all of it comes with
/// the pointer, or when the `keys` are at a change (at one of this file's own, that is no part of it), in room that is kept.
#[allow(clippy::too_many_arguments)]
fn file_head(ui: &mut egui::Ui, theme: &Theme, r: Rect, review: &Review, f: usize, authors: &[Author], snap: &Snapshot, more: bool, keys: (bool, bool), todo: &mut Vec<Do>) {
    let d = &review.files[f];
    let folded = review.folded(d);
    let read = review.is_read(d);
    // (Of a range of commits, nothing can be staged or thrown away.)
    let change = snap.git.as_ref().filter(|_| !review.ranged()).and_then(|g| g.changes.iter().find(|c| c.rel == d.rel));
    let kind = change.map(|c| c.kind).or(d.kind);
    let id = Id::new(("s-term-review-file", &d.rel));
    let resp = ui.interact(r, id, CLICK);
    let hover = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
    let round = if folded || !more { egui::Rounding::same(8.0) } else { egui::Rounding { nw: 8.0, ne: 8.0, sw: 0.0, se: 0.0 } };
    ui.painter().rect_filled(r, round, lerp_color(theme.header, theme.header_focused, hover * 0.5));
    let cy = r.center().y;
    // ---- at its end, always: read
    let g = ui.painter().layout_no_wrap("Read".into(), FontId::proportional(12.5), theme.ink.secondary);
    let cr = Rect::from_min_max(pos2(r.max.x - 8.0 - g.size().x - 28.0, cy - 12.0), pos2(r.max.x - 8.0, cy + 12.0));
    {
        let hit = ui.interact(cr, id.with("read"), CLICK);
        hit.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, read, "Read"));
        let ink = if hit.hovered() || read { theme.ink.primary } else { theme.ink.secondary };
        let b = Rect::from_center_size(pos2(cr.min.x + 11.0, cy), vec2(15.0, 15.0));
        if read {
            ui.painter().rect_filled(b, 4.0, theme.accent);
            icons::draw(ui.painter(), Icon::Check, b.shrink(1.5), theme.bar);
        } else {
            ui.painter().rect_stroke(b, 4.0, egui::Stroke::new(1.2_f32, ink));
        }
        ui.painter().galley_with_override_text_color(pos2(cr.min.x + 23.0, cy - g.size().y / 2.0), g, ink);
        if hit.on_hover_text("Folds it away. It comes back if it changes again").clicked() {
            todo.push(Do::Read(d.rel.clone(), !read));
        }
    }
    // ---- before it, when it is asked for: throwing it away, set apart; staging it; the menu
    let menu = id.with("menu");
    let open = ui.memory(|m| m.is_popup_open(menu));
    let hot = open || keys.1 || !keys.0 && ui.rect_contains_pointer(r);
    let k = ui.ctx().animate_bool_with_time(id.with("acts"), hot, 0.1);
    let wide = r.width() > 560.0;
    let mut end = cr.min.x - 12.0;
    if let Some(c) = change {
        let mut acts = vec![];
        if c.kind == ChangeKind::Untracked {
            acts.push(("Delete file", "Delete", "It goes to the trash", Click::Trash));
        } else if c.can_discard() {
            acts.push(("Discard file", "Discard", "Its changes are thrown away (Undo brings them back)", Click::Discard));
        }
        if c.unstaged {
            acts.push(("Stage file", "Stage", "All of it goes in the next commit", Click::Stage(true)));
        } else if c.staged {
            acts.push(("Unstage file", "Unstage", "It stays out of the next commit", Click::Stage(false)));
        }
        for (label, short, tip, what) in acts {
            let danger = matches!(what, Click::Trash | Click::Discard);
            let (left, clicked) = act(ui, theme, id.with(label), pos2(end, cy), if wide { label } else { short }, tip, k, true, danger);
            end = left - if danger { 14.0 } else { 4.0 };
            if clicked {
                todo.push(Do::File(d.rel.clone(), what));
            }
        }
    }
    if kind != Some(ChangeKind::Deleted) {
        // What is wanted now and then, under one button.
        let at = Rect::from_min_max(pos2(end - 24.0, cy - 12.0), pos2(end, cy + 12.0));
        end = at.min.x - 4.0;
        if k > 0.0 {
            let mut bar = ui.new_child(egui::UiBuilder::new().id_salt(id.with("bar")).max_rect(at));
            bar.multiply_opacity(k);
            let dots = tool(&mut bar, theme, Pic::Dots, "More", (true, open));
            if dots.clicked() {
                bar.memory_mut(|m| m.toggle_popup(menu));
            }
            let md = ext_in(&d.v.abs, &["md", "markdown", "mdx"]);
            egui::popup::popup_below_widget(&bar, menu, &dots, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(220.0);
                if ui.button(if review.commit().is_some() { "See the whole file, as it is today" } else { "See the whole file" }).clicked() {
                    todo.push(Do::View(d.v.abs.clone()));
                }
                if ui.button("Edit it, in a pane").clicked() {
                    todo.push(Do::Edit(d.v.abs.clone(), d.v.first_change()));
                }
                if ui.button(if md { "Open with the Markdown program" } else { "Open with its program" }).clicked() {
                    todo.push(Do::Open(d.v.abs.clone()));
                }
            });
        }
    }
    end -= 6.0;
    // ---- what it is
    let p = ui.painter().with_clip_rect(Rect::from_min_max(r.min, pos2(end, r.max.y)).intersect(ui.clip_rect()));
    icons::draw(&p, if folded { Icon::ChevronRight } else { Icon::ChevronDown }, icons::center_rect(pos2(r.min.x + 14.0, cy), 10.0), theme.ink.secondary);
    let (icon, ic) = file_icon(&d.v.abs, false, false, theme);
    icons::draw(&p, icon, icons::center_rect(pos2(r.min.x + 33.0, cy), 15.0), ic);
    let (dir, name) = d.rel.rsplit_once('/').map_or((String::new(), d.rel.as_str()), |(a, b)| (format!("{a}/"), b));
    let semi = FontId::new(13.0, egui::FontFamily::Name(s_style::fonts::SEMIBOLD.into()));
    let small = FontId::proportional(12.5);
    let mut x = r.min.x + 46.0;
    let ink = if read { theme.ink.secondary } else { theme.ink.primary };
    let nr = p.text(pos2(x, cy), Align2::LEFT_CENTER, s_style::chrome::elide_title(&p, name, &semi, (end - x).max(30.0)), semi, ink);
    x = counts(&p, theme, pos2(nr.max.x + 10.0, cy + 0.5), d.v.adds, d.v.dels) + 10.0;
    let by: Vec<&Author> = authors.iter().filter(|a| a.files.contains(&d.rel)).collect();
    for a in &by {
        a.tile(&p, theme, pos2(x + 8.0, cy), 16.0);
        x += 20.0;
    }
    x += if by.is_empty() { 0.0 } else { 6.0 };
    let mut word = |s: &str, c: Color32| {
        if end - x > 30.0 {
            x = p.text(pos2(x, cy + 0.5), Align2::LEFT_CENTER, s_style::chrome::elide_title(&p, s, &small, end - x), small.clone(), c).max.x + 10.0;
        }
    };
    if let Some(k) = kind.filter(|k| k.news().is_some()) {
        word(k.news().unwrap_or_default(), k.color(theme));
    }
    if let Some(old) = &d.old {
        word(&format!("was {old}"), theme.ink.secondary);
    }
    if let Some(c) = change.filter(|c| c.staged) {
        word(if c.unstaged { "partly staged" } else { "staged" }, c32(theme.palette[2]));
    }
    if review.read.contains_key(&d.rel) && !read {
        word("changed since you read it", theme.accent);
    }
    if folded && !read && d.long() && !review.folds.contains_key(&d.rel) {
        // (Of a long new file only the beginning is kept: `shorten`.)
        word(&format!("{} lines, folded", d.v.lines.len().max((d.v.adds + d.v.dels) as usize)), theme.ink.secondary);
    }
    // (Its folder, or the last one of its path: a piece of a name says nothing.)
    let last = dir.trim_end_matches('/').rsplit_once('/').map_or(String::new(), |(_, l)| format!("…/{l}/"));
    let wide = |s: &str| p.layout_no_wrap(s.to_string(), small.clone(), Color32::WHITE).size().x;
    if let Some(dir) = [&dir, &last].into_iter().find(|s| !s.is_empty() && x + wide(s) <= end) {
        p.text(pos2(x, cy + 0.5), Align2::LEFT_CENTER, dir, small.clone(), theme.ink.secondary);
    }
    let resp = resp.on_hover_text(format!("{}{}", d.rel, by.iter().map(|a| format!("\nEdited by {}", a.name)).collect::<String>()));
    if resp.clicked() {
        todo.push(Do::Fold(d.rel.clone(), !folded));
    }
}

/// A remark under its lines. Returns how high it is.
fn note_card(ui: &mut egui::Ui, theme: &Theme, r: Rect, gutter: f32, n: &Note, readers: &[super::viewer::Reader], todo: &mut Vec<Do>) -> f32 {
    let at = Rect::from_min_max(pos2(r.min.x + gutter - 8.0, r.min.y + 4.0), pos2(r.max.x - 8.0, r.max.y));
    let mut card = ui.new_child(egui::UiBuilder::new().id_salt(("s-term-note", n.id)).max_rect(at));
    let out = egui::Frame::none().fill(theme.elevated).stroke(egui::Stroke::new(1.0_f32, theme.border)).rounding(8.0).inner_margin(egui::Margin::symmetric(10.0, 7.0)).show(&mut card, |ui| {
        ui.set_width(ui.available_width());
        if n.lost {
            let was: String = n.lines.iter().find(|l| l.len() > 1).map(|l| l[1..].trim().chars().take(60).collect()).unwrap_or_default();
            ui.label(RichText::new(format!("On lines that changed since:  {was}")).size(12.5).color(theme.ink.secondary));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if tool(ui, theme, Pic::I(Icon::Trash), "Delete this remark", (true, false)).clicked() {
                todo.push(Do::Drop(n.id));
            }
            if !n.lost && tool(ui, theme, Pic::I(Icon::Pencil), "Change it", (true, false)).clicked() {
                todo.push(Do::Change(n.id));
            }
            // Whom it goes to, when there is a choice; a click goes to the next one.
            if let Some(who) = readers.iter().find(|r| Some(r.pane) == n.to).or(readers.first()).filter(|_| readers.len() > 1) {
                let font = FontId::proportional(12.5);
                let name = s_style::chrome::elide_title(ui.painter(), &format!("to {}", who.name), &font, 170.0);
                let g = ui.painter().layout_no_wrap(name, font, theme.ink.secondary);
                let (r, hit) = ui.allocate_exact_size(vec2(g.size().x + 32.0, 24.0), CLICK);
                hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &who.name));
                if hit.hovered() {
                    ui.painter().rect_filled(r, 6.0, theme.header_focused);
                }
                tile(ui.painter(), theme, who.tool, who.color, pos2(r.min.x + 12.0, r.center().y), 16.0);
                ui.painter().galley(pos2(r.min.x + 25.0, r.center().y - g.size().y / 2.0), g, theme.ink.secondary);
                if hit.on_hover_text("The agent it goes to. Click for another one in this project").clicked() {
                    todo.extend(readers.iter().cycle().skip_while(|r| r.pane != who.pane).nth(1).map(|r| Do::To(n.id, r.pane)));
                }
            }
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(&n.text).size(13.0).color(theme.ink.primary)).wrap());
            });
        });
    });
    out.response.rect.height() + 10.0
}

/// The remark being written, under its lines. Returns how high it is, and whether it has the keyboard.
fn draft_card(ui: &mut egui::Ui, theme: &Theme, r: Rect, gutter: f32, d: &mut Draft, todo: &mut Vec<Do>) -> (f32, bool) {
    let id = Id::new("s-term-review-remark");
    // (egui takes the keyboard from a field at an Esc before the field sees it.)
    let on = ui.memory(|m| m.has_focus(id)) || d.had && ui.input(|i| i.key_pressed(egui::Key::Escape));
    // Enter keeps it, Shift+Enter begins a line, Esc lets go of it (and drops an empty one).
    let hit = |ui: &egui::Ui, k| on && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
    let mut add = hit(ui, egui::Key::Enter);
    if hit(ui, egui::Key::Escape) {
        if d.text.trim().is_empty() { todo.push(Do::Cancel) } else { ui.memory_mut(|m| m.surrender_focus(id)) }
    }
    let at = Rect::from_min_max(pos2(r.min.x + gutter - 8.0, r.min.y + 4.0), pos2(r.max.x - 8.0, r.max.y));
    let mut card = ui.new_child(egui::UiBuilder::new().id_salt("s-term-draft").max_rect(at));
    let stroke = egui::Stroke::new(1.0_f32, if on { theme.accent } else { theme.border });
    let out = egui::Frame::none().fill(theme.elevated).stroke(stroke).rounding(8.0).inner_margin(egui::Margin::symmetric(10.0, 8.0)).show(&mut card, |ui| {
        ui.set_width(ui.available_width());
        let hint = RichText::new("What should be different here?").color(theme.ink.tertiary);
        let newline = egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter);
        let field = ui.add(egui::TextEdit::multiline(&mut d.text).id(id).hint_text(hint).frame(false).desired_rows(2).desired_width(f32::INFINITY).margin(egui::Margin::ZERO).return_key(newline).font(FontId::proportional(13.0)));
        if std::mem::take(&mut d.focus) {
            field.request_focus();
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            add |= button(ui, theme, if d.of.is_some() { "Save" } else { "Add remark" }, "Keeps it here until you send them all (Enter). Shift+Enter begins a new line", Tone::Main, !d.text.trim().is_empty());
            if button(ui, theme, "Cancel", "", Tone::Plain, true) {
                todo.push(Do::Cancel);
            }
        });
    });
    if add && !d.text.trim().is_empty() {
        todo.push(Do::Add);
    }
    d.had = ui.memory(|m| m.has_focus(id));
    (out.response.rect.height() + 12.0, d.had)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::Repo;

    fn cut(s: &str, r: &[(u32, u32)]) -> Vec<String> {
        r.iter().map(|&(a, b)| s.chars().skip(a as usize).take((b - a) as usize).collect()).collect()
    }

    #[test]
    fn a_remark_whose_line_is_gone_goes_to_a_line_that_shows_it() {
        let v = super::super::viewer::classify("diff --git a/a b/a\n@@ -1,2 +1,2 @@\n one\n+two\n\\ No newline at end of file".lines().map(String::from), true);
        assert!(matches!(v.lines[4].0, LineKind::Meta) && matches!(v.lines[1].0, LineKind::Hunk), "{:?}", v.lines.iter().map(|l| &l.1).collect::<Vec<_>>());
        assert_eq!((near(&v, 4), near(&v, 3), near(&v, 0), near(&FileView::default(), 0)), (3, 3, 2, 0));
    }

    #[test]
    fn pictures_are_kept_as_large_as_they_show() {
        let red = |w, h| egui::ColorImage::new([w, h], Color32::from_rgb(200, 10, 10));
        assert_eq!(small(red(300, 200)).size, [300, 200]);
        let s = small(red(1920, 1440));
        assert_eq!((s.size, s.pixels[5]), ([680, 510], Color32::from_rgb(200, 10, 10)));
        assert_eq!(small(red(4000, 2)).size, [1200, 1]);
    }

    #[test]
    fn only_the_words_that_changed_are_marked() {
        let (a, b) = ("    scores = q @ k / math.sqrt(d)", "    scores = q @ k / math.sqrt(abs(d))");
        let (x, y) = differing(a, b).unwrap();
        assert!(x.is_empty() && cut(b, &y).concat() == "abs()", "{:?} {:?}", cut(a, &x), cut(b, &y));
        let (x, y) = differing("let größe = 1;", "let größe = 22;").unwrap();
        assert_eq!((cut("let größe = 1;", &x), cut("let größe = 22;", &y)), (vec!["1".to_string()], vec!["22".to_string()]));
        // Two lines with nothing in common are just two lines.
        assert!(differing("import os", "return self.drop(y)").is_none());
    }

    #[test]
    fn a_removed_line_is_set_against_the_one_most_like_it() {
        let v = super::super::viewer::classify(["@@ -1,2 +1,3 @@", "-a = one(1)", "-b = two(2)", "+# new", "+a = one(3)", "+b = two(4)"].into_iter().map(String::from), true);
        let w = changed_words(&v);
        assert_eq!((cut("a = one(1)", &w[1]), cut("a = one(3)", &w[4])), (vec!["1".to_string()], vec!["3".to_string()]));
        assert_eq!((cut("b = two(2)", &w[2]), cut("b = two(4)", &w[5])), (vec!["2".to_string()], vec!["4".to_string()]));
        assert!(w[3].is_empty());
    }

    #[test]
    fn a_remark_finds_its_lines_again() {
        let of = |s: &[&str]| super::super::viewer::classify(s.iter().map(|l| l.to_string()), true);
        let v = of(&["@@ -1 +1,4 @@", "+x", "+y", "+x", "+z"]);
        assert_eq!(find_again(&v, &["+x".into()], 3), Some(3));
        assert_eq!(find_again(&v, &["+x".into(), "+z".into()], 1), Some(3));
        assert_eq!(find_again(&v, &["+gone".into()], 1), None);
    }

    #[test]
    fn remarks_go_as_one_message() {
        let n = |rel: &str, line: u32, text: &str| (rel.to_string(), (line, line), vec!["+a".to_string()], text.to_string());
        let one = letter(&[n("a.py", 3, "why?")], "");
        assert!(one.starts_with("About a.py, line 3:\n> +a\n") && one.ends_with("why?"), "{one}");
        let two = letter(&[n("a.py", 3, "why?"), n("b.py", 9, "no")], "");
        assert!(two.starts_with("2 remarks on your changes:") && two.contains("1. About a.py, line 3") && two.contains("2. About b.py, line 9"), "{two}");
        // Those on what is committed say where that is.
        let one = letter(&[n("a.py", 3, "why?")], "commit 1a2b3c4 (Sign in)");
        assert!(one.starts_with("A remark on commit 1a2b3c4 (Sign in):\n\nAbout a.py, line 3:"), "{one}");
        assert!(letter(&[n("a.py", 3, "why?"), n("b.py", 9, "no")], "the branch wip").starts_with("2 remarks on the branch wip:\n\n1. About"));
    }

    /// The files of a range of `r`, with what became of each, and their diffs.
    fn range(r: &Repo, range: Range, new: &[&str]) -> Option<(Plan, Vec<Diff>)> {
        let w = Want { root: r.root(), head: String::new(), files: new.iter().map(|f| (f.to_string(), true)).collect(), range, fresh: false };
        let Found::Plan(p) = find_range(&w, OwnWork::default().look(&w.root).as_ref(), &mut None) else { return None };
        let diffs = p.items.iter().map(|i| read_diff(&w.root, i, p.sides.as_ref())).collect();
        Some((p, diffs))
    }

    fn said(diffs: &[Diff]) -> Vec<String> {
        diffs.iter().map(|d| format!("{} {} +{} -{}", d.kind.map_or("", |k| k.badge()), d.rel, d.v.adds, d.v.dels)).collect()
    }

    fn line_of(d: &Diff, text: &str) -> Option<u32> {
        d.v.lines.iter().position(|l| l.1 == text).map(|i| d.v.number(i))
    }

    #[test]
    fn a_branch_is_all_it_has_of_its_own() {
        let r = Repo::new("range-branch");
        r.sh("git switch -q -c wip");
        assert!(OwnWork::default().look(&r.root()).is_none() && range(&r, Range::Branch, &[]).is_none(), "it has nothing of its own yet");
        r.sh("sed -i 's/^3$/three/' a.txt && echo b > b.txt && git add . && git commit -qm wip && git switch -q main && echo m > main.txt && sed -i 's/^1$/one/' a.txt && git add . && git commit -qm newer && git switch -q wip && echo 11 >> a.txt && echo c > c.txt");
        // Committed, not committed and not known to git; not what the main branch did since.
        let (p, diffs) = range(&r, Range::Branch, &["c.txt"]).unwrap();
        assert_eq!(said(&diffs), ["M a.txt +2 -1", "new b.txt +1 -0", "new c.txt +1 -0"]);
        assert_eq!((line_of(&diffs[0], "+three"), line_of(&diffs[0], "+11"), p.cut), (Some(3), Some(11), false));
        assert!(diffs.iter().all(|d| (0..d.v.lines.len()).all(|i| d.v.side(i).is_none())), "a part of it could be staged");
        let mut own = OwnWork::default();
        let o = own.look(&r.root()).unwrap();
        assert_eq!((o.base.as_str(), o.commits, o.from), ("main", 1, r.sh("git merge-base main wip")));
        // It follows new commits, and the main branch when that is merged in.
        r.sh("git add . && git commit -qm more && git merge -q --no-edit main 2>/dev/null || (git checkout -q --theirs . && git add . && git commit -qm merged)");
        assert_eq!(own.look(&r.root()).unwrap().from, r.sh("git rev-parse main"));
        assert!(range(&r, Range::Branch, &[]).unwrap().1.iter().all(|d| d.rel != "main.txt"));
        // The main branch is measured against the remote's.
        r.sh("git switch -q main");
        assert!(own.look(&r.root()).is_none());
        r.sh("git clone -q --bare . ../far.git && git remote add origin ../far.git && git fetch -q && git branch -q -u origin/main && echo x > x.txt && git add . && git commit -qm x");
        assert_eq!(own.look(&r.root()).map(|o| (o.base, o.commits)), Some(("origin/main".into(), 1)));
    }

    #[test]
    fn a_commit_is_what_it_changed() {
        let r = Repo::new("range-commit");
        let at = |rev: &str| Range::Commit(r.sh(&format!("git rev-parse --short {rev}")));
        // The first of all, against nothing.
        let (p, diffs) = range(&r, at("HEAD"), &[]).unwrap();
        assert_eq!((said(&diffs), p.name.as_str()), (vec!["new a.txt +10 -0".to_string()], "first"));
        // A renamed file, with a change and without; what is on disk since doesn't count.
        r.sh("git mv a.txt z.txt && git commit -qm moved && mkdir d && git mv z.txt d/y.txt && sed -i 's/^3$/three/' d/y.txt && git commit -qam 'moved again' && echo later >> d/y.txt");
        let (_, diffs) = range(&r, at("HEAD~1"), &[]).unwrap();
        assert_eq!((said(&diffs), diffs[0].v.note.as_deref()), (vec!["R z.txt +0 -0".to_string()], Some("Renamed from a.txt, and nothing else.")));
        let (_, diffs) = range(&r, at("HEAD"), &[]).unwrap();
        assert_eq!((said(&diffs), diffs[0].old.as_deref(), line_of(&diffs[0], "+three")), (vec!["R d/y.txt +1 -1".to_string()], Some("z.txt"), Some(3)));
        // A merge, against the branch it went into; and files that aren't text.
        r.sh("git commit -qam later && git switch -q -c side HEAD~1 && printf '\\0\\1' > b.bin && echo s > s.txt && git add . && git commit -qm side && git switch -q main && git merge -q --no-ff -m 'Merge side' side");
        let (p, diffs) = range(&r, at("HEAD"), &[]).unwrap();
        assert_eq!((said(&diffs), p.name.as_str()), (vec!["new b.bin +0 -0".to_string(), "new s.txt +1 -0".into()], "Merge side"));
        assert!(diffs[0].v.is_binary() && !diffs[1].v.is_binary());
        assert!(range(&r, Range::Commit("0123456789".into()), &[]).is_none(), "there is no such commit");
    }

    #[test]
    fn the_first_line_says_how_much_there_is_and_how_much_was_read() {
        let say = |n, read, who, cut| answer(n, read, who, cut);
        assert_eq!([say(5, 2, None, false), say(5, 0, None, false), say(5, 5, None, false), say(1, 1, None, false)], ["5 files changed, 2 read", "5 files changed", "5 files changed, all read", "1 file changed, read"]);
        assert_eq!([say(2, 0, Some("Fix the login"), false), say(400, 3, None, true)], ["2 files by Fix the login", "The first 400 files, 3 read"]);
    }

    #[test]
    fn a_change_says_where_it_is() {
        assert_eq!(hunk_words("@@ -8,7 +8,9 @@ def scaled_dot(q, k):"), ("def scaled_dot(q, k):".into(), "line 8".into()));
        assert_eq!(hunk_words("@@ -1 +1 @@"), (String::new(), "line 1".into()));
    }
}
