//! How the user uses their apps: how often each was opened, how long it had focus, and when it
//! was last used. skyarchd records it from Hyprland's events; the launcher and the agent rank
//! with it, so "open my music player" finds the one the user actually uses.
//!
//! Kept only on this computer, in `$XDG_STATE_HOME/skyarch/usage.json`. `skyarch usage off`
//! stops the recording (what was recorded stays until `skyarch usage forget`).

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// One app's use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUsage {
    /// Windows opened.
    pub opened: u32,
    /// Seconds its windows had keyboard focus.
    pub focus_seconds: u64,
    /// When one of its windows last had focus or opened, in seconds since 1970.
    pub last_used: u64,
}

impl AppUsage {
    /// When it was last used.
    pub fn last_used(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(self.last_used)
    }
}

/// Every app's use, by desktop file ID (`firefox.desktop`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Whether use is recorded.
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub apps: HashMap<String, AppUsage>,
}

fn yes() -> bool {
    true
}

impl Default for Usage {
    fn default() -> Usage {
        Usage {
            enabled: true,
            apps: HashMap::new(),
        }
    }
}

impl Usage {
    /// Where it is kept: `$XDG_STATE_HOME/skyarch/usage.json`.
    pub fn path() -> Option<PathBuf> {
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|home| home.join(".local/state"))
            })?;
        Some(state.join("skyarch/usage.json"))
    }

    /// The recorded use; nothing if none was recorded or the file can't be read.
    pub fn load() -> Usage {
        Usage::path()
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes it, replacing the file in one rename so a reader never sees half of it. Only the user can
    /// read it: it says which apps they use.
    pub fn save(&self) -> io::Result<()> {
        let path = Usage::path().ok_or_else(|| io::Error::other("no home directory"))?;
        self.save_to(&path)
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let new = path.with_extension("json.new");
        let text = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        // One left behind by a write that was cut short would keep the mode it had.
        let _ = fs::remove_file(&new);
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(&text)?;
        drop(file);
        fs::rename(new, path)
    }

    /// One app's use, if it was ever used.
    pub fn get(&self, id: &str) -> Option<&AppUsage> {
        self.apps.get(id)
    }

    /// Adds what happened since the last time: `delta`'s counts, and its latest use.
    pub fn add(&mut self, delta: &Usage) {
        for (id, d) in &delta.apps {
            let u = self.apps.entry(id.clone()).or_default();
            u.opened += d.opened;
            u.focus_seconds += d.focus_seconds;
            u.last_used = u.last_used.max(d.last_used);
        }
    }

    /// A window of `id` opened at `now`.
    pub fn opened(&mut self, id: &str, now: SystemTime) {
        let u = self.apps.entry(id.to_owned()).or_default();
        u.opened += 1;
        u.last_used = u.last_used.max(seconds(now));
    }

    /// A window of `id` had focus for `focus`, until `now`.
    pub fn focused(&mut self, id: &str, focus: Duration, now: SystemTime) {
        let u = self.apps.entry(id.to_owned()).or_default();
        u.focus_seconds += focus.as_secs();
        u.last_used = u.last_used.max(seconds(now));
    }
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_the_user_can_read_it() {
        let dir = std::env::temp_dir().join(format!("skyarch-usage-{}", std::process::id()));
        let path = dir.join("skyarch/usage.json");
        let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let mut usage = Usage::default();
        usage.save_to(&path).unwrap();
        assert_eq!(mode(), 0o600);
        // One that others could read, and what a write that was cut short left.
        let new = path.with_extension("json.new");
        fs::write(&new, "{").unwrap();
        for file in [&path, &new] {
            fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
        }
        usage.opened("firefox.desktop", UNIX_EPOCH);
        usage.save_to(&path).unwrap();
        assert_eq!(mode(), 0o600);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(serde_json::from_str::<Usage>(&text).unwrap(), usage);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn counts_add_up_and_the_latest_use_wins() {
        let t = |s| UNIX_EPOCH + Duration::from_secs(s);
        let mut saved = Usage::default();
        saved.opened("firefox.desktop", t(100));
        let mut delta = Usage::default();
        delta.opened("firefox.desktop", t(200));
        delta.focused("firefox.desktop", Duration::from_secs(90), t(290));
        delta.focused("kitty.desktop", Duration::from_secs(5), t(150));
        saved.add(&delta);
        let firefox = saved.get("firefox.desktop").unwrap();
        assert_eq!((firefox.opened, firefox.focus_seconds), (2, 90));
        assert_eq!(firefox.last_used(), t(290));
        assert_eq!(saved.get("kitty.desktop").unwrap().last_used, 150);
        let json = serde_json::to_string(&saved).unwrap();
        assert_eq!(serde_json::from_str::<Usage>(&json).unwrap(), saved);
        // An older file without the switch records.
        assert!(serde_json::from_str::<Usage>("{}").unwrap().enabled);
    }
}
