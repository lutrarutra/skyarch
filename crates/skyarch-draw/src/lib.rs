//! App icons that an agent draws.
//!
//! A [`Style`] is what the icons of a set share: rules in words, a frame, and colours by name. A [`Drawing`] is only what
//! is one icon's own, its shapes. [`compose`] puts the two together, once for the light theme and once for the dark one,
//! and has the result checked and written anew as every icon is (`skyarch_icons::svg`): what an agent sends is
//! untrusted. So an icon that is drawn a year later fits, and one word changes a colour of them all.
//!
//! What an agent draws goes into a [`Draft`], in a folder apart from the sets, and changes nothing on the desktop.
//! [`Draft::take`] makes a set of it; only the settings call that, for the person's click. To look at drawings, a
//! [`sheet`] shows them in the sizes that they are used in, drawn by a confined [program](render).

pub mod drafts;
pub mod guide;
#[allow(unsafe_code)]
// Limits for the program that draws are set between fork and exec, as in skyarch-skills.
pub mod render;
pub mod sheet;
pub mod style;

pub use drafts::{Draft, Drafts, Drawn};
pub use style::{Color, Drawing, Style, Themes, compose};
