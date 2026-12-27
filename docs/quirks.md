# Known limits and decisions

What behaves in a way one may not expect, and what was decided on purpose. For developers, and for whoever wonders whether something is a bug.
The risks that matter most to users are in [SECURITY.md](../SECURITY.md). How things work is in [architecture.md](architecture.md).
**Open** marks what is not settled.

## Approvals

What asks: paying, deleting, passwords, terminal commands, installing, system settings, and sending or posting in the user's name. The rest goes ahead.

- **Words are English.** Buttons and requests are judged by English words. A button named "Löschen" doesn't ask; a question in another language, with
  "OK" or "Yes" under it, always does.
- **In doubt it asks:** signing in or up, "Confirm", "Agree", "Replace", "Overwrite", "Upload", "Attach", granting a permission, and Enter or Delete where
  it isn't known what gets them.
- **An icon without a name is clicked,** also if it means "Delete" or "Pay". A name close by, or the agent's own word that it deletes or pays, brings the card.
- **A second approval can be needed.** If the window's title, the row or the command changed while the card waited, the approval doesn't count. Counts and
  spinners in titles are ignored. An animated page can be enough, and "5 minutes ago" is only recognised in English.
- **Each approval counts once.** Three deletions are three cards. Text and Enter in a terminal can be two. A declined action isn't asked about again in that
  request, unless something about it has changed or the user wrote a message since.
- **A card shows only on its chat's workspace.** Elsewhere the bar says that something waits. Super+Y and Super+N answer only a card that is in view, and only
  once it has been for 0.7 s. If something lies over it, the first press takes that away.
- **A card can't be put aside,** and waits as long as it takes.
- **An approved click at a position isn't done if the user is on another workspace.** One on a control from the agent's list is.
- **Keys:** in a terminal a short list of harmless keys needs no approval, every other key does. Arrow keys, Home, End and Page Up/Down need none in web pages,
  though they can change a dropdown or a slider. A terminal inside an editor isn't recognised as one, so Enter doesn't ask there. A prompt that takes
  one key without Enter ("Continue? y/n") can be answered by typing.
- **Apps that tell nothing of their fields** (some Electron apps, games) ask for text and for keys that type, as a field there may be a password's.
- **A new app asks once,** if neither the system's packages nor Flatpak put it there, and again when what it runs changes. A script that its script reads isn't looked at.
- **Files that run by themselves** (`~/.bashrc`, autostart, services) show a card with the changed lines when they change while an agent works, whoever changed them.
  After a no the old file is back and the new text is in `~/.local/state/skyarch/kept-aside`. Git hooks, settings of editors, browser profiles and
  `~/.npmrc` aren't watched.

### Passwords

- **Not recognised:** password prompts over ssh, in tmux and in terminals other than kitty, where only Enter asks; GTK 4 fields that hide their text without being marked,
  until there is text in them; a password typed after its prompt has ended.
- **One character can land in a password field without a card,** if a page moves the focus just as the key arrives. The rest is stopped.
- **What was typed as a password can't be typed on a command line** for the rest of that request. After a prompt that ended with text left over, the agent has to
  clear the line first.
- **Some shells show a leftover password on their line** (zsh did in a test). Another chat that looks at that terminal can read it until the line is cleared.
- **Typing beside a password field is slow,** as each character is checked: 6 to 33 ms in Firefox, far more in GTK 3 windows in the background.
- **Embedded frames, and text of several lines, in Firefox windows in the background** can't be filled in while the page has a password field.

### What a card says of a terminal

- Text that the agent typed before is listed when the terminal doesn't show all of it. The list goes by window, not by kitty tab, so something can be missing
  from it or listed though it is gone. Text pasted with the middle mouse button isn't known.
- A command taller than the terminal can't be shown in full, and the card says so. Inside ssh or tmux a line that is cut isn't noticed.
- Approving the closing of a terminal also covers the same program with other arguments. The card names what the shell started: for `sudo pacman -Syu`, "sudo".

## How the agent works in windows

- **It works behind the user's window** and on other workspaces, without taking the keyboard. It can't use clicks at a position, right clicks or drags on another
  workspace, and drags in a background window wait until mouse and keyboard rested for 10 s. In X11 windows a click uses the real pointer.
- **GTK 4 tells wrong places for its controls,** up to 33 pixels off, skyarch's Settings among them. Clicks by position go by what is drawn there. Some fields are refused,
  and the agent has to press Tab or click by position. The cause is in [reports/model-timing.md](reports/model-timing.md).
- **Qt windows in the background** may not take a shortcut, and the agent uses the menu. In Qt's save dialogs there it can't enter the file name.
- **GTK 3 apps send every key to an open menu,** so the agent types nothing in such an app while the user has a menu open in it.
- **GTK 4 windows in the background are asked for their focus** by giving them the keyboard for an instant. A key held down in the user's window stops repeating then.
- **A form can't be filled in where another window covers its fields,** and what is under the open Super+Space card can't be clicked.
- **Characters that aren't on the keyboard layout** go in through the accessibility interface, in one piece. Chromium refuses them. Qt's one-line fields lose their undo history.
- **The first text after picking a one-line field replaces what it holds,** later text is added. A page that rebuilds its field makes it a new one.
- **Chromium's own menus** are seen about 43 pixels off, so clicks by position are refused there.
- **What the agent opens stays behind,** with exceptions: a second window of the app that the user types in, and a question that comes more than 30 s after the
  agent's last action. A second window that the user opens by a command in a terminal can open behind.
- **An opened link can land in a window that another chat holds,** if the browser chooses the window. The agent is told, and has to go another way.
- **"Done" isn't checked** against what was done, except for a dialog that is still open and for installing, removing or upgrading where nothing happened.
- **The agent's pointer** shows where it clicks, not what it types. All chats have the same arrow. The user's own screenshots show it.
- **Workspaces:** the view follows the agent only if the request asks for that, in English. In another language "workspace 4" leaves the view where it is.
- **Small local models** follow instructions planted in what they read more often than large ones, and one deleted all that a request could have meant,
  each behind its card.

### Terminals

- Chat agents run commands in a window of kitty. "Allow for this request" covers listing, searching and reading in one folder; builds and tests ask each time.
  Harmless commands written with `*`, `~`, `cd`, `$HOME` or a loop ask too. What a command starts ends with it. skyarch's own agent has no such tool.
- Typing into the user's own terminal works in kitty with bash, or zsh with skyarch's settings, at an empty prompt of one line.
- The agent reads the end of kitty's screen: 3,000 characters, 60 lines for Claude Code and Codex. A `kitty.conf` without skyarch's `allow_remote_control`
  and `listen_on` lines turns that off, and it goes by pictures.
- Two windows of one kitty with the same title can't be told apart.

### Developer agents in the bar

- **In kitty** all of them show how they stand. **In other terminals,** VS Code's among them, Claude Code and OpenCode do. Codex, Pi and Antigravity only
  show that they run, with a small gray dot.
- **VS Code with several windows:** an agent in its terminal shows only while all of them are on one workspace.
- **VS Code as a Flatpak:** every agent in its terminal has only the gray dot, as skyarch can't be reached from the sandbox. VS Code as a normal package works.

## Chats

- **Every agent is told of the other chats,** whatever its model: what they were asked, which apps they use, and 160 characters of the answer, until 10 minutes after they
  end. So what a local model answered can reach a hosted one. **Open:** whether to tell only what a chat does and holds, without its words.
- **Closing a chat doesn't stop its request.** Only the emergency stop (Super+Ctrl+Backspace) surely does.
- **The emergency stop ends the agent, not what it had started:** apps, commands in a terminal and downloads go on.
- **If the shell restarts, the chats shown are gone,** while a running request goes on. If the daemon restarts, it doesn't know what was said before.
- **A failed request drops the conversation** in the agent, and the next one starts anew. Signing out does too.
- **A message to a working agent** reaches it between two steps, and doesn't answer a card. Short commands ("volume up") wait too, in such a chat.
- **Only a request of a chat can ask questions back.** `skyarch ask` and schedules get the question as the reply.
- **skyarch's own chats and cards are grey in agents' pictures.** `grim` in a terminal, and `skyarch screenshot` by a program that outlives its request, aren't covered.
- **The card hides when the user turns to something else,** but not at a touch, a scroll or a three-finger swipe while a request runs. An app opened by shortcut during a
  request opens under it.
- **Attachments:** a paste over 20 lines or 2,000 bytes becomes a tile. Links and folders are refused. PDFs go only to Claude Code, OpenCode and to skyarch's own agent with
  a model of Anthropic's or OpenAI's; Antigravity takes no picture in a message.
- **A skill set for a time when the agent is off** isn't made up for.
- **Workflows by name:** `/name` works only when typed; a workflow's `triggers` start it by voice, said alone. A skill's words count as the user's own. One without tools is turned on without a card.

## Agents and models

- **skyarch uses its own copy of each agent program,** one version each, which doesn't update itself. The user's own copy, its settings and sign-ins aren't used.
  Settings that an administrator made for the whole computer hold for both.
- **A chat's model never falls back to another by itself,** least of all from local to paid.
- **Costs are estimates** by price lists that are updated by hand. A request that was cut off shows "and more at an unknown price". There is no cap in money; after 200
  requests to an API model in one run the user is asked.
- **A turn may take 120 s at most,** whatever the effort.
- **An install of an agent can't be cancelled.**
- **Web search:** Claude Code and Codex use their makers' own search. The others search in the browser. Pages that need a sign-in or JavaScript, and PDFs, need a window.
- **What the agent did is logged** with web addresses, search words and skills' parameters, never with typed text or commands, only their length.
- **Claude Code:** its way of telling the plan's limits is experimental. It can use Claude only. **Open:** whether Anthropic counts a desktop that starts the user's own
  Claude Code as ordinary, individual use. It hasn't been asked.
- **Codex** lists no local models until it is signed in. It doesn't tell which tools its model has, so skyarch can't check that.
- **Pi and OpenCode** use Claude by API key only, as Anthropic doesn't let other programs use a subscription. skyarch turns off that they repeat a
  request to keep the provider's cache warm.
- **OpenCode:** a new chat takes some seconds longer, as its tools are checked first. Its free models are off. Its own service and organisations' addresses can't be used,
  as they can bring tools that no card covers; seven providers that need a download from npm aren't offered. Its database (`private/opencode.db`) holds
  traces of deleted chats until they are overwritten. skyarch doesn't rewrite that file, as the sign-ins are in it.
- **Antigravity** is confined with Landlock and needs Linux 7.2 or newer. It reaches port 443 of any computer, DNS, its own state, `/usr` and skyarch's tools. It can't read
  the user's files, but sees whether a known path exists, its size and dates, and can change its permissions, owner, dates and attributes. So can skills' tools. A seccomp filter
  would close that and isn't built. A program that it starts and that detaches itself can outlive the chat, confined as well.
- **Antigravity's terms** permit running it as skyarch does, but Google has suspended accounts for "third-party client usage". **Open:** how skyarch should deal with that.
- **Local models:** llama-server refuses web pages and takes only requests with a key, in `$XDG_RUNTIME_DIR/skyarch-llama/key`. It runs each loaded
  model in a second process on a random port that asks for no key; there is no option for it. Only one model fits at a time.
  Whether a model fits is judged by its files, the conversation and 6 GB for the desktop.
- **API models:** a key goes only to the address it was given for, and never over http:// to the internet. A computer at home needs its IP address or a name in `.local`.
  No key can be added without a running keyring, and the keyring answers every program of the user's. Pi and OpenCode have no effort slider for these models.

## Developer agents, own features and icons

- **A developer agent in a terminal follows its own rules,** not skyarch's cards. With "May use the desktop" it can use windows on its terminal's workspace, but not
  skyarch's settings. Antigravity can't have that.
- **Marks in the bar** come up to 2 s late. Agents behind tmux or ssh are gray or missing, Codex doesn't tell of helpers that still run, and any program called `pi` has Pi's logo.
  skyarch's package puts a hook for Claude Code in `/etc`, so its `/status` names managed settings.
- **The model for a developer agent** counts only for starts from the card. OpenCode 2 can't be started with one.
- **Temporary projects:** files that nobody read or changed for 30 days are deleted, but not while the project's agent runs.
- **Own features** are part of the programs, so switching one means a build of some minutes, which can't be stopped from the page. Four versions are kept. What is off is remembered by name.
- **Icon sets:** SVG files with filters, masks or parts used twice are refused; PNG works. Some open programs keep the old icon until they are opened again. How good drawn icons are depends on the model.

## Apps, packages and updates

- **Every install, removal and upgrade needs a key press.** Apps come from Flathub, for the user alone, or from Arch's catalogue. No AUR, and no command-line programs or libraries.
- **Installing from Arch upgrades everything too,** as Arch supports nothing else. Arch's news isn't read before an upgrade that the agent starts; Settings shows it.
- **`skyarch-pkgd` is under the GPL 3,** unlike the rest (MIT), as the `alpm` crate is. It is a program of its own. It runs with nearly all of root's rights, as packages' hooks need
  them, and stops working at a new major version of libalpm until it is rebuilt.
- **It refuses** to replace or remove what the system or skyarch needs, two packages that conflict, `XferCommand`, and settings in `pacman.conf` that it doesn't know. `pacman` in a
  terminal is the way then.
- **A failed hook counts as a failure,** and the message says what to run. If skyarchd ends while packages change, they are finished but nobody is told: look into `/var/log/pacman.log`
  before a restart.
- **After a full disk** pacman may stop with "exists in filesystem". `sudo pacman -S --overwrite '*' <name>` for that one package puts it right.
- **A hook that hangs** keeps the computer from being shut down. `systemctl poweroff -i` does it all the same.
- **An app's data stays** unless the request is just "remove X and its data", in English. A Flatpak app's data is deleted for good. That of an Arch app is found by
  name, so it goes to the trash, and folders that another program could have stay.
- **A maker's install script** can do what the user can, except as root. skyarch can't tell whether the address is the maker's: the card shows the host. What it installed isn't in the list of
  apps, and its updates are its own matter.
- **Popularity of apps** comes from GNOME's ratings (odrs.gnome.org), fetched as one file. **Open:** no explicit licence was found for that data.
- **Updates** are looked for once a day, every 3 days on battery, never on a metered network, and never installed by themselves. Apps installed for all users, or from elsewhere than Flathub, aren't included.
  None is marked as a security update, as there is no reliable source for ARM.
- **"Sign out to finish the update"** also comes when only a library that skyarch uses was replaced, which on Arch is often. An app that is open meanwhile, and services such as sound, may
  run with old libraries too: nothing is said of those.
- **Whether the start image was made** is known only of mkinitcpio, not of dracut or booster. If something in `/etc/mkinitcpio.conf` always gives an error, every kernel update counts as
  one that didn't finish.
- **An install or download keeps the computer from suspending by itself,** but closing the lid suspends.

## Windows and workspaces

- **Links and apps open on the workspace where they were clicked.** An app with a single window moves there. A file that Text Editor has open elsewhere shows as an empty window.
  Chromium browsers sometimes get a new window where a tab was expected.
- **Dialogs and second windows of apps that nobody just started** open on the workspace in view.
- **Notifications** have no sound, can't be turned off for one app, and are gone when you sign out or the shell restarts. An SVG picture in one isn't shown. If another program for
  notifications runs, such as mako or dunst, they show there until it ends.
- **Closing a window hides it for 20 s,** in which it goes on running, and Super+Shift+W (Command+Shift+W) brings it back. So an app asks about unsaved work only then. Its own close button
  closes at once.
- **A new window halves a tile that isn't in use,** the largest one. Until the focus changes, moving the mouse within the tile that was in use doesn't
  give it back: click there, or go to another window and back.
- **Hidden windows** (Super+M) come back beside the window in use, not where they were. The map of all workspaces leaves them out, as well as groups and Super+S.
- **Floating or tiled** is remembered per app, except for dialogs.
- **Shortcuts:** seven can't be turned off, only changed. An app can be put on a key, a command can't. A letter that the layout doesn't have does nothing.
  Without any left, delete `~/.config/skyarch/shortcuts` and sign in again. The installer always wants Super+Y.
- **A tap of Super opens the Apps menu,** so programs don't see that key alone.
- **The hand over buttons** comes 20 to 50 ms late, and not at all where an app doesn't tell enough: browser menus, X11 apps.
- **Default apps** go by file type, so a choice for `.py` also counts for others of its type.
- **Tray icons of old X11 programs** (XEmbed) don't show.
- **A bar at the left or right edge** by another program moves the card sideways.

## Screenshots

- Ctrl+Shift+3, +4 and +5 are taken from programs. An area is within one screen. A window's picture has no shadow.
- An app that takes one asks each time, and gets skyarch's chats and cards in grey. The first time the portal asks too, and remembers a no.
  After "Don't share" it gets nothing for 10 s, after three in a row for 5 minutes. The file is deleted after 10 minutes.
- A program outside a sandbox can start one by Hyprland's socket. It gets the picture only through the clipboard or the folder.

## Lock, idle and power

- **The lock screen is hyprlock,** not one of skyarch's own, as a mistake in a lock screen lets others in or keeps the user out. It is started again whatever ended it.
- **It looks like the login screen, with these differences:** no accessibility and power buttons, the arrow is only a picture (Enter unlocks), no blinking cursor, "Authentication failed" (hyprlock's words)
  instead of "Wrong password", and the field is on every display, as hyprlock can't move it when one is unplugged. The stars and the look stay as they were when it locked.
- **It is plain black** before the shell has run for some seconds, on a display that is plugged in while it is locked, and after hyprlock crashed or hung, until the user signs out
  (`$XDG_RUNTIME_DIR/skyarch-lock/crashed.conf`). A picture that is missing or broken leaves its place plain. An own `~/.config/hypr/hyprlock.conf` is used instead of all this.
- **Any program of the user's outside a sandbox can open it:** hyprlock unlocks at SIGUSR1, and Hyprland opens a lock whose program is gone when told to on its socket.
  Only a lock screen under another user would close that. The agent does nothing on a locked screen, and skills' tools and Antigravity can neither send signals nor reach the socket.
- **After a crash of the lock screen the desktop may show for up to a second,** without taking input: Hyprland draws the windows between the new one's request to lock and its first picture.
  A change to `onNewSessionLock` and `shallConsiderLockMissing()` in the patched Hyprland would close it.
- **After sleep the lock can be missing.** If hyprlock doesn't come up within 5 s of a suspend by the lid, the power button or a program, the computer sleeps unlocked. After waking
  the screens stay off for up to 10 s, but a key lights them, and if hyprlock never starts, the computer stays usable. A bar of Hyprland's says that it isn't locked.
- **A lock screen that hangs** needs a text console: Ctrl+Alt+F3 (with fn on a Mac), sign in, `pkill -9 hyprlock`; it comes back within half a minute. If it never does,
  `hyprctl --instance 0 eval 'hl.clear_crashed_lockscreen()'` opens the session. Sign out of the console afterwards.
- **Three wrong passwords** shut it for ten minutes, also for the right one (Arch's `pam_faillock`).
- **Defaults:** on battery the screen goes off after 5 minutes, locks after 10, suspends after 15; plugged in 10, 15 and never. A virtual machine never suspends by itself. Closing the lid suspends unless another
  display is on.
- **What keeps the screen on:** apps that ask Wayland, logind or `org.freedesktop.ScreenSaver`. A video in an XWayland window may not. Once locked, sound that plays
  doesn't hold off the suspend.
- **If it isn't known whether the screen is locked,** the agent works as if it weren't.
- **The power menu** closes apps first. Text on web pages that wasn't sent is lost in Chromium browsers. At the login screen a short press turns the computer off.
- **The password window** is the session's polkit agent, so no other can run beside it. It ignores the first 0.7 s of typing, holds the agent's keys while it is up, and starts anew after the screen was locked
  or a display was unplugged. It says when the agent seems to be behind the question; no such line proves nothing.

- **The login screen** has the computer's keyboard layout, and a US one to switch to: it can't read a person's settings. A computer switched off by holding the power button in the first two minutes there has the text login once.

## Voice and dictation

- **What is said is asked at once,** in the chat that was in front, without a chance to correct it. Super+Escape drops it before that. Over a minute it is only shown.
- **Approvals and questions can't be answered by voice,** as a video can say yes, too. They are announced without details.
- **"Stop" with the key stops everything.** Without it, only what was spoken, for ten minutes, and not for one to two seconds after a spoken answer or with a Bluetooth headset.
- **The recommended speech model is English only** and small. Others take a hundred languages, more slowly. One language at a time. Spoken answers are English only.
- **Speaking is off at first.** Turned on, it says about 400 characters of answers to spoken requests, whatever they are about, and no code, tables or links. Once an agent wanted to run
  a command in a chat, only harmless words of that chat's answers are said.
- **"Let me interrupt it" is off at first,** as skyarch then now and then takes its own voice for the user's: 2 of 80 in simulated rooms.
- **The microphone** shuts when the screen locks or goes off, and when the shell hangs for 6 s. Any program can ask skyarch to open it; the sign at the bottom shows that.
- **Memory:** models stay for five minutes. The library that speaks keeps about 60 MB each time, up to a limit of its own.
- **Not every key can be the talk key:** none that writes, or that programs or shortcuts use.
- **The voices** are made up: their publisher, Gradium, says that none is a recording of a real person ([gradium.ai/phonon](https://gradium.ai/phonon), read on 2026-12-27). Their licence is free (Apache-2.0).
- **Dictation** types nothing where an app doesn't tell which field has the keyboard, or if that changed meanwhile: the words are kept to copy. Chromium browsers need the flag that skyarch sets.
  Everything is one line. Undo takes several steps in Chromium, and does nothing in GTK 4's one-line fields.

## The terminal

- **kitty starts zsh** with skyarch's settings. `echo bash > ~/.config/skyarch/terminal-shell` goes back to bash. `$SHELL` stays, so tmux, Vim and scripts have bash.
- **A `~/.zshrc` of the user's replaces skyarch's settings;** `source /usr/share/skyarch/zsh/skyarch.zsh` in it keeps both. From `~/.bashrc` come PATH and exports, not aliases.

## Settings and look

- **Wi-Fi:** no VPN, company networks (802.1X) or WEP. **Sound:** at most 100 %. **Clock:** 24 hours only.
- **The agent can change what Settings can,** when asked. It leaves to the person: keys and sign-ins, approvals, pairing, new networks, downloads and what could lock
  them out; for those it opens the page. A change nobody asked for shows a card. Whether it was asked for is judged by the words of the request, so
  a page that asks for a change of just the setting the person speaks of gets through; "change it back" undoes it.
- **A display change goes back after 15 s** unless it is confirmed.
- **The keyboard layout** is the user's; the login screen and the console keep theirs until "Use it there too", and the console lacks some layouts.
- **Input methods** (Fcitx, IBus) need `GTK_IM_MODULE=wayland` in `~/.config/environment.d`, as GTK takes dead keys by itself.
- **Older GTK apps and Qt apps** may stay light in the dark theme.
- **Files** finds by name, not by content.
- **skyarch's windows are in English** whatever the system's language.

## Installing

- **The medium is for x86_64 with UEFI, Secure Boot off, a network and 24 GiB:** a whole disk, free space beside another system, or one partition. It has only been tried in virtual computers.
- **After an update of a library that Hyprland uses,** `pacman -Syu` can refuse until the patched Hyprland is rebuilt and published.
- **It starts only after the disk's name was typed and Super+Y held for 2 s on a real keyboard,** so no ordinary program, remote desktop or on-screen keyboard can start it. A plugin in Hyprland, on the
  running medium, could.
- **NVIDIA's driver** is offered for cards from GeForce GTX 16 and RTX 20 on, but **hasn't been tried with a real card**. If the screen stays black, the
  boot menu has a line that starts without it ([nvidia.md](nvidia.md)). Older cards run on nouveau.
- **`/etc/os-release` says `ID=skyarch`, `ID_LIKE=arch`,** for Arch's trademark policy. Scripts that look only for `ID=arch` don't recognise it.
- **The patched Hyprland reports the stock version;** `pacman -Q hyprland-skyarch` tells them apart.
- **After `passwd` the keyring still has the old password** and asks for it.
- **The first setup** can be skipped page by page, but the lesson on approvals comes back at the next login. The disclaimer comes at each login until it is agreed to; everything works without.
- **Firefox starts** with telemetry, studies, sponsored tiles and AI features off.

## Macs (Apple Silicon)

How to set one up is in [mac.md](mac.md), what was seen in [reports/first-mac.md](reports/first-mac.md).

- **Command is Super.** Closing is Command+W there and Super+C on a PC, as Command+C is copy to a Mac user's hands. Command+C does nothing. Option and Command are swapped in
  `/etc/modprobe.d/skyarch-keyboard.conf`.
- **Only the light sleep is used,** as the deep one restarts a 16-inch M1 Pro. It takes more of the battery than macOS. Wi-Fi is gone for some seconds after waking, as its driver is loaded anew.
- **The strip beside the notch stays black.** The charge limit is on or off. The Touch Bar shows F1 to F12.
- **Apps that Flathub has only for PCs** aren't found. A local model needs llama.cpp built there (`dev/mac/setup.sh models`).
- **The memory of a local model isn't shown,** as the graphics driver doesn't tell.
- **A three-finger swipe that starts a little up or down does nothing:** Hyprland takes the direction from its first 5 units.
- **Kernel errors don't show on the text consoles,** only in the journal, as a driver wrote over the login screen.
