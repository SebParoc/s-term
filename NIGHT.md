# NIGHT.md: the night of 14 to 15 December 2026

The coordinator's notebook: backlog, log and decisions. Read it again after a context summary, with
~/overnight/RULES.md, ~/overnight/prompts/s-term.md and GOALS.md.

## Baseline (round 0, Mon 18:40)

- `cargo test --locked`: 72 passed, 0 failed, 2 ignored (live API tests), 0.30 s.
- `cargo clippy --locked`: 13 warnings (chrome.rs:292, palette.rs:521, panes.rs:513, provider.rs:163, history.rs:161,
  history.rs:556, pane.rs:159, pane.rs:170, sidebar.rs:435, sidebar.rs:1725, sidebar.rs:2214, usage.rs:390, usage_ui.rs:883).
- Load average was 31 on 22 threads at 18:50: every build waits for a slot, so plan for slow builds.

## Backlog

(P = from the prompt; A = from an audit, checked; G = for a goal in GOALS.md)

1. P: Plan-limit meter keeps the highest weekly % within a window, so an early reset (87% -> 1%, same resets_at) is
   hidden. `five_hour` missing from new reports: the meter must say nothing, not 0%.
2. P: Canvas (`Ctrl+Shift+M`), two old attempts in ~/s-term-canvas and ~/s-term-canvas-e2e (uncommitted, on top of
   679e8f6 plus a pre-1-Dec state). Bring up to date on `night-canvas`, finish, test, pictures. Don't merge.
3. P: Review the work since 1 December (ctl.rs, syntax.rs, prompt scripts for zsh and fish) as a stranger.
4. P: The 13 clippy warnings, where the fix makes the code better.

## Log

- 18:40 Round 0 begins. Status: 12% of the week used, pace even, 2 or 3 subagents.
- 18:50-19:05 Baseline checks (above). ~50 jobs from all sessions wait for 4 slots: a slot job waits 3-10 min.
  The Dec 11 release binary in main/target/release matches the sources, so pictures use it.
- 19:00 Skills search (find-skills: terminal emulator, rust performance/profiling, ansi escape): nothing with
  1,000 installs or a known source (best: rust-profiling, 882). None added.
- 19:05 Round-0 audit started: terminal-engineer (correctness), security-engineer (panes, sockets, ctl.rs, OSC,
  Ask S-term), developer-experience-designer (every screen; mission control vs the field), first-day-user (five
  tasks), breaker (saved state: History, sessions, config, usage, Ask failures). Notes in out/audit0/.
- 19:05 Tools for the night (in out/, not the repo): `S_TERM_RUN` for screenshot mode (branch night-devtools),
  out/tools/drive.py (real keys, text, clicks and full-screen shots on `night screen`, through Mutter's
  RemoteDesktop and ScreenCast D-Bus API, as sebviewer's session proved works there).

- 19:08 Week at 25% (from 12% at 18:40), PACE ahead: stopped first-day-user (overlaps the designer's walk; better
  later with drive.py). 19:16 week 28%, PACE far ahead, "no subagents": asked the other four audits to wrap up with
  what they have, rather than throw away what they had spent. From here I work alone until the pace allows more.
- 19:10 Canvas patch applies cleanly to night (night-canvas, de4b720); not built yet.
- 19:12 Clippy fixes in wt-clippy (12 of 13 fixed; spawn's 8 arguments allowed with a reason). Check queued.

## Decisions

- Plan-limit meter (backlog 1): the reading time, not the highest %, decides. `s-term statusline` stamps each saved
  status line with when that session's `rate_limits` last changed (`s_term_limits_at`); an idle session redrawing an old
  reading keeps its old time. The newest reading wins (so an early reset with the same reset time shows), the
  newer-window rule stays for files written before the stamp, and a limit the newest reading leaves out shows nothing.
  Rejected: transcript times (subagents' replies update the limits but not the main transcript).
- Canvas (backlog 2): ~/s-term-canvas/canvas.patch is the canvas alone (README, canvas.rs, devshot, palette, panes,
  app, input, render); port that onto night rather than diffing whole trees.

