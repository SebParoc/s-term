//! Links in terminal panes and in the viewer's code: web addresses, OSC 8 hyperlinks, and files and folders that
//! exist (`src/app.rs:42:10`, `"a file.txt"`, `File "x.py", line 3`, a bare name from `ls`).

use std::path::{Path, PathBuf};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::Term;

/// What a detected link points to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// A web address or a `mailto:` (opened with `xdg-open`).
    Url(String),
    /// A local file (opened in S-term's viewer, at `line` if it names one).
    File { path: PathBuf, line: Option<usize>, col: Option<usize> },
    /// A local folder (shown in the Explorer).
    Dir(PathBuf),
}

impl LinkTarget {
    /// What copying the link gives.
    pub fn address(&self) -> String {
        match self {
            Self::Url(u) => u.clone(),
            Self::File { path, .. } | Self::Dir(path) => path.to_string_lossy().into_owned(),
        }
    }

    fn at(path: PathBuf, line: Option<usize>, col: Option<usize>) -> Self {
        if path.is_dir() { Self::Dir(path) } else { Self::File { path, line, col } }
    }
}

/// A link span in the terminal grid, inclusive of `start` and `end`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkMatch {
    pub start: Point,
    pub end: Point,
    pub target: LinkTarget,
    /// Short label shown in the hover hint.
    pub display: String,
}

impl LinkMatch {
    pub fn contains(&self, point: Point) -> bool {
        self.start <= point && point <= self.end
    }
}

/// How many rows a program may have broken an address over (`hard_wrapped`).
const MAX_JOINED: i32 = 8;

/// A row of the screen with the ones it wraps into, as characters and where each is. Trailing blanks are left out.
#[derive(Default)]
struct Row {
    chars: Vec<char>,
    at: Vec<Point>,
    /// Text reaches the right edge, or nearly: a program that breaks its own lines may go on below.
    full: bool,
}

impl Row {
    fn first(&self) -> usize {
        self.chars.iter().position(|c| !c.is_whitespace()).unwrap_or(0)
    }

    fn last_word(&self) -> &[char] {
        let from = self.chars.iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
        &self.chars[from..]
    }

    /// The row is one word that could be the middle or the end of an address.
    fn goes_on(&self) -> bool {
        let word = &self.chars[self.first()..];
        let word = &word[..word.iter().position(|c| c.is_whitespace()).unwrap_or(word.len())];
        let s: String = word.iter().collect();
        !s.is_empty() && !s.contains("://") && word.iter().all(|&c| c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c)) && (word.len() > 24 || s.contains(['/', '=', '&', '%', '?', '-', '_', '.']) || s.contains(|c: char| c.is_ascii_digit()))
    }
}

/// Finds a clickable OSC 8 hyperlink, web address, or existing local file or folder under `point`.
pub fn link_at<T>(term: &Term<T>, point: Point, cwd: Option<&Path>) -> Option<LinkMatch> {
    let grid = term.grid();
    let history = grid.history_size() as i32;
    let screen = grid.screen_lines() as i32;
    let cols = grid.columns();
    if cols == 0 || point.line.0 < -history || point.line.0 >= screen || point.column.0 >= cols {
        return None;
    }

    // 1. Explicit OSC 8 hyperlink on the hovered cell. (Those round prompts and in pictures' cells are S-term's own marks.)
    let own = |uri: &str| uri.starts_with(crate::commands::TAG) || uri.starts_with(crate::graphics::TAG);
    if let Some(hl) = grid[point].hyperlink().filter(|h| !own(h.uri())) {
        let uri = hl.uri().to_string();
        if let Some((start, end)) = osc8_span(grid, history, screen, cols, point, &uri) {
            let (target, display) = parse_uri(&uri)?;
            return Some(LinkMatch { start, end, target, display });
        }
    }

    // 2. The full logical line (following WRAPLINE backwards and forwards), so that wrapped addresses and paths are
    //    whole.
    let wraps = |l: i32| grid[Line(l)][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
    let bounds = |l: i32| {
        let (mut top, mut bottom) = (l, l);
        while top > -history && wraps(top - 1) {
            top -= 1;
        }
        while bottom + 1 < screen && wraps(bottom) {
            bottom += 1;
        }
        (top, bottom)
    };
    let read = |(top, bottom): (i32, i32)| {
        let mut row = Row::default();
        for l in top..=bottom {
            for c in 0..cols {
                let cell = &grid[Line(l)][Column(c)];
                // (The second half of a wide character belongs to the first.)
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    row.chars.push(cell.c);
                    row.at.push(Point::new(Line(l), Column(c)));
                }
            }
        }
        let len = row.chars.iter().rposition(|c| !c.is_whitespace() && *c != '\0').map_or(0, |i| i + 1);
        row.chars.truncate(len);
        row.at.truncate(len);
        row.full = row.at.last().is_some_and(|p| p.column.0 + 4 >= cols);
        row
    };
    let (top, bottom) = bounds(point.line.0);
    let row = read((top, bottom));
    let index = |row: &Row| row.at.iter().rposition(|p| *p <= point).filter(|&i| !row.chars[i].is_whitespace() && row.at[i].line == point.line && point.column.0 - row.at[i].column.0 <= 1);
    let i = index(&row)?;
    // 3. An address that the program itself broke over several rows.
    if let Some(m) = hard_wrapped(&row, i, (top, bottom), (-history, screen), bounds, read).and_then(|joined| {
        let (a, b, target, display) = detect_in_line(&joined.chars, index(&joined)?, None)?;
        Some(LinkMatch { start: joined.at[a], end: joined.at[b], target, display })
    }) {
        return Some(m);
    }
    let (a, b, target, display) = detect_in_line(&row.chars, i, cwd)?;
    Some(LinkMatch { start: row.at[a], end: row.at[b], target, display })
}

/// `row` joined with the rows before and after that hold the rest of an address broken at the right edge, when character
/// `i` is in that part. Only from a row whose last word starts an address and that is full, through full rows of
/// one word.
fn hard_wrapped(row: &Row, i: usize, (top, bottom): (i32, i32), (first, end): (i32, i32), bounds: impl Fn(i32) -> (i32, i32), read: impl Fn((i32, i32)) -> Row) -> Option<Row> {
    let starts = |r: &Row| r.full && r.last_word().iter().collect::<String>().contains("://");
    let word_end = |r: &Row| r.first() + r.chars[r.first()..].iter().position(|c| c.is_whitespace()).unwrap_or(r.chars.len() - r.first());
    let one_word = |r: &Row| word_end(r) == r.chars.len();
    let mut rows = vec![];
    // Back to where it starts.
    if starts(row) && i >= row.chars.len() - row.last_word().len() {
        rows.push(Row { chars: row.chars.clone(), at: row.at.clone(), full: true });
    } else if row.goes_on() && i < word_end(row) {
        let mut above = vec![];
        let mut l = top - 1;
        loop {
            if l < first || above.len() as i32 >= MAX_JOINED {
                return None;
            }
            let b = bounds(l);
            let r = read(b);
            l = b.0 - 1;
            if starts(&r) {
                above.push(r);
                break;
            }
            if !(r.full && one_word(&r) && r.goes_on()) {
                return None;
            }
            above.push(r);
        }
        above.reverse();
        rows = above;
        rows.push(Row { chars: row.chars.clone(), at: row.at.clone(), full: row.full });
    } else {
        return None;
    }
    // On to where it ends.
    let mut l = bottom + 1;
    while l < end && (rows.len() as i32) < MAX_JOINED && rows.last().is_some_and(|r| r.full && (starts(r) || one_word(r))) {
        let b = bounds(l);
        let r = read(b);
        if r.chars.is_empty() || !r.goes_on() {
            break;
        }
        l = b.1 + 1;
        rows.push(r);
    }
    if rows.len() < 2 {
        return None;
    }
    let mut out = Row::default();
    for (k, r) in rows.into_iter().enumerate() {
        let from = if k == 0 { 0 } else { r.first() };
        out.chars.extend_from_slice(&r.chars[from..]);
        out.at.extend_from_slice(&r.at[from..]);
    }
    Some(out)
}

/// Contiguous span of cells on the same logical line carrying OSC 8 `uri`.
fn osc8_span(
    grid: &alacritty_terminal::grid::Grid<alacritty_terminal::term::cell::Cell>,
    history: i32,
    screen: i32,
    cols: usize,
    point: Point,
    uri: &str,
) -> Option<(Point, Point)> {
    let same = |l: i32, c: usize| grid[Line(l)][Column(c)].hyperlink().is_some_and(|h| h.uri() == uri);
    let mut start = point;
    loop {
        if start.column.0 > 0 {
            let prev = Column(start.column.0 - 1);
            if same(start.line.0, prev.0) {
                start.column = prev;
                continue;
            }
        } else if start.line.0 > -history
            && grid[Line(start.line.0 - 1)][Column(cols - 1)].flags.contains(Flags::WRAPLINE)
            && same(start.line.0 - 1, cols - 1)
        {
            start = Point::new(Line(start.line.0 - 1), Column(cols - 1));
            continue;
        }
        break;
    }
    let mut end = point;
    loop {
        if end.column.0 + 1 < cols {
            let next = Column(end.column.0 + 1);
            if same(end.line.0, next.0) {
                end.column = next;
                continue;
            }
        } else if end.line.0 + 1 < screen
            && grid[Line(end.line.0)][Column(cols - 1)].flags.contains(Flags::WRAPLINE)
            && same(end.line.0 + 1, 0)
        {
            end = Point::new(Line(end.line.0 + 1), Column(0));
            continue;
        }
        break;
    }
    Some((start, end))
}

fn parse_uri(uri: &str) -> Option<(LinkTarget, String)> {
    if uri.starts_with("file:") {
        // `#12` or `#L12`: some programs say the line that way.
        let (path, line) = match uri.rsplit_once('#') {
            Some((p, frag)) if frag.trim_start_matches('L').parse::<usize>().is_ok() => (p, frag.trim_start_matches('L').parse().ok()),
            _ => (uri, None),
        };
        let path = crate::files::from_uri(path).or_else(|| crate::files::from_uri(uri))?;
        if !path.exists() {
            return None;
        }
        let disp = crate::launchpad::tilde(&path);
        return Some((LinkTarget::at(path, line, None), disp));
    }
    is_web(uri).then(|| (LinkTarget::Url(uri.to_string()), shorten(uri, 64)))
}

/// The schemes a link may open: no others, since a program in a pane chooses the address.
pub fn is_web(uri: &str) -> bool {
    let scheme = uri.split(':').next().unwrap_or("").to_ascii_lowercase();
    matches!(scheme.as_str(), "http" | "https") && uri[scheme.len()..].starts_with("://") && uri.len() > scheme.len() + 3 || (scheme == "mailto" && uri.contains('@'))
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max.saturating_sub(1)).chain(['…']).collect()
    }
}

type Found = (usize, usize, LinkTarget, String);

/// Detects a web address or an existing local file or folder covering character `idx` of `chars`. Returns
/// `(start, end_inclusive, target, display)`.
pub fn detect_in_line(chars: &[char], idx: usize, cwd: Option<&Path>) -> Option<Found> {
    if idx >= chars.len() {
        return None;
    }
    let blank = chars[idx].is_whitespace();
    // The word around `idx`.
    let a = chars[..idx].iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
    let b = chars[idx..].iter().position(|c| c.is_whitespace()).map_or(chars.len(), |i| idx + i);
    if !blank {
        if let Some((ua, ub, target, display)) = url_in(&chars[a..b], idx - a) {
            return Some((a + ua, a + ub, target, display));
        }
    }
    // Python: `File "app/main.py", line 12, in run`.
    if let Some(f) = python_frame(chars, idx, cwd) {
        return Some(f);
    }
    // A quoted name, which may have spaces in it.
    if let Some(f) = quoted(chars, idx, cwd) {
        return Some(f);
    }
    // A name typed for the shell, its spaces escaped: `my\ file.txt`.
    let escaped = |i: usize| chars[i].is_whitespace() && i > 0 && chars[i - 1] == '\\';
    let ea = (0..idx).rev().find(|&i| chars[i].is_whitespace() && !escaped(i)).map_or(0, |i| i + 1);
    let eb = (idx..chars.len()).find(|&i| chars[i].is_whitespace() && !escaped(i)).unwrap_or(chars.len());
    if (ea, eb) != (a, b) && ea < eb && (!blank || escaped(idx)) {
        let mut name = String::new();
        let mut it = chars[ea..eb].iter();
        while let Some(&c) = it.next() {
            name.extend(if c == '\\' { it.next().copied() } else { Some(c) });
        }
        if let Some(path) = resolve(&name, cwd) {
            return Some((ea, eb - 1, LinkTarget::at(path, None, None), shorten(&name, 64)));
        }
    }
    if blank {
        return None;
    }
    let (pa, pb, target, display) = file_in(&chars[a..b], idx - a, cwd)?;
    Some((a + pa, a + pb, target, display))
}

/// An address in a word (`(https://example.com)`, `url="https://…"`, `www.x.org`, `localhost:3000/a`).
fn url_in(word: &[char], idx: usize) -> Option<Found> {
    let text: String = word.iter().collect();
    let lower = text.to_ascii_lowercase();
    // (Lowercasing ASCII keeps every byte where it was.)
    let mut starts: Vec<(usize, &str)> = vec![];
    for (scheme, add) in [("https://", ""), ("http://", ""), ("file://", ""), ("mailto:", ""), ("www.", "https://"), ("localhost:", "http://"), ("127.0.0.1:", "http://"), ("0.0.0.0:", "http://"), ("[::1]:", "http://")] {
        for (at, _) in lower.match_indices(scheme) {
            // One without a scheme only starts a word, and a port is a number.
            let before = text[..at].chars().next_back();
            let port = !add.is_empty() && scheme.ends_with(':');
            let fits = add.is_empty() || (before.is_none_or(|c| "([{<\"'`=,".contains(c)) && (!port || text[at + scheme.len()..].starts_with(|c: char| c.is_ascii_digit())));
            if fits {
                starts.push((text[..at].chars().count(), add));
            }
        }
    }
    starts.sort_by_key(|s| s.0);
    for (k, &(start, add)) in starts.iter().enumerate() {
        // It ends at a quote or an angle bracket, which can't be in one unencoded, or where the next one starts.
        let mut end = word.iter().skip(start).position(|c| matches!(c, '"' | '\'' | '`' | '<' | '>')).map_or(word.len(), |i| start + i);
        if let Some(&(next, _)) = starts.get(k + 1).filter(|n| n.0 < end && n.1.is_empty() && n.0 > start && matches!(word[n.0 - 1], ',' | ';' | '|')) {
            end = next - 1;
        }
        // Not the punctuation of the sentence around it, nor a bracket it doesn't open.
        while end > start {
            let part = &word[start..end];
            let n = |c: char| part.iter().filter(|&&x| x == c).count();
            let drop = match part[part.len() - 1] {
                '.' | ',' | ';' | ':' | '!' | '?' | '*' | '…' => true,
                ')' => n(')') > n('('),
                ']' => n(']') > n('['),
                '}' => n('}') > n('{'),
                _ => false,
            };
            if !drop {
                break;
            }
            end -= 1;
        }
        if !(start..end).contains(&idx) {
            continue;
        }
        let shown: String = word[start..end].iter().collect();
        // A server that listens on every address is reached at this computer's own.
        let url = format!("{add}{}", if add == "http://" { shown.replacen("0.0.0.0:", "localhost:", 1) } else { shown });
        if let Some((target, display)) = parse_uri(&url) {
            return Some((start, end - 1, target, display));
        }
    }
    None
}

fn python_frame(chars: &[char], idx: usize, cwd: Option<&Path>) -> Option<Found> {
    let find = |from: usize, what: &str| {
        let w: Vec<char> = what.chars().collect();
        (from..chars.len().saturating_sub(w.len() - 1)).find(|&i| chars[i..i + w.len()] == w[..])
    };
    let mut from = 0;
    while let Some(start) = find(from, "File \"") {
        let name = start + 6;
        let close = find(name, "\"")?;
        from = close + 1;
        let Some(digits) = find(close, "\", line ").filter(|&i| i == close).map(|i| i + 8) else { continue };
        let end = digits + chars[digits..].iter().take_while(|c| c.is_ascii_digit()).count();
        if end > digits && (start..end).contains(&idx) {
            let raw: String = chars[name..close].iter().collect();
            let line: String = chars[digits..end].iter().collect();
            let path = resolve(&raw, cwd)?;
            return Some((name, end - 1, LinkTarget::at(path, line.parse().ok(), None), shorten(&format!("{raw}:{line}"), 64)));
        }
    }
    None
}

fn quoted(chars: &[char], idx: usize, cwd: Option<&Path>) -> Option<Found> {
    for q in ['"', '\'', '`', '“'] {
        let close = if q == '“' { '”' } else { q };
        // Quotes pair up from the start of the line, but an apostrophe may break the pairs: any quote before `idx`
        // counts as the opening one, the nearest first.
        let Some(b) = (idx..chars.len()).find(|&i| chars[i] == close && i > 0) else { continue };
        for a in (0..b).rev().filter(|&i| chars[i] == q && i <= idx).take(3) {
            let name: String = chars[a + 1..b].iter().collect();
            // (Without a space, the word itself says it, with the line after it.)
            if name.contains(char::is_whitespace) && a < b {
                if let Some(path) = resolve(name.trim(), cwd) {
                    let (from, to) = if idx == a || idx == b { (a, b) } else { (a + 1, b - 1) };
                    return Some((from, to, LinkTarget::at(path, None, None), shorten(&name, 64)));
                }
            }
        }
    }
    None
}

/// A file or a folder in a word, with the punctuation around it, the line after it or a `key=` before it.
fn file_in(word: &[char], idx: usize, cwd: Option<&Path>) -> Option<Found> {
    let (mut start, mut end) = (0, word.len());
    if let Some(f) = located(word, start, end, idx, cwd) {
        return Some(f);
    }
    while start < end && matches!(word[start], '"' | '\'' | '`' | '(' | '[' | '{' | '<' | '*' | '“' | '‘') {
        start += 1;
    }
    while end > start && matches!(word[end - 1], '"' | '\'' | '`' | ']' | '}' | '>' | ',' | ';' | '*' | ':' | '”' | '’' | '…' | '!' | '?' | '@' | '|') {
        end -= 1;
    }
    let dots = |end: usize| end > start + 1 && word[end - 1] == '.' && !matches!(word[end - 2], '.' | '/');
    while dots(end) {
        end -= 1;
    }
    if let Some(f) = located(word, start, end, idx, cwd) {
        return Some(f);
    }
    if end > start && word[end - 1] == ')' {
        end -= 1;
        while end > start && matches!(word[end - 1], '"' | '\'' | '`' | ',' | ':') {
            end -= 1;
        }
        if let Some(f) = located(word, start, end, idx, cwd) {
            return Some(f);
        }
    }
    // `--config=a.toml`, `path:src/a.rs`, `fn(src/a.rs`.
    (start..end).filter(|&i| i < idx && matches!(word[i], '=' | ':' | '(' | '[' | ',' | '"' | '\'' | '`' | '|' | '@')).find_map(|i| {
        let cut = word[i + 1..end].iter().position(|c| matches!(c, '"' | '\'' | '`' | ',' | '|')).map_or(end, |j| i + 1 + j);
        located(word, i + 1, cut, idx, cwd)
    })
}

/// `word[start..end]` as a path, or as a path with a line after it: `:12`, `:12:5`, `:12-20`, `(12,5)`, `#L12`.
fn located(word: &[char], start: usize, end: usize, idx: usize, cwd: Option<&Path>) -> Option<Found> {
    if start >= end || !(start..end).contains(&idx) {
        return None;
    }
    let text = |a: usize, b: usize| word[a..b].iter().collect::<String>();
    let whole = text(start, end);
    if let Some(path) = resolve(&whole, cwd) {
        return Some((start, end - 1, LinkTarget::at(path, None, None), shorten(&whole, 64)));
    }
    let number = |from: usize| {
        let to = from + word[from..end].iter().take_while(|c| c.is_ascii_digit()).count();
        (to > from && to - from < 8).then(|| text(from, to).parse::<usize>().ok()).flatten().filter(|&n| n > 0).map(|n| (n, to))
    };
    for i in start + 1..end {
        let (mut to, line, mut col) = match word[i] {
            ':' => match number(i + 1) {
                Some((l, to)) => (to, Some(l), None),
                // `src/a.rs:text`, as grep writes it.
                None => (i, None, None),
            },
            '(' => match number(i + 1) {
                Some((l, to)) => (to, Some(l), None),
                None => continue,
            },
            '#' => match number(i + if word.get(i + 1) == Some(&'L') { 2 } else { 1 }) {
                Some((l, to)) => (to, Some(l), None),
                None => continue,
            },
            _ => continue,
        };
        if line.is_some() && to < end && matches!((word[i], word[to]), (':', ':') | ('(', ',' | ':')) {
            if let Some((c, t)) = number(to + 1) {
                (col, to) = (Some(c), t);
            }
        } else if line.is_some() && to < end && word[to] == '-' {
            // (A range opens at its start.)
            let from = to + 1 + usize::from(word.get(to + 1) == Some(&'L'));
            if let Some((_, t)) = (from < end).then(|| number(from)).flatten() {
                to = t;
            }
        }
        if word[i] == '(' && to < end && word[to] == ')' {
            to += 1;
        }
        if idx >= to {
            continue;
        }
        let raw = text(start, i);
        let Some(path) = resolve(&raw, cwd) else { continue };
        let display = match (line, col) {
            (Some(l), Some(c)) => format!("{raw}:{l}:{c}"),
            (Some(l), None) => format!("{raw}:{l}"),
            _ => raw,
        };
        return Some((start, to - 1, LinkTarget::at(path, line, col), shorten(&display, 64)));
    }
    None
}

/// The file or folder `raw` names, if it exists: from the home folder (`~/`), the root, `cwd`, or a folder above `cwd` up
/// to the root of its repository (compilers and git name files from there). Git's `a/` and `b/` are left out
/// when nothing is there with them.
fn resolve(raw: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    if raw.is_empty() || raw.len() > 4096 || raw.contains("://") || raw.contains(['\0', '\n']) {
        return None;
    }
    let there = |p: PathBuf| p.symlink_metadata().is_ok().then_some(p);
    if raw == "~" || raw.starts_with("~/") {
        return there(PathBuf::from(std::env::var_os("HOME")?).join(raw[1..].trim_start_matches('/')));
    }
    // (A lone `/`, `.` or `..` is punctuation more often than a folder.)
    if !raw.contains(|c: char| c.is_alphanumeric() || c == '_') {
        return None;
    }
    if raw.starts_with('/') {
        return there(PathBuf::from(raw));
    }
    let cwd = cwd?;
    if let Some(p) = there(cwd.join(raw)) {
        return Some(p);
    }
    // A plain word is a name only right here: further up, "src" or "test" in a sentence would match too.
    if !raw.contains(['/', '.']) || raw.starts_with("..") {
        return None;
    }
    let stripped = raw.strip_prefix("a/").or_else(|| raw.strip_prefix("b/"));
    if let Some(p) = stripped.and_then(|s| there(cwd.join(s))) {
        return Some(p);
    }
    if !cwd.ancestors().any(|d| d.join(".git").exists()) {
        return None;
    }
    for d in cwd.ancestors() {
        if let Some(p) = there(d.join(raw)).or_else(|| there(d.join(stripped?))) {
            return Some(p);
        }
        if d.join(".git").exists() {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(line: &str, col: usize, cwd: Option<&Path>) -> Option<(usize, usize, LinkTarget, String)> {
        let cs: Vec<char> = line.chars().collect();
        detect_in_line(&cs, col, cwd)
    }

    #[test]
    fn url_detection_and_punctuation_trimming() {
        let line = "See (https://en.wikipedia.org/wiki/Rust_(programming_language)).";
        let (a, b, target, _) = detect(line, 12, None).unwrap();
        assert_eq!(target, LinkTarget::Url("https://en.wikipedia.org/wiki/Rust_(programming_language)".into()));
        let matched: String = line.chars().skip(a).take(b - a + 1).collect();
        assert_eq!(matched, "https://en.wikipedia.org/wiki/Rust_(programming_language)");

        let line2 = "Visit https://example.com/a, then stop.";
        let (_, _, target2, _) = detect(line2, 10, None).unwrap();
        assert_eq!(target2, LinkTarget::Url("https://example.com/a".into()));

        // Clicking outside the URL shouldn't match it.
        assert!(detect(line2, 2, None).is_none());
    }

    #[test]
    fn file_path_with_line_and_col_and_git_prefix() {
        let dir = std::env::temp_dir().join(format!("s-term-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let file = dir.join("src/app.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();

        let line = "  --> src/app.rs:42:10, unexpected";
        let (a, b, target, disp) = detect(line, 10, Some(&dir)).unwrap();
        assert_eq!(target, LinkTarget::File { path: file.clone(), line: Some(42), col: Some(10) });
        assert_eq!(disp, "src/app.rs:42:10");
        let matched: String = line.chars().skip(a).take(b - a + 1).collect();
        assert_eq!(matched, "src/app.rs:42:10");

        let diff_line = "+++ b/src/app.rs";
        let (_, _, target2, _) = detect(diff_line, 8, Some(&dir)).unwrap();
        assert_eq!(target2, LinkTarget::File { path: file.clone(), line: None, col: None });

        let uri_line = format!("file://{}", file.display());
        let (_, _, target3, _) = detect(&uri_line, 4, None).unwrap();
        assert_eq!(target3, LinkTarget::File { path: file.clone(), line: None, col: None });

        // Non-existent file returns None.
        assert!(detect("src/does_not_exist.rs:10", 5, Some(&dir)).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The part of `line` that is a link at the character where `at` starts, and where it goes.
    fn hit(line: &str, at: &str, cwd: &Path) -> Option<(String, LinkTarget)> {
        let col = line[..line.find(at).unwrap()].chars().count();
        let (a, b, target, _) = detect(line, col, Some(cwd))?;
        Some((line.chars().skip(a).take(b - a + 1).collect(), target))
    }

    fn project(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("s-term-links-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/app")).unwrap();
        std::fs::create_dir_all(d.join("My Documents")).unwrap();
        for f in ["src/app.rs", "src/app/a.py", "Makefile", "my file.txt", "it's.md"] {
            std::fs::write(d.join(f), "x\n").unwrap();
        }
        d
    }

    #[test]
    fn lines_the_way_tools_write_them() {
        let d = project("lines");
        let rs = |line, col| LinkTarget::File { path: d.join("src/app.rs"), line, col };
        for (text, part, want) in [
            ("src/app.rs:42:10", "src/app.rs:42:10", rs(Some(42), Some(10))),
            ("src/app.rs:42", "src/app.rs:42", rs(Some(42), None)),
            ("src/app.rs", "src/app.rs", rs(None, None)),
            ("src/app.rs:0", "src/app.rs", rs(None, None)),
            ("src/app.rs:12:let x = 1;", "src/app.rs:12", rs(Some(12), None)),
            ("src/app.rs:let x", "src/app.rs", rs(None, None)),
            ("src/app.rs(12,5): error TS1005", "src/app.rs(12,5)", rs(Some(12), Some(5))),
            ("see src/app.rs:12-20.", "src/app.rs:12-20", rs(Some(12), None)),
            ("(src/app.rs#L42-L50)", "src/app.rs#L42-L50", rs(Some(42), None)),
            ("--config=src/app.rs,", "src/app.rs", rs(None, None)),
            ("`src/app.rs`:", "src/app.rs", rs(None, None)),
            ("at run (src/app.rs:7:3)", "src/app.rs:7:3", rs(Some(7), Some(3))),
        ] {
            assert_eq!(hit(text, "src", &d), Some((part.to_string(), want)), "{text}");
        }
        // Past the line number, the text is grep's, not the link's.
        assert!(hit("src/app.rs:12:let x = 1;", "let", &d).is_none());
        let py = r#"  File "src/app/a.py", line 12, in run"#;
        assert_eq!(hit(py, "line", &d), Some((r#"src/app/a.py", line 12"#.into(), LinkTarget::File { path: d.join("src/app/a.py"), line: Some(12), col: None })));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn folders_bare_names_and_spaces() {
        let d = project("names");
        assert_eq!(hit("drwxr-xr-x 2 me me 40 src", "src", &d), Some(("src".into(), LinkTarget::Dir(d.join("src")))));
        assert_eq!(hit("Makefile  src/", "src", &d), Some(("src/".into(), LinkTarget::Dir(d.join("src/")))));
        assert!(matches!(hit("Makefile  src", "Make", &d), Some((_, LinkTarget::File { .. }))));
        assert_eq!(hit("'My Documents'  src", "Doc", &d), Some(("My Documents".into(), LinkTarget::Dir(d.join("My Documents")))));
        assert_eq!(hit("open \"my file.txt\" now", "file", &d).unwrap().0, "my file.txt");
        assert_eq!(hit("cat my\\ file.txt x", "file", &d), Some(("my\\ file.txt".into(), LinkTarget::File { path: d.join("my file.txt"), line: None, col: None })));
        assert!(hit("it's.md", "it", &d).is_some());
        // Words that are no file here, and punctuation.
        for text in ["nothing here", "no/such/file.rs:3", "and / or", ". .."] {
            assert!((0..text.chars().count()).all(|c| detect(text, c, Some(&d)).is_none()), "{text}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn names_from_the_repository_root() {
        let d = project("root");
        // Outside a repository only the folder itself counts.
        assert!(hit("src/app.rs:3", "src", &d.join("src/app")).is_none());
        std::fs::create_dir(d.join(".git")).unwrap();
        assert!(hit("src/app.rs:3", "src", &d.join("src/app")).is_some());
        assert!(hit("+++ b/src/app.rs", "src", &d.join("src/app")).is_some());
        // A plain word doesn't.
        assert!(hit("Makefile", "Make", &d.join("src/app")).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn addresses_without_a_scheme_and_unsafe_ones() {
        let url = |line: &str, at: &str| match detect(line, line.find(at).unwrap(), None) {
            Some((_, _, LinkTarget::Url(u), _)) => Some(u),
            _ => None,
        };
        assert_eq!(url("Listening on localhost:3000/app.", "local").as_deref(), Some("http://localhost:3000/app"));
        assert_eq!(url("http://0.0.0.0:8000", "0.0").as_deref(), Some("http://0.0.0.0:8000"));
        assert_eq!(url("on 0.0.0.0:8000", "0.0").as_deref(), Some("http://localhost:8000"));
        assert_eq!(url("see www.rust-lang.org,", "rust").as_deref(), Some("https://www.rust-lang.org"));
        assert_eq!(url("mailto:a@b.org", "a@").as_deref(), Some("mailto:a@b.org"));
        assert_eq!(url("[x](https://a.b/c)|https://d.e", "a.b").as_deref(), Some("https://a.b/c"));
        for no in ["javascript:alert(1)", "ssh://host/x", "localhost:port", "awww.no", "https://"] {
            assert_eq!(url(no, &no[..1]), None, "{no}");
        }
        assert!(parse_uri("vnc://x").is_none() && parse_uri("file://elsewhere.example/etc/passwd").is_none());
        assert_eq!(parse_uri("file:///etc"), Some((LinkTarget::Dir("/etc".into()), "/etc".into())));
    }

    #[test]
    fn osc8_and_wrapped_url_in_term() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::term::Config;
        use alacritty_terminal::vte::ansi::Processor;

        struct Dims(usize, usize);
        impl Dimensions for Dims {
            fn total_lines(&self) -> usize { self.1 }
            fn screen_lines(&self) -> usize { self.1 }
            fn columns(&self) -> usize { self.0 }
        }
        let mut term = Term::new(Config::default(), &Dims(20, 6), VoidListener);
        let mut proc: Processor = Processor::new();
        // Line 0: OSC 8 link; Lines 1-2: wrapped URL.
        let s = "hi \x1b]8;;https://rust-lang.org\x1b\\Rust\x1b]8;;\x1b\\\r\nsee https://example.com/long/path\r\n";
        for &b in s.as_bytes() {
            proc.advance(&mut term, b);
        }
        let m = link_at(&term, Point::new(Line(0), Column(4)), None).unwrap();
        assert_eq!(m.target, LinkTarget::Url("https://rust-lang.org".into()));
        assert_eq!(m.start, Point::new(Line(0), Column(3)));
        assert_eq!(m.end, Point::new(Line(0), Column(6)));

        // Wrapped URL spans line 1 col 4 .. line 2 col 12.
        let w = link_at(&term, Point::new(Line(2), Column(3)), None).unwrap();
        assert_eq!(w.target, LinkTarget::Url("https://example.com/long/path".into()));
        assert_eq!(w.start, Point::new(Line(1), Column(4)));
        assert_eq!(w.end, Point::new(Line(2), Column(12)));
    }

    /// An address that a program broke at the edge itself is whole from any of its rows; a full row that is followed by
    /// something else isn't joined with it.
    #[test]
    fn an_address_broken_by_the_program() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::term::Config;
        use alacritty_terminal::vte::ansi::Processor;

        struct Dims(usize, usize);
        impl Dimensions for Dims {
            fn total_lines(&self) -> usize { self.1 }
            fn screen_lines(&self) -> usize { self.1 }
            fn columns(&self) -> usize { self.0 }
        }
        let at = |text: &str, line: i32, col: usize| {
            let mut term = Term::new(Config::default(), &Dims(30, 8), VoidListener);
            let mut proc: Processor = Processor::new();
            text.bytes().for_each(|b| proc.advance(&mut term, b));
            link_at(&term, Point::new(Line(line), Column(col)), None).map(|m| (m.target.address(), m.start, m.end))
        };
        let text = "  see https://example.com/one\r\n  /two/three-four-five-six-78\r\n  9/end?x=1 and more\r\n";
        let want = Some(("https://example.com/one/two/three-four-five-six-789/end?x=1".to_string(), Point::new(Line(0), Column(6)), Point::new(Line(2), Column(10))));
        assert_eq!(at(text, 0, 10), want);
        assert_eq!(at(text, 1, 10), want);
        assert_eq!(at(text, 2, 4), want);
        assert_eq!(at(text, 2, 17), None);
        let plain = "  see https://example.com/one\r\n  then go on\r\n";
        assert_eq!(at(plain, 0, 10).map(|m| m.0).as_deref(), Some("https://example.com/one"));
        let short = "https://a.b/c\r\n/d/e\r\n";
        assert_eq!(at(short, 0, 3).map(|m| m.0).as_deref(), Some("https://a.b/c"));
    }
}
