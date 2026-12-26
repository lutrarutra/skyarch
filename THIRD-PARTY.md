# Parts by others

skyarch's own code is under the [MIT license](LICENSE), and `crates/skyarch-pkgd` under [GPL-3.0-only](crates/skyarch-pkgd/LICENSE). What follows
was made by others and keeps its own license. Checked at the sources on 2026-12-26.

A license for a file is not a permission to use a trademark. The names and logos below belong to their owners. skyarch shows them only to say
which program is meant, and is not affiliated with, or endorsed by, any of them.

## In this repository

| What | Where | From | License |
|---|---|---|---|
| Icons | `crates/skyarch-ui/data/icons/scalable/actions/lucide-*` | [Lucide](https://github.com/lucide-icons/lucide), some from Feather; rewritten in GTK's format | ISC and MIT: [notice](crates/skyarch-ui/data/icons/LICENSE-lucide) |
| Wayland protocols | `crates/skyarch-wayland/protocols` | [hyprland-protocols](https://github.com/hyprwm/hyprland-protocols) | BSD-3-Clause, in each file |
| Patches for Hyprland | `packaging/arch/hyprland-skyarch` | they change parts of [Hyprland](https://github.com/hyprwm/Hyprland/blob/v0.57.2/LICENSE) | BSD-3-Clause, below |
| Recipes for Hyprland, ggml, llama.cpp | `packaging/arch` | made from Arch's ([Hyprland](https://gitlab.archlinux.org/archlinux/packaging/packages/hyprland), [ggml](https://gitlab.archlinux.org/archlinux/packaging/packages/ggml), [llama-cpp](https://gitlab.archlinux.org/archlinux/packaging/packages/llama-cpp)) | 0BSD, Arch Linux Contributors |
| Positions of the stars | `crates/skyarch-sky/data/stars.txt` | [Yale Bright Star Catalogue](https://cdsarc.cds.unistra.fr/viz-bin/cat/V/50), 5th edition (Hoffleit & Warren 1991) | facts; the catalogue states no license |
| How the Mac image is put together, and its lines for `fstab`, mkinitcpio and GRUB | `dev/release/mac-image.sh` | after [asahi-alarm's builder](https://github.com/asahi-alarm/asahi-alarm-builder) | MIT, The Asahi Linux Contributors |
| Address and key of Flathub | `crates/skyarch-flatpak/data/flathub.flatpakrepo` | [Flathub](https://flathub.org) | its public file; no license stated |

### Logos of the agents

In `crates/skyarch-ui/data/icons/scalable/apps`. They are trademarks of their owners. skyarch shows them only to say which product is meant.
It is an independent project, not affiliated with these owners and not endorsed by them. If an owner asks for it, skyarch takes the logo out.

| Logo | Owner | Where the file is from | What the owner says about its use |
|---|---|---|---|
| Claude Code | Anthropic | [LobeHub's icons](https://github.com/lobehub/lobe-icons), MIT for the file, not for the trademark: [notice](crates/skyarch-ui/data/icons/LICENSE-lobehub) | its [guidelines](https://www.anthropic.com/legal/trademark-guidelines) ask for approval beforehand. skyarch hasn't got one |
| Codex | OpenAI | LobeHub's icons, as above, without the white tile behind it | its [brand page](https://openai.com/brand/) asks for approval, and for marks that aren't altered. skyarch hasn't got an approval |
| Antigravity | Google | the maker's [press kit](https://antigravity.google/press): [notice](crates/skyarch-ui/data/icons/LICENSE-antigravity) | the kit and its page say nothing about it. skyarch has no permission |
| Pi | Earendil Inc. | the maker's [press kit](https://pi.dev): [notice](crates/skyarch-ui/data/icons/LICENSE-pi) | the unmodified logo may be used to identify Pi |
| OpenCode | Anomaly | its [brand page](https://opencode.ai/brand): [notice](crates/skyarch-ui/data/icons/LICENSE-opencode) | it may be used by the rules on that page |

## Linked into the programs

The Rust crates in `Cargo.lock` are under MIT, Apache-2.0, BSD, ISC, Zlib, 0BSD, CC0, Unlicense, Unicode-3.0 or CDLA-Permissive-2.0, or let you choose one of
these. The exceptions are [alpm](https://github.com/archlinux/alpm.rs) and alpm-sys (GPL-3.0), which only `skyarch-pkgd` uses. For speech
recognition [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (MIT, The ggml authors) is built in. GTK and libflatpak (LGPL) and gtk4-layer-shell (MIT) are
used as shared libraries of the system.

`cargo metadata --format-version 1 | jq -r '.packages[] | "\(.license)\t\(.name) \(.version)"' | sort` lists each one.

## Offered beside skyarch

| What | Where | License |
|---|---|---|
| The [installer of Asahi Linux](https://github.com/AsahiLinux/asahi-installer), v0.9.2, unchanged | `r2.skyarch.ai/downloads/mac`, started by `release/mac/install.sh` | MIT; what else is in it: [notice](release/mac/asahi-installer.txt) |

The Mac's list for it (`release/src/image.rs`) follows the form of [Asahi's own](https://github.com/AsahiLinux/asahi-installer-data).

## Fetched only when you ask for it

| What | License |
|---|---|
| Speech recognition: [Whisper models](https://huggingface.co/ggerganov/whisper.cpp), [Silero voice detection](https://huggingface.co/ggml-org/whisper-vad) | MIT |
| Speech: [Phonon](https://huggingface.co/gradium/phonon-31m-en) and its [voices](https://huggingface.co/gradium/phonon-voices) | Apache-2.0 |
| Pictures for a local model: [Qwen3-VL](https://huggingface.co/Qwen/Qwen3-VL-2B-Instruct) | Apache-2.0 |

Coding agents, apps and other models come from their makers, under their makers' terms.

## Hyprland's license

```text
BSD 3-Clause License

Copyright (c) 2022-2026, vaxerski
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```
