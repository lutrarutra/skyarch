//! NVIDIA's driver, for a computer that has such a card and not the driver: installed as llama.cpp is ([`crate::llama`]),
//! through skyarch-pkgd with an administrator's password, together with a full upgrade, so that it fits the kernel. What the
//! card is, and which packages are for it, is `skyarch_nvidia`'s to say (docs/nvidia.md).
//!
//! It isn't removed here: skyarch-pkgd removes no graphics driver.

use skyarch_nvidia::{STARTER, State};

use crate::llama::{Around, Llama};
use crate::packages::Kit;

/// None where there is nothing to install.
pub fn driver() -> Option<Llama> {
    match skyarch_nvidia::state() {
        State::Missing(packages) => {
            let around = Around::here(Kit::Nvidia, packages, STARTER);
            Some(Llama::with(around))
        }
        _ => None,
    }
}
