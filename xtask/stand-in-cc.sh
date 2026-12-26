#!/bin/sh
# Stands in for a C compiler and archiver where there is none for aarch64: it writes empty files
# where it is told to write, and nothing else. `cargo xtask ci` uses it to check the Rust code,
# which needs the build scripts of C libraries to finish but never links what they made.
previous=
for argument in "$@"; do
    case "$previous" in
    -o) : >"$argument" ;;
    esac
    case "$argument" in
    *.a) : >"$argument" ;;
    esac
    previous=$argument
done
