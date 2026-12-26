# AT-SPI: coverage, and checking the agent's work

2026-12-20. Two things, done together because the second needs the first:

1. **Coverage spike** (M0): what the accessibility tree gives us for native Wayland GTK, Qt, Firefox,
   Chromium and Electron apps, how fast, and what it takes to turn on.
2. **Checking after acting.** In the hello world's clean-snapshot run, demo 2 reported success while
   the model had clicked a search result behind a consent dialog (docs/reports/hello-world.md). The
   agent took the model's word for it. Now it checks, where it knows what success looks like.

Measured in the development VM (Arch Linux, Hyprland 0.57.2, software rendering, one 3440×1440
monitor), with `skyarch a11y` (new) and the daemon. Versions: at-spi2-core 2.62.2, Firefox 162.0.1,
GTK 3.24.52, GTK 4.24.2, Qt 6.12.1, Chromium 159.0.8154.112, Code - OSS 1.138.0 (Electron).

## Coverage

One app per toolkit, each started after accessibility was on, read from its window down, skipping
what isn't showing:

| App | Toolkit | Nodes | D-Bus calls | Walk | What the agent gets |
|---|---|---|---|---|---|
| Firefox (new tab) | Gecko | 119 | 715 | 256 ms | toolbar buttons, the address bar (`combo box "Search with Google or enter address" [editable, focused]`), the page: links, buttons, the page's search box |
| Mousepad | GTK 3 | 15 | 375 | 132 ms | the text area (`text [editable]`); little else on screen |
| GNOME Text Editor | GTK 4 | 84 | 420 | 216 ms | header bar toggle buttons with names (`Open`, `Main Menu`), the text area |
| GNOME Calculator | GTK 4 | 106 | 530 | 275 ms | every key as a named button, the display (`text box [editable]`) |
| FeatherPad | Qt 6 | 34 | 298 | 142 ms | the text area, the search bar's field and its combo box; some icon buttons have no name |
| Chromium (new tab) | Chromium | 1 | 9 | 2 ms | **nothing**: an empty frame (below) |
| Chromium, `--force-renderer-accessibility` | Chromium | 137 | 1089 | 389 ms | the address bar (`entry "Address and search bar" [editable]`), the page's search box (`combo box "Ask Google"`), links, buttons |
| Code - OSS | Electron | 1 | 9 | 2 ms | **nothing**, as Chromium |
| Code - OSS, `--force-renderer-accessibility` | Electron | 318 | 1598 | 559 ms | the workbench, editor and chat input (`entry [editable]`) with long, descriptive names |
| kitty | none | – | – | – | no tree at all: coordinates only |

Findings:

- **Turning it on.** Setting `org.a11y.Status.IsEnabled` on the session bus is how an assistive
  technology does it, and it persists (it is GNOME's `toolkit-accessibility` setting). Apps read it
  when they start: ones already running stay invisible until restarted. So the daemon connects when
  it starts, not on first use.
- **Positions.** On Wayland an app doesn't know where its window is, so `GetExtents` is asked for
  window coordinates and offset by the window's position from Hyprland. Checked on screen for
  Firefox: the address bar at 2053,70 1059×32 is where the screenshot has it. GTK 4's positions are
  shifted, by 33 pixels in skyarch's Settings (found later, docs/reports/model-timing.md).
- **Firefox's web content is never SHOWING.** Controls inside a document are VISIBLE but not SHOWING;
  only the document itself is SHOWING, when its tab is on screen. A walk that prunes on SHOWING
  misses the page entirely (62 nodes, none from the page). The walk now counts VISIBLE below a
  showing document: 119 nodes, the page included, and hidden tabs still skipped.
- **Chromium and Electron build their tree only for a screen reader.** They turn on their AT-SPI
  bridge from `IsEnabled` (hence the empty frame), but fill it only when they find a process named
  `orca` (they scan `/proc`), or when started with `--force-renderer-accessibility`. Tried and not
  enough: the `ACCESSIBILITY_ENABLED=1` environment variable, and registering for AT-SPI events the way
  a screen reader does. Pretending to be Orca would be a hack. The flag is the supported switch, and
  Arch's Chromium and Code launchers read their flags from `~/.config/chromium-flags.conf` and
  `~/.config/code-flags.conf`. Decided (2026-12-20): skyarch ships both files with the flag in `/etc/skel/.config/` (`chromium-flags.conf`, and
  `electron-flags.conf`, which every Arch-packaged Electron app falls back to), accepting Chromium's
  accessibility overhead in every tab. (Since 2026-12-22 they are copied at login instead, by
  `user-tmpfiles.d`: accounts made before the package was installed get them too.) Started from those files alone, Chromium gave 144 nodes and
  Code - OSS 339. at-spi2-core 2.62 has no `ScreenReaderEnabled` property to use instead; `IsEnabled`
  is the only switch on the bus.
- **Cost.** About five D-Bus calls per node (role, states, name, extents, children): 130–560 ms for a
  window. That is fine for a check, too slow to do on every turn; a tree kept current from events is
  the way for numbered controls later.
- **Focus comes free.** Apps report focus changes as events (`object:state-changed:focused`). The
  daemon registers for them and follows focus on a thread of its own, so the focused control is known
  without walking anything.

- **Long pages are visible below the fold.** Gecko marks all of a page's content VISIBLE, on screen
  or not: about:license read 1,988 nodes in 3.6 s. A walk now skips subtrees whose rectangle lies
  entirely outside the window: 303 nodes in 0.85 s, and the shorter pages above are unchanged.
- **Browsers give each tab's address.** Every page is a `document web` node whose Document
  attributes include `DocURL`: Firefox for each tab, the hidden ones too (`https://example.com/`,
  `about:license`, `about:newtab`), Chromium the same (`https://example.org/`, with the flag above).
  The showing-only walk finds exactly one, the tab on screen, which is what per-site privacy needs.
  `skyarch a11y` prints it next to each document.

- **No shortcut through the cache.** AT-SPI's Cache interface (`GetItems`) answers in 6–7 ms with
  role, name and states for many objects at once, but only for those the app has cached: 5 objects
  from Firefox, 14 from GNOME Calculator, out of over a hundred. Walking stays the way to read a
  window.

Not covered yet: Flatpak apps.

## Checking after acting

The grammar now says, for some goals, what success looks like. Today one kind: clicking a text field
("click the search box", "click the address bar", "click the name field") must leave a text field
with keyboard focus. After the model's action, the agent checks, in the accessibility tree:

- the control that last took focus belongs to the focused window's app,
- it still has focus and is editable,
- the action put it there: it took focus after the action began, or the click landed on it
  (clicking a field that already has focus changes nothing, so no event comes).

A failed check is not success. The model gets another turn, told what went wrong (for example "clicked
at x=444, y=328, but keyboard focus is on link "…", not a text field"), and if the turns run out, the request
fails with the reason. If the model says the goal was already reached, the same check applies.
Goals without an expectation, or a desktop without accessibility, run unchecked, and the step's
record says so.

| Run | Result |
|---|---|
| Demo 2, Firefox new tab, 3 runs | check passed every time: `combo box "Search with Google or enter address"` (the page's search box hands focus to the address bar, which the check sees as a focus event after the click) |
| "click the search box" on google.com | passed: `combo box "Suche"` |
| "click the search field" in kitty | **failed, correctly**, after 4 turns: "no control in the focused window (kitty) reports keyboard focus". Before, this would have reported success. |

Demo 2 now takes 6.0–6.8 s (model turn 3.3–3.7 s).

### Typed text

After typing, from the grammar or the model, the agent reads the focused text field
(`org.a11y.atspi.Text`) and checks that it holds the typed text, polling for up to a second since
apps take keys in their own time. If it doesn't, a grammar request stops there, before its next step
(typically "press enter") acts on whatever got the text; the model gets another turn. A password
field, a terminal without a tree, or focus on something that isn't a text field go unchecked.

| Run | Result |
|---|---|
| "press ctrl+l and type about:robots and press enter" in Firefox | ok: the address bar holds it (737 ms in all) |
| demo 2 | ok, after the click's focus check |
| "type hello world" into GNOME Calculator's display | ok |
| "open a terminal and type hello world" | unchecked: kitty has no tree |
| "type hello world and press enter" into a page field limited to 3 characters | **failed**, enter not pressed: "the typed text is not in an unnamed entry" |

## Found on the way

- **Keys after `ctrl+l` were lost.** "press ctrl+l and type about:license and press enter" lost the
  first 1 to 9 characters in 6 of 6 runs ("bout:license", "ense"), and "example.com" went to a real
  site, xample.com. Firefox moves focus to the address bar in its own time; keys that arrive before it
  lands go elsewhere. After a key or click that another step follows, the agent now waits for the
  screen to settle: 6 of 6 right since, at 460–1040 ms for the three steps instead of 120.
- **Waiting for a still screen failed on a still screen.** Frames come only when something changes,
  and settling waited for a first new frame: on a screen where nothing moves, none came, and after
  10 s the request failed ("no frame"). Every earlier run had kitty's blinking cursor on screen, which
  hid this. Settling now starts from the last frame taken, and quiet time counts from when settling
  begins.
- **The daemon used a fifth of a core while idle.** It kept a frame requested at all times, and
  Firefox repaints without changing anything, each repaint a full 20 MB copy: 22% of a core with
  Firefox on screen, 2% on an empty workspace. Frames are now taken only when needed (screenshot,
  observation, settle): 0.3% with Firefox on screen. Hyprland delivers the changes made while no frame
  was requested as soon as one is: a screenshot after switching to a still workspace shows that
  workspace.
