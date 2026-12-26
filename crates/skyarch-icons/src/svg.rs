//! SVG for an icon, written anew from what is known of it.
//!
//! Every program that shows icons reads these files, with a renderer of its own. So nothing of a file is passed on:
//! what comes out is put together from the shapes, groups and gradients in this list, with values that were read as
//! numbers, colours and words. What would change how the picture looks and isn't in the list, such as a filter, refuses
//! the file; what wouldn't, such as an editor's notes, is left out. Scripts, stylesheets, document types and anything
//! that leads out of the file refuse it.

use std::collections::HashMap;
use std::fmt::{self, Write};

use quick_xml::NsReader;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{Namespace, ResolveResult};

const SVG: &[u8] = b"http://www.w3.org/2000/svg";
const XLINK: &[u8] = b"http://www.w3.org/1999/xlink";

/// Of the file, in bytes.
pub const LARGEST: usize = 64 * 1024;
/// Of its elements, those left out too.
pub const MOST: usize = 500;
const DEEPEST: usize = 32;
/// Of a number: more than any drawing needs, and a renderer can still count with it.
const FARTHEST: f64 = 1e6;

/// Why a file is refused, as part of a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    TooLarge,
    TooMany,
    TooDeep,
    /// Not XML as it should be.
    Broken,
    /// XML, and no SVG.
    NoSvg,
    /// It has something that icons here can't have.
    Has(String),
    /// This attribute can't be read.
    Odd(String),
    /// It uses something that isn't in it.
    Missing(String),
    /// Its gradients use one another in a circle.
    Circle,
    Empty,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::TooLarge => f.write_str("it is larger than 64 KB"),
            Refused::TooMany => write!(f, "it has more than {MOST} parts"),
            Refused::TooDeep => f.write_str("its groups are too deep in one another"),
            Refused::Broken => f.write_str("it is broken"),
            Refused::NoSvg => f.write_str("there is no picture in it"),
            Refused::Has(what) => write!(f, "it uses {what}, which icons here can't have"),
            Refused::Odd(what) => write!(f, "its {what} can't be read"),
            Refused::Missing(id) => write!(f, "it uses “{id}”, which isn't in it"),
            Refused::Circle => f.write_str("its gradients use one another in a circle"),
            Refused::Empty => f.write_str("nothing is drawn in it"),
        }
    }
}

impl std::error::Error for Refused {}

type Checked<T> = Result<T, Refused>;

/// `text` with only what an icon needs. What comes out comes out the same again.
pub fn clean(text: &str) -> Checked<String> {
    if text.len() > LARGEST {
        return Err(Refused::TooLarge);
    }
    let drawing = Drawing::read(text.trim_start_matches('\u{feff}'))?;
    drawing.check()?;
    Ok(drawing.write())
}

/// What an attribute's value may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Is {
    /// A length: a number, a percentage, or pixels.
    Length,
    /// A number or a percentage.
    Share,
    /// Several numbers.
    Numbers,
    Path,
    Transform,
    Colour,
    /// A colour or a gradient.
    Paint,
    /// Another gradient.
    Gradient,
    Word(&'static [&'static str]),
}

const RULES: Is = Is::Word(&["nonzero", "evenodd"]);
const UNITS: Is = Is::Word(&["userSpaceOnUse", "objectBoundingBox"]);

/// What each element may have of its own; None for one that isn't known.
fn own(element: &str) -> Option<&'static [(&'static str, Is)]> {
    use Is::{Gradient, Length, Numbers, Path, Share, Transform, Word};
    const MOVED: (&str, Is) = ("transform", Transform);
    Some(match element {
        "svg" | "defs" => &[],
        "g" => &[MOVED],
        "path" => &[("d", Path), MOVED],
        "rect" => &[
            ("x", Length),
            ("y", Length),
            ("width", Length),
            ("height", Length),
            ("rx", Length),
            ("ry", Length),
            MOVED,
        ],
        "circle" => &[("cx", Length), ("cy", Length), ("r", Length), MOVED],
        "ellipse" => &[
            ("cx", Length),
            ("cy", Length),
            ("rx", Length),
            ("ry", Length),
            MOVED,
        ],
        "line" => &[
            ("x1", Length),
            ("y1", Length),
            ("x2", Length),
            ("y2", Length),
            MOVED,
        ],
        "polyline" | "polygon" => &[("points", Numbers), MOVED],
        "linearGradient" => &[
            ("x1", Length),
            ("y1", Length),
            ("x2", Length),
            ("y2", Length),
            ("gradientUnits", UNITS),
            ("gradientTransform", Transform),
            ("spreadMethod", Word(&["pad", "reflect", "repeat"])),
            ("href", Gradient),
        ],
        "radialGradient" => &[
            ("cx", Length),
            ("cy", Length),
            ("r", Length),
            ("fx", Length),
            ("fy", Length),
            ("fr", Length),
            ("gradientUnits", UNITS),
            ("gradientTransform", Transform),
            ("spreadMethod", Word(&["pad", "reflect", "repeat"])),
            ("href", Gradient),
        ],
        "stop" => &[("offset", Share)],
        _ => return None,
    })
}

/// What any of them may say about its looks, as an attribute or in its `style`.
const LOOKS: &[(&str, Is)] = &[
    ("color", Is::Colour),
    ("fill", Is::Paint),
    ("fill-opacity", Is::Share),
    ("fill-rule", RULES),
    ("stroke", Is::Paint),
    ("stroke-width", Is::Length),
    ("stroke-opacity", Is::Share),
    ("stroke-linecap", Is::Word(&["butt", "round", "square"])),
    ("stroke-linejoin", Is::Word(&["miter", "round", "bevel"])),
    ("stroke-miterlimit", Is::Share),
    ("stroke-dasharray", Is::Numbers),
    ("stroke-dashoffset", Is::Length),
    ("opacity", Is::Share),
    ("stop-color", Is::Colour),
    ("stop-opacity", Is::Share),
    (
        "paint-order",
        Is::Word(&["normal", "fill", "stroke", "stroke fill", "fill stroke"]),
    ),
    ("display", Is::Word(&["none", "inline", "block"])),
    ("visibility", Is::Word(&["visible", "hidden", "collapse"])),
];

/// What would change the picture if it were left out: it refuses the file, unless it says that there is none.
fn effect(name: &str) -> Option<&'static str> {
    Some(match name {
        "filter" => "an effect such as a shadow",
        "mask" | "clip-path" => "a mask",
        "marker" | "marker-start" | "marker-mid" | "marker-end" => "arrowheads",
        "mix-blend-mode" => "mixed colours",
        _ => return None,
    })
}

#[derive(Debug)]
enum Value {
    Plain(String),
    /// The gradient of this ID, and what to paint with where there is none.
    Gradient(String, Option<String>),
    /// Another gradient that this one goes on from.
    From(String),
}

#[derive(Debug)]
struct Element {
    name: &'static str,
    /// Of a gradient.
    id: Option<String>,
    attributes: Vec<(&'static str, Value)>,
    inside: usize,
}

#[derive(Debug)]
struct Drawing {
    /// The place that is seen.
    view: [f64; 4],
    /// In the file's order, the outermost first.
    elements: Vec<Element>,
}

impl Drawing {
    fn read(text: &str) -> Checked<Drawing> {
        let mut reader = NsReader::from_str(text);
        reader.config_mut().expand_empty_elements = true;
        let mut elements: Vec<Element> = Vec::new();
        let mut view = None;
        let (mut count, mut depth) = (0, 0);
        // How deep the one is that is left out with all in it.
        let mut left_out: Option<usize> = None;
        let mut done = false;
        loop {
            let event = reader.read_event().map_err(|_| Refused::Broken)?;
            match event {
                Event::Start(start) => {
                    (count, depth) = (count + 1, depth + 1);
                    if count > MOST {
                        return Err(Refused::TooMany);
                    }
                    if depth > DEEPEST {
                        return Err(Refused::TooDeep);
                    }
                    if done {
                        return Err(Refused::Broken);
                    }
                    if left_out.is_some() {
                        continue;
                    }
                    let (space, local) = reader.resolver().resolve_element(start.name());
                    let ours = space == ResolveResult::Bound(Namespace(SVG));
                    let name = std::str::from_utf8(local.as_ref()).map_err(|_| Refused::Broken)?;
                    if depth == 1 {
                        if !ours || name != "svg" {
                            return Err(Refused::NoSvg);
                        }
                        view = Some(seen(&start)?);
                        let attributes = attributes(&reader, &start, "svg")?.1;
                        elements.push(Element {
                            name: "svg",
                            id: None,
                            attributes,
                            inside: 0,
                        });
                        continue;
                    }
                    // An editor's own, and words about the picture.
                    if !ours || matches!(name, "metadata" | "title" | "desc") {
                        left_out = Some(depth);
                        continue;
                    }
                    let Some(name) = known(name) else {
                        return Err(Refused::Has(called(name)));
                    };
                    let (id, attributes) = attributes(&reader, &start, name)?;
                    elements.push(Element {
                        name,
                        id,
                        attributes,
                        inside: depth - 1,
                    });
                }
                Event::End(_) => {
                    if left_out == Some(depth) {
                        left_out = None;
                    }
                    depth = depth.checked_sub(1).ok_or(Refused::Broken)?;
                    done = depth == 0;
                }
                Event::DocType(_) => return Err(Refused::Has("a document type".into())),
                Event::PI(_) => return Err(Refused::Has("an instruction for programs".into())),
                Event::Eof if depth > 0 => return Err(Refused::Broken),
                Event::Eof => break,
                // Words between shapes aren't drawn.
                _ => {}
            }
        }
        let view = view.ok_or(Refused::NoSvg)?;
        Ok(Drawing { view, elements })
    }

    /// Whether it draws anything, and has the gradients that it uses.
    fn check(&self) -> Checked<()> {
        let shape = |e: &Element| {
            !matches!(e.name, "svg" | "g" | "defs" | "stop") && !e.name.ends_with("Gradient")
        };
        if !self.elements.iter().any(shape) {
            return Err(Refused::Empty);
        }
        let mut from: HashMap<&str, Option<&str>> = HashMap::new();
        for element in &self.elements {
            let Some(id) = &element.id else { continue };
            let next = element
                .attributes
                .iter()
                .find_map(|(_, value)| match value {
                    Value::From(id) => Some(id.as_str()),
                    _ => None,
                });
            from.entry(id).or_insert(next);
        }
        for (_, value) in self.elements.iter().flat_map(|e| &e.attributes) {
            let (Value::Gradient(id, _) | Value::From(id)) = value else {
                continue;
            };
            let mut at = id.as_str();
            for steps in 0.. {
                if steps > from.len() {
                    return Err(Refused::Circle);
                }
                match from.get(at) {
                    None => return Err(Refused::Missing(at.to_owned())),
                    Some(None) => break,
                    Some(Some(next)) => at = next,
                }
            }
        }
        Ok(())
    }

    fn write(&self) -> String {
        let mut names: HashMap<&str, String> = HashMap::new();
        for id in self.elements.iter().filter_map(|e| e.id.as_deref()) {
            let number = names.len() + 1;
            names.entry(id).or_insert_with(|| format!("g{number}"));
        }
        let mut given: Vec<&str> = Vec::new();
        let mut out = String::new();
        let mut open: Vec<&str> = Vec::new();
        for (at, element) in self.elements.iter().enumerate() {
            while open.len() > element.inside {
                close(&mut out, open.pop().unwrap_or_default());
            }
            // Writing to a string doesn't fail.
            let _ = write!(out, "<{}", element.name);
            if element.name == "svg" {
                let [x, y, width, height] = self.view;
                let _ = write!(
                    out,
                    " xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
                     width=\"{width}\" height=\"{height}\" viewBox=\"{x} {y} {width} {height}\""
                );
            }
            if let Some(id) = element.id.as_deref()
                && !given.contains(&id)
            {
                given.push(id);
                let _ = write!(out, " id=\"{}\"", names[id]);
            }
            for (name, value) in &element.attributes {
                let _ = match value {
                    Value::Plain(text) => write!(out, " {name}=\"{text}\""),
                    Value::From(id) => write!(out, " xlink:href=\"#{}\"", names[id.as_str()]),
                    Value::Gradient(id, None) => {
                        write!(out, " {name}=\"url(#{})\"", names[id.as_str()])
                    }
                    Value::Gradient(id, Some(otherwise)) => {
                        write!(out, " {name}=\"url(#{}) {otherwise}\"", names[id.as_str()])
                    }
                };
            }
            let holds = self
                .elements
                .get(at + 1)
                .is_some_and(|next| next.inside > element.inside);
            if holds {
                out.push('>');
                open.push(element.name);
            } else {
                out.push_str("/>");
            }
        }
        while let Some(name) = open.pop() {
            close(&mut out, name);
        }
        out.push('\n');
        out
    }
}

fn close(out: &mut String, name: &str) {
    let _ = write!(out, "</{name}>");
}

/// The list's own word for an element that may be in an icon.
fn known(name: &str) -> Option<&'static str> {
    const NAMES: [&str; 13] = [
        "svg",
        "defs",
        "g",
        "path",
        "rect",
        "circle",
        "ellipse",
        "line",
        "polyline",
        "polygon",
        "linearGradient",
        "radialGradient",
        "stop",
    ];
    // One in another would have a place of its own.
    NAMES
        .into_iter()
        .find(|known| *known == name && name != "svg")
}

/// What the person may know an element as.
fn called(name: &str) -> String {
    match name {
        "script" => "a script".into(),
        "style" => "a stylesheet".into(),
        "text" | "tspan" | "textPath" => "text".into(),
        "image" | "feImage" => "a picture in the picture".into(),
        "use" | "symbol" => "copies of its parts".into(),
        "clipPath" | "mask" => "a mask".into(),
        "filter" => "an effect such as a shadow".into(),
        "pattern" => "a pattern".into(),
        "foreignObject" => "a web page".into(),
        "a" => "a link".into(),
        name if name.starts_with("animate") || name == "set" => "movement".into(),
        name => {
            let name: String = name
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(24)
                .collect();
            format!("“{name}”")
        }
    }
}

/// The value of an attribute without its entities. One that XML doesn't know breaks the file.
fn text(attribute: &quick_xml::events::attributes::Attribute<'_>) -> Checked<String> {
    let raw = std::str::from_utf8(&attribute.value).map_err(|_| Refused::Broken)?;
    let value = quick_xml::escape::unescape(raw).map_err(|_| Refused::Broken)?;
    Ok(value.into_owned())
}

/// The part that is seen: the `viewBox`, or the size.
fn seen(svg: &BytesStart<'_>) -> Checked<[f64; 4]> {
    let get = |name: &str| -> Checked<Option<String>> {
        let found = svg.try_get_attribute(name).map_err(|_| Refused::Broken)?;
        found.as_ref().map(text).transpose()
    };
    let odd = || Refused::Odd("size".into());
    let view = match get("viewBox")? {
        Some(view) => {
            let numbers = numbers(&view).ok_or_else(odd)?;
            <[f64; 4]>::try_from(numbers).map_err(|_| odd())?
        }
        None => {
            let side = |text: Option<String>| {
                let text = text.ok_or_else(odd)?;
                number(text.trim().trim_end_matches("px")).ok_or_else(odd)
            };
            [0.0, 0.0, side(get("width")?)?, side(get("height")?)?]
        }
    };
    let [_, _, width, height] = view;
    let good = |side: f64| (1.0..=1e5).contains(&side);
    let even = width <= height * 8.0 && height <= width * 8.0;
    if good(width) && good(height) && even {
        Ok(view)
    } else {
        Err(odd())
    }
}

type Said = (Option<String>, Vec<(&'static str, Value)>);

/// The ID, if it's a gradient's, and what is known of the rest.
fn attributes(reader: &NsReader<&[u8]>, start: &BytesStart<'_>, element: &str) -> Checked<Said> {
    let gradient = element.ends_with("Gradient");
    let own = own(element).unwrap_or_default();
    let mut id = None;
    let mut all: Vec<(&'static str, Value)> = Vec::new();
    let mut style = None;
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|_| Refused::Broken)?;
        let (space, local) = reader.resolver().resolve_attribute(attribute.key);
        let name = std::str::from_utf8(local.as_ref()).map_err(|_| Refused::Broken)?;
        match space {
            ResolveResult::Unbound => {}
            ResolveResult::Bound(Namespace(XLINK)) if name == "href" => {}
            _ => continue,
        }
        if name.starts_with("on") {
            return Err(Refused::Has("a script".into()));
        }
        let value = text(&attribute)?;
        match name {
            "id" if gradient => id = Some(value),
            "style" => style = Some(value),
            _ => said(name, &value, own, &mut all)?,
        }
    }
    // It counts for more than an attribute, wherever it stands.
    for one in style.as_deref().unwrap_or_default().split(';') {
        if let Some((name, value)) = one.split_once(':') {
            said(name.trim(), value, &[], &mut all)?;
        }
    }
    Ok((id, all))
}

/// Notes what `name` says, if it is known; `own` is what this element may have beside its looks.
fn said(
    name: &str,
    text: &str,
    own: &[(&'static str, Is)],
    all: &mut Vec<(&'static str, Value)>,
) -> Checked<()> {
    let text = text.trim();
    if let Some(what) = effect(name) {
        return match text {
            "none" | "normal" => Ok(()),
            _ => Err(Refused::Has(what.into())),
        };
    }
    let known = own.iter().chain(LOOKS).find(|(known, _)| *known == name);
    // Of no meaning here. A link on a shape leads nowhere.
    let Some((name, is)) = known else {
        return Ok(());
    };
    // As if it weren't said, which it is where it inherits.
    if text == "inherit" {
        return Ok(());
    }
    let value = value(*is, text).ok_or_else(|| Refused::Odd((*name).to_owned()))?;
    all.retain(|(before, _)| before != name);
    all.push((name, value));
    Ok(())
}

/// `text` as what it should be; None if it isn't that.
fn value(is: Is, text: &str) -> Option<Value> {
    let plain = |text: String| Some(Value::Plain(text));
    match is {
        Is::Length => {
            let unit = if text.ends_with('%') { "%" } else { "" };
            let number = number(text.trim_end_matches('%').trim_end_matches("px"))?;
            plain(format!("{number}{unit}"))
        }
        Is::Share => {
            let unit = if text.ends_with('%') { "%" } else { "" };
            plain(format!("{}{unit}", number(text.trim_end_matches('%'))?))
        }
        // As for a dash that there is none of.
        Is::Numbers if text == "none" => plain("none".into()),
        Is::Numbers => {
            let numbers: Vec<String> = numbers(text)?.iter().map(f64::to_string).collect();
            plain(numbers.join(" "))
        }
        Is::Path => path(text).and_then(plain),
        Is::Transform => transform(text).and_then(plain),
        Is::Colour => colour(text).and_then(plain),
        Is::Paint => match text.strip_prefix("url(") {
            None => colour(text).and_then(plain),
            Some(rest) => {
                let (to, otherwise) = rest.split_once(')')?;
                let to = to.trim().trim_matches(['"', '\'']);
                let otherwise = match otherwise.trim() {
                    "" => None,
                    text => Some(colour(text)?),
                };
                Some(Value::Gradient(inside(to)?, otherwise))
            }
        },
        Is::Gradient => Some(Value::From(inside(text)?)),
        Is::Word(words) => {
            let word = words.iter().find(|word| **word == text)?;
            plain((*word).to_owned())
        }
    }
}

/// The ID that a reference within the file is to.
fn inside(to: &str) -> Option<String> {
    let id = to.strip_prefix('#')?;
    (1..=128).contains(&id.len()).then(|| id.to_owned())
}

fn number(text: &str) -> Option<f64> {
    let mut rest = text.trim();
    let number = next(&mut rest)?;
    rest.is_empty().then_some(number)
}

/// The number that `rest` begins with, as SVG writes them: `.5`, `-1e3`, `0.5.5` for two.
fn next(rest: &mut &str) -> Option<f64> {
    let bytes = rest.as_bytes();
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let mut at = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let whole = digits(at);
    at += whole;
    let mut part = 0;
    if bytes.get(at) == Some(&b'.') {
        part = digits(at + 1);
        at += 1 + part;
    }
    if whole + part == 0 {
        return None;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
        let power = digits(at + 1 + sign);
        if power > 0 {
            at += 1 + sign + power;
        }
    }
    let (number, after) = rest.split_at(at);
    *rest = after;
    let number: f64 = number.parse().ok()?;
    (number.abs() <= FARTHEST).then_some(number)
}

/// Goes over spaces, and one comma among them.
fn space(rest: &mut &str) {
    *rest = rest.trim_ascii_start();
    if let Some(after) = rest.strip_prefix(',') {
        *rest = after.trim_ascii_start();
    }
}

fn numbers(text: &str) -> Option<Vec<f64>> {
    let mut rest = text.trim();
    let mut all = Vec::new();
    while !rest.is_empty() {
        all.push(next(&mut rest)?);
        space(&mut rest);
    }
    Some(all)
}

/// A path's data, each number read and written, so that a renderer finds no other than were found here.
fn path(text: &str) -> Option<String> {
    let mut rest = text.trim();
    let mut out = String::new();
    while let Some(command) = rest.chars().next() {
        let takes = match command.to_ascii_lowercase() {
            'z' => 0,
            'h' | 'v' => 1,
            'm' | 'l' | 't' => 2,
            's' | 'q' => 4,
            'c' => 6,
            'a' => 7,
            _ => return None,
        };
        // It begins with a place.
        if out.is_empty() && !matches!(command, 'm' | 'M') {
            return None;
        }
        out.push(command);
        rest = rest[1..].trim_ascii_start();
        if takes == 0 {
            space(&mut rest);
            continue;
        }
        let mut count = 0;
        loop {
            // An arc's two flags may stand without a space after them.
            let flag = takes == 7 && matches!(count % 7, 3 | 4);
            let number = if flag {
                let flag = rest.chars().next().filter(|c| matches!(c, '0' | '1'))?;
                rest = &rest[1..];
                f64::from(u8::from(flag == '1'))
            } else {
                next(&mut rest)?
            };
            if count > 0 {
                out.push(' ');
            }
            let _ = write!(out, "{number}");
            count += 1;
            space(&mut rest);
            let more = rest.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c));
            if !more {
                break;
            }
        }
        if count % takes != 0 {
            return None;
        }
    }
    Some(out)
}

fn transform(text: &str) -> Option<String> {
    let mut rest = text.trim();
    let mut out: Vec<String> = Vec::new();
    while !rest.is_empty() {
        let (name, after) = rest.split_once('(')?;
        let (inside, after) = after.split_once(')')?;
        let name = name.trim();
        let numbers = numbers(inside)?;
        let fits: &[usize] = match name {
            "matrix" => &[6],
            "translate" | "scale" => &[1, 2],
            "rotate" => &[1, 3],
            "skewX" | "skewY" => &[1],
            _ => return None,
        };
        if !fits.contains(&numbers.len()) {
            return None;
        }
        let numbers: Vec<String> = numbers.iter().map(f64::to_string).collect();
        out.push(format!("{name}({})", numbers.join(" ")));
        rest = after;
        space(&mut rest);
    }
    Some(out.join(" "))
}

/// A colour by its name, in hexadecimal, or by its parts.
fn colour(text: &str) -> Option<String> {
    if let Some(digits) = text.strip_prefix('#') {
        let good = matches!(digits.len(), 3 | 4 | 6 | 8);
        return (good && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| text.to_owned());
    }
    if let Some((name, parts)) = text.split_once('(') {
        let parts = parts.strip_suffix(')')?;
        let good = |c: char| c.is_ascii_digit() || " .,%/-".contains(c);
        let named = matches!(name, "rgb" | "rgba" | "hsl" | "hsla");
        return (named && parts.len() < 64 && parts.chars().all(good)).then(|| text.to_owned());
    }
    let name = (1..=24).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphabetic());
    name.then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 128 128""#;

    fn with(inside: &str) -> String {
        format!("{HEAD}>{inside}</svg>")
    }

    fn refuses(text: &str) -> Refused {
        clean(text).expect_err(text)
    }

    #[test]
    fn a_drawing_comes_out_as_it_is() {
        let text = with(
            r##"<defs><linearGradient id="sky" x1="0" y2="1"><stop stop-color="#c3d8fb"/><stop offset="1" stop-color="rgb(1, 2, 3)" stop-opacity=".5"/></linearGradient>
            <radialGradient id="b" xlink:href="#sky" gradientTransform="rotate(45)"/></defs>
            <g transform="translate(1,2) scale(.5)" opacity="0.4"><rect x="4" y="4" width="120" height="120" rx="28" fill="url(#sky)"/></g>
            <path d="M4 82Q34 98 64 82a28 28 0 01-28.5.5zm1-1 2,2" fill="url('#b') red" stroke="#fff" stroke-linejoin="round" paint-order="stroke"/>"##,
        );
        let out = clean(&text).unwrap();
        for kept in [
            r##"<linearGradient id="g1" x1="0" y2="1">"##,
            r##"stop-color="rgb(1, 2, 3)" stop-opacity="0.5""##,
            r##"<radialGradient id="g2" xlink:href="#g1" gradientTransform="rotate(45)"/>"##,
            r##"transform="translate(1 2) scale(0.5)""##,
            r##"fill="url(#g1)"/></g>"##,
            r##"d="M4 82Q34 98 64 82a28 28 0 0 1 -28.5 0.5zm1 -1 2 2""##,
            r##"fill="url(#g2) red""##,
        ] {
            assert!(out.contains(kept), "{kept} in {out}");
        }
        assert_eq!(clean(&out).unwrap(), out);
    }

    #[test]
    fn an_editors_notes_stay_out_and_its_styles_become_attributes() {
        let text = r##"<?xml version="1.0" encoding="UTF-8"?><!-- made with love -->
            <svg xmlns:s="http://www.w3.org/2000/svg" xmlns="http://www.w3.org/2000/svg" xmlns:i="http://inkscape" width="48px" height="48">
            <title>Secret</title><metadata><x xmlns="y"><script>alert(1)</script></x></metadata><i:view on="1"/>
            <s:path id="p" i:label="Layer" class="k" data-x="&lt;b&gt;" d="M0 0h9" fill="red" style="fill:#123;stroke : none;-i-x:url(http://a);filter:none"/> words </svg>"##;
        let out = clean(text).unwrap();
        let end = r##"viewBox="0 0 48 48"><path d="M0 0h9" fill="#123" stroke="none"/></svg>"##;
        assert!(out.trim_end().ends_with(end), "{out}");
        for gone in ["Secret", "alert", "inkscape", "Layer", "http://a", "class"] {
            assert!(!out.contains(gone), "{gone} in {out}");
        }
    }

    #[test]
    fn what_could_do_harm_is_refused() {
        let shape = r##"<path d="M0 0h9"/>"##;
        for inside in [
            "<script>alert(1)</script>",
            "<style>@import url(http://a)</style>",
            r##"<image href="file:///etc/passwd"/>"##,
            r##"<use href="#x"/>"##,
            r##"<use xlink:href="http://a/x.svg#x"/>"##,
            "<foreignObject><b/></foreignObject>",
            "<text>a</text>",
            "<filter/>",
            "<mask/>",
            "<clipPath/>",
            "<pattern/>",
            r##"<animate attributeName="d"/>"##,
            r##"<set attributeName="href"/>"##,
            r##"<a href="javascript:alert(1)"/>"##,
            "<svg/>",
            r##"<g onload="alert(1)"/>"##,
            r##"<g filter="url(#f)"/>"##,
            r##"<g style="mask : url(#f)"/>"##,
            r##"<g style="clip-path:url(http://a)"/>"##,
        ] {
            let why = refuses(&with(&format!("{shape}{inside}")));
            assert!(matches!(why, Refused::Has(_)), "{inside}: {why:?}");
        }
        let bomb = format!(
            "<!DOCTYPE svg [<!ENTITY a \"aaaa\"><!ENTITY b \"&a;&a;\">]>{}",
            with(shape)
        );
        assert!(matches!(refuses(&bomb), Refused::Has(_)));
        let sheet = format!("<?xml-stylesheet href=\"http://a\"?>{}", with(shape));
        assert!(matches!(refuses(&sheet), Refused::Has(_)));
    }

    #[test]
    fn what_leads_out_of_the_file_or_in_a_circle_is_refused() {
        for paint in [
            "url(http://a/b.svg#c)",
            "url(file:///etc/passwd)",
            "url(#a",
            "url()",
            "url(#a) url(http://b)",
            "expression(alert(1))",
            "red;x",
            "&quot;/><script/>",
        ] {
            let text = with(&format!("<path d=\"M0 0h9\" fill=\"{paint}\"/>"));
            assert!(clean(&text).is_err(), "{paint}");
        }
        let missing = with(r##"<path d="M0 0h9" fill="url(#a)"/>"##);
        assert_eq!(refuses(&missing), Refused::Missing("a".into()));
        let circle = with(
            r##"<linearGradient id="a" href="#b"/><linearGradient id="b" href="#a"/><path d="M0 0h9" fill="url(#a)"/>"##,
        );
        assert_eq!(refuses(&circle), Refused::Circle);
        // On a shape a link has no meaning, and isn't written.
        let out = clean(&with(r##"<path d="M0 0h9" href="http://a"/>"##)).unwrap();
        assert!(!out.contains("http://a"));
    }

    #[test]
    fn numbers_and_paths_are_what_they_say() {
        for good in ["1", "-.5", "+2.", "1e3", "12px", "50%"] {
            assert!(value(Is::Length, good).is_some(), "{good}");
        }
        for bad in [
            "", "NaN", "inf", "1e999", "2000000", "1em", "0x10", "1 2", "calc(1)", "--1",
        ] {
            assert!(value(Is::Length, bad).is_none(), "{bad}");
        }
        for good in [
            "M0 0",
            "m1-2.5.5.5L3,4",
            "M0 0A1 1 0 113 4",
            "M0 0 1 1z M2 2",
            "",
        ] {
            assert!(path(good).is_some(), "{good}");
        }
        for bad in [
            "L0 0",
            "M0",
            "M0 0 1",
            "M0 0X",
            "M0 0C1 2 3 4",
            "M1e99 0",
            "M0 0A1 1 0 2 1 3 4",
        ] {
            assert!(path(bad).is_none(), "{bad}");
        }
        for bad in ["rotate(1 2)", "url(#a)", "scale", "translate(1"] {
            assert!(transform(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_file_has_its_limits() {
        assert_eq!(refuses(&" ".repeat(LARGEST + 1)), Refused::TooLarge);
        assert_eq!(
            refuses(&with(&"<path d=\"M0 0\"/>".repeat(MOST))),
            Refused::TooMany
        );
        let deep = format!("{}{}", "<g>".repeat(DEEPEST), "</g>".repeat(DEEPEST));
        assert_eq!(refuses(&with(&deep)), Refused::TooDeep);
        // Also in what is left out.
        let deep = format!("<metadata>{deep}</metadata>");
        assert_eq!(refuses(&with(&deep)), Refused::TooDeep);
        assert_eq!(refuses(&with("<g/>")), Refused::Empty);
        assert_eq!(refuses("<html/>"), Refused::NoSvg);
        assert_eq!(refuses("<svg viewBox=\"0 0 9 9\"/>"), Refused::NoSvg);
        for view in [
            "0 0 0 0",
            "0 0 128",
            "0 0 1e6 1e6",
            "0 0 1000 1",
            "0 0 -9 9",
            "a",
        ] {
            let text = with("<path d=\"M0 0\"/>").replace("0 0 128 128", view);
            assert_eq!(refuses(&text), Refused::Odd("size".into()), "{view}");
        }
        for broken in [
            "<g>",
            "</g>",
            "<g a=1/>",
            "<g x=\"&nope;\"/>",
            "<path d=\"M0 0\" d=\"M1 1\"/>",
        ] {
            assert_eq!(refuses(&with(broken)), Refused::Broken, "{broken}");
        }
        let twice = format!("{0}{0}", with("<path d=\"M0 0\"/>"));
        assert_eq!(refuses(&twice), Refused::Broken);
    }
}
