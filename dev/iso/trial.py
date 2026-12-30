#!/usr/bin/env python3
"""Tries the live medium in a virtual PC, by itself: docs/installing.md, Trials. For .github/workflows/iso.yml, or any
x86_64 Linux with KVM, QEMU and OVMF. Needs no root; every drive is a file in the folder OUT.

    trial.py ISO OUT start                 the medium starts, to the installer's window
    trial.py ISO OUT erase [--encrypt]     and installs on an empty drive, which starts then: start picture, login
                                           screen, signing in, desktop, updates. A Windows-like drive beside stays as it is
        --clock 60                         the clock is this many minutes ahead, as where it has local time, and the
                                           network comes only after the medium has started
        --graphics virgl                   with 3D (needs a render node here); otherwise the processor draws

It goes through the window with keys only, as a person would, and reads there which control has the keyboard (`skyarch
a11y`). Where that fails, it says so, goes on through the installer's D-Bus interface so that the rest is tried
too, and ends as failed. Super+Y is always held on the virtual PC's own keyboard.

OUT gets the pictures of the screen, numbered, and the logs, also of what fails. Another trial is another function at the end of
this file, with drives from disks.sh: `Trial.install` takes what is to be chosen on the page of the disk. Those of an install
next to another system are in beside.py.
"""

import argparse
import base64
import datetime
import json
import pathlib
import re
import shlex
import shutil
import socket
import struct
import subprocess
import sys
import time
import traceback
import zlib

HERE = pathlib.Path(__file__).resolve().parent
USER, PASSWORD, PASSPHRASE = "ada", "sky7tree", "moon5river"
# The drives' models, by which the window names them.
TARGET, BESIDE = "TRIAL-TARGET", "TRIAL-WINDOWS"
INSTALLER = "ai.skyarch.Install1 /ai/skyarch/Install1 ai.skyarch.Install1"
# Where on the disk skyarch goes: the installer's word for it and the card's name. Any other place is a partition's title.
PLACES = {"free": "Use the free space", "disk": "Erase the whole disk"}
ONE = "Use one partition"
# The drive that is installed on, in the virtual PC: the medium's stick may have come before it.
DISK = f"$(readlink -f /dev/disk/by-id/ata-{TARGET}_TRIAL0)"
WORDS = {" ": "spc", "\n": "ret", "-": "minus", ".": "dot", "/": "slash"}


class Stop(Exception):
    """Nothing after this can be tried."""


def say(text):
    print(f"{time.strftime('%H:%M:%S')} {text}", flush=True)


# ------------------------------------------------------------------------------------------------ pictures


def pixels(ppm):
    """Width, height and the bytes of a picture as QEMU writes it (P6)."""
    head = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", ppm)
    return int(head[1]), int(head[2]), ppm[head.end() :]


def png(width, height, rgb):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    row = width * 3
    lines = b"".join(b"\0" + rgb[at : at + row] for at in range(0, row * height, row))
    size = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", size) + chunk(b"IDAT", zlib.compress(lines, 6)) + chunk(b"IEND", b"")


def grid(width, height, rgb, step):
    """Every step-th pixel of every step-th line, with where it is (0 to 1)."""
    for y in range(0, height, step):
        for x in range(0, width, step):
            at = (y * width + x) * 3
            yield x / width, y / height, rgb[at : at + 3]


def is_start_picture(width, height, rgb):
    """skyarch's logo in the middle of a black screen: its blue and its orange (branding/skyarch-mark.svg)."""

    def near(pixel, colour):
        return all(abs(a - b) < 30 for a, b in zip(pixel, colour))

    points = blue = orange = dark = outside = 0
    for x, y, pixel in grid(width, height, rgb, 4):
        points += 1
        dark += max(pixel) < 24
        inside = 0.3 < x < 0.7 and 0.3 < y < 0.7
        if near(pixel, (0x3B, 0x82, 0xF6)):
            blue += inside
            outside += not inside
        elif near(pixel, (0xF9, 0x73, 0x16)):
            orange += inside
            outside += not inside
    return blue > 20 and orange > 10 and outside == 0 and dark > points * 0.85


def is_lit(width, height, rgb):
    """Most of the screen isn't black: a desktop or a login screen, not the start picture or text."""
    points = [max(pixel) >= 12 for _, _, pixel in grid(width, height, rgb, 16)]
    return sum(points) > len(points) / 2


# ------------------------------------------------------------------------------------------------ the virtual PC


class Machine:
    """A virtual PC that is on."""

    def __init__(self, trial, name, drives, stick=None):
        self.trial, self.name = trial, name
        out = trial.out
        self.sockets = [out / "qmp", out / "port"]
        for path in self.sockets:
            path.unlink(missing_ok=True)

        def credential(name, text):
            value = base64.b64encode(text.encode()).decode()
            return ["-smbios", f"type=11,value=io.systemd.credential.binary:{name}={value}"]

        command = ["qemu-system-x86_64", "-machine", "q35,accel=kvm", "-cpu", "host", "-smp", "4", "-m", "8G"]
        command += ["-no-reboot", "-vga", "none"]
        if trial.clock:
            now = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(minutes=trial.clock)
            command += ["-rtc", f"base={now:%Y-%m-%dT%H:%M:%S}"]
        if trial.graphics == "virgl":
            command += ["-device", "virtio-vga-gl", "-display", "egl-headless"]
        else:
            command += ["-device", "virtio-vga", "-display", "none"]
        command += ["-drive", f"if=pflash,format=raw,readonly=on,file={trial.firmware}"]
        command += ["-drive", f"if=pflash,format=raw,file={out / 'firmware.fd'}"]
        command += ["-qmp", f"unix:{self.sockets[0]},server=on,wait=off"]
        command += ["-nic", "user,id=net,model=virtio-net-pci", "-device", "virtio-rng-pci", "-device", "qemu-xhci"]
        command += ["-device", "virtio-serial-pci", "-chardev", f"socket,id=port,path={self.sockets[1]},server=on,wait=off"]
        command += ["-device", "virtserialport,chardev=port,name=skyarch-trial"]
        for number, (path, kind, model) in enumerate(drives):
            command += ["-drive", f"if=none,id=drive{number},format={kind},file={path},discard=unmap"]
            command += ["-device", f"ide-hd,bus=ide.{number},drive=drive{number},model={model},serial=TRIAL{number}"]
        if stick:
            command += ["-drive", f"if=none,id=stick,format=raw,readonly=on,file={stick}"]
            command += ["-device", "usb-storage,drive=stick,removable=on,bootindex=0"]
        # What systemd and the kernel say, by a way of its own: it is there also when the port is silent.
        self.serial = out / f"{name}-serial.log"
        command += ["-serial", f"file:{self.serial}"]
        command += credential(
            "systemd.extra-unit.skyarch-trial-journal.service",
            "[Unit]\nDescription=The journal for the trial\nConditionPathExists=!/etc/initrd-release\n"
            "[Service]\nExecStart=/bin/bash -c 'exec journalctl -b -f -n all --no-hostname >/dev/ttyS0'\n",
        )
        command += credential("skyarch-trial", (HERE / "guest.sh").read_text())
        command += credential(
            "systemd.extra-unit.skyarch-trial.service",
            "[Unit]\nDescription=The trial's way in\nConditionPathExists=!/etc/initrd-release\n"
            "[Service]\nExecStart=/bin/bash /run/credentials/@system/skyarch-trial\n",
        )
        command += credential("systemd.unit-dropin.multi-user.target~trial", "[Unit]\nWants=skyarch-trial.service skyarch-trial-journal.service\n")
        self.log = open(out / "qemu.log", "a")
        self.process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log)
        self.qmp = self.connect(self.sockets[0]).makefile("rw")
        self.qmp.readline()
        self.ask("qmp_capabilities")
        if trial.clock and stick:
            self.ask("set_link", name="net", up=False)
        self.port = self.connect(self.sockets[1])
        self.heard = b""
        self.number = 0

    def connect(self, path):
        for _ in range(100):
            if self.process.poll() is not None:
                raise Stop("QEMU didn't start:\n" + (self.trial.out / "qemu.log").read_text()[-2000:])
            try:
                stream = socket.socket(socket.AF_UNIX)
                stream.connect(str(path))
                return stream
            except OSError:
                time.sleep(0.1)
        raise Stop(f"QEMU doesn't answer at {path}")

    def ask(self, command, **arguments):
        try:
            self.qmp.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
            self.qmp.flush()
            while line := self.qmp.readline():
                answer = json.loads(line)
                if "error" in answer:
                    raise Stop(f"QEMU: {command}: {answer['error']['desc']}")
                if "return" in answer:
                    return answer["return"]
        except OSError:
            pass
        raise Stop("The virtual PC went off")

    def is_on(self):
        return self.process.poll() is None

    def screen(self):
        path = self.trial.out / "screen.ppm"
        self.ask("screendump", filename=str(path))
        return pixels(path.read_bytes())

    def menu(self):
        """What systemd-boot's menu says while it is on the screen: the firmware writes it to the serial port as well."""
        said = self.serial.read_bytes()[:1 << 16].decode(errors="replace") if self.serial.exists() else ""
        # It clears the screen when it goes.
        on = said.rpartition("\x1b[2J")[2]
        return re.sub("(\x1b\\[[0-9;=]*[A-Za-z]|[\\s─])+", " ", on).strip() if "Boot in" in on else ""

    # Its keyboard.

    def press(self, *keys, seconds=0.08):
        keys = [{"type": "qcode", "data": key} for key in keys]
        self.ask("send-key", **{"keys": keys, "hold-time": int(seconds * 1000)})
        time.sleep(seconds + 0.12)

    def type(self, text):
        for letter in text:
            self.press(WORDS.get(letter, letter))

    # Its system, as root.

    def begin(self, script):
        """Sends a script; `answer` has what comes of it."""
        self.number += 1
        self.port.sendall(b"%d %s\n" % (self.number, base64.b64encode(script.encode())))
        return self.number

    def answer(self, number, seconds):
        """How the script ended and what it said, or None when it hasn't within this time."""
        until = time.monotonic() + seconds
        while True:
            while b"\n" in self.heard:
                line, self.heard = self.heard.split(b"\n", 1)
                words = line.decode(errors="replace").split(" ")
                if words[0] == str(number):
                    text = base64.b64decode(words[2]) if len(words) > 2 else b""
                    return int(words[1]), text.decode(errors="replace").strip()
            left = until - time.monotonic()
            if left <= 0:
                return None
            self.port.settimeout(left)
            try:
                more = self.port.recv(1 << 16)
            except TimeoutError:
                return None
            except OSError:
                more = b""
            if not more:
                raise Stop("The virtual PC went off")
            self.heard += more

    def run(self, script, seconds=60, user=None):
        """What a script says, or None when it fails; `user` has a session that is running."""
        if user:
            script = (
                f"id=$(id -u {user}) && cd / && exec runuser -u {user} -- env XDG_RUNTIME_DIR=/run/user/$id "
                f"DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$id/bus bash -c {shlex.quote(script)}"
            )
        ended = self.answer(self.begin(f"timeout {seconds} bash -c {shlex.quote(script)}"), seconds + 10)
        self.said = ended[1] if ended else "no answer"
        return self.said if ended and ended[0] == 0 else None

    def off(self):
        if self.is_on():
            self.process.terminate()
        self.process.wait()
        self.log.close()


# ------------------------------------------------------------------------------------------------ a trial


class Trial:
    def __init__(self, options):
        self.iso, self.out = options.iso.resolve(), options.out.resolve()
        self.graphics = options.graphics
        self.clock = options.clock
        self.out.mkdir(parents=True, exist_ok=True)
        self.failed = []
        self.pictures = 0
        self.last = None
        self.start_picture = False
        self.start_menu = ""  # what it says, once there is a picture of it
        self.user = "live"  # whose windows are read
        self.lit = None  # since when the screen shows more than text or the start picture
        self.machine = None
        for folder in ("/usr/share/OVMF", "/usr/share/edk2/x64"):
            for code, variables in (("OVMF_CODE_4M.fd", "OVMF_VARS_4M.fd"), ("OVMF_CODE.4m.fd", "OVMF_VARS.4m.fd")):
                if pathlib.Path(folder, code).exists():
                    self.firmware, self.variables = pathlib.Path(folder, code), pathlib.Path(folder, variables)
                    self.forget()
                    return
        raise Stop("OVMF isn't here (ovmf, edk2-ovmf)")

    def forget(self):
        """The firmware knows nothing of any system, as when it is new."""
        shutil.copy(self.variables, self.out / "firmware.fd")

    # What is said.

    def check(self, what, good, why=""):
        if good:
            say(f"ok: {what}")
        else:
            why = str(why or "").strip()
            say(f"NOT OK: {what}" + (f"\n{why[-3000:]}" if why else ""))
            print(f"::error::{what}: {' '.join(why.split())[-300:]}", flush=True)
            self.failed.append(what)
            if self.machine and self.machine.is_on():
                self.picture("not-ok")
        return good

    def picture(self, name):
        width, height, rgb = self.machine.screen()
        self.keep(name, width, height, rgb)

    def keep(self, name, width, height, rgb):
        self.pictures += 1
        (self.out / f"{self.pictures:03}-{name}.png").write_bytes(png(width, height, rgb))
        self.last = [pixel for _, _, pixel in grid(width, height, rgb, 16)]

    def look(self, name):
        """Keeps a picture of the screen if it has changed much, and sees whether it is the start picture."""
        menu = "" if self.start_menu else self.machine.menu()
        width, height, rgb = self.machine.screen()
        # It is a few words on black, which is too little of a change for below. It has to be there still.
        if menu and self.machine.menu() and any(max(pixel) > 150 for _, _, pixel in grid(width, height, rgb, 2)):
            self.start_menu = menu
            self.keep("start-menu", width, height, rgb)
            return
        if not self.start_picture or not is_lit(width, height, rgb):
            self.lit = None
        elif self.lit is None:
            self.lit = time.monotonic()
        if not self.start_picture and is_start_picture(width, height, rgb):
            self.start_picture = True
            self.keep("start-picture", width, height, rgb)
            return
        now = [pixel for _, _, pixel in grid(width, height, rgb, 16)]
        if self.last is None or len(now) != len(self.last):
            changed = 1.0
        else:
            other = sum(max(abs(a - b) for a, b in zip(one, two)) > 40 for one, two in zip(now, self.last))
            changed = other / len(now)
        if changed > 0.04 and self.pictures < 150:
            self.keep(name, width, height, rgb)

    def wait(self, what, seconds, test, name="wait", every=0.5):
        """Until `test` gives something, which it gives back; None when it doesn't in this time."""
        until = time.monotonic() + seconds
        while time.monotonic() < until:
            if found := test():
                say(f"{what}: after {seconds - (until - time.monotonic()):.0f} s")
                return found
            self.look(name)
            time.sleep(every)
        return None

    # Starting.

    def start(self, name, drives, stick=None, meanwhile=None):
        """Starts a virtual PC and waits until its system answers; `meanwhile` is called again and again until then."""
        say(f"starting {name}")
        self.start_picture, self.start_menu, self.lit = False, "", None
        self.machine = Machine(self, name, drives, stick)

        def answers():
            if meanwhile:
                meanwhile()
            if self.machine.answer(0, 0.2):
                return "yes"
            # What the firmware says is little, and the journal soon much.
            said = self.machine.serial.read_bytes()[:20000] if self.machine.serial.exists() else b""
            if b"UEFI Interactive Shell" in said and b"systemd[1]" not in said:
                return "shell"
            return "silent" if self.lit and time.monotonic() - self.lit > 45 else None

        up = self.wait("the start ended", 300, answers, name, every=0.1)
        if up == "yes" and not self.start_picture:
            # The system may answer before its picture is drawn.
            self.wait("the start picture", 30, lambda: self.start_picture, name, every=0.1)
        self.check(f"{name}: the start picture was there", self.start_picture)
        if up == "yes":
            return
        if not up:
            # The text behind the picture.
            self.machine.press("esc")
            time.sleep(2)
        self.picture(f"{name}-stuck")
        said = self.machine.serial.read_text(errors="replace")
        if up == "shell":
            lines = [line for line in re.sub("\x1b\\[[0-9;=]*[A-Za-z]", "", said).splitlines() if "BdsDxe" in line]
            raise Stop(f"{name}: the firmware found nothing to start:\n" + "\n".join(lines))
        if "systemd[1]" in said:
            lines = [line for line in said.splitlines() if re.search("skyarch-trial|virtio|vport|credential", line, re.I)]
            say(f"{self.machine.serial.name} has the journal. On the trial's way in:\n" + "\n".join(lines[-30:])[-4000:])
        else:
            say(f"{self.machine.serial.name} has no journal: systemd didn't get or start the trial's units")
        if up:
            raise Stop(f"{name}: the screen shows a desktop or login for 45 s, but the trial's way in is silent: a fault of the trial")
        raise Stop(f"{name}: its system didn't come up within 5 minutes; the last pictures show where it stopped")

    def units(self, name, user):
        m = self.machine
        state = m.run("systemctl is-system-running --wait", 180) or m.said
        failed = m.run("systemctl --failed --plain --no-legend; systemctl --failed --quiet --plain --no-legend"
                       " | cut -d' ' -f1 | xargs -r -n1 journalctl -b --no-pager -n 15 -u")
        self.check(f"{name}: no failed units (the system is {state})", failed == "", failed or m.said)
        failed = m.run("systemctl --user --failed --plain --no-legend", user=user)
        self.check(f"{name}: no failed units of {user}'s", failed == "", failed or m.said)

    def desktop(self, name, user):
        m = self.machine
        there = self.wait(
            f"{user}'s desktop", 120, lambda: m.run("hyprctl -i 0 layers | grep -q skyarch-bar", user=user) is not None, name
        )
        why = "" if there else m.run(
            f"loginctl; pgrep -au {user}; hyprctl -i 0 layers; journalctl -b --no-pager -n 40 _UID=$(id -u {user})") or m.said
        time.sleep(5)
        self.picture(f"{name}-desktop")
        return self.check(f"{name}: {user}'s desktop comes up, with the bar", there, why)

    # The installer's window.

    def controls(self):
        said = self.machine.run("skyarch a11y --json", 30, user=self.user)
        try:
            return json.loads(said)["controls"] if said else []
        except ValueError:
            return []

    def has(self, name):
        return any(name in control["name"] for control in self.controls())

    def focused(self):
        """The name of the control that has the keyboard, or of what it is a part of."""
        above = []
        for control in self.controls():
            above = [one for one in above if one["depth"] < control["depth"]] + [control]
            if "focused" in control["states"]:
                named = [one["name"] for one in above[-3:] if one["name"]]
                return named[-1] if named else ""
        return ""

    def to(self, name, key="tab"):
        """Goes with a key to the control with this name, or one of these; with … at its end, whose name begins so."""
        names = [name] if isinstance(name, str) else name
        seen = []
        for _ in range(60):
            at = self.focused()
            if any(at == one or one.endswith("…") and at.startswith(one[:-1]) for one in names):
                return
            seen.append(at)
            self.machine.press(key)
            time.sleep(0.25)
        raise LookupError(f"{name!r} can't be reached with the {key} key. On the way: {list(dict.fromkeys(seen))}")

    def button(self, name):
        self.to(name)
        self.machine.press("spc")
        time.sleep(1.5)

    def fill(self, name, text):
        self.to(name)
        self.machine.type(text)

    def choose(self, name, group):
        """One card of a group: Tab goes in and out of it, the arrows within it."""
        self.to(group)
        self.to(name, "down")
        self.machine.press("spc")
        time.sleep(0.5)

    def through_the_window(self, drive, encrypt, place):
        m = self.machine
        self.button("Install")
        self.button("I understand…")
        self.button("Next")
        self.picture("window-language")
        self.button("Next")
        if not self.wait("the page of the disk", 20, lambda: self.has("Encrypt it") and self.has(drive)):
            raise LookupError("The page of the disk doesn't come after the language's. Is the medium online?")
        self.choose(drive, ["TRIAL-…"])
        # An empty disk has nothing that could stay, so nothing is asked.
        if place != "disk" or self.has(PLACES["disk"]):
            self.choose(PLACES.get(place, ONE), [*PLACES.values(), ONE])
            if place not in PLACES:
                self.button(place)
            self.picture("window-place")
        if encrypt:
            self.button("Encrypt it…")
        self.picture("window-drive")
        self.button("Next")
        self.fill("User name", USER)
        self.fill("Password", PASSWORD)
        self.fill("The password again", PASSWORD)
        if encrypt:
            self.button("Unlock the disk with it too")
            self.fill("Passphrase for the disk", PASSPHRASE)
            self.fill("The passphrase again", PASSPHRASE)
        self.picture("window-you")
        self.button("Next")
        self.button("Time zone…")
        m.type("berlin\n")
        time.sleep(1)
        self.picture("window-time-zone")
        self.button("Next")
        if place != "free":
            self.to("Type …")
            m.type(re.match(r"Type (\S+) ", self.focused())[1])
        self.picture("window-review")
        self.review_page()
        self.button("Install" if place == "free" else "Erase and install")

    def through_the_bus(self, drive, encrypt, place):
        m = self.machine
        said = m.run(f"busctl --json=short call {INSTALLER} Disks")
        disks = json.loads(json.loads(said)["data"][0]) if said else []
        (self.out / "disks.json").write_text(json.dumps(disks, indent=1))
        disk = next((disk for disk in disks if disk["model"].startswith(drive)), None)
        if not disk:
            raise Stop(f"The installer has no drive {drive}: {said or m.said}")
        erase = {"disk": disk["name"], "free": ""}.get(place)
        if erase is None:
            erase = next((part["name"] for part in disk["partitions"] if part["label"] == place), None)
            if not erase:
                raise Stop(f"The installer sees no partition {place}: {disk['partitions']}")
        answers = {
            "disk": disk["name"], "disk_id": disk["id"], "layout": disk.get("layout", ""), "erase": erase, "encrypt": encrypt,
            "place": place if place in PLACES else {"partition": erase}, "user": USER,
            "host": "skyarch", "locale": "en_US.UTF-8", "keyboard": {"layout": "us", "variant": ""},
            "timezone": "Europe/Berlin",
        }
        secrets = {"password": PASSWORD} | ({"passphrase": PASSPHRASE} if encrypt else {})
        # The passwords go through a pipe, of which the call has the reading end as number 3.
        if m.run(
            f"busctl call {INSTALLER} Start sh {shlex.quote(json.dumps(answers))} 3 "
            f"3< <(printf %s {shlex.quote(json.dumps(secrets))})"
        ) is None:
            raise Stop(f"The installer refused: {m.said}")

    def state(self):
        """How the install stands: its state, stage and message."""
        said = self.machine.run(f"for of in State Stage Message; do busctl --json=short get-property {INSTALLER} $of; done")
        words = [json.loads(line)["data"] for line in (said or "").splitlines()]
        return words if len(words) == 3 else ["", "", self.machine.said]

    def agree(self):
        """Holds Super+Y, which has been asked for."""
        time.sleep(1.5)
        self.picture("super-y")
        for _ in range(3):
            self.machine.press("meta_l", "y", seconds=3)
            if self.state()[0] != "confirm":
                break

    def install(self, drive=TARGET, encrypt=False, place="disk"):
        """From the medium's desktop to a system that is installed, and the restart."""
        m = self.machine
        by_window = True
        try:
            self.through_the_window(drive, encrypt, place)
            if not self.wait("Super+Y is asked for", 20, lambda: self.state()[0] == "confirm"):
                raise LookupError(f"The installer didn't ask for Super+Y: {self.state()}")
        except (LookupError, TypeError) as error:
            by_window = False
            self.picture("window-failed")
            controls = [f"{c['role']} {c['name']!r} {','.join(c['states'])}" for c in self.controls()]
            self.check("installing through the window", False, "\n".join([*controls, str(error)]))
            self.through_the_bus(drive, encrypt, place)
            self.wait("Super+Y is asked for", 20, lambda: self.state()[0] == "confirm")
        self.agree()
        before = ""

        def ended():
            nonlocal before
            state, stage, message = self.state()
            if stage and stage != before:
                say(f"installing: {stage}")
                before = stage
            return (state, message) if state in ("done", "failed", "ready") else None

        # A mirror may be slow; what it does all the time is in installer.log.
        end = self.wait("the install ended", 40 * 60, ended, "installing", every=5) or ("still " + before, "after 40 minutes")
        self.picture("installed")
        log = m.run("journalctl -b --no-pager -o cat -u skyarch-installd | tail -n 25")
        if not self.check("skyarch is installed", end[0] == "done", f"{end}\n{log}"):
            raise Stop("Without an installed system there is nothing more to try")
        # archinstall goes on after some failures, and the new system then lacks something.
        wrong = m.run("journalctl -b --no-pager -o cat | grep -E "
                      "'arch-chroot-[0-9]+_mnt.service|^Failed to run|^Error generating initramfs' || true")
        self.check("nothing went wrong on the way", wrong == "", wrong or m.said)
        self.firmware_list()
        if self.clock:
            self.was_put_right()
        if by_window:
            self.done_page()
        self.logs("medium")
        try:
            if by_window:
                self.button("Restart")
            else:
                m.begin("systemctl reboot")
        except LookupError as error:
            self.check("the button Restart", False, error)
        except Stop:
            pass  # It was that quick.
        self.gone("the computer restarts")

    def firmware_list(self):
        """After an install: the firmware starts skyarch first, from the partition that is there."""
        m = self.machine
        said = m.run("efibootmgr -v") or m.said
        (self.out / "medium-firmware.txt").write_text(said)
        # Another system's partition to start from comes before skyarch's.
        parts = m.run(f"lsblk -nro PARTUUID,PARTTYPE {DISK} | grep -i c12a7328-f81f-11d2-ba4b-00a0c93ec93b") or ""
        ours = parts.split("\n")[-1].split(" ")[0].lower()
        order = re.search(r"^BootOrder: (\w+)", said, re.M)
        first = re.search(rf"^Boot{order[1]}.*", said, re.M) if order else None
        lines = [line.lower() for line in said.splitlines() if "systemd-boot" in line.lower()]
        self.check(
            "the firmware will start skyarch, from its partition",
            bool(ours and first and ours in first[0].lower() and "systemd-bootx64.efi" in first[0].lower()),
            f"{ours}\n{said}",
        )
        self.check("it has one line for skyarch, and none that leads nowhere", len(lines) == 1 and "00000000-0000" not in said, said)

    def review_page(self):
        """What else a trial looks at on the window's last page before the install."""

    def done_page(self):
        """And on the one after it."""

    def went_ahead(self):
        """The kernel took the time from the clock of the virtual PC, which is wrong. Then the network comes."""
        m = self.machine
        said = m.run("journalctl -b -k -o cat | grep -oP 'setting system clock to .*\\(\\K[0-9]+'; "
                     "date +%s; cut -d. -f1 /proc/uptime")
        words = [int(word) for word in (said or "").split()]
        if len(words) == 3:
            # When it started, by the clock of this computer.
            ahead = (words[0] - (time.time() - words[2])) / 60
            self.check(f"the medium started with a clock that is {ahead:.0f} minutes ahead", abs(ahead - self.clock) < 3)
        else:
            self.check("the medium says what its clock was", False, said or m.said)
        self.check("no keyring was made with that clock", m.run("[[ ! -e /etc/pacman.d/gnupg/trustdb.gpg ]]") is not None, m.said)
        m.ask("set_link", name="net", up=True)
        online = self.wait("online", 90, lambda: m.run("nmcli -g CONNECTIVITY general") == "full", "medium", every=2)
        self.check("the medium is online after it started", online, m.said)

    def was_put_right(self):
        """After the install: the keyring is of the right time, or the clock stood, where no time is to be had."""
        m = self.machine
        said = m.run("timedatectl show -p NTPSynchronized --value; date +%s; stat -c %Y /etc/pacman.d/gnupg/pubring.gpg")
        words = (said or "").split()
        if not self.check("the clock and the keyring say their time", len(words) == 3, said or m.said):
            return
        off = (int(words[1]) - time.time()) / 60
        if words[0] == "yes":
            self.check("the clock was put right", abs(off) < 2, f"it is {off:.0f} minutes off")
        else:
            say(f"no time server can be reached from here, and the clock stayed {off:.0f} minutes ahead")
        self.check("the keyring isn't from the future", int(words[2]) <= int(words[1]), said)

    # The installed system.

    def unlock(self):
        """Types the disk's passphrase into the start picture: a wrong one first, and each until the system goes on."""
        on = began = time.monotonic()
        tries = 0

        def meanwhile():
            nonlocal began, tries
            # From when the picture is there, or should long be. A disk that isn't open after a while didn't get all the letters.
            if not self.start_picture and time.monotonic() - on < 60:
                began = time.monotonic()
            elif time.monotonic() - began > (6 if tries < 2 else 45) and tries < 4:
                self.picture(f"passphrase-{tries}")
                self.machine.type("wrong\n" if tries == 0 else PASSPHRASE + "\n")
                tries, began = tries + 1, time.monotonic()
                time.sleep(1)
                self.picture(f"passphrase-{tries}-typed")

        return meanwhile

    def installed(self, drives, encrypt):
        name = "installed"
        self.start(name, drives, meanwhile=self.unlock() if encrypt else None)
        m, self.user = self.machine, USER
        self.check("the start menu is on the screen, with skyarch", "skyarch (" in self.start_menu, self.start_menu or "no picture shows it")
        kinds = m.run("lsblk -snro FSTYPE,TYPE $(findmnt -no SOURCE / | sed 's/\\[.*//')") or m.said
        self.check(f"its drive is {'' if encrypt else 'not '}encrypted", ("crypto_LUKS" in kinds) == encrypt, kinds)
        graphical = self.wait(
            "the login screen", 60, lambda: m.run("pgrep -u greeter -x skyarch-greeter && sleep 3") is not None, "login"
        )
        self.picture("login")
        if self.check("the login screen comes up", graphical, m.run("journalctl -b --no-pager -t skyarch-login -t greetd | tail -n 20")):
            m.type(PASSWORD + "\n")
        else:
            # The text login, so that the rest is tried.
            m.type(USER + "\n")
            time.sleep(2)
            m.type(PASSWORD + "\n")
        time.sleep(2)
        self.picture("signing-in")
        self.desktop(name, USER)
        self.units(name, USER)
        self.updates()
        self.more()
        for what, script in {
            "root's password is locked": "[[ $(passwd -S root) == 'root L '* ]]",
            "nothing of the medium is left": "for of in /etc/pacman.d/skyarch*-medium.conf /usr/share/skyarch-medium "
            "/etc/greetd/live.toml /home/live; do if [[ -e $of ]]; then echo $of; exit 1; fi; done; "
            "! id live 2>/dev/null && ! pacman -Q skyarch-installer 2>/dev/null",
            "its name is skyarch": "readlink /etc/os-release; cat /etc/os-release; grep -qx ID=skyarch /etc/os-release",
            "its name in the start menu is skyarch": "bootctl list --no-pager; bootctl list --no-pager | grep -qi 'title: *skyarch'",
        }.items():
            self.check(what, m.run(script) is not None, m.said)
        self.logs(name)
        m.begin("systemctl poweroff")
        self.gone("it shuts down")

    def updates(self):
        m = self.machine
        # The list with all of Arch (docs/arch-copy.md), or the one before that.
        ours = (m.run("pacman-conf --repo-list | grep -xm1 -e tested -e skyarch") or "skyarch").strip()
        if ours == "tested":
            # Beside it pacman would take from Arch's own lists what nobody tried.
            self.check("all packages come from the tested list", m.run('[[ $(pacman-conf --repo-list) == tested ]]') is not None, m.said)
        servers = m.run(f"pacman-conf --repo {ours} Server")
        self.check("its updates come from r2.skyarch.ai", (servers or "").startswith("https://r2.skyarch.ai/"), m.said)
        # The list has to be signed by our key, which has to be in its keyring.
        self.check("the lists can be looked up", m.run("pacman -Sy", 180) is not None, m.said)
        good = m.run(f"d=$(mktemp -d) && chmod 755 $d && pacman -Sw --noconfirm --cachedir $d {ours}/skyarch-keyring", 120)
        self.check("a package of ours can be had, with its signature", good is not None, m.said)
        try:
            good, why = self.updates_page()
        except (LookupError, TypeError) as error:
            good, why = False, error
        self.picture("updates")
        if not good:
            why = f"{why}\n{m.run('journalctl -b --no-pager -n 30 -t skyarchd -t skyarch-settings -t skyarch-pkgd') or m.said}"
        self.check("the page Updates in Settings looks for updates and says what there is", good, why)
        say(f"new since the medium was made: {len((m.run('pacman -Qu') or '').splitlines())} packages")

    def updates_page(self):
        """Has the page look, as the person does: only who sits at the computer may, and this script's own calls don't count
        as that. Whether it went well, and what the page says."""
        m = self.machine
        # Away from the window that sets skyarch up.
        m.press("meta_l", "2")
        time.sleep(1)
        if m.run("systemd-run --user --collect --quiet --unit=trial-settings skyarch-settings updates", user=USER) is None:
            return False, m.said
        # It may be looking already, by itself.
        if not self.wait("the page Updates", 180, lambda: self.has("Check now"), "updates", every=2):
            return False, "There is no \"Check now\": " + self.words()
        self.button("Check now")
        self.wait("the look for updates", 180, lambda: self.has("Check now"), "updates", every=2)
        kept = m.run(f"cat /home/{USER}/.local/state/skyarch/updates.json") or "{}"
        words, kept = self.words(), json.loads(kept)
        good = re.search(r"Up to date|updates? (is|are) waiting|Better wait", words) and "Checked " in words
        return bool(good and kept.get("checked") and not kept.get("problem")), f"{kept.get('problem')}\n{words}"

    def words(self):
        return " | ".join(control["name"] for control in self.controls() if control["name"])

    def more(self):
        """What else a trial looks at in the new system."""

    # The end.

    def logs(self, name):
        for file, script in {
            "journal": "journalctl -b --no-pager",
            "installer": "journalctl -b --no-pager -o cat -u skyarch-installd; cat /var/log/archinstall/install.log",
            "packages": "pacman -Q",
        }.items():
            self.machine.run(script, 20)
            (self.out / f"{name}-{file}.txt").write_text(self.machine.said)

    def gone(self, what):
        """The virtual PC goes off by itself, as it also does instead of starting again."""
        for _ in range(180):
            if not self.machine.is_on():
                break
            time.sleep(0.5)
        self.check(what, not self.machine.is_on(), "it was still on after 90 seconds")
        self.end()

    def end(self):
        if self.machine:
            self.machine.off()
            self.machine = None

    def leave(self):
        """After a failure: a last picture and the logs, if the virtual PC is still on, and its end."""
        if self.machine and self.machine.is_on():
            try:
                self.picture("stopped")
                self.logs(self.machine.name)
            except Exception:
                pass
        self.end()

    def stopped(self, error):
        """A failure after which nothing more of a part can be tried."""
        if not isinstance(error, Stop):
            traceback.print_exc()
        words = str(error) or type(error).__name__
        say(f"STOPPED: {words}")
        print(f"::error::{' '.join(words.split())[-300:]}", flush=True)
        self.failed.append(words.splitlines()[0])
        self.leave()


# ------------------------------------------------------------------------------------------------ the trials


def medium(trial, drives, name="medium"):
    trial.start(name, drives, stick=trial.iso)
    trial.desktop(name, "live")
    if trial.clock:
        trial.went_ahead()
    there = trial.wait("the installer's window", 60, lambda: trial.has("Welcome to skyarch"), name, every=1)
    trial.picture("window")
    return trial.check("the medium opens the installer's window", there, trial.machine.said)


def start(trial, _options):
    drive = trial.out / "empty.qcow2"
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", drive, "40G"], check=True)
    medium(trial, [(drive, "qcow2", TARGET)])
    trial.units("medium", "live")
    network = trial.machine.run("nmcli -g STATE,CONNECTIVITY general")
    trial.check("the medium is online", (network or "").startswith("connected:full"), network or trial.machine.said)
    say(trial.machine.run("free -m; df -h / /run/archiso/* 2>/dev/null; head -3 /etc/os-release") or trial.machine.said)
    trial.logs("medium")


def erase(trial, options):
    drive, beside, before = trial.out / "target.qcow2", trial.out / "beside.img", trial.out / "beside.sums"
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", drive, "40G"], check=True)
    subprocess.run([HERE / "disks.sh", "windows", beside], check=True)
    before.write_bytes(subprocess.run([HERE / "disks.sh", "sums", beside], check=True, stdout=subprocess.PIPE).stdout)
    drives = [(drive, "qcow2", TARGET), (beside, "raw", BESIDE)]
    medium(trial, drives)
    try:
        trial.install(TARGET, options.encrypt)
    finally:
        # Also after a failure: that is when a drive that wasn't meant would be written to.
        trial.leave()
        same = subprocess.run([HERE / "disks.sh", "same", before, beside], stderr=subprocess.PIPE, text=True)
        trial.check("the other drive is as it was", same.returncode == 0, same.stderr)
    trial.installed(drives, options.encrypt)
    if not options.encrypt:
        trial.forget()
        trial.start("forgotten", drives)
        trial.check("it starts also when the firmware has forgotten it", True)
        trial.machine.begin("systemctl poweroff")
        trial.gone("it shuts down again")


def arguments(description, name, choices):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("iso", type=pathlib.Path)
    parser.add_argument("out", type=pathlib.Path)
    parser.add_argument(name, choices=choices)
    parser.add_argument("--encrypt", action="store_true")
    parser.add_argument("--clock", type=int, default=0, metavar="MINUTES")
    parser.add_argument("--graphics", choices=["software", "virgl"], default="software")
    return parser


def carry_out(trial, go):
    """All of a trial, and the end of this program. Whatever goes wrong, there is something to read."""
    try:
        go()
    except Exception as error:
        trial.stopped(error)
    finally:
        trial.end()
        for name in ("screen.ppm", "firmware.fd", "qmp", "port", "empty.qcow2", "target.qcow2", "target.img", "beside.img", "elsewhere.img"):
            (trial.out / name).unlink(missing_ok=True)
    say(f"{len(trial.failed)} NOT OK: {'; '.join(trial.failed)}" if trial.failed else "all is well")
    sys.exit(bool(trial.failed))


def main():
    options = arguments("Tries skyarch's live medium in a virtual PC.", "trial", ["start", "erase"]).parse_args()
    trial = Trial(options)
    carry_out(trial, lambda: {"start": start, "erase": erase}[options.trial](trial, options))


if __name__ == "__main__":
    main()
