//! A picture of an SVG, drawn by `rsvg-convert` of librsvg, which GTK draws icons with on this system and brings along.
//!
//! The SVG may be anybody's (an app's own icon), so the program is confined: it gets it on its standard input and gives
//! a PNG on its standard output, reads the system's libraries and fonts, writes nowhere, reaches no network and no
//! other program, and is ended at its limits of time and memory. GTK itself can't do it there: it needs a display.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_confine::Confinement;

const PROGRAM: &str = "/usr/bin/rsvg-convert";
const WITHIN: Duration = Duration::from_secs(10);
const MOST_MEMORY: u64 = 1 << 30;
/// Of a picture, in bytes.
const LARGEST: u64 = 16 << 20;
/// How often it is looked at.
const LOOK: Duration = Duration::from_millis(5);

/// `svg` as a PNG that is `width` wide, or as large as it says itself.
pub fn png(svg: &str, width: Option<u32>) -> Result<Vec<u8>, String> {
    let confined = |e: skyarch_confine::Error| format!("no picture could be drawn: {e}");
    let confinement = Confinement::new()
        .and_then(|c| c.run_program(PROGRAM))
        .and_then(|c| c.read_if_there("/etc/fonts"))
        .and_then(|c| c.read_if_there("/var/cache/fontconfig"))
        .map_err(confined)?;
    let mut command = Command::new(PROGRAM);
    // Without it a picture inside the SVG can't be larger than 10 MB.
    command.arg("--unlimited").args(["--format", "png"]);
    if let Some(width) = width {
        let side = width.to_string();
        command.args(["--width", &side, "--height", &side, "--keep-aspect-ratio"]);
    }
    command
        .env_clear()
        .env("LANG", "C.UTF-8")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: between fork and exec only system calls, which are safe there, and errors that don't allocate.
    unsafe {
        command.pre_exec(|| {
            for (resource, most) in [
                (libc::RLIMIT_CPU, WITHIN.as_secs()),
                (libc::RLIMIT_AS, MOST_MEMORY),
                (libc::RLIMIT_CORE, 0),
            ] {
                let limit = libc::rlimit {
                    rlim_cur: most,
                    rlim_max: most,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            let flags = libc::CLOSE_RANGE_CLOEXEC as libc::c_int;
            match libc::close_range(3, libc::c_uint::MAX, flags) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    confinement.on(&mut command).map_err(confined)?;
    let started = Instant::now();
    let failed = |e| format!("no picture could be drawn: {PROGRAM}: {e}");
    let mut child = command.spawn().map_err(failed)?;
    let mut to = child.stdin.take().expect("piped");
    let from = child.stdout.take().expect("piped");
    let ended = thread::scope(|scope| {
        // One that doesn't read all of it has its reasons.
        scope.spawn(move || to.write_all(svg.as_bytes()));
        let read = scope.spawn(move || {
            let mut bytes = Vec::new();
            from.take(LARGEST + 1)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
        });
        // Every way out ends it, so that neither thread waits for it.
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if started.elapsed() < WITHIN => thread::sleep(LOOK),
                other => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(other.err().map_or_else(
                        || "no picture could be drawn: it took too long".to_owned(),
                        failed,
                    ));
                }
            }
        };
        let bytes = read.join().unwrap_or_else(|_| Ok(Vec::new()));
        status.and_then(|status| Ok((status, bytes.map_err(failed)?)))
    });
    let (status, bytes) = ended?;
    let whole = status.success() && bytes.starts_with(b"\x89PNG") && bytes.len() as u64 <= LARGEST;
    whole
        .then_some(bytes)
        .ok_or_else(|| "it can't be drawn".to_owned())
}

/// Whether this kernel can confine the program, as tests that draw ask.
#[cfg(test)]
pub(crate) fn can() -> bool {
    let can = Confinement::new().is_ok() && std::path::Path::new(PROGRAM).exists();
    if !can {
        eprintln!("skipped: nothing can be drawn here");
    }
    can
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str =
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8" viewBox="0 0 8 8""#;

    fn first_pixel(png: &[u8]) -> [u8; 4] {
        image::load_from_memory(png)
            .unwrap()
            .into_rgba8()
            .get_pixel(0, 0)
            .0
    }

    #[test]
    fn an_svg_is_drawn_and_nothing_else_is_read() {
        if !can() {
            return;
        }
        let red = png(
            &format!("{HEAD}><rect width='8' height='8' fill='red'/></svg>"),
            Some(32),
        )
        .unwrap();
        assert_eq!(first_pixel(&red), [255, 0, 0, 255]);
        assert_eq!(image::load_from_memory(&red).unwrap().width(), 32);
        assert!(png("words", None).is_err());
        // A file of the person's in it doesn't show.
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("red.png");
        std::fs::write(&file, &red).unwrap();
        let leads = format!(
            "{HEAD}><image href='file://{}' width='8' height='8'/></svg>",
            file.display()
        );
        assert!(png(&leads, Some(32)).map_or(true, |out| first_pixel(&out)[3] == 0));
    }

    #[test]
    fn one_that_is_too_large_ends() {
        if !can() {
            return;
        }
        let started = Instant::now();
        let huge = HEAD.replace(r#"width="8" height="8""#, r#"width="30000" height="30000""#);
        assert!(
            png(
                &format!("{huge}><rect width='8' height='8' fill='red'/></svg>"),
                None
            )
            .is_err()
        );
        assert!(started.elapsed() < WITHIN + Duration::from_secs(2));
    }
}
