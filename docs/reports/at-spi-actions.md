# Acting through AT-SPI instead of the pointer

2026-12-20. The agent picks controls from the accessibility tree by number, but then clicks the
middle of the control with the virtual pointer. This spike tests whether it can act the way a screen
reader does instead: call the control's own action (`org.a11y.atspi.Action.DoAction`) or give it
focus (`org.a11y.atspi.Component.GrabFocus`), with no coordinates.

Setup: the dev VM; GTK 4.24.2, libadwaita 1.10.0, GNOME Text Editor 51.0, GNOME Calculator 51.1
(Arch package, and the Flatpak on the org.gnome.Platform 51 runtime), Firefox 162.0.1; Qt 6.12.1 with
FeatherPad and KCalc 26.12.0 (Qt Widgets) and Kalk 26.12.0 (Qt Quick, Kirigami 6.33); Chromium
159.0.8154.112 and Code - OSS 1.138.0 (Electron), both with `--force-renderer-accessibility` from
their flag files (docs/reports/at-spi.md); at-spi2-core 2.62.2.
The tool is `crates/skyarch-a11y/examples/actions.rs`: it lists an app's
showing nodes with their actions, carries out one, and shows what changed in the tree afterwards.
The crate gained `A11y::interfaces`, `actions`, `do_action` and `grab_focus`.

## What the toolkits offer

| App | Nodes showing | With actions | Action names |
|---|---|---|---|
| Text Editor (GTK 4) | 83 | 10 | buttons and menu items `click`; the window: 34 commands (`win.open`, `page.save`, `page.print`, `settings.show-line-numbers`, `win.show-primary-menu`, ...) |
| Calculator (GTK 4) | 105 | 59 | every key `click`; the keypad: `cal.solve`, `cal.clear`, ... |
| Firefox (Gecko) | 99 | 96 | buttons `press`, links `jump`, tabs `switch`, the address bar `activate`, `click` |
| FeatherPad (Qt Widgets) | 44 | 22 | buttons `Press`, check boxes `Toggle`, menu bar items `Show Menu`, text fields `Set Focus` |
| KCalc (Qt Widgets) | 43 | 28 | every key `Press` and `Set Focus`, named in words ("Seven", "Add", "Equals") with its key (`7`, `+`, `Enter`) |
| Kalk (Qt Quick) | 151 | 141 | every key `Press` and `Set Focus` |
| Chromium | 144 | 144 | buttons `press`, menu buttons `open`, menu items `select`, links `jump`, the address bar `activate`; every node also `doDefault` and `showContextMenu` |
| Code - OSS (Electron) | 329 | 329 | as Chromium, and toggles `check` or `uncheck` (the name follows the state), view tabs `click` |

- **GTK 4 publishes the commands behind its UI.** Besides each button's `click`, a widget's Action
  interface lists the actions of its action groups: the window's `win.*`, `page.*` and `settings.*`
  commands, a dialog's `sheet.close`. Over plain D-Bus (`org.gtk.Actions`), the same Text Editor
  window shows none: GTK 4 exports only the actions an app adds to the window itself, and Text Editor
  declares its commands on its widget classes. AT-SPI is the only place they are visible.
- **Menu items carry their shortcuts.** An open menu's items each have `click`, and their key
  binding field gives the mnemonic and the accelerator: "Save" is `S;;Control+S`.
- **Use the action's name, not its label.** `GetActions` returns each action's label in the user's
  language (GTK: `Click`), its description and its keys, but not its name; Gecko leaves the label
  empty. `GetName(i)` gives the stable name (`click`, `press`), one call per action. Qt's names are
  capitalized words (`Press`, `Show Menu`), and they are its names, not labels.
- **Every toolkit names the action differently, and one rule covers them.** A control's main action
  is its first one in every app tested: `click` (GTK), `press`/`jump`/`switch`/`activate` (Gecko),
  `Press`/`Show Menu`/`Toggle` (Qt), `press`/`open`/`select`/`check` (Chromium). Focus actions
  (`Set Focus`) and context menus (`showContextMenu`) come after it. Chromium's `doDefault` on
  containers does nothing useful; the controls list already leaves containers out.
- **GTK 4 labels have actions too** (`link.open`, `clipboard.copy`, `menu.popup`, for selectable
  text). They are noise for the agent: the control to act on is the button the label sits in.

## What worked

Every action below answered `true` within 0.9–1.8 ms (a window's `window.close`: 15–36 ms; a menu
item that opens a dialog: 49 ms). The effect follows on the app's time.

| App | Action | Effect, read back from the tree |
|---|---|---|
| Calculator | `click` on 7, +, 5, = | display `7+5`, then `12` |
| Calculator (Flatpak) | `click` on 9, ×, 6, = | display `9×6`, then `54`, through the sandbox's bus proxy |
| Text Editor | `click` on the ☰ "Main Menu" toggle | the menu opens: 10 items, zoom buttons; again: it closes |
| Text Editor | window `win.show-primary-menu` | the same menu, without naming the button |
| Text Editor | `click` on the menu's "Zoom in", then "100%" | `100%` → `109%` → `100%` |
| Text Editor | `click` on the menu item "Keyboard Shortcuts" | the dialog opens inside the window (libadwaita draws it there; Hyprland sees no new window) |
| Text Editor | the dialog's `sheet.close` | the dialog closes |
| Firefox | `press` "Open a new tab", `click` "Close tab" | 1 → 2 → 1 tabs |
| Firefox | `press` the "Firefox" menu button | the app menu opens (New Private Window, Bookmarks, History, ...) |
| FeatherPad | `Show Menu` on "File", twice | the File menu opens (New, Open, Close, Detach Tab, ...), then closes |
| KCalc | `Press` on All clear, Seven, Add, Five, Equals | display `7+5`, then `12` |
| Kalk | `Press` on C, 7, +, 5, = | input `7+5` with the live result `12`, then `12` |
| Chromium | `open` on the "Chromium" menu button, `select` on "New tab Ctrl+T" | the menu opens; 1 → 2 tabs |
| Code - OSS | `check`, then `uncheck` on "Toggle Primary Side Bar" | the side bar hides and comes back |
| Code - OSS | `click` on the "Search" view tab | the search view opens, its field focused |
| GTK apps, Firefox, Chromium, Code | `window.close` (GTK), `press` on "Close" | the windows close |

- **No focus needed.** Every action in the table ran, at least once, while another app's window had
  keyboard focus, in all five toolkits, and focus didn't move. The pointer can't do that: a click
  focuses the window.
- **No coordinates.** GTK 4's positions are off by 6–12 pixels (docs/reports/at-spi.md); an action
  doesn't use them. The ☰ button that five of seven models missed on a screenshot
  (docs/reports/model-timing.md) is one call by name.
- **Sandboxed apps work.** The Flatpak's tree reaches the bus through `xdg-dbus-proxy`, which lets
  calls into the app through; the app is found through its `app-*.scope` cgroup, as the daemon does.

## What didn't

- **Focus works only in the active window, and not at all in GTK 4.**

  | Toolkit | `GrabFocus`, window active | in the background |
  |---|---|---|
  | GTK 4 | fails: `NotSupported` | fails |
  | Gecko | moves focus (link ↔ address bar) | answers `true`, nothing changes |
  | Qt Widgets | moves focus (editor ↔ search field); the `Set Focus` action too | answers `true`, nothing changes |
  | Chromium | moves focus (page link ↔ address bar) | not tried |

  To put the caret in a GTK 4 text field the agent still clicks it (or tabs to it). Elsewhere the
  daemon focuses the window first, then the control. Some actions focus as a side effect (Code's
  Search view put the caret in its field).
- **The answer is not the effect.** `DoAction` answers whether the app took the action. Did the menu
  open, the dialog appear? The daemon still waits for the effect, as after a click; tree changes
  showed 280–850 ms after the answer here, measured by re-walking the tree (each walk 250–400 ms, so
  the real delay is shorter).

Not tested: GTK 3, actions on windows on another workspace or fully covered, and Qt apps that draw
their own buttons (FeatherPad's icon buttons have no names, docs/reports/at-spi.md: an action needs a
name for the model to pick it).

## For the daemon

1. **`activate(control)` calls the control's first action, the pointer as the fallback.** A node
   without the Action interface, or an action that answers `false` or fails, gets the click at its
   middle as today. The control list keeps listing only actionable roles, not labels. For every
   control tested, in all eight apps, the first action was the right one. (Not for a GTK window
   node, whose actions are its commands in no order; windows aren't in the list.)

## In the daemon

Built after the spike (`crates/skyarchd/src/controls.rs`, `activate`):

- **Only actions that activate are taken.** The first action is carried out only if its name is
  one of `click`, `press`, `activate`, `jump`, `switch`, `open`, `select`, `toggle`, `check`,
  `uncheck`, `show menu`, `dodefault`, `clickancestor` (ignoring case). A GTK 4 text box's first
  action is `buffer.delete-line`, a label's `clipboard.copy`: "the first action" alone would have
  deleted a line.
- **Text fields get focus**, checked by reading the field's state for up to 300 ms, since Gecko and
  Qt answer `true` in the background and do nothing. GTK 4 fields fall back to the click.
- **A menu button without actions uses its child.** GTK 4's `GtkMenuButton` is a `button` without
  the Action interface around a `toggle button` of the same name that has `click`; the model picks
  either. With no actions, `activate` looks one level down for a child of the same name.
- **Every call times out after 500 ms** (`CALL_TIMEOUT`). zbus waits forever by default, and an
  application that hangs, or waits on a compositor that hangs, would have taken the daemon with it.
- **First runs** (Qwen3-VL 2B, controls list, no screenshot): "click the search box" in Firefox by
  focus in 2 ms, model 754 ms for 597 prompt tokens (about 2.9 s and 1,250 tokens with the
  screenshot, docs/hello-world.md); Calculator's "7" by `click`; Text Editor's main menu by its
  child's `click` in 4–5 ms.
- **The VM's GPU stalled twice during these runs**, each time soon after a GTK menu popover opened:
  Hyprland or the app blocked in `dma_fence_default_wait`, `ttm` kernel workers (VMware's graphics
  driver freeing buffers) stuck, recovered after about 14 minutes the first time; the second needed a
  VM restart. Not caused by AT-SPI: the app was blocked on the compositor's buffers. Nor, it turns
  out, simply by llama-server sharing the host GPU: after the restart, 5 menu runs and 3 rounds of
  Firefox, Calculator and Text Editor (12 requests, model on the GPU) ran without a stall, as did 3
  runs with the model on the CPU. Both stalls, and the one overnight, came after many hours of uptime
  with many daemon restarts and frame captures; the cause is open. Next time: note the uptime, what
  was capturing, and Hyprland's and the driver's buffer counts before restarting.
- **A third stall, after only 29 minutes of uptime** (2026-12-20, 15:49), so long uptime isn't the
  cause either. It began as Firefox was killed (`pkill -x firefox`) and started again with a URL,
  right after a daemon restart; two Calculator runs had just finished. What was seen, without sudo:
  16 `ttm` workers in D state (load average 16), Hyprland in `dma_fence_default_wait`, its request
  socket refusing connections (EAGAIN, so skyarchd restart-looped), no kernel messages from
  vmwgfx, no memory or IO pressure (7.4 GB available), 291 MB of GPU buffers active. One `ttm`
  worker was ten minutes older than the burst. Not recovered after 21 minutes. Common to all three:
  a window was being destroyed or a popup closed while frames were captured. Next step: try to
  reproduce it (kill and restart Firefox during capture in a loop) and, with sudo approved, read
  the vmwgfx debugfs state and the kernel stacks of the stuck workers.
- **A fourth stall, 36 minutes after a restart** (2026-12-20, about 16:55). Hyprland blocked in
  `vmw_cmdbuf_alloc_space` (waiting for room in the SVGA command buffer), 16 `ttm` workers in D
  state. It began about a minute after GL clients died mid-frame: the new shell, rendering with GTK's
  GL renderer, was cut off by a protocol error (`invalid arguments for wl_surface.attach`) and
  restarted five times in a second, and the spike bar and two manual runs died the same way. The
  third stall followed Firefox being killed and restarted. So the pattern so far: GL clients
  ending abruptly (killed, or disconnected by a protocol error) while frames are in flight. The
  user's observation, that it happens when the VM window is minimized or the host idle, is the
  other candidate. Both can be tested on purpose.
- **The 2B never asks for the screenshot.** Told to reply `screenshot` when the goal depends on how
  something looks, it still guessed from the names ("click the icon that looks like a page with a
  pencil" clicked the text area). So the daemon decides from the goal's words: a goal that mentions an
  icon, a picture, a color, "looks like" (`VISUAL` in agent.rs) gets the screenshot from the first
  turn. "Click the plus icon" then went to `button "New Tab"`, by its `click`. "Click the button with
  three horizontal lines" needed no screenshot: the 2B mapped it to "Main Menu" from the names.
  Larger models keep the `screenshot` action for themselves.
2. **`focus(control)` focuses the window, then calls `GrabFocus`**, and falls back to a click
   where it fails (GTK 4).
3. **Show what the agent does.** Acting on a background window is a capability, not the default: the
   user should see the window the agent works in. The daemon focuses the target window first unless
   the step is meant to stay in the background (a timer, music), which policy then decides.
4. **The window's commands are a second list, not yet sent to the model.** Text Editor's 34 internal
   names (`page.change-encoding`) have no descriptions, and most are also menu items with labels and
   shortcuts. Worth a try in the M2 task suite as an optional list (`commands`), after `activate`
   by action is in.
5. **Policy sees the same thing.** The accessibility bus lets any process in the session drive any
   app this way, and that was true before skyarch. The daemon's trust boundary is unchanged: models
   propose typed actions, the daemon carries them out.
