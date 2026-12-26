#!/usr/bin/env python3
"""The parts of a desktop that Xvfb lacks, for scripts/ui/memory.sh.

    desktop.py tray   be the tray that StatusNotifierItem icons register with, until killed
    desktop.py close  ask every window on the display to close, as a title bar's close button does
"""
import ctypes
import sys

WATCHER = "org.kde.StatusNotifierWatcher"


def tray():
    import dbus
    import dbus.mainloop.glib
    import dbus.service
    from gi.repository import GLib

    class Watcher(dbus.service.Object):
        @dbus.service.method(WATCHER, in_signature="s")
        def RegisterStatusNotifierItem(self, item):
            pass

        @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
        def Get(self, interface, name):
            return {"IsStatusNotifierHostRegistered": True, "ProtocolVersion": 0}[name]

        @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="s", out_signature="a{sv}")
        def GetAll(self, interface):
            return {"IsStatusNotifierHostRegistered": True, "ProtocolVersion": 0}

    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    watcher = Watcher(bus, "/StatusNotifierWatcher")
    name = dbus.service.BusName(WATCHER, bus)
    print("tray: ready", flush=True)
    GLib.MainLoop().run()


class ClientMessage(ctypes.Structure):
    _fields_ = [
        ("type", ctypes.c_int),
        ("serial", ctypes.c_ulong),
        ("send_event", ctypes.c_int),
        ("display", ctypes.c_void_p),
        ("window", ctypes.c_ulong),
        ("message_type", ctypes.c_ulong),
        ("format", ctypes.c_int),
        ("data", ctypes.c_long * 5),
        ("room_for_any_event", ctypes.c_long * 24),
    ]


def close():
    x = ctypes.CDLL("libX11.so.6")
    pointer, window, number = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int
    x.XOpenDisplay.restype = pointer
    x.XDefaultRootWindow.argtypes = [pointer]
    x.XDefaultRootWindow.restype = window
    x.XInternAtom.argtypes = [pointer, ctypes.c_char_p, number]
    x.XInternAtom.restype = window
    x.XQueryTree.argtypes = [pointer, window] + [pointer] * 4
    x.XSendEvent.argtypes = [pointer, window, number, ctypes.c_long, pointer]
    x.XCloseDisplay.argtypes = [pointer]
    display = x.XOpenDisplay(None)
    if not display:
        sys.exit("desktop: no X display")
    root, parent, windows, count = window(), window(), ctypes.POINTER(window)(), ctypes.c_uint()
    found = [ctypes.byref(each) for each in (root, parent, windows, count)]
    x.XQueryTree(display, x.XDefaultRootWindow(display), *found)
    for each in windows[: count.value]:
        event = ClientMessage(type=33, window=each, format=32)
        event.message_type = x.XInternAtom(display, b"WM_PROTOCOLS", 0)
        event.data[0] = x.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
        x.XSendEvent(display, each, 0, 0, ctypes.byref(event))
    x.XCloseDisplay(display)
    print(f"desktop: asked {count.value} window(s) to close", flush=True)


{"tray": tray, "close": close}[sys.argv[1]]()
