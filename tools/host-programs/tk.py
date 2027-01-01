"""A Tk program (X11 alone) with what programs have, for tools/host-programs-e2e.py: tk.py <log>

What it writes is as in gtk3.py, beside it; its menu bar lies above its content, as a title bar would.
"""
import sys
import tkinter
from tkinter import filedialog, messagebox, ttk

LOG = open(sys.argv[1], "a", buffering=1)


def say(*words):
    print(*words, file=LOG)


def rows(menu, labels):
    for label in labels:
        menu.add_command(label=label, command=lambda label=label: say("chose", label))

    def over(event):
        # (A bar's menus are copies that Tk makes of these, and it is the copy that has a row under the pointer.)
        at = root.tk.call(str(event.widget), "index", "active")
        if at not in ("none", ""):
            say("over", menu.entrycget(at, "label"))

    menu.bind("<<MenuSelect>>", over)


def another():
    other = tkinter.Toplevel(root)
    other.title("Second")
    other.geometry("300x200")
    tkinter.Label(other, text="the second window").pack()


def where(event):
    size = root.winfo_width(), root.winfo_height()
    if event.widget is not root or size == where.last:
        return
    where.last = size
    root.update_idletasks()
    say("content", *size)
    for name, part in PARTS.items():
        say("at", name, part.winfo_rootx() - root.winfo_rootx(), part.winfo_rooty() - root.winfo_rooty(), part.winfo_width(), part.winfo_height())
    # The bar above the content: its first two menus, by the letters they are drawn with.
    for name, x in (("file", 4), ("long", 40)):
        say("at", name, x, -18, 30, 14)


root = tkinter.Tk()
root.title("Tk test")
root.geometry("600x400")
bar = tkinter.Menu(root)
root.config(menu=bar)
file = tkinter.Menu(bar, tearoff=0)
file.add_command(label="Dialog", command=lambda: say("answered", "yes" if messagebox.askyesno("Really", "Really?", parent=root) else "no"))
file.add_command(label="Chooser", command=lambda: say("file", filedialog.askopenfilename(parent=root, initialdir="/tmp/home") or None))
file.add_command(label="Another", command=another)
more, two = tkinter.Menu(file, tearoff=0), tkinter.Menu(file, tearoff=0)
rows(more, ["One"])
rows(two, ["Deep"])
more.add_cascade(label="Two", menu=two)
file.add_cascade(label="More", menu=more)
bar.add_cascade(label="File", menu=file)
long = tkinter.Menu(bar, tearoff=0)
rows(long, ["L%d" % n for n in range(24)])
bar.add_cascade(label="Long", menu=long)

line = tkinter.Frame(root)
line.pack(fill="x")
combo = ttk.Combobox(line, values=["choice %d" % n for n in range(30)])
combo.pack(side="left")
combo.bind("<<ComboboxSelected>>", lambda _: say("combo", combo.get()))
button = tkinter.Button(line, text="Button", command=lambda: say("button"))
button.pack(side="left")
holds = tkinter.StringVar()
holds.trace_add("write", lambda *_: say("entry", repr(holds.get())))
entry = tkinter.Entry(root, textvariable=holds)
entry.pack(fill="x")
split = tkinter.Frame(root, height=8, cursor="sb_v_double_arrow")
split.pack(fill="x")
text = tkinter.Text(root)
text.insert("1.0", "text\n" * 100)
text.pack(fill="both", expand=True)
text.config(yscrollcommand=lambda first, _: say("scrolled", round(float(first), 3)))
context = tkinter.Menu(root, tearoff=0)
rows(context, ["C%d" % n for n in range(6)])
text.bind("<Button-3>", lambda event: context.tk_popup(event.x_root, event.y_root))
PARTS = {"combo": combo, "button": button, "entry": entry, "text": text, "split": split}

where.last = None
root.bind("<Configure>", where)
root.bind("<FocusIn>", lambda event: event.widget is root and say("has the keyboard"))
say("up")
root.mainloop()
say("ended")
