# ⚡🦂 S-term

A modern terminal for Linux, written in Rust.

Arrange your work in splits and tabs, see your repo's changes and files without leaving the terminal, start a
project's commands with one click, and reopen anything you closed. If you use AI coding tools, S-term can also show
their context and plan limits, resume their conversations in reopened tabs, and give you an assistant that reads your
panes and runs commands once you say OK. All of that is optional.

- **Splits and tabs**: Terminator-style splits with an animated layout, pane maximize, and typing broadcast to every
  pane in a tab
- **It runs on without its window**: close the window, or lose it, and what runs in your panes goes on. Open S-term again
  and it is all where it was. S-term can restart into a new build while your agents work
- **Tell an agent from the roster**: answer it, reply to it or give a new one its task without leaving the pane you are in
- **Review**: everything your agents changed, committed or not, in one scroll beside the pane that changed it, which stays live. Each agent's files come
  together, in colour, with the changed words marked. Leave remarks on lines and send them to the agent in one go, then
  stage and commit there
- **Pictures in the terminal**: plots and images printed with the Kitty, iTerm2 or Sixel protocols show in the pane
- **Files and viewer**: the focused pane's project tree, and a viewer for files, Markdown and images
- **A branch for each agent**: say what is to be done, and an agent starts on it on a branch in a folder of its own, so
  several can work on one repository at once. S-term asks about the folders that are left over, and cleans them up
- **Launchpad**: save the commands that start a project (say `npm install`, then `npm run dev`) and run them in a new
  tab with one click
- **History**: reopen closed tabs, panes and your last session with their folders, splits and recent scrollback. Claude
  Code, Codex and Antigravity conversations resume.
- **One box to go anywhere**: panes, files, folders, branches, commits, commands, settings, closed tabs and what your panes printed, in
  one search
- **Output you can read back**: each command stands on a band of its own and says how it ended and how long it took. Copy its
  output with a click, or fold it away
- **A useful empty pane**: start an agent, go on with a conversation or open a recent folder with one click
- **What it did while you were away**: back at an agent, its pane says how it stands, what it cost and what it edited
- **A roster of who is in each pane**: every agent once, with a colour of its own, what it does, for how long and what
  it has changed (`+120 −8`); the row of one that waits for you opens into a card with the answer buttons
- **Nine themes**, two of them light for a bright room (S-term can follow the desktop's light and dark), a matte frame and stage of its own, and settings that apply as you change them
- **Ask S-term** (optional): an assistant in the island at the top that reads your panes, opens new ones and runs commands with
  your approval. Bring your own Anthropic, OpenAI or Gemini API key.
- **AI usage** (optional): whether your plan lasts, and which conversation is eating it, for Claude Code, the
  Codex CLI and the Antigravity CLI

S-term uses [`alacritty_terminal`](https://crates.io/crates/alacritty_terminal) for terminal emulation, scrollback
and the PTY, and [`egui`/`eframe`](https://github.com/emilk/egui) for the window and everything drawn in it.

## Contents

- [Install](#install)
- [The window](#the-window)
- [Panes and tabs](#panes-and-tabs)
- [Ask S-term](#ask-s-term)
- [Side panel](#side-panel): [Files](#files), [Review](#review), [Source control](#source-control), [Branches and worktrees](#branches-and-worktrees), [Launchpad](#launchpad),
  [History](#history), [Agents messaging each other](#agents-messaging-each-other), [AI usage](#ai-usage)
- [On your phone](#on-your-phone)
- [The box](#the-box)
- [Settings](#settings)
- [Shell prompt](#shell-prompt)
- [Keyboard and mouse](#keyboard-and-mouse)
- [Files and privacy](#files-and-privacy)
- [Command line](#command-line)
- [Development](#development)

## Install

S-term runs on 64-bit Linux, since it reads `/proc` to follow each shell's folder and the program running in it.

### Download a release (no Rust needed)

Each [release](https://github.com/SebParoc/s-term/releases) has a tarball with the app and an install script. It
runs on any distribution with glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36 and later. With the GitHub
CLI (it uses your GitHub login, which a private repo needs):

```sh
gh release download --repo SebParoc/s-term --pattern '*-linux.tar.gz'
tar xzf s-term-*-linux.tar.gz
./s-term-*-linux/install.sh
```

Or download the `.tar.gz` from the releases page, extract it, and run the `install.sh` inside. The script copies
`s-term` to `~/.local/bin` and adds the icon and the app menu entry, so you can
delete the downloaded files afterwards. To update, do the same with the newest release.

### Build from source

You need a recent stable Rust toolchain (from [rustup.rs](https://rustup.rs) or your distribution), a C compiler for
the bundled SQLite (`sudo dnf install gcc` or `sudo apt install build-essential`), and git.

```sh
git clone https://github.com/SebParoc/s-term.git
git clone https://github.com/SebParoc/s-style.git   # the shared look, built in from ../s-style
cd s-term
./scripts/install.sh
```

The script builds the release binary, links `~/.local/bin/s-term` to it, and adds the icon and the app menu entry.
The app runs straight from `target/release` in your clone, so keep the folder where it is. Every
`cargo build --release` updates the installed app (reopen S-term to see the changes), and
`git pull` (in both clones) `&& ./scripts/install.sh` updates everything. To try S-term without installing it, run
`cargo run --release`.

### After installing

S-term is in your app menu, ready to pin to your dock. It uses `git` for Source control and `xdg-open` to open files
in other apps. `install.sh --uninstall` removes it again. Your settings and History stay in `~/.config/s-term` and
`~/.local/share/s-term` until you delete those folders.

In GNOME Files (Nautilus), right-click a folder, or the background of one, and pick **Open in S-term** for a new window
there. Files only loads such entries through `nautilus-python`, so install that once (`sudo dnf install nautilus-python`
or `sudo apt install python3-nautilus`) and restart Files with `nautilus -q`.

The first time S-term starts, it turns on the AI coding tools it finds here, and *Start working* (`Enter`, or `Esc`) is all there is to press.
*Set it up first* asks which of them you use and which provider the assistant should talk to; both can be changed later in Settings.

## The window

Two surfaces: a darker frame with the **roster** down its left side, and one lighter sheet, the **stage**, that holds
the panes. There is no title bar, tab strip or status bar.

- **The roster** says who needs you, and under that who is where and what they are doing, each once.
  - **A section per project**, in the order they were opened, which never changes by itself; worktrees of one repository
    stand together. Its heading has the branch and how many files aren't committed (click that to review them, whichever
    project you are in), and a **+** that opens a session there. Every pane is under the project *it* works in, also when a
    split tab spans two. Folders outside a repository are under *Home*, or their own first folder.
  - **A row per pane**, with a name that no command changes and, under it, the latest thing that happened. An agent (Claude
    Code, Codex, Antigravity) has a tile in its own colour with its tool's glyph (dimmed while it is idle), its task, since
    when, and a mark for its state (a turning arc while it works, a tick when it's done); under them what it is at
    (*Editing model.py*) and **what it changed**: the lines added and removed in the files it edited that aren't
    committed yet, or how many files. Click that figure to see them in Review. What its conversation has cost is in the tooltip.
    A shell is called by its place in the project (*Shell*, *src*, *src 2*), and under that is the command it runs, for
    how long, or the last one it ran, how long ago, and `exit 2` when that failed.
  - The focused pane is raised, and the panes of a split tab are tied by a line at their left, in the accent for the tab on
    the stage. A dot marks a pane with something you haven't seen (a bell, a command that ended). Click a row to go to that
    pane, double-click it to give it a name of yours (in a split tab, that pane's own), drag it to another place in its project, middle-click a tab's only pane
    to close it, and right-click for the rest. `Alt+1`…`Alt+9` and `Ctrl+PgUp`/`Ctrl+PgDn` go through the tabs as the roster
    lists them; hold `Alt` for a moment and the rows show their numbers. Agents in other S-term windows follow under their own heading: click one and its window comes to the
    front, at that pane, even from minimised.
  - **Who needs you** stands first, over the projects, whichever project or window it is in: a card per agent that waits on a
    question, the one that has waited longest on top, then one per agent that failed. A card has the question as the
    screen asks it, how long it has waited, and the answers as buttons (*Allow*, *Deny*, *Always for cargo test*…); S-term
    presses the keys you would, checking before each that the same question is still there. **`Ctrl+Shift+1`, `2` and `3`
    answer the top one from any pane**, by the numbers the agent gives its answers, and your pane keeps the keyboard; hold
    `Ctrl+Shift` to see them on the buttons. An agent stopped by an error stays until you press *Try again*, write to it
    or put it away with its ×. The number in the head is that of these cards: click it, or press `Ctrl+Shift+J`, to go to
    them in turn; with an arrow in it, the cards are scrolled out of view, and a click brings them back. Nothing comes, goes or moves while the pointer is on the list, also after you click an answer, and a card that has just opened takes a click
    only once it stands still. When there isn't room for all of them open, those that have waited longest are; rest the
    pointer on another to open it.
  - **An agent whose program ended** keeps its row, its name and its colour until something else runs in that pane, with
    *Start again*, which goes on with the same conversation. One that quit with an error is a card like the others.
  - **Tell an agent from its row:** a question without a menu has a field for your answer in its card, and **Reply** opens
    one on an agent that has finished (point at an idle one, or one with much to say, for it). `Enter` sends, `Shift+Enter` begins a line, `Esc` goes
    back to the pane. S-term types it into the agent's input box and checks that it stands there before it presses
    `Enter`; what couldn't be sent stays in the field, with why. `Ctrl+Shift+M` opens the field of the agent that most
    needs a word. Agents in other windows need [*agent messages*](#agents-messaging-each-other) on in Settings.
  - A new agent takes a colour no other agent wears, in this window or another, and keeps it. There are ten, none
    near the amber, red and green that say waiting, failed and done.
  - **New session** (`Ctrl+Shift+T`) opens a tab. Drop folders or files on it to open a tab in each. **New task**
    (`Ctrl+Shift+Y`): write what is to be done, and an agent starts on it, on [a branch of its own](#branches-and-worktrees)
    or here. Both stay in view under the list.
  - **The foot:** what is left of the plan limit that presses most and when it resets, over a bar that drains, and what today
    has cost at API prices. It is quiet while the plan lasts, and amber when it won't. Click it for
    [AI usage](#ai-usage), which tells the same figures in the same words. The gear opens Settings.
  - Drag the roster's edge to make it 220 to 480 px wide; double-click it to go back. A long name takes a second line.
  - Under 940 px wide (1180 with the inspector or Review open) the roster becomes a rail: how many need you, a tile per
    agent in its colour, an icon per shell under their project's name, New session and New task, what is left of the plan and today's cost. Rest the pointer on a tile and its row opens beside it, with its question, its
    answers and the field.
- **The stage's head:** what the focused pane is about (an agent's task, a name you gave) and the folder it is in, when that isn't
  the project's own; the project and its branch are in the roster, and here only beside the rail. The **island** in the middle, always in
  the same place (click it, or `Ctrl+Shift+P`, for [the box](#the-box) that goes anywhere; it says when S-term is working
  or waiting for your OK), **Files · Review** (with a dot when files changed; how many, the roster says), **⋯** with History, Launchpad and AI usage (a green dot
  while a launcher runs), and the window buttons (close; minimize and maximize
  are optional). Drag the head's empty space to move the window, and double-click it to maximize. Settings →
  Appearance → *System title bar* uses your desktop's title bar instead.
- **The inspector:** the side panel's views as a sheet at the stage's right. Drag its left edge to resize it.
- **A pane's header** (in a tab with several) has the tile and the name its row has. It names the project only when that
  isn't the focused pane's.

## Panes and tabs

- **A new pane** has a page under its prompt until you type in it. First what to go on with: the last conversations and closed tabs of
  the project it is in, the newest first (one that is still open leads to its pane). Then what to start: your agents, a new task,
  the project's launchers. Then your other projects, the open ones first and then those you worked in lately. When there is none of
  that yet, it has three things to try instead. A small pane has fewer of each. A click types the line
  you would (`cd …`, `claude --resume …`) and runs it, and only in the pane that has the keyboard: in another it just gives it
  the keyboard. *Hide*, or Settings → Appearance → *Offers in a new pane*, turns the page off. By keyboard, [the box](#the-box)
  finds the same projects.
- **The shortcuts:** hold `Ctrl+Shift` for a moment and a card shows what each key does with them, as they are bound
  now. Any key puts it away. Settings → Keybindings → *Show the shortcuts* turns it off.
- `Ctrl+Shift+E` splits side by side and `Ctrl+Shift+O` splits top and bottom. The new pane opens in the focused
  pane's folder. Drag a divider or press `Ctrl+Shift+Arrows` to resize, and press `Alt+Arrows` to move focus.
- **Move a pane** by dragging its title bar onto another pane: near a side it takes that half of the other's place, in the middle
  the two change places, and what letting go would do shows as you go; on a row of the roster, it goes to that tab. `Esc` leaves it where it was. `Alt+Shift+Arrows` do it from
  the keyboard: the pane changes places with its neighbour that way, or goes along that whole edge when there is none. The
  right-click menu and [the box](#the-box) also send a pane to a new tab or to another one. What runs in it goes on.
- `Ctrl+Shift+X` maximizes the focused pane, and pressing it again restores the layout.
- `Alt+A` sends what you type to every pane in the tab, and `Alt+O` stops.
- `Ctrl+Shift+T` opens a tab in the focused pane's folder (or your home folder: Settings → Terminal → *New tabs open
  in*). `Ctrl+Shift+N` opens a new window in that folder.
- `Ctrl+Shift+W` closes the pane, and `Ctrl+Shift+R` brings it back (see [History](#history)). Closing the last pane
  closes the window.
- **Closing the window ends nothing.** When something runs in it, S-term asks: **Keep them running** (`Enter`), end them, or
  cancel; *Do this every time* settles it (also in Settings → Terminal → *When the window closes while something runs*). What
  you keep runs on without a window: open S-term again and it is back, the same tabs, splits and scrollback, the same
  processes. Started in another folder (from a file manager, or with `cd`), it opens a tab there too. It is the same after a
  crash or a `kill` of the window. While no window is open, the desktop still tells you
  when an agent waits or a command ends, and a click opens S-term. Logging out ends it all (then the
  [session](#history) can be reopened).
- **Restart into a new build:** when S-term's program is replaced while it runs, a card offers to restart, and *Restart
  S-term* is in [the box](#the-box). Your panes don't notice.
- **Closing a pane or a tab where something still runs** asks first: a dialog names what would end, such as an agent, a
  server, a training run, an editor or a job in the background, with what it is doing and for how long. `Enter` and `Esc`
  keep it open, and when everything in it ends meanwhile it closes by itself. Idle shells close at once, and so do programs
  that hold nothing (`less`, `man`, `htop`, `tail -f`, `git log`, and `tmux`). Settings → Terminal → *Ask before closing
  something that runs* turns the question off.
- **Click in the command you are typing** and the cursor goes there, on wrapped lines too, in bash, zsh and fish. A click past
  its end goes to the end, and one on the prompt to the beginning. It never types into a program that runs, and the click that
  gives a pane the keyboard or lets go of a selection does only that.
- **Emoji** are in colour, in two cells, with the ones made of several (👩‍💻 👍🏽 🇮🇹 1️⃣) as one picture; copying gives all their
  characters. They come from the colour emoji font your desktop uses (Noto Color Emoji on most); without one they are outlines
  in the text's colour. Characters that are text unless a program asks for the emoji (✔ ✳ ▶ ™) stay text.
- **Ligatures:** `=>` `!=` `===` `->` and the like are drawn as one sign where the font has them, as JetBrains Mono does. Each
  still takes its own cells, and they come apart under the cursor. Settings → Appearance → *Ligatures* turns them off.
- **Pictures** show in the panes and scroll with the text: the Kitty graphics protocol (`kitten icat plot.png`, matplotlib's
  kitty backends), iTerm2's inline images (`imgcat`) and Sixel (`img2sixel`, `chafa -f sixel`). Animations show their first
  frame.
- **Drag and drop:** drop files from another program or from [Files](#files) on a pane to paste their quoted paths. Claude Code turns a pasted image path into an
  attachment. Drop a single folder on a pane that's at an empty prompt to `cd` into it. Drop folders on the **+** to
  open a tab in each one.
- **Copy and paste:** `Ctrl+Shift+C` and `Ctrl+Shift+V`. Plain `Ctrl+C` interrupts as usual, and plain `Ctrl+V` goes
  to the program, so Claude Code can paste an image from the clipboard. Turn on Settings → Terminal → *Copy on
  select* to copy as soon as you select.
- **Pick text without the mouse:** `Ctrl+Shift+Space` puts a letter on every path (with its line), address, git hash, uuid,
  branch, number and quoted piece in the pane, the lowest first. Type the letter to copy it, with `Shift` to open it (a file in
  the viewer, an address in the browser, a commit in Review), or with `Alt` to type it where the cursor is. `Esc` or any
  other key leaves; nothing you press meanwhile reaches the shell.
- **Find in scrollback:** `Ctrl+Shift+F` opens a floating search bar on the focused pane (prefilled from your
  selection if you have one). Matches highlight across wrapped lines; press `Enter` / `Shift+Enter` to step through
  them, toggle `Aa` for case sensitivity, and press `Esc` to close. When it isn't in this pane, the bar names one that has it,
  and `Enter` goes there.
- **Links:** hold `Ctrl` and hover a web address, an OSC 8 hyperlink, a file or a folder to underline it, then
  `Ctrl+Click`: an address opens in your browser, a file in the [viewer](#the-viewer) at its line, and a folder shows in
  Files. They are found as programs print them: `src/app.rs:42:7`, `app.rs(12,5)`, `File "x.py", line 3`,
  `app.rs#L42`, bare names, quoted names with spaces, and paths from the top of the repository when the pane is in a
  folder of it. **Right-click** a link for the rest: copy it, edit the file, open it with its program, open its folder in the
  file manager, or show it in Files.
- **Which agent needs you:** S-term speaks the Program Status Protocol (OSC 7501), through which Claude Code (2.1.295
  and later) and the Antigravity CLI say whether they are working, waiting for you (for a permission, an answer or a
  sign-in, with the question) or done. A tab shows its agent's icon, split or not, with a turning arc while it works
  and an amber dot while it waits, on the active tab too; the window title starts with "(2 need you)"; the
  notification carries the question. `Ctrl+Shift+J` goes to the agent that has waited longest, then to one that
  failed or finished, in any tab or window; pressed again, to the next, until each has had its turn. A hidden or minimised window still notifies and still answers the
  programs' queries. Programs that don't report their state get S-term's guesses, as before.
- **While you were away:** back at an agent after a minute and a half or more, in another tab or another program, its
  pane has a line at its top with what happened meanwhile: what it finished, its replies and their cost, and the files
  it edited (one that needs you has its card in the roster instead). Click a file to see it, or *All … changes* for them in Review. The note goes when you type there.
  (Replies and files come from the agents' own logs; Antigravity's don't name files.) Settings → Terminal → *What an agent
  did meanwhile* turns it off.
- **Background attention & notifications:** when a bell rings, an AI agent (Claude Code, Antigravity or Codex) finishes
  a turn, or a long-running command finishes in an inactive tab or split, a glowing badge appears on that tab/header
  (green on success, red on failure, with duration and exit code). Inside S-term a
  5-second frosted glass toast fades in at the bottom-right; when S-term is unfocused it sends a clickable desktop
  notification (using Wayland `xdg_activation_v1` to raise the window) with a selectable sound preset (Deep bubble,
  Steam, Blip, Micro triad, Flourish, or Rhodes) in Settings → Terminal → *Notifications*.
- **Commands and their output:** in bash, zsh and fish, with [nothing to install](#shell-prompt), each command's line stands on a faint band (red when it
  failed), with a mark beside it and, at its right, how long it took (and its exit code when it failed). Point at a command for
  buttons that copy its output or fold it to one line. Scroll back through a long output and its command stays at the
  top: click it to go there. *↓ … more lines* at the bottom right goes back to the end. The right-click menu has the same
  for the command under the pointer, and *Type it again at the prompt*. Settings → Appearance → *Mark each command* turns
  the marks off.
- **Prompt navigation & output copy:** `Ctrl+Alt+↑/↓` jumps between shell prompts in scrollback, and `Ctrl+Shift+L`
  copies the last completed command's output. Right-click any pane (hold `Shift` in mouse-capturing apps) for Copy,
  Paste, Split, Find, Clear scrollback and **Ask S-term about selection** (`Ctrl+Shift+A`).
- `Shift+Enter` types a newline without submitting, in Claude Code and tools like it.

Each pane can have a title bar with the tile and the name of its row in the roster (and its place, when that isn't the one at
the top): always, only when the tab has splits, or never. Panes
without focus can be dimmed. Both are in Settings → Appearance.

## Ask S-term

Click the island at the top of the stage and type a question or a task, like "why did my build fail?", "what's using
port 8080?" or "open a pane on the right and start the dev server", then pick **Ask S-term**, which
comes first when it reads like a question: it is [the box](#the-box) that searches everything else too. (The row is there once
you have given it a key, below; until then `Ctrl+Shift+A` opens where Settings takes one.) The conversation opens in its own small window that stays on top and can be
moved anywhere, so you can keep using the terminal while the assistant works. Drag its header to move it, and drag an
edge or corner to resize it. It keeps that size (saved across restarts), and a long conversation scrolls inside it.

The assistant sees your tabs and panes and the last lines of the focused pane, and it has tools to:

- list the tabs and panes, and read any pane's text, scrollback included
- open a pane to the right or below, or a new tab, and focus a pane
- run a command in a pane that's idle at a shell prompt, and read the result
- type into a running program, for example to answer a prompt
- close a pane

Reading and opening panes happen right away. Running a command, typing and closing a pane wait for your OK: the
command shows up in the conversation, where you can edit it and press **Run** (or `Enter`), or **Skip** it. Settings
→ Assistant → *Run commands without asking* lets the assistant act on its own. It won't type into a pane that's busy
with another program, such as an editor, a server or an agent, unless you ask it to. It opens a new pane instead.

**Setup:** pick Anthropic, OpenAI or Gemini in Settings → Assistant and paste an API key. Keys are saved to
`~/.config/s-term/keys.json`, readable only by you. Without a saved key, S-term uses `ANTHROPIC_API_KEY`,
`OPENAI_API_KEY`, or `GEMINI_API_KEY` / `GOOGLE_API_KEY`. The model picker lists the models your key can use.
Anthropic defaults to Claude Opus 5.5, and the others use the newest model unless you pick one.

**Privacy:** nothing is sent until you ask something. Each message goes to the provider you picked, with the list of
panes and the focused pane's last 40 lines. The assistant reads other panes only through its tools, and every tool
it uses is listed in the conversation.

## Side panel

`Ctrl+Shift+B` opens Files in the side panel (the inspector at the stage's right), or closes the panel, whatever is in it.
The stage's head has Files and Review; its **⋯** has History (`Ctrl+Shift+H`), Launchpad (`Ctrl+Shift+S`) and AI usage (`Ctrl+Shift+I`). The panel follows the
focused pane's folder and refreshes about once a second on a background thread. It never takes git's index lock, so
it won't get in the way of git commands an agent is running.

### Files

What is new in the focused pane's project, and its tree. The first line says how many files changed; the folders that hold
them are open from the start (unless that would add more than a dozen rows or so, or you closed them), and each says at the right how it
changed (`new`, or git's `M`, `D`, `R`) and its +/− lines. Git-ignored files are dimmed (or hidden, see Settings → Files).

- **Changed**, beside the search, shows only what changed, deleted files too.
- **Under the pointer** a file has its change in Review (or your editor, when it has none) and its path for the terminal; a folder
  has a new file and a terminal there.

- **Click a file** to see it in [the viewer](#the-viewer). `Ctrl+Click` and `Shift+Click` pick several rows, to drag them or
  right-click them together.
- **Go to file:** `Ctrl+Shift+G`, or the field above the tree, searches every file of the project and of the folders beside
  it. Part of a name, some of its letters in order (`apprs`) or words of the path (`side view`) will do. `↑` and `↓` choose,
  `Enter` opens, `Shift+Enter` types the path into the terminal, and `Esc` clears it. If the panel was closed, it closes again once
  you have chosen.
- **Drag files:**
  - onto a folder in the tree, to move them there. With `Ctrl`, to copy them.
  - out of the window, into your file manager, a browser or any program that takes files (on Wayland; not on X11).
  - from another program into the tree, to copy them into the folder you let them go on. A closed folder opens when you wait
    over it.
  - onto a pane, to paste their paths, or onto the viewer, to see them.
- **New files and folders:** the button in the heading and its **⋯** menu, or right-click a folder. `sub/name.txt` makes the folder too.
- **Right-click** a row to edit it, open it with its program, open its folder in the file manager, open a terminal there,
  insert or copy its path, rename it, duplicate it, or move it to the trash. Nothing is ever overwritten, and the notice
  that follows has an **Undo**.
- **Other folders:** **⋯** → *Go up to…* shows the folder above the project. There, a line at the top has the path, whose
  folders you can click, and the arrow back to the pane's folder.
- **Middle-click a file** to type its path into the terminal.
- **More folders:** add one from the **⋯** menu in the heading, by right-clicking a folder, or in Settings →
  Files. Each folder gets a section under the focused pane's project, which you can fold or remove. Drag the line
  between two sections to resize them, and double-click it to reset.

### The viewer

Files, Markdown and images show at the stage's right, beside the pane you are in, which stays live and keeps the keyboard: you
go on writing to an agent while you read. It reads the file again whenever it changes. Files stays open at its right when there
is room for the three (the tab's other panes are strips, as beside [Review](#review)); else, and over Review, the file takes that place, with the way back (*← Review*) at its left. In a narrow
window it has the stage to itself, and `Esc` goes back.

- `Ctrl+Shift+K` closes it, and shows the last file again. The arrows under the name go through the files you read. Drag the
  edge between it and the pane to share the room out.
- The button is for working on it: **Edit** opens your editor (the one in Settings → Files, or else `$VISUAL` or `$EDITOR`; one
  that runs in a terminal gets a pane beside the focused one), and for Markdown it is the program your desktop uses for it, by
  name (*Open in S-docs*; S-docs too when it is installed and the desktop has another). The rest is in **⋯**: its folder, its path, a copy, the folder's previous and next file.
- **Formatted Markdown** is for a quick look. A mermaid diagram is a card that names it (*Flowchart, 4 lines*), with the way to
  the program that draws it (when yours for Markdown is more than a text editor) and its source, folded. A picture that isn't there says its name and *not found*, and
  one on the web is a link: S-term fetches nothing. Tasks show what is done.
- Click a folder of the path under the name to see it in Files.
- The switch changes between the file (Markdown: formatted or source) and *Changes*, which shows what changed in it in [Review](#review).
- Click in it, and `PageUp` and `PageDown` scroll it and `Ctrl+Shift+F` finds in it, until you type in the pane again. With the
  stage to itself it also has the arrows, `Space`, `Home` and `End`, `Ctrl+F`, `Alt+Z` (wrap long lines), `Alt+↑/↓` (the folder's
  previous and next file) and `Alt+←/→` (back and forward).
- Select text as in a pane, and `Ctrl+C` copies it; once you typed, `Ctrl+C` is the pane's. `Ctrl+Click` follows an address or a path in the text.
- **Write to the agent:** select lines, and a field under them sends your comment, with the file and the lines, to the agent
  in this window that works on the project. The one that edited the file comes first; click its name for another. It is typed
  into the agent's input box and sent.
- PNG, JPEG, GIF, WebP, BMP and ICO files show as images: scroll to zoom, drag to move, double-click for its own size and back.

### Review

`Ctrl+Shift+D`, or **Review** in the stage's head: every change since the last commit in one scroll. It shares the
stage with one pane, the focused one or the agent's you filter it to, which keeps at least 80 columns, stays live and keeps
the keyboard, so you can answer an agent while you read what it did. When the tab's
other panes have no room for 80 columns each, they stay in sight as strips under that one: who is there, how it goes, and the last
lines on its screen, live. Click one (or `Alt+↓`) and it is the big one; the two swap places. Closing Review, or the **+2** on the
last strip when there are more, shows them all as they were. Drag the edge between the two to
share the room out, and double-click it to reset. In a narrow window Review has the stage to itself, and `Esc` goes back.

- **Its first line** says how many files changed, how many of them you read, and their lines.
- **What was committed too:** an agent that commits as it goes leaves nothing uncommitted to read. The pill under that line
  goes from *Not committed* to **This branch** (all it has that the main branch hasn't, with what isn't committed) or to one of
  the last commits. When nothing is uncommitted, a button offers it. These are read and remarked on like the rest, but not staged,
  discarded or committed.
- **Another project:** the same pill lists the others open in this window, with their branch and what isn't committed there:
  choose one to review it while your pane stays where it is, and send its agents your remarks. The pill names it then. Closing
  Review, or going to a pane of another project, ends that. With nothing to review here, the projects that have something are a
  click away.
- **By agent:** the files each agent edited come together under its tile and name. Click that in the list to see only its files,
  and the commit box then takes only those; again for everybody's.
- **Reading:** code has its colours, and in a line that changed the words that differ are marked. `Ctrl+Shift+PageDown` and
  `Ctrl+Shift+PageUp`, or the arrows, go to the next and previous change. New pictures show as pictures. A long diff
  (over 600 lines, or a log or a lock file over 80) starts folded. Of a new file of thousands of lines Review shows the first
  5,000 (or half a megabyte) and says so; open the file to read the rest.
- **Read** folds a file away and counts it. If it changes again, it comes back and says so.
- **Remarks:** the **+** at a line's left, or select some lines and *Write a remark*. `Enter` keeps it, `Shift+Enter` begins
  a new line. Remarks wait under their lines, and move with them, until **Send to …** types them all into the agent's input
  box as one message, each with its file and lines. They go to the agent that edited the file; with several agents in the
  project, click the name on a remark for another. **Copy** takes them anywhere else.
- Select text and `Ctrl+C` copies it; with nothing selected, or once you typed, `Ctrl+C` goes to the pane as always.
- **Stage** and **Discard** (or **Unstage**) show on the change under the pointer, or the one `Ctrl+Shift+PageDown` went to, and
  on a file's heading for all of it. Discarding has an **Undo**. A partly staged file shows both halves.
- **Commit** from wherever you are: `Ctrl+Shift+Enter` puts the cursor in the message (it opens Review if need be), and
  `Ctrl+Enter` there commits and gives the keyboard back to the pane.
- The list of files is at the left with the commit box; with less room it is at the top of the scroll, and the commit box under
  it all. The panel button in the heading leaves only the list, in a narrow panel; *Read them in Review* there brings it back.

### Source control

What Review's list, the narrow panel and the commit box have in common. The first line says how many files changed; under it are
the files, the most recently touched first, with their folder and their +/− lines, staged ones apart from the rest (or each
agent's together). A tick marks those you read. Click a file to see its changes in Review. Over a row there are buttons to stage
or unstage it and, last, to throw its changes away (a new file goes to the trash).

- **Commit:** write a message (`Ctrl+Shift+Enter` goes there) and press `Ctrl+Enter`. It takes the staged files, or every change when none is staged.
- **By agent:** when agents in your panes edited files here, pick one to see, and commit, only its files. Two agents in
  one folder don't end up in one commit. S-term knows the files from the agents' own logs (Claude Code's and Codex's; not
  Antigravity's), so what a command changed counts under *No agent*.
- **Publish, Push, Pull and Fetch** are beside it. Pull only goes forward: if both sides have new commits, it says so and leaves
  the rest to you.
- What you do here has an **Undo** in the notice that follows: a commit (until it is pushed), a discard, a staged part. Your
  hooks and commit signing run as usual.

**Recent commits** opens under the files: click one to read it in [Review](#review). A commit says when Claude or Gemini wrote it or co-wrote it, going by the
author or a `Co-authored-by` line. Right-click a commit to type or copy its hash, or copy its author.

### Branches and worktrees

Two agents in one folder share one branch and trip over each other. A git *worktree* is another folder of the same
repository with another branch in it, and S-term makes them, shows them and clears them away.

- **New task:** `Ctrl+Shift+Y`, or **New task** in the roster. Its title says which project it is for, and leads to the others that
  are open. Write what is to be done and press `Enter`: the agent starts with those words. A line under them says what is decided
  already: who does it, on which branch, from where. *Change* opens that, and who and where are remembered. The branch is named after
  the task until you type another name. Closed without starting, it opens again with what you had written; *Here* makes none, and with no task the agent (or only a terminal) just opens there. The folder is made beside the project (`shop` gets `shop-fix-login`), so paths like `../other-project` still
  work. Your `.env` files and Claude Code's local settings are copied there, or what a `.worktreeinclude` file lists.
- **Source control → Branches** lists every worktree and branch: what isn't committed, which commits aren't in the main branch,
  the size on disk and which agent works there. Click one to go to it, merge it, switch to it or remove it.
- **When the last pane in a worktree closes**, S-term asks whether you are finished with it (Settings → Files turns that
  off).
- **Clean up…** lists what is left over, also from Claude Code (`.claude/worktrees`). What is finished with is ticked: the
  work is in the main branch, nothing is uncommitted, git ignores nothing there but builds, and nobody used it today. Squash
  merges count too. One whose branch has commits of its own is listed apart, and not ticked. **Only delete builds** frees the space of `target/`, `node_modules/` and the like and keeps the worktrees.

Nothing is lost without a word: uncommitted files go to `git stash`, a branch with commits of its own stays unless you throw it
away, and the question names the ignored files that would go for good. A worktree another program is working in isn't
touched. **Undo** brings back worktrees and branches, but not ignored files or builds.

### Launchpad

The Launchpad starts projects in one click. A **launcher** is a folder plus the commands you'd type there every time,
for example `npm install` and then `npm run dev`. Click it and S-term opens a new tab in the folder,
waits for the prompt, and types `npm install && npm run dev`, so each command runs only if the one before it
succeeded. The output stays in a normal terminal tab, where you can watch it, type into it or press `Ctrl+C`. The panel's first
line says what runs and for how long, or how many there are to start here; those of this project stand before the others.

- **Make one** with the **+** in the Launchpad header, from [the box](#the-box), or by right-clicking a folder in
  Files or an entry in History. The editor fills in the name and folder from the focused pane's folder, and you
  type the commands, one per line. Blank lines and `#` comments are skipped. Leave the folder empty to run in whatever
  folder the focused pane is in. `Ctrl+Enter` saves and `Esc` cancels.
- **Run in** a new tab (the default), a split to the right, or the focused pane. *This pane* types into the focused
  pane only when it's idle at a prompt, and otherwise opens a new tab.
- **While it runs,** it stands first, its row shows the running program, its tab and for how long, and the tab is named after
  the launcher. Click the row to go to that tab; the button under the pointer stops it (`Ctrl+C`). A click later on reruns it
  in the same tab if that tab is back at its prompt.
- **Edit** and **Delete** are under the pointer too, and a deleted one can be taken back for a while (**Undo**).
- **Right-click** a launcher to restart it, go to its tab, close its pane, edit, duplicate, reorder or delete it, or
  copy the exact command line it types.
- Every launcher is also in the box as **Run: *name***.

Launchers are saved with your settings, in `~/.config/s-term/config.json`.

### History

History (`Ctrl+Shift+H`) has the tabs and panes you closed. The last one is at the top with its **Reopen** (`Ctrl+Shift+R`), the
others under it by day. Click one to see what was in it; **Reopen** and **Delete** are under the pointer, and a double click
reopens it too. With more than ten there is a search. A closed shell can't come back to life, so reopening starts new shells
from what was saved:

- **The layout, folders and scrollback:** a tab with splits comes back with the same splits, each pane in its old
  folder and with the name you gave it, and with what it printed last, in its colours, above the fresh prompt.
- **Claude Code, Codex and Antigravity conversations resume:** S-term types `claude --resume <id>` (keeping `--model`,
  `--permission-mode` and `--dangerously-skip-permissions`), `codex resume <id>`, or `agy --resume <id>` (keeping
  `--model`, `--mode`, `--effort` and `--dangerously-skip-permissions`). It finds the id while the agent runs, from
  Claude Code's `~/.claude/sessions/<pid>.json`, Codex's open rollout file, and Antigravity's presence lock.
- **Other programs are typed but not run:** a pane closed while running `npm run dev` comes back with `npm run dev`
  at the prompt, so you decide whether to press `Enter`.
- **The last session:** when a window closes with tabs open, and nothing in it was kept running, they become one *Session* entry. Next time S-term starts,
  a popup at the bottom offers to reopen them until you start typing. Turn on Settings → Terminal → *Reopen last
  session at startup* to reopen them without asking. Windows that crashed or were killed at logout are caught too, with
  their panes' text as it was at most 20 seconds before, because each window keeps its open tabs in
  `~/.local/share/s-term/sessions/<pid>.json`.

Right-click an entry to reopen a single pane as a split, copy its folder, make a launcher for it, or delete it. *Clear
history* at the end deletes everything. What was deleted can be taken back for 20 seconds (**Undo**, at the foot). A lone idle shell in your home folder isn't kept, and the list holds
the newest 60 entries.

History is saved in `~/.local/share/s-term/history.json`, readable only by you, since it holds folder names, command
lines and the last 200 lines or so of each pane. Turn it off in Settings → Terminal → *Remember closed tabs*.

### Agents messaging each other

AI agents in different panes can work together. Turn on *Let agents message each other* in Settings → AI tools, then
tell one of them, for example, "ask the Antigravity in the other pane to review this, with `s-term send`". These are
the commands it runs (`s-term --help` explains them too):

```sh
s-term agents                      # the agents in every S-term window, and their pane numbers
s-term read 2                      # the last 100 lines of pane 2 (`s-term read 2 400` for more)
s-term send 2 "Review src/app.rs"  # types a message to the agent in pane 2 and sends it
git diff | s-term send 2 -         # the message from stdin
s-term send --raw 2 /compact       # exactly this text, e.g. one of the agent's own commands
```

A message says which pane it came from, that an agent sent it and how to reply, so the conversation can go both ways.
For a pane in another window, use the `<window>:<pane>` that `s-term agents` shows.

- **Only agents:** only panes running Claude Code, Codex or Antigravity can be read or typed into, never a plain shell.
- **No blind Enter:** S-term presses Enter only once the message is in the agent's input box with nothing before it. If
  a dialog is open (a permission request, say) or you were typing there, the command fails and says why, so an agent
  can't approve something for another one by accident.
- **It's off by default** because any program you run can use these commands, and an agent acts on what it's sent.
- Each agent's own permissions still apply: Antigravity, for one, may ask you before it runs `s-term send`.

It works in panes opened after S-term was updated, so restart windows that were open before.

### AI usage

Usage tracking is optional. During setup, S-term asks which AI coding tools you use (Claude Code, Codex, Antigravity)
and turns on the ones it finds. You can change them in Settings → AI tools. Who runs where, and what each agent does or
asks, is in the [roster](#the-window). The panel (`Ctrl+Shift+I`, a click on the roster's foot, or **⋯**) answers one
question: can I go on, and what is eating it?

- **Its first line is the answer**, at the pace of now: *Claude lasts until it resets*, or *Claude runs out at 12:02*. Under
  it is what is left of each limit (Claude Code's 5 hours and week, Antigravity's groups), on a bar that drains; the mark on
  it is where an even pace would be. Amber means that it won't last.
- **Where it went:** what the last 5 hours, today or 7 days came to on the providers' pay-as-you-go APIs, in USD, beside a
  usual day, and which conversations cost most. Open one for its model, its context and *Go to its pane*. It's an
  equivalent, at Anthropic's, OpenAI's and Google's list prices (Claude Code's 1-hour cache writes and fast mode included):
  your plan bills differently.
- **By model** and **By day**, folded until you open them: each model's cost and tokens, and a calendar of the last months
  (all tokens, or those written, see Settings → AI tools). What you open stays open.

A model newer than S-term's price list goes by the nearest older model of its line (Opus 5.7 by Opus 5.6), and every
amount with such a price in it has a `≈`; its tooltip says whose price stands in. Tokens of a model with no line to go
by are never left out in silence: `$0.02 + 2.7M tokens unpriced`, or `5.3M tokens, no price yet`. That holds for the
roster's foot, each agent's cost and `s-term usage` too.

#### Your own prices

When a price is missing or changed, put it in `~/.config/s-term/prices.json`, in USD per million tokens:

```json
{
  "claude-opus-5-6": { "input": 4, "output": 20, "cache_write": 8, "cache_read": 0.2 },
  "gpt-6.4*": { "input": 2, "output": 10, "cache_read": 0.1 }
}
```

The key is a model's id as `s-term usage` prints it (a snapshot's date or an effort level after it don't matter), or the
start of one and `*`, for all that begin so; the longest that fits wins. `cache_write` may be left out: it is then what
`input` is. (Claude Code writes its cache for an hour, so for Claude give that price.) Your prices win over S-term's own,
and open windows take them in within seconds. An entry that can't be read is left out, and the panel says which.

Token counts come from Claude Code's transcripts in `~/.claude/projects`, Codex's session logs in `~/.codex/sessions`
and Antigravity's conversation databases in `~/.gemini/antigravity-cli/conversations`, all read-only. S-term also
keeps its own daily totals in `~/.local/share/s-term/usage-daily.json`, so your history outlives transcript cleanup,
and notes in `~/.cache/s-term/usage-claude.json` how far it has read each transcript, so a new window reads only what
was written since (each request's tokens, model and time, never what was said); `usage-agy.json` beside it does the
same for Antigravity's conversation databases. S-term itself never sends usage anywhere. The only request it causes is Antigravity's own quota check (see below).

#### Claude Code plan limits

Claude Code shares its plan limits and its exact context-window size only with its status-line command. To let
S-term read them, add this to `~/.claude/settings.json`:

```json
"statusLine": { "type": "command", "command": "~/.local/bin/s-term statusline" }
```

`s-term statusline` saves what Claude Code sends to `~/.cache/s-term/claude-status/` and prints a short line such as
`Opus 5.5 · ctx 42% · 5h 38% · week 12%`. Settings → AI tools shows whether the hook is connected.

#### Antigravity plan limits

Antigravity keeps its quota on Google's servers, not on disk, so S-term runs the CLI's own report,
`agy -p /usage --output-format json`, in the background: about once a minute while `agy` runs in a pane, and every 10
minutes otherwise. It's the same check `/usage` does inside `agy`. It uses no quota, and `--log-file /dev/null` keeps
it from leaving a log file each time. S-term never reads Antigravity's login. Turning Antigravity off in
Settings → AI tools stops it.

That check can't open a window over your work: it runs without a display and with programs in place of `xdg-open` and
the browsers that only fail (`~/.cache/s-term/no-browser`), for at most 20 seconds. If you aren't signed in, the AI usage panel
says so, and S-term doesn't ask again by itself: **Sign in** runs `agy` in a new pane, and the limits show up within a
minute or so of signing in there. **Try again** asks once more.

## On your phone

[S-viewer](https://github.com/SebParoc/s-viewer), an Android app with a small program on this PC, has a section with S-term's
panes: the list of them and what each is at, a pane with text that fits the phone, a line to write commands in, the keys a phone's
keyboard doesn't have, and buttons that answer what an agent asks. What you type there runs here. It can open new panes too, and
it starts S-term if no window is open.

- **One size at a time:** while the phone shows a pane, the pane has the phone's size, and says so here at its lower right corner.
  Type in it, or click that, and it has this window's size again. The phone then offers to take it back.
- **Hidden windows answer too**, and so does a locked PC. A PC that is asleep doesn't.
- **Who can do this:** S-viewer's program asks the phone for its PIN. On this PC, any program you run could use the same way in.
  Settings → Terminal → *Panes in S-viewer* closes it.

## The box

`Ctrl+Shift+P`, or a click on the island, opens one search over everything:

- **panes**, in any tab or window, by name, command, project or branch
- **projects**, open or worked in lately: the pane of yours that was used there last, else a new tab in it (or this pane goes there, if you haven't typed in it yet)
- **files** of every project a pane of the window works in, with its project's name at the right when it isn't the focused pane's
  (they open in the viewer), and **folders** you worked in lately (a new tab there)
- **commands you ran**, here or from your shell's history: picking one types it at the prompt, and you press Enter
- **branches** of the repository, to switch to them, and its last 300 **commits**, to read them in Review
- **closed tabs**, to reopen them
- **what your panes printed**, scrollback included: it goes to that pane, with the search bar on the match
- every action, with its shortcut
- the side panel's views, and actions such as *Files: add folder…* and *Launchpad: new launcher…*
- themes (*Theme: Ember*, *Switch to the light theme*) and quick toggles (animations, cursor glide, ligatures, usage in the roster, title bars, the prompt…)
- every setting, which opens Settings at the right section
- your launchers (*Run: name*)

What you name best comes first, so `Enter` can be trusted: a file by its exact name, with or without its ending (`model` opens
`model.py`, whichever project has it), then whatever begins with the words or has them as a word of its name. The focused pane's
project goes before the others. Settings and themes come after files, panes and commands named as well.

Before you type, it shows what is likely next: the agents that wait, the panes you used last (so `Ctrl+Shift+P`,
`Enter` goes back and forth between two), recent files and commands. `↑`/`↓` move, and the row in the accent's colour says what `Enter` does; *All …* beside a
group shows only that group. With an API key, a row asks S-term
what you typed: the first one when it reads like a question, else the last.

## Settings

Open Settings with `Ctrl+,` or the gear at the foot of the roster: it opens on the stage, beside the roster. `Esc`
closes it, and so does whatever you ask for beside it: a pane in the roster, *Files*, *Review*, or the key of a panel. Changes apply immediately and are saved to
`~/.config/s-term/config.json`. It works from the keyboard too: `Tab` and `Shift+Tab` go round its sections and
controls, `Space` or `Enter` flips a switch or picks, and the arrow keys change a choice.

| Section | What's in it |
|---|---|
| Appearance | Theme (dark: Neon, Midnight, Ember, Aurora, Graphite, Atelier, Full Moon; light: Daylight, Paper), dark, light or as the desktop has it, glass (off, a touch, middle, rich: light and depth on the frame, the stage's head, the island and what floats; the panes stay solid), font family, size, line height and ligatures, what zoom scales (terminal text or the whole interface), animations, cursor glide and blink, pane title bars, what a new pane offers, marking each command, dimming inactive panes, usage in the roster, the system title bar, minimize and maximize buttons |
| Terminal | Shell command, scrollback, where new tabs open, what goes before the `❯`, cursor style, scroll speed, copy on select, asking before something that runs is closed, what closing the window does with it, remembering closed tabs, reopening the last session at startup, what an agent did meanwhile, desktop notifications, the panes in S-viewer's [phone app](#on-your-phone) |
| Files | Extra folders, hidden files, git-ignored files, the editor, offering to clean up worktrees, opening the panel at startup |
| Assistant | Provider and API key, model, running commands without asking |
| AI tools | Which tools to track, what the activity heatmap measures, letting agents message each other, the Claude Code status-line hook |
| Keybindings | Every shortcut, and showing them while `Ctrl+Shift` is held |
| About | Version, a tour of the features (click a tile to open it), where your data is kept, running setup again, resetting settings (launchers, API keys and History are kept) |

## Shell prompt

S-term gives bash, zsh and fish its prompt script (`scripts/s-term-prompt.*`) as it starts them, after your own startup
files. There is nothing to install, and none of your files change. Inside S-term the script turns the shell's default
prompt into a plain `❯` that goes red after a failed command, since the head of the window and the roster already say the folder. A
prompt you made yourself (starship, your own `PS1`) stays as it is, and other terminals keep your usual prompt. What a
Python or conda environment puts before the prompt, like `(venv)`, stays there too.

Settings → Terminal → *Before the ❯* adds the folder (`~/s-term ❯`), or user@host and the folder
(`user@host:~/s-term ❯`). Every open pane picks up the change at its next prompt.

The script also tells S-term where each command begins and how it ended (OSC 133), which is what the marks between
commands, copying and folding an output and the names of panes go by.

A copy of the script that an earlier version installed in `~/.bashrc.d/` does no harm, whatever its version: S-term's own
takes over from it. It still serves a `bash` you start inside another one, which reads only your files, so `install.sh`
keeps such a copy up to date.

Other shells (nushell, for example) and a shell command with options of its own about what to read or run (`bash --norc`,
`zsh -f`) start as written, without the prompt and marks; Settings says so beside *Mark each command*.

## Keyboard and mouse

### Panes and tabs

| Keys | Action |
|---|---|
| `Ctrl+Shift+E` | Split side by side |
| `Ctrl+Shift+O` | Split top and bottom |
| `Ctrl+Shift+W` | Close pane (asks when something runs there) |
| `Ctrl+Shift+R` | Reopen the last closed tab, pane or session |
| `Ctrl+Shift+J` | Go to the next agent that waits for you (then to one that failed or finished), in any tab or window |
| `Alt+←/→/↑/↓` | Focus the neighboring pane |
| `Ctrl+Shift+←/→/↑/↓` | Resize pane |
| `Alt+Shift+←/→/↑/↓` | Move the pane: change places with its neighbour, or go along that edge of the tab |
| `Ctrl+Shift+X` | Maximize or restore pane |
| `Alt+A` / `Alt+O` | Start / stop broadcasting typing to every pane in the tab |
| `Ctrl+Shift+T` | New session, in a tab of its own |
| `Ctrl+Tab` or `Ctrl+PageDown` | Next tab |
| `Ctrl+Shift+Tab` or `Ctrl+PageUp` | Previous tab |
| `Alt+1..9` | Jump to tab 1–9 (held, `Alt` shows the numbers in the roster) |
| `Ctrl+Shift+N` | New window, in the focused pane's folder |
| `Ctrl+Shift+1..3` | Answer the agent at the top of the roster, from any pane, with its 1st, 2nd or 3rd answer |
| `Ctrl+Shift+M` | Write to the agent that most needs a word, from the roster |

### Everything else

| Keys | Action |
|---|---|
| `Ctrl+Shift` held | Show what each key does with them |
| `Ctrl+Shift+P` | The box: go to a pane, file, folder or command, or ask S-term |
| `Ctrl+,` | Settings |
| `Ctrl+Shift+B` | Files, or close what is open at the stage's right |
| `Ctrl+Shift+D` | Review: every change, beside the pane that made it. Again to close it |
| `Ctrl+Shift+K` | Close the file on show, or show the last one again |
| `Ctrl+Shift+PageDown/PageUp` | In Review: the next / previous change |
| `Ctrl+Shift+H` | Show or hide History |
| `Ctrl+Shift+I` | Show or hide AI usage |
| `Ctrl+Shift+S` | Show or hide the Launchpad |
| `Ctrl+Shift+G` | Go to file: search the project's files |
| `Ctrl+Shift+Y` | New task: an agent starts on it, on a branch of its own or here |
| `Ctrl+Shift+Enter` | Write the commit message, from anywhere |
| `Ctrl+Enter` | In the commit message: commit |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy / paste |
| `Shift+Insert` / middle-click | Paste the primary selection (the text last selected, in S-term or any other program; selecting in a pane sets it) |
| `Ctrl+Shift+F` | Find in scrollback (`Enter` / `Shift+Enter` for next / previous match, or on to the pane that has it) |
| `Ctrl+Shift+Space` | Pick a path, link, hash or the like by its letter: the letter copies it, with `Shift` opens it, with `Alt` types it |
| `Ctrl+Shift+A` | Ask S-term about the current terminal selection |
| `Ctrl+Shift+L` | Copy last completed command's output |
| `Ctrl+Alt+↑/↓` | Jump to previous / next shell prompt |
| `Ctrl+Click` | Open an address in the browser, a file (`path:line`) in the viewer, or a folder in Files |
| `PageUp/PageDown`, `F3`, `Ctrl+Shift+F` | In a file you clicked last: scroll, next match, find |
| `Ctrl+F`, `Alt+Z`, `Alt+↑/↓`, `Alt+←/→` | In a file that has the stage to itself: find, wrap long lines, previous / next file, back / forward |
| `Shift+PageUp/PageDown/Home/End` | Scroll back |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0`, or `Ctrl` + wheel | Zoom in / out / reset (terminal text, or the whole interface: Settings → Appearance) |
| `Shift+Enter` or `Alt+Enter` | Newline without submitting (sends `ESC CR`, which Claude Code understands) |
| `Esc` | Close the box, Settings or a file with the stage to itself, or let go of a drag |
| `Ctrl+Shift+Q` | Close the window (what runs can go on without it) |

**Mouse:** click a pane to focus it, click in the command you are typing to put the cursor there, drag to select, double-click to select a word and triple-click to select a line.
Scroll for scrollback; scroll with the button still held, or drag past the top or bottom of the text, to stretch the
selection through it (the further out, the faster it scrolls). Programs that ask for
mouse input (Claude Code's fullscreen view, vim with `mouse=a`, htop) get the clicks, drags and wheel and select text
themselves, so hold `Shift` to use S-term's selection (and scrollback) in them anyway. Drag a divider to resize panes and a
pane's title bar to move it, and middle-click a tab to close it.

## Files and privacy

| Path | What's in it |
|---|---|
| `~/.config/s-term/config.json` | Settings and launchers (`config.lock` beside it lets one window at a time save). It can be a link into your dotfiles: saves go to the file it points to |
| `~/.config/s-term/prices.json` | [Your own prices](#your-own-prices) per model, if you write one |
| `~/.config/s-term/keys.json` | API keys, readable only by you |
| `~/.config/s-term/prompt-dir`, `prompt-user` | Flags the [prompt script](#shell-prompt) checks |
| `~/.local/share/s-term/history.json` | [History](#history), readable only by you |
| `~/.local/share/s-term/sessions/<pid>.json` | Each open window's tabs and the end of their panes' text, so a crashed window's session isn't lost. Readable only by you |
| `~/.local/share/s-term/usage-daily.json` | Daily token totals |
| `$XDG_RUNTIME_DIR/s-term/held/` | Where panes that run on without a window wait for the next one. What they printed (the last 4 MB each) is in memory only |
| `$XDG_RUNTIME_DIR/s-term/shell/` | The files bash, zsh and fish are started with (`~/.cache/s-term/shell/` without a runtime folder; safe to delete) |
| `~/.cache/s-term/claude-status/` | What Claude Code's status line last reported |
| `~/.cache/s-term/usage-claude.json` | How far each Claude Code transcript was read, and its token counts (safe to delete) |
| `~/.cache/s-term/no-browser/` | Links to `false` named like the programs that open web pages, for [Antigravity's quota check](#antigravity-plan-limits) |
| `~/.cache/s-term/usage-agy.json` | Each Antigravity conversation database's token counts, and the stamp they were read at (safe to delete) |

S-term follows `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` when they're set. Settings → About opens
these folders.

S-term reads Claude Code's, Codex's and Antigravity's own files (transcripts, session logs, conversation databases,
`~/.claude/sessions`) without ever changing them. The only network traffic is the assistant's, which goes only to
the provider you picked, and Antigravity's own quota check when that tool is turned on ([details](#antigravity-plan-limits)).

## Command line

| Command | What it does |
|---|---|
| `s-term` | Opens a window. Its first tab starts in the current folder. |
| `s-term statusline` | The Claude Code status-line hook (see [Claude Code plan limits](#claude-code-plan-limits)) |
| `s-term agents`, `s-term read <pane>`, `s-term send <pane> <message>` | See and message the AI agents in other panes (see [Agents messaging each other](#agents-messaging-each-other)) |
| `s-term --help` | Lists these commands |
| `s-term usage` | Prints the token totals and API costs AI usage shows, per tool and model |
| `S_TERM_FONT="Family Name" s-term` | Forces a terminal font |

## Development

```sh
cargo build --release              # the installed app runs target/release/s-term
cargo test                         # unit tests; `cargo test <name>` runs one
cargo test -- --ignored live_      # tests that call the real AI provider APIs
```

The code isn't formatted with rustfmt, so don't run `cargo fmt`. Match the style around your change. CLAUDE.md has
notes on the architecture.

**Screenshot mode** opens a real window, sets up the views you name, saves a PNG and exits, without touching your
settings or History:

```sh
S_TERM_SCREENSHOT=out.png S_TERM_DEMO=split,ai ./target/release/s-term
```

The steps are listed in `src/app/devshot.rs` (`settings`, `section=about`, `palette`, `ask`, `launchdemo`,
`historydemo`, `theme=ember` and more).

**Releases:** bump `version` in `Cargo.toml`, then push a matching tag. GitHub Actions
(`.github/workflows/release.yml`) builds the tarball on Ubuntu 22.04, so it runs on older distributions too, and
publishes it as a release:

```sh
git tag v0.1.0 && git push origin v0.1.0
```

`./scripts/package.sh` builds the same tarball locally in `dist/`, but that one only runs on distributions with a
glibc as new as yours.

### Code map

| Path | What it does |
|---|---|
| `src/main.rs` | Entry point, and the `statusline` and `usage` subcommands |
| `src/ctl.rs` | `s-term agents`, `read` and `send`: agents in different panes reading and messaging each other |
| `src/app.rs` | Tabs, the pane tree, input dispatch and the frame loop |
| `src/app/regions.rs` | The window's layout: where each region goes, in which panel or area, and in which order |
| `src/app/roster.rs` | The roster: who needs you first, as cards with the answers (`who_first`, `raise`, `answer_top`), then a section per project with a row per pane that works there, and the field to write to an agent; New session, New task, the foot; the rail when narrow, and its card |
| `src/app/stage.rs` | The stage's head (what the pane is about, the island, Files and Review, the ⋯ menu, the window buttons), and how Review or a file and the panes share the stage |
| `src/app/look.rs` | Roster's surfaces, inks and type from the theme, and the marks, badges, key hints and buttons it draws with; a dialog's main button and its last line |
| `src/app/ident.rs` | Who is in each pane: a name that stays, its last command, colour, state and cost, and what each agent has changed |
| `src/projects.rs` | The projects the panes work in, in an order that stays, their branches and how much isn't committed |
| `src/app/chrome.rs` | What the frame's clicks ask for, tab names, the window's edge and resizing |
| `src/app/peeks.rs` | The panes with no room beside Review or a file, as live strips under the one that has |
| `src/app/panes.rs` | Pane layout animation, mouse handling, Ctrl+click links and painting |
| `src/app/search.rs` | Floating scrollback search bar (`Ctrl+Shift+F`), and the other panes that have what this one hasn't |
| `src/app/finder.rs` | The box (`Ctrl+Shift+P`): one search over panes, files, folders, commands, history and what panes printed |
| `src/app/palette.rs` | The list of commands the box searches, and the Ask S-term popup |
| `src/app/blocks.rs` | What a pane shows of each command (its line, mark, time, buttons, the command kept at the top) |
| `src/app/start.rs` | What a new pane offers until something is typed: what to go on with, what to start, the other projects |
| `src/app/moving.rs` | Moving a pane by its title bar or the keyboard, and to another tab |
| `src/app/pick.rs` | Letters on what can be picked in a pane (`Ctrl+Shift+Space`) |
| `src/app/away.rs` | The note of what an agent did while its pane was out of sight |
| `src/app/hints.rs` | The shortcuts shown while `Ctrl+Shift` is held |
| `src/app/ask.rs` | The conversation view, and the assistant's tools (reading panes, running commands, approvals) |
| `src/app/launch.rs` | Runs launchers: opens their pane, types the commands at the prompt, tracks what they're doing |
| `src/app/history.rs` | Records tabs as they close and the window's session, the startup popup, reopening entries |
| `src/app/closing.rs` | What still runs in a pane, tab or window that is to be closed, and the question before it ends |
| `src/app/hold.rs` | Taking back panes that outlived their window, leaving them running, restarting into a new build |
| `src/app/branches.rs` | The dialog for a new task (and its branch), going to a worktree's pane, closing the panes of one that goes, and the question when its last pane closes |
| `src/app/settings.rs` | Settings page, including About |
| `src/app/setup.rs` | First-run setup screen |
| `src/app/devshot.rs` | Screenshot mode |
| `src/assistant/` | Ask S-term: the tool-calling loop, Anthropic / OpenAI / Gemini requests, API keys |
| `src/pane.rs` | One shell session (PTY and emulator state), and reading its folder and program from `/proc` |
| `src/hold.rs` | The small process beside each window that keeps its panes when it goes (`s-term hold`), what they printed, and handing them on |
| `src/graphics.rs` | Pictures in the panes: the three protocols, decoding, painting |
| `src/shell.rs` | How bash, zsh and fish are started so that they read S-term's prompt script after your own files |
| `src/commands.rs` | The commands run in a pane (OSC 133): their text, output, result and time, folding, what a click in the command line sends, and the shells' history files |
| `src/status.rs` | The Program Status Protocol (OSC 7501): reads each pane's output on its I/O thread, answers the probe, keeps what each program says it is doing, and notifies while the window isn't drawn |
| `src/peers.rs` | The other S-term windows: shares each window's agent panes and passes "go to this pane" between windows. Its socket also answers `s-term read` and `send`, and lets a phone in |
| `src/phone.rs` | The panes on a phone, through S-viewer: the list, a pane's screen as styled lines, what is typed there. S-viewer's `PROTOCOL.md` has the messages |
| `src/layout.rs` | The split tree |
| `src/search.rs` | Scrollback search across wrapped lines |
| `src/links.rs` | Finding the web address, OSC 8 hyperlink, file (`path:line` and the like) or folder at a place in the text, and all that is worth picking on a screen |
| `src/notify.rs` | Click-to-focus desktop notifications (with Wayland `xdg_activation_v1`), the token that lets a program S-term opens come to the front, and synthesized sound presets |
| `src/dnd.rs` | Files dragged to and from other programs on Wayland, through `vendor/smithay-clipboard` |
| `src/files.rs` | What is done to files (new, rename, move, copy, trash, undo), opening them in other programs, and the editor |
| `src/git.rs` | Running git: a hardened way to look (a repository never runs its own programs), and one for what you click |
| `src/changes.rs` | What Source control does: stage, commit, push, pull, discard, one part of a diff, and their undo |
| `src/worktrees.rs` | Worktrees and branches: reading them, what may go, making, merging, removing and cleaning them up |
| `src/primary.rs` | The primary selection (middle-click, `Shift+Insert`): a `zwp_primary_selection_v1` client on Wayland, xclip or xsel on X11 |
| `src/words.rs` | How a duration, a time to come and a part of a whole are written, everywhere the same |
| `src/syntax.rs` | Lightweight per-line syntax highlighter for the built-in file viewer |
| `src/render.rs` | Grid painting (italics, bold, undercurls, colored underlines, search & link highlights) |
| `src/sprites.rs` | What egui can't draw in a pane, made once each on a thread and kept in shared textures: colour emoji, and the font's ligatures |
| `src/emoji.rs` | Which characters are emoji, and their pictures from the system's colour emoji font |
| `src/input.rs` | Keybindings, and keys to escape sequences |
| `src/sidebar.rs` | Side panel: its views, and git and files on a background thread |
| `src/sidebar/source.rs` | Source control: the changes, by agent, the commit box, push and pull |
| `src/sidebar/branches.rs` | The Branches page and the clean-up list |
| `src/sidebar/explorer.rs` | Files: the trees, picking and dragging, names typed in place, the search |
| `src/sidebar/review.rs` | Review: every change in one scroll beside the panes, and the remarks for the agents |
| `src/sidebar/formatted.rs` | Markdown, formatted: cut into blocks, and drawn |
| `src/sidebar/viewer.rs` | The viewer for files, Markdown and images; it reads Review's diffs too |
| `src/sidebar/parts.rs` | The buttons, switches and clickable paths the two share |
| `vendor/alacritty_terminal/` | The terminal emulation crate, with emoji made of several characters kept in one cell (its README says why) |
| `vendor/smithay-clipboard/` | The clipboard crate egui uses on Wayland, with drag and drop added (its README says why) |
| `src/launchpad.rs` | Launchpad view: the launcher list and editor, and the command lines they type |
| `src/panels.rs` | What Files, History and Launchpad share: a text field with an id of its own, and the foot with Undo |
| `src/history.rs` | History: entries and their files, reading what a pane runs (agent conversation ids), the History view |
| `src/usage.rs` | Claude Code, Codex and Antigravity usage readers |
| `src/pricing.rs` | API list prices per model, the user's own (`prices.json`), and which price stands in for a newer model's |
| `src/usage_ui.rs` | The AI usage panel: its answer, the plan's limits (`Left`, which the roster's foot tells too), how a cost is told (`Spend`), an agent's hover card and tile, the tools' icons |
| `src/config.rs` | Settings file |
| `../s-style` | Its own repo, shared with S-study: color themes, glass surfaces, line icons, bundled fonts, the scorpion mark, window chrome |
| `src/theme.rs` | The two light themes and what a light ground needs, following the desktop's light and dark, terminal color lookups (256 colors, OSC overrides), and the agents' ten colours |
| `src/fonts.rs` | Bundled fonts, the installed-font picker, and system fonts loaded on demand for missing characters |
| `scripts/install.sh` | Installs from a clone (builds it) or from a release tarball, and `--uninstall` |
| `scripts/package.sh` | Builds the release tarball |
| `scripts/s-term-prompt.sh` | The bash prompt & OSC 133 integration for S-term (plus `.zsh` and `.fish`), built in |
| `scripts/shell/` | What bash and zsh are started with, which reads your files and then that; built in |
| `scripts/s_term_nautilus.py` | *Open in S-term* in the right-click menu of GNOME Files |

## Roadmap

- A drop-down (quake-style) mode

## Credits

S-term ships **JetBrains Mono** for the terminal and **Inter** for the interface, both under the SIL Open Font
License. They're bundled by [s-style](https://github.com/SebParoc/s-style), with their licenses in its `assets/fonts/`. You can pick any installed monospace font in Settings. A character
that none of these has (symbols, CJK, Nerd Font icons) is drawn with an installed font that does, found through
fontconfig, and so are emoji. The scorpion
"S" app icon is in `assets/icon/`.

## License

MIT
