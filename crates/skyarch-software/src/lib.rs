//! The software that can be installed, from the catalogues on this computer.
//!
//! Flathub and Arch both publish what they have as AppStream XML, the freedesktop.org standard that
//! GNOME Software and Discover read too: Flatpak keeps Flathub's beside its repository, and the
//! `archlinux-appstream-data` package brings Arch's. [`Catalogue`] reads both, without a library
//! or a network, and [`Catalogue::search`] finds an app by its name or by what it is for.
//!
//! Installing is Flatpak's own library's, in a program of its own (`skyarch-flatpak`): [`job`] is
//! what it is asked, [`worker`] has it done, and [`permissions`] says what an app may reach.
//!
//! Everything in a catalogue but an app's ID and where it comes from is written by the app's own
//! publisher: text from outside, which a model is told as such, and which no decision reads.

pub mod adding;
pub mod catalogue;
pub mod elsewhere;
pub mod flags;
mod folders;
pub mod installed;
pub mod job;
pub mod metadata;
pub mod news;
pub mod permissions;
pub mod quoted;
pub mod ratings;
pub mod search;
pub mod worker;

pub use catalogue::{Catalogue, Entry, Places, Source};
pub use elsewhere::Elsewhere;
pub use installed::Whose;
pub use metadata::Metadata;
pub use search::Found;

/// Where Flathub is. A source of another address isn't Flathub, whatever it is called.
pub const FLATHUB_URL: &str = "https://dl.flathub.org/repo/";
/// What Flatpak calls it here.
pub const FLATHUB: &str = "flathub";

/// Whether `url` is Flathub's address.
pub fn is_flathub_address(url: &str) -> bool {
    url.trim_end_matches('/') == FLATHUB_URL.trim_end_matches('/')
}

/// Whether `id` is an application ID as Flatpak takes them: at least three parts joined by dots, of
/// ASCII letters, digits, `_` and `-` (that one only in the last), none empty or beginning with a
/// digit. So it is no path either.
pub fn is_app_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    let last = parts.len() - 1;
    id.len() <= 255
        && parts.len() >= 3
        && parts.iter().enumerate().all(|(i, part)| {
            !part.is_empty()
                && !part.starts_with(|c: char| c.is_ascii_digit())
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || (c == '-' && i == last))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_no_path_and_no_option() {
        for id in [
            "org.gimp.GIMP",
            "com.github.user.App_1",
            "io.example.my-app",
        ] {
            assert!(is_app_id(id), "{id}");
        }
        for not in [
            "",
            "gimp",
            "org.gimp",
            "org.gimp.",
            "..gimp",
            "org.gimp.GIMP/../../x",
            "org.gimp.GIMP//stable",
            "org.7zip.App",
            "--user.a.b",
            "org.my-org.App",
            "org.gimp.GIMP ",
            "org.gimp.G\u{0406}MP",
        ] {
            assert!(!is_app_id(not), "{not}");
        }
    }
}
