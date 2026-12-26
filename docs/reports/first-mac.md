# The first Mac: 23 December 2026

A first look at skyarch on a real Mac, set up as [mac.md](../mac.md) says. **It works, with no serious fault found.** Nothing of
skyarch was changed.

**The Mac:** MacBook Pro, 16-inch, 2021, M1 Pro (t6000), 10 cores, 16 GB. Kernel 7.3.9-1-2-ARCH, firmware 13.5,
Hyprland 0.57.2 (hyprland-skyarch -9), Mesa 26.3.3. skyarch from its packages.

## What works

| What | How it was seen |
|---|---|
| Lock screen with the real password | by hand, watched by `check.sh lock`: locks at once, opens, stays open, no crash |
| Closing the lid | by hand, once, for 50 seconds: locked before it slept (`onLockLocked` 1 s before `suspend entry`), asked for the password, windows still there |
| Trackpad after sleep | by hand: it clicks. A long sleep, where others saw the fault, wasn't tried |
| Wi-Fi after sleep | by hand, and in the log: connected again 8 s after waking, by `skyarch-wifi-wake` |
| X11 programs | kitty as an X11 client: Xwayland runs, the window opened, at the right place in the layout. How sharp it is wasn't looked at |
| Brightness, keyboard light | `skyarch set`: the hardware's values follow (458 to 300 of 500, 0 to 102 of 255), and back |
| Screen | 3456x2160 at 120 Hz, scale 2; OpenGL and Vulkan on the Apple GPU; `skyarch screenshot` takes 64 ms |

## Faults

1. **The login screen's box is drawn wrongly.** Seen by hand at the start. This Mac has what was found to be
   the cause: `LANG=C` in `/etc/locale.conf`, and `/sys/module/vt/parameters/default_utf8` is 0. That fix wasn't tried here.
2. **The lock screen's text is a little small**, said by hand. `config/hypr/hyprlock.conf` has 14 for the name and 12 for the
   keyboard layout. *Suggest:* larger ones, shown in a picture first.
3. **There is no notification server.** `org.freedesktop.Notifications` isn't on the bus, so programs' notifications are lost;
   kitty says `Failed to get server capabilities error: … ServiceUnknown`. architecture.md plans one in the shell. Not only
   on Macs.
4. **Sound has no real-time priority**, as `rtkit` isn't installed: `mod.rt: RTKit error: … ServiceUnknown`. No dropouts were
   logged, but hardly anything was played. *Suggest:* listen under load before adding it.
5. **The login screen's user has `/` as its home**, so its keyring and `systemd-tmpfiles-setup` of its session fail:
   `unable to create keyring dir: /.local/share/keyrings`. No effect on the person's own login was seen.
6. **Bluetooth's service was ended once at the start** and came back in the same second:
   `bluetooth.service: Main process exited, code=killed, status=10/USR1`, 3 s after its start, beside `asahi-btsync`. That it
   is the cause is a guess.
7. **Brave (Flatpak) crashed once** (SIGABRT, in `libzypak-preload-host-spawn-strategy.so`) after 4 minutes, in the same second
   in which all of it ended. Whether it crashed in use or while closing isn't known.

## Not tried

- Speakers and microphone by ear; they are there and their services run (the sound was muted)
- Bluetooth with a device, HDMI, video in full screen
- The brightness and volume keys, the three-finger swipe, the strip beside the notch
- The agent: a request, its approval, and the stop key
- Sleep for hours, battery use in sleep
- `cargo xtask deploy` and skyarch's own tests on a Mac
