//! What the tests share.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::config::{Config, Repo, SigLevel, usage};
use crate::plan::{Change, Package, Removal};

/// A folder of a test's own, which goes with it.
#[derive(Debug)]
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Folder {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("skyarch-packages-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn write(&self, name: &str, content: &str) -> PathBuf {
        let file = self.0.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, content).unwrap();
        file
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn change(name: &str, version: &str, named: bool) -> Change {
    Change {
        package: Package {
            name: name.into(),
            version: version.into(),
            repo: "extra".into(),
            sha256: format!("sum of {name} {version}"),
        },
        from: None,
        named,
        size: 1000,
        size_before: 0,
    }
}

pub fn upgrade(name: &str, from: &str, to: &str) -> Change {
    Change {
        from: Some(from.into()),
        size_before: 900,
        ..change(name, to, false)
    }
}

pub fn removal(name: &str, by: Option<&str>) -> Removal {
    Removal {
        name: name.into(),
        version: "1-1".into(),
        by: by.map(Into::into),
        size: 500,
    }
}

pub fn plain_config() -> Config {
    let signed = SigLevel(1);
    Config {
        db_path: "/var/lib/pacman".into(),
        cache_dirs: vec!["/var/cache/pacman/pkg/".into()],
        hook_dirs: Vec::new(),
        gpg_dir: "/etc/pacman.d/gnupg/".into(),
        log_file: "/var/log/pacman.log".into(),
        hold: vec!["held-by-conf".into()],
        ignore: Vec::new(),
        ignore_groups: Vec::new(),
        no_upgrade: Vec::new(),
        no_extract: Vec::new(),
        architectures: vec!["x86_64".into()],
        download_user: None,
        use_syslog: false,
        check_space: true,
        disable_download_timeout: false,
        disable_sandbox_filesystem: false,
        disable_sandbox_syscalls: false,
        parallel_downloads: 1,
        sig_level: signed,
        repos: vec![Repo {
            name: "extra".into(),
            servers: vec!["https://mirror.example/extra".into()],
            sig_level: signed,
            usage: usage::ALL,
        }],
    }
}

/// Keeps what a job tells.
#[derive(Debug, Clone, Default)]
pub struct Said(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl Said {
    pub fn events(&self) -> Vec<crate::job::Event> {
        let said = self.0.lock().unwrap();
        let lines = said.split(|b| *b == b'\n').filter(|l| !l.is_empty());
        lines.map(|l| serde_json::from_slice(l).unwrap()).collect()
    }
}

impl std::io::Write for Said {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
