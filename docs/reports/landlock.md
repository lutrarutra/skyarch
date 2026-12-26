# Landlock for skill tools

2026-12-20. The phase 5 spike: can a skill's tool run as its own process, reading only its skill's
directory and the system's programs, with no network unless the skill declares it? Landlock is the
platform's way to do this without root, namespaces or a helper program. The spike is
`spikes/landlock` (the `landlock` crate 0.4.8). It ran in the dev VM: Arch, kernel 7.3.9, Landlock
enabled at boot (`/sys/kernel/security/lsm` lists it), ABI 10.

The process restricts itself, then tries each thing below. Rules:

- read and run beneath `/usr`, and read `/etc/ld.so.cache`;
- read the skill's directory, but not run files from it, and not write to it;
- every filesystem right, TCP, UDP, abstract unix sockets and signals handled, so anything not
  granted is refused;
- in the second run, the skill declares port 443: TCP connect to 443 and DNS (an ephemeral UDP
  bind, UDP to port 53, and reads of `resolv.conf`, `hosts` and `nsswitch.conf`).

| Attempt | No network | Port 443 declared |
|---|---|---|
| read the skill's `SKILL.md` | allowed | allowed |
| write in the skill's directory | denied | denied |
| read `/etc/hostname` | denied | denied |
| read `~/.bashrc`, list `~` | denied | denied |
| write `/tmp` | denied | denied |
| TCP to 1.1.1.1:443 | denied | **allowed** |
| TCP to 1.1.1.1:80 | denied | denied |
| TCP to 127.0.0.1:8080 (where a model server listens) | denied | denied |
| UDP to 1.1.1.1:53 | denied | **allowed** |
| UDP to 1.1.1.1:123 | denied | denied |
| listen on a TCP port | denied | denied |
| connect to the session bus (`/run/user/1000/bus`) | denied | denied |
| connect to an abstract socket made before the restriction | denied | denied |
| signal the parent | denied | denied |
| run `/usr/bin/true` | allowed | allowed |
| a child (`cat /etc/hostname`) | denied: children inherit the rules | denied |
| run a file in the skill's directory | denied | denied |

`restrict_self` reported `FullyEnforced` and set `no_new_privs`.

What this means:

- **Landlock is enough for the sandbox.** Files, TCP and UDP, the D-Bus session bus (through
  ABI 9's unix socket rule), abstract sockets and signals are all covered, and children can't
  escape. Without the bus, a tool can't reach `skyarchd`, the portals or any other service.
- **A declared network is ports, not hosts.** Landlock can't say "only api.example.com". A skill
  declaring `net: [443]` can talk to any HTTPS server, so the consent card says "can connect to the
  internet", not a host name.
- **Interpreters need a little more.** Programs open `/dev/null`, `/dev/urandom`,
  `/etc/localtime` and the like at start, so the runner grants those; a tool with a network also
  reads name resolution's files and the certificates. A skill's scripts run through an interpreter
  in `/usr` (`/usr/bin/python3 tool.py`), so the skill's own directory has no execute right. Checked
  with `skyarch skills run`: Python 3 starts without `/proc`, reads a declared folder, is refused
  `~/.bashrc`, fetches an HTTPS page with `net: [443]`, and can't resolve a name without it.
- **Older kernels get less.** On ABI 4–8 the crate's best-effort mode drops the UDP and unix socket
  rules without failing. So the runner (`skyarch_skills::run`) asks for ABI 10 as a hard
  requirement and runs no tool otherwise: a tool that can call the session bus can do anything the
  user can, and one with UDP can send anything anywhere.
- **A single file takes only file rights.** With the hard requirement, a rule for a file such as
  `/dev/null` that includes directory rights (`ReadDir`) is refused, so the runner gives files
  only the rights that apply to files.
- **Time, memory and output are not Landlock's job.** The daemon sets `RLIMIT_CPU` and `RLIMIT_AS`
  before exec, kills the process group at the skill's time limit, and caps what it reads.
