"""The person's hands: keys on the display that the box's Hyprland is a window of, so for Hyprland they come from a
keyboard and not from a program. Speaks Wayland by itself, as nothing here needs more than a keyboard."""
import os, socket, struct, tempfile, time

KEYMAP = b"""xkb_keymap {
xkb_keycodes { include "evdev+aliases(qwerty)" };
xkb_types { include "complete" };
xkb_compat { include "complete" };
xkb_symbols { include "pc+us+inet(evdev)" };
};
\0"""
ROWS = {2: "1234567890-=", 16: "qwertyuiop[]", 30: "asdfghjkl;'", 44: "zxcvbnm,./"}
KEYS = {c: first + i for first, row in ROWS.items() for i, c in enumerate(row)}
KEYS |= {" ": 57, "\n": 28, "enter": 28, "space": 57, "escape": 1, "super": 125, "shift": 42, "ctrl": 29}
SHIFTED = dict(zip('!@#$%^&*()_+{}:"<>?', "1234567890-=[];',./"))
MASK = {"shift": 1, "ctrl": 4, "super": 64}


class Person:
    def __init__(self, display):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], display))
        self.t0 = time.monotonic()
        self.send(1, 1, struct.pack("=I", 2))       # wl_display.get_registry
        self.send(1, 0, struct.pack("=I", 3))       # .sync
        names, data = {}, b""
        while not names.get("done"):
            data += self.s.recv(65536)
            while len(data) >= 8:
                who, what = struct.unpack_from("=II", data)
                if len(data) < what >> 16:
                    break
                body, data = data[8:what >> 16], data[what >> 16:]
                if who == 2 and what & 0xffff == 0:
                    name, n = struct.unpack_from("=II", body)
                    names[body[8:8 + n - 1].decode()] = name
                elif who == 3:
                    names["done"] = True
        self.bind(names["wl_seat"], "wl_seat", 4)
        self.bind(names["zwp_virtual_keyboard_manager_v1"], "zwp_virtual_keyboard_manager_v1", 5)
        self.send(5, 0, struct.pack("=II", 4, 6))   # .create_virtual_keyboard
        with tempfile.TemporaryFile() as f:
            f.write(KEYMAP)
            f.flush()
            self.send(6, 0, struct.pack("=II", 1, len(KEYMAP)), [f.fileno()])
        time.sleep(0.3)

    def send(self, who, what, body, fds=()):
        message = struct.pack("=II", who, (8 + len(body)) << 16 | what) + body
        socket.send_fds(self.s, [message], fds)

    def bind(self, name, interface, new):
        text = interface.encode() + b"\0"
        text += b"\0" * (-len(text) % 4)
        self.send(2, 0, struct.pack("=II", name, len(interface) + 1) + text + struct.pack("=II", 1, new))

    def one(self, key, down):
        self.send(6, 1, struct.pack("=III", int((time.monotonic() - self.t0) * 1000), KEYS[key], down))

    def press(self, combo):
        """`super+y`"""
        *held, key = combo.split("+")
        for k in held:
            self.one(k, 1)
        self.send(6, 2, struct.pack("=IIII", sum(MASK[k] for k in held), 0, 0, 0))
        self.one(key, 1)
        time.sleep(0.03)
        self.one(key, 0)
        for k in reversed(held):
            self.one(k, 0)
        self.send(6, 2, struct.pack("=IIII", 0, 0, 0, 0))
        time.sleep(0.03)

    def type(self, text):
        for c in text:
            if c in SHIFTED:
                self.press("shift+" + SHIFTED[c])
            elif c.isupper():
                self.press("shift+" + c.lower())
            else:
                self.press(c)
