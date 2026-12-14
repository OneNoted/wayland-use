from desktop import run
from gi.repository import Gio, GLib


def check_bystander(target):
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    address, = bus.call_sync("org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus", "GetAddress",
                             None, None, 0, 1000).unpack()
    flags = Gio.DBusConnectionFlags
    auth = flags.AUTHENTICATION_CLIENT | flags.MESSAGE_BUS_CONNECTION
    client = Gio.DBusConnection.new_for_address_sync(address, auth)
    root = "/org/a11y/atspi/accessible/root"
    seen = []

    def connect(_bus, _name, _path, _iface, method, _args, reply):
        seen.append(method)
        reply.return_value(GLib.Variant("(s)", ("",)))

    info = Gio.DBusNodeInfo.new_for_xml("""<node><interface name="org.a11y.atspi.Application">
        <method name="GetApplicationBusAddress"><arg type="s" direction="out"/></method>
    </interface></node>""")
    client.register_object(root, info.interfaces[0], connect)
    reg = GLib.Variant("((so))", ((client.get_unique_name(), root),))
    client.call_sync("org.a11y.atspi.Registry", root, "org.a11y.atspi.Socket", "Embed", reg, None, 0, 1000)
    try:
        assert run(target, "return desktop.window().read('Message')") == ""
        context = GLib.MainContext.default()
        while context.iteration(False):
            pass
        assert not seen, seen
    finally:
        client.close_sync()
    print("PASS  control lookup left the unrelated accessibility app alone")
