---
name: update-skyarch
description: Put this person's own changes to skyarch on the version that an update has just installed, solving what conflicts. Use it when skyarch was updated and `skyarch own` says that their version was made for another one.
---

# Put the person's changes on a newer skyarch

skyarch was updated, and the official version runs: updates, with their repairs for security, never wait for anybody's
changes. Your work is to bring the person's changes to the new version, and then to ask whether to switch.

What the skill `customize-skyarch` says you never do holds here too. Above all: never answer the card, never loosen what
asks them before something happens.

## How

1. `skyarch own` says what runs and which changes there are. `git status` has to be clean. Commit nothing that you don't
   know: ask the person.
2. `skyarch own update` gets the new source and puts the changes on it, one after the other (a `git rebase`). It says of
   each: `fits`, `in the official version now` (it isn't needed any more), or `DOESN'T FIT`.
   What the person switched off (`skyarch own features`) comes along like the rest and stays off. Leave the line
   `Feature: …` at the end of a message as it is: it is remembered by that.
   These skills may be other ones in the new version. If it says so, read them again.
3. **For one that doesn't fit:**
   - Read what it is for, in the message, and what the official version changed there: `git log -p -1 REBASE_HEAD` is the
     person's change, `git diff` the conflict.
   - Solve it so that it still does what it is for **and** the official change is kept whole. If that one repairs
     something in safety, or you can't tell, the official side wins.
   - `git add` the files, `GIT_EDITOR=true git rebase --continue`, then `skyarch own update` again.
   - If it can't be solved well, or the wish makes no sense any more: `skyarch own set-aside`. The change waits on a branch
     of its own, the others go on, and you tell the person.
   - To give everything up: `git rebase --abort`. Nothing is lost, and the official version runs on.
4. **Look at every change again,** also at those that fit: Git compares lines, not what they mean. Then test the crates
   that were touched, with the builds' own folder: `export CARGO_TARGET_DIR=~/.cache/skyarch/own-target`, then
   `cargo fmt -- --check`, `cargo test -p <crate>` and `cargo clippy -p <crate> --all-targets`, with `-j 2` where the
   computer has 16 GB of memory. If a change's message has words that say nothing to the person, such as names of
   files, give it better ones: they read it on the card.
5. `skyarch own build`, in the background, and read what it lists, `CAREFUL` above all.
6. **Look at it yourself:** `dev/own/box.sh show <build>` starts a desktop of its own with that build, and
   `dev/own/box.sh run skyarch screenshot "$PWD/target/own-show/seen.png"` takes a picture. Does each change still do
   what it is for, and is what is new in the official version there too? (Its agent has no model: `customize-skyarch`
   says how to see it work.) Repair what isn't right in its commit. `dev/own/box.sh down` ends it.
7. **Tell the person** in a few sentences: what the update brings where their changes are, which fit, which you had to
   change and how, which wait. Ask whether to switch, with the picture. Only after their yes run `skyarch own on`, in the
   background: it waits until they have answered the card on their screen. If they say no there, or don't answer, nothing
   is switched.

The source as it was before is kept: `git for-each-ref refs/before`.
