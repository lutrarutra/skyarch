# Platform tuning for local models

Status: draft, 2026-12-20. Companion to [architecture.md](architecture.md) and
[reports/model-timing.md](reports/model-timing.md).

skyarch ships a whole system, so it can tune the layers under `llama-server` that an app can't:
kernel parameters, sysfs, cgroups, systemd units, build flags, and the daemon telling the hardware a
turn is coming. None of this means writing kernel code. Inference time is spent in GPU shaders and in
llama.cpp's own CPU loops, not in kernel paths.

The workload this is written for, from the M0 timing spike: a 2–4B vision model, fully offloaded to
the GPU through Vulkan, in short bursts (0.3–1 s a turn), with most of the time spent processing the
prompt, and the GPU idle between turns.

Nothing below is measured yet. Every item is *to verify* on bare metal before it becomes a default.

## Worth doing, roughly by payoff

### 1. GPU clocks at the start of a turn

Between turns the GPU drops to low clocks, so each short turn may start slow while the clocks ramp
back up. This is likely the biggest win of the list.

- **Desktops:** an AMD GPU can be pinned to its compute power profile through sysfs
  (`pp_power_profile_mode`, `power_dpm_force_performance_level`). A udev rule gives the daemon's group
  write access to those files, so no root helper is needed.
- **Laptops:** the daemon holds the performance profile through power-profiles-daemon's D-Bus API
  (`HoldProfile`) for the length of a turn and releases it after. Native D-Bus, and no battery drain
  while idle.
- **When:** start the boost on the wake word or push-to-talk, not when the request is sent. Pre-sending
  the screenshot while the user speaks already warms the GPU a little.
- **Measure:** the timing spike (`crates/skyarch-model/examples/timing.rs`) with the default power
  setting against the compute profile.

### 2. Kernel parameters for shared-memory GPUs

On AMD APUs and Intel integrated graphics, the GPU can by default use only part of system
RAM, so larger models spill or fail to load. The limits are kernel parameters (`amdgpu.gttsize`,
`ttm.pages_limit`). The installer can size them to the machine's RAM, so users never have to learn
they exist.

Asahi Macs differ: there Mesa's Vulkan driver sets the limit, at 75 % of the RAM by its source (on an
M1 Pro with 16 GB it offered 7.7 GB, half; Mesa 26.3.3, 2026-12-25), and the environment
variable `HK_SYSMEM` (bytes) changes it. It would go in `skyarch-llama.service`, not on the kernel's command
line.

### 3. Keep the model resident under memory pressure

Model weights mapped from disk are clean pages: when memory runs short (Chromium is the usual cause),
the kernel evicts them first and the next turn stalls reading them back. Two settings on the
`llama-server` systemd unit, no code:

- `MemoryMin=` at about the model's size protects it from reclaim.
- `ManagedOOMPreference=avoid` keeps systemd-oomd from killing it first.

This matters most on CPU-only machines, shared-memory GPUs, and for whisper on the CPU. With
everything in a discrete GPU's memory it matters less.

### 4. Protect the model's video memory

The 262k-context slowdown in the timing report happened because the model's buffers didn't fit in
video memory and spilled into system RAM. On an 8 GB card, the browser and the compositor can push
the model out the same way.

- Linux 6.14 added a cgroup controller for device memory (`dmem`), built for exactly this. *To verify:*
  whether `amdgpu` supports it yet.
- Until then, the daemon picks the context size from the free video memory it can see, rather than
  using a fixed `-c`.

### 5. Package llama.cpp the way a distro should

- **CPU variants:** a package can't target "this machine's CPU". llama.cpp can build every CPU variant
  (AVX2, AVX-512, ...) and pick one at runtime (`GGML_BACKEND_DL` with `GGML_CPU_ALL_VARIANTS`). That's
  the right build for machines without a usable GPU.
- **Mesa:** on RDNA3/4, prompt processing in llama.cpp's Vulkan backend depends on Mesa's
  matrix-multiply support (`VK_KHR_cooperative_matrix`). Arch ships new Mesa quickly, which helps; a
  stale Mesa is a performance bug.
- **Shader cache:** give the `llama-server` unit a persistent cache folder (`CacheDirectory=`) so
  compiled shaders survive restarts and each start doesn't recompile them.

### 6. GPU priority for the model

Vulkan lets a program ask for a high-priority queue (`VK_KHR_global_priority`), so a turn isn't stuck
behind the browser drawing. llama.cpp's Vulkan backend doesn't ask for one today, and on AMD a
high-priority queue needs `CAP_SYS_NICE`. Per the architecture's principles, this would be a
contribution to llama.cpp, not a patch skyarch carries. Measure the gain first.

## Little or no gain for this workload

| Idea | Why not (now) |
|---|---|
| Custom kernels (zen, CachyOS, other schedulers, `-O3` builds) | No measurable effect on GPU inference |
| sched_ext CPU schedulers (e.g. `scx_lavd`) | May keep the audio path (wake word, whisper) from stuttering; doesn't make the model faster |
| Huge pages | A few percent for CPU-only inference, nothing with full GPU offload |
| NPUs (AMD XDNA, Intel) | llama.cpp barely supports them. Later candidates for the wake word or speech-to-text through ONNX Runtime, with a CPU fallback |
| Kernel modules or kernel bypass for inference | The time isn't spent in the kernel |

## Caveats

- **Not testable in the current setup.** During development `llama-server` runs on the Windows host and
  the VM has no real GPU. These items need bare-metal Arch on the RX 9070 XT, for example a second boot
  entry.
- **The model isn't the largest cost.** Per the timing report, the model takes about 1.0 s of a
  3.3–4.9 s turn; waiting for the screen to settle and reading the accessibility tree cost more.
  Items 1–3 are cheap and worth doing, but they won't move the total as much as those.

## Order of work

1. Measure item 1 (power profile) with the timing spike on bare metal.
2. Add items 3 and 5 (systemd unit settings, build flags, cache folder) when `llama-server` is
   packaged; they cost nothing.
3. Item 2 in the installer, once a shared-memory machine is in the test set.
4. Items 4 and 6 after M2's task suite gives numbers to compare against.
