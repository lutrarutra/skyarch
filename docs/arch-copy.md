# A tested copy of Arch

Arch changes all day, and has no versions. When it takes a new version of a library, such as `libhyprgraphics.so.8` after `.7`, skyarch's own
packages that were built for the one before don't fit any more, until we have built them again. In between, an update was refused and nothing could
be installed anew. Holding back one package doesn't help: the rest of Arch is already built for the new one.

So skyarch keeps a copy of Arch, with a list that only goes forward to an Arch that skyarch was tried with. Usually that is a day old.
**Turned on on 2026-12-30** for Macs and PCs: both lists were filled, tried and tested that day. The steps, and how to turn it off: [Turning it on](#turning-it-on).

## One list

The list is called `tested`, one for each kind of computer. It has all packages of Arch *and* skyarch's own:

```ini
[tested]
SigLevel = Required
Server = https://r2.skyarch.ai/arch/$arch
```

That is the heart of it. Arch has a list for each repository, and skyarch had one more; whoever asked between two of them being replaced got an Arch
and a skyarch that don't fit. One file is replaced at one moment. So a new library and the packages built for it reach a computer together or not at all.

- **Who comes first:** where two have a package of the same name, skyarch's, then Asahi's (on Macs), then `core`, `extra`, and the others in Arch's order.
- **The signatures stay Arch's.** The list is signed with skyarch's key, and each package still has its packager's signature, which pacman checks with Arch's
  own keyring. Whoever can write into the storage can put nothing into it that a computer takes; at worst an old list, and pacman never goes back by itself.
- **Computers keep what they have.** Who has a newer package than the list, from before the copy, keeps it ("is newer than tested") until the list is further.
- **There is no other list beside it.** Arch's own repositories (`core`, `extra`, `multilib`; on Macs those of Arch Linux ARM and Asahi) aren't in `/etc/pacman.conf`
  any more. Beside the tested list pacman would take from them what is brand new, and with that a newer library that nobody tried. So a brand-new package comes a day later, with the list.
  Commands that name a repository, such as `pacman -S extra/vlc`, are said without it.
- **PCs and Macs go on by themselves.** They are different distributions (Arch, and Arch Linux ARM with Asahi's), with other versions on other days. A
  failure on one is no reason to hold up the other's security updates.
- **Asahi's packages are in the Macs' copy.** Their kernel and graphics are built for the Arch Linux ARM of the day, their old versions are deleted there, and
  it is 1 GB. No test here can start a Mac with them: the daily look only sees whether all that they need is there.

### Back to plain Arch

In `/etc/pacman.d/skyarch.conf` put a `#` before the three lines of `[tested]`, and take it away before the line `Include`. Then `sudo pacman -Syu`. That one line is all of Arch from its mirrors, with
skyarch's packages from a list of their own, as before the copy (`/usr/share/skyarch/pacman/plain.conf`). For the way back to the copy change the lines back; what is newer by then stays until the list is further, or goes back with `sudo pacman -Syuu`.
pacman keeps the changed file with later updates, and puts the new one beside it as `skyarch.conf.pacnew`.

**This is also the way out if the tested list can't be had** ("failed to synchronize all databases"): it needs nothing from the copy. What is installed goes on working meanwhile.

### Computers from before the copy

Their `/etc/pacman.conf` names Arch's repositories itself, below ours. It is a file of the person's, who may have changed it, so no package changes it, and nothing is refused because of it.

- **Settings, the agent and all else of skyarch** go through `skyarch-pkgd`. Once there is `[tested]` it passes Arch's own repositories over, whatever the file says.
- **`pacman` in a terminal** still takes from them what the tested list doesn't have. Each update of `skyarch-config` says so there, with what puts a `#` before them:

  ```sh
  sudo /usr/lib/skyarch/only-tested
  ```

  It leaves lists of the person's own as they are, also right below Arch's, keeps the file of before as `/etc/pacman.conf.before-skyarch`, and changes nothing if no list with Arch's packages would be left.
  Arch's `-testing` lists count as Arch's. On a PC a list called `aur` is the person's own; on Macs it is Arch Linux ARM's.
  After going back to plain Arch such a file names Arch twice. pacman complains of it ("already registered") and goes by the first; the same command ends that.
- If Arch's `pacman` package brings a `pacman.conf.pacnew`, it names them again: don't take those lines over.

**New installations have Arch in `skyarch.conf` alone.** With one from before step 4 below (an older `skyarch-config`, by `pacman -U` or `-Syuu` after going back to a list from before it) pacman has no Arch at all, and says nothing of it.
That older `skyarch-config` says so as it is installed, with the line that leads to Arch's mirrors. So don't go back to a tested list from before step 4 once there are images from after it.

New installations have it right from the start: the medium for PCs and the image for Macs leave them out as soon as the `skyarch-config` in them has `[tested]`.

## Each day

`daily.yml`, for each kind of computer (`tested.yml`):

1. **What is new in Arch** is fetched into the storage (`skyarch-release arch fetch`). The lists are read until they are the same twice. Each package's sum and its packager's
   signature are checked before it is uploaded. A package that the mirror has replaced meanwhile: the lists are read again. One that pacman wouldn't take is left out, with a warning.
2. **A candidate:** a list of that Arch and of the skyarch that people have (`arch candidate`), signed, where no computer looks. A mirror that shows an older Arch than the tested list is found out here.
3. **It is tried** ([release.md](release.md), Every day).
4. **Only if that passes** it becomes the tested list (`arch promote`). First it is looked whether all its packages are in the storage, and those that are new with the content that the list says. The list there was is kept for going back.

If it fails, nothing changes for anybody, and GitHub sends a mail. Look at the log:

- *A library has changed:* start *Release* with **the newest, which hasn't passed**. See below.
- *Arch has broken something:* wait a day or two. All of Arch waits as long, also its security updates.
- *The test itself:* put it right, or run it again.

## A release

*Release* asks for which Arch. Packages are built in a container with exactly that list, by the rule for what isn't built again.

- **the tested one, which computers have:** the usual one. Computers get a new skyarch and the Arch they have.
- **the newest, which hasn't passed:** Hyprland and whatever else needs it is built for the new library. Then the new packages and the new Arch are tried together, and go out in one list.

The new packages lie beside their candidate until then, and its `about` names them. The containers that try it fetch those first (`the_copy` in `dev/release/container.sh`), and pacman the others from the folder of
all lists. It never asks there for one that isn't in it yet: it can't cope with that answer for small packages, and Cloudflare would remember it for some minutes. If the trial fails, they are never published and take up no version. If the tested list has changed since the candidate was made,
it isn't taken (*is another one now*): run the release again.

After that the packages are published in skyarch's own list too, for who has plain Arch. That is some minutes later, and there it is as it always was: Arch's mirrors
don't wait for us.

**What remains:**

- A list and its signature are two files. Who asks in the second between them is told "invalid signature", and gets nothing; a moment later it works. If the upload is cut right
  there, that lasts until *Re-run failed jobs*.
- Somebody has to start that release. Until then computers stay with the Arch of before: they miss updates, but nothing breaks.

## When the tested list is bad

*Actions*, *What is published*:

- *Show the earlier lists of tested Arch*, then *Go back to an earlier list of tested Arch*, with its time. Who hasn't updated yet doesn't get the bad one. For who has it's `sudo pacman -Syuu`.
  Afterwards it is held: the next days are tried and not taken.
- *Hold the tested Arch as it is*, with a reason: the same without going back. A release still goes out.
- *Let the tested Arch go on* ends that.

Showing never waits. What changes a list waits for the one that is at it, some minutes, and not for the hours of fetching; and nothing that waits is dropped (`queue: max`).

## Where it is

```text
arch/x86_64/tested.db .db.sig .files .files.sig     the list that computers have
arch/x86_64/bash-5.3-1-x86_64.pkg.tar.zst .sig      all packages, of all lists
arch/lists/x86_64/20261229T041700Z/                 each tested list there was, for 30 days
arch/candidates/x86_64/20261229T041700Z/            a list to be tried, with skyarch's packages that aren't out yet: 7 days
arch/candidates/x86_64/newest   arch/held/x86_64    the time of the newest; why the list is held
```

A package goes when it is over 30 days old there and no list names it: neither the tested one, nor one that was tested in the last 30 days, nor a candidate. So
who hasn't looked for a month still gets what their list says. If one of those lists can't be read, nothing is deleted. The program deletes only under
`arch/`, and only what looks like a package or one of these lists; skyarch's own packages and images are elsewhere.

**If more than a third would go**, it doesn't happen by itself, as then something may be wrong with the lists; the day's run has a warning. After months without a new list it is right. Then *Actions*, *What is published*:
*Show what the copy of Arch doesn't need any more* names all of it and says how many files that is. If it looks right, *Delete what the copy of Arch doesn't need any more* with that number. With another number, or if it has changed since, nothing
goes. What a list names stays also then.

If Arch makes a package anew under the same version, the copy stays with the one it has, as files with a name never change. There is a warning.

## What it costs

Counted on 2026-12-29, at $0.0185 per GB and month:

| | Packages | Now | New in 30 days |
|---|---|---|---|
| x86_64 | 15,850 | 114 GB | 59 GB |
| aarch64, with Asahi's | 13,704 | 63 GB | 25 GB |

With the replaced ones for 30 days and the lists about 265 GB, **$4.90 a month**. Reading and writing stay within what is free, and downloads cost nothing. GitHub's computers are
free for a public repository.

## Turning it on

In this order. Until step 4 no computer notices anything, and each step can be undone.

1. **The branch on `main`**, without its last commit, the one that changes `config/pacman/skyarch.conf`. Without the variable of step 3 everything goes on as it was.
2. **The first fill:** *Actions*, *First fill*, for `aarch64`, and for `x86_64`. The storage's key of [release.md](release.md) is enough. It looks at the sums and signatures of 180 GB
   and may take several hours; it goes on by itself in up to three parts, and can be started again. It begins with packages that have `+` or `:` in their names, and stops at once if the
   storage gives those out differently.
3. **The variable** `ARCH_COPY` (*Settings*, *Secrets and variables*, *Actions*, *Variables*): `aarch64 x86_64`, or one of them. Then start *Daily* by hand, on `main`, for the same computers (only `aarch64` is chosen at first) and without *build*. If it passes, there is the first tested list. If it fails because of a
   library, start *Release* with *the newest, which hasn't passed*. Until there is a tested list, the images for PCs and Macs can't be made.
4. **Soon after, the day a list has passed: the last commit on `main`**, and a release for both. It brings computers the new `skyarch.conf`. A release refuses if there is no copy for one of its computers. Who has changed that file by hand gets a `.pacnew`.
   Then make new images for PCs and Macs, as the ones there are install computers "from before the copy".

**Why soon:** from step 3 on, releases are built for the tested list, while computers still have the Arch of the mirrors. As long as the two are alike, that is well. The longer it lasts, the likelier Arch has a library in
between that the release doesn't fit; then computers refuse it, and with it the very update that would bring them the copy. If that has happened, make that release with *the newest, which hasn't passed*.

**To turn it off** don't take the commit of step 4 back: computers installed since have Arch in no other file. Instead put the `#` before the lines of `[tested]` in `config/pacman/skyarch.conf` and take
it away before `Include`, as one computer does it (above), and release that; some days later empty the variable. Leave `arch/` in the bucket for months: a computer
that hasn't been updated since asks for the tested list first, and where that is gone pacman refuses every update, also the one that brings the other `skyarch.conf`.

**The signing key is used each day then**, as the list is signed each day, by a job that has read Arch's lists before. That is why fetching has no signing key, and why the
environment `release` can't ask a person each time.

## What was tried

2026-12-29, never against R2 or GitHub:

- `dev/release/try-arch-copy.sh`, a part of `try-publish.sh`: a made-up Arch, the stand-in for the storage, and real pacmans with roots of their own. A first fill that is broken off and
  goes on; a changed library, the candidate that fails and the list that stays the same byte for byte; both going out at once, while a computer asks all the time; a package that is replaced while it is
  read; Arch's own lists beside the tested one, the line that puts that right, and plain Arch and back; computers with newer packages; packages of strangers, with other content or made anew; an old mirror; a list that somebody changed; going back and holding; and tidying up after two months, by itself and by hand.
- `skyarch-pkgd` with the real libalpm and a `pacman.conf` from before the copy: it takes nothing from Arch's own lists.
- Real lists of that day, with 136 real packages of all repositories (460 MB): all signatures were right.
- The workflows with actionlint, which doesn't know `queue` yet, and the scripts with shellcheck.

**Only GitHub and R2 can show:** how long the first fill takes; how R2 gives out names with `+`; whether the containers build and try with the tested list. Of those scripts only the
beginning was run, with the real lists: pacman goes by the list, and finds all it needs in it.
