# Model timing: how to show the model the screen

2026-12-20. The M0 spike on time to first action: full frame vs the focused window vs numbered
controls; schema-constrained replies vs tool calls; prompt caching with an image prefix. And what
the agent does with the answers.

Setup: `llama-server` build 13519 (Vulkan) on the Windows host's Radeon RX 9070 XT, serving
`ggml-org/Qwen3-VL-2B-Instruct-GGUF` (Q8_0, with its Q8_0 vision projector). Client in the dev VM.
The spike is `crates/skyarch-model/examples/timing.rs`.

## First: the server was running at a tenth of its speed

Every model turn in the hello world took about 3 s. The server's own timings said why: it generated
**14 tokens/s** and processed prompts at about 1,200 tokens/s. `llama-bench` on the same GPU and model
file does 7,870 tokens/s and **189 tokens/s**.

The cause was the context size. Without `-c`, `llama-server` takes the model's: 262,144 tokens for
Qwen3-VL. That KV cache doesn't fit in video memory next to everything else, and the process had
6 GB in system RAM. With `-c 16384` (nothing else changed) it generates 131 tokens/s, and the
hello world's turn (1,156 prompt tokens, 18 reply tokens) takes **0.82 s instead of 2.35 s**.

**Recommendation:** run the model server with `-c 16384`. Every number below is from a server
started that way.

## Method

Four scenes, captured in the VM with `skyarch screenshot`, `skyarch a11y --json` (new: the focused
window's controls with screen positions) and `hyprctl -j activewindow`:

| Scene | Seven goals |
|---|---|
| Firefox, new tab, full screen | click the search box; click the reload button |
| Firefox, google.com | click the search box; click the Gmail link |
| GNOME Calculator tiled next to Firefox, focused | click the 7 button; click the equals button |
| GNOME Text Editor, full screen | click the main menu button |

Each goal ran 3 times per variant at temperature 0 with the prompt cache off. An answer is right
when it lands inside the target. Targets are rectangles from the accessibility tree, except for
GTK 4, whose positions are off by 7–12 pixels (measured on the screenshot instead; see below).

Variants: `full:N` the whole screen scaled to fit N×N, answering a position in thousandths;
`window:N` only the focused window; `controls` no image, the focused window's controls as a numbered
list (`[11] button "Reload"`), answering a number; `both:N` the screenshot and the list, answering a
number; `tools:N` as `full:N` but answering with a tool call.

## Results

With the server as it ran for the hello world (`--image-min-tokens 1024`, which scales every image
up to at least 1,024 tokens), plus `-c 16384`:

| Variant | Right | Turn (median) | Prompt tokens | Prompt | Reply |
|---|---|---|---|---|---|
| full:1280 (as the hello world's agent) | 15/21 | 822 ms | 1156 | 634 ms | 155 ms |
| full:1920 | 9/21 | 958 ms | 1606 | 740 ms | 145 ms |
| full:896 | 12/21 | 670 ms | 1156 | 478 ms | 149 ms |
| full:640 | 6/21 | 709 ms | 1156 | 527 ms | 158 ms |
| window:1280 | 15/21 | 768 ms | 1159 | 597 ms | 139 ms |
| window:896 | 12/21 | 732 ms | 1159 | 546 ms | 149 ms |
| tools:1280 | 18/21 | 583 ms | 1337 | 384 ms | 169 ms |
| **controls** | **21/21** | **257 ms** | 498 | 96 ms | 140 ms |
| both:1280 | 21/21 | 826 ms | 1556 | 643 ms | 127 ms |
| both:896 | 21/21 | 798 ms | 1556 | 631 ms | 121 ms |

Without `--image-min-tokens` (smaller images cost fewer tokens):

| Variant | Right | Turn (median) | Prompt tokens |
|---|---|---|---|
| full:1920 | 9/21 | 873 ms | 1606 |
| full:1280 | 6/21 | 558 ms | 786 |
| full:896 | 9/21 | 356 ms | 442 |
| full:640 | 9/21 | 287 ms | 266 |
| window:1280 | 12/21 | 473 ms | 749 |
| window:896 | 12/21 | 346 ms | 445 |
| tools:1280 | 9/21 | 392 ms | 967 |
| both:896 | 21/21 | 351 ms | 842 |
| both:640 | 21/21 | 305 ms | 666 |

What the positions got wrong, per goal (3 runs each, first table):

| Goal | full:1280 | window:1280 | tools:1280 | controls |
|---|---|---|---|---|
| Firefox: the search box | 3 | 3 | 3 | 3 |
| Firefox: the reload button (36×40) | 0 | 0 | 3 | 3 |
| Google: the search box | 3 | 3 | 3 | 3 |
| Google: the Gmail link (34×24) | 3 | 3 | 3 | 3 |
| Calculator: 7 | 3 | 3 | 3 | 3 |
| Calculator: = | 3 | 3 | 3 | 3 |
| Text Editor: the main menu button (34×34) | 0 | 0 | 0 | 3 |

Findings:

- **The list of controls is right every time, and three times as fast.** 21 of 21 in 257 ms, against
  15 of 21 in 822 ms for a position on the screenshot. Picking a name from a list is an easier task
  for a 2B model than pointing at a 34-pixel button on a 3440-pixel screen. Adding the screenshot to
  the list keeps 21 of 21 and costs what the image costs.
- **Firefox's toolbar buttons can't take keyboard focus,** so a list of focusable controls misses
  them (18 of 21, the reload button never found). The list now also takes controls by role (button,
  link, menu item, combo box, ...).
- **Positions need pixels.** Without the token minimum, images get cheap and positions get worse
  (full:1280 from 15 to 6 of 21). More is not better either: full:1920 (1,606 tokens) is worse than
  full:1280 scaled to 1,156. Small targets fail first. Cropping to the focused window matches the full
  screen at the same scale.
- **Offered both, the model always answers a position.** With a schema that accepts a control number
  or a position, it answered a position 42 times in 42 (3 and 6 of 21 right). So the agent chooses
  the mode, not the model: a list when the focused window has an accessibility tree, a position when
  it doesn't.
- **Tool calls vs schema:** tool calls placed positions a little better here (18 vs 15 of 21, the
  reload button), at 180 more prompt tokens for the tool template; without the token minimum both
  were poor (9 vs 6). Seven goals are too few to call it. The agent keeps the schema: one call that
  covers every action, with bounds the server enforces.
- **The image prefix is cached.** With the image before the text, a repeat of the same request
  costs 1 prompt token (244 ms instead of 871), and the same image with another goal 21 tokens
  (279 ms). So the screenshot can be sent while the user is still speaking, and only the words wait
  for them. The agent's requests now put the image first, as the spike did throughout.

Not measured: larger Qwen3-VL models (4B, 8B) for positions in windows without a tree. The host's
system disk has 21 GB free, and a download that size is the user's call.

## 4B against 2B

2026-12-20. Qwen3-VL-4B-Instruct at Q8_0 (Qwen's own GGUF build, 4.0 GB plus a 0.4 GB vision
encoder), against the 2B at Q8_0: the same fixtures, server flags (`-c 16384 -ngl 99
--image-min-tokens 1024`), spike build and GPU, three runs of the 7 tasks each.

| Variant | 2B right | 4B right | 2B median | 4B median |
|---|---|---|---|---|
| controls | 21/21 | 21/21 | 315 ms | 450 ms |
| full:1280 | 15/21 | 18/21 | 902 ms | 847 ms |
| both:1280 | 21/21 | 21/21 | 853 ms | 1024 ms |
| tools:1280 | 18/21 | 18/21 | 791 ms | 884 ms |

- **With the numbered controls, the 4B adds nothing.** Both models are always right, and the 4B takes
  135 ms more per turn.
- **From the screenshot alone, the 4B is better at the same speed.** It finds the reload button,
  which the 2B missed in every run. Both still miss the text editor's main menu button: the 4B
  answered (58, 39), the 2B (0, 0). Prompt processing dominates with an image, so the bigger model
  costs no extra time there.
- **The 4B ignores the tool format** in the case it gets wrong: it explained in prose where the main
  menu button usually is instead of calling the tool (3 of 21 replies invalid). Schema-constrained
  replies, which the agent uses, can't fail that way.

So the 2B stays the default for windows with an accessibility tree. The 4B is worth having for the
screenshot-only path (kitty, games, anything with no tree), if both models fit in memory together.
Seven tasks is a small sample: the task suite in M2 should settle it, with the 8B too.

## Qwen4-35B-A3B on 16 GB of VRAM

2026-12-20. Qwen4-35B-A3B (a mixture of experts: 35B parameters, 3B active per token, 256 experts
per layer), ggml-org's Q4_K_M build: 33 GB on disk, of which a 20B-parameter n-gram table at IQ4_NL
stays on disk (`--lazy-mode auto`), so about 21 GB is loaded. The host: Radeon RX 9070 XT (16 GB),
Ryzen 5 5600 (6 cores), 32 GB of DDR4-3600, llama.cpp build 13519 (Vulkan). `--fit` keeps the
experts of layers 0–20 on the GPU and those of layers 21–40 in RAM.

Tuning, each row changing one thing from the best so far (controls and full:1280, one run of the 7
tasks each; generation from a 300-token reply):

| Setting | Generation | controls | full:1280 | Kept |
|---|---|---|---|---|
| `--fit`, `-fa on -ctk q8_0 -ctv q8_0 -b 2048 -ub 2048 -t 6` | 20.4 tok/s | 3077 ms | 4137 ms | |
| + `--load-mode none` (no memory-mapping) | 34.0 tok/s | 1475 ms | 2567 ms | yes |
| all experts in RAM, 6 GB GPU cache for them (`-cmoe --moe-cache-mib`) | 26.7 tok/s | 13214 ms | 15384 ms | no; 8 GB and the automatic 10 GB fail to allocate |
| `-ub 1024` | 35.1 tok/s | 1463 ms | 2771 ms | no |
| `-ub 512` | 35.8 tok/s | 1394 ms | 3268 ms | no |
| `--no-op-offload` (CPU computes its experts for prompts) | 35.5 tok/s | 1974 ms | 4250 ms | no |
| `--fit-target 256` (one more expert layer on the GPU) | 37.2 tok/s | 1405 ms | 4494 ms | no |
| `-t 5` | 33.9 tok/s | 1413 ms | 2546 ms | no (same) |
| MTP drafting, 3 / 2 / 1 tokens (40–44% accepted) | 29.2 / 23.5 / 35.0 tok/s | 1681–1752 ms | 2840–2939 ms | no |
| `--image-min-tokens 512` (801 image tokens, not 1171) | 33.9 tok/s | 1479 ms | 2377 ms | possible; same accuracy on 7 tasks |
| `--no-mmproj-offload` (vision encoder on the CPU) | 36.2 tok/s | 1392 ms | 20143 ms | no |

Prompts are what cost: for each prompt the GPU fetches the experts kept in RAM (about 8.6 GB over
PCIe), whatever the prompt's length, so a 550-token list takes about 1 s and a screenshot about
1.9 s. Memory-mapping made it worse by paging experts in from disk. Generation (34 tok/s) matters
less: replies are about 20 tokens.

With the best settings, three runs of the 7 tasks, against the smaller models:

| Variant | 2B | 4B | Qwen4-35B-A3B | 2B median | 4B median | 35B-A3B median |
|---|---|---|---|---|---|---|
| controls | 21/21 | 21/21 | 21/21 | 315 ms | 450 ms | 1351 ms |
| full:1280 | 15/21 | 18/21 | 18/21 | 902 ms | 847 ms | 2560 ms |
| both:1280 | 21/21 | 21/21 | 21/21 | 853 ms | 1024 ms | 2569 ms |
| tools:1280 | 18/21 | 18/21 | 18/21 | 791 ms | 884 ms | 4179 ms |

On these tasks the 35B-A3B is no more accurate than the 4B and three times slower, because half its
experts don't fit on this GPU. Its screenshot misses are the same as the 4B's (the text editor's
main menu button, which every model misses). A first run scored its tool calls 9/21: the spike capped replies at 60 tokens,
which cut off the XML tool calls that Qwen 3.5-family templates write. With 200 tokens they are all
valid, 18/21, but its replies take 2.2 s.

### Qwen4 with thinking

Every model but the 8B misses the same task: "click the main menu button" in GNOME Text Editor,
whose target is the ☰ button at the far right of the header bar. The others click the "Open ▾"
dropdown at the far left (the 4B, asked for a tool call, wrote that "the 'Open' button with a
dropdown arrow is likely the main menu button"). So the task tests a GNOME convention, not
eyesight, and the runs are at temperature 0: 21/21 against 18/21 is one task out of seven.

Qwen4 thinks by default, and the runs above had thinking off. With `--reasoning on
--reasoning-effort low` (one run of the 7 tasks, `TIMING_MAX_TOKENS=1024`):

| Qwen4-35B-A3B | full:1280 | median | controls | median |
|---|---|---|---|---|
| thinking off | 6/7 | 2.6 s | 7/7 | 1.35 s |
| thinking, low effort | 5/7 | 9.6 s (7.9–23.7 s) | 7/7 | 2.1 s (1.9–10.5 s) |

Thinking found the main menu button (159 tokens), but lost the reload button and the Gmail link,
which it found without thinking, and it thought for 80–555 tokens a step: 23 s for a calculator
button. (Prompts also took 4.1 s instead of 1.9 s in this run, probably because a download was
writing to the drive that the model's n-gram table is read from.) Not for every step; perhaps for a
step where the cheap answer failed its check.

## Seven models side by side

2026-12-20. All on the host's Radeon RX 9070 XT (16 GB) through llama.cpp build 13519 (Vulkan), the
same fixtures, prompts and `--image-min-tokens 1024`, three runs of the 7 tasks each (at
temperature 0, so a model gets a task right three times or not at all). Thinking off where the model
has it. Models that fit in VRAM run fully on the GPU (`-ngl 99 -c 16384`); the two 35B-A3B models use
the tuned settings above (`--load-mode none -fa on -ctk q8_0 -ctv q8_0 -b 2048 -ub 2048 -t 6`,
experts of about half the layers in RAM).

| Model | Build | controls | full:1280 | both:1280 | tools:1280 | controls median | full median |
|---|---|---|---|---|---|---|---|
| Qwen3-VL-2B-Instruct | ggml-org Q8_0 | 21/21 | 15/21 | 21/21 | 18/21 | 315 ms | 902 ms |
| Qwen3-VL-4B-Instruct | Qwen Q8_0 | 21/21 | 18/21 | 21/21 | 18/21 | 450 ms | 847 ms |
| Qwen3-VL-8B-Instruct | Qwen Q8_0 | 21/21 | **21/21** | 21/21 | **21/21** | 545 ms | 1140 ms |
| Holo3.1-4B | mradermacher Q8_0 | 21/21 | 18/21 | 21/21 | 18/21 | 436 ms | 719 ms |
| Holo3.1-9B | mradermacher Q8_0 | 21/21 | 18/21 | 21/21 | 18/21 | 624 ms | 1000 ms |
| Qwen4-35B-A3B | ggml-org Q4_K_M | 21/21 | 18/21 | 21/21 | 18/21 | 1351 ms | 2560 ms |
| Holo3.1-35B-A3B | H Company Q4_K_M | 21/21 | **21/21** | 21/21 | 18/21 | 1333 ms | 4312 ms |

(Tool calls of the Qwen 3.5-family models, Holo and Qwen4, measured with the 200-token cap.)

- **With the numbered controls, every model is always right.** The 2B is the fastest, so it stays the
  default where there is an accessibility tree.
- **From the screenshot alone, two models never miss: Qwen3-VL-8B and Holo3.1-35B-A3B.** The rest miss
  one task, the same one (the GNOME main menu button, above). The 8B takes 1.1 s; Holo-35B 4.3 s,
  because half its experts don't fit in 16 GB and its F16 vision encoder takes more room.
- **Holo3.1's computer-use training shows in its 4B** (the fastest screenshot answers, 719 ms, with the
  4B's accuracy) but not in its 9B, which is slower and no more accurate on these tasks.
- Seven tasks separate the models by one task at most. The M2 task suite has to decide between the
  8B and the others for the screenshot path; on this evidence it is the 8B (9.5 GB of VRAM, with the
  2B's 2.2 GB beside it).

## What the agent does now

When the focused window has an accessibility tree, the agent reads its controls after the screen
settles and sends them as a numbered list with the screenshot. A click is then a control number, and
the agent clicks the control's middle. The history names the control (`clicked button "Reload"`),
since numbers change between turns. Windows without a tree (kitty) get the position schema as before.

| Run (tuned server) | Result | Time |
|---|---|---|
| Demo 2, 6 runs | 6/6, check passed | 3.3–4.9 s (was 6.0–6.8 s) |
| "open firefox and click the reload button" | right button | 4.2 s |
| "open text editor and click the main menu button" (failed every time from pixels) | menu opened, 2 of 2 | 4.3–6.1 s |

Demo 2, one turn: launch 0.65 s, settle 0.9–1.7 s, read 40 controls from 110 nodes 0.26–0.72 s, model
1.0 s (1,643 prompt tokens: the image at its 1,024-token minimum, plus the list). When the screenshot
is identical to one the server has seen, the image comes from its cache and the turn takes 0.35 s.

Next, by size of the win: waiting for the screen to settle is now the largest part; the screenshot
costs about 0.6 s of each turn and the list alone was just as right; reading the tree costs
0.3–0.7 s and could be kept current from events instead.

What the settle waits for, from the changes it now logs (two runs of demo 2, after launching
Firefox):

| From | To | What changes | Where |
|---|---|---|---|
| 70–170 ms | 560–600 ms | the whole window, its size growing from 3218×1328 to 3414×1410 | the window opening, and Firefox painting it |
| 630 ms | | 852×52 at 1294,446 | the page's search box appears |
| 700 ms | 950–1250 ms | small rectangles, then 1261×540 | icons and shortcut tiles load |

Then 300 ms of quiet. The first 0.6 s looked like Hyprland's window-open animation, but it isn't
what the agent waits for. With the animations cut to 150 ms (2026-12-20), whole-window changes still
ran to 600 ms, and the wait was unchanged: 1.16–1.27 s after launching Firefox (1.20–1.65 s before),
and 1.12–1.21 s from launching GNOME Calculator to a still screen (1.11–1.32 s with the stock 410 ms
pop-in). The time is the apps painting their first frames, which the agent does need to see, so
skyarch keeps the user's animations.

## GTK 4 positions

GTK 4's controls are where the tree says, shifted: by exactly 12 pixels right and down in the tiled
calculator (sizes exact), by about 6 in the full-screen text editor. Firefox's are exact. A click at
the middle of a control still lands on it for buttons this size, but not for small ones.

It isn't the window: the window node's rectangle matches Hyprland's geometry exactly. Following the
calculator's 7 button up the tree, the error enters at one level: inside the keypad's `tab panel`
(at 2234,1170, 676×236), its child has the same size but sits at 2246,1182, 12 pixels further right
and down, past its parent's edge. That looks like GTK 4 counting a margin twice when it reports
positions; to report upstream with a minimal example, not to correct for in skyarch.

Read in GTK 4.24.2's source on 2026-12-22, there are two faults. A stack's page (`tab panel`) gives its child's bounds as its own,
and the child is then added again (`gtk_stack_page_accessible_get_bounds`): the 12 pixels here. And
`gtk_widget_accessible_get_bounds` gives a widget's place from its parent's content, inside the parent's border and padding, while
`gtk_at_spi_translate_coordinates_from_accessible` adds these places up as if they were from the parent's edge: every border and
padding on the way is missing, which makes controls appear too far left and up.
