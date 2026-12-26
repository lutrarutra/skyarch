"""As much of the user's systemd as skyarch asks of it, for a box where none can run: starts, ends and watches its three
services, with what their unit files say, and kills whatever a service leaves behind, as systemd does. Beside that the
desktop portal's word for a dark look, as its real ones need more than is here.
`systemd.py`: on the session bus, until it is ended."""
import os, re, signal, subprocess, sys, time
from gi.repository import Gio, GLib

UNITS = {}
MANAGER = """<node><interface name="org.freedesktop.systemd1.Manager">
%s
<method name="LoadUnit"><arg type="s" direction="in"/><arg type="o" direction="out"/></method>
<method name="GetUnitByPID"><arg type="u" direction="in"/><arg type="o" direction="out"/></method>
</interface></node>""" % "".join(
    f'<method name="{n}Unit"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="o" direction="out"/></method>'
    for n in ("Start", "Stop", "Restart"))
UNIT = """<node><interface name="org.freedesktop.systemd1.Unit"><property name="Id" type="s" access="read"/>
<property name="ActiveState" type="s" access="read"/></interface>
<interface name="org.freedesktop.systemd1.Service"><property name="MainPID" type="u" access="read"/>
<property name="Result" type="s" access="read"/><property name="ExecMainCode" type="i" access="read"/>
<property name="NRestarts" type="u" access="read"/></interface></node>"""


def below(pid):
    """What `pid` started, and what those did."""
    parents = {}
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            parents.setdefault(int(open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[1]), []).append(int(p))
        except OSError:
            pass
    found, look = [], [pid]
    while look:
        look = [c for p in look for c in parents.get(p, [])]
        found += look
    return found


class Unit:
    def __init__(self, name):
        text = open("/usr/lib/systemd/user/" + name).read()
        self.name, self.child, self.code, self.result, self.restarts = name, None, 0, "success", 0
        self.family = []
        self.start_line = re.search(r"^ExecStart=(.*)$", text, re.M)[1].split()
        self.after = [l.replace("%n", name).lstrip("-").split() for l in re.findall(r"^ExecStopPost=(.*)$", text, re.M)]
        self.env = dict(e.split("=", 1) for e in re.findall(r"^Environment=(.*)$", text, re.M))
        self.again = "Restart=on-failure" in text
        self.path = "/org/freedesktop/systemd1/unit/" + re.sub(r"[^A-Za-z0-9]", lambda c: "_%02x" % ord(c[0]), name)

    def start(self):
        if self.child:
            return
        self.log = open(f"/box/out/{self.name}.log", "ab")
        self.child = subprocess.Popen(self.start_line, env=os.environ | self.env, stdout=self.log, stderr=self.log, stdin=subprocess.DEVNULL)
        self.asked = False

    def ended(self, status):
        # What left its parent isn't found any more: skyarchd's own children are, as they end with it.
        for pid in self.family:
            try:
                os.kill(pid, signal.SIGKILL)
            except OSError:
                pass
        self.child = None
        self.code = 1 if status >= 0 else 2
        self.result = "success" if status == 0 or (self.asked and status == -15) else "exit-code" if status > 0 else "signal"
        print(time.strftime("%T"), self.name, "ended", status, self.result, flush=True)
        for line in self.after:
            subprocess.run(line, env=os.environ | {"SERVICE_RESULT": self.result}, stdout=self.log, stderr=self.log)

    def stop(self):
        if self.child:
            self.asked, self.family = True, below(self.child.pid)
            self.child.terminate()
            try:
                status = self.child.wait(20)
            except subprocess.TimeoutExpired:
                self.child.kill()
                status = self.child.wait()
            self.ended(status)

    def look(self):
        if self.child:
            now = below(self.child.pid)
            status = self.child.poll()
            if status is None:
                self.family = now
                return
            self.ended(status)
            if self.again and self.result != "success":
                self.restarts += 1
                GLib.timeout_add(1000, lambda: self.start())


def manager(_bus, _who, _path, _interface, method, args, call):
    if method == "GetUnitByPID":
        for unit in UNITS.values():
            if unit.child and (args[0] == unit.child.pid or args[0] in below(unit.child.pid)):
                return call.return_value(GLib.Variant("(o)", (unit.path,)))
        return call.return_dbus_error("org.freedesktop.systemd1.NoUnitForPID", "none")
    unit = UNITS.get(args[0])
    if not unit:
        return call.return_dbus_error("org.freedesktop.systemd1.NoSuchUnit", args[0])
    if method == "LoadUnit":
        return call.return_value(GLib.Variant("(o)", (unit.path,)))
    print(time.strftime("%T"), method, args[0], flush=True)
    call.return_value(GLib.Variant("(o)", ("/org/freedesktop/systemd1/job/1",)))
    # Not in this call: who asked may be the one that is ended.
    def job():
        if method != "StartUnit":
            unit.stop()
        if method != "StopUnit":
            unit.start()
    GLib.idle_add(job)


PORTAL = """<node><interface name="org.freedesktop.portal.Settings"><property name="version" type="u" access="read"/>
<method name="Read"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
<method name="ReadOne"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
<method name="ReadAll"><arg type="as" direction="in"/><arg type="a{sa{sv}}" direction="out"/></method></interface></node>"""


def portal(_bus, _who, _path, _interface, method, args, call):
    dark = GLib.Variant("u", 1)
    if method == "ReadAll":
        call.return_value(GLib.Variant("(a{sa{sv}})", ({"org.freedesktop.appearance": {"color-scheme": dark}},)))
    elif args.unpack() == ("org.freedesktop.appearance", "color-scheme"):
        call.return_value(GLib.Variant("(v)", (dark if method == "ReadOne" else GLib.Variant("v", dark),)))
    else:
        call.return_dbus_error("org.freedesktop.portal.Error.NotFound", "Requested setting not found")


def value(_bus, _who, path, _interface, name):
    unit = next(u for u in UNITS.values() if u.path == path)
    return {"Id": lambda: GLib.Variant("s", unit.name), "MainPID": lambda: GLib.Variant("u", unit.child.pid if unit.child else 0),
            "ActiveState": lambda: GLib.Variant("s", "active" if unit.child else "inactive"), "Result": lambda: GLib.Variant("s", unit.result),
            "ExecMainCode": lambda: GLib.Variant("i", unit.code), "NRestarts": lambda: GLib.Variant("u", unit.restarts)}[name]()


bus = Gio.bus_get_sync(Gio.BusType.SESSION)
for name in ("skyarchd.service", "skyarch-shell.service", "skyarch-own.service"):
    unit = UNITS[name] = Unit(name)
    for interface in Gio.DBusNodeInfo.new_for_xml(UNIT).interfaces:
        bus.register_object(unit.path, interface, None, value, None)
bus.register_object("/org/freedesktop/systemd1", Gio.DBusNodeInfo.new_for_xml(MANAGER).interfaces[0], manager, None, None)
Gio.bus_own_name_on_connection(bus, "org.freedesktop.systemd1", 0, None, None)
bus.register_object("/org/freedesktop/portal/desktop", Gio.DBusNodeInfo.new_for_xml(PORTAL).interfaces[0], portal,
                    lambda *_: GLib.Variant("u", 2), None)
Gio.bus_own_name_on_connection(bus, "org.freedesktop.portal.Desktop", 0, None, None)
GLib.timeout_add(200, lambda: [unit.look() for unit in UNITS.values()] or True)
signal.signal(signal.SIGTERM, lambda *_: sys.exit())
GLib.MainLoop().run()
