//! An icon as its program describes it (`org.kde.StatusNotifierItem`), read and checked.

use std::fs::File;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_io::Timer;
use futures_lite::FutureExt;
use serde::de::DeserializeOwned;
use zbus::Connection;
use zbus::names::OwnedUniqueName;
use zbus::zvariant::{OwnedObjectPath, Type, as_value};

use crate::picture::{PNG, Picture, Pixmap};
use crate::words::{is_taken, plain, unmarked};

pub const ITEM: &str = "org.kde.StatusNotifierItem";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// How long a program may take to answer a person.
pub const SOON: Duration = Duration::from_secs(2);
/// How long it may take to say what its icon is. Nobody waits for that, and a program is often busy just
/// after its start: what comes late is still the icon, and asking again takes it as long again.
const PATIENT: Duration = Duration::from_secs(10);
/// How large an answer may be: with pixels, and without. Several sizes of a large icon fit in the first.
const PIXELS: usize = 8 * 1024 * 1024;
const WORDS: usize = 64 * 1024;
/// The longest name, text beside the icon, and tooltip, in characters.
const NAME: usize = 48;
const LABEL: usize = 12;
const TOOLTIP: usize = 160;
const ID: usize = 80;

/// Which icon: never the same for two, also when one goes and another comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub u64);

/// Where an icon is on the bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct At {
    pub bus: OwnedUniqueName,
    pub path: OwnedObjectPath,
}

/// An icon of a background app. All of it can be shown as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub key: Key,
    /// The same for the same app after a restart: its program and what it calls the icon.
    pub id: String,
    pub name: String,
    /// The program it is of, as the kernel has it; empty where it can't be told.
    pub program: String,
    /// A few letters that the app wants beside the icon.
    pub label: String,
    pub tooltip: String,
    pub status: Status,
    pub icon: Icon,
    /// A small one over its corner.
    pub overlay: Icon,
    pub has_menu: bool,
    /// Whether a click is for the menu too: there is nothing else to do with it.
    pub only_menu: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    /// The app itself says that there is nothing to see.
    Passive,
    #[default]
    Active,
    /// It wants the person to look.
    Attention,
}

/// An icon by its name, for an icon theme that has it, else as a picture. Both may be missing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Icon {
    pub name: Option<String>,
    pub picture: Option<Arc<Picture>>,
}

impl Icon {
    pub fn is_none(&self) -> bool {
        self.name.is_none() && self.picture.is_none()
    }
}

/// The program doesn't answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Silent;

/// What comes first: `work`, or the end of `time`.
pub async fn within<T>(time: Duration, work: impl Future<Output = T>) -> Result<T, Silent> {
    async { Ok(work.await) }
        .or(async {
            Timer::after(time).await;
            Err(Silent)
        })
        .await
}

/// A property of an icon; none if the program has none of that name and type, or it is too large.
async fn property<T: Type + DeserializeOwned>(
    bus: &Connection,
    at: &At,
    name: &str,
    most: usize,
) -> Result<Option<T>, Silent> {
    let body = (ITEM, name);
    let asked = bus.call_method(Some(&at.bus), &at.path, Some(PROPERTIES), "Get", &body);
    let Ok(answer) = within(PATIENT, asked).await? else {
        return Ok(None);
    };
    let body = answer.body();
    if body.len() > most {
        return Ok(None);
    }
    // Straight into its type: as a value of any type, each byte of a picture would take a hundred.
    let value = body.deserialize::<as_value::Deserialize<'_, T>>();
    Ok(value.ok().map(|value| value.0))
}

/// Where the menu of an icon is.
pub(crate) type MenuAt = Option<OwnedObjectPath>;

/// Reads an icon, and where its menu is; none where there is nothing to show. `files` is held while a file
/// is read for this program.
pub(crate) async fn read(
    bus: &Connection,
    at: &At,
    key: Key,
    program: &str,
    files: &Arc<AtomicBool>,
) -> Result<Option<(Item, MenuAt)>, Silent> {
    let text = async |name: &str| -> Result<String, Silent> {
        Ok(property(bus, at, name, WORDS).await?.unwrap_or_default())
    };
    let status = match text("Status").await?.as_str() {
        "Passive" => Status::Passive,
        "NeedsAttention" => Status::Attention,
        _ => Status::Active,
    };
    let own_id = plain(&text("Id").await?, ID).replace('/', "");
    let title = plain(&text("Title").await?, NAME);
    let folder = text("IconThemePath").await?;
    let icon = async |name: &str, pixmap: &str| -> Result<Icon, Silent> {
        let name = text(name).await?;
        let mut picture = file(&folder, &name, files).await;
        if picture.is_none() {
            let sizes: Option<Vec<Pixmap>> = property(bus, at, pixmap, PIXELS).await?;
            picture = sizes.and_then(|sizes| Picture::of_pixmaps(&sizes));
        }
        Ok(Icon {
            name: themed(&name),
            picture: picture.map(Arc::new),
        })
    };
    let mut shown = Icon::default();
    if status == Status::Attention {
        shown = icon("AttentionIconName", "AttentionIconPixmap").await?;
    }
    if shown.is_none() {
        shown = icon("IconName", "IconPixmap").await?;
    }
    let overlay = icon("OverlayIconName", "OverlayIconPixmap").await?;
    type Tooltip = (String, Vec<Pixmap>, String, String);
    let (_, _, about, more): Tooltip = property(bus, at, "ToolTip", PIXELS)
        .await?
        .unwrap_or_default();
    let label = plain(&text("XAyatanaLabel").await?, LABEL);
    let menu: MenuAt = property(bus, at, "Menu", WORDS)
        .await?
        .filter(|path: &OwnedObjectPath| !matches!(path.as_str(), "/" | "/NO_DBUSMENU"));
    let only_menu = property(bus, at, "ItemIsMenu", WORDS)
        .await?
        .unwrap_or(false);
    if own_id.is_empty() && title.is_empty() && shown.is_none() {
        return Ok(None);
    }
    let name = named(&title, &own_id, program);
    let item = Item {
        key,
        id: format!("{program}/{own_id}"),
        tooltip: hint(&about, &more, &name),
        name,
        program: program.to_owned(),
        label,
        status,
        icon: shown,
        overlay,
        has_menu: menu.is_some(),
        only_menu: only_menu && menu.is_some(),
    };
    Ok(Some((item, menu)))
}

/// What an icon is called: its title, else its ID, else its program; never what a part of skyarch is.
fn named(title: &str, id: &str, program: &str) -> String {
    [title, id, program]
        .into_iter()
        .find(|name| !name.is_empty() && !is_taken(name))
        .map_or_else(|| "Unnamed app".to_owned(), str::to_owned)
}

/// The tooltip after the name: nothing that says the name again, or one of skyarch's.
fn hint(about: &str, more: &str, name: &str) -> String {
    let (about, more) = (unmarked(about, TOOLTIP), unmarked(more, TOOLTIP));
    let parts = [about, more];
    let parts = parts
        .iter()
        .filter(|part| !part.is_empty() && !is_taken(part) && !part.eq_ignore_ascii_case(name));
    let parts: Vec<&str> = parts.map(String::as_str).collect();
    plain(&parts.join(": "), TOOLTIP)
}

/// A name for the desktop's icon theme; not a path, nor one of the icons built into skyarch.
pub(crate) fn themed(name: &str) -> Option<String> {
    const OURS: [&str; 5] = ["skyarch", "ai.skyarch", "lucide-", "agent-", "ui-"];
    let plain = !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|letter| letter.is_alphanumeric() || "-_.+ ".contains(letter));
    let lower = name.to_lowercase();
    (plain && !OURS.iter().any(|ours| lower.starts_with(ours))).then(|| name.to_owned())
}

/// The icon in a file of the app's own, if it has one: `name` may be its path, or be in `folder`. Only PNG.
async fn file(folder: &str, name: &str, reading: &Arc<AtomicBool>) -> Option<Picture> {
    let places = places(folder, name);
    // Its disk may hang as well as the program: one that does isn't asked for another.
    if places.is_empty() || reading.swap(true, Ordering::AcqRel) {
        return None;
    }
    let (sender, read) = async_channel::bounded(1);
    let reading = reading.clone();
    let thread = std::thread::Builder::new().name("tray icon".into());
    let started = thread.spawn(move || {
        let file = places.iter().find_map(|place| png_at(place));
        reading.store(false, Ordering::Release);
        let _ = sender.send_blocking(file.and_then(|file| Picture::of_png(&file)));
    });
    started.ok()?;
    within(SOON, read.recv()).await.ok()?.ok()?
}

fn places(folder: &str, name: &str) -> Vec<PathBuf> {
    const LONGEST: usize = 1024;
    if name.is_empty() || name.len() > LONGEST || folder.len() > LONGEST {
        return Vec::new();
    }
    if name.starts_with('/') {
        return vec![PathBuf::from(name)];
    }
    if !folder.starts_with('/') || name.contains('/') || name.contains('\0') {
        return Vec::new();
    }
    let folder = Path::new(folder);
    let file = match name.ends_with(".png") {
        true => name.to_owned(),
        false => format!("{name}.png"),
    };
    let mut places = vec![folder.join(&file)];
    for size in [64, 48, 128, 256, 32, 24, 22, 16] {
        for kind in ["apps", "status"] {
            let size = format!("{size}x{size}");
            places.push(folder.join("hicolor").join(size).join(kind).join(&file));
        }
    }
    places
}

/// What is in an ordinary file at `place` that begins as a PNG does.
fn png_at(place: &Path) -> Option<Vec<u8>> {
    // Opening a pipe would wait for its other end.
    let flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY;
    let file = File::options()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(place)
        .ok()?;
    let about = file.metadata().ok()?;
    if !about.is_file() || about.len() > PNG as u64 {
        return None;
    }
    let mut data = Vec::new();
    file.take(PNG as u64).read_to_end(&mut data).ok()?;
    data.starts_with(b"\x89PNG").then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::tests::png;

    #[test]
    fn an_icon_is_never_called_as_a_part_of_skyarch() {
        assert_eq!(named("Discord", "chrome_1", "Discord"), "Discord");
        assert_eq!(named("", "chrome_1", "Discord"), "chrome_1");
        assert_eq!(named("skyarch", "Network", "evil"), "evil");
        assert_eq!(named("Wi-Fi", "", ""), "Unnamed app");
        assert_eq!(hint("Discord", "<b>3 new</b>", "Discord"), "3 new");
        assert_eq!(hint("Syncing", "3 files", "Cloud"), "Syncing: 3 files");
        assert_eq!(hint("Battery", "", "evil"), "");
    }

    #[test]
    fn skyarchs_own_icons_are_not_for_others() {
        for name in [
            "lucide-wifi-symbolic",
            "skyarch",
            "Agent-codex",
            "ai.skyarch.Shell",
            "",
            "/x/y.png",
            "a/../b",
        ] {
            assert_eq!(themed(name), None, "{name}");
        }
        assert_eq!(themed("nm-signal-75").as_deref(), Some("nm-signal-75"));
        assert_eq!(themed(&"a".repeat(129)), None);
    }

    #[test]
    fn a_file_is_read_only_if_it_is_a_small_picture() {
        let folder = std::env::temp_dir().join(format!("skyarch-tray-{}", std::process::id()));
        let deep = folder.join("hicolor/22x22/status");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("busy.png"), png(1, 1, &[1, 2, 3, 255])).unwrap();
        std::fs::write(folder.join("words.png"), "a secret").unwrap();
        let theme = folder.to_str().unwrap();
        let reading = Arc::<AtomicBool>::default();
        let read = |name: &str| async_io::block_on(file(theme, name, &reading));
        assert_eq!(read("busy").unwrap().rgba, [1, 2, 3, 255]);
        let whole = deep.join("busy.png");
        assert!(read(whole.to_str().unwrap()).is_some());
        assert_eq!(read("words"), None);
        assert_eq!(read("../../etc/passwd"), None);
        assert_eq!(read("/dev/zero"), None);
        assert_eq!(read("none"), None);
        // One whose last file is still being read.
        reading.store(true, Ordering::Release);
        assert_eq!(read("busy"), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
