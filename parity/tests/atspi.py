"""Linux: the test copy's windows as AT-SPI shows them to screen readers, printed as JSON in the shape uia.ps1 gives
on Windows: role, identifier, name, hover text (help), enabled, toggle state, selected state, place (rect: x, y,
width, height from the top left of its window, as the app's pointer and pictures count), and for the terminal its
text.

  python3 atspi.py PID [--press IDENTIFIER] [--find TEXT]

PID is the process the test run started: the app is found among it and its descendants. A Flatpak's app talks to
the accessibility bus through a proxy outside that tree, which is the process the bus names; then the test copy is
the Herb's Terminal whose title row reads parity@scene (only one test copy runs at a time). --press acts on the element with that
identifier first, as an assistive tool would; --find gives, for the terminal, the whole word around the last match
of that text (foundWord).
"""
import json, os, sys

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

# AT-SPI's role names, as UI Automation's control types the tests compare against.
ROLES = {"push button": "Button", "button": "Button", "toggle button": "Button", "page tab": "TabItem",
         "page tab list": "Tab", "check box": "CheckBox", "terminal": "Terminal", "label": "Text",
         "text": "Edit", "entry": "Edit", "list item": "ListItem", "heading": "Text", "menu item": "MenuItem",
         "frame": "Window", "window": "Window", "dialog": "Window"}


def descendants(pid):
    """The process and every process under it."""
    children = {}
    for entry in os.listdir("/proc"):
        if entry.isdigit():
            try:
                with open(f"/proc/{entry}/stat") as f:
                    parent = int(f.read().rsplit(")", 1)[1].split()[1])
                children.setdefault(parent, []).append(int(entry))
            except (OSError, IndexError, ValueError):
                pass
    found, todo = set(), [pid]
    while todo:
        p = todo.pop()
        if p not in found:
            found.add(p)
            todo.extend(children.get(p, []))
    return found


def is_test_copy(node, depth=0):
    """A label in the title row that reads parity@scene, within the first levels of the tree."""
    if node is None or depth > 4:
        return False
    if node.get_role_name() == "label" and (node.get_name() or "").startswith("parity@scene"):
        return True
    return any(is_test_copy(node.get_child_at_index(i), depth + 1) for i in range(min(node.get_child_count(), 40)))


def find_app(pid):
    ours = descendants(pid)
    desktop = Atspi.get_desktop(0)
    apps = [desktop.get_child_at_index(i) for i in range(desktop.get_child_count())]
    for app in apps:
        try:
            if app is not None and app.get_process_id() in ours:
                return app
        except Exception:
            continue
    for app in apps:
        try:
            if app is not None and app.get_name() == "herbs-terminal" and is_test_copy(app):
                return app
        except Exception:
            continue
    return None


def states(node):
    try:
        return {s.value_nick for s in node.get_state_set().get_states()}
    except Exception:
        return set()


FIND = sys.argv[sys.argv.index("--find") + 1] if "--find" in sys.argv else None


def describe(node, depth):
    role = node.get_role_name()
    have = states(node)
    item = {"depth": depth, "role": ROLES.get(role, role), "atspiRole": role, "name": node.get_name() or "",
            "enabled": "enabled" in have or "sensitive" in have}
    try:
        identifier = node.get_accessible_id()
    except Exception:
        identifier = ""
    if identifier:
        item["identifier"] = identifier
    try:
        box = node.get_extents(Atspi.CoordType.WINDOW)
        if box.width > 0 and box.height > 0:
            item["rect"] = [box.x, box.y, box.width, box.height]
    except Exception:
        pass
    description = node.get_description()
    if description:
        item["help"] = description
    if role == "toggle button":
        item["toggle"] = "On" if ("checked" in have or "pressed" in have) else "Off"
    if role in ("page tab", "list item") or "selectable" in have or "selected" in have:
        item["selected"] = "selected" in have
    if node.get_text_iface() is not None:
        T = Atspi.Text
        try:
            whole = T.get_text(node, 0, T.get_character_count(node))
            item["text"] = whole
            line = T.get_string_at_offset(node, T.get_caret_offset(node), Atspi.TextGranularity.LINE)
            item["caretLine"] = line.content
            box = T.get_range_extents(node, line.start_offset, max(line.end_offset, line.start_offset + 1), Atspi.CoordType.SCREEN)
            item["lineRects"] = 1 if box.width > 0 and box.height > 0 else 0
            if FIND and FIND in whole:
                item["foundWord"] = T.get_string_at_offset(node, whole.rindex(FIND), Atspi.TextGranularity.WORD).content
        except Exception as error:
            item["textError"] = str(error)
    return item


def walk(node, depth, out, limit=3000):
    """The application node isn't listed: its windows are the top (depth 0), as uia.ps1 and mac_ax.py give them."""
    if node is None or len(out) >= limit:
        return
    if depth >= 0:
        out.append((node, describe(node, depth)))
    for i in range(node.get_child_count()):
        walk(node.get_child_at_index(i), depth + 1, out, limit)


def main():
    pid = int(sys.argv[1])
    press = sys.argv[sys.argv.index("--press") + 1] if "--press" in sys.argv else None
    app = find_app(pid)
    if app is None:
        print(json.dumps({"error": f"no application of process {pid} on the accessibility bus"}))
        return
    nodes = []
    walk(app, -1, nodes)
    if press:
        # An element without an identifier of its own is pressed by its name, as a screen reader user picks it.
        target = next((n for n, d in nodes if d.get("identifier") == press), None) or \
            next((n for n, d in nodes if d.get("name") == press and d.get("role") == "Button"), None)
        if target is None:
            print(json.dumps({"error": f"no element {press}"}))
            return
        action = target.get_action_iface()
        if action is None or action.get_n_actions() == 0:
            print(json.dumps({"error": f"{press} has no action"}))
            return
        action.do_action(0)
        import time
        time.sleep(1.0)
        nodes = []
        walk(app, -1, nodes)
    print(json.dumps([d for _, d in nodes], ensure_ascii=False))


if __name__ == "__main__":
    main()
