# Terminals: what the agent can read

Decided on 2026-12-20: kitty, read through its remote-control socket (architecture.md,
Terminal: kitty).

Spike, 2026-12-20, in the dev VM. Each terminal printed a marker line and a command's output. The
test checked whether the text reached the agent through AT-SPI, the route every other app uses.

| Terminal | Toolkit | Text through AT-SPI | Other route | RSS |
|---|---|---|---|---|
| gnome-terminal 3.60 | VTE 0.84, GTK 3 | **yes**: the whole screen, exactly (`terminal` role, `Text` interface) | – | 56 MB |
| Ptyxis 50.1 | VTE 0.84, GTK 4 | no: a `Text` interface that returns nothing | – | 176 MB |
| Ghostty 1.4 | GTK 4 | no: window, tabs and splits (with actions such as new tab and split), but no terminal text | – | 250 MB |
| kitty 0.51 | own (OpenGL) | no tree at all | its remote-control socket: screen text, the last command's output (shell integration), the working directory | 170 MB |
| Alacritty, foot | own | none (no accessibility support) | – | – |
| Konsole | Qt | not tested: the VM needs a system upgrade first | – | – |

What this means:

- **gnome-terminal** works with no terminal-specific code. The agent reads it like any other window,
  and so does a screen reader.
- **VTE on GTK 4** (Ptyxis, GNOME Console) doesn't expose its text yet, so a GTK 4 terminal of our
  own built on VTE would have the same gap until VTE fills it.
- **kitty** gives the most through its own protocol, including each command's output on its own.
  That needs a kitty client in the daemon, and the socket is open to every program of the user
  (kitty can limit it with a password and a list of commands).

`skyarch-a11y`'s `text()` now asks for the whole text with an end offset of -1 when a toolkit
reports a character count of 0 (the AT-SPI spec allows it). That didn't change Ptyxis's answer.
