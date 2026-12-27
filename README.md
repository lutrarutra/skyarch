<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/pictures/banner-dark.webp">
  <img src="docs/pictures/banner-light.webp" alt="skyarch: Ask your desktop to do it. On the desktop, the agent has filled in a seed order in the browser from a list in the text editor, and a card asks before it presses “Place order”.">
</picture>

# skyarch

An experimental Linux desktop, based on Arch Linux and Hyprland, with an AI agent that uses your apps for you: **[skyarch.ai](https://skyarch.ai)**

> [!WARNING]
> This is a development version, and its installers have only been tried in virtual computers. An agent can do things you didn't
> expect, and text that it reads can trick it. Hosted models can cost a lot of money. Read the [known risks](SECURITY.md#known-risks)
> before you try it.

## Features

- **An agent that works where you can see it.** It has its own pointer, lists each step, is made to ask before it pays or deletes, and stops with one key combination.
- **Features built by asking.** Your developer agent changes skyarch itself. You see the result, switch it on, and can always go back.
- **Skills by asking.** Describe one in a sentence, then call it with `/name`.
- **New app icons by asking.** They are drawn as a draft that you look at first.
- **Developer agents in the top bar.** Claude Code, Codex, Pi, OpenCode and Antigravity: who works, who is done, who waits for you.
- **Voice and dictation.** Talk to the agent, or dictate into the app you're in. Speech is recognised on your computer.
- **Local or hosted models.** llama.cpp on your computer, a provider's API, or an agent you already use, such as Claude Code.
- **Workspaces as desktops of their own.** What you start on one opens and stays there, the agent's work too.
- **Undo for closed windows.** Bring one back within 20 seconds.

<table>
  <tr>
    <td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/pictures/features-dark.webp"><img src="docs/pictures/features-light.webp" alt="The page Custom features in Settings, with a fox on the bar, a clipboard history and the next frost night, each with a switch"></picture></td>
    <td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/pictures/voice-dark.webp"><img src="docs/pictures/voice-light.webp" alt="A spoken question and its answer in the chat, with the sound wave of the voice below"></picture></td>
  </tr>
  <tr>
    <td align="center">Features that a developer agent built</td>
    <td align="center">A question asked aloud</td>
  </tr>
</table>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/pictures/workspaces-dark.webp">
  <img src="docs/pictures/workspaces-light.webp" alt="The map of all workspaces, with the agent at work on two of them">
</picture>

## Develop

skyarch is written in Rust. It is developed on a MacBook with an M1 Pro and [Asahi Linux](https://asahilinux.org). It is made for PCs
too, but so far has run there only in a virtual machine.

**What you need:** Arch Linux, or Arch Linux ARM on a Mac, and

```sh
sudo pacman -S --needed base-devel git rustup cmake dbus gtk4 gtk4-layer-shell flatpak
```

**Get it, build it, test it:**

```sh
git clone https://github.com/lutrarutra/skyarch.git
cd skyarch
cargo build --release --locked --features skyarchd/speech
cargo xtask ci        # format, clippy and tests, as on GitHub
```

**Try it without installing**, as a desktop in a window. You have to be in Hyprland 0.57 for that, with `bubblewrap` installed. It has no
network and an empty home folder, so its agent has no model:

```sh
dev/own/box.sh pack   # takes what you just built
dev/own/box.sh up     # opens it on workspace 8
dev/own/box.sh down   # ends it
```

**Run it for real** on a Mac: [docs/mac.md](docs/mac.md) goes through it from macOS on. Back up first.

**The source of a version** that was released is under [Releases](https://github.com/lutrarutra/skyarch/releases), each with a tag.

**Read on:** [all documents and what each crate does](docs/README.md), [how it is built](docs/architecture.md),
[how to contribute](CONTRIBUTING.md), [how to report a security problem](SECURITY.md).

## License

[MIT](LICENSE), except the package service `skyarch-pkgd`, which is GPL-3.0-only because of a library it is linked with; [parts by others](THIRD-PARTY.md) keep their own licenses.
