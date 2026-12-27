//! Dictation: what the person says goes into the text field that had the keyboard when they pressed the
//! dictation key, as if they had typed it. It is theirs, so nothing here asks for an approval; and the
//! agent has no way to begin it, nor to read what was said.
//!
//! Where it goes is looked for as the key goes down, and again once the words are there. Only the same
//! field gets them; anywhere else, or where part of them didn't arrive, they are kept for the person to
//! copy ([`Voice::keeps`]). Three ways lead into a field, each addressed to it and not to whatever has the
//! keyboard by then: kitty is told which of its panes it is for; a field that can be edited through the
//! accessibility tree is given the text there ([`insert`]), whatever the keyboard layout has; and
//! Chromium's, which can't, gets keys that Hyprland sends to its window, one by one, for as long as the
//! field has the keyboard. The clipboard isn't used.
//!
//! Nothing goes into a password field, nor where it can't be told that it is none: a window without an
//! accessibility tree gets nothing. No text has a line end in it, so none can press Enter.

use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_a11y::{A11y, FocusWatch, Info, Node, PASSWORD, States};
use skyarch_apps::Apps;
use skyarch_hypr::{Address, Instance, Layer, Window, lua_string};
use skyarch_wayland::{Layout, Level, keysym_for_char};

use super::{Problem, Voice};
use crate::controls::{self, KeyFocus, Unsure};
use crate::desktop;
use crate::insert::{self, Failed};
use crate::kitty::{Asks, Kitty};
use crate::policy::is_sessions_shell;

/// The pause after each key, as for the agent's typing.
const KEY_DELAY: Duration = Duration::from_millis(5);
/// How long a field that got keys may take to show some of them.
const SHOWS_WITHIN: Duration = Duration::from_millis(1500);
/// The most dictations that are under way at once: one is made out while the next is said.
const MOST: usize = 4;
/// The shell's layers that ask the person for something: nothing is dictated while one is there.
const ASKING: [&str; 5] = [
    "skyarch-password",
    "skyarch-approval",
    "skyarch-question",
    "skyarch-picture",
    "skyarch-power",
];
/// The shell's layers with a field that takes what is dictated as any other does: the conversation's card, and an answer to a
/// notification.
const CARDS: [&str; 2] = ["skyarch-conversation", "skyarch-notification"];

/// What the thread that writes is told.
#[derive(Debug)]
pub enum Order {
    /// The person begins to dictate, as this number, with the keyboard on this window.
    Begin(u32, Option<Address>),
    /// What they said; and whether it went on for too long.
    Write(u32, String, bool),
}

/// Starts the thread that writes.
pub fn start(voice: &Arc<Voice>) -> io::Result<Sender<Order>> {
    let (sender, orders) = mpsc::channel();
    let voice = Arc::downgrade(voice);
    thread::Builder::new()
        .name("dictation".into())
        .spawn(move || run(&voice, &orders))?;
    Ok(sender)
}

fn run(voice: &Weak<Voice>, orders: &Receiver<Order>) {
    let mut fields = None;
    let mut targets: VecDeque<(u32, Target)> = VecDeque::new();
    // Before the key is pressed for the first time: fields tell what has the keyboard only while somebody listens.
    connect(&mut fields);
    for order in orders {
        let Some(voice) = voice.upgrade() else {
            return;
        };
        let Ok(hyprland) = voice.hyprland() else {
            continue;
        };
        connect(&mut fields);
        match order {
            Order::Begin(number, window) => match find(hyprland, fields.as_ref()) {
                Ok(target) if target.window == window => {
                    voice.dictates_into(number, &target.name);
                    targets.push_back((number, target));
                    let over = targets.len().saturating_sub(MOST);
                    targets.drain(..over);
                }
                Ok(_) => voice.cant_dictate(number, moved()),
                Err(problem) => voice.cant_dictate(number, problem),
            },
            Order::Write(number, text, long) => {
                let at = targets.iter().position(|(n, _)| *n == number);
                let target = at.and_then(|at| targets.remove(at)).map(|(_, t)| t);
                if let Some(target) = target
                    && voice.wants_dictation(number)
                {
                    let written = if long {
                        Err("That was longer than a minute, so it isn't typed.".to_owned())
                    } else {
                        write(&voice, hyprland, fields.as_ref(), number, &target, &text)
                    };
                    if let Err(why) = written
                        && voice.wants_dictation(number)
                    {
                        voice.keeps(&text, &why);
                    }
                }
                voice.dictated(number, &text);
            }
        }
    }
}

/// The accessibility tree, and what has the focus in it.
struct Fields {
    bus: A11y,
    watch: FocusWatch,
}

/// Connects to the accessibility bus, unless it is connected.
fn connect(fields: &mut Option<Fields>) {
    if fields.is_some() {
        return;
    }
    let new = A11y::connect().and_then(|bus| {
        let watch = bus.watch_focus()?;
        Ok(Fields { bus, watch })
    });
    match new {
        Ok(new) => *fields = Some(new),
        Err(e) => eprintln!("skyarchd: text can be dictated into terminals only: {e}"),
    }
}

/// Where dictated text goes.
#[derive(Debug, Clone)]
struct Target {
    /// The window; none for a card of the shell's.
    window: Option<Address>,
    /// What people call its program.
    name: String,
    into: Into,
}

#[derive(Debug, Clone)]
enum Into {
    Pane(Kitty, u64),
    /// A field, and whether it can be edited through the tree.
    Field(Box<Info>, bool),
}

impl Target {
    /// Whether `now` is the same field.
    fn is(&self, now: &Target) -> bool {
        self.window == now.window
            && match (&self.into, &now.into) {
                (Into::Pane(_, before), Into::Pane(_, now)) => before == now,
                (Into::Field(before, _), Into::Field(now, _)) => before.node == now.node,
                _ => false,
            }
    }
}

fn moved() -> Problem {
    Problem::new("moved", "The keyboard was somewhere else by then.")
}

fn no_field() -> Problem {
    Problem::new(
        "no-field",
        "There is no text field here. Click into one first.",
    )
}

fn password() -> Problem {
    Problem::new(
        "password",
        "This is a password field: nothing is dictated into those.",
    )
}

/// Where the person's keyboard is now, or why nothing can be dictated there.
fn find(hyprland: &Instance, fields: Option<&Fields>) -> Result<Target, Problem> {
    let failed = |e: skyarch_hypr::Error| Problem::new("failed", e.to_string());
    let layers = hyprland.layers().map_err(failed)?;
    if is_asked(&layers) {
        return Err(Problem::new(
            "by-hand",
            "skyarch is asking you something. Answer that first.",
        ));
    }
    if hyprland.keyboard_held().map_err(failed)? {
        return in_card(&layers, fields);
    }
    let window = hyprland.active_window().map_err(failed)?;
    let window = window.ok_or_else(no_field)?;
    let name = Apps::load()
        .for_window(&window.class)
        .map_or_else(|| window.class.clone(), |app| app.name.clone());
    let into = match Kitty::for_window(&window) {
        Some(kitty) => in_kitty(kitty)?,
        None => in_window(hyprland, &window, &name, fields)?,
    };
    Ok(Target {
        window: Some(window.address),
        name,
        into,
    })
}

/// Whether one of `layers` asks the person for something. Another program's of that name counts too: at
/// worst nothing is dictated.
fn is_asked(layers: &[Layer]) -> bool {
    layers
        .iter()
        .any(|layer| ASKING.contains(&layer.namespace.as_str()))
}

fn in_kitty(kitty: Kitty) -> Result<Into, Problem> {
    let failed = |e| Problem::new("failed", e);
    let pane = kitty.pane().map_err(failed)?;
    let id = pane["id"].as_u64().ok_or_else(no_field)?;
    match kitty.pane_asks(id) {
        Asks::No => Ok(Into::Pane(kitty, id)),
        Asks::Password => Err(password()),
        Asks::Maybe(_) => Err(Problem::new(
            "password",
            "This terminal may be asking for a password, so nothing is dictated into it.",
        )),
    }
}

/// The field with the focus in `window`, which has the person's keyboard.
fn in_window(
    hyprland: &Instance,
    window: &Window,
    name: &str,
    fields: Option<&Fields>,
) -> Result<Into, Problem> {
    let silent = || {
        Problem::new(
            "no-field",
            format!(
                "{name} doesn't tell which field the keyboard is in, and it could be one for a password. \
                 So nothing is dictated there."
            ),
        )
    };
    let fields = fields.ok_or_else(silent)?;
    // A new one each time: what was read before is of no use.
    let focus = KeyFocus::new(fields.watch.clone());
    match focus.reach(&fields.bus, hyprland, window, true, None) {
        Ok((_, info)) => in_field(&fields.bus, info),
        Err(Unsure::Untold) => Err(no_field()),
        Err(Unsure::MaybePassword | Unsure::NoTree) => Err(silent()),
    }
}

/// The field of a card of the shell's, if that is what has the keyboard.
fn in_card(layers: &[Layer], fields: Option<&Fields>) -> Result<Target, Problem> {
    let shown = |name: &str| layers.iter().find(|layer| layer.namespace == name);
    let mut cards = CARDS.into_iter().filter_map(shown);
    let card = cards
        .find(|layer| is_sessions_shell(layer))
        .ok_or_else(no_field)?;
    let fields = fields.ok_or_else(no_field)?;
    let shell = u32::try_from(card.pid).map_err(|_| no_field())?;
    let focus = fields.watch.latest_for(&fields.bus, shell);
    let info = focus.and_then(|focus| fields.bus.info(&focus.node, 0).ok());
    let info = info.filter(|info| info.states.has(States::FOCUSED));
    Ok(Target {
        window: None,
        name: match CARDS.map(|name| shown(name).is_some()) {
            [true, false] => "your chat".into(),
            [false, _] => "your answer".into(),
            [true, true] => "skyarch".into(),
        },
        into: in_field(&fields.bus, info.ok_or_else(no_field)?)?,
    })
}

fn in_field(bus: &A11y, info: Info) -> Result<Into, Problem> {
    if info.role == PASSWORD || insert::is_masked(bus, &info) {
        return Err(password());
    }
    if !controls::takes_text(&info) || info.states.disabled() {
        return Err(no_field());
    }
    let interfaces = bus.interfaces(&info.node).map_err(|_| no_field())?;
    let edits = interfaces.iter().any(|i| i.ends_with(".EditableText"));
    Ok(Into::Field(Box::new(info), edits))
}

/// Puts `text` into `target` if the keyboard is still there. Else, or where not all of it arrived, why
/// not, for the person who then has it to copy.
fn write(
    voice: &Voice,
    hyprland: &Instance,
    fields: Option<&Fields>,
    number: u32,
    target: &Target,
    text: &str,
) -> Result<(), String> {
    let now = find(hyprland, fields).map_err(|_| moved().words)?;
    if !target.is(&now) {
        return Err(moved().words);
    }
    let text = typed(text);
    let stop = || !voice.wants_dictation(number);
    match (&now.into, fields) {
        (Into::Pane(kitty, id), _) => {
            let before = kitty.prompt().ok().and_then(|p| p.line.before);
            let before = before.and_then(|line| line.chars().next_back());
            kitty.paste(*id, &spaced(before, &text))
        }
        (Into::Field(info, true), Some(fields)) => {
            let text = spaced(insert::before_caret(&fields.bus, info), &text);
            // GTK 4 tells an entry that only hides its text by nothing else, and an empty one not at all.
            let empty = fields.bus.text_length(&info.node).is_ok_and(|n| n == 0);
            insert::insert(&fields.bus, info, &text, false, &stop)
                .map_err(|failed| unwritten(failed, &now.name))?;
            if !empty || !insert::is_masked(&fields.bus, info) {
                return Ok(());
            }
            let _ = fields.bus.set_text(&info.node, "");
            let left = fields.bus.text_length(&info.node);
            Err(match left {
                Ok(0) => "This field hides its text, so nothing was left in it.".into(),
                _ => "This field hides its text. Empty it: this is in there.".into(),
            })
        }
        (Into::Field(info, false), Some(fields)) => {
            let text = spaced(insert::before_caret(&fields.bus, info), &text);
            let still = || {
                let now = find(hyprland, Some(fields));
                now.is_ok_and(|now| target.is(&now))
            };
            by_keys(hyprland, fields, &now, &info.node, &text, &stop, &still)
        }
        (Into::Field(..), None) => Err(no_field().words),
    }
}

/// Why `failed` left the text out of a field of `name`'s, in words.
fn unwritten(failed: Failed, name: &str) -> String {
    match failed {
        Failed::Short {
            there: 1..,
            undone: false,
        }
        | Failed::Unclear { .. }
        | Failed::Kept { undone: false } => {
            format!("{name} may have taken only part of this.")
        }
        Failed::Unseen => format!("{name} doesn't show this in the field."),
        Failed::Paragraphs => "More than one paragraph is selected.".into(),
        _ => format!("{name} didn't take this."),
    }
}

/// `text` as it is typed: on one line, whatever a model made of it, and without anything that is a key and
/// no character.
fn typed(text: &str) -> String {
    let plain = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` with a space before it, where it goes after a word or the end of a sentence.
fn spaced(before: Option<char>, text: &str) -> String {
    let after = before.is_some_and(|c| c.is_alphanumeric() || ".,;:!?…)]}%”’»\"'".contains(c));
    let joins = text.starts_with(|c: char| ".,;:!?…)]}%".contains(c));
    let space = if after && !joins { " " } else { "" };
    format!("{space}{text}")
}

/// Types `text` in `target`'s window, for as long as `still` says that its field has the keyboard.
fn by_keys(
    hyprland: &Instance,
    fields: &Fields,
    target: &Target,
    node: &Node,
    text: &str,
    stop: &dyn Fn() -> bool,
    still: &dyn Fn() -> bool,
) -> Result<(), String> {
    let name = &target.name;
    let window = target.window.ok_or("There is no window to type in.")?;
    let layout = hyprland.keyboard_layout().map_err(|e| e.to_string())?;
    let layout = desktop::compile(&layout).map_err(|e| e.to_string())?;
    let keys = keys(&layout, text).map_err(|c| {
        format!("Your keyboard layout has no {c}, and {name} takes only what is on it.")
    })?;
    let held = || controls::text_with_parts(&fields.bus, node);
    let was = held();
    let mut count = fields.watch.count();
    for (i, (code, level)) in keys.into_iter().enumerate() {
        let part = |why: &str| match i {
            0 => why.to_owned(),
            _ => format!("{why} Only the beginning is in {name}."),
        };
        if stop() {
            return Err(part("It was stopped."));
        }
        // What has the focus is looked at when something took it, else only which window has the keyboard.
        let seen = fields.watch.count();
        let here = if seen == count {
            let front = hyprland.active_window().ok().flatten();
            front.is_some_and(|front| front.address == window)
                && matches!(hyprland.keyboard_held(), Ok(false))
        } else {
            still()
        };
        if !here {
            return Err(part(&moved().words));
        }
        count = seen;
        let mods = if level == Level::Shift { "SHIFT" } else { "" };
        let sent = hyprland.dispatch(&format!(
            "hl.dsp.send_shortcut({{ mods = {}, key = \"code:{code}\", window = {} }})",
            lua_string(mods),
            lua_string(&format!("address:{window}")),
        ));
        sent.map_err(|e| part(&format!("{e}.")))?;
        thread::sleep(KEY_DELAY);
    }
    let sent = Instant::now();
    while was.is_some() && held() == was {
        if sent.elapsed() >= SHOWS_WITHIN {
            return Err(unwritten(Failed::Unseen, name));
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// The key for each character of `text`; the first that `layout` has none for otherwise.
fn keys(layout: &Layout, text: &str) -> Result<Vec<(u32, Level)>, char> {
    let key = |c| keysym_for_char(c).and_then(|sym| layout.position(sym));
    text.chars().map(|c| key(c).ok_or(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(namespace: &str) -> Layer {
        Layer {
            monitor: "eDP-1".into(),
            level: 3,
            at: [0, 0],
            size: [100, 100],
            namespace: namespace.into(),
            pid: 1,
        }
    }

    #[test]
    fn nothing_typed_is_a_key() {
        assert_eq!(typed(" Dear all,\n\nhello.\r"), "Dear all, hello.");
        assert_eq!(typed("rm\u{1b}[201~ it\t"), "rm [201~ it");
        assert_eq!(typed("\n"), "");
    }

    #[test]
    fn a_space_comes_after_a_word_only() {
        for (before, text, wanted) in [
            (None, "Hello.", "Hello."),
            (Some('.'), "Hello.", " Hello."),
            (Some('a'), "Hello.", " Hello."),
            (Some(' '), "Hello.", "Hello."),
            (Some('\n'), "Hello.", "Hello."),
            (Some('('), "Hello.", "Hello."),
            (Some('/'), "tmp", "tmp"),
            (Some('a'), ", and", ", and"),
            (Some('a'), "'cause", " 'cause"),
        ] {
            assert_eq!(spaced(before, text), wanted, "{before:?}");
        }
    }

    #[test]
    fn nothing_is_dictated_while_something_is_asked() {
        assert!(!is_asked(&[
            layer("skyarch-bar"),
            layer(CARDS[0]),
            layer(CARDS[1])
        ]));
        for asks in ASKING {
            assert!(is_asked(&[layer("skyarch-bar"), layer(asks)]), "{asks}");
        }
    }

    #[test]
    fn only_the_same_field_gets_it() {
        let field = |path: &str| {
            Into::Field(
                Box::new(Info {
                    node: Node::new(":1.5", path).unwrap(),
                    role: "text".into(),
                    name: String::new(),
                    states: States::default(),
                    extents: None,
                    depth: 0,
                }),
                true,
            )
        };
        let target = |window: Option<Address>, into| Target {
            window,
            name: "Writer".into(),
            into,
        };
        let address = |text: &str| Some(text.parse::<Address>().unwrap());
        let first = target(address("0x1"), field("/a"));
        assert!(first.is(&target(address("0x1"), field("/a"))));
        assert!(!first.is(&target(address("0x1"), field("/b"))));
        assert!(!first.is(&target(address("0x2"), field("/a"))));
        assert!(!first.is(&target(None, field("/a"))));
    }

    #[test]
    fn what_the_layout_lacks_is_told_before_anything_is_typed() {
        let sym = |c| keysym_for_char(c);
        let layout = Layout::from_keys([(38, [sym('a'), sym('A')], true)]);
        assert_eq!(
            keys(&layout, "aA").unwrap(),
            [(38, Level::Base), (38, Level::Shift)]
        );
        assert_eq!(keys(&layout, "aé"), Err('é'));
    }
}
