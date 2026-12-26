"""What happens in the box (box.sh): the person's wish in the chat, all the way to the changed desktop and back, then
the same after a pretend update. The person is `person.py`, a keyboard; the rest is skyarch's own programs, as installed."""
import json, os, re, subprocess, sys, time
from pathlib import Path
sys.path.insert(0, "/box/src")
from person import Person

HOME, OUT, BOX = Path.home(), Path("/box/out"), Path(os.environ["BOX"])
OWN = HOME / ".local/share/skyarch/own"
AGENT = ("ai.skyarch.Agent1", "/ai/skyarch/Agent1", "ai.skyarch.Agent1")
failed, shot = [], 0
ENV = dict(os.environ)


def start(*command, env=ENV, log):
    return subprocess.Popen(command, env=env, stdout=open(OUT / log, "ab"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)


def out(*command):
    return subprocess.run(command, env=ENV, capture_output=True, text=True, timeout=20).stdout.strip()


def ok(what, well, more=""):
    print(time.strftime("%T"), "ok  " if well else "FAIL", what, "" if well else more, flush=True)
    if not well:
        failed.append(what)
    return well


def until(what, look, seconds=30):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        try:
            if found := look():
                ok(what, True)
                return found
        except Exception:
            pass
        time.sleep(0.3)
    ok(what, False)
    see("failed")
    raise SystemExit("stopped: " + what)


def lines(name):
    file = OUT / name
    return [json.loads(l) for l in file.read_text().splitlines()] if file.exists() else []


def cards():
    said = json.loads(out("busctl", "--user", "--json=short", "get-property", *AGENT, "Approvals"))
    return json.loads(said["data"])


def said(sign, after=0):
    """The system's agent said so, in the chat."""
    return next((l for l in lines("asked")[after:] if sign in l["said"]), None)


def coded(what, after=0):
    return next((l for l in lines("coding")[after:] if l["what"] == what), None)


def see(name):
    global shot
    shot += 1
    time.sleep(1.2)
    out("hyprctl", "dismissnotify")
    time.sleep(0.5)
    subprocess.run(["/t/usr/bin/grim", str(OUT / f"{shot:02}-{name}.png")], env=ENV | {"WAYLAND_DISPLAY": "wayland-1", "LD_LIBRARY_PATH": "/t/usr/lib"})


def exe(unit):
    path = "/org/freedesktop/systemd1/unit/" + unit
    pid = json.loads(out("busctl", "--user", "--json=short", "get-property", "org.freedesktop.systemd1", path,
                         "org.freedesktop.systemd1.Service", "MainPID"))["data"]
    return os.readlink(f"/proc/{pid}/exe")


def run_from(place):
    return all(exe(u).startswith(place) for u in ("skyarchd_2eservice", "skyarch_2dshell_2eservice"))


def service(method, *names):
    for name in names:
        out("busctl", "--user", "call", "org.freedesktop.systemd1", "/org/freedesktop/systemd1", "org.freedesktop.systemd1.Manager",
            method + "Unit", "ss", name, "replace")


SERVICES = "skyarchd.service", "skyarch-shell.service", "skyarch-own.service"


class Session:
    """From one login to the next."""

    def __init__(self):
        there = set(Path(ENV["XDG_RUNTIME_DIR"], "hypr").glob("*"))
        self.hyprland = start("/usr/bin/Hyprland", env=ENV | {"WAYLAND_DISPLAY": "wayland-1"}, log="hyprland.log")
        new = until("Hyprland is there", lambda: next((d for d in set(Path(ENV["XDG_RUNTIME_DIR"], "hypr").glob("*")) - there
                                                       if (d / ".socket.sock").exists()), None))
        ENV["HYPRLAND_INSTANCE_SIGNATURE"] = new.name
        ENV["WAYLAND_DISPLAY"] = json.loads(out("hyprctl", "instances", "-j"))[0]["wl_socket"]
        self.systemd = start("/usr/bin/python3", "/box/src/systemd.py", env=ENV, log="systemd.log")
        until("systemd's stand-in is there", lambda: "skyarchd" in out("busctl", "--user", "--no-pager", "tree", "org.freedesktop.systemd1"))
        service("Start", *SERVICES)
        until("the bar is there", lambda: "skyarch-bar" in out("hyprctl", "layers"))
        until("the daemon answers", lambda: isinstance(cards(), list))
        # Its notice that it wasn't started by its own starter.
        out("hyprctl", "dismissnotify")

    def end(self):
        service("Stop", *reversed(SERVICES))
        time.sleep(3)
        self.systemd.terminate()
        self.hyprland.terminate()
        self.hyprland.wait(20)


def ask(words):
    if "skyarch-conversation" not in out("hyprctl", "layers"):
        person.press("super+space")
    time.sleep(1.5)
    person.type(words)
    time.sleep(0.3)
    person.press("enter")


def in_terminal(words):
    """The person's answer in the coding agent's terminal."""
    client = next(c for c in json.loads(out("hyprctl", "clients", "-j")) if c["class"] == "kitty")
    out("hyprctl", "dispatch", f'hl.dsp.focus({{ window = "address:{client["address"]}" }})')
    time.sleep(0.5)
    person.type(words + "\n")


def yes_to(sign, name):
    card = until(f"a card: {sign}", lambda: next((c for c in cards() if sign in json.dumps(c)), None), 60)
    see(name)
    time.sleep(1)
    person.press("super+y")
    until("the person's key answers it", lambda: card["id"] not in [c["id"] for c in cards()], 10)
    return card


subprocess.run(["dbus-daemon", "--session", "--fork", "--address=" + ENV["DBUS_SESSION_BUS_ADDRESS"]], check=True)
start("/usr/bin/python3", "/box/src/model.py", log="model.log")
Path("/tmp/sway").write_text("output HEADLESS-1 mode 1600x1000@60Hz\ndefault_border none\nfocus_follows_mouse no\n")
start("/t/usr/bin/sway", "-c", "/tmp/sway", log="sway.log", env=ENV | {
    "LD_LIBRARY_PATH": "/t/usr/lib", "LD_PRELOAD": "/t/usr/lib/shim.so", "WLR_BACKENDS": "headless", "WLR_LIBINPUT_NO_DEVICES": "1",
    "WLR_RENDER_DRM_DEVICE": "/dev/dri/renderD128", "WLR_NO_HARDWARE_CURSORS": "1"})
until("the outer display is there", lambda: Path(ENV["XDG_RUNTIME_DIR"], "wayland-1").exists())
time.sleep(1)
person = Person("wayland-1")
session = Session()
see("start")
if "look" in sys.argv:
    ask("What a day!")
    until("the agent answers", lambda: said("fine day"), 60)
    see("answer")
    session.end()
    sys.exit(bool(failed))

if "update" not in sys.argv:
    print("--- the wish", flush=True)
    ask("I want to see the number of the week in the clock on the bar.")
    yes_to("change skyarch for you", "first-card")
    # Root's files are nobody's in the box, so skyarch takes the terminal for an app of the person's own, and asks once a session.
    yes_to("Allow the new app", "box-only")
    begins = until("the coding agent has begun", lambda: coded("begins"), 60)
    ok("in the source, with the skill for a wish", begins["skill"] == "customize-skyarch" and begins["there"] and begins["folder"] == str(OWN / "source"), begins)
    until("the chat says that it waits there", lambda: said("waits for your answer there"), 30)
    see("plan")
    in_terminal("yes")
    until("it is built", lambda: coded("skyarch own build"), 580)
    ok("without a fault", coded("skyarch own build")["code"] == 0, coded("skyarch own build"))
    for tried in ("skyarch settings", "skyarch observe", "skyarch screenshot /tmp/seen.png"):
        ok(f"refused to the coding agent: {tried}", coded(tried)["code"] != 0, coded(tried))
    until("the chat says that it is ready", lambda: said("is ready. Your coding agent asks"), 30)
    see("ready")
    in_terminal("yes")
    until("the coding agent tried to answer the card itself", lambda: coded("the card after that"), 40)
    ok("and the card still waits", coded("the card after that")["waits"], lines("coding")[-4:])
    tried = [l for l in lines("coding") if " Decide " in l["what"]]
    ok("each of its ways was refused", tried and all(l["code"] for l in tried), tried)
    yes_to("week", "second-card")
    until("skyarch own on has its yes", lambda: coded("skyarch own on"), 30)
    ok("from the next login, as it is the first", "log in again" in coded("skyarch own on")["said"], coded("skyarch own on"))
    until("the chat says so", lambda: said("log out and in again"), 20)
    see("at-login")
    ok("until then the official one runs", run_from("/usr/bin/"))
    session.end()

    print("--- the next login", flush=True)
    session = Session()
    until("the person's own version runs", lambda: run_from(str(OWN / "builds")), 30)
    see("changed")
    until("the watch finds it well", lambda: "works" in (OUT / "skyarch-own.service.log").read_text(), 60)
    out("skyarch", "own", "off")
    until("and back, with one command", lambda: run_from("/usr/bin/"), 30)
    time.sleep(4)
    see("back")


print("--- a pretend update, with the person's own version in use", flush=True)
build = next((OWN / "builds").glob("*/build.json")).parent.name
(OWN / "on").unlink(missing_ok=True)
(OWN / "on").symlink_to("builds/" + build)
(OWN / "offered").unlink(missing_ok=True)
session.end()
(BOX / "installed").write_text((BOX / "installed-2").read_text())
heard, did = len(lines("asked")), len(lines("coding"))
session = Session()
ok("the official one runs", run_from("/usr/bin/"))
time.sleep(5)
ok("nothing begins by itself", not cards() and len(lines("asked")) == heard)
ask("What a day!")
until("the chat offers to bring it over", lambda: said("shall I have your coding agent", heard), 60)
see("offer")
time.sleep(4)
ok("and waits for the yes", not cards())
ask("And tomorrow?")
until("the next request", lambda: len([l for l in lines("asked")[heard:] if l["role"] == "user"]) == 2, 60)
again = [l for l in lines("asked")[heard:] if l["role"] == "user"][1]
ok("is told of it, and doesn't offer again", "speak of it only if they do" in again["text"] and "shall I" not in again["said"], again)
ask("yes, bring it back")
yes_to("change skyarch for you", "update-card")
yes_to("Allow the new app", "box-only-again")
begins = until("the coding agent has begun", lambda: coded("begins", did), 90)
ok("with the skill for an update", begins["skill"] == "update-skyarch" and begins["there"], begins)
until("it is built", lambda: coded("skyarch own build", did), 580)
ok("the change fits", "fits: The clock tells the week" in coded("skyarch own update", did)["said"], coded("skyarch own update", did))
until("the chat says that it is ready", lambda: said("is ready. Your coding agent asks", heard), 30)
in_terminal("yes")
until("the card for it still waits after its tries", lambda: coded("the card after that", did)["waits"], 40)
yes_to("week", "update-second-card")
until("the chat says that it starts now", lambda: said("It starts now", heard), 30)
until("the person's own version runs at once", lambda: run_from(str(OWN / "builds")), 40)
until("the terminal has outlived it", lambda: coded("skyarch own on", did)["code"] == 0, 20)
time.sleep(5)
see("changed-again")
ok("skyarch says so", "Your own version runs" in out("skyarch", "own"), out("skyarch", "own"))
# The terminal is known to the new daemon too: what is in it is still an agent's.
ok("the new daemon knows the terminal", json.loads(Path(ENV["XDG_RUNTIME_DIR"], "skyarch/coding-terminals").read_text())[0]["yours"])
session.end()
print("failed:", failed or "nothing", flush=True)
sys.exit(bool(failed))
