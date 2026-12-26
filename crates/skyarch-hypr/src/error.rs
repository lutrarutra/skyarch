use std::fmt;
use std::io;
use std::path::PathBuf;

/// What can go wrong talking to Hyprland.
#[derive(Debug)]
pub enum Error {
    /// No running Hyprland instance was found.
    NoInstance(String),
    /// Connecting, writing or reading a socket failed.
    Io {
        /// The socket involved.
        socket: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// Hyprland's reply wasn't the JSON we expected.
    Json {
        /// The request that was sent.
        request: String,
        /// The underlying error.
        source: serde_json::Error,
    },
    /// Hyprland answered with an error message instead of a result.
    Hyprland {
        /// The request that was sent.
        request: String,
        /// Hyprland's reply.
        reply: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoInstance(why) => write!(f, "no running Hyprland instance found: {why}"),
            Error::Io { socket, source } => write!(f, "{}: {source}", socket.display()),
            Error::Json { request, source } => {
                write!(f, "unexpected reply to {request:?}: {source}")
            }
            Error::Hyprland { request, reply } => {
                write!(f, "Hyprland refused {request:?}: {}", reply.trim())
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            Error::Json { source, .. } => Some(source),
            Error::NoInstance(_) | Error::Hyprland { .. } => None,
        }
    }
}
