# Own builds: a skyarch of your own beside the official one

Status: design and first small version, 24 December 2026.

People who installed skyarch can change its source with a developer agent of their choice, build it and use it. They can
always go back, and their changes come along through updates. The system agent hands the wish over and writes no code.

The usual way: they say it to the system agent, which hands the wish to their developer agent ("From a wish to the new desktop").

**In short**

- The packages stay as they are. An own build lies in the home folder, and **one link** says that it is chosen.
- The **official program decides at every start** whether it becomes the own one. Without the link everything is official.
- After an update the official version runs **at once**, until the changes are on the new one and the person said yes again.
- A build that doesn't start is left by itself, within a minute.
- Each change is one Git commit with a name and a reason. Updating is a `git rebase`.
- Settings, **Custom features** lists what was built and switches each on and off. What is off stays in the source.

## From a wish to the new desktop

1. **The wish** goes to the chat: "put a fox on the top bar". The agent calls `develop` with `skyarch` (docs/architecture.md, "The
   agents in the person's terminal"). If the build tools are missing, it says so in a sentence and has them installed first, as
   `ai.skyarch.BuildTools`: one card, and an administrator's password.
2. **The first card:** which developer agent, the wish, and that nothing is switched by it. After the yes the source is fetched if it
   isn't there, and the agent starts in a terminal. Its first words name the skill: `customize-skyarch`, or
   `update-skyarch` if the source or the chosen build is of the version before.
3. **The developer agent** follows the skill and asks its questions in its terminal. The chat says when it waits, and when the
   build is ready.
4. **The second card** is that of `skyarch own on`. The chat says what the person answered. If all starts anew for it at once,
   skyarchd holds back its reply, and so the restart, until the chat has said so (at most 30 s).

**Without the chat:** in the card's field for a developer agent, "skyarch feature" in the first menu (docs/architecture.md, "From the card"). The person started it
themselves, so there is no first card, and no chat that follows: the agent says in its terminal how it stands. Missing build tools are named in its first words. The
second card is the same.

**The one thing it may ask.** What a developer agent starts can't use skyarchd. One that works on skyarch itself may ask for this card,
and nothing else, on the socket only (`develop::may_ask`): it is known by its terminal's process, which is written down in
`$XDG_RUNTIME_DIR/skyarch/coding-terminals`, as skyarchd itself starts anew after the yes. Its answers count for nothing.
One started from the card is the person's own program and may ask as they may. With "May use the desktop" its commands are refused like any agent's, but for this card, and only
if the person chose "skyarch feature" for that start (`granted::is_for_skyarch`).

**After an update** that leaves the person's changes behind, the agent is told so with each request, and offers once for each
version to have them carried over (`own/offered`). Nothing starts by itself. skyarch's own loop has no `develop`, and isn't told.

## For whoever uses it

| Command | What it does |
|---|---|
| `skyarch own` | which version runs, what is different in yours, what waits |
| `skyarch own source` | gets the source of the installed version |
| `skyarch own build` | builds what is committed there, but for the features that are off; nothing is switched |
| `skyarch own features` | which features there are, and which are on |
| `skyarch own features --off NAME --on NAME` | builds the version with those that are on then, unless there is one, and uses it after a yes in the card |
| `skyarch own on` | use it, after a yes in the shell's card |
| `skyarch own off` | the official version, at once |
| `skyarch own update` | puts the changes on the version that was installed since |
| `skyarch own set-aside` | leaves out the change that doesn't fit, and goes on |

Settings, About shows which version runs and what is different in it, with a button for on and off, once there is an own
build. At the login screen the entry "skyarch, official version" (the power button's menu; F3 at the text login) switches off and starts.

## Features, on and off

*Settings, Custom features* (`skyarch-settings features`, `crates/skyarch-settings/src/features.rs`) lists what a developer agent
built: its name, what it does, where it is (in use, being built, not in use yet, off) and a switch. "Have one built" opens the
shell's card for a developer agent with "skyarch feature" (the shell's action `change-skyarch`), as the page Skills does for a skill.

**What a feature is.** The commits whose message ends with the same line `Feature: <name>`, which the skill has the developer
agent write. One without it, as all from before, is a feature of its own by its first line. Capitals don't count.

**Off is not gone.** The branch `mine` always has everything. What is off is a list of names, `own/features.json`: commits
get other hashes with each update, and names stay. So what is off goes along through updates, is put right there
like the rest, and comes back with the switch. If a developer agent gives a feature another name, that is on.

**Switching** (`skyarch_own::features`, `Source::without`):

1. Git puts the commits that are on after each other again, without the others, only in its store (`git merge-tree`,
   `git commit-tree`). No branch and no file of the source changes, so nothing there can be lost or left half done,
   also while a developer agent works in it. What isn't committed is in no build.
2. The same choice gives the same commit each time, as its times are those of the original commits. The build is named
   by it, so one that is kept is found again, and there is nothing to wait for.
3. Otherwise that commit is put into `~/.cache/skyarch/own-checkout`, and cargo builds it there. It is always built there, never
   in the source: cargo goes by the files' times, and would take what it made in one folder for the other's.
4. Only when it is built is the list of what is off kept. Then comes the card of `skyarch own on`, as always. A no
   leaves the version in use as it is, and the page offers "Use it" for later.

With everything off there is nothing to build: that is the official version, at once and without a card (`skyarch own off`).

**When it doesn't work, all stays as it was.** Where Git can't leave one out, as another changed the same lines after it, the
page says "B builds on A" as soon as the switch is moved, before anything is built. That a feature only uses
something of another shows when it is built: the page then says without which one it couldn't be built. What cargo said
is in `own/build.log`.

The page gathers the switches first and has one button. The official `/usr/bin/skyarch` does the work, in a process group of its own,
so it goes on when the window is closed. Only one build is made at a time: `own/building.json` is locked while it goes on, says which
features are in it, and also shows on the page what a developer agent has built itself. The system agent can't use the page, like that for skills
(its title begins with "Settings: ").

**After an update** the page says that the features aren't in the new version yet, with a button that opens the card for a
developer agent, whose first words then name `update-skyarch`. The switches wait until that is done. A change that was
set aside is listed as one that doesn't fit.

**Removing** isn't on the page. Off costs nothing but the work of carrying it along, and removing would change the source
under a developer agent's hands. Who wants something gone tells a developer agent; the skill says how.

## Where everything is

| Where | What |
|---|---|
| `/usr/share/skyarch/source` | which source the installed version is: the repository, the whole commit, the version. In the package |
| `~/.local/share/skyarch/own/source` | the source: a Git repository. Branch `mine` is the installed commit and one commit for each change |
| `…/own/builds/<commit>/` | a build: `bin`, `schemas` (the programs' settings), `patches` (each change as a file), `build.json` |
| `…/own/on` | the link to the chosen build |
| `…/own/features.json` | the names of the features that are off |
| `…/own/building.json`, `not-built.json`, `build.log` | what is being built now; why the last switch came to nothing; what cargo said |
| `…/own/went-back.json`, `failures` | why it went back by itself; when its services failed lately |
| `~/.cache/skyarch/own-target` | what the compiler keeps for the next time. May be deleted |
| `~/.cache/skyarch/own-checkout`, `.index` | the files that are built, beside the source. May be deleted |

**The exact source.** The package writes the whole commit into `/usr/share/skyarch/source`, which only an administrator
can change and pacman checks. `git fetch --depth 1` gets that one commit. Its name is a hash of all that is in it, so
Git accepts nothing else, wherever it comes from. Releases are built from commits on `main` of
the public repository, https://github.com/lutrarutra/skyarch, and each has a tag there ([release.md](release.md)).

## Which version runs

**The first thing `skyarchd`, `skyarch-shell`, `skyarch-settings`, `skyarch-open-link` and `skyarch` do** is to look
whether an own build runs, and to become its program of the same name if so (`skyarch_own::hand_over`, an `exec`). That
needs all of these:

1. they are the installed ones in `/usr/bin` (a development build of `cargo xtask deploy` is left alone);
2. the link `on` leads to a build;
3. that build was made from **exactly the installed commit**;
4. this session's Hyprland was told of own builds when it started.

The process stays the same one, so systemd, the approvals and the screenshots, which go by the service's main process,
notice nothing. `skyarch own …` itself is always the official program.

**Why not drop-in files for systemd?** They were the first idea: `skyarchd.service.d/own.conf` with another `ExecStart`.
But they reach only the two services, not the settings, the link opener or the command line. They would have to be
taken away again when something goes wrong or an update comes. The exec has nothing to clean up, and what decides is
always the packages' own code.

**The fourth condition** is there because Hyprland lets a program see the screen by its path, and reads who may only when it
starts. `skyarch.lua` looks once for each start of Hyprland whether a build is chosen, notes the answer beside Hyprland's
sockets, and lets `own/builds/<any>/bin/skyarchd` see the screen only then. So the **first** switch counts from the next
login; between builds, and back, it is at once. Without an own build nobody has that permission.

**The message that a login is needed** (the shell's `login.rs`). Where a switch counts only from the next login, the shell says so in
a card at the bottom left: "Log in again to use your custom features", what is on or off now, "Later" and "Log out…". It stays until
the person answers it, as a build takes minutes and a short message would be missed.

- *Whoever switched:* skyarchd after the yes, and `skyarch own off`, tell the shell with an event of Hyprland's
  (`skyarch-own chosen`). The event carries nothing: the shell reads for itself what is chosen (`Places::runs`).
- *Once for each switch:* only if another build is chosen than when the shell last looked. A shell that starts takes what is chosen as
  known. If the switch is taken back, the message goes.
- *"Log out…"* brings up the power menu's own question, and nothing else. The page Custom features has the same button, by way of
  skyarchd (`LogOut` of `ai.skyarch.Updates1`), which takes it only from skyarch's own windows.
- *It is on the layer `skyarch-login`,* under approvals and under what is in full screen, and never has the keyboard. As with all of the
  shell's layers the agent can't click there, and its pictures have a plain area in that place.

*What this costs:* while an own build is in use, a program that runs as the person could replace the build's file and see
the screen without being asked. The official file can't be replaced like that. A bind mount over `/usr/bin/skyarchd`
would hide this, not solve it.

## When a build doesn't work

| What happens | Who notices | What follows |
|---|---|---|
| A program can't be started at all | the hand-over: the `exec` fails | the official program goes on, and the watch below leaves the build |
| It crashes again and again | `ExecStopPost=skyarch own ended`, which systemd runs after every end with its result. Three failures in two minutes | official; the service's next start is that already |
| It runs, but doesn't answer or shows nothing | `skyarch-own.service`, at each login and switch: within 40 s the daemon has to answer and the shell to have something on the screen, both from the build, and to stay for 5 s | official, both services start anew |
| The build was deleted, or can't be read | the hand-over | official |

Going back takes the link away, which works on a full disk too, writes down why, and has **Hyprland** say it, since the
shell may be what is broken. Settings and `skyarch own` say it until a build is chosen again. Stopping the agent with the kill
switch is no failure.

What isn't noticed: a build that starts well and is unusable, such as a bar without buttons. For that there are the
command, the login screen's entry and a text console.

## Choosing one takes the person's yes

`skyarch own on`, whoever runs it, has skyarchd ask with a card, as turning on a skill does: only a key press or a click of
the person's counts (tier 2). It lists the changes and what each is for.

**A second card** comes if a change touches what keeps the person safe:

| Words on the card | Files |
|---|---|
| what skyarch asks you for | policy, approvals, their cards, whatever asks before it acts |
| how it handles your passwords | polkit, the password window, password prompts, keys |
| what agents can reach | the confinement, tools of skills, who gets pictures, the audit log, the bus |
| which code of others is in it | `Cargo.lock`, where a library is new in it or another version |
| the way back to the official version | `skyarch-own`, the services, this list |

The list is Git attributes (`skyarch-guard` in `.gitattributes`), read **from the official commit**, so a change can't take
its file off it. It goes by files: a harmless change in one of them warns too, and a harmful one elsewhere isn't seen.

This keeps an agent from switching quietly. It is no wall against a program that runs as the person and means harm: that
one can write the link itself, as it can change anything in the home folder.

## Updates

1. pacman installs the new official version. Nothing asks about own builds, and no hook is needed.
2. From the next start of each program the official one runs, as the build is for another commit. Security repairs
   therefore work at once.
3. Settings and `skyarch own` say that the changes aren't on it yet.
4. The person has their agent follow the skill `update-skyarch`: `skyarch own update` fetches the new commit and does
   `git rebase --onto <new> <old> mine`. It says of each change whether it fits, is in the official version now, or doesn't
   fit and in which files.
5. One that doesn't fit is solved in the usual Git way, or set aside on a branch `waiting/<name>`. The others go on.
6. `skyarch own build`, and `skyarch own on` with a new yes.

The branch as it was before stays as `refs/before/<new commit>`. The two latest builds beside the chosen one are kept too.

## The two skills

`config/own-builds/skills/`, in the form that Claude Code, Codex and others read. `skyarch own source` links them to where
these look (`.claude/skills`, `.agents/skills`), without Git counting that as a change.

- **customize-skyarch:** what never to do (answer the card, loosen safety unasked, touch the system), what can be changed,
  and the way: say what will be done and ask, change, test, commit with a reason, build, look at it, ask, switch.
  `dev/own/box.sh show <build>` is for the looking: a desktop of its own in a window, with that build and an empty home
  folder.
- **update-skyarch:** reading both sides of a conflict, keeping the official side where it is about safety, looking again
  at changes that did fit, and telling the person before switching.

They are none of the three kinds that Settings, Skills has. More guides for developer agents are in `config/coding`: for
writing such skills, and for drawing icons for the apps.

## What a build needs

Measured on the MacBook (M1 Pro, 16 GB) with two compilers at a time, the parts from others already fetched:

| | |
|---|---|
| Time, the first build | 5 min 22 s |
| Time, again after an update that changes little | 24 s |
| Memory at its highest | 2.5 GB, all compilers and linkers together |
| Disk for the compiler's leftovers | 1.8 GB |
| Disk for one build, and for the source | 78 MB, 19 MB |

`skyarch own build` therefore wants 4 GB of free memory and 5 GB of disk, starts another compiler for each 2 GB more, and runs
at a low priority. Without that it says what is missing, and builds nothing. The package's own build optimizes across all
crates (LTO), which takes far more time and memory; an own one leaves that out.

Packages: `rust` or `rustup`, `git`, `cmake`, a C++ compiler and what the crates link with. What is missing is
named with the `pacman` line for it, which the person runs.

## What was tried

24 December 2026, on the MacBook, boxed in with `dev/own/box.sh`: the files of the packages as `/usr`, an own home folder, an
own systemd and bus, and Hyprland in a window. The session around it was left alone. Nobody was there to answer the
card, and a script must not, so in the tests the link was made by hand in the box's home folder where the person's yes
would make it.

| Tried | Seen |
|---|---|
| `skyarch own source` | the commit of the installed version, the skills linked, `git status` clean |
| A build without a change, with something uncommitted, with a change without a reason | refused, each with what to do |
| A change to the top bar (the clock tells the week), committed with its reason, `skyarch own build` | built from nothing in the box; the bar then says "Thu 24 Dec · 19:41 · week 52" |
| Choosing a build for the first time | "starts when you log in again", the official one ran on; after the next start both services ran from the build, and pictures of the screen worked |
| `skyarch own off` | both official at once |
| A bar that crashes at its start | left after 4 s. The official bar was there, and Hyprland's message over it |
| A build without `skyarch-shell` | left after 41 s; the official bar ran all the while |
| A daemon that starts and never answers | left after 40 s |
| The kill switch two seconds after a switch | the build stayed chosen, the agent stayed stopped |
| The card | shows the changes and their reasons, in dark and light. Left without an answer, nothing was switched |
| An update to a made-up 2.0 while the own build was in use | from the services' next start both were official. Settings says why |
| Built again on the newer version, and chosen | both services from the new build |
| A made-up 2.0 that changes other lines of the same file | both changes fit |
| A made-up 3.0 that changes the clock's line | the change that doesn't fit is named with its reason and its file; no build is possible meanwhile, and the official version runs |
| … set aside | on `waiting/the-clock-tells-the-week`, the other change is on 3.0 |
| … solved by hand, then `git rebase --continue` | both changes on 3.0, with the official new form of the clock |

The entry at the login screen was seen in tuigreet's own mock-up (`tuigreet --mock`, in the box): F3 lists "skyarch,
official version" beside Hyprland's. The real login screen was left alone.

The second card was looked at with a daemon made for that alone, which leaves out the first card, as nobody was there to
answer that. Its words were made clearer after that.

### Features on and off

25 December 2026, in a Hyprland of its own with a home folder, bus and runtime folder of its own, real clicks from a virtual
pointer, and three made-up features, one of two commits. In place of cargo a stand-in gave programs that were there
already; which files are built was tried with the real cargo and tiny programs (a test in `features.rs`). systemd was a stand-in
too, so the services weren't started anew. A made-up note told the session of own builds, as after a login.

| Tried | Seen |
|---|---|
| "Build it", then a no in the card | "Your version is ready, but not in use", with "Use it" |
| Then a yes, and a new session | from the next login; then the bar and the settings run from the build, all three "In use" |
| One off, built, and a yes | "Off", the others stay in use. On again: that version is there already |
| A build that fails | says without which feature, the switches are back, the version in use runs on |
| A feature that changed the same line as another | the page says on which one it builds as soon as that is switched off; there is no button to build |
| A change that isn't committed, meanwhile | the page says that something is being worked on; the source's files, branches and status stay the same |
| Closing the window while it is built | the build goes on, and the card comes |
| "Have one built" | the shell's card, "What should be different in skyarch?" |
| The source on an older version, and no source | "Bring them over"; the empty page |

### The message that a login is needed

25 December 2026, in the same kind of desktop, with real keys for the card and real clicks for the message.

| Tried | Seen |
|---|---|
| "Build it" in Settings, the window closed meanwhile, a yes in the card | the message, with the three features |
| `skyarch own features --off`, `skyarch own on` | the message, with what is off or on |
| `skyarch own off`, or all features off | the message goes |
| The event again, the same build chosen again, the shell started anew | no second message |
| "Later"; "Log out…" there and on the page | gone; the power menu's question, which was cancelled |
| A window in full screen | it covers the message, which is there again afterwards |
| The own version in use, one feature off, then the official one | at once, without a message |

Not tried: a real logout from it, the switch from the chat or by a developer agent (both end in the same call of skyarchd), two screens, a screen reader.

### From the wish to the desktop, in one go

25 December 2026, `spikes/yours-joined/box.sh`: the packages' files in a box without a network, Hyprland on a display that
nobody sees, and a keyboard on that display as the person, so that the real key answers the real cards. Pi was the system
agent. Its model and the developer agent were stand-ins: the model did what skyarchd's words tell it, the developer agent the
steps of the skill with a change it knew.

| Tried | Seen |
|---|---|
| "I want to see the number of the week in the clock on the bar", in the chat | the card, the source fetched, the terminal with the skill's name; the chat says that an answer is waited for there |
| The build, then the yes in the terminal and on the second card | the chat says that it is ready, and that it starts at the next login; then the bar says "week 52" |
| `skyarch own off` | both services official |
| The developer agent runs `skyarch settings`, `observe`, `screenshot`, `skyarch-shell --approve`, and answers the card on the bus | all refused, the card waited on |
| A made-up 2.0, with the own version in use | nothing begins by itself. The chat offers once to bring the change over, and not again with the next request |
| "yes, bring it back" | the skill `update-skyarch`, the change fits, a new card; the chat says that it starts now, both services start anew from the build, and the terminal goes on |

### With developer agents that had only the skills

Fresh Claude Code agents that knew the wish in a sentence, where the source is, how to run something in the box, and what
they must not touch. They were given no hints on the code. A helper played the person: it said yes to a plan and to
"shall I switch?". Nobody answered a card, as no script may: the helper made the link by hand where a yes would have.

| The wish | How it went |
|---|---|
| "Put a small fox on the top bar that sleeps when the agent is idle and runs when it works." | First try, 3 files. About 45 minutes, most of it waiting for other builds, and 150,000 tokens. It didn't say first what it would do. |
| "Make the wallpaper show the real weather: rain, clouds and snow." | First try, 6 files. About 30 minutes and 200,000 tokens to the first switch, then one repair. It asked first who may be told the place. |
| Version 2.0 comes: "skyarch was updated, and now my fox and my weather are gone. Can you bring them back?" | First try, about 6 minutes and 130,000 tokens. Both fit. It looked at both in a test desktop, and at what is new in 2.0. |
| Version 3.0 comes, which moved the part of the top bar where the fox is: "… gone once more. Please bring them back." | First try, about 5 minutes and 110,000 tokens. It kept the official change whole and put the fox into the new place. |
| "Remember what I copy. Put an icon in the top bar that shows the history, and let me click anything in it to copy it again." | On plain skyarch. First try, 11 files. About 25 minutes and 285,000 tokens to the card, then one repair: 40 minutes, nearly all of it waiting for other builds, and 13 files in the end. |

So none of the five needed a second agent, and nobody had to help with the code. All asked before switching, gave reasons,
tested, didn't switch by themselves and left the card alone. Five runs of one kind of agent are few, though.

The clipboard's agent said its plan before it wrote anything. By itself it had thought of pictures with a preview, long
text cut to two lines, the keys, the light look, removing one or all, a limit (50 things, 64 MB), leaving out what a
password manager marks as secret, hiding the list from the system agent, and giving way to the cards. It asked one
question, whether the list may stay after a log-out, and advised against it. What had to be asked for: a picture copied
in the picture viewer, which hands over only the file, showed as a name, and it was tight below a picture.

Looked at with Firefox, the text editor and the picture viewer: a sentence, a link and a picture are in the list, the
clicked one is pasted, a secret (`wl-copy --sensitive`) stays out, and a new login starts with an empty list. Eight
pictures of 2500 × 1600 took about 50 MB, and the shell 5 ms of the processor a second with the list closed. A card isn't
covered by the open list. In the box a copied JPEG file still shows as a name: the confined helper that makes previews
can't read its libraries there. The agent saw it work with that one obstacle taken away; nobody has seen it on a real
installation.

What the runs changed in the skills and in `skyarch own`:

- There was no way to see a build before switching: now `dev/own/box.sh show`, and `screen` for one as sharp as the person's.
  In that desktop the second agent found three faults of its own, and later a fourth.
- The card showed names of files to the person, as the reason was also meant for the next agent. The reason is for the
  person now, and the rest goes into the code.
- A library that skyarch has already, used in one more place, was warned of as other people's code. Now only a new one is.
- The skill says what moving over the whole screen costs, that a build brings its own settings, to test in the folder of the
  builds (or everything is compiled twice), and that `skyarch own on` waits for the card.
- After an update `skyarch own` says when a build for the new version is ready, and `skyarch own update` says when the
  skills themselves have changed.

- The clipboard's run: the skill says how to click in the test desktop, what an answer of a stand-in model looks like, how
  a new panel is hidden from the system agent, and to ask before something of the person's is kept. `box.sh` no longer
  ends another program that has got the number of a desktop that is gone.

What the weather costs is still a third of a processor core while it rains on a large, sharp screen, by the agent's own
estimate. It asks only a stand-in with made-up weather. A real service would learn the city's place to about 10 km, the
internet address, and when the computer is on.

### Not tried

The entry at the real login screen, real packages updated by pacman, the build tools installed from the chat, the source and
libraries fetched over the internet, developer agents other than Claude Code's, the handover to a real one, and a computer other
than this one. The clipboard: an update of skyarch, a real password manager, two screens, and a screen reader.

## Not in this version

- Hyprland, its settings and shortcuts, the lock screen and `skyarch-idle`, packages, anything with root's rights.
- A question "does it look right?" after a switch, that goes back without an answer.
- Compiled builds from somewhere else. Sharing patches. Add-ons that need no build.
- The setting files of the packages (`config/`), but for the programs' settings: a change there has no effect yet.

## Open questions

1. After an update, may the own version come back by itself when all changes fit and none is about safety? Now it always
   asks again. That is the safe way, and one more thing to do after each update.
2. Is it fine that the first switch counts from the next login? The other way is to let own builds see the screen in every
   session, for those too who never made one.
3. Should a switch ask "does it look right?" and go back without an answer, as the display settings do?
4. The entry at the login screen turns the own version off for good. Or only for that one time?
5. The setting files, Hyprland's above all, are what many will want to change first, and they need no compiler. Should
   they be next?
