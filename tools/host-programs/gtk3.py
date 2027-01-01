"""A GTK 3 program with what programs have, for tools/host-programs-e2e.py: gtk3.py <log>

It writes into the log what it is told, and where its parts are in its content: `at <part> <x> <y> <width> <height>`,
after `content <width> <height>` -- what lies above and around that in the window's picture is a title bar of the
toolkit's own. Its keys: F5 copies the picture /tmp/home/pic.png, F6 pastes one, F9 maximises, F11 fills the screen.
"""
import sys

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, GdkPixbuf, Gtk  # noqa: E402

LOG = open(sys.argv[1], "a", buffering=1)
PARTS = {}


def say(*words):
    print(*words, file=LOG)


def row(label, does=None, under=None):
    item = Gtk.MenuItem(label=label)
    if under:
        menu = Gtk.Menu()
        for one in under:
            menu.append(one)
        item.set_submenu(menu)
    item.connect("select", lambda *_: say("over", label))
    item.connect("activate", lambda *_: (say("chose", label), does and does()))
    return item


def dialog():
    asks = Gtk.MessageDialog(transient_for=window, modal=True, message_type=Gtk.MessageType.QUESTION, buttons=Gtk.ButtonsType.YES_NO, text="Really?")
    asks.set_default_response(Gtk.ResponseType.YES)
    answer = asks.run()
    asks.destroy()
    say("answered", {Gtk.ResponseType.YES: "yes", Gtk.ResponseType.NO: "no"}.get(answer, answer))


def chooser():
    asks = Gtk.FileChooserDialog(title="Open", transient_for=window, action=Gtk.FileChooserAction.OPEN)
    asks.add_buttons("Cancel", 0, "Open", 1)
    asks.set_default_response(1)
    asks.set_current_folder("/tmp/home")
    answer, file = asks.run(), asks.get_filename()
    asks.destroy()
    say("file", file if answer == 1 else None)


def another():
    other = Gtk.Window(title="Second")
    other.set_default_size(300, 200)
    other.add(Gtk.Label(label="the second window"))
    other.connect("destroy", lambda *_: say("the second window closed"))
    other.show_all()


def keyed(_, event):
    name = Gdk.keyval_name(event.keyval)
    say("key", name)
    if name == "F5":
        clipboard.set_image(GdkPixbuf.Pixbuf.new_from_file("/tmp/home/pic.png"))
    elif name == "F6":
        picture = clipboard.wait_for_image()
        say("pasted", *((picture.get_width(), picture.get_height()) if picture else ("nothing",)))
    elif name == "F9":
        window.unmaximize() if window.is_maximized() else window.maximize()
    elif name == "F11":
        window.unfullscreen() if keyed.full else window.fullscreen()
        keyed.full = not keyed.full


def where(*_):
    size = content.get_allocated_width(), content.get_allocated_height()
    places = {name: part.translate_coordinates(content, 0, 0) for name, part in PARTS.items()}
    # (By X11 it is given its size before its parts are there.)
    if size == where.last or size[0] < 2 or None in places.values():
        return
    where.last = size
    say("content", *size)
    for name, place in places.items():
        say("at", name, *place, PARTS[name].get_allocated_width(), PARTS[name].get_allocated_height())
    # The divider is between the two ends.
    left, right = places["drag"][0] + source.get_allocated_width(), places["drop"][0]
    say("at", "split", left, places["drop"][1], right - left, target.get_allocated_height())


window = Gtk.Window(title="Gtk3 test")
window.set_default_size(600, 400)
clipboard = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
content = Gtk.VBox()

bar = Gtk.MenuBar()
deep = row("More", under=[row("One"), row("Two", under=[row("Deep")])])
PARTS["file"] = row("File", under=[row("Dialog", dialog), row("Chooser", chooser), row("Another", another), deep, row("Quit", Gtk.main_quit)])
PARTS["long"] = row("Long", under=[row("L%d" % n) for n in range(24)])
for one in ("file", "long"):
    bar.append(PARTS[one])
content.pack_start(bar, False, False, 0)

line = Gtk.HBox()
combo = PARTS["combo"] = Gtk.ComboBoxText()
for n in range(30):
    combo.append_text("choice %d" % n)
combo.set_active(3)
combo.connect("changed", lambda c: say("combo", c.get_active_text()))
button = PARTS["button"] = Gtk.Button(label="Button")
button.set_tooltip_text("a tooltip of the button")
button.connect("clicked", lambda *_: say("button"))
popover = Gtk.Popover()
popover.add(Gtk.Label(label="inside the popover\nof two lines", margin=20))
popover.get_child().show()
opens = PARTS["popover"] = Gtk.MenuButton(label="Popover")
opens.set_popover(popover)
link = PARTS["link"] = Gtk.LinkButton(uri="https://example.invalid/", label="a link")
link.connect("activate-link", lambda *_: say("link") or True)
for one in (combo, button, opens, link):
    line.pack_start(one, False, False, 4)
content.pack_start(line, False, False, 4)

entry = PARTS["entry"] = Gtk.Entry()
entry.connect("changed", lambda e: say("entry", repr(e.get_text())))
words = Gtk.ListStore(str)
for one in ("complete one", "complete two", "complete three"):
    words.append([one])
completion = Gtk.EntryCompletion()
completion.set_model(words)
completion.set_text_column(0)
completion.set_minimum_key_length(4)
entry.set_completion(completion)
content.pack_start(entry, False, False, 4)

text = Gtk.TextView()
text.get_buffer().set_text("text\n" * 100)
text.get_buffer().connect("changed", lambda b: say("text", repr(b.get_text(b.get_start_iter(), b.get_end_iter(), True)[:60])))
scrolled = PARTS["text"] = Gtk.ScrolledWindow()
scrolled.add(text)
scrolled.get_vadjustment().connect("value-changed", lambda a: say("scrolled", round(a.get_value())))
content.pack_start(scrolled, True, True, 0)

takes = [Gtk.TargetEntry.new("text/plain", 0, 0)]
source = PARTS["drag"] = Gtk.EventBox()
source.add(Gtk.Label(label="DRAG ME", margin=10))
source.drag_source_set(Gdk.ModifierType.BUTTON1_MASK, takes, Gdk.DragAction.COPY)
block = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, 40, 20)
block.fill(0xc80078ff)
source.drag_source_set_icon_pixbuf(block)
source.connect("drag-data-get", lambda w, c, data, i, t: data.set_text("dragged", -1))
source.connect("drag-end", lambda *_: say("the drag ended"))
target = PARTS["drop"] = Gtk.EventBox()
target.add(Gtk.Label(label="DROP HERE", margin=10))
target.drag_dest_set(Gtk.DestDefaults.ALL, takes, Gdk.DragAction.COPY)
target.connect("drag-data-received", lambda w, c, x, y, data, i, t: say("dropped", data.get_text()))
context = Gtk.Menu()
for n in range(6):
    context.append(row("C%d" % n))
context.show_all()
target.connect("button-press-event", lambda _, event: event.button == 3 and (context.popup_at_pointer(event) or True))
ends = Gtk.Paned(wide_handle=True)
ends.pack1(source, True, False)
ends.pack2(target, True, False)
content.pack_start(ends, False, False, 0)

keyed.full, where.last = False, None
window.connect("key-press-event", keyed)
content.connect_after("size-allocate", where)
window.connect_after("map-event", where)
window.connect("focus-in-event", lambda *_: say("has the keyboard"))
window.connect("destroy", Gtk.main_quit)
window.add(content)
window.show_all()
say("up", type(Gdk.Display.get_default()).__name__)
Gtk.main()
say("ended")
