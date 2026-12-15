# GOALS.md

What tonight's work is for. It leads over the prompt's lists and is revised at every audit (see NIGHT.md for the log).

## Who uses S-term, and for what

One developer on Fedora/GNOME Wayland, all day. Scenes:

- **Morning.** S-term offers yesterday's session; three tabs come back, two with Claude Code resuming its conversation.
  The plan meter says how much of the week is left, which decides how hard to push today.
- **Mid-morning, five agents.** Claude Code in four panes over two tabs and two repos, Codex or Antigravity in a fifth.
  While one works they read another's diff. One stops to ask "Allow Bash(cargo test)?" in a background tab and waits for
  nothing until they notice. Another finishes; a third runs out of context.
- **Afternoon.** A build floods a pane with 50,000 lines while an agent types in the next one: keys must not lag, the
  window must not freeze, search must find the first error.
- **Evening.** A tab closed by mistake comes back; the Launchpad starts the dev server; agents in two windows message
  each other. Two windows, a crash or a full disk must not cost them their History or their settings.

## The best version

The terminal someone with ten agents running would choose over Ghostty, Warp, kitty and Zed: as correct and quick as
the best plain terminal, and the one that tells them, from anywhere, even while it is hidden, which agent needs them now
and for what, what each one did and cost, and that never loses their place, their text or their settings.

## Goals, in order

1. **Nothing lost, nothing wrong, nothing hostile gets through.** Saved state (History, sessions, settings, usage
   ledger) survives two windows, crashes, damaged files and values from a newer version; keys reach the shell as in
   alacritty; text from a program can't run a command or approve one. *Reached when:* every round-0 audit finding of
   that kind is fixed with a test that failed first, and a fresh breaker and security engineer find no new one.
2. **Know who needs you, from anywhere.** Each agent pane has a state that tells *waits for you* (and for what) from
   *done*: from the Program Status Protocol (OSC 7501, which Claude Code and Antigravity already speak and probe for),
   with today's title and output heuristics as the fallback. It shows on the tab (split tabs too), the pane, the rail
   and the OS window title; a desktop notification carries the question and the folder, also while the window is
   hidden; one key goes to the next pane that waits, across tabs and windows. *Reached when:* recorded streams give 0
   missed and 0 false "waits for you"; a report in an unfocused pane shows on its tab within 0.5 s; a minimised window
   notifies within 2 s; with 10 agents of which 3 wait, all 3 are reached from the keyboard alone in under 20 s.
3. **What each agent did and cost.** The AI view's Now list grouped by state (needs you, working, done, idle), each row
   with its question or last message, elapsed time, cost at API prices and the files it changed (from its transcript,
   so two agents in one repo differ). *Reached when:* one picture answers "which works, which waits and for what, which
   is done, what each changed and what it cost" for six agents, with no tooltip.
4. **As right and as fast as the best.** vttest and esctest pass where alacritty passes; focus reporting, middle-click
   and Shift+Insert paste; a hidden window still answers the programs' queries. Measured with `slot bench` beside
   alacritty: key-to-screen latency, frame time while a pane floods, idle CPU with 20 panes, memory with 100,000 lines
   of scrollback, start-up time (the usage scan reads 9 GB today). *Reached when:* each number is written down and none
   is worse than alacritty's by more than a frame, or the reason is.
5. **One design.** Every panel, menu, dialog and setting on s-style's components as they arrive: same spacing, states,
   motion and keys; one meaning per colour (green means four things today). *Reached when:* the designer's walk-through
   list is closed and a fresh expert, shown before and after pictures without knowing which is which, picks the new.
6. **Features people switch for**, chosen after putting S-term beside the field: candidates are a keyboard mode for
   scrollback, command blocks with their output, search across every pane's scrollback, layouts saved per project.
   *Reached when:* each chosen feature is driven end to end with real keys on the hidden screen and documented.
7. **The canvas** on `night-canvas`, unmerged, for the user to decide: brought up to date, tested, with pictures, and
   showing each pane's agent state so it is mission control's overview rather than a separate toy.

## Where each goal stands (Tue 00:10; NIGHT.md has the evidence)

1. Every round-0 finding of the kind is fixed with a test that failed first, and the breaker's round-2 and round-3
   findings too, except the Ctrl+Shift+C order in one slow frame (egui-winit gives no way to tell). Not reached
   until a fresh breaker and security engineer review the last seven merges (the pace allows no subagents now).
2. OSC 7501 states on tab, pane, rail and window title; notifications from hidden windows; Ctrl+Shift+J. Not yet
   measured: the 0-missed stream test and the 20-second keyboard task.
3. Now list grouped by state with question, time and cost; edited files for Claude Code (not Codex or Antigravity
   yet). The blind verdict picked the new list; its remarks (two cost units, no time for idle) are open.
4. Focus reports, primary selection, colour answers before DA1 also when hidden, start-up scan 20 s to 4 s. First
   numbers beside alacritty 0.17 (noisy, machine at load 16): `cat` of 8.3 MB on a par, memory with 100,000 lines
   419 MB vs 330 MB, frames while flooding p95 40-83 ms. vttest and esctest not run.
5. Not started beyond s-style's tokens arriving by themselves.
6, 7. Not started.

## Where the redesign stands (Tue 06:35)

Built: the Roster frame (roster, stage, island, flush pane headers, the 56 px rail), Settings as a stage page, the
palette from the island, the inspector's views in interface type, Needs-you cards that grow in, the segmented
control that slides, agent colours from the theme that hold across windows. Measured: no cost in frame time, 37 MB
less memory. Not done: the blind "same app or new?" check (no subagents since 04:11), moving the frame onto
`s_style::stage` and `::sidebar`, the viewer's header and the Ask conversation in Roster's type.

## Change of course (Tue 02:35, the user)

Until 12:00 the redesign in ~/overnight/REDESIGN.md comes first: a new layout and structure, type, surfaces, navigation,
chrome and screen-level motion, so that someone who knows today's S-term sees a new and better app in one second
(checked blind on before/after pictures of the same screen). Goal 5 ("one design") becomes that, and grows: not
today's screens on s-style's components, but new screens. Goals 1-4 hold where something is broken; their open
steps wait. What stays: every feature and key, the terminal core, the tests.

## What changed against the prompt, and why

- **Reliability became goal 1.** The prompt says it comes first; the round-0 audit found that one unreadable value
  wiped History or every setting, that windows overwrote each other's settings, and six key-handling bugs. Security
  findings (a file name that runs a command when its path is inserted, git obeying a hostile repo's config) joined it.
- **The prompt's mission control is split into the signal (goal 2) and the overview (goal 3)**, and the signal comes
  first: today S-term can't tell "waits for you" from "done" for any tool, and no badge fixes that. The standard
  already exists and the agents on this PC speak it, so S-term implements it rather than inventing hooks.
- **"From any tab" became "from anywhere, even hidden":** detection ran only while the window drew, so the desktop
  notification, the case that matters most, could stay silent.
- **No approving from the list, then approving from the card (Tue 03:40):** answering a permission without seeing it
  is what `ctl.rs` refuses on purpose, so the Now list had no buttons. CHOICE.md (Roster, picked blind) puts Allow /
  Deny on the Needs-you card, and the redesign wins where they disagree, so they are there, on one condition: the
  user sees what they answer. The card shows the question the screen asks (the agent's own line only when it names
  the same command), the keys go only to that question (checked before each key, also against another question
  with the same options), only once the card has stood still, and nowhere else (the Now list's set is gone).
  Checked end to end against a stand-in that takes keys as Claude Code does. Agent-to-agent `send` still refuses.
- **Measured, not claimed:** each goal names its test; pictures come from the real app on a hidden screen, and key
  tests drive it with real input there (`out/tools/drive.py`).
- The two critics the rules ask for before settling this have not run yet: the quota pace allowed no subagents at
  the end of round 0. They run as soon as it does, and this page changes with what they say.
