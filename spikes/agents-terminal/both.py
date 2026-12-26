"""Starts the coding agents in a box (box.sh) as the system's agent and as the person does, and looks that the two
sides' folders stay apart, that an installation of the person's own goes first, and how a task is handed over."""
import fcntl, json, os, pty, re, select, socket, struct, subprocess, sys, termios, threading, time

sys.path.insert(0, "/box/src")
import standin

HOME = os.environ["HOME"]
OURS = HOME + "/.local/share/skyarch"
BIN = OURS + "/bin"
SITE = HOME + "/site"
KEY = "sk-made-up-KEY-0123456789"
TASK = 'Make a page; $(touch /tmp/no) \'now\' "and" well'
AGENTS = {"claude-code": "claude", "codex": "codex", "pi": "pi", "opencode": "opencode", "antigravity": "agy"}
chosen = sys.argv[1:] or list(AGENTS)
wrong = []


def check(what, good, more=""):
    print(("  ok   " if good else "  WRONG ") + what + ("" if good else f": {more}"), flush=True)
    if not good:
        wrong.append(what)


def tree(top, but=()):
    """Every file below `top`, with its size and time."""
    found = {}
    for d, folders, files in os.walk(top):
        folders[:] = [f for f in folders if os.path.join(d, f) not in but]
        for f in files:
            s = os.lstat(os.path.join(d, f))
            found[os.path.relpath(os.path.join(d, f), top)] = (s.st_size, s.st_mtime_ns)
    return found


def changed(before, after):
    return sorted(f for f in before.keys() | after.keys() if before.get(f) != after.get(f))


def script(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    open(path, "w").write("#!/bin/sh\n" + text + "\n")
    os.chmod(path, 0o755)


def says(program, *args, path):
    env = {**os.environ, "PATH": path, "SKYARCH_THING": "x"}
    r = subprocess.run([program, *args], env=env, capture_output=True, text=True, timeout=60)
    return r.returncode, r.stdout + r.stderr


def prepare(port):
    """The person's own settings of each: the stand-in, and nothing asked at the first start."""
    base = f"http://127.0.0.1:{port}"
    os.makedirs(SITE, exist_ok=True)
    put = lambda path, what: (os.makedirs(os.path.dirname(HOME + path), exist_ok=True),
                              open(HOME + path, "w").write(what if isinstance(what, str) else json.dumps(what)))
    put("/.claude.json", {"hasCompletedOnboarding": True, "customApiKeyResponses": {"approved": [KEY[-20:]], "rejected": []},
                          "projects": {SITE: {"hasTrustDialogAccepted": True, "hasCompletedProjectOnboarding": True}}})
    put("/.codex/config.toml", f'model = "m1"\nmodel_provider = "standin"\nnotify = ["/bin/sh", "-c", "echo \\"$1\\" >> {HOME}/notified", "x"]\n'
        f'[model_providers.standin]\nname = "Stand-in"\nbase_url = "{base}/v1"\nenv_key = "MADE_UP"\nwire_api = "responses"\n'
        f'[projects."{SITE}"]\ntrust_level = "trusted"\n')
    put("/.pi/agent/models.json", {"providers": {"standin": {"name": "Stand-in", "baseUrl": base + "/v1", "api": "openai-completions",
        "apiKey": "$MADE_UP", "models": [{"id": "m1", "input": ["text"]}]}}})
    put("/.pi/agent/settings.json", {"defaultProvider": "standin", "defaultModel": "m1"})
    put("/.config/opencode/opencode.json", {"model": "standin/m1", "providers": {"standin": {"name": "Stand-in", "env": ["MADE_UP"],
        "package": "@opencode/ai/providers/openai-compatible", "settings": {"baseURL": base + "/v1"}, "models": {"m1": {"name": "m1"}}}}})
    put("/.gemini/antigravity-cli/settings.json", {"modelProvider": "gemini", "trustedWorkspaces": [SITE]})
    os.environ.update({"MADE_UP": KEY, "TERM": "xterm-256color", "OPENCODE_DISABLE_FREE_MODELS": "1"})


class Window:
    """`skyarch terminal` in a terminal, with this as the daemon."""

    def __init__(self, order):
        at = f"/tmp/daemon-{time.time_ns()}"
        listener = socket.socket(socket.AF_UNIX); listener.bind(at); listener.listen()
        self.pid, self.fd = pty.fork()
        if not self.pid:
            os.environ["SKYARCH_THING"] = "x"
            os.execv("/box/bin/skyarch", ["skyarch", "terminal", at])
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
        self.shown, self.news, self.closed = b"", [], False
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()
        self.link = listener.accept()[0]
        self.link.sendall((json.dumps({"develop": order}) + "\n").encode())
        threading.Thread(target=self.hear, daemon=True).start()

    def read(self):
        while not self.closed:
            # A read that waits would keep the terminal open.
            if not select.select([self.fd], [], [], 0.05)[0]:
                continue
            try:
                part = os.read(self.fd, 65536)
            except OSError:
                return
            self.shown += part
            # What a terminal is asked.
            for ask, answer in ((b"\x1b[c", b"\x1b[?62;22c"), (b"\x1b[6n", b"\x1b[1;1R"), (b"\x1b]11;?", b"\x1b]11;rgb:0000/0000/0000\x1b\\")):
                if ask in part:
                    os.write(self.fd, answer)

    def hear(self):
        for line in self.link.makefile():
            self.news.append((round(time.time() - self.began, 1) if hasattr(self, "began") else 0, json.loads(line)))

    def wait(self, want, limit):
        end = time.time() + limit
        while time.time() < end:
            for _, news in self.news:
                if want(news):
                    return news
            time.sleep(0.1)

    def close(self):
        self.closed = True
        self.reader.join()
        os.close(self.fd)

    def screen(self, rows=40, columns=120):
        """What it shows, about."""
        cells, y, x = {}, 0, 0
        text = self.shown.decode(errors="replace")
        for part in re.finditer(r"\x1b\[([\d;?<>=]*)[ -/]*([@-~])|\x1b[\]P_].*?(?:\x07|\x1b\\\\)|\x1b[ -/]*[0-~]|(.)", text, re.S):
            said, how, char = part.groups()
            n = [int(v) if v.isdigit() else 1 for v in (said or "").split(";")]
            if char:
                if char == "\r": x = 0
                elif char == "\n": y += 1
                elif char >= " ": cells[y, x] = char; x += 1
            elif how == "H": y, x = n[0] - 1, (n + [1])[1] - 1
            elif how == "G": x = n[0] - 1
            elif how == "A": y -= n[0]
            elif how == "B": y += n[0]
            elif how == "C": x += n[0]
            elif how == "J": cells = {k: v for k, v in cells.items() if said == "" and k < (y, x)}
            elif how == "K": cells = {k: v for k, v in cells.items() if k[0] != y or k[1] < x}
        last = max([r for r, _ in cells] or [0])
        lines = ["".join(cells.get((r, c), " ") for c in range(columns)).rstrip() for r in range(max(0, last - rows), last + 1)]
        return "\n".join("    | " + l for l in lines if l)


def processes(of):
    found = []
    for p in os.listdir("/proc"):
        try:
            exe = os.readlink(f"/proc/{p}/exe")
            if p.isdigit() and exe.startswith(of):
                found.append((int(p), open(f"/proc/{p}/environ", "rb").read().split(b"\0")))
        except OSError:
            pass
    return found


print("== as the system's agent", flush=True)
SKYARCHS = [OURS, HOME + "/.config/skyarch"]
before = tree(HOME, but=SKYARCHS)
for agent in chosen:
    r = subprocess.run(["/box/bin/tests", "--ignored", "--exact", "harness::shared_run::every_agent_asks_the_persons_model_through_the_gateway", "--nocapture", "--test-threads", "1"],
                       env={**os.environ, "ONLY": agent}, capture_output=True, text=True, timeout=500)
    last = [l for l in r.stdout.splitlines() if l.startswith("test result")]
    check(f"{agent}: {last}", r.returncode == 0, (r.stdout + r.stderr)[-1500:])
check("nothing of it is in the person's folders", not changed(before, tree(HOME, but=SKYARCHS)), changed(before, tree(HOME, but=SKYARCHS)))

print("== the names", flush=True)
r = subprocess.run(["/box/bin/models", "--ignored", "terminal::tests::the_names_of_what_is_installed", "--nocapture"],
                   env={**os.environ, "SKYARCH": "/box/bin/skyarch"}, capture_output=True, text=True)
check("are written", r.returncode == 0 and sorted(os.listdir(BIN)) == sorted(AGENTS.values()), r.stdout + r.stderr)
last_in_path = "/usr/bin:" + BIN
for agent in chosen:
    name = AGENTS[agent]
    code, said = says(name, "--version", path=last_in_path)
    version = os.listdir(f"{OURS}/{agent}/program")[0]
    check(f"{name} is skyarch's copy", code == 0 and version in said, said)
    code, said = says(name, "update", path=last_in_path)
    check(f"{name} doesn't update itself", code != 0 and "skyarch's copy" in said, said)
    for where, path in ((f"{HOME}/.local/bin", last_in_path), ("/tmp/own", f"{BIN}:/usr/bin:/tmp/own"), ("/tmp/own", f"/tmp/own:/usr/bin:{BIN}")):
        script(f"{where}/{name}", 'echo "their own 9.9.9 $*"')
        code, said = says(name, "update", path=path)
        check(f"{name} is their own from {where} with PATH {path}", "their own 9.9.9 update" in said, said)
        os.remove(f"{where}/{name}")
    check(f"{name} is skyarch's copy again", version in says(name, "--version", path=last_in_path)[1])

print("== handed a task, in the person's home", flush=True)
prepare(9001)
up = standin.serve(9001, ["m1"])
for agent in chosen:
    if not os.path.isdir(f"{OURS}/{agent}/program"):
        continue
    ours = tree(OURS)
    up.asked, up.seen[:] = 0, []
    # A key of another service would be taken by OpenCode for its own.
    for name in ("ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY", "GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL"):
        os.environ.pop(name, None)
    os.environ.update({"claude-code": {"ANTHROPIC_BASE_URL": "http://127.0.0.1:9001", "ANTHROPIC_API_KEY": KEY},
                       "antigravity": {"GOOGLE_GEMINI_BASE_URL": "http://127.0.0.1:9001", "GEMINI_API_KEY": KEY}}.get(agent, {}))
    kept = up.keep = f"/tmp/asked-{agent}"
    version = os.listdir(f"{OURS}/{agent}/program")[0]
    within = {"codex": "bin/codex", "pi": "pi/pi", "opencode": "opencode", "antigravity": "agy", "claude-code": "claude"}[agent]
    window = Window({"agent": agent, "name": agent, "program": f"{OURS}/{agent}/program/{version}/{within}", "own": False,
                     "task": TASK, "folder": SITE})
    window.began = time.time()
    waits = ("finished", "quiet", "failed", "waits")
    news = window.wait(lambda n: n.get("stands") in waits or "ended" in n, 90)
    lines = [open(f"/proc/{p}/cmdline").read().split("\0") for p, _ in processes(f"{OURS}/{agent}/program")]
    env = [e for _, env in processes(f"{OURS}/{agent}/program") for e in env]
    time.sleep(2)
    asked = open(kept, errors="replace").read() if os.path.exists(kept) else ""
    print(f"  {agent}: {window.news} asked {up.asked}", flush=True)
    wanted = "quiet" if agent == "antigravity" else "finished"
    check(f"{agent} has {wanted}", news == {"stands": wanted}, news)
    if agent == "antigravity":
        # It waits at its first start's questions, colors and terms, which are the person's to answer.
        check(f"{agent} got the task as it is", any(TASK in line for line in lines), lines)
    else:
        check(f"{agent} got the task as it is", json.dumps(TASK)[1:-1] in asked, asked[-600:])
    check(f"{agent} has nothing of skyarch's in its environment", env and not [e for e in env if e.startswith(b"SKYARCH_")], env)
    if agent == "codex":
        told = os.path.exists(HOME + "/notified") and open(HOME + "/notified").read()
        check("the person's own program for Codex's news runs too", told and "agent-turn-complete" in told, told)
    if os.environ.get("SHOW") or news != {"stands": wanted}:
        print(window.screen())
    window.close()
    end = time.time() + 8
    while processes(f"{OURS}/{agent}/program") and time.time() < end:
        time.sleep(0.1)
    left = [open(f"/proc/{p}/cmdline").read().replace("\0", " ") for p, _ in processes(f"{OURS}/{agent}/program")]
    check(f"{agent} ends with its window", not left, left)
    check(f"{agent} left skyarch's folders alone", not changed(ours, tree(OURS)), changed(ours, tree(OURS))[:20])
for agent in chosen:
    if agent not in ("claude-code", "opencode"):
        continue  # Pi asks nothing, and the others don't tell
    os.environ.update({"ANTHROPIC_BASE_URL": "http://127.0.0.1:9001", "ANTHROPIC_API_KEY": KEY} if agent == "claude-code" else {})
    if agent == "opencode":
        os.environ.pop("ANTHROPIC_API_KEY", None)
        put = HOME + "/.config/opencode/opencode.json"
        settings = json.load(open(put))
        settings["permissions"] = [{"action": "*", "resource": "*", "effect": "ask"}]
        json.dump(settings, open(put, "w"))
    else:
        json.dump({"permissions": {"ask": ["Bash"], "defaultMode": "default"}}, open(HOME + "/.claude/settings.json", "w"))
    up.asked, up.wants = 0, (("bash", "shell"), {"command": "touch made", "description": "Make a file"})
    version = os.listdir(f"{OURS}/{agent}/program")[0]
    within = {"opencode": "opencode", "claude-code": "claude"}[agent]
    window = Window({"agent": agent, "name": agent, "program": f"{OURS}/{agent}/program/{version}/{within}", "own": False,
                     "task": "Make a file", "folder": SITE})
    window.began = time.time()
    news = window.wait(lambda n: n.get("stands") in ("finished", "waits", "failed"), 60)
    check(f"{agent} asks the person, and says that it waits", news == {"stands": "waits"} and not os.path.exists(SITE + "/made"), window.news)
    if os.environ.get("SHOW") or news != {"stands": "waits"}:
        print(window.screen())
    time.sleep(1)
    os.write(window.fd, b"\r")
    news = window.wait(lambda n: n.get("stands") in ("finished", "failed"), 60)
    check(f"{agent} goes on after the person's yes", news == {"stands": "finished"} and os.path.exists(SITE + "/made"), window.news)
    print(f"  {agent}: {window.news}")
    window.close()
    if os.path.exists(SITE + "/made"):
        os.remove(SITE + "/made")
theirs = [f for f in os.listdir(HOME) if f.startswith(".")]
print("the person's home has", sorted(theirs))
check("no shell read the task", not os.path.exists("/tmp/no"))
print("WRONG: " + "; ".join(wrong) if wrong else "all well")
sys.exit(bool(wrong))
