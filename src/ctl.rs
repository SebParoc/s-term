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

use alacritty_terminal::event_loop::{EventLoopSender, Msg};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Term, TermMode};

use crate::pane::{self, Listener, PaneId};
use crate::peers;

/// Longest message `send` takes, in bytes.
pub const MAX_TEXT: usize = 64 * 1024;
/// How long a message may take to show up in the agent's input box.
const SHOWN: Duration = Duration::from_secs(3);
/// Between the text and its Enter: agents take an Enter that comes right with a paste for a line break.
const BEFORE_ENTER: Duration = Duration::from_millis(200);

/// What the control socket needs of a pane.
#[derive(Clone)]
pub struct Handle {
    term: Arc<FairMutex<Term<Listener>>>,
    io: EventLoopSender,
    shell_pid: u32,
}

impl Handle {
    pub fn new(term: Arc<FairMutex<Term<Listener>>>, io: EventLoopSender, shell_pid: u32) -> Self {
        Self { term, io, shell_pid }
    }

    /// The agent in the foreground right now: its process group and tool. Never cached, since what's
    /// typed after it quits would go to the shell.
    fn agent(&self) -> Result<(u32, &'static str), String> {
        let pgid = pane::foreground_pgid_of(self.shell_pid);
        pgid.and_then(|pg| Some((pg, pane::ai_tool_of(pg)?))).ok_or_else(|| "No agent is running in that pane.".into())
    }

    pub fn read(&self, lines: usize) -> Result<String, String> {
        self.agent()?;
        Ok(pane::text_tail_of(&self.term.lock(), lines))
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
        if !self.term.lock().mode().contains(TermMode::BRACKETED_PASTE) {
            return Err(format!("{name} isn't ready for input yet. Nothing was typed."));
        }
        let screen = || pane::lines_from(&self.term.lock(), 0);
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
        self.write("\r".into());
        Ok(format!("Sent to {name}."))
    }

    fn write(&self, s: String) {
        let _ = self.io.send(Msg::Input(s.into_bytes().into()));
    }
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
    parse_place(&std::env::var("S_TERM_PANE").ok()?, None)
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
