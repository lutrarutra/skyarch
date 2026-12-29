//! What is in a package and in pacman's list of packages.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

use crate::{Result, printed, said, sha256, tool};

/// What there is for each kind of computer. Nothing else is published: our list comes before Arch's in pacman.conf, so
/// that a package put among ours by whoever got into a build would take the place of Arch's.
pub fn ours(arch: &str) -> &'static [&'static str] {
    match arch {
        "x86_64" => &[
            "hyprland-skyarch",
            "skyarch-config",
            "skyarch-desktop",
            "skyarch-git",
            "skyarch-hw-vmware",
            "skyarch-keyring",
            "skyarch-nvidia",
            "skyarch-plymouth",
        ],
        _ => &[
            "ggml",
            "ggml-vulkan",
            "hyprland-skyarch",
            "llama-cpp",
            "skyarch-config",
            "skyarch-desktop",
            "skyarch-git",
            "skyarch-hw-asahi",
            "skyarch-keyring",
        ],
    }
}

/// A package, by what it says itself or what the list says of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub file: String,
    pub sha256: String,
}

impl Package {
    /// Reads the package `file`, which is for `arch`.
    pub fn read(file: &Path, arch: &str) -> Result<Self> {
        let info = printed(tool("bsdtar").arg("-xOqf").arg(file).arg(".PKGINFO"))?;
        let info = String::from_utf8_lossy(&info);
        let of = |key: &str| {
            let mut lines = info.lines().filter_map(|line| line.split_once(" = "));
            lines
                .find(|(is, _)| *is == key)
                .map_or("", |(_, value)| value)
        };
        let (name, version, is_for) = (of("pkgname"), of("pkgver"), of("arch"));
        let is = file.file_name().unwrap_or_default().to_string_lossy();
        if is != format!("{name}-{version}-{is_for}.pkg.tar.zst") || !plain(&is) {
            return Err(format!(
                "{is} says that it is {name} {version} for {is_for}"
            ));
        }
        if is_for != arch && is_for != "any" {
            return Err(format!("{is} isn't for {arch}"));
        }
        Ok(Self {
            name: name.into(),
            version: version.into(),
            sha256: sha256(file)?,
            file: is.into(),
        })
    }
}

/// Whether a name is one that is the same in a path, an address and a signature.
pub fn plain(name: &str) -> bool {
    let fine = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    !name.is_empty() && !name.starts_with('.') && name.chars().all(fine)
}

/// Whether a file of Arch's can have this name: it has versions such as `1:2.0+r3-1` too. It is never a way out of a
/// folder, nor taken for an option.
pub fn arch_s(name: &str) -> bool {
    let fine = |c: char| c.is_ascii_alphanumeric() || "-_.:+~@".contains(c);
    !name.starts_with(['.', '-', '@']) && !name.is_empty() && name.chars().all(fine)
}

/// The packages in a list, by their names.
pub fn read(list: &Path) -> Result<BTreeMap<String, Package>> {
    let all = printed(tool("bsdtar").arg("-xOf").arg(list).arg("*/desc"))?;
    parse(&String::from_utf8_lossy(&all)).ok_or_else(|| format!("{}: not a list", list.display()))
}

/// All `desc` files of a list, one after the other: `%KEY%`, its values each on a line, and an empty line.
fn parse(all: &str) -> Option<BTreeMap<String, Package>> {
    let mut packages: Vec<Package> = Vec::new();
    let mut lines = all.lines();
    while let Some(line) = lines.next() {
        if line == "%FILENAME%" {
            // The first of each.
            packages.push(Package {
                name: String::new(),
                version: String::new(),
                file: lines.next()?.into(),
                sha256: String::new(),
            });
            continue;
        }
        let package = packages.last_mut()?;
        match line {
            "%NAME%" => package.name = lines.next()?.into(),
            "%VERSION%" => package.version = lines.next()?.into(),
            "%SHA256SUM%" => package.sha256 = lines.next()?.into(),
            _ => {}
        }
    }
    let whole = |p: &Package| {
        arch_s(&p.file) && !p.name.is_empty() && !p.version.is_empty() && p.sha256.len() == 64
    };
    let whole = packages.iter().all(whole);
    whole.then(|| packages.into_iter().map(|p| (p.name.clone(), p)).collect())
}

/// Whether `new` is to be published where `old` is; not if it is the same. An older version, or another package under
/// the name of one that is out, is refused.
pub fn is_new(old: Option<&Package>, new: &Package) -> Result<bool> {
    let Some(old) = old else {
        return Ok(true);
    };
    match compare(&new.version, &old.version)? {
        Ordering::Greater => Ok(true),
        Ordering::Equal if new.sha256 == old.sha256 => Ok(false),
        Ordering::Equal => Err(format!(
            "{} {} is published already, with other content: a change needs a new version (pkgrel in its PKGBUILD, or \
             a new commit)",
            new.name, new.version
        )),
        Ordering::Less => Err(format!(
            "{} {} is older than what is published, {}: computers don't go back to it",
            new.name, new.version, old.version
        )),
    }
}

/// Compares versions as pacman does.
pub fn compare(a: &str, b: &str) -> Result<Ordering> {
    let said = said(tool("vercmp").args([a, b]))?;
    let difference: i32 = said.parse().map_err(|_| format!("vercmp says {said:?}"))?;
    Ok(difference.cmp(&0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_read() {
        let one = |name: &str, sum: &str| {
            format!(
                "%FILENAME%\n{name}-1.0-1-any.pkg.tar.zst\n\n%NAME%\n{name}\n\n%VERSION%\n1.0-1\n\n%DESC%\nWords\n\n\
                 %SHA256SUM%\n{sum}\n\n%DEPENDS%\nglibc\n%NAME\n\n"
            )
        };
        let sum = "a".repeat(64);
        let list = parse(&(one("a", &sum) + &one("b", &sum))).unwrap();
        assert_eq!(list.keys().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(list["b"].file, "b-1.0-1-any.pkg.tar.zst");
        assert_eq!(list["b"].version, "1.0-1");
        // No packages is a list too; half of one, or a way out of the folder, isn't.
        assert_eq!(parse(""), Some(BTreeMap::new()));
        assert_eq!(parse("<html>"), None);
        assert_eq!(parse(&one("a", "")), None);
        assert_eq!(parse(&one("../a", &sum)), None);
        assert_eq!(parse(&one("-a", &sum)), None);
        assert!(parse(&one("libstdc++-1:2", &sum)).is_some());
    }

    /// Each recipe's packages, for the computers it is for.
    #[test]
    fn what_the_recipes_make_is_ours() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../packaging/arch");
        for recipe in std::fs::read_dir(root).unwrap() {
            let recipe = recipe.unwrap().file_name().into_string().unwrap();
            let on_both = match recipe.as_str() {
                // Only for the live medium, which brings it along.
                "skyarch-installer" => continue,
                "ggml" | "llama-cpp" | "skyarch-hw-asahi" => false,
                _ => true,
            };
            // How a Mac starts is Asahi's: skyarch-plymouth isn't for them. Nor has one a card of NVIDIA's.
            let on_macs = !matches!(recipe.as_str(), "skyarch-plymouth" | "skyarch-nvidia");
            assert_eq!(ours("aarch64").contains(&recipe.as_str()), on_macs);
            assert_eq!(ours("x86_64").contains(&recipe.as_str()), on_both);
        }
    }
}
