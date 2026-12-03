"""Screenshot the top strip of a nested test shell. GNOME only lets allow-listed
bus names take screenshots, so this script owns org.gnome.Screenshot on the
throwaway session bus first. Usage: shot.py OUT.png"""
import sys

from gi.repository import Gio, GLib

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
Gio.bus_own_name_on_connection(bus, "org.gnome.Screenshot", Gio.BusNameOwnerFlags.NONE, None, None)
loop = GLib.MainLoop()
GLib.timeout_add(300, loop.quit)
loop.run()
bus.call_sync(
    "org.gnome.Shell.Screenshot", "/org/gnome/Shell/Screenshot", "org.gnome.Shell.Screenshot",
    "ScreenshotArea", GLib.Variant("(iiiibs)", (0, 0, 1280, int(sys.argv[2]) if len(sys.argv) > 2 else 100, False, sys.argv[1])),
    None, Gio.DBusCallFlags.NONE, 5000, None)
