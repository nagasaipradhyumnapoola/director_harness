"""A window of the tests' own: a price, a button that adds it, and the total."""
import gi

gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk

GLib.set_prgname("till")
w = Gtk.Window(title="Shop till")
w.set_default_size(300, 160)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10, margin=20)
price = Gtk.Entry(text="0")
price.get_accessible().set_name("Price")
add = Gtk.Button(label="Add")
total = Gtk.Label(label="Total 0")
total.sum = 0


def pay(_):
    total.sum += int(price.get_text())
    total.set_text(f"Total {total.sum}")


add.connect("clicked", pay)
for x in (price, add, total):
    box.add(x)
w.add(box)
w.connect("destroy", Gtk.main_quit)
w.show_all()
Gtk.main()
