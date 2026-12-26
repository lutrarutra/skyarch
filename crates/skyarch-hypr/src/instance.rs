use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::{Error, Result};

/// A running Hyprland instance: its directory under `$XDG_RUNTIME_DIR/hypr/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    signature: String,
    dir: PathBuf,
    pid: Option<u32>,
    wayland_display: Option<String>,
    /// How long a request may take, if not as long as others.
    pub(crate) within: Option<Duration>,
}

impl Instance {
    /// Finds the Hyprland instance to talk to.
    ///
    /// `HYPRLAND_INSTANCE_SIGNATURE` decides when it is set: Hyprland sets it for its children and
    /// exports it to the systemd user environment, so the daemon has it. Elsewhere (an SSH
    /// session, say) the instance directories are scanned: an instance counts as running when the
    /// process in its `hyprland.lock` exists; one matching `WAYLAND_DISPLAY` wins, otherwise the
    /// most recently started.
    pub fn find() -> Result<Instance> {
        let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .ok_or_else(|| Error::NoInstance("XDG_RUNTIME_DIR is not set".into()))?;
        let hypr_dir = runtime_dir.join("hypr");
        if let Some(signature) = env::var("HYPRLAND_INSTANCE_SIGNATURE")
            .ok()
            .filter(|s| !s.is_empty())
        {
            let instance = Instance::at(hypr_dir.join(&signature));
            if instance.request_socket().exists() {
                return Ok(instance);
            }
            return Err(Error::NoInstance(format!(
                "HYPRLAND_INSTANCE_SIGNATURE names {signature}, which has no socket in {}",
                hypr_dir.display()
            )));
        }
        let wayland_display = env::var("WAYLAND_DISPLAY").ok();
        Instance::scan(&hypr_dir, wayland_display.as_deref(), Path::new("/proc"))
    }

    /// Picks a running instance among the directories in `hypr_dir`. `proc` is where process
    /// directories live (`/proc`; a test directory in tests).
    fn scan(hypr_dir: &Path, wayland_display: Option<&str>, proc: &Path) -> Result<Instance> {
        let entries = fs::read_dir(hypr_dir)
            .map_err(|e| Error::NoInstance(format!("cannot read {}: {e}", hypr_dir.display())))?;
        let mut running: Vec<(Instance, SystemTime)> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| Instance::at(entry.path()))
            .filter(|instance| instance.request_socket().exists())
            .filter(|instance| {
                instance
                    .pid
                    .is_some_and(|pid| proc.join(pid.to_string()).exists())
            })
            .map(|instance| {
                let started = fs::metadata(instance.dir.join("hyprland.lock"))
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                (instance, started)
            })
            .collect();
        if let Some(display) = wayland_display
            && let Some(i) = running
                .iter()
                .position(|(instance, _)| instance.wayland_display.as_deref() == Some(display))
        {
            return Ok(running.swap_remove(i).0);
        }
        running
            .into_iter()
            .max_by_key(|(_, started)| *started)
            .map(|(instance, _)| instance)
            .ok_or_else(|| {
                Error::NoInstance(format!("no running instance in {}", hypr_dir.display()))
            })
    }

    /// The instance in `dir`, with the details its `hyprland.lock` gives (process ID on the first
    /// line, Wayland display name on the second).
    pub fn at(dir: PathBuf) -> Instance {
        let signature = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let lock = fs::read_to_string(dir.join("hyprland.lock")).unwrap_or_default();
        let mut lines = lock.lines();
        let pid = lines.next().and_then(|line| line.trim().parse().ok());
        let wayland_display = lines
            .next()
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty());
        Instance {
            signature,
            dir,
            pid,
            wayland_display,
            within: None,
        }
    }

    /// The same, but each request over it takes no longer than `long`: for a thread that has something else
    /// to do than to wait for a compositor that hangs.
    pub fn within(self, long: Duration) -> Instance {
        Instance {
            within: Some(long),
            ..self
        }
    }

    /// The instance signature, the directory's name.
    pub fn signature(&self) -> &str {
        &self.signature
    }

    /// The instance directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Hyprland's process ID, from `hyprland.lock`.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// The Wayland display Hyprland serves, from `hyprland.lock` (for example `wayland-1`).
    pub fn wayland_display(&self) -> Option<&str> {
        self.wayland_display.as_deref()
    }

    /// The request socket, `.socket.sock`.
    pub fn request_socket(&self) -> PathBuf {
        self.dir.join(".socket.sock")
    }

    /// The event socket, `.socket2.sock`.
    pub fn event_socket(&self) -> PathBuf {
        self.dir.join(".socket2.sock")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory in the system temporary directory, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir = env::temp_dir().join(format!("skyarch-hypr-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn instance(hypr: &Path, signature: &str, pid: u32, display: &str) {
        let dir = hypr.join(signature);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".socket.sock"), "").unwrap();
        fs::write(dir.join("hyprland.lock"), format!("{pid}\n{display}\n")).unwrap();
    }

    #[test]
    fn reads_the_lock_file() {
        let scratch = Scratch::new("lock");
        instance(&scratch.0, "abc_1_2", 701, "wayland-1");
        let found = Instance::at(scratch.0.join("abc_1_2"));
        assert_eq!(found.signature(), "abc_1_2");
        assert_eq!(found.pid(), Some(701));
        assert_eq!(found.wayland_display(), Some("wayland-1"));
    }

    #[test]
    fn a_request_waits_no_longer_than_it_may() {
        let scratch = Scratch::new("within");
        let hangs = Instance::at(scratch.0.clone()).within(Duration::from_millis(50));
        // Taken by nobody, as when Hyprland hangs.
        let _socket = std::os::unix::net::UnixListener::bind(hangs.request_socket()).unwrap();
        let began = std::time::Instant::now();
        assert!(hangs.windows().is_err());
        assert!(began.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn skips_instances_whose_process_is_gone() {
        let scratch = Scratch::new("gone");
        let (hypr, proc) = (scratch.0.join("hypr"), scratch.0.join("proc"));
        instance(&hypr, "dead", 100, "wayland-0");
        instance(&hypr, "alive", 200, "wayland-1");
        fs::create_dir_all(proc.join("200")).unwrap();
        let found = Instance::scan(&hypr, None, &proc).unwrap();
        assert_eq!(found.signature(), "alive");
    }

    #[test]
    fn prefers_the_matching_wayland_display_then_the_newest() {
        let scratch = Scratch::new("pick");
        let (hypr, proc) = (scratch.0.join("hypr"), scratch.0.join("proc"));
        instance(&hypr, "first", 100, "wayland-1");
        std::thread::sleep(Duration::from_millis(20));
        instance(&hypr, "second", 200, "wayland-2");
        fs::create_dir_all(proc.join("100")).unwrap();
        fs::create_dir_all(proc.join("200")).unwrap();
        let by_display = Instance::scan(&hypr, Some("wayland-1"), &proc).unwrap();
        assert_eq!(by_display.signature(), "first");
        let newest = Instance::scan(&hypr, None, &proc).unwrap();
        assert_eq!(newest.signature(), "second");
    }

    #[test]
    fn no_running_instance_is_an_error() {
        let scratch = Scratch::new("none");
        let (hypr, proc) = (scratch.0.join("hypr"), scratch.0.join("proc"));
        instance(&hypr, "dead", 100, "wayland-0");
        assert!(matches!(
            Instance::scan(&hypr, None, &proc),
            Err(Error::NoInstance(_))
        ));
    }
}
