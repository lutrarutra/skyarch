//! Web addresses from what people say: "open example.com" is an address, "google arch linux wiki"
//! a search, and "visit arch linux wiki" the site a search finds first.
//!
//! Searches without a named engine go to [`DEFAULT_ENGINE`]; a setting comes later.

/// A web search engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// Google, for "google …" and "search google for …".
    Google,
    /// DuckDuckGo: the default, and what finds a site by its name (see [`first_result`]).
    DuckDuckGo,
}

/// The engine for searches that name none: "search the web for …", "look up …".
pub const DEFAULT_ENGINE: Engine = Engine::DuckDuckGo;

/// The address of a search for `query`.
pub fn search(engine: Engine, query: &str) -> String {
    let base = match engine {
        Engine::Google => "https://www.google.com/search?q=",
        Engine::DuckDuckGo => "https://duckduckgo.com/?q=",
    };
    format!("{base}{}", encode(query.trim()))
}

/// The address that leads to the first result of a search for `query`: DuckDuckGo's `\` query,
/// which redirects there. "arch linux wiki" goes to wiki.archlinux.org.
pub fn first_result(query: &str) -> String {
    format!(
        "https://duckduckgo.com/?q={}",
        encode(&format!("\\{}", query.trim()))
    )
}

/// Endings that make `name.ending` a file rather than a host.
const FILE_ENDINGS: [&str; 22] = [
    "txt", "md", "pdf", "png", "jpg", "jpeg", "gif", "svg", "webp", "doc", "docx", "odt", "xls",
    "xlsx", "ods", "csv", "json", "toml", "yaml", "rs", "py", "sh",
];

/// `text` as a web address, if it is one: `https://…` and `http://…` as they are, and a host
/// name such as `example.com` or `wiki.archlinux.org/title/Hyprland` with `https://` in front.
/// Words with spaces, and file names such as `notes.txt`, are not addresses.
pub fn address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = text.to_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return (text.len() > lower.find("//")? + 2).then(|| text.to_owned());
    }
    let host = lower.split(['/', '?', '#']).next()?;
    let host = host.split_once(':').map_or(host, |(name, _port)| name);
    let labels: Vec<&str> = host.split('.').collect();
    let well_formed = labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    let ending = labels.last()?;
    let top_level = ending.len() >= 2 && ending.chars().all(|c| c.is_ascii_alphabetic());
    (well_formed && top_level && !FILE_ENDINGS.contains(ending)).then(|| format!("https://{text}"))
}

/// Encodes a search query for a URL's query string: letters, digits and `-_.~` stay, a space is
/// `+`, anything else is percent-encoded UTF-8.
fn encode(query: &str) -> String {
    let mut out = String::with_capacity(query.len() * 3);
    for byte in query.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(
            address("example.com").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            address("wiki.archlinux.org/title/Hyprland").as_deref(),
            Some("https://wiki.archlinux.org/title/Hyprland")
        );
        assert_eq!(
            address("http://localhost:8080/x").as_deref(),
            Some("http://localhost:8080/x")
        );
        assert_eq!(
            address("Example.com:8443").as_deref(),
            Some("https://Example.com:8443")
        );
        for not in [
            "arch linux wiki",
            "firefox",
            "notes.txt",
            "v1.2",
            "https://",
            "-a.com",
            "a..com",
        ] {
            assert_eq!(address(not), None, "{not}");
        }
    }

    #[test]
    fn searches() {
        assert_eq!(
            search(Engine::Google, " arch linux wiki "),
            "https://www.google.com/search?q=arch+linux+wiki"
        );
        assert_eq!(
            search(Engine::DuckDuckGo, "c++ & rust: größe"),
            "https://duckduckgo.com/?q=c%2B%2B+%26+rust%3A+gr%C3%B6%C3%9Fe"
        );
        assert_eq!(
            first_result("arch linux wiki"),
            "https://duckduckgo.com/?q=%5Carch+linux+wiki"
        );
    }
}
