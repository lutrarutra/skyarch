# skyarch on Apple Silicon MacBooks

2026-12-22. What works today on which MacBook, on what base skyarch can sit, and the plan. Companion to
[architecture.md](../architecture.md), Platforms. Added 2026-12-23: one Mac in detail, tests with 16 KB pages, sleep.
How to do it at the Mac: [mac.md](../mac.md).

**Nothing here had run on a Mac when this was written**; the first one is in [first-mac.md](first-mac.md). "Read" means it was read on that day in the project's own
documentation, source or package database, linked below. "Inferred" is our conclusion from it. What was
tested is said in [What has been tested](#what-has-been-tested).

## Verdict

- **Realistic on M1 and M2 MacBooks**, all of them, microphones included. Hyprland 0.57.2 is packaged for
  aarch64 and used on these machines by others.
- **M3: only with hosted models, and slowly drawn.** Asahi's installer supports it, the GPU not yet.
- **M4, M5 and the MacBook Neo: not with Asahi.** No installer.
- **Agents that run elsewhere (Claude Code, Codex, Pi, OpenCode) are the good case.** Their aarch64 builds
  exist. A local model is slow on a base M1 or M2 (inferred: about 4 to 5 s for a first turn without a
  picture) and plausible on Pro and Max chips.
- **Won't work:** Touch ID, displays over USB-C, apps that exist only for x86 (Spotify, Slack, Discord,
  Zoom, Steam from Flathub).

## Which MacBooks

From Asahi's feature pages for [M1](https://asahilinux.org/docs/platform/feature-support/m1/),
[M2](https://asahilinux.org/docs/platform/feature-support/m2/),
[M3](https://asahilinux.org/docs/platform/feature-support/m3/) and
[M4](https://asahilinux.org/docs/platform/feature-support/m4/), read 2026-12-22 (their repository last
changed 2026-11-24), and the [7.3 progress report](https://asahilinux.org/2026/11/progress-report-7-3/)
(2026-11-07).

| | M1: Air 2020, Pro 13" 2020, Pro 14/16" 2021 | M2: Air 13" 2022 and 15" 2023, Pro 13" 2022, Pro 14/16" 2023 | M3: Air 2024, Pro 14/16" 2023 | M4, M5, Neo |
|---|---|---|---|---|
| Asahi's installer | yes | yes | yes, since the 7.3 report | no |
| Built-in display, brightness | yes; 120 Hz on 14/16" since 6.18.4, no VRR or HDR | the same | yes | no |
| GPU | OpenGL 4.6, Vulkan | OpenGL 4.6, Vulkan | **no**: a first triangle, software drawing until then | no |
| Wi-Fi, Bluetooth | yes | yes | yes | no |
| Keyboard, its light, trackpad | yes | yes | yes | trackpad: no |
| Speakers | yes, with `speakersafetyd` | yes | yes | no |
| **Microphones** | **yes** | **yes**; reports of 14" Pros where they don't appear | **yes** (7.3 report) | no |
| Webcam | yes | yes | yes | no |
| Sleep | yes | yes | yes | no |
| HDMI | 14/16" Pro | 14/16" Pro | 14/16" Pro | no |
| Displays over USB-C | in development, not shipped | the same | the same | no |
| Thunderbolt | USB 3 and network only | the same | the same | no |
| Touch Bar (13" Pros) | yes, `tiny-dfr` | yes | none | none |
| Touch ID | no | no | no | no |
| Video decoding / encoding in hardware | yes / no | yes / no | yes / no | no |

**The microphones, exactly.** MacBooks have three digital microphones behind Apple's always-on processor.
Raw, they are quiet and take in the whole room. `asahi-audio` makes a usable one of them with the beamformer
`triforce-lv2`; without those packages speech recognition gets poor sound. They also need firmware 13.5 or
later on the Asahi side, chosen at the install (`/proc/device-tree/chosen/asahi,os-fw-version`), and the
result is a **mono** source. Asahi's
[audio notes](https://github.com/AsahiLinux/docs/blob/main/docs/sw/audio-userspace.md) list the supported
models and say that on some 14" M2 Pros the driver doesn't start. A USB or Bluetooth headset is the way
round. The microphone light, where a desktop shows one, stays on.

**Speakers.** `speakersafetyd` models their temperature; without it the kernel holds their volume
down. skyarch must
never set the kernel's override.

**Sleep.** Asahi lists it as working. Read again on 2026-12-23, for the 16" M1 Pro and Max:

- **Deep sleep restarts a 16" M1 Pro** ([aurora #5923](https://github.com/aurora-silicon/linux/issues/5923), open), but only
  with the Aurora kernel, which has a driver for it. asahi-alarm's `linux-asahi` has none and offers `s2idle` alone (read in
  its source; others see the same on a 14" M1 Pro). `skyarch-hw-asahi` asks for `s2idle` all the same, so that another
  kernel, or a later one, changes nothing unasked.
- **Wi-Fi joins no network after waking**, on every waking of a 14" M1 Pro with the same chip, BCM4387, until the driver is loaded anew
  ([Asahi #439](https://github.com/AsahiLinux/linux/issues/439), open; last confirmed with kernel 7.1.6). `skyarch-wifi-wake.service` does that
  after each waking, with the commands reported there to work. It costs some seconds without Wi-Fi. Whether 7.3.9 still needs it is unknown.
- **The trackpad's click can stop after a long sleep** on a 16" M1 Pro ([#686](https://github.com/AsahiLinux/linux/issues/686), kernel
  7.2.12, twice). Nothing is done about it here; mac.md has the way round.
- **HDMI** ([#303](https://github.com/AsahiLinux/linux/issues/303), an M2 Max) **and Bluetooth** ([#692](https://github.com/AsahiLinux/linux/issues/692),
  an M2 Pro) can be gone after waking.
- **Hyprland can end the session on waking** ([omarchy-mac #453](https://github.com/omacom/omarchy-mac/issues/453), Hyprland 0.56.2, the same place in the
  code as #16305 below). Not known for 0.57.2.
- Light sleep uses more of the battery than macOS's; how much isn't measured. Only the lid and the power button wake.

## The base

| | How it is kept | Signed | For us |
|---|---|---|---|
| **[asahi-alarm](https://asahi-alarm.org)** on Arch Linux ARM | Two volunteers; packages changed 2026-12-21. 36 packages: kernel 7.3.9, boot loader, audio, Touch Bar, firmware tools | Own key, packages and database | **the base** |
| **Arch Linux ARM** (under it) | Rebuilds Arch daily: 13,565 of 15,628 packages, 97.7 % of those at Arch's version | Own key, every package | no Apple kernel by itself |
| **Arch's own port** | [Not approved](https://ports.archlinux.page/aarch64/); two community repositories, the larger with 15,489 packages | Their own keys | mainline kernel only. Look again when it is official: then only asahi-alarm's 36 packages are foreign |
| **Omarchy for Apple Silicon** | Company-backed, own kernel, boot loader and Mesa forks; M1 to M3 and Neo, with the M3's GPU | Its own | shows that Arch with Hyprland works on Macs; see below |

Counts from the package databases, downloaded 2026-12-22.

**What Arch Linux ARM lacks and we need:** `llama-cpp`, `ggml`, `ggml-vulkan` (also `whisper-cpp`, which we
build in). Arch's `ggml` builds CUDA and ROCm along, which don't exist there. `skyarch-desktop` therefore needs them on
x86_64 only; on a Mac `dev/mac/setup.sh models` builds them, from `packaging/arch/ggml` and Arch's recipe.

**Omarchy's stack** supports more Macs. It isn't Asahi's work. skyarch builds on asahi-alarm, which stays close to
Asahi.

### Installing

1. **In macOS** (13.5 or later): back up and free 60 GB or more. Then download asahi-alarm's start script, read
   it, and run it only if it does what is said here:

   ```sh
   curl -fLO https://asahi-alarm.org/installer-bootstrap.sh
   less installer-bootstrap.sh
   sh installer-bootstrap.sh
   ```

   **It isn't signed, and nothing checks it.** Their page has it piped straight into a shell, which leaves no
   chance to look. Reading it covers only the script itself: it downloads the installer proper and its list
   of images from the same site and runs that as root, without a checksum or a signature. HTTPS and trust in
   asahi-alarm are all there is; their packages, later, are signed. The key by which pacman trusts the packagers' keys is
   made when the image is built (`pacman-key --init` in their scripts), so it is the same in everybody's
   installation, and the image is public. mac.md has each Mac make its own before the first update (inferred from the scripts, not
   looked up in an image).

   The installer shrinks macOS and adds a second system. macOS stays: it brings the firmware and is needed for
   its updates, and the installer keeps 38 GB free for it. On M1 and M2 the installer takes the firmware of 13.5 by itself
   (read in its source: 14.8.3 is for the M3 only), and HDMI on the 14/16" of 2021 works with that one only.
2. **In recovery:** shut down, hold the power button until the startup options appear, choose the new system
   and follow the last step, which lowers the security level *for that system only* and asks for the
   macOS password.
3. **In Arch:** choose the *minimal* image, add skyarch's repository, install `skyarch-desktop` and
   `skyarch-hw-asahi`, restart. The first-login window (docs/onboarding.md) should then work
   as on a PC.

There is no USB medium and the installer doesn't encrypt the disk. `skyarch-installd` and the ISO
expect UEFI and an empty disk, so they stay for PCs, and refuse at once on anything else. **The question left open in
architecture.md is answered:** Asahi's installer takes other images. It reads a list
(`installer_data.json`) from an address set in its start script, so skyarch can later host its own list and
image, built the way [asahi-alarm-builder](https://github.com/asahi-alarm/asahi-alarm-builder) does.

**Never** let a user delete Apple's APFS containers by hand: a Mac that no longer starts then needs a second
one to be restored. Asahi documents
[how to remove an installation](https://github.com/AsahiLinux/docs/blob/main/docs/sw/deleting-an-install.md).

## Hyprland

- **Packaged:** 0.57.2-5 and aquamarine 0.16.0 in Arch Linux ARM. The Mac's display and GPU are two separate
  devices; that was fixed in aquamarine in May 2026 (#290, #291).
- **hyprland-skyarch:** the patch has nothing for one architecture (inferred from reading it). It has to be
  built on aarch64.
- **16 KB pages:** no open Hyprland issue found about them. Our code assumes no page size (searched).
- **Full-screen windows go black with direct scanout** on Apple's display
  ([#17145](https://github.com/hyprwm/Hyprland/issues/17145), 2026-12-01). It is off by default and
  `skyarch-hw-asahi` pins that.
- **A crash to watch:** [#16305](https://github.com/hyprwm/Hyprland/issues/16305), M1, 0.56.2: Hyprland aborts when a layer surface goes away. Our bar and overlay
  are layer surfaces.
  (Hyprland closes every issue users open and moves it to its discussions, so "closed" doesn't mean fixed; no
  fix for these two was found.)
- **Turning a display off and on again** was unreliable in May 2026
  ([#14340](https://github.com/hyprwm/Hyprland/issues/14340)).
- **Screen capture and virtual input:** both are Wayland protocols inside Hyprland, with no part for one
  architecture, and we capture into ordinary shared memory. Inferred to work.
- **Scale:** the panels want 1.5 to 2. The agent reads the monitor's scale everywhere (searched).

**The notch.** Asahi's display driver hides the strip beside the notch unless told otherwise (`show_notch`,
off by default): the screen starts below it and the bar needs nothing. That is our default. With the strip
shown, the bar's middle, where the agent's status sits, would be behind the notch. Omarchy's figures for
the strip: 64 px on 14" (and, inferred, 16"), 56 px on Airs.

**Command and Option.** Linux reports Command as Super and Option as Alt. We keep that: the caps say it, and
Command+Space opens skyarch where macOS opens Spotlight. One danger: Hyprland's usual bindings close the window with
Super+C and log out with Super+M, which on a Mac are the keys for copy and minimize. On Macs, closing
therefore moves to Command+W. Since 24 December Super+M hides the window and Super+Shift+M logs out, on every computer. Whoever prefers a PC's order swaps Option and
Command with one line (`/etc/modprobe.d/skyarch-keyboard.conf`).

## Local models

**Memory.** Mesa's driver offers 75 % of the RAM to Vulkan on machines above 4 GB
(`os_gpu_heap_size_calculate`, Mesa 26.3.2): about 6 GB of 8, 12 of 16, 24 of 32. The environment variable
`HK_SYSMEM` or Mesa's `heap_memory_percent` changes it. No kernel parameter is involved, as
platform-tuning.md said. An 8 GB Mac has room for a 2B to 4B model and little else.

**Speed, measured by others** with llama.cpp on Asahi's Vulkan:

| Chip | Model | Prompt, tokens/s | Reply, tokens/s | Source |
|---|---|---|---|---|
| M1 | Llama 2 7B Q4_0 | 38 | 12.5 | [#10879](https://github.com/ggml-org/llama.cpp/discussions/10879), older builds |
| M2 | the same | 51 | 13.5 | the same |
| M2 Pro | the same | 63 | 21 | the same |
| M2 Ultra | the same | 206 | 34 | the same |
| M1 (8 GPU cores) | Llama 3.2 3B Q4_0 | 95, then 118 | about 20 | [#24306](https://github.com/ggml-org/llama.cpp/pull/24306), merged 2026-06-11 |
| M1 Ultra | 7B | 307, then 376 | 34 | [#24663](https://github.com/ggml-org/llama.cpp/pull/24663), 2026-06-30 |

**Measured on an M1 Pro with 16 GB, 2026-12-25:** our packages of llama.cpp 1.2.0 and ggml 1.3.0, unpacked and not installed, with
the options of `skyarch-llama.service`, Mesa 26.3.3, Qwen3-VL 4B Q4_K_M with its picture part. One run of each:

| | |
|---|---|
| Loading, with the files probably still in memory from before | 3.3 s |
| Reply | 23 tokens/s, 22 after a picture |
| A picture of 560 x 592 with a question (347 tokens) | read in 5.1 s, 68 tokens/s; what it said of the picture was right |
| Memory | 6.8 GB less available after small pictures, 7.4 GB with whole screens. The processes themselves show 0.3 to 0.6 GB, the graphics' part is in the shared memory (`Shmem`) |
| The desktop meanwhile | Hyprland answered in 7 ms (median), 18 ms at worst. Frames weren't counted |

Vulkan was offered 7.7 GiB there, half of the memory and not 75 %.

**What a model takes** is its files, the window (`llama-fit-params`: 1.9 GB for Qwen3-VL 2B, 2.4 GB for the 4B and 8B with 16,384 tokens) and
about 1.6 GB to work in, most of it for pictures. Measured with whole screens: 2B 5.9 GB, 4B Q4_K_M 7.4 GB. **llama-server also
keeps earlier prompts in main memory, up to 8 GB by default**; `skyarch-llama.service` now allows 512 MB. The suggestions so
take 6.3, 9.7 and 14.4 GB (the 4B and 8B at Q8_0 weren't loaded: calculated).

**`--image-min-tokens 1024`**, which llama.cpp advises for Qwen-VL, isn't set. llama.cpp then enlarges smaller pictures. Tried with three windows of
known controls in a desktop of their own, on a Mac's screen, 1920x1080 and 3440x1440, each sent 1280 wide as the agent does; right means
inside the control:

| Model, wording | Without | With |
|---|---|---|
| 4B Q4_K_M, three wordings, 66 places | 55, 50, 53 | 53, 47, 52 |
| 2B Q8_0, 21 places on 1920x1080 | 14 | 15 |
| A new picture, 4B | 9 to 14 s | 16 s |
| A new picture, 2B, 1920x1080 | 8.0 s | 10.3 s |

On the PC it had helped the 2B on a screen of 3440 pixels (6 to 15 of 21, [model-timing.md](model-timing.md)). That case wasn't repeated here with
a wording that works.

**The wording matters more for the 2B:** with a schema for x and y but no word of JSON in the question it answered 0, 0 nearly
always (4 of 66 places); with "Reply with JSON such as {"x": 512, "y": 73}" 14 of 21, with the schema `point_2d` 17 of 21. The 4B went from
14 to 17 of 21. skyarch's own prompt doesn't name JSON; whether its steps suffer the same wasn't tried.

macOS with Metal is about twice as fast. One report has the desktop at 2 to 3 frames a second while a prompt
is processed.

**For skyarch (inferred):** a turn has about 500 prompt tokens with a list of controls and 1,156 with a
screenshot ([model-timing.md](model-timing.md)). On a base M1 that is 4 to 5 s and 10 s or more, against 0.26
and 0.82 s on the desktop GPU, and less once the prompt's start is cached. So: a hosted model or an agent such as
Claude Code by default on base chips, local offered on Pro and Max. The CPU is the fallback, slower still.

**Speech recognition.** whisper.cpp runs on the CPU: on an M1 under Asahi in 2023, 11 s of speech took 0.96 s with the
model in that test (encoder 0.63 s, four threads,
[#1021](https://github.com/ggml-org/whisper.cpp/issues/1021)). Enough for push-to-talk. Apple's Neural Engine
was five times faster there, through a driver that isn't in the kernel. On aarch64 build it without tuning for the
building machine. **Spoken answers** weren't measured.

## Apps and agents

Builds for aarch64 Linux, downloaded from their makers and read, never run. A program can be loaded with 16 KB
pages when its segments are aligned to 16 KB or more.

| | Build | Alignment | |
|---|---|---|---|
| Claude Code 2.1.355 | yes, also musl | 64 KB | its installer in skyarch picks it |
| Codex 0.179.0 | yes, musl | 64 KB, helpers too | the same |
| Pi 1.11.0 | yes | 64 KB | `harnesses` branch |
| OpenCode 2.6.6 | yes | 64 KB | |
| Antigravity 1.6.2 | in Google's list, not downloaded | not read | the `antigravity` branch allows x86-64 only, and its sandbox names the x86-64 loader |

Loading isn't running: a memory allocator or a JavaScript engine can still assume 4 KB. Bun, which some of
these are probably built with, has an [open issue](https://github.com/oven-sh/bun/issues/17627) in which 16 KB
isn't ticked off as checked, though its last reports are about 64 KB. An Asahi user runs Claude Code in one
of its own issues (#27402). **All four start with 16 KB pages** (`--version`, 2026-12-23, see
[What has been tested](#what-has-been-tested)). Work under load with them is still to be seen on the Mac.

- **Firefox** 162.0.2, **kitty** 0.51.1 and **Flatpak** are in Arch Linux ARM.
- **Flathub** (catalogue of December 2026): 2,991 of 3,420 desktop apps have an aarch64 build. There:
  Firefox, Chrome, Chromium, VS Code, Signal, Telegram, GIMP, LibreOffice, VLC, Obsidian. Not there: Spotify,
  Slack, Discord, Zoom, Steam, OBS, Edge, Blender.

## Plan

**A0, without a Mac: done on this branch**

- `cargo xtask ci` runs clippy for aarch64 over every crate and test, except those that need GTK or libflatpak, on any
  developer machine with Rust's aarch64 target.
- The screen's brightness picks the panel, not a Touch Bar. New settings: the keyboard's light and the
  battery's charge limit.
- `skyarch-hw-asahi` (keys, trackpad, display, battery, the Asahi packages) and `ggml` for aarch64. Neither is
  built.
- With the installer, the first-login windows, the settings app and app installing (merged 2026-12-22): the settings app's
  Display and Power pages use the same choice of light and all batteries, M2 trackpads are recognised
  ("Apple MTP multi-touch"), the installer and the medium refuse on aarch64. Everything `skyarch-desktop` needs is in
  Arch Linux ARM or asahi-alarm, except `llama-cpp` and `ggml-vulkan`. The night light should work: Apple's display driver
  takes a colour matrix (read in its source).

**A1, the first Mac: it starts and an agent works.** Prepared 2026-12-23 for the user's own, a 16" of 2021 with M1 Pro or Max:
`dev/mac/setup.sh` builds and installs our packages there, `cargo xtask deploy` with `SKYARCH_VM=here` is the
development loop, `dev/mac/check.sh` writes a report, and [mac.md](../mac.md) leads through it. `.github/workflows/packages.yml` is a draft for
building the packages elsewhere. Done when Claude Code completes a task by voice.

**A2, daily use.** A package repository for aarch64, built on aarch64 hardware; sleep and Wi-Fi after waking;
the task suite with a hosted model; local models measured on a base chip and a Pro; the default model chosen
from it.

**A3, its own image** in Asahi's installer: one command in macOS, then the "You" page at the first start, since no
installer asked for the user name. Asahi asks distributions to
[talk to them first](https://github.com/AsahiLinux/docs/blob/main/docs/alt/policy.md), to follow updates within
two weeks and to warn about APFS.

**Later, when Asahi has it:** M3 (GPU), displays over USB-C, M4 and newer. **Never ours to do:** Touch ID, the
speakers' override, x86 apps (Asahi has an emulator).

### Risks

| Risk | What we do |
|---|---|
| asahi-alarm is two people | Our packages don't depend on it beyond `skyarch-hw-asahi`; an official Arch port or Fedora's work could replace parts |
| macOS updates break the pair (macOS 27 hid older installations from the boot picker; a battery firmware change needed a kernel fix) | Say it before the install; no macOS betas |
| Arch Linux ARM lags behind Arch for a day, or a Hyprland release breaks on it | Our repository keeps the last good `hyprland-skyarch` |
| **Asahi takes no work made with generative AI** ([policy](https://asahilinux.org/llm-policy/)), nor does Hyprland | Bugs go upstream only as a person's own report. What we must fix ourselves we carry |
| The user loses data in partitioning | Backup first; never delete partitions by hand |

## The first real test

The one there is, is the user's 16" of 2021: [mac.md](../mac.md) is this list for it, shorter. What follows is for choosing another.

**Which:** a **MacBook Air 13" with M2 (2022), 16 GB**. It has the notch and no Touch Bar, HDMI or known
microphone fault. An M1 Air is as good apart from the notch. For local models, a 14" Pro with M1 Pro or Max.
Avoid as the only one: the 14" M2 Pro (microphones) and any M3.

1. Back up. Install asahi-alarm *minimal* as above, firmware as the installer proposes.
2. Before skyarch: `speaker-test`, `pw-record` with the built-in microphone, sleep and wake, `vulkaninfo`.
3. Run `claude --version`, `codex --version`, `pi --version`, `opencode --version` (16 KB pages).
4. Build `skyarch-git`, `hyprland-skyarch`, `ggml`, Arch's `llama-cpp` (`makepkg --ignorearch`),
   `skyarch-desktop` and `skyarch-hw-asahi`; run `cargo test` there.
5. Log in. Bar below the notch? Command+Space? Command+C must not close a window. Brightness keys, two-finger click.
6. `skyarch settings`: brightness, `keyboard-light`, `charge-limit` are listed and can be set; the limit
   survives a restart.
7. The agent: a screenshot, a click at scale 2, typing, a window on a hidden workspace, a full-screen window.
8. Voice: ten requests at arm's length, with music playing and without.
9. `llama-bench` with Qwen3-VL 2B and 8B; does the desktop stay usable meanwhile?

## What has been tested

| | How | Result |
|---|---|---|
| The workspace for aarch64 | clippy, `-D warnings`, all targets; without the C in `aws-lc-sys` | passes, no change was needed |
| The new settings | unit tests for choosing the light, the values and the phrases | pass on x86_64 |
| The settings app, the shell, the Flatpak worker | the same by hand, with their libraries stood in for | pass |
| PKGBUILDs | `bash -n`, and that every file they install exists | pass; **not built** |
| `hardware.lua` | run with the rest of the configuration in Lua 5.5, with stand-ins for Hyprland and the device tree | the keys come out as meant; **not run in Hyprland** |

**With 16 KB pages, 2026-12-23.** Everything was built for aarch64 on the PC (Debian's cross compiler and its GTK 4.18, warnings as errors) and
run in an emulated computer (QEMU) with a 16 KB kernel, Debian's 6.12, and Landlock:

| | Result |
|---|---|
| skyarch's tests, without `skyarch-pkgd` (it needs Arch's libalpm 16): 29 test programs | all pass. In the full run three failed: two for lack of `cmp` and `cargo` in that small system, one that allows 60 ms for an answer. The first and the last pass alone (the last five times of five); the one for `cargo` can't there |
| `skyarchd`, `skyarch`, `skyarch-shell`, `skyarch-settings`, `skyarch-idle` | start (`--version`) |
| Claude Code 2.1.355, Codex 0.179.0, Pi 1.11.0, OpenCode 2.6.6, their ARM builds, checksums compared; also Claude Code 2.1.352 and Codex 0.180.0, which skyarch pins | start (`--version`) |
| The four Hyprland patches | go onto 0.57.2, the source Arch Linux ARM builds; **not compiled for aarch64** |
| Every package that ours need | pacman itself finds a solution in the databases of 2026-12-23 (542 packages) |
| `dev/mac/setup.sh`, `check.sh` | shellcheck, and run with stand-ins for pacman, sudo, makepkg and the Mac's files: first and second run, a build that fails, a library that holds the update back, a wrong computer |

**Still untested:** building with `makepkg` on Arch Linux ARM, whether the packages install, Asahi's own kernel, the GPU, sound, sleep, the
notch, the trackpad, any speed, and the agents at work rather than starting. Only the Mac shows those.
