# The login screen

greetd runs `/usr/lib/skyarch/login`. That starts the graphical login, or the text login (tuigreet) where the
graphical one can't be.

**The text login, from now on:** `sudo touch /etc/greetd/text-login`. The graphical one again: `sudo rm /etc/greetd/text-login`.
For one time: F1 on the login screen, or `skyarch.login=text` on the kernel's command line. Ctrl+Alt+F2 is a console, as
everywhere.

Keys: Enter logs in, Up and Down choose the person, Escape empties the field, Tab goes to the layout, accessibility and
power menus.

## Who does what

| Program | What it does |
| --- | --- |
| `/usr/lib/skyarch/login` (`config/login/login`) | A shell script: graphical or text |
| `skyarch-login` | Starts Hyprland and the greeter, watches both, and turns into the text login when one fails. Links only the C library, so it runs where GTK can't |
| Hyprland (`config/login/hyprland.lua`) | Has no keys for programs, and lets no program see the screen |
| `skyarch-greeter` | Draws the screen and talks to greetd |

All run as `greeter`. The password goes from the field over greetd's socket to PAM (`/etc/pam.d/skyarch-login`). It
isn't written anywhere, its memory is overwritten, and other programs of `greeter` can't read the greeter's memory.
Hyprland doesn't get greetd's socket. skyarchd isn't involved.

A computer that came with skyarch on its disk has no account at first. There the same script and the same watch bring
[another window](first-start.md), which makes one.

## When it fails

| What happens | Then |
| --- | --- |
| Hyprland or the greeter ends, crashes or is missing | Started once more after a second, then the text login |
| No picture for 10 seconds, or no sign of life for 10 seconds | The text login |
| Hyprland refuses its configuration | The text login: Hyprland would open a terminal for a key then |
| No screen is connected, or nothing can be written to `/var/cache/skyarch-login` | The text login |
| The computer stopped or was switched off in the first two minutes | The text login at the next start |

The text login says why. The graphical one is tried again when the computer starts next. After two failures in a row it
is tried again only after an update of Hyprland or skyarch, or with `sudo rm /var/cache/skyarch-login/tries`.
A start without NVIDIA's driver ([nvidia.md](nvidia.md)) counts apart, in `tries-without-nvidia`.
`journalctl -b -t skyarch-login` has the reasons, `/var/cache/skyarch-login/` the two programs' logs.

## What it knows about people

Names come from the system's accounts, and who logged in last from tuigreet's own file, so both logins remember the same person.
Each person's shell leaves dark or light and the text's size in `/var/lib/skyarch-login/looks/`, in a file that only
counts if it is that person's. Without one the screen is dark. The keyboard layout is the computer's
(`/etc/vconsole.conf`), with a US one beside it.

## Updates

`/etc/greetd/skyarch.toml` is a configuration file: who changed it keeps theirs, with the text login, and finds the new one
as `skyarch.toml.pacnew`. The script comes in the same package as the line that names it, and falls back to the
text login where the programs aren't there yet.

## Trying it on a real computer

What a test in a window can't show is Hyprland taking the real screen, and the text login getting it back.

1. **A second way in.** `sudo systemctl enable --now sshd`, then log in from another computer or a phone and leave that open.
2. **Keep the text login for now:** `sudo touch /etc/greetd/text-login`. Then install the update.
3. **The login screen beside your session.** Save your work, then:

   ```sh
   sed -e 's/^vt = 1/vt = 8/' -e "s|^command = .*|command = \"/usr/lib/skyarch/skyarch-login\"|" /etc/greetd/skyarch.toml > /tmp/login-test.toml
   sudo systemd-run --unit=login-test greetd --config /tmp/login-test.toml
   ```

   The login screen comes up on console 8. Look at it, type one wrong password, and don't log in: your session is running
   already. Press F1: the text login has to come, and take keys.
4. **Back:** Ctrl+Alt+F1 (on a Mac Ctrl+Option+fn+F1), then `sudo systemctl stop login-test`. If the screen stays black, the same
   command over SSH.
5. **For real:** `sudo rm /etc/greetd/text-login`, restart, log in. If only a black screen comes: wait 15 seconds for the text login,
   or Ctrl+Alt+F2, or SSH, and there `sudo touch /etc/greetd/text-login`.
6. **A failure on purpose:** `sudo mv /usr/lib/skyarch/skyarch-greeter /usr/lib/skyarch/greeter-away`, and log out. The text
   login has to come and say why. Log in, `sudo mv /usr/lib/skyarch/greeter-away /usr/lib/skyarch/skyarch-greeter` and
   `sudo rm /var/cache/skyarch-login/tries`, and log out: the graphical one is back.
7. `sudo systemctl disable --now sshd`, if it was off before.

## The lock screen

It is hyprlock and has nothing to do with greetd, but looks the same: `crates/skyarch-shell/src/lock_look.rs` has this screen's measures and colours,
and a test compares them with `form.rs` and `style.css`. Who changes one changes the other.
