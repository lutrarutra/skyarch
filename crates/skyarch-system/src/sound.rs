//! Outputs, microphones and their volumes, through the PulseAudio protocol: what PipeWire's
//! `pipewire-pulse` answers, and what volume controls speak. Read and written in plain Rust (the
//! `pulseaudio` crate), with no library of the sound server's. WirePlumber keeps the volumes and
//! which device is the default over a restart.

use std::ffi::{CStr, CString};
use std::fmt;
use std::io::{BufRead, BufReader, ErrorKind};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use async_io::{Async, Timer, block_on};
use futures_lite::FutureExt;
use pulseaudio::protocol::port_info::PortInfo;
use pulseaudio::protocol::stream::{BufferAttr, StreamFlags};
use pulseaudio::protocol::{
    self, AuthParams, AuthReply, ChannelMap, ChannelVolume, Command, CommandReply, Prop, Props,
    PulseError, RecordStreamParams, SampleFormat, SampleSpec, ServerInfo, SetClientNameReply,
    SetDeviceMuteParams, SetDeviceVolumeParams, SinkInfoList, SourceInfo, SourceInfoList,
    SourceOutputInfoList, SubscriptionEventFacility, SubscriptionMask, Volume,
};
use pulseaudio::{Client, RecordStream};

use crate::Error;

/// The longest the sound server may take to answer.
const TIMEOUT: Duration = Duration::from_secs(2);
/// The longest between two tries to find a sound server that isn't there.
const RETRY: Duration = Duration::from_secs(60);
/// PipeWire's stand-in when there is no output at all.
const NO_OUTPUT: &str = "auto_null";
/// The sound server as an [`Error`] names it.
const NAME: &str = "The sound server (PipeWire)";

/// What there is to hear with and to speak into.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sound {
    pub outputs: Vec<Device>,
    pub microphones: Vec<Device>,
    /// The programs that listen to a microphone now, each once and as it calls itself, which
    /// nobody checks. That there is one is the sound server's own word.
    pub listening: Vec<String>,
}

impl Sound {
    /// The programs that listen, for the person. They name themselves, so it says no more than that.
    pub fn who_listens(&self) -> String {
        /// How many are named, and how much of a name.
        const MOST: usize = 6;
        const NAME: usize = 60;
        let names = self.listening.iter().take(MOST).map(|name| {
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            match name.is_empty() {
                true => "a program without a name".to_owned(),
                false => name.chars().take(NAME).collect(),
            }
        });
        let names: Vec<String> = names.collect();
        match self.listening.len() - names.len() {
            _ if names.is_empty() => "No program listens to the microphone now.".to_owned(),
            0 => format!("Listening now: {}", names.join(", ")),
            more => format!("Listening now: {} and {more} more", names.join(", ")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Output,
    Microphone,
}

/// An output or a microphone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub kind: Kind,
    /// What the sound server calls it: the same each time it's plugged in.
    pub id: String,
    pub name: String,
    /// What of it is in use, where it has several: "Headphones". Empty where it doesn't say.
    pub port: String,
    /// Whether it's the one programs use that don't choose.
    pub default: bool,
    pub muted: bool,
    /// 100 is its full level; more is amplified, which is shown but never set here.
    pub percent: u32,
    channels: Vec<u32>,
}

impl Device {
    /// Takes over the balance it had in `before` where it's silent now: silence has none, and
    /// louder again it would be the same on both sides.
    pub fn keep_balance(&mut self, before: &Device) {
        let same = (self.kind, &self.id) == (before.kind, &before.id);
        let silent = self.channels.iter().all(|channel| *channel == 0);
        if same && silent && self.channels.len() == before.channels.len() {
            self.channels.clone_from(&before.channels);
        }
    }
}

/// The sound server.
#[derive(Debug, Clone)]
pub struct Server {
    socket: Option<PathBuf>,
}

impl Server {
    /// The one of this session.
    pub fn session() -> Server {
        Server {
            socket: pulseaudio::socket_path_from_env(),
        }
    }

    pub fn read(&self) -> Result<Sound, Error> {
        self.open()?.sound()
    }

    /// [`read`](Self::read), now and after every change, until what it gave is dropped.
    pub fn watch(&self) -> Receiver<Result<Sound, Error>> {
        let (sender, receiver) = async_channel::bounded(1);
        let server = self.clone();
        // Without a thread, the receiver finds its channel closed.
        let _ = thread::Builder::new()
            .name("watch sound".into())
            .spawn(move || {
                let mut wait = TIMEOUT;
                while !sender.is_closed() {
                    let mut found = false;
                    if let Err(error) = server.follow(&sender, &mut found)
                        && sender.send_blocking(Err(error)).is_err()
                    {
                        return;
                    }
                    // It may come back: the session's services restart it. Where there is none, it's
                    // looked for less and less.
                    wait = if found {
                        TIMEOUT
                    } else {
                        (wait * 2).min(RETRY)
                    };
                    block_on(sender.closed().or(async {
                        Timer::after(wait).await;
                    }));
                }
            });
        receiver
    }

    /// Makes a device the one that programs use.
    pub fn choose(&self, device: &Device) -> Result<(), Error> {
        let id = c_string(&device.id)?;
        self.open()?.tell(&match device.kind {
            Kind::Output => Command::SetDefaultSink(id),
            Kind::Microphone => Command::SetDefaultSource(id),
        })
    }

    /// Sets a device's volume, 100 at most, with its balance as it is.
    pub fn set_volume(&self, device: &Device, percent: u32) -> Result<(), Error> {
        let mut volume = ChannelVolume::empty();
        for channel in scaled(&device.channels, percent) {
            volume.push(Volume::from_u32_clamped(channel));
        }
        let to = SetDeviceVolumeParams {
            device_index: None,
            device_name: Some(c_string(&device.id)?),
            volume,
        };
        self.open()?.tell(&match device.kind {
            Kind::Output => Command::SetSinkVolume(to),
            Kind::Microphone => Command::SetSourceVolume(to),
        })
    }

    pub fn set_muted(&self, device: &Device, mute: bool) -> Result<(), Error> {
        let to = SetDeviceMuteParams {
            device_index: None,
            device_name: Some(c_string(&device.id)?),
            mute,
        };
        self.open()?.tell(&match device.kind {
            Kind::Output => Command::SetSinkMute(to),
            Kind::Microphone => Command::SetSourceMute(to),
        })
    }

    /// Opens a microphone to tell how loud it is, from 0 to 1, until what this gives is dropped.
    /// The server hands over peaks alone, not what is said.
    pub fn meter(&self, microphone: &Device) -> Result<Meter, Error> {
        /// How often a second.
        const RATE: u32 = 20;
        let client = Client::new_unix(c"skyarch settings", self.connect()?, Some(cookie()))
            .map_err(failed)?;
        let mut props = Props::new();
        props.set(Prop::MediaName, c"Microphone level");
        props.set(Prop::ApplicationName, c"Settings");
        props.set(Prop::ApplicationIconName, c"ai.skyarch.Settings");
        let params = RecordStreamParams {
            sample_spec: SampleSpec {
                format: SampleFormat::Float32Le,
                channels: 1,
                sample_rate: RATE,
            },
            channel_map: ChannelMap::mono(),
            source_name: Some(c_string(&microphone.id)?),
            buffer_attr: BufferAttr {
                max_length: u32::MAX,
                fragment_size: 4,
                ..BufferAttr::default()
            },
            flags: StreamFlags {
                peak_detect: true,
                adjust_latency: true,
                ..StreamFlags::default()
            },
            props,
            ..RecordStreamParams::default()
        };
        // The latest is the only one worth showing.
        let (sender, levels) = async_channel::bounded(1);
        let heard = move |data: &[u8]| {
            let (samples, _) = data.as_chunks::<4>();
            let peak = samples
                .iter()
                .map(|sample| f32::from_le_bytes(*sample).abs())
                .fold(0.0, f32::max);
            let _ = sender.force_send(peak.min(1.0));
        };
        let stream = async_io::block_on(futures_lite::future::or(
            async {
                client
                    .create_record_stream(params, heard)
                    .await
                    .map_err(failed)
            },
            async {
                async_io::Timer::after(TIMEOUT).await;
                Err(Error::Failed("The microphone doesn't answer.".into()))
            },
        ))?;
        Ok(Meter {
            levels,
            _stream: stream,
            _client: client,
        })
    }

    fn connect(&self) -> Result<UnixStream, Error> {
        self.socket
            .as_ref()
            .and_then(|path| UnixStream::connect(path).ok())
            .ok_or_else(|| Error::Missing(NAME.into()))
    }

    fn open(&self) -> Result<Connection, Error> {
        let stream = self.connect()?;
        stream.set_read_timeout(Some(TIMEOUT)).map_err(failed)?;
        stream.set_write_timeout(Some(TIMEOUT)).map_err(failed)?;
        Connection::over(stream)
    }

    /// Sends what there is now and after every change, until nobody listens or the server goes. It
    /// wakes for nothing else. `found`: whether there was a server.
    fn follow(&self, sender: &Sender<Result<Sound, Error>>, found: &mut bool) -> Result<(), Error> {
        let mut events = self.open()?;
        events.tell(&Command::Subscribe(
            SubscriptionMask::SINK
                | SubscriptionMask::SOURCE
                | SubscriptionMask::SERVER
                | SubscriptionMask::CARD
                | SubscriptionMask::SOURCE_OUTPUT,
        ))?;
        let socket = events.socket.get_ref().try_clone().map_err(failed)?;
        // It stays one that waits: its messages are read whole.
        let socket = Async::new_nonblocking(socket).map_err(failed)?;
        // Asked for on another connection: here, an event could come before an answer.
        let mut asking = self.open()?;
        let mut last = None;
        loop {
            let now = asking.sound()?;
            if last.as_ref() != Some(&now) {
                if sender.send_blocking(Ok(now.clone())).is_err() {
                    return Ok(());
                }
                last = Some(now);
                *found = true;
            }
            while !events.changed()? {
                let more = async { socket.readable().await.map(|()| true) };
                let gone = async {
                    sender.closed().await;
                    Ok(false)
                };
                if !block_on(more.or(gone)).map_err(failed)? {
                    return Ok(());
                }
            }
        }
    }
}

/// A microphone that is open to be measured. It closes when this is dropped.
pub struct Meter {
    pub levels: Receiver<f32>,
    /// Goes before the connection it's on.
    _stream: RecordStream,
    _client: Client,
}

impl fmt::Debug for Meter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Meter").finish_non_exhaustive()
    }
}

/// A connection to the server, authenticated and named.
struct Connection {
    socket: BufReader<UnixStream>,
    version: u16,
    sequence: u32,
}

impl Connection {
    fn over(stream: UnixStream) -> Result<Connection, Error> {
        let mut connection = Connection {
            socket: BufReader::new(stream),
            version: protocol::MAX_VERSION,
            sequence: 0,
        };
        let auth: AuthReply = connection.ask(&Command::Auth(AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie: cookie(),
        }))?;
        connection.version = protocol::MAX_VERSION.min(auth.version);
        let mut props = Props::new();
        props.set(Prop::ApplicationName, c"skyarch settings");
        let _: SetClientNameReply = connection.ask(&Command::SetClientName(props))?;
        Ok(connection)
    }

    fn send(&mut self, command: &Command) -> Result<(), Error> {
        self.sequence += 1;
        let (sequence, version) = (self.sequence, self.version);
        protocol::write_command_message(self.socket.get_mut(), sequence, command, version)
            .map_err(failed)
    }

    fn ask<T: CommandReply>(&mut self, command: &Command) -> Result<T, Error> {
        self.send(command)?;
        let (_, reply) =
            protocol::read_reply_message(&mut self.socket, self.version).map_err(refused)?;
        Ok(reply)
    }

    /// Sends a command that answers only that it was done.
    fn tell(&mut self, command: &Command) -> Result<(), Error> {
        self.send(command)?;
        protocol::read_ack_message(&mut self.socket).map_err(refused)?;
        Ok(())
    }

    fn sound(&mut self) -> Result<Sound, Error> {
        let server: ServerInfo = self.ask(&Command::GetServerInfo)?;
        let sinks: SinkInfoList = self.ask(&Command::GetSinkInfoList)?;
        let sources: SourceInfoList = self.ask(&Command::GetSourceInfoList)?;
        let device = |kind, name: &CStr, said: Option<&CStr>, muted, volume: &ChannelVolume| {
            let default = match kind {
                Kind::Output => &server.default_sink_name,
                Kind::Microphone => &server.default_source_name,
            };
            let id = name.to_string_lossy().into_owned();
            let channels: Vec<u32> = volume.channels().iter().map(Volume::as_u32).collect();
            Device {
                kind,
                name: said.map_or_else(|| id.clone(), |said| said.to_string_lossy().into_owned()),
                port: String::new(),
                default: default.as_deref() == Some(name),
                muted,
                percent: percent(channels.iter().copied().max().unwrap_or(0)),
                channels,
                id,
            }
        };
        let mut outputs: Vec<Device> = sinks
            .iter()
            .filter(|sink| sink.name.to_bytes() != NO_OUTPUT.as_bytes())
            .map(|sink| Device {
                port: port(&sink.ports, sink.active_port),
                ..device(
                    Kind::Output,
                    &sink.name,
                    sink.description.as_deref(),
                    sink.muted,
                    &sink.cvolume,
                )
            })
            .collect();
        let mut microphones: Vec<Device> = sources
            .iter()
            .filter(|source| is_microphone(source))
            .map(|source| Device {
                port: port(&source.ports, source.active_port),
                ..device(
                    Kind::Microphone,
                    &source.name,
                    source.description.as_deref(),
                    source.muted,
                    &source.cvolume,
                )
            })
            .collect();
        let listeners: SourceOutputInfoList = self.ask(&Command::GetSourceOutputInfoList)?;
        let mut listening: Vec<String> = listeners
            .iter()
            .filter(|listener| {
                let mut real = sources.iter().filter(|source| is_microphone(source));
                // One that is held isn't heard. One of what an output plays hears no microphone.
                !listener.corked && real.any(|source| source.index == listener.source_index)
            })
            .map(|listener| {
                let said = listener.props.get(Prop::ApplicationName);
                let said = said.map(|name| String::from_utf8_lossy(name).into_owned());
                let name = said.unwrap_or_default();
                name.trim_end_matches('\0').to_owned()
            })
            .collect();
        listening.sort();
        listening.dedup();
        outputs.sort_by(|a, b| a.name.cmp(&b.name));
        microphones.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Sound {
            outputs,
            microphones,
            listening,
        })
    }

    /// Whether something changed: false when nothing is there to be read.
    fn changed(&mut self) -> Result<bool, Error> {
        // A message is read whole once it begins, so whether one does is looked at here.
        let socket = self.socket.get_ref();
        socket.set_nonblocking(true).map_err(failed)?;
        let there = self.socket.fill_buf().map(|data| !data.is_empty());
        let socket = self.socket.get_ref();
        socket.set_nonblocking(false).map_err(failed)?;
        match there {
            Ok(false) => return Err(Error::Missing(NAME.into())),
            Ok(true) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(false),
            Err(e) => return Err(failed(e)),
        }
        // Whatever else came with it is in the same reading.
        let mut changed = false;
        loop {
            let (_, event) =
                protocol::read_command_message(&mut self.socket, self.version).map_err(refused)?;
            changed |= matches!(event, Command::SubscribeEvent(event) if matches!(
                event.event_facility,
                SubscriptionEventFacility::Sink
                    | SubscriptionEventFacility::Source
                    | SubscriptionEventFacility::Server
                    | SubscriptionEventFacility::Card
                    | SubscriptionEventFacility::SourceOutput
            ));
            if self.socket.buffer().is_empty() {
                return Ok(changed);
            }
        }
    }
}

/// What an output plays can be recorded too, but is no microphone.
fn is_microphone(source: &SourceInfo) -> bool {
    source.monitor_of_sink_index.is_none() && !source.name.to_bytes().ends_with(b".monitor")
}

/// What the sound server knows its user by. PipeWire's only looks at its length, and refuses any
/// other; the file isn't there until a program with PulseAudio's own library has run.
fn cookie() -> Vec<u8> {
    const LENGTH: usize = 256;
    pulseaudio::cookie_path_from_env()
        .and_then(|path| std::fs::read(path).ok())
        .filter(|cookie| cookie.len() == LENGTH)
        .unwrap_or_else(|| vec![0; LENGTH])
}

fn failed(error: impl fmt::Display) -> Error {
    Error::Failed(format!("The sound server doesn't answer: {error}."))
}

fn refused(error: protocol::ProtocolError) -> Error {
    match error {
        protocol::ProtocolError::ServerError(PulseError::NoEntity) => {
            Error::Failed("It isn't plugged in anymore.".into())
        }
        protocol::ProtocolError::ServerError(PulseError::AccessDenied) => Error::Refused,
        error => failed(error),
    }
}

fn c_string(text: &str) -> Result<CString, Error> {
    CString::new(text).map_err(failed)
}

/// The port in use, where there is a choice of several.
fn port(ports: &[PortInfo], active: usize) -> String {
    match ports {
        [] | [_] => String::new(),
        ports => ports
            .get(active)
            .and_then(|port| port.description.as_deref())
            .map(|said| said.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// A raw volume as a percentage, rounded: 65536 is 100.
fn percent(raw: u32) -> u32 {
    let norm = u64::from(Volume::NORM.as_u32());
    u32::try_from((u64::from(raw) * 100 + norm / 2) / norm).unwrap_or(u32::MAX)
}

/// The channels at `percent`, the loudest there and the others as much below it as they were.
fn scaled(channels: &[u32], percent: u32) -> Vec<u32> {
    let norm = u64::from(Volume::NORM.as_u32());
    let to = norm * u64::from(percent.min(100)) / 100;
    let loudest = channels.iter().copied().max().unwrap_or(0);
    channels
        .iter()
        .map(|channel| match loudest {
            // From silence, all alike.
            0 => to,
            _ => to * u64::from(*channel) / u64::from(loudest),
        })
        .map(|raw| u32::try_from(raw).unwrap_or(u32::MAX))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex, mpsc};

    use pulseaudio::protocol::{
        SinkInfo, SourceOutputInfo, SubscriptionEvent, SubscriptionEventType, write_ack_message,
        write_command_message, write_error, write_reply_message,
    };

    use super::*;

    #[test]
    fn who_listens_is_said() {
        let said = |names: &[&str]| {
            let sound = Sound {
                listening: names.iter().map(|&name| name.into()).collect(),
                ..Sound::default()
            };
            sound.who_listens()
        };
        assert_eq!(said(&[]), "No program listens to the microphone now.");
        assert_eq!(
            said(&["", "Fire\nfox"]),
            "Listening now: a program without a name, Fire fox"
        );
        let many = said(&["a", "b", "c", "d", "e", "f", "g", "h"]);
        assert_eq!(many, "Listening now: a, b, c, d, e, f and 2 more");
        assert!(said(&[&"x".repeat(5000)]).len() < 100);
    }

    #[test]
    fn a_volume_keeps_its_balance() {
        let norm = Volume::NORM.as_u32();
        assert_eq!(scaled(&[norm, norm / 2], 50), [norm / 2, norm / 4]);
        assert_eq!(scaled(&[0, 0], 100), [norm, norm]);
        // Never above full level, though it may be there already.
        assert_eq!(scaled(&[norm * 3 / 2], 120), [norm]);
        assert_eq!(percent(norm * 3 / 2), 150);
        for p in [0, 1, 33, 50, 99, 100] {
            assert_eq!(percent(scaled(&[norm], p)[0]), p);
        }
    }

    #[test]
    fn a_volume_keeps_its_balance_through_silence() {
        let device = |id: &str, channels: &[u32]| Device {
            kind: Kind::Output,
            id: id.into(),
            name: String::new(),
            port: String::new(),
            default: true,
            muted: false,
            percent: 0,
            channels: channels.into(),
        };
        let before = device("speakers", &[1000, 500]);
        let mut silent = device("speakers", &[0, 0]);
        silent.keep_balance(&before);
        assert_eq!(silent.channels, [1000, 500]);
        // Another's isn't its own, and what is heard has one.
        let mut other = device("headphones", &[0, 0]);
        other.keep_balance(&before);
        assert_eq!(other.channels, [0, 0]);
        let mut loud = device("speakers", &[700, 700]);
        loud.keep_balance(&before);
        assert_eq!(loud.channels, [700, 700]);
    }

    /// Commands the server was told to do.
    type Told = Arc<Mutex<Vec<Command>>>;

    /// A sound server with an output and a microphone, on a socket of its own. What is sent to the
    /// sender mutes the output, and tells whoever subscribed.
    fn server(test: &str) -> (Server, Told, mpsc::Sender<()>) {
        let path = std::env::temp_dir().join(format!("skyarch-{test}-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let told = Told::default();
        let (mute, muting) = mpsc::channel();
        let (muted, subscribed) = (Arc::new(Mutex::new(false)), Arc::new(Mutex::new(None)));
        let shared = (told.clone(), muted.clone(), subscribed.clone());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let (told, muted, subscribed) = shared.clone();
                thread::spawn(move || serve(stream.unwrap(), &told, &muted, &subscribed));
            }
        });
        thread::spawn(move || {
            for () in muting {
                *muted.lock().unwrap() = true;
                let mut subscribed: std::sync::MutexGuard<'_, Option<UnixStream>> =
                    subscribed.lock().unwrap();
                let event = Command::SubscribeEvent(SubscriptionEvent {
                    event_facility: SubscriptionEventFacility::Sink,
                    event_type: SubscriptionEventType::Changed,
                    index: Some(1),
                });
                let to = subscribed.as_mut().unwrap();
                write_command_message(to, u32::MAX, &event, protocol::MAX_VERSION).unwrap();
            }
        });
        (Server { socket: Some(path) }, told, mute)
    }

    fn serve(
        stream: UnixStream,
        told: &Told,
        muted: &Mutex<bool>,
        subscribed: &Mutex<Option<UnixStream>>,
    ) {
        let version = protocol::MAX_VERSION;
        let mut to = stream.try_clone().unwrap();
        let mut from = BufReader::new(stream);
        while let Ok((sequence, command)) = protocol::read_command_message(&mut from, version) {
            match command {
                Command::Auth(auth) => {
                    // As PipeWire has it.
                    assert_eq!(auth.cookie.len(), 256);
                    let reply = AuthReply {
                        version,
                        use_memfd: false,
                        use_shm: false,
                    };
                    write_reply_message(&mut to, sequence, &reply, version).unwrap();
                }
                Command::SetClientName(_) => {
                    let reply = SetClientNameReply { client_id: 1 };
                    write_reply_message(&mut to, sequence, &reply, version).unwrap();
                }
                Command::GetServerInfo => {
                    let reply = ServerInfo {
                        default_sink_name: Some(c"speakers".into()),
                        default_source_name: Some(c"speakers.monitor".into()),
                        ..ServerInfo::default()
                    };
                    write_reply_message(&mut to, sequence, &reply, version).unwrap();
                }
                Command::GetSinkInfoList => {
                    let mut speakers = SinkInfo::new_dummy(1);
                    speakers.name = c"speakers".into();
                    speakers.description = Some(c"Built-in audio".into());
                    speakers.muted = *muted.lock().unwrap();
                    let mut nothing = SinkInfo::new_dummy(2);
                    nothing.name = c"auto_null".into();
                    write_reply_message(&mut to, sequence, &vec![speakers, nothing], version)
                        .unwrap();
                }
                Command::GetSourceInfoList => {
                    let source = |index, name: &CStr| SourceInfo {
                        index,
                        name: name.into(),
                        cvolume: ChannelVolume::norm(1),
                        ..SourceInfo::default()
                    };
                    let sources = vec![source(3, c"mic"), source(4, c"speakers.monitor")];
                    write_reply_message(&mut to, sequence, &sources, version).unwrap();
                }
                Command::GetSourceOutputInfoList => {
                    let listener = |source_index, corked, name: &CStr| {
                        let mut props = Props::new();
                        props.set(Prop::ApplicationName, name);
                        SourceOutputInfo {
                            source_index,
                            corked,
                            props,
                            ..SourceOutputInfo::default()
                        }
                    };
                    let listeners = vec![
                        listener(3, false, c"Calls"),
                        listener(3, false, c"Calls"),
                        listener(3, true, c"Held"),
                        listener(4, false, c"Screen recorder"),
                        listener(9, false, c"Nowhere"),
                    ];
                    write_reply_message(&mut to, sequence, &listeners, version).unwrap();
                }
                Command::Subscribe(_) => {
                    *subscribed.lock().unwrap() = Some(to.try_clone().unwrap());
                    write_ack_message(&mut to, sequence).unwrap();
                }
                Command::SetDefaultSource(name) if name.as_c_str() != c"mic" => {
                    write_error(&mut to, sequence, &PulseError::NoEntity).unwrap();
                }
                command => {
                    told.lock().unwrap().push(command);
                    write_ack_message(&mut to, sequence).unwrap();
                }
            }
        }
    }

    #[test]
    fn devices_and_what_is_done_with_them() {
        let (server, told, _mute) = server("devices");
        let sound = server.read().unwrap();
        let [speakers] = &sound.outputs[..] else {
            panic!("{sound:?}")
        };
        assert_eq!(
            (&*speakers.name, speakers.default),
            ("Built-in audio", true)
        );
        let [microphone] = &sound.microphones[..] else {
            panic!("{sound:?}")
        };
        assert_eq!((&*microphone.id, microphone.percent), ("mic", 100));
        assert!(!microphone.default);
        assert_eq!(sound.listening, ["Calls"]);

        server.set_volume(microphone, 50).unwrap();
        server.set_muted(speakers, true).unwrap();
        server.choose(microphone).unwrap();
        let told = told.lock().unwrap();
        let Command::SetSourceVolume(volume) = &told[0] else {
            panic!("{told:?}")
        };
        assert_eq!(volume.volume.channels()[0].as_u32(), 32768);
        assert!(matches!(&told[1], Command::SetSinkMute(mute) if mute.mute));
        assert!(matches!(&told[2], Command::SetDefaultSource(name) if name.as_c_str() == c"mic"));
        drop(told);

        let gone = Device {
            id: "unplugged".into(),
            ..microphone.clone()
        };
        let error = server.choose(&gone).unwrap_err();
        assert_eq!(error.to_string(), "It isn't plugged in anymore.");
    }

    #[test]
    fn a_change_is_heard() {
        let (server, _told, mute) = server("changes");
        let heard = server.watch();
        assert!(!heard.recv_blocking().unwrap().unwrap().outputs[0].muted);
        mute.send(()).unwrap();
        assert!(heard.recv_blocking().unwrap().unwrap().outputs[0].muted);
        // Nothing more happens, however long it waits for something.
        thread::sleep(TIMEOUT + Duration::from_millis(500));
        assert!(heard.is_empty() && !heard.is_closed());
    }

    #[test]
    fn no_server_is_said() {
        let server = Server { socket: None };
        let error = server.read().unwrap_err();
        assert_eq!(
            error.to_string(),
            "The sound server (PipeWire) isn't running."
        );
    }
}
