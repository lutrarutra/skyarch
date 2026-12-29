# Updates

What the Updates page in Settings does, and what is needed outside this repository before all of it works. How it is built:
[architecture.md](architecture.md), "Updates".

## Where updates come from

| What | From | Now |
|---|---|---|
| The system | Arch's mirrors; on Macs Arch Linux ARM and Asahi's packages. Later a copy that skyarch was tried with ([arch-copy.md](arch-copy.md)) | works, through `skyarch-pkgd` |
| skyarch's own packages | a signed source of ours (Cloudflare R2) | works, at `r2.skyarch.ai` ([release.md](release.md)), where `/etc/pacman.conf` names it (below, 7) |
| Apps | Flathub, for the user | works, through `skyarch-flatpak` |
| The sign to wait | a small file of ours on the web | asked at `r2.skyarch.ai/wait.json`; there is a file only while people should wait |

The page needs no change once skyarch's own source exists: what pacman's sources have for skyarch's packages is shown under
"skyarch" as soon as it is in `pacman.conf`.

## The sign to wait

`daily.yml` tries skyarch with the newest packages of Arch each day, once there is a release. If something breaks, it says so, and a person
puts up a file that says which versions are better waited out ([release.md](release.md), Every day). Its address is `ADDRESS` in `crates/skyarchd/src/updates/hold.rs`, which is empty: as long as it is, there is
no request. It must be an `https` address of our own: `wait.json`, beside the packages.

```json
{
  "holds": [
    {
      "versions": { "mesa": "1:27.1-1" },
      "arch": "aarch64",
      "why": "With the new graphics driver the overlay stays black.",
      "from": "2026-12-26T06:00:00Z",
      "until": "2026-12-28T06:00:00Z"
    }
  ]
}
```

- `versions`: the package and the exact version that breaks. If one of them is among what is waiting, the page says to wait. A
  corrected version from Arch isn't held, without the file being touched.
- `arch`: `x86_64` or `aarch64`; without it, both.
- `why`: a sentence for the person, in plain words, of at most 300 characters.
- `from`, `until`: when it was found, and when it ends by itself. It never holds longer than 7 days after `from`.

A file that is missing, too large (over 64 KiB) or can't be read holds nothing. The person can always press "Update anyway". So
whoever gets hold of the file could at worst have people wait some days; that is why https is enough and it isn't signed. It is
fetched with each look, without anything about the person or the computer.

With the copy of Arch ([arch-copy.md](arch-copy.md)) what breaks doesn't get to computers in the first place. The sign is then for who has plain Arch, and for what is only found
out later.

## skyarch's own package source

How it is made, and what has to be set up for it: [release.md](release.md). What there is of it:

1. **A key to sign with**, made for this alone (`dev/release/make-key.sh`). It exists. Its main part stays offline; the
   build has only a part of it for signing, which ends after a year and can be revoked and replaced.
2. **The storage:** an R2 bucket behind a domain of ours, with a folder for each kind of computer (`x86_64`, `aarch64`): set up.
3. **The build** (`release.yml`): makes the packages, signs each and the list, and uploads the packages first and the list last, so that the
   list never names what isn't there. Older packages stay for four weeks, for those whose list is older.
4. **What is in it:** the packages under `packaging/arch`, without the installer's. On `aarch64` also `ggml`, `ggml-vulkan` and `llama-cpp`, which
   Arch Linux ARM doesn't have as we need them.
5. **A package that carries the key**, `skyarch-keyring`, with `/usr/share/pacman/keyrings/skyarch.gpg`, `skyarch-trusted` and
   `skyarch-revoked`; its install script runs `pacman-key --populate skyarch`, as `archlinux-keyring` does. `skyarch-desktop` depends on it,
   so a new key reaches everybody before the old one ends.
6. **The lines for pacman**, in `config/pacman/skyarch.conf`, which `/etc/pacman.conf` includes above `[core]`, so that ours win where both
   have a package. They are:

   ```ini
   [tested]
   SigLevel = Required
   Server = https://r2.skyarch.ai/arch/$arch
   ```

   That list has all of Arch's packages too, and Arch's own lists aren't beside it ([arch-copy.md](arch-copy.md)). For Arch straight from its mirrors
   the file has another line, which reads `/usr/share/skyarch/pacman/plain.conf`.

   `Required` without `TrustAll` asks for a signature of the packages and of the list by a key that the keyring trusts. A source without
   signatures would be named on the page as one that isn't checked.
7. **For who has skyarch already:** the keyring package once by hand, with its key's fingerprint compared with the one on the website, and in
   `/etc/pacman.conf` above `[core]` the line `Include = /etc/pacman.d/skyarch*.conf`. A package must not write `pacman.conf` by itself.
