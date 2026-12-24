//! User settings, saved as JSON in `~/.config/s-term/config.json`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// How much glass the chrome has: s-style's `glass::Level`, stored by its ids ("off", "touch", "middle", "rich"),
/// which S-browser reads from this file too. The frame, the stage's head, the island and what floats take it; the
/// panes, where you read and type, stay solid at every strength.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Glass {
    Off,
    Touch,
    #[default]
    Middle,
    Rich,
}

impl Glass {
    pub const ALL: [Glass; 4] = [Glass::Off, Glass::Touch, Glass::Middle, Glass::Rich];

    pub fn level(self) -> s_style::glass::Level {
        use s_style::glass::Level;
        match self {
            Glass::Off => Level::Off,
            Glass::Touch => Level::Touch,
            Glass::Middle => Level::Middle,
            Glass::Rich => Level::Rich,
        }
    }
}

/// Which of the two themes kept in the settings is worn: the dark one, the light one, or whichever the desktop asks for.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    Desktop,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum PaneHeaders {
    Always,
    Splits,
    Never,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum HeatMetric {
    Output,
    Total,
}

/// What becomes of what runs in a window that closes: it can go on without one (`hold.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum WindowClose {
    Ask,
    Keep,
    End,
}

/// What goes before the `❯` in the shell prompt (see `scripts/s-term-prompt.sh`).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum PromptPrefix {
    /// Just the arrow.
    None,
    /// `~/s-term ❯`
    Folder,
    /// `user@host:~/s-term ❯`
    HostFolder,
}

/// Which API the "Ask S-term" assistant talks to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "kebab-case")]
pub enum AiProvider {
    #[default]
    Anthropic,
    #[serde(rename = "openai")]
    OpenAi,
    Gemini,
}

impl AiProvider {
    pub const ALL: [AiProvider; 3] = [AiProvider::Anthropic, AiProvider::OpenAi, AiProvider::Gemini];

    pub fn name(self) -> &'static str {
        match self {
            AiProvider::Anthropic => "Anthropic",
            AiProvider::OpenAi => "OpenAI",
            AiProvider::Gemini => "Gemini",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum CursorStyle {
    /// Whatever the running program asks for; a thin bar when it asks for nothing.
    App,
    Block,
    Beam,
    Underline,
}

/// Which sound plays with desktop notifications.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "kebab-case")]
pub enum NotificationTone {
    /// Warm low-register double-bubble (C4 → G4).
    #[default]
    Bubble,
    /// Punchy Steam chat-style two-tap with subtle octave shimmer.
    Steam,
    /// Rounded low-mid double-blip.
    Blip,
    /// Snappy 3-note rising micro-triad.
    Triad,
    /// Confident 3-note success flourish with warm sub pad.
    Flourish,
    /// Warm lo-fi Rhodes electric piano interval.
    Rhodes,
}

impl NotificationTone {
    pub const ALL: [NotificationTone; 6] = [
        NotificationTone::Bubble,
        NotificationTone::Steam,
        NotificationTone::Blip,
        NotificationTone::Triad,
        NotificationTone::Flourish,
        NotificationTone::Rhodes,
    ];

    pub fn name(self) -> &'static str {
        match self {
            NotificationTone::Bubble => "Deep bubble",
            NotificationTone::Steam => "Steam",
            NotificationTone::Blip => "Blip",
            NotificationTone::Triad => "Micro triad",
            NotificationTone::Flourish => "Flourish",
            NotificationTone::Rhodes => "Rhodes",
        }
    }
}

/// How narrow and how wide the roster can be.
pub const ROSTER_W: (f32, f32) = (220.0, 480.0);

/// Where a launcher runs its commands.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RunIn {
    #[default]
    Tab,
    /// A new pane to the right of the focused one.
    Split,
    /// The focused pane when it's idle at a prompt, otherwise a new tab.
    Here,
}

/// A saved series of commands that the Launchpad runs with one click.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Launcher {
    pub id: u64,
    pub name: String,
    /// The folder the commands run in (`~` allowed). Empty = the focused pane's folder.
    pub dir: String,
    /// Run in order, each only if the one before it succeeded.
    pub commands: Vec<String>,
    pub run_in: RunIn,
    /// What a newer S-term saved in a launcher that this version doesn't know: kept, to write back.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    /// The dark theme (the only one there was: old files have just this).
    pub theme: String,
    pub theme_light: String,
    pub theme_mode: ThemeMode,
    /// Empty = pick the best installed coding font.
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    /// Punctuation a coding font joins (=> != ===) is drawn joined, where the font can.
    pub ligatures: bool,
    pub cursor_glide: bool,
    /// The cursor fades in and out while idle.
    pub cursor_blink: bool,
    pub animations: bool,
    pub glass: Glass,
    pub pane_headers: PaneHeaders,
    pub dim_inactive: bool,
    /// Each command in a pane gets a line above it, how it ended and how long it took, and buttons for its output.
    pub command_marks: bool,
    /// A new pane offers agents, conversations, folders and launchers until something is typed (`app/start.rs`).
    pub start_page: bool,
    /// Back at an agent after a while, its pane says what it did meanwhile (`app/away.rs`).
    pub away_notes: bool,
    /// Holding Ctrl+Shift shows what each key does with them (`app/hints.rs`).
    pub key_hints: bool,
    /// Not used any more (it was the last version of an installed prompt script the user didn't want): new panes get the
    /// script from S-term itself (`shell.rs`). It stays, so that a file written by an older S-term keeps it.
    pub prompt_update_skipped: u32,
    pub system_titlebar: bool,
    /// Minimize and maximize buttons next to close in the stage's head.
    pub window_buttons: bool,
    /// The plan's use and today's cost at the foot of the roster (it was the status bar's; the name stays, so old
    /// files keep the choice).
    pub status_bar: bool,
    pub copy_on_select: bool,
    pub scrollback: usize,
    /// Empty = `$SHELL`.
    pub shell: String,
    pub show_claude: bool,
    pub show_antigravity: bool,
    pub show_codex: bool,
    pub heat_metric: HeatMetric,
    /// Ctrl+= / Ctrl+- / Ctrl+wheel scale the whole interface instead of the terminal text.
    pub zoom_ui: bool,
    /// Interface scale when `zoom_ui` is on.
    pub ui_scale: f32,
    pub prompt: PromptPrefix,
    pub cursor_style: CursorStyle,
    /// Mouse-wheel scrollback speed multiplier.
    pub scroll_speed: f32,
    /// New tabs start in the home folder instead of the focused pane's folder.
    pub new_tab_home: bool,
    /// Extra folders shown in the Explorer, stacked under the followed folder.
    pub explorer_folders: Vec<PathBuf>,
    /// Explorer shows dotfiles.
    pub show_hidden: bool,
    /// Explorer leaves out git-ignored files instead of dimming them.
    pub hide_ignored: bool,
    /// Command that "Edit" opens files with; empty: $VISUAL, $EDITOR or the first of nano and vim there is.
    pub editor: String,
    /// When the last pane in a git worktree closes, ask whether to remove it.
    pub offer_cleanup: bool,
    /// Open the side panel when S-term starts.
    pub panel_on_start: bool,
    /// The first-run setup screen has been completed (or skipped).
    pub setup_done: bool,
    /// "Ask S-term": which provider, and the model picked for each one (empty = pick automatically).
    pub ai_provider: AiProvider,
    pub ai_model_anthropic: String,
    pub ai_model_openai: String,
    pub ai_model_gemini: String,
    /// Run the assistant's commands without asking first.
    pub ai_auto_run: bool,
    /// AI agents in S-term's panes can read and message each other with `s-term read` and `s-term send`.
    pub agent_messages: bool,
    /// The panes can be seen and used from S-viewer's phone app (`phone.rs`).
    pub phone_panes: bool,
    /// The Ask popup's size as the user last resized it (the panel, not its shadow); 0 = default.
    pub ask_size: [f32; 2],
    /// The columns of the pane beside Review, as the user last dragged the edge between them; 0 = default.
    pub review_cols: f32,
    /// The Launchpad's saved command sequences, in the order shown.
    pub launchers: Vec<Launcher>,
    /// Keep closed tabs and the last session in the History view (`~/.local/share/s-term/history.json`).
    pub keep_history: bool,
    /// How wide the roster is, as its edge was last dragged (`app/roster.rs`).
    pub roster_width: f32,
    /// What the last new task was given to ("claude", "codex", "agy" or "none" for only a terminal; empty: the first there is),
    /// and whether it began in the focused pane's folder and not on a branch of its own.
    pub task_agent: String,
    pub task_here: bool,
    /// Reopen the last session at startup. Off: a popup offers it until something is typed.
    pub restore_session: bool,
    /// Ask before closing a pane or tab where something runs (and the window, with `window_close`).
    pub confirm_close: bool,
    /// What becomes of what runs in a window that closes.
    pub window_close: WindowClose,
    /// Show desktop notifications (`notify-send`) when a bell rings, an agent is ready, or a
    /// long command finishes in a background tab or while S-term isn't focused.
    pub desktop_notifications: bool,
    /// Play a sound when a notification fires.
    pub notification_sound: bool,
    /// Which synthesized notification sound to play.
    pub notification_tone: NotificationTone,
    /// User keybinding overrides: action id (e.g. `"find"`) -> shortcut string (`"Ctrl+Shift+K"`, or `""` to unbind).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub keybindings: HashMap<String, String>,
}

impl Config {
    /// The id of the theme to wear, on a desktop that wants light windows or not.
    pub fn theme_id(&self, desktop_light: bool) -> &str {
        match self.theme_mode {
            ThemeMode::Light => &self.theme_light,
            ThemeMode::Desktop if desktop_light => &self.theme_light,
            _ => &self.theme,
        }
    }

    /// Keeps theme `id` as the light or the dark one, whichever it is. Worn when its turn comes.
    pub fn keep_theme(&mut self, id: &str) {
        if crate::theme::is_light_id(id) {
            self.theme_light = id.to_string();
        } else {
            self.theme = id.to_string();
        }
    }

    /// Keeps theme `id` and wears it at once, whatever the desktop asks for.
    pub fn wear_theme(&mut self, id: &str) {
        self.keep_theme(id);
        self.theme_mode = if crate::theme::is_light_id(id) { ThemeMode::Light } else { ThemeMode::Dark };
    }

    /// From the light theme to the dark one, or back. `light`: what is worn. (A file may name a light theme as the dark one.)
    pub fn flip_theme(&mut self, light: bool) {
        self.theme_mode = if light { ThemeMode::Dark } else { ThemeMode::Light };
        if light && crate::theme::is_light_id(&self.theme) {
            self.theme = Self::default().theme;
        }
    }

    /// Whether any AI tool's usage is tracked (Claude, Antigravity or Codex).
    pub fn any_ai_tool(&self) -> bool {
        self.show_claude || self.show_antigravity || self.show_codex
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "neon".into(),
            theme_light: "daylight".into(),
            theme_mode: ThemeMode::Dark,
            font_family: String::new(),
            font_size: 14.0,
            line_height: 1.08,
            ligatures: true,
            cursor_glide: true,
            cursor_blink: true,
            animations: true,
            glass: Glass::Middle,
            pane_headers: PaneHeaders::Splits,
            dim_inactive: true,
            command_marks: true,
            start_page: true,
            away_notes: true,
            key_hints: true,
            prompt_update_skipped: 0,
            system_titlebar: false,
            window_buttons: true,
            status_bar: true,
            copy_on_select: false,
            scrollback: 10_000,
            shell: String::new(),
            show_claude: false,
            show_antigravity: false,
            show_codex: false,
            heat_metric: HeatMetric::Output,
            zoom_ui: false,
            ui_scale: 1.0,
            prompt: PromptPrefix::HostFolder,
            cursor_style: CursorStyle::App,
            scroll_speed: 1.0,
            new_tab_home: false,
            explorer_folders: Vec::new(),
            show_hidden: true,
            hide_ignored: false,
            offer_cleanup: true,
            editor: String::new(),
            panel_on_start: false,
            setup_done: false,
            ai_provider: AiProvider::Anthropic,
            ai_model_anthropic: "claude-opus-5-5".into(),
            ai_model_openai: String::new(),
            ai_model_gemini: String::new(),
            ai_auto_run: false,
            agent_messages: false,
            phone_panes: true,
            ask_size: [0.0, 0.0],
            review_cols: 0.0,
            launchers: Vec::new(),
            keep_history: true,
            roster_width: 288.0,
            task_agent: String::new(),
            task_here: false,
            restore_session: false,
            confirm_close: true,
            window_close: WindowClose::Ask,
            desktop_notifications: true,
            notification_sound: true,
            notification_tone: NotificationTone::Bubble,
            keybindings: HashMap::new(),
        }
    }
}

impl Config {
    pub fn ai_model(&self, p: AiProvider) -> &str {
        match p {
            AiProvider::Anthropic => &self.ai_model_anthropic,
            AiProvider::OpenAi => &self.ai_model_openai,
            AiProvider::Gemini => &self.ai_model_gemini,
        }
    }

    pub fn ai_model_mut(&mut self, p: AiProvider) -> &mut String {
        match p {
            AiProvider::Anthropic => &mut self.ai_model_anthropic,
            AiProvider::OpenAi => &mut self.ai_model_openai,
            AiProvider::Gemini => &mut self.ai_model_gemini,
        }
    }

    pub fn path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("s-term/config.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        read_json(path).map(Self::from_json).unwrap_or_default()
    }

    /// The settings in a config file's JSON, each on its own: a setting of the wrong type, or with a value
    /// only a newer S-term knows, keeps its default instead of resetting every setting; a list (launchers,
    /// folders) keeps the items it can read.
    pub fn from_json(v: Value) -> Self {
        Self::from_json_parts(v).0
    }

    /// `from_json`, and the keys whose value this version couldn't read, or not all of (a list with an item
    /// it can't read): a newer S-term's, which this window must neither take as a change nor write over.
    pub fn from_json_parts(v: Value) -> (Self, BTreeSet<String>) {
        let mut odd = BTreeSet::new();
        let Value::Object(file) = &v else { return (Self::default(), odd) };
        let Ok(Value::Object(mut obj)) = serde_json::to_value(Self::default()) else { return (Self::default(), odd) };
        let fits = |obj: &Map<String, Value>, k: &str, val: &Value| {
            let mut t = obj.clone();
            t.insert(k.to_string(), val.clone());
            serde_json::from_value::<Config>(Value::Object(t)).is_ok()
        };
        for (k, val) in file {
            if fits(&obj, k, val) {
                obj.insert(k.clone(), val.clone());
                continue;
            }
            odd.insert(k.clone());
            if let Value::Array(items) = val {
                let kept: Vec<Value> = items.iter().filter(|i| fits(&obj, k, &Value::Array(vec![(*i).clone()]))).cloned().collect();
                if fits(&obj, k, &Value::Array(kept.clone())) {
                    obj.insert(k.clone(), Value::Array(kept));
                }
            }
            if let (true, Value::Object(entries)) = (Self::MAPS.contains(&k.as_str()), val) {
                let kept: Map<String, Value> = entries.iter().filter(|(ek, ev)| fits(&obj, k, &serde_json::json!({ *ek: ev }))).map(|(ek, ev)| (ek.clone(), ev.clone())).collect();
                if fits(&obj, k, &Value::Object(kept.clone())) {
                    obj.insert(k.clone(), Value::Object(kept));
                }
            }
        }
        let mut c: Config = serde_json::from_value(Value::Object(obj)).unwrap_or_default();
        if v.get("prompt").is_none() && (v.get("prompt_dir").is_some() || v.get("prompt_user").is_some()) {
            c.prompt = Self::legacy_prompt(&v);
        }
        c.font_size = c.font_size.clamp(6.0, 48.0);
        c.line_height = c.line_height.clamp(0.8, 2.0);
        c.ui_scale = c.ui_scale.clamp(0.5, 2.5);
        c.scrollback = c.scrollback.min(1_000_000);
        c.scroll_speed = c.scroll_speed.clamp(0.25, 5.0);
        c.roster_width = c.roster_width.clamp(ROSTER_W.0, ROSTER_W.1);
        (c, odd)
    }

    /// Settings each window keeps for itself: zoom (Ctrl+= changes the font size or the UI scale), the size of
    /// the Ask popup and the roster's width. They are saved, for the next window, but another window's change
    /// doesn't zoom this one, or move its panes.
    const PER_WINDOW: [&'static str; 4] = ["font_size", "ui_scale", "ask_size", "roster_width"];

    /// Settings that are tables: an entry this version can't read (a newer S-term's) costs only itself, as an
    /// item of a list does, and is kept in the file.
    const MAPS: [&'static str; 1] = ["keybindings"];

    /// Whether `k`'s value in the file is a list or table this version reads in part (see `from_json_parts`).
    fn in_part(k: &str, file: &Value) -> bool {
        match file.get(k) {
            Some(Value::Array(_)) => true,
            Some(Value::Object(_)) => Self::MAPS.contains(&k),
            _ => false,
        }
    }

    /// The entries of the table `k` in the file that this version can't read.
    fn unreadable_entries(k: &str, theirs: Option<&Value>) -> Map<String, Value> {
        let Some(Value::Object(theirs)) = theirs.filter(|_| Self::MAPS.contains(&k)) else { return Map::new() };
        let readable = |ek: &String, ev: &Value| Config::from_json(serde_json::json!({ k: { ek.clone(): ev.clone() } })) != Config::default();
        theirs.iter().filter(|(ek, ev)| !readable(ek, ev)).map(|(ek, ev)| (ek.clone(), ev.clone())).collect()
    }

    /// Older configs had two switches, `prompt_dir` and `prompt_user`.
    fn legacy_prompt(v: &serde_json::Value) -> PromptPrefix {
        let on = |k: &str| v.get(k).and_then(|b| b.as_bool()).unwrap_or(false);
        match (on("prompt_dir"), on("prompt_user")) {
            (_, true) => PromptPrefix::HostFolder,
            (true, false) => PromptPrefix::Folder,
            (false, false) => PromptPrefix::None,
        }
    }

    /// The shell prompt snippet shows the folder / `user@host` while these files exist, so the
    /// setting reaches every open pane at its next prompt.
    pub fn write_prompt_flags(&self) {
        let dir = self.prompt != PromptPrefix::None;
        let user = self.prompt == PromptPrefix::HostFolder;
        for (name, on) in [("prompt-dir", dir), ("prompt-user", user)] {
            let p = Self::path().with_file_name(name);
            if on {
                if let Some(dir) = p.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(p, b"");
            } else {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

/// One window's link to config.json, which every window (each its own process) reads and writes: it takes
/// what the others saved and writes only what this window changed, both over the file as it is now.
pub struct ConfigFile {
    path: PathBuf,
    /// The settings in the file when this window last read or wrote it, and the keys whose value there it
    /// couldn't read (a newer S-term's).
    disk: Config,
    odd: BTreeSet<String>,
    /// The file then (`stamp`).
    seen: Stamp,
    /// This window's settings as last saved (or taken from the file): a save writes what changed since,
    /// so a setting whose save failed goes out with the next one.
    saved: Config,
    failed: bool,
}

/// A settings file as last seen: its time and inode. Every save puts a new file (a new inode) in place,
/// so a save is seen even when the clock gives it the time of the one before (file systems with 1-2 s
/// times, or two saves in one tick).
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.ino()))
}

/// Where `path` really is: a settings file kept elsewhere (a dotfiles repo) and linked here is written and
/// set aside there, so the link stays.
fn resolve(path: &Path) -> PathBuf {
    let mut p = path.to_path_buf();
    for _ in 0..16 {
        let Ok(to) = std::fs::read_link(&p) else { break };
        p = p.parent().map_or_else(|| to.clone(), |d| d.join(&to));
    }
    p
}

fn to_map(c: &Config) -> Map<String, Value> {
    match serde_json::to_value(c) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

impl ConfigFile {
    /// The settings at start, and the link that follows them. The file's time is taken before it is read,
    /// so a save by another window in between is read again at the first `follow`.
    pub fn open(path: PathBuf) -> (Config, Self) {
        let seen = stamp(&path);
        let (config, odd) = match read_settings(&path) {
            Ok(Some(v)) => Config::from_json_parts(v),
            Ok(None) | Err(()) => (Config::default(), BTreeSet::new()),
        };
        let file = Self { path, disk: config.clone(), odd, seen, saved: config.clone(), failed: false };
        (config, file)
    }

    /// Takes the settings other windows saved since this window last looked: not the ones this window
    /// changed and hasn't saved yet, not the per-window ones, and not values it can't read. A file that is
    /// damaged or isn't settings gets this window's settings back. Retries a save that failed.
    pub fn follow(&mut self, config: &mut Config) {
        let seen = stamp(&self.path);
        if seen.is_some() && seen == self.seen {
            if self.failed {
                self.save(config);
            }
            return;
        }
        match read_settings(&self.path) {
            Ok(Some(v)) => {
                self.seen = seen;
                self.take(config, v);
                if self.failed {
                    self.save(config);
                }
            }
            Ok(None) => {
                // Nothing to read there (set aside, or removed): this window's settings go back in its place.
                let _lock = self.lock();
                self.disk = Config::default();
                self.save_all(config);
            }
            // There, but not readable (its permissions, the disk): left alone until it is.
            Err(()) => {}
        }
    }

    /// Writes what this window changed since its last save over the file as it is now, after taking what
    /// other windows saved meanwhile. False if it couldn't be written (it is tried again at `follow`).
    pub fn save(&mut self, config: &mut Config) -> bool {
        // Read, merge and write while no other window does (two saving at once undid each other's change).
        let _lock = self.lock();
        let v = match read_settings(&self.path) {
            Ok(Some(v)) => v,
            Ok(None) => return self.save_all(config),
            // A file that is there but can't be read is never written over: it may hold every setting.
            Err(()) => {
                self.failed = true;
                return false;
            }
        };
        let Value::Object(mut file) = v.clone() else { return self.save_all(config) };
        self.take(config, v);
        let (mine, saved) = (to_map(config), to_map(&self.saved));
        let mut changed = false;
        // A setting this window took out (the last custom shortcut reset: an empty table isn't written at all).
        for k in saved.keys().filter(|k| !mine.contains_key(*k)) {
            let keep = if self.odd.contains(k) { Config::unreadable_entries(k, file.get(k)) } else { Map::new() };
            changed |= if keep.is_empty() { file.remove(k).is_some() } else { file.insert(k.clone(), Value::Object(keep.clone())) != Some(Value::Object(keep)) };
        }
        for (k, v) in &mine {
            if saved.get(k) == Some(v) || file.get(k) == Some(v) {
                continue;
            }
            let mut v = v.clone();
            // A list holding items this version can't read keeps them, after this window's.
            if let (true, Some(Value::Array(theirs)), Value::Array(ours)) = (self.odd.contains(k), file.get(k), &mut v) {
                let readable = |i: &Value| Config::from_json(serde_json::json!({ k.clone(): [i.clone()] })) != Config::default();
                ours.extend(theirs.iter().filter(|i| !readable(i)).cloned());
            }
            // So does a table, where this window hasn't set the same entry.
            if let (true, Value::Object(ours)) = (self.odd.contains(k), &mut v) {
                for (ek, ev) in Config::unreadable_entries(k, file.get(k)) {
                    ours.entry(ek).or_insert(ev);
                }
            }
            file.insert(k.clone(), v);
            changed = true;
        }
        if !changed {
            self.saved = config.clone();
            self.failed = false;
            return true;
        }
        self.write(config, file)
    }

    /// The lock the windows take around a read, merge and write of the file.
    fn lock(&self) -> crate::history::FileLock {
        crate::history::FileLock::at(&self.path.with_extension("lock"))
    }

    /// Writes all of this window's settings, where there is no file to write over.
    fn save_all(&mut self, config: &Config) -> bool {
        self.odd.clear();
        self.write(config, to_map(config))
    }

    fn write(&mut self, config: &Config, file: Map<String, Value>) -> bool {
        match write_atomic(&self.path, &file) {
            Some(written) => {
                (self.disk, self.odd) = Config::from_json_parts(Value::Object(file));
                (self.seen, self.saved, self.failed) = (written, config.clone(), false);
                true
            }
            None => {
                self.failed = true;
                false
            }
        }
    }

    /// The settings that changed in the file `v` since `self.disk`, into `config` (see `follow`).
    fn take(&mut self, config: &mut Config, v: Value) {
        let in_part: BTreeSet<String> = v.as_object().map(|m| m.keys().filter(|k| Config::in_part(k, &v)).cloned().collect()).unwrap_or_default();
        let (now, odd) = Config::from_json_parts(v);
        let (was, now_map, mut mine, mut saved) = (to_map(&self.disk), to_map(&now), to_map(config), to_map(&self.saved));
        let mut any = false;
        for k in was.keys().chain(now_map.keys()) {
            let unsaved = mine.get(k) != saved.get(k);
            // A value this version can't read is left alone; a list or table with items it can't read follows
            // the others.
            let unreadable = odd.contains(k) && !in_part.contains(k);
            if was.get(k) == now_map.get(k) || Config::PER_WINDOW.contains(&k.as_str()) || unreadable || unsaved {
                continue;
            }
            for m in [&mut mine, &mut saved] {
                match now_map.get(k) {
                    Some(v) => m.insert(k.clone(), v.clone()),
                    None => m.remove(k),
                };
            }
            any = true;
        }
        if any {
            if let (Ok(c), Ok(s)) = (serde_json::from_value(Value::Object(mine)), serde_json::from_value(Value::Object(saved))) {
                (*config, self.saved) = (c, s);
            }
        }
        (self.disk, self.odd) = (now, odd);
    }
}

/// The file's settings object: None when there are none to read (no file, or one set aside: damaged, or JSON
/// that isn't settings); Err when the file is there but can't be read (its permissions, the disk).
fn read_settings(path: &Path) -> Result<Option<Value>, ()> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    match serde_json::from_slice(&bytes) {
        Ok(v @ Value::Object(_)) => Ok(Some(v)),
        Ok(_) => {
            set_aside(path, "it holds no settings");
            Ok(None)
        }
        Err(e) => {
            set_aside(path, &e.to_string());
            Ok(None)
        }
    }
}

/// Writes `file` in place of `path` through a temp file of this process; the file's time, or None if it
/// couldn't be written.
fn write_atomic(path: &Path, file: &Map<String, Value>) -> Option<Stamp> {
    let json = serde_json::to_vec_pretty(file).ok()?;
    let path = &resolve(path);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Each window its own temp file: two saving at once must not write into the same one.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    // The time of the file written, taken before the rename (which keeps it): after it, another window's
    // save could already be in its place.
    let mut written = None;
    if let Err(e) = std::fs::write(&tmp, json).and_then(|_| {
        written = stamp(&tmp);
        std::fs::rename(&tmp, path)
    }) {
        eprintln!("s-term: settings: {}: {e}", path.display());
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    Some(written)
}

fn set_aside(path: &Path, why: &str) {
    let path = &resolve(path);
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // The pid too: two windows setting the same damaged file aside in one second mustn't put the second
    // (by then a good file another window wrote) over the first.
    let aside = path.with_file_name(format!("{name}.bad-{secs}-{}", std::process::id()));
    eprintln!("s-term: {}: {why}; moved to {}", path.display(), aside.display());
    let _ = std::fs::rename(path, &aside);
}

/// A JSON file's contents, or None if there is none. A file that isn't JSON (cut short, edited by hand)
/// is moved aside as `<name>.bad-<time>` rather than written over, and said so on stderr.
pub fn read_json(path: &Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            set_aside(path, &e.to_string());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The glass is stored by s-style's own ids, so S-browser and the other apps that read this file agree; a value
    /// this version doesn't know (a newer S-term's) reads as the default and is not written over.
    #[test]
    fn glass_is_stored_by_s_styles_ids() {
        for g in [Glass::Off, Glass::Touch, Glass::Middle, Glass::Rich] {
            assert_eq!(serde_json::to_value(g).unwrap(), serde_json::json!(g.level().id()));
            assert_eq!(s_style::glass::Level::from_id(g.level().id()), Some(g.level()));
        }
        assert_eq!(Config::default().glass, Glass::Middle);
        assert_eq!(Config::from_json(serde_json::json!({ "glass": "touch" })).glass, Glass::Touch);
        let (c, odd) = Config::from_json_parts(serde_json::json!({ "glass": "prism", "theme": "nord" }));
        assert_eq!((c.glass, c.theme.as_str()), (Glass::Middle, "nord"));
        assert!(odd.contains("glass"));
    }

    #[test]
    fn partial_config_fills_defaults() {
        let c: Config = serde_json::from_str(r#"{"theme":"ember","font_size":16}"#).unwrap();
        assert_eq!(c.theme, "ember");
        assert_eq!(c.font_size, 16.0);
        assert!(c.cursor_glide);
        assert_eq!(c.pane_headers, PaneHeaders::Splits);
        assert_eq!(c.prompt, PromptPrefix::HostFolder);
        assert!(c.window_buttons);
        assert!(!c.agent_messages);
        assert!(!c.show_claude && !c.show_codex && !c.show_antigravity);
        assert!(c.explorer_folders.is_empty());
    }

    /// An old file has one theme, and goes on wearing it; a light one is kept beside it, and each side's comes back.
    #[test]
    fn the_light_theme_is_kept_beside_the_dark_one() {
        let mut c = Config::from_json(serde_json::json!({ "theme": "ember" }));
        assert_eq!((c.theme_mode, c.theme_id(true), c.theme_id(false)), (ThemeMode::Dark, "ember", "ember"));
        c.flip_theme(false);
        assert_eq!((c.theme_id(false), c.theme.as_str()), ("daylight", "ember"));
        c.flip_theme(true);
        assert_eq!(c.theme_id(true), "ember");
        c.wear_theme("paper");
        assert_eq!((c.theme_mode, c.theme_id(false), c.theme.as_str()), (ThemeMode::Light, "paper", "ember"));
        // Following the desktop, a theme picked is kept for its side.
        c.theme_mode = ThemeMode::Desktop;
        c.keep_theme("aurora");
        assert_eq!((c.theme_id(true), c.theme_id(false)), ("paper", "aurora"));
        assert_eq!(Config::from_json(serde_json::to_value(&c).unwrap()), c);
        // A file that names a light theme as the only one still has a dark side to go to.
        let mut c = Config::from_json(serde_json::json!({ "theme": "daylight", "theme_mode": "sepia" }));
        assert_eq!(c.theme_id(false), "daylight");
        c.flip_theme(true);
        assert_eq!(c.theme_id(false), "neon");
    }

    #[test]
    fn legacy_prompt_switches_map_to_prefix() {
        let v = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        assert_eq!(Config::legacy_prompt(&v(r#"{}"#)), PromptPrefix::None);
        assert_eq!(Config::legacy_prompt(&v(r#"{"prompt_dir":true}"#)), PromptPrefix::Folder);
        assert_eq!(Config::legacy_prompt(&v(r#"{"prompt_user":true}"#)), PromptPrefix::HostFolder);
        assert_eq!(Config::legacy_prompt(&v(r#"{"prompt_dir":true,"prompt_user":true}"#)), PromptPrefix::HostFolder);
    }

    #[test]
    fn explorer_folders_round_trip() {
        let c = Config { explorer_folders: vec![PathBuf::from("/tmp/a"), PathBuf::from("/srv/b")], ..Config::default() };
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.explorer_folders, c.explorer_folders);
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("s-term-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("config.json")
    }

    #[test]
    fn one_bad_setting_costs_only_itself() {
        let v = serde_json::json!({
            "theme": "ember", "setup_done": true,
            "pane_headers": "hover",          // a value a newer S-term has
            "scrollback": "lots",             // the wrong type
            "launchers": [{"name": "a", "run_in": "window"}, {"name": "b", "commands": ["make"]}],
        });
        let c = Config::from_json(v);
        assert_eq!((c.theme.as_str(), c.setup_done), ("ember", true));
        assert_eq!((c.pane_headers, c.scrollback), (Config::default().pane_headers, Config::default().scrollback));
        assert_eq!(c.launchers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn saving_keeps_what_other_windows_and_newer_versions_wrote() {
        let p = temp("merge");
        std::fs::write(&p, r#"{"setup_done": true}"#).unwrap();
        // Window A started with no launchers. Window B then added one, and a newer S-term wrote a setting
        // this one doesn't know.
        let (mut a, mut b) = (Window::open(&p), Window::open(&p));
        b.config.launchers.push(Launcher { id: 1, name: "web".into(), ..Default::default() });
        b.apply(&p);
        let mut file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        file["pane_headers"] = "hover".into();
        file["future_setting"] = 3.into();
        std::fs::write(&p, serde_json::to_vec(&file).unwrap()).unwrap();
        // A changes its font size: only that is written.
        a.config.font_size = 17.0;
        a.apply(&p);
        assert_eq!(a.file.seen, stamp(&p));
        let file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(file["font_size"], 17.0);
        assert_eq!(file["launchers"][0]["name"], "web");
        assert_eq!((file["pane_headers"].as_str(), file["future_setting"].as_i64()), (Some("hover"), Some(3)));
        // What's on disk now, as this version reads it, and A took B's launcher from it.
        assert_eq!((a.file.disk.font_size, a.file.disk.launchers.len()), (17.0, 1));
        assert_eq!(a.config.launchers.len(), 1);
        // Another window's zoom (and Ask size) stays its own; its theme reaches this window.
        let before = a.config.clone();
        b.follow(&p);
        (b.config.font_size, b.config.ask_size, b.config.theme) = (20.0, [900.0, 700.0], "ember".into());
        b.apply(&p);
        a.follow(&p);
        assert_eq!((a.config.font_size, a.config.ask_size, a.config.theme.as_str()), (before.font_size, before.ask_size, "ember"));
        // Saving what's already there writes nothing.
        let t = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        assert!(a.file.save(&mut a.config));
        assert_eq!(std::fs::metadata(&p).and_then(|m| m.modified()).ok(), t);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_damaged_file_is_set_aside() {
        let p = temp("damaged");
        std::fs::write(&p, b"{\"theme\": \"ember\", \"font_si").unwrap();
        let mut w = Window::open(&p);
        assert_eq!(w.config.theme, Config::default().theme);
        assert!(!p.exists());
        let aside: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("config.json.bad-")).collect();
        assert_eq!(aside.len(), 1);
        // The first save then writes every setting.
        w.config.theme = "ember".into();
        w.apply(&p);
        assert_eq!(Config::load_from(&p).theme, "ember");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    /// One window's settings as app.rs keeps them: `config` (what the UI edits), `applied` and `disk`
    /// (`STerm::config_disk`), changed by the same calls `follow_config_file` and `apply_config` make.
    struct Window {
        config: Config,
        applied: Config,
        file: ConfigFile,
    }

    impl Window {
        fn open(p: &Path) -> Self {
            let (c, file) = ConfigFile::open(p.to_path_buf());
            Window { config: c.clone(), applied: c, file }
        }

        /// `follow_config_file` (app.rs), which runs about once a second.
        fn follow(&mut self, _p: &Path) {
            self.file.follow(&mut self.config);
        }

        /// `apply_config`'s save, which runs in the next frame whenever `config` differs from `applied`.
        fn apply(&mut self, _p: &Path) {
            if self.config != self.applied {
                self.file.save(&mut self.config);
                self.applied = self.config.clone();
            }
        }
    }

    #[test]
    fn an_older_window_never_writes_back_what_it_cant_read() {
        let p = temp("newer-value");
        std::fs::write(&p, r#"{"setup_done": true, "pane_headers": "never", "launchers": [{"id": 1, "name": "web", "commands": ["npm run dev"]}]}"#).unwrap();
        let mut a = Window::open(&p);
        // A window of a newer S-term picks a header style this one doesn't know, renames "web" and adds a
        // launcher that runs somewhere this one doesn't know.
        let mut file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        file["pane_headers"] = "hover".into();
        file["launchers"] = serde_json::json!([{"id": 2, "name": "db", "run_in": "window"}, {"id": 1, "name": "web dev", "commands": ["npm run dev"]}]);
        std::fs::write(&p, serde_json::to_vec(&file).unwrap()).unwrap();
        a.follow(&p);
        a.apply(&p);
        let file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(file["pane_headers"], "hover", "the older window wrote its default over the newer window's choice");
        let names: Vec<_> = file["launchers"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap_or("").to_string()).collect();
        assert_eq!(names, ["db", "web dev"], "the older window dropped the launcher it can't read");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_save_never_hides_what_another_window_saved_just_before() {
        let p = temp("race");
        std::fs::write(&p, r#"{"setup_done": true}"#).unwrap();
        let (mut a, mut b) = (Window::open(&p), Window::open(&p));
        // B adds a launcher. Less than a second later, before A's next look at the file, A changes its theme.
        b.config.launchers.push(Launcher { id: 1, name: "web".into(), ..Default::default() });
        b.apply(&p);
        a.config.theme = "ember".into();
        a.apply(&p);
        // A's next look finds the file's time to be the one it wrote itself (`config_seen`), so it reads nothing:
        // whatever B saved has to be in A's settings by now.
        assert_eq!(a.config.launchers.len(), 1, "A never shows B's launcher");
        // And A's next change to its launchers must not delete B's.
        a.config.launchers.push(Launcher { id: 2, name: "db".into(), ..Default::default() });
        a.apply(&p);
        let mut names: Vec<_> = Config::load_from(&p).launchers.into_iter().map(|l| l.name).collect();
        names.sort();
        assert_eq!(names, ["db", "web"]);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_setting_whose_save_failed_goes_out_with_the_next_save() {
        let p = temp("failed");
        std::fs::write(&p, r#"{"setup_done": true}"#).unwrap();
        let mut a = Window::open(&p);
        // The temp file can't be written for a moment (a full disk, here a folder in its place).
        let tmp = p.with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        a.config.theme = "ember".into();
        a.apply(&p);
        std::fs::remove_dir(&tmp).unwrap();
        // The disk has room again, and the next change is saved.
        a.config.scrollback = 50_000;
        a.apply(&p);
        let c = Config::load_from(&p);
        assert_eq!(c.scrollback, 50_000);
        assert_eq!(c.theme, "ember", "the theme picked while the save failed is gone at the next start");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn json_that_isnt_a_settings_object_resets_nothing() {
        let p = temp("not-an-object");
        std::fs::write(&p, r#"{"setup_done": true, "theme": "ember", "launchers": [{"id": 1, "name": "web"}]}"#).unwrap();
        let mut a = Window::open(&p);
        // Something writes JSON that isn't an object (a script's `jq` gone wrong, a hand edit).
        std::fs::write(&p, "null").unwrap();
        a.follow(&p);
        a.apply(&p);
        assert_eq!((a.config.theme.as_str(), a.config.launchers.len(), a.config.setup_done), ("ember", 1, true), "the open window took every default");
        let c = Config::load_from(&p);
        assert_eq!((c.theme.as_str(), c.launchers.len()), ("ember", 1), "and saved them");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn launchers_load_with_defaults() {
        let c: Config = serde_json::from_str(r#"{"launchers":[{"name":"web","commands":["npm install","npm run dev"]},{"id":7,"run_in":"split"}]}"#).unwrap();
        assert_eq!(c.launchers.len(), 2);
        assert_eq!(c.launchers[0].commands, ["npm install", "npm run dev"]);
        assert_eq!((c.launchers[0].run_in, c.launchers[0].dir.as_str()), (RunIn::Tab, ""));
        assert_eq!((c.launchers[1].id, c.launchers[1].run_in), (7, RunIn::Split));
        assert!(Config::default().launchers.is_empty());
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.launchers, c.launchers);
    }

    #[test]
    fn a_list_with_an_item_this_version_cant_read_still_follows_the_others() {
        // A newer S-term saved a launcher this one can't read ("db" runs somewhere it doesn't know). Two
        // windows of this version are open: B adds "api". A must show it, and A's next launcher edit must
        // not delete it.
        let p = temp("odd-list");
        std::fs::write(&p, r#"{"setup_done": true, "launchers": [{"id": 1, "name": "web"}, {"id": 2, "name": "db", "run_in": "window"}]}"#).unwrap();
        let (mut a, mut b) = (Window::open(&p), Window::open(&p));
        b.config.launchers.push(Launcher { id: 3, name: "api".into(), ..Default::default() });
        b.apply(&p);
        a.follow(&p);
        let shown: Vec<_> = a.config.launchers.iter().map(|l| l.name.clone()).collect();
        a.config.launchers[0].name = "web dev".into();
        a.apply(&p);
        let file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        let mut names: Vec<_> = file["launchers"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap_or("").to_string()).collect();
        names.sort();
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        assert_eq!(names, ["api", "db", "web dev"], "A's edit deleted B's launcher");
        assert!(shown.contains(&"api".to_string()), "A never showed B's launcher: {shown:?}");
    }

    #[test]
    fn a_launcher_field_only_a_newer_version_knows_survives_an_edit_here() {
        // A newer S-term gave "web" a field this one doesn't know. Adding a launcher here must not drop it.
        let p = temp("newer-field");
        std::fs::write(&p, r#"{"setup_done": true, "launchers": [{"id": 1, "name": "web", "commands": ["npm run dev"], "env": {"PORT": "3000"}}]}"#).unwrap();
        let mut a = Window::open(&p);
        a.config.launchers.push(Launcher { id: 2, name: "db".into(), ..Default::default() });
        a.apply(&p);
        let file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        let web = file["launchers"].as_array().unwrap().iter().find(|l| l["id"] == 1).cloned().unwrap_or_default();
        assert_eq!(web["env"]["PORT"], "3000", "an edit here dropped what a newer S-term saved: {file}");
    }

    #[test]
    fn a_settings_file_that_cant_be_read_is_never_written_over() {
        // config.json exists but can't be read (its mode, an I/O error): the window starts on defaults, and
        // its first change must not replace every setting and launcher in the file with them.
        use std::os::unix::fs::PermissionsExt;
        let p = temp("unreadable");
        let body = r#"{"setup_done": true, "theme": "ember", "launchers": [{"id": 1, "name": "web"}]}"#;
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&p).is_ok() {
            let _ = std::fs::remove_dir_all(p.parent().unwrap());
            return; // running as root: nothing to show
        }
        let mut a = Window::open(&p);
        a.config.scrollback = 50_000;
        a.apply(&p);
        let dir = p.parent().unwrap();
        // Kept in place, or set aside whole: either way, somewhere.
        let kept = std::fs::read_dir(dir).unwrap().flatten().any(|e| {
            let _ = std::fs::set_permissions(e.path(), std::fs::Permissions::from_mode(0o600));
            std::fs::read_to_string(e.path()).is_ok_and(|s| s == body)
        });
        let _ = std::fs::remove_dir_all(dir);
        assert!(kept, "the settings that couldn't be read were written over");
    }

    #[test]
    fn resetting_the_last_custom_shortcut_is_saved() {
        // Settings, Shortcuts, Reset on the only custom shortcut: the map is empty, and an empty map isn't
        // written at all (`skip_serializing_if`), so the save has to take the key out of the file.
        let p = temp("unbind");
        std::fs::write(&p, r#"{"setup_done": true, "keybindings": {"find": "Ctrl+Shift+K"}}"#).unwrap();
        let mut a = Window::open(&p);
        assert_eq!(a.config.keybindings.len(), 1);
        a.config.keybindings.remove("find");
        a.apply(&p);
        let back = Config::load_from(&p).keybindings;
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        assert!(back.is_empty(), "the reset shortcut is back at the next start: {back:?}");
    }

    #[test]
    fn a_failed_save_goes_out_on_its_own_once_the_disk_has_room() {
        // The theme picked while the disk was full, and nothing changed after: the once-a-second look at the
        // file has to save it (no other save may ever come before the window closes).
        let p = temp("retry");
        std::fs::write(&p, r#"{"setup_done": true}"#).unwrap();
        let mut a = Window::open(&p);
        let tmp = p.with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        a.config.theme = "ember".into();
        a.apply(&p);
        std::fs::remove_dir(&tmp).unwrap();
        a.follow(&p);
        let theme = Config::load_from(&p).theme;
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        assert_eq!(theme, "ember");
    }

    #[test]
    fn an_edit_here_keeps_a_launcher_only_a_newer_version_can_read() {
        let p = temp("odd-item");
        std::fs::write(&p, r#"{"setup_done": true, "launchers": [{"id": 1, "name": "web"}, {"id": 2, "name": "db", "run_in": "window"}]}"#).unwrap();
        let mut a = Window::open(&p);
        a.config.launchers[0].name = "web dev".into();
        a.apply(&p);
        let file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        let names: Vec<_> = file["launchers"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap_or("").to_string()).collect();
        assert_eq!(names, ["web dev", "db"]);
    }

    #[test]
    fn json_that_isnt_a_settings_object_is_set_aside_whole() {
        // A hand edit that wrapped the settings in a list: not settings, but not worthless either.
        let p = temp("array");
        let body = r#"[{"setup_done": true, "theme": "ember"}]"#;
        std::fs::write(&p, body).unwrap();
        let mut a = Window::open(&p);
        a.config.scrollback = 50_000;
        a.apply(&p);
        let aside: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("config.json.bad-")).map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect();
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        assert_eq!(aside, [body]);
    }

    #[test]
    fn a_change_here_wins_over_the_same_setting_saved_elsewhere_a_moment_before() {
        // B picks "dawn"; before A's next look at the file, A picks "ember". A's save must not take B's theme
        // over the one its user just picked.
        let p = temp("same-key");
        std::fs::write(&p, r#"{"setup_done": true}"#).unwrap();
        let (mut a, mut b) = (Window::open(&p), Window::open(&p));
        b.config.theme = "dawn".into();
        b.apply(&p);
        a.config.theme = "ember".into();
        a.apply(&p);
        let theme = Config::load_from(&p).theme;
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        assert_eq!((a.config.theme.as_str(), theme.as_str()), ("ember", "ember"));
    }

    #[test]
    fn two_windows_saving_at_once_keep_every_change() {
        // Two windows change different settings at the same moment, again and again (threads here, each with its
        // own file handles, as two processes have). Without a lock a save read the file, the other wrote, and the
        // first wrote back what it had read: the other's change was gone.
        let p = temp("at-once");
        std::fs::write(&p, r#"{"setup_done": true}"#).unwrap();
        let run = |theme: bool| {
            let p = p.clone();
            std::thread::spawn(move || {
                let mut w = Window::open(&p);
                for n in 1..=300 {
                    if theme {
                        w.config.theme = format!("t{n}");
                    } else {
                        w.config.scrollback = n;
                    }
                    w.apply(&p);
                }
            })
        };
        let (a, b) = (run(true), run(false));
        let _ = (a.join(), b.join());
        let c = Config::load_from(&p);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        assert_eq!((c.theme.as_str(), c.scrollback), ("t300", 300));
    }

    #[test]
    fn a_settings_file_kept_elsewhere_through_a_link_stays_there() {
        // A dotfiles repo: config.json is a link into it, which a save must not replace with a copy.
        let p = temp("link");
        let dots = p.parent().unwrap().join("dots");
        std::fs::create_dir_all(&dots).unwrap();
        std::fs::write(dots.join("config.json"), r#"{"theme": "ember"}"#).unwrap();
        std::os::unix::fs::symlink("dots/config.json", &p).unwrap();
        let mut a = Window::open(&p);
        a.config.font_size = 17.0;
        a.apply(&p);
        assert!(std::fs::symlink_metadata(&p).unwrap().file_type().is_symlink(), "the link became a file");
        let kept: Value = serde_json::from_slice(&std::fs::read(dots.join("config.json")).unwrap()).unwrap();
        assert_eq!((kept["theme"].as_str(), kept["font_size"].as_f64()), (Some("ember"), Some(17.0)));
        // A damaged file behind the link is set aside where it is, and the link kept for the next save.
        std::fs::write(dots.join("config.json"), b"{\"theme\": \"emb").unwrap();
        let mut b = Window::open(&p);
        b.config.font_size = 18.0;
        b.apply(&p);
        assert!(std::fs::symlink_metadata(&p).unwrap().file_type().is_symlink(), "the link was set aside");
        let names: Vec<String> = std::fs::read_dir(&dots).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().any(|n| n.starts_with("config.json.bad-")), "{names:?}");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn one_shortcut_this_version_cant_read_costs_only_itself() {
        let p = temp("shortcuts");
        // A newer S-term wrote one shortcut in a form this one doesn't know.
        std::fs::write(&p, r#"{"keybindings": {"find": "Ctrl+Shift+K", "split": {"keys": ["Ctrl+D"], "when": "pane"}}}"#).unwrap();
        let mut a = Window::open(&p);
        assert_eq!(a.config.keybindings.get("find").map(String::as_str), Some("Ctrl+Shift+K"));
        // Changing another shortcut here keeps the one this version couldn't read.
        a.config.keybindings.insert("palette".into(), "Ctrl+P".into());
        a.apply(&p);
        let file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(file["keybindings"]["palette"], "Ctrl+P");
        assert_eq!(file["keybindings"]["find"], "Ctrl+Shift+K");
        assert_eq!(file["keybindings"]["split"]["when"], "pane", "{file}");
        // Another window's change to a readable shortcut still arrives.
        let mut b = Window::open(&p);
        b.config.keybindings.insert("find".into(), "Ctrl+F".into());
        b.apply(&p);
        a.follow(&p);
        assert_eq!(a.config.keybindings.get("find").map(String::as_str), Some("Ctrl+F"));
        // Resetting every shortcut this version knows leaves the other one.
        a.config.keybindings.clear();
        a.apply(&p);
        let file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(file["keybindings"]["split"]["when"], "pane", "{file}");
        assert!(file["keybindings"].get("find").is_none(), "{file}");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_save_in_the_same_tick_of_a_coarse_clock_is_still_seen() {
        let p = temp("coarse");
        let (mut a, mut b) = (Window::open(&p), Window::open(&p));
        b.config.theme = "ember".into();
        b.apply(&p);
        a.follow(&p);
        assert_eq!(a.config.theme, "ember");
        // B saves again, and the file system gives it the same time (1-2 s clocks, or the same tick).
        let t = std::fs::metadata(&p).unwrap().modified().unwrap();
        b.config.theme = "atelier".into();
        b.apply(&p);
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        a.follow(&p);
        assert_eq!(a.config.theme, "atelier");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
