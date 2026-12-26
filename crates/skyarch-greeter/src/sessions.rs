//! What can be started after the password: skyarch's desktop, and the others that are installed.

use std::path::Path;

use gtk::glib;

use crate::greetd::Start;

/// How the desktop is started: the text login's `--cmd` as well (config/login/login).
const DESKTOP: &str = "start-hyprland";
pub const FOLDER: &str = "/usr/share/wayland-sessions";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub name: String,
    pub start: Start,
}

/// skyarch's desktop.
pub fn desktop() -> Start {
    Start {
        command: vec![DESKTOP.into()],
        environment: vec!["XDG_SESSION_TYPE=wayland".into()],
    }
}

/// The usual one first.
pub fn all(folder: &Path) -> Vec<Session> {
    let mut sessions = vec![Session {
        name: "skyarch".into(),
        start: desktop(),
    }];
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut files: Vec<_> = files.map(|entry| entry.path()).collect();
    files.sort();
    sessions.extend(files.iter().filter_map(|file| read(file)));
    sessions
}

fn read(file: &Path) -> Option<Session> {
    const ENTRY: &str = "Desktop Entry";
    if file.extension()? != "desktop" {
        return None;
    }
    let entry = glib::KeyFile::new();
    entry.load_from_file(file, glib::KeyFileFlags::NONE).ok()?;
    let value = |key: &str| entry.string(ENTRY, key).ok().map(String::from);
    let yes = |key: &str| entry.boolean(ENTRY, key).unwrap_or(false);
    if yes("Hidden") || yes("NoDisplay") {
        return None;
    }
    if let Some(program) = value("TryExec") {
        glib::find_program_in_path(program)?;
    }
    let command = value("Exec")?;
    // greetd hands the words to a shell as they are, so they stay as the file has them.
    if command.rsplit('/').next() == Some(DESKTOP) && !command.contains(' ') {
        return None;
    }
    let id = file.file_stem()?.to_str()?;
    let mut environment = vec![
        "XDG_SESSION_TYPE=wayland".to_owned(),
        format!("XDG_SESSION_DESKTOP={id}"),
        format!("DESKTOP_SESSION={id}"),
    ];
    if let Some(names) = value("DesktopNames") {
        let names = names.trim_end_matches(';').replace(';', ":");
        environment.push(format!("XDG_CURRENT_DESKTOP={names}"));
    }
    Some(Session {
        name: value("Name")?,
        start: Start {
            command: vec![command],
            environment,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_usual_one_first_and_no_second_time() {
        let folder = std::env::temp_dir().join(format!("skyarch-sessions-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let write = |name: &str, text: &str| {
            fs::write(
                folder.join(name),
                format!("[Desktop Entry]\nType=Application\n{text}"),
            )
            .unwrap();
        };
        write(
            "hyprland.desktop",
            "Name=Hyprland\nExec=/usr/bin/start-hyprland\n",
        );
        write(
            "other.desktop",
            "Name=Other\nExec=other --session\nTryExec=sh\nDesktopNames=Other;GNOME;\n",
        );
        write(
            "gone.desktop",
            "Name=Gone\nExec=gone\nTryExec=surely-not-installed\n",
        );
        write("hidden.desktop", "Name=Hidden\nExec=sh\nHidden=true\n");
        write("notes.txt", "Name=Notes\nExec=sh\n");
        fs::write(folder.join("broken.desktop"), "nothing").unwrap();
        let found = all(&folder);
        fs::remove_dir_all(&folder).unwrap();
        let names: Vec<_> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["skyarch", "Other"]);
        assert_eq!(found[0].start.command, ["start-hyprland"]);
        assert_eq!(found[1].start.command, ["other --session"]);
        assert!(
            found[1]
                .start
                .environment
                .contains(&"XDG_CURRENT_DESKTOP=Other:GNOME".into())
        );
    }

    /// The way back from a build of one's own (docs/own-builds.md).
    #[test]
    fn the_official_version_is_among_them() {
        let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/wayland-sessions");
        let text = fs::read_to_string(ours.join("skyarch-official.desktop")).unwrap();
        let file =
            std::env::temp_dir().join(format!("skyarch-official-{}.desktop", std::process::id()));
        fs::write(&file, text.replace("TryExec=start-hyprland", "TryExec=sh")).unwrap();
        let session = read(&file);
        fs::remove_file(&file).unwrap();
        let session = session.unwrap();
        assert_eq!(session.name, "skyarch, official version");
        assert!(session.start.command[0].contains("skyarch own off"));
    }
}
