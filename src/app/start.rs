//! What a new pane offers until something is typed into it: an agent to start here, conversations to go on with, the
//! folders worked in lately and the launchers. Every row only types what one would type oneself (`cd …`, `claude --resume
//! …`), so what it did is in view. Off with `Config::start_page`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Id, Pos2, Rect, Sense, Stroke};

use super::blocks::Place;
use super::look::{self, Look, W};
use super::{STerm, CLICK};
use crate::history::{self as hist, Entry, Kind};
use crate::icons::{self, Icon};
use crate::pane::PaneId;

#[derive(Clone, PartialEq, Debug)]
pub(super) enum StartAct {
    /// Type this line and run it.
    Run(String),
    Launcher(u64),
    /// Opened again from the History, when it isn't one pane's conversation.
    Reopen(u64),
    /// Don't show this in new panes.
    Never,
}

struct Row {
    tool: Option<&'static str>,
    icon: Icon,
    label: String,
    detail: String,
    tip: String,
    act: StartAct,
}

/// What there is to offer, read again every second while a new pane shows it.
#[derive(Default)]
pub(super) struct Start {
    /// Programs of the agents that are installed, and their names.
    agents: Vec<(&'static str, &'static str)>,
    talks: Vec<Row>,
    folders: Vec<Row>,
    launchers: Vec<Row>,
    read: Option<Instant>,
}

const ROW: f32 = 28.0;
const READ_EVERY: Duration = Duration::from_secs(1);

/// The line that goes on with `e`'s conversation from any folder, when it is a single pane's.
fn resume(e: &Entry) -> Option<String> {
    let [p] = e.panes()[..] else { return None };
    p.agent.as_ref()?;
    let (line, _) = hist::restore_line(p).filter(|l| l.1)?;
    Some(match p.cwd.as_ref().filter(|d| d.is_dir()) {
        Some(d) => format!("cd {} && {line}", crate::sidebar::quote(&d.to_string_lossy())),
        None => line,
    })
}

/// A session's two parts: the folders its panes were in, then how many tabs it had and when it closed.
fn session_words(e: &Entry, ago: &str) -> (String, String) {
    (e.describe().1, format!("{} · {ago}", hist::plural(e.tabs.len(), "tab")))
}

impl STerm {
    /// Reads what there is to offer, if it hasn't been lately.
    pub(super) fn read_start(&mut self) {
        if self.start.read.is_some_and(|t| t.elapsed() < READ_EVERY) {
            return;
        }
        // Started from the desktop, S-term may not have the shell's PATH: a tool that was used here counts too.
        let paths: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        let (claude, codex, agy) = super::setup::installed();
        let c = &self.config;
        let agents = [(c.show_claude, claude, "claude", "Claude Code"), (c.show_codex, codex, "codex", "Codex"), (c.show_antigravity, agy, "agy", "Antigravity")];
        let mut start = Start { read: Some(Instant::now()), ..Default::default() };
        start.agents = agents.into_iter().filter(|a| a.0 && (a.1 || paths.iter().any(|d| d.join(a.2).is_file()))).map(|a| (a.2, a.3)).collect();
        for e in self.hist.store.entries.iter() {
            let (label, detail) = e.describe();
            let ago = match hist::ago(e.closed) {
                now if now == "now" => "just now".to_string(),
                t => format!("{t} ago"),
            };
            if let Some(line) = resume(e) {
                let tool = e.panes()[0].agent.as_ref().map(|a| a.kind.id());
                start.talks.push(Row { tool, icon: Icon::History, label, detail: ago, tip: format!("{detail}\n{line}"), act: StartAct::Run(line) });
            } else if e.kind == Kind::Session {
                // Its folders name it, as they do in the History panel; how much it was comes after.
                let (label, detail) = session_words(e, &ago);
                start.talks.push(Row { tool: None, icon: Icon::History, tip: format!("{label}\nOpens its tabs again"), label, detail, act: StartAct::Reopen(e.id) });
            }
            if start.talks.len() >= 5 {
                break;
            }
        }
        start.folders = self.recent_folders().into_iter().take(5).map(|d| {
            let line = format!("cd {}", crate::sidebar::quote(&d.to_string_lossy()));
            let place = super::branches::tilde(&d);
            let (up, name) = place.rsplit_once('/').unwrap_or(("", &place));
            Row { tool: None, icon: Icon::Folder, label: name.to_string(), detail: up.to_string(), tip: line.clone(), act: StartAct::Run(line) }
        }).collect();
        // (One whose folder is gone can't do what it was made for; the Launchpad says so.)
        start.launchers = c.launchers.iter().filter(|l| crate::launchpad::expand(&l.dir).is_none_or(|d| d.is_dir())).take(4).map(|l| Row { tool: None, icon: Icon::PlaySolid, label: l.name.clone(), detail: String::new(), tip: l.commands.join("\n"), act: StartAct::Launcher(l.id) }).collect();
        self.start = start;
    }

    pub(super) fn start_act(&mut self, pane: PaneId, act: StartAct) {
        match act {
            StartAct::Run(line) => {
                if let Some(p) = self.panes.get(&pane).filter(|p| p.at_empty_prompt()) {
                    p.write(format!("{}\r", line.chars().filter(|c| !c.is_control()).collect::<String>()).into_bytes());
                }
                self.hist.typed();
            }
            StartAct::Launcher(id) => self.launch_op(id, crate::launchpad::Op::Run),
            StartAct::Reopen(id) => self.history_op(id, hist::Op::Restore),
            StartAct::Never => {
                self.config.start_page = false;
                self.zoom_hud = Some(("Off: Settings → Appearance has it".into(), Instant::now()));
            }
        }
    }
}

/// One row in `r`. Only its icon and words are clickable, with a little room around them: the rest of the pane is for giving
/// it the keyboard. With `sense` a hover (the pane doesn't have the keyboard yet), the click goes through to the pane.
fn row(ui: &egui::Ui, look: &Look, r: Rect, w: &Row, id: Id, sense: Sense) -> bool {
    let wide = |s: &str, font: egui::FontId| ui.painter().layout_no_wrap(s.to_string(), font, look.ink1).size().x;
    let dw = if w.detail.is_empty() { 0.0 } else { (wide(&w.detail, look::ui(12.0, W::Regular)) + 10.0).min(r.width() * 0.45) };
    let r = r.with_max_x((r.min.x + 34.0 + wide(&w.label, look::ui(13.0, W::Medium)) + dw + 12.0).min(r.max.x));
    let resp = ui.interact(r, id, sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &w.label));
    let t = ui.ctx().animate_bool_with_time(id, resp.hovered() && sense.click, 0.08);
    let p = ui.painter();
    if t > 0.0 {
        p.rect_filled(r, 7.0, look.raised2.gamma_multiply(t));
    }
    let c = pos2(r.min.x + 16.0, r.center().y);
    match w.tool {
        Some(tool) => drop(crate::usage_ui::tool_glyph(tool, p, c, 6.0, look.ink2, 1.0)),
        None => icons::draw(p, w.icon, icons::center_rect(c, 13.0), crate::theme::lerp_color(look.ink3, look.ink1, t)),
    }
    let x = r.min.x + 34.0;
    let l = look::text_cut(p, pos2(x, r.center().y), &w.label, look::ui(13.0, W::Medium), crate::theme::lerp_color(look.ink2, look.ink1, t), r.max.x - 8.0 - x - dw);
    look::text_cut(p, pos2(l.max.x + 10.0, r.center().y), &w.detail, look::ui(12.0, W::Regular), look.ink3, r.max.x - 8.0 - l.max.x - 10.0);
    if resp.hovered() && sense.click {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(&w.tip).clicked()
}

/// Draws the offers in the pane at `at`, from `top` (under its prompt) down; only what there is room for. Returns what was
/// clicked: nothing unless the pane is `focused`, as the first click in another pane only gives it the keyboard.
pub(super) fn paint(ui: &mut egui::Ui, look: &Look, at: &Place, top: f32, keys: Option<&str>, start: &Start, focused: bool) -> Option<StartAct> {
    let sense = if focused { CLICK } else { Sense::hover() };
    let room = Rect::from_min_max(pos2(at.origin.x - 4.0, top), pos2(at.body.max.x - 16.0, at.body.max.y - 16.0));
    if room.width() < 300.0 || room.height() < 120.0 || (start.agents.is_empty() && start.talks.is_empty() && start.folders.is_empty() && start.launchers.is_empty()) {
        return None;
    }
    // In by a fade once the pane has stood empty for a moment, so that a tab that is typed into at once shows nothing.
    let id = Id::new(("s-term-start", at.id));
    let now = ui.input(|i| i.time);
    let since = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || now));
    let t = ((now - since) as f32 - 0.25) / 0.2;
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    if t <= 0.0 {
        return None;
    }
    let opacity = ui.opacity();
    ui.multiply_opacity(t.min(1.0));
    let mut act = None;
    let wide = room.width().min(760.0);
    let two = wide >= 560.0;
    let col = if two { (wide - 24.0) / 2.0 } else { wide };
    let mut y = room.min.y;

    // ---- an agent, here
    let mut x = room.min.x;
    if !start.agents.is_empty() {
        look::overline(ui.painter(), pos2(x + 8.0, y + 8.0), "Start here", look.ink3, col);
        y += 24.0;
    }
    for (bin, name) in &start.agents {
        let w = ui.painter().layout_no_wrap(name.to_string(), look::ui(13.0, W::Medium), look.ink1).size().x + 50.0;
        if x + w > room.max.x {
            break;
        }
        let r = Rect::from_min_size(pos2(x, y), vec2(w, 34.0));
        let bid = id.with(("agent", *bin));
        let resp = ui.interact(r, bid, sense);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, *name));
        let hot = ui.ctx().animate_bool_with_time(bid, resp.hovered() && focused, 0.08);
        ui.painter().rect(r, 9.0, crate::theme::lerp_color(look.raised, look.raised2, hot), Stroke::new(1.0_f32, look.line));
        crate::usage_ui::tool_glyph(bin, ui.painter(), pos2(r.min.x + 20.0, r.center().y), 6.0, look.ink2, 1.0);
        ui.painter().text(pos2(r.min.x + 38.0, r.center().y), Align2::LEFT_CENTER, name, look::ui(13.0, W::Medium), crate::theme::lerp_color(look.ink2, look.ink1, hot));
        if resp.hovered() && focused {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.on_hover_text(format!("Start {name} in this folder")).clicked() {
            act = Some(StartAct::Run(bin.to_string()));
        }
        x = r.max.x + 8.0;
    }
    if !start.agents.is_empty() {
        y += 34.0 + 18.0;
    }

    // ---- the lists: side by side where there is room
    let mut list = |ui: &egui::Ui, min: Pos2, title: &str, rows: &[Row]| -> f32 {
        let fit = ((room.max.y - min.y - 22.0 - 26.0) / ROW).floor().max(0.0) as usize;
        if rows.is_empty() || fit == 0 {
            return min.y;
        }
        look::overline(ui.painter(), pos2(min.x + 8.0, min.y + 8.0), title, look.ink3, col);
        let mut y = min.y + 22.0;
        for (i, r) in rows.iter().take(fit).enumerate() {
            if row(ui, look, Rect::from_min_size(pos2(min.x, y), vec2(col, ROW)), r, id.with((title, i)), sense) {
                act = Some(r.act.clone());
            }
            y += ROW;
        }
        y + 14.0
    };
    let left = list(ui, pos2(room.min.x, y), "Go on with", &start.talks);
    let (x2, y2) = if two && left > y { (room.min.x + col + 24.0, y) } else { (room.min.x, left) };
    let right = list(ui, pos2(x2, y2), "Folders", &start.folders);
    let right = list(ui, pos2(x2, right), "Launchers", &start.launchers);
    y = left.max(right);

    // ---- the foot
    if y + 16.0 <= room.max.y {
        let p = ui.painter();
        let says = keys.map_or("Just type to start".to_string(), |k| format!("Just type to start, or {k} to find anything"));
        let r = look::text_cut(p, pos2(room.min.x + 8.0, y + 6.0), &says, look::ui(12.0, W::Regular), look.ink3, room.width() - 90.0);
        let hide = Rect::from_min_size(pos2(r.max.x + 12.0, y - 4.0), vec2(34.0, 20.0));
        let resp = ui.interact(hide, id.with("hide"), sense);
        p.text(hide.center(), Align2::CENTER_CENTER, "Hide", look::ui(12.0, W::Medium), if resp.hovered() && focused { look.ink1 } else { look.ink3 });
        if resp.on_hover_cursor(if focused { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Text }).on_hover_text("Don't show this in new panes").clicked() {
            act = Some(StartAct::Never);
        }
    }
    ui.set_opacity(opacity);
    act
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Agent, AgentKind, Layout, PaneRec, TabRec};

    fn entry(cwd: &str, agent: Option<&str>) -> Entry {
        let agent = agent.map(|s| Agent { kind: AgentKind::Claude, session: s.into() });
        let command = if agent.is_some() { vec!["claude".into()] } else { vec!["vim".into(), "a b".into()] };
        Entry { tabs: vec![TabRec { layout: Layout::Pane(PaneRec { cwd: Some(cwd.into()), agent, command, ..Default::default() }), focus: 0 }], ..Default::default() }
    }

    #[test]
    fn a_session_is_named_by_its_folders() {
        let tab = |d: &str| entry(d, None).tabs.remove(0);
        let e = Entry { kind: Kind::Session, tabs: vec![tab("/srv/tesi-attention"), tab("/srv/s-term"), tab("/srv/s-term")], ..Default::default() };
        assert_eq!(session_words(&e, "1d ago"), ("tesi-attention, s-term".into(), "3 tabs · 1d ago".into()));
    }

    /// Real egui frames: a click beside a row's words isn't the row's, and in a pane without the keyboard none is.
    #[test]
    fn only_the_words_of_a_row_react() {
        use egui::{Event, PointerButton, RawInput};
        let ctx = egui::Context::default();
        let mut fonts = s_style::fonts::definitions();
        s_style::fonts::add_weights(&mut fonts);
        ctx.set_fonts(fonts);
        let look = Look::default();
        let w = Row { tool: None, icon: Icon::PlaySolid, label: "HMI".into(), detail: String::new(), tip: "make".into(), act: StartAct::Launcher(1) };
        let r = Rect::from_min_size(pos2(10.0, 10.0), vec2(370.0, ROW));
        let mut frame = |events: Vec<Event>, sense: Sense| {
            let mut hit = false;
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))), events, ..Default::default() };
            let _ = ctx.run(input, |ctx| drop(egui::CentralPanel::default().show(ctx, |ui| hit |= row(ui, &look, r, &w, Id::new("row"), sense))));
            hit
        };
        let mut click = |x: f32, sense: Sense| {
            let pos = pos2(x, r.center().y);
            let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(vec![Event::PointerMoved(pos)], sense);
            frame(vec![button(true)], sense);
            frame(vec![button(false)], sense)
        };
        assert!(click(r.min.x + 40.0, CLICK), "on its words");
        assert!(!click(r.min.x + 300.0, CLICK), "far to the right of them");
        assert!(!click(r.min.x + 40.0, Sense::hover()), "the pane hasn't the keyboard");
    }

    #[test]
    fn a_conversation_goes_on_from_any_folder() {
        let dir = std::env::temp_dir().join(format!("s-term start {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.to_string_lossy().into_owned();
        assert_eq!(resume(&entry(&d, Some("0a1b-2c"))).unwrap(), format!("cd {} && claude --resume 0a1b-2c", crate::sidebar::quote(&d)));
        assert!(crate::sidebar::quote(&d).starts_with('\''), "a folder with a space is quoted");
        assert_eq!(resume(&entry("/no/such/folder", Some("0a1b-2c"))).unwrap(), "claude --resume 0a1b-2c");
        assert_eq!(resume(&entry(&d, None)), None, "a program isn't run again by itself");
        assert_eq!(resume(&entry(&d, Some("x; rm -rf ~"))), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
