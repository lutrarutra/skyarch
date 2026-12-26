//! Tells the login screen how this person has their desktop: it can't read anybody's settings, and before a login
//! nobody's shell runs. So the shell leaves two words in a folder where everybody may put a file of their own
//! (config/tmpfiles/skyarch.conf), and `skyarch-greeter` reads them (its people.rs).

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use gtk::gio;
use gtk::prelude::*;

const FOLDER: &str = "/var/lib/skyarch-login/looks";
const INTERFACE: &str = "org.gnome.desktop.interface";
const SCALE: &str = "text-scaling-factor";
const SCHEME: &str = "color-scheme";

/// Writes it now and whenever it changes, for as long as the shell runs.
pub fn leave() {
    let folder = Path::new(FOLDER);
    // Without skyarch's configuration there is no such login screen.
    if !folder.is_dir() {
        return;
    }
    let schema = gio::SettingsSchemaSource::default().and_then(|all| all.lookup(INTERFACE, true));
    if !schema.is_some_and(|schema| schema.has_key(SCALE) && schema.has_key(SCHEME)) {
        return;
    }
    let interface = gio::Settings::new(INTERFACE);
    let tell = |interface: &gio::Settings| {
        let light = interface.string(SCHEME) == "prefer-light";
        if let Err(e) = write(folder, &words(light, interface.double(SCALE))) {
            eprintln!("skyarch-shell: the login screen keeps its look: {e}");
        }
    };
    tell(&interface);
    for key in [SCHEME, SCALE] {
        interface.connect_changed(Some(key), move |interface, _| tell(interface));
    }
    // Its signals are what follow the setting.
    std::mem::forget(interface);
}

fn words(light: bool, scale: f64) -> String {
    let scheme = if light { "light" } else { "dark" };
    format!("scheme={scheme}\ntext={scale}\n")
}

fn write(folder: &Path, words: &str) -> io::Result<()> {
    let id = fs::metadata("/proc/self")?.uid();
    // Never through somebody else's link, and never waiting for the other end of a pipe.
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(folder.join(id.to_string()))?;
    file.write_all(words.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_has_the_words_the_login_screen_reads() {
        let folder = std::env::temp_dir().join(format!("skyarch-look-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let id = fs::metadata(&folder).unwrap().uid().to_string();
        write(&folder, &words(false, 1.25)).unwrap();
        write(&folder, &words(true, 1.0)).unwrap();
        assert_eq!(
            fs::read_to_string(folder.join(&id)).unwrap(),
            "scheme=light\ntext=1\n"
        );
        // Somebody was there first.
        fs::remove_file(folder.join(&id)).unwrap();
        std::os::unix::fs::symlink("/dev/null", folder.join(&id)).unwrap();
        assert!(write(&folder, "").is_err());
        fs::remove_dir_all(&folder).unwrap();
    }
}
