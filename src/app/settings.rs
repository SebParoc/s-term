//! Settings page (Ctrl+,): every change applies live and is saved to the config file.

use std::path::Path;
use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, RichText, Sense, Stroke};

use super::STerm;
use s_style::form;
use crate::config::{Config, CursorStyle, Glass, HeatMetric, PaneHeaders, PromptPrefix, ThemeMode, WindowClose};
use crate::icons::{self, Icon};
use crate::sidebar::Tab as View;
use crate::theme::{c32, lerp_color, Theme};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Section {
    #[default]
    Appearance,
    Terminal,
    Explorer,
    Assistant,
    Ai,
    Keys,
    About,
}

#[derive(Default)]
pub struct SettingsUi {
    section: Section,
    fonts: Option<Vec<String>>,
    /// "Add folder" field in the Explorer section.
    new_folder: String,
    /// About → Reset settings was clicked once and asks to confirm.
    confirm_reset: bool,
    /// Action id currently waiting for a new key combo in Settings → Keybindings.
    pub(super) capturing_key: Option<&'static str>,
}

const SECTIONS: [(Section, Icon, &str); 7] = [
    (Section::Appearance, Icon::Palette, "Appearance"),
    (Section::Terminal, Icon::Terminal, "Terminal"),
    (Section::Explorer, Icon::Files, "Files"),
    (Section::Assistant, Icon::Sparkle, "Assistant"),
    (Section::Ai, Icon::Panel, "AI tools"),
    (Section::Keys, Icon::Keyboard, "Keybindings"),
    (Section::About, Icon::Info, "About"),
];

/// Every setting, for the command palette: (section id for `settings_section_by_name`, section
/// title, setting title, extra search words).
pub(super) const SETTINGS_INDEX: &[(&str, &str, &str, &str)] = &[
    ("appearance", "Appearance", "Theme", "color scheme colour palette"),
    ("appearance", "Appearance", "Light and dark", "match the desktop gnome system style follow bright daylight paper mode"),
    ("appearance", "Appearance", "Glass", "acrylic translucent transparency blur light"),
    ("appearance", "Appearance", "Font family", "typeface monospace"),
    ("appearance", "Appearance", "Font size", "text zoom"),
    ("appearance", "Appearance", "Zoom scales", "ctrl wheel"),
    ("appearance", "Appearance", "Interface scale", "ui size dpi"),
    ("appearance", "Appearance", "Line height", "spacing"),
    ("appearance", "Appearance", "Animations", "motion"),
    ("appearance", "Appearance", "Cursor glide", "trail"),
    ("appearance", "Appearance", "Cursor blink", ""),
    ("appearance", "Appearance", "Pane title bars", "headers"),
    ("appearance", "Appearance", "Dim inactive panes", "focus"),
    ("appearance", "Appearance", "Offers in a new pane", "start page empty welcome resume folders launchers"),
    ("appearance", "Appearance", "Mark each command", "separator exit time fold output prompt sticky"),
    ("appearance", "Appearance", "Usage in the roster", "status bar plan cost foot bottom"),
    ("appearance", "Appearance", "System title bar", "decorations window"),
    ("appearance", "Appearance", "Minimize and maximize buttons", "window"),
    ("terminal", "Terminal", "Shell command", "bash zsh fish program"),
    ("terminal", "Terminal", "Scrollback", "history lines"),
    ("terminal", "Terminal", "New tabs open in", "working directory folder cwd"),
    ("terminal", "Terminal", "Shell prompt", "before the ❯ user host folder"),
    ("terminal", "Terminal", "Cursor style", "bar block underline"),
    ("terminal", "Terminal", "Scroll speed", "mouse wheel"),
    ("terminal", "Terminal", "Copy on select", "clipboard"),
    ("terminal", "Terminal", "Remember closed tabs", "history reopen restore"),
    ("terminal", "Terminal", "Reopen last session at startup", "history restore session tabs"),
    ("terminal", "Terminal", "What an agent did meanwhile", "away note since you left summary"),
    ("terminal", "Terminal", "Desktop notifications", "bell finished agent alert notify"),
    ("terminal", "Terminal", "Notification sound", "chime audio bell sound"),
    ("terminal", "Terminal", "Sound preset", "bubble steam blip triad flourish rhodes audio"),
    ("explorer", "Files", "Folders", "add folder files"),
    ("explorer", "Files", "Show hidden files", "dotfiles"),
    ("explorer", "Files", "Hide ignored files", "gitignore"),
    ("explorer", "Files", "Editor", "edit files vim nano code open"),
    ("explorer", "Files", "Offer to clean up worktrees", "git branch remove leftover"),
    ("explorer", "Files", "Open Files at startup", "sidebar"),
    ("assistant", "Assistant", "Provider and key", "api key anthropic openai"),
    ("assistant", "Assistant", "Model", "assistant ai"),
    ("assistant", "Assistant", "Run commands without asking", "auto run approve"),
    ("assistant", "Assistant", "Privacy", ""),
    ("ai", "AI tools", "Claude Code", "usage tokens"),
    ("ai", "AI tools", "Codex CLI", "usage tokens"),
    ("ai", "AI tools", "Antigravity CLI", "usage tokens"),
    ("ai", "AI tools", "Activity heatmap", "usage"),
    ("ai", "AI tools", "Let agents message each other", "send read panes talk communicate claude codex antigravity agy"),
    ("keys", "Keybindings", "Keybindings", "shortcuts keyboard"),
    ("keys", "Keybindings", "Show the shortcuts", "hold ctrl shift hints help"),
    ("about", "About", "Version", "about s-term build"),
    ("about", "About", "What's inside", "features tour overview"),
    ("about", "About", "Your data", "config folder files json keys history privacy path"),
    ("about", "About", "Run setup", "first run onboarding welcome"),
    ("about", "About", "Reset settings", "defaults"),
    ("about", "About", "Credits", "license fonts alacritty egui"),
];

/// Where a tile on the About page leads.
#[derive(Clone, Copy)]
enum Go {
    Task,
    Review,
    View(View),
    Ask,
    Palette,
    Section(Section),
}

/// One line on the About page's hero card.
const TAGLINE: &str = "A terminal for work with several agents: who needs you, what each one changed, and a new task in a few words. \
                       What runs in it goes on when the window closes.";

/// The About page's feature tiles: icon (None = the S-term glyph), name, what it does, shortcut, where a click goes.
const TOUR: [(Option<Icon>, &str, &str, &str, Go); 10] = [
    (Some(Icon::Sparkle), "New task", "Say what is to be done: an agent starts on it, on a branch in a folder of its own.", "Ctrl+Shift+Y", Go::Task),
    (Some(Icon::Git), "Review", "What your agents changed, in one scroll. Leave remarks for them, stage and commit.", "Ctrl+Shift+D", Go::Review),
    (Some(Icon::Search), "Go to or run anything", "Panes, files, branches, commits, commands and settings, in one search.", "Ctrl+Shift+P", Go::Palette),
    (Some(Icon::SplitRight), "Splits and tabs", "Split any pane, maximize one, or type into every pane of a tab at once.", "Ctrl+Shift+E", Go::Section(Section::Keys)),
    (Some(Icon::Sync), "It goes on without a window", "Close the window, or lose it: open S-term again and your panes are as they were.", "", Go::Section(Section::Terminal)),
    (Some(Icon::History), "History", "Reopen closed tabs and your last session, with their folders and splits.", "Ctrl+Shift+H", Go::View(View::History)),
    (Some(Icon::Files), "Files", "The focused pane's project tree, with a file, Markdown and image viewer.", "Ctrl+Shift+B", Go::View(View::Files)),
    (Some(Icon::Play), "Launchpad", "Save the commands that start a project, then run them in one click.", "Ctrl+Shift+S", Go::View(View::Launch)),
    (None, "Ask S-term", "Optional: an assistant that reads your panes and runs commands once you say OK.", "", Go::Ask),
    (Some(Icon::Pulse), "AI usage", "Optional: context, plan limits and tokens for Claude Code, Codex and Antigravity.", "Ctrl+Shift+I", Go::View(View::Ai)),
];

const CREDITS: &[(&str, &str)] = &[
    ("alacritty_terminal", "Terminal emulation, scrollback and the PTY"),
    ("egui and eframe", "The window and everything drawn in it"),
    ("JetBrains Mono", "The terminal font (SIL Open Font License)"),
    ("Inter", "The interface font (SIL Open Font License)"),
];

/// A feature tile on the About page: icon, name, optional shortcut chip and a wrapped description.
#[allow(clippy::too_many_arguments)]
fn tile(ui: &mut egui::Ui, theme: &Theme, size: egui::Vec2, icon: Option<Icon>, logo: egui::TextureId, title: &str, desc: Arc<egui::Galley>, keys: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(size, crate::app::CLICK);
    let hv = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let p = ui.painter();
    p.rect_filled(r, 12.0, lerp_color(theme.elevated, theme.header_focused, 0.6 * hv));
    p.rect_stroke(r.shrink(0.5), 12.0, Stroke::new(1.0_f32, lerp_color(theme.border, theme.accent.gamma_multiply(0.6), hv)));
    let c = pos2(r.min.x + 27.0, r.min.y + 27.0);
    p.circle_filled(c, 15.0, theme.accent.gamma_multiply(0.14 + 0.08 * hv));
    match icon {
        Some(i) => icons::draw(p, i, icons::center_rect(c, 15.0), theme.accent),
        None => super::chrome::paint_glyph(p, logo, Rect::from_center_size(c, vec2(19.0, 19.0)), theme.accent),
    }
    let x = r.min.x + 52.0;
    p.text(pos2(x, r.min.y + 20.0), Align2::LEFT_CENTER, title, FontId::proportional(13.0), theme.text);
    if !keys.is_empty() {
        let g = p.layout_no_wrap(keys.to_string(), FontId::monospace(11.0), theme.muted);
        let kr = Rect::from_min_size(pos2(r.max.x - 24.0 - g.size().x, r.min.y + 11.0), g.size() + vec2(12.0, 6.0));
        p.rect_filled(kr, 5.0, theme.bar);
        p.rect_stroke(kr.shrink(0.5), 5.0, Stroke::new(1.0_f32, theme.border));
        p.galley(kr.min + vec2(6.0, 3.0), g, theme.muted);
    }
    p.galley(pos2(x, r.min.y + 34.0), desc, theme.muted);
    resp
}

/// Opens a file or folder in the desktop's default app.
fn open_external(p: &Path) {
    match std::process::Command::new("xdg-open").arg(p).spawn() {
        // Reap it when it exits so it doesn't linger as a zombie.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => eprintln!("s-term: xdg-open {}: {e}", p.display()),
    }
}

const KEYS: &[(&str, &str)] = &[
    ("Alt+1..9", "Jump to tab 1–9"),
    ("Alt+Arrows", "Move focus between panes"),
    ("Ctrl+Shift+Arrows", "Resize pane"),
    ("Ctrl+PgUp / PgDn, Ctrl+Tab", "Previous / next tab"),
    ("Ctrl+Shift+C / V", "Copy / paste"),
    ("Ctrl+Click", "Open a link, view a file, show a folder"),
    ("Shift+PgUp / PgDn / Home / End", "Scroll back"),
    ("Ctrl+= / Ctrl+- / Ctrl+0", "Font bigger / smaller / reset"),
    ("Shift+Enter", "Newline without submitting (Claude Code)"),
];


/// Mutually exclusive options in one pill (non-focusable, so it can sit in the main window too).
pub(crate) fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, theme: &Theme, value: &mut T, opts: &[(T, &str)], id: &str) {
    let font = FontId::proportional(12.0);
    let widths: Vec<f32> = opts.iter().map(|(_, l)| ui.painter().layout_no_wrap(l.to_string(), font.clone(), Color32::WHITE).size().x + 22.0).collect();
    let (r, _) = ui.allocate_exact_size(vec2(widths.iter().sum::<f32>() + 4.0, 28.0), Sense::hover());
    ui.painter().rect_filled(r, 8.0, theme.bar);
    ui.painter().rect_stroke(r.shrink(0.5), 8.0, Stroke::new(1.0_f32, theme.border));
    let slots: Vec<Rect> = {
        let mut x = r.min.x + 2.0;
        widths.iter().map(|w| { let s = Rect::from_min_size(pos2(x, r.min.y + 2.0), vec2(*w, r.height() - 4.0)); x += w; s }).collect()
    };
    if let Some(i) = opts.iter().position(|(v, _)| *value == *v) {
        let shown = crate::glass::slide_within(ui.ctx(), Id::new((id, "pick")), slots[i], r.min, true);
        crate::glass::pick(ui.painter(), shown, theme);
    }
    for (i, ((v, label), br)) in opts.iter().zip(slots).enumerate() {
        let resp = ui.interact(br, Id::new((id, i)), crate::app::CLICK);
        let on = ui.ctx().animate_bool_with_time(Id::new((id, i, "on")), *value == *v, 0.15);
        let col = lerp_color(lerp_color(theme.muted, theme.text, if resp.hovered() { 0.5 } else { 0.0 }), theme.pick_ink, on);
        ui.painter().text(br.center(), Align2::CENTER_CENTER, *label, font.clone(), col);
        if resp.clicked() {
            *value = *v;
        }
    }
}

/// A settings row: title + description on the left, the control on the right (or under them when the
/// window is narrow), a hairline below: the family's `form::row`.
pub(super) fn row(ui: &mut egui::Ui, theme: &Theme, title: &str, desc: &str, control: impl FnOnce(&mut egui::Ui)) {
    form::row(ui, theme, title, desc, control)
}

/// A page's title in the display face, as the stage's, and what the page is for under it.
fn heading(ui: &mut egui::Ui, theme: &Theme, title: &str, sub: &str) {
    use s_style::tokens::role;
    ui.label(role::HEADLINE.rich(ui.ctx(), title).color(theme.ink.primary));
    ui.add_space(2.0);
    ui.label(role::SMALL.rich(ui.ctx(), sub).color(theme.ink.secondary));
    ui.add_space(14.0);
}

fn group(ui: &mut egui::Ui, theme: &Theme, title: &str) {
    ui.add_space(18.0);
    ui.label(s_style::tokens::role::HEADING.rich(ui.ctx(), title).color(theme.ink.primary));
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, theme.border);
}

/// A clickable card with a small window in the theme's own colours: the roster on the frame, a pane on the stage. Only the one
/// `worn` has the ring and the tick; `kept` is said under the one that waits for its turn ("used in the light").
fn theme_card(ui: &mut egui::Ui, current: &Theme, id: &'static str, name: &str, worn: bool, kept: &str) -> bool {
    let t = crate::theme::preset(id);
    let (r, resp) = ui.allocate_exact_size(vec2(158.0, 112.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, worn, name));
    let hv = ui.ctx().animate_bool_with_time(Id::new(("s-term-themecard", id)), resp.hovered() || worn, 0.12);
    let p = ui.painter();
    let window = Rect::from_min_size(r.min, vec2(r.width(), 82.0));
    p.rect_filled(window, 10.0, t.bar);
    // The roster: three agents, the first one in front.
    let bar = |at: egui::Pos2, w: f32, h: f32, c: Color32| p.rect_filled(Rect::from_min_size(at, vec2(w, h)), h / 2.0, c);
    p.rect_filled(Rect::from_min_size(window.min + vec2(5.0, 9.0), vec2(36.0, 14.0)), 4.0, t.pick);
    for (i, w) in [17.0, 12.0, 15.0].into_iter().enumerate() {
        let y = window.min.y + 16.0 + i as f32 * 17.0;
        p.rect_filled(Rect::from_center_size(pos2(window.min.x + 12.5, y), vec2(8.0, 8.0)), 2.5, crate::theme::agent_hue(&t, i));
        bar(pos2(window.min.x + 20.0, y - 1.25), w, 2.5, if i == 0 { t.ink.primary } else { t.ink.tertiary });
    }
    // The stage: its title and the island, and a pane where a program printed in the terminal's colours.
    let stage = Rect::from_min_max(window.min + vec2(46.0, 5.0), window.max - vec2(5.0, 5.0));
    p.rect_filled(stage, 6.0, t.surface.stage);
    bar(stage.min + vec2(6.0, 5.0), 20.0, 3.0, t.ink.primary);
    bar(stage.min + vec2(42.0, 4.0), 34.0, 5.0, t.surface.overlay);
    let pane = Rect::from_min_max(stage.min + vec2(4.0, 13.0), stage.max - vec2(4.0, 4.0));
    p.rect_filled(pane, 4.0, c32(t.bg));
    let ink = c32(t.fg).gamma_multiply(0.75);
    let col = |i: usize| c32(t.palette[i]);
    let lines: [&[(f32, Color32)]; 4] = [&[(5.0, col(2)), (26.0, ink)], &[(14.0, col(4)), (9.0, col(3)), (32.0, ink)], &[(22.0, col(5)), (18.0, col(6))], &[(5.0, col(2)), (12.0, col(1))]];
    for (j, words) in lines.iter().enumerate() {
        let (mut x, y) = (pane.min.x + 6.0, pane.min.y + 7.0 + j as f32 * 10.0);
        for (w, c) in words.iter() {
            bar(pos2(x, y), *w, 3.0, *c);
            x += w + 4.0;
        }
        if j + 1 == lines.len() {
            p.rect_filled(Rect::from_min_size(pos2(x, y - 2.5), vec2(4.0, 8.0)), 1.0, c32(t.cursor));
        }
    }
    let edge = if worn { current.accent } else { lerp_color(current.border, current.accent.gamma_multiply(0.5), hv) };
    p.rect_stroke(window.shrink(0.5), 10.0, Stroke::new(if worn { 2.0_f32 } else { 1.0 }, edge));
    let said = p.text(pos2(r.min.x + 4.0, r.max.y - 14.0), Align2::LEFT_CENTER, name, FontId::proportional(13.0), current.text);
    p.text(pos2(said.max.x + 8.0, r.max.y - 14.0), Align2::LEFT_CENTER, kept, FontId::proportional(12.5), current.ink.secondary);
    if worn {
        let mark = pos2(r.max.x - 12.0, r.max.y - 14.0);
        p.circle_filled(mark, 8.0, current.accent);
        p.text(mark, Align2::CENTER_CENTER, "✓", FontId::proportional(11.0), current.bar);
    }
    resp.clicked()
}

/// Which side is worn, or that the desktop says; the themes of the side that is worn; and folded under them those of the other, with
/// the one kept for its turn in words. A click on a card wears it, or while the desktop says, keeps it for its side.
fn theme_choice(ui: &mut egui::Ui, theme: &Theme, cfg: &mut Config) {
    use s_style::tokens::role;
    row(ui, theme, "Light and dark", "Light is made for a bright room. With the desktop, S-term turns when GNOME's Dark Style does.", |ui| {
        form::segmented(ui, theme, "Light and dark", &mut cfg.theme_mode, &[(ThemeMode::Dark, "Dark"), (ThemeMode::Light, "Light"), (ThemeMode::Desktop, "Match the desktop")]);
    });
    let light = crate::theme::is_light(theme);
    let own = if light { cfg.theme.clone() } else { cfg.theme_light.clone() };
    let mut cards = |ui: &mut egui::Ui, side: bool, kept: &str| {
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(14.0, 14.0);
            for (id, name) in if side { crate::theme::LIGHT } else { crate::theme::PRESETS } {
                let mine = if side { cfg.theme_light == *id } else { cfg.theme == *id };
                if theme_card(ui, theme, id, name, theme.id == *id, if mine && theme.id != *id { kept } else { "" }) {
                    if cfg.theme_mode == ThemeMode::Desktop { cfg.keep_theme(id) } else { cfg.wear_theme(id) }
                }
            }
        });
    };
    cards(ui, light, "");
    // ---- the other side
    let (what, kept) = if light { ("The dark themes", "used in the dark") } else { ("The light themes", "used in the light") };
    let key = Id::new("s-term-other-themes");
    let mut open = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    ui.add_space(6.0);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, what));
    if resp.clicked() {
        open ^= true;
        ui.data_mut(|d| d.insert_temp(key, open));
    }
    let p = ui.painter();
    let ink = if resp.hovered() { theme.ink.primary } else { theme.ink.secondary };
    s_style::widgets::chevron(p, pos2(r.min.x + 5.0, r.center().y), if open { 1.0 } else { 0.0 }, ink);
    let said = p.text(pos2(r.min.x + 18.0, r.center().y), Align2::LEFT_CENTER, what, role::BODY.font(ui.ctx()), ink);
    if let Some((_, name)) = crate::theme::presets().find(|t| t.0 == own.as_str()).filter(|_| !open) {
        p.text(pos2(said.max.x + 10.0, r.center().y), Align2::LEFT_CENTER, format!("{name} is {kept}"), role::SMALL.font(ui.ctx()), theme.ink.secondary);
    }
    s_style::focus::ring(ui, resp.id, r, 6.0, theme);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if open {
        cards(ui, !light, kept);
    }
    ui.add_space(6.0);
}

/// Under a setting that needs S-term's prompt script: why the shell in use doesn't get it, when it doesn't.
fn shell_note(ui: &mut egui::Ui, theme: &Theme, shell: &str) {
    if let Some(why) = crate::shell::without_marks(shell) {
        ui.add_space(6.0);
        ui.label(RichText::new(why).size(12.5).color(c32(theme.palette[3])));
    }
}

fn statusline_configured() -> bool {
    let p = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".claude/settings.json"));
    p.and_then(|p| std::fs::read_to_string(p).ok()).is_some_and(|s| s.contains("s-term statusline"))
}

impl STerm {
    pub(super) fn settings_section_by_name(&mut self, name: &str) {
        self.settings.section = match name {
            "terminal" => Section::Terminal,
            "explorer" => Section::Explorer,
            "ai" => Section::Ai,
            "assistant" => Section::Assistant,
            "keys" => Section::Keys,
            "about" => Section::About,
            _ => Section::Appearance,
        };
    }

    /// Settings is a page on the stage, not a dialog over a dimmed window: the stage has the room for one.
    pub(super) fn settings_on_stage(&self) -> bool {
        self.central.is_positive() && self.central.width() >= 640.0 && self.central.height() >= 420.0
    }

    pub(super) fn settings_page(&mut self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let area = screen;
        let mut close = false;
        // (Where the panes are: the roster stays beside it.)
        let page = self.settings_on_stage();

        // (Beside a page the roster and the stage's head work as ever: a click there goes where it says, see `apply_acts`.)
        if !page {
            egui::Area::new(Id::new("s-term-settings-backdrop")).order(egui::Order::Middle).fixed_pos(area.min).show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(area.size(), Sense::click());
                ui.painter().rect_filled(r, 0.0, self.look.shade(130));
                if resp.clicked() {
                    close = true;
                }
            });
        }

        let size = if page { self.central.size() } else { vec2((area.width() - 48.0).min(980.0), (area.height() - 48.0).min(760.0)) };
        let rect = if page { self.central } else { Rect::from_center_size(screen.center(), size) };
        let (round, lift) = if page { (10.0, crate::glass::Lift::Flat) } else { (22.0, crate::glass::Lift::High) };
        let theme = self.theme.clone();
        let fill = if page { self.look.stage } else { theme.panel };
        let nav_fill = if page { self.look.raised } else { theme.bar };
        let mut cfg = self.config.clone();
        let mut reset = false;

        egui::Area::new(Id::new("s-term-settings")).order(egui::Order::Foreground).fixed_pos(rect.min).show(ctx, |ui| {
            crate::glass::frame(ui, &theme, round, fill, lift, 0.0, |ui| {
                    ui.set_min_size(size);
                    ui.set_max_size(size);
                    ui.horizontal_top(|ui| {
                        // No gap between the two columns, so the frame is exactly `size` and stays centered.
                        ui.spacing_mut().item_spacing.x = 0.0;
                        // ---- navigation
                        ui.vertical(|ui| {
                            ui.set_width(210.0);
                            ui.set_min_height(size.y);
                            let nav = Rect::from_min_size(ui.max_rect().min, vec2(210.0, size.y));
                            ui.painter().rect_filled(nav, egui::Rounding { nw: round, sw: round, ne: 0.0, se: 0.0 }, nav_fill);
                            // On the stage, its title already says Settings.
                            if page {
                                ui.add_space(14.0);
                            } else {
                                ui.add_space(18.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(18.0);
                                    ui.label(RichText::new("Settings").size(17.0).strong().color(theme.text));
                                });
                                ui.add_space(14.0);
                            }
                            for (sec, icon, label) in SECTIONS {
                                let (r, resp) = ui.allocate_exact_size(vec2(210.0, 36.0), Sense::click());
                                let br = r.shrink2(vec2(10.0, 2.0));
                                let on = ui.ctx().animate_bool_with_time(Id::new(("s-term-set-nav", label)), self.settings.section == sec, 0.15);
                                let hv = if resp.hovered() { 0.5 } else { 0.0 };
                                ui.painter().rect_filled(br, 8.0, lerp_color(theme.header.gamma_multiply(hv), theme.header_focused, on));
                                icons::draw(ui.painter(), icon, icons::center_rect(pos2(br.min.x + 20.0, br.center().y), 15.0), lerp_color(theme.muted, theme.accent, on));
                                ui.painter().text(pos2(br.min.x + 38.0, br.center().y), Align2::LEFT_CENTER, label, FontId::proportional(13.0), lerp_color(theme.muted, theme.text, on.max(hv)));
                                if resp.clicked() {
                                    self.settings.section = sec;
                                    self.settings.confirm_reset = false;
                                    self.settings.capturing_key = None;
                                }
                            }
                            if !page {
                                ui.add_space(ui.available_height() - 40.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(18.0);
                                    ui.label(RichText::new("Changes save as you make them").size(11.0).color(theme.muted));
                                });
                            }
                        });

                        // ---- content
                        ui.vertical(|ui| {
                            ui.set_width(size.x - 210.0);
                            ui.horizontal(|ui| {
                                ui.add_space(ui.available_width() - 44.0);
                                if icons::button(ui, Icon::Close, 30.0, theme.muted, theme.header_focused, false, Id::new("s-term-set-close")).on_hover_text("Close (Esc)").clicked() {
                                    close = true;
                                }
                            });
                            let scroll = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                                egui::Frame::none().inner_margin(egui::Margin { left: 28.0, right: 32.0, top: 0.0, bottom: 24.0 }).show(ui, |ui| {
                                    self.settings_section(ui, &theme, &mut cfg, &mut reset);
                                });
                            });
                            super::dialog_scroll(ui, scroll.id);
                        });
                    });
                });
        });

        if reset {
            // Launchers are the user's own work, not preferences: a reset keeps them.
            let launchers = std::mem::take(&mut cfg.launchers);
            cfg = Config { setup_done: true, launchers, ..Config::default() };
        }
        self.config = cfg;
        if close {
            self.settings_open = false;
        }
    }

    fn settings_section(&mut self, ui: &mut egui::Ui, theme: &Theme, cfg: &mut Config, reset: &mut bool) {
        match self.settings.section {
            Section::Appearance => {
                heading(ui, theme, "Appearance", "Theme, glass, font and motion.");
                group(ui, theme, "Theme");
                theme_choice(ui, theme, cfg);
                row(ui, theme, "Glass", "Light and depth on the frame, the island and what floats. Terminal text stays on solid ground.", |ui| {
                    let opts: Vec<(Glass, &str)> = Glass::ALL.iter().map(|g| (*g, g.level().name())).collect();
                    form::segmented(ui, theme, "Glass", &mut cfg.glass, &opts);
                });
                group(ui, theme, "Font");
                let fonts = self.settings.fonts.get_or_insert_with(crate::fonts::monospace_families).clone();
                row(ui, theme, "Font family", "JetBrains Mono ships with S-term; any installed monospace font works too.", |ui| {
                    let label = if cfg.font_family.is_empty() { "JetBrains Mono (built-in)".to_string() } else { cfg.font_family.clone() };
                    egui::ComboBox::from_id_salt("s-term-font").selected_text(label).width(220.0).height(320.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut cfg.font_family, String::new(), "JetBrains Mono (built-in)");
                        for f in &fonts {
                            ui.selectable_value(&mut cfg.font_family, f.clone(), f);
                        }
                    });
                });
                row(ui, theme, "Font size", "Also Ctrl+= / Ctrl+- / Ctrl+0, or Ctrl + mouse wheel.", |ui| {
                    ui.add(egui::Slider::new(&mut cfg.font_size, 8.0..=32.0).step_by(0.5).suffix(" px"));
                });
                row(ui, theme, "Zoom scales", "What Ctrl+= / Ctrl+- / Ctrl+wheel make bigger or smaller.", |ui| {
                    form::segmented(ui, theme, "Zoom scales", &mut cfg.zoom_ui, &[(false, "Terminal text"), (true, "Whole interface")]);
                });
                if cfg.zoom_ui {
                    row(ui, theme, "Interface scale", "Size of everything: tabs, panels, text.", |ui| {
                        ui.add(egui::Slider::new(&mut cfg.ui_scale, 0.6..=2.0).step_by(0.05).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                    });
                }
                row(ui, theme, "Line height", "Space between lines, as a multiple of the font's height.", |ui| {
                    ui.add(egui::Slider::new(&mut cfg.line_height, 0.9..=1.6).step_by(0.02).fixed_decimals(2));
                });
                row(ui, theme, "Ligatures", "Join what coding fonts draw as one sign: => != === ->. Copying gives the characters.", |ui| {
                    form::switch(ui, theme, "Ligatures", &mut cfg.ligatures);
                });
                group(ui, theme, "Motion");
                row(ui, theme, "Animations", "Panes glide when splitting and closing; tabs and focus fade.", |ui| {
                    form::switch(ui, theme, "Animations", &mut cfg.animations);
                });
                row(ui, theme, "Cursor glide", "The cursor slides to its new position, leaving a short trail.", |ui| {
                    form::switch(ui, theme, "Cursor glide", &mut cfg.cursor_glide);
                });
                row(ui, theme, "Cursor blink", "The cursor gently fades in and out while you're idle.", |ui| {
                    form::switch(ui, theme, "Cursor blink", &mut cfg.cursor_blink);
                });
                group(ui, theme, "Layout");
                row(ui, theme, "Pane title bars", "Show a title bar on each pane.", |ui| {
                    form::segmented(ui, theme, "Pane title bars", &mut cfg.pane_headers, &[(PaneHeaders::Always, "Always"), (PaneHeaders::Splits, "With splits"), (PaneHeaders::Never, "Never")]);
                });
                row(ui, theme, "Dim inactive panes", "Panes that don't have the focus step back.", |ui| {
                    form::switch(ui, theme, "Dim inactive panes", &mut cfg.dim_inactive);
                });
                row(ui, theme, "Offers in a new pane", "Agents, conversations, folders and launchers, until you type.", |ui| {
                    form::switch(ui, theme, "Offers in a new pane", &mut cfg.start_page);
                });
                row(ui, theme, "Mark each command", "A line above it, how it ended and how long it took, and its output to copy or fold.", |ui| {
                    form::switch(ui, theme, "Mark each command", &mut cfg.command_marks);
                });
                shell_note(ui, theme, &cfg.shell);
                row(ui, theme, "Usage in the roster", "The plan's use and today's cost at the foot of the roster.", |ui| {
                    form::switch(ui, theme, "Usage in the roster", &mut cfg.status_bar);
                });
                row(ui, theme, "System title bar", "Use your desktop's window title bar instead of S-term's.", |ui| {
                    form::switch(ui, theme, "System title bar", &mut cfg.system_titlebar);
                });
                if !cfg.system_titlebar {
                    row(ui, theme, "Minimize and maximize buttons", "Show them next to the close button. Without them, double-click the title bar to maximize.", |ui| {
                        form::switch(ui, theme, "Minimize and maximize buttons", &mut cfg.window_buttons);
                    });
                }
            }
            Section::Terminal => {
                heading(ui, theme, "Terminal", "Shell and behaviour. Shell and scrollback apply to new panes.");
                group(ui, theme, "Shell");
                row(ui, theme, "Shell command", "Program and arguments. Empty uses $SHELL.", |ui| {
                    ui.add(egui::TextEdit::singleline(&mut cfg.shell).hint_text(std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())).desired_width(220.0));
                });
                row(ui, theme, "Scrollback", "Lines kept in each pane's history.", |ui| {
                    ui.add(egui::DragValue::new(&mut cfg.scrollback).range(0..=1_000_000).speed(100.0).suffix(" lines"));
                });
                row(ui, theme, "New tabs open in", "Where a new tab's shell starts. Splits always open in the pane's folder.", |ui| {
                    form::segmented(ui, theme, "New tabs open in", &mut cfg.new_tab_home, &[(false, "Current folder"), (true, "Home")]);
                });
                group(ui, theme, "Prompt");
                let user = format!(
                    "{}@{}",
                    std::env::var("USER").unwrap_or_else(|_| "user".into()),
                    std::fs::read_to_string("/proc/sys/kernel/hostname").map(|h| h.trim().split('.').next().unwrap_or("").to_string()).unwrap_or_else(|_| "host".into())
                );
                let example = match cfg.prompt {
                    PromptPrefix::None => "❯".to_string(),
                    PromptPrefix::Folder => "~/s-term ❯".to_string(),
                    PromptPrefix::HostFolder => format!("{user}:~/s-term ❯"),
                };
                row(ui, theme, "Before the ❯", &format!("What every pane's prompt shows: {example}. Applies at the next prompt; a prompt of your own (starship, your PS1) stays as it is."), |ui| {
                    segmented(
                        ui,
                        theme,
                        &mut cfg.prompt,
                        &[(PromptPrefix::None, "Nothing"), (PromptPrefix::Folder, "Folder"), (PromptPrefix::HostFolder, "Host + folder")],
                        "seg-prompt",
                    );
                });
                shell_note(ui, theme, &cfg.shell);
                group(ui, theme, "On your phone");
                row(ui, theme, "Panes in S-viewer", "The S-viewer app can show these panes and type in them, through its host on this PC. Any program you run could do the same while this is on.", |ui| {
                    form::switch(ui, theme, "Panes in S-viewer", &mut cfg.phone_panes);
                });
                group(ui, theme, "Cursor & scrolling");
                row(ui, theme, "Cursor style", "\"Auto\" is a thin bar unless the running app asks for a shape (vim, for example).", |ui| {
                    segmented(
                        ui,
                        theme,
                        &mut cfg.cursor_style,
                        &[(CursorStyle::App, "Auto"), (CursorStyle::Block, "Block"), (CursorStyle::Beam, "Beam"), (CursorStyle::Underline, "Underline")],
                        "seg-cursor",
                    );
                });
                row(ui, theme, "Scroll speed", "How far the mouse wheel moves through scrollback.", |ui| {
                    ui.add(egui::Slider::new(&mut cfg.scroll_speed, 0.25..=5.0).step_by(0.25).custom_formatter(|v, _| format!("{v:.2}×")));
                });
                group(ui, theme, "Selection");
                row(ui, theme, "Copy on select", "Copy text to the clipboard as soon as you select it.", |ui| {
                    form::switch(ui, theme, "Copy on select", &mut cfg.copy_on_select);
                });
                group(ui, theme, "Closing");
                row(ui, theme, "When the window closes while something runs", "Kept running, it goes on without a window, and S-term opens with it the next time: the same panes, where they are by then.", |ui| {
                    segmented(ui, theme, &mut cfg.window_close, &[(WindowClose::Ask, "Ask"), (WindowClose::Keep, "Keep it running"), (WindowClose::End, "End it")], "seg-window-close");
                });
                row(ui, theme, "Ask before closing something that runs", "Names what would end with a pane or a tab: an agent, a server, an editor. An idle shell closes at once.", |ui| {
                    form::switch(ui, theme, "Ask before closing something that runs", &mut cfg.confirm_close);
                });
                group(ui, theme, "History");
                row(ui, theme, "Remember closed tabs", "Closed tabs and panes, and the last session, go to the History view (Ctrl+Shift+H). Saves folders and command lines to ~/.local/share/s-term.", |ui| {
                    form::switch(ui, theme, "Remember closed tabs", &mut cfg.keep_history);
                });
                ui.add_enabled_ui(cfg.keep_history, |ui| {
                    row(ui, theme, "Reopen last session at startup", "Off: a popup at the bottom offers it until you start typing.", |ui| {
                        form::switch(ui, theme, "Reopen last session at startup", &mut cfg.restore_session);
                    });
                });
                group(ui, theme, "Notifications");
                row(ui, theme, "What an agent did meanwhile", "Back at its pane after a while, a note says how it stands, what it cost and which files it edited.", |ui| {
                    form::switch(ui, theme, "What an agent did meanwhile", &mut cfg.away_notes);
                });
                row(ui, theme, "Desktop notifications", "Show a desktop notification when a bell rings, an agent is ready, or a command finishes in a background tab or while S-term isn't focused. Click it to jump straight to that pane.", |ui| {
                    form::switch(ui, theme, "Desktop notifications", &mut cfg.desktop_notifications);
                });
                ui.add_enabled_ui(cfg.desktop_notifications, |ui| {
                    row(ui, theme, "Notification sound", "Play a sound when a notification arrives.", |ui| {
                        form::switch(ui, theme, "Notification sound", &mut cfg.notification_sound);
                    });
                    ui.add_enabled_ui(cfg.notification_sound, |ui| {
                        row(ui, theme, "Sound preset", "Picking one plays a preview.", |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui.button("Test").on_hover_text("Play the selected sound").clicked() {
                                crate::notify::play_sound(crate::notify::Sound::Tone(cfg.notification_tone));
                            }
                            let before = cfg.notification_tone;
                            egui::ComboBox::from_id_salt("s-term-notify-tone")
                                .selected_text(cfg.notification_tone.name())
                                .width(150.0)
                                .show_ui(ui, |ui| {
                                    for t in crate::config::NotificationTone::ALL {
                                        ui.selectable_value(&mut cfg.notification_tone, t, t.name());
                                    }
                                });
                            if cfg.notification_tone != before {
                                crate::notify::play_sound(crate::notify::Sound::Tone(cfg.notification_tone));
                            }
                        });
                    });
                });
            }
            Section::Explorer => {
                heading(ui, theme, "Files", "The project's tree. Extra folders are stacked under the focused pane's project.");
                group(ui, theme, "Folders");
                ui.add_space(8.0);
                ui.label(RichText::new("The focused pane's project is always shown first.").size(12.5).color(theme.muted));
                let mut remove = None;
                let mut swap = None;
                let n = cfg.explorer_folders.len();
                for (i, f) in cfg.explorer_folders.iter().enumerate() {
                    let exists = f.is_dir();
                    let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.to_string_lossy().into_owned());
                    let desc = if exists { f.to_string_lossy().into_owned() } else { format!("{} (not found)", f.to_string_lossy()) };
                    row(ui, theme, &name, &desc, |ui| {
                        if ui.button(RichText::new("Remove").color(c32(theme.palette[1]))).clicked() {
                            remove = Some(i);
                        }
                        if ui.add_enabled(i + 1 < n, egui::Button::new("↓")).on_hover_text("Move down").clicked() {
                            swap = Some((i, i + 1));
                        }
                        if ui.add_enabled(i > 0, egui::Button::new("↑")).on_hover_text("Move up").clicked() {
                            swap = Some((i - 1, i));
                        }
                    });
                }
                if let Some(i) = remove {
                    cfg.explorer_folders.remove(i);
                }
                if let Some((a, b)) = swap {
                    cfg.explorer_folders.swap(a, b);
                }
                let new = &mut self.settings.new_folder;
                let path = std::path::PathBuf::from(new.trim());
                let full = match (path.strip_prefix("~"), std::env::var_os("HOME")) {
                    (Ok(rest), Some(h)) => std::path::PathBuf::from(h).join(rest),
                    _ => path.clone(),
                };
                let valid = !new.trim().is_empty() && full.is_dir();
                let mut add = false;
                row(ui, theme, "Add folder", if new.trim().is_empty() || valid { "A path. The Files view's ⋯ menu can browse for one." } else { "Not a folder." }, |ui| {
                    if ui.add_enabled(valid, egui::Button::new("Add")).clicked() {
                        add = true;
                    }
                    let r = ui.add(egui::TextEdit::singleline(new).hint_text("~/projects/other").desired_width(220.0));
                    if valid && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        add = true;
                    }
                });
                if add {
                    crate::sidebar::Sidebar::add_folder(cfg, path);
                    self.settings.new_folder.clear();
                }
                group(ui, theme, "Files");
                row(ui, theme, "Show hidden files", "List dotfiles such as .env and .github.", |ui| {
                    form::switch(ui, theme, "Show hidden files", &mut cfg.show_hidden);
                });
                row(ui, theme, "Hide ignored files", "Leave out git-ignored files (target/, node_modules/) instead of dimming them.", |ui| {
                    form::switch(ui, theme, "Hide ignored files", &mut cfg.hide_ignored);
                });
                let used = if cfg.editor.trim().is_empty() { format!("What Edit opens files with. Empty: your shell's $EDITOR, now {}.", crate::files::editor("")) } else { "What Edit opens files with. One that runs in a terminal gets a pane beside the focused one.".into() };
                row(ui, theme, "Editor", &used, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut cfg.editor).hint_text("code, nvim, zed…").desired_width(180.0));
                });
                row(ui, theme, "Offer to clean up worktrees", "When the last pane in a git worktree closes, ask whether its folder should go.", |ui| {
                    form::switch(ui, theme, "Offer to clean up worktrees", &mut cfg.offer_cleanup);
                });
                group(ui, theme, "Panel");
                row(ui, theme, "Open Files at startup", "Show the panel at the right when S-term starts.", |ui| {
                    form::switch(ui, theme, "Open Files at startup", &mut cfg.panel_on_start);
                });
            }
            Section::Assistant => {
                heading(ui, theme, "Assistant", "Ask S-term from the box at the top of the window. It can read your panes, open new ones and run commands.");
                group(ui, theme, "Provider and key");
                row(ui, theme, "Provider", "Who answers your questions. A dot means a key is saved.", |ui| {
                    super::ask::provider_picker(ui, theme, cfg);
                });
                ui.add_space(10.0);
                ui.label(RichText::new("API key").size(13.0).color(theme.text));
                ui.label(RichText::new(super::ask::key_status(cfg.ai_provider)).size(12.5).color(theme.muted));
                ui.add_space(8.0);
                super::ask::key_field(ui, theme, cfg, &mut self.ask);
                ui.add_space(10.0);
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().rect_filled(r, 0.0, theme.border);
                group(ui, theme, "Model");
                let p = cfg.ai_provider;
                let has_key = crate::assistant::keys::get(p).is_some();
                if has_key {
                    self.ask.ensure_models(p, false);
                }
                let mut refresh = false;
                row(ui, theme, "Model", if has_key { "Loaded from your account. Automatic picks the newest." } else { "Add a key first." }, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.spacing_mut().interact_size.y = 30.0;
                    if ui.add_enabled(has_key, egui::Button::new("Refresh").min_size(vec2(0.0, 30.0))).on_hover_text("Reload the model list").clicked() {
                        refresh = true;
                    }
                    let current = cfg.ai_model(p).to_string();
                    let label = if current.is_empty() { "Automatic".to_string() } else { crate::usage_ui::model_name(&current) };
                    ui.add_enabled_ui(has_key, |ui| {
                        egui::ComboBox::from_id_salt("s-term-set-model").selected_text(label).width(170.0).height(320.0).show_ui(ui, |ui| {
                            ui.selectable_value(cfg.ai_model_mut(p), String::new(), "Automatic");
                            let list = match self.ask.models.get(&p) {
                                Some(super::ask::ModelList::Ready(v)) => v.clone(),
                                Some(super::ask::ModelList::Loading(_)) => {
                                    ui.label(RichText::new("Loading…").color(theme.muted));
                                    Vec::new()
                                }
                                Some(super::ask::ModelList::Failed(e)) => {
                                    ui.label(RichText::new(e).color(c32(theme.palette[1])));
                                    Vec::new()
                                }
                                None => Vec::new(),
                            };
                            for id in list {
                                let name = crate::usage_ui::model_name(&id);
                                ui.selectable_value(cfg.ai_model_mut(p), id.clone(), name).on_hover_text(&id);
                            }
                        });
                    });
                });
                if refresh {
                    self.ask.ensure_models(p, true);
                }
                group(ui, theme, "Commands");
                row(
                    ui,
                    theme,
                    "Run commands without asking",
                    "Off: you approve every command, keystroke and closed pane first. On: S-term does them right away.",
                    |ui| {
                        form::switch(ui, theme, "Run commands without asking", &mut cfg.ai_auto_run);
                    },
                );
                group(ui, theme, "Privacy");
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!(
                        "Nothing is sent until you ask. Each message goes to {} with a list of your panes and the focused pane's last 40 lines. \
                         The assistant reads other panes only through its tools, and you can see every tool it used in the conversation.",
                        p.name()
                    ))
                    .size(12.5)
                    .color(theme.muted),
                );
            }
            Section::Ai => {
                heading(ui, theme, "AI tools", "The AI coding tools S-term tracks. Turn off the ones you don't use.");
                group(ui, theme, "Tools");
                row(ui, theme, "Claude Code", "Tokens per model, context, plan limits.", |ui| {
                    form::switch(ui, theme, "Claude Code", &mut cfg.show_claude);
                });
                row(ui, theme, "Codex CLI", "Tokens per model and the current session's context.", |ui| {
                    form::switch(ui, theme, "Codex CLI", &mut cfg.show_codex);
                });
                row(ui, theme, "Antigravity CLI", "Tokens per model and the current conversation.", |ui| {
                    form::switch(ui, theme, "Antigravity CLI", &mut cfg.show_antigravity);
                });
                row(ui, theme, "Activity heatmap", "What each day's square measures.", |ui| {
                    form::segmented(ui, theme, "Activity heatmap", &mut cfg.heat_metric, &[(HeatMetric::Output, "Output tokens"), (HeatMetric::Total, "All tokens")]);
                });
                group(ui, theme, "Between agents");
                row(
                    ui,
                    theme,
                    "Let agents message each other",
                    "Agents in S-term's panes can read each other's panes and send each other messages with s-term read and s-term send. Any program you run could do the same, but only in panes running an agent.",
                    |ui| {
                        form::switch(ui, theme, "Let agents message each other", &mut cfg.agent_messages);
                    },
                );
                group(ui, theme, "Claude Code plan limits");
                let ok = statusline_configured();
                if !cfg.show_claude {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Claude Code is turned off above.").size(12.5).color(theme.muted));
                    return;
                }
                row(
                    ui,
                    theme,
                    "Status-line hook",
                    "Claude Code shares its 5-hour / weekly limits only with its status line, which S-term reads.",
                    |ui| {
                        let (txt, col) = if ok { ("● Connected", c32(theme.palette[2])) } else { ("○ Not set up", c32(theme.palette[3])) };
                        ui.label(RichText::new(txt).color(col));
                    },
                );
                if !ok {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Add to ~/.claude/settings.json:").size(12.5).color(theme.muted));
                    ui.label(RichText::new(r#""statusLine": { "type": "command", "command": "~/.local/bin/s-term statusline" }"#).monospace().size(12.5).color(theme.accent2));
                }
            }
            Section::Keys => {
                heading(ui, theme, "Keybindings", "Click any shortcut below to rebind it (Esc cancels, Backspace unbinds).");
                row(ui, theme, "Show the shortcuts", "Hold Ctrl+Shift for a moment to see what each key does with them.", |ui| {
                    form::switch(ui, theme, "Show the shortcuts", &mut cfg.key_hints);
                });
                if let Some(cap_id) = self.settings.capturing_key {
                    let captured = ui.input(|i| {
                        i.events.iter().find_map(|ev| match ev {
                            egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                            _ => None,
                        })
                    });
                    if let Some((key, mods)) = captured {
                        if key == egui::Key::Escape {
                            self.settings.capturing_key = None;
                        } else if key == egui::Key::Backspace && !mods.ctrl && !mods.alt && !mods.shift {
                            cfg.keybindings.insert(cap_id.to_string(), String::new());
                            self.settings.capturing_key = None;
                        } else {
                            let spec = crate::input::Keybind { ctrl: mods.ctrl, shift: mods.shift, alt: mods.alt, key }.format();
                            let def = crate::input::BINDABLE_ACTIONS.iter().find(|(id, ..)| *id == cap_id).map(|(_, _, d, _)| *d).unwrap_or("");
                            if spec.eq_ignore_ascii_case(def) {
                                cfg.keybindings.remove(cap_id);
                            } else {
                                cfg.keybindings.insert(cap_id.to_string(), spec);
                            }
                            self.settings.capturing_key = None;
                        }
                    }
                }
                group(ui, theme, "Customizable");
                ui.add_space(6.0);
                for &(id, what, def, _) in crate::input::BINDABLE_ACTIONS {
                    let custom = cfg.keybindings.get(id).cloned();
                    let capturing = self.settings.capturing_key == Some(id);
                    let label = if capturing {
                        "Press keys…".to_string()
                    } else if let Some(ref s) = custom {
                        if s.is_empty() { "Unbound".into() } else { s.clone() }
                    } else {
                        def.to_string()
                    };
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.label(RichText::new(what).size(13.0).color(theme.text));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let fg = if capturing { theme.bar } else if custom.is_some() { theme.accent } else { theme.text };
                            let g = ui.painter().layout_no_wrap(label, FontId::monospace(12.5), fg);
                            let (r, resp) = ui.allocate_exact_size(g.size() + vec2(16.0, 8.0), Sense::click());
                            let fill = if capturing { theme.accent } else if resp.hovered() { theme.header_focused } else { theme.bar };
                            let rim = if capturing || custom.is_some() { theme.accent.gamma_multiply(0.7) } else { theme.border };
                            ui.painter().rect_filled(r, 6.0, fill);
                            ui.painter().rect_stroke(r.shrink(0.5), 6.0, Stroke::new(1.0_f32, rim));
                            ui.painter().galley(r.min + vec2(8.0, 4.0), g, fg);
                            if resp.on_hover_text("Click to change shortcut").clicked() {
                                self.settings.capturing_key = if capturing { None } else { Some(id) };
                            }
                            if custom.is_some() && !capturing && ui.small_button("Reset").on_hover_text(format!("Restore {def}")).clicked() {
                                cfg.keybindings.remove(id);
                            }
                        });
                    });
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().rect_filled(r, 0.0, theme.border.gamma_multiply(0.6));
                }
                group(ui, theme, "Built-in");
                ui.add_space(6.0);
                for (k, what) in KEYS {
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.label(RichText::new(*what).size(13.0).color(theme.text));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for part in k.split(", ").collect::<Vec<_>>().into_iter().rev() {
                                let g = ui.painter().layout_no_wrap(part.to_string(), FontId::monospace(12.5), theme.text);
                                let (r, _) = ui.allocate_exact_size(g.size() + vec2(14.0, 8.0), Sense::hover());
                                ui.painter().rect_filled(r, 6.0, theme.bar);
                                ui.painter().rect_stroke(r.shrink(0.5), 6.0, Stroke::new(1.0_f32, theme.border));
                                ui.painter().galley(r.min + vec2(7.0, 4.0), g, theme.text);
                            }
                        });
                    });
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().rect_filled(r, 0.0, theme.border.gamma_multiply(0.6));
                }
            }
            Section::About => self.about_page(ui, theme, cfg, reset),
        }
    }

    fn about_page(&mut self, ui: &mut egui::Ui, theme: &Theme, cfg: &Config, reset: &mut bool) {
        heading(ui, theme, "About", "What S-term is, where it keeps your data, and how to start over.");
        let logo = self.logo.id();

        // ---- hero
        crate::usage_ui::card(ui, theme, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
                ui.painter().rect_filled(r, 16.0, theme.bar);
                super::chrome::paint_logo(ui.painter(), logo, r.shrink(8.0), theme);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add_space(2.0);
                    ui.label(s_style::tokens::role::TITLE.rich(ui.ctx(), "S-term").color(theme.ink.primary));
                    ui.label(RichText::new(format!("Version {}  ·  Linux  ·  MIT license", env!("CARGO_PKG_VERSION"))).size(12.5).color(theme.muted));
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(TAGLINE).size(12.5).color(theme.text)).wrap());
                });
            });
        });

        // ---- what's inside: one tile per feature, click to open it
        group(ui, theme, "What's inside");
        ui.add_space(12.0);
        let gap = 10.0;
        let full = ui.available_width();
        let cols = if full >= 520.0 { 2 } else { 1 };
        let w = ((full - gap * (cols - 1) as f32) / cols as f32).floor();
        let mut go = None;
        for chunk in TOUR.chunks(cols) {
            let descs: Vec<_> = chunk.iter().map(|t| ui.painter().layout(t.2.to_string(), FontId::proportional(12.5), theme.muted, w - 66.0)).collect();
            let h = 48.0 + descs.iter().map(|g| g.size().y).fold(0.0, f32::max);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (&(icon, title, _, keys, to), desc) in chunk.iter().zip(descs) {
                    let tip = match to {
                        Go::Section(Section::Keys) => "See all keybindings".to_string(),
                        Go::Section(_) => "See its settings".to_string(),
                        Go::View(View::Ai) if !cfg.any_ai_tool() => "Pick the AI tools to track".to_string(),
                        _ => format!("Open {title}"),
                    };
                    if tile(ui, theme, vec2(w, h), icon, logo, title, desc, keys).on_hover_text(tip).clicked() {
                        go = Some(to);
                    }
                }
            });
            ui.add_space(gap - ui.spacing().item_spacing.y);
        }
        match go {
            Some(Go::View(View::Ai)) if !cfg.any_ai_tool() => self.settings.section = Section::Ai,
            Some(Go::Task) => {
                self.settings_open = false;
                self.sidebar.back_to(self.focused_cwd());
                self.new_branch(None);
            }
            Some(Go::Review) => {
                self.settings_open = false;
                self.sidebar.show_review(None);
            }
            Some(Go::View(v)) => {
                self.sidebar.show_view(v);
                self.settings_open = false;
            }
            Some(Go::Ask) if self.ask.has_key(cfg.ai_provider) || !self.ask.history.is_empty() || self.ask.busy() => {
                self.settings_open = false;
                self.palette.open_ask();
                self.ask.focus_input = true;
            }
            // No key yet: the assistant needs one first.
            Some(Go::Ask) => self.settings.section = Section::Assistant,
            Some(Go::Palette) => {
                self.settings_open = false;
                self.open_finder();
            }
            Some(Go::Section(s)) => self.settings.section = s,
            None => {}
        }

        // ---- your data
        group(ui, theme, "Your data");
        let config_dir = Config::path().parent().map(Path::to_path_buf).unwrap_or_default();
        let data_dir = crate::history::default_dir().unwrap_or_default();
        let places = [
            ("Settings and API keys", &config_dir, "Your settings and launchers (config.json), and API keys (keys.json, readable only by you)."),
            ("History and usage log", &data_dir, "Closed tabs and sessions (history.json), and daily token totals (usage-daily.json)."),
        ];
        for (title, dir, what) in places {
            row(ui, theme, title, &format!("{}  ·  {what}", crate::launchpad::tilde(dir)), |ui| {
                if ui.add_enabled(dir.is_dir(), egui::Button::new("Open folder")).on_disabled_hover_text("Nothing saved here yet").clicked() {
                    open_external(dir);
                }
            });
        }
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                RichText::new(
                    "S-term goes online only for the assistant, and only to the provider you picked. Usage tracking reads Claude Code, \
                     Codex and Antigravity files on this computer and never changes them.",
                )
                .size(12.5)
                .color(theme.muted),
            )
            .wrap(),
        );

        // ---- start over
        group(ui, theme, "Start over");
        row(ui, theme, "Run setup", "The first-run screen: which AI tools to track, and the assistant's provider and key.", |ui| {
            if ui.button("Run setup").clicked() {
                self.setup = Some(Default::default());
                self.settings_open = false;
            }
        });
        let confirm = &mut self.settings.confirm_reset;
        row(ui, theme, "Reset settings", "Every setting goes back to its default. Your launchers, API keys and History stay.", |ui| {
            if *confirm {
                // Right to left: reads "Reset everything?  Cancel  Reset".
                if ui.button(RichText::new("Reset").color(c32(theme.palette[1]))).clicked() {
                    *reset = true;
                    *confirm = false;
                }
                if ui.button("Cancel").clicked() {
                    *confirm = false;
                }
                ui.label(RichText::new("Reset everything?").size(12.0).color(theme.muted));
            } else if ui.button(RichText::new("Reset to defaults").color(c32(theme.palette[1]))).clicked() {
                *confirm = true;
            }
        });

        // ---- credits
        group(ui, theme, "Built with");
        ui.add_space(10.0);
        egui::Grid::new("s-term-about-credits").num_columns(2).spacing(vec2(24.0, 8.0)).show(ui, |ui| {
            for (name, what) in CREDITS {
                ui.label(RichText::new(*name).size(12.5).color(theme.text));
                ui.label(RichText::new(*what).size(12.0).color(theme.muted));
                ui.end_row();
            }
        });
    }
}
