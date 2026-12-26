//! Which program an icon is of, as the kernel has it: what the program says of itself is not enough to
//! know it again after a restart, nor to tell it from another.

use std::fs;
use std::io::Read;
use std::path::Path;

/// How much of `/proc/PID/cmdline` is read.
const COMMAND: u64 = 4096;
/// What runs other programs: those are named by what they run.
const RUNNERS: [&str; 9] = [
    "electron", "python", "node", "perl", "ruby", "java", "gjs", "bash", "sh",
];

/// The name of the program of the process `pid`, such as `discord` or, of an app in a Flatpak, its ID.
/// Empty where it can't be told.
pub fn of(pid: u32) -> String {
    let folder = Path::new("/proc").join(pid.to_string());
    let program = fs::read_link(folder.join("exe")).unwrap_or_default();
    let program = program.to_string_lossy();
    // A Flatpak's app speaks through a proxy, which is in a sandbox with the app's papers.
    if last(&program) == "xdg-dbus-proxy" {
        let papers = read(&folder.join("root/.flatpak-info"));
        return sandboxed(&papers).unwrap_or_default();
    }
    named(&program, &read(&folder.join("cmdline")))
}

fn read(file: &Path) -> String {
    let mut text = Vec::new();
    if let Ok(file) = fs::File::open(file) {
        let _ = file.take(COMMAND).read_to_end(&mut text);
    }
    String::from_utf8_lossy(&text).into_owned()
}

fn sandboxed(papers: &str) -> Option<String> {
    let id = papers.lines().find_map(|line| line.strip_prefix("name="))?;
    Some(tidy(id))
}

fn last(path: &str) -> &str {
    let path = path.strip_suffix(" (deleted)").unwrap_or(path);
    path.rsplit('/').next().unwrap_or_default()
}

/// By the path of the program and the command that started it.
fn named(program: &str, command: &str) -> String {
    let name = last(program);
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if !RUNNERS.contains(&bare) {
        return tidy(name);
    }
    let run = command
        .split('\0')
        .skip(1)
        .find(|word| !word.is_empty() && !word.starts_with('-'));
    // /usr/lib/signal-desktop/resources/app.asar: the app is what holds it.
    let told = run.and_then(|run| {
        let mut parts = run.rsplit('/');
        parts.find(|part| {
            !matches!(
                *part,
                "" | "." | "app.asar" | "app" | "resources" | "main.js" | "index.js"
            )
        })
    });
    tidy(told.unwrap_or(name))
}

/// As it goes into a file with one name on each line.
fn tidy(name: &str) -> String {
    crate::words::plain(name, 80).replace('/', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_known_by_what_it_runs() {
        assert_eq!(named("/usr/lib/discord/Discord", "Discord\0"), "Discord");
        assert_eq!(named("/opt/x/tool (deleted)", ""), "tool");
        let signal = "electron\0--ozone\0/usr/lib/signal-desktop/resources/app.asar\0";
        assert_eq!(
            named("/usr/lib/electron37/electron", signal),
            "signal-desktop"
        );
        assert_eq!(
            named("/usr/bin/python3.13", "python3\0/usr/bin/blueman-applet\0"),
            "blueman-applet"
        );
        assert_eq!(named("/usr/bin/python3.13", "python3\0"), "python3.13");
        assert_eq!(named("/x/a\nb", ""), "a b");
        let papers = "[Application]\nname=org.telegram.desktop\nruntime=x\n";
        assert_eq!(sandboxed(papers).as_deref(), Some("org.telegram.desktop"));
    }

    #[test]
    fn this_test_is_a_program() {
        let own = std::env::current_exe().unwrap();
        let own = own.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(of(std::process::id()), own);
        assert_eq!(of(u32::MAX), "");
    }
}
