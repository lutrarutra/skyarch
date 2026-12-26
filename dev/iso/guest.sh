# Runs in the trial's virtual PC, as root: does what trial.py says over a port of the virtual PC, and answers. Nothing of
# it is on the medium or an installed system: the virtual PC's firmware hands it to systemd as a credential
# (systemd-debug-generator(8)), which a real PC has nobody for.
#
# A line of the port is a number and a script in base64; the answer is the number, how it ended, and what it said.
# It speaks first, as number 0: before that the firmware has the port open, and would take what is sent.
# shellcheck shell=bash

port=/dev/virtio-ports/skyarch-trial
until [[ -e $port ]]; do sleep 0.2; done
while :; do
  exec 3<>"$port"
  printf '\n0 0 \n' >&3
  while read -r number script <&3; do
    code=0
    said=$(bash -c "$(base64 -d <<<"$script")" 2>&1 </dev/null 3>&- | base64 -w0; exit "${PIPESTATUS[0]}") || code=$?
    printf '%s %s %s\n' "$number" "$code" "$said" >&3
  done
  exec 3>&-
  sleep 1
done
