//! `skyarch icons`: what a developer agent draws icons for apps with, when the person started it for that
//! (`skyarch_draw::guide`).
//!
//! `list` tells of the installed apps and shows their icons, `draft` takes drawings into a draft and shows what became of
//! them, and `show` opens the draft for the person. They reach the drafts ([`Drafts`]) and nothing else: no set, no icon
//! theme and no setting. A draft becomes a set by the person's click in Settings, Icons, and nothing here has another way
//! to it.
//!
//! What an agent sends is checked before it is kept, and only what the checker wrote itself is drawn, by a confined
//! program (`skyarch_draw::render`). An icon goes by the key of an app that is installed; no other name is taken.
//!
//! It is a command, and not a server for the agent, so that every developer agent can use it as it is.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use clap::Subcommand;
use serde::Deserialize;
use skyarch_apps::kinds::KINDS;
use skyarch_apps::{App, Apps};
use skyarch_draw::drafts::Manner;
use skyarch_draw::sheet::{self, Item, Look, Measure};
use skyarch_draw::{Color, Draft, Drafts, Drawing, Style, Themes, guide};
use skyarch_hypr::Instance;
use skyarch_icons::key::{self, Key};
use skyarch_icons::{Set, Sets};

/// The longest file of drawings.
const LONGEST: u64 = 1 << 20;
/// The most icons in one call, so that their picture shows each of them large.
const MOST_AT_ONCE: usize = 8;
/// The most pictures that a list of the apps comes with.
const MOST_SHEETS: usize = 2;
/// How far an icon's weight may be from the others' before that is said, in percent of theirs.
const UNEVEN: u32 = 40;

/// Where all of it is.
struct Place {
    apps: Apps,
    sets: Sets,
    drafts: Drafts,
}

#[derive(Debug, Subcommand)]
pub enum IconsCommand {
    /// The installed apps, the sets and the drafts, with a picture of the icons.
    List {
        /// A set, by its ID: what it has, and its style.
        #[arg(long)]
        set: Option<String>,
        /// A draft, by its ID, in the same way.
        #[arg(long)]
        draft: Option<String>,
        /// Only these apps, larger, and how they are drawn now.
        apps: Vec<String>,
    },
    /// Put what a JSON file has into a draft, and get a picture of it.
    Draft {
        /// The file; `-` reads it from standard input.
        file: PathBuf,
    },
    /// Show a draft to the person.
    Show {
        /// Its ID.
        draft: String,
    },
}

/// What a command gave.
#[derive(Debug, Default)]
struct Gave {
    text: String,
    /// The rules, the frame and the colours.
    manner: Option<String>,
    /// PNG.
    pictures: Vec<Vec<u8>>,
}

/// Does `command`, for an agent that was started for icons and for no other.
pub fn run(out: &mut impl Write, command: IconsCommand) -> Result<(), Box<dyn Error>> {
    if std::env::var_os(guide::GIVEN).is_none() {
        return Err("this is for a developer agent that was started to draw icons: in the search card, turn to the developer \
                    agent and choose “skyarch icons”, or use the buttons in Settings, Icons"
            .into());
    }
    let place = Place::here()?;
    let (name, gave) = match command {
        IconsCommand::List { set, draft, apps } => {
            ("list", place.list(set.as_deref(), draft.as_deref(), &apps)?)
        }
        IconsCommand::Draft { file } => ("draft", place.draft(asked(&file)?)?),
        IconsCommand::Show { draft } => {
            let draft = place.draft_called(&draft)?;
            if draft.icons.is_empty() {
                return Err("nothing is drawn in it yet".into());
            }
            writeln!(out, "{}", shown(open(&draft.id)))?;
            return Ok(());
        }
    };
    write!(out, "{}", gave.text)?;
    if let Some(manner) = &gave.manner {
        writeln!(out, "{manner}")?;
    }
    let pictures = place.drafts.keep_pictures(name, &gave.pictures)?;
    for picture in pictures {
        writeln!(out, "Look at this picture: {}", picture.display())?;
    }
    Ok(())
}

fn asked(file: &Path) -> Result<DraftAsked, String> {
    let read = |from: &mut dyn Read| -> io::Result<String> {
        let mut text = String::new();
        from.take(LONGEST + 1).read_to_string(&mut text)?;
        Ok(text)
    };
    let text = match file.to_str() {
        Some("-") => read(&mut io::stdin()),
        _ => fs::File::open(file).and_then(|mut file| read(&mut file)),
    };
    let text = text.map_err(|e| format!("{} can't be read: {e}", file.display()))?;
    if text.len() as u64 > LONGEST {
        return Err("not drawn: the file is longer than 1 MB".into());
    }
    serde_json::from_str(&text)
        .map_err(|e| format!("{} isn't as it has to be: {e}", file.display()))
}

/// Opens the draft called `id` in the settings. Hyprland starts them: they are the person's, and no program of the agent's.
fn open(id: &str) -> Result<(), String> {
    let settings = std::env::current_exe().map(|own| own.with_file_name("skyarch-settings"));
    let settings = settings.ok().filter(|program| program.exists());
    let settings = settings.map_or("skyarch-settings".into(), |s| {
        s.to_string_lossy().into_owned()
    });
    // An ID that names a folder is plain.
    let command = format!("'{}' icons '{id}'", settings.replace('\'', "'\\''"));
    let hyprland = Instance::find().map_err(|e| e.to_string())?;
    hyprland.exec(&command).map_err(|e| e.to_string())
}

fn shown(opened: Result<(), String>) -> String {
    let what = match opened {
        Ok(()) => "The draft opens for the user in Settings, Icons.".to_owned(),
        Err(e) => format!(
            "The settings can't be opened from here ({e}). Ask the user to open Settings, Icons: the draft is there."
        ),
    };
    format!(
        "{what} Nothing changes until they click Use there: that is theirs alone, so don't look for a way to do it, and \
         don't say that the icons are in use."
    )
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct DraftAsked {
    draft: String,
    name: String,
    set: String,
    themes: Option<Themes>,
    style: Option<Style>,
    icons: Vec<One>,
}

/// An icon as an agent sends it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct One {
    app: String,
    #[serde(default)]
    back: String,
    icon: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    colors: Vec<Color>,
}

/// An installed app's icon.
struct Known {
    key: Key,
    name: String,
    /// What it is, as far as its entry says.
    about: String,
    /// What else it may be called: its ID, and the apps that share the icon.
    also: Vec<String>,
    /// What it is the person's default app for, as Settings, Default apps calls it.
    default: Vec<String>,
    icon: Option<String>,
}

impl Place {
    fn here() -> Result<Place, String> {
        let home = "there is no home folder";
        Ok(Place {
            apps: Apps::load(),
            sets: Sets::here().ok_or(home)?,
            drafts: Drafts::here().ok_or(home)?,
        })
    }

    fn known(&self) -> Vec<Known> {
        let mut about: BTreeMap<Key, (String, Vec<String>)> = BTreeMap::new();
        for app in self.apps.all().iter().filter(|app| !app.no_display) {
            let Some(key) = Key::of(app) else { continue };
            let (what, also) = about.entry(key).or_default();
            if what.is_empty() {
                let kinds = || app.categories.iter().filter(|kind| !kind.starts_with("X-"));
                let kinds = || kinds().take(3).cloned().collect::<Vec<_>>().join(", ");
                *what = app.generic_name.clone().unwrap_or_else(kinds);
            }
            also.push(app.id.trim_end_matches(".desktop").to_owned());
        }
        let mut defaults: BTreeMap<Key, Vec<String>> = BTreeMap::new();
        let mut is_default = |app: Option<&App>, kind: &str| {
            if let Some(key) = app.and_then(Key::of) {
                defaults
                    .entry(key)
                    .or_default()
                    .push(kind.to_lowercase().replace("pdf", "PDF"));
            }
        };
        for kind in KINDS {
            is_default(self.apps.default_for(kind.types[0]), kind.name);
        }
        is_default(self.apps.terminal(), "Terminal");
        let all =
            key::installed(&self.apps, |app| app.id.starts_with("ai.skyarch.Agent.")).into_iter();
        all.map(|named| {
            let (what, mut also) = about.remove(&named.key).unwrap_or_default();
            also.extend(named.others);
            Known {
                default: defaults.remove(&named.key).unwrap_or_default(),
                key: named.key,
                name: named.name,
                about: what,
                also,
                icon: named.icon,
            }
        })
        .collect()
    }

    /// The set called `id`, which may also be its name.
    fn set(&self, id: &str) -> Result<Set, String> {
        let all = || self.sets.all();
        self.sets
            .find(id)
            .or_else(|| {
                all()
                    .into_iter()
                    .find(|set| set.name.eq_ignore_ascii_case(id))
            })
            .ok_or_else(|| {
                let ids: Vec<String> = all().into_iter().map(|set| set.id).collect();
                format!("there is no set {id:?}: there are {}", listed(&ids))
            })
    }

    fn draft_called(&self, id: &str) -> Result<Draft, String> {
        self.drafts.find(id).ok_or_else(|| {
            let ids: Vec<String> = self
                .drafts
                .all()
                .into_iter()
                .map(|draft| draft.id)
                .collect();
            format!("there is no draft {id:?}: there are {}", listed(&ids))
        })
    }

    fn list(
        &self,
        set: Option<&str>,
        draft: Option<&str>,
        apps: &[String],
    ) -> Result<Gave, String> {
        let known = self.known();
        let set = set.and_then(given).map(|id| self.set(id)).transpose()?;
        let draft = draft
            .and_then(given)
            .map(|id| self.draft_called(id))
            .transpose()?;
        let (shown, unknown) = chosen(&known, apps);
        let mut text = String::new();
        if !unknown.is_empty() {
            text += &format!(
                "Not installed, or not an app with an icon: {}.\n",
                unknown.join(", ")
            );
        }
        text += "Apps, each with the name that its icon goes by:\n";
        for (at, app) in shown.iter().enumerate() {
            let has = |has: bool, what: &str| {
                if has {
                    format!(", in the {what}")
                } else {
                    String::new()
                }
            };
            let in_set = set
                .as_ref()
                .is_some_and(|set| set.icons.contains_key(&app.key));
            let in_draft = draft
                .as_ref()
                .is_some_and(|draft| draft.icons.contains_key(app.key.as_str()));
            text += &format!(
                "{} {}: {}{}{}{}{}\n",
                at + 1,
                app.key,
                app.name,
                if app.about.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", app.about)
                },
                match app.default.is_empty() {
                    true => String::new(),
                    false => format!(", the default {}", app.default.join(" and ")),
                },
                has(in_set, "set"),
                has(in_draft, "draft"),
            );
        }
        text += &self.what_there_is(&known);
        let manner = match (&draft, &set) {
            (Some(draft), _) => Some(Manner {
                style: draft.style.clone(),
                icons: draft
                    .icons
                    .iter()
                    .map(|(key, d)| (key.clone(), d.drawing.clone()))
                    .collect(),
            }),
            (None, Some(set)) => Manner::of(set),
            _ => None,
        };
        // The shapes of a few, to go on from.
        if let Some(manner) = &manner
            && !apps.is_empty()
        {
            for app in shown.iter().take(MOST_AT_ONCE) {
                if let Some(drawing) = manner.icons.get(app.key.as_str()) {
                    let shapes = serde_json::to_string(drawing).unwrap_or_default();
                    text += &format!("How {} is drawn now: {shapes}\n", app.key);
                }
            }
        } else if let Some(manner) = &manner {
            // Two show how it is meant.
            for (key, drawing) in manner.icons.iter().take(2) {
                let shapes = serde_json::to_string(drawing).unwrap_or_default();
                text += &format!("An example, {key}: {shapes}\n");
            }
        }
        if set.is_some() && manner.is_none() {
            text +=
                "This set wasn't drawn here, so there are no rules for it: go by the picture.\n";
        }
        let looks = |app: &&Known| {
            let drawn = draft
                .as_ref()
                .map(|draft| of_draft(draft, app.key.as_str()));
            let drawn = drawn.filter(|looks| looks.iter().any(Option::is_some));
            let in_set = || set.as_ref().and_then(|set| of_set(set, &app.key));
            let own = || {
                let own = app.icon.as_deref().and_then(sheet::own_icon);
                let own = own.and_then(|path| Look::own(&path));
                [own.clone(), own]
            };
            Item {
                name: app.name.clone(),
                looks: drawn.or_else(in_set).unwrap_or_else(own),
            }
        };
        let items: Vec<Item> = shown.iter().map(looks).collect();
        let mut gave = Gave {
            manner: manner.map(|manner| told_style(&manner.style)),
            ..Gave::default()
        };
        if !apps.is_empty() && items.len() <= sheet::CLOSE {
            picture(&mut gave, &mut text, sheet::close(&items));
        } else {
            for (at, items) in items.chunks(sheet::MANY).take(MOST_SHEETS).enumerate() {
                picture(
                    &mut gave,
                    &mut text,
                    sheet::overview(items, at * sheet::MANY + 1),
                );
            }
        }
        gave.text = text;
        Ok(gave)
    }

    /// The sets and the drafts, in a line each.
    fn what_there_is(&self, known: &[Known]) -> String {
        let lacks = |has: &dyn Fn(&Known) -> bool| {
            let lacks: Vec<&str> = known
                .iter()
                .filter(|a| !has(a))
                .map(|a| a.key.as_str())
                .collect();
            match lacks.is_empty() {
                true => "has an icon for every app".to_owned(),
                false => format!("lacks {}", lacks.join(", ")),
            }
        };
        let mut text = String::new();
        for set in self.sets.all() {
            let whose = if set.shipped {
                ", comes with skyarch"
            } else {
                ""
            };
            let lacks = lacks(&|app| set.icons.contains_key(&app.key));
            text += &format!("Set {} ({}{whose}): {lacks}\n", set.id, set.name);
        }
        for draft in self.drafts.all().iter().take(5) {
            let has: Vec<&str> = draft.icons.keys().map(String::as_str).collect();
            let has = match has.is_empty() {
                true => "is empty".to_owned(),
                false => format!("has {}", has.join(", ")),
            };
            let of = draft
                .set
                .as_ref()
                .map(|set| format!(", for the set {set}"))
                .unwrap_or_default();
            text += &format!("Draft {} ({}{of}): {has}\n", draft.id, draft.name);
        }
        text
    }

    fn draft(&self, asked: DraftAsked) -> Result<Gave, String> {
        if asked.icons.len() > MOST_AT_ONCE {
            return Err(format!(
                "not drawn: at most {MOST_AT_ONCE} icons in one call"
            ));
        }
        let known = self.known();
        let mut text = String::new();
        let mut draft = match given(&asked.draft) {
            Some(id) => {
                let mut draft = self.draft_called(id)?;
                if let Some(themes) = asked.themes {
                    draft.themes = themes;
                }
                if let Some(style) = asked.style {
                    let gone = draft
                        .restyle(style)
                        .map_err(|why| format!("not changed: {why}"))?;
                    for (name, why) in gone {
                        text += &format!(
                            "{name} doesn't go with the new style, so draw it again: {why}\n"
                        );
                    }
                }
                draft
            }
            None => {
                let set = given(&asked.set).map(|id| self.set(id)).transpose()?;
                let of_set = || set.as_ref().and_then(Manner::of).map(|manner| manner.style);
                let style = asked.style.or_else(of_set).ok_or(
                    "a new draft needs a style: its notes, a frame with {icon} in it, and the colours",
                )?;
                let named = set.as_ref().map(|set| set.name.as_str());
                let name = given(&asked.name).or(named).unwrap_or("My icons");
                Draft::new(name, set.as_ref(), asked.themes.unwrap_or_default(), style)
                    .map_err(|why| format!("no draft was made: {why}"))?
            }
        };
        let mut drawn: Vec<(Key, String)> = Vec::new();
        let mut refused = Vec::new();
        for one in asked.icons {
            let Some(app) = find(&known, &one.app) else {
                refused.push(format!(
                    "{}: no such app is installed: take the names that `skyarch icons list` gives",
                    one.app
                ));
                continue;
            };
            let One {
                back,
                icon,
                detail,
                colors,
                ..
            } = one;
            match draft.put(
                &app.key,
                &app.name,
                Drawing {
                    back,
                    icon,
                    detail,
                    colors,
                },
            ) {
                Ok(()) => drawn.push((app.key.clone(), app.name.clone())),
                Err(why) => refused.push(format!("{}: {why}", app.key)),
            }
        }
        self.drafts
            .save(&mut draft)
            .map_err(|e| format!("the draft can't be kept: {e}"))?;
        let names = |of: &[(Key, String)]| {
            of.iter()
                .map(|(_, name)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        text = format!(
            "Draft {} has {} icons now.\n{text}",
            draft.id,
            draft.icons.len()
        );
        if !drawn.is_empty() {
            text += &format!("Drawn: {}.\n", names(&drawn));
        }
        for refused in &refused {
            text += &format!("Not drawn, {refused}\n");
        }
        // The set's other icons stand beside them, where it is for one: that is what they have to go with.
        let set = draft.set.as_deref().and_then(|id| self.sets.find(id));
        let of = |app: &Known| {
            let drawn = of_draft(&draft, app.key.as_str());
            let looks = match drawn.iter().any(Option::is_some) {
                true => drawn,
                false => of_set(set.as_ref()?, &app.key)?,
            };
            Some(Item {
                name: app.name.clone(),
                looks,
            })
        };
        let mut gave = Gave::default();
        if drawn.is_empty() && refused.is_empty() {
            let items: Vec<Item> = known.iter().filter_map(of).collect();
            for (at, items) in items.chunks(sheet::MANY).take(MOST_SHEETS).enumerate() {
                picture(
                    &mut gave,
                    &mut text,
                    sheet::overview(items, at * sheet::MANY + 1),
                );
            }
        } else if !drawn.is_empty() {
            let here = known
                .iter()
                .filter(|app| drawn.iter().any(|(key, _)| *key == app.key));
            let items: Vec<Item> = here.filter_map(of).collect();
            picture(&mut gave, &mut text, sheet::close(&items));
        }
        text += &measured(&draft, &drawn);
        let lacks: Vec<&str> = known.iter().map(|app| app.key.as_str()).collect();
        let has = |key: &&str| draft.icons.contains_key(*key);
        let lacks: Vec<&str> = lacks.into_iter().filter(|key| !has(key)).collect();
        text += &match lacks.is_empty() {
            true => "It has an icon for every app.\n".to_owned(),
            false => format!(
                "The other apps keep the icons they have, which is fine unless the user wished for all: {}.\n",
                lacks.join(", ")
            ),
        };
        gave.text = text;
        Ok(gave)
    }
}

/// What was written, if anything was.
fn given(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|text| !text.is_empty())
}

fn listed(ids: &[String]) -> String {
    match ids {
        [] => "none".to_owned(),
        ids => ids.join(", "),
    }
}

/// The app that an agent calls `name`: by its icon's name, its ID or its own name.
fn find<'k>(known: &'k [Known], name: &str) -> Option<&'k Known> {
    let name = name.trim().trim_end_matches(".desktop");
    let same = |other: &str| other.eq_ignore_ascii_case(name);
    known
        .iter()
        .find(|app| app.key.as_str() == name)
        .or_else(|| {
            known
                .iter()
                .find(|app| same(&app.name) || app.also.iter().any(|also| same(also)))
        })
}

/// Those of `names`, or all without any; and the names that are no app's.
fn chosen<'k>(known: &'k [Known], names: &[String]) -> (Vec<&'k Known>, Vec<String>) {
    if names.is_empty() {
        return (known.iter().collect(), Vec::new());
    }
    let mut shown: Vec<&Known> = Vec::new();
    let mut unknown = Vec::new();
    for name in names {
        match find(known, name) {
            Some(app) if shown.iter().any(|shown| shown.key == app.key) => {}
            Some(app) => shown.push(app),
            None => unknown.push(name.clone()),
        }
    }
    (shown, unknown)
}

fn of_draft(draft: &Draft, key: &str) -> [Option<Look>; 2] {
    [false, true].map(|dark| draft.picture(key, dark).map(Look::Checked))
}

fn of_set(set: &Set, key: &Key) -> Option<[Option<Look>; 2]> {
    let icon = set.icons.get(key)?;
    let looks = [false, true].map(|dark| icon.picture(dark).and_then(Look::of));
    looks.iter().any(Option::is_some).then_some(looks)
}

/// Adds a picture to what is given, or says why there is none: the drawings are kept all the same.
fn picture(gave: &mut Gave, text: &mut String, drawn: Result<Vec<u8>, String>) {
    match drawn {
        Ok(png) => gave.pictures.push(png),
        Err(why) => *text += &format!("There is no picture to look at: {why}.\n"),
    }
}

fn told_style(style: &Style) -> String {
    let colors: Vec<String> = style
        .colors
        .iter()
        .map(|color| match color.dark.as_str() {
            "" => format!("{{{}}} {}", color.name, color.light),
            dark => format!("{{{}}} {}, dark {dark}", color.name, color.light),
        })
        .collect();
    format!(
        "Notes:\n{}\nFrame:\n{}\nColours: {}",
        style.notes.trim(),
        style.frame.trim(),
        colors.join("; ")
    )
}

/// The size and weight of each icon's shapes, and which stand out from the others. Empty where that can't be told.
fn measured(draft: &Draft, drawn: &[(Key, String)]) -> String {
    let dark = draft.themes == Themes::Dark;
    // With what the frame adds to the shapes, without that, and the bare frame.
    let pictures: Vec<(&String, [String; 3])> = draft
        .icons
        .iter()
        .take(sheet::MANY)
        .filter_map(|(key, one)| {
            let with = draft.picture(key, dark)?;
            // The same frame in the same colours, with nothing to see in it.
            let nothing = Drawing {
                icon: r#"<rect width="0" height="0"/>"#.into(),
                colors: one.drawing.colors.clone(),
                ..Drawing::default()
            };
            let alone = skyarch_draw::compose(&draft.style.once(), &one.drawing, dark).ok()?;
            let bare = skyarch_draw::compose(&draft.style, &nothing, dark).ok()?;
            Some((key, [with, alone, bare]))
        })
        .collect();
    let beside = |which: usize| {
        let pairs = pictures
            .iter()
            .map(|(_, all)| (all[which].clone(), all[2].clone()));
        sheet::measure(&pairs.collect::<Vec<_>>())
    };
    let (Ok(whole), Ok(alone)) = (beside(0), beside(1)) else {
        return String::new();
    };
    let sizes = whole.into_iter().zip(alone).map(|(whole, alone)| {
        // What the frame draws last may be next to nothing, such as a shine.
        Some((alone.or(whole)?, whole?))
    });
    let all: Vec<Sized> = pictures.iter().map(|(key, _)| *key).zip(sizes).collect();
    let on_tile = pictures
        .first()
        .is_some_and(|(_, all)| sheet::is_tile(&all[2]));
    let text = told_measures(&all, |key| {
        drawn.is_empty() || drawn.iter().any(|(new, _)| new.as_str() == key)
    });
    match (text.is_empty(), on_tile) {
        (true, _) => text,
        (false, true) => text + GOOD_ON_TILE,
        (false, false) => text + GOOD_ALONE,
    }
}

/// An icon with the measure of its own shapes, and with what the frame adds to them.
type Sized<'k> = (&'k String, Option<(Measure, Measure)>);

const GOOD_ON_TILE: &str =
    "Good on a tile, as here: the longer side 72 to 86 in all, the shorter one at least 55.\n";
const GOOD_ALONE: &str = "Good without a tile, as here: the longer side 104 to 124 in all, so that nothing is cut off at the edge.\n";

fn told_measures(all: &[Sized], tell: impl Fn(&str) -> bool) -> String {
    let mut covers: Vec<u32> = all
        .iter()
        .filter_map(|(_, m)| Some((*m)?.0.covers))
        .collect();
    covers.sort_unstable();
    let Some(&usual) = covers.get(covers.len() / 2) else {
        return String::new();
    };
    let mut text = "Shapes on the grid of 128, turned and scaled as the frame does it: width x height, middle, how much \
                    of the icon they cover. In all is with the outline or shadow that the frame adds.\n"
        .to_owned();
    for (key, measure) in all.iter().filter(|(key, _)| tell(key)) {
        let Some((m, whole)) = measure else {
            text += &format!("{key}: nothing of it can be seen: its colours are the ground's\n");
            continue;
        };
        let [x, y] = m.middle;
        let mut odd = Vec::new();
        if all.len() > 2 && m.covers * 100 < usual * (100 - UNEVEN) {
            odd.push(format!(
                "light beside the others, which cover about {usual}%"
            ));
        }
        if all.len() > 2 && m.covers * 100 > usual * (100 + UNEVEN) {
            odd.push(format!(
                "heavy beside the others, which cover about {usual}%"
            ));
        }
        if x.abs_diff(64) > 5 || y.abs_diff(64) > 5 {
            odd.push("not in the middle".into());
        }
        let odd = if odd.is_empty() {
            String::new()
        } else {
            format!(": {}", odd.join("; "))
        };
        let in_all = match (whole.width, whole.height) == (m.width, m.height) {
            true => String::new(),
            false => format!(", in all {} x {}", whole.width, whole.height),
        };
        text += &format!(
            "{key}: {} x {}, at {x},{y}, {}%{in_all}{odd}\n",
            m.width, m.height, m.covers
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    struct Home {
        folder: tempfile::TempDir,
        place: Place,
    }

    fn home() -> Home {
        let folder = tempfile::tempdir().unwrap();
        let apps = folder.path().join("apps");
        std::fs::create_dir_all(&apps).unwrap();
        for (id, name, more) in [
            (
                "firefox",
                "Firefox",
                "Icon=firefox\nGenericName=Web Browser\nMimeType=x-scheme-handler/https;",
            ),
            (
                "org.gnome.Calculator",
                "Calculator",
                "Icon=org.gnome.Calculator\nCategories=Utility;Calculator;",
            ),
            ("secret", "Secret", "Icon=secret\nNoDisplay=true"),
        ] {
            let text =
                format!("[Desktop Entry]\nType=Application\nExec=true\nName={name}\n{more}\n");
            std::fs::write(apps.join(format!("{id}.desktop")), text).unwrap();
        }
        let shipped =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/icon-sets");
        let place = Place {
            apps: Apps::load_from([apps]),
            sets: Sets::at(folder.path().join("sets"), shipped),
            drafts: Drafts::at(folder.path().join("drafts")),
        };
        Home { folder, place }
    }

    impl Home {
        fn list(&self, set: Option<&str>, apps: &[&str]) -> Result<Gave, String> {
            let apps: Vec<String> = apps.iter().map(|app| (*app).to_owned()).collect();
            self.place.list(set, None, &apps)
        }

        /// As from a file.
        fn draft(&self, params: Value) -> Result<Gave, String> {
            let file = self.folder.path().join("asked.json");
            fs::write(&file, params.to_string()).unwrap();
            self.place.draft(asked(&file)?)
        }
    }

    fn style() -> Value {
        json!({
            "notes": "Black on white.",
            "frame": r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"><rect x="4" y="4" width="120" height="120" rx="28" fill="{ground}"/><g fill="{ink}">{icon}</g></svg>"#,
            "colors": [
                { "name": "ground", "light": "#ffffff", "dark": "#000000" },
                { "name": "ink", "light": "#000000", "dark": "#ffffff" },
            ],
        })
    }

    fn round(app: &str) -> Value {
        json!({ "app": app, "icon": r#"<circle cx="64" cy="64" r="34"/>"# })
    }

    #[test]
    fn the_list_says_what_there_is() {
        let home = home();
        let gave = home.list(None, &[]).unwrap();
        assert!(
            gave.text
                .contains("firefox: Firefox (Web Browser), the default web browser\n"),
            "{}",
            gave.text
        );
        assert!(gave.text.contains("Calculator (Utility, Calculator)"));
        assert!(
            gave.text.contains(
                "Set skyarch-glass (Glass, comes with skyarch): has an icon for every app"
            )
        );
        assert!(!gave.text.contains("ecret") && gave.manner.is_none());
        // One icon of a set, to draw it anew.
        let gave = home.list(Some("Glass"), &["calculator", "gone"]).unwrap();
        assert!(
            gave.text
                .contains("Not installed, or not an app with an icon: gone.")
        );
        assert!(
            gave.text
                .contains("How org.gnome.Calculator is drawn now: {\"icon\":"),
            "{}",
            gave.text
        );
        assert!(gave.manner.unwrap().contains("Frame:\n<svg"));
        assert!(
            home.list(Some("../x"), &[])
                .unwrap_err()
                .contains("skyarch-glass")
        );
    }

    #[test]
    fn a_draft_grows_and_no_set_changes() {
        let home = home();
        let asked = json!({ "name": "Ink", "style": style(), "icons": [round("firefox"), round("secret"), round("../x")] });
        let gave = home.draft(asked).unwrap();
        assert!(
            gave.text.starts_with("Draft ink has 1 icons now.\n"),
            "{}",
            gave.text
        );
        assert!(gave.text.contains("Drawn: Firefox.\n"));
        for name in ["secret", "../x"] {
            assert!(
                gave.text
                    .contains(&format!("Not drawn, {name}: no such app is installed")),
                "{}",
                gave.text
            );
        }
        assert!(
            gave.text
                .contains("unless the user wished for all: org.gnome.Calculator.")
        );
        // It goes on later, by the ID.
        let bad = json!({ "app": "Calculator", "icon": "<text>7</text>" });
        let gave = home
            .draft(json!({ "draft": "ink", "icons": [bad] }))
            .unwrap();
        assert!(
            gave.text
                .contains("Not drawn, org.gnome.Calculator: it uses text"),
            "{}",
            gave.text
        );
        assert!(!gave.text.contains("Drawn:"));
        let gave = home
            .draft(json!({ "draft": "ink", "icons": [round("Calculator")] }))
            .unwrap();
        assert!(gave.text.contains("It has an icon for every app."));
        let sets = &home.place.sets;
        assert_eq!(sets.all().len(), 1);
        assert!(!sets.folder().exists());
        let png = b"\x89PNG".to_vec();
        let kept = home.place.drafts.keep_pictures("draft", &[png]).unwrap();
        assert!(kept[0].is_file() && home.place.drafts.all().len() == 1);
        // All that was written is in the drafts.
        let mut written: Vec<_> = std::fs::read_dir(home.folder.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        written.sort();
        assert_eq!(written, ["apps", "asked.json", "drafts"]);
    }

    #[test]
    fn the_guides_example_is_right() {
        let example = guide::GUIDE.split("```json\n").nth(1).unwrap();
        let example = example.split("```").next().unwrap();
        let gave = home()
            .draft(serde_json::from_str(example).unwrap())
            .unwrap();
        assert!(gave.text.contains("Drawn: Firefox."), "{}", gave.text);
    }

    #[test]
    fn what_isnt_a_draft_makes_none() {
        let home = home();
        for (asked, why) in [
            (json!({ "icons": [round("firefox")] }), "needs a style"),
            (
                json!({ "style": { "notes": "x", "frame": "<svg/>", "colors": [] } }),
                "{icon}",
            ),
            (json!({ "draft": "gone" }), "there is no draft"),
            (
                json!({ "style": style(), "icons": vec![round("firefox"); MOST_AT_ONCE + 1] }),
                "at most",
            ),
            (
                json!({ "style": style(), "path": "/etc" }),
                "isn't as it has to be",
            ),
        ] {
            let said = home.draft(asked).unwrap_err();
            assert!(said.contains(why), "{said}");
        }
        assert!(home.place.drafts.all().is_empty());
        assert!(asked(Path::new("/nowhere")).is_err());
        let there = shown(Ok(()));
        assert!(there.starts_with("The draft opens") && there.contains("theirs alone"));
        assert!(shown(Err("no".into())).contains("Ask the user to open Settings"));
    }

    #[test]
    fn missing_icons_are_drawn_in_the_style_of_their_set() {
        let home = home();
        let mut one = round("firefox");
        one["colors"] = json!([
            { "name": "top", "light": "#7476f2" }, { "name": "bottom", "light": "#4338ca" }, { "name": "ink", "light": "#2e2a80" },
        ]);
        let gave = home
            .draft(json!({ "set": "skyarch-glass", "icons": [one] }))
            .unwrap();
        assert!(gave.text.contains("Drawn: Firefox"), "{}", gave.text);
        let draft = home.place.drafts.find("glass").unwrap();
        assert_eq!(draft.set.as_deref(), Some("skyarch-glass"));
        assert!(draft.picture("firefox", true).unwrap().contains("#7476f2"));
    }

    #[test]
    fn an_outline_that_the_frame_adds_is_told_apart_from_the_shapes() {
        let gave = home()
            .draft(json!({
                "style": {
                    "notes": "Fat ink.",
                    "frame": r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"><g fill="{ink}" stroke="{ink}" stroke-width="20">{back}</g><g fill="{main}">{back}</g>{icon}</svg>"#,
                    "colors": [{ "name": "ink", "light": "#000000" }, { "name": "main", "light": "#35c46a" }],
                },
                "icons": [{
                    "app": "firefox",
                    "back": r#"<rect x="25" y="14" width="78" height="100"/>"#,
                    "icon": r#"<circle cx="64" cy="64" r="9"/>"#,
                }],
            }))
            .unwrap();
        // Where nothing can be drawn, nothing is measured.
        if !gave.text.contains("Shapes on the grid") {
            return;
        }
        let line = "firefox: 78 x 100, at 64,64, 47%, in all 98 x 120\n";
        assert!(gave.text.contains(line), "{}", gave.text);
        assert!(gave.text.contains("Good without a tile"));
    }

    #[test]
    fn what_stands_out_is_said_in_words() {
        let [a, b, c, d] = ["a", "b", "c", "d"].map(String::from);
        let one = |covers, middle| {
            let own = Measure {
                width: 70,
                height: 60,
                middle,
                covers,
            };
            Some((own, Measure { width: 80, ..own }))
        };
        let all = [
            (&a, one(30, [64, 64])),
            (&b, one(31, [64, 72])),
            (&c, one(12, [64, 64])),
            (&d, None),
        ];
        let text = told_measures(&all, |_| true);
        assert!(
            text.contains("a: 70 x 60, at 64,64, 30%, in all 80 x 60\n"),
            "{text}"
        );
        assert!(text.contains("31%, in all 80 x 60: not in the middle"));
        assert!(
            text.contains("12%, in all 80 x 60: light beside the others, which cover about 30%")
        );
        assert!(text.contains("d: nothing of it can be seen"));
        assert!(!told_measures(&all, |key| key == "a").contains("light beside"));
        assert_eq!(told_measures(&[], |_| true), "");
    }
}
