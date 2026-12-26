# One catalog: AppStream for Arch and Flathub, and Flatpak installs

2026-12-20. The M0 spike on the agent-as-store plan: can Arch's repository catalog and Flathub's be
searched together locally, and are the Rust bindings for libappstream and libflatpak usable? Setup:
`archlinux-appstream-data` 20261017, AppStream 1.2.3 and Flatpak 1.18.6 (Arch packages), Flathub added
per user. The spike is `spikes/appstream` (outside the workspace: the bindings link the C libraries
through pkg-config, which the workspace's aarch64 check can't cross-compile).

## The bindings

| Crate | Version | Notes |
|---|---|---|
| `libappstream` | 0.4.0 | gir-generated (gtk-rs), GNOME GitLab, MIT; glib 0.21 |
| `libflatpak` | 0.7.0 | gir-generated (gtk-rs), GNOME GitLab, MIT; glib 0.21 |

Both crates build against glib/gio 0.21, so they share one GLib stack (use their re-exported `gio`
rather than a direct dependency, which pulls 0.22). The spike compiled cleanly on the first try and
passes clippy. Few people use them (tens of downloads a month for `libappstream`), but they're
generated from the libraries' own introspection data, so they cover the whole API and stay in step
with it.

## One pool, both catalogs

AppStream's `Pool` loads every catalog it knows by default: `/usr/share/swcatalog` (Arch's
repositories), each Flatpak remote's catalog (`~/.local/share/flatpak/appstream/<remote>/…`, and the
system one), and the metadata of installed software. Nothing to merge by hand.

| | |
|---|---|
| Components | 5,800 |
| Desktop apps | 4,807: 3,419 from Flathub, 1,388 from Arch packages |
| Load, cold (cache built) | 1,589 ms |
| Load, warm | under 1 ms (AppStream's own cache) |
| One search | 34–62 ms |

Each result says where it comes from: a Flatpak bundle (`app/org.gnome.Calculator/x86_64/stable`,
origin `flathub`) or a package name (`gnome-calculator`, origin `archlinux-arch-extra`). An app in
both appears twice, under the same component ID, so the card can offer the two sources as one app.

## Search finds names, not intents

Searching by name works: "gimp", "krita", "calculator" and "text editor" put the expected app first.
Searching by what the app is for doesn't. The rank of the app most people would mean:

| Query | Results | Expected app | Rank | With Flathub-verified first |
|---|---|---|---|---|
| calculator | 129 | GNOME Calculator | 1 | 2 |
| text editor | 267 | GNOME Text Editor | 1 | 2 |
| web browser | 130 | Firefox | 19 | 11 |
| photo editor | 36 | GIMP | not found | not found |
| spotify | 13 | Spotify | 8 | 12 |
| office | 183 | LibreOffice | 111 | 55 |
| video player | 112 | VLC | 5 | 69 |
| terminal | 138 | kitty | 47 | 87 |
| draw | 139 | Krita | not found | not found |
| pdf | 260 | Papers | 68 | 32 |

AppStream scores token matches in names, summaries and keywords. It has no notion of popularity, and
GIMP ("create images and edit photographs") never says "photo editor". Putting Flathub's verified
publishers first doesn't fix it: 60% of results are verified.

So the architecture's own example, "install a photo editor", needs a step before the cards. The
catalog has what that step needs: each component's categories (`Graphics;Photography;RasterGraphics`),
keywords and summary. The likely shape: the model turns the request into names and categories, the
pool supplies the candidates, and the model or a ranking picks two or three. Popularity isn't in the local data: Flathub's catalog carries only build-log
and verification keys. Not tested here.

## Flatpak: what an install really costs

`Installation::new_user` and `list_installed_refs` work as expected (7 refs, listed in 1 ms). For the
card's size, the app's own ref is misleading:

| App | Its ref (`fetch_remote_ref_sync`) | The transaction's plan |
|---|---|---|
| GNOME Text Editor | 1 MiB download, 2 MiB installed | 2 operations: 1 MiB, 3 MiB |
| Firefox | 126 MiB download, 335 MiB installed | 7 operations: 1,077 MiB, 3,447 MiB |

Firefox needs the freedesktop 25.08 runtime with its GL and codec extensions and locale, none of which
were installed (the calculator brought 26.08's). A `Transaction` with the install added resolves the
whole plan and emits `ready` before downloading anything: returning `false` there stops it ("Aborted
by user"), in about 130 ms. The same transaction, allowed to run, does the install. So the card can
show the true size, and the install is the plan the user approved.

## What this means for the architecture

- The catalog plan holds: one local AppStream pool, through `libappstream`, covers both sources with
  no merging code, and works offline once the catalogs are refreshed.
- Flatpak installs go through `libflatpak` transactions, and the card's size comes from the plan.
- Generic requests need a step that turns the request into candidates (above).

## Not covered

- System-wide Flatpak installs and repository installs (`skyarch-pkgd`, polkit).
- Refreshing the catalogs: Flathub's through `libflatpak` (`update_appstream_sync`), Arch's with the
  package itself.
- Sandbox permissions for the card, from the plan's metadata (`TransactionOperation::metadata`).
