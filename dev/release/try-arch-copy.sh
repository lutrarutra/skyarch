# The part of try-publish.sh that tries the copy of Arch (docs/arch-copy.md): with a made-up Arch on this computer, the
# stand-in for the storage, and pacman with roots of its own. It uses what try-publish.sh has set up, and is read by it.
# shellcheck shell=bash disable=SC2030,SC2031,SC2154

echo "-- The copy of Arch"

case $arch in
  x86_64) repositories=(core extra multilib) ;;
  *) repositories=(asahi-alarm core extra alarm aur) ;;
esac
export SKYARCH_PATIENCE=0 SKYARCH_WORK=$box/large SKYARCH_UPSTREAM_KEYS=$box/arch-keys
mkdir "$box/large"
copy() { "$program" arch "$@"; }
copied=$store/arch/$arch
published=$store/$arch

# A packager of this Arch, whom pacman trusts, and a stranger.
packager() { gpg --batch --quiet --homedir "$box/packagers" "$@"; }
mkdir -m 700 "$box/packagers"
for who in packager stranger; do
  packager --passphrase '' --quick-generate-key "$who <$who@example.org>" ed25519 sign never 2>/dev/null
done
unset who
packager --export packager >"$box/packager.gpg"
for keys in "$box/arch-keys" "$box/pacman/gnupg"; do
  [[ -d $keys ]] || mkdir -m 700 "$keys"
  [[ -e $keys/trustdb.gpg ]] || rooted pacman-key --gpgdir "$keys" --init >/dev/null 2>&1
  {
    rooted pacman-key --gpgdir "$keys" --add "$box/packager.gpg"
    rooted pacman-key --gpgdir "$keys" --lsign-key packager@example.org
  } >/dev/null 2>&1
done

# arch_has STATE REPOSITORY NAME VERSION [LINE…]: a package in the Arch of that state, with more lines of .PKGINFO. Each state
# is a folder of its own, that begins as the one before. SIGNED_BY and WORDS: another packager, and other content.
built=1000
arch_has() {
  local folder=$box/upstream/$1/$arch/$2 files=$box/files
  local file=$folder/$3-$4-$arch.pkg.tar.zst
  rm -rf "${files:?}" && mkdir -p "$folder" "$files/usr/share/$3"
  echo "${WORDS:-$4}" >"$files/usr/share/$3/words"
  built=$((built + 1))
  printf '%s\n' "pkgname = $3" "pkgbase = $3" "xdata = pkgtype=pkg" "pkgver = $4" "pkgdesc = made up" "url = x" \
    "builddate = $built" "packager = nobody" "size = 10" "arch = $arch" "license = MIT" "${@:5}" >"$files/.PKGINFO"
  find "$folder" -name "$3-[0-9]*" -delete
  bsdtar -C "$files" --uid 0 --gid 0 --zstd -cf "$file" .PKGINFO usr
  packager --local-user "${SIGNED_BY:-packager}" --detach-sign --output "$file.sig" "$file"
  # As Arch has it: the signature is in the list. asahi-alarm's list has none.
  local signatures=(--include-sigs)
  [[ $2 != "${repositories[0]}" ]] || signatures=()
  repo-add -q "${signatures[@]}" "$folder/$2.db.tar.gz" "$file" >/dev/null 2>&1
}
next_state() { cp -R "$box/upstream/$1" "$box/upstream/$2"; }
# The Arch that is served now. When FOLDER.when names a file, asking for that brings the state behind it.
cat >"$box/upstream.py" <<'PY'
import http.server, os, sys
root = sys.argv[1]
class Asked(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_): pass
    def do_GET(self):
        try:
            name, state = open(root + ".when").read().split()
            if self.path.endswith("/" + name):
                os.remove(root + ".when")
                open(root + ".now", "w").write(state)
        except FileNotFoundError: pass
        super().do_GET()
    def translate_path(self, path):
        return os.path.join(root, open(root + ".now").read().strip(), super().translate_path(path)[len(os.getcwd()) + 1:])
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Asked)
open(root + ".port", "w").write(str(server.server_port))
server.serve_forever()
PY
mkdir "$box/upstream"
now() { echo "$1" >"$box/upstream.now"; }
now one
(cd "$box" && exec python3 upstream.py "$box/upstream") &
other_server=$!
trap 'kill "$other_server" 2>/dev/null || true; tidy' EXIT
for _ in {1..50}; do [[ -s $box/upstream.port ]] || sleep 0.1; done
SKYARCH_UPSTREAM=http://127.0.0.1:$(<"$box/upstream.port")
export SKYARCH_UPSTREAM

for repository in "${repositories[@]}"; do arch_has one "$repository" "of-$repository" 1-1; done
arch_has one core libgraph 1-1 "provides = libgraph.so=7-64"
arch_has one core tool 1-1
# As Asahi's grub: the file is named without the colon, as GitHub wants it.
arch_has one "${repositories[0]}" boot 2:1-1
(
  cd "$box/upstream/one/$arch/${repositories[0]}" || exit
  for end in '' .sig; do mv "boot-2:1-1-$arch.pkg.tar.zst$end" "boot-2.1-1-$arch.pkg.tar.zst$end"; done
  repo-remove -q "${repositories[0]}.db.tar.gz" boot 2>/dev/null
  repo-add -q "${repositories[0]}.db.tar.gz" "boot-2.1-1-$arch.pkg.tar.zst" 2>/dev/null
)
arch_has one extra gtk+ 1:2.0+r3-1
arch_has one extra libc++ 5-1
# As skyarch's Hyprland is, which was the package that broke.
ours() {
  package "$1" hyprland-skyarch "$2" "$2"
  local file=$box/$1/$arch/hyprland-skyarch-$2-$arch.pkg.tar.zst
  echo "depend = libgraph.so=$3-64" >>"$box/files/.PKGINFO"
  bsdtar -C "$box/files" --uid 0 --gid 0 --zstd -cf "$file" .PKGINFO usr
}
ours graph 8-1 7
works "skyarch as it was before the copy" publish graph

# computer NAME CONF: a computer with a root of its own, that has the packages of its pacman.conf's lists.
computer() {
  local as=$box/computers/$1
  mkdir -p "$as"/{root,db,cache}
  rooted pacman --root "$as/root" --dbpath "$as/db" --cachedir "$as/cache" --hookdir "$box/pacman/hooks" --logfile "$as/log" \
    --config "$box/$2.conf" --gpgdir "$box/pacman/gnupg" --noconfirm "${@:3}"
}
# The files of config/pacman and the medium, with the addresses and folders of this trial.
here() {
  sed -E "s|https://r2.skyarch.ai|$R2_BUCKET_URL|; s|/etc/pacman.d|$box/etc|; s|/usr/share/skyarch/pacman|$box/etc/share|
    s|https://github.com/asahi-alarm/.*|$SKYARCH_UPSTREAM/\$arch/\$repo|; s|^Architecture.*|&\nDisableSandbox|; /^(CheckSpace|DownloadUser)/d"
}
mkdir -p "$box/etc/share"
# shellcheck disable=SC2016 # pacman's own
echo "Server = $SKYARCH_UPSTREAM/"'$arch/$repo' >"$box/etc/mirrorlist"
here <"$root/config/pacman/plain-$arch.conf" >"$box/etc/share/plain.conf"
# As it is from the commit on that turns the copy on; before that, what that will say.
skyarch_conf() {
  if grep -qx '\[tested\]' "$root/config/pacman/skyarch.conf"; then
    cat "$root/config/pacman/skyarch.conf"
    return
  fi
  cat <<'END'
[tested]
SigLevel = Required
Server = https://r2.skyarch.ai/arch/$arch

#Include = /usr/share/skyarch/pacman/plain.conf
END
}
skyarch_conf | here >"$box/etc/skyarch.conf"
# An installed system's, from before the copy, and as it is now.
here <"$root/iso/airootfs/etc/pacman.conf" >"$box/before.conf"
sed '/^\[core\]/,$d' "$box/before.conf" >"$box/user.conf"
user() { computer "${who:-somebody}" user "$@"; }
has() { user -Q "$1" 2>/dev/null | cut -d' ' -f2; }
# try_out TIME: what the daily look does, as far as it goes without a system: skyarch is installed anew from a candidate.
try_out() {
  # The lines are those of the containers.
  printf '%s\n' '[options]' "Architecture = $arch" DisableSandbox 'SigLevel = Required DatabaseOptional' \
    "$(source "$root/dev/release/container.sh"; PUBLISHED=$R2_BUCKET_URL ARCH_LIST=arch/candidates/$arch/$1 the_copy)" >"$box/candidate.conf"
  rm -rf "${box:?}/computers/trial"
  computer trial candidate -Sy hyprland-skyarch tool gtk+ libc++
}
# to_try FOLDER WHAT: makes a candidate of what was fetched, and $id is its time.
to_try() {
  sleep 1 # its name is the time
  works "${2:-a candidate}" copy candidate "$arch" "$box/today" ${1:+"$1"}
  id=$(sed -n 's/^candidate=//p' "$box/said")
}
sums() { (cd "$1" && sha256sum tested.*); }

# ------------------------------------------------------------------------------------------------- the first fill

code=0
copy fetch "$arch" "$box/today" 0 >"$box/said" 2>&1 || code=$?
is "a fetch whose time is up says so, to be started again" "$code" 75
of=$(find "$box/upstream/one" -name '*.pkg.tar.zst' | wc -l)
echo 5 >"$store.break"
refused "a first fill that is broken off" "couldn't be brought over" copy fetch "$arch" "$box/today"
rm "${store:?}.break"
is "leaves no list" "$(find "$store/arch" -name 'tested.*' | wc -l)" 0
some=$(find "$copied" -name '*.sig' | wc -l)
((some > 0 && some < of)) || fail "it was broken off after $some of $of"
before=$(cd "$copied" && for sig in *.sig; do echo "${sig%.sig}"; done)
: >"$store.log"
works "the next one goes on" copy fetch "$arch" "$box/today"
while read -r name; do
  if grep -qF "PUT bucket arch/$arch/$name public" "$store.log"; then fail "$name was uploaded twice"; fi
done <<<"$before"
ok "and uploads nothing again of what was there"
is "all of Arch is there" "$(find "$copied" -name '*.pkg.tar.zst' | wc -l)" "$of"
works "once more there is nothing to fetch" copy fetch "$arch" "$box/today"
grep -q ": 0 of $of packages" "$box/said" || fail "nothing to fetch"

to_try
refused "computers don't see it" "" user -Sy
: >"$store.log"
works "skyarch works with it" try_out "$id"
# Its packages aren't with Arch's yet, and are smaller than the page that says so.
is "and none of its packages is asked for where it isn't yet" "$(grep -c "GET public arch/$arch/.*skyarch" "$store.log")" 0
works "it becomes the tested list" copy promote "$arch" "$id"
works "that again changes nothing" copy promote "$arch" "$id"
works "a computer takes it" user -Sy
works "and installs skyarch and packages of Arch from one list" user -S hyprland-skyarch tool gtk+ libc++ boot
is "of that version" "$(has gtk+)" 1:2.0+r3-1
works "and finds files" user -Fy
user -Fl gtk+ >"$box/said" 2>&1
grep -q usr/share/gtk+/words "$box/said" || fail "which files gtk+ has"

# --------------------------------------------------------------------------------- Arch changes a library: 2026-12-29

next_state one two
arch_has two core libgraph 2-1 "provides = libgraph.so=8-64"
arch_has two core tool 2-1
now two
before=$(sums "$copied")
works "the next day's Arch" copy fetch "$arch" "$box/today"
to_try
broken=$id
refused "skyarch doesn't work with it" "libgraph.so=7-64" try_out "$broken"
is "the tested list is the same, byte for byte" "$(sums "$copied")" "$before"
works "a computer has nothing to do" user -Syu
is "and keeps what works" "$(has libgraph) $(has tool)" "1-1 1-1"
who=new
works "a new one is installed from the same" user -Sy hyprland-skyarch tool
unset who

# Arch's own lists beside the tested one: pacman takes from them what that hasn't, and a library that nobody tried with it.
next_state two two-new
arch_has two-new core brandnew 1-1 "depend = tool>=2"
now two-new
versions() { computer "$1" "$2" -Q | tr '\n' ' '; }
works "a computer whose pacman.conf is from before the copy" computer before before -Sy hyprland-skyarch tool
works "takes a brand-new package from Arch" computer before before -S brandnew
is "and with it what nobody tried" "$(versions before before)" "brandnew 1-1 hyprland-skyarch 8-1 libgraph 1-1 tool 2-1 "
works "one that was installed since" computer since user -Sy hyprland-skyarch tool
refused "gets it when the tested list has it" "target not found: brandnew" computer since user -S brandnew
is "and has what was tried" "$(versions since user)" "hyprland-skyarch 8-1 libgraph 1-1 tool 1-1 "
# What skyarch-config names to who has the file of before.
only_tested="$root/config/pacman/only-tested"
sources() { pacman-conf --config "$box/$1.conf" --repo-list | tr '\n' ' '; }
cp "$box/before.conf" "$box/put-right.conf"
works "what is there for that" "$only_tested" "$box/put-right.conf"
is "puts the file right" "$(sources put-right)" "tested "
is "and keeps the one of before" "$(cat "$box/put-right.conf.before-skyarch")" "$(<"$box/before.conf")"
works "a second time" "$only_tested" "$box/put-right.conf"
is "it does nothing" "$(cat "$box/put-right.conf.before-skyarch")" "$(<"$box/before.conf")"
works "there" computer put-right put-right -Sy hyprland-skyarch tool
refused "it is as with a new one" "target not found: brandnew" computer put-right put-right -S brandnew
# Files that people have changed: lists of their own right below Arch's, some without a line between, and ours at the very end.
{
  sed '/^Include.*skyarch/d' "$box/before.conf"
  printf '[mine]\nServer = file:///mine\n   \n  [multilib]\n\n  Include = %s\n[options]\nColor\n[other]\nServer = file:///other\n[extra-testing]\nServer = file:///x\n' "$box/etc/mirrorlist"
  grep '^Include.*skyarch' "$box/before.conf"
} >"$box/changed.conf"
works "in a file with more" "$only_tested" "$box/changed.conf"
wanted="mine other tested "
[[ $arch != aarch64 ]] || wanted="mine multilib other extra-testing tested "
is "what is the person's own stays" "$(sources changed)" "$wanted"
grep -qx Color "$box/changed.conf" || fail "and their settings"
# Where nothing would be left, as skyarch.conf is from before the copy.
sed '/^Include.*skyarch/d' "$box/before.conf" >"$box/without.conf"
cp "$box/without.conf" "$box/without"
refused "without the tested list" "no list with Arch's packages but these" "$only_tested" "$box/without.conf"
is "a file isn't changed" "$(<"$box/without.conf")" "$(<"$box/without")"
# What skyarch-config says when it is updated, by the lists that pacman has then.
told() {
  (
    pacman-conf() { printf '%s\n' "${names[@]}"; }
    # shellcheck source=packaging/arch/skyarch-desktop/skyarch-config.install
    source "$root/packaging/arch/skyarch-desktop/skyarch-config.install"
    names=("$@")
    post_upgrade
  )
}
is "nothing is said where all is right" "$(told tested own)$(told skyarch core extra)" ""
[[ $(told tested own multilib) == *"sudo /usr/lib/skyarch/only-tested"* ]] || fail "nor of Arch's lists beside the tested one"
[[ $(told skyarch own) == *"no list with Arch's packages"* ]] || fail "nor that there is no Arch, as after going back to an older skyarch-config"
grep -q 'install -Dm755 pacman/only-tested "$pkgdir/usr/lib/skyarch/only-tested"' "$root/packaging/arch/skyarch-desktop/PKGBUILD" ||
  fail "what is named there isn't in the package"

# And back to plain Arch, also when the tested list is gone.
mv "$copied/tested.db" "$box/away"
refused "without the tested list there is nothing to update from" "failed to synchronize all databases" computer since user -Syy
cp "$box/etc/skyarch.conf" "$box/tested-only"
sed -i '/^\[tested\]/,/^$/s/^./#&/; s/^#Include/Include/' "$box/etc/skyarch.conf"
is "plain Arch is one other line in skyarch.conf" "$(pacman-conf --config "$box/user.conf" --repo-list | tr '\n' ' ')" \
  "skyarch ${repositories[*]} "
works "which takes Arch from its mirrors" computer since user -Sy brandnew
is "as before the copy" "$(versions since user)" "brandnew 1-1 hyprland-skyarch 8-1 libgraph 1-1 tool 2-1 "
works "where the file of before is, it goes as well" computer before before -Sy
grep -q "already registered" "$box/said" || fail "pacman said nothing of what is named twice"
mv "$box/tested-only" "$box/etc/skyarch.conf"
mv "$box/away" "$copied/tested.db"
works "and forth again" computer since user -Syu
now two

# The release that puts it right is built for the candidate, and tried with it.
ours rebuilt 8-1.1 8
rm -rf "${box:?}/today"
works "the Arch that it was built for" copy base "$arch" "$box/today" "$broken"
to_try "$box/rebuilt" "a candidate of that and the package that was built again"
is "the package isn't among the others yet" "$(find "$copied" "$published" -name 'hyprland-skyarch-8-1.1*' | wc -l)" 0
works "they work together" try_out "$id"
is "and still nobody has another list" "$(sums "$copied")" "$before"
# While it is replaced, a computer that asks all the time gets the old one or the new one, or refuses.
mkdir -p "$box/computers/asks/seen"
(
  for n in {1..400}; do
    [[ ! -e $box/enough ]] || break
    computer asks user -Syy >/dev/null 2>&1 || continue
    cp "$box/computers/asks/db/sync/tested.db" "$box/computers/asks/seen/$n"
  done
) &
asks=$!
sleep 1
works "both go out at once" copy promote "$arch" "$id"
sleep 1
touch "$box/enough"
wait "$asks"
kinds=$(for seen in "$box"/computers/asks/seen/*; do
  bsdtar -xOf "$seen" 'libgraph-*/desc' 'hyprland-skyarch-*/desc' | sed -n '/%VERSION%/{n;p}' | sort | tr '\n' ' '
  echo
done | sort | uniq -c)
echo "   what it got meanwhile:"$'\n'"$kinds"
if grep -vE ' (1-1 8-1|2-1 8-1.1) $' <<<"$kinds"; then fail "a computer got a mix"; fi
is "never one without the other" "$(wc -l <<<"$kinds")" 2
works "a computer updates" user -Syu
is "to both" "$(has libgraph) $(has hyprland-skyarch)" "2-1 8-1.1"
works "then they are published by themselves, for plain Arch" publish rebuilt
refused "a candidate of before that isn't taken any more" "is another one now" copy promote "$arch" "$broken"
now one
works "a mirror that shows an old Arch" copy fetch "$arch" "$box/today"
refused "is found out" "a step back" copy candidate "$arch" "$box/today"

# ------------------------------------------------------------------------------- the mirror changes while it is read

next_state two three
arch_has three core tool 3-1
next_state three four
arch_has four core tool 4-1
rm "${box:?}/upstream/three/$arch/core/tool-3-1-$arch.pkg.tar.zst"
now three
echo "tool-3-1-$arch.pkg.tar.zst four" >"$box/upstream.when"
works "a package that is replaced after its list was read" copy fetch "$arch" "$box/today"
grep -q "were replaced meanwhile" "$box/said" || fail "it wasn't replaced"
to_try
works "is there in the version of the next list" try_out "$id"
is "and in no other" "$(computer trial candidate -Q tool)" "tool 4-1"
works "that is taken" copy promote "$arch" "$id"

# ------------------------------------------------------------------------------------------- what computers have already

arch_has elsewhere core tool 9-1
works "a computer with a newer package, from before the copy" user -U "$box/upstream/elsewhere/$arch/core/tool-9-1-$arch.pkg.tar.zst"
works "updates the others" user -Syu
grep -q "tool: local (9-1) is newer than tested (4-1)" "$box/said" || fail "pacman said nothing of it"
is "and leaves that" "$(has tool) $(has libgraph)" "9-1 2-1"
next_state four five
arch_has five core tool 10-1
now five
works "once Arch's list is further" copy fetch "$arch" "$box/today"
to_try
works "and tested" copy promote "$arch" "$id"
works "the computer goes on with it" user -Syu
is "with that package too" "$(has tool)" 10-1

# --------------------------------------------------------------------------------------------- what isn't as it should be

next_state five six
SIGNED_BY=stranger arch_has six extra odd 1-1
WORDS="made anew" arch_has six core tool 10-1
now six
works "a package of a stranger, and one that was made anew" copy fetch "$arch" "$box/today"
grep -q "odd is left out" "$box/said" || fail "the stranger's"
grep -q "made 10-1 anew" "$box/said" || fail "the one made anew"
to_try
works "the list that comes of it" copy promote "$arch" "$id"
works "is taken by a computer" user -Sy
refused "hasn't the stranger's" "target not found: odd" user -S odd
rm -rf "${box:?}/computers/somebody/cache"
works "and has the one that was there" user -S tool
next_state six seven
arch_has seven core tool 11-1
printf x | dd of="$box/upstream/seven/$arch/core/tool-11-1-$arch.pkg.tar.zst" bs=1 seek=100 conv=notrunc status=none
now seven
refused "a package that arrives with other content never gets in" "the mirror doesn't have" copy fetch "$arch" "$box/today"
is "it isn't there" "$(find "$copied" -name 'tool-11-1*' | wc -l)" 0

now five
cp -R "$store" "$box/before-tampering"
mkdir "$box/other-list" && cp "$copied/tested.db" "$box/other-list/tested.db.tar.zst"
repo-add -q "$box/other-list/tested.db.tar.zst" "$box/upstream/elsewhere/$arch/core/"*.zst 2>/dev/null
cp "$box/other-list/tested.db.tar.zst" "$copied/tested.db"
refused "a computer refuses a list that somebody else made" "invalid or corrupted database" user -Syy
refused "and so does the next day" "isn't signed by us" copy fetch "$arch" "$box/today"
rm -rf "${store:?}" && cp -R "$box/before-tampering" "$store"

next_state six eight
arch_has eight core tool 12-1
now eight
works "another day" copy fetch "$arch" "$box/today"
to_try
# The list is saved with four uploads, and two of its own four arrive.
echo 6 >"$store.break"
refused "a switch that is broken off in the middle" "" copy promote "$arch" "$id"
rm "${store:?}.break"
user -Syy >"$box/said" 2>&1 || true
echo "   what a computer says then: $(grep -i error "$box/said" | head -1)"
works "is finished by doing it again" copy promote "$arch" "$id"
works "and computers go on" user -Syyu
is "with the new one" "$(has tool)" 12-1

# Two runs at once, and Arch makes a package anew in between: the one deletes what the other has just fetched and not
# listed yet, and brings the new one.
next_state eight eight-a
arch_has eight-a core tool 12-2
now eight-a
works "a package that one run fetches" copy fetch "$arch" "$box/today"
rm "$copied/tool-12-2-"*
next_state eight-a eight-b
WORDS="made anew" arch_has eight-b core tool 12-2
now eight-b
works "and another run in its other content" copy fetch "$arch" "$box/today-too"
before=$(sums "$copied")
to_try
refused "a list that says something else of it than is there isn't taken" "other content than the list says" copy promote "$arch" "$id"
is "and the tested list stays" "$(sums "$copied")" "$before"
rm "$copied/tool-12-2-"*
# Arch may get a package of the same name as one of ours.
next_state eight eight-c
arch_has eight-c extra skyarch-git 99-1
now eight-c
works "a package of Arch's with a name of ours" copy fetch "$arch" "$box/today"
is "doesn't take the place of ours in the copy" "$(find "$copied" -name 'skyarch-git-99-1*' | wc -l)" 0
now eight
works "the Arch of before" copy fetch "$arch" "$box/today"

# ------------------------------------------------------------------------------------------------------ back, by hand

# times FOLDER: the lists in it by their times, the oldest first.
times() { find "$store/arch/$1/$arch" -name tested.db -printf '%h\n' | sed 's/.*\///' | sort; }
works "the tested lists there were" copy lists "$arch"
works "going back to one of them" copy back "$arch" "$(times lists | tail -3 | head -1)"
works "a computer takes it" user -Syy
is "and it offers the version of then" "$(user -Si tool | sed -n 's/^Version *: //p')" 10-1
works "with nothing to do" user -Syu
is "as it keeps its own" "$(has tool)" 12-1
to_try "" "the next day"
works "passes" copy promote "$arch" "$id"
grep -q "it passed, but the tested list is held" "$box/said" || fail "it isn't held"
works "until it is told to go on" copy go-on "$arch"
works "then it is taken" copy promote "$arch" "$id"

# ---------------------------------------------------------------------------------------------------------- tidying up

# Two months later: files put there long ago, and lists of those days.
earlier() { date -u -d "$(sed -E 's/(....)(..)(..)T(..)(..)(..)Z/\1-\2-\3 \4:\5:\6/' <<<"$1") UTC - $2 days" +%Y%m%dT%H%M%SZ; }
last=$(times lists | tail -1)
for name in $(times lists); do
  # The last one came only ten days ago, so the one before was in use until then.
  if [[ $name == "$last" ]]; then days=10; else days=60; fi
  mv "$store/arch/lists/$arch/$name" "$store/arch/lists/$arch/$(earlier "$name" "$days")"
done
for name in $(times candidates); do mv "$store/arch/candidates/$arch/$name" "$store/arch/candidates/$arch/$(earlier "$name" 60)"; done
find "$store" -type f -exec touch -d '60 days ago' {} +
next_state eight nine
arch_has nine core tool 13-1
now nine
works "a day two months later" copy fetch "$arch" "$box/today"
to_try
# What isn't under arch/ mustn't change at all.
rest() { (cd "$store" && find . -type f ! -path './arch/*' -exec sha256sum {} + | sort -k2); }
packages_there() { find "$copied" -name '*.pkg.tar.zst*' | sort; }
before=$(rest)
packages=$(packages_there)
kept=$(times lists | tail -1)
# With their times, as those say how old a package is.
cp -a "$store" "$box/before-tidying"
rm "${store:?}/arch/lists/$arch/$kept/tested.db"
works "a list that can't be read" copy promote "$arch" "$id"
grep -q "nothing old was deleted" "$box/said" || fail "it was tidied up without that list"
is "keeps every package where it is" "$(packages_there)" "$packages"
# After months without a promotion much of it is old. That needs a person.
rm -rf "${store:?}" && cp -a "$box/before-tidying" "$store"
for n in {1..200}; do echo old >"$copied/old-$n-1-any.pkg.tar.zst"; done
touch -d '60 days ago' "$copied"/old-*
packages=$(packages_there)
works "when much would go" copy promote "$arch" "$id"
grep -q "of packages would go" "$box/said" || fail "it was tidied up by itself"
works "it is shown on demand" copy tidy "$arch"
grep -q "^arch/$arch/old-200-1-any.pkg.tar.zst$" "$box/said" || fail "what would go"
if grep -q "^arch/$arch/\(tool-1[023]-1-\|skyarch-git\)" "$box/said"; then fail "what stays was shown too"; fi
count=$(sed -n "s/^To delete them: arch tidy $arch //p" "$box/said")
refused "and nothing goes with another number" "look at them again" copy tidy "$arch" "$((count - 1))"
is "or without one" "$(packages_there)" "$packages"
mkdir "$box/away" && mv "$copied"/tested.* "$box/away/"
refused "nor without a tested list" "there is no tested list" copy tidy "$arch" "$count"
mv "$box"/away/tested.* "$copied/"
# As while another job puts up a list. Who only reads waits for nobody, so it mustn't write there.
mv "$copied/tested.db" "$box/away/"
works "it is shown also while a list is half there" copy tidy "$arch"
[[ ! -e $copied/tested.db ]] || fail "reading put up a list"
works "and a candidate is made" copy candidate "$arch" "$box/today"
[[ ! -e $copied/tested.db ]] || fail "a candidate put up a list"
mv "$box/away/tested.db" "$copied/"
count=$(copy tidy "$arch" | sed -n "s/^To delete them: arch tidy $arch //p")
works "with the number it goes" copy tidy "$arch" "$count"
is "but for what lists name" "$(cd "$copied" && echo old-* tool-*.zst)" \
  "old-* tool-10-1-$arch.pkg.tar.zst tool-12-1-$arch.pkg.tar.zst tool-13-1-$arch.pkg.tar.zst"
is "and for all that isn't the copy's" "$(rest)" "$before"
rm -rf "${store:?}" && cp -a "$box/before-tidying" "$store"
works "with all lists it is tidied up" copy promote "$arch" "$id"
grep -q "are deleted" "$box/said" || fail "it wasn't tidied up"
echo "   $(grep "are deleted" "$box/said")"
is "what no list of the last weeks names is gone" \
  "$(cd "$copied" && echo tool-*.zst)" "tool-10-1-$arch.pkg.tar.zst tool-12-1-$arch.pkg.tar.zst tool-13-1-$arch.pkg.tar.zst"
is "and old lists and candidates" "$(times lists | wc -l) $(times candidates | wc -l)" "3 1"
is "and nothing else: skyarch's own packages, lists and images" "$(rest)" "$before"
who=later
works "all packages of the list are there" user -Syw "${names[@]}" libgraph tool gtk+ libc++
who=older
mkdir -p "$box/computers/older/db/sync"
cp "$store/arch/lists/$arch/$kept/tested.db"{,.sig} "$box/computers/older/db/sync/"
works "and those of the list before, for who hasn't looked since" user -Sw tool libgraph hyprland-skyarch
unset who

kill "$other_server"
trap tidy EXIT
unset SKYARCH_UPSTREAM SKYARCH_PATIENCE SKYARCH_WORK SKYARCH_UPSTREAM_KEYS
