#!/bin/sh
# box.sh [AGENT…]: every coding agent started both ways, in a box with a home of its own, no display, no bus and no
# network but its own loopback: as the system's agent (skyarchd's tests) and plainly, for the person (both.py), with a
# stand-in for the model. No account, and no key but a made-up one.
# TEST: skyarchd's tests, MODELS: skyarch-models' tests, SKYARCH: `skyarch`, all built; X: a home with the agents, as
# `every_agent_is_installed_from_its_maker` in skyarch-models makes it.
here=$(cd "$(dirname "$0")" && pwd)
etc=$(mktemp -d); trap 'rm -rf "$etc"' EXIT
echo "127.0.0.1 localhost" > "$etc/hosts"
echo "user:x:$(id -u):$(id -g)::/box/home:/bin/bash" > "$etc/passwd"
bwrap --unshare-all --die-with-parent --new-session --clearenv --setenv PATH /usr/bin --setenv HOME /box/home \
  --setenv XDG_RUNTIME_DIR /run --setenv PYTHONDONTWRITEBYTECODE 1 --setenv LANG C.UTF-8 ${SHOW:+--setenv SHOW "$SHOW"} \
  --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin \
  --dir /etc --ro-bind /etc/ssl /etc/ssl --ro-bind-try /etc/ca-certificates /etc/ca-certificates \
  --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache --ro-bind "$etc/passwd" /etc/passwd --ro-bind "$etc/hosts" /etc/hosts \
  --ro-bind /sys/devices/system/cpu /sys/devices/system/cpu \
  --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /box --dir /box/bin --dir /box/home \
  --overlay-src "$X" --tmp-overlay /box/home \
  --ro-bind "$here/both.py" /box/both.py --ro-bind "$here/../shared-models" /box/src --ro-bind "$TEST" /box/bin/tests \
  --ro-bind "$MODELS" /box/bin/models --ro-bind "$SKYARCH" /box/bin/skyarch --chdir /tmp \
  /usr/bin/python3 -I /box/both.py "$@"
