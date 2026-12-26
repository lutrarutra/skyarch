//! A stand-in for polkit's helper, for the tests: it speaks as the helper does and checks nothing.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use crate::agent::{Ask, Reply};
use crate::{Person, Places, Request, Secret};

pub fn secret(text: &str) -> Secret {
    Secret::new(text.into()).expect("a password PAM can be given")
}

/// A folder of the test's own, gone with it.
#[derive(Debug)]
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Folder {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("skyarch-polkit-{}-{id}", std::process::id()));
        fs::create_dir(&path).expect("a folder for the test");
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A helper that is a shell script, and no socket.
pub struct Script {
    pub places: Places,
    _folder: Folder,
    /// One at a time: a program can't be started while a process that another test is just starting
    /// still has it open for writing.
    _alone: MutexGuard<'static, ()>,
}

pub fn program(script: &str) -> Script {
    static ALONE: Mutex<()> = Mutex::new(());
    let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let folder = Folder::new();
    let program = folder.0.join("helper");
    // Written by another process: a program that some other test starts just now would inherit the file, open
    // for writing, and until it runs nobody could start the script ("Text file busy").
    let mut writes = Command::new("/bin/sh")
        .args(["-c", "cat > \"$0\""])
        .arg(&program)
        .stdin(Stdio::piped())
        .spawn()
        .expect("a shell");
    let mut input = writes.stdin.take().expect("its input");
    write!(input, "#!/bin/sh\n{script}").expect("the script");
    drop(input);
    assert!(writes.wait().expect("the shell").success());
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).expect("the script's mode");
    Script {
        places: Places {
            socket: folder.0.join("no-socket"),
            program,
        },
        _folder: folder,
        _alone: alone,
    }
}

/// One connection as the stand-in sees it.
pub struct Connection {
    reads: BufReader<UnixStream>,
    writes: UnixStream,
    heard: Arc<Mutex<Vec<String>>>,
}

impl Connection {
    pub fn says(&mut self, line: &str) {
        let _ = writeln!(self.writes, "{line}");
    }

    /// The answer to `line`; empty when none comes.
    pub fn asks(&mut self, line: &str) -> String {
        self.says(line);
        self.hears()
    }

    fn hears(&mut self) -> String {
        let mut line = String::new();
        if self.reads.read_line(&mut line).is_ok_and(|n| n > 0) {
            let line = line.trim_end_matches('\n').to_owned();
            self.heard.lock().unwrap().push(line.clone());
            return line;
        }
        String::new()
    }
}

/// The helper behind its socket.
pub struct Pam {
    _folder: Folder,
    pub places: Places,
    heard: Arc<Mutex<Vec<String>>>,
    over: Receiver<()>,
}

impl Pam {
    /// `check` is what PAM does: whether it lets the person in.
    pub fn new(check: impl Fn(&mut Connection) -> bool + Send + 'static) -> Pam {
        let folder = Folder::new();
        let places = Places {
            socket: folder.0.join("socket"),
            program: "/nonexistent/helper".into(),
        };
        let listener = UnixListener::bind(&places.socket).expect("the socket");
        let heard: Arc<Mutex<Vec<String>>> = Arc::default();
        let (done, over) = mpsc::channel();
        let hears = heard.clone();
        // Goes on until the test's program ends.
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut connection = Connection {
                    reads: BufReader::new(stream.try_clone().expect("the connection")),
                    writes: stream,
                    heard: hears.clone(),
                };
                connection.hears();
                connection.hears();
                let word = if check(&mut connection) {
                    "SUCCESS"
                } else {
                    "FAILURE"
                };
                connection.says(word);
                let _ = done.send(());
            }
        });
        Pam {
            _folder: folder,
            places,
            heard,
            over,
        }
    }

    /// One that asks for a password, and lets in who has this one.
    pub fn password(password: &'static str) -> Pam {
        Pam::new(move |pam| pam.asks("PAM_PROMPT_ECHO_OFF Password: ") == password)
    }

    /// Every line it was told.
    pub fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    /// Waits until a check has ended.
    pub fn ended(&self, wait: Duration) {
        self.over.recv_timeout(wait).expect("the check to end");
    }
}

/// A request with this ID, and what is answered to it.
pub fn asked(id: u64) -> (Box<Ask>, async_channel::Receiver<Reply>) {
    let (reply, answered) = async_channel::bounded(1);
    let request = Request {
        action: "ai.skyarch.test".into(),
        message: "Install a package".into(),
        asker: None,
        service: None,
        command: None,
        person: Person {
            name: "sky".into(),
            uid: 1000,
            me: true,
        },
        cookie: format!("cookie-{id}"),
    };
    (Box::new(Ask { id, request, reply }), answered)
}
