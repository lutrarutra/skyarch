//! Text put into a field through the accessibility tree, for characters that aren't on the keyboard
//! layout.
//!
//! What applications answer says little: GTK 3 and Qt say yes whatever came of it, and Firefox does
//! it later. So the field is read again, and what arrived is what is reported. What the field held
//! goes only once the new text is there, or is put back: a field that refuses the text, or
//! takes a part of it, is left as it was. What the person types there meanwhile isn't touched. Of a
//! password field only the length is read, and of one that hides its text whatever it says it is,
//! only the marks.

use std::time::{Duration, Instant};

use skyarch_a11y::{A11y, Counts, Info, Node, PASSWORD};

use crate::controls;

/// How long an insertion may take, with undoing it where that is needed: the person's stop waits
/// for it, so that no field is left half done.
const LIMIT: Duration = Duration::from_secs(4);
const LOOK_AGAIN: Duration = Duration::from_millis(20);
/// How long a step is still waited for once it is to stop: half a text isn't left in the field.
const STOPPED_WITHIN: Duration = Duration::from_millis(100);
/// How long Firefox's fields have to stay the same to be read: it tells of changes a little later.
const STEADY: Duration = Duration::from_millis(60);
/// How deep the paragraph with the caret is looked for in a page's editor.
const MOST_DEEP: usize = 20;
/// Where a text holds another object, such as a paragraph with a text of its own.
const OBJECT: char = '\u{fffc}';

/// A text field, with places in it as its toolkit counts them.
trait Field {
    /// Not asked of a password field.
    fn text(&self) -> Option<String>;
    /// The text with that of the paragraphs in it, without line ends.
    fn all_text(&self) -> Option<String>;
    fn length(&self) -> Option<usize>;
    /// `None` when it doesn't say.
    fn caret(&self) -> Option<usize>;
    fn selection(&self) -> Option<(usize, usize)>;
    fn insert(&self, at: usize, text: &str);
    fn delete(&self, from: usize, to: usize);
    /// Puts `text` in place of all it holds, in one step.
    fn set_text(&self, text: &str);
    fn place_caret(&self, at: usize);
    fn select(&self, from: usize, to: usize);
}

/// What there is to know of a field beforehand.
#[derive(Debug, Clone, Copy)]
struct Traits {
    counts: Counts,
    /// A password's: its text isn't read.
    secret: bool,
    /// It holds one line, and so nothing but its characters that would be lost with them.
    one_line: bool,
    /// See [`LIMIT`].
    limit: Duration,
}

/// What became of the text a field held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    /// It held none.
    Nothing,
    /// The new text took its place.
    All,
    /// The new text took the place of what was selected of it.
    Selected,
    /// The new text was added.
    Added,
}

/// The text is in the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inserted {
    /// As read from the field.
    pub chars: usize,
    pub over: Over,
    /// The field made something else of it, such as capitals.
    pub rewritten: bool,
    /// The field holds more after it than it was given, as an address bar that completes it.
    pub completed: bool,
    /// The field didn't say where its caret is, so the text went to its end.
    pub at_end: bool,
    /// The caret is after it, or the field doesn't say where it is.
    pub caret_after: bool,
}

/// The text isn't in the field, or not all of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failed {
    /// The person stopped it. Nothing was done.
    Stopped,
    /// The field, or what its toolkit is, can't be read. Nothing was done.
    Unread,
    /// The field shows none of it. It may still arrive.
    Unseen,
    /// Only `there` characters of it arrived. `undone`: the field is as it was again.
    Short { there: usize, undone: bool },
    /// It arrived, but what it was to replace couldn't be taken out. `undone`: neither is it there.
    Kept { undone: bool },
    /// What is selected spans paragraphs of an editor. Nothing was done.
    Paragraphs,
    /// The field holds something else than it should: how much, unless it is a password.
    Unclear { holds: Option<usize> },
}

/// Puts `text` into the field `info`, at the caret, or in place of what is selected or of all it
/// holds (`replaces`). Not begun, or not gone on with between its steps, once `stop` says so.
pub fn insert(
    bus: &A11y,
    info: &Info,
    text: &str,
    replaces: bool,
    stop: &dyn Fn() -> bool,
) -> Result<Inserted, Failed> {
    let node = &info.node;
    let secret = info.role == PASSWORD;
    let counts = counted(|| bus.toolkit(node)).ok_or(Failed::Unread)?;
    let own = if counts == Counts::Gecko && !secret && !replaces {
        with_caret(bus, node)
    } else {
        node.clone()
    };
    let field = InTree {
        bus,
        field: node,
        own,
        counts,
    };
    let traits = Traits {
        counts,
        secret,
        one_line: controls::one_line(info),
        limit: LIMIT,
    };
    put(&field, traits, text, replaces, stop)
}

/// What stands before the place where [`insert`] would put text into the field `info`; none at its
/// beginning, in a password's, or where it isn't told.
pub fn before_caret(bus: &A11y, info: &Info) -> Option<char> {
    if info.role == PASSWORD {
        return None;
    }
    let counts = counted(|| bus.toolkit(&info.node))?;
    let node = with_caret(bus, &info.node);
    let text = bus.text(&node).ok()?;
    let selected = bus.selection(&node).ok().flatten().map(|(from, _)| from);
    let at = selected.or_else(|| bus.caret_offset(&node).ok())?;
    let (before, _) = counts.split(&text, usize::try_from(at).ok()?)?;
    before.chars().rev().find(|c| *c != '\u{feff}')
}

/// Whether the field `info` hides what is in it now, whatever its role is.
pub fn is_masked(bus: &A11y, info: &Info) -> bool {
    bus.text(&info.node)
        .is_ok_and(|text| controls::is_masked(&text))
}

/// How a field counts, by its toolkit, which is asked once more where it doesn't answer. Not
/// guessed: Qt pads a text whose length is given in bytes.
fn counted(mut ask: impl FnMut() -> Option<String>) -> Option<Counts> {
    let name = ask().or_else(ask)?;
    Some(Counts::of(Some(&name)))
}

/// The paragraph of the editor `field` that has the caret: in the text around it, a paragraph is
/// one place.
fn with_caret(bus: &A11y, field: &Node) -> Node {
    let mut node = field.clone();
    if bus.selection(field).ok().flatten().is_some() {
        return node;
    }
    for _ in 0..MOST_DEEP {
        if !bus.text(&node).is_ok_and(|t| t.contains(OBJECT)) {
            break;
        }
        let parts = bus.children(&node).unwrap_or_default();
        let has_caret = |part: &Node| bus.caret_offset(part).is_ok_and(|at| at >= 0);
        match parts.into_iter().find(has_caret) {
            Some(part) => node = part,
            None => break,
        }
    }
    node
}

struct InTree<'a> {
    bus: &'a A11y,
    field: &'a Node,
    /// The field, or the paragraph in it that has the caret.
    own: Node,
    counts: Counts,
}

impl Field for InTree<'_> {
    fn text(&self) -> Option<String> {
        self.bus.text(&self.own).ok()
    }

    fn all_text(&self) -> Option<String> {
        controls::text_with_parts(self.bus, self.field)
    }

    fn length(&self) -> Option<usize> {
        usize::try_from(self.bus.text_length(&self.own).ok()?).ok()
    }

    fn caret(&self) -> Option<usize> {
        usize::try_from(self.bus.caret_offset(&self.own).ok()?).ok()
    }

    fn selection(&self) -> Option<(usize, usize)> {
        let (from, to) = self.bus.selection(&self.own).ok()??;
        Some((usize::try_from(from).ok()?, usize::try_from(to).ok()?))
    }

    // What the field answers to these isn't to be relied on: it is looked at instead.

    fn insert(&self, at: usize, text: &str) {
        let _ = self
            .bus
            .insert_text(&self.own, place(at), text, self.counts);
    }

    fn delete(&self, from: usize, to: usize) {
        let _ = self.bus.delete_text(&self.own, place(from), place(to));
    }

    fn set_text(&self, text: &str) {
        let _ = self.bus.set_text(&self.own, text);
    }

    fn place_caret(&self, at: usize) {
        let _ = self.bus.set_caret_offset(&self.own, place(at));
    }

    fn select(&self, from: usize, to: usize) {
        let _ = self.bus.select(&self.own, place(from), place(to));
    }
}

fn place(at: usize) -> i32 {
    i32::try_from(at).unwrap_or(i32::MAX)
}

/// A field as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    /// `None` for a password, or where it can't be read.
    text: Option<String>,
    length: usize,
    caret: Option<usize>,
    selection: Option<(usize, usize)>,
}

/// How much of a text came to a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Came {
    All,
    /// All of it, and more after it: an address bar completes what it is given.
    Completed,
    /// As many characters or more, but others.
    Rewritten(usize),
    /// All of it, in the paragraphs of an editor.
    Elsewhere,
    Some(usize),
    Nothing,
    Unclear,
}

/// A text without what fields add or leave out: line ends (an editor makes paragraphs of them),
/// the marks for objects, Firefox's U+FEFF, and which kind of space it is.
fn plain(text: &str) -> Vec<char> {
    text.chars()
        .filter(|c| !matches!(*c, '\n' | '\r' | OBJECT | '\u{feff}'))
        .map(|c| if c == '\u{a0}' { ' ' } else { c })
        .collect()
}

/// Whether a field's `text` hides what is in it, as a password's: marks alone, or with one character
/// that was typed just now. A field may do that whatever its role is.
fn hides(text: &str) -> bool {
    let text = plain(text);
    let marks = text
        .iter()
        .filter(|c| controls::MASKS.contains(**c))
        .count();
    marks > 0 && (marks == text.len() || marks > 1 && marks + 1 == text.len())
}

/// Whether `part`, which isn't empty, stands somewhere in `text`.
fn has(text: &[char], part: &[char]) -> bool {
    !part.is_empty() && text.windows(part.len()).any(|there| there == part)
}

/// What of `want` came between `head` and `tail`, in a field that held `was` and holds `now`.
fn came(was: &[char], (head, tail): (&[char], &[char]), want: &[char], now: &[char]) -> Came {
    match between(head, tail, now) {
        Some(middle) if middle == want => Came::All,
        _ if now == was => Came::Nothing,
        // It took the text for something else, such as a label it made of it.
        _ if now.is_empty() => Came::Unclear,
        Some(middle) if middle.starts_with(want) => Came::Completed,
        Some(middle) if is_part(middle, want) => Came::Some(middle.len()),
        Some(middle) if is_rewritten(middle, want) => Came::Rewritten(middle.len()),
        _ => Came::Unclear,
    }
}

fn between<'a>(head: &[char], tail: &[char], now: &'a [char]) -> Option<&'a [char]> {
    let around = head.len() + tail.len();
    (now.len() >= around && now.starts_with(head) && now.ends_with(tail))
        .then(|| &now[head.len()..now.len() - tail.len()])
}

/// Whether `text` is `of` with characters left out: what a field took of it, and nothing else.
fn is_part(text: &[char], of: &[char]) -> bool {
    let mut of = of.iter();
    text.len() < of.len() && text.iter().all(|c| of.any(|o| o == c))
}

/// Whether `text` is all of `of` in other letters or with more between them: capitals, or a number in
/// groups. Where a letter is missing it isn't.
fn is_rewritten(text: &[char], of: &[char]) -> bool {
    let mut text = text.iter().flat_map(|c| c.to_lowercase());
    let mut of = of.iter().flat_map(|c| c.to_lowercase());
    of.all(|o| text.any(|c| c == o))
}

/// Whether `now` is `was` with `want` added somewhere in it.
fn has_added(was: &[char], want: &[char], now: &[char]) -> bool {
    now.len() == was.len() + want.len()
        && (0..=was.len())
            .take_while(|&i| i == 0 || now[i - 1] == was[i - 1])
            .any(|i| now[i..].starts_with(want) && now[i + want.len()..] == was[i..])
}

fn put(
    field: &impl Field,
    traits: Traits,
    text: &str,
    replaces: bool,
    stop: &dyn Fn() -> bool,
) -> Result<Inserted, Failed> {
    let mut work = Work {
        field,
        traits,
        text,
        want: plain(text),
        until: Instant::now() + traits.limit,
        stop,
    };
    let mut was = work.steady().ok_or(Failed::Unread)?;
    if was.text.as_deref().is_some_and(hides) {
        work.traits.secret = true;
        was.text = None;
    }
    if stop() {
        return Err(Failed::Stopped);
    }
    match &was.text {
        Some(held) if replaces && was.length > 0 => work.in_place_of_all(&was, held),
        _ => work.at_a_place(&was, replaces),
    }
}

struct Work<'a, F> {
    field: &'a F,
    traits: Traits,
    text: &'a str,
    /// `text`, as [`plain`].
    want: Vec<char>,
    /// When it has to be over.
    until: Instant,
    stop: &'a dyn Fn() -> bool,
}

impl<F: Field> Work<'_, F> {
    fn read(&self) -> Option<Held> {
        Some(Held {
            text: self.text(),
            length: self.field.length()?,
            caret: self.field.caret(),
            selection: self.field.selection(),
        })
    }

    fn text(&self) -> Option<String> {
        if self.traits.secret {
            return None;
        }
        self.field.text()
    }

    /// The field as it is once it stays so: keys may have been pressed just before.
    fn steady(&self) -> Option<Held> {
        let mut held = self.read()?;
        if self.traits.counts != Counts::Gecko {
            return Some(held);
        }
        let deadline = Instant::now() + self.traits.limit / 8;
        while Instant::now() < deadline {
            std::thread::sleep(STEADY.min(self.traits.limit / 16));
            let now = self.read()?;
            if now == held {
                break;
            }
            held = now;
        }
        Some(held)
    }

    /// Until when a step that may have to be undone is waited for: undoing takes a while too.
    fn forward(&self) -> Instant {
        self.until - self.traits.limit / 4
    }

    /// Looks until `look` finds what it wants, for half the time there is, and not after `until`.
    /// Always once.
    fn wait(&self, until: Instant, mut look: impl FnMut() -> bool) -> bool {
        let began = Instant::now();
        let deadline = until.min(began + self.traits.limit / 2);
        loop {
            if look() {
                return true;
            }
            let stopped = began.elapsed() >= STOPPED_WITHIN && (self.stop)();
            if Instant::now() >= deadline || stopped {
                return false;
            }
            std::thread::sleep(LOOK_AGAIN);
        }
    }

    /// Looks until `look` says that all is there, or what it says last.
    fn came(&self, mut look: impl FnMut() -> Came) -> Came {
        let mut last = Came::Nothing;
        self.wait(self.forward(), || {
            last = look();
            matches!(last, Came::All | Came::Completed | Came::Elsewhere)
        });
        last
    }

    /// What came to a field that held `was`, by its length alone.
    fn came_by_length(&self, was: usize) -> Came {
        let new = self.traits.counts.length(self.text);
        match self.field.length() {
            Some(now) if now == was + new => Came::All,
            Some(now) if now == was => Came::Nothing,
            Some(now) if now > was && now < was + new => Came::Some(now - was),
            _ => Came::Unclear,
        }
    }

    /// Replaces all of the field at once, so that a limit on its length counts only the new text,
    /// and a page never sees it empty. What it held is known, and can be put back.
    fn in_place_of_all(&self, was: &Held, held: &str) -> Result<Inserted, Failed> {
        let old = plain(held);
        self.field.set_text(self.text);
        // Qt's file dialog, not the active window, then writes the names of the files selected in its list
        // there: the one named now beside the one before. The second time that selection stays.
        if self.traits.counts == Counts::Qt
            && self.traits.one_line
            && let Some(now) = self.text().filter(|now| !hides(now))
            && has(&plain(&now), &old)
            && !has(&self.want, &old)
        {
            self.field.set_text(self.text);
        }
        let came = self.came(|| match self.text() {
            // It began to hide it, so it can't be put back either.
            Some(now) if hides(&now) => match self.came_by_length(0) {
                Came::All => Came::All,
                _ => Came::Unclear,
            },
            Some(now) => came(&old, (&[], &[]), &self.want, &plain(&now)),
            None => Came::Unclear,
        });
        let chars = match came {
            Came::All | Came::Completed => self.text.chars().count(),
            Came::Rewritten(chars) => chars,
            Came::Nothing => {
                self.mark_again(was);
                return Err(Failed::Unseen);
            }
            Came::Some(there) => {
                let undone = self.put_back(was, |now| is_part(now, &self.want));
                return Err(Failed::Short { there, undone });
            }
            Came::Elsewhere | Came::Unclear => return Err(self.unclear()),
        };
        let caret_after = match came {
            Came::Completed => true,
            Came::All => self.caret_to(self.traits.counts.length(self.text), false),
            _ => self
                .field
                .length()
                .is_some_and(|end| self.caret_to(end, false)),
        };
        Ok(Inserted {
            chars,
            over: Over::All,
            rewritten: matches!(came, Came::Rewritten(_)),
            completed: came == Came::Completed,
            at_end: false,
            caret_after,
        })
    }

    /// Inserts at the caret, or after what is to go, which is deleted once the text is there.
    fn at_a_place(&self, was: &Held, replaces: bool) -> Result<Inserted, Failed> {
        let counts = self.traits.counts;
        let old = if replaces {
            Some((0, was.length))
        } else {
            was.selection
        };
        let old = old.filter(|(from, to)| from < to && *to <= was.length);
        // Deleting whole paragraphs joins those around them, and more.
        if let (Some((from, to)), Some(held), Counts::Gecko) = (old, &was.text, counts)
            && held.chars().take(to).skip(from).any(|c| c == OBJECT)
        {
            return Err(Failed::Paragraphs);
        }
        let caret = was.caret.filter(|at| *at <= was.length);
        let at = old.map(|(_, to)| to).or(caret).unwrap_or(was.length);
        // Qt cuts off the end of what is too long, be it the new text or not, and of a password
        // it couldn't be told or put back: whether there is room shows at the end.
        if counts == Counts::Qt && was.text.is_none() && at < was.length {
            self.fits(was)?;
            if (self.stop)() {
                return Err(Failed::Stopped);
            }
        }
        // The paragraph with the caret may be empty in an editor that isn't.
        let editor = counts == Counts::Gecko && was.text.is_some();
        let all = editor.then(|| self.field.all_text()).flatten();
        let all = all.map(|all| plain(&all));
        let empty = was.length == 0 && all.as_ref().is_none_or(Vec::is_empty);
        let over = match old {
            _ if empty => Over::Nothing,
            Some((0, to)) if to == was.length => Over::All,
            Some(_) => Over::Selected,
            None => Over::Added,
        };
        let done = Inserted {
            chars: self.text.chars().count(),
            over,
            rewritten: false,
            completed: false,
            at_end: old.is_none() && caret.is_none() && !empty,
            caret_after: true,
        };
        let came = self.insert_at(was, at, all.as_deref());
        match came {
            Came::Elsewhere if old.is_none() => return Ok(done),
            Came::All | Came::Completed | Came::Rewritten(_) => {}
            Came::Nothing => {
                self.mark_again(was);
                return Err(Failed::Unseen);
            }
            Came::Some(there) => {
                let undone = self.take_out(was, at);
                return Err(Failed::Short { there, undone });
            }
            Came::Unclear if self.is_cut(was, at) => {
                let grown = self.field.length().and_then(|n| n.checked_sub(was.length));
                let undone = self.put_back(was, |_| self.is_cut(was, at));
                return Err(Failed::Short {
                    there: grown.unwrap_or_default(),
                    undone,
                });
            }
            Came::Elsewhere | Came::Unclear => return Err(self.unclear()),
        }
        let grown = self.field.length().and_then(|n| n.checked_sub(was.length));
        let grown = grown.unwrap_or_default();
        if let Some((from, to)) = old {
            if grown == 0 {
                return Err(self.unclear());
            }
            self.field.delete(from, to);
            let left = was.length + grown - (to - from);
            if !self.wait(self.forward(), || self.field.length() == Some(left)) {
                if self.field.length() != Some(was.length + grown) {
                    return Err(self.unclear());
                }
                // Firefox may still delete it, and what is at a place then is something else.
                let undone = if counts == Counts::Gecko {
                    self.traits.one_line && self.put_back(was, |now| self.is_ours(was, at, now))
                } else {
                    self.take_out(was, at)
                };
                return Err(Failed::Kept { undone });
            }
        }
        let from = old.map_or(at, |(from, _)| from);
        let caret_after = match came {
            // What it completed may be selected, for the next key to replace.
            Came::Completed if old.is_none() => true,
            Came::All | Came::Completed => {
                self.caret_to(from + counts.length(self.text), old.is_some())
            }
            _ => self.caret_to(from + grown, old.is_some()),
        };
        Ok(Inserted {
            chars: match came {
                Came::Rewritten(chars) => chars,
                _ => done.chars,
            },
            rewritten: matches!(came, Came::Rewritten(_)),
            completed: came == Came::Completed,
            caret_after,
            ..done
        })
    }

    /// Tries whether a field of Qt has room for the text, and leaves it as it was.
    fn fits(&self, was: &Held) -> Result<(), Failed> {
        let there = match self.insert_at(was, was.length, None) {
            Came::All => None,
            Came::Some(there) => Some(there),
            Came::Nothing => return Err(Failed::Unseen),
            _ => return Err(self.unclear()),
        };
        let undone = self.take_out(was, was.length);
        match there {
            None if undone => Ok(()),
            None => Err(self.unclear()),
            Some(there) => Err(Failed::Short { there, undone }),
        }
    }

    /// Inserts the text at `at`, and looks what comes of it. `all` is the text of an editor with
    /// its paragraphs, beforehand.
    fn insert_at(&self, was: &Held, at: usize, all: Option<&[char]>) -> Came {
        let around = self.around(was, at).filter(|_| !self.want.is_empty());
        self.field.insert(at, self.text);
        let Some((head, tail)) = around else {
            return self.came(|| self.came_by_length(was.length));
        };
        let old = plain(was.text.as_deref().unwrap_or_default());
        self.came(|| {
            let Some(now) = self.text() else {
                return Came::Unclear;
            };
            if hides(&now) {
                return self.came_by_length(was.length);
            }
            let came = came(&old, (&head, &tail), &self.want, &plain(&now));
            if came == Came::All {
                return came;
            }
            // Line ends become paragraphs in a page's editor, which its own text doesn't show. Nor
            // does it change when the text went into one that is there: a window that isn't the
            // active one doesn't say which has the caret.
            let elsewhere = all.zip(self.field.all_text());
            if elsewhere.is_some_and(|(was, now)| has_added(was, &self.want, &plain(&now))) {
                return Came::Elsewhere;
            }
            came
        })
    }

    /// What the field held before and after the place `at`, if its text is known.
    fn around(&self, was: &Held, at: usize) -> Option<(Vec<char>, Vec<char>)> {
        let (head, tail) = self.traits.counts.split(was.text.as_deref()?, at)?;
        Some((plain(head), plain(tail)))
    }

    /// Whether the field holds `now` what it held, and of the new text all or a part at `at`:
    /// nothing the person typed meanwhile.
    fn is_ours(&self, was: &Held, at: usize, now: &[char]) -> bool {
        self.around(was, at).is_some_and(|(head, tail)| {
            between(&head, &tail, now)
                .is_some_and(|middle| middle == self.want || is_part(middle, &self.want))
        })
    }

    /// Whether the field holds what it held with the new text at `at`, but for its end, which Qt
    /// cuts off. Then that can be put back: not in an editor, which may hold more than characters.
    fn is_cut(&self, was: &Held, at: usize) -> bool {
        let (Some((head, tail)), Some(now)) = (self.around(was, at), self.text()) else {
            return false;
        };
        let now = plain(&now);
        let whole = [&head[..], &self.want, &tail].concat();
        self.traits.one_line
            && now.len() > head.len()
            && now.len() < whole.len()
            && whole.starts_with(&now)
    }

    /// Puts back all the field held, unless it holds something now that isn't `ours`: whether it
    /// holds it again. Never the marks that hide a password.
    fn put_back(&self, was: &Held, ours: impl Fn(&[char]) -> bool) -> bool {
        let Some(held) = was.text.as_ref().filter(|held| !hides(held)) else {
            return false;
        };
        if !self.text().is_some_and(|now| ours(&plain(&now))) {
            return false;
        }
        self.field.set_text(&held.replace('\u{feff}', ""));
        let old = plain(held);
        let undone = self.wait(self.until, || {
            self.text().is_some_and(|now| plain(&now) == old)
        });
        self.mark_again(was);
        undone
    }

    /// Takes out what was inserted at `at`, unless the field holds something else beside what it
    /// held: whether it is as it was. Of a password only the length tells that.
    fn take_out(&self, was: &Held, at: usize) -> bool {
        let Some(now) = self.read() else {
            return false;
        };
        let ours = match &now.text {
            Some(text) if !hides(text) => self.is_ours(was, at, &plain(text)),
            _ => now.length <= was.length + self.traits.counts.length(self.text),
        };
        let Some(grown) = now.length.checked_sub(was.length).filter(|_| ours) else {
            return false;
        };
        self.field.delete(at, at + grown);
        let undone = self.wait(self.until, || {
            self.field.length() == Some(was.length)
                && (self.text().map(|t| plain(&t))) == was.text.as_deref().map(plain)
        });
        self.mark_again(was);
        undone || (self.traits.one_line && self.put_back(was, |now| self.is_ours(was, at, now)))
    }

    /// Puts the selection and the caret back where they were.
    fn mark_again(&self, was: &Held) {
        match (was.selection, was.caret) {
            (Some((from, to)), _) if self.field.selection() != was.selection => {
                self.field.select(from, to);
            }
            (None, Some(at)) if self.field.caret() != was.caret => self.field.place_caret(at),
            _ => {}
        }
    }

    /// Has the caret at `at`, where the next text goes in. `deleted`: something was deleted
    /// after the text was inserted.
    fn caret_to(&self, at: usize, deleted: bool) -> bool {
        let gecko = self.traits.counts == Counts::Gecko;
        // Firefox doesn't say where it is in a window that isn't the active one.
        let there = || match self.field.caret() {
            Some(caret) => caret == at && self.field.selection().is_none(),
            None => gecko,
        };
        // It moves it itself after an insertion, and tells later.
        if !deleted && (there() || gecko && self.wait(self.forward(), there)) {
            return true;
        }
        self.field.place_caret(at);
        self.wait(self.until, there)
    }

    fn unclear(&self) -> Failed {
        let length = self.field.length();
        let hidden = self.traits.secret || self.text().is_some_and(|now| hides(&now));
        Failed::Unclear {
            holds: length.filter(|_| !hidden),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    const TEXT: &str = "łódź → ";

    /// What toolkits do with what they are asked, as read in their sources.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Like {
        /// The length is bytes; an entry's caret goes after the text.
        Gtk3,
        /// The caret stays in front of what is inserted at it.
        Gtk4,
        /// Every change sets all of the text anew, cut to its limit, with the caret at its end.
        Qt,
        /// Changes show a few looks later.
        Firefox,
        /// As Firefox, in a window that isn't the active one: no caret, no selection.
        FirefoxHidden,
        /// Has no text that can be edited.
        Chromium,
    }

    #[derive(Debug, Clone)]
    struct State {
        /// In UTF-16 units for Qt and Firefox, in characters for GTK.
        text: Vec<u32>,
        caret: usize,
        selection: Option<(usize, usize)>,
    }

    #[derive(Debug)]
    struct Fake {
        like: Like,
        secret: bool,
        most: usize,
        /// Nothing can be deleted.
        keeps: bool,
        /// Makes capitals of what it is given.
        capitals: bool,
        /// Puts this after what it is given.
        completes: &'static str,
        /// Shows marks instead of its text, though it doesn't say it is a password's.
        masks: bool,
        /// Takes the text for something else, and is empty then.
        eats: bool,
        /// The first text set there comes beside this, as the file selected in a dialog's list.
        beside: Cell<Option<&'static str>>,
        /// It goes into this paragraph in it, which its own text doesn't show.
        inner: Option<RefCell<String>>,
        /// The person types this at the end after the first change.
        person: Cell<&'static str>,
        now: RefCell<State>,
        /// What it still shows, and for how many looks.
        shows: RefCell<Option<(State, usize)>>,
    }

    impl Fake {
        fn new(like: Like, text: &str) -> Fake {
            let text = units(like, text);
            Fake {
                like,
                secret: false,
                most: usize::MAX,
                keeps: false,
                capitals: false,
                completes: "",
                masks: false,
                eats: false,
                beside: Cell::new(None),
                inner: None,
                person: Cell::new(""),
                now: RefCell::new(State {
                    caret: text.len(),
                    text,
                    selection: None,
                }),
                shows: RefCell::default(),
            }
        }

        fn at(self, caret: usize) -> Fake {
            self.now.borrow_mut().caret = caret;
            self
        }

        fn selected(self, from: usize, to: usize) -> Fake {
            {
                let mut now = self.now.borrow_mut();
                now.selection = Some((from, to));
                now.caret = to;
            }
            self
        }

        fn put(&self, text: &str, replaces: bool) -> Result<Inserted, Failed> {
            self.put_until(text, replaces, &|| false)
        }

        fn put_until(
            &self,
            text: &str,
            replaces: bool,
            stop: &dyn Fn() -> bool,
        ) -> Result<Inserted, Failed> {
            let traits = Traits {
                counts: match self.like {
                    Like::Qt => Counts::Qt,
                    Like::Firefox | Like::FirefoxHidden => Counts::Gecko,
                    _ => Counts::Characters,
                },
                secret: self.secret,
                one_line: true,
                limit: Duration::from_millis(match self.like {
                    Like::Firefox | Like::FirefoxHidden => 1200,
                    _ => 80,
                }),
            };
            put(self, traits, text, replaces, stop)
        }

        /// What is really in it.
        fn holds(&self) -> String {
            string(self.like, &self.now.borrow().text)
        }

        /// What a key types goes in place of the selection, else at the caret.
        fn types(&self, text: &str) {
            let new = units(self.like, text);
            let mut now = self.now.borrow_mut();
            let caret = now.caret;
            let (from, to) = now.selection.take().unwrap_or((caret, caret));
            now.caret = from + new.len();
            now.text.splice(from..to, new);
        }

        fn change(&self, change: impl FnOnce(&mut State)) {
            let before = self.now.borrow().clone();
            {
                let mut now = self.now.borrow_mut();
                change(&mut now);
                if self.eats {
                    now.text.clear();
                    now.caret = 0;
                }
                now.text.extend(units(self.like, self.person.take()));
            }
            if matches!(self.like, Like::Firefox | Like::FirefoxHidden) {
                *self.shows.borrow_mut() = Some((before, 6));
            }
        }

        fn look(&self) -> State {
            let mut shows = self.shows.borrow_mut();
            if let Some((before, left)) = shows.as_mut().filter(|(_, left)| *left > 0) {
                *left -= 1;
                return before.clone();
            }
            self.now.borrow().clone()
        }

        fn given(&self, text: &str) -> Vec<u32> {
            let mut text = text.to_owned() + self.completes;
            if self.capitals {
                text = text.to_uppercase();
            }
            units(self.like, &text)
        }
    }

    fn units(like: Like, text: &str) -> Vec<u32> {
        match like {
            Like::Gtk3 | Like::Gtk4 | Like::Chromium => text.chars().map(u32::from).collect(),
            _ => text.encode_utf16().map(u32::from).collect(),
        }
    }

    fn string(like: Like, text: &[u32]) -> String {
        match like {
            Like::Gtk3 | Like::Gtk4 | Like::Chromium => {
                text.iter().filter_map(|c| char::from_u32(*c)).collect()
            }
            _ => {
                let units: Vec<u16> = text.iter().map(|c| *c as u16).collect();
                String::from_utf16_lossy(&units)
            }
        }
    }

    impl Field for Fake {
        fn text(&self) -> Option<String> {
            assert!(!self.secret, "a password was read");
            let text = string(self.like, &self.look().text);
            if self.masks {
                return Some("●".repeat(text.chars().count()));
            }
            if self.like != Like::Firefox && self.like != Like::FirefoxHidden {
                return Some(text);
            }
            let padded = |c: char| [Some(c), (c.len_utf16() == 2).then_some('\u{feff}')];
            Some(text.chars().flat_map(padded).flatten().collect())
        }

        fn all_text(&self) -> Option<String> {
            let inner = self.inner.as_ref().map(|inner| inner.borrow().clone());
            inner.or_else(|| self.text())
        }

        fn length(&self) -> Option<usize> {
            Some(self.look().text.len())
        }

        fn caret(&self) -> Option<usize> {
            (self.like != Like::FirefoxHidden).then(|| self.look().caret)
        }

        fn selection(&self) -> Option<(usize, usize)> {
            self.look()
                .selection
                .filter(|_| self.like != Like::FirefoxHidden)
        }

        fn insert(&self, at: usize, text: &str) {
            if let Some(inner) = &self.inner {
                inner.borrow_mut().push_str(text);
                return;
            }
            let mut new = self.given(text);
            self.change(|now| {
                let room = self.most.saturating_sub(now.text.len());
                match self.like {
                    Like::Chromium => return,
                    Like::Qt => {
                        now.text.splice(at..at, new);
                        now.text.truncate(self.most);
                        now.caret = now.text.len();
                        now.selection = None;
                        return;
                    }
                    _ => new.truncate(room),
                }
                let long = new.len();
                now.text.splice(at..at, new);
                let after = |place: usize| if place > at { place + long } else { place };
                now.selection = now.selection.map(|(from, to)| (after(from), after(to)));
                now.caret = after(now.caret);
                match self.like {
                    Like::Gtk3 => now.caret = at + long,
                    Like::Firefox | Like::FirefoxHidden => {
                        now.selection = None;
                        now.caret = at + units(self.like, text).len().min(long);
                    }
                    _ => {}
                }
            });
        }

        fn delete(&self, from: usize, to: usize) {
            if self.keeps {
                return;
            }
            self.change(|now| {
                now.text.drain(from..to);
                now.selection = None;
                now.caret = match self.like {
                    Like::Qt => now.text.len(),
                    Like::Firefox | Like::FirefoxHidden => from,
                    _ if now.caret >= to => now.caret - (to - from),
                    _ => now.caret.min(from),
                };
            });
        }

        fn set_text(&self, text: &str) {
            if self.like == Like::Chromium {
                return;
            }
            let mut new = match self.beside.take() {
                Some(other) => units(self.like, &format!("\"{other}\" \"{text}\"")),
                None => self.given(text),
            };
            new.truncate(self.most);
            self.change(|now| {
                now.selection = None;
                now.caret = match self.like {
                    Like::Gtk3 | Like::Gtk4 => 0,
                    _ => new.len(),
                };
                now.text = new;
            });
        }

        fn place_caret(&self, at: usize) {
            self.change(|now| {
                now.caret = at.min(now.text.len());
                now.selection = None;
            });
        }

        fn select(&self, from: usize, to: usize) {
            self.change(|now| {
                now.selection = Some((from, to));
                now.caret = to;
            });
        }
    }

    const EDITABLE: [Like; 5] = [
        Like::Gtk3,
        Like::Gtk4,
        Like::Qt,
        Like::Firefox,
        Like::FirefoxHidden,
    ];

    #[test]
    fn a_file_dialog_doesnt_keep_the_name_before_beside_the_new_one() {
        let field = Fake::new(Like::Qt, "a.txt").selected(0, 5);
        field.beside.set(Some("a.txt"));
        let done = field.put("b.txt", true).unwrap();
        assert!(!done.rewritten && !done.completed);
        assert_eq!(field.holds(), "b.txt");
    }

    #[test]
    fn the_text_takes_the_place_of_all_and_the_next_follows_it() {
        for like in EDITABLE {
            for text in [TEXT, "🦀 ł"] {
                let field = Fake::new(like, "hello world").selected(0, 11);
                let done = field.put(text, true).unwrap();
                assert_eq!(done.over, Over::All, "{like:?}");
                assert_eq!(done.chars, text.chars().count(), "{like:?}");
                assert!(done.caret_after && !done.rewritten, "{like:?}");
                field.types("b");
                assert_eq!(field.holds(), format!("{text}b"), "{like:?}");
            }
        }
    }

    #[test]
    fn the_text_is_added_at_the_caret_and_the_next_follows_it() {
        for like in EDITABLE {
            for secret in [false, true] {
                let hidden = like == Like::FirefoxHidden;
                let field = Fake {
                    secret,
                    ..Fake::new(like, "🦀 world").at(if hidden { 0 } else { 3 })
                };
                let done = field.put(TEXT, false).unwrap();
                assert_eq!(done.over, Over::Added, "{like:?}");
                assert_eq!(done.at_end, hidden);
                assert!(done.caret_after, "{like:?}");
                field.types("b");
                let expected = match like {
                    Like::Gtk3 | Like::Gtk4 => "🦀 włódź → borld",
                    Like::FirefoxHidden => "🦀 worldłódź → b",
                    _ => "🦀 łódź → bworld",
                };
                assert_eq!(field.holds(), expected, "{like:?} {secret}");
            }
        }
    }

    #[test]
    fn an_empty_field_takes_it() {
        for like in EDITABLE {
            for (secret, replaces) in [(false, false), (false, true), (true, true)] {
                let field = Fake {
                    secret,
                    ..Fake::new(like, "")
                };
                let done = field.put(TEXT, replaces).unwrap();
                assert_eq!(done.over, Over::Nothing, "{like:?}");
                assert!(!done.at_end);
                field.types("b");
                assert_eq!(field.holds(), "łódź → b", "{like:?}");
            }
        }
    }

    #[test]
    fn a_part_that_is_selected_goes_once_the_text_is_there() {
        for like in [Like::Gtk3, Like::Gtk4, Like::Qt, Like::Firefox] {
            for secret in [false, true] {
                let field = Fake {
                    secret,
                    ..Fake::new(like, "hello world").selected(0, 5)
                };
                let done = field.put("łódź", false).unwrap();
                assert_eq!(done.over, Over::Selected);
                assert!(done.caret_after, "{like:?}");
                field.types("b");
                assert_eq!(field.holds(), "łódźb world", "{like:?} {secret}");
            }
        }
    }

    #[test]
    fn a_password_is_replaced_without_reading_it() {
        for like in EDITABLE {
            let field = Fake {
                secret: true,
                ..Fake::new(like, "hunter2").selected(0, 7)
            };
            assert_eq!(field.put(TEXT, true).unwrap().over, Over::All, "{like:?}");
            field.types("b");
            assert_eq!(field.holds(), "łódź → b", "{like:?}");
        }
    }

    #[test]
    fn a_field_that_refuses_is_left_as_it_was() {
        for secret in [false, true] {
            for replaces in [false, true] {
                let field = Fake {
                    secret,
                    ..Fake::new(Like::Chromium, "hello world").selected(0, 11)
                };
                assert_eq!(field.put(TEXT, replaces), Err(Failed::Unseen));
                assert_eq!(field.holds(), "hello world");
                assert_eq!(field.now.borrow().selection, Some((0, 11)));
            }
        }
    }

    #[test]
    fn a_text_too_long_for_the_field_leaves_it_as_it_was() {
        for like in EDITABLE {
            for secret in [false, true] {
                // One that can be read is replaced as a whole.
                for replaces in [false, true].into_iter().filter(|r| secret || !r) {
                    let field = Fake {
                        secret,
                        most: 8,
                        ..Fake::new(like, "abcdef").at(3)
                    };
                    let failed = field.put(TEXT, replaces).unwrap_err();
                    assert!(
                        matches!(
                            failed,
                            Failed::Short {
                                there: 2,
                                undone: true
                            }
                        ),
                        "{like:?} {failed:?}"
                    );
                    assert_eq!(field.holds(), "abcdef", "{like:?} {secret} {replaces}");
                }
            }
        }
    }

    #[test]
    fn a_whole_text_that_was_cut_short_is_put_back() {
        for like in EDITABLE {
            let field = Fake {
                most: 6,
                ..Fake::new(like, "abcdef").selected(0, 6)
            };
            let failed = Failed::Short {
                there: 6,
                undone: true,
            };
            assert_eq!(field.put(TEXT, true), Err(failed), "{like:?}");
            assert_eq!(field.holds(), "abcdef", "{like:?}");
        }
    }

    #[test]
    fn what_cannot_be_deleted_is_not_added_to() {
        let field = Fake {
            keeps: true,
            ..Fake::new(Like::Gtk4, "hello world").selected(0, 5)
        };
        // One line, so all of it can be set again.
        let kept = Failed::Kept { undone: true };
        assert_eq!(field.put(TEXT, false), Err(kept));
        assert_eq!(field.holds(), "hello world");
    }

    #[test]
    fn what_the_field_makes_of_it_is_told() {
        for replaces in [false, true] {
            let field = Fake {
                capitals: true,
                ..Fake::new(Like::Gtk3, "x")
            };
            let done = field.put(TEXT, replaces).unwrap();
            assert!(done.rewritten && done.caret_after);
            assert_eq!(done.chars, 7);
        }
        let field = Fake {
            completes: ".pl",
            ..Fake::new(Like::Firefox, "x")
        };
        let done = field.put("łódź", true).unwrap();
        assert!(done.completed && !done.rewritten);
        assert_eq!((done.chars, field.holds().as_str()), (4, "łódź.pl"));
    }

    #[test]
    fn paragraphs_that_are_selected_are_left_alone() {
        let field = Fake::new(Like::Firefox, "a\u{fffc}b").selected(0, 3);
        assert_eq!(field.put(TEXT, false), Err(Failed::Paragraphs));
        assert_eq!(field.holds(), "a\u{fffc}b");
    }

    #[test]
    fn text_in_a_paragraph_of_an_editor_is_found_there() {
        // In a window that isn't the active one, which has the caret isn't told.
        let field = Fake {
            inner: Some(RefCell::new("old".into())),
            ..Fake::new(Like::FirefoxHidden, "\u{fffc}")
        };
        let done = field.put(TEXT, false).unwrap();
        assert!(done.at_end && !done.rewritten);
        assert_eq!(field.inner.unwrap().into_inner(), format!("old{TEXT}"));
        // One that takes nothing.
        let field = Fake::new(Like::Chromium, "\u{fffc}");
        assert_eq!(field.put(TEXT, false), Err(Failed::Unseen));
    }

    #[test]
    fn what_came_is_told_from_the_text() {
        let came = |was: &str, head: &str, tail: &str, now: &str| {
            let [was, head, tail, now] = [was, head, tail, now].map(plain);
            super::came(&was, (&head, &tail), &plain("łódź"), &now)
        };
        assert_eq!(came("ab", "a", "b", "ałódźb"), Came::All);
        assert_eq!(came("ab", "a", "b", "ab"), Came::Nothing);
        assert_eq!(came("ab", "a", "b", "ałóźb"), Came::Some(3));
        assert_eq!(came("ab", "a", "b", "ałódź.plb"), Came::Completed);
        assert_eq!(came("ab", "a", "b", "aŁÓDŹb"), Came::Rewritten(4));
        assert_eq!(came("ab", "a", "b", "ał-ó dźb"), Came::Rewritten(6));
        // As long, but not all of it.
        assert_eq!(came("ab", "a", "b", "ałóxyb"), Came::Unclear);
        assert_eq!(came("ab", "a", "b", "xyz"), Came::Unclear);
        // The same text again, and one that begins with the new one.
        assert_eq!(came("łódź", "", "", "łódź"), Came::All);
        assert_eq!(came("łódź x", "", "", "łódź x"), Came::Nothing);
        // Its line ends made paragraphs somewhere in it.
        let added = |was: &str, now: &str| has_added(&plain(was), &plain("ł\nź"), &plain(now));
        assert!(added("ab", "ałźb") && added("ab", "abłź") && added("", "łź"));
        assert!(!added("ab", "ałzb") && !added("ab", "ałźc") && !added("ab", "ab"));
    }

    #[test]
    fn a_field_that_hides_its_text_is_a_password_whatever_it_says() {
        for like in EDITABLE {
            // As long as the new one, and one character.
            for old in ["hunter2", "x", ""] {
                let field = Fake {
                    masks: true,
                    ..Fake::new(like, old).selected(0, old.len())
                };
                let done = field.put(TEXT, true).unwrap();
                assert_eq!(done.over == Over::Nothing, old.is_empty(), "{like:?}");
                assert_eq!(field.holds(), TEXT, "{like:?}");
                // Too long: what it held is still there, not its marks.
                let field = Fake {
                    masks: true,
                    most: old.len() + 2,
                    ..Fake::new(like, old).selected(0, old.len())
                };
                let failed = Failed::Short {
                    there: 2,
                    undone: true,
                };
                assert_eq!(field.put(TEXT, true), Err(failed), "{like:?} {old}");
                assert_eq!(field.holds(), old, "{like:?}");
            }
        }
        for text in ["●", "*", "●●", "●•", "●●a"] {
            assert!(hides(text), "{text}");
        }
        for text in ["", "a", "*a", "● milk", "** important"] {
            assert!(!hides(text), "{text}");
        }
    }

    #[test]
    fn a_field_that_is_empty_after_it_took_the_text() {
        for (old, replaces) in [("ada", true), ("ada", false)] {
            let field = Fake {
                eats: true,
                ..Fake::new(Like::Gtk3, old)
            };
            let holds = Failed::Unclear { holds: Some(0) };
            assert_eq!(field.put(TEXT, replaces), Err(holds));
            assert_eq!(field.holds(), "", "its old text isn't put back");
        }
    }

    #[test]
    fn what_the_person_types_meanwhile_is_left_alone() {
        for (like, replaces) in [
            (Like::Gtk3, false),
            (Like::Gtk3, true),
            (Like::Qt, false),
            (Like::Qt, true),
            (Like::Firefox, true),
        ] {
            let field = Fake {
                most: 9,
                person: Cell::new("xy"),
                ..Fake::new(like, "abcdefg")
            };
            let field = if replaces {
                Fake { most: 3, ..field }
            } else {
                field
            };
            let failed = field.put("łódź", replaces).unwrap_err();
            assert!(
                matches!(failed, Failed::Unclear { .. }),
                "{like:?} {failed:?}"
            );
            let part = if replaces { "łód" } else { "abcdefgłó" };
            assert_eq!(field.holds(), format!("{part}xy"), "{like:?}");
        }
        assert!(is_part(&plain("łd"), &plain("łódź")) && is_part(&[], &plain("ł")));
        for other in ["łxd", "dł", "łódź", "łódźx"] {
            assert!(!is_part(&plain(other), &plain("łódź")), "{other}");
        }
    }

    #[test]
    fn a_toolkit_that_doesnt_say_what_it_is_is_asked_once_more() {
        let asked = Cell::new(0);
        let answers = |after: usize| {
            asked.set(0);
            counted(|| {
                asked.set(asked.get() + 1);
                (asked.get() > after).then(|| "Qt".to_owned())
            })
        };
        assert_eq!((answers(0), asked.get()), (Some(Counts::Qt), 1));
        assert_eq!((answers(1), asked.get()), (Some(Counts::Qt), 2));
        assert_eq!((answers(2), asked.get()), (None, 2));
        assert_eq!(counted(|| Some("x".into())), Some(Counts::Characters));
    }

    #[test]
    fn nothing_is_begun_once_it_is_stopped_and_what_is_begun_is_finished() {
        let field = Fake::new(Like::Gtk4, "hello world").selected(0, 5);
        assert_eq!(field.put_until(TEXT, false, &|| true), Err(Failed::Stopped));
        assert_eq!(field.holds(), "hello world");
        // Stopped after it was begun.
        let asked = Cell::new(false);
        field
            .put_until(TEXT, false, &|| asked.replace(true))
            .unwrap();
        assert_eq!(field.holds(), "łódź →  world");
    }

    #[test]
    fn it_is_over_within_its_time() {
        for (like, keeps) in EDITABLE.into_iter().flat_map(|l| [(l, false), (l, true)]) {
            for secret in [false, true] {
                let mut field = Fake::new(like, "abcdef").selected(0, 2);
                (field.keeps, field.secret, field.most) = (keeps, secret, 8);
                let began = Instant::now();
                let _ = field.put(TEXT, false);
                let limit = if matches!(like, Like::Firefox | Like::FirefoxHidden) {
                    1200
                } else {
                    80
                };
                // The last looks come on top.
                let most = Duration::from_millis(limit + 500);
                assert!(began.elapsed() < most, "{like:?} {:?}", began.elapsed());
            }
        }
    }
}
