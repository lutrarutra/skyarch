//! What a person has to know before they use skyarch, and agrees to: in the installer before anything is asked, and at the
//! first login. The words are here alone, and have a [`VERSION`].

/// Raised when the words change in a way that people should read again: the first login's window then comes up once
/// more, with this page.
pub const VERSION: u32 = 1;

pub const TITLE: &str = "Before you start";

pub const ABOUT: &str = "skyarch is a development version. Please read this first.";

/// Each in a few words, and what it means.
pub const POINTS: [(&str, &str); 5] = [
    (
        "It isn't ready for everyday use",
        "Don't rely on it for important work. Things can break and files can be lost, so keep a backup of what \
         matters to you.",
    ),
    (
        "An agent can do things you didn't expect",
        "AI agents act by themselves and make mistakes. They can change, delete or send something you didn't mean. \
         skyarch asks you before some of it, but that doesn't catch everything.",
    ),
    (
        "What it reads can mislead it",
        "Text on web pages, in emails and in files can be written to give an agent orders (prompt injection). It may \
         then do what that text says, and not what you asked for.",
    ),
    (
        "It can cost a lot of money",
        "Online services may charge for each use of their models, and an agent can use a lot in a short time. Set a \
         spending limit at your provider.",
    ),
    (
        "You use it at your own risk",
        "skyarch is free software under the MIT licence, and comes without any warranty.",
    ),
];

/// Beside the box to tick, without which it doesn't go on.
pub const AGREE: &str = "I understand, and use skyarch at my own risk";

/// Under it at the first login, where the desktop is there already.
pub const OTHERWISE: &str = "If you'd rather not, close this window. Your desktop works all the same, and this is asked \
                             again at the next login.";
