# Flatpak sandboxing on Hyprland 0.57

2026-12-20. The M0 spike on what a Flatpak app can reach: Flatpak 1.18.6 (Arch package),
Hyprland 0.57.2, GNOME Calculator 51.1 from Flathub (GNOME 51 runtime), installed per user. The
probe is `crates/skyarch-wayland/examples/globals.rs`, built static (musl) so it runs inside any
runtime. It lists the Wayland globals the client is offered and checks whether Hyprland's IPC socket
directory is in reach. It ran once on the host and once inside the calculator's sandbox
(`flatpak run --filesystem=<dir>:ro --command=<dir>/globals org.gnome.Calculator`).

## Wayland: the sandbox sees 39 of 72 globals

Flatpak 1.18 connects its apps through `wp_security_context_v1`: the sandbox gets its own listening
socket (in `$XDG_RUNTIME_DIR/.flatpak/wl/`), and Hyprland tags every client on it as sandboxed. The
sandboxed client was offered a strict subset of the host's globals: nothing extra, 33 missing.

| Hidden from the sandbox | Globals |
|---|---|
| Screen capture | `ext_image_copy_capture_manager_v1`, `ext_output_image_capture_source_manager_v1`, `ext_foreign_toplevel_image_capture_source_manager_v1`, `zwlr_screencopy_manager_v1`, `hyprland_toplevel_export_manager_v1`, `hyprland_workspace_image_capture_source_manager_v1` |
| Fake input | `zwp_virtual_keyboard_manager_v1`, `zwlr_virtual_pointer_manager_v1`, `zwp_input_method_manager_v2`, `hyprland_input_capture_manager_v2`, `wp_pointer_warp_v1` |
| Clipboard without focus | `ext_data_control_manager_v1`, `zwlr_data_control_manager_v1` |
| Other windows | `ext_foreign_toplevel_list_v1`, `zwlr_foreign_toplevel_manager_v1`, `hyprland_toplevel_mapping_manager_v1`, `ext_workspace_manager_v1` |
| Shortcuts and locking | `hyprland_global_shortcuts_manager_v1`, `xx_hotkey_manager_v1`, `vicinae_hotkey_manager_v1`, `ext_session_lock_manager_v1`, `hyprland_lock_notifier_v1`, `hyprland_focus_grab_manager_v1` |
| Display control | `zwlr_gamma_control_manager_v1`, `hyprland_ctm_control_manager_v1`, `zwlr_output_manager_v1`, `zwlr_output_power_manager_v1`, `wp_drm_lease_device_v1`, `zxdg_output_manager_v1` |
| Shell surfaces | `zwlr_layer_shell_v1`, `xwayland_shell_v1` |
| Other | `wp_security_context_manager_v1` (no nesting), `wp_content_type_manager_v1` |

So the architecture's claim holds on these versions: a Flatpak app can't capture the screen, fake
input, read the clipboard in the background or list other windows.

## Hyprland's IPC socket: out of reach

`HYPRLAND_INSTANCE_SIGNATURE` is passed into the sandbox, but `$XDG_RUNTIME_DIR/hypr` doesn't exist
there (`No such file or directory`), so the app can't reach either IPC socket. The variable alone
is harmless.

## Accessibility: published, and private to the app

The calculator publishes its tree as usual, through a proxy: Flatpak runs `xdg-dbus-proxy` and
points the app at it with `AT_SPI_BUS_ADDRESS=unix:path=/run/flatpak/at-spi-bus`. Two findings:

- **The bus names the proxy's process, not the app's.** `GetConnectionUnixProcessID` gave 26294
  (`xdg-dbus-proxy`); Hyprland gave the window's PID as 26298 (`gnome-calculator`). The agent matches
  windows to trees by PID, so it found no tree for the Flatpak window. Both processes run in the
  sandbox's own systemd unit, `app-flatpak-org.gnome.Calculator-3005856150.scope`. `skyarch_a11y::owner`
  now falls back to that link: when no application on the bus has the window's PID, it takes the one
  that shares the window process's cgroup, but only if that cgroup is an `app-*.scope` (one
  application instance per unit, the freedesktop convention Flatpak follows) and exactly one
  application shares it. Plain cgroup matching would be wrong: kitty, Firefox and everything else
  Hyprland starts share `session-1.scope`, and kitty (which has no tree) would get another app's.
- **A sandboxed app can't read other apps' trees.** Our CLI run inside the sandbox (after
  `A11y::connect` learned to honour `AT_SPI_BUS_ADDRESS`, as every AT-SPI client does) was refused
  by the proxy when listing the registry (`org.freedesktop.DBus.Error.AccessDenied`). Outside the
  sandbox, `org.a11y.Bus` isn't even visible on the filtered session bus (`ServiceUnknown`).

With the fallback, the agent works on the sandboxed calculator end to end: four goals ("click the 7
button", "8", "plus", "5") picked the right control out of 38 each time, and the display read
`78+5`. The agent's virtual keyboard and pointer reach sandboxed windows like any other, because
they are the compositor's input, not the app's.

## Found on the way: a fading cursor kept the screen from settling

GTK 4 fades its text cursor in steps rather than blinking it: in the calculator a 2×25-pixel area
changed every 25 ms for as long as the entry had focus. Settling waits for the screen to be still,
so every step in a GTK 4 window with a focused text field ran into the 2 s settle timeout ("settle
2126 ms"). `Session::settle` now records a change no bigger than a cursor (`Rect::is_caret`: at most
4 pixels thick and 64 long) but doesn't restart the quiet time for it. A page-load bar is as thin but
longer, and a typed letter is wider, so both still count.

| | Settle | Goal end to end |
|---|---|---|
| before | 2126 ms (timed out) | 4.4 s |
| after | 304–354 ms (still) | 2.4–2.5 s |

Demo 2 (Firefox) afterwards: 4 of 4, 3.3–4.3 s, both checks ok.

## For the world state

The source of an app can be read natively, without asking Flatpak: the window's process sits in an
`app-flatpak-<app ID>-<instance>.scope`, and `$XDG_RUNTIME_DIR/.flatpak/<instance>/info` holds the
app ID and runtime (`bwrapinfo.json` there gives the sandbox's `child-pid`).

## Not covered

- Electron and Chromium apps from Flathub: their trees go through the same proxy, and they also need
  `--force-renderer-accessibility` (docs/reports/at-spi.md).
- Portals (file chooser, screenshot, screencast), the sandbox's way to ask for what it can't reach:
  not tested.
