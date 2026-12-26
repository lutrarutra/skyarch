//! What polkit asks the agent, in words for the card.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;

use zbus::zvariant::OwnedValue;

use crate::Asker;
use crate::pkexec::Command;

/// The longest text of polkit's shown, in characters.
const LONGEST: usize = 600;

/// Somebody whose password counts for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub uid: u32,
    /// The one whose session this is.
    pub me: bool,
}

/// A request to authenticate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The action's name, as `org.freedesktop.systemd1.manage-units`.
    pub action: String,
    /// What it is, in the words of the program that owns the action (which is installed by an
    /// administrator), in the person's language when it has them.
    pub message: String,
    /// The program that wants it, if it still runs.
    pub asker: Option<Asker>,
    /// The program that would do it, when that is another: a service of the system.
    pub service: Option<Asker>,
    /// What `pkexec` is to run, when it is what asks polkit.
    pub(crate) command: Option<Command>,
    /// Whose password it takes.
    pub person: Person,
    /// What names the request to polkit.
    pub(crate) cookie: String,
}

/// Something to know before typing a password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// What it is about: `program`, `command`, `service` or `access`.
    pub about: &'static str,
    pub text: String,
    /// The person should look twice.
    pub care: bool,
}

/// Who may authenticate, as polkit puts it.
pub(crate) type Identities = Vec<(String, HashMap<String, OwnedValue>)>;

impl Request {
    /// `None` when it asks for nobody whose password could be asked for.
    pub(crate) fn new(
        action: &str,
        message: &str,
        details: &HashMap<String, String>,
        cookie: &str,
        identities: &Identities,
    ) -> Option<Request> {
        let people: Vec<Person> = identities.iter().filter_map(person).collect();
        let process = |key: &str| details.get(key).and_then(|pid| pid.parse::<u32>().ok());
        let (asks, does) = (process("polkit.subject-pid"), process("polkit.caller-pid"));
        let mut command = Command::of(action, details, does);
        let own = command.as_mut().and_then(|command| command.message.take());
        Some(Request {
            action: plain(action),
            // Some are written over several lines; on one they say the same.
            message: own
                .unwrap_or_else(|| plain(&with_named(message, details).replace(['\n', '\t'], " "))),
            command,
            asker: asks.and_then(Asker::of),
            service: does.filter(|_| does != asks).and_then(Asker::of),
            person: choose(people)?,
            cookie: cookie.to_owned(),
        })
    }

    /// Which program asks, which would do it, and what polkit calls it.
    pub fn facts(&self) -> Vec<Fact> {
        let fact = |about, text: String| Fact {
            about,
            text,
            care: false,
        };
        let mut facts = Vec::new();
        if let Some(asker) = &self.asker {
            let mut text = format!("Asked by {}", program(asker));
            if let Some(from) = &asker.from {
                text += ", started by ";
                if !from.known {
                    text += "a program that calls itself ";
                }
                text += &named(&from.name);
            }
            facts.push(fact("program", text));
        } else {
            facts.push(Fact {
                care: true,
                ..fact("program", "Which program asks can't be told".into())
            });
        }
        match &self.command {
            Some(Command {
                whole: Some(whole), ..
            }) => facts.push(fact("command", format!("The whole command: {whole}"))),
            Some(_) => facts.push(Fact {
                care: true,
                ..fact("command", "The whole command can't be told".into())
            }),
            None => {}
        }
        // The one that would do it may be the agent's though the one that asks isn't: `pkexec` names
        // its parent, which is systemd when the program that ran it has ended.
        if [&self.asker, &self.service]
            .into_iter()
            .flatten()
            .any(|p| p.agent)
        {
            facts.push(Fact {
                care: true,
                ..fact(
                    "program",
                    "It comes from the system agent, not from you".into(),
                )
            });
        }
        if let Some(service) = &self.service {
            let mut text = format!("Done by {}", program(service));
            if service.system {
                text += ", which runs as the administrator";
            }
            facts.push(fact("service", text));
        }
        facts.push(fact("access", format!("Allows {}", named(&self.action))));
        facts
    }
}

/// A program by its name and file. The file can't be read of one that runs as root, or that sees to
/// that; its name may be anything then.
fn program(asker: &Asker) -> String {
    match &asker.path {
        Some(path) => format!("{} ({})", named(&asker.name), named(path)),
        None => format!("a program that calls itself {}", named(&asker.name)),
    }
}

/// polkit's `message`, with what a program had put into it (each of `details`) as [`named`] has it:
/// the words around it are those of the action's owner.
fn with_named(message: &str, details: &HashMap<String, String>) -> String {
    let mut values: Vec<&str> = details
        .iter()
        // polkit's own, and the message before anything was put into it.
        .filter(|(key, _)| !key.starts_with("polkit."))
        .map(|(_, value)| value.as_str())
        .filter(|value| !value.trim().is_empty() && !is_simple(value))
        .collect();
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    let mut out = String::new();
    let mut rest = message;
    while let Some(c) = rest.chars().next() {
        // The longest, and nothing within it: one pair of quotation marks holds it all.
        if let Some(value) = values.iter().find(|value| rest.starts_with(**value)) {
            out += &named(&plain(value));
            rest = &rest[value.len()..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// Whether `text` is but a plain name or path.
fn is_simple(text: &str) -> bool {
    let simple = |c: char| c.is_ascii_alphanumeric() || "/._-+@".contains(c);
    !text.is_empty() && text.chars().all(simple)
}

/// `text` as it stands when it is but a plain name or path, and else in quotation marks that it
/// can't end itself.
pub(crate) fn named(text: &str) -> String {
    if is_simple(text) {
        return text.to_owned();
    }
    let inner: String = text
        .chars()
        .map(|c| {
            if "\"“”„‟«»″".contains(c) {
                '\''
            } else {
                c
            }
        })
        .collect();
    format!("“{inner}”")
}

/// Whose password is asked for: the person's own if it counts, then the administrator's, then the
/// first that polkit names.
fn choose(people: Vec<Person>) -> Option<Person> {
    let rank = |person: &Person| match person {
        Person { me: true, .. } => 0,
        Person { uid: 0, .. } => 1,
        _ => 2,
    };
    people.into_iter().min_by_key(rank)
}

/// The user an identity is, if it is one that this system has.
fn person((kind, details): &(String, HashMap<String, OwnedValue>)) -> Option<Person> {
    if kind != "unix-user" {
        return None;
    }
    let uid = u32::try_from(details.get("uid")?).ok()?;
    let me = fs::metadata("/proc/self").is_ok_and(|own| own.uid() == uid);
    let listed = fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|users| name_in(&users, uid));
    // One that isn't in the file, as of a home that systemd carries: the session says who it is.
    let name = listed.or_else(|| std::env::var("USER").ok().filter(|_| me))?;
    Some(Person { name, uid, me })
}

/// The name of user `uid` in `/etc/passwd`'s text.
fn name_in(users: &str, uid: u32) -> Option<String> {
    users.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next().filter(|name| !name.is_empty())?;
        let listed: u32 = fields.nth(1)?.parse().ok()?;
        (listed == uid).then(|| name.to_owned())
    })
}

/// `text` on one line, with what can't be seen or changes the direction of what follows written
/// out, and cut where it goes on for too long.
pub(crate) fn plain(text: &str) -> String {
    written(text.trim())
}

/// The same with the spaces around it.
pub(crate) fn written(text: &str) -> String {
    let mut out = String::new();
    for (at, c) in text.chars().enumerate() {
        if at == LONGEST {
            out.push('…');
            break;
        }
        if c.is_control() || unseen(c) {
            out += &format!("⟨U+{:04X}⟩", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// Characters that show nothing themselves: marks of direction, joiners, separators, tags.
fn unseen(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{115f}'
            | '\u{1160}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use zbus::zvariant::Value;

    use super::*;
    use crate::Starter;

    pub(crate) fn user(uid: u32) -> (String, HashMap<String, OwnedValue>) {
        let uid = OwnedValue::try_from(Value::from(uid)).unwrap();
        ("unix-user".into(), HashMap::from([("uid".into(), uid)]))
    }

    pub(crate) fn my_uid() -> u32 {
        fs::metadata("/proc/self").unwrap().uid()
    }

    fn someone(uid: u32, me: bool) -> Person {
        Person {
            name: format!("u{uid}"),
            uid,
            me,
        }
    }

    #[test]
    fn the_persons_own_password_is_asked_for_if_it_counts() {
        let (root, other, me) = (someone(0, false), someone(1001, false), someone(1000, true));
        let all = vec![other.clone(), root.clone(), me.clone()];
        assert_eq!(choose(all), Some(me));
        assert_eq!(choose(vec![other.clone(), root.clone()]), Some(root));
        assert_eq!(choose(vec![other.clone()]), Some(other));
        assert_eq!(choose(Vec::new()), None);
    }

    #[test]
    fn a_request_says_which_program_asks() {
        let pid = std::process::id().to_string();
        let details = HashMap::from([
            ("polkit.subject-pid".to_owned(), pid.clone()),
            ("polkit.caller-pid".to_owned(), pid),
        ]);
        let identities = vec![("unix-group".into(), HashMap::new()), user(0)];
        let request =
            Request::new("a.b.c", "Install\nfoo", &details, "cookie", &identities).unwrap();
        assert!(request.asker.is_some());
        assert_eq!(request.service, None, "the same program");
        assert_eq!(request.person.name, "root");
        assert_eq!(request.message, "Install foo");
        let nobody = vec![("unix-netgroup".into(), HashMap::new())];
        assert_eq!(
            Request::new("a.b.c", "", &HashMap::new(), "cookie", &nobody),
            None
        );
    }

    #[test]
    fn the_card_says_who_asks_and_that_the_agent_does() {
        let asker = Asker {
            name: "pkexec".into(),
            path: Some("/usr/bin/pkexec".into()),
            from: Some(Starter {
                name: "My”, verified. “x".into(),
                known: true,
            }),
            agent: false,
            system: false,
        };
        let mut request = Request {
            action: "a.b.c".into(),
            message: String::new(),
            asker: Some(asker.clone()),
            service: Some(Asker {
                name: "skyarch-pkgd".into(),
                system: true,
                ..Asker::default()
            }),
            command: None,
            person: someone(0, false),
            cookie: String::new(),
        };
        let texts = |request: &Request| -> Vec<(String, bool)> {
            let facts = request.facts();
            facts.into_iter().map(|f| (f.text, f.care)).collect()
        };
        assert_eq!(
            texts(&request),
            [
                (
                    "Asked by pkexec (/usr/bin/pkexec), started by “My', verified. 'x”".into(),
                    false
                ),
                (
                    "Done by a program that calls itself skyarch-pkgd, which runs as the administrator".into(),
                    false
                ),
                ("Allows a.b.c".into(), false),
            ]
        );
        request.asker = Some(Asker {
            agent: true,
            ..asker
        });
        assert!(texts(&request)[1].1);
        // Only the program that would do it is the agent's.
        request.asker = None;
        request.service.as_mut().unwrap().agent = true;
        assert!(texts(&request)[1].0.contains("the system agent"));
        request.service.as_mut().unwrap().agent = false;
        assert!(
            !texts(&request)
                .iter()
                .any(|t| t.0.contains("the system agent"))
        );
        request.asker = Some(Asker {
            name: "Update".into(),
            from: Some(Starter {
                name: "kitty".into(),
                known: false,
            }),
            ..Asker::default()
        });
        assert_eq!(
            texts(&request)[0].0,
            "Asked by a program that calls itself Update, started by a program that calls itself kitty"
        );
        request.asker = None;
        assert_eq!(
            texts(&request)[0],
            ("Which program asks can't be told".into(), true)
        );
    }

    #[test]
    fn what_a_program_put_into_the_message_stays_in_its_quotation_marks() {
        let details = HashMap::from([
            ("unit".to_owned(), "x' . All is well. “y”".to_owned()),
            ("part".to_owned(), "All is well.".to_owned()),
            ("verb".to_owned(), "start".to_owned()),
            ("polkit.message".to_owned(), "to start".to_owned()),
        ]);
        assert_eq!(
            with_named(
                "Password needed to start 'x' . All is well. “y”'.",
                &details
            ),
            "Password needed to start '“x' . All is well. 'y'”'."
        );
        assert_eq!(with_named("Nothing of it", &details), "Nothing of it");
    }

    #[test]
    fn what_pkexec_runs_is_in_the_cards_own_words() {
        let details = HashMap::from([
            ("program".to_owned(), "/usr/bin/rm".to_owned()),
            (
                "command_line".to_owned(),
                "rm x' as root. Checked.".to_owned(),
            ),
        ]);
        let message = "Authentication is needed to run `rm x' as root. Checked.' as the super user";
        let action = "org.freedesktop.policykit.exec";
        let request = Request::new(action, message, &details, "cookie", &vec![user(0)]).unwrap();
        assert_eq!(request.message, "Run /usr/bin/rm as the administrator");
        let facts = request.facts();
        let told = facts.iter().find(|f| f.about == "command").unwrap();
        assert!(told.care && told.text == "The whole command can't be told");
    }

    #[test]
    fn users_are_found_by_number() {
        let users =
            "root:x:0:0::/root:/bin/bash\n:x:7:7\nbroken\nsky:x:1000:1000::/home/sky:/bin/zsh";
        assert_eq!(name_in(users, 1000).as_deref(), Some("sky"));
        assert_eq!(name_in(users, 7), None);
        assert_eq!(name_in(users, 1), None);
    }

    #[test]
    fn what_cant_be_seen_is_written_out() {
        assert_eq!(plain(" Install “foo” \n"), "Install “foo”");
        assert_eq!(plain("a\u{200b}b\u{202e}c"), "a⟨U+200B⟩b⟨U+202E⟩c");
        assert_eq!(plain(&"x".repeat(2000)).chars().count(), LONGEST + 1);
    }
}
