//! Programs that the person may have installed for themselves, and that skyarch has a copy of too: the developer
//! agents (docs/architecture.md, "The agents in the person's terminal").
//!
//! skyarch's folder for them ([`shared`]) comes last in `PATH`, so the shell takes the person's own by itself.
//! What isn't started by a shell asks here, where each one looks in the same places: `PATH`, whatever the order, and
//! then the folders that the makers' installers use, which a session's `PATH` often lacks.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Below the home folder: where the makers' installers and the package managers of languages put programs.
const USUAL: &[&str] = &[
    ".local/bin",
    ".opencode/bin",
    ".claude/local",
    ".bun/bin",
    ".npm-global/bin",
    ".local/share/pnpm",
    ".volta/bin",
    ".local/share/mise/shims",
];
/// nvm has a folder for each version of Node.
const NVM: &str = ".nvm/versions/node";

/// skyarch's folder in `PATH`: `$XDG_DATA_HOME/skyarch/bin`.
pub fn shared() -> Option<PathBuf> {
    Some(data()?.join("skyarch/bin"))
}

fn data() -> Option<PathBuf> {
    let absolute = |name: &str| {
        let path = env::var_os(name).map(PathBuf::from);
        path.filter(|path| path.is_absolute())
    };
    absolute("XDG_DATA_HOME").or_else(|| Some(absolute("HOME")?.join(".local/share")))
}

/// Where the person has the program `name` of their own, if they do.
pub fn persons(name: &str) -> Option<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from);
    persons_in(
        name,
        &env::var_os("PATH").unwrap_or_default(),
        home.as_deref(),
        data().map(|data| data.join("skyarch")).as_deref(),
    )
}

/// The same with that `PATH`, that home, and all that is skyarch's below `skyarchs`.
pub fn persons_in(
    name: &str,
    path: &OsStr,
    home: Option<&Path>,
    skyarchs: Option<&Path>,
) -> Option<PathBuf> {
    let mut folders: Vec<PathBuf> = env::split_paths(path).filter(|f| f.is_absolute()).collect();
    if let Some(home) = home {
        folders.extend(USUAL.iter().map(|folder| home.join(folder)));
        let nodes = fs::read_dir(home.join(NVM)).into_iter().flatten().flatten();
        let mut nodes: Vec<PathBuf> = nodes.map(|node| node.path().join("bin")).collect();
        // The newest first, as far as names tell.
        nodes.sort();
        folders.extend(nodes.into_iter().rev());
    }
    let skyarchs = skyarchs.map(|dir| fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned()));
    folders
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|program| {
            // A link of theirs to skyarch's copy is skyarch's copy.
            let really = fs::canonicalize(program);
            is_program(program)
                && really.is_ok_and(|at| skyarchs.as_ref().is_none_or(|dir| !at.starts_with(dir)))
        })
}

/// Whether the developer agent's program `name` can be started: the person's own, or skyarch's copy.
pub fn is_there(name: &str) -> bool {
    persons(name).is_some() || shared().is_some_and(|dir| is_program(&dir.join(name)))
}

pub(crate) fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_persons_own_is_found_wherever_skyarchs_folder_stands_in_path() {
        let root = env::temp_dir().join(format!("skyarch-programs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let home = root.join("home");
        let skyarchs = home.join(".local/share/skyarch");
        let program = |path: &Path| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "#!/bin/sh\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        program(&skyarchs.join("bin/claude"));
        let (first, theirs) = (skyarchs.join("bin"), root.join("usr"));
        let path = env::join_paths([&first, &theirs]).unwrap();
        let found = || persons_in("claude", &path, Some(&home), Some(&skyarchs));
        assert_eq!(found(), None, "skyarch's copy isn't the person's");
        fs::create_dir_all(home.join(".local/bin")).unwrap();
        let link = home.join(".local/bin/claude");
        std::os::unix::fs::symlink(skyarchs.join("bin/claude"), &link).unwrap();
        assert_eq!(found(), None, "nor is a link to it");
        fs::remove_file(&link).unwrap();
        program(&home.join(".nvm/versions/node/v24.1.0/bin/claude"));
        assert!(found().unwrap().ends_with("v24.1.0/bin/claude"));
        program(&link);
        assert_eq!(found(), Some(link));
        program(&theirs.join("claude"));
        assert_eq!(found(), Some(theirs.join("claude")), "PATH goes first");
        fs::set_permissions(theirs.join("claude"), fs::Permissions::from_mode(0o644)).unwrap();
        assert_ne!(found(), Some(theirs.join("claude")), "it can't be started");
        let _ = fs::remove_dir_all(&root);
    }
}
