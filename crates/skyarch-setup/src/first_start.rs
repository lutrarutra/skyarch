//! The first start of a computer that came with skyarch on its disk (docs/first-start.md): the window's way through its
//! pages, and the service that makes the account (`skyarch-first-startd`), over its socket.
//!
//! The pages are the installer's, but for those about the disk.

use std::io::{self, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::flow::{Flow, Page as _};
use crate::install::{Answers, InstallPage};
use crate::install1::{Refused, secrets_json};

pub const SOCKET: &str = "/run/skyarch-first-start/socket";

/// How long a service that isn't there is waited for.
const PATIENCE: Duration = Duration::from_secs(5);

/// The pages, the one for the password last: from there the account is made.
const PAGES: [InstallPage; 4] = [
    InstallPage::Locale,
    InstallPage::Network,
    InstallPage::Timezone,
    InstallPage::User,
];

/// The way through the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way(Flow<InstallPage>);

impl Way {
    pub fn new() -> Way {
        Way(Flow::new(PAGES.to_vec(), PAGES[0]).expect("the window has pages"))
    }

    pub fn flow(&self) -> &Flow<InstallPage> {
        &self.0
    }

    pub fn page(&self) -> InstallPage {
        self.0.page()
    }

    /// Whether the person has been through `page`.
    pub fn is_done(&self, page: InstallPage) -> bool {
        PAGES.iter().take(self.0.number() - 1).any(|p| *p == page)
    }

    /// To the next page; not to the networks when `online` already. False on the last.
    pub fn next(&mut self, online: bool) -> bool {
        self.0
            .advance(|page| online && page == InstallPage::Network)
    }

    pub fn back(&mut self) {
        self.0.back();
    }

    /// To the page an answer belongs to.
    pub fn go(&mut self, page: InstallPage) {
        self.0.go(page);
    }
}

impl Default for Way {
    fn default() -> Way {
        Way::new()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Reply {
    made: bool,
    page: String,
    why: String,
}

/// Has the account made. It takes some seconds, and is there when this returns; or a word for the page it belongs to.
pub fn make(socket: &Path, answers: &Answers, password: &str) -> Result<(), Refused> {
    let nowhere = |words: String| Refused { page: None, words };
    let Some(answers) = answers.first_json() else {
        return Err(Refused {
            page: Some(InstallPage::Locale),
            words: "Choose a keyboard.".into(),
        });
    };
    let reply = ask(socket, &answers, password).map_err(|e| {
        eprintln!("skyarch-first-start: {}: {e}", socket.display());
        nowhere("Setting it up was interrupted. Try it again.".into())
    })?;
    if reply.made {
        return Ok(());
    }
    Err(Refused {
        page: InstallPage::parse(&reply.page).filter(|page| PAGES.contains(page)),
        words: reply.why,
    })
}

/// It is started anew if it ended without having made an account: that is waited for.
fn connect(socket: &Path) -> io::Result<UnixStream> {
    let until = Instant::now() + PATIENCE;
    loop {
        match UnixStream::connect(socket) {
            Err(_) if Instant::now() < until => std::thread::sleep(PATIENCE / 20),
            end => return end,
        }
    }
}

/// The answers in a line, then the password as the installer has it, then nothing more.
fn ask(socket: &Path, answers: &str, password: &str) -> io::Result<Reply> {
    let mut stream = connect(socket)?;
    stream.write_all(format!("{answers}\n").as_bytes())?;
    stream.write_all(&secrets_json(password, None)?)?;
    stream.shutdown(Shutdown::Write)?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply)?;
    Ok(serde_json::from_slice(&reply)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    use skyarch_system::regions::Xkb;

    #[test]
    fn the_way_leads_to_the_name_and_password() {
        let mut way = Way::new();
        let mut seen = vec![way.page()];
        while way.next(false) {
            seen.push(way.page());
        }
        assert_eq!(seen, PAGES);
        assert!(way.is_done(InstallPage::Network) && !way.is_done(InstallPage::User));

        // With a cable nothing is asked about networks, on the way back neither.
        let mut way = Way::new();
        assert!(way.next(true) && way.page() == InstallPage::Timezone);
        way.back();
        assert_eq!(way.page(), InstallPage::Locale);

        // An answer that was refused is on an earlier page, and from there it goes on.
        while way.next(true) {}
        way.go(InstallPage::Timezone);
        assert!(way.next(true) && way.page() == InstallPage::User);
        assert!(!way.next(true));
    }

    fn answers() -> Answers {
        Answers {
            locale: "en_GB.UTF-8".into(),
            keyboard: Some(Xkb {
                layout: "gb".into(),
                variant: "mac".into(),
                options: "",
            }),
            user: "ada".into(),
            timezone: "Europe/London".into(),
            ..Answers::default()
        }
    }

    /// Asks a service that hears what was said and answers with `reply`.
    fn told(name: &str, reply: &'static str) -> (Result<(), Refused>, String) {
        let id = std::process::id();
        let socket = std::env::temp_dir().join(format!("skyarch-first-{name}-{id}"));
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let service = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut said = String::new();
            stream.read_to_string(&mut said).unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
            said
        });
        let made = make(&socket, &answers(), "a \"b\" ä");
        std::fs::remove_file(&socket).unwrap();
        (made, service.join().unwrap())
    }

    #[test]
    fn the_service_hears_the_answers_and_then_the_password() {
        let (made, said) = told("made", r#"{"made": true, "page": "", "why": ""}"#);
        assert_eq!(made, Ok(()));
        let (answers, secret) = said.split_once('\n').unwrap();
        let answers: serde_json::Value = serde_json::from_str(answers).unwrap();
        assert_eq!(
            answers,
            serde_json::json!({
                "user": "ada", "host": "skyarch", "locale": "en_GB.UTF-8",
                "keyboard": { "layout": "gb", "variant": "mac" }, "timezone": "Europe/London",
            })
        );
        let secret: serde_json::Value = serde_json::from_str(secret).unwrap();
        assert_eq!(secret, serde_json::json!({ "password": "a \"b\" ä" }));
    }

    #[test]
    fn a_refusal_names_its_page_and_silence_none() {
        let (made, _) = told("page", r#"{"made": false, "page": "user", "why": "No."}"#);
        let refused = |page, words: &str| {
            Err(Refused {
                page,
                words: words.into(),
            })
        };
        assert_eq!(made, refused(Some(InstallPage::User), "No."));
        let (made, _) = told("disk", r#"{"made": false, "page": "disk", "why": "No."}"#);
        assert_eq!(made, refused(None, "No."));
        // It was ended in the middle, or isn't there.
        for made in [
            told("silent", "").0,
            make(Path::new("/nowhere"), &answers(), "x"),
        ] {
            assert_eq!(made.unwrap_err().page, None);
        }
    }
}
