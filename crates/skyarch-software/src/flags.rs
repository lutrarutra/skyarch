//! Browsers of Flathub's that are built on Chromium, and what they are started with.
//!
//! They tell what is on a page only when asked to with [`FLAG`], and the agent has to know a search
//! field from a password's: without it the person is asked about every text. Arch's Chromium has it from
//! `~/.config`, which these don't see. Flathub's launcher for them (cobalt) names its app in
//! `cobalt.ini`, and reads the options from `<name>-flags.conf` in the app's own folder.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::{Places, is_app_id};

const FLAG: &str = "--force-renderer-accessibility";
/// The most of a `cobalt.ini` that is read, in bytes.
const MOST: u64 = 16 << 10;

/// What such a file says when skyarch wrote it.
pub fn written() -> String {
    format!(
        "# skyarch: tell what is on a page, which the agent reads to know its fields and buttons.\n{FLAG}\n"
    )
}

impl Places {
    /// Has every such browser that is installed tell what is on its pages, from its next start on. One
    /// that has a file of options is left as it is: that is the person's. Gives those that were changed.
    pub fn have_browsers_tell(&self) -> Vec<String> {
        let mut ids = self.flatpaks();
        ids.sort();
        ids.dedup();
        ids.retain(|id| match self.has_it_tell(id) {
            Ok(changed) => changed,
            Err(e) => {
                eprintln!("skyarchd: the options of {id} can't be written: {e}");
                false
            }
        });
        ids
    }

    /// The same for the app `id`; whether it was changed.
    pub fn has_it_tell(&self, id: &str) -> io::Result<bool> {
        let Some((data, name)) = self.data.as_ref().zip(self.cobalt_name(id)) else {
            return Ok(false);
        };
        let own = data.join(id);
        let config = own.join("config");
        // The app may write here, and a link would lead out of its folder.
        if [&own, &config].iter().any(|dir| dir.is_symlink()) {
            return Ok(false);
        }
        fs::create_dir_all(&config)?;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(config.join(format!("{name}-flags.conf")));
        match file {
            Ok(mut file) => {
                file.write_all(written().as_bytes())?;
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// What cobalt calls the app `id`, if that is started by it.
    fn cobalt_name(&self, id: &str) -> Option<String> {
        if !is_app_id(id) {
            return None;
        }
        // The one that `flatpak run` starts: the user's own first.
        let current = |dir: &PathBuf| dir.join("app").join(id).join("current");
        let app = self.flatpak.iter().map(current).find(|app| app.exists())?;
        name_in(&app.join("active/files/etc/cobalt.ini"))
    }
}

/// The `Name` under `[Application]` in the file `ini`, if it can be a part of a file's name.
fn name_in(ini: &Path) -> Option<String> {
    let mut text = String::new();
    let file = File::open(ini).ok()?;
    file.take(MOST).read_to_string(&mut text).ok()?;
    let mut within = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            within = line == "[Application]";
        } else if let Some((key, name)) = line.split_once('=')
            && within
            && key.trim() == "Name"
        {
            let name = name.trim();
            let plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
            return (!name.is_empty() && name.len() <= 64 && name.chars().all(plain))
                .then(|| name.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    const BRAVE: &str = "com.brave.Browser";

    /// A home of its own, with the apps installed for the user (0) or everybody (1).
    fn home(name: &str, apps: &[(usize, &str, Option<&str>)]) -> (PathBuf, Places) {
        let home =
            std::env::temp_dir().join(format!("skyarch-flags-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let flatpak = vec![home.join("user"), home.join("system")];
        for (whose, id, ini) in apps {
            let etc = flatpak[*whose]
                .join("app")
                .join(id)
                .join("current/active/files/etc");
            fs::create_dir_all(&etc).unwrap();
            if let Some(ini) = ini {
                fs::write(etc.join("cobalt.ini"), ini).unwrap();
            }
        }
        let places = Places {
            flatpak,
            data: Some(home.join("var")),
            ..Places::default()
        };
        (home, places)
    }

    #[test]
    fn a_browser_of_flathubs_is_told_once_to_say_what_is_on_a_page() {
        let brave = "[Application]\nName=brave\nConfigDir=BraveSoftware/Brave-Browser\n\n[Zypak]\nName=no\n";
        let (home, places) = home(
            "once",
            &[
                (0, BRAVE, Some(brave)),
                (
                    1,
                    "org.chromium.Chromium",
                    Some("[Application]\nName = chromium\n"),
                ),
                (0, "com.stremio.Stremio", None),
            ],
        );
        assert_eq!(
            places.have_browsers_tell(),
            [BRAVE, "org.chromium.Chromium"]
        );
        let file = home.join("var").join(BRAVE).join("config/brave-flags.conf");
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.lines().any(|line| line == FLAG), "{text}");
        let chromium = "var/org.chromium.Chromium/config/chromium-flags.conf";
        assert!(home.join(chromium).exists());
        assert!(!home.join("var/com.stremio.Stremio").exists(), "no browser");
        assert!(places.have_browsers_tell().is_empty());
        // The person's own stays, also an empty one.
        fs::write(&file, "").unwrap();
        assert!(!places.has_it_tell(BRAVE).unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn it_writes_nowhere_but_in_the_apps_folder() {
        for ini in [
            "[Application]\nName=../../evil\n",
            "[Application]\nName=\n",
            "[Application]\nConfigDir=x\n",
            "[Other]\nName=brave\n",
            "",
        ] {
            let (home, places) = home("name", &[(0, BRAVE, Some(ini))]);
            assert!(!places.has_it_tell(BRAVE).unwrap(), "{ini}");
            assert!(!home.join("var").exists(), "{ini}");
        }
        let (home, places) = home("link", &[(0, BRAVE, Some("[Application]\nName=brave\n"))]);
        let elsewhere = home.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(home.join("var").join(BRAVE)).unwrap();
        symlink(&elsewhere, home.join("var").join(BRAVE).join("config")).unwrap();
        assert!(!places.has_it_tell(BRAVE).unwrap());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        assert!(!places.has_it_tell("../../x").unwrap());
        fs::remove_dir_all(home).unwrap();
    }
}
