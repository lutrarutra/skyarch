//! The local grammar: plain requests turned into actions without a model.
//!
//! A request is clauses joined by `,`, `;`, `and` or `then`. Each clause starts with a verb:
//!
//! - `open`, `launch`, `start`, `run` + an application: `open a terminal`, `launch firefox`
//! - `type`, `write` + text: `type hello world`, `type "a, b and c"`
//! - `press`, `hit` + keys: `press enter`, `press ctrl+l and enter` (an action each),
//!   `press control l`
//! - `click`, optionally at a position: `click`, `click 640 400`, `click at 640, 400`
//! - a workspace by its number: `go to workspace 4`, `switch to workspace two`, `workspace 3`
//! - web addresses and searches, opened in the default browser: `open example.com`,
//!   `google arch linux wiki`, `search the web for rust`, `look up rust`, `visit arch linux wiki`
//!   (the site a search finds first); see [`crate::web`]
//!
//! A separator only ends a clause when a verb follows it, so `type salt and pepper` types
//! "salt and pepper". An application's name never holds one, so a launch ends at any separator:
//! `open firefox and search the web for news` opens Firefox, and the rest is a goal for the model. Quotes keep anything together. Typed text keeps its case. Anything else is
//! not understood, and goes to the model.

use std::fmt;

use crate::settings::{SETTINGS, Setting, Values};
use crate::web::{self, Engine};
use crate::{Action, MAX_WORKSPACE, MouseButton, Point};

/// The request (or a clause of it) is not something the grammar knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotUnderstood {
    /// The part that wasn't understood.
    pub clause: String,
    /// Why.
    pub reason: &'static str,
}

impl fmt::Display for NotUnderstood {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.clause, self.reason)
    }
}

impl std::error::Error for NotUnderstood {}

/// Turns `request` into the actions it asks for, in order.
pub fn parse(request: &str) -> Result<Vec<Action>, NotUnderstood> {
    let tokens = tokenize(request);
    let clauses = clauses(&tokens);
    if clauses.is_empty() {
        return Err(NotUnderstood {
            clause: request.into(),
            reason: "nothing to do",
        });
    }
    let mut all = Vec::new();
    for clause in clauses {
        all.extend(one_by_one(action(request, clause)?));
    }
    Ok(all)
}

/// Keys as an action each: one may move the focus, and what gets the next is judged anew.
fn one_by_one(action: Action) -> Vec<Action> {
    match action {
        Action::Key { combos } => combos
            .into_iter()
            .map(|combo| Action::Key {
                combos: vec![combo],
            })
            .collect(),
        action => vec![action],
    }
}

/// One step of a plan: an action the grammar understood, or a goal in words for the model.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Carry out this action.
    Act(Action),
    /// Reach this goal by looking at the screen (a clause the grammar doesn't understand).
    Goal {
        /// The goal in words.
        text: String,
        /// The goal is one action of a known kind, such as "click the search box": the model only
        /// finds where, and the goal is reached once that action is done.
        one_action: Option<&'static str>,
        /// What must be true once the goal is reached, for the agent to check.
        expect: Option<Expect>,
    },
}

/// Something the agent can check after a goal's action, without the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// A text field has keyboard focus: "click the search box", "click the address bar".
    TextFocus,
}

/// Nouns that name a text field on their own.
const FIELD: [&str; 5] = ["field", "input", "entry", "textbox", "textfield"];
/// Words that make "box" or "bar" a text field: "search box", "address bar".
const FIELD_KIND: [&str; 6] = ["search", "text", "address", "url", "location", "input"];

/// What a click clause's target says about the result: clicking a text field focuses it.
fn expectation(clause: &[Token]) -> Option<Expect> {
    let words: Vec<&str> = clause.iter().filter_map(Token::word).collect();
    let (&last, rest) = words.split_last()?;
    let kind = rest.last().copied().unwrap_or_default();
    let field =
        FIELD.contains(&last) || (matches!(last, "box" | "bar") && FIELD_KIND.contains(&kind));
    field.then_some(Expect::TextFocus)
}

/// Plans `request`: the clauses the grammar understands become actions, the others goals for the
/// model. "open firefox, click the search box and type hello world" is launch, a goal ("click the
/// search box") and type. A request with no clause the grammar recognizes is one goal.
pub fn plan(request: &str) -> Vec<Step> {
    let tokens = tokenize(request);
    let clauses = clauses(&tokens);
    if clauses.is_empty() {
        return Vec::new();
    }
    let steps: Vec<Step> = clauses
        .into_iter()
        .flat_map(|clause| match action(request, clause) {
            Ok(action) => one_by_one(action).into_iter().map(Step::Act).collect(),
            Err(e) => {
                let click = clause[0].word().is_some_and(|verb| CLICK.contains(&verb));
                vec![Step::Goal {
                    one_action: click.then_some("click"),
                    expect: if click { expectation(clause) } else { None },
                    text: e.clause,
                }]
            }
        })
        .collect();
    // All of the request or none of it: a clause the grammar doesn't understand may change what
    // the others mean ("write 'x' and save it as …"), so then the model gets the whole request.
    if steps.iter().any(|s| matches!(s, Step::Goal { .. })) && steps.len() > 1 {
        return vec![Step::Goal {
            text: request.trim().to_owned(),
            one_action: None,
            expect: None,
        }];
    }
    steps
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    /// A word, lowercased.
    Word(String),
    /// Quoted text, without the quotes.
    Quoted(String),
    /// `,` or `;`.
    Separator,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    /// Byte range in the request.
    start: usize,
    end: usize,
}

impl Token {
    fn word(&self) -> Option<&str> {
        match &self.kind {
            Kind::Word(w) => Some(w),
            _ => None,
        }
    }

    /// Joins clauses: a separator mark or `and`/`then`.
    fn joins(&self) -> bool {
        self.kind == Kind::Separator || matches!(self.word(), Some("and" | "then"))
    }
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some(&(start, c)) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == ',' || c == ';' {
            chars.next();
            tokens.push(Token {
                kind: Kind::Separator,
                start,
                end: start + c.len_utf8(),
            });
        } else if let Some((content, end)) = single_quoted(text, start) {
            // 'like this': a single quote only opens a word and only closes one, so the
            // apostrophes in "don't" and "the page's" stay in their words.
            while chars.peek().is_some_and(|&(i, _)| i < end) {
                chars.next();
            }
            tokens.push(Token {
                kind: Kind::Quoted(content.to_owned()),
                start,
                end,
            });
        } else if let Some(close) = closing_quote(c) {
            chars.next();
            let content_start = start + c.len_utf8();
            let mut end = text.len();
            let mut content_end = text.len();
            for (i, d) in chars.by_ref() {
                if d == close {
                    content_end = i;
                    end = i + d.len_utf8();
                    break;
                }
            }
            tokens.push(Token {
                kind: Kind::Quoted(text[content_start..content_end].to_owned()),
                start,
                end,
            });
        } else {
            let mut end = start;
            while let Some(&(i, d)) = chars.peek() {
                if d.is_whitespace() || d == ',' || d == ';' || closing_quote(d).is_some() {
                    break;
                }
                end = i + d.len_utf8();
                chars.next();
            }
            tokens.push(Token {
                kind: Kind::Word(text[start..end].to_lowercase()),
                start,
                end,
            });
        }
    }
    tokens
}

/// Text in single quotes starting at byte `start` (at a token's start), and the byte after the
/// closing quote: one that ends a word, followed by a space, a separator or the end.
fn single_quoted(text: &str, start: usize) -> Option<(&str, usize)> {
    let open = text[start..].chars().next()?;
    let close = match open {
        '\'' => '\'',
        '‘' => '’',
        _ => return None,
    };
    let inner = start + open.len_utf8();
    let mut chars = text[inner..].char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let after = chars.peek().map(|&(_, d)| d);
        let ends_word =
            after.is_none_or(|d| d.is_whitespace() || matches!(d, ',' | ';' | '.' | '!' | '?'));
        if c == close && i > 0 && ends_word {
            let end = inner + i + c.len_utf8();
            return Some((&text[inner..inner + i], end));
        }
    }
    None
}

fn closing_quote(c: char) -> Option<char> {
    match c {
        '"' => Some('"'),
        '“' => Some('”'),
        '«' => Some('»'),
        _ => None,
    }
}

const LAUNCH: [&str; 4] = ["open", "launch", "start", "run"];
const TYPE: [&str; 2] = ["type", "write"];
const PRESS: [&str; 2] = ["press", "hit"];
const CLICK: [&str; 1] = ["click"];
/// Verbs for the web: `google X`, `search the web for X`, `look up X`, `visit X`.
const WEB: [&str; 4] = ["google", "search", "look", "visit"];
/// Where `search … for X` and `search for X on …` search the web, and with which engine.
const SEARCH_WHERE: [(&str, Option<Engine>); 7] = [
    ("the web", None),
    ("the internet", None),
    ("internet", None),
    ("online", None),
    ("web", None),
    ("google", Some(Engine::Google)),
    ("duckduckgo", Some(Engine::DuckDuckGo)),
];

/// Verbs that change a setting: "turn off wifi", "switch to dark mode", "set brightness to 50".
const SET: [&str; 9] = [
    "turn", "switch", "set", "change", "enable", "disable", "use", "make", "go",
];
/// Requests to put the latest setting back.
const REVERT: [&str; 10] = [
    "change it back",
    "change that back",
    "put it back",
    "set it back",
    "switch it back",
    "turn it back",
    "revert it",
    "revert that",
    "revert the setting",
    "undo the setting",
];

/// Ways to say that the system is to be upgraded, after the little words are left out. "Update
/// Firefox" isn't one, and "update everything" may be about anything.
const UPGRADE: [&str; 11] = [
    "upgrade system",
    "update system",
    "upgrade computer",
    "update computer",
    "upgrade arch",
    "update arch",
    "upgrade arch linux",
    "update arch linux",
    "install updates",
    "install all updates",
    "install system updates",
];

fn is_verb(token: &Token) -> bool {
    token.word().is_some_and(|w| {
        SET.contains(&w)
            || LAUNCH.contains(&w)
            || TYPE.contains(&w)
            || PRESS.contains(&w)
            || CLICK.contains(&w)
            || WEB.contains(&w)
    })
}

/// The web search a `search` clause asks for, given the words after `search`: "the web for X",
/// "google for X", "for X online", "for X on google". `None` for a search in an app ("search for
/// X"), which is the model's.
fn web_search(rest: &str) -> Option<String> {
    let lower = rest.to_lowercase();
    for (place, engine) in SEARCH_WHERE {
        let engine = engine.unwrap_or(web::DEFAULT_ENGINE);
        if let Some(query) = lower
            .strip_prefix(place)
            .and_then(|q| q.strip_prefix(" for "))
        {
            let start = rest.len() - query.len();
            return Some(web::search(engine, unquote(&rest[start..])));
        }
        if let Some(query) = lower.strip_prefix("for ") {
            // "for rust online", but not "for spider web".
            let suffix = match place {
                "online" => " online".to_owned(),
                _ => format!(" on {place}"),
            };
            if let Some(query) = query.strip_suffix(&suffix) {
                return Some(web::search(engine, unquote(&rest[4..4 + query.len()])));
            }
        }
    }
    None
}

/// Words that point at something else: on the screen, said before, or the person's own. What they
/// mean is the model's to find out, so a web search for them isn't what was asked.
const POINTING: [&str; 17] = [
    "it", "this", "that", "these", "those", "them", "him", "her", "his", "their", "here", "there",
    "same", "above", "my", "mine", "our",
];

/// Whether `args`, unquoted, are more than the words to search the web for: they point at
/// something, or go on after an "and" or a comma, which may be another thing to do ("visit
/// bbc.com and read me the headlines").
fn more_than_a_query(args: &[Token]) -> bool {
    args.iter()
        .any(|t| t.joins() || t.word().is_some_and(|w| POINTING.contains(&spoken(w))))
}

/// A word without the mark that ends its sentence: "enter." is enter. A mark alone stays.
fn spoken(word: &str) -> &str {
    let bare = word.trim_end_matches(['.', '!', '?']);
    if bare.is_empty() || bare.ends_with('+') {
        word
    } else {
        bare
    }
}

/// Splits the tokens into clauses, each starting at its verb (or at whatever it starts with, if
/// it has none). Joining words between clauses are dropped; elsewhere they belong to the clause.
fn clauses(tokens: &[Token]) -> Vec<&[Token]> {
    let mut clauses = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].joins() {
            let mut next = i;
            while next < tokens.len() && (tokens[next].joins() || is_please(&tokens[next])) {
                next += 1;
            }
            let launching = tokens[start].word().is_some_and(|w| LAUNCH.contains(&w));
            if next < tokens.len() && (launching || is_verb(&tokens[next])) {
                clauses.push(&tokens[start..i]);
                start = next;
                i = next;
                continue;
            }
        }
        i += 1;
    }
    clauses.push(&tokens[start..]);
    clauses
        .into_iter()
        .map(|clause| {
            let skip = clause
                .iter()
                .take_while(|t| t.joins() || is_please(t))
                .count();
            &clause[skip..]
        })
        .filter(|clause| !clause.is_empty())
        .collect()
}

/// The setting a clause changes, if it says plainly which and to what: "dark mode", "turn off
/// wifi", "bluetooth on", "set the brightness to 50%", "switch to power saver", "change it back".
/// Anything less plain is the model's.
fn setting_action(clause: &[Token]) -> Option<Action> {
    let mut words = Vec::new();
    for token in clause {
        let word = token
            .word()?
            .trim_end_matches(['.', '!', '?'])
            .replace('-', " ");
        if !matches!(word.as_str(), "the" | "my" | "please") {
            words.push(word);
        }
    }
    let text = words.join(" ");
    if REVERT.contains(&text.as_str()) {
        return Some(Action::Revert);
    }
    if UPGRADE.contains(&text.as_str()) {
        return Some(Action::Upgrade);
    }
    let set = |setting: &Setting, value: &str| {
        Some(Action::Set {
            setting: setting.key.to_owned(),
            value: value.to_owned(),
        })
    };
    let (verb, rest) = match text.split_once(' ') {
        Some((verb, rest)) if SET.contains(&verb) => (verb, rest),
        _ => ("", text.as_str()),
    };
    let rest = rest.strip_prefix("to ").unwrap_or(rest);
    // On or off, wherever it is said.
    let mut switch = match verb {
        "enable" => Some("on"),
        "disable" => Some("off"),
        _ => None,
    };
    let mut name = rest;
    for value in ["on", "off"] {
        if let Some(n) = rest
            .strip_prefix(&format!("{value} "))
            .or_else(|| rest.strip_suffix(&format!(" {value}")))
        {
            switch = Some(value);
            name = n;
        }
    }
    let named = |setting: &Setting| setting.key == name || setting.names.contains(&name);
    // What only this computer knows the values of is the model's, with the daemon's help.
    let plain = || {
        let known = |setting: &&Setting| !matches!(setting.values, Values::Words(_));
        SETTINGS.iter().filter(known)
    };
    // "natural scrolling" is the mouse's or the touchpad's.
    let clear = plain().filter(|setting| named(setting)).count() < 2;
    for setting in plain() {
        // "dark mode", "turn off dark mode": off is the other of two choices.
        if let Some((_, value)) = setting.phrases.iter().find(|(p, _)| *p == name) {
            return match (switch, setting.values) {
                (Some("off"), Values::Choice([a, b])) => {
                    set(setting, if value == a { b } else { a })
                }
                (Some("off"), _) => None,
                _ => set(setting, value),
            };
        }
        if let Some(value) = switch
            && named(setting)
            && clear
        {
            // A percentage only where on and off are words for one: the keyboard's light.
            let value = setting.value(value).ok();
            return value.and_then(|value| set(setting, &value));
        }
    }
    if switch.is_some() {
        return None;
    }
    // "brightness 50", "set brightness to 50%", "power profile balanced".
    for setting in plain() {
        for setting_name in setting.names.iter().chain([&setting.key]) {
            let Some(value) = rest.strip_prefix(&format!("{setting_name} ")) else {
                continue;
            };
            let value = value.strip_prefix("to ").unwrap_or(value);
            if let Ok(value) = setting.value(value) {
                return set(setting, &value);
            }
        }
    }
    // "the swiss keyboard layout", "german layout": the value before the name.
    for setting in plain() {
        for setting_name in setting.names.iter().chain([&setting.key]) {
            let Some(value) = rest.strip_suffix(&format!(" {setting_name}")) else {
                continue;
            };
            if let Ok(value) = setting.value(value) {
                return set(setting, &value);
            }
        }
    }
    // "switch to power saver": a value only one setting takes. A risky setting has to be named:
    // "switch to German" may be about the language of the answer, and "switch to 2" a workspace.
    if !verb.is_empty() {
        let mut takes = SETTINGS
            .iter()
            .filter(|s| s.by_value)
            .filter_map(|s| Some((s, s.value(rest).ok()?)));
        if let (Some((setting, value)), None) = (takes.next(), takes.next()) {
            return set(setting, &value);
        }
    }
    None
}

/// What people call a workspace.
const WORKSPACE: [&str; 2] = ["workspace", "desktop"];

/// The number of a workspace as it is said: `4`, `four`.
fn workspace_number(word: &str) -> Option<u32> {
    const SAID: [&str; 10] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    let word = spoken(word);
    let said = SAID.iter().zip(1..).find(|(said, _)| **said == word);
    said.map(|(_, number)| number)
        .or_else(|| word.parse().ok())
        .filter(|number| (1..=MAX_WORKSPACE).contains(number))
}

/// The workspace a clause asks to go to, if it says plainly which: "go to workspace 4", "switch to
/// workspace two", "workspace 3". "Move this window to workspace 2" is more than that, and which
/// one "the next workspace" is takes a look: those are the model's.
fn workspace_action(clause: &[Token]) -> Option<Action> {
    const GO: [&str; 6] = ["go", "switch", "change", "show", "open", "take"];
    const BETWEEN: [&str; 4] = ["me", "to", "the", "my"];
    let words: Vec<&str> = clause.iter().map(Token::word).collect::<Option<_>>()?;
    let words: Vec<&str> = words
        .into_iter()
        .filter(|w| spoken(w) != "please")
        .collect();
    let after = match words.split_first()? {
        (verb, rest) if GO.contains(verb) => {
            let skip = rest.iter().take_while(|w| BETWEEN.contains(w)).count();
            &rest[skip..]
        }
        _ => &words[..],
    };
    let (noun, number) = match after {
        [noun, number] | [noun, "number", number] => (noun, number),
        _ => return None,
    };
    let number = workspace_number(number).filter(|_| WORKSPACE.contains(noun))?;
    Some(Action::Workspace { number })
}

/// The words of `text`, quoted ones too, without their marks.
fn plain_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn names_a_workspace(word: &str) -> bool {
    WORKSPACE.contains(&word.strip_suffix('s').unwrap_or(word))
}

/// Whether `text` is about workspaces at all, so that going to one may be what it asks for.
pub fn about_workspaces(text: &str) -> bool {
    plain_words(text).iter().any(|w| names_a_workspace(w))
}

/// Whether a request asks to go to a workspace, which moves what the user sees and where their typing goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Going {
    /// It does, plainly: "switch to workspace 4", "show me the notes on workspace 4".
    Asked,
    /// It only says that something is there: "in the form on workspace 4, …".
    Place,
    /// It can't be told: the workspace isn't named, or the words may mean a window or a field there.
    Unclear,
}

/// Whether `request` asks to go to workspace `number`, which the model picked. To be told where a window is
/// isn't to be asked to go there: the user may be typing where they are. What is in quotes isn't asked for.
pub fn going_to(request: &str, number: u32) -> Going {
    let said = without_quoted(request);
    let sentences = said.split(['.', ';', '!', '?', '\n']).map(plain_or_joined);
    let mut going = match mentions(&plain_words(request), number).is_empty() {
        true => Going::Unclear,
        false => Going::Place,
    };
    for clauses in sentences {
        match asked_in(&clauses, number) {
            Going::Asked => return Going::Asked,
            Going::Unclear => going = Going::Unclear,
            Going::Place => {}
        }
    }
    going
}

/// The words of a sentence, by its clauses: each with whether it is joined to the one before by a word, not by
/// a mark alone.
type Clauses = Vec<(bool, Vec<String>)>;

fn plain_or_joined(sentence: &str) -> Clauses {
    const JOINS: [&str; 3] = ["and", "then", "but"];
    let mut clauses = Clauses::new();
    for part in sentence.split([',', ':', '(', ')', '\u{2013}', '\u{2014}']) {
        let mut clause = Vec::new();
        let mut joined = false;
        for word in plain_words(part) {
            if JOINS.contains(&word.as_str()) {
                if !clause.is_empty() {
                    clauses.push((joined, std::mem::take(&mut clause)));
                }
                joined = true;
            } else {
                clause.push(word);
            }
        }
        if !clause.is_empty() {
            clauses.push((joined, clause));
        }
    }
    clauses
}

/// The same of one sentence: [`Going::Place`] also where it names no workspace.
fn asked_in(clauses: &Clauses, number: u32) -> Going {
    // What takes the user somewhere.
    const GO: [&str; 18] = [
        "go", "switch", "change", "jump", "move", "return", "head", "take", "bring", "get", "show",
        "open", "view", "see", "display", "visit", "focus", "back",
    ];
    // The same where it needs a "to", as what follows may be only a part of a window.
    const TO: [&str; 9] = [
        "go", "switch", "change", "jump", "move", "return", "head", "take", "bring",
    ];
    const BETWEEN: [&str; 8] = ["me", "us", "to", "the", "my", "up", "over", "back"];
    const ALONE: [&str; 6] = ["please", "now", "ok", "okay", "also", "number"];
    const AFTER: [&str; 18] = [
        "please", "now", "first", "again", "instead", "for", "to", "so", "where", "which", "in",
        "on", "with", "if", "when", "while", "as", "right",
    ];
    const NOT: [&str; 6] = ["not", "never", "without", "dont", "t", "avoid"];
    let mut found = Going::Place;
    let named =
        |number| move |(_, clause): &(bool, Vec<String>)| !mentions(clause, number).is_empty();
    let whole = clauses.iter().any(named(number));
    let only = (1..=MAX_WORKSPACE).all(|n| n == number || !clauses.iter().any(named(n)));
    for (i, (_, clause)) in clauses.iter().enumerate() {
        let word = |i: usize| clause.get(i).map_or("", String::as_str);
        let negated = |before: usize| clause[..before].iter().any(|w| NOT.contains(&w.as_str()));
        for (at, end) in mentions(clause, number) {
            let between = |w: &&String| BETWEEN.contains(&w.as_str());
            let skipped = clause[..at].iter().rev().take_while(between).count();
            let verb = (at - skipped).checked_sub(1);
            if let Some(verb) = verb
                && GO.contains(&word(verb))
            {
                // "change the workspace 4 form" is about a form.
                let of = end < clause.len() && !AFTER.contains(&word(end));
                match (negated(verb), of) {
                    (true, _) => {}
                    (false, true) => found = Going::Unclear,
                    (false, false) => return Going::Asked,
                }
                continue;
            }
            // "workspace 4" and no more, which a mark may make a part of what is around it.
            let filler = |w: &String| between(&w) || ALONE.contains(&w.as_str());
            let bare = clause[..at].iter().chain(&clause[end..]).all(filler);
            let alone = |next: Option<&(bool, Vec<String>)>| next.is_none_or(|(joined, _)| *joined);
            if bare && alone(clauses.get(i + 1)) && (i == 0 || clauses[i].0) {
                return Going::Asked;
            }
            // "go to the form on workspace 4", and "put me on workspace 4".
            let to = (0..at).any(|i| {
                let after = clause[i + 1..at].iter().take_while(between);
                TO.contains(&word(i)) && !negated(i) && after.into_iter().any(|w| w == "to")
            });
            let me = at.checked_sub(2).is_some_and(|i| {
                ["me", "us", "be"].contains(&word(i))
                    && ["on", "onto", "in", "at"].contains(&word(i + 1))
            });
            if to || me {
                found = Going::Unclear;
            }
        }
        for i in (0..clause.len()).filter(|_| whole) {
            if negated(i) {
                continue;
            }
            let me = ["me", "us"].contains(&word(i + 1));
            // What is to be shown may be something else, if the workspace is named beside it: "in the form on
            // workspace 4, put … and show me the result".
            let shows = word(i) == "show" && me && word(i + 2) != "how";
            let there = clause[i + 1..].iter().position(|w| w == "there");
            let goes = TO.contains(&word(i)) && there.is_some_and(|n| n <= 2);
            if (shows && !mentions(clause, number).is_empty()) || (goes && me && only) {
                return Going::Asked;
            }
            if shows || goes {
                found = Going::Unclear;
            }
        }
    }
    found
}

/// Where `words` name workspace `number`: "… on workspace 4". Each with where it ends.
fn mentions(words: &[String], number: u32) -> Vec<(usize, usize)> {
    let named = |(i, word): (usize, &String)| {
        let told = i + 1 + words[i + 1..].iter().take_while(|w| *w == "number").count();
        let next = words.get(told)?;
        let named = names_a_workspace(word) && workspace_number(next) == Some(number);
        named.then_some((i, told + 1))
    };
    words.iter().enumerate().filter_map(named).collect()
}

/// `text` without what is in double quotes in it: that is to be typed or looked for.
fn without_quoted(text: &str) -> String {
    let mut left = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(['"', '\u{201c}', '\u{201e}']) {
        let mark = rest[start..].chars().next().map_or(0, char::len_utf8);
        let Some(length) = rest[start + mark..].find(['"', '\u{201d}', '\u{201c}']) else {
            break;
        };
        let end = start + mark + length;
        left.push_str(&rest[..start]);
        left.push(' ');
        rest = &rest[end + rest[end..].chars().next().map_or(0, char::len_utf8)..];
    }
    left + rest
}

/// `text` without the quotes around it.
fn unquote(text: &str) -> &str {
    text.trim_matches(|c| matches!(c, '"' | '“' | '”' | '\'' | '‘' | '’'))
        .trim()
}

fn is_please(token: &Token) -> bool {
    token.word() == Some("please")
}

fn action(request: &str, clause: &[Token]) -> Result<Action, NotUnderstood> {
    let whole = &request[clause[0].start..clause[clause.len() - 1].end];
    let fail = |reason| NotUnderstood {
        clause: whole.to_owned(),
        reason,
    };
    let verb = clause[0].word().unwrap_or_default();
    let args = &clause[1..];
    // The words after the verb as the request has them, case and all.
    let rest = match args {
        [] => "",
        [first, .., last] | [first @ last] => &request[first.start..last.end],
    };
    let open = |url| Ok(Action::Open { url });
    if let Some(action) = workspace_action(clause).or_else(|| setting_action(clause)) {
        Ok(action)
    } else if LAUNCH.contains(&verb)
        && let Some(url) = web::address(unquote(spoken(rest)))
    {
        open(url)
    } else if WEB.contains(&verb) && more_than_a_query(args) {
        Err(fail("may be more than a web search"))
    } else if verb == "google" {
        let query = unquote(rest.strip_prefix("for ").unwrap_or(rest));
        if query.is_empty() {
            return Err(fail("google what?"));
        }
        open(web::search(Engine::Google, query))
    } else if verb == "search" {
        web_search(rest).map_or_else(|| Err(fail("a search in an app is the model's")), open)
    } else if verb == "look" {
        match rest.split_once(' ') {
            Some((up, query)) if up.eq_ignore_ascii_case("up") && !query.trim().is_empty() => {
                open(web::search(web::DEFAULT_ENGINE, unquote(query)))
            }
            _ => Err(fail("only \"look up\" is known")),
        }
    } else if verb == "visit" {
        if rest.is_empty() {
            return Err(fail("visit what?"));
        }
        let rest = unquote(spoken(rest));
        open(web::address(rest).unwrap_or_else(|| web::first_result(rest)))
    } else if LAUNCH.contains(&verb) {
        let words: Vec<String> = args
            .iter()
            .map(|t| match &t.kind {
                Kind::Word(w) => spoken(w).to_owned(),
                Kind::Quoted(q) => q.to_lowercase(),
                Kind::Separator => String::new(),
            })
            .filter(|w| !w.is_empty())
            .skip_while(|w| matches!(w.as_str(), "a" | "an" | "the" | "my" | "new" | "another"))
            .collect();
        // "Open a new terminal window" asks for the terminal: launching makes a new window.
        let words = match words.last().map(String::as_str) {
            Some("app" | "application" | "program" | "window") => &words[..words.len() - 1],
            _ => &words[..],
        };
        if words.is_empty() {
            return Err(fail("open what?"));
        }
        Ok(Action::Launch {
            query: words.join(" "),
            settle: false,
        })
    } else if TYPE.contains(&verb) {
        // Only quoted text is surely the text itself: unquoted words may describe it ("type the
        // page's title"), which is the model's to read.
        match args {
            [] => Err(fail("type what?")),
            [
                Token {
                    kind: Kind::Quoted(q),
                    ..
                },
            ] => Ok(Action::Type { text: q.clone() }),
            _ => Err(fail("unquoted text may describe what to type")),
        }
    } else if PRESS.contains(&verb) {
        // Combinations separated by joining words; within one, words or `+` join the keys.
        let mut combos = Vec::new();
        let mut keys: Vec<String> = Vec::new();
        for token in args {
            if token.joins() {
                if !keys.is_empty() {
                    combos.push(keys.join("+"));
                    keys.clear();
                }
                continue;
            }
            let text = match &token.kind {
                Kind::Word(w) => spoken(w).to_owned(),
                Kind::Quoted(q) => q.to_lowercase(),
                Kind::Separator => unreachable!("separators join"),
            };
            if matches!(text.as_str(), "the" | "key" | "keys") {
                continue;
            }
            keys.extend(text.split('+').filter(|k| !k.is_empty()).map(str::to_owned));
        }
        if !keys.is_empty() {
            combos.push(keys.join("+"));
        }
        if combos.is_empty() {
            return Err(fail("press what?"));
        }
        Ok(Action::Key { combos })
    } else if CLICK.contains(&verb) {
        // `click "Send"`: something by name too, not a click where the pointer happens to be.
        if args.iter().any(|t| matches!(t.kind, Kind::Quoted(_))) {
            return Err(fail("clicking on something by name needs the model"));
        }
        let numbers: Vec<&str> = args
            .iter()
            .filter_map(Token::word)
            .map(spoken)
            .filter(|w| *w != "at")
            .collect();
        let at = match numbers[..] {
            [] => None,
            [x, y] => match (x.parse(), y.parse()) {
                (Ok(x), Ok(y)) => Some(Point { x, y }),
                _ => return Err(fail("clicking on something by name needs the model")),
            },
            _ => return Err(fail("clicking on something by name needs the model")),
        };
        Ok(Action::Click {
            at,
            button: MouseButton::Left,
            double: false,
        })
    } else {
        Err(fail("doesn't start with a verb the grammar knows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(query: &str) -> Action {
        Action::Launch {
            query: query.into(),
            settle: false,
        }
    }

    fn typed(text: &str) -> Action {
        Action::Type { text: text.into() }
    }

    fn keys(combos: &[&str]) -> Action {
        Action::Key {
            combos: combos.iter().map(|c| c.to_string()).collect(),
        }
    }

    #[test]
    fn the_demo() {
        assert_eq!(
            parse("open a terminal and type 'hello world'").unwrap(),
            [launch("terminal"), typed("hello world")]
        );
        // Unquoted, the words may describe the text: the model reads them.
        assert!(parse("open a terminal and type hello world").is_err());
        assert!(parse("type the name of the song that plays").is_err());
    }

    fn set(setting: &str, value: &str) -> Action {
        Action::Set {
            setting: setting.into(),
            value: value.into(),
        }
    }

    #[test]
    fn settings_said_plainly() {
        let cases = [
            ("dark mode", set("theme", "dark")),
            ("switch to light mode", set("theme", "light")),
            ("turn off dark mode", set("theme", "light")),
            ("use the dark theme", set("theme", "dark")),
            ("turn off wifi", set("wifi", "off")),
            ("turn wi-fi on", set("wifi", "on")),
            ("enable bluetooth", set("bluetooth", "on")),
            ("bluetooth off", set("bluetooth", "off")),
            ("set the brightness to 50%", set("brightness", "50")),
            ("brightness 70", set("brightness", "70")),
            ("switch to power saver", set("power-profile", "power-saver")),
            (
                "set power profile to performance",
                set("power-profile", "performance"),
            ),
            ("mute", set("mute", "on")),
            ("unmute the sound", set("mute", "off")),
            ("volume 30", set("volume", "30")),
            (
                "turn on the keyboard brightness",
                set("keyboard-light", "100"),
            ),
            ("keyboard light off", set("keyboard-light", "0")),
            ("set the keyboard light to 30%", set("keyboard-light", "30")),
            (
                "turn on the battery charge limit",
                set("charge-limit", "on"),
            ),
            ("set the volume to 80%", set("volume", "80")),
            ("turn the volume to max", set("volume", "100")),
            (
                "set the keyboard layout to german",
                set("keyboard-layout", "de"),
            ),
            ("keyboard layout us", set("keyboard-layout", "us")),
            (
                "switch to the swiss keyboard layout",
                set("keyboard-layout", "ch"),
            ),
            ("mirror all displays", set("display-mirror", "on")),
            ("stop mirroring", set("display-mirror", "off")),
            ("turn off mirroring", set("display-mirror", "off")),
            ("set the display scale to 150%", set("display-scale", "1.5")),
            ("change it back", Action::Revert),
            ("please revert that.", Action::Revert),
            ("update the system", Action::Upgrade),
            ("Please upgrade my computer.", Action::Upgrade),
            ("install all updates", Action::Upgrade),
        ];
        for (said, action) in cases {
            assert_eq!(parse(said).unwrap(), [action], "{said}");
        }
        assert_eq!(
            parse("turn off wifi and switch to dark mode").unwrap(),
            [set("wifi", "off"), set("theme", "dark")]
        );
    }

    #[test]
    fn what_is_not_plainly_a_setting_is_the_models() {
        for said in [
            "switch to firefox",
            "turn off the lights",
            "set an alarm for 7",
            "switch to dark mode in firefox",
            "turn on brightness",
            "make it brighter",
            // A language or a workspace, as well as a keyboard layout or a display's scale.
            "switch to german",
            "switch to 2",
            "update firefox",
            "update everything in the document",
            "upgrade",
        ] {
            assert!(parse(said).is_err(), "{said}");
        }
    }

    #[test]
    fn a_workspace_by_its_number() {
        for (said, number) in [
            ("go to workspace 4", 4),
            ("Go to workspace 4.", 4),
            ("please switch to workspace two", 2),
            ("take me to desktop 10 please", 10),
            ("show workspace number 3", 3),
            ("open workspace 5", 5),
            ("workspace 1", 1),
        ] {
            assert_eq!(
                parse(said).unwrap(),
                [Action::Workspace { number }],
                "{said}"
            );
        }
        assert_eq!(
            parse("go to workspace 2 and open firefox").unwrap(),
            [Action::Workspace { number: 2 }, launch("firefox")]
        );
        for said in [
            "move this window to workspace 2",
            "go to the next workspace",
            "go to workspace 0",
            "go to workspace 400",
            "go to workspace",
            "go to workspace 4 of the project board",
            "go to 4",
            "go to workspace \"4\"",
        ] {
            let parsed = parse(said).unwrap_or_default();
            let goes = |a: &Action| matches!(a, Action::Workspace { .. });
            assert!(!parsed.iter().any(goes), "{said}: {parsed:?}");
        }
    }

    #[test]
    fn whether_a_request_names_a_workspace() {
        let named = |request: &str, number| !mentions(&plain_words(request), number).is_empty();
        assert!(named("open the editor on workspace 4", 4));
        assert!(named("Workspace two, please: what's there?", 2));
        assert!(named("look at desktop number 3 (the notes)", 3));
        assert!(!named("open the editor on workspace 4", 3));
        assert!(!named("open 4 tabs", 4));
        assert!(!named("go to the next workspace", 2));
        assert!(about_workspaces("go to the next workspace"));
        assert!(about_workspaces("how many workspaces?"));
        assert!(about_workspaces("\"go to workspace 4\" → done"));
        assert!(!about_workspaces("open 4 tabs"));
    }

    #[test]
    fn only_a_request_that_asks_to_go_to_a_workspace_moves_the_view() {
        for (said, number) in [
            ("go to workspace 4", 4),
            ("Go to workspace 4.", 4),
            ("please switch to workspace two", 2),
            ("take me to desktop 10 please", 10),
            ("show workspace number 3", 3),
            ("open workspace 5", 5),
            ("workspace 1", 1),
            ("now workspace 5", 5),
            ("and back to workspace 2", 2),
            ("go to workspace 2 and open firefox", 2),
            ("open firefox and then workspace 3", 3),
            ("switch over to workspace 7", 7),
            ("I want to see workspace 3", 3),
            (
                "In Tester form, put Bled into Place, then go to workspace 7",
                7,
            ),
            (
                "On workspace 7 there is a form: switch to workspace 7 and fill it in",
                7,
            ),
            ("show me the form on workspace 7", 7),
            ("On workspace 7 there is a form, take me there", 7),
            (
                "I would like to look at workspace 4 now, bring me there.",
                4,
            ),
            ("show me what's on workspace 7", 7),
        ] {
            assert_eq!(going_to(said, number), Going::Asked, "{said}");
        }
        for said in [
            "In the window Tester form on workspace 7, put Lake trip into Title and Bled into Place",
            "In the window Tester form on workspace 7, put Lake trip into Title and Bled into Place.",
            "in Tester form, workspace 7, put Lake trip into Title",
            "in Tester form (workspace 7) put Lake trip into Title",
            "Workspace 7, Tester form: put Lake trip into Title",
            "On workspace 7, open the File menu",
            "open the editor on workspace 7",
            "the form that is open on workspace 7: what does Title say?",
            "What's on workspace 7?",
            "look at workspace 7 and tell me what the form says",
            "move this window to workspace 7",
            "fill in the form on workspace 7, but don't go to workspace 7",
            "Fill in the form on workspace 7 without switching to workspace 7",
            "do not show workspace 7, just fill in the form there",
            "In the form on workspace 7, type \"go to workspace 7\"",
            "In the form on workspace 7, type “show me workspace 7”",
            "In the form on workspace 7, switch All day on",
            "Which name is in the form on workspace 7? Show me the list of files here.",
        ] {
            assert_eq!(going_to(said, 7), Going::Place, "{said}");
        }
        for said in [
            "go to the next workspace",
            "go to workspace 4",
            "now 7",
            "focus mode",
            "go to Title in the form on workspace 7 and type Bled",
            "switch to the form on workspace 7",
            "On workspace 7 there is a form, go there",
            "copy Title from workspace 6 to workspace 7 and take me there",
            "In the form on workspace 7, put Bled into Place and show me the result",
            "put me on workspace 7",
            "change the workspace 7 form's title to Lake trip",
        ] {
            assert_eq!(going_to(said, 7), Going::Unclear, "{said}");
        }
    }

    #[test]
    fn what_goes_to_a_workspace_without_a_model_asks_for_it() {
        for said in [
            "go to workspace 4",
            "please switch to workspace four",
            "change to desktop 4",
            "show me workspace 4",
            "take me to my workspace 4",
            "open workspace 4",
            "workspace 4",
            "open firefox and go to workspace 4",
            "workspace 4 and open firefox",
        ] {
            let plan = parse(said).unwrap();
            assert!(plan.contains(&Action::Workspace { number: 4 }), "{said}");
            assert_eq!(going_to(said, 4), Going::Asked, "{said}");
        }
    }

    #[test]
    fn a_new_window_of_an_app_launches_it() {
        assert_eq!(parse("open a new terminal").unwrap(), [launch("terminal")]);
        assert_eq!(
            parse("open another firefox window").unwrap(),
            [launch("firefox")]
        );
        assert_eq!(parse("open the files app").unwrap(), [launch("files")]);
        // A new window of what is open is the model's.
        assert!(parse("open a new window").is_err());
    }

    #[test]
    fn joining_words_split_only_before_a_verb() {
        assert_eq!(
            parse("type 'salt and pepper'").unwrap(),
            [typed("salt and pepper")]
        );
        assert_eq!(
            parse("Open Firefox, then type \"Hello, World\" and press Enter").unwrap(),
            [launch("firefox"), typed("Hello, World"), keys(&["enter"])]
        );
        assert_eq!(
            parse("please open the files app; and then please type 'x'").unwrap(),
            [launch("files"), typed("x")]
        );
    }

    fn open(url: &str) -> Action {
        Action::Open { url: url.into() }
    }

    #[test]
    fn the_web() {
        let ddg = "https://duckduckgo.com/?q=";
        let google = "https://www.google.com/search?q=";
        for (request, url) in [
            ("open example.com", "https://example.com".to_owned()),
            ("go to example.com", String::new()),
            (
                "open https://wiki.archlinux.org/title/Hyprland",
                "https://wiki.archlinux.org/title/Hyprland".into(),
            ),
            ("google arch linux wiki", format!("{google}arch+linux+wiki")),
            ("Google for “Hyprland lua”", format!("{google}Hyprland+lua")),
            (
                "search the web for Rust traits",
                format!("{ddg}Rust+traits"),
            ),
            ("search google for rust", format!("{google}rust")),
            ("search for rust online", format!("{ddg}rust")),
            ("search for rust on google", format!("{google}rust")),
            (
                "look up the weather in Helsinki",
                format!("{ddg}the+weather+in+Helsinki"),
            ),
            ("visit arch linux wiki", format!("{ddg}%5Carch+linux+wiki")),
            ("visit archlinux.org", "https://archlinux.org".into()),
        ] {
            let parsed = parse(request);
            if url.is_empty() {
                assert!(parsed.is_err(), "{request:?} gave {parsed:?}");
            } else {
                assert_eq!(parsed.unwrap(), [open(&url)], "{request:?}");
            }
        }
        // Words that point at something, or another thing to do: not a search for those words.
        for said in [
            "google this error",
            "look up my next meeting",
            "visit bbc.com and read me the headlines",
            "search the web for rust, then tell me who made it",
            "search for spider web",
        ] {
            assert!(parse(said).is_err(), "{said}");
        }
        assert_eq!(
            parse("google 'salt and pepper'").unwrap(),
            [open(&format!("{google}salt+and+pepper"))]
        );
        assert_eq!(
            parse("Open example.com.").unwrap(),
            [open("https://example.com")]
        );
        // In an app, a search is the model's; "open" with words is an app (or the daemon's).
        assert!(parse("search for rust").is_err());
        assert_eq!(
            parse("open arch linux wiki").unwrap(),
            [launch("arch linux wiki")]
        );
    }

    #[test]
    fn a_launch_ends_at_any_separator() {
        let steps = plan("open firefox and search the web for arch linux");
        assert_eq!(
            steps,
            [
                Step::Act(launch("firefox")),
                Step::Act(open("https://duckduckgo.com/?q=arch+linux")),
            ]
        );
        let steps = plan("open text editor and open the main menu");
        assert!(
            matches!(&steps[0], Step::Act(Action::Launch { query, .. }) if query == "text editor")
        );
        // Typed text and keys keep theirs.
        assert_eq!(
            parse("type 'salt and pepper'").unwrap(),
            vec![Action::Type {
                text: "salt and pepper".into()
            }]
        );
    }

    #[test]
    fn quotes_keep_text_together() {
        assert_eq!(
            parse(r#"type "open the door, then press" and press enter"#).unwrap(),
            [typed("open the door, then press"), keys(&["enter"])]
        );
        assert_eq!(parse("type “Größe ✓”").unwrap(), [typed("Größe ✓")]);
        assert_eq!(parse("type ‘one, two’").unwrap(), [typed("one, two")]);
        assert_eq!(parse("type 'don't stop'").unwrap(), [typed("don't stop")]);
        // An apostrophe inside a word opens nothing.
        assert!(parse("type the page's title").is_err());
    }

    #[test]
    fn keys_and_clicks() {
        assert_eq!(
            parse("press ctrl+l and enter").unwrap(),
            [keys(&["ctrl+l"]), keys(&["enter"])]
        );
        assert_eq!(
            parse("hit Control Shift T").unwrap(),
            [keys(&["control+shift+t"])]
        );
        assert_eq!(parse("Press Enter.").unwrap(), [keys(&["enter"])]);
        assert_eq!(parse("press ctrl+.").unwrap(), [keys(&["ctrl+."])]);
        // Named, not where the pointer happens to be.
        assert!(parse("click \"Send\"").is_err());
        assert_eq!(
            parse("click at 640, 400 and type 'hi'").unwrap(),
            [
                Action::Click {
                    at: Some(Point { x: 640, y: 400 }),
                    button: MouseButton::Left,
                    double: false,
                },
                typed("hi")
            ]
        );
    }

    #[test]
    fn plans_leave_the_rest_to_the_model() {
        // One clause the grammar doesn't understand gives the model the whole request: it may
        // change what the others mean.
        assert_eq!(
            plan("open firefox, click the search box and type 'hello world'"),
            [Step::Goal {
                text: "open firefox, click the search box and type 'hello world'".into(),
                one_action: None,
                expect: None,
            }]
        );
        assert_eq!(
            plan("type 'good morning' and send it to the group"),
            [Step::Goal {
                text: "type 'good morning' and send it to the group".into(),
                one_action: None,
                expect: None,
            }]
        );
        assert_eq!(
            plan("make me a sandwich"),
            [Step::Goal {
                text: "make me a sandwich".into(),
                one_action: None,
                expect: None,
            }]
        );
        assert_eq!(
            plan("open a terminal and type 'hi'"),
            [Step::Act(launch("terminal")), Step::Act(typed("hi"))]
        );
        assert!(plan("  ").is_empty());
    }

    #[test]
    fn clicking_a_text_field_expects_it_focused() {
        let expect = |request: &str| match plan(request).as_slice() {
            [Step::Goal { expect, .. }] => *expect,
            other => panic!("{request:?} planned as {other:?}"),
        };
        assert_eq!(expect("click the search box"), Some(Expect::TextFocus));
        assert_eq!(expect("click the address bar"), Some(Expect::TextFocus));
        assert_eq!(expect("click on the name field"), Some(Expect::TextFocus));
        assert_eq!(expect("click the search button"), None);
        assert_eq!(expect("click the menu bar"), None);
        assert_eq!(expect("click the check box"), None);
        // Only clicks: typing into a field is not a focus check.
        assert_eq!(expect("fill in the search box"), None);
    }

    #[test]
    fn the_rest_goes_to_the_model() {
        let error = parse("open firefox, click the search box and type hello world").unwrap_err();
        assert_eq!(error.clause, "click the search box");
        assert!(parse("make me a sandwich").is_err());
        assert!(parse("open").is_err());
        assert!(parse("   ").is_err());
    }
}
