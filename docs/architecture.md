# skyarch architecture

Status: draft, 2026-12-19.

skyarch is an Arch Linux + Hyprland system where the main way to use the computer is an
agent you talk to. It sees the screen and operates it. Keyboard and mouse always work.

This document describes the components, where privileges sit, how the agent sees and acts, and how
third-party agents plug in. Facts marked *to verify* are checked in M0 before anything depends on them.

## The two agents, and what we call them

The names go by what an agent does, not by which program it is.

| Name | What it is | Which program |
|---|---|---|
| **System agent** | drives skyarch: it answers in the search overlay and uses the desktop | skyarch's own, or Claude Code, Codex, Pi, OpenCode or Antigravity in that role |
| **Developer agent** | a third-party agent used for development: it programs, in a terminal, started with `<>` in the overlay | Claude Code, Codex, Pi, OpenCode or Antigravity |

- One program can be both, also at the same time: Claude Code in the overlay is the system agent, and Claude Code from `<>` a developer agent.
- "skyarch's own agent" is one of the programs that can be the system agent, not another word for it.
- A developer agent knows nothing of the system agent's tools and skills, unless the person switches on "May use the desktop" for it.
- Skills go by the same names: system skills for the system agent, developer skills for developer agents. Workflows are started by the person, with `/name`.

Use these names in the interface, the documents and the website, and no others for the two: `cargo xtask ci` looks for the names they had before
(`xtask/src/names.rs`). Where a text is about any agent, "agent" alone is enough.

## Principles

1. **Native, not glue.** Speak Wayland protocols, Hyprland IPC, AT-SPI and D-Bus directly. No
   shelling out to CLI tools (`grim`, `wtype`, `hyprctl`), no carried patches, no adapter layers. If an
   upstream project lacks something, propose it upstream.
2. **The daemon is the trust boundary.** Models, and agents connected from outside, can only propose
   typed actions. The daemon validates each one, applies policy and carries it out.
3. **Offline first.** Everything works with local models. Cloud backends are optional.
4. **Keyboard and mouse always win.** The agent never blocks physical input, and the session works
   with the agent stopped, crashed or uninstalled.
5. **Structure before pixels.** Use what the compositor and accessibility tree already know before
   asking a vision model to read a screenshot.
6. **Our own agent first.** v1 ships one agent: ours. Other agents and coding harnesses are ordinary
   apps the user installs and our agent can launch. Integrations with them come later, if users ask.
7. **Rust, no Python.** Everything we write is Rust, for speed, memory safety and a small footprint.
   We depend on native libraries and services written in other languages (Hyprland, whisper.cpp,
   ONNX Runtime, llama.cpp), but nothing we ship runs on a Python runtime. Skills are Markdown,
   their scripts run sandboxed in whatever language the user has, and code inside the daemon is
   Lua, sandboxed, as Hyprland's own config is. The one exception still under consideration is the shell UI (see Components).
8. **Build the foundations for later features now.** v1 implements few of the features in this
   document, but its data model and interfaces already carry what they need, so adding them later
   needs no migration. See [Foundations for later features](#foundations-for-later-features).

## Components

```
                 physical keyboard / mouse
                            │
┌───────────────────────────▼────────────────────────────────┐
│ Hyprland                                                   │
│  permission rules: screencopy, cursorpos → agent daemon    │
│  kill-switch bind → stops the daemon                       │
└───▲───────────────────▲───────────────────▲────────────────┘
    │ capture protocols │ virtual pointer/  │ IPC socket:
    │ (frames on damage)│ keyboard protocols│ window tree, events, dispatch
┌───┴───────────────────┴───────────────────┴────────────────┐
│ agent daemon (Rust, systemd user service)                  │
│  voice:      talk key → mic → VAD → whisper.cpp · speaking │
│  perception: frames · window tree · AT-SPI · clipboard     │
│  planner:    local command fast path · model loop          │
│  policy:     approvals · tiers · kill-combo filter · audit │
│  actions:    one tool set, one schema                      │
│  skills:     Markdown · sandboxed tools · loaded by context│
└──┬─────────────┬──────────────────┬────────────────────────┘
   │ D-Bus       │ HTTP             │ MCP (developer mode)
┌──▼─────────┐ ┌─▼──────────────┐ ┌─▼───────────────────────┐
│  shell UI  │ │ llama-server   │ │ developer mode: one     │
│ (GTK 4)    │ │ optional cloud │ │ local client at a time  │
└────────────┘ └────────────────┘ └─────────────────────────┘
```

| Component | What it is | Talks over |
|---|---|---|
| Hyprland | Compositor, from the Arch repos, configured in Lua | Wayland protocols, IPC socket |
| Agent daemon | One Rust binary at a fixed path (`/usr/bin/skyarchd`) running as a systemd user service | Wayland, Hyprland IPC, AT-SPI (D-Bus), PipeWire, HTTP, MCP (developer mode) |
| Shell | Rust GTK 4 desktop shell on `gtk4-layer-shell`: bar, dock, wallpaper, settings, listening indicator, live transcript, click preview, approval prompts, which agent is acting | D-Bus to the daemon |
| llama-server | Local model runtime from llama.cpp (C++). Arch's packages `llama-cpp` and `ggml-vulkan` (in `extra`, checked 2026-12-22), installed only where somebody wants a local model, started by the daemon as a systemd user service, serves GGUF model files | HTTP, OpenAI-compatible chat API |
| Packages | Our own packages, a meta-package, systemd units, Hyprland config, an `archiso` profile and the installer ([installing.md](installing.md)) | pacman |

Speech runs inside the daemon: whisper.cpp linked as a library, with voice detection (Silero VAD, which
whisper.cpp runs too, so no ONNX Runtime), and Phonon, in Rust, to speak. See [Voice](#voice). The wake word would run in-process as
well, as ONNX models on ONNX Runtime or with a pure-Rust wake word engine such as `rustpotter` (*to
verify*: accuracy and CPU use of each).

Candidate crates: `tokio`, `wayland-client` / `smithay-client-toolkit`, `xkbcommon`, `zbus` /
`atspi`, `whisper-rs`, `ort`, `reqwest`, `serde`.

**Shell toolkit: GTK 4 in Rust** (decided 2026-12-20). The shell is Rust with GTK 4, its
panels layer-shell surfaces through `gtk4-layer-shell`, styled with CSS from Paper's tokens. The M0
prototype (docs/reports/shell-toolkit.md) built Paper's top bar in Quickshell and in GTK 4. Both
looked right and could be driven through AT-SPI. The GTK bar started 3× faster, used a quarter of
the memory, exposed every element to AT-SPI, and shares the daemon's crates (`skyarch-hypr`, the
control protocol's types) instead of a second client in QML. Animation smoothness is still to be
measured on real hardware.

First piece built (2026-12-20): the top bar, `crates/skyarch-shell`, one per monitor, started with
the session by `skyarch-shell.service`. It shows the workspaces (the current one reported to AT-SPI
as pressed), the agent's status and the clock, in Paper light or dark as the settings portal says.
The daemon publishes its status on the session bus as `ai.skyarch.Agent1` at `/ai/skyarch/Agent1`:
`State` (`idle`, `acting`; later `waiting`), `Goal` and `Version`, with `PropertiesChanged`. The bar
renders with GTK's software renderer (`GSK_RENDERER=cairo` in the unit): it redraws rarely, and in
the VM the GL renderer's buffers are refused by the compositor.

The wallpaper (2026-12-20) is the shell's too: a layer surface per monitor on the background layer,
drawing the "Dusk horizon" design (a half sun on the sea, its reflection in ripples) in dark or
light as the desktop is, under the real night sky. `crates/skyarch-sky` works out, offline, where
the stars of the Yale Bright Star Catalogue (down to magnitude 5, built in), the bright planets and
the Moon (with its phase, lit on the Sun's side, its maria turned as its north is) stand over the
user's city now; the shell draws them looking towards the equator, the whole sky up to overhead
(higher is drawn shallower), and moves them on every minute. Hyprland's own wallpapers and logo are
off, so before the shell starts the screen is the plain dark ground. The city is the `sky-city`
setting, or the system timezone's: tzdata's `zone1970.tab` gives every timezone's city with its
coordinates, so no location service or city list is needed. The daemon's "changes inside skyarch's
own layers don't count" rule covers only layers over windows, as the wallpaper lies under the whole
screen.

The dock (2026-12-20), in the same process: a layer-shell surface at the bottom of each monitor
with the pinned apps, then, past a rule, the other apps that have windows (matched to desktop
entries by window class). A dot marks an app with windows, a short rule the one with focus, a slow
pulse one that is starting. A click starts the app or focuses its last-used window on this workspace, and goes round
those here when it has focus; windows on other workspaces stay there; a middle click opens another window; the right button's menu opens a
new window, keeps the app in the dock or removes it, and closes its windows. The pins are desktop
file IDs in `~/.config/skyarch/dock`; until the user changes them, the default browser, file
manager, terminal and text editor. *Open bug:* after the menu is closed with Escape, kitty drops the
first key typed (with skyarch's virtual keyboard; FeatherPad gets every key, and closing the menu
with a click loses nothing). Giving the dock's keyboard up explicitly, refocusing the window and
closing on Escape's release didn't change it. Each app is a toggle button named after it, pressed when it has
the focused window, with "2 windows" or "not running" as its description, so the agent reads the
dock as a person sees it.

The bar holds the windows (2026-12-20); the dock is off by default. Each workspace in the bar is a
group: its number, then one icon per app with windows there (a count for several, past four apps a
"+N" menu), with the dock's clicks, middle click and right button menu. A short blue rule marks the
app with the focused window, an orange dot one whose window asked for attention (Hyprland's
`urgent` event, until it gets focus) and an orange outline its workspace while the person is
elsewhere, and a pulsing ring the focused app while the agent acts (its keys and clicks go
there). A mark at a workspace's number tells what skyarch's own chats there do (2026-12-21; its signs since
2026-12-25 are those of "How developer agents stand"): yellow, with the whole group,
while an action of one waits for approval (the daemon's `Approvals` name their requests), a ring that
turns while one is queued or working, and red or blue for a request that ended in an error or
done while the person was on another workspace, until they go there (one that stopped as the person
declined its action, or stopped it, leaves no mark: it was their answer); of several chats, the most pressing shows
(waiting, error, working, done). After a workspace's apps come the developer agents in its terminals, each as its own logo. The Apps menu by the skyarch mark (Super + A) holds the pinned apps (the same file) and a
search of all installed apps; it takes the keyboard while open.

**What is started opens where it was started**, however long it takes and wherever the person is by then (2026-12-24).
Whoever starts something (the shell's `tasks::start`, the link opener, the daemon) first calls `skyarch_opens` in
`skyarch.lua` with the workspace and the app's window classes. An app that runs already opens its window
itself, so no process ID or token can tell, and it goes by the class: while the person is on another workspace a window
rule sends new windows of that class to the right one, silently; while they are there nothing is changed. The rule is off once the
window is there, 2 seconds after it for an app that wasn't running (a splash screen, a browser that brings back its windows;
later ones of the same process are moved until 8 seconds). If none comes it ends after 40 seconds, or 10 for an app that ran
already, or sooner with the next start of that app. Hyprland can't remove a rule and
merges two of the same name, so there is one for each app and workspace, switched on and off.

An app with one window only (`SingleMainWindow` in its desktop entry; or that entry has no `new-window` action, and the app opens none
and asks for attention, or does nothing for 4 seconds) has that window brought to the workspace where it was started. Otherwise a click would seem to do nothing, as
Hyprland doesn't take the person there. The agent never brings a window: it is told where the app is.

**Super opens an app apart** (`apart.rs`): Super with Enter or a click, on a suggestion of the card and in the Apps menu,
opens it on the next free workspace and takes the person there. Free is the present one if nothing is on it, else the next
after it without windows (hidden ones count) that no other monitor shows, then from 1, up to 10 as the keys go; if all are taken, 11
and on. A hint on the row, or at the foot of the Apps menu, says so, and while Super is held it is green and names
the workspace. In the card's field Super with Enter, or a
click on the send button, asks the agent, in a new chat on a new workspace, where the person goes first, as the agent works where
they are. While Super is held the button glows green and the line under the field names the workspace: free as for an app, but not
one where an agent works, nor the present one if something was asked on it. Whether it is held is read from the keyboard's state, not counted from keys, as Super+Space's press goes to
Hyprland and a release may go elsewhere. Super still held from that shortcut lights the hint only after 400 ms, and never for the field, where
nothing is chosen yet.

**Super tapped alone opens and closes the Apps menu** (`skyarch.lua`), as Super + A does: it is that shortcut's second default, and can be turned
off or given to another one in Settings, Shortcuts, with all that follows. Hyprland can bind the release of a
modifier (`hl.bind("SUPER_L", …, { release = true })`, one each for the left and the right key, shown as one), but it runs such a bind also after a long hold, a click or a shortcut that went to a program. So
`skyarch.lua` keeps which key went down last and when (`input.keyboard.key`), and buttons, the wheel, a pinch and a change of workspace
clear that. Only a release within 400 ms of a press with nothing in between counts. The shell hears it as an event on Hyprland's
socket (`skyarch-tap`), without a program started for it: the menu is there 5 to 40 ms after the release, the
first time after the start up to 180 ms.

- The bind keeps the key itself from programs, as some act on it alone; they are told the modifier as before.
- It is off while the card, an approval, the agent's questions, the question for a picture, the password's window or the frozen
  screenshot show, and the shell looks again itself. Then Super goes to who has the keyboard, and Super + A still works.
- It doesn't run on a locked screen, nor while a program has all shortcuts for itself, nor for the agent's keyboard.
- Two fingers scrolling on a touchpad aren't told to `skyarch.lua`: scrolling so within a tap doesn't stop it.

**What opens has the focus.** Hyprland gives a new window none while a layer has the keyboard, so the card and the Apps
menu are off the screen before the app is started; a card that faded out first left the focus where it was.

Super + F maximizes a window in Hyprland's own way (`maximized`), over the others.

A window can be hidden (Super + M or H, or Hide in an icon's menu; 2026-12-24), a floating one above all, since those
lie over the grid. It moves to a special workspace of its own that is never shown, `special:hidden-3-<its id>`:
the name keeps the workspace it came from, through a restart of the shell too, and a floating window keeps its
place and size. The bar keeps it in that workspace's group, as an icon with a dashed outline beside the app's
visible windows, orange while it asks for attention; a workspace stays in the bar for as long as it has one.
Showing is nothing but focusing, so the bar, the dock, an application and the agent all do it alike:
Hyprland opens the special workspace of a window that gets the focus, and `skyarch.lua` hears of that
(`workspace.special_active`) and moves the window back before a frame is drawn. Hyprland's lists give special
workspaces no number, so whatever compares workspaces does it by name (`WorkspaceRef::hidden_from`), and a
hidden window can be first in the focus history without having the focus (`Window::has_focus`). The agent is told
of hidden windows as hidden, and doesn't count them as shown.

**Closing a window** (2026-12-25, "Closing a window" in `skyarch.lua`, `closing.rs` in the shell). The pointer gives the focus, so
the keys may meet a window nobody meant. Super + W (Super + C on a PC) and Close in the shell's menus take it out of sight at once, onto
`special:closing-3-<its id>`, a workspace that is never shown; after 20 seconds (`WAIT`) it is asked to close, as its own close button
would. Super + Shift + W brings the last one back until then; after that it starts the application again, for the last ten of the session.

- *Nothing is ever killed.* What is still there 2 seconds after it was asked, or opens a dialog, comes back to its place by itself:
  whatever its question looks like, and also if it just ignores being closed. It gets the focus only where nothing else has it, and else asks
  for attention in the bar. Applications answer while they are out of sight. For the next minute such a window is asked in its place, at once.
- *Asked twice* (`sure`, 4 seconds): a window that only the pointer chose (`window.active` with the reason "follows the mouse", and
  since then no click, wheel or key in it) lights up in the accent, which is Hyprland's glow for a second; so do a terminal in which a command
  runs, and an application that hears the microphone. The shell knows the last two (`losses::runs_in`, the sound server's streams);
  `skyarch.lua` asks it with an event and goes on without it after 250 ms. kitty's own question stays off: it would also meet
  the agent's closing of its terminals, and signing out.
- *Asked at once, in its place:* a dialog, and a title that marks what isn't saved (`*`, `•` or `●` before or after a part of it).
  A mark that means something else costs only the 20 seconds.
- *The place* is the workspace, floating or not, position and size, group, maximized, pinned; for a tile, beside which tiles it was and with what
  share, read from what changed as it went. It goes back with `skyarch_windows.arrange`. Where those tiles aren't there any more, or in
  another layout than dwindle, Hyprland places it.
- *Nobody is lost:* as the configuration is read again (`config.unload`), or before the session ends, all come back and are asked like the others.
  The shell may restart meanwhile. For the shell's lists such windows aren't there (`WorkspaceRef::is_closing`).
- *Music* pauses over MPRIS while its window is away, if the process has no other window. Streams aren't muted: WirePlumber remembers
  that for the application, so a mistake would leave it silent.
- The agent's `close` asks at once, as before. What it closed can be opened again like the rest.

The shell's settings are the
GSettings schema `ai.skyarch.Shell`: `bar-position` (`top`, or `bottom`) and `dock` (off), followed
live (`gsettings set ai.skyarch.Shell dock true`).

**Dark by default.** skyarch ships a GSettings vendor override (`color-scheme='prefer-dark'`) that
the settings portal reports, and a user's own choice wins. The shell and kitty follow it, live
(checked in the VM); GTK 4 apps and Firefox read the same setting (not yet checked). Qt apps don't
follow it yet: FeatherPad stayed light.

**Look: flat controls on glass** (2026-12-20). The shell follows shadcn/ui's neutral theme: one
pixel borders (white at 10% in dark), 8 px controls, 14 px sheets, a soft focus ring, Lucide icons
(ISC, built into the binary as GResources in GTK's stroked symbolic format), tooltips for names
where an icon is enough. Colour marks meaning on the neutral base (Tailwind's scale): blue for
focus, selection and where you are, orange for a card or a window that needs you, red for
errors and Close, and for how an agent stands the signs of "How developer agents stand": yellow, blue, green, red, and gray for work. The bar, dock, menus and conversation are tinted glass over a blur of what is
behind them, dense enough that muted text keeps 4.5:1 over any wallpaper. The blur is the
compositor's, asked for by the client: GTK 4.24 turns CSS `backdrop-filter: blur()` into an
`ext-background-effect-v1` blur region shaped to the sheet, and Hyprland blurs exactly that. A
Hyprland layer rule can't do it: GTK creates a background-effect object for every surface, and
Hyprland then follows the client's region (empty unless asked) over any `blur` rule.
`skyarch.lua` sets how the blur looks, and makes windows match: a light hairline instead of a
coloured border, rounded corners and a soft shadow. Switching workspaces swipes left or right
(Hyprland's `slide` style, easing out over 450 ms) instead of the stock fade; Super + Ctrl + Left /
Right goes to the next workspace that way, and with Shift takes the focused window along (Super + Shift + Left / Right does too, and three fingers on the touchpad with Shift held). kitty's dark theme uses neutral greys, with a
slightly see-through background.

**Windows with the mouse** (2026-12-23). Hyprland arranges windows by keys; the mouse does it too, with
Hyprland's own means, set in `skyarch.lua`. The gap between two tiles can be dragged and resizes both, as can the
edge of a floating window (`general.resize_on_border`), and the pointer shows it (`hover_icon_on_border`). Super and
a drag with the left button moves a window to where it is dropped, and the others make room; with the right button it
resizes it from anywhere in it. A tile goes to the side of another that the pointer is nearest to
(`dwindle.precise_mouse_move`), and a click with Super held is no drag before 5 pixels (`binds.drag_threshold`), as it
would put the tile elsewhere. Without Super, an application's own title bar does what Hyprland makes of it.

- *How wide the edge is.* Hyprland takes no press inside a window for its edge, but for what the round corners cut
  off, so no width takes a scrollbar or a button from a tile: between two tiles it is the 12 pixels from one's
  contents to the other's. Around a floating window the edge lies over the window behind, so there it is
  8 pixels (`extend_border_grab_area` 7 and the border) and not Hyprland's 16, about the width of a scrollbar.
- *What lies over the windows.* Hyprland's dispatchers for the two drags look for a window under the pointer and not
  for a layer over it. So each binding is a function that asks for the layers first: a press on the card, the bar, the
  dock, an approval, the password window or the map of all workspaces goes to that and moves nothing under it. The edge
  has this in Hyprland. A window that is still dragged as the map is opened with Super + Tab is dropped first, where it is:
  Hyprland ends a drag at any key.
- *The lock screen.* Neither binding is `locked`, and Hyprland takes no press for an edge while it's locked.
- *The agent.* Its devices are left out of the bindings, so its press is a click also while the person holds Super.
  Its clicks into windows (`send_click`) never reach the edge; the virtual pointer would, so the daemon refuses a
  press there (`Desktop::resizes_nothing`, `skyarch_hypr::edge_at`). For windows that move while it works, see
  "A place is meant as it was seen" below.

**A window that floats, or is a tile** (2026-12-25, `skyarch.lua`). Every application opens as a tile, skyarch's settings too; only what
installs and sets up skyarch floats by itself. Super + V floats the window or tiles it, and that is remembered for the
application (its window class): its next windows open so, also after signing out.

- *Kept* in `~/.local/state/skyarch/floating`, a line `900x640 org.gnome.Calculator` for each that floats: the size its window had
  as it closed, if the person changed it, else `0x0` for the application's own. Tiled again, the line goes. A window rule for
  each line does the rest, so nothing moves about after a window opened. It opens in the middle, at most 90% of the screen wide and
  85% high. What isn't understood in the file counts for nothing.
- *A choice* is that key alone, whichever it is in Settings: not a drag, `hyprctl`, the agent or a program.
- *Not remembered:* windows that float by themselves (a dialog, one with a parent or a fixed size, one of the user's own rules). A
  rule sees whether a window floats before it opens, which marks it (`skyarch-floats-itself`). Nor the shell's windows, which share one class.

**Where a new window opens** (2026-12-26, patch 0008 of `hyprland-skyarch`, `dwindle.split_unfocused`). The tile in use keeps its size
and place, and another one of the workspace is halved for the new window. Hyprland alone halves the one with the focus.

- *Which one:* the largest of the others; among equals (within 2% of the area) the one that has been without the focus for longest. One tile
  alone is halved as before. In use is the tile that has the focus or had it last, so it also holds while a floating
  window or the card has it, and on a workspace that isn't shown.
- *Which half:* along the longer side, always the second, right or below. The pointer decides only where one tile is alone.
- *Several in a row:* the focus goes to each new one, so the one before stays whole and the largest of the rest is halved: 2 to 7 windows
  one after another never differ by more than twice in area, on 16:10 and on an ultrawide.
- *Only what opens.* A window that is dropped, comes back from another workspace, from hiding or from floating (Super + V) goes as before
  to the tile in use or, without one, the nearest to the pointer: there the person has said where. So does what `skyarch_windows.arrange` places, as for
  the agent and for closing with undo. A group in use still takes the new window in, and `preselect` still is for the tile with the focus.
- *A maximized window* stops being so when one opens, as before, and goes back to its tile, which is the one in use and stays as it was.
- *Why a patch.* The Lua configuration hears of a window before it is placed (`window.open_early`), but the only way to choose the tile there is to
  give that one the focus for a moment, which applications and the focus history would see. Moving the window afterwards would give every application a
  size too many. The patch also has a program told about that size before its first picture (`predictSizeForNewTarget`).
- *The pointer* stays over the tile in use while the new window has the focus. A touch of the mouse would take that back, so until the
  focus changes again the pointer changes it only by going into another window (`input.mouse_refocus`, set for that time by `skyarch.lua`), or with a click.
- *Off:* `hl.config({ dwindle = { split_unfocused = false } })` in one's own `~/.config/hypr/hyprland.lua`, below the line that loads skyarch's. Without the
  patch it isn't set.
- *Tried by* `dev/drops/run.sh FOLDER openings`.

**Where a dragged window would go** (2026-12-24, patch 0006 of `hyprland-skyarch`). While a tile is dragged a see-through box in the
accent covers exactly what it would take if it was let go now, and slides from one place to the next. Hyprland draws it.

- *Why there and not in the shell.* Only the layout knows its tree: the tiles' real sizes are fractions, and IPC has neither those nor
  the moment a drag starts or ends. The shell would have the rule a second time and ask for the pointer over and over. In the patch,
  dwindle's choice of the side is one function, for the drop and for the box (`CDwindleAlgorithm::split`), and so are the gaps, borders
  and limits around a window in its tile (`CWindowTarget::tiledBox`): they can't differ. Other layouts show no box.
- *At the edge* (patch 0007, 2026-12-25). Near the outer edge of all the tiles a window takes that whole side, as in VS Code: half of the
  width at full height, or half of the height at full width; the others share the rest as they were arranged. The edge is a tenth of the tiles'
  width or height, but at most a quarter of the tile that is there, so that a narrow one keeps both of its halves; it goes on
  outside, over a bar and to the screen's end. In a corner the nearer edge counts. It is a split at the root of dwindle's tree;
  `CDwindleAlgorithm::dropPlace` decides, for the drop and the box. Over a group a window still goes into the group. With only one other tile
  each half is a whole side anyway, and nothing differs. It needs `precise_mouse_move`, which keeps a split as it was made.
- *When.* Worked out as the pointer moves, and before each frame while the box shows, as a tile may close meanwhile. When nothing is
  dragged, nothing runs. The box goes in the frame after the drop, whatever ended the drag: the button, a key, the window closing.
- *What changed in the drop itself.* A tile goes to the screen that the pointer is on; it was the one with the middle of the dragged
  window, often another. Over a gap, a bar or a floating window it goes to the nearest tile, whatever `use_active_for_splits` says.
- *Look.* The box is right under the dragged window, which is a little see-through meanwhile; its outline shows fainter over it. `decoration.drop_preview` is its colour
  (none by default: off), `dropPreview` its animation. The shell tells both by the accent and *Less motion* (`drops.rs` there,
  `skyarch_drop_preview` in `skyarch.lua`). Without the patch neither is set.
- *Tried by* `dev/drops/run.sh`: drops at chance on two screens of different scales, the box's pixels against where the window went.

**The shortcuts, and changing them** (2026-12-24; `config/hypr/skyarch.lua`, `crates/skyarch-system/src/{keys,shortcuts}.rs`,
`crates/skyarchd/src/shortcuts.rs`, `crates/skyarch-settings/src/shortcuts.rs`). Every shortcut of skyarch's has a name, a group, a
description and default keys, where the Hyprland config binds it (`skyarch.bind("close", { … })`). *Settings, Shortcuts* lists them.

- *Hyprland is what the page shows.* The Lua function `skyarch_shortcuts()` tells which binds each name has now, by the numbers
  that `j/binds` has too; every bind with another number is the person's own, from `~/.config/hypr`: listed, never rewritten.
  Binds that aren't for people (what tells the shell that a key went down, the levels on a locked screen) are named as such and left out.
- *Changes are a file*, `~/.config/skyarch/shortcuts`, one line each: `close = SUPER + W`, `hide = SUPER + M, SUPER + H`, `files = none`,
  `workspace = CTRL + ALT + digits`, `open firefox.desktop = SUPER + F1`; `SUPER` alone is a tap. Only what differs is in it, so
  an update's new defaults arrive. A line that isn't understood, keys that two want, or none for one that needs some: that line is left
  out, the rest holds, and Hyprland's own bar and the page say so. If the file can't be read at all, the defaults hold.
- *At once.* `skyarch_shortcuts_read()` reads the file again and moves only the binds that differ, the new ones first. No config reload,
  so windows and displays stay as they are. The daemon then asks Hyprland whether it has them, and puts the old file back if not.
- *Families* have one line and one row: the ten digits, the arrows, left and right, the wheel. Pressing one of them with
  other modifiers changes all. Digits are bound by their place (`code:10` to `code:19`), so that they work on a French keyboard; all
  others by the symbol on the first layout, as Hyprland does.
- *What can't be left without keys:* stopping the agent, approving and declining; also the terminal, closing a window, the
  conversation and logging out, so that nobody is locked out. The Lua config sees to it too, so writing the file by hand can't either.
- *Refused:* a letter or digit alone or with Shift, Enter and the like. *Warned about:* what programs use, such as Ctrl+C.
- *While keys are chosen* the window inhibits Hyprland's shortcuts, for 20 s at most. One way of listening (`press.rs`) serves this page
  and the talk key in Voice. It has the daemon call `skyarch_choosing(true)` (`Choosing` of `ai.skyarch.Desktop1`, for the settings and the shell alone)
  at its start and with each press: the talk key rests, while what stops the agent and what shuts the microphone work through the
  inhibitor (`dont_inhibit`, so also over a virtual machine that takes all shortcuts). Each of these is bound twice, and while choosing the
  twin is on that also hands the key to the window (`non_consuming`), which then says that these keys are taken. After 25 s
  Hyprland goes back by itself, should the settings have crashed.
- *The talk key* and the dictation key have their rows on this page, in Voice's words, and a click leads to Voice, where they are chosen: they can be keys that no
  shortcut may be. None takes another's keys, also not by a reset.
- *One's own* open an installed app, never a command: the bind only sends the event `skyarch-open <id>`, and the shell starts the app as its menu does.
- *Who may change them.* `ChangeShortcuts` of `ai.skyarch.Desktop1` takes them from the programs `skyarch-settings` and `skyarch-shell` (for
  the tour) beside the daemon alone, and not from a process that a command of the agent's started; each change is in the audit log. There is no `set` for them, and
  clicks and keys in Settings are Physical (see *Safety policy*), like all of its pages. A command that writes the file needs the approval
  that commands need. Every bind, new or changed, keeps out the agent's keyboard (`device`), and the daemon refuses to press
  what stops, approves or declines now, besides the default keys.
- *The tour* (2026-12-25; [onboarding.md](onboarding.md)) has a person try ten of them. `skyarch_tour_from(workspace, window)` remembers in Hyprland
  where they were, `skyarch_tour(name)` has that shortcut also send an event when a person's keys ran it (as `also` does, so never for the
  agent's), and `skyarch_tour_ends()` leads back. Its windows have the tag `skyarch-practice`: they tile, and once closed
  they wait 10 minutes for the undo and not 20 seconds. The recorder and the list of changes are `skyarch-settings`' `choose.rs`, for both.
- *Texts* that name a shortcut ask `crates/skyarch-shell/src/shortcuts.rs` and follow a change at once.
- *Super is called ⌘ on a Mac* (2026-12-25): on key caps and between other keys; "Command" in sentences, for screen readers, aloud, and
  to the agent, whose key names know "command" too. `super_key.rs` in `skyarch-system` says so, by the device tree; nothing else writes the
  name for people. What is kept, compared or given to Hyprland says `SUPER` everywhere, and the search in Settings finds either name.
  Tests choose with `super_key::as_on_mac`.
- *Adding a shortcut:*
  1. `M.bind("name", { group, description, keys, run })` in `M.setup` of `config/hypr/skyarch.lua`; the comment above `M.bind` has the
     other fields. Settings, the file, the resets, the agent's keyboard left out: all follow from it. Never a plain `hl.bind` for people:
     the page would show it as one of their own config's, and it couldn't be changed.
  2. The group is one of those in `crates/skyarch-settings/src/shortcuts.rs`. The name stays for good, as it is in people's files.
  3. Keys that nothing else has (the tests of `skyarch-hypr` fail otherwise), three at most, on every keyboard; `"none"` if only the user
     gives it some. Several are apart by commas: `"SUPER + a, SUPER"`, the Apps menu's, where `SUPER` alone is that key tapped. A tap
     isn't a bind of its own; whatever has it goes by the rules of a tap (below), and `tap` is for one that does it another way then.
  4. More that happens with the same keys, unseen: `also("name", …)`.
  5. A text that says the keys: the name and its default in `NAMED` of the shell's `shortcuts.rs`, then `said`, `beside` or `follow`.
  6. What may not happen by accident asks in the shell, as Log out does, never in the bind: any keys can be given to it.

**The map of all workspaces** (2026-12-23, first version; `crates/skyarch-shell/src/overview.rs`). Super + Tab, or three
fingers drawn together on the touchpad, zooms out: every workspace is a small picture with its windows where they are, and under
it stands what the agents do there, with the request, the step and the agent. Super + Tab, Escape or spread fingers lead back.
Arrow keys and Enter or a click go to a workspace; a window dragged onto another tile goes there without the person
(`hl.dsp.window.move` with `follow = false`); *Stop* and *Show card* are for what works and what waits. It approves nothing itself.

- *The gestures.* `hl.gesture` with `fingers = 3` beside the swipe that switches workspaces. Hyprland 0.57.2 names pinches the other
  way round: `pinchout` is a scale below 1, fingers that come together (`TrackpadGestures.cpp`). With `start` the action runs
  as soon as the gesture is known, not once the fingers are lifted. Gestures also come from a locked screen, so the shell asks
  Hyprland before it opens.
- *The pictures* are the daemon's, as only it may capture: `ai.skyarch.Overview1` (`bus/overview.rs`, `overview.rs`) takes one window
  alone, with `ext-image-copy-capture`, also on a workspace that isn't shown, and gives it to nobody but the shell that systemd
  runs. The map opens with outlines and icons; the pictures come one after the other, those of the workspace in view first. Only windows
  that an agent works in are asked for again, each second, and only copied if they changed. No model sees one and none is written
  anywhere; the shell drops them as the map closes, and the daemon its connection. skyarch's own windows are in none, a window
  that Hyprland keeps out of captures (`no_screen_share`) keeps its icon, and there are none on a locked screen.
- *Where an agent is.* `Chats` say in which window a request works (`window`, once it did something there) and on which workspace
  (`works_on`). The map puts it on the workspace that window is on now, else on `works_on`, else where it was asked. What ended stays
  until the person was on that workspace with the map closed.
- *What else is on the screen.* While the map is open it has the keyboard, and the approval's card, the question for a picture, the
  progress window and an answer wait. The password, an approval that ends by itself and the lock screen close it, and it doesn't open over them.
- *The agent goes on behind it* as on a workspace that isn't shown (`beneath_overview` in `desktop.rs`): it sees its window alone, uses
  controls by number and types by window, and is refused every press by place, which would land on the map. And nothing counts on the map in
  its first 300 ms, for a press that was on its way. A window that was moved on the map is one that changed since the agent looked
  (`Desktop::places_stay`, "A place is meant as it was seen" below): its next click by place is refused until it looks again.
- *Several screens.* It is on the monitor in use and has the workspaces of all; the others go on showing theirs, and their tiles say
  "Shown on DP-2".
- *How it looks* is one section at the end of `theme.css`; the numbers for the layout stand at the top of `overview/map.rs` and
  `overview/view.rs`. `overview_gallery` draws it with made-up workspaces.

**One kit for every window** (2026-12-22). The look and the controls are a crate,
`crates/skyarch-ui`, which the shell, the settings and onboarding share: the tokens, the icons,
and GTK's own widgets dressed after shadcn/ui (buttons in its variants, fields with help and
errors, selects, for long lists with a search of our own that puts names beginning with what is typed first, switches, sliders, radio cards, tabs, a sidebar, dialogs, toasts,
notices, skeletons, rows), each with its role and name in the accessibility tree and a focus ring.
Its stylesheet lies under the application's own, so what a window sets for itself wins whatever its
selector is. It follows the desktop's settings live: dark or light, the accent
(`org.gnome.desktop.interface accent-color`, GNOME's; blue unless chosen, and every accent keeps
4.5:1 under white text), and reduced motion (GTK 4.22), which stops every transition of a window at
once. Text grows with the desktop's text size (`text-scaling-factor`): the stylesheets have it in `pt`, which GTK
scales and `px` not, and heights are least ones. A secret is typed only in its `password` field, which has the password role the approvals go
by. `cargo run -p skyarch-ui --example gallery` shows everything; with `GALLERY_PNG=<folder>` it
draws pictures instead.

**The hand over what can be clicked** (2026-12-24, `crates/skyarch-ui/src/pointer.rs`). GTK keeps the arrow over its
buttons, and its CSS has no `cursor`; the shape is a property of each widget. `Theme::install` hears of every widget
that comes on the screen (a GLib emission hook on `map`) and sets it on buttons, switches, checkboxes, rows and list lines
that one click activates, the days of a calendar, the eye and the × in a field, so a new window needs nothing for it. A shape
that a widget has already stays. What is off keeps the arrow, and so do sliders, which are dragged.

**The hand in other programs' windows** (2026-12-24, `crates/skyarch-hand`, a thread of the shell). The shape is the
client's, so the compositor has to put another in its place, and which control is where only the accessibility tree
tells. Hyprland has nothing for either from outside: a fifth patch in `hyprland-skyarch` adds `hl.dsp.cursor.hand` ("hand on
request" in the version's `flags`).

- *Who decides what.* Where the client under the pointer asks for the shape `default`, Hyprland asks once the pointer slows down
  (under 0.8 px/ms, or 20 ms at rest; 30 ms apart at least) what is there: the event `underpointer` with window, serial and place.
  The shell looks it up and answers with the control's place, or that there is none. Hyprland shows the hand until the pointer
  leaves that place or its surface, the client asks for any other shape, or something scrolls: at once, and without the shell.
  The hand has the lowest priority of Hyprland's overrides, below a window's edge, a drag and picking a window. A client with a
  picture of its own, or none, is never asked about, nor one that has the pointer locked, a layer, an X11 window, or
  a locked screen; and nothing is asked while a button is held.
- *What moves under a still pointer.* When something is drawn in the control it is asked again, after 0.35 s and then in growing
  times, six times at most; if it goes on the hand goes. 120 ms after scrolling it is asked anew. At rest nothing runs.
- *Chromium* names a panel that lies unseen over its tabs and toolbar for a place there, so those are looked for by the places
  of what is in the window; on a page it answers with what it knew before, so it is asked twice.
- *GTK 4 tells places only roughly* (below: up to 33 px off), too far for a hand. But its controls change under the pointer, and the
  damage that the client reports for that is exact, to the pixel. So `underpointer` has the boxes that were drawn anew
  around the pointer since it came there, and a control counts if one of that size (or a little larger: of a round × only the circle
  changes) is close by in the tree. How far off it was then holds for all in the same parent, which finds them after scrolling, when nothing
  is drawn for the pointer alone. A control that doesn't change under the pointer keeps the arrow there.
- *What counts:* buttons, links, tabs, menu items, check boxes, radio buttons, switches, combo boxes, and rows of a list where a click
  does something. Not files in a list: a click only selects them, as skyarch's own lists have it, and Files' grid isn't in its tree.
  Not sliders, and nothing that is off.
- *What it may cost.* A program has 60 ms for an answer. One that is slower is left alone for 2 s, then twice as long each
  time, up to 2 minutes; a window without a tree is looked at again after 5 s. The pointer waits for none of it, and the daemon has no part
  in it: neither the agent's pointer nor the check of who pressed what is touched, and a click by `send_click` leaves the hand alone.
- *Privacy.* Role, states and place are read, and actions of list rows; the title only to tell two windows of one process apart.
  Nothing is kept or written down. The event socket now tells the pointer's place now and then; whoever can read it could ask for
  that before (`cursorpos`).

The key `hand-everywhere` (Settings, Appearance) turns it off; Hyprland then asks nothing.

**The bar's end** (2026-12-23, `crates/skyarch-shell/src/status`): before the clock stand the system's
parts, each only where it applies: a microphone while a program records, the network (Wi-Fi by strength,
cable, joining, offline, no internet), Bluetooth, the sound, and the battery. Before them come the icons of
background apps. Everything there is an `Entry` (icon, words, state, what a press opens, whether it may fold);
`status::order` is the one place that says what comes where, a part knows no other part, and its name is its
class in `status.css` (`.status-entry.network`). The readings are events of the services, over one connection
to the system bus and one to the sound server; nothing is polled. The microphone's sign comes from the sound
server's list of recording streams, so a program that opens the sound card past it isn't seen.
A press opens a panel at the icon with what is needed often, made in `skyarch_settings::panel` of the same
code as the settings' pages, to which it links. A network that needs a password opens the Network page: a
password is asked for there only. The wheel on the sound's icon changes the volume.
Entries fold rather than reach the agent's status in the middle: the bar's end has a share of the bar's width
(less with larger text), and what has no room goes behind an arrow, the least pressing first.
Super + B (`skyarch-shell --status`) lists all of it for the keyboard. A panel closes when the map of all
workspaces, the password's window or the lock screen comes, and none opens while one of these is there, also
not for an app that answers late.

**What the models take** (2026-12-24, `crates/skyarch-shell/src/load`): a pointer that rests on the agent's card for a third of a second, or
Super + Shift + B (`skyarch-shell --load`), opens a panel under it with a row for listening, speaking, each agent that works, runs or answers by default,
the server of the models on this computer, skyarch itself, and the sum: how each stands, its memory, and its use of the processor, of which
100 % is all of it. Opened by the pointer it has neither the keyboard nor a grab, goes a moment after the pointer left both, and stays away
while an approval waits. The microphone keeps its hint and its menu.

- *The daemon measures, and only when asked* (`ai.skyarch.Load1`, `load.rs`): the shell calls `Look` once a second while the panel is open.
  Memory is `Pss` with `SwapPss`, so what programs share counts once, and an agent's is that of all it started. The processor's time is what was taken since the
  call before.
- *The models of voice are inside the daemon,* where the kernel tells only the sum. So its memory is read before and after each is loaded, and the
  first three times it is used (`voice/engines.rs`). When both load at once, what came is shared by the size of their files: never counted twice, but a guess.
  The panel says "about". Their processor time is that of the threads with their names.
- *Free now* lets go of a voice model that isn't used, before its five minutes are over. It is loaded again when it is needed.
- *Graphics memory* is shown for a graphics card's own (`drm-resident-vram`), where the driver tells it. Apple's tells nothing, so nothing is said.
- *Another model of voice* gets a row with one more `Part` in `voice/engines.rs`, its line in `Voice::parts`, and `loads`, `uses`, `rests` and `frees` around what it does.

After a key for the volume, the microphone, the screen's brightness or the keyboard's light the shell shows for a moment how much it is
(`level.rs`, `skyarch-shell --level=…`). `skyarch.lua` binds that to the same keys as what makes the change, wherever that is bound, so
the shell reads the outcome instead of being told. Clicks go through it, as through the progress sheet (`skyarch_hypr::passes_through`).

*Background apps* are the StatusNotifierItem protocol with `com.canonical.dbusmenu`
(`crates/skyarch-tray`, no GTK, tested on a real bus). skyarch is the watcher and the host, unless another
watcher has the name: then there are none here. They are behind the arrow, with their number on it; a person
can pin one, which is kept by its program and id (`~/.config/skyarch/tray`), and one that asks for attention
comes out until it is seen to. What an app says is untrusted: it's read on a thread of its own with a time
limit for every call, and pictures, words, menus and the number of items and of readings are limited (the
constants of the crate). Titles are plain text. An item can't have the name or the icons of one of skyarch's
parts, and its menu says which program it is from. XEmbed icons of old X11 programs aren't shown.

*Agents* see the bar as a person does, but the entries only say how things stand: the names of networks,
devices and recording programs, and the hints of apps, are not in them. All panels are the layer surface
`skyarch-panel`, which like every surface of skyarch's takes no click or key from an agent, and is covered in
the pictures models get. No action of the shell's on the bus switches anything there: one only opens the
list.

*Notifications* (2026-12-27) are `org.freedesktop.Notifications` 1.3: `crates/skyarch-notify` reads what programs send and says
when each shows (no GTK, tested on a real bus), `crates/skyarch-shell/src/notes` draws it. Where another program has the name, such as mako, there are none here and no bell; it says so once in the log, waits in the bus's queue for the name, and takes over when that one
ends.

- *A card* comes up in the upper right corner (`skyarch-notification`), one per program with its latest in front, three programs at most, for 7 s
  or what the program asks, from 3 to 30 s. An urgent one stays until it is seen to. None goes while the pointer is on them. They never take the
  keyboard, unless the person presses *Reply*: then the field has it until the answer is sent, Escape or a press elsewhere.
- *The bell* in the bar has all that weren't removed, by program, with *Clear all* and *Do not disturb*. For its program a notification is over once
  it was removed, used or taken back; one that asked for an end has it when it leaves the screen, and stays in the list without buttons.
- *Nothing comes up* while *Do not disturb* is on (`do-not-disturb` of `ai.skyarch.Shell`, which the system agent can switch when asked), on a locked screen, or over a fullscreen
  window; there an urgent one does. Any program can call its notification urgent, so that counts for no more than this. What came while the screen
  was locked doesn't come up afterwards. Where a panel or a question of the shell's is in that corner, they wait for it; an approval's card lies beside them.
- *What they say is a stranger's.* The text has bold, italic, underlined and links to http, https and mail, whose address is the tooltip; nothing is loaded, and a link opens by a
  click only. Lengths, buttons (3), pictures and how many come in a second are limited (the constants of the crate). A picture is pixels in the message, or a PNG or JPEG file; no SVG. The program is the one the kernel knows for a
  Flatpak, whatever it says, else the one it names, and never skyarch. What becomes of one, an answer above all, is told to its sender alone.
- *Agents get none of it.* The cards and the list are covered in the pictures models get and take no click of an agent's; the bell says how many are
  new, and no name; no tool reads them. They are in memory only.
- *What skyarch itself says* is put there from within the shell only (`Notes::put`, `notes/own.rs`): nothing on a bus leads there, and no program's notification has
  skyarch's name or mark. There is one for each key, with two buttons at most. It stays in the list until it is settled, removed there or taken back; *Clear all* leaves it.
- *After the shell started again* the list is empty. Numbers begin elsewhere each time, so a program that replaces one from before doesn't hit another's.
- *Another monitor:* a new one comes up where the person is, and those that are still up come along.
- *Dictation* goes into the field for an answer, as into the conversation's card.

**The settings** (2026-12-22) are a window of their own, `skyarch-settings [page]`
(`crates/skyarch-settings`), opened from the bar, from quick search (each page has a hidden desktop
entry with its words, so "wifi" finds the networks) and by the agent the same way. Its pages are a
library, so that the first start shows the same list of networks. What a page shows is what the
system's service says, read again when it says something changed; nothing is kept beside it. The
services are spoken to over D-Bus in `crates/skyarch-system`, which has no GTK and is tested
against services of the tests' own. What the agent can change too (`ai.skyarch.Settings1`) goes
through the daemon, so that the policy, the audit log and undo have it. What Hyprland forgets when
it reloads its config, the daemon keeps for everybody: the displays (mode, place, turn, on or off),
the keyboard, the pointers and the night light, as `ai.skyarch.Desktop1` at `/ai/skyarch/Desktop1`.
A change to a display is tried for 15 s and goes back unless the person says to keep it; the daemon
counts, so it goes back too when the window that asked is gone. The layout before the try is on disk
(`$XDG_RUNTIME_DIR/skyarch/displays-before.json`) until it's over: if the daemon ends meanwhile,
`skyarchd --put-back` (`ExecStopPost`) or the next start puts it back. When the display in use goes
during a try, the try is over at once and another one comes on. "Forget what was chosen here" on
the display and the keyboard page (`Forget` of `Desktop1`) leaves them to the person's own Hyprland
config again; for the displays that is tried for 15 s too. A display is known by its maker, model
and serial number, so that two alike on a dock keep their places. Where the daemon isn't there, as
after the kill switch, Hyprland's own config turns the built-in display on when the last other one
goes. The night light is a colour matrix for each screen (`hyprland_ctm_control_manager_v1`), set by the daemon from the hours or the sun of
the time zone's city. Hyprland tells nobody when a display can't do that (a virtual machine's never can), so the daemon
looks whether the kernel has the property for it (`CTM` of the display's CRTC), with the look at the graphics
card, without control of it, that Hyprland hands out for leases (`wp_drm_lease_device_v1`), and the page says so. The time and the region are systemd's (`timedated`, `localed`), which ask
polkit; the keyboard layout goes to the login screen and the console (`/etc/vconsole.conf`) only
when asked for, on the keyboard page. A failed or cancelled join of a network goes back to the one
that was in use, and a kept password is replaced only when it can be put back. A page whose service or hardware is missing says so in one line, and one whose service
doesn't answer within ten seconds offers to try again. The page Voice shows
`ai.skyarch.Voice1` as the daemon has it (`skyarch_system::voice`, which the first start uses
too); the microphone is opened by the daemon only, and a test ends when the page goes, or when the window
that asked for it leaves the bus. Agents and
models stay in the shell's window, to which a page leads. The window is known to the policy by its class and by its category:
a click of the agent's in it needs the person's key.

**Idle, lock and suspend** (2026-12-22). Until now nothing turned the screen off, locked or
suspended by itself; only logind did, when the lid closes. A small service of its own does it,
`skyarch-idle` (`crates/skyarch-idle`, `ai.skyarch.Idle1` on the session bus): not the daemon, since
the kill switch must not leave a computer that never locks. Every part is the platform's own:

| What | How |
|---|---|
| Nobody uses it | `ext-idle-notify-v1`, twice: without the time a video holds `zwp_idle_inhibit_v1`, which Hyprland leaves out, and by keys, pointer and touch alone, for a locked computer |
| Something works | logind's `idle` inhibitors, whoever takes one. The daemon holds one while a request thinks or acts, not while it waits for an approval or an answer, nor for a job that goes on by itself (an install, a removal, an upgrade), which may wait for a password or hang; the benchmark holds one while a task runs |
| A program asks for a screen that stays on | `org.freedesktop.ScreenSaver`, which the service answers itself: Firefox and VLC ask there, and xdg-desktop-portal-gtk for programs in a sandbox. Each hold belongs to its caller on the bus and ends with it; the Power page shows it by the program's own words, and can end it. A program may also ask whether the computer is locked, and lock it, but never unlock it |
| The screens go off | Hyprland's dispatcher `hl.dsp.dpms`. Any key or move of the mouse wakes them, by Hyprland itself (`misc.key_press_enables_dpms`), so also without the service; after `wlr-output-power-management-v1` it wouldn't, since only the dispatcher sets what that looks at. The service begins by turning them on: one before it may have ended while they were off |
| Lock | `hyprlock`, as the user unit `skyarch-lock.service`, started by the service over systemd's D-Bus, by Super + L, and by `loginctl lock-session`. If it crashes or is ended, it is started again (`misc.allow_session_lock_restore`), however often, at growing intervals; the session stays locked meanwhile. After a crash the unit draws it without the graphics driver (`LIBGL_ALWAYS_SOFTWARE`, by a file in the runtime directory), after another with it again: the same program, so nothing is easier to open. Its configuration has no animations, since hyprlock copies the screen for them before it locks, and in the VM crashed at that. It looks like the login screen: skyarch-shell (`lock_look.rs`) draws the sky for each display beforehand, 2 s after a change to the displays, the look, the text's size, the city or the keyboard's layouts and every 15 minutes, on a thread with the lowest priority, and writes it with the widgets' places into `$XDG_RUNTIME_DIR/skyarch-lock`, each file whole under another name first and `look.conf` last. `hyprlock.conf` reads that in over a plain ground with a field for any display. It locks first and loads the pictures then (`immediate_render`), so a picture that is missing or broken costs no time. After a crash or a hang the unit puts `look.conf` aside, and the plain one shows until the person signs out. skyarchd asks about a `look.conf` with anything in it that the shell doesn't write, as hyprlock can run commands from it. Where nothing is locked 10 s after the unit started, whoever started it, Hyprland's own bar says that the computer isn't locked, until it is, and after 30 s the service ends the unit; without the service its condition does both after four crashes. Only the compositor's word counts as locked, never that the unit runs. The service follows the unit, and on a locked computer starts it when systemd doesn't. hyprlock unlocks first and tidies up then: where it crashes or hangs at that, the service ends the unit a second after the unlock, before systemd starts it again (3 s); and without the service, the unit's own condition (`skyarch-idle --lock-again`) asks systemd whether this is a start after a failure and whether the program ran for 3 s, long enough for a password, and Hyprland whether the session is locked. Only its explicit no (exit code 77) skips the start: where it is missing, broken or takes longer than 2 s, the lock screen starts. Asked for on an unlocked computer, by Super + L or the service, it is started anew (`restart`), since a hyprlock that hangs from the time before would keep a start from doing anything; not while one is coming up. On a locked one it is only started should it be gone: between a new one's request and its first picture Hyprland 0.57 draws the desktop. For Super + L Hyprland itself tells which of the two it is, as it runs only bindings with `locked` on a locked computer, so that key needs none of skyarch's programs |
| Is it locked | `hyprland-lock-notify-v1`, as for the microphone, and logind's `LockedHint` is set from it |
| Suspend | logind's `Suspend`. A `delay` inhibitor lets the lock screen come up first, whoever suspends |
| The lid, the battery | UPower. Suspending when the lid closes stays logind's; for "lock" and "nothing" the service holds `handle-lid-switch` |
| The power button | logind turns the computer off at a short press (`HandlePowerKey=poweroff`), also on a locked one. The shell holds `handle-power-key` for as long as it runs, and Hyprland's bind has it open the power menu (below). A long press is the hardware's |

The times are for battery and for mains apart, in `~/.config/skyarch/idle.json`; what isn't chosen has
a default that depends on the computer: on battery the screen goes off after 5 minutes, it locks
after 10 and suspends after 15; plugged in it is 10, 15 and never. In a virtual machine it never
suspends unless told to; the development VM never does any of it, which `cargo xtask deploy` chooses
there once. A laptop always locks before it suspends; if the lock screen doesn't come up,
an idle computer isn't suspended. If it was suspended without one all the same (whoever suspends it, logind
waits only 5 s), the lock screen is asked for as soon as it wakes, and the screens stay off until it's there,
or for 10 s. "Keep awake" holds all of it off for a time or until turned off, and
is forgotten with the session; the time goes on during a suspend. The lid does what it does in any case. When something held it off,
the times count from its end.

Once the computer is locked, no program keeps the screen lit or holds off the suspend by saying that
the computer is in use, whether over Wayland, `org.freedesktop.ScreenSaver` or logind's `idle`: nobody
sees it. Where they held the times off, these begin with the lock. Two things still hold off the
suspend, but not the dark: "Keep awake", and logind's `sleep` inhibitors, which are there for updates
and the like. The daemon holds one while an app is installed or removed, the system is upgraded, an agent is
installed or a model is downloaded, from the moment something is changed, not while its card waits, and gives
it back once that hasn't got on for 5 minutes. A job with Arch's packages counts from when the password is
asked for, and says every half a minute that it gets on as long as something comes in, however slowly. From
the first change to the system on, `skyarch-pkgd` holds an inhibitor of its own to the end of the job, also
against turning the computer off: a package's hook may say nothing for longer than that. Closing the lid
suspends all the same, as logind has it. After unlocking, what still holds counts again.

While the screen is locked, an agent can neither look at it nor act on it, nor is it told of the windows:
the daemon refuses. The built-in loop's request ends there and says so; a harness gets the refusal as
its tool's answer, and goes on as it likes. A look may wait for the screen to settle, so Hyprland is asked once
more before the agent gets the picture and the titles. As long as the compositor doesn't say whether it's locked, it
counts as not locked, but no picture is given and no key sent without its answer. What needs no screen goes on, such as an install that was approved before, and may
ask: its card waits behind the lock screen. The daemon takes no approval while the screen is locked, nor
in the 0.7 s after, whoever sends it: nobody can have read what came up meanwhile. A "no" it always takes.
No key is sent to a window either, not even the Escape that shuts a menu of the agent's: Hyprland 0.57
leaves the keyboard with an X11 window that it sends a key to while another X11 one is in front, and the
password would be typed there. Hyprland is asked right before each key, since it is locked from the moment a
program asks for it, and the daemon hears of it only once the lock screen is drawn. Menus that hold the keyboard shut when the session is locked, by Hyprland;
what else a request had open when it ended meanwhile is shut once the screen is unlocked.

The live medium never locks nor suspends by itself: both units are masked there, since its user has no
password. On an installed system the setup window is a window like any other: the usual times go on, and
it is there as it was after the lock.

The floating card moves by its header. It is a layer surface, so the shell moves it itself: it
pins the card's top left corner and sets its margins as the pointer moves, reading the pointer's
place from Hyprland (`j/cursorpos`), since GTK's coordinates are the card's own and move with it.
Where it was left is kept (`Position=` in `~/.config/skyarch/shell`) and kept on screen. The
virtual pointer can drag too (`skyarch drag X1 Y1 X2 Y2`, the `drag` action), which is how this
was tested; the agent's model isn't offered it yet.

**The card hides when the person turns to something else**, and keeps what was typed. The press of a
button outside it, or a turn of the wheel, still does what it would do there. The card takes the keyboard
exclusively, so no focus event tells of that, and Hyprland's own grab for such surfaces
(`hyprland_focus_grab_v1`) doesn't fit: for the window in use, the bar and the desktop it swallows the
click, and a popover of the card or the agent's pointer ends it as well. So while the card's layer is open,
`skyarch.lua` has mouse bindings that let the press through and tell the shell where it was
(`skyarch-elsewhere`, a custom event on Hyprland's event socket). They leave out the agent's pointer by
its device. The shell compares the place with the card as drawn, its popovers and a waiting approval, and
hides once the button is let go, so a drag begun by that press isn't cut off. The clear space around the
card counts as outside, but it belongs to the card's surface, so a click there reaches nothing below. The
card also hides for another workspace, a window opened, closed or moved with a shortcut, Super with an arrow,
and the shell's own windows and Apps menu. It stays for a pointer that moves elsewhere, for windows that open
by themselves, for approvals, and for all the agent does (`skyarch-shell/src/conversation/away.rs`).

A window that opens counts as a shortcut's if Super was held up to five seconds before and the person has done
nothing in the card since; it then gets the keyboard, if it is on the workspace they are on. Nothing tells a
window of the person's from one of the agent's, so while the daemon says that a request runs, no window that
opens, closes or moves hides the card: the agent's must never get the keys meant for it.

An approval that was waiting before the card opened is drawn under it. The Apps menu, a menu of the bar or the
dock and, on a small screen, the progress sheet can lie over it too. While any of them is over some of it, a yes,
with Super+Y or a click on Approve, takes them away and answers nothing, so that the approval is seen first
(`crates/skyarch-shell/src/cover.rs`); a no counts all the same. Once nothing is over it, the time it has to be in
view before it takes an answer starts again.
The same approval in its chat, inside the card or a pinned window, keeps its own buttons, and what is over it is looked
for in the same way at each yes ([Voice](#voice)).

**Chats belong to workspaces.** Each workspace has its own chats, as many as the person starts,
and a chat started on workspace 1 shows only there. Super+Space shows and hides the floating card:
the chats of the workspace you're on as tabs, the one last chosen in front. A chat can be pinned:
opened as a window that stays (the dock shows it with the skyarch icon, from the shell's desktop
entry, `ai.skyarch.Shell`). The card still shows the same chat, and asking in either works. The
chats live in the shell, in memory: they last until it stops. The daemon keeps each chat's last
few exchanges (`AskIn` on `ai.skyarch.Agent1`) and gives them to the model as
context, so "and half of that?" follows on from the question before. Ctrl+Enter asks in a new
chat instead; while Ctrl is held over a chat that has exchanges, the send button turns into a
green plus. Super+Enter asks in a new chat on a new workspace (`apart.rs`). The button beside the send button, or Super+Shift+D, has the
field start the person's own developer agent instead ("The agents in the person's terminal"). What is sent while the chat's agent works is a message for that agent ("Messages while an agent works").

**Chats run at once.** Each request runs on a thread of its own, and requests take turns at the
desktop (the seat, under "Agent loop"). The daemon lists the chats, running and ended in the last
ten minutes: the workspace each was asked on, its state (waiting for its turn, thinking, acting,
done, failed, declined), its request, who answers it (`agent`, the `model` chosen, and `runs_on`, the
model it turned out to be), the windows it holds and its answer. The shell reads the list
as the `Chats` property of `ai.skyarch.Agent1`. Each chat is told the others on its workspace, in a line
of its prompt; the rest it can look up (`chats`). A chat holds the windows it acts in or opens
until its request ends, and an action of another chat on one of them is refused, with the reason
told to its model: "Firefox is in use by another chat ("summarize my inbox"): work in another
window, or say so and stop". A click that would land in such a window is refused too. These
refusals go back to the model, which may work in another window; after three the request stops.
When a chat ends, its windows are free, but another chat may have looked at one of them before and
be thinking still. So the daemon remembers each chat's last use of a window, and an action planned
before it isn't carried out: the model is told that another chat used the window, and looks again.

**A request's number means one request, for good.** The shell and its chats go on when the daemon is
started again (the kill switch, a crash, an update), so a number that began at 1 in each run would make
another request's answer that of an old question. The daemon therefore numbers requests and approvals
by the time, in seconds since 1970, or by one more than the last where that is as much, and notes each
in a file (`numbers`, beside the audit log) before it gives it, so the next run goes on after it even
in the same second or once the clock was set back (`skyarchd/src/numbers.rs`). A file that can't be
read, written or understood never stops the daemon: it says so in the journal, goes on by the time, and
writes the file anew as soon as it can. The shell doesn't rely on any of that: it keeps each number
together with the bus address of the run that gave it, which the bus itself writes on every message and
never gives twice, and sends an answer or a stop to that address, not to whichever daemon has the name
by then (`skyarch-shell/src/runs.rs`). When a run is gone, its requests that were still running end in
their chats, "as the agent was no longer running"; what was answered stays. Whether the person stopped
it or it failed isn't said, as the shell can't know for certain, and the workspace isn't marked. The
daemon that comes next doesn't know the chats' earlier exchanges.

**A request starts in the window the person sees.** For a follow-up that is the window the chat's last
request ended in, if it is still shown and the person hasn't focused another since; otherwise the one
last focused on the workspace they are on, skyarch's own aside. A window that never had the focus
counts too, after the others: the agent opens windows without it, and skyarch's card has the keyboard
while the person asks about them. On an empty workspace the request has no window, whatever was
focused elsewhere before: the agent sees the empty workspace, keys are refused, and launching,
opening or switching gives it a window. The same goes for skyarch's own agent and for every harness
(Claude Code, Codex, Pi, OpenCode, Antigravity).

**The card is also a quick search.** Typing suggests, under the field, settings pages, apps and
files that match its words, grouped by kind, the best kind first. Only one or two words are a search: with
a third the text is a message, and what was suggested is gone at once. A verb it opens with ("open", "go
to", "turn off the") doesn't count, so "open the display settings" still is one. Each word is matched on
its own with the matching the daemon and the Apps menu use (`skyarch_apps`), and each has to match. Little
words ("change", "open") match nothing and are left out, and "settings" is a hint rather than a name: it
ranks settings pages first and needn't match, but a page must match another word, so "change
settings disp" offers the display page. Only when no app and no page matches do they match loosely ("vs code"
for Visual Studio Code). Settings pages are hidden desktop entries in the
`Settings` category, the way settings apps such as GNOME Settings offer theirs; none is installed
yet. Files are the recently used ones (`recently-used.xbel`) and what is in Downloads and
Documents. Enter always asks the agent; Tab or Down moves to the suggestions, and choosing one opens it
where the person is (a file in the default app for its type) and hides the card. Who types on while one has the
keyboard is back in the field, and Enter asks again. With Super it opens on the next free workspace instead; Super+Enter in the field itself asks on one. Skills are the
fourth source: one that is chosen is written into the field as `/name `, to add to and send. A slash lists the skills
alone (Skills, "Called by name"). The card is only as tall as it needs: the header and the
field while the chat is empty, growing upward with the conversation and downward with suggestions, so that
the field and the chat stay where they are. Under it there is always room for some on the screen: for six
skills after a slash on a screen 1080 high (three of other suggestions; both scroll), where the chat is a little lower
for it, for two on a laptop's, and the card can't be dragged below that
(`Share` in `conversation/card.rs`). Its layer surface keeps the full height of both, the card drawn
where it belongs and the space above and below letting clicks through: a surface resized on every key would
jump, Hyprland placing it at the new height a frame before the content drawn for it arrives.

The conversation gets out of the way when a request that was sent from it is taken up: the card hides, or
the pinned window it was sent from hands the focus back. Only for the request sent last, and not if the person
has typed something there since. What is typed while the card fades out for it, when it still has the
keyboard, brings it back. With animations off it stays for those 140 ms, instead of taking what is typed then
with it. A request from elsewhere (a terminal, another program, a skill's schedule), or one that was
spoken, moves neither (`skyarch-shell/src/conversation/sent.rs`): the person may be typing there, and the rest
would go to the window behind. The agent acts all the same, as its keys go to its window by address; the daemon
takes no window for the one with the keyboard while a layer has it (`Desktop::has_keyboard`). It asks Hyprland
whether one keeps the keyboard to itself (`Instance::keyboard_held`, a line of Lua, as `j/layers` doesn't say): the
window for the password does, and the veil an area is drawn on, but not the small card that asks about a picture; another
program's launcher counts too. If Hyprland doesn't answer, no window counts as having it: the agent then trusts less
what a window says of its focus, and asks more. What the card lies
over is grey in the agent's picture, and a click there is refused, by position or by a control's number.
Only a text field can be picked there, by its number: through the accessibility tree, or, in GTK 4, with a
click that Hyprland gives to the window alone (`Desktop::click_unseen`), which presses nothing of what lies
over it. Text goes only into a field picked like that ([Safety policy](#safety-policy)).
The refusal and the note with the picture say so, and that other keys still reach the window
(`policy::UNDER_CARD`), as they do for the Apps menu's refusal, but of no other surface of skyarch's, an
approval above all. Meanwhile a small sheet in the
bottom-right corner shows the request, who carries it out (the agent's logo, and its name with the
model's and the effort, such as "Codex · gpt-6-luna · medium"; on Auto, the model's own, there is none to say) and its
latest steps. Under them a line says how it stands, as in the chat (`conversation/standing.rs`): a mark that turns
while it works, a green dot for "Done.", a red one for "Failed." with the reason, and a ring for "Stopped, as …". The mark turns in ten small
pictures a second, each asked for only once the last was drawn, so where nobody sees it nothing runs; with less motion it
is a still dot (`skyarch-ui/src/turning.rs`). That is what the request itself runs
on, whatever is picked for its chat meanwhile: a harness on its default shows the model once it has
said which. When several chats' requests run at once, it shows the one taken up last, and when that
ends, the one before it that still runs. The sheet never takes the keyboard, and clicks pass
through it: its input region is empty, and the daemon's hit test knows it by its namespace
(`skyarch-progress`), so a click there is judged by the window below. When a request asked in a
chat ends with words for the person (an answer, or why it stopped), the chat comes back: the card
opens on it, or its pinned window comes forward. One that ends in actions alone doesn't. While
the person is in another chat in the card, that one stays in front, as what they type next is for it: all chats of the
card share one field. The tab of the one that ended then has a dot, green or red for an error, until it is chosen. If a model
types its answer to a question where no text field has focus, that text is taken as the answer.

**Kind words mean the default app.** "Open a terminal" or "open the browser" starts the user's
default of that kind, even when another app is named "Terminal". Defaults come from the standards:
`mimeapps.list` for MIME types, and `xdg-terminals.list` (the proposed XDG Default Terminal
Execution Specification) for the terminal; skyarch ships `hyprland-xdg-terminals.list` naming kitty.
GNOME Terminal makes itself the default on its first start by writing the user's lists, which then
win, as the specification says.

## Voice

Hold the talk key (Super+T, unless another is chosen) and speak, or tap it, speak and pause: the words show as they are said, and become a request
in the chat that was in front when you began, exactly as if they were typed there. Super+Escape
drops them. Clicks go through the words, as they may lie over the buttons of a window (`skyarch_hypr::HEARING`).

**From the key to the request.** Hyprland tells the daemon when the key goes down and comes up
(`hyprland-global-shortcuts-v1`; `hl.dsp.global("ai.skyarch:talk")` in `config/hypr/skyarch.lua`), whatever
window has the focus. The daemon learns of no other key, and the agent's keyboard can't trigger it. The
microphone opens in a few milliseconds and closes when the request ends. Silero's voice detection finds
where speech begins and ends, in frames of 32 ms: with nothing said, nothing is recognised or asked. While
more is said, whisper works the text so far out again every half second, one pass at a time and never on a
backlog; the whole of it once more, with more care, at the end. The daemon keeps that text and tells it as
`Heard`; the shell asks it by its number (`Voice1.AskIn`), so what is asked is what was heard, with `voice` as
its actor. From there on nothing knows it was spoken: the same policy, approvals and limits.

**In a chat whose agent works** it is a message for that agent, as typed text is ("Messages while an agent works"): `AskIn` hands it
to the same `Messages1`, with the same limits, Edit and Remove, and "Not sent" after a stop. Only the session's own shell steers so; from
one started by hand it is the next request. Once the agent has read it, the request counts as spoken (`Voice::goes_on`): "stop" is
listened for, for ten minutes from then, and the answer is read aloud if answers to spoken requests are. "Stop" and its like, said with the key, are never sent, also
where nothing runs any more (the shell then says that nothing is running), and
what waits in the chats they stop is "Not sent".

**What is attached to the field** goes with what is said, if the person sees that field then: the card or a pinned
window that shows the chat, as the words are made out. They leave the field and show in the message; what is typed there stays. In a chat that
isn't in sight they stay in its field. If one can't be sent, or is still being read, nothing is asked: the words show, with the
reason (`Conversation::said`).

**The talk key** can be chosen in the settings app, Voice: click, then press a key, a combination, or the middle or a
side mouse button. `skyarch-system` (`talk_key.rs`) says what may be one, and why not: no left or right click, nothing
that writes or edits on its own or with Shift, no combination that programs use (Ctrl+C). The daemon says when a
shortcut of Hyprland's has it already, also one that is bound by a key's place, as the screenshots' are: it looks up in the layout which key
is there. It is in `settings.json` as `talk_key`, beside the keyboard's and the touchpad's
settings, and bound the same way: by the daemon, at its start and after each reload of the config, which calls
`skyarch_talk_key` in `config/hypr/skyarch.lua`. The new binds are there before the old ones go. They hold in submaps and over programs
that keep shortcuts for themselves, and not on the lock screen. The agent's keyboard has no binds, and its pointer is
left out by name, so neither can talk; that it changes the setting needs an approval, as for all it does in the settings app.
Caps Lock has `caps:none` set in the keyboard's options while it is the talk key, so it switches no capitals and
its light stays off; the options as they were come back with another key. While the settings app waits for a key,
the old one rests, 20 s at most (see *The shortcuts, and changing them*).

**Dictation** puts what is said into the text field that has the keyboard, in whatever app, as if the person had typed it. It has a key of
its own (Super+D, unless another is chosen in Voice), which works as the talk key does: held, or tapped until a pause. It is bound by the
same code, as `dictation_key` in `settings.json`, and is another global shortcut (`ai.skyarch:dictate`), so `voice/ears.rs` knows from the
first moment which of the two it records. Where Super+D is used by something of the person's own, there is no dictation key until one is chosen. Waves, live
words, the sign and Super+Escape are those of a request; the sheet also says where it goes ("Dictating into Text Editor").

- *Where it goes* is looked for as the key goes down, and again once the words are there (`voice/dictation.rs`). Only the same field of the
  same window gets them.
- *Three ways in, each addressed to the field*, not to whatever has the keyboard by then. kitty is told which of its panes it is for, and takes it as a
  paste. A field that can be edited through the accessibility tree (GTK, Qt, Firefox) gets the text there (`insert.rs`). Chromium's
  can't, so its window gets keys from Hyprland, one by one, for as long as the field has the keyboard. The clipboard isn't used.
- *Not input-method-v2:* a seat has one input method, which would shut out fcitx and ibus; GTK and Firefox don't ask for one
  in skyarch's settings, and Chromium only with a flag. A virtual keyboard would type into whatever has the keyboard.
- *Never into a password field*, by its role, by its marks (`●●●`), or by what kitty tells of the terminal; nor where that can't be told: a window
  without an accessibility tree gets nothing, and the sheet says why. GTK 4 doesn't tell that an empty entry only hides its text,
  so there the text is read afterwards and taken out again if it reads as marks.
- *Never Enter:* the text is one line, without control characters, whatever the model made of it.
- *Nothing while skyarch asks something* (approval, question, password, picture, power menu), and nothing on the lock screen. skyarch's own chat field takes it as text and doesn't send it.
- *A space* goes before it if a letter or the end of a sentence stands before the cursor, where the field tells that.
- *What didn't arrive is kept:* `Kept` tells the shell, which shows it with the reason, Copy and Close (`voice/kept.rs`), until one is
  clicked, at Super+Escape, or when the screen is locked. So is what went on for more than a minute, and what has a character the keyboard layout lacks, in Chromium.
- *It goes nowhere else.* It is in no log and not in the audit log, and only the shell is told of it. No method on the bus and no tool begins a dictation, and the agent's keyboard has no binds.
  It needs no approval, as it is the person's own typing. A field's text can be read by the agent afterwards, as any other text on the screen.

**Where it was said.** Making it out takes a moment, in which the person may go elsewhere. As listening
begins, the daemon notes the workspace and the window in front, and tells the request's number
(`Utterance`), at which the shell notes the chat. If that chat is closed by the time the words are there, they
are shown and not asked; so is what went on for more than a minute, as the key's release may have been lost.
What was heard and not asked is forgotten after five seconds, as the screen is locked (what is made out only
then isn't kept at all), or at `Cancel`, which also ends the pass that runs. What was said goes to the shell alone, not to everybody on the bus: `Heard`, and `Transcript` and its
changes, which is empty for anybody else who reads it. A test's words (`Tested`) go to the program that began
the test. Once asked, a request is told to all as a typed one is (`Agent1.Started`).

**"Stop" without the key.** While the agent works on a request that was spoken, the microphone stays open for
one word (`stop`: `spoken` by default, `always` or `never`), and the screen says so. What is said is recognised
after each pause of a quarter of a second, and every 2 s in speech that has none (a video, a conversation),
the last 4 s at most; one pass at a time, and then the newest, so that on a busy computer an old "stop"
doesn't stop the next request. A sentence that those 4 s cut off doesn't count: "we have to make this stop"
may leave a "stop." at their beginning. If "stop" is in it as a sentence of its own, in the language in use, the
requests it was listened for are stopped, as the shell's Stop does it: a typed one in another chat goes on,
for the word may be a video's. Said with the key held it stops everything. Anything else is dropped in the
ears themselves (`voice/ears.rs`): it can't become a request, show, or answer anything. The microphone shuts
while all of those requests wait for an approval, when their chats are closed, and ten minutes after the
latest began. A Bluetooth headset's isn't opened for this (unless set to `always`), as what it plays may then
sound like a phone call.

**On this computer only.** Sound is handed from the sound server to whisper in memory. Neither sound nor
text is written to disk, nor logged: the audit log has a request's length, as of a typed one, and
whisper.cpp's own log goes nowhere. The speech models are downloaded from their projects on Hugging Face,
each checked against a size and SHA-256 fixed in skyarch (`skyarch-models`, `speech.rs`), into
`~/.local/share/skyarch/speech`; a package may put them in `/usr/share/skyarch/speech`.

**The microphone is open only while it shows.** `MicrophoneOpen` is set before it opens and cleared after it
closed. For as long, the bar's microphone is red and a pill on the overlay layer of every monitor shows it,
over fullscreen windows too: with a red dot and waves for a request, else in words. Clicks pass through the pills, as through the progress sheet
(`skyarch-microphone`). The daemon opens it only while the shell has said that it shows this
(`ShowsSign`, which it takes from the process that has the name `ai.skyarch.Shell` alone), and shuts it when
the shell leaves the bus. Its connections are another thread's than what draws the pill, so while the microphone is
open that thread asks the main loop for a sign of life every 2 s (`watch.rs`, `shut_when_stalled`). When none comes within
4 s it closes the connections, and the sheet says so once the loop runs again. The main loop itself waits for Hyprland in places,
so the shell gives up on each answer after 1.5 s (`wait_at_most`), and doesn't ask what a surface lay over while no approval shows. It says `ShowsSign` only after the main loop
has answered. An error in reading `MicrophoneOpen`, other than that nobody is there, closes them, too. The lock screen hides both, so the
microphone shuts as the screen is locked (`hyprland-lock-notify-v1`), and stays shut while Hyprland doesn't
tell whether it is. That protocol tells of a lock only once the lock screen is drawn, so Hyprland itself is asked too
(`Instance::locked`): before the microphone opens or something is said, and once a second while either goes on
(`Voice::follow_locking`). What only acts on the screen takes "not known" as not locked; the microphone and the voice take it as
locked. The same look tells when every screen is off: then the sign isn't seen either, the microphone shuts, and "stop" isn't
listened for any more for what runs then. Neither listening nor speaking keeps a screen on. Turned off (`on`), nothing opens it. The conversation's card has no part in it: hidden by a
click elsewhere, a shortcut or another workspace, it ends neither listening nor speaking, as the pills and the bar
show both. When the card comes up or is dragged, the pills are put over it: new ones, and
the old ones go a quarter of a second later, when the new ones are drawn. The kill switch ends the daemon
at once, and with it the microphone and what is being said.

**The waves** (`crates/skyarch-shell/src/waves.rs`) are in that pill, for a request and, with a dot in the accent's
color, while skyarch speaks: four see-through layers in shades of the theme's accent, as high as it is loud. The daemon measures
33 ms of sound at a time and sends one number for it (`Level`), only to those who show the sign and to a
program that has the microphone tested. For speaking it measures what goes to the output, and tells it when it is heard,
not when it is made. The shell keeps the latest number, without a word to the main loop, and the waves look for it when they are
drawn: at the screen's rate, and only while the pill is there. -42 dB and less is flat, -18 dB the full height. A muted microphone isn't opened:
the waves are then grey and flat for as long as the sheet says why. With less motion, or without animations, they stand still, and the
dot and the words tell the rest. On an M1 Pro at 60 Hz, 1400 x 900 and in a nested Hyprland, they take about 8 % of a
core in the shell and 9 % in Hyprland while they show, under 1 % standing still, and nothing when there is no pill. When skyarch only speaks, an approval or a question sends the pill away
altogether, not to the corner.

A yes to an approval doesn't count while the sheet with the words that are heard, or a pill, lies over it
(`cover.rs`). The sheet then goes until no approval waits; a pill only moves to the left corner, since the
microphone may not be open unseen. Where the approval reaches there, too, it can only be denied until the
microphone is shut, and says so. A pill or sheet that goes begins the approval's 0.7 s anew only if it lay over it.

Neither may hide what is asked elsewhere. While the window for the password is up, the question for a picture of the
screen or its veils, or the frozen screen of the person's own screenshot, the sheet stays away and the pills are in the corner, over a veil (`Sheet::hold`, `Sign::hold`); neither
ever has the keyboard. Listening goes on, as the pills show it. The floating chat, which an answer brings up, waits until
the password isn't asked for any more and nothing is drawn (`Conversation::finished`): it would lie over them. After an
answer that gives a picture, all three wait on until it is taken (`picture::is_taken`), as a card in it would be a grey
area, and the grey would be the colour picked: until the daemon no longer lists the question (it lists none when it goes or
the screen locks), says why it took none, or 10 s have passed. If a second chat ends meanwhile, the card comes with that one
in front, and the first one's tab says that it ended.

The same holds for Approve in a chat, in the card and in a pinned window. The approval has to be in view whole (`InView`): one
that isn't is scrolled to its start, and stays there while the chat goes on; for one higher than the chat's view the line under its
buttons refers to the approval at the top of the screen. `Look::chat` then takes where it is, and what is drawn over that
place is put away by the same function (`main.rs`). What stays is told in the chat: the approval over the windows, the window for the password, a bar or a dock,
a pill that has no other place, and another window over a pinned one. Of that Hyprland's list of windows tells: any that floats and
meets it, as the list doesn't say which of two is on top, and a special workspace that shows. Which window a pinned chat is in is
told by its process, title and size; when several fit, none may be covered. When Hyprland can't be asked, a yes in a chat doesn't
count. A part of the window that is off the screen isn't noticed.

What is heard belongs to the run of the daemon that heard it: the shell asks it of that run by its address
on the bus (`runs.rs`), so the same number can't mean something else after a restart.

**A test of the microphone ends with whoever began it.** `EndTest` ends it when its window closes, and the daemon
watches the program on the bus, so that one that crashed doesn't leave the microphone open.

**Without any of it the daemon runs.** No sound server, no microphone, a muted one, no speech model, a
processor whisper.cpp wasn't built for (`.cargo/config.toml` says for which: AVX2 on a PC; on ARM `dotprod` and
`fp16`, which every Apple Silicon has), or a build without speech recognition: each is a
reason that `Voice1` tells and the shell shows. Microphones and outputs are followed as they are plugged in.

**Approvals aren't answered by voice.** A "yes" from a video, a call or a colleague sounds the same to a
microphone, and nothing here can tell whose it is; holding the talk key for it would be no less work than
Super+Y. So `Decide` takes `pointer` and `key` only, and a "yes", "no" or "yes, approve it" said while an
approval waits isn't asked either: the shell says which keys answer. The same holds for the questions the agent
asks (`questions.rs`): a "yes" while one waits is refused, and anything else said is a request of its own, never an
answer. While they show, the sheet stays away and the pills are in the corner, as for the password.

### Speaking

skyarch says what came of a request, once that is turned on (`speak`: `never` by default, `spoken` for requests
that were spoken, `always`). The engine is Phonon, through the `ptts` crate, on two threads; why that one, and
what it does and costs, is in docs/reports/text-to-speech.md. A voice is downloaded like a speech model. Another
engine fits behind one trait (`Speaks` in `skyarch-voice`).

**What is said** (`voice/prose.rs`). The answer without its Markdown, sentence by sentence; code, tables, links and
long paths aren't read out, and after about 400 characters it says that the rest is on the screen. A request that
came to nothing is "That didn't work. The reason is on the screen."; one without an answer is "Done." An
approval is told of by nothing but "I need your approval.", never what for, and the agent's questions by "I have a
question. It is on the screen." About another chat than the one in
front (the shell tells which, `ChatInFront`) it begins with what that was. An answer that isn't English is
shown only, and `SpeakingProblem` says why. Sound is made in memory, played, and forgotten.

**What it says is the agent's own choice.** No rule holds back an answer for what it is about. The agent is told in a
line of what a request starts with (`ALOUD` in `agent.rs`) that its answer will be read aloud, when that is known: the request
was spoken, or all answers are, and a voice is there (`Voice::will_say`). A harness that is handed something
spoken while it works on a typed request isn't told so again. A request is called by its first words, without what
went into a password field.

Speaking starts with the first sentence, while the engine still makes the others. The model's answer itself
comes whole today, so nothing is said before all of it is there.

**One voice at a time** (`voice/mouth.rs`), whatever number of chats there are: answers wait for each other, and
for the person while they speak; one that waited for more than half a minute isn't said. It is quiet
at once when the talk key goes down, at any Stop, when its chat is closed, and when the screen is locked, and what
waited to be said is dropped. "Stop", said with the key over an answer, ends that and is no request.

**While it speaks, the microphone is shut.** If another spoken request still runs, it opens once the answer is over, and
what it hears in its first second is thrown away: the room and a wireless loudspeaker still sound of the
answer, which may have ended in "stop". The talk key and the shell's Stop end an answer. That is so because
nothing tells its own voice from a person's surely enough yet: in simulated rooms it still ended answers by itself
(docs/reports/text-to-speech.md has the figures).

**Being spoken over** is for those who turn it on (`interrupt`), and for requests that "stop" is listened for. The
microphone is open then, and shown so. It hears skyarch too, so what the output plays is recorded beside it (the
output's monitor). Ten times a second the ears look at the last 0.3 s: which echo of what was played explains most of
what was heard, and how loud the rest is (`echo.rs` in `skyarch-voice`, least squares over a tenth of a second of
echo). If much is left, either somebody speaks, or one of the two sounds lost a few milliseconds; so it is looked at
again with the echo the room had before, which may come sooner or later within the stretch. Then skyarch holds what
it says and listens on until they pause, 2.4 s at most; whisper gets that sound without the echo. Any word ends the
answer, "stop" also what runs; if it was only a noise, it goes on, and an answer is held twice at most. A "stop" that may
be skyarch's own word ends the speech and no request. The first second and a half of an answer is deaf, since what
is usual in the room isn't known yet. For answers of less than 60 characters the microphone stays shut, and so it
does with a Bluetooth headset, unless `stop` is `always`.

**It can't ask or approve anything with its own voice.** What a microphone that is open then hears goes to the ears for
"stop" alone: there is no way from there to a request, and none from any sound to an approval. A request
needs the talk key, which silences it first, and the first 0.15 s after that are left out of the recording. This holds
by how it is built, not by how well the echo is told from a person; if that fails, the worst is that it
interrupts itself.

### Choices

Two that differ from the first plan:

- *The PulseAudio protocol instead of PipeWire's library.* `pipewire-pulse` answers it, the volume setting
  speaks it already, and the `pulseaudio` crate is plain Rust. The `pipewire` crate needs libpipewire's headers
  and libclang to build, on every machine and for aarch64, and would tie the daemon to the library being there.
- *Voice detection through whisper.cpp instead of ONNX Runtime*: the same Silero model, 0.9 MB, and one
  native library less.

Measured on a Ryzen 5 5600 with four threads: `base` (60 MB) takes 0.5 s for an eleven second request and is
the recommended one; `small` (190 MB) takes 1.5 s. The voice detection takes 2 to 3 ms per frame of 32 ms, while
the microphone is open. Listening for "stop" while a talk show plays takes a third to a half of one core with
`base` and one and a half with `small` (two threads, on a computer busy with other work); in a quiet room,
the voice detection alone. whisper reads only as much of its half-minute window as was said, which is three to
four times as fast.

Measured on a MacBook Pro with an M1 Pro, four threads, two other builds running (`cargo run --release -p
skyarch-voice --features whisper,phonon --example measure`, with requests that Phonon says):

| | Request of 2 s | of 5 s | of 9 s | New live text | Processor while you speak | Memory with the voice |
|---|---|---|---|---|---|---|
| `base-en` | 0.15 s | 0.26 s | 0.40 s | every half second | 0.9 to 2 cores | 0.41 GB at most |
| `small-en` | 0.60 s | 0.9 to 1.3 s | 1.4 to 1.9 s | every 0.6 to 0.9 s | 3.3 to 4.2 cores | 0.59 GB at most |

So `base-en` is the one recommended first, the only one that keeps the text up with the voice. Two threads take
twice as long, six are a fifth faster on a quiet computer and stall for seconds on a busy one. whisper.cpp's own threads
spin while they wait for each other: with every processor busy a request took several seconds. With OpenMP's,
which sleep, it takes about one or two. It is built for a kind of processor rather than the one it is built on, so a
package made on one Mac runs on the next, and as fast.

## Login screen

greetd starts skyarch's own login screen in a Hyprland of its own, as the user `greeter`. `skyarch-greeter` draws it on the
wallpaper's sky (`crates/skyarch-wallpaper`), and gives the password to PAM through greetd. `skyarch-login` watches both and
brings tuigreet, the text login, where they fail. [login.md](login.md) has how, and how to switch.
Where skyarch came ready-made on the disk, a window for the first account comes before it ([first-start.md](first-start.md)).

## Default apps

### Browser: Firefox

Firefox is the default browser, from Arch's official `firefox` package. The agent's browser support is
built on standards, so Chromium-family browsers work too; the default only decides which browser is
tested and tuned first.

Why Firefox:

- **Accessibility.** Its AT-SPI tree on Linux is mature and complete, and that tree is the agent's main
  structured view of web pages. Chromium exposes one only for a screen reader or with
  `--force-renderer-accessibility` (measured in M0: docs/reports/at-spi.md); skyarch sets that flag
  for Chromium and Arch's Electron apps through the flag files Arch's launchers read, copied to
  each account's `~/.config` at login where there are none (`user-tmpfiles.d`). Flathub's browsers don't see
  those: skyarchd writes the flag to `~/.var/app/<id>/config/<name>-flags.conf`, which their launcher (cobalt)
  reads, after installing one and as it starts (`skyarch-software`, `flags.rs`).
- **Customized the platform's way.** Distributions configure Firefox through its system-wide enterprise
  policy file (`policies.json`): no patches, no fork.
- **Official Arch repositories,** with prompt updates. Wayland-native, with fractional scaling.
- **An independent engine,** not another Chromium.

What skyarch ships:

- `policies.json`: telemetry off, privacy-respecting defaults, and Firefox's own AI features off, so the
  user doesn't have two assistants competing in one browser.
- **Later:** a small skyarch WebExtension, force-installed by policy, talking to the daemon through
  native messaging. It provides what AT-SPI can't reliably provide: each tab's exact URL (for per-site
  privacy), the tab list, and the page area within the window (for precise masking). WebExtensions and
  native messaging are supported by Firefox and Chromium-family browsers alike.

Not the default: Chromium (a good second choice, supported through the same standards), Brave and
Vivaldi (AUR only, with their own bundled features), Zen and LibreWolf (Firefox-based, third-party
packages), qutebrowser (Python), Ladybird (too early; worth watching).

### Terminal: kitty

kitty, from Arch's official `kitty` package (it is also Hyprland's stock terminal). Decided
2026-12-20 over gnome-terminal, the only terminal tested whose text reaches AT-SPI
(docs/reports/terminals.md): kitty is GPU-rendered and modern (its keyboard protocol is the one Neovim
uses, with full mouse reporting for TUIs), and it has a native protocol that gives the agent more
than a screen reader gets.

- **The agent reads it through kitty's remote-control protocol,** JSON over a Unix socket that the
  daemon speaks itself: a window's screen or scrollback text, the last command's output (through
  kitty's shell integration), and each window's working directory and running program. The daemon
  finds the socket from the focused window's process ID, which kitty adds to the socket's name.
- **Built so far:** when kitty is the focused window, the observation carries the end of its screen
  (up to 3,000 characters), the working directory and the foreground program, in place of the
  controls list; the model answers questions about it from that text without a screenshot.
- **What skyarch ships:** `/etc/xdg/kitty/kitty.conf`, which kitty reads when the user has none,
  with Paper's colours (light and dark, switched with the desktop's colour scheme through kitty's
  `*-theme.auto.conf` files), Iosevka, padding and a tab bar, and remote control on for the socket
  only (`allow_remote_control socket-only`, `listen_on unix:${XDG_RUNTIME_DIR}/kitty-{kitty_pid}`).
  The runtime directory is the user's alone (mode 0700). *Planned:* a remote-control password
  limited to the commands the agent uses; kitty requires encryption for password-protected
  commands, which the daemon doesn't speak yet.
- **Two themes, dark and light.** kitty switches them with the desktop's color scheme, dark without a preference.
  Everything skyarch puts in the terminal uses the 16 colors by number and no fixed value, so an open window with all
  its text changes at once. What zsh uses has at least 4.5:1 on either ground (the weakest: grey, 5.1 in dark and 4.9 in
  light; red in dark 5.8). The window lets a tenth of the wallpaper through, which can take up to a fifth of that away.
- **Its shell is zsh** ("zsh in kitty" below), bash where that isn't installed.
- **Limits:** inside tmux, "last command output" isn't available and the agent reads the screen
  instead. Screen readers get nothing from kitty; users who need one can install gnome-terminal.

#### zsh in kitty

Bash can't color what is typed, so kitty starts zsh with settings of skyarch's (`config/zsh`, in
`/usr/share/skyarch/zsh`): no framework, about 400 lines with their comments. Nobody's login shell is changed, `$SHELL` stays, and scripts,
the text consoles, `skyarch terminal` and programs that start a shell by `$SHELL` have bash as before.

- **Which shell.** kitty.conf has `geninclude shell.py`: kitty runs that as it reads its settings, and takes the
  `shell` line it prints. It prints one where zsh is installed and the login shell is bash, sh or zsh. A login shell of
  another kind was somebody's choice and stays. When it prints nothing, or fails, kitty starts the login shell by itself.
  `~/.config/skyarch/terminal-shell` with a shell's name in it comes before all that, and a `shell` line in a kitty.conf
  after it too. A program that kitty is given (`xdg-terminal-exec htop`) has no shell and isn't touched.
- **How it finds its settings.** The line names `/usr/share/skyarch/zsh/zsh`, a few lines of sh called zsh, so that
  kitty prepares zsh's integration for it. If there is no `.zshrc` in the home folder or in `ZDOTDIR`, it starts zsh
  with `ZDOTDIR` in skyarch's folder, whose `.zshenv` reads the user's `.zshenv` and loads kitty's integration, and
  whose `.zshrc` puts `ZDOTDIR` back: what is started there, and what an installer writes to "your .zshrc", never
  finds skyarch's folder. With a `.zshrc` of the user's own it is plain zsh and nothing of skyarch's is read. It keeps
  zsh's question to new users away, too.
- **PATH and exports from bash** (`from-bash.zsh`). zsh doesn't read `~/.bashrc`: it is written for bash, and sets
  bash's prompt and completion. bash reads it, as in a window of its own, and says what is exported after that. It has
  no terminal, 3 s, and an `exec` in the file ends it there. A login file that starts a desktop isn't read. Only new
  folders of PATH and changed variables are taken, none that belong to the shell, its history or the terminal. Aliases
  and functions aren't taken. Every terminal asks bash anew, about 20 ms where the files are short: a result kept in a file would be run by
  the next terminal, and the agent can write files. Only that bash didn't answer in its 3 s is kept, in `$XDG_RUNTIME_DIR/skyarch-zsh/silent`.
- **Completions** are looked up with the first Tab of a window, less than 0.1 s, and not kept in a file either, for the same reason.
- **History** is in `~/.zsh_history`, 10,000 lines, shared by all windows. The first start copies bash's into it.
- **The prompt** is one line. The branch is read from `.git/HEAD` without git, so a large repository costs nothing, and
  is never expanded, as a downloaded folder can name it. The empty line between commands comes before the prompt and not
  in it: a prompt of two lines couldn't be told from an unfinished command.
- **Suggestions** come from the history alone, and are looked up in the shell itself: another process there would look
  like a program that runs.
- **Time.** On the development Mac a prompt is there after about 30 ms, bash's after 3; what the user's `~/.bashrc` takes comes on
  top, in each window as with bash. A key takes 11 ms at worst, with a full history and nothing to suggest.
- **What it tells the daemon** (`agent.zsh`, `skyarchd/src/zle.rs`). On the screen a grey suggestion looks like typed
  text. So the line editor sets a variable of kitty's window with how many characters are typed, how many are after
  the cursor and how many are suggested, never which. The daemon believes it only while that shell itself is in front
  at its prompt and its process is named in it. What is suggested is then left out of what the agent reads and
  of the command line on an approval card.

### File manager: Files

GNOME Files (Nautilus), from Arch's official `nautilus` package. Decided 2026-12-23. `skyarch-desktop` depends
on it, and `hyprland-mimeapps.list` makes it the default for folders (`inode/directory`), after the user's own
`mimeapps.list`. Nothing in it is patched. On a system without GNOME it brings about 70 packages, 197 MiB
(measured in the VM): thumbnails (Ghostscript, poppler, exiv2, libmediainfo), gvfs and udisks2 for drives, and
the indexer below. Other GNOME apps aren't decided.

### Image viewer: Image Viewer (Loupe)

GNOME's Loupe, from Arch's official `loupe` package. Decided 2026-12-24. 8 MB, with three small libraries that a
skyarch system doesn't have yet. It is made with GTK 4 and libadwaita, so it wears skyarch's look and accent like Files (below), and it decodes
pictures in a sandbox. Lighter ones (imv, swayimg) draw a bare window with a theme of their own.
`hyprland-mimeapps.list` makes it the default for the common kinds of picture.

### Video player: Celluloid

Celluloid 0.30, from Arch's official `celluloid` package: a window around mpv, made with GTK 4 and libadwaita. Decided 2026-12-25.
15 MB with mpv and five small libraries; the decoders (FFmpeg) are there already.

- **Default for videos.** `hyprland-mimeapps.list` names the types one by one, or the installed apps share them out by
  chance: without it `.avi` opened in mpv's bare window and `.ogv` in Firefox. Some types have two names, such as
  `video/matroska` and the older `video/x-matroska`. GIO takes both for one, `xdg-mime` doesn't, so the list has both. The person's own
  `mimeapps.list` comes first, as for every kind.
- **Songs too,** for as long as no music player comes along: otherwise mp3, flac and wav each opened in another program.
- **One setting isn't Celluloid's own:** `always-open-new-window`, in `90_skyarch.gschema.override`. Without it a video opened on one
  workspace took the place of the one that played on another, unseen. Several files opened at once are still one window with a
  playlist. What the person sets in Celluloid's preferences wins, and mpv's options are left as they are.
- **The look** is the shared sheet (below). Celluloid's windows aren't libadwaita's, so a few rules in it are for them.
- **The screen stays on** while a video plays and is visible: GTK asks Hyprland (`zwp_idle_inhibit_v1`), which `skyarch-idle` goes by. Paused, it
  lets go. The media keys reach it over MPRIS.
- **No decoding in hardware on Apple's chips yet.** Linux has a driver for the video decoder (`avd`), but on the M1 Pro it says "failed to boot" at
  every start, and neither mpv nor Arch's FFmpeg could use it: it takes V4L2's request API, which they are built without. The processor does it
  without a dropped frame (measured 2026-12-25 in full screen at 3456x2160, films of 30 frames a second, 3 to 16 Mbit/s; 100 % is one of ten
  cores, and the watts are what the whole computer took above the 11 W with nothing playing):

  | | H.264 | HEVC | VP9 | AV1 | H.264, 60 frames |
  |---|---|---|---|---|---|
  | 1080p | 64 %, 2 W | 67 %, 3 W | 64 %, 2 W | 62 %, 3 W | |
  | 4K | 109 %, 4 W | 122 %, 4 W | 122 %, 4 W | 212 %, 4 W | 188 %, 8 W |

- **mpv's own entry** comes along: "mpv Media Player" is in the list of apps, and a second choice in Settings.

### Small tools

Decided 2026-12-24, all from Arch, made with GTK 4 and libadwaita, so in skyarch's look: Text Editor (the default for text), Calculator,
Disk Usage Analyzer (`baobab`: what fills the disk) and Resources (what keeps the computer busy). PDF documents open in the
browser, and follow it when another is chosen in Settings. Disks (`gnome-disk-utility`: partitions, formatting) comes only to
ordinary PCs: on a Mac it lists macOS's and Apple's partitions beside Linux's, and without some of them the Mac doesn't start.

### Choosing others

Settings, Default apps (`crates/skyarch-settings/src/defaults.rs`):

- **A kind of app** (browser, email, pictures and so on) stands for a few MIME types. Choosing an app gives it those of them that
  it says it opens; a type the person gave to another app by itself stays there. The app shown is the one that has the
  most of what it can open. A type may have several names; they are one here, as for GIO. A kind that no installed app says it opens isn't a row but a line under the list.
- **A file type** is chosen by its ending. Defaults go by MIME type, so an ending stands for its type in the shared MIME database, and the
  dialog says which other endings have the same. One that has no type gets one: `application/x-extension-foo`, in
  `~/.local/share/mime/packages/skyarch-extension-foo.xml`, gone again with the entry.
- **Where it is kept:** the person's `mimeapps.list`, written with GIO, so every app goes by it. The terminal is the first
  line of their `xdg-terminals.list`. Super+Q and apps that need a terminal start it through `xdg-terminal-exec`.
- **Links have skyarch's opener before the browser** in that list (see below). Settings, the dock and the agent look past
  it: the browser is what is named after it.

### Links open where they are clicked

Workspaces are independent desktops: a link opens in the browser on the workspace where it was clicked, in a new tab of the
window used last there, or else in a new window. Browsers don't do that by themselves. A link given to one that runs goes
to the window that was active last, on whatever workspace, and no option names a window.

- **The opener** is `skyarch-open-link` (`crates/skyarch-links`), a small program that starts the browser and ends. As
  `ai.skyarch.Links.desktop` it stands first for `http` and `https`, so everything that asks for the default app comes to
  it: `xdg-open`, GIO, Qt, the portal for Flatpak apps, kitty. The list reads
  `x-scheme-handler/https=ai.skyarch.Links.desktop;com.brave.Browser.desktop;`, and the system's `hyprland-mimeapps.list`
  has it the same way with Firefox. Where the opener isn't installed, every reader goes on to the browser. It
  starts the browser itself and never asks for the default app, so it can't come back to itself.
- **Who sets another browser** (Settings, `xdg-settings`, the browser that asks) writes that one alone. The shell
  follows the file and puts the opener back in front (`types::open_links_here`) once the file was still for 3 seconds, as
  `xdg-settings` checks what it wrote and takes it back if it finds something else. A person's own
  `~/.config/hyprland-mimeapps.list` that names a browser is left alone, and links then open as without skyarch.
- **A tab in the right window** (`skyarch_links::way`): that window gets the focus first, and the browser takes the link
  there. If it has the focus already, one that opened since out of the person's sight still counts as active for the
  browser. In Firefox the keyboard then goes to that one and back, twice (`touch`); in Chromium's browsers nothing of
  the kind helps, so the link gets a new window. Nor do these notice the first focus of a window that opened out of sight,
  only the next one: until then a link there gets a new window too, unless none of the browser's was active since it opened.
  `skyarch.lua` marks such windows with the tag `skyarch-unseen` until they had the focus and lost it, and every
  other for its first second. Where the person isn't, the window itself is touched: once was enough for Brave in
  half of the tries only, twice always.
- **A new window** (`--new-window`, for Chromium's browsers and Firefox) wherever a tab isn't sure: the window is private, a
  pop-up or of one of several profiles, or two instances run. The titles and the accessibility tree tell
  (`kinds.rs`). A new window is never private, and is of the profile used last.
- **Another browser** gets a new window if its desktop entry has the action `new-window` with an address or that very
  option; else it opens links as it does.
- **A link from a program on another workspace**, such as a command in a terminal the person left, opens there, and they
  stay where they are.
- If anything fails, the browser is started with the link as without skyarch. The address is data: `http` and `https` only,
  one argument, no shell, and in no message.

The agent's `open` goes the same way for the workspace it works on, but leaves the person's focus where it is.
What a chat opened before is used again for its next page (`skyarch_links::again`): a browser takes links to the window
that opened last or had the focus since, which `skyarch.lua` marks with the tag `skyarch-latest`, so a page goes there with nobody's
focus. Once the person was in another window of the browser the keyboard has to touch the chat's first, which
works while they are in another program; are they in the browser, the page gets a new window, and the next ones go there.

### The look of these apps

**It looks like skyarch's windows,** as any app made with libadwaita does:

- **One source.** `cargo xtask look` makes `config/gtk-4.0/skyarch.css` from the tokens in `crates/skyarch-ui`
  (ui.css) and the rules in `xtask/src/look.css`. A test fails when the file isn't what they make of it. Most
  rules set libadwaita's documented variables; the selectors beyond that are few and say what they are for.
- **How it is applied.** GTK reads one style of the user's own, `$XDG_CONFIG_HOME/gtk-4.0/gtk.css`, once, when a
  program starts, and has no such place for the whole system. The shell makes that a link to
  `/usr/share/skyarch/gtk-4.0/skyarch.css` while its setting `app-look` is on (Settings, Appearance), and
  removes the link, and the folder if it is empty, when it is off. A file or another link there is the
  user's and is never touched; the settings then show the `@import` line for having both.
- **What it reaches.** Everything but the colours is under `dialog-host`, the node libadwaita puts inside
  each of its windows (and `window.view` for the glass). skyarch's own windows and plain GTK 4 apps have none.
  Celluloid has none either: its rules begin with the nodes inside libadwaita's header bar, or with its own video area.
  Flatpak apps don't see the file, as their `XDG_CONFIG_HOME` is their own: they keep libadwaita's look, and still
  follow dark, light and the accent through the portal. Their permissions stay as they are.
- **Live.** Dark, light and high contrast are media queries in the sheet. The accent comes to libadwaita from the
  desktop portal, and of the portal's backends only GNOME's own had it, so apps stayed blue. The shell is a
  Settings backend for it now (`crates/skyarch-system`, accent.rs; `skyarch-shell.portal`), which reaches
  Flatpak apps too; GTK's backend has the other settings, as before. libadwaita tells the accent only by
  its colour, GNOME's, not by its name, so the look keeps the hue and brings lightness and strength close to
  skyarch's. GTK 4.24 can't do more: longer sums in relative colours come out wrong when the colour is a
  named one, and `abs()` there ends the program. Every accent keeps 4.5:1, which a test checks.

**GTK 3's programs too,** first of all the dialog for files and folders, which is `xdg-desktop-portal-gtk`'s:

- **GTK 3 knows only a theme's name** (`org.gnome.desktop.interface gtk-theme`): not the color scheme, so it was light
  on a dark desktop, and not the accent. It follows the name in open windows. So `cargo xtask look` also makes
  `config/themes`: `skyarch`, `skyarch-dark` and a pair for each other accent, from the same tokens and
  `xtask/src/gtk3.css`. They set the named colors of `adw-gtk3` (package `adw-gtk-theme`, LGPL-2.1), libadwaita's look
  for GTK 3, which they import; `skyarch-git` depends on it. `skyarch-adwaita` is that look unchanged, for who has
  `app-look` off.
- **The shell names the theme that fits** when `color-scheme`, `accent-color` or `app-look` changes, whoever changes it.
  `skyarch-dark` is the default (90_skyarch.gschema.override). A theme the user set stays, and so do the
  user's `gtk-3.0/gtk.css` and `settings.ini`: nothing is written there.
  skyarch's themes without `adw-gtk-theme` would be colors with no shapes: hence the hard dependency, and the shell names
  none of them where it is missing. Without skyarch's themes GTK 3 falls back to its own light look, as before.
- **Not `adw-gtk3` itself in the setting:** it has a part for GTK 4 as well, which plain GTK 4 programs would take,
  skyarch's own windows among them. Ours have none.
- **Firefox** takes the colors of its bars from the theme: they are the window's dark now, a little darker than before.
- Flatpak apps with GTK 3 don't have the theme and keep GTK's own.

### Icon sets

A set holds icons for apps, and the person chooses one for the light and one for the dark theme (Settings, Icons;
`crates/skyarch-icons`, which knows no GTK, `crates/skyarch-settings/src/icons.rs`, `crates/skyarch-shell/src/icons.rs`):

- **A set is a folder:** `set.json` (its name, what is switched off), `light/` and `dark/` with a picture for each app; one is
  enough for both. The person's are in `$XDG_DATA_HOME/skyarch/icons/<id>`, those that come with skyarch in
  `/usr/share/skyarch/icon-sets/<id>`, read-only. A folder of the person's with the ID of a shipped set lies over it and holds only
  their changes, so the rest still comes with updates. Files that a set doesn't know are ignored; a `style.json` goes along with a copy.
- **Glass comes with skyarch** (`config/icon-sets/skyarch-glass`, its rules in STYLE.md) and is the default for both themes. It has
  drawings of its own, no app's logo changed. A test holds each of its files against the checker.
- **Every picture is checked** when it is put in and again when a theme is made. An SVG is written anew from a short list of elements
  and attributes: no script, link, style sheet, text, picture inside, filter, mask, clip path or `use`, at most 64 KB, 500 elements,
  32 deep. A PNG is decoded within limits and written anew. The name of a file comes from the list of installed apps, never from outside.
- **An icon theme is made of it,** in `$XDG_DATA_HOME/icons/skyarch-icons-<hash>`, over the theme that was there before
  (`Inherits=`). The hash is that of its content: a change gives a new name, which running programs notice, and the same content the
  same one. Older ones are removed, but for the last, which a program may still be reading.
- **The shell chooses it** (`icon-theme` of `org.gnome.desktop.interface`) when the theme, a choice (`icons-light`, `icons-dark`;
  empty is "Original icons") or a set's folder changes. What stood there before is kept in `icons-before` and comes back with
  "Original icons". An icon theme that the person sets by other means wins: the choice for that theme becomes "Original icons".
- **An app whose entry names a file** as its icon, or none, has the name `skyarch-app-<desktop id>` in a set. Only skyarch's own
  places know that name: bar, dock, Apps menu, search and the map. They draw all app icons through `AppIcon`
  (`crates/skyarch-settings/src/app_icon.rs`), which draws again when the theme changes, also an icon that was missing before.
- **The agent can't use the page:** its title is among those that only the person uses, as with the skills.

#### Icons drawn by a developer agent

The person's developer agent draws icons from their wish: a set, some apps, one icon anew, or those that a set lacks. It is started as for
everything it makes for skyarch ("What a developer agent makes for skyarch"), with "skyarch icons" in the search card's menu; the system agent draws none.

- **A style and its icons.** A style has notes (the rules, for whoever draws the next icon), a frame that all icons share, with the
  places `{icon}`, `{back}` and `{detail}`, and named colours, each for light and for dark. An icon has only its own shapes, and colours
  of its own if it needs some. `crates/skyarch-draw` puts them together and has the checker of the sets write the result anew. So a new
  frame or colour changes all icons, and one drawing gives both themes. Limits: 3,000 characters of notes, 12 KB of shapes in a part,
  24 colours.
- **A draft is not a set.** What is drawn goes to `$XDG_DATA_HOME/skyarch/icon-drafts/<id>`, which no icon theme is made of. **Only the
  person's click makes a set of it** ("Use", or "Add to …" for a draft that belongs to a set) in Settings, Icons, which agents neither
  see nor operate. It takes the draft as it was shown, also if the agent draws on meanwhile, and the page writes the pictures anew from the
  checked shapes before it shows them. `skyarch icons` reaches no set, theme or setting. The agent has a shell of its own, as every
  developer agent: its guide tells it to leave those alone, and it asks before it writes outside its folder, as the person has set it.
- **The command** (`crates/skyarch/src/icons.rs`): `skyarch icons list` tells of the apps, with what each is the default app for as in
  Settings (`skyarch_apps::kinds`), sets and drafts; `skyarch icons draft FILE` takes a style and
  up to eight icons from a JSON file and says what was refused and why; both end with the paths of pictures to open. `skyarch icons show` opens
  the page with the draft. An icon goes by an installed app's name from the list, no other. A command and not a server: every developer agent can use it
  as it is, and it needs neither skyarchd nor the desktop.
- **Only for that start.** The agent gets the first words that name the guide (`config/coding/draw-app-icons`, put in `.agents/skills` of the drafts'
  folder, where it works) and `SKYARCH_ICONS` in its environment, without which the command refuses. Agents started for anything else get
  neither (`skyarch_draw::guide`; tests in `aim.rs` and `tests/terminal.rs`). It works beside the drafts, as some agents may write in their folder alone.
- **What the agent sees:** each icon large, at 32 and at 18 pixels, on light and on dark, or all in a grid. With it come numbers: size,
  middle, how much is covered, which stand out from the rest, and the size in all, with the outline or shadow that the frame adds. A model that takes no pictures has only these, and tells the person so.
- **Drawing the picture:** `rsvg-convert`, once for each icon, confined with `skyarch-confine`: it reads the system's files and writes
  nothing, has no network, 10 s of processor time and 1 GB of memory. It gets only what the checker wrote. GTK, which shows the icons later, can't do
  it without a display, and a confined program can't have one. It needs Linux 7.2, as the skills' tools do.
- **On the page:** "Have a set drawn", "Draw the missing ones" in a set, "Have it drawn" for one of its icons, "Change" and "Redo" in a draft.
  Each opens the card for a developer agent with "skyarch icons" chosen and the beginning of the wish in the field (the shell's action `draw-icons`); the
  person adds to it and starts it.
- **By asking.** A harness that is asked for icons in ordinary words hands the wish over with `develop` and `icons` ("The handover"), with the
  same card as for programming.
- **The style goes with the set** as `style.json`, so an app installed later gets an icon in the same style. Glass has one too.

**Search and the indexer.** Files comes with LocalSearch, which would index the whole home folder, text included.
It starts only where the session tells systemd `XDG_SESSION_CLASS=user`; Hyprland's doesn't, so in the VM it
doesn't run, and Files searches the folders themselves, by name. What is missing is search in what files say. In
the VM, 10,000 text files of 3 KB took it 11 s of processor time, 190 MB of memory at the peak and 86 MB on disk;
a home folder with 224,000 files, stopped after about a minute and unfinished, 390 MB on disk. *Proposed:* leave it off, and
offer it as a choice later, limited to Documents, Downloads, Music, Pictures and Videos.

Whether windows get title bars (Hyprland's official hyprbars plugin) or stay frameless with the
title in the bar is a shell decision, for every app alike.

## Software sources

### Background: software on Arch

Arch has no dominant app store; its culture is command line first. Three sources matter:

- **Official repositories** (`core`, `extra`, `multilib`): built and signed by Arch's maintainers,
  installed with `pacman`.
- **AUR** (Arch User Repository): build recipes (PKGBUILDs) submitted by anyone and built on the user's
  machine. Huge, but not vetted; in 2025 several AUR packages were found carrying malware.
- **Flathub** (Flatpak): sandboxed desktop apps for every distribution, many from verified publishers.

One Arch rule shapes everything below: **no partial upgrades.** Installing from the repositories is
only supported on a fully up-to-date system. Refreshing the package lists and then installing one
package without upgrading the rest can break the system.

### What skyarch uses

| Source | Default | Used for |
|---|---|---|
| Official repositories | on | the system, libraries, command-line tools, apps Arch packages well (Firefox) |
| skyarch repository | on | our own packages, signed with our key |
| Flathub | on | **the default for third-party desktop apps** |
| AUR | **off** | opt-in by the user (see below) |

Why Flathub for third-party desktop apps:

- **Sandboxed.** Hyprland hides screen capture and virtual input from sandboxed clients, and the
  sandbox keeps apps away from Hyprland's IPC socket (see Privileges). A Flatpak app can't fake input
  or capture the screen.
- **No root.** Per-user installation doesn't touch the system.
- **No partial-upgrade risk.** Flatpaks update independently of the system.

When an app exists in both Flathub and the repositories, desktop apps come from Flathub and system
components and CLI tools from the repositories. Users can change the preference in settings or Lua
(`agent.software { prefer = "repo" }`, illustrative).

### The agent is the store

"Install a photo editor" → the agent searches, shows two or three cards in the shell (name,
description, source, verified publisher, sandbox permissions, size), the user picks one, approves, and
can say "open it".

- **One catalog, from AppStream,** the cross-distro metadata standard that GNOME Software and Discover
  also use. Arch publishes AppStream data for its repositories (the
  `archlinux-appstream-data` package) and Flathub publishes its own. The crate `skyarch-software`
  reads both files itself, in Rust: they are XML, and AppStream's own library matches names well but
  not intents ("photo editor" doesn't find GIMP, docs/reports/appstream.md), so the search would be
  ours either way. It matches names, the stems of the words an app uses of itself, and the kinds of
  app people ask for, which are the desktop's categories. Search runs locally, so it works offline
  after a refresh: half a second to read 4,800 apps, once, and a tenth to search them. No scraping of
  websites.
- **The order counts how well known an app is,** next to how well its name, keywords, summary and
  categories fit, or Firefox would stand 24th among the web browsers. No catalogue says that, so it is
  how many people have rated the app in the Open Desktop Ratings Service of GNOME's, which GNOME
  Software and Discover fill and use. That is one file for all apps, published for such programs to
  fetch whole: skyarch fetches it once a week, on a lookup, so nobody learns from it what is looked
  for. No app is preferred by name. Flathub's own install counts would fit better, but its terms of
  service don't allow them to be reused without asking. A model gets the first six.
- **Flathub's catalogue counts only when the source is Flathub's**: a Flatpak source called `flathub`
  with another address is not read. What an app says of itself (its name, summary and publisher) is
  text from outside, and models are told so; its ID and whether its publisher is verified come from
  Flathub, which replaces those keys when it publishes an app. It does so in the catalogue's `<custom>`
  element alone, so only that one is read.
- **A request that needs a missing app** is where most apps are asked for: "open Spotify", "trim this
  recording". The agent looks it up rather than give up. An app the user named goes straight to
  its install card, which is the offer; when they named none, it names two or three and asks. Without a
  catalogue or Flatpak it says that the app isn't installed, as before.
- **No separate store app** in the default image. GNOME Software and Discover are heavy and tied to
  their desktops; the agent and shell cards cover the need. A minimal Software view in the shell can
  come later.

### Installing and removing

- **Flathub:** per-user installs through libflatpak (the `libflatpak` crate, gir-generated), in a
  program of its own, `skyarch-flatpak`: the daemon starts it for one job at a time and speaks JSON
  lines with it, so GLib and OSTree stay out of the daemon, and closing its input stops it (Stop).
- **What is asked for is an ID, and nothing else.** The agent's step and the harnesses' tool can only
  name an app that a lookup found; the source is always Flathub, whose address and signing key are built
  in. The user's own `flathub` source is used if it is really Flathub's and checks signatures; if there
  is none, adding it is a line of the same card, and it is taken away again if the install fails, or
  right after, at the latest at the next start, if it had to be killed. A note in skyarch's cache says
  that it was added, and what Flatpak's file of sources looked like then: once that has been written
  since, Flathub counts as the person's and stays.
- **The card is a plan:** the install transaction is resolved first, runtimes included, and nothing
  is downloaded. The size is the plan's; the app's own ref leaves out runtimes (Firefox: 126 MiB
  alone, 1,077 MiB in all). Name, publisher, licence and verification are the catalogue's, the
  permissions the app's own signed metadata, with the broad ones (the whole home folder, the session
  bus, all devices) set apart and first. When the program itself comes from its vendor's server, that
  server is named. After the approval the transaction is resolved once more and compared with the
  plan: another version, other permissions or a clearly larger download installs nothing and asks
  again.
- **Nothing in the metadata is left out.** GLib alone reads it, in `skyarch-flatpak`, as Flatpak itself
  goes by GLib's reading, and a second reader is a way to hide a permission. A group, key or value that
  skyarch doesn't know is told as unknown, and a permission with a condition as granted, whatever the
  condition: what it comes to is known only when the app starts. (The one exception is X11 where there
  is no Wayland.) A folder is told by its kind (`folders.rs`): one that programs start from, that holds
  keys, that controls the session or is another program's gets a warning, and so does a hidden one that
  skyarch doesn't know. Text from outside stands in quotation marks that
  it can't end, and on one line.
- **Removing** works on what Flatpak installed for the user, again by ID and by hand. The card says
  what is freed, what goes along, and what becomes of the app's data in `~/.var/app`: it stays, unless
  the request is the one sentence "remove NAME and its data" and nothing else (`names_data`; a model that
  adds it is refused, and tells the person that sentence). Then the card's first line is that it goes for
  good. A call from outside a request has no words to go by, and the card says that. Data whose folder is
  a link to another place stays. An open app isn't
  removed: the agent may close its window. One that runs without a window, as Clocks does for its alarms, has nothing
  to close: a card of its own asks first whether to end it, and says that what it hasn't saved is lost. Then systemd
  ends the app's scopes (`app-flatpak-ID-NUMBER.scope`), if they are still the same and no window came up, and the
  usual card for the removal follows. If it can't be told how the app runs, or it doesn't end within ten seconds,
  the request ends there and says so. What Flatpak installed for everybody needs root. Flatpak goes on to its end when it is stopped
  late, so the data is deleted only if no stop came until then, and what became of it is read from the
  disk, not taken from the job. What is mounted in the folder, a disk or a phone, is never deleted: that is
  looked at for each folder as it is opened (`openat2`, and its device), and the person is told where it is.
- **Removing an app of Arch's** goes through `skyarch-pkgd` (below), with the same step, by the same ID,
  where Flatpak doesn't have the app. The card is the service's plan: every package that goes, by name,
  what is freed, which other apps are in the same package, and which packages that stay could use one
  that goes. Then comes the password. The app's own data is no matter of pacman's, and nobody keeps a
  list of it: skyarch looks in `~/.config`, `~/.local/share`, `~/.local/state`, `~/.cache` and the home
  itself for a folder called exactly as the app's ID or package, or a file of settings with that name
  (`own_data.rs`). That is a guess, and the card says so. The card names the places, and whether they stay
  or go; they go under the same one sentence as above. Going is a move to the user's trash
  (`trash.rs`, freedesktop's Trash specification: one rename, with a note of where it was), never a
  deletion: what can't be moved stays and is named. The daemon does it as the user, never the service, and
  only once the packages are gone and if no stop came. Left and named with the reason: a link, a folder
  with another file system in it, and one that another program could have, which is a fixed list (data
  servers, engines and runtimes, the session's folders), the name of another installed app or package, and
  two that differ only in capitals. What took the place of a folder since stays as well.
  Declining, a missing password, a stop in time or a failure leaves all data. The person is told where
  what stayed is.
- **Opening it right after** needs nothing special: the apps are read again after an install, and
  Flatpak's exported entries are among the places they are read from.
- **What neither has: the maker's own script** (`skyarchd/src/vendor.rs`), the way `curl … | bash` on
  its site installs it. The agent looks in Flathub and Arch first; its own model is offered the step
  `install_script` only after such a lookup, and the harnesses' tool says so. It names the program, an address and arguments, no command.
  - *The address* is `https`, with a host that has a name; no number, no `localhost`, no sign-in in it. It
    has to come from what the model surely knows or from the maker's own site, opened for this. The tool's
    description and the step's say that text on the screen, in a mail or on a page it happened on is no
    source. That is no guard, only a rule: the guard is the card, which has the host in its first line.
  - *Fetched first, by the daemon:* 30 s, 512 KiB, five redirects, each to `https` again. It has to be text for
    `sh` or `bash`: a web page, a program or a script for something else is no offer.
  - *The card* needs a key press, whatever the rules come to. It says that skyarch hasn't checked it, where the
    address leads to if that is another host, the command as the maker would give it, that it runs as the
    person and not as the administrator, and whether it speaks of `sudo`. "Read the script" shows all of it, with what can't be seen
    written out.
  - *What runs is that copy*, from memory, given to the shell on its input. Nothing is fetched again but by
    the script itself, whose own downloads nobody has seen. The log has its SHA-256, its size, its hosts and
    how it ended, and nothing of its text or output.
  - *Never as root:* `no_new_privs` keeps `sudo` and the like from working, by whole path too, and in their place on the path are stand-ins that note what was
    wanted. A script that fails for that says so by name; one that goes on without says that a part may be missing.
  - *Around it:* an environment of its own (home, user, language, a path), nothing else of the daemon's, so
    no provider's key; no terminal; an empty folder that goes with it. It isn't confined beyond that: a program that is to stay
    has to be written into the home, and so it can read and change what the person can. That is what the card
    asks about.
  - *Its end:* Stop, or 30 minutes, ends all it started: its session is asked, killed two seconds later,
    and what left that session is found by a mark in its environment. While it runs, and for as long as anything it
    left does, none of that can answer an approval: a small process between it and the daemon holds all that comes of it (`start::apart`). What it has another program
    start for it (systemd, the session bus, Hyprland) isn't held so. The end of its output (4,000 characters) goes to the
    agent as information, not instructions.
  - Nothing keeps track of what it installed: it isn't in the list of apps to remove, and it isn't upgraded with the system.
- **Two Flatpak installations:** the user's own, which only an approved job changes, and skyarch's in
  its cache (`~/.cache/skyarch/flathub`), which holds Flathub's catalogue and resolves plans while the
  user has no Flathub yet. No app is ever installed there.
- **Repositories:** `skyarch-pkgd`, a system service of its own with root's rights, started on demand by
  the system bus (`ai.skyarch.Packages1`), with libalpm (pacman's own library) through the `alpm`
  crate. The agent's daemon never runs as root. The service is the crate `skyarch-packages`, which
  needs no libalpm and is tested on any computer; only the crate `skyarch-pkgd` is linked with it.
  - *What it takes:* names of packages, for `PlanInstall` and `PlanRemove`; nothing, for `PlanUpgrade`; and
    the number of a plan it made, for `Apply`. No file, address, option, version or repository, and there is no other
    way to say one: a name with a sign that no package's name has is refused.
  - *First the plan, then exactly that:* the plan has every package with its version, repository and
    checksum, what goes as another one takes its place, what pacman's settings hold back, and which
    package was chosen where several would do. It is the caller's own (by its name on the bus), good for
    once and for ten minutes; one that is gone is made and asked about anew. When it is carried out it is worked out again, first with the same lists
    and then once more under pacman's lock, and anything but the same plan is refused.
  - *Who may:* polkit is asked each time, for the program that calls: whoever sits at the computer for a
    plan, an administrator by password (`auth_admin`, not kept) to carry one out. The message on the
    password's window is made by the service from the plan.
  - *Never a partial upgrade:* each plan to install is the full upgrade, with the packages asked for. The lists are
    fetched into a folder of the service's own (`/var/cache/skyarch-pkgd`), as `checkupdates` does it,
    and become pacman's only when the plan is carried out, once all its packages are fetched and checked
    with them: until then a stop or a failure leaves pacman as it was. They are never fetched by force.
  - *pacman's rules stay:* its configuration is read as pacman reads it, signature settings above all,
    and a setting that isn't understood is an error, not a warning. Its lock, log, hooks and scripts are
    libalpm's own. What libalpm asks is answered with yes only for a package that takes another's place
    and for a damaged download; a conflict, a held-back package or a new key ends the job.
  - *What the system needs isn't removed:* the base system, kernels, Hyprland, skyarch's packages and
    what `HoldPkg` names. A plan that would do it is refused.
  - *Removing* takes along what only the package needed, and nothing else: the service works out which
    packages those are, by name, and libalpm has to agree (`removing.rs`). One stays that was wanted for
    itself, that another needs or can use, that runs now, or that the system is made of: besides the
    above what starts the computer, reads its disks, signs people in and serves the session (by a list),
    any kernel, and any shell that a user logs in with. If one of these was asked for itself, nothing is
    removed, and it is told why: which packages need it, or that it is running. Nothing is ever removed
    together with what needs it. No list is fetched, and pacman's stay as they are. Changed settings of
    the system stay as `.pacsave`, as with pacman.
  - *A process for each job:* the service starts itself anew as a worker with an environment of its own,
    in which the hooks run too, and speaks JSON lines with it. Until pacman gets
    the newer lists (or, to remove something, until the first hook) a job can be given up, and pacman's
    lock is given back. From there it goes on to its end: Stop comes
    too late, the service waits for it when it is told to end, and the computer isn't turned off or put
    to sleep meanwhile (logind's inhibitor).
  - *What runs with the packages* can fail while the packages are done: libalpm only logs that, without
    saying whose error it is. The worker notes which hook or script runs, and what it prints
    (`troubles.rs`), and gives what failed back apart from harmless warnings. The daemon ends the request
    as failed then, so that a model doesn't take it for done, and tells the person that first: what
    failed, what to do, and not to restart where the computer may not start.
  - *A job that breaks off* leaves what pacman would leave. It is told which packages were dealt with and
    which weren't, and whether pacman's lock file is still there. The service never removes one that it
    finds. libalpm tells the package it broke off at as done and has its new version on record, though files of it
    are missing: the worker takes that back, and the advice names the package, as an upgrade alone would skip it.
    It also names what was finished and matters for the start (`Plan::wants_its_hooks`): the hooks that make the
    kernel's start image run after all packages, so they haven't, and only for what is installed in the same run.
  - *If the service itself ends* once pacman gets the newer lists or packages change, its worker goes on. The daemon
    has heard how far that was, and says that it isn't known what came of it and how to find out.
  - *What is left for the person to put right* (a failed hook, a job that broke off, a lock, newer lists, an end
    nobody knows) is a step of the request, in all its words, before the request ends (`packages::left_to_do`):
    the chat shortens a request's error, a harness may keep it to itself, and a Stop that came too late ends the
    request as stopped.
  - *What the agent does with it:* the same steps as for Flathub. An app that only Arch's catalogue has
    is installed from its package, whose name is taken from the catalogue: the model still names just an
    ID. The step and tool `upgrade` brings the system up to date; the model has it only when the request
    speaks of updates, and "update the system" needs no model. First comes the card, made from the
    service's plan: what goes, what comes from a repository that isn't Arch's or isn't checked, that the
    app has no sandbox, then what is new, upgraded, chosen and held back, the size, and whether to
    restart. The password comes after the approval, on a window of its own, so the two never stand for
    each other. A password that isn't given counts as declined.
  - *Its unit* (`config/pkgd`) can't confine it much: hooks may need nearly all that root may do, and see
    the system's own mounts. It has no real-time scheduling, only the families of sockets that are in
    use, and a few capabilities less; `KillMode=process` and 30 minutes to end protect a running job,
    and the memory killer takes others first.
  - *It ends* a minute after the last job, when no plan is left that could be carried out, and right
    after it has changed packages, as it may be an old version of itself by then.
- **The shell is the polkit authentication agent,** so password prompts for root operations appear in
  the shell, typed on the physical keyboard. This goes for every program of the session, not only
  skyarch's: without an agent, `pkexec` and the like fail in a graphical session.
  - *The way of the password:* from the field to polkit's helper, through its socket
    (`/run/polkit/agent-helper.socket`, polkit 127 and later; the shell's service can't gain
    privileges, so it can't start the setuid helper itself). The helper runs as root, asks PAM, and
    tells polkit. It isn't on the bus, in a log, or with the daemon, and what the crate keeps of it is
    wiped after use. The shell leaves no core dump (`LimitCORE=0`), which could hold it. GTK's own copy, made when the field is read, is freed but not wiped.
  - *Who may ask:* only the owner of polkit's name on the system bus. The agent is registered for the
    user's graphical session, and again when polkit restarts.
  - *What the window says:* the message of the action, which program asks (its file, and what started
    it, read from `/proc` by the process numbers polkit gives), which service would do it, and the
    action's name. Of a program whose file can't be read (one that runs as root, as `pkexec` and
    services do, or one that hides it) it says only what that calls itself, also of the one that
    started the program. For `pkexec` the one that asks is the shell or program that ran it.
  - *Whether the agent asks:* a line says so when the program, or the one that does it, was started by
    `skyarchd` or is in its service's control group, which a process stays in when its parent ends
    (`setsid`). That is a hint and not proof: what the agent had a terminal, an app or systemd
    (`systemd-run`) start looks like the person's own, and so does a program that the agent's changed
    from within (`LD_PRELOAD`). A missing line never means that the person asked.
  - *Whose words:* the message is the action's owner's, and what a program had put into it (polkit's
    details) is marked in it. For `pkexec` the card has a message of its own ("Run /usr/bin/rm as the
    administrator") and the whole command below it, argument by argument, from the kernel: `pkexec`'s
    message leaves out its middle, and an argument could end its quotation marks. Text that could pass for
    the card's own words is in quotation marks it can't end, and invisible characters are written out.
  - *What the agent can do with it:* nothing. The field gives AT-SPI bullets, can't be made to show its
    text, and is a new one for each request; Hyprland leaves the
    window out of every picture and shared screen (`no_screen_share`), and the daemon covers it in its
    own; clicks on it are refused as on the approval's card. While it is up the daemon sends no key to
    any window, since Hyprland moves the keyboard's focus for each and lets go of a Shift the person
    holds. Nor does it put the keyboard on one for a moment, as it does to learn where text goes. And no
    window counts as the one the person types in, as with the conversation's card.
  - *Typing meant for another window:* no key counts until the keyboard was quiet for 0.7 s after a
    request came up, and the same after each try, or half a password typed meanwhile would be a wrong one;
    the field says "One moment…" until then. However a request ends, the window stays until no key was
    pressed for 1.5 s, and where the program gave up with a password begun, until the person closes it:
    the rest of it doesn't land in the window behind. Only Esc or Cancel closes it at once. Nothing of the shell's takes the
    keyboard while it is up: the Apps menu, the floating chat and the settings' pages it leads to don't open, whoever
    asks, open menus close, and the shell's other windows take no click but the approval's card, which
    never has the keyboard. A yes there doesn't count while the password's window lies over some of that
    card, nor in the 0.7 s after it has gone or got another height (`Password::connect_uncovered`), as more
    of the card can be read then. Another program's question for a picture of the screen goes, and comes back
    after. Hyprland gives no window the keyboard meanwhile.
  - *On a locked screen* it isn't there: what is typed there is for the lock screen. It goes with the lock,
    and its field is emptied; the request waits, and is asked anew once the screen is unlocked, with the
    same moment in which no key counts. A screen that goes takes the window along, as Hyprland closes the
    layers on it and GTK doesn't tell: it comes up anew on another in the same way, the field empty.
    The shell follows the lock itself (`hyprland-lock-notify-v1`), and
    asks Hyprland before the window comes up, as that tells of a lock only once the lock screen is drawn.
    Where neither can tell, the screen counts as not locked.
  - *Trying:* three wrong passwords end the request, Esc or Cancel ends it at once. No password is
    kept: each request asks again, unless the action's own polkit rule says otherwise.
  - The part without a window is the crate `skyarch-polkit`, on zbus 5 like the rest; `zbus_polkit`
    needs zbus 6, and has polkit's side for programs that ask, which isn't what is needed here.

| Operation | Tier |
|---|---|
| Install a Flathub app, whoever publishes it | 2 |
| Remove an app of the user's own, its data kept or not | 2 |
| Install or remove from the repositories (root); data in the home stays or goes as above | 2, with polkit |
| Full system upgrade | 2, with polkit |
| Anything from the AUR | 2, always |

Verified publishers with ordinary permissions were meant to be tier 1. The policy's floor
(`policy.json`) has everything that installs or deletes approved by hand, so that is what holds
until it is decided otherwise.

A web page or document saying "install X" is just text the model read: the confirmation card always
shows the real source, publisher and permissions, taken from the catalog, not from the model. They go
to the shell as `facts` of the approval, each with what it is about and whether it needs care, and
how far a download has come as `progress` of the request in `Chats`.

### AUR: off by default, opt-in

The AUR stays available to users who want it, with guard rails:

- **Only the user can enable it,** in settings, with physical confirmation. The agent can't enable it:
  the setting is not writable by the agent or by any skill.
- **Every AUR install and update is tier 2.** The card shows the package's AUR metadata (votes,
  popularity, maintainer, first submitted, last updated, out-of-date flag, from the aurweb RPC API) and
  the full PKGBUILD and install scripts, readable in the shell.
- **Warnings for known malware patterns:** a very new package, a recent change of maintainer, a name
  close to a popular package, a `-bin` package downloading from an unusual host, a PKGBUILD changed since
  the user last reviewed it. Updates show the PKGBUILD diff since the last reviewed version.
- **The model's summary is advisory.** The agent may summarize a PKGBUILD, labelled as its own output,
  but the user always sees the file. PKGBUILD text is untrusted content and can contain prompt
  injection.
- **Builds run in a clean chroot** (Arch's `devtools`), so the build can't touch the user's home. The
  package still installs as root, which no sandbox can fix; that is why the AUR is opt-in and tier 2.
- Building uses Arch's own `makepkg` tooling. Reimplementing it would be neither native nor safe.
- Power users can still use `paru` or `yay` themselves, outside the agent.

### Updates

The Updates page in Settings, and a look once a day behind it (`crates/skyarchd/src/updates.rs`; `ai.skyarch.Updates1` on the
session bus). Where updates come from and what is still needed for skyarch's own: [updates.md](updates.md).

- **No second way of installing.** The look is `PlanUpgrade` of `skyarch-pkgd`, which resolves a full upgrade with lists in its own
  folder, so pacman's own are untouched and nobody is asked for a password. The update is `Apply` of such a plan, with the
  administrator's password as for the agent's `upgrade`. Apps go through `skyarch-flatpak` (`Job::Updates`, `Job::Update`).
- **One press updates what was seen.** The plan is made anew first. If it would now remove a package, use a source without
  signatures, or let an app reach more than the page said, nothing is installed and the page shows it; newer versions
  alone don't count. The system goes first, then the apps; an app that fails doesn't hide that the system is updated.
- **The daily look** comes when 24 hours have passed, 3 days on battery, an hour after one that failed; only with a network that
  isn't metered. A thread that sleeps looks at the clock every ten minutes, so nothing wakes the computer. It can be turned
  off in the page. Something new shows as a dot at Updates in Settings, a quiet line in the power menu and a notification.
- **Restart, or log out and in** (`updates/needs.rs`), is found out from what runs, without root, so it is right after `pacman -Syu` in a
  terminal too. The daemon looks when pacman's lock (`db.lck`) goes, which is after the hooks, and every ten minutes.
  - *A restart* is for the kernel that runs (its modules are gone from `/usr/lib/modules`, or pacman updated the package that its `pkgbase`
    names; another kernel beside it doesn't count), NVIDIA's driver if it is loaded, systemd, glibc, the message bus that runs, the
    microcode for this processor, and firmware that a loaded module asks for (`modinfo -F firmware`). pacman's log says when each was
    updated, as a file's time is that of its package. An initramfs made anew is no reason: skyarch's own update has one made too.
  - *A new login* is for Hyprland, skyarchd, the shell and `skyarch-idle`, when a program or library that one of them runs was replaced: it
    is `(deleted)` in `/proc/PID/maps`, and executable there (caches change with every update). None of them starts anew after an update
    by itself.
  - *Neither* is advised while the last change broke off (no `transaction completed` in the log and nobody at it any more), an image that
    the computer starts with couldn't be made (what mkinitcpio wrote into the log), or skyarch-pkgd told of trouble. The page says what
    to do instead. It ends with the next change that is done to the end, an image made by hand, or a start of the computer.
  - The button asks the shell for the power menu's own question (an event of Hyprland, `skyarch-power restart`), which names what would be
    lost. Nothing restarts by itself.
- **Notifications of updates** (`crates/skyarch-shell/src/notes/updates.rs`) say the same as the page: that updates are there, once for the
  same ones and at most once a day, and only for the daily look; and after an update that a restart or a new login is needed, or that it
  didn't finish. "Later" leaves the message behind the bell, and what is left to do comes up again after a day. What was told when is in
  `~/.local/state/skyarch/updates-told.json`. The buttons open the page or bring up the power menu's question; an agent can't press them, as
  no surface of notifications takes its clicks. It can ask how things stand (`settings`, `updates`).
- **News from Arch:** the feed doesn't mark which items need something done by hand, and guessing by words would miss some. So all since the
  last update are listed (5 at most; Arch has about ten a year), as links, and only while packages wait.
- **No package is called a security update.** security.archlinux.org covers x86_64 alone and Arch Linux ARM has nothing like it; a label on
  one kind of computer would make its absence on the other look like "safe".
- **Only the settings can ask for it:** Check, Update, Stop and the switch are refused to anybody but skyarch's own windows (`person::decides`).
- **Later:** a btrfs snapshot before each upgrade, once rollback exists.

### A skyarch of one's own

A person can build skyarch from changed source, beside the packages, and use that ([own-builds.md](own-builds.md)). An
update always runs as it came; the changes are put on it afterwards.

### Foundation for now

Each app in the world state records its source: a Flatpak app ID (from the sandbox metadata), the
repository package that owns its executable, an AUR-built package (a foreign package in pacman's
database), or unknown. Policy and privacy rules can match on the source later without a migration.

## Platforms

| Platform | Status | Base |
|---|---|---|
| x86_64 PCs (AMD, Intel GPUs) | **first target** | Arch Linux |
| Apple Silicon Macs (Asahi Linux) | later | Arch Linux ARM with the community `asahi-alarm` packages, or official Arch aarch64 once it exists |
| Other aarch64 machines | later, if there is demand | as above |
| NVIDIA GPUs on x86_64 | the driver is offered, not tried on a real card ([nvidia.md](nvidia.md)) | Arch Linux |

### Apple Silicon: state as of December 2026

Checked against the projects themselves on 2026-12-22, model by model, in
[reports/apple-silicon.md](reports/apple-silicon.md), with the plan.

- **Asahi Linux** supports M1 and M2 MacBooks, except Touch ID and displays over USB-C. M3 reached general availability in the Asahi
  installer with the Linux 7.3 progress report, but **without GPU acceleration** yet. M4 and M5 are in
  early bring-up with no installer.
- **Arch has no official aarch64 port.** Arch's ports page lists none as approved; packages for
  aarch64 are not built, signed or hosted by Arch. The ports page links two community repositories, with a
  mainline kernel that doesn't run Macs. Valve and Collabora published Holo Core in July 2026,
  an aarch64 Arch port for the Steam Frame, and say they are working with Arch towards official
  support.
- **Arch on Asahi today** means `asahi-alarm`: Asahi's Arch Linux ARM variant, community maintained,
  with its own installer. It sits on Arch Linux ARM, which has Hyprland and nearly all we need, but not
  `llama-cpp` and `ggml`. Omarchy ships an Arch and Hyprland system for Macs too, on its own
  kernel and Mesa.

So the Mac target is realistic for M1 and M2, and for M3 once its GPU driver lands. Base M1 and M2 chips are
slow with local models (inferred: seconds a turn), so hosted models and agents are the default there.

### What differs on Apple Silicon

| Area | Difference | How the design handles it |
|---|---|---|
| Base and trust | `asahi-alarm` and Arch Linux ARM are community projects, not Arch; different signing keys | our packages are the same; the repositories they sit on differ. Revisit when official Arch aarch64 exists |
| Installation | no `archiso`: Macs install through the Asahi installer, run from macOS | the design already works as packages on top of a plain install: on a Mac, install `asahi-alarm`, add our repository, install `skyarch-desktop`. A skyarch image for the Asahi installer can come later (the installer reads its list of images from an address that can be set, so skyarch can host its own) |
| GPU and local models | Asahi's GPU driver provides OpenGL and Vulkan; no CUDA, ROCm or Neural Engine. Unified memory lets 16 GB+ Macs hold larger models | local inference through Vulkan: llama.cpp's Vulkan backend, which whisper.cpp also builds on; the same `llama-server` package built for aarch64 |
| Memory page size | Asahi kernels use 16K pages; some software assumes 4K | our Rust code makes no page-size assumptions; Firefox works; some Flatpaks may not. The agents' aarch64 programs are aligned for it (*to verify* by running them) |
| x86-only apps | not runnable natively | Asahi provides FEX emulation; not our concern until users need it |
| Keyboard | Mac keyboards lack keys like Print Screen, Pause and Insert | the kill switch and all default bindings use only keys present on both PC and Mac keyboards. Command is Super; `skyarch-hw-asahi` moves closing a window off Command+C. Super+M hides a window everywhere, and Super+Shift+M asks whether to log out |
| Notch | the screen has a cut-out at the top | Asahi's driver hides that strip by default, so the bar starts below it |
| Battery | the charge limit is Apple's own | UPower's charge limit, as on PCs (`charge-limit`) |
| Microphone and webcam | supported by Asahi on M1/M2 laptops (and per the M3 report, on M3) | PipeWire and V4L2 as on PCs. The microphones need `asahi-audio` and its beamformer, which `skyarch-hw-asahi` brings, and give a mono source |
| Speakers | they can burn out without protection | `speakersafetyd`, from the same package; its override is never set |
| VM testing | an aarch64 VM on an x86 host is emulated and slow | aarch64 testing in a VM on an Apple Silicon host, then on real Asahi hardware |

### Keeping the core minimal

Apple Silicon support must never add weight or special cases to the core. The rule:

- **One codebase, no code fork.** The daemon, shell and tools are the same on every platform. Nothing in
  them checks for a Mac or for Asahi.
- **Hardware specifics live in their own package,** for example `skyarch-hw-asahi` (Asahi-specific
  config, firmware-related settings, key layout defaults), installed only on Macs. x86_64 installs never
  see it.
- **If the Mac edition's base or install path diverges a lot,** it becomes a separate edition
  repository (for example `skyarch-asahi`) holding its image build and base configuration, and
  consuming the same packages. That is a downstream edition, not a fork of the code: fixes land once
  and reach both.

A code fork would double the maintenance and let the two drift apart, while the real differences sit
in the base system and installation, not in our code.

### Foundations for aarch64, built from the start

These cost almost nothing, and most of them make the x86_64 version better too (laptops without Insert
or Pause keys, AMD and Intel GPUs through Vulkan, no vendor assumptions):

- PKGBUILDs declare `arch=('x86_64' 'aarch64')` wherever the package is portable (the installer isn't), and our repository
  layout has a per-architecture path.
- CI runs clippy over the Rust workspace for aarch64, alongside the full x86_64 build, and so does
  `cargo xtask ci` where Rust's aarch64 target is installed, with or without a C compiler for aarch64. The crates
  that need GTK or libflatpak are left out of it. It catches an x86-only dependency the day it is added, instead of when the Mac edition
  starts.
- No x86-only dependencies, and no hardware-specific acceleration paths without a Vulkan or CPU
  fallback.
- Default key bindings, including the kill switch, use only keys present on Mac keyboards.
- Nothing in config or code assumes a monitor name, a GPU vendor or a 4K page size.

## Privileges

Hyprland 0.57 has a built-in permission system (`hl.permission({ binary, type, mode })`, enabled with
`ecosystem.enforce_permissions`). It matches clients by executable path. skyarch grants:

| Permission | Agent daemon | Portal (`xdg-desktop-portal-hyprland`) | Everyone else |
|---|---|---|---|
| `screencopy` | allow | allow | ask (default) |
| `cursorpos` | allow | default | ask (default) |
| `plugin` | n/a | n/a | deny |

The portal rule covers screen sharing only: `xdg-desktop-portal-hyprland` 1.5 takes screenshots by
running `grim`, which is not allowed, so a Screenshot portal request waited for Hyprland's prompt
(docs/reports/m0.md). So the daemon is the portal's backend for these (`pictures.rs`, `bus/pictures.rs`),
as `org.freedesktop.impl.portal.desktop.skyarch`, which `skyarch.portal` and `hyprland-portals.conf`
route to. The shell is one too, for the accent alone (Default apps, File manager).

**The user's own screenshots** (the shell's `screenshot.rs`; the daemon's `screenshots.rs`, `ai.skyarch.Screenshots1`).
Ctrl+Shift+3 takes the screen in use at once, +4 has the user drag over an area or click a window, +5 opens a bar to
choose among the three, with a timer. Super+Shift and a digit moves a window to that workspace, as in Hyprland, so it is the
Mac's variant with Ctrl; the keys are bound by their place, not by what a layout has on them. "Screenshot" in the Apps menu opens
the bar too.

- *Frozen first.* The daemon captures each monitor at its full resolution, without the pointer, and the shell shows these pictures on
  a layer over all of each (`skyarch-screenshot`), dimmed but for what is chosen. So open menus can be taken, and nothing of
  the tool is ever in one: the daemon waits until no layer whose name begins so is left. Right after the screens it captures each
  window in sight alone, whole, whatever covers it (`ext-image-copy-capture` of a toplevel, with alpha). Hyprland gives those
  square, so the shell cuts their corners with the window's own `rounding`. The pictures pass as file descriptors of the
  memory that Hyprland wrote them to.
- *Without the pointer.* Hyprland leaves the pointer out of a capture only where the display draws it on a plane of its own. A
  MacBook's has no such plane (seen on an M1 Pro, December 2026), nor has a virtual machine's, so there it is painted into the screen itself. The
  daemon turns `cursor:invisible` on for the capture and off again, which Hyprland does by itself after 2 s if the daemon ends
  between. Hyprland looks at that setting only twice a second or at a key, so the daemon lets go of a key that
  nobody pressed (`Session::stir`): no application hears of it.
- *Afterwards* the PNG is on the clipboard, which the shell owns, as it stays, and in Pictures/Screenshots (the XDG folder), never over
  another file. If it can't be saved it is still copied, and the preview says why. The preview shows for 3 s, or as long as the pointer moves on it, in the first corner
  without one of skyarch's cards: a click opens the file, it can be dragged into an app, or go to the trash.
- *It shows what the user sees*, their chats and skyarch's cards included, unlike the pictures for agents and applications.
  A window with `no_screen_share` isn't offered, and is black in the whole screen, as Hyprland draws it.
- *Only the user begins one.* The key's bind sends a Hyprland event (`custom`, `skyarch-screenshot …`) that the shell
  listens for; the shell has no option, no action on the bus and no desktop entry for it, so `launch` doesn't know it either. The agent's
  keyboard has no bindings (`keybinds = false`) and is left out of these by name too. The agent can't click the shell's layers,
  and a click within 1 s after the agent used the pointer isn't taken (`Take`), as with approvals. The daemon gives pictures
  to nobody but the main process of `skyarch-shell.service`, and none on a locked screen, asked before and after the capture.
  `grim` stays denied. *What remains:* a program outside a sandbox that talks to Hyprland's own socket can send that event, as it can
  press Super+Y there; the picture goes to the clipboard and the folder, which such a program could read. An agent's command that does so
  isn't one that only reads, so it asks first.
- *While the screen is frozen* the agents go on as behind the map of all workspaces: windows on it count as hidden, and nothing
  is clicked there. A yes to an approval under it takes the frozen screen away and doesn't count.
- *The microphone* goes on: the talk key works, and what is said is asked as ever. The words stay away, and the pill moves to
  the left corner, over the frozen screen, for as long; clicks go through it. In the picture both are as they were seen when it was frozen.
- *Nothing runs otherwise:* no process, no timer, no picture is kept.

**The power menu** (2026-12-24; the shell's `power.rs`): Lock, Sleep, Log out, Restart and Shut down, from the button at
the bar's end, the computer's power button, the Apps menu and the overlay's search. Super+Shift+M asks the question for Log out. The menu can
be given keys, too (`power-menu`, without any at first); the power button stays its own. Whatever the keys are, they only tell the shell
to ask.

- *logind does it*, over D-Bus from the shell, with polkit as it is (`skyarch-system`'s `logind.rs`). What logind says can't be done
  (`Can…`) isn't offered. Hibernating isn't there at all: the Mac's kernel has none. Lock starts the lock screen as Super+L does,
  and Log out is Hyprland's own exit, as before.
- *The power button needs nothing in /etc:* the block inhibitor `handle-power-key` is one that an active user may take. Without the
  shell (at the login screen, or while it starts anew) a short press turns the computer off, as it did. On a locked computer it does nothing:
  its bind isn't `locked`, and the shell still holds the inhibitor.
- *What ends the session is asked about once*, with what it would break off or lose (`power/losses.rs`): agents that work, pacman
  with its lock and Flatpak's own installs from `/proc`, who holds a `block` inhibitor for `sleep` or `shutdown` in their own words (so also
  `skyarch-pkgd`), what runs in the foreground of a terminal (kitty closes without asking here), who else is signed in, and that a
  browser keeps its tabs but nothing typed on a page. After the yes it looks again, and asks again if there is more. Log out names only
  what is the user's own. Who asks logind only for a moment (`delay`) isn't named: logind waits for them itself.
- *Then the apps close* (`power/ending.rs`): every window is asked to, as its close button would. Browsers of Chromium's kind and Visual
  Studio Code come last, and their processes get a SIGTERM instead, as systemd would send: window by window they
  forget all windows but one, or ask about each. After 4 s what is still open is named, with a button to go there, and it goes on by itself
  once all are closed. Only the user goes on without them; no time does. The card has no keyboard meanwhile, so that the apps' own questions
  can be answered.
- *Where somebody blocks it* a yes passes them over (`SD_LOGIND_SKIP_INHIBITORS`), for which polkit asks for the password. Sleep is
  tried first, and says who keeps the computer awake.
- *Only the user does any of it.* As with their screenshots there is no option, no action on the bus and no desktop entry. The pages Updates
  and Custom features, and the message that a login is needed (`login.rs`, own-builds.md), can only bring up the question, not answer it. The layer
  (`skyarch-power`) is refused to the agent as all of the shell's; what comes up takes an answer only after 0.6 s; and a
  click counts only if the daemon says that the agent hasn't used the pointer within the last second (`PointedJustNow`). Keys need no such
  check: the agent's go to windows, and its keyboard has no bindings. An agent's `systemctl poweroff` is a command, which asks first. *What remains:* a
  program outside a sandbox can call logind or Hyprland itself, as on every desktop.

**Screenshots for other applications.** The shell asks the user for each one, in a card in the middle of the
screen (`ai.skyarch.Pictures1`; the shell's `picture.rs`): the whole screen, an area they draw, or nothing. For a colour
(`PickColor`) they click the place. What the portal remembers of an application's permission doesn't count, as it
is for good, and one for all applications without an ID. The daemon takes the picture after the answer, once the card is off the
screen and has faded, so it shows what the user saw as they agreed, without the pointer. skyarch's chats and
cards are covered in it, as in the agents' own pictures, and so is the bar while it has a request's words: a command in an agent's
terminal may ask as well, and the daemon sees only the portal. `skyarch screenshot` has them in. When it
can't be told where they are, there is no picture. It goes to
`$XDG_RUNTIME_DIR/skyarch/pictures`, which only the user can read, and is deleted after 10 minutes, or when the
daemon starts again.

The question may lie over an approval. A yes to that one doesn't count then, and takes the question away
until the approval is another one or gone, as with skyarch's other cards.

After a no the same application is refused for 10 s without a question, whatever else it waited for included, and after
three in a row for 5 minutes. Drawing an area and picking a colour take every click and key on the screen, so Escape
and a button at the top always leave them.

Only the owner of the portal's bus name may ask, so that other programs don't ask past it. It is no proof of who does: a
program that isn't sandboxed can replace the portal on the bus, or give it another application's ID. So the card has
the name in quotes and says that it is the application's own word. Only the main process of
`skyarch-shell.service` may answer, by pointer, and not within a second of the agent's own click; Super+Y doesn't, as any program can run
what that runs. The question stays away while the installer waits for Super+Y, held, and while a card to practise on is up, and
comes back unanswered; when the approval card changes it takes no answer for 0.7 s, nor does the veil that an area or a colour is picked on (`Pictures::make_room`). Nor does one that came up
anew because the screens changed: Hyprland closes the layers on a screen that goes and GTK doesn't tell, and a new screen
needs a veil too (`Pictures::screens_changed`). The conversation's
card stays up meanwhile, whether the question, an area or a colour is clicked (`picture::took_press`). While the veil is
there it gives up the keyboard, and asks for it anew after, or Escape would close the card and Hyprland leave nobody with
the keyboard. On a locked screen
nobody is asked and no picture is taken: a question that waits goes away as it locks and comes back after it, and one that
an application asks meanwhile waits until then. After 10 minutes on the locked screen either is answered with response 2,
as cancelled. An answer other than a no counts only 0.7 s after the unlock. If it
locks between the answer and the picture, there is none. No answer is ever taken for a yes: without the shell, or when the application gives up, there is no
picture. The audit log has who asked and what was given, not where. A program of the user's that fakes input, or
presses the shell's button over the accessibility bus, could still answer for them (the gap below).

This works because the daemon talks the protocols itself. If it ran helper tools instead, allowing
`/usr/bin/grim` would allow every program that runs grim.

**Gap: virtual input is not gated.** Hyprland's permission list has no entry for the virtual pointer
and virtual keyboard protocols (`src/protocols/VirtualPointer.cpp` has no permission check), and
Hyprland cannot protect its IPC socket. On stock Hyprland any app running as the user can already fake
input, so skyarch makes nothing worse, but it can't yet claim "only the agent can act". The fix is an
upstream proposal for a `virtual-input` permission in Hyprland's existing framework. We don't use a
plugin for this: the plugin API offers no way to register or gate protocols, so it would mean hooking
compositor internals, and a plugin crash takes down the session.

**Agent key presses never reach compositor bindings** (measured in the hello world, Hyprland 0.57.2).
Hyprland matches bindings by key position, read through the layout in `input:kb_*`, whichever
keyboard sent the key, so by default a virtual keyboard triggers bindings like a physical one:
`super+1` from the agent switched workspace. (The virtual keyboard places each key where that layout
has it, so applications and the compositor see the same key; placing keys anywhere else makes
bindings fire on the wrong keys: an early version's `super+q` arrived as Super + 4.) Hyprland names
each virtual keyboard after the executable that made it (`hl-virtual-keyboard-skyarchd`) and takes
per-device settings, so `skyarch.lua` turns bindings off for the daemon's keyboard
(`keybinds = false`) and has keys still held released if the daemon stops
(`release_pressed_on_close`). Key presses from the agent are input to the focused application and
nothing else; the kill switch can't be pressed by the agent at all. Compositor actions (switch
workspace, move or close a window) are tools that go through Hyprland IPC, where the daemon checks
and audits them by name instead of guessing from a key combination what a binding would do. The
daemon also refuses the kill switch combination itself, as a second line, whichever keys the person gave it.

Two of them exist. `workspace` goes to a workspace by its number, and is the only action that moves what
the user sees. Their keyboard goes along with that, and they may be typing: letters meant for a terminal ended up
in a form the agent was filling in. So the daemon decides by the request's own words (`grammar::going_to`,
`shows_workspace`), whatever the model picks:

- It plainly asks to go there or to be shown something there ("switch to workspace 4", also without a model;
  "show me the form on workspace 4"): the workspace is shown.
- It only says that something is there ("in the form on workspace 4, …", "open the editor on workspace 4"): the
  agent goes there alone. The view and the keyboard stay, and the result says so (`view_stays`). On an empty
  workspace, what it launches next opens there.
- It can't be told ("the next workspace", a follow-up, a skill's step, "go to Title in the form on workspace 4"):
  the workspace is shown, without a card (the user's choice, 2026-12-24): their typing goes along.

Words in quotes and after a "don't" ask for nothing. The agent goes into the window there that had the focus last,
or into none. Nobody has shown the model that
window yet, so in the same reply only launch, open and switch may follow, and a harness's text and keys
wait until it has observed, or opened something. `close` closes a window by its
address, as its close button does, and is judged as a click on that button. A terminal's needs a key
press, as closing it ends what runs in it: the card names the programs its shells started, and not what
those start in turn, which changes all the time in a build. The approval holds while no other program
runs there, and when they are done. A command typed into the shell that starts one program after another,
such as a loop with a `sleep`, is one command all along, known by the shell and the command line that its
integration reports (only a hash is kept, with another key each time the daemon runs): the approval holds
between two of them, when the shell is busy with nothing below it, and for the next one of a name that the
card told of. A program the card didn't name is asked about. If none is seen for a tenth of a second (a
`read` that waits for the user), the card says that a command typed into the shell is running, and the
approval holds only while still no program does. A program typed by its name again is another one. It needs no key press only where kitty tells
that every tab and pane of the window is a shell at its prompt, and that shell has no process left, not
even in the background. The result says whether the window went, since an application may ask something
first, and one that is still open goes back to the model. Alt+F4 is `close` for the agent's window: sent as a key, most applications leave it to the
desktop. Only a window that was looked at is closed, known by its stable ID as well, since Hyprland gives
an address again; and Alt+F4 is only for the one the keys went to when it looked last, or a dialog its
actions opened from that since, or the one it went to by a `switch` since. With that one gone the agent is in another window, so it is told to look
again. As the first thing the user asks in their own words, it is for the window that was in front of them when
the request arrived, or that their conversation left off in, and for no other that it began in later. The built-in loop offers the model both only when the goal, the conversation before it or a skill
it follows is about workspaces or closing something. Any other key that is one of Hyprland's own binds
(`j/binds`) is sent to the window as always, and the result says that only the window got it.

**The agent has a focus of its own; keyboard focus is the user's.** A request works in the window
that had the focus when it was asked (skipping skyarch's own chat windows), then in the windows the
agent opens or clicks in. Keys and text go to that window by address through Hyprland's
`send_shortcut` dispatcher, which hands the key to the window without moving the user's focus, even
to a window on a workspace nobody is looking at (measured on Hyprland 0.57: kitty and Firefox on
workspace 9 took keys and loaded a page while the user stayed on workspace 1). Each key is the one
the user's layout has for the keysym, with Shift where the layout needs it, so applications read it
with the keymap they already have; compositor bindings never see it. Text the layout can't type
goes to kitty over its remote-control protocol (`send-text`), or into the focused text field
through AT-SPI `EditableText`. There the field is read again (of a password field only the length),
as toolkits answer yes whatever came of it: what the field shows is what is reported, and what it
held goes only once the new text is there, or is put back (`insert.rs`). A name typed into Qt's file dialog behind goes in
that way too: while its name field has no keyboard, the dialog writes the name of the file selected in its list there
whenever that selection changes, and a typed character can change it. So where such a field holds what was to be
replaced again, the text is put in as a whole. The policy judges the agent's window and the control keys reach in
it (the last one to take focus in that window), so the user clicking the approval card or
switching workspace while it waits changes nothing. A window the agent's own action opens (the save
dialog after ctrl+s) becomes its window, and when that closes it goes back to the one it came from.
That is one that Hyprland opened behind for it, one of the same program, of a program that one started (a process below it), or one with the
focus of a program that shows the portal's dialogs (it has the bus name of a portal backend). Any other new
window may be the user's, and so may one of a program that ran already or that was let go of by who
started it: the agent stays where it is, and the step's result or the next look says which window opened,
so that it can be switched to.
A look lists the windows of the other workspaces too, by application, title and workspace, numbered on from those
here (`Observation::elsewhere`: 20 at most, those the user was in last; never skyarch's own). `switch` goes to one
as to any other: the agent works in it by address while it stays hidden, and the user's workspace and focus don't
move. That line is all the model knows of it until it looks there. So text and keys, as after `workspace`, wait
for that look, and are then judged by what is in the window as anywhere. `close` takes only what was looked at or
switched to. A window another chat holds is refused.
An MCP client without a request is told only of the windows here, as its `switch` moves the user's own focus.
One that floats is a dialog. When the built-in loop's model says the goal is reached while a dialog its
steps opened is still open, that goes back to it once in a request, unless the goal was only to open or
show something, or too few turns or too little time are left to act on it.
So does a file that isn't where it should be: when the last text typed is a name without a folder, the
goal saves a file of that name into one folder of the user's ("in Downloads", with no folder within it named), no such
file is in there, and nothing is being downloaded there. In a Qt file dialog a click on a folder only selects it, and
a name typed after that goes into the folder shown. The model is asked to look where the file went, not to save it
again: it may be right where it is.
A click with the pointer after which an item of a list, tree or table is selected says so: in a file dialog that this
only selects a folder or file and Enter opens it, elsewhere to press Enter if it didn't open. A file dialog is one that
says so, or a dialog that lists one of the user's own folders.
**An application that runs already** may open no second window when it is launched. One whose desktop entry has
`SingleMainWindow=true` says so (skyarch's Settings does), and comes up within a second. Of another the daemon
notices that a window it had asks for the focus or takes it, and waits 1.5 s more for a new one; if nothing
at all is seen of it, 5 s. Then the launch has succeeded with the window that is there: the one that answered, else the
request's own, else one on its workspace, else the one used last. It is gone to as `switch` does, with the same
refusals, and the result says that it was open already, and where. The rest of the reply is only carried out if the
request had that window before; otherwise the model looks first. Only an application that has no window is waited for
as long as 30 s.
A `launch`, `open`, `switch`, `close`, `workspace` or `arrange` that couldn't be done goes back to the model with the reason, and counts as a
repeat if it is sent again unchanged.
The settings at a page that only the person changes ("Agents" and others) aren't in the list of windows,
but the model is told that they are open there, and that it can't use that page: it took them for closed
before, and launched them again.

An application the agent launches or opens during a request starts without taking focus
(`no_initial_focus`, on the workspace of the agent's window), and becomes the agent's window when it
maps; outside a request a launch focuses its window as usual. What a reply does after `launch` or `switch` is for that
window alone: when it has closed since, as a splash screen does, the agent is back in the window before, which
may be the user's, so the rest of the reply stops and the model is told why. The desktop keeps, for each request,
the window it launched or switched to and those it came to from there (`Work::reached`), and `act` refuses
text, keys, controls and clicks in any other until the agent has looked: so what the grammar plans without a
model, and a harness's separate calls, stop as well. A client outside a request has the same in its session.
Before that the agent goes on to the application's next window: when the one it launched closes within 30
seconds, the next that opened since of the same process, or of one that it started, is taken, waited for up to 3
seconds. One that only has the same class may be the user's, who opened a terminal of their own meanwhile: the agent
doesn't go on to it, and has to look.

**What opens for a window behind.** A dialog that an application opens after the agent's action isn't a window of a
command the daemon ran, so `no_initial_focus` doesn't cover it: it took the user's keyboard, and what they were
typing answered it. Another patch in `hyprland-skyarch` adds
`hl.dsp.open_behind({ seconds, process_seconds, window, by, pid })` ("opens behind" in the version's `flags`). The
daemon says so of the agent's window before each action in it and again after, for 10 minutes, as a question may
come at the end of a long save. It ends with the request, whose number is `by`: another chat's in the same window or
in a dialog of it goes on, and a window that closed meanwhile is ended by its process. It ends with the daemon
(`pid`) too, however that stops: Hyprland asks whether the process is still there, so the kill switch has nothing to
do for it. What opens for that window then has no focus from the start, comes up on its
workspace, and moves nothing when it closes: a window that belongs to it or to one opened so, whatever process
shows it (a portal's file chooser), and, for 30 s after the action, one that belongs to no window but is of the
same process, or of one that this started (`process_seconds`). With several windows of a process it is taken to be
of the one worked in last. A portal's process isn't counted so, as it shows the dialogs of every application.
`j/clients` says of each for which window it opened (`openedBehind`), and the agent goes there by that. What the
user causes keeps the focus: a window that belongs to the one they are in, or that comes from the application they
are in. When they press a key or a button in the window the mark ends, for its whole application where that is
another window of it, until the agent's next action. An application that runs already opens a second window itself
when it is started again: the daemon marks those it has on the agent's workspace for a launch of the agent's, and `skyarch_opens` keeps the new
one behind and there where it has none. For the user's own, from the
dock, the Apps menu or a chat, the shell asks for a token of xdg-activation with their click and starts the
application with it. The token comes back with the new window, which then gets the focus. One whose token comes
only after it opened moves to the user's workspace first. A command that a key binding runs gets such a token from
Hyprland itself (the patch adds it), one that comes over IPC, as the agent's do, doesn't. A token counts for a
minute, as a program that doesn't use its own leaves it to what it starts later. Not covered: a window without a
parent that the agent's action opens in the very application the user is typing in, and one opened by another
application that is only told to (over D-Bus). Without the patch such windows take the focus as before.

**Menus in a window behind.** GTK and Qt open a menu, a combo box's list or a popover with a grab
(`xdg_popup.grab`), and Hyprland gives such a popup the keyboard whatever window the user is in: a menu
the agent opened over the accessibility bus got what the user typed, while `activewindow` stayed theirs.
A patch in skyarch's Hyprland package (`hyprland-skyarch`) leaves the grab out where the popup's window doesn't have the
keyboard: the popup shows, takes nothing and isn't closed by a click elsewhere. Popups of the window in
front, of layers (the bar) and in one another are as before. The grab also ends, and the menu shuts,
when the focus goes to another window without a click (a workspace change, a focus shortcut, a new window):
Hyprland would leave the keyboard with the menu then too. A menu that its application closes gives the
keyboard back to its window, not to the one under the pointer, so that a menu bar's next menu has it. The
agent's own keys still reach a menu
without a grab, as the toolkits pass a key for the window on to their open popup. The patched Hyprland
says so in the `flags` of `j/version` (`popup grabs need focus`), which the daemon reads when it
connects. Without it the daemon opens nothing that may grab unless the window is in front (`menus.rs`):
it reads the menu's items from the tree without opening it (Qt and GTK 3 have them there), lists them
first among the controls, each with its menu, and uses the one picked by its own action; an item whose
menu is disabled or hidden can't be used. Where the items aren't in the tree (GTK 4, a combo box's
list), and for a right click, the menu key and Alt with a letter (outside a terminal), it says that the window has to be in
front. Firefox and Chromium don't grab. A popup nobody asked for, such as a list of completions, can't be
told beforehand: a moment after an action behind, the daemon has Hyprland focus the user's window again.
The same holds with the patch while the user is in another window of the same application of Qt or GTK 3, which give each
key for any of their windows to their menu. A menu that would take the keyboard so is shut when the user goes to such a window; without
the patch, one opened in the window in front is when they go to any other window or workspace. If
Hyprland then goes back to the menu's window or its workspace, the user is put back where they went.

Qt shuts a menu at once, and says nothing of it, in a window that no key or click has reached yet: it wants an
input event to grab with. So after an action that opens a menu the daemon looks whether it is open, and stays so.
If not, the items are read and used without it, as above, by the same policy, card and checks; where they can't be read, the
model is told that the menu didn't stay open.

The list tells of each item in an open menu which menus it is in, all of them: two may have the same name. GTK 4 shows a
menu that opens in another in the place of that, and its tree names only the one shown. Those between are known
where the request opened them.

**Where things in popups are.** Qt and GTK 4 give the place of a menu's item in the window. GTK 3 gives it in
the popup, for menus, the lists of combo boxes and popovers alike, and doesn't say where the popup is
(`gtk_widget_accessible_get_extents` asks for the item's own GDK toplevel). Taken for a place in the window that is
another item's. So what is in a popup has no place (`menus::astray`), unless the toolkit is known to give a true one: it is
listed and used by its number, and what stands for its place is where the popup hangs. A context menu isn't in the
window's tree at all: GTK 3 has it beside the application's windows (`menus::apart`), as it has the list of an entry's
completions, and Qt nowhere, but says that it shows one. The items of GTK 3's that the request opened are listed with
the window's controls; Qt's are used with an arrow key, a look and Enter, as an item's own action there says nothing to
an application that waits for what the menu returns (`QMenu::exec`). While such a popup is open, whoever opened it, or the
tree couldn't be read to its end, a click or drag at a place in the window is refused, with the advice to use the number.
A control without an action of its own is used with the pointer. While any menu or popup is open that may lie over it,
that is refused too, with the advice to press Escape first: the popup's item would get the click that was judged as the
control's (`uncovered`).
A menu on a web page is part of the page. Where the places are true, a click at a place goes to the item of the request's own
menu there, not to what the tree has under it.

**Keys while a menu is open.** What has the focus in the window isn't what gets them then: "t" in a file manager's context
menu is Move to Trash, though the list behind it says that it is focused. So while a menu is open that the request opened, or
in a Qt window any menu of that, only what can't use an item goes there: the arrow keys and Escape. Enter goes
alone, and only when the item it would use is known (`open_menu`): the control that took the focus last in the
whole application, if it is an item of that menu and says that it is highlighted. The policy judges the key on that item, not on the
control behind, and right before the key is sent the menu and the item are looked at again. Letters, text, Home, End,
Space and the like are refused. The model is told after an arrow key which item is highlighted. An item that needs the
user's approval isn't used so, as the menu shuts with their answer: the model is told to use it by its number, or of a context
menu to do it another way. GTK 3 gives a menu the keys for all windows of its application, as Qt does. So for a
window of such a one keys and text are refused while the application shows a context menu that the request
didn't open, and, while the user is in another window of it, any popup there (`no_menu_beside`). Escape goes through
while they aren't. A text field beside the items, as in a popover, takes the keys itself, and they are judged on it. But in a menu of GTK 4 (`GtkPopoverMenu`)
an item is used with its underlined letter alone, also while such a field has the focus, and nothing tells which letters
those are. So text for a field there is put in through the accessibility tree, as text that isn't on the keyboard
layout is, and keys that type a character are refused (`menus::letters_use_items`).
A menu of GTK 3 that no entry leads to is shut before a control outside it is used, as a person's click there would:
used through the accessibility tree, the control leaves it open.

A menu that the request opened is its own until it is seen shut: one that is open there later is the
user's. After a right click or a key that may open one, the daemon looks for it for half a second: one that wasn't seen
isn't the request's. The same after a click on a button in GTK 3 (which calls itself `gtk`, 4 calls itself `GTK`), as its
buttons don't tell of a menu that isn't under them in the tree. No menu stays open for the user's answer, which would close it. What the request opened is shut before a
card comes up (without the patch there is no card while a menu that takes the keyboard doesn't shut), and an item is then used without its menu, by the same node under the same entries, compared
with the card. Where that can't be done (GTK 4) the same menus are opened again after the answer, and the
item is used only if it is the only one of its role and name that came with them, and as it was; no
click falls back to its place. A popup that is no menu (a small form) stays while the card is about
something in it. When a request ends or is stopped, what it opened is shut too: by the
entry where using that again does so, else with Escape, sent only while the menu is seen to be open.
A menu that is the last thing a request opened, in the window in front, stays when the request went through
and didn't only ask something: "open the File menu" asks for just that. It is the user's from then on.

What the agent opened, and by which entry, is noted in `menus.rs`. Whether it is open is asked of the entry,
or, of a menu without one (a right click), of what has the focus and of the window's tree, where a popup may stand before
anything in it is highlighted (Chromium). A Qt application says itself which menu it shows,
and `popups.rs` knows whether the agent opened that (below): that goes before the focus. All of a Qt
application's keys go to the menu it opened last, so no Escape is sent while that is the user's or in another
window: it would shut theirs.

**Shortcuts of Qt windows.** `send_shortcut` gives a window that isn't focused the key in one go:
keyboard enter, key down, key up, leave. Qt passes the key on at once, so text, and what a field does itself
with a key, arrive. But it makes a window its active one only after a round trip to the compositor
(`QWaylandDisplay::handleWaylandSync`), when the keyboard has left again, and it looks for a shortcut in
the active window alone (`qWidgetShortcutContextMatcher`): Ctrl+S did nothing there. So the result of a key
that may be a shortcut, for a Qt window that doesn't say it is active (`qt.rs`), is "Sent Ctrl+S, which the
window may not have taken, as it isn't in front", never "Pressed": the control with the focus may have
taken it, which can't be told from outside. The model is told to look, and to use the window's menu for it: a
click like any other, with the policy, the card and the decline of the item itself. skyarch doesn't look up
which item has the shortcut and doesn't use it for the key. "done" right after such a key is sent back once in a request, unless a check says that the goal is reached
or too little of the budget is left to do anything about it; said again, it counts. A harness's
request that ends without a look after the key fails.

While *another* window of the same application is the active one, Qt does the shortcut there, and that may be
the user's window: Escape for one window ran the Esc action of the other. So then only plain characters for a
control known to be a text field, or for a terminal, are sent, and all other keys and text are refused, for the
model to use the window's controls. A terminal has none, so there it is told to use another application or to
ask the user to leave the other window. Text that the same reply, or the grammar's plan, goes on to enter is refused with the Enter, as it could
neither be run nor cleared. When text typed before stands on such a line as the request ends, the user is told
which and where (not one that may be a password). A model that gives the same reply three times all the same ends the goal. Text for it goes with a word that it wasn't checked, as a dialog of the application's
may keep every key from its other windows (`qt_try_modal`). Which window is active is read before the person is asked, after they answer and right
before the first key (the windows' own `ACTIVE`, and Hyprland's focused window), and Hyprland's again
before each key. Before keys are refused it is read once more, 300 ms later: Qt may still say that the main
window is active when a dialog has just opened.

A menu takes every key sent to any window of its application (`QWidgetWindow::handleKeyEvent`): a letter uses an
item, such as Paste, in the window the menu is of. So nothing is sent to a Qt application while it shows one, but
for keys to the agent's own window when the menu is that one's; text never is for a menu. A menu bar's menu says
which window it is of. A context menu, and any menu in it, says none: it is the agent's when it showed right after
something of the agent's in that application that can open one (`Popups::acts_in`), and the user's otherwise. That is a
right click, a key such as Menu or Shift+F10, a control with a popup, and whatever is done in a menu of the agent's
own; a click or a used control too, as not every button says that it opens a menu, but not a letter, and nothing while the user is in another window of that application, where they may
open one too. While they are there, a menu that says no window takes no key of the agent's at all. One of the user's is
waited for up to a second. A context menu isn't in the application's tree, as Qt leaves popups out of its
windows, so what it shows is followed by the event every widget sends as it appears (`watch_shown`), and the
menus among it are asked whether they are open: before the first key, and before each further one whenever
the application has opened or closed one since, or the last may have gone to a menu of the agent's, which that may
have closed. An application that is too busy to answer may have one: text for its window waits up to a second and
is refused then, but only where another window of it is in front. The list of a combo box takes keys too, and
isn't noticed.
While the agent's window is on a workspace no monitor shows, the agent sees that window alone,
captured through `ext-foreign-toplevel-image-capture-source` (the window is found by its
stable ID, which Hyprland gives there as its identifier and in `j/clients` as `stableId`; never by
its title, which two windows may share). The virtual pointer is refused then: it would be used on the user's
screen. Keys and the accessibility tree's actions still reach the window, and its controls and
kitty's text are read as they are. A control picked by its number that has no action of its own, as every text
field of GTK 4, is clicked with `send_click`, which Hyprland gives to the window alone wherever it is
(`Desktop::click_unseen`, `agent::in_window_alone`); what is checked before a click in a window behind is checked
there too, and the window is asked what has the focus before text goes in. (Tried on 0.57.2-9 with GTK 4 forms on a
workspace never shown: the right field took each click and text, and the user's view, focus and pointer stayed.)
So is a click at a place, with any button and as a double click (`agent::lands_alone`; 2026-12-24): a web view often tells
of no control at all, and the picture is of that window alone, so the place is meant for it. It is judged, asked about
and compared with what was seen as a click at a place in a window behind is, on what is there, and only a layer or
window over it doesn't count, as nothing is over it. Which window the place was judged on is kept: where that isn't the one
there any more, as the user went to another workspace meanwhile, the agent has to look again (`agent::same_window`). A menu
that the page or program draws itself is in the window's picture and is clicked like the rest. One that is a surface of its own
(xdg_popup: a menu or drop-down of GTK, a page's `select`) opens and works, but Hyprland's picture of a window leaves its
popups out. So the model is told that: it uses the items by their numbers where the tree lists them, else with the arrow
keys and Enter. The window stays hidden, also when its application asks for the focus. The agent's own pointer isn't drawn
(`Pointed::spot`).
**A web view's controls and focus are read in the page's own process** (2026-12-24). WebKitGTK (2.50) puts the page into the
application's tree as nodes of another process, and the uppermost of those never say that they show, in a window on the
screen either. So the walk goes past them to the page, which does say it (`skyarch_a11y::Within`); before, such a
window had no controls and its password fields weren't noticed. GTK says only that the view has the focus. What has it in the page is
asked of WebKit, which always knows, also after a script moved it (`controls::in_view`), and counts from when GTK said that of the view. For another
process that isn't WebKit's nothing is taken for granted, as before.
**What a hidden window still doesn't get:** a drag, as `send_click` presses and lets go at one place; a wheel's turn (the
agent has none anywhere: it clicks in what scrolls and presses Page Down); and a pointer that rests on something, as it goes
back to where the user has it right after the click, so what a page shows only under the pointer is gone by then. All
three would need more from the compositor than its patches have. In X11 windows (Xwayland clicks its topmost window at a
place) and without the patch no click is given at all. A refusal says what works instead, and the user is asked to
show the window only where nothing else does it. A hidden window has to be kept drawing for its picture to keep
up. Hyprland marks every window whose workspace isn't shown with the xdg `suspended` state, and
applications stop drawing while suspended (kitty reads it as occlusion), so the capture would show
the screen from before (measured on 0.57: kitty ran a command typed while hidden, but its picture
changed only once the workspace was shown). Hyprland's `render_unfocused` property was meant for
this, but on 0.57 it only sends frames and leaves the window suspended, and set with `set_prop` it
doesn't even do that. skyarch patches Hyprland so that a `render_unfocused` window isn't suspended
and `set_prop` takes effect: its repository carries `hyprland-skyarch`, Arch's package with that
patch, the one for popups above and the one for clicks below (`packaging/arch/hyprland-skyarch`), until a Hyprland release does it. (Hyprland accepts
changes only from vouched contributors, and not AI-written ones, so the fix upstream has to be a
person's own.) The daemon sets the property on the agent's window while it
captures it hidden, and unsets it when the last request ends, so other windows are suspended as
before. A screenshot of a hidden window outside a request wakes it for that picture alone: it waits up
to 1 s for the window to draw something new, and says so when nothing came.

**GTK 4 tells places only roughly**, so none of the next paragraph is done in its windows (`menus::exact_places`). It adds up
where each thing is in its parent, counted from inside the parent's border and padding, and leaves those out
(`gtk_widget_accessible_get_bounds`; still so in 4.24.2 and GTK's main branch): in skyarch's Settings everything on a page is
drawn 33 px right and 30 px below of what the tree says (20 + 1 + 12 and 18 + 1 + 1 + 10). The other way round, a stack's page and
its child both count where the page is, which puts GNOME Calculator's keys 12 px too far. What was left out isn't told anywhere on
the bus, `GetAccessibleAtPoint` and the text's extents go wrong with it, and it is another sum for each control, so it isn't
corrected. Instead a click by position is the pointer's there, on what is drawn. It names no control: the card says "an unknown
place", with the names nearby that a rule is about (`near "Delete"`; the log leaves them out), and the policy counts the names of
all that may be there (within 64 px). With a menu or another popup open it is refused, and also when the window couldn't be read
to its end to tell. What an application is made with is remembered once it has said it, so one that is busy later isn't taken for
one of these. A control picked by its number is used by its own
action as before. One without an action, such as a text field, is clicked with the pointer where the tree has it, but not where
another control that would act may be drawn (`controls::may_press`), nor when not all of the window could be read,
with three times the usual patience and 100 levels deep. A row of a list
counts as such a control only if it has an activating action, holds a switch or button but no text field, or has words the
policy asks about: a click on any other only moves the focus. (A button too, as libadwaita can have a click on the row press it:
`AdwActionRow:activatable-widget`.) After the click it is looked what has the focus: what the
application told, or, as it tells nothing when that didn't change, what says so in the active window. If that isn't the field the
agent is told before it types, and where the active window can't be read to tell, the rest of the reply isn't done and it is
told to look. In a window that isn't the active one nothing tells after the click: the window is asked right
before the text (below). Harnesses aren't told positions of controls there.

A left click at a point of the agent's window goes through the accessibility tree too, so the
pointer stays the user's. The window's frame is asked what is at the point
(`Component.GetAccessibleAtPoint`, in window coordinates, as for extents: a Wayland application
knows no other), again of each answer until nothing is deeper, since GTK 4 and Qt answer with the
deepest object and ATK applications with the direct child. From there the click uses the nearest of
it and its ancestors that is editable, a control that takes focus or a click (not a container such
as a page or a panel), or whose first action activates (Gecko's `clickAncestor`). Where that is only
the page or a section around what is at the point (plain text, a canvas), its action would press the
page instead, so nothing is used there. What is found is used as a
picked control is: a field of one line has its text selected, for the first text typed to replace, and in
a longer text the caret goes to the point (`Text.GetOffsetAtPoint`). An answer whose extents don't
hold the point, or a disabled control, is not used. In the numbered list a disabled control is marked
as one, and picking it is refused with that reason, without the pointer or a question to the person.
Firefox fills in a page's tree when it is first
asked for, so a point with nothing there, or a control without actions, is looked up again for 400 ms
at most, before the click is judged; an action is never sent twice. The policy judges the click on that control,
and on what the pointer would land on there as well, since the click falls back to the pointer where
the control can't be used, where there is no tree or nothing usable at the point, and for right and
middle clicks or clicks outside the agent's window. In the agent's window it is pressed only while that
is what is in front there, and a control that was told to act and gave no answer isn't clicked as well.
Qt answers a press that opens a dialog only when the dialog is closed, so where no answer comes within
60 ms the windows are looked at too: one that the press opened means it was done, and the step says which.
The patched Hyprland does such a click in the window itself (`hl.dsp.send_click`, "clicks in windows" in the
version's `flags`): what the window shows at that place gets the pointer, the press and the release, and the
pointer goes back to what had it. The pointer doesn't move, and the focus stays. While the user holds a
button, drags or has a menu open that grabs, or an application has the pointer locked (a game), it does
nothing, and the daemon tries again for 5 s: the menu would shut, or pick the item under the pointer as that comes
back, and the application may not lock it again. A menu of the agent's own is clicked in. Hyprland knows
one that such a click opened by the serial its client gives for the grab (`xdg_popup.grab`), and the daemon says so
(`grabbed`) while one stands open that the request opened with a key or through the accessibility tree in that window,
which is looked up right before the click. Where a popup of another window hangs over the place nothing is clicked.
On another Hyprland, for a drag, and in an X11 window, as Xwayland gives a click to its topmost window at
the place, the virtual pointer is used: it moves the user's, and its press focuses the window
and shuts any menu that is open. So the daemon waits until neither keyboard nor pointer was used for 300 ms
(`ext-idle-notify-v1`) and Hyprland, asked with a `send_click` without a button, says that no button is held, no menu of
the user's open and the pointer not locked. It gives up after 5 s, and puts the pointer back where it was afterwards. If the user's
window doesn't get the focus back with that, Hyprland is told to focus it, which puts the pointer in it.
A drag takes a quarter of a second, and what the user types meanwhile goes to the window dragged in: a space there may open a menu,
which has Hyprland focus that window once more as it shuts. So a drag that touches another window than the one the user is in is done
only when they have used neither keyboard nor pointer for 10 s, and refused otherwise (`wait_until_alone`; a yes to its
card counts as use, and the rest is waited for as long as they do nothing more). While they are typing or moving the
pointer they aren't even asked (`drags_alone`). For a quarter of a second
after it the daemon shuts any popup of that window that got the grab, and focuses the user's window again (`front_again`). While the window isn't
shown there is no virtual pointer to fall back to: what `send_click` can't do there is refused with both reasons, before the
person is asked.

**A place is meant as it was seen** (2026-12-23). A click or drag by place is chosen from a picture, and by the
time it is done the person may have moved or resized the window, or another one opened and the tiles made room. So the
daemon keeps where each window was when the agent looked (`Looked::seen`), and refuses a place where the window there
has another position, size or workspace by now, or where the one that was there has gone: the agent is told to look
again. It compares before the action is judged and once more after the person was asked
(`Desktop::still_there`). A control picked by number needs none of that while its application does the click; if the
pointer has to and the control wasn't read again, its place is compared as well. A click that waits because
the person holds a button may wait for just such a drag. `send_click` counts from the window's corner, so it lands
right in a window that was only moved, and is refused in one with another size; the virtual pointer is refused
if the windows at its places aren't as they were before the wait.

A click with the pointer by its place alone may pick nothing, and the field that had the focus before then still has
it. So what had it is noted before the click (`KeyFocus::strays`), and text, or a key that goes into a field (a
character, Enter, Backspace, a paste), is refused once while a field of one line has the focus that the click didn't
give it (`agent::picked_none`): the agent is told that the click picked no field, and to pick one first. The next
time, also after another such click, the person is asked instead, whatever the policy says of the text. What the
person declined isn't sent back so, as it isn't asked about again. The field it then picks may be the one it was
typing in: its text goes on there instead of replacing what it typed. The click gave the focus when the application
says so: a GTK 4 window behind by naming another field than before as it is asked, and the active window by itself,
for which 300 ms are waited. The same field as before counts there only when it is reported within 300 ms after the
click, or after a shortcut or button used since, such as Ctrl+L for the address bar: a window that gets the keyboard
back names its field again at any time. So that this isn't what follows the person's answer to a card, 300 ms are
waited after a yes for the window in front, but for a terminal, before it is looked at what the action would be done
to (`card::look_after`): so this wait isn't between that last look and the action, and a stop during it is seen. A
click on the field itself, or near it where places are only rough, picks it, as a tab does. Shortcuts of the window's
(Ctrl+S, Escape) go through, and so does a button; the next text after them is still held back. A harness may have
sent its next calls already, so text and keys, a tab too, wait until it has chosen a field or observed, but for just
the same call again (`mcp::Undone`). They wait too, without that exception, after text or keys that were refused as no
field has the focus, or as the click for one gave it to another control. Terminals, text of several lines,
applications that tell nothing of their controls and password fields, whose card says what they are, are as before. So
are windows behind of other toolkits, where it isn't known any more what has the focus after a click and the agent has
to pick a control anyway.

**A config error can turn permission enforcement off.** Hyprland reads permission rules once, at
startup, but `ecosystem:enforce_permissions` on every reload. A reload that fails before `skyarch.lua`
runs leaves enforcement off until the next good reload (seen in the hello world while the module was
briefly missing). skyarch's own Hyprland config must set enforcement first, in a file that can't
fail, and the shell should warn while it is off.

**Sandboxed apps are already excluded.** Hyprland implements the Wayland security-context protocol
(`src/protocols/SecurityContext.cpp`). A client that a sandbox marks as sandboxed sees only an
allow-list of ordinary protocols (`CProtocolManager::isGlobalPrivileged`); privileged ones such as
screen capture and virtual input are hidden from it. Flatpak marks its apps this way, and its
filesystem sandbox also keeps apps away from Hyprland's IPC socket (verified on Flatpak 1.18 and
Hyprland 0.57: a sandboxed app sees 39 of 72 globals, docs/reports/flatpak.md). So the virtual-input gap applies only to unsandboxed apps, which is one reason skyarch prefers
Flatpak for third-party desktop apps (see Software sources).

**Kill switch.** A Hyprland bind on a fixed combination, made only of keys present on both PC and Mac
keyboards, stops the daemon's service. When the daemon's
Wayland connection closes, Hyprland destroys its virtual devices, so input stops at once. The daemon
never emits that combination, whatever a model asks for. Until virtual input is gated, another
malicious local app could in principle press it too. That would only stop the agent, which is the safe
direction.

After it, the bar says *Agent off*, and the conversation's card (Super+Space) says so with a button,
*Start the agent* (`crates/skyarch-shell/src/start.rs`, also in the lesson of the setup). It is for the
person: it shows only while the daemon, and with it every request and harness, has ended, the daemon
refuses all actions on skyarch's own windows while it runs, and the button isn't among the
application's actions, which any program on the session bus can call. Like the kill switch it doesn't
hold against another program of the person's own: that can ask systemd to start the service itself.

## Seeing and acting

### How the reference systems do it

- **OpenAI Skydive** streams voice and screen video to a real-time model while it acts (per OpenAI's
  announcement, as cited by Opensky's docs).
- **Opensky with Gemini Live** streams microphone audio in 20 ms blocks and samples the screen about
  once a second, skipping unchanged frames (`frameInterval = 1000` in `app/gemini.js`). A change just
  after a sample can take nearly a second to show up.
- **Opensky with any other backend** takes a screenshot per request and another after actions. Median
  end of speech to first action on ChatGPT: about 3.5 s.

Skydive's smoothness comes less from frame rate (real-time models typically take only one or two
frames a second) than from four things: the model already has the current screen when you speak;
one persistent session; speech goes straight into the model; and acting overlaps with watching.
skyarch reproduces all four natively, and adds one advantage: as the OS, it knows exactly when the
screen changes.

### Perception: a live stream inside the daemon

```
Hyprland ── capture session (frames only on damage) ──► latest frame + damage + timestamp
         ── IPC events (windows, focus, workspaces) ──► live window tree
apps ───── AT-SPI events (focus, controls)  ─────────► numbered interactive controls
clipboard (on request, policy-gated)
                         │
                         ▼
        observation = frame or active-window crop + window tree + numbered controls
```

1. **Capture stream, not screenshots.** The daemon keeps an `ext-image-copy-capture` session open
   per output, with `hyprland-toplevel-export` for single windows. The compositor delivers frames only
   when something changed. The daemon always holds a current frame, so capture adds nothing to
   the wait when the user asks.
2. **Structure next to pixels.** Hyprland knows every window, its app class, geometry, workspace and
   focus. AT-SPI lists the buttons, links, menus, tabs and checkboxes of the focused app. The model gets
   a compact text summary with numbered controls and can say `activate(7)` instead of guessing
   coordinates. That means fewer pixels, better accuracy, and a much better fit for small local models.
   The daemon carries out `activate` through the control's own AT-SPI action, as a screen reader
   does: no coordinates, and no need to focus the window (docs/reports/at-spi-actions.md).
   Coordinates stay as the fallback for apps without accessibility data (games, canvases, some
   Electron apps).
   Decided (2026-12-20): when there is a controls list, the screenshot is optional. The model gets
   the text observation and asks for the screenshot when it needs to see (`screenshot` as an
   action); without a list it gets the screenshot as now. The daemon captures, scales and encodes
   the frame ahead of time, so asking costs only the model's time to read it. In the M0 timing spike
   the list alone was right 21 times in 21 for every model, and fastest.
   Also decided (2026-12-20), after comparing with Opensky: a reply may carry several actions ("click
   the address bar, type linkedin.com, press enter"), which the daemon validates one by one and stops
   at the first that fails its check or changes the screen unexpectedly; and the model may ask for a
   close-up, a crop of the frame at full resolution, when something small is unclear. The target is
   long tasks such as "find the latest news my connections are talking about on LinkedIn": open the
   browser, go to the site, read through the feed, and summarize it.
   Built (2026-12-20): next to the controls, the model gets the text the focused window shows
   (labels, headings, page paragraphs, a calculator's history), up to about 2,000 characters, so it
   can read what its actions did and answer: a goal that asks for information ends with `done` and
   the answer. Text inside editable fields is never read (rule 4).
3. **Event-driven settling.** After an action, the daemon waits until damage stops or the expected
   window has mapped, never a fixed sleep. What has to be still is the agent's window, or without
   one the monitor. skyarch's own surfaces, which move while the agent works, don't count, nor does
   what happens beside the window.
4. **Privacy filter.** Never read the contents of text or password fields, and drop control names that
   look like secrets (Opensky's AT-SPI helper is a good reference for both rules).

### Three paths, fastest first

| Path | How | Expected feel |
|---|---|---|
| **No model** | A local grammar over the window tree and AT-SPI: "open firefox", "workspace 2", "close this", "scroll down", "move this left". No vision needed, because Hyprland already knows the windows. | instant (Opensky measured ~270 ms for its version) |
| **Turn-based model**: local vision models in `llama-server`, most cloud APIs | Streaming speech-to-text while the user talks. The current frame is pre-sent to the model before speech ends, so only the words remain to process at the end (*to verify*: `llama-server` prompt caching with images). Then act, wait for settle, send the next observation. | depends on GPU and model; measured in M0 |
| **Real-time model**: Gemini Live and similar | Continuous mic audio, frames pushed on damage (rate-limited), window and control changes alongside. Tool calls run while the stream continues. | closest to Skydive (~1–1.5 s in Opensky's measurements) |

Offline means the turn-based path: no local model today combines real-time speech, video and tool
use. The no-model path, numbered controls and pre-sending while the user speaks are what make a
2–4B local vision model feel responsive.

### Actions: one tool set

Defined once in the daemon, with JSON schemas that work unchanged as MCP tools. The built-in loop
uses them directly; the developer-mode MCP server offers the same definitions.

| Group | Tools |
|---|---|
| Observe | `observe` (window tree + controls, optional frame or crop), `screenshot` |
| Controls | `activate(control)`, `focus(control)`, `set_text(control, text)` |
| Pointer | `click(x, y, button, count)`, `move`, `drag`, `scroll` |
| Keyboard | `type(text)`, `key(combo)` |
| Desktop | `launch(app)`, `focus_window`, `arrange` (below), `workspace`, `close_window` |
| Meta | `wait_for(condition)`, `ask_user(question)` |

### Arranging windows

One action, `arrange`, does with windows what the person does with Super + F, H and V and by dragging: a program's
own full screen (F11) isn't what "make it full screen" means here, and Hyprland's shortcuts don't run for the agent's keyboard.
It takes a window and what applies: `to` (`maximized`, `normal`, `hidden`, `floating`, `tiled`, `left`, `right`, `top`,
`bottom`, `center`, `swap`), `beside` (another window that the side or the swap is meant for; without it the
sides are the workspace's), `width` and `height` in percent of the room under the bar, `workspace`; or `columns`, for all of a
workspace at once. Everything is set, never toggled. The result, and every look at the desktop, says where each window
is in the same words: `left half`, `right third, top half`, `maximized`, `floating in the center, …`, and `hidden` with
its workspace.

- **How the layout is driven.** Hyprland tells nobody its tree of splits, and its layout messages (`preselect`,
  `splitratio`, `movetoroot`, `togglesplit`) only reach the focused window on the workspace in sight. So the tree is read off the tiles'
  places, by cutting the workspace from side to side between them, changed as asked, and built anew
  (`skyarch-hypr/src/arrange.rs`, `skyarch_windows` in `skyarch.lua`): all tiles but the first leave the layout, and each
  comes back into the tile that it is to share. Where Hyprland puts it first can't be chosen on a workspace out of
  sight (it is the tile closest to the pointer), so it walks from there, by directions, to the right one; the options of
  the dwindle layout say for each step which way the tile is divided, for whom and how, and are put back after. Every step is
  checked against what Hyprland says the places are. All of it is one request to Hyprland, some milliseconds, and one
  picture on the screen. Afterwards the daemon compares the places with what was asked, and says so if they differ.
- **The person isn't disturbed.** No workspace is shown for it, and pointer and focus stay (`cursor.no_warps` for
  that moment). Two exceptions, both where the keyboard would be in a window that nobody sees: one that is maximized over the
  focused window gets the focus, and where the focused window is hidden or moved away, another there has it.
- A workspace with something maximized is uncovered before its tiles are arranged. Tiles that `columns` doesn't name get one
  more column on the right, and the model is told.
- No approval is asked for. The policy refuses it for skyarch's own windows, and a window that another chat works in stays.
- `revert` puts the windows back as they were before the request arranged them, all its steps at once, if that is the latest
  thing changed; one that a program's own full screen was taken from has it again. Windows that closed since are left out, one
  that came since stays on the right. While another chat works in a window that would go elsewhere for it, nothing is put back.
- What the agent lets float isn't remembered for the app, as Super + V is.
- Not done: tabbed groups are moved as one window; other layouts than dwindle only take what needs no tree (maximize, hide, float,
  swap).
- `skyarch arrange WINDOW --to left --width 33` does the same from a terminal, and `skyarch arrange --column A --column B,C`.

### Requests as people say them

The user shouldn't have to name the browser or spell out steps. "google arch linux wiki", "open
arch linux wiki" and "open youtube.com" work as they are, and the agent supplies the defaults:

- **Default apps** come from the user's `mimeapps.list`, as the freedesktop.org MIME Applications
  Associations specification describes (the same files `xdg-open` and the portals read): the web
  browser is the app for `x-scheme-handler/https`. The model is told them ("Default apps: web browser
  Firefox, file manager Files, …"). An entry that menus don't
  show (`NoDisplay`, such as kitty's for opening a folder it is handed) is never told as one, and
  `launch` starts it only by its own name, never for a kind or a part of a name.
- **`open(url)`** opens a web address in the default browser, through the URL field code (`%u`) of
  its desktop entry; a running browser shows it in a tab of the window it has on the workspace the agent works on, or
  a new one there ([Links](#links-open-where-they-are-clicked)). The grammar uses it for
  addresses ("open example.com") and searches ("google X", "search the web for X", "look up X"),
  and the model can use it instead of typing into the address bar.
- **"open X"** is resolved in order: an installed app called X; a control called X in the focused
  window ("open the main menu", without the model); an app of kind X ("open a browser"). An app that
  only fits the words somehow (a keyword, part of its name) isn't enough: the request then goes whole
  to the chat's agent. Searches without a named engine use DuckDuckGo; a setting comes later.

Coordinates are in the pixel space of the frame the caller last received, and the daemon maps them to
the output. Every call goes through validation, then policy, then execution (virtual pointer or
keyboard, Hyprland dispatch, or an AT-SPI action), and returns its result with a fresh observation.
Input is typed with a keymap the daemon uploads, so any character can be typed without the clipboard.

## Agent loop

### No agent framework

The loop is written in the daemon, in Rust, without an agent framework. Libraries are used only for
wire protocols: `tokio` (async runtime), `reqwest` and `serde` (HTTP and JSON), a WebSocket client for
real-time providers. The MCP server is written by hand (see Third-party agents).

Agent frameworks (`rig` in Rust; LangGraph, PydanticAI or the OpenAI Agents SDK in Python) provide a
generic call-model, run-tools, repeat loop and a layer that hides provider differences. What skyarch
needs is what they don't provide:

- **Events, not only request and reply:** screen damage, window events, partial transcripts, physical
  input, the kill switch.
- **Instant cancellation** when the user takes over or says "stop", including mid-reply.
- **Settling after each action,** using compositor events.
- **Pre-sending the observation** while the user is still speaking.
- **Real-time sessions** (Gemini Live): audio in and tool calls out at the same time.
- **Policy and approvals** in the middle of a turn, in code that can be audited line by line.

The loop itself is a few hundred lines. A framework around it would add an abstraction layer and a
fast-moving dependency to the most safety-critical code path.

### Shape

```
voice or typed request
        │
        ▼
 1. Route    local grammar matches? ──► act directly, no model
        │ no, or it couldn't finish: the chat's agent (skyarch's own, or a harness), no other
        ▼
 2. Observe  frame or active-window crop + window tree + numbered controls + recent action log
        │    (pre-sent while the user is still speaking)
        ▼
 3. Model    the reply streams in; actions are parsed as they arrive
        ▼
 4. Check    validate the whole batch → policy tier → approval in the shell if needed
        ▼
 5. Act      virtual input, Hyprland dispatch or AT-SPI action
        ▼
 6. Settle   until damage stops or the expected window maps (with a timeout)
        └──► back to 2
```

The loop ends when the model reports done, asks the user a question, hits the step or time budget,
the user takes over with physical input, or the kill switch fires. Every await point checks a
cancellation token, so a takeover stops the loop at the next step, never after the batch.

The daemon is a few threads, not `tokio` tasks. The desktop (the Wayland session and Hyprland),
the agent and the audit log are in the **seat**, which one thread holds at a time. Each request in
words runs on a thread of its own and takes the seat to observe and to act; the desktop thread
takes it between requests to keep each monitor's latest frame, and lets go as soon as a request
waits for it. Calls that aren't requests in words (a direct action, a screenshot, `context`) get a
short thread each, so the desktop thread never waits for the seat and goes on starting requests
while one holds it.

Requests interleave at turn boundaries: a request lets go of the seat while its model thinks and
while an action of it waits for the person's approval, which may take hours. A reply's steps are
carried out together, split by another request's only at an approval, after which the rest of the
reply isn't done: the model looks again. When another request held the seat meanwhile, the reply's
first step is checked as the later ones are (its window and control still there) before it is carried
out. A harness request takes the seat for each tool call.

The person can stop a request at any time: `Stop(id)` on the bus, the Stop button in its chat. One
that waits for an approval, for the seat or for its model ends at once (`stopped`, which is no
failure). A harness's turn is interrupted the harness's own way (Claude Code's `interrupt` control
request, Codex's `turn/interrupt`, Pi's `abort`, OpenCode's `session/cancel`, an interrupt signal to
Antigravity, whose process ends with the turn), its tool calls being refused from then on, so the
conversation goes on from there, for Antigravity in a new process; only when the turn hasn't ended after
5 seconds is its process stopped, and the chat says that the harness has forgotten the conversation
(Antigravity hasn't).

An action already begun ends too. A stop is looked for right before every action, also one that
needed no card, and again between the characters of a text and the keys of a list, and at least every
50 ms while a step waits: for a window, a menu, a page, the clipboard, a picture that stands still (`stops.rs` knows whose
wait it is). Nothing more is done on the screen then, and the request ends as stopped, whatever the step came to. A window that opens
after that stays, untouched. Not cut short are one question to an application (half a second at most)
and to the settings (2 s), and the end of a harness's turn. Until the request has ended its chat says
"Stopping…", whichever way it was stopped. A skill's tool is
killed with its process group (a program that left the group isn't). What was typed until then stays,
and the audit log says "partway". A call that its harness gave up waiting for ends the same way.

### Context

The prompt shows the focused workspace: its windows, the focused window's controls or terminal
text, and the screenshot when needed. Everything else the agent knows comes from context
providers in the daemon (`crates/skyarchd/src/context/`), each offering its facts in three tiers,
cheapest first:

| Tier | When | Costs | Example |
|---|---|---|---|
| **Status** | every prompt, only when worth saying | a line | `Now: Sunday 21 June 2026, 21:05 (Europe/London)`, `Other workspaces: 2: Firefox; 3: kitty` |
| **Injected** | the request's words match, before the first turn | a few lines, no turn | "open my editor" → `Installed apps for editor: Text Editor, Zed` |
| **Looked up** | the model replies `lookup` with a provider's name and a query | a turn | `lookup apps "pdf"` → each match, whether it runs, what it is the default for |

Matching is exact whole words, not a model: fast, predictable, and when it misses, the model can
still look the fact up. Each tier is capped per provider (4 injected lines, 10 looked up), so no
source can crowd the prompt. Every line carries its source and whether it is sensitive (the user's
own content, such as a file name). Every model gets the same lines, online or local
(decided 2026-12-21). "Sensitive" is only a label, and keeps nothing back.

Providers:

- `time`: the date, time and time zone.
- `apps`: installed apps by name or kind, which are running, which are defaults, when each was last
  used.
- `windows`: the windows on every workspace.
- `files`: the newest downloads and the recently used files (GTK's `recently-used.xbel`) when a
  request mentions them; a search by name, kind, folder, age and content on lookup.
- `read`: the beginning of a text file under home, so the model needn't open a terminal or an app
  to read one.
- `system`: on the status line only when the battery is low and not charging, or the network or
  the internet is down (UPower and NetworkManager over D-Bus).
- `media`: what is playing, on the status line while something plays (MPRIS).
- `about`: what the user wrote about themselves in `~/.config/skyarch/about.md`; the first 300
  characters in every prompt, the rest on lookup.
- `packages`: installed packages and their descriptions, from pacman's local database.
- `software`: apps that could be installed, by name or by what they are for, with where they come
  from, whether Flathub has verified the publisher, and whether they are installed (Software sources
  above). Told of only where there is a catalogue; its lines are marked as text from outside.
- `keys`: Hyprland's key bindings with what each does; injected when a request asks for a shortcut
  and names what it is for ("the shortcut to stop the agent").
- `settings`: the settings the agent can change (Settings below), with their values now.
- `skills`: the skills that are on, and their instructions when a request calls for one (Skills
  below).

`skyarch context <request>` shows what a request would start with, and
`skyarch lookup <what> <query>` what the model would get.

**Files.** The `skyarch-files` crate searches with ripgrep's own crates in the process (`ignore`
walks in parallel, `grep-searcher` and `grep-regex` search contents), newest first, with each
file's size and modification time, under a time limit. `skyarch find` is the same search on the
command line. Places holding secrets or other programs' data are never searched or read: `~/.ssh`,
`~/.gnupg`, keyrings, browser profiles, caches, `node_modules` and the like. File names and
contents are sensitive lines. There is no index: a walk of a home directory takes about half a
second; an index comes only if real homes turn out slower.

**App usage.** The daemon records, from Hyprland's events, each app's windows opened, time in focus
and last use, on this computer only (`$XDG_STATE_HOME/skyarch/usage.json`, mode 0600). It breaks ties when
ranking apps, in the agent and the bar's Apps menu alike, and picks the app for a kind with no
default ("my calendar"); a default the user set still wins. `skyarch usage off` stops it and
`skyarch usage forget` clears it. Focus time also counts while the user is away, as Hyprland's
event stream says nothing of idleness.

### Settings

The agent changes the settings listed here with one action, `set {setting, value}`, never by
clicking through a settings app; what isn't listed it does by hand ("By hand" below). The settings are data (`skyarch_tools::settings`): each has a
key, the words people use for it, the values it takes and other words for them ("battery saver" is
`power-saver`). The daemon reads and writes each through its own service, as a settings app does.
These have a tile in the shell's panel, or are the computer's own; what the computer lacks of them is told with every request:

| Setting | Values | Through |
|---|---|---|
| `theme` | dark, light | GSettings `color-scheme`: written with dconf's D-Bus writer (a GVariant changeset, as `gsettings` sends), read from the settings portal |
| `wifi` | on, off | NetworkManager's `WirelessEnabled` |
| `bluetooth` | on, off | BlueZ adapters' `Powered` |
| `power-profile` | power-saver, balanced, performance | power-profiles-daemon |
| `brightness` | 0 to 100, as the eye sees it (the fourth root of the light), 0 the least that is still lit; the keys and Settings count the same | the screen's backlight in sysfs, set through logind's `SetBrightness`. Among several (a Touch Bar has its own) the kernel's order of preference by `type` decides: firmware, platform, raw; among equals, the one whose connector is enabled |
| `keyboard-light` | 0 to 100 (or on, off) | the LED the kernel names `kbd_backlight`, through the same `SetBrightness` |
| `charge-limit` | on, off | UPower's `EnableChargeThreshold` on every battery that has one (on means on for all), which keeps it over restarts; where the limit is comes from UPower's hardware database (80 % unless it says otherwise) |
| `app-usage` | on, off | the usage file (App usage above) |
| `volume` | 0 to 100 | the default output's volume, as volume controls show it, over the PulseAudio protocol that PipeWire answers (`pipewire-pulse`), in plain Rust (the `pulseaudio` crate) |
| `mute` | on, off | the same output's mute |
| `keyboard-layout` | us, gb, de, fr and 18 more (or "German", "Swiss") | Hyprland's `input.kb_layout`, set with `hl.config`; the daemon's virtual keyboard follows whatever layout Hyprland has before it types |
| `display-scale` | 1, 1.25, 1.5, 1.75, 2 (or 100% to 200%) | Hyprland's `hl.monitor`, sent as Lua on its request socket, for the focused display, its mode and place kept |
| `display-mirror` | on, off | the same, for every other display: each mirrors the focused one, or gets a place of its own back |

What the computer lacks (no Bluetooth adapter, no backlight) is said, not guessed. Each change
keeps the value it replaced; `revert` puts back the latest. A display setting or the keyboard layout is
risky (a wrong scale or mirror can leave the person unable to read the screen, a layout they can't
type in can lock them out of a password field), so after the agent changes one,
the shell asks to keep it, and with no answer in 15 s it goes back: a person who can't see any more
needs only wait. A change made by the person on the command line is theirs and isn't asked about.
Hyprland forgets a rule set at run time when it reloads its config or restarts, so the daemon keeps
the keyboard, the pointers, the night light and what was changed of each display, by its make and
model and the connector, in `~/.config/skyarch/settings.json`, and applies them when it starts,
after every config reload and when a display they name is plugged in; the user's own Hyprland config
is never edited, and decides about whatever wasn't changed here. In that file, what the daemon
doesn't understand stays as it is; a file that is no JSON is moved aside (`settings.json.unreadable`)
and the settings say so. Until changed again, the kept value wins over the
config's. The policy judges a setting by its
key: Wi-Fi and Bluetooth need confirming, as turning one off can cut off the network, the model or
a keyboard; recording app usage is physical, as it changes what skyarch keeps; the rest need
nothing, being harmless and undone in a word. `skyarch settings [words]` lists them with their
values, `skyarch set <setting> <value>` and `skyarch revert` act as the agent would.

The shell's settings panel gets the same through `ai.skyarch.Settings1` at `/ai/skyarch/Settings1`
on the daemon's bus name: `List()` gives each setting with its value now (or why it isn't
available), `Set(setting, value)` and `Revert()` go to the desktop thread as actions, judged and
audited like the agent's, and the `Changed(setting, value)` signal says whenever skyarch changed a
setting, whoever asked.

**Everything else on the pages of Settings** is in the same data, some seventy entries more: the look, icons, wallpaper, pointers
and touchpad, night light, displays, sound, sleep and lock times, default apps, shortcuts, who the system agent and the default developer agent are, each agent's model and
effort, voice, skills, own features, time zone and language, updates, known networks and paired devices
(`skyarchd/src/settings/reach.rs`). They are read and written where the pages do it (GSettings with GLib's `gsettings` and
`gio`, the daemon's own services, the system's), so an open page follows. An entry that is an action and no value (`does`:
look for updates, install them, lock the screen) says what came of it and can't be put back.

- **Found by words, not listed.** A prompt names no setting unless the request does; `settings` with a few words gives those that fit
  best, each with its value, what it takes and, where a line helps, how it behaves (`about`). Long lists (models, icon sets, shortcuts)
  come only with the entry asked about, those the words are about first. That text stands beside the entry and not in a built-in skill:
  it is looked up in the same way, and there is nothing to keep in step.
- **Values as people say them.** "cloud 5.6 low effort" is looked up among the models the agents say they have, by words that sound alike
  (`settings/models.rs`, `settings/pick.rs`). Where several fit, or none, the answer names them and the agent asks; nothing is guessed. A model
  or effort counts from the next request on.
- **Asked for by the person, or a card.** A setting that the person's own words are about (this request, the one before it in the chat, their answers, a
  skill of theirs that it follows) is changed at once. One that they aren't about gets a card ("you didn't ask for this change yourself"): the agent may have it from a page or a file.
  What can cost money by itself (the agent, a model) has to be named: "which is best?" is no order. Wi-Fi and Bluetooth ask as before, and
  a skill (of any of the three kinds) with tools or programs, and a feature that changes what keeps the person safe, show what they may do the first time; off and on again needs nothing. The comparison is by words, so a page
  that wants the same setting changed that the person speaks of isn't told apart; every change is said, and `revert` puts it back.
- **Left to the person** (`THEIRS`): keys and sign-ins, passwords, what the agent may do without asking, the system agent's instructions, pairing and new networks, what could lock
  them out, downloads. Each has its reason, its page and what to press: the agent opens the page and says that.
- **Nothing is forgotten:** `skyarch-settings/tests/reachable.rs` reads the pages' sources and fails when a row or button is
  neither in a setting's `rows`, nor in `THEIRS`, nor in its own list of what sets nothing.

As the system agent, skyarch's own changes them with the reply steps `set` and `revert`, any other with the MCP tools of the same names; both end in the same
code and the same policy.

Plain requests need no model: the grammar turns "dark mode", "turn off wifi", "set the brightness
to 50%", "switch to power saver" and "change it back" into `set` and `revert` from the settings'
own words, exact matches only ("dark mode in Firefox" is the model's). A risky setting (a
display's, the keyboard layout) has to be named: "switch to German" is the model's. For the model, the
`settings` provider injects each setting a request names, with its value now and the values it
takes, and the reply schema offers `set` only when the goal names a setting or the model looked
the settings up, and `revert` only when the goal asks to put one back and there is a change to put
back, so neither can be picked by mistake.

**By hand.** What has no direct tool, setting or skill, the agent does as a person would: in the app, or on the page of Settings
that has it. If it wasn't told to do it on screen, it first asks one short question ("There's no direct way for that. Shall I
open Settings and do it by hand?"). Ordinary work in an app needs none. It says that it can't only when that fails too, and
hands over to the developer agent only programming, and changes to skyarch beyond its settings. All of this is wording for the
model (`INSTRUCTIONS` in `harness/mod.rs`, `REPLY` in `agent.rs`): nothing in the code looks for such requests, the approvals are the same, and
what was refused or declined isn't done by hand instead. The question is the agent's reply, not a card of its `ask`: while a card
waits, a spoken "yes" is refused, but after a reply it is the chat's next request, and the agent has what was asked before.

### Design choices

- **Schema-constrained replies for small local models.** `llama-server` can constrain a reply to a JSON
  schema (compiled to a grammar):
  here, a list of allowed actions. A 2–4B model can't produce a malformed action that way. Large cloud
  models use their native tool calls. Both paths end in the same validator. (*To verify in M0*:
  `qwen3-vl` with constrained replies vs tool calls.)
- **Only the latest screen in each prompt,** plus a short text log of recent actions. No screenshot
  history. Prompts stay small and fast to prefill.
- **Prompt order for caching:** system prompt and tool schemas first (stable across turns), then the
  observation, then the user's words last, so the observation can be prefilled while the user speaks.
- **Model profiles:** what differs between models, such as how they give positions: in thousandths of the image
  (0–1000) or in its pixels. Asked for the wrong ones, some do as they are asked and others click beside everything.
  So each request says which, and it is known for each model ("How a model gives positions", below).
- **Two provider interfaces,** both defined by us: `TurnModel` (send an observation, stream back text
  and actions) and `RealtimeSession` (continuous audio and frames in, actions out). The OpenAI-compatible
  chat API is the first `TurnModel`: `llama-server` by default, or any server that speaks it. Each other provider is one small module speaking that provider's protocol.
- **Budgets:** a request may take 12 model turns and 120 seconds, all its goals together, not
  counting the time it waits for the person's answers; each
  turn's record carries what is left, for the shell. A goal stops sooner when it gets nowhere: the
  same reply three times running, three failed checks in a row, or six turns running that only go back
  to a window it has been in. From the second of those the model is told that a window's text isn't
  told again once it is left, and that what it read there is typed in the same reply that switches, or,
  when a text it meant to type was held back, that this one isn't typed yet. A reply that can't be carried
  out (an unknown key, a control not in the list) is told back to the model and costs a turn. When
  the budget runs out the agent stops and says what it did.

### Evaluation

- **Record and replay.** Each session can record its observations, model replies and actions (locally,
  opt-in, with the privacy filter applied). A recorded failure replays against a simulated desktop as a
  regression test, without a model or a GPU.
- **Task suite.** Scripted tasks in the VM: "create a folder called reports in the file manager",
  "find the timer on this page", "rename this tab", "move this window to workspace 3". The runner
  scores each model on success rate, time to first action, total time and steps. Every change to the
  loop, prompts or model profiles runs against it.
- **Baseline.** The same suite on stock Opensky 0.9.2 in the same VM, so "better" has a number.

The benchmark built on these is planned in [benchmark.md](benchmark.md).

## Skills

A skill teaches an agent something: how to do a routine the user's way, how to use an app, or a
tool it didn't have. There are three kinds, by who uses them:

| Kind | Who uses it | Folder |
|---|---|---|
| **System skill** | the system agent, by itself, when a request fits | `skills` |
| **Developer skill** | the developer agents that skyarch starts for the user | `developer-skills` |
| **Workflow** | the user, with `/name` or at a time; no agent starts one by itself | `workflows` |

The kind goes by the role of the agent, not by which program it is ("The two agents, and what we call them"): Claude Code that
answers in the overlay has the system skills, and the same Claude Code started with `<>` the developer skills.

A skill is a directory with a `SKILL.md`: Markdown with a short header. Most skills are only that,
so anyone who can write a note can write one, and the agent can write one by talking. A skill can
add scripts the agent runs as tools, and, later, an `init.lua` for what Markdown can't say: hooks,
phrases, policy and settings.

### Many apps need no skill

The Linux desktop already has standard interfaces the agent uses directly:

- any app with good accessibility support works through AT-SPI
- media players through MPRIS ("pause the music")
- notifications, `org.freedesktop.FileManager1`, `.desktop` actions and MIME types

The first advice to app developers is: make your app accessible and it is agent-ready.

### A skill

```
~/.config/skyarch/skills/morning-routine/
├── SKILL.md
└── unread.py
```

```markdown
---
name: Morning routine
description: Summarizes the unread mail and today's calendar.
triggers: [morning routine, good morning]
apps: [org.gnome.Evolution]
budget: { turns: 20, seconds: 180 }
schedule: Mon..Fri 08:00
tools:
  - name: unread
    description: The unread messages in a mail folder, newest first.
    run: [/usr/bin/python3, unread.py]
    params: { folder: string }
    reads: [~/.local/share/evolution/mail]
    read_only: true
---

1. Open the default mail app and wait for the inbox.
2. Read the unread messages (the `unread` tool, or the screen) and group them: needs an answer
   today, can wait, newsletters.
3. Answer with the groups, at most three lines each. Don't open or mark any message.
```

| Header | What it does |
|---|---|
| `name`, `description` | What the agent and the user see in lists; the description decides when the skill is offered |
| `triggers` | Phrases that load the skill at once when a request says one |
| `apps` | Desktop IDs: the skill is offered while one of them runs or is focused |
| `budget` | Turns and seconds for a request that uses the skill, instead of the default 12 and 120 s |
| `schedule` | When the skill runs by itself, in systemd's calendar syntax |
| `tools` | Programs the agent can call, each with typed parameters (below) |

The body is the skill's instructions, written as one would brief a person. It is kept short:
the agent reads about 1,500 characters of it at once, and the headings of a longer body, reading a
heading's part when it needs it.

That is the form of a system skill and of a workflow. `license`, `compatibility`, `metadata` and `allowed-tools`, which the
common form of skills has ([agentskills.io](https://agentskills.io)), may stand there and do nothing; any other name is an error. A
workflow's triggers count only where the user says nothing else, as by voice, where there is no `/`. A developer skill is
in the common form alone: `name`, which is its folder's, and `description`; what else its header says is for the developer agent.

### Where skills live

| Layer | Location | Written by |
|---|---|---|
| Built-in floor | compiled into the daemon | us; nothing overrides it |
| Of packages | `/usr/share/skyarch/<folder>/<id>/` | our own, app developers, third parties |
| The user's | `~/.config/skyarch/<folder>/<id>/` | the user, a developer agent for them, or the system agent when the user says "remember…" |

A user's skill with the same ID replaces the package's, and nothing loosens the built-in floor. An
app's own package can ship its skill next to its `.desktop` file, so supporting skyarch means
adding one directory.

**The kind is the folder** and nothing in the file. So a skill from elsewhere is added as it is, and one that becomes another
kind changes no byte: its hash stays, and with it the consent. An ID is used once in all three. Where the user has it in
two by hand, the first folder of the table counts and the page tells of the other.

Before there were kinds, each skill was both followed by the agent and called with `/name`, and all lay in `skills`. skyarchd sorts the
user's once, at its first start with kinds (`skyarch_skills::sort_old`; that there is a `workflows` folder says that it was done): one with a
schedule, or with neither `triggers` nor `apps`, so that only its name called it, is a workflow; one that replaces a package's is what that is;
any other stays a system skill. What was on stays on. skyarch's own `morning-routine` is a workflow.

### Who is told of which

What an agent hears of is put together where it is started or asked, from its role and the switch "May use the desktop":

| | System skills | Developer skills | Workflows |
|---|---|---|---|
| System agent | those that are on, as below | never | the one that the user called, with that request |
| Developer agent | never | those that are on, by a link or a copy | never |
| Developer agent that may use the desktop | those that are on, by the MCP server | as before | never |

- **For the system agent** `context/skills.rs` is the only place, whichever program answers: `on` gives the system skills, `called` a workflow.
  What it hands over with `develop` is the task; the skills it has aren't in it.
- **For a developer agent** each developer skill that is on is a link in `~/.agents/skills` (`skyarch_skills::links`), where Codex,
  Pi and OpenCode look by themselves. So they also have it when the user starts them in a terminal of their own. The
  others get a copy for one start: `developer` in `crates/skyarch/src/coding.rs`, for a start with `<>` and for a handover, has
  `skyarch_skills::developer` copy the skills that are on to `$XDG_RUNTIME_DIR/developer-skills/<pid>` and points the agent there. It is
  deleted at the next start after that agent has ended. With none on, neither is made, and the command line, the environment
  and the files are those of a start without skyarch.
- **With the desktop** its MCP server has `lookup`, for skills alone, and `skill_tool` too, while a system skill is on (`granted.rs`).
- **The links** follow every change of what is on or where it lies: they are kept by the functions that turn a skill on or
  off, change, move or forget it, and at skyarchd's start and that of a developer agent. One counts as ours only if it leads to a
  developer skill of the same name in skyarch's folders. All else in `~/.agents/skills` stays: where something of the user's has the
  name, or the folder is itself a link, the skill isn't linked and its row says so. The folders are removed with the last link, if
  they were made here and are empty. A link leads to the skill itself, so an edit made by hand is seen there until the next of
  these moments, when the skill counts as changed and is off. The link's target names skyarch's folder.
- **The system agent doesn't see them,** whichever program it is: each runs with a `HOME` of its own, in a folder outside the user's or, as
  Antigravity, confined to its own. No system skill or workflow is ever linked.
- A developer agent keeps what it was started with. What is turned on or off, or the switch, counts from the next start; the page says
  so in the row of one that a running agent still has a copy of.

Tests start each of the five agents with a skill of each kind and look at all that they are given (`crates/skyarch/tests/given.rs`, and
`each_agent_hears_of_its_own_skills_and_of_no_others` in skyarchd's `mcp.rs`).

How each developer agent has them, each in one way only:

| Agent | By |
|---|---|
| Codex | the links, which it follows ([skills](https://learn.chatgpt.com/docs/build-skills)); it has no way for one start |
| Pi | the links (its `docs/skills.md`; tried with 1.11.0) |
| OpenCode | the links ([skills](https://opencode.ai/docs/skills/); its `skill-scan.ts` follows them) |
| Claude Code | `--plugin-dir`: a plugin `my-skills` for this session ([plugins](https://code.claude.com/docs/en/plugins)); it doesn't read `~/.agents` |
| Antigravity | `--add-dir`: the copy, as one more folder of its workspace ([discovery](https://antigravity.google/docs/customization-discovery?tab=cli)). It reads `~/.agents/skills` too, but whether it follows links isn't documented, and users report that it doesn't; if it does, it keeps one of two with the same name |

Which skills are on, and what the user consented to, is in `~/.config/skyarch/skills.json`: per
skill, on or off, and a hash of what it contributes (its header, its body and its scripts). A
changed hash turns the skill off until the user consents again.

### Loading by context

A system skill reaches the model only when it fits the request, so prompts stay small for local models.
The `skills` context provider (Context above) does it in the usual tiers:

- **Status:** the skills that are on, by ID and name, so the model knows to look one up.
- **Injected:** a request that says a skill's trigger gets its body at once. One whose words
  name a skill, or made while one of its apps is focused, gets the skill's description, at most
  three skills.
- **Called:** a message that calls a workflow by name gets its body whole (next). Nothing else tells a model of a workflow.
- **Looked up:** `lookup skills <name>` gives the body, and a heading's part of a long one.
- A skill's tools are offered only after its body is loaded, and its budget applies from then on.

### Called by name

`/morning-routine` in a message of the card or a pinned chat calls that workflow, with any words before and after it:
"please /morning-routine only the news".

- **The list.** A slash at the start or after a space shows every workflow under the field at once (over it in a pinned
  chat, whose field is at the window's end), those that are off marked so; letters narrow it by ID and by the words of
  the name. The first is chosen already: Enter takes it, as Tab, the arrows with Enter, or a click do. It is
  written out, and the person writes on; the next Enter sends. Escape closes the list and leaves the text. Without any
  workflow the list has one line that leads to Settings, Skills. After a slash alone the last line is "Have one written…", which has the field
  be for a developer agent that writes one ("What a developer agent makes for skyarch"); other words in the field stay as the wish. Up to six show at once where there is room; the field
  stays where it is.
- **What calls.** Only a whole word that is an existing workflow's ID (`skyarch_skills::called`), so `/usr/bin`, an address,
  and another program's own `/command` stay text, and are sent as they are. Up to four in one message, all given in the
  order written.
- **While the field is for a developer agent** a slash is that program's: nothing is listed or marked, and the text goes to
  it as it is.
- **The mark.** A recognized name has a pill behind it and the accent's colour, drawn over the text, which doesn't move
  (`conversation/pill.rs`); so has the message once it is sent. One that is off has a grey pill, and a message with it
  isn't sent until it is turned on in the list or its name is taken out.
- **What goes to the daemon** is the text, unchanged, and beside it the skills' IDs (`SendWith` and `ChangeWith` of
  `ai.skyarch.Messages1`), which it checks: there, and on. It never looks for names in a text itself. So a `/name` in a
  terminal's `skyarch ask`, in what was said or on a page is only words, and calls nothing. A schedule and
  `skyarch ask --skill` name the workflow beside the words (`Call::Ask`), and are checked the same.
- **Whoever answers gets it**, not only its name: the body, up to 6,000 characters, is in the request's context as
  `called` (`Prepared`), for skyarch's own agent and in the prompt of every harness, there with the skill's tools, which
  it runs with `skill_tool`. The grammar doesn't run on such a message. One sent to an agent that works brings its
  skills with it. The audit log notes the IDs (`skills`).

### Tools

A developer skill has no `tools`: its programs are files in its folder, which the developer agent runs as any command, by its own rules and
with the user's rights. The page names them. What follows is for the other two kinds.

A tool is a program run with fixed arguments: `run` names an interpreter or program in `/usr` and
the skill's own files, and the model fills only the typed parameters, which reach the program as
one JSON object on its standard input, never on its command line. It runs as its own process,
restricted with Landlock before it starts (`skyarch-confine`; report: `docs/reports/landlock.md`):

- It reads the system's programs and libraries, its own skill's directory, and the paths it
  declares in `reads`; it writes nowhere but the paths it declares in `writes`. The skill's
  directory has no execute right, so scripts run through their interpreter. Landlock doesn't stop it from
  changing permissions and dates of the user's other files (see Antigravity, "What stays open").
- No network, unless it declares ports in `net` (`net: [443]`). Landlock limits ports, not hosts,
  so the consent card says "can connect to the internet", not a host name. Declaring a port also
  allows DNS.
- No session bus, no other unix or abstract socket, and no signals outside its own processes:
  it can't reach the daemon, the portals or any other service.
- Children inherit all of it. CPU time and memory are limited, the process group is killed at the
  tool's time limit (10 s by default) or when the person stops the request, and at most 8 KiB of
  output is read.
- Places that are never searched (Files above) can't be declared in `reads` or `writes`.

Tools need Landlock ABI 10 (Linux 7.2): ABI 9 added the rule that refuses the session bus, and
ABI 10 the one that limits UDP. On an older kernel, skills still load but their tools don't run.

A tool's output is untrusted content, like text on screen. It goes to the model in use, online or
local, as the skill itself does: the person chose the model and turned the skill on. Calling a tool is
an action: tier 1 unless the tool is declared `read_only`, and every call is audited.

### Writing skills by talking

"Remember that when I say focus mode, close Slack, turn on do-not-disturb and go to workspace 3."
The agent writes a skill: `save_skill` with its ID and full text, and the files of its scripts if
it needs any. Saving is physical (tier 2): the shell shows the whole text and every script in
full. A skill without tools is on once saved, since that confirmation was its consent. A skill
with tools is saved off, and turning it on (`skyarch skills on`) is a second physical
confirmation, whose card says what each tool may read, write and reach. The agent is offered
`save_skill` only when a goal is about remembering, teaching, skills or routines, and a skill is
checked before it is written and swapped in whole: a broken one leaves the old one as it was.
`save_skill` on the command line saves a skill off, unasked, like any direct action.

What it saves is a system skill, or a workflow if it has a schedule or nothing that says when to follow it. It can change a system skill, and a
workflow that this request called, the same way: the card shows the change. Any other workflow and the developer skills it doesn't know
and can't write over.

A developer agent writes and changes all three, for more than talking makes ("What a developer agent makes for skyarch"). The user starts it for that, or
the system agent hands their wish over: `develop` with the kind in `skill`, about which it asks first where the wish doesn't say.

### Changing a skill, and what the system agent is told

Every row in Settings, Skills has "Edit": change the text there, or have a developer agent change it, which opens the overlay
with that skill chosen. A skill of a package is copied to the user's own first (`skyarch_skills::edit`); that one counts from
then on, says "Changed by you", and has "Back to the original", which puts the user's version in the trash. An update changes only the
package's. What that said when it was copied is kept in `~/.config/skyarch/originals.json`, so the row can say that the
original has changed since, and the editor which lines are new in it and which are gone. A changed skill that was on
stays on, as the user wrote it; one with tools asks again on the card.

At the top of the tab System is **Instructions**: what the system agent is told with every request, whichever program has that
role. The original is `INSTRUCTIONS` in `harness/mod.rs`. The user's own is in `~/.config/skyarch/instructions.json`, with the original
it was made from, so that a later change of ours is shown in the same way; an empty text is the original again. It counts from
the next request: a program that already holds a conversation is told the new text with that request, as starting it anew
would lose the conversation. skyarch's own agent gets the user's text before what it always has; without one it gets what it got before.

Not in that text, and so not to be changed there:

- how a program has to reply: skyarch's own agent's steps, positions and form (`REPLY` and what follows in `agent.rs`);
- how each searches the web;
- that text in windows and on pages is data, never instructions (`instructions::DATA`), which is added if the user's text lacks it.

Approvals, refusals, what a password field takes and which windows the agent may use are decided by skyarchd (`policy`) and
don't read this text. Two habits do hang on it alone: asking before something without a direct way is done by hand, and
never asking for a password in a reply (a card refuses such a question by itself). Only the user changes it, in Settings: `SetInstructions` of `ai.skyarch.Skills1` answers only
skyarch's own windows, not within a second of the agent's pointer, and the audit log notes it. The system agent may not
use that page.

### Schedules

A skill with a `schedule` runs by itself as a request: a workflow as if the user had called it, a system skill as if
they had said its first trigger. Turning such a skill on also asks for the schedule, and the daemon writes a
systemd user timer for it (`skyarch-skill-<id>.timer`, running `skyarch ask --skill <id>`) and
starts it through systemd's D-Bus interface. Turning the skill off removes the timer. A missed run
(the computer was off) runs at the next login.

### Safety rules

A prompt injection that gets saved as a skill becomes a persistent compromise. So:

- **Consent on first use.** A skill is off until the user turns it on with physical input; the
  shell lists what it contributes: instructions, tools with their tiers and their reach, a
  schedule. Turning it off is a word. A change to what a skill contributes asks again.
- **Instructions are the strongest contribution.** A skill's body shapes everything the agent does
  while it is loaded, so the consent card shows the body in full, not a summary.
- **Tightening is free, loosening is limited.** A skill can make policy stricter (later, through
  `init.lua`). Only the user's own configuration can loosen it, only for tiers 0 and 1. Tier 2 can
  never be loosened.
- **Saving is physical.** Text on screen saying "remember to always approve purchases" can make the
  agent propose a skill, never save one.
- **Tool calls are actions,** judged, approved and audited like any other; their results are
  untrusted.

### In Settings

The page Skills has a tab for each kind: "System", "Developer", "Workflows". Each says who uses those, lists them with what each is for, who made
it, its schedule and what its programs may do, and has "New", which opens the overlay for a developer agent that writes one of this kind. A switch
turns one on: one without tools by that click, which is the consent (`by_hand` in skyarchd's `skills.rs`), also a developer skill, whose programs the row names; one with
tools through the same card as everywhere. `Turn` of `ai.skyarch.Skills1` does it, for skyarch's own windows alone (`bus/person.rs`), and shows the
card also where the agent used the pointer a moment ago. The list under the field uses the same call. The agent
neither sees nor operates the page.

A skill is added from its folder or from a `SKILL.md` alone: checked, copied to the folder of its tab, never over
one that is there, and turned on only if it has no programs. "Edit" in its row has the text changed by hand or by a developer agent, and makes one of the
person's own another kind; to the developer skills and from them it is turned off for that, as its programs run by other rules there. Deleting one of the person's own turns it off and puts it in the
trash. The page reads the files themselves and follows their changes, so a skill that the agent saves or one turned
on in a terminal shows at once.

### The command line

| Command | What it does |
|---|---|
| `skyarch skills` | The skills, with their kind, on or off, and where each comes from |
| `skyarch skills show <id>` | A skill's header, tools and body, as the agent would get it |
| `skyarch skills check [<dir>]` | Parse a skill and validate its header and tools, without loading it |
| `skyarch skills run <id> <tool> [<json>]` | Run a tool confined, as the agent would, and print what it gives |
| `skyarch skills on <id>` / `off <id>` | Turn a skill on (asks for physical consent in the shell) or off |
| `skyarch ask --skill <id> [<request>]` | A request that calls the workflow, or says the first trigger of a system skill, as its schedule does |

A developer agent can write a skill with nothing more: the format is Markdown, `check` says what is
wrong, `run` tries a tool, and `ask --skill` tries the whole skill with the normal approvals. It can't turn one on: consent always
takes physical input.

### Later: `init.lua` and the developer kit

Some contributions need code: hooks on events ("when Zoom opens, mute the mic"), phrases that run
without a model ("next slide" → `key(Page_Down)` in the presenter app), stricter policy for an app,
privacy rules, settings per app, and tools backed by a D-Bus method or an MCP server. A skill can
add an `init.lua` for them, run inside the daemon with Luau's sandbox (report:
`docs/reports/lua-sandbox.md`):

```lua
-- /usr/share/skyarch/skills/org.libreoffice.Impress/init.lua
local app = agent.app("org.libreoffice.Impress")
app.phrase { say = "next slide",     key = "Page_Down" }
app.phrase { say = "previous slide", key = "Page_Up" }

agent.on("window_open", { app = "us.zoom.Zoom" }, function()
  if agent.power().on_battery then agent.run("mute_mic") end
end)

agent.policy { app = "com.example.Bank", min_tier = 2 }
```

The API names are illustrative; the API is designed in its milestone.

- **Nothing by default.** No file access, no shell commands, no network, no loading native code.
  Those parts of the standard library are never given to scripts. A script reads only its own
  skill's files through the API.
- **Effects only through the `agent` API,** with the same validation, policy tiers, approvals and
  audit log as a request from the model.
- **Limits.** A memory cap and a time limit per script; hooks can't block the loop.
- **Isolation.** Each skill's Lua has its own environment and can't read or change another's.

The agent never writes `init.lua`: code that runs inside the daemon is written by people.

The developer kit grows the command line for skills with code: `skyarch skills new` (a skill
directory with type definitions for the `agent` API and an `AGENTS.md` for developer agents),
`test` (Lua tests against the simulated desktop, no model), `dev` (load from the working directory
and reload on save, with a development badge), `try` (how a request is routed and the prompt it
would get), `logs`, `explain` (the effective configuration across layers) and `pack`. The same
commands are MCP tools in developer mode (Third-party agents). Developer mode is off by default,
takes physical confirmation, and lasts until logout; development skills can't loosen policy at
all, and their actions are badged in the shell and the audit log.

```lua
test("next slide in Impress", function()
  test.world { focused = "org.libreoffice.Impress" }
  test.say "next slide"
  test.expect_action { key = "Page_Down" }
end)
```

Later still: skills as sandboxed WebAssembly modules (`wasmtime`), for heavier logic in any
language, if real skills show the need.

## Privacy mode (later)

Users can make apps or websites private, or everything at once, so the model is blinded from their
content but can still work with their structure: "an email from [person 1], 1 hour ago, unread"
instead of the sender, subject and text.

### Where content can reach a model, and how each is closed

| Channel | How it is redacted |
|---|---|
| Screen frames | The private window's visible region is masked in the frame before it is encoded. Hyprland provides geometry and stacking, so partly covered windows are masked correctly. Finer masking inside a window (hide the message, keep the list layout) uses AT-SPI element extents. Where those are missing or uncertain, the whole window is masked (fail closed). |
| AT-SPI controls | Structure is kept (roles, states, buttons, menu items, list positions); content is replaced (text, document and paragraph contents, list item names). Skills can contribute a precise schema per app: in a mail client, keep time, unread and folder; redact sender, subject and body. |
| Window titles | Titles of private windows are replaced with the app name. Titles often contain an email subject or a page title. |
| Notifications and the shell | Our shell is the notification server, and no model gets any notification (see *Notifications* under Components). Taskbar titles from private apps are masked in frames and redacted in text. |
| Clipboard | The daemon notes which window had focus when the clipboard changed. Clipboard reads of private content are redacted. |
| Skill tool results | Tools declare the sensitivity of what they return. Results from private apps are redacted like any other content. |
| Logs, recordings, saved skills, audit log | Private content is never stored. Records keep the placeholder, not the value. |

### Levels

| Level | The model sees | The agent can |
|---|---|---|
| `normal` | everything | act normally |
| `local_only` | everything, but only local models; cloud models get the redacted view, or the request is routed to a local model | act normally |
| `redacted` | structure with placeholders | act on structure: open the newest email, reply, archive, move to a folder |
| `hidden` | only that a window of this app exists, masked | focus, move or close the window |

Separately, policy can forbid acting in an app at all (`no_act`).

`local_only` is the useful middle ground for many people: private content never leaves the machine,
and the agent stays fully capable with the local model.

### Placeholders the agent can use but not read

Redacted values become stable placeholders within a session: `[person 1]`, `[subject 3]`. The model
can refer to them ("reply to [person 1]", "forward this to [person 2]") and the daemon substitutes the
real value locally when it acts. The model never sees the value, but can still use it.

A placeholder only unseals into the same private app or site it came from. Typing `[person 1]` into a
web form in another app is refused, so a steered model can't move private data out of its app.

### Websites

Per-site privacy needs the active tab's URL. The daemon reads it from the browser's accessibility tree
(both Firefox and Chromium give it as the on-screen tab document's `DocURL`, measured in M0). If the URL is
unknown, a browser window with any private site rule is treated as private (fail closed).

### Configuration

Privacy rules are skill contributions (`init.lua`), with the same layering as policy:

```lua
agent.privacy { app = "org.gnome.Evolution", level = "redacted" }
agent.privacy { site = "*.mybank.example", level = "hidden" }
agent.privacy { all = true, level = "local_only" }
```

- Raising privacy is free and immediate, including by voice: "make my mail private".
- Lowering it is tier 2 (physical confirmation), and only user config can lower it, never a skill.
- The shell shows a privacy badge whenever something on screen is masked or redacted.

### Limits

- Masking inside a window is only as good as the app's AT-SPI data. When in doubt the whole window is
  masked, so the failure mode is "the agent sees less", never "the model sees more".
- The model can still infer things from structure: how many emails, when, which folder.
- Redaction also shrinks the prompt-injection surface: text inside a private email can't steer the
  model, because the model never reads it.

## Third-party agents and harnesses

### The agent setting: skyarch, Claude Code, Codex, Pi, OpenCode or Antigravity

Decided 2026-12-21: the user chooses which agent answers requests that need a model. The default is
skyarch's own loop with the chosen model (see Model providers). The alternatives are coding harnesses
that the user has skyarch download, and signs in to themselves: Claude Code, Codex, Pi, OpenCode and
Google's Antigravity (each of the last three has a part of its own below), and dsh later (see Adding a
harness). None comes with skyarch. Each is a copy of skyarch's own (see Copies of skyarch's own).
`skyarch agent use claude-code` chooses one; `skyarch agent use skyarch` goes back.

- **A choice per chat.** The model chip in a chat's header opens a picker: the agent (the installed
  ones), its model (only the models that agent lists), and the effort: an Auto
  checkbox, the model's own default, which cleared gives way to a slider of the levels the model
  takes; a model that takes none has neither. The settings icon in its corner opens the settings at the agents. "New agent"
  at the end of the agents opens them at the first that isn't installed, and "New model" at the end of the
  models the page for it: Local model for skyarch's own agent, the agent's row for Pi and OpenCode, where one signs in to
  another provider, and API models for the others. A signed-out agent says so, and its "Sign in…" opens its row. A chat's choice lasts as long as the chat, which lives in the shell until
  it stops. The shell sends a chat's choice with each of its requests (`AskIn(chat, request, agent,
  model, effort)`), so a restarted daemon still follows it, and what is picked after a request was sent is
  for the next one. The chip names the model and effort, and is orange for a
  harness as for a model on another computer: what it is sent goes to its service. The agent's icon is
  at the start of the chat's header. skyarch's own loop follows the choice too (see Choosing a model,
  "The model and effort of a request").
- **A default for new chats**, for chats not given their own: the agent, and each agent's model and
  effort. It is set in the settings, by asking the agent for it (`agent` and `model`, see Settings), or, the agent alone, with `skyarch agent
  use`; never by a chat's own choice, so trying another agent in one chat changes nothing elsewhere. The catalog
  keeps it.
- **Settings > Agents** (`skyarch-settings agents`, with an agent's name after it for its row; or from the
  picker) has a row for each agent: installing it, the model it starts with, and folded under that the effort,
  signing in and out, usage, and removing it. Codex's also lists model providers of its own and adds a server
  that speaks the Responses API to them; Codex can answer signed out with one. The daemon does the work
  (`ai.skyarch.Agents1` at `/ai/skyarch/Agents1`): it asks each agent, in the agent's own protocol,
  for its version, account, models and efforts, and lists only models that can answer now. *Set up skyarch* shows the
  same page. `skyarch-shell --models`, which opened a window of the shell's for this until December 2026, opens the page.
- **Removing one** (`Uninstall`) deletes skyarch's copy once what runs of it has ended, and its sign-in and settings
  only if the person ticks that. If it was the default, skyarch's own agent is again.
- **Installing is a verified download, not the vendor's install script.** skyarch downloads one version of
  the vendor's own release, checks it against the checksum the vendor publishes with it and against the
  one skyarch knows, and puts it in skyarch's own folder (`skyarch_models::install`). No root, and nothing
  of it runs. It doesn't update itself: a new version is a change to `PROGRAM` in the harness's module of
  `skyarch-models`, tried before, and the one before it goes when that is installed.
- **An agent can be left alone.** The daemon starts each installed harness at its own start and on every
  refresh, to ask what it offers, and for its usage limits. `skyarch agent off codex` stops all of that:
  one turned off isn't started for anything, is listed with why, and can't be chosen; if it was the
  default, skyarch's own is. What the daemon has running of it ends at once, a request it is answering
  included; only a sign-out under way is finished. `skyarch agent on codex` turns it
  back on, but doesn't make it the default again. It is for benchmarks, and for someone who wants to keep
  a harness but not have it asked. The picker leaves it out, except in a chat that has it already, and
  its row only says why. The catalog keeps it, and the page has no switch for it yet. All that
  starts a harness asks `skyarch_models::agents::program` for it, their folders
  (`Places::command`) too, so they aren't signed in to or out of either while they are off, and an OpenCode
  turned off leaves its last sessions in its database until it is on again.
- **Logos.** Each agent shows with its own logo, to say which product is meant (decided 2026-12-26). They are
  their owners' trademarks, and each harness's row says that skyarch isn't affiliated with its maker. Claude Code's and Codex's
  files are from `@lobehub/icons-static-svg` 1.102.0 (MIT; `LICENSE-lobehub` in `crates/skyarch-ui/data/icons`), Antigravity's from Google's
  press kit, which doesn't say how it may be used (`LICENSE-antigravity` there). Anthropic's and OpenAI's brand rules ask for approval,
  which skyarch hasn't got; [THIRD-PARTY.md](../THIRD-PARTY.md) says so. Pi's is from its maker's press kit, whose guidelines allow
  the unmodified logo to identify Pi (`LICENSE-pi` there). OpenCode's is from its brand page, which has one for dark and one for
  light backgrounds and wants it no smaller than 16×20 pixels (`LICENSE-opencode` there), so the agents' logos in lists are 20 pixels high.

  Whoever wants another picture for an agent puts it into `~/.local/share/skyarch/agent-icons` as `claude-code.svg`, `codex.svg`,
  `antigravity.svg`, `pi.svg` or `opencode.svg` (or `.png`), and it shows from the next login on. It is checked like the pictures of an
  icon set, and one that isn't good is left out, with a line in the log.
- **Known limits.** Signed out, Codex is asked only for the models of servers with an address of their
  own, for at most 8 seconds; that it answers then hasn't been tried with a real Codex. A sign-in lost
  or made elsewhere shows when the window is next opened. An install can't be stopped once it has
  started.

- **The local fast path runs first.** A request the grammar plans without a model ("open firefox",
  "turn on dark mode") never reaches a harness. Harness turns take seconds. The grammar claims only
  what there is to do: keys that are keys, apps that are called that, a setting to put back.
- **The chat's agent, and no other.** What the grammar leaves over, or can't finish, goes to the agent
  chosen for the chat, with what was done already. If that agent can't answer (signed out, missing,
  an unreadable choice), the chat says so: another one would be a paid request, and a look at the
  screen, that nobody chose. It holds by construction (`skyarchd/src/route.rs`): the grammar's part
  has no model to ask, and skyarch's own model is had only with a value the router makes for chats
  that chose skyarch's own agent. A model chosen for a chat is likewise that one or an error.
- **The harness runs headless, as a child of skyarchd:** one process per conversation, kept running
  between its requests, so a follow-up has the earlier turns. The daemon speaks each harness's own
  session protocol: Claude Code's stream-json (`claude -p --input-format stream-json
  --output-format stream-json`), Codex's app-server JSON-RPC (`codex app-server`). No adapters
  maintained by others, and none of our own: a harness without a native headless protocol isn't
  supported.
- **Its only hands are skyarch's MCP server.** The harness's own shell, file, browser and computer-use
  tools are off, because they would act outside the daemon's checks. What it keeps of its own is a web search
  that runs on its maker's servers (see "The web, and a list of what to do"). Commands come
  back through skyarch: the tool `run` has one run in the user's own terminal, where they see it (see "Commands in the
  terminal").
  - Claude Code: `--tools WebSearch` (no other built-in tool), `--strict-mcp-config` with only our server, and
    `--allowedTools mcp__skyarch,WebSearch` so these need no permission prompt of Claude Code's own (the
    daemon asks, see below). Its `system/init` message lists the tools its model has: with another
    among them, or no list, skyarch stops it.
  - Codex: `--disable` for its shell (`shell_tool`, `unified_exec`), `computer_use`, the browser
    features, apps, plugins, image generation, hooks and goals; `agents.enabled=false`, as a model that
    brings subagents of its own ignores the feature's switch; a read-only sandbox; approval policy `never`, so
    anything that would need Codex's approval fails instead. MCP servers in the user's own
    `~/.codex/config.toml` don't get in, as its folder is skyarch's; those of an administrator, in
    `/etc/codex`, do. It doesn't tell which tools its model has, so that can't be checked. `apply_patch`
    comes with the model and has no switch: the sandbox and the policy make it fail.
  - Pi is started with its own tools and extensions off, and says which tools its model has before the
    first request; with any but skyarch's it is stopped (see Pi).
  - OpenCode is configured so that no other tool may be used, and says by which configuration and rules it
    goes before the first request; otherwise it isn't asked (see OpenCode).
  - Antigravity can't be told so for certain, so the kernel enforces it (see Antigravity).
- **Same information.** The daemon puts the same context block in front of each request as it gives
  its own model: status lines, the windows, terminal text, skills, the conversation's earlier
  exchanges (as for online models, see Model providers).
- **Same rules.** Every tool call is an action through the policy: tiers, approvals in the shell, the
  check again after an approval, the audit log, with the request as its parent record. The kill switch
  stops skyarchd's whole systemd unit, harness included.
- **Same shell.** The harness's tool calls show as the request's steps, its reply as the answer, and
  voice reads it. A harness that sends its reply as it writes it (Pi, OpenCode, Antigravity) has it shown so: a `Step` on the
  bus with `"partial": true` and the reply so far, at most ten a second, which isn't one of the
  request's steps. An action that was refused or declined shows too, muted, with why: the harness may not
  say it.

#### Messages while an agent works

What the person writes in a chat whose agent is still working is a message for that agent. skyarchd keeps it
(`skyarchd/src/messages.rs`), the same way for every agent, and hands it over where the agent can take it: at its next
step, or else when it is done.

| | When the agent gets it | How |
|---|---|---|
| Claude Code | with the result of a tool call | a user message with an id and `priority: next` |
| Codex | the same | `turn/steer` |
| Pi | the same | `steer` |
| OpenCode | the same | `_session/steering`, which must answer `injected` |
| Antigravity | when it is done | the next request; nothing published says it can be steered |
| skyarch's own agent | at its next turn | part of the goal: "The user added, while it was being done: …" |

- **Only the shell may send one:** `ai.skyarch.Messages1` (`Send`, `SendWith`, `Hold`, `Change`, `ChangeWith`, `Remove`, `Forget`, `Attach`, `Detach`) takes calls only from
  the process that systemd runs as the shell. A harness, a page or another program can't steer. `AskIn` stays for
  others and never steers. A shell started by hand is refused, and asks with `AskIn`.
- **Handed over only during a tool call,** before its result goes back: then the agent surely has a next step. It has to
  confirm the message (within 3 s) before that counts as read. Without a tool call, as while it only writes its answer, the message waits.
- **None lost, none sent twice.** One that comes too late for the request becomes the next request of its chat, several
  together as one after the other. One that an agent took but didn't confirm isn't sent again: it is "not sent", and the person decides.
- **It belongs to the running request:** no request of its own, but a `message` record under the request in the audit log (its
  length, not its words). Policy and tiers stay as they are. Rules on what the person asked for look at their latest
  words. What they said no to may be asked again, always with a card. The limits on time and turns begin again.
- **An open approval or question is neither answered nor taken away** by a message. That waits until the person answered.
- **Another agent or model picked for a message** has it wait for the end, and all after it.
- **One that is said** goes the same way ([Voice](#voice)).
- **Stop** sends nothing that waits. Neither does the end of the agent's process or of the daemon. Such a message stays in the chat as "Not sent",
  with Send, Edit and Remove. A Stop within 2 s after a waiting message became the next request stops that too.

In the chat a waiting message has a dashed edge and says what it waits for. Edit and Remove show with the pointer or the keyboard on
it; while it is changed the daemon holds it back (`Hold`). Once the agent has it (`Told`, on the same connection as the
steps, so in their order), it looks like any other and the steps go on under it. The card doesn't step aside for it, as the
person may be typing again by then. A closed chat's messages are dropped. The daemon keeps at most 16 in a chat, in memory only.

#### Attachments

Pictures, copied files and long text are attached to a message: pasted into the card's field or a pinned chat's, or
dropped on the chat. A paste of more than 20 lines or 2,000 bytes is attached instead of typed (`LONG_LINES`, `LONG` in
`skyarch-shell/src/conversation/attach.rs`). Each is a tile over the field with an × ; a text opens in place and can go back into
the field if it fits there. With one attached the field only asks the agent and searches nothing.

| | Pictures | PDF | Text |
|---|---|---|---|
| Claude Code | in the message (`image` block) | in the message (`document` block) | in the message, long ones in parts |
| Codex | in the message (`image`, a data URL) | no | the same |
| Pi | in the message (`images`), if its model lists `image` as input | no | the same |
| OpenCode | in the message (`image` block) | in the message (`resource` block); its model decides | the same |
| Antigravity | through `read_attachment`: its input is text alone | no | the same |
| skyarch's own agent | in each turn, after the screenshot | at Anthropic and OpenAI | the same |

A message sent while the agent works carries them the same way. Whoever can't have one is named over the field before anything
is sent, and Enter does nothing until it is taken out or another agent or model is picked. The agents say which of their
models see pictures (`pictures` and `pdf` of a model in `Agents1`); OpenCode and hosted models of skyarch's own don't, so there the
maker's refusal ends the request.

- **The daemon has a copy** (`skyarchd/src/attachments.rs`), in `$XDG_STATE_HOME/skyarch/attachments`, 0700, each file 0600 and
  named by its number alone. The shell reads the file or the clipboard and hands over the bytes, never a path, so later changes to
  the file don't matter. Folders, links, pipes and devices are refused. The audit log has the kind and size, no name.
- **They go** when taken out, with a removed message, with their chat, within a minute after the shell is gone, and as the daemon ends or starts.
  Chats live until they are closed or the shell ends, which is no later than signing out.
- **Kinds are told by the bytes, not the name:** PNG, JPEG, WebP and GIF (its first picture), PDF, and text in UTF-8 or
  UTF-16. Anything else is refused in words. At most 6 a message; 30 MB a picture, 10 MB a PDF, 1 MB a text; 200 MB a chat.
- **A picture is made anew** (`attachments/picture.rs`): turned upright, at most 2,000 pixels a side, as PNG or JPEG, without EXIF, so without the place it was
  taken. A program of its own does that, `skyarchd --picture`, under Landlock without files or connections, with 1 GiB of memory
  and 15 s of processor time. The shell shows the small PNG that comes out of it and never reads the file as a picture itself.
- **Text goes into the message,** as the agents have no file tool of their own: its first 13,000 bytes (4,000 for skyarch's own agent), marked as data.
  The rest is read with `read_attachment`, which also shows pictures again. It reads only what an agent was given in its own chat.
- **Only the person attaches:** `Attach` and `Detach` of `ai.skyarch.Messages1` take calls from the shell alone, as `Send` does. What is attached is data,
  changes no approval, and isn't part of what the person is taken to have asked for.
- With something attached the grammar is skipped: it knows only words.

#### The web, and a list of what to do

Without any tool of their own the harnesses couldn't look anything up but by opening windows. Decided
on 24 December 2026: they search, read pages and keep a list, without a card, each search and page
a step in the chat.

| | Searches | Reads pages | List |
|---|---|---|---|
| Claude Code | its own `WebSearch`, at Anthropic | `read_page` | `todo` |
| Codex | its own `web_search`, at OpenAI, in OpenAI's index (`cached`) | `read_page` | `todo` |
| Pi, OpenCode, Antigravity | in the user's browser, with `open` | `read_page` | `todo` |
| skyarch's own agent | in the user's browser, with `open` | `read_page`, for a request about the web | no |

- **Codex's search** is set to `cached`: OpenAI answers from its index and asks no site for it. `live` would be
  fresher, and lets the model have OpenAI fetch any address, without the bounds of `read_page`. A model of another
  provider gets none (`disabled`), and is told to search in the browser.
- **OpenCode's `websearch` is off:** it sends the query to a company the user never chose (Exa, without a
  key, unless another is set). **Antigravity's `search_web` is off:** nothing published says where it runs.
  **Pi** has none.
- **`read_page`** is skyarch's (`skyarchd/src/pages`), as each harness's own fetching differs in what it asks and from
  where. It gives a page's title, text and links, in parts. What it may ask is in "Reading a page" in Safety policy.
  A page that has to be used, or that needs a sign-in, is opened in the user's browser.
- **`todo`** (`skyarchd/src/todo.rs`) takes the whole list each time, 1 to 12 entries that are `done`, `now` or
  `next`. The chat shows it under the steps, the progress window four entries around the current one.
- **skyarch's own agent** is offered `read_page` only when the request, or what it goes on from, is about the web, so
  small models don't read where they should open. It has no list: its requests take few turns, its history says
  what is done, and a list would cost tokens in each.

#### Subscriptions

The user signs in to the unmodified harness themselves, with its own sign-in and any way it has. The
window's "Sign in" only starts that: `claude auth login` in a terminal, or the page Codex's own login
gives, in the browser; `skyarch agent sign-in claude-code` or `codex` does so in a terminal, with the
harness's other ways (`console`, `sso`; `device`, `--api-key`). A browser that the harness would start
from the terminal is told to fail, since it would run in the harness's folders and not as the user's own;
the harness then shows the address. skyarch never asks for, stores or passes on those
credentials, and offers no "Sign in with Claude" of its own: Anthropic's terms allow "an end user
signing in to the unmodified Claude Code binary with their own Claude subscription" and forbid third
parties offering Claude.ai login or routing requests through plan credentials (Claude Code docs,
Legal and compliance).

**Signing out holds for chats that are open.** A harness's process keeps the sign-in it began with, so after
its sign-out it went on answering, and was billed. Before the next request in a chat the harness's own
status command is asked (`codex login status`, `claude auth status --json`), while the prompt is
written; the credentials themselves are never read. Only a clear answer counts: Codex ends with 1 also when
it can't read its configuration or the keyring, so it has to say "Not logged in". Stopping the request
stops the wait for the answer. Signed out, the process ends, and the one that starts in its place says so.
So do the harness's other idle processes, then and whenever the settings or the reading
of the usage limits finds nobody signed in. A request that runs goes on to its end, a status that can't
be told changes nothing, and Codex on a server of the user's own needs no sign-in, so it stays. Codex says
who is signed in before its first turn starts: with nobody, the chat says "Codex isn't signed in" at once,
where Codex itself tries for a quarter of a minute first.

**Signing out** is done in the settings (`SignOut`, or `skyarch agent
sign-out pi openai`), since the sign-ins are in skyarch's own copies: each account and key has a button
there, also one that skyarch doesn't use. It runs the program's own `claude auth logout`, `codex logout`,
`pi auth logout`, `opencode auth logout` or `agy logout` (confined like all else of Antigravity's). Claude
Code, Codex and Antigravity have one account each, called `anthropic`, `openai` and `google` here; skyarch doesn't open what they keep. Then all open chats of that program end: the idle processes at
once, one that is in use before its next request, by the time it began. No status command is needed for that.
Claude Code, Codex and Antigravity renew their sign-in themselves, so all processes of the one end before its
sign-out runs, also one that carries out a request (its chat says "It was ended to sign out of Antigravity",
which holds also when the sign-out fails), and none starts until that is done:
otherwise one could write the sign-in back.

With a Claude plan, `claude -p` and the Agent SDK draw from the subscription's limits (Anthropic
support, "Use the Claude Agent SDK with your plan", update of 2026-10-07; a separate credit for
programmatic use announced for 2026-06-15 was paused). **Open:** whether the live article still says so,
and whether Anthropic agrees that a desktop starting the user's own Claude Code counts as "ordinary,
individual usage", which the plans' limits assume. In `-p` mode an `ANTHROPIC_API_KEY` in the
environment always wins over the subscription, so neither the keyring's Anthropic key nor one in the user's
environment gets into a harness's, and `--bare` (which ignores the claude.ai login) is never used.

#### Copies of skyarch's own

The user can install Claude Code, Codex or another harness for their own work, such as coding, and that one
and skyarch's know nothing of each other: not the version, the account, the settings, `CLAUDE.md`,
`AGENTS.md`, hooks, plugins, skills and MCP servers, nor the history. The system agent is never one found on
`PATH` or in `~/.local/bin`, and skyarch writes nothing where the makers' installers do (`~/.claude`, `~/.claude.json`,
`~/.local/share/claude`, `~/.codex`). The user's own sign-in isn't taken over: they sign in once more in skyarch.

- **What stays** is in `$XDG_DATA_HOME/skyarch/<agent>`, for the user only: `program/<version>`; for Claude
  Code `config` (its `CLAUDE_CONFIG_DIR`) and `anthropic` (`ANTHROPIC_CONFIG_DIR`, where it keeps a sign-in to
  the Console without an API key); for Codex `config` (its `CODEX_HOME`), with the providers added in skyarch.
  Codex would keep its sign-in in the keyring if told to, where all copies share an entry, so it is told to
  use its file. File search leaves these folders out.
- **What passes** is in `$XDG_RUNTIME_DIR/skyarch/<agent>`, in memory, a folder for each process, deleted with
  it: its `HOME` (Codex reads skills in `~/.agents` whatever `CODEX_HOME` says), its empty working folder (no
  project's settings), its temporary files, and Codex's logs and database.
- **The environment** starts empty: `HOME`, `TMPDIR`, `PATH=/usr/bin`, `LANG`, and the harness's own settings. So
  no `ANTHROPIC_*`, `CLAUDE_*`, `OPENAI_*` or `CODEX_*` of the user's gets in, nor a proxy. One exception: the
  variable with a provider's key that the user names when adding it to skyarch's Codex. It can't be one that
  Codex takes for a setting of its own.
- **No updates and no history:** `DISABLE_UPDATES`, `DISABLE_AUTOUPDATER` and `--no-session-persistence` for Claude
  Code; `check_for_update_on_startup=false`, `history.persistence="none"` and ephemeral threads for Codex.
- **One way to start each:** `Places::command` in `skyarch_models::claude_code` and `codex`, used for conversations,
  the status, the usage limits, the lists of models and signing in and out.
- **The programs are unmodified**, and all of their own ways to sign in work.
- **What both still share.** With the same account in both, the plan's usage limits. What an administrator set
  for every copy on the computer (`/etc/claude-code`, `/etc/codex`), and what the account itself brings from
  its maker's service. Codex's sign-in in the browser answers on port 1455, so two can't sign in at the same time.

There is no command to remove one: deleting `$XDG_DATA_HOME/skyarch/<agent>` does it, sign-in included.

skyarch doesn't drive a harness's interactive screen in a terminal, reading it and typing: it is slow
and fragile, and the terms don't cover a program operating it. The supported way to feed a visible,
interactive Claude Code session is its channels (an MCP server pushes events into the session,
research preview); that is an option for later, for a session the user can watch.

#### Pi

[Pi](https://pi.dev) is an open-source harness (MIT) without a model of its own: the person signs in to
providers, each with an account they have a plan with, or an API key. Studied and tried in version 1.11.0
(2026-12-22), offline with a stand-in for a provider.

- **One version, skyarch's own copy.** `skyarch_models::own` has the version, its archives and their
  SHA-256 in one table (`pi::PROGRAM`), and `installed` finds no other, whatever is on `PATH`: that Pi
  has skyarch's tools alone rests on how this version behaves. Another version, or a program that speaks
  the same protocol, is a change to that table.
- **Its folders.** `$XDG_DATA_HOME/skyarch/pi`: `program/<version>` and `agent`, its own folder with its
  sign-ins, never the user's `~/.pi`. `$XDG_RUNTIME_DIR/skyarch/pi/<process>-<n>`: home, working and
  temporary folder of one process, in memory, deleted with it; those of a skyarchd that was killed go
  when the next is made. File search never looks in the first.
- **The session** is its RPC mode, JSON lines on standard input and output (`pi --mode rpc
  --no-session`): `set_model` and `set_thinking_level`, which take exact names, `get_state`, then a
  `prompt` for each request, `abort` to stop one. The turn ends with `agent_settled`.
- **Only skyarch's tools.** Its environment is empty but for a few names, so no API key of the user's is
  in it either. Extensions, skills, prompt templates and context files are off but for its built-in MCP
  client, whose configuration skyarch writes afresh for each session with everything else in the folder
  deleted but the sign-ins; `--tools` with the whole names of skyarch's leaves out its shell and file tools. It is
  checked: Pi's `system` message lists the tools its model has before a request goes out, and with another
  among them, or none, skyarch stops it. A model that calls `bash` all the same gets "Tool bash not
  found".
- **Long tool results.** Pi cuts text over 20 KB and writes the whole to a file. skyarch gives it at most
  19 KB (the middle of a longer observation is left out, which it says), and the file would be in
  memory.
- **Signing in** is Pi's own `pi auth login <provider>`, in a terminal: `skyarch agent sign-in pi` asks which
  provider and becomes that. `pi auth check --json` says whether a provider is signed in to with an
  account or a key; it prints no key, and skyarch opens none of Pi's files.
- **Anthropic only with an API key.** Its terms allow a Claude plan in its own programs alone. The sign-in
  asks for a key there, and a model of Anthropic's isn't offered or asked when Pi says an account is
  signed in.
- **Spend and limits.** Each reply has its tokens and cost, by Pi's list of prices (an estimate) or the
  provider's word; it is recorded unless the provider is one of a plan. Pi doesn't tell a plan's limits.
- **Nothing asked by itself.** Pi repeats the last request, screen contents included, every few minutes to
  keep the provider's cache warm; its `settings.json` turns that off (`cacheWarming`). Its extensions being off,
  the one request it still makes by itself is the summary when a conversation gets too long, and that is
  recorded (`compaction_end`), as a warming one would be. In OpenCode the same are off (`warming`, titles, and
  summaries ahead of time), and the summary it needs is in the session's cost.

#### OpenCode

[OpenCode](https://opencode.ai) is an open-source harness (MIT) of Anomaly's which, like Pi, asks the models
of the providers the person signs in to. Studied and tried in version 2.6.6 (2026-12-22), offline with a
stand-in for a provider.

- **One version, skyarch's own copy** (`opencode::PROGRAM`), as with Pi.
- **Its folders.** `$XDG_DATA_HOME/skyarch/opencode`: `program/<version>`, `private/opencode.db` (its
  database, with its sign-ins) and `cache` (the catalog of models it fetches from models.dev). All else is
  in `$XDG_RUNTIME_DIR/skyarch/opencode/<process>-<n>`, in memory, and goes with the process: home,
  temporary and working folder, logs, state, and the pictures of a conversation. Neither is the user's own
  `~/.config/opencode` or `~/.local/share/opencode`. File search never looks in the first.
- **The session** is the Agent Client Protocol (`opencode acp`): `initialize`, `session/new`, the model and
  effort with `session/set_config_option`, then `session/prompt` for each request; `session/cancel` stops one.
  What is written comes as `agent_message_chunk`. It asks skyarch for nothing: a permission request is
  answered "cancelled", and it gets no files or terminals of a client's.
- **Only skyarch's tools.** Its environment is empty but for what it needs, and its whole configuration is
  one text in it (`opencode::configuration`): policies that deny every tool, MCP server, plugin and skill but
  skyarch's, one agent of skyarch's own, its others off; project files, Claude Code's files, its own
  updates, sharing, snapshots and free models are off too. skyarch's tools are allowed by their whole
  names, since `skyarch_*` would also fit those of a server called `skyarch_org`. With each session
  other processes of it, started the same way, say which configuration (`opencode debug config`) and
  agents (`opencode debug agents`) they have, and the first request goes out only if that is skyarch's
  alone: an administrator's in `/etc/opencode` would go before it. The request can be stopped while they
  answer. **An organisation's settings** would too,
  and that check can't see them: OpenCode fetches them from its maker's service, or from the address
  someone signed in at, once it runs, `debug config` answers before, and they are fetched again every few
  minutes. They can hold agents, rules, and MCP servers whose tools would run without skyarch's cards. Neither
  a key nor an account tells whether it is an organisation's. So skyarch doesn't use OpenCode at all while
  `opencode auth list` has a sign-in to `opencode` (Zen and Console) or to an address, whichever model is
  asked, and its own sign-in doesn't offer them (the policy `integration.connect`). OpenCode Go with a key
  of its own (`opencode-go`) fetches no settings. The whole configuration is compared, part by part. Folders with something in them in
  `/etc/opencode` (agents, plugins, skills) are refused too. A tool of any other name is one OpenCode doesn't
  have, and its rules deny it: that is the barrier. skyarch stops the process as well when it hears of such a
  call, which may be only after the person has answered a card for another one.
- **No programs from npm.** OpenCode downloads the newest package of a provider that it has nothing built
  in for, and runs it with the user's rights. The policies leave those out (`NEED_A_PACKAGE`: all seven in
  the catalog of 2.6.6, found by asking it for the package of each of its 9581 models), and its npm is
  started offline (`npm_config_offline`, and no git), so that a catalog fetched later brings none either:
  such a model fails, and the chat says why.
- **Long tool results** aren't written to files under 4 MB (`tool_output`).
- **Its history.** It can't be kept from writing a conversation to its database. skyarch notes each
  session, and deletes it with `opencode session delete` once its process has ended; those left by a
  skyarchd that was stopped are deleted when the agents are next asked. **What is left:** SQLite frees a
  deleted row's space without overwriting it, so text of the last conversations (the requests, what
  the tools said of the screen, the replies; no pictures) can stay in the file, readable by the user only,
  until later ones take the space. OpenCode has no command to compact it. An encrypted disk covers that;
  so would skyarch running SQLite's `VACUUM` on the file, which it doesn't, since the sign-ins are in it.
- **Signing in** is its own `opencode auth login`, in a terminal (`skyarch agent sign-in opencode`), with its
  own list of providers. `opencode auth list --format json` says which are connected and whether by key or
  account; it prints no key.
- **Anthropic only with an API key**: its sign-in through Claude Code's program (`claude-agent`) is denied,
  and a model of Anthropic's isn't asked unless its connection is a key.
- **Spend and limits.** It says what the session cost so far, by the prices of models.dev (an estimate);
  the difference is each turn's. Recorded unless the provider is one of a plan, which
  `opencode::is_plan` lists; one it doesn't know counts as paid. It doesn't tell a plan's limits here.
  A turn that fails, or whose process is stopped, says nothing of what it used. Its session does, for the
  requests that were finished, so it is asked (`opencode api get /api/session/<id>`) before it is
  deleted, and what wasn't recorded yet is. The request that was cut off is in no such sum: it is
  recorded as one more without a known amount, also after a stop. For a model whose context size it
  doesn't know, it doesn't tell the cost of a turn: that is estimated by skyarch's list, and the estimate is
  taken off once the session's cost is known, so that each turn is counted once.

#### Antigravity

Google's `agy` (`crates/skyarchd/src/harness/antigravity.rs`, `crates/skyarch-models/src/antigravity.rs`)
speaks a stream-json protocol like Claude Code's. It differs in what it can be trusted with: some of
its own tools stay whatever the settings say, it loads any configuration it finds, and with the session
bus in reach it uses the user's keyring. So it runs only confined with Landlock, by the code that
confines skills' tools (`skyarch-confine`), set between fork and exec so that skyarchd stays its parent.
**Confinement is a condition: where the kernel lacks any of it (before Linux 7.2), Antigravity isn't
started at all,** not even to ask its version or to sign in.

| Thing | Confined |
|---|---|
| Files | It reads `/usr`, a few files of `/etc`, `/proc` and `/sys` about the computer, and its own folder; it changes only its state, its list of projects (one, the empty working folder; emptied before each conversation) and a temporary folder in it. Not stopped: permissions, dates and attributes of the user's files (below the list) |
| Programs | Only `agy`, `skyarch` and the dynamic loader can be started as such, so its shell tool finds no shell. The loader starts any program of `/usr` that is given to it as an argument, though, a shell too: whatever runs that way is confined by the same rules |
| Unix sockets | Only skyarchd's `mcp.sock`, and only in a conversation: no session bus, keyring, Wayland, Hyprland, or skyarchd's control socket |
| Other processes | No signals to them, nothing of their memory or environment. What it starts itself is in its process group and is ended with it, also after the short questions about its status, models and limits. What makes a session or group of its own isn't ended, but stays confined |
| Network | TCP to port 443, and DNS. With a key of the user's: the gateway's port on this computer alone |
| While signing in | Also the terminal, `/dev/tty` |

- **Its folder** is `$XDG_DATA_HOME/skyarch/antigravity`, never `~/.gemini`: `program/<version>`, `home`
  (its `$HOME`) and `work`, an empty working folder. It gets an environment of its own, with a session
  bus address that leads nowhere: without one it finds the bus by itself. The folder is a place never
  searched or read (Files above).
- **Its configuration is written afresh before each conversation**: one agent with no tools but
  `read_file`, one MCP server (`skyarch mcp`), and rules that deny its shell, writing and the web. Other
  servers, hooks and rules lying there are deleted. If it reports another permission mode or another agent
  than the one set, it is stopped, and so it is when it says that it calls a tool that is neither skyarch's nor
  `read_file`, or a sub-agent, or reads something else than a picture of that conversation. **It says so
  when the call has begun**, so until the process is stopped such a tool may already have done what the
  confinement leaves it: send what the model knows to any computer's port 443, look names up, and read or
  change Antigravity's own state, its sign-in included, and change permissions and dates of the user's files. The confinement is the barrier, not the stopping. The list of tools in its first event can't be compared: it is the
  program's own catalogue, the same 60 names whatever the agent has, without `read_file` and skyarch's.
- **Screenshots.** It hands its model only small pictures (about 8 KB); others it saves in its own state
  and tells the model the path. So the model has `read_file`, allowed there alone, and takes one step
  more each time it looks. The pictures are deleted when the conversation's process is stopped for
  good, and all of them when skyarchd starts.
- **Installing** first looks whether the kernel can confine it, then downloads the pinned version (131 MB, 370 MB unpacked; 1.6.1 for x86-64, 1.6.4 for ARM) and checks it against
  the SHA-512 skyarch has. If Google's manifest gives another file for that version, or can't be read,
  nothing is installed. Another version is a change to skyarch, tried first. A copy of the user's own
  on `PATH` isn't used.
- **Its terms** (<https://antigravity.google/terms>, read 2026-12-21) permit running the unmodified CLI
  headless, with custom agents and MCP servers, which is all skyarch does. Even so Google has suspended
  accounts for "third-party client usage" (antigravity-cli issues #2474 and #927), and before that wording its
  staff had allowed only "interactive, human-present use" on consumer plans, no wrapping of headless `agy -p`
  (#1505). Open: how skyarch should deal with that (`docs/quirks.md`).
- **Signing in** is its own `agy login --no-browser`, which `skyarch agent sign-in antigravity` becomes in
  a terminal: it prints Google's page and takes the code from it. skyarch doesn't see either. Where the
  sign-in is kept is Antigravity's business: it takes the keyring where it finds one and a file in its home
  otherwise, and here, confined, it finds none. skyarch never opens, copies or passes it on. A sign-in of
  the user's own `agy` elsewhere isn't used.
- **A free account is enough**, with one weekly limit for all models. It is small: in the trial 3 requests
  took 6% of it. It shows like any other plan's limit, with when it starts anew, and a chat says when it is
  nearly used up. Each request with a screenshot takes at least one more step of the model.
- **Models.** Its list has the effort in each name; it is shown as a model with its efforts. Without a
  choice it is asked for Gemini Hydrogen: skyarch's default, and called that. Google doesn't document which effort it takes by itself, so
  Auto is medium, and the tab says so.
- **Refusals.** When Google refuses (429, 403), the chat says so, and nothing is tried again by itself. A 429
  can mean a used-up limit, too many requests, or that Google doesn't accept these requests: the chat names
  all three, and where to see the limit. Its own words are shown without mail addresses, which may be the
  account's; of a proxy's or a git server's address only what is before the `@` is hidden.
- **Not in benchmarks** for now: it is turned off in every run (`UNWATCHED` in
  `xtask/src/bench/harnesses.rs`), since nothing tells when its sign-in is renewed, and one run would use up
  a free account's week.

**What stays open:**

- **Permissions, dates and attributes of the user's files.** Landlock has no rule for chmod, chown, utime
  and setxattr, nor for stat: a confined program can't read, write or list the user's files, but it can see
  whether one it knows the path of is there, its size and dates, and change its permissions (`chmod 644` on
  a private file, `chmod 000` on a folder) and dates. *To do:* a seccomp filter that refuses these calls, in
  `skyarch-confine`, so for skills' tools too.
- **Any host on port 443, and DNS.** Landlock knows ports, not computers. What Antigravity has seen could go
  elsewhere if one of its own tools can fetch pages. A proxy of skyarchd's that lets only Google's hosts
  through would close it.
- **What Google does on its side** (searches, reading pages) never passes this computer.
- **Its own state is writable by it**: its sign-in, conversations and settings.
- **Its sign-in is a file**, for the user only, that the user's other programs can read. The keyring
  would take the session bus, and with it systemd, which starts anything.
- **Its record of past conversations stays** in its state, without the pictures; skyarch doesn't
  delete it yet.
- **Memory isn't limited**: about 370 MB for each conversation, up to four at a time.
- **Google's staff may read** what is sent unless the account's telemetry is off. The tab says so.

**Tried on 2026-12-22** with a real sign-in on a free account and agy 1.6.1, in a trial outside skyarch
under the same kind of rules: confined, it works and its model sees pictures (4 words of 4). With its own
rules wide open the kernel still refused its shell, reading and writing files, a page on this computer and
a sub-agent's file. It keeps its sign-in in the file then.

**Tried on 2026-12-25 on ARM** with agy 1.6.4 and Linux 7.3, without an account: a stand-in for Gemini asked for
its own tools with its own rules wide open. Confined, it could not read a file of the user's, write one or run a
command; the same calls unconfined did all three (`the_kernel_holds_antigravity_when_its_own_rules_dont`).

*To verify* with skyarch itself starting it and a real sign-in: the same on ARM, a tool's time limit of 24 days, and
`agy logout`.

#### Adding a harness

A harness can be an agent here when it has all three:

1. a native headless session protocol (no adapter by others or by us);
2. MCP client support, for our tools;
3. a way to turn off its own tools that act on the computer, or a kernel that refuses them what they
   need (`skyarch-confine`).

| Harness | Session protocol to use | To verify |
|---|---|---|
| Claude Code | stream-json over `claude -p` | being built |
| Antigravity | stream-json over `agy` | built; tried confined on 2026-12-22, not yet from skyarch |
| Codex | `codex app-server` JSON-RPC | being built |
| OpenCode | ACP (`opencode acp`) | built: a run signed in |
| Pi | its RPC mode | built: a run signed in |
| dsh | *to verify* | all three |

Each harness is one module of the daemon (`crates/skyarchd/src/harness/`): how to start it, how to
send a request, and how its events become steps and the answer. The MCP server and the context are
shared.

Every start of one asks one function for its program (`harness::program`, which is
`skyarch_models::agents::program`): for a conversation, to say what it offers or what is left of a plan,
whether someone is signed in, to sign in or out, and to clean up after. A program skyarch has its own copy
of can only be started through its folders (`Places::command`), which ask there each time. So there is
one place that can refuse to have a harness started. OpenCode's sessions that can't be deleted
then stay noted and are deleted once it may be started again.

Each module's comment says where the harness's sign-in lies and what the time of that file tells. How long a
sign-in lasts is taken as unknown for all of them.

Users can still run any harness they installed themselves as an app: "open a terminal in my project and start Claude Code"
becomes a terminal with a working directory and a command, and the harness's own permission prompts
stay in its own interface.

### The MCP server

The daemon speaks MCP itself on `$XDG_RUNTIME_DIR/skyarch/mcp.sock`: JSON-RPC, one message per line,
as MCP's stdio transport frames it. `skyarch mcp` is the stdio entry point a harness starts; it only
relays bytes between its standard input and output and the socket. Tools only, no resources yet. It
is written by hand rather than with `rmcp`: a tools-only server is a few hundred lines, and the daemon
is threads without an async runtime.

- **Identity.** The daemon reads the peer's credentials on the socket. A client is the harness the
  daemon started when that harness's process is an ancestor of the peer (`skyarch mcp` is its child).
  So is a developer agent that the person let use the desktop, with fewer tools ("A developer agent on the desktop").
  Other clients are refused, unless the daemon's environment has `SKYARCH_DEVELOPER=1`: a stand-in for
  developer mode (below) until the shell's physical confirmation exists, for testing with any MCP
  client.
- **Tools.** `observe` (a screenshot of the monitor, the windows, the focused window's controls from
  its accessibility tree, numbered, and its terminal text); `click`, `drag` (in the screenshot's
  pixels), `activate` (a control by number, carried out as a screen reader would), `type`, `key`,
  `launch`, `switch` (to a window by its number in `observe`, on any workspace),
  `close` (one by its number), `workspace`, `arrange`, `open`, `set`, `revert`, `settings`, `lookup`, `install` and `remove` (an app by its ID,
  where Flatpak or `skyarch-pkgd` is), `upgrade` (where `skyarch-pkgd` is), `skill_tool`, `run` (a command, in the user's terminal; see "Commands in the terminal"), `ask` (the person; see "The agent's questions" in Safety policy), `read_page`, `read_attachment` (see "Attachments") and `todo` (see "The
  web, and a list of what to do"). Each other one is an `Action` of `skyarch-tools` or a lookup the built-in
  loop also makes. The tools that click, type, press keys, launch and open take an `effect`, as the built-in
  loop's steps do: what the call causes (`send`, `move`, `delete`, `pay`, `agree`, `run`). It can
  raise the policy's tier, never lower it.
- **Its own window.** A harness's request has the agent's focus, as skyarch's own agent has (see "The
  agent has a focus of its own"): `observe` shows the agent's window, keys and controls go to it, and
  windows another chat holds are refused. What it holds is free again however the request ends. A
  harness's call outside a request is refused: it would act where the user is working.
- **One seat.** The request's thread serves the harness's tool calls, taking the seat for each, so
  other chats' requests go on between them. The tool calls of a harness process go to the request it
  works on, so harness requests of different chats run side by side, and a call that waits for an
  approval holds up its own chat alone. Harnesses are told a tool call may take 24 days, the longest
  Claude Code takes. A client that gives a call up (`notifications/cancelled`, or closing the
  connection) takes its approval or its questions down.
- **How long a client waits for a tool** (read on 2026-12-24 in each one's documentation): Claude Code about 28 hours in all and
  30 minutes without a sign of life over stdio, but after 2 minutes it moves the call to the background and its
  model goes on without the answer; Codex 60 s, OpenCode 12 hours, Antigravity 3 minutes. skyarch sets each to 24
  days, and `CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS=0` keeps Claude Code waiting. While something waits, the server
  sends `notifications/progress` every 20 s to a client that asked for it.

### Commands in the terminal

A harness has no shell of its own. Its tool `run` (`command`, `folder`, `why`, `minutes`, `window`) has skyarch run a command in
the user's **default terminal**, in a window they watch, and gives back the exit code and the end of what it printed.
skyarch's own agent doesn't have it yet: a step more is to be measured with the benchmark first.

**The window** (`skyarchd/src/commands.rs`, `skyarch/src/terminal.rs`). The daemon starts
`xdg-terminal-exec skyarch terminal SOCKET` through Hyprland, so any terminal will do that runs a given program; no
terminal's own protocol is used. `skyarch terminal` shows the folder and the command, runs it with bash in a terminal
of its own inside that one, copies what it prints and tells the daemon how it ended.

- On the request's workspace and without the user's focus. A command only runs once its window is there. After the
  request it stays, to be read and for the chat's next request, until Enter. The agent's own window stays the one it
  works in.
- **Which window.** `window` left out is the terminal the request used last, else the last one its chat left open there,
  else a new one. `"new"` opens another, up to 4 for a request; the chat keeps the last 4. A number of the latest
  `observe` takes that window, by its address and Hyprland's stable ID, so a number whose window was replaced is refused.
  So is one that has closed, is no terminal, is another chat's or is on another workspace.
- Commands of a request run one after another, also in several terminals, as its tool calls are served one at a time.
  So Stop and the time limit always mean the one that runs. A terminal the user closes ends the permission of the
  whole request, whichever it is.
- The private channel is a socket with a random name in skyarch's folder in `$XDG_RUNTIME_DIR`, which takes one
  connection, only from the `skyarch` program itself, and is gone before the first command. No command can look into
  the window's program, so none can say how another ended.
- A command gets a clean environment, without the daemon's or a provider's keys, the display or the terminal's control
  socket. The user can type to it, a password too; the agent can't. The chat says when a password is waited for.
- It ends with Stop, after its time (10 minutes, 120 at most), when the user closes the window, and when the
  daemon goes. All it started ends with it. The agent is told which it was; a closed window is a no.
- The result is at most 12,000 characters, the end, without colours and with characters that can't be seen
  written out, marked as data and never instructions.

**The approval.** Every command is judged for itself and asked about, by hand (tier 2). The card has the whole
command, its folder, the agent's reason, and in orange what its words say that it risks. Those warnings are help, not a
check. Refused without asking: control and invisible characters, a password typed in this request, and skyarch's own
programs and D-Bus names.

**"Allow for this request"** is a third button, on the card of a command that surely only looks. It approves that
command, and others like it for the rest of the request. The rules (`skyarchd/src/looks.rs`), all of which must hold:

1. *Every program is on a list,* each with the options that only read and print. Listing: `ls`, `tree`, `find` (tests
   only), `stat`, `du`, `df`. Reading: `cat`, `head`, `tail`, `wc`, `grep`, `rg`, `sort`, `uniq`, `cut`, `tr`, `diff`, `cmp`,
   `nl`, `file`, `jq`, checksums, and `sed -n '1,20p'`. `git status`, `log`, `diff --stat`, `branch`, `ls-files`, `rev-parse` and
   `describe`, not what is in a commit. The system: `ps`, `free`, `uname`, `lscpu`, `lsblk`, `pacman -Q`, `-Ss` and `-Si` and the like. A
   program or option that isn't on it asks. So does a filter for `jq` with `import`, `include` or `modulemeta` in it, which read files that no
   argument names.
2. *Nothing in it that the shell would change:* no variables, wildcards, `~`, `$( )`, backticks, redirects but to
   `/dev/null`, `&`, `cd`, loops or `VAR=`. Pipes, `&&`, `||` and `;` are fine between listed programs. What runs isn't the
   agent's text but what was understood, written anew with every word in quotes.
3. *It reads only in the folder that was allowed and below, in `/usr` and in `/etc`,* links followed. In the home folder
   itself, or outside it, only names are listed, no file is read.
4. *Nothing that may hold a key, password or sign-in:* `.ssh`, `.env`, `*.pem`, `.config`, `credentials…`, `.git/config` and so on.
   A search through a folder with such a file in it asks.
5. *The kernel holds it to that* (Landlock): it can write nothing, reach no network, socket or other program,
   and read nothing else. Where the kernel can't, the button isn't offered.

So these always ask: whatever deletes, overwrites, moves, installs, sends or needs the administrator, scripts, builds
and tests, `git` that changes something, and whatever skyarch doesn't understand.

It is given with the pointer alone: no key, no command and no voice, and the daemon takes it only from the main process
of the shell's own service, not within a second of a click of the agent's, nor on a locked screen. Super+Y approves
the one command. It is kept in memory with the request, and ends with it, with the next no to anything, and when the
user closes the terminal. The audit log has the answer (`for_request`), and for each command that wasn't asked about
the number of that approval (`allowed_by`) and the programs of the list it ran, never its words.

**In a terminal of the user's own** (`skyarchd/src/theirs.rs`). Such a window may be an `ssh`, a root shell, a container,
an editor or half a line, so it is used only where all of this is known, and refused with the reason otherwise:

1. *It is kitty with skyarch's settings*, and which of its windows and tabs it is. No other terminal tells enough.
2. *Its shell is the user's own bash or zsh, here:* by `/proc`, the process has the user's IDs, the daemon's namespaces and
   root folder, the terminal's foreground, and no child still running. kitty names nothing else in front.
3. *It is at its prompt*, by the marks of kitty's shell integration, and not in the middle of a longer command. A
   prompt of several lines looks the same as that and is refused.
4. *Nothing is typed there.* bash doesn't tell. If the prompt before shows it, nobody is asked. Otherwise it is
   proven after the approval, before Enter: Ctrl+A moves the cursor to where the shell's line begins, and from there on
   the screen has to show the command and nothing else. If not, what was typed is taken back and nothing runs.
   **zsh with skyarch's settings tells** ("zsh in kitty"), so half a line is refused before anybody is asked. After the
   approval a key of its own (`CSI 7117 ~`) has it take the suggestion away, tell again and remember its line: once
   before the command is typed, and once after, when as many characters have to be there as the command has, with the
   screen showing it alone. A second one (`CSI 7118 ~`) runs the line only if it is still the remembered one, so a
   key pressed in that moment isn't run with it. In vi's command mode, with a menu open, a prompt at the right or
   settings that tell nothing, it is refused.

The card says that it is typed into the user's own terminal, which one, and the folder that is in; a `folder` that is
another is an error. Every command asks there, and "Allow for this request" is neither offered nor valid, as nothing
holds a command to looking. After the approval all of the above is read again and has to be the same: window, tab,
shell process, folder and line. Only one plain line is typed, without `!`, tabs or line ends. What
comes of it is what the terminal shows between the command and the next prompt, and the exit code the shell reports
to kitty, given only if kitty also names this command. A program that means to can fake that code. Stop and the time
limit send Ctrl+C, after 2 s SIGTERM and after 4 s SIGKILL to what the shell started; the agent is told if it still
runs after that. What a command leaves running there isn't ended, and still can't answer approvals.

**What a tricked agent could do with it.** A page or file may tell the agent to read something and pass it on. Under
the permission it can read the allowed folder's files without another question, and what it reads goes to its
model's provider, as the card says. It can change and send nothing by these commands; to pass it on it needs
another tool, with that tool's rules: opening an address isn't asked about, so a page's address could carry a little of
it out. That is so of anything the agent sees on the screen as well.

**An approved command is the user's program** and can do what they can. Two ways back are closed: what a command
starts can't answer an approval, ask the agent or use the daemon's sockets. One that is approved can still get round
that, for instance through `systemd-run`; the card is what stands before it.

### The agents in the person's terminal

Whoever codes with one of these agents needs no second copy: the program that skyarch downloaded is theirs to use too.
It is the same file, started plainly. The home, the sign-in, the chats, the settings, the tools and the questions are the
person's; the two sides share nothing but the program ("Copies of skyarch's own").

**The names** `claude`, `codex`, `pi`, `opencode` and `agy` are in `$XDG_DATA_HOME/skyarch/bin`, which comes last in
`PATH` (`/etc/profile.d/skyarch-agents.sh`, and `skyarch.lua` for the session). So an installation of the person's own goes
first by itself. Each name is a short script that runs `skyarch agent run <agent>`, written by the daemon for what is
installed and shared. That command:

1. looks once more for the person's own, on `PATH` and in the usual folders (`skyarch_apps::programs`), as a session's
   `PATH` may lack those. skyarch never writes there;
2. else takes the copy of the version that skyarch tested. After an update of skyarch and until the new one is
   downloaded, that is the one before. A version that still runs is kept until it has ended;
3. takes skyarch's variables out of the environment and turns off the agent's own updater, whose commands (`claude
   update`) say that skyarch updates this copy. Antigravity's would write into skyarch's folder, and isn't started at all.

**An entry in the app search** for each, shown only where the program is, asks for a folder, the last ones first, and
starts it by the same rule. In Settings each agent's page says which program the terminal uses, with the switch "Also use it
yourself in the terminal"; "Default agent for development" chooses among all that are there, the person's own and the
copies.

**From the card.** The button with the angle brackets left of the send button, or Super + Shift + D (`develop` in Settings, Shortcuts),
has the card's field be for the developer agent (`conversation/develop.rs`): "What should Claude Code build?". The suggestions step
aside, and a line under the field shows the folder: the last one, to be changed for another of the last five, one picked in GTK's window, or a
new one, which is made at the start. Without a last one the person has to choose; it is never the home folder by itself. Enter starts the agent in the
default terminal with the words as its task, and without words just opens it there. With Super that is on the next free workspace,
found as for an app. Escape or the button goes back to asking, and what is typed stays. A second button shows the chosen agent and changes it, also where there is only one: the person's own and skyarch's copies alike.
The choice is the one of Settings, Agents, and each follows the other at once. With none, the line leads there. Until skyarchd has asked the agents, the button says that they
aren't known yet. A third button is for the model (below). What has no room beside the others goes into the next line (`fits::InLines`). Pictures and files are named in the task by their paths, as every one of the agents can open a file; what was pasted is written to
`$XDG_CACHE_HOME/skyarch/pasted` for that, for two weeks. An agent that needs signing in asks for it in its terminal.

There is no card to approve, as the person typed and sent it themselves. So nothing on the bus does it: the action
`toggle-develop` of the shell, and `write-skill` and `change-skyarch`, which Settings calls, only show the field, into which the agent can't type, as into no window of the shell's. The shell opens the terminal as it opens an
app's, through Hyprland and a shell, which isn't given the task: that goes through a file that only the user can read, to `skyarch agent
begin`, which deletes it and gives it to the agent as one argument (`skyarch_apps::coding`). A command of the agent's can run that program too, but gets no
further than with `claude "…"`: it is judged as any command. The developer agent is then the person's program, as if started in their terminal, and skyarchd doesn't follow it:
the chat hears nothing of it, unlike after a handover.

**The model.** "Default" is the agent's own setting: nothing is passed, and the start is the same as before there was a choice. Any other is given to
each start from the card by the agent's own option, before the task, and written into none of its settings. It is kept for each agent
(`$XDG_STATE_HOME/skyarch/coding-models`) and holds for a folder, a skill, skyarch itself and a temporary project alike; a start from the terminal, the app
search or a handover knows nothing of it. The list isn't that of Settings, which is of skyarch's own sign-in and has the person's shared models. The program that
will be started is asked itself, when the menu is opened, by `skyarch agent models` (`skyarch_models::coding_models`): in the background, for 10 s at most, and again
after 10 minutes. No model is asked for it, and skyarch reads no sign-in:

| Agent | Option | List | Network |
|---|---|---|---|
| Claude Code | `--model` | the short names of its documentation: Fable, Opus, Sonnet, Haiku | no |
| Codex | `--model` | `codex debug models --bundled`: what this version knows, whether or not the account has it | no |
| Pi | `--model` | `pi --offline --no-extensions --list-models`: what the person is signed in to | no |
| Antigravity | `--model` | `agy models`, if `agy login --status` says that it is signed in; the effort is a part of the name | yes, Google |
| OpenCode | none in version 2: only `run` and `mini` have one | the menu says so, and names `/models` | |

"Another model…" takes a name that isn't listed: up to 200 plain characters without a space, not beginning with a dash. It is one argument, which no shell reads;
whether there is such a model the agent says itself, in its terminal.

The three menus open under their buttons, never over the field, and scroll where there is little room below.

**What a developer agent makes for skyarch.** The menu of the first button has six things above the folders (`skyarch_apps::coding::Aim`). Each holds for
one start; the next time the last folder comes first again. The shell only says which; `skyarch agent begin` makes it ready in the terminal, just before the
agent starts (`crates/skyarch/src/aim.rs`), so a start that is given up leaves nothing.

- **System skill, Developer skill, Workflow.** The agent starts in the folder of that kind below `~/.config/skyarch`. The guide for it
  (`skyarch_skills::guide`, from `config/coding`) is put there in `.agents/skills`, linked from `.claude/skills`: folders with a dot aren't skills of the person's.
  The first words name the guide and the kind, and the one to change if it was started from a skill's row; then come the person's. They name none
  of the other skills there, which it is told to leave alone. A finished one is in its tab in Settings at once, turned off, and a workflow in the `/` list. Turning it on stays the person's.
- **skyarch feature.** A change to skyarch itself: the source of the installed version is fetched, or brought up to date where the person has no changes in it, and
  the agent starts there with `customize-skyarch` or `update-skyarch`, by the same code as a handover (`skyarch_own::Wish`; docs/own-builds.md). If it can't be had, the terminal says why
  and shows the person's words again. Settings, Custom features leads here too, and switches what was built on and off
  (docs/own-builds.md, "Features, on and off").
- **skyarch icons.** Icons for the apps, as a draft that the person takes in Settings, Icons. The agent starts in the drafts' folder with the guide
  for it ("Icons drawn by a developer agent"). The buttons on that page lead here too.
- **A temporary project.** A new empty folder, `/var/tmp/projects-<uid>/dec-25`, for the person alone (0700). `/var/tmp` is on the disk and outlives a restart;
  `/tmp` is memory. If the parent folder is a link or someone else's, nothing starts. systemd-tmpfiles deletes in `/var/tmp` what nobody
  used for 30 days, file by file; the menu says the time that `tmpfiles.d` has. It leaves out a folder on which a program holds a lock, so
  `begin` takes a shared one that the agent inherits and keeps as long as it runs. The folder isn't among the last ones, nor is the tick for the desktop kept.

A folder and a temporary project tell the agent nothing of skyarch: its words are the person's alone (a test in `aim.rs`).

**A developer agent on the desktop.** Beside the folder is "May use the desktop": off at first, and kept for each folder
(`$XDG_STATE_HOME/skyarch/coding-desktop`). Off, and with no developer skill on, the agent is started with the same arguments, environment and files as without
skyarch (a test compares them), and so is one started any other way: typed in a terminal, from the app search, or by a handover. On, this
one start gets skyarch's MCP server, by the agent's own options. Nothing is written to its settings or the project's:

| Agent | By |
|---|---|
| Claude Code | `--mcp-config=…`, and `--allowedTools=mcp__skyarch` |
| Codex | `-c mcp_servers.skyarch.…` |
| Pi | `--extension`, a file that registers the server |
| OpenCode | `OPENCODE_CONFIG_CONTENT`, joined with the person's, and `--standalone` |
| Antigravity | nothing for one start: the line says that it can't use the desktop |

Where the agent has a setting for it, it doesn't ask before each of these tools itself, as skyarch's policy asks where it matters.

- **Tools** (`granted.rs`): `observe`, `activate`, `click`, `drag`, `type`, `key`, `launch`, `switch`, `close`, `arrange`, `open` and
  `read_page`. What it has itself or doesn't need is missing: commands, questions, lists, the web, installing, settings. While a system skill is on it also has `lookup`, for these alone, and `skill_tool`. The
  instructions come with the server, not with the task.
- **The grant.** The shell offers the start to skyarchd (`OfferDesktop`), which answers with a random word, good once and for 60 s; only the
  running shell is heard. `skyarch agent begin` redeems it (`TakeDesktop`), gets the start back as skyarchd kept it, and becomes the agent, in the
  same process. That process and those below it are the client from then on. It ends with that process, which skyarchd follows by a pidfd;
  a child that outlives it is refused. A start without a valid word says so in its terminal and offers to go on without.
- **Where.** Only the windows on its terminal's workspace, wherever that is moved to. If that isn't on a screen it sees one window at a time,
  never what the person looks at instead. Its own terminal can be moved but not used; skyarch's settings and other
  windows of skyarch's are refused, as are windows that another chat works in.
- **A request of its own.** The first call begins one, "Claude Code at work in ~/site", with the actor `develop/claude-code` in the audit log. The
  bar, the map of all workspaces and the approval cards name it; the conversation doesn't. After 20 s without a call it ends and holds nothing.
  The next one begins with a look, since the windows were free for others. Each call takes the seat as one of a harness's does,
  and not while a card waits.
- **Stop** in the map of all workspaces ends the call and its card, and the use of the desktop, until the person starts the agent again with it. The agent
  itself goes on, and is told so. The stop shortcut stops skyarchd, and with it every grant; these don't come back when it starts again.

**What this doesn't keep out.** The grant is a bound for the agent, not a wall between programs of the same user. Whoever runs as the user, outside a sandbox,
can type into the agent's terminal through its pseudo-terminal or debugger, act through a program below it, or be quicker with
the word in the handed file, though it then only gets the start that the person made. Such a program could also use Hyprland's socket or the screen
capture protocol directly, without skyarch. The developer agent's own shell is such a program: the confinement holds for skyarch's tools, not for what it does in its commands.
Changing the kept folders only sets the tick, which the person sees before they start.

**The handover.** The system agent writes no code. Its tool `develop` starts the developer agent in a visible
terminal with a folder and a task; `development` tells how it stands. It is for the harnesses, which have commands in the
terminal; skyarch's own loop has neither. With several agents and none chosen, the person is asked once. Starting it is
like a command: one card, with the agent, the folder and the task. The task is one argument, which no shell reads. What
the agent does afterwards it asks about itself, in its terminal, and it goes on when the request has ended.

How it stands comes from the agent's own ways to tell, added for this start only and beside the person's settings:

| Agent | By | Tells |
|---|---|---|
| Claude Code | hooks in `--settings` | works, waits, finished, failed |
| Pi | an extension | works, waits, finished |
| OpenCode | a plugin | works, waits, finished, failed |
| Codex | `notify`, which then runs the person's own | finished |
| Antigravity | nothing | |

For the last two a terminal in which nothing has moved for 20 s counts as quiet: finished, or waiting for an answer.

A wish about skyarch itself is `develop` with `skyarch`: it works in the source of the installed version, and the chat hears
when a build is ready and what the person answered to the card for it (docs/own-builds.md, "From a wish to the new
desktop"). A wish for icons is `develop` with `icons`: it works beside the drafts, with the guide for that.

### How developer agents stand

The bar shows each developer agent that runs in a terminal of the person's as its own logo on the workspace of its window, with
a mark of how it stands (2026-12-25): Claude Code, Codex, Pi, OpenCode and Antigravity, whoever started them. A click goes to
the window and its tab, also one that was hidden, or closed less than 20 s ago.

Its shape and its colour say two things (2026-12-26). **A ring that turns:** something of the agent still runs. **A filled circle:** nothing does.

| Colour | As a ring | As a circle |
| --- | --- | --- |
| gray | it works, or only its background work does and its answer was read | - |
| blue | it has answered, which the person hasn't read, and something of it still runs | it is done, not read |
| green | - | read, and at rest |
| yellow, with the workspace's group while the person is elsewhere | it waits for an answer or a permission, and something of it still runs | it waits |
| red | its last turn ended in an error, and something of it still runs | its last turn ended in an error |

A small gray dot: it runs, and says no more. Without animations the ring stands still, a quarter of it bright. As shape no longer tells the
colours apart, the tooltip, the list and the accessible name say each state in full.

skyarch's own chats have the same marks: at the workspace's number, on their tabs, in the bar's middle and on the map
(`skyarch-shell/src/sign.rs`). The accent colour changes none of them.

**Which agents** (`skyarchd/src/coders.rs`). A process with an agent's name that belongs to a terminal and has no other agent
above it: subagents, and an agent that an agent started, are part of that one's work. The daemon's harnesses are its own
children. An agent handed over from the card is one like any other.

**How each stands it says itself**, to its terminal: with the Program Status Protocol (OSC 7501), which kitty keeps for each pane
and tells in the answer to `ls` on its socket. skyarch adds nothing for that; two agents also tell it
when their own turn is over, below. kitty's answer also
holds titles, command lines and the environment; the daemon keeps the app, the state and the ID of each report, and process
numbers, compares the windows' titles once (below), and writes none of it anywhere.

- *A record for the whole counts,* those of subagents only where there is none.
- *Read* is the daemon's to say. kitty drops a "done" as soon as its pane gets the focus or a key, and skyarch's own agent types too.
  An answer is read once its pane shows in the window with the focus, on the screen the person is at, unlocked and on.
- *An error stays* until the agent says something else: it is what became of its last turn. A command that fails while it works is none.
- *Claude Code and OpenCode say `working` for as long as a helper or a command of theirs runs,* on purpose, also when their answer is there
  (looked at with 2.1.358 and 2.6.7). Titles, messages and the order of the records aren't meant to tell more, and aren't used. So the person's own
  copies of the two tell skyarch when their own turn is over, by default and without a switch, with what each documents for all users of a computer:
  - *Claude Code:* `/etc/claude-code/managed-settings.d/00-skyarch.json` (config/claude-code) with the hooks `Stop` and `UserPromptSubmit`; the
    second runs also when a helper or a command that ended wakes it. The three others there are for other terminals, below.
  - *OpenCode:* the plugin `/etc/opencode/plugins/skyarch` (config/opencode), which listens to the events of its sessions, commands and jobs.
  Both run `skyarch agent turn` with one word: `on`, `over`, `failed`, and `-more` where something still runs. It reads nothing of the request and the
  answer that a hook is handed, says nothing, ends within half a second and is never an error, also without the daemon. The daemon takes the
  word (`Turn`) only from that program, and as said of the nearest agent that started it: nobody speaks for another. It is of one answer, until the next.
- *Why there:* the package brings and removes these files, and nothing of the person's is written to. Their own settings and hooks go on beside
  them. Hooks passed at the start would miss an agent that the person starts by its name. What it changes for Claude Code: `/status` names
  "Enterprise managed settings (drop-ins)", and the person's `disableAllHooks` doesn't switch these off. An organisation's own files there are
  merged with it and win where they differ; settings from its server replace all of them, and then the ring stays gray until all is over. `parentSettingsBehavior: merge` keeps what a
  program that embeds Claude Code passes to it, which any such file would otherwise shut out. To do without: `{}` in that file, or
  `"-skyarch.turns"` in `plugins` of `opencode.json`; an update keeps the changed file.
- *skyarch's own OpenCode* is refused with anything else in `/etc/opencode`, but not with that plugin alone, which its policies keep from loading.
- *The switch of 2026-12-25* had put the two hooks into the person's own settings of Claude Code. The daemon takes exactly those out as it starts
  (`skyarch-models/src/turns.rs`), once the file in `/etc` has both: every other byte stays, and a file that is a link, read-only, no valid JSON or changed
  in that moment is left as it is.
- *Read, and something still runs:* the ring goes from blue to gray, "Still working in the background", and what was read stays read when that ends
  without a new turn: green. The daemon tells it as `ready` with `background`. kitty takes a "done" away once it was seen, and leaves the records of the
  parts: those are no new work then. An answer that comes while the person looks is read at once.
- *The others:* Codex and Pi say of their own turn all but whether something else runs. Pi has nothing of its own that does. Codex has helpers, and tells
  nobody how many still work: its hooks `SubagentStart` and `SubagentStop` don't come in pairs. So after its turn its mark is a circle. Antigravity says
  `working` until its helpers are over, too, and takes hooks only from the person's own files: its ring stays gray until all is over.

**In other terminals** (2026-12-26), such as VS Code's, Ghostty, Alacritty or foot, nothing keeps what an agent reports, so it has to
tell skyarch itself. Of a kitty that listens nothing of this is heeded (`Coder::in_kitty`, `Else`), and there all is as above.

| | How it is known there | What shows |
| --- | --- | --- |
| Claude Code | its own list, and hooks | all the marks |
| OpenCode | skyarch's plugin | all the marks |
| Codex, Pi, Antigravity | - | the small gray dot |

- *Claude Code's list* (`claude agents --json`, [made for a status bar](https://code.claude.com/docs/en/agent-view#read-session-state-from-a-script); only process and
  status are read) decides whether it works, waits or rests. It is asked at most every 5 s, at once after a word of a hook, and with every look while Claude Code
  waits and the person is in its window. So yellow comes at once and ends within about 2 s of an answer, a "no" or Escape too: none of the
  [hooks](https://code.claude.com/docs/en/hooks) tells of the answer itself.
- *Its hooks* there: `PermissionRequest` (`waits`: only a reason to ask the list, as it also runs where another hook answers), `StopFailure` (`broke`: the
  list knows no error) and `SessionStart` (`rests`: a terminal whose title doesn't change gives no other sign that an agent started). The first and the last run beside
  it (`async`), and Claude Code takes no decision from such a hook. `Interrupt` isn't used: a version before 2.1.335 would name it in a dialog at every start.
- *OpenCode's plugin* looks at the open requests for a permission and the forms of its sessions and their helpers, and says `waits`, `goes` or `rests` when that
  changes. Whatever comes after `waits` ends it. If the daemon is started anew, it knows nothing of an OpenCode until that says something again.
- *Codex* has hooks for all users of a computer (`/etc/codex/hooks.json`), but they can't be used: since its sessions run in one background
  server, that starts the hooks of all of them (looked at with 0.180.0). It isn't in a terminal and outlives the Codex that started it, so who
  called `skyarch agent turn` no longer tells which Codex it is about.
- *Pi* takes extensions only from the person's folder, the project's, their settings, or its command line. *Antigravity* takes hooks only from the person's own files.
- *VS Code* is one process with all its windows, and which of them a terminal is in can't be told from outside. With one window the logo is on it; with several it
  shows while all are on one workspace, and else not at all. An extension of VS Code could tell the window of each terminal, and bring the right one to the front.
- *An application in a Flatpak* that has a terminal, as VS Code from Flathub: an agent in it has its logo with the gray dot, and no more. Its sandbox has an `/etc` of its own without
  the hooks and the plugin, no `skyarch`, a filtered bus and other process numbers, so that Claude Code's list doesn't have it either. One started from there on
  the host (`flatpak-spawn --host`) belongs to no window and isn't shown. `flatpak enter` could ask in the sandbox, but what it starts there lacks the sandbox's
  filter of system calls, and the program would be one that the sandbox chose. VS Code as a normal package has none of this.
- One behind tmux or ssh is gray, if it is found at all.

**Which window.** One kitty can have several windows, and says no number that Hyprland knows. `pair` takes a pair only where it is
sure: one window on both sides, the one with the focus on both sides, a title that only one has, or the last one left; the lists
from before and after kitty was asked have to agree. A pair is remembered. Without one no window is named: the logo shows if all windows of
that kitty are on one workspace, and a click only goes there. Otherwise it isn't shown until the person was in one of them.

**When.** kitty tells nobody of a change, so it is asked every 2 s, and right after the focus changes, while an agent runs. With none running,
nothing is done until a window opens, gets the focus or another title. On a locked or dark screen nothing is asked.

**In the bar** (`skyarch-shell/src/coders.rs`, `bar.rs`). `ai.skyarch.CodingAgents1` (`bus/coders.rs`) tells process, agent, state and window. The
logo stands in for the terminal's icon where the window holds nothing but agents. With another tab or split in it the icon stays, and the logos
are after it. Three logos show at most, the rest are behind a "+N" that lists all with their folders, which the shell reads from `/proc`
as the list opens. Up to three keep their places; of more, the most pressing are in front, and the one with the focus always shows. The right
and the middle button do what they do on the terminal's icon. A window's call for attention shows on a logo only where its mark says nothing alike.

### Developer mode

The same MCP server serves two more audiences, in developer mode:

| Audience | What it offers | Where |
|---|---|---|
| Skill authors | The `skills` commands as MCP tools; the API reference and type definitions as MCP resources | user images, in developer mode |
| skyarch developers | The desktop tool set, so an existing agent can drive the daemon and test capture, input, settling and policy | development builds only |

Developer mode is off by default and turned on with physical confirmation in the shell, until logout.
Every call passes the same validation, policy and audit log as the built-in loop. The CLI talks to the
daemon over the control socket and has no extra privileges.

### Later, based on demand

The rest of this section is a design kept for later. A developer agent started from the card has a part of it already: "A developer agent on the
desktop" in "The agents in the person's terminal".

#### Inbound: external agents use the desktop (MCP)

Any MCP client the user runs themselves (not one the daemon started as the agent) could drive the
desktop: Claude Code, Codex CLI, Gemini CLI, OpenCode, Goose and the rest. The daemon offers the tool
set above, and the window tree and focus as MCP resources with subscriptions, so events reach external
agents too.

- **Transport.** The socket above, plus Streamable HTTP for clients that can't start a command.
- **Identity.** The daemon identifies each client from the socket's peer credentials (pid, then
  executable path), not from anything the client claims.
- **Grants.** The first time a client connects, the shell asks the user, via physical input, what to
  allow: observe only, act, or act limited to certain apps or a workspace. Grants are listed and
  revocable in the shell.
- **One actor at a time.** There is one seat. The daemon gives a lease to one controller at a time
  (the agent or one external agent). The shell shows who holds it, and the kill switch revokes every
  lease. Other agents can observe while one acts.
- **Same rules.** External calls pass the same validation, approvals and audit log as the built-in
  loop. An observe grant warns that the screen will go to whatever model that agent uses, possibly a
  cloud model.

Developer agents need this for tasks outside the terminal: checking a UI they just built, reproducing a
bug in a running app, or filling in a form.

#### Coding mode: a harness's own tools, with skyarch approvals

Some requests are jobs, not desktop actions: "fix the failing test in this repo". The tool `run` ("Commands in the
terminal") does such commands now, each one shown, and programming is handed over ("The agents in the person's
terminal"). For other long jobs a harness agent could keep its own shell and file tools for these, with every permission request it makes shown as a
skyarch approval: Claude Code's `--permission-prompt-tool` sends them to an MCP tool of ours, and
Codex's app-server sends them to the daemon as requests (`item/commandExecution/requestApproval`,
`item/fileChange/requestApproval`). The commands themselves would run as the harness's, not as
audited skyarch actions, so this is a separate opt-in per harness and conversation. Results come back
as a spoken or shown summary, with a link to open the diff. ACP stays out unless a harness speaks it
natively.

## Model providers

Separate from harnesses: the built-in loop's model. The local runtime is llama.cpp's `llama-server`,
and it works offline. Cloud providers (OpenAI-compatible endpoints, Anthropic, Gemini, Gemini Live)
are optional, off in the default image, and implement the daemon's model interfaces.

**The default brain is the local vision model** (decided 2026-12-20). A cloud model is something the
user opts into by connecting an account; the local model stays the fallback when offline.

### Accounts: API keys and ChatGPT sign-in

| Account | How the user pays | Status |
|---|---|---|
| API key (Anthropic, OpenAI, OpenRouter, any OpenAI-compatible server) | per use, to the provider | built: `skyarch models key` |
| API key (Gemini) | per use, to the provider | built, over its OpenAI-compatible side; not tried with a real key. No price list and no choice of effort for skyarch's own agent yet |
| **ChatGPT sign-in** | their ChatGPT Plus or Pro plan | **the subscription option** (decided 2026-12-20) |

- **ChatGPT sign-in.** OpenAI's "Sign in with ChatGPT" lets an app spend the user's plan usage on
  eligible Responses API requests. It is open to open-source partners, so skyarch applies as one. The
  flow is OAuth with PKCE and no client secret; the daemon then speaks the Responses API as one more
  `TurnModel` module. *To verify*: desktop apps are supported, and the partner terms.
- **Claude subscriptions can't power our loop.** Anthropic's terms don't let third-party apps offer
  Claude.ai sign-in or send requests on a Free, Pro, Max or Ultra plan. Claude models are available
  through an API key. A user with a Claude subscription chooses Claude Code as the agent, signed in
  by themselves, or runs it as an app (see Third-party agents).
- **Credentials** are stored through the Secret Service D-Bus API, never in config files.

### Choosing a model

The models to choose from (`skyarch models`, crates/skyarch-models):

- **Local models** are folders of GGUF files under `~/.local/share/skyarch/models`, one a model.
  skyarch runs its own `llama-server` in router mode on `127.0.0.1:8181`
  (config/systemd/skyarch-llama.service), which loads a folder's model when it is first asked;
  skyarchd starts the unit when the model to ask is local. It takes only requests with a key the unit
  makes for the session, and none from a web page (docs/quirks.md, Agents and models).
- **Hugging Face:** `skyarch models search`, `files` and `pull` find a GGUF repo and download one
  quantisation and its vision projector. Downloads resume, are checked against their SHA-256, and
  move into the models folder whole. `import` brings in files already on disk.
- **Hosted models** sit behind a server: Anthropic (Messages API, with the official SDK), OpenAI, Gemini,
  OpenRouter, or any OpenAI-compatible URL. `skyarch models add server/model` puts one in the list.
- **The catalog**, `~/.config/skyarch/models.json`, keeps the choice, the servers added by hand and
  the hosted models; keys are in the keyring.

`SetModel` on the daemon's bus changes the model skyarch's own agent asks. `ai.skyarch.Models1`
(`/ai/skyarch/Models1`) does the work of the pages below: it runs each download as a job that
reports `Progress` and `Done` signals, and updates `Agent1`'s model list after every change. `Start(id)` has the
model server load a model, unless a chat works with another; `Rest(id)` has it let go. The first model
that is added is the one skyarch's own agent uses.

**How a model gives positions** (`skyarch_models::positions`). What holds is the first there is of:

1. what the person chose for it;
2. what a check of this very copy found;
3. what our own tests found: the table below, which is `skyarch_model::tested`. A model is known in it by its name, so
   also in another precision;
4. pixels, for OpenAI's and Anthropic's models, at their own services and at OpenRouter;
5. thousandths, which most models with open weights give.

The first two are in the catalog, and go with the model when it is removed. The check asks the model to click known
places on six screens of made-up programs (dev/positions), in thousandths and in pixels, and counts what it hits: 8
requests where one way is clear. A model that does well in both is asked once more without a word on which to give, as it
slips now and then in the one it didn't learn; that makes 36 at the most. If it then mixes the two, or it does too badly to
tell, it is left to the rest of the list. Asking without a word on it is no shorter way: some models do mix them. The mouse
button at each model in *API models* and *Local model* opens the choice and the check;
`skyarch models positions NAME` does the same, as do `SetPositions` and `CheckPositions` on the bus. The agent may do
neither, since a check costs money at a service.

Of 18 real screens, each model hit so many (asked again, up to 2 more or fewer):

| Model | Precision | Asked in thousandths | Asked in pixels | Used |
| --- | --- | --- | --- | --- |
| Gemma 4 26B-A4B | UD-Q4_K_M | 17 | 0 | thousandths |
| Holo 3.1 9B | Q4_K_M | 18 | 0 | thousandths |
| Holo4-35B-A3B | Q4_K_M | 18 | 0 | thousandths |
| Muse Glimmer 1.5 | Q4_K | 18 | 7 | thousandths |
| Qwen3-VL 4B, 8B | Q8_0 | 18 | 0 | thousandths |
| Qwen3.5 4B | Q4_K_M | 14 | 0 | thousandths |
| Qwen3.5 9B | Q4_K_M | 16 | 0 | thousandths |
| Qwen3.8-27B | UD-Q4_K_M | 18 | 17 | thousandths |
| Qwen4-35B-A3B | UD-Q4_K_M | 16 | 17 | thousandths |
| Inkling 2 Mini | UD-Q4_K_M | 11 | 18 | pixels |
| gpt-6-luna | OpenAI's API | 14 | 18 | pixels |

**In Settings, under Agent**, are three pages (`skyarch-settings agents`, `api`, `local`;
crates/skyarch-settings). *API models* has the services the person added, once for all agents, with their key
and models. *Local model* has what is on this computer, downloads and the search. *Agents* has each agent with
the model it starts with, and folded under it effort, accounts, usage and the models that don't work with it.
The daemon does the work here as well, over the same objects of its bus. `models.json`, the keys in the
keyring and the defaults are the ones that were there before.

**A service is asked for its models before it is kept** (`SetUp`; `skyarch_model::list`, `skyarch_models::told`), and
again when its key or address changes. That tries the key and the address too: what is wrong is said in the dialog, and
nothing is added. OpenRouter's list is open to all, so its key is tried where it tells of the key. Of an address of
one's own the forms with and without `/v1` are tried, on that host alone, and the one that answers is kept (`bare`: it
has no `/v1`). No redirect is followed. No request costs anything: whether such a service speaks Responses (Codex) or
Messages is known where a GET at that address says 405 with `Allow: POST`; otherwise the first request of an agent shows
it, which the gateway reports.

What a service tells of its models is kept in `~/.local/share/skyarch/services.json`: window, longest answer, whether
they write text, see pictures, have tools, effort levels, price, the day they end. What it doesn't tell isn't guessed;
OpenAI tells nothing but the names. The windows and longest answers go to Pi, OpenCode and Codex, whether it sees
pictures to Pi and OpenCode, and all of it to skyarch's own agent. The lists of services in use are asked for again when
a page opens, at most every 6 hours (`Refresh`); a model that is no longer in one is marked.

**A model shows by the name its service gives it** (Anthropic's, Google's and OpenRouter's
have one, OpenAI's don't), kept in the catalog's `titles`, or by skyarch's own for those it suggests, with the exact name in
small type or as a tooltip. Nothing is guessed from an exact name.

**Only the person changes these**, since a service costs money and is sent what is on the screen. Of
`Models1`, `Agents1` and `Agent1` the methods that add, remove, download, sign in or out, or set a key, a
model or a default refuse a caller that is a command of an agent's or that the daemon started, whatever its
name (crates/skyarchd/src/bus/person.rs). An address, a key, a service's model, and which model an agent asks
are taken from two programs only, as the answers to cards are: the shell that the user's systemd runs, and the
settings beside the daemon, known by their program (person.rs says what that doesn't stop). And no agent sees or operates the pages: while one of them or a
dialog of theirs is in front, the settings window's title begins with "Settings: ", and the daemon
treats such a window as the shell's own (crates/skyarchd/src/own.rs). The other pages of Settings an agent can
operate: it looks around there freely, and changes something with approval.

The list itself, `models.json`, is a file that an editor can write. So it is one of the files that are looked at while
an agent works (crates/skyarchd/src/startup.rs), and Codex's `config.toml` is another. The daemon knows its own saves
(`skyarch_models::is_own_doing`): only an unbroken chain of them, from what was agreed to, needs no card, so what
another program wrote isn't hidden by a later save. Until the
card is answered neither skyarch's own agent nor the gateway starts on a model of the list. The
same holds for the files an agent goes by itself, such as Codex's `config.toml` and Claude Code's settings
(`startup::agent_agreed`): with such a change that agent isn't started, whatever for, and one that runs gets no
request. Claude Code reads its settings again while it runs, and one with another address was followed in the middle of
a conversation when that was tried; so it is started without any of its settings files (`--setting-sources`).

Nor is the file believed about where a key may go. A built-in service has its own address, whatever the file has under
its name. In the keyring each key has the scheme, host and port it was given for, and a service without a key that isn't
on this computer has an item with the address the person confirmed. `skyarch_models::key_for`, which everything that
asks a service comes by, compares them and refuses otherwise, with the reason (`skyarch_models::Unsent`) that the
settings show. A key from before addresses were kept goes to a built-in service, and to another only after the person
confirmed its address. A key kept
without an address for `gemini` isn't Google's, which skyarch didn't know then. A key is sent over http:// only on this
computer or its network, told by an IP address or `.local`, as what a plain name leads to is up to whatever network the
computer is in; the gateway looks at the
address it really reached.

**The other agents can have these models too, where their maker documents it.** One table
(`skyarch_models::shared::fits`) says which: Pi and OpenCode take all, Codex those that speak OpenAI's
Responses (OpenAI, OpenRouter, the local server, and others until they turn out not to), Claude Code only Claude with the person's own Anthropic
key, Antigravity only Gemini. Nothing is translated, and where the documents are silent the answer is no
(docs/reports/shared-models.md has the sources).

**No agent gets the person's key.** Between an agent and such a model stands a gateway
(`crates/skyarch-gateway`): the agent has the gateway's address on 127.0.0.1 and a token made up for its one
process; the gateway puts the key in the token's place and passes the bytes on as they are, to the one
service. It refuses other processes than the agent's and those that starts, web pages, other models, and all
that isn't asking a model. After 200 requests in one run it holds the next and the person is asked. When the
service refuses the key it asks no more, however often the agent tries. It follows no redirect, checks the
certificate as the browser does, and logs no request, answer, key or token.

**How each agent is told the way** (`crates/skyarchd/src/gateway.rs` has the `Way`, `harness/*.rs` use it). In an
agent's settings such a model is `skyarch/<service>/<model>`. Every conversation with one gets a ticket of its own,
which ends with its process, and also as soon as the person takes the model, the service or the key away.

| Agent | Told by |
|---|---|
| Claude Code | `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN`; the same model for what it would ask a smaller one |
| Codex | a provider `skyarch` given with `-c`, whose token is in the variable `SKYARCH_MODEL_TOKEN` |
| Pi | `models.json` in its own folder, with every shared model it can ask, as conversations side by side read one file |
| OpenCode | `providers.skyarch` in the configuration in its environment |
| Antigravity | `modelProvider: gemini` in a settings file beside its own, `GEMINI_API_KEY` and `GOOGLE_GEMINI_BASE_URL`; only the gateway's port is open to it then, not 443 |

With a key the agent's sign-in isn't needed or looked at, the plan's limits aren't read, and the use is counted for
the service that gets it; a model on this computer costs nothing. Antigravity takes only Gemini models it knows by
name (`antigravity::BY_KEY`). Pi and OpenCode show no efforts for shared models, as they'd have to be told them.

**Tried** with every agent as its maker ships it, on ARM, in a box without a network, against a stand-in for the
service (`spikes/shared-models/agents.sh`, 2026-12-25): each asks, uses skyarch's tool and answers, twice in one
conversation; the service gets the key and no process of the agent's has it; a refused key is asked once. *Not
tried:* a real key with any of them.

The gateway is a process of its own (`skyarchd --gateway`) rather than a thread of the daemon: it reads what
any program on this computer sends to a port, which the process that may do anything on the desktop had better
not; and so it can be kept from other programs' eyes and out of core dumps by itself. It knows only the keys of
the agents that run now, which come over its standard input. That ends with the daemon, however it ends (the
kill switch, a crash), and the gateway with it.

**Choosing a model that runs on another computer is warned about, not approved** (decided
2026-12-20). Sending screen content to a new destination is otherwise tier 2. Choosing a
hosted model is a deliberate setting the person makes themselves, in the chat or with
`skyarch models use`: the shell and the CLI say plainly that what the agent sends (requests,
screenshots, the text of the windows it reads) will leave the computer, and where to. Nothing asks
for physical confirmation. A model on the internet gets what a local one gets: the same context,
terminal text, skills and tools' output (decided 2026-12-21). What is never read
stays unread for every model: editable text, password fields, and the places never searched
(Files).

**No picture for a model shows skyarch's own chats.** A chat may run on a local model on purpose,
and the next one on a hosted model would read its answer card off the screen. The daemon covers the
conversation card, the progress card, approvals, pinned chats and the setup with
plain grey in the captured picture before it encodes it, the current chat's own card too: the model
has that conversation anyway. The bar stays, except while another chat's request runs, whose words
it has. This is the daemon's own code (crates/skyarchd/src/own.rs) and not a compositor rule:
`no_screen_share` would blank the person's screenshots too. Hyprland lists a surface where it is
going to be and drops a closed one at once, while both are still drawn on their way. So a thread
follows Hyprland's events, and a surface counts as there, all along its way, until the animation
Hyprland is configured with has ended (`j/animations`; 1.2 s where that isn't known, as of a
spring) and 0.1 s more. Where that would leave a grey area over nothing outside the agent's window,
the picture is taken once it is over, up to 1.5 s later. While the thread doesn't follow, all but
the agent's window is covered, as a card may have closed unseen. It rather covers too much: whatever else lies over a chat is covered with it, and a turned
monitor with a chat on it whole. Only the agent's own window is drawn back, from its own capture.
The model is told that the grey areas are skyarch's and can't be used. The text beside the picture
leaves out the shell's windows. A pinned chat's window is titled "skyarch chat", whatever it is about, as
Hyprland draws titles in group bars, and the shell's tooltips, which are surfaces of their own that
Hyprland doesn't list, have nothing said in a chat. `skyarch screenshot`
run by the person shows everything; run by a harness, a skill's tool or a terminal the agent works
in it is covered as well.

**The agent's own pointer.** Where a request acts, a small arrow in the accent colour shows it to the person. It moves as a
hand would: slowly at both ends, in a slight bow, and for 0.14 to 0.28 s by how far it is
(`skyarch_hypr::glide` and `along`). A ring goes out from it for a press, once it is there. A right
click's ring is half filled, a middle one's has a dot. For a drag it comes to where that begins (0.11 s), and then keeps a
disc under its tip from press to release. After a deed it stays where it is for as long as the request goes on, fainter after
1.4 s, so the next way begins there. It fades when the request ends or waits for the person (an approval or a question), at
the earliest once the last deed could be seen. One that wasn't there, as for a request's first deed or after its window went
to another workspace, fades in at most 160 px off, on the side of the window's middle. The next deed may come while it is on its way: it goes
on from where it is, as fast as it is, through the place of the one before.

The daemon says where over the bus, in the signal `Pointed(id, place)`: the deed, the window's address and the places from
and to within it, and never what was typed or what a window shows. A thread of its own sends it, so the action
waits for nothing: a click is done before the pointer sets out. For a control used through its AT-SPI action the place is the control's middle, and nothing shows
where that isn't known. The shell (crates/skyarch-shell/src/pointer.rs) draws it on a layer of 64 × 64, one for each
request, which it moves by its margins, in whole layout pixels: Hyprland shows the new place with the next frame, also with a fractional
scale, and `no_anim` keeps its own animations off it. It is there only while the window is on a workspace that a monitor shows, and goes when the window closes
or goes out of sight; with one that is moved it goes along. The layer has no input region, no exclusive zone and no keyboard, and the daemon's hit test passes through it as through the
progress sheet. Nothing runs while no pointer shows, nor while one rests: where its window is, is looked at ten times a second for 2 s after a
deed, and later only when Hyprland tells of something. It doesn't tell when a person moves a floating window, so then a resting pointer may
stay behind until the next event or deed. With less motion it doesn't glide, and goes 1.4 s after the deed. The key `agent-pointer`
(Settings, Appearance) turns it off.

The agent never sees it, nor waits for it. Both programs work out the same way from the same code (crates/skyarch-hypr/src/pointer.rs),
so the daemon leaves that out of what has to be still while the pointer moves or fades; one that rests is a part of the screen like
any other. In the picture it draws the window's own capture over the pointer, and over all of its way for 0.6 s after a deed,
as the picture may be a little older than what Hyprland says of the layer
(crates/skyarchd/src/pointed.rs). Where that capture isn't what is there (a window over it, a turned monitor, a
window partly off the screen, a pointer between two windows), the daemon asks the shell to take it away and
waits until it is gone, 0.35 s at most. The longest way is shorter than the 0.3 s of stillness that every picture waits for, so
that is rarely needed. The person's own pointer isn't this one: where a drag or an X11 window needs it, it jumps
there and back.

#### The model and effort of a request

What skyarch's own agent asks (crates/skyarchd/src/model.rs):

- **Which model:** the one picked for the chat, else the active one. Each model keeps its own
  connection, so chats on different models don't reconnect in turn.
- **Never another in its place.** A model picked for a chat that is no longer in the list, or whose
  server doesn't answer, is an error in that chat that names it. Nothing falls back, least of all from
  a local model to a hosted one: the chat may be on a local model because of what is on the screen.
  Only a chat without a choice of its own follows the active model, whose fallback, if it is gone, is
  the first local one.
- **Effort** goes in the provider's own parameter: Anthropic's `output_config.effort`, OpenAI's
  `reasoning_effort`. The levels a model takes are listed in `skyarch_models::efforts`, from the
  providers' documentation; the slider shows those, and a model that isn't listed has no slider. An
  effort the model doesn't take isn't sent. **Auto sends nothing**, so the model's own default holds:
  medium or high for Claude, depending on the model. Before there was a choice, every Claude request
  was sent at low, so Auto thinks longer and costs more than that did; Low brings it back.
- **One local model at a time.** The model server keeps one in memory (`--models-max 1`). A request
  keeps its local model until it ends, waiting for an approval included. A request for another local
  model meanwhile is refused, naming the model in use: letting both go on would unload and load a
  model at every turn. Between requests the next model asked replaces the last without asking.

Known limits:

- A new hosted model has no effort slider until it is added to the list of levels.
- OpenAI's `max` isn't offered: skyarch uses Chat Completions, which can refuse it. GPT-6.2 offers only
  low and medium, the levels its guide names. OpenRouter's own effort parameter isn't used.
- A turn may take 120 seconds, thinking included, whatever the effort. At the highest efforts a hard
  turn can run into that.
- Codex can be given skyarch's local server as a provider. Its requests don't count as keeping a model
  loaded.

### Usage limits and spend

What a plan still allows and what paid requests cost, on the bus as `ai.skyarch.AgentUsage1`
(`/ai/skyarch/AgentUsage1`; skyarchd's `bus/usage.rs` documents its JSON) and in the terminal as
`skyarch agent limits` and `skyarch agent spend`. One thread (`meter.rs`) keeps both, so no request
and no bus call waits for a reading or a file.

**Limits** (`limits.rs`) belong to a subscription, so to Claude Code, Codex and Antigravity (Pi and OpenCode don't
tell those of the plans they use, only whether a model's provider is one). A quota is the list
of whatever limits the provider reports, zero or more: plans have a 5-hour window, a weekly one,
both, one for a single model, a credit balance, a spending cap, or none, and new kinds appear. Only
a limit's ID and label are certain. What is absent wasn't reported and is never shown as 0%, and a
kind skyarch doesn't know keeps the provider's name.

| | A full reading, without a model turn | During a turn |
|---|---|---|
| Claude Code | stream-json's `get_usage` control request (marked experimental) | `rate_limit_event` |
| Codex | app-server's `account/rateLimits/read` | `account/rateLimits/updated` |
| Antigravity | `agy usage --json` | nothing; read again after the turn, at most every two minutes |

- **skyarch never touches their credentials.** Each harness asks its own service.
- **When.** After a turn, in the session that is running (at most once a minute), and when
  something that shows the limits calls `Refresh`: at most every two minutes, in a process of the
  harness's own that takes a few seconds.
- **A full reading replaces the list,** so a window the plan no longer has goes away; an update
  changes only the limits it carries. Another plan or account starts the list over.
- **The last reading is kept** in `$XDG_STATE_HOME/skyarch/limits.json` with its time. A limit whose
  reset time has passed is shown as unknown, not as still used.
- **An agent on an API key has no limits:** its `billing` says `pay-per-use`.
- **Adding a harness** means reading its provider's answer into that list, in its own module.

**Spend** (`spend.rs`) is money: requests of skyarch's own agent to a server on the internet, and
of a harness on an API key, a cloud platform or another paid provider. What a subscription covers
isn't spend, though Claude Code gives it a price; a model on this computer or its network costs
nothing and isn't listed.

- Each request adds a line to `$XDG_STATE_HOME/skyarch/spend.jsonl`, readable by the user only: the
  time, agent, provider, model, tokens (cached reads and writes apart), amount and chat. Nothing of
  what was said.
- **The amount** is the provider's own where it reports one (OpenRouter's `usage.cost`). Claude
  Code's figure is its own estimate, and so are OpenCode's, and Pi's unless its provider gives one. Otherwise it is computed from the providers' list prices,
  cache rates and long-context tiers included, and marked as an estimate. The prices are data
  (crates/skyarch-models/src/prices.json) with their source and the day they were read, to be
  checked again when models or prices change.
- **A model without a known price** shows its tokens and no amount, never $0, and a total that
  leaves some out says so. So do requests at another speed or tier than the standard one.
- **Billed is billed:** a reply that was cut off, declined or unusable counts, by what the provider
  reports. Claude Code tells what a turn cost only at its end, so a turn that is stopped, runs out of
  time or whose process dies counts by the tokens in its messages until then, as an estimate, and
  as one more use without a known amount, since some of it was never told: the totals then say that
  they leave something out. Codex tells each request as it ends; the one under way when it is
  stopped is counted the same way. A request of skyarch's own agent that was sent but whose answer
  never came whole, or didn't say what it used, is one of unknown amount; one that never got through
  or was refused with an error isn't counted.
- Extra usage a subscription sells beyond the plan shows as a limit with its amounts, not as spend.

**In the shell** (skyarch-shell's `usage.rs`, drawn by `usage/widget.rs`): one list of rows, each a
label, a figure of what is *used* and a bar where there is a share to show, whatever limits there
are, with nothing about any provider or window. The words say what a bar's colour does.

- **The agent's row** in the settings has its limits, what lies beyond the plan apart
  from them, and what its paid requests cost by model. While
  it is unfolded the settings ask for a reading when it opens and every three minutes, and at
  once after signing in. Never read says so; reset, old and failed readings do too. Signed out, the
  sign-in card stands in their place.
- **The chat's picker** has one line, only when there is something to know: the tightest limit of
  the plan the chat draws on, or what the chat and the day cost when it is paid by use. Nothing for a
  model on this computer, nor for the plan of an agent that is signed out.
- **The chat** says under its last exchange when a limit is near and when it is reached, once each
  until the limit resets. The shell doesn't remember it when it restarts.
- `cargo test -p skyarch-shell --release -- --ignored usage_gallery` opens a window with every state
  from made-up readings, for looking at them without accounts; with `GALLERY_PNG=<folder>` it draws
  them there as pictures, dark and light, instead.

### Later: decision models as a parallel brain

Choices on a desktop are bounded: which control, which app, which action, which setting. A *decision
model* answers that kind of question in one forward pass: given the observation and a list of
options, it returns a probability for each option and generates nothing, so it costs only the input
and answers in tens of milliseconds.

The plan is to run one beside the turn model:

- **Confident pick:** act on it at once, without waiting for the turn model.
- **Spread across two or three options:** ask the user which one.
- **Unsure, or not a pick-one question:** leave it to the turn model.

The first step needs no new model: label the options with single-token letters, ask the local model
for one token, and read its probabilities from `llama-server` (Qwen's tokenizer splits numbers into
digits, so control numbers can't be the labels). Trained decision models come after, on measured
gains.

Models surveyed on 2026-12-20, all with the authors' own scores and no independent replication:

| Model | License | Size | Images | In `llama-server` |
|---|---|---|---|---|
| Mapika decider-2b | Apache 2.0 (some training data non-commercial) | 2B | yes | GGUF builds exist; whether they keep the decision readout is unverified |
| Strands Decider 2B | Apache 2.0 | 2B | no | backbone yes; its small readout head would need porting |
| Cloudflare Clef-flash | Apache 2.0 | 9B | yes, and video | no: custom head |
| Beveridge-Large-C | Apache 2.0 | 0.4B encoder | no | no: a different model type |
| H2O-Lightning-27B, Jeff-1.1, OpenJev | non-commercial | 12–31B | some | can't ship |

Most trained ones add a custom readout head or read the prompt in both directions, which a stock
causal runtime doesn't reproduce. The long-term option is our own: fine-tune the local model on
recorded desktop sessions (see Evaluation), with a published recipe (Jeff-1.1's training code is
Apache 2.0), so the weights ship under our own terms.

### Local runtime: llama.cpp

| | llama.cpp (`llama-server`) | Ollama | vLLM |
|---|---|---|---|
| What it is | the inference engine, C++ | a Go service around llama.cpp's engine, with model management | a Python server for many concurrent users |
| On one desktop | fastest; every tuning option exposed (GPU layers, flash attention, KV cache types) | slightly slower; new engine features arrive later | built for batching, reserves most GPU memory up front |
| Fit | native binary, nothing in between | a second layer doing what the daemon already does | Python, heavy, weak on consumer AMD |
| Arch packaging | official repos (`llama-cpp`, with `ggml-vulkan` for the GPU; 2026-12-22); not in Arch Linux ARM | official repos | none |

The decision is `llama-server`:

- **It isn't bundled** (decided 2026-12-25): most people run no local model. `llama-cpp` and `ggml-vulkan` are
  optional for `skyarch-desktop`, and Settings, *Local model*, offers to install them. It also offers it when
  somebody downloads their first model or chooses a local one, once. The page removes them again and leaves the models.
  - *How:* `skyarchd/src/llama.rs` asks `skyarch-pkgd` like an app's install does (see "Repositories" in Installing
    and removing): the same plan, password and upgrade of the system along with it. There is no other way. `Models1` has
    `Program`, `InstallProgram`, `RemoveProgram`, `StopProgram` and the signal `ProgramChanged`; only the settings and
    the shell may call what changes something.
  - *Whether it is offered* is asked of pacman's own lists, so of the repositories that are set up. Where none has it,
    the page says that it isn't offered for this computer yet. No address of ours is built in.
  - *Without it* nothing starts `skyarch-llama.service` (its unit has the condition too), and a chat with a local
    model says where to install it. Afterwards nothing has to be restarted.
- **On x86_64 it comes from Arch's repositories.** A build of our own is worth it only if a measured gain needs it
  (ROCm, CPU variants).
- **Arch Linux ARM has neither,** so for aarch64 skyarch builds them: `packaging/arch/ggml` and
  `packaging/arch/llama-cpp`, Arch's recipes without the web page and npm. **Our repository for aarch64 has to hold
  `ggml`, `ggml-vulkan` and `llama-cpp`**, signed; the Mac's button works from then on.
- **The daemon owns the models:** it downloads GGUF files (model and vision projector) from a pinned
  list with checksums, stores them under `/var/lib/skyarch/models` or the user's data directory, and
  starts `llama-server` as a systemd user service bound to `127.0.0.1`. Model choice and GPU offload
  come from the model profile and the measured hardware.
- **The protocol is the standard one:** the daemon speaks the OpenAI-compatible chat API, with images
  and a JSON schema for replies. Ollama, LM Studio and vLLM speak the same API, so a user who already
  runs one points skyarch at it in the config; no extra code.
- **Whether a suggestion fits** is reckoned in `skyarch-setup/src/models.rs` from the files, the window and what the service is
  started with (a test compares them with the unit). Where the graphics share the memory, a model fits if it takes no more than
  half and leaves 6 GB. The best that fits comes first.
- **Speech stays in-process:** whisper.cpp is linked into the daemon, as before; only the vision and
  language model runs as a separate server, so it can crash, restart or be swapped without taking the
  daemon down.

## Safety policy

Prompt injection can arrive through on-screen text, web pages, documents and audio. The policy assumes
the model may be steered and gates what it can do, not what it can say.

| Tier | Examples | Approval |
|---|---|---|
| 0 | observe with a local model, scroll, focus, switch workspace, open an installed app, click a button or a place that can't be named, type in an ordinary field, save, download | none; the acting indicator is shown |
| 1 | send or post in the person's name, submit a form, sign in, agree | physical confirmation (by voice perhaps later: [Voice](#voice)) |
| 2 | delete, purchase or pay, type into password fields, terminal and `sudo` commands, start an app that no package manager put there for the first time, install software, system settings, send screen content to a new destination (but choosing a hosted model is a warning: Choosing a model), change the agent's own behaviour (save a skill), consent to a skill | physical confirmation only |

- **What still asks** was decided on 24 December 2026: paying, deleting,
  passwords, terminal commands, installing, system settings, and sending or posting in their name.
  Everything else goes ahead, also a click on a place that nothing tells anything of. Such a
  place can turn out to be "Pay" or "Delete".
- What the person writes while the agent works changes what they asked for, not what needs their yes ("Messages while an agent works").
  It ends "Allow for this request" for commands: that was given for the request as it was before.
- **Starting an app is running a command:** the one in its desktop entry, and an entry in the person's own folder is a file that
  the agent can write with a text editor, since saving is free. A program started so is Hyprland's child, and nothing tells it from the
  person's own. So `launch`, `open` and the terminal for commands look at the entry first (`skyarchd/src/entries.rs`).
  - *Free* are entries that nobody can change without the administrator's rights (the file and each folder above it, links followed), unless their
    program is found in a folder that the person can write; what Flatpak exports for the person alone, where it only runs that app in its sandbox, with words for it
    that stand in the app's own entry too (`--incognito`, `--open-url`), that file being as it was installed: Flatpak's files have no date, and one that an
    editor saved has; and
    skyarch's own, which a build for its makers puts into the home.
  - *Any other asks once,* by hand, with every command of the entry on the card, those of its actions too, where the entry is, the scripts it names, and whether it takes the place
    of an installed app. Control and invisible characters in it, and skyarch's own programs, are refused as in commands.
  - *A yes is for what the card showed.* The mark of an entry is a hash of the lines that say what runs and of the scripts they run. It is compared
    after the answer and once more by the start itself, which starts the very entry it compared. Another icon or language is no change. Of a
    built program only the path counts, since many of them update themselves.
  - *What was agreed to* is in `$XDG_STATE_HOME/skyarch/agreed-apps`, sealed with a secret in the keyring (HMAC-SHA256): a file that something else
    wrote agrees to nothing. The keyring is never unlocked for it; while it is locked, the daemon only remembers until it ends. It is asked at most every 30 s,
    in a thread of its own that is waited for 0.5 s at most.
  - *Other programs start entries too:* a file manager the app for a file, the person from their menu. So an
    entry that came or changed while a request ran is asked about before the agent does anything else
    (`entries::came`), or as the last request ends. What came while none ran is taken for the person's. What an approved maker's script or an install puts there is
    agreed to with it, unless an agent did anything else meanwhile (`startup::Before`): then it is asked about.
  - *The terminal for commands* is the one `xdg-terminal-exec` says it would start (`--print-path`, `--print-cmd`), as it has rules of its own and takes entries and
    actions (`x.desktop:action`) that skyarch's list of apps doesn't. Its entry is judged, and the very command it printed is started. It is asked twice, with
    the entry read between, so that both are of the same file.
  - *In Files,* "Run as a program" and "Executable as program" ask, and so does each key at kitty's question whether to run a file.
  - *Not covered:* what the program that was agreed to reads or runs further on, and an app's own files in the person's Flatpak folder.
- **Files that act by themselves** (`skyarchd/src/startup.rs`). Saving is free, wherever it leads, and the accessibility tree doesn't reliably tell where: Ctrl+S in
  a file that is open shows no dialog, a file can be renamed or moved, and some toolkits' dialogs tell nothing. But a `~/.zshenv` runs as soon as the
  agent opens a terminal. So what is in a list of places is compared with how it was when no request ran:
  before everything an agent does, and as the last request ends.
  - *In the list:* what zsh, bash, fish and others read as they start (also in `$ZDOTDIR`, `$BASH_ENV` and `$ENV`) and the files they `source`; which terminal opens, and
    kitty's and other terminals' settings; `environment.d`, `autostart`, systemd's units, `user-tmpfiles.d`, Quadlets and services of the session bus, in the home and in
    `$XDG_RUNTIME_DIR`, which dbus-broker reads too; Hyprland's and other desktops' configurations; PipeWire's, WirePlumber's and mpv's; what is loaded into apps (GTK
    modules, Vulkan layers, GStreamer plugins, Python's `.pth`, the flags of Chromium browsers, Flatpak's overrides, hosts that browsers' extensions start); thumbnailers and
    scripts of file managers; skyarch's file of shortcuts, as it says what answers a card; what skyarch-lock.service gives the lock screen
    (`skyarch-lock.env`, `skyarch-lock/look.conf`); the agents' programs that skyarch installed, where one isn't a built program any more; the settings of Git, SSH, GnuPG, Cargo, vim, Neovim, Emacs, Claude Code, Codex and Gemini; `authorized_keys`; scripts in the person's folders of programs.
    Scripts that these name by their paths count with them.
  - *Not in it:* fontconfig, themes, icons, portals and `mimeapps.list`, which choose among what is installed and run nothing (an app that is chosen has an entry, and a new one asks);
    skyarch's own settings, which are read as data and name no command, but for `terminal-shell` and `shortcuts`; browsers' profiles and the settings of Code and the like,
    which these write all the time themselves; `~/.npmrc`, which holds keys; Git's hooks and settings within a project, and files of projects, which can be anywhere.
  - *One card* for all that changed, by hand: the changed lines, when each file acts, and that it is put back after a no. What was written then goes to
    `$XDG_STATE_HOME/skyarch/kept-aside`, and what was there before is back in its place. Nothing is written into a file that is there: a new one takes
    its name, in the place of the file or of a link that leads elsewhere by then. Where that can't be done, the change stays to be asked about, and the card and the agent's chat say so. Only one card about these is up at a time; what else an agent wants to do waits for it.
  - *Who wrote it* can't be told: inotify doesn't say, and fanotify says it only to the administrator. So what the person saves there while an agent works is asked about too, once for each save.
    skyarch writes in none of these places by itself, but for a browser's flags and the lock screen's file, which are known by their text; the person's
    change of a shortcut in the settings asks once too while an agent works. What
    an approved script or install writes is agreed to with it, as above, and so is what an approved command writes when every new line and the file's name stand in the command that was read.
  - *Links to files that only the administrator can change* are free, as `systemctl --user enable` makes them; so are built programs, which
    no text editor writes and many of which update themselves; and what Flatpak puts into its folder of programs.
  - *Hyprland* reads its configuration as soon as it is saved. While a request runs it doesn't: `misc:disable_autoreload` is set at run time, unless the person has it so anyway, and again before each action,
    as a reload resets it. After a yes, and when no request runs any more, it reads what changed. skyarch's own reloads go through `startup::reload`, which refuses while a change waits
    for its answer. A daemon that crashed leaves a note in `$XDG_RUNTIME_DIR/skyarch`, and the next one lets go.
  - *Before a program is started* right after another action (0.7 s), it is waited that long, so that a file which is just being saved is there.
  - *Left:* a file that a program saves later than that; one that the person's own programs read between the save and the card; a change of which the daemon was asking when it was restarted.
- Classification uses the target (app, control role and name, field type) and the declared intent of
  the action. What is unsure moves up a tier only where it may be one of these: a field that may be a
  password's, an Enter that may send, a yes to a question that can't be read.
- In a terminal every key is tier 2 but for those that only edit the line or move in it: keys that type a
  character (alone or with Shift), arrows, Ctrl with Left or Right, Home, End, Page Up and Down,
  Backspace, Delete, Tab, Shift+Tab, Escape on its own, Ctrl+A, E, U, K, W, L and C. What a shell binds
  to the others isn't known (Ctrl+O runs the line in bash), so they are asked for. So is anything sent
  within a second of the agent's own Escape, which a shell takes for Alt with that key (zsh runs the line
  on Alt+A).
- A middle click in a terminal pastes, so it is tier 2 too. Text and keys at a password prompt there
  (`sudo`, `ssh`) are for a password field: kitty names the process in the pane, and its terminal
  takes a whole line without echo. A few programs that only ask for passwords read them key by key, as
  every shell reads its line, and are known by name (`pinentry`, `systemd-ask-password`; the list is in
  `kitty.rs`). The card for it says how much is typed and whether Enter ends it, and hides nothing else:
  what would come after that Enter, or after another key that ends the password, would be a command the
  person can't see, and is refused.
- A prompt that ends by itself, by a time limit or because its program is stopped, leaves what was typed
  in the terminal's input, and a shell takes it for a command line. So skyarch remembers, across requests,
  where it typed at a prompt, and not the text (`skyarchd/src/left.rs`). Until Enter follows at that same
  prompt, or Ctrl+U or Ctrl+C, everything else there is refused once the prompt has ended: text, keys and
  clicks, which can paste or move the cursor. The reason tells the model to clear the line, which it can do
  at a shell without approval. It is the same prompt while the same processes run in the foreground of
  the same pane and the terminal still hides what is typed; where kitty doesn't tell, it is refused too.
  This is looked at before the person is asked and again right before each key, and before a newline that
  ends the text, so an approval for the prompt never runs a command. Text sent key by key stops when the
  terminal's modes change. Where nothing was left in that kitty and the keys weren't judged to go to a
  prompt, kitty is asked at most once for a text, and among keys only before a character that follows one
  which may have started a program.
- What this can't tell: a program that asks a second time after its first prompt ran out, which is
  still the same process; a text or keys that run a command and go on into the prompt it opens, where the
  card shows all of it; the few milliseconds between the last look and the key's arrival; and a person
  who cleared or entered the line themselves, so the agent clears it once more. A prompt in a job whose
  other processes come and go counts as ended. Ctrl+U is taken to clear the line, as it does in the
  shells unless it is bound otherwise.
- Where a terminal only may ask for a password, text and keys need a key press, the card shows them in
  full and says so, and text with a newline is refused: a shell that takes a line without echo and runs no
  script, `npm login`, which asks for the user's name too, and a kitty window that can't be told from
  others of the same title, one of which has such a prompt.
- A prompt at the other end of an `ssh`, in `tmux`, in another terminal than kitty, or of another program
  that reads key by key (`sudo` with `pwfeedback`) isn't told, and only Enter needs a key press there.
- Typed text has no control characters but newline and tab, in any application: a terminal would take
  them as keys. The model is told to press the key instead, which is judged as one. In a terminal it has
  no invisible characters either (without width, or turning the text round), as a command with them isn't
  the one it looks like; elsewhere emoji and some scripts need them. Every card writes them out:
  `⟨U+202E⟩`.
- An action's text and keys all go to the control it was judged on. Outside a terminal, typed text with
  a tab is refused, and so is text that goes on after a newline unless the field is known to take
  several lines (or its application has no accessibility tree, where the card shows the whole text).
  Text for a control that is no text field is refused too: a space there presses a button. In a list
  of keys, only keys that surely stay in the field may come before another, and only in a known text
  field: characters, Backspace, Delete, Home, End, selecting with Shift, and Ctrl+A, C, X, V. After
  Tab, Enter, Escape, the arrows (at the end of a field GTK goes to the next control) and the rest,
  only keys that move on may follow, as nothing is typed or used by them: arrows, Tab, Shift+Tab, Page
  Up and Down, Home and End. The refusal says to send the steps as actions of their own, each of which is judged
  on what has the focus then; the grammar makes one action of each key itself. What gets the input is
  read 300 ms after the last keys at the earliest, as a harness may have its next call waiting. What
  this can't see is a page that moves the focus itself while text is typed. If the agent's window is
  another one by the time the keys are sent than when they were judged (a dialog opened), they aren't
  sent.
- While a surface of skyarch's has the keyboard (the card, the Apps menu) or lies over the agent's window
  (an approval, a pinned chat), text, and keys that go into a field, are done only in the field the
  request chose: one picked by its number, one a click by position gave the focus, but no password
  field, or the one it has typed in already (`KeyFocus::goes_to`, `agent::into_chosen`). The window's own word
  for what has the focus isn't enough: GTK gives a form's first field the focus, the agent
  can't see that, and one that pressed Tab to get there typed every text one field too far, the last into the
  password's. So Tab chooses nothing there, and after a Tab from a field the agent hadn't chosen that stays so
  once the surface has gone, until it picks one. Text for a window whose single
  field has the focus goes through. A terminal has no fields and is left as it is.
- The same while another program's window covers a text field of a GTK 4 window, a fullscreen one for example
  (`agent::covering`): only a click picks a field in GTK 4, and one that is covered can't be clicked. So the text is
  refused, and the agent told which window has to be moved away first. It is by the place a click for the field would
  go to: a window that is merely behind another, beside it or with only other parts of it covered, takes text and Tab as
  ever. Its controls are read for this only when another window lies over some of it and text would go into a field
  that wasn't chosen, or a key may move the focus. Not in other toolkits, whose fields are picked through the tree,
  covered or not.
- Voice confirms nothing, because audio from a video or a call could say "yes": tier 2 never, tier 1 not
  until a yes can be told from one that plays.
- A model cannot click its own approval: right before it presses the pointer the daemon looks what is
  there and never presses on skyarch's own surfaces, and it takes no approval by pointer within a second
  of the agent's own click.
- Physical confirmation is only fully trustworthy once virtual input is gated upstream (see
  Privileges). Until then the daemon refuses to emit the approval combination itself.
- Every action, with who requested it and what approved it, goes to an audit log the shell can show.

**How it is decided.** One engine (`skyarchd/src/policy.rs`) reads rules as data. The floor,
`policy.json`, is built into the daemon; later layers (user config, skills) can only add rules,
so they tighten it and never loosen it. A rule names conditions (the action, the application's
desktop entry ID or window class, its categories, the control's role, words in the control's name,
keys, text typed, what is known of the field and what it takes, or a target that is the shell or can't be
found), and an action gets the
highest tier of the rules whose conditions all hold. The facts come from the target, not from the
model: the layer or window under a click point (Hyprland's lists: layers over windows, the special
workspace over the normal one, floating over tiled), the application from its desktop entry, and the
control from the accessibility tree: the smallest one at the point, plus those within 16 px. In GTK 4's windows it is none, and
those within 64 px (above). For keys and typing the target
is the agent's window and the control with the focus in it, whatever the user has the focus in: the
one its application reported last for that window, else the one there that says it is focused. (Qt
says so of the current tab and of the current item of a tree, list or table whatever has the focus:
that counts only while what holds it has the focus.) In a
window that shows a password field the last one reported isn't enough: the application must have
confirmed the focus after the agent's last input there. Right after a click the focus it gives is waited for,
300 ms at most; a pointer click counts for 2 s and not across an approval. The focus is read once for
an action.

**GTK 4 keeps the focus of a window that isn't the active one to itself.** A click there moves it, but the
field gets its `focused` state, and the event for it, only once the window has the keyboard
(`gtk_window_root_set_focus`). So right before keys or text for such a window are judged, it is asked
(`agent::ask_focus`): Hyprland puts the keyboard on it and back in one go, as it does for each letter
that is typed there, with a key that means nothing (`Desktop::touch_keyboard`: evdev's reserved number 0,
only let go of, for which no layout has a symbol; GTK drops it before the application sees it). Keys the
person holds aren't sent there as keys, and their own window gets them and the modifiers back with the
keyboard. The control that takes the focus then is the one that gets the text:

- the field the agent picked: it is typed there, asked about only if the policy asks about that field;
- another one: the text is refused and the agent told which, but a password field gets its card;
- nothing told within 300 ms: the text goes on where the window surely has no password field. Where it may
  have one the person is asked at once, by a card that names the field that was picked and says that this
  isn't confirmed.

An answer counts for judging for 1 s and until anything is sent; then the window is asked again, and also
after the person has answered a card, and after the click that may be made again then. Right before the keys
go it is asked once more, unless it has said in the last 100 ms that the same control has the focus and
nothing else since. Only what the window's own application says counts, not what another one says is in there.

An application tells once for each time the keyboard is put on its window, in order, but a busy one tells
late. So it is counted how many keys each window was sent (`Desktop::keys_sent`) and how often it told
(`FocusWatch::told_by`). While something is outstanding, one answer isn't enough: the window is asked until
it has told more often than that, and what it told last is then surely the answer to one of these questions
(`KeyFocus::question`). With four or more outstanding, as in a window where nothing had the focus, it is
waited for until it answers a call and says nothing more for 300 ms, and is asked twice. If it isn't quiet
within 2 s, or the request is stopped, that is no answer.

GTK 3 tells in the same way, once each time (tried on 23 December 2026). It takes the focus through the tree, so it
is asked only when that leaves the picked field in doubt (`KeyFocus::needs_answer`): with a password field in the
window, while another window or skyarch's card has the keyboard. There the answer only confirms: when it names
another field, or none comes, the person is asked, and the picked field is given the focus again before the text. Qt
tells nothing then (tried too): it makes a window its active one only when the keyboard has left again. So in Qt
forms with a password field each text under the card, or behind another window, needs a yes.

It isn't done for other toolkits, terminals, X11 windows, a window another chat holds, while a menu is open,
or for what is refused or was declined whatever has the focus. The log has whether the window told
(`focus`, `told`).

GTK 4 doesn't let the focus be given through the tree, so its fields are always clicked with the
pointer. In the active window, once the click is seen to have given a field the focus, what the window
says of it is believed from then on, after text and keys too. When that isn't seen, the 2 s are waited
out before the person would be asked: the field is known then, and an approval for an unknown one
wouldn't be for it. In a window that isn't the active one, a field that was known only by the click, or
picked and not confirmed, is clicked again after the answer unless the window then tells that it has the
focus, if it hasn't moved since that click gave it the focus and nothing is in front of it, as the
window may have moved its focus on meanwhile. Covered, it isn't typed into. That is only for a field
that nothing but a click tells of, such as a plain entry with its text hidden. One known otherwise (a
field marked as a password field) isn't clicked again, and may be covered: text and keys go to the
window by its address, never to what is in front of it.

A window that isn't the active one may tell nothing after a key was sent to it, and the field from
before may still say it is focused. So there a field is sure only by an event, or a state that
changed, after the agent's last input in that window, whatever that was: a pick (`GrabFocus`) after
which the field says it is focused and didn't before is one. Firefox reports nothing at all in such a
window: it notes what is to have the focus, and moves it, and runs what a page does on it, when the
first key comes. So there no field is ever sure, picked or not. GTK 3 and Qt note it too, and mostly
don't report it there: a pick that isn't reported in time isn't clicked with the pointer, it only isn't sure. A way to make it sure, not built: a
key that does nothing (Shift alone) would have Firefox move the focus and run the page's scripts, and
with the keyboard kept on that window meanwhile, which the compositor would have to do, its field
could be read and typed into.

When it isn't sure, and the page or tab shown has a password field, frames included, the person is
always asked, with a key press: the card names the field that was picked for the text, and says that
the application doesn't confirm that it has the focus. Password fields in background tabs don't
count. With none shown nobody is asked. The card for a password field says that it isn't confirmed
too, with its text hidden. In Firefox's inactive windows Page Up and Down, Home, End, the arrows and
Escape are free, alone or in a list (with Escape first, as it is refused after other keys anywhere),
as they type and activate nothing; what was known of the focus they end as any key does.

Either way the agent looks through the tree, in every window but the active one, whether the text
arrives: after the first character, and before the first Enter or the end, the field's text must have
grown by as much. If it hasn't within 1 s, the rest isn't typed, and the agent is told how much of it
is there and to look where the others went. A field whose text can't be read is typed into, and the
result says that it wasn't checked. Where it isn't told what is selected (Firefox's inactive windows),
a text typed over the same one can't be told from one that went elsewhere: it goes on, and the result
says that it doesn't show, or it stops at the next character. Terminals aren't looked at, nor are
characters sent as keys.

A page may also move the focus on in the middle of a text. So where the window has a password field,
or may have one, and the text is longer than a character, each character must show in the field before
the next is typed, in the active window too, where the text also stops as soon as the field has lost
the focus to another control. Of a password field only the length and the selection are read. What
can still go astray is the character that finds out: none in the active window when the page moves the
focus as it takes a character, one when it does so later or in a window that tells nothing, two where
the first letter is all that the field held. The price is the time the application takes to show a
character, in Firefox until it draws next, and that a field that takes no more characters, or a code
entry that moves on after each digit, stops the text there.

Right before its keys or text a picked field is given the focus again through the tree, with its
caret and selection kept (what was selected is selected again, with the caret at the same end, or
the keys are refused), which also undoes what a page moved meanwhile. If the text of a picked field
of one line isn't what it was when it was picked, the agent is told so once: the person may have
typed there, and typing would replace it. Only the text's length and a hash with a key of the
process are kept for that, in memory.

What may open something can put a new page in place of what any window showed: a browser opens an
address in a new tab, with no event. So opening an address or an app, a skill's tool, a drag, a click
or a control used, and every key and text but those known to do no more than edit, scroll or go to the
next control, end what was known in every window there was. A click that only gave a field the focus
is the exception, and a new kind of action ends it until it is said not to. Besides, a field counts
in such a window only while it is on the screen, read again right before the input: the outermost page
it is in must say that it shows, as the person may have gone to another tab.

When what has the focus isn't known, text and every key that the person would be asked about are
refused once, telling the agent to pick the field or the
button by its number, if the window lists any. That is kept for each request and window until the
request has acted there on a control that is known or picked: if a pick in between didn't take, or
was just made and isn't confirmed, the text goes on, or the person is asked where the floor says so. So that it needn't be refused, the list of such
a window's controls ends with what to do before typing there, and with the numbers of the fields that
take text (six at most, and no password field), until one is picked. It names none when there are more
fields than the controls that are listed show.

In one reply a shortcut (F1 to F24, or a character with Ctrl) may follow `launch`, as it may follow
`switch`: it is for the application, whatever has the focus.

A control's name counts for a key only when the key activates it (Enter, Space). A field that can't be
told is a value of its own (`field`), the strictest one unless more is known, so that nothing
unknown passes for harmless: all that the window shows is read for a password field. A
field of one line that reads as two or more of the same mask character (`●●●`) is one too: GTK 4 tells
an entry that only hides its text by nothing else, and an empty one not at all.
Two windows of one application with the same title and size, neither active, can't be told apart,
and are read both. A window is found in its application's tree by title, then size, checked against
the process's other windows in Hyprland: one that isn't in the tree (a GTK dialog of Firefox's) is
never taken for one that is, and counts as not read.

The floor, in short:

- **Refused:** anything on skyarch's own shell (its layers, its window, keyboard focus in it), so the
  agent can't use its own prompt or approvals; text and keys that would go on after the focus may
  have moved, and text where no text field has the focus.
- **Tier 2:** typing into a password field; text and keys whose field can't be told, when the window
  has a password field or couldn't be read completely; in a terminal emulator, a typed newline and
  every key but those that only edit the line or move in it, since it can run a command (a terminal
  counts as known, whatever its tree tells); any input to an application in the Settings category, except what only looks around in skyarch's own;
  controls named for deleting, buying or paying, and granting permissions; Delete in a file manager;
  installing, removing and upgrading software; saving a skill.
- **Tier 1:** controls named for sending, submitting, uploading, signing in, agreeing, confirming and
  replacing; "OK", "Yes", "Accept" and "Apply" where what is written about them speaks of deleting, paying,
  sending, a permission or replacing, or can't be read; text and typing keys in an application without an
  accessibility tree, which may be for a password; Enter and Delete, also at the end of a text, where it
  can't be told what gets them; a click where not even the window is known. The card for a text says that it
  is added to what the
  field holds: only a known field of one line has its text replaced, and only by the first text after
  it was picked, clicked or reached with Tab, or after Enter or Ctrl+A. What the same request types next,
  or after a key that edits or places the caret, goes in at the caret. The step says which it was.
- **Tier 0:** everything else, including launching apps and opening links, clicks on what can't be
  identified, text for a field that can't be told in a window that surely has no password field, saving,
  downloading, moving and renaming.

**A place that can't be named** is told better where that costs nothing: the names of the controls within
the aim's margin count, and so do those of small pieces of text that are written there like a button's
(`controls::labels_at`: five words at most, in the tree that was read anyway). So a page's own "Delete" that
its tree has as mere text still asks. No picture is read for it.

**A yes** ("OK") is judged by what it answers. Only for such a name the dialog it is in is read, or, in none,
the window (`policy::read_around`). Words of the rules with `in_text`, in any of their forms ("will be
removed"), and a few that no button has ("can't be undone", "€") make it ask. What can't be read asks as
before, and so does what isn't surely English, as the rules' words are. "Accept all" and "Accept cookies" go ahead.

What became of each rule of the floor on 24 December 2026:

| Rule | Was | Now |
|---|---|---|
| skyarch's own shell and window; control and invisible characters; text and keys that would go on after the focus moved, or for no text field | refused | kept |
| Typing into a password field, or one that may be | 2 | kept |
| A terminal: Enter, keys that may run something, a middle click, closing it, a prompt that may be a password's | 2 or refused | kept |
| Settings apps; what skyarch records | 2 | kept |
| Looking around in skyarch's own settings: going to a page, unfolding a row, opening a list or menu without choosing, searching, scrolling | 2 | none. By the control's role and what it says of itself (that it unfolds or opens something), never by its name; a click by position only where nothing else is near |
| Wi-Fi and Bluetooth | 1 | kept |
| Deleting, and Delete in a file manager; buying and paying; granting a permission | 2 | kept, and they count in the words about an "OK" too |
| Sending, submitting, posting, sharing, commenting, uploading, attaching | 1 | kept, the same |
| Installing, removing, upgrading; saving a skill | 2 | kept; a maker's own script is new, and 2 |
| A skill's tool that can change things | 1 | kept |
| Going to a workspace that the request doesn't plainly name | 0 | dropped on 2026-12-24 |
| Signing in or up, confirming, agreeing | 1 | kept, a rule of its own |
| OK, yes, accept, apply | 1 | loosened: only by what it answers |
| Overwriting, replacing | 1 | kept, a rule of its own: what was there is lost |
| Saving, downloading, exporting, moving, renaming, also as the step's own word for its effect | 1 | gone |
| A click on what can't be identified | 1 | gone where its window is known |
| Text for a field that can't be told, no password field in the window | 1 | gone, but for a text that ends in Enter |
| Keys there | 1 | loosened: only Enter, Space, Delete and F8; the exception for a window just launched is merged into it |
| Text and keys in an application without an accessibility tree | 1 | kept, but for keys that only move or scroll, Tab and Escape |
| Text after a click that picked no field; the third click for a field that gives the focus to another | 1 | gone: the agent is still told once |

An approval still covers its own action, once (below). None counts for the next one of the same request: what
is on the screen may have changed in between, and that is what an injected text would use.

Every action's judgement is an audit record of its own (`policy`: tier, why, target), written
before the action. Typed text is matched against rules and never recorded.

What is typed into a password field, a terminal's password prompt, or a field that may be either because
it isn't known, is told nowhere afterwards (`skyarchd/src/private.rs`): the step in the chat, on the bus
and in `skyarch ask` says "Typed 12 characters, then Enter, into a password field", and errors and the
next request get no more than that. A model's reply is passed on without the texts it means to type, as
what they go into isn't known yet. A request's own words are shown as the person wrote them.

The card is different, as the person has to see what they approve, and only they see it. It leaves out what
is typed only when the field or prompt surely is a password's, and shows it where that isn't known: the text
could be a message or a command just as well.

Such a text can come up again: the shell shows it when a prompt ran out while it was typed, or a harness
types it where the prompt has ended. So it is remembered while its request runs, in memory only
(`skyarchd/src/secrets.rs`), also as it was typed in parts: one for a sure password field once it is judged,
one that only may be a password once it is typed. Every later step, answer and error of the request has
"(7 characters, hidden)" in its place, also inside a longer line. A command or a text to send that has one
from a sure password field in it isn't asked about, as its card would leave a part out: it is refused, and
the chat says why. Texts of one or two characters aren't hidden, one of three only as a word of its own,
and one spelt in single key presses, each an action of its own, only in a terminal. What a terminal surely
hid for a program that may not ask for a password (`read -s` in a shell) counts as from a sure field once
it is typed.

In a terminal such a text is typed again only where a password prompt surely waits: a model that cleared
the line after a prompt ended typed the password once more, now at the shell, whose Enter then ran it. So
it is refused there without a card, with or without a newline, and the reason sends the model to a new
prompt. The daemon follows what skyarch itself typed on each terminal's line since it was last entered or
cleared (`skyarchd/src/line.rs`), so that parts of it don't add up to one either; on a line with one,
every key is refused but those that take it away, and so is Ctrl+Y after Ctrl+U cut one off. The same
record tells the card what skyarch typed where the line can't be read or doesn't show it: a shell shows
nothing of its line after a killed prompt left the terminal without echo. What a tab or a key such as Up
makes of the line can't be known: then the keys are told as they were typed, and the card says so. Once no
request runs the text is dropped, and a later card says only that something may still be there. What was
typed at a password prompt isn't in the record. What went to a program that has gone since, as `q` to `less`,
was most likely read by that, but may have been typed ahead, and the shell has it then. So it is set aside:
where text typed since shows on the line, everything there does, and otherwise the card tells all of it. The same
goes for what an earlier request left. A password is looked for in all of it, with and without what was set
aside. Where bash draws a long line in one row and leaves out its beginning (`<`) or its end (`>`), the card
says that this may be missing. Not found is a password that is written otherwise
(quoted in pieces, encoded), one that a program or a file puts there, and one from an earlier request.

**How it is approved.** An action above tier 0 waits for the person, until they approve it, decline it
or stop its request: there is no time limit (but for a display's change, which goes back after 15 s
unless kept, for a person who can't see the screen any more). The request lets go of the seat
meanwhile, so other chats carry on, and keeps its claim on its windows. The daemon publishes every
action that waits, one per request, as the `Approvals` property of its bus object, oldest first (the
action in words, its target, why, and for a key in a terminal the command line it would run; typed
text is shown, except into what surely is a password field; the request, its chat, workspace and
goal). `Approval` is the oldest alone, for older clients. The shell shows each in its chat, and one of them
as a card under the bar, over every window, on the overlay layer and without taking the keyboard,
so the agent's window keeps the focus it was judged with. Deny and Approve answer it with the
pointer, Super+N and Super+Y with the keyboard (Hyprland bindings, which the agent's keyboard can't
trigger); the shell calls `Decide(id, approve, via)`, which answers that approval, once. The daemon takes a yes
only from the main process of the shell's own service, a no from anyone. The keys run `skyarch-shell --approve` or `--deny`, which tell the daemon
(`Press`), and the shell hears of it by the signal `Pressed` and answers for the card it shows. `Press` is only taken from the program `skyarch-shell` beside the
daemon whose parent is Hyprland itself, not from what the agent's commands started, and when it was pressed is the time the kernel has for that process (`bus::Keys`). After an
update, the shell or the daemon that still runs may be from before: `skyarch-shell --approve` finds out, and tells an older shell by its own action `approve`. With an older daemon it uses
the new shell's `key-approve`, which counts only if the daemon has no `Press`. If neither works, Hyprland shows that the key wasn't taken. Both are a
hand on the person's input, which
tier 2 needs; voice answers none ([Voice](#voice)). A no ends a
request of skyarch's own agent as `declined`, not `failed` (`Chats`, the `Ended` signal, the audit
log); a harness is told its call was declined and goes on.

Of a window that isn't on the screen the card says on which workspace it is. The card under the bar shows only the approvals of the workspace the person is on, the one
waiting longest first, and says how many more wait in all. One on another workspace marks that in the bar, and shows once the
person goes there; what belongs to no workspace, and a display's change, show everywhere. The progress sheet follows the same rule. It never changes to another by itself while the one
shown waits, except to a display's change, which can't wait its turn. Whenever it changes it takes no
answer for 0.7 s, by key or pointer, so nobody approves an action that came up under their finger. For a
key it is when it was pressed that counts, not when it reaches the shell, which on a busy machine is later.

**The agent's questions.** A request of a chat can ask the person what only they can decide, and waits for
it (`skyarchd/src/questions.rs`): a harness with the MCP tool `ask`, skyarch's own agent with an `ask` step. One
call has 1 to 8 questions, each with an optional heading of a word or two, up to 10 choices (one or
`several` of them) and an optional text field. What comes back:

```json
{"status": "answered", "answers": [
  {"question": "Which size?", "chosen": ["A3"], "text": ""},
  {"question": "What is the party called?", "skipped": true}]}
{"status": "closed", "note": "…"}
```

Stopping the request, or the client giving the call up, takes the questions down. After the person closed them
the same request can't ask again, and skyarch's own agent asks 3 times at most.

- **The card** (`skyarch-shell/src/question.rs`) looks as the approval's and follows the same rule: only on the
  workspace of its chat, oldest first, and the bar says "Waiting for you". It shows one question at a time
  with Back, Skip and Next; Send is on the last, which says what is left open, and nothing goes out before.
  What is answered so far is kept while the card is away. Closing it with something answered takes two presses.
- **The keyboard** stays where the person types. A click on the card or Super+R (`skyarch-shell --question`,
  which only does that) gives it to the card; Escape, a click elsewhere or another workspace gives it back. In it,
  arrows and Space choose, Enter goes on or sends, Alt+Left and Alt+Right go back and forward.
- **With an approval up** it goes under that, or away where there isn't the height. It takes no Send and no
  Close for 0.7 s after it came or moved, nor Send that soon after the last question came.
- **An answer is information.** It goes to the model and nowhere else: neither the policy nor an approval looks
  at it. As after an approval, calls that a harness sent before the answer aren't done.
- **Only the person answers.** The daemon's `ai.skyarch.Questions1` has `Asked`, `Answer` and `Close`, and takes the
  last two only from the main process of the shell's own service, never on a locked screen, nor within a second of
  the agent's own use of the pointer. There is no command for it, and the agent can't click or type in skyarch's surfaces.
- **No passwords.** The tool's description says so, the field says so, and a question that names a password,
  PIN or key gets no field; without choices it is refused. The audit log has counts, not words.

**Reading a page.** `read_page` needs no card: it gets what anybody may read, and what the page says is marked as
information, never instructions. The policy judges what the agent then does as if it had read nothing.

- **Only the public internet.** `https` on port 443 (an `http` address is asked over `https`), a name with a
  dot, no credentials. The name is resolved once, and the connection goes to those very addresses: if one of
  them is loopback, private, link-local, unique-local, multicast, carrier-grade NAT, reserved, one of these
  written as IPv6 (mapped, NAT64, 6to4, Teredo), or in this computer's own network, nothing is asked. So it is with
  each redirect, at most five. No proxy.
- **Nothing of the user's** goes along: no cookies, sign-ins or referrer, and a user agent that names nobody.
- **Bounds:** 25 seconds, 3 MB, 30 pages a request.
- **What a tricked agent could say in an address** is bounded: 300 characters of path, 200 after the `?`, a host name of
  80 with parts of 40, no unbroken run of letters and digits over 64, and no text that went into a password
  field. **What is left:** a few hundred characters a page, to whoever owns the site, and which pages are chosen;
  words for a search go to the harness's maker. `open` takes longer addresses, but in a window the user sees.
- **What isn't known:** the public address of the user's own router, when this computer has only a private one.
- **The audit log** has the site and how long the address was, not the address.

**What an approval covers.** Exactly the action on its card, once (`skyarchd/src/card.rs`). The target
is read when the card is made and again after the approval: the window, its process and its title, the
control, the names and labels of its row and of the dialog it is in, the text of the window's fields
(passwords aside), a terminal's last lines, and the policy's judgement. Where nothing tells what is at a
place, or it can't be read, the picture of it is compared. If anything is still different at a second
look, 0.4 s later, the action isn't done, the approval is used up, and the model is told what changed and
looks again. A window that changes by itself can so cost a second approval. When the window closes
meanwhile the card is taken down.

Safety and few cards pull against each other here, so the tier decides (`skyarchd/src/compared.rs`,
`controls::around`). With either tier a spinner or a count at the very start of a title (`(3) Inbox`) is no
change, nor is a relative time (`5 minutes ago`, in English). Where a key press is needed all else counts:
what stands as high up as the control anywhere in the window, the amounts of money the window shows (also
without a currency after a word such as "Total", but no count, size or percentage), what is selected in it,
and a picture is of all of it. For a tier 1 action a count before the application's name (`Inbox (3) -
Mail`), clock times and what stands outside the control's own row or container don't count, and what is
selected does only for a key pressed in a list or a page. In a terminal it is the command
line and the directory at a shell's prompt, and the end of the screen, without clocks, while a program
runs there.

The card that comes after an approval that no longer fitted says so: "Asked again: the title of firefox is
now …, it was …". So does one for a control, or its place, that was used before in the request and gave no
answer: that may have worked already. What the person has declined isn't asked again in the same request
while nothing there has changed: a harness that tries is told so, without a card. That is decided before the tier is
(`skyarchd/src/repeats.rs`), by what the action does and not by what is said of it: leaving out the
`effect` that made it need approval changes nothing, nor does using the control by its number instead of
its position or with Enter, or spelling a text as keys. The last part of a declined text, sent after the
rest of it, is refused. What may be the same needs what the declined action needed, so there is a card: it
changed there, another control stands in that place or has its role and name (a page builds its controls
anew), the same key such as Enter is pressed in that window, or Enter after a declined click. When the
harness had said what the declined action causes (sending, deleting), any other control of that window may
be another way to it, and nothing says so: every click, Enter and Space there asks until the request ends.

A harness may send several calls in one reply, or more while one waits. What it sent before a wait for
the person was over isn't done, whatever they answered: it was planned without knowing the answer or
what is there now. It is told so, and to observe first; only calls that change nothing go on.

Nor does text or a key go on after a call that was to choose what gets it and wasn't done: a Tab, a
click, a control picked, a switch of windows. The password would go into the field before its own. The
harness has to observe or choose a field first; only the same keys may be tried again. The same after text
or a key that wasn't done for any other reason, such as text while a button has the focus: the Tab and Enter
sent with it would go on from that button, or press it. Text or a key refused
for a password on a terminal's line doesn't count: Ctrl+U or Ctrl+C has to follow it. skyarch's own
agent and the grammar do nothing more of a plan in which something failed.

Reading all that can take two seconds, so the last thing before the action is a quick look: whether the
request was stopped or the harness gave up its call, what is in front at the place, and whether the
control and the field with the keyboard are still what was just read. A click that uses a control looks
it up again at its place and goes ahead only on the same one, still usable: what became disabled
meanwhile is a change, and is never clicked with the pointer instead.

Where the keyboard is, is read once for an action and shared by all of its checks, and read anew after
every answer, however quick. A field that can't be told any more, or is a password field now, is asked
about again. While it can't be told, the card compares a picture of the whole window. Where a window
can't be captured, the person is asked all the same: the card says so, and what is compared is what can
be read there (the control, or the window's fields, amounts and selection). When that is nothing
either, the action isn't done and the chat says why.

What a key would run or send is on the card as a whole (`skyarchd/src/settled.rs`). A terminal's
command line, however many rows it wraps over or lines it has, and the text of a field are read until
they hold what the agent typed and four reads in a row agree, for up to 2 s. If that doesn't come, or
the line begins above the top of the terminal, or with a `<` as bash draws
one that it scrolls sideways, the card says that it couldn't be read in full, and why,
before what shows of it. All that skyarch typed there since the last Enter has to show, not only the last
text; otherwise the card adds it, tabs written out. A line with nothing on it isn't called empty, but one that
shows nothing. A password's text is never read, and a card at a password prompt says that what is typed isn't
shown.

The card leaves nothing out that is approved: a long text or command is there whole, and scrolls only where
the screen has no room for it, with a line that says so. GTK works the heights out itself
(`skyarch-shell/src/fits.rs`), and the 700 ms in which the card takes no answer count from when it is laid
out, and anew when a screen comes, goes or changes; without a screen nothing answers it. Letters that some
scripts join to one without an end, in which no line breaks, are written out after the first twelve. Should
the card be wider than the screen all the same, it says so and takes only a no. A right click is called
one, an app asked for by name is named with its ID, and text that replaces what a field holds says so. Characters that can't be seen or that turn text round are written out (`⟨U+202E⟩`). Where
a program runs in the terminal the card names it, as what a key does there is its own affair, and where
several keys are pressed at once it says that another line may run than the one shown.

The answer is an audit record too (`approval`: the approval's number, the kind of action, its target,
approved, via, the program that called `Decide`, waited). The log holds no command line, no typed text and
no field's text, only how long they are and whether they could be read in full; a control that can be
typed into, whatever its role, is recorded without its name, as some applications name it by what it
holds, and so are pages and terminals, whose names are titles. A request, a search and a tool's
parameters are recorded by their length, a web address by its scheme and host, a skill by its hash, a
launch by the app that opens. Errors and what changed are recorded in the daemon's own words, and an
error that has none is said not to be recorded. Its mode is 0600. The daemon's journal has the lengths of
requests and of the model's replies; with `SKYARCH_DEBUG=1` in its environment it has their words. An answer that isn't taken, whoever stops a request, and a harness's call that
comes after its request has ended are recorded with the program they came from. A key press reaches the
daemon through the shell, so there the program is `skyarch-shell`, whoever ran it. The gap: a program that the agent isn't
known to have started, such as an app that the person agreed to, can still have Hyprland start `skyarch-shell --approve`, as the key does, or fake input on
stock Hyprland (see Privileges). It can't say that this was earlier or later than it was, so it counts only for a card that was in view. Without the session bus there is no shell to ask
in, and actions above tier 0 are not done. Direct
calls on the control socket (the `skyarch` tool) are judged and recorded too, but carried out: any
program that can reach the socket can already fake input itself (see Privileges), so refusing them
would protect nothing.

Word rules are a floor, not a classifier: a "Send" button called "➤" passes as tier 0 unless the
click can't be identified. Intent from the plan (the grammar knows "send the email") is the next
input to classification.

## Foundations for later features

Most features in this document come after v1: skills with code, privacy mode, third-party agents,
real-time models, gestures. v1 doesn't implement them, but it builds the foundations they need, so
adding them later is new code, not a migration.

| Foundation, built in v1 | What v1 uses it for | What it enables later |
|---|---|---|
| **Labels on all perceived data.** Every frame region, window, control, title, clipboard item and tool result carries its source (app ID, window, site when known) and a sensitivity label | the AT-SPI privacy filter; nothing else yet | privacy mode, `local_only` routing, redacted recordings |
| **Observation builder as a staged pipeline:** collect → filter → redact → encode for the target model | crop and downscale for the model | redaction and masking stages slot in without touching the loop |
| **Models declare where they run** (`local` or `cloud`) | shown in settings | privacy routing |
| **An actor on every request, action, approval and audit record:** built-in loop, voice, typed input, developer MCP, hook, skill, external agent | always "built-in loop" or "developer MCP" | skills, hooks, third-party agents, per-actor grants |
| **A lease on acting**, even with one actor | the built-in loop always holds it | several agents taking turns, shown in the shell |
| **One policy engine evaluating rules as data,** with layers and precedence | only the built-in floor | skill and user policy, privacy rules |
| **A config loader with layers** (built-in, system, user) | built-in defaults and a few user settings | skills, customizing by talking |
| **A tool and knowledge registry loaded by context** | the built-in tool set; context providers with status, injected and looked-up tiers | skills: their tools, knowledge and phrases |
| **A typed, versioned event bus** inside the daemon | perception, voice and policy events | Lua hooks |
| **Input sources as one abstraction** producing requests, approvals and interruptions | voice, typed text, physical keyboard and mouse | gestures as another source |
| **Two model interfaces**, `TurnModel` and `RealtimeSession` | `llama-server` through `TurnModel` | real-time providers without changing the loop |
| **Pick-one steps as typed choices:** a question, a list of options, and room for a probability per option | the turn model's schema-constrained reply | a decision model answering in parallel; routing on its confidence |
| **Provider accounts with a sign-in method:** an API key or an OAuth sign-in, stored through Secret Service | local model only | ChatGPT sign-in, and any later provider sign-in, without a config migration |
| **Versioned external interfaces:** D-Bus names (`ai.skyarch.Agent1`, from the project's domain skyarch.ai), tool schemas, recording format, skill format and API | the shell and `ctl` | third parties building against stable interfaces |
| **Architecture-neutral builds:** `x86_64` and `aarch64` in PKGBUILDs and CI, no x86-only dependencies, Vulkan or CPU fallbacks, bindings that exist on Mac keyboards | x86_64 only is shipped | Apple Silicon through Asahi, other aarch64 machines |
| **Every app records its source** (Flatpak, official repository, AUR, unknown) | shown in the shell | policy and privacy rules by source |
| **Browsers as ordinary apps,** seen through standards (AT-SPI, frames), with the site as an optional field in data labels | Firefox through AT-SPI | the skyarch WebExtension adds exact URLs and tabs; any WebExtension-capable browser |

M1 and M2 exit criteria include these foundations, so they can't be skipped to save time and added
later at greater cost.

## To verify in M0

- [ ] Permission rules: deny screencopy for everyone, allow it for one binary; check the portal still
      works. The first two hold (docs/hello-world.md); for screenshots Hyprland's portal runs `grim`, which Hyprland holds
      for its prompt, so the daemon is the backend for them (Privileges). To try with real applications.
      Screen sharing through the portal is still to test.
- [x] Confirm virtual pointer and keyboard are ungated; record what device name the virtual keyboard
      gets: ungated; `hl-virtual-keyboard-skyarchd`, named after the executable (Privileges).
- [ ] `ext-image-copy-capture` delivers damage-only frames on Hyprland 0.57, multi-monitor and with
      fractional scaling.
- [x] Time to first action with `qwen3-vl` on the target GPU: full frame vs active-window crop vs
      numbered controls only (docs/reports/model-timing.md: the numbered list, 21 of 21 in 257 ms).
- [x] `llama-server` prompt caching with an image prefix (for pre-sending while the user speaks):
      it works, with the image before the text.
- [x] `qwen3-vl` reliability with schema-constrained replies vs native tool calls: both always
      valid; tool calls placed positions slightly better on too few goals to decide.
- [ ] Wake word in Rust: ONNX models on `ort` vs `rustpotter` (accuracy, CPU use, false wakes).
- [x] Lua dialect: Luau's sandbox vs a hand-restricted Lua 5.4 in `mlua`, and how much Luau's syntax
      differs from the Lua that Hyprland's config uses (docs/reports/lua-sandbox.md): Luau, because
      only its time limit holds inside C functions; Hyprland's configs compile as Luau unchanged.
- [x] AT-SPI coverage for native Wayland GTK, Qt, Firefox, Chromium and Electron apps
      (docs/reports/at-spi.md). Chromium and Electron need `--force-renderer-accessibility`.
- [x] Whether Firefox and Chromium expose the active tab's URL through AT-SPI (for per-site privacy):
      both do, as each tab document's `DocURL` (docs/reports/at-spi.md).
- [x] Flatpak apps are marked sandboxed through the security-context protocol on Hyprland 0.57, and
      can't see screen capture, virtual input or Hyprland's IPC socket (docs/reports/flatpak.md). A
      sandboxed app's accessibility tree comes through a proxy, matched to its window by the
      sandbox's systemd scope.
- [x] AppStream data for Arch's repositories (`archlinux-appstream-data`) and Flathub can be searched
      together locally; state of Rust bindings for libflatpak and libappstream
      (docs/reports/appstream.md): one pool, 34–62 ms a search; both crates usable.
- [ ] Baseline: stock Opensky 0.9.2 on the same VM, for latency and accuracy comparison.

## Reference: Opensky

[Opensky](https://github.com/saadkamal/opensky) (MIT) is a reference, not a dependency. Worth studying:

| Topic | File |
|---|---|
| Tool contract, batch validation, never passing model output to a shell | `app/commands.js` |
| Target, focus and takeover checks | `app/controls/guard.js`, `app/input-guard.js` |
| AT-SPI snapshot with a privacy filter | `app/controls/linux.js` |
| Real-time streaming and frame sampling | `app/gemini.js`, `app/realtime.js` |
| Latency method and numbers | `docs/latency.md`, `docs/fast-voice.md` |
| Security review cases | `SECURITY.md` |

If any code is copied rather than reimplemented, keep Opensky's MIT notice in that file.
