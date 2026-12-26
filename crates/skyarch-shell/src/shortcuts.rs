//! The keys of the desktop's shortcuts, for the words that name them: what the user changes in Settings,
//! Shortcuts is here a moment later ([`show`]), and whoever says one [`follow`]s it.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gtk::glib;
use gtk::prelude::*;
use skyarch_hypr::{Event, Instance};
use skyarch_system::keys::Keys;
use skyarch_system::shortcuts::{CHANGED, OPEN, Shortcuts};
use skyarch_system::super_key;

/// Those that the shell names, by their names in config/hypr, and their defaults: for as long as Hyprland hasn't told, or
/// where it runs without skyarch's configuration.
const NAMED: [(&str, &str); 19] = [
    ("stop", "SUPER + CTRL + BackSpace"),
    ("approve", "SUPER + y"),
    ("deny", "SUPER + n"),
    ("question", "SUPER + r"),
    ("conversation", "SUPER + space"),
    ("develop", "SUPER + SHIFT + d"),
    ("apps", "SUPER + a, SUPER"),
    ("overview", "SUPER + Tab"),
    ("move", "SUPER + mouse:272"),
    ("maximize", "SUPER + F"),
    ("hide", "SUPER + M, SUPER + H"),
    ("workspace", "SUPER + digits"),
    ("move-to-workspace", "SUPER + SHIFT + digits"),
    ("close", "SUPER + C"),
    ("reopen", "SUPER + SHIFT + W"),
    ("lock", "SUPER + l"),
    ("log-out", "SUPER + SHIFT + M"),
    ("power-menu", "none"),
    ("screenshot-menu", "CTRL + SHIFT + code:14"),
];

/// Shows a widget's words anew; whether the widget is still there.
type Watcher = Box<dyn Fn() -> bool>;

thread_local! {
    /// The keys of each as Hyprland told them.
    static KEYS: RefCell<BTreeMap<String, String>> = RefCell::default();
    static WATCHERS: RefCell<Vec<Watcher>> = RefCell::default();
}

/// What Hyprland has now; none where it runs without skyarch's shortcuts.
pub fn read(hyprland: &Instance) -> Option<Shortcuts> {
    Some(Shortcuts::told(&hyprland.shortcuts().ok()?)?.0)
}

/// Whether `event` tells that there are others now.
pub fn changed(event: &Event) -> bool {
    match event {
        Event::ConfigReloaded => true,
        Event::Other { name, data } => name == "custom" && data == CHANGED,
        _ => false,
    }
}

/// The application that a shortcut of the user's own asks for, by its ID.
pub fn opens(event: &Event) -> Option<&str> {
    match event {
        Event::Other { name, data } if name == "custom" => data.strip_prefix(OPEN),
        _ => None,
    }
}

/// The shortcut whose keys a person pressed in the tour (onboarding/tour.rs), by its name.
pub fn practised(event: &Event) -> Option<&str> {
    match event {
        Event::Other { name, data } if name == "custom" => data.strip_prefix("skyarch-tour "),
        _ => None,
    }
}

/// Takes what Hyprland has, and tells those that say a shortcut.
pub fn show(all: &Shortcuts) {
    let keys = all.shortcuts.iter();
    let keys = keys.map(|one| (one.name.clone(), one.keys.clone()));
    KEYS.set(keys.collect());
    let mut watchers = WATCHERS.take();
    watchers.retain(|shows| shows());
    // One that came meanwhile has shown what is true.
    WATCHERS.with_borrow_mut(|new| new.append(&mut watchers));
}

/// All keys of the shortcut `name`; none where the user turned it off.
pub fn all(name: &str) -> Vec<Keys> {
    let told = KEYS.with_borrow(|keys| keys.get(name).cloned());
    let text = told.or_else(|| {
        let named = NAMED.iter().find(|(one, _)| *one == name);
        named.map(|(_, keys)| (*keys).to_owned())
    });
    text.and_then(|text| Keys::list(&text)).unwrap_or_default()
}

/// The first of them.
fn keys(name: &str) -> Option<Keys> {
    all(name).into_iter().next()
}

/// What is on the caps of the keys to press; empty where the shortcut is off.
pub fn caps(name: &str) -> Vec<String> {
    keys(name).map(|keys| keys.caps()).unwrap_or_default()
}

/// The keys as a line says them: `Super Ctrl Backspace`. None where the shortcut is off.
pub fn said(name: &str) -> Option<String> {
    let caps = caps(name);
    (!caps.is_empty()).then(|| caps.join(" "))
}

/// `words`, and the keys after a dot.
pub fn beside(words: &str, name: &str) -> String {
    match said(name) {
        Some(keys) => format!("{words} · {keys}"),
        None => words.to_owned(),
    }
}

/// As the accessibility tree has them: `Control+Meta+Y`. Empty where the shortcut is off.
pub fn accessible(name: &str) -> String {
    let caps = caps(name);
    let said = caps.iter().map(|cap| match cap.as_str() {
        logo if logo == super_key::cap() => "Meta",
        "Ctrl" => "Control",
        other => other,
    });
    said.collect::<Vec<_>>().join("+")
}

/// Has `say` say the keys on `widget`, now and after each change, for as long as it is there.
pub fn follow<W: IsA<glib::Object>>(widget: &W, say: impl Fn(&W) + 'static) {
    say(widget);
    let widget = widget.downgrade();
    let shows = move || {
        let there = widget.upgrade();
        there.iter().for_each(&say);
        there.is_some()
    };
    WATCHERS.with_borrow_mut(|watchers| watchers.push(Box::new(shows)));
}

#[cfg(test)]
mod tests {
    use skyarch_system::shortcuts::Shortcut;

    use super::*;

    fn has(name: &str, keys: &str) {
        show(&Shortcuts {
            shortcuts: vec![Shortcut {
                name: name.into(),
                keys: keys.into(),
                ..Shortcut::default()
            }],
            ..Shortcuts::default()
        });
    }

    #[test]
    fn the_words_follow_the_users_keys() {
        super_key::as_on_mac(true);
        assert_eq!(said("stop").as_deref(), Some("⌘ Ctrl Backspace"));
        assert_eq!(accessible("approve"), "Meta+Y");
        super_key::as_on_mac(false);
        assert_eq!(said("stop").as_deref(), Some("Super Ctrl Backspace"));
        assert_eq!(accessible("approve"), "Meta+Y");
        has("stop", "CTRL + ALT + F9, SUPER + F9");
        assert_eq!(beside("stop agent", "stop"), "stop agent · Ctrl Alt F9");
        has("apps", "none");
        assert_eq!(
            (beside("Apps", "apps"), accessible("apps")),
            ("Apps".into(), String::new())
        );
    }

    #[test]
    fn the_defaults_are_those_of_the_configuration() {
        let text = concat!(
            include_str!("../../../config/hypr/skyarch.lua"),
            include_str!("../../../config/hypr/hyprland.lua")
        );
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for (name, keys) in NAMED {
            // The screenshots' are made in a row.
            if name.starts_with("screenshot-") {
                continue;
            }
            // Made by a function, with its button.
            if name == "move" {
                assert!(text.contains("arrange(\"move\", 272,"));
                continue;
            }
            let from = [format!("M.bind(\"{name}\""), format!(" bind(\"{name}\"")];
            let from = from.iter().find_map(|bind| text.find(bind)).expect(name);
            let bind = &text[from..];
            let own = bind.split("keys = \"").nth(1).unwrap();
            assert!(
                own.starts_with(&format!("{keys}\"")),
                "{name}: {}",
                &own[..30]
            );
        }
    }

    #[test]
    fn hyprlands_events_are_told_apart() {
        let custom = |data: &str| Event::Other {
            name: "custom".into(),
            data: data.into(),
        };
        assert!(changed(&custom("skyarch-shortcuts")) && !changed(&custom("skyarch-open a")));
        assert_eq!(
            opens(&custom("skyarch-open firefox.desktop")),
            Some("firefox.desktop")
        );
        // A window can have any title.
        let title = Event::Other {
            name: "windowtitle".into(),
            data: "skyarch-open firefox.desktop".into(),
        };
        assert_eq!(opens(&title), None);
        assert_eq!(practised(&custom("skyarch-tour hide")), Some("hide"));
        assert_eq!(practised(&custom("skyarch-tap")), None);
    }
}
