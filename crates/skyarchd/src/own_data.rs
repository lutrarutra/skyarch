//! What an app keeps in the person's home that isn't Flatpak's: nobody keeps a list of that.
//!
//! By custom each app has a folder of its own in `~/.config`, `~/.local/share` and the like, called
//! by its ID or its package's name. Those are found here, and nothing else is: not one that has only
//! a similar name. That is a guess, and the person is told so, with the places by name. One that
//! another program could have too stays where it is. And nothing is deleted: what is to go is moved
//! to the trash ([`crate::trash`]), from where it can be put back. pacman and the service with root's
//! rights never touch a home; this daemon does it as the person.

use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use skyarch_software::installed::mounted_in;

use crate::trash::Trash;

/// Names that programs share, or that the session lives from, whatever a package is called: among
/// them what serves other programs their data, and what runs games and programs made by others and
/// keeps their saves; and `code`, whose package has its folder elsewhere, while `Code` is another
/// program's.
const SHARED: &[&str] = &[
    "akonadi",
    "alkimia",
    "applications",
    "autostart",
    "backgrounds",
    "baloo",
    "bash",
    "cache",
    "code",
    "color-schemes",
    "config",
    "containers",
    "dbus-1",
    "dconf",
    "desktop-directories",
    "dosbox",
    "electron",
    "environment.d",
    "evolution",
    "fcitx",
    "fcitx5",
    "fish",
    "flatpak",
    "fontconfig",
    "fonts",
    "git",
    "glib-2.0",
    "gnome-shell",
    "gnupg",
    "goa-1.0",
    "godot",
    "gstreamer-1.0",
    "gtk-2.0",
    "gtk-3.0",
    "gtk-4.0",
    "gvfs-metadata",
    "hypr",
    "ibus",
    "icons",
    "ipython",
    "java",
    "jupyter",
    "keyrings",
    "kwalletd",
    "libvirt",
    "local",
    "love",
    "lutris",
    "lv2",
    "mime",
    "mono",
    "mozilla",
    "npm",
    "pipewire",
    "pki",
    "playonlinux",
    "plasma",
    "prismlauncher",
    "pulse",
    "purple",
    "python",
    "qtproject",
    "renpy",
    "retroarch",
    "scummvm",
    "solarus",
    "sounds",
    "ssh",
    "steam",
    "sword",
    "systemd",
    "telepathy",
    "texmf",
    "themes",
    "trash",
    "unity3d",
    "uwsm",
    "var",
    "vst",
    "vst3",
    "vulkan",
    "wine",
    "wineprefixes",
    "winetricks",
    "wireplumber",
    "xdg-desktop-portal",
    "xfce4",
    "zsh",
];

/// Where apps have their folders.
#[derive(Debug, Clone, Default)]
pub struct Home {
    home: PathBuf,
    each: Vec<PathBuf>,
    trash: Trash,
}

/// Why something with the app's name is left where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stays {
    /// It leads elsewhere, or another file system is in it.
    Linked,
    /// Another program could have its data there.
    Shared,
}

/// A folder or file that has the app's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    path: PathBuf,
    /// As people write it: `~/.config/krita`.
    pub shown: String,
    pub size: u64,
    /// Which one it is on the disk, so that none that took its place is moved.
    is: (u64, u64),
    /// Whether it is left alone in any case.
    pub stays: Option<Stays>,
}

impl Home {
    pub fn here() -> Home {
        let path = |name: &str| {
            let path = std::env::var_os(name).map(PathBuf::from);
            path.filter(|p| p.is_absolute())
        };
        let Some(home) = path("HOME") else {
            return Home::default();
        };
        let or = |name: &str, usual: &str| path(name).unwrap_or_else(|| home.join(usual));
        let data = or("XDG_DATA_HOME", ".local/share");
        let trash = Trash::at(data.join("Trash"));
        let each = vec![
            or("XDG_CONFIG_HOME", ".config"),
            data,
            or("XDG_STATE_HOME", ".local/state"),
            or("XDG_CACHE_HOME", ".cache"),
        ];
        Home { home, each, trash }
    }

    #[cfg(test)]
    pub fn at(home: &Path) -> Home {
        Home {
            home: home.to_owned(),
            each: [".config", ".local/share", ".local/state", ".cache"]
                .iter()
                .map(|each| home.join(each))
                .collect(),
            trash: Trash::at(home.join(".local/share/Trash")),
        }
    }

    pub fn trash(&self) -> &Trash {
        &self.trash
    }

    /// What the app `id` of `package` keeps, as far as its name tells. `others` are the names of the
    /// other apps and packages that are installed, in small letters.
    pub fn of(&self, id: &str, package: &str, others: &HashSet<String>) -> Vec<Place> {
        let (id, package) = (id.to_lowercase(), package.to_lowercase());
        let own = |name: &str| {
            let name = name.to_lowercase();
            // skyarch's own is what the person has of it, whatever is removed.
            !name.starts_with("skyarch") && (name == id || name == package)
        };
        // KDE's apps and some others have their settings in a file.
        let settings = |name: &str| {
            let app = name.strip_suffix("rc").or(name.strip_suffix(".conf"));
            app.is_some_and(own)
        };
        let mut places = Vec::new();
        for each in &self.each {
            places.extend(self.within(each, |name, is| {
                (!is.is_dir() && settings(name)) || (!is.is_file() && own(name))
            }));
        }
        places.extend(self.within(&self.home, |name, is| {
            !is.is_file() && name.strip_prefix('.').is_some_and(own)
        }));
        let called = |place: &Place| {
            let name = place.path.file_name().unwrap_or_default();
            name.to_string_lossy().to_lowercase()
        };
        // Two that differ only in capitals: one of them is likely another program's.
        let mut seen = HashSet::new();
        let twice: HashSet<(PathBuf, String)> = places
            .iter()
            .map(|p| (p.path.with_file_name(""), called(p)))
            .filter(|at| !seen.insert(at.clone()))
            .collect();
        for place in places.iter_mut().filter(|p| p.stays.is_none()) {
            let name = called(place);
            let app = name.strip_prefix('.').unwrap_or(&name);
            let app = app
                .strip_suffix("rc")
                .or(app.strip_suffix(".conf"))
                .filter(|app| *app == id || *app == package)
                .unwrap_or(app);
            if SHARED.contains(&app)
                || others.contains(app)
                || twice.contains(&(place.path.with_file_name(""), name.clone()))
            {
                place.stays = Some(Stays::Shared);
            }
        }
        places
    }

    fn within(&self, dir: &Path, own: impl Fn(&str, &Metadata) -> bool) -> Vec<Place> {
        let mut places: Vec<Place> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let is = entry.metadata().ok()?;
                own(entry.file_name().to_str()?, &is).then_some(())?;
                let path = entry.path();
                let shown = match path.strip_prefix(&self.home) {
                    Ok(rest) => format!("~/{}", rest.display()),
                    Err(_) => path.display().to_string(),
                };
                let size = size(&path, &is, is.dev()).filter(|_| mounted_in(&path).is_empty());
                Some(Place {
                    path,
                    shown,
                    stays: size.is_none().then_some(Stays::Linked),
                    size: size.unwrap_or(0),
                    is: (is.dev(), is.ino()),
                })
            })
            .collect();
        places.sort_by(|a, b| a.shown.cmp(&b.shown));
        places
    }
}

/// How much is in it; `None` for a link, or where another file system is in it.
fn size(path: &Path, is: &Metadata, disk: u64) -> Option<u64> {
    if is.is_symlink() || is.dev() != disk {
        return None;
    }
    if !is.is_dir() {
        return Some(is.len());
    }
    let mut sum = 0;
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        let Ok(is) = entry.metadata() else { continue };
        // A link in it goes, and what it leads to stays.
        if !is.is_symlink() {
            sum += size(&entry.path(), &is, disk)?;
        }
    }
    Some(sum)
}

impl Place {
    /// Whether it is still there, whole or in part.
    pub fn is_there(&self) -> bool {
        self.path.symlink_metadata().is_ok()
    }

    /// Moves it to the trash, unless another took its place.
    fn trash(&self, trash: &Trash) -> io::Result<()> {
        let is = self.path.symlink_metadata()?;
        if (is.dev(), is.ino()) != self.is {
            return Err(io::Error::other("it is another one now"));
        }
        // It would move along, and be deleted with the trash.
        if !mounted_in(&self.path).is_empty() {
            return Err(io::Error::other("another file system is mounted in it"));
        }
        trash.take(&self.path)
    }
}

/// Moves the places that were approved to the trash, until that is `stopped`. What can't be moved
/// stays, and is still there to be told: it is never deleted instead.
pub fn put_away(places: &[Place], trash: &Trash, stopped: &dyn Fn() -> bool) {
    for place in places.iter().filter(|place| place.stays.is_none()) {
        if stopped() {
            return;
        }
        if let Err(e) = place.trash(trash) {
            eprintln!("skyarchd: {} isn't in the trash: {e}", place.shown);
        }
    }
}

/// The places by name, one after the other.
pub fn listed<'a>(places: impl IntoIterator<Item = &'a Place>) -> String {
    let shown: Vec<&str> = places.into_iter().map(|p| p.shown.as_str()).collect();
    shown.join(", ")
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A home of a test's own, which goes with it.
    #[derive(Debug)]
    pub struct Made(pub PathBuf);

    impl Drop for Made {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// One with these files, each of 1000 bytes.
    pub fn home(files: &[&str]) -> Made {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("skyarch-home-{}-{next}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for file in files {
            let file = dir.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, [0; 1000]).unwrap();
        }
        Made(dir)
    }

    fn found(home: &Made, id: &str, package: &str) -> Vec<String> {
        let places = Home::at(&home.0).of(id, package, &HashSet::new());
        places.into_iter().map(|p| p.shown).collect()
    }

    #[test]
    fn an_apps_own_places_are_found_by_its_name_alone() {
        let home = home(&[
            ".config/kritarc",
            ".config/krita-other/x",
            ".config/krita.conf.d/x",
            ".config/org.kde.krita/x",
            ".local/share/krita/brushes/one",
            ".local/share/krita/two",
            ".cache/Krita/x",
            ".krita/x",
            "krita/picture.kra",
            ".config/okularrc",
            ".config/systemd/user/x",
            ".config/skyarch/settings.json",
            ".ssh/id",
        ]);
        assert_eq!(
            found(&home, "org.kde.krita", "krita"),
            [
                "~/.config/kritarc",
                "~/.config/org.kde.krita",
                "~/.local/share/krita",
                "~/.cache/Krita",
                "~/.krita",
            ]
        );
        let places = Home::at(&home.0).of("org.kde.krita", "krita", &HashSet::new());
        assert_eq!(places[2].size, 2000);
        assert!(places.iter().all(|p| p.stays.is_none()));
        assert!(found(&home, "org.example.App", "skyarch").is_empty());
    }

    #[test]
    fn what_another_program_could_have_stays() {
        let home = home(&[
            ".local/share/godot/app_userdata/game/save",
            ".config/evolution/sources/x",
            ".local/share/love/game/save",
            ".config/systemd/user/x",
            ".ssh/id",
            ".config/Editor/x",
            ".config/editor/x",
            ".config/editorrc",
            ".cache/editor/x",
            ".config/plan9/x",
            ".config/plan9rc",
        ]);
        let stays = |id: &str, package: &str, others: &[&str]| -> Vec<(String, bool)> {
            let others = others.iter().map(|o| (*o).to_owned()).collect();
            let places = Home::at(&home.0).of(id, package, &others).into_iter();
            places
                .map(|p| (p.shown, p.stays == Some(Stays::Shared)))
                .collect()
        };
        // Whatever a package is called.
        for (shared, at) in [
            ("godot", "~/.local/share/godot"),
            ("evolution", "~/.config/evolution"),
            ("love", "~/.local/share/love"),
            ("systemd", "~/.config/systemd"),
            ("ssh", "~/.ssh"),
        ] {
            assert_eq!(stays("org.example.App", shared, &[]), [(at.into(), true)]);
        }
        // Two that differ in capitals alone, and only where they do.
        assert_eq!(
            stays("org.example.Editor", "editor", &[]),
            [
                ("~/.config/Editor".into(), true),
                ("~/.config/editor".into(), true),
                ("~/.config/editorrc".into(), false),
                ("~/.cache/editor".into(), false),
            ]
        );
        // Another app or package that is here is called so.
        let both = |stays| {
            [
                ("~/.config/plan9".to_owned(), stays),
                ("~/.config/plan9rc".to_owned(), stays),
            ]
        };
        assert_eq!(stays("plan9", "plan9port", &["plan9"]), both(true));
        assert_eq!(stays("plan9", "plan9port", &["plan"]), both(false));
    }

    #[test]
    fn only_what_was_found_goes_to_the_trash() {
        let home = home(&[
            ".config/app/x",
            ".local/share/app/x",
            ".local/share/love/x",
            ".cache/app/x",
            "documents/kept",
        ]);
        let at = |path: &str| home.0.join(path);
        // Its cache is on another disk, and a link in its folder leads to the person's files.
        fs::rename(at(".cache/app"), at("elsewhere")).unwrap();
        symlink(at("elsewhere"), at(".cache/app")).unwrap();
        symlink(at("documents"), at(".config/app/documents")).unwrap();
        let here = Home::at(&home.0);
        let places = here.of("love", "app", &HashSet::new());
        let stays: Vec<Option<Stays>> = places.iter().map(|p| p.stays).collect();
        let (linked, shared) = (Some(Stays::Linked), Some(Stays::Shared));
        assert_eq!(stays, [None, None, shared, linked]);
        put_away(&places, here.trash(), &|| true);
        assert!(places.iter().all(Place::is_there), "it was stopped");
        // Another folder took the place of one.
        fs::rename(at(".local/share/app"), at("old")).unwrap();
        fs::create_dir(at(".local/share/app")).unwrap();
        put_away(&places, here.trash(), &|| false);
        let there: Vec<bool> = places.iter().map(Place::is_there).collect();
        assert_eq!(there, [false, true, true, true]);
        assert!(at("documents/kept").exists() && at("elsewhere/x").exists());
        // It is there whole, with its link as a link.
        assert!(at(".local/share/Trash/files/app/x").exists());
        let link = at(".local/share/Trash/files/app/documents");
        assert!(link.is_symlink());
    }
}
