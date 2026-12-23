//! Colours. The seven dark themes, the UI colours derived from them and egui's visuals live in the shared `s-style` crate
//! (its own repo, ../s-style), which S-study uses too. This module adds the two light ones (`daylight`, `paper`), what a
//! light ground needs that the dark ones don't (`apply`, `dim`, `readable`, `shade`), the desktop's own choice of light or
//! dark (`Desktop`), and what only a terminal needs: looking up the 256-colour table and the colours programs set at
//! runtime (OSC 4/10/11).

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::BufRead;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb as TermRgb};
use egui::Color32;
use s_style::color::{contrast, delta_e, over, reach, Oklch};
use s_style::tokens::{Inks, Lines, Surfaces, Tone, Tones};

pub use s_style::theme::*;

/// The light themes, (id, display name). The dark ones are s-style's `PRESETS`.
pub const LIGHT: &[(&str, &str)] = &[("daylight", "Daylight"), ("paper", "Paper")];

/// Every theme, (id, display name): the dark ones, then the light ones.
pub fn presets() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
    PRESETS.iter().chain(LIGHT)
}

/// Whether `id` is a light theme's.
pub fn is_light_id(id: &str) -> bool {
    LIGHT.iter().any(|(l, _)| *l == id)
}

/// The id of the theme `preset` gives for `id`: its own, or Neon's for one this version doesn't know.
pub fn known(id: &str) -> &'static str {
    presets().find(|(p, _)| *p == id).map_or("neon", |(p, _)| *p)
}

/// A theme by id, dark or light; anything unknown is Neon. Cheap, as `Theme::preset` is: each is built once.
pub fn preset(id: &str) -> Theme {
    static BUILT: OnceLock<[Theme; 2]> = OnceLock::new();
    let light = BUILT.get_or_init(|| [daylight(), paper()]);
    light.iter().find(|t| t.id == id).cloned().unwrap_or_else(|| Theme::preset(id))
}

/// A theme's display name (`Theme::name` knows only the dark ones).
pub fn name(theme: &Theme) -> &'static str {
    presets().find(|(id, _)| *id == theme.id).map_or("Neon", |(_, n)| *n)
}

/// Whether text is dark on a light ground in this theme.
pub fn is_light(theme: &Theme) -> bool {
    light_ground(theme.bg)
}

fn light_ground(c: Rgb) -> bool {
    c.r as u32 + c.g as u32 + c.b as u32 > 384
}

fn rgb_of(c: Color32) -> Rgb {
    Rgb { r: c.r(), g: c.g(), b: c.b() }
}

// ---------------------------------------------------------------------------------------------------- the light themes

/// What a light theme is made of; the rest follows in `light`. All were picked in OKLCH, so that a step looks as big in one
/// theme as in the other. The order is the other way round than on dark: the panes are the lightest, like paper, the
/// stage they lie on a little greyer, the frame greyer still, and what stands on the frame or the stage (the inspector,
/// the current row) nearly as light as the panes. Pointed at, a thing gets darker, not lighter.
struct Light {
    id: &'static str,
    /// The panes' ground, the stage, the frame, and what stands on them.
    ground: u32,
    stage: u32,
    frame: u32,
    raised: u32,
    /// What floats: menus, the palette, dialogs, the thumb on a track.
    float: u32,
    /// Greys, lightest first: rows and cards inside a panel, the same pointed at, tracks and wells, held down.
    header: u32,
    hover: u32,
    sunk: u32,
    pressed: u32,
    /// Hairlines, and the edges of controls.
    hair: u32,
    line: u32,
    ink: [u32; 4],
    accent: u32,
    accent2: u32,
    /// The terminal's 16. Every one reads at 4.5:1 on the ground, "white" and yellow too: programs print text in them.
    palette: [u32; 16],
}

/// Cool paper under daylight, the frame a soft grey lilac, the accent the family's violet.
fn daylight() -> Theme {
    light(Light {
        id: "daylight",
        ground: 0xfcfcfe,
        stage: 0xefeef3,
        frame: 0xe1dfe9,
        raised: 0xf7f7fa,
        float: 0xffffff,
        header: 0xebeaf0,
        hover: 0xe5e4eb,
        sunk: 0xdcdae4,
        pressed: 0xd8d6df,
        hair: 0xd7d5dd,
        line: 0xc4c2cd,
        ink: [0x1e1c2a, 0x4c4959, 0x605e6d, 0x9e9caa],
        accent: 0x683cd2,
        accent2: 0x00628a,
        palette: [
            0x262432, 0xbc2025, 0x197539, 0x885f07, 0x195fbf, 0x922bae, 0x02717a, 0x504e5a,
            0x6c6a77, 0xd2132b, 0x1a813f, 0x9a620a, 0x2964d9, 0xa729b9, 0x037a84, 0x161421,
        ],
    })
}

/// Cream paper and brown-black ink, the accent terracotta.
fn paper() -> Theme {
    light(Light {
        id: "paper",
        ground: 0xfdfaf2,
        stage: 0xf1ece0,
        frame: 0xe5dccd,
        raised: 0xf8f4ec,
        float: 0xfffdf9,
        header: 0xf1eadf,
        hover: 0xe8e1d4,
        sunk: 0xe0d7c8,
        pressed: 0xe0d6c4,
        hair: 0xdad2c4,
        line: 0xcabfae,
        ink: [0x2a1f17, 0x58483b, 0x6d5b4d, 0xa79d91],
        accent: 0xa03f0f,
        accent2: 0x26644c,
        palette: [
            0x332921, 0xb8173b, 0x376a34, 0x7d5e00, 0x0e629a, 0x983474, 0x176a66, 0x594e43,
            0x74685d, 0xca193e, 0x377738, 0x8b6400, 0x0a6bb0, 0xaa3680, 0x1b7472, 0x1f160f,
        ],
    })
}

/// s-style's `Theme::build` and its tokens for a light ground, with the same promises (its `tokens` module, tested here):
/// it can't be asked for one, since it makes every ink lighter until it reads.
#[allow(clippy::needless_update)]
fn light(l: Light) -> Theme {
    let c = |h: u32| c32(rgb(h));
    let (ground, accent) = (rgb(l.ground), rgb(l.accent));
    let all = [l.ground, l.stage, l.frame, l.raised, l.float, l.header, l.hover, l.sunk].map(rgb);
    // Where tints go.
    let cards = [l.ground, l.raised, l.float, l.header].map(rgb);
    let selected = mix(rgb(l.raised), accent, 0.13);
    let surface = Surfaces {
        window: c(l.frame),
        panel: c(l.raised),
        content: c(l.ground),
        stage: c(l.stage),
        sunk: c(l.sunk),
        raised: c(l.header),
        overlay: c(l.float),
        hover: c(l.hover),
        pressed: c(l.pressed),
        selected,
    };
    let ink = Inks { primary: c(l.ink[0]), secondary: c(l.ink[1]), tertiary: c(l.ink[2]), disabled: c(l.ink[3]) };
    let line = Lines {
        subtle: c(l.hair),
        strong: c32(reach(rgb(l.line), &cards, 3.0, false)),
        focus: c32(reach(accent, &all, 3.0, false)),
    };
    let tone = |base: u32| {
        let base = rgb(base);
        let soft = bright(c32(base)).gamma_multiply(SOFT);
        let under: Vec<Rgb> = all.iter().copied().chain(cards.iter().map(|&g| over(soft, g))).collect();
        let fg = c32(reach(base, &under, 4.5, false));
        Tone { fill: fg, on: Color32::WHITE, fg, soft }
    };
    let palette = l.palette.map(rgb);
    let mut warning = tone(l.palette[3]);
    // The one that has to be seen across the room is a full amber with dark ink, as on dark.
    (warning.fill, warning.on) = (c(0xf4af2d), c(0x1a1300));
    let tones = Tones { accent: tone(l.accent), good: tone(l.palette[2]), warning, bad: tone(l.palette[1]), info: tone(l.palette[4]) };
    Theme {
        id: l.id,
        fg: rgb(l.ink[0]),
        bg: ground,
        cursor: accent,
        palette,
        accent: c(l.accent),
        accent2: c(l.accent2),
        bar: c(l.frame),
        panel: c(l.raised),
        elevated: c(l.float),
        header: c(l.header),
        header_focused: selected,
        border: c(l.hair),
        text: c(l.ink[0]),
        muted: c(l.ink[1]),
        selection: c(l.accent).gamma_multiply(0.22),
        rim: c(l.hair),
        edge_light: Color32::TRANSPARENT,
        edge_shade: Color32::TRANSPARENT,
        gloss: Color32::TRANSPARENT,
        glass: c(l.float),
        pick: c(l.float),
        pick_ink: c(l.ink[0]),
        warm: c(l.palette[3]),
        surface,
        ink,
        line,
        tone: tones,
        // (Whatever s-style adds to a theme comes from Neon until it is given here.)
        ..Theme::preset("neon")
    }
}

/// How strong a tint made with `bright` is.
pub const SOFT: f32 = 0.24;

/// The lighter relative of a colour dark enough to be text on a light theme: what its tint is made of. A dark amber or
/// red laid thinly over white is mud; the light one is a highlighter.
pub fn bright(c: Color32) -> Color32 {
    let o = Oklch::from_color(c);
    o.with_l(0.80).with_c((o.c * 1.2).min(0.16)).to_color()
}

/// egui's look from the theme: s-style's (`Theme::apply_visuals`, with its focus ring), and over it what a light theme needs.
pub fn apply(theme: &Theme, ctx: &egui::Context) {
    theme.apply_visuals(ctx);
    if !is_light(theme) {
        return;
    }
    let (s, line) = (&theme.surface, &theme.line);
    let mut v = ctx.style().visuals.clone();
    v.dark_mode = false;
    v.window_fill = s.overlay;
    v.popup_shadow = egui::epaint::Shadow { offset: egui::vec2(0.0, 8.0), blur: 28.0, spread: 0.0, color: shade(theme, 90) };
    v.window_shadow = v.popup_shadow;
    v.code_bg_color = s.sunk;
    v.warn_fg_color = theme.tone.warning.fg;
    v.error_fg_color = theme.tone.bad.fg;
    v.selection.bg_fill = theme.accent.gamma_multiply(0.30);
    // Buttons and combo boxes are white with an edge, greyer under the pointer; a slider's rail and its handle a full grey.
    let edge = egui::Stroke::new(1.0_f32, lerp_color(line.subtle, line.strong, 0.25));
    for (w, body, stroke) in [
        (&mut v.widgets.inactive, s.overlay, edge),
        (&mut v.widgets.hovered, s.raised, egui::Stroke::new(1.0_f32, line.strong)),
        (&mut v.widgets.active, s.hover, edge),
        (&mut v.widgets.open, s.hover, edge),
    ] {
        (w.weak_bg_fill, w.bg_fill, w.bg_stroke) = (body, s.pressed, stroke);
    }
    ctx.set_visuals(v);
}

// ---------------------------------------------------------------------------------------------------- on either ground

/// A shadow, or what dims the window behind a dialog: black at `a` (of 255) on a dark theme; on a light one its ink at well
/// under half of that, since black over white is dirt long before it is depth.
pub fn shade(theme: &Theme, a: u8) -> Color32 {
    if is_light(theme) { c32(theme.fg).gamma_multiply(a as f32 / 255.0 * 0.45) } else { Color32::from_black_alpha(a) }
}

/// `c`, a colour made for a dark ground (an agent's, a tool's), for text and lines in this theme: on a light one, darker until
/// it reads.
pub fn ink_of(theme: &Theme, c: Color32) -> Color32 {
    if !is_light(theme) {
        return c;
    }
    c32(reach(rgb_of(c), &[theme.bar, theme.surface.stage, theme.panel, c32(theme.bg)].map(rgb_of), 4.5, false))
}

/// Bold words in a line of text: whiter than it on a dark theme, blacker on a light one.
pub fn strong(theme: &Theme) -> Color32 {
    if is_light(theme) { c32(theme.palette[15]) } else { Color32::WHITE.lerp_to_gamma(theme.text, 0.3) }
}

/// What a program asked to print faint (SGR 2): darker on a dark ground, nearer the ground on a light one.
pub fn dim(theme: &Theme, fg: Rgb) -> Rgb {
    if is_light(theme) { rgb_of(mix(fg, theme.bg, 0.36)) } else { Theme::dim(fg) }
}

/// The text colour `fg` a program chose, on `bg`, made to read when the theme is light: agents and tools started under a
/// dark theme go on printing white and pale greys, and most programs only know dark terminals. The hue stays, and a colour
/// that reads already is left alone. A dark theme changes nothing. `faint`: SGR 2 asked for less, so less is enough.
pub fn readable(theme: &Theme, fg: Rgb, bg: Rgb, faint: bool, c: char) -> Rgb {
    if !is_light(theme) || fg == bg || (fg == theme.fg && bg == theme.bg) {
        return fg;
    }
    // Tenths of a contrast ratio. Blocks and prompt arrows are pictures, their colours meant as they are; frames only have to be seen.
    let min: u8 = match c {
        '\u{2580}'..='\u{259f}' | '\u{e0b0}'..='\u{e0d7}' | '\u{1fb00}'..='\u{1fbff}' => return fg,
        '\u{2500}'..='\u{257f}' => 15,
        _ if faint => 30,
        _ => 45,
    };
    // Every cell asks, every frame, about a handful of pairs.
    thread_local! {
        static SEEN: RefCell<HashMap<(Rgb, Rgb, u8), Rgb>> = RefCell::new(HashMap::new());
    }
    SEEN.with(|s| {
        let mut s = s.borrow_mut();
        if s.len() > 4096 {
            s.clear();
        }
        *s.entry((fg, bg, min)).or_insert_with(|| legible(fg, bg, min as f32 / 10.0))
    })
}

/// `fg` at the nearest lightness, up or down, where it has `min` contrast on `bg`.
fn legible(fg: Rgb, bg: Rgb, min: f32) -> Rgb {
    let ok = |c: Rgb| contrast(c, bg) >= min;
    if ok(fg) {
        return fg;
    }
    let (down, up) = (reach(fg, &[bg], min, false), reach(fg, &[bg], min, true));
    match (ok(down), ok(up)) {
        (true, false) => down,
        (false, true) => up,
        _ if delta_e(fg, down) <= delta_e(fg, up) => down,
        _ => up,
    }
}

// ---------------------------------------------------------------------------------------------------- the desktop

/// Whether the desktop wants light windows or dark ones (GNOME's Dark Style), followed on a thread of its own while this
/// lives. winit doesn't say on Linux (its `system_theme` is always None), so `gsettings` is asked, and watched.
pub struct Desktop {
    /// 0 until it has said, then `DARK` or `BRIGHT`.
    said: Arc<AtomicU8>,
    held: Arc<Mutex<Held>>,
}

const DARK: u8 = 1;
const BRIGHT: u8 = 2;

/// The program that watches, and whether nobody listens any more.
#[derive(Default)]
struct Held {
    over: bool,
    child: Option<Child>,
}

impl Desktop {
    pub fn follow(ctx: &egui::Context) -> Self {
        let d = Self { said: Default::default(), held: Default::default() };
        let (said, held, ctx) = (d.said.clone(), d.held.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("s-term-desktop".into()).spawn(move || watch(&said, &held, &ctx));
        if let Err(e) = spawned {
            eprintln!("s-term: can't follow the desktop's light and dark: {e}");
        }
        d
    }

    /// None while the desktop hasn't said, or doesn't.
    pub fn light(&self) -> Option<bool> {
        match self.said.load(Ordering::Relaxed) {
            0 => None,
            s => Some(s == BRIGHT),
        }
    }

    /// `light`, waiting for the first answer at most `most`: at startup, so that the window doesn't open dark and turn light.
    pub fn first(&self, most: Duration) -> Option<bool> {
        let end = Instant::now() + most;
        while self.light().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(3));
        }
        self.light()
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.over = true;
        if let Some(mut c) = held.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// `gsettings <verb>` on the setting, with no terminal, no display (nothing S-term runs by itself may open a window), and gone
/// when the thread that started it is.
fn gsettings(verb: &str) -> Command {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new("gsettings");
    cmd.args([verb, "org.gnome.desktop.interface", "color-scheme"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    for var in ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
        cmd.env_remove(var);
    }
    // SAFETY: setsid and prctl are async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong);
            Ok(())
        });
    }
    cmd
}

fn watch(said: &AtomicU8, held: &Mutex<Held>, ctx: &egui::Context) {
    let tell = |s: &str| {
        if let Some(light) = prefers_light(s) {
            let v = if light { BRIGHT } else { DARK };
            if said.swap(v, Ordering::Relaxed) != v {
                ctx.request_repaint();
            }
        }
    };
    let out = {
        let mut held = held.lock().unwrap_or_else(|e| e.into_inner());
        if held.over {
            return;
        }
        let Ok(mut child) = gsettings("monitor").spawn() else { return };
        let out = child.stdout.take();
        held.child = Some(child);
        out
    };
    // `monitor` tells only of changes. How it is, is asked once that listens, so that a change in between isn't missed.
    if let Ok(o) = gsettings("get").output() {
        tell(&String::from_utf8_lossy(&o.stdout));
    }
    for line in out.into_iter().flat_map(|o| std::io::BufReader::new(o).lines().map_while(Result::ok)) {
        tell(&line);
    }
    // It ended by itself: reaped here, or by the `Drop` that ended it.
    if let Some(mut c) = held.lock().unwrap_or_else(|e| e.into_inner()).child.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// What gsettings says, asked (`'prefer-dark'`) or watched (`color-scheme: 'default'`). "default" is light: Dark Style is off.
fn prefers_light(line: &str) -> Option<bool> {
    match line.rsplit(' ').next()?.trim().trim_matches('\'') {
        "prefer-dark" => Some(false),
        "default" | "prefer-light" => Some(true),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------------- the terminal's

fn from_term(c: TermRgb) -> Rgb {
    Rgb { r: c.r, g: c.g, b: c.b }
}

/// How many colours agents are told apart by.
pub const AGENT_HUES: usize = 10;

/// The colour of an agent's slot, in the order they are given out: sky, violet, rose, teal, orchid, silver, blue, plum,
/// lavender, slate. They are the same in every theme (its own palette has only three free ones), none is near the amber, red or green
/// that say something waits, failed or is done, and dark ink reads on each, so a tile can wear it whole (`roster::tile`).
/// A theme with a grey accent (Full Moon) gets them softer. On a light theme the palest are a little deeper, so that a tile
/// shows on the frame; as text or a line a hue wants `ink_of` there (`agent_ink`).
pub fn agent_hue(theme: &Theme, slot: usize) -> Color32 {
    // Lightness, chroma, hue.
    const HUES: [(f32, f32, f32); AGENT_HUES] = [(0.80, 0.125, 228.0), (0.67, 0.18, 295.0), (0.87, 0.09, 342.0), (0.63, 0.10, 194.0), (0.74, 0.19, 325.0), (0.94, 0.01, 260.0), (0.63, 0.16, 257.0), (0.62, 0.17, 345.0), (0.80, 0.10, 288.0), (0.63, 0.03, 265.0)];
    const ON_LIGHT: [(f32, f32, f32); AGENT_HUES] = [(0.77, 0.135, 230.0), (0.655, 0.19, 295.0), (0.82, 0.115, 350.0), (0.64, 0.105, 194.0), (0.72, 0.20, 325.0), (0.80, 0.015, 265.0), (0.63, 0.16, 257.0), (0.62, 0.17, 345.0), (0.755, 0.115, 288.0), (0.63, 0.03, 265.0)];
    let hues = if is_light(theme) { &ON_LIGHT } else { &HUES };
    let (l, c, h) = hues[slot % AGENT_HUES];
    let soft = if Oklch::from_color(theme.accent).c < 0.02 { 0.8 } else { 1.0 };
    Oklch { l, c: c * soft, h }.to_color()
}

/// `agent_hue` as text, a thin line or an icon.
pub fn agent_ink(theme: &Theme, slot: usize) -> Color32 {
    ink_of(theme, agent_hue(theme, slot))
}

/// Terminal colour lookups on a [`Theme`].
pub trait TermColors {
    /// Default value of a color index (0..16 palette, 16..256 cube/gray, 256+ named specials).
    fn default_index(&self, i: usize) -> Rgb;
    /// Color index, honoring runtime overrides set by programs (OSC 4/10/11).
    fn index(&self, i: usize, colors: &Colors) -> Rgb;
    fn resolve(&self, c: Color, colors: &Colors, bold_bright: bool) -> Rgb;
}

impl TermColors for Theme {
    fn default_index(&self, i: usize) -> Rgb {
        match i {
            0..=15 => self.palette[i],
            16..=231 => {
                let n = i - 16;
                let lvl = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                Rgb { r: lvl(n / 36), g: lvl((n / 6) % 6), b: lvl(n % 6) }
            }
            232..=255 => {
                let v = (8 + (i - 232) * 10) as u8;
                Rgb { r: v, g: v, b: v }
            }
            _ => match i {
                x if x == NamedColor::Background as usize => self.bg,
                x if x == NamedColor::Cursor as usize => self.cursor,
                x if x == NamedColor::DimForeground as usize => dim(self, self.fg),
                x if x >= NamedColor::DimBlack as usize && x <= NamedColor::DimWhite as usize => {
                    dim(self, self.palette[x - NamedColor::DimBlack as usize])
                }
                _ => self.fg,
            },
        }
    }

    fn index(&self, i: usize, colors: &Colors) -> Rgb {
        colors[i].map(from_term).unwrap_or_else(|| self.default_index(i))
    }

    fn resolve(&self, c: Color, colors: &Colors, bold_bright: bool) -> Rgb {
        match c {
            Color::Spec(rgb) => from_term(rgb),
            Color::Indexed(i) => {
                let i = i as usize;
                self.index(if bold_bright && i < 8 { i + 8 } else { i }, colors)
            }
            Color::Named(n) => {
                let i = n as usize;
                self.index(if bold_bright && i < 8 { i + 8 } else { i }, colors)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The promises of s-style's tokens, kept by the light themes too: every ink and every tone reads on every surface, and
    /// the surfaces are in their order.
    #[test]
    fn the_light_themes_read_everywhere() {
        let lum = |c: Color32| s_style::color::luminance(rgb_of(c));
        for (id, _) in LIGHT {
            let t = preset(id);
            assert!(t.id == *id && is_light(&t) && is_light_id(id) && known(id) == *id, "{id}");
            let s = &t.surface;
            assert!(lum(s.sunk) < lum(s.window) && lum(s.window) < lum(s.stage) && lum(s.stage) < lum(t.panel) && lum(t.panel) < lum(s.content) && lum(s.content) <= lum(s.overlay), "{id}: the order");
            let grounds = [s.window, s.panel, s.content, s.stage, s.sunk, s.raised, s.overlay, s.hover];
            for (g, ground) in grounds.iter().enumerate() {
                let on = |c: Color32| contrast(rgb_of(c), rgb_of(*ground));
                assert!(on(t.ink.primary) >= 7.0 && on(t.ink.secondary) >= 5.5 && on(t.ink.tertiary) >= 4.5, "{id}: inks on {g}");
                assert!(on(t.line.focus) >= 3.0 && on(t.accent2) >= 4.5, "{id}: the ring and the second accent on {g}");
                for (n, tone) in [("accent", t.tone.accent), ("good", t.tone.good), ("warning", t.tone.warning), ("bad", t.tone.bad), ("info", t.tone.info)] {
                    assert!(on(tone.fg) >= 4.5, "{id}: {n} on {g}: {}", on(tone.fg));
                    assert!(contrast(rgb_of(tone.on), rgb_of(tone.fill)) >= 4.5, "{id}: the ink on {n}");
                }
            }
            // The meanings, and the accent, can't be taken for each other.
            let named = [("accent", t.tone.accent.fg), ("good", t.tone.good.fg), ("warning", t.tone.warning.fg), ("bad", t.tone.bad.fg)];
            for (i, (a, x)) in named.iter().enumerate() {
                for (b, y) in &named[i + 1..] {
                    let d = delta_e(rgb_of(*x), rgb_of(*y));
                    assert!(d >= s_style::tokens::APART, "{id}: {a} and {b} are {d:.3} apart");
                }
            }
        }
    }

    #[test]
    fn a_light_terminals_sixteen_all_read() {
        for (id, _) in LIGHT {
            let t = preset(id);
            for (i, &c) in t.palette.iter().enumerate() {
                assert!(contrast(c, t.bg) >= 4.5, "{id}: colour {i} at {:.2}", contrast(c, t.bg));
            }
            assert!(contrast(dim(&t, t.fg), t.bg) >= 4.5, "{id}: faint text");
            assert!(contrast(t.fg, over(t.selection, t.bg)) >= 7.0, "{id}: selected text");
        }
    }

    /// What an agent started on a dark theme prints still reads on a light one; a dark theme's colours are never touched.
    #[test]
    fn colours_chosen_for_a_dark_terminal_read_on_a_light_one() {
        let (white, pale, bg) = (rgb(0xffffff), rgb(0xa8a8a8), rgb(0x373737));
        for (id, _) in LIGHT {
            let t = preset(id);
            for i in 0..=255 {
                let c = t.default_index(i);
                assert!(contrast(readable(&t, c, t.bg, false, 'x'), t.bg) >= 4.5, "{id}: colour {i}");
                // On its own dark box, as text on a colour of the table, the ink turns light when it must.
                assert!(contrast(readable(&t, t.fg, c, false, 'x'), c) >= 4.5, "{id}: the ink on colour {i}");
            }
            assert!(contrast(readable(&t, white, t.bg, false, 'x'), t.bg) >= 4.5 && contrast(readable(&t, pale, t.bg, true, 'x'), t.bg) >= 3.0);
            assert_eq!(readable(&t, white, bg, false, 'x'), white, "it reads on its own box");
            assert_eq!((readable(&t, white, t.bg, false, '█'), readable(&t, t.fg, t.bg, false, 'x')), (white, t.fg), "a picture's colours are its own");
        }
        let dark = preset("neon");
        assert_eq!(readable(&dark, rgb(0x101010), dark.bg, false, 'x'), rgb(0x101010));
        assert_eq!((dim(&dark, dark.fg), shade(&dark, 130), ink_of(&dark, dark.accent)), (Theme::dim(dark.fg), Color32::from_black_alpha(130), dark.accent));
    }

    #[test]
    fn the_desktop_says_light_or_dark() {
        assert_eq!(["'prefer-dark'\n", "'default'\n", "color-scheme: 'prefer-dark'", "color-scheme: 'prefer-light'", ""].map(prefers_light), [Some(false), Some(true), Some(false), Some(true), None]);
    }

    /// No agent wears a colour that means something else in any theme, no two of the ten look alike, and each shows on
    /// the panels and takes dark ink. (`delta_e`: 0.02 is the least one notices, meanings are 0.08 apart.)
    #[test]
    fn an_agents_colour_never_looks_like_waiting_failed_or_done() {
        for (id, _) in presets() {
            let t = preset(id);
            for s in 0..AGENT_HUES {
                let h = rgb_of(agent_hue(&t, s));
                for (tone, c) in [("waiting", t.tone.warning.fg), ("failed", t.tone.bad.fg), ("done", t.tone.good.fg)] {
                    let d = delta_e(h, rgb_of(c));
                    assert!(d > 0.095, "{id}: slot {s} {h:?} is close to {tone} {c:?} ({d})");
                }
                for o in 0..s {
                    let d = delta_e(h, rgb_of(agent_hue(&t, o)));
                    assert!(d > 0.07, "{id}: slots {o} and {s} look the same ({d})");
                }
                // A pale tile on a light frame is told by its glyph and its colour; as a line it is darkened.
                let (shown, least) = if is_light(&t) { (rgb_of(agent_ink(&t, s)), 4.5) } else { (h, 3.0) };
                assert!(contrast(shown, rgb_of(t.panel)) >= least && contrast(shown, rgb_of(t.surface.raised)) >= least.min(4.0), "{id}: slot {s} on a panel");
                assert!(contrast(h, rgb(0x101218)) >= 4.5, "{id}: dark ink on slot {s}");
            }
            assert_eq!(agent_hue(&t, AGENT_HUES + 2), agent_hue(&t, 2), "they go round");
        }
    }
}
