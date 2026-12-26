//! What isn't in Flathub's own files: some apps may not be passed on, so Flatpak fetches the program
//! itself from its vendor when it installs one ("extra data"), and checks it against the sum in the
//! signed metadata.

use serde::{Deserialize, Serialize};

use crate::metadata::Metadata;

/// The group of the metadata that names it.
const GROUP: &str = "Extra Data";

/// What is fetched from elsewhere for one of the parts of an install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Elsewhere {
    /// The part, as Flatpak names it.
    pub part: String,
    /// The servers.
    pub hosts: Vec<String>,
    /// How much, in bytes. Flatpak doesn't count it in the size of the download.
    pub size: u64,
}

impl Elsewhere {
    /// What `metadata` of `part` has fetched from elsewhere, if anything.
    pub fn of(part: &str, metadata: &Metadata) -> Option<Elsewhere> {
        let mut found = Elsewhere {
            part: part.to_owned(),
            hosts: Vec::new(),
            size: 0,
        };
        for (key, value) in metadata.group(GROUP) {
            // One source has plain keys; of several each has an ending of its own.
            if key.starts_with("uri") {
                let host = host(&value.text);
                if !found.hosts.contains(&host) {
                    found.hosts.push(host);
                }
            } else if key.starts_with("size") {
                found.size = found.size.saturating_add(value.text.parse().unwrap_or(0));
            }
        }
        (!found.hosts.is_empty()).then_some(found)
    }
}

/// The server in `url`: what comes after an `@`, if there is one, as a name before it is only a name.
fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let server = rest.split(['/', '?', '#', '\\']).next().unwrap_or(rest);
    let server = server.rsplit('@').next().unwrap_or(server);
    server.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_are_named_as_they_are() {
        for (url, is) in [
            ("https://dl.google.com/linux/x.deb", "dl.google.com"),
            ("https://dl.google.com@evil.example/x", "evil.example"),
            ("https://evil.example/dl.google.com", "evil.example"),
            ("https://evil.example?dl.google.com/", "evil.example"),
            ("HTTPS://Files.Example:8443/x", "files.example:8443"),
        ] {
            assert_eq!(host(url), is, "{url}");
        }
    }

    #[test]
    fn several_sources_are_counted_together() {
        let metadata = Metadata::of(&[
            ("Extra Data", "uri", "https://a.example/1"),
            ("Extra Data", "size", "10"),
            ("Extra Data", "uri2", "https://b.example/1"),
            ("Extra Data", "size2", "5"),
            ("Extra Data", "uri3", "https://a.example/2"),
            ("Extra Data", "NoRuntime", "true"),
        ]);
        let found = Elsewhere::of("app/x/y/z", &metadata).unwrap();
        assert_eq!(found.hosts, ["a.example", "b.example"]);
        assert_eq!(found.size, 15);
        assert_eq!(Elsewhere::of("app/x/y/z", &Metadata::default()), None);
    }
}
