# The first start

skyarch's image for Macs comes ready-made and without an account. At its first start a window asks for one, before the login
screen. An install from the USB stick or disc doesn't have it: there the installer asks.

**It asks for:** language and keyboard; a Wi-Fi network, which can be skipped, and isn't asked for with a cable; the time zone;
a user name, a password and the computer's name. *Create account* then goes straight to the desktop, where
[the rest](onboarding.md) follows. All of it works with the keyboard alone: Tab, Enter, the arrows, and Alt + Left to go back.

## When it comes

Only while `/etc/skyarch/first-start` exists **and** no normal user does. The image has that empty file. It is deleted as
soon as the account is there.

## Who does what

| Program | Runs as | What it does |
| --- | --- | --- |
| `skyarch-first-startd` (`crates/skyarch-install`), from `skyarch-first-start.service` | root | Listens at `/run/skyarch-first-start/socket`, checks the answers, makes the account, ends |
| `/usr/lib/skyarch/login` | `greeter` | While that socket is there: the window below, not the login screen |
| `skyarch-login` | `greeter` | Starts and watches the window, as it does [the login screen](login.md) |
| `skyarch-first-start` (`crates/skyarch-greeter`) | `greeter` | The window. Logs in through greetd with the password that was just typed |

The window is a program of its own, not a mode of the login screen: that one starts at every start and should have no
networks, languages or time zones in it. Both are made of the same parts (`crates/skyarch-greeter/src/lib.rs`), and the
pages are the installer's (`crates/skyarch-pages`).

The service takes one request: a line of JSON with the answers, then the password. Only root and `greeter` can open the
socket. The checks are the installer's (`crates/skyarch-install/src/answers.rs`). The password is hashed at once, and goes to
`chpasswd` through a pipe: it is on no command line, in no file and in no log.

`greeter` may set up Wi-Fi for the whole computer while the file is there, and never otherwise
(`config/polkit/50-skyarch-first-start.rules`).

## What it does to the computer

Computer's name, language, keyboard and time zone, the clock from the internet, the account in the group `wheel`, and
`wheel` may use sudo with its password. The password comes last, and then the file is deleted. If the language, time zone,
name or clock can't be set, that is only logged. If the keyboard can't, no account is made: the password would be typed on other keys.

## When it fails

| What happens | Then |
| --- | --- |
| The window crashes, or draws nothing | Once more, then the same questions as text |
| F1, or *Set up as text* in the power menu | The questions as text. Enter without a name goes back to the window |
| An answer isn't taken | The window goes to its page and says why |
| The power goes in the middle | The next start asks again. A half-made account, noted in `/etc/skyarch/first-start.name`, is removed first, and only while it has no password |
| The service crashes | systemd starts it again |
| The account is there, but the desktop doesn't start | The login screen |

`journalctl -b -u skyarch-first-start` and `journalctl -b -t skyarch-login` have the reasons. The questions as text are
only name and password: the rest stays as it is, and the desktop's settings have it.

## Trying it

`skyarch-first-startd --pretend SOCKET` answers like the real one and changes nothing. With it, in a Hyprland of its own
(dev/README.md): `skyarch-first-start --socket SOCKET`, and `--look light` for the light look. **Not in your own session:** the
window sets the keyboard of the Hyprland it runs in, and joins networks of the NetworkManager it finds.

For real, only in a virtual computer without a normal user: `sudo mkdir -p /etc/skyarch && sudo touch /etc/skyarch/first-start`, then restart.
