//! First-run setup: a sentence and one button that gets to work, with the tools found here turned on. One step away, for who
//! wants it: which AI tools to track, and the provider for "Ask S-term".
//! Shown once (until `setup_done`), and again from Settings → About → Run setup.

use egui::{pos2, vec2, Id, Key, Sense};

use super::settings::row;
use s_style::form;
use s_style::tokens::role;
use s_style::widgets::Kind;
use super::{look, STerm};
use crate::config::Config;

#[derive(Default)]
pub struct Setup {
    step: usize,
    /// The tools found here were turned on.
    looked: bool,
    /// Which are here, looked up once.
    found: Option<[bool; 3]>,
}

/// The welcome, the tools, the assistant.
const STEPS: usize = 3;

impl Setup {
    /// Opens at a given step (for screenshots).
    pub fn at(step: usize) -> Self {
        Self { step: step.min(STEPS - 1), ..Default::default() }
    }
}

fn home() -> std::path::PathBuf {
    std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default()
}

fn found(dir: std::path::PathBuf) -> bool {
    dir.is_dir()
}

/// (Claude Code, Codex, Antigravity) data folders present on this machine.
fn installed() -> (bool, bool, bool) {
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| home().join(".claude"));
    let codex = std::env::var_os("CODEX_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home().join(".codex"));
    (found(claude), found(codex), found(home().join(".gemini/antigravity-cli")))
}

/// Whether Claude Code, Codex and Antigravity are on this computer: by their data, or by the program (started from the desktop,
/// S-term may not have the shell's PATH).
pub(super) fn on_this_computer() -> [bool; 3] {
    let paths: Vec<std::path::PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let runs = |bin: &str| paths.iter().any(|d| d.join(bin).is_file());
    let (claude, codex, agy) = installed();
    [claude || runs("claude"), codex || runs("codex"), agy || runs("agy")]
}

/// What the welcome says of the tools: which of them are on.
fn tools_said(on: &[&str]) -> String {
    match on {
        [] => "No AI tool was found on this computer. S-term is a terminal without one too.".into(),
        [one] => format!("{one} is on this computer, and turned on here."),
        [first @ .., last] => format!("{} and {last} are on this computer, and turned on here.", first.join(", ")),
    }
}

/// The tools that are here start out on. Only in the first setup: run again from Settings, it shows what was chosen.
fn turn_on_found(cfg: &mut Config, (claude, codex, agy): (bool, bool, bool)) {
    if !cfg.setup_done {
        cfg.show_claude |= claude;
        cfg.show_codex |= codex;
        cfg.show_antigravity |= agy;
    }
}

impl STerm {
    pub(super) fn setup_ui(&mut self, ctx: &egui::Context) {
        let Some(mut st) = self.setup.take() else { return };
        let found = st.found.get_or_insert_with(on_this_computer).to_owned();
        let [has_claude, has_codex, has_agy] = found;
        let theme = self.theme.clone();
        let screen = ctx.screen_rect();
        egui::Area::new(Id::new("s-term-setup-backdrop")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(r, 0.0, self.look.shade(150));
        });
        let width = (screen.width() - 40.0).min(560.0);
        let pos = pos2(screen.center().x - width / 2.0, (screen.center().y - 270.0).max(screen.min.y + 20.0));
        let mut done = false;
        let mut cfg = self.config.clone();
        if !std::mem::replace(&mut st.looked, true) {
            turn_on_found(&mut cfg, (has_claude, has_codex, has_agy));
        }
        egui::Area::new(Id::new("s-term-setup")).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
            crate::glass::frame(ui, &theme, 22.0, theme.panel, crate::glass::Lift::High, 26.0, |ui| {
                ui.set_width(width - 52.0);
                let title = |ui: &mut egui::Ui, s: &str| drop(ui.label(role::TITLE.rich(ui.ctx(), s).color(theme.ink.primary)));
                let small = |ui: &mut egui::Ui, s: &str| drop(ui.add(egui::Label::new(role::SMALL.rich(ui.ctx(), s).color(theme.ink.secondary)).wrap()));
                match st.step {
                    0 => {
                        let (r, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
                        ui.painter().rect_filled(r, 14.0, theme.bar);
                        super::chrome::paint_logo(ui.painter(), self.logo.id(), r.shrink(6.0), &theme);
                        ui.add_space(12.0);
                        title(ui, "Welcome to S-term");
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(role::READING.rich(ui.ctx(), "A terminal for work with AI agents. The list on the left says what each one does, and shows first the one that needs you.").color(theme.ink.primary)).wrap());
                        ui.add_space(10.0);
                        let on: Vec<&str> = [(cfg.show_claude, "Claude Code"), (cfg.show_codex, "Codex"), (cfg.show_antigravity, "Antigravity")].into_iter().zip(found).filter(|(t, here)| t.0 && *here).map(|(t, _)| t.1).collect();
                        small(ui, &tools_said(&on));
                    }
                    1 => {
                        title(ui, "Which AI tools do you use?");
                        small(ui, "S-term starts them, and shows their limits and what they cost. All of it is read on this computer.");
                        ui.add_space(6.0);
                        let here = |f: bool| if f { "Found on this computer" } else { "Not found on this computer" };
                        for (name, f, on) in [("Claude Code", has_claude, &mut cfg.show_claude), ("Codex", has_codex, &mut cfg.show_codex), ("Antigravity", has_agy, &mut cfg.show_antigravity)] {
                            row(ui, &theme, name, here(f), |ui| {
                                form::switch(ui, &theme, name, on);
                            });
                        }
                    }
                    _ => {
                        title(ui, "Ask S-term");
                        small(ui, "An assistant in the box at the top that reads your panes and runs commands for you. It needs an API key. You can do without, or add one later in Settings.");
                        ui.add_space(12.0);
                        super::ask::key_editor(ui, &theme, &mut cfg, &mut self.ask);
                        ui.add_space(4.0);
                        let said = if cfg.ai_auto_run { "It runs them right away." } else { "You approve each command first. Recommended." };
                        row(ui, &theme, "Run commands without asking", said, |ui| {
                            form::switch(ui, &theme, "Run commands without asking", &mut cfg.ai_auto_run);
                        });
                    }
                }
                ui.add_space(20.0);
                let step = st.step;
                let (label, beside) = [("Start working", "Set it up first"), ("Next", "Back"), ("Finish", "Back")][step.min(STEPS - 1)];
                // (Enter is the main button's, unless a control has the keyboard.)
                let mut go = ui.memory(|m| m.focused()).is_none() && ui.input(|i| i.key_pressed(Key::Enter));
                // (Esc on the welcome is the way to the terminal too.)
                go |= step == 0 && ui.input(|i| i.key_pressed(Key::Escape));
                let mut other = false;
                let buttons = |ui: &mut egui::Ui| {
                    go |= look::main_button(ui, &theme, label, Some("Enter"), true).clicked();
                    other = form::button(ui, &theme, Kind::Secondary, beside).clicked();
                };
                look::dialog_foot(ui, buttons, |ui| {
                    if step > 0 {
                        ui.label(role::SMALL.rich(ui.ctx(), format!("{step} of {}", STEPS - 1)).color(theme.ink.secondary));
                    }
                });
                match (go, other, step) {
                    (true, _, 1) => st.step = 2,
                    (true, ..) => done = true,
                    (_, true, 0) => st.step = 1,
                    (_, true, _) => st.step -= 1,
                    _ => {}
                }
            });
        });
        if done {
            cfg.setup_done = true;
        } else {
            self.setup = Some(st);
        }
        self.config = cfg;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_tools_start_on_and_a_choice_made_stays() {
        let mut new = Config::default();
        turn_on_found(&mut new, (true, false, true));
        assert_eq!((new.show_claude, new.show_codex, new.show_antigravity), (true, false, true));
        let mut old = Config { setup_done: true, ..Default::default() };
        turn_on_found(&mut old, (true, true, true));
        assert!(!old.show_claude && !old.show_codex && !old.show_antigravity, "turned off by the user, it stays off");
    }

    #[test]
    fn the_welcome_says_which_tools_are_on() {
        assert!(tools_said(&[]).starts_with("No AI tool"));
        assert_eq!(tools_said(&["Codex"]), "Codex is on this computer, and turned on here.");
        assert_eq!(tools_said(&["Claude Code", "Codex", "Antigravity"]), "Claude Code, Codex and Antigravity are on this computer, and turned on here.");
    }

    #[test]
    fn the_main_button_reads_in_every_theme() {
        let rgb = |c: egui::Color32| s_style::Rgb { r: c.r(), g: c.g(), b: c.b() };
        for (id, _) in crate::theme::presets() {
            let t = crate::theme::preset(id).tone.accent;
            assert!(s_style::color::contrast(rgb(t.on), rgb(t.fill)) >= 4.5, "{id}");
        }
    }
}
