//! Puts skyarch's packages on the web: signs them, adds them to the list that pacman reads, and uploads both to
//! Cloudflare R2. The images that people install skyarch from go there too. docs/release.md says how a release is made. Try it with `dev/release/try-publish.sh`.
//!
//! It is a program of its own, apart from xtask, as it runs beside the signing key: it has no dependencies, and asks
//! only programs that a plain Arch has with base-devel (gpg, curl, repo-add, vercmp, bsdtar).

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};

mod arch;
mod image;
mod list;
mod merge;
mod publish;
mod sign;
mod store;
mod wait;
mod zip;

const USAGE: &str = "\
Usage: skyarch-release <task>

  publish FOLDER [--new-list]   sign and publish the packages in FOLDER/x86_64 and FOLDER/aarch64
                                  --new-list  there is no list of one of them yet: start it
  lists ARCH                    the lists that were published, by their times
  back ARCH TIME                make the list of that time the present one again
  wait show PACKAGES ARCH DAYS WHY
                                the file that says to wait with an update, to look at.
                                PACKAGES: \"mesa=1:27.1-1 lua=5.5.1-1\"; ARCH: x86_64, aarch64 or both
  wait put PACKAGES ARCH DAYS WHY
                                puts it up, in place of the one that is there
  wait end                      nobody needs to wait any more
  image publish FILE CHANGES    publish skyarch-mac-VERSION.zip or skyarch-pc-VERSION.iso, to install skyarch from.
                                CHANGES: what is new, a line for the website
  image try FILE FOLDER         only look at it, and write a Mac's script and list into FOLDER
  image show                    what the website shows
  image back COMPUTER           take the newest off, so that the one before is it again. COMPUTER: mac or pc

  The copy of Arch that computers get their system from (docs/arch-copy.md); WORK is a folder on a disk:
  arch fetch ARCH WORK [MINUTES]
                                bring what is new in Arch into the copy, where no list names it yet, and leave Arch's
                                list in WORK. Ends with 75 if the time was up before all was there: start it again
  arch base ARCH WORK LIST      leave Arch's list in WORK as the list LIST has it: tested, or a candidate's time
  arch candidate ARCH WORK [FOLDER]
                                make a list to be tried of what is in WORK and of skyarch's packages: those that
                                computers have, or those just built, in FOLDER/ARCH
  arch promote ARCH TIME        make that candidate the tested list
  arch lists ARCH               the tested lists that there were, by their times
  arch back ARCH TIME           make the one of that time the present one again, and hold it
  arch hold ARCH WHY            take no new day's list
  arch go-on ARCH               take them again
  arch tidy ARCH [COUNT]        what no list needs any more; with the number of those files, delete them

Environment:
  R2_ACCOUNT_ID, R2_BUCKET      where to upload
  R2_ACCESS_KEY_ID, R2_SECRET_ACCESS_KEY
                                may write there (secret)
  R2_BUCKET_URL                 the public address of the same place
  SKYARCH_SIGNING_KEY           the signing key, as dev/release/make-key.sh exports it (secret)
  SKYARCH_KEYRING               the folder with skyarch.gpg and skyarch-trusted
                                (default: packaging/arch/skyarch-keyring)
  SKYARCH_NEVER                 words that must not be in any package, with spaces between them, such as a home folder
  SKYARCH_UPSTREAM_KEYS         pacman's folder of the keys that Arch's packages are signed with
                                (dev/release/upstream-keys.sh)
  SKYARCH_WORK                  a folder on a disk, for what is large (default: that of temporary files)
  R2_ENDPOINT                   another S3 server, for trying this
  SKYARCH_UPSTREAM, SKYARCH_PATIENCE
                                another Arch and how many seconds to wait for it, for trying this";

/// What `arch fetch` ends with if there is more to do.
const TIME_IS_UP: u8 = 75;

type Result<T = ()> = std::result::Result<T, String>;

/// The kinds of computer, as pacman names them.
const ARCHES: [&str; 2] = ["x86_64", "aarch64"];

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["publish", folder] => publish::publish(Path::new(folder), false),
        ["publish", folder, "--new-list"] => publish::publish(Path::new(folder), true),
        ["lists", arch] => publish::lists(arch),
        ["back", arch, time] => publish::back(arch, time),
        ["wait", "show", packages, arch, days, why] => {
            wait::file(packages, arch, days, why).map(|file| print!("{file}"))
        }
        ["wait", "put", packages, arch, days, why] => {
            wait::file(packages, arch, days, why).and_then(|file| wait::put(&file))
        }
        ["wait", "end"] => wait::put(wait::NONE),
        ["image", "publish", file, changes] => image::publish(Path::new(file), changes),
        ["image", "try", file, folder] => image::try_out(Path::new(file), Path::new(folder)),
        ["image", "show"] => image::show(),
        ["image", "back", computer] => image::back(computer),
        ["arch", "fetch", arch, work, minutes @ ..] if minutes.len() < 2 => {
            match arch::fetch(arch, Path::new(work), minutes.first().copied()) {
                Ok(false) => return ExitCode::from(TIME_IS_UP),
                done => done.map(|_| ()),
            }
        }
        ["arch", "base", arch, work, list] => arch::base(arch, Path::new(work), list),
        ["arch", "candidate", arch, work, packages @ ..] if packages.len() < 2 => {
            arch::candidate(arch, Path::new(work), packages.first().map(Path::new))
        }
        ["arch", "promote", arch, time] => arch::promote(arch, time),
        ["arch", "lists", arch] => arch::lists(arch),
        ["arch", "back", arch, time] => arch::back(arch, time),
        ["arch", "hold", arch, why] => arch::hold(arch, why),
        ["arch", "go-on", arch] => arch::go_on(arch),
        ["arch", "tidy", arch, count @ ..] if count.len() < 2 => {
            arch::tidy(arch, count.first().copied())
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("skyarch-release: {message}");
            ExitCode::FAILURE
        }
    }
}

fn known_arch(arch: &str) -> Result {
    if ARCHES.contains(&arch) {
        Ok(())
    } else {
        Err(format!("{arch:?} is neither of {ARCHES:?}"))
    }
}

/// What the environment says; an empty value is none, as GitHub gives for one that isn't set.
fn setting(name: &str) -> Result<String> {
    match env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(value.trim().to_owned()),
        _ => Err(format!("{name} isn't set (docs/release.md)")),
    }
}

/// A program to ask, which doesn't inherit the secrets.
fn tool(name: &str) -> Command {
    let mut command = Command::new(name);
    command
        .env("LC_ALL", "C")
        .env_remove("SKYARCH_SIGNING_KEY")
        .env_remove("R2_SECRET_ACCESS_KEY")
        .env_remove("R2_ACCESS_KEY_ID");
    command
}

/// Runs it with `input` as its stdin.
fn output_with(command: &mut Command, input: &[u8]) -> Result<Output> {
    let name = command.get_program().to_string_lossy().into_owned();
    let failed = |e: std::io::Error| format!("{name}: {e}");
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    // What is asked here reads all of its input before it says much. One that ends early says why itself.
    let _ = child.stdin.take().map(|mut stdin| stdin.write_all(input));
    child.wait_with_output().map_err(failed)
}

/// What it prints, if it succeeds.
fn printed(command: &mut Command) -> Result<Vec<u8>> {
    let output = output_with(command, b"")?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let name = command.get_program().to_string_lossy();
    let why = String::from_utf8_lossy(&output.stderr);
    Err(format!("{name}: {}: {}", output.status, why.trim()))
}

fn said(command: &mut Command) -> Result<String> {
    Ok(String::from_utf8_lossy(&printed(command)?)
        .trim()
        .to_owned())
}

/// The time now, or `ago` such as "28 days ago", in this format of date's.
fn time(ago: &str, format: &str) -> Result<String> {
    said(tool("date").args(["--utc", "--date", ago, &format!("+{format}")]))
}

fn sha256(file: &Path) -> Result<String> {
    // From its stdin: a name with a backslash would be marked in what it says.
    let opened = fs::File::open(file).map_err(|e| at(file, e))?;
    let output = tool("sha256sum")
        .stdin(opened)
        .output()
        .map_err(|e| format!("sha256sum: {e}"))?;
    let sum = String::from_utf8_lossy(&output.stdout);
    match sum.split_whitespace().next() {
        Some(sum) if output.status.success() && sum.len() == 64 => Ok(sum.to_owned()),
        _ => Err(format!("{}: no sum of it", file.display())),
    }
}

fn read(file: &Path) -> Result<Vec<u8>> {
    fs::read(file).map_err(|e| at(file, e))
}

fn write(file: &Path, content: &[u8]) -> Result {
    fs::write(file, content).map_err(|e| at(file, e))
}

fn make_folder(folder: &Path) -> Result {
    fs::create_dir_all(folder).map_err(|e| at(folder, e))
}

fn at(path: &Path, e: std::io::Error) -> String {
    format!("{}: {e}", path.display())
}

/// A folder that only this user can read, and that is gone afterwards.
#[derive(Debug)]
struct Temporary(PathBuf);

impl Temporary {
    fn new() -> Result<Self> {
        // gpg's agent has its socket in it, whose path may be 107 characters long.
        said(tool("mktemp").args(["--directory", "--tmpdir", "skyarch.XXXXXX"]))
            .map(|path| Self(path.into()))
    }

    /// One for what is large: the usual ones may be in memory.
    fn large() -> Result<Self> {
        let Ok(work) = setting("SKYARCH_WORK") else {
            return Self::new();
        };
        said(
            tool("mktemp")
                .arg("--directory")
                .arg(format!("--tmpdir={work}"))
                .arg("copy.XXXXXX"),
        )
        .map(|path| Self(path.into()))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub's own shell takes a line for good if its last program is, such as `skyarch-release … | tee`. With a shell that
    /// is named, `pipefail` is on.
    #[test]
    fn workflows_see_a_failure_before_a_pipe() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.github/workflows");
        let mut piped = 0;
        for file in fs::read_dir(folder).unwrap() {
            let file = file.unwrap().path();
            let workflow = fs::read_to_string(&file).unwrap();
            let is_piped = |line: &str| line.contains("in-arch.sh") && line.contains(" | ");
            if workflow.lines().any(is_piped) {
                piped += 1;
                let named = "\ndefaults:\n  run:\n    shell: bash\n";
                assert!(workflow.contains(named), "{}", file.display());
            }
        }
        assert!(piped > 0);
    }
}
