//! Being on skyarch's live medium, which everything that touches a disk or a mount asks for.

use std::path::Path;

/// Shows that this is the live medium. What unmounts, wipes or installs takes one, and there is no other
/// way to get it, so a test or a service started by mistake can't do that to an installed system.
#[derive(Debug, Clone, Copy)]
pub struct Medium(());

impl Medium {
    pub fn here() -> Result<Medium, String> {
        Medium::at(Path::new("/run/archiso"))
    }

    /// archiso's start in the initramfs makes this folder, also when it copies the system to memory.
    fn at(made_by_archiso: &Path) -> Result<Medium, String> {
        if made_by_archiso.is_dir() {
            Ok(Medium(()))
        } else {
            Err("this isn't skyarch's live medium, so nothing is touched".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_medium_is_the_medium() {
        assert!(Medium::at(Path::new("/no such folder")).is_err());
        assert!(Medium::at(&std::env::temp_dir()).is_ok());
    }
}
