# Development scripts

Tools for working on skyarch. None of this ships.

## Checks

`cargo xtask ci` runs what GitHub runs: the format, clippy and the tests. A release build of everything needs about 5 GB of memory, so run one
at a time on a computer with 16 GB.

Tests that need more than a computer without a desktop are marked `ignored`, with the reason. `cargo test -p skyarch-shell -- --ignored --list` tells which there
are in a crate. Those that say `needs a display` open windows for a moment, so start them where that disturbs nobody, one by one, by
their name:

```sh
cargo test -p skyarch-settings -- --ignored a_logo_can_be_seen
GALLERY_PNG=/tmp/pictures cargo test -p skyarch-shell -- --ignored overview_gallery   # pictures of a part, to look at
```

Some ask a hosted model, which costs money, or download programs. Their reasons say so: don't start all of them at once.

## A virtual machine

`install-vm.sh` installs Arch Linux in an empty VMware disk, as root on the installer. `cargo xtask deploy` then builds, tests and runs the working tree there (`SKYARCH_VM`,
its SSH name), and `cargo xtask vm COMMAND` runs something in it: [docs/hello-world.md](../docs/hello-world.md). With `SKYARCH_VM=here` a deploy is for this
computer, and `cargo xtask deploy --undo` goes back to the installed packages.

## mac/

`setup.sh` sets a Mac up, `check.sh` writes a report on it, and `check.sh lock` watches one lock and unlock: see
[docs/mac.md](../docs/mac.md).

## own/

`box.sh`: a desktop of its own in a window, with its own systemd, bus and home folder and the packages of this source, to try
own builds in ([docs/own-builds.md](../docs/own-builds.md)). It never touches the session it is started from.

## positions/

`screens.html` has the made-up screens on which a model is checked for how it gives positions, and `make.py CHROMIUM` draws them into
`crates/skyarch-models/src/positions` and prints where the places to click are, for `positions.rs` there. To test a model for the table in
`skyarch_model::tested`: `cargo run -p skyarch-models --example positions -- URL MODEL`.

## drops/

`run.sh FOLDER` drags windows about in a desktop of its own, with the Hyprland in FOLDER, and compares the box that shows where one
would go with where it went, to the pixel. Then at each edge with 2 to 5 windows, where one takes a whole side. For every change of patches 0006 and 0007.

`run.sh FOLDER openings` opens windows there and looks which tile each takes half of, and that all others stay as they are. For patch 0008.

## release/

What releases are made with, and `try-publish.sh`, which tries it all with made-up keys and packages:
[docs/release.md](../docs/release.md).
