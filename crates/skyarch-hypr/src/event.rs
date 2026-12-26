use std::io::{self, BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::{Address, Error, Instance, Result};

/// A change Hyprland reports on its event socket.
///
/// Hyprland sends several changes twice, in an older form and a newer `v2` form with more
/// detail (`activewindow` and `activewindowv2`, for example). Only the more precise form becomes
/// an event here, so each change arrives once. Events this crate doesn't model arrive as
/// [`Event::Other`] with their raw name and data.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    /// A window was mapped (`openwindow`).
    WindowOpened {
        /// The new window.
        address: Address,
        /// Name of its workspace.
        workspace: String,
        /// Its class.
        class: String,
        /// Its title.
        title: String,
    },
    /// A window was closed (`closewindow`).
    WindowClosed {
        /// The window that closed.
        address: Address,
    },
    /// Keyboard focus moved to a window, or to none (`activewindowv2`).
    WindowFocused {
        /// The focused window; `None` when no window has focus.
        address: Option<Address>,
    },
    /// A window's title changed (`windowtitlev2`).
    WindowTitle {
        /// The window.
        address: Address,
        /// Its new title.
        title: String,
    },
    /// A window moved to another workspace (`movewindowv2`).
    WindowMoved {
        /// The window.
        address: Address,
        /// ID of the workspace it moved to.
        workspace_id: i64,
        /// Name of that workspace.
        workspace: String,
    },
    /// A window asks for attention (`urgent`): an app that wants the person, such as one that
    /// finished a long job or tried to raise itself.
    Urgent {
        /// The window.
        address: Address,
    },
    /// A window started or stopped floating (`changefloatingmode`).
    WindowFloating {
        /// The window.
        address: Address,
        /// Whether it floats now.
        floating: bool,
    },
    /// A window entered or left fullscreen (`fullscreen`).
    Fullscreen {
        /// Whether fullscreen is now on.
        on: bool,
    },
    /// The focused workspace changed (`workspacev2`).
    WorkspaceFocused {
        /// Its ID.
        id: i64,
        /// Its name.
        name: String,
    },
    /// A workspace was created (`createworkspacev2`).
    WorkspaceCreated {
        /// Its ID.
        id: i64,
        /// Its name.
        name: String,
    },
    /// A workspace was removed (`destroyworkspacev2`).
    WorkspaceDestroyed {
        /// Its ID.
        id: i64,
        /// Its name.
        name: String,
    },
    /// Focus moved to another monitor (`focusedmonv2`).
    MonitorFocused {
        /// The monitor's name.
        monitor: String,
        /// The workspace shown on it.
        workspace: String,
    },
    /// A monitor was connected (`monitoraddedv2`).
    MonitorAdded {
        /// Its ID.
        id: i64,
        /// Its connector name.
        name: String,
        /// Make, model and serial.
        description: String,
    },
    /// A monitor was disconnected (`monitorremovedv2`).
    MonitorRemoved {
        /// Its ID.
        id: i64,
        /// Its connector name.
        name: String,
        /// Make, model and serial.
        description: String,
    },
    /// A client started or stopped capturing the screen (`screencastv2`).
    Screencast {
        /// Whether capture is now running.
        active: bool,
        /// What is captured, as Hyprland reports it (monitor, window or region).
        owner: String,
        /// The captured monitor's name or window's title.
        target: String,
    },
    /// The pointer is at a place of a window whose application asks for the plain arrow there
    /// (`underpointer`, of `hyprland-skyarch`): what is there? Answered with [`Instance::hand_over`].
    UnderPointer(UnderPointer),
    /// The config finished reloading (`configreloaded`).
    ConfigReloaded,
    /// An event this crate doesn't model, or one whose data didn't parse.
    Other {
        /// The event name.
        name: String,
        /// The raw data after `>>`.
        data: String,
    },
}

/// Where the pointer is, in its window's coordinates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnderPointer {
    /// The window.
    pub address: Address,
    /// The number of the question.
    pub serial: u32,
    /// It is in a popup of the window.
    pub popup: bool,
    /// The place.
    pub at: [i32; 2],
    /// What the application drew anew around the pointer since that came there, the smallest first: left edge, top
    /// edge, width and height.
    pub drawn: Vec<[i32; 4]>,
}

impl UnderPointer {
    fn parse(data: &str) -> Option<UnderPointer> {
        let (address, numbers) = data.split_once(',')?;
        let numbers: Vec<i64> = numbers
            .split(',')
            .map(|n| n.parse().ok())
            .collect::<Option<_>>()?;
        let ([serial, popup, x, y], drawn) = numbers.split_first_chunk()?;
        let short = |n: &i64| i32::try_from(*n).ok();
        let (boxes, rest) = drawn.as_chunks::<4>();
        rest.is_empty().then_some(())?;
        Some(UnderPointer {
            address: address.parse().ok()?,
            serial: u32::try_from(*serial).ok()?,
            popup: *popup != 0,
            at: [short(x)?, short(y)?],
            drawn: boxes
                .iter()
                .map(|[x, y, w, h]| Some([short(x)?, short(y)?, short(w)?, short(h)?]))
                .collect::<Option<_>>()?,
        })
    }
}

/// Older forms of events whose `v2` form carries the same change with more detail.
const SUPERSEDED: &[&str] = &[
    "activewindow",
    "windowtitle",
    "movewindow",
    "workspace",
    "createworkspace",
    "destroyworkspace",
    "moveworkspace",
    "focusedmon",
    "monitoradded",
    "monitorremoved",
    "activespecial",
    "screencast",
];

impl Event {
    /// Parses one line from the event socket (`name>>data`, without the newline). Returns `None`
    /// for the older form of an event that also arrives in its `v2` form.
    pub fn parse(line: &str) -> Option<Event> {
        let (name, data) = line.split_once(">>").unwrap_or((line, ""));
        if SUPERSEDED.contains(&name) {
            return None;
        }
        Some(
            Event::parse_known(name, data).unwrap_or_else(|| Event::Other {
                name: name.to_owned(),
                data: data.to_owned(),
            }),
        )
    }

    fn parse_known(name: &str, data: &str) -> Option<Event> {
        let address = |s: &str| s.parse::<Address>().ok();
        let flag = |s: &str| match s {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        };
        let id_and_name = || {
            let (id, name) = data.split_once(',')?;
            Some((id.parse().ok()?, name.to_owned()))
        };
        let monitor = || {
            let mut parts = data.splitn(3, ',');
            let id = parts.next()?.parse().ok()?;
            let name = parts.next()?.to_owned();
            let description = parts.next().unwrap_or_default().to_owned();
            Some((id, name, description))
        };
        Some(match name {
            "openwindow" => {
                // The title comes last and may itself contain commas.
                let mut parts = data.splitn(4, ',');
                Event::WindowOpened {
                    address: address(parts.next()?)?,
                    workspace: parts.next()?.to_owned(),
                    class: parts.next()?.to_owned(),
                    title: parts.next().unwrap_or_default().to_owned(),
                }
            }
            "closewindow" => Event::WindowClosed {
                address: address(data)?,
            },
            "activewindowv2" => Event::WindowFocused {
                address: if data.is_empty() {
                    None
                } else {
                    Some(address(data)?)
                },
            },
            "windowtitlev2" => {
                let (window, title) = data.split_once(',')?;
                Event::WindowTitle {
                    address: address(window)?,
                    title: title.to_owned(),
                }
            }
            "movewindowv2" => {
                let mut parts = data.splitn(3, ',');
                Event::WindowMoved {
                    address: address(parts.next()?)?,
                    workspace_id: parts.next()?.parse().ok()?,
                    workspace: parts.next()?.to_owned(),
                }
            }
            "urgent" => Event::Urgent {
                address: address(data)?,
            },
            "changefloatingmode" => {
                let (window, floating) = data.split_once(',')?;
                Event::WindowFloating {
                    address: address(window)?,
                    floating: flag(floating)?,
                }
            }
            "fullscreen" => Event::Fullscreen { on: flag(data)? },
            "workspacev2" => {
                let (id, name) = id_and_name()?;
                Event::WorkspaceFocused { id, name }
            }
            "createworkspacev2" => {
                let (id, name) = id_and_name()?;
                Event::WorkspaceCreated { id, name }
            }
            "destroyworkspacev2" => {
                let (id, name) = id_and_name()?;
                Event::WorkspaceDestroyed { id, name }
            }
            "focusedmonv2" => {
                let (monitor, workspace) = data.split_once(',')?;
                Event::MonitorFocused {
                    monitor: monitor.to_owned(),
                    workspace: workspace.to_owned(),
                }
            }
            "monitoraddedv2" => {
                let (id, name, description) = monitor()?;
                Event::MonitorAdded {
                    id,
                    name,
                    description,
                }
            }
            "monitorremovedv2" => {
                let (id, name, description) = monitor()?;
                Event::MonitorRemoved {
                    id,
                    name,
                    description,
                }
            }
            "screencastv2" => {
                let mut parts = data.splitn(3, ',');
                Event::Screencast {
                    active: flag(parts.next()?)?,
                    owner: parts.next()?.to_owned(),
                    target: parts.next().unwrap_or_default().to_owned(),
                }
            }
            "underpointer" => Event::UnderPointer(UnderPointer::parse(data)?),
            "configreloaded" => Event::ConfigReloaded,
            _ => return None,
        })
    }
}

/// The live event stream of a Hyprland instance. As an iterator, each item blocks until Hyprland
/// reports the next change, and the stream ends when Hyprland closes the socket;
/// [`EventStream::next_before`] waits only until a deadline.
#[derive(Debug)]
pub struct EventStream {
    reader: BufReader<UnixStream>,
    socket: PathBuf,
    /// The line being read; kept across a timeout so a half-received line isn't lost.
    line: Vec<u8>,
}

impl EventStream {
    /// Connects to the instance's event socket. Events that happen after this returns are
    /// delivered, so connect before causing the change you want to wait for.
    pub fn connect(instance: &Instance) -> Result<EventStream> {
        let socket = instance.event_socket();
        let stream = UnixStream::connect(&socket).map_err(|source| Error::Io {
            socket: socket.clone(),
            source,
        })?;
        Ok(EventStream {
            reader: BufReader::new(stream),
            socket,
            line: Vec::new(),
        })
    }

    /// The next event, or `None` once `deadline` passes without one.
    pub fn next_before(&mut self, deadline: Instant) -> Result<Option<Event>> {
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Ok(None);
            };
            if remaining.is_zero() {
                return Ok(None);
            }
            self.set_timeout(Some(remaining))?;
            match self.read_line() {
                Ok(Some(Some(event))) => return Ok(Some(event)),
                Ok(Some(None)) => continue,
                Ok(None) => return Err(self.closed()),
                Err(source)
                    if matches!(
                        source.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(source) => return Err(self.io(source)),
            }
        }
    }

    fn set_timeout(&self, timeout: Option<Duration>) -> Result<()> {
        self.reader
            .get_ref()
            .set_read_timeout(timeout)
            .map_err(|source| self.io(source))
    }

    /// Reads one complete line. `Ok(None)` at the end of the stream; `Ok(Some(None))` for a line
    /// that yields no event (an older duplicate form).
    fn read_line(&mut self) -> io::Result<Option<Option<Event>>> {
        loop {
            let read = self.reader.read_until(b'\n', &mut self.line)?;
            if read == 0 {
                return Ok(None);
            }
            if self.line.ends_with(b"\n") {
                let text = String::from_utf8_lossy(&self.line);
                let event = Event::parse(text.trim_end_matches('\n'));
                self.line.clear();
                return Ok(Some(event));
            }
        }
    }

    fn io(&self, source: io::Error) -> Error {
        Error::Io {
            socket: self.socket.clone(),
            source,
        }
    }

    fn closed(&self) -> Error {
        self.io(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Hyprland closed the event socket",
        ))
    }
}

impl Iterator for EventStream {
    type Item = Result<Event>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Err(error) = self.set_timeout(None) {
            return Some(Err(error));
        }
        loop {
            match self.read_line() {
                Ok(Some(Some(event))) => return Some(Ok(event)),
                Ok(Some(None)) => continue,
                Ok(None) => return None,
                Err(source) => return Some(Err(self.io(source))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENTS: &str = include_str!("../tests/fixtures/hyprland-0.57.2/events.txt");

    #[test]
    fn recorded_session_parses_to_one_event_per_change() {
        let events: Vec<Event> = EVENTS.lines().filter_map(Event::parse).collect();
        let probe = Address(0x55df_5217_dcb0);
        let shell = Address(0x55df_520b_f510);
        assert_eq!(
            events,
            vec![
                // `windowtitle` (address only) is dropped; `windowtitlev2` carries the title.
                Event::WindowTitle {
                    address: probe,
                    title: "probe".into()
                },
                Event::WindowOpened {
                    address: probe,
                    workspace: "1".into(),
                    class: "kitty".into(),
                    title: "probe".into()
                },
                Event::WindowFocused {
                    address: Some(probe)
                },
                Event::WorkspaceCreated {
                    id: 2,
                    name: "2".into()
                },
                Event::WindowFocused { address: None },
                Event::WorkspaceFocused {
                    id: 2,
                    name: "2".into()
                },
                Event::WindowFocused {
                    address: Some(probe)
                },
                Event::WorkspaceFocused {
                    id: 1,
                    name: "1".into()
                },
                Event::WorkspaceDestroyed {
                    id: 2,
                    name: "2".into()
                },
                Event::WindowClosed { address: probe },
                Event::WindowFocused {
                    address: Some(shell)
                },
            ]
        );
    }

    #[test]
    fn urgent_names_the_window() {
        assert_eq!(
            Event::parse("urgent>>55df5217dcb0"),
            Some(Event::Urgent {
                address: Address(0x55df_5217_dcb0)
            })
        );
    }

    #[test]
    fn what_is_under_the_pointer_is_asked_with_what_was_drawn_there() {
        let asked = |data: &str| Event::parse(&format!("underpointer>>{data}"));
        let question = |popup, drawn: &[[i32; 4]]| {
            Some(Event::UnderPointer(UnderPointer {
                address: Address(0x55df_5217_dcb0),
                serial: 7,
                popup,
                at: [40, -2],
                drawn: drawn.to_vec(),
            }))
        };
        assert_eq!(asked("55df5217dcb0,7,0,40,-2"), question(false, &[]));
        assert_eq!(
            asked("55df5217dcb0,7,1,40,-2,30,-10,24,24,0,-12,200,40"),
            question(true, &[[30, -10, 24, 24], [0, -12, 200, 40]])
        );
        for broken in ["55df5217dcb0,7,0,40", "55df5217dcb0,7,0,40,2,30,10,24", ""] {
            assert!(
                matches!(asked(broken), Some(Event::Other { .. })),
                "{broken}"
            );
        }
    }

    #[test]
    fn titles_may_contain_commas() {
        assert_eq!(
            Event::parse("openwindow>>abc,3,firefox,Inbox, 3 unread — Mozilla Firefox"),
            Some(Event::WindowOpened {
                address: Address(0xabc),
                workspace: "3".into(),
                class: "firefox".into(),
                title: "Inbox, 3 unread — Mozilla Firefox".into()
            })
        );
        assert_eq!(
            Event::parse("windowtitlev2>>abc,a, b"),
            Some(Event::WindowTitle {
                address: Address(0xabc),
                title: "a, b".into()
            })
        );
    }

    #[test]
    fn unknown_and_malformed_events_are_kept_raw() {
        assert_eq!(
            Event::parse("bell>>"),
            Some(Event::Other {
                name: "bell".into(),
                data: String::new()
            })
        );
        assert_eq!(
            Event::parse("closewindow>>not-hex"),
            Some(Event::Other {
                name: "closewindow".into(),
                data: "not-hex".into()
            })
        );
    }
}
