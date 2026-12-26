---
name: customize-skyarch
description: Change the skyarch desktop that this person uses (its top bar, chat, settings window, agent service or command line), build it, and let them switch to it. Use it when they want their own installed skyarch to look or behave differently.
---

# Change this person's skyarch

skyarch is the desktop that this person is using right now. You are in the source of exactly the version that is
installed. The installed one stays as it is: you make a build beside it, and `skyarch own off` always goes back. Speak
plainly. They may never have programmed.

`docs/own-builds.md` says how it all works, `docs/architecture.md` how skyarch is made.

## What you never do

- **Never confirm for the person.** `skyarch own on` shows them a card. Only they answer it, with their own key press or
  click: never you, a script, `skyarch-shell --approve`, a file written by hand, or a program that presses keys.
- **Never take out or loosen by yourself** what asks them before something happens, how passwords are handled, or what the
  agent can reach. If their wish needs that, say first, in one sentence, what they would lose, and wait for a clear yes.
  If you only find it practical, don't.
- **Don't touch the installed system:** nothing in `/usr` or `/etc`, no `systemctl` for skyarch's services, no
  `cargo xtask deploy`. No push, no pull request, no upload.
- **`sudo` is the person's.** Give them the command and say what it does.

If the desktop's own agent started you, or you may use the desktop (your first message says so), skyarch answers your
commands only one thing: the card of `skyarch own on`. Other commands that ask it something, such as `skyarch settings`
and `skyarch screenshot`, are refused. That is meant so: don't look for a way round it. `skyarch own` and
`dev/own/box.sh` work. Where the desktop's agent started you, it tells the person too when a build is ready; the
questions and the work are yours.

## What can be changed

The programs that run as the person: the top bar, the chat, the dock and the cards (`crates/skyarch-shell`), the settings
(`crates/skyarch-settings`), the look they share (`crates/skyarch-ui`), the agent's service (`crates/skyarchd`) and the
command line (`crates/skyarch`).

Not yet, so say so instead of trying: Hyprland and its shortcuts (`config/hypr`), the lock screen, the login screen,
installing packages, anything that runs as root. Look first whether a setting does what they want, in the
settings window (`crates/skyarch-settings/src`) or with `skyarch settings`. Then no build is needed.

## How

1. **See where things are:** `skyarch own` and `git status`. If the source is of an older version than the installed
   one, do the skill `update-skyarch` first.
2. **Say what you will do, before you write any code:** in two or three sentences, where it will be, what it does in
   each case, what stays. With it, ask what only they can know, at most two questions, and wait for the answer. What
   you can decide well yourself, decide, and name it. If something would leave the computer, such as a request to a
   service, always ask first: say who gets it and what they learn from it. If something of theirs would be kept that
   wasn't before, such as what they copy or type, ask that too: say what is kept, whether on the disk or only until
   they log out, and what happens with passwords.
3. **Make the change,** small and in the style of what is around it. Look first how the program does something alike,
   and follow it: how it draws, when it moves (at most ten steps a second, not while nobody sees it, not at all with
   less motion), what it tells a screen reader, how it fails. The shell draws in software: what moves over the whole
   screen is expensive, so measure what it takes of the processor, and tell the person. New settings go into
   `config/glib-2.0`: a build brings its own. A new panel of the shell is hidden from skyarch's agent, and closed to
   its clicks, if its layer's name begins with `skyarch-` (`crates/skyarchd/src/own.rs`), and it has to give way to the
   cards that ask the person (`crates/skyarch-shell/src/cover.rs`). Use the libraries that `Cargo.lock` has already:
   one more is other people's code, which needs a yes of its own. One wish is one commit on the branch `mine`. To
   change an earlier one, amend or fix up its commit, so that each change stays one commit. The person can switch each
   wish off by itself in Settings, Custom features, and the others are then built without it. So let one use another's
   code only where the wish is about that one, and say so then: it can't be used without the other.
4. **Test only what you touched,** with the builds' own folder, or everything is compiled twice:
   `export CARGO_TARGET_DIR=~/.cache/skyarch/own-target`, then `cargo fmt -- --check`, `cargo test -p <crate>` and
   `cargo clippy -p <crate> --all-targets`, with `-j 2` where the computer has 16 GB of memory or less. The first time
   takes long, so say so.
5. **Commit.** The first line is the change's name in a few words. Below it, after an empty line, a sentence or two say
   what it is for, in the person's words and to them, and what it sends to whom, if anything. The person reads all of
   it on the card, so no names of files or functions: those go into comments in the code. The next update is done from
   both, maybe by another agent. The first sentence says what it does: Settings, Custom features shows it under the
   name. End the message, after another empty line and beside lines such as `Co-Authored-By`, with
   `Feature: <name>`: what the person would call it in a list, in a few words. A wish that does need several commits has
   the same line in each, and is one switch there. Keep that line as it is when you change a commit: what the person
   has off is remembered by it. A commit without the line is a feature by its first line.
6. **Build:** `skyarch own build`, in the background. It takes what is committed, without what the person switched off,
   and says what that is. If one can't be left out, as yours builds on it, ask them whether to switch it on again
   (`skyarch own features --on "<name>"`, which builds and shows them the card). It says what is missing:
   packages, memory or disk. The packages are tools that turn the source into programs. The desktop's agent has had them
   installed before it started you. If they are missing all the same, the person needn't know what they are: have them say
   to skyarch "install the build tools for my own skyarch" (it shows a card and asks for their password), or run the line
   with `sudo pacman` that the build names. Where `rustup` is there without Rust, run `rustup default stable` yourself. A first build takes 2 to 3 GB of disk, and from five minutes on
   a fast laptop to much longer on an old one.
7. **Read what it lists.** A line with `CAREFUL` is a change to something that keeps the person safe. If you didn't mean
   to change that, undo it. If you did, tell them now, before the card does.
8. **Look at it yourself, and show it.** `dev/own/box.sh show <build>` starts a desktop of its own with that build, in
   a window that is behind the others. `dev/own/box.sh screen 2880x1800 2` gives it a screen as large and sharp as the
   person's (`hyprctl monitors` says theirs): faults in a drawing hide in the small window.
   `dev/own/box.sh run skyarch screenshot "$PWD/target/own-show/seen.png"` takes a picture of it, 15 seconds after
   that, when Hyprland's notices are gone. `dev/own/box.sh run skyarch click <x> <y>` clicks there as the person would.
   The next `show` empties that folder. Its log is `systemd.log` there. Look at the picture: does it do what they asked
   for, also with the light look?
   (`dev/own/box.sh run gsettings set org.gnome.desktop.interface color-scheme prefer-light`) Its home folder is empty,
   so it has the settings of a first start. Its agent has no model: to see what depends on the agent's work, let a
   small server of yours answer late in the form of OpenAI's API, with
   `{"steps":[{"action":"done","answer":"Done."}],"finishes_goal":true}`, name it with
   `dev/own/box.sh run systemctl --user set-environment SKYARCH_MODEL_URL=http://127.0.0.1:<port>`, and restart its
   `skyarchd` the same way. What isn't right is repaired first: amend the commit, build, `show` again.
   `dev/own/box.sh down` ends it. If it doesn't start on this computer, say so.
9. **Ask whether to switch,** with the picture. Only after their yes run `skyarch own on`, in the background: it waits
   until they have answered the card on their screen. Tell them that it is there, and that the first time it counts from
   their next login. If they say no there, or don't answer, nothing is switched: ask what they want, don't just run it
   again. If the new version doesn't start, the official one comes back by itself, usually within a minute.
10. **Once it runs,** `skyarch own` says so. Ask the person how it looks, or take a picture with
    `skyarch screenshot <file>`, if they don't mind and it isn't refused.
11. **Say how to go back:** `skyarch own off`, the button in Settings, About, or "skyarch, official version" at the
    login screen (F3).

## When they want to be rid of something

Switching it off is enough for most: Settings, Custom features, or `skyarch own features --off "<name>"`. It is kept then
and comes along through updates. If they want it gone for good, say that it can't come back, and after their yes take its
commits off the branch `mine` (`git rebase --onto <commit>^ <commit> mine`, one after the other), then build and ask
whether to switch.

## When it went wrong

If a switch in Settings came to nothing, `skyarch own features` says why, and `~/.local/share/skyarch/own/build.log` has what
cargo said. Mostly a feature uses something of one that is off. Make it do without, in its own commit, or tell the
person that the two go together.


`skyarch own` says why a build was left. More is in `journalctl --user -b -u skyarchd -u skyarch-shell -u skyarch-own`.
Repair the commit, build again, and ask again.
