//! Pictures of the screen for other applications: the desktop portal's Screenshot backend
//! (`bus/pictures.rs`), as `xdg-desktop-portal-hyprland` runs `grim` for them, which may not
//! capture.
//!
//! Each picture and each colour is asked of the person, by the shell (its `picture.rs`), whatever
//! the portal remembers of the application: they give the whole screen, an area they draw, or
//! nothing. It is taken once they answered and the question is off the screen, so it shows what
//! they saw as they agreed, but for skyarch's own chats and cards: those are covered, as in the
//! agents' pictures (`own.rs`). An application asks through the portal, so what runs in an agent's
//! terminal looks the same as any other. The agent has no part in it and doesn't see it.
//!
//! On a locked screen nobody is asked, nothing is answered but a no, and no picture is taken: the
//! questions wait, and are asked once it is unlocked, or withdrawn after [`UNSEEN`].
//!
//! After a no the same application is refused without asking for a moment, and for longer after
//! some in a row ([`Noes`]).

use std::collections::HashMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use skyarch_hypr::{Instance, Monitor};
use skyarch_wayland::{Frame, Layout, Session};

use crate::away::Locked;
use crate::chats::Chats;
use crate::desktop::Error;
use crate::numbers;
use crate::own::{self, Area, Covers, Own};

/// The layers of the shell's question, and of drawing the area or picking the colour.
const QUESTION: &str = "skyarch-picture";
/// How long the question may take to go once it is answered, and other cards of skyarch's that
/// close or move.
const GONE_WITHIN: Duration = Duration::from_secs(3);
/// How long a monitor may take to give its picture: one that is off gives none.
const FRAME_WITHIN: Duration = Duration::from_secs(3);
/// How many may wait for an answer: past that, applications are refused.
const MAX_WAITING: usize = 8;
/// How long a question waits on a locked screen. A program that asks on a timer would fill all the places
/// overnight, and the person would come back to that many cards.
const UNSEEN: Duration = Duration::from_secs(600);
/// How long a picture's file is kept for the application to read it.
const KEPT: Duration = Duration::from_secs(600);
/// How a picture's file is called: before the time, and after.
const FILE: (&str, &str) = ("Screenshot-", ".png");
/// How long an application is refused after a no.
const REFUSED_FOR: Duration = Duration::from_secs(10);
/// How many noes in a row have it refused for longer, and for how long.
const MANY: u32 = 3;
const REFUSED_LONGER: Duration = Duration::from_secs(300);
/// Noes are in a row when the application asks again within this of when it may.
const ROW: Duration = Duration::from_secs(300);
/// The longest name of an application, in characters.
const MAX_NAME: usize = 60;

/// What an application asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Picture,
    /// The colour of one place.
    Colour,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Picture => "picture",
            Kind::Colour => "colour",
        }
    }
}

/// What the person gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Given {
    /// Every monitor.
    Everything,
    /// This much of the layout; of a colour the pixel there.
    Part(Area),
    Nothing,
}

impl Given {
    /// From the shell's answer to a question of `kind`: `everything`, `area` or `point` with where
    /// that is in the layout, or `nothing`.
    pub fn read(kind: Kind, given: &str, [x, y, width, height]: [i32; 4]) -> Option<Given> {
        // Far more than any layout, and no sum of them overflows.
        let fits = |n: i32| (-1_000_000..=1_000_000).contains(&n);
        let place = fits(x) && fits(y) && fits(width) && fits(height);
        match (kind, given) {
            (_, "nothing") => Some(Given::Nothing),
            (Kind::Picture, "everything") => Some(Given::Everything),
            (Kind::Picture, "area") if place && width > 0 && height > 0 => {
                Some(Given::Part(Area::new([x, y], [width, height])))
            }
            (Kind::Colour, "point") if place => Some(Given::Part(Area::new([x, y], [1, 1]))),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Given::Everything => "everything",
            Given::Part(_) => "part",
            Given::Nothing => "nothing",
        }
    }
}

/// How a question ended, without a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The person said no.
    Declined,
    /// The application no longer wants it, or the daemon stops.
    Withdrawn,
    /// The person said no to this application a moment ago, or to what it asked before this.
    TooSoon,
    /// Too many wait already.
    TooMany,
    /// It waited on a locked screen for too long.
    Unseen,
    /// It couldn't be taken: why.
    Failed(String),
}

impl Refused {
    /// The portal's response: 1 is the person's no, also one that still holds, 2 anything else.
    pub fn response(&self) -> u32 {
        match self {
            Refused::Declined | Refused::TooSoon => 1,
            Refused::Withdrawn | Refused::TooMany | Refused::Unseen | Refused::Failed(_) => 2,
        }
    }
}

/// What the portal calls a request by, and whether it withdrew it.
#[derive(Debug, Clone, Default)]
pub struct Handle {
    path: String,
    withdrawn: Arc<AtomicBool>,
}

impl Handle {
    pub fn new(path: &str) -> Handle {
        Handle {
            path: path.to_owned(),
            withdrawn: Arc::default(),
        }
    }

    fn is_withdrawn(&self) -> bool {
        self.withdrawn.load(Ordering::SeqCst)
    }
}

/// A question for the person.
#[derive(Debug)]
struct Waiting {
    id: u32,
    handle: String,
    kind: Kind,
    asker: Asker,
    /// Where the answer goes; taken by the first.
    answer: Option<Sender<Given>>,
}

/// The application that asks, as the portal has it from the application itself: a program that
/// isn't sandboxed can say it is another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    /// Its ID; empty for all that the portal doesn't know.
    pub id: String,
    /// Its name, or its ID if it isn't installed.
    pub name: String,
}

/// What the person said no to lately, by the application's ID.
#[derive(Debug, Default)]
struct Noes(HashMap<String, No>);

#[derive(Debug)]
struct No {
    in_a_row: u32,
    until: Instant,
}

impl Noes {
    /// The person said no to `asker` at `now`.
    fn add(&mut self, asker: &str, now: Instant) {
        self.0.retain(|_, no| no.until + ROW > now);
        let before = self.0.get(asker).map_or(0, |no| no.in_a_row);
        let in_a_row = before.saturating_add(1);
        let refused = if in_a_row < MANY {
            REFUSED_FOR
        } else {
            REFUSED_LONGER
        };
        let until = now + refused;
        self.0.insert(asker.to_owned(), No { in_a_row, until });
    }

    /// The person said yes to `asker`.
    fn forget(&mut self, asker: &str) {
        self.0.remove(asker);
    }

    /// Whether `asker` is refused at `now` without asking.
    fn hold(&self, asker: &str, now: Instant) -> bool {
        self.0.get(asker).is_some_and(|no| no.until > now)
    }
}

/// Something to tell of each change: the questions, oldest first, as a JSON list.
pub type Tell = Box<dyn Fn(String) + Send + Sync>;

#[derive(Default)]
struct Shared {
    waiting: Mutex<Vec<Waiting>>,
    /// Locked after `waiting`, never before.
    noes: Mutex<Noes>,
    tell: Mutex<Option<Tell>>,
    locked: Locked,
    /// [`UNSEEN`], but in tests.
    unseen: Duration,
}

/// The questions that wait: a handle, which clones share.
#[derive(Clone)]
pub struct Pictures(Arc<Shared>);

impl std::fmt::Debug for Pictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Pictures").field(&*self.waiting()).finish()
    }
}

impl Pictures {
    /// Asks only while the screen isn't `locked`.
    pub fn new(locked: Locked) -> Pictures {
        Pictures::waiting_for(locked, UNSEEN)
    }

    fn waiting_for(locked: Locked, unseen: Duration) -> Pictures {
        Pictures(Arc::new(Shared {
            locked,
            unseen,
            ..Shared::default()
        }))
    }

    /// Has each change told.
    pub fn tell(&self, tell: Tell) {
        *self.0.tell.lock().unwrap_or_else(|e| e.into_inner()) = Some(tell);
    }

    /// Tells of the questions anew each time the screen is locked or unlocked, on a thread of its own.
    pub fn follow_lock(&self) -> std::io::Result<()> {
        let (pictures, changes) = (self.clone(), self.0.locked.changes());
        let follow = move || {
            for _ in changes {
                pictures.changed();
            }
        };
        thread::Builder::new()
            .name("pictures".into())
            .spawn(follow)?;
        Ok(())
    }

    /// Asks the person for what `asker` wants, and has `take` do it once they agree. The question
    /// stays listed until that is done, so that the next one isn't in the picture. Blocks for as
    /// long as they take. What they gave comes back too, for the log.
    pub fn ask<T>(
        &self,
        handle: &Handle,
        kind: Kind,
        asker: &Asker,
        take: impl FnOnce(Option<Area>) -> Result<T, Error>,
    ) -> (&'static str, Result<T, Refused>) {
        let (listed, answered) = match self.list(&handle.path, kind, asker) {
            Ok(listed) => listed,
            Err(refused) => return ("nothing", Err(refused)),
        };
        // It may have been withdrawn before it was listed.
        let given = match handle.is_withdrawn() {
            true => None,
            false => match self.wait(&answered) {
                Ok(given) => given,
                Err(refused) => return ("nothing", Err(refused)),
            },
        };
        let Some(given) = given else {
            let refused = match handle.is_withdrawn() {
                true => Refused::Withdrawn,
                // It went with the no to another of the same application.
                false => Refused::TooSoon,
            };
            return ("nothing", Err(refused));
        };
        let part = match given {
            Given::Nothing => return (given.name(), Err(Refused::Declined)),
            Given::Everything => None,
            Given::Part(area) => Some(area),
        };
        let taken = take(part).map_err(|e| Refused::Failed(e.to_string()));
        // Withdrawn while it was taken: nobody gets it.
        let taken = match handle.is_withdrawn() {
            true => Err(Refused::Withdrawn),
            false => taken,
        };
        drop(listed);
        (given.name(), taken)
    }

    /// Waits for the person's answer, or for the question to go: `None`.
    fn wait(&self, answered: &Receiver<Given>) -> Result<Option<Given>, Refused> {
        let asked = Instant::now();
        loop {
            // Not locked, it may be from any moment on: this looks again before that is too long ago.
            let unseen =
                (self.0.locked.since()).map_or(Duration::ZERO, |at| at.max(asked).elapsed());
            let Some(left) = self.0.unseen.checked_sub(unseen).filter(|l| !l.is_zero()) else {
                return Err(Refused::Unseen);
            };
            match answered.recv_timeout(left) {
                Ok(given) => return Ok(Some(given)),
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn list(
        &self,
        handle: &str,
        kind: Kind,
        asker: &Asker,
    ) -> Result<(Listed<'_>, Receiver<Given>), Refused> {
        let (answer, answered) = mpsc::channel();
        let id = {
            let mut waiting = self.waiting();
            if self.noes().hold(&asker.id, Instant::now()) {
                return Err(Refused::TooSoon);
            }
            if waiting.len() >= MAX_WAITING {
                return Err(Refused::TooMany);
            }
            // A question left over from a daemon that stopped answers none of this one's.
            let id = numbers::next();
            waiting.push(Waiting {
                id,
                handle: handle.to_owned(),
                kind,
                asker: asker.clone(),
                answer: Some(answer),
            });
            id
        };
        self.changed();
        Ok((Listed { pictures: self, id }, answered))
    }

    /// The person's answer to the question `id`: whether it was taken. `given` and `place` are as
    /// [`Given::read`] has them. A no is one to all that the same application waits for. Only that is taken on
    /// a locked screen and in the moment after, as nobody can have read the question.
    pub fn answer(&self, id: u32, given: &str, place: [i32; 4]) -> Result<(), String> {
        let mut waiting = self.waiting();
        let question = waiting
            .iter_mut()
            .find(|w| w.id == id && w.answer.is_some())
            .ok_or_else(|| format!("no question {id} is waiting"))?;
        let given = Given::read(question.kind, given, place)
            .ok_or_else(|| format!("no answer to this question: {given:?}"))?;
        if given != Given::Nothing {
            self.0.locked.may_approve(Instant::now())?;
        }
        let answer = question.answer.take().expect("it is waiting");
        let asker = question.asker.id.clone();
        if given == Given::Nothing {
            self.noes().add(&asker, Instant::now());
            // Their answers go with them, which ends the waiting. The shell hears it with the end
            // of this one.
            waiting.retain(|w| w.id == id || w.asker.id != asker || w.answer.is_none());
        } else {
            self.noes().forget(&asker);
        }
        answer
            .send(given)
            .map_err(|_| format!("no question {id} is waiting"))
    }

    /// The portal withdraws the question it calls `handle`. Blocks while the shell is told.
    pub fn withdraw(&self, handle: &Handle) {
        handle.withdrawn.store(true, Ordering::SeqCst);
        self.waiting().retain(|w| w.handle != handle.path);
        self.changed();
    }

    fn waiting(&self) -> MutexGuard<'_, Vec<Waiting>> {
        self.0.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn noes(&self) -> MutexGuard<'_, Noes> {
        self.0.noes.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self) {
        // Held while it is told, so that an older list is never told last.
        let tell = self.0.tell.lock().unwrap_or_else(|e| e.into_inner());
        let shown = self.0.locked.refuses(false).is_ok();
        let list: Vec<Value> = self
            .waiting()
            .iter()
            .filter(|_| shown)
            .map(|w| json!({ "id": w.id, "kind": w.kind.name(), "app": said(&w.asker.name) }))
            .collect();
        if let Some(tell) = &*tell {
            tell(json!(list).to_string());
        }
    }
}

/// A question listed, until this goes.
struct Listed<'p> {
    pictures: &'p Pictures,
    id: u32,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.pictures.waiting().retain(|w| w.id != self.id);
        self.pictures.changed();
    }
}

/// An application's name as the question has it: one line, not too long.
fn said(app: &str) -> String {
    let plain: String = app
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    plain.trim().chars().take(MAX_NAME).collect()
}

/// A picture as packed RGB rows, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// One monitor's picture, and where in the layout that is.
struct Shot {
    area: Area,
    picture: Picture,
}

/// Takes the pictures, and knows what isn't to be in them.
#[derive(Clone)]
pub struct Camera {
    pub hyprland: Instance,
    /// Where skyarch's own chats and cards are.
    pub own: Arc<Own>,
    pub chats: Arc<Chats>,
    pub locked: Locked,
}

impl Camera {
    /// Takes the picture of `part` of the layout, or of all of it, once the shell's question is
    /// gone. The pointer isn't in it, and skyarch's chats and cards are covered.
    pub fn take(&self, part: Option<Area>) -> Result<Picture, Error> {
        self.in_sight()?;
        let monitors: Vec<_> = self
            .hyprland
            .monitors()?
            .into_iter()
            .filter(|m| !m.disabled)
            .collect();
        let all = monitors
            .iter()
            .map(Area::of)
            .reduce(Area::with)
            .ok_or("Hyprland has no monitors")?;
        let part = match part {
            Some(part) => part.cut(all).ok_or("that is on no monitor")?,
            None => all,
        };
        self.clear(part)?;
        let display = self
            .hyprland
            .wayland_display()
            .ok_or("Hyprland's lock file names no Wayland display")?;
        // It only looks: no key is pressed over this connection.
        let mut session = Session::connect(Some(display), Layout::from_keys([]))?;
        let mut shots = Vec::new();
        for monitor in monitors.iter().filter(|m| Area::of(m).meets(part)) {
            let mut capture = session.capture(&monitor.name, false)?;
            let taken = Instant::now();
            // One that is off gives none, and is black in the picture.
            let Some(mut frame) = session.next_frame(&mut capture, Some(taken + FRAME_WITHIN))?
            else {
                continue;
            };
            // Hyprland gives every picture upright.
            if frame.transformed {
                return Err(format!("the picture of {} came turned", monitor.name).into());
            }
            // It may have been locked since the answer, and the picture show that, or what is behind it.
            self.in_sight()?;
            self.cover(&mut frame, monitor, taken)?;
            shots.push(Shot {
                area: Area::of(monitor),
                picture: Picture {
                    width: frame.width,
                    height: frame.height,
                    rgb: frame.rgb(),
                },
            });
        }
        compose(&shots, part).ok_or_else(|| "no monitor gave a picture".into())
    }

    /// Refuses on a locked screen, also when only Hyprland knows that yet, or doesn't say.
    fn in_sight(&self) -> Result<(), Error> {
        match self.locked.since().is_some() || self.hyprland.locked()? {
            true => Err("the screen was locked".into()),
            false => Ok(()),
        }
    }

    /// Waits until nothing of the shell's question is drawn any more, and nothing of a card of
    /// skyarch's that closed or moved: it would be covered where nothing is.
    fn clear(&self, part: Area) -> Result<(), Error> {
        let end = Instant::now() + GONE_WITHIN;
        loop {
            self.in_sight()?;
            let now = Instant::now();
            let layout = self.own.look(&self.hyprland)?;
            let covers = self.own.covers(now);
            let asks = layout.layers.iter().any(|l| l.namespace == QUESTION);
            if !asks && covers.unsure.is_none() && !leaves(&covers, part) {
                return Ok(());
            }
            if now >= end {
                return match (asks, covers.unsure) {
                    (true, _) => Err("the question is still on the screen".into()),
                    (false, Some(_)) => Err(UNSURE.into()),
                    // It is covered.
                    (false, None) => Ok(()),
                };
            }
            thread::sleep(Duration::from_millis(40));
        }
    }

    /// Covers skyarch's chats and cards in `frame`, the picture of `monitor` asked for at `taken`,
    /// and the bar while it has the words of a request.
    fn cover(&self, frame: &mut Frame, monitor: &Monitor, taken: Instant) -> Result<(), Error> {
        // What came up before the picture was taken is there now, or was noted as it closed.
        let layout = self.own.look(&self.hyprland)?;
        let place = |m: &Monitor| (Area::of(m), m.transform);
        let now = layout.monitors.iter().find(|m| m.name == monitor.name);
        if now.map(place) != Some(place(monitor)) {
            return Err("the monitors changed meanwhile".into());
        }
        let covers = self.own.covers(taken);
        if covers.unsure.is_some() {
            return Err(UNSURE.into());
        }
        let bars = self
            .chats
            .others(None, taken.elapsed() + own::FADE)
            .then(|| own::bars(&layout));
        paint(frame, monitor, &covers, bars.into_iter().flatten());
        Ok(())
    }
}

/// Why no picture is taken while [`Covers::unsure`] says that a chat may be anywhere.
const UNSURE: &str = "it can't be told right now where skyarch's own chats are";

/// Whether something in `part` is still on its way out or elsewhere, beside what is covered anyway.
fn leaves(covers: &Covers, part: Area) -> bool {
    let lately = covers.lately.iter().filter_map(|(area, _)| area.cut(part));
    lately
        .into_iter()
        .any(|area| !covers.now.iter().any(|(_, now)| area.within(*now)))
}

/// Covers what `covers` tells and the `bars` in `frame`, a picture of `monitor`.
fn paint(frame: &mut Frame, monitor: &Monitor, covers: &Covers, bars: impl Iterator<Item = Area>) {
    let now = covers.now.iter().map(|(_, area)| *area);
    let lately = covers.lately.iter().map(|(area, _)| *area);
    let (width, height) = (frame.width, frame.height);
    for area in now.chain(lately).chain(bars) {
        if let Some(area) = area.pixels(monitor, width, height) {
            frame.cover(area, own::COVER);
        }
    }
}

/// `part` of the layout from the monitors' pictures, in the pixels of the finest one it is on.
/// What no monitor shows is black. `None` when it is on none.
fn compose(shots: &[Shot], part: Area) -> Option<Picture> {
    let [left, top] = part.at();
    let [across, down] = part.size();
    let scale = shots
        .iter()
        .filter(|s| s.area.meets(part))
        .map(|s| f64::from(s.picture.width) / f64::from(s.area.size()[0].max(1)))
        .reduce(f64::max)?;
    let pixels = |length: i32| ((f64::from(length) * scale).round() as u32).max(1);
    let (width, height) = (pixels(across), pixels(down));
    let mut rgb = vec![0; width as usize * height as usize * 3];
    for Shot { area, picture } in shots {
        // Which of the monitor's pixels each column and row shows, by its middle.
        let from =
            |start: i32, to: u32, begins: i32, length: i32, has: u32| -> Vec<Option<usize>> {
                (0..to)
                    .map(|i| {
                        let at =
                            f64::from(start) + (f64::from(i) + 0.5) / scale - f64::from(begins);
                        let pixel = (at * f64::from(has) / f64::from(length.max(1))).floor();
                        (pixel >= 0.0 && pixel < f64::from(has)).then_some(pixel as usize)
                    })
                    .collect()
            };
        let columns = from(left, width, area.at()[0], area.size()[0], picture.width);
        let rows = from(top, height, area.at()[1], area.size()[1], picture.height);
        for (y, row) in rows.iter().enumerate() {
            let Some(row) = row else { continue };
            for (x, column) in columns.iter().enumerate() {
                let Some(column) = column else { continue };
                let to = (y * width as usize + x) * 3;
                let at = (row * picture.width as usize + column) * 3;
                rgb[to..to + 3].copy_from_slice(&picture.rgb[at..at + 3]);
            }
        }
    }
    Some(Picture { width, height, rgb })
}

impl Picture {
    /// The colour in its middle: red, green and blue from 0 to 1.
    pub fn colour(&self) -> (f64, f64, f64) {
        let (x, y) = (self.width as usize / 2, self.height as usize / 2);
        let at = (y * self.width as usize + x) * 3;
        let part = |i: usize| f64::from(self.rgb[at + i]) / 255.0;
        (part(0), part(1), part(2))
    }

    /// Writes it as a PNG into `folder`, which only the user can read, and says where.
    pub fn write(&self, folder: &Path) -> Result<PathBuf, Error> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let path = folder.join(format!("{}{}{}", FILE.0, now.as_nanos(), FILE.1));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let mut file = BufWriter::new(file);
        let mut encoder = png::Encoder::new(&mut file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder.write_header()?.write_image_data(&self.rgb)?;
        file.flush()?;
        Ok(path)
    }
}

/// Where the pictures are kept until the applications read them: in memory, for this login only.
pub fn folder() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(runtime).join("skyarch").join("pictures"))
}

/// Deletes the picture at `path` once the application had time to read it. One that still reads the
/// open file goes on.
pub fn forget_later(path: PathBuf) {
    thread::spawn(move || {
        thread::sleep(KEPT);
        let _ = fs::remove_file(path);
    });
}

/// Deletes the pictures in `folder`, left by a daemon that stopped before it did.
pub fn clear(folder: &Path) {
    for file in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name();
        let ours = (name.to_str()).is_some_and(|n| n.starts_with(FILE.0) && n.ends_with(FILE.1));
        if ours {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// The `file://` URI of `path`.
pub fn uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri += &format!("%{byte:02X}");
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(pictures: &Pictures) -> Vec<(u32, Kind)> {
        pictures.waiting().iter().map(|w| (w.id, w.kind)).collect()
    }

    fn asker(id: &str, name: &str) -> Asker {
        Asker {
            id: id.into(),
            name: name.into(),
        }
    }

    type Asked = thread::JoinHandle<(&'static str, Result<Option<Area>, Refused>)>;

    /// Asks in a thread, and waits until it is listed.
    fn asking(pictures: &Pictures, handle: &Handle, kind: Kind) -> (u32, Asked) {
        asking_for(pictures, handle, kind, "firefox")
    }

    fn asking_for(pictures: &Pictures, handle: &Handle, kind: Kind, app: &str) -> (u32, Asked) {
        let before = listed(pictures).len();
        let (own, handle) = (pictures.clone(), handle.clone());
        let app = asker(app, "Firefox");
        let asked = thread::spawn(move || own.ask(&handle, kind, &app, Ok));
        while listed(pictures).len() == before {
            thread::sleep(Duration::from_millis(1));
        }
        (listed(pictures).last().unwrap().0, asked)
    }

    #[test]
    fn nothing_is_taken_without_a_yes() {
        let pictures = Pictures::new(Locked::default());
        let handle = Handle::new("/handle/1");
        let (id, asked) = asking(&pictures, &handle, Kind::Picture);
        // Not an answer to it, or to this one.
        assert!(pictures.answer(id + 1, "everything", [0; 4]).is_err());
        assert!(pictures.answer(id, "point", [3, 4, 0, 0]).is_err());
        assert!(pictures.answer(id, "area", [3, 4, 0, 5]).is_err());
        assert!(pictures.answer(id, "area", [i32::MAX, 4, 5, 5]).is_err());
        assert!(!asked.is_finished());
        pictures.answer(id, "nothing", [0; 4]).unwrap();
        assert_eq!(asked.join().unwrap(), ("nothing", Err(Refused::Declined)));
        assert!(listed(&pictures).is_empty());
        assert!(pictures.answer(id, "everything", [0; 4]).is_err());

        let (id, asked) = asking_for(&pictures, &handle, Kind::Picture, "gimp");
        pictures.answer(id, "area", [3, 4, 50, 60]).unwrap();
        let area = Area::new([3, 4], [50, 60]);
        assert_eq!(asked.join().unwrap(), ("part", Ok(Some(area))));

        let (_, asked) = asking_for(&pictures, &handle, Kind::Colour, "gimp");
        pictures.withdraw(&handle);
        assert_eq!(asked.join().unwrap(), ("nothing", Err(Refused::Withdrawn)));
        assert_eq!(Refused::Declined.response(), 1);
        // Withdrawn before it was listed.
        let late = pictures.ask(&handle, Kind::Picture, &asker("", ""), |_| Ok(()));
        assert_eq!(late, ("nothing", Err(Refused::Withdrawn)));
    }

    #[test]
    fn nobody_is_asked_on_a_locked_screen() {
        let locked = Locked::default();
        let pictures = Pictures::new(locked.clone());
        let (told, heard) = mpsc::channel();
        pictures.tell(Box::new(move |list| {
            let list: Vec<Value> = serde_json::from_str(&list).unwrap();
            let _ = told.send(list.len());
        }));
        pictures.follow_lock().unwrap();
        let handle = Handle::new("/handle/6");
        let (id, asked) = asking(&pictures, &handle, Kind::Picture);
        assert_eq!(heard.recv(), Ok(1));
        let begun = Instant::now();
        locked.is(true, begun);
        assert_eq!(heard.recv(), Ok(0));
        let why = pictures.answer(id, "everything", [0; 4]).unwrap_err();
        assert!(why.contains("the screen is locked"), "{why}");
        // One that comes meanwhile waits too.
        let (other, more) = asking_for(&pictures, &handle, Kind::Picture, "gimp");
        assert_eq!(heard.recv(), Ok(0));
        locked.is(false, begun);
        assert_eq!(heard.recv(), Ok(2));
        // Nobody can have read it yet, unless they say no.
        pictures.answer(other, "nothing", [0; 4]).unwrap();
        assert_eq!(more.join().unwrap().1, Err(Refused::Declined));
        while let Err(why) = pictures.answer(id, "everything", [0; 4]) {
            assert!(why.contains("a moment ago"), "{why}");
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(asked.join().unwrap(), ("everything", Ok(None)));
    }

    #[test]
    fn a_question_nobody_sees_is_given_up() {
        let locked = Locked::default();
        let unseen = Duration::from_millis(400);
        let pictures = Pictures::waiting_for(locked.clone(), unseen);
        let handle = Handle::new("/handle/7");
        // As long as the screen isn't locked they wait.
        let (_, first) = asking(&pictures, &handle, Kind::Picture);
        let (_, second) = asking_for(&pictures, &handle, Kind::Colour, "gimp");
        thread::sleep(unseen * 2);
        assert_eq!(listed(&pictures).len(), 2);
        let begun = Instant::now();
        locked.is(true, begun);
        for asked in [first, second] {
            assert_eq!(asked.join().unwrap(), ("nothing", Err(Refused::Unseen)));
        }
        assert!(begun.elapsed() >= unseen);
        assert!(listed(&pictures).is_empty());
        // One that comes on the locked screen has its own time.
        let begun = Instant::now();
        let (_, late) = asking(&pictures, &handle, Kind::Picture);
        assert_eq!(late.join().unwrap().1, Err(Refused::Unseen));
        assert!(begun.elapsed() >= unseen);
        assert_eq!(Refused::Unseen.response(), 2);
    }

    #[test]
    fn no_picture_is_taken_of_a_locked_screen() {
        let dir = tempfile::tempdir().unwrap();
        let camera = Camera {
            // Nothing answers there.
            hyprland: Instance::at(dir.path().to_owned()),
            own: Arc::default(),
            chats: Arc::default(),
            locked: Locked::default(),
        };
        // Then it may be locked.
        assert!(camera.in_sight().is_err());
        camera.locked.is(true, Instant::now());
        let refused = camera.take(None).unwrap_err();
        assert_eq!(refused.to_string(), "the screen was locked");
    }

    #[test]
    fn one_is_listed_until_it_is_taken_and_answered_once() {
        let pictures = Pictures::new(Locked::default());
        let (told, heard) = mpsc::channel();
        pictures.tell(Box::new(move |list| {
            let _ = told.send(list);
        }));
        let (begins, begun) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let handle = Handle::new("/handle/2");
        let (own, called) = (pictures.clone(), handle.clone());
        let asked = thread::spawn(move || {
            own.ask(
                &called,
                Kind::Picture,
                &asker("firefox", "Fire\nfox"),
                |_| {
                    begins.send(()).unwrap();
                    wait.recv().unwrap();
                    Ok(())
                },
            )
        });
        let list: Value = serde_json::from_str(&heard.recv().unwrap()).unwrap();
        let id = list[0]["id"].as_u64().unwrap() as u32;
        assert_eq!(
            list,
            json!([{ "id": id, "kind": "picture", "app": "Fire fox" }])
        );
        pictures.answer(id, "everything", [0; 4]).unwrap();
        assert!(pictures.answer(id, "everything", [0; 4]).is_err());
        assert_eq!(listed(&pictures).len(), 1);
        // The application gives up while it is taken, not before: it doesn't get it.
        begun.recv().unwrap();
        pictures.withdraw(&handle);
        go.send(()).unwrap();
        assert_eq!(
            asked.join().unwrap(),
            ("everything", Err(Refused::Withdrawn))
        );
    }

    #[test]
    fn an_application_cant_fill_the_screen_with_questions() {
        let pictures = Pictures::new(Locked::default());
        let handle = Handle::new("/handle/3");
        let asked: Vec<_> = (0..MAX_WAITING)
            .map(|_| asking(&pictures, &handle, Kind::Picture).1)
            .collect();
        let more = pictures.ask(&handle, Kind::Picture, &asker("", ""), |_| Ok(()));
        assert_eq!(more, ("nothing", Err(Refused::TooMany)));
        pictures.withdraw(&handle);
        for asked in asked {
            assert_eq!(asked.join().unwrap().1, Err(Refused::Withdrawn));
        }
    }

    #[test]
    fn after_a_no_the_same_application_waits_before_it_asks_again() {
        let pictures = Pictures::new(Locked::default());
        let handle = Handle::new("/handle/4");
        let (first, one) = asking(&pictures, &handle, Kind::Picture);
        let (_, two) = asking(&pictures, &handle, Kind::Colour);
        let (other, three) = asking_for(&pictures, &handle, Kind::Picture, "gimp");
        pictures.answer(first, "nothing", [0; 4]).unwrap();
        assert_eq!(one.join().unwrap().1, Err(Refused::Declined));
        assert_eq!(two.join().unwrap().1, Err(Refused::TooSoon));
        // Nobody is asked, and another application isn't concerned.
        let again = pictures.ask(&handle, Kind::Colour, &asker("firefox", ""), |_| Ok(()));
        assert_eq!(again, ("nothing", Err(Refused::TooSoon)));
        assert_eq!(Refused::TooSoon.response(), 1);
        pictures.answer(other, "everything", [0; 4]).unwrap();
        assert_eq!(three.join().unwrap(), ("everything", Ok(None)));
        assert!(listed(&pictures).is_empty());
    }

    #[test]
    fn noes_in_a_row_hold_for_longer() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut noes = Noes::default();
        noes.add("app", at(0));
        assert!(noes.hold("app", at(9)) && !noes.hold("app", at(10)) && !noes.hold("", at(0)));
        noes.add("app", at(20));
        assert!(!noes.hold("app", at(30)));
        noes.add("app", at(40));
        assert!(noes.hold("app", at(339)) && !noes.hold("app", at(340)));
        noes.add("app", at(350));
        assert!(noes.hold("app", at(649)));
        // A yes ends the row, and so does a while without asking.
        noes.forget("app");
        noes.add("app", at(700));
        assert!(!noes.hold("app", at(710)));
        noes.add("app", at(711));
        noes.add("app", at(1100));
        assert!(!noes.hold("app", at(1110)));
    }

    #[test]
    fn a_picture_shows_nothing_of_skyarchs_chats() {
        let monitor: Monitor = serde_json::from_value(json!({
            "id": 0, "name": "DP-1", "description": "", "width": 40, "height": 20,
            "refreshRate": 60.0, "x": 100, "y": 0, "scale": 1.0, "transform": 0,
            "focused": true, "disabled": false,
            "activeWorkspace": { "id": 1, "name": "1" },
            "specialWorkspace": { "id": 0, "name": "" },
        }))
        .unwrap();
        let until = Instant::now();
        let covers = Covers {
            now: vec![(None, Area::new([102, 5], [4, 4]))],
            lately: vec![(Area::new([120, 10], [5, 5]), until)],
            unsure: None,
        };
        let mut frame = Frame::from_rgb(40, 20, &[1; 40 * 20 * 3]);
        let bar = Area::new([100, 0], [40, 2]);
        paint(&mut frame, &monitor, &covers, [bar].into_iter());
        let rgb = frame.rgb();
        let at = |x: usize, y: usize| rgb[(y * 40 + x) * 3];
        let grey = own::COVER[0];
        assert_eq!([at(3, 6), at(22, 12), at(30, 1)], [grey; 3]);
        assert_eq!([at(10, 6), at(22, 6), at(30, 5)], [1; 3]);

        // Waited for where it isn't covered anyway, and is in the picture.
        assert!(leaves(&covers, Area::new([100, 0], [40, 20])));
        assert!(!leaves(&covers, Area::new([100, 0], [10, 20])));
        let grown = Covers {
            now: vec![(None, Area::new([118, 8], [10, 10]))],
            ..covers
        };
        assert!(!leaves(&grown, Area::new([100, 0], [40, 20])));
    }

    fn shot(
        at: [i32; 2],
        size: [i32; 2],
        pixels: [u32; 2],
        colour: impl Fn(u32, u32) -> u8,
    ) -> Shot {
        let [width, height] = pixels;
        let rgb = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| [colour(x, y); 3])
            .collect();
        Shot {
            area: Area::new(at, size),
            picture: Picture { width, height, rgb },
        }
    }

    #[test]
    fn an_area_across_monitors_is_put_together_in_the_finer_ones_pixels() {
        // 4 × 2 at scale 1, and beside it 2 × 2 in the layout with twice the pixels.
        let shots = [
            shot([0, 0], [4, 2], [4, 2], |x, y| (10 * y + x) as u8),
            shot([4, 0], [2, 2], [4, 4], |x, y| (100 + 10 * y + x) as u8),
        ];
        let grey = |picture: &Picture| -> Vec<u8> {
            picture
                .rgb
                .as_chunks::<3>()
                .0
                .iter()
                .map(|p| p[0])
                .collect()
        };
        // Within one monitor its own pixels, exactly.
        let own = compose(&shots, Area::new([1, 0], [2, 2])).unwrap();
        assert_eq!((own.width, own.height), (2, 2));
        assert_eq!(grey(&own), [1, 2, 11, 12]);
        let both = compose(&shots, Area::new([3, 0], [2, 1])).unwrap();
        assert_eq!((both.width, both.height), (4, 2));
        assert_eq!(grey(&both), [3, 3, 100, 101, 3, 3, 110, 111]);
        assert_eq!(compose(&shots, Area::new([9, 9], [1, 1])), None);
        // Below a lower monitor there is nothing.
        let gap = compose(&shots[..1], Area::new([0, 1], [1, 2])).unwrap();
        assert_eq!(grey(&gap), [10, 0]);
        let point = compose(&shots, Area::new([5, 1], [1, 1])).unwrap();
        assert_eq!(point.colour().0, f64::from(133_u8) / 255.0);
    }

    #[test]
    fn a_picture_is_only_the_users_to_read() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("skyarch-pictures-{}", std::process::id()));
        let picture = shot([0, 0], [2, 1], [2, 1], |x, _| x as u8).picture;
        let path = picture.write(&folder).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&folder), mode(&path)), (0o700, 0o600));
        let mut read = png::Decoder::new(std::io::BufReader::new(fs::File::open(&path).unwrap()))
            .read_info()
            .unwrap();
        let mut rgb = vec![0; read.output_buffer_size().unwrap()];
        read.next_frame(&mut rgb).unwrap();
        assert_eq!(rgb, picture.rgb);
        // One left behind goes at the next start, and nothing else does.
        fs::write(folder.join("notes.png"), "").unwrap();
        clear(&folder);
        assert!(!path.exists() && folder.join("notes.png").exists());
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(
            uri(Path::new("/run/user/1000/a b#1.png")),
            "file:///run/user/1000/a%20b%231.png"
        );
    }
}
