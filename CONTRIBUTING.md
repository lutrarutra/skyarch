# Contributing

Thank you for looking. For anything larger than a fix, please open an issue first: the project is young and changes quickly.

1. Get it and build it as in the [README](README.md#develop).
2. Make one change at a time, with a test where one is possible.
3. Run `cargo xtask ci`. It runs the same checks as GitHub. It says which crates it left out because a library is missing.
4. If it changes how something works, change the document in [docs](docs/README.md) as well.
5. Open a pull request that says what changes for the person at the computer, and how you tried it.

- **Try things in a virtual machine or a box** (`dev/own/box.sh`), not on the desktop you need. The tests need neither a model nor an account.
- **Names:** the *system agent* drives skyarch from the search overlay; a *developer agent* is a third-party agent used for development ([docs/architecture.md](docs/architecture.md#the-two-agents-and-what-we-call-them)).
- **Nothing private** in commits, logs or screenshots: no keys, names, addresses or Wi-Fi names.
- **Material by others** (code, icons, logos, data) needs a license that allows it here, and a line in [THIRD-PARTY.md](THIRD-PARTY.md). Code under the
  GPL can only go into `skyarch-pkgd`.
- **Code written with an AI agent** is fine. You answer for it, so read it first.
- **Security problems** go the way [SECURITY.md](SECURITY.md) says, not into an issue.

Contributions come under the license of the part they change: [MIT](LICENSE), and GPL-3.0-only in `crates/skyarch-pkgd`.
