//! What a pane shows of the commands run in it (`crate::commands`): a hairline above each, a mark beside it and, at its
//! right, how it ended and how long it took; under the pointer, buttons that copy or fold its output; and, scrolled
//! back, the command whose output is at the top, kept in view. Drawn over the grid by `panes.rs`; a click comes back as
//! a [`BlockAct`]. Off with `Config::command_marks`, and never over a full-screen program.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;
use egui::{pos2, vec2, Align2, Color32, FontId, Id, Pos2, Rect, Stroke, Vec2};
use std::path::{Path, PathBuf};

use super::look::{self, Look, W};
use super::{STerm, CLICK};
use crate::commands::{self, Command, Log, Marks, View};
use crate::icons::Icon;
use crate::pane::PaneId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BlockAct {
    /// Copy the command's output.
    Copy(u64),
    /// Fold it, or show it again.
    Fold(u64, bool),
    /// Scroll to the command.
    Show(u64),
    /// Type it at the prompt again.
    Again(u64),
    /// Scroll to the end.
    End,
}

/// One command on screen.
struct Strip {
    cmd: Command,
    row: usize,
    /// Something is above it, to be apart from.
    apart: bool,
    /// The column its line's text ends at.
    text_end: usize,
    /// How many lines are folded away.
    folded: Option<i32>,
    /// It printed something, and whole lines that can be folded.
    output: bool,
    lines: bool,
}

#[derive(Default)]
pub(super) struct Strips {
    list: Vec<Strip>,
    /// The command whose output the top row is in, scrolled back, and its line.
    over: Option<(Command, String)>,
    /// One of them runs: its time goes on.
    pub running: bool,
}

/// Where a pane's grid is on screen.
pub(super) struct Place {
    pub id: PaneId,
    pub origin: Pos2,
    pub cell: Vec2,
    pub body: Rect,
    pub right: f32,
    pub font: f32,
}

/// What there is to show of the commands in `view`. `agent`: an AI agent runs in front, whose screen is one command's
/// output for hours, so it isn't named at the top.
pub(super) fn strips<T>(term: &Term<T>, marks: &Marks, log: &Log, view: &View, agent: bool) -> Strips {
    let (Some(&first), Some(&last)) = (view.rows.first(), view.rows.last()) else { return Strips::default() };
    if log.last() == 0 {
        return Strips::default();
    }
    let cols = term.grid().columns();
    let folding = last - first + 1 != view.rows.len() as i32;
    let seen = if folding { marks.prompts().to_vec() } else { commands::prompts(term, first, last + 1, true) };
    let top = -(term.grid().history_size() as i32);
    let mut out = Strips::default();
    for (i, p) in seen.iter().enumerate() {
        let (Some(row), Some(cmd)) = (view.row_of(p.top), log.get(p.n)) else { continue };
        let text_end = (0..cols).rev().find(|&c| !matches!(term.grid()[Line(p.top)][Column(c)].c, ' ' | '\0')).map_or(0, |c| c + 1);
        let folded = marks.is_folded(p.n).then(|| marks.output(term, p.n)).flatten().map(|(a, b)| b - a).filter(|n| *n > 0);
        let next = seen.get(i + 1);
        let lines = folded.is_none() && p.end < last && next.is_none_or(|q| q.top > p.end + 1);
        let output = folded.is_some() || lines || next.is_some_and(|q| q.col > 0);
        out.running |= cmd.running();
        out.list.push(Strip { cmd: cmd.clone(), row, apart: row > 0 && p.top > top, text_end, folded, output, lines });
    }
    if view.offset > 0 {
        out.over = marks.at(first).filter(|p| p.top < first).and_then(|p| {
            let c = log.get(p.n).filter(|c| c.started.is_some() || c.done())?;
            let text = c.text.clone().or_else(|| commands::typed(term, &p))?;
            (!(agent && c.running())).then(|| (c.clone(), text))
        });
    }
    out
}

/// How a command ended, in words, and the ink for it: "exit 2 · 12 s"; nothing for one that took no time.
pub(super) fn verdict(look: &Look, c: &Command, always: bool) -> Option<(String, Color32)> {
    if c.running() {
        let t = c.started?.elapsed();
        return (t.as_secs() >= 2).then(|| (crate::pane::format_secs(t.as_secs()), look.ink3));
    }
    let took = c.took().filter(|t| always || t.as_millis() >= 100).map(commands::time);
    match c.code.filter(|_| c.failed()) {
        Some(code) => Some((format!("exit {code}{}", took.map(|t| format!(" · {t}")).unwrap_or_default()), look.bad)),
        None => c.ended.and(took).map(|t| (t, look.ink3)),
    }
}

/// A small word to click, its right end at `right`. Returns its rect and whether it was clicked.
pub(super) fn word(ui: &egui::Ui, look: &Look, right: Pos2, s: &str, tip: &str, id: Id) -> (Rect, bool) {
    let font = look::ui(11.5, W::Medium);
    let w = ui.painter().layout_no_wrap(s.to_string(), font.clone(), look.ink1).size().x + 14.0;
    let r = Rect::from_min_max(pos2(right.x - w, right.y - 9.0), pos2(right.x, right.y + 9.0));
    let resp = ui.interact(r, id, CLICK);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, s));
    let hot = resp.hovered();
    ui.painter().rect_filled(r, 5.0, if hot { look.line } else { look.raised2 });
    ui.painter().text(r.center(), Align2::CENTER_CENTER, s, font, if hot { look.ink1 } else { look.ink2 });
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (r, resp.on_hover_text(tip).clicked())
}

/// Draws them over the grid. Returns what was clicked.
pub(super) fn paint(ui: &egui::Ui, look: &Look, at: &Place, strips: &Strips) -> Option<BlockAct> {
    let mut act = None;
    let p = ui.painter().with_clip_rect(at.body);
    // Nothing comes up under a selection being dragged.
    let (pos, busy) = ui.input(|i| (i.pointer.hover_pos(), i.pointer.any_down() && i.pointer.is_decidedly_dragging()));
    for s in &strips.list {
        if strips.over.is_some() && s.row == 0 {
            continue;
        }
        let y = at.origin.y + s.row as f32 * at.cell.y;
        let row = Rect::from_min_max(pos2(at.body.min.x, y), pos2(at.body.max.x, y + at.cell.y));
        let cy = row.center().y;
        if s.apart {
            p.hline(at.body.min.x + 12.0..=at.right, y - 0.5, Stroke::new(1.0_f32, look.hair));
        }
        let ran = s.cmd.started.is_some() || s.cmd.done();
        if !ran {
            continue;
        }
        let tone = if s.cmd.running() { look.accent } else if s.cmd.failed() { look.bad } else { look.good.gamma_multiply(0.5) };
        p.rect_filled(Rect::from_min_max(pos2(at.body.min.x + 4.0, y + 3.0), pos2(at.body.min.x + 6.0, y + at.cell.y - 3.0)), 1.0, tone);
        let id = |what: &str| Id::new(("s-term-cmd", at.id, s.cmd.n, what));
        let over = !busy && pos.is_some_and(|q| row.contains(q)) && ui.rect_contains_pointer(row);
        let text_end = at.origin.x + s.text_end as f32 * at.cell.x + 10.0;
        // What is folded away, beside the command: a click brings it back.
        let mut free = text_end;
        if let Some(n) = s.folded {
            let label = format!("{n} line{} folded", if n == 1 { "" } else { "s" });
            let w = ui.painter().layout_no_wrap(label.clone(), look::ui(11.5, W::Medium), look.ink1).size().x + 14.0;
            let right = (text_end + w).min(at.right);
            let (r, hit) = word(ui, look, pos2(right, cy), &label, "Show its output", id("folded"));
            if hit {
                act = Some(BlockAct::Fold(s.cmd.n, false));
            }
            free = r.max.x + 8.0;
        }
        let mut x = at.right;
        if let Some((text, ink)) = verdict(look, &s.cmd, over) {
            let g = p.layout_no_wrap(text, look::mono(11.0), ink);
            if x - g.size().x > free || over {
                let r = Rect::from_min_max(pos2(x - g.size().x, cy - 9.0), pos2(x, cy + 9.0));
                if x - g.size().x <= free {
                    p.rect_filled(r.expand2(vec2(6.0, 0.0)), 5.0, look.raised2);
                }
                p.galley(pos2(r.min.x, cy - g.size().y / 2.0), g, ink);
                x = r.min.x - 8.0;
            }
        }
        if over && s.output {
            if s.lines && !s.cmd.running() {
                let (r, hit) = word(ui, look, pos2(x, cy), "Fold", "Hide this command's output", id("fold"));
                if hit {
                    act = Some(BlockAct::Fold(s.cmd.n, true));
                }
                x = r.min.x - 4.0;
            }
            let (_, hit) = word(ui, look, pos2(x, cy), "Copy", "Copy this command's output", id("copy"));
            if hit {
                act = Some(BlockAct::Copy(s.cmd.n));
            }
        }
    }
    if let Some((cmd, text)) = &strips.over {
        let bar = Rect::from_min_max(at.body.min, pos2(at.body.max.x, at.origin.y + at.cell.y + 2.0));
        let id = Id::new(("s-term-cmd-over", at.id));
        let resp = ui.interact(bar, id, CLICK);
        let hot = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.1);
        p.rect_filled(bar, 0.0, crate::theme::lerp_color(look.raised, look.raised2, hot));
        p.hline(bar.x_range(), bar.max.y - 0.5, Stroke::new(1.0_f32, look.line));
        let tone = if cmd.running() { look.accent } else if cmd.failed() { look.bad } else { look.good.gamma_multiply(0.5) };
        p.rect_filled(Rect::from_min_max(pos2(bar.min.x + 4.0, bar.min.y + 6.0), pos2(bar.min.x + 6.0, bar.max.y - 6.0)), 1.0, tone);
        let cy = bar.center().y;
        let mut x = at.right;
        if let Some((text, ink)) = verdict(look, cmd, false) {
            x = p.text(pos2(x, cy), Align2::RIGHT_CENTER, text, look::mono(11.0), ink).min.x - 10.0;
        }
        if resp.hovered() || pos.is_some_and(|q| bar.contains(q)) {
            let (r, hit) = word(ui, look, pos2(x, cy), "Copy", "Copy this command's output", id.with("copy"));
            if hit {
                act = Some(BlockAct::Copy(cmd.n));
            }
            x = r.min.x - 10.0;
        }
        look::text_cut(&p, pos2(at.origin.x, cy), text, FontId::monospace(at.font), look.ink1, x - at.origin.x);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.on_hover_text("The command that printed this. Click to go to it").clicked() && act.is_none() {
            act = Some(BlockAct::Show(cmd.n));
        }
    }
    act
}

impl STerm {
    pub(super) fn block_act(&mut self, ctx: &egui::Context, id: PaneId, act: BlockAct) {
        let Some(p) = self.panes.get_mut(&id) else { return };
        match act {
            BlockAct::Copy(n) => {
                let text = p.command_output(n);
                self.copy_output(ctx, text);
            }
            BlockAct::Fold(n, on) => p.fold(n, on),
            BlockAct::Show(n) => p.show_command(n),
            BlockAct::End => p.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom),
            BlockAct::Again(n) => {
                let text = p.status.log().get(n).and_then(|c| c.text.clone());
                if let Some(t) = text {
                    self.type_command(&t);
                }
            }
        }
        ctx.request_repaint();
    }

    /// Types a command line at the focused pane's prompt, for the user to look at and run.
    pub(super) fn type_command(&mut self, line: &str) {
        match self.focused() {
            Some(p) if p.at_empty_prompt() => self.send_input(line.chars().filter(|c| !c.is_control()).collect::<String>().into_bytes()),
            _ => self.zoom_hud = Some(("The shell is busy".into(), std::time::Instant::now())),
        }
    }
}

// ------------------------------------------------------------------------------------------------ the prompt script

/// S-term's prompt scripts as this version has them, with the names `install.sh` and the README give them, and how each
/// begins. They are what marks the commands, so one from an older version marks nothing.
const SCRIPTS: [(&str, &str, &str); 3] = [
    ("s-term-prompt.sh", "# Short prompt inside S-term", include_str!("../../scripts/s-term-prompt.sh")),
    ("s-term-prompt.zsh", "# S-term prompt & OSC 133", include_str!("../../scripts/s-term-prompt.zsh")),
    ("s-term-prompt.fish", "# S-term prompt & OSC 133", include_str!("../../scripts/s-term-prompt.fish")),
];

/// Goes up when the scripts change in a way worth telling about (`Config::prompt_update_skipped` keeps the last one the
/// user didn't want).
pub(super) const SCRIPTS_VERSION: u32 = 2;

fn script_dirs(home: &Path) -> [PathBuf; 2] {
    let data = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()).map_or_else(|| home.join(".local/share"), PathBuf::from);
    [home.join(".bashrc.d"), data.join("s-term")]
}

/// The installed prompt scripts that aren't this version's, in `dirs`. A file of that name that S-term didn't write
/// isn't touched; a link into a clone is as new as the clone.
fn old_scripts(dirs: &[PathBuf]) -> Vec<(PathBuf, &'static str)> {
    let mut out = Vec::new();
    for dir in dirs {
        for (name, first, now) in SCRIPTS {
            let path = dir.join(name);
            if path.is_symlink() {
                continue;
            }
            if std::fs::read_to_string(&path).is_ok_and(|s| s.starts_with(first) && s != now) {
                out.push((path, now));
            }
        }
    }
    out
}

/// Puts this version's script in place of each, atomically. What was there is kept in `kept`, outside ~/.bashrc.d, where
/// every file is run.
fn update_scripts(old: &[(PathBuf, &'static str)], kept: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(kept)?;
    for (path, now) in old {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        std::fs::copy(path, kept.join(format!("{name}.old")))?;
        // (Hidden, so that a shell that starts right now doesn't run it.)
        let tmp = path.with_file_name(format!(".{name}.{}", std::process::id()));
        std::fs::write(&tmp, now)?;
        std::fs::rename(&tmp, path)?;
    }
    Ok(())
}

impl STerm {
    /// Looks once, at the start, for prompt scripts of an older version.
    pub(super) fn find_old_scripts(&mut self) {
        if self.devshot.is_some() || self.config.prompt_update_skipped >= SCRIPTS_VERSION {
            return;
        }
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
        self.old_scripts = old_scripts(&script_dirs(&home));
    }

    /// The offer to update them, when no other offer is up.
    pub(super) fn scripts_offer(&mut self, ctx: &egui::Context, area: Rect) {
        if self.old_scripts.is_empty() || self.modal_open() || self.hist.offer.is_some() || self.leftovers.offer.is_some() || area == Rect::NOTHING {
            return;
        }
        let names: Vec<String> = self.old_scripts.iter().map(|(p, _)| super::branches::tilde(p)).collect();
        let tip = format!("Writes {} (S-term's own file; the one there now is kept)", names.join(" and "));
        let card = super::chrome::Offer { id: "s-term-scripts-offer", icon: Icon::Terminal, tint: self.theme.accent, title: "Update S-term's prompt script?", detail: "The new one shows how each command ended and how long it took", button: "Update", tip: &tip, no: "Not for this version" };
        let (yes, no) = card.show(ctx, &self.theme, area);
        if yes {
            let kept = std::env::var_os("HOME").map(|h| script_dirs(Path::new(&h))[1].clone()).unwrap_or_default();
            let said = match update_scripts(&self.old_scripts, &kept) {
                Ok(()) => "Updated: new panes use it".to_string(),
                Err(e) => format!("Couldn't update it: {e}"),
            };
            self.zoom_hud = Some((said, std::time::Instant::now()));
        }
        if no {
            self.config.prompt_update_skipped = SCRIPTS_VERSION;
        }
        if yes || no {
            self.old_scripts.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Only S-term's own scripts of another version are old, and updating one keeps what was there.
    #[test]
    fn an_old_prompt_script_is_found_and_updated() {
        let base = std::env::temp_dir().join(format!("s-term-scripts-{}", std::process::id()));
        let (rc, data) = (base.join(".bashrc.d"), base.join("share/s-term"));
        std::fs::create_dir_all(&rc).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let dirs = [rc.clone(), data.clone()];
        assert!(old_scripts(&dirs).is_empty(), "nothing installed");
        std::fs::write(rc.join("s-term-prompt.sh"), "# Short prompt inside S-term: an older one\n").unwrap();
        std::fs::write(data.join("s-term-prompt.zsh"), SCRIPTS[1].2).unwrap();
        std::fs::write(data.join("s-term-prompt.sh"), "# my own\n").unwrap();
        let old = old_scripts(&dirs);
        assert_eq!(old.iter().map(|o| o.0.clone()).collect::<Vec<_>>(), [rc.join("s-term-prompt.sh")]);
        update_scripts(&old, &data).unwrap();
        assert_eq!(std::fs::read_to_string(rc.join("s-term-prompt.sh")).unwrap(), SCRIPTS[0].2);
        assert!(std::fs::read_to_string(data.join("s-term-prompt.sh.old")).unwrap().contains("an older one"));
        assert_eq!(std::fs::read_dir(&rc).unwrap().count(), 1, "nothing else is left where every file is run");
        assert!(old_scripts(&dirs).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_verdict_is_short_and_says_only_what_matters() {
        let look = Look::default();
        let t0 = Instant::now();
        let c = |ms: u64, code: i32| Command { n: 1, started: Some(t0), ended: Some(t0 + Duration::from_millis(ms)), code: Some(code), ..Default::default() };
        let v = |c: &Command, always| verdict(&look, c, always).map(|(t, ink)| (t, ink == look.bad));
        assert_eq!(v(&c(20, 0), false), None, "nothing to say about a quick success");
        assert_eq!(v(&c(20, 0), true), Some(("20 ms".into(), false)));
        assert_eq!(v(&c(2300, 0), false), Some(("2.3 s".into(), false)));
        assert_eq!(v(&c(20, 127), false), Some(("exit 127".into(), true)));
        assert_eq!(v(&c(65_000, 1), false), Some(("exit 1 · 1m 5s".into(), true)));
        assert_eq!(v(&c(3000, 130), false), Some(("3.0 s".into(), false)), "Ctrl+C isn't a failure");
    }
}
