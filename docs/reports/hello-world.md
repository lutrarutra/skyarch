# Hello world: report

2026-12-19. What the hello world (docs/hello-world.md) set out to show, what worked, what didn't, and
the numbers. Measured in the development VM: VMware Workstation Pro on Windows, Arch Linux, Hyprland
0.57.2 on `vmwgfx` with software rendering, one 3440×1440 monitor; `llama-server` (Vulkan) with
Qwen3-VL-2B-Instruct on the host's Radeon RX 9070 XT.

## The demos

| Demo | Result | Time |
|---|---|---|
| `skyarch ask "open a terminal and type hello world"` | works | 249 ms end to end (launch 150 ms, typing 87 ms) |
| `skyarch ask "open firefox, click the search box and type hello world"` | works, 4 of 4 runs | 4.5–4.9 s |

Demo 2, step by step (4 runs):

| Step | Time |
|---|---|
| launch Firefox until its window has focus | 0.6 s |
| settle: wait until the screen is still for 300 ms | 0.94–0.98 s |
| scale the frame to 1280×536 and encode PNG (70–93 KB) | 11–12 ms |
| model: one turn, 1244–1256 prompt tokens | 2.86–2.92 s |
| click | 1 ms |
| type "hello world" | 59 ms |

## Exit criteria

| Criterion | Status |
|---|---|
| Both demos from the `clean` snapshot using only the installed package | Mostly. Reverted to `clean`, installed the `skyarch-git` of that day with `pacman -U`, added the `require(...).setup()` line and a drop-in naming the model server, rebooted. Demo 1 worked (467 ms, the first launch of kitty after boot). **Demo 2 failed silently on its first run** (below); its second run worked (6.1 s). |
| Demo 1 under one second | Yes: 249 ms. |
| Demo 2's time per step recorded | Yes, above. |
| The kill switch stops typing mid-request | Yes for the command the bind runs (`systemctl --user stop skyarchd`): a 600-character text stopped after 180 and 378 characters. The bind is registered; **pressing it on a physical keyboard is still to do.** |
| `grim` gets Hyprland's permission prompt; the daemon never does | Partly. grim is held (no image, timed out) while the daemon captures freely. **The prompt can't draw in the VM** (`hyprland-dialog` hits the `vmwgfx` dmabuf bug); check on real hardware. |
| The daemon spawns no child processes for capture or input | Yes: no children; launched apps are Hyprland's. |
| Every audit record has an actor; every perceived window and frame has a source | Yes for the audit (actor, plus the peer's pid and executable). Frames name their output and protocol; windows their address and class. |
| CI green on x86_64, aarch64 check passes | Yes locally (`cargo xtask ci`); not yet run on GitHub (not pushed). |
| This report, and architecture.md updated where proven wrong | Yes. |

## What the hello world changed in the design

- **Agent key presses never reach compositor bindings.** Hyprland matches bindings by key position,
  so a virtual keyboard triggers them like a physical one. Planned: classify every combination
  against Hyprland's binds. Done instead: Hyprland names a virtual keyboard after its executable and
  takes per-device settings, so `skyarch.lua` turns bindings off for `hl-virtual-keyboard-skyarchd`.
  Compositor actions become IPC tools. Simpler and complete: the agent can't press the kill switch at
  all. (architecture.md, Privileges)
- **A config error can turn permission enforcement off**: rules are read at startup, the
  enforcement option on every reload. Seen when a deploy briefly removed the module. skyarch's own
  Hyprland config must set enforcement in a file that can't fail. (architecture.md, Privileges)
- **llama.cpp's `llama-server`** instead of Ollama: the decision came before the hello world; it
  served images and schema-constrained replies without trouble.
- **Plan with the grammar, ground with the model.** A 2B vision model finds things well (its first
  click was on target in every run) but doesn't decide when it is done: it clicked the search box
  four times rather than set `finishes_goal`. The grammar plans the clauses it understands, the model
  only answers "where", and a one-action goal ends with its action.
- **Settling has two stages**: window events say when a window is mapped and focused, frames say when
  it is drawn. Firefox has focus at 0.6 s but is still only at 1.6–2.6 s. Capture is damage-driven
  in Hyprland, so "no frame for 300 ms" is a real stillness test, but a blinking text cursor is
  damage every 500 ms, which caps the quiet period.

## What didn't work, or isn't done

- **Demo 2 can report success without succeeding.** From the `clean` snapshot, Firefox restored an
  old session: a Google results page under a cookie-consent dialog, with no search box in view. The
  model clicked near a search result, "hello world" was typed into nothing, and the agent reported
  success, because a one-action goal ends with its action and nothing checks the result. A goal
  needs a check after acting (look again: did the expected change happen, did a text field take
  focus?) before the next step runs. This is the first thing to build after the hello world.

- Hyprland's permission prompt in the VM (above).
- The physical kill switch: it needs a person at the VM.
- The model server's address is a systemd drop-in for now; it belongs in a configuration file.
- `paint_cursors` is untested: the VM draws a software cursor into every frame anyway.
- Goals longer than one action depend on the model saying `done`, which the 2B model doesn't do
  reliably. Untested beyond one-action goals.
- Typing waits 5 ms per character so the kill switch can stop it; long texts are slow (600
  characters ≈ 3 s).
- Model turns cost 2.9 s, nearly all prompt processing of a fresh image. Options: smaller
  screenshots, cropping to the focused window, a faster model, or the KV cache across turns.
- The daemon re-reads every frame in full (20 MB at 3440×1440) whenever the screen changes; fine
  idle, wasteful during video. It needs a frame-rate cap or damage-limited reads.

## Numbers worth keeping

- Hyprland IPC request: a few milliseconds; a window opens about 120 ms after `exec`.
- Typing: "hello world" in 10 ms in a burst, 59–87 ms with the 5 ms key delay.
- Capture: first frame from a new session 41–51 ms; from the held frame, a screenshot is the PNG
  encoding (15 ms for the full monitor, 12 ms scaled).
- `skyarchd`: 2 threads, 80 MB resident (two full frames), no children.
- Model: Qwen3-VL-2B at about 87 tokens per second; about 1,250 prompt tokens per 1280×536
  screenshot turn.
