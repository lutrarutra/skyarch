//! The look of libadwaita's apps, Nautilus first of all: `config/gtk-4.0/skyarch.css`, made from the tokens
//! of skyarch's own windows (`crates/skyarch-ui`: ui.css and accent.rs) and the rules in look.css.
//!
//! The file is in the repository, as it is installed as it is; a test fails when it isn't what the
//! tokens make of it any more. docs/architecture.md, Default apps, says how it is applied.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;

use crate::{Result, gtk3, workspace_root};

/// The tokens' stylesheet.
pub(crate) const KIT: &str = include_str!("../../crates/skyarch-ui/src/ui.css");
/// What is done with them.
const RULES: &str = include_str!("look.css");
/// Where the sheet goes, from the root of the repository.
const FILE: &str = "config/gtk-4.0/skyarch.css";

const HEAD: &str = "\
/* skyarch's look for libadwaita's apps, such as Files. Made by `cargo xtask look`: don't edit it.

   ~/.config/gtk-4.0/gtk.css is a link to this file while Settings > Appearance > \"Apps in skyarch's
   look\" is on. For a style of your own, put a file in the link's place: skyarch leaves it alone.
   Its first line may be this, to have both:
     @import url(\"file:///usr/share/skyarch/gtk-4.0/skyarch.css\"); */

/* The accent follows the one chosen, in open windows too, as libadwaita tells it: by its colour, which is
   GNOME's. Its hue stays; lightness and strength become those of skyarch's (accent.rs). */
";

/// How strong and how light GNOME's accents have to be to come close to skyarch's: under white text, as text
/// on light and as text on dark. No more arithmetic than libadwaita does itself: GTK 4.24 works out most else
/// wrongly for a colour that isn't known beforehand, and `abs()` even ends the program.
const SOLID: Shade = Shade {
    lightest: 0.54,
    darkest: 0.0,
    strength: 1.3,
};
const TEXT_ON_LIGHT: Shade = Shade {
    lightest: 0.49,
    darkest: 0.0,
    strength: 1.3,
};
const TEXT_ON_DARK: Shade = Shade {
    lightest: 1.0,
    darkest: 0.71,
    strength: 1.0,
};

/// No accent gets stronger than this, or orange turns red.
const STRONGEST: f64 = 0.205;

/// What becomes of an accent, in Oklch.
struct Shade {
    lightest: f64,
    darkest: f64,
    strength: f64,
}

impl Shade {
    fn css(&self) -> String {
        let light = if self.darkest > 0.0 {
            format!("max(l, {})", self.darkest)
        } else {
            format!("min(l, {})", self.lightest)
        };
        let strong = if self.strength == 1.0 {
            "c".to_owned()
        } else {
            format!("min(calc(c * {}), {STRONGEST})", self.strength)
        };
        format!("oklch(from @accent_bg_color {light} {strong} h)")
    }
}

/// Writes the sheet, and the themes for GTK 3.
pub fn look() -> Result {
    let file = workspace_root().join(FILE);
    fs::create_dir_all(file.parent().expect("a folder")).map_err(|e| format!("{FILE}: {e}"))?;
    fs::write(&file, sheet()?).map_err(|e| format!("{FILE}: {e}"))?;
    println!("{FILE}");
    gtk3::write()
}

/// The whole sheet.
fn sheet() -> Result<String> {
    let used = used(RULES);
    let tokens = |dark: bool| -> Result<String> {
        let indent = if dark { "    " } else { "  " };
        let mut lines = String::new();
        for name in &used {
            let value = value(name, dark)?;
            writeln!(lines, "{indent}--sky-{name}: {value};").expect("a string");
        }
        Ok(lines)
    };
    let (light, dark) = (tokens(false)?, tokens(true)?);
    Ok(format!(
        "{HEAD}@define-color sky_solid {};\n@define-color sky_blue {};\n\n\
         @media (prefers-color-scheme: dark) {{\n  @define-color sky_blue {};\n}}\n\n\
         /* The tokens of skyarch's windows, by their names in ui.css. */\n:root {{\n{light}}}\n\n\
         @media (prefers-color-scheme: dark) {{\n  :root {{\n{dark}  }}\n}}\n\n{RULES}",
        SOLID.css(),
        TEXT_ON_LIGHT.css(),
        TEXT_ON_DARK.css(),
    ))
}

/// The names of the tokens `rules` uses, without their `--sky-`.
fn used(rules: &str) -> BTreeSet<&str> {
    let names = rules.split("var(--sky-").skip(1);
    names.filter_map(|rest| rest.split(')').next()).collect()
}

/// What a token of the sheet is: as in ui.css, but for the accent's, and for `base`, which is the glass
/// without what shows through.
pub(crate) fn value(name: &str, dark: bool) -> Result<String> {
    let kit = |name| token(KIT, name, dark).ok_or_else(|| format!("ui.css has no --{name}"));
    Ok(match name {
        "solid" | "blue" => format!("@sky_{name}"),
        "blue-fill" => {
            let (_, alpha) = colour(kit(name)?)?;
            format!("rgb(from @sky_solid r g b / {alpha})")
        }
        "base" => {
            let ([r, g, b], _) = colour(kit("glass")?)?;
            format!("#{r:02X}{g:02X}{b:02X}")
        }
        _ => kit(name)?.to_owned(),
    })
}

/// What `css` sets the token `--name` to, in its light or its dark part.
pub(crate) fn token<'a>(css: &'a str, name: &str, dark: bool) -> Option<&'a str> {
    let (on_light, on_dark) = css.split_once("@media (prefers-color-scheme: dark)")?;
    let start = format!("--{name}: ");
    let part = if dark { on_dark } else { on_light };
    let line = part.lines().find_map(|l| l.trim().strip_prefix(&start))?;
    line.strip_suffix(';')
}

/// A colour as ui.css writes it, `#RRGGBB` or `rgba(r, g, b, a)`, and its opacity.
fn colour(css: &str) -> Result<([u8; 3], f64)> {
    let parsed = || {
        if let Some(hex) = css.strip_prefix('#') {
            let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
            return Some(([r, g, b], 1.0));
        }
        let inner = css.strip_prefix("rgba(")?.strip_suffix(')')?;
        let [r, g, b, alpha] = inner.split(", ").collect::<Vec<_>>()[..] else {
            return None;
        };
        let rgb = [r.parse().ok()?, g.parse().ok()?, b.parse().ok()?];
        Some((rgb, alpha.parse().ok()?))
    };
    parsed().ok_or_else(|| format!("{css}: neither #RRGGBB nor rgba()"))
}

#[cfg(test)]
mod tests {
    use skyarch_system::accent::GNOME;

    use super::*;

    type Linear = [f64; 3];

    fn linear(rgb: [u8; 3]) -> Linear {
        rgb.map(|c| {
            let c = f64::from(c) / 255.0;
            if c <= 0.040_45 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    }

    /// `top` over `under`, as sRGB values are mixed.
    fn over((top, alpha): ([u8; 3], f64), under: [u8; 3]) -> [u8; 3] {
        std::array::from_fn(|i| {
            (f64::from(top[i]) * alpha + f64::from(under[i]) * (1.0 - alpha)).round() as u8
        })
    }

    fn contrast(a: Linear, b: Linear) -> f64 {
        let light = |[r, g, b]: Linear| 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// What `shade` makes of an accent (Oklab: https://bottosson.github.io/posts/oklab/).
    fn shaded(shade: &Shade, accent: [u8; 3]) -> Linear {
        let [r, g, b] = linear(accent);
        let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_99 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_55 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b).cbrt();
        let lightness = 0.210_454_26 * l + 0.793_617_78 * m - 0.004_072_05 * s;
        let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_71 * s;
        let b = 0.025_904_04 * l + 0.782_771_77 * m - 0.808_675_77 * s;
        let stronger = if shade.strength == 1.0 {
            1.0
        } else {
            shade.strength.min(STRONGEST / a.hypot(b))
        };
        let (a, b) = (a * stronger, b * stronger);
        let lightness = lightness.min(shade.lightest).max(shade.darkest);
        let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (lightness - 0.105_561_35 * a - 0.063_854_17 * b).powi(3);
        let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_93 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
            -0.004_196_09 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
        .map(|c| c.clamp(0.0, 1.0))
    }

    #[test]
    fn the_file_is_what_the_tokens_make_of_it() {
        let file = fs::read_to_string(workspace_root().join(FILE)).unwrap();
        assert!(
            file == sheet().unwrap(),
            "{FILE} isn't of now's ui.css and look.css: run `cargo xtask look`"
        );
    }

    #[test]
    fn a_token_that_is_gone_is_told() {
        assert!(value("ink", false).unwrap().starts_with('#'));
        assert_ne!(value("ink", false), value("ink", true));
        assert!(value("nothing", false).unwrap_err().contains("--nothing"));
    }

    /// Selectors that could reach skyarch's own windows or plain GTK programs would change those too. Celluloid's
    /// windows have no `dialog-host`, but a node of its own, and libadwaita's header bar.
    #[test]
    fn only_libadwaitas_windows_are_dressed() {
        let mut rules = String::new();
        for part in RULES.split("*/") {
            rules.push_str(part.split("/*").next().unwrap());
        }
        let mut selectors = 0;
        for before in rules
            .split('{')
            .map(|part| part.rsplit(['}', ';']).next().unwrap())
        {
            for selector in before.split(",\n").map(str::trim) {
                if selector.is_empty() || selector.starts_with("@media") {
                    continue;
                }
                selectors += 1;
                assert!(
                    [":root", "window.view", "dialog-host"].contains(&selector)
                        || selector.starts_with("dialog-host ")
                        || selector.starts_with("headerbar > windowhandle > box > widget ")
                        || selector.starts_with("celluloid-video-area "),
                    "{selector}"
                );
            }
        }
        assert!(selectors > 20, "{selectors}");
    }

    /// WCAG's AA for text, 4.5 to 1, for every accent and what is written in the tokens' colours.
    #[test]
    fn text_is_readable() {
        let accents = include_str!("../../crates/skyarch-ui/src/accent.rs");
        assert_eq!(accents.matches("        accent(\n").count(), GNOME.len());
        let white = linear([255; 3]);
        for dark in [false, true] {
            let kit = |name| colour(&value(name, dark).unwrap()).unwrap();
            // The window, and glass with the worst there can be behind it.
            let base = kit("base").0;
            let glass = over(kit("glass"), if dark { [255; 3] } else { [0; 3] });
            for name in ["ink", "muted", "destructive", "green", "needs-text"] {
                let found = contrast(linear(kit(name).0), linear(base));
                assert!(found >= 4.5, "{name}, dark {dark}: {found:.2}");
            }
            let ink = kit("ink").0;
            for (what, text, on) in [
                ("ink on glass", (ink, 1.0), glass),
                ("dimmed", (ink, 0.66), base),
            ] {
                let found = contrast(linear(over(text, on)), linear(on));
                assert!(found >= 4.5, "{what}, dark {dark}: {found:.2}");
            }
            for (name, accent) in GNOME {
                assert!(accents.contains(&format!("\"{name}\",")), "{name}");
                let [_, r, g, b] = accent.to_be_bytes();
                let accent = [r, g, b];
                let shade = if dark { TEXT_ON_DARK } else { TEXT_ON_LIGHT };
                let text = contrast(shaded(&shade, accent), linear(base));
                let solid = contrast(shaded(&SOLID, accent), white);
                assert!(text >= 4.5, "{name} as text, dark {dark}: {text:.2}");
                assert!(solid >= 4.5, "white on {name}: {solid:.2}");
            }
        }
        assert!(RULES.contains("--dim-opacity: 66%;"));
    }
}
