//! What a place in the file system comes to that an app asks for, from the `filesystems` of its
//! metadata: `xdg-download`, `~/Games:ro`, `xdg-config/autostart`.
//!
//! The same place can be written in many ways, so each is brought to one form first, as Flatpak
//! does it, and then told by what kind of place it is. The lists below are examples of the kinds:
//! what is hidden in the home directory, or in the session's own directory, and not known here is
//! worth a warning too, as that is where programs keep what they start from and sign in with. So is
//! another program's folder in `~/.config` and the like: only the app's own, and what is known to
//! hold nothing but looks, isn't.

use crate::permissions::Permission;
use crate::quoted::{named, quoted};

/// The person's folders, as Flatpak names them.
const NAMED: [(&str, &str); 8] = [
    ("xdg-desktop", "your Desktop folder"),
    ("xdg-documents", "your Documents folder"),
    ("xdg-download", "your Downloads folder"),
    ("xdg-music", "your Music folder"),
    ("xdg-pictures", "your Pictures folder"),
    ("xdg-public-share", "your Public folder"),
    ("xdg-templates", "your Templates folder"),
    ("xdg-videos", "your Videos folder"),
];

/// Where other disks are, and nothing of the system or the person's home.
const DISKS: [&str; 6] = ["media", "mnt", "run/media", "srv", "opt", "tmp"];

/// What a place is, where that matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Whoever writes there has programs started outside the sandbox.
    Starts,
    /// So too, and people keep keys in it.
    Shell,
    /// Passwords, keys, or what signs in somewhere.
    Secrets,
    /// Other programs, or the session, are told what to do through it.
    Controls,
    /// All sockets of the session: of each of the kinds here.
    Sockets,
    /// Sound, cameras and the screen, without a question.
    Media,
    /// What other apps keep.
    Others,
    /// Nobody here knows what it is, and it isn't a folder for documents.
    Hidden,
}

/// Places in the home directory by their paths; `*` stands for any end of a name.
const AT_HOME: [(Kind, &[&str]); 4] = [
    (
        Kind::Shell,
        &[
            ".bash*",
            ".profile",
            ".zsh*",
            ".zprofile",
            ".zlog*",
            ".kshrc",
            ".cshrc",
            ".tcshrc",
            ".login",
            ".envrc",
            ".xinitrc",
            ".xprofile",
            ".xsession*",
            ".pam_environment",
            ".config/bash",
            ".config/zsh",
            ".config/fish",
            ".local/share/fish",
            ".config/nushell",
            ".local/share/bash-completion",
            ".local/share/zsh*",
            ".local/share/zinit",
            ".config/environment.d",
        ],
    ),
    (
        Kind::Starts,
        &[
            "bin",
            "go/bin",
            ".local/bin",
            ".local/lib",
            ".cargo",
            ".vim*",
            ".emacs*",
            ".tmux*",
            ".gitconfig",
            ".config/autostart*",
            ".config/systemd",
            ".config/uwsm",
            ".config/wireplumber",
            ".config/pipewire",
            ".config/pulse",
            ".config/hypr",
            ".config/sway",
            ".config/i3",
            ".config/niri",
            ".config/river",
            ".config/labwc",
            ".config/openbox",
            ".config/awesome",
            ".config/bspwm",
            ".config/sxhkd",
            ".config/xfce4",
            ".config/waybar",
            ".config/eww",
            ".config/polybar",
            ".config/rofi",
            ".config/wofi",
            ".config/dunst",
            ".config/swaync",
            ".config/plasma-workspace",
            ".config/kwinrc",
            ".config/kglobalshortcutsrc",
            ".config/gtk-*",
            ".config/electron*",
            ".config/xdg-desktop-portal*",
            ".config/mimeapps.list",
            ".config/kitty",
            ".config/ghostty",
            ".config/alacritty",
            ".config/foot",
            ".config/wezterm",
            ".config/tmux",
            ".config/nvim",
            ".config/emacs",
            ".config/helix",
            ".config/zed",
            ".config/Code*",
            ".config/VSCodium",
            ".config/Cursor",
            ".config/JetBrains",
            ".config/sublime-text*",
            ".config/mpv",
            ".config/direnv",
            ".config/git",
            ".local/share/applications",
            ".local/share/dbus-1",
            ".local/share/systemd",
            ".local/share/flatpak",
            ".local/share/xdg-desktop-portal*",
            ".local/share/containers",
            ".local/share/kio",
            ".local/share/kservices*",
            ".local/share/gnome-shell",
            ".local/share/nautilus*",
            ".local/share/nvim",
            ".local/share/JetBrains",
            ".local/share/cargo",
            ".local/share/pnpm",
            ".local/share/mise",
            ".local/share/uv",
            ".local/share/pipx",
        ],
    ),
    (
        Kind::Controls,
        &[
            ".config/skyarch",
            ".local/share/skyarch",
            ".local/state/skyarch",
            ".cache/skyarch",
        ],
    ),
    (
        Kind::Secrets,
        &[
            ".ssh",
            ".gnupg",
            ".pki",
            ".aws",
            ".azure",
            ".kube",
            ".docker",
            ".netrc",
            ".git-credentials",
            ".npmrc",
            ".pypirc",
            ".password-store",
            ".mozilla",
            ".thunderbird",
            ".config/mozilla",
            ".config/google-chrome*",
            ".config/chromium*",
            ".config/BraveSoftware",
            ".config/microsoft-edge*",
            ".config/vivaldi*",
            ".config/1Password",
            ".config/op",
            ".config/Bitwarden*",
            ".config/keepassxc",
            ".config/gh",
            ".config/hub",
            ".config/gcloud",
            ".config/rclone",
            ".config/discord*",
            ".config/vesktop",
            ".config/Slack",
            ".config/Signal*",
            ".config/Element*",
            ".config/teams*",
            ".config/spotify",
            ".config/obs-studio",
            ".config/evolution",
            ".config/geary",
            ".config/goa-1.0",
            ".config/Nextcloud",
            ".config/containers",
            ".local/share/keyrings",
            ".local/share/kwalletd",
            ".local/share/password-store",
            ".local/share/gopass",
            ".local/share/gnupg",
            ".local/share/pki",
            ".local/share/TelegramDesktop",
            ".local/share/evolution",
            ".local/share/geary",
        ],
    ),
];

/// Places in the session's own directory, `/run/user/1000`: mostly sockets.
const AT_RUN: [(Kind, &[&str]); 3] = [
    (Kind::Media, &["pipewire-*"]),
    (
        Kind::Secrets,
        &["gnupg", "keyring", "gcr", "ssh-agent*", "kwallet*"],
    ),
    (
        Kind::Controls,
        &[
            "bus",
            "systemd",
            "dbus-1",
            "at-spi",
            "hypr",
            "skyarch*",
            "wayland-*",
            "sway*",
            "niri*",
            "podman",
            "docker*",
            "containerd*",
            "libvirt",
            "doc",
        ],
    ),
];

/// Places in `/tmp`, which all programs share.
const AT_TMP: [(Kind, &[&str]); 2] = [
    // Whoever reaches tmux's socket has it run commands.
    (Kind::Controls, &["tmux-*", "dbus-*", "hypr", "skyarch*"]),
    (Kind::Secrets, &["ssh-*", "gpg-*"]),
];

/// Places in the session's directory which many apps use, and which do no more than they say: files on other computers,
/// settings of GNOME's apps, sound, and what other apps offer their neighbours.
const AT_RUN_HARMLESS: [&str; 7] = [
    "gvfs",
    "gvfsd",
    "dconf",
    "pulse",
    "speech-dispatcher",
    "discord-ipc-*",
    "app/*",
];

/// Hidden folders where each program has one of its own.
const EACH: [&str; 4] = [".config", ".local/share", ".local/state", ".cache"];

/// Hidden places that hold nothing but looks and types of files, or the settings that apps share
/// through their toolkits.
const HARMLESS: [&str; 17] = [
    ".themes",
    ".icons",
    ".fonts",
    ".config/kdeglobals",
    ".config/Kvantum",
    ".config/qt5ct",
    ".config/qt6ct",
    ".config/fontconfig",
    ".config/dconf",
    ".config/user-dirs.dirs",
    ".config/user-dirs.locale",
    ".config/MangoHud",
    ".local/share/themes",
    ".local/share/icons",
    ".local/share/fonts",
    ".local/share/color-schemes",
    ".local/share/mime",
];

/// A `filesystems` entry of the app `own`, in words.
pub(crate) fn folder(entry: &str, own: &str) -> Permission {
    let unknown = || {
        Permission::broad(format!(
            "the place {} in your files, which skyarch doesn't know",
            quoted(entry)
        ))
    };
    let Some((place, to_read)) = parsed(entry) else {
        return unknown();
    };
    let how = if to_read { ", to read" } else { "" };
    let whole = match place.as_str() {
        "home" => Some("all your files"),
        "host" => Some("all files, yours and the computer's"),
        "host-os" => Some("the system's programs"),
        "host-etc" => Some("the system's settings"),
        "host-root" | "/" => Some("the whole disk"),
        _ => None,
    };
    if let Some(whole) = whole {
        return Permission::broad(format!("{whole}{how}"));
    }
    let (first, rest) = place.split_once('/').unwrap_or((&place, ""));
    let within = path(rest);
    if let Some((_, folder)) = NAMED.iter().find(|(name, _)| *name == first) {
        return match rest {
            "" => Permission::some(format!("{folder}{how}")),
            _ => told(
                &format!("{} in {folder}", named(rest)),
                hidden(&within).then_some(Kind::Hidden),
                to_read,
            ),
        };
    }
    let (shown, kind) = match first {
        "~" => (place.clone(), at_home(&within, own)),
        "xdg-config" => at_home_in(".config", rest, own),
        "xdg-data" => at_home_in(".local/share", rest, own),
        "xdg-cache" => at_home_in(".cache", rest, own),
        "xdg-run" => (place.clone(), at_run(&within)),
        "" => match absolute(&within, own) {
            Some(kind) => (place.clone(), kind),
            None => return Permission::broad(format!("the folder {}{how}", named(&place))),
        },
        _ => return unknown(),
    };
    told(&named(&shown), kind, to_read)
}

/// The place an entry means and whether it is only read, as Flatpak takes an entry apart
/// (`flatpak_context_parse_filesystem`). `None` for one that Flatpak doesn't take.
fn parsed(entry: &str) -> Option<(String, bool)> {
    let mut place = String::new();
    let mut chars = entry.chars();
    let mut mode = "";
    while let Some(c) = chars.next() {
        match c {
            ':' => {
                mode = chars.as_str();
                break;
            }
            '\\' => place.extend(chars.next()),
            c => place.push(c),
        }
    }
    if mode == "reset" || place.split('/').any(|part| part == "..") {
        return None;
    }
    let absolute = place.starts_with('/');
    let parts = path(&place);
    let place = match (absolute, parts.as_slice()) {
        (true, _) => format!("/{}", parts.join("/")),
        (false, ["~"]) => "home".to_owned(),
        (false, ["home", rest @ ..]) if !rest.is_empty() => format!("~/{}", rest.join("/")),
        (false, _) => parts.join("/"),
    };
    // Whatever else stands after the colon, Flatpak ignores, and the app may write.
    (!place.is_empty()).then_some((place, mode == "ro"))
}

/// The names in a path, without the empty ones and those that say "here".
fn path(place: &str) -> Vec<&str> {
    let parts = place.split('/');
    parts.filter(|p| !p.is_empty() && *p != ".").collect()
}

fn told(place: &str, kind: Option<Kind>, to_read: bool) -> Permission {
    let how = if to_read { ", to read" } else { "" };
    let says = match kind {
        // Read, it starts nothing.
        None => return Permission::some(format!("the folder {place}{how}")),
        Some(Kind::Starts) if to_read => {
            return Permission::some(format!("the folder {place}{how}"));
        }
        Some(Kind::Shell) if to_read => ", where keys are often kept",
        Some(Kind::Starts | Kind::Shell) => {
            ", which programs are started from: it can leave its sandbox"
        }
        Some(Kind::Secrets) => ", with passwords or keys",
        Some(Kind::Controls) => ", which controls other programs: it can leave its sandbox",
        Some(Kind::Sockets) => ", with the sockets of all your programs: it can leave its sandbox",
        Some(Kind::Media) => ": the microphone, cameras and the screen, without asking",
        Some(Kind::Others) => ", where other apps keep their files",
        Some(Kind::Hidden) => ", which is hidden, and skyarch doesn't know what it holds",
    };
    Permission::broad(format!("{place}{says}{how}"))
}

/// What a place under one of Flatpak's names for a hidden folder is, by the path it has there.
fn at_home_in(folder: &str, rest: &str, own: &str) -> (String, Option<Kind>) {
    let place = format!("{folder}/{rest}");
    let within = path(&place);
    (format!("~/{}", within.join("/")), at_home(&within, own))
}

fn at_home(place: &[&str], own: &str) -> Option<Kind> {
    if let [".var", "app", id, ..] = place
        && *id == own
    {
        return None;
    }
    if place.first() == Some(&".var") {
        return Some(Kind::Others);
    }
    if let Some(kind) = listed(&AT_HOME, place) {
        return Some(kind);
    }
    if HARMLESS.iter().any(|h| begins(place, &path(h))) {
        return None;
    }
    let of = EACH.iter().find_map(|each| {
        let each = path(each);
        place.strip_prefix(each.as_slice())
    });
    match of {
        Some([name, below @ ..]) if !hidden(&[name]) => {
            if !is_named_after(name, own) {
                Some(Kind::Others)
            } else {
                hidden(below).then_some(Kind::Hidden)
            }
        }
        _ => hidden(place).then_some(Kind::Hidden),
    }
}

/// Whether a folder called `name` is the app's own, by its ID: `gimp` or `GIMP` of `org.gimp.GIMP`.
fn is_named_after(name: &str, own: &str) -> bool {
    let name = name.to_lowercase();
    let own = own.to_lowercase();
    // `com` and `io` are nobody's.
    name == own || own.split('.').skip(1).any(|part| part == name)
}

fn at_run(place: &[&str]) -> Option<Kind> {
    if place.is_empty() {
        return Some(Kind::Sockets);
    }
    let harmless = AT_RUN_HARMLESS.iter().any(|h| begins(place, &path(h)));
    let known = listed(&AT_RUN, place).filter(|_| !harmless);
    known.or_else(|| (!harmless).then_some(Kind::Hidden))
}

/// What a place from the root down is; the outer `None` is for one of the system's.
#[expect(
    clippy::option_option,
    reason = "a place of no kind isn't one of the system's"
)]
fn absolute(place: &[&str], own: &str) -> Option<Option<Kind>> {
    // Links that every system has.
    let place = place
        .strip_prefix(&["var"])
        .map_or(place, |rest| match rest {
            ["run" | "home", ..] => rest,
            _ => place,
        });
    match place {
        ["home", _, rest @ ..] if !rest.is_empty() => Some(at_home(rest, own)),
        ["run"] | ["run", "user"] => Some(Some(Kind::Sockets)),
        ["run", "user", _, rest @ ..] => Some(at_run(rest)),
        ["tmp"] => Some(Some(Kind::Controls)),
        ["tmp", rest @ ..] if listed(&AT_TMP, rest).is_some() => Some(listed(&AT_TMP, rest)),
        ["run", rest @ ..] if listed(&AT_RUN, rest) == Some(Kind::Controls) => {
            Some(Some(Kind::Controls))
        }
        _ if DISKS.iter().any(|disk| begins(place, &path(disk))) => {
            Some(hidden(place).then_some(Kind::Hidden))
        }
        _ => None,
    }
}

/// The kind of the first of `lists` that has `place`, something above it, or something in it.
fn listed(lists: &[(Kind, &[&str])], place: &[&str]) -> Option<Kind> {
    let has = |known: &str| {
        let known = path(known);
        begins(place, &known) || begins(&known, place)
    };
    lists
        .iter()
        .find(|(_, all)| all.iter().any(|known| has(known)))
        .map(|(kind, _)| *kind)
}

/// Whether `place` is `known`, or in it. `*` at the end of a name in either stands for any end.
fn begins(place: &[&str], known: &[&str]) -> bool {
    let same = |a: &str, b: &str| match (a.strip_suffix('*'), b.strip_suffix('*')) {
        (_, Some(begin)) => a.starts_with(begin),
        (Some(begin), None) => b.starts_with(begin),
        (None, None) => a == b,
    };
    place.len() >= known.len() && place.iter().zip(known).all(|(a, b)| same(a, b))
}

fn hidden(place: &[&str]) -> bool {
    place.iter().any(|part| part.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn broad(entry: &str) -> bool {
        folder(entry, "org.example.App").broad
    }

    #[test]
    fn a_place_is_the_same_however_it_is_written() {
        for (entry, place) in [
            ("~", "home"),
            ("~/", "home"),
            ("home", "home"),
            ("~/./", "home"),
            ("home/.ssh", "~/.ssh"),
            ("~//.ssh", "~/.ssh"),
            ("~/./.ssh/", "~/.ssh"),
            ("~/.\\ssh/.", "~/.ssh"),
            ("xdg-config//autostart", "xdg-config/autostart"),
            ("//run/./user/1000", "/run/user/1000"),
        ] {
            assert_eq!(parsed(entry), Some((place.to_owned(), false)), "{entry}");
        }
        assert_eq!(parsed("~/a\\:b:ro"), Some(("~/a:b".to_owned(), true)));
        // Another mode is none to Flatpak: the app may write.
        assert_eq!(parsed("~/a:RO"), Some(("~/a".to_owned(), false)));
        for refused in ["~/Games/../.ssh", "~/..", "host:reset", ""] {
            assert_eq!(parsed(refused), None, "{refused}");
            assert!(broad(refused), "{refused}");
        }
    }

    #[test]
    fn both_names_of_a_folder_say_the_same() {
        let own = "org.example.App";
        for (one, other) in [
            ("~/.config/autostart", "xdg-config/autostart:create"),
            ("home/.config/systemd/user", "xdg-config/systemd/user"),
            ("~/.local/share/keyrings", "xdg-data/keyrings"),
            ("~/.cache/skyarch", "xdg-cache/skyarch"),
            ("~/.config", "xdg-config"),
        ] {
            assert_eq!(folder(one, own), folder(other, own), "{one}");
            assert!(broad(one), "{one}");
        }
    }

    #[test]
    fn places_that_start_programs_hold_secrets_or_control_the_session_are_broad() {
        for entry in [
            "~/.config/autostart",
            "xdg-config/systemd/user",
            "xdg-config/hypr/x.lua",
            "xdg-config/skyarch",
            "xdg-data/skyarch:ro",
            "xdg-data/applications",
            "xdg-data/keyrings:ro",
            "xdg-data/flatpak/overrides:create",
            "~/.var",
            "~/.var/app",
            "~/.var/app/org.mozilla.firefox:ro",
            "~/.bashrc",
            "~/.bash_profile:ro",
            "~/.zshenv",
            "~/.profile",
            "~/.aws",
            "~/.kube/config:ro",
            "~/bin",
            "~/.local/bin",
            "~/.local",
            "xdg-data",
            "xdg-cache",
            "~/go",
            "xdg-run/pipewire-0",
            "xdg-run/podman",
            "xdg-run/docker.sock",
            "xdg-run/gnupg:ro",
            "xdg-run/keyring",
            "xdg-run/systemd/private",
            "xdg-run/bus",
            "xdg-run/hypr",
            "xdg-run/wayland-1",
            "/run/user/1000/bus",
            "/var/run/docker.sock",
            "/run/podman/podman.sock",
            "/run/user/1000",
            "/tmp",
            "/tmp/tmux-1000",
            "/tmp/tmux-1000/default:ro",
            "/tmp/ssh-XXXX",
            "xdg-config/wireplumber",
            "xdg-config/waybar",
            "xdg-config/Code/User",
            "xdg-config/gtk-3.0",
            "xdg-config/kwinrc",
            "xdg-config/discord:ro",
            "xdg-data/fish/vendor_conf.d",
            "xdg-data/fish:ro",
            "xdg-run",
            "xdg-run:ro",
            // Another program's, whatever it is.
            "xdg-config/some-editor",
            "xdg-data/some-editor:ro",
            "xdg-cache/some-editor",
            "/home/anna/.ssh",
            "/home/anna",
            "/home",
            "/root",
            "/etc",
            "/",
        ] {
            assert!(broad(entry), "{entry}");
        }
    }

    #[test]
    fn the_whole_of_the_sessions_directory_is_all_of_its_sockets() {
        let says = ", with the sockets of all your programs: it can leave its sandbox";
        for (entry, place) in [
            ("xdg-run", "xdg-run"),
            ("xdg-run/", "xdg-run"),
            ("/run/user/1000", "/run/user/1000"),
            ("/run/user", "/run/user"),
            ("/var/run", "/var/run"),
        ] {
            assert_eq!(folder(entry, "").what, format!("{place}{says}"));
        }
    }

    #[test]
    fn a_folder_named_after_the_app_is_its_own() {
        for (place, own) in [
            ("xdg-config/GIMP", "org.gimp.GIMP"),
            ("xdg-config/gimp/2.10", "org.gimp.GIMP"),
            ("xdg-data/org.gimp.GIMP", "org.gimp.GIMP"),
        ] {
            assert!(!folder(place, own).broad, "{place}");
        }
        // What starts programs does so whoever is called like it.
        assert!(folder("xdg-config/hypr", "org.example.hypr").broad);
        assert!(folder("xdg-config/com", "com.example.App").broad);
    }

    #[test]
    fn what_is_hidden_and_not_known_is_broad() {
        for entry in [
            "~/.something",
            "~/.something/below:ro",
            "~/Games/.secret",
            "~/.config/.x",
            "xdg-documents/.vault",
            "/tmp/.X11-unix",
            "xdg-run/some.sock",
        ] {
            assert!(broad(entry), "{entry}");
        }
        assert_eq!(
            folder("xdg-state/x", "").what,
            "the place “xdg-state/x” in your files, which skyarch doesn't know"
        );
    }

    #[test]
    fn a_name_says_nothing_beside_itself() {
        assert_eq!(
            folder("~/x”\nPublisher verified by Flathub", "").what,
            "the folder “~/x'⟨U+000A⟩Publisher verified by Flathub”"
        );
        assert_eq!(
            folder("xdg-music/a b", "").what,
            "the folder “a b” in your Music folder"
        );
    }

    #[test]
    fn ordinary_places_stay_ordinary() {
        for entry in [
            "~/Games",
            "home/Games",
            "~/binaries",
            "/media",
            "/run/media/disk",
            "/home/anna/Games",
            "xdg-config/gtk-3.0:ro",
            "xdg-config/kdeglobals:ro",
            "xdg-config/fontconfig",
            "/tmp/some-app",
            "~/.config/app",
            "xdg-config/hypr:ro",
            "xdg-music:ro",
            "xdg-pictures/Screenshots",
            "~/.themes",
            "~/.icons/some",
            "xdg-run/gvfsd",
            "xdg-run/dconf",
            "xdg-run/discord-ipc-0",
            "xdg-run/app/com.discordapp.Discord:create",
            "~/.var/app/org.example.App",
        ] {
            assert!(!broad(entry), "{entry}");
        }
        assert_eq!(
            folder("xdg-pictures/Screenshots", "").what,
            "the folder Screenshots in your Pictures folder"
        );
    }
}
