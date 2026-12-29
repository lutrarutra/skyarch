# Documents

Many of these were written while skyarch was being built. Each says its date or state, and older ones may be behind the code.

## Start here

| Document | What |
|---|---|
| [architecture.md](architecture.md) | how skyarch is built, with its [safety policy](architecture.md#safety-policy) |
| [download.md](download.md) | installing skyarch on a Mac or a PC, and removing it: for everybody |
| [mac.md](mac.md) | developing skyarch on a MacBook with Apple Silicon, from macOS on |
| [quirks.md](quirks.md) | known limits, decisions, and what is still open |
| [milestones.md](milestones.md) | what is planned, in which order |
| [../dev/README.md](../dev/README.md) | the tools for development |

## Parts

| Document | What |
|---|---|
| [own-builds.md](own-builds.md) | features of your own, beside the official version |
| [onboarding.md](onboarding.md) | installing, and the first login |
| [first-start.md](first-start.md) | the first account of a computer that came with skyarch on its disk |
| [updates.md](updates.md) | how updates work |
| [installing.md](installing.md) | packages, the live image and the installer |
| [release.md](release.md) | how packages and the images to install from are signed and published |
| [arch-copy.md](arch-copy.md) | a copy of Arch that only goes forward to what skyarch was tried with |
| [mac-image.md](mac-image.md) | the finished system for Macs: how it is made, checked and tried |
| [platform-tuning.md](platform-tuning.md) | settings for local models |
| [benchmark.md](benchmark.md) | how the agent is measured |
| [hello-world.md](hello-world.md) | the first runnable version, December 2026 |
| [plan.md](plan.md) | the brief that the project began with |

## Reports

- [skyarch on Apple Silicon MacBooks](reports/apple-silicon.md)
- [One catalog: AppStream for Arch and Flathub, and Flatpak installs](reports/appstream.md)
- [Acting through AT-SPI instead of the pointer](reports/at-spi-actions.md)
- [AT-SPI: coverage, and checking the agent's work](reports/at-spi.md)
- [The first Mac: 23 December 2026](reports/first-mac.md)
- [Flatpak sandboxing on Hyprland 0.57](reports/flatpak.md)
- [Hello world: report](reports/hello-world.md)
- [Landlock for skill tools](reports/landlock.md)
- [Lua for extensions: Luau's sandbox vs a restricted Lua 5.5](reports/lua-sandbox.md)
- [M0: results so far](reports/m0.md)
- [Model timing: how to show the model the screen](reports/model-timing.md)
- [Shared models: which agent can use which model](reports/shared-models.md)
- [Shell toolkit: Quickshell or GTK 4 in Rust](reports/shell-toolkit.md)
- [Task suite: Qwen4-35B-A3B against gpt-6-luna, first run and after the fixes](reports/task-suite.md)
- [Terminals: what the agent can read](reports/terminals.md)
- [Text to speech: which engine and voices](reports/text-to-speech.md)

## The source

| Path | What |
|---|---|
| `crates/skyarch-a11y` | The accessibility tree, through AT-SPI over D-Bus |
| `crates/skyarch-apps` | Installed applications: desktop entries, finding an app by name or kind |
| `crates/skyarch-bench` | The task suite: runs a task through the agent in the VM, checks the end state, reports |
| `crates/skyarch-confine` | Confines a program with Landlock between fork and exec: a skill's tool, a harness |
| `crates/skyarch-draw` | App icons that an agent draws: their style, the drafts, and pictures of them to look at |
| `crates/skyarch-files` | Finding the user's files: by name, kind, age, size and content, newest first |
| `crates/skyarch-flatpak` | Installs and removes Flathub apps for the skyarch agent, with Flatpak's own library |
| `crates/skyarch-gateway` | The way from an agent to a model that the person has a key for: the agent never sees the key |
| `crates/skyarch-hand` | The hand over what can be clicked in other programs' windows |
| `crates/skyarch-hypr` | Hyprland IPC client: requests and the event stream |
| `crates/skyarch-icons` | Sets of app icons: the pictures in them, checked, and the icon themes made of them |
| `crates/skyarch-idle` | Turns the screens off, locks and suspends when nobody uses the computer |
| `crates/skyarch-install` | skyarch-installd: installs skyarch on a disk, through archinstall (live medium only); skyarch-first-startd: makes the first account of a ready-made image |
| `crates/skyarch-links` | Opens a link in the default browser on the workspace where it was clicked |
| `crates/skyarch-model` | Model interfaces and the OpenAI-compatible chat client |
| `crates/skyarch-models` | The models skyarch can use: local GGUF files, Hugging Face downloads, hosted APIs and their keys |
| `crates/skyarch-notify` | The notifications of programs (org.freedesktop.Notifications), read as untrusted, and when each shows |
| `crates/skyarch-own` | A person's own build of skyarch, beside the official one |
| `crates/skyarch-packages` | Arch's packages without libalpm: pacman's settings, what a job comes to, who may ask for it, and the service that has it done |
| `crates/skyarch-pages` | The frame and the questions that the installer, onboarding and the first start share, in GTK |
| `crates/skyarch-pkgd` | The service that installs Arch's packages and upgrades the system, with libalpm |
| `crates/skyarch-polkit` | polkit's authentication agent, without a window: what is asked, and the talk with polkit's helper |
| `crates/skyarch-settings` | skyarch's settings: networks, Bluetooth, sound, display and the rest, in GTK 4 |
| `crates/skyarch-setup` | What the onboarding windows know and do, without their drawing: pages, answers, services |
| `crates/skyarch-shell` | The skyarch desktop shell: the top bar, the dock, the wallpaper and the conversation (later settings), in GTK 4 |
| `crates/skyarch-skills` | Skills: what users and packages teach the system agent and developer agents, and workflows, as directories with a SKILL.md |
| `crates/skyarch-sky` | The night sky over a place: where the bright stars and the planets are, at a time |
| `crates/skyarch-software` | The software that can be installed: AppStream's catalogue, search by name and purpose, and what an install asks for |
| `crates/skyarch-system` | What the system's own services know and can do: networks, Bluetooth, sound, power, time |
| `crates/skyarch-tools` | The agent's action types and their JSON schemas |
| `crates/skyarch-tray` | The icons that background apps put in the bar (StatusNotifierItem) and their menus, read as untrusted |
| `crates/skyarch-ui` | skyarch's look and controls for GTK 4: theme, icons, and components after shadcn/ui |
| `crates/skyarch-voice` | Hearing and speaking for the agent: the microphone and outputs, speech to text and back |
| `crates/skyarch-wayland` | Wayland clients for screen capture and virtual input |
| `crates/skyarch` | Command-line tool for the skyarch agent |
| `crates/skyarchd` | The skyarch agent daemon |
| `xtask` | `cargo xtask`: checks, deploying, the task suite, the live image |
| `release` | signs and publishes the packages |
| `config` | what is installed beside the programs: Hyprland's module, services, workflows, themes, icon sets |
| `packaging/arch` | the packages (PKGBUILD) |
| `iso` | the live image |
| `spikes` | early experiments outside the workspace, each with a report above |
| `dev` | tools for development |
