# The start-up picture

On PCs the logo stands on black while the computer starts, restarts and shuts down, with lines of light moving
under it. The passphrase of an encrypted disk is typed there too. It is a theme for
[Plymouth](https://gitlab.freedesktop.org/plymouth/plymouth) in the package `skyarch-plymouth`. The installer puts it
on new PCs, and the live medium has it. Nothing depends on it, so an update never brings it to a computer. There is none for Macs:
how those start is Asahi's.

## In text instead

- **Now:** Esc shows the text, and Esc again the picture. A passphrase can be typed in both.
- **For one start:** `e` in the boot menu, and take `splash` out of the line. On the live medium: *start in text*.
- **For good:** take `quiet splash` out of the `options` line in `/boot/loader/entries/*.conf`. Or remove the package:
  `sudo pacman -Rs skyarch-plymouth`, which builds the initramfs without it.

## On a PC that has skyarch already

`sudo pacman -S skyarch-plymouth`, then add `quiet splash` to the `options` line in `/boot/loader/entries/*.conf` (with GRUB:
`GRUB_CMDLINE_LINUX_DEFAULT`, then `grub-mkconfig`). Copy the entry first and leave the copy as it is: that is the way back.

## What does what

| File | What it does |
|---|---|
| `config/plymouth/skyarch.script` | The theme: sizes for each screen, the lines, the field, messages |
| `config/plymouth/render.sh` | Draws the pictures in four sizes from `branding/skyarch-mark.svg` and `config/plymouth/pictures/` |
| `/etc/mkinitcpio.conf.d/skyarch-plymouth.conf` | Adds the hooks `plymouth` and `skyarch-plymouth`, for initramfs with udev and with systemd. `/etc/mkinitcpio.conf` stays as it is |
| The hook `skyarch-plymouth` | Writes the keyboard layout into the initramfs, for the passphrase and to show it. Asks in text if the picture failed |
| `plymouth-start.service.d/skyarch.conf` | The same with systemd |
| `/etc/plymouth/plymouthd.conf` | Two lines the package adds, unless a theme was chosen before |

**The keyboard.** Plymouth reads `XKBLAYOUT` in `/etc/vconsole.conf`, not `KEYMAP`, and takes a US keyboard without it.
The hook finds the layout for the `KEYMAP` then. After changing the layout: `sudo mkinitcpio -P`.

## When it fails

| What happens | Then |
|---|---|
| Pictures are missing | The field without them |
| The theme or Plymouth's part for it is missing | Plymouth asks in text |
| The theme has a mistake | A black screen. The passphrase can be typed, and Esc shows the question |
| No driver for the screen | After 8 seconds the firmware's picture is used, and without that the text |
| Plymouth crashes, also while the passphrase is typed | It is asked for in text |
| A wrong passphrase | It says so and asks again, as often as needed |

## From the picture to the login screen

The screen is black for a moment in between. greetd switches its console to text and clears it before the login starts, so that the text
login can always be seen. `plymouth quit --retain-splash` wouldn't change that, and would leave the console in
graphics mode where greetd is off. So Plymouth ends in its own way.

## What only a real start shows

That the picture comes up on the real graphics driver, how long it takes, whether it flickers when the driver takes over from the firmware's
picture, how long the screen is black before the login, and that the console can be read after a crash. Try it on a PC with an encrypted
disk, and once each: a wrong passphrase, Caps Lock, Esc, a second screen, restart, shut down, `nomodeset`.
