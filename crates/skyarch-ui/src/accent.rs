//! The accent colour: what is chosen, focused, or the one thing to press. The person's choice is
//! the desktop's own setting (`org.gnome.desktop.interface accent-color`), which other apps follow
//! too.

use std::fmt::Write as _;

type Rgb = (u8, u8, u8);

/// An accent, by GNOME's names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accent {
    /// As the setting has it.
    pub id: &'static str,
    /// As people read it.
    pub name: &'static str,
    shades: Shades,
}

/// Its shades on Tailwind's scale, the lighter first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shades {
    /// Text on dark (400), and rings (500).
    pale: Rgb,
    ring: Rgb,
    /// What a tint is made of (600).
    tint: Rgb,
    /// Text on light (700).
    deep: Rgb,
    /// Solid fills, under white text, and pressed or pointed at: on light, on dark.
    solid: Rgb,
    solid_on_light: Rgb,
    solid_on_dark: Rgb,
}

const fn rgb(hex: u32) -> Rgb {
    ((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// From the shades 400 to 800. `strong` where white isn't readable on 600: solid fills are 700.
const fn accent(id: &'static str, name: &'static str, shades: [u32; 5], strong: bool) -> Accent {
    let [s400, s500, s600, s700, s800] = shades;
    Accent {
        id,
        name,
        shades: Shades {
            pale: rgb(s400),
            ring: rgb(s500),
            tint: rgb(s600),
            deep: rgb(s700),
            solid: rgb(if strong { s700 } else { s600 }),
            solid_on_light: rgb(if strong { s800 } else { s700 }),
            solid_on_dark: rgb(if strong { s600 } else { s500 }),
        },
    }
}

impl Accent {
    pub const ALL: [Accent; 9] = [
        accent(
            "blue",
            "Blue",
            [0x60A5FA, 0x3B82F6, 0x2563EB, 0x1D4ED8, 0x1E40AF],
            false,
        ),
        accent(
            "teal",
            "Teal",
            [0x2DD4BF, 0x14B8A6, 0x0D9488, 0x0F766E, 0x115E59],
            true,
        ),
        accent(
            "green",
            "Green",
            [0x4ADE80, 0x22C55E, 0x16A34A, 0x15803D, 0x166534],
            true,
        ),
        accent(
            "yellow",
            "Yellow",
            [0xFACC15, 0xEAB308, 0xCA8A04, 0xA16207, 0x854D0E],
            true,
        ),
        accent(
            "orange",
            "Orange",
            [0xFB923C, 0xF97316, 0xEA580C, 0xC2410C, 0x9A3412],
            true,
        ),
        accent(
            "red",
            "Red",
            [0xF87171, 0xEF4444, 0xDC2626, 0xB91C1C, 0x991B1B],
            false,
        ),
        accent(
            "pink",
            "Pink",
            [0xF472B6, 0xEC4899, 0xDB2777, 0xBE185D, 0x9D174D],
            false,
        ),
        accent(
            "purple",
            "Purple",
            [0xC084FC, 0xA855F7, 0x9333EA, 0x7E22CE, 0x6B21A8],
            false,
        ),
        accent(
            "slate",
            "Slate",
            [0x94A3B8, 0x64748B, 0x475569, 0x334155, 0x1E293B],
            false,
        ),
    ];

    /// The one the setting names; blue for one it doesn't know.
    pub fn by_id(id: &str) -> Accent {
        Accent::ALL
            .into_iter()
            .find(|accent| accent.id == id)
            .unwrap_or(Accent::ALL[0])
    }

    /// Its solid fill, as CSS has it (`#2563EB`): for a swatch.
    pub fn solid(self) -> String {
        hex(self.shades.solid)
    }

    /// The one for rings and outlines, without a `#`: for what draws them itself.
    pub fn ring(self) -> String {
        hex(self.shades.ring).trim_start_matches('#').to_owned()
    }

    /// The colours of the swatches to choose one by.
    pub(crate) fn swatches() -> String {
        Accent::ALL
            .iter()
            .map(|accent| {
                let (id, solid) = (accent.id, accent.solid());
                format!("checkbutton.ui-swatch.{id} > radio {{ background: {solid}; }}\n")
            })
            .collect()
    }

    /// The tokens it sets, over those of ui.css.
    pub(crate) fn css(self) -> String {
        let s = self.shades;
        let light = tokens(
            "  ",
            [
                hex(s.ring),
                rgba(s.ring, "0.35"),
                hex(s.deep),
                rgba(s.tint, "0.10"),
                rgba(s.tint, "0.35"),
                hex(s.solid),
                hex(s.solid_on_light),
            ],
        );
        let dark = tokens(
            "    ",
            [
                hex(s.ring),
                rgba(s.ring, "0.45"),
                hex(s.pale),
                rgba(s.ring, "0.18"),
                rgba(s.pale, "0.45"),
                hex(s.solid),
                hex(s.solid_on_dark),
            ],
        );
        format!(
            "window {{\n{light}}}\n\n\
             @media (prefers-color-scheme: dark) {{\n  window {{\n{dark}  }}\n}}\n"
        )
    }
}

/// A line for each token of the accent, by its value.
fn tokens(indent: &str, values: [String; 7]) -> String {
    let names = [
        "--ring",
        "--ring-glow",
        "--blue",
        "--blue-fill",
        "--blue-line",
        "--solid",
        "--solid-hover",
    ];
    let mut lines = String::new();
    for (name, value) in names.iter().zip(values) {
        writeln!(lines, "{indent}{name}: {value};").expect("a string");
    }
    lines
}

fn hex((r, g, b): Rgb) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn rgba((r, g, b): Rgb, alpha: &str) -> String {
    format!("rgba({r}, {g}, {b}, {alpha})")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG's contrast of two opaque colours.
    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let light = |(r, g, b): Rgb| {
            let part = |c: u8| {
                let c = f64::from(c) / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b)
        };
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        a.max(b) / a.min(b)
    }

    #[test]
    fn blue_is_the_stylesheets_own() {
        let ui = include_str!("ui.css");
        for line in Accent::by_id("blue").css().lines() {
            if line.contains("--") {
                assert!(ui.contains(line), "{line}");
            }
        }
    }

    #[test]
    fn every_accent_reads_well() {
        for accent in Accent::ALL {
            let s = accent.shades;
            let least = [
                ("white on it", contrast(s.solid, (255, 255, 255))),
                ("it on white", contrast(s.deep, (255, 255, 255))),
                ("it on dark", contrast(s.pale, (24, 24, 27))),
            ];
            for (what, contrast) in least {
                assert!(contrast >= 4.5, "{}: {what}: {contrast:.2}", accent.id);
            }
        }
    }

    #[test]
    fn an_unknown_accent_is_blue() {
        assert_eq!(Accent::by_id("mauve").id, "blue");
        assert_eq!(Accent::by_id("teal").solid(), "#0F766E");
    }
}
