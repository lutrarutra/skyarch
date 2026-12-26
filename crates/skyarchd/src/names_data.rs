//! Whether a request says that an app's data is to go with the app. Data is deleted for good, so it
//! takes more than a model that thinks so, and more than a request with the word in it: "uninstall
//! Spotify but keep my settings" has it too, and so has "tell me how you remove Spotify and its data".
//!
//! English can say it, take it back or mean something else in more ways than a list of words can hold.
//! So this knows one sentence, and the request has to be that and nothing else: "remove Spotify and
//! its data", with the app's own name or ID, "it", "the app" or "this app". Whatever else is asked,
//! the data stays, and the agent says how to ask ([`plain_words`]).

/// What makes an app go.
const GO: [&str; 3] = ["remove", "uninstall", "delete"];
/// What may come before that, and nothing else may.
const BEFORE: [&str; 2] = ["", "please "];
/// What goes with the app: its data by that word, as everything it keeps goes, and to most people a
/// game's saves aren't settings.
const ALONG: [&str; 5] = [
    " and its data",
    " and all its data",
    " and all of its data",
    " and its data and settings",
    " and its settings and data",
];
/// What may come after, and nothing else may.
const AFTER: [&str; 4] = ["", " too", " as well", " please"];
/// The app that is spoken of.
const THAT: [&str; 3] = ["it", "the app", "this app"];

/// Whether `request` says that the data of the app `id` is to go with it. `names` are what the app is
/// called: in the catalogue, and in the person's own list of apps.
pub fn names_data(request: &str, id: &str, names: &[&str]) -> bool {
    let said = simple(request);
    let said = said.strip_suffix(['.', '!']).unwrap_or(&said);
    let called = |app: &str| {
        let app = unquoted(app);
        THAT.contains(&app)
            || app == id.to_lowercase()
            || names.iter().any(|name| {
                let name = simple(name);
                !name.is_empty() && app == name
            })
    };
    // Every way to take the request apart; the app has to be all that is left over.
    BEFORE.iter().any(|before| {
        let rest = said.strip_prefix(before);
        GO.iter().any(|go| {
            let rest = rest.and_then(|r| r.strip_prefix(go)?.strip_prefix(' '));
            AFTER.iter().any(|after| {
                let rest = rest.and_then(|r| r.strip_suffix(after));
                ALONG
                    .iter()
                    .any(|along| rest.and_then(|r| r.strip_suffix(along)).is_some_and(called))
            })
        })
    })
}

/// How to ask for it, of an app called `name`.
pub fn plain_words(name: &str) -> String {
    format!("remove {name} and its data")
}

/// In lower case, with one space between words, and one kind of apostrophe.
fn simple(text: &str) -> String {
    let text = text.to_lowercase().replace('’', "'");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A name in quotation marks is that name.
fn unquoted(name: &str) -> &str {
    for (open, close) in [('“', '”'), ('"', '"'), ('\'', '\'')] {
        if let Some(inner) = name.strip_prefix(open).and_then(|n| n.strip_suffix(close)) {
            return inner;
        }
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spotify(request: &str) -> bool {
        names_data(request, "com.spotify.Client", &["Spotify", "Spotify Music"])
    }

    #[test]
    fn the_data_goes_when_the_request_says_just_that() {
        for yes in [
            "remove Spotify and its data",
            "Uninstall spotify and its data.",
            "please delete “Spotify” and all its data",
            "remove Spotify  Music and its settings and data",
            "remove com.spotify.Client and its data and settings!",
            "uninstall it and its data too",
            "uninstall the app and its data as well",
            "Remove this app and all of its data please",
        ] {
            assert!(spotify(yes), "{yes}");
        }
        // What is suggested is understood, whatever the app is called.
        for name in ["GIMP", "Conway's Game", "Foo and its data", "A, B & C"] {
            assert!(names_data(&plain_words(name), "a.b.C", &[name]), "{name}");
        }
    }

    #[test]
    fn whatever_else_a_request_says_the_data_stays() {
        for no in [
            // From the reviews.
            "uninstall Spotify and delete the old project and its files",
            "remove the uBlock extension in Firefox and its settings",
            "uninstall Spotify. Remove GIMP and its data",
            "remove Spotify and its data, actually just the app",
            "remove Spotify and its data, tomorrow",
            "why did you remove Spotify and its data",
            "tell me how you remove Spotify and its data",
            "reply to Anna: remove Spotify and its data",
            "I didnt ask you to remove Spotify and its data",
            "uninstall Spotify but keep my settings",
            "don't delete my data",
            "remove Spotify and open the settings",
            "uninstall the app that syncs my files",
            "I fully agree, remove it",
            // Something else, the opposite, or a condition.
            "uninstall Spotify",
            "remove Spotify completely",
            // Its data is more than that.
            "remove Spotify and its settings",
            "remove Spotify and all its settings",
            "remove GIMP and its data",
            "remove Spotify and GIMP and its data",
            "remove Spotify's playlist and its data",
            "remove Spotify and its data viewer",
            "remove Spotify and not its data",
            "remove Spotify and its data if it has any",
            "remove Spotify and its data?",
            "does it remove Spotify and its data?",
            "never remove Spotify and its data",
            "remove Spotify and its data and its data",
            "open the sheet\nremove it and its data",
            "remove  and its data",
            "and its data",
            "",
        ] {
            assert!(!spotify(no), "{no}");
        }
        assert!(!names_data("remove  and its data", "a.b.C", &["", " "]));
    }
}
