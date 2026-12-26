//! What the agent knows beyond the screen: the date, the installed apps, windows on other
//! workspaces, the other chats, settings, files and skills.
//!
//! The model's prompt has to stay short, so each source (a [`Provider`]) offers what it knows in
//! three ways, cheapest first:
//!
//! 1. **Status:** a line in every prompt, only when it says something (the date always does; later
//!    a low battery or being offline).
//! 2. **Injected:** lines the daemon adds before the first model turn, when the request's words
//!    match. Exact word matches, no model: "open my editor" gets the installed editors.
//! 3. **Looked up:** the model replies `lookup` with a provider's name and a query, and the
//!    lines arrive in its next turn. It costs a turn, so it is for what matching can't foresee.
//!
//! Each tier has a cap, so no provider can crowd the prompt. Every line says where it came from
//! and whether it is sensitive. Every model gets the same lines, online or local.

pub mod apps;
pub mod chats;
pub(crate) mod files;
mod more;
mod settings;
pub mod skills;
pub mod software;

pub use settings::{asks_back, settings_named, settings_told};
mod status;
mod system;
mod windows;

use std::time::SystemTime;

use serde::Serialize;
use serde_json::{Value, json};
use skyarch_apps::Apps;
use skyarch_hypr::{Instance, Window};

/// The most lines a provider injects, or gives for a lookup.
pub const MAX_INJECTED: usize = 4;
pub const MAX_LOOKED_UP: usize = 10;
/// The longest line, in characters; longer ones are cut.
const MAX_LINE: usize = 200;
/// The longest block of lines, such as a skill's instructions.
const MAX_BLOCK: usize = 1800;

/// One fact for the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    /// The fact, in words.
    pub text: String,
    /// The provider it came from.
    pub source: &'static str,
    /// Whether it may hold the user's own content (a file name, a clipboard). A label: every
    /// model gets the line.
    pub sensitive: bool,
}

impl Line {
    pub fn new(source: &'static str, text: impl Into<String>) -> Line {
        let mut text: String = text.into();
        if text.chars().count() > MAX_LINE {
            text = text.chars().take(MAX_LINE - 1).collect::<String>() + "…";
        }
        Line {
            text,
            source,
            sensitive: false,
        }
    }

    /// Several lines as one, up to [`MAX_BLOCK`] characters.
    pub fn block(source: &'static str, text: impl Into<String>) -> Line {
        let mut text: String = text.into();
        if text.chars().count() > MAX_BLOCK {
            text = text.chars().take(MAX_BLOCK - 1).collect::<String>() + "…";
        }
        Line {
            text,
            source,
            sensitive: false,
        }
    }
}

/// What providers read: a snapshot taken once per request.
#[derive(Debug)]
pub struct World<'a> {
    /// The installed applications.
    pub apps: &'a Apps,
    /// Every window, on every workspace.
    pub windows: &'a [Window],
    /// The workspace the user is on.
    pub workspace: i64,
    /// The compositor, to ask what isn't in the snapshot (key bindings).
    pub hyprland: Option<&'a Instance>,
    /// Now.
    pub now: SystemTime,
    /// The computer's settings, to read their values.
    pub settings: Option<&'a crate::settings::Settings>,
    /// The chats, running or ended a short while ago.
    pub chats: &'a [crate::chats::Chat],
    /// The request asking, if it is one: its own chat isn't another.
    pub request: Option<u32>,
}

/// A source of facts. See the module's documentation for the three tiers.
pub trait Provider: std::fmt::Debug + Send {
    /// Its name: what the model writes to look something up in it.
    fn name(&self) -> &'static str;
    /// What a lookup in it finds, for the model: "installed apps".
    fn about(&self) -> &'static str;
    /// A line for every prompt, if there is something worth saying.
    fn status(&self, _world: &World<'_>) -> Option<Line> {
        None
    }
    /// Lines for a request with these words (lowercase, see [`words`]).
    fn inject(&self, _world: &World<'_>, _words: &[String]) -> Vec<Line> {
        Vec::new()
    }
    /// Lines for the model's lookup.
    fn lookup(&self, world: &World<'_>, query: &str) -> Vec<Line>;
    /// Whether the model is told of it: not where it could find nothing at all.
    fn offered(&self) -> bool {
        true
    }
    /// What the model is told of a lookup's lines, where they aren't skyarch's own words or the
    /// person's.
    fn note(&self) -> Option<&'static str> {
        None
    }
    /// The most lines a lookup gives.
    fn max_lines(&self) -> usize {
        MAX_LOOKED_UP
    }
}

/// The providers.
#[derive(Debug)]
pub struct Context {
    providers: Vec<Box<dyn Provider>>,
}

impl Default for Context {
    fn default() -> Context {
        Context {
            providers: vec![
                Box::new(status::Status),
                Box::new(apps::AppsProvider),
                Box::new(windows::Windows),
                Box::new(chats::ChatsProvider),
                Box::new(files::Files),
                Box::new(files::Read),
                Box::new(system::System),
                Box::new(system::Media),
                Box::new(more::About),
                Box::new(more::Packages),
                Box::new(software::Software),
                Box::new(more::Keys),
                Box::new(settings::SettingsProvider),
                Box::new(skills::SkillsProvider),
            ],
        }
    }
}

/// What a request starts with: the status lines and what its words call for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prepared {
    pub status: Vec<Line>,
    pub injected: Vec<Line>,
    /// The skills that the person calls by name in it: what it is to be done by.
    pub called: Vec<Line>,
}

impl Prepared {
    /// For a step's record and `skyarch context`.
    pub fn record(&self) -> Value {
        let mut record = json!({ "status": self.status, "injected": self.injected });
        if !self.called.is_empty() {
            record["called"] = json!(self.called);
        }
        record
    }
}

impl Context {
    /// The names of the providers a lookup can ask, with what each finds.
    pub fn lookups(&self) -> Vec<(&'static str, &'static str)> {
        self.providers
            .iter()
            .filter(|p| p.offered())
            .map(|p| (p.name(), p.about()))
            .collect()
    }

    /// What the model is told of the lines a lookup in `what` gave, if anything.
    pub fn note(&self, what: &str) -> Option<&'static str> {
        self.providers.iter().find(|p| p.name() == what)?.note()
    }

    /// The status lines, and the lines `request`'s words call for, each provider's capped.
    pub fn prepare(&self, world: &World<'_>, request: &str) -> Prepared {
        let words = words(request);
        let mut prepared = Prepared::default();
        for provider in &self.providers {
            prepared.status.extend(provider.status(world));
            let mut lines = provider.inject(world, &words);
            lines.truncate(MAX_INJECTED);
            prepared.injected.extend(lines);
        }
        prepared
    }

    /// The model's lookup: `what` is a provider's name.
    pub fn lookup(&self, world: &World<'_>, what: &str, query: &str) -> Result<Vec<Line>, String> {
        let provider = self
            .providers
            .iter()
            .find(|p| p.name() == what)
            .ok_or_else(|| format!("nothing to look up called {what:?}"))?;
        let mut lines = provider.lookup(world, query.trim());
        let max = provider.max_lines();
        if lines.len() > max {
            let more = lines.len() - max;
            lines.truncate(max);
            lines.push(Line::new(
                provider.name(),
                format!("({more} more: narrow the query)"),
            ));
        }
        if lines.is_empty() {
            lines.push(Line::new(provider.name(), "nothing found"));
        }
        Ok(lines)
    }
}

/// A text's words, lowercase: what injection matches on.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whether `words` hold `phrase` (lowercase, space-separated) as consecutive whole words.
pub fn has_phrase(words: &[String], phrase: &str) -> bool {
    let phrase: Vec<&str> = phrase.split(' ').collect();
    !phrase.is_empty()
        && words
            .windows(phrase.len())
            .any(|w| w.iter().eq(phrase.iter()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Many;

    impl Provider for Many {
        fn name(&self) -> &'static str {
            "many"
        }
        fn about(&self) -> &'static str {
            "numbers"
        }
        fn lookup(&self, _world: &World<'_>, query: &str) -> Vec<Line> {
            let n: usize = query.parse().unwrap_or(0);
            (0..n).map(|i| Line::new("many", i.to_string())).collect()
        }
    }

    fn world(apps: &Apps) -> World<'_> {
        World {
            apps,
            windows: &[],
            workspace: 1,
            hyprland: None,
            settings: None,
            chats: &[],
            request: None,
            now: SystemTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn lookups_are_capped_and_never_empty() {
        let apps = Apps::default();
        let context = Context {
            providers: vec![Box::new(Many)],
        };
        let world = world(&apps);
        let lines = context.lookup(&world, "many", "25").unwrap();
        assert_eq!(lines.len(), MAX_LOOKED_UP + 1);
        assert_eq!(lines.last().unwrap().text, "(15 more: narrow the query)");
        assert_eq!(
            context.lookup(&world, "many", "0").unwrap()[0].text,
            "nothing found"
        );
        assert!(context.lookup(&world, "files", "x").is_err());
    }

    #[test]
    fn long_lines_are_cut() {
        let long = Line::new("x", "a".repeat(500));
        assert_eq!(long.text.chars().count(), MAX_LINE);
    }

    #[test]
    fn phrases_match_whole_words() {
        let w = words("Open my Text-Editor, please");
        assert!(has_phrase(&w, "text editor"));
        assert!(has_phrase(&w, "open"));
        assert!(!has_phrase(&w, "edit"));
    }
}
