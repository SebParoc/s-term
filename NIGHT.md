# NIGHT.md: the night of 14 to 15 December 2026

The coordinator's notebook: backlog, log and decisions. Read it again after a context summary, with
~/overnight/RULES.md, ~/overnight/prompts/s-term.md and GOALS.md.

## Baseline (round 0, Mon 18:40)

- `cargo test --locked`: 72 passed, 0 failed, 2 ignored (live API tests), 0.30 s.
- `cargo clippy --locked`: 13 warnings (chrome.rs:292, palette.rs:521, panes.rs:513, provider.rs:163, history.rs:161,
  history.rs:556, pane.rs:159, pane.rs:170, sidebar.rs:435, sidebar.rs:1725, sidebar.rs:2214, usage.rs:390, usage_ui.rs:883).
- Load average was 31 on 22 threads at 18:50: every build waits for a slot, so plan for slow builds.

## Backlog

(P = from the prompt; A = round-0 audit, checked by me in the code unless marked; G = for a goal in GOALS.md.
Audit files: out/audit0/<expert>/.)

Lost data first:
1. A (breaker M1, checked): one unreadable value in history.json (a newer S-term's enum, a NaN ratio, a cut file)
   loads as an empty History, and the next close writes that over the file: 60 entries, 46 resumable conversations.
2. A (breaker M2, checked): config.json is parsed in one go, so one bad or newer field resets every setting (and
   launchers) to defaults, which the next change saves; and each window saves its whole in-memory config, so
   window A drops the launcher window B just added. Shared config.json.tmp name.
3. A (breaker M3): usage-daily.json the same as 1: on a parse error the days older than the transcripts are lost.
4. A (breaker M4): History read-edit-write has no lock: windows quitting together lose sessions.
Wrong keys and wrong results (branch night-keys, in progress):
5. A (terminal 1-6, checked in egui-winit 0.29.1): Alt+1..9/Alt+A/Alt+O type their character after the shortcut;
   a Ctrl key can swallow the next character in the same frame; Alt+punctuation sends no ESC; Ctrl+Shift+X never
   fires (egui makes it a Cut); Shift+PgUp/PgDn/Home/End never reach full-screen programs; copied text loses the
   space at a wrap (copy-last-output, History scrollback, `s-term read`, Ask).
6. P (done on night-limits, a48d9c5, unreviewed): plan meter: newest reading wins; missing 5h shows nothing.
   Branches done and waiting for a breaker: night-limits, night-history (1, 4), night-config (2), night-keys (5).
Security (small, reachable):
7. A (security 1): inserting a path (middle-click, Insert path, folder drop) types control characters from the file
   name: a hostile file name can run a command. Strip controls; go through paste().
8. A (security 2, reproduced with git by the expert): S-term runs git in every folder the focused pane enters, and
   git obeys the repo's config (core.fsmonitor in a hidden bare repo runs a command). Pass
   -c core.fsmonitor=false -c safe.bareRepository=explicit (+ hooks off, no textconv/ext-diff).
9. A (security 3-5): Ask S-term: a stray Enter approves the pending command (no delay, no focus check); approved text
   can hold a hidden CR; no size cap on titles/scrollback sent. (6) notify-send without `--`.
Goals:
10. G (designer, verified in the claude 2.1.347 binary: it probes `OSC 7501 ; ?`): Program Status Protocol, OSC
   7501 (spec rev 0.4, superlogical.com/rex/docs/build/program-status, saved in out/research/psp.txt). Answer the
   probe and keep a state record per pane (idle/working/done/blocked+kind+msg/error), scanned on the I/O thread so
   hidden windows work. Foundation of "who needs you": tab and pane badges, notifications with the question, a
   key to the next agent that waits, the AI view grouped by state. Keep today's title/burst heuristics until a
   pane's first report. Caveat (designer): once answered, Claude Code may stop putting its glyph in the title.
11. A (designer 2, terminal 9): attention, notifications and PTY replies run only in update(): a hidden window
   neither notifies nor answers DA/DSR queries. Move to the I/O thread / listener.
12. A (breaker N1, measured): every window rescans all of ~/.claude/projects at start (9.2 GB, 28 s, 292 MB),
   even with AI tools off.
13. A (breaker N2/N3): Ask: a cut stream is taken as complete; replies over 5 min always fail and lose their text.
14. A (terminal 7, 8): no focus reporting (DECSET 1004); no middle-click / Shift+Insert paste or primary selection.
15. P: canvas on night-canvas (patch applied, de4b720; not built).
16. P: review of the 1 December work: security covered ctl.rs and the prompt scripts (fine but finding 7 of theirs:
   the "from another agent" label is added by the sender). syntax.rs not reviewed.
17. A (breaker N4-N11, terminal 10, security 8-9): smaller notes, in the audit files.
18. brk2 leftovers: coarse-mtime follow; a symlinked config.json becomes a plain file; a failed ledger write leaves its
   temp file; one bad shortcut entry drops them all. (Ctrl+Shift+C released out of order in one slow frame: MORNING.)
19. Every process start reads all of Antigravity's databases again: 4 s and ~270 MB peak for `s-term usage` with no
   Claude transcripts at all (out/uscan/bench-rest.time).
20. Goal 3: Codex and Antigravity rows show no edited files (no Codex rollouts on this PC to check apply_patch's form).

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
- 19:12 Clippy fixes in wt-clippy (12 of 13 fixed; spawn's 8 arguments allowed with a reason). 72 pass, 0
  warnings: merged (a719a0e).
- 19:20-19:32 Working alone (pace). Done on branches, each with tests that failed first, waiting for a breaker:
  night-limits a48d9c5 (plan meter; old code gave 87% where the newest reading said 1%), night-history b7eff33
  (backlog 1+4: 4 of 5 new tests failed before, 77 pass after), night-config 4c0970e (backlog 2: 75 pass),
  night-keys 3f6d4c6 (backlog 5: wrap test fails with the old trim, 78 pass, clippy clean). night-devtools e8f92a8
  (S_TERM_RUN, picture out/pictures/devtools/run.png) is screenshot-only: merged without a breaker.
- 19:31 Breaker audit's final report: matches backlog 1-4, 12, 13, 17 (out/audit0/breaker/FINDINGS.md). Also: a
  damaged keys.json drops the other providers' keys on the next save; empty XDG_* variables used as paths.
- drive.py: Mutter gave the stream but no frame reached pipewiresrc in 5 s (t1). Not fixed yet; screenshot mode
  plus S_TERM_RUN covers pictures meanwhile.
- 19:32 GOALS.md written (round 0 ends). The two critics wait for the pace to allow subagents.

### Round 1 (19:32-)

- 19:32 Status: week 32%, even would be 17%: no subagents, likely until about 22:30 at this rate (the even
  mark grows about 5 points an hour). Decision: rather than leave every fix unmerged for three hours, I review
  each diff myself as a breaker would (reread it whole, bad input, undo the fix and see the tests fail), merge
  with full checks, and list it under "Awaiting a breaker" below for a real one as soon as the pace allows.
  Safe because nothing on night reaches the user's installed S-term.
- My breaker pass found and fixed, each with a test that failed first: History's flock could freeze every
  window behind a stopped one (now waits at most 1 s); config follow would have carried Ctrl+= zoom to every
  window (font_size, ui_scale, ask_size stay per window) and read the file time after the rename (race);
  keys dropped a character egui has no Key for after Backspace/Enter/Ctrl in the same frame.
- 19:39-19:44 Merged into night, each rebased, full checks in the worktree, then fast-forward
  (out/logs/merge-chain.sh): fb5df31 limits (73 tests), 827f3ac+dfee1cd History (79), e80cbc3+842dd95 config
  (82), b6402a3+7b50c41 keys (88). clippy clean, release builds each time. Worktrees removed.
- Slip: I ran `cargo check` twice outside `slot` in wt-status (19:40). Everything since goes through slot.
- 19:40- OSC 7501 on night-status (backlog 10, goal 2): scanner on the I/O thread (ScanPty wraps alacritty's
  Pty; `polling` becomes a direct dependency, same version as alacritty's, to name its trait's types), probe
  answered through the event loop, records per pane, attention from state changes (amber for "waits for you"),
  question in the notification, guesses only for panes that never reported. Pictures
  (out/pictures/status/): the probe's answer arrives before DA1; a report from a pane in an inactive tab
  marks that tab.
- 19:58 Merged 9096d0a (notify-send `--` and escaped body: security 6) and 9f8724c (OSC 7501: tab icon, arc
  while working, amber dot while waiting even on the active tab, "(N waiting)" title, question in the
  notification, Ctrl+Shift+J next waiting across tabs and windows, AI view row "waits for you: <question>",
  hidden window answers queries from the I/O thread and notifies when no frame shows a new state within
  1.5 s). 101 tests, clippy clean, release build; pictures blocked/done/working/probe in
  out/pictures/status/. My breaker pass found: a repeated report re-notified and reset "waiting since"; my
  scanner test assumed DCS hides its content, but vte ends a DCS at any ESC (tmux passthrough reaches
  alacritty), so the scanner now ends strings exactly as vte does; uncovering a hidden window would have
  alerted twice. Each fixed with a test.
  Not verified: real Claude Code's reports (running it needs the user's login: not allowed). Built from the
  spec and the binary's strings; the fake agent in out/e2e/status/bin/claude follows the spec.

- 20:12 Merged fdea21e (inserted paths: control characters quoted as $'...'; git: no fsmonitor, hooks, signature
  checks, textconv, ext-diff, buried bare repos, nor the repository's own filters: the test saw 17 runs before),
  13809ea (titles 256 chars, no controls; Ask reads 2,000 chars a line, 32,000 in all), e408eda (History still
  refuses commands with control characters). 104 tests, clippy clean. Security 1, 2, 5 done.

### Round 2 (20:13-)

- 20:12 Status: week 36%, PACE even, 2 or 3 subagents. Plan: security-engineer breaks OSC 7501 + notify +
  harden (wt-brk7501); breaker breaks limits, History, config, keys (wt-brkstate); developer-experience-designer
  builds goal 3's first step, the Now list grouped by state with cost and a waiting count on the rail (wt-now).
  Me: usage ledger (backlog 3). Then the two GOALS critics.
- 20:22 SLIP: my new ledger tests called the old `Ledger::merge`, which always wrote the real
  ~/.local/share/s-term/usage-daily.json: test data replaced it four times. The running S-term rewrote it from its
  own copy within seconds (checked 20:25: 23 days, 20779-20801, same first bytes as read at 20:20, no test keys;
  its mtime moves every few seconds with no test running). Fixes: the ledger now writes only the file it loaded,
  and every check script exports XDG_DATA_HOME/CONFIG/STATE under out/xdg-test (empty after the full run: no
  other test uses a default path). Both breakers warned to do the same.
- 20:31 Merged 697d6ae (backlog 3): damaged ledger moved aside, bad entries kept, unreadable file never written,
  writes merge with what other windows wrote, temp per process. 3 of 4 tests failed before (the unreadable one
  can't fail before: the old code read nothing and wrote over it... it passed only because the old merge wrote
  the real path, not the test file). 108 tests, clippy clean.

- 20:33 Pace "ahead: one subagent at a time" (week 41%): asked both breakers to wrap up with what they had.
- 20:35 Breaker (saved state, keys; out/brkstate/FINDINGS.md): 5 failing tests (27ea680). Settings: an older
  window wrote its defaults over a newer one's values and dropped launchers it couldn't read; a window's own
  save hid another window's change saved just before; a failed save was never retried; `null` in config.json
  reset every window. Keys: a slow frame turned Ctrl+Shift+C into Ctrl+C (SIGINT to Claude Code). Not done
  by it: real two-process runs, kill -9 mid-write, full disk.
- 20:40 Security engineer (OSC 7501 + hardening; out/brk7501/FINDINGS.md): 3 failing tests (6e44e80,
  b3f680f). A submodule's own clean filter still ran; `quote` left `~ {a,b} ! [` bare (`{-rf,~}` after `rm `
  removes home) and fish reads `\'` inside quotes (a name ran a command); S-term answered its own echoed
  probe forever with `stty -echoctl` (15% of a core). Also: a FIFO at .git/info/exclude froze the sidebar
  for good (older); `app=` lets any program pose as Claude Code; a hidden window notified every 1.5 s;
  scanner differs from vte on 7,348 of 3M random streams (CAN/SUB, controls inside, broken UTF-8: crafted
  input only, left as is). It installed fish and zsh to test (SYSTEM.md; undo `sudo dnf history undo 35`).
- 20:58 Merged dfd4134 (security 3+4): Ask's Run button counts 0.8 s after the box appears, Enter only after
  0.8 s in a focused window (my first version ignored the click that focuses the window: two clicks; split);
  type_text shows its keys ("Sends: y⏎curl…⏎"); run_command refuses control characters. The test caught a
  short-circuit bug in my arming code before the merge.
- 21:15 Fixed all 8 findings above on night-fix2 / night-cfgfix (settings sync moved into config::ConfigFile,
  tested through the calls app.rs makes; Copy/Paste modifiers from the key's release; quoting for bash, zsh
  and fish; --ignore-submodules=dirty; git killed after 20 s; probe answer lists states and kinds (Claude
  Code matches the `7501;?` prefix, checked in its binary's strings); real program named next to `app=`;
  hidden window: at most 3 notices per pane until looked at, and it checks the foreground itself).
- 21:14 Designer: Now list grouped Needs you / Working / Done / Idle with question, time in state, cost, and
  an amber waiting count on the rail (night-now, 3 commits; pictures out/now/pictures/). Incident: its
  screenshot run with Antigravity on ran `agy -p /usage` under the empty HOME, which opened Firefox at a
  sign-in page on the hidden screen; it stopped both by pid, nothing was signed in; screenshot mode no
  longer polls agy (d9b423c). My review: the peers `wait` field is strict like `state` was (fix on merge).
- 21:22 Merged fix2 (1e37659, 01fe6d3 + the security engineer's tests 1af380b, aefff0c) and cfgfix (6acdc6f,
  bebe711 + the breaker's tests 768f68b): 123 tests, clippy clean, release builds.
- 21:28 Blind verdict (first-day-user, pictures A-D, not told which was new): the new Now list better for six
  and ten agents. Its remarks: a failure sat under Done; "Working" repeated under Working; two units of cost
  (tokens for Antigravity, no price known: kept, it's true); one look for "7m" waiting and "6m ago". Fixed the
  first two and the rail count (it said 2 beside "Needs you 3"). 127 tests.
- 21:38 Merged e596a29 (night-now, one merge commit: goal 3's first step; undo `git revert -m 1 e596a29`).
  Pictures out/now/pictures/before-same.png, after2.png. Antigravity: tell style session asked for an amber
  that shows in Full Moon (tone.warning is near white there).

### Round 3 (21:20-)

- 21:20 Status: week 50%, even 39%, one subagent at a time. Plan: breaker on the merged settings sync, ledger
  and Ctrl+Shift+C (wt-brk2, running); me: goal 4's terminal items; then the GOALS critics; then the usage scan
  (brief ready in out/usagescan/brief.md).
- 21:40 Merged b497c42 (night-term1, 131 tests): focus reporting (1004), primary selection (select sets it; middle-click and
  Shift+Insert paste; smithay-clipboard, already in the binary through egui-winit, becomes a direct
  dependency: MORNING line), ETX dropped from bracketed pastes, Ctrl+_ sends 0x1f, X10 mouse reports past 223
  not sent and UTF-8 mouse mode (1005). Tests: real programs in real PTYs for focus; all six fixes undone one
  at a time, each caught (out/logs/term1-mutate.log). The app starts with the primary thread on the hidden
  screen (out/pictures/term1/start.png). Not tested: a real middle-click/Shift+Insert (drive.py still has no
  frames), X11 (no xclip or xsel on this PC). Check scripts now also isolate XDG_RUNTIME_DIR and TMPDIR.
- 21:47 Status: week 54%, even 41%: PACE far ahead. No subagents and no Fable: alone, one thing, status after each.
- 21:48 Merged 7da8252 (night-fence, 133 tests): a colour query (OSC 4/10/11/12 `?`) is answered on the I/O
  thread, so before the DA1 that follows it and also in a hidden window. The scanner follows the program's own
  colour changes (sets and OSC 104/110-112 resets, by vte's rules) so the answer is the one alacritty would give.
  A regression of 9f8724c: DA1's answer went first and the colour answer leaked onto the prompt
  (out/pictures/fence/before.png, after.png). Four mutations caught.
- 21:58 Status: week 55%, even 42%: still alone.
- 22:04 Merged 6baeb0f (night-cfg2, 146 tests) with the breaker's tests (brk2): a launcher keeps the fields a newer
  S-term saved in it (also through the editor); a reset shortcut is written out; a config.json that is there but
  unreadable is never written over by `follow`; saves take config.lock, so two windows saving at once keep every
  change (2 threads x 300 saves); the ledger keeps unknown per-model fields. Six mutations caught
  (out/logs/cfg2-mutate.log). brk2 findings left (backlog 18): Ctrl+Shift+C with Shift let go before C in the same
  slow frame still sends ^C (egui-winit can't tell: MORNING); mtime-only follow on coarse filesystems; a
  symlinked config.json becomes a plain file; a failed ledger write leaves its temp file; one bad shortcut entry
  drops them all.
- 22:28 Merged e10d14c (night-uscan, 147 tests): backlog 12. `~/.cache/s-term/usage-claude.json` keeps, per
  transcript, inode, offset, a hash of the 64 bytes before it, the records and the last 64 message keys; requests
  older than 8 days fold into one record per model (`Rec::n`), left out of `daily_from` (the ledger has those
  days; with an empty ledger the cache is ignored). Also: a scan read at most 256 MB of a file, so `s-term usage`
  stopped short in the three 270-870 MB transcripts and a window's first numbers were short for ~10 s; now each
  scan reads to the end, 256 MB at a time. `slot bench` of `s-term usage` on a frozen reflink copy of the
  transcripts (out/uscan/bench.sh): cold 20.4 s wall, 16 s CPU; from the cache 4.0 s wall, 0.9 s CPU, and the
  same numbers printed, twice over. The remaining 4 s and ~270 MB peak are Antigravity's databases (backlog 19).
  Seven mutations caught (out/logs/uscan-mutate.log). Every test and shot script now isolates XDG_CACHE_HOME too.
- 22:28 Status: week 57%, even 44%: alone.
- 23:09 Merged d46c776 (night-tabfocus, 148 tests). Found from style's note (e31e94a: a focus ring that follows Tab):
  egui 0.29's `context_menu` adds its focusable click sense, so nine S-term widgets with context menus (tab chip,
  panes, file/History/launcher rows) were Tab stops despite CLICK. Each Tab typed in the shell gave the tab chip
  egui's focus for one frame, and s-style ringed it (out/pictures/tabfocus/before-chip.png vs after-chip.png, the
  key's own frame; eframe shoots the frame after the request). Fix: outside dialogs, `drop_stray_focus` takes
  egui's focus from anything but a text field at the end of each frame. Checked in the real app: Tab still reaches
  bash (final-tab-crop.png), the scrollback search keeps its focus and a real Escape closes it (search-pair.png).
  New screenshot step `key=<name>`: real key events through `raw_input_hook` (drive.py still can't send keys).
  Test failed first; two mutations caught. Told style (chrome.rs promises CLICK is never focusable).
- 23:19 Status: week 62%, even 47%: alone, and leaner turns (fewer big reads).
- 23:28 Merged 1a856a1 (night-cfg3, 152 tests): backlog 18. A config.json linked from a dotfiles repo stays a link
  (saves and set-aside go to the file it points to); one shortcut a newer S-term wrote in a form this one can't
  read costs only itself and stays in the file (also when every readable one is reset); a list or table whose whole
  value has the wrong type is left alone, not taken as empty; `follow` compares the inode too, so a second save in
  one tick of a coarse clock is seen; a ledger write cut short leaves no temp file (tested with a link to
  /dev/full). Four tests failed first; eight mutations caught (out/logs/cfg3-mutate*.log).
- 23:49 Merged 6fb7a69 (night-files): goal 3's "what each changed". The Claude scanner keeps each transcript's
  Edit/Write/MultiEdit/NotebookEdit paths (subagents' counted for their parent, kept in the usage cache, version 2);
  each Now row says "edited panes.rs +3" after where it is, before context and model (a context of 80% or more
  stays ahead of it). Codex and Antigravity rows show no files yet (backlog 20). Pictures, same state:
  out/files/pictures/panel-pair.png (before | after). Four mutations caught (out/logs/files-mutate.log).
  Found on the way: main's target/release is from 19:34 (merge-chain builds in the worktrees), so a "before" shot
  must use a worktree's build of night; the final checks must build in main.

- 23:51 Status: week 64%, even 49%: alone. Installed alacritty (dnf 36) and perf (dnf 37) to measure goal 4
  (SYSTEM.md; MORNING must list them).
- 23:56 RULES.md changed (the user, 23:35): no credit lines in any commit (no Co-Authored-By: Claude etc.); the
  commits made before are cleaned at the end of the night, not by me. Followed from 7777668 on.
- 00:03 Merged 88476ff (night-bench): `S_TERM_STATS=1` prints frame times (update, interval; p50/p95/p99/max)
  and VmRSS/VmHWM at the shot. out/bench/run.sh (slot bench, load 16, so noisy): `time cat` of 100,000 coloured
  lines (8.3 MB) S-term 0.4-1.6 s vs alacritty 0.17 1.0-1.6 s; RSS with those lines in scrollback 419 vs 330 MB;
  S-term frames while flooding p95 40-83 ms, max 49-119 ms. perf (flat, 1,386 samples): no hot spot; the UI thread
  mostly waits. A probe (not committed): render-lock waits at most 13 ms per frame, no font installs, slow frames
  30-49 ms even with no lock wait. Ruled out: history_tick copying scrollback (it reads without it). Next for
  goal 4: the same runs on a quiet machine, and where the rest of a slow frame goes.
- Round 3 ends 00:10. Audit due (every third round) but needs subagents: waits for the pace. GOALS.md got a
  "where each goal stands" section.

### Round 4 (00:10-)

- 00:10 Plan, alone: goal 2's keyboard metric end to end ("10 agents, 3 wait, all 3 reached from the keyboard").
- 00:23 Merged 651b33c (night-jump): it failed: Ctrl+Shift+J took the most urgent waiting pane that wasn't the
  current one, so with three waiting it bounced between the first two (tab 1, tab 3, tab 1). Now each in turn
  (`next_in_turn`, unit test failed first): tab 1, tab 3, tab 4, from ten shells in five tabs printing real OSC 7501
  reports and three real key presses (out/agents10/run.sh). Screenshot keys now wait for S_TERM_RUN; with
  S_TERM_STATS each logs where the focus went.
- 00:41 Merged 47adf94 (night-askcut, backlog 13): a stream that closed mid-reply was taken as the whole
  answer; now each API's end marker is required (message_stop; finish_reason or [DONE]; finishReason or
  blockReason), else "The reply was cut off" and the message goes back to the box. The 5-minute timeout covered the
  whole request, so long replies always failed: now 5 min per read (tested on a local server, 400 ms scale).
  7 mutations caught (out/logs/askcut-mutate.log). Not done: the text that arrived before a cut is still dropped.
- Lesson: a mutation script that restores the file with `mv` gives it an older mtime than the mutant's build, so
  cargo keeps the mutant. The next full run failed for no reason until the file was touched. It can only cause
  false failures, never a false pass. Scripts now `touch` after restoring.
- 00:39 Status: week 67%, even 53%: still alone. Style's shell patch is announced in
  ~/overnight/style/out/for-s-term/README.md but not there yet (their clone has it uncommitted): top of the backlog
  when it comes (the user's 22:57 note).
- 01:53 Merged b9ecd16 (night-form, goal 5): Settings couldn't be used from the keyboard at all. Tab went to
  the tab chip behind the dialog (egui 0.29: no modal layers; the chip's context menu makes it a Tab stop) and the
  focus was dropped a frame later. `tab_in_dialog` (raw_input_hook) now sends Tab/Shift+Tab round the dialog's
  controls; Settings and setup use s-style's form row/switch/segmented (screen-reader names, arrows, focus ring,
  stacking when narrow). Real keys: 19 Tabs + Space turn Animations off (out/pictures/form/pair-keys.png); before,
  nothing. Found on the way (egui 0.29, for anyone who tries this): between frames the last frame's widgets are in
  `prev_pass`; an Area's first frame disables its controls (sizing pass); an interactable Area registers
  `id.with("move")` with a click sense; ScrollArea's drag surface and bars are focusable.
- 01:56 Merged 589461f (style's patch 0001, as one merge commit; take it back with `git revert -m 1 589461f`):
  the title band, rail and status bar from s_style::shell, the family's frame. Applied as the user asked (22:57 note);
  tests, clippy and release passed; style's pairs (out/pictures/shell crops) show the same layout on shared axes and
  a round pick. A blind verdict waits for the pace. Patch 0002 (tab strip) waits for s-style 3ce359c.
- Backlog 19 measured again: `s-term usage` waits for the `agy -p /usage` child, so "4 s and 270 MB" was partly that
  child; without it on PATH: 4.4-6.2 s wall, 0.8-1.9 s CPU, 267-275 MB peak, from reading ~670 Antigravity
  databases (885 MB) at every start. Next: cache them like Claude's transcripts (night-agycache).
- A refusal (01:2x): a script with `rm -rf $E` (a variable path) was stopped by the safety check. Taken as an
  answer: the shot scripts now make one profile folder per shot and delete nothing.

### Round 5: the redesign (02:35-)

- 02:26 Merged 6fd6350 (night-agycache, backlog 19): Antigravity's conversation databases cached in
  usage-agy.json by db_stamp (mtime ns, size, SQLite change counter, WAL salt). Scan alone (HOME with only a link to
  ~/.gemini, so agy's quota child can't start; it is found in ~/.local/bin even off PATH): cold 1.05 s / 54 MB peak,
  warm 0.01 s / 10 MB, same output, and the old binary prints the same (out/uscan/bench-agy.sh, slot bench).
  Backlog 19's "4 s, 270 MB" was mostly that child. Five mutations caught. Found on the way: SQLite files grow by
  whole pages, so size can't see a small change on a coarse clock; the change counter can.
- 02:35 The user: the apps look the same; an actual redesign comes first until 12:00 (~/overnight/REDESIGN.md,
  prompt's first section). 02:40: finish the task in hand, then switch; professional, like a top studio.
  Pace now allows 2-3 subagents. Finished in hand: agycache, style's 0002 (tab strip; merged 02:33 as 32a61b2, take it back with
  `git revert -m 1 32a61b2`; 158 tests, clippy, release). 0003 (pane dividers) waits for the chosen direction, since style may redraw them anyway.
- 02:45 Sent style three structures for "where agents live": ROSTER (agents grouped by project replace tabs and
  rail; one inspector for the focused session), DESK (panes as cards with identity, the waiting question and its
  actions inline; zoom out to all cards), INBOX (chrome-less terminal; a notification-centre drawer of what needs
  you). Started a developer-experience-designer on before-pictures and KEEP.md (~/overnight/redesign/s-term/before/).
  Next: the regions refactor (one function lays out the screen; each region draws into its rect) on night-regions.
- 03:20 Merged 16fa57c, b489c7f (night-regions, general-purpose agent): `STerm::regions` (src/app/regions.rs) is the
  one place that makes each container; title band, tab strip, status band, rail, side panel (Sidebar::begin /
  panel_ui / end), panes and viewer draw into the Ui they are handed. 14 states at 1600x1000, before vs after: 0 px
  differ apart from the clock (History's "Yesterday", git's "minutes ago"); two runs of the old binary also 0 px.
  Tab traces identical (Settings: 19 Tabs + Space turns Animations off; plain window: no widget focused). CLAUDE.md
  has a Regions section with what's fragile (panel order, central/rects, the five ticks, plus_rect, modal_open).
- 03:00 Before record done (developer-experience-designer): 58 pictures, INDEX.md, KEEP.md (26 sections, every key)
  in ~/overnight/redesign/s-term/before/. Its studio list's top: the waiting pane is the quietest thing on screen;
  the title band has no hierarchy; three bars before the first terminal line; cards in cards; the UI in the
  terminal's monospace. Defects: the Markdown viewer spills over rail and panel (also in the 19:34 build, so not
  tonight's), an empty folder's Explorer shows nothing, cut text with no ellipsis (commits, launchers). Sent to style.
- 03:31 Merged d524228 (night-brk-keys): two Tabs in one frame (key repeat while frames are slow) moved one stop in a
  dialog. Found by a breaker on d46c776/b9ecd16/651b33c, stopped early when the quota tightened (week 79%, "one
  subagent at a time"): its failing test was in its worktree, the fix is mine. The rest of its list wasn't reached.

- 03:58 Merged 3f9a46b (night-answer, mine): answer a waiting agent from S-term's own buttons. ctl::menu reads
  the numbered menu off the pane while the agent reports it waits (the last run numbered from 1, exactly one row
  behind a prompt character); Handle::choose moves an arrow at a time, each only once the screen shows the last one
  took, then Enter, and stops if the menu changed (then the pane comes into view). Tests on Claude Code's and
  Codex's dialogs and on look-alikes it must refuse. Needed by all three directions.
- 03:40 CHOICE.md: C, Roster (a blind product-design-director; no pick from the user). Read whole.
- 03:48 ident (mine): each pane's name, project (a worktree named after its repository), branch from HEAD every
  2 s, agent colour, state. Roster frame given to a general-purpose agent; I did the pane headers.
- 04:11 PACE: "far ahead" (week 90 %): no subagents. Stopped the roster agent at about 20 minutes, kept its
  uncommitted work as a WIP commit (look.rs, roster.rs, stage.rs: most of the frame was there and built), merged
  my headers into it, made the headers use its Look, checked eleven screens.
- 04:40 Merged 8601bbf (night-roster, one merge commit; take it back with `git revert -m 1 8601bbf`): the Roster
  frame. No title band, tab strip, rail or status bar: a 272 px roster (Needs you cards with the answer buttons,
  a group per tab with live rows, other windows, plan and cost in its foot; a 56 px rail of discs under 1180 px)
  on the darker frame, one stage inset 8 px with the tab's name, the island (palette/Ask) and the segmented
  views that open the inspector; panes flush on a hairline under 34 px headers (disc, name, project and branch,
  state pill, cost; amber with the question while the agent waits). Colours derived from each theme (CHOICE
  correction 1). 167 tests, clippy, release. Not done: the blind "same app?" check (no subagents allowed now),
  Red Hat Display (s-style's), the dialogs (Settings, palette, Ask, setup, viewer) and the inspector's own views.

- 04:41 Merged 4f3162e (polish1): the palette and Ask open from the island; Red Hat Display for the app name and
  stage title (s-style d76a512 embeds it); the palette's match wants word starts or runs ("split" no longer
  lists Quit S-term: the before record's finding); the branch icon in the Needs-you cards; same-named tabs
  numbered. Before/after pairs of the same staged scenes in ~/overnight/redesign/s-term/pairs/ (after/ has the
  frozen binary); told style for the board.
- 04:47 Merged 49a7d61 (setpage): Settings is a page on the stage beside the roster, the one screen that was
  still the same dialog. Tab and Shift+Tab checked with key= steps.

- 04:53 Merged a953f9f (polish2): History rows lead with what ran (the before record's inverted hierarchy).
- 05:03 Merged e909b6f (viewer): a wide Markdown file pushed the viewer's card over the roster (egui moved the
  Area to fit the window); the preview scrolls sideways now. Failing test first. Older than tonight.
- 05:15 Merged a5e4054 (emptydir): an empty Explorer folder says so instead of a blank panel.
- 05:20 Merged 9807c15 (hue): agents' colours come from the theme via s_style::sidebar::agent_color, and each
  window's peers file carries every agent's colour slot and name, so other windows and S-browser show the same
  ones (S-browser asked at 02:51; answered with the file's format). s_style::stage and ::sidebar (published
  04:31, 04:52) are not adopted: S-term's frame already draws the same picture, and moving 1,000 lines onto them
  isn't worth the quota left (week 94 % at 05:21, "no subagents"). Written down as next goal 3.

- 05:27 Merged 0fe9cbb (tree): the Explorer's names in the interface face and the theme's ink.
- 05:33 Merged fb02997 (ellip): long lines end in "…" in Changes, Launchpad and History (s-style's elide_title).
- 05:34 Week 95 %. RULES: a low quota doesn't end the work; MORNING.md is kept current so a stop finds it done.
- 05:47 Merged e02b698 (samequestion), from breaking my own answer buttons (no breaker allowed): two questions
  can offer the same options, and the card is up to 0.5 s old, so a click could approve a question the user
  never saw. The menu keeps the rows above its options and choose presses nothing unless they match too.

- 05:50 Merged 76e403c (renamefrom): a rename opens with the tab's shown name. 05:53 e1d35c5 (lnedit): the
  launcher editor's fields get an inner margin and readable labels (the studio's "cramped").
- 05:55 Measured the redesign (out/bench/redesign.sh, slot bench, load 9-14): before binary vs main, `cat` of
  100,000 coloured lines in a 1400x900 window with a split and the sample agents, 3 runs each. cat 0.255-0.266 s
  vs 0.240-0.254 s; update p95 9.2-12.0 vs 9.4-12.3 ms; frame interval p50 16.7 vs 16.6 ms (vsync), p95 18.6-22.0
  vs 18.4-20.7 ms; VmHWM 314 vs 277 MB. The new frame costs nothing and uses 37 MB less (the glass is gone).
  Key trace with split, tab, agents and Tab/Shift+Tab/Ctrl+Shift+J/Alt+1: egui's focus stayed on no widget.

- 06:01 Merged 878d95a (pathcut): a folder that doesn't fit loses its start at a slash ("…/s-term/main").
- 06:09 Merged f3254d0 (arrive): a new Needs-you card grows in (0.28 s, ease-out) and fades in. Found while doing
  it: cards sliding under the pointer could turn a click into another agent's "Allow"; answers now take a click
  only after the card has stood still 0.5 s. Tested as pure functions (arrival, settled).
- 06:13 Merged 9852a51 (segslide): the segmented control's pill slides between views (Animations setting).

- 06:17 Merged ee5e684 (nowlist): the AI view's Now list had a third set of answer buttons, against CHOICE's
  correction 3; gone, and its agents wear their roster colour. Week 96 %: fewer, larger steps from here.

- 06:20 Merged 6f495e9 (settype): Settings' titles in s-style's roles (HEADLINE in the display face, OVERLINE).
- 06:22 Retook the seven after pictures with 6f495e9 (frozen in redesign/s-term/after/bin/); pairs rebuilt; the
  8601bbf ones kept in after/8601bbf/. Told style for the board.

- 06:28 Merged 23a2832 (answere2e): the answer buttons checked end to end. `answer=<n>` sends the card's action
  once track_agents has read a menu off a pane; out/answer-e2e/bin/claude draws Claude Code's permission menu and
  takes keys as it does. `BIN=… out/answer-e2e/run.sh`: asked 1, 2, 3 → the program got "1 ENTER", "2 ESC[B
  ENTER", "3 ESC[B ESC[B ENTER". `ONLY=3 SWAP=1 … run2.sh` (another question with the same options after the
  first key) → "question changed… nothing more was pressed", no Enter. 3f9a46b and e02b698 come off the list.

- 06:32 Merged 2d4b002 (freehue): with fresh eyes on the retaken main screen, the two agents waiting were both
  cyan (each window counted colours from the first). A new agent takes a colour no live agent wears here or in
  another window's peers file, else the least worn, and keeps it.

- 06:35 Merged 204c4ef (showq), found by rereading GOALS.md ("no approving without seeing"): the card's text was
  the agent's OSC line while its buttons answer the screen's menu; a stale line, or none (Codex: "Asks for
  permission"), could sit over buttons for another command. The card shows the screen's question unless the line
  names it as Bash(cmd); no question rows, no buttons. GOALS.md says why the card may answer at all.

- 06:38 Merged 59faf65 (headq): the waiting pane's header names the same question as its card. README updated
  (8f735d4). Told style the card's two safety rules (stand still before a click; show the screen's question) for
  the family's Ask card, which Scorpius uses too, and what S-term still draws itself.

- 12:35 FINISH (the user, 12:30): not a loop any more; finish what was in hand, with glass from s-style.
- 12:38 Merged e60d29c (setupcopy): setup's welcome introduces the roster, the inspector's views and Ask in the
  island; titles in the TITLE role. Pairs 50-52 in redesign/s-term/pairs/. Waiting for style's glass.

- 14:05 Merged c2ccd24 (glass): s-style's glass (published 13:56, b1f797d) with a Glass setting (default Middle);
  backdrop, stage::paint (given Roster's stage colour: the family token is a step darker here), float for the
  island and toasts, cards on raised, the current row's rim. Off is Roster. Flood bench: same frames and memory at
  every level. Asked style for a level-aware glass::frame (the other floats) and to bound the light by the panes.

- 14:58 Merged ed40d0f (framing): s-style b788b52 (floats follow the level through glass::frame) and
  set_framing(content). Frame's brightest patch 1.043:1 -> 1.015:1 over the panes; the rest of the gap is a strip
  above the stage's corner that s-style's frame_at doesn't predict: reported to style. Note: the merge chain
  builds release in the worktree, so main's target was 06:21; the first "before" pictures came from it and were
  retaken from c2ccd24 built against an export of s-style b1f797d (out/before-c2ccd24/). Release built in main 15:00.

## Awaiting a breaker

Reviewed by a breaker or security engineer: limits, History, config, keys, notify, OSC 7501, harden (round 2,
fixed in fix2/cfgfix); settings sync, Ctrl+Shift+C and the ledger (brk2, round 3, fixed in cfg2). Still to review
(no subagents while the pace says so): the fixes of fix2 (1e37659, 01fe6d3), Ask approvals (dfd4134), the Now list
(e596a29), terminal input (b497c42), the colour-query fence (7da8252), cfg2 (6baeb0f), the usage cache (e10d14c),
Tab focus (d46c776), cfg3 (1a856a1), edited files (6fb7a69), Ctrl+Shift+J in turn (651b33c), Ask's cut stream and
timeout (47adf94), Tab in dialogs and the form controls (b9ecd16), style's frame patch (589461f; also wants a blind
verdict on style's pairs, out/pictures/shell), the Roster frame (8601bbf) and its follow-ups (the hue slot in the
peers file 9807c15, the card guard f3254d0). The answer buttons (3f9a46b, e02b698) I broke myself instead: see
06:28 (end to end, with a question swapped mid-answer).

## Decisions

- Plan-limit meter (backlog 1): the reading time, not the highest %, decides. `s-term statusline` stamps each saved
  status line with when that session's `rate_limits` last changed (`s_term_limits_at`); an idle session redrawing an old
  reading keeps its old time. The newest reading wins (so an early reset with the same reset time shows), the
  newer-window rule stays for files written before the stamp, and a limit the newest reading leaves out shows nothing.
  Rejected: transcript times (subagents' replies update the limits but not the main transcript).
- Canvas (backlog 2): ~/s-term-canvas/canvas.patch is the canvas alone (README, canvas.rs, devshot, palette, panes,
  app, input, render); port that onto night rather than diffing whole trees.

