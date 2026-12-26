//! Sets of app icons: the person's own, and those that come with skyarch.
//!
//! A [set](sets::Set) is a folder with a picture per app, for the light theme and, if wanted, another for the dark one.
//! What goes into it is [checked](picture::Picture) and written anew: an SVG by [`svg`], which knows shapes, groups and
//! gradients and nothing else; a PNG by decoding it. Programs don't read a set: they follow the desktop's icon theme, so
//! one is [made](theme) of the set that is chosen, over the icon theme that the person had. The shell does it.
//!
//! An icon goes by its [key](key::Key), which comes from the app's desktop entry and is the only thing that names a file.

pub mod agents;
pub mod key;
pub mod picture;
pub mod sets;
pub mod svg;
pub mod theme;

pub use key::{Key, Named};
pub use picture::{Kind, Picture};
pub use sets::{GLASS, Icon, Set, Sets, Shot};
