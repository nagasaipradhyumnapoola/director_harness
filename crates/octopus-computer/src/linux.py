"""Reads and uses other apps through AT-SPI (row O-G04, ADR-082). A request is
one line of JSON, and so is its answer. Needs Python with the GObject bindings
and those of AT-SPI, which most desktops have."""
import base64
import ctypes
import ctypes.util
import json
import os
import subprocess
import sys
import time

NEEDS = ("Reading apps needs Python's bindings for AT-SPI. On Debian and Ubuntu: "
         "sudo apt install python3-gi gir1.2-atspi-2.0")
REAL = "This works only with the real pointer and keyboard. Say --front for that; the user is asked first."
GONE = "It is no longer there. Read the app again."
WAYLAND = ("Wayland does not let one app press keys or move the pointer in another. "
           "Clicking by name and setting values works.")


class Refused(Exception):
    pass


try:
    import gi

    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi, GLib

    Atspi.init()
    LACKS = None
except (ImportError, ValueError) as e:
    LACKS = f"{NEEDS} ({e})"

ROLES = {"push button": "button", "toggle button": "button", "check box": "checkbox", "radio button": "radio",
         "text": "textbox", "entry": "textbox", "password text": "textbox", "combo box": "combobox", "page tab": "tab",
         "page tab list": "tablist", "menu item": "menuitem", "check menu item": "menuitem", "label": "text",
         "table cell": "cell", "list item": "listitem", "tree item": "treeitem", "tool bar": "toolbar",
         "spin button": "spinbutton", "document web": "document", "scroll bar": "scrollbar"}
CLICKS = ("click", "press", "activate", "toggle", "jump", "select", "open", "do default")
WINDOWS = ("frame", "dialog", "window", "alert", "file chooser", "color chooser")


def role(e):
    r = e.get_role_name() or "unknown"
    return ROLES.get(r, r)


def has(e, s):
    return e.get_state_set().contains(s)


def name(e):
    n = (e.get_name() or e.get_description() or "").strip()
    return n[:400] or None


def children(e):
    return [c for c in (e.get_child_at_index(i) for i in range(min(e.get_child_count(), 2000))) if c is not None]


def text(e):
    if e.get_role_name() == "password text":
        return None
    t = e.get_text_iface()
    if t is not None:
        n = Atspi.Text.get_character_count(t)
        if n > 0:
            # A thing in a text stands there as this mark.
            return Atspi.Text.get_text(t, 0, min(n, 8000)).replace("\ufffc", "").strip() or None
    v = e.get_value_iface()
    if v is not None:
        return f"{Atspi.Value.get_current_value(v):g}"
    return None


def actions(e):
    a = e.get_action_iface()
    return [] if a is None else [(Atspi.Action.get_action_name(a, i) or "").lower()
                                 for i in range(Atspi.Action.get_n_actions(a))]


def program(pid):
    try:
        return os.readlink(f"/proc/{pid}/exe")
    except OSError:
        return "unknown"


def all_apps():
    for a in children(Atspi.get_desktop(0)):
        try:
            pid = a.get_process_id()
            if pid != os.getpid():
                yield a, pid
        except GLib.Error:
            continue


def windows(a):
    return [(i, w) for i, w in enumerate(children(a)) if w.get_role_name() in WINDOWS]


def apps():
    out = []
    for a, pid in all_apps():
        n = name(a) or "unknown"
        exe = program(pid)
        # Many apps are one interpreter: what they call themselves tells them apart.
        own = os.path.basename(exe).lower().startswith(("python", "node", "java", "gjs", "electron", "unknown"))
        ws = [{"id": i, "title": name(w) or n, "hidden": not has(w, Atspi.StateType.SHOWING),
               "front": has(w, Atspi.StateType.ACTIVE)} for i, w in windows(a)]
        if ws:
            out.append({"id": f"{exe} {n}" if own else exe, "name": n, "pid": pid, "windows": ws})
    return out


def window(q):
    for a, pid in all_apps():
        if pid == q["pid"]:
            for i, w in windows(a):
                if i == q["window"]:
                    return w
    raise Refused("That window is closed.")


def read(w, q):
    most = q.get("most") or 1500
    nodes, more = [], 0
    todo = [(w, [])]
    while todo:
        e, path = todo.pop()
        try:
            if len(nodes) >= most:
                more += 1
                continue
            s, state, acts = e.get_state_set(), [], []
            T = Atspi.StateType
            r = role(e)
            if path and not s.contains(T.SHOWING) and r not in ("menuitem", "menu"):
                continue
            if not s.contains(T.SENSITIVE) and not s.contains(T.ENABLED) and r not in ("text", "panel", "filler"):
                state.append("disabled")
            for x, word in ((T.FOCUSED, "focused"), (T.CHECKED, "checked"), (T.PRESSED, "checked"), (T.INDETERMINATE, "mixed"),
                            (T.SELECTED, "selected"), (T.EXPANDED, "open")):
                if s.contains(x) and word not in state:
                    state.append(word)
            if e.get_role_name() == "password text":
                state.append("password")
            names = actions(e)
            if any(n in names for n in CLICKS):
                acts.append("click")
            if s.contains(T.EDITABLE) or r in ("combobox", "slider", "spinbutton"):
                acts.append("set")
            n = {"path": path, "role": r}
            called, value = name(e), text(e)
            if called:
                n["name"] = called
            if value and value != called:
                n["value"] = value
            if state:
                n["state"] = state
            if acts:
                n["acts"] = acts
            nodes.append(n)
            if len(path) < 60:
                todo += [(c, [*path, i]) for i, c in reversed(list(enumerate(children(e))))]
        except GLib.Error:
            continue  # It went away while it was read.
    return {"title": name(w) or "", "front": has(w, Atspi.StateType.ACTIVE), "nodes": nodes, "more": more}


def at(w, q):
    e = w
    for i in q["path"]:
        e = e.get_child_at_index(i) if i < e.get_child_count() else None
        if e is None:
            raise Refused(GONE)
    if role(e) != q["role"] or (role(e) != "textbox" and name(e) != q.get("name")):
        raise Refused("Something else is there now. Read the app again.")
    return e


def press(e, names):
    a = e.get_action_iface()
    for want in names:
        for i, n in enumerate(actions(e)):
            if n == want:
                return Atspi.Action.do_action(a, i)
    return False


def after(w):
    time.sleep(0.12)
    return {"front": has(w, Atspi.StateType.ACTIVE)}


def put(e, value):
    r = role(e)
    if r in ("checkbox", "radio", "button") and value in ("true", "false"):
        on = has(e, Atspi.StateType.CHECKED) or has(e, Atspi.StateType.PRESSED)
        if on != (value == "true"):
            press(e, CLICKS)
        return
    t = e.get_editable_text_iface()
    if t is not None and has(e, Atspi.StateType.EDITABLE):
        if Atspi.EditableText.set_text_contents(t, value):
            return
    v = e.get_value_iface()
    if v is not None:
        try:
            Atspi.Value.set_current_value(v, float(value))
            return
        except ValueError:
            raise Refused("It takes a number.") from None
    if r == "combobox":
        found, todo = [], children(e)
        while todo:
            c = todo.pop(0)
            if role(c) in ("menuitem", "listitem", "option"):
                if name(c) == value:
                    up = c.get_parent()
                    s = up.get_selection_iface() if up else None
                    if press(c, CLICKS) or (s and Atspi.Selection.select_child(s, c.get_index_in_parent())):
                        return
                found.append(name(c) or "")
            todo += children(c)
        raise Refused("There is no such choice. There are: " + ", ".join(found[:40]))
    raise Refused("Nothing can be put into it.")


def act(w, q):
    e, what = at(w, q), q["what"]
    if not has(e, Atspi.StateType.SENSITIVE) and not has(e, Atspi.StateType.ENABLED):
        raise Refused("It is switched off now.")
    if what == "click":
        if not press(e, CLICKS):
            x, y = middle(e)
            front(w, q)
            pointer(x, y, "left")
    elif what in ("right", "double"):
        x, y = middle(e)
        front(w, q)
        pointer(x, y, what)
    elif what in ("expand", "collapse"):
        if has(e, Atspi.StateType.EXPANDED) != (what == "expand") and not press(e, ("expand or contract", *CLICKS)):
            raise Refused("It does not open or close.")
    elif what == "set":
        put(e, q.get("text") or "")
    elif what == "add":
        t = e.get_editable_text_iface()
        if t is None or not has(e, Atspi.StateType.EDITABLE):
            raise Refused("Nothing can be typed into it.")
        more = q.get("text") or ""
        where = Atspi.Text.get_caret_offset(e.get_text_iface())
        Atspi.EditableText.insert_text(t, max(where, 0), more, len(more.encode()))
    elif what == "scroll":
        kids = [c for c in children(e) if role(c) == "scrollbar"] or [e]
        by = q.get("text") or "down"
        for c in kids:
            v = c.get_value_iface()
            if v is not None and has(c, Atspi.StateType.HORIZONTAL) == (by in ("left", "right")):
                now, low, high = (f(v) for f in (Atspi.Value.get_current_value, Atspi.Value.get_minimum_value,
                                                 Atspi.Value.get_maximum_value))
                step = (high - low) / 5 * (1 if by in ("down", "right") else -1)
                Atspi.Value.set_current_value(v, min(max(now + step, low), high))
                break
        else:
            raise Refused("It does not scroll.")
    else:
        raise Refused("This is not something that can be done with it.")
    return after(w)


def extent(e):
    c = e.get_component_iface()
    if c is None:
        raise Refused("It has no place on the screen.")
    r = Atspi.Component.get_extents(c, Atspi.CoordType.SCREEN)
    if r.width <= 0 or r.height <= 0:
        raise Refused("It is out of view. Scroll to it first.")
    return r


def middle(e):
    r = extent(e)
    return r.x + r.width // 2, r.y + r.height // 2


def on_x():
    """The X server, for the real pointer and keyboard."""
    if os.environ.get("WAYLAND_DISPLAY") or not os.environ.get("DISPLAY"):
        raise Refused(WAYLAND)
    x, t = ctypes.util.find_library("X11"), ctypes.util.find_library("Xtst")
    if not x or not t:
        raise Refused("The pointer and keyboard need libXtst. On Debian and Ubuntu: sudo apt install libxtst6")
    x, t = ctypes.CDLL(x), ctypes.CDLL(t)
    x.XOpenDisplay.restype = ctypes.c_void_p
    x.XStringToKeysym.restype = ctypes.c_ulong
    x.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
    for f in (x.XFlush, x.XCloseDisplay):
        f.argtypes = [ctypes.c_void_p]
    t.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
    t.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
    t.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]
    d = x.XOpenDisplay(None)
    if not d:
        raise Refused("There is no screen here.")
    return x, t, d


def front(w, q):
    if not q.get("front"):
        raise Refused(REAL)
    on_x()
    c = w.get_component_iface()
    if c is not None:
        Atspi.Component.grab_focus(c)
    time.sleep(0.1)


def pointer(x, y, how, to=None):
    lib, t, d = on_x()
    n = 3 if how == "right" else 1

    def move(x, y):
        t.XTestFakeMotionEvent(d, -1, int(x), int(y), 0)
        lib.XFlush(d)
        time.sleep(0.02)

    move(x, y)
    for _ in range(2 if how == "double" else 1):
        t.XTestFakeButtonEvent(d, n, 1, 0)
        for i in range(1, 13) if to else ():
            move(x + (to[0] - x) * i / 12, y + (to[1] - y) * i / 12)
        t.XTestFakeButtonEvent(d, n, 0, 0)
        lib.XFlush(d)
        time.sleep(0.05)
    lib.XCloseDisplay(d)


KEYS = {"ctrl": "Control_L", "control": "Control_L", "alt": "Alt_L", "shift": "Shift_L", "enter": "Return", "return": "Return",
        "tab": "Tab", "escape": "Escape", "esc": "Escape", "space": "space", "backspace": "BackSpace", "delete": "Delete",
        "insert": "Insert", "home": "Home", "end": "End", "pageup": "Prior", "pagedown": "Next", "left": "Left", "up": "Up",
        "right": "Right", "down": "Down"}


def keys(names):
    lib, t, d = on_x()
    codes = []
    for k in names.split("+"):
        k = k.strip()
        sym = KEYS.get(k.lower(), k.upper() if k[:1] in "fF" and k[1:].isdigit() else k)
        c = lib.XKeysymToKeycode(d, lib.XStringToKeysym(sym.encode()))
        if not c:
            raise Refused(f"There is no key {k}.")
        codes.append(c)
    for on, these in ((1, codes), (0, codes[::-1])):
        for c in these:
            t.XTestFakeKeyEvent(d, c, on, 0)
    lib.XFlush(d)
    lib.XCloseDisplay(d)


def point(w, q):
    front(w, q)
    r = extent(w)

    def spot(x, y):
        if not (0 <= x < r.width and 0 <= y < r.height):
            raise Refused("That is outside of the window.")
        return r.x + x, r.y + y

    to = spot(q["to_x"], q["to_y"]) if q.get("to_x") is not None else None
    pointer(*spot(q["x"], q["y"]), q.get("how") or "left", to)
    return after(w)


def picture(w):
    if os.environ.get("WAYLAND_DISPLAY"):
        raise Refused("Wayland does not let one app take a picture of another. What the app says can be read.")
    r = extent(w)
    try:
        gi.require_version("Gdk", "3.0")
        from gi.repository import Gdk
    except (ImportError, ValueError):
        raise Refused("A picture needs GTK 3's bindings. On Debian and Ubuntu: sudo apt install gir1.2-gtk-3.0") from None
    Gdk.init([])
    p = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), r.x, r.y, r.width, r.height)
    if p is None:
        raise Refused("The window is not on the screen.")
    ok, data = p.save_to_bufferv("png", [], [])
    return {"png": base64.b64encode(data).decode(), "width": r.width, "height": r.height}


def launch(n):
    if not n:
        raise Refused("Which app?")
    subprocess.Popen([n], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                     start_new_session=True)
    return {}


def do(q):
    what = q.get("do")
    if LACKS:
        raise Refused(LACKS)
    if what == "check":
        return {"system": "linux", "keys": not os.environ.get("WAYLAND_DISPLAY")}
    if what == "apps":
        return apps()
    if what == "launch":
        return launch(q.get("name"))
    w = window(q)
    if what == "read":
        return read(w, q)
    if what == "act":
        return act(w, q)
    if what == "point":
        return point(w, q)
    if what == "picture":
        return picture(w)
    if what == "type":
        front(w, q)
        Atspi.generate_keyboard_event(0, q.get("text") or "", Atspi.KeySynthType.STRING)
        return after(w)
    if what == "keys":
        front(w, q)
        keys(q.get("keys") or "")
        return after(w)
    raise Refused("This is not something that can be done here.")


for line in sys.stdin:
    if not line.strip():
        continue
    a = {}
    try:
        q = json.loads(line)
        a["id"] = q["id"]
        a["ok"] = do(q)
    except Refused as e:
        a["error"] = str(e)
    except Exception as e:  # noqa: BLE001
        a["error"] = f"{type(e).__name__}: {e}"
    # A line of its own, whatever else an old library printed.
    sys.stdout.write("\n" + json.dumps(a) + "\n")
    sys.stdout.flush()
