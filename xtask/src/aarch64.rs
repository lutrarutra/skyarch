//! The aarch64 part of `ci`: clippy over the workspace for `aarch64-unknown-linux-gnu`, from any
//! computer.
//!
//! Clippy never links, so the C libraries behind some crates needn't exist for aarch64, only their
//! build scripts have to finish. With an aarch64 C compiler (`aarch64-linux-gnu-gcc`, as in CI)
//! they compile their C for real, which checks that too; without one, `stand-in-cc.sh` writes
//! empty files in its place.
//!
//! skyarch's windows, the Flatpak worker and the service for packages are left out: their libraries are
//! found by pkg-config, which has none for aarch64 here. Without Rust's aarch64 target the whole step is skipped, except
//! in CI.

use std::env;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::{FLATPAK_CRATE, GTK_CRATES, PKGD_CRATE, Result, run};

const TARGET: &str = "aarch64-unknown-linux-gnu";

pub fn clippy(cargo: &str, root: &Path) -> Result {
    if cfg!(target_arch = "aarch64") {
        return Ok(()); // The first clippy was this one.
    }
    let in_ci = env::var_os("CI").is_some();
    if !has_target(root, TARGET) {
        if in_ci {
            return Err(format!("Rust's target {TARGET} isn't installed"));
        }
        eprintln!(
            "xtask: skipped clippy for aarch64, CI runs it: to run it here, `rustup target add {TARGET}`"
        );
        return Ok(());
    }
    let mut command = Command::new(cargo);
    command
        .args(["clippy", "--workspace", "--all-targets", "--locked"])
        .args(["--target", TARGET])
        .args(GTK_CRATES.map(|name| ["--exclude", name]).concat())
        .args(["--exclude", FLATPAK_CRATE, "--exclude", PKGD_CRATE])
        .args(["--", "-D", "warnings"])
        .current_dir(root);
    if !has_compiler() {
        if in_ci {
            return Err("no C compiler for aarch64 that runs (aarch64-linux-gnu-gcc)".into());
        }
        eprintln!(
            "xtask: no C compiler for aarch64 (aarch64-linux-gnu-gcc): the C code isn't checked for aarch64"
        );
        let stand_in = root.join("xtask/stand-in-cc.sh");
        command
            .env("CC_aarch64_unknown_linux_gnu", &stand_in)
            .env("AR_aarch64_unknown_linux_gnu", &stand_in);
    }
    run(&mut command)
}

/// Whether Rust's standard library for `target` is there, for the toolchain used in `root`.
fn has_target(root: &Path, target: &str) -> bool {
    Command::new(env::var_os("RUSTC").unwrap_or("rustc".into()))
        .args(["--print", "target-libdir", "--target", target])
        .current_dir(root)
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|printed| printed.status.success())
        .and_then(|printed| String::from_utf8(printed.stdout).ok())
        .is_some_and(|dir| Path::new(dir.trim()).is_dir())
}

/// Whether the C compiler the build scripts would take for aarch64 runs.
fn has_compiler() -> bool {
    runs(&env::var("CC_aarch64_unknown_linux_gnu").unwrap_or("aarch64-linux-gnu-gcc".into()))
}

/// Whether `compiler` is a program here: its name or path, perhaps behind another
/// (`ccache aarch64-linux-gnu-gcc`).
fn runs(compiler: &str) -> bool {
    let mut words = compiler.split_whitespace();
    words.next().is_some_and(|program| {
        Command::new(program)
            .args(words)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_has_to_be_installed() {
        let root = crate::workspace_root();
        assert!(!has_target(&root, "no-such-target"));
        // One Rust knows, and that nobody here builds for.
        assert!(!has_target(&root, "sparc64-unknown-netbsd"));
    }

    #[test]
    fn a_compiler_has_to_exist() {
        assert!(runs(env!("CARGO")));
        assert!(runs(concat!("env ", env!("CARGO"))));
        assert!(!runs("no-such-compiler"));
        assert!(!runs("env no-such-compiler"));
        assert!(!runs(""));
    }

    /// One that isn't left out fails only in CI: a Mac doesn't run this clippy.
    #[test]
    fn crates_with_gtks_libraries_are_left_out() {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(crate::workspace_root().join("crates")).unwrap() {
            let folder = entry.unwrap();
            let Ok(manifest) = std::fs::read_to_string(folder.path().join("Cargo.toml")) else {
                continue;
            };
            let draws = manifest.lines().any(|line| {
                line.contains("package = \"gtk4\"")
                    || ["gtk4", "cairo-rs", "pango"]
                        .iter()
                        .any(|name| line.starts_with(name))
            });
            if draws {
                found.push(folder.file_name().into_string().unwrap());
            }
        }
        found.sort();
        let mut left_out = crate::GTK_CRATES.map(String::from).to_vec();
        left_out.sort();
        assert_eq!(found, left_out);
    }
}
