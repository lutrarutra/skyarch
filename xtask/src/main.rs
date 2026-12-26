//! Project automation, run as `cargo xtask <task>`.
//!
//! - `ci`: the checks CI runs: format, clippy, tests, and clippy for aarch64 (see aarch64.rs).
//! - `deploy`: copy the source to the development VM over SSH, then build and test it there. Not
//!   while a benchmark has the VM, or has left it to be put back. `deploy --undo` takes it away again
//!   where skyarch's packages are installed.
//! - `vm <command>…`: run a command in the VM over SSH. Not while either of these has the VM.
//! - `bench`: the task suite in the VM, one report per run (see bench.rs).
//! - `iso`: the packages and the live medium (see iso.rs).
//! - `licenses`: the license texts of the crates in the programs, for the packages (see licenses.rs).
//! - `look`: the look of libadwaita's apps, from the tokens of skyarch's own windows (see look.rs).
//!
//! The VM is an SSH host, `skyarch-dev` by default (set `SKYARCH_VM` to change it). It may be a real
//! computer too, such as a Mac (docs/mac.md), or with `SKYARCH_VM=here` this one: then nothing is copied,
//! and the working tree is built where it is. Inside WSL2
//! the VM's network is reachable only from Windows, so the Windows `ssh.exe` is used there (set
//! `SKYARCH_SSH` to choose another SSH client). See docs/hello-world.md, Development loop.

use std::env;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};

mod aarch64;
mod bench;
mod gtk3;
mod install;
mod iso;
mod licenses;
mod look;
mod names;
#[cfg(test)]
mod packages;
#[cfg(test)]
mod terminal;

const USAGE: &str = "\
Usage: cargo xtask <task>

Tasks:
  ci                 format check, clippy, tests, clippy for aarch64 (what CI runs)
  deploy             copy the source to the VM, build and test it there; refused while a
                     benchmark has the VM, or has left it to be put back
  deploy --undo      back to the installed packages there
  vm <command>...    run a command in the VM; refused while a benchmark or a deploy has it
{bench}
{iso}
  licenses [--check]  collect the licenses of the crates into packaging/licenses/rust-crates.txt; --check: say
                     whether it is up to date
  look               make config/gtk-4.0/skyarch.css, the look of libadwaita's apps, and config/themes,
                     that of GTK 3's, anew: after a change to ui.css, accent.rs, look.css or gtk3.css

Environment:
  SKYARCH_VM         SSH host of the development VM (default: skyarch-dev), or here: this computer
  SKYARCH_SSH        SSH client (default: ssh.exe inside WSL2, ssh elsewhere)
  SKYARCH_VMX        the VM's .vmx file, for bench (default: the one VM running)
  SKYARCH_VMRUN      VMware's vmrun, for bench (default: VMware Workstation's)
  SKYARCH_ISO_DIR    where iso builds (default: /var/tmp/skyarch-iso)";

/// Where the source lives in the VM: **replaced** on each deploy. The build output sits outside it
/// (~/.cache/skyarch/build), so that builds stay incremental.
const REMOTE_SRC: &str = "src/skyarch";

/// What `SKYARCH_VM` says for this computer, in place of an SSH host.
const HERE: &str = "here";

type Result<T = ()> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("ci") => ci(),
        Some("deploy") => match args.get(1).map(String::as_str) {
            None => bench::deploy_alone(|| deploy(Source::WorkingTree, "")),
            Some("--undo") => bench::deploy_alone(undo),
            Some(other) => Err(format!("unknown argument {other:?}\n\n{}", usage())),
        },
        Some("vm") if args.len() > 1 => bench::vm_shared(|| vm(&args[1..])),
        Some("bench") => bench::bench(&args[1..]),
        Some("iso") => iso::iso(&args[1..]),
        Some("look") => look::look(),
        Some("licenses") => match args.get(1).map(String::as_str) {
            None => licenses::licenses(false),
            Some("--check") => licenses::licenses(true),
            Some(other) => Err(format!("unknown argument {other:?}\n\n{}", usage())),
        },
        Some("-h" | "--help") | None => {
            println!("{}", usage());
            Ok(())
        }
        Some(other) => Err(format!("unknown task {other:?}\n\n{}", usage())),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> String {
    USAGE
        .replace("{bench}", bench::USAGE)
        .replace("{iso}", iso::USAGE)
}

/// What `deploy` copies to the VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The working tree as it is, with the git history.
    WorkingTree,
    /// The last commit only: what a benchmark measures, whatever else is being edited.
    Head,
}

/// The daemon's speech recognition.
const SPEECH: &str = "skyarchd/speech";

/// The crates that need GTK 4 to build, or cairo from it; the shell and the login screen gtk4-layer-shell too.
const GTK_CRATES: [&str; 6] = [
    "skyarch-ui",
    "skyarch-pages",
    "skyarch-settings",
    "skyarch-shell",
    "skyarch-greeter",
    "skyarch-wallpaper",
];

/// The crate that needs libflatpak to build.
const FLATPAK_CRATE: &str = "skyarch-flatpak";

/// The crate that needs libalpm to build: pacman brings it.
const PKGD_CRATE: &str = "skyarch-pkgd";

/// Whether pkg-config finds all of `packages`.
fn has_libraries(packages: &[&str]) -> bool {
    Command::new("pkg-config")
        .arg("--exists")
        .args(packages)
        .status()
        .is_ok_and(|s| s.success())
}

fn ci() -> Result {
    let root = workspace_root();
    names::check(&root)?;
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    // skyarch's windows and the Flatpak worker build where their libraries' development files are
    // (Arch, CI); elsewhere they are left out.
    let gtk_out = GTK_CRATES.map(|name| ["--exclude", name]).concat();
    let flatpak_out = ["--exclude", FLATPAK_CRATE];
    let mut left_out: Vec<&str> = Vec::new();
    if !has_libraries(&["gtk4 >= 4.12", "gtk4-layer-shell-0"]) {
        eprintln!(
            "xtask: GTK 4 or gtk4-layer-shell not found by pkg-config: {} left out",
            GTK_CRATES.join(", ")
        );
        left_out.extend(&gtk_out);
    }
    if !has_libraries(&["flatpak"]) {
        eprintln!("xtask: libflatpak not found by pkg-config: {FLATPAK_CRATE} left out");
        left_out.extend(flatpak_out);
    }
    if !has_libraries(&["libalpm"]) {
        eprintln!("xtask: libalpm not found by pkg-config: {PKGD_CRATE} left out");
        left_out.extend(["--exclude", PKGD_CRATE]);
    }
    let left_out = left_out.as_slice();
    // Speech recognition is whisper.cpp, built with cmake. CI installs it, and the package needs it;
    // a developer machine without it checks the daemon that can't hear.
    let cmake = Command::new("cmake")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !cmake && env::var_os("CI").is_some() {
        return Err("no cmake, which speech recognition is built with".into());
    }
    if !cmake {
        eprintln!("xtask: no cmake: checked without speech recognition ({SPEECH})");
    }
    let speech: &[&str] = if cmake { &["--features", SPEECH] } else { &[] };
    let steps: Vec<Vec<&str>> = vec![
        vec!["fmt", "--all", "--check"],
        [
            &["clippy", "--workspace", "--all-targets", "--locked"],
            speech,
            left_out,
            &["--", "-D", "warnings"],
        ]
        .concat(),
        // One run tells all that fails, not only the first crate's.
        [
            &["test", "--workspace", "--locked", "--no-fail-fast"],
            speech,
            left_out,
        ]
        .concat(),
    ];
    // Tests that need a bus of their own skip themselves without dbus-daemon, but not where it is
    // known to be there, nor in CI.
    let has_bus = Command::new("dbus-daemon")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let needs_bus = has_bus || env::var_os("CI").is_some();
    if !needs_bus {
        eprintln!("xtask: no dbus-daemon: the tests that need one are skipped (CI runs them)");
    }
    for step in steps {
        let mut step_command = Command::new(&cargo);
        step_command.args(step).current_dir(&root);
        if needs_bus {
            step_command.env("SKYARCH_TEST_DBUS", "1");
        }
        run(&mut step_command)?;
    }
    licenses::licenses(true)?;
    aarch64::clippy(&cargo, &root)
}

/// `before_restart` is run in the VM once the new build is there and before its daemon starts.
fn deploy(from: Source, before_restart: &str) -> Result {
    let host = vm_host();
    let build = format!("{BUILD}\n{}", install::script(before_restart)?);
    if host == HERE {
        eprintln!("xtask: building and installing on this computer");
        return on_this_computer(&format!("set -eu\n{build}"));
    }

    // The source goes over as a tar stream on the SSH connection's stdin, after the script: one connection,
    // no temporary files, and files deleted here are deleted there too. From the working tree the
    // git history goes along, so the VM can build the package from it
    // (SKYARCH_GIT=~/src/skyarch).
    let mut tar = match from {
        Source::WorkingTree => {
            let mut tar = Command::new("tar");
            tar.args(["--create", "--gzip", "--file=-", "--exclude=./target", "."]);
            tar
        }
        Source::Head => {
            let mut git = Command::new("git");
            git.args(["archive", "--format=tar.gz", "HEAD"]);
            git
        }
    };
    let mut tar = tar
        .current_dir(workspace_root())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start tar: {e}"))?;
    let source = tar.stdout.take().ok_or("tar has no stdout")?;

    // An archive's files carry the commit's time, which can be older than the last build in the
    // VM: they are touched, so cargo rebuilds what they make.
    let touch = if from == Source::Head { " --touch" } else { "" };
    let script = format!(
        "set -eu
rm -rf ~/{REMOTE_SRC}
mkdir -p ~/{REMOTE_SRC}
tar --extract --gzip{touch} --file=- --directory ~/{REMOTE_SRC}
cd ~/{REMOTE_SRC}
{build}"
    );
    eprintln!("xtask: deploying to {host}");
    let (status, sent) = with_script(&mut ssh_command(&host), &script, source)?;
    let tar_status = tar.wait().map_err(|e| format!("tar: {e}"))?;
    // Where ssh ended before it had everything, tar was broken off by that.
    if sent.is_ok() && !tar_status.success() {
        return Err(format!("packing the source failed: {tar_status}"));
    }
    if !status.success() {
        return Err(format!("deploy failed in the VM: {status}"));
    }
    sent.map_err(|e| format!("the source didn't get to the VM: {e}"))
}

/// Has `ssh` run `script`, with `input` as its stdin: how that ended, and whether all of the input was taken.
/// The script goes ahead of the input, as a Windows command line holds 8191 characters at most in ssh.exe.
fn with_script(
    ssh: &mut Command,
    script: &str,
    mut input: impl Read,
) -> Result<(ExitStatus, io::Result<()>)> {
    let mut child = ssh
        // `head` takes no more than it is told to, and leaves the rest to the script.
        .arg(format!("exec sh -c \"$(head -c {})\"", script.len()))
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start ssh: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("ssh has no stdin")?;
    let sent = stdin
        .write_all(script.as_bytes())
        .and_then(|()| io::copy(&mut input, &mut stdin))
        .map(drop);
    // The end of both, for the script and for whoever still writes the input.
    drop((stdin, input));
    let status = child.wait().map_err(|e| format!("ssh: {e}"))?;
    Ok((status, sent))
}

/// Builds and tests the source in the current folder, with the build output apart from it and from the programs that
/// run. Those are replaced only once the tests have passed, all at once: what fails leaves everything as it was. They
/// stay at one path (config/hypr/development.lua has it too), as Hyprland lets programs see the screen by it.
const BUILD: &str = "\
export CARGO_TARGET_DIR=~/.cache/skyarch/build
programs=~/.cache/skyarch/target/release
# Both were in one folder once. What cargo keeps moves, so that nothing is compiled again, and the programs stay
# where they run. deps goes last, so that this goes on where it was broken off.
if [ -d $programs/deps ] && [ ! -e $CARGO_TARGET_DIR/release/deps ]; then
  mkdir -p $CARGO_TARGET_DIR/release
  # Of its own, and no other name of a program that runs: a linker may write into it.
  find $programs/deps -type f -perm -u+x -links +1 -exec sh -c 'cp -p \"$1\" \"$1.new\" && mv \"$1.new\" \"$1\"' sh {} \\;
  find ~/.cache/skyarch/target -mindepth 1 -maxdepth 1 ! -name release -exec mv -t $CARGO_TARGET_DIR {} +
  find $programs -mindepth 1 -maxdepth 1 ! -name deps ! '(' -type f -perm -u+x ')' \
    -exec mv -t $CARGO_TARGET_DIR/release {} +
  mv $programs/deps $CARGO_TARGET_DIR/release/
fi
# Speech recognition (whisper.cpp) is built with cmake; without it the daemon says that it can't hear.
speech='--features skyarchd/speech'
if ! command -v cmake >/dev/null; then
  speech=
  echo 'no cmake: built without speech recognition (sudo pacman -S --needed cmake)'
fi
# Without Flatpak there the worker can't be built, and skyarchd offers no apps to install.
left_out=
if ! pkg-config --exists flatpak; then
  echo 'flatpak is not installed: skyarch-flatpak left out'
  left_out='--exclude skyarch-flatpak'
fi
echo '== build'
cargo build --workspace $left_out --release --locked $speech
echo '== test'
cargo test --workspace $left_out --release --locked $speech
echo '== run'
\"$CARGO_TARGET_DIR\"/release/skyarch --version
\"$CARGO_TARGET_DIR\"/release/skyarchd --version
echo '== put in place'
# Copies, for the same reason. What can fail comes first; the renames then follow each other at once.
rm -rf $programs/.new
mkdir -p $programs/.new
find $CARGO_TARGET_DIR/release -maxdepth 1 -type f -perm -u+x -name 'skyarch*' \
  -exec cp -p --reflink=auto -t $programs/.new {} +
mv -f $programs/.new/* $programs/
rmdir $programs/.new";

/// Takes the development build away, where the packages are to go back to.
fn undo() -> Result {
    let script = format!("set -eu\n{}", install::UNDO);
    let host = vm_host();
    if host == HERE {
        return on_this_computer(&script);
    }
    run(ssh_command(&host).arg(script))
}

/// Runs a script on this computer, in the working tree.
fn on_this_computer(script: &str) -> Result {
    let status = Command::new("sh")
        .args(["-c", script])
        .current_dir(workspace_root())
        .status()
        .map_err(|e| format!("could not start sh: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("it failed on this computer: {status}"))
    }
}

fn vm(command: &[String]) -> Result {
    let command = command.join(" ");
    match vm_host().as_str() {
        HERE => on_this_computer(&command),
        host => run(ssh_command(host).arg(command)),
    }
}

/// An SSH command to `host` that never prompts: key authentication only.
fn ssh_command(host: &str) -> Command {
    let mut command = Command::new(ssh_client());
    command.args(["-o", "BatchMode=yes", host]);
    command
}

fn vm_host() -> String {
    env::var("SKYARCH_VM").unwrap_or_else(|_| "skyarch-dev".into())
}

fn ssh_client() -> String {
    if let Ok(client) = env::var("SKYARCH_SSH") {
        return client;
    }
    // WSL2 doesn't route to VMware's or Hyper-V's private networks; Windows does.
    if Path::new("/proc/sys/fs/binfmt_misc/WSLInterop").exists() {
        "ssh.exe".into()
    } else {
        "ssh".into()
    }
}

fn workspace_root() -> PathBuf {
    // xtask/ sits directly under the workspace root.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask has a parent directory")
        .to_path_buf()
}

fn run(command: &mut Command) -> Result {
    eprintln!("xtask: running {command:?}");
    let status = command
        .status()
        .map_err(|e| format!("could not start {:?}: {e}", command.get_program()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{:?} failed: {status}", command.get_program()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As ssh does it: the last argument goes to a shell.
    fn shell() -> Command {
        let mut shell = Command::new("sh");
        shell.arg("-c");
        shell
    }

    #[test]
    fn a_long_script_goes_ahead_of_its_input() {
        // Longer than ssh.exe takes on its command line, and with what shells go by.
        let filling = "# it's \"quoted\", $HOME and ü\n".repeat(400);
        let script = format!("set -eu\n{filling}[ \"$(cat)\" = 'the source' ]\nexit 7");
        assert!(script.len() > 8191);
        let mut ssh = shell();
        let (status, sent) = with_script(&mut ssh, &script, &b"the source"[..]).unwrap();
        assert_eq!(status.code(), Some(7));
        assert!(sent.is_ok());
        let longest = ssh.get_args().map(|arg| arg.len()).max();
        assert!(longest < Some(100));
        // The real one is no longer than that either.
        assert!(install::script("").unwrap().len() + BUILD.len() < 100_000);
    }

    #[test]
    fn programs_are_replaced_only_once_the_tests_have_passed() {
        use std::fs;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let runs = home.join(".cache/skyarch/target/release");
        let builds = home.join(".cache/skyarch/build/release");
        let program = |file: &Path, says: &str| {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, format!("#!/bin/sh\necho {says}\n")).unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        };
        // As it was with one folder: cargo's programs have a second name in deps.
        for name in ["skyarch", "skyarchd"] {
            program(&runs.join("deps").join(format!("{name}-1")), "old");
            fs::hard_link(runs.join("deps").join(format!("{name}-1")), runs.join(name)).unwrap();
        }
        fs::write(runs.join("skyarch.d"), "").unwrap();
        fs::write(runs.join(".cargo-lock"), "").unwrap();
        fs::write(runs.parent().unwrap().join(".rustc_info.json"), "").unwrap();
        program(
            &root.path().join("bin/cargo"),
            "\"$1\" >> \"$HOME/did\"
if [ $1 = test ]; then [ ! -e \"$HOME/broken\" ]; exit; fi
for name in skyarch skyarchd; do
  printf '#!/bin/sh\\necho new\\n' > $CARGO_TARGET_DIR/release/$name
  chmod +x $CARGO_TARGET_DIR/release/$name
done",
        );
        let path = format!("{}:/usr/bin:/bin", root.path().join("bin").display());
        let deploy = || {
            let done = shell()
                .arg(format!("set -eu\n{BUILD}\necho \"in $programs\""))
                .current_dir(root.path())
                .env("HOME", &home)
                .env("PATH", &path)
                .output()
                .unwrap();
            (
                done.status.success(),
                String::from_utf8(done.stdout).unwrap(),
            )
        };
        let says = |name: &str| fs::read_to_string(runs.join(name)).unwrap();
        let before = fs::metadata(runs.join("skyarchd")).unwrap().ino();

        fs::write(home.join("broken"), "").unwrap();
        assert!(!deploy().0);
        assert!(says("skyarch").contains("old") && says("skyarchd").contains("old"));
        assert_eq!(fs::metadata(runs.join("skyarchd")).unwrap().ino(), before);
        // What cargo keeps has moved, and isn't the program that runs any more.
        for kept in [
            "deps/skyarchd-1",
            "skyarch.d",
            ".cargo-lock",
            "../.rustc_info.json",
        ] {
            assert!(builds.join(kept).exists(), "{kept}");
        }
        assert!(!runs.join("deps").exists());
        assert_ne!(
            fs::metadata(builds.join("deps/skyarchd-1")).unwrap().ino(),
            before
        );

        fs::remove_file(home.join("broken")).unwrap();
        let (done, said) = deploy();
        assert!(
            done && said.ends_with(&format!("in {}\n", runs.display())),
            "{said}"
        );
        assert!(says("skyarch").contains("new") && says("skyarchd").contains("new"));
        let mut there: Vec<_> = fs::read_dir(&runs)
            .unwrap()
            .map(|f| f.unwrap().file_name())
            .collect();
        there.sort();
        assert_eq!(there, ["skyarch", "skyarchd"]);
        assert_ne!(
            fs::metadata(runs.join("skyarchd")).unwrap().ino(),
            fs::metadata(builds.join("skyarchd")).unwrap().ino()
        );
    }

    #[test]
    fn a_script_that_ends_early_is_said_to_have_failed() {
        let (status, sent) = with_script(&mut shell(), "exit 3", io::repeat(b'x')).unwrap();
        assert_eq!(status.code(), Some(3));
        assert!(sent.is_err());
    }
}
