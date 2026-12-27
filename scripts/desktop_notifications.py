"""A desktop that shows no notification, and writes down what it was to show: a line each, for
verify_desktop.py. It needs PyGObject, and a session bus of its own."""

import json
import sys

from gi.repository import Gio, GLib

API = """<node><interface name="org.freedesktop.Notifications">
<method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/>
<arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
<arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/>
<arg type="u" direction="out"/></method>
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="GetServerInformation"><arg type="s" direction="out"/><arg type="s" direction="out"/>
<arg type="s" direction="out"/><arg type="s" direction="out"/></method>
<method name="CloseNotification"><arg type="u" direction="in"/></method></interface></node>"""
ANSWERS = {
    "Notify": GLib.Variant("(u)", (7,)),
    "GetCapabilities": GLib.Variant("(as)", (["body", "actions"],)),
    "GetServerInformation": GLib.Variant("(ssss)", ("fixture", "skel", "1", "1.2")),
}


def main():
    told = open(sys.argv[1], "a", buffering=1)

    def call(_bus, _sender, _path, _interface, method, values, invocation):
        if method == "Notify":
            told.write(json.dumps(values.unpack()[3:5]) + "\n")
        invocation.return_value(ANSWERS.get(method))

    def ready(bus, _name):
        own = Gio.DBusNodeInfo.new_for_xml(API).interfaces[0]
        bus.register_object("/org/freedesktop/Notifications", own, call, None, None)

    name = "org.freedesktop.Notifications"
    Gio.bus_own_name(Gio.BusType.SESSION, name, 0, ready, None, None)
    GLib.MainLoop().run()


if __name__ == "__main__":
    main()
