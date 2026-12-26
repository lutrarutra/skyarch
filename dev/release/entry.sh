#!/bin/bash
# The entry under Releases on GitHub for what was published, and its tag: docs/release.md. Run in a clone with the whole
# history. What the commits say is only ever text here: it goes through files, never into a command.
#
#   entry.sh write FOLDER COMMIT COMPUTERS    FOLDER/tag, commit, computers and text.md. COMPUTERS: Macs, PCs or Macs and PCs
#   entry.sh put FOLDER                       makes the tag and the entry of it. Needs gh and GH_TOKEN, which `write` doesn't
#
# Both may be run again. An entry that is there stays as it is, but for the computers it is for.
set -euo pipefail
export LC_ALL=C.UTF-8

repository=${GITHUB_REPOSITORY:-lutrarutra/skyarch}
address=${GITHUB_SERVER_URL:-https://github.com}/$repository
most=50

stop() {
  echo "${GITHUB_ACTIONS:+::error::}$1" >&2
  exit 1
}

# plain: commit subjects on stdin as list items, in which nothing means anything to GitHub: no formatting, no links to
# pull requests or elsewhere, nobody who gets a message. Without e-mail addresses.
plain() {
  sed -E \
    -e 's/[[:cntrl:]]//g' \
    -e 's/[^[:space:]<>]+@[^[:space:]<>]+\.[[:alnum:]-]+/(address)/g' \
    -e 's/^(.{200}).+$/\1…/' \
    -e 's/&/\&amp;/g; s/</\&lt;/g; s/>/\&gt;/g' \
    -e 's/[][\\`*_~|$!()]/\\&/g' \
    -e 's/([@#])/\1<!-- -->/g; s#://#:<!-- -->//#g; s/^/- /'
}

for_line() { echo "For **$1**. How to get it: [skyarch.ai/download](https://skyarch.ai/download)"; }

write() {
  local folder=$1 commit computers=$3 number tag last='' last_number=0 other changes
  case $computers in Macs | PCs | 'Macs and PCs') ;; *) stop "for which computers?" ;; esac
  commit=$(git rev-parse --verify --end-of-options "$2^{commit}")
  # As the packages have it, without the commit, and with a - instead of the dot.
  tag=$(bash "$(dirname "$0")/../../packaging/version.sh" "$commit") || stop "no version"
  tag=${tag%.g*} number=${tag##*.r}
  tag=v${tag%.r*}-r$number
  [[ $tag =~ ^v[0-9]+(\.[0-9]+)+-r[0-9]+$ ]] || stop "$tag isn't a version"

  # The release before: the highest number among the tags on the way here.
  while read -r other; do
    [[ $other =~ ^v[0-9.]+-r([0-9]+)$ ]] || continue
    if ((BASH_REMATCH[1] > last_number && BASH_REMATCH[1] < number)); then
      last=$other last_number=${BASH_REMATCH[1]}
    fi
  done < <(git tag --list 'v*-r*' --merged "$commit")

  mkdir -p "$folder"
  {
    for_line "$computers"
    echo
    echo 'This is a development version. Please read the [known risks]('"$address/blob/$tag/SECURITY.md#known-risks"') first.'
    echo
    if [[ -z $last ]]; then
      echo 'The first release.'
    else
      echo "## Changes since $last"
      echo
      git log --no-merges --format=%s "$last..$commit" >"$folder/subjects"
      changes=$(wc -l <"$folder/subjects")
      head -n "$most" "$folder/subjects" | plain
      if ((changes > most)); then echo "- and $((changes - most)) more"; fi
      echo
      echo "[All changes]($address/compare/$last...$tag)"
    fi
    echo
    echo 'The packages come through `pacman` and are not attached here. The source of exactly this version is below.'
  } >"$folder/text.md"
  rm -f "$folder/subjects"
  echo "$tag" >"$folder/tag"
  echo "$commit" >"$folder/commit"
  echo "$computers" >"$folder/computers"
}

put() {
  local folder=$1 tag commit computers there kind='' now
  tag=$(<"$folder/tag") commit=$(<"$folder/commit") computers=$(<"$folder/computers")

  # What it is on, if it is there. All that begin like it are told.
  there=$(gh api "repos/$repository/git/matching-refs/tags/$tag" \
    --jq ".[] | select(.ref == \"refs/tags/$tag\") | .object | .type + \" \" + .sha")
  if [[ $there ]]; then
    read -r kind there <<<"$there"
    # One made by hand may have a message, and names the commit in it.
    [[ $kind != tag ]] || there=$(gh api "repos/$repository/git/tags/$there" --jq .object.sha)
    [[ $there == "$commit" ]] || stop "the tag $tag is on $there, not on $commit"
  fi

  # A list, as one that isn't there can't be told from one that can't be asked for otherwise.
  there=$(gh release list --repo "$repository" --limit 1000 --json tagName --jq ".[] | select(.tagName == \"$tag\") | .tagName")
  if [[ -z $there ]]; then
    # GitHub refuses a commit by name once main has other workflow files. With the tag there already
    # (git push origin COMMIT:refs/tags/TAG, then `put` by hand), it needs none.
    local on=(--target "$commit")
    [[ -z $kind ]] || on=(--verify-tag)
    gh release create "$tag" --repo "$repository" "${on[@]}" --title "skyarch ${tag#v}" --prerelease \
      --notes-file "$folder/text.md"
    return
  fi
  # The same commit again: for the other computers, or for a new library.
  gh release view "$tag" --repo "$repository" --json body --jq .body >"$folder/there.md"
  now=$(sed -nE 's/^For \*\*(Macs|PCs|Macs and PCs)\*\*\..*/\1/p' "$folder/there.md" | head -n 1)
  if [[ -z $now || $now == "$computers" || $now == 'Macs and PCs' ]]; then
    echo "$tag has its entry already."
    return
  fi
  sed -E 's/^For \*\*(Macs|PCs)\*\*\./For **Macs and PCs**./' "$folder/there.md" >"$folder/text.md"
  gh release edit "$tag" --repo "$repository" --notes-file "$folder/text.md"
}

case ${1:-}/$# in
  write/4) write "${@:2}" ;;
  put/2) put "$2" ;;
  *) sed -n '2,/^set/s/^# \?//p' "$0" && exit 2 ;;
esac
