//! Installing a harness agent for the user, without root: the vendor's own release, checked
//! against the checksum the vendor publishes, in skyarch's own folder. In the user's `PATH` are only
//! names for them, behind everything else ([`crate::terminal`]), and one that they install themselves isn't touched.
//! Signing in stays the user's.
//!
//! - Claude Code, Codex, Pi and OpenCode: the one version skyarch was tried with ([`crate::own`]),
//!   which doesn't update itself. Its SHA-256 is known here, and the checksums in the maker's release
//!   must say the same.
//! - Antigravity: the one version skyarch was tried with ([`antigravity::VERSION`]), in skyarch's
//!   own folder, and it doesn't update itself: how it is confined rests on how it behaves. Its
//!   SHA-512 is known here, and Google's manifest must not give another for that version.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};

use crate::agents::Agent;
use crate::antigravity::{self, Places};
use crate::hf::{CONNECT_TIMEOUT, STALL_TIMEOUT};
use crate::own::{self, Program, Sums};
use crate::{Error, Result, claude_code, codex, opencode, pi};

/// A release known beforehand, and where its maker publishes what it should be.
struct Release<'a> {
    version: &'a str,
    url: &'a str,
    sha512: &'a str,
    /// JSON with the newest release's `version`, `url` and `sha512`.
    manifest: &'a str,
}

/// Antigravity for x86-64, as Google's manifest gave it on 2026-12-21.
const ANTIGRAVITY: Release<'_> = Release {
    version: antigravity::VERSION,
    url: "https://storage.googleapis.com/antigravity-public/antigravity-cli/\
          1.6.1-5833254750781440/linux-x64/cli_linux_x64.tar.gz",
    sha512: "30b9f46b8d3574f6b264ea4599d98ef026e32b46e0bcb1605221d8e2796968ad\
             f7ab5e5fafefde73719bca5fc3cc481fdc2716061d0463c76961533e3ebcf2c0",
    manifest: "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/\
               manifests/linux_amd64.json",
};
/// The same for ARM, as Google's manifest gave it on 2026-12-25.
const ANTIGRAVITY_ARM: Release<'_> = Release {
    version: antigravity::VERSION,
    url: "https://storage.googleapis.com/antigravity-public/antigravity-cli/\
          1.6.4-4620199824064512/linux-arm/cli_linux_arm64.tar.gz",
    sha512: "4ccca64dd7eb8aafcc0513350f4d7f3b46c71c2a71751eca329a0c492b4c59fe\
             627d9e741786dcba0fb02c70143747392eb1380573ce0629690868afee409265",
    manifest: "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/\
               manifests/linux_arm64.json",
};
/// The name of the one file in its archive.
const ANTIGRAVITY_FILE: &str = "antigravity";

/// How a download goes: bytes so far and in all (0 when not known). Returning false stops it.
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

/// Installs `agent`; returns where its program is. None of it is started.
pub fn install(agent: &Agent, progress: Progress<'_>) -> Result<PathBuf> {
    match agent.id {
        claude_code::ID => {
            let programs = claude_code::Places::user()?.programs();
            own_copy(&claude_code::PROGRAM, &programs, progress)
        }
        codex::ID => {
            let programs = codex::Places::user()?.programs();
            own_copy(&codex::PROGRAM, &programs, progress)
        }
        pi::ID => own_copy(&pi::PROGRAM, &pi::Places::user()?.programs(), progress),
        opencode::ID => {
            let programs = opencode::Places::user()?.programs();
            own_copy(&opencode::PROGRAM, &programs, progress)
        }
        antigravity::ID => {
            let release = match arch()? {
                "x64" => &ANTIGRAVITY,
                _ => &ANTIGRAVITY_ARM,
            };
            // Before 131 MB are fetched for a kernel that can't run it.
            crate::antigravity::can_be_confined()?;
            antigravity(&Places::user()?, release, progress)
        }
        other => Err(Error::Invalid(format!("skyarch can't install {other}"))),
    }
}

/// Deletes skyarch's copy of `agent`: its program, and with `everything` also its sign-in and settings. None of it
/// may run. One the user installed is another, and stays.
pub fn remove(agent: &Agent, everything: bool) -> Result<()> {
    if !agent.is_harness() {
        return Err(Error::Invalid(format!("{} is part of skyarch", agent.name)));
    }
    remove_from(&own::data(agent.id)?, everything)
}

fn remove_from(folder: &Path, everything: bool) -> Result<()> {
    let gone = match everything {
        true => folder.to_owned(),
        // Where each has its versions.
        false => folder.join("program"),
    };
    match fs::remove_dir_all(gone) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Where the versions of skyarch's copy of `agent` are.
pub fn programs(agent: &Agent) -> Result<PathBuf> {
    Ok(own::data(agent.id)?.join("program"))
}

/// Deletes the versions of skyarch's copy of `agent` that are over, once the one of this skyarch is there. The
/// person may work in one in a terminal, so what still runs stays, with the files beside it.
pub fn tidy(agent: &Agent) -> Result<()> {
    match (agent.own_copy(), agent.installed()) {
        (Some((version, _)), Some(_)) => leave(&programs(agent)?, version),
        _ => Ok(()),
    }
}

fn leave(programs: &Path, version: &str) -> Result<()> {
    Ok(own::sweep(programs, |name| {
        name == version || runs_from(&programs.join(name))
    })?)
}

/// Whether a program in `folder` runs.
fn runs_from(folder: &Path) -> bool {
    let folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned());
    let processes = fs::read_dir("/proc").into_iter().flatten().flatten();
    processes
        .filter_map(|process| fs::read_link(process.path().join("exe")).ok())
        .any(|exe| exe.starts_with(&folder))
}

/// An HTTP client that gives up on a connection over which nothing has come for `stall`.
fn agent(stall: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_per_read(Some(stall))
        .user_agent(concat!("skyarch/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn text(http: &ureq::Agent, url: &str) -> Result<String> {
    Ok(http.get(url).call()?.body_mut().read_to_string()?)
}

fn json(http: &ureq::Agent, url: &str) -> Result<Value> {
    Ok(serde_json::from_str(&text(http, url)?)?)
}

/// Fetches `url` into `to`, checking it against its hash `expected` (hex).
fn fetch<Hash: Digest>(
    http: &ureq::Agent,
    url: &str,
    to: &Path,
    expected: &str,
    size: u64,
    progress: Progress<'_>,
) -> Result<()> {
    let mut response = http.get(url).call()?;
    let total = response
        .body()
        .content_length()
        .filter(|&n| n > 0)
        .unwrap_or(size);
    let mut body = response.body_mut().with_config().limit(u64::MAX).reader();
    let mut out = File::create(to)?;
    let mut hash = Hash::new();
    let mut buffer = vec![0; 1 << 20];
    let (mut done, mut told) = (0u64, 0u64);
    loop {
        let n = body.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
        done += n as u64;
        if done - told >= 1 << 21 {
            told = done;
            if !progress(done, total) {
                drop(out);
                let _ = fs::remove_file(to);
                return Err(Error::Cancelled);
            }
        }
    }
    out.sync_all()?;
    progress(done, total);
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !got.eq_ignore_ascii_case(expected) {
        let _ = fs::remove_file(to);
        return Err(Error::Invalid(format!(
            "{url} doesn't match its published checksum: not installed"
        )));
    }
    Ok(())
}

/// Whether this system's C library is musl.
fn musl() -> bool {
    fs::read_dir("/lib").is_ok_and(|dir| {
        dir.flatten().any(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("libc.musl-") || name.starts_with("ld-musl-")
        })
    })
}

fn arch() -> Result<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x64"),
        "aarch64" => Ok("arm64"),
        other => Err(Error::Invalid(format!("no release for {other}"))),
    }
}

/// Whether the checksums `sums`, as `sha256sum` writes them, give `file` the one `known`.
fn check_sums(sums: &str, file: &str, known: &str) -> bool {
    let mut lines = sums.lines().filter_map(|line| line.split_once("  "));
    lines.any(|(sum, name)| name.trim() == file && sum.eq_ignore_ascii_case(known))
}

/// The same for a manifest ([`Sums::Manifest`]).
fn check_platforms(manifest: &str, file: &str, known: &str) -> bool {
    let manifest: Value = serde_json::from_str(manifest).unwrap_or_default();
    let platform = file.split('/').next().unwrap_or_default();
    let said = manifest["platforms"][platform]["checksum"].as_str();
    said.is_some_and(|sum| sum.eq_ignore_ascii_case(known))
}

/// Installs `program` under `programs`, in place of the version before it.
fn own_copy(program: &Program, programs: &Path, progress: Progress<'_>) -> Result<PathBuf> {
    let (name, version) = (program.name, program.version);
    let archive = program
        .archives
        .iter()
        .find(|archive| archive.arch == std::env::consts::ARCH)
        .filter(|_| !musl())
        .ok_or_else(|| Error::Invalid(format!("{name} {version} has no build for this system")))?;
    let http = agent(STALL_TIMEOUT);
    let (sums, check): (_, fn(&str, &str, &str) -> bool) = match program.sums {
        Sums::List(sums) => (sums, check_sums),
        Sums::Manifest(sums) => (sums, check_platforms),
    };
    let said = text(&http, &format!("{}/{sums}", program.release))?;
    if !check(&said, archive.file, archive.sha256) {
        return Err(Error::Invalid(format!(
            "the checksums published with {name} {version} aren't those skyarch knows: not \
             installed"
        )));
    }
    // The agent's own folder too, which may be there from before, open to others.
    if let Some(agents) = programs.parent() {
        own::folder(agents)?;
    }
    own::folder(programs)?;
    let packed = programs.join(".download");
    let url = format!("{}/{}", program.release, archive.file);
    fetch::<Sha256>(&http, &url, &packed, archive.sha256, 0, progress)?;
    // Half a program is never at its place.
    let unpacking = programs.join(".unpacking");
    let _ = fs::remove_dir_all(&unpacking);
    own::folder(&unpacking)?;
    let there = unpacking.join(program.path);
    let unpacked = if archive.file.ends_with(".tar.gz") {
        File::open(&packed).and_then(|file| {
            // unpack keeps every entry inside the folder.
            tar::Archive::new(flate2::read::GzDecoder::new(file)).unpack(&unpacking)
        })
    } else {
        fs::rename(&packed, &there)
    };
    let _ = fs::remove_file(&packed);
    let done = unpacked.map_err(Error::from).and_then(|()| {
        if !there.is_file() {
            return Err(Error::Invalid(format!(
                "{} holds no {}",
                archive.file, program.path
            )));
        }
        fs::set_permissions(&there, fs::Permissions::from_mode(0o755))?;
        let _ = fs::remove_dir_all(programs.join(version));
        Ok(fs::rename(&unpacking, programs.join(version))?)
    });
    if done.is_err() {
        let _ = fs::remove_dir_all(&unpacking);
    }
    done?;
    leave(programs, version)?;
    Ok(program.at(programs))
}

/// Whether the maker's word on `release` is what is known of it. A newer one says nothing of it.
fn check_manifest(manifest: &Value, release: &Release<'_>) -> Result<()> {
    let said = |field: &str| manifest[field].as_str().unwrap_or_default();
    if said("version").is_empty() {
        return Err(Error::Invalid(
            "Google's manifest for Antigravity can't be read: not installed".into(),
        ));
    }
    if said("version") == release.version
        && (said("url") != release.url || !said("sha512").eq_ignore_ascii_case(release.sha512))
    {
        return Err(Error::Invalid(format!(
            "Google's manifest gives another file for Antigravity {} than the one skyarch knows: \
             not installed",
            release.version
        )));
    }
    Ok(())
}

fn antigravity(places: &Places, release: &Release<'_>, progress: Progress<'_>) -> Result<PathBuf> {
    let http = agent(STALL_TIMEOUT);
    check_manifest(&json(&http, release.manifest)?, release)?;
    let program = places.program();
    let folder = program
        .parent()
        .ok_or_else(|| Error::Invalid("no folder for Antigravity".into()))?;
    fs::create_dir_all(folder)?;
    let archive = folder.join(".download");
    fetch::<Sha512>(&http, release.url, &archive, release.sha512, 0, progress)?;
    // Half a program is never at its place.
    let unpacked = folder.join(".unpacking");
    let done = unpack_one(&archive, ANTIGRAVITY_FILE, &unpacked)
        .and_then(|()| Ok(fs::rename(&unpacked, &program)?));
    let _ = fs::remove_file(&archive);
    if done.is_err() {
        let _ = fs::remove_file(&unpacked);
    }
    done?;
    // The versions before it, each some 370 MB.
    if let (Some(versions), Some(version)) = (folder.parent(), folder.file_name()) {
        leave(versions, &version.to_string_lossy())?;
    }
    Ok(program)
}

/// Unpacks the file `name` of the archive to `to`, as a program. Nothing else in it is written.
fn unpack_one(archive: &Path, name: &str, to: &Path) -> Result<()> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let is_it = entry
            .path()
            .is_ok_and(|path| path.strip_prefix("./").unwrap_or(&path) == Path::new(name));
        if !is_it || !entry.header().entry_type().is_file() {
            continue;
        }
        let mut out = File::create(to)?;
        io::copy(&mut entry, &mut out)?;
        out.set_permissions(fs::Permissions::from_mode(0o755))?;
        out.sync_all()?;
        return Ok(());
    }
    Err(Error::Invalid(format!("the archive holds no {name}")))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_dead_connection_is_given_up() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let (over, waits) = mpsc::channel::<()>();
        let serving = thread::spawn(move || {
            let (_silent, _) = listener.accept().unwrap();
            let (mut stops, _) = listener.accept().unwrap();
            let head = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nsome of it";
            stops.write_all(head).unwrap();
            let _ = waits.recv();
        });
        let dir = tempfile::tempdir().unwrap();
        let http = agent(Duration::from_millis(200));
        let begun = Instant::now();
        assert!(text(&http, &url).is_err());
        let to = dir.path().join("file");
        assert!(fetch::<Sha256>(&http, &url, &to, "", 0, &mut |_, _| true).is_err());
        assert!(begun.elapsed() < Duration::from_secs(10));
        drop(over);
        serving.join().unwrap();
    }

    /// Serves `files` by path to `requests` requests; the address.
    fn serve(files: Vec<(&'static str, Vec<u8>)>, requests: usize) -> String {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let path = first.split(' ').nth(1).unwrap();
                let body = &files.iter().find(|(p, _)| *p == path).unwrap().1;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
            }
        });
        address
    }

    fn archive(name: &str, content: &[u8]) -> Vec<u8> {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (name, content) in [("./README", &b"no"[..]), (name, content)] {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, content).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn an_own_copy_is_installed_only_as_known() {
        let dir = tempfile::tempdir().unwrap();
        let programs = dir.path().join("program");
        fs::create_dir_all(programs.join("0.9")).unwrap();
        let sum = |packed: &[u8]| -> String {
            let digest = Sha256::digest(packed);
            digest.iter().map(|b| format!("{b:02x}")).collect()
        };
        // `known` and `said`: the checksum here and in the maker's list.
        let install = |packed: &[u8], known: &str, said: &str| {
            let sums = format!("{}  other.tar.gz\n{said}  pi.tar.gz\n", "0".repeat(64));
            let files = vec![
                ("/SHA256SUMS", sums.into_bytes()),
                ("/pi.tar.gz", packed.to_vec()),
            ];
            let program = Program {
                name: "Pi",
                version: "1.0",
                release: Box::leak(serve(files, 2).into_boxed_str()),
                sums: Sums::List("SHA256SUMS"),
                archives: Box::leak(Box::new([own::Archive {
                    arch: std::env::consts::ARCH,
                    file: "pi.tar.gz",
                    sha256: Box::leak(known.to_owned().into_boxed_str()),
                }])),
                path: "pi/pi",
            };
            own_copy(&program, &programs, &mut |_, _| true)
        };
        let packed = archive("pi/pi", b"the program");
        let (right, wrong) = (sum(&packed), "1".repeat(64));
        let e = install(&packed, &right, &wrong).unwrap_err().to_string();
        assert!(e.contains("aren't those skyarch knows"), "{e}");
        let e = install(&packed, &wrong, &wrong).unwrap_err().to_string();
        assert!(e.contains("checksum"), "{e}");
        let empty = archive("pi/other", b"x");
        let e = install(&empty, &sum(&empty), &sum(&empty)).unwrap_err();
        assert!(e.to_string().contains("holds no pi/pi"), "{e}");
        assert!(!programs.join("1.0").exists() && programs.join("0.9").exists());
        let program = install(&packed, &right, &right).unwrap();
        assert_eq!(program, programs.join("1.0/pi/pi"));
        assert_eq!(fs::read(&program).unwrap(), b"the program");
        let mode = program.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        // Neither the version before nor anything half done stays.
        assert_eq!(fs::read_dir(&programs).unwrap().count(), 1);
    }

    /// As Claude Code comes.
    #[test]
    fn a_program_that_isnt_packed_is_installed_only_as_known() {
        let dir = tempfile::tempdir().unwrap();
        let programs = dir.path().join("program");
        let binary = b"the program";
        let sum: String = Sha256::digest(binary)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let install = |platform: &str, said: &str, requests: usize| {
            let manifest = serde_json::json!({ "platforms": { platform: { "checksum": said } } });
            let files = vec![
                ("/manifest.json", manifest.to_string().into_bytes()),
                ("/linux-x64/claude", binary.to_vec()),
            ];
            let program = Program {
                name: "Claude Code",
                version: "2.0",
                release: Box::leak(serve(files, requests).into_boxed_str()),
                sums: Sums::Manifest("manifest.json"),
                archives: Box::leak(Box::new([own::Archive {
                    arch: std::env::consts::ARCH,
                    file: "linux-x64/claude",
                    sha256: Box::leak(sum.clone().into_boxed_str()),
                }])),
                path: "claude",
            };
            own_copy(&program, &programs, &mut |_, _| true)
        };
        for (platform, said) in [("linux-x64", "0"), ("linux-arm64", &sum)] {
            let e = install(platform, said, 1).unwrap_err().to_string();
            assert!(e.contains("aren't those skyarch knows"), "{e}");
        }
        let program = install("linux-x64", &sum, 2).unwrap();
        assert_eq!(program, programs.join("2.0/claude"));
        assert_eq!(fs::read(&program).unwrap(), binary);
        let mode = program.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert_eq!(fs::read_dir(&programs).unwrap().count(), 1);
    }

    /// The user's own are where their makers' installers put them, and first on `PATH`.
    #[test]
    fn installing_updating_and_removing_an_own_copy_touches_nothing_else() {
        const HOME: &str = "SKYARCH_TEST_HOME";
        let Some(home) = std::env::var_os(HOME).map(PathBuf::from) else {
            // Again by itself, with a home of its own.
            let home = tempfile::tempdir().unwrap();
            let name = "installing_updating_and_removing_an_own_copy_touches_nothing_else";
            let ran = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &format!("install::tests::{name}")])
                .env_clear()
                .env(HOME, home.path())
                .env("HOME", home.path())
                .env("CLAUDE_CONFIG_DIR", home.path().join(".claude"))
                .env("CODEX_HOME", home.path().join(".codex"))
                .env("PATH", home.path().join(".local/bin"))
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&ran.stdout).into_owned();
            assert!(ran.status.success() && said.contains("1 passed"), "{said}");
            return;
        };
        let theirs = [
            ".claude.json",
            ".claude/.credentials.json",
            ".codex/auth.json",
            ".codex/packages/standalone/current/bin/codex",
            ".local/bin/claude",
            ".local/bin/codex",
            ".local/share/claude/versions/1.0/claude",
        ];
        for path in theirs {
            // One that is started says so.
            let script = format!("#!/bin/sh\necho started > {}/started\n", home.display());
            fs::create_dir_all(home.join(path).parent().unwrap()).unwrap();
            fs::write(home.join(path), script).unwrap();
            fs::set_permissions(home.join(path), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let skyarchs = home.join(".local/share/skyarch");
        // Every file with its inode and time, but skyarch's.
        fn files(dir: &Path, but: &Path, found: &mut Vec<(PathBuf, u64, i64)>) {
            use std::os::unix::fs::MetadataExt;
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let (path, is) = (entry.path(), entry.metadata().unwrap());
                if is.is_dir() && path != but {
                    files(&path, but, found);
                } else if path != but {
                    found.push((path, is.ino(), is.mtime_nsec()));
                }
            }
            found.sort();
        }
        let now = || {
            let mut found = Vec::new();
            files(&home, &skyarchs, &mut found);
            found
        };
        let before = now();
        assert_eq!(before.len(), theirs.len());
        let sum = |packed: &[u8]| -> &'static str {
            let digest = Sha256::digest(packed);
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            Box::leak(hex.into_boxed_str())
        };
        let agents = [
            (claude_code::ID, "linux-x64/claude", "claude"),
            (codex::ID, "codex.tar.gz", "bin/codex"),
        ];
        for (id, file, path) in agents {
            let programs = own::data(id).unwrap().join("program");
            assert!(programs.starts_with(&skyarchs));
            let outer = own::data(id).unwrap();
            fs::create_dir_all(&outer).unwrap();
            fs::set_permissions(&outer, fs::Permissions::from_mode(0o755)).unwrap();
            for version in ["1.0", "2.0"] {
                let (packed, sums, name) = if id == codex::ID {
                    let packed = archive(path, version.as_bytes());
                    let sums = format!("{}  {file}\n", sum(&packed));
                    (packed, sums, Sums::List("sums"))
                } else {
                    let packed = version.as_bytes().to_vec();
                    let platforms =
                        serde_json::json!({ "linux-x64": { "checksum": sum(&packed) } });
                    let sums = serde_json::json!({ "platforms": platforms }).to_string();
                    (packed, sums, Sums::Manifest("sums"))
                };
                let sha256 = sum(&packed);
                let at = if id == codex::ID {
                    "/codex.tar.gz"
                } else {
                    "/linux-x64/claude"
                };
                let program = Program {
                    name: id,
                    version,
                    release: Box::leak(
                        serve(vec![("/sums", sums.into_bytes()), (at, packed)], 2).into_boxed_str(),
                    ),
                    sums: name,
                    archives: Box::leak(Box::new([own::Archive {
                        arch: std::env::consts::ARCH,
                        file,
                        sha256,
                    }])),
                    path,
                };
                let installed = own_copy(&program, &programs, &mut |_, _| true).unwrap();
                assert_eq!(fs::read_to_string(&installed).unwrap(), version);
                assert_eq!(fs::read_dir(&programs).unwrap().count(), 1);
                assert_eq!(now(), before);
                for folder in [&outer, &programs] {
                    let mode = fs::metadata(folder).unwrap().permissions().mode();
                    assert_eq!(mode & 0o777, 0o700);
                }
            }
            fs::remove_dir_all(own::data(id).unwrap()).unwrap();
            assert_eq!(now(), before);
        }
    }

    #[test]
    #[ignore = "downloads the programs from their makers' releases and starts them"]
    fn the_real_releases_are_as_known() {
        let check = |program: &Program| {
            let dir = tempfile::tempdir().unwrap();
            let programs = dir.path().join("program");
            let installed = own_copy(program, &programs, &mut |_, _| true).unwrap();
            let mut command = own::command(&installed, dir.path(), dir.path());
            command.arg("--version").current_dir(dir.path());
            let said = command.output().unwrap();
            let said = program.said_version(&String::from_utf8_lossy(&said.stdout));
            assert_eq!(said.as_deref(), Some(program.version));
        };
        check(&pi::PROGRAM);
        check(&opencode::PROGRAM);
        check(&claude_code::PROGRAM);
        check(&codex::PROGRAM);
    }

    #[test]
    fn a_removed_agent_leaves_its_sign_in_unless_asked() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("codex");
        fs::create_dir_all(folder.join("program/1.0")).unwrap();
        fs::write(folder.join("auth.json"), "its").unwrap();
        super::remove_from(&folder, false).unwrap();
        assert!(!folder.join("program").exists() && folder.join("auth.json").exists());
        super::remove_from(&folder, true).unwrap();
        assert!(!folder.exists());
        super::remove_from(&folder, true).unwrap();
        assert!(super::remove(&crate::agents::AGENTS[0], true).is_err());
    }

    /// For the test of skyarchd's that starts them (`harness::shared_run`): into the home it is run with.
    #[test]
    #[ignore = "downloads every agent from its maker, some 500 MB, into $HOME"]
    fn every_agent_is_installed_from_its_maker() {
        for agent in crate::agents::AGENTS.iter().filter(|a| a.is_harness()) {
            let program = super::install(agent, &mut |_, _| true).unwrap();
            println!("{}", program.display());
        }
    }

    #[test]
    fn antigravity_is_installed_only_as_known() {
        let dir = tempfile::tempdir().unwrap();
        let places = Places::under(dir.path().join("antigravity"));
        let packed = archive("./antigravity", b"the program");
        let sha512: String = Sha512::digest(&packed)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let old = dir.path().join("antigravity/program/0.9");
        fs::create_dir_all(&old).unwrap();
        let install = |known: &str, said: &str, version: &str| {
            // The manifest names the archive's address, so that is served on its own.
            let files = serve(vec![("/agy.tar.gz", packed.clone())], 1);
            let url = format!("{files}/agy.tar.gz");
            let manifest = serde_json::json!({ "version": version, "url": url, "sha512": said });
            let manifest = serve(vec![("/m.json", manifest.to_string().into_bytes())], 1);
            let release = Release {
                version: "1.0",
                url: &url,
                sha512: known,
                manifest: &format!("{manifest}/m.json"),
            };
            super::antigravity(&places, &release, &mut |_, _| true)
        };
        let wrong = "0".repeat(128);
        let e = install(&sha512, &wrong, "1.0").unwrap_err().to_string();
        assert!(e.contains("another file"), "{e}");
        let e = install(&wrong, "", "").unwrap_err().to_string();
        assert!(e.contains("can't be read"), "{e}");
        // A newer one is out: the known one is installed, if it is what it should be.
        let e = install(&wrong, "x", "1.1").unwrap_err().to_string();
        assert!(e.contains("checksum"), "{e}");
        assert!(!places.program().exists() && old.exists());
        let program = install(&sha512, "x", "1.1").unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"the program");
        assert_eq!(
            program.metadata().unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(fs::read_dir(program.parent().unwrap()).unwrap().count(), 1);
        assert!(!old.exists());
        install(&sha512, &sha512, "1.0").unwrap();
    }

    #[test]
    fn an_archive_without_the_program_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let packed = dir.path().join("a.tar.gz");
        fs::write(&packed, archive("bin/antigravity", b"x")).unwrap();
        assert!(unpack_one(&packed, "antigravity", &dir.path().join("out")).is_err());
        assert!(!dir.path().join("out").exists());
    }
}
