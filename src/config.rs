//! User settings, saved as JSON in `~/.config/s-term/config.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    pub theme: String,
    /// Empty = pick the best installed coding font.
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub cursor_glide: bool,
    /// The cursor fades in and out while idle.
    pub cursor_blink: bool,
    pub animations: bool,
    pub pane_headers: PaneHeaders,
    pub dim_inactive: bool,
    pub system_titlebar: bool,
    /// Minimize and maximize buttons next to close in S-term's own title bar.
    pub window_buttons: bool,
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
    /// The Ask popup's size as the user last resized it (the panel, not its shadow); 0 = default.
    pub ask_size: [f32; 2],
    /// The Launchpad's saved command sequences, in the order shown.
    pub launchers: Vec<Launcher>,
    /// Keep closed tabs and the last session in the History view (`~/.local/share/s-term/history.json`).
    pub keep_history: bool,
    /// Reopen the last session at startup. Off: a popup offers it until something is typed.
    pub restore_session: bool,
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
    /// Whether any AI tool's usage is tracked (Claude, Antigravity or Codex).
    pub fn any_ai_tool(&self) -> bool {
        self.show_claude || self.show_antigravity || self.show_codex
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "neon".into(),
            font_family: String::new(),
            font_size: 14.0,
            line_height: 1.08,
            cursor_glide: true,
            cursor_blink: true,
            animations: true,
            pane_headers: PaneHeaders::Splits,
            dim_inactive: true,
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
            panel_on_start: false,
            setup_done: false,
            ai_provider: AiProvider::Anthropic,
            ai_model_anthropic: "claude-opus-5-5".into(),
            ai_model_openai: String::new(),
            ai_model_gemini: String::new(),
            ai_auto_run: false,
            agent_messages: false,
            ask_size: [0.0, 0.0],
            launchers: Vec::new(),
            keep_history: true,
            restore_session: false,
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
        let Value::Object(file) = &v else { return Self::default() };
        let Ok(Value::Object(mut obj)) = serde_json::to_value(Self::default()) else { return Self::default() };
        let fits = |obj: &Map<String, Value>, k: &str, val: &Value| {
            let mut t = obj.clone();
            t.insert(k.to_string(), val.clone());
            serde_json::from_value::<Config>(Value::Object(t)).is_ok()
        };
        for (k, val) in file {
            if fits(&obj, k, val) {
                obj.insert(k.clone(), val.clone());
            } else if let Value::Array(items) = val {
                let kept: Vec<Value> = items.iter().filter(|i| fits(&obj, k, &Value::Array(vec![(*i).clone()]))).cloned().collect();
                if fits(&obj, k, &Value::Array(kept.clone())) {
                    obj.insert(k.clone(), Value::Array(kept));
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
        c
    }

    /// Settings each window keeps for itself: zoom (Ctrl+= changes the font size or the UI scale) and the
    /// size of the Ask popup. They are saved, for the next window, but another window's change doesn't
    /// zoom this one.
    const PER_WINDOW: [&'static str; 3] = ["font_size", "ui_scale", "ask_size"];

    /// Takes the settings that changed on disk from `was` to `now` (another window saved them), leaving
    /// the others, and the per-window ones, as this window has them.
    pub fn take_changes(&mut self, was: &Config, now: &Config) {
        let (Ok(Value::Object(was)), Ok(Value::Object(now)), Ok(Value::Object(mut mine))) = (serde_json::to_value(was), serde_json::to_value(now), serde_json::to_value(&*self)) else { return };
        let mut any = false;
        for k in was.keys().chain(now.keys()) {
            if was.get(k) != now.get(k) && !Self::PER_WINDOW.contains(&k.as_str()) {
                any = true;
                match now.get(k) {
                    Some(v) => mine.insert(k.clone(), v.clone()),
                    None => mine.remove(k),
                };
            }
        }
        if any {
            if let Ok(c) = serde_json::from_value(Value::Object(mine)) {
                *self = c;
            }
        }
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

    /// Saves the settings that changed since `before`, over the file as it is now: what another window
    /// saved meanwhile (a launcher it added) and settings only a newer S-term knows stay as they are.
    /// Returns the settings now on disk and the file's time (None if nothing was written).
    pub fn save_changes(&self, before: &Config) -> Option<(Config, Option<SystemTime>)> {
        self.save_changes_to(&Self::path(), before)
    }

    pub fn save_changes_to(&self, path: &Path, before: &Config) -> Option<(Config, Option<SystemTime>)> {
        let (Ok(Value::Object(new)), Ok(Value::Object(old))) = (serde_json::to_value(self), serde_json::to_value(before)) else { return None };
        let (mut file, mut changed) = match read_json(path) {
            Some(Value::Object(m)) => (m, false),
            // Nothing readable there (none yet, or set aside): write all of it.
            _ => (new.clone(), true),
        };
        for k in new.keys().chain(old.keys()) {
            if new.get(k) == old.get(k) {
                continue;
            }
            match new.get(k) {
                Some(v) if file.get(k) != Some(v) => {
                    file.insert(k.clone(), v.clone());
                    changed = true;
                }
                None => changed |= file.remove(k).is_some(),
                _ => {}
            }
        }
        if !changed {
            return None;
        }
        let json = serde_json::to_vec_pretty(&file).ok()?;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Each window its own temp file: two saving at once must not write into the same one.
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        // The time of the file written, taken before the rename (which keeps it): after it, another
        // window's save could already be in its place.
        let mut written = None;
        if let Err(e) = std::fs::write(&tmp, json).and_then(|_| {
            written = std::fs::metadata(&tmp).and_then(|m| m.modified()).ok();
            std::fs::rename(&tmp, path)
        }) {
            eprintln!("s-term: settings: {}: {e}", path.display());
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
        Some((Self::from_json(Value::Object(file)), written))
    }
}

/// A JSON file's contents, or None if there is none. A file that isn't JSON (cut short, edited by hand)
/// is moved aside as `<name>.bad-<time>` rather than written over, and said so on stderr.
pub fn read_json(path: &Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let aside = path.with_file_name(format!("{name}.bad-{secs}"));
            eprintln!("s-term: {}: {e}; moved to {}", path.display(), aside.display());
            let _ = std::fs::rename(path, &aside);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // Window A started with no launchers. Window B then added one, and a newer S-term wrote a setting
        // this one doesn't know.
        let a_before = Config { setup_done: true, ..Config::default() };
        let mut b = a_before.clone();
        b.launchers.push(Launcher { id: 1, name: "web".into(), ..Default::default() });
        b.save_changes_to(&p, &a_before);
        let mut file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        file["pane_headers"] = "hover".into();
        file["future_setting"] = 3.into();
        std::fs::write(&p, serde_json::to_vec(&file).unwrap()).unwrap();
        // A changes its font size: only that is written.
        let a_after = Config { font_size: 17.0, ..a_before.clone() };
        let (on_disk, written) = a_after.save_changes_to(&p, &a_before).unwrap();
        assert_eq!(written, std::fs::metadata(&p).and_then(|m| m.modified()).ok());
        let file: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(file["font_size"], 17.0);
        assert_eq!(file["launchers"][0]["name"], "web");
        assert_eq!((file["pane_headers"].as_str(), file["future_setting"].as_i64()), (Some("hover"), Some(3)));
        // What's on disk now, as this version reads it, and A takes B's launcher from it.
        assert_eq!((on_disk.font_size, on_disk.launchers.len()), (17.0, 1));
        let mut a = a_after.clone();
        a.take_changes(&a_after, &on_disk);
        assert_eq!(a.launchers.len(), 1);
        // Another window's zoom (and Ask size) stays its own; its theme reaches this window.
        let b_now = Config { font_size: 20.0, ask_size: [900.0, 700.0], theme: "ember".into(), ..on_disk.clone() };
        let mut a2 = a.clone();
        a2.take_changes(&on_disk, &b_now);
        assert_eq!((a2.font_size, a2.ask_size, a2.theme.as_str()), (a.font_size, a.ask_size, "ember"));
        // Saving what's already there writes nothing.
        assert!(a.save_changes_to(&p, &a_after).is_none());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_damaged_file_is_set_aside() {
        let p = temp("damaged");
        std::fs::write(&p, b"{\"theme\": \"ember\", \"font_si").unwrap();
        let c = Config::load_from(&p);
        assert_eq!(c.theme, Config::default().theme);
        assert!(!p.exists());
        let aside: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("config.json.bad-")).collect();
        assert_eq!(aside.len(), 1);
        // The first save then writes every setting.
        let c2 = Config { theme: "ember".into(), ..c.clone() };
        c2.save_changes_to(&p, &c);
        assert_eq!(Config::load_from(&p).theme, "ember");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    /// One window's settings as app.rs keeps them: `config` (what the UI edits), `applied` and `disk`
    /// (`STerm::config_disk`), changed by the same calls `follow_config_file` and `apply_config` make.
    struct Window {
        config: Config,
        applied: Config,
        disk: Config,
    }

    impl Window {
        fn open(p: &Path) -> Self {
            let c = Config::load_from(p);
            Window { config: c.clone(), applied: c.clone(), disk: c }
        }

        /// `follow_config_file` once the file's time has changed (app.rs, the `Some(v)` arm).
        fn follow(&mut self, p: &Path) {
            if let Some(v) = read_json(p) {
                let disk = Config::from_json(v);
                self.config.take_changes(&self.disk, &disk);
                self.disk = disk;
            }
        }

        /// `apply_config`'s save, which runs in the next frame whenever `config` differs from `applied`.
        fn apply(&mut self, p: &Path) {
            if self.config != self.applied {
                if let Some((disk, _)) = self.config.save_changes_to(p, &self.applied) {
                    self.disk = disk;
                }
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
}
