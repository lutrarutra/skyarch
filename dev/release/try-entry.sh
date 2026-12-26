#!/bin/bash
# Tries dev/release/entry.sh with made-up repositories and a stand-in for gh: nothing leaves the computer. A few seconds.
# It needs git and jq.
set -euo pipefail

entry=$(cd "$(dirname "$0")" && pwd)/entry.sh
box=$(mktemp -d)
trap 'rm -rf "$box"' EXIT
unset GITHUB_ACTIONS GITHUB_SERVER_URL
export GITHUB_REPOSITORY=somebody/skyarch HOME=$box GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=a GIT_COMMITTER_NAME=a GIT_AUTHOR_EMAIL=a@example.com GIT_COMMITTER_EMAIL=a@example.com

ok() { echo "ok: $1"; }
fail() {
  echo "NOT OK: $1" >&2
  sed 's/^/    /' "$box/out/text.md" >&2 || true
  exit 1
}
is() { if [[ $2 == "$3" ]]; then ok "$1"; else fail "$1: $2 instead of $3"; fi; }
has() { if grep -qxF -- "$2" "$box/out/text.md"; then ok "$1"; else fail "$1: no line $2"; fi; }
hasnt() { if grep -qE -- "$2" "$box/out/text.md"; then fail "$1"; else ok "$1"; fi; }

# GitHub, in a folder: tags/NAME has the kind and the commit, entries/NAME the text, log what was changed.
mkdir -p "$box/bin" "$box/hub/tags" "$box/hub/entries"
cat >"$box/bin/gh" <<'GH'
#!/bin/bash
set -euo pipefail
hub=$HOME/hub
# after NAME ARGUMENT…: what follows it.
after() { local name=$1; shift; while [[ $1 != "$name" ]]; do shift; done; echo "$2"; }
filter=$([[ " $* " != *" --jq "* ]] || after --jq "$@")
case "$1 $2" in
  "api repos/somebody/skyarch/git/matching-refs/tags/"*) (cd "$hub/tags" && for tag in "${2##*/}"*; do
      [[ ! -e $tag ]] || jq -n --arg ref "refs/tags/$tag" --arg on "$(<"$tag")" \
        '{ref: $ref, object: ($on | split(" ") | {type: .[0], sha: .[1]})}'
    done) | jq -s . | jq -r "$filter" ;;
  "api repos/somebody/skyarch/git/tags/"*) jq -Rn '{object: {sha: input}}' "$hub/annotated" | jq -r "$filter" ;;
  "release list") [[ ! -e $hub/broken ]] || { echo "HTTP 502" >&2; exit 1; }; 
    ls "$hub/entries" | jq -Rn '[inputs | {tagName: .}]' | jq -r "$filter" ;;
  "release view") jq -Rs '{body: .}' "$hub/entries/$3" | jq -r "$filter" ;;
  "release create")
    [[ ! -e $hub/entries/$3 ]] || exit 1
    [[ " $* " == *" --prerelease "* ]]
    [[ -e $hub/tags/$3 ]] || echo "commit $(after --target "$@")" >"$hub/tags/$3"
    cp "$(after --notes-file "$@")" "$hub/entries/$3"
    echo "create $3" >>"$hub/log" ;;
  "release edit")
    cp "$(after --notes-file "$@")" "$hub/entries/$3"
    echo "edit $3" >>"$hub/log" ;;
  *) echo "gh $*?" >&2; exit 1 ;;
esac
GH
chmod +x "$box/bin/gh"
export PATH=$box/bin:$PATH
log() { tail -n 1 "$box/hub/log"; }
logged() { wc -l <"$box/hub/log"; }

git init --quiet --initial-branch main "$box/repo"
cd "$box/repo"
printf '[workspace.package]\nversion = "0.0.1"\n\n[other]\nversion = "9"\n' >Cargo.toml
git add Cargo.toml
commit() { git commit --quiet --allow-empty --cleanup=verbatim --message "$1"; }
commit "One"
commit "Two"

"$entry" write "$box/out" HEAD Macs
is "the tag is the packages' version" "$(<"$box/out/tag")" v0.0.1-r1501
has "the first release is a sentence" "The first release."
hasnt "and no list" "^- |compare"
has "it says for which computers" "For **Macs**. How to get it: [skyarch.ai/download](https://skyarch.ai/download)"
"$entry" put "$box/out" >/dev/null
is "it is made" "$(log)" "create v0.0.1-r1501"
is "its tag is on that commit" "$(<"$box/hub/tags/v0.0.1-r1501")" "commit $(git rev-parse HEAD)"
git tag v0.0.1-r1501

"$entry" write "$box/out" HEAD Macs
has "the same commit again isn't its own release before" "The first release."
"$entry" put "$box/out" >/dev/null
is "and changes nothing" "$(logged)" 1
echo "By hand." >>"$box/hub/entries/v0.0.1-r1501"
"$entry" write "$box/out" HEAD PCs
"$entry" put "$box/out" >/dev/null
is "for PCs too, the entry says so" "$(sed -n 's/\. How.*//p' "$box/hub/entries/v0.0.1-r1501")" "For **Macs and PCs**"
is "and keeps what was written by hand" "$(grep -c "^By hand\.$" "$box/hub/entries/v0.0.1-r1501")" 1
"$entry" put "$box/out" >/dev/null
is "once" "$(logged)" 2

# shellcheck disable=SC2016
odd=('$(touch '"$box"'/bad) `touch '"$box"'/bad`; "x" '"'y'" '@somebody closes #12, see other/repo#3'
  'From Jane <jane.doe+x@example.com>, or mail bob@example.org' '<img src=x onerror=1> [link](https://example.com) ![p](q)'
  '::error::not a command' '- **bold** _it_ | \ ~~no~~' $'\e[31mred' '--help' '%s %n \1 &' 'Größe: 5 € 日本')
for subject in "${odd[@]}"; do commit "$subject"; done
git switch --quiet --create side HEAD~1
commit "On the side"
git switch --quiet main
git merge --quiet --no-ff --message "Merge: the side" side
commit "$(printf 'ä%.0s' {1..300})"
# Neither of these is a release.
git tag v0.0.1-rc && git tag v0.0.1-r1502x && git tag nightly
"$entry" write "$box/out" HEAD "Macs and PCs"
is "a later one has a higher tag" "$(<"$box/out/tag")" v0.0.1-r1514
has "it says since when" "## Changes since v0.0.1-r1501"
has "with a link to all" "[All changes](https://github.com/somebody/skyarch/compare/v0.0.1-r1501...v0.0.1-r1514)"
is "one line for each change, but for the merge" "$(grep -c '^- ' "$box/out/text.md")" 12
if [[ -e $box/bad ]]; then fail "a subject was run"; else ok "no subject is run"; fi
hasnt "nobody gets a message, and no number is a link" '^- .*[@#][[:alnum:]]'
has "no address of anybody's" '- From Jane &lt;\(address\)&gt;, or mail \(address\)'
hasnt "no picture, link or HTML of a subject's" '<img|^- .*(://|\]\(|!\[)'
hasnt "no control characters" $'\e'
has "other languages stay" '- Größe: 5 € 日本'
is "a long one is cut" "$(sed -n 's/^- \(ä*…\)$/\1/p' "$box/out/text.md" | wc -m)" 202

git tag v0.0.1-r1514
sed -i 's/0\.0\.1/0.1.0/' Cargo.toml && git commit --quiet --all --message "A new version"
for number in {1..60}; do commit "Change $number"; done
"$entry" write "$box/out" HEAD Macs
is "a new version" "$(<"$box/out/tag")" v0.1.0-r1575
has "the last release is the nearest by its number" "## Changes since v0.0.1-r1514"
has "a long list ends" "- and 11 more"
"$entry" write "$box/out" v0.0.1-r1501 Macs
has "a tag that comes after isn't the one before" "The first release."

"$entry" write "$box/out" HEAD Macs
# One whose name only begins like it.
echo "commit 1" >"$box/hub/tags/v0.1.0-r15750"
echo "commit $(git rev-parse HEAD~1)" >"$box/hub/tags/v0.1.0-r1575"
if "$entry" put "$box/out" 2>/dev/null; then fail "a tag on another commit was taken"; else ok "a tag on another commit is refused"; fi
echo "tag 123" >"$box/hub/tags/v0.1.0-r1575"
git rev-parse HEAD >"$box/hub/annotated"
touch "$box/hub/broken"
if "$entry" put "$box/out" 2>/dev/null; then fail "a failure of GitHub's went unseen"; else ok "a failure of GitHub's is one here"; fi
is "and nothing was made" "$(logged)" 2
rm "$box/hub/broken"
"$entry" put "$box/out" >/dev/null
is "with the tag there already, one made by hand, the entry is made" "$(log)" "create v0.1.0-r1575"
echo "All as it should be."
