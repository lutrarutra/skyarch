# Onboarding: installing skyarch, and the first login

Status: design, 2026-12-22. Companion to [milestones.md](milestones.md) (M5) and
[architecture.md](architecture.md). Facts about `archinstall` were read in the source of 4.5, the
version in Arch's repositories. `skyarch-installd` exists (`crates/skyarch-install`) and its
`--pretend` runs; installs have only been done in virtual computers. Both windows exist (`crates/skyarch-shell/src/onboarding`);
what they know and decide is in `crates/skyarch-setup`, which has no GTK, so its tests run anywhere.

Two windows, both the shell's (`ai.skyarch.Shell`), both on the shared UI kit:

| Window | Where | Asks for | Works for |
|---|---|---|---|
| **Install skyarch** | the live medium only | what the *computer* needs | root, through `skyarch-installd` |
| **Set up skyarch** | the first login on the installed system, and any time later | what the *person* wants | the user, through `skyarchd` |

Both have to be windows of `skyarch-shell`, not of another program: the policy refuses the agent every
click, key and text on `ai.skyarch.Shell` (`policy.json`, first two rules), so the agent can't
confirm erasing a disk, type into a password field here or finish the kill switch lesson.

## What is asked when

| Before the install | At the first login |
|---|---|
| The disclaimer, agreed to | The disclaimer, agreed to by this person |
| Language (formats and the system's locale) | Which agents, and signing in to them |
| Keyboard layout, with a field to try it in | skyarch's own model: local, or a provider and its key |
| Wi-Fi, if there is no wired network | Microphone, and the speech-to-text model |
| Disk, where on it, and whether to encrypt it | Spoken answers: off, or a voice |
| User name, password, computer's name | Approvals and the kill switch, tried once |
| Time zone | The basic shortcuts, tried one by one |
| Review, and typing the name of the disk or partition that is erased | |

The rule behind the split: **what needs root, or is needed to log in, comes before; what lives in the
home folder or the keyring comes after.** Models, agents and their sign-ins are per user
(`~/.local/share/skyarch`, `~/.local/bin`, the keyring), and API keys can only be kept once the keyring
is open, which the login password does. The medium runs from memory, so nothing downloaded there would
survive the restart.

**The user is created by the installer, not at the first boot,** where there is an installer. `archinstall` does it as part of the
install, and the person is at the keyboard then anyway, for the disk. Creating it at the first boot
would need a graphical session belonging to nobody, with rights to create an administrator, on every
installed system, and a hand-over of the settings made in it. That is worth it only for computers
imaged with skyarch on them, as Macs are, whose install path has no live medium. Such an image shows the
same pages, without those about the disk, at its first boot ([first-start.md](first-start.md)); a page
therefore must not assume a disk step before it.

Everything asked before the install is asked **before the first byte is written**. After the
confirmation the computer can be left alone.

## Before the install

### Pages

| Page | Id | Next needs | Reads and writes |
|---|---|---|---|
| Welcome: Install, or Try it first | `welcome` | | Try closes the window; it opens again from the Apps menu |
| Before you start: the disclaimer | `disclaimer` | the tick at "I understand" | Nothing is kept: the medium keeps nothing |
| Language and keyboard | `locale` | a layout | The running session at once, over Hyprland's socket (`kb_layout`, `kb_variant`, `kb_options`; `Settings1` knows no variants). For the installed system `skyarch-installd` hands it to localed, which keeps it in `/etc/vconsole.conf` and picks the console keymap. A layout without Latin letters comes after the US one, Alt + Shift switching |
| Network | `network` | a connection | NetworkManager's D-Bus API; the same network list as the settings app. Skipped by itself when online |
| Disk | `disk` | a disk that can be used, and where on it | `Install1.Disks()`. On a disk with partitions: the whole of it, the free space, or one partition. None is chosen at first where something could stay, and what can't be used says why. Encryption is asked here: on at first for a computer with a battery, off otherwise |
| You | `user` | a valid user name, the password twice | With encryption the same password unlocks the disk, unless the person wants a passphrase of its own |
| Time zone | `timezone` | a zone | `zone.tab` by city: `zone1970.tab` has no Stockholm, only Berlin. Suggested: the one this system is set to, if somebody has set one, or else the language's country's if it has only one. Not guessed from the network: that would tell a server where the person is |
| Review | `review` | the name of what is erased, typed; nothing for the free space | `Install1.Start(…)`. Each line leads to its page, and *Done* there back here. With an NVIDIA card also a switch for its driver ([nvidia.md](nvidia.md)) |
| Installing | `progress` | | `Install1`'s `Stage`, `Progress`, `Finished` |
| Done | `done` | | Restart: `org.freedesktop.login1.Manager.Reboot`. Beside other systems it says which of them skyarch's start menu has (`Install1`'s `Menu`), or that there is none |

The keyboard comes before the passwords, or the password typed here isn't the one typed at the login.

**Erasing.** The review says what goes, by name, and the button stays off until the disk's name is typed:

> **Everything on this disk will be erased:** Samsung SSD 990 PRO, 2.0 TB (`nvme0n1`).
> It has 3 partitions: EFI system (vfat, 260 MB), Windows (ntfs, 1.9 TB), Recovery (ntfs, 800 MB).
> Type **nvme0n1** to erase it and install skyarch.

A disk without partitions but with something directly on it (`fs`) isn't empty, and the review says so:
"It is encrypted as a whole", "It has a file system: Photos (ext4)", "It is part of an LVM or RAID set".

For **one partition** the same is said of that one, and its own name is typed (`nvme0n1p4`). For **the free space** nothing is erased and nothing typed. Both say
what is made there, that nothing else on the disk is changed, with the names of what stays, and that the list of partitions is saved first. Where Windows stays on the
computer, both pages say that Secure Boot has to be off and that Windows may ask for its BitLocker recovery key. How it is done:
[installing.md](installing.md#next-to-another-system).

**Then the keys.** Typing the name is the window's safeguard; the service has one of its own, since any program
of the user `live` can call it. After `Start` it waits for **Super+Y, held for 2 seconds** within 30, on a real
keyboard: as root it reads the kernel's input devices itself and leaves out those made by software. Until
then nothing is touched. The keys have to go down at least a second after `confirm` began: a hold that was meant for
something else, such as an approval card that was on the screen, doesn't count until they are let go and pressed again.
Y is the key that types y in the layout of `Start`'s answers (on a German keyboard where others have Z), in any of
them if there are several.

**What this doesn't stop:** Hyprland has the keyboards open for writing, and what is written to one looks like a key
press. So a program that gets into Hyprland itself could press the keys, and loading a plugin is a way in. The medium has a
rule against plugins, but any program that runs as `live` can switch Hyprland's rules off (`hyprctl eval`, with
`ecosystem.enforce_permissions`) and load one then. The keys stop a program that calls `Start` by mistake or on somebody's word, such as
the agent's; they don't stop one written to get around them.

The progress page shows it:

> **Hold Super + Y** to erase Samsung SSD 990 PRO, 2.0 TB (`nvme0n1`) and install skyarch.
> The account is **ada**, on **skyarch**, and the disk is encrypted.

This shows whoever called `Start`, and opens the window if it is closed. It has a ring that fills while the keys
are held, and one button, *Cancel*, at the bottom, where it is always in view; closing the window cancels too. No button stands in for the keys.

If the keys aren't held in time, the window goes back to the review with the service's message, and so it does
when the service dies, with what became of the disk. The passwords stay in their fields for the next try, where
they can't be shown any more; the disk's name is typed for each try. Super+Y is also what approves
the agent's waiting action. So while `State` is `confirm`, and for 3 seconds after, the shell shows no approval card and
ignores `--approve` and `--deny`; what waits comes back unanswered (`skyarch_setup::super_y`). For its own window's
`Start` the shell always does. For another program's only when approvals have been free for 30 seconds since the last
time; otherwise it calls `Cancel` at once, before the keys count, so that no program can keep approvals away by asking
again and again, and one press never answers both.

`skyarch-installd` checks it again: the typed name, and that the disk is still the one that was
shown (its identity, not only its name, since `sda` can be another disk after replugging). `archinstall`'s
own confirmation wouldn't do: it is a Yes/No over a page of JSON, with Yes chosen.

### The disclaimer

The words are in one place, `crates/skyarch-setup/src/disclaimer.rs`, and both windows build the page from there
(`onboarding/notice.rs`). They have a number, `VERSION`. **Raise it when the text says something new:** the first login's window
then opens again with that page. It says that skyarch is a development version, that an agent can do what one
didn't expect, that text it reads can mislead it, that hosted models cost money, and that there is no warranty.

- Going on needs the tick. There is no Skip, and *Skip setup* doesn't pass it.
- **It is asked twice**, in the installer and at the first login. What is agreed to belongs to a person: whoever
  installs isn't always who logs in, and nothing has to be carried over to the new system for it.
- **Not agreeing locks nobody out.** At the first login the window can be closed, the desktop works, agent included, and the
  page comes again at the next login (`agreed` in `ai.skyarch.Setup`). In the installer nothing has been asked or written by then.

### `ai.skyarch.Install1`

On the **system** bus, `/ai/skyarch/Install1`, from `skyarch-installd` (Rust, root, started by D-Bus
when first called). It exists only on the medium: the package `skyarch-installer` is not part of
`skyarch-desktop`. The window knows it is on the medium by this name being activatable.

- `Disks()` → JSON list, largest first:
  `{"name": "nvme0n1", "id": "…", "model": "Samsung SSD 990 PRO", "size": 2000398934016,
  "removable": false, "usable": true, "why": "", "fs": "", "label": "",
  "partitions": [{"name": "nvme0n1p1", "size": …, "fs": "ntfs", "label": "Windows", "what": "windows",
  "room": {"size": …, "usable": false, "why": "Windows is on it"}}], "free": {"size": …, "usable": true, "why": ""}, "layout": "…"}`.
  A partition with `"starts_windows": true` has Windows' start program, also when Windows itself is on another disk.
  `free` is the largest free stretch, `room` whether skyarch can go in place of that partition, each with `why` not, and what to do. `what` is
  `start`, `reserved`, `windows`, `locked` (BitLocker), `repair`, `files`, `linux`, `swap`, `set` (LVM, RAID), `empty`, `unfinished` (a try of ours that was cut off) or
  `other`. `layout` stands for the table of partitions as it was read. `fs` and `label`
  of the disk itself are what is directly on it, without partitions: a file system, or `crypto_LUKS`,
  `LVM2_member`, `linux_raid_member`. **A disk is empty only when `partitions` and `fs` both are.** `usable` is false, with `why` in words, for the medium itself, a
  read-only disk and one that is too small.
- `Start(answers: s, secrets: h)`: checks the answers and goes to the state `confirm`, or fails with a message for the page it belongs to
  (`ai.skyarch.Install1.Error.<page id>`; `.invalid` when the answers can't be read, `.denied` when
  polkit says no). `answers` is JSON:
  `{"disk": "nvme0n1", "disk_id": "…", "erase": "nvme0n1", "encrypt": true, "user": "ada",
  "host": "skyarch", "locale": "en_US.UTF-8", "keyboard": {"layout": "gb", "variant": ""},
  "timezone": "Europe/London", "nvidia": false}`. `nvidia` may be left out. That takes the whole disk. `"place": "free"` or `"place": {"partition": "nvme0n1p4"}` goes next to what is there, with `layout`
  as `Disks()` gave it; `erase` is then the partition's name, or left out for the free space. `secrets` is the reading end of a pipe, see below; it has to be written and closed within 5 seconds.
  `locale` is a name from the first column of `/usr/share/i18n/SUPPORTED` exactly as it is there, of any line whose
  second column is `UTF-8`: `en_GB.UTF-8`, but also `hi_IN` and `be_BY@latin`, whose names don't say it.
- `Cancel()`: in the state `confirm` and during the stage `checking`; an error after that. `State` goes back to
  `ready` with an empty `Message`, without `Finished`.
- Properties, announced with `PropertiesChanged`:
  - `State` (s): `ready` → `confirm` → `installing` → `done` or `failed`. From `confirm` it goes back to `ready`
    when the keys weren't held in time (`Message` says so; no `Finished`) or on `Cancel`.
  - `Confirm` (s): in the state `confirm`, what is asked for, as JSON: `{"disk": "nvme0n1", "model": "Samsung SSD 990
    PRO", "size": 2000398934016, "place": "disk", "room": 2000398934016, "user": "ada", "host": "skyarch", "encrypted": true, "by": ":1.42",
    "keys": "Super+Y", "hold": 2, "seconds": 30, "warning": ""}`. `place` is as in the answers, `room` how large that is. `user` (the login name), `host` (the computer's name) and `encrypted` are those of the
    `Start` that was accepted. **The window shows them, and warns when that wasn't its own `Start`**: another program could
    call it first, for the same disk but with its own user and password. The window knows its own by `by`, the
    connection that called `Start` as the bus names it: all else could be copied. `warning` is a sentence to show above the
    keys, or empty. Empty in every other state.
  - `Holding` (b): whether the keys are down right now, for a ring that fills in `hold` seconds. It starts over
    when they are let go.
  - `Stage` (s): `checking`, `disk`, `base`, `desktop`, `settings`, `finishing`; says something while `installing`.
    `disk` is told before anything is written, so `checking` means that the disk is as it was.
  - `Message` (s): why it failed, or wasn't begun, in words.
  - `Menu` (as): in the state `done`, the names of the other systems in skyarch's start menu.
- Signals: `Progress(stage: s, line: s)`, a line of what is going on, for a details view;
  `Finished(ok: b, message: s)`. What `Message` says of a failure comes as lines too.

An install has no time limit, since a slow mirror can take very long. When `archinstall` says nothing, a
`Progress` line says so once a minute ("Nothing new from archinstall for 3 minutes"), for the window to show.

There is no percentage: `archinstall` doesn't tell one, and a made-up one is worse than a stage and a
moving line.

The state is the service's, so a closed window opens again on the page it belongs to.

**For building the window without a medium:** `skyarch-installd --pretend` offers the same interface on
the *session* bus with made-up disks, goes through the stages in half a minute and touches nothing; with `--fail` too it fails halfway. The
shell uses it with `SKYARCH_INSTALL_BUS=session`. It reads no keyboard; its keys are pressed (`true`) and let go
(`false`) over D-Bus, with an interface that the real service doesn't have:

```sh
busctl --user call ai.skyarch.Install1 /ai/skyarch/Install1 ai.skyarch.Install1.Pretend Hold b true
```

The way the window goes, without the window: `dbus-run-session -- sh -c 'skyarch-installd --pretend & sleep 1;
cargo test -p skyarch-setup -- --ignored a_pretended_install'`.

On the medium the window opens by itself when the shell starts. The Apps menu entry runs `skyarch-shell --install`.

### How the answers reach `archinstall`

`archinstall` reads a configuration file (`--config`) and, apart from it, a credentials file
(`--creds`), and with `--silent` asks nothing. That is its interface for this, and all we use: no
plugin, no Python of ours.

```
window ── D-Bus: answers (JSON) ──────────────▶ skyarch-installd ── --config (file, no secrets) ─▶ archinstall
       ── pipe:  {"password", "passphrase"} ──▶        (root)     ── --creds /dev/stdin (pipe) ──▶   --silent
```

**Where a password is, and where it never is:**

1. The window keeps it in GTK's password buffers (`GtkPasswordEntryBuffer`: locked memory, wiped when
   freed) until skyarch is installed or the window closed, and no longer shows it once it was sent. It makes a pipe, passes its reading end as a file descriptor in the D-Bus call, writes
   `{"password": "…", "passphrase": "…"}` into it and closes it. So it isn't in a D-Bus message, which
   a monitor could log.
2. `skyarch-installd` keeps both while it waits for Super+Y (30 seconds at most). Then it hashes the password with
   yescrypt (libxcrypt, as `passwd` does) and wipes it; without the keys it wipes both. `archinstall` gets the
   hash (`enc_password`). Only the disk's passphrase has to go on as it is, since `cryptsetup` needs it: it is
   wiped here once `archinstall` has it, which is about a minute later if the clock has to be waited for.
   **`archinstall` itself keeps the passphrase in its memory until it ends**, so for the whole install; we can't change that.
3. `archinstall`'s standard input is a second pipe. `--creds /dev/stdin` reads it to the end once; a
   pipe can't be read again, so no program started later finds it there, as it would in a file.
4. `archinstall` hands the hash to `chpasswd` and the passphrase to `cryptsetup` on their standard input.
   What it writes to `/var/log/archinstall` (and copies to the new system) is the configuration without the
   credentials, and command lines without either.

Never `--debug`: with it `archinstall` warns that it logs credentials. Core dumps are off for the
service (`LimitCORE=0`). A password is only ever at rest as its hash in `/etc/shadow`, or in the LUKS
header.

**`archinstall`'s exit status doesn't say whether it worked** (4.5 returns 0 when offline, without
a disk, or with an unusable boot layout), and it silently passes over a disk it can't find. So
`skyarch-installd` checks the disk before, and afterwards that the new system is there: `skyarch-desktop`
in its package database, the user, `fstab`, a boot entry.

**Only UEFI.** `archinstall` puts systemd-boot on the disk, which needs it; on a computer started
the old way `Start` says so.

**What `skyarch-installd` does itself, after `archinstall`:** it names the boot entry skyarch (`archinstall`
calls it "Arch Linux"), copies the Wi-Fi connections made on the
medium to the new system (`/etc/NetworkManager/system-connections`, readable by root only, as
NetworkManager keeps them; `archinstall` carries over iwd's only), and the keyboard layout with
its variant (`/etc/vconsole.conf`; `archinstall` knows console keymaps only), and unmounts the disk, also
after a failure, so that it can be chosen again. In a VMware machine it adds `skyarch-hw-vmware`.

### Without a network, a restart, a second try

- **Without a network** the install can't start: packages come from Arch's mirrors, only skyarch's own
  are on the medium. The network page says so. When the computer is connected but NetworkManager can't reach its
  test page, `Start` goes on with a `warning` in `Confirm`: some networks block only that page. (Later: a medium with all packages.)
- **After a restart** in the middle nothing is resumed, and nothing should be: the disk is half
  written. Starting again asks again and erases again. Next to another system the half-written part is free space again. Answers aren't kept, since the medium keeps nothing.
- **A failure** shows its message, the last lines and *Try again*, which goes back to the review with the
  answers and passwords in place, but the name of what is erased empty.
- **Trying skyarch** without installing: the live session is a full one, for the user `live`, without
  a password. The setup window doesn't open there.

## At the first login

### Pages

| Page | Id | Uses | Done when (read, not remembered) |
|---|---|---|---|
| Before you start: the disclaimer | `disclaimer` | see above | agreed to at its present version (`agreed`) |
| Welcome, and the network if there is none | `network` | NetworkManager | a network is connected, a cable too |
| Agents | `agents` | `Agents1`: `Agents`, `Install`, `SignIn`, `SetDefaultAgent` | an agent is installed and signed in |
| Model providers | `model` | `Models1`: `Search`, `Files`, `Pull`, `Import`, `Servers`, `SetKey`; `Agent1.SetModel` | `Agent1.ActiveModel` isn't empty |
| Speech | `speech` | `Voice1`: microphones, level, models, a test | a model is there and hearing works (`HearingProblem` is empty) |
| Spoken answers | `voice` | the same: voices, a sample, on or off | on, or turned off by the person |
| Approvals and the kill switch | `safety` | `Agent1`, systemd | tried once (`safety-learned`) |
| Learn the shortcuts | `shortcuts` | the tour, below | taken to its end once (`shortcuts-toured`) |
| Your NVIDIA card | `graphics` | `Graphics1`. Only there with such a card and without its driver ([nvidia.md](nvidia.md)) | the driver is installed |
| Ready | `ready` | | |

The pages for agents and models are those of the settings (Agents, Local model, API models) in another frame: the same
widgets, the same D-Bus calls, no second implementation. Installing and downloading are jobs of
`skyarchd`, so closing the window doesn't stop them.

**The lesson** (`safety`), in three short parts:

1. *Approvals.* A practice card, "Delete holiday.txt?", answered with Super + N, then another with
   Super + Y. Nothing is behind them. This needs one new method, `Agent1.Practice()` → id: an approval
   that carries out nothing, is marked as practice on the card and in the audit log, and ends like
   any other. Only the shell may ask for one, and `EndPractice(id)` takes it back when the page or the
   window goes. It isn't counted among what waits for an answer; a real approval that takes its place
   says so, and takes no key for 2 seconds.
2. *The kill switch.* "Press Super + Ctrl + Backspace." The window watches
   `skyarchd.service` (`org.freedesktop.systemd1`, `ActiveState`): when it stops, the page turns green and
   says that this is how it looks, wherever and whatever the agent does. No clicking through: only
   the keys end it. A stop counts as the lesson's only while the page is in view, its window has the
   keyboard and the agent has nothing to do: closing the window half way then starts the agent again. Any
   other is a real one, and the agent stays off until the person starts it. A crash of the daemon
   (`failed`) isn't a stop.
3. *Starting it again.* A button (`StartUnit("skyarchd.service", "replace")`), and where to find it
   later (the conversation, Super + Space). The page waits for `ai.skyarch.Agent1` to be back.

It comes last because it stops the daemon, and with it any running download or install: the page
waits for those, or offers to leave the lesson for after them.

**The tour of shortcuts** (`shortcuts`; `crates/skyarch-setup/src/tour.rs` decides, `crates/skyarch-shell/src/onboarding/tour.rs` shows).
Ten shortcuts, one at a time: the search card, the Apps menu, moving a window, filling the screen, hiding it, another workspace, taking a
window there, the map, closing, and undoing that. It also starts from *Settings, Shortcuts*, and with `skyarch-shell --setup=shortcuts`.

- *Its own windows.* It goes to a free workspace with two empty practice windows. The person's own aren't touched. The tour itself is
  a panel at the edge across from the bar, on every workspace, that keeps its room free, so it covers no window.
- *The keys do what they always do.* The tour catches none. Hyprland runs the shortcut and tells the shell which one it was
  (`skyarch_tour`), from a person's keyboard only, and the tour looks whether it happened: a window is hidden, the map is open.
- *Change* is the recorder of Settings, the same code (`skyarch_settings::choose`), with its checks. New keys hold at once and are
  the ones to press; *Default* puts them back.
- *The end,* also half way: the practice windows go, and the person is back on the workspace and window they came from. If the shell
  died in between, the next one does that when it starts (`recover`).

### Skipping, resuming, running it again

- **Every page but `disclaimer` and `safety` has Skip.** `safety` has *Later*: the window then opens again at the next
  login. The agent isn't held back until then: approvals and the kill switch work whether or not they
  were practised.
- **What is done is read from the system, not from a list.** A page asks the daemon what is there, so a
  model downloaded in the settings, or an agent signed out since, shows as it is. Only what can't be
  read is remembered, in GSettings (`ai.skyarch.Setup`, `/ai/skyarch/Setup/`):

  | Key | Type | |
  |---|---|---|
  | `finished` | `u` | the version of the setup that was finished; 0 until then |
  | `skipped` | `as` | ids of the pages skipped |
  | `safety-learned` | `b` | the lesson was done |
  | `agreed` | `u` | the version of the disclaimer that was agreed to; 0 until then |
  | `shortcuts-toured` | `b` | the tour of shortcuts was taken to its end |
  | `when-online` | `as` | ids of the pages skipped without a network, offered once when there is one |

- **What marks it as done** is `finished` at the shell's `SETUP_VERSION`. The shell opens the window when it
  starts while it is lower, unless it runs on the medium. A release that adds a page worth showing raises
  the version, and the window opens with that page alone.
- **After a restart** the window opens at the first page neither done nor skipped. A model's
  download goes on where it stopped when *Continue* is pressed (`Pull` resumes); an agent's starts
  again.
- **Again, later:** `skyarch-shell --setup`, or `--setup=<page id>` for one page; the settings app links
  to it. Nothing is reset by opening it.

### Without a network, without a microphone

- **No network:** the network page offers Wi-Fi and Skip. The pages that download say what they need and
  stay skippable; a model can be brought in from a USB drive (`Import`, as in the settings).
  `safety` needs no network, and neither does skyarch's own agent with an imported model, or without one
  for the plain commands. Skipped pages are offered again, once, by a line in the
  conversation when the computer is online.
- **No microphone** (no `Audio/Source` in PipeWire besides monitors of outputs): `speech` says so, doesn't
  offer the download, and counts as skipped. It notices one plugged in while it is open. Spoken answers
  don't depend on it. No loudspeaker: the same for `voice`.
- **No model at all** is a valid end: `ready` then says what works (plain commands: open, type, switch,
  settings) and what doesn't.

## Units, rights, packages

| | On the medium | Installed |
|---|---|---|
| **Packages** | `skyarch-desktop`, `skyarch-installer` (`skyarch-installd`, its D-Bus, systemd and polkit files, the desktop entry; depends on `archinstall`) | `skyarch-desktop` |
| **System units** | `skyarch-installd.service` (`Type=dbus`, no `[Install]`), `greetd` logging in `live` | `greetd` with a login screen |
| **User units** | none new | none new: the shell opens the window itself |
| **polkit** | the action `ai.skyarch.install` (an administrator's password by default); a rule in the live image lets `live`, active and at the computer, do that, set locale and time, and add networks | none new. Networks and the time zone go through NetworkManager's and timedated's own actions |
| **PAM** | | the login unlocks the keyring (`pam_gnome_keyring`), so keys are kept without a second password |

Changing the time zone or the computer's name after the install needs a polkit authentication agent,
which the shell doesn't have yet (architecture.md, Installing and removing).

## Who builds what

| Piece | By |
|---|---|
| `skyarch-installd`, `--pretend`, packages, live image, login | the installer branch |
| Both windows, `ai.skyarch.Setup`'s schema, opening them | the onboarding branch |
| The network list | shared with the settings app |
| Speech and spoken answers over D-Bus (`ai.skyarch.Voice1`) | the voice branch; the windows' side of it, `skyarch_system::voice` and the list of downloads, is shared with the settings app |
| `Agent1.Practice()` and `EndPractice()` | the onboarding branch, with the lesson |

For machines that exist already, the setup window is news: the development VM and the benchmark need
`gsettings set ai.skyarch.Setup finished 1`, or it opens over their next session. `cargo xtask deploy` does it once,
with the first deploy that has the schema, and remembers the version in `~/.local/state/skyarch/setup-deployed` there; a new version of the setup is marked once
more.
