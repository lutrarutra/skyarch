"""Has the code of Asahi's installer read our list and install our image, into files instead of partitions. try-images.sh
starts it where the Mac's script would start the installer: in the installer's folder, with the environment that it gives.

  try-asahi.py IMAGES DISK    the folder with the images; where the partitions go
"""

import json
import os
import pathlib
import re
import subprocess
import sys
import types

images, disk = map(pathlib.Path, sys.argv[1:])
sys.path.insert(0, os.getcwd())
import main  # noqa: E402  Asahi's, from here on
import m1n1  # noqa: E402
import osinstall  # noqa: E402
import util  # noqa: E402

assert util.DISTRO == "skyarch" and util.DISTRO_DOCS.startswith("https://")
assert not {"REPORT", "REPORT_TAG", "EXPERT"} & set(os.environ), "it could send a report"
data = json.load(open("installer_data.json"))
[template] = data["os_list"]
version = template["name"].removeprefix("skyarch ")
image = pathlib.Path("os") / template["package"]
if not image.exists():
    print("The installer starts without an image")
    sys.exit()
assert image.read_bytes() == (images / image.name).read_bytes()

# Which firmware it takes, on an M1 Pro and an M2 with macOS 13.5, and with a newer one.
for chip, device in ((0x6000, "j316sap"), (0x8112, "j413ap")):
    for macos, boot, firmware in (("13.5", "iBoot-8422.141.2", "22.7.74.0.0,0"), ("26.2", "iBoot-13822.61.10", "25.3.62.0.0,0")):
        it = types.SimpleNamespace(expert=False, device=main.DEVICES[device], sysinfo=types.SimpleNamespace(
            sys_firmware=boot, macos_ver=macos, sfr_full_ver=firmware, chip_id=chip, device_class=device))
        assert main.InstallerMain.choose_ipsw(it, template["supported_fw"]).version == "13.5"

names = iter(("efi", "root"))
disk.mkdir(parents=True, exist_ok=True)
made = []


class Disks:
    """diskutil's part: partitions are files, and the EFI partition a folder."""

    def addPartition(self, after, kind, form, size):
        made.append((after, kind, form, size))
        return types.SimpleNamespace(name=next(names), uuid="ABCD")

    def mount(self, name):
        (disk / name).mkdir(exist_ok=True)
        return str(disk / name)


def opened(name, mode="r"):
    if name.startswith("/dev/r"):
        name = disk / name.removeprefix("/dev/r")
        name.touch()
    return open(name, mode)


formatted = []
osinstall.open = opened
osinstall.subprocess = types.SimpleNamespace(run=lambda args, **_: formatted.append(args), PIPE=subprocess.PIPE)
installer = osinstall.OSInstaller(Disks(), data, template)
installer.load_package()
assert installer.expandable and installer.needs_firmware
script = next(images.parent.glob("install.sh")).read_text()
needed = int(re.search(r"^needed=(\d+)$", script, re.M)[1])
assert needed == main.STUB_SIZE + installer.min_recommended_size, "the script asks for another size than the installer"
total = needed - main.STUB_SIZE
installer.partition_disk("disk0s2", total)
assert [kind for _, kind, _, _ in made] == ["%EFI%", "%Linux%"] and sum(size for *_, size in made) == total
assert ["-I", "0x5c7a2c01"] == formatted[0][formatted[0].index("-I"):][:2]

firmware = disk / "firmware"
firmware.mkdir(exist_ok=True)
(firmware / "firmware").touch()
installer.firmware_package = types.SimpleNamespace(path=firmware)
stub = types.SimpleNamespace(icon_path=disk / "icon", boot_obj_path=disk / "boot.bin")
installer.install(stub)
assert (disk / "icon").read_bytes() == b"icon"
assert b"chainload=abcd;m1n1/boot.bin" in (disk / "boot.bin").read_bytes()
assert m1n1.extract_vars(disk / "boot.bin")
print("\nAsahi's installer took it: skyarch", version)
