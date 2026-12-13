#!/usr/bin/env python3
"""Pictures of the comparison picks' new looks in a test copy, dark and light, for the Designer check: the
"Copied to clipboard" notice, the question a program setting the clipboard brings up, a link's hover text, a mark
just jumped to, the paste question, Advanced Paste, a pinned tab and the tab's right-click menu.

  python3 parity/tests/pictures_picks.py OUT [--exe PATH]          (on Linux inside linux/scripts/session.sh)

Settings and the menus are drawn by their window tests (`cargo test`, pictures in `target/pictures/`).
"""
import argparse, os, sys, time
REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(REPO, "parity", "tests"))
import bridge

parser = argparse.ArgumentParser()
parser.add_argument("out")
parser.add_argument("--exe", default="")
parser.add_argument("--set", default="1", help="1: the first picks' looks; 2: read-only, macros, overview, restored line, print")
args = parser.parse_args()
OUT = os.path.abspath(args.out)
os.makedirs(OUT, exist_ok=True)
log = open(os.path.join(OUT, "pictures.log"), "a")


def say(*parts):
    print(*parts, file=log, flush=True)


app = bridge.RustApp(REPO, args.exe or None)
b = app.bridge
posix = app.shell == "posix"


def picture(name, settle=0.3, window="main"):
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
    b.call("command", name=name)
    time.sleep(settle)


def run(line, settle=1.5):
    b.call("type", text=line + app.enter)
    time.sleep(settle)


def fresh(scheme):
    app.start()
    b.call("settings-page", page="Colors")
    time.sleep(0.5)
    b.call("settings-set", page="Colors", label="Color scheme", value=scheme)
    time.sleep(1.0)
    b.call("window-focus", on=True)


def scenes(prefix):
    # The Copied notice: shown for a second and a half after a copy.
    run("echo COPY" + ('""' if posix else "^") + "ME")
    cmd("select-all", 0.3)
    cmd("copy", 0.1)
    picture(prefix + "copied-notice", settle=0.2)
    cmd("select-none", 2.0)
    # The clipboard question.
    if posix:
        run("printf '\\033]52;c;%s\\007' \"$(printf 'scp build.tar.gz admin@web1:/srv/releases/' | base64)\"")
    else:
        run("python -c \"import base64,sys;sys.stdout.write(chr(27)+']52;c;'+base64.b64encode(b'scp build.tar.gz admin@web1:/srv/releases/').decode()+chr(7))\"", 2.5)
    picture(prefix + "clipboard-question", settle=0.8)
    try:
        b.call("answer", response="Don't Allow")
    except Exception as error:
        say("answer", error)
    time.sleep(0.6)
    # A link under the pointer with the key held: underlined, with its target as hover text.
    run("clear" if posix else "cls", 1.0)
    run("printf '%s\\n' 'see https://example.com/docs/install.' && seq 1 3" if posix else "echo see https://example.com/docs/install.& echo 1& echo 2& echo 3")
    b.call("mouse", kind="move", row=1, column=12, command=True, hold=True)
    picture(prefix + "link-hover", settle=0.8)
    b.call("mouse", kind="move", row=6, column=30)
    # Jump to Previous Mark: the marked line tinted for a moment at the top.
    # Marks come from the Return key itself.
    b.call("type", text="seq 1 80" if posix else "for /l %i in (1,1,80) do @echo %i")
    b.call("keys", keys=["Enter"])
    time.sleep(1.5)
    cmd("previous-mark", 0.15)
    picture(prefix + "mark-jump", settle=0.0)
    cmd("next-mark", 1.0)
    # The question before a paste with line breaks, and Advanced Paste.
    app.set_clipboard(text="echo first line\necho second line\necho third line\n")
    cmd("paste", 0.8)
    picture(prefix + "paste-sheet", settle=0.3)
    b.call("answer", response="Cancel")
    time.sleep(0.6)
    app.set_clipboard(text="ssh admin@web1 'systemctl restart nginx'")
    cmd("advanced-paste", 0.8)
    picture(prefix + "advanced-paste", settle=0.3)
    b.call("answer", response="Cancel")
    time.sleep(0.6)
    # A pinned tab, then the tab's right-click menu, last: it stays open.
    cmd("new-tab", 1.5)
    cmd("pin-tab", 0.8)
    cmd("new-tab", 1.5)
    for kind in ("down", "up"):
        b.call("pointer", kind=kind, x=40, y=57, button="secondary")
        time.sleep(0.1)
    picture(prefix + "tab-menu", settle=0.8)


def scenes_2(prefix):
    # Read-only: its badge, then its badge under a recording's.
    run("ls -la /usr" if posix else "dir C:\\Windows\\System32\\drivers")
    cmd("read-only", 0.5)
    picture(prefix + "read-only")
    cmd("read-only", 0.5)
    # A macro being recorded, named, and played.
    menu = lambda item: (b.call("menu", path="Shell ▸ Macros ▸ " + item), time.sleep(0.6))
    menu("Start Recording")
    run("echo deploying", 1.6)
    picture(prefix + "macro-recording")
    run("echo done", 1.0)
    menu("Stop Recording…")
    picture(prefix + "macro-save")
    b.call("answer", response="Save", fields=["Deploy web"], heading="Save the recorded macro?")
    time.sleep(0.6)
    picture(prefix + "macro-first-use")
    b.call("answer", response="Store as Plain Text", fields=[], heading="Create an Administrator Password")
    time.sleep(0.8)
    b.call("answer", response="Store as Plain Text", fields=[])
    time.sleep(0.8)
    menu("Deploy web")
    picture(prefix + "macro-playing", settle=0.1)
    time.sleep(3)
    menu("Manage Macros…")
    picture(prefix + "macros-window", settle=1.5, window="macros")
    for page in ("Shortcuts",):
        b.call("settings-page", page=page)
        picture(prefix + "settings-shortcuts", settle=1.5, window="settings")
    b.call("close-settings")
    # Terminal Inspector, the tab overview, and Move Tab to New Window in the tab's menu.
    cmd("inspector", 1.0)
    cmd("inspector", 0.5)
    for line in ("seq 1 50" if posix else "for /l %i in (1,1,50) do @echo %i", "printf '\\033[31mred \\033[32mgreen\\033[0m\\n'" if posix else "echo hello"):
        cmd("new-tab", 1.2)
        run(line)
    cmd("split-vertical", 1.2)
    cmd("tab-overview", 1.0)
    picture(prefix + "overview")
    cmd("tab-overview", 0.6)
    for kind in ("down", "up"):
        b.call("pointer", kind=kind, x=40, y=57, button="secondary")
        time.sleep(0.1)
    picture(prefix + "tab-menu", settle=0.8)
    b.call("keys", keys=["Escape"])
    # A printed session, as the PDF the system's printer driver makes.
    cmd("tab-1", 0.8)
    with open(os.path.join(app.home, "colors.py"), "w") as f:
        f.write("for i in range(90):\n    print('\\033[3%dm%3d %s\\033[0m' % (i % 8, i, 'abcdefghij' * 7))\n")
    run(("python3 " if posix else "python ") + os.path.join(app.home, "colors.py"), 2.0)
    b.call("choose-file", path=os.path.join(OUT, prefix + "printed.pdf"))
    cmd("print", 6.0)
    # Session restore: the line under what was there before.
    b.call("keep-session")
    cmd("tab-1", 0.6)
    app.stop()
    app.start(fresh=False)
    b.call("window-focus", on=True)
    time.sleep(1.5)
    cmd("tab-1", 0.8)
    picture(prefix + "restored")
    if not posix:
        # ConPTY starts on a clean screen: what was restored is in the scrollback above it.
        for _ in range(12):
            b.call("mouse", kind="wheel", row=3, column=10, delta=1)
            time.sleep(0.1)
        picture(prefix + "restored-scrolled")


def scenes_3(prefix):
    # Text styles and wide characters, beside each other, in the window and on paper.
    script = os.path.join(app.home, "styles.py")
    with open(script, "w", encoding="utf-8") as f:
        f.write("import sys\nsys.stdout.reconfigure(encoding='utf-8')\n"
                "for code, name in ((0, 'plain'), (1, 'bold'), (3, 'italic'), ('1;3', 'bold italic'), (2, 'dim'), (4, 'underlined'), ('3;31', 'red italic'), ('3;7', 'italic inverse')):\n"
                "    print(f'\\033[{code}mThe quick brown fox, {name}\\033[0m  and upright again')\n"
                "print('abc \u6f22\u5b57\u304b\u306a\ud55c\uad6d\uc5b4 Hg | \u00e9 \u2500\u2500\u253c\u2500 \u2713')\n"
                "print('abcdefghijklmnopqrs Hg |')\n")
    run(("clear; python3 " if posix else "cls & python ") + script, 2.5)
    picture(prefix + "styles")
    b.call("choose-file", path=os.path.join(OUT, prefix + "styles.pdf"))
    cmd("print", 6.0)
    if prefix == "":
        cmd("take-screenshot", 2.0)
    b.call("keep-session")
    app.stop()
    app.start(fresh=False)
    time.sleep(1.5)
    picture(prefix + "styles-restored")
    if not posix:
        for _ in range(12):
            b.call("mouse", kind="wheel", row=3, column=10, delta=1)
            time.sleep(0.1)
        picture(prefix + "styles-restored")


scenes = {"2": scenes_2, "3": scenes_3}.get(args.set, scenes)
try:
    for scheme, prefix in (("Dark", ""), ("Light", "light-")):
        fresh(scheme)
        scenes(prefix)
        app.stop()
except Exception as error:
    say("FAILED", repr(error))
finally:
    app.stop()
    say("done")
