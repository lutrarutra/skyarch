//! The control socket: accepts connections, reads requests, hands them to the desktop thread and
//! writes the replies.

use std::fs::{self, DirBuilder};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use skyarch_tools::control::{self, Call, PROTOCOL, Reply, Request};

use crate::attachments::Attachment;
use crate::audit::{self, Peer};
use crate::chats::Chats;
use crate::commands;
use crate::desktop::Place;
use crate::develop;
use crate::harness::ChatChoice;
use crate::messages::{Message, Spoken};

/// The longest request line accepted.
const MAX_LINE: u64 = 1 << 20;

/// How often it is looked whether whoever waits for a reply is still there.
const LOOK: Duration = Duration::from_millis(500);

/// A request on its way to the desktop thread, with the way back for its reply.
#[derive(Debug)]
pub struct Job {
    /// The request.
    pub request: Request,
    /// Who sent it.
    pub peer: Peer,
    /// Where the reply goes.
    pub reply: Sender<Reply>,
    /// Set once whoever asked has gone and reads no reply.
    pub left: Arc<AtomicBool>,
    /// For a request in words, its number on the bus if it was given one when queued (the bus's
    /// `AskIn` returns it); otherwise it is numbered when taken up.
    pub asked: Option<u32>,
    /// The conversation it was asked in, if any: the agent keeps each one's earlier exchanges.
    pub chat: Option<String>,
    /// Who answers it, as chosen when it was asked, or why nobody can; `None`: as chosen when it is
    /// taken up. What is picked in the chat after it was sent is for the next one.
    pub choice: Option<Result<ChatChoice, String>>,
    /// Where the user was when they asked; `None`: where they are when it is taken up.
    pub place: Option<Place>,
    /// What came with it.
    pub attached: Vec<Attachment>,
}

/// Queues `message` as a request in words of its chat, with its number. False when the daemon is stopping.
pub fn ask(jobs: &Sender<Job>, chats: &Chats, message: Message) -> bool {
    let Message {
        number,
        chat,
        text,
        attached,
        skills,
        peer,
        choice,
        spoken,
    } = message;
    // Before anybody is told the number: a stop may come at once.
    chats.queue(number);
    chats.calls(number, &skills);
    let mut job = Job::in_words(number, text, peer, Some(chat), choice);
    job.attached = attached;
    if let Some(Spoken { place }) = spoken {
        job.request.actor = "voice".into();
        job.place = place.map(|place| *place);
    }
    let sent = jobs.send(job);
    if sent.is_err() {
        chats.drop_queued(number);
    }
    sent.is_ok()
}

impl Job {
    /// The request `asked` in words that came over the bus. Its reply goes nowhere: `Finished` carries it.
    pub fn in_words(
        asked: u32,
        text: String,
        peer: Peer,
        chat: Option<String>,
        choice: Option<Result<ChatChoice, String>>,
    ) -> Job {
        Job {
            request: Request {
                v: PROTOCOL,
                id: 0,
                actor: "bus".into(),
                call: Call::Ask { text, skill: None },
            },
            peer,
            reply: mpsc::channel().0,
            left: Arc::default(),
            asked: Some(asked),
            chat,
            choice,
            place: None,
            attached: Vec::new(),
        }
    }
}

/// Creates the socket in a directory only this user can enter. A socket left by a daemon that
/// is gone is replaced; one that still answers means a daemon is running, which is an error.
pub fn bind() -> io::Result<(UnixListener, PathBuf)> {
    let path =
        control::socket_path().ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
    let dir = path.parent().expect("the socket is in a directory");
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("another skyarchd is listening on {}", path.display()),
            ));
        }
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    Ok((listener, path))
}

/// Accepts connections forever, one thread each.
pub fn serve(listener: UnixListener, jobs: Sender<Job>) -> io::Result<()> {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(e) => {
                eprintln!("skyarchd: accept: {e}");
                continue;
            }
        };
        let jobs = jobs.clone();
        thread::spawn(move || {
            if let Err(e) = connection(stream, jobs) {
                eprintln!("skyarchd: connection: {e}");
            }
        });
    }
    Ok(())
}

fn connection(stream: UnixStream, jobs: Sender<Job>) -> io::Result<()> {
    let credentials = rustix::net::sockopt::socket_peercred(&stream)?;
    // The directory already keeps other users out; this holds even if it was made by hand.
    if credentials.uid != rustix::process::getuid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "connection from another user",
        ));
    }
    let pid = credentials.pid.as_raw_nonzero().get() as u32;
    let peer = Peer {
        pid,
        exe: fs::read_link(Path::new("/proc").join(pid.to_string()).join("exe")).ok(),
    };
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        let read = reader.by_ref().take(MAX_LINE).read_line(&mut line)?;
        if read == 0 {
            return Ok(());
        }
        if !line.ends_with('\n') && read as u64 == MAX_LINE {
            let reply = Reply::error(0, "request too long");
            return write_reply(&mut writer, &reply);
        }
        let reply = match serde_json::from_str::<Request>(&line) {
            Err(e) => Reply::error(0, format!("not a request: {e}")),
            Ok(request)
                if commands::is_a_commands(pid) && !develop::may_ask(pid, &request.call) =>
            {
                let refused = serde_json::json!({ "error": commands::NOT_FROM_A_COMMAND });
                audit::aside("refused", Some(&peer), refused);
                Reply::error(request.id, commands::NOT_FROM_A_COMMAND)
            }
            Ok(request) if request.v != control::PROTOCOL => Reply::error(
                request.id,
                format!(
                    "protocol version {} is not supported; skyarchd speaks {}",
                    request.v,
                    control::PROTOCOL
                ),
            ),
            Ok(request) => {
                let id = request.id;
                let (reply, answer) = mpsc::channel();
                let left = Arc::new(AtomicBool::new(false));
                let job = Job {
                    request,
                    peer: peer.clone(),
                    reply,
                    left: left.clone(),
                    asked: None,
                    chat: None,
                    choice: None,
                    place: None,
                    attached: Vec::new(),
                };
                if jobs.send(job).is_err() {
                    return Err(io::Error::other("the desktop thread is gone"));
                }
                loop {
                    match answer.recv_timeout(LOOK) {
                        Ok(reply) => break reply,
                        Err(RecvTimeoutError::Timeout) => {
                            left.store(has_left(&writer), Ordering::SeqCst);
                        }
                        Err(RecvTimeoutError::Disconnected) => {
                            break Reply::error(id, "the desktop thread stopped");
                        }
                    }
                }
            }
        };
        write_reply(&mut writer, &reply)?;
    }
}

/// Whether the other end is closed, and not only for writing.
fn has_left(stream: &UnixStream) -> bool {
    let mut ends = [PollFd::new(stream, PollFlags::empty())];
    let now = Timespec::default();
    poll(&mut ends, Some(&now)).is_ok() && ends[0].revents().contains(PollFlags::HUP)
}

fn write_reply(writer: &mut UnixStream, reply: &Reply) -> io::Result<()> {
    let mut line = serde_json::to_string(reply).expect("replies serialize");
    line.push('\n');
    writer.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::net::Shutdown;

    use super::*;

    #[test]
    fn one_who_waits_for_a_reply_is_still_there() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        assert!(!has_left(&ours));
        // Done asking, and still reading.
        theirs.shutdown(Shutdown::Write).unwrap();
        assert!(!has_left(&ours));
        drop(theirs);
        assert!(has_left(&ours));
    }
}
