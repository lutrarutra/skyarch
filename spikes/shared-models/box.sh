#!/bin/sh
# box.sh AGENT API MODE: run.py in a box. X: the folder with the agents' programs, unpacked; G: the gateway.
here=$(cd "$(dirname "$0")" && pwd)
X=${X:-$HOME/.cache/skyarch-shared-models/x}
# `cargo build -p skyarch-gateway --example gateway`
G=${G:-$here/../../target/debug/examples/gateway}
etc=$(mktemp -d); trap 'rm -rf "$etc"' EXIT
echo "nameserver 127.0.0.1" > "$etc/resolv.conf"
echo "127.0.0.1 localhost" > "$etc/hosts"
echo "user:x:1000:1000::/box/run/home:/bin/bash" > "$etc/passwd"
exec 9<&0
keep=""
for v in QUIET AS_KEY SHOW STAY FAIL MODEL AGY_MODEL; do eval "[ -n \"\${$v}\" ]" && eval "set -- \"\$@\"" && keep="$keep $v"; done
set -- "$@"
bwrap --unshare-all --die-with-parent --new-session --clearenv --setenv PATH /usr/bin --setenv PYTHONDONTWRITEBYTECODE 1 \
  $(for v in $keep; do eval "printf -- '--setenv %s %s ' $v \"\$(printf %s \"\$$v\" | tr -d ' ')\""; done) \
  --uid 0 --gid 0 --cap-add CAP_NET_ADMIN --cap-add CAP_SETUID --cap-add CAP_SETGID --cap-add CAP_SYS_ADMIN --cap-add CAP_SETFCAP \
  --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin --symlink usr/bin /sbin \
  --dir /etc --ro-bind /etc/ssl /etc/ssl --ro-bind-try /etc/ca-certificates /etc/ca-certificates --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache \
  --ro-bind "$etc/resolv.conf" /etc/resolv.conf --ro-bind "$etc/hosts" /etc/hosts --ro-bind "$etc/passwd" /etc/passwd \
  --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /box --dir /box/notes \
  --ro-bind "$here" /box/src --ro-bind "$X" /box/x --ro-bind "$G" /box/gateway --chdir /box \
  /bin/sh -c 'mount -t proc proc /proc 2>/dev/null; echo 0 > /proc/sys/net/ipv4/ip_unprivileged_port_start || echo "no low ports"
    exec unshare --user --map-user=1000 --map-group=1000 /usr/bin/python3 -I /box/src/$( [ "$1" = check ] && echo check || echo run ).py "$@"' sh "$@" 
