//! pacman's configuration, as pacman reads it.
//!
//! libalpm doesn't read `pacman.conf`: pacman does, and hands libalpm the values. This reads the
//! same files with the same rules, so that a system set up for pacman is the same one here, its
//! signature settings above all. Where pacman only warns of a setting it doesn't know, this refuses:
//! as root, and with nobody watching, a setting that isn't understood isn't passed over.
//!
//! One thing is other than with pacman: where Arch comes from the copy that skyarch was tried with (`TESTED`), Arch's own
//! repositories are left out, should the file still name them. pacman would take from them what the copy doesn't have
//! yet, and with it a newer library that nobody tried (docs/arch-copy.md).

use std::fs;
use std::path::{Path, PathBuf};

/// Where pacman's configuration is.
pub const PACMAN_CONF: &str = "/etc/pacman.conf";
/// The list that has all of Arch, as skyarch was tried with it.
pub const TESTED: &str = "tested";
/// What stands in for it where Arch comes straight from the mirrors: Arch's repositories, those with what isn't out yet too,
/// and on Macs Arch Linux ARM's and Asahi's. On a PC `aur` is a name that people give repositories of their own.
/// config/pacman/only-tested has the same.
fn archs_own(arch: &str) -> &'static [&'static str] {
    match arch {
        "aarch64" => &["core", "extra", "alarm", "aur", "asahi-alarm"],
        _ => &[
            "core",
            "extra",
            "multilib",
            "core-testing",
            "extra-testing",
            "multilib-testing",
        ],
    }
}
/// How deep files may include others, as in pacman.
const MAX_DEPTH: usize = 10;
/// pacman's own default.
const PARALLEL: u32 = 1;

/// What a repository is used for: libalpm's bits.
pub mod usage {
    pub const SYNC: u32 = 1;
    pub const SEARCH: u32 = 1 << 1;
    pub const INSTALL: u32 = 1 << 2;
    pub const UPGRADE: u32 = 1 << 3;
    pub const ALL: u32 = SYNC | SEARCH | INSTALL | UPGRADE;
}

/// Which signatures are checked, and how: libalpm's bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SigLevel(pub u32);

impl SigLevel {
    const PACKAGE: u32 = 1;
    const PACKAGE_OPTIONAL: u32 = 1 << 1;
    const PACKAGE_MARGINAL_OK: u32 = 1 << 2;
    const PACKAGE_UNKNOWN_OK: u32 = 1 << 3;
    const DATABASE: u32 = 1 << 10;
    const DATABASE_OPTIONAL: u32 = 1 << 11;
    const DATABASE_MARGINAL_OK: u32 = 1 << 12;
    const DATABASE_UNKNOWN_OK: u32 = 1 << 13;

    /// Whether every package needs the signature of a key that is trusted here.
    pub fn requires_signed_packages(self) -> bool {
        let lax = Self::PACKAGE_OPTIONAL | Self::PACKAGE_MARGINAL_OK | Self::PACKAGE_UNKNOWN_OK;
        self.0 & Self::PACKAGE != 0 && self.0 & lax == 0
    }
}

/// A `SigLevel` setting: which bits it sets, and which it says anything of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Levels {
    level: u32,
    mask: u32,
}

impl Levels {
    fn set(&mut self, bits: u32) {
        self.level |= bits;
        self.mask |= bits;
    }

    fn unset(&mut self, bits: u32) {
        self.level &= !bits;
        self.mask |= bits;
    }

    fn take(&mut self, word: &str) -> Result<(), String> {
        let (package, database, rest) = if let Some(rest) = word.strip_prefix("Package") {
            (true, false, rest)
        } else if let Some(rest) = word.strip_prefix("Database") {
            (false, true, rest)
        } else {
            (true, true, word)
        };
        let both = |of_package: u32, of_database: u32| {
            (if package { of_package } else { 0 }) | (if database { of_database } else { 0 })
        };
        let checks = both(SigLevel::PACKAGE, SigLevel::DATABASE);
        let optional = both(SigLevel::PACKAGE_OPTIONAL, SigLevel::DATABASE_OPTIONAL);
        let anybody = both(
            SigLevel::PACKAGE_MARGINAL_OK | SigLevel::PACKAGE_UNKNOWN_OK,
            SigLevel::DATABASE_MARGINAL_OK | SigLevel::DATABASE_UNKNOWN_OK,
        );
        match rest {
            "Never" => self.unset(checks),
            "Optional" => self.set(checks | optional),
            "Required" => {
                self.set(checks);
                self.unset(optional);
            }
            "TrustedOnly" => self.unset(anybody),
            "TrustAll" => self.set(anybody),
            _ => return Err(format!("{word} isn't a value of SigLevel")),
        }
        Ok(())
    }
}

/// A repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub name: String,
    pub servers: Vec<String>,
    pub sig_level: SigLevel,
    /// See [`usage`].
    pub usage: u32,
}

/// The settings that libalpm is given. What is only about pacman's own output isn't kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub db_path: PathBuf,
    pub cache_dirs: Vec<String>,
    pub hook_dirs: Vec<String>,
    pub gpg_dir: String,
    pub log_file: String,
    pub hold: Vec<String>,
    pub ignore: Vec<String>,
    pub ignore_groups: Vec<String>,
    pub no_upgrade: Vec<String>,
    pub no_extract: Vec<String>,
    pub architectures: Vec<String>,
    pub download_user: Option<String>,
    pub use_syslog: bool,
    pub check_space: bool,
    pub disable_download_timeout: bool,
    pub disable_sandbox_filesystem: bool,
    pub disable_sandbox_syscalls: bool,
    pub parallel_downloads: u32,
    pub sig_level: SigLevel,
    pub repos: Vec<Repo>,
}

impl Config {
    /// Reads pacman's configuration from `file`, and what it includes.
    pub fn read(file: &Path) -> Result<Config, String> {
        let mut reading = Reading::default();
        reading.file(file, 0)?;
        reading.finish()
    }

    /// The repository of that name.
    pub fn repo(&self, name: &str) -> Option<&Repo> {
        self.repos.iter().find(|repo| repo.name == name)
    }

    /// Whether pacman asks twice before it removes that package.
    pub fn holds(&self, name: &str) -> bool {
        self.hold.iter().any(|pattern| matches(pattern, name))
    }

    /// The file that exists while a program changes the packages.
    pub fn lock_file(&self) -> PathBuf {
        self.db_path.join("db.lck")
    }
}

/// Where a line stands.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum Section {
    #[default]
    None,
    Options,
    Repo(usize),
}

#[derive(Debug, Default)]
struct RepoRead {
    name: String,
    servers: Vec<String>,
    levels: Levels,
    usage: u32,
}

/// The configuration while it is read: settings that count once keep their first value.
#[derive(Debug, Default)]
struct Reading {
    section: Section,
    root: Option<String>,
    db_path: Option<String>,
    log_file: Option<String>,
    gpg_dir: Option<String>,
    download_user: Option<String>,
    cache_dirs: Vec<String>,
    hook_dirs: Vec<String>,
    hold: Vec<String>,
    ignore: Vec<String>,
    ignore_groups: Vec<String>,
    no_upgrade: Vec<String>,
    no_extract: Vec<String>,
    architectures: Vec<String>,
    use_syslog: bool,
    check_space: bool,
    disable_download_timeout: bool,
    disable_sandbox_filesystem: bool,
    disable_sandbox_syscalls: bool,
    parallel_downloads: Option<u32>,
    levels: Levels,
    repos: Vec<RepoRead>,
}

impl Reading {
    fn file(&mut self, file: &Path, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err(format!("{} is included too deeply", file.display()));
        }
        let content = fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
        // A section goes on into a file that is included, and what that one leaves goes on here.
        for (number, line) in content.lines().enumerate() {
            self.line(line.trim(), depth)
                .map_err(|e| match e.starts_with('/') {
                    // It names a file already: the one that was included.
                    true => e,
                    false => format!("{}, line {}: {e}", file.display(), number + 1),
                })?;
        }
        Ok(())
    }

    fn line(&mut self, line: &str, depth: usize) -> Result<(), String> {
        if line.is_empty() || line.starts_with('#') {
            return Ok(());
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            return self.begin(name);
        }
        let (key, value) = match line.split_once('=') {
            Some((key, value)) => (key.trim_end(), Some(value.trim_start())),
            None => (line, None),
        };
        if key == "Include" {
            let pattern = value.ok_or("Include needs a value")?;
            for file in included(pattern)? {
                self.file(&file, depth + 1)?;
            }
            return Ok(());
        }
        match self.section {
            Section::None => Err(format!("{key} is in no section")),
            Section::Options => self.option(key, value),
            Section::Repo(at) => repo_setting(&mut self.repos[at], key, value),
        }
    }

    fn begin(&mut self, name: &str) -> Result<(), String> {
        if name == "options" {
            self.section = Section::Options;
            return Ok(());
        }
        // Its name is a file's too.
        if name.is_empty() || name.starts_with('.') || name.contains('/') || name == "local" {
            return Err(format!("{name:?} can't be a repository's name"));
        }
        // skyarch.conf may name Arch's too, for plain Arch, above those of the person's own pacman.conf.
        if self.repos.iter().any(|repo| repo.name == name)
            && !archs_own(std::env::consts::ARCH).contains(&name)
        {
            return Err(format!("the repository {name} is there twice"));
        }
        self.repos.push(RepoRead {
            name: name.to_owned(),
            ..RepoRead::default()
        });
        self.section = Section::Repo(self.repos.len() - 1);
        Ok(())
    }

    fn option(&mut self, key: &str, value: Option<&str>) -> Result<(), String> {
        let Some(value) = value else {
            match key {
                "UseSyslog" => self.use_syslog = true,
                "CheckSpace" => self.check_space = true,
                "DisableDownloadTimeout" => self.disable_download_timeout = true,
                "DisableSandbox" => {
                    self.disable_sandbox_filesystem = true;
                    self.disable_sandbox_syscalls = true;
                }
                "DisableSandboxFilesystem" => self.disable_sandbox_filesystem = true,
                "DisableSandboxSyscalls" => self.disable_sandbox_syscalls = true,
                // How pacman's own output looks.
                "ILoveCandy" | "VerbosePkgLists" | "Color" | "NoProgressBar" => {}
                _ => return Err(unknown(key)),
            }
            return Ok(());
        };
        let words = || {
            value
                .split(' ')
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
        };
        let once = |of: &mut Option<String>| {
            of.get_or_insert_with(|| value.to_owned());
        };
        match key {
            "NoUpgrade" => self.no_upgrade.extend(words()),
            "NoExtract" => self.no_extract.extend(words()),
            "IgnorePkg" => self.ignore.extend(words()),
            "IgnoreGroup" => self.ignore_groups.extend(words()),
            "HoldPkg" => self.hold.extend(words()),
            "CacheDir" => self.cache_dirs.extend(words()),
            "HookDir" => self.hook_dirs.extend(words()),
            "Architecture" => {
                let machine = |word: String| match word.as_str() {
                    "auto" => std::env::consts::ARCH.to_owned(),
                    _ => word,
                };
                self.architectures.extend(words().map(machine));
            }
            "RootDir" => once(&mut self.root),
            "DBPath" => once(&mut self.db_path),
            "GPGDir" => once(&mut self.gpg_dir),
            "LogFile" => once(&mut self.log_file),
            "DownloadUser" => once(&mut self.download_user),
            "SigLevel" => {
                for word in words() {
                    self.levels.take(&word)?;
                }
            }
            "ParallelDownloads" => {
                let number = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=i32::MAX as u32).contains(n));
                let number = number.ok_or("ParallelDownloads isn't a number above 0")?;
                self.parallel_downloads = Some(number);
            }
            // Files given by hand, and cleaning the cache: nothing that is done here.
            "LocalFileSigLevel" | "RemoteFileSigLevel" | "CleanMethod" => {}
            "XferCommand" => {
                return Err(
                    "a program of your own fetches the packages (XferCommand): only pacman runs that"
                        .into(),
                );
            }
            _ => return Err(unknown(key)),
        }
        Ok(())
    }

    fn finish(self) -> Result<Config, String> {
        if self.root.as_deref().is_some_and(|root| root != "/") {
            return Err("pacman's RootDir isn't this system's".into());
        }
        let or = |value: Option<String>, default: &str| value.unwrap_or_else(|| default.into());
        let all_or = |values: Vec<String>, default: &str| match values.is_empty() {
            true => vec![default.to_owned()],
            false => values,
        };
        let db_path = or(self.db_path, "/var/lib/pacman/");
        let cache_dirs = all_or(self.cache_dirs, "/var/cache/pacman/pkg/");
        let hook_dirs = all_or(self.hook_dirs, "/etc/pacman.d/hooks/");
        let gpg_dir = or(self.gpg_dir, "/etc/pacman.d/gnupg/");
        let log_file = or(self.log_file, "/var/log/pacman.log");
        for path in [&db_path, &gpg_dir, &log_file]
            .into_iter()
            .chain(&cache_dirs)
            .chain(&hook_dirs)
        {
            if !path.starts_with('/') {
                return Err(format!("{path} isn't a whole path"));
            }
        }
        // pacman checks signatures unless it is told not to.
        let base = SigLevel::PACKAGE | SigLevel::DATABASE;
        let base = (base & !self.levels.mask) | (self.levels.level & self.levels.mask);
        let arch = self.architectures.first().cloned();
        let mut repos: Vec<Repo> = Vec::new();
        for repo in self.repos {
            // As with pacman, which complains of it: the first counts.
            if repos.iter().any(|before| before.name == repo.name) {
                continue;
            }
            let levels = repo.levels;
            let mut servers = Vec::new();
            for server in &repo.servers {
                servers.push(filled(server, &repo.name, arch.as_deref())?);
            }
            repos.push(Repo {
                name: repo.name,
                servers,
                sig_level: SigLevel((base & !levels.mask) | (levels.level & levels.mask)),
                usage: match repo.usage {
                    0 => usage::ALL,
                    some => some,
                },
            });
        }
        if repos.is_empty() {
            return Err("no repositories are set up".into());
        }
        if repos.iter().any(|repo| repo.name == TESTED) {
            let own = archs_own(arch.as_deref().unwrap_or(std::env::consts::ARCH));
            repos.retain(|repo| !own.contains(&repo.name.as_str()));
        }
        Ok(Config {
            db_path: db_path.into(),
            cache_dirs,
            hook_dirs,
            gpg_dir,
            log_file,
            hold: self.hold,
            ignore: self.ignore,
            ignore_groups: self.ignore_groups,
            no_upgrade: self.no_upgrade,
            no_extract: self.no_extract,
            architectures: self.architectures,
            download_user: self.download_user,
            use_syslog: self.use_syslog,
            check_space: self.check_space,
            disable_download_timeout: self.disable_download_timeout,
            disable_sandbox_filesystem: self.disable_sandbox_filesystem,
            disable_sandbox_syscalls: self.disable_sandbox_syscalls,
            parallel_downloads: self.parallel_downloads.unwrap_or(PARALLEL),
            sig_level: SigLevel(base),
            repos,
        })
    }
}

fn unknown(key: &str) -> String {
    format!("the setting {key} isn't known here")
}

fn repo_setting(repo: &mut RepoRead, key: &str, value: Option<&str>) -> Result<(), String> {
    let value = value.ok_or_else(|| format!("{key} needs a value"))?;
    let words = value.split(' ').filter(|w| !w.is_empty());
    match key {
        "Server" => repo.servers.push(value.to_owned()),
        // Only a nearer copy of the same: the servers have everything.
        "CacheServer" => {}
        "SigLevel" => {
            for word in words {
                repo.levels.take(word)?;
            }
        }
        "Usage" => {
            for word in words {
                repo.usage |= match word {
                    "Sync" => usage::SYNC,
                    "Search" => usage::SEARCH,
                    "Install" => usage::INSTALL,
                    "Upgrade" => usage::UPGRADE,
                    "All" => usage::ALL,
                    _ => return Err(format!("{word} isn't a value of Usage")),
                };
            }
        }
        _ => return Err(unknown(key)),
    }
    Ok(())
}

/// A server's address with its variables filled in, in pacman's order.
fn filled(server: &str, repo: &str, arch: Option<&str>) -> Result<String, String> {
    let server = match arch {
        Some(arch) => server.replace("$arch", arch),
        None if server.contains("$arch") => {
            return Err(format!("{server} needs an Architecture, and none is set"));
        }
        None => server.to_owned(),
    };
    Ok(server.replace("$repo", repo))
}

/// The files that `pattern` names, in order: `*` and `?` stand for something in the last part.
fn included(pattern: &str) -> Result<Vec<PathBuf>, String> {
    let path = Path::new(pattern);
    let (Some(dir), Some(last)) = (path.parent(), path.file_name().and_then(|l| l.to_str())) else {
        return Err(format!("{pattern} can't be included"));
    };
    if !path.is_absolute() {
        return Err(format!("{pattern} isn't a whole path"));
    }
    if dir.to_string_lossy().contains(['*', '?', '[']) || last.contains('[') {
        return Err(format!("the pattern {pattern} isn't understood"));
    }
    if !last.contains(['*', '?']) {
        return Ok(vec![path.to_owned()]);
    }
    let listed = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut files: Vec<PathBuf> = listed
        .filter_map(|entry| Some(entry.ok()?.file_name()))
        .filter(|name| {
            let name = name.to_string_lossy();
            // As a shell does it: hidden files only when asked for.
            (!name.starts_with('.') || last.starts_with('.')) && matches(last, &name)
        })
        .map(|name| dir.join(name))
        .collect();
    files.sort();
    match files.is_empty() {
        true => Err(format!("{pattern} names no file")),
        false => Ok(files),
    }
}

/// Whether `name` fits `pattern`, where `*` stands for any characters and `?` for one.
fn matches(pattern: &str, name: &str) -> bool {
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    let (mut p, mut n) = (0, 0);
    // The last star, and where in the name it was tried from.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    p = at + 1;
                    n = from + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    /// Arch's own file, without its comments.
    const ARCH: &str = "
        # /etc/pacman.conf
        [options]
        HoldPkg     = pacman glibc
        #XferCommand = /usr/bin/curl -L -C - -f -o %o %u
        Architecture = auto
        CheckSpace
        ParallelDownloads = 5
        DownloadUser = alpm
        SigLevel    = Required DatabaseOptional
        LocalFileSigLevel = Optional
        [core]
        Include = DIR/mirrorlist
        [extra]
        Include = DIR/mirrorlist
    ";

    fn read(conf: &str) -> Result<Config, String> {
        let folder = Folder::new();
        let conf = conf.replace("DIR", folder.path().to_str().unwrap());
        folder.write(
            "mirrorlist",
            "## Germany\nServer = https://mirror.example/$repo/os/$arch\n",
        );
        folder.write("pacman.conf", &conf);
        Config::read(&folder.path().join("pacman.conf"))
    }

    #[test]
    fn arch_s_own_file_is_read_as_pacman_reads_it() {
        let config = read(ARCH).unwrap();
        assert_eq!(config.db_path, Path::new("/var/lib/pacman/"));
        assert_eq!(config.lock_file(), Path::new("/var/lib/pacman/db.lck"));
        assert_eq!(config.cache_dirs, ["/var/cache/pacman/pkg/"]);
        assert_eq!(config.hook_dirs, ["/etc/pacman.d/hooks/"]);
        assert_eq!(config.gpg_dir, "/etc/pacman.d/gnupg/");
        assert_eq!(config.log_file, "/var/log/pacman.log");
        assert_eq!(config.hold, ["pacman", "glibc"]);
        assert_eq!(config.download_user.as_deref(), Some("alpm"));
        assert_eq!(config.parallel_downloads, 5);
        assert!(config.check_space && !config.use_syslog);
        let arch = std::env::consts::ARCH;
        assert_eq!(config.architectures, [arch]);
        let names: Vec<&str> = config.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["core", "extra"]);
        let server = format!("https://mirror.example/extra/os/{arch}");
        assert_eq!(config.repo("extra").unwrap().servers, [server]);
        assert_eq!(config.repos[0].usage, usage::ALL);
        // Packages and databases, the databases' signatures not required.
        assert_eq!(config.sig_level, SigLevel(1 | 1 << 10 | 1 << 11));
        assert_eq!(config.repos[0].sig_level, config.sig_level);
        assert!(config.sig_level.requires_signed_packages());
    }

    #[test]
    fn beside_the_tested_list_arch_s_own_are_left_out() {
        let names = |conf: &str| -> Vec<String> {
            let config = read(conf).unwrap();
            config.repos.into_iter().map(|repo| repo.name).collect()
        };
        let more = "[alarm]\n[asahi-alarm]\n[aur]\n[multilib]\n[extra-testing]\n";
        let conf = format!("{ARCH}\n{more}[own]\nServer = file:///srv/own\n");
        assert_eq!(names(&conf).len(), 8);
        let copy = "[tested]\nServer = https://r2.example/arch/$arch\n[core]";
        let conf = conf.replace("[core]", copy);
        let pc = conf.replace("Architecture = auto", "Architecture = x86_64");
        // Whoever has one called aur on a PC has made it.
        assert_eq!(names(&pc), ["tested", "alarm", "asahi-alarm", "aur", "own"]);
        let mac = conf.replace("Architecture = auto", "Architecture = aarch64");
        assert_eq!(names(&mac), ["tested", "multilib", "extra-testing", "own"]);
        // Also if that one has no server: then nothing is installed, and nothing untried either.
        assert_eq!(names(&format!("{ARCH}\n[tested]\n")), ["tested"]);
    }

    #[test]
    fn of_arch_s_own_named_twice_the_first_count() {
        let conf =
            format!("[core]\nServer = https://first.example\n{ARCH}\n[own]\nServer = file:///x");
        let config = read(&conf).unwrap();
        let names: Vec<&str> = config.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["core", "extra", "own"]);
        assert_eq!(config.repos[0].servers, ["https://first.example"]);
    }

    /// What the files say that a computer gets.
    #[test]
    fn plain_arch_has_the_repositories_that_the_copy_is_made_of() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/pacman");
        for (arch, of_arch) in [
            ("x86_64", &["core", "extra", "multilib"][..]),
            ("aarch64", &["asahi-alarm", "core", "extra", "alarm", "aur"]),
        ] {
            let plain = fs::read_to_string(here.join(format!("plain-{arch}.conf"))).unwrap();
            let sections = plain
                .lines()
                .filter_map(|l| l.strip_prefix('[')?.strip_suffix(']'));
            let sections: Vec<&str> = sections.collect();
            assert_eq!(sections[0], "skyarch");
            assert_eq!(sections[1..], *of_arch);
            assert!(of_arch.iter().all(|name| archs_own(arch).contains(name)));
        }
    }

    #[test]
    fn a_repository_s_signature_settings_change_only_what_they_name() {
        let level = |own: &str| {
            let conf = format!("{ARCH}\n[own]\n{own}\nServer = file:///srv/own");
            read(&conf).unwrap().repo("own").unwrap().sig_level
        };
        let default = SigLevel(1 | 1 << 10 | 1 << 11);
        assert_eq!(level(""), default);
        assert_eq!(level("SigLevel = DatabaseNever"), SigLevel(1 | 1 << 11));
        assert!(level("SigLevel = DatabaseNever").requires_signed_packages());
        for lax in [
            "Never",
            "Optional TrustAll",
            "PackageOptional",
            "PackageTrustAll",
        ] {
            let level = level(&format!("SigLevel = {lax}"));
            assert!(!level.requires_signed_packages(), "{lax}");
        }
        let strict = level("SigLevel = Optional TrustAll Required TrustedOnly");
        assert_eq!(strict, SigLevel(1 | 1 << 10));
    }

    #[test]
    fn signatures_are_checked_where_nothing_is_said() {
        let config = read("[core]\nServer = https://mirror.example/core").unwrap();
        assert_eq!(config.sig_level, SigLevel(1 | 1 << 10));
        assert_eq!(config.parallel_downloads, 1);
    }

    #[test]
    fn what_is_not_understood_is_refused_with_its_place() {
        let refused = |line: &str| {
            let conf = ARCH.replace("CheckSpace", line);
            read(&conf).unwrap_err()
        };
        let why = refused("XferCommand = /usr/bin/curl %u");
        assert!(why.contains("only pacman runs that"), "{why}");
        assert!(why.contains("pacman.conf, line 7: "), "{why}");
        assert!(refused("Hurry").contains("Hurry isn't known here"));
        assert!(refused("Hurry = yes").contains("Hurry isn't known here"));
        assert!(refused("SigLevel = Whatever").contains("Whatever"));
        assert!(refused("ParallelDownloads = 0").contains("above 0"));
        assert!(refused("RootDir = /mnt").contains("RootDir"));
        assert!(refused("LogFile = pacman.log").contains("whole path"));
        assert!(refused("Include = /nowhere/at/all").contains("/nowhere/at/all"));
        assert!(read("Color").unwrap_err().contains("in no section"));
        assert!(
            read("[options]\nColor")
                .unwrap_err()
                .contains("no repositories")
        );
        let own = "[own]\nServer = file:///srv/own\n";
        let twice = read(&format!("{ARCH}\n{own}{own}")).unwrap_err();
        assert!(twice.contains("twice"), "{twice}");
        for name in ["../x", ".hidden", "", "local"] {
            assert!(read(&format!("{ARCH}\n[{name}]\n")).is_err(), "{name}");
        }
    }

    #[test]
    fn a_file_that_includes_itself_is_refused() {
        let why = read("[options]\nInclude = DIR/pacman.conf\n").unwrap_err();
        assert!(why.contains("too deeply"), "{why}");
    }

    #[test]
    fn an_include_may_be_a_pattern_and_goes_on_in_its_section() {
        let folder = Folder::new();
        folder.write("10-b.conf", "[b]\nServer = https://b.example\n");
        folder.write("05-a.conf", "[a]\nServer = https://a.example\n");
        folder.write(".hidden.conf", "Nonsense");
        folder.write("other", "Nonsense");
        folder.write("usage", "Usage = Sync Install");
        let dir = folder.path().display();
        folder.write(
            "pacman.conf",
            &format!("Include = {dir}/*.co?f\nInclude = {dir}/*.conf"),
        );
        assert!(Config::read(&folder.path().join("pacman.conf")).is_err());
        folder.write(
            "main",
            &format!("Include = {dir}/*-?.conf\nInclude = {dir}/usage"),
        );
        let config = Config::read(&folder.path().join("main")).unwrap();
        let names: Vec<&str> = config.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(config.repos[1].usage, usage::SYNC | usage::INSTALL);
    }

    #[test]
    fn values_that_count_once_keep_the_first_and_lists_grow() {
        let conf = ARCH.replace(
            "CheckSpace",
            "LogFile = /var/log/one\nLogFile = /var/log/two\nIgnorePkg = a  b\nIgnorePkg = c",
        );
        let config = read(&conf).unwrap();
        assert_eq!(config.log_file, "/var/log/one");
        assert_eq!(config.ignore, ["a", "b", "c"]);
    }

    #[test]
    fn a_pattern_matches_as_in_a_shell() {
        assert!(matches("*.conf", "a.conf") && matches("*", "") && matches("a*b*c", "aXbYbZc"));
        assert!(!matches("*.conf", "a.conf.bak") && !matches("a?c", "ac") && !matches("", "a"));
    }
}
