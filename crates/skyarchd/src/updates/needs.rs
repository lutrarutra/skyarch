//! What an update leaves to be done before all of it is in use: a restart, a new login, or nothing. Found out from what
//! runs, and read without root.
//!
//! - **A restart** for what runs from the start of the computer: the kernel that runs (its modules are gone, or pacman
//!   updated its package), NVIDIA's driver where that is loaded, systemd, the C library, the message bus that runs, the
//!   processor's own microcode, and the firmware that a loaded module asks for. A new initramfs alone is no reason: it is
//!   made anew after many an update that changes nothing of it, skyarch's own among them.
//! - **A new login** for what runs in the session: Hyprland, skyarchd, the shell and what watches for an idle computer. None
//!   of them starts anew by itself. One runs with old code if a program or library that it has loaded is deleted, as pacman
//!   puts a new file in the place of each: `/proc/PID/maps` says so. A program that crashed and came up again since is new.
//!
//! When a package was changed is taken from pacman's log. The files' times are those of when the package was built.
//! After the restart all of that is older than the computer's start, and nothing is left to say.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

use skyarch_system::updates::{Anew, Item};

use super::log::{Image, Log};

/// What changes packages, as the kernel names it.
const CHANGERS: [&str; 2] = ["pacman", "skyarch-pkgd"];
/// How long another program may write nothing into the log while it still changes them.
const SILENT: i64 = 600;
/// The units of the session, beside the daemon itself.
const UNITS: [&str; 2] = ["skyarch-shell", "skyarch-idle"];
const FIRMWARE: &str = "usr/lib/firmware/";

/// The computer to look at: a folder in tests.
pub struct Computer {
    root: PathBuf,
    /// Hyprland's process.
    hyprland: Option<u32>,
    /// This one.
    own: u32,
    /// The firmware that these kernel modules may ask for: names below /usr/lib/firmware, with `*`.
    asked: fn(&[String]) -> Vec<String>,
    /// The packages with firmware that were last looked at, and whether a loaded module wants one of theirs.
    firmware: Mutex<Option<(Vec<PathBuf>, bool)>>,
}

impl Computer {
    pub fn here(hyprland: Option<u32>) -> Computer {
        Computer::at("/".into(), hyprland, std::process::id(), modinfo)
    }

    pub(super) fn at(
        root: PathBuf,
        hyprland: Option<u32>,
        own: u32,
        asked: fn(&[String]) -> Vec<String>,
    ) -> Computer {
        Computer {
            root,
            hyprland,
            own,
            asked,
            firmware: Mutex::default(),
        }
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.root.join(file)).unwrap_or_default()
    }

    /// Since when it runs, in seconds since 1970; 0 if that isn't known.
    pub fn since(&self) -> i64 {
        let stat = self.read("proc/stat");
        let since = stat.lines().find_map(|line| line.strip_prefix("btime "));
        since.and_then(|at| at.trim().parse().ok()).unwrap_or(0)
    }

    /// What has to start anew at `now`, and why, as a sentence.
    pub fn needs(&self, log: &Log, now: i64) -> (Anew, String) {
        let updated: Vec<&Item> = log.since(self.since(), now).collect();
        if let Some(what) = self.computer(&updated) {
            let why = format!("The new version of {what} is used after a restart.");
            return (Anew::Computer, why);
        }
        match self.session() {
            Some(true) => (
                Anew::Session,
                "The new version of skyarch starts when you sign in again.".into(),
            ),
            Some(false) => (
                Anew::Session,
                "Something that skyarch uses is new, and is used once you sign in again.".into(),
            ),
            None => (Anew::Nothing, String::new()),
        }
    }

    /// What of `updated` runs since the computer started.
    fn computer(&self, updated: &[&Item]) -> Option<&'static str> {
        let is = |name: &str| updated.iter().any(|item| item.name == name);
        if self.kernel_is_new(&is) {
            return Some("the kernel");
        }
        let nvidia = updated.iter().any(|item| item.name.starts_with("nvidia"));
        if nvidia && self.root.join("sys/module/nvidia").is_dir() {
            return Some("the graphics driver");
        }
        if is("systemd") {
            return Some("systemd");
        }
        if is("glibc") {
            return Some("a basic library (glibc)");
        }
        let broker = self.runs(&["dbus-broker", "dbus-broker-lau"]);
        if is("dbus-broker") && broker || is("dbus") && !broker {
            return Some("the message bus (D-Bus)");
        }
        let maker = match self.read("proc/cpuinfo") {
            cpu if cpu.contains("GenuineIntel") => "intel-ucode",
            cpu if cpu.contains("AuthenticAMD") => "amd-ucode",
            _ => "",
        };
        if is(maker) {
            return Some("the processor's microcode");
        }
        self.firmware_is_new(updated)
            .then_some("a device's firmware")
    }

    /// Whether the kernel that runs was updated. Another that is installed beside it doesn't count.
    fn kernel_is_new(&self, updated: &dyn Fn(&str) -> bool) -> bool {
        let release = self.read("proc/sys/kernel/osrelease");
        let release = release.trim();
        if release.is_empty() {
            return false;
        }
        let modules = self.root.join("usr/lib/modules");
        let own = modules.join(release);
        if own.is_dir() {
            // It is there still where something keeps the old ones.
            let package = fs::read_to_string(own.join("pkgbase")).unwrap_or_default();
            return updated(package.trim());
        }
        // Gone since the start, and not one that never had any there; and there is one to start with.
        fs::metadata(&modules).is_ok_and(|dir| dir.ctime() >= self.since())
            && entries(&modules).any(|kernel| kernel.join("vmlinuz").exists())
    }

    /// Whether some process has one of these names.
    fn runs(&self, names: &[&str]) -> bool {
        entries(&self.root.join("proc")).any(|process| {
            let name = fs::read_to_string(process.join("comm")).unwrap_or_default();
            names.contains(&name.trim())
        })
    }

    /// Whether one of `updated` has firmware that a loaded module may have taken into its device.
    fn firmware_is_new(&self, updated: &[&Item]) -> bool {
        let local = self.root.join("var/lib/pacman/local");
        let lists: Vec<PathBuf> = updated
            .iter()
            .filter(|item| item.name.contains("firmware"))
            .map(|item| {
                local
                    .join(format!("{}-{}", item.name, item.to))
                    .join("files")
            })
            .collect();
        if lists.is_empty() {
            return false;
        }
        let mut known = self.firmware.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((of, new)) = &*known
            && *of == lists
        {
            return *new;
        }
        let modules: Vec<String> = entries(&self.root.join("sys/module"))
            .filter_map(|module| Some(module.file_name()?.to_str()?.to_owned()))
            .collect();
        let asked = (self.asked)(&modules);
        let new = lists.iter().any(|list| {
            let files = fs::read_to_string(list).unwrap_or_default();
            files.lines().any(|file| {
                let Some(file) = file.strip_prefix(FIRMWARE) else {
                    return false;
                };
                let file = file.trim_end_matches(".zst").trim_end_matches(".xz");
                asked.iter().any(|asked| fits(asked, file))
            })
        });
        *known = Some((lists, new));
        new
    }

    /// Whether something of the session runs with old code, and if so, whether that is skyarch's own.
    fn session(&self) -> Option<bool> {
        let old = self.processes().into_iter().filter_map(|process| {
            let maps = fs::read_to_string(self.root.join(format!("proc/{process}/maps")));
            replaced(&maps.ok()?)
        });
        old.max()
    }

    fn processes(&self) -> Vec<u32> {
        let mut all: Vec<u32> = self.hyprland.into_iter().chain([self.own]).collect();
        // The shell runs beside this in the same session of systemd's: another desktop's isn't there.
        let group = self.read(&format!("proc/{}/cgroup", self.own));
        let group = group.lines().find_map(|line| line.strip_prefix("0::/"));
        let Some(beside) = group.and_then(|group| Path::new(group).parent()) else {
            return all;
        };
        let beside = self.root.join("sys/fs/cgroup").join(beside);
        for unit in UNITS {
            let file = beside.join(format!("{unit}.service/cgroup.procs"));
            let processes = fs::read_to_string(file).unwrap_or_default();
            // Not what it started.
            all.extend(processes.lines().filter_map(|line| {
                let process: u32 = line.parse().ok()?;
                (self.read(&format!("proc/{process}/comm")).trim() == unit).then_some(process)
            }));
        }
        all
    }

    /// Whether a program changes packages now: its hooks run after the last word of the packages, and until then it has the
    /// lock.
    pub fn is_changing(&self, log: &Path, now: i64) -> bool {
        let time = |file: &Path| fs::metadata(file).map(|file| file.mtime()).unwrap_or(0);
        let lock = time(&self.lock());
        lock != 0
            && lock >= self.since()
            && (now - lock.max(time(log)) < SILENT || self.runs(&CHANGERS))
    }

    fn lock(&self) -> PathBuf {
        self.root.join("var/lib/pacman/db.lck")
    }

    /// What is wrong with the last change, where the computer may not come up again as it is, and what to do. Only while no
    /// program changes packages.
    pub fn unfinished(&self, log: &Log) -> Option<String> {
        let since = self.since();
        // The computer came up again after it.
        if log.broke_off.is_some_and(|at| at >= since) {
            let lock = match self.lock().exists() {
                true => "`sudo rm /var/lib/pacman/db.lck`, and then ",
                false => "",
            };
            return Some(format!(
                "The last update didn't finish, so parts of it may be missing. Don't restart the computer or turn it off \
                 before this is put right: run {lock}`sudo pacman -Syu` in a terminal. If that finds nothing to do, you \
                 can restart"
            ));
        }
        let failed = log
            .images
            .iter()
            .any(|image| image.at >= since && !self.made(image));
        failed.then(|| {
            "What the computer starts with (the initramfs) couldn't be made after the last update. Don't restart the \
             computer or turn it off before this is put right: run `sudo mkinitcpio -P` in a terminal, and see what \
             it says"
                .into()
        })
    }

    /// Whether somebody made it again since, by hand: the log doesn't tell.
    fn made(&self, image: &Image) -> bool {
        let Ok(file) = image.file.strip_prefix("/") else {
            return false;
        };
        fs::metadata(self.root.join(file)).is_ok_and(|file| file.mtime() > image.at)
    }
}

fn entries(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let all = fs::read_dir(folder).into_iter().flatten();
    all.filter_map(|entry| Some(entry.ok()?.path()))
}

/// Whether a process with these `maps` runs code of a package that isn't there any more; if so, whether it is Hyprland's or
/// skyarch's own program.
fn replaced(maps: &str) -> Option<bool> {
    let gone = maps.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        // Only what is run: caches and other data are made anew after every update.
        words.nth(1).filter(|may| may.contains('x'))?;
        let file = line[line.find('/')?..].strip_suffix(" (deleted)")?;
        file.starts_with("/usr/").then_some(file)
    });
    gone.map(|file| {
        let name = file.rsplit_once("/bin/").map(|(_, name)| name);
        name.is_some_and(|name| name == "Hyprland" || name.starts_with("skyarch"))
    })
    .max()
}

/// Whether `name` is what `asked` names, where `*` stands for anything.
fn fits(asked: &str, name: &str) -> bool {
    let Some((start, rest)) = asked.split_once('*') else {
        return asked == name;
    };
    let Some(mut name) = name.strip_prefix(start) else {
        return false;
    };
    let mut parts: Vec<&str> = rest.split('*').collect();
    let end = parts.pop().unwrap_or_default();
    for part in parts {
        match name.split_once(part) {
            Some((_, after)) => name = after,
            None => return false,
        }
    }
    name.ends_with(end)
}

fn modinfo(modules: &[String]) -> Vec<String> {
    let said = Command::new("/usr/bin/modinfo")
        .args(["-F", "firmware", "--"])
        .args(modules)
        .output();
    // It fails for those that are a part of the kernel, and tells of the others.
    let said = said.map(|said| said.stdout).unwrap_or_default();
    let said = String::from_utf8_lossy(&said);
    said.lines().map(|line| line.trim().to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When the made-up computer started. Its files are of now, and so newer.
    const START: i64 = 1_797_757_200;
    const NOW: i64 = START + 7200;

    struct Made {
        dir: tempfile::TempDir,
        computer: Computer,
    }

    impl Made {
        /// It runs the kernel `release` of the package `kernel`.
        fn new(kernel: &str, release: &str) -> Made {
            let dir = tempfile::tempdir().unwrap();
            let asked = |modules: &[String]| match modules.contains(&"brcmfmac".to_owned()) {
                true => vec!["brcm/brcmfmac*-pcie.*.bin".into(), "brcm/one.bin".into()],
                false => Vec::new(),
            };
            let computer = Computer::at(dir.path().into(), Some(10), 11, asked);
            let made = Made { dir, computer };
            made.starts(START);
            made.put("proc/sys/kernel/osrelease", &format!("{release}\n"));
            made.kernel(kernel, release);
            made.put("proc/cpuinfo", "vendor_id : GenuineIntel\n");
            made.process(5, "dbus-broker-lau", "");
            let app = "user.slice/app.slice";
            made.process(10, "Hyprland", &code("/usr/bin/Hyprland"));
            made.process(11, "skyarchd", &code("/usr/bin/skyarchd"));
            made.process(12, "skyarch-shell", &code("/usr/bin/skyarch-shell"));
            made.process(13, "firefox", "");
            made.put("proc/11/cgroup", &format!("0::/{app}/skyarchd.service\n"));
            let shell = format!("sys/fs/cgroup/{app}/skyarch-shell.service/cgroup.procs");
            made.put(&shell, "12\n13\n");
            made
        }

        fn put(&self, file: &str, content: &str) {
            let file = self.dir.path().join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }

        fn starts(&self, at: i64) {
            self.put("proc/stat", &format!("cpu 1 2\nbtime {at}\nprocesses 3\n"));
        }

        fn kernel(&self, package: &str, release: &str) {
            let folder = format!("usr/lib/modules/{release}");
            self.put(&format!("{folder}/pkgbase"), &format!("{package}\n"));
            self.put(&format!("{folder}/vmlinuz"), "");
        }

        fn without_modules(&self, release: &str) {
            let modules = self.dir.path().join("usr/lib/modules");
            fs::remove_dir_all(modules.join(release)).unwrap();
        }

        fn process(&self, id: u32, name: &str, maps: &str) {
            self.put(&format!("proc/{id}/comm"), &format!("{name}\n"));
            self.put(&format!("proc/{id}/maps"), maps);
        }

        fn log(&self, lines: &[&str]) -> Log {
            self.log_at(START + 3600, lines)
        }

        fn log_at(&self, at: i64, lines: &[&str]) -> Log {
            let at = jiff::Timestamp::from_second(at).unwrap();
            let at = at.strftime("%Y-%m-%dT%H:%M:%S+0000");
            let text: Vec<String> = lines
                .iter()
                .map(|line| match line.starts_with('[') {
                    true => format!("[{at}] {line}\n"),
                    false => format!("[{at}] [ALPM] {line}\n"),
                })
                .collect();
            let file = self.dir.path().join("log");
            fs::write(&file, text.concat()).unwrap();
            Log::read(&file)
        }

        /// What an update of `name` needs, and why.
        fn after(&self, name: &str) -> (Anew, String) {
            let log = self.log(&[&format!("upgraded {name} (1-1 -> 2-1)")]);
            self.computer.needs(&log, NOW)
        }
    }

    fn code(file: &str) -> String {
        format!("aaab61ad4000-aaab633b0000 r-xp 00794000 103:05 18995 \t {file}\n")
    }

    fn anew(needs: (Anew, String)) -> Anew {
        assert_eq!(needs.0 == Anew::Nothing, needs.1.is_empty(), "{needs:?}");
        needs.0
    }

    #[test]
    fn a_restart_is_for_the_kernel_that_runs() {
        // A PC's and a Mac's.
        for (kernel, release) in [
            ("linux", "7.3.9-arch1-1"),
            ("linux-lts", "7.1.2-1-lts"),
            ("linux-cachyos", "7.3.9-2-cachyos"),
            ("linux-asahi", "7.3.9-1-2-ARCH"),
        ] {
            let made = Made::new(kernel, release);
            assert_eq!(anew(made.after("vlc")), Anew::Nothing);
            // Another beside it, or what is only called like it.
            for other in ["linux-zen", "linux-headers", "linux-api-headers"] {
                assert_eq!(anew(made.after(other)), Anew::Nothing, "{other}");
            }
            // What keeps the old modules is installed.
            let (needs, why) = made.after(kernel);
            assert_eq!(needs, Anew::Computer);
            assert_eq!(
                why,
                "The new version of the kernel is used after a restart."
            );
            // They are gone, whatever the log says.
            made.kernel(kernel, "8.0.0-1");
            made.without_modules(release);
            assert_eq!(anew(made.after("vlc")), Anew::Computer);
            // It was started with the new one.
            made.starts(NOW);
            made.put("proc/sys/kernel/osrelease", "8.0.0-1\n");
            assert_eq!(anew(made.after(kernel)), Anew::Nothing);
        }
    }

    #[test]
    fn a_kernel_without_modules_here_or_the_last_one_asks_for_no_restart() {
        let made = Made::new("linux", "7.3.9-arch1-1");
        // The only one was taken out: the computer couldn't start.
        made.without_modules("7.3.9-arch1-1");
        assert_eq!(anew(made.after("vlc")), Anew::Nothing);
        // It never had any, as in a virtual machine: nothing changed there since the start.
        made.kernel("linux", "8.0.0-1");
        made.starts(jiff::Timestamp::now().as_second() + 60);
        assert_eq!(anew(made.after("vlc")), Anew::Nothing);
    }

    #[test]
    fn a_restart_is_for_what_runs_from_the_start_on() {
        let made = Made::new("linux", "7.3.9-arch1-1");
        for name in ["systemd", "glibc", "dbus-broker", "intel-ucode"] {
            assert_eq!(anew(made.after(name)), Anew::Computer, "{name}");
        }
        // Not here: another processor, another bus, no such card.
        for name in [
            "amd-ucode",
            "dbus",
            "nvidia-utils",
            "nvidia-open",
            "mesa",
            "mkinitcpio",
        ] {
            assert_eq!(anew(made.after(name)), Anew::Nothing, "{name}");
        }
        fs::create_dir_all(made.dir.path().join("sys/module/nvidia")).unwrap();
        assert_eq!(anew(made.after("nvidia-open")), Anew::Computer);
        // From before the start, and of a clock that was set since.
        let log = made.log_at(START - 60, &["upgraded systemd (1-1 -> 2-1)"]);
        assert_eq!(anew(made.computer.needs(&log, NOW)), Anew::Nothing);
        let log = made.log_at(NOW + 60, &["upgraded systemd (1-1 -> 2-1)"]);
        assert_eq!(anew(made.computer.needs(&log, NOW)), Anew::Nothing);
    }

    #[test]
    fn firmware_counts_where_a_loaded_module_asks_for_it() {
        let made = Made::new("linux-asahi", "7.3.9-1-2-ARCH");
        for (name, file) in [
            (
                "linux-firmware-broadcom",
                "brcm/brcmfmac4378b1-pcie.apple.bin.zst",
            ),
            ("linux-firmware-amdgpu", "amdgpu/navi10_sos.bin.zst"),
        ] {
            let list = format!("%FILES%\nusr/lib/firmware/\nusr/lib/firmware/{file}\n");
            made.put(&format!("var/lib/pacman/local/{name}-2-1/files"), &list);
        }
        assert_eq!(anew(made.after("linux-firmware-broadcom")), Anew::Nothing);
        fs::create_dir_all(made.dir.path().join("sys/module/brcmfmac")).unwrap();
        assert_eq!(anew(made.after("linux-firmware-amdgpu")), Anew::Nothing);
        assert_eq!(anew(made.after("linux-firmware-broadcom")), Anew::Computer);
        assert_eq!(anew(made.after("linux-firmware")), Anew::Nothing);
        assert!(fits("a*b*c", "a1b2c") && fits("a", "a") && fits("a*", "a"));
        assert!(!fits("a*b*c", "a1c") && !fits("a", "ab") && !fits("b*", "ab"));
    }

    #[test]
    fn a_new_login_is_for_what_of_the_session_runs_with_old_code() {
        let made = Made::new("linux", "7.3.9-arch1-1");
        let needs = || made.computer.needs(&Log::default(), NOW);
        assert_eq!(anew(needs()), Anew::Nothing);
        // Caches, memory and what others have loaded.
        let quiet = "\
ffff8c000000-ffff8c600000 r--p 00000000 103:05 77 /usr/share/icons/hicolor/icon-theme.cache (deleted)
fffe5dc7c000-fffe5f7f0000 rwxs 00000000 00:01 4755 /memfd:gdk-wayland (deleted)
ffff6cf34000-ffff6cf38000 r-xp 00000000 00:21 29 /home/me/target/debug/skyarch-shell (deleted)
";
        made.process(12, "skyarch-shell", quiet);
        made.process(13, "firefox", &code("/usr/lib/libgtk-4.so.1 (deleted)"));
        assert_eq!(anew(needs()), Anew::Nothing);
        // A library of the shell's, then the shell itself.
        made.process(
            12,
            "skyarch-shell",
            &code("/usr/lib/libgtk-4.so.1 (deleted)"),
        );
        let (what, why) = needs();
        assert_eq!(what, Anew::Session);
        assert!(why.starts_with("Something that skyarch uses"), "{why}");
        made.process(12, "skyarch-shell", &code("/usr/bin/skyarch-shell"));
        for (id, name) in [(10, "Hyprland"), (11, "skyarchd"), (12, "skyarch-shell")] {
            made.process(id, name, &code(&format!("/usr/bin/{name} (deleted)")));
            let (what, why) = needs();
            assert_eq!(what, Anew::Session);
            assert!(why.starts_with("The new version of skyarch"), "{why}");
            // It came up again.
            made.process(id, name, &code(&format!("/usr/bin/{name}")));
            assert_eq!(anew(needs()), Anew::Nothing);
        }
        // The restart comes first.
        made.process(10, "Hyprland", &code("/usr/bin/Hyprland (deleted)"));
        assert_eq!(anew(made.after("systemd")), Anew::Computer);
    }

    #[test]
    fn while_packages_are_changed_there_is_a_lock() {
        let made = Made::new("linux", "7.3.9-arch1-1");
        let log = made.dir.path().join("log");
        made.log(&["transaction started"]);
        let now = jiff::Timestamp::now().as_second();
        assert!(!made.computer.is_changing(&log, now));
        made.put("var/lib/pacman/db.lck", "");
        assert!(made.computer.is_changing(&log, now));
        // Nobody writes any more: it was left behind, unless pacman runs still.
        assert!(!made.computer.is_changing(&log, now + SILENT + 60));
        made.process(20, "pacman", "");
        assert!(made.computer.is_changing(&log, now + SILENT + 60));
        // It is of before the start.
        made.starts(now + 30);
        assert!(!made.computer.is_changing(&log, now + 60));
    }

    #[test]
    fn what_broke_off_is_told_until_it_is_put_right() {
        let made = Made::new("linux", "7.3.9-arch1-1");
        let unfinished = |lines: &[&str]| made.computer.unfinished(&made.log(lines));
        let begun = ["transaction started", "upgraded linux (1-1 -> 2-1)"];
        let why = unfinished(&begun).unwrap();
        assert!(why.contains("run `sudo pacman -Syu`"), "{why}");
        made.put("var/lib/pacman/db.lck", "");
        let why = unfinished(&begun).unwrap();
        assert!(
            why.contains("run `sudo rm /var/lib/pacman/db.lck`"),
            "{why}"
        );
        let mut done = begun.to_vec();
        done.push("transaction completed");
        assert_eq!(unfinished(&done), None);
        done.extend(["transaction started", "transaction failed"]);
        assert!(unfinished(&done).is_some());
        // The computer came up again.
        made.starts(NOW);
        assert_eq!(unfinished(&begun), None);
    }

    #[test]
    fn an_image_that_wasnt_made_is_told_until_there_is_one() {
        let made = Made::new("linux", "7.3.9-arch1-1");
        let mut lines = vec![
            "transaction started",
            "upgraded linux (1-1 -> 2-1)",
            "transaction completed",
            "running '90-mkinitcpio-install.hook'...",
            "[ALPM-SCRIPTLET]   -> -k /boot/vmlinuz-linux -g /boot/initramfs-linux.img",
            "[ALPM-SCRIPTLET] ==> Starting build: '2-1'",
            "[ALPM-SCRIPTLET] ==> Initcpio image generation successful",
            "running 'dbus-reload.hook'...",
        ];
        assert_eq!(made.computer.unfinished(&made.log(&lines)), None);
        lines[6] = "[ALPM-SCRIPTLET] ==> ERROR: Initcpio image generation FAILED";
        let log = made.log(&lines);
        let why = made.computer.unfinished(&log).unwrap();
        assert!(why.contains("sudo mkinitcpio -P"), "{why}");
        // Made by hand, which the log doesn't tell: the file is of now.
        made.put("boot/initramfs-linux.img", "");
        assert_eq!(made.computer.unfinished(&log), None);
    }
}
