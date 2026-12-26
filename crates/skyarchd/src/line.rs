//! What skyarch typed on a terminal's line since that was last entered or cleared.
//!
//! It is kept for two things. What was typed at a password prompt or into a password field must not
//! come to stand on a command line, where the shell shows it, keeps it in its history and runs it:
//! not when it is typed in parts either ([`Line::puts`]). And where a line can't be read, as in a
//! shell that shows nothing of what is typed, the card says what skyarch typed there ([`Line::typed`]).
//!
//! The keys are followed as a shell's line editor takes them. What some do can't be known, as Tab, which
//! may complete a name: from then on the keys themselves are what is told. What went to a program that has
//! gone since is most likely not on the line, but it may have been typed ahead: it is set aside
//! ([`Line::starts`]), and told unless what was typed since shows. A password is looked for in it as well,
//! joined with what was typed since ([`Line::check`]). In memory only, while a request runs; afterwards it
//! is only known that something was left there.

use skyarch_tools::Action;
use skyarch_wayland::{KeyCombo, Modifiers, keysym_for_char};

use crate::chats::Stopped;
use crate::kitty::Reader;
use crate::left;
use crate::repeats::strokes;
use crate::secrets::{Secrets, character};
use crate::settled;

/// What the audit log says when a password would go on a command line.
pub const PASSWORD: &str = "what was typed into a password field would go on a command line";

/// See the module's documentation. It has no `Debug`: the text may be a password.
#[derive(Clone)]
pub struct Line {
    text: Text,
    /// The same, had the keys that count begun earlier or later: whether a program or a shell that isn't in
    /// front any more took those before with it can't be told. For a password only ([`Line::spells`]).
    others: Vec<Text>,
    /// Every key since the line was empty is one whose doing is known.
    sure: bool,
    /// A password was cut off the line with ctrl+u, which a shell can put back.
    cut: bool,
    /// What was typed and pressed since the line was empty.
    log: Vec<Stroke>,
    /// All of it was seen on the line: from then on that counts, whatever the person makes of it.
    seen: bool,
    /// An earlier request left something there.
    left: bool,
    /// What went to programs that have gone since.
    aside: Vec<Stroke>,
    /// What was in front when the last keys came, if that is known.
    reader: Option<Reader>,
}

/// What the keys made of an empty line.
#[derive(Clone, Default, PartialEq, Eq)]
struct Text {
    before: Vec<char>,
    /// What is after the cursor.
    after: Vec<char>,
}

#[derive(Clone, PartialEq, Eq)]
enum Stroke {
    /// A character, a tab or another control character among them.
    Typed(char),
    /// A key that types none, by its name.
    Key(String),
}

/// What skyarch typed on a line.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum Typed {
    /// This stands there.
    Line(String),
    /// These were the keys; the program that reads them may have made something else of them.
    Keys(String),
}

impl Default for Line {
    fn default() -> Line {
        Line {
            text: Text::default(),
            others: Vec::new(),
            sure: true,
            cut: false,
            log: Vec::new(),
            seen: false,
            left: false,
            aside: Vec::new(),
            reader: None,
        }
    }
}

/// What a key that types nothing does to the line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Does {
    /// It is entered or dropped, and the next one begins.
    Enter,
    Drop,
    /// Cuts off what is before or after the cursor, or the word before it.
    CutBefore,
    CutAfter,
    CutWord,
    Backspace,
    Delete,
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    /// Nothing to the line.
    Nothing,
    /// Puts back what was cut off, or undone.
    PutBack,
    Unknown,
}

fn does(key: KeyCombo) -> Does {
    if left::enters(key) {
        return Does::Enter;
    }
    let is = |name: &str| name.parse() == Ok(key);
    let known = [
        ("ctrl+c", Does::Drop),
        ("ctrl+u", Does::CutBefore),
        ("ctrl+k", Does::CutAfter),
        ("ctrl+w", Does::CutWord),
        ("backspace", Does::Backspace),
        ("ctrl+h", Does::Backspace),
        ("delete", Does::Delete),
        ("left", Does::Left),
        ("right", Does::Right),
        ("ctrl+left", Does::WordLeft),
        ("ctrl+right", Does::WordRight),
        ("home", Does::Home),
        ("ctrl+a", Does::Home),
        ("end", Does::End),
        ("ctrl+e", Does::End),
        ("ctrl+l", Does::Nothing),
        ("ctrl+y", Does::PutBack),
        ("alt+y", Does::PutBack),
        ("ctrl+_", Does::PutBack),
        ("ctrl+shift+_", Does::PutBack),
        ("ctrl+shift+minus", Does::PutBack),
        ("ctrl+/", Does::PutBack),
    ];
    let found = known.iter().find(|(name, _)| is(name));
    found.map_or(Does::Unknown, |(_, does)| *does)
}

impl Text {
    fn all(&self) -> String {
        self.before.iter().chain(&self.after).collect()
    }

    fn press(&mut self, key: KeyCombo) {
        if let Some(c) = character(&key) {
            self.before.push(c);
            return;
        }
        let word = |c: &char| c.is_alphanumeric();
        match does(key) {
            Does::CutBefore => self.before.clear(),
            Does::CutAfter => self.after.clear(),
            Does::CutWord => {
                while self.before.pop_if(|c| c.is_whitespace()).is_some() {}
                while self.before.pop_if(|c| !c.is_whitespace()).is_some() {}
            }
            Does::Backspace => {
                self.before.pop();
            }
            Does::Delete => {
                if !self.after.is_empty() {
                    self.after.remove(0);
                }
            }
            Does::Left => self.back(1),
            Does::Right => self.on(1),
            Does::WordLeft => {
                let there = self.before.iter().rev();
                let gap = there.clone().take_while(|c| !word(c)).count();
                self.back(gap + there.skip(gap).take_while(|c| word(c)).count());
            }
            Does::WordRight => {
                let there = self.after.iter();
                let gap = there.clone().take_while(|c| !word(c)).count();
                self.on(gap + there.skip(gap).take_while(|c| word(c)).count());
            }
            Does::Home => self.back(usize::MAX),
            Does::End => self.on(usize::MAX),
            // Those that end the line, or whose doing isn't known, are the line's to follow.
            Does::Nothing | Does::Enter | Does::Drop | Does::PutBack | Does::Unknown => {}
        }
    }

    fn back(&mut self, by: usize) {
        let at = self.before.len().saturating_sub(by);
        let moved = self.before.split_off(at);
        self.after.splice(0..0, moved);
    }

    fn on(&mut self, by: usize) {
        let to = by.min(self.after.len());
        self.before.extend(self.after.drain(..to));
    }
}

impl Line {
    /// Keys are about to go to what is in front `now`. Where the program that got the last ones has gone, it
    /// most likely took them with it, as `less` does with `q`. But a shell gets what a program left unread,
    /// so they are set aside and not dropped. `None` where it can't be told: then they stay.
    pub fn starts(&mut self, now: Option<&Reader>) {
        let was = self.reader.take();
        self.reader = now.cloned();
        let gone = |was: &Reader| now.is_some_and(|now| !now.has(&was.programs));
        let Some(was) = was.filter(gone) else {
            return;
        };
        let mut others = std::mem::take(&mut self.others);
        // Another shell, as in another tab, may have a line of its own.
        let mut other = Text::default();
        if !was.shell {
            if self.may_hold() {
                self.aside.append(&mut self.log);
            }
            other = std::mem::take(&mut self.text);
            *self = Line {
                cut: self.cut,
                left: self.left,
                aside: std::mem::take(&mut self.aside),
                reader: self.reader.take(),
                ..Line::default()
            };
        }
        if other != self.text && !others.contains(&other) {
            others.push(other);
        }
        self.others = others;
    }

    fn begin(&mut self) {
        *self = Line {
            cut: self.cut,
            reader: self.reader.take(),
            ..Line::default()
        };
    }

    /// The keys of `action` went there.
    pub fn follow(&mut self, action: &Action) {
        match action {
            Action::Type { text } => {
                for c in text.chars() {
                    self.log(Stroke::Typed(c));
                    match strokes(&Action::Type { text: c.into() }).first() {
                        Some(key) => self.press(*key),
                        // Sent as it is: a shell may take it for a key.
                        None => self.sure = false,
                    }
                }
            }
            Action::Key { combos } => {
                for name in combos {
                    let combos = vec![name.clone()];
                    for key in strokes(&Action::Key { combos }) {
                        let tab = keysym_for_char('\t') == Some(key.keysym);
                        self.log(match character(&key) {
                            Some(c) => Stroke::Typed(c),
                            None if tab && key.modifiers == Modifiers::NONE => Stroke::Typed('\t'),
                            None => Stroke::Key(name.to_lowercase()),
                        });
                        self.press(key);
                    }
                }
            }
            _ => {}
        }
    }

    fn log(&mut self, stroke: Stroke) {
        // Nothing of what came before is there any more.
        if self.sure && self.text == Text::default() {
            self.log.clear();
        }
        self.log.push(stroke);
        self.seen = false;
    }

    /// `key` was pressed there, as [`strokes`] writes it.
    pub fn press(&mut self, key: KeyCombo) {
        if character(&key).is_none() {
            match does(key) {
                Does::Enter | Does::Drop => return self.begin(),
                Does::PutBack | Does::Unknown => self.sure = false,
                _ => {}
            }
        }
        self.text.press(key);
        for other in &mut self.others {
            other.press(key);
        }
    }

    /// Not all that was to be typed there was.
    pub fn unsure(&mut self) {
        self.sure = false;
    }

    /// A password left there is cut off, by ctrl+u.
    pub fn cut_off(&mut self) {
        self.cut = true;
    }

    fn text(&self) -> String {
        self.text.all()
    }

    /// Whether one of the `secrets` may be on the line, whatever a program took of what was typed.
    fn spells(&self, secrets: &Secrets) -> bool {
        let mut texts = std::iter::once(&self.text).chain(&self.others);
        texts.any(|text| secrets.are_in(&text.all()))
    }

    /// Whether something that skyarch typed may be on the line.
    pub fn may_hold(&self) -> bool {
        !self.sure || self.left || !self.aside.is_empty() || !self.text().trim().is_empty()
    }

    /// What skyarch typed on the line; `None` where that isn't sure, or it is nothing.
    pub fn told(&self) -> Option<String> {
        let known = self.sure && !self.left && self.aside.is_empty();
        Some(self.text()).filter(|text| known && !text.trim().is_empty())
    }

    /// Whether `line` is what skyarch typed, and nothing else.
    pub fn is_all_of(&self, line: &str) -> bool {
        self.told().is_some_and(|text| settled::same(&text, line))
    }

    /// Whether an earlier request typed something that may be there.
    pub fn earlier(&self) -> bool {
        self.left
    }

    /// What skyarch typed there in this request, for the card where the line can't be read; `None` when it
    /// is nothing.
    pub fn typed(&self) -> Option<Typed> {
        let nothing = self.sure && self.text().trim().is_empty();
        if self.aside.is_empty() && self.sure {
            return (!nothing).then(|| Typed::Line(self.text()));
        }
        let keys: String = self
            .strokes()
            .map(|stroke| match stroke {
                Stroke::Typed(c) => c.to_string(),
                Stroke::Key(name) => format!("⟨{name}⟩"),
            })
            .collect();
        (!keys.is_empty()).then_some(Typed::Keys(keys))
    }

    /// All that was typed and pressed, with what was set aside first.
    fn strokes(&self) -> impl Iterator<Item = &Stroke> + Clone {
        self.aside.iter().chain(&self.log)
    }

    /// Whether one of the `secrets` was typed there.
    pub fn has(&self, secrets: &Secrets) -> bool {
        let typed = self.strokes().filter_map(|stroke| match stroke {
            Stroke::Typed(c) => Some(*c),
            Stroke::Key(_) => None,
        });
        // A tab in between may have done nothing.
        let without: String = typed.clone().filter(|c| !c.is_control()).collect();
        let spelt = [typed.collect(), without];
        self.spells(secrets) || spelt.iter().any(|text| secrets.are_in(text))
    }

    /// Whether what skyarch typed there shows on `line`, of which `before` is before the cursor if that is
    /// known. After Tab the line may hold more, and after a key as Up only what was typed since is
    /// looked for. Nor is what was set aside ([`Line::all_shows_on`]).
    pub fn shows_on(&self, line: &str, before: Option<&str>) -> bool {
        if self.seen {
            return true;
        }
        if self.sure {
            let begun: String = self.text.before.iter().collect();
            let after: String = self.text.after.iter().collect();
            return settled::holds_around(line, before, &begun, &after);
        }
        let known =
            |stroke: &Stroke| matches!(stroke, Stroke::Typed(c) if *c == '\t' || !c.is_control());
        let last = self.log.iter().rposition(|stroke| !known(stroke));
        let since = &self.log[last.map_or(0, |at| at + 1)..];
        let since: String = since
            .iter()
            .filter_map(|stroke| match stroke {
                Stroke::Typed(c) => Some(*c),
                Stroke::Key(_) => None,
            })
            .collect();
        settled::holds_completed(line, before, &since)
    }

    /// The same, of all that was typed. What a key as Up took away counts as missing, as it may just not
    /// be drawn. What was set aside, or is an earlier request's, may be there without showing only where
    /// nothing shows that is typed: some text has to, and one character may be the prompt's.
    pub fn all_shows_on(&self, line: &str, before: Option<&str>) -> bool {
        if self.seen {
            return true;
        }
        let hold = |strokes: &mut dyn Iterator<Item = &Stroke>| {
            let parts = strokes.map(|stroke| match stroke {
                Stroke::Typed(c) if !c.is_control() => *c,
                _ => '\t',
            });
            let parts: String = parts.collect();
            let some = parts.chars().filter(|c| !c.is_whitespace()).nth(1);
            (
                settled::holds_completed(line, before, &parts),
                some.is_some(),
            )
        };
        let (since, some) = match self.sure {
            true => {
                let some = self.text().chars().filter(|c| !c.is_whitespace()).nth(1);
                (self.shows_on(line, before), some.is_some())
            }
            false => hold(&mut self.log.iter()),
        };
        if !self.left && self.aside.is_empty() {
            return since;
        }
        since && some || !self.left && hold(&mut self.strokes()) == (true, true)
    }

    /// All that was typed there showed on a card.
    pub fn seen(&mut self) {
        self.seen = true;
    }

    /// The request that typed there is over: what it typed isn't kept.
    pub fn forget(&mut self) {
        *self = Line {
            left: self.may_hold(),
            ..Line::default()
        };
    }

    /// Refuses `action` in a terminal where no password prompt surely waits, if it puts one of the
    /// `secrets` on the line, in one piece or with what skyarch typed there before, or runs a line
    /// that skyarch put one on. What went to a program that has gone since counts as well, as the shell may
    /// have it. Keys that only take it away again aren't refused.
    pub fn check(&self, secrets: &Secrets, action: &Action) -> Result<(), Stopped> {
        if secrets.is_empty() {
            return Ok(());
        }
        let in_text = matches!(action, Action::Type { text } if secrets.are_in(text));
        match in_text || self.runs(secrets, action) {
            true => Err(refused(self.spells(secrets))),
            false => Ok(()),
        }
    }

    /// Whether `action` types on a line with one of the `secrets` on it, before or by that, or
    /// presses a key there that may run it.
    fn runs(&self, secrets: &Secrets, action: &Action) -> bool {
        let mut line = self.clone();
        let mut added = false;
        for key in strokes(action) {
            if character(&key).is_some() {
                added = true;
            } else {
                let does = does(key);
                let may_run = matches!(does, Does::Enter | Does::PutBack | Does::Unknown);
                if (may_run || added) && line.spells(secrets) || line.cut && does == Does::PutBack {
                    return true;
                }
            }
            line.press(key);
        }
        added && line.spells(secrets)
    }
}

/// Why it is refused; `there` says that it is on the line already.
fn refused(there: bool) -> Stopped {
    let mut why = "refused: a text that was typed at a password prompt or into a password field \
                   doesn't belong on the command line, where the shell would show it, keep it and \
                   run it, and no password prompt surely waits there. If its prompt has ended, start \
                   the program that asked again, and type it at the new prompt"
        .to_owned();
    if there {
        why += ". It is on the line now: clear that first with the key ctrl+u or ctrl+c";
    }
    Stopped::changed(PASSWORD, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Action {
        Action::Type { text: text.into() }
    }

    fn keys(combos: &[&str]) -> Action {
        Action::Key {
            combos: combos.iter().map(|c| (*c).into()).collect(),
        }
    }

    /// The line after `actions`.
    fn line(actions: &[Action]) -> Line {
        let mut line = Line::default();
        for action in actions {
            line.follow(action);
        }
        line
    }

    /// A request that answered a password prompt with each of `texts`.
    fn asked(texts: &[&str]) -> Secrets {
        let mut secrets = Secrets::default();
        for typed in texts {
            secrets.judged(&text(typed), true);
            secrets.done(&text(typed), true);
            secrets.done(&keys(&["enter"]), true);
        }
        secrets
    }

    fn refuses(line: &Line, action: &Action) -> bool {
        let refused = line.check(&asked(&["hunter2"]), action);
        if let Err(stopped) = &refused {
            assert!(stopped.changed && stopped.logged == Some(PASSWORD));
            assert!(!stopped.why.contains("hunter2"));
        }
        refused.is_err()
    }

    #[test]
    fn a_password_never_goes_on_a_command_line() {
        let empty = Line::default();
        for typed in ["hunter2", "hunter2\n", "echo hunter2", "mysql -phunter2 x"] {
            assert!(refuses(&empty, &text(typed)), "{typed}");
        }
        assert!(refuses(
            &empty,
            &keys(&["h", "u", "n", "t", "e", "r", "2", "enter"])
        ));
        // Typed and taken away again, it has been there.
        assert!(refuses(
            &empty,
            &keys(&["h", "u", "n", "t", "e", "r", "2", "ctrl+u"])
        ));
        for typed in ["ls -la\n", "hunting", "sudo -k ls"] {
            assert!(!refuses(&empty, &text(typed)), "{typed}");
        }
        // With no password in the request, anything goes.
        let none = Secrets::default();
        assert!(empty.check(&none, &text("hunter2\n")).is_ok());
    }

    #[test]
    fn what_a_shell_read_unseen_counts_and_a_user_name_does_not() {
        let once = |hidden: bool| {
            let mut secrets = Secrets::default();
            // Neither is surely a password; `read -s` surely hid it.
            secrets.judged(&text("hunter2"), hidden);
            Line::default().check(&secrets.certain(), &text("echo hunter2"))
        };
        assert!(once(true).is_err());
        assert!(once(false).is_ok());
    }

    #[test]
    fn nor_does_it_in_parts() {
        let begun = line(&[text("hun")]);
        assert!(!refuses(&Line::default(), &text("hun")));
        assert!(refuses(&begun, &text("ter2")));
        assert!(refuses(&begun, &keys(&["t", "e", "r", "2"])));
        assert!(!refuses(&begun, &keys(&["enter"])));
        // The end first, and with a letter too many in between.
        assert!(refuses(
            &line(&[text("ter2"), keys(&["home"])]),
            &text("hun")
        ));
        assert!(refuses(
            &line(&[text("hunx"), keys(&["backspace"])]),
            &text("ter2")
        ));
        assert!(refuses(
            &line(&[text("hunter"), keys(&["left", "left", "right"])]),
            &keys(&["end", "2"])
        ));
        // Another line, or one that was cleared.
        for key in ["enter", "ctrl+c", "ctrl+u", "ctrl+w"] {
            assert!(!refuses(&line(&[text("hun"), keys(&[key])]), &text("ter2")));
        }
    }

    /// Whether one of `actions`, each sent to what is beside it, is refused, and none before the last.
    fn only_the_last_is_refused(actions: &[(&Reader, Action)]) -> bool {
        let mut line = Line::default();
        for (at, (reader, action)) in actions.iter().enumerate() {
            let before = refuses(&line, action);
            line.starts(Some(reader));
            // The same once it is known that the program has gone.
            assert_eq!(refuses(&line, action), before, "{at}");
            if before {
                return at + 1 == actions.len();
            }
            line.follow(action);
        }
        false
    }

    #[test]
    fn nor_over_the_end_of_a_program() {
        let (sleep, shell) = (front(42, false), front(40, true));
        let last = |actions: &[(&Reader, Action)]| only_the_last_is_refused(actions);
        let ahead = (&sleep, text("hun"));
        // Two halves, three pieces, and one key after the other.
        assert!(last(&[ahead.clone(), (&shell, text("ter2"))]));
        assert!(last(&[
            ahead.clone(),
            (&shell, text("ter")),
            (&shell, text("2"))
        ]));
        let pressed = ["t", "e", "r", "2"].map(|key| (&shell, keys(&[key])));
        assert!(last(&[&[ahead.clone()][..], &pressed].concat()));
        // The end first.
        assert!(last(&[
            (&sleep, text("ter2")),
            (&shell, keys(&["home"])),
            (&shell, text("hun")),
        ]));
        // A key in between, whether its doing is known or not.
        for key in ["end", "ctrl+l", "left", "up", "tab"] {
            let mut actions = vec![ahead.clone(), (&shell, keys(&[key]))];
            actions.push((&shell, text("ter")));
            actions.push((&shell, text("2")));
            // At the beginning of the line `left` would part them.
            assert_eq!(last(&actions), key != "left", "{key}");
        }
        let taken = (&shell, keys(&["backspace"]));
        assert!(last(&[
            (&sleep, text("hunx")),
            taken,
            (&shell, text("ter")),
            (&shell, text("2")),
        ]));
        // Over the end of two programs.
        let cat = front(43, false);
        assert!(last(&[
            ahead.clone(),
            (&cat, text("ter")),
            (&shell, text("2"))
        ]));
        // The program did read what it got: what the shell has makes one by itself.
        let quits = (&sleep, keys(&["q"]));
        assert!(last(&[
            quits.clone(),
            (&shell, text("ter2")),
            (&shell, keys(&["home"])),
            (&shell, text("hun")),
        ]));
        // So it does at another shell, as in another tab.
        assert!(last(&[
            (&front(44, true), text("abc")),
            (&shell, text("ter2")),
            (&shell, keys(&["home"])),
            (&shell, text("hun")),
        ]));
        // Entered or cleared, it isn't there any more; and other text is no password.
        for key in ["enter", "ctrl+c", "ctrl+u"] {
            let clears = (&shell, keys(&[key]));
            assert!(!last(&[ahead.clone(), clears, (&shell, text("ter2"))]));
        }
        assert!(!last(&[ahead, (&shell, text("ting"))]));
    }

    #[test]
    fn a_line_with_it_set_aside_is_only_cleared() {
        let (sleep, shell) = (front(42, false), front(40, true));
        // It was no password yet when it was typed.
        let there = sent(&[(&sleep, text("hunter")), (&shell, text("2"))]);
        assert!(refuses(&there, &keys(&["enter"])) && refuses(&there, &text(" ls")));
        let why = there.check(&asked(&["hunter2"]), &keys(&["enter"]));
        assert!(why.unwrap_err().why.contains("ctrl+u or ctrl+c"));
        assert!(!refuses(&there, &keys(&["ctrl+u", "enter"])));
        // The card hides it, also where only what the keys did makes it one.
        let edited = sent(&[
            (&sleep, text("hunx")),
            (&shell, keys(&["backspace"])),
            (&shell, text("ter2")),
        ]);
        assert!(there.has(&asked(&["hunter2"])) && edited.has(&asked(&["hunter2"])));
    }

    #[test]
    fn a_line_with_it_is_only_cleared() {
        // Typed there before it was one: the request answered the prompt later.
        let there = line(&[text("echo hunter2")]);
        for keys in [
            keys(&["enter"]),
            keys(&["ctrl+m"]),
            keys(&["ctrl+o"]),
            keys(&["tab"]),
            keys(&["home", "enter"]),
            text(" ls"),
            text("\n"),
            text("\r"),
        ] {
            assert!(refuses(&there, &keys), "{keys:?}");
        }
        let why = there.check(&asked(&["hunter2"]), &keys(&["enter"]));
        assert!(why.unwrap_err().why.contains("ctrl+u or ctrl+c"));
        for clears in [
            &["ctrl+u"][..],
            &["ctrl+c"],
            &["backspace"],
            &["ctrl+u", "enter"],
        ] {
            assert!(!refuses(&there, &keys(clears)), "{clears:?}");
        }
    }

    #[test]
    fn what_ctrl_u_cut_off_isnt_put_back() {
        let mut cleared = Line::default();
        assert!(!refuses(&cleared, &keys(&["ctrl+y"])));
        cleared.cut_off();
        for key in ["ctrl+y", "alt+y", "ctrl+/"] {
            assert!(refuses(&cleared, &keys(&[key])), "{key}");
        }
        // Also on a later line.
        cleared.press("enter".parse().unwrap());
        assert!(refuses(&cleared, &keys(&["ctrl+y"])));
        assert!(!refuses(&cleared, &keys(&["ctrl+z"])));
        assert!(!refuses(&cleared, &text("ls\n")));
    }

    #[test]
    fn a_short_one_is_no_false_alarm() {
        let refuses = |password: &str, typed: &str| {
            let line = Line::default();
            line.check(&asked(&[password]), &text(typed)).is_err()
        };
        // One or two characters are in every other word.
        assert!(!refuses("a", "cat a") && !refuses("12", "echo 12"));
        // Three count as a word of their own, more anywhere.
        assert!(refuses("123", "echo 123") && !refuses("123", "echo 1234"));
        assert!(refuses("1234", "echo 12345"));
    }

    #[test]
    fn what_skyarch_typed_is_told_while_it_is_known() {
        let told = |actions: &[Action]| line(actions).told();
        assert_eq!(told(&[text("ls\nmake -j4")]).as_deref(), Some("make -j4"));
        assert_eq!(
            told(&[text("mke"), keys(&["home", "right", "a", "end", "x"])]).as_deref(),
            Some("makex")
        );
        assert_eq!(
            told(&[text("a bc"), keys(&["ctrl+left", "ctrl+k", "ctrl+w", "x"])]).as_deref(),
            Some("x")
        );
        assert_eq!(told(&[]), None);
        assert_eq!(told(&[text("ls"), keys(&["enter"])]), None);
        // History, or a completion.
        assert_eq!(told(&[text("ma"), keys(&["tab"])]), None);
        assert_eq!(told(&[keys(&["up"]), text(" -v")]), None);
        assert_eq!(
            told(&[keys(&["up", "ctrl+c"]), text("ls")]).as_deref(),
            Some("ls")
        );
        let mut cut_short = line(&[text("ls")]);
        assert!(cut_short.may_hold());
        cut_short.unsure();
        assert_eq!(cut_short.told(), None);
        assert!(cut_short.may_hold());
        assert!(!line(&[]).may_hold() && !line(&[text("ls\n")]).may_hold());
    }

    #[test]
    fn the_keys_are_told_where_what_they_did_isnt_known() {
        let typed = |actions: &[Action]| line(actions).typed();
        let keys_of = |typed: &str| Some(Typed::Keys(typed.into()));
        assert_eq!(typed(&[text("ls -l")]), Some(Typed::Line("ls -l".into())));
        assert_eq!(typed(&[]), None);
        // A tab, in a text or as a key, that completes a name or not.
        assert_eq!(typed(&[text("rm -r\tbuild")]), keys_of("rm -r\tbuild"));
        assert_eq!(
            typed(&[text("rm bu"), keys(&["Tab"]), text(" src")]),
            keys_of("rm bu\t src")
        );
        // Several one after the other, and keys that type.
        assert_eq!(
            typed(&[text("a\tb"), text(" c"), keys(&["space", "shift+d"])]),
            keys_of("a\tb c D")
        );
        // After a line break only what comes after it is still there; `\r` is one as well.
        for end in ["\n", "\r", "\r\n"] {
            let two = text(&format!("one\t1{end}two\t2"));
            assert_eq!(typed(&[two]), keys_of("two\t2"));
            assert_eq!(typed(&[text(&format!("one\t1{end}"))]), None);
        }
        assert_eq!(typed(&[text("a\tb"), keys(&["ctrl+c"])]), None);
        // A control character does what its key does, or not.
        assert_eq!(typed(&[text("a\u{15}b")]), keys_of("a\u{15}b"));
        // What was surely taken away before isn't told.
        assert_eq!(
            typed(&[text("make"), keys(&["ctrl+u"]), text("l\t")]),
            keys_of("l\t")
        );
        assert_eq!(typed(&[keys(&["up"])]), keys_of("⟨up⟩"));
    }

    #[test]
    fn what_was_typed_shows_or_not() {
        let shows = |actions: &[Action], before: &str| {
            line(actions).shows_on(before, Some(before)) && line(actions).shows_on(before, None)
        };
        let tab = text("cd Doc\t && ls");
        assert!(shows(&[text("cd "), text("Doc")], "$ cd Doc"));
        // Only the last of two texts is there.
        assert!(!shows(&[text("rm -r "), text("build")], "$ build"));
        assert!(shows(std::slice::from_ref(&tab), "$ cd Documents/ && ls"));
        assert!(shows(&[text("cd Doc\t")], "$ cd Documents/"));
        assert!(shows(&[text("cat a\tb")], "$ cat ab"));
        // The prompt alone, or with a directory of the same name.
        for prompt in ["", "$", "~/make $", "~/make ❯", "[me@pc make]$"] {
            for typed in ["make\t", "make\tall", "make"] {
                assert!(!shows(&[text(typed)], prompt), "{prompt} {typed}");
            }
            assert!(!shows(&[text("make"), keys(&["home"])], prompt));
            assert!(!shows(&[keys(&["up"])], prompt), "{prompt}");
        }
        // Escape and a dot put in the last word of the command before.
        let word = line(&[text("rm "), keys(&["escape"]), text(".")]);
        assert_eq!(word.typed(), Some(Typed::Keys("rm ⟨escape⟩.".into())));
        assert!(!word.shows_on("$ rm build", Some("$ rm build")));
        // One from the history is what shows, with what was typed on it.
        assert!(shows(&[keys(&["up"])], "$ make"));
        assert!(shows(&[keys(&["up"]), text(" -v")], "$ make -v"));
        assert!(!shows(&[keys(&["up"]), text(" -v")], "$"));
        assert!(shows(&[], "$"));
        // Nothing of what came before that key does.
        let up = line(&[text("rm x; "), keys(&["up"])]);
        assert!(up.shows_on("$ make", Some("$ make")));
        assert!(!up.all_shows_on("$ make", Some("$ make")));
        assert!(up.all_shows_on("$ rm x; make", Some("$ rm x; make")));
        assert!(line(&[keys(&["up"])]).all_shows_on("$ make", Some("$ make")));
        // Another prompt at the right.
        let ls = line(&[text("ls -la")]);
        assert!(ls.all_shows_on("❯ ls -la      87%", Some("❯ ls -la")));
        assert!(!ls.all_shows_on("❯      87%", Some("❯ ")));
        let tab = line(&[text("ls ma\t")]);
        assert!(tab.all_shows_on("❯ ls make      87%", Some("❯ ls make")));
        // With the cursor back at the beginning.
        let home = line(&[text("make all"), keys(&["home"])]);
        assert!(home.shows_on("$ make all", Some("$ ")));
        assert!(!home.shows_on("$", Some("$ ")));
        // Seen once, it is the person's to change, until skyarch types on.
        let mut seen = line(&[text("make")]);
        seen.seen();
        assert!(seen.shows_on("$ make -j4", Some("$ make -j4")));
        seen.follow(&text(" all"));
        assert!(!seen.shows_on("$", Some("$ ")));
    }

    fn front(program: u64, shell: bool) -> Reader {
        Reader {
            programs: vec![program],
            shell,
        }
    }

    /// The line after each action went to the program beside it, and the shell is in front at the end.
    fn sent(actions: &[(&Reader, Action)]) -> Line {
        let mut line = Line::default();
        for (reader, action) in actions {
            line.starts(Some(reader));
            line.follow(action);
        }
        line.starts(Some(&front(40, true)));
        line
    }

    fn shows(line: &Line, before: &str) -> bool {
        line.all_shows_on(before.trim_end(), Some(before))
    }

    #[test]
    fn what_a_program_got_is_told_only_where_nothing_shows() {
        let (less, shell) = (front(42, false), front(40, true));
        let q = (&less, keys(&["q"]));
        let line = sent(&[
            (&less, text("/make")),
            (&less, keys(&["escape"])),
            q.clone(),
            (&shell, keys(&["l"])),
            (&shell, keys(&["s"])),
        ]);
        // What was typed since shows, so all that is there does.
        assert!(shows(&line, "$ ls") && shows(&line, "$ qls"));
        assert!(line.shows_on("$ ls", Some("$ ls")));
        // Without echo it may be there: everything is told.
        assert!(!shows(&line, "$ ") && !shows(&line, ""));
        let all = Some(Typed::Keys("/make⟨escape⟩qls".into()));
        assert_eq!(line.typed(), all);
        assert_eq!(line.told(), None);
        // So it is where nothing shows of it for sure: one character may be the prompt's.
        for since in [None, Some(keys(&["up"])), Some(text("s"))] {
            let mut actions = vec![q.clone()];
            actions.extend(since.map(|since| (&shell, since)));
            let line = sent(&actions);
            for before in ["$ ", "files", "$ make"] {
                assert!(!shows(&line, before), "{before}");
            }
            let Some(Typed::Keys(told)) = line.typed() else {
                panic!("it is told");
            };
            assert!(told.starts_with('q'));
        }
        // It isn't waited for.
        assert!(sent(std::slice::from_ref(&q)).shows_on("$", Some("$ ")));
        // Enter runs what is there, whoever got it.
        let entered = sent(&[q.clone(), (&shell, text("ls\n"))]);
        assert!(!entered.may_hold());
        // The program is there still: the keys are its own.
        let mut there = Line::default();
        there.starts(Some(&less));
        there.follow(&text("jj"));
        there.starts(Some(&less));
        assert_eq!(there.typed(), Some(Typed::Line("jj".into())));
        // One after the other.
        let vim = front(43, false);
        let both = sent(&[q, (&vim, text("ZZ"))]);
        assert_eq!(both.typed(), Some(Typed::Keys("qZZ".into())));
    }

    #[test]
    fn what_was_typed_ahead_stays() {
        let (sleep, shell) = (front(42, false), front(40, true));
        let ahead = (&sleep, text("rm x; "));
        let alone = sent(std::slice::from_ref(&ahead));
        assert!(shows(&alone, "$ rm x; ") && !shows(&alone, "$ ") && !shows(&alone, "$ rm"));
        assert_eq!(alone.typed(), Some(Typed::Keys("rm x; ".into())));
        // Without echo what is typed since doesn't show either.
        let more = sent(&[ahead, (&shell, text("ls -la"))]);
        assert!(shows(&more, "$ rm x; ls -la") && !shows(&more, "$ "));
        assert_eq!(more.typed(), Some(Typed::Keys("rm x; ls -la".into())));
        // What went to the shell stays the line's, and so does all where nothing can be told.
        let line = sent(&[(&shell, text("rm x"))]);
        assert_eq!(line.typed(), Some(Typed::Line("rm x".into())));
        let mut untold = Line::default();
        untold.starts(Some(&sleep));
        untold.follow(&text("rm x"));
        untold.starts(None);
        assert_eq!(untold.typed(), Some(Typed::Line("rm x".into())));
        assert!(!shows(&untold, "$ "));
    }

    #[test]
    fn what_an_earlier_request_left_is_noted_as_long_as_it_may_be_there() {
        let (ssh, shell) = (front(42, false), front(40, true));
        let mut line = Line::default();
        line.starts(Some(&ssh));
        line.follow(&text("rm -rf build"));
        line.forget();
        // The next request, with the program still there, and once it has gone.
        for now in [&ssh, &shell] {
            line.starts(Some(now));
            assert!(line.may_hold() && line.earlier() && line.typed().is_none());
            for before in ["$ ", "", "files"] {
                assert!(!shows(&line, before), "{before}");
            }
        }
        // What it types itself doesn't hide that, unless it shows.
        line.follow(&text(" -v"));
        assert!(line.earlier() && !shows(&line, "$ "));
        assert_eq!(line.typed(), Some(Typed::Line(" -v".into())));
        assert!(shows(&line, "$ rm -rf build -v"));
        line.follow(&keys(&["enter"]));
        assert!(!line.may_hold());
    }

    #[test]
    fn a_password_typed_with_a_tab_is_known() {
        let has = |actions: &[Action]| line(actions).has(&asked(&["hunter2"]));
        assert!(has(&[text("hunter2")]) && has(&[text("hun\tter2")]));
        assert!(has(&[
            text("x\t"),
            keys(&["h", "u", "n", "t", "e", "r", "2"])
        ]));
        assert!(!has(&[text("hunt\t")]) && !has(&[]));
    }

    #[test]
    fn an_earlier_request_leaves_no_text() {
        let mut line = line(&[text("make\tall")]);
        line.forget();
        assert_eq!((line.typed(), line.told()), (None, None));
        assert!(line.may_hold() && line.earlier());
        line.follow(&text("x"));
        assert_eq!(line.typed(), Some(Typed::Line("x".into())));
        assert_eq!(line.told(), None);
        line.follow(&keys(&["enter"]));
        line.forget();
        assert!(!line.may_hold() && line.typed().is_none());
    }
}
