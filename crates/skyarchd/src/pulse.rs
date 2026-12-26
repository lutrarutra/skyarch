//! The volume and mute of the default output, through the PulseAudio protocol: what PipeWire's
//! `pipewire-pulse` answers, and what most volume controls speak (GNOME's and KDE's, pavucontrol,
//! Waybar). Each call is one short connection on the server's socket, written and read in plain
//! Rust (the `pulseaudio` crate's messages), with no library of the sound server's linked in.
//!
//! Volumes are percentages as volume controls show them: the server's own scale, where 100% is the
//! output's full level, with no amplification beyond it.

use std::ffi::CString;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use pulseaudio::protocol::{
    self, AuthParams, AuthReply, ChannelVolume, Command, GetSinkInfo, Prop, Props, ServerInfo,
    SetClientNameReply, SetDeviceMuteParams, SetDeviceVolumeParams, SinkInfo, Volume,
};

use crate::desktop::Error;

/// The longest the sound server may take to answer.
const TIMEOUT: Duration = Duration::from_secs(2);

/// The default output: its index, volume in percent and whether it is muted.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    index: u32,
    channels: usize,
    pub percent: u8,
    pub muted: bool,
}

/// A connection to the sound server, authenticated and named.
struct Connection {
    socket: BufReader<UnixStream>,
    version: u16,
    sequence: u32,
}

impl Connection {
    fn open() -> Result<Connection, Error> {
        let path = pulseaudio::socket_path_from_env()
            .ok_or("the sound server isn't running (no PulseAudio socket; pipewire-pulse)")?;
        let stream = UnixStream::connect(&path)
            .map_err(|e| format!("the sound server can't be reached ({e}); pipewire-pulse"))?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut connection = Connection {
            socket: BufReader::new(stream),
            version: protocol::MAX_VERSION,
            sequence: 0,
        };
        let auth: AuthReply = connection.ask(&Command::Auth(AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie: skyarch_voice::audio::cookie(),
        }))?;
        connection.version = protocol::MAX_VERSION.min(auth.version);
        let mut props = Props::new();
        props.set(Prop::ApplicationName, CString::new("skyarch")?);
        let _: SetClientNameReply = connection.ask(&Command::SetClientName(props))?;
        Ok(connection)
    }

    fn send(&mut self, command: &Command) -> Result<u32, Error> {
        self.sequence += 1;
        protocol::write_command_message(
            self.socket.get_mut(),
            self.sequence,
            command,
            self.version,
        )?;
        Ok(self.sequence)
    }

    /// Sends a command and reads its reply.
    fn ask<T: protocol::CommandReply>(&mut self, command: &Command) -> Result<T, Error> {
        self.send(command)?;
        let (_, reply) = protocol::read_reply_message::<T>(&mut self.socket, self.version)?;
        Ok(reply)
    }

    /// Sends a command that answers only that it was done.
    fn tell(&mut self, command: &Command) -> Result<(), Error> {
        self.send(command)?;
        protocol::read_ack_message(&mut self.socket)?;
        Ok(())
    }

    fn default_output(&mut self) -> Result<Output, Error> {
        let server: ServerInfo = self.ask(&Command::GetServerInfo)?;
        let name = server.default_sink_name.ok_or("there is no sound output")?;
        let sink: SinkInfo = self.ask(&Command::GetSinkInfo(GetSinkInfo {
            index: None,
            name: Some(name),
        }))?;
        let loudest = sink
            .cvolume
            .channels()
            .iter()
            .map(Volume::as_u32)
            .max()
            .unwrap_or(0);
        Ok(Output {
            index: sink.index,
            channels: sink.cvolume.channels().len().max(1),
            percent: percent(loudest),
            muted: sink.muted,
        })
    }
}

/// The default output now.
pub fn output() -> Result<Output, Error> {
    Connection::open()?.default_output()
}

/// Sets the default output's volume, every channel alike.
pub fn set_volume(percent: u8) -> Result<(), Error> {
    let mut connection = Connection::open()?;
    let output = connection.default_output()?;
    let mut volume = ChannelVolume::empty();
    for _ in 0..output.channels {
        volume.push(Volume::from_u32_clamped(raw(percent)));
    }
    connection.tell(&Command::SetSinkVolume(SetDeviceVolumeParams {
        device_index: Some(output.index),
        device_name: None,
        volume,
    }))
}

/// Mutes or unmutes the default output.
pub fn set_muted(muted: bool) -> Result<(), Error> {
    let mut connection = Connection::open()?;
    let output = connection.default_output()?;
    connection.tell(&Command::SetSinkMute(SetDeviceMuteParams {
        device_index: Some(output.index),
        device_name: None,
        mute: muted,
    }))
}

/// A raw volume as a percentage, rounded: 65536 is 100.
fn percent(raw: u32) -> u8 {
    let norm = u64::from(Volume::NORM.as_u32());
    let percent = (u64::from(raw) * 100 + norm / 2) / norm;
    u8::try_from(percent.min(100)).expect("at most 100")
}

/// A percentage as a raw volume.
fn raw(percent: u8) -> u32 {
    let norm = u64::from(Volume::NORM.as_u32());
    u32::try_from(norm * u64::from(percent.min(100)) / 100).expect("at most the norm")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_are_the_servers_scale() {
        assert_eq!(raw(100), Volume::NORM.as_u32());
        assert_eq!(raw(0), 0);
        for p in [0, 1, 33, 50, 99, 100] {
            assert_eq!(percent(raw(p)), p);
        }
        // Above full level reads as full: the setting doesn't go beyond it.
        assert_eq!(percent(Volume::NORM.as_u32() * 3 / 2), 100);
    }
}
