# Which shell kitty starts, for kitty.conf's `geninclude`: kitty runs this as it reads its settings and takes
# what is printed for lines of kitty.conf. Nothing printed leaves the login shell, which kitty starts by itself.
#
# zsh with skyarch's settings (../zsh/skyarch.zsh) is started where the login shell is bash or sh, which nobody
# had to choose. A login shell of another kind, such as fish, was chosen, and stays. Your login shell itself is
# never changed.
#
# To have another one, write its name in ~/.config/skyarch/terminal-shell, such as bash. New windows and tabs of a
# terminal that is opened after that have it.

import os
import pwd
import shlex
import shutil

HOME = os.path.expanduser("~")


def folder(variable, usual):
    return os.environ.get(variable) or os.path.join(HOME, usual)


def chosen():
    try:
        with open(os.path.join(folder("XDG_CONFIG_HOME", ".config"), "skyarch/terminal-shell"), encoding="utf-8") as file:
            return file.read().strip()
    except (OSError, UnicodeDecodeError):
        return ""


def ours():
    """The program that starts zsh with skyarch's settings: that of a development build, else the package's."""
    if shutil.which("zsh"):
        for place in (folder("XDG_DATA_HOME", ".local/share"), "/usr/share"):
            start = os.path.join(place, "skyarch/zsh/zsh")
            if os.access(start, os.X_OK):
                return start
    return None


def shell():
    choice = chosen()
    if choice and choice != "zsh":
        return shutil.which(choice)
    login = os.environ.get("SHELL") or pwd.getpwuid(os.geteuid()).pw_shell
    if choice or os.path.basename(login) in ("bash", "sh", "zsh", ""):
        return ours()
    return None


start = shell()
if start:
    print("shell", shlex.quote(start))
