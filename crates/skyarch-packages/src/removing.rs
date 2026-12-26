//! What removing packages comes to: those that were asked for, and what only they needed.
//!
//! It is worked out here rather than by libalpm, which goes by dependencies alone. A package that
//! was installed because another needs it goes with that one, but not when something that stays
//! needs it or can use it, when it runs now, or when the system is made of it. What was asked for
//! goes only if none of that holds: nothing is taken away together with what needs it. libalpm
//! checks the outcome again.
//!
//! Dependencies are compared by their names, without versions: where that makes a difference, more
//! stays.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;

use crate::config::Config;
use crate::job::Failed;
use crate::plan::{Plan, Removal, is_fixed};

/// How many packages that need another are named.
const SHOWN: usize = 8;
/// What runs programs that are files of their own: then the first argument is the program.
const INTERPRETERS: [&str; 9] = [
    "python", "perl", "ruby", "node", "electron", "bash", "sh", "gjs", "java",
];

/// An installed package, with other packages by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub size: u64,
    /// It was installed for its own sake.
    pub wanted: bool,
    /// What it stands for besides its name.
    pub provides: Vec<String>,
    /// What it needs, and what it can use.
    pub needs: Vec<String>,
    pub uses: Vec<String>,
}

/// The packages that are installed.
pub trait Local {
    fn packages(&self) -> Vec<Installed>;

    /// The files of one, from the root down and without the first slash.
    fn files(&self, name: &str) -> Vec<String>;
}

/// What counts besides packages: files as [`Local::files`] has them.
#[derive(Debug, Clone, Default)]
pub struct Around {
    /// The programs that run now.
    pub running: BTreeSet<String>,
    /// The shells that users log in with.
    pub shells: BTreeSet<String>,
}

impl Around {
    pub fn here() -> Around {
        Around::read(Path::new("/proc"), Path::new("/etc/passwd"))
    }

    fn read(proc: &Path, users: &Path) -> Around {
        let processes = fs::read_dir(proc).into_iter().flatten().flatten();
        let running = processes
            .filter(|dir| dir.file_name().as_encoded_bytes()[0].is_ascii_digit())
            .flat_map(|dir| programs(&dir.path()))
            .collect();
        let users = fs::read_to_string(users).unwrap_or_default();
        let shells = users
            .lines()
            .filter_map(|line| line.split(':').nth(6))
            .filter_map(file)
            .collect();
        Around { running, shells }
    }
}

/// The program of a process, and the one it runs if it is an interpreter.
fn programs(process: &Path) -> Vec<String> {
    let Ok(exe) = fs::read_link(process.join("exe")) else {
        // One of the kernel's, or it has ended.
        return Vec::new();
    };
    let exe = exe.to_string_lossy();
    let exe = exe.trim_end_matches(" (deleted)");
    let name = exe.rsplit('/').next().unwrap_or(exe);
    let interprets = INTERPRETERS.iter().any(|i| {
        let version = |rest: &str| rest.chars().all(|c| c.is_ascii_digit() || c == '.');
        name.strip_prefix(i).is_some_and(version)
    });
    let line = match interprets {
        true => fs::read(process.join("cmdline")).unwrap_or_default(),
        false => Vec::new(),
    };
    let line = String::from_utf8_lossy(&line);
    let mut words = line.split('\0').skip(1);
    let script = words.find(|word| !word.starts_with('-'));
    [Some(exe), script]
        .into_iter()
        .flatten()
        .filter_map(file)
        .collect()
}

/// A path as packages have it: `/bin` and the like are links into `/usr` on Arch.
fn file(path: &str) -> Option<String> {
    let path = path.strip_prefix('/').filter(|path| !path.is_empty())?;
    let path = match path.split_once('/') {
        Some(("bin" | "sbin", rest)) => format!("usr/bin/{rest}"),
        Some(("lib" | "lib64", rest)) => format!("usr/lib/{rest}"),
        _ => match path.strip_prefix("usr/sbin/") {
            Some(rest) => format!("usr/bin/{rest}"),
            None => path.to_owned(),
        },
    };
    Some(path)
}

/// Why a package isn't taken away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stays {
    Fixed,
    Runs,
}

fn stays(name: &str, local: &dyn Local, around: &Around, config: &Config) -> Option<Stays> {
    if is_fixed(name) || config.holds(name) {
        return Some(Stays::Fixed);
    }
    let files = local.files(name);
    let kernel = |f: &String| f.starts_with("usr/lib/modules/") && f.ends_with("/vmlinuz");
    if files.iter().any(|f| kernel(f) || around.shells.contains(f)) {
        return Some(Stays::Fixed);
    }
    let runs = files.iter().any(|f| around.running.contains(f));
    runs.then_some(Stays::Runs)
}

/// What removing `names` comes to, if that can be done.
pub fn plan(
    names: &[String],
    local: &dyn Local,
    around: &Around,
    config: &Config,
) -> Result<Plan, Failed> {
    let packages = local.packages();
    let mut of: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, package) in packages.iter().enumerate() {
        for name in package.provides.iter().chain([&package.name]) {
            of.entry(name).or_default().push(at);
        }
    }
    // Who does what `needed` says: one of them is enough.
    let does = |needed: &String| of.get(needed.as_str()).map_or(&[][..], Vec::as_slice);

    let mut named = BTreeSet::new();
    for name in names {
        let at = packages.iter().position(|p| p.name == *name);
        named.insert(at.ok_or_else(|| Failed::changed(format!("{name} isn't installed")))?);
        match stays(name, local, around, config) {
            None => {}
            Some(Stays::Fixed) => {
                return Err(Failed::new(format!(
                    "{name} isn't removed here: this system needs it to start, to show itself or \
                     to be repaired"
                )));
            }
            Some(Stays::Runs) => {
                return Err(Failed::changed(format!(
                    "{name} is running: close it first"
                )));
            }
        }
    }
    let lost = |needed: &String, gone: &BTreeSet<usize>| {
        let does = does(needed);
        !does.is_empty() && does.iter().all(|at| gone.contains(at))
    };
    let left = |gone: &BTreeSet<usize>| {
        let gone = gone.clone();
        (0..packages.len()).filter(move |at| !gone.contains(at))
    };
    let need: Vec<&str> = left(&named)
        .filter(|at| packages[*at].needs.iter().any(|n| lost(n, &named)))
        .map(|at| packages[at].name.as_str())
        .collect();
    if !need.is_empty() {
        return Err(Failed::new(format!(
            "{} can't be removed, as other packages need it: {}",
            names.join(" and "),
            listed(&need)
        )));
    }

    // All that they needed, and what that needed, as far as nobody wanted it for itself.
    let mut going = named.clone();
    let mut looked = named.clone();
    let mut look: Vec<usize> = named.iter().copied().collect();
    while let Some(at) = look.pop() {
        for next in packages[at].needs.iter().flat_map(does) {
            if !looked.insert(*next) || packages[*next].wanted {
                continue;
            }
            if stays(&packages[*next].name, local, around, config).is_none() {
                going.insert(*next);
                look.push(*next);
            }
        }
    }
    // But not what something needs, or can use, that stays; nor what that needs in turn.
    let mut look: Vec<usize> = left(&going).collect();
    while let Some(at) = look.pop() {
        let package = &packages[at];
        for next in package.needs.iter().chain(&package.uses).flat_map(does) {
            if !named.contains(next) && going.remove(next) {
                look.push(*next);
            }
        }
    }
    let uses = left(&going)
        .filter(|at| packages[*at].uses.iter().any(|n| lost(n, &going)))
        .map(|at| packages[at].name.clone())
        .collect();
    let removals = going.iter().map(|at| Removal {
        name: packages[*at].name.clone(),
        version: packages[*at].version.clone(),
        by: None,
        size: packages[*at].size,
    });
    Ok(Plan {
        remove: true,
        names: names.to_vec(),
        removals: removals.collect(),
        uses,
        ..Plan::default()
    })
}

fn listed(names: &[&str]) -> String {
    let shown = names.iter().take(SHOWN).copied().collect::<Vec<_>>();
    match names.len().saturating_sub(SHOWN) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::testing::{Folder, plain_config};

    /// Packages by hand; what one has in `usr/bin` is called like it.
    #[derive(Debug, Clone, Default)]
    pub(crate) struct Has(pub Vec<Installed>);

    impl Local for Has {
        fn packages(&self) -> Vec<Installed> {
            self.0.clone()
        }

        fn files(&self, name: &str) -> Vec<String> {
            match name {
                "my-kernel" => vec!["usr/lib/modules/7.0-my/vmlinuz".into()],
                _ => vec!["usr/bin/".into(), format!("usr/bin/{name}")],
            }
        }
    }

    fn words(of: &str) -> Vec<String> {
        of.split_whitespace().map(str::to_owned).collect()
    }

    /// One that is `wanted` for itself or not, with what it needs and can use.
    fn has(name: &str, wanted: bool, needs: &str, uses: &str) -> Installed {
        Installed {
            name: name.into(),
            version: "1-1".into(),
            size: 100,
            wanted,
            provides: Vec::new(),
            needs: words(needs),
            uses: words(uses),
        }
    }

    pub(crate) fn krita() -> Has {
        Has(vec![
            has("base", true, "glibc", ""),
            has("glibc", false, "", ""),
            has(
                "krita",
                true,
                "glibc quazip exiv2 kio jpeg opencolorio",
                "ffmpeg",
            ),
            has("quazip", false, "qt zlib-ng", ""),
            has("zlib-ng", false, "glibc", ""),
            has("qt", false, "glibc", ""),
            has("exiv2", false, "glibc", ""),
            has("jpeg-turbo", false, "", ""),
            has("kio", false, "kservice", ""),
            // Each needs the other.
            has("kservice", false, "kio", ""),
            has("opencolorio", true, "", ""),
            has("ffmpeg", false, "", ""),
            has("gwenview", true, "qt", "krita exiv2"),
        ])
    }

    fn gone(names: &str, local: &Has, around: &Around) -> Result<Vec<String>, Failed> {
        let plan = plan(&words(names), local, around, &plain_config())?;
        assert!(plan.remove && plan.changes.is_empty());
        Ok(plan.removals.into_iter().map(|r| r.name).collect())
    }

    fn runs(name: &str) -> Around {
        Around {
            running: [format!("usr/bin/{name}")].into(),
            ..Around::default()
        }
    }

    #[test]
    fn with_an_app_goes_what_only_it_needed() {
        let mut local = krita();
        local.0[7].provides = words("jpeg");
        let around = Around::default();
        // Not qt, which gwenview needs, nor exiv2, which it can use, nor what was wanted for
        // itself; and ffmpeg, which krita could use, isn't its to take.
        assert_eq!(
            gone("krita", &local, &around).unwrap(),
            [
                "krita",
                "quazip",
                "zlib-ng",
                "jpeg-turbo",
                "kio",
                "kservice"
            ]
        );
        let plan = plan(&words("krita"), &local, &around, &plain_config()).unwrap();
        assert_eq!(plan.uses, ["gwenview"]);
        assert_eq!(plan.grows(), -600);
        // Something else needs one of them.
        local.0.push(has("dolphin", true, "kservice", ""));
        assert_eq!(
            gone("krita", &local, &around).unwrap(),
            ["krita", "quazip", "zlib-ng", "jpeg-turbo"]
        );
    }

    #[test]
    fn what_others_need_isnt_removed_nor_are_they() {
        let why = gone("qt", &krita(), &Around::default()).unwrap_err().why;
        assert!(why.ends_with("need it: quazip, gwenview"), "{why}");
        let why = gone("firefox", &krita(), &Around::default()).unwrap_err();
        assert!(why.changed && why.why.contains("isn't installed"));
        // Another does the same: then it isn't needed.
        let mut local = krita();
        let mut other = has("qt-other", true, "", "");
        other.provides = words("qt");
        local.0.push(other);
        assert_eq!(gone("qt", &local, &Around::default()).unwrap(), ["qt"]);
    }

    #[test]
    fn what_the_system_is_made_of_stays() {
        let mut local = krita();
        local.0.push(has("my-kernel", true, "", ""));
        local.0.push(has("zsh", true, "", ""));
        local.0.push(has("held-by-conf", true, "", ""));
        let around = Around {
            shells: ["usr/bin/zsh".to_owned()].into(),
            ..Around::default()
        };
        for name in ["base", "my-kernel", "zsh", "held-by-conf"] {
            let why = gone(name, &local, &around).unwrap_err().why;
            assert!(why.contains("isn't removed here"), "{name}: {why}");
        }
        // One that only the app needed stays too, with what it needs, and the app goes.
        local.0[3].name = "grub".into();
        local.0[2].needs = words("grub");
        assert_eq!(gone("krita", &local, &around).unwrap(), ["krita"]);
    }

    #[test]
    fn nothing_that_runs_is_removed() {
        let why = gone("krita", &krita(), &runs("krita")).unwrap_err();
        assert!(why.changed && why.why == "krita is running: close it first");
        assert!(
            !gone("krita", &krita(), &runs("quazip"))
                .unwrap()
                .iter()
                .any(|name| name == "quazip" || name == "zlib-ng")
        );
    }

    #[test]
    fn running_programs_and_shells_are_found() {
        let folder = Folder::new();
        let process = |pid: &str, exe: &str, line: &str| {
            folder.write(&format!("proc/{pid}/cmdline"), line);
            symlink(exe, folder.path().join(format!("proc/{pid}/exe"))).unwrap();
        };
        process("7", "/usr/bin/krita (deleted)", "krita\0/usr/bin/other\0");
        process("8", "/usr/bin/python3.14", "python\0-I\0/usr/bin/meld\0x\0");
        process("9", "/usr/bin/pythonic", "pythonic\0/usr/bin/other\0");
        folder.write("proc/meminfo", "");
        fs::create_dir_all(folder.path().join("proc/10")).unwrap();
        let users = "root:x:0:0::/root:/bin/bash\nsky:x:1000:1000::/home/sky:/usr/bin/zsh\nbad\n";
        let users = folder.write("passwd", users);
        let around = Around::read(&folder.path().join("proc"), &users);
        let all = |of: &BTreeSet<String>| of.iter().cloned().collect::<Vec<_>>().join(" ");
        assert_eq!(
            all(&around.running),
            "usr/bin/krita usr/bin/meld usr/bin/python3.14 usr/bin/pythonic"
        );
        assert_eq!(all(&around.shells), "usr/bin/bash usr/bin/zsh");
    }
}
