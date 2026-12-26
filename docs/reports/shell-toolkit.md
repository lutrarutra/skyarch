# Shell toolkit: Quickshell or GTK 4 in Rust

M0 spike, 2026-12-20. The same small piece of shell, Paper's top bar, built twice and run in the dev
VM (Hyprland, VMware SVGA 3D, one 3440×1440 monitor at scale 1):

- `spikes/shell-toolkit/quickshell/shell.qml`: Quickshell 0.3.2 (Arch `extra`), QML on Qt 6.12.
- `spikes/shell-toolkit/gtk-bar/`: Rust, GTK 4.24 through `gtk4` 0.11 and `gtk4-layer-shell` 0.9
  (Arch `extra`), using our own `skyarch-hypr` crate for workspaces and events.

Both bars have the wordmark, workspaces 1–5 (live, the focused one underlined, click to switch),
the agent status pill (idle, acting, waiting for you), the stop hint, the microphone and the clock,
in Paper's light and dark colours from the design canvas.

## Results

| | Quickshell | GTK 4 (Rust) |
|---|---|---|
| Time to a mapped layer surface | 875 ms | 254 ms |
| Memory, GPU renderer (RSS / PSS) | 340 MB / 279 MB | 148 MB / 78 MB |
| Memory, software renderer (RSS / PSS) | 90 MB / 73 MB, mapped in 200 ms | 43 MB / 17 MB, mapped in 117 ms |
| CPU while idle, 30 s | 0 | 0–10 ms |
| Size | 202 lines of QML | 267 lines of Rust, 0.9 MB binary |
| Looks like the Paper mockup | yes | yes |
| What the agent sees (AT-SPI) | the 6 buttons only | every element: buttons, wordmark, status words, clock |
| Pressing a workspace through AT-SPI | works (`Press`, 3 ms) | works (`click`, 2 ms) |
| Hyprland | Quickshell's own module (its `dispatch` takes our Lua dispatchers) | our `skyarch-hypr` crate, the daemon's code |

Software renderers are `QT_QUICK_BACKEND=software` and `GSK_RENDERER=cairo`. With the GPU, both
load Mesa's gallium driver, and most of the memory is driver state. A bar redraws rarely, so the
software renderer is a reasonable choice for it.

## What each needs

**Quickshell**
- Text is invisible to AT-SPI unless each item gets an `Accessible` role and name. Buttons need
  `Accessible.role`, `Accessible.name` and `Accessible.onPressAction`. A `MouseArea` alone is not
  a button to a screen reader, or to the agent.
- The shell would be a second program with its own Hyprland client and its own D-Bus client for the
  daemon. Every daemon type is mirrored in QML or JavaScript.
- Custom drawing is easy (`Canvas`: Paper's microphone in 15 lines), and so are animations. QML
  reloads live while you edit.
- A user's or the agent's change to the shell is QML with JavaScript: code, outside the Luau sandbox
  that extensions get (architecture.md, Extensions).

**GTK 4 in Rust**
- A button takes its accessible name from its label child, which beats a label you set: call
  `reset_relation(LabelledBy)` before `update_property(Label)` to get "Workspace 3" rather than
  "3".
- The look is CSS. Adwaita's button styles have to be reset (background, border, shadow,
  min-height). Paper's own icons would come as SVG files, in place of the stock symbolic icons.
- It shares crates with the daemon: `skyarch-hypr` today, the control protocol's types later, so
  there is no second client to keep in step.
- Changing the code means rebuilding (seconds). The CSS can be loaded from a file and reloaded live,
  so the theme can be edited without a rebuild.
- The same toolkit fits the settings app and other full windows.

**Both:** neither exposes which workspace is the focused one. The real bar should, for example as
the selected or pressed state, so the agent can read it.

## Recommendation

Decided on 2026-12-20: GTK 4 in Rust.

GTK 4 in Rust, through `gtk4-layer-shell`:

- **One language and one set of types with the daemon.** That is what "native, no glue" asks for.
- **Lighter and faster to start.** It uses a quarter of the memory, with either renderer.
- **A complete accessibility tree by default.** The agent can read and use the shell like any other
  app, and the user's screen reader can too.
- **A closed theme surface.** The theme is CSS tokens, which the agent can edit safely. Layout
  changes go through code review, not through scripts run at login.

What Quickshell does better: live reloading and easy custom drawing and animation. Live-reloaded
CSS gets most of the first. For the second, GTK's snapshot API covers custom widgets (the waveform,
the listening indicator).

Still open, to measure on real hardware: the GPU renderer's memory on an AMD or Intel driver (the
VM's SVGA driver may inflate it), and whether the bar should use the software renderer anyway.

## In the real bar

- An app's `GtkCssProvider` evaluates `@media (prefers-color-scheme: dark)` against its own
  `prefers-color-scheme` property, which doesn't follow the desktop by itself (only GTK's theme
  does). Bound to `GtkSettings:gtk-interface-color-scheme`, which GTK reads from the settings
  portal, Paper dark switches live.
- After a VM restart, GTK's GL renderer failed: the compositor refused its buffer
  (`invalid arguments for wl_surface.attach`) and the client was disconnected. The spike bar, which
  ran with GL before, failed the same way. The cairo and Vulkan (software in this VM) renderers work.
  The bar uses cairo; to revisit on real hardware.
- Arch's `ttc-iosevka` is 488 MB (every variant), so it is an optional dependency for now.
