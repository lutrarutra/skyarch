#!/bin/sh
# Runs skyarch-models' tests of the keyring against a real gnome-keyring, in a box with a home and a bus of its own and
# no network. TEST: the crate's test program.
set -eu
: "${TEST:?the test program of skyarch-models}"
exec bwrap --ro-bind / / --dev /dev --proc /proc --unshare-all --die-with-parent \
  --tmpfs /home --tmpfs /root --tmpfs /run --tmpfs /tmp --ro-bind "$TEST" /tmp/test \
  --clearenv --setenv PATH /usr/bin --setenv HOME /tmp/home --setenv XDG_RUNTIME_DIR /tmp/run \
  --setenv SKYARCH_TEST_KEYRING 1 --dir /tmp/home --dir /tmp/run \
  dbus-run-session -- sh -c '
    chmod 700 /tmp/run
    printf made-up | gnome-keyring-daemon --unlock --components=secrets >/dev/null
    exec /tmp/test --ignored --nocapture a_real_keyring'
