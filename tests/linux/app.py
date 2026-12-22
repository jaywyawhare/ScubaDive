import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gtk


def say(*words: str) -> None:
    """Prints one event.
    @param words str - what happened
    """
    print("APP", *words, flush=True)


window = Gtk.Window(title="Test app")
window.set_default_size(500, 300)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12, margin=20)
button = Gtk.Button(label="Press me")
button.connect("clicked", lambda _: say("pressed"))
entry = Gtk.Entry(placeholder_text="Your name")
entry.connect("changed", lambda e: say("text", e.get_text()))
entry.connect("activate", lambda _: say("enter"))
password = Gtk.Entry(placeholder_text="Password", visibility=False)
password.connect("changed", lambda e: say("PASSWORD TYPED"))
for widget in (button, entry, password):
    box.pack_start(widget, False, False, 0)
window.add(box)
window.connect("destroy", Gtk.main_quit)
window.show_all()
Gtk.main()
