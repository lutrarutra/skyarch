//! `cargo xtask iso`: builds skyarch's packages from the last commit, a pacman repository of them,
//! and the live medium with it. Needs an Arch machine with archiso, and no root: mkarchiso
//! works in user namespaces. See docs/installing.md.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{Result, run, workspace_root};

pub const USAGE: &str = "  iso [--packages <dir>] [--profile-only]
                     build the live medium from the last commit (needs Arch and archiso, no root)
                       --packages      take skyarch's packages from there as they are; what isn't there is built
                       --profile-only  stop before mkarchiso, with everything it reads in place";

/// Where the medium is built, unless SKYARCH_ISO_DIR says otherwise. Not in a home folder:
/// packages record the folder they were built in (.BUILDINFO).
const BUILD_DIR: &str = "/var/tmp/skyarch-iso";

/// The repository's name in iso/pacman.conf and on the medium.
const REPO: &str = "skyarch-medium";

const HYPRLAND: &str = "hyprland-skyarch";

/// In the order they are built. hyprland-skyarch comes first, since it takes longest to fail.
const PACKAGES: [&str; 6] = [
    HYPRLAND,
    "skyarch-git",
    "skyarch-desktop",
    "skyarch-plymouth",
    "skyarch-nvidia",
    "skyarch-installer",
];

/// The key of the public repository, which skyarch-desktop needs once there is one.
const KEYRING: &str = "skyarch-keyring";

struct Options {
    packages: Option<PathBuf>,
    profile_only: bool,
}

fn options(args: &[String]) -> Result<Options> {
    let mut options = Options {
        packages: None,
        profile_only: false,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--packages" => {
                let dir = args.next().ok_or("--packages needs a folder")?;
                options.packages = Some(dir.into());
            }
            "--profile-only" => options.profile_only = true,
            other => return Err(format!("iso doesn't know {other:?}\n\n{USAGE}")),
        }
    }
    Ok(options)
}

pub fn iso(args: &[String]) -> Result {
    let options = options(args)?;
    built_on(std::env::consts::ARCH)?;
    let mut tools = vec!["makepkg", "repo-add", "bsdtar", "git"];
    if !options.profile_only {
        tools.push("mkarchiso");
    }
    let missing: Vec<&str> = tools.into_iter().filter(|tool| !installed(tool)).collect();
    if !missing.is_empty() {
        return Err(format!(
            "{} not found: this needs an Arch Linux machine with base-devel, git and archiso \
             (docs/installing.md)",
            missing.join(", ")
        ));
    }
    let root = workspace_root();
    if !git_output(&root, &["status", "--porcelain"])?.is_empty() {
        eprintln!("xtask: there are changes that aren't committed: they won't be on the medium");
    }

    let dir = std::env::var_os("SKYARCH_ISO_DIR").map_or_else(|| BUILD_DIR.into(), PathBuf::from);
    own_folder(&dir)?;
    let repo = dir.join("repo");
    for folder in ["repo", "build", "cache", "out"] {
        make_dir(&dir.join(folder))?;
    }
    // Everything comes from this one, also if something is committed or checked out meanwhile.
    let commit = git_output(&root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let commit = commit.trim();
    build_packages(&root, commit, &dir, options.packages.as_deref())?;
    add_to_repository(&repo)?;

    let profile = dir.join("profile");
    remove(&profile)?;
    make_dir(&profile)?;
    extract_profile(&root, commit, &profile)?;
    fill_in(&profile, &dir, &repo)?;
    if takes_tested(&repo)? {
        let conf = profile.join("airootfs/etc/pacman.conf");
        let all = fs::read_to_string(&conf).map_err(|e| format!("{}: {e}", conf.display()))?;
        write(&conf, without_archs(&all)?.as_bytes())?;
    }
    check_leftovers(&profile, &repo)?;
    if options.profile_only {
        eprintln!("xtask: the profile is in {}", profile.display());
        return Ok(());
    }

    let work = dir.join("work");
    if work.exists() {
        // Left by a build that failed. Its files belong to the user ids of mkarchiso's namespace,
        // so they are deleted in one like it.
        run(Command::new("unshare")
            .args(["--map-auto", "--map-root-user", "rm", "-rf", "--"])
            .arg(&work))?;
    }
    run(Command::new("mkarchiso")
        .args(["-v", "-r", "-w"])
        .arg(&work)
        .arg("-o")
        .arg(dir.join("out"))
        .arg(&profile))?;
    eprintln!("xtask: the medium is in {}", dir.join("out").display());
    Ok(())
}

/// Whether the medium can be built on this processor: it is for the one it's built on, and there is
/// a list of packages for x86_64 only.
fn built_on(arch: &str) -> Result {
    if arch == "x86_64" {
        return Ok(());
    }
    Err(format!(
        "the medium is for x86_64 PCs only, and has to be built on one (this is {arch}). Apple Silicon \
         Macs don't start from it: see docs/reports/apple-silicon.md, Installing"
    ))
}

fn installed(tool: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(tool).is_file()))
}

/// The build folder, for this user only: it is in a folder anyone can write to.
fn own_folder(dir: &Path) -> Result {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    }
    let failed = |e: std::io::Error| format!("{}: {e}", dir.display());
    let is = fs::symlink_metadata(dir).map_err(failed)?;
    let me = fs::metadata("/proc/self").map_err(failed)?.uid();
    if !is.is_dir() || is.uid() != me || is.mode() & 0o022 != 0 {
        return Err(format!(
            "{} has to be a folder that is yours and that nobody else can write to",
            dir.display()
        ));
    }
    Ok(())
}

fn build_packages(root: &Path, commit: &str, dir: &Path, ready: Option<&Path>) -> Result {
    let repo = dir.join("repo");
    let ready: Vec<PathBuf> = match ready {
        // It is emptied below.
        Some(ready) if ready.canonicalize().ok() == repo.canonicalize().ok() => {
            return Err("--packages needs another folder than the one built into".into());
        }
        Some(ready) => files(ready)?
            .into_iter()
            .filter(|p| is_package(p))
            .collect(),
        None => Vec::new(),
    };
    let mut recipes = PACKAGES.to_vec();
    let key = format!("{commit}:packaging/arch/{KEYRING}/skyarch.gpg");
    if git_bytes(root, &["cat-file", "-e", &key]).is_ok() {
        recipes.push(KEYRING);
    }
    // Which are there with all that their recipe makes, and so aren't built.
    let mut taken = Vec::new();
    for recipe in &recipes {
        let pkgbuild = format!("{commit}:packaging/arch/{recipe}/PKGBUILD");
        let pkgbuild = git_output(root, &["show", &pkgbuild])?;
        if let Some(packages) = all_of(&makes(&pkgbuild), &ready)? {
            taken.push((*recipe, packages));
        }
    }
    let has_hyprland = taken.iter().any(|(recipe, _)| *recipe == HYPRLAND);
    // skyarch's own are built every time; Hyprland takes long and changes rarely, so it is kept until
    // its recipe changes: a patch too, which doesn't change the package's name.
    let recipe = git_output(
        root,
        &[
            "rev-parse",
            "--verify",
            &format!("{commit}:packaging/arch/{HYPRLAND}"),
        ],
    )?;
    let built_from = dir.join("build").join(format!("{HYPRLAND}.recipe"));
    let keep = !has_hyprland && is_built(&repo, &built_from, &recipe)?;
    for package in files(&repo)? {
        if !(keep && is_hyprland(&package)) {
            remove(&package)?;
        }
    }
    if !keep {
        remove(&built_from)?;
    }
    for package in taken.iter().flat_map(|(_, packages)| packages) {
        eprintln!("xtask: taking {} as it is", name(package));
        copy(package, &repo.join(name(package)))?;
    }
    for package in recipes {
        if package == HYPRLAND && keep || taken.iter().any(|(recipe, _)| *recipe == package) {
            continue;
        }
        let build = dir.join("build").join(package);
        make_dir(&build)?;
        let recipe_dir = format!("{commit}:packaging/arch/{package}");
        for file in git_output(root, &["ls-tree", "--name-only", &recipe_dir])?.lines() {
            let content = git_bytes(root, &["show", &format!("{recipe_dir}/{file}")])?;
            write(&build.join(file), &content)?;
        }
        eprintln!("xtask: building {package}");
        run(Command::new("makepkg")
            .args(["--cleanbuild", "--clean", "--force"])
            // Its driver needn't be on this computer to put two scripts into a package.
            .args((package == "skyarch-nvidia").then_some("--nodeps"))
            .current_dir(&build)
            .env("SKYARCH_GIT", root)
            .env("SKYARCH_COMMIT", commit)
            .env("PKGDEST", &repo)
            .env("SRCDEST", &build)
            .env("BUILDDIR", &build)
            // Not the name in the builder's makepkg.conf: it goes into every package.
            .env("PACKAGER", "skyarch <https://skyarch.ai>"))?;
        if package == HYPRLAND {
            write(&built_from, recipe.as_bytes())?;
        }
    }
    Ok(())
}

/// The packages a PKGBUILD makes, as it says on one line.
fn makes(pkgbuild: &str) -> Vec<&str> {
    pkgbuild
        .lines()
        .find_map(|line| line.strip_prefix("pkgname="))
        .map(|names| names.trim_matches(['(', ')']).split_whitespace().collect())
        .unwrap_or_default()
}

/// The files of the packages with these names, if each is there; more than one of a name is a mistake.
fn all_of(names: &[&str], files: &[PathBuf]) -> Result<Option<Vec<PathBuf>>> {
    let mut found = Vec::new();
    for wanted in names {
        // NAME-VERSION-NUMBER-ARCHITECTURE.pkg.tar.zst
        let mut of = files
            .iter()
            .filter(|file| name(file).rsplitn(4, '-').nth(3) == Some(wanted));
        let Some(one) = of.next() else {
            return Ok(None);
        };
        if of.next().is_some() {
            return Err(format!("there are several packages of {wanted}: which?"));
        }
        found.push(one.clone());
    }
    Ok((!found.is_empty()).then_some(found))
}

fn is_hyprland(file: &Path) -> bool {
    name(file).starts_with("hyprland-skyarch-") && is_package(file)
}

/// Whether Hyprland's package is there and was built from this recipe (the id git has for the folder).
fn is_built(repo: &Path, built_from: &Path, recipe: &str) -> Result<bool> {
    let same = fs::read_to_string(built_from).is_ok_and(|built| built == recipe);
    Ok(same && files(repo)?.iter().any(|file| is_hyprland(file)))
}

/// Makes the repository's database, new each time.
fn add_to_repository(repo: &Path) -> Result {
    let mut packages = Vec::new();
    for file in files(repo)? {
        let is = name(&file);
        if is.starts_with(REPO) || is.contains("-debug-") {
            remove(&file)?;
        } else if is_package(&file) {
            packages.push(file);
        }
    }
    run(Command::new("repo-add")
        .arg(repo.join(format!("{REPO}.db.tar.gz")))
        .args(packages))
}

fn extract_profile(root: &Path, commit: &str, to: &Path) -> Result {
    let mut git = Command::new("git")
        .args(["archive", "--format=tar"])
        .arg(format!("{commit}:iso"))
        .current_dir(root)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start git: {e}"))?;
    let archive = git.stdout.take().ok_or("git has no stdout")?;
    run(Command::new("bsdtar")
        .args(["-xf", "-", "-C"])
        .arg(to)
        .stdin(archive))?;
    match git.wait() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("git archive: {status}")),
        Err(e) => Err(format!("git archive: {e}")),
    }
}

/// Puts the build folder into pacman.conf and the repository onto the medium.
fn fill_in(profile: &Path, dir: &Path, repo: &Path) -> Result {
    let path = profile.join("pacman.conf");
    let conf = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let dir = dir.to_str().ok_or("the build folder's name isn't UTF-8")?;
    write(&path, conf.replace("@BUILD@", dir).as_bytes())?;

    let medium = profile.join("airootfs/usr/share").join(REPO).join("repo");
    fs::create_dir_all(&medium).map_err(|e| format!("{}: {e}", medium.display()))?;
    for file in files(repo)? {
        let to = medium.join(name(&file));
        match fs::read_link(&file) {
            Ok(target) => symlink(target, &to).map_err(|e| format!("{}: {e}", to.display()))?,
            Err(_) => copy(&file, &to)?,
        }
    }
    Ok(())
}

/// Whether skyarch-config among these packages has pacman take all of Arch from the list that skyarch was tried with.
fn takes_tested(repo: &Path) -> Result<bool> {
    let all = files(repo)?;
    let config = all
        .iter()
        .find(|file| is_package(file) && name(file).starts_with("skyarch-config-"))
        .ok_or("there is no skyarch-config among the packages")?;
    let said = Command::new("bsdtar")
        .arg("-xOf")
        .arg(config)
        .arg("etc/pacman.d/skyarch.conf")
        .output()
        .map_err(|e| format!("could not start bsdtar: {e}"))?;
    if !said.status.success() {
        return Err(format!("{}: no skyarch.conf in it", config.display()));
    }
    Ok(String::from_utf8_lossy(&said.stdout)
        .lines()
        .any(|line| line == "[tested]"))
}

/// The medium's `pacman.conf`, which installed systems get, without Arch's own lists. Beside the tested one pacman would take
/// from them what that hasn't yet, and with it libraries that nobody tried (docs/arch-copy.md).
fn without_archs(conf: &str) -> Result<String> {
    let (ours, archs) = conf
        .split_once("\n[core]\n")
        .ok_or("the medium's pacman.conf has no [core]")?;
    // What comes there later isn't to go unnoticed.
    let mut others = archs.lines().filter(|line| line.starts_with('['));
    match others.find(|line| *line != "[extra]") {
        None => Ok(format!("{}\n", ours.trim_end())),
        Some(other) => Err(format!("{other} in the medium's pacman.conf isn't Arch's")),
    }
}

/// Files that never belong on a medium, by name.
fn is_leftover(name: &str) -> bool {
    const NAMES: [&str; 12] = [
        ".env",
        ".git",
        ".claude",
        ".ssh",
        ".gnupg",
        ".netrc",
        ".bash_history",
        ".zsh_history",
        "authorized_keys",
        "known_hosts",
        "credentials",
        "credentials.json",
    ];
    let private_key = (name.starts_with("id_") && !name.contains('.'))
        || name.ends_with(".key")
        || name.ends_with(".kdbx");
    NAMES.contains(&name) || name.starts_with(".env.") || private_key
}

/// Refuses to go on with something private in the profile or in our packages: a file by its name,
/// or the builder's home folder inside one.
fn check_leftovers(profile: &Path, repo: &Path) -> Result {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut found = Vec::new();
    let mut folders = vec![profile.to_owned()];
    while let Some(folder) = folders.pop() {
        for path in files(&folder)? {
            if is_leftover(&name(&path)) {
                found.push(path.display().to_string());
            }
            if path.is_dir() && !path.is_symlink() {
                folders.push(path);
            }
        }
    }
    for package in files(repo)?.iter().filter(|p| is_package(p)) {
        let list = Command::new("bsdtar")
            .arg("-tf")
            .arg(package)
            .output()
            .map_err(|e| format!("could not start bsdtar: {e}"))?;
        for file in String::from_utf8_lossy(&list.stdout).lines() {
            if file.trim_end_matches('/').split('/').any(is_leftover) {
                found.push(format!("{}: {file}", name(package)));
            }
        }
        // Hyprland's build is upstream's own; ours are told to leave the folders out.
        if home.len() > 1 && contents_have(package, home.as_bytes())? {
            found.push(format!("{}: names {home}", name(package)));
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    Err(format!(
        "this doesn't belong on the medium:\n  {}",
        found.join("\n  ")
    ))
}

fn contents_have(package: &Path, what: &[u8]) -> Result<bool> {
    let mut tar = Command::new("bsdtar")
        .arg("-xOf")
        .arg(package)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start bsdtar: {e}"))?;
    let mut output = tar.stdout.take().ok_or("bsdtar has no stdout")?;
    let found = stream_has(&mut output, what);
    // It may still be writing when something was found.
    drop(output);
    let status = tar.wait().map_err(|e| format!("bsdtar: {e}"))?;
    match found {
        Ok(true) => Ok(true),
        Ok(false) if status.success() => Ok(false),
        Ok(false) => Err(format!("bsdtar: {status}")),
        Err(e) => Err(format!("{}: {e}", package.display())),
    }
}

fn stream_has(stream: &mut impl Read, what: &[u8]) -> std::io::Result<bool> {
    let mut window = Vec::new();
    let mut part = vec![0; 1 << 20];
    loop {
        let n = stream.read(&mut part)?;
        if n == 0 {
            return Ok(false);
        }
        window.extend_from_slice(&part[..n]);
        if window.windows(what.len()).any(|bytes| bytes == what) {
            return Ok(true);
        }
        // Keep what could be the beginning of it.
        let keep = window.len().min(what.len() - 1);
        window.drain(..window.len() - keep);
    }
}

fn is_package(path: &Path) -> bool {
    name(path).contains(".pkg.tar") && !name(path).ends_with(".sig")
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let failed = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).map_err(failed)? {
        files.push(entry.map_err(failed)?.path());
    }
    files.sort();
    Ok(files)
}

fn make_dir(dir: &Path) -> Result {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

fn remove(path: &Path) -> Result {
    let result = if path.is_dir() && !path.is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {e}", path.display()))
        }
        _ => Ok(()),
    }
}

fn write(path: &Path, content: &[u8]) -> Result {
    fs::write(path, content).map_err(|e| format!("{}: {e}", path.display()))
}

fn copy(from: &Path, to: &Path) -> Result {
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", from.display()))
}

fn git_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("could not start git: {e}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git {}: {}", args.join(" "), error.trim()));
    }
    Ok(output.stdout)
}

fn git_output(root: &Path, args: &[&str]) -> Result<String> {
    String::from_utf8(git_bytes(root, args)?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str) -> String {
        fs::read_to_string(workspace_root().join(path)).unwrap()
    }

    /// Every file of the profile, relative to it.
    fn profile() -> Vec<PathBuf> {
        let root = workspace_root().join("iso");
        let mut found = Vec::new();
        let mut folders = vec![root.clone()];
        while let Some(folder) = folders.pop() {
            for path in files(&folder).unwrap() {
                if path.is_dir() && !path.is_symlink() {
                    folders.push(path);
                } else {
                    found.push(path.strip_prefix(&root).unwrap().to_owned());
                }
            }
        }
        found
    }

    #[test]
    fn a_medium_is_built_where_there_is_a_list_for_it() {
        for arch in ["x86_64", "aarch64"] {
            let list = workspace_root().join(format!("iso/packages.{arch}"));
            assert_eq!(built_on(arch).is_ok(), list.is_file(), "{arch}");
        }
    }

    #[test]
    fn nothing_private_is_in_the_profile() {
        for file in profile() {
            assert!(
                !file.iter().any(|part| is_leftover(&part.to_string_lossy())),
                "{}",
                file.display()
            );
        }
        for name in [
            ".env",
            ".env.local",
            "id_ed25519",
            "server.key",
            "authorized_keys",
        ] {
            assert!(is_leftover(name), "{name}");
        }
        for name in [
            "id_ed25519.pub",
            "environment",
            "keyboard",
            ".github",
            "greetd",
        ] {
            assert!(!is_leftover(name), "{name}");
        }
    }

    /// Arch's trademark policy: we are based on it, not called it.
    #[test]
    fn the_medium_isnt_called_arch_linux() {
        for file in profile() {
            let path = workspace_root().join("iso").join(&file);
            if path.is_symlink() {
                continue;
            }
            for line in fs::read_to_string(&path).unwrap().lines() {
                let shown = !line.trim_start().starts_with('#');
                assert!(
                    !shown
                        || !line
                            .replace("based on Arch Linux", "")
                            .contains("Arch Linux"),
                    "{}: {line}",
                    file.display()
                );
            }
        }
        assert!(read("config/os-release").contains("based on Arch Linux"));
    }

    #[test]
    fn our_packages_on_the_medium_are_ones_we_build() {
        let recipes = PACKAGES.map(|package| read(&format!("packaging/arch/{package}/PKGBUILD")));
        let built = |package: &str| {
            recipes
                .iter()
                .any(|recipe| makes(recipe).contains(&package))
        };
        let list = read("iso/packages.x86_64");
        let ours: Vec<&str> = list.lines().filter(|p| p.contains("skyarch")).collect();
        let ours: Vec<&str> = ours.into_iter().filter(|p| !p.starts_with('#')).collect();
        assert!(ours.contains(&"skyarch-desktop") && ours.contains(&"skyarch-installer"));
        for package in ours {
            assert!(built(package), "{package}");
        }
    }

    /// makepkg keeps its clone of the repository, whose HEAD stays where it was: without the commit it
    /// could build another branch than the one the recipe is from.
    #[test]
    fn packages_are_built_from_the_commit_that_was_read() {
        for package in PACKAGES.iter().filter(|p| **p != HYPRLAND) {
            let source = |commit: Option<&str>| {
                let mut bash = Command::new("bash");
                bash.args(["-c", r#"source "$0" && echo "${source[0]}""#])
                    .arg(workspace_root().join(format!("packaging/arch/{package}/PKGBUILD")))
                    .env("SKYARCH_GIT", "/src/skyarch")
                    .env_remove("SKYARCH_COMMIT");
                if let Some(commit) = commit {
                    bash.env("SKYARCH_COMMIT", commit);
                }
                String::from_utf8(bash.output().unwrap().stdout).unwrap()
            };
            let clone = "skyarch::git+file:///src/skyarch";
            assert_eq!(source(None), format!("{clone}\n"), "{package}");
            assert_eq!(source(Some("abc")), format!("{clone}#commit=abc\n"));
        }
    }

    #[test]
    fn a_recipe_isnt_built_where_all_of_its_packages_are_there() {
        let recipe = read("packaging/arch/skyarch-desktop/PKGBUILD");
        let names = makes(&recipe);
        assert_eq!(
            names,
            ["skyarch-config", "skyarch-desktop", "skyarch-hw-vmware"]
        );
        let there = |names: &[&str]| -> Vec<PathBuf> {
            let file =
                |name: &&str| format!("/there/{name}-0.0.1.r1506.g0123abc-1-any.pkg.tar.zst");
            names.iter().map(file).map(PathBuf::from).collect()
        };
        let mut files = there(&["skyarch-config", "skyarch-desktop", "skyarch-git"]);
        assert_eq!(all_of(&names, &files), Ok(None));
        files.extend(there(&["skyarch-hw-vmware"]));
        assert_eq!(all_of(&names, &files).unwrap().unwrap().len(), 3);
        files.extend(there(&["skyarch-desktop"]));
        assert!(all_of(&names, &files).is_err());
        assert_eq!(all_of(&[], &files), Ok(None), "a recipe that isn't read");
    }

    #[test]
    fn hyprland_is_built_again_when_its_recipe_changed() {
        let dir = std::env::temp_dir().join(format!("skyarch-iso-{}", std::process::id()));
        let repo = dir.join("repo");
        make_dir(&repo).unwrap();
        let record = dir.join("recipe");
        let built = |recipe: &str| is_built(&repo, &record, recipe).unwrap();
        assert!(!built("one"));
        write(&record, b"one").unwrap();
        assert!(!built("one"), "the package was deleted");
        let package = "hyprland-skyarch-0.57.0-1-x86_64.pkg.tar.zst";
        write(&repo.join(package), b"").unwrap();
        assert!(built("one"));
        assert!(!built("two"), "a patch changed, but not pkgrel");
        remove(&record).unwrap();
        assert!(!built("one"), "it came from somewhere else");
        remove(&dir).unwrap();
    }

    /// Files moved from skyarch-git to skyarch-config, so an older skyarch-git doesn't do.
    #[test]
    fn the_defaults_need_programs_of_their_own_version() {
        let provides = r#"provides=("skyarch=$pkgver")"#;
        assert!(read("packaging/arch/skyarch-git/PKGBUILD").contains(provides));
        let depends = r#"depends=("skyarch>=$pkgver" "#;
        assert!(read("packaging/arch/skyarch-desktop/PKGBUILD").contains(depends));
    }

    /// The repository has the same name when the medium is built and when it installs, and an
    /// installed system never keeps the medium's.
    #[test]
    fn the_repository_is_found_on_the_medium_only() {
        let section = format!("[{REPO}]");
        assert!(read("iso/pacman.conf").contains(&section));
        let medium = read(&format!("iso/airootfs/etc/pacman.d/{REPO}.conf"));
        assert!(medium.contains(&section));
        assert!(medium.contains(&format!("file:///usr/share/{REPO}/repo")));
        let copied = read("iso/airootfs/etc/pacman.conf");
        assert!(!copied.contains(&section));
        let include = copied
            .find("Include = /etc/pacman.d/skyarch*.conf")
            .unwrap();
        assert!(
            include < copied.find("\n[core]").unwrap(),
            "ours come first"
        );
    }

    /// An installed system takes Arch from one list: the tested one, once skyarch-config says so.
    #[test]
    fn beside_the_tested_list_there_is_no_other() {
        let copied = read("iso/airootfs/etc/pacman.conf");
        let alone = without_archs(&copied).unwrap();
        assert!(copied.starts_with(alone.trim_end()));
        let sections: Vec<&str> = alone.lines().filter(|l| l.starts_with('[')).collect();
        assert_eq!(sections, ["[options]"]);
        let last = alone.lines().last().unwrap();
        assert_eq!(last, "Include = /etc/pacman.d/skyarch*.conf");
        assert!(without_archs(&alone).is_err());
        assert!(without_archs(&format!("{copied}\n[other]\n")).is_err());
    }

    /// Its user has no password, so a lock screen there would never open again.
    #[test]
    fn nothing_locks_the_medium() {
        for unit in ["skyarch-idle.service", "skyarch-lock.service"] {
            let masked = workspace_root()
                .join("iso/airootfs/etc/systemd/user")
                .join(unit);
            assert_eq!(fs::read_link(masked).unwrap(), Path::new("/dev/null"));
        }
    }

    #[test]
    fn a_name_is_found_across_reads() {
        struct Slowly<'a>(&'a [u8]);
        impl Read for Slowly<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.len().min(3);
                buffer[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let has = |text: &str| stream_has(&mut Slowly(text.as_bytes()), b"/home/ada").unwrap();
        assert!(has("at /home/ada/src"));
        assert!(has("/home/ada"));
        assert!(!has("/home/ad /home/bob"));
        assert!(!has(""));
    }
}
