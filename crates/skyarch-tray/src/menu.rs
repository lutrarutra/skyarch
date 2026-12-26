//! An app's menu (`com.canonical.dbusmenu`), a level at a time: what is in it, read and checked.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use zbus::Connection;
use zbus::zvariant::{OwnedValue, Value};

use crate::item::{At, SOON, themed, within};
use crate::picture::Picture;
use crate::words::plain;

pub const MENU: &str = "com.canonical.dbusmenu";
/// How long an app may take to fill in a menu before it's shown as it is.
const FILLING: Duration = Duration::from_millis(700);
/// How large a level may be, and how many items of it are shown.
const LARGEST: usize = 512 * 1024;
const ITEMS: usize = 200;
/// The longest words of an item, in characters.
const LABEL: usize = 80;
/// What is asked of each item: an app sends no more than that.
const ASKED: [&str; 10] = [
    "type",
    "label",
    "enabled",
    "visible",
    "icon-name",
    "icon-data",
    "toggle-type",
    "toggle-state",
    "children-display",
    "disposition",
];

/// What a menu shows, or why it can't.
pub type Level = Result<Vec<MenuItem>, NoMenu>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoMenu {
    /// The app doesn't answer.
    Silent,
    /// It has none, or one that makes no sense.
    Broken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    /// By which the app knows it.
    pub id: i32,
    pub kind: Kind,
    pub label: String,
    pub enabled: bool,
    pub icon_name: Option<String>,
    pub picture: Option<Arc<Picture>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    /// On or off.
    Check(bool),
    /// One of several, and whether it's the one.
    Radio(bool),
    /// Another level, under its ID.
    More,
    Separator,
}

type Properties = HashMap<String, OwnedValue>;
/// An item, its properties, and the items under it.
type Node = (i32, Properties, Vec<OwnedValue>);

/// Has the app fill in what is under `parent` (0: the menu itself), and reads that.
pub(crate) async fn read(bus: &Connection, at: &At, parent: i32) -> Level {
    let call = |method, body| ask(bus, at, method, body);
    // Many apps know nothing of this, or have nothing to do for it.
    let _ = within(FILLING, call("AboutToShow", Body::Of(parent))).await;
    let answer = within(SOON, call("GetLayout", Body::Layout(parent))).await;
    let Ok(answer) = answer else {
        return Err(NoMenu::Silent);
    };
    let answer = answer.map_err(|_| NoMenu::Broken)?;
    let body = answer.body();
    if body.len() > LARGEST {
        return Err(NoMenu::Broken);
    }
    let (_, (_, _, under)): (u32, Node) = body.deserialize().map_err(|_| NoMenu::Broken)?;
    Ok(items(under))
}

/// Tells the app what happened to an item (`clicked`, `opened`, `closed`). What it answers doesn't matter.
pub(crate) async fn tell(bus: &Connection, at: &At, id: i32, what: &'static str) {
    let _ = within(SOON, ask(bus, at, "Event", Body::Event(id, what))).await;
}

enum Body {
    Of(i32),
    Layout(i32),
    Event(i32, &'static str),
}

async fn ask(bus: &Connection, at: &At, method: &str, body: Body) -> zbus::Result<zbus::Message> {
    let (to, path, interface) = (Some(&at.bus), &at.path, Some(MENU));
    match body {
        Body::Of(id) => bus.call_method(to, path, interface, method, &(id,)).await,
        Body::Layout(id) => {
            let body = (id, 1i32, &ASKED[..]);
            bus.call_method(to, path, interface, method, &body).await
        }
        Body::Event(id, what) => {
            let body = (id, what, Value::from(0i32), 0u32);
            bus.call_method(to, path, interface, method, &body).await
        }
    }
}

fn items(under: Vec<OwnedValue>) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = Vec::new();
    for value in under.into_iter().take(ITEMS) {
        let Some(item) = Node::try_from(value).ok().and_then(item) else {
            continue;
        };
        let after_line = items.last().is_none_or(|last| last.kind == Kind::Separator);
        if item.kind != Kind::Separator || !after_line {
            items.push(item);
        }
    }
    if items
        .last()
        .is_some_and(|last| last.kind == Kind::Separator)
    {
        items.pop();
    }
    items
}

fn item((id, properties, _): Node) -> Option<MenuItem> {
    let text = |name: &str| -> String {
        let value = properties
            .get(name)
            .and_then(|value| <&str>::try_from(value).ok());
        value.unwrap_or_default().to_owned()
    };
    let is = |name: &str, unsaid: bool| {
        let value = properties.get(name);
        value
            .and_then(|value| bool::try_from(value).ok())
            .unwrap_or(unsaid)
    };
    if !is("visible", true) {
        return None;
    }
    let on = properties
        .get("toggle-state")
        .and_then(|value| i32::try_from(value).ok())
        == Some(1);
    let kind = match (
        &*text("type"),
        &*text("children-display"),
        &*text("toggle-type"),
    ) {
        ("separator", ..) => Kind::Separator,
        (_, "submenu", _) => Kind::More,
        (_, _, "checkmark") => Kind::Check(on),
        (_, _, "radio") => Kind::Radio(on),
        _ => Kind::Plain,
    };
    let label = plain(&without_mnemonic(&text("label")), LABEL);
    if label.is_empty() && kind != Kind::Separator {
        return None;
    }
    let picture = properties
        .get("icon-data")
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| Vec::<u8>::try_from(value).ok())
        .and_then(|file| Picture::of_png(&file));
    Some(MenuItem {
        id,
        kind,
        label,
        enabled: is("enabled", true),
        icon_name: themed(&text("icon-name")),
        picture: picture.map(Arc::new),
    })
}

/// One underscore marks the letter after it, two are one.
fn without_mnemonic(label: &str) -> String {
    let mut bare = String::with_capacity(label.len());
    let mut letters = label.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '_' => bare.extend(letters.next()),
            letter => bare.push(letter),
        }
    }
    bare
}

#[cfg(test)]
pub(crate) mod tests {
    use zbus::zvariant::Structure;

    use super::*;

    /// An item as an app sends it.
    pub fn node(id: i32, properties: &[(&str, Value<'_>)]) -> Value<'static> {
        let properties: HashMap<String, Value<'static>> = properties
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.try_to_owned().unwrap().into()))
            .collect();
        Value::from(Structure::from((
            id,
            properties,
            Vec::<Value<'static>>::new(),
        )))
    }

    fn read(nodes: Vec<Value<'static>>) -> Vec<MenuItem> {
        items(
            nodes
                .into_iter()
                .map(|node| node.try_into().unwrap())
                .collect(),
        )
    }

    #[test]
    fn a_menu_is_what_can_be_shown_of_it() {
        let line = || node(9, &[("type", "separator".into())]);
        let items = read(vec![
            line(),
            node(1, &[("label", "_Open __ now".into())]),
            node(
                2,
                &[
                    ("label", "Away".into()),
                    ("toggle-type", "checkmark".into()),
                    ("toggle-state", 1.into()),
                ],
            ),
            node(3, &[("label", "Hidden".into()), ("visible", false.into())]),
            line(),
            line(),
            node(
                4,
                &[
                    ("label", "More\n<b>x</b>".into()),
                    ("children-display", "submenu".into()),
                ],
            ),
            node(
                5,
                &[
                    ("label", "Off".into()),
                    ("enabled", false.into()),
                    ("toggle-type", "radio".into()),
                ],
            ),
            node(6, &[]),
            node(7, &[("label", 3.into())]),
            line(),
        ]);
        let list: Vec<_> = items
            .iter()
            .map(|item| (item.id, item.kind, item.label.as_str(), item.enabled))
            .collect();
        assert_eq!(
            list,
            [
                (1, Kind::Plain, "Open _ now", true),
                (2, Kind::Check(true), "Away", true),
                (9, Kind::Separator, "", true),
                // Shown as it is, never as markup.
                (4, Kind::More, "More <b>x</b>", true),
                (5, Kind::Radio(false), "Off", false),
            ]
        );
    }

    #[test]
    fn a_menu_without_end_is_cut() {
        let long = "x".repeat(10_000);
        let nodes = (0..1000).map(|id| node(id, &[("label", long.as_str().into())]));
        let items = read(nodes.collect());
        assert_eq!(items.len(), ITEMS);
        assert_eq!(items[0].label.chars().count(), LABEL);
        // Something else than an item.
        assert_eq!(read(vec![Value::from(3), Value::from("x")]), []);
    }

    #[test]
    fn a_label_loses_its_mark() {
        assert_eq!(without_mnemonic("_Quit"), "Quit");
        assert_eq!(without_mnemonic("a__b_"), "a_b");
    }
}
