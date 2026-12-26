//! Arch's packages for skyarch, all but libalpm itself: `skyarch-pkgd` is the service with root's
//! rights that installs packages and upgrades the system, and this is what it is made of.
//!
//! - [`config`] reads pacman's settings, as pacman does.
//! - [`plan`] is what a job comes to: worked out first, approved, and compared before it is done.
//! - [`lists`] keeps the lists of packages a plan is made with apart from pacman's own.
//! - [`work`] is how a job is done, by whatever has [`work::Library`]: libalpm in `skyarch-pkgd`.
//! - [`troubles`] notes which hooks and scripts failed beside the packages.
//! - [`gate`] is the line between a job that can be given up and one that can't.
//! - [`worker`] has a job done in a process of its own ([`job`] is what the two say to each other).
//! - [`desk`] decides who may have what done, one job at a time.
//! - [`service`] is all that on the system bus, and [`client`] the other end of it.

pub mod client;
pub mod config;
pub mod desk;
pub mod gate;
pub mod job;
pub mod lists;
pub mod plan;
pub mod removing;
pub mod service;
pub mod system;
#[cfg(test)]
mod testing;
pub mod troubles;
pub mod work;
pub mod worker;
