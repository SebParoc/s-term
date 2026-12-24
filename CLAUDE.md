# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

S-term is a Linux terminal emulator in Rust: `alacritty_terminal` does emulation, scrollback and the PTY, and
`egui`/`eframe` 0.29 does the window and rendering. README.md is the user-facing manual. It has the keyboard
shortcut table and a module-by-module **Code map**, so keep both up to date when you add bindings or modules.

## Commands

```sh
cargo build --release          # the installed app runs target/release/s-term, so build this to see UI changes
cargo run --release
cargo test                     # unit tests live in #[cfg(test)] blocks at the bottom of each module
cargo test calendar            # one test, by name substring (or a full path: usage::tests::calendar)
cargo test -- --ignored live_  # live tests that call the real Anthropic/OpenAI/Gemini APIs (needs network)
cargo clippy                   # about a dozen warnings already exist; it isn't a gate
./scripts/install.sh           # symlinks ~/.local/bin/s-term -> target/release/s-term, plus icons, desktop entry, prompt script and Files extension
./scripts/package.sh           # release tarball in dist/ (the same install.sh, run from the tarball, copies the prebuilt binary)
```

Releases: bump `version` in `Cargo.toml` and push a `v*` tag. `.github/workflows/release.yml` builds the tarball in
an Ubuntu 22.04 container (so the binary needs only glibc 2.35, while a local Fedora build needs 2.43) and attaches it
to a GitHub Release. `install.sh` detects its mode: `Cargo.toml` next to it means a clone (build and symlink), a
`s-term` binary means a release (copy). Keep both modes working when you change it.

- **Don't run `cargo fmt`.** The code isn't rustfmt-formatted. It uses wide lines (up to ~270 columns) and compact
  one-line expressions, and rustfmt would rewrite almost every file. Match the style around your change.
- Dependencies build at `opt-level = 2` even in debug (`[profile.dev.package."*"]`), so debug builds run at a
  usable speed.
- The binary has subcommands besides the GUI: `s-term statusline`, the Claude Code status-line hook, `s-term usage`,
  which prints usage totals, `s-term agents` / `read` / `send` / `--help` (`ctl.rs`), and `s-term hold <pid>` (`hold.rs`), which only a window starts. All are handled in `main.rs`
  before eframe starts.

### Checking UI changes visually

Screenshot mode (`src/app/devshot.rs`) opens the real window, applies demo steps, saves a PNG at frame 90 and exits.
It never saves the user's config:

```sh
S_TERM_SCREENSHOT=target/shots/x.png S_TERM_DEMO=split,ai ./target/release/s-term
```

Steps, comma-separated: `ai` `changes` `files` `settings` `section=<name>` `palette` `ask` (a sample
conversation waiting for approval) `setup` `setup=<n>` `split` `splitdown` `tab` `zoom`
`theme=<id>` `glass=<off|touch|middle|rich>` `folder=<dir>` `view=<file>` (or
`view=<file>:<line>`) `viewfind=<text>` (find in it) `filter=<text>` (the Files view's search) `reveal=<path>` (its row in the
tree) `filenotice` (the notice with Undo) `branches` (Source control's Branches page) `cleanup` (its clean-up list)
`removetree=<path>` (the question before that worktree goes) `newtask=<text>`, `newbranch` or `newbranch=<name>` (the New task dialog)
`review` (Review; `changes` is the narrow list) `range=branch` or `range=commit` (after `review`: all the branch has of its own, or the last commit) `diff=<file>` (Review at a changed file, its path from the project's folder) `reviewproject=<dir>` (Review of another project than the pane's) `remark=<file>:<n>:<text>` (a remark on its nth added line; `remarking=` still being written) `wait=<s>` (shoot about s seconds later, e.g. for usage data) `size=<w>x<h>`
(the window size, e.g. `size=1100x1300` to see all of a long side panel) `inspector=<w>` (the side panel's width) `launch` (the Launchpad view) `launchdemo` (load sample launchers)
`answer=<n>` (once an agent in this window shows a numbered menu on its screen, answer it with option n through the
action a click on its Needs-you card sends, so `Handle::choose` presses the keys; the shot waits for it) `activity` (AI usage's *By model* and *By day*, open; with `ai`) `agents` (six sample agents, in every state, one per open pane and the rest in another window; add `split`/`tab` first; `agents=<n>` for up to ten) `reply=<text>` (after `agents`: written in a row's field) `reviewof=<n>` (after `agents`: Review of the nth one) `more` (the head's ⋯ menu) `launchnew` (the editor, filled in from the focused pane's folder) `launchrun` (run the sample ping; after
`launchdemo`) `changedonly` (the Files view's list of what changed) `beside=<dir>` (another folder under the project's there) `addfolder` (the field that adds one) `history` (the History view) `historydemo` (sample History entries; `historydemo=<n>`: n more, older) `historyopen` (what was in the third one, open)
`startdemo` (a new pane's page with sample projects; `startdemo=new`: as somebody new sees it)
`closing` (the question before the active tab closes, as if each of its panes ran something: the sample agents after
`agents`, else sample programs; `closing=window` for the window) `away` (after `agents`: the note of what the first one did meanwhile) `keyhints` (the shortcuts' card) `moving=<left|right|top|bottom|middle>` (after `split`: the focused pane dragged there on the next one)
`fold=<n>` (fold the output of command n) `scroll=<n>` (scroll back n lines) `find=<query>` (the
box with this typed), those three after the `S_TERM_RUN` lines; `point=<x>x<y>` (the pointer rests there) `until=<file>` (prints
`s-term: ready`, then shoots once that file exists, for a script that drives real input) `restoreoffer` (the startup
"reopen your last session?" popup) `search=<text>` (open scrollback search bar with query) `attention` (mark an
inactive tab/pane with an attention dot) `key=<name>` (a real key press and release, as egui-winit sends them, one
every 10 frames from frame 10 and after the `S_TERM_RUN` lines, through `raw_input_hook`: `key=Tab`,
`key=ctrl+shift+C`; egui's key names; with `S_TERM_STATS=1` each prints the tab and pane it left the focus in, and
the rect of the widget egui's focus is on). Open the PNG with the Read tool to check the result. `S_TERM_FONT="Family"`
forces a font. `S_TERM_RUN` holds command lines, one per line, typed into the focused pane one at a time (each once the
shell is back at a prompt); the shot waits until they have run, so `S_TERM_RUN=$'printf "\\e[1mbold\\n"\nls'` shows
real program output. A line starting with `@N ` goes to the window's Nth pane instead (from 0, tab by tab, in layout
order), so with `split,tab` a program can run in a pane that isn't in view. `S_TERM_STATS=1` prints, when the shot is taken, the
frame times from the first `S_TERM_RUN` line on (each update, and the interval between frames, which includes
painting; p50/p95/p99/max) and the memory (VmRSS, VmHWM): `S_TERM_RUN='cat big.log'` measures a pane flooding.

## Architecture

### One immediate-mode frame loop

All app state is one struct, `STerm` in `src/app.rs`. `eframe::App::update` is the whole per-frame pipeline, in
this order: apply config changes, cell metrics, drain terminal events, keyboard, then `regions` (title bar, status
bar, rail, side panel, panes, viewer, settings, assistant tick, palette, setup, overlays), then the window title and
the focus rules. Each file in `src/app/` (`chrome`, `regions`, `panes`, `palette`, `ask`, `branches`, `settings`, `setup`,
`devshot`, and the rest) is another `impl STerm` block for one area of the UI, with `pub(super)` methods. They aren't separate
components with their own state.

### Regions (`src/app/regions.rs`)

`STerm::regions` is the only place that decides where each part of the window goes: the egui container that holds it
(a panel, its side and size, or the rect a floating part is placed over), whether it shows, and the order they are
made in. Each part draws into the `Ui` or rect it is handed and returns its clicks, so a new layout is written in
`regions`, and the parts move without changes inside them.

The window is the "Roster" layout: no title band, tab strip, icon rail or status bar. A darker frame holds the roster
on the left (who is in each pane, what waits for you, the plan) and one lighter sheet, the stage, inset 8 px, with its
head across the top, the inspector (the side panel's views) at its right when open, and the panes in what is left.
Colours are `look::Look`, derived from the theme once per theme (frame 12 % darker than the terminal ground, stage
+4.5 % toward the ink, raised +8.5 %, raised 2 +13 %, sunk 30 % darker, on the dark themes; on light: sunk < frame < stage < raised < panes < floats; `ink3` made to read at 4.5:1); agents'
colours are `theme::agent_hue` (ten, the same in every theme, none near the amber, red and green that say waiting, failed and done; its test holds them apart) of the slot `Idents::slot` picks (free of other windows' too); `look::display` is the one place the display face (Red Hat Display, later) is chosen.
In the roster each agent is there once. Its question is "who needs me?": one that waits (`State::Blocked`) or failed (until it is answered or
`Telling::put_away`; `asks` is the one place that decides) has its card (`Live::ask`) before the projects, whichever it is of (`who_first` for the
order, `raise` takes the rows out of their groups; `needing_first` does both once a frame). While the pointer moves over the list, or stays there after a click, nobody comes or goes
(`Telling::holds`), and a new one comes under those that were there. `opened` says which stand open. `Ctrl+Shift+1..3` is `answer_top`: the first card's answers, by
the menu's numbers, once it has been there for `SETTLE_S`. An agent whose program ended is an `ident::Ended`, until another command runs in its pane (one put aside with Ctrl+Z, `commands::suspended`, has not ended). The
foot is `usage_ui::limits` and `pressing`, so that it and the AI usage panel never tell two figures for one thing. The list is a `Group` per
project (`Projects::list`, whose order never changes by itself) with a `Row` per pane that works there; a row's name is `Ident::name`, which
no command may change (`Idents::shell_name`; the user's own is `Tab::custom_title`, or `Idents::given` for a pane of a split tab), and the last command is its second line (`did`). `tab_order` is the order Alt+1 to Alt+9
go by. `Idents::edits` (`read_edits`, every 500 ms) has what each agent changed: its log's files among the
uncommitted changes of the one project the sidebar's snapshot covers.
The chrome's glass is s-style's, never S-term's own: `glass::backdrop` under everything, `s_style::stage::paint` for
the stage (handed a theme whose `surface.stage` is `Look::stage`), `glass::float` for the island and toasts,
`glass::frame` for the other floats; its strength is `Config::glass`, given to s-style with `glass::set_level`
before `apply_visuals`, and `glass::set_framing` (the terminal ground) keeps the frame no lighter than the panes. Panes and cards stay solid at every strength.

The dark themes are s-style's; the light ones (`daylight`, `paper`) are made in `src/theme.rs`. Use `crate::theme::{preset,
presets, name, apply}`, never s-style's `Theme::preset`, `PRESETS`, `name()` or `apply_visuals`, which know only the dark ones. No
literal black or white in painting: `look.shade(a)` for scrims and shadows, `look.unfocused(k)`, `look.lit(c, k)` for hover,
`look.ink_of(hue)` when an agent's colour is text or a line, `look.warn_fill` with `on_warn` for a filled mark (`warn` is
text), `look.lifted` for a thumb on a track (on light, raised 2 is darker than raised). `theme::readable` darkens what a
program printed for a dark ground. `Config::theme` is the dark theme, `theme_light` the light one, `theme_mode` says which;
`STerm::apply_theme` puts it on each frame it differs; `theme::Desktop` follows GNOME through `gsettings monitor`. `src/glass.rs`
paints floats on light itself (s-style's cast a black shadow) and veils the backdrop's light.

| Region | Container today | Draws it | Reads | Gives back |
|---|---|---|---|---|
| Window | `frame_resize` (edge resizing) and `glass::backdrop` (the frame colour, and with glass its light and grain) on the background layer, first | | `config.system_titlebar` | `frame_resizing`, which the heads read so a resize from the top edge isn't also a window drag |
| Roster | `SidePanel::left("s-term-roster")`, as wide as `STerm::roster_width` says (`Config::roster_width`, 220 to 480, its edge is dragged), or `RAIL_W` (56) when `roster_narrow`: under 940, or 1180 with the inspector or Review open | `roster(ui)` / `roster_rail(ui)` (`roster.rs`): head (a drag surface; how many agents need the user), the cards of those, a row per pane in tab order under where the tab works (an agent's tile in its colour, what it does and changed; a shell by its command), other windows' agents, New session and New task pinned under the list, the foot (what is left of the plan, today's cost, gear); a field to write to an agent in its row (`Telling`); on the rail, a tile's row as a floating card | tabs, `idents.by_pane`, `sidebar.agents` (every window), launchers, attention, usage | `Vec<Act>`; sets `plus_rect` (New session) |
| Stage | `CentralPanel` with no frame; the sheet is painted inset `INSET` from the window, its left edge at the roster | | | |
| Stage head | the stage's top `HEAD_H` (56) | `stage_head(ui, head)` (`stage.rs`): window drag, what the focused pane is about (`about`: an agent's task, a given name; or the rename field), and where it works only beside the rail, the island (the palette and Ask), Files and Review, `more_menu` with the other views, window buttons | the tab, the Ask's state, `palette.open`, changes and launches for the segment marks, `renaming_tab` | `Vec<Act>`; sets `tab_typing` |
| Inspector | `SidePanel::right("s-term-sidebar")` shown inside the stage's body (`show_animated_inside` on `sidebar.open`), 360 at first, resizable 280 to 900 (egui keeps the width under its id), raised, 8 px from the panes; no inner margin: each view is an `s_style::panel::Panel` over the whole of it, whose first line answers what one opens it for (`panels.rs` has what they share) | `Sidebar::panel_ui(ui, …)`, between `Sidebar::begin` and `Sidebar::end` | its snapshot, `config` (mutable: Explorer folders, launchers), `launch_status`, the History | `Vec<UiAction>` for `run_sidebar_actions`; sets `typing` |
| Review | beside the panes, in the inspector's place, while `Sidebar::reviewing()`, on the panes' ground. `share_stage` (`stage.rs`) decides before the head is drawn whether it shares the stage and how wide the one pane beside it is (always `tab.focus`, 80 columns or more); `review_edge` drags the edge (`Config::review_cols`); with no room for both, `no_panes` | `Sidebar::review_ui(ui, …)` (`sidebar/review.rs`) | the snapshot, its own diffs, the agents' logs | `UiAction`s; `typing` while a remark or the commit message is written |
| Panes | a child `Ui` over what the inspector leaves of the stage's body (inset 8 from the stage, under its head) | `panes_ui(ui)` (`panes.rs`) | the tab's split tree, panes, config | `central` (the terminal area) and `rects` |
| Search bar | an `Area` at the top right of the searched pane | `search_bar_ui(ctx)` (`search.rs`) | `rects`, `search` | |
| Picker | over the focused pane | `pick_ui(ctx)` (`pick.rs`) | `rects`, `anim_rects`, what `links::picks` finds in the pane's view | acts on the letter in `pick_keys` |
| Moving a pane | over the panes, and a chip by the pointer | `moving_ui(ctx)` (`moving.rs`), while `STerm::moving` | `rects`, `idents.by_pane` | changes the tab's split tree when the button is let go |
| Viewer | in Review's place on the stage, while `viewer_active()`; between the inspector and the panes when the three have room, else in the inspector's place (`Sidebar::covered`), whichever was asked for last (`file_last`). `share_stage` says which (`Shares`), `Staging::file` where | `Sidebar::viewer_ui(ui, theme, actions)` (`sidebar/viewer.rs`) | the loaded file, the snapshot for its change and Insert path | `UiAction`s, and true to give the stage back to the panes (`Sidebar::undock`) |
| Restore offer | bottom centre of the terminal area | `restore_offer(ctx, area)` (`history.rs`) | `hist.offer` | |
| New build offer | bottom centre of the terminal area, when no other offer is there | `build_offer(ctx, area)` (`app/hold.rs`) | whether the program's file was replaced | `STerm::restart` |
| Leftover offer | bottom centre of the terminal area, when the restore offer isn't there | `leftover_offer(ctx, area)` (`branches.rs`) | `leftovers` | opens the Branches page on that worktree |
| Settings, setup, New task | centred on the window | `settings_page(ctx)`, `setup_ui(ctx)`, `new_branch_ui(ctx)` (`branches.rs`) | `config`; `Sidebar::repo` | |
| Closing question | centred on the window, over a dimmed backdrop | `closing_ui(ctx)` (`closing.rs`) | what runs in the panes to be closed, read from /proc twice a second | closes them (`close_now`), or keeps them |
| Palette and Ask | near the top of the window, centred; the Ask can open its own OS viewport | `palette_ui(ctx)` (`palette.rs`), which shows the box (`finder_ui`, `finder.rs`) or the Ask (`ask.rs`) | everything the box searches | a `Go`, carried out by `STerm::go` |
| Away notes | a line along the top of each pane on screen | `away_ui(ctx)` (`away.rs`) | `sidebar.agents`, the usage snapshot | `ViewAt`, or Review filtered to the agent |
| Key hints | bottom centre of the terminal area, not interactive | `hints_ui(ctx, area)` (`hints.rs`) | the held modifiers, the bindings | |
| Toasts, zoom HUD | bottom right and centre of the terminal area | `toasts_ui(ctx, area)`, `zoom_hud(ctx, area)` (`app.rs`) | `toasts`, `zoom_hud` | |
| Window edge | the whole window, `Order::Foreground` | `window_border(ctx)`: a hairline, no rim light | | |

`STerm::stage` (`Staging`) holds how Review, or a file, and the panes share the stage. When every pane of the
tab has 80 columns beside it in the layout as it is (`whole`, by `peeks::need`), nothing else changes. If not, one pane shows, and
the others are neither laid out nor resized: they are strips under it (`stage.peeks`, painted by `peeks.rs` in their own size, at
most three; `slots` keeps their order), `rects` ends with those strips, and `spread()` gives their places in the layout to the focus
keys. `unseen()` says no pane is in sight, so no key may reach a shell. `stage.header` is the pane headers' height (0: none); state and cost show in
them only when the roster is a rail.

To move or replace one:

- egui's panels take their space in the order they are made, outside first: the roster is made before the stage, so
  it runs the full height. A panel inside the stage (the inspector) is shown with `show_inside` on a child `Ui` of the
  stage's body, and the panes take that `Ui`'s `available_rect_before_wrap` after it. The `CentralPanel` must come
  after every top-level panel.
- A new region is a `fn x(&mut self, ui: &mut egui::Ui) -> Vec<Act>` called from its container in `regions`; a new
  kind of click is an `Act` (carried out in `apply_acts`; `Act::Go` and `Act::Answer` go through
  `run_sidebar_actions`) or a `UiAction` (`run_sidebar_actions`).
- Keep a panel's id when it moves (`"s-term-sidebar"` holds the width the user dragged); change it to start fresh.
- Dropping a region's container must not drop its upkeep: `ai_view_fallback` (the inspector's view falls back from
  the AI view when no AI tool is on) runs before anything shows that view, and `Sidebar::begin` and `end` run every
  frame whether or not the inspector shows (they reset `typing`, take in finished file operations, draw the
  chip of dragged files and say where a drag that was let go went). Whatever draws "New session" sets `plus_rect` (files dropped on it open tabs); without one, set it to
  `Rect::NOTHING`.
- Floating parts that anchor on the terminal area (`terminal` in `regions`) come after the `CentralPanel`, since
  `panes_ui` sets `central` and `rects` from the rect it is given. The search bar, file drops and the keys that
  move the focus between panes read `rects`.
- Within one egui `Order`, Areas stack by when they first showed and which was clicked last, not by the order they
  are made in. The dialogs are `Foreground`, their backdrops `Middle`, toasts and the zoom HUD
  `Tooltip`.
- `os_file_drops`, `drag_out`, `launch_tick`, `type_tick`, `history_tick`, `ask_tick` and `ask_keep_size` sit among the overlays but draw
  nothing: they act on this frame's pane rects, and the popups after them show what they did in the same frame.
  Keep them after the `CentralPanel` and in that order.
- Keyboard: a text field in a region must set a flag that `handle_keyboard` checks (`Sidebar::typing()`,
  `tab_typing`, `search.typing`, `telling.typing()` for the roster's fields), or its keys also reach the shell. A field that goes
  away while it is typed in (its agent asks something, its file is committed) would hand the rest of the word, and its Enter, to the
  pane: `input::Tail` keeps those until the typing pauses, by the same flags. A dialog that Tab goes round is named by its Area
  id in `dialog_layer` (`"s-term-settings"`, `"s-term-setup"`, `"s-term-new-branch"`, `"s-term-closing"`), and `modal_open` lists what takes the keyboard. The
  viewer isn't in it: the pane beside it has the keyboard, Esc too (it stops an agent). `Viewer::takes` is the one list of the
  keys it has of its own (few, and only while it was clicked last, `held`; more with the stage to itself, `alone`), and
  `Sidebar::viewer_keys` keeps those from the pane.
  Everything clickable in the roster and the stage head uses `CLICK` (`look::button` too), never a focusable sense.
- With a frameless window, the empty space of the stage's head and of the roster's head moves and maximizes it
  (`shell::title_drag`, made before their widgets so they win). A layout without them needs another drag surface.
- `on_exit` ends the process itself (`_exit`) once everything is saved, because the clipboard's threads can crash while the
  window's Wayland connection is taken down. Whatever must happen at the end has to be called there; `Drop` isn't enough.
- A hidden window runs no `update()`, so nothing in `regions` runs; what must work hidden lives on the I/O threads.

### Panes, tabs and terminal I/O

- `Pane::spawn` (`src/pane.rs`) creates a PTY and a `Term` behind an `Arc<FairMutex<…>>`, and starts alacritty's
  `EventLoop` thread for the I/O. Dropping a `Pane` sends `Msg::Shutdown`, which hangs up the shell.
- `Pane::spawn` wraps the PTY in `status::ScanPty`, so each byte the program prints passes a scanner on the pane's
  I/O thread before alacritty parses it: OSC 7501 reports (the Program Status Protocol, which Claude Code and `agy`
  speak) land in `status::Shared`, the probe is answered there, and the `Listener` writes `PtyWrite` answers straight
  to the PTY. All of this works while the window isn't drawn (a hidden window runs no `update()`); a new "waits",
  "done" or "error" state that no frame shows within 1.5 s gets its desktop notification from there
  (`Shared::watch`, `claim_notice` so the UI and the I/O thread never both send it). `Pane::agent_state` is what the
  tab and `Ctrl+Shift+J` go by; the roster gets the report itself from `track_agents` (with
  `Pane::agent_since`, and through `peers.rs` for other windows). The title
  and output guesses are only for programs that never report.
- Terminal events reach the UI through the `Listener`. It sends `(PaneId, Event)` on an mpsc channel and calls
  `request_repaint()`. `process_term_events` drains the channel every frame (titles, PTY replies, clipboard, child
  exit closes the pane).
- `STerm.panes: HashMap<PaneId, Pane>` owns the sessions. Each `Tab` holds a `layout::Node` split tree whose leaves
  are `PaneId`s. `app/panes.rs` lays out the tree, animates rects toward their targets, and calls `pane.resize`
  from the resulting rect. A new pane's shell is started with the size it will have (`size_in`): told of it only later, it would draw what was typed
  meanwhile over its prompt. While an edge is dragged a shell hears of the first change of size and of the last (`STerm::sizing`, `SETTLED`): bash
  draws its prompt again each time, from as many rows up as the old width took, so `Pane::resize` first makes the place as bash
  takes it to be (`rows_below_prompt`, `room_for_prompt`; tested with a real bash).
- **Commands** (`commands.rs`): shells print OSC 133 (A/B/C/D, with `s=<pid>` so a nested shell's count apart). The
  scanner on the I/O thread records them in the pane's `commands::Log` and puts an OSC 8 link `s-term-prompt:<n>` round
  each prompt before alacritty parses it, so the prompt's cells carry the command's number through reflow and scrolling;
  `commands::Marks` finds them again. Those links are not for opening: `links.rs` must keep skipping them.
  `Folds` and `View` map screen rows to grid lines. Painting, the mouse, the wheel, the scrollbar and the search all go
  through the pane's view: never compute a line from `display_offset` yourself. `blocks.rs` draws it.
  `click_keys` says what a click in an unfinished command sends: `typing` lists every place the shell's cursor can stand, from the
  prompt's last tagged cell on, so the arrows are the places between; fish 4 (`click_events=1` in its `A`) gets the click itself. An
  arrow too many would accept fish's suggestion, which is why `faint` cells after the cursor and a prompt on the right are left out.
- **Moving panes** (`app/moving.rs`) only changes the split tree, through `Node::dock`, `swap`, `to_edge` and `take_out`, none of which
  can lose a leaf. A press on a pane's header is `Press::Link` (it selects nothing), and a drag from there sets `STerm::moving`; not
  beside Review nor maximized, where one pane shows. A tab made for a pane needs a new `Tab::id`: the old tab may have the pane's.
- What S-term does to a pane's scrollback by itself goes into its `Ring` too (`seed_scrollback`, `clear_scrollback`), or the next window
  shows it as it was.
- `Pane::write` is for what the user (or S-term for them) types: it counts (`typed`, `untouched`), and the new pane's
  offers and the away note go by that. At a `\r` it notes the line at the prompt (`note_entered`; it locks the `Term`, so don't call
  `write` with the lock held), which names a command whose output pushed its prompt out of the scrollback. What a program asked for (focus reports, `PtyWrite`) goes through `Pane::answer`.
- **Shell integration** (`shell.rs`): `Pane::spawn` starts bash, zsh and fish through `shell::start`, which has them read
  `scripts/s-term-prompt.*` (built in, written to `$XDG_RUNTIME_DIR/s-term/shell/<hash>/`) after the user's own files:
  `--rcfile` for bash, `--posix` with `ENV` for a login bash, `ZDOTDIR` for zsh, `--init-command` for fish. The files in
  `scripts/shell/` put back the variables that takes, so that a nested shell inherits none of it. Users have old
  copies of these scripts in `~/.bashrc.d`, sourced first and again by `source ~/.bashrc`: keep one prompt and each mark
  once with every version in git's history, and leave a prompt the user made alone (`__s_term_plain`). Shells it doesn't
  know, and ones with options of their own, start as written, and `shell::without_marks` says why in Settings.
- The working folder and the foreground program come from `/proc/<pid>/cwd` and `/proc/<pid>/stat` (tpgid).
  `Pane::at_empty_prompt` is a heuristic that looks for a prompt character before the cursor. Several features
  depend on these, so the app is Linux-only.

### Panes outlive their window (`src/hold.rs`, `src/app/hold.rs`)

- Each window starts a helper, `s-term hold <pid>`, on one end of a socketpair. It keeps a second handle of every pane's terminal and
  of its `Ring`: shared memory with the last 4 MB the pane printed, when, and in which size. The window reads the terminal itself
  and copies each byte into the ring (`status::Source`), so nothing is slower for it, and nothing is lost when it is killed.
- When the window's end of the socket closes without `End`, the holder reads on by itself (`alone`), tells the desktop of agents
  that wait and commands that end (`Watch`), and waits at `$XDG_RUNTIME_DIR/s-term/held/<pid>.sock`. The next window
  (`hold::windows`) gets the handles over it, and each ring is printed again through the same scanner into a fresh `Term`
  (`ScanPty::replay`) with the times it had, while `Shared::replaying` keeps bells, notices and answers to queries back.
- A pane that was taken over has no child process here: its end comes by pidfd, its exit code from the file its shell integration
  leaves. `held/<window>-<pane>.pane` maps the names programs know (`S_TERM_PANE`) to where the pane is now.
- A window that leaves its panes running keeps its `sessions/<pid>.json` (`History::leave_session`): when the login ends before another
  window takes them, that is all there is of them. The one that takes them removes it, and `adopt_orphans` leaves the file of a
  window alone whose `held/<pid>.sock` is there.
- An end nobody asked for (`ends_unasked`: the graphics or the compositor went) leaves everything running too, and a panic hangs no
  shell up (`Drop for Pane`). `held/taking` counts the windows that fell while they took panes over: after two, the next opens without
  them (`may_take`), so that output that brings a window down can't keep S-term from opening.
- `Ring` and the messages are read by another build of S-term after a restart: a change to their layout needs a new version number, and
  the old one must still be taken over or left alone, never misread.
- `Config::window_close` says what closing does (`Ask`, `Keep`, `End`); `leave_running()` decides in `on_exit`. `restart()` starts the
  program as it is on the disk with `S_TERM_AFTER`, and leaves. Screenshot mode holds nothing.

### Pictures (`src/graphics.rs`)

`status::Scanner` cuts Kitty's APC, OSC 1337 `File=` and Sixel out of the output, and `Pictures::take` gives one cell per row to slip in
instead, struck through and linked `s-term-image:<placement>:<row>`. That cell stands for the whole row; `render.rs` collects them and
`Pictures::paint` draws the slices, over blank cells only. `links.rs` must skip the tag. Pixels are decoded on the pane's
`s-term-pictures` thread. `ScanReader::read` may give 0 bytes without being at the end, and nothing may ever wait in it for a next
read. By hand: `scripts/dev/picture.py`.

### Emoji and ligatures (`src/sprites.rs`, `src/emoji.rs`, `vendor/alacritty_terminal`)

- egui draws one-colour outlines, a character at a time. What needs more is a `Sprite`: `render.rs` asks `GlyphCache::sprites` for it
  (`emoji`, `run`), the `s-term-glyphs` thread makes each once, and `sprites::paint` draws them after the text, a mesh per
  texture. `Entry::Waiting` leaves an emoji's cells empty and a run as plain text for a frame or two; `Entry::Nothing`
  means it stays text for good. A new size or font (`begin`, `set_faces`) makes all of them again.
- `emoji::is_emoji` decides by Unicode's own table: text by default stays text without U+FE0F (✳ ⏺ ✔ are Claude Code's).
  `emoji_at` in `render.rs` groups what is in the cells: a cell with its zero-width characters, or a flag's two cells.
- That a sequence is in one cell at all is `Term::continues_emoji` in the vendored `alacritty_terminal`: its README says what
  differs. How wide a character is, is decided only there.
- `emoji::Canvas` paints COLR fonts (Fedora's Noto) with tiny-skia, four times larger and brought down; fonts with PNGs are scaled.
- `sprites::draw_run` shapes a run of punctuation with rustybuzz and draws the font's glyphs with egui's scale and its coverage
  curve, so they weigh the same as the letters beside them. A run ends where the colour, the style, the selection or a match
  changes, and isn't joined under the cursor.

### Input

`input::action_for` maps keys to an `Action`, and `STerm::do_action` carries it out. Keys with no action go through
`input::key_to_bytes` to `send_input`, which writes to every pane in the tab when broadcast is on. While
`modal_open()` is true (palette, settings or setup), overlays take all keyboard input and nothing reaches the
shell. A frame can last a second on a busy PC and hold a shortcut with all that was typed after it: `keys_moved` cuts the
frame there when the shortcut opened something that takes the keyboard, and `feed_keys` (from `raw_input_hook`) gives the rest
to the field once it has the focus. A new action that opens a text field beside the panes goes in `keys_moved`. `box_cut` does
the same inside the box, so Enter always answers for the words before it.

- An open right-click menu takes every key (`menu_takes_keys`, first thing in `handle_keyboard`): none may reach the program behind
  it.
- While the picker is on (`STerm::picking`, `Ctrl+Shift+Space`), `modal_open` is true and `pick_keys` takes every key. `links::shown`
  reads the rows of the pane's `View` with the terminal locked, `links::picks` looks through them after (it asks the disk), and each line
  is looked at once (`Known`). It looks again when the pane printed or scrolled, and a text keeps its letter: a letter that was read must
  never come to mean something else. To see it: `S_TERM_RUN='git log --oneline' S_TERM_DEMO=key=ctrl+shift+Space`.
- To add an action: add the `Action` variant, its binding in `action_for`, its handling in `do_action`, an entry in
  the palette's command list (`app/palette.rs`), and a row in the README shortcut table.
- Clickable widgets use `app::CLICK`, `CLICK_DRAG` and `DRAG` (and an equivalent `CLICK` in sidebar/usage_ui).
  These `Sense`s are never keyboard-focusable, so Tab, Space and Enter always go to the shell. Don't use the default
  `Sense::click()` for anything that sits in the main window. A `context_menu` adds it anyway (egui 0.29), so at the
  end of each frame outside dialogs `drop_stray_focus` takes egui's focus from anything but a text field; otherwise
  Tab in the shell focused the tab chip and s-style drew its focus ring there.
- Dialogs (Settings, setup, New task) are the other way round: their controls are s-style's `form` ones, which take focus, and
  `tab_in_dialog` (from `raw_input_hook`) sends Tab and Shift+Tab round the controls of the layer `dialog_layer`
  names, because egui 0.29 has no modal layers and gives Tab to the first control of the frame, behind the dialog.
  A new dialog needs its layer there, and its `ScrollArea` output passed to `dialog_scroll` so the bars aren't stops.

### Settings

`STerm.config` is what the UI edits directly, and `STerm.applied` is the last applied copy. `apply_config` compares
them every frame, applies the side effects (theme, fonts, zoom, decorations) and saves the settings that changed
through `config::ConfigFile` over `~/.config/s-term/config.json` as it is now, atomically (a temp file per process,
then rename). Every window is its own process: `ConfigFile::follow` (once a second) and each save first take the
settings another window saved, except the ones this window changed and hasn't saved and the per-window zoom; a save
writes only what this window changed since its last successful save (so a failed one is retried), and never a value
this version can't read (a newer S-term's) unless the user changed it here; a list follows its readable items and
keeps the others, and a launcher keeps fields it doesn't know (`Launcher::extra`). A save reads, merges and writes
under `config.lock` (`history::FileLock`, which waits for the others while they get on), and a file that is there but can't be read is
never written over. `Config::from_json` reads each setting
on its own, so one bad value costs only itself, and a file that isn't JSON, or isn't an object, is moved aside as
`config.json.bad-<time>-<pid>`. All of this is tested in `config.rs` through the same calls `app.rs` makes. `Config` is `#[serde(default)]`, so a new field needs a sensible `Default` value, and old
config files still load. The prompt setting reaches bash through flag
files (`~/.config/s-term/prompt-dir`, `prompt-user`), which `scripts/s-term-prompt.sh` checks at every prompt. That script
prints a line's width of spaces before the prompt: bash draws a coloured prompt twice with `\r`, which wiped output
without a final newline.

### Background threads

Nothing slow runs on the UI thread. Each worker publishes a snapshot (usually `Arc<Mutex<Option<Arc<Snapshot>>>>`)
or sends on a channel, then calls `ctx.request_repaint()`:

- **Sidebar** (`sidebar.rs`, thread `s-term-sidebar`; the inspector shows its views): a git and file-tree snapshot of the focused pane's folder
  about every 1.2 s, and at once after a file operation (`Req::Refresh`). Every file is listed only while the
  Files view's search is in use (`Watch::files`). The UI sends `follow(cwd)` every 500 ms. It reads through `git::git`,
  which sets `GIT_OPTIONAL_LOCKS=0` so it never takes `index.lock` while an agent runs git in a pane, and turns off what a
  repository could make git run. Keep both.
- **Worktrees** (`worktrees::Trees`, thread `s-term-worktrees`): scans the repository only while something shows it
  (`follow_trees`, `Sidebar::want_trees`), then weighs each worktree's folder. What is known of commits is kept in `Known`.
- **Review** (`sidebar/review.rs`, thread `s-term-review`): each new snapshot asks for the diffs of its changes; only files
  whose time, size, index or HEAD changed are read again (six at a time). The scroll is a flat list of strips (`Part`) made
  each frame, and only those in view are painted. It never takes the keyboard except in its text fields: the panes keep it.
  Remarks (`Note`) find their lines again by what they say when the file changes. It shows the
  project of the followed folder, unless `Sidebar::pin` holds it at another one (`pin_review`, `STerm::review_project`): `watching` is
  that project then and `cwd` stays the pane's, until Review closes or a pane of another project gets the focus; `back_to` ends that, and any browsing in Files, before something
  of the pane's own project is shown. What it shows is a `Range`: `Open` (not committed),
  `Branch` or `Commit`. `Sidebar::show_range` sets `Review::next`, which `follow` takes; the worker's `find_range` lists the files and
  `viewer::load_between` reads a diff between two commits, or a commit and the disk (`load_diff` stays for what isn't committed).
  `worktrees::OwnWork` says what a branch has of its own. Marks and remarks are kept by project and range (`Kept`). Only
  `Range::Open` may show anything that stages, discards or commits. Of a long new file only its beginning is kept (`shorten`).
  *Stage* and *Discard* show only on the change or the file under the pointer, or the one the keys reached (`Review::reached`); their room is kept, so nothing moves.
- **Formatted Markdown** (`sidebar/formatted.rs`): `blocks` cuts a file into blocks on the viewer's thread (it looks there whether
  its pictures exist) and `show` draws them. Headings, words, lists, tables, code and the cards for diagrams are S-term's own;
  `What::Rest` (pictures, quotes, footnotes) goes through `egui_commonmark`. A diagram's card opens the file in S-docs (`files::DOCS`), which draws it, when that is installed. Nothing on the web is fetched.
- **Viewer** (`sidebar/viewer.rs`, thread `s-term-viewer`): loads what is shown and, every 600 ms, loads it again if it
  changed. It opens only regular files (a pipe would never end) and reads at most 4 MB.
- **File operations** (`files.rs`, a thread `s-term-files` each, through `Sidebar::run`): they never overwrite
  (`renameat2` with `RENAME_NOREPLACE`) and delete only to the trash (`gio trash`). Each gives a `Done` with its words for
  the notice and its `Undo`. Opening other programs (`STerm::external`) has a thread too, since it asks the compositor
  for an activation token first.
- **Usage** (`usage.rs`, 3 s refresh): reads Claude Code's `~/.claude/projects/**.jsonl` incrementally (appended
  bytes only), Codex's `~/.codex/sessions`, and Antigravity's SQLite databases (read-only, protobuf blobs). It keeps
  its own `~/.local/share/s-term/usage-daily.json`. The data of other tools is read-only: never write to it.
  Where each transcript was read to, and its records, are cached in `~/.cache/s-term/usage-claude.json` (checked by
  inode and a hash of the bytes before that point), so a new window doesn't read gigabytes again; requests older than
  8 days are then added up per model into one `Rec` (its `n` is the count), which `daily_from` leaves out, so the
  ledger must take a scan's days before `save_index` folds them. The cache test compares a cold scan with a warm one.
  Antigravity's conversation databases are cached the same way in `usage-agy.json`, by `db_stamp` (the database's
  and its WAL's mtime in ns and size, SQLite's change counter and the WAL's salt: pages and a coarse clock can hide
  a change from the first two).
  Antigravity's plan quota isn't on disk: `AgyQuotaPoll` runs `agy -p /usage --output-format json` as a background
  child (every minute while `agy` runs in a pane, every 10 minutes otherwise, only while Antigravity is on in Settings and
  its folder exists, and never in screenshot mode). Without a login `agy` opens a browser to sign in, and **no background
  check may ever open a window**: `shut_in` takes away the display and puts links to `false` named like `xdg-open` and the
  browsers first in its PATH (D-Bus stays, for the keyring), and `Run` kills its whole session after 20 s. Whatever else
  S-term runs by itself must go through both. After a run with no quota (`AgyLogin::Out`, `Failed`) it asks again only while
  a pane runs `agy` or when the user clicks. Don't read its login from the keyring instead.
  A request's cost is worked out when it is read (`Rec::price`). The caches keep it only when it is by the list's own price
  (`Rec::listed`); one by `prices.json` or by a price that stands in (`pricing::stand_in`) is left out, with what it takes
  to work it out (`IndexEntry::unpriced`), so correcting a price needs no new `INDEX_VERSION`, unless it is one the list
  already had. Never show a sum of costs by itself: `usage_ui::Spend` tells it, with `≈` and the tokens it leaves out.
  `usage_ui.rs` draws the AI usage panel and gives the roster its figures: `limits` and `pressing` (what is left of the plans, `Left`), `Spend`, and `agent_card` (their hover card).
  Its first line (`answer`) is a verdict, never a figure without one. `ToolStats::spent` has what each conversation cost in each window, by its name (`conv_name`).
  Durations, times to come, percentages and counts are written by `src/words.rs` alone: no duration has a colon, and nothing ticks by the second.
- **Peers** (`peers.rs`, thread `s-term-peers`): each window is its own process. It writes its agent panes (from
  `track_agents`, every 500 ms) to `$XDG_RUNTIME_DIR/s-term/windows/<pid>.json`, reads the other windows' files every
  400 ms, and deletes those of windows that are gone. Each window listens on `<pid>.sock` for `focus <pane>`, `raise <token>`,
  `read`, `send` and `phone` (nothing else is accepted). On Wayland only the window the user is in can let another come to the front:
  `Peers::focus` gets an `xdg_activation_v1` token for the click or key and sends it with `raise`, which the other window's
  socket thread uses itself, because a hidden window runs no `update()`. Screenshot mode stays out of it.
- **A phone** (`phone.rs`): a connection to that socket whose first line is `phone` stays open and carries lines of JSON both
  ways, for S-viewer's host (its `PROTOCOL.md`, "The terminal", has the messages: change both together). `Config::phone_panes` is
  on by default and read from the file at each connection. Everything runs on the connection's own threads, from the same
  `ctl::Handle`s, because a hidden window draws no frames; what only the UI knows (names, projects) is what `Door::tell` got with
  the last frame. `phone::Bell` wakes a connection when its pane prints. A pane open on a phone has the phone's size
  (`pane::Fit`): `Pane::resize` only notes the window's, and typing here gives it back. Lines are numbered from the first
  one ever printed (`Grid::scrolled`, ours in `vendor/alacritty_terminal`), so that the phone can keep those it has.
- **Agent messages** (`ctl.rs`): `read` and `send` are answered on the socket's own threads through a `ctl::Handle` per
  pane (registered in `spawn_pane`, dropped in `drop_pane`), not by the UI thread, so hidden windows answer too. Keep the
  guards: `Config::agent_messages` is off by default and read from the file on each request, the pane must be running an
  agent at that moment, and Enter is pressed only once `in_input_box` sees the message right after the prompt character.
  Dialogs ignore a paste but take Enter as "Yes". The checks rely on how `claude`, `codex` and `agy` draw their input box.
  The roster's fields go the same way: `tell` sends on a thread (`s-term-tell`), `told_back` takes in what came of it. New task
  gives `claude` and `codex` the task as one argument (`branches::quoted`, which bash, zsh and fish must read alike) and waits for
  `agy`'s box (`Handle::send_first`).
- **Font fallbacks** (`fonts::Fallbacks`, thread `s-term-fonts`): `render.rs` reports each character no installed
  font has (`GlyphCache::missing`); the thread finds a system font for it with `fc-match` and `STerm::font_fallbacks`
  installs it. egui panics on a font file it can't parse, so every system font is checked with `ab_glyph` first.
  `set_fonts` takes effect a frame later: set `fonts_changed` rather than resetting the glyph cache at once.
- **A new pane's page** (`start.rs`): `read_start` reads what it shows once a second while an untouched pane is on show: the
  projects from `Projects::list` and the History (`by_project`), whose changes are counted by asking `Projects::also`, which
  `leave_start` takes back. `paint` draws the page (`page`), and `share` says how much of it fits, what can be gone on with first. A click types a line
  (`StartAct::Run`); no key may do anything there but go to the shell.
- **The box** (`finder.rs`): `s-term-find` searches the panes' text, `s-term-shell-history` reads the shells' history files
  (never in screenshot mode), `s-term-box-git` reads branches and commits when it opens; the search bar uses `s-term-find` for the
  other panes. `STerm::find` makes the other groups on the UI thread from what is in memory.
  `s-term-box-files` lists the files of every open project when the box opens (`box_folders`, `sidebar::project_files`), kept by
  folder from one time to the next. What Enter opens is settled by one table: `fit` (how the words name a row), `rank` and
  `worth` (what that is worth for its `Kind`); an exact file name beats everything and settings stay under files. Change it with
  the queries in its test (`the_first_row_is_what_was_meant`).
- **Source control's actions** (`Sidebar::work`): one at a time, a thread each; see Git below.
- **Assistant**: see below.

### Launchpad (`src/launchpad.rs` + `src/app/launch.rs`)

`Config::launchers` holds the saved launchers. `launchpad.rs` draws the view inside the sidebar and edits that list;
it asks for runs through `UiAction::Launcher(id, Op)`. `app/launch.rs` owns the runs: `launch_tick` types a queued
command line once the shell is at a prompt, and refreshes `launch_status` every 250 ms for the panel, rail and tab
labels. A launcher owns its pane only while its own line runs (`Run::active`). After that, Stop must not send `Ctrl+C`
to whatever the user ran there next. Between `a && b` the shell has the foreground for a moment, so it takes two idle
reads in a row before a run counts as finished.

While a text field in the side panel has focus, `Sidebar::typing()` is true and `handle_keyboard` keeps keys away
from the shell. Any new panel text field must set it (read the focus from `ui.memory`, so focus requested in the same
frame counts).

### Git (`src/git.rs`, `src/changes.rs`, `src/worktrees.rs`)

- Two runners. `git::git` is for looking, which S-term does by itself in any folder a pane goes to: no hooks, filters, fsmonitor
  or external diff of the repository may run. `git::act` is for what the user clicked: hooks, filters and signing run, in a
  session of their own with no terminal to ask in, for at most 15 minutes. Nothing the user didn't click may go through `act`.
- `changes::run` and `worktrees::run` take a `Job` and give a `files::Done`: words for the notice, maybe an `Undo`, maybe a
  `Next` that only the app can do (open a pane, close those in a folder). Both work without the UI and are tested on real
  repositories (`git::tests::Repo`); `sidebar/source.rs` has tests that click through the panel and the viewer.
- A part of a diff (`changes::Hunk`) is cut again from a fresh `git diff` when it is clicked, and only if its lines are still
  what Review showed. Paths are always literal (`GIT_LITERAL_PATHSPECS`).
- Removing worktrees: never `--force`. What isn't committed goes to the stash first; a worktree that is locked, in the middle of
  a merge, or where a process runs that isn't one of this window's panes (`Finish::mine`) is refused. A branch goes only when
  its work is in the base (`Branch::landed` sees squash and rebase merges through `merge-tree`) or the user said so. What
  can't be had back (ignored files that aren't builds, `Weight::ignored`) is named before, and needs a second click in the
  clean-up list. `CACHES` is what counts as builds: add only names that are always made again.
- Panes in a worktree are closed last, by `Next::CloseThen`, after all that can fail. The new folder is a sibling
  (`folder_for`), because projects here use `../` path dependencies.
- Who edited a file comes from the agents' logs (`Live::changed`): Claude Code's and Codex's; Antigravity's don't say.

### Dragging files (`src/sidebar/explorer.rs`, `src/dnd.rs`, `vendor/smithay-clipboard`)

- A drag from the panel is `Sidebar::drag`. The tree, drawn while it goes on, sets `drop_dir` to the folder it would go
  into; `Sidebar::end` settles it on release, not the row it began on, which may be gone by then.
- winit 0.30 has no drag and drop on Wayland. `Dnd::feed` (from `raw_input_hook`) turns the compositor's events into the
  `hovered_files`, `dropped_files` and pointer moves egui gets elsewhere; they must be set each frame. `STerm::drag_out`
  hands a drag to the compositor once the pointer leaves the window with the button down. The compositor then keeps the
  button's release, so `feed` tells egui of one. A drag that comes back is still the panel's (`Event::Enter { own }`).
- All of it has to go through the one `wl_data_device` egui-winit's clipboard makes: `vendor/smithay-clipboard/README.md`
  says why. That crate is patched in with `[patch.crates-io]`; a change there can break copy and paste, so try both.

### Closing (`src/app/closing.rs`)

What the user closes goes through `STerm::ask_close(What)`, never `close_pane` or `close_tab` (those are for a pane whose
program ended, and for what was asked about already: a worktree's removal, the assistant's `close_pane`). The window's ×,
`Ctrl+Shift+Q` and the compositor all arrive as `close_requested`, which `STerm::close_requested` cancels (`CancelClose`)
while something runs and `Config::window_close` is `Ask`. `jobs` says what runs: one read of /proc, and the shell's jobs by process group, in front or in the
background; `harmless` is the list of programs that hold nothing and never ask, so add only what loses nothing. Set
`closing.sure` before a `ViewportCommand::Close` that nobody is there to confirm (screenshot mode does). A SIGTERM or the
compositor going away asks nothing.

### History (`src/history.rs` + `src/app/history.rs`)

`close_pane` records the pane (or its whole tab, when it's the last pane there) before `drop_pane` removes it;
`close_tab` records the tab once and then uses `drop_pane`. Anything that closes panes without the user meaning to
(the untouched first pane a restored session replaces) must call `drop_pane`. A pane whose shell has exited can't be
read from `/proc` any more, so `history_tick` reads every pane every 2 s into `HistState::live` and the entry is made
from that. Claude Code's conversation id comes from `~/.claude/sessions/<pid>.json`, keyed by the foreground process
group (`Pane::foreground_pgid`); Codex's from the rollout file it has open. Both are read only. Restoring runs the
agent's resume command, but only types other programs' command lines without Enter. Ids are checked to be uuid-like,
and lines with control characters are dropped, because all of it is typed into a shell.

`~/.local/share/s-term/history.json` is shared by every window: each change re-reads it, edits and writes it back.
Each window also keeps `sessions/<pid>.json` with its open tabs (`History::keep_session`), written by a thread of its own
(`s-term-session`), which reads the panes' text itself every 20 s through a `Reader` each: that way a killed window comes
back with its text, also one that was hidden; `on_exit` turns the tabs into a session entry, and at
startup `adopt_orphans` does the same for windows that died without `on_exit`. Screenshot mode keeps the history in
memory and never touches these files.

### Ask S-term (`src/assistant/` + `src/app/ask.rs`)

- `assistant::start` runs the conversation loop on a worker thread (at most `MAX_STEPS` = 30 tool rounds). The
  system prompt and the tool schemas are in `assistant/mod.rs`.
- The UI thread owns the panes, so the worker can't run tools itself. It sends `Event::Tool(call, reply_sender)` and
  waits. `STerm::ask_tick` (`app/ask.rs`) queues the calls, and `run_tool` either runs one right away or holds it as
  `Pending` until the user approves (unless `config.ai_auto_run` is on). `check_waiting` decides when a command has
  finished: the shell is back in the foreground and the output has stopped changing.
- `provider.rs` speaks one `Turn` format to Anthropic, OpenAI and Gemini over plain HTTPS (`ureq`). An assistant
  turn keeps the provider's raw reply and sends it back unchanged to the same provider, because thinking blocks and
  thought signatures must round-trip. After a provider switch, turns are rebuilt from text and tool calls.
- API keys live in `~/.config/s-term/keys.json` (mode 0600), kept out of `config.json` on purpose. If no key is
  saved, the provider's env var is used (`keys.rs`).
- To add a tool: add its `ToolDef` in `tools()`, a line in `describe()`, and its handling in `ask.rs`
  (`run_tool`/`execute`). Decide whether it needs approval. Reads run right away, while anything that types, runs
  commands or closes panes asks first.

### Rendering and look

- `render.rs` paints the grid cell by cell with a `GlyphCache` of laid-out single glyphs. `ensure_metrics` snaps cell
  sizes to whole physical pixels.
- The look is the `s-style` crate, its own repo next to this one (`../s-style`, a path dependency; see its
  CLAUDE.md), which S-study uses too, so a change there shows in both apps: `theme.rs` (a `Theme` holds the 16-color terminal palette and the UI chrome colors derived
  from it; a new preset needs an entry in `PRESETS` and a match arm in `Theme::preset`), `glass.rs` (frosted surfaces,
  backdrop, pick pill, orb), `icons.rs`, `fonts.rs` (the bundled font bytes) and `brand.rs` (the scorpion glyph and
  badge). `src/theme.rs`, `src/glass.rs` and `src/icons.rs` re-export it; `src/theme.rs` adds `TermColors`, the
  256-color and OSC lookups only a terminal needs. Keep `s-style` free of terminal types (it has its own `Rgb`).
- The window is frameless and transparent by default. `chrome.rs` draws the rounded corners, the title bar and the
  edge-resize handling. `config.system_titlebar` switches to native decorations.
- The Ask popup can open in its own OS viewport (`show_viewport_immediate`, id `s-term-ask`), so the terminal stays
  usable while it is open.
- Fonts (JetBrains Mono, Inter) are embedded with `include_bytes!` in `s-style`. `assets/icon/app-64.rgba` and
  `../s-style/assets/glyph-256.rgba` are raw RGBA8 (64×64 and 256×256), also embedded at compile time. If you
  change the icon, regenerate them.
