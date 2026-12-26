# Brief: a Linux distro where a voice agent is the main way to use the computer

You are planning a new, experimental project. Your output is a **plan**. Do not write code yet.
Read the whole brief, check the facts marked *unverified*, then produce the deliverables at the end.

## Goal

Make a Linux distribution where the main way to use the computer is a desktop agent that sees the
screen and controls it by voice (and later gestures), in the spirit of OpenAI's Skydive. Keyboard and
mouse stay available as a fallback, but the experience is designed around talking to the agent.

The agent takes **Opensky**, an open-source (MIT) desktop agent modeled on Skydive, as a reference. It is
not based on it: the first plan to start from Opensky, below, was given up ([architecture.md](architecture.md), Reference: Opensky).

## Decisions already made

These are settled. Don't reopen them without a concrete blocker.

- **Base: Arch Linux.** The project is experimental, so stability is not the top priority. Arch was
  chosen over Fedora atomic for: Hyprland in the official repos, the newest Wayland/Mesa/PipeWire, the
  AUR, the size of the Hyprland community, and how cheap it is to start (an install script on plain
  Arch first, an ISO via `archiso` later). Rollback and reproducibility can be added later (btrfs
  snapshots) or by moving to Fedora atomic if this becomes a product.
- **Compositor: Hyprland** (Wayland). Opensky has reportedly been tried on Hyprland/Omarchy.
- **Agent: start from Opensky.** It is MIT licensed, so forking is allowed. This is a standalone
  project with no ties to any other codebase.

## What is known about Opensky (*unverified*: check the primary sources)

Most of this comes from aggregator sites and news posts, not the project's own docs. Confirm each
point against the repository before relying on it.

- Repository: `saadkamal/opensky` on GitHub; site: https://saadkamal.github.io/opensky/
- MIT license; Electron app; runs on macOS, Windows and Linux.
- Controls the desktop by voice or text: opens apps, points, clicks, scrolls, types across windows.
- Model backends: ChatGPT via Codex, Gemini Live, OpenRouter, DeepSeek, or fully offline with
  Ollama + Whisper.
- Very new: created mid-December 2026, versions 0.8.0 to 0.9.1 reported within days.
- Linux support is described as **experimental**: on Hyprland/Omarchy it is limited to one display, and
  some Wayland setups get only a limited set of commands. It ships as an AppImage or archive.
- No gesture support was mentioned anywhere.
- Note: Skydive itself reportedly relies on a real-time model that takes audio and video together.
  Opensky and similar clones drive ordinary models with screenshots and clicks, so expect higher latency.

Related projects worth a look for ideas or parts: Freefall, Open-Skydive (Valen Team; has click
approval), Open-Skydive (Anil-matcha; drives Claude Code/Codex sessions), UI-TARS Desktop, Cua.
Omarchy (Arch + Hyprland, "agentic" in the sense of coding-agent CLIs) is a reference for packaging a
distro as an install script. It does not integrate Opensky. Use it as inspiration only, not as a base.

## The core technical idea

Wayland deliberately stops ordinary apps from capturing the screen and injecting input. That is why
Opensky is "experimental" on Linux. Because we ship the whole OS, the compositor can grant those
powers **only to the agent**, with no portal dialogs, and keep refusing every other app.

The agent can also get structured context beyond screenshots, which should cut latency and improve
accuracy:
- Hyprland's IPC: windows, workspaces, focus, monitors
- AT-SPI accessibility trees
- the clipboard

## Proposed stack (starting point, open to change)

| Layer | Candidate |
|---|---|
| Base | Arch Linux; install script first, then `archiso` |
| Compositor | Hyprland; screen capture and virtual keyboard/pointer protocols restricted to the agent |
| Agent | Opensky: fork, or upstream patches plus a thin Linux backend |
| Wake word | openWakeWord or similar |
| Speech to text | whisper.cpp (local) |
| Local model | Ollama, plus optional cloud backends |
| Gestures (later) | webcam hand tracking, e.g. MediaPipe |
| Shell / overlay UI | Quickshell (QML) or AGS/Astal: listening indicator, live transcript, highlight where the agent will click, confirmation prompts |
| Session | the agent starts at login as the primary interface |

## Constraints and requirements

- **Safety is a design requirement, not a later add-on.** An agent with full control, a microphone and
  screen reading is open to prompt injection from on-screen text and from audio. The plan needs:
  - confirmation for destructive or irreversible actions
  - a hard kill switch the agent cannot override (a physical key combination)
  - a visible indicator whenever the agent is acting
  - a clear policy on which actions need approval
- **Offline-capable.** It must work with local models only, and cloud backends are optional.
- **Keyboard and mouse always work** as a fallback, including when the agent is broken.
- **Naming.** The project needs its own name. MIT covers Opensky's code but not its name, and "Skydive"
  is OpenAI's. Keep Opensky's license notice in anything derived from it.
- **Testable in a VM.** Every milestone should be reproducible in a VM before anyone installs it on
  hardware. Note that GPU, microphone and webcam passthrough are the hard parts of VM testing.

## Open questions for the plan to answer

1. **Fork or contribute upstream?** Opensky is days old and will change fast. A hard fork means
   maintaining all of it alone. The alternative: send the Linux backend upstream and keep the distro as
   the integration layer. Recommend one, after reading the repo's code, activity and maintainer stance.
2. **How does Opensky do capture and input on Linux today?** What exactly fails on Wayland and
   Hyprland, and what is the smallest change that gives it privileged access?
3. **What is the best way to grant the agent privileged access in Hyprland?** For example: compositor
   permission rules, a Hyprland plugin, a dedicated socket, or running the agent as a special client.
   Check what current Hyprland versions support.
4. **Electron as the main shell:** is the memory and latency cost acceptable, or should the agent
   backend run headless with a lighter overlay UI (Quickshell/AGS)?
5. **Latency budget:** from wake word to first action. Where does the time go (speech to text,
   screenshot, model, action), and what brings it down?
6. **Gestures:** what is the minimum useful gesture set, and does it belong in the first version at all?

## Deliverables

1. **A verified fact sheet** on Opensky's current state: architecture, Linux backend, license, activity.
   Correct anything in this brief that turns out to be wrong.
2. **A recommendation on fork vs upstream,** with reasons.
3. **An architecture sketch:** components, how they talk to each other, and where privileges sit.
4. **A milestone plan.** Suggested shape:
   - **M0:** plain Arch + Hyprland + stock Opensky in a VM; list what breaks.
   - **M1:** privileged capture and input for the agent only; multi-monitor works.
   - **M2:** offline voice loop (wake word → whisper.cpp → Ollama → action) with the overlay UI and
     confirmations.
   - **M3:** install script that turns plain Arch into the distro, plus an `archiso` live image.
   - **Later:** gestures, structured context (AT-SPI), rollback, a product decision on the base.
5. **A risk list** with mitigations: safety, upstream churn, Hyprland breaking changes, latency,
   hardware support.
6. **A list of decisions that need the human's input** before implementation starts.
