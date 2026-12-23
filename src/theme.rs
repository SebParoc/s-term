//! Colours. The themes themselves (presets, derived UI colours, egui visuals) live in the shared
//! `s-style` crate (its own repo, ../s-style), which S-study uses too; this module adds what only a terminal
//! needs: looking up the 256-colour table and the colours programs set at runtime (OSC 4/10/11).

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb as TermRgb};

pub use s_style::theme::*;

fn from_term(c: TermRgb) -> Rgb {
    Rgb { r: c.r, g: c.g, b: c.b }
}

/// How many colours agents are told apart by.
pub const AGENT_HUES: usize = 10;

/// The colour of an agent's slot, in the order they are given out: sky, violet, rose, teal, orchid, silver, blue, plum,
/// lavender, slate. They are the same in every theme (its own palette has only three free ones), none is near the amber, red or green
/// that say something waits, failed or is done, and dark ink reads on each, so a tile can wear it whole (`roster::tile`).
/// A theme with a grey accent (Full Moon) gets them softer.
pub fn agent_hue(theme: &Theme, slot: usize) -> egui::Color32 {
    use s_style::color::Oklch;
    // Lightness, chroma, hue.
    const HUES: [(f32, f32, f32); AGENT_HUES] = [(0.80, 0.125, 228.0), (0.67, 0.18, 295.0), (0.87, 0.09, 342.0), (0.63, 0.10, 194.0), (0.74, 0.19, 325.0), (0.94, 0.01, 260.0), (0.63, 0.16, 257.0), (0.62, 0.17, 345.0), (0.80, 0.10, 288.0), (0.63, 0.03, 265.0)];
    let (l, c, h) = HUES[slot % AGENT_HUES];
    let soft = if Oklch::from_color(theme.accent).c < 0.02 { 0.8 } else { 1.0 };
    Oklch { l, c: c * soft, h }.to_color()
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
                x if x == NamedColor::DimForeground as usize => scale(self.fg, 0.66),
                x if x >= NamedColor::DimBlack as usize && x <= NamedColor::DimWhite as usize => {
                    scale(self.palette[x - NamedColor::DimBlack as usize], 0.66)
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

    /// No agent wears a colour that means something else in any theme, no two of the ten look alike, and each shows on
    /// the panels and takes dark ink. (`delta_e`: 0.02 is the least one notices, meanings are 0.08 apart.)
    #[test]
    fn an_agents_colour_never_looks_like_waiting_failed_or_done() {
        use s_style::color::{contrast, delta_e};
        let rgb_of = |c: egui::Color32| Rgb { r: c.r(), g: c.g(), b: c.b() };
        for (id, _) in PRESETS {
            let t = Theme::preset(id);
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
                assert!(contrast(h, rgb_of(t.surface.raised)) >= 3.0, "{id}: slot {s} on a panel");
                assert!(contrast(h, rgb(0x101218)) >= 4.5, "{id}: dark ink on slot {s}");
            }
            assert_eq!(agent_hue(&t, AGENT_HUES + 2), agent_hue(&t, 2), "they go round");
        }
    }
}
