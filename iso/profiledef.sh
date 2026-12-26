#!/usr/bin/env bash
# skyarch's live medium, for mkarchiso (archiso 89 or newer). `cargo xtask iso` fills in the
# repository and runs it: docs/installing.md.
# shellcheck disable=SC2034

_date=${SOURCE_DATE_EPOCH:-$(date +%s)}
iso_name="skyarch"
iso_label="SKYARCH_$(date --utc --date="@$_date" +%Y%m)"
iso_publisher="skyarch <https://skyarch.ai>"
iso_application="skyarch live medium (based on Arch Linux)"
iso_version="$(date --utc --date="@$_date" +%Y.%m.%d)"
install_dir="skyarch"
buildmodes=('iso')
# UEFI only: archinstall puts systemd-boot on the disk, which needs it.
bootmodes=('uefi.systemd-boot')
pacman_conf="pacman.conf"
airootfs_image_type="squashfs"
airootfs_image_tool_options=('-comp' 'zstd' '-Xcompression-level' '15' '-b' '1M')
# Nothing here needs more than mkarchiso's 644 and 755, owned by root.
file_permissions=()
