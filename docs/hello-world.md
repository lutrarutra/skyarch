# skyarch hello world

Status: plan, 2026-12-19. The first step of M0 in [milestones.md](milestones.md).

The smallest version of skyarch that proves the core idea end to end: a Rust daemon that sees the
screen and operates it through Hyprland's own protocols, with privileges granted by Hyprland's
permission system, a kill switch, and one local model in the loop. Typed requests only; no voice and no
shell UI yet.

## The demo

In the test VM:

```sh
skyarch ask "open a terminal and type hello world"
```

A terminal opens and "hello world" appears in it, typed by the agent. This uses the local grammar
path, with no model involved.

```sh
skyarch ask "open firefox, click the search box and type hello world"
```

Firefox opens. The agent looks at the screen, a local vision model on the Windows host finds the
search box, the agent clicks it and types. This uses the model path.

Then three checks:

- Start a long typing request and press the kill switch: typing stops at once.
- Run `grim` from a terminal: Hyprland asks for permission to capture the screen. The daemon never gets
  that prompt.
- Every action appears in the audit log with its actor.

## Scope

**In:** Hyprland IPC (windows, monitors, events), screen capture through `ext-image-copy-capture`,
virtual keyboard and pointer, launching apps, settling on window events, a minimal local grammar, one
`TurnModel` for `llama-server` with schema-constrained replies, the permission rule, the kill switch, an audit
log, the `skyarch` command-line tool, CI.

**Out, on purpose:** voice, the shell UI, AT-SPI, policy tiers and approvals (only a fixed allow-list of
actions), extensions, MCP, privacy mode, packaging beyond one development PKGBUILD, the ISO.

**Foundations included from the start**, because they are cheap now and expensive later (see
architecture.md, "Foundations for later features"):

- every action and audit record carries an actor (`cli` for now)
- every perceived item (window, frame) carries its source: app ID, window, output
- the tool schema lives in its own crate, with JSON schemas that work unchanged as MCP tools
- the control socket protocol has a version number
- CI checks the workspace for aarch64

## Test environment

### Downloads

| What | Where | Notes |
|---|---|---|
| VMware Workstation Pro | [support.broadcom.com](https://support.broadcom.com) (free Broadcom account), see [Broadcom's download guide](https://knowledge.broadcom.com/external/article/368667) | free; no license key needed; choose the free option on first launch |
| Arch Linux ISO | [archlinux.org/download](https://archlinux.org/download/) | download from a nearby mirror or by torrent; check the signature or checksum listed on that page |
| llama.cpp for Windows | [github.com/ggml-org/llama.cpp/releases](https://github.com/ggml-org/llama.cpp/releases) | `llama-<build>-bin-win-vulkan-x64.zip` for AMD (a ROCm build also exists); unzip, no installer |

### VM (VMware Workstation Pro on Windows)

- VMware Workstation Pro, with **Accelerate 3D graphics** on.
- New VM: "Other Linux 6.x kernel 64-bit", UEFI firmware, 4 or more CPU cores, 8 GB of memory or
  more, a 40 GB or larger disk, and one NAT network adapter. Secure Boot off (the Arch ISO doesn't
  boot with it).
- Guest: Arch Linux installed by [`dev/install-vm.sh`](../dev/install-vm.sh) (with `VM_USER` and `VM_PASSWORD` of your choice), run as root on the
  installer over SSH: GPT with a 1 GiB EFI partition and btrfs subvolumes (`@`, `@home`, `@log`,
  `@pkg`, `@snapshots`), systemd-boot, NetworkManager, PipeWire, `open-vm-tools`, `openssh` (keys
  only, no root login), `hyprland`, `kitty` (the terminal Hyprland's example config binds),
  `firefox`, `xdg-desktop-portal-hyprland`, `mesa`, `rustup`, `base-devel`, `cmake`, and `grim` (only for the
  permission check). Root is locked; the user is in `wheel`.
- Start Hyprland from the TTY with `start-hyprland`. The config is `~/.config/hypr/hyprland.lua`,
  copied from `/usr/share/hypr/hyprland.lua` with a software cursor added for the VM:
  `hl.config({ cursor = { no_hardware_cursors = 1 } })`.
- VMware graphics quirk: Hyprland 0.57 accepts the `vmwgfx` driver for itself (SVGA3D, GLES 3.1),
  but rejects apps' GPU buffers (`zwp_linux_dmabuf_v1`, ARGB8888 with no modifier) with "invalid
  arguments for wl_surface.attach", so GPU-rendered apps such as kitty die on start. VM-only
  workaround: `hl.env("LIBGL_ALWAYS_SOFTWARE", "1")` inside `hl.on("hyprland.start", …)`, so apps
  render in software and send shared-memory buffers. Not at the top level of the config: there
  Hyprland applies it to itself, finds no GPU renderer and freezes. The login screen's greeter gets it from `skyarch-login`. *To verify*: whether Firefox needs the same, and whether to report it to
  Hyprland.
- No shared clipboard with Windows. VMware's helper (`vmware-user`) is an X11 program, and Hyprland
  only passes the clipboard between XWayland and Wayland apps while an X11 window has keyboard focus
  (`XWM.cpp`: "denying access to write to clipboard because no X client is in focus"). The helper
  never has focus, so nothing crosses. That rule is right for skyarch (a background program can't
  read the clipboard), so instead of working around it: copy and paste through an SSH session from
  Windows Terminal or VS Code Remote-SSH.
- Resolution: VMware's automatic resizing doesn't reach Hyprland either; set a fixed monitor mode in
  `hyprland.lua` that fits a VMware window on the host monitor (here `2560x1200@60` on a 3440x1440
  monitor, scale 1), and turn off View > Stretch Guest so VMware shows it pixel for pixel. Stretched
  to a window smaller than the mode, the screen looks blurred.
- One monitor is required. Two VMware displays are a stretch goal (*to verify*: multi-monitor with the
  `vmwgfx` driver under Hyprland).
- A VMware snapshot named `clean` after setup, so every test can start from the same state.

### Model on the Windows host

VMware gives the VM no GPU for compute, so during development the model runs in llama.cpp's
`llama-server` on Windows, on the AMD GPU, and the daemon in the VM reaches it on Windows' side of VMware's NAT network (VMnet8, e.g.
`192.168.182.1`). Only VMs on this machine can reach that address, so no host-only adapter is needed.

- Unzip the Vulkan build and start it bound to the VMnet8 address only, so it isn't reachable from
  your local network:
  `llama-server.exe -hf ggml-org/Qwen3-VL-2B-Instruct-GGUF --host 192.168.182.1 --port 8080 -ngl 99 --image-min-tokens 1024 -c 16384`.
  The first start downloads the model and its vision projector; `-ngl 99` puts every layer on the GPU;
  `--image-min-tokens 1024` is what llama.cpp asks for Qwen-VL grounding (pointing at things on screen);
  `-c 16384` keeps the context small: without it the server takes the model's 262,144 tokens, the
  KV cache spills out of video memory, and everything runs at a tenth of the speed
  (docs/reports/model-timing.md).
- First measurement (2026-12-19, VM screenshot 1280×800, Q8_0): about 1,000 prompt tokens per
  screenshot, ~87 generated tokens/s, 1.5 s for a schema-constrained action once the image was cached
  and 5.3 s cold. Unbounded integers in the schema let the model emit `y: 3000000000000000`, so
  coordinates need `minimum`/`maximum` in the schema; Qwen3-VL points in 0–1000 normalized
  coordinates (*to verify* in step 8; it goes into the model profile).
- Allow port 8080 in the Windows firewall for that address only.
- Check from the VM: `curl http://192.168.182.1:8080/v1/models`.
- The daemon reads the model address from its config. On a real skyarch install it is
  `http://127.0.0.1:8080`, served by the packaged `llama-server`; nothing else changes.

### Development loop

- The repository lives in WSL2 (`~/dev/skyarch`); editing, unit tests and `cargo
  check` run there.
- `cargo xtask ci` runs what CI runs: `fmt --check`, `clippy -D warnings`, tests, and `clippy`
  for aarch64, which is skipped where `rustup target add aarch64-unknown-linux-gnu` wasn't run.
- `cargo xtask deploy` (Rust, the usual way to automate a Cargo project): streams the source to the VM
  as tar over one SSH connection into `~/src/skyarch`, then builds and tests it there, with the build
  output in `~/.cache/skyarch/build` so builds stay incremental. The programs that run are in `~/.cache/skyarch/target/release`, and are
  replaced only once the tests have passed. From step 6 it also builds the
  PKGBUILD, installs, and restarts the user service.
- `cargo xtask vm <command>` runs a command in the VM.
- `SKYARCH_VM=here` does all this on the computer it is started on, for one that runs skyarch itself, such as a Mac
  ([mac.md](mac.md)): the working tree is built where it is, and `cargo xtask deploy --undo` goes back to the packages.
- The VM is the SSH host `skyarch-dev` (an entry in the Windows `~/.ssh/config`: the VM's address,
  user, `StrictHostKeyChecking accept-new`); `SKYARCH_VM` and `SKYARCH_SSH` override host and client.
- The VM starts Hyprland by itself: tty1 logs in automatically and `~/.bash_profile` runs
  `start-hyprland` there. `vmrun` (VMware's command-line tool) starts, resets and snapshots the VM.
- WSL2 can't reach VMware's networks, even with `networkingMode=mirrored`: the VMnet adapters aren't
  mirrored, so that traffic goes to the home router. Windows can, so SSH goes through Windows'
  `ssh.exe` (WSL interop) with the Windows user's key.
- Logs: `journalctl --user -u skyarchd -f` in the VM, over SSH.
- Building inside the VM avoids library version mismatches between WSL2 and Arch.

## Repository layout

```
skyarch/
├── Cargo.toml                 workspace
├── crates/
│   ├── skyarchd/              the daemon: control socket, loop, audit log
│   ├── skyarch/               the command-line tool (`skyarch ask`, `skyarch type`, …)
│   ├── skyarch-tools/         action types and the control protocol; JSON schemas in step 8
│   ├── skyarch-hypr/          Hyprland IPC client: requests and the event stream
│   ├── skyarch-wayland/       capture sessions, virtual keyboard and pointer
│   ├── skyarch-apps/          installed apps from desktop entries; finding one by name or kind
│   └── skyarch-model/         TurnModel trait; OpenAI-compatible chat client
├── xtask/                     cargo xtask: deploy to the VM, run checks
├── packaging/arch/skyarch-git/PKGBUILD
├── config/
│   ├── hypr/skyarch.lua       permission rules and the kill switch bind
│   └── systemd/skyarchd.service
├── docs/
├── .github/workflows/ci.yml
├── LICENSE                    MIT
└── README.md
```

Main crates: `tokio`, `wayland-client` and `wayland-protocols` (*to verify*: which crate version
carries `ext-image-copy-capture-v1`), `xkbcommon`, `serde`, `serde_json`, `schemars`, `clap`, `png`,
`reqwest`, `tracing`. The Hyprland IPC client is our own: two Unix sockets and JSON, small enough that a
dependency would cost more than it saves.

The command-line tool talks to the daemon over a Unix socket in `$XDG_RUNTIME_DIR/skyarch/`, one JSON
message per line, with a protocol version. D-Bus arrives with the shell in M3.

## Steps

Each step ends in something you can run in the VM. Sizes are relative.

| # | Step | Result you can run | Size |
|---|---|---|---|
| 0 | **Environment.** VM, Hyprland, `llama-server` on the host, the `clean` snapshot | Hyprland runs in VMware; `curl` from the VM reaches `llama-server` | S |
| 1 | **Repository.** Workspace, crates, licenses, README, CI (`fmt`, `clippy`, tests on x86_64, `cargo check` for aarch64), `cargo xtask deploy` | CI is green; deploy builds in the VM | S |
| 2 | **Hyprland IPC.** Requests (windows, monitors, active window) and the event stream | `skyarch windows`, `skyarch events` | S |
| 3 | **Hands.** Virtual keyboard with an uploaded keymap (any character, no clipboard); virtual pointer with absolute motion in layout coordinates | `skyarch type "hello world"`, `skyarch key ctrl+l`, `skyarch click 640 400` | M |
| 4 | **Launch and settle.** Find apps from `.desktop` files, launch through Hyprland, wait for the window to appear and take focus | `skyarch launch terminal` returns once the window is ready | S |
| 5 | **Eyes.** A capture session per output keeping the latest frame; check whether Hyprland delivers frames only on damage (an M0 spike) | `skyarch screenshot out.png` returns instantly from the held frame | M |
| 6 | **Daemon, privileges, kill switch.** Everything above moves into `skyarchd` as a systemd user service at `/usr/bin/skyarchd`; the permission rule grants it screen capture; the kill switch bind stops the service; the audit log records each action with its actor | the three checks from the demo | M |
| 7 | **Local grammar.** "open X", "type Y", "press Z", joined with "and" or "then" | demo 1 | S |
| 8 | **Model path.** Observation (downscaled frame plus the window list), `llama-server` with a JSON schema of allowed actions, validate, act, settle, repeat up to a step limit; find out `qwen3-vl`'s coordinate convention for its model profile | demo 2 | M |
| 9 | **Report.** Record the demo; time each stage; write `docs/reports/hello-world.md` | a report with numbers | S |

Steps 2–5 can be prototyped in one binary first and moved into the daemon in step 6.

### Progress

| Step | State | Notes |
|---|---|---|
| 0 | done 2026-12-19 | VM installed by `dev/install-vm.sh`; Hyprland starts on boot; snapshot `clean` |
| 1 | done 2026-12-19 | `cargo xtask ci` green locally; `cargo xtask deploy` builds and tests in the VM in ~16 s |
| 2 | done 2026-12-19 | `skyarch windows`, `skyarch monitors`, `skyarch events` (JSON lines) against Hyprland 0.57.2 |
| 3 | done 2026-12-19 | `skyarch type`, `skyarch key`, `skyarch move`, `skyarch click`; "hello world" typed in 10 ms end to end |
| 4 | done 2026-12-19 | `skyarch apps`, `skyarch launch`: kitty ready in 124 ms, Firefox in 1.4 s (VM, software rendering) |
| 5 | done 2026-12-19 | `skyarch screenshot`, `skyarch watch`, `skyarch launch --settle`: a 3440×1440 frame in 41–51 ms from a new session, PNG in 17 ms; frames come only on damage. Holding the session (instant screenshots) moves with it into the daemon in step 6 |
| 6 | done 2026-12-19 (dev install) | `skyarchd` as a systemd user service with the control socket, held frames, audit log and kill switch; `skyarch status`; the CLI's actions go through it. Installing the package needs `sudo` in the VM (to do) |
| 7 | done 2026-12-19 | `skyarch ask "open a terminal and type hello world"`: 249 ms end to end (launch 150 ms, typing 87 ms); demo 1 works |
| 8 | done 2026-12-19 | `skyarch ask "open firefox, click the search box and type hello world"`: 4.5–4.9 s, 4 of 4 runs; demo 2 works |
| 9 | done 2026-12-19 | docs/reports/hello-world.md |

Findings from step 2 (Hyprland 0.57.2):

- **Dispatchers are Lua expressions** on the request socket: `dispatch hl.dsp.exec_cmd("kitty")`,
  `dispatch hl.dsp.focus({ workspace = 2 })`, `dispatch hl.dsp.window.close()`; an error comes back
  as `error: …` with the Lua message. Anything that puts text into such an expression (step 4's
  launch) must quote it as a Lua string literal, never paste it in.
- **A launched window appears ~120 ms after the request** (`openwindow` then `activewindowv2`), so
  settling on events instead of sleeping pays off from step 4.
- Events write addresses without `0x`, the JSON with it; requests on an unknown command answer
  `unknown request` in plain text. `j/activewindow` answers `{}` when nothing has focus.
- Hyprland exports `HYPRLAND_INSTANCE_SIGNATURE` to the systemd user environment, so the daemon gets
  it; elsewhere (SSH) the instance is found through `hyprland.lock` (process ID, Wayland display).

Findings from step 3:

- **Hyprland matches key bindings by key position, through the `input:kb_*` layout,** not through
  the sending keyboard's keymap (`xkb_state_key_get_one_sym(m_xkbTranslationState, keycode)` in
  `src/keybinds/Manager.cpp`). The first version put keys on positions 13, 14, … of its own keymap,
  so `super+q` reached Hyprland as Super + 4 and `ctrl+l` as Ctrl + 4. Now every keysym goes where
  the configured layout has it (Shift where the layout needs it, as a person types), and keysyms the
  layout lacks go on positions it leaves empty, so no binding can fire there. The layout is compiled
  with the system's libxkbcommon, loaded at run time (`xkbcommon-dl`), from the options Hyprland
  reports over IPC (`j/getoption input:kb_layout` and so on).
- Consequence for policy: agent key combinations trigger compositor bindings exactly as the user's
  would (`super+1` switches workspace). The daemon has to classify combinations against `j/binds`
  (architecture.md, Privileges).
- The virtual pointer's absolute motion lands exactly (`move 100 300` → cursor at 100, 300 on one
  monitor); multi-monitor mapping is still *to verify*.
- `input:kb_file` (a keymap file instead of names) isn't supported yet.

Findings from step 4:

- Apps come from desktop entries in the XDG data directories; a query matches the file ID, name,
  generic name, keywords or categories ("terminal" finds kitty through `TerminalEmulator`,
  "browser" finds Firefox through `WebBrowser`). The window is recognized by class:
  `StartupWMClass`, else the desktop file ID.
- Launching goes through `hl.dsp.exec_cmd` with the command as an escaped Lua string literal, so the
  app is Hyprland's child with Hyprland's environment, not the agent's.
- **"Mapped and focused" is not "visibly ready".** A screenshot right after Firefox's window took
  focus showed only Hyprland's open animation, without Firefox's content. Settling therefore needs a
  second stage on the frames themselves (no damage for a short quiet period), which step 5's
  capture provides.
- `hl.dsp.window.close({ window = "address:0x…" })` closes a specific window.

Findings from step 5:

- Hyprland 0.57.2 offers `ext_image_copy_capture_manager_v1` and
  `ext_output_image_capture_source_manager_v1` (crate `wayland-protocols` 0.32.13, feature
  `staging`). Frames are copied into a memfd buffer the client allocates and read back with
  `pread`, so capture needs no `mmap` and no new `unsafe`.
- **Frames come only on damage.** After the first frame (which Hyprland renders at once), a
  requested frame is delivered at the output's next render, so a still screen sends nothing:
  `skyarch watch` on an idle desktop reports one frame in three seconds. Waiting for "no frame for
  N ms" is therefore a real stillness test, not polling.
- Hyprland reports every frame as fully damaged (a TODO in its `ImageCopyCapture.cpp`), so the
  changed rectangle is computed by comparing pixels with the previous frame
  (`Frame::changed_since`, a few milliseconds at 3440×1440). Typing showed up as 137×20 at the
  prompt.
- **Blinking text cursors are damage.** kitty's caret changes a 2×20 rectangle every 500 ms, so a
  quiet period must be shorter than half a blink (300 ms is used), or the settle test must learn to
  ignore a caret that flips between two states. Firefox: focused 0.66 s after launch, still at
  2.6 s; kitty: focused at 129 ms, still at 0.8 s.
- In the VM the pointer is drawn into every frame (software cursor), with or without
  `paint_cursors`; Hyprland hides it while keys are pressed. `paint_cursors` needs checking on real
  hardware with a hardware cursor.
- A capture session from a fresh connection costs ~45 ms before the first frame. The daemon keeps
  one session per output open and always holds the latest frame.

Findings from step 6:

- **The agent's key presses are kept from compositor bindings by Hyprland itself**:
  `hl.device({ name = "hl-virtual-keyboard-skyarchd", keybinds = false })`. Hyprland names a virtual
  keyboard after the executable that made it (`misc:name_vk_after_proc`, on by default). `super+3`
  from the daemon no longer switches workspace; it reaches kitty as a key (which kitty prints as
  `;9u`). This replaces the plan to classify combinations against `j/binds` (architecture.md,
  Privileges).
- Permission rules: `hl.permission(path, "screencopy", "allow")` matches the executable path as a
  regular expression (`skyarch.lua` escapes it) and is read only when Hyprland starts. With
  `ecosystem.enforce_permissions`, grim is held pending (it timed out after 15 s with nothing); the
  daemon captures without a prompt.
- **In the VM the prompt itself can't appear**: `hyprland-dialog` allocates its buffers through GBM
  and hits the same vmwgfx dmabuf rejection as kitty did (`invalid arguments for wl_surface.attach`),
  with or without `LIBGL_ALWAYS_SOFTWARE`. Hyprland then keeps the request pending forever. The
  prompt needs checking on real hardware.
- **A config error turned enforcement off**: the first deploy deleted the module while Hyprland
  watched it, the reload failed, and `enforce_permissions` read false until the next good reload
  (grim captured freely meanwhile). The deploy now installs the module to
  `~/.local/share/skyarch/hypr/` with one rename. See architecture.md, Privileges.
- The kill switch stops the service mid-request. With 5 ms between characters, a 600-character text
  stopped after 180 and 378 characters in two runs; the client reports that the daemon closed the
  connection, and the service stays stopped until started again. The audit log writes `begin`
  before acting, so the cut-off request is on record without an `end`. The bind is registered
  (`BackSpace`, modmask 68); pressing it on the physical keyboard is still to do.
- Hyprland's `start-hyprland` activates `graphical-session.target`, so the unit is wanted by it and
  came up after a reboot within a second of the session.
- From the held frame, `skyarch screenshot` takes 15–16 ms (PNG encoding; the frame is already
  there), against ~45 ms plus encoding for a fresh capture session. "hello world" types in about
  60 ms with the key delay; 16 characters took 89 ms.
- Development install, no `sudo`: the unit in `~/.config/systemd/user/` with a drop-in pointing
  `ExecStart` at the cargo build, and `hyprland.lua` loading the module with
  `setup({ daemon = ".../skyarchd", shell = ".../skyarch-shell" })`. `cargo xtask deploy` now brings the
  whole unit, with the cargo build's paths, and restarts the running daemon; the drop-in is only needed for
  the environment.

Findings from step 7:

- The grammar (in `skyarch-tools`) splits a request at `,`, `;`, `and` or `then` only where a verb
  follows, so "type salt and pepper" types all three words; quotes keep anything together and typed
  text keeps its case. A click on something named ("click the search box") is left to the model.
- An `ask` is audited as the person's request (actor `cli`, the text as its length only, since it
  may hold text to type), and each planned action on its own with actor `agent` and the request as
  `parent`.
- Typing right after the launch reaches the new terminal: kitty's window has focus when `launch`
  returns, and its terminal buffers input until the shell is ready.

Findings from step 8:

- **Qwen3-VL gives positions in thousandths** of the image, whatever its size: on a 1280×536
  screenshot it answered x=650, y=320 for Firefox's search box, which is its middle. The model
  profile (`skyarch-model::Profile`) holds this per model; others default to pixels until measured.
- **Plan with the grammar, ground with the model.** The grammar plans what it understands and hands
  each other clause to the model as a goal of its own, so for demo 2 the model answers one question
  ("where is the search box?") instead of planning three steps.
- **The 2B model never ends a goal by itself.** Asked to set `finishes_goal`, it clicked the right spot
  four times running, never setting it or answering `done`. A goal from a one-action clause ("click
  …") now ends with that action; the model only says where. Longer goals still need the model to
  stop, and will need a larger model or a check of their own.
- Per run (4 runs, 4.5–4.9 s): launch 0.6 s; settle 0.94–0.98 s (Firefox drawing its new tab);
  scale and encode 11–12 ms (1280×536 PNG, 70–93 KB); model 2.86–2.92 s for 1244–1256 prompt tokens;
  click 1 ms; typing 59 ms. The model's time is almost all prompt processing of the fresh image.
- The schema bounds positions to 0–1000 and lists the actions as `anyOf` objects; llama-server
  enforces it, so every reply parsed.
- Firefox moves text typed into the new-tab search box to the address bar (as for a person).
  "open firefox" while Firefox runs opens another window.
- The model client is blocking HTTP (`ureq`, no TLS: the server is on the local network); the model
  is the first one the server lists unless `SKYARCH_MODEL` names one. The development drop-in sets
  `SKYARCH_MODEL_URL=http://192.168.182.1:8080`.

## The kill switch combination

It must exist on both PC and Mac keyboards (see architecture.md, Platforms). **Escape is out:** the
13-inch M1 and M2 MacBook Pros have a Touch Bar instead of a physical Escape key. The proposal is
**Super + Ctrl + Backspace**, which echoes the old Ctrl + Alt + Backspace that killed the X server.

`skyarch.lua` binds it to `systemctl --user stop skyarchd.service`: Hyprland runs it, so it works
however busy or stuck the daemon is, and a stopped service is not a failure, so systemd doesn't
restart it. The agent can't press it: its keyboard has no bindings, and the daemon refuses the
combination besides.

## Exit criteria

- [ ] Both demo commands work in the VM from the `clean` snapshot, using only the installed package.
      (Done; demo 2's first run failed silently on a restored Firefox session: see the report.)
- [x] Demo 1 takes under one second from request to "hello world" fully typed (target; measured).
- [x] Demo 2's time per step is recorded: capture, encode, model, act, settle.
- [ ] The kill switch stops typing mid-request. (Its command does; the physical press is to do.)
- [ ] `grim` gets Hyprland's permission prompt; the daemon never does. (grim is held; the prompt
      can't draw in the VM.)
- [x] The daemon spawns no child processes for capture or input.
- [x] Every audit record has an actor; every perceived window and frame has a source.
- [ ] CI is green on x86_64, and the aarch64 check passes. (Locally; GitHub after the push.)
- [x] `docs/reports/hello-world.md` lists what worked, what didn't and the numbers, and
      architecture.md is updated wherever the hello world proved it wrong.

## To verify along the way

- Hyprland 0.57 in VMware: multi-monitor with `vmwgfx`.
- `llama-server` (Vulkan build) for Windows on your AMD GPU: tokens per second and time to first token.
- ~~The `wayland-protocols` crate version with `ext-image-copy-capture-v1`~~: 0.32.13 with
  `staging` (step 5 findings).
- `paint_cursors` with a hardware cursor (the VM draws a software cursor into every frame).
- Hyprland's permission prompt on real hardware (in the VM `hyprland-dialog` can't draw).
- The kill switch pressed on the physical keyboard (the bind is registered; only `systemctl --user
  stop` was run).
- How Hyprland's Lua config loads a separate file (for `config/hypr/skyarch.lua`).
- ~~Whether virtual keyboard input triggers Hyprland key bindings~~: it does, by key position
  through the `input:kb_*` layout (step 3 findings).

## After the hello world

The rest of M0 continues from here: the remaining spikes (wake word, shell toolkit prototypes),
the packages, and the Opensky baseline. Done since: AT-SPI coverage,
and the agent checking its work instead of taking the model's word, which fixes demo 2's silent
failure (docs/reports/at-spi.md); model timings, after which the model picks controls from a numbered
list and the model server runs with `-c 16384` (docs/reports/model-timing.md); the Lua dialect:
Luau (docs/reports/lua-sandbox.md); Flatpak sandboxing, which holds, and the agent now reads
sandboxed apps' trees (docs/reports/flatpak.md); one AppStream catalog for Arch and Flathub, and
Flatpak install plans (docs/reports/appstream.md).
