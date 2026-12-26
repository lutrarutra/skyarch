#!/bin/sh
# agents.sh [ONLY=agent] [PART=start of a test's name] [REFUSE=1]: skyarchd's tests in harness/shared_run.rs in a box: a home of its own, no bus, no display and no network but its own loopback.
# TEST: skyarchd's tests, built; SKYARCH: `skyarch`, built; X: a home with the agents, as
# `every_agent_is_installed_from_its_maker` in skyarch-models makes it.
here=$(cd "$(dirname "$0")" && pwd)
PART=${PART:-}
exec bwrap --unshare-all --die-with-parent --new-session --clearenv --setenv PATH /usr/bin --setenv HOME /box/home \
  --setenv XDG_RUNTIME_DIR /run --setenv PYTHONDONTWRITEBYTECODE 1 \
  ${ONLY:+--setenv ONLY "$ONLY"} ${REFUSE:+--setenv REFUSE 1} ${SHOW:+--setenv SHOW 1} \
  --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin \
  --dir /etc --ro-bind /etc/ssl /etc/ssl --ro-bind-try /etc/ca-certificates /etc/ca-certificates \
  --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache --ro-bind /sys/devices/system/cpu /sys/devices/system/cpu \
  --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /box --dir /box/bin --dir /box/home \
  --overlay-src "$X" --tmp-overlay /box/home \
  --ro-bind "$here" /box/src --ro-bind "$TEST" /box/bin/tests --ro-bind "$SKYARCH" /box/bin/skyarch --chdir /tmp \
  /box/bin/tests --ignored "harness::shared_run::$PART" --nocapture --test-threads 1
