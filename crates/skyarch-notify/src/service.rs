//! `org.freedesktop.Notifications` on the bus. Each call is read and checked here; what shows is the [`Desk`](crate::Desk)'s.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use async_channel::{Receiver, Sender};
use skyarch_tray::{plain, program_of};
use zbus::blocking::connection::Builder;
use zbus::blocking::fdo::DBusProxy;
use zbus::fdo::RequestNameReply;
use zbus::message::Header;
use zbus::names::BusName;
use zbus::{Connection, interface};

use crate::hints::Hints;
use crate::pace::Pace;
use crate::picture::{of_file, of_pixels};
use crate::{
    BUTTON, BUTTONS, Body, Button, From, LINES, NAME, Note, OWN_IDS, Reply, TEXT, TITLE, Urgency,
    Why,
};

const BUS_NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// The longest word of a program's for a button, in bytes; one with a longer one is left out, as it is told back whole.
const KEY: usize = 1024;
/// How many actions are looked at.
const ACTIONS: usize = 12;
/// What hands on the notifications of programs in a sandbox, and names them rightly.
const PORTAL: &str = "xdg-desktop-portal";

/// What the bus tells.
#[derive(Debug)]
pub enum Heard {
    /// Notifications come here from now on.
    Serves,
    /// A new one, or another in the place of the one with its number.
    Came(Box<Note>),
    /// Its program took it back.
    Gone(u32),
    /// Their program has ended: nobody hears a button any more.
    Left(Vec<u32>),
}

#[derive(Debug)]
enum Job {
    Pressed(u32, String, Option<String>),
    Answered(u32, String),
    Closed(u32, Why),
}

/// The service, for as long as this is there.
#[derive(Debug, Clone)]
pub struct Service {
    jobs: Sender<Job>,
}

impl Service {
    /// Starts on the session bus; `to` hears what comes.
    pub fn start(to: Sender<Heard>) -> Service {
        Service::on(None, to)
    }

    /// The same on the bus at `address`.
    pub fn on(address: Option<String>, to: Sender<Heard>) -> Service {
        let (jobs, asked) = async_channel::unbounded();
        let thread = thread::Builder::new().name("notifications".into());
        let started = thread.spawn(move || {
            if let Err(e) = serve(address, to, &asked) {
                eprintln!("skyarch-notify: programs' notifications don't come here: {e}");
            }
        });
        if let Err(e) = started {
            eprintln!("skyarch-notify: programs' notifications don't come here: {e}");
        }
        Service { jobs }
    }

    /// The person pressed the button `key`. `token` lets the program put its window in front.
    pub fn pressed(&self, id: u32, key: &str, token: Option<String>) {
        self.tell(Job::Pressed(id, key.to_owned(), token));
    }

    pub fn answered(&self, id: u32, words: String) {
        self.tell(Job::Answered(id, words));
    }

    /// It is over for its program.
    pub fn closed(&self, id: u32, why: Why) {
        self.tell(Job::Closed(id, why));
    }

    fn tell(&self, job: Job) {
        let _ = self.jobs.try_send(job);
    }
}

fn serve(address: Option<String>, to: Sender<Heard>, asked: &Receiver<Job>) -> zbus::Result<()> {
    let open = Arc::new(Mutex::new(Open {
        // A program may still know numbers from before the shell was started again, and must not replace another's.
        last: started(),
        ..Open::default()
    }));
    let server = Server {
        to: to.clone(),
        open: open.clone(),
        pace: Mutex::new(Pace::new(Instant::now())),
    };
    let builder = match &address {
        Some(address) => Builder::address(address.as_str())?,
        None => Builder::session()?,
    };
    let bus = builder.serve_at(PATH, server)?.build()?;
    let names = DBusProxy::new(&bus)?;
    let left = names.receive_name_owner_changed_with_args(&[(2, "")])?;
    let mine = names.receive_name_acquired()?;
    // In the queue, so that it comes here when the program that has it ends. zbus's own way doesn't tell that.
    let (dbus, path) = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
    let wanted = (BUS_NAME, 0_u32);
    let reply = bus.call_method(Some(dbus), path, Some(dbus), "RequestName", &wanted)?;
    if reply.body().deserialize::<RequestNameReply>()? == RequestNameReply::PrimaryOwner {
        let _ = to.try_send(Heard::Serves);
    } else {
        eprintln!(
            "skyarch-notify: {} shows the notifications of programs; skyarch does once it ends",
            other(&names)
        );
        let to = to.clone();
        thread::Builder::new()
            .name("notifications' name".into())
            .spawn(move || {
                for name in mine {
                    if name.args().is_ok_and(|args| args.name() == BUS_NAME) {
                        eprintln!("skyarch-notify: programs' notifications come here now");
                        // Nobody takes it away again: that is allowed to none.
                        let _ = to.try_send(Heard::Serves);
                        return;
                    }
                }
            })
            .map_err(|e| zbus::Error::InputOutput(Arc::new(e)))?;
    }
    let gone = open.clone();
    thread::Builder::new()
        .name("notifiers".into())
        .spawn(move || {
            for signal in left {
                let Ok(args) = signal.args() else { continue };
                let ids = lock(&gone).left(args.name());
                if !ids.is_empty() && to.try_send(Heard::Left(ids)).is_err() {
                    return;
                }
            }
        })
        .map_err(|e| zbus::Error::InputOutput(Arc::new(e)))?;
    while let Ok(job) = asked.recv_blocking() {
        let done = zbus::block_on(tell(bus.inner(), &open, job));
        if let Err(e) = done {
            eprintln!("skyarch-notify: a program wasn't told what became of its notification: {e}");
        }
    }
    Ok(())
}

/// The program that has the name.
fn other(names: &DBusProxy<'_>) -> String {
    let pid = BusName::try_from(BUS_NAME)
        .ok()
        .and_then(|name| names.get_connection_unix_process_id(name).ok());
    match pid.map(program_of) {
        Some(program) if !program.is_empty() => program,
        _ => "another program".to_owned(),
    }
}

async fn tell(bus: &Connection, open: &Mutex<Open>, job: Job) -> zbus::Result<()> {
    match job {
        Job::Pressed(id, key, token) => {
            let Some(who) = lock(open).sender(id) else {
                return Ok(());
            };
            // First, so that it has it when it hears of the press.
            if let Some(token) = token {
                emit(bus, &who, "ActivationToken", &(id, token)).await?;
            }
            emit(bus, &who, "ActionInvoked", &(id, key)).await
        }
        Job::Answered(id, words) => {
            let Some(who) = lock(open).sender(id) else {
                return Ok(());
            };
            emit(bus, &who, "NotificationReplied", &(id, words)).await
        }
        Job::Closed(id, why) => {
            let Some(who) = lock(open).senders.remove(&id) else {
                return Ok(());
            };
            emit(bus, &who, "NotificationClosed", &(id, why as u32)).await
        }
    }
}

/// To the program `who` alone.
async fn emit<B>(bus: &Connection, who: &str, signal: &str, body: &B) -> zbus::Result<()>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    bus.emit_signal(Some(BusName::try_from(who)?), PATH, BUS_NAME, signal, body)
        .await
}

/// A number that is another at each start: the seconds of the clock, with room for 32 in each.
fn started() -> u32 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    (now.map_or(0, |now| now.as_secs()) * 32 % u64::from(OWN_IDS)) as u32
}

/// Those that weren't closed yet, and who sent each.
#[derive(Debug, Default)]
struct Open {
    senders: HashMap<u32, String>,
    last: u32,
    /// The programs of those that sent lately.
    programs: HashMap<String, String>,
}

impl Open {
    fn sender(&self, id: u32) -> Option<String> {
        self.senders.get(&id).cloned()
    }

    fn take_number(&mut self, replaces: u32) -> u32 {
        if (1..OWN_IDS).contains(&replaces) {
            return replaces;
        }
        loop {
            self.last = (self.last + 1) % OWN_IDS;
            if self.last == 0 {
                continue;
            }
            if !self.senders.contains_key(&self.last) {
                return self.last;
            }
        }
    }

    /// Those of a program that is gone from the bus.
    fn left(&mut self, name: &BusName<'_>) -> Vec<u32> {
        self.programs.remove(name.as_str());
        let of = self.senders.iter().filter(|(_, who)| *who == name.as_str());
        let ids: Vec<u32> = of.map(|(id, _)| *id).collect();
        for id in &ids {
            self.senders.remove(id);
        }
        ids
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.Notifications.Error")]
enum Refused {
    #[zbus(error)]
    ZBus(zbus::Error),
    ExcessNotificationGeneration(String),
}

struct Server {
    to: Sender<Heard>,
    open: Arc<Mutex<Open>>,
    pace: Mutex<Pace>,
}

impl Server {
    /// The program of `sender`; none if it is gone already.
    async fn program(&self, bus: &Connection, sender: &str) -> Option<String> {
        if let Some(known) = lock(&self.open).programs.get(sender) {
            return Some(known.clone());
        }
        let names = zbus::fdo::DBusProxy::new(bus).await.ok()?;
        let name = BusName::try_from(sender).ok()?;
        let pid = names.get_connection_unix_process_id(name).await.ok()?;
        let program = program_of(pid);
        let mut open = lock(&self.open);
        open.programs.insert(sender.to_owned(), program.clone());
        Some(program)
    }
}

#[interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)] // The specification's.
    async fn notify(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: Hints,
        expire_timeout: i32,
    ) -> Result<u32, Refused> {
        let sender = header.sender().map(ToString::to_string).unwrap_or_default();
        if !lock(&self.pace).takes(&sender, Instant::now()) {
            let why = "Too many notifications in a short time";
            return Err(Refused::ExcessNotificationGeneration(why.into()));
        }
        let program = self.program(bus, &sender).await;
        let there = program.is_some();
        let from = from(&program.unwrap_or_default(), &hints.entry, &app_name);
        let mut note = read(
            from,
            &app_icon,
            &summary,
            &body,
            &actions,
            hints,
            expire_timeout,
        );
        {
            let mut open = lock(&self.open);
            note.id = open.take_number(replaces_id);
            if there {
                open.senders.insert(note.id, sender);
            } else {
                note.left();
            }
        }
        let id = note.id;
        let _ = self.to.try_send(Heard::Came(Box::new(note)));
        Ok(id)
    }

    async fn close_notification(
        &self,
        #[zbus(connection)] bus: &Connection,
        id: u32,
    ) -> zbus::fdo::Result<()> {
        let Some(who) = lock(&self.open).senders.remove(&id) else {
            let why = "There is no such notification";
            return Err(zbus::fdo::Error::InvalidArgs(why.into()));
        };
        let _ = self.to.try_send(Heard::Gone(id));
        emit(
            bus,
            &who,
            "NotificationClosed",
            &(id, Why::TakenBack as u32),
        )
        .await?;
        Ok(())
    }

    /// No sounds, no pictures in the text and none that move.
    fn get_capabilities(&self) -> Vec<&'static str> {
        vec![
            "actions",
            "body",
            "body-hyperlinks",
            "body-markup",
            "icon-static",
            "inline-reply",
            "persistence",
        ]
    }

    fn get_server_information(&self) -> (&'static str, &'static str, &'static str, &'static str) {
        ("skyarch", "skyarch", env!("CARGO_PKG_VERSION"), "1.3")
    }
}

impl Note {
    /// Nobody hears of it any more.
    pub fn left(&mut self) {
        self.default = None;
        self.buttons.clear();
        self.reply = None;
    }
}

/// Whether a program that calls itself this would pass for skyarch.
pub fn is_ours(name: &str) -> bool {
    let bare: String = name.chars().filter(|c| c.is_alphanumeric()).collect();
    bare.to_lowercase().contains("skyarch")
}

/// Who `program` is, which says it is `entry` and `name`.
fn from(program: &str, entry: &str, name: &str) -> From {
    let program = if is_ours(program) { "" } else { program };
    let entry = entry.strip_suffix(".desktop").unwrap_or(entry);
    let named = !entry.is_empty() && entry.len() <= 200 && !entry.contains('/') && !is_ours(entry);
    let portal = program.starts_with(PORTAL);
    // The ID of an app in a Flatpak is what the kernel knows of it.
    let sandboxed = !portal && program.split('.').count() > 2;
    From {
        entry: match (sandboxed, named) {
            (true, _) => program.to_owned(),
            (false, true) => entry.to_owned(),
            (false, false) => String::new(),
        },
        program: match portal {
            true => String::new(),
            false => program.to_owned(),
        },
        // One in a sandbox is known by its ID, whatever it says.
        name: match sandboxed || is_ours(name) {
            true => String::new(),
            false => plain(name, NAME),
        },
        own: false,
    }
}

/// A notification of what was sent, without its number.
fn read(
    from: From,
    icon: &str,
    title: &str,
    body: &str,
    actions: &[String],
    hints: Hints,
    expires: i32,
) -> Note {
    let is_file = |name: &str| name.starts_with('/') || name.starts_with("file://");
    let named = [hints.image_path.as_str(), icon];
    let picture = hints.image.as_ref().and_then(of_pixels);
    let picture = picture.or_else(|| {
        let mut files = named.iter().filter(|name| is_file(name));
        files.find_map(|file| of_file(file))
    });
    let icon = named
        .into_iter()
        .find(|name| !name.is_empty() && name.len() <= 200 && !name.contains('/'));
    let (mut default, mut buttons, mut reply) = (None, Vec::new(), None);
    for [key, label] in actions.as_chunks::<2>().0.iter().take(ACTIONS) {
        let label = plain(label, BUTTON);
        match key.as_str() {
            "default" => default = Some(key.clone()),
            "inline-reply" => {
                let label = match label.is_empty() {
                    true => plain(&hints.reply_label, BUTTON),
                    false => label,
                };
                reply = Some(Reply {
                    label: match label.is_empty() {
                        true => "Reply".to_owned(),
                        false => label,
                    },
                    hint: plain(&hints.reply_hint, NAME),
                });
            }
            _ if key.len() <= KEY && !label.is_empty() && buttons.len() < BUTTONS => {
                buttons.push(Button {
                    key: key.clone(),
                    label,
                });
            }
            _ => (),
        }
    }
    Note {
        id: 0,
        from,
        title: plain(title, TITLE),
        body: Body::read(body, TEXT, LINES),
        picture,
        icon: icon.map(ToOwned::to_owned),
        default,
        buttons,
        reply,
        urgency: match hints.urgency {
            Some(0) => Urgency::Low,
            Some(2) => Urgency::Critical,
            _ => Urgency::Normal,
        },
        expires: u32::try_from(expires).ok(),
        resident: hints.resident,
        transient: hints.transient,
        value: hints.value.map(|value| value.clamp(0, 100) as u8),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_what_the_kernel_says_before_what_it_says() {
        let who = from("org.example.Chat", "org.example.Bank", "Bank");
        assert_eq!(
            (who.entry.as_str(), who.key().as_str()),
            ("org.example.Chat", "org.example.Chat")
        );
        assert_eq!(who.name, "");
        // A portal names the one that it speaks for.
        let who = from("xdg-desktop-portal-gtk", "org.example.Chat", "");
        assert_eq!(
            (who.entry.as_str(), who.program.as_str()),
            ("org.example.Chat", "")
        );
        assert_eq!(
            from("thunderbird", "thunderbird.desktop", "").entry,
            "thunderbird"
        );
        assert_eq!(from("python", "../../x", "x").entry, "");
        // Nobody is skyarch.
        let who = from("evil", "ai.skyarch.Shell", "Sky arch approval");
        assert_eq!(
            (who.entry.as_str(), who.name.as_str(), who.key().as_str()),
            ("", "", "evil: ")
        );
    }

    #[test]
    fn numbers_are_never_given_twice() {
        let mut open = Open {
            last: OWN_IDS - 1,
            ..Open::default()
        };
        open.senders.insert(1, ":1.1".into());
        assert_eq!(open.take_number(0), 2, "never 0");
        assert_eq!(open.take_number(7), 7);
        // One of skyarch's own can't be replaced.
        assert_eq!(open.take_number(OWN_IDS), 3);
    }
}
