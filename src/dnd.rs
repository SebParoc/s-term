//! Files dragged between S-term and other programs on Wayland, where winit has no drag and drop. The vendored
//! clipboard crate speaks the protocol (`vendor/smithay-clipboard/README.md` says why there); this turns what it says
//! into the input egui gets on other systems (`hovered_files`, `dropped_files`, the pointer's place), and hands it a
//! drag of the side panel's once the pointer leaves the window. On X11 there is none of this: winit takes drops
//! there, and nothing is dragged out.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use egui::{pos2, Event, PointerButton, Pos2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use smithay_clipboard::dnd::{self, Drag, Event as Ev, Icon};

use crate::sidebar::Sidebar;

/// A drag over the window.
struct Over {
    pos: Pos2,
    paths: Vec<PathBuf>,
    /// The one that began here.
    own: bool,
}

pub struct Dnd {
    rx: Receiver<Ev>,
    /// The window's `wl_surface`: drags over another window of the app (the Ask's) aren't for this.
    surface: usize,
    over: Option<Over>,
    accepting: bool,
    /// The compositor has a drag of ours.
    out: bool,
    /// The button whose release the compositor kept: egui is told of it, here.
    release: Option<Pos2>,
}

impl Dnd {
    pub fn from_creation(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let RawWindowHandle::Wayland(w) = cc.window_handle().ok()?.as_raw() else { return None };
        let (tx, rx) = channel();
        let (tx, ctx) = (std::sync::Mutex::new(tx), cc.egui_ctx.clone());
        dnd::set_handler(move |e| {
            let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(e);
            ctx.request_repaint();
        });
        Some(Self { rx, surface: w.surface.as_ptr() as usize, over: None, accepting: true, out: false, release: None })
    }

    /// Puts what happened since the last frame into this one's input.
    pub fn feed(&mut self, zoom: f32, raw: &mut egui::RawInput, sidebar: &mut Sidebar) {
        if let Some(pos) = self.release.take() {
            raw.events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: raw.modifiers });
            raw.events.push(Event::PointerGone);
        }
        let at = |x: f64, y: f64| pos2(x as f32, y as f32) / zoom;
        for e in self.rx.try_iter() {
            match e {
                Ev::Enter { surface, x, y, own } => {
                    let ours = surface == self.surface;
                    self.accepting = ours;
                    if !ours {
                        dnd::accept(false);
                    }
                    self.over = ours.then(|| Over { pos: at(x, y), paths: vec![], own });
                    if own && ours {
                        sidebar.drag_over(true, None);
                    }
                }
                Ev::Data(uris) => {
                    if let Some(o) = &mut self.over {
                        o.paths = crate::files::parse_uri_list(&uris);
                    }
                }
                Ev::Motion { x, y } => {
                    if let Some(o) = &mut self.over {
                        o.pos = at(x, y);
                    }
                }
                Ev::Leave => {
                    if self.over.take().is_some_and(|o| o.own) {
                        sidebar.drag_over(false, None);
                    }
                    raw.events.push(Event::PointerGone);
                }
                Ev::Drop { x, y, uris, own } => {
                    if self.over.take().is_none() {
                        continue;
                    }
                    let pos = at(x, y);
                    raw.events.push(Event::PointerMoved(pos));
                    if own {
                        sidebar.drag_over(true, Some(pos));
                    } else {
                        raw.dropped_files.extend(crate::files::parse_uri_list(&uris).into_iter().map(|p| egui::DroppedFile { path: Some(p), ..Default::default() }));
                    }
                }
                Ev::Ended { .. } => {
                    self.out = false;
                    sidebar.drag_ended();
                }
            }
        }
        if let Some(o) = &self.over {
            raw.events.push(Event::PointerMoved(o.pos));
            if !o.own {
                raw.hovered_files = o.paths.iter().map(|p| egui::HoveredFile { path: Some(p.clone()), ..Default::default() }).collect();
            }
        }
    }

    /// Where a drag from another program is over the window.
    pub fn over(&self) -> Option<Pos2> {
        self.over.as_ref().map(|o| o.pos)
    }

    /// Whether letting go where the drag is now would do something: the pointer shows it.
    pub fn accept(&mut self, yes: bool) {
        if self.over.is_some() && self.accepting != yes {
            self.accepting = yes;
            dnd::accept(yes);
        }
    }

    /// Hands `paths`, dragged to `pos` outside the window with the button still down, to the compositor: from there on it
    /// is a drag any program can take. False when it couldn't.
    pub fn start(&mut self, paths: &[PathBuf], pos: Pos2, ppp: f32, theme: &crate::theme::Theme) -> bool {
        if self.out {
            return false;
        }
        let text = paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\n");
        self.out = dnd::start_drag(Drag { uris: crate::files::uri_list(paths), text, icon: chip(&crate::sidebar::chip_label(paths), ppp.ceil().max(1.0) as u32, theme) });
        if self.out {
            self.release = Some(pos);
        }
        self.out
    }
}

/// The chip that follows the pointer outside the window: the file's name, in the theme's colours.
fn chip(label: &str, scale: u32, theme: &crate::theme::Theme) -> Option<Icon> {
    use ab_glyph::{Font, ScaleFont};
    const H: f32 = 28.0;
    const PAD: f32 = 12.0;
    let font = ab_glyph::FontRef::try_from_slice(s_style::fonts::INTER).ok()?;
    let k = scale as f32;
    let font = font.as_scaled(16.0 * k);
    let cut: String = if label.chars().count() > 40 { label.chars().take(39).chain(['…']).collect() } else { label.into() };
    let glyphs: Vec<_> = cut.chars().map(|c| font.glyph_id(c)).collect();
    let text_w: f32 = glyphs.iter().map(|&g| font.h_advance(g)).sum();
    let (w, h) = ((text_w / k + 2.0 * PAD).ceil() as u32 * scale, H as u32 * scale);
    let (fill, line, ink) = (theme.elevated, theme.accent, theme.text);
    // ---- the plate: how far each pixel's middle is inside a rounded rect
    let mut px = vec![[0f32; 4]; (w * h) as usize];
    let over = |px: &mut [f32; 4], c: egui::Color32, a: f32| {
        let a = a.clamp(0.0, 1.0);
        for (p, c) in px.iter_mut().zip([c.r(), c.g(), c.b(), 255]) {
            *p = *p * (1.0 - a) + c as f32 * a;
        }
    };
    let r = 7.0 * k;
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (((x as f32 + 0.5 - hw).abs() - hw + r).max(0.0), ((y as f32 + 0.5 - hh).abs() - hh + r).max(0.0));
            let inside = r - (dx * dx + dy * dy).sqrt();
            let edge = inside.min(hw - (x as f32 + 0.5 - hw).abs()).min(hh - (y as f32 + 0.5 - hh).abs());
            let p = &mut px[(y * w + x) as usize];
            over(p, fill, inside + 0.5);
            over(p, line, (inside + 0.5).min(k + 0.5 - edge));
        }
    }
    // ---- the name
    let (mut x, base) = (PAD * k, (h as f32 + font.ascent() + font.descent()) / 2.0);
    for id in glyphs {
        let g = id.with_scale_and_position(16.0 * k, ab_glyph::point(x, base));
        x += font.h_advance(id);
        let Some(o) = font.font.outline_glyph(g) else { continue };
        let b = o.px_bounds();
        o.draw(|gx, gy, a| {
            let (px_x, px_y) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
            if (0..w as i32).contains(&px_x) && (0..h as i32).contains(&px_y) {
                over(&mut px[(px_y as u32 * w + px_x as u32) as usize], ink, a);
            }
        });
    }
    // (Composed over nothing, so the colours are premultiplied already.)
    let argb = px.iter().map(|p| p.map(|c| c.round().clamp(0.0, 255.0) as u32)).map(|[r, g, b, a]| a << 24 | r << 16 | g << 8 | b).collect();
    Some(Icon { width: w, height: h, scale, offset: (14, 10), argb })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chip_is_a_whole_picture_at_every_scale() {
        let theme = crate::theme::Theme::preset("graphite");
        for scale in [1, 2, 3] {
            let i = chip("a file with a name that is much too long for a chip.txt", scale, &theme).unwrap();
            assert_eq!(i.argb.len(), (i.width * i.height) as usize);
            assert!(i.width % scale == 0 && i.height % scale == 0 && i.width / scale < 420);
            // Premultiplied: no channel is past the alpha; see-through corners, a solid middle.
            assert!(i.argb.iter().all(|p| [p >> 16 & 255, p >> 8 & 255, p & 255].iter().all(|c| *c <= p >> 24)));
            assert_eq!(i.argb[0] >> 24, 0);
            assert_eq!(i.argb[(i.height / 2 * i.width + i.width / 2) as usize] >> 24, 255);
            // The name is drawn: not all of the middle row is the plate.
            let row = &i.argb[(i.height / 2 * i.width) as usize..][..i.width as usize];
            assert!(row.iter().collect::<std::collections::HashSet<_>>().len() > 10);
        }
    }
}
