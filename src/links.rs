//! Clickable URLs, OSC 8 hyperlinks, and local file paths (`path:line:col`) in terminal panes.

use std::path::{Path, PathBuf};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::Term;

/// What a detected link points to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// A web or external URI (opened with `xdg-open`).
    Url(String),
    /// A local file on disk (opened in S-term's built-in viewer, optionally scrolled to `line`).
    File { path: PathBuf, line: Option<usize>, col: Option<usize> },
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

/// Finds a clickable OSC 8 hyperlink, URL, or existing local file path under `point`.
pub fn link_at<T>(term: &Term<T>, point: Point, cwd: Option<&Path>) -> Option<LinkMatch> {
    let grid = term.grid();
    let history = grid.history_size() as i32;
    let screen = grid.screen_lines() as i32;
    let cols = grid.columns();
    if cols == 0 || point.line.0 < -history || point.line.0 >= screen || point.column.0 >= cols {
        return None;
    }

    // 1. Explicit OSC 8 hyperlink on the hovered cell.
    if let Some(hl) = grid[point].hyperlink() {
        let uri = hl.uri().to_string();
        if let Some((start, end)) = osc8_span(grid, history, screen, cols, point, &uri) {
            let (target, display) = parse_uri(&uri)?;
            return Some(LinkMatch { start, end, target, display });
        }
    }

    // 2. Extract the full logical line (following WRAPLINE backwards and forwards) so wrapped URLs
    //    and file paths work seamlessly.
    let mut top = point.line.0;
    while top > -history && grid[Line(top - 1)][Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
        top -= 1;
    }
    let mut bottom = point.line.0;
    while bottom + 1 < screen && grid[Line(bottom)][Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
        bottom += 1;
    }

    let mut chars: Vec<char> = Vec::new();
    let mut pts: Vec<Point> = Vec::new();
    let mut hovered_idx = None;
    for l in top..=bottom {
        let row = &grid[Line(l)];
        for c in 0..cols {
            let cell = &row[Column(c)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                if l == point.line.0 && c == point.column.0 && !chars.is_empty() {
                    hovered_idx = Some(chars.len() - 1);
                }
                continue;
            }
            if l == point.line.0 && c == point.column.0 {
                hovered_idx = Some(chars.len());
            }
            chars.push(cell.c);
            pts.push(Point::new(Line(l), Column(c)));
        }
    }
    let idx = hovered_idx?;
    let (a, b, target, display) = detect_in_line(&chars, idx, cwd)?;
    Some(LinkMatch { start: pts[a], end: pts[b], target, display })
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
    if let Some(path) = file_uri_to_path(uri) {
        if path.is_file() {
            let disp = crate::launchpad::tilde(&path);
            return Some((LinkTarget::File { path, line: None, col: None }, disp));
        }
    }
    if uri.starts_with("http://") || uri.starts_with("https://") || uri.starts_with("mailto:") {
        return Some((LinkTarget::Url(uri.to_string()), shorten(uri, 64)));
    }
    None
}

fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = if let Some(r) = rest.strip_prefix("localhost/") {
        format!("/{r}")
    } else if rest.starts_with('/') {
        rest.to_string()
    } else {
        // file://hostname/path
        let (_, p) = rest.split_once('/')?;
        format!("/{p}")
    };
    Some(PathBuf::from(percent_decode(&path)))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max.saturating_sub(1)).chain(['…']).collect()
    }
}

/// Detects a URL or an existing local file path (`path`, `path:line`, `path:line:col`) covering
/// character index `idx` in `chars`. Returns `(start_idx, end_idx_inclusive, target, display)`.
pub fn detect_in_line(chars: &[char], idx: usize, cwd: Option<&Path>) -> Option<(usize, usize, LinkTarget, String)> {
    if idx >= chars.len() || chars[idx].is_whitespace() {
        return None;
    }
    // Extract the whitespace-delimited token containing `idx`.
    let mut a = idx;
    while a > 0 && !chars[a - 1].is_whitespace() {
        a -= 1;
    }
    let mut b = idx;
    while b + 1 < chars.len() && !chars[b + 1].is_whitespace() {
        b += 1;
    }
    let token: String = chars[a..=b].iter().collect();

    // 1. URLs anywhere inside the token (handles e.g. `(https://example.com)` or `url="https://..."`).
    if let Some((ua, ub, target, display)) = detect_url_in_token(&token, idx - a) {
        return Some((a + ua, a + ub, target, display));
    }

    // 2. Local file path (with optional `:line` or `:line:col`).
    if let Some((pa, pb, target, display)) = detect_file_in_token(&token, idx - a, cwd) {
        return Some((a + pa, a + pb, target, display));
    }
    None
}

fn detect_url_in_token(token: &str, rel_idx: usize) -> Option<(usize, usize, LinkTarget, String)> {
    let cs: Vec<char> = token.chars().collect();
    let mut search_from = 0usize;
    while search_from < token.len() {
        let slice = &token[search_from..];
        let found = ["https://", "http://", "file://"]
            .iter()
            .filter_map(|scheme| slice.find(scheme).map(|off| search_from + off))
            .min()?;
        let start_char = token[..found].chars().count();
        // End of URL within the token: stop at quotes or angle brackets that cannot appear unencoded.
        let mut end_char = cs.len();
        for (i, &c) in cs.iter().enumerate().skip(start_char) {
            if matches!(c, '"' | '\'' | '`' | '<' | '>') {
                end_char = i;
                break;
            }
        }
        // Trim trailing sentence punctuation and unmatched closing delimiters.
        while end_char > start_char {
            let last = cs[end_char - 1];
            if matches!(last, '.' | ',' | ';' | ':' | '!' | '?') {
                end_char -= 1;
                continue;
            }
            let unmatched = match last {
                ')' => count(&cs[start_char..end_char], ')') > count(&cs[start_char..end_char], '('),
                ']' => count(&cs[start_char..end_char], ']') > count(&cs[start_char..end_char], '['),
                '}' => count(&cs[start_char..end_char], '}') > count(&cs[start_char..end_char], '{'),
                _ => false,
            };
            if unmatched {
                end_char -= 1;
                continue;
            }
            break;
        }
        if end_char > start_char && rel_idx >= start_char && rel_idx < end_char {
            let url: String = cs[start_char..end_char].iter().collect();
            // Must have something after the scheme.
            if let Some((_, rest)) = url.split_once("://") {
                if !rest.is_empty() {
                    if url.starts_with("file://") {
                        if let Some(path) = file_uri_to_path(&url) {
                            if path.is_file() {
                                let disp = crate::launchpad::tilde(&path);
                                return Some((start_char, end_char - 1, LinkTarget::File { path, line: None, col: None }, disp));
                            }
                        }
                    } else {
                        let disp = shorten(&url, 64);
                        return Some((start_char, end_char - 1, LinkTarget::Url(url), disp));
                    }
                }
            }
        }
        search_from = found + 4;
    }
    None
}

fn count(slice: &[char], target: char) -> usize {
    slice.iter().filter(|&&c| c == target).count()
}

fn detect_file_in_token(token: &str, rel_idx: usize, cwd: Option<&Path>) -> Option<(usize, usize, LinkTarget, String)> {
    let cs: Vec<char> = token.chars().collect();
    let mut start = 0;
    let mut end = cs.len();
    // Strip common wrappers from both ends (quotes, brackets, markdown backticks, list punctuation).
    while start < end && matches!(cs[start], '"' | '\'' | '`' | '(' | '[' | '{' | '<' | '*') {
        start += 1;
    }
    while end > start && matches!(cs[end - 1], '"' | '\'' | '`' | ')' | ']' | '}' | '>' | ',' | ';' | '*' | ':') {
        end -= 1;
    }
    // Strip a trailing period only if it isn't part of `.` or `..` (e.g. `see src/main.rs.`).
    while end > start && cs[end - 1] == '.' && (end - start > 1 && cs[end - 2] != '.' && cs[end - 2] != '/') {
        end -= 1;
    }
    if start >= end || rel_idx < start || rel_idx >= end {
        return None;
    }
    let clean: String = cs[start..end].iter().collect();
    // Handle `key=path` or `file:path` prefixes if the full string doesn't exist? Keep it simple:
    // parse optional `:line` and `:line:col` suffixes.
    let (raw_path, line, col) = split_line_col(&clean);
    if raw_path.is_empty() || raw_path.contains("://") {
        return None;
    }
    // Avoid stat-ing plain words like "error" or "main" unless they look path-like (`/` or `.` or `~`).
    if !raw_path.contains('/') && !raw_path.contains('.') && !raw_path.starts_with('~') {
        return None;
    }

    let resolved = resolve_existing_file(raw_path, cwd)?;
    let display = match (line, col) {
        (Some(l), Some(c)) => format!("{raw_path}:{l}:{c}"),
        (Some(l), None) => format!("{raw_path}:{l}"),
        _ => raw_path.to_string(),
    };
    Some((start, end - 1, LinkTarget::File { path: resolved, line, col }, shorten(&display, 64)))
}

/// Splits `path:line:col` or `path:line` into `(path, line, col)`. Only strips numeric suffixes
/// (>= 1) so Windows-style or colon-containing names aren't mangled.
fn split_line_col(s: &str) -> (&str, Option<usize>, Option<usize>) {
    let Some((a, last)) = s.rsplit_once(':') else { return (s, None, None) };
    let Ok(n1) = last.parse::<usize>() else { return (s, None, None) };
    if n1 == 0 || a.is_empty() {
        return (s, None, None);
    }
    if let Some((b, mid)) = a.rsplit_once(':') {
        if !b.is_empty() {
            if let Ok(n0) = mid.parse::<usize>() {
                if n0 > 0 {
                    return (b, Some(n0), Some(n1));
                }
            }
        }
    }
    (a, Some(n1), None)
}

/// Resolves `raw` against `$HOME` / `cwd` and returns the canonical path if it exists and is a file.
/// Also handles git diff prefixes (`a/src/app.rs`, `b/src/app.rs`) when the literal path doesn't exist.
fn resolve_existing_file(raw: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let try_path = |p: &str| -> Option<PathBuf> {
        let pb = if let Some(rest) = p.strip_prefix("~/") {
            PathBuf::from(std::env::var_os("HOME")?).join(rest)
        } else {
            let pb = PathBuf::from(p);
            if pb.is_absolute() {
                pb
            } else {
                cwd?.join(pb)
            }
        };
        pb.is_file().then_some(pb)
    };
    if let Some(p) = try_path(raw) {
        return Some(p);
    }
    if let Some(stripped) = raw.strip_prefix("a/").or_else(|| raw.strip_prefix("b/")) {
        if let Some(p) = try_path(stripped) {
            return Some(p);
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

    #[test]
    fn split_line_col_cases() {
        assert_eq!(split_line_col("src/app.rs:42:10"), ("src/app.rs", Some(42), Some(10)));
        assert_eq!(split_line_col("src/app.rs:42"), ("src/app.rs", Some(42), None));
        assert_eq!(split_line_col("src/app.rs"), ("src/app.rs", None, None));
        assert_eq!(split_line_col("src/app.rs:0"), ("src/app.rs:0", None, None));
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
}
