#!/usr/bin/env python3
"""Pictures of the main window of a test copy, dark and light, for the look check against the Mac's.

  linux/scripts/session.sh python3 linux/scripts/pictures.py OUT [--exe PATH]

Run it inside linux/scripts/session.sh, so the windows open in a private session. The app draws its windows' frames
on Linux, so the bridge's `picture` (the window as the app draws it) is the whole window, title row included. Names
match the Mac's pictures (`.investigation/rust/look9/`): dark ones plain, light ones with a `light-` prefix.
The smaller windows (Settings, Get Info, Manage Logins, Manage Snippets) are drawn by their window tests
(`cargo test`, pictures in `target/pictures/`): eframe takes no pictures of them in a running copy.
"""
import argparse, os, sys, time
REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(REPO, "parity", "tests"))
import bridge

parser = argparse.ArgumentParser()
parser.add_argument("out")
parser.add_argument("--exe", default="")
args = parser.parse_args()
OUT = os.path.abspath(args.out)
os.makedirs(OUT, exist_ok=True)
log = open(os.path.join(OUT, "pictures.log"), "a")

def say(*parts):
    print(*parts, file=log, flush=True)

app = bridge.RustApp(REPO, args.exe or None)
b = app.bridge

def picture(name, window="main", settle=1.0):
    time.sleep(settle)
    path = os.path.join(OUT, name + ".png")
    try:
        b.call("picture", window=window, path=path)
    except Exception as error:
        say(name, "failed:", error)
        return
    for _ in range(50):
        if os.path.exists(path):
            say(name, "saved")
            return
        time.sleep(0.1)
    say(name, "no picture arrived")

def cmd(name, settle=0.8):
    try:
        b.call("command", name=name)
    except Exception as error:
        say(name, "failed:", error)
    time.sleep(settle)

def answer(button):
    try:
        b.call("answer", response=button)
        time.sleep(0.6)
        return True
    except Exception as error:
        say("answer", button, "failed:", error)
        return False

def dialogs():
    return b.call("state").get("dialogs", [])

def scheme(name):
    b.call("settings-page", page="Colors")
    time.sleep(0.5)
    b.call("settings-set", page="Colors", label="Color scheme", value=name)
    time.sleep(1.0)

def scenes(prefix):
    picture(prefix + "main")
    cmd("new-tab"); picture(prefix + "two-tabs")
    cmd("split-vertical"); cmd("split-horizontal"); picture(prefix + "split")
    cmd("close-pane"); cmd("close-pane")
    cmd("find-in-terminal"); picture(prefix + "find-bar"); cmd("find-in-terminal")
    cmd("multiexec"); picture(prefix + "multiexec"); cmd("multiexec")
    cmd("new-tab"); picture(prefix + "three-tabs"); cmd("close-tab", 1.0)
    cmd("show-explorer", 1.5); picture(prefix + "explorer-local")
    try:
        b.call("explorer-select", names=["notes.txt"]); picture(prefix + "explorer-local-selected")
        cmd("explorer.edit", 1.5); picture(prefix + "editor-tab")
        cmd("close-tab")
    except Exception as error:
        say("explorer", error)
    cmd("close-tab", 1.0)
    cmd("connect", 1.2)
    found = dialogs()
    say("after connect:", [(d.get("heading"), d.get("buttons")) for d in found])
    if found:
        picture(prefix + "admin-password-prompt")
        answer("Not Now")
    picture(prefix + "ssh-connect")
    answer("Cancel")

def fresh(name):
    """A new test copy in the given Color scheme."""
    app.start()
    with open(os.path.join(app.home, "notes.txt"), "w", newline="\n") as f:
        f.write("Hello from Herb's Terminal.\nSecond line.\n")
    scheme(name)

try:
    for name, prefix in (("Dark", ""), ("Light", "light-")):
        fresh(name)
        scenes(prefix)
        app.stop()
        # The Main Menu last, in a copy of its own: it stays open until something is clicked.
        fresh(name)
        cmd("main-menu", 1.0); picture(prefix + "main-menu")
        app.stop()
except Exception as error:
    say("FAILED", repr(error))
finally:
    app.stop()
    say("done")
