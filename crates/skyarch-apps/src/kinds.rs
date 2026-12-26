//! The kinds of apps that a person has a default one of, as Settings, Default apps lists them.

/// A kind of app, and the types that go with it: the first one says who can be it.
#[derive(Debug)]
pub struct Kind {
    pub name: &'static str,
    pub about: &'static str,
    pub types: &'static [&'static str],
}

/// The type that says which app is the browser.
pub const BROWSER: &str = "x-scheme-handler/https";
/// PDF documents.
pub const PDF: &str = "application/pdf";

/// All of them, but the terminal, which has a list of its own (`Apps::terminal`).
pub const KINDS: &[Kind] = &[
    Kind {
        name: "Web browser",
        about: "Links and web pages",
        types: &[
            BROWSER,
            "x-scheme-handler/http",
            "text/html",
            "application/xhtml+xml",
        ],
    },
    Kind {
        name: "Email",
        about: "Links to an address",
        types: &["x-scheme-handler/mailto"],
    },
    Kind {
        name: "Calendar",
        about: "Invitations and calendar files",
        types: &["text/calendar", "x-scheme-handler/webcal"],
    },
    Kind {
        name: "File manager",
        about: "Folders",
        types: &["inode/directory"],
    },
    Kind {
        name: "Text editor",
        about: "Text files, and code without an app of its own",
        types: &["text/plain"],
    },
    Kind {
        name: "Image viewer",
        about: "Photos and pictures",
        types: &[
            "image/png",
            "image/jpeg",
            "image/gif",
            "image/webp",
            "image/avif",
            "image/heif",
            "image/jxl",
            "image/tiff",
            "image/bmp",
            "image/svg+xml",
        ],
    },
    Kind {
        name: "PDF viewer",
        about: "PDF documents",
        types: &[PDF],
    },
    Kind {
        name: "Video player",
        about: "Films and clips",
        // As config/applications/hyprland-mimeapps.list has them. Some have two names, and which one a
        // program asks for differs: GIO goes by the MIME database's, xdg-open by what `file` says.
        types: &[
            "video/mp4",
            "video/x-m4v",
            "video/matroska",
            "video/x-matroska",
            "video/webm",
            "video/quicktime",
            "video/vnd.avi",
            "video/x-msvideo",
            "video/mpeg",
            "video/mp2t",
            "video/ogg",
            "video/x-ogm+ogg",
            "video/x-theora+ogg",
            "video/x-flv",
            "video/3gpp",
            "video/3gpp2",
            "video/x-ms-wmv",
            "application/vnd.ms-asf",
            "video/x-ms-asf",
        ],
    },
    Kind {
        name: "Music player",
        about: "Songs and recordings",
        types: &[
            "audio/mpeg",
            "audio/flac",
            "audio/mp4",
            "audio/aac",
            "audio/ogg",
            "audio/x-vorbis+ogg",
            "audio/x-opus+ogg",
            "audio/x-flac+ogg",
            "audio/vnd.wave",
            "audio/x-wav",
            "audio/x-ms-wma",
            "audio/x-aiff",
            "audio/matroska",
            "audio/x-matroska",
        ],
    },
];
