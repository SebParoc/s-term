//! The commands the box finds (`finder.rs`): every action, view, theme, toggle and setting, and what each does. And the
//! Ask S-term popup, in the window or as one of its own.

use egui::{pos2, vec2, Id, Key, Rect, Sense};

use super::STerm;
use crate::config::{PaneHeaders, PromptPrefix};
use crate::icons::Icon;
use crate::input::{Action, Dir};
use crate::sidebar::Tab as View;

/// The Ask panel's default and smallest sizes (the glass, without its shadow margin).
const ASK_DEFAULT: egui::Vec2 = vec2(760.0, 500.0);
const ASK_MIN: egui::Vec2 = vec2(520.0, 280.0);

/// Which edge or corner of `r` a point on its rim is nearest (corners reach 20 px along each side).
fn edge_dir(r: Rect, p: egui::Pos2) -> egui::ResizeDirection {
    use egui::ResizeDirection as R;
    let c = 20.0;
    match (p.x < r.min.x + c, p.x > r.max.x - c, p.y < r.min.y + c, p.y > r.max.y - c) {
        (true, _, true, _) => R::NorthWest,
        (_, true, true, _) => R::NorthEast,
        (true, _, _, true) => R::SouthWest,
        (_, true, _, true) => R::SouthEast,
        (true, ..) => R::West,
        (_, true, ..) => R::East,
        (_, _, true, _) => R::North,
        _ => R::South,
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The box: `finder.rs`.
    #[default]
    Commands,
    /// The conversation with the assistant.
    Ask,
}

#[derive(Default)]
pub struct Palette {
    pub open: bool,
    pub mode: Mode,
    /// How far the Ask popup was dragged from its default spot.
    pub ask_offset: egui::Vec2,
    /// The Ask panel's size after the user resized it this session (zero = `config.ask_size`, else
    /// the default). It never follows the content: a long conversation scrolls inside it.
    ask_size: egui::Vec2,
    /// When `ask_size` last changed, to save it to the config once it settles.
    ask_size_dirty: Option<std::time::Instant>,
    /// The size its window was opened with. Kept as is while the window is open, so egui never
    /// sends a resize that fights the user's.
    ask_win_size: egui::Vec2,
    /// The user resized the open window, so its size is theirs to keep.
    ask_user_resized: bool,
    /// The edge being dragged (the popup inside the main window).
    ask_grip: Option<egui::ResizeDirection>,
    /// The Ask popup is its own OS window this frame (so it can leave the S-term window).
    pub ask_windowed: bool,
    /// It was on screen last frame (false = it opens fresh this frame).
    pub ask_shown: bool,
    /// Where its window opens: last place it was, else centered over S-term.
    ask_open_pos: Option<egui::Pos2>,
    ask_last_pos: Option<egui::Pos2>,
    /// Multiple OS windows don't work here; draw the popup inside the main window instead.
    ask_no_window: bool,
    /// Close the window for one frame so it reopens at `ask_open_pos`.
    ask_reopen: bool,
}

impl Palette {
    /// The box, by `STerm::open_finder`.
    pub fn open_commands(&mut self) {
        self.open = true;
        self.mode = Mode::Commands;
    }

    /// Puts the Ask popup back in its default spot over S-term (it reopens there).
    pub fn recenter_ask(&mut self) {
        self.ask_offset = egui::Vec2::ZERO;
        self.ask_last_pos = None;
        if self.ask_windowed {
            // Reopen the window so it's placed afresh.
            self.ask_shown = false;
            self.ask_reopen = true;
        }
    }

    pub fn open_ask(&mut self) {
        self.open = true;
        self.mode = Mode::Ask;
    }
}

#[derive(Clone, PartialEq)]
pub(super) enum Cmd {
    Act(Action),
    View(View),
    Settings,
    /// Open settings at a section (see `SETTINGS_INDEX`).
    SettingsAt(&'static str),
    Theme(&'static str),
    /// From dark to light, or back.
    FlipTheme,
    /// The program again, with the same panes (`hold.rs`).
    Restart,
    ToggleAnimations,
    ToggleStatusBar,
    ToggleTitlebar,
    ToggleCursorGlide,
    ToggleCursorBlink,
    CycleHeaders,
    ToggleDim,
    ToggleCommandMarks,
    ToggleLigatures,
    FoldAll(bool),
    ClearScrollback,
    AddFolder,
    /// The Branches page; with the clean-up list.
    Branches(bool),
    CyclePrompt,
    ToggleHidden,
    ToggleNotifications,
    ToggleNotificationSound,
    /// Run a Launchpad launcher (by id).
    Launch(u64),
    NewLauncher,
    /// The focused pane to another tab (by its `Tab::id`).
    PaneTo(crate::pane::PaneId),
}

pub(super) struct Entry {
    pub label: String,
    pub group: &'static str,
    pub keys: &'static str,
    pub icon: Icon,
    pub cmd: Cmd,
    /// Extra words the search matches but doesn't show.
    pub search: &'static str,
}

/// Subsequence fuzzy match. Higher is better; None = no match.
pub fn fuzzy(query: &str, text: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let lower = text.to_lowercase();
    let t: Vec<char> = lower.chars().collect();
    let starts = |i: usize| i == 0 || !t[i - 1].is_alphanumeric();
    // A piece of a word as typed ("olou" in "colour") is a match, below the word starts.
    let piece = || {
        let q = query.trim().to_lowercase();
        lower.find(&q).map(|at| 5 * q.chars().count() as i32 - lower[..at].chars().count() as i32 / 8 - t.len() as i32 / 8)
    };
    let mut score = 0;
    let mut ti = 0;
    let mut prev: Option<usize> = None;
    for qc in query.to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        // Each letter goes on from the one before or starts a word: letters scattered inside words ("split" in
        // "Quit S-term") aren't a match.
        let found = match prev {
            Some(p) if t.get(p + 1) == Some(&qc) => p + 1,
            _ => match (ti..t.len()).find(|&i| t[i] == qc && starts(i)) {
                Some(i) => i,
                None => return piece(),
            },
        };
        score += 10;
        if prev.is_some_and(|p| p + 1 == found) {
            score += 15; // consecutive
        }
        if found == 0 || !t[found - 1].is_alphanumeric() {
            score += 20; // word start
        }
        score -= (found - ti) as i32; // gaps
        prev = Some(found);
        ti = found + 1;
    }
    Some(score - t.len() as i32 / 8)
}

pub(super) fn entries(app: &STerm) -> Vec<Entry> {
    let e = |label: &str, group: &'static str, keys: &'static str, icon: Icon, cmd: Cmd| Entry { label: label.into(), group, keys, icon, cmd, search: "" };
    let on_off = |b: bool| if b { "on → off" } else { "off → on" };
    let c = &app.config;
    let mut v = vec![
        Entry { search: "new tab shell", ..e("New session", "Terminal", "Ctrl+Shift+T", Icon::Plus, Cmd::Act(Action::NewTab)) },
        e("New window", "Terminal", "Ctrl+Shift+N", Icon::Plus, Cmd::Act(Action::NewWindow)),
        e("Split right", "Terminal", "Ctrl+Shift+E", Icon::SplitRight, Cmd::Act(Action::SplitSideBySide)),
        e("Split down", "Terminal", "Ctrl+Shift+O", Icon::SplitDown, Cmd::Act(Action::SplitStacked)),
        e("Close pane", "Terminal", "Ctrl+Shift+W", Icon::Close, Cmd::Act(Action::ClosePane)),
        e("Reopen closed tab", "Terminal", "Ctrl+Shift+R", Icon::History, Cmd::Act(Action::ReopenClosed)),
        e("Go to the agent that waits for you", "Terminal", "Ctrl+Shift+J", Icon::ChevronRight, Cmd::Act(Action::NextWaiting)),
        e("Write to an agent from here…", "Terminal", "Ctrl+Shift+M", Icon::Pencil, Cmd::Act(Action::WriteToAgent)),
        e("Maximize / restore pane", "Terminal", "Ctrl+Shift+X", Icon::Zoom, Cmd::Act(Action::ToggleZoom)),
        e("Next tab", "Terminal", "Ctrl+PgDn", Icon::ChevronRight, Cmd::Act(Action::NextTab)),
        e("Previous tab", "Terminal", "Ctrl+PgUp", Icon::ChevronRight, Cmd::Act(Action::PrevTab)),
        e("Next pane", "Terminal", "", Icon::ChevronRight, Cmd::Act(Action::NextPane)),
        e("Previous pane", "Terminal", "", Icon::ChevronRight, Cmd::Act(Action::PrevPane)),
        e("Focus pane left", "Terminal", "Alt+←", Icon::ChevronRight, Cmd::Act(Action::Focus(Dir::Left))),
        e("Focus pane right", "Terminal", "Alt+→", Icon::ChevronRight, Cmd::Act(Action::Focus(Dir::Right))),
        e("Broadcast input to all panes", "Terminal", "Alt+A", Icon::Broadcast, Cmd::Act(Action::BroadcastAll)),
        e("Stop broadcasting", "Terminal", "Alt+O", Icon::Broadcast, Cmd::Act(Action::BroadcastOff)),
        e("Find in scrollback", "Terminal", "Ctrl+Shift+F", Icon::Search, Cmd::Act(Action::Find)),
        e("Copy last command output", "Terminal", "Ctrl+Shift+L", Icon::Text, Cmd::Act(Action::CopyLastOutput)),
        e("Pick a path, link or hash on the screen", "Terminal", "Ctrl+Shift+Space", Icon::Text, Cmd::Act(Action::PickText)),
        e("Paste the primary selection", "Terminal", "Shift+Insert", Icon::Text, Cmd::Act(Action::PastePrimary)),
        e("Jump to previous prompt", "Terminal", "Ctrl+Alt+↑", Icon::ArrowUp, Cmd::Act(Action::PrevPrompt)),
        e("Jump to next prompt", "Terminal", "Ctrl+Alt+↓", Icon::ArrowDown, Cmd::Act(Action::NextPrompt)),
        e("Clear scrollback", "Terminal", "", Icon::Text, Cmd::ClearScrollback),
        e("Scroll to top", "Terminal", "Shift+Home", Icon::ChevronRight, Cmd::Act(Action::ScrollTop)),
        e("Scroll to bottom", "Terminal", "Shift+End", Icon::ChevronRight, Cmd::Act(Action::ScrollBottom)),
        e("Go to file…", "View", "Ctrl+Shift+G", Icon::Search, Cmd::Act(Action::GoToFile)),
        Entry { label: "Files".into(), group: "View", keys: "Ctrl+Shift+B", icon: Icon::Files, cmd: Cmd::View(View::Files), search: "show explorer tree folder side panel sidebar" },
        e("Files: add folder…", "View", "", Icon::Folder, Cmd::AddFolder),
        e(&format!("Files: toggle hidden files ({})", on_off(c.show_hidden)), "View", "", Icon::Files, Cmd::ToggleHidden),
        Entry { label: "Close the file on show, or show the last one again".into(), group: "View", keys: "Ctrl+Shift+K", icon: Icon::Files, cmd: Cmd::Act(Action::ToggleFile), search: "viewer reader reopen document" },
        Entry { label: "Review".into(), group: "View", keys: "Ctrl+Shift+D", icon: Icon::Git, cmd: Cmd::Act(Action::Review), search: "show changes diff" },
        e("Write the commit message", "View", "Ctrl+Shift+Enter", Icon::Pencil, Cmd::Act(Action::CommitMessage)),
        e("Show Source Control", "View", "", Icon::Git, Cmd::View(View::Changes)),
        Entry { label: "New task".into(), group: "Branches", keys: "Ctrl+Shift+Y", icon: Icon::Sparkle, cmd: Cmd::Act(Action::NewBranch), search: "agent start branch worktree" },
        e("Show branches and worktrees", "Branches", "", Icon::Git, Cmd::Branches(false)),
        e("Clean up worktrees and branches…", "Branches", "", Icon::Trash, Cmd::Branches(true)),
        Entry { label: "Launchpad".into(), group: "View", keys: "Ctrl+Shift+S", icon: Icon::Play, cmd: Cmd::View(View::Launch), search: "show launchers start servers" },
        e("Launchpad: new launcher…", "Launchpad", "", Icon::Plus, Cmd::NewLauncher),
        Entry { label: "History".into(), group: "View", keys: "Ctrl+Shift+H", icon: Icon::History, cmd: Cmd::View(View::History), search: "show closed tabs sessions" },
        e("Open settings", "Preferences", "Ctrl+,", Icon::Gear, Cmd::Settings),
        e("Font: bigger", "Preferences", "Ctrl+=", Icon::Text, Cmd::Act(Action::FontBigger)),
        e("Font: smaller", "Preferences", "Ctrl+-", Icon::Text, Cmd::Act(Action::FontSmaller)),
        e("Font: reset size", "Preferences", "Ctrl+0", Icon::Text, Cmd::Act(Action::FontReset)),
        e(&format!("Toggle animations ({})", on_off(c.animations)), "Preferences", "", Icon::Sparkle, Cmd::ToggleAnimations),
        Entry { label: if crate::theme::is_light(&app.theme) { "Switch to the dark theme" } else { "Switch to the light theme" }.into(), group: "Theme", keys: "", icon: Icon::Sun, cmd: Cmd::FlipTheme, search: "light and dark mode bright daylight lecture sun night" },
        e(&format!("Toggle cursor glide ({})", on_off(c.cursor_glide)), "Preferences", "", Icon::Text, Cmd::ToggleCursorGlide),
        e(&format!("Toggle cursor blink ({})", on_off(c.cursor_blink)), "Preferences", "", Icon::Text, Cmd::ToggleCursorBlink),
        Entry { label: "Restart S-term (what runs goes on)".into(), group: "Window", keys: "", icon: Icon::Sync, cmd: Cmd::Restart, search: "reload relaunch update new build version" },
        Entry { label: format!("Toggle usage in the roster ({})", on_off(c.status_bar)), group: "Preferences", keys: "", icon: Icon::Panel, cmd: Cmd::ToggleStatusBar, search: "status bar plan cost foot" },
        e(&format!("Toggle system title bar ({})", on_off(c.system_titlebar)), "Preferences", "", Icon::Maximize, Cmd::ToggleTitlebar),
        e(&format!("Toggle dim inactive panes ({})", on_off(c.dim_inactive)), "Preferences", "", Icon::SplitRight, Cmd::ToggleDim),
        e(&format!("Toggle marks on commands ({})", on_off(c.command_marks)), "Preferences", "", Icon::Terminal, Cmd::ToggleCommandMarks),
        Entry { label: format!("Toggle ligatures ({})", on_off(c.ligatures)), group: "Preferences", keys: "", icon: Icon::Text, cmd: Cmd::ToggleLigatures, search: "font join arrows => != ===" },
        e("Fold every command's output in this pane", "Terminal", "", Icon::ChevronRight, Cmd::FoldAll(true)),
        e("Show every folded output in this pane", "Terminal", "", Icon::ChevronDown, Cmd::FoldAll(false)),
        e(&format!("Toggle desktop notifications ({})", on_off(c.desktop_notifications)), "Preferences", "", Icon::Info, Cmd::ToggleNotifications),
        e(&format!("Toggle notification sound ({})", on_off(c.notification_sound)), "Preferences", "", Icon::Info, Cmd::ToggleNotificationSound),
        e("Cycle shell prompt (arrow / folder / user@host + folder)", "Preferences", "", Icon::Terminal, Cmd::CyclePrompt),
        e("Cycle pane title bars (always / splits / never)", "Preferences", "", Icon::Terminal, Cmd::CycleHeaders),
        e("Quit S-term", "Application", "Ctrl+Shift+Q", Icon::Close, Cmd::Act(Action::Quit)),
    ];
    // (Without a key there is nobody to ask: Settings has where to put one.)
    if app.can_ask() {
        v.push(e("Ask S-term about selection", "Assistant", "Ctrl+Shift+A", Icon::Sparkle, Cmd::Act(Action::AskSelection)));
    }
    if c.any_ai_tool() {
        v.push(Entry { label: "AI usage".into(), group: "View", keys: "Ctrl+Shift+I", icon: Icon::Pulse, cmd: Cmd::View(View::Ai), search: "show plan limits cost tokens" });
    }
    let words = "swap exchange rearrange layout dock";
    if app.tab().is_some_and(|t| matches!(t.root, crate::layout::Node::Split { .. })) {
        for (way, keys, d) in [("left", "Alt+Shift+←", Dir::Left), ("right", "Alt+Shift+→", Dir::Right), ("up", "Alt+Shift+↑", Dir::Up), ("down", "Alt+Shift+↓", Dir::Down)] {
            v.push(Entry { label: format!("Move pane {way}"), group: "Terminal", keys, icon: Icon::SplitRight, cmd: Cmd::Act(Action::MovePane(d)), search: words });
        }
        v.push(Entry { label: "Move pane to a new tab".into(), group: "Terminal", keys: "", icon: Icon::Plus, cmd: Cmd::Act(Action::PaneToTab), search: words });
    }
    for (id, name) in app.other_tabs() {
        v.push(Entry { label: format!("Move pane to the tab “{name}”"), group: "Terminal", keys: "", icon: Icon::SplitRight, cmd: Cmd::PaneTo(id), search: words });
    }
    for l in &c.launchers {
        v.push(Entry { label: format!("Run: {}", l.name), group: "Launchpad", keys: "", icon: Icon::PlaySolid, cmd: Cmd::Launch(l.id), search: "launcher start" });
    }
    for (id, name) in crate::theme::presets() {
        let cur = if *id == app.theme.id { "  ✓" } else { "" };
        v.push(e(&format!("Theme: {name}{cur}"), "Theme", "", Icon::Palette, Cmd::Theme(id)));
    }
    for &(id, section, title, words) in super::settings::SETTINGS_INDEX {
        v.push(Entry { label: title.into(), group: section_group(section), keys: "", icon: Icon::Gear, cmd: Cmd::SettingsAt(id), search: words });
    }
    v
}

/// The right-hand label for a settings entry.
fn section_group(section: &str) -> &'static str {
    match section {
        "Appearance" => "Settings · Appearance",
        "Terminal" => "Settings · Terminal",
        "Files" => "Settings · Files",
        "Assistant" => "Settings · Assistant",
        "AI tools" => "Settings · AI tools",
        "Keybindings" => "Settings · Keybindings",
        "About" => "Settings · About",
        _ => "Settings",
    }
}

impl STerm {
    pub(super) fn run_cmd(&mut self, cmd: Cmd, ctx: &egui::Context) {
        match cmd {
            Cmd::Act(a) => self.do_action(a, ctx),
            Cmd::View(v) => self.sidebar.show_view(v),
            Cmd::PaneTo(tab) => {
                if let Some(id) = self.tab().map(|t| t.focus) {
                    self.pane_to_tab(id, tab);
                }
            }
            Cmd::Settings => self.settings_open = true,
            Cmd::SettingsAt(id) => {
                self.settings_section_by_name(id);
                self.settings_open = true;
            }
            Cmd::Theme(t) => self.config.wear_theme(t),
            Cmd::Restart => self.restart(),
            Cmd::FlipTheme => self.config.flip_theme(crate::theme::is_light(&self.theme)),
            Cmd::ToggleAnimations => self.config.animations ^= true,
            Cmd::ToggleStatusBar => self.config.status_bar ^= true,
            Cmd::ToggleTitlebar => self.config.system_titlebar ^= true,
            Cmd::ToggleCursorGlide => self.config.cursor_glide ^= true,
            Cmd::ToggleCursorBlink => self.config.cursor_blink ^= true,
            Cmd::ToggleDim => self.config.dim_inactive ^= true,
            Cmd::ToggleCommandMarks => self.config.command_marks ^= true,
            Cmd::ToggleLigatures => self.config.ligatures ^= true,
            Cmd::FoldAll(on) => {
                if let Some(p) = self.tabs.get(self.active).and_then(|t| self.panes.get_mut(&t.focus)) {
                    p.fold_all(on);
                }
            }
            Cmd::CycleHeaders => {
                self.config.pane_headers = match self.config.pane_headers {
                    PaneHeaders::Always => PaneHeaders::Splits,
                    PaneHeaders::Splits => PaneHeaders::Never,
                    PaneHeaders::Never => PaneHeaders::Always,
                }
            }
            Cmd::ClearScrollback => self.clear_scrollback(),
            Cmd::AddFolder => self.sidebar.start_adding(),
            Cmd::Branches(clean) => self.sidebar.show_branches(clean, None),
            Cmd::CyclePrompt => {
                self.config.prompt = match self.config.prompt {
                    PromptPrefix::None => PromptPrefix::Folder,
                    PromptPrefix::Folder => PromptPrefix::HostFolder,
                    PromptPrefix::HostFolder => PromptPrefix::None,
                }
            }
            Cmd::ToggleHidden => self.config.show_hidden ^= true,
            Cmd::ToggleNotifications => self.config.desktop_notifications ^= true,
            Cmd::ToggleNotificationSound => self.config.notification_sound ^= true,
            Cmd::Launch(id) => self.launch_op(id, crate::launchpad::Op::Run),
            Cmd::NewLauncher => {
                let cwd = self.focused_cwd();
                self.sidebar.new_launcher(cwd);
            }
        }
    }

    /// The Ask panel's size: the one the user picked (this session, else saved), else the default,
    /// fitted into `room`.
    fn ask_panel_size(&self, room: egui::Vec2) -> egui::Vec2 {
        let saved = vec2(self.config.ask_size[0], self.config.ask_size[1]);
        let s = if self.palette.ask_size.x > 0.0 { self.palette.ask_size } else if saved.x > 0.0 { saved } else { ASK_DEFAULT };
        s.min(room).max(ASK_MIN)
    }

    /// Takes a size the user dragged the panel to.
    fn ask_note_size(&mut self, s: egui::Vec2) {
        if (s - self.palette.ask_size).length() > 0.5 {
            self.palette.ask_size = s;
            self.palette.ask_size_dirty = Some(std::time::Instant::now());
        }
    }

    /// Saves the panel's size once a resize has settled (a window manager resize has no "done" event).
    pub(super) fn ask_keep_size(&mut self, ctx: &egui::Context) {
        let Some(t) = self.palette.ask_size_dirty else { return };
        let wait = std::time::Duration::from_millis(500);
        if t.elapsed() < wait {
            ctx.request_repaint_after(wait - t.elapsed() + std::time::Duration::from_millis(20));
            return;
        }
        let s = self.palette.ask_size.round();
        self.config.ask_size = [s.x, s.y];
        self.palette.ask_size_dirty = None;
    }

    /// The glass panel at a fixed `rect`, with the conversation inside.
    fn ask_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, theme: &crate::theme::Theme, rect: Rect, lift: crate::glass::Lift) {
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect), |ui| {
            crate::glass::frame(ui, theme, 22.0, theme.elevated, lift, 12.0, |ui| {
                let inner = rect.shrink(12.0);
                ui.set_width(inner.width());
                ui.set_height(inner.height());
                // Anything still too wide (or the one frame before the input's height is known)
                // stays inside the glass.
                ui.set_clip_rect(ui.clip_rect().intersect(rect));
                self.ask_view(ui, ctx, theme);
            });
        });
    }

    /// Grab strips along the panel's edges (a few px either side). In its own window, a press hands
    /// the resize to the window manager; inside S-term, returns the edge being dragged and how far.
    fn ask_grips(&mut self, ui: &egui::Ui, ctx: &egui::Context, r: Rect, windowed: bool) -> Option<(egui::ResizeDirection, egui::Vec2)> {
        let (o, i) = (6.0, 5.0);
        let out = r.expand(o);
        let strips = [
            Rect::from_min_max(out.min, pos2(out.max.x, r.min.y + i)),
            Rect::from_min_max(pos2(out.min.x, r.max.y - i), out.max),
            Rect::from_min_max(pos2(out.min.x, r.min.y + i), pos2(r.min.x + i, r.max.y - i)),
            Rect::from_min_max(pos2(r.max.x - i, r.min.y + i), pos2(out.max.x, r.max.y - i)),
        ];
        // The window manager takes the pointer mid-press, so the window only watches for hovers.
        let sense = if windowed { Sense::hover() } else { super::DRAG };
        let mut moved = None;
        for (k, s) in strips.into_iter().enumerate() {
            let resp = ui.interact(s, Id::new(("s-term-ask-grip", k)), sense);
            if resp.drag_started() {
                self.palette.ask_grip = ctx.input(|i| i.pointer.press_origin()).map(|p| edge_dir(r, p));
            }
            let dir = if resp.dragged() { self.palette.ask_grip } else { resp.hover_pos().map(|p| edge_dir(r, p)) };
            let Some(dir) = dir else { continue };
            ctx.set_cursor_icon(super::chrome::resize_cursor(dir));
            if windowed && ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
                self.palette.ask_user_resized = true;
            } else if resp.dragged() {
                moved = Some((dir, resp.drag_delta()));
            }
            if resp.drag_stopped() {
                self.palette.ask_grip = None;
            }
        }
        moved
    }

    /// The Ask popup as its own borderless, always-on-top window, free to move anywhere on the
    /// desktop. Falls back to `ask_popup` inside the main window when that isn't possible.
    fn ask_window(&mut self, ctx: &egui::Context) {
        const PAD: egui::Margin = egui::Margin { left: 18.0, right: 18.0, top: 10.0, bottom: 26.0 };
        if std::mem::take(&mut self.palette.ask_reopen) {
            ctx.request_repaint();
            return;
        }
        let theme = self.theme.clone();
        let main = ctx.input(|i| i.viewport().outer_rect);
        if !self.palette.ask_shown {
            // Opening: the user's size (or the default), fitted to the monitor.
            let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(ctx.screen_rect().size() + vec2(200.0, 200.0));
            self.palette.ask_win_size = self.ask_panel_size(monitor - PAD.sum() - vec2(40.0, 120.0)) + PAD.sum();
            self.palette.ask_user_resized = false;
            let w = self.palette.ask_win_size.x;
            self.palette.ask_open_pos = self.palette.ask_last_pos.or_else(|| main.map(|r| pos2(r.center().x - w / 2.0, r.min.y + 52.0)));
        }
        self.palette.ask_shown = true;
        let mut b = egui::ViewportBuilder::default()
            .with_title("Ask S-term")
            .with_app_id("s-term")
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(true)
            .with_taskbar(false)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_inner_size(self.palette.ask_win_size)
            .with_min_inner_size(ASK_MIN + PAD.sum());
        if let Some(p) = self.palette.ask_open_pos {
            b = b.with_position(p);
        }
        let mut close = false;
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("s-term-ask"), b, |ctx, class| {
            if class == egui::ViewportClass::Embedded {
                self.palette.ask_no_window = true;
                return;
            }
            egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
                // The panel fills the window (less the shadow margin), whatever size it is.
                let panel = ctx.screen_rect() - PAD;
                self.ask_panel(ui, ctx, &theme, panel, crate::glass::Lift::Float);
                self.ask_grips(ui, ctx, panel, true);
                if self.palette.ask_user_resized {
                    self.ask_note_size(panel.size());
                }
            });
            if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
                close = true;
            }
            if let Some(r) = ctx.input(|i| i.viewport().outer_rect) {
                self.palette.ask_last_pos = Some(r.min);
            }
        });
        if close {
            self.palette.open = false;
        }
    }

    /// The popup in Ask mode, drawn inside the main window.
    fn ask_popup(&mut self, ctx: &egui::Context) {
        let theme = self.theme.clone();
        let screen = ctx.screen_rect();
        let room = vec2(screen.width() - 40.0, screen.height() - 80.0);
        let size = self.ask_panel_size(room);
        // Centered, plus wherever it was dragged; kept on screen so the header can always be
        // grabbed again.
        let mut pos = self.island_pos(screen, size.x) + self.palette.ask_offset;
        pos.x = pos.x.clamp(screen.min.x + 80.0 - size.x, (screen.max.x - 80.0).max(screen.min.x));
        pos.y = pos.y.clamp(screen.min.y, (screen.max.y - 48.0).max(screen.min.y));
        let mut close = false;
        egui::Area::new(Id::new("s-term-palette-backdrop")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            // Lighter than the command list's backdrop: the panes behind stay readable.
            ui.painter().rect_filled(r, 0.0, self.look.shade(45));
            if resp.clicked() && !self.ask.needs_attention() {
                close = true;
            }
        });
        let mut grip = None;
        egui::Area::new(Id::new("s-term-palette")).order(egui::Order::Foreground).fixed_pos(pos).constrain(false).show(ctx, |ui| {
            let rect = Rect::from_min_size(pos, size);
            self.ask_panel(ui, ctx, &theme, rect, crate::glass::Lift::High);
            grip = self.ask_grips(ui, ctx, rect, false);
        });
        // Dragging an edge moves only that edge (the popup is centered, so the offset makes up half).
        if let Some((dir, d)) = grip {
            use egui::ResizeDirection as R;
            let (w, e) = (matches!(dir, R::West | R::NorthWest | R::SouthWest), matches!(dir, R::East | R::NorthEast | R::SouthEast));
            let (n, s) = (matches!(dir, R::North | R::NorthWest | R::NorthEast), matches!(dir, R::South | R::SouthWest | R::SouthEast));
            let max = room.max(ASK_MIN);
            let mut new = size;
            if e || w {
                new.x = (size.x + if e { d.x } else { -d.x }).clamp(ASK_MIN.x, max.x);
                let grew = new.x - size.x;
                self.palette.ask_offset.x += if e { grew / 2.0 } else { -grew / 2.0 };
            }
            if n || s {
                new.y = (size.y + if s { d.y } else { -d.y }).clamp(ASK_MIN.y, max.y);
                if n {
                    self.palette.ask_offset.y -= new.y - size.y;
                }
            }
            self.ask_note_size(new);
        }
        if close {
            self.palette.open = false;
        }
    }

    /// Where a popup `width` wide opens: the island grown, its search row over the island's (centred on it, kept on
    /// screen); without an island, near the top of the window.
    pub(super) fn island_pos(&self, screen: Rect, width: f32) -> egui::Pos2 {
        let x = |c: f32| (c - width / 2.0).clamp(screen.min.x + 20.0, (screen.max.x - 20.0 - width).max(screen.min.x + 20.0));
        if self.island_rect.is_positive() && screen.contains_rect(self.island_rect) {
            pos2(x(self.island_rect.center().x), (self.island_rect.center().y - 24.0).max(screen.min.y + 4.0))
        } else {
            pos2(x(screen.center().x), screen.min.y + 64.0)
        }
    }

    pub(super) fn palette_ui(&mut self, ctx: &egui::Context) {
        if self.palette.mode == Mode::Ask {
            // Screenshots capture only the main window, so they keep the popup inside it.
            self.palette.ask_windowed = !self.palette.ask_no_window && self.devshot.is_none();
            return if self.palette.ask_windowed { self.ask_window(ctx) } else { self.ask_popup(ctx) };
        }
        self.palette.ask_windowed = false;
        self.palette.ask_shown = false;
        self.finder_ui(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::fuzzy;

    #[test]
    fn fuzzy_ranks_word_starts() {
        assert!(fuzzy("spr", "Split right").unwrap() > fuzzy("spr", "Show Source Control panel right").unwrap_or(i32::MIN));
        assert!(fuzzy("xyz", "New tab").is_none());
        assert!(fuzzy("", "anything").is_some());
        assert!(fuzzy("theme mid", "Theme: Midnight").is_some());
        // Letters scattered inside words aren't a match: "split" isn't in "Quit S-term" nor in "Sound preset".
        assert!(fuzzy("split", "Quit S-term Terminal").is_none());
        assert!(fuzzy("split", "Sound preset Appearance notification").is_none());
        assert!(fuzzy("split", "Split right Terminal").is_some());
        // Word starts ("sr" for Split right) and plain pieces of a word still are.
        assert!(fuzzy("sr", "Split right").is_some());
        assert!(fuzzy("olor", "Cursor colour").is_none());
        assert!(fuzzy("olou", "Cursor colour").is_some());
    }
}
