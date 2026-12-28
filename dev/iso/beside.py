#!/usr/bin/env python3
"""Tries in a virtual PC what only one can show of an install next to another system: docs/installing.md, Next to another
system. Works with trial.py and disks.sh beside it, and needs what they need, and `systemd-bootx64.efi` (on Ubuntu the
package systemd-boot-efi).

    beside.py ISO OUT windows [--encrypt]    into the free space next to Windows' partitions
    beside.py ISO OUT data [--encrypt]       in place of the partition "Data", Windows' stay
    beside.py ISO OUT linux [--encrypt]      into the free space next to another Linux
    beside.py ISO OUT windows-elsewhere      into the free space of a drive that Windows only starts from: its own is another
        --cut                                the virtual PC goes off in the middle of a first try

Checked are: every other partition and its line in the drive's table, byte by byte, after each step; that the new system
starts; that its start menu starts the other one, once, before any passphrase is asked for; that the firmware still
knows the other one. In the other system's place there is a start program that switches the PC off at once: that is how
it shows that it was started. OUT gets pictures and logs as trial.py's trials do.
"""

import hashlib
import json
import pathlib
import re
import subprocess
import time

import trial
from trial import BESIDE, DISK, HERE, TARGET, Machine, Stop, say

ESP = 1
# Of the drives that disks.sh makes: the other system's start file, how the firmware lists it, where skyarch goes, and the
# number of the partition that goes for it.
KINDS = {
    # The firmware has forgotten this one, so the menu's entry has to add it again.
    "windows": ("/EFI/Microsoft/Boot/bootmgfw.efi", None, "free", None),
    "data": ("/EFI/Microsoft/Boot/bootmgfw.efi", "Windows Boot Manager", "Data", 4),
    "windows-elsewhere": ("/EFI/Microsoft/Boot/bootmgfw.efi", None, "free", None),
    "linux": ("/EFI/other/loader.efi", "Other Linux", "free", None),
}
OFF = "timeout 0\nauto-poweroff yes\ndefault auto-poweroff\n"


def quiet(*command, **more):
    return subprocess.run([str(word) for word in command], check=True, stdout=subprocess.PIPE, **more).stdout


class Beside(trial.Trial):
    def __init__(self, options):
        super().__init__(options)
        self.kind, self.encrypt, self.loader = options.drive, options.encrypt, options.loader
        self.file, self.listed, self.place, self.number = KINDS[self.kind]
        self.image = self.out / "target.img"
        self.drives = [(self.image, "raw", TARGET)]
        self.elsewhere = self.out / "elsewhere.img" if self.kind == "windows-elsewhere" else None
        if self.elsewhere:
            self.drives.append((self.elsewhere, "raw", BESIDE))

    # The drive.

    def make(self):
        quiet(HERE / "disks.sh", self.kind, self.image)
        parts = json.loads(quiet("sfdisk", "--json", self.image))["partitiontable"]["partitions"]
        self.stay = [number for number in range(1, len(parts) + 1) if number != self.number]
        esp = parts[ESP - 1]
        self.esp = esp["start"] * 512, esp["size"] * 512
        files = f"{self.image}@@{self.esp[0]}"
        if self.kind != "linux":
            quiet("mmd", "-i", files, "::/EFI/Microsoft/Boot")
        quiet("mcopy", "-o", "-i", files, self.loader, f"::{self.file}")
        quiet("mmd", "-i", files, "::/loader")
        quiet("mcopy", "-i", files, "-", "::/loader/loader.conf", input=OFF.encode())
        self.sums = self.out / "before.sums"
        self.sums.write_bytes(quiet(HERE / "disks.sh", "sums", self.image))
        self.whole = self.start_partition()
        if self.elsewhere:
            quiet(HERE / "disks.sh", "windows-only", self.elsewhere)
            self.other_sums = self.out / "elsewhere.sums"
            self.other_sums.write_bytes(quiet(HERE / "disks.sh", "sums", self.elsewhere))

    def start_partition(self):
        """disks.sh compares its files; nothing of it at all may be written to."""
        start, size = self.esp
        with open(self.image, "rb") as drive:
            drive.seek(start)
            return hashlib.sha256(drive.read(size)).hexdigest()

    def unharmed(self, when):
        """Only while the virtual PC is off."""
        but = [str(self.number)] if self.number else []
        same = subprocess.run([HERE / "disks.sh", "same", self.sums, self.image, *but], stderr=subprocess.PIPE, text=True)
        good = same.returncode == 0 and self.start_partition() == self.whole
        self.check(f"{when}: all of the other system is as it was", good, same.stderr or "its start partition was written to")
        if self.elsewhere:
            same = subprocess.run([HERE / "disks.sh", "same", self.other_sums, self.elsewhere], stderr=subprocess.PIPE, text=True)
            self.check(f"{when}: Windows' own drive is as it was", same.returncode == 0, same.stderr)

    # The installer.

    def medium(self, name):
        trial.medium(self, self.drives, name)
        if self.listed:
            # Each time: QEMU's firmware may drop the others when it is told to start from the stick.
            path = self.file.replace("/", "\\")
            tell = f"efibootmgr | grep -q '{self.listed}' || efibootmgr -q -c -d {DISK} -p {ESP} -l '{path}' -L '{self.listed}'"
            self.check("the firmware is told of the other system", self.machine.run(tell) is not None, self.machine.said)

    def review_page(self):
        if self.kind != "linux":
            said = "Windows stays on this computer"
            self.check("the window warns of Secure Boot and BitLocker", self.has(said), self.words())

    def done_page(self):
        there = json.loads(self.machine.run(f"busctl --json=short get-property {trial.INSTALLER} Menu") or '{"data": []}')["data"]
        self.check("the installer names what is in the start menu", len(there) == 1, there or self.machine.said)
        said = f"choose between skyarch and {' and '.join(there)}."
        self.check("the window's last page names it too", self.has(said), self.words())

    def cut(self):
        """A first try, without the window, and the power goes while packages are being written."""
        self.medium("first")
        self.through_the_bus(TARGET, self.encrypt, self.place)
        self.wait("Super+Y is asked for", 20, lambda: self.state()[0] == "confirm")
        self.agree()
        self.wait("the base is being installed", 600, lambda: self.state()[1] == "base" or self.state()[0] == "failed", every=2)
        state = self.state()
        if self.check("the first try came to where it is cut off", state[:2] == ["installing", "base"], state):
            time.sleep(20)
            self.picture("cut-off")
            self.machine.process.kill()
        self.leave()

    # The new system.

    def more(self):
        m = self.machine
        there = m.run("cat /boot/loader/entries/00-other-1.conf /boot/loader/loader.conf; efibootmgr -v") or m.said
        (self.out / "menu.txt").write_text(there)
        self.check("the other system is in the start menu", f":{self.file}" in there, there)
        title = (re.search(r"^title\s+(.+)$", there, re.M) or ["", ""])[1].strip()
        self.check("the picture of the start menu has both systems", bool(title) and title in self.start_menu, f"{title!r} / {self.start_menu}")
        if self.listed:
            self.check("the firmware still knows the other system", self.listed in there, there)
        used = m.run(f"for n in {' '.join(map(str, self.stay))}; do lsblk -nro NAME,MOUNTPOINTS {DISK}$n; done | awk 'NF > 1'")
        self.check("no swap or folder of the other system is in use", used == "", used or m.said)
        # As if it were chosen in the menu, for the next start only.
        self.check("the menu takes a choice", m.run("bootctl set-oneshot 00-other-1.conf") is not None, m.said)

    def goes_off(self, name, what, seconds):
        """QEMU ends where a computer starts again, so each start is one of these."""
        say(f"starting {name}")
        self.start_picture, self.start_menu, self.lit = False, "", None
        self.machine = Machine(self, name, self.drives)
        try:
            self.wait(what, seconds, lambda: not self.machine.is_on(), name, every=0.3)
        except Stop:
            # It went off while a picture was taken.
            time.sleep(2)
        self.check(what, not self.machine.is_on(), f"it was still on after {seconds} seconds")
        self.end()

    def menu(self):
        self.goes_off("menu", "the menu's entry restarts the computer, without a passphrase", 120)
        self.goes_off("other", "the firmware starts the other system next", 60)
        self.start("again", self.drives, meanwhile=self.unlock() if self.encrypt else None)
        self.check("after that skyarch starts again", True)
        self.machine.begin("systemctl poweroff")
        self.gone("it shuts down again")

    def go(self, cut):
        self.make()
        if cut:
            try:
                self.cut()
            except Exception as error:
                # An install may still work.
                self.stopped(error)
            self.unharmed("cut off")
        try:
            self.medium("medium")
            self.install(TARGET, self.encrypt, self.place)
        finally:
            self.leave()
            self.unharmed("installed")
        try:
            self.installed(self.drives, self.encrypt)
            self.menu()
        finally:
            self.leave()
            self.unharmed("used")


def main():
    parser = trial.arguments("Tries skyarch's medium next to another system.", "drive", list(KINDS))
    parser.add_argument("--cut", action="store_true")
    parser.add_argument("--loader", type=pathlib.Path, default="/usr/lib/systemd/boot/efi/systemd-bootx64.efi")
    options = parser.parse_args()
    one = Beside(options)
    trial.carry_out(one, lambda: one.go(options.cut))


if __name__ == "__main__":
    main()
