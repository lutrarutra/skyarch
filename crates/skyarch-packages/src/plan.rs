//! What a job comes to: worked out before the person is asked, and compared with what would be done
//! once they have agreed.

use serde::{Deserialize, Serialize};

use crate::config::Config;

/// How many packages can be asked for at once.
pub const MAX_NAMES: usize = 40;
/// The longest name: Arch's longest are under 60.
const MAX_NAME: usize = 128;
/// Arch's own repositories, and the one list that has all of them with skyarch's packages (docs/arch-copy.md).
const ARCHS: [&str; 4] = ["core", "extra", "multilib", crate::config::TESTED];

/// Whether `name` can be a package's name. Nothing that is one can be taken for an option, a file,
/// an address, a repository's package or a version.
pub fn is_name(name: &str) -> bool {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '+' | '-');
    (1..=MAX_NAME).contains(&name.len())
        && !name.starts_with(['-', '.'])
        && name.chars().all(allowed)
}

/// Checks the names somebody asks for, and gives them in order and once each.
pub fn names(asked: &[String]) -> Result<Vec<String>, String> {
    if asked.is_empty() {
        return Err("no package is named".into());
    }
    if asked.len() > MAX_NAMES {
        return Err(format!("more than {MAX_NAMES} packages at once"));
    }
    if let Some(name) = asked.iter().find(|name| !is_name(name)) {
        // Whoever called is told in their own words, and only so much of them.
        let shown: String = name.chars().take(60).collect();
        return Err(format!("{shown:?} isn't a package's name"));
    }
    let mut names = asked.to_vec();
    names.sort();
    names.dedup();
    Ok(names)
}

/// A package as a repository has it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub repo: String,
    /// Its file's checksum, from the repository's list.
    pub sha256: String,
}

/// A package that is installed, or gets another version.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Change {
    pub package: Package,
    /// The version that is installed now.
    pub from: Option<String>,
    /// Whether it was named, rather than needed by another.
    pub named: bool,
    /// What it takes on the disk, and took before.
    pub size: u64,
    pub size_before: u64,
}

/// A package that goes, as another one takes its place.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Removal {
    pub name: String,
    pub version: String,
    /// Which one takes its place, where that is known.
    pub by: Option<String>,
    pub size: u64,
}

/// A package that stays at its version though there is a newer one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Held {
    pub name: String,
    pub version: String,
    pub newer: String,
}

/// Something that several packages can do for another, and which was taken.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Choice {
    pub needed: String,
    pub taken: String,
    pub others: Vec<String>,
}

/// All that a job comes to.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Plan {
    /// Whether the packages are to go: then nothing is installed or upgraded.
    #[serde(default)]
    pub remove: bool,
    /// The packages that were asked for; none for an upgrade alone.
    pub names: Vec<String>,
    pub changes: Vec<Change>,
    pub removals: Vec<Removal>,
    pub held: Vec<Held>,
    pub choices: Vec<Choice>,
    /// Those asked for that are installed already.
    pub present: Vec<String>,
    /// What is still to be fetched, in bytes.
    pub download: u64,
    /// How much of that is skyarch's own packages.
    #[serde(default)]
    pub own_download: u64,
    /// The repositories here whose packages needn't be signed by a key that is trusted.
    pub unsigned: Vec<String>,
    /// Packages that stay and could use one of those that go.
    #[serde(default)]
    pub uses: Vec<String>,
}

impl Plan {
    /// In one order, whatever order libalpm has it in: so that two can be compared.
    pub fn sorted(mut self) -> Plan {
        self.changes.sort();
        self.removals.sort();
        self.held.sort();
        // Where two repositories have a package, libalpm names it for each.
        for choice in &mut self.choices {
            let mut seen = vec![choice.taken.clone()];
            choice.others.retain(|other| {
                let new = !seen.contains(other);
                seen.push(other.clone());
                new
            });
        }
        self.choices.retain(|choice| !choice.others.is_empty());
        self.choices.sort();
        self.present.sort();
        self.unsigned.sort();
        self.unsigned.dedup();
        self.uses.sort();
        self
    }

    /// Whether there is nothing to do.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.removals.is_empty()
    }

    /// The packages that weren't here before.
    pub fn added(&self) -> impl Iterator<Item = &Change> {
        self.changes.iter().filter(|c| c.from.is_none())
    }

    /// The packages that get another version.
    pub fn upgraded(&self) -> impl Iterator<Item = &Change> {
        self.changes.iter().filter(|c| c.from.is_some())
    }

    /// The repositories it takes from that aren't Arch's own.
    pub fn others_repos(&self) -> Vec<&str> {
        let repos = self.changes.iter().map(|c| c.package.repo.as_str());
        let mut repos: Vec<&str> = repos.filter(|repo| !ARCHS.contains(repo)).collect();
        repos.sort_unstable();
        repos.dedup();
        repos
    }

    /// How much more, or less, is taken on the disk afterwards.
    pub fn grows(&self) -> i64 {
        let sum = |sizes: &mut dyn Iterator<Item = u64>| sizes.fold(0, u64::saturating_add);
        let after = sum(&mut self.changes.iter().map(|c| c.size));
        let before = sum(&mut self.changes.iter().map(|c| c.size_before));
        let gone = sum(&mut self.removals.iter().map(|r| r.size));
        let signed = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        signed(after).saturating_sub(signed(before.saturating_add(gone)))
    }

    /// Why what was approved isn't what would be done `now`, if it isn't. What is still to be
    /// fetched may differ: part of it can be there by now.
    pub fn differs(&self, now: &Plan) -> Option<String> {
        if (self.remove, &self.names) != (now.remove, &now.names) {
            return Some("other packages are asked for".into());
        }
        let one = |change: &Change| format!("{} {}", change.package.name, change.package.version);
        if let Some(new) = now.changes.iter().find(|c| !self.changes.contains(c)) {
            return Some(format!("{} would be installed now", one(new)));
        }
        if let Some(gone) = self.changes.iter().find(|c| !now.changes.contains(c)) {
            return Some(format!("{} wouldn't be installed any more", one(gone)));
        }
        if let Some(new) = now.removals.iter().find(|r| !self.removals.contains(r)) {
            return Some(format!("{} would be removed now", new.name));
        }
        if self.removals != now.removals {
            return Some("something wouldn't be removed any more".into());
        }
        if let Some(repo) = now.unsigned.iter().find(|r| !self.unsigned.contains(r)) {
            return Some(format!("packages of {repo} needn't be signed any more"));
        }
        // The same packages come of it, but the person was shown something else.
        let shown = |plan: &Plan| {
            let Plan {
                held,
                choices,
                present,
                uses,
                ..
            } = plan.clone();
            (held, choices, present, uses)
        };
        if shown(self) != shown(now) {
            return Some("what was shown about it has changed".into());
        }
        None
    }

    /// Why this isn't done here at all, if so: it takes away what the system needs to start, to
    /// show itself or to be repaired.
    pub fn refused(&self, config: &Config) -> Option<String> {
        let needed = self.removals.iter().find(|r| {
            is_needed(&r.name) || config.holds(&r.name) || (self.remove && is_fixed(&r.name))
        })?;
        let by = match &needed.by {
            Some(by) => format!(", for {by} to take its place"),
            None if self.remove => {
                return Some(format!(
                    "{} isn't removed here: this system needs it",
                    needed.name
                ));
            }
            None => String::new(),
        };
        Some(format!(
            "it would remove {}{by}, which this system needs. That is for you to do with pacman, \
             after reading Arch's news",
            needed.name
        ))
    }

    /// What of it only counts after a restart, by name.
    pub fn wants_restart(&self) -> Vec<&str> {
        self.upgraded()
            .map(|c| c.package.name.as_str())
            .filter(|name| is_kernel(name) || RUNNING.contains(name) || is_driver(name))
            .collect()
    }

    /// What of it the computer may not start with before its hooks have run: they make the kernel's
    /// start image, whose old one a hook deleted before, and with its headers the modules that are
    /// built here (dkms). It is what is installed again then, so rather a package too many.
    pub fn wants_its_hooks(&self) -> Vec<&str> {
        let restart = self.wants_restart();
        self.upgraded()
            .map(|c| c.package.name.as_str())
            .filter(|name| restart.contains(name) || is_of_a_kernel(name))
            .collect()
    }
}

/// What runs from the start to the end, so that a new version isn't used before.
const RUNNING: [&str; 9] = [
    "systemd",
    "glibc",
    "dbus-broker",
    "dbus",
    "hyprland",
    "hyprland-skyarch",
    "skyarch-git",
    "amd-ucode",
    "intel-ucode",
];

/// What isn't taken away here, beside kernels and what pacman's HoldPkg names.
const NEEDED: [&str; 16] = [
    "base",
    "glibc",
    "systemd",
    "systemd-libs",
    "pacman",
    "archlinux-keyring",
    "archlinuxarm-keyring",
    "bash",
    "filesystem",
    "linux-firmware",
    "mkinitcpio",
    "polkit",
    "dbus",
    "hyprland",
    "greetd",
    "networkmanager",
];

/// What isn't removed on request besides, though another may take its place: what starts the
/// computer, reads its disks, signs people in, and what a session has for sound, windows and secrets.
/// What of that runs is found out besides, and so are the kernels and shells that aren't known here.
const FIXED: [&str; 50] = [
    "alsa-ucm-conf",
    "bluez",
    "btrfs-progs",
    "coreutils",
    "cryptsetup",
    "dbus-broker",
    "dhcpcd",
    "dosfstools",
    "e2fsprogs",
    "efibootmgr",
    "f2fs-tools",
    "firewalld",
    "flatpak",
    "gnome-keyring",
    "greetd-tuigreet",
    "grub",
    "gtk4",
    "gtk4-layer-shell",
    "iwd",
    "kitty",
    "limine",
    "lvm2",
    "mdadm",
    "nftables",
    "opendoas",
    "pam",
    "pambase",
    "pipewire",
    "pipewire-alsa",
    "pipewire-jack",
    "pipewire-pulse",
    "power-profiles-daemon",
    "refind",
    "shadow",
    "shim",
    "sof-firmware",
    "sudo",
    "systemd-sysvcompat",
    "ufw",
    "util-linux",
    "uwsm",
    "wireless-regdb",
    "wireplumber",
    "wpa_supplicant",
    "xdg-desktop-portal",
    "xdg-desktop-portal-gtk",
    "xdg-desktop-portal-hyprland",
    "xfsprogs",
    "xorg-xwayland",
    "zfs-utils",
];

/// Whether the package `name` is one that skyarch makes.
pub fn is_own(name: &str) -> bool {
    name.starts_with("skyarch") || name == "hyprland-skyarch"
}

/// Whether a package is never removed on request, nor along with another.
pub fn is_fixed(name: &str) -> bool {
    is_needed(name)
        || FIXED.contains(&name)
        || RUNNING.contains(&name)
        || is_driver(name)
        || name.starts_with("linux-firmware")
        || name.starts_with("vulkan-")
}

fn is_needed(name: &str) -> bool {
    NEEDED.contains(&name)
        || is_kernel(name)
        || name.starts_with("skyarch")
        || name.starts_with("hyprland-skyarch")
}

/// A kernel: `linux`, `linux-lts`, `linux-asahi`, but not `linux-headers` or `linux-lts-docs`.
fn is_kernel(name: &str) -> bool {
    const NOT: [&str; 4] = ["-headers", "-docs", "-firmware", "-tools"];
    let kernel = name == "linux"
        || name.strip_prefix("linux-").is_some_and(|kind| {
            let kind = kind.split('-').next().unwrap_or_default();
            [
                "lts", "zen", "hardened", "rt", "asahi", "aarch64", "rpi", "mainline",
            ]
            .contains(&kind)
        });
    kernel && !NOT.iter().any(|end| name.ends_with(end))
}

/// Any kernel, of other repositories too (`linux-cachyos`), its headers, or modules that are built for
/// it: whatever is called so and isn't known to be something else.
fn is_of_a_kernel(name: &str) -> bool {
    let other = name.contains("-firmware")
        || name.contains("-tools")
        || name.ends_with("-docs")
        || name.ends_with("-api-headers");
    name.ends_with("-dkms") || (name.starts_with("linux-") && !other)
}

/// The graphics drivers that are loaded with the kernel or with what runs all the time.
fn is_driver(name: &str) -> bool {
    name == "mesa" || name.starts_with("nvidia")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::{change, plain_config, removal, upgrade};

    #[test]
    fn a_name_is_nothing_but_a_name() {
        for good in [
            "vlc",
            "gtk4",
            "r8168-lts",
            "libsigc++",
            "java-runtime_1.8",
            "R",
            "a@b",
        ] {
            assert!(is_name(good), "{good}");
        }
        for bad in [
            "",
            "-Rdd",
            "--overwrite=*",
            ".hidden",
            "../vlc",
            "/tmp/evil.pkg.tar.zst",
            "extra/vlc",
            "https://example.com/x.pkg.tar.zst",
            "vlc>=3",
            "vlc nmap",
            "vlc\n",
            "vlc%s",
            "$(id)",
            "vl\u{441}",
        ] {
            assert!(!is_name(bad), "{bad:?}");
        }
        assert!(!is_name(&"a".repeat(129)));
    }

    #[test]
    fn it_is_known_what_skyarch_makes() {
        assert!(is_own("hyprland-skyarch") && is_own("skyarch-git") && !is_own("hyprland"));
    }

    #[test]
    fn names_are_checked_sorted_and_once_each() {
        let of = |names: &[&str]| -> Vec<String> { names.iter().map(|n| (*n).into()).collect() };
        assert_eq!(
            names(&of(&["vlc", "gimp", "vlc"])),
            Ok(of(&["gimp", "vlc"]))
        );
        assert!(names(&[]).is_err());
        assert!(names(&of(&["vlc", "-y"])).unwrap_err().contains("\"-y\""));
        assert!(names(&vec!["a".to_owned(); 41]).is_err());
        // A long text isn't said back whole.
        assert!(names(&["x ".repeat(5000)]).unwrap_err().len() < 100);
    }

    pub(crate) fn vlc() -> Plan {
        Plan {
            names: vec!["vlc".into()],
            changes: vec![
                change("vlc", "3.0-1", true),
                change("libdvbpsi", "1.3-3", false),
            ],
            download: 5_000_000,
            ..Plan::default()
        }
        .sorted()
    }

    #[test]
    fn the_same_plan_doesn_t_differ_whatever_its_order() {
        let mut other = vlc();
        other.changes.reverse();
        other.download = 0;
        assert_eq!(vlc().differs(&other.sorted()), None);
    }

    #[test]
    fn anything_else_differs() {
        let differs = |change: &dyn Fn(&mut Plan)| {
            let mut now = vlc();
            change(&mut now);
            vlc().differs(&now.sorted()).expect("it differs")
        };
        let why = differs(&|p| p.changes.push(change("spy", "1-1", false)));
        assert_eq!(why, "spy 1-1 would be installed now");
        let why = differs(&|p| p.changes[1].package.version = "3.1-1".into());
        assert_eq!(why, "vlc 3.1-1 would be installed now");
        // The same version, but other content.
        differs(&|p| p.changes[1].package.sha256 = "other".into());
        differs(&|p| p.changes[1].package.repo = "elsewhere".into());
        differs(&|p| p.changes[1].from = Some("2-1".into()));
        differs(&|p| p.names.push("x".into()));
        let why = differs(&|p| drop(p.changes.pop()));
        assert_eq!(why, "vlc 3.0-1 wouldn't be installed any more");
        let why = differs(&|p| p.removals.push(removal("mpv", None)));
        assert_eq!(why, "mpv would be removed now");
        differs(&|p| p.unsigned.push("extra".into()));
        differs(&|p| p.present.push("mpv".into()));
    }

    #[test]
    fn what_the_system_needs_is_not_removed() {
        let config = plain_config();
        let refused = |name: &str| {
            let plan = Plan {
                removals: vec![removal(name, Some("other"))],
                ..vlc()
            };
            plan.refused(&config)
        };
        for name in [
            "base",
            "linux",
            "linux-lts",
            "linux-zen",
            "hyprland",
            "hyprland-skyarch",
            "skyarch-git",
            "skyarch-config",
            "pacman",
            // From HoldPkg.
            "held-by-conf",
        ] {
            let why = refused(name).unwrap_or_else(|| panic!("{name}"));
            assert!(why.contains(&format!("remove {name}, for other")), "{why}");
        }
        for name in ["mpv", "linux-headers", "linux-lts-docs", "linuxconsole"] {
            assert_eq!(refused(name), None, "{name}");
        }
        assert_eq!(vlc().refused(&config), None);
    }

    #[test]
    fn a_restart_is_wanted_for_what_runs_all_the_time() {
        let mut plan = vlc();
        plan.changes = vec![
            upgrade("linux", "6.1-1", "6.2-1"),
            upgrade("linux-headers", "6.1-1", "6.2-1"),
            upgrade("nvidia-open", "1-1", "2-1"),
            upgrade("firefox", "1-1", "2-1"),
            upgrade("linux-cachyos", "6.1-1", "6.2-1"),
            upgrade("linux-cachyos-headers", "6.1-1", "6.2-1"),
            upgrade("linux-xanmod", "6.1-1", "6.2-1"),
            upgrade("v4l2loopback-dkms", "1-1", "2-1"),
            upgrade("linux-firmware", "1-1", "2-1"),
            upgrade("linux-firmware-whence", "1-1", "2-1"),
            upgrade("linux-api-headers", "6.1-1", "6.2-1"),
            upgrade("linux-docs", "6.1-1", "6.2-1"),
            upgrade("linux-tools-meta", "6.1-1", "6.2-1"),
            // New here: nothing of it runs yet.
            change("linux-lts", "6-1", true),
        ];
        assert_eq!(plan.wants_restart(), ["linux", "nvidia-open"]);
        let hooks = [
            "linux",
            "linux-headers",
            "nvidia-open",
            "linux-cachyos",
            "linux-cachyos-headers",
            "linux-xanmod",
            "v4l2loopback-dkms",
        ];
        assert_eq!(plan.wants_its_hooks(), hooks);
    }

    #[test]
    fn a_package_that_two_repositories_have_is_no_choice() {
        let choice = |others: &[&str]| Choice {
            needed: "jack".into(),
            taken: "pipewire-jack".into(),
            others: others.iter().map(|&other| other.into()).collect(),
        };
        let sorted = |choices: Vec<Choice>| {
            let plan = Plan {
                choices,
                ..Plan::default()
            };
            plan.sorted().choices
        };
        assert_eq!(sorted(vec![choice(&["pipewire-jack"])]), []);
        assert_eq!(
            sorted(vec![choice(&["jack2", "pipewire-jack", "jack2", "jack"])]),
            [choice(&["jack2", "jack"])]
        );
    }

    #[test]
    fn sizes_and_sources_are_summed_up() {
        let mut plan = vlc();
        assert_eq!(plan.grows(), 2000);
        plan.changes.push(upgrade("firefox", "1-1", "2-1"));
        plan.removals.push(removal("mpv", None));
        assert_eq!(plan.grows(), 2000 + 1000 - 900 - 500);
        plan.changes[0].size = u64::MAX;
        assert!(plan.grows() > 0);
        assert!(plan.others_repos().is_empty());
        plan.changes[0].package.repo = "skyarch".into();
        assert_eq!(plan.others_repos(), ["skyarch"]);
    }
}
