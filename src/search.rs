//! Scrollback search: finds text matches across a terminal grid (including wrapped lines)
//! and maps them to grid `Point`s for highlighting and scrolling.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::Term;

/// One match in the terminal grid, inclusive of `start` and `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: Point,
    pub end: Point,
}

impl Match {
    /// Whether `point` falls within this match (works across wrapped lines).
    pub fn contains(&self, point: Point) -> bool {
        self.start <= point && point <= self.end
    }
}

/// Finds all non-overlapping matches of `query` in `term` (scrollback + visible screen),
/// ordered from oldest (top of scrollback) to newest (bottom of screen).
pub fn find_in_term<T>(term: &Term<T>, query: &str, case_sensitive: bool) -> Vec<Match> {
    if query.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = if case_sensitive { query.chars().collect() } else { query.to_lowercase().chars().collect() };
    if needle.is_empty() {
        return Vec::new();
    }

    let grid = term.grid();
    let history = grid.history_size() as i32;
    let screen = grid.screen_lines() as i32;
    let cols = grid.columns();
    if cols == 0 {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut chars: Vec<char> = Vec::new();
    let mut pts: Vec<Point> = Vec::new();

    for l in -history..screen {
        let row = &grid[Line(l)];
        let wrapped = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        // Trim trailing empty cells on non-wrapped rows so we don't scan thousands of trailing spaces.
        let last_col = if wrapped {
            cols
        } else {
            let mut end = cols;
            while end > 0 {
                let cell = &row[Column(end - 1)];
                if cell.c != ' ' || cell.zerowidth().is_some() {
                    break;
                }
                end -= 1;
            }
            end
        };

        for c in 0..last_col {
            let cell = &row[Column(c)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let pt = Point::new(Line(l), Column(c));
            if case_sensitive {
                chars.push(cell.c);
                pts.push(pt);
            } else {
                for lc in cell.c.to_lowercase() {
                    chars.push(lc);
                    pts.push(pt);
                }
            }
            if let Some(zw) = cell.zerowidth() {
                for &z in zw {
                    if case_sensitive {
                        chars.push(z);
                        pts.push(pt);
                    } else {
                        for lc in z.to_lowercase() {
                            chars.push(lc);
                            pts.push(pt);
                        }
                    }
                }
            }
        }

        if !wrapped {
            find_in_line(&chars, &pts, &needle, &mut out);
            chars.clear();
            pts.clear();
        }
    }
    if !chars.is_empty() {
        find_in_line(&chars, &pts, &needle, &mut out);
    }
    out
}

fn find_in_line(chars: &[char], pts: &[Point], needle: &[char], out: &mut Vec<Match>) {
    let n = needle.len();
    if n == 0 || chars.len() < n {
        return;
    }
    let first = needle[0];
    let mut i = 0;
    while i + n <= chars.len() {
        if chars[i] == first && chars[i..i + n] == *needle {
            out.push(Match { start: pts[i], end: pts[i + n - 1] });
            i += n;
        } else {
            i += 1;
        }
    }
}

/// Picks the initial match closest to what the user is currently looking at: prefers the newest
/// match visible in `top_line..=bottom_line`, else the newest match above `bottom_line`, else the
/// oldest match below.
pub fn nearest_match(matches: &[Match], top_line: i32, bottom_line: i32) -> usize {
    if matches.is_empty() {
        return 0;
    }
    if let Some(i) = matches.iter().rposition(|m| m.start.line.0 >= top_line && m.start.line.0 <= bottom_line) {
        return i;
    }
    if let Some(i) = matches.iter().rposition(|m| m.start.line.0 <= bottom_line) {
        return i;
    }
    0
}

/// Display offset (lines scrolled back from the bottom) that centers `target` in a viewport of
/// `screen` rows, clamped to `0..=history`.
pub fn scroll_offset_for(target: Line, history: usize, screen: usize) -> usize {
    let half = (screen / 2) as i32;
    // Screen row of `target` is `target.0 + offset`. We want `target.0 + offset == half`.
    let want = half - target.0;
    want.clamp(0, history as i32) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    struct Dims(usize, usize);
    impl Dimensions for Dims {
        fn total_lines(&self) -> usize { self.1 }
        fn screen_lines(&self) -> usize { self.1 }
        fn columns(&self) -> usize { self.0 }
    }

    fn feed(cols: usize, rows: usize, text: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config { scrolling_history: 100, ..Config::default() }, &Dims(cols, rows), VoidListener);
        let mut proc: Processor = Processor::new();
        for &b in text.as_bytes() {
            proc.advance(&mut term, b);
        }
        term
    }

    #[test]
    fn finds_case_insensitive_and_sensitive() {
        let term = feed(40, 5, "Hello world\r\nhello again\r\nHELLO\r\n");
        let ci = find_in_term(&term, "hello", false);
        assert_eq!(ci.len(), 3);
        assert_eq!(ci[0], Match { start: Point::new(Line(0), Column(0)), end: Point::new(Line(0), Column(4)) });
        assert_eq!(ci[1].start.line, Line(1));
        assert_eq!(ci[2].start.line, Line(2));

        let cs = find_in_term(&term, "Hello", true);
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].start.line, Line(0));
    }

    #[test]
    fn finds_across_wrapped_lines_and_scrollback() {
        // 10 columns, 3 rows: first line wraps and gets pushed into scrollback.
        let term = feed(10, 3, "01234567foobar89\r\nline2\r\nline3\r\nline4");
        let ms = find_in_term(&term, "foobar", false);
        assert_eq!(ms.len(), 1);
        // "foobar" starts at col 8 on line -2 and wraps to col 3 on line -1.
        assert_eq!(ms[0].start, Point::new(Line(-2), Column(8)));
        assert_eq!(ms[0].end, Point::new(Line(-1), Column(3)));
        assert!(ms[0].contains(Point::new(Line(-2), Column(9))));
        assert!(ms[0].contains(Point::new(Line(-1), Column(0))));
        assert!(!ms[0].contains(Point::new(Line(-1), Column(4))));
    }

    #[test]
    fn nearest_and_scroll_offset() {
        let mk = |l| Match { start: Point::new(Line(l), Column(0)), end: Point::new(Line(l), Column(2)) };
        let ms = vec![mk(-20), mk(-5), mk(2), mk(8)];
        assert_eq!(nearest_match(&ms, 0, 9), 3); // newest on screen
        assert_eq!(nearest_match(&ms, -10, -1), 1); // visible in scrollback
        assert_eq!(nearest_match(&ms, -15, -12), 0); // newest above view
        assert_eq!(nearest_match(&ms, -30, -25), 0); // oldest below view

        assert_eq!(scroll_offset_for(Line(-20), 100, 20), 30); // -20 + 30 = row 10 (center of 20)
        assert_eq!(scroll_offset_for(Line(18), 100, 20), 0); // clamped to bottom
        assert_eq!(scroll_offset_for(Line(-95), 100, 20), 100); // clamped to top
    }
}
