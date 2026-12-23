//! What the window's frame asks for and how it is carried out (`Act`, `apply_acts`), the names a tab goes by, and the
//! frameless window's edge: resizing from it, its corners and its hairline. The roster and the stage head draw the
//! clicks (`roster.rs`, `stage.rs`); their containers are in `regions.rs`.

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, Sense, Stroke};

use super::closing::What;
use super::STerm;
use crate::icons::{self, Icon};
use crate::sidebar::Tab as View;
use crate::theme::c32;

pub(super) use s_style::chrome::resize_cursor;

/// What a click in the roster or the stage head asks for; `apply_acts` carries it out.
pub(super) enum Act {
    Settings,
    Ask,
    NewTab,
    NewBranch,
    Select(usize),
    CloseTab(usize),
    CloseOtherTabs(usize),
    DuplicateTab(usize),
    StartRename(usize),
    /// One pane of a split tab.
    RenamePane(crate::pane::PaneId),
    MoveTab(usize, usize),
    View(View),
    /// Show a pane (and its tab): in this window (None) or in another S-term window (its pid).
    Go(Option<u32>, crate::pane::PaneId),
    /// Answer the question an agent in this window waits on with this option of its menu.
    Answer(crate::pane::PaneId, crate::ctl::Menu, usize),
    ClosePane(crate::pane::PaneId),
    /// A session in this folder, in a tab of its own.
    OpenAt(std::path::PathBuf),
    /// Review of the project there, whichever pane has the keyboard.
    ReviewOf(std::path::PathBuf),
}

pub(super) use s_style::brand::{badge as ask_badge, paint_glyph, paint_logo};

/// The colour of an attention mark: amber when a program waits for the user, red for a failure, green
/// for something finished, the accent for a bell.
pub(super) fn attention_color(att: &crate::pane::Attention, theme: &crate::theme::Theme) -> Color32 {
    match att {
        crate::pane::Attention::Bell => theme.accent,
        a if a.waits() => c32(theme.palette[3]),
        a if a.is_error() => c32(theme.palette[1]),
        _ => c32(theme.palette[2]),
    }
}

/// Tab label: the shell title without its `user@host:` prefix (`scorpius@fedora:~/s-term` → `~/s-term`).
pub(super) fn tab_title(title: &str) -> &str {
    // Claude Code starts its title with "✳ " while idle and a Braille spinner while it works; the
    // tab and pane show its icon instead.
    let title = match title.chars().next() {
        Some(c) if c == '✳' || ('\u{2800}'..='\u{28FF}').contains(&c) => title[c.len_utf8()..].trim_start(),
        _ => title,
    };
    match title.split_once(':') {
        Some((who, rest)) if !rest.is_empty() && who.contains('@') && !who.contains(char::is_whitespace) => rest,
        _ => title,
    }
}

/// An offer at the bottom of the terminal area: what is on offer, the button that takes it, and an x.
pub(super) struct Offer<'a> {
    pub id: &'a str,
    pub icon: Icon,
    pub tint: Color32,
    pub title: &'a str,
    pub detail: &'a str,
    pub button: &'a str,
    pub tip: &'a str,
    /// What the x means.
    pub no: &'a str,
}

impl Offer<'_> {
    /// Shows it over `area`; returns whether it was taken, and whether it was sent away.
    pub fn show(&self, ctx: &egui::Context, theme: &crate::theme::Theme, area: Rect) -> (bool, bool) {
        let (mut yes, mut no) = (false, false);
        egui::Area::new(Id::new(self.id)).order(egui::Order::Foreground).pivot(Align2::CENTER_BOTTOM).fixed_pos(pos2(area.center().x, area.max.y - 18.0)).show(ctx, |ui| {
            crate::glass::frame(ui, theme, 16.0, theme.elevated, crate::glass::Lift::High, egui::Margin { left: 14.0, right: 10.0, top: 10.0, bottom: 10.0 }, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 15.0, self.tint.gamma_multiply(0.16));
                    icons::draw(ui.painter(), self.icon, icons::center_rect(r.center(), 15.0), self.tint);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        let title = s_style::chrome::elide_title(ui.painter(), self.title, &FontId::proportional(13.0), 300.0);
                        ui.label(egui::RichText::new(title).size(13.0).strong().color(theme.text));
                        ui.label(egui::RichText::new(self.detail).size(11.0).color(theme.muted));
                    });
                    ui.add_space(10.0);
                    yes = ui.add(egui::Button::new(egui::RichText::new(self.button).color(theme.bar)).fill(theme.accent).sense(super::CLICK)).on_hover_text(self.tip).clicked();
                    no = icons::button(ui, Icon::Close, 22.0, theme.muted, theme.header, false, Id::new((self.id, "x"))).on_hover_text(self.no).clicked();
                });
            });
        });
        (yes, no)
    }
}

#[cfg(test)]
mod tests {
    use super::tab_title;
    use s_style::tabs::drop_slot;

    #[test]
    fn dragged_tab_slot() {
        let widths = [200.0, 130.0, 240.0, 64.0];
        let left = |w: &[f32], i: usize| w[..i].iter().map(|w| w + 4.0).sum::<f32>();
        for from in 0..4 {
            // A tab that hasn't moved keeps its slot, and the strip's ends are in reach.
            assert_eq!(drop_slot(&widths, 4.0, from, left(&widths, from)), from);
            assert_eq!(drop_slot(&widths, 4.0, from, 0.0), 0);
            assert_eq!(drop_slot(&widths, 4.0, from, left(&widths, 4) - 4.0 - widths[from]), 3);
            // With the pointer held still, the slot it moves to is where it stays.
            for x in 0..640 {
                let to = drop_slot(&widths, 4.0, from, x as f32);
                let mut moved = widths.to_vec();
                let w = moved.remove(from);
                moved.insert(to, w);
                assert_eq!(drop_slot(&moved, 4.0, to, x as f32), to);
            }
        }
    }

    #[test]
    fn strips_user_host() {
        assert_eq!(tab_title("scorpius@fedora:~/s-term"), "~/s-term");
        assert_eq!(tab_title("scorpius@fedora:~"), "~");
        assert_eq!(tab_title("vim: notes.md"), "vim: notes.md");
        assert_eq!(tab_title("claude"), "claude");
        assert_eq!(tab_title("✳ Running the project"), "Running the project");
        assert_eq!(tab_title("⠂ Running the project"), "Running the project");
        assert_eq!(tab_title("ssh me@box: uptime"), "ssh me@box: uptime");
    }
}

impl STerm {
    pub(super) fn apply_acts(&mut self, acts: Vec<Act>) {
        for a in acts {
            // What is asked for shows, so Settings gives its place back (an answer to an agent takes none).
            if self.settings_open && !matches!(a, Act::Settings | Act::View(_) | Act::Answer(..) | Act::MoveTab(..)) {
                self.settings_open = false;
            }
            match a {
                Act::Settings => self.settings_open = !self.settings_open,
                Act::Ask => {
                    if self.palette.open {
                        self.palette.open = false;
                    } else if self.ask.history.is_empty() && !self.ask.busy() {
                        self.open_finder();
                    } else {
                        self.palette.open_ask();
                        self.ask.focus_input = true;
                    }
                }
                Act::NewTab => self.new_tab(),
                Act::NewBranch => {
                    self.sidebar.back_to(self.focused_cwd());
                    self.new_branch(None);
                }
                Act::Select(i) => self.active = i.min(self.tabs.len().saturating_sub(1)),
                Act::CloseTab(i) => {
                    let ids = self.tabs.get(i).map(|t| t.id).into_iter().collect();
                    self.ask_close(What::Tabs(ids));
                }
                Act::CloseOtherTabs(keep) => {
                    let ids = self.tabs.iter().enumerate().rev().filter(|(j, _)| *j != keep).map(|(_, t)| t.id).collect();
                    self.ask_close(What::Tabs(ids));
                }
                Act::DuplicateTab(i) => {
                    let cwd = self.tabs.get(i).and_then(|t| self.panes.get(&t.focus)).and_then(|p| p.cwd());
                    self.open_tab_at(cwd);
                }
                Act::StartRename(i) => {
                    // The field starts from the name its row shows.
                    let cur = self.tabs.get(i).and_then(|t| t.custom_title.clone()).unwrap_or_else(|| self.tabs.get(i).and_then(|t| self.idents.by_pane.get(&t.focus)).map(|w| w.name.clone()).unwrap_or_default());
                    (self.renaming_tab, self.renaming_pane) = (Some((i, cur, true)), None);
                }
                Act::RenamePane(id) => {
                    if let Some(i) = self.tabs.iter().position(|t| t.root.contains(id)) {
                        let cur = self.idents.by_pane.get(&id).map(|w| w.name.clone()).unwrap_or_default();
                        (self.renaming_tab, self.renaming_pane) = (Some((i, cur, true)), Some(id));
                    }
                }
                Act::MoveTab(from, to) => {
                    if from < self.tabs.len() && to < self.tabs.len() && from != to {
                        // Both follow their tab: a move alone isn't a tab switch, and a switch just before it still is.
                        let id_at = |s: &Self, i: usize| s.tabs.get(i).map(|t| t.id);
                        let (active, last) = (id_at(self, self.active), id_at(self, self.last_active));
                        let t = self.tabs.remove(from);
                        self.tabs.insert(to, t);
                        let find = |id: Option<_>| self.tabs.iter().position(|t| Some(t.id) == id);
                        (self.active, self.last_active) = (find(active).unwrap_or(0), find(last).unwrap_or(usize::MAX));
                    }
                }
                Act::View(v) => self.view(v),
                Act::Go(window, pane) => {
                    let ctx = self.ctx.clone();
                    self.run_sidebar_actions(&ctx, vec![crate::sidebar::UiAction::FocusPane(window, pane)]);
                }
                Act::Answer(pane, menu, pick) => {
                    let ctx = self.ctx.clone();
                    self.run_sidebar_actions(&ctx, vec![crate::sidebar::UiAction::Answer(pane, menu, pick)]);
                }
                Act::ClosePane(pane) => self.ask_close(What::Pane(pane)),
                Act::OpenAt(dir) => {
                    self.open_tab_at(Some(dir));
                }
                Act::ReviewOf(root) => self.review_project(root),
            }
        }
    }

    /// With no AI tool on in Settings, the AI view has nothing to show: the side panel falls back to the Explorer, staying
    /// open or closed. Called before the rail and the side panel draw, whichever of them a layout has.
    pub(super) fn ai_view_fallback(&mut self) {
        if !self.config.any_ai_tool() && self.sidebar.view() == View::Ai {
            let open = self.sidebar.open;
            self.sidebar.show_view(View::Files);
            self.sidebar.open = open;
        }
    }

    // ------------------------------------------------------------------------------ frame

    /// Resize the frameless window from its edges.
    pub(super) fn frame_resize(&mut self, ctx: &egui::Context) {
        self.frame_resizing = s_style::chrome::frame_resize(ctx, !self.config.system_titlebar);
    }

    /// Corner radius of the frameless window: rounded when floating, square when maximized or fullscreen.
    pub(super) fn window_rounding(&self, ctx: &egui::Context) -> f32 {
        s_style::chrome::window_rounding(ctx, self.config.system_titlebar)
    }

    /// The window's own edge: a hairline, no rim light (the frame is matte).
    pub(super) fn window_border(&self, ctx: &egui::Context) {
        let round = self.window_rounding(ctx);
        if round == 0.0 {
            return;
        }
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("s-term-window-edge")));
        p.rect_stroke(ctx.screen_rect().shrink(0.5), round, Stroke::new(1.0_f32, self.look.hair));
    }
}

impl STerm {
    /// A tab's name, as its group in the roster and the stage's title give it: the name the user gave it, the launcher
    /// running there, else where its focused pane works ("s-term · night"), else that pane's title. Tabs that would
    /// share a name are told apart by number ("main · night", "main · night 2").
    pub(super) fn tab_name(&self, i: usize) -> String {
        let name = self.base_tab_name(i);
        if self.tabs.get(i).is_some_and(|t| t.custom_title.is_some()) {
            return name;
        }
        let same = (0..i).filter(|&j| self.tabs[j].custom_title.is_none() && self.base_tab_name(j) == name).count();
        if same > 0 { format!("{name} {}", same + 1) } else { name }
    }

    pub(super) fn base_tab_name(&self, i: usize) -> String {
        let Some(t) = self.tabs.get(i) else { return String::new() };
        if let Some(n) = &t.custom_title {
            return n.clone();
        }
        if let Some(n) = self.launched(t.focus) {
            return n.to_string();
        }
        let who = self.idents.by_pane.get(&t.focus);
        match who.and_then(|w| w.project.clone()) {
            Some(p) => match who.and_then(|w| w.branch.as_deref()) {
                Some(b) => format!("{p} · {b}"),
                None => p,
            },
            None => who.and_then(|w| w.place.clone()).unwrap_or_default(),
        }
    }
}
