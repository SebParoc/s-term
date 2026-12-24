//! The S-term window: tabs, the pane tree, input dispatch and the overall frame layout.
//!
//! Submodules split the UI by area:
//! - `regions`  : where each part of the window goes (the one place that makes their containers)
//! - `roster`   : the left column: who is in each pane, what waits for you, the plan (a rail when narrow)
//! - `stage`    : the stage's head: the tab's name, the island, the inspector's views, the window buttons
//! - `look`     : Roster's surfaces, inks and type, derived from the theme
//! - `chrome`   : what the frame's clicks ask for (`Act`), tab names, the window's edge and resizing
//! - `panes`    : the terminal panes (layout animation, mouse, painting)
//! - `peeks`    : the panes that have no room beside Review or a file, as strips under the one that has
//! - `palette`  : the command palette (Ctrl+Shift+P)
//! - `settings` : the settings page (Ctrl+,)
//! - `moving`   : moving panes, by their header or the keyboard, within a tab and to another
//! - `pick`     : letters on what can be picked in a pane (Ctrl+Shift+Space)
//! - `launch`   : runs the Launchpad's launchers in their panes
//! - `history`  : records closed tabs and the session, reopens them
//! - `closing`  : asks before closing what still runs

mod ask;
mod away;
mod blocks;
mod branches;
mod chrome;
mod closing;
mod devshot;
mod finder;
mod hints;
mod hold;
mod history;
mod ident;
mod launch;
pub(crate) mod look;
mod moving;
mod palette;
mod panes;
mod peeks;
mod pick;
mod regions;
mod roster;
mod search;
mod settings;
mod setup;
mod stage;
mod start;

pub(crate) use ident::{agent_name, command_line};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use egui::{vec2, Color32, FontId, Key, Rect, Vec2, ViewportCommand};

use crate::config::Config;
use crate::fonts;
use crate::input::{self, Action, Dir};
use crate::layout::{Node, Orientation};
use crate::pane::{GridSize, Pane, PaneId};
use crate::render::GlyphCache;
use crate::sidebar::{Sidebar, UiAction};
use crate::theme::{Desktop, TermColors, Theme};

/// Clickable but never keyboard-focusable, so Tab/Space/Enter always go to the shell.
pub(crate) use s_style::chrome::{CLICK, CLICK_DRAG, DRAG};

struct Tab {
    /// Fixed while the tab lives (its first pane's id), so a drag or an animation follows the tab when it moves.
    id: PaneId,
    root: Node,
    focus: PaneId,
    zoomed: Option<PaneId>,
    broadcast: bool,
    custom_title: Option<String>,
}

/// Of the tabs in the folder S-term was started in (`there`), the one to show: the one that was in front, else the first.
fn in_front(there: &[bool], active: usize) -> Option<usize> {
    if there.get(active) == Some(&true) { Some(active) } else { there.iter().position(|t| *t) }
}

/// How long the card of a question that was answered may still stand.
const ANSWERED: std::time::Duration = std::time::Duration::from_millis(1000);

/// The pane of a toast that is about S-term itself.
const NO_PANE: PaneId = PaneId::MAX;

/// In-app glass notification toast (shown for 5 s with smooth fade-in / fade-out).
struct Toast {
    pane: PaneId,
    att: crate::pane::Attention,
    summary: String,
    body: String,
    age: f32,
    /// Seconds left before fade-out begins (pauses while hovered).
    remaining: f32,
}

pub struct STerm {
    ctx: egui::Context,
    theme: Theme,
    /// What the desktop says of light and dark, while the settings follow it.
    desktop: Option<Desktop>,
    /// Settings as edited (the UI writes here)…
    config: Config,
    /// …and as last applied/saved.
    applied: Config,
    /// config.json, which every window reads and writes, and when this window last looked at it.
    config_file: crate::config::ConfigFile,
    config_checked: Instant,
    tabs: Vec<Tab>,
    active: usize,
    panes: HashMap<PaneId, Pane>,
    next_id: PaneId,
    tx: Sender<(PaneId, TermEvent)>,
    rx: Receiver<(PaneId, TermEvent)>,
    metrics_for: (f32, f32, f32),
    cell: Vec2,
    glyphs: GlyphCache,
    faux_bold: bool,
    /// System fonts found for characters the installed ones lack.
    fallbacks: fonts::Fallbacks,
    /// `set_fonts` was called last frame, so the new fonts are live from this one.
    fonts_changed: bool,
    /// On-screen (animated) pane rects, gliding toward their layout targets.
    anim_rects: HashMap<PaneId, Rect>,
    /// The size each pane is to have, since when, and whether it came after a rest (`panes_ui`).
    sizing: HashMap<PaneId, (GridSize, Instant, bool)>,
    /// Freshly split panes and the direction they grow in from.
    spawn_from: HashMap<PaneId, Orientation>,
    last_area: Rect,
    last_active: usize,
    tab_fade: f32,
    dragging_divider: bool,
    sidebar: Sidebar,
    /// Terminal area of the last frame (overlays float over it).
    central: Rect,
    /// Pane rectangles from the last frame (for directional focus).
    rects: Vec<(PaneId, Rect)>,
    /// The tab bar's "+" button from the last frame (a folder dropped on it opens a new tab there).
    plus_rect: Rect,
    /// Where the island was drawn this frame: the palette and Ask open from it.
    island_rect: Rect,
    window_title: String,
    palette: palette::Palette,
    ask: ask::Ask,
    /// First-run setup screen.
    setup: Option<setup::Setup>,
    /// The dialog for a new task (on a branch of its own, or here).
    branching: Option<branches::NewBranch>,
    /// A task that was written and not started: New task opens with it again.
    unsent: Option<branches::NewBranch>,
    /// What the user writes to agents from the roster.
    telling: roster::Telling,
    leftovers: branches::Leftovers,
    /// The repository of a project picked in New task, when it isn't the one the side panel follows.
    task_trees: Option<crate::worktrees::Trees>,
    settings_open: bool,
    settings: settings::SettingsUi,
    last_follow: Instant,
    /// A window-edge resize started this frame (don't also start a title-bar drag).
    frame_resizing: bool,
    devshot: Option<devshot::DevShot>,
    /// The scorpion logo (white glyph + alpha, tinted when drawn).
    logo: egui::TextureHandle,
    /// Accumulated Ctrl+wheel zoom not yet applied.
    zoom_accum: f32,
    /// "Font 15px" / "Zoom 110%" indicator and when it was triggered.
    zoom_hud: Option<(String, Instant)>,
    /// The letters on what can be picked in a pane, while they are there.
    picking: Option<pick::Picking>,
    /// The pane that is being dragged by its header.
    moving: Option<moving::Moving>,
    /// Launchpad launchers that have a pane, by launcher id.
    launches: HashMap<u64, launch::Run>,
    /// What those panes are doing, refreshed a few times a second.
    launch_status: crate::launchpad::Statuses,
    launch_checked: Option<Instant>,
    /// Closed tabs and the last session (the History view).
    hist: history::HistState,
    /// The question before something that runs is closed.
    closing: closing::Closing,
    /// What lets the panes outlive the window.
    holding: hold::Holding,
    /// Who is in each pane (name, project, branch, colour, state), made once a frame for the roster and pane headers.
    idents: ident::Idents,
    /// The projects the panes work in, and what isn't committed in each.
    projects: crate::projects::Projects,
    /// The other S-term windows: their agents, and requests to show one of this window's panes.
    peers: crate::peers::Peers,
    /// A V press or a Paste event arrived since the last V release, and a Ctrl+V that sent neither came (`feed_keys`).
    v_seen: bool,
    image_v: bool,
    /// Keys typed after a shortcut in the same frame, for a later one (`keys_after`); since when, and for how many frames,
    /// they wait for a text field to have the focus (None: the next frame takes them).
    held: Vec<egui::Event>,
    held_for: Option<(Instant, u32)>,
    /// Floating scrollback search bar (Ctrl+Shift+F).
    search: search::Search,
    /// What shares the stage: every pane of the tab, or Review with one of them.
    stage: stage::Staging,
    /// Cached Ctrl+hover link detection for `(pane_id, grid_point)` so we don't stat every frame.
    hover_link: Option<(PaneId, alacritty_terminal::index::Point, Option<crate::links::LinkMatch>)>,
    /// Pane ids requested by clicking a desktop notification.
    notify_tx: Sender<PaneId>,
    notify_rx: Receiver<PaneId>,
    /// Wayland `xdg_activation_v1` handle so clicking a notification raises a hidden/unfocused window.
    activator: Option<crate::notify::WaylandActivator>,
    /// Files dragged to and from other programs (Wayland only).
    dnd: Option<crate::dnd::Dnd>,
    /// Command lines for panes just opened, each typed once its shell is at a prompt (`type_tick`).
    to_type: Vec<(PaneId, String, Instant)>,
    /// The link a pane's right-click menu was opened on.
    menu_link: Option<(PaneId, crate::links::LinkTarget)>,
    /// The other tabs, as the menu offers them for a pane to go to.
    menu_tabs: Vec<(PaneId, String)>,
    /// The command the right-click menu of a pane was opened on, and whether its output is folded.
    menu_command: Option<(PaneId, crate::commands::Command, bool)>,
    /// The box, and the panes in the order they were last used.
    finder: finder::Finder,
    /// What a new pane offers.
    start: start::Start,
    /// What the agents did while they were out of sight.
    away: away::Away,
    /// The shortcuts shown while Ctrl+Shift is held.
    hints: hints::Hints,
    used: Vec<PaneId>,
    /// The question that was answered last from its card, in which pane and when.
    answered: Option<(PaneId, crate::ctl::Menu, std::time::Instant)>,
    /// The projects a phone offers for a new pane, and when they were looked up.
    phone_folders: (Option<Instant>, Vec<PathBuf>),
    /// The primary selection: set by selecting in a pane, pasted by middle-click and Shift+Insert.
    primary: crate::primary::Primary,
    /// The pane last told it has the keyboard (focus reporting, mode 1004); None while the window hasn't it.
    focus_reported: Option<PaneId>,
    /// What the panes' I/O threads need to notify while this window isn't drawn (`sync_desk`).
    desk: std::sync::Arc<crate::status::Desk>,
    /// Floating in-app notification toasts (bottom-right, 5 s + smooth fade).
    toasts: Vec<Toast>,
    /// Inline tab rename state: `(tab_index, draft_text, focus_once)`.
    renaming_tab: Option<(usize, String, bool)>,
    /// The keys of a field that went away while it was typed in.
    tail: input::Tail,
    /// It is this pane of a split tab that gets the name, not the tab.
    renaming_pane: Option<PaneId>,
    /// Where the roster's rows are, by their tab: a pane dragged onto one goes there.
    roster_rows: Vec<(usize, egui::Rect)>,
    /// True while a tab rename text field has keyboard focus.
    tab_typing: bool,
    /// Roster's surfaces, inks and type for the theme in use (`regions` makes it again when the theme changes).
    look: look::Look,
}

impl STerm {
    pub fn new(cc: &eframe::CreationContext<'_>, config: Config, config_file: crate::config::ConfigFile) -> Self {
        let ctx = cc.egui_ctx.clone();
        // (Screenshots ask nothing of the desktop.)
        let desktop = (config.theme_mode == crate::config::ThemeMode::Desktop && std::env::var_os("S_TERM_SCREENSHOT").is_none()).then(|| Desktop::follow(&ctx));
        let desktop_light = desktop.as_ref().and_then(|d| d.first(Duration::from_millis(250))).unwrap_or(false);
        let theme = crate::theme::preset(config.theme_id(desktop_light));
        crate::glass::set_level(&ctx, config.glass.level());
        // The frame holds terminals darker than the stage: its light and grain stay no lighter than them.
        crate::glass::set_framing(&ctx, Some(theme.surface.content));
        crate::theme::apply(&theme, &ctx);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        // What is opened and closed in the side panels outlives the window. (Screenshots keep nothing.)
        if let Some(dir) = crate::history::default_dir().filter(|_| std::env::var_os("S_TERM_SCREENSHOT").is_none()) {
            s_style::panel::remember(&ctx, dir.join("folds"));
        }
        ctx.style_mut(|s| {
            s.animation_time = if config.animations { 1.0 / 10.0 } else { 0.0 };
            s.spacing.button_padding = vec2(10.0, 5.0);
        });
        let fallbacks = fonts::Fallbacks::new(&ctx);
        let font = fonts::install(&ctx, &config.font_family, &fallbacks);

        let (tx, rx) = channel();
        let (notify_tx, notify_rx) = channel();
        let activator = crate::notify::WaylandActivator::from_creation(cc);
        let dnd = crate::dnd::Dnd::from_creation(cc);
        let mut app = Self {
            ctx: ctx.clone(),
            theme,
            desktop,
            applied: config.clone(),
            config_file,
            config_checked: Instant::now(),
            glyphs: GlyphCache::new(&ctx, config.font_size, font.faces),
            config,
            tabs: Vec::new(),
            active: 0,
            panes: HashMap::new(),
            next_id: 1,
            tx,
            rx,
            metrics_for: (0.0, 0.0, 0.0),
            cell: vec2(8.0, 17.0),
            faux_bold: font.faux_bold,
            fallbacks,
            fonts_changed: false,
            anim_rects: HashMap::new(),
            sizing: HashMap::new(),
            spawn_from: HashMap::new(),
            last_area: Rect::NOTHING,
            last_active: 0,
            tab_fade: 0.0,
            dragging_divider: false,
            sidebar: Sidebar::new(ctx.clone()),
            central: Rect::NOTHING,
            rects: Vec::new(),
            plus_rect: Rect::NOTHING,
            island_rect: Rect::NOTHING,
            window_title: String::new(),
            palette: Default::default(),
            ask: Default::default(),
            setup: None,
            branching: None,
            unsent: None,
            telling: Default::default(),
            leftovers: Default::default(),
            task_trees: None,
            settings_open: false,
            settings: Default::default(),
            last_follow: Instant::now() - Duration::from_secs(10),
            frame_resizing: false,
            // Screenshots stay out of the other windows' lists.
            peers: crate::peers::Peers::new(ctx.clone(), std::env::var_os("S_TERM_SCREENSHOT").is_none(), activator.clone()),
            devshot: devshot::DevShot::from_env(),
            logo: ctx.load_texture(
                "s-term-logo",
                egui::ColorImage::from_rgba_unmultiplied([256, 256], s_style::brand::GLYPH_256),
                egui::TextureOptions::LINEAR,
            ),
            zoom_accum: 1.0,
            zoom_hud: None,
            picking: None,
            moving: None,
            launches: HashMap::new(),
            launch_status: Default::default(),
            launch_checked: None,
            hist: Default::default(),
            closing: Default::default(),
            holding: Default::default(),
            idents: Default::default(),
            projects: crate::projects::Projects::new(cc.egui_ctx.clone()),
            v_seen: false,
            image_v: false,
            held: Vec::new(),
            held_for: None,
            search: Default::default(),
            stage: Default::default(),
            hover_link: None,
            notify_tx,
            notify_rx,
            activator,
            dnd,
            to_type: Vec::new(),
            menu_link: None,
            menu_tabs: Vec::new(),
            menu_command: None,
            finder: Default::default(),
            start: Default::default(),
            away: Default::default(),
            hints: Default::default(),
            used: Vec::new(),
            answered: None,
            phone_folders: (None, Vec::new()),
            primary: crate::primary::Primary::new(ctx.clone(), {
                use raw_window_handle::HasDisplayHandle;
                cc.display_handle().ok().map(|d| d.as_raw())
            }),
            focus_reported: None,
            desk: Default::default(),
            toasts: Vec::new(),
            renaming_tab: None,
            tail: Default::default(),
            renaming_pane: None,
            roster_rows: Vec::new(),
            tab_typing: false,
            look: Default::default(),
        };
        if app.config.zoom_ui {
            ctx.set_zoom_factor(app.config.ui_scale);
        }
        if app.devshot.is_none() {
            app.config.write_prompt_flags();
        }
        if app.config.panel_on_start {
            app.sidebar.toggle();
        }
        app.sync_desk();
        app.peers.door.set_maker(crate::phone::Maker { tx: app.tx.clone(), ctx: ctx.clone(), desk: app.desk.clone(), hold: app.devshot.is_none() });
        if !app.config.setup_done && app.devshot.is_none() {
            app.setup = Some(Default::default());
        }
        let back = app.take_held();
        // Started in a folder (from a terminal, or a file manager): it is what the user wants to see, also when panes came back.
        let here = std::env::current_dir().ok().filter(|d| crate::hold::after().is_none() && d.parent().is_some() && std::env::var_os("HOME").is_none_or(|h| *d != PathBuf::from(h)));
        if !back {
            app.new_tab();
        } else if let Some(d) = here {
            let there: Vec<bool> = app.tabs.iter().map(|t| app.panes.get(&t.focus).and_then(|p| p.cwd()).is_some_and(|c| c == d)).collect();
            match in_front(&there, app.active) {
                Some(i) => app.active = i,
                None => drop(app.open_tab_at(Some(d))),
            }
        }
        app.history_start(back);
        app
    }

    // ---------------------------------------------------------------- settings

    /// Puts on the theme the settings ask for, or the desktop when they follow it, if it isn't the one worn.
    fn apply_theme(&mut self, ctx: &egui::Context) {
        let follow = self.config.theme_mode == crate::config::ThemeMode::Desktop && self.devshot.is_none();
        if follow != self.desktop.is_some() {
            self.desktop = follow.then(|| Desktop::follow(ctx));
        }
        // Until the desktop has said, what is worn stays.
        let light = match &self.desktop {
            Some(d) => d.light().unwrap_or_else(|| crate::theme::is_light(&self.theme)),
            None => false,
        };
        let id = crate::theme::known(self.config.theme_id(light));
        if id == self.theme.id {
            return;
        }
        self.theme = crate::theme::preset(id);
        crate::glass::set_framing(ctx, Some(self.theme.surface.content));
        crate::theme::apply(&self.theme, ctx);
        // Programs that ask for the colours (OSC 10, 11) get these from here on.
        self.desk.set_theme(&self.theme);
    }

    /// Applies whatever changed in `config` since the last frame, and saves it.
    fn apply_config(&mut self, ctx: &egui::Context) {
        self.apply_theme(ctx);
        if self.config == self.applied {
            return;
        }
        // Screenshot runs (S_TERM_SCREENSHOT) must not touch the user's settings. The save takes what other
        // windows saved meanwhile first, so the changes below cover those too.
        if self.devshot.is_none() {
            self.config_file.save(&mut self.config);
        }
        let (new, old) = (&self.config, &self.applied);
        if new.glass != old.glass {
            crate::glass::set_level(ctx, new.glass.level());
            crate::theme::apply(&self.theme, ctx);
        }
        if new.font_family != old.font_family {
            let font = fonts::install(ctx, &new.font_family, &self.fallbacks);
            self.faux_bold = font.faux_bold;
            self.glyphs.sprites.set_faces(font.faces);
            self.fonts_changed = true;
        }
        if new.animations != old.animations {
            let on = new.animations;
            ctx.style_mut(|s| s.animation_time = if on { 1.0 / 10.0 } else { 0.0 });
        }
        if new.zoom_ui != old.zoom_ui || new.ui_scale != old.ui_scale {
            ctx.set_zoom_factor(if new.zoom_ui { new.ui_scale } else { 1.0 });
        }
        if new.system_titlebar != old.system_titlebar {
            ctx.send_viewport_cmd(ViewportCommand::Decorations(new.system_titlebar));
        }
        if self.devshot.is_none() && new.prompt != old.prompt {
            self.config.write_prompt_flags();
        }
        self.applied = self.config.clone();
        self.sync_desk();
    }

    /// Hands the notification settings to the panes' I/O threads, which notify while the window isn't
    /// drawn. Screenshot runs never notify.
    fn sync_desk(&self) {
        self.desk.set_theme(&self.theme);
        let on = self.config.desktop_notifications && self.devshot.is_none();
        let sound = self.config.notification_sound.then_some(crate::notify::Sound::Tone(self.config.notification_tone));
        self.desk.set(on.then(|| crate::status::DeskSend { sound, focus_tx: self.notify_tx.clone(), activator: self.activator.clone() }));
    }

    /// Takes the settings another window saved (a launcher it added, a theme it picked), about once a
    /// second, so that this window's next save doesn't put back what it had before.
    fn follow_config_file(&mut self) {
        if self.devshot.is_some() || self.config_checked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.config_checked = Instant::now();
        self.config_file.follow(&mut self.config);
    }

    // ---------------------------------------------------------------- panes & tabs

    /// (`size`: what it will have on screen. A shell that hears of its size only after it has begun draws what was typed
    /// meanwhile over its own prompt.)
    fn spawn_pane(&mut self, cwd: Option<PathBuf>, size: GridSize) -> Option<PaneId> {
        let id = self.next_id;
        self.next_id += 1;
        let (shell, scrollback) = (self.config.shell.clone(), self.config.scrollback);
        match Pane::spawn(id, self.tx.clone(), self.ctx.clone(), cwd, size, self.cell, &shell, scrollback, self.desk.clone(), self.devshot.is_none()) {
            Ok(p) => {
                self.add_pane(id, p);
                Some(id)
            }
            Err(e) => {
                eprintln!("s-term: failed to spawn shell: {e:#}");
                None
            }
        }
    }

    fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn focused(&self) -> Option<&Pane> {
        self.tab().and_then(|t| self.panes.get(&t.focus))
    }

    fn focused_cwd(&self) -> Option<PathBuf> {
        self.focused().and_then(|p| p.cwd())
    }

    /// Finds the AI CLIs running in this window's panes, in tab order, and shares them with the
    /// other S-term windows. The AI view lists them followed by the other windows' ones, and the
    /// usage worker looks up each one's conversation from its process group.
    fn track_agents(&mut self) {
        // An instant as unix seconds, the same each time it's asked (it goes into the peers' file).
        let unix = |t: Instant| std::time::SystemTime::now().checked_sub(t.elapsed()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
        let mut list = Vec::new();
        for (ti, tab) in self.tabs.iter().enumerate() {
            let mut leaves = Vec::new();
            tab.root.leaves(&mut leaves);
            for id in leaves {
                let given = self.idents.given_name(tab, id);
                let Some(p) = self.panes.get_mut(&id) else { continue };
                let (Some(tool), Some(pgid)) = (p.ai_tool(), p.foreground_pgid()) else { continue };
                let since = p.agent_since().and_then(unix);
                let s = p.status.summary();
                let (state, wait, unseen) = s.as_ref().map_or((None, None, false), |s| (Some(s.state), s.wait, s.unseen));
                let msg = s.and_then(|s| s.msg);
                // What its question offers, read off the screen only while it says it waits.
                let menu = (state == Some(crate::status::State::Blocked)).then(|| crate::ctl::on_screen(&p.term.lock())).flatten();
                // Its colour: one no agent here or in another window wears yet, when there is one.
                let others = self.peers.others();
                let (hue, name) = (Some(self.idents.slot(id, others.iter().filter_map(|a| a.hue))), given.unwrap_or_else(|| ident::agent_name(tool, &p.title)));
                list.push(crate::usage_ui::AgentPane { window: None, pane: id, tool, pgid, tab: ti, title: p.title.clone(), state, wait, msg, since, unseen, menu, hue, name });
            }
        }
        self.peers.set_mine(&list);
        list.extend(self.peers.others().iter().cloned());
        self.sidebar.usage.set_agents(list.iter().map(|a| crate::usage::AgentProc { tool: a.tool, pgid: a.pgid }).collect());
        self.sidebar.agents = list;
    }

    /// Another window's AI view (or a clicked desktop notification) asked to see one of this
    /// window's panes: show it and raise the window.
    fn peer_requests(&mut self, ctx: &egui::Context) {
        while let Some(pane) = self.peers.focus_request().or_else(|| self.notify_rx.try_recv().ok()) {
            if self.focus_pane(pane) {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
    }

    /// Panes opened from the phone get a tab each. The one in view stays.
    fn phone_made(&mut self) {
        for (id, pane) in self.peers.door.made() {
            self.add_pane(id, pane);
            self.tabs.push(Tab { id, root: Node::Leaf(id), focus: id, zoomed: None, broadcast: false, custom_title: None });
        }
    }

    /// What a phone's list calls the panes, and the folders it offers for a new one.
    fn tell_phone(&mut self) {
        let mut panes = Vec::new();
        for t in &self.tabs {
            let mut leaves = Vec::new();
            t.root.leaves(&mut leaves);
            for id in leaves {
                let given = self.idents.given_name(t, id);
                let (name, agent) = self.idents.by_pane.get(&id).map_or((String::new(), false), |w| (w.name.clone(), w.tool.is_some()));
                let hue = agent.then(|| self.idents.slot(id, []));
                panes.push((id, crate::phone::Named { given: given.is_some(), name: given.unwrap_or(name), hue }));
            }
        }
        if self.phone_folders.0.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
            self.phone_folders = (Some(Instant::now()), self.recent_roots());
        }
        self.peers.door.tell(panes, self.phone_folders.1.clone());
    }

    fn new_tab(&mut self) {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let cwd = if self.config.new_tab_home && !self.tabs.is_empty() { home } else { self.focused_cwd() };
        self.open_tab_at(cwd);
    }

    fn open_tab_at(&mut self, cwd: Option<PathBuf>) -> Option<PaneId> {
        let id = self.spawn_pane(cwd, self.size_in(&Node::Leaf(self.next_id), self.next_id))?;
        self.tabs.push(Tab { id, root: Node::Leaf(id), focus: id, zoomed: None, broadcast: false, custom_title: None });
        self.active = self.tabs.len() - 1;
        Some(id)
    }

    /// Starts another S-term process, opened in the focused pane's folder.
    fn new_window(&self) {
        let exe = resolve_self_exe(std::env::current_exe().ok(), std::env::args_os().next());
        let cwd = self.focused_cwd().filter(|d| d.is_dir());
        let spawn = |path: &std::path::Path| {
            let mut cmd = std::process::Command::new(path);
            cmd.env_remove("S_TERM_SCREENSHOT").env_remove("S_TERM_DEMO");
            if let Some(dir) = &cwd {
                cmd.current_dir(dir);
            }
            cmd.spawn()
        };
        let proc_exe = std::path::Path::new("/proc/self/exe");
        let res = spawn(&exe).or_else(|e| if exe == proc_exe { Err(e) } else { spawn(proc_exe) });
        match res {
            // Reap it when it closes so it doesn't linger as a zombie.
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(e) => eprintln!("s-term: new window: {e}"),
        }
    }

    fn split(&mut self, orient: Orientation) {
        let cwd = self.focused_cwd();
        self.split_at(orient, cwd);
    }

    fn split_at(&mut self, orient: Orientation, cwd: Option<PathBuf>) -> Option<PaneId> {
        if self.tabs.is_empty() {
            return None;
        }
        let mut then = self.tabs[self.active].root.clone();
        then.split(self.tabs[self.active].focus, self.next_id, orient);
        let new = self.spawn_pane(cwd, self.size_in(&then, self.next_id))?;
        let tab = &mut self.tabs[self.active];
        tab.root.split(tab.focus, new, orient);
        tab.focus = new;
        self.spawn_from.insert(new, orient);
        tab.zoomed = None;
        Some(new)
    }

    /// Closes a pane (its tab too when it's the last one there), keeping it in the History.
    fn close_pane(&mut self, id: PaneId) {
        self.remember_pane(id);
        let dir = self.pane_dir(id);
        self.drop_pane(id);
        self.left(dir);
    }

    /// Closes a pane without keeping it in the History.
    fn drop_pane(&mut self, id: PaneId) {
        let Some(gone) = self.panes.remove(&id) else { return };
        self.sizing.remove(&id);
        self.unhold(gone.shell_pid());
        self.peers.remove_pane(id);
        let Some(ti) = self.tabs.iter().position(|t| t.root.contains(id)) else { return };
        let tab = &mut self.tabs[ti];
        let root = std::mem::replace(&mut tab.root, Node::Leaf(PaneId::MAX));
        match root.remove(id) {
            Some(r) => {
                tab.root = r;
                if tab.focus == id {
                    tab.focus = tab.root.first_leaf();
                }
                if tab.zoomed == Some(id) {
                    tab.zoomed = None;
                }
            }
            None => {
                self.tabs.remove(ti);
                if ti < self.active {
                    self.active -= 1;
                }
                self.active = self.active.min(self.tabs.len().saturating_sub(1));
                // (A name being written stays with its tab, or goes with it.)
                if self.renaming_tab.as_ref().is_some_and(|r| r.0 == ti) {
                    (self.renaming_tab, self.renaming_pane) = (None, None);
                } else if let Some(r) = self.renaming_tab.as_mut().filter(|r| r.0 > ti) {
                    r.0 -= 1;
                }
            }
        }
    }

    fn close_tab(&mut self, ti: usize) {
        let mut ids = Vec::new();
        if let Some(t) = self.tabs.get(ti) {
            t.root.leaves(&mut ids);
        }
        self.remember_tab(ti);
        let dirs: Vec<_> = ids.iter().map(|id| self.pane_dir(*id)).collect();
        for id in ids {
            self.drop_pane(id);
        }
        for dir in dirs {
            self.left(dir);
        }
    }

    fn cycle_pane(&mut self, forward: bool) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let mut ids = Vec::new();
        tab.root.leaves(&mut ids);
        if let Some(i) = ids.iter().position(|&x| x == tab.focus) {
            let n = ids.len();
            tab.focus = ids[if forward { (i + 1) % n } else { (i + n - 1) % n }];
            if tab.zoomed.is_some() {
                tab.zoomed = Some(tab.focus);
            }
        }
    }

    /// Nearest pane in a direction, among those overlapping on the perpendicular axis.
    fn neighbor(&self, dir: Dir) -> Option<PaneId> {
        let focus = self.tab()?.focus;
        // (Beside Review only one shows whole: the others are where they will be again.)
        let rects = self.spread();
        let cur = rects.iter().find(|(id, _)| *id == focus)?.1;
        let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| a1.min(b1) - a0.max(b0);
        rects
            .iter()
            .filter(|(id, _)| *id != focus)
            .filter_map(|(id, r)| {
                let (dist, ov) = match dir {
                    Dir::Left => (cur.min.x - r.max.x, overlap(cur.min.y, cur.max.y, r.min.y, r.max.y)),
                    Dir::Right => (r.min.x - cur.max.x, overlap(cur.min.y, cur.max.y, r.min.y, r.max.y)),
                    Dir::Up => (cur.min.y - r.max.y, overlap(cur.min.x, cur.max.x, r.min.x, r.max.x)),
                    Dir::Down => (r.min.y - cur.max.y, overlap(cur.min.x, cur.max.x, r.min.x, r.max.x)),
                };
                (dist >= -1.0 && ov > 0.0).then_some((*id, dist, ov))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
            .map(|(id, _, _)| id)
            // (Nothing there in the layout, but the strips are under the big pane: down goes to the first, up to the last.)
            .or_else(|| {
                let slots: &[PaneId] = if self.stage.peeks.is_empty() { &[] } else { &self.stage.slots };
                match dir {
                    Dir::Down => slots.first().copied(),
                    Dir::Up => slots.last().copied(),
                    _ => None,
                }
            })
    }

    // ---------------------------------------------------------------- input

    fn send_input(&mut self, bytes: Vec<u8>) {
        self.hist.typed();
        let Some(tab) = self.tab() else { return };
        let mut targets = Vec::new();
        if tab.broadcast {
            tab.root.leaves(&mut targets);
        } else {
            targets.push(tab.focus);
        }
        for id in targets {
            if let Some(p) = self.panes.get_mut(&id) {
                p.off_phone();
                p.term.lock().scroll_display(Scroll::Bottom);
                p.write(bytes.clone());
            }
        }
    }

    fn focused_mode(&self) -> TermMode {
        self.focused().map(|p| *p.term.lock().mode()).unwrap_or(TermMode::empty())
    }

    fn paste(&mut self, text: &str) {
        let bytes = input::paste_bytes(text, self.focused_mode().contains(TermMode::BRACKETED_PASTE));
        self.send_input(bytes);
    }

    /// Pastes the primary selection into the focused pane once it arrives (`primary_tick`).
    fn paste_primary(&mut self) {
        if self.unseen() {
            return self.say_unseen();
        }
        if let Some(id) = self.tab().map(|t| t.focus) {
            self.primary.request(id);
        }
    }

    /// The primary selection asked for, into the pane it was asked for: through `paste` (and so to every pane
    /// with broadcast on) while that pane still has the keyboard, else to it alone.
    fn primary_tick(&mut self) {
        let Some((id, text)) = self.primary.take() else { return };
        if self.tab().map(|t| t.focus) == Some(id) {
            self.paste(&text);
        } else if let Some(p) = self.panes.get(&id) {
            let bracketed = p.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
            p.write(input::paste_bytes(&text, bracketed));
        }
    }

    /// Focus reporting (mode 1004): the pane with the keyboard, while the window has it, hears CSI I when it gets
    /// it and CSI O when it loses it, as in xterm. Neovim's FocusGained (autoread), tmux's focus-events and
    /// programs that only notify while unfocused go by these.
    fn report_focus(&mut self, ctx: &egui::Context) {
        let now = if ctx.input(|i| i.focused) { self.tab().map(|t| t.focus) } else { None };
        if now == self.focus_reported {
            return;
        }
        if let Some(p) = self.focus_reported.and_then(|id| self.panes.get(&id)) {
            p.focus_changed(false);
        }
        if let Some(p) = now.and_then(|id| self.panes.get(&id)) {
            p.focus_changed(true);
        }
        self.focus_reported = now;
    }

    fn copy_selection(&self, ctx: &egui::Context) {
        if let Some(s) = self.sidebar.selection().or_else(|| self.focused().and_then(|p| p.term.lock().selection_to_string())) {
            ctx.output_mut(|o| o.copied_text = s);
        }
    }

    fn scroll_focused(&mut self, scroll: Scroll) {
        let Some(p) = self.tabs.get(self.active).and_then(|t| self.panes.get_mut(&t.focus)) else { return };
        let page = p.size.rows as i32;
        match scroll {
            Scroll::PageUp => p.scroll(page),
            Scroll::PageDown => p.scroll(-page),
            other => p.term.lock().scroll_display(other),
        }
    }

    fn clear_scrollback(&self) {
        if let Some(p) = self.focused() {
            p.clear_scrollback();
        }
    }

    /// Scrolls the focused pane to the previous (`delta < 0`) or next (`delta > 0`) shell prompt.
    fn jump_prompt(&mut self, delta: isize) {
        let Some(p) = self.tabs.get(self.active).and_then(|t| self.panes.get_mut(&t.focus)) else { return };
        let prompts = p.prompt_lines();
        if prompts.is_empty() {
            return;
        }
        let mut term = p.term.lock();
        let top_line = crate::commands::View::of(&term, p.marks.folds()).line(0);
        let target = if delta < 0 {
            prompts.iter().copied().rev().find(|&l| l < top_line)
        } else {
            prompts.iter().copied().find(|&l| l > top_line + 1)
        };
        match target {
            Some(l) => crate::commands::scroll_line_to(&mut term, p.marks.folds(), l, 0),
            None if delta > 0 => term.scroll_display(Scroll::Bottom),
            None => {}
        }
    }

    /// Copies the output of the most recent completed command in the focused pane.
    fn copy_last_output(&mut self, ctx: &egui::Context) {
        let text = self.tabs.get(self.active).and_then(|t| self.panes.get_mut(&t.focus)).and_then(|p| p.last_command_output());
        self.copy_output(ctx, text);
    }

    fn copy_output(&mut self, ctx: &egui::Context, text: Option<String>) {
        let Some(text) = text else {
            self.zoom_hud = Some(("No command output found".into(), Instant::now()));
            return;
        };
        let n = text.lines().count();
        ctx.output_mut(|o| o.copied_text = text);
        self.zoom_hud = Some((format!("Copied {n} line{}", if n == 1 { "" } else { "s" }), Instant::now()));
    }

    /// Reads the system clipboard (for the pane right-click Paste menu item) and pastes into the pane.
    fn paste_from_clipboard(&mut self) {
        let cmds: &[(&str, &[&str])] = &[
            ("wl-paste", &["--no-newline"]),
            ("xclip", &["-o", "-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--output"]),
        ];
        for &(bin, args) in cmds {
            if let Ok(out) = std::process::Command::new(bin).args(args).output() {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).into_owned();
                    if !s.is_empty() {
                        self.paste(&s);
                    }
                    return;
                }
            }
        }
    }

    /// Opens the Ask S-term popup prefilled with the focused pane's currently selected text; without a key to ask with, where
    /// Settings takes one.
    fn ask_about_selection(&mut self) {
        if !self.can_ask() {
            self.settings_section_by_name("assistant");
            self.settings_open = true;
            return;
        }
        let sel = self.focused().and_then(|p| p.term.lock().selection_to_string()).unwrap_or_default();
        let sel = sel.trim();
        self.palette.open_ask();
        self.ask.focus_input = true;
        if !sel.is_empty() {
            let clip: String = sel.chars().take(2000).collect();
            self.ask.input = format!("Explain this:\n```\n{clip}\n```");
        }
    }

    fn do_action(&mut self, action: Action, ctx: &egui::Context) {
        // Going to a pane, one means its keys: a file clicked before gives them back.
        if matches!(action, Action::Focus(_) | Action::NextPane | Action::PrevPane | Action::NextTab | Action::PrevTab | Action::SelectTab(_)) {
            self.sidebar.viewer_let_go();
        }
        match action {
            Action::SplitStacked => self.split(Orientation::Stacked),
            Action::SplitSideBySide => self.split(Orientation::SideBySide),
            Action::ClosePane if self.unseen() => self.say_unseen(),
            Action::ClosePane => {
                if let Some(id) = self.tab().map(|t| t.focus) {
                    self.ask_close(closing::What::Pane(id));
                }
            }
            Action::NewTab => self.new_tab(),
            Action::NewWindow => self.new_window(),
            Action::NextTab | Action::PrevTab if !self.tabs.is_empty() => {
                let n = self.tabs.len();
                // (As the roster lists them, from top to bottom.)
                let order = self.tab_order();
                let at = order.iter().position(|&i| i == self.active).unwrap_or(0);
                self.active = order[if action == Action::NextTab { (at + 1) % n } else { (at + n - 1) % n }];
            }
            Action::SelectTab(i) => {
                if let Some(&t) = self.tab_order().get(i) {
                    self.active = t;
                }
            }
            Action::NextPane => self.cycle_pane(true),
            Action::PrevPane => self.cycle_pane(false),
            Action::Focus(d) => {
                if let Some(id) = self.neighbor(d) {
                    self.focus_pane(id);
                }
            }
            Action::Resize(d) => {
                let (o, delta) = match d {
                    Dir::Left => (Orientation::SideBySide, -0.05),
                    Dir::Right => (Orientation::SideBySide, 0.05),
                    Dir::Up => (Orientation::Stacked, -0.05),
                    Dir::Down => (Orientation::Stacked, 0.05),
                };
                // (Not the splits nobody sees, while Review or a file is on the stage.)
                if let Some(tab) = self.tabs.get_mut(self.active).filter(|_| !self.stage.review || self.stage.whole) {
                    tab.root.adjust(tab.focus, o, delta);
                }
            }
            Action::MovePane(d) => self.move_pane(d),
            Action::PaneToTab => {
                if let Some(id) = self.tab().map(|t| t.focus) {
                    self.pane_to_new_tab(id);
                }
            }
            Action::ToggleZoom => {
                // Beside Review or a file it is the pane there that takes the stage.
                let review = self.stage.review;
                if review {
                    self.sidebar.undock();
                }
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.zoomed = if tab.zoomed.is_some() && !review { None } else { Some(tab.focus) };
                }
            }
            Action::FontBigger => self.zoom_step(1),
            Action::FontSmaller => self.zoom_step(-1),
            Action::FontReset => self.zoom_step(0),
            Action::ScrollPageUp => self.scroll_focused(Scroll::PageUp),
            Action::ScrollPageDown => self.scroll_focused(Scroll::PageDown),
            Action::ScrollTop => self.scroll_focused(Scroll::Top),
            Action::ScrollBottom => self.scroll_focused(Scroll::Bottom),
            Action::PrevPrompt => self.jump_prompt(-1),
            Action::NextPrompt => self.jump_prompt(1),
            Action::CopyLastOutput => self.copy_last_output(ctx),
            Action::PickText => self.pick_text(),
            Action::PastePrimary => self.paste_primary(),
            Action::BroadcastAll | Action::BroadcastOff => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.broadcast = action == Action::BroadcastAll;
                }
            }
            Action::ToggleSidebar => self.sidebar.toggle(),
            Action::ReopenClosed => self.reopen_last(),
            Action::NextWaiting => self.next_waiting(),
            Action::WriteToAgent => self.write_to_agent(),
            Action::AnswerAgent(n) => self.answer_top(n),
            Action::GoToFile => self.sidebar.go_to_file(),
            Action::ToggleFile => {
                if !self.sidebar.toggle_file() {
                    self.sidebar.go_to_file();
                }
            }
            Action::Review => self.sidebar.toggle_review(),
            Action::ReviewNext => self.sidebar.step_review(1),
            Action::ReviewPrev => self.sidebar.step_review(-1),
            Action::CommitMessage => self.sidebar.write_commit(),
            Action::NewBranch => {
                // (In the project of the pane, not of the one Review or Files went to look at.)
                self.sidebar.back_to(self.focused_cwd());
                self.new_branch(None);
            }
            Action::ShowHistory => self.view(crate::sidebar::Tab::History),
            Action::ShowLaunchpad => self.view(crate::sidebar::Tab::Launch),
            Action::ShowUsage if self.config.any_ai_tool() => self.view(crate::sidebar::Tab::Ai),
            // (With no AI tool on there is nothing to show but where to turn one on.)
            Action::ShowUsage => {
                self.settings_section_by_name("ai");
                self.settings_open = true;
            }
            Action::Find => self.open_search(),
            Action::AskSelection => self.ask_about_selection(),
            Action::OpenPalette => self.toggle_finder(),
            Action::OpenSettings => self.settings_open = !self.settings_open,
            Action::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            _ => {}
        }
    }

    /// One zoom step: +1 bigger, -1 smaller, 0 reset. Scales the text or the whole UI (setting).
    fn zoom_step(&mut self, dir: i32) {
        let c = &mut self.config;
        let label = if c.zoom_ui {
            c.ui_scale = match dir {
                0 => 1.0,
                d => ((c.ui_scale + 0.1 * d as f32) * 20.0).round() / 20.0,
            }
            .clamp(0.6, 2.0);
            format!("Zoom {:.0}%", c.ui_scale * 100.0)
        } else {
            c.font_size = match dir {
                0 => Config::default().font_size,
                d => c.font_size + d as f32,
            }
            .clamp(6.0, 48.0);
            format!("Font {}px", c.font_size)
        };
        self.zoom_hud = Some((label, Instant::now()));
    }

    /// Shows a view beside the panes, or takes it away. From Settings it always shows it, in their place.
    fn view(&mut self, tab: crate::sidebar::Tab) {
        if std::mem::take(&mut self.settings_open) {
            self.sidebar.open = false;
        }
        self.sidebar.toggle_view(tab);
    }

    /// Ctrl + mouse wheel (or pinch) zooms, one step per notch.
    fn wheel_zoom(&mut self, ctx: &egui::Context) {
        // (Over a file it is for the picture there.)
        if self.modal_open() || self.stage.file.is_some_and(|r| ctx.pointer_latest_pos().is_some_and(|p| r.contains(p))) {
            return;
        }
        let z = ctx.input(|i| i.zoom_delta());
        if z == 1.0 {
            return;
        }
        self.zoom_accum *= z;
        while self.zoom_accum >= 1.12 {
            self.zoom_accum /= 1.12;
            self.zoom_step(1);
        }
        while self.zoom_accum <= 1.0 / 1.12 {
            self.zoom_accum *= 1.12;
            self.zoom_step(-1);
        }
    }

    /// Floating notices of what happened out of sight, stacked up from the bottom right of `area`: each stays 5 s (as long as the
    /// pointer is on it) and is as high as its words need. A click goes to its pane.
    fn toasts_ui(&mut self, ctx: &egui::Context, area: Rect) {
        use look::W;
        if self.toasts.is_empty() || !area.is_positive() {
            return;
        }
        let win_focused = ctx.input(|i| i.focused);
        let active_pane = self.tab().map(|t| t.focus);
        let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 0.05);
        let anim = self.config.animations;
        let (theme, look) = (self.theme.clone(), self.look.clone());

        // Drop toasts whose pane was closed or just became focused.
        self.toasts.retain(|t| t.pane == NO_PANE || self.panes.contains_key(&t.pane) && !(win_focused && active_pane == Some(t.pane)));

        const FADE_IN: f32 = 0.20;
        const FADE_OUT: f32 = 0.50;
        // What is before the words, and what the × needs beside the first of them.
        const LEFT: f32 = 46.0;
        const RIGHT: f32 = 36.0;
        let w = 340.0_f32.min((area.width() - 32.0).max(180.0));
        let mut y_bottom = area.max.y - 16.0;
        let (mut jump, mut dismiss) = (None, None);

        for idx in (0..self.toasts.len()).rev() {
            let t = &mut self.toasts[idx];
            t.age += dt;
            let in_t = if anim { (t.age / FADE_IN).clamp(0.0, 1.0) } else { 1.0 };
            let ease_in = 1.0 - (1.0 - in_t).powi(3);
            let out_a = if t.remaining >= 0.0 { 1.0 } else if anim { (1.0 + t.remaining / FADE_OUT).clamp(0.0, 1.0) } else { 0.0 };
            let alpha = ease_in * out_a;
            let slide_y = if anim { (1.0 - ease_in) * 10.0 } else { 0.0 };

            // The words, wrapped: nothing of them is cut but what goes on for lines.
            let words = |s: &str, font: FontId, ink: egui::Color32, wide: f32, rows: usize| {
                let mut job = egui::text::LayoutJob::simple(s.to_string(), font, ink, wide);
                job.wrap.max_rows = rows;
                ctx.fonts(|f| f.layout_job(job))
            };
            let title = words(&t.summary, look::ui(13.0, W::SemiBold), look.ink1, w - LEFT - RIGHT, 2);
            let body = (!t.body.is_empty()).then(|| words(&t.body, look::ui(12.5, W::Regular), look.ink2, w - LEFT - 16.0, 3));
            let text_h = title.size().y + body.as_ref().map_or(0.0, |b| b.size().y + 3.0);
            let h = (text_h + 24.0).max(48.0);
            let min = egui::pos2(area.max.x - w - 16.0, y_bottom - h + slide_y);
            y_bottom -= h + 8.0;

            let dot_col = crate::app::chrome::attention_color(&t.att, &theme);
            let pane_id = t.pane;
            let agent = self.idents.by_pane.get(&pane_id).and_then(|i| Some((i.tool?, i.hue?)));
            let mut hovered = false;

            egui::Area::new(egui::Id::new(("s-term-toast", pane_id, idx))).order(egui::Order::Tooltip).fixed_pos(min).show(ctx, |ui| {
                ui.set_opacity(alpha);
                let (r, resp) = ui.allocate_exact_size(vec2(w, h), CLICK);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title.text()));
                let xr = Rect::from_center_size(egui::pos2(r.max.x - 18.0, r.min.y + 20.0), vec2(24.0, 24.0));
                let xresp = ui.interact(xr, egui::Id::new(("s-term-toast-x", pane_id, idx)), CLICK);
                xresp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close"));
                hovered = resp.hovered() || xresp.hovered();
                let leads = pane_id != NO_PANE;
                if xresp.hovered() || hovered && leads {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let p = ui.painter();
                let lit = if hovered && leads { 1.0 } else { 0.0 };
                crate::glass::float(p, r, 12.0, crate::theme::lerp_color(theme.elevated, look.raised2, 0.5 * lit), &theme);
                p.rect_stroke(r.shrink(0.5), 12.0, egui::Stroke::new(1.0_f32, crate::theme::lerp_color(look.line, dot_col, 0.4 + 0.3 * lit)));
                // Whose it is: the agent's tile, with its state on the corner; else the state alone.
                let c = egui::pos2(r.min.x + 24.0, r.min.y + 24.0);
                match agent {
                    Some((tool, hue)) => {
                        look::tile(p, &look, tool, hue, false, c, 22.0);
                        p.circle_filled(c + vec2(10.0, 10.0), 5.5, theme.elevated);
                        p.circle_filled(c + vec2(10.0, 10.0), 4.0, dot_col);
                    }
                    None => drop(p.circle_filled(c, 4.0, dot_col)),
                }
                let y = r.center().y - text_h / 2.0;
                let under = y + title.size().y + 3.0;
                p.galley(egui::pos2(r.min.x + LEFT, y), title, look.ink1);
                if let Some(b) = body {
                    p.galley(egui::pos2(r.min.x + LEFT, under), b, look.ink2);
                }
                if xresp.hovered() {
                    p.rect_filled(xr, 6.0, look.raised2);
                }
                crate::icons::draw(p, crate::icons::Icon::Close, crate::icons::center_rect(xr.center(), 11.0), if xresp.hovered() { look.ink1 } else { look.ink3 });
                if xresp.clicked() {
                    dismiss = Some(idx);
                } else if resp.clicked() {
                    jump = Some(pane_id);
                }
            });

            if !hovered {
                self.toasts[idx].remaining -= dt;
            }
        }

        if let Some(i) = dismiss {
            self.toasts.remove(i);
        }
        if let Some(pane) = jump {
            self.focus_pane(pane);
            self.toasts.retain(|t| t.pane != pane);
        }
        self.toasts.retain(|t| t.remaining > -FADE_OUT);
        if !self.toasts.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Small pill showing the zoom level, fading out, in the middle of `area`.
    fn zoom_hud(&mut self, ctx: &egui::Context, area: Rect) {
        let Some((label, at)) = &self.zoom_hud else { return };
        let age = at.elapsed().as_secs_f32();
        if age > 1.3 {
            self.zoom_hud = None;
            return;
        }
        let alpha = if age < 0.9 { 1.0 } else { 1.0 - (age - 0.9) / 0.4 };
        ctx.request_repaint();
        let theme = &self.theme;
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("s-term-zoom-hud")));
        let g = p.layout_no_wrap(label.clone(), FontId::proportional(15.0), theme.text.gamma_multiply(alpha));
        let c = area.center();
        let r = Rect::from_center_size(c, g.size() + vec2(56.0, 22.0));
        p.rect_filled(r, 12.0, theme.elevated.gamma_multiply(0.96 * alpha));
        p.rect_stroke(r.shrink(0.5), 12.0, egui::Stroke::new(1.0_f32, theme.border.gamma_multiply(alpha)));
        let icon = if label.ends_with('%') { crate::icons::Icon::Search } else { crate::icons::Icon::Check };
        crate::icons::draw(&p, icon, crate::icons::center_rect(egui::pos2(r.min.x + 22.0, c.y), 16.0), theme.accent.gamma_multiply(alpha));
        p.galley(egui::pos2(r.min.x + 40.0, c.y - g.size().y / 2.0), g, theme.text);
    }

    /// The layer of the dialog Tab goes round in, while Settings (not while it waits for a shortcut's key)
    /// or the setup dialog is open.
    fn dialog_layer(&self) -> Option<egui::LayerId> {
        let id = if self.closing.open() {
            "s-term-closing"
        } else if self.setup.is_some() {
            "s-term-setup"
        } else if self.branching.is_some() {
            "s-term-new-branch"
        } else if self.settings_open && self.settings.capturing_key.is_none() {
            "s-term-settings"
        } else {
            return None;
        };
        Some(egui::LayerId::new(egui::Order::Foreground, egui::Id::new(id)))
    }

    fn modal_open(&self) -> bool {
        // The Ask popup in its own window leaves the terminal usable.
        let ask_floating = self.palette.mode == palette::Mode::Ask && self.palette.ask_windowed;
        (self.palette.open && !ask_floating) || self.settings_open || self.setup.is_some() || self.branching.is_some() || self.closing.open() || self.picking.is_some()
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        let (events, mods) = ctx.input(|i| (i.events.clone(), i.modifiers));
        if !self.settings_open {
            // (Left while it waited for a shortcut's keys: it doesn't go on waiting.)
            self.settings.capturing_key = None;
        }
        self.sidebar.viewer_copied(ctx);
        let image_ctrl_v = std::mem::take(&mut self.image_v);
        if menu_takes_keys(ctx, &events) {
            return;
        }
        if self.picking.is_some() {
            return self.pick_keys(ctx, &events);
        }
        if self.moving.is_some() {
            return self.moving_keys(&events);
        }
        let field = self.sidebar.typing() || self.search.typing || self.tab_typing || self.telling.typing();
        if self.tail.takes(field, &events, Instant::now()) {
            return;
        }
        // So does a text field in the side panel, search bar, or tab rename (they report this from the last frame).
        // And while files are dragged, Esc lets go of them.
        if self.modal_open() || self.sidebar.typing() || self.sidebar.dragging().is_some() || self.search.typing || self.tab_typing || self.telling.typing() {
            // Overlays own the keyboard: Esc closes the top one, nothing reaches the shell.
            for (i, ev) in events.into_iter().enumerate() {
                if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                    if self.closing.open() {
                        if key == Key::Escape {
                            self.closing.keep();
                        }
                        continue;
                    }
                    if self.setup.is_some() || self.settings.capturing_key.is_some() {
                        continue;
                    }
                    match input::action_for_with(key, modifiers, &self.config.keybindings) {
                        Some(Action::OpenPalette) => {
                            self.toggle_finder();
                            self.hold_keys(ctx, i + 1, self.palette.open);
                            return;
                        }
                        Some(Action::OpenSettings) => {
                            self.palette.open = false;
                            self.settings_open = !self.settings_open;
                        }
                        // (What is shown beside the panes takes the place of Settings.)
                        Some(a @ (Action::ToggleSidebar | Action::ShowHistory | Action::ShowLaunchpad | Action::ShowUsage)) if self.settings_open && !self.palette.open && self.branching.is_none() => match a {
                            Action::ToggleSidebar => self.view(crate::sidebar::Tab::Files),
                            a => self.do_action(a, ctx),
                        },
                        Some(Action::Find) if self.search.typing => self.open_search(),
                        Some(Action::GoToFile) if !self.palette.open && !self.settings_open => {
                            self.sidebar.go_to_file();
                            self.hold_keys(ctx, i + 1, true);
                            return;
                        }
                        _ if key == Key::Escape => {
                            if self.sidebar.cancel_drag() {
                            } else if self.branching.is_some() {
                                // (Esc closes a list that is open in it first.)
                                if !ctx.memory(|m| m.any_popup_open()) {
                                    self.close_new_branch();
                                }
                            } else if self.palette.open {
                                self.palette.open = false;
                            } else if self.sidebar.typing() || self.telling.typing() {
                                // (The field takes it.)
                            } else if self.settings_open {
                                self.settings_open = false;
                            } else if self.search.open {
                                self.search.close();
                            }
                        }
                        _ => {}
                    }
                }
            }
            return;
        }
        if events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. })) {
            // Esc closes an open menu, and doesn't also stop the agent in the pane.
            if ctx.memory(|m| m.any_popup_open()) {
                // (Here too: one whose button is out of view would stay open, and keep every Esc.)
                ctx.memory_mut(|m| m.close_popup());
                return;
            }
            // With the whole stage for a file, it goes back to what the file was opened from; for Review, to the panes.
            if self.sidebar.viewer_has_esc() {
                self.sidebar.viewer_escape();
                return;
            }
            if self.unseen() {
                self.sidebar.undock();
                return;
            }
        }
        // The few keys the file on show has of its own.
        let events = self.sidebar.viewer_keys(events);
        if image_ctrl_v && !self.unseen() {
            self.send_input(vec![0x16]);
        }
        let mode = self.focused_mode();
        let to = input::KeyTarget { app_cursor: mode.contains(TermMode::APP_CURSOR), alt_screen: mode.contains(TermMode::ALT_SCREEN), search_open: self.search.open };
        for (next, out) in input::keyboard_frame(&events, mods, &self.config.keybindings, to) {
            match out {
                input::KeyOut::Action(a) => {
                    self.do_action(a, ctx);
                    if self.keys_moved(ctx, next, a) {
                        break;
                    }
                }
                // Text just selected in Review or in a file is what Ctrl+C is about; anything typed lets go of it, so that the
                // next one interrupts the program again.
                input::KeyOut::Bytes(b) if b == [3] && self.sidebar.viewer_copies(ctx) => {}
                input::KeyOut::Bytes(b) => {
                    self.sidebar.viewer_let_go();
                    match self.sidebar.take_selection().filter(|_| b == [3]) {
                        Some(t) => ctx.output_mut(|o| o.copied_text = t),
                        None if self.unseen() => self.say_unseen(),
                        None => self.send_input(b),
                    }
                }
                input::KeyOut::CopySelection => self.copy_selection(ctx),
                input::KeyOut::Paste(_) if self.unseen() => self.say_unseen(),
                input::KeyOut::Paste(s) => self.paste(&s),
                input::KeyOut::CloseSearch => self.search.close(),
            }
        }
    }

    /// Whether the shortcut `a` opened something that takes the keyboard. What was typed after it in the same frame (a frame
    /// can last a second on a busy PC), from the event `next` on, is for that and not for the shell: the box and other text
    /// fields get it as typed. A page or a question gets none of it, since nobody has seen it yet.
    fn keys_moved(&mut self, ctx: &egui::Context, next: usize, a: Action) -> bool {
        let the_box = self.palette.open && self.palette.mode == palette::Mode::Commands;
        if the_box || self.branching.is_some() || self.telling.opening() || a == Action::GoToFile || (a == Action::CommitMessage && self.sidebar.commit_opening()) || (a == Action::Find && (self.search.open || self.sidebar.viewer_finding())) {
            self.hold_keys(ctx, next, true);
            return true;
        }
        if !self.modal_open() && a != Action::AskSelection {
            return false;
        }
        let keys = ctx.input_mut(|i| input::keys_after(&mut i.events, next));
        if self.palette.open {
            // (The assistant's field may be in a window of its own.)
            input::type_into(&mut self.ask.input, &keys);
        }
        true
    }

    /// Takes the keys from the event `next` on out of this frame, for the next one, or for the first in which a text field
    /// has the focus.
    fn hold_keys(&mut self, ctx: &egui::Context, next: usize, field: bool) {
        let mut keys = ctx.input_mut(|i| input::keys_after(&mut i.events, next));
        // (Those the box had left for later came after these.)
        keys.append(&mut self.held);
        self.held = keys;
        self.held_for = (field && !self.held.is_empty()).then(|| (Instant::now(), 0));
        if !self.held.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Before a frame: gives it the keys that were held back, ahead of its own, and holds back those the box can't take yet.
    fn feed_keys(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // egui-winit swallows a Ctrl+V press whole and sends a Paste event only when the clipboard
        // has text, so with just an image on it (a screenshot) nothing arrives and Claude Code never
        // gets its Ctrl+V. The V release still comes through: one with no press or Paste before it
        // is that Ctrl+V. (Tracked here, where each event passes once, so the pairs stay in step.)
        for ev in &raw.events {
            match ev {
                egui::Event::Key { key: Key::V, pressed: true, .. } | egui::Event::Paste(_) => self.v_seen = true,
                egui::Event::Key { key: Key::V, pressed: false, modifiers, .. } => self.image_v |= !std::mem::take(&mut self.v_seen) && !modifiers.shift,
                _ => {}
            }
        }
        if !self.held.is_empty() {
            if let Some((since, frames)) = self.held_for {
                let ready = ctx.memory(|m| m.focused()).is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
                if !ready && (frames < 20 || since.elapsed() < Duration::from_secs(1)) {
                    // The field isn't there yet (a side panel slides in first): this frame's keys queue behind them.
                    self.held_for = Some((since, frames + 1));
                    self.held.extend(input::keys_after(&mut raw.events, 0));
                    ctx.request_repaint();
                    return;
                }
                if !ready {
                    // It never came. They were typed for it: the shell doesn't get them instead.
                    self.held.clear();
                }
                self.held_for = None;
            }
            drop(raw.events.splice(0..0, self.held.drain(..)));
        }
        if self.palette.open && self.palette.mode == palette::Mode::Commands {
            let cut = input::box_cut(&raw.events);
            self.held = input::keys_after(&mut raw.events, cut);
            if !self.held.is_empty() {
                ctx.request_repaint();
            }
        }
    }

    // ---------------------------------------------------------------- terminal events

    fn process_term_events(&mut self, ctx: &egui::Context) {
        let mut dead = Vec::new();
        let mut bells = Vec::new();
        while let Ok((id, ev)) = self.rx.try_recv() {
            let Some(pane) = self.panes.get_mut(&id) else { continue };
            match ev {
                TermEvent::Title(t) => {
                    let t = crate::pane::title_from(t);
                    self.fallbacks.want_text(ctx, &t);
                    pane.title = t;
                }
                TermEvent::ResetTitle => pane.title = "shell".into(),
                TermEvent::PtyWrite(s) => pane.answer(s.into_bytes()),
                TermEvent::ClipboardStore(_, s) => ctx.output_mut(|o| o.copied_text = s),
                TermEvent::ColorRequest(i, fmt) => {
                    let c = self.theme.index(i, pane.term.lock().colors());
                    pane.answer(fmt(alacritty_terminal::vte::ansi::Rgb { r: c.r, g: c.g, b: c.b }).into_bytes());
                }
                TermEvent::TextAreaSizeRequest(fmt) => {
                    let s = fmt(pane.window_size());
                    pane.answer(s.into_bytes());
                }
                TermEvent::Wakeup => {
                    pane.note_output();
                    if self.search.open && self.search.pane == Some(id) {
                        self.search.dirty = true;
                    }
                }
                TermEvent::Bell => bells.push(id),
                TermEvent::ChildExit(_) | TermEvent::Exit => dead.push(id),
                _ => {}
            }
        }
        for id in bells {
            self.note_attention(ctx, id, crate::pane::Attention::Bell);
        }
        for id in dead {
            self.close_pane(id);
        }
    }

    /// Records an attention event (bell, finished command, agent ready) on `id` if the user isn't
    /// actively looking at it, and sends a desktop notification when it's in another tab or the
    /// window is unfocused.
    fn note_attention(&mut self, ctx: &egui::Context, id: PaneId, att: crate::pane::Attention) {
        let win_focused = ctx.input(|i| i.focused);
        let is_active_pane = self.tab().is_some_and(|t| t.focus == id);
        let is_active_tab = self.tab().is_some_and(|t| t.root.contains(id));
        if win_focused && is_active_pane {
            return;
        }
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let title = chrome::tab_title(&pane.title).to_string();
        let pane_status = pane.status.clone();
        if !is_active_pane || !win_focused {
            pane.attention = Some(att.clone());
        }
        // Told already, by the desktop notification its I/O thread sent while the window was hidden: the mark
        // on its tab is enough, no second sound or toast once the window shows again.
        let told = matches!(&att, crate::pane::Attention::Status { seq, .. } if pane_status.notified(*seq));
        if (!win_focused || !is_active_tab) && self.config.desktop_notifications && self.devshot.is_none() && !told {
            // A question gets through sooner, but a program can't flood the desktop with them either.
            let cooldown = Duration::from_secs(if att.waits() { 2 } else { 5 });
            if pane.last_notified.is_none_or(|t| t.elapsed() >= cooldown) {
                pane.last_notified = Some(Instant::now());
                let summary = match &att {
                    crate::pane::Attention::Bell => format!("Bell in {title}"),
                    crate::pane::Attention::Done { .. } => att.label(),
                    crate::pane::Attention::Agent(msg) => msg.clone(),
                    crate::pane::Attention::Status { title, .. } => title.clone(),
                };
                let body = match &att {
                    crate::pane::Attention::Bell => "A terminal pane is asking for attention.".into(),
                    crate::pane::Attention::Done { .. } | crate::pane::Attention::Agent(_) => title,
                    // Its own words first (the question it asks), then where it is.
                    crate::pane::Attention::Status { msg: Some(m), .. } => format!("{m}\n{title}"),
                    crate::pane::Attention::Status { msg: None, .. } => title,
                };
                let sound = self.config.notification_sound.then_some(match &att {
                    crate::pane::Attention::Bell => crate::notify::Sound::Bell,
                    _ => crate::notify::Sound::Tone(self.config.notification_tone),
                });
                if win_focused {
                    // Inside S-term (background tab): show a 5 s fading glass toast + play the sound.
                    if let Some(s) = sound {
                        crate::notify::play_sound(s);
                    }
                    self.toasts.retain(|t| t.pane != id);
                    self.toasts.push(Toast { pane: id, att, summary, body, age: 0.0, remaining: 5.0 });
                    if self.toasts.len() > 3 {
                        self.toasts.remove(0);
                    }
                } else if !matches!(&att, crate::pane::Attention::Status { seq, .. } if !pane_status.claim_notice(*seq)) {
                    // Window unfocused/hidden: send a clickable OS desktop notification + sound (unless the
                    // pane's I/O thread already sent this one while the window wasn't drawn).
                    crate::notify::send(ctx.clone(), id, summary, body, sound, self.notify_tx.clone(), self.activator.clone());
                }
            }
        }
    }

    /// Polls every pane for completed long-running commands or AI agent turns.
    fn poll_pane_activity(&mut self, ctx: &egui::Context) {
        let ids: Vec<PaneId> = self.panes.keys().copied().collect();
        let mut events = Vec::new();
        for id in ids {
            if let Some(p) = self.panes.get_mut(&id) {
                if let Some(att) = p.poll_activity() {
                    events.push((id, att));
                }
            }
        }
        for (id, att) in events {
            self.note_attention(ctx, id, att);
        }
    }

    fn run_sidebar_actions(&mut self, ctx: &egui::Context, actions: Vec<UiAction>) {
        for a in actions {
            match a {
                UiAction::Insert(text) => self.send_input(text.into_bytes()),
                UiAction::Copy(text) => ctx.output_mut(|o| o.copied_text = text),
                UiAction::OpenExternal(path) => self.external(move |token| crate::files::open_external(path.as_os_str(), token)),
                UiAction::OpenInDocs(path) => self.external(move |token| crate::files::open_in_docs(&path, token)),
                UiAction::OpenUrl(url) => self.external(move |token| crate::files::open_external(url.as_ref(), token)),
                UiAction::ShowInFolder(path) => self.external(move |token| crate::files::show_in_folder(&path, token)),
                UiAction::ViewAt(path, line) => self.sidebar.open_preview_at(path, line),
                UiAction::Reveal(path) => self.sidebar.reveal(&path),
                UiAction::Edit(path, line) => self.edit_file(&path, line),
                UiAction::NewBranch(name) => self.new_branch(name),
                UiAction::OpenTree(path) => self.open_tree(path, None),
                UiAction::Finish(f) => self.finish_tree(f),
                UiAction::Next(next) => self.next_step(next),
                UiAction::Tell(pane, text, comment) => self.tell_agent(pane, text, comment),
                UiAction::Terminal(dir) => drop(self.split_at(Orientation::SideBySide, Some(dir))),
                UiAction::Settings(section) => {
                    self.settings_section_by_name(section);
                    self.settings_open = true;
                }
                UiAction::Run(line) => {
                    let pane = self.split_at(Orientation::SideBySide, self.focused_cwd());
                    self.to_type.extend(pane.map(|p| (p, line, Instant::now())));
                }
                UiAction::Drop(paths, pos) => self.drop_paths(&paths, pos),
                UiAction::Launcher(id, op) => self.launch_op(id, op),
                UiAction::History(id, op) => self.history_op(id, op),
                UiAction::FocusPane(None, id) => {
                    self.focus_pane(id);
                }
                UiAction::FocusPane(Some(window), id) => self.peers.focus(window, id),
                UiAction::Answer(id, menu, pick) => {
                    // Off the UI thread: each key waits until the screen shows the one before took. If the answer
                    // can't be given (the question changed, or was answered in the pane), the pane comes into view.
                    let (Some(pane), shown) = (self.panes.get(&id), self.notify_tx.clone()) else { continue };
                    let handle = pane.handle();
                    // (Its card stands until the screen is read again: a second click there is no answer to what comes next, and
                    // may not take the keyboard to the pane either.)
                    let again = self.answered.as_ref().is_some_and(|(p, m, at)| *p == id && m.same_question(&menu) && at.elapsed() < ANSWERED);
                    if again {
                        continue;
                    }
                    self.answered = Some((id, menu.clone(), std::time::Instant::now()));
                    let ctx = ctx.clone();
                    std::thread::Builder::new().name("s-term-answer".into()).spawn(move || {
                        if let Err(e) = handle.choose(&menu, pick) {
                            eprintln!("s-term: {e}");
                            let _ = shown.send(id);
                            ctx.request_repaint();
                        }
                    }).ok();
                }
            }
        }
    }

    /// Pane under a screen position.
    fn pane_at(&self, pos: egui::Pos2) -> Option<crate::pane::PaneId> {
        self.rects.iter().find(|(_, r)| r.contains(pos)).map(|(id, _)| *id)
    }

    /// Runs `open` on a thread of its own, with what lets the program it opens come to the front.
    fn external(&self, open: impl FnOnce(crate::files::Token) + Send + 'static) {
        let activator = self.activator.clone();
        let _ = std::thread::Builder::new().name("s-term-open".into()).spawn(move || open(activator.and_then(|a| a.token())));
    }

    /// Opens a file in the user's editor: one that runs in a terminal gets a pane beside the focused one.
    fn edit_file(&mut self, path: &std::path::Path, line: Option<usize>) {
        let (cmd, window) = crate::files::editor_command(&crate::files::editor(&self.config.editor), path, line);
        if window {
            self.external(move |token| crate::files::run_editor(&cmd, token));
        } else if let Some(pane) = self.split_at(Orientation::SideBySide, path.parent().map(|d| d.to_path_buf())) {
            self.to_type.push((pane, cmd, Instant::now()));
        }
    }

    /// Types the command lines waiting for a new pane's prompt.
    fn type_tick(&mut self, ctx: &egui::Context) {
        let panes = &self.panes;
        self.to_type.retain(|(id, line, since)| {
            let Some(p) = panes.get(id) else { return false };
            // (A prompt the heuristic doesn't know counts after a moment, as for the Launchpad.)
            let ready = p.at_empty_prompt() || (since.elapsed() > Duration::from_millis(1500) && p.foreground().1);
            if ready {
                p.write(format!("{line}\r").into_bytes());
            }
            !ready && since.elapsed() < Duration::from_secs(10)
        });
        if !self.to_type.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    /// Files dragged out of the panel and past the window's edge go to the compositor, which other programs take them
    /// from; and a drag from another program learns whether it can be let go where it is.
    fn drag_out(&mut self, ctx: &egui::Context) {
        let can = |app: &Self, p: egui::Pos2| app.sidebar.drop_dir().is_some() || app.pane_at(p).is_some() || app.stage.file.is_some_and(|r| r.contains(p)) || app.plus_rect.expand(4.0).contains(p);
        let over = self.dnd.as_ref().and_then(|d| d.over()).map(|p| can(self, p));
        let Some(dnd) = &mut self.dnd else { return };
        if let Some(yes) = over {
            dnd.accept(yes);
            return;
        }
        let (down, pos) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos()));
        let (Some(paths), Some(pos)) = (self.sidebar.dragging(), pos) else { return };
        if down && !ctx.screen_rect().contains(pos) && dnd.start(paths, pos, ctx.pixels_per_point(), &self.theme) {
            self.sidebar.drag_went_out();
            ctx.request_repaint();
        }
    }

    /// Paths dropped somewhere in the window.
    /// - On the file on show: it shows this one.
    /// - On the tab bar's "+": one new tab per folder (a file opens its parent folder).
    /// - On a pane at an empty shell prompt, a single folder: `cd` into it. With something
    ///   typed already (say `cp -r `), the path is pasted instead.
    /// - Otherwise: focus the pane and paste the quoted absolute paths (Claude Code turns
    ///   pasted image paths into attachments).
    fn drop_paths(&mut self, paths: &[std::path::PathBuf], pos: egui::Pos2) {
        if self.plus_rect.expand(4.0).contains(pos) {
            for p in paths {
                let dir = if p.is_dir() { Some(p.clone()) } else { p.parent().map(|d| d.to_path_buf()) };
                self.open_tab_at(dir);
            }
            return;
        }
        if self.stage.file.is_some_and(|r| r.contains(pos)) {
            match paths.first() {
                Some(p) if p.is_dir() => self.sidebar.reveal(p),
                Some(p) => self.sidebar.open_preview(p.clone()),
                None => {}
            }
            return;
        }
        let Some(id) = self.pane_at(pos) else { return };
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.focus = id;
        }
        if let [dir] = paths {
            if dir.is_dir() && self.panes.get(&id).is_some_and(|p| p.at_empty_prompt()) {
                if let Some(p) = self.panes.get(&id) {
                    let cmd = format!("cd {}\r", crate::sidebar::quote(&dir.to_string_lossy()));
                    p.term.lock().scroll_display(Scroll::Bottom);
                    p.write(cmd.into_bytes());
                }
                return;
            }
        }
        let text: Vec<String> = paths.iter().map(|p| crate::sidebar::quote(&p.to_string_lossy())).collect();
        self.paste(&format!("{} ", text.join(" ")));
    }

    /// Files dragged in from the desktop / file manager.
    fn os_file_drops(&mut self, ctx: &egui::Context) {
        let (files, pos) = ctx.input(|i| (i.raw.dropped_files.clone(), i.pointer.latest_pos()));
        let paths: Vec<_> = files.into_iter().filter_map(|f| f.path).collect();
        if paths.is_empty() {
            return;
        }
        if let Some(dir) = self.sidebar.drop_dir().map(|d| d.to_path_buf()) {
            return self.sidebar.copy_in(paths, dir);
        }
        let pos = pos.or_else(|| self.rects.iter().find(|(id, _)| Some(*id) == self.tab().map(|t| t.focus)).map(|(_, r)| r.center()));
        if let Some(pos) = pos {
            self.drop_paths(&paths, pos);
        }
    }

    // ---------------------------------------------------------------- metrics & title

    /// Adds system fonts for the characters the terminal met that no installed font has.
    fn font_fallbacks(&mut self, ctx: &egui::Context) {
        // egui switches fonts at the start of the frame after `set_fonts`. Only then are the cell
        // size and the cached glyphs out of date.
        if std::mem::take(&mut self.fonts_changed) {
            self.metrics_for = (0.0, 0.0, 0.0);
        }
        let seen = self.sidebar.new_chars();
        self.fallbacks.want_text(ctx, &seen);
        for c in self.glyphs.missing.drain(..) {
            self.fallbacks.want(c);
        }
        if self.fallbacks.poll() {
            let font = fonts::install(ctx, &self.config.font_family, &self.fallbacks);
            self.faux_bold = font.faux_bold;
            self.glyphs.sprites.set_faces(font.faces);
            self.fonts_changed = true;
            ctx.request_repaint();
        }
    }

    fn ensure_metrics(&mut self, ctx: &egui::Context) {
        let ppp = ctx.pixels_per_point();
        let key = (self.config.font_size, ppp, self.config.line_height);
        if self.metrics_for == key {
            return;
        }
        let font = FontId::monospace(self.config.font_size);
        let (w, h) = ctx.fonts(|f| {
            (f.layout_no_wrap("M".into(), font.clone(), Color32::WHITE).size().x, f.row_height(&font))
        });
        // Whole physical pixels per cell, so every glyph lands on the pixel grid: crisp + evenly spaced.
        let snap = |v: f32| (v * ppp).round().max(1.0) / ppp;
        self.cell = vec2(snap(w), snap(h * self.config.line_height));
        self.glyphs.reset(self.config.font_size);
        self.metrics_for = key;
    }

    /// Goes to the pane that most needs the user: a program that waits for an answer (the one that has
    /// waited longest first), then one that failed, then one that finished or rang, unseen. The pane in
    /// view is skipped, so pressing again moves on. With none here, another window's waiting agent.
    fn next_waiting(&mut self) {
        use crate::status::State;
        let current = self.tab().map(|t| t.focus);
        let mut found: Vec<(u8, Instant, PaneId)> = Vec::new();
        for t in &self.tabs {
            let mut ids = Vec::new();
            t.root.leaves(&mut ids);
            for id in ids {
                let Some(p) = self.panes.get(&id) else { continue };
                let s = p.status.summary();
                let rank = match (s.as_ref().map(|s| s.state), &p.attention) {
                    (Some(State::Blocked), _) => 0,
                    // (One that failed needs the user until it is answered or put away, as its card says.)
                    (Some(State::Error), _) if self.sidebar.agents.iter().find(|a| a.window.is_none() && a.pane == id).is_none_or(|a| !self.telling.put_away((None, id), a.since)) => 1,
                    (Some(State::Error), _) => continue,
                    (_, Some(a)) if a.is_error() => 1,
                    (Some(State::Done), _) if s.as_ref().is_some_and(|s| s.unseen) => 2,
                    (_, Some(_)) => 2,
                    // (An agent whose program ended with an error has its card also once its pane was seen.)
                    _ if self.telling.needs((None, id)) => 1,
                    _ => continue,
                };
                found.push((rank, s.map_or_else(Instant::now, |s| s.at), id));
            }
        }
        found.sort_by_key(|(rank, at, _)| (*rank, *at));
        let order: Vec<PaneId> = found.iter().map(|&(.., id)| id).collect();
        if let Some(id) = next_in_turn(&order, current) {
            self.focus_pane(id);
            return;
        }
        let mut others = self.sidebar.agents.iter().filter(|a| a.window.is_some());
        let other = others.clone().find(|a| a.state == Some(State::Blocked)).or_else(|| others.find(|a| self.telling.needs((a.window, a.pane))));
        if let Some((pid, pane)) = other.and_then(|a| Some((a.window?, a.pane))) {
            self.peers.focus(pid, pane);
            return;
        }
        let label = if found.is_empty() { "Nothing waits for you" } else { "Nothing else waits for you" };
        self.zoom_hud = Some((label.into(), Instant::now()));
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        // How many of this window's agents need the user, first, so it shows in the window list and the dock.
        let need = self.telling.needed_here();
        let title = match self.focused() {
            Some(p) => format!("{} — S-term", p.title),
            None => "S-term".into(),
        };
        let title = match need {
            0 => title,
            1 => format!("(1 needs you) {title}"),
            n => format!("({n} need you) {title}"),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }
}

/// The pane `Ctrl+Shift+J` goes to among those that need the user (`order`, most urgent and longest waiting
/// first): the one after the current pane, so that pressing it again reaches each in turn, or the first when
/// the current pane isn't one of them. None when the current pane is the only one.
fn next_in_turn(order: &[PaneId], current: Option<PaneId>) -> Option<PaneId> {
    let next = match order.iter().position(|&id| Some(id) == current) {
        Some(i) => order[(i + 1) % order.len()],
        None => *order.first()?,
    };
    (Some(next) != current).then_some(next)
}

/// Tab, Space and Enter belong to the shell, so outside a dialog only a text field may hold egui's focus.
/// egui gives it to the first focusable widget on Tab, and a widget with a context menu is one even with
/// `CLICK`'s senses (`context_menu` adds egui's focusable click): s-style would ring it and scroll to it.
/// Called after every widget, before s-style's ring. A text field is told by its saved state, which it has
/// from the frame it is first drawn (so focus asked for after drawing it counts too).
/// Tab and Shift+Tab in an open dialog go round the dialog's own controls (`layer`, as drawn in the last
/// frame; not the area itself, which egui makes clickable to bring it to the front, nor a scroll area's
/// drag surface or, if the dialog gave it to `dialog_scroll`, its bars, which egui 0.29 makes focusable). Left to egui 0.29,
/// which has no modal layers, Tab goes to the first control of the frame, which is in the window behind.
fn tab_in_dialog(ctx: &egui::Context, layer: egui::LayerId, raw: &mut egui::RawInput) {
    let tab = |e: &egui::Event| match e {
        egui::Event::Key { key: egui::Key::Tab, pressed: true, modifiers, .. } => Some(modifiers.shift),
        _ => None,
    };
    // Each press is a step: key repeat while frames are slow can put two in one frame.
    let steps: Vec<bool> = raw.events.iter().filter_map(tab).collect();
    if steps.is_empty() {
        return;
    }
    let bars = ctx.data(|d| d.get_temp::<egui::Id>(layer.id.with("scroll"))).map(|s| [s.with(0usize), s.with(1usize)]);
    let stop = |w: &egui::WidgetRect| w.sense.focusable && !(w.sense.drag && !w.sense.click) && w.enabled && w.id != layer.id.with("move") && !bars.is_some_and(|b| b.contains(&w.id));
    let stops: Vec<egui::Id> = ctx.viewport(|v| v.prev_pass.widgets.get_layer(layer).filter(|w| stop(w)).map(|w| w.id).collect());
    if stops.is_empty() {
        return;
    }
    raw.events.retain(|e| tab(e).is_none());
    let n = stops.len();
    let mut at = ctx.memory(|m| m.focused()).and_then(|f| stops.iter().position(|&s| s == f));
    for back in steps {
        at = Some(match (at, back) {
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
            (None, false) => 0,
            (None, true) => n - 1,
        });
    }
    if let Some(i) = at {
        ctx.memory_mut(|m| m.request_focus(stops[i]));
    }
}

/// Says which scroll area holds a dialog's content (`ScrollAreaOutput::id`), so Tab skips its bars.
pub(super) fn dialog_scroll(ui: &egui::Ui, scroll: egui::Id) {
    ui.ctx().data_mut(|d| d.insert_temp(ui.layer_id().id.with("scroll"), scroll));
}

fn drop_stray_focus(ctx: &egui::Context) {
    let Some(id) = ctx.memory(|m| m.focused()) else { return };
    if egui::TextEdit::load_state(ctx, id).is_none() {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
}

impl eframe::App for STerm {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(d) = &mut self.devshot {
            d.feed(raw);
        }
        if let Some(d) = &mut self.dnd {
            d.feed(ctx.zoom_factor(), raw, &mut self.sidebar);
        }
        self.feed_keys(ctx, raw);
        if let Some(layer) = self.dialog_layer() {
            tab_in_dialog(ctx, layer, raw);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // No phone changes a pane's size while it is drawn.
        let _drawn = crate::phone::frame();
        self.panes.values_mut().for_each(Pane::new_frame);
        self.font_fallbacks(ctx);
        self.follow_config_file();
        self.apply_config(ctx);
        // s-style's springs (the rail's pick and hover) and egui's own animations follow the animations setting.
        s_style::motion::set_reduced_motion(ctx, !self.config.animations);
        self.ensure_metrics(ctx);
        self.process_term_events(ctx);
        self.peer_requests(ctx);
        self.handle_keyboard(ctx);
        self.close_requested(ctx);
        self.wheel_zoom(ctx);
        self.phone_made();
        if self.tabs.is_empty() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if self.last_follow.elapsed() > Duration::from_millis(500) {
            self.last_follow = Instant::now();
            let cwd = self.focused_cwd();
            self.sidebar.follow(cwd);
            // (Not in screenshot mode, which asks nothing of anyone.)
            self.sidebar.usage.set_agy_quota(self.config.show_antigravity && self.devshot.is_none());
            // Screenshots with `agents` show sample ones instead.
            if !self.devshot.as_ref().is_some_and(|d| d.agents().is_some()) {
                self.track_agents();
            }
            self.tell_phone();
            self.poll_pane_activity(ctx);
        }
        if ctx.input(|i| i.focused) && !self.unseen() {
            if let Some(id) = self.tab().map(|t| t.focus) {
                if let Some(p) = self.panes.get_mut(&id) {
                    p.attention = None;
                    p.status.mark_seen();
                }
            }
        }
        self.search_tick();

        if !self.regions(ctx) {
            return;
        }
        self.update_title(ctx);
        self.primary_tick();
        self.report_focus(ctx);
        if !self.modal_open() {
            drop_stray_focus(ctx);
        }
        self.devshot(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Nobody asked for this end (the graphics or the compositor went): what runs goes on, as after a crash.
        if self.ends_unasked() {
            self.holding.leave = true;
        }
        if self.leave_running() {
            // All of it goes on (`hold.rs`). The panes aren't dropped, which would hang their shells up. The session file stays
            // for the case that the login ends before another window has them.
            self.hist.store.leave_session();
        } else {
            // The open tabs become the "last session" in the History.
            self.history_exit();
            self.panes.clear();
        }
        self.peers.leave();
        // Nothing is left to do or to save, and the threads that share the window's Wayland connection (the clipboard's, the
        // primary selection's) crash now and then when it is taken down under them.
        unsafe { libc::_exit(0) }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Transparent: frameless windows show the desktop at their rounded corners, and the Ask
        // popup's window (which shares this) is see-through around its glass. The backdrop paints
        // every pixel of the main window anyway.
        [0.0; 4]
    }
}

/// A right-click menu is open and there are keys: they are for it, and none may reach the program behind it (Esc stops an agent,
/// and Enter answers its question). Any key but the arrows, Tab and Enter closes it. egui 0.29 has no such rule of its own.
fn menu_takes_keys(ctx: &egui::Context, events: &[egui::Event]) -> bool {
    // (`CONTEXT_MENU_ID_STR` in egui's menu.rs, which isn't public. The test below holds it to that.)
    let id = egui::Id::new("__egui::context_menu");
    let mut menu = egui::menu::BarState::load(ctx, id);
    let Some(root) = menu.as_ref().map(|m| m.id) else { return false };
    let typed = events.iter().any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Copy | egui::Event::Cut));
    let mut keys = events.iter().filter_map(|e| match e { egui::Event::Key { key, pressed: true, .. } => Some(*key), _ => None }).peekable();
    if keys.peek().is_none() && !typed {
        return false;
    }
    // One whose widget went out of view stays "open" without being drawn: that one takes nothing.
    let shown = ctx.memory(|m| m.areas().visible_last_frame(&egui::LayerId::new(egui::Order::Foreground, root.with("__menu"))));
    if !shown || keys.any(|k| !matches!(k, Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::Tab | Key::Enter)) || typed {
        **menu = None;
        menu.store(ctx, id);
        ctx.request_repaint();
    }
    shown
}

/// S-term's program, as it is on the disk now.
pub fn own_program() -> PathBuf {
    resolve_self_exe(std::env::current_exe().ok(), std::env::args_os().next())
}

/// Executable to run for a new window. Linux appends `" (deleted)"` to `/proc/self/exe` once
/// the binary is rebuilt or updated on disk, so strip that suffix to launch the new build; fall
/// back to an absolute `argv[0]`, and finally `/proc/self/exe` itself (which the kernel can still
/// exec even after the file is unlinked).
fn resolve_self_exe(cur: Option<PathBuf>, arg0: Option<std::ffi::OsString>) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    if let Some(p) = cur {
        if p.is_file() {
            return p;
        }
        if let Some(stripped) = p.as_os_str().as_bytes().strip_suffix(b" (deleted)") {
            let orig = PathBuf::from(std::ffi::OsStr::from_bytes(stripped));
            if orig.is_file() {
                return orig;
            }
        }
    }
    if let Some(a) = arg0.map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file()) {
        return a;
    }
    PathBuf::from("/proc/self/exe")
}

#[cfg(test)]
mod tests {
    use super::resolve_self_exe;
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn resolve_exe_handles_rebuilt_binary() {
        let dir = std::env::temp_dir().join(format!("s-term-exe-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("s-term");
        let alt = dir.join("s-term-link");
        std::fs::write(&bin, b"").unwrap();
        std::fs::write(&alt, b"").unwrap();

        // Normal: current_exe exists on disk.
        assert_eq!(resolve_self_exe(Some(bin.clone()), None), bin);

        // Rebuilt/updated in place: Linux appends " (deleted)" to /proc/self/exe.
        let deleted = PathBuf::from(format!("{} (deleted)", bin.display()));
        assert_eq!(resolve_self_exe(Some(deleted), None), bin);

        // Removed at original path, but absolute argv[0] still points to an existing binary.
        let gone = PathBuf::from(format!("{} (deleted)", dir.join("missing").display()));
        assert_eq!(resolve_self_exe(Some(gone.clone()), Some(OsString::from(&alt))), alt);

        // Relative argv[0] is ignored (new_window changes current_dir); falls back to /proc/self/exe.
        assert_eq!(resolve_self_exe(Some(gone), Some(OsString::from("./s-term"))), PathBuf::from("/proc/self/exe"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Tab in the shell must not move egui's focus: `context_menu` gives its widget egui's focusable
    /// click sense, so Tab focused the tab chip (s-style then ringed it); a text field keeps its focus,
    /// also one asked for after it was drawn.
    #[test]
    fn tab_in_the_shell_leaves_widgets_alone_and_text_fields_keep_focus() {
        use egui::{Event, Id, Key, RawInput};
        let ctx = egui::Context::default();
        let (chip, field) = (Id::new("chip"), Id::new("field"));
        let mut text = String::new();
        let mut frame = |keys: &[Key], focus_field_after: bool| {
            let events = keys.iter().map(|&key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }).collect();
            let _ = ctx.run(RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let r = ui.interact(egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(100.0, 30.0)), chip, super::CLICK_DRAG);
                    r.context_menu(|ui| {
                        ui.label("Close");
                    });
                    let f = ui.add(egui::TextEdit::singleline(&mut text).id(field));
                    if focus_field_after {
                        f.request_focus();
                    }
                });
                super::drop_stray_focus(ctx);
            });
            ctx.memory(|m| m.focused())
        };
        frame(&[], false);
        assert_eq!(frame(&[Key::Tab], false), None, "Tab gave a widget egui's focus");
        assert_eq!(frame(&[], false), None);
        assert_eq!(frame(&[], true), Some(field), "a text field asked for focus after it was drawn lost it");
        assert_eq!(frame(&[], false), Some(field));
        // Tab from the field moves focus on; it doesn't stay on a widget.
        assert_eq!(frame(&[Key::Tab], false), None);
        assert_eq!(frame(&[], false), None);
    }

    /// In a dialog (Settings, setup), Tab goes round the dialog's controls, Shift+Tab back, and nothing
    /// behind it is reached. Before, Tab went to the tab chip behind the dialog (a context menu makes it
    /// a Tab stop), which lost the focus a frame later: no control in Settings could be reached.
    #[test]
    fn tab_goes_round_the_open_dialog_and_never_behind_it() {
        use egui::{Event, Id, Key, Modifiers, RawInput, Sense};
        let ctx = egui::Context::default();
        let layer = egui::LayerId::new(egui::Order::Foreground, Id::new("dialog"));
        let (chip, a, b, c) = (Id::new("chip"), Id::new("a"), Id::new("b"), Id::new("c"));
        let frame = |key: Option<(Key, Modifiers)>| {
            let events = key.into_iter().map(|(key, modifiers)| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }).collect();
            let mut raw = RawInput { events, ..Default::default() };
            super::tab_in_dialog(&ctx, layer, &mut raw);
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.interact(egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(100.0, 30.0)), chip, super::CLICK_DRAG).context_menu(|ui| {
                        ui.label("Close");
                    });
                });
                egui::Area::new(Id::new("dialog")).order(egui::Order::Foreground).fixed_pos(egui::pos2(200.0, 100.0)).show(ctx, |ui| {
                    let scroll = egui::ScrollArea::vertical().max_height(50.0).show(ui, |ui| {
                        // b takes keys only, as s-style's segmented choice does.
                        for (id, sense) in [(a, Sense::click()), (b, Sense::focusable_noninteractive()), (c, Sense::click_and_drag())] {
                            let r = ui.allocate_space(egui::vec2(40.0, 20.0)).1;
                            ui.interact(r, id, sense);
                        }
                    });
                    super::dialog_scroll(ui, scroll.id);
                });
            });
            ctx.memory(|m| m.focused())
        };
        let tab = Some((Key::Tab, Modifiers::NONE));
        // An area's first frame is egui's sizing pass, with its controls disabled.
        frame(None);
        frame(None);
        assert_eq!(frame(tab), Some(a), "Tab didn't go into the dialog");
        assert_eq!(frame(None), Some(a), "the dialog's control lost its focus");
        assert_eq!(frame(tab), Some(b));
        assert_eq!(frame(tab), Some(c));
        assert_eq!(frame(tab), Some(a), "Tab didn't go round to the first control");
        assert_eq!(frame(Some((Key::Tab, Modifiers::SHIFT))), Some(c), "Shift+Tab didn't go back");
        assert_eq!(frame(None), Some(c));
    }

    /// Two Tabs in one frame (key repeat while a pane floods behind the dialog and frames take 40-80 ms)
    /// are two steps: `tab_in_dialog` took the first Tab's direction and dropped every Tab, so one was lost.
    #[test]
    fn two_tabs_in_one_frame_move_two_stops() {
        use egui::{Event, Id, Key, Modifiers, RawInput, Sense};
        let ctx = egui::Context::default();
        let layer = egui::LayerId::new(egui::Order::Foreground, Id::new("dialog"));
        let ids = [Id::new("a"), Id::new("b"), Id::new("c")];
        let frame = |tabs: usize| {
            let events = (0..tabs).map(|_| Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: true, modifiers: Modifiers::NONE }).collect();
            let mut raw = RawInput { events, ..Default::default() };
            super::tab_in_dialog(&ctx, layer, &mut raw);
            let _ = ctx.run(raw, |ctx| {
                egui::Area::new(Id::new("dialog")).order(egui::Order::Foreground).fixed_pos(egui::pos2(200.0, 100.0)).show(ctx, |ui| {
                    for id in ids {
                        let r = ui.allocate_space(egui::vec2(40.0, 20.0)).1;
                        ui.interact(r, id, Sense::click());
                    }
                });
            });
            ctx.memory(|m| m.focused())
        };
        frame(0);
        frame(0);
        assert_eq!(frame(1), Some(ids[0]));
        assert_eq!(frame(2), Some(ids[2]), "the second Tab of the frame was lost");
    }

    /// Keys typed while a right-click menu is open are never the program's behind it.
    #[test]
    fn an_open_menu_takes_the_keys() {
        use egui::{pos2, Event, Id, Key, Modifiers, PointerButton, RawInput, Sense};
        let ctx = egui::Context::default();
        let here = |events: Vec<Event>, there: bool| {
            let mut took = false;
            let _ = ctx.run(RawInput { events, ..Default::default() }, |ctx| {
                took = super::menu_takes_keys(ctx, &ctx.input(|i| i.events.clone()));
                egui::CentralPanel::default().show(ctx, |ui| {
                    if there {
                        ui.interact(egui::Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(200.0, 200.0)), Id::new("pane"), Sense::click()).context_menu(|ui| drop(ui.button("Copy")));
                    }
                });
            });
            took
        };
        let key = |key| vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }];
        let press = |pressed| Event::PointerButton { pos: pos2(50.0, 50.0), button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        let open = || {
            here(vec![Event::PointerMoved(pos2(50.0, 50.0))], true);
            here(vec![press(true)], true);
            here(vec![press(false)], true);
            here(vec![], true);
        };
        here(vec![], true);
        assert!(!here(key(Key::Enter), true), "no menu: the program's");
        open();
        assert!(here(key(Key::ArrowDown), true) && here(key(Key::Enter), true) && here(key(Key::Escape), true));
        assert!(!here(key(Key::Escape), true), "it closed");
        open();
        assert!(here(vec![Event::Text("y".into())], true));
        assert!(!here(vec![Event::Text("y".into())], true));
        // One whose pane went away isn't in the way for ever.
        open();
        here(vec![], false);
        here(vec![], false);
        assert!(!here(key(Key::Enter), false));
    }

    #[test]
    fn a_window_that_comes_back_in_a_folder_shows_the_tab_that_was_in_front() {
        use super::in_front;
        assert_eq!(in_front(&[true, false, true], 2), Some(2), "not the first one there");
        assert_eq!(in_front(&[false, true, true], 0), Some(1));
        assert_eq!(in_front(&[false, false], 1), None);
        assert_eq!(in_front(&[], 0), None);
    }

    #[test]
    fn ctrl_shift_j_reaches_every_waiting_pane_in_turn() {
        use super::next_in_turn;
        let order = [11, 22, 33];
        // From a pane that doesn't wait: the most urgent first.
        assert_eq!(next_in_turn(&order, Some(99)), Some(11));
        assert_eq!(next_in_turn(&order, None), Some(11));
        // Then each in turn, and round again.
        assert_eq!(next_in_turn(&order, Some(11)), Some(22));
        assert_eq!(next_in_turn(&order, Some(22)), Some(33), "the third waiting pane was never reached");
        assert_eq!(next_in_turn(&order, Some(33)), Some(11));
        // Only the pane you are in: nowhere to go.
        assert_eq!(next_in_turn(&[11], Some(11)), None);
        assert_eq!(next_in_turn(&[], Some(11)), None);
    }
}
