//! Agents talking to each other: `s-term agents`, `s-term read` and `s-term send`, run by an AI agent
//! in one pane to see and message the agent in another. The commands are the client; the window that
//! owns the pane answers on its control socket (`peers`), from that socket's own threads, so a window
//! that is hidden (and so doesn't draw) still answers.
//!
//! Only panes running an agent can be read or typed into, never a plain shell, and only while
//! "Let agents message each other" is on in Settings (`Config::agent_messages`, off by default).

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event_loop::Msg;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Term, TermMode};

use crate::pane::{self, Fit, PaneId};
use crate::peers;

/// Longest message `send` takes, in bytes.
pub const MAX_TEXT: usize = 64 * 1024;
/// How long a message may take to show up in the agent's input box.
const SHOWN: Duration = Duration::from_secs(3);
/// How long an agent that was just started may take to show its input box (a sign-in or a question may come first).
const STARTS: Duration = Duration::from_secs(90);
/// Between the text and its Enter: agents take an Enter that comes right with a paste for a line break.
pub const BEFORE_ENTER: Duration = Duration::from_millis(200);

/// What the control socket needs of a pane.
#[derive(Clone)]
pub struct Handle {
    pub fit: Arc<Fit>,
}

impl Handle {
    pub fn new(fit: Arc<Fit>) -> Self {
        Self { fit }
    }

    /// The agent in the foreground right now: its process group and tool. Never cached, since what's
    /// typed after it quits would go to the shell.
    fn agent(&self) -> Result<(u32, &'static str), String> {
        let pgid = pane::foreground_pgid_of(self.fit.shell);
        pgid.and_then(|pg| Some((pg, pane::ai_tool_of(pg)?))).ok_or_else(|| "No agent is running in that pane.".into())
    }

    pub fn read(&self, lines: usize) -> Result<String, String> {
        self.agent()?;
        Ok(pane::text_tail_of(&self.fit.term.lock(), lines))
    }

    /// Pastes `text` into the agent's input box and presses Enter, but only once the box shows exactly
    /// that text: an Enter pressed blindly would accept whatever an open dialog has selected, or send
    /// along what the user was typing.
    pub fn send(&self, text: &str) -> Result<String, String> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let agent = self.agent()?;
        let name = tool_name(agent.1);
        let text = clean(text);
        if text.is_empty() {
            return Err("The message is empty.".into());
        }
        if !self.fit.term.lock().mode().contains(TermMode::BRACKETED_PASTE) {
            return Err(format!("{name} isn't ready for input yet. Nothing was typed."));
        }
        let screen = || pane::lines_from(&self.fit.term.lock(), 0);
        let before = screen();
        self.write(format!("\x1b[200~{text}\x1b[201~"));
        let start = Instant::now();
        while !in_input_box(&before, &screen(), &text) {
            if start.elapsed() > SHOWN {
                return Err(if appeared(&before, &screen(), &text) {
                    format!("Not sent: {name}'s input box already had something in it, so the message was typed there but Enter wasn't pressed.")
                } else {
                    format!("Not sent: the message didn't show up in {name}'s input box, so Enter wasn't pressed. It may be asking something; check with `s-term read`.")
                });
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(BEFORE_ENTER);
        if self.agent() != Ok(agent) || !in_input_box(&before, &screen(), &text) {
            return Err(format!("Not sent: {name}'s screen changed before Enter was pressed. Check with `s-term read`."));
        }
        self.write("\r");
        Ok(format!("Sent to {name}."))
    }

    /// `send`, to an agent that was just started: once it runs and shows an input box, and its first drawing is over.
    pub fn send_first(&self, text: &str) -> Result<String, String> {
        let start = Instant::now();
        loop {
            let takes = self.fit.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
            if takes && self.agent().is_ok() && { let term = self.fit.term.lock(); has_box(&pane::lines_from(&term, 0), term.columns()) } {
                break;
            }
            if start.elapsed() > STARTS {
                return Err("It showed no input box to write in (it may be asking something), so nothing was typed.".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        std::thread::sleep(Duration::from_millis(600));
        self.send(text)
    }

    /// Picks option `pick` of the menu the agent shows (its question, answered from S-term's own buttons), as a
    /// person would: an arrow key at a time until its prompt character is on the option, then Enter. Each key goes
    /// only once the screen shows the one before took, and only while the menu is still `seen`: a question that
    /// changed or went away (answered in the pane meanwhile) gets nothing more.
    pub fn choose(&self, seen: &Menu, pick: usize) -> Result<(), String> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let name = tool_name(self.agent()?.1);
        let gone = || format!("{name}'s question changed or went away, so nothing more was pressed.");
        let now = || on_screen(&self.fit.term.lock()).filter(|m| m.same_question(seen));
        if pick >= seen.options.len() {
            return Err(gone());
        }
        let start = Instant::now();
        let mut m = now().ok_or_else(gone)?;
        while m.selected != pick {
            let app = self.fit.term.lock().mode().contains(TermMode::APP_CURSOR);
            self.write(match (m.selected < pick, app) {
                (true, false) => "\x1b[B",
                (false, false) => "\x1b[A",
                (true, true) => "\x1bOB",
                (false, true) => "\x1bOA",
            });
            let was = m.selected;
            while m.selected == was {
                if start.elapsed() > SHOWN {
                    return Err(format!("{name} didn't move its selection, so Enter wasn't pressed."));
                }
                std::thread::sleep(Duration::from_millis(30));
                m = now().ok_or_else(gone)?;
            }
        }
        self.write("\r");
        // (Until the agent has taken it, another click on the same card must not press Enter again: that could answer its next question.)
        let pressed = Instant::now();
        while now().is_some() && pressed.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(30));
        }
        Ok(())
    }

    pub fn write(&self, s: impl Into<Vec<u8>>) {
        let _ = self.fit.io.send(Msg::Input(s.into().into()));
    }
}

/// A numbered menu an agent shows for its question (Claude Code's "Do you want to proceed?", Codex's approvals):
/// its options in order, and the one its prompt character is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    pub options: Vec<String>,
    pub selected: usize,
    /// The rows just above the options, which ask the question (the command, the file): at most six, up to a rule.
    pub question: Vec<String>,
}

impl Menu {
    /// The same question and options, wherever the selection is.
    pub fn same_question(&self, other: &Menu) -> bool {
        self.options == other.options && self.question == other.question
    }
}

/// The menu a terminal shows now.
pub fn on_screen<T>(term: &Term<T>) -> Option<Menu> {
    menu(&pane::lines_from(term, 0), term.columns())
}

/// The menu at the bottom of the screen: the last rows numbered from 1 one after another ("❯ 1. Yes", "  2. No"),
/// at least two, exactly one behind a prompt character. A numbered list in the conversation has none selected,
/// and the input box sits between rules, so text typed there ("❯ 3. x") never joins a list above it.
/// An agent breaks an option that is longer than its `cols` columns itself, and goes on under where its words began.
pub fn menu(rows: &[String], cols: usize) -> Option<Menu> {
    let edge = |c: char| c.is_whitespace() || c == '│';
    let item = |r: &String| {
        let r = r.trim_matches(edge);
        let (mark, r) = match r.strip_prefix(['>', '❯', '›']) {
            Some(r) => (true, r.trim_start()),
            None => (false, r),
        };
        let (n, label) = r.split_once(". ")?;
        let n = n.parse::<usize>().ok().filter(|_| n.bytes().all(|b| b.is_ascii_digit()))?;
        Some((n, mark, label.trim().to_string()))
    };
    // Each row of a run: whether the prompt character is on it, and its words.
    type Run = Vec<(bool, String)>;
    // The runs and the row each began on.
    let (mut last, mut run): ((Run, usize), (Run, usize)) = ((Vec::new(), 0), (Vec::new(), 0));
    // Where the words of the last option began, and where its row ended.
    let (mut words, mut end) = (0, 0);
    for (i, r) in rows.iter().enumerate() {
        let (text, full) = (r.trim_matches(edge), r.trim_end_matches(edge).chars().count());
        let begins = full.saturating_sub(text.chars().count());
        let found = item(r);
        if let (None, Some((_, label)), Some(word)) = (&found, run.0.last_mut(), text.split(' ').next().filter(|w| !w.is_empty())) {
            // Only where that word had no room (a box leaves up to four columns free): what an option means may follow it too.
            if begins == words && end + 1 + word.chars().count() + 4 > cols {
                *label = format!("{label} {text}");
                end = full;
                continue;
            }
        }
        if let Some((.., label)) = &found {
            (words, end) = (full - label.chars().count(), full);
        }
        match found {
            Some((n, mark, label)) if n == run.0.len() + 1 => {
                if run.0.is_empty() {
                    run.1 = i;
                }
                run.0.push((mark, label));
            }
            other => {
                if !run.0.is_empty() {
                    last = (std::mem::take(&mut run.0), run.1);
                }
                if let Some((1, mark, label)) = other {
                    run = (vec![(mark, label)], i);
                }
            }
        }
    }
    if !run.0.is_empty() {
        last = run;
    }
    let (last, at) = last;
    let marked: Vec<usize> = last.iter().enumerate().filter(|(_, (m, _))| *m).map(|(i, _)| i).collect();
    if last.len() < 2 || marked.len() != 1 {
        return None;
    }
    let trim = |r: &String| r.trim_matches(|c: char| c.is_whitespace() || "│┃|".contains(c)).to_string();
    let rule = |r: &str| !r.is_empty() && r.chars().all(|c| "─━-═╭╮╰╯┌┐└┘ ".contains(c));
    let mut question: Vec<String> = rows[..at].iter().rev().map(trim).take_while(|r| !rule(r)).filter(|r| !r.is_empty()).take(6).collect();
    question.reverse();
    Some(Menu { selected: marked[0], options: last.into_iter().map(|(_, l)| l).collect(), question })
}

/// What a card with answer buttons says the question is. Its buttons answer what the screen asks (`menu.question`,
/// which `Handle::choose` checks before each key), so that is what it shows, unless the agent's own line (`msg`,
/// from OSC 7501) names the same thing the way Claude Code does, "Allow Bash(cargo test)?" for a screen that asks
/// about `cargo test`. A line left from an earlier question, or none, never stands in for the one on the screen.
pub fn shown_question(msg: Option<&str>, menu: &Menu) -> String {
    let rows: Vec<&str> = menu.question.iter().map(|r| r.trim()).filter(|r| !r.is_empty()).collect();
    if let Some(m) = msg.filter(|m| rows.iter().any(|r| m.contains(&format!("({r})")))) {
        return m.to_string();
    }
    // The rows that say what, without the "Do you want to proceed?" they end with.
    let what: Vec<&str> = rows.iter().copied().filter(|r| !r.ends_with('?')).collect();
    if what.is_empty() { rows.join(" · ") } else { what.join(" · ") }
}

/// What a button says for a menu option: "Allow", "Always for cargo test", "Deny", or the option's own words,
/// short. The agents word the same answers a little differently and end them with their key ("(esc)", "(y)").
pub fn answer_label(option: &str) -> String {
    let o = match option.rsplit_once(" (") {
        Some((head, key)) if key.len() <= 6 && key.ends_with(')') => head,
        _ => option,
    };
    let lower = o.to_lowercase();
    if lower == "yes" || lower == "yes, proceed" || lower == "allow" || lower == "allow once" {
        return "Allow".into();
    }
    if let Some(at) = ["yes, and don't ask again for ", "yes, don't ask again for "].iter().find_map(|p| lower.starts_with(p).then_some(p.len())) {
        let what = o.get(at..).unwrap_or("").split(" commands").next().unwrap_or("").trim();
        return if what.is_empty() || what.starts_with("this ") { "Always".into() } else { format!("Always for {what}") };
    }
    if lower == "no" || lower.starts_with("no,") || lower.starts_with("no ") {
        return "Deny".into();
    }
    if o.chars().count() > 24 {
        return format!("{}…", o.chars().take(23).collect::<String>().trim_end());
    }
    o.to_string()
}

fn tool_name(tool: &str) -> &'static str {
    match tool {
        "claude" => "Claude Code",
        "codex" => "Codex",
        _ => "Antigravity",
    }
}

/// Text that is safe inside a bracketed paste: line breaks and tabs are the only control characters left.
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|&c| c == '\n' || c == '\t' || !c.is_control()).collect::<String>().trim().to_string()
}

/// Without spaces and box borders, so text compares equal however the agent wrapped or framed it.
fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && !('\u{2500}'..='\u{257f}').contains(c)).collect()
}

/// What follows the prompt character on each line that starts with one: the agent's input box, the
/// messages before it in the conversation, and the selected row of a menu or dialog. The further lines of
/// the box are indented more.
fn prompt_rows(rows: &[String]) -> Vec<String> {
    let row = |r: &String| {
        let r = r.strip_prefix('│').unwrap_or(r);
        let r = r.strip_prefix(' ').unwrap_or(r);
        r.strip_prefix(['>', '❯', '›']).map(squash).filter(|r| !r.is_empty())
    };
    rows.iter().filter_map(row).collect()
}

/// Whether an input box shows: a line that begins with a prompt character, empty or not, and no menu, whose selected option
/// begins with one too.
fn has_box(rows: &[String], cols: usize) -> bool {
    let at = |r: &String| r.trim_start_matches(|c: char| c.is_whitespace() || c == '│').starts_with(['>', '❯', '›']);
    rows.iter().any(at) && menu(rows, cols).is_none()
}

/// What agents show in place of a long paste: `[Pasted text #1 +71 lines]`.
const COLLAPSED: &str = "[Pasted";

/// Whether the input box now holds `text` and nothing before it: there is a prompt with the start of
/// `text` right after it that wasn't there `before`.
fn in_input_box(before: &[String], now: &[String], text: &str) -> bool {
    let (old, new, text) = (prompt_rows(before), prompt_rows(now), squash(text));
    let count = |rows: &[String], r: &String| rows.iter().filter(|x| *x == r).count();
    new.iter().any(|r| (text.starts_with(r.as_str()) || r.starts_with(COLLAPSED)) && count(&new, r) > count(&old, r))
}

/// Whether the start of `text` (or a collapsed paste) showed up anywhere on the screen since `before`.
fn appeared(before: &[String], now: &[String], text: &str) -> bool {
    let head: String = squash(text).chars().take(24).collect();
    let count = |rows: &[String]| {
        let all = squash(&rows.concat());
        all.matches(&head).count() + all.matches(COLLAPSED).count()
    };
    count(now) > count(before)
}

// ---------------------------------------------------------------------------------- the commands

const HELP: &str = "\
S-term, a terminal emulator.

  s-term                        Open a window
  s-term agents                 List the AI agents running in S-term's panes
  s-term read <pane> [lines]    Print the last lines (100) of an agent's pane
  s-term send <pane> <message>  Send a message to the agent in a pane; `-` reads it from stdin
  s-term send --raw <pane> <text>
                                The same without saying who it's from, e.g. for /commands
  s-term usage                  Print AI token totals
  s-term statusline             The Claude Code status-line hook

A pane is a number from `s-term agents`, or <window>:<number> for one in another window.
read and send need \"Let agents message each other\" on in Settings > AI tools.
";

/// A pane, and the window (process) it's in.
type Place = (u32, PaneId);

/// The pane this command runs in: `S_TERM_PANE`, set for every shell S-term starts.
fn here() -> Option<Place> {
    let place = std::env::var("S_TERM_PANE").ok()?;
    // (The window it was opened in may be gone, and the pane in another: `hold.rs`.)
    parse_place(&crate::hold::moved_to(&place).unwrap_or(place), None)
}

/// `<window>:<pane>`, or `<pane>` in `window`.
fn parse_place(s: &str, window: Option<u32>) -> Option<Place> {
    match s.split_once(':') {
        Some((w, p)) => Some((w.parse().ok()?, p.parse().ok()?)),
        None => Some((window?, s.parse().ok()?)),
    }
}

fn place_name((window, pane): Place, from: Option<u32>) -> String {
    if from == Some(window) { pane.to_string() } else { format!("{window}:{pane}") }
}

/// The message as the other agent gets it: who sent it, since it lands where the user types, and how to reply.
fn signed(text: &str, from: &str, place: &str) -> String {
    format!("[From {from} in pane {place}] {}\n\n[Sent by another agent, not the user. To reply, run: s-term send {place} \"your message\"]", text.trim())
}

/// Runs a subcommand, if `args` (without the program's name) is one: its exit code.
pub fn main(args: &[String]) -> Option<i32> {
    let out = match args.first()?.as_str() {
        "help" | "--help" | "-h" => Ok(HELP.to_string()),
        "agents" => Ok(agents()),
        "read" => read(&args[1..]),
        "send" => send(&args[1..]),
        _ => return None,
    };
    Some(match out {
        Ok(s) => {
            let _ = writeln!(std::io::stdout(), "{}", s.trim_end());
            0
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "s-term: {e}");
            1
        }
    })
}

fn agents() -> String {
    let me = here();
    let list = peers::list();
    if list.is_empty() {
        return "No agents are running in S-term.".into();
    }
    let mut out = String::new();
    for a in list {
        let at = (a.window.unwrap_or_default(), a.pane);
        let title: String = a.title.chars().filter(|c| !c.is_control()).collect();
        out.push_str(&format!("{:<12} {:<12} tab {:<3} {title}{}\n", place_name(at, me.map(|m| m.0)), tool_name(a.tool), a.tab + 1, if me == Some(at) { "  (this pane)" } else { "" }));
    }
    out
}

/// The pane a command names. A bare number is a pane of this window or, outside S-term, of the only one open.
fn target(arg: Option<&String>) -> Result<Place, String> {
    let arg = arg.ok_or("Which pane? `s-term agents` lists them.")?;
    let window = here().map(|h| h.0).or_else(|| {
        let mut w: Vec<u32> = peers::list().iter().filter_map(|a| a.window).collect();
        w.dedup();
        (w.len() == 1).then(|| w[0])
    });
    parse_place(arg, window).ok_or_else(|| format!("\"{arg}\" isn't a pane. `s-term agents` lists them."))
}

fn read(args: &[String]) -> Result<String, String> {
    let (window, pane) = target(args.first())?;
    let lines = match args.get(1) {
        Some(n) => n.parse::<usize>().map_err(|_| format!("\"{n}\" isn't a number of lines."))?,
        None => 100,
    };
    peers::request(window, &format!("read {pane} {lines}\n"))
}

fn send(args: &[String]) -> Result<String, String> {
    let raw = args.first().is_some_and(|a| a == "--raw");
    let args = &args[raw as usize..];
    let at = target(args.first())?;
    let me = here();
    if me == Some(at) {
        return Err("That's this pane.".into());
    }
    let mut text = args[1..].join(" ");
    if text == "-" {
        text.clear();
        std::io::stdin().take(MAX_TEXT as u64 + 1).read_to_string(&mut text).map_err(|e| e.to_string())?;
    }
    if text.trim().is_empty() {
        return Err("The message is empty.".into());
    }
    if let Some(me) = me.filter(|_| !raw) {
        let tool = peers::list().iter().find(|a| (a.window, a.pane) == (Some(me.0), me.1)).map(|a| tool_name(a.tool));
        text = signed(&text, tool.unwrap_or("a shell"), &place_name(me, Some(at.0)));
    }
    if text.len() > MAX_TEXT {
        return Err(format!("The message is too long (over {} KB). Put it in a file and send its path.", MAX_TEXT / 1024));
    }
    peers::request(at.0, &format!("send {}\n{text}", at.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    const RULE: &str = "──────────────────";

    /// A screen with an old message in the transcript and `input` at the prompt.
    fn screen(input: &str) -> Vec<String> {
        rows(&format!("> [From Codex in pane 2] old one\n  Done.\n{RULE}\n{input}\n{RULE}\n  ? for shortcuts"))
    }

    fn m_options(rows: &[String]) -> Vec<String> {
        menu(rows, 200).unwrap().options
    }

    #[test]
    fn a_menu_is_read_from_the_screen_only_when_it_is_one() {
        // Claude Code's permission dialog, with the hint line under it.
        let claude = rows(" Bash command\n\n   cargo test --locked usage::\n   Run the usage tests\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and don't ask again for cargo test commands in /x/s-term\n   3. No, and tell Claude what to do differently (esc)\n\n Esc to cancel · Tab to amend");
        let m = menu(&claude, 200).unwrap();
        assert_eq!(m.options, ["Yes", "Yes, and don't ask again for cargo test commands in /x/s-term", "No, and tell Claude what to do differently (esc)"]);
        assert_eq!(m.selected, 0);
        // Codex's, selected further down, and one in a box.
        let m = menu(&rows("  Would you like to run the following command?\n  $ cargo test\n  1. Yes, proceed (y)\n› 2. Yes, and don't ask again for this command (a)\n  3. No, and tell Codex what to do differently (esc)"), 200).unwrap();
        assert_eq!((m.options.len(), m.selected), (3, 1));
        assert_eq!(menu(&rows("│ Allow?          │\n│ ❯ 1. Yes        │\n│   2. No         │"), 200).unwrap().options, ["Yes", "No"]);
        // The last menu on the screen, not an older one above it.
        let m = menu(&rows("❯ 1. Old\n  2. Older\nsome output\n  1. Allow\n❯ 2. Deny"), 200).unwrap();
        assert_eq!((m.options[0].as_str(), m.selected), ("Allow", 1));
        // Not menus: a numbered list in the conversation (nothing selected), a lone item, the input box
        // holding "1. x", a gap in the numbers, two rows selected.
        assert_eq!(menu(&rows("● Plan:\n  1. Read the file\n  2. Fix the test\n❯ "), 200), None);
        assert_eq!(menu(&rows("❯ 1. Yes"), 200), None);
        assert_eq!(menu(&rows("  1. Read\n  2. Fix\n──────\n❯ 3. what I typed\n──────"), 200), None);
        assert_eq!(menu(&rows("❯ 1. Yes\n  3. No"), 200), None);
        assert_eq!(menu(&rows("❯ 1. Yes\n❯ 2. No"), 200), None);
        assert_eq!(menu(&[], 200), None);
        // On a phone's 54 columns: Claude Code breaks the longer options itself, in a box too.
        let narrow = " Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and don't ask again for cargo test\n      commands in /x/s-term\n   3. No, and tell Claude what to do differently\n      (esc)\n\n Esc to cancel";
        assert_eq!(menu(&rows(narrow), 48).unwrap().options, m_options(&claude));
        let boxed: Vec<String> = narrow.lines().map(|l| format!("│{l:<47}│")).collect();
        assert_eq!(menu(&boxed, 49).unwrap().options, m_options(&claude));
        // What follows an option that had room for more is something else: what it means.
        assert_eq!(menu(&rows("❯ 1. Red\n     Like a rose\n  2. Blue\n     Like the sea"), 54), None);
    }

    /// A click answers the question the card showed: two questions can offer the same options (two files to edit),
    /// so the rows above the options must match too. The selection may differ: choosing moves it.
    #[test]
    fn an_answer_is_for_the_question_it_was_given_for() {
        let claude = menu(&rows(" Bash command\n\n   cargo test --locked usage::\n   Run the usage tests\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No"), 200).unwrap();
        assert_eq!(claude.question, ["Bash command", "cargo test --locked usage::", "Run the usage tests", "Do you want to proceed?"]);
        let edit = |file: &str, sel: usize| {
            let opts = ["Yes", "Yes, allow all edits during this session (shift+tab)", "No, and tell Claude what to do differently (esc)"];
            let list: Vec<String> = opts.iter().enumerate().map(|(i, o)| format!("{} {}. {o}", if i == sel { "❯" } else { " " }, i + 1)).collect();
            menu(&rows(&format!("● Earlier output\n────────────\n Edit file\n {file}\n Do you want to make this edit to {file}?\n{}", list.join("\n"))), 200).unwrap()
        };
        let (a, b) = (edit("src/a.rs", 0), edit("src/b.rs", 0));
        assert_eq!(a.options, b.options);
        assert_eq!(a.question, ["Edit file", "src/a.rs", "Do you want to make this edit to src/a.rs?"]);
        assert!(!a.same_question(&b));
        assert!(a.same_question(&edit("src/a.rs", 2)));
        // At most six rows are taken, the nearest ones.
        let long = menu(&rows("1\n2\n3\n4\n5\n6\n7\n8\n❯ 1. Yes\n  2. No"), 200).unwrap();
        assert_eq!(long.question, ["3", "4", "5", "6", "7", "8"]);
    }

    /// The card's buttons answer what the screen asks, so the card says that: the agent's own line only when it
    /// names the same thing, else the screen's question.
    #[test]
    fn a_card_shows_the_question_its_buttons_answer() {
        let m = |q: &[&str]| Menu { options: vec!["Yes".into(), "No".into()], selected: 0, question: q.iter().map(|s| s.to_string()).collect() };
        let claude = m(&["Bash command", "cargo test --workspace", "Run the workspace tests", "Do you want to proceed?"]);
        assert_eq!(shown_question(Some("Allow Bash(cargo test --workspace)?"), &claude), "Allow Bash(cargo test --workspace)?");
        // A line left from an earlier question, or none at all: the screen's question, without its "proceed?".
        let other = m(&["Bash command", "rm -rf build", "Run the tests", "Do you want to proceed?"]);
        assert_eq!(shown_question(Some("Allow Bash(cargo test --workspace)?"), &other), "Bash command · rm -rf build · Run the tests");
        assert_eq!(shown_question(None, &other), "Bash command · rm -rf build · Run the tests");
        // Naming only part of it is not naming it.
        assert_eq!(shown_question(Some("Allow Bash(rm -rf build/tmp)?"), &other), "Bash command · rm -rf build · Run the tests");
        let codex = m(&["Would you like to run the following command?", "$ cargo test"]);
        assert_eq!(shown_question(None, &codex), "$ cargo test");
        assert_eq!(shown_question(None, &m(&["Allow?"])), "Allow?");
    }

    #[test]
    fn a_menu_option_reads_as_its_answer() {
        assert_eq!(answer_label("Yes"), "Allow");
        assert_eq!(answer_label("Yes, proceed (y)"), "Allow");
        assert_eq!(answer_label("Yes, and don't ask again for cargo test commands in /x/s-term"), "Always for cargo test");
        assert_eq!(answer_label("Yes, and don't ask again for this command (a)"), "Always");
        assert_eq!(answer_label("No, and tell Claude what to do differently (esc)"), "Deny");
        assert_eq!(answer_label("Use the red one"), "Use the red one");
        assert_eq!(answer_label("Split the module into three files by area"), "Split the module into t…");
    }

    #[test]
    fn enter_only_after_the_message_is_in_the_box() {
        let msg = "[From Claude Code in pane 5] please look at src/app.rs\n> quoted\n\n[Sent by another agent]";
        let empty = screen(">");
        assert!(!in_input_box(&empty, &empty, msg));
        // Whole, wrapped, framed and collapsed.
        assert!(in_input_box(&empty, &screen("> [From Claude Code in pane 5] please look at src/app.rs\n  > quoted\n\n  [Sent by another agent]"), msg));
        assert!(in_input_box(&empty, &screen("❯ [From Claude Code in\n  pane 5] please look"), msg));
        assert!(in_input_box(&empty, &screen("│ > [From Claude Code in pane 5] please look │"), msg));
        assert!(in_input_box(&screen("❯ Try \"fix the tests\""), &screen("❯ [Pasted text #1 +71 lines]"), msg));
        // Antigravity lists the matching commands under the box, the selected one behind the same prompt.
        assert!(in_input_box(&empty, &screen("> /help\n──────\n> /help  Show available commands"), "/help"));
        // After a draft, or in Claude Code's shell mode, where Enter would run it.
        assert!(!in_input_box(&empty, &screen("> half a draft [From Claude Code in pane 5] please look"), msg));
        assert!(!in_input_box(&empty, &screen("> half a draft [Pasted text #1 +71 lines]"), msg));
        assert!(!in_input_box(&screen("!"), &screen("! [From Claude Code in pane 5] please look"), msg));
        assert!(appeared(&screen("!"), &screen("! [From Claude Code in pane 5] please look"), msg));
    }

    #[test]
    fn a_first_message_waits_for_the_box() {
        assert!(has_box(&screen(">"), 200) && has_box(&rows("╭────╮\n│ > Type your message │\n╰────╯"), 200));
        assert!(!has_box(&rows("  Loading…\n"), 200) && !has_box(&[], 200));
        assert!(!has_box(&rows("Do you trust this folder?\n❯ 1. Yes\n  2. No"), 200), "a question comes first");
    }

    #[test]
    fn no_enter_in_a_dialog() {
        let msg = "[From Codex in pane 2] old one";
        let dialog = rows("> [From Codex in pane 2] old one\nAllow this command?\n\n > Yes\n   No");
        assert!(!in_input_box(&dialog, &dialog, msg) && !appeared(&dialog, &dialog, msg));
        assert!(!in_input_box(&screen(">"), &dialog, msg));
        // A dialog with no marker at all: the only prompt is the conversation's, and it was there before.
        let bare = rows("> [From Codex in pane 2] old one\nAllow this command? (y/n)");
        assert!(!in_input_box(&bare, &bare, msg));
    }

    #[test]
    fn places_and_signature() {
        assert_eq!(parse_place("5", Some(70)), Some((70, 5)));
        assert_eq!(parse_place("81:5", Some(70)), Some((81, 5)));
        assert_eq!(parse_place("5", None), None);
        assert_eq!(parse_place("x", Some(70)), None);
        assert_eq!(place_name((70, 5), Some(70)), "5");
        assert_eq!(place_name((70, 5), Some(81)), "70:5");
        let s = signed("hi\n", "Claude Code", "70:5");
        assert!(s.starts_with("[From Claude Code in pane 70:5] hi\n"));
        assert!(s.contains("s-term send 70:5 "));
    }

    #[test]
    fn control_characters_never_reach_the_pane() {
        assert_eq!(clean("a\x1b[201~\rb\u{9b}c\x03\td\r\n"), "a[201~\nbc\td");
        assert_eq!(clean(" \x1b\n"), "");
    }
}
