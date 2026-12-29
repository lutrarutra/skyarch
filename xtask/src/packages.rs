//! What the packages install has to be in the source: a file that moved is found out here, not when
//! the package is built.

use std::fs;
use std::process::Command;

use super::workspace_root;

/// Runs the `package` functions of the PKGBUILD `$1` in the source `$2`, with commands that install
/// nothing and say what isn't there. The shell itself follows the folders, loops and patterns: one
/// that matches nothing stays as it is, which is no file.
const LOOK: &str = r#"
set -euo pipefail
srcdir=$2 pkgdir=/nonexistent/pkg CARCH=$(uname -m)
source "$1"
cd() { if [[ $1 == skyarch || $1 == skyarch/* ]]; then builtin cd "$srcdir/${1#skyarch}"; else builtin cd "$1"; fi; }
look() {
  local to="" paths=()
  while (($#)); do
    case $1 in
      -t) to=$2; shift ;;
      -d*) return 0 ;;
      -*) ;;
      *) paths+=("$1") ;;
    esac
    shift
  done
  [[ $to ]] || unset "paths[-1]"
  local path
  for path in "${paths[@]}"; do
    [[ $path == target/* ]] || if [[ -e $path ]]; then echo "found $path"; else echo "missing $path"; fi
  done
}
install() { look "$@"; }
cp() { look "$@"; }
ln() { :; }
for name in $(compgen -A function package); do
  ("$name")
done
"#;

/// What isn't there of what a PKGBUILD installs; the second is how much is.
fn missing(pkgbuild: &str) -> (Vec<String>, usize) {
    let looked = Command::new("bash")
        .args(["--noprofile", "--norc", "-c", LOOK, "look", pkgbuild])
        .arg(workspace_root())
        .output()
        .expect("bash");
    let said = String::from_utf8_lossy(&looked.stdout).into_owned();
    let why = String::from_utf8_lossy(&looked.stderr);
    assert!(looked.status.success(), "{pkgbuild}: {why}");
    let all = |what: &str| -> Vec<String> {
        let paths = said.lines().filter_map(|line| line.strip_prefix(what));
        paths.map(str::to_owned).collect()
    };
    (all("missing "), all("found ").len())
}

#[test]
fn everything_the_packages_install_is_in_the_source() {
    let mut looked_at = 0;
    for package in fs::read_dir(workspace_root().join("packaging/arch")).unwrap() {
        let pkgbuild = package.unwrap().path().join("PKGBUILD");
        let content = fs::read_to_string(&pkgbuild).unwrap();
        // Hyprland's is built from its own source.
        if !content.contains("cd skyarch") {
            continue;
        }
        let (missing, found) = missing(pkgbuild.to_str().unwrap());
        assert!(missing.is_empty(), "{}: {missing:?}", pkgbuild.display());
        assert!(found > 0, "{}: nothing was looked at", pkgbuild.display());
        looked_at += 1;
    }
    assert!(looked_at >= 3);
}

#[test]
fn a_file_that_moved_is_missed() {
    let pkgbuild = std::env::temp_dir().join(format!("skyarch-pkgbuild-{}", std::process::id()));
    fs::write(
        &pkgbuild,
        r#"
pkgname=x
package() {
  cd skyarch
  install -Dm755 target/release/x "$pkgdir/usr/bin/x"
  install -Dm644 LICENSE "$pkgdir/LICENSE"
  install -Dm644 moved/LICENSE \
    "$pkgdir/LICENSE-moved"
  cd config/hypr
  install -Dm644 -t "$pkgdir/a folder" ../applications/ai.skyarch.*.gone skyarch.lua
}
package_x-more() {
  cd skyarch/config
  install -dm755 "$pkgdir/usr"
  cp -r ../LICENSE "nor this" "$pkgdir/usr"
}
"#,
    )
    .unwrap();
    let (missing, found) = missing(pkgbuild.to_str().unwrap());
    fs::remove_file(&pkgbuild).unwrap();
    assert_eq!(
        missing,
        [
            "moved/LICENSE",
            "../applications/ai.skyarch.*.gone",
            "nor this"
        ]
    );
    assert_eq!(found, 3);
}
