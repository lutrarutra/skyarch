//! The microphone and the outputs, through PipeWire's PulseAudio server (`pipewire-pulse`), as the volume is
//! (skyarchd's `pulse.rs`): its protocol is spoken in plain Rust by the `pulseaudio` crate, with no
//! library of the sound server's linked in. So the daemon starts and runs without a sound server.
//!
//! Samples come as [`RATE`] a second, one channel, from -1 to 1, whatever the microphone gives:
//! the sound server converts them. They are handed on and kept nowhere here.

use std::collections::VecDeque;
use std::ffi::{CStr, CString};
use std::fmt;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use async_io::Timer;
use futures_lite::future;
use pulseaudio::protocol::stream::{BufferAttr, StreamFlags};
use pulseaudio::protocol::{
    self, ChannelMap, Command, CommandReply, PlaybackStreamParams, Prop, Props, PulseError,
    RecordStreamParams, SampleFormat, SampleSpec, SourceInfo, SubscriptionEventFacility,
    SubscriptionMask, TagStructRead,
};
use pulseaudio::{AsPlaybackSource, Client, ClientError, PlaybackStream, RecordStream};

use crate::listen::level;

/// Samples a second: what whisper and Silero take.
pub const RATE: u32 = 16_000;
/// The longest the sound server may take to answer.
const TIMEOUT: Duration = Duration::from_secs(2);
/// How much sound comes at a time, in samples: 20 ms.
const FRAGMENT: u32 = RATE / 50;

/// Why there is no sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioError {
    /// No sound server answers.
    NoServer(String),
    /// There is no microphone, or not the one that was asked for.
    NoMicrophone,
    /// There is no output, or not the one that was asked for.
    NoOutput,
    /// The microphone is muted.
    Muted,
    /// The sound server refused, or went away.
    Failed(String),
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AudioError::NoServer(why) => write!(f, "the sound server can't be reached ({why})"),
            AudioError::NoMicrophone => f.write_str("there is no microphone"),
            AudioError::NoOutput => f.write_str("there is no output"),
            AudioError::Muted => f.write_str("the microphone is muted"),
            AudioError::Failed(why) => write!(f, "the sound server: {why}"),
        }
    }
}

impl std::error::Error for AudioError {}

impl From<ClientError> for AudioError {
    fn from(e: ClientError) -> AudioError {
        match e {
            // An output that is missing is told apart where it is asked for.
            ClientError::ServerError(PulseError::NoEntity) => AudioError::NoMicrophone,
            e => AudioError::Failed(e.to_string()),
        }
    }
}

/// Waits for the sound server's answer, [`TIMEOUT`] at most.
fn wait<T>(answer: impl Future<Output = Result<T, ClientError>>) -> Result<T, AudioError> {
    async_io::block_on(future::or(
        async { answer.await.map_err(AudioError::from) },
        async {
            Timer::after(TIMEOUT).await;
            Err(AudioError::Failed("it doesn't answer".into()))
        },
    ))
}

/// A connection to the sound server's socket, on which it may take [`TIMEOUT`] to answer.
fn socket() -> Result<UnixStream, AudioError> {
    let path = pulseaudio::socket_path_from_env()
        .ok_or_else(|| AudioError::NoServer("no PulseAudio socket".into()))?;
    let connected = UnixStream::connect(path).and_then(|socket| {
        socket.set_read_timeout(Some(TIMEOUT))?;
        Ok(socket)
    });
    connected.map_err(|e| AudioError::NoServer(e.to_string()))
}

/// What the sound server knows its user by. PipeWire's only looks at its length, and refuses any
/// other; the file isn't there until a program with PulseAudio's own library has run, so on a new
/// system there is none.
pub fn cookie() -> Vec<u8> {
    const LENGTH: usize = 256;
    pulseaudio::cookie_path_from_env()
        .and_then(|path| std::fs::read(path).ok())
        .filter(|cookie| cookie.len() == LENGTH)
        .unwrap_or_else(|| vec![0; LENGTH])
}

fn connect() -> Result<Client, AudioError> {
    Client::new_unix(c"skyarch", socket()?, Some(cookie()))
        .map_err(|e| AudioError::NoServer(e.to_string()))
}

/// The open microphone: it closes when this is dropped.
pub struct Microphone {
    stream: Option<RecordStream>,
    /// Goes after the stream, and the connection with it.
    _client: Client,
}

impl fmt::Debug for Microphone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Microphone").finish_non_exhaustive()
    }
}

impl Microphone {
    /// Opens the microphone named `name` (as the sound server names its sources), or the default
    /// one, and has `heard` called with the samples as they come, about every 20 ms, on a thread of
    /// the connection's. `heard` is dropped when no more come: closed here, or the server went away.
    pub fn open(
        name: Option<&str>,
        mut heard: impl FnMut(&[f32]) + Send + 'static,
    ) -> Result<Microphone, AudioError> {
        let client = connect()?;
        let source = source(&client, name)?;
        if source.muted {
            return Err(AudioError::Muted);
        }
        let mut props = Props::new();
        props.set(Prop::MediaName, c"Listening");
        props.set(Prop::ApplicationName, c"skyarch");
        props.set(Prop::ApplicationIconName, c"ai.skyarch.Shell");
        let params = RecordStreamParams {
            sample_spec: SampleSpec {
                format: SampleFormat::Float32Le,
                channels: 1,
                sample_rate: RATE,
            },
            channel_map: ChannelMap::mono(),
            source_index: Some(source.index),
            buffer_attr: BufferAttr {
                max_length: u32::MAX,
                fragment_size: FRAGMENT * 4,
                ..BufferAttr::default()
            },
            flags: StreamFlags {
                adjust_latency: true,
                ..StreamFlags::default()
            },
            props,
            ..RecordStreamParams::default()
        };
        let mut bytes = Vec::new();
        let mut samples = Vec::new();
        let sink = move |data: &[u8]| {
            // A sample may be cut in two between one message and the next.
            bytes.extend_from_slice(data);
            let (whole, rest) = bytes.as_chunks::<4>();
            let rest = rest.len();
            samples.clear();
            samples.extend(whole.iter().map(|b| f32::from_le_bytes(*b)));
            bytes.drain(..bytes.len() - rest);
            heard(&samples);
        };
        let stream = wait(client.create_record_stream(params, sink))?;
        Ok(Microphone {
            stream: Some(stream),
            _client: client,
        })
    }

    /// The same for what the output named `output` plays.
    pub fn of_output(
        output: &str,
        heard: impl FnMut(&[f32]) + Send + 'static,
    ) -> Result<Microphone, AudioError> {
        Microphone::open(Some(&format!("{output}.monitor")), heard)
    }

    /// Closes it, once the sound server says so.
    pub fn close(mut self) {
        if let Some(stream) = self.stream.take() {
            let _ = wait(stream.delete());
        }
    }
}

/// The microphone to open. The sound of an output (a "monitor") is no microphone, though the sound
/// server may have one as its default, even with a microphone there: what plays would be taken for
/// speech. Only one asked for by its name is taken, for tests.
fn source(client: &Client, name: Option<&str>) -> Result<SourceInfo, AudioError> {
    if let Some(name) = name {
        let name = CString::new(name).map_err(|_| AudioError::NoMicrophone)?;
        return wait(client.source_info_by_name(name));
    }
    let default = wait(client.server_info())?.default_source_name;
    let mut microphones = wait(client.list_sources())?;
    microphones.retain(|s| !is_monitor(&s.name, s.monitor_of_sink_index));
    let at = microphones
        .iter()
        .position(|s| Some(&s.name) == default.as_ref())
        .unwrap_or(0);
    if microphones.is_empty() {
        return Err(AudioError::NoMicrophone);
    }
    Ok(microphones.swap_remove(at))
}

fn is_monitor(name: &CStr, of: Option<u32>) -> bool {
    of.is_some() || name.to_bytes().ends_with(b".monitor")
}

/// PipeWire's stand-in when there is no output at all.
const NO_OUTPUT: &str = "auto_null";

/// A microphone or an output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// What the sound server calls it, the same each time it is plugged in.
    pub id: String,
    /// What people call it.
    pub name: String,
    /// Whether it is the one the sound server uses by itself.
    pub default: bool,
    pub muted: bool,
    /// A Bluetooth one: with its microphone open it may play no better than a phone call.
    pub bluetooth: bool,
}

/// What there is to hear with and to speak through.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Devices {
    pub microphones: Vec<Device>,
    pub outputs: Vec<Device>,
}

/// The microphones and outputs there are now.
pub fn devices() -> Result<Devices, AudioError> {
    let client = connect()?;
    let server = wait(client.server_info())?;
    let device =
        |name: &CStr, said: Option<&CStr>, default: Option<&CStr>, muted, props: &Props| {
            let id = name.to_string_lossy().into_owned();
            Device {
                name: said.map_or_else(|| id.clone(), |s| s.to_string_lossy().into_owned()),
                default: default == Some(name),
                bluetooth: is_bluetooth(&id, props),
                id,
                muted,
            }
        };
    let microphones = wait(client.list_sources())?
        .iter()
        .filter(|s| !is_monitor(&s.name, s.monitor_of_sink_index))
        .map(|s| {
            let default = server.default_source_name.as_deref();
            device(
                &s.name,
                s.description.as_deref(),
                default,
                s.muted,
                &s.props,
            )
        })
        .collect();
    let outputs = wait(client.list_sinks())?
        .iter()
        .filter(|s| s.name.to_bytes() != NO_OUTPUT.as_bytes())
        .map(|s| {
            let default = server.default_sink_name.as_deref();
            device(
                &s.name,
                s.description.as_deref(),
                default,
                s.muted,
                &s.props,
            )
        })
        .collect();
    Ok(Devices {
        microphones,
        outputs,
    })
}

/// Whether the device `name` is a Bluetooth one, by what PipeWire (`bluez_input.…`) or PulseAudio says.
fn is_bluetooth(name: &str, props: &Props) -> bool {
    let says = |prop, value: &[u8]| props.get(prop).is_some_and(|v| v.starts_with(value));
    name.starts_with("bluez_")
        || says(Prop::DeviceApi, b"bluez")
        || says(Prop::DeviceBus, b"bluetooth")
}

/// The sound server's protocol, message by message, for what the `pulseaudio` crate's client has no
/// function for.
struct Control {
    socket: BufReader<UnixStream>,
    version: u16,
    sent: u32,
}

impl Control {
    fn connect() -> Result<Control, AudioError> {
        let newest = protocol::MAX_VERSION;
        let mut control = Control {
            socket: BufReader::new(socket()?),
            version: newest,
            sent: 0,
        };
        control.send(&Command::Auth(protocol::AuthParams {
            version: newest,
            supports_shm: false,
            supports_memfd: false,
            cookie: cookie(),
        }))?;
        control.version = newest.min(control.answer::<protocol::AuthReply>()?.version);
        let mut props = Props::new();
        props.set(Prop::ApplicationName, c"skyarch");
        control.send(&Command::SetClientName(props))?;
        control.answer::<protocol::SetClientNameReply>()?;
        Ok(control)
    }

    fn send(&mut self, command: &Command) -> Result<(), AudioError> {
        let number = self.sent;
        self.sent += 1;
        protocol::write_command_message(self.socket.get_mut(), number, command, self.version)
            .map_err(refused)
    }

    fn answer<T: CommandReply + TagStructRead>(&mut self) -> Result<T, AudioError> {
        protocol::read_reply_message::<T>(&mut self.socket, self.version)
            .map(|(_, answer)| answer)
            .map_err(refused)
    }

    /// Sends what is answered with no more than that it was done.
    fn have_done(&mut self, command: &Command) -> Result<(), AudioError> {
        self.send(command)?;
        protocol::read_ack_message(&mut self.socket)
            .map(|_| ())
            .map_err(refused)
    }
}

fn refused(e: impl fmt::Display) -> AudioError {
    AudioError::Failed(e.to_string())
}

/// Has `changed` called whenever the devices may be others than before (one plugged in or out, muted,
/// made the default), until it returns false. Ends with an error when the sound server goes away.
pub fn watch(mut changed: impl FnMut() -> bool) -> Result<(), AudioError> {
    let mut control = Control::connect()?;
    let asked = SubscriptionMask::SINK | SubscriptionMask::SOURCE | SubscriptionMask::SERVER;
    control.have_done(&Command::Subscribe(asked))?;
    // The next event may be hours away.
    control
        .socket
        .get_ref()
        .set_read_timeout(None)
        .map_err(refused)?;
    // Something may have changed before the subscription.
    let mut go_on = changed();
    while go_on {
        let (_, event) = protocol::read_command_message(&mut control.socket, control.version)
            .map_err(refused)?;
        if let Command::SubscribeEvent(event) = event
            && matches!(
                event.event_facility,
                SubscriptionEventFacility::Sink
                    | SubscriptionEventFacility::Source
                    | SubscriptionEventFacility::Server
            )
        {
            go_on = changed();
        }
    }
    Ok(())
}

/// How much sound the sound server has in advance: what is still heard after [`Speaker::quiet`], at the
/// very most, if it doesn't forget it.
const AHEAD: Duration = Duration::from_millis(100);
/// How much more waits here before whoever makes it has to wait.
const WAITING: Duration = Duration::from_secs(1);
/// How long [`Silencer::hold`] holds at most: whoever holds it may never say that it can go on.
const HELD: Duration = Duration::from_secs(4);
/// How much is said again after that: what the sound server had in advance, which it forgets, and what
/// was talked over.
const AGAIN: Duration = Duration::from_millis(400);

/// How long the stretches are that are measured for [`Speaker::loudness`].
const STRETCH: Duration = Duration::from_millis(33);

/// What goes to an output: written on one thread, taken by the connection's.
#[derive(Debug, Default)]
struct Waiting {
    samples: VecDeque<f32>,
    /// No more comes.
    ended: bool,
    /// Nothing more is to be heard.
    quiet: bool,
    /// Nothing is to be heard until then, and then the rest, from a little before.
    held: Option<Instant>,
    back: bool,
    /// The latest that was taken, up to so many samples.
    taken: VecDeque<f32>,
    keep: usize,
    /// How loud each stretch of so many samples is that was taken, and when it is heard.
    loud: VecDeque<(Instant, f64)>,
    /// When all that was taken has been heard.
    until: Option<Instant>,
    stretch: usize,
    rate: u32,
    /// The sound server went away.
    gone: bool,
}

impl Waiting {
    /// Notes how loud the latest `taken` samples are. They are heard after those taken before.
    fn measure(&mut self, taken: usize) {
        if self.stretch == 0 || taken == 0 {
            return;
        }
        let now = Instant::now();
        let long = |samples: usize| Duration::from_secs_f64(samples as f64 / f64::from(self.rate));
        let mut at = self.until.map_or(now, |until| until.max(now));
        let before = self.taken.len() - taken;
        let samples = &self.taken.make_contiguous()[before..];
        let loud: Vec<(Instant, f64)> = samples
            .chunks(self.stretch)
            .map(|stretch| {
                let heard = (at, level(stretch));
                at += long(stretch.len());
                heard
            })
            .collect();
        self.loud.extend(loud);
        self.until = Some(at);
    }

    /// How loud what is heard now is.
    fn loudness(&mut self) -> f64 {
        let now = Instant::now();
        if self.quiet || self.held.is_some() {
            self.loud.clear();
            self.until = None;
        }
        // The latest that has begun.
        while self.loud.get(1).is_some_and(|(at, _)| *at <= now) {
            self.loud.pop_front();
        }
        match self.loud.front() {
            Some((at, level)) if *at <= now && now - *at < AHEAD => *level,
            _ => 0.0,
        }
    }
}

#[derive(Debug, Default)]
struct Queue {
    waiting: Mutex<Waiting>,
    /// Some of it was taken, or none is wanted any more.
    taken: Condvar,
}

impl Queue {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fills `bytes` with samples, with silence while there are none; 0 at the end.
    fn take(&self, bytes: &mut [u8]) -> usize {
        let mut waiting = self.waiting();
        if waiting.quiet {
            return 0;
        }
        if waiting.held.is_some_and(|until| Instant::now() < until) {
            bytes.fill(0);
            return bytes.len();
        }
        waiting.held = None;
        if std::mem::take(&mut waiting.back) {
            let mut again = std::mem::take(&mut waiting.taken);
            again.append(&mut waiting.samples);
            waiting.samples = again;
        }
        if waiting.ended && waiting.samples.is_empty() {
            return 0;
        }
        let (samples, _) = bytes.as_chunks_mut::<4>();
        let (mut filled, mut played) = (0, 0);
        for sample in samples {
            match waiting.samples.pop_front() {
                Some(next) => {
                    *sample = next.to_le_bytes();
                    waiting.taken.push_back(next);
                    played += 1;
                }
                None if waiting.ended => break,
                None => *sample = [0; 4],
            }
            filled += 4;
        }
        waiting.measure(played);
        let over = waiting.taken.len().saturating_sub(waiting.keep);
        waiting.taken.drain(..over);
        drop(waiting);
        self.taken.notify_all();
        filled
    }
}

/// Tells that the connection is gone, when what it takes from is dropped.
struct Taker(Arc<Queue>);

impl Drop for Taker {
    fn drop(&mut self) {
        self.0.waiting().gone = true;
        self.0.taken.notify_all();
    }
}

/// An open output, for one voice. What is heard through it ends when this is dropped.
pub struct Speaker {
    queue: Arc<Queue>,
    /// The most samples that wait here.
    most: usize,
    stream: PlaybackStream,
    /// Goes after the stream, and the connection with it.
    _client: Client,
}

impl fmt::Debug for Speaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Speaker").finish_non_exhaustive()
    }
}

/// Silences a [`Speaker`] from another thread.
#[derive(Clone)]
pub struct Silencer {
    queue: Arc<Queue>,
    stream: PlaybackStream,
}

impl fmt::Debug for Silencer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Silencer").finish_non_exhaustive()
    }
}

impl Silencer {
    /// Nothing more is heard, at once and for good. It doesn't wait for the sound server.
    pub fn quiet(&self) {
        {
            let mut waiting = self.queue.waiting();
            waiting.quiet = true;
            waiting.samples.clear();
        }
        self.queue.taken.notify_all();
        // Sent by being looked at once. The answer doesn't matter.
        let _ = async_io::block_on(future::poll_once(self.stream.flush()));
    }

    /// Holds what is played at once, for a few seconds at most, or has it go on where it was.
    pub fn hold(&self, held: bool) {
        {
            let mut waiting = self.queue.waiting();
            waiting.held = held.then(|| Instant::now() + HELD);
            waiting.back |= held;
        }
        if held {
            let _ = async_io::block_on(future::poll_once(self.stream.flush()));
        }
    }
}

impl Speaker {
    /// Opens the output named `name` (as the sound server names its sinks), or the default one, for
    /// one channel of `rate` samples a second. `what` is what the sound server's volume settings call
    /// it.
    pub fn open(name: Option<&str>, rate: u32, what: &str) -> Result<Speaker, AudioError> {
        let missing = |e| match e {
            AudioError::NoMicrophone => AudioError::NoOutput,
            e => e,
        };
        let client = connect()?;
        let name = name.map(CString::new).transpose();
        let name = name.map_err(|_| AudioError::NoOutput)?;
        let mut props = Props::new();
        props.set(Prop::MediaName, CString::new(what).map_err(refused)?);
        props.set(Prop::MediaRole, c"a11y");
        props.set(Prop::ApplicationName, c"skyarch");
        props.set(Prop::ApplicationIconName, c"ai.skyarch.Shell");
        let samples = |time: Duration| (f64::from(rate) * time.as_secs_f64()) as u32;
        let ahead = samples(AHEAD) * 4;
        let params = PlaybackStreamParams {
            sample_spec: SampleSpec {
                format: SampleFormat::Float32Le,
                channels: 1,
                sample_rate: rate,
            },
            channel_map: ChannelMap::mono(),
            sink_name: name,
            buffer_attr: BufferAttr {
                max_length: u32::MAX,
                target_length: ahead,
                pre_buffering: ahead,
                minimum_request_length: ahead / 5,
                ..BufferAttr::default()
            },
            flags: StreamFlags {
                adjust_latency: true,
                ..StreamFlags::default()
            },
            props,
            ..PlaybackStreamParams::default()
        };
        let queue = Arc::new(Queue::default());
        {
            let mut waiting = queue.waiting();
            waiting.keep = samples(AGAIN) as usize;
            (waiting.stretch, waiting.rate) = (samples(STRETCH) as usize, rate);
        }
        let taker = Taker(queue.clone());
        let source = move |bytes: &mut [u8]| taker.0.take(bytes);
        let stream = client.create_playback_stream(params, source.as_playback_source());
        Ok(Speaker {
            stream: wait(stream).map_err(missing)?,
            most: samples(WAITING) as usize,
            queue,
            _client: client,
        })
    }

    /// Tells how loud what is heard through it is, from 0 to 1, whenever it's asked, on any thread.
    pub fn loudness(&self) -> impl Fn() -> f64 + Send + use<> {
        let queue = self.queue.clone();
        move || queue.waiting().loudness()
    }

    pub fn silencer(&self) -> Silencer {
        Silencer {
            queue: self.queue.clone(),
            stream: self.stream.clone(),
        }
    }

    /// Has `samples` played after those before. It waits while there is more than enough; false once
    /// it was silenced or the sound server went away.
    pub fn play(&self, samples: &[f32]) -> bool {
        let mut waiting = self.queue.waiting();
        while waiting.samples.len() > self.most && !waiting.quiet && !waiting.gone {
            let taken = self.queue.taken.wait_timeout(waiting, TIMEOUT);
            let (now, late) = taken.unwrap_or_else(PoisonError::into_inner);
            waiting = now;
            // An output that takes nothing for so long is stuck.
            if late.timed_out() && waiting.held.is_none() && waiting.samples.len() > self.most {
                waiting.gone = true;
            }
        }
        if waiting.quiet || waiting.gone {
            return false;
        }
        waiting.samples.extend(samples);
        true
    }

    /// Waits until all of it was heard. False if it was silenced or the sound server went away.
    pub fn finish(self) -> bool {
        self.queue.waiting().ended = true;
        // It may be held twice.
        let longest = WAITING + AHEAD + 2 * HELD + TIMEOUT;
        let played = async_io::block_on(future::or(
            async { self.stream.play_all().await.is_ok() },
            async {
                Timer::after(longest).await;
                false
            },
        ));
        played && !self.queue.waiting().quiet
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_as_loud_as_what_is_heard_now() {
        let queue = Queue::default();
        {
            let mut waiting = queue.waiting();
            (waiting.stretch, waiting.rate, waiting.keep) = (2, 40, 8);
            waiting.samples.extend([1.0, 1.0, 0.0, 0.0]);
        }
        assert_eq!(queue.waiting().loudness(), 0.0);
        // 100 ms of it, 50 of them loud.
        queue.take(&mut [0; 16]);
        assert!(queue.waiting().loudness() > 0.99);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(queue.waiting().loudness(), 0.0);
        // It is taken in pieces that no stretch fits in: they are over when they are, not later.
        let mut queue = queue;
        queue.waiting.get_mut().unwrap().stretch = 100;
        let began = Instant::now();
        for _ in 0..20 {
            queue.waiting().samples.extend([1.0, 1.0]);
            queue.take(&mut [0; 8]);
        }
        let until = queue.waiting().until.unwrap();
        assert!(until - began < Duration::from_millis(1100));
        queue.waiting().samples.extend([1.0, 1.0]);
        queue.take(&mut [0; 8]);
        queue.waiting().quiet = true;
        assert_eq!(queue.waiting().loudness(), 0.0);
    }

    #[test]
    fn what_is_held_goes_on_where_it_was() {
        let queue = Queue::default();
        let mut bytes = [1; 8];
        queue.waiting().keep = 1;
        queue.waiting().samples.extend([0.1, 0.2, 0.3]);
        assert_eq!(queue.take(&mut bytes), 8);
        queue.waiting().held = Some(Instant::now() + HELD);
        queue.waiting().back = true;
        assert_eq!((queue.take(&mut bytes), bytes), (8, [0; 8]));
        // By itself, too, if nobody says so; and from a little before.
        queue.waiting().held = Some(Instant::now());
        assert_eq!(queue.take(&mut bytes), 8);
        assert_eq!(bytes[..4], 0.2_f32.to_le_bytes());
        assert_eq!(bytes[4..], 0.3_f32.to_le_bytes());
    }

    #[test]
    fn what_waits_is_taken_in_turn_with_silence_between() {
        let queue = Queue::default();
        let mut bytes = [1; 14];
        let mut take = || {
            let filled = queue.take(&mut bytes);
            let (samples, _) = bytes[..filled].as_chunks::<4>();
            samples
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect::<Vec<f32>>()
        };
        queue.waiting().samples.extend([0.1, 0.2, 0.3, 0.4]);
        assert_eq!(take(), [0.1, 0.2, 0.3]);
        // It waits for more, and has the server wait, too.
        assert_eq!(take(), [0.4, 0.0, 0.0]);
        queue.waiting().samples.push_back(0.5);
        queue.waiting().ended = true;
        assert_eq!(take(), [0.5]);
        assert!(take().is_empty());
        *queue.waiting() = Waiting::default();
        queue.waiting().samples.push_back(0.6);
        queue.waiting().quiet = true;
        assert!(take().is_empty());
    }

    #[test]
    fn what_an_output_plays_is_no_microphone() {
        assert!(is_monitor(c"alsa_output.pci.analog-stereo.monitor", None));
        assert!(is_monitor(c"speakers", Some(3)));
        assert!(!is_monitor(c"alsa_input.pci.analog-stereo", None));
    }
}
