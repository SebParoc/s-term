# S-term, the morning of Tuesday 15 December

Branch `night` in `~/overnight/s-term/main` (from tag `night-start`). Try it without installing: `~/overnight/bin/try s-term`.
This page is updated as the night goes on; the last update is at the bottom.

## 1. What's better

1. **A new app: Roster** (`8601bbf`, undo `git revert -m 1 8601bbf`). The tab strip, icon rail and status bar are gone. A
   roster down the left says who is in each pane: a **Needs you** card per waiting agent with its question and real
   **Allow / Deny / Always** buttons, a group per tab, plan and cost in its foot. One matte stage holds the panes flush
   under 34 px headers (colour disc, name, project ⎇ branch, state, cost); a waiting agent's header turns amber with its
   question. The island at the top is the command field. Under 1180 px the roster folds to a rail of discs.
   Before/after of the same scenes: `~/overnight/redesign/s-term/pairs/` (01 is the main screen). It costs no
   speed (frames while a pane floods: the same p50 and p95) and uses 37 MB less memory (277 vs 314 MB).
2. **Glass, your middle point** (`c2ccd24`, undo `git revert c2ccd24`): s-style's glass on the chrome, Roster's
   structure kept. The frame takes a soft light and grain, the stage's head band, the island and every float (the
   palette, Ask, search, setup, the restore offer: `ed40d0f`) are glass, and the current row catches the light.
   Panes and cards stay solid, and the cards' small text keeps 4.5:1. The frame's light is held to the terminals'
   darkness (`ed40d0f`): its brightest patch went from 1.043:1 lighter than the panes to 1.015:1.
   **Settings → Appearance → Glass**: Off (Roster exactly), A touch, Middle (the default), Rich. It costs no speed
   (flood bench: the same frame times and 277 MB at every strength). Pictures: `~/overnight/redesign/s-term/glass/`
   (`g1-01-off`, `-touch`, `-middle`, `-rich`; `g3-before/after-01` the frame, `-30` the palette, at Off and
   Middle), pairs `pairs/glass-01-main-session.jpg` and `pairs/glass2-01-middle.jpg`, `glass2-30-middle.jpg`.
3. **Answer an agent from S-term** (`3f9a46b`): the buttons read the agent's own menu off the screen and press the keys a
   person would, one at a time, checking each took; nothing is pressed if the question changed, even for another
   question with the same options (`e02b698`), nor while the card is still moving into place (`f3254d0`).
   The card always says the question its buttons answer, read off the screen (`204c4ef`). Checked end to end
   against a stand-in that takes keys as Claude Code does (`out/answer-e2e/run.sh`). `Ctrl+Shift+J` reaches every
   waiting agent in turn, across tabs (`651b33c`).
4. **Settings is a page on the stage** (`49a7d61`), and works from the keyboard: Tab goes round it, Space and Enter
   use its controls (`b9ecd16`, `d524228`). The palette opens from the island and no longer matches scattered letters
   (`4f3162e`).
5. **Ask S-term** no longer takes a cut-off reply for an answer, nor stops a long one at 5 minutes (`47adf94`).
6. **Faster AI usage**: a new window reads Claude's and Antigravity's history from a cache (`e10d14c`, `6fd6350`):
   Antigravity's scan went from 1.05 s / 54 MB to 0.01 s / 10 MB.
7. **Smaller things that were wrong**: a wide Markdown file pushed the viewer over the window (`e909b6f`), an empty
   folder showed a blank Explorer (`a5e4054`), long lines were cut mid-letter (`fb02997`), History named rows after
   the folder instead of what ran (`a953f9f`), and setup's welcome still described the old app (`e60d29c`, pictures:
   `~/overnight/redesign/s-term/pairs/50-setup-1-welcome.jpg` and 51, 52). Also: **settings shared between windows without losses**, terminal input fixes (focus reports, primary paste, colour
   queries in hidden windows), and hardening against hostile file names, repositories and program output (round 2).

## 2. For you to decide

- **Roster was picked by a blind design director at 03:40**, not by you (`~/overnight/redesign/CHOICE.md`). If you'd
  rather have another direction, the frame is one merge commit to revert.
- Two new crates came in through earlier rounds: `polling` and `smithay-clipboard` (see `NIGHT.md`).
- System changes outside `~/overnight` (dnf: alacritty, perf, fish, zsh for tests) are in `~/overnight/SYSTEM.md`.
- `night-canvas` stays unmerged, as the rules say. Style's patch 0003 (pane dividers) wasn't applied: Roster redrew them.

## 3. What to try first

- `~/overnight/bin/try s-term`, open three panes (`Ctrl+Shift+E`, `Ctrl+Shift+O`) and run `claude` in one: its row
  and header show what it does; ask it to run a command and answer from the **Needs you** card.
- `Ctrl+Shift+J` with two agents waiting; `Ctrl+Shift+P` (the island); `Ctrl+,` for Settings on the stage.
- Narrow the window under 1180 px: the roster becomes a rail.
- Settings → Appearance → Glass: flip between Off and Rich to see what the middle point sits between.

## 4. Final checks

At the last merge (`ed40d0f`, 14:58): 174 tests pass (2 ignored live API tests not run), clippy clean, release
builds; then `cargo build --release --locked` in main at `ed40d0f` (15:00).
Not tested: X11 (Wayland only), the live provider tests, a real login to Codex or Antigravity.

## 5. What didn't work

- The "same app or new?" blind check every 2 h couldn't run after 04:11: the quota left no room for subagents.
- The roster agent was stopped at 20 minutes for the same reason; its work was kept and finished by hand.
- Text that arrived before a cut-off Ask reply is still dropped.
- The frame is not quite at the terminals' darkness yet: a strip above the stage's top-left corner is 1.015:1
  lighter than the panes (Neon, Middle), where s-style's own model says it shouldn't be. Reported to style with the
  numbers (15:01); a fix there needs no change in S-term.

## 6. How the goals changed, and the next three

The night began on reliability and speed (goals 1-4 in `GOALS.md`); at 02:35 you asked for a real redesign, which
came first from then on. Next: (1) the inspector's views (Files, Changes, History, Launchpad) in Roster's rows and
type; (2) the Ask conversation and the viewer as stage pages; (3) move the frame onto `s_style::stage` and
`s_style::sidebar` as style publishes them, so the family shares it.

**Stopped at 06:40 by you (week 97 %), finished from 12:35.** Done since: setup's welcome (`e60d29c`), glass
(`c2ccd24`), the floats' glass and the frame held to the terminals (`ed40d0f`). Not started, since the finish takes
only what was under way: the blind "same app or new?" check, and breakers for the list in NIGHT.md.

_Last update: 15:02._
