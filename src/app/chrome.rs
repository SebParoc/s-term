//! Window chrome: custom title bar (tabs + window controls), activity rail, status bar,
//! and edge resizing for the frameless window.

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect};

use super::{STerm, CLICK};
use crate::glass::{self, Lift};
use crate::icons::{self, Icon};
use crate::sidebar::Tab as View;
use crate::theme::{c32, lerp_color};
use crate::usage_ui;

pub use s_style::chrome::TITLE_H;
use s_style::chrome::{status_item, RAIL_W, STATUS_H};
use s_style::shell::{self, Badge, RailItem};
use s_style::tabs::{self, Tab};
pub(super) use s_style::chrome::resize_cursor;

enum Act {
    Settings,
    Ask,
    NewTab,
    Select(usize),
    CloseTab(usize),
    CloseOtherTabs(usize),
    DuplicateTab(usize),
    StartRename(usize),
    MoveTab(usize, usize),
    View(View),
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
    fn apply_acts(&mut self, acts: Vec<Act>) {
        for a in acts {
            match a {
                Act::Settings => self.settings_open = !self.settings_open,
                Act::Ask => {
                    if self.palette.open {
                        self.palette.open = false;
                    } else if self.ask.history.is_empty() && !self.ask.busy() {
                        self.palette.open_commands();
                        self.palette.ask_first = self.ask.has_key(self.config.ai_provider);
                    } else {
                        self.palette.open_ask();
                        self.ask.focus_input = true;
                    }
                }
                Act::NewTab => self.new_tab(),
                Act::Select(i) => self.active = i.min(self.tabs.len().saturating_sub(1)),
                Act::CloseTab(i) => self.close_tab(i),
                Act::CloseOtherTabs(keep) => {
                    for j in (0..self.tabs.len()).rev() {
                        if j != keep {
                            self.close_tab(j);
                        }
                    }
                }
                Act::DuplicateTab(i) => {
                    let cwd = self.tabs.get(i).and_then(|t| self.panes.get(&t.focus)).and_then(|p| p.cwd());
                    self.open_tab_at(cwd);
                }
                Act::StartRename(i) => {
                    let cur = self
                        .tabs
                        .get(i)
                        .and_then(|t| t.custom_title.clone().or_else(|| self.panes.get(&t.focus).map(|p| tab_title(&p.title).to_string())))
                        .unwrap_or_default();
                    self.renaming_tab = Some((i, cur, true));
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
                Act::View(v) => self.sidebar.toggle_view(v),
            }
        }
    }

    // ------------------------------------------------------------------------------ title bar

    pub(super) fn title_bar(&mut self, ctx: &egui::Context) {
        let frameless = !self.config.system_titlebar;
        let resizing = self.frame_resizing;
        let mut acts = Vec::new();
        let mut plus_rect = Rect::NOTHING;
        // Tabs running a Launchpad launcher show its name.
        let launched: Vec<Option<String>> = self.tabs.iter().map(|t| self.launched(t.focus).map(String::from)).collect();
        // Each tab's agent: the most pressing state among its panes' programs (waits for you, failed,
        // finished unseen, working) and the tool of the pane it comes from, or of any agent pane there.
        let agents: Vec<(Option<crate::status::State>, Option<&'static str>)> = self
            .tabs
            .iter()
            .map(|t| {
                use crate::status::State;
                let rank = |s: Option<State>| match s {
                    Some(State::Blocked) => 4,
                    Some(State::Error) => 3,
                    Some(State::Done) => 2,
                    Some(State::Working) => 1,
                    _ => 0,
                };
                let mut ids = Vec::new();
                t.root.leaves(&mut ids);
                // The focused pane first, so that among equals its tool is the one shown.
                ids.sort_by_key(|id| *id != t.focus);
                let mut best: (Option<State>, Option<&'static str>) = (None, None);
                for p in ids.iter().filter_map(|id| self.panes.get(id)) {
                    let (state, tool) = (p.agent_state(), p.ai_tool());
                    if rank(state) > rank(best.0) {
                        best = (state, tool.or(best.1));
                    } else if best.1.is_none() {
                        best.1 = tool;
                    }
                }
                best
            })
            .collect();
        // Inactive tabs whose panes have an unseen attention event (bell, finished command, agent ready).
        let attentions: Vec<Option<crate::pane::Attention>> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if i == self.active {
                    return None;
                }
                let mut ids = Vec::new();
                t.root.leaves(&mut ids);
                ids.into_iter().find_map(|id| self.panes.get(&id).and_then(|p| p.attention.clone()))
            })
            .collect();
        let theme = &self.theme;

        egui::TopBottomPanel::top("s-term-title")
            .exact_height(TITLE_H)
            .show_separator_line(false)
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                let bar = ui.max_rect();
                // The family's frame (s_style::shell): empty band space moves / maximizes the window (added first so
                // widgets win), the logo on the left axis, the window buttons on the right one; `x` is where the
                // omnibox and the tabs must end.
                if frameless {
                    shell::title_drag(ui, bar, resizing);
                }
                let p = ui.painter().clone();
                paint_logo(&p, self.logo.id(), shell::logo_rect(bar), theme);
                let x = if frameless { shell::window_buttons(ui, theme, bar, self.config.window_buttons) } else { bar.max.x - 8.0 };

                let right = Rect::from_min_max(pos2(bar.min.x, bar.min.y), pos2(x, bar.max.y));
                let mut right_used = 0.0;
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(right), |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let start = ui.cursor().max.x;
                        // Command palette "omnibox".
                        let wide = bar.width() > 980.0;
                        let (pr, presp) = ui.allocate_exact_size(vec2(if wide { 270.0 } else { 32.0 }, 32.0), CLICK);
                        let ph = ui.ctx().animate_bool_with_time(Id::new("s-term-tb-pal"), presp.hovered() || self.palette.open, 0.12);
                        glass::paint(&p, pr, 16.0, lerp_color(theme.glass, theme.header_focused, ph), theme, Lift::Flat);
                        let can_ask = self.ask.has_key(self.config.ai_provider) || !self.ask.history.is_empty() || self.ask.busy();
                        if wide {
                            ask_badge(&p, self.logo.id(), pos2(pr.min.x + 16.0, pr.center().y), 10.0, theme);
                            // The prompt types itself in when the window opens.
                            let full = if self.ask.needs_attention() {
                                "S-term is waiting for your OK"
                            } else if self.ask.busy() {
                                "S-term is working…"
                            } else if can_ask {
                                "Ask S-term…"
                            } else {
                                "Search…"
                            };
                            let age = ui.input(|i| i.time) as f32;
                            let n = ((age - 0.25).max(0.0) / 0.026) as usize;
                            let shown: String = full.chars().take(n).collect();
                            if n <= full.chars().count() {
                                ui.ctx().request_repaint();
                            }
                            p.text(pos2(pr.min.x + 33.0, pr.center().y), Align2::LEFT_CENTER, shown, FontId::proportional(12.0), lerp_color(theme.muted, theme.text, 0.35 + 0.65 * ph));
                            icons::draw(&p, Icon::Search, icons::center_rect(pos2(pr.max.x - 17.0, pr.center().y), 13.0), theme.muted);
                        } else {
                            ask_badge(&p, self.logo.id(), pr.center(), 10.0, theme);
                        }
                        if presp.on_hover_text(if can_ask { "Ask S-term, or search commands (Ctrl+Shift+P)" } else { "Search commands and settings (Ctrl+Shift+P)" }).clicked() {
                            acts.push(Act::Ask);
                        }
                        right_used = start - ui.cursor().max.x;
                    });
                });

                // ---- tabs: s_style::tabs (sizes, the gliding pick and hover, drag to reorder, close, marks, "+")
                let area = Rect::from_min_max(pos2(shell::slot_left(bar), bar.min.y), pos2(x - right_used - 2.0 * shell::GUTTER, bar.max.y));
                let titles: Vec<String> = self
                    .tabs
                    .iter()
                    .zip(&launched)
                    .map(|(t, name)| match (&t.custom_title, name) {
                        (Some(custom), _) => custom.clone(),
                        (None, Some(name)) => name.clone(),
                        (None, None) => self.panes.get(&t.focus).map(|p| tab_title(&p.title).to_string()).unwrap_or_default(),
                    })
                    .collect();
                let panes: Vec<usize> = self
                    .tabs
                    .iter()
                    .map(|t| {
                        let mut v = Vec::new();
                        t.root.leaves(&mut v);
                        v.len()
                    })
                    .collect();
                // A tab with Claude Code, Codex or Antigravity in it (split or not) shows that tool's logo, in its own
                // colours as the pick arrives under it.
                let glyphs: Vec<_> = agents.iter().map(|&(_, tool)| move |p: &egui::Painter, at: egui::Pos2, ink: Color32, on: f32| tool.is_some_and(|t| usage_ui::tool_glyph(t, p, at, 4.6, ink, on))).collect();
                let renaming = self.renaming_tab.as_ref().map(|(ri, ..)| *ri);
                let list: Vec<Tab> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let icon = if t.broadcast {
                            Icon::Broadcast
                        } else if launched[i].is_some() {
                            Icon::Play
                        } else if panes[i] > 1 {
                            Icon::SplitRight
                        } else {
                            Icon::Terminal
                        };
                        let state = agents[i].0;
                        // A program waiting for an answer marks its tab, the active one too; otherwise inactive tabs
                        // show their unseen events.
                        let unseen = attentions[i].as_ref().map(|a| attention_color(a, theme));
                        let waits = state == Some(crate::status::State::Blocked);
                        let tab = Tab::new(Id::new(("s-term-tab", t.id)), &titles[i], icon)
                            .busy(state == Some(crate::status::State::Working))
                            .dot(if waits { Some(c32(theme.palette[3])) } else { unseen })
                            .tint(unseen)
                            .editing(renaming == Some(i));
                        if matches!(icon, Icon::Terminal | Icon::SplitRight) {
                            tab.glyph(&glyphs[i])
                        } else {
                            tab
                        }
                    })
                    .collect();
                // Something dragged over "+" (from the Explorer or the desktop): drop opens a tab there.
                let dragging = self.sidebar.dragging().is_some() || ui.input(|i| !i.raw.hovered_files.is_empty());
                let out = tabs::strip(ui, theme, Id::new("s-term-tabs"), area, &list, self.active, dragging);

                // Renaming: a text field where the title was.
                let mut rename_done: Option<Option<String>> = None;
                self.tab_typing = false;
                if let (Some(ri), Some((_, draft, focus_once))) = (renaming, self.renaming_tab.as_mut()) {
                    let er = out.titles[ri];
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(er), |ui| {
                        let edit = egui::TextEdit::singleline(draft).id(Id::new(("s-term-tab-rename", ri))).frame(false).font(FontId::proportional(12.5)).text_color(theme.pick_ink).desired_width(er.width());
                        let eresp = ui.add(edit);
                        if std::mem::take(focus_once) {
                            eresp.request_focus();
                            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), eresp.id) {
                                let end = draft.chars().count();
                                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(end))));
                                st.store(ui.ctx(), eresp.id);
                            }
                        }
                        let (enter, esc) = ui.input(|inp| (inp.key_pressed(egui::Key::Enter), inp.key_pressed(egui::Key::Escape)));
                        self.tab_typing = ui.memory(|m| m.has_focus(eresp.id));
                        if esc {
                            rename_done = Some(None);
                        } else if eresp.lost_focus() || enter {
                            rename_done = Some(Some(draft.trim().to_string()));
                        }
                    });
                }
                let tab_count = self.tabs.len();
                for (i, resp) in out.tabs.iter().enumerate().filter(|(i, _)| renaming != Some(*i)) {
                    let n = panes[i];
                    let tip = match &attentions[i] {
                        Some(att) => format!("{}  ·  {n} pane{}  ·  {}  ·  Double-click to rename", titles[i], if n == 1 { "" } else { "s" }, att.label()),
                        None => format!("{}  ·  {n} pane{}  ·  Double-click to rename", titles[i], if n == 1 { "" } else { "s" }),
                    };
                    resp.clone().on_hover_text(tip).context_menu(|ui| {
                        if ui.button("Rename tab…").clicked() {
                            acts.push(Act::Select(i));
                            acts.push(Act::StartRename(i));
                            ui.close_menu();
                        }
                        if ui.button("Duplicate tab").clicked() {
                            acts.push(Act::DuplicateTab(i));
                            ui.close_menu();
                        }
                        if tab_count > 1 && ui.button("Close other tabs").clicked() {
                            acts.push(Act::CloseOtherTabs(i));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Close tab").clicked() {
                            acts.push(Act::CloseTab(i));
                            ui.close_menu();
                        }
                    });
                }
                if let Some(i) = out.close {
                    acts.push(Act::CloseTab(i));
                } else if let Some(i) = out.rename {
                    acts.push(Act::Select(i));
                    acts.push(Act::StartRename(i));
                } else if let Some(i) = out.select {
                    acts.push(Act::Select(i));
                }
                if let Some((from, to)) = out.moved {
                    acts.push(Act::MoveTab(from, to));
                }
                if let Some(res) = rename_done {
                    if let Some((ri, ..)) = self.renaming_tab.take() {
                        if let (Some(name), Some(t)) = (res, self.tabs.get_mut(ri)) {
                            t.custom_title = (!name.is_empty()).then_some(name);
                        }
                    }
                    self.tab_typing = false;
                }
                plus_rect = out.plus.rect;
                let tip = if dragging { "Drop to open a new tab here" } else { "New tab (Ctrl+Shift+T)" };
                let _ = out.plus.on_hover_text(tip);
                if out.new_tab {
                    acts.push(Act::NewTab);
                }
            });
        self.plus_rect = plus_rect;
        self.apply_acts(acts);
    }

    // ------------------------------------------------------------------------------ rail

    pub(super) fn rail(&mut self, ctx: &egui::Context) {
        let theme = &self.theme;
        let mut acts = Vec::new();
        let changes = self.sidebar.snapshot().and_then(|s| s.git.as_ref().map(|g| g.changes.len())).unwrap_or(0);
        let usage = self.sidebar.usage.snapshot();
        // With no AI tools tracked, the AI usage view has nothing to show.
        let ai_tools = self.config.any_ai_tool();
        let launching = self.any_launch_busy();
        // Agents that need the user, in any window, of the tools the AI view lists: its Needs you group (those
        // waiting, and failures not looked at yet).
        let shown = |t: &str| match t {
            "claude" => self.config.show_claude,
            "codex" => self.config.show_codex,
            _ => self.config.show_antigravity,
        };
        let needs = |a: &crate::usage_ui::AgentPane| match a.state {
            Some(crate::status::State::Blocked) => true,
            Some(crate::status::State::Error) => a.unseen,
            _ => false,
        };
        let waiting = self.sidebar.agents.iter().filter(|a| needs(a) && shown(a.tool)).count();
        if !ai_tools && self.sidebar.view() == View::Ai {
            let open = self.sidebar.open;
            self.sidebar.show_view(View::Files);
            self.sidebar.open = open;
        }
        egui::SidePanel::left("s-term-rail")
            .exact_width(RAIL_W)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                let views: Vec<_> = [
                    (View::Files, Icon::Files, "Explorer"),
                    (View::Changes, Icon::Git, "Source control"),
                    (View::Launch, Icon::Play, "Launchpad"),
                    (View::History, Icon::History, "History (Ctrl+Shift+H)"),
                    (View::Ai, Icon::Sparkle, "AI usage"),
                ]
                .into_iter()
                .filter(|(v, ..)| *v != View::Ai || ai_tools)
                .collect();
                // The AI view's badge: how many agents wait for the user, in amber, the colour of waiting
                // everywhere; else the context used by the Claude running here, green, amber or red.
                let ai_tip = format!("AI usage: {waiting} agent{} need{} you", if waiting == 1 { "" } else { "s" }, if waiting == 1 { "s" } else { "" });
                let context = usage
                    .as_ref()
                    .filter(|u| u.claude.running)
                    .and_then(|u| u.claude.live.as_ref())
                    .filter(|l| l.here)
                    .and_then(|l| l.context_pct.or_else(|| l.context_size.map(|s| l.context_tokens as f32 / s as f32 * 100.0)));
                let top: Vec<RailItem> = views
                    .iter()
                    .map(|&(view, icon, label)| {
                        let item = RailItem::new(icon, label);
                        match view {
                            View::Changes if changes > 0 => item.badge(Badge::Count(changes as u32)),
                            View::Launch if launching => item.badge(Badge::Dot).tone(theme.tone.good),
                            View::Ai if waiting > 0 => item.badge(Badge::Count(waiting as u32)).tone(theme.tone.warning).tip(&ai_tip),
                            View::Ai => match context {
                                Some(pct) => item.badge(Badge::Dot).tone(if pct >= 75.0 { theme.tone.bad } else if pct >= 50.0 { theme.tone.warning } else { theme.tone.good }),
                                None => item,
                            },
                            _ => item,
                        }
                    })
                    .collect();
                let open = views.iter().position(|(v, ..)| self.sidebar.open && self.sidebar.view() == *v);
                let settings = [RailItem::new(Icon::Gear, "Settings (Ctrl+,)").on(self.settings_open)];
                match shell::rail(ui, theme, Id::new("s-term-rail"), ui.max_rect(), &top, &settings, open) {
                    Some(i) if i < views.len() => acts.push(Act::View(views[i].0)),
                    Some(_) => acts.push(Act::Settings),
                    None => {}
                }
            });
        self.apply_acts(acts);
    }

    // ------------------------------------------------------------------------------ status bar

    pub(super) fn status_bar(&mut self, ctx: &egui::Context) {
        let theme = &self.theme;
        let snap = self.sidebar.snapshot();
        let usage = self.sidebar.usage.snapshot();
        let cfg = self.config.clone();
        let mut acts = Vec::new();
        let (panes, broadcast, grid) = match self.tab() {
            Some(t) => {
                let mut v = Vec::new();
                t.root.leaves(&mut v);
                (v.len(), t.broadcast, self.panes.get(&t.focus).map(|p| (p.size.cols, p.size.rows)))
            }
            None => (0, false, None),
        };
        // The AI CLI in the focused pane, so the meter follows the tool running there.
        let fg = self.tab().and_then(|t| self.panes.get(&t.focus)).and_then(|p| p.ai_tool());
        egui::TopBottomPanel::bottom("s-term-status")
            .exact_height(STATUS_H)
            .show_separator_line(false)
            .frame(egui::Frame::none().inner_margin(shell::status_margin()))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if let Some(s) = &snap {
                        if let Some(g) = &s.git {
                            // Long branch names are shortened here; the full name is in the tooltip.
                            let short: String = if g.branch.chars().count() > 32 { g.branch.chars().take(31).chain(['…']).collect() } else { g.branch.clone() };
                            if status_item(ui, theme, Some(Icon::Git), &short, theme.accent2, Id::new("s-term-st-branch")).on_hover_text(format!("{}  ·  Source control", g.branch)).clicked() {
                                acts.push(Act::View(View::Changes));
                            }
                            let n = g.changes.len();
                            let (t, c) = if n == 0 { ("✓ clean".to_string(), c32(theme.palette[2])) } else { (format!("● {n} changed"), c32(theme.palette[3])) };
                            if status_item(ui, theme, None, &t, c, Id::new("s-term-st-changes")).clicked() {
                                acts.push(Act::View(View::Changes));
                            }
                        }
                        let home = std::env::var("HOME").unwrap_or_default();
                        let mut d = s.dir.to_string_lossy().into_owned();
                        if !home.is_empty() && d.starts_with(&home) {
                            d = format!("~{}", &d[home.len()..]);
                        }
                        // Deep paths keep only their last two folders so they don't run into the right side.
                        let parts: Vec<&str> = d.split('/').filter(|p| !p.is_empty()).collect();
                        let short = if d.chars().count() > 32 && parts.len() > 2 { format!("…/{}", parts[parts.len() - 2..].join("/")) } else { d.clone() };
                        if status_item(ui, theme, Some(Icon::Folder), &short, theme.muted, Id::new("s-term-st-dir")).on_hover_text(format!("{d}  ·  Explorer")).clicked() {
                            acts.push(Act::View(View::Files));
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let font = format!("{}px", self.config.font_size);
                        let theme_name = crate::theme::PRESETS.iter().find(|(id, _)| *id == theme.id).map_or("", |(_, n)| *n);
                        if status_item(ui, theme, Some(Icon::Palette), &format!("{theme_name} · {font}"), theme.muted, Id::new("s-term-st-theme")).on_hover_text("Appearance settings").clicked() {
                            acts.push(Act::Settings);
                        }
                        if let Some((c, rws)) = grid {
                            status_item(ui, theme, None, &format!("{c}×{rws}"), theme.muted, Id::new("s-term-st-grid"));
                        }
                        status_item(ui, theme, Some(Icon::SplitRight), &format!("{panes}"), theme.muted, Id::new("s-term-st-panes")).on_hover_text("Panes in this tab");
                        if broadcast {
                            status_item(ui, theme, Some(Icon::Broadcast), "broadcasting", theme.accent2, Id::new("s-term-st-bc"));
                        }
                        if let Some(u) = &usage {
                            if usage_ui::status_meter(ui, theme, u, &cfg, fg, STATUS_H - 6.0).is_some_and(|r| r.clicked()) {
                                acts.push(Act::View(View::Ai));
                            }
                        }
                    });
                });
            });
        self.apply_acts(acts);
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

    /// The window's own edge: a hairline rim with soft light along the top, like the other glass.
    pub(super) fn window_border(&self, ctx: &egui::Context) {
        s_style::chrome::window_border(ctx, &self.theme, self.window_rounding(ctx));
    }
}

