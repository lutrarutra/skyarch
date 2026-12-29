#!/bin/bash
# Tries a release from end to end, with keys and packages made up for it, against a stand-in for Cloudflare R2 on this
# computer: publishing, what is refused, what pacman makes of it, a broken-off upload, going back, tidying up, and
# the renewal of the key; the copy of Arch (try-arch-copy.sh); and the images that skyarch is installed from
# (try-images.sh). Nothing leaves the computer, and nothing of it is changed: pacman gets root folders of its own.
#
#   dev/release/try-publish.sh [skyarch-release]    the program; without it, it is built first
#
# It needs Arch (pacman, fakeroot), python, script and unshare, and the network for Asahi's installer. About four minutes.
# OLD_BASH: a bash 3.2, as macOS has it, to try the Mac's script with that as well.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
if [[ ${1:-} ]]; then
  program=$(realpath "$1")
else
  cargo build --quiet --manifest-path "$root/Cargo.toml" -p skyarch-release
  program=${CARGO_TARGET_DIR:-$root/target}/debug/skyarch-release
fi

# Short, as gpg's sockets are in it.
box=$(mktemp -d /tmp/skyarch-try.XXXXXX)
server=
# pacman wants to be root. In a namespace of its own it is, with no more rights than whoever runs this.
rooted() { if ((EUID == 0)); then "$@"; else unshare --map-root-user "$@"; fi; }
tidy() {
  [[ -z $server ]] || kill "$server" 2>/dev/null || true
  rooted gpgconf --homedir "$box/pacman/gnupg" --kill all 2>/dev/null || true
  rm -rf "$box"
}
trap tidy EXIT

good=0
ok() {
  good=$((good + 1))
  echo "ok: $1"
}
fail() {
  echo "NOT OK: $1" >&2
  [[ ! -s $box/said ]] || sed 's/^/    /' "$box/said" >&2
  exit 1
}
# works WHAT COMMAND…, and refused WHAT WORDS COMMAND…: it fails, and says these words.
works() { if "${@:2}" >"$box/said" 2>&1; then ok "$1"; else fail "$1"; fi; }
refused() {
  if "${@:3}" >"$box/said" 2>&1; then fail "$1: it went through"; fi
  grep -qF -- "$2" "$box/said" || fail "$1: not for that reason"
  ok "$1"
}
is() { if [[ $2 == "$3" ]]; then ok "$1"; else fail "$1: $2 instead of $3"; fi; }

# ------------------------------------------------------------------------------------------------ the pieces

passphrase='only for "trying" this'
export SKYARCH_KEYRING=$box/keyring
cp -R "$root/packaging/arch/skyarch-keyring" "$box/keyring"
# Once there is a real key, it isn't asked here.
rm -f "$box/keyring"/skyarch.gpg "$box/keyring"/skyarch-{trusted,revoked}
key() { if [[ $1 == new ]]; then printf '%s\n%s\n' "$passphrase" "$passphrase"; else echo "$passphrase"; fi | "$root/dev/release/make-key.sh" "$1" "$box/stick"; }
works "a key is made" key new
refused "a second one isn't" "there is a key already" "$root/dev/release/make-key.sh" new "$box/other"
SKYARCH_SIGNING_KEY=$(<"$box/stick/for-github.txt")
grep -q 'BEGIN PGP PRIVATE KEY BLOCK' <<<"$SKYARCH_SIGNING_KEY" || fail "the signing part"

store=$box/store
python3 "$root/dev/release/stand-in.py" "$store" &
server=$!
for _ in {1..50}; do [[ -e $store.port ]] || sleep 0.1; done
address=http://127.0.0.1:$(<"$store.port")
export SKYARCH_SIGNING_KEY R2_ENDPOINT=$address R2_BUCKET=bucket R2_BUCKET_URL=$address/public R2_ACCESS_KEY_ID=id
R2_SECRET_ACCESS_KEY=$(python3 - "$root/dev/release/stand-in.py" <<'PY'
import re, sys
print(eval(re.search(r"^SECRET = (.*)$", open(sys.argv[1]).read(), re.M).group(1)))
PY
)
export R2_SECRET_ACCESS_KEY

arch=$(uname -m)
mapfile -t names < <(sed -n "/\"$arch\" =>/,/\]/p" "$root/release/src/list.rs" | grep -oE '"[a-z-]+",' | tr -d '",')
((${#names[@]})) || mapfile -t names < <(sed -n '/_ => &\[/,/\]/p' "$root/release/src/list.rs" | grep -oE '"[a-z-]+",' | tr -d '",')

# package FOLDER NAME VERSION WORDS: a package with one file.
package() {
  local folder=$box/$1/$arch files=$box/files
  rm -rf "$files" && mkdir -p "$folder" "$files/usr/share/$2"
  echo "$4" >"$files/usr/share/$2/words"
  printf '%s\n' "pkgname = $2" "pkgbase = $2" "xdata = pkgtype=pkg" "pkgver = $3" "pkgdesc = made up" "url = x" \
    "builddate = 1" "packager = nobody" "size = 10" "arch = $arch" "license = MIT" >"$files/.PKGINFO"
  bsdtar -C "$files" --uid 0 --gid 0 --zstd -cf "$folder/$2-$3-$arch.pkg.tar.zst" .PKGINFO usr
}
# all FOLDER VERSION WORDS: one of each.
all() {
  local name
  for name in "${names[@]}"; do package "$1" "$name" "$2" "$3"; done
}
publish() { "$program" publish "$box/$1" "${@:2}"; }

# pacman with a root, a database and keys of its own, as a computer of somebody's has them.
mkdir -p "$box/pacman"/{root,db,cache,gnupg,hooks}
chmod 700 "$box/pacman/gnupg"
cat >"$box/pacman/pacman.conf" <<END
[options]
Architecture = $arch
DisableSandbox
SigLevel = Required DatabaseOptional
LogFile = $box/pacman/log
HookDir = $box/pacman/hooks
[skyarch]
SigLevel = Required
Server = $address/public/\$arch
END
# pacman would ask a server on the web for a key that it doesn't know.
echo "keyserver hkp://127.0.0.1:9" >"$box/pacman/gnupg/dirmngr.conf"
trust() {
  local keys=$box/pacman/keyrings
  mkdir -p "$keys" && cp "$box/keyring"/skyarch{.gpg,-trusted,-revoked} "$keys"
  # As the package's install script does it. It wants to be root, for the folder that is its own here.
  rooted pacman-key --gpgdir "$box/pacman/gnupg" --config "$box/pacman/pacman.conf" --populate-from "$keys" \
    --populate skyarch
}
as_computer() {
  rooted pacman --root "$box/pacman/root" --dbpath "$box/pacman/db" --cachedir "${cache:-$box/pacman/cache}" \
    --config "$box/pacman/pacman.conf" --gpgdir "$box/pacman/gnupg" --noconfirm "$@"
}
# fetch NAME…: these packages from the server, not from what it has kept.
fetch() {
  rm -rf "$box/fresh" && mkdir "$box/fresh"
  cache=$box/fresh as_computer -Sw "$@"
}
version_of() { as_computer -Q "$1" | cut -d' ' -f2; }

# ------------------------------------------------------------------------------------------------- the first

all one 1-1 first
refused "without a list, publishing asks whether that is right" "no list yet" publish one
cp -R "$box/one" "$box/less" && rm "$box/less/$arch/skyarch-git-"*
refused "a release without one of the packages" "neither built nor published: skyarch-git" publish less --new-list
package strange glibc 9-1 x
refused "a package that isn't ours" "isn't one of ours" publish strange --new-list
SKYARCH_NEVER="/home/nobody FIRST" refused "a package with a word that mustn't be in it" "SKYARCH_NEVER" publish one --new-list
R2_SECRET_ACCESS_KEY=wrong refused "a wrong key for the storage" "403" publish one --new-list
is "nothing was uploaded by any of these" "$(find "$store" -type f | wc -l)" 0
before=$(find "$box/one" | sort)
works "the first release" publish one --new-list
# On GitHub it can only be read.
is "it writes nothing among the packages" "$(find "$box/one" | sort)" "$before"
grep -q "^PUT bucket $arch/skyarch.db no-cache" "$store.log" || fail "the list's cache header"
grep -q "^PUT bucket $arch/skyarch-git-1-1-$arch.pkg.tar.zst public, max-age=31536000, immutable" "$store.log" ||
  fail "a package's cache header"
is "the list came last" "$(grep '^PUT' "$store.log" | tail -4 | cut -d' ' -f3 | sort | tr '\n' ' ')" \
  "$arch/skyarch.db $arch/skyarch.db.sig $arch/skyarch.files $arch/skyarch.files.sig "

# --------------------------------------------------------------------------------------------- with pacman

works "pacman makes its key" rooted pacman-key --gpgdir "$box/pacman/gnupg" --config "$box/pacman/pacman.conf" --init
refused "pacman takes nothing of a key it doesn't know" "skyarch" as_computer -Sy
rm -rf "$box/pacman/db/sync"
works "the key is trusted" trust
works "pacman takes the list" as_computer -Sy
works "and installs all packages" as_computer -S "${names[@]}"
is "in that version" "$(version_of skyarch-git)" 1-1
works "and finds files" as_computer -Fy

# -------------------------------------------------------------------------------------------------- refusals

works "the same again changes nothing" publish one
grep -q "everything is published already" "$box/said" || fail "the same again"
package old skyarch-git 0.9-1 old
refused "going backwards" "is older than what is published" publish old
package other skyarch-git 1-1 other
refused "other content in the same version" "published already, with other content" publish other
package next skyarch-git 2-1 second
works "a second release of one package" publish next
works "pacman upgrades to it" as_computer -Syu
is "to that version" "$(version_of skyarch-git)" 2-1
is "and the others stay" "$(version_of skyarch-config)" 1-1

# What somebody who got into the storage could do.
cp -R "$store" "$box/before"
put_back() { rm -rf "$store" && cp -R "$box/before" "$store"; }
again() { as_computer -Syy && fetch skyarch-git; }
printf x | dd of="$store/$arch/skyarch-git-2-1-$arch.pkg.tar.zst" bs=1 seek=100 conv=notrunc status=none
refused "pacman refuses a package with other content" "corrupted" again
put_back
cp "$store/$arch/skyarch-config-1-1-$arch.pkg.tar.zst.sig" "$store/$arch/skyarch-git-2-1-$arch.pkg.tar.zst.sig"
refused "pacman refuses a package with another's signature" "skyarch-git" again
put_back
package fake skyarch-git 2-1 "something else"
mkdir "$box/tampered" && cp "$store/$arch/skyarch.db" "$box/tampered/skyarch.db.tar.zst"
repo-add -q "$box/tampered/skyarch.db.tar.zst" "$box/fake/$arch/"*.zst 2>/dev/null
cp "$box/tampered/skyarch.db.tar.zst" "$store/$arch/skyarch.db"
refused "pacman refuses a list that was tampered with" "invalid or corrupted database" as_computer -Syy
package more skyarch-git 3-1 third
refused "and so does the next release" "the list isn't signed by us" publish more
put_back
works "with the right ones back, all is well" again

# ------------------------------------------------------------------------------------------------- broken off

# Two uploads for the package, four for the saved list, then the four of the list.
for after in 0 1 2 5; do
  echo "$after" >"$store.break"
  refused "an upload broken off after $after" "curl" publish more
  rm "$store.break"
  works "leaves the old list in use" as_computer -Syy
  works "and its packages" fetch skyarch-git
  put_back
done
echo 3 >"$store.break"
refused "broken off once more" "curl" publish more
rm "$store.break"
package again skyarch-git 3-1 "third, built again"
refused "what is there isn't overwritten by another build" "there already with other content" publish again
# Two of the list's four arrive.
put_back
echo 8 >"$store.break"
refused "broken off in the middle of the list itself" "skyarch" publish more
rm "$store.break"
as_computer -Syy >"$box/said" 2>&1 || true
echo "   what a computer says then: $(grep -i error "$box/said" | head -1)"
works "the same release again goes on from there" publish more
works "pacman takes that" as_computer -Syyu
is "the third version" "$(version_of skyarch-git)" 3-1

# -------------------------------------------------------------------------------------------- back, and later

works "the lists there were" "$program" lists "$arch"
second=$(grep 'skyarch-git 2-1' "$box/said" | cut -d' ' -f1 | head -1)
[[ $second ]] || fail "the second list"
refused "going back to a list that never was" "there was no list at" "$program" back "$arch" 20200101T000000Z
works "going back to the second" "$program" back "$arch" "$second"
works "pacman takes the earlier list" as_computer -Syy
is "it offers the second version" "$(as_computer -Si skyarch-git | sed -n 's/^Version *: //p')" 2-1
package fourth skyarch-git 4-1 fourth
works "the corrected release" publish fourth
works "pacman upgrades" as_computer -Syu
is "to the fourth version" "$(version_of skyarch-git)" 4-1

# Two months later: files put there long ago, and lists of those days.
find "$store" -type f -exec touch -d '60 days ago' {} +
for list in "$store/lists/$arch"/*; do mv "$list" "$store/lists/$arch/$(date -u -d "$(sed -E 's/.*\/(....)(..)(..)T(..)(..)(..)Z/\1-\2-\3 \4:\5:\6/' <<<"$list") UTC - 60 days" +%Y%m%dT%H%M%SZ)"; done
package fifth skyarch-git 5-1 fifth
works "a release two months later" publish fifth
is "tidies up what no list has had for weeks, and keeps the last one's" \
  "$(cd "$store/$arch" && echo skyarch-git-*.zst)" "skyarch-git-4-1-$arch.pkg.tar.zst skyarch-git-5-1-$arch.pkg.tar.zst"
is "and old lists" "$(find "$store/lists/$arch" -name skyarch.db | wc -l)" 2
works "all is there" as_computer -Syyu
works "every package" fetch "${names[@]}"

# --------------------------------------------------------------------------------------------------- the key

sleep 1
works "the key is renewed" key renew
SKYARCH_SIGNING_KEY=$(<"$box/stick/for-github.txt")
package sixth skyarch-git 6-1 sixth
works "a release with the new part" publish sixth
if as_computer -Syy >"$box/said" 2>&1; then fail "a computer without the new key took it"; fi
ok "a computer that hasn't the new key yet refuses it: the keyring has to go out before"
works "with the new keyring" trust
works "pacman takes it" as_computer -Syyu
works "and what the old part signed" fetch skyarch-config
sleep 1
works "a stolen part is replaced" key replace
refused "releases don't go on from what it signed" "the list isn't signed by us" publish fifth
works "with that keyring" trust
refused "pacman takes nothing of it any more" "skyarch" as_computer -Syy
SKYARCH_SIGNING_KEY=$(<"$box/stick/for-github.txt")
rm -rf "$store" && mkdir "$store"
all anew 7-1 seventh
works "all anew, with the new part" publish anew --new-list
works "pacman goes on from there" as_computer -Syyu
is "with the seventh version" "$(version_of skyarch-config)" 7-1

# ------------------------------------------------------------------------------------------------- to wait

works "the sign to wait" "$program" wait put "mesa=1:27.1-1 lua=5.5.1-1" "$arch" 2 'A "reason".'
curl -fsS "$R2_BUCKET_URL/wait.json" | python3 -c '
import json, sys
[hold] = json.load(sys.stdin)["holds"]
assert hold["versions"] == {"mesa": "1:27.1-1", "lua": "5.5.1-1"} and hold["why"] == "A \"reason\"."' || fail "its content"
works "is taken away again" "$program" wait end

# --------------------------------------------------------------------------------------------- the copy of Arch

# shellcheck source=dev/release/try-arch-copy.sh
source "$root/dev/release/try-arch-copy.sh"

# -------------------------------------------------------------------------------- what skyarch is installed from

# shellcheck source=dev/release/try-images.sh
source "$root/dev/release/try-images.sh"

if grep -rqF -e "$R2_SECRET_ACCESS_KEY" "$store.log" "$box/said"; then fail "a secret was said"; fi
echo "All $good are as they should be."
