//! The workflows under the field to ask in, which only the person starts: `/` lists them, `/mor` narrows that, and a whole `/morning-routine` in what
//! is written calls the skill, whatever stands before and after it. Here is what a text says of them; the list
//! shows it (`quick`), and the field and the message that was sent mark it (`pill`).
//!
//! The skills are read from their files, as the daemon reads them (`skyarch_skills`); the daemon alone turns one on.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_skills::{Listed, SkillKind};

use super::search::{Kind, Suggestion, Target};

/// How long what was read of them is used while somebody types.
const FRESH: Duration = Duration::from_secs(1);
/// The page of the settings about them.
pub const PAGE: &str = "skills";

type Hears = dyn Fn();

thread_local! {
    static KNOWN: RefCell<Rc<Vec<Listed>>> = RefCell::default();
    static READ: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Those that are being turned on, which may wait for the person's answer.
    static TURNING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static HEAR: RefCell<Vec<Weak<Hears>>> = const { RefCell::new(Vec::new()) };
}

/// Every workflow that can be used, on or off, by its name. The skills that agents follow by themselves aren't called.
pub fn known() -> Rc<Vec<Listed>> {
    if READ.get().is_none_or(|read| read.elapsed() > FRESH) {
        let mut all = skyarch_skills::list();
        all.retain(|skill| skill.kind == SkillKind::Workflow && skill.problem.is_none());
        KNOWN.set(Rc::new(all));
        READ.set(Some(Instant::now()));
    }
    KNOWN.with_borrow(Rc::clone)
}

/// Reads them anew now, and has everything that shows them follow.
pub fn read_again() {
    READ.set(None);
    let hear: Vec<Rc<Hears>> = HEAR.with_borrow_mut(|hear| {
        hear.retain(|one| one.strong_count() > 0);
        hear.iter().filter_map(Weak::upgrade).collect()
    });
    hear.iter().for_each(|hears| hears());
}

/// Calls `hears` when one was turned on here, for as long as somebody keeps it.
pub fn follow(hears: &Rc<Hears>) {
    HEAR.with_borrow_mut(|hear| hear.push(Rc::downgrade(hears)));
}

/// A skill that a text calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// Where, in bytes.
    pub at: Range<usize>,
    pub id: String,
    /// It is off, and does nothing until it's on.
    pub off: bool,
}

/// The skills that `text` calls by name.
pub fn calls(text: &str) -> Vec<Call> {
    // Most texts have none, and nothing is read for them.
    match text.contains('/') {
        true => calls_of(text, &known()),
        false => Vec::new(),
    }
}

fn calls_of(text: &str, skills: &[Listed]) -> Vec<Call> {
    let called = skyarch_skills::called(text, skills.iter().map(|skill| skill.id.as_str()));
    let calls = called.into_iter().map(|called| Call {
        off: skills.iter().any(|s| s.id == called.id && !s.is_on()),
        at: called.at,
        id: called.id,
    });
    calls.collect()
}

/// Where `text`, which was sent, called the skills `ids`.
pub fn sent(text: &str, ids: &[String]) -> Vec<Call> {
    let called = skyarch_skills::called(text, ids.iter().map(String::as_str));
    let calls = called.into_iter().map(|called| Call {
        at: called.at,
        id: called.id,
        off: false,
    });
    calls.collect()
}

/// The skills that go with `text` when it is sent: those it calls that are on, each once.
pub fn to_send(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for call in calls(text) {
        if !call.off && !ids.contains(&call.id) {
            ids.push(call.id);
        }
    }
    ids
}

/// The first skill that `text` calls which is off, as things are now.
pub fn off_in(text: &str) -> Option<Suggestion> {
    if !text.contains('/') {
        return None;
    }
    READ.set(None);
    let skills = known();
    let off = calls_of(text, &skills).into_iter().find(|call| call.off)?;
    let skill = skills.iter().find(|skill| skill.id == off.id)?;
    Some(suggestion(skill, 0))
}

/// The word of `text` that the cursor is in, `cursor` characters into it, if it may become a skill's name; and
/// how much of it is before the cursor. In bytes.
pub fn typing(text: &str, cursor: i32) -> Option<(Range<usize>, usize)> {
    let cursor = usize::try_from(cursor).ok()?;
    let cursor = text
        .char_indices()
        .nth(cursor)
        .map_or(text.len(), |(at, _)| at);
    let word = skyarch_skills::typing(text, cursor)?;
    let typed = cursor - word.start;
    Some((word, typed))
}

/// The skills for what is typed at the cursor, `cursor` characters into `text`: all after a `/` alone, and what
/// to do where there are none. `None` where no skill's name is typed, so also in a path.
pub fn suggest(text: &str, cursor: i32) -> Option<Vec<Suggestion>> {
    let (word, typed) = typing(text, cursor)?;
    suggest_of(&text[word.start + 1..word.start + typed], &known())
}

fn suggest_of(typed: &str, skills: &[Listed]) -> Option<Vec<Suggestion>> {
    if skills.is_empty() && typed.is_empty() {
        let none = Suggestion {
            kind: Kind::Skill,
            title: "No workflows yet".into(),
            detail: "Something you start with / and its name. Add one in Settings".into(),
            marks: Vec::new(),
            target: Target::Page(PAGE),
        };
        return Some(vec![none, written()]);
    }
    let typed = typed.to_ascii_lowercase();
    let mut found: Vec<(u8, &Listed)> = skills
        .iter()
        .filter_map(|skill| Some((fits(skill, &typed)?, skill)))
        .collect();
    found.sort_by_key(|(how, _)| *how);
    let marks = 1 + typed.len();
    let mut found: Vec<Suggestion> = found
        .into_iter()
        .map(|(how, skill)| suggestion(skill, if how < 2 && marks > 1 { marks } else { 0 }))
        .collect();
    if typed.is_empty() {
        found.push(written());
    }
    (!found.is_empty()).then_some(found)
}

/// The way to a new one, at the end of them all.
fn written() -> Suggestion {
    Suggestion {
        kind: Kind::Skill,
        title: "Have one written…".into(),
        detail: "Say what it should do, and a developer agent writes it".into(),
        marks: Vec::new(),
        target: Target::Written,
    }
}

/// How well `typed`, in small letters, names `skill`, from 0 on: it is its ID, begins it, or begins a word of its
/// ID or name.
fn fits(skill: &Listed, typed: &str) -> Option<u8> {
    let (id, name) = (skill.id.to_ascii_lowercase(), skill.name.to_lowercase());
    let word = |text: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|word| word.starts_with(typed))
    };
    match () {
        () if id == typed => Some(0),
        () if id.starts_with(typed) => Some(1),
        () if word(&id) || word(&name) => Some(2),
        () => None,
    }
}

/// `skill` in the list, as it is typed, its first `marks` bytes marked.
fn suggestion(skill: &Listed, marks: usize) -> Suggestion {
    Suggestion {
        kind: Kind::Skill,
        title: format!("/{}", skill.id),
        detail: about(skill),
        marks: match marks {
            0 => Vec::new(),
            marks => vec![(0, marks)],
        },
        target: Target::Skill(Box::new(skill.clone())),
    }
}

/// What it is for, and that it runs by itself, which whoever turns it on is to know.
pub fn about(skill: &Listed) -> String {
    match &skill.schedule {
        Some(schedule) => format!("Runs by itself, {schedule} · {}", skill.description),
        None => skill.description.clone(),
    }
}

/// `text` with the word at `word` made into the call of the skill `id`, and where the cursor goes, in characters:
/// after it and one space.
pub fn completed(text: &str, word: Range<usize>, id: &str) -> (String, i32) {
    let after = text[word.end..].strip_prefix(' ');
    let after = after.unwrap_or(&text[word.end..]);
    let begin = format!("{}/{id} ", &text[..word.start]);
    let cursor = i32::try_from(begin.chars().count()).unwrap_or(-1);
    (begin + after, cursor)
}

/// Has the daemon turn on the skill `id`. What comes of it, or why it stays off, comes once: at once for one
/// without tools, and after the person's answer on the card for one with them. `None` while that was asked already.
pub async fn turn_on(id: String) -> Option<Result<(), String>> {
    if TURNING.with_borrow(|turning| turning.contains(&id)) {
        return None;
    }
    TURNING.with_borrow_mut(|turning| turning.push(id.clone()));
    let (tell, told) = async_channel::bounded(1);
    let of = id.clone();
    thread::spawn(move || {
        let turned = skyarch_system::skills::turn(&id, true);
        let _ = tell.send_blocking(turned.map_err(|error| error.to_string()));
    });
    let turned = told.recv().await.ok();
    TURNING.with_borrow_mut(|turning| turning.retain(|id| *id != of));
    read_again();
    turned
}

#[cfg(test)]
pub mod tests {
    use skyarch_skills::{Origin, Status};

    use super::*;

    pub fn skill(id: &str, name: &str, on: bool) -> Listed {
        Listed {
            id: id.into(),
            name: name.into(),
            description: format!("What {name} does."),
            triggers: Vec::new(),
            kind: SkillKind::Workflow,
            origin: Origin::User,
            dir: "/nowhere".into(),
            status: match on {
                true => Status::On,
                false => Status::Off,
            },
            tools: Vec::new(),
            programs: Vec::new(),
            schedule: None,
            unlinked: None,
            changed: None,
            problem: None,
        }
    }

    /// Has these be the skills that there are, in this test.
    pub fn there_are(skills: Vec<Listed>) {
        KNOWN.set(Rc::new(skills));
        READ.set(Some(Instant::now() + Duration::from_secs(3600)));
    }

    fn skills() -> Vec<Listed> {
        vec![
            skill("focus", "Focus mode", true),
            skill("mail", "Mail in the morning", false),
            skill("morning-routine", "Morning routine", true),
        ]
    }

    #[test]
    fn a_slash_lists_all_and_letters_narrow_it() {
        let titles = |typed: &str| -> Vec<String> {
            let found = suggest_of(typed, &skills()).unwrap_or_default();
            found.into_iter().map(|s| s.title).collect()
        };
        let all = ["/focus", "/mail", "/morning-routine", "Have one written…"];
        assert_eq!(titles(""), all);
        // Those that begin so first, then those with such a word in their name.
        assert_eq!(titles("mor"), ["/morning-routine", "/mail"]);
        assert_eq!(titles("Focus"), ["/focus"]);
        // It's a path, or another program's.
        assert!(suggest_of("usr", &skills()).is_none());
        let marked = suggest_of("mor", &skills()).unwrap();
        assert_eq!(marked[0].marks, [(0, 4)]);
        assert!(marked[1].marks.is_empty());
    }

    #[test]
    fn without_any_it_says_where_to_add_one() {
        let none = suggest_of("", &[]).unwrap();
        assert!(matches!(none[0].target, Target::Page("skills")));
        assert!(matches!(none[1].target, Target::Written));
        assert!(suggest_of("m", &[]).is_none());
    }

    #[test]
    fn a_name_is_completed_where_it_stands() {
        let complete = |text: &str| {
            let cursor = text.chars().position(|c| c == '|').unwrap();
            let text = text.replace('|', "");
            let (word, _) = typing(&text, cursor as i32).unwrap();
            let (text, cursor) = completed(&text, word, "morning-routine");
            let mut text: Vec<char> = text.chars().collect();
            text.insert(cursor as usize, '|');
            text.into_iter().collect::<String>()
        };
        assert_eq!(complete("/|"), "/morning-routine |");
        assert_eq!(complete("please /mo|"), "please /morning-routine |");
        assert_eq!(complete("für /mo| only"), "für /morning-routine |only");
        assert_eq!(complete("/m|orni\tx"), "/morning-routine |\tx");
    }

    #[test]
    fn what_is_off_is_marked_so_and_isnt_sent() {
        let calls = calls_of("/mail then /focus, not /other", &skills());
        let calls: Vec<(&str, bool)> = calls.iter().map(|c| (c.id.as_str(), c.off)).collect();
        assert_eq!(calls, [("mail", true), ("focus", false)]);
        let ids = ["focus".to_owned()];
        assert_eq!(sent("/mail then /focus", &ids)[0].at, 11..17);
    }
}
