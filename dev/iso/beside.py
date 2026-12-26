#!/usr/bin/env python3
"""Tries in a virtual PC what only one can show of an install next to another system: docs/installing.md, Next to another
system. Works with trial.py and disks.sh beside it, and needs what they need, and `systemd-bootx64.efi` (on Ubuntu the
package systemd-boot-efi).

    beside.py ISO OUT windows [--encrypt]    into the free space next to Windows' partitions
    beside.py ISO OUT data [--encrypt]       in place of the partition "Data", Windows' stay
    beside.py ISO OUT linux [--encrypt]      into the free space next to another Linux
        --cut                                the virtual PC goes off in the middle of a first try

Checked are: every other partition and its line in the drive's table, byte by byte, after each step; that the new system
starts; that its start menu starts the other one, once, before any passphrase is asked for; that the firmware still
knows the other one. In the other system's place there is a start program that switches the PC off at once: that is how
it shows that it was started. OUT gets pictures and logs as trial.py's trials do.
"""

import argparse
import hashlib
import json
import pathlib
import shlex
import subprocess
import sys
import time

import trial
from trial import HERE, INSTALLER, PASSWORD, PASSPHRASE, TARGET, USER, Machine, Stop, say

ESP = 1
# Of the drives that disks.sh makes: the other system's start file, how the firmware lists it, and the partition that goes.
KINDS = {
    # The firmware has forgotten this one, so the menu's entry has to add it again.
    "windows": ("/EFI/Microsoft/Boot/bootmgfw.efi", None, None),
    "data": ("/EFI/Microsoft/Boot/bootmgfw.efi", "Windows Boot Manager", 4),
    "linux": ("/EFI/other/loader.efi", "Other Linux", None),
}
OFF = "timeout 0\nauto-poweroff yes\ndefault auto-poweroff\n"


def quiet(*command, **more):
    return subprocess.run([str(word) for word in command], check=True, stdout=subprocess.PIPE, **more).stdout


class Beside(trial.Trial):
    def __init__(self, options):
        super().__init__(options)
        self.kind, self.encrypt = options.drive, options.encrypt
        self.file, self.listed, self.number = KINDS[self.kind]
        self.image = self.out / "target.img"
        self.drives = [(self.image, "raw", TARGET)]
        self.make(options.loader)

    # The drive.

    def make(self, loader):
        quiet(HERE / "disks.sh", self.kind, self.image)
        parts = json.loads(quiet("sfdisk", "--json", self.image))["partitiontable"]["partitions"]
        self.parts = [(part["start"] * 512, part["size"] * 512) for part in parts]
        esp = f"{self.image}@@{self.parts[ESP - 1][0]}"
        quiet("mcopy", "-o", "-i", esp, loader, f"::{self.file}")
        quiet("mmd", "-i", esp, "::/loader")
        quiet("mcopy", "-i", esp, "-", "::/loader/loader.conf", input=OFF.encode())
        if self.kind != "linux":
            # What Windows' partition is known by; the installer only looks at the names.
            start, size = self.parts[2]
            alone, file = self.out / "windows.ntfs", self.out / "Windows"
            file.write_bytes(b"made up")
            copy = ["dd", "bs=1M", "conv=sparse,notrunc", "status=none"]
            quiet(*copy, "iflag=skip_bytes,count_bytes", f"if={self.image}", f"of={alone}", f"skip={start}", f"count={size}")
            with open(alone, "ab") as end:
                end.truncate(size)
            quiet("ntfscp", "--force", "--quiet", alone, file, "Windows")
            quiet(*copy, "oflag=seek_bytes", f"if={alone}", f"of={self.image}", f"seek={start}")
            alone.unlink()
            file.unlink()
        self.sums = self.out / "before.sums"
        self.sums.write_bytes(quiet(HERE / "disks.sh", "sums", self.image))
        self.whole = self.start_partition()

    def start_partition(self):
        """disks.sh compares its files; nothing of it at all may be written to."""
        start, size = self.parts[ESP - 1]
        with open(self.image, "rb") as drive:
            drive.seek(start)
            return hashlib.sha256(drive.read(size)).hexdigest()

    def unharmed(self, when):
        but = [self.number] if self.number else []
        same = subprocess.run(
            [str(word) for word in (HERE / "disks.sh", "same", self.sums, self.image, *but)], stderr=subprocess.PIPE, text=True
        )
        good = same.returncode == 0 and self.start_partition() == self.whole
        self.check(f"{when}: all of the other system is as it was", good, same.stderr or "its start partition was written to")

    # The installer.

    def through_the_window(self, drive, encrypt):
        m = self.machine
        self.button("Install")
        self.button("I understand…")
        self.button("Next")
        self.button("Next")
        if not self.wait("the page of the drive", 20, lambda: self.has("Encrypt it")):
            raise LookupError("The page of the drive doesn't come after the language's. Is the medium online?")
        # The only drive may be chosen already.
        if not self.has("Use the free space"):
            self.button("TRIAL-…")
        self.to("Use…")
        if self.number:
            self.to("Use one partition…", "down")
            m.press("spc")
            self.button("Data…")
        else:
            m.press("spc")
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
        self.button("Next")
        self.button("Time zone…")
        m.type("berlin\n")
        time.sleep(1)
        self.button("Next")
        if self.number:
            self.to("Type …")
            m.type(f"sda{self.number}")
        self.picture("window-review")
        self.button("Erase and install" if self.number else "Install")

    def through_the_bus(self, drive, encrypt):
        m = self.machine
        said = m.run(f"busctl --json=short call {INSTALLER} Disks")
        disks = json.loads(json.loads(said)["data"][0]) if said else []
        (self.out / "drives.json").write_text(json.dumps(disks, indent=1))
        disk = next((disk for disk in disks if disk["model"].startswith(drive)), None)
        if not disk:
            raise Stop(f"The installer has no drive {drive}: {said or m.said}")
        part = next((part["name"] for part in disk["partitions"] if part["label"] == "Data"), None)
        answers = {
            "disk": disk["name"], "disk_id": disk["id"], "layout": disk["layout"], "encrypt": encrypt, "user": USER,
            "place": {"partition": part} if self.number else "free", "erase": part if self.number else "",
            "host": "skyarch", "locale": "en_US.UTF-8", "keyboard": {"layout": "us", "variant": ""},
            "timezone": "Europe/Berlin",
        }  # fmt: skip
        secrets = {"password": PASSWORD} | ({"passphrase": PASSPHRASE} if encrypt else {})
        if m.run(
            f"busctl call {INSTALLER} Start sh {shlex.quote(json.dumps(answers))} 3 "
            f"3< <(printf %s {shlex.quote(json.dumps(secrets))})"
        ) is None:  # fmt: skip
            raise Stop(f"The installer refused: {m.said}")

    def cut(self):
        """A first try, without the window, and the power goes while packages are being written."""
        m = self.machine
        self.through_the_bus(TARGET, self.encrypt)
        self.wait("Super+Y is asked for", 20, lambda: self.state()[0] == "confirm")
        m.press("meta_l", "y", seconds=3)
        there = self.wait("the base is being installed", 600, lambda: self.state()[1] == "base", every=2)
        self.check("the first try came to where it is cut off", there, self.state())
        time.sleep(20)
        m.process.kill()
        self.end()
        self.unharmed("cut off")

    # The new system.

    def updates(self):
        """Called in the new system, before it is switched off."""
        super().updates()
        m = self.machine
        there = m.run("cat /boot/loader/entries/00-other-1.conf /boot/loader/loader.conf; efibootmgr -v")
        (self.out / "menu.txt").write_text(there or m.said)
        self.check("the other system is in the start menu", f":{self.file}" in (there or ""), there or m.said)
        if self.listed:
            self.check("the firmware still knows the other system", self.listed in (there or ""), there or m.said)
        self.check("no swap or folder of another system is in use", m.run(
            "test \"$(lsblk -nro MOUNTPOINTS /dev/sda1 /dev/sda2 /dev/sda3 | tr -d '\\n')\" = ''") is not None, m.said)
        # As if it were chosen in the menu, for the next start only.
        self.check("the menu takes a choice", m.run("bootctl set-oneshot 00-other-1.conf") is not None, m.said)

    def goes_off(self, what, seconds):
        self.machine = Machine(self, self.drives)
        off = self.wait(what, seconds, lambda: not self.machine.is_on() or None, "menu", every=0.3) if self.machine else None
        self.check(what, off)
        self.end()

    def look(self, name):
        try:
            super().look(name)
        except Stop:
            pass  # It went off, which is waited for.

    def menu(self):
        """QEMU ends where a computer starts again, so each start is one of these."""
        self.goes_off("the menu's entry restarts the computer, without a passphrase", 120)
        self.goes_off("the firmware starts the other system next", 60)
        meanwhile = self.unlock() if self.encrypt else None
        self.start("again", self.drives, meanwhile=meanwhile)
        self.check("after that skyarch starts again", True)
        self.machine.begin("systemctl poweroff")
        self.gone("it shuts down again")

    def go(self, cut):
        for first in [True, False] if cut else [False]:
            trial.medium(self, self.drives)
            if self.listed and (first or not cut):
                path = self.file.replace("/", "\\")
                add = f"efibootmgr -q -c -d /dev/sda -p {ESP} -l '{path}' -L '{self.listed}'"
                self.check("the firmware is told of the other system", self.machine.run(add) is not None, self.machine.said)
            if first:
                self.cut()
        try:
            self.install(TARGET, self.encrypt)
        finally:
            if self.machine and self.machine.is_on():
                try:
                    self.logs("medium")
                except Stop:
                    pass
            self.end()
            self.unharmed("installed")
        self.installed(self.drives, self.encrypt)
        self.unharmed("used")
        self.menu()


def main():
    parser = argparse.ArgumentParser(description="Tries skyarch's medium next to another system.")
    parser.add_argument("iso", type=pathlib.Path)
    parser.add_argument("out", type=pathlib.Path)
    parser.add_argument("drive", choices=list(KINDS))
    parser.add_argument("--encrypt", action="store_true")
    parser.add_argument("--cut", action="store_true")
    parser.add_argument("--graphics", choices=["software", "virgl"], default="software")
    parser.add_argument("--loader", type=pathlib.Path, default="/usr/lib/systemd/boot/efi/systemd-bootx64.efi")
    options = parser.parse_args()
    one = Beside(options)
    try:
        one.go(options.cut)
    except Stop as error:
        say(f"STOPPED: {error}")
        print(f"::error::{' '.join(str(error).split())[-300:]}", flush=True)
        one.failed.append(str(error).splitlines()[0])
    finally:
        one.end()
        for name in ("screen.ppm", "firmware.fd", "qmp", "port", "target.img"):
            (one.out / name).unlink(missing_ok=True)
    say(f"{len(one.failed)} NOT OK: {'; '.join(one.failed)}" if one.failed else "all is well")
    sys.exit(bool(one.failed))


if __name__ == "__main__":
    main()
