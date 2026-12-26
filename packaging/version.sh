#!/bin/bash
# The version of skyarch's packages at a commit of the repository it is run in, such as 0.0.1.r1500.g0123abc: that of
# Cargo.toml, a number that grows with each commit, and the commit. The packages and the releases' tags take it from here.
#
#   version.sh [COMMIT]
set -euo pipefail

# The public history began anew with one commit, after packages up to r1425 had been installed. For pacman a version
# has to grow, so the first commit is r1500. Never lower this.
before=1499

commit=$(git rev-parse --verify --end-of-options "${1:-HEAD}^{commit}")
version=$(git show "$commit:Cargo.toml" | sed -n '0,/^version = /s/^version = "\([0-9.]*\)".*/\1/p')
[[ $version ]] || { echo "Cargo.toml has no version" >&2; exit 1; }
echo "$version.r$((before + $(git rev-list --count "$commit"))).g$(git rev-parse --short=7 "$commit")"
