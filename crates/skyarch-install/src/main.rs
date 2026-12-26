//! `skyarch-installd`: installs skyarch on a disk, for the *Install skyarch* window (`lib.rs`).

fn main() -> std::process::ExitCode {
    skyarch_install::installd()
}
