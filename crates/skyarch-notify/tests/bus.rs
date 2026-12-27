//! The service on a bus of its own, with programs that send to it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use async_channel::Receiver;
use skyarch_notify::{Heard, Note, Service, Urgency, Why};
use zbus::blocking::{Connection, MessageIterator, connection::Builder};
use zbus::zvariant::Value;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// Longer than anything here takes, unless it hangs.
const HANGS: Duration = Duration::from_secs(20);

struct Bus(Child, String);

impl Bus {
    /// None where there is no dbus-daemon, which only a run that must be complete minds.
    fn new() -> Option<Bus> {
        let child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            let needed = std::env::var_os("SKYARCH_TEST_DBUS").is_some();
            assert!(!needed, "this test needs dbus-daemon");
            eprintln!("skipped: there is no dbus-daemon here");
            return None;
        };
        let mut address = String::new();
        BufReader::new(child.stdout.take()?)
            .read_line(&mut address)
            .ok()?;
        Some(Bus(child, address.trim().to_owned()))
    }

    fn serve(&self) -> (Service, Heards) {
        let (to, heard) = async_channel::unbounded();
        let service = Service::on(Some(self.1.clone()), to);
        let heard = Heards(heard);
        assert!(matches!(heard.next(), Heard::Serves));
        (service, heard)
    }

    fn program(&self) -> Program {
        let bus = Builder::address(self.1.as_str()).unwrap().build().unwrap();
        Program(bus)
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Heards(Receiver<Heard>);

impl Heards {
    #[track_caller]
    fn next(&self) -> Heard {
        let since = Instant::now();
        loop {
            if let Ok(heard) = self.0.try_recv() {
                return heard;
            }
            assert!(since.elapsed() < HANGS, "nothing came");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[track_caller]
    fn note(&self) -> Note {
        match self.next() {
            Heard::Came(note) => *note,
            other => panic!("{other:?}"),
        }
    }
}

struct Program(Connection);

impl Program {
    fn send(
        &self,
        replaces: u32,
        text: &str,
        actions: &[&str],
        hints: &[(&str, Value<'_>)],
        expires: i32,
    ) -> zbus::Result<u32> {
        let hints: HashMap<&str, &Value<'_>> =
            hints.iter().map(|(name, value)| (*name, value)).collect();
        let body = (
            "Mail",
            replaces,
            "mail-unread",
            "Nora",
            text,
            actions,
            hints,
            expires,
        );
        let sent = self
            .0
            .call_method(Some(NAME), PATH, Some(NAME), "Notify", &body)?;
        sent.body().deserialize()
    }

    /// What this program hears of its notifications.
    fn hears(&self) -> MessageIterator {
        MessageIterator::from(&self.0)
    }
}

/// The next signal called `member`, and what it says.
fn signal(from: &mut MessageIterator, member: &str) -> zbus::Message {
    let is = |message: &zbus::Message| {
        message
            .header()
            .member()
            .is_some_and(|m| m.as_str() == member)
    };
    from.map(Result::unwrap).find(is).unwrap()
}

#[test]
fn a_program_sends_and_hears_what_became_of_it() {
    let Some(bus) = Bus::new() else { return };
    let (service, heard) = bus.serve();
    let program = bus.program();
    let mut hears = program.hears();
    let actions = [
        "default",
        "Open",
        "archive",
        "Archive",
        "inline-reply",
        "Reply",
        "odd",
    ];
    let id = program
        .send(
            0,
            "<b>Dinner</b> on Friday?",
            &actions,
            &[("urgency", 2_u8.into())],
            -1,
        )
        .unwrap();
    assert_ne!(id, 0);
    let note = heard.note();
    assert_eq!(
        (note.id, note.title.as_str(), note.urgency),
        (id, "Nora", Urgency::Critical)
    );
    assert_eq!(note.body.markup, "<b>Dinner</b> on Friday?");
    assert_eq!(note.default.as_deref(), Some("default"));
    assert_eq!(note.buttons.len(), 1);
    assert_eq!(note.buttons[0].label, "Archive");
    assert_eq!(note.reply.unwrap().label, "Reply");
    assert_eq!(
        (note.expires, note.icon.as_deref()),
        (None, Some("mail-unread"))
    );
    assert!(!note.from.program.is_empty(), "the kernel knows this test");

    // Another in its place keeps its number.
    assert_eq!(program.send(id, "At 7", &[], &[], 0).unwrap(), id);
    assert_eq!(heard.note().expires, Some(0));
    assert_ne!(program.send(0, "Another", &[], &[], 0).unwrap(), id);
    heard.note();

    service.pressed(id, "archive", Some("token".into()));
    let token: (u32, String) = signal(&mut hears, "ActivationToken")
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(token, (id, "token".into()));
    let pressed: (u32, String) = signal(&mut hears, "ActionInvoked")
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(pressed, (id, "archive".into()));
    service.answered(id, "Yes, gladly".into());
    let said: (u32, String) = signal(&mut hears, "NotificationReplied")
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(said, (id, "Yes, gladly".into()));
    service.closed(id, Why::Dismissed);
    let closed: (u32, u32) = signal(&mut hears, "NotificationClosed")
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(closed, (id, 2));
}

#[test]
fn a_program_takes_one_back_and_only_once() {
    let Some(bus) = Bus::new() else { return };
    let (_service, heard) = bus.serve();
    let program = bus.program();
    let mut hears = program.hears();
    let id = program.send(0, "x", &[], &[], -1).unwrap();
    heard.note();
    let take = || {
        program
            .0
            .call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &id)
    };
    take().unwrap();
    assert!(matches!(heard.next(), Heard::Gone(gone) if gone == id));
    let closed: (u32, u32) = signal(&mut hears, "NotificationClosed")
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(closed, (id, 3));
    assert!(take().is_err(), "it isn't there any more");
}

#[test]
fn what_becomes_of_one_is_told_to_its_program_alone() {
    let Some(bus) = Bus::new() else { return };
    let (service, heard) = bus.serve();
    let (program, other) = (bus.program(), bus.program());
    let rule = zbus::MatchRule::builder().interface(NAME).unwrap().build();
    let mut listens = MessageIterator::for_match_rule(rule, &other.0, None).unwrap();
    let mut hears = program.hears();
    let id = program
        .send(0, "x", &["inline-reply", ""], &[], -1)
        .unwrap();
    heard.note();
    service.answered(id, "a secret".into());
    service.closed(id, Why::Dismissed);
    signal(&mut hears, "NotificationClosed");
    // One that everybody hears, so that there is an end.
    program
        .0
        .emit_signal(None::<&str>, PATH, NAME, "Ends", &())
        .unwrap();
    let first = listens.next().unwrap().unwrap();
    assert_eq!(first.header().member().unwrap().as_str(), "Ends");
}

#[test]
fn a_program_that_ends_leaves_its_words() {
    let Some(bus) = Bus::new() else { return };
    let (_service, heard) = bus.serve();
    let program = bus.program();
    let id = program.send(0, "x", &["a", "A"], &[], -1).unwrap();
    heard.note();
    drop(program);
    assert!(matches!(heard.next(), Heard::Left(ids) if ids == [id]));
}

#[test]
fn pictures_come_as_pixels_and_too_many_notifications_are_refused() {
    let Some(bus) = Bus::new() else { return };
    let (_service, heard) = bus.serve();
    let program = bus.program();
    let pixels = |bytes: usize| Value::from((2, 2, 8, true, 8, 4, vec![200_u8; bytes]));
    program
        .send(0, "x", &[], &[("image-data", pixels(16))], -1)
        .unwrap();
    assert_eq!(heard.note().picture.unwrap().width, 2);
    program
        .send(0, "x", &[], &[("image-data", pixels(15))], -1)
        .unwrap();
    assert!(heard.note().picture.is_none());
    let refused = (0..200).find_map(|_| program.send(0, "x", &[], &[], -1).err());
    let refused = refused.expect("there is an end").to_string();
    assert!(
        refused.contains("ExcessNotificationGeneration"),
        "{refused}"
    );
    // Others still can.
    assert!(bus.program().send(0, "x", &[], &[], -1).is_ok());
}

#[test]
fn it_says_what_it_can_and_leaves_the_name_to_who_has_it() {
    let Some(bus) = Bus::new() else { return };
    let (_service, _heard) = bus.serve();
    let program = bus.program();
    let ask = |what: &str| {
        program
            .0
            .call_method(Some(NAME), PATH, Some(NAME), what, &())
            .unwrap()
    };
    let can: Vec<String> = ask("GetCapabilities").body().deserialize().unwrap();
    for one in [
        "actions",
        "body",
        "body-markup",
        "body-hyperlinks",
        "persistence",
        "inline-reply",
    ] {
        assert!(can.iter().any(|can| can == one), "{one}");
    }
    assert!(!can.iter().any(|can| can == "sound" || can == "body-images"));
    let about: (String, String, String, String) =
        ask("GetServerInformation").body().deserialize().unwrap();
    assert_eq!((about.0.as_str(), about.3.as_str()), ("skyarch", "1.3"));

    // Another waits, and doesn't try again and again.
    let (to, second) = async_channel::unbounded();
    let _second = Service::on(Some(bus.1.clone()), to);
    std::thread::sleep(Duration::from_millis(300));
    assert!(second.is_empty() && !second.is_closed());
}

#[test]
fn it_waits_for_the_name_until_the_other_program_ends() {
    let Some(bus) = Bus::new() else { return };
    let other = bus.program();
    other.0.request_name(NAME).unwrap();
    let (to, heard) = async_channel::unbounded();
    let _service = Service::on(Some(bus.1.clone()), to);
    let heard = Heards(heard);
    std::thread::sleep(Duration::from_millis(300));
    assert!(heard.0.is_empty());
    drop(other);
    assert!(matches!(heard.next(), Heard::Serves));
    bus.program().send(0, "x", &[], &[], -1).unwrap();
    heard.note();
}
