#!/bin/bash
# Runs skyarch-release beside the secrets, in a container of Arch: gpg, curl, repo-add and vercmp are of an image that is
# named by its sum, and nothing is installed into it. It is built before, in a step without secrets:
#   cargo build --release --locked -p skyarch-release
#   dev/release/in-arch.sh TASK…
# Without secrets: the keys that the packages of an Arch are signed with, into the folder `keys` of SKYARCH_WORK:
#   dev/release/in-arch.sh keys x86_64|aarch64
# SKYARCH_WORK: a folder for what is large, which the program finds as /work; with Arch's keys in `keys`, if they are asked.
# Take a newer image now and then, for what was put right in those programs (docs/release.md).
set -euo pipefail

image=archlinux:base-devel-20261220.0.641360@sha256:754e5935939a70ad97ee24578ecab61bd0d04575d9d6ad0a4063bda57c825d36

if [[ $1 == keys ]]; then
  exec docker run --rm --volume "$PWD:/source:ro" --volume "${SKYARCH_WORK:?}:/work" "$image" \
    bash /source/dev/release/upstream-keys.sh "$2" /work/keys
fi

# Named only: docker takes their values from its own surroundings, so they are on no command line. /tmp is in memory,
# as the key is unlocked there.
secrets=(--env R2_ACCOUNT_ID --env R2_BUCKET --env R2_BUCKET_URL --env R2_ACCESS_KEY_ID --env R2_SECRET_ACCESS_KEY
  --env SKYARCH_SIGNING_KEY --env SKYARCH_NEVER)
work=()
if [[ ${SKYARCH_WORK:-} ]]; then
  work=(--volume "$SKYARCH_WORK:/work" --env SKYARCH_WORK=/work --env SKYARCH_UPSTREAM_KEYS=/work/keys)
fi
exec docker run --rm --tmpfs /tmp "${secrets[@]}" "${work[@]}" --volume "$PWD:/source:ro" --workdir /source "$image" \
  target/release/skyarch-release "$@"
