#!/bin/bash
# Makes the key that skyarch's packages are signed with. You run it, once, on your own computer:
#
#   dev/release/make-key.sh new FOLDER       makes the key. FOLDER is new, on a USB stick that stays with you
#   dev/release/make-key.sh renew FOLDER     a new signing part, once a year, before the old one ends
#   dev/release/make-key.sh replace FOLDER   the same, and says that the old one mustn't be trusted any more: when
#                                            somebody else may have it
#
# The key has two parts. The main one says which signing part is ours. It is in FOLDER, locked with a passphrase that you
# choose, and nowhere else. The signing part goes to GitHub, and ends after a year. If it is stolen, the main one
# replaces it, and the computers that trust skyarch learn of it with an update.
#
# It writes the public part into packaging/arch/skyarch-keyring, to be committed. Your own keys (~/.gnupg) are never
# touched. No network.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
keyring=${SKYARCH_KEYRING:-$root/packaging/arch/skyarch-keyring}
lasts=${SKYARCH_KEY_LASTS:-1y}

stop() {
  printf 'Stopped: %s\n' "$*" >&2
  exit 1
}

usage() {
  sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//p}' "$0"
  exit 1
}

[[ $# == 2 && $1 =~ ^(new|renew|replace)$ ]] || usage
what=$1
umask 077
if [[ $what == new ]]; then
  [[ ! -e $2 ]] || stop "$2 is there already"
  [[ ! -e $keyring/skyarch.gpg ]] || stop "there is a key already (skyarch.gpg in $keyring): you want renew or replace"
  mkdir -p "$2"
else
  [[ -f $2/main-key.gpg ]] || stop "$2 has no main-key.gpg: it has to be the folder that 'new' made"
fi
folder=$(cd "$2" && pwd)
if git -C "$folder" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  [[ $what != new ]] || rmdir "$folder"
  stop "$2 is in a Git repository, and what is in there is secret"
fi

# In memory: the key is never on the disk without its passphrase.
work=$(mktemp -d -p /dev/shm skyarch-key.XXXXXX)
export GNUPGHOME=$work/gnupg
mkdir "$GNUPGHOME"
tidy() {
  gpgconf --kill all || true
  rm -rf "$work"
}
trap tidy EXIT

gpg() { command gpg --batch --quiet --no-tty "$@"; }
# lock FILE and unlock FILE, from their stdin, with the passphrase.
lock() { gpg --yes --pinentry-mode loopback --passphrase-fd 3 --cipher-algo AES256 --output "$1" --symmetric 3<<<"$passphrase"; }
unlock() { gpg --pinentry-mode loopback --passphrase-fd 3 --decrypt "$1" 3<<<"$passphrase"; }

if [[ $what == new ]]; then
  echo "Choose a passphrase for the main key: at least 12 characters. Write it down on paper, apart from the USB stick."
  read -rsp 'Passphrase: ' passphrase
  echo
  read -rsp 'Again: ' again
  echo
  [[ $passphrase == "$again" ]] || stop "they aren't the same"
  ((${#passphrase} >= 12)) || stop "that is too short"
  # It only certifies: what signs is a part of its own. No name of a person, as everybody gets to see it.
  gpg --passphrase '' --allow-freeform-uid --quick-generate-key 'skyarch packages (https://skyarch.ai)' ed25519 cert never
  main=$(gpg --with-colons --list-keys | awk -F: '$1 == "fpr" { print $10; exit }')
else
  read -rsp 'Passphrase of the main key: ' passphrase
  echo
  unlock "$folder/main-key.gpg" >"$work/main" || stop "that isn't the passphrase"
  gpg --import "$work/main"
  # What was published since, such as an earlier renewal.
  gpg --import "$keyring/skyarch.gpg"
  main=$(cut -d: -f1 "$keyring/skyarch-trusted")
  gpg --list-secret-keys "$main" >/dev/null 2>&1 || stop "it isn't the key of $keyring"
  echo "$main:6:" | gpg --import-ownertrust
fi

if [[ $what == replace ]]; then
  mapfile -t old < <(gpg --with-colons --list-keys "$main" | awk -F: '$1 == "sub" { n++; if ($2 != "r") print n }')
  for n in "${old[@]}"; do
    # Its questions: which one, revoke, yes, the reason (1: somebody has it), no words to that, yes.
    printf '%s\n' "key $n" revkey y 1 '' y save |
      gpg --no-batch --command-fd 0 --pinentry-mode loopback --passphrase '' --edit-key "$main" >/dev/null 2>&1 ||
      stop "the old signing part couldn't be revoked"
  done
fi
gpg --passphrase '' --quick-add-key "$main" ed25519 sign "$lasts"
part=$(gpg --with-colons --list-keys "$main" | awk -F: '
  $1 == "sub" { new = $6 >= newest && $2 != "r" && $2 != "e"; if (new) newest = $6 }
  $1 == "fpr" && new { part = $10; new = 0 } END { print part }')
[[ $part ]] || stop "there is no signing part"
if [[ $what == replace ]]; then
  good=$(gpg --with-colons --list-keys "$main" | awk -F: '$1 == "sub" && $2 != "r"' | wc -l)
  [[ $good == 1 ]] || stop "the old signing part is still good"
fi

# What stays with you.
gpg --armor --export-secret-keys "$main" >"$work/main"
lock "$work/locked" <"$work/main"
unlock "$work/locked" | cmp -s - "$work/main" || stop "the locked main key can't be opened again"
cp "$work/locked" "$folder/main-key.gpg.new"
mv "$folder/main-key.gpg.new" "$folder/main-key.gpg"
if [[ $what == new ]]; then
  cp "$GNUPGHOME/openpgp-revocs.d/$main.rev" "$folder/revocation-certificate.txt"
fi
# What goes to GitHub: this part alone.
gpg --armor --export-secret-subkeys "$part!" >"$folder/for-github.txt"

# What everybody gets.
mkdir -p "$keyring"
gpg --export-options export-minimal --export "$main" >"$keyring/skyarch.gpg"
echo "$main:4:" >"$keyring/skyarch-trusted"
[[ -e $keyring/skyarch-revoked ]] || : >"$keyring/skyarch-revoked"
chmod 644 "$keyring"/skyarch{.gpg,-trusted,-revoked}
if [[ -e $keyring/PKGBUILD ]]; then
  # A new version, or no computer would take it. Twice on a day, the second is .1.
  version=$(date +%Y%m%d)
  now=$(sed -n 's/^pkgver=//p' "$keyring/PKGBUILD")
  if [[ $now == "$version" ]]; then
    version+=.1
  elif [[ $now == "$version".* ]]; then
    version+=.$((${now##*.} + 1))
  fi
  sums=$(cd "$keyring" && sha256sum skyarch.gpg skyarch-trusted skyarch-revoked | cut -d' ' -f1 | tr '\n' ' ')
  sed -i "s/^pkgver=.*/pkgver=$version/; s/^sha256sums=.*/sha256sums=(${sums% })/" "$keyring/PKGBUILD"
fi

cat <<END

Done. The key's fingerprint, which goes on the website so that people can compare it:

  $(fold -w4 <<<"$main" | paste -sd' ')

In $folder, all of it secret:

  main-key.gpg                 The main key, locked with your passphrase. Keep it on the USB stick and on a second one
                               somewhere else, never on GitHub, in a cloud or in a mail.
  for-github.txt               The signing part, not locked, for the secret SKYARCH_SIGNING_KEY on GitHub
                               (docs/release.md). Copy all of it there, then delete the file: 'renew' makes another one.
END
if [[ $what == new ]]; then
  cat <<'END'
  revocation-certificate.txt   Says that the main key isn't to be trusted any more. Only for the day when the key or its
                               passphrase is lost or stolen. Print it: whoever has it can end the key, but sign nothing.
END
fi
echo
echo "To commit: packaging/arch/skyarch-keyring, which is public."
case $what in
  new) echo "The signing part ends after $lasts. Releases warn in time: then run 'dev/release/make-key.sh renew'." ;;
  renew) cat <<'END'
NOT YET to GitHub: first a release signed by the old part has to bring everybody the new keyring, and be out for
four weeks. Until then keep for-github.txt on the stick (docs/release.md, "Once a year: the key").
END
    ;;
  replace) echo "Go on with \"When the signing key is stolen\" in docs/release.md: what is out was signed by the old part." ;;
esac
