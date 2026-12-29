# Releases

How skyarch's own packages get to people's computers. The first release, v0.0.1-r1504, went out on
2026-12-26, for Macs and PCs. What was tried is under [What was tried](#what-was-tried). What the Updates page does with it: [updates.md](updates.md).

GitHub Actions builds the packages and signs them. Cloudflare R2 holds them, at an address of ours, as a source for pacman. The
rest of the system comes to computers straight from Arch (on Macs Arch Linux ARM and Asahi). That is about to change to a copy of Arch, which skyarch was tried
with before anybody gets it: [arch-copy.md](arch-copy.md). What is said here of "today's Arch" is then the tested list, or the one that is to be tried.

| File | What it does |
|---|---|
| `.github/workflows/release.yml` | a release, started by hand |
| `.github/workflows/packages.yml` | builds the packages, for a release, or by hand to try them |
| `.github/workflows/published.yml` | by hand: go back to an earlier list; the sign to wait |
| `.github/workflows/images.yml` | by hand: publishes what people install skyarch from, for Macs or PCs; goes back to the one before |
| `.github/workflows/daily.yml`, `try.yml` | tries what is published with today's Arch, every day |
| `.github/workflows/tested.yml`, `fill.yml` | the copy of Arch: a new list for it, tried and given out; the first fill ([arch-copy.md](arch-copy.md)) |
| `.github/workflows/mac-image.yml` | by hand: the whole system for a Mac, from what is published ([mac-image.md](mac-image.md)) |
| `release/` (`skyarch-release`) | signs, uploads, checks, goes back, tidies up |
| `release/mac/install.sh` | what people start on a Mac. `skyarch-release` fills in the version, sizes and checksums |
| `dev/release/make-key.sh` | makes the signing key, on your own computer |
| `dev/release/build.sh`, `try-system.sh`, `try-desktop.sh` | what runs in the containers |
| `dev/release/entry.sh`, `try-entry.sh` | the entry under *Releases* and its tag; tries that with made-up repositories |
| `dev/release/try-publish.sh`, `try-arch-copy.sh`, `try-images.sh` | tries the whole way with made-up keys, packages, a made-up Arch and images; four minutes, on any Arch computer |
| `packaging/arch/skyarch-keyring` | the package that brings the public key to every computer |

## Set up once

The address below is only an example. The real one is in one variable on GitHub, and later in the two files of step 6.

**1. The repository has to be public**: the packages name it as the place of their source (`/usr/share/skyarch/source`), and
`skyarch own source` fetches from there without signing in. Then GitHub keeps secrets for an *environment* on every plan, and can ask a person before a
release ("required reviewers", [GitHub's docs](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments)).
The secrets of step 4 belong in the environment and never under *Repository secrets*, where a workflow on any branch could read them.

**2. The storage**, at [dash.cloudflare.com](https://dash.cloudflare.com):

1. *R2 Object Storage*, *Create bucket*. Note its name: that is `R2_BUCKET`.
2. In the bucket, *Settings*, *Custom Domains*, *Add*: a name under `skyarch.ai`, such as `packages.skyarch.ai`. The domain has to be at
   Cloudflare. `R2_BUCKET_URL` is that with `https://`. Leave the *Public Development URL* (`r2.dev`) off: it is slowed down.
   Make no cache rule for it: the files say themselves how long they may be kept.
3. *R2 Object Storage*, *Manage API tokens*, *Create*: permission **Object Read & Write**, for **this bucket only**. It shows the
   Access Key ID and the Secret Access Key once. A key that may do more than that doesn't belong on GitHub.

**3. The signing key**, on a computer of your own, with a USB stick. skyarch's is made; this is how, and for whoever publishes a version of their own:

```sh
dev/release/make-key.sh new /run/media/you/stick/skyarch-key
```

It asks for a passphrase, and says what each file is for: the locked main key stays on the stick (and on a second one elsewhere), the
revocation certificate is printed, `for-github.txt` goes to GitHub in the next step and is deleted then. Commit what it wrote into
`packaging/arch/skyarch-keyring`. The fingerprint goes on the website.

**4. GitHub**, in the repository's *Settings*:

- *Environments*, *New environment*: `release`. Under *Deployment branches and tags* choose *Selected branches*, and add `main`. Then its
  *Environment secrets*:

  | Secret | Value |
  |---|---|
  | `R2_ACCESS_KEY_ID` | from step 2 |
  | `R2_SECRET_ACCESS_KEY` | from step 2 |
  | `SKYARCH_SIGNING_KEY` | all of `for-github.txt` |
  | `SKYARCH_NEVER` | if you like: words that must not be in a package, with spaces between them, such as a private address |

- *Secrets and variables*, *Actions*, *Variables*, *Repository variables* (they aren't secret, and the build reads the address too):

  | Variable | Value |
  |---|---|
  | `R2_ACCOUNT_ID` | the account's ID at Cloudflare |
  | `R2_BUCKET` | the bucket's name |
  | `R2_BUCKET_URL` | the public address, with `https://` |
  | `SKYARCH_REPOSITORY` | leave it out: it is this repository, `https://github.com/lutrarutra/skyarch.git`. Only if the source is to come from elsewhere |

**5. A limit for the bill:** *Settings* of the account, *Billing*, *Budgets*: a budget for Actions that stops when it is used up.

**6. After the first release**, tell computers of it (skyarch's are told, since r1506): take in the lines in `config/pacman/skyarch.conf` with the address, and set `ADDRESS`
in `crates/skyarchd/src/updates/hold.rs` to the same with `/wait.json`. A release refuses if they aren't at the address it publishes to. Take in
the clock in `daily.yml`. Computers that have skyarch already need the keyring once by hand ([updates.md](updates.md), 7).

## Making a release

1. Push to `main`, and wait until CI is green.
2. *Actions*, *Release*, *Run workflow*. For which computers: Macs at first. The very first time for a kind of computer, tick
   *The first release for one of them*. Which Arch matters once there is a copy of it ([arch-copy.md](arch-copy.md), A release).
3. Wait. A failure on the way leaves everything as it was. If only *Sign and publish* failed, press *Re-run failed jobs* (within
   five days): it goes on from where it was.

What happens:

- **Is it ready:** the commit is on `main`, its CI has passed, there is a key; and the publishing is tried with made-up packages.
- **Build**, without any secret, in containers of today's Arch. What is published already isn't built again if that would make the same,
  below.
- **Sign and publish**, the only job with secrets. It runs our own code, GitHub's own actions and an image of Arch, the last two named by
  their sums; nothing is installed. It reads the packages and runs nothing of them. It refuses
  - a package that isn't one of ours by name (ours come before Arch's in `pacman.conf`, so a `glibc` among them would replace Arch's),
  - an older version than the published one, or other content under a published name,
  - a package with a home folder or an e-mail address of the account's owner in it (the repository's address may be there), and a list that lacks one of our packages.

  Then: the packages are signed and uploaded; all of them are fetched by the public address, and their sums and signatures checked;
  the list is saved for going back; and only then it takes the place of the old one, and is fetched and checked too.
- **Entry under Releases:** a tag such as `v0.0.1-r1500` on the published commit (the packages' version, with a `-`; both from `packaging/version.sh`), and an entry with the changes since the
  tag before, for which computers it is, and GitHub's archive of the source. No packages: those are on R2. It is marked as a pre-release while
  skyarch is a development version (`--prerelease` in `entry.sh`). The job may write to the repository and has no other secret.
  - *If it fails*, the packages are out all the same: *Re-run failed jobs* makes the entry and publishes nothing again.
  - *The same commit again*, for a new library or for the other computers, leaves the entry as it is but for the computers it names.
  - *Of an older commit* GitHub may refuse to make the tag, if a workflow has changed since. Then make it by hand (`git tag v0.0.1-r1500 COMMIT`,
    `git push origin v0.0.1-r1500`) and re-run the job.
  - Going back to an earlier list doesn't touch the entries. Say it in that of the bad release: *Releases*, *Edit*.
- **Tidying up:** a package is deleted once no list of the last four weeks has it, and it is older than that itself.

### What isn't built again

Hyprland and llama.cpp take long and change rarely. `build.sh` fetches the published package, by pacman, which checks its signature, and keeps it if

1. it was built from the same recipe. Every package says the sum of its PKGBUILD, and that has the sums of all sources and patches
   in it; skyarch's own say the commit in their version. And
2. **every library that its programs name is in today's Arch by that very name.** A library with a new major version has a new name
   (`libhyprutils.so.13` after `.12`). That is what the loader goes by, and pacman.

If only a library is another one, the same version is built again with a number behind (`0.57.2-12.1`), so computers take it for newer. So after Arch has
such a new library, start a release of the same commit: it builds what needs it, and nothing else. `llama-cpp` is also built again when
`ggml` was. What this doesn't see is a library that breaks programs without a new name; the daily look may.

## When a release is bad

**Always:** put it right on `main` and release that. Its version is higher, so every computer goes on to it. To undo a change, `git revert`.

**Until then**, keep it from spreading: *Actions*, *What is published*, *Show the earlier lists*, then *Go back to an earlier list* with the time
of the last good one. Who hasn't updated yet doesn't get the bad one. Who has keeps it until the next release, as pacman doesn't go
back by itself; by hand it is `sudo pacman -Syuu`.

If an upload is cut off, the old list stays in use, as it is replaced last. One moment remains: the list and its signature are two files,
sent at the same time. If just that is cut, computers say "invalid signature" and don't update until *Re-run failed jobs*; the next
release repairs it as well.

## Every day

`daily.yml` installs what is published on today's Arch, and looks: does pacman install it, are all libraries there, do the programs start, and
where the computer can make up a graphics device, do Hyprland with our configuration, the daemon and the shell's bar come up. The Asahi
packages (kernel, graphics, sound) aren't in it: they need a Mac.

If something is wrong the run fails, GitHub sends a mail, and the run's page says which packages are new since the last good day. **Nothing
changes for anybody by that.** Look at the log. If people should wait: *Actions*, *What is published*, *Put up the sign to wait*, with the one
package that breaks it (not all that are named) and a sentence for people. It ends by itself after the days you say, or with *Take the sign
down*. It replaces the one that is there. Then make the release that puts it right.

## Once a year: the key

The signing part ends after a year; releases say so from 120 days before. Computers must have the new key before anything is signed with it:

1. `dev/release/make-key.sh renew FOLDER-ON-THE-STICK`, and commit `packaging/arch/skyarch-keyring`.
2. Make a release. It is still signed with the old part, and brings the new keyring to everybody.
3. **Four weeks later or more**, but before the old part ends, put `for-github.txt` into the secret `SKYARCH_SIGNING_KEY`, and delete it.

Who hasn't updated in all that time installs the keyring by hand, as on the first day.

## When the signing key is stolen

Somebody with that key alone can do nothing: they also need the storage, or the network between. If they may have both:

1. At Cloudflare, delete the token, and make a new one.
2. `dev/release/make-key.sh replace FOLDER-ON-THE-STICK`: the old part is revoked. Commit the keyring.
3. Put the new `for-github.txt` and the new token into GitHub's secrets.
4. Empty the bucket: all of it was signed by the old part. But not `arch/ARCH/`: those packages have their packagers' signatures. There only the lists go
   (`tested.*`), and `arch/lists` and `arch/candidates`; *Daily* makes the next one.
5. A release for all computers, with *The first release* ticked.
6. Say on the website that everybody has to install the keyring by hand, and why. Until then their pacman refuses the new list.

If the **main** key or its passphrase is gone, there has to be a new key: `make-key.sh new` in another folder, after taking `skyarch.gpg` out of the
keyring. Put the old fingerprint into `skyarch-revoked`. Then the same as from step 3.

## What it costs

Prices of 2026-12-25. **The minutes are estimates**: only CI has run on GitHub so far (15 to 20 minutes).

GitHub: **nothing in a public repository**, on its standard machines
([what is included](https://docs.github.com/en/billing/concepts/product-billing/github-actions)). The table says what it would cost in a
private one ([prices](https://docs.github.com/en/billing/reference/actions-runner-pricing)): $0.005 a minute on ARM, $0.006 on x86_64, each job rounded up.

| | Minutes | Cost |
|---|---|---|
| CI, each push | 15 to 20 | $0.10 |
| First release, Macs | about 5 + 110 + 5 | $0.60 |
| A later one, Macs, Hyprland and llama.cpp as they were | about 5 + 45 + 5 | $0.30 |
| PCs as well: first, later | 85, 45 more | $0.50, $0.30 more |
| Each day, Macs | about 15 | $0.08, $2.30 a month |
| Each day, both | about 30 | $0.17, $5 a month |

R2 ([prices](https://developers.cloudflare.com/r2/pricing/)): 10 GB, a million writes and ten million reads a month are free; then $0.0185 per GB and
month (for older accounts $0.015 until 2027-03-15). Downloads cost nothing. The packages for a Mac are about 100 MB, and
each release adds about 35, for four weeks after the next. So with weekly releases for both kinds it stays under 1 GB.
The copy of Arch is another matter, about $4.90 a month ([arch-copy.md](arch-copy.md)). The images come to that: two of each kind, and three while one is uploaded. What is over 10 GB costs some cents a month.

## Why it is made this way

- **curl uploads.** It speaks R2's protocol itself (`--aws-sigv4`), and is there wherever pacman is, so nothing of others is installed beside the
  key. It is told the address and the key on its stdin: no secret on a command line, in a file or in a log. The store checks the
  sum of each file, and `If-None-Match: *` makes it refuse to overwrite one.
- **A program of its own, not `cargo xtask`:** xtask has dependencies, and this runs beside the signing key. It has none.
- **The list may never be kept on the way** (`no-cache`), as a list and a signature of different age don't go together. Packages may be for a year:
  what has a name never changes.
- **Take a newer image** in `dev/release/in-arch.sh` now and then, for what was put right in gpg and curl, and newer actions.

## Images: what people install skyarch from

An image for Macs (`skyarch-mac-VERSION.zip`) and one for a PC's USB stick (`skyarch-pc-VERSION.iso`), each built by a workflow of its own from the published
packages, and each published by itself. What people read about them: [download.md](download.md).

1. Start the workflow that builds the image, on `main`, and wait for it and its trials.
2. *Actions*, *Images*, *Run workflow*: *Publish an image*, for which computers, the number of that run (at the end of its address), and what is new, in one line.

```text
downloads/versions.json                          what the website shows
downloads/mac/skyarch-mac-VERSION.zip  .sh       the image, and the script that installs it and no other
downloads/mac/install.sh  installer_data.json    the newest one's script, and its list for Asahi's installer
downloads/mac/asahi-installer-v0.9.2.tar.gz .txt that installer, with its license
downloads/pc/skyarch-pc-VERSION.iso  .iso.sha256  .iso.sig
```

It looks at the image, uploads it in parts of 64 MB (R2 takes 5 GiB at once at most), fetches it by the public address and compares the sum. Then come the small files, and
`versions.json` last. The last two images of each kind stay. Older ones are deleted.

- **When an image is bad:** *Images*, *Go back to the one before*. The website offers that one again, and `install.sh` installs it. The bad one's files stay until the next is
  published. It goes one step back, as no more are kept.
- **A published image never changes.** One that is built again from the same `skyarch-git` needs another version, such as `0.0.1-r1506-2`.
- **After a failure** run it again: what has arrived isn't uploaded again. `versions.json` isn't for changing by hand: the next one refuses a list that it didn't write.
- `skyarch-release image try FILE FOLDER` looks at an image without the store, and writes a Mac's script and list into the folder.

**The image for Macs** is built by the workflow *Mac image*, which checks it and starts it in a virtual computer: [mac-image.md](mac-image.md). It has no secrets and publishes nothing.

**The medium for PCs** is built by the workflow *Medium for PCs* (`.github/workflows/iso.yml`, [installing.md](installing.md)) from the published packages, their signatures
checked, and tried there in virtual PCs. The workflow has no secrets and publishes nothing. `skyarch-installer` isn't published: only the medium has it, and it is built from the
commit the workflow runs on. A medium with "this commit's" packages is for trying: publish it only when those packages are published.

### How a Mac's image has to look

Asahi's installer looks at little of it, and fails only after it has divided the disk. So `skyarch-release` refuses an image that isn't like this (`release/src/zip.rs`):

| | |
|---|---|
| `root.img` | the root file system. Its size is a multiple of 4096 bytes. It has to grow by itself at the first start: its partition is made larger |
| `esp/m1n1/boot.bin`, `esp/EFI/BOOT/BOOTAA64.EFI` | m1n1 with the device trees and U-Boot, and what that starts. At most 300 MB in `esp/` |
| every folder in `esp/` | is named in the zip, before what is in it, as `zip -r` does |
| `skyarch.icns` | `branding/skyarch.icns`, for Apple's start menu. Without it Asahi's logo is there |
| nothing else | and no links, no `esp/vendorfw`, no encryption, and only "stored" or "deflate" |

The EFI partition gets the volume id `5C7A-2C01`, and the installer asks for at least 2.5 GB + 2 × (0.52 GB + `root.img`).

### Asahi's installer

We take one version of it, by its checksum (`release/src/image.rs`), and keep a copy, as old versions are taken away there. Read in its source, v0.9.2:

- It takes an image from the web without a checksum; only the zip's own CRC-32 is compared, once the disk is written. So our script downloads the image before, checks its
  SHA-256, and gives it to the installer as a file.
- It offers to send a report to Asahi only if `REPORT` and `REPORT_TAG` are set. Our script starts it without them.
- **For another version:** read `git diff v0.9.2 NEW -- src` there, mostly `osinstall.py`, `urlcache.py`, `main.py` and `reporting.py`; change the name, size and sum in `image.rs` and
  `release/mac/asahi-installer.txt`; run `dev/release/try-publish.sh`, which has Asahi's own code read our list and image; try it on a Mac.
- Asahi's [guidelines for distributions](https://asahilinux.org/docs/alt/policy/) are optional. They ask, among others: to host the installer and images ourselves, to have new versions of their
  packages within two weeks, to make the root file system's UUID anew at the first start, to keep images up to date, and to test them on several Macs before.

## What was tried

On an M1 Pro with Arch Linux ARM, 2026-12-25, never against R2 or GitHub:

- `dev/release/try-publish.sh`, all 75: against a stand-in that checks S3's signatures, and with pacman in a root of its own. Among them: a wrong
  signature, a package or a list that was changed, going backwards and other content under the same name are refused; an upload cut off in
  each place leaves the old state in use, but for the one moment above; going back; tidying up; renewing and replacing the key.
- Real packages of that day (97 MB) published to the stand-in.
- The rule for what isn't built again, with real packages and made-up missing libraries.
- `try-desktop.sh`, with the installed skyarch as a window in a desktop.
- The workflows with actionlint, the scripts with shellcheck; not what was added on 2026-12-26 for the entry under *Releases*.
- `dev/release/try-entry.sh`, 2026-12-26, against a stand-in for GitHub.
- `try-images.sh`, 2026-12-26: made-up images published to the stand-in; the Mac's script with stand-ins for macOS's commands, by today's bash and by bash 3.2 as macOS has it, up to where
  the installer starts; and Asahi's own code (v0.9.2) installing a made-up image from our list into files. Not on a Mac, and never against R2.

**Only GitHub can show:** whether the containers build all of it, in what time and with 8 GB of memory and 14 GB of disk; whether the runners' kernels
have `vkms`, and Hyprland draws with it (if not, the daily look goes without the desktop); how R2 answers for real, and whether the custom domain
gives the new list at once; whether the job for the entry may make the tag.
