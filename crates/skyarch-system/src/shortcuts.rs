//! The desktop's shortcuts: what there is, which keys a shortcut can have, and the file with those that
//! the user changed.
//!
//! Hyprland has them, from skyarch's Lua configuration (`config/hypr/skyarch.lua`), which gives each a
//! name, its default keys and a description, and tells them again as [`Shortcuts::told`] reads them: there
//! is no other list. What was changed is in `~/.config/skyarch/shortcuts` ([`FILE`]), which that
//! configuration reads. skyarchd alone writes it ([`edited`]), for the settings.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::keys::{Keys, SUPER};
use crate::super_key;

/// The file's name, in skyarch's folder of settings.
pub const FILE: &str = "shortcuts";
/// The name of the kill switch.
const STOP: &str = "stop";
/// The event with which skyarch's Hyprland configuration tells that keys were changed (`custom` events of Hyprland's
/// second socket).
pub const CHANGED: &str = "skyarch-shortcuts";
/// The one with which a shortcut of the user's own has the shell open an application, before its ID.
pub const OPEN: &str = "skyarch-open ";
/// What starts the names of the user's own shortcuts, before the application's ID.
const OPENS: &str = "open ";
const NEW_FILE: &str = "# The shortcuts that you changed in Settings, Shortcuts. All others have skyarch's defaults, as those\n\
                        # do whose line is taken away here.\n";

/// Whether it can be without keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Needed {
    #[default]
    No,
    /// Without it one couldn't get out of something.
    Yes,
    /// It stops the agent or answers its approvals: pressed by hand, with keys held.
    Answers,
}

/// One of skyarch's, or one that the user added.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Shortcut {
    /// What the file calls it.
    pub name: String,
    pub group: String,
    pub description: String,
    pub needed: Needed,
    /// The user's file gives it other keys. Without that, their own Hyprland config may still have taken it away.
    pub changed: bool,
    /// As the file has keys ([`Keys::list`]).
    pub default: String,
    pub keys: String,
}

/// A shortcut that Hyprland has from somewhere else.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Other {
    /// None if they can't be written as [`Keys`].
    pub keys: Option<String>,
    /// What to show for them.
    pub shown: String,
    /// Empty where its configuration doesn't say.
    pub description: String,
    /// It is skyarch's own, and changed elsewhere.
    pub ours: bool,
}

/// All that Hyprland has.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Shortcuts {
    pub shortcuts: Vec<Shortcut>,
    pub others: Vec<Other>,
    /// What is wrong with the file, in sentences.
    pub problems: Vec<String>,
}

/// Which keys to give to which shortcuts, by name; none for the default again. One of the user's own goes with that.
pub type Changes = BTreeMap<String, Option<String>>;

/// What comes of keys that are chosen for a shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    /// It has them already.
    Same,
    Free(Changes),
    /// Another one has them, and can give them up.
    Swap {
        /// What that one does.
        by: String,
        /// The keys that it gets for them; none if it's left without.
        gets: Option<Keys>,
        changes: Changes,
    },
    /// Something has them that can't.
    Taken(String),
    /// They can't be a shortcut, or not this one.
    Refused(String),
}

impl Shortcut {
    pub fn keys(&self) -> Vec<Keys> {
        Keys::list(&self.keys).unwrap_or_default()
    }

    pub fn defaults(&self) -> Vec<Keys> {
        Keys::list(&self.default).unwrap_or_default()
    }

    /// The application that it opens, for one of the user's own.
    pub fn app(&self) -> Option<&str> {
        self.name.strip_prefix(OPENS)
    }

    pub fn is_changed(&self) -> bool {
        self.app().is_none() && self.changed
    }

    /// The default's first keys: they say of which kind all of them are.
    fn kind(&self) -> Option<Keys> {
        self.defaults().into_iter().next()
    }

    /// `pressed` as this one has keys: all of a family for one of them. Or why it can't have them.
    pub fn fitting(&self, pressed: &Keys) -> Result<Keys, String> {
        let kind = self.kind();
        let family = kind.as_ref().and_then(Keys::family);
        let keys = match family {
            Some(family) => pressed.for_family(family).ok_or_else(|| {
                let its = kind.as_ref().map_or_else(String::new, |k| k.caps().pop().unwrap_or_default());
                format!("This one is for all of these keys: {its}. Press one of them, with the keys to hold.")
            })?,
            None if pressed.family().is_some() => return Err("Those are several keys.".into()),
            None => pressed.clone(),
        };
        if let Some(why) = keys.refused() {
            return Err(why);
        }
        let button = |keys: &Keys| keys.key().starts_with("mouse:");
        if family.is_none() && kind.as_ref().is_some_and(button) && !button(&keys) {
            return Err("This one needs a mouse button, with keys to hold.".into());
        }
        if self.needed == Needed::Answers
            && (keys.is_mouse() || keys.count() < 2 || keys.modifiers() == 1)
        {
            return Err("This one needs keys of the keyboard, held together: it must not happen by accident.".into());
        }
        // Apps have the others: Ctrl + C would say yes to whatever is asked just then.
        if self.name == "approve" && keys.modifiers() & SUPER == 0 {
            return Err(format!(
                "This one needs {} held with another key: it says yes.",
                super_key::word()
            ));
        }
        Ok(keys)
    }
}

/// The name of the user's own shortcut that opens the application with this ID (`firefox.desktop`). None for one
/// that can't be written in the file.
pub fn opening(app: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    let id = app.strip_suffix(".desktop")?;
    (!id.is_empty() && app.chars().all(plain)).then(|| format!("{OPENS}{app}"))
}

/// The binding's numbers in what the configuration tells.
type Numbers = BTreeSet<String>;

impl Shortcuts {
    /// What skyarch's configuration told (`skyarch_shortcuts()`), and the numbers of the bindings that are its. None if
    /// that is nothing: Hyprland runs with another configuration, or an older one.
    pub fn told(text: &str) -> Option<(Shortcuts, BTreeSet<String>)> {
        let mut all = Shortcuts::default();
        let mut own = Numbers::new();
        for line in text.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[..] {
                ["problem", problem] => all.problems.push(problem.to_owned()),
                ["quiet", numbers] => own.extend(numbers.split_whitespace().map(str::to_owned)),
                [
                    "shortcut",
                    name,
                    group,
                    needed,
                    changed,
                    default,
                    keys,
                    numbers,
                    description,
                ] => {
                    own.extend(numbers.split_whitespace().map(str::to_owned));
                    all.shortcuts.push(Shortcut {
                        name: name.into(),
                        group: group.into(),
                        description: description.into(),
                        needed: match needed {
                            "answers" => Needed::Answers,
                            "needed" => Needed::Yes,
                            _ => Needed::No,
                        },
                        changed: changed == "changed",
                        default: default.into(),
                        keys: keys.into(),
                    });
                }
                _ => {}
            }
        }
        (!all.shortcuts.is_empty()).then_some((all, own))
    }

    pub fn find(&self, name: &str) -> Option<&Shortcut> {
        self.shortcuts.iter().find(|one| one.name == name)
    }

    /// Which one `name` is, or would be if the user added it.
    fn find_or_new(&self, name: &str) -> Option<Shortcut> {
        self.find(name).cloned().or_else(|| {
            let app = name.strip_prefix(OPENS)?;
            (opening(app)? == name).then(|| Shortcut {
                name: name.into(),
                default: "none".into(),
                keys: "none".into(),
                ..Shortcut::default()
            })
        })
    }

    /// What else has these keys, besides `name`: skyarch's and the user's own shortcuts, and what others do with them.
    fn holders(&self, name: &str, keys: &Keys) -> (Vec<&Shortcut>, Option<&Other>) {
        let has = |one: &&Shortcut| one.name != name && one.keys().iter().any(|k| k.meets(keys));
        let others = |other: &&Other| {
            let its = other.keys.as_deref().and_then(Keys::parse);
            its.is_some_and(|its| its.meets(keys))
        };
        (
            self.shortcuts.iter().filter(has).collect(),
            self.others.iter().find(others),
        )
    }

    /// What comes of `pressed` for the shortcut `name`: in the place of those at `at`, or besides those it has.
    pub fn offer(&self, name: &str, at: Option<usize>, pressed: &Keys) -> Offer {
        let Some(shortcut) = self.find_or_new(name) else {
            return Offer::Refused("That shortcut isn't there any more.".into());
        };
        let keys = match shortcut.fitting(pressed) {
            Ok(keys) => keys,
            Err(why) => return Offer::Refused(why),
        };
        let mut has = shortcut.keys();
        if has.contains(&keys) {
            return Offer::Same;
        }
        let old = at.and_then(|at| has.get(at).cloned());
        match (at, &old) {
            (Some(at), Some(_)) => has[at] = keys.clone(),
            _ => has.push(keys.clone()),
        }
        let mut changes = Changes::from([(name.to_owned(), Some(Keys::written(&has)))]);
        let (holders, other) = self.holders(name, &keys);
        let taken = |by: &str| Offer::Taken(format!("{} is used already: {by}.", keys.words()));
        if let Some(other) = other {
            return taken(match other.description.as_str() {
                "" => "your Hyprland config has a shortcut with it",
                words => words,
            });
        }
        let holder = match holders[..] {
            [] => return Offer::Free(changes),
            // It works while keys are chosen as well.
            [holder] if holder.name == STOP => {
                return Offer::Taken(format!(
                    "{} stops the agent, and has just done so. To use it here, give that shortcut other keys first.",
                    keys.words()
                ));
            }
            [holder] => holder,
            _ => {
                let all: Vec<&str> = holders.iter().map(|h| h.description.as_str()).collect();
                return taken(&all.join(", and "));
            }
        };
        let mut theirs = holder.keys();
        let Some(place) = theirs.iter().position(|k| *k == keys) else {
            // One key of a family's.
            return taken(&holder.description);
        };
        let gets = old.filter(|old| holder.fitting(old).as_ref() == Ok(old));
        match &gets {
            Some(gets) => theirs[place] = gets.clone(),
            None => {
                theirs.remove(place);
            }
        }
        if theirs.is_empty() && (holder.needed != Needed::No || holder.app().is_some()) {
            return Offer::Taken(format!(
                "{} is used already: {}. That one can't be without keys: give it others first.",
                keys.words(),
                holder.description
            ));
        }
        changes.insert(holder.name.clone(), Some(Keys::written(&theirs)));
        // Its old keys may be another one's by hand in the file.
        if let Err(why) = self.with(&changes) {
            return Offer::Taken(why);
        }
        Offer::Swap {
            by: holder.description.clone(),
            gets,
            changes,
        }
    }

    /// What to change so that `name` has its default keys again: also those that have them now go back to theirs.
    pub fn reset(&self, name: &str) -> Changes {
        let mut changes = Changes::from([(name.to_owned(), None)]);
        loop {
            let mut more = Vec::new();
            for shortcut in changes.keys().filter_map(|name| self.find(name)) {
                for keys in shortcut.defaults() {
                    let (holders, _) = self.holders(&shortcut.name, &keys);
                    more.extend(holders.iter().map(|holder| holder.name.clone()));
                }
            }
            let before = changes.len();
            changes.extend(more.into_iter().map(|name| (name, None)));
            if changes.len() == before {
                return changes;
            }
        }
    }

    /// Everything as skyarch has it, but for one whose keys are the talk key's now; the user's own shortcuts stay where
    /// their keys are free then.
    pub fn reset_all(&self) -> Changes {
        // What talks or drops what is said keeps its keys.
        let talks = |one: &Shortcut| {
            let theirs = self.others.iter().filter(|other| other.ours);
            let theirs: Vec<Keys> = theirs
                .filter_map(|other| Keys::parse(other.keys.as_deref()?))
                .collect();
            one.defaults()
                .iter()
                .any(|keys| theirs.iter().any(|its| its.meets(keys)))
        };
        let changed = self.shortcuts.iter();
        let changed = changed.filter(|one| one.is_changed() && !talks(one));
        let mut changes: Changes = changed.map(|one| (one.name.clone(), None)).collect();
        for name in changes.keys().cloned().collect::<Vec<_>>() {
            changes.extend(self.reset(&name));
        }
        changes
    }

    /// Which keys the changed ones have then; or why it can't be, as a sentence.
    pub fn with(&self, changes: &Changes) -> Result<BTreeMap<String, Vec<Keys>>, String> {
        let mut after = BTreeMap::new();
        for (name, keys) in changes {
            let shortcut = self.find_or_new(name).ok_or("There is no such shortcut.")?;
            let own = shortcut.app().is_some();
            let Some(keys) = keys else {
                after.insert(name.clone(), shortcut.defaults());
                continue;
            };
            let keys = Keys::list(keys).ok_or("Those aren't keys.")?;
            if keys.is_empty() && (own || shortcut.needed != Needed::No) {
                return Err(format!("“{}” can't be without keys.", shortcut.description));
            }
            for one in &keys {
                // As it would be written for them.
                if shortcut.fitting(one)? != *one {
                    return Err("Those keys aren't of its kind.".into());
                }
            }
            after.insert(name.clone(), keys);
        }
        for (name, keys) in &after {
            for one in keys {
                let (holders, other) = self.holders(name, one);
                let still = holders.iter().find(|h| !after.contains_key(&h.name));
                let new = after
                    .iter()
                    .find(|(other, keys)| *other != name && keys.iter().any(|k| k.meets(one)));
                let new = new.and_then(|(name, _)| self.find(name));
                // The defaults are there whatever else the user's configuration binds; but the key to talk with is for that alone.
                let other = other.filter(|other| other.ours || changes[name].is_some());
                let by = still.map(|h| h.description.as_str());
                let by = by.or(new.map(|h| h.description.as_str()));
                if let Some(by) = by.or(other.map(|other| other.description.as_str())) {
                    return Err(format!("{} is used already: {by}.", one.words()));
                }
            }
        }
        Ok(after)
    }
}

/// The name and the keys in a line of the file; none in a comment, or something else.
fn entry(line: &str) -> Option<(String, &str)> {
    let (name, keys) = line.split_once('=')?;
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty() && !name.starts_with('#')).then_some((name, keys.trim()))
}

/// The file's text with the changed ones as `after` has them, and everything else in it as it was. Those of `all` that
/// have their default keys aren't written, so that they follow an update.
pub fn edited(text: &str, all: &Shortcuts, after: &BTreeMap<String, Vec<Keys>>) -> String {
    let mut left: BTreeMap<&str, String> = after
        .iter()
        .filter(|(name, keys)| match all.find(name) {
            Some(shortcut) => **keys != shortcut.defaults(),
            None => !keys.is_empty(),
        })
        .map(|(name, keys)| (name.as_str(), format!("{name} = {}\n", Keys::written(keys))))
        .collect();
    let mut new = String::new();
    for line in text.lines() {
        match entry(line) {
            Some((name, _)) if after.contains_key(&name) => {
                // A second line for it would win.
                new.extend(left.remove(name.as_str()));
            }
            _ => {
                new.push_str(line);
                new.push('\n');
            }
        }
    }
    if new.is_empty() {
        new.push_str(NEW_FILE);
    }
    new.extend(left.into_values());
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str, needed: Needed, default: &str, keys: &str) -> Shortcut {
        Shortcut {
            name: name.into(),
            group: "windows".into(),
            description: format!("Do {name}"),
            needed,
            changed: default != keys,
            default: default.into(),
            keys: keys.into(),
        }
    }

    fn all() -> Shortcuts {
        Shortcuts {
            shortcuts: vec![
                one("close", Needed::Yes, "SUPER + C", "SUPER + C"),
                one("files", Needed::No, "SUPER + E", "SUPER + E"),
                one(
                    "hide",
                    Needed::No,
                    "SUPER + M, SUPER + H",
                    "SUPER + M, SUPER + H",
                ),
                one(
                    "stop",
                    Needed::Answers,
                    "SUPER + CTRL + BackSpace",
                    "SUPER + CTRL + BackSpace",
                ),
                one("workspace", Needed::No, "SUPER + digits", "SUPER + digits"),
                one("move", Needed::No, "SUPER + mouse:272", "SUPER + mouse:272"),
                one("apps", Needed::No, "SUPER + a", "SUPER + a"),
            ],
            others: vec![Other {
                keys: Some("SUPER + g".into()),
                ..Other::default()
            }],
            problems: Vec::new(),
        }
    }

    fn keys(text: &str) -> Keys {
        Keys::parse(text).unwrap()
    }

    fn change(pairs: &[(&str, Option<&str>)]) -> Changes {
        let owned =
            |(name, keys): &(&str, Option<&str>)| (name.to_string(), keys.map(str::to_owned));
        pairs.iter().map(owned).collect()
    }

    /// As they are after `changes`.
    fn after(mut all: Shortcuts, changes: &Changes) -> Shortcuts {
        for (name, keys) in all.with(changes).unwrap() {
            match all.shortcuts.iter_mut().find(|one| one.name == name) {
                Some(shortcut) => {
                    shortcut.keys = Keys::written(&keys);
                    shortcut.changed = shortcut.keys != shortcut.default;
                }
                None => all
                    .shortcuts
                    .push(one(&name, Needed::No, "none", &Keys::written(&keys))),
            }
        }
        all.shortcuts
            .retain(|one| one.app().is_none() || one.keys != "none");
        all
    }

    #[test]
    fn what_hyprland_tells_is_read() {
        let text = "problem\tLine 2 isn't understood.\nquiet\t7 8\n\
                    shortcut\tclose\twindows\tneeded\tchanged\tSUPER + C\tSUPER + W\t3 4\tClose the window\n\
                    something\tnew";
        let (all, numbers) = Shortcuts::told(text).unwrap();
        assert_eq!(all.problems, ["Line 2 isn't understood."]);
        assert_eq!(all.shortcuts[0].needed, Needed::Yes);
        assert!(all.shortcuts[0].is_changed());
        assert_eq!(
            numbers.into_iter().collect::<Vec<_>>(),
            ["3", "4", "7", "8"]
        );
        assert_eq!(Shortcuts::told(""), None);
        assert_eq!(Shortcuts::told("error: no such function"), None);
    }

    #[test]
    fn free_keys_are_given_in_the_place_of_the_old_ones_or_besides() {
        let all = all();
        let free = |name: &str, at, pressed: &str| match all.offer(name, at, &keys(pressed)) {
            Offer::Free(changes) => changes[name].clone().unwrap(),
            other => panic!("{other:?}"),
        };
        assert_eq!(free("hide", Some(1), "SUPER + z"), "SUPER + M, SUPER + z");
        assert_eq!(
            free("hide", None, "SUPER + z"),
            "SUPER + M, SUPER + H, SUPER + z"
        );
        assert_eq!(free("apps", None, "SUPER"), "SUPER + a, SUPER");
        // All ten, by one of them.
        assert_eq!(
            free("workspace", Some(0), "CTRL + ALT + 7"),
            "CTRL + ALT + digits"
        );
        assert_eq!(
            free("open firefox.desktop", None, "SUPER + F1"),
            "SUPER + F1"
        );
        assert_eq!(all.offer("close", Some(0), &keys("super + c")), Offer::Same);
    }

    #[test]
    fn keys_in_use_are_swapped_where_both_can_have_them() {
        let all = all();
        let Offer::Swap { by, gets, changes } = all.offer("close", Some(0), &keys("SUPER + e"))
        else {
            panic!();
        };
        assert_eq!((by.as_str(), gets), ("Do files", Some(keys("SUPER + C"))));
        let then = after(all.clone(), &changes);
        assert_eq!(then.find("close").unwrap().keys, "SUPER + e");
        assert_eq!(then.find("files").unwrap().keys, "SUPER + C");
        // One of two, for one that gives nothing for it.
        let Offer::Swap { gets, changes, .. } = all.offer("apps", None, &keys("SUPER + h")) else {
            panic!();
        };
        assert_eq!(gets, None);
        assert_eq!(changes["hide"].as_deref(), Some("SUPER + M"));
        // A drag can't have a letter: it goes without.
        let swap = all.offer("files", Some(0), &keys("SUPER + mouse:272"));
        assert!(matches!(swap, Offer::Swap { gets: None, .. }), "{swap:?}");
        for (name, at, pressed) in [
            ("apps", None, "SUPER + c"),
            ("files", Some(0), "SUPER + g"),
            ("files", Some(0), "SUPER + 3"),
        ] {
            let offer = all.offer(name, at, &keys(pressed));
            assert!(matches!(offer, Offer::Taken(_)), "{pressed}: {offer:?}");
        }
    }

    #[test]
    fn some_are_never_without_keys_and_answers_need_a_hand() {
        let all = all();
        for name in ["close", "stop"] {
            assert!(all.with(&change(&[(name, Some("none"))])).is_err());
        }
        assert!(all.with(&change(&[("hide", Some("none"))])).is_ok());
        for pressed in ["F9", "SUPER", "SUPER + mouse:275", "SHIFT + F9", "x"] {
            let offer = all.offer("stop", Some(0), &keys(pressed));
            assert!(matches!(offer, Offer::Refused(_)), "{pressed}: {offer:?}");
        }
        let mut with_yes = all.clone();
        with_yes.shortcuts.push(Shortcut {
            name: "approve".into(),
            needed: Needed::Answers,
            default: "SUPER + y".into(),
            keys: "SUPER + y".into(),
            ..Shortcut::default()
        });
        for (pressed, taken) in [
            ("CTRL + c", false),
            ("CTRL + ALT + y", false),
            ("SUPER + j", true),
        ] {
            let offer = with_yes.offer("approve", Some(0), &keys(pressed));
            assert_eq!(
                !matches!(offer, Offer::Refused(_)),
                taken,
                "{pressed}: {offer:?}"
            );
        }
        let refused = |name: &str, pressed: &str| {
            matches!(all.offer(name, Some(0), &keys(pressed)), Offer::Refused(_))
        };
        assert!(
            refused("workspace", "SUPER + x")
                && refused("move", "SUPER + x")
                && refused("nothing", "SUPER + x")
        );
        for bad in ["open ../x.desktop", "open x", "open a b.desktop", "nothing"] {
            assert!(
                all.with(&change(&[(bad, Some("SUPER + x"))])).is_err(),
                "{bad}"
            );
        }
        // What the page wouldn't offer isn't taken from anybody else either.
        for (name, keys) in [
            ("files", "SUPER + c"),
            ("files", "SUPER + g"),
            ("files", "e"),
            ("workspace", "SUPER + 1"),
        ] {
            assert!(all.with(&change(&[(name, Some(keys))])).is_err(), "{keys}");
        }
        assert!(
            all.with(&change(&[
                ("files", Some("SUPER + z")),
                ("apps", Some("SUPER + z"))
            ]))
            .is_err()
        );
    }

    #[test]
    fn a_reset_takes_along_who_has_the_keys_now() {
        let all = all();
        let Offer::Swap { changes, .. } = all.offer("close", Some(0), &keys("SUPER + e")) else {
            panic!();
        };
        let mut then = after(all.clone(), &changes);
        assert_eq!(
            then.reset("files"),
            change(&[("close", None), ("files", None)])
        );
        assert_eq!(after(then.clone(), &then.reset("files")), all);
        then = after(
            all.clone(),
            &change(&[
                ("hide", Some("none")),
                ("open x.desktop", Some("SUPER + m")),
            ]),
        );
        assert_eq!(
            then.reset("hide"),
            change(&[("hide", None), ("open x.desktop", None)])
        );
        assert_eq!(after(then.clone(), &then.reset_all()), all);
        then = after(
            all.clone(),
            &change(&[("open x.desktop", Some("SUPER + F1"))]),
        );
        assert!(then.reset_all().is_empty());
    }

    #[test]
    fn the_talk_key_and_the_kill_switch_are_nobody_elses() {
        let mut all = all();
        let taken =
            |all: &Shortcuts, pressed: &str| match all.offer("files", Some(0), &keys(pressed)) {
                Offer::Taken(why) => why,
                other => panic!("{other:?}"),
            };
        assert!(taken(&all, "SUPER + CTRL + BackSpace").contains("has just done so"));
        let talks = |keys: &str| Other {
            keys: Some(keys.into()),
            description: "Talk to the agent".into(),
            ours: true,
            ..Other::default()
        };
        all.others.push(talks("SUPER + t"));
        assert!(taken(&all, "SUPER + t").contains("Talk to the agent"));
        // The right Super key talks, so a tap of it can't open anything.
        all.others = vec![talks("SUPER + Super_R")];
        assert!(taken(&all, "SUPER").contains("Talk to the agent"));
        // Nor does a default come back that is the talk key now.
        all = after(all, &change(&[("files", Some("SUPER + z"))]));
        all.others = vec![talks("SUPER + e")];
        assert!(all.with(&change(&[("files", None)])).is_err());
        assert!(all.reset_all().is_empty());
    }

    #[test]
    fn only_the_changed_lines_of_the_file_are_touched() {
        let all = all();
        let write = |text: &str, changes: &[(&str, Option<&str>)]| {
            edited(text, &all, &all.with(&change(changes)).unwrap())
        };
        let new = write(
            "",
            &[
                ("files", Some("SUPER + z")),
                ("open x.desktop", Some("SUPER + F1")),
            ],
        );
        assert!(
            new.starts_with("# ")
                && new.ends_with("files = SUPER + z\nopen x.desktop = SUPER + F1\n"),
            "{new}"
        );
        let theirs = "# mine\nlater-version = SUPER + k\nfiles=SUPER+z\n???\nfiles = SUPER + F2\nopen  x.desktop = SUPER + F1";
        assert_eq!(
            write(theirs, &[("files", Some("SUPER + p"))]),
            "# mine\nlater-version = SUPER + k\nfiles = SUPER + p\n???\nopen  x.desktop = SUPER + F1\n"
        );
        // The default isn't kept, whichever way it came back.
        for files in [None, Some("SUPER + e")] {
            assert_eq!(
                write(theirs, &[("files", files), ("open x.desktop", None)]),
                "# mine\nlater-version = SUPER + k\n???\n"
            );
        }
    }
}
