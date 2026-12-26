//! What is installed already, as Flatpak and pacman keep it on disk.

use std::collections::HashSet;
use std::ffi::{CString, OsStr, OsString};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::{fs, io};

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, ResolveFlags};
use rustix::io::Errno;

use crate::catalogue::Places;
use crate::is_app_id;
use crate::job::Installed;

/// For whom a Flatpak app is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    /// For this user alone.
    User,
    /// For everybody on the computer: only root removes it.
    Everybody,
}

impl Places {
    /// For whom the Flatpak app `id` is installed, the user first.
    pub fn installed(&self, id: &str) -> Option<Whose> {
        if !is_app_id(id) {
            return None;
        }
        let there = |dir: &Path| dir.join("app").join(id).join("current").exists();
        let at = self.flatpak.iter().position(|dir| there(dir))?;
        Some(if at == 0 {
            Whose::User
        } else {
            Whose::Everybody
        })
    }

    /// Whether exactly this app, of this architecture and branch, is installed for the user.
    pub fn has(&self, app: &Installed) -> bool {
        self.flatpak
            .first()
            .is_some_and(|user| user.join(app.reference()).join("active").exists())
    }

    /// The IDs of the Flatpak apps installed for the user alone.
    pub fn users_own(&self) -> Vec<String> {
        let Some(user) = self.flatpak.first() else {
            return Vec::new();
        };
        let mut ids: Vec<String> = fs::read_dir(user.join("app"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|id| self.installed(id) == Some(Whose::User))
            .collect();
        ids.sort();
        ids
    }

    /// The IDs of all of Flatpak's apps, whoever has them.
    pub fn flatpaks(&self) -> Vec<String> {
        let dirs = self.flatpak.iter().map(|dir| dir.join("app"));
        let apps = dirs.filter_map(|dir| fs::read_dir(dir).ok()).flatten();
        apps.flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect()
    }

    /// The folder of what the app `id` stores, if there is one.
    pub fn data_of(&self, id: &str) -> Option<PathBuf> {
        let dir = self
            .data
            .as_ref()
            .filter(|_| is_app_id(id))
            .map(|data| data.join(id))?;
        dir.is_dir().then_some(dir)
    }

    /// The names of the installed Arch packages.
    pub fn packages(&self) -> HashSet<String> {
        let Some(db) = &self.pacman else {
            return HashSet::new();
        };
        fs::read_dir(db)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                // name-version-release
                let name = entry.file_name().into_string().ok()?;
                let mut parts = name.rsplitn(3, '-');
                parts.nth(2).map(str::to_owned)
            })
            .collect()
    }
}

/// Deletes an app's data, until the removal it belongs to is `stopped`: Flatpak goes on to its end
/// once it has begun, and says that all went well. A folder that is a link to elsewhere is left
/// alone, as only the link would go. So is everything in it that is another file system, a disk or
/// phone that is mounted there: that is looked at here for each folder, as one can come at any time.
/// Then this is an error that names it, and the rest is deleted.
pub fn delete_data(dir: &Path, stopped: impl Fn() -> bool) -> io::Result<()> {
    if stopped() {
        return Ok(());
    }
    if dir.is_symlink() {
        return Err(io::Error::other("it is a link to another place"));
    }
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return Err(io::Error::other("it is no app's folder"));
    };
    // The folder of all apps' data may be a link: people move it to another disk to save space.
    let parent = rustix::fs::openat(CWD, parent, FOLDER - OFlags::NOFOLLOW, Mode::empty())?;
    let name = CString::new(name.as_bytes())?;
    let here = |other: Errno| match other {
        Errno::XDEV => io::Error::other("another file system is mounted there"),
        other => other.into(),
    };
    let folder = open_below(&parent, &name).map_err(here)?;
    let mut deletion = Deletion {
        disk: rustix::fs::fstat(&folder)?.st_dev,
        stopped: &stopped,
        others: Vec::new(),
    };
    let went = deletion.empty(&folder, dir)?;
    if went == Went::All {
        rustix::fs::unlinkat(&parent, &name, AtFlags::REMOVEDIR)?;
    }
    match deletion.others.as_slice() {
        [] => Ok(()),
        others => {
            let others: Vec<String> = others.iter().map(|p| p.display().to_string()).collect();
            Err(io::Error::other(format!(
                "another file system is mounted in it, at {}",
                others.join(", ")
            )))
        }
    }
}

/// A folder itself, and never what a link leads to.
const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Opens the folder `name` in `folder`; an error (`XDEV`) if something is mounted there, be it from
/// the same disk.
fn open_below(folder: &OwnedFd, name: &CString) -> Result<OwnedFd, Errno> {
    let below = ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS;
    rustix::fs::openat2(folder, name, FOLDER, Mode::empty(), below)
}

/// Whether something is mounted on `name` in `folder`, without asking what is mounted.
fn is_mounted(folder: &OwnedFd, name: &CString) -> bool {
    let place = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let opened = rustix::fs::openat2(folder, name, place, Mode::empty(), ResolveFlags::NO_XDEV);
    matches!(opened, Err(Errno::XDEV))
}

/// What became of a folder's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Went {
    All,
    /// All but what is another file system.
    NotAll,
    Stopped,
}

struct Deletion<'a> {
    /// The file system of the app's folder.
    disk: u64,
    stopped: &'a dyn Fn() -> bool,
    /// Where another one is.
    others: Vec<PathBuf>,
}

impl Deletion<'_> {
    /// Deletes all that is in `folder`, which is at `path`, asking before each whether to go on.
    /// Each is reached from its open folder, so that nobody can put a link in the way.
    fn empty(&mut self, folder: &OwnedFd, path: &Path) -> io::Result<Went> {
        let mut stays: HashSet<CString> = HashSet::new();
        // Once more after deleting: a file system may leave some out while others go.
        loop {
            let mut names: Vec<CString> = Vec::new();
            for entry in Dir::read_from(folder)? {
                let entry = entry?;
                let name = entry.file_name();
                if !matches!(name.to_bytes(), b"." | b"..") && !stays.contains(name) {
                    names.push(name.to_owned());
                }
            }
            if names.is_empty() {
                return Ok(match stays.is_empty() {
                    true => Went::All,
                    false => Went::NotAll,
                });
            }
            for name in names {
                if (self.stopped)() {
                    return Ok(Went::Stopped);
                }
                let at = path.join(OsStr::from_bytes(name.to_bytes()));
                match self.delete(folder, &name, &at)? {
                    Went::All => {}
                    Went::NotAll => drop(stays.insert(name)),
                    Went::Stopped => return Ok(Went::Stopped),
                }
            }
        }
    }

    /// Deletes `name` in `folder`, which is at `path`.
    fn delete(&mut self, folder: &OwnedFd, name: &CString, path: &Path) -> io::Result<Went> {
        let is = match rustix::fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => FileType::from_raw_mode(stat.st_mode),
            // A file system whose device or server is gone doesn't even say what it is, or says
            // that it isn't there.
            Err(_) if is_mounted(folder, name) => return Ok(self.other(path)),
            Err(Errno::NOENT) => return Ok(Went::All),
            Err(e) => return Err(e.into()),
        };
        let flags = match is {
            FileType::Directory => {
                let below = match open_below(folder, name) {
                    Ok(below) => below,
                    Err(Errno::XDEV) => return Ok(self.other(path)),
                    Err(e) => return Err(e.into()),
                };
                // The open one: whatever comes in its place now, this is what is emptied.
                if rustix::fs::fstat(&below)?.st_dev != self.disk {
                    return Ok(self.other(path));
                }
                match self.empty(&below, path)? {
                    Went::All => AtFlags::REMOVEDIR,
                    other => return Ok(other),
                }
            }
            _ => AtFlags::empty(),
        };
        match rustix::fs::unlinkat(folder, name, flags) {
            Ok(()) => Ok(Went::All),
            // Something is mounted on it, a file maybe, or has been since.
            Err(Errno::BUSY) => Ok(self.other(path)),
            Err(e) => Err(e.into()),
        }
    }

    fn other(&mut self, path: &Path) -> Went {
        self.others.push(path.to_owned());
        Went::NotAll
    }
}

/// Where in `dir` something is mounted, for the person to be told why it is still there.
pub fn mounted_in(dir: &Path) -> Vec<PathBuf> {
    // The list has the places themselves, and the home may be reached by a link.
    let real = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
    mounts(&fs::read("/proc/self/mountinfo").unwrap_or_default())
        .iter()
        .filter_map(|at| Some(dir.join(at.strip_prefix(&real).ok()?)))
        .collect()
}

/// The places of the kernel's list of mounts: the fifth word of each line, in which some characters
/// are written as `\040`.
fn mounts(list: &[u8]) -> Vec<PathBuf> {
    let place = |line: &[u8]| {
        let written = line.split(|b| *b == b' ').nth(4)?;
        let (mut place, mut rest) = (Vec::new(), written);
        while let Some((first, more)) = rest.split_first() {
            let code = more.get(..3).filter(|_| *first == b'\\');
            let code = code.and_then(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 8).ok());
            place.push(code.unwrap_or(*first));
            rest = if code.is_some() { &more[3..] } else { more };
        }
        Some(PathBuf::from(OsString::from_vec(place)))
    };
    list.split(|b| *b == b'\n').filter_map(place).collect()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::job::Data;

    #[test]
    fn what_is_installed_and_for_whom() {
        let dir = std::env::temp_dir().join(format!("skyarch-installed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for made in [
            "user/app/org.gimp.GIMP/current",
            "user/app/org.gimp.GIMP/x86_64/stable/active",
            "user/app/org.example.Gone",
            "system/app/org.gimp.GIMP/current",
            "system/app/com.example.Player/current",
            "db/gtk4-layer-shell-1.2.0-1",
            "db/gimp-3.0.6-2",
        ] {
            fs::create_dir_all(dir.join(made)).unwrap();
        }
        fs::write(dir.join("db/ALPM_DB_VERSION"), "9").unwrap();
        let places = Places {
            flatpak: vec![dir.join("user"), dir.join("system")],
            pacman: Some(dir.join("db")),
            ..Places::default()
        };
        assert_eq!(places.installed("org.gimp.GIMP"), Some(Whose::User));
        assert_eq!(
            places.installed("com.example.Player"),
            Some(Whose::Everybody)
        );
        assert_eq!(places.installed("org.example.Gone"), None);
        assert_eq!(places.installed("../app/org.gimp.GIMP"), None);
        assert_eq!(places.users_own(), ["org.gimp.GIMP"]);
        let mut gimp = Installed {
            id: "org.gimp.GIMP".into(),
            arch: "x86_64".into(),
            branch: "stable".into(),
            commit: "abc".into(),
            size: 1,
            data: Data::Nothing,
            origin: "flathub".into(),
            with: Vec::new(),
            shared: Vec::new(),
        };
        assert!(places.has(&gimp));
        // Flatpak's own default, which none of Flathub's apps is on.
        gimp.branch = "master".into();
        assert!(!places.has(&gimp));
        let mut packages: Vec<String> = places.packages().into_iter().collect();
        packages.sort();
        assert_eq!(packages, ["gimp", "gtk4-layer-shell"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stopped_removal_deletes_no_data() {
        let dir = std::env::temp_dir().join(format!("skyarch-data-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let id = "org.gimp.GIMP";
        fs::create_dir_all(dir.join("elsewhere")).unwrap();
        fs::create_dir_all(dir.join("app").join(id).join("config")).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("app/org.example.Linked"))
            .unwrap();
        let places = Places {
            data: Some(dir.join("app")),
            ..Places::default()
        };
        assert_eq!(places.data_of("../elsewhere"), None);
        let data = places.data_of(id).unwrap();
        delete_data(&data, || true).unwrap();
        assert!(data.join("config").is_dir());
        // Stopped in the middle, it leaves the rest.
        for n in 0..10 {
            fs::create_dir_all(data.join(format!("cache/{n}"))).unwrap();
            fs::write(data.join(format!("cache/{n}/x")), "x").unwrap();
        }
        let asked = Cell::new(0);
        let stops = || asked.replace(asked.get() + 1) > 8;
        delete_data(&data, stops).unwrap();
        let left = fs::read_dir(data.join("cache")).unwrap().count();
        assert!((1..10).contains(&left), "{left}");
        // What a link in it leads to stays.
        fs::write(dir.join("elsewhere/kept"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), data.join("link")).unwrap();
        delete_data(&data, || false).unwrap();
        assert_eq!(places.data_of(id), None);
        assert!(dir.join("elsewhere/kept").exists());
        let linked = places.data_of("org.example.Linked").unwrap();
        assert!(delete_data(&linked, || false).is_err());
        assert!(places.data_of("org.example.Linked").is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_kernels_list_of_mounts_is_read() {
        let list = br"36 25 0:32 / /home/a/.var/app/x/My\040phone rw - fuse.jmtpfs jmtpfs rw
37 25 8:1 / /mnt/back\134slash rw - ext4 /dev/sda1 rw
nonsense
";
        assert_eq!(
            mounts(list),
            [
                PathBuf::from("/home/a/.var/app/x/My phone"),
                PathBuf::from(r"/mnt/back\slash")
            ]
        );
    }

    #[test]
    fn the_folder_of_all_data_may_be_a_link_but_not_an_apps() {
        let dir = std::env::temp_dir().join(format!("skyarch-linked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for made in ["disk/app/x/below", "disk/app/y", "elsewhere", "var"] {
            fs::create_dir_all(dir.join(made)).unwrap();
        }
        fs::write(dir.join("elsewhere/kept"), "x").unwrap();
        let link = std::os::unix::fs::symlink::<PathBuf, PathBuf>;
        link(dir.join("disk/app"), dir.join("var/app")).unwrap();
        link(dir.join("elsewhere"), dir.join("disk/app/z")).unwrap();
        link(dir.join("elsewhere"), dir.join("disk/app/x/below/link")).unwrap();
        delete_data(&dir.join("var/app/x"), || false).unwrap();
        assert!(!dir.join("disk/app/x").exists() && dir.join("disk/app/y").exists());
        assert!(delete_data(&dir.join("var/app/z"), || false).is_err());
        assert!(dir.join("disk/app/z").is_symlink() && dir.join("elsewhere/kept").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Mounts need a namespace of the test's own: it starts itself in one, where that may be had
    /// without root.
    #[test]
    fn what_is_mounted_in_the_data_stays() {
        const HERE: &str = "SKYARCH_TEST_MOUNTS";
        const NAME: &str = "installed::tests::what_is_mounted_in_the_data_stays";
        if let Some(dir) = std::env::var_os(HERE) {
            return mounted(Path::new(&dir));
        }
        let dir = std::env::temp_dir().join(format!("skyarch-mounts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for made in [
            "app/x/disk",
            "app/x/bound/below",
            "app/x/gone",
            "app/x/dead",
            "other",
        ] {
            fs::create_dir_all(dir.join(made)).unwrap();
        }
        for file in ["app/x/file", "app/x/gone/y", "other/kept", "other/file"] {
            fs::write(dir.join(file), "x").unwrap();
        }
        let mounts = r#"cd "$1" && mount -t tmpfs none app/x/disk && echo x > app/x/disk/kept &&
            mount --bind other app/x/bound/below && mount --bind other/file app/x/file || exit 77
            if test -w /dev/fuse && exec 9<>/dev/fuse && mount -i -t fuse -o "$4" none app/x/dead
            then export SKYARCH_TEST_DEAD=1; fi 2>/dev/null
            exec 9>&-
            exec "$2" --exact "$3" --nocapture"#;
        let own = ["--user", "--map-root-user", "--mount", "sh", "-c", mounts];
        let run = std::process::Command::new("unshare")
            .args(own)
            .arg("sh")
            .arg(&dir)
            .arg(std::env::current_exe().unwrap())
            .arg(NAME)
            .arg("fd=9,rootmode=40000,user_id=0,group_id=0")
            .env(HERE, &dir)
            .output();
        let ran = run.as_ref().is_ok_and(|run| {
            let said = String::from_utf8_lossy(&run.stdout).into_owned();
            assert!(!said.contains("FAILED"), "{said}");
            let missed = String::from_utf8_lossy(&run.stderr).into_owned();
            eprint!("{missed}");
            run.status.success() && said.contains("1 passed")
        });
        if ran {
            assert!(!dir.join("app/x/gone").exists());
            assert!(dir.join("other/kept").exists() && dir.join("other/file").exists());
        } else {
            eprintln!("not tried: no namespace may be made here: {run:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    fn mounted(dir: &Path) {
        let data = dir.join("app/x");
        // One whose program is gone, as after a phone is unplugged, where FUSE may be used.
        let dead = std::env::var_os("SKYARCH_TEST_DEAD").map(|_| "dead");
        if dead.is_some() {
            let gone = fs::metadata(data.join("dead")).unwrap_err();
            assert_eq!(gone.kind(), io::ErrorKind::NotConnected);
        } else {
            eprintln!("not tried: a mount whose program is gone");
        }
        let places = ["bound/below"]
            .into_iter()
            .chain(dead)
            .chain(["disk", "file"]);
        let places: Vec<PathBuf> = places.map(|p| data.join(p)).collect();
        let mut there = mounted_in(&data);
        there.sort();
        assert_eq!(there, places);
        let why = delete_data(&data, || false).unwrap_err().to_string();
        for place in &places {
            assert!(why.contains(place.to_str().unwrap()), "{why}");
        }
        assert!(data.join("disk/kept").exists() && data.join("bound/below/kept").exists());
        assert!(!data.join("gone").exists());
        assert!(dead.is_some() || !data.join("dead").exists());
        // Nor is one emptied that is mounted on the folder itself.
        let why = delete_data(&data.join("disk"), || false).unwrap_err();
        assert!(why.to_string().contains("mounted there"), "{why}");
        assert!(data.join("disk/kept").exists());
    }
}
