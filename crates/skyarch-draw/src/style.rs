//! What icons share, what is one's own, and an SVG made of both.

use serde::{Deserialize, Serialize};
use skyarch_icons::svg;

/// The longest rules, in characters: an agent reads them with every step.
pub const MOST_NOTES: usize = 3000;
/// Of a frame and of each part of a drawing, in bytes.
pub const MOST_SHAPES: usize = 12 * 1024;
pub const MOST_COLORS: usize = 24;

/// A colour, or a number such as an opacity, by its name: `{ink}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Color {
    pub name: String,
    pub light: String,
    /// Empty: as in the light theme.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dark: String,
}

/// What all icons of a set share.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Style {
    /// The rules, for whoever draws the next icon.
    pub notes: String,
    /// An SVG with `{icon}` where an icon's shapes go, as often as it likes, and `{back}` and `{detail}` if it wants them.
    pub frame: String,
    #[serde(default)]
    pub colors: Vec<Color>,
}

/// What is one icon's own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drawing {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub back: String,
    pub icon: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// They come before the style's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colors: Vec<Color>,
}

/// The themes that a draft is for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Themes {
    #[default]
    Both,
    Light,
    Dark,
}

impl Themes {
    /// Whether each is the dark one.
    pub fn each(self) -> &'static [bool] {
        match self {
            Themes::Both => &[false, true],
            Themes::Light => &[false],
            Themes::Dark => &[true],
        }
    }
}

const PARTS: [&str; 3] = ["back", "icon", "detail"];

fn check(colors: &[Color]) -> Result<(), String> {
    if colors.len() > MOST_COLORS {
        return Err(format!("there are more than {MOST_COLORS} colours"));
    }
    for color in colors {
        let name = &color.name;
        let letters = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        if name.is_empty() || name.len() > 24 || !name.chars().all(letters) {
            return Err(format!(
                "{name:?} can't name a colour: small letters, digits and _ do"
            ));
        }
        if PARTS.contains(&name.as_str()) {
            return Err(format!(
                "{{{name}}} is a place for shapes, so no colour can be called that"
            ));
        }
        // Nothing that could end an attribute. Whether it is a colour is checked in its place.
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '#' || c == '.';
        for value in [&color.light, &color.dark] {
            if value.len() > 32 || !value.chars().all(plain) {
                return Err(format!(
                    "{value:?} for {{{name}}} is no colour: write it as #rrggbb"
                ));
            }
        }
        if color.light.is_empty() {
            return Err(format!("the colour {{{name}}} is empty"));
        }
    }
    Ok(())
}

impl Style {
    /// Why it can't be a style, in words for who sent it.
    pub fn check(&self) -> Result<(), String> {
        if self.notes.trim().is_empty() {
            return Err(
                "the style has no notes: write its rules down, as later icons are drawn by them"
                    .into(),
            );
        }
        if self.notes.chars().count() > MOST_NOTES {
            return Err(format!(
                "the style's notes are longer than {MOST_NOTES} characters"
            ));
        }
        if self.frame.len() > MOST_SHAPES {
            return Err("the frame is too long".into());
        }
        if !self.frame.contains("{icon}") {
            return Err("the frame has no {icon}, where an icon's shapes go".into());
        }
        check(&self.colors)?;
        // With any icon in it.
        let any = Drawing {
            icon: r#"<circle cx="64" cy="64" r="20"/>"#.into(),
            ..Drawing::default()
        };
        for dark in [false, true] {
            // An icon may name the colours that the frame leaves open.
            let named = |name: &str| self.color(&[], name, dark).or(Some("#808080"));
            let text = put_in(&self.frame, &any, named)?;
            svg::clean(&text).map_err(|why| format!("the frame can't be used: {why}"))?;
        }
        Ok(())
    }

    /// The same with each part in its last place alone. The others lie under it, as an outline or a shadow.
    pub fn once(&self) -> Style {
        let mut frame = self.frame.clone();
        for part in PARTS {
            let place = format!("{{{part}}}");
            if let Some(last) = frame.rfind(&place) {
                frame = frame[..last].replace(&place, "") + &frame[last..];
            }
        }
        Style {
            frame,
            ..self.clone()
        }
    }

    fn color<'c>(&'c self, own: &'c [Color], name: &str, dark: bool) -> Option<&'c str> {
        let found = own
            .iter()
            .chain(&self.colors)
            .find(|color| color.name == name)?;
        Some(if dark && !found.dark.is_empty() {
            &found.dark
        } else {
            &found.light
        })
    }
}

/// The SVG of `drawing` in `style`, for one theme, as it may be kept. The error says what to change.
pub fn compose(style: &Style, drawing: &Drawing, dark: bool) -> Result<String, String> {
    check(&drawing.colors)?;
    for (part, shapes) in PARTS
        .iter()
        .zip([&drawing.back, &drawing.icon, &drawing.detail])
    {
        if shapes.len() > MOST_SHAPES {
            return Err(format!("its {part} is too long: draw it with fewer points"));
        }
        if shapes.contains("<svg") {
            return Err(format!(
                "its {part} has an <svg> of its own: give only the shapes, the frame has the rest"
            ));
        }
        if !shapes.trim().is_empty() && !style.frame.contains(&format!("{{{part}}}")) {
            return Err(format!(
                "the style's frame has no place {{{part}}}, so its {part} wouldn't show"
            ));
        }
    }
    if drawing.icon.trim().is_empty() {
        return Err("it has no shapes in icon".into());
    }
    let text = put_in(&style.frame, drawing, |name| {
        style.color(&drawing.colors, name, dark)
    })?;
    svg::clean(&text).map_err(|why| why.to_string())
}

/// `frame` with the parts and the colours in their places.
fn put_in<'c>(
    frame: &str,
    drawing: &Drawing,
    color: impl Fn(&str) -> Option<&'c str>,
) -> Result<String, String> {
    let mut whole = String::new();
    fill(frame, &mut whole, |name, out| {
        // The shapes name colours of their own.
        let shapes = match name {
            "back" => &drawing.back,
            "icon" => &drawing.icon,
            "detail" => &drawing.detail,
            name => {
                out.push_str(color(name).ok_or_else(|| missing(name))?);
                return Ok(());
            }
        };
        fill(shapes, out, |name, out| {
            if PARTS.contains(&name) {
                return Err(format!(
                    "{{{name}}} belongs in the style's frame, not in an icon"
                ));
            }
            out.push_str(color(name).ok_or_else(|| missing(name))?);
            Ok(())
        })
    })?;
    Ok(whole)
}

fn missing(name: &str) -> String {
    format!("no colour is called {{{name}}}: add it to colors")
}

/// Writes `text` to `out`, with `put` for each `{name}` in it. No more than an icon may be long comes out.
fn fill(
    text: &str,
    out: &mut String,
    mut put: impl FnMut(&str, &mut String) -> Result<(), String>,
) -> Result<(), String> {
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        let (name, after) = after.split_once('}').ok_or("a { has no }")?;
        out.push_str(before);
        put(name.trim(), out)?;
        if out.len() > svg::LARGEST {
            return Err(svg::Refused::TooLarge.to_string());
        }
        rest = after;
    }
    out.push_str(rest);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn color(name: &str, light: &str, dark: &str) -> Color {
        Color {
            name: name.into(),
            light: light.into(),
            dark: dark.into(),
        }
    }

    pub(crate) fn style() -> Style {
        Style {
            notes: "Black and white.".into(),
            frame: r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"><rect x="4" y="4" width="120" height="120" rx="28" fill="{ground}"/><g fill="{ink}" opacity="0.2" transform="translate(0 4)">{icon}</g><g fill="{ink}">{icon}</g>{detail}</svg>"#.into(),
            colors: vec![color("ground", "#000000", "#ffffff"), color("ink", "#ffffff", "#000000")],
        }
    }

    pub(crate) fn drawing() -> Drawing {
        Drawing {
            icon: r#"<circle cx="64" cy="64" r="30"/>"#.into(),
            detail: r#"<path d="M40 64H88" stroke="{ground}" stroke-width="7"/>"#.into(),
            ..Drawing::default()
        }
    }

    #[test]
    fn an_icon_is_its_shapes_in_the_frame_in_a_themes_colours() {
        let style = style();
        style.check().unwrap();
        let [light, dark] = [false, true].map(|dark| compose(&style, &drawing(), dark).unwrap());
        assert_eq!(light.matches("<circle").count(), 2, "{light}");
        let stroke = r##"stroke="#000000""##;
        assert!(light.contains(stroke) && !dark.contains(stroke), "{dark}");
        // One of its own comes first.
        let mut red = drawing();
        red.colors.push(color("ground", "#aa0000", ""));
        for dark in [false, true] {
            assert!(compose(&style, &red, dark).unwrap().contains("#aa0000"));
        }
    }

    #[test]
    fn a_part_may_have_several_places() {
        let mut style = style();
        style.frame = style.frame.replace(
            "{detail}",
            "<g stroke=\"{ink}\">{back}</g><g transform=\"rotate(-5 64 64)\">{back}</g>",
        );
        let mut both = drawing();
        both.detail.clear();
        both.back = r#"<rect width="9" height="9"/>"#.into();
        let count = |style: &Style| {
            let text = compose(style, &both, false).unwrap();
            ["<circle", "width=\"9\""].map(|shape| text.matches(shape).count())
        };
        assert_eq!((count(&style), count(&style.once())), ([2, 2], [1, 1]));
        assert!(style.once().frame.contains("rotate(-5 64 64)\">{back}"));
    }

    #[test]
    fn what_cant_be_drawn_says_what_to_change() {
        let style = style();
        let with = |change: &dyn Fn(&mut Drawing)| {
            let mut drawing = drawing();
            change(&mut drawing);
            compose(&style, &drawing, false).unwrap_err()
        };
        let said = [
            with(&|d| d.icon.clear()),
            with(&|d| d.icon = "<svg/>".into()),
            with(&|d| d.icon = "{icon}".into()),
            with(&|d| d.icon = r#"<rect fill="{sky}"/>"#.into()),
            with(&|d| d.icon = "<g>".into()),
            with(&|d| d.icon = "{".into()),
            with(&|d| d.back = "<g/>".into()),
            with(&|d| d.icon = "<script>x</script>".into()),
            with(&|d| d.icon = r#"<image href="https://example.com/x.png"/>"#.into()),
            with(&|d| d.colors = vec![color("ink", r#"red" onload="x"#, "")]),
            with(&|d| d.colors = vec![color("icon", "red", "")]),
        ];
        for (said, has) in said.iter().zip([
            "no shapes",
            "only the shapes",
            "belongs in",
            "{sky}",
            "broken",
            "no }",
            "no place {back}",
            "a script",
            "a picture",
            "no colour",
            "a place for shapes",
        ]) {
            assert!(said.contains(has), "{said}");
        }
        // One that would grow without end.
        let mut long = style.clone();
        long.frame = "{icon}".repeat(2000);
        let much = Drawing {
            icon: "<g/>".repeat(2500),
            ..Drawing::default()
        };
        assert!(compose(&long, &much, false).unwrap_err().contains("64 KB"));
    }

    #[test]
    fn a_style_is_checked_before_any_icon() {
        let refused = |change: &dyn Fn(&mut Style)| {
            let mut style = style();
            change(&mut style);
            style.check().unwrap_err()
        };
        assert!(refused(&|s| s.notes = " ".into()).contains("notes"));
        assert!(refused(&|s| s.frame = "<svg/>".into()).contains("{icon}"));
        assert!(
            refused(&|s| s.frame = s.frame.replace("<g ", "<g filter=\"url(#b)\" "))
                .contains("shadow")
        );
        assert!(refused(&|s| s.colors[0].light.clear()).contains("empty"));
        // A colour that each icon names itself.
        let mut open = style();
        open.colors.remove(0);
        open.check().unwrap();
    }
}
