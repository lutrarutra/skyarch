#!/bin/bash
# Runs skyarch-release beside the secrets, in a container of Arch: gpg, curl, repo-add and vercmp are of an image that is
# named by its sum, and nothing is installed into it. It is built before, in a step without secrets:
#   cargo build --release --locked -p skyarch-release
#   dev/release/in-arch.sh TASK…
# Take a newer image now and then, for what was put right in those programs (docs/release.md).
set -euo pipefail

image=archlinux:base-devel-20261220.0.641360@sha256:754e5935939a70ad97ee24578ecab61bd0d04575d9d6ad0a4063bda57c825d36

# Named only: docker takes their values from its own surroundings, so they are on no command line. /tmp is in memory,
# as the key is unlocked there.
secrets=(--env R2_ACCOUNT_ID --env R2_BUCKET --env R2_BUCKET_URL --env R2_ACCESS_KEY_ID --env R2_SECRET_ACCESS_KEY
  --env SKYARCH_SIGNING_KEY --env SKYARCH_NEVER)
exec docker run --rm --tmpfs /tmp "${secrets[@]}" --volume "$PWD:/source:ro" --workdir /source "$image" \
  target/release/skyarch-release "$@"
