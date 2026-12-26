//! `org.freedesktop.ScreenSaver`: how most programs ask for a screen that stays on, Firefox and VLC
//! among them, and the portal for those in a sandbox. It's the freedesktop draft "Idle Inhibition
//! Service", with the little of KDE's older interface that is safe: a program may ask whether the
//! computer is locked, and lock it. None may unlock it, end what another holds, pretend that
//! somebody is there, or hear for how long nobody is.
//!
//! It holds off what happens by itself for want of use, and nothing else: not a lock that the
//! person asks for, the lid, or what UPower does when the battery is empty.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use skyarch_system::idle::{Holder, Idle};
use zbus::blocking::{Connection, MessageIterator};
use zbus::fdo::{self, DBusProxy, RequestNameFlags, RequestNameReply};
use zbus::message::Header;
use zbus::names::BusName;
use zbus::object_server::SignalEmitter;
use zbus::{MatchRule, interface};

use crate::Message;
use crate::bus::{Asked, ask};

const NAME: &str = "org.freedesktop.ScreenSaver";
/// The draft's path, and KDE's older one, which Firefox and others use.
const PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];

/// How much one caller may hold at a time. The portal is one, for all who ask it.
const MOST: usize = 64;
/// The same under one name, so that no program behind the portal takes it all.
const MOST_OF_ONE: usize = 16;
/// The longest words that are shown, in characters.
const NAME_LENGTH: usize = 60;
const REASON_LENGTH: usize = 120;

/// What a program holds.
#[derive(Debug)]
struct Hold {
    cookie: u32,
    /// Its unique name on the bus.
    caller: String,
    /// What it says of itself, cut short.
    name: String,
    reason: String,
    /// The person ended it. It stays here until the program lets go, which is no mistake of its.
    ended: bool,
}

/// Everything that is held.
#[derive(Debug, Default)]
pub struct Holds {
    all: Vec<Hold>,
    last: u32,
}

impl Holds {
    /// Gives the number that ends it; none when the caller holds too much already.
    fn add(&mut self, caller: &str, name: &str, reason: &str) -> Option<u32> {
        let name = match shown(name, NAME_LENGTH) {
            name if name.is_empty() => "a program without a name".into(),
            name => name,
        };
        let its = || self.all.iter().filter(|hold| hold.caller == caller);
        if its().count() >= MOST || its().filter(|hold| hold.name == name).count() >= MOST_OF_ONE {
            return None;
        }
        loop {
            // Never 0, which programs take for a failure.
            self.last = self.last.wrapping_add(1).max(1);
            if self.all.iter().all(|hold| hold.cookie != self.last) {
                break;
            }
        }
        self.all.push(Hold {
            cookie: self.last,
            caller: caller.to_owned(),
            name,
            reason: shown(reason, REASON_LENGTH),
            ended: false,
        });
        Some(self.last)
    }

    /// Whether the caller held this.
    fn release(&mut self, caller: &str, cookie: u32) -> bool {
        let before = self.all.len();
        self.all
            .retain(|hold| hold.cookie != cookie || hold.caller != caller);
        self.all.len() != before
    }

    /// Whether the caller, which left the bus, held anything.
    fn left(&mut self, caller: &str) -> bool {
        let before = self.all.len();
        self.all.retain(|hold| hold.caller != caller);
        self.all.len() != before
    }

    /// The person ends what [`holders`](Self::holders) shows under this number, and so all that this
    /// program holds now under that name. What it asks for later counts again.
    pub fn end(&mut self, cookie: u32) {
        let its = self.all.iter().find(|hold| hold.cookie == cookie);
        let Some((caller, name)) = its.map(|hold| (hold.caller.clone(), hold.name.clone())) else {
            return;
        };
        for hold in &mut self.all {
            hold.ended |= hold.caller == caller && hold.name == name;
        }
    }

    /// Who holds it, each program once, with what it said first.
    pub fn holders(&self) -> Vec<Holder> {
        let mut seen: Vec<(&str, &str)> = Vec::new();
        self.all
            .iter()
            .filter(|hold| !hold.ended)
            .filter(|hold| {
                let who = (hold.caller.as_str(), hold.name.as_str());
                let new = !seen.contains(&who);
                if new {
                    seen.push(who);
                }
                new
            })
            .map(|hold| Holder {
                id: hold.cookie,
                name: hold.name.clone(),
                reason: hold.reason.clone(),
            })
            .collect()
    }
}

/// A program's words in one line, cut to `most` characters, without those that only change how the
/// words around them look.
fn shown(words: &str, most: usize) -> String {
    let turns = |c: &char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    let plain: String = words
        .chars()
        // Enough to cut from, however much was sent.
        .take(most * 8)
        .filter(|c| !turns(c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(most) {
        None => line,
        Some(_) => line.chars().take(most - 1).chain(['…']).collect(),
    }
}

/// What the threads share.
#[derive(Debug, Clone, Default)]
pub struct Shared(Arc<Mutex<Holds>>);

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, Holds> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone)]
struct ScreenSaver {
    holds: Shared,
    now: Arc<Mutex<Idle>>,
    messages: Sender<Message>,
}

#[interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaver {
    async fn inhibit(
        &self,
        application_name: &str,
        reason_for_inhibit: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> fdo::Result<u32> {
        let caller = caller(&header)?;
        let added = self
            .holds
            .lock()
            .add(caller, application_name, reason_for_inhibit);
        let cookie = added.ok_or_else(|| {
            fdo::Error::LimitsExceeded("This program keeps the computer awake too often.".into())
        })?;
        // It may have left before it was heard, and with it the word that it did.
        let name = BusName::try_from(caller).map_err(zbus::Error::from)?;
        if !DBusProxy::new(bus).await?.name_has_owner(name).await? {
            self.holds.lock().left(caller);
        }
        let _ = self.messages.send(Message::Holds);
        Ok(cookie)
    }

    #[zbus(name = "UnInhibit")]
    fn un_inhibit(&self, cookie: u32, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        if !self.holds.lock().release(caller(&header)?, cookie) {
            // Nor does it hear whether another holds that.
            return Err(fdo::Error::InvalidArgs("You don't hold this.".into()));
        }
        let _ = self.messages.send(Message::Holds);
        Ok(())
    }

    /// Whether the computer is locked.
    fn get_active(&self) -> bool {
        let now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        now.locked
    }

    async fn lock(&self) -> fdo::Result<()> {
        ask(&self.messages, Asked::Lock).await
    }

    #[zbus(signal)]
    async fn active_changed(emitter: &SignalEmitter<'_>, active: bool) -> zbus::Result<()>;
}

fn caller<'h>(header: &'h Header<'_>) -> fdo::Result<&'h str> {
    header
        .sender()
        .map(|name| name.as_str())
        .ok_or_else(|| fdo::Error::Failed("Nobody asked.".into()))
}

/// Answers programs on `bus` from now on, unless another program does; what they hold is in what
/// this gives, and [`Message::Holds`] comes when it changed. Its thread is `watch`'s to run: it
/// hears who leaves the bus, until that is gone.
pub fn serve(
    bus: &Connection,
    now: &Arc<Mutex<Idle>>,
    messages: &Sender<Message>,
) -> zbus::Result<(Shared, impl FnOnce() + Send + 'static + use<>)> {
    let holds = Shared::default();
    // Before anybody is heard.
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        // Who has no new owner.
        .arg(2, "")?
        .build();
    let leaving = MessageIterator::for_match_rule(rule, bus, None)?;
    for path in PATHS {
        let answers = ScreenSaver {
            holds: holds.clone(),
            now: now.clone(),
            messages: messages.clone(),
        };
        bus.object_server().at(path, answers)?;
    }
    // Where another has it, it's ours once that one goes, or lets it be taken.
    let asked = bus.request_name_with_flags(NAME, RequestNameFlags::ReplaceExisting.into());
    match asked {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => {}
        Ok(_) | Err(zbus::Error::NameTaken) => eprintln!(
            "skyarch-idle: another program answers {NAME}: who asks it for a screen that stays on \
             isn't heard here until that one ends"
        ),
        Err(e) => return Err(e),
    }
    let (shared, messages) = (holds.clone(), messages.clone());
    let watch = move || {
        for message in leaving {
            let Ok(message) = message else { continue };
            let body = message.body();
            let Ok((name, _, _)) = body.deserialize::<(&str, &str, &str)>() else {
                continue;
            };
            if shared.lock().left(name) && messages.send(Message::Holds).is_err() {
                return;
            }
        }
        let _ = messages.send(Message::Gone("the session bus is gone".into()));
    };
    Ok((holds, watch))
}

/// Tells whoever wants to know that the computer was locked, or unlocked.
pub fn tell_locked(bus: &Connection, locked: bool) -> zbus::Result<()> {
    for path in PATHS {
        let emitter = SignalEmitter::new(bus.inner(), path)?;
        zbus::block_on(ScreenSaver::active_changed(&emitter, locked))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    use zbus::blocking::connection::Builder;

    use super::*;

    #[test]
    fn only_the_holder_ends_its_own() {
        let mut holds = Holds::default();
        let film = holds.add(":1.5", "Firefox", "video-playing").unwrap();
        let call = holds.add(":1.9", "Firefox", "").unwrap();
        assert!(film != 0 && call != film);
        assert!(!holds.release(":1.9", film) && !holds.release(":1.5", 7));
        assert_eq!(holds.holders().len(), 2);
        assert!(holds.release(":1.5", film) && !holds.release(":1.5", film));
        assert!(!holds.left(":1.5") && holds.left(":1.9"));
        assert_eq!(holds.holders(), []);
        // The numbers go round, but not onto one in use, nor to 0.
        holds.last = u32::MAX - 1;
        assert_eq!(holds.add(":1.2", "a", ""), Some(u32::MAX));
        assert_eq!(holds.add(":1.2", "a", ""), Some(1));
        holds.last = u32::MAX - 1;
        assert_eq!(holds.add(":1.2", "a", ""), Some(2));
    }

    #[test]
    fn the_person_ends_what_a_program_holds() {
        let mut holds = Holds::default();
        let first = holds.add(":1.5", "VLC", "Playing").unwrap();
        let second = holds.add(":1.5", "VLC", "Playing some media.").unwrap();
        holds.add(":1.6", "Slides", "Talking").unwrap();
        // One row for each program.
        let names: Vec<String> = holds.holders().into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["VLC", "Slides"]);
        holds.end(first);
        assert_eq!(holds.holders()[0].name, "Slides");
        assert_eq!(holds.holders().len(), 1);
        // The program doesn't notice, and may ask again.
        assert!(holds.release(":1.5", first) && holds.release(":1.5", second));
        holds.add(":1.5", "VLC", "Playing").unwrap();
        assert_eq!(holds.holders().len(), 2);
        holds.end(99);
        assert_eq!(holds.holders().len(), 2);
    }

    #[test]
    fn nobody_holds_too_much() {
        let mut holds = Holds::default();
        for _ in 0..MOST_OF_ONE {
            holds.add(":1.5", "app", "").unwrap();
        }
        assert_eq!(holds.add(":1.5", "app", ""), None);
        // An ended one counts until it's let go.
        holds.end(1);
        assert_eq!(holds.add(":1.5", "app", ""), None);
        for n in MOST_OF_ONE..MOST {
            holds.add(":1.5", &format!("other {n}"), "").unwrap();
        }
        assert_eq!(holds.add(":1.5", "one more", ""), None);
        assert!(holds.add(":1.6", "app", "").is_some());
    }

    #[test]
    fn a_programs_words_are_one_short_line() {
        assert_eq!(shown(" Fire\nfox\t", 60), "Fire fox");
        assert_eq!(shown("a\u{202e}b\u{200b}", 60), "ab");
        assert_eq!(shown(&"ä".repeat(60), 60), "ä".repeat(60));
        let cut = shown(&"ä".repeat(100_000), 60);
        assert_eq!(cut.chars().count(), 60);
        assert!(cut.ends_with('…'));
        let mut holds = Holds::default();
        holds.add(":1.5", " \n", "").unwrap();
        assert_eq!(holds.holders()[0].name, "a program without a name");
    }

    /// A session bus of the test's own.
    struct Bus(Child, String);
    impl Bus {
        fn new() -> Option<Bus> {
            let mut child = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdout(Stdio::piped())
                .spawn()
                .ok()?;
            let mut address = String::new();
            BufReader::new(child.stdout.take()?)
                .read_line(&mut address)
                .ok()?;
            Some(Bus(child, address.trim().to_owned()))
        }
        fn connect(&self) -> Connection {
            Builder::address(&*self.1).unwrap().build().unwrap()
        }
    }
    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn wait_for(heard: &Receiver<Message>, holds: &Shared, count: usize) {
        let until = Instant::now() + Duration::from_secs(20);
        while holds.lock().holders().len() != count {
            let left = until.saturating_duration_since(Instant::now());
            assert!(matches!(heard.recv_timeout(left), Ok(Message::Holds)));
        }
    }

    #[test]
    fn programs_are_heard_on_a_bus() {
        let Some(bus) = Bus::new() else {
            eprintln!("skipped: there is no dbus-daemon here");
            return;
        };
        let ours = bus.connect();
        let (messages, heard) = channel();
        let now = Arc::<Mutex<Idle>>::default();
        let (holds, watch) = serve(&ours, &now, &messages).unwrap();
        std::thread::spawn(watch);

        let call = |from: &Connection, path: &str, method: &str, body: &(&str, &str)| {
            from.call_method(Some(NAME), path, Some(NAME), method, body)
                .and_then(|reply| reply.body().deserialize::<u32>())
        };
        let release = |from: &Connection, cookie: u32| {
            from.call_method(Some(NAME), PATHS[0], Some(NAME), "UnInhibit", &(cookie,))
                .map(drop)
        };
        let (firefox, other) = (bus.connect(), bus.connect());
        let film = call(&firefox, PATHS[1], "Inhibit", &("firefox", "video-playing")).unwrap();
        wait_for(&heard, &holds, 1);
        // On either path the same; and only for the one who holds it.
        assert!(release(&other, film).is_err());
        assert_eq!(holds.lock().holders()[0].reason, "video-playing");
        release(&firefox, film).unwrap();
        wait_for(&heard, &holds, 0);

        // Whoever leaves holds nothing anymore.
        call(&firefox, PATHS[0], "Inhibit", &("firefox", "")).unwrap();
        call(&other, PATHS[0], "Inhibit", &("other", "")).unwrap();
        wait_for(&heard, &holds, 2);
        firefox.close().unwrap();
        wait_for(&heard, &holds, 1);
        assert_eq!(holds.lock().holders()[0].name, "other");

        // Locked or not; and there is no way to unlock.
        let active = || {
            let reply = other.call_method(Some(NAME), PATHS[0], Some(NAME), "GetActive", &());
            reply.unwrap().body().deserialize::<bool>().unwrap()
        };
        assert!(!active());
        now.lock().unwrap().locked = true;
        assert!(active());
        for method in ["SetActive", "SimulateUserActivity", "GetSessionIdleTime"] {
            let asked = other.call_method(Some(NAME), PATHS[0], Some(NAME), method, &(false,));
            assert!(asked.is_err(), "{method}");
        }

        // A second service goes on without the name, until the first ends.
        let second = bus.connect();
        let (seconds, watch) = serve(&second, &now, &messages).unwrap();
        std::thread::spawn(watch);
        call(&other, PATHS[0], "Inhibit", &("again", "")).unwrap();
        wait_for(&heard, &holds, 2);
        ours.close().unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while call(&other, PATHS[0], "Inhibit", &("still there", "")).is_err() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(seconds.lock().holders()[0].name, "still there");
    }
}
