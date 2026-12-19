"""The feature tests: one or more checks per feature in parity/features.md, the same on every system.

Each test gets a fresh app (`Context`) and ends in one outcome:
  works      every expectation held;
  broken     the feature is there but an expectation failed (the detail says what was seen);
  missing    the app has no such command, or it's greyed out;
  unverified the feature can't be checked automatically yet (the reason says why), so a person must try it.
Tests registered with `manual` don't start the app.
"""
import os
import sys
import re
import shutil
import subprocess
import time

import bridge as bridge_module

TESTS = {}      # feature id -> list of (title, function or reason)


class Outcome(Exception):
    def __init__(self, status, detail=""):
        super().__init__(detail)
        self.status, self.detail = status, detail


def test(fid, title):
    def register(function):
        TESTS.setdefault(fid, []).append((title, function))
        return function
    return register


def manual(fid, title, reason):
    TESTS.setdefault(fid, []).append((title, reason))


class Context:
    def __init__(self, app):
        self.app, self.bridge, self.platform = app, app.bridge, app.platform
        # The operating system the tests run on: features that exist on only some systems are asked of those.
        self.system = {"darwin": "mac", "win32": "windows"}.get(sys.platform, "linux")
        self.notes = []
        # Set by the runner while something watches the test copy: told when a relaunch quits it and opens it again.
        self.on_stopped = self.on_started = None

    def relaunch(self, prepare=None):
        """Quits the test copy and starts it again on the files it left (its settings, profiles and logins), as when
        the app is opened again. `prepare(data_folder)` runs in between, while it's closed."""
        self.app.stop()
        if self.on_stopped:
            self.on_stopped()
        if prepare:
            prepare(self.app.data_folder())
        self.app.start(fresh=False)
        if self.on_started:
            self.on_started()

    # State
    def state(self):
        return self.bridge.call("state")

    def window(self, state=None):
        windows = (state or self.state())["windows"]
        if not windows:
            raise Outcome("broken", "no window is open")
        return windows[-1]

    def tabs(self, state=None):
        return self.window(state)["tabs"]

    def tab(self, state=None):
        return next(t for t in self.tabs(state) if t["selected"])

    def panes(self, state=None):
        return self.tab(state)["panes"]

    def pane(self, state=None):
        panes = self.panes(state)
        return next((p for p in panes if p["focused"]), panes[0] if panes else None)

    def text(self, state=None):
        pane = self.pane(state)
        return pane["text"] if pane else ""

    # Acting
    def command(self, name, settle=0.8):
        result = self.bridge.call("command", name=name)
        if result == "unsupported":
            raise Outcome("unverified", f"this platform's test bridge can't run `{name}` yet")
        if result == "missing":
            raise Outcome("missing", f"no `{name}` command")
        if result == "disabled":
            raise Outcome("missing", f"`{name}` is greyed out")
        time.sleep(settle)

    def probe(self, *names, enabled=True):
        for name in names:
            result = self.bridge.call("probe", name=name)
            if result == "unsupported":
                raise Outcome("unverified", f"this platform's test bridge can't reach `{name}` yet")
            if result == "missing" or (enabled and result == "disabled"):
                raise Outcome("missing", f"`{name}` is {'not there' if result == 'missing' else 'greyed out'}")

    def context_menu(self):
        """The focused terminal's right-click menu: a list of {"title", "enabled"}."""
        result = self.bridge.call("context-menu")
        if result == "unsupported":
            raise Outcome("unverified", "this platform's test bridge can't open the right-click menu yet")
        if result == "missing":
            raise Outcome("missing", "the terminal has no right-click menu")
        return result

    def expect_menu(self, *titles):
        """The right-click menu has these items, in this order."""
        menu = [item["title"] for item in self.context_menu()]
        absent = [title for title in titles if title not in menu]
        if absent:
            raise Outcome("missing", f"the right-click menu has no {', '.join(absent)} (it has: {', '.join(menu)})")
        order = [menu.index(title) for title in titles]
        self.expect(order == sorted(order), f"the right-click menu's order differs: {', '.join(menu)}")

    def choose(self, title, settle=0.8):
        """Chooses an item of the focused terminal's right-click menu."""
        result = self.bridge.call("context-choose", title=title)
        if result == "missing":
            raise Outcome("missing", f"the right-click menu has no {title}")
        if result == "disabled":
            raise Outcome("missing", f"{title} is greyed out in the right-click menu")
        time.sleep(settle)

    def type(self, text, settle=0.6):
        self.bridge.call("type", text=text)
        time.sleep(settle)

    def run(self, posix, cmd=None, settle=1.0):
        line = posix if self.app.shell == "posix" else (cmd if cmd is not None else posix)
        self.type(line + self.app.enter, settle)

    def say(self, word, settle=1.0):
        """Prints `word` without it appearing in the typed line, so finding it proves the shell ran it."""
        posix = f'echo {word[:2]}""{word[2:]}'
        cmd = f"echo {word[:2]}^{word[2:]}"
        self.run(posix, cmd, settle)
        return word

    def cd_root(self):
        self.run("cd /", "cd \\")

    def pwd(self):
        self.run("pwd", "cd")

    def answer(self, response, fields=None, heading=None):
        self.bridge.call("answer", response=response, fields=fields or [], heading=heading)
        time.sleep(0.8)

    def until(self, check, what, timeout=6):
        """Polls the state until `check(state)` is true; otherwise the feature is broken."""
        deadline, state = time.time() + timeout, None
        while time.time() < deadline:
            state = self.state()
            try:
                if check(state):
                    return state
            except (KeyError, IndexError, StopIteration, TypeError):
                pass
            time.sleep(0.25)
        raise Outcome("broken", f"{what} (saw: {summary(state)})")

    def expect(self, condition, what):
        if not condition:
            raise Outcome("broken", what)

    def uia(self, press=None, find=None, need=()):
        """Windows: the app's windows as UI Automation shows them to screen readers (uia.ps1), after pressing the
        element with identifier `press` the way an assistive tool would. With `need`, the tree is read again (up to
        three times, as a screen reader keeps reading it) while any of those identifiers is missing: in long runs
        a read now and then comes back with the main window's own parts but none of its child windows."""
        for attempt in range(3):
            nodes = self._uia(press if attempt == 0 else None, find)
            present = {n.get("identifier") for n in nodes if isinstance(n, dict)}
            if all(identifier in present for identifier in need):
                if attempt:
                    self.notes.append(f"UI Automation showed {', '.join(need)} on read {attempt + 1}")
                return nodes
            time.sleep(1.5)
        return nodes

    def _uia(self, press=None, find=None):
        import json, subprocess
        if self.system == "linux":
            return self._atspi(press, find)
        if self.system == "mac":
            return self._ax(press, find)
        script = os.path.join(os.path.dirname(os.path.abspath(__file__)), "uia.ps1")
        arguments = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, "-ProcessId", str(self.app.process.pid)]
        if press:
            arguments += ["-Press", press]
        if find:
            arguments += ["-Find", find]
        result = subprocess.run(arguments, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=90)
        try:
            nodes = json.loads(result.stdout)
        except ValueError as error:
            raise Outcome("broken", f"UI Automation couldn't read the window: {error}: {result.stderr.strip()[-300:]} / around it {result.stdout[max(0, error.pos - 80):error.pos + 80]!r}")
        if isinstance(nodes, dict) and nodes.get("error"):
            raise Outcome("broken", f"UI Automation: {nodes['error']} ({press})")
        return nodes

    def _ax(self, press=None, find=None):
        """The Mac: the tree as VoiceOver gets it, read through Master Control (mac_ax.py), in uia.ps1's shape."""
        import mac_ax
        nodes = mac_ax.tree(self.app.process.pid, press, find)
        if isinstance(nodes, dict):
            raise Outcome("broken", f"the accessibility tree: {nodes.get('error')} ({press})")
        return nodes

    def picture(self, name, window="main"):
        """The window as it draws itself: {name}.png in the run's pictures folder, read as a Picture. `window` is
        "main" or one the bridge's `picture` names ("settings", "logins")."""
        import png
        folder = os.environ.get("HERBS_TEST_PICTURES") or os.path.join(self.app.home, "pictures")
        os.makedirs(folder, exist_ok=True)
        path = os.path.join(folder, name + ".png")
        if os.path.exists(path):
            os.remove(path)
        # The app draws its own picture of the main window, and of Settings, Manage Logins and the other windows it
        # opens by name (the bridge's `picture`).
        self.bridge.call("picture", window=window, path=path)
        deadline = time.time() + 8
        while time.time() < deadline and not os.path.exists(path):
            time.sleep(0.1)
        self.expect(os.path.exists(path), f"no picture of the {window} window arrived")
        self.notes.append(f"picture: {path}")
        return png.Picture(path)

    def mac_reads(self, reason):
        """Checks that read the Mac's accessibility tree or its pixels; elsewhere `reason` says who checks it."""
        if self.system != "mac":
            raise Outcome("unverified", reason)

    def _atspi(self, press=None, find=None):
        """Linux: the tree as AT-SPI shows it (atspi.py), in uia.ps1's shape."""
        import json, subprocess
        script = os.path.join(os.path.dirname(os.path.abspath(__file__)), "atspi.py")
        arguments = ["/usr/bin/python3", script, str(self.app.process.pid)] + (["--press", press] if press else []) + (["--find", find] if find else [])
        result = subprocess.run(arguments, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=90)
        try:
            nodes = json.loads(result.stdout)
        except ValueError as error:
            raise Outcome("broken", f"AT-SPI couldn't read the window: {error}: {result.stderr.strip()[-300:]}")
        if isinstance(nodes, dict) and nodes.get("error"):
            raise Outcome("broken", f"AT-SPI: {nodes['error']} ({press})")
        return nodes

    def unverified(self, reason):
        raise Outcome("unverified", reason)

    def only(self, *systems, reason="not part of this system's design"):
        if self.system not in systems:
            raise Outcome("n/a", reason)


def summary(state):
    if not state:
        return "nothing"
    try:
        w = state["windows"][-1]
        tab = next(t for t in w["tabs"] if t["selected"])
        pane = next((p for p in tab["panes"] if p["focused"]), (tab["panes"] or [None])[0])
        tail = (pane or {}).get("text", "").strip().splitlines()[-3:]
        return (f"{len(state['windows'])} window(s), tabs {[t['name'] for t in w['tabs']]}, "
                f"{len(tab['panes'])} pane(s), title {w.get('title')!r} {w.get('subtitle')!r}, "
                f"dialogs {[d['heading'] for d in state.get('dialogs', [])]}, last lines {tail}")
    except Exception:
        return str(state)[:300]


def has_dialog(state, words=""):
    return any(words.lower() in d["heading"].lower() for d in state.get("dialogs", []))


def has_window(state, title):
    return any(title.lower() in (t or "").lower() for t in state.get("toplevels", []))


NEEDS_SSH = "needs an SSH test host (HERBS_TEST_SSH or ~/.config/herbs-terminal/test-ssh: user@host:port:password)"


def ssh_account():
    """The SSH test account, from HERBS_TEST_SSH or a private file outside the repository; None when not set up."""
    value = os.environ.get("HERBS_TEST_SSH", "").strip()
    if not value:
        try:
            with open(os.path.expanduser("~/.config/herbs-terminal/test-ssh"), encoding="utf-8") as f:
                value = f.read().strip()
        except OSError:
            return None
    login, _, rest = value.partition(":")
    port, _, password = rest.partition(":")
    user, _, host = login.partition("@")
    if not (user and host and port.isdigit()):
        return None
    return {"user": user, "host": host, "port": int(port), "password": password, "label": f"{user}@{host}"}


def connection(c, s=None):
    return c.tab(s).get("connection", {})


def logged_in(c, account, s):
    """The remote shell's prompt is on screen (user@host:folder$), not just a line naming the account (an error does too)."""
    import re
    prompt = re.compile(r"^" + re.escape(account["user"]) + r"@[^\s:]+:[^\s]*[$#]\s*$")
    return any(prompt.match(line.rstrip()) for line in c.text(s).splitlines())


def expect_connected(c, account, s):
    c.expect(connection(c, s).get("state") == "connected" and logged_in(c, account, s),
             f"expected a login to {account['label']} (saw: {connection(c, s)}; {summary(s)})")


def connect_test_host(c, password=None):
    """Connects the selected tab to the test host, answering a first host-key question."""
    account = ssh_account()
    if not account:
        c.unverified(NEEDS_SSH)
    c.bridge.call("connect", host=account["host"], port=account["port"], user=account["user"],
                  password=account["password"] if password is None else password)
    # The scene has its own empty known_hosts, so ssh asks about the host key first. A login can be reported
    # failed while that question waits; only a failure that lasts with no question pending counts.
    deadline, answered, failed_since = time.time() + 30, False, None
    while time.time() < deadline:
        s = c.state()
        if not answered and "(yes/no" in c.text(s):
            c.type("yes" + c.app.enter, settle=1)
            answered, failed_since = True, None
            continue
        state = connection(c, s).get("state")
        # Connected means logged in: the remote shell's prompt names the account (Windows reports a running
        # ssh as connected before the login is done).
        if state == "connected" and logged_in(c, account, s):
            return account, s
        if state == "failed":
            failed_since = failed_since or time.time()
            if time.time() - failed_since > 5:
                return account, s
        else:
            failed_since = None
        time.sleep(0.5)
    return account, c.state()
NEEDS_GUI = "needs pointer or keyboard input the test bridge doesn't reach yet"

# ---------------------------------------------------------------- W: Window and toolbar

@test("W1", "New Tab adds a tab named Terminal 2")
def _(c):
    c.command("new-tab")
    c.until(lambda s: [t["name"] for t in c.tabs(s)] == ["Terminal 1", "Terminal 2"] and c.tab(s)["name"] == "Terminal 2",
            "expected tabs Terminal 1 and Terminal 2, with the new one selected")

@test("W19", "Every menu in the window; shortcuts still reach the commands")
def _(c):
    menus = c.bridge.call("menus")
    if c.platform != "mac":
        # The Main Menu holds every menu, in this order.
        main = menus["main"]
        titles = [item.get("title") for item in main]
        expected = ["Toggle Full Screen", "Edit", "Shell", "Window", "Settings…", "About Herb's Terminal", QUIT_ITEM[c.system]]
        if [t for t in titles if t in expected] != expected:
            raise Outcome("broken", f"the Main Menu reads {titles}, expected {expected} in that order")
        def sub(title):
            return [item.get("title") for item in next(m for m in main if m.get("title") == title).get("items", [])]
        for title, items in (("Edit", ["Undo", "Redo", "Cut", "Copy", "Paste", "Select All", "Clear to Start", "Clear Scrollback"]),
                             ("Window", ["Minimize", "Zoom", "Show Tab 1", "Show Last Tab"])):
            missing = [i for i in items if i not in sub(title)]
            if missing:
                raise Outcome("broken", f"the Main Menu's {title} menu lacks {missing}")
        # Secure Keyboard Entry is macOS-only: on macOS the Shell menu ends with it.
        shell = [t for t in sub("Shell") if t != "Secure Keyboard Entry"]
        if shell[0] != "New Tab" or shell[-5:] != ["Hard Reset", meta_item(c), "Allow Mouse Reporting", "Read-Only", "Terminal Inspector"]:
            raise Outcome("broken", f"the Shell menu is out of order: {sub('Shell')}")
        return
    if menus["bar"] != ["Herb's Terminal"]:
        raise Outcome("broken", f"the macOS menu bar shows {menus['bar']}, expected only the app menu")
    for title in ("Edit", "Shell", "Window"):
        if title not in menus["full"]:
            raise Outcome("broken", f"shortcuts can't reach the {title} menu ({menus['full']})")
    # The test copy never takes focus, so a command can't act on a window here (the same holds with the menu bar
    # shown); this checks that ⌘T reaches the hidden Shell menu. Running it in a focused window is checked by hand.
    if not c.bridge.call("shortcut", key="t"):
        raise Outcome("broken", "⌘T didn't reach the hidden Shell menu")


@test("W2", "The Connect button is highlighted while connected, and its details disconnect")
def _(c):
    account = ssh_account() or c.unverified(NEEDS_SSH)
    def button():
        nodes = c.uia(need=("toolbar.connect",))
        return uia_node(nodes, "toolbar.connect"), on_window(nodes, uia_node(nodes, "toolbar.connect"))
    node, (x, y, w, h) = button()
    plain = c.picture("W2-local")
    scale = plain.width / window_rect(c.uia())[2]
    connect_test_host(c)
    c.until(lambda s: connection(c, s).get("state") == "connected", "expected the test host connected", timeout=30)
    _, rect = button()
    c.expect(rect == (x, y, w, h), "the button moved, so the pictures can't be compared")
    lit = c.picture("W2-connected")
    def glyph(p):
        return {q for row in p.box(x * scale, y * scale, w * scale, h * scale) for q in row}
    colored = [q for q in glyph(lit) - glyph(plain) if max(q) - min(q) > 60]
    c.expect(colored, "the Connect button looks the same while connected")
    # Pressed as VoiceOver would, it shows the details instead of the form.
    nodes = c.uia(press="toolbar.connect")
    shown = [n.get("name", "") for n in nodes if n.get("role") == "Text"] + [n.get("text", "") for n in nodes]
    c.picture("W2-details")
    for label, value in (("Account", account["user"]), ("Host", account["host"]), ("Port", str(account["port"])), ("Route", None),
                         ("Remote home", f"/home/{account['user']}"), ("Connected", None)):
        c.expect(label in shown and (value is None or any(value in t for t in shown)),
                 f"the details don't show {label} {value or ''} (they show {[t for t in shown if t]})")
    buttons = [n.get("name") for n in nodes if n.get("role") == "Button"]
    c.expect({"New Connection…", "Disconnect", "Close"} <= set(buttons), f"the details' buttons are {buttons}")
    c.uia(press="Disconnect")
    c.until(lambda s: connection(c, s).get("state") == "local", "expected Disconnect to end the session", timeout=15)

@test("W3", "The title follows the folder and the program")
def _(c):
    c.cd_root()
    c.until(lambda s: c.window(s)["subtitle"] in ("/", "C:\\", "\\"), "expected the location / in the title")
    c.run("sleep 4", "ping -n 5 127.0.0.1 >nul", settle=1.5)
    c.until(lambda s: "sleep" in (c.window(s)["title"] + c.window(s)["subtitle"]) or "ping" in (c.window(s)["title"] + c.window(s)["subtitle"]),
            "expected the running program in the title")

@test("W4", "Secrets in a command line are hidden in the title")
def _(c):
    # The secrets ride on a program that keeps running and isn't a shell (the title leaves shells out, and
    # whether `sh -c` replaces itself with its command depends on the shell), so the hiding is really checked.
    # ping refuses unknown options and would end at once.
    c.run("awk 'BEGIN { system(\"sleep 4\") }' x --password=hunter2 API_TOKEN=s3cr3t",
          'cmd /d /c "ping -n 5 127.0.0.1 >nul & rem --password=hunter2 API_TOKEN=s3cr3t"', settle=1.5)
    s = c.state()
    seen = c.window(s)["title"] + " " + c.window(s)["subtitle"]
    c.expect("hunter2" not in seen and "s3cr3t" not in seen, f"the title shows a secret: {seen!r}")
    c.expect(any(word in seen for word in ("awk", "ping", "cmd")), f"the program isn't in the title, so hiding wasn't shown: {seen!r}")

@test("W5", "Restore Default Size and Make Current Size the Default")
def _(c):
    c.probe("restore-size", "default-size")
    c.command("restore-size", settle=1.5)
    c.until(lambda s: (c.pane(s)["columns"], c.pane(s)["rows"]) == default_grid(c), f"expected {default_grid(c)} after Restore Default Size")

@test("W6", "Export Text")
def _(c):
    c.probe("export-session")
    marker = c.say("EXPORTME")
    c.until(lambda s: marker in c.text(s), "expected the marker printed")
    folder = os.path.join(c.app.home, "exports")
    os.makedirs(folder, exist_ok=True)
    try:
        c.bridge.call("choose-file", path=folder + os.sep)
    except Exception as error:
        if "unknown op" in str(error):
            c.unverified("the command is there; saving goes through the system's save dialog, which the bridge can't fill")
        raise
    c.command("export-session", settle=1.5)
    def exported():
        files = [f for f in os.listdir(folder) if f.endswith(".txt")]
        return files and marker in open(os.path.join(folder, files[0]), encoding="utf-8", errors="replace").read() and files[0]
    name = c.until(lambda s: exported(), "expected the session saved as a text file with the scrollback", timeout=10) and exported()
    # The time is Unix time in seconds; the test host's clock is the app's, so it is within the last few minutes.
    stamp = re.match(r"Terminal 1 (\d+)\.txt$", name)
    c.expect(stamp and abs(time.time() - int(stamp.group(1))) < 300, f"expected the file named after the tab and the Unix time, saw {name!r}")

@test("W7", "Take Screenshot copies the screen in view or the whole session as one picture")
def _(c):
    c.probe("take-screenshot")
    c.say("BEFORE")
    c.command("take-screenshot", settle=1.5)
    has = c.app.clipboard_has_image()
    if has is None:
        c.unverified("the command ran; this platform's clipboard can't be read by the runner")
    c.expect(has, "no picture on the clipboard after Take Screenshot")
    size = c.app.clipboard().get("imageSize")
    if not size:
        c.unverified("a picture is on the clipboard; this platform's bridge doesn't say how big it is")
    # 150 more lines, far more than the window shows: the next picture holds them all, so it's much taller.
    c.run("i=0; while [ $i -lt 150 ]; do echo row $i; i=$((i+1)); done",
          "for /L %i in (1,1,150) do @echo row %i", settle=1.5)
    c.until(lambda s: "row 149" in c.text(s) or "row 150" in c.text(s), "expected 150 lines printed", timeout=8)
    c.command("take-screenshot", settle=0.2)
    # A long session takes a moment to draw (longer in a debug build): wait for the new picture.
    deadline = time.time() + 10
    while (taller := c.app.clipboard().get("imageSize")) == size and time.time() < deadline:
        time.sleep(0.3)
    c.expect(taller and taller[0] == size[0] and taller[1] > size[1] + 1000,
             f"expected a picture as wide and with the 150 new lines, much taller than {size}, saw {taller}")
    # The visible screen: as wide, and only as tall as the view, however long the session.
    c.command("take-screenshot-screen", settle=1.5)
    screen = c.app.clipboard().get("imageSize")
    c.expect(screen and screen[0] == size[0] and screen[1] < taller[1] - 1000,
             f"expected a picture of the screen only, much shorter than the session's {taller}, saw {screen}")
    # Pressed, the camera button opens a menu with both.
    names = {n.get("name") for n in c.uia(press="toolbar.takeScreenshot") if isinstance(n, dict)}
    wanted = {"Screenshot of Visible Screen", "Screenshot of Whole Session"}
    c.expect(wanted <= names, f"the camera button's menu shows {sorted(n for n in names if n and 'Screenshot' in n)}, not both screenshots")

@test("W8", "Show File Explorer / Show Terminal")
def _(c):
    c.command("toggle-explorer")
    c.until(lambda s: c.tab(s)["layout"] == "explorer", "expected the explorer to show")
    c.command("toggle-explorer")
    c.until(lambda s: c.tab(s)["layout"] == "terminal", "expected the terminal back")

@test("W9", "MultiExec button")
def _(c):
    c.command("multiexec")
    c.until(lambda s: c.window(s)["multiExec"], "expected MultiExec on")

@test("W11", "Search")
def _(c):
    c.probe("find")
    c.command("find", settle=1)
    if "find" not in (c.pane() or {}):
        c.unverified("the command runs; whether the search field opens isn't reported by this platform's bridge yet")
    c.until(lambda s: c.pane(s)["find"]["shown"], "expected the find bar to open")

@test("W12", "Main Menu: New Tab, New Window, Connect via SSH")
def _(c):
    c.probe("new-tab", "new-window", "connect")

@test("W13", "Find in Terminal")
def _(c):
    c.probe("find-in-terminal")
    c.command("find-in-terminal", settle=1)
    if "find" not in (c.pane() or {}):
        c.unverified("the command runs; whether the search field opens isn't reported by this platform's bridge yet")
    c.until(lambda s: c.pane(s)["find"]["shown"], "expected the find bar to open")

@test("W14", "Zoom: Bigger, Smaller, Default")
def _(c):
    base = c.pane()["fontSize"]
    c.command("zoom-in")
    c.until(lambda s: c.pane(s)["fontSize"] == base + 1, f"expected {base + 1} pt after Bigger")
    c.command("zoom-out"); c.command("zoom-out")
    c.until(lambda s: c.pane(s)["fontSize"] == base - 1, f"expected {base - 1} pt after Smaller twice")
    c.command("zoom-reset")
    c.until(lambda s: c.pane(s)["fontSize"] == base, f"expected {base} pt after Default")

@test("W15", "Appearance: color scheme, presets, import, Restore Defaults")
def _(c):
    c.probe("color-scheme", "color-preset", "import-preset", "restore-theming")

@test("W16", "Full Screen, Settings and About")
def _(c):
    c.probe("fullscreen", "settings", "about")
    before = len(c.state()["toplevels"])
    c.command("settings", settle=1.5)
    c.until(lambda s: len(s["toplevels"]) > before, "expected the Settings window to open")
    # The version About shows: the repository's, or exactly the one a release run asks for.
    repo = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    wanted, shown = os.environ.get("HT_EXPECT_VERSION", ""), c.state().get("version", "")
    base = open(os.path.join(repo, "VERSION"), encoding="utf-8").read().strip()
    c.expect(shown == wanted if wanted else shown.startswith(base + "."), f"About says version {shown!r}, expected {wanted or base + '.x'}")

def window_rect(nodes):
    # The Mac names the main window after the app and reads it under the application (depth 1); on Linux and Windows
    # a window is named after its title, read at the top, and the main window is the first one read.
    top = 1 if sys.platform == "darwin" else 0
    windows = [n for n in nodes if n["role"] in ("AXWindow", "Window") and n.get("depth", 0) == top and n.get("rect")]
    main = next((n for n in windows if n.get("name") == "Herb's Terminal"), None if sys.platform == "darwin" else (windows or [None])[0])
    if main is None:
        raise Outcome("broken", f"the accessibility tree has no main window (it has {len(nodes)} elements, windows {[w.get('name') for w in windows]})")
    return main["rect"]


def on_window(nodes, node):
    """An element's place in its window's own points, as `pointer` takes them."""
    left, top = window_rect(nodes)[:2]
    x, y, w, h = node["rect"]
    return x - left, y - top, w, h


@test("W17", "Every control shows its hover text under the pointer, also in the background")
def _(c):
    c.command("new-tab", settle=1.5)
    def hover(wanted, prefix):
        nodes = c.uia(need=wanted)
        controls = [n for n in nodes if n.get("identifier", "").startswith(prefix) and n["rect"][2] > 0]
        c.expect(len(controls) >= len(wanted), f"only {[n['identifier'] for n in controls]} are there to point at")
        def shown():
            return [(n["name"], n["rect"]) for n in c.uia() if n["role"] == "Text" and "\n" in n.get("name", "") + "\n"]
        plain = c.picture(f"W17-{prefix}none")
        scale = plain.width / window_rect(nodes)[2]
        for control in controls:
            c.expect(control.get("help"), f"{control['identifier']} has no hover text")
            x, y, w, h = on_window(nodes, control)
            c.bridge.call("pointer", kind="move", x=x + w / 2, y=y + h / 2)
            time.sleep(0.9)
            texts = shown()
            # The tree's help text ends with the shortcut ("Shortcut: Ctrl+Shift+T."), which the hover text shows
            # in its first line instead.
            words = re.sub(r"\s*Shortcut: [^\n]*$", "", control["help"].strip())
            hint = next(((t, r) for t, r in texts if words in t), None)
            if not hint:
                c.picture(f"W17-{control['identifier']}-miss")
            c.expect(hint, f"pointing at {control['identifier']} for 0.9 s shows no hover text {control['help']!r}"
                           f" (texts in the tree: {[t[:40] for t, _ in texts][:12]})")
            hx, hy, hw, hh = on_window(nodes, {"rect": hint[1]})
            width, height = window_rect(nodes)[2:]
            c.expect(hx >= 0 and hy >= 0 and hx + hw <= width and hy + hh <= height, f"{control['identifier']}'s hover text is cut off by the window")
            c.bridge.call("pointer", kind="move", x=width / 2, y=height - 60)
            time.sleep(0.4)
        last = controls[-1]
        x, y, w, h = on_window(nodes, last)
        c.bridge.call("pointer", kind="move", x=x + w / 2, y=y + h / 2)
        time.sleep(0.9)
        with_hint = c.picture(f"W17-{prefix}hint")
        c.expect(with_hint.box(hx * scale, hy * scale, hw * scale, hh * scale) != plain.box(hx * scale, hy * scale, hw * scale, hh * scale),
                 "the hover text is in the tree but not in the picture")
        c.bridge.call("pointer", kind="move", x=width / 2, y=height - 60)
        time.sleep(0.6)
        c.expect(not any(re.sub(r"\s*Shortcut: [^\n]*$", "", last["help"].strip()) in t for t, _ in shown()),
                 "the hover text stays after the pointer left")
        return len(controls)
    count = hover(("toolbar.newTab", "toolbar.connect", "toolbar.mainMenu"), "toolbar.")
    count += hover(("tabStrip.tab.1", "tabStrip.tab.2"), "tabStrip.tab.")
    c.command("toggle-explorer", settle=2)
    count += hover(("explorer.back", "explorer.up", "explorer.home"), "explorer.")
    c.notes.append(f"{count} controls pointed at")

@test("W18", "New Window")
def _(c):
    c.command("new-window", settle=2)
    c.until(lambda s: len(s["windows"]) == 2, "expected a second window")

@test("W20", "A closed window isn't saved with the session")
def _(c):
    c.command("new-window", settle=2)
    c.until(lambda s: len(s["windows"]) == 2, "expected a second window")
    try:
        c.bridge.call("close-window")
        time.sleep(1.5)
        snapshot = c.bridge.call("session-snapshot")
    except bridge_module.BridgeError as error:
        if "unknown op" in str(error):
            c.unverified("this platform's test bridge can't close a window or read the session yet")
        raise
    c.until(lambda s: len(s["windows"]) == 1, "expected one window after closing the second")
    c.expect(len(snapshot) == 1, f"expected the session to hold one window, saw {len(snapshot)}")

# ---------------------------------------------------------------- T: Tabs

@test("T1", "Each tab keeps its own shell and scrollback")
def _(c):
    mark = c.say("TABONE")
    c.until(lambda s: mark in c.text(s), "expected the first tab to print its marker")
    c.command("new-tab", settle=1.5)
    c.until(lambda s: c.tab(s)["name"] == "Terminal 2" and mark not in c.text(s), "expected the new tab without the first tab's text")
    c.command("tab-1")
    c.until(lambda s: mark in c.text(s), "expected the first tab's text back after switching")

@test("T2", "New tabs take the lowest free number")
def _(c):
    c.command("new-tab"); c.command("new-tab")
    c.command("tab-2"); c.command("close-tab", settle=1.2)
    c.until(lambda s: [t["name"] for t in c.tabs(s)] == ["Terminal 1", "Terminal 3"], "expected Terminal 1 and 3 after closing 2")
    c.command("new-tab")
    c.until(lambda s: "Terminal 2" in [t["name"] for t in c.tabs(s)], "expected the new tab to be Terminal 2")

@test("T2", "The only terminal tab left becomes Terminal 1")
def _(c):
    c.command("new-tab"); c.command("new-tab")
    c.until(lambda s: [t["name"] for t in c.tabs(s)] == ["Terminal 1", "Terminal 2", "Terminal 3"], "expected three tabs")
    c.command("tab-1"); c.command("close-tab", settle=1.2)
    c.until(lambda s: [t["name"] for t in c.tabs(s)] == ["Terminal 2", "Terminal 3"], "expected Terminal 2 and 3 after closing 1")
    c.command("tab-1"); c.command("close-tab", settle=1.2)
    c.until(lambda s: [t["name"] for t in c.tabs(s)] == ["Terminal 1"], "expected the last tab to become Terminal 1")
    c.command("new-tab")
    c.until(lambda s: [t["name"] for t in c.tabs(s)] == ["Terminal 1", "Terminal 2"], "expected the next tab to be Terminal 2")

@test("T3", "Rename Tab")
def _(c):
    c.command("rename-tab", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected the Rename dialog")
    responses = s["dialogs"][0]["responses"]
    ok = next((r for r in responses if r not in ("cancel", "Cancel")), None)
    c.answer(ok, ["Renamed"])
    c.until(lambda s: c.tab(s)["name"] == "Renamed", "expected the tab to be called Renamed")

@test("T4", "Move Tab Left / Right")
def _(c):
    c.command("new-tab")
    c.command("move-tab-left")
    c.until(lambda s: [t["name"] for t in c.tabs(s)] == ["Terminal 2", "Terminal 1"], "expected Terminal 2 first after Move Tab Left")
    c.command("move-tab-right")
    c.until(lambda s: [t["name"] for t in c.tabs(s)] == ["Terminal 1", "Terminal 2"], "expected the order back after Move Tab Right")

@test("T5", "Show Tab 1–8 and Last Tab")
def _(c):
    c.command("new-tab"); c.command("new-tab")
    c.command("tab-1")
    c.until(lambda s: c.tab(s)["name"] == "Terminal 1", "expected Terminal 1 selected")
    c.command("tab-9")
    c.until(lambda s: c.tab(s)["name"] == "Terminal 3", "expected the last tab selected")

@test("T6", "Previous / Next Tab")
def _(c):
    c.command("new-tab")
    c.command("previous-tab")
    c.until(lambda s: c.tab(s)["name"] == "Terminal 1", "expected Terminal 1 after Previous Tab")
    c.command("next-tab")
    c.until(lambda s: c.tab(s)["name"] == "Terminal 2", "expected Terminal 2 after Next Tab")

@test("T7", "Close Tab")
def _(c):
    c.command("new-tab")
    c.command("close-tab", settle=1.2)
    c.until(lambda s: len(c.tabs(s)) == 1, "expected one tab left")

@test("T8", "exit closes the pane, then the tab")
def _(c):
    c.command("split-vertical", settle=1.5)
    c.run("exit", settle=1.5)
    c.until(lambda s: len(c.panes(s)) == 1, "expected the pane to close")
    c.command("new-tab", settle=1.5)
    c.run("exit", settle=1.5)
    c.until(lambda s: len(c.tabs(s)) == 1, "expected the tab to close")

@test("T9", "Asks before closing a tab with a running program")
def _(c):
    c.command("new-tab", settle=1.5)
    c.run("sleep 30", "ping -n 31 127.0.0.1 >nul", settle=1.5)
    c.command("close-tab", settle=1.5)
    s = c.until(lambda s: s.get("dialogs") or len(c.tabs(s)) == 1, "expected a question or a closed tab")
    c.expect(s.get("dialogs"), "the tab closed without asking")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() == "cancel"))
    c.until(lambda s: len(c.tabs(s)) == 2, "expected the tab to stay after Cancel")

@test("T10", "New tabs open in the current tab's folder")
def _(c):
    c.cd_root()
    c.command("new-tab", settle=1.5)
    c.pwd()
    c.until(lambda s: any(l.strip() in ("/", "C:\\") for l in c.text(s).splitlines()), "expected the new tab to start in /")

@test("T11", "Session restore reopens tabs with their names, folders, splits and explorer")
def _(c):
    c.cd_root()
    c.command("new-tab", settle=1.5)
    c.command("rename-tab", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected the Rename dialog")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"), ["Saved Tab"])
    c.command("split-vertical", settle=1.5)
    c.command("new-tab", settle=1.5)
    c.command("toggle-explorer", settle=1.5)
    try:
        # The test copy never writes the session file; the bridge hands over what would be saved instead.
        snapshot = c.bridge.call("session-snapshot")
    except bridge_module.BridgeError as error:
        if "unknown op" in str(error):
            c.unverified("this platform's test bridge can't read or reopen a session yet")
        raise
    c.bridge.call("session-open", windows=snapshot)
    s = c.until(lambda s: len(s["windows"]) == 2 and len(c.tabs(s)) == 3, "expected a second window with the three tabs", timeout=10)
    tabs = c.tabs(s)
    c.expect(tabs[1]["name"] == "Saved Tab", f"expected the renamed tab back, saw {[t['name'] for t in tabs]}")
    c.expect([len(t["panes"]) for t in tabs[:2]] == [1, 2], f"expected the split back, saw {[len(t['panes']) for t in tabs]}")
    c.expect(tabs[2]["layout"] == "explorer", f"expected the third tab's explorer back, saw {tabs[2]['layout']}")
    c.command("tab-1", settle=1)
    c.pwd()
    c.until(lambda s: any(l.strip() in ("/", "C:\\") for l in c.text(s).splitlines()), "expected the first tab back in /")

# ---------------------------------------------------------------- P: Split panes

@test("P1", "Split Vertically and Horizontally")
def _(c):
    c.command("split-vertical", settle=1.2); c.command("split-horizontal", settle=1.2)
    c.until(lambda s: len(c.panes(s)) == 3, "expected three panes")

@test("P2", "A new pane starts in the current pane's folder")
def _(c):
    c.cd_root()
    c.command("split-vertical", settle=1.5)
    c.pwd()
    c.until(lambda s: any(l.strip() in ("/", "C:\\") for l in c.text(s).splitlines()), "expected the new pane in /")

@test("P3", "Close Pane")
def _(c):
    c.command("split-vertical", settle=1.2)
    c.command("close-pane", settle=1.2)
    c.until(lambda s: len(c.panes(s)) == 1, "expected one pane after Close Pane")

@test("P4", "Select Next / Previous Pane")
def _(c):
    c.command("split-vertical", settle=1.2)
    focused = c.pane()["number"]
    c.command("next-pane")
    c.until(lambda s: c.pane(s)["number"] != focused, "expected the focus to move")
    c.command("previous-pane")
    c.until(lambda s: c.pane(s)["number"] == focused, "expected the focus back")

@test("P5", "The focused pane is outlined, and only that one; Zoom and Find act on it")
def _(c):
    def border(name):
        """For each terminal, left to right: how much of its edge is drawn in one strong color, all round and along
        its top (only the outlined pane has its top drawn: the other one shares the divider's side of the outline)."""
        nodes = c.uia(need=("terminal",))
        picture = c.picture(name)
        scale = picture.width / window_rect(nodes)[2]
        found = []
        for node in sorted((n for n in nodes if n.get("identifier") == "terminal"), key=lambda n: n["rect"][0]):
            x, y, w, h = on_window(nodes, node)
            left, right = max(0, x - 1) * scale, min(x + w + 1, window_rect(nodes)[2]) * scale
            top, bottom = (y - 1) * scale, min((y + h + 1) * scale, picture.height)
            middle = [(left + (right - left) * i / 40, j) for i in range(4, 37) for j in range(int(top), int(top + 2 * scale))]
            sides = [(i, top + (bottom - top) * j / 40) for j in range(4, 37) for i in list(range(int(left), int(left + 2 * scale))) + list(range(int(right - 2 * scale), int(right)))]
            def count(points):
                return sum(1 for px, py in points if (lambda q: q[2] - q[0] > 80)(picture.pixel(min(px, picture.width - 1), min(py, picture.height - 1))))
            top_edge = count(middle)
            found.append((top_edge + count(sides), top_edge))
        border.seen = (f"picture {picture.width}x{picture.height}, window {window_rect(nodes)}, terminals "
                       f"{[n['rect'] for n in nodes if n.get('identifier') == 'terminal']}, top "
                       f"{[(n.get('depth'), n['role'], n.get('rect')) for n in nodes if n.get('depth', 0) <= 2][:8]}")
        return found
    # The outline covers the divider between the panes, so the other pane's edge has that one side of it.
    alone = border("P5-one-pane")
    c.expect(len(alone) == 1 and alone[0][0] < 20, f"a pane alone is outlined: {alone}")
    c.command("split-vertical", settle=1.5)
    right = border("P5-right")
    c.expect(len(right) == 2 and right[1][0] > 60 and right[1][1] > 20 and right[0][1] * 3 < right[1][1], f"the new pane at the right isn't the one outlined: {right} ({border.seen})")
    c.command("previous-pane", settle=1)
    left = border("P5-left")
    c.expect(left[0][0] > 60 and left[0][1] > 20 and left[1][1] * 3 < left[0][1], f"the outline didn't move with the focus: {left}")
    # What acts on one pane acts on the outlined one.
    c.say("ONLYHERE")
    c.bridge.call("find", text="ONLYHERE")
    s = c.until(lambda s: c.pane(s)["find"]["shown"] and c.pane(s)["find"]["matches"] >= 1, "expected Find to search the outlined pane")
    c.expect(not any(p["find"]["shown"] for p in c.panes(s) if not p["focused"]), "Find opened in the other pane too")
    c.command("reset", settle=1)
    c.until(lambda s: "ONLYHERE" not in c.text(s), "expected Reset to clear the outlined pane")
@test("P6", "The first pane owns the SSH connection")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("split-vertical", settle=1.5)
    c.until(lambda s: len(c.panes(s)) == 2 and connection(c, s).get("state") == "connected",
            "expected the tab still connected with a second pane")
    c.command("previous-pane", settle=0.6)
    c.until(lambda s: c.pane(s)["number"] == 1, "expected the first pane focused")
    c.command("close-pane", settle=1.5)
    s = c.state()
    if s.get("dialogs"):
        c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"))
    c.until(lambda s: len(c.panes(s)) == 1 and connection(c, s).get("state") == "local",
            "expected the tab back on this computer once its first pane closed", timeout=10)
    c.until(lambda s: account["label"] not in c.window(s)["title"], "expected the title back on this computer", timeout=8)

# ---------------------------------------------------------------- B: Terminal behavior

def check_copy_paste(c, run):
    """Copy, Paste and Paste Escaped Text through `run(name)`, on the app's own clipboard (never the user's)."""
    mark = c.say("COPYME")
    c.until(lambda s: mark in c.text(s), "expected the marker to print")
    run("select-all"); run("copy")
    copied = c.app.clipboard()["text"]
    c.expect(mark in copied, f"expected Copy to put the selected text on the clipboard (it has {copied[-80:]!r})")
    # A command on the clipboard, written so the word only appears once the shell runs it.
    c.app.set_clipboard(text='echo PA""STED' if c.app.shell == "posix" else "echo PA^STED")
    run("paste")
    c.type(c.app.enter, settle=1.2)
    c.until(lambda s: "PASTED" in c.text(s), "expected Paste to type the clipboard's command")
    if c.app.shell != "posix":
        # Command Prompt: special characters, % included, are taken literally.
        c.app.set_clipboard(text="a&b %PATH% (x)")
        c.type("echo ", settle=0.4)
        run("paste-escaped")
        c.type(c.app.enter, settle=1.2)
        c.until(lambda s: "a&b %PATH% (x)" in [l.strip() for l in c.text(s).splitlines()], "expected Paste Escaped Text to keep the text literal")
        return
    c.app.set_clipboard(text="it's $HOME; a b")
    c.type("printf '%s\\n' ", settle=0.4)
    run("paste-escaped")
    c.type(c.app.enter, settle=1.2)
    c.until(lambda s: "it's $HOME; a b" in c.text(s).splitlines(), "expected Paste Escaped Text to keep the text literal")

@test("B1", "Right-click menu: Copy, Paste, Paste Escaped Text, Select All, Find")
def _(c):
    c.expect_menu("Copy", "Paste", "Paste Escaped Text", "Select All", "Find…")
    titles = {"select-all": "Select All", "copy": "Copy", "paste": "Paste", "paste-escaped": "Paste Escaped Text"}
    check_copy_paste(c, lambda name: c.choose(titles[name]))
    c.choose("Find…")
    if "find" not in (c.pane() or {}):
        c.unverified("Copy, Paste, Paste Escaped Text and Select All work; Find… runs, but this platform's bridge doesn't report the find bar yet")
    c.until(lambda s: c.pane(s)["find"]["shown"], "expected Find… to open the find bar")

@test("B2", "Right-click menu: Clear to Start, Clear Scrollback, Reset")
def _(c):
    c.expect_menu("Clear to Start", "Clear Scrollback", "Reset")
    mark = c.say("CLEARME")
    c.until(lambda s: mark in c.text(s), "expected the marker to print")
    c.choose("Clear to Start", settle=1.2)
    c.until(lambda s: mark not in c.text(s), "expected Clear to Start to remove the marker")
    c.run("seq 1 300 | sed 's/^/L/'", "for /l %i in (1,1,300) do @echo L%i", settle=2)
    c.until(lambda s: "L150" in c.text(s), "expected 300 lines of output")
    c.choose("Clear Scrollback", settle=1.2)
    c.until(lambda s: "L5\n" not in c.text(s) and "L150" not in c.text(s), "expected Clear Scrollback to drop the old lines")
    c.choose("Reset")
    mark = c.say("ALIVE")
    c.until(lambda s: mark in c.text(s), "expected the shell to answer after Reset")

@test("B3", "Right-click menu: Split Vertically, Split Horizontally, Close Pane, New Tab, Show File Explorer")
def _(c):
    c.expect_menu("Split Vertically", "Split Horizontally", "New Tab", "Show File Explorer")
    c.expect("Close Pane" not in [item["title"] for item in c.context_menu()], "Close Pane is offered with only one pane")
    c.choose("Split Vertically", settle=1.5)
    c.until(lambda s: len(c.panes(s)) == 2, "expected Split Vertically to make two panes")
    c.choose("Split Horizontally", settle=1.5)
    c.until(lambda s: len(c.panes(s)) == 3, "expected Split Horizontally to make a third pane")
    c.choose("Close Pane", settle=1.2)
    s = c.state()
    if s.get("dialogs"):
        dialog = s["dialogs"][0]
        c.answer(next(r for r in dialog["responses"] if r.lower() != "cancel"), heading=dialog["heading"])
    c.until(lambda s: len(c.panes(s)) == 2, "expected Close Pane to leave two panes")
    c.choose("New Tab", settle=1.5)
    c.until(lambda s: len(c.tabs(s)) == 2, "expected New Tab to add a tab")
    c.choose("Show File Explorer", settle=1.2)
    c.until(lambda s: c.tab(s)["layout"] == "explorer", "expected Show File Explorer to show the explorer")

@test("B4", "Right-click menu: Connect via SSH, Bigger, Smaller, Settings")
def _(c):
    c.expect_menu("Connect via SSH…", "Bigger", "Smaller", "Settings…")
    base = c.pane()["fontSize"]
    c.choose("Bigger")
    c.until(lambda s: c.pane(s)["fontSize"] == base + 1, "expected Bigger to zoom in")
    c.choose("Smaller")
    c.until(lambda s: c.pane(s)["fontSize"] == base, "expected Smaller to zoom back out")
    before = len(c.state()["toplevels"])
    c.choose("Settings…", settle=1.5)
    c.until(lambda s: len(s["toplevels"]) > before, "expected the Settings window to open")
    c.choose("Connect via SSH…", settle=1.5)
    c.until(lambda s: has_window(s, "Connect") or has_dialog(s, "Administrator") or s.get("dialogs"), "expected the Connect via SSH dialog")

@test("B4", "Right-click menu: Disconnect while connected")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    title = next((item["title"] for item in c.context_menu() if item["title"].startswith("Disconnect from")), None)
    c.expect(title is not None, "the right-click menu has no Disconnect while connected")
    c.choose(title, settle=1.5)
    c.until(lambda s: connection(c, s).get("state") in ("local", "failed"), "expected Disconnect to end the connection")

@test("B5", "Dropping files types their paths in quotes, on the pane they're dropped on")
def _(c):
    posix = c.app.shell == "posix"
    folder = os.path.join(c.app.home, "drop")
    os.makedirs(folder, exist_ok=True)
    names = ["a b.txt", "it's.txt", "plain.txt"] if posix else ["a b.txt", "x&y.txt", "plain.txt"]
    paths = [os.path.join(folder, name) for name in names]
    for path in paths:
        open(path, "w").close()
    # The bridge drops them as the window toolkit does, with no position: a drop from another app carries none.
    c.type("printf '%s\\n' " if posix else "dir /b ", settle=0.4)
    c.bridge.call("drop", paths=paths)
    time.sleep(0.6)
    # Every path between quotes, the plain one too (lines joined and spaces dropped, as the line may wrap).
    quote = (lambda p: "'" + p.replace("'", "'\\''") + "'") if posix else (lambda p: '"' + p + '"')
    typed = "".join(" ".join(quote(p) for p in paths).split())
    c.expect(typed in "".join(c.text().split()), f"expected the typed line to hold {' '.join(quote(p) for p in paths)}")
    c.type(c.app.enter, settle=1.5)
    expected = paths if posix else names
    c.until(lambda s: all(any(line.strip() == item for line in c.text(s).splitlines()) for item in expected),
            f"expected the shell to list {', '.join(expected)} from the dropped paths")
    # Dropped on the pane that doesn't have the focus, they go to that pane.
    c.command("split-vertical", settle=1.5)
    other = next(p for p in c.panes() if not p["focused"])
    c.bridge.call("drop", paths=[paths[2]], pane=other["number"])
    plain = "".join(quote(paths[2]).split())
    pane_text = lambda s, focused: next((p["text"] for p in c.panes(s) if p["focused"] == focused), "")
    c.until(lambda s: plain in "".join(pane_text(s, False).split()), "expected the drop on the other pane to be typed there")
    c.expect(plain not in "".join(c.text().split()), "the drop on the other pane was typed in the focused one too")
@test("B6", "Bell: the system sounds it and the window flashes")
def _(c):
    if "bellRings" not in c.pane():
        c.unverified("this platform's test bridge doesn't report the bell yet")
    c.bridge.call("profile-set", key="bell", value="both")
    c.run("printf '\u0007'", "echo \u0007", settle=0.3)
    c.until(lambda s: c.pane(s)["bellRings"] >= 1, "the bell wasn't handed to the system to sound")
    c.until(lambda s: c.pane(s)["bellFlashes"] >= 1, "the window didn't flash for the bell")
@test("B7", "Size badge while resizing")
def _(c):
    try:
        c.bridge.call("resize-grid", columns=90, rows=26)
    except bridge_module.BridgeError as error:
        if "unknown op" in str(error):
            c.unverified("this platform's test bridge can't resize the window yet")
        raise
    c.until(lambda s: c.pane(s).get("badge") == "90 × 26", "expected the badge to show 90 × 26")
    c.until(lambda s: c.pane(s).get("badge") is None, "expected the badge to go away after the resize", timeout=5)

@test("B8", "Find in Terminal")
def _(c):
    c.probe("find-in-terminal")
    first, second = c.say("FINDME"), c.say("FINDME")
    c.until(lambda s: c.text(s).count(first) >= 2, "expected the word printed twice")
    try:
        c.bridge.call("find", text="findme")
    except bridge_module.BridgeError as error:
        if "unknown op" in str(error):
            c.unverified("the command is there; this platform's bridge doesn't report the find bar and its matches yet")
        raise
    c.until(lambda s: c.pane(s)["find"]["shown"], "expected the find bar to open")
    if "matches" not in c.pane()["find"]:
        c.unverified("the find bar opens with the text; this platform's terminal (VTE) highlights matches but doesn't count them")
    # Case is ignored, and only the printed words match (the typed lines hide the word).
    s = c.until(lambda s: c.pane(s)["find"]["shown"] and c.pane(s)["find"]["matches"] == 2 and c.pane(s)["selection"] == "FINDME",
                "expected the find bar with 2 matches and the last one selected")
    c.bridge.call("find-step", up=True)
    c.until(lambda s: c.pane(s)["selection"] == "FINDME", "expected Previous to select the other match")

@test("B9", "Copy, Paste and Paste Escaped Text")
def _(c):
    c.probe("copy", "paste", "paste-escaped", "select-all")
    check_copy_paste(c, c.command)

@test("B10", "Clear to Start and Clear Scrollback")
def _(c):
    mark = c.say("CLEARME")
    c.until(lambda s: mark in c.text(s), "expected the marker to print")
    c.command("clear-to-start", settle=1.2)
    c.until(lambda s: mark not in c.text(s), "expected Clear to Start to remove the marker")
    c.run("seq 1 300 | sed 's/^/L/'", "for /l %i in (1,1,300) do @echo L%i", settle=2)
    c.until(lambda s: "L150" in c.text(s), "expected 300 lines of output")
    c.command("clear-scrollback", settle=1.2)
    c.until(lambda s: "L5\n" not in c.text(s) and "L150" not in c.text(s), "expected Clear Scrollback to drop the old lines")

@test("B11", "Reset and Hard Reset keep the shell working")
def _(c):
    c.command("reset"); c.command("hard-reset")
    mark = c.say("ALIVE")
    c.until(lambda s: mark in c.text(s), "expected the shell to answer after Reset and Hard Reset")

@test("B12", "Zoom is saved in the profile and Default clears it")
def _(c):
    base = c.pane()["fontSize"]
    c.command("zoom-in")
    c.command("new-tab", settle=1.5)
    c.until(lambda s: c.pane(s)["fontSize"] == base + 1, "expected a new tab to keep the zoom")
    c.command("zoom-reset")
    c.until(lambda s: c.pane(s)["fontSize"] == base, "expected Default to clear the zoom")

@test("B13", "Secure Keyboard Entry")
def _(c):
    c.only("mac", reason="a macOS feature")
    c.probe("secure-keyboard-entry")

MAGENTA = (255, 0, 255)


class Grid:
    """Lines of text printed from the top of a cleared terminal, and the window's picture of them, cell by cell. A
    magenta block before the first line and another after the last say where the cells are."""
    def __init__(self, c, name, lines):
        import png
        self.near = png.near
        columns = c.pane()["columns"]
        block = "\\033[48;2;255;0;255m \\033[0m"
        lines = [f"{block}\\033[{columns}G{block}"] + lines + [block]
        if c.app.shell == "posix":
            script = os.path.join(c.app.home, name + ".sh")
            with open(script, "w", encoding="utf-8", newline="\n") as f:
                f.write("printf '\\033[2J\\033[H'\n" + "".join(f"printf '{line}\\n'\n" for line in lines))
            c.run(f"sh {script}", settle=1.5)
        else:
            # Command Prompt has no sh: `type` prints the file. Written as UTF-16 with its byte-order mark, `type`
            # hands the console the characters themselves; UTF-8 bytes come out as code-page mojibake even after
            # `chcp 65001`, so the wide characters never reach the app.
            script = os.path.join(c.app.home, name + ".txt")
            with open(script, "w", encoding="utf-16", newline="") as f:
                f.write(("\\033[2J\\033[H" + "".join(line + "\r\n" for line in lines)).replace("\\033", "\x1b"))
            c.run("", f"type {script}", settle=1.5)
        p = self.p = c.picture(name)
        marks = [(x, y) for y in range(0, p.height, 2) for x in range(0, p.width, 2) if png.near(p.pixel(x, y), MAGENTA, 40)]
        c.expect(marks, "the full-color markers aren't in the picture")
        self.left, self.top = min(x for x, _ in marks), min(y for _, y in marks)
        self.w = (max(x for x, _ in marks) + 2 - self.left) / columns
        self.h = (max(y for _, y in marks) + 2 - self.top) / len(lines)
        self.background = self.center(20, 1)

    def cell(self, column, row, wide=1):
        return self.p.box(self.left + column * self.w, self.top + row * self.h, self.w * wide, self.h)

    def center(self, column, row):
        return self.p.pixel(self.left + (column + 0.5) * self.w, self.top + (row + 0.5) * self.h)

    def inked(self, q):
        return not self.near(q, self.background, 60)

    def ink(self, box):
        return sum(self.inked(q) for row in box for q in row)

    def ruled(self, box):
        """Some row of pixels is ink from one end to the other."""
        return any(all(self.inked(q) for q in row) for row in box)


@test("B14", "Colors and styles, read from the window's picture: 16, 256 and full color, bold, underline, inverse, strike-through")
def _(c):
    esc = "\\033["
    truecolor = [(12, 200, 99), (250, 40, 180), (30, 60, 240)]
    g = Grid(c, "B14-colors", [
        "".join(f"{esc}{code}m  " for code in list(range(40, 48)) + list(range(100, 108))) + f"{esc}0m",
        "".join(f"{esc}48;5;{n}m  " for n in (16, 46, 196, 21, 231, 244)) + f"{esc}0m",
        "".join(f"{esc}48;2;{r};{gr};{b}m  " for r, gr, b in truecolor) + f"{esc}0m",
        "HHHH", f"{esc}1mHHHH{esc}0m", f"{esc}4mHHHH{esc}0m", f"{esc}7mHHHH{esc}0m", f"{esc}9mHHHH{esc}0m", f"{esc}38;2;250;40;180mHHHH{esc}0m"])
    g.background = g.center(40, 4)
    base = [g.center(i * 2, 1) for i in range(16)]
    c.expect(len(set(base)) >= 15, f"the 16 colors aren't all different: {base}")
    for i, what in enumerate(("red", "green", "blue")):
        seen = base[(1, 2, 4)[i]]
        c.expect(seen[i] == max(seen) and max(seen) - min(seen) > 40, f"{what} is drawn as {seen}")
    for i, wanted in enumerate(((0, 0, 0), (0, 255, 0), (255, 0, 0), (0, 0, 255), (255, 255, 255), (128, 128, 128))):
        c.expect(g.near(g.center(i * 2, 2), wanted), f"256-color cell {i} is drawn as {g.center(i * 2, 2)}, expected {wanted}")
    for i, wanted in enumerate(truecolor):
        c.expect(g.near(g.center(i * 2, 3), wanted), f"full color {wanted} is drawn as {g.center(i * 2, 3)}")
    plain, bold, under, inverse, strike, pink = (g.cell(0, row, 4) for row in range(4, 10))
    c.expect(g.ink(plain) > 40, "plain text isn't drawn")
    c.expect(g.ink(bold) > g.ink(plain) * 1.1, f"bold isn't heavier than plain ({g.ink(bold)} and {g.ink(plain)} pixels)")
    half, quarter = len(plain) // 2, len(plain) // 4
    c.expect(g.ruled(under[half:]) and not g.ruled(plain[half:]), "underlined text has no line under it")
    total = sum(len(row) for row in inverse)
    c.expect(abs(g.ink(inverse) + g.ink(plain) - total) < total * 0.15, f"inverse text isn't inverted: {g.ink(inverse)} and {g.ink(plain)} of {total} pixels")
    # H has a bar of its own, with gaps between the letters: a strike-through has none.
    c.expect(g.ruled(strike[quarter:3 * quarter]) and not g.ruled(plain[quarter:3 * quarter]), "struck-through text has no line across it")
    c.expect(any(g.near(q, truecolor[1]) for row in pink for q in row), "colored text isn't drawn in its color")


@test("B14", "Italic text leans")
def _(c):
    g = Grid(c, "B14-italic", ["", "HHHH", "\\033[3mHHHH\\033[0m"])
    def lean(row):
        """How far the left stem's top is to the right of its foot, in pixels."""
        box = [line for line in g.cell(0, row) if any(g.inked(q) for q in line)]
        c.expect(len(box) > 6, f"row {row} has no text")
        first = lambda line: next(i for i, q in enumerate(line) if g.inked(q))
        return first(box[1]) - first(box[-2])
    c.expect(abs(lean(2)) <= 1, f"plain text leans by {lean(2)} pixels, so italic can't be told")
    c.expect(lean(3) >= 2, f"italic text is drawn upright (its stems lean {lean(3)} pixels)")


@test("B14", "Wide characters fill two columns, in line with the text beside them")
def _(c):
    g = Grid(c, "B14-wide", ["", "", "\u6f22\u5b57|", "", "abcd|", ""])
    first, second = g.cell(0, 3, 2), g.cell(2, 3, 2)
    c.expect(g.ink(first) > 20 and g.ink(second) > 20 and first != second, "the wide characters are missing or drawn alike (boxes)")
    c.expect(g.ink(g.cell(0, 3)) > 8 and g.ink(g.cell(1, 3)) > 8, "a wide character doesn't fill its two columns")
    inked = lambda row: {i for line in g.cell(4, row) for i, q in enumerate(line) if g.inked(q)}
    c.expect(inked(3) == inked(5), "the | after two wide characters isn't in the fifth column, where it is after four letters"
                                   f" (inked pixel columns of cell 5: {sorted(inked(3))} after them, {sorted(inked(5))} after the letters;"
                                   f" cells 4 and 6 hold {g.ink(g.cell(3, 3))} and {g.ink(g.cell(5, 3))} pixels)")
    above = g.ink(g.cell(0, 2, 4))
    c.expect(not above, f"the wide characters are drawn up into the row above them ({above} pixels)")
    below = g.ink(g.cell(0, 4, 4))
    c.expect(not below, f"the wide characters are drawn down into the row below them ({below} pixels)")
    # The spec's rule: they stand on the line of the letters beside them. Their lowest ink meets the lowest ink of
    # "abcd" (no descenders), give or take what a CJK face's ideographs dip below its line (their em box reaches
    # about 0.12-0.2 em under it: 4 of 24 pixels with Microsoft YaHei beside Consolas). Where in the row that line
    # is depends on the letters' face (Consolas stands high, leaving room for descenders).
    ink = [i for i, row in enumerate(g.cell(0, 3, 4)) if any(g.inked(q) for q in row)]
    letters = [i for i, row in enumerate(g.cell(0, 5, 4)) if any(g.inked(q) for q in row)]
    c.expect(ink and letters, "the wide characters or the letters left no ink")
    off = ink[-1] - letters[-1]
    c.expect(-max(2, 0.08 * g.h) <= off <= max(2, 0.2 * g.h), f"the wide characters don't stand on the letters' line: their foot is {off} pixels "
                                             f"{'below' if off > 0 else 'above'} it (a row is {g.h:.0f} pixels)")


def mouse(c, kind, column, row, **extra):
    """A mouse event at a cell of the focused pane; answers, once the app has handled it, whether the program asks
    for the mouse and what is selected."""
    result = c.bridge.call("mouse", kind=kind, column=column, row=row, **extra)
    if result == "unsupported":
        c.unverified("this platform's test bridge can't send mouse events yet")
    time.sleep(0.3)
    return c.bridge.call("mouse", kind="read", column=0, row=0)


# Turns on SGR mouse reporting on the host, reads one press (ends in M) and one release (ends in m), turns it off
# and prints them with the escape shown as ^[.
MOUSE_READER = (r"""printf '\033[?1000h\033[?1006h'; IFS= read -rs -d M a; IFS= read -rs -d m b; """
                r"""printf '\033[?1000l\033[?1006l'; printf 'GO''T%s|%s\n' "$a" "$b" | cat -v""")


@test("B14", "Mouse reporting: a full-screen program gets clicks, the wheel, and Shift+drag still selects")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    # Known text on the screen's top row to drag across: what the login printed there varies (it can be blank).
    c.type("clear; printf 'SELECT''ME-ROW\\n'; " + MOUSE_READER + "\r", settle=1.5)
    c.until(lambda s: "SELECTME-ROW" in c.text(s), "the host didn't print the line to select")
    # Shift+drag selects instead of reporting.
    mouse(c, "down", 2, 0, shift=True)
    mouse(c, "move", 9, 0, shift=True, held=True)
    result = mouse(c, "up", 9, 0, shift=True)
    gets = "gets" if result["reports"] else "doesn't get"
    c.expect("CTME-R" in result["selection"],
             f"Shift+drag didn't select while the program tracks the mouse (selected {result['selection']!r}; the program {gets} the mouse)")
    mouse(c, "down", 5, 2)
    mouse(c, "up", 5, 2)
    s = c.until(lambda s: "GOT" in c.text(s), "the program didn't get the click")
    line = next(l for l in c.text(s).splitlines() if l.startswith("GOT"))
    c.expect(line.strip() == "GOT^[[<0;6;3|^[[<0;6;3", f"the click was reported as {line.strip()!r}, not at column 6, row 3")
    # The wheel: button 64 (up) with SGR reporting.
    c.type(MOUSE_READER.replace("-d m b", "-d M b") + "\r", settle=1.5)
    mouse(c, "wheel", 3, 1, delta=40)
    mouse(c, "wheel", 3, 1, delta=-40)
    s = c.until(lambda s: sum(l.startswith("GOT") for l in c.text(s).splitlines()) >= 2, "the program didn't get the wheel")
    line = [l for l in c.text(s).splitlines() if l.startswith("GOT")][-1]
    c.expect(line.strip() == "GOT^[[<64;4;2|^[[<65;4;2", f"the wheel was reported as {line.strip()!r}")


@test("B15", "Input methods compose at the cursor and type their result")
def _(c):
    # The input method serves the front window only.
    c.bridge.call("window-focus", on=True)
    c.type("echo ", settle=0.5)
    result = c.bridge.call("ime", text="\u4f60\u597d")
    if result == "unsupported":
        c.unverified("this platform's test bridge can't drive an input method yet")
    c.expect(result.get("window"), "the terminal has no input context for input methods")
    window, cursor = result["window"], result["cursor"]
    c.expect(abs(window[0] - cursor[0]) <= 1 and abs(window[1] - cursor[1]) <= 1,
             f"the composition window is at {window}, not at the cursor {cursor}")
    c.until(lambda s: "echo \u4f60\u597d" in c.text(s), "the input method's result wasn't typed")
    c.type(c.app.enter, settle=1)
    c.until(lambda s: any(l.strip() == "\u4f60\u597d" for l in c.text(s).splitlines()), "the shell didn't get the composed text")

# ---------------------------------------------------------------- M: Menus

MENU = {"M1": ("new-tab", "export-session", "take-screenshot", "new-tab-profile", "use-profile"),
        "M2": ("split-vertical", "split-horizontal", "close-pane", "next-pane", "previous-pane"),
        "M3": ("multiexec", "run-on-hosts"),
        "M4": ("connect", "disconnect"),
        "M5": ("previous-tab", "next-tab", "rename-tab", "move-tab-left", "move-tab-right"),
        "M6": ("reset", "hard-reset"), "M7": ("clear-to-start", "clear-scrollback"),
        "M8": ("zoom-in", "zoom-out", "zoom-reset"), "M9": tuple(f"tab-{n}" for n in range(1, 10))}
for fid, names in MENU.items():
    def menu_test(c, names=names):
        c.command("new-tab", settle=1.0)   # two tabs, so tab commands are available
        for name in names:
            c.probe(name, enabled=name not in ("disconnect", "move-tab-right"))
    test(fid, "Menu commands: " + ", ".join(names))(menu_test)

# ---------------------------------------------------------------- R: Profiles, appearance, Settings

@test("R1", "Named profiles")
def _(c):
    c.expect(c.state().get("profiles"), "no profiles")
    c.probe("new-tab-profile", "use-profile")

@test("R1", "New Tab with Profile, and new tabs keep the current tab's profile")
def _(c):
    word = "SECOND" + "PROFILE"
    command = f"echo {word[:3]}\"\"{word[3:]}" if c.app.shell == "posix" else f"echo {word[:3]}^{word[3:]}"
    try:
        profile = c.bridge.call("profile-add", name="Test Two", startupCommand=command)
    except bridge_module.BridgeError as error:
        if "unknown op" in str(error):
            c.unverified("this platform's test bridge can't make or choose profiles yet")
        raise
    c.bridge.call("profile-new-tab", profile=profile)
    time.sleep(2)
    c.until(lambda s: len(c.tabs(s)) == 2 and c.pane(s).get("profile") == "Test Two", "expected a new tab with the profile Test Two")
    c.until(lambda s: word in c.text(s), "expected the profile's startup command to run in it", timeout=8)
    c.command("new-tab", settle=2)
    c.until(lambda s: len(c.tabs(s)) == 3 and c.pane(s).get("profile") == "Test Two", "expected the next new tab to keep Test Two")

@test("R2", "A profile's startup command runs when a tab opens")
def _(c):
    word = "STARTED" + "OK"
    c.bridge.call("profile-set", key="startupCommand", value=f"echo {word[:3]}\"\"{word[3:]}" if c.app.shell == "posix" else f"echo {word[:3]}^{word[3:]}")
    c.command("new-tab", settle=2)
    c.until(lambda s: word in c.text(s), "expected the startup command's output in the new tab", timeout=8)

def default_grid(c):
    """New windows' columns × rows: Ptyxis's 80 × 24 on Linux, 100 × 30 elsewhere."""
    return (80, 24) if c.system == "linux" else (100, 30)


@test("R3", "Default look: 13 pt, 100 × 30 (80 × 24 on Linux)")
def _(c):
    p = c.pane()
    c.expect(p["fontSize"] == 13, f"text is {p['fontSize']} pt")
    c.expect((p["columns"], p["rows"]) == default_grid(c), f"the terminal is {p['columns']} × {p['rows']}, not {default_grid(c)}")

@test("R4", "Color presets")
def _(c):
    names = c.state().get("presets", [])
    want = ["Solarized Dark", "Solarized Light", "Tango Dark", "Tango Light", "Gruvbox Dark", "Nord"]
    c.expect(all(n in names for n in want), f"presets are {names}")

ITERM_PRESET = """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
""" + "".join(f"<key>{key}</key><dict><key>Red Component</key><real>{r}</real><key>Green Component</key><real>{g}</real>"
             f"<key>Blue Component</key><real>{b}</real><key>Color Space</key><string>sRGB</string></dict>"
             for key, (r, g, b) in [("Background Color", (0.1, 0.12, 0.14)), ("Foreground Color", (0.9, 0.9, 0.85)),
                                    ("Cursor Color", (1, 0.6, 0))] + [(f"Ansi {i} Color", (i / 16, 0.5, 1 - i / 16)) for i in range(16)]) + """
</dict></plist>
"""

@test("R5", "Import an iTerm2 color preset; a damaged file is refused")
def _(c):
    path = os.path.join(c.app.home, "Test Sunset.itermcolors")
    with open(path, "w", encoding="utf-8") as f:
        f.write(ITERM_PRESET)
    try:
        c.bridge.call("choose-file", path=path)
    except Exception as error:
        if "unknown op" in str(error):
            c.unverified("needs the system's open dialog")
        raise
    c.command("import-preset", settle=1.5)
    s = c.state()
    if s.get("dialogs"):
        c.answer(s["dialogs"][0]["responses"][0])
    c.until(lambda s: "Test Sunset" in s.get("presets", []), f"expected Test Sunset among the presets", timeout=8)
    broken = os.path.join(c.app.home, "Broken.itermcolors")
    with open(broken, "w", encoding="utf-8") as f:
        f.write("<plist><dict><key>Background Color</key>")
    c.bridge.call("choose-file", path=broken)
    c.command("import-preset", settle=1.5)
    s = c.until(lambda s: s.get("dialogs"), "expected a damaged preset to be refused with a message", timeout=8)
    c.answer(s["dialogs"][0]["responses"][0])
    c.expect("Broken" not in c.state().get("presets", []), "expected no preset made from the damaged file")

@test("R6", "Restore Defaults asks first")
def _(c):
    c.command("restore-theming", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected Restore Defaults to ask first")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() == "cancel"))

# Settings pages (R7–R11): the bridge reads a page's controls as the window shows them (kind, label, value, choices,
# range, enabled) and changes one the way a person would; each test then checks the change took effect.
# Labels as the window shows them. Settings a system leaves out by design aren't asked of it.
NOT_IN_SETTINGS = {"linux": {"Blur behind the terminal"}}


def meta_setting(c):
    """Settings ▸ Terminal's Meta key choice: the key is Option on the Mac and Alt elsewhere."""
    return "Use Option as Meta key" if c.system == "mac" else "Use Alt as Meta key"


def meta_item(c):
    """The Shell menu's Meta key item."""
    return "Use Option as Meta Key" if c.system == "mac" else "Use Alt as Meta Key"


QUIT_ITEM = {"mac": "Quit Herb's Terminal", "linux": "Quit", "windows": "Exit"}


class SettingsPage:
    def __init__(self, c, name):
        self.c, self.name = c, name
        self.read()

    def read(self):
        try:
            result = self.c.bridge.call("settings-page", page=self.name)
        except bridge_module.BridgeError as error:
            if "unknown op" in str(error):
                self.c.unverified("this platform's test bridge can't read the Settings pages yet")
            raise Outcome("broken", f"Settings ▸ {self.name}: {error}")
        self.shown, self.controls = result.get("page"), result.get("controls", [])
        return self

    def labels(self):
        return [x["label"] for x in self.controls]

    def find(self, label):
        return next((x for x in self.controls if x["label"] == label), None)

    def require(self, *wanted):
        """Every control the spec names for this page is there, with the right kind: ("Size", "number") or a label."""
        skip = NOT_IN_SETTINGS.get(self.c.system, set())
        absent, wrong = [], []
        for entry in wanted:
            label, kinds = (entry, None) if isinstance(entry, str) else (entry[0], entry[1:])
            if label in skip:
                continue
            control = self.find(label)
            if control is None:
                absent.append(label)
            elif kinds and control["kind"] not in kinds:
                wrong.append(f"{label} is a {control['kind']}, not a {'/'.join(kinds)}")
        if wrong:
            raise Outcome("broken", "; ".join(wrong))
        # The rest of the page is still checked; finish() reports what's missing.
        self.absent = absent

    def finish(self):
        if getattr(self, "absent", None):
            raise Outcome("missing", f"Settings ▸ {self.name} has no {', '.join(self.absent)} (it has: {', '.join(self.labels())})")

    def need(self, label):
        control = self.find(label)
        if control is None:
            raise Outcome("missing", f"Settings ▸ {self.name} has no {label} (it has: {', '.join(self.labels())})")
        return control

    def value(self, label):
        return self.read().need(label).get("value")

    def enabled(self, label):
        return self.read().need(label).get("enabled", True)

    def set(self, label, value=None, settle=0.8):
        """Presses a button, sets a toggle, types into a field, picks a choice or moves a slider."""
        control = self.read().need(label)
        if not control.get("enabled", True):
            raise Outcome("broken", f"{label} is greyed out")
        try:
            self.c.bridge.call("settings-set", page=self.name, label=label, value=value)
        except bridge_module.BridgeError as error:
            raise Outcome("broken", f"changing {label}: {error}")
        time.sleep(settle)
        return self.read()

    def expect_value(self, label, wanted, what=None):
        seen = None
        for _ in range(12):
            seen = self.value(label)
            if seen == wanted or (isinstance(wanted, float) and isinstance(seen, (int, float)) and abs(seen - wanted) < 0.02):
                return
            time.sleep(0.25)
        raise Outcome("broken", what or f"{label} shows {seen!r}, expected {wanted!r}")


def open_settings(c, page):
    before = len(c.state()["toplevels"])
    c.command("settings", settle=1.5)
    c.until(lambda s: len(s["toplevels"]) > before, "expected the Settings window to open")
    return SettingsPage(c, page)


def answer_if_asked(c, *words):
    """Answers a confirmation (Windows asks before deleting a profile) with the button naming the action."""
    s = c.state()
    if s.get("dialogs"):
        responses = s["dialogs"][0]["responses"]
        c.answer(next((r for r in responses if any(w in r.lower() for w in words)), responses[0]))


@test("R7", "Settings ▸ Profiles: add, rename, duplicate, delete, the default, startup command and start folder")
def _(c):
    p = open_settings(c, "Profiles")
    p.require(("Profiles", "choice"), ("New Profile", "button"), ("Duplicate", "button"), ("Delete Profile", "button"),
              ("Name", "text"), ("Run command", "text"), ("Start in", "text"), ("Use as Default", "button"))
    p.set("New Profile")
    c.until(lambda s: "New Profile" in s["profiles"], "expected New Profile among the profiles")
    p.expect_value("Name", "New Profile", "the new profile isn't the one being edited")
    p.set("Name", "Test Renamed")
    c.until(lambda s: "Test Renamed" in s["profiles"] and "New Profile" not in s["profiles"], "expected renaming to show Test Renamed")
    p.set("Duplicate")
    c.until(lambda s: "Test Renamed copy" in s["profiles"], "expected Duplicate to add Test Renamed copy")
    p.expect_value("Name", "Test Renamed copy", "the copy isn't the one being edited")
    p.set("Delete Profile", settle=1.2)
    answer_if_asked(c, "delete", "remove")
    c.until(lambda s: "Test Renamed copy" not in s["profiles"] and "Test Renamed" in s["profiles"], "expected Delete Profile to remove the copy")
    p.set("Profiles", "Test Renamed")
    p.expect_value("Name", "Test Renamed", "choosing Test Renamed in the list didn't select it for editing")
    word = "PROFILE" + "RAN"
    p.set("Run command", f'echo {word[:3]}""{word[3:]}' if c.app.shell == "posix" else f"echo {word[:3]}^{word[3:]}")
    folder = os.path.join(c.app.home, "profile-start")
    os.makedirs(folder, exist_ok=True)
    p.set("Start in", folder)
    p.set("Use as Default")
    c.expect(not p.enabled("Use as Default"), "Use as Default stays available after making Test Renamed the default")
    p.set("Profiles", "Basic")
    c.expect(p.enabled("Use as Default"), "Use as Default is greyed out for Basic, which is no longer the default")
    windows = len(c.state()["windows"])
    c.command("new-window", settle=3)
    c.until(lambda s: len(s["windows"]) > windows and c.pane(s).get("profile") == "Test Renamed",
            "expected a new window to start with Test Renamed, the new default profile", timeout=8)
    c.until(lambda s: word in c.text(s), "expected the profile's run command to run in the new window", timeout=8)
    c.command("new-tab", settle=2)
    c.until(lambda s: c.pane(s).get("profile") == "Test Renamed", "expected the new tab to keep Test Renamed")
    c.pwd()
    c.until(lambda s: "profile-start" in c.text(s), "expected a new tab with the profile to start in its start folder")
    p.finish()


@test("R7", "A new window starts in the default profile's start folder")
def _(c):
    p = open_settings(c, "Profiles")
    folder = os.path.join(c.app.home, "window-start")
    os.makedirs(folder, exist_ok=True)
    p.set("Start in", folder)
    windows = len(c.state()["windows"])
    c.command("new-window", settle=3)
    c.until(lambda s: len(s["windows"]) > windows, "expected a new window")
    c.pwd()
    c.until(lambda s: "window-start" in c.text(s), "expected the new window's first tab to start in the profile's start folder")


@test("R8", "Settings ▸ Text: font, size 6–72, cursor, opacity 20–100 %, blur, blink, preview, Restore Defaults")
def _(c):
    p = open_settings(c, "Text")
    p.require(("Font", "choice"), ("Size", "number"), ("Cursor", "choice"), ("Background opacity", "slider"),
              ("Blur behind the terminal", "toggle"), ("Blinking cursor", "toggle"), "Preview", ("Restore Defaults", "button"))
    font, size, cursor = p.need("Font"), p.need("Size"), p.need("Cursor")
    c.expect(len(font.get("options", [])) >= 2, f"Font lists {font.get('options')}: expected the installed monospaced fonts")
    c.expect((size.get("min"), size.get("max")) == (6, 72), f"Size goes from {size.get('min')} to {size.get('max')}, not 6–72")
    c.expect({"Block", "Underline", "Bar"} <= set(cursor.get("options", [])), f"Cursor offers {cursor.get('options')}")
    opacity = p.find("Background opacity")
    if opacity:
        c.expect((opacity.get("min"), opacity.get("max")) == (0.2, 1), f"Background opacity goes from {opacity.get('min')} to {opacity.get('max')}, not 20–100 %")
    start_size, start_cursor = c.pane()["fontSize"], cursor.get("value")
    p.set("Size", 18)
    c.until(lambda s: c.pane(s)["fontSize"] == 18, "expected the open terminal to switch to 18 pt at once")
    preview = p.need("Preview").get("value", "")
    c.expect("18" in str(preview), f"the preview didn't follow the new size (it shows {preview!r})")
    other = next(f for f in font["options"] if f != font.get("value"))
    p.set("Font", other)
    p.expect_value("Font", other)
    p.set("Cursor", "Bar")
    p.expect_value("Cursor", "Bar")
    if opacity:
        p.set("Background opacity", 0.5)
        p.expect_value("Background opacity", 0.5)
        if "seeThrough" in c.pane():
            # Windows reports what it drew: the desktop shows through a half-transparent background.
            c.until(lambda s: c.pane(s)["seeThrough"] and abs(c.pane(s)["backgroundAlpha"] - 128) <= 1,
                    "expected the terminal's background to be drawn half transparent")
    for toggle in ("Blur behind the terminal", "Blinking cursor"):
        if p.find(toggle):
            was = p.value(toggle)
            p.set(toggle, not was)
            p.expect_value(toggle, not was)
    p.set("Restore Defaults", settle=1.2)
    c.until(lambda s: c.pane(s)["fontSize"] == start_size, f"expected Restore Defaults to return to {start_size} pt")
    p.expect_value("Cursor", start_cursor, "Restore Defaults left the cursor shape changed")
    p.finish()


@test("R9", "Settings ▸ Terminal: Option as Meta, scrollback 100–1,000,000, bell, new tabs, restore, ask before closing")
def _(c):
    p = open_settings(c, "Terminal")
    p.require((meta_setting(c), "toggle"), ("Scrollback", "number"), ("Bell", "choice"), ("New tabs open in", "choice"),
              ("Restore windows and tabs when Herb's Terminal opens", "toggle"), ("Ask before closing a tab with running processes", "toggle"))
    scrollback, bell, new_tabs = p.need("Scrollback"), p.need("Bell"), p.need("New tabs open in")
    c.expect((scrollback.get("min"), scrollback.get("max")) == (100, 1_000_000),
             f"Scrollback goes from {scrollback.get('min')} to {scrollback.get('max')}, not 100–1,000,000")
    c.expect(len(bell.get("options", [])) == 4, f"Bell offers {bell.get('options')}: expected sound, flash, both and none")
    c.expect(new_tabs.get("options") == ["Same folder as the current tab", "Home folder"], f"New tabs open in offers {new_tabs.get('options')}")
    p.set("Scrollback", 500)
    p.expect_value("Scrollback", 500)
    other = next(b for b in bell["options"] if b != bell.get("value"))
    p.set("Bell", other)
    p.expect_value("Bell", other)
    p.set("New tabs open in", "Home folder")
    p.expect_value("New tabs open in", "Home folder")
    asked = c.state()["settings"].get("askBeforeClosing")
    p.set("Ask before closing a tab with running processes", not asked)
    c.until(lambda s: s["settings"].get("askBeforeClosing") == (not asked), "expected Ask before closing to change the app's setting")
    for toggle in (meta_setting(c), "Restore windows and tabs when Herb's Terminal opens"):
        if p.find(toggle):
            was = p.value(toggle)
            p.set(toggle, not was)
            p.expect_value(toggle, not was)
    p.finish()


@test("R10", "Settings ▸ Window: columns × rows (100 × 30), size badge, Apply to Open Windows, Use Front Window's Size, Reset")
def _(c):
    p = open_settings(c, "Window")
    p.require(("Show columns × rows while resizing", "toggle"), ("Columns", "number"), ("Rows", "number"),
              ("Apply to Open Windows", "button"), ("Use Front Window's Size", "button"), ("Reset", "button"))
    c.expect((p.value("Columns"), p.value("Rows")) == default_grid(c), f"new windows are {p.value('Columns')} × {p.value('Rows')}, not {default_grid(c)}")
    p.set("Columns", 90)
    p.set("Rows", 25)
    c.until(lambda s: (s["settings"]["windowColumns"], s["settings"]["windowRows"]) == (90, 25), "expected 90 × 25 for new windows")
    p.set("Apply to Open Windows", settle=1.5)
    c.until(lambda s: (c.pane(s)["columns"], c.pane(s)["rows"]) == (90, 25), "expected Apply to Open Windows to make the window 90 × 25", timeout=8)
    p.set("Reset")
    p.expect_value("Columns", default_grid(c)[0])
    p.expect_value("Rows", default_grid(c)[1])
    p.set("Use Front Window's Size")
    p.expect_value("Columns", 90, "Use Front Window's Size didn't copy the window's 90 columns")
    p.expect_value("Rows", 25, "Use Front Window's Size didn't copy the window's 25 rows")
    was = p.value("Show columns × rows while resizing")
    p.set("Show columns × rows while resizing", not was)
    p.expect_value("Show columns × rows while resizing", not was)
    p.finish()


@test("R11", "Settings ▸ Colors: color scheme, presets, import and removal")
def _(c):
    p = open_settings(c, "Colors")
    p.require(("Color scheme", "choice"), ("Color preset", "choice"), ("Import iTerm2 Preset…", "button"), ("Remove", "button"))
    scheme, themes = p.need("Color scheme"), p.need("Color preset")
    c.expect(scheme.get("options") == ["System", "Light", "Dark"], f"Color scheme offers {scheme.get('options')}")
    want = ["Solarized Dark", "Solarized Light", "Tango Dark", "Tango Light", "Gruvbox Dark", "Nord"]
    c.expect(all(n in themes.get("options", []) for n in want), f"Color preset offers {themes.get('options')}")
    p.set("Color scheme", "Dark")
    p.expect_value("Color scheme", "Dark")
    p.set("Color scheme", "System")
    p.set("Color preset", "Nord")
    p.expect_value("Color preset", "Nord")
    c.expect(not p.enabled("Remove"), "Remove is available for Nord, a built-in preset")
    path = os.path.join(c.app.home, "Test Sunset.itermcolors")
    with open(path, "w", encoding="utf-8") as f:
        f.write(ITERM_PRESET)
    c.bridge.call("choose-file", path=path)
    p.set("Import iTerm2 Preset…", settle=1.5)
    answer_if_asked(c, "ok")
    c.until(lambda s: "Test Sunset" in s.get("presets", []), "expected Test Sunset among the presets", timeout=8)
    p.expect_value("Color preset", "Test Sunset", "the imported preset isn't the one in use")
    p.set("Remove", settle=1.2)
    answer_if_asked(c, "remove", "delete")
    c.until(lambda s: "Test Sunset" not in s.get("presets", []), "expected Remove to delete the imported preset")
    c.expect("Test Sunset" not in (p.need("Color preset").get("options") or []), "Test Sunset is still listed after Remove")
    p.finish()

def system_is_dark(c):
    """Whether the system asks apps for dark mode: the Mac's AppleInterfaceStyle, the desktop's settings portal on
    Linux (color-scheme 1 is dark), Windows' AppsUseLightTheme."""
    if c.system == "mac":
        return subprocess.run(["defaults", "read", "-g", "AppleInterfaceStyle"], capture_output=True, text=True).stdout.strip() == "Dark"
    if c.system == "linux":
        out = subprocess.run(["gdbus", "call", "--session", "--dest", "org.freedesktop.portal.Desktop", "--object-path",
                              "/org/freedesktop/portal/desktop", "--method", "org.freedesktop.portal.Settings.Read",
                              "org.freedesktop.appearance", "color-scheme"], capture_output=True, text=True).stdout
        return bool(re.search(r"uint32 1\b", out))
    out = subprocess.run(["reg", "query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v",
                          "AppsUseLightTheme"], capture_output=True, text=True).stdout
    return bool(re.search(r"AppsUseLightTheme\s+REG_DWORD\s+0x0\b", out))

def question_brightness(c, p, heading):
    """How bright the question over the window is, in a strip of it just above its heading (not the dimmed window
    around it)."""
    if c.system == "mac":
        # The question starts 60 points from the top, in the middle: a strip of it above its text.
        scale = p.width / 826
        box = p.box(p.width / 2 - 150 * scale, 64 * scale, 300 * scale, 6 * scale)
    else:
        nodes = c.uia()
        title = next((n for n in nodes if heading in n.get("name", "") and n.get("rect") and n.get("depth", 0) > 0), None)
        c.expect(title, f"the accessibility tree has no {heading!r} heading with a place")
        scale = p.width / window_rect(nodes)[2]
        x, y, w, h = on_window(nodes, title)
        box = p.box(x * scale, (y - 6) * scale, min(w, 300) * scale, 4 * scale)
    pixels = [sum(q) / 3 for row in box for q in row]
    return sum(pixels) / len(pixels)

@test("R12", "Light and dark for the whole app: the window, a question, Settings and Manage Logins; System follows the system's mode")
def _(c):
    dark_system = system_is_dark(c)
    seen = {}
    for scheme in ("Light", "Dark", "System"):
        if seen:
            c.relaunch(lambda data: [os.remove(os.path.join(data, f)) for f in os.listdir(data) if f.startswith("logins.sqlite3")])
        # Each window as the app draws it (the bridge's picture), on every system.
        c.bridge.call("settings-page", page="Colors")
        c.bridge.call("settings-set", page="Colors", label="Color scheme", value=scheme)
        time.sleep(1.5)
        seen[scheme, "Settings"] = c.picture(f"R12-{scheme}-settings", window="settings").brightness()
        c.bridge.call("close-settings")
        time.sleep(0.8)
        seen[scheme, "the window"] = c.picture(f"R12-{scheme}-window").brightness()
        c.command("toggle-explorer", settle=2)
        seen[scheme, "the explorer"] = c.picture(f"R12-{scheme}-explorer").brightness()
        c.command("toggle-explorer", settle=1)
        c.command("connect", settle=1.5)
        c.until(lambda s: has_dialog(s, "Create an Administrator Password"), "expected the Administrator Password question")
        seen[scheme, "a question"] = question_brightness(c, c.picture(f"R12-{scheme}-question"), "Create an Administrator Password")
        c.answer("Not Now", heading="Create an Administrator Password")
        c.command("manage-logins", settle=1.5)
        s = c.state()
        if s.get("dialogs"):
            c.answer("Store as Plain Text", heading=s["dialogs"][0]["heading"])
            c.answer("Store as Plain Text", heading="Store saved logins as plain text?")
        seen[scheme, "Manage Logins"] = c.picture(f"R12-{scheme}-logins", window="logins").brightness()
    parts = sorted({part for _, part in seen})
    c.notes.append("brightness: " + ", ".join(f"{part} {seen['Light', part]:.0f}/{seen['Dark', part]:.0f}/{seen['System', part]:.0f}" for part in parts)
                   + f"; the system is {'dark' if dark_system else 'light'}")
    for part in parts:
        c.expect(seen["Light", part] > 170, f"{part} isn't light in the Light scheme ({seen['Light', part]:.0f} of 255)")
        c.expect(seen["Dark", part] < 100, f"{part} isn't dark in the Dark scheme ({seen['Dark', part]:.0f} of 255)")
        wanted = seen["Dark" if dark_system else "Light", part]
        c.expect(abs(seen["System", part] - wanted) < 12, f"{part} doesn't follow the system's {'dark' if dark_system else 'light'} mode in the System scheme")

# ---------------------------------------------------------------- S: SSH

@test("S1", "Connect via SSH dialog")
def _(c):
    c.command("connect", settle=1.5)
    c.until(lambda s: has_window(s, "Connect") or has_dialog(s, "Administrator") or s.get("dialogs"), "expected the Connect via SSH dialog")
@test("S2", "Once logged in, the explorer moves to the same host and account")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.expect(account["label"] in c.window(s)["title"], f"the title doesn't name {account['label']}: {c.window(s)['title']!r}")
    c.command("toggle-explorer", settle=2)
    c.until(lambda s: c.tab(s).get("explorer", {}).get("remote") and c.tab(s)["explorer"].get("path", "").rstrip("/") == f"/home/{account['user']}",
            f"expected the explorer in {account['user']}'s home on the host", timeout=15)

@test("S2", "Connecting while the tab is busy opens a new tab for it")
def _(c):
    c.run("sleep 40", "ping -n 41 127.0.0.1 >nul", settle=1.5)
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.expect(len(c.tabs(s)) == 2, f"expected a second tab for the login, saw {[t['name'] for t in c.tabs(s)]}")

@test("S4", "Disconnect returns the tab and title to this computer")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("disconnect", settle=2)
    c.until(lambda s: connection(c, s).get("state") in ("local", "failed") and account["label"] not in c.window(s)["title"],
            "expected the tab back on this computer", timeout=15)

@test("S5", "A failed login says so, and the title goes back to this computer")
def _(c):
    account, s = connect_test_host(c, password="wrong-" + str(int(time.time())))
    # ssh asks again in the terminal after a refused saved password; give up there.
    c.type("\x03", settle=1)
    c.until(lambda s: connection(c, s).get("state") != "connected" and account["label"] not in c.window(s)["title"],
            "expected the failed login to leave the tab on this computer", timeout=20)

@test("S7", "No password on screen")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.expect(account["password"] not in c.text(s), "the password is on the screen")

@test("S10", "Connection details while connected")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("connect-button", settle=1.5)
    c.until(lambda s: has_window(s, "Connection") or any(account["label"] in d["heading"] or "Connection" in d["heading"] for d in s.get("dialogs", [])),
            "expected the connection details")

def explorer_follows_with_password(c, account):
    """The explorer shows the host's home folder; where it signs in on its own (Windows), it may ask for the password."""
    c.command("toggle-explorer", settle=2)
    deadline = time.time() + 60
    while time.time() < deadline:
        s = c.state()
        for dialog in s.get("dialogs", []):
            if "Sign in" in dialog["heading"]:
                c.answer(next(r for r in dialog["responses"] if r.lower() != "cancel"), [account["password"]], heading=dialog["heading"])
        explorer = c.tab(s).get("explorer", {})
        if explorer.get("remote") and explorer.get("path", "").rstrip("/") == f"/home/{account['user']}":
            return
        time.sleep(0.5)
    s = c.state()
    raise Outcome("broken", f"expected the explorer in {account['user']}'s home on the host (explorer: {c.tab(s).get('explorer')}; {summary(s)})")

def typed_ssh_tab(c, shell):
    """A new tab running `shell` (zsh or bash) with the shell integration, the scene's own startup files only; the
    test account. On Windows the tab is the scene's own Command Prompt, or Windows PowerShell when asked for."""
    account = ssh_account()
    if not account:
        c.unverified(NEEDS_SSH)
    if c.system == "windows" and shell != "powershell":
        return account
    path = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), r"System32\WindowsPowerShell\v1.0\powershell.exe") \
        if shell == "powershell" else shutil.which(shell)
    if not path:
        c.unverified(f"{shell} isn't installed here")
    if not c.bridge.call("scene-shell", path=path):
        c.unverified("this platform's test bridge can't start a zsh or bash tab yet")
    c.command("new-tab", settle=2.5)
    return account

def typed_ssh_login(c, account, line, wrong_first=False):
    """Types `line` (an ssh command) and answers ssh's questions in the terminal as a person would: the host key,
    then the password (a wrong one first, when asked to). Returns what was asked."""
    c.run(line, settle=2)
    asked = {"hostKey": False, "retry": False, "titles": set()}
    deadline, passwords = time.time() + 40, 0
    while time.time() < deadline:
        s = c.state()
        text = c.text(s)
        # Every title shown while it connects: the window's, and each tab's and its subtitle.
        asked["titles"].add(c.window(s)["title"])
        for tab in c.window(s).get("tabs", []):
            for pane in tab.get("panes", []):
                asked["titles"].update(filter(None, (pane.get("title"), pane.get("subtitle"))))
        last = text.rstrip().splitlines()[-1] if text.strip() else ""
        if "(yes/no" in last and not asked["hostKey"]:
            asked["hostKey"] = True
            c.type("yes" + c.app.enter, settle=1)
        elif last.lower().endswith("password:") and text.lower().count("password:") > passwords:
            # Each new password prompt is answered once: the first with a wrong password when asked to.
            wrong = wrong_first and passwords == 0
            c.type(("not-" + account["password"] if wrong else account["password"]) + c.app.enter, settle=2.5)
            passwords += 1
            if wrong:
                # A wrong password is asked for again ("Permission denied, please try again", or just a new prompt).
                c.until(lambda s: c.text(s).lower().count("password:") > passwords, "expected ssh to ask for the password again",
                        timeout=15)
                asked["retry"] = True
        elif connection(c, s).get("state") == "connected" and logged_in(c, account, s):
            break
        time.sleep(0.5)
    expect_connected(c, account, c.state())
    return asked

def expect_typed_ssh_followed(c, account):
    s = c.state()
    c.expect(account["label"] in c.window(s)["title"], f"the title doesn't name {account['label']}: {c.window(s)['title']!r}")
    explorer_follows_with_password(c, account)
    c.command("toggle-explorer", settle=1.5)
    c.run("exit", settle=2)
    c.until(lambda s: connection(c, s).get("state") == "local" and account["label"] not in c.window(s)["title"],
            "expected exit to return the tab to this computer", timeout=15)

def no_key_login(account):
    """ssh options for a password login: no keys or agent of this computer's account get in first."""
    return f"-o PubkeyAuthentication=no -o PreferredAuthentications=keyboard-interactive,password -p {account['port']}"

@test("S3", "A typed ssh is followed, and exit returns the tab (zsh; Command Prompt on Windows)")
def _(c):
    account = typed_ssh_tab(c, "zsh")
    options = "" if c.system == "windows" else no_key_login(account) + " "
    typed_ssh_login(c, account, f"ssh {options}-p {account['port']} {account['user']}@{account['host']}")
    expect_typed_ssh_followed(c, account)

if sys.platform != "win32":
    @test("S3", "A typed ssh is followed in bash too")
    def _(c):
        account = typed_ssh_tab(c, "bash")
        typed_ssh_login(c, account, f"ssh {no_key_login(account)} {account['user']}@{account['host']}")
        expect_typed_ssh_followed(c, account)
else:
    @test("S3", "A typed ssh is followed in Windows PowerShell too")
    def _(c):
        account = typed_ssh_tab(c, "powershell")
        typed_ssh_login(c, account, f"ssh {no_key_login(account)} {account['user']}@{account['host']}")
        expect_typed_ssh_followed(c, account)


@test("S6", "The explorer shares a typed ssh's login (ControlMaster), with no second password")
def _(c):
    c.only("mac", "linux", reason="Windows' ssh can't share one connection between programs: there the explorer logs in on its own (S3)")
    account = typed_ssh_tab(c, "zsh")
    typed_ssh_login(c, account, f"ssh {no_key_login(account)} {account['user']}@{account['host']}")
    c.command("toggle-explorer", settle=2)
    def home_shown(s):
        asked = [d for d in s.get("dialogs", []) if "Sign in" in d["heading"]]
        if asked:
            raise Outcome("broken", f"the explorer asked to sign in again: {asked[0]['heading']!r}")
        e = c.tab(s).get("explorer", {})
        return e.get("remote") and e.get("path", "").rstrip("/") == f"/home/{account['user']}"
    c.until(home_shown, f"expected the explorer in {account['user']}'s home on the host, through the shell's connection",
            timeout=20)
    import glob
    sockets = glob.glob(f"/tmp/herbs-{os.getuid()}-t*/cm-*")
    c.expect(sockets, "expected the shell's shared connection (a ControlMaster socket) in the test copy's folder")

@test("S8", "Host-key questions and password retries are asked in the terminal")
def _(c):
    account = typed_ssh_tab(c, "zsh")
    # A known-hosts file of the scene's own: the host is new to it, so ssh asks about its key.
    known = os.path.join(c.app.home, "known_hosts-s8")
    if os.path.exists(known):
        os.remove(known)
    asked = typed_ssh_login(c, account, f"ssh {no_key_login(account)} -o UserKnownHostsFile={known} "
                                        f"{account['user']}@{account['host']}", wrong_first=True)
    c.expect(asked["hostKey"], "expected ssh to ask about the new host's key in the terminal")
    c.expect(asked["retry"], "expected a wrong password to be asked again in the terminal")
    # The title shows the ssh as typed, without the options the app adds to it.
    added = sorted(t for t in asked["titles"] if "ControlPath" in t or "ControlMaster" in t)
    c.expect(not added, f"expected the titles to leave out the app's own ssh options: {added}")
    c.expect(any("ssh" in t for t in asked["titles"]), f"expected a title naming the ssh while it connects: {sorted(asked['titles'])}")
    c.expect(c.state().get("dialogs") == [], f"expected no dialogs, only the terminal: {c.state().get('dialogs')}")

@test("S9", "Your own ssh configuration: a Host alias is followed to the host it names")
def _(c):
    account = typed_ssh_tab(c, "zsh")
    config = os.path.join(c.app.home, "ssh-config-s9")
    with open(config, "w", newline="\n") as f:
        f.write(f"Host ht-s9-alias\n  HostName {account['host']}\n  User {account['user']}\n  Port {account['port']}\n"
                "  PubkeyAuthentication no\n  PreferredAuthentications keyboard-interactive,password\n")
    typed_ssh_login(c, account, f"ssh -F {config} ht-s9-alias")
    expect_typed_ssh_followed(c, account)

HOST_SILENT_FOR = 30  # seconds the test host stays silent; the rule removes itself after that

def silence_test_host(c, account):
    """Makes the test host stop answering the test account (as when it's switched off): firewall rules on the host
    drop everything sent on that account's SSH connections from this computer (found from its sshd processes and the
    session's SSH_CLIENT, so the other machines' runs, which share the account, carry on), and remove themselves
    after HOST_SILENT_FOR seconds. Typed into the tab's own session; sudo's password goes in at sudo's prompt, never
    on a command line or the screen. (The kernel's owner match can't be used: the root listener creates the sockets.)"""
    user = account["user"]
    script = ("iptables -N '\"$HTC\"' 2>/dev/null; iptables -F '\"$HTC\"'; iptables -C OUTPUT -j '\"$HTC\"' 2>/dev/null || iptables -I OUTPUT -j '\"$HTC\"'; "
              f"for port in $(ss -Htnp state established \"( sport = :22 )\" | grep -E \"pid=($(pgrep -d\"|\" -u {user} sshd)),\" "
              "| awk \"{print \\$4}\" | grep \"^'\"${SSH_CLIENT%% *}\"':\" | sed \"s/.*://\"); do iptables -A '\"$HTC\"' -p tcp --sport 22 --dport $port -j DROP; done; "
              f"nohup setsid sh -c \"sleep {HOST_SILENT_FOR}; iptables -D OUTPUT -j '\"$HTC\"'; iptables -F '\"$HTC\"'; iptables -X '\"$HTC\"'\" >/dev/null 2>&1 &")
    # A chain of its own per client, so runs from different machines don't clear each other's rules.
    c.type("HTC=HT$(echo ${SSH_CLIENT%% *} | tr -d .:); sudo -k; sudo sh -c '" + script + "'" + c.app.enter, settle=1.5)
    c.until(lambda s: "password" in c.text(s).lower().split("sudo -k")[-1], "expected sudo to ask for the password", timeout=10)
    c.type(account["password"] + c.app.enter, settle=0.5)
    return time.time()

@test("S6", "Keepalive ends a session whose host has gone away")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    started = silence_test_host(c, account)
    try:
        # The spec says about 15 s (ServerAlive every 5 s, two misses); allow some slack, never the TCP timeout.
        c.until(lambda s: connection(c, s).get("state") != "connected", "expected the session to end once the host stopped answering",
                timeout=25)
        c.expect(time.time() - started < 25, "expected the dead session to end within about 15 seconds")
        c.until(lambda s: account["label"] not in c.window(s)["title"], "expected the title back on this computer", timeout=8)
    finally:
        time.sleep(max(0, HOST_SILENT_FOR + 2 - (time.time() - started)))

@test("Z4", "A host that goes away is an error, never a crash")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("toggle-explorer", settle=2)
    c.until(lambda s: c.tab(s).get("explorer", {}).get("remote"), "expected the host's files", timeout=15)
    started = silence_test_host_from_explorer(c, account)
    try:
        c.bridge.call("explorer-go", path="/etc")
        # The app keeps answering while the explorer waits on a host that's gone, and ends up reporting it.
        c.until(lambda s: connection(c, s).get("state") != "connected" or c.tab(s)["explorer"].get("status"),
                "expected the explorer or the session to report the lost host", timeout=45)
        c.expect(c.state() is not None, "expected the app to keep answering")
    finally:
        time.sleep(max(0, HOST_SILENT_FOR + 2 - (time.time() - started)))

def silence_test_host_from_explorer(c, account):
    """silence_test_host, typed in the terminal while the explorer shows."""
    c.command("toggle-explorer", settle=1)
    started = silence_test_host(c, account)
    c.command("toggle-explorer", settle=1)
    return started


# ---------------------------------------------------------------- E: File explorer (in the scene's own folder only)

def explorer_at_home(c, files=True):
    if files:
        c.run("mkdir -p sub && printf 'hello\\n' > note.txt", "mkdir sub & echo hello> note.txt", settle=1.5)
    c.command("toggle-explorer", settle=1.2)
    if c.bridge.call("explorer-go", path=c.app.home) == "unsupported":
        c.unverified("this platform's test bridge can't drive the explorer yet")
    s = c.until(lambda s: c.tab(s).get("explorer", {}).get("path", "").rstrip("/\\").lower() == c.app.home.rstrip("/\\").lower(),
                "expected the explorer in the scene's folder")
    return s

def items(c, s=None):
    return c.tab(s).get("explorer", {}).get("items", [])

def names(c, s=None):
    """The list's names without the folder mark some bridges add."""
    return [i.rstrip("/\\") for i in items(c, s)]

def safe(c):
    """Never change files outside the scene's folder."""
    path = c.tab().get("explorer", {}).get("path", "")
    if not path.lower().startswith(c.app.home.lower()):
        raise Outcome("error", f"refused: the explorer is at {path}, outside the scene's folder")

def places(c, s=None):
    found = c.tab(s).get("explorer", {}).get("places")
    if found is None:
        c.unverified("checked by hand: the bridge doesn't report places")
    return found

@test("E1", "Places on this computer: Home, the user folders, the whole disk and Trash")
def _(c):
    explorer_at_home(c, files=False)
    p = places(c)
    c.expect("Home" in p, f"expected Home among the places, saw {p}")
    if c.system == "windows":
        c.expect(any(re.search(r"\([A-Z]:\)$", name) for name in p), f"expected the drives, saw {p}")
    else:
        c.expect("Computer" in p and "Trash" in p, f"expected Computer and Trash, saw {p}")

@test("E1", "Places on a host: Home and File System")
def _(c):
    host_explorer(c)
    c.until(lambda s: {"Home", "File System"} <= set(places(c, s)), f"expected Home and File System on the host", timeout=10)
@test("E2", "Bookmarks: add and remove a folder")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "sub/" in items(c, s) or "sub" in items(c, s), "expected the folder sub in the list")
    sub = c.app.home.rstrip("/\\") + ("/sub" if c.system != "windows" else "\\sub")
    def bookmark_sub():
        c.bridge.call("explorer-go", path=c.app.home)
        c.until(lambda s: "sub/" in items(c, s) or "sub" in items(c, s), "expected the folder sub in the list")
        c.bridge.call("explorer-select", names=["sub"])
        c.command("explorer.bookmark-selected", settle=0.8)
        c.bridge.call("explorer-go", path=sub)
    bookmark_sub()
    c.until(lambda s: c.tab(s)["explorer"]["path"].rstrip("/\\").endswith("sub") and c.tab(s)["explorer"].get("bookmarked") is True,
            "expected sub to be bookmarked")
    bookmark_sub()
    c.until(lambda s: c.tab(s)["explorer"]["path"].rstrip("/\\").endswith("sub") and c.tab(s)["explorer"].get("bookmarked") is False,
            "expected Remove Bookmark to take sub out")

@test("E3", "Navigate: go into a folder and back")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "sub/" in items(c, s) or "sub" in items(c, s), "expected the folder sub in the list")
    c.bridge.call("explorer-go", path=c.app.home.rstrip("/\\") + ("/sub" if c.system != "windows" else "\\sub"))
    c.until(lambda s: c.tab(s)["explorer"]["path"].rstrip("/\\").endswith("sub"), "expected to be in sub")
    def at(target):
        return lambda s: c.tab(s)["explorer"]["path"].rstrip("/\\").lower() == target.rstrip("/\\").lower()
    home, sub = c.app.home, c.app.home.rstrip("/\\") + ("/sub" if c.system != "windows" else "\\sub")
    for name in ("explorer.back", "explorer.forward", "explorer.up", "explorer.home"):
        if c.bridge.call("probe", name=name) in ("missing", "unsupported"):
            c.unverified("going into a folder works; Back, Forward, Up and Home are buttons the bridge doesn't press yet")
    c.command("explorer.back", settle=1)
    c.until(at(home), "expected Back to return to the first folder")
    c.command("explorer.forward", settle=1)
    c.until(at(sub), "expected Forward to go into sub again")
    c.command("explorer.up", settle=1)
    c.until(at(home), "expected Up to open the folder holding sub")
    c.bridge.call("explorer-go", path=sub)
    c.until(at(sub), "expected to be in sub again")
    c.command("explorer.home", settle=1)
    c.until(lambda s: c.tab(s)["explorer"]["path"].rstrip("/\\") not in ("", sub.rstrip("/\\")), "expected Home to leave sub for the home folder")

@test("E4", "Path segments and editable location")
def _(c):
    explorer_at_home(c)
    home = c.tab()["explorer"]["path"].rstrip("/\\")
    sub = home + ("\\sub" if c.system == "windows" else "/sub")
    def at(target):
        return lambda s: c.tab(s)["explorer"]["path"].rstrip("/\\").lower() == target.lower()
    def location(typed, key="Enter"):
        c.command("explorer.location", settle=0.5)
        c.until(lambda s: c.tab(s)["explorer"].get("editingLocation"), "expected Open Location to show the location field")
        if c.bridge.call("keys", text=typed, keys=[key]) == "unsupported":
            c.unverified("this platform's test bridge can't type into the location field yet")
        c.until(lambda s: not c.tab(s)["explorer"].get("editingLocation"), f"expected {key} to close the location field")
    location("sub")
    c.until(at(sub), "expected the relative path sub to open")
    location("~")
    c.until(at(home), "expected ~ to open the home folder")
    location("nowhere", key="Escape")
    time.sleep(0.5)
    c.expect(at(home)(c.state()), "expected Escape to stay in the folder")
    c.bridge.call("explorer-go", path=sub)
    s = c.until(at(sub), "expected to be in sub")
    crumbs = c.tab(s)["explorer"].get("crumbs", [])
    name = os.path.basename(home)
    crumb = next((x for x in crumbs if x["name"] == name), None)
    if not crumb:
        c.picture("E4-crumbs")
    c.expect(crumb, f"expected a path segment named {name}, saw {[(x['name'], x['rect']) for x in crumbs]}")
    x, y, w, h = crumb["rect"]
    c.bridge.call("pointer", x=x + w / 2, y=y + h / 2)
    c.until(at(home), f"expected a click on the {name} segment to open it")

@test("E5", "Open a text file from the explorer")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt in the list")
    c.bridge.call("explorer-select", names=["note.txt"])
    c.command("explorer.open", settle=2)
    c.until(lambda s: c.tab(s)["kind"] == "editor", "expected note.txt to open in the text editor")

@test("E6", "File Actions commands")
def _(c):
    explorer_at_home(c, files=False)
    c.probe("explorer.cut", "explorer.copy", "explorer.delete", enabled=False)
    c.probe("explorer.paste", "explorer.select-all", "explorer.new-folder", "explorer.new-file", "explorer.undo", "explorer.redo",
            "explorer.find", "explorer.upload", "explorer.download", enabled=False)

@test("E7", "Copy and paste here gives a 'copy' name")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt in the list")
    safe(c)
    c.bridge.call("explorer-select", names=["note.txt"])
    c.command("explorer.copy"); c.command("explorer.paste", settle=2)
    c.until(lambda s: any(i.startswith("note copy") for i in items(c, s)), "expected a 'note copy.txt'")

@test("E8", "Undo and Redo a move to Trash")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt in the list")
    safe(c)
    c.bridge.call("explorer-select", names=["note.txt"])
    c.command("explorer.delete", settle=2)
    s = c.state()
    if s.get("dialogs"):
        c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() not in ("cancel",)))
    c.until(lambda s: "note.txt" not in items(c, s), "expected note.txt to go to the Trash")
    c.command("explorer.undo", settle=2)
    c.until(lambda s: "note.txt" in items(c, s), "expected Undo to bring note.txt back")
    c.command("explorer.redo", settle=2)
    c.until(lambda s: "note.txt" not in items(c, s), "expected Redo to move it again")

@test("E8", "Undo and Redo a copy")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt in the list")
    safe(c)
    c.bridge.call("explorer-select", names=["note.txt"])
    c.command("explorer.copy", settle=0.6)
    c.command("explorer.paste", settle=2)
    c.until(lambda s: "note copy.txt" in items(c, s), "expected the copy, note copy.txt")
    c.command("explorer.undo", settle=2)
    c.until(lambda s: "note copy.txt" not in items(c, s) and "note.txt" in items(c, s), "expected Undo to remove the copy")
    c.command("explorer.redo", settle=2)
    c.until(lambda s: "note copy.txt" in items(c, s), "expected Redo to bring the copy back")

@test("E8", "Undo and Redo a move")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt in the list")
    safe(c)
    sub = c.app.home.rstrip("/\\") + ("/sub" if c.system != "windows" else "\\sub")
    c.bridge.call("explorer-select", names=["note.txt"])
    c.command("explorer.cut", settle=0.6)
    c.bridge.call("explorer-go", path=sub)
    c.command("explorer.paste", settle=2)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt moved into sub")
    c.command("explorer.undo", settle=2)
    c.until(lambda s: "note.txt" not in items(c, s), "expected Undo to move note.txt back out of sub")
    c.command("explorer.redo", settle=2)
    c.until(lambda s: "note.txt" in items(c, s), "expected Redo to move it into sub again")

@test("E8", "Host: Undo and Redo a move")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("toggle-explorer", settle=2)
    home = f"/home/{account['user']}"
    if c.bridge.call("explorer-go", path=home) == "unsupported":
        c.unverified("this platform's test bridge can't drive the explorer yet")
    c.until(lambda s: c.tab(s).get("explorer", {}).get("remote"), "expected the host's files", timeout=15)
    stamp = int(time.time())
    moved, box = f"undo-item-{stamp}", f"undo-box-{stamp}"
    for name in (moved, box):
        c.command("explorer.new-folder", settle=1.2)
        s = c.until(lambda s: s.get("dialogs"), "expected the New Folder dialog")
        c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"), [name])
        c.until(lambda s: any(i.rstrip("/") == name for i in items(c, s)), "expected the new folder on the host", timeout=10)
    try:
        c.bridge.call("explorer-select", names=[moved + "/", moved])
        c.command("explorer.cut", settle=0.6)
        c.bridge.call("explorer-go", path=f"{home}/{box}")
        c.until(lambda s: c.tab(s)["explorer"]["path"].rstrip("/").endswith(box), "expected to be in the box folder", timeout=10)
        c.command("explorer.paste", settle=2)
        c.until(lambda s: any(i.rstrip("/") == moved for i in items(c, s)), "expected the folder moved into the box", timeout=10)
        c.command("explorer.undo", settle=2)
        c.until(lambda s: not any(i.rstrip("/") == moved for i in items(c, s)), "expected Undo to move it back out", timeout=10)
        c.command("explorer.redo", settle=2)
        c.until(lambda s: any(i.rstrip("/") == moved for i in items(c, s)), "expected Redo to move it in again", timeout=10)
    finally:
        # Leave the test account as it was.
        c.bridge.call("explorer-go", path=home)
        time.sleep(1.5)
        c.bridge.call("explorer-select", names=[box + "/", box, moved + "/", moved])
        c.command("explorer.delete", settle=1.2)
        for d in c.state().get("dialogs", []):
            c.answer(next(r for r in d["responses"] if r.lower() not in ("cancel",)))

@test("E9", "System file clipboard, both ways")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt in the list")
    safe(c)
    # Out: the explorer's Copy puts the file on the clipboard as files, for the system's file manager.
    c.bridge.call("explorer-select", names=["note.txt"])
    c.command("explorer.copy", settle=1)
    note = os.path.join(c.app.home, "note.txt")
    files = c.app.clipboard()["files"]
    c.expect(any(os.path.normcase(f) == os.path.normcase(note) for f in files), f"expected note.txt on the clipboard as a file (it has {files})")
    # In: a file the file manager copied pastes into the explorer.
    other = os.path.join(c.app.home, "sub", "from-files.txt")
    os.makedirs(os.path.dirname(other), exist_ok=True)
    with open(other, "w") as f:
        f.write("from the file manager\n")
    c.app.set_clipboard(files=[other])
    c.command("explorer.paste", settle=2)
    c.until(lambda s: "from-files.txt" in items(c, s), "expected the copied file to paste into the explorer")
@test("E10", "Host: new folder, rename and delete")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("toggle-explorer", settle=2)
    if c.bridge.call("explorer-go", path=f"/home/{account['user']}") == "unsupported":
        c.unverified("this platform's test bridge can't drive the explorer yet")
    c.until(lambda s: c.tab(s).get("explorer", {}).get("remote"), "expected the host's files", timeout=15)
    name = f"made-by-test-{int(time.time())}"
    c.command("explorer.new-folder", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected the New Folder dialog")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"), [name])
    c.until(lambda s: any(i.rstrip("/") == name for i in items(c, s)), "expected the new folder on the host", timeout=10)
    c.bridge.call("explorer-select", names=[name + "/", name])
    c.command("explorer.delete", settle=1.2)
    s = c.state()
    if s.get("dialogs"):
        c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() not in ("cancel",)))
    c.until(lambda s: not any(i.rstrip("/") == name for i in items(c, s)), "expected the folder gone from the host", timeout=10)
@test("E11", "Pasting between this computer and a host")
def _(c):
    account = host_explorer(c)
    home, name = host_folder(c, account, "e11")
    local = os.path.join(c.app.home, "e11-file.txt")
    try:
        # A file copied on this computer and pasted on the host is uploaded.
        with open(local, "w", encoding="utf-8", newline="\n") as f:
            f.write("from this computer\n")
        c.app.set_clipboard(files=[local])
        c.command("explorer.paste", settle=2)
        c.until(lambda s: "e11-file.txt" in names(c, s), "expected the file from this computer uploaded to the host", timeout=30)
        # The host's copy, pasted into this computer's folder in another tab, is downloaded.
        os.remove(local)
        c.bridge.call("explorer-select", names=["e11-file.txt"])
        c.command("explorer.copy", settle=1)
        c.command("new-tab", settle=1.5)
        explorer_at_home(c, files=False)
        c.command("explorer.paste", settle=2)
        def downloaded():
            try:
                return open(local, "rb").read() == b"from this computer\n"
            except OSError:
                return False
        c.until(lambda s: downloaded(), "expected the host's file downloaded into this computer's folder", timeout=30)
    finally:
        c.command("previous-tab", settle=1)
        remove_host_folder(c, home, name)

@test("E12", "A folder can't be pasted into itself")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "sub/" in items(c, s) or "sub" in items(c, s), "expected the folder sub")
    safe(c)
    c.bridge.call("explorer-select", names=["sub"])
    c.command("explorer.copy")
    c.bridge.call("explorer-go", path=c.app.home.rstrip("/\\") + ("/sub" if c.system != "windows" else "\\sub"))
    time.sleep(1)
    c.command("explorer.paste", settle=2)
    s = c.state()
    c.expect(not any(i.startswith("sub") for i in items(c, s)), f"the folder was pasted into itself: {items(c, s)}")
    for d in s.get("dialogs", []):
        c.answer(d["responses"][0])

@test("E13", "New Folder and Rename")
def _(c):
    explorer_at_home(c, files=False)
    safe(c)
    c.command("explorer.new-folder", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected the New Folder dialog")
    ok = next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel")
    c.answer(ok, ["made-by-test"])
    c.until(lambda s: any(i.rstrip("/\\") == "made-by-test" for i in items(c, s)), "expected the new folder")
    c.bridge.call("explorer-select", names=["made-by-test"])
    c.command("explorer.rename", settle=1.2)
    # A Rename dialog (Mac, Linux), or the name edited in place in the list (Windows, as in File Explorer).
    s = c.until(lambda s: s.get("dialogs") or c.tab(s).get("explorer", {}).get("renaming"), "expected Rename to ask for the new name")
    if s.get("dialogs"):
        c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"), ["renamed-by-test"])
    else:
        c.bridge.call("explorer-rename", name="renamed-by-test")
    c.until(lambda s: any(i.rstrip("/\\") == "renamed-by-test" for i in items(c, s)), "expected the folder renamed")

@test("E14", "Find files")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s) and "sub" in names(c, s), "expected note.txt and sub in the list")
    c.probe("explorer.find")
    try:
        c.bridge.call("explorer-filter", text="NOTE")
    except Exception as error:
        if "unknown op" in str(error):
            c.unverified("the command is there; this platform's bridge doesn't type into the Find field yet")
        raise
    # Case is ignored, and only names containing the text stay.
    s = c.until(lambda s: "note.txt" in items(c, s) and "sub" not in names(c, s), "expected Find to keep note.txt and hide sub")
    c.expect(all("note" in i.lower() for i in items(c, s)), f"expected only names with 'note', saw {items(c, s)}")
    c.expect(c.tab(s)["explorer"].get("finding") is not False, "expected the Find field to be open")
    # Going to another folder closes Find; coming back shows everything again.
    sub = c.app.home.rstrip("/\\") + ("/sub" if c.system != "windows" else "\\sub")
    c.bridge.call("explorer-go", path=sub)
    c.until(lambda s: c.tab(s)["explorer"]["path"].rstrip("/\\").endswith("sub") and not c.tab(s)["explorer"].get("filter")
            and not c.tab(s)["explorer"].get("finding"), "expected going to another folder to close Find")
    c.bridge.call("explorer-go", path=c.app.home)
    c.until(lambda s: "sub" in names(c, s), "expected every item back in the first folder")

@test("E15", "Open in Text Editor, Open with Default App, Show in the file manager")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt")
    c.bridge.call("explorer-select", names=["note.txt"])
    c.probe("explorer.edit", "explorer.open-default", "explorer.reveal")

@test("E16", "A folder that can't be listed offers Open with Administrator Mode, which lists it as root")
def _(c):
    account = host_explorer(c)
    if c.bridge.call("explorer-go", path="/root") == "unsupported":
        c.unverified("this platform's test bridge can't drive the explorer yet")
    s = c.until(lambda s: c.tab(s)["explorer"].get("adminOffer"), "expected /root refused, with Open with Administrator Mode…",
                timeout=15)
    x, y, w, h = c.tab(s)["explorer"]["adminOffer"]
    c.bridge.call("pointer", x=x + w / 2, y=y + h / 2)
    s = c.until(lambda s: s.get("dialogs"), "expected the button to ask for the sudo password", timeout=10)
    dialog = s["dialogs"][0]
    c.answer(next(r for r in dialog["responses"] if r.lower() not in ("cancel", "not now")), [account["password"]],
             heading=dialog["heading"])
    c.until(lambda s: administrator(c, s) and c.tab(s)["explorer"].get("path", "").rstrip("/") == "/root"
            and not c.tab(s)["explorer"].get("adminOffer"), "expected /root listed in Administrator mode", timeout=20)

# ---------------------------------------------------------------- X, D, G, A

def host_folder(c, account, prefix):
    """A fresh folder in the test account's home on the host, made with New Folder, shown in the explorer."""
    home = f"/home/{account['user']}"
    c.bridge.call("explorer-go", path=home)
    c.until(lambda s: c.tab(s)["explorer"].get("path", "").rstrip("/") == home and not c.tab(s)["explorer"].get("loading"),
            "expected the account's home on the host", timeout=15)
    name = f"{prefix}-{int(time.time())}"
    c.command("explorer.new-folder", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected the New Folder dialog")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"), [name])
    c.until(lambda s: name in names(c, s), "expected the new folder on the host", timeout=10)
    c.bridge.call("explorer-go", path=f"{home}/{name}")
    c.until(lambda s: c.tab(s)["explorer"].get("path", "").rstrip("/") == f"{home}/{name}", "expected the new folder open", timeout=10)
    return home, name

def remove_host_folder(c, home, name):
    """Deletes a folder host_folder made (best effort: a failed clean-up doesn't fail the test)."""
    try:
        c.bridge.call("explorer-go", path=home)
        c.until(lambda s: name in names(c, s), "expected the folder", timeout=10)
        c.bridge.call("explorer-select", names=[name + "/", name])
        c.command("explorer.delete", settle=1.2)
        s = c.state()
        if s.get("dialogs"):
            c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"))
    except Exception:
        pass

def transfers_done(c, s, count):
    """At least `count` transfers in the strip, and every one finished."""
    items_ = c.tab(s)["explorer"].get("transfers") or []
    return len(items_) >= count and all(t["state"].startswith(("completed", "failed", "cancelled")) for t in items_)

def local_tree(c, root):
    """A file and a folder tree with a nested folder, in a fresh local folder; returns the paths to upload."""
    shutil.rmtree(root, ignore_errors=True)
    os.makedirs(os.path.join(root, "tree", "deep"))
    # newline="\n": the same bytes on every platform (Windows would write \r\n).
    with open(os.path.join(root, "one.txt"), "w", encoding="utf-8", newline="\n") as f: f.write("one\n")
    with open(os.path.join(root, "tree", "a.txt"), "w", encoding="utf-8", newline="\n") as f: f.write("alpha\n")
    with open(os.path.join(root, "tree", "deep", "b.txt"), "w", encoding="utf-8", newline="\n") as f: f.write("beta " * 4000)
    return [os.path.join(root, "one.txt"), os.path.join(root, "tree")]

def upload(c, paths):
    try:
        result = c.bridge.call("explorer-upload", timeout=45, paths=paths)
    except Exception as error:
        if "unknown op" in str(error):
            c.unverified("this platform's test bridge can't upload without the open dialog yet")
        raise
    if result == "unsupported":
        c.unverified("this platform's test bridge can't upload without the open dialog yet")

@test("X1", "Upload and download single files and folder trees")
def _(c):
    account = host_explorer(c)
    home, name = host_folder(c, account, "x1")
    try:
        source = os.path.join(c.app.home, "x1-source")
        upload(c, local_tree(c, source))
        c.until(lambda s: {"one.txt", "tree"} <= set(names(c, s)) and transfers_done(c, s, 1), "expected one.txt and tree on the host", timeout=30)
        failed = [t for t in c.tab()["explorer"]["transfers"] if not t["state"].startswith("completed")]
        c.expect(not failed, f"expected every upload to finish, saw {failed}")
        c.bridge.call("explorer-go", path=f"{home}/{name}/tree")
        c.until(lambda s: {"a.txt", "deep"} <= set(names(c, s)), "expected the tree's files and its nested folder on the host", timeout=10)
        # And back down again, into a fresh local folder.
        c.bridge.call("explorer-go", path=f"{home}/{name}")
        c.until(lambda s: {"one.txt", "tree"} <= set(names(c, s)), "expected the uploaded items", timeout=10)
        c.bridge.call("explorer-select", names=["one.txt", "tree/", "tree"])
        target = os.path.join(c.app.home, "x1-back")
        shutil.rmtree(target, ignore_errors=True); os.makedirs(target)
        c.bridge.call("explorer-download", into=target)
        def same():
            try:
                return (open(os.path.join(target, "one.txt"), "rb").read() == b"one\n"
                        and open(os.path.join(target, "tree", "a.txt"), "rb").read() == b"alpha\n"
                        and open(os.path.join(target, "tree", "deep", "b.txt"), encoding="utf-8").read() == "beta " * 4000)
            except OSError:
                return False
        c.until(lambda s: same(), "expected the file and the whole tree downloaded unchanged", timeout=30)
    finally:
        remove_host_folder(c, home, name)

@test("X2", "Progress strip lists each transfer and its outcome")
def _(c):
    account = host_explorer(c)
    home, name = host_folder(c, account, "x2")
    try:
        upload(c, local_tree(c, os.path.join(c.app.home, "x2-source"))[:1])
        s = c.until(lambda s: transfers_done(c, s, 1), "expected the upload in the transfer strip, finished", timeout=30)
        c.expect(any(t["name"] == "one.txt" and t["state"].startswith("completed") for t in c.tab(s)["explorer"]["transfers"]),
                 f"expected one.txt listed as completed, saw {c.tab(s)['explorer']['transfers']}")
    finally:
        remove_host_folder(c, home, name)

class SlowSource:
    """A named pipe the app reads as if it were a file, fed a little at a time from a thread, so a transfer or a copy
    of it runs for as long as the test wants. `finish()` writes the rest and closes it (the end of the file);
    `reader_gone` is set once the app closes its end."""
    STEP = 16 * 1024

    def __init__(self, path):
        import threading
        self.path, self.sent, self.reader_gone = path, bytearray(), threading.Event()
        self._finish, self._stop, self._held = threading.Event(), threading.Event(), threading.Event()
        if not os.path.exists(path):
            os.mkfifo(path)
        self.thread = threading.Thread(target=self._feed, daemon=True)
        self.thread.start()

    def _feed(self):
        try:
            with open(self.path, "wb", buffering=0) as pipe:  # waits here until the app opens the pipe
                while not self._stop.is_set():
                    if self._finish.is_set():
                        rest = bytes((i * 7) % 251 for i in range(100_000))
                        pipe.write(rest); self.sent += rest
                        return
                    if self._held.is_set():
                        time.sleep(0.05)
                        continue
                    chunk = bytes([len(self.sent) // self.STEP % 256]) * self.STEP
                    pipe.write(chunk); self.sent += chunk
                    time.sleep(0.25)
        except (BrokenPipeError, OSError):
            pass
        finally:
            self.reader_gone.set()

    def finish(self):
        self._finish.set()

    def hold(self, on=True):
        """Stops writing (the app waits for more, as on a stalled link) or, with False, starts again."""
        (self._held.set if on else self._held.clear)()

    def stop(self):
        """Ends the feeder whether or not the app ever opened the pipe."""
        self._stop.set()
        if self.thread.is_alive():
            try:  # a writer still waiting for a reader: open the read end once so its open returns
                fd = os.open(self.path, os.O_RDONLY | os.O_NONBLOCK); time.sleep(0.3); os.close(fd)
            except OSError:
                pass
        self.thread.join(5)


class WindowsPipeSource(SlowSource):
    """Windows' SlowSource: a named pipe (\\\\.\\pipe\\…\\NAME), opened by its path as a file. The app opens it more
    than once (its kind, then its contents): every open gets a pipe instance of its own, and the first that stays
    open past a moment is the reader. Several spare instances wait ahead, since those opens come microseconds apart
    and an open that finds none free fails as busy. An earlier source at the same path stops first, so a Retry reads
    this one."""
    live = {}
    SPARES = 6

    def __init__(self, name):
        import ctypes, threading
        from ctypes import wintypes
        self.k = ctypes.WinDLL("kernel32", use_last_error=True)
        self.k.CreateNamedPipeW.restype = self.k.CreateFileW.restype = wintypes.HANDLE
        self.ctypes, self.wintypes = ctypes, wintypes
        self.path = "\\\\.\\pipe\\herbs-parity\\" + name
        old = WindowsPipeSource.live.get(self.path)
        if old:
            old.stop()
        WindowsPipeSource.live[self.path] = self
        self.sent, self.reader_gone, self.reader = bytearray(), threading.Event(), None
        self._finish, self._stop, self._held = threading.Event(), threading.Event(), threading.Event()
        self.waiting, self.threads, self.lock = 0, [], threading.Lock()
        for _ in range(self.SPARES):
            self._listen()
        deadline = time.time() + 3
        while self.waiting < self.SPARES and time.time() < deadline:
            time.sleep(0.02)

    def _listen(self):
        import threading
        thread = threading.Thread(target=self._serve, daemon=True)
        self.threads.append(thread)
        thread.start()

    def _serve(self):
        k, w = self.k, self.wintypes
        pipe = k.CreateNamedPipeW(self.path, 3, 0, 255, 65536, 4096, 0, None)  # duplex, bytes, unlimited instances
        if pipe in (None, w.HANDLE(-1).value):
            return
        with self.lock:
            self.waiting += 1
        connected = k.ConnectNamedPipe(pipe, None) or self.ctypes.get_last_error() == 535
        with self.lock:
            self.waiting -= 1
        if self._stop.is_set() or not connected:
            k.CloseHandle(pipe); return
        self._listen()
        time.sleep(0.3)
        # Still open after a moment (a look at its kind closes at once): this open reads the contents.
        if not k.PeekNamedPipe(pipe, None, 0, None, None, None) or self.reader is not None:
            k.DisconnectNamedPipe(pipe); k.CloseHandle(pipe); return
        self.reader = pipe
        finished = False
        try:
            while not self._stop.is_set():
                if self._finish.is_set():
                    self._write(pipe, bytes((i * 7) % 251 for i in range(100_000)))
                    k.FlushFileBuffers(pipe)
                    finished = True
                    return
                if self._held.is_set():
                    time.sleep(0.05); continue
                self._write(pipe, bytes([len(self.sent) // self.STEP % 256]) * self.STEP)
                time.sleep(0.25)
        except OSError:
            pass
        finally:
            # Closing alone gives the reader its end of file; disconnecting first would give it an error instead.
            if not finished:
                k.DisconnectNamedPipe(pipe)
            k.CloseHandle(pipe)
            self.reader_gone.set()

    def _write(self, pipe, data):
        done = self.wintypes.DWORD()
        if not self.k.WriteFile(pipe, data, len(data), self.ctypes.byref(done), None) or done.value != len(data):
            raise OSError("the reader closed the pipe")
        self.sent += data

    def stop(self):
        self._stop.set()
        # A listener waiting for an open is let go by opening its instance once.
        for _ in range(self.waiting):
            handle = self.k.CreateFileW(self.path, 0x80000000, 0, None, 3, 0, None)
            if handle not in (None, self.wintypes.HANDLE(-1).value):
                self.k.CloseHandle(handle)
        for thread in self.threads:
            thread.join(5)
        if WindowsPipeSource.live.get(self.path) is self:
            del WindowsPipeSource.live[self.path]


def slow_source(c, path):
    """A SlowSource at `path` (a named pipe in that folder), or on Windows a pipe of the same name; upload its `.path`."""
    if c.system == "windows":
        return WindowsPipeSource(os.path.basename(path))
    return SlowSource(path)


class WindowsHeldFile:
    """Windows' slow source for a local copy: a file whose opening waits (a batch opportunistic lock, which makes
    another program's open wait until its holder lets go) until `finish()`. `sent` is the whole file."""

    def __init__(self, path):
        import ctypes
        from ctypes import wintypes
        self.sent = bytearray(bytes((i * 7) % 251 for i in range(300_000)))
        with open(path, "wb") as f:
            f.write(self.sent)
        self.k = ctypes.WinDLL("kernel32", use_last_error=True)
        self.k.CreateFileW.restype = wintypes.HANDLE
        # Shared for reading, writing and deleting, overlapped, so the lock's request waits in the background.
        self.handle = self.k.CreateFileW(path, 0x80000000, 7, None, 3, 0x40000000, None)
        class Overlapped(ctypes.Structure):
            _fields_ = [("internal", ctypes.c_void_p), ("high", ctypes.c_void_p), ("offset", wintypes.DWORD),
                        ("offset_high", wintypes.DWORD), ("event", wintypes.HANDLE)]
        self.overlapped = Overlapped()
        self.overlapped.event = self.k.CreateEventW(None, True, False, None)
        returned = wintypes.DWORD()
        granted = self.k.DeviceIoControl(self.handle, 0x00090008, None, 0, None, 0, ctypes.byref(returned), ctypes.byref(self.overlapped))
        if granted or ctypes.get_last_error() != 997:  # ERROR_IO_PENDING: the lock is held
            self.stop()
            raise OSError(f"Windows refused the opportunistic lock on {path} ({ctypes.get_last_error()})")

    def finish(self):
        self.stop()

    def stop(self):
        if self.handle:
            self.k.CloseHandle(self.handle)
            self.k.CloseHandle(self.overlapped.event)
            self.handle = None


def transfer(c, name, s=None):
    """The newest transfer of that name in the strip, or None."""
    return next((t for t in reversed(c.tab(s)["explorer"].get("transfers") or []) if t["name"] == name), None)


def click(c, rect):
    x, y, w, h = rect
    c.bridge.call("pointer", x=x + w / 2, y=y + h / 2)


def parts(c, s=None):
    return [n for n in names(c, s) if n.endswith(".herbsterminal-part")]


@test("X2", "Cancel, Retry and Clear Finished")
def _(c):
    account = host_explorer(c)
    home, name = host_folder(c, account, "x2c")
    local = os.path.join(c.app.home, "x2-slow")
    shutil.rmtree(local, ignore_errors=True); os.makedirs(local)
    fifo = os.path.join(local, "slow.bin")
    sources = []
    try:
        c.command("explorer.hidden", settle=0.8)
        c.until(lambda s: c.tab(s)["explorer"].get("hidden"), "expected hidden files shown, to see the partial copy")
        sources.append(slow_source(c, fifo))
        upload(c, [sources[-1].path])
        s = c.until(lambda s: (transfer(c, "slow.bin", s) or {}).get("state") == "running" and transfer(c, "slow.bin", s).get("button"),
                    "expected slow.bin running in the strip, with Cancel", timeout=20)
        c.until(lambda s: len(sources[0].sent) >= 4 * SlowSource.STEP, "expected the upload to be reading the source", timeout=10)
        c.command("explorer.reload", settle=1)
        c.until(lambda s: any(p.startswith(".slow.bin.") for p in parts(c, s)), "expected the partial copy on the host while it runs", timeout=10)
        # Cancel while the source has stalled: the strip says so at once, and once more arrives the upload stops
        # reading and removes its partial copy.
        sources[0].hold(); time.sleep(1)
        click(c, transfer(c, "slow.bin")["button"])
        c.until(lambda s: transfer(c, "slow.bin", s)["state"] == "cancelled", "expected Cancel to mark it cancelled at once", timeout=2)
        sources[0].hold(False)
        c.expect(sources[0].reader_gone.wait(10), "expected the upload to stop reading after Cancel")
        c.command("explorer.reload", settle=1)
        s = c.until(lambda s: not parts(c, s) and not c.tab(s)["explorer"].get("loading"), "expected no partial copy left after Cancel", timeout=10)
        c.expect("slow.bin" not in names(c, s), f"expected nothing named slow.bin after Cancel, saw {names(c, s)}")
        # Retry runs it again from the start; this time the source ends, and the file arrives whole.
        sources.append(slow_source(c, fifo))
        click(c, transfer(c, "slow.bin")["button"])
        c.until(lambda s: transfer(c, "slow.bin", s)["state"] == "running", "expected Retry to run it again", timeout=10)
        c.until(lambda s: len(sources[1].sent) >= 2 * SlowSource.STEP, "expected the retry to read the source", timeout=10)
        sources[1].finish()
        s = c.until(lambda s: transfer(c, "slow.bin", s)["state"] == "completed" and "slow.bin" in names(c, s) and not parts(c, s),
                    "expected the retried upload to finish, with no partial copy left", timeout=30)
        sent = bytes(sources[1].sent)
        back = os.path.join(c.app.home, "x2-back")
        shutil.rmtree(back, ignore_errors=True); os.makedirs(back)
        c.bridge.call("explorer-select", names=["slow.bin"])
        c.bridge.call("explorer-download", into=back)
        def arrived():
            try:
                return open(os.path.join(back, "slow.bin"), "rb").read() == sent
            except OSError:
                return False
        c.until(lambda s: arrived(), f"expected the retried upload to hold exactly the {len(sent)} bytes sent", timeout=30)
        # Clear Finished removes what's done and keeps what still runs.
        sources.append(slow_source(c, fifo))
        upload(c, [sources[-1].path])
        s = c.until(lambda s: [t["state"] for t in c.tab(s)["explorer"]["transfers"]].count("running") == 1, "expected a second upload running", timeout=20)
        # Only an upload that is reading can stop reading: on Windows "running" comes before the first read.
        c.until(lambda s: len(sources[2].sent) >= 2 * SlowSource.STEP, "expected the last upload to read the source", timeout=10)
        c.expect(len(c.tab(s)["explorer"]["transfers"]) >= 3, f"expected finished transfers to clear, saw {c.tab(s)['explorer']['transfers']}")
        click(c, c.tab(s)["explorer"]["clearFinished"])
        s = c.until(lambda s: [t["state"] for t in c.tab(s)["explorer"]["transfers"]] == ["running"],
                    "expected Clear Finished to leave only the running upload", timeout=5)
        click(c, transfer(c, "slow.bin", s)["button"])
        c.until(lambda s: transfer(c, "slow.bin", s)["state"] == "cancelled", "expected the last upload cancelled", timeout=2)
        c.expect(sources[2].reader_gone.wait(10), "expected the last upload to stop reading after Cancel")
    finally:
        for source in sources:
            source.stop()
        remove_host_folder(c, home, name)

@test("X7", "Name clashes get new names, never overwrites")
def _(c):
    account = host_explorer(c)
    home, name = host_folder(c, account, "x7")
    try:
        one = local_tree(c, os.path.join(c.app.home, "x7-source"))[0]
        upload(c, [one])
        c.until(lambda s: "one.txt" in names(c, s) and transfers_done(c, s, 1), "expected one.txt on the host", timeout=30)
        upload(c, [one])
        s = c.until(lambda s: len([n for n in names(c, s) if n.startswith("one")]) == 2 and transfers_done(c, s, 2),
                    "expected the second upload under a new name beside one.txt", timeout=30)
        c.expect("one.txt" in names(c, s), f"expected the first one.txt kept, saw {names(c, s)}")
    finally:
        remove_host_folder(c, home, name)

def typed_line(c, command, marker, timeout=15):
    """Runs a command in the tab's terminal that prints `marker` and then a value; returns what follows the marker."""
    pattern = re.compile(re.escape(marker) + r"\[(.*?)\]", re.S)
    before = len(pattern.findall(c.text()))
    c.type(command + c.app.enter, settle=0.3)
    s = c.until(lambda s: len(pattern.findall(c.text(s))) > before, f"expected {marker} in the terminal", timeout=timeout)
    return pattern.findall(c.text(s))[-1].replace("\n", "")


def read_offset(pid, path):
    """How far a process has read a file it has open, or None."""
    if sys.platform == "darwin":
        out = subprocess.run(["/usr/sbin/lsof", "-a", "-p", str(pid), "-o", "-Fo", path], capture_output=True, text=True).stdout
        found = re.search(r"^o(0t|0x)([0-9a-f]+)$", out, re.M)
        return int(found.group(2), 10 if found.group(1) == "0t" else 16) if found else None
    for fd in os.listdir(f"/proc/{pid}/fd"):
        try:
            if os.readlink(f"/proc/{pid}/fd/{fd}") == path:
                return int(re.search(r"pos:\s*(\d+)", open(f"/proc/{pid}/fdinfo/{fd}").read()).group(1))
        except OSError:
            pass
    return None


@test("X3", "Up to 16 requests in flight: with the host's SFTP server paused, the app has sent 16 chunks past what's written")
def _(c):
    c.only("mac", "linux", reason="the host's SFTP server is paused from the tab's own shell, which Windows' ssh can't share with the explorer")
    account = host_explorer(c)
    home, name = host_folder(c, account, "x3")
    big = os.path.realpath(os.path.join(c.app.home, "x3-big.bin"))
    with open(big, "wb") as f:
        f.truncate(800 * 1024 * 1024)
    folder = f"{home}/{name}"
    try:
        # Waits for the partial copy, lets it run for a moment, then pauses this connection's SFTP servers (and wakes
        # them in 25 s, before the app gives up on a silent request).
        c.type(f"P=$PPID; until ls -A {folder} | grep -q part; do sleep 0.02; done; sleep 0.4; pkill -STOP -P $P -x sftp-server; "
               f"(sleep 25; pkill -CONT -P $P -x sftp-server) >/dev/null 2>&1 & echo PAU''SED" + c.app.enter, settle=0.5)
        upload(c, [big])
        c.until(lambda s: "PAUSED" in c.text(s), "expected the host's SFTP server paused during the upload", timeout=30)
        time.sleep(2)
        written = int(typed_line(c, f"echo WRI''TTEN[$(stat -c %s {folder}/.x3-big.bin.*)]", "WRITTEN"))
        read = read_offset(c.app.process.pid, big)
        c.expect(read is not None, "the app doesn't have the file open: did the upload end before the pause?")
        c.expect(0 < written < 800 * 1024 * 1024, f"the upload wasn't halfway when it was paused ({written} bytes)")
        chunks = (read - written) / 32768
        c.notes.append(f"{read} bytes read, {written} written on the host: {chunks:g} chunks of 32 KiB on their way")
        # A chunk written but not yet answered when the server stopped is still one of the 16.
        c.expect(chunks <= 16, f"{chunks:g} requests were in flight, more than 16")
        c.expect(chunks >= 14, f"only {chunks:g} requests were in flight")
        time.sleep(1)
        c.expect(read_offset(c.app.process.pid, big) == read, "the app kept reading ahead of a server that had stopped answering")
    finally:
        c.type("pkill -CONT -P $PPID -x sftp-server" + c.app.enter, settle=1)
        t = transfer(c, "x3-big.bin")
        if t and t.get("state") == "running" and t.get("button"):
            click(c, t["button"])
            time.sleep(2)
        os.remove(big)
        remove_host_folder(c, home, name)


@test("X6", "Staged uploads: a temporary name of its own until it's whole, then renamed, never over another file")
def _(c):
    account = host_explorer(c)
    home, name = host_folder(c, account, "x6")
    folder = f"{home}/{name}"
    local = os.path.join(c.app.home, "x6-slow")
    shutil.rmtree(local, ignore_errors=True); os.makedirs(local)
    fifo = os.path.join(local, "staged.bin")
    sources = []
    part = re.compile(r"\.staged\.bin\.[0-9a-f]{8}\.herbsterminal-part")
    def on_host():
        return typed_line(c, f"echo HO''ST[$(ls -A {folder} | tr '\\n' ,)]", "HOST").strip(",").split(",")
    def start():
        sources.append(slow_source(c, fifo))
        upload(c, [sources[-1].path])
        c.until(lambda s: len(sources[-1].sent) >= 3 * SlowSource.STEP, "expected the upload to be reading the source", timeout=20)
    try:
        start()
        first = on_host()
        c.expect(len(first) == 1 and part.fullmatch(first[0]), f"expected only the temporary copy on the host while it runs, saw {first}")
        sources[0].finish()
        c.until(lambda s: (transfer(c, "staged.bin", s) or {}).get("state") == "completed", "expected the upload to finish", timeout=30)
        c.expect(on_host() == ["staged.bin"], f"expected only staged.bin once it's whole, saw {on_host()}")
        size = int(typed_line(c, f"echo SI''ZE[$(stat -c %s {folder}/staged.bin)]", "SIZE"))
        c.expect(size == len(sources[0].sent), f"expected {len(sources[0].sent)} bytes on the host, saw {size}")
        # Someone else makes a file of the same name while the next upload runs: it isn't overwritten.
        c.type(f"rm {folder}/staged.bin" + c.app.enter, settle=1)
        start()
        again = on_host()
        c.expect(len(again) == 1 and part.fullmatch(again[0]) and again != first, f"expected a new temporary name, saw {again} after {first}")
        c.type(f"echo theirs > {folder}/staged.bin" + c.app.enter, settle=1)
        sources[1].finish()
        s = c.until(lambda s: (transfer(c, "staged.bin", s) or {}).get("state") not in ("running", "waiting"), "expected the upload to end", timeout=30)
        c.notes.append(f"renaming onto a file made meanwhile: {transfer(c, 'staged.bin', s)}")
        c.expect(typed_line(c, f"echo TH''EIRS[$(cat {folder}/staged.bin)]", "THEIRS") == "theirs", "the upload overwrote a file made while it ran")
        c.expect(transfer(c, "staged.bin", s)["state"] != "completed", "the upload says it completed, though its name was taken")
        left = on_host()
        c.expect(left == ["staged.bin"], f"expected no temporary copy left behind, saw {left}")
    finally:
        for source in sources:
            source.stop()
        remove_host_folder(c, home, name)


@test("X4", "A silent server ends the request after 30 s; Reload works again")
def _(c):
    c.only("mac", "linux", reason="the host's SFTP servers are paused from the tab's own shell, which Windows' ssh can't share with the explorer")
    account = host_explorer(c)
    home = f"/home/{account['user']}"
    c.bridge.call("explorer-go", path=home)
    c.until(lambda s: c.tab(s)["explorer"].get("path", "").rstrip("/") == home and not c.tab(s)["explorer"].get("loading"),
            "expected the account's home on the host", timeout=15)
    # The explorer shares the shell's connection, so its SFTP servers are children of the same sshd process as the
    # shell. Pause only those (the connection stays up, so the keepalive doesn't end it) and wake them in 50 s.
    c.run("P=$PPID; pkill -STOP -P $P -x sftp-server && echo pa''used; "
          "nohup setsid sh -c \"sleep 50; pkill -CONT -P $P -x sftp-server\" >/dev/null 2>&1 &", settle=1.5)
    try:
        c.until(lambda s: "paused" in c.text(s), "expected the host's SFTP servers paused (pkill found none)", timeout=10)
        started = time.time()
        c.bridge.call("explorer-go", path="/etc")
        s = c.until(lambda s: c.tab(s)["explorer"].get("status") and not c.tab(s)["explorer"].get("loading"),
                    "expected the silent request to end with an error", timeout=45)
        waited = time.time() - started
        c.expect(25 <= waited <= 40, f"expected the request to end after about 30 s, it took {waited:.0f} s")
        status = c.tab(s)["explorer"]["status"]
        c.notes.append(f"after {waited:.0f} s the explorer said: {status}")
        # Reload asks on a fresh channel (a new SFTP server, not paused), while the old one is still asleep.
        c.command("explorer.reload", settle=1)
        c.until(lambda s: c.tab(s)["explorer"].get("path", "").rstrip("/") == "/etc" and "passwd" in names(c, s)
                and not c.tab(s)["explorer"].get("status"), "expected Reload to list /etc", timeout=20)
        c.expect(time.time() - started < 50, "expected Reload to work before the paused server woke")
    finally:
        c.run("pkill -CONT -P $PPID -x sftp-server", settle=0.5)

@test("X5", "Local copies in the background")
def _(c):
    explorer_at_home(c)
    folder = os.path.join(c.app.home, "x5")
    shutil.rmtree(folder, ignore_errors=True); shutil.rmtree(folder + " copy", ignore_errors=True)
    os.makedirs(folder)
    with open(os.path.join(folder, "small.txt"), "w", encoding="utf-8") as f:
        f.write("small\n")
    stream = os.path.join(folder, "stream.bin")
    source = WindowsHeldFile(stream) if c.system == "windows" else SlowSource(stream)
    try:
        c.command("explorer.reload", settle=1)
        c.until(lambda s: "x5" in names(c, s), "expected the x5 folder in the list")
        c.bridge.call("explorer-select", names=["x5/", "x5"])
        c.command("explorer.copy", settle=0.6)
        c.command("explorer.paste", settle=0.5)
        c.until(lambda s: "Copying" in (c.tab(s)["explorer"].get("status") or ""), "expected the note Copying… while it runs", timeout=10)
        # While the copy runs, the window keeps answering and the terminal keeps working.
        slowest = 0.0
        for _ in range(8):
            began = time.time(); s = c.state(); slowest = max(slowest, time.time() - began)
            c.expect("Copying" in (c.tab(s)["explorer"].get("status") or ""), "expected the copy still running")
            time.sleep(0.25)
        c.expect(slowest < 1.0, f"expected the window to answer at once during the copy, the slowest took {slowest:.1f} s")
        word = c.say("background" + str(int(time.time()) % 1000))
        c.until(lambda s: word in c.text(s), "expected the terminal to run a command during the copy", timeout=5)
        c.expect("Copying" in (c.tab(c.state())["explorer"].get("status") or ""), "expected the copy still running after the command")
        source.finish()
        c.until(lambda s: "Copying" not in (c.tab(s)["explorer"].get("status") or "") and "x5 copy" in names(c, s),
                "expected the copy to finish as x5 copy", timeout=30)
        copied = os.path.join(folder + " copy", "stream.bin")
        c.until(lambda s: os.path.isfile(copied) and open(copied, "rb").read() == bytes(source.sent),
                f"expected x5 copy/stream.bin to hold the {len(source.sent)} bytes read", timeout=10)
        c.expect(open(os.path.join(folder + " copy", "small.txt"), encoding="utf-8").read() == "small\n", "expected small.txt copied too")
    finally:
        source.stop()

@test("D1", "Text files open as a tab")
def _(c):
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt")
    c.bridge.call("explorer-select", names=["note.txt"])
    c.command("explorer.edit", settle=2)
    c.until(lambda s: c.tab(s)["kind"] == "editor" and "hello" in c.tab(s)["editor"]["text"], "expected note.txt in an editor tab")

@test("D2", "New File opens in the editor")
def _(c):
    explorer_at_home(c, files=False)
    safe(c)
    c.command("explorer.new-file", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected the New File dialog")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"), ["fresh.txt"])
    c.until(lambda s: c.tab(s)["kind"] == "editor", "expected the new file in the editor")

def editor(c, action=None, text=""):
    """The editor tab's state, after running an action on it (type, undo, find, save, wrap, start)."""
    if action is None:
        return c.tab().get("editor", {})
    try:
        return c.bridge.call("editor", action=action, text=text)
    except Exception as error:
        if "unknown op" in str(error):
            c.unverified("the bridge can't type into the editor or read its status yet")
        raise

def open_in_editor(c, name, data):
    """Writes a file in the scene's folder and opens it in the text editor from the explorer."""
    with open(os.path.join(c.app.home, name), "wb") as f:
        f.write(data)
    explorer_at_home(c, files=False)
    c.until(lambda s: name in items(c, s), f"expected {name} in the list")
    c.bridge.call("explorer-select", names=[name])
    c.command("explorer.edit", settle=1.5)
    c.until(lambda s: c.tab(s).get("kind") == "editor", f"expected {name} in the editor")
    editor(c, "start")
    return c.until(lambda s: c.tab(s).get("editor", {}).get("loaded", True) and c.tab(s)["editor"].get("text") is not None,
                   "expected the file loaded")["windows"][0]

def file_bytes(c, name):
    with open(os.path.join(c.app.home, name), "rb") as f:
        return f.read()

STATUS = re.compile(r"Line (\d+), Column (\d+) · (\d+) lines? · (.+) · (LF|CRLF)$")

def status_of(c, s=None):
    found = STATUS.match(c.tab(s).get("editor", {}).get("status", ""))
    return found.groups() if found else None

@test("D3", "Text editor: monospaced font, undo, Find")
def _(c):
    open_in_editor(c, "notes.txt", b"alpha\nbeta\ngamma\n")
    c.expect(editor(c).get("monospaced") is True, "expected a monospaced font")
    editor(c, "type", "XYZ")
    c.until(lambda s: c.tab(s)["editor"]["text"].startswith("XYZalpha"), "expected the typed text at the start")
    editor(c, "undo")
    c.until(lambda s: c.tab(s)["editor"]["text"] == "alpha\nbeta\ngamma\n", "expected Undo to take the typing back")
    editor(c, "find", "BETA")
    c.until(lambda s: c.tab(s)["editor"].get("finding"), "expected the find bar")
    c.until(lambda s: c.tab(s)["editor"].get("selection", "").lower() == "beta", "expected Find to select the match, ignoring case")

@test("D4", "Text editor: Wrap Lines")
def _(c):
    open_in_editor(c, "wide.txt", b"x" * 400 + b"\n")
    before = editor(c).get("wrap")
    editor(c, "wrap")
    c.until(lambda s: c.tab(s)["editor"].get("wrap") == (not before), "expected Wrap Lines to switch")
    editor(c, "wrap")
    c.until(lambda s: c.tab(s)["editor"].get("wrap") == before, "expected Wrap Lines to switch back")

@test("D5", "Text editor: status line")
def _(c):
    open_in_editor(c, "lines.txt", b"one\ntwo\nthree")
    s = c.until(lambda s: status_of(c, s), "expected a status line with line, column, line count, encoding and endings")
    line, column, count, encoding, endings = status_of(c, s)
    c.expect((line, column, count, endings) == ("1", "1", "3", "LF"), f"expected Line 1, Column 1, 3 lines, LF; saw {c.tab(s)['editor']['status']!r}")
    c.expect("UTF-8" in encoding, f"expected UTF-8, saw {encoding!r}")
    editor(c, "type", "ab")
    c.until(lambda s: (status_of(c, s) or ())[:2] == ("1", "3"), "expected the column to follow the caret")

@test("D5", "Text editor: CRLF line endings shown")
def _(c):
    open_in_editor(c, "crlf.txt", b"one\r\ntwo\r\n")
    c.until(lambda s: (status_of(c, s) or ("",) * 5)[4] == "CRLF", "expected CRLF in the status line")

@test("D6", "Text editor: Save, and the dot on the tab while unsaved")
def _(c):
    open_in_editor(c, "save.txt", b"hello\n")
    editor(c, "type", "x")
    s = c.until(lambda s: c.tab(s)["editor"].get("edited"), "expected the editor to show unsaved changes")
    c.expect("•" in c.tab(s)["name"], f"expected a dot on the tab, saw {c.tab(s)['name']!r}")
    editor(c, "save")
    s = c.until(lambda s: not c.tab(s)["editor"].get("edited"), "expected Save to clear the unsaved mark")
    c.expect("•" not in c.tab(s)["name"], f"expected the dot gone, saw {c.tab(s)['name']!r}")
    c.expect(file_bytes(c, "save.txt") == b"xhello\n", f"expected the file saved, it holds {file_bytes(c, 'save.txt')!r}")

@test("D7", "Text editor: closing with unsaved changes asks first")
def _(c):
    open_in_editor(c, "close.txt", b"hello\n")
    editor(c, "type", "x")
    c.until(lambda s: c.tab(s)["editor"].get("edited"), "expected unsaved changes")
    c.command("close-tab", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected a question before the changes are lost")
    responses = s["dialogs"][0]["responses"]
    # Button titles, or their ids where the bridge reports those (Linux: discard, cancel, save).
    c.expect(any("don" in r.lower() or r.lower() == "discard" for r in responses) and any(r.lower() == "cancel" for r in responses),
             f"expected Don't Save and Cancel, saw {responses}")
    c.answer(next(r for r in responses if r.lower() == "cancel"))
    c.until(lambda s: c.tab(s).get("kind") == "editor" and c.tab(s)["editor"].get("edited"), "expected Cancel to keep the tab and its changes")
    c.expect(file_bytes(c, "close.txt") == b"hello\n", "expected the file untouched")

@test("D8", "Text editor: a file changed elsewhere asks before it's replaced")
def _(c):
    open_in_editor(c, "changed.txt", b"mine\n")
    time.sleep(1.1)
    with open(os.path.join(c.app.home, "changed.txt"), "wb") as f:
        f.write(b"theirs\n")
    later = time.time() + 5
    os.utime(os.path.join(c.app.home, "changed.txt"), (later, later))
    editor(c, "type", "x")
    editor(c, "save")
    s = c.until(lambda s: s.get("dialogs"), "expected a question about the file changed since it was opened")
    c.expect("changed" in s["dialogs"][0]["heading"].lower(), f"expected the question to say the file changed, saw {s['dialogs'][0]['heading']!r}")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() == "cancel"))
    time.sleep(1)
    c.expect(file_bytes(c, "changed.txt") == b"theirs\n", "expected Cancel to leave the other change in place")

@test("D9", "Text editor: keeps UTF-16 and CRLF")
def _(c):
    original = "\ufeffeins\r\nzwei\r\n".encode("utf-16-le")
    open_in_editor(c, "wide16.txt", original)
    editor(c, "type", "x")
    editor(c, "save")
    c.until(lambda s: not c.tab(s)["editor"].get("edited"), "expected the save to finish")
    saved = file_bytes(c, "wide16.txt")
    c.expect(saved == "\ufeffxeins\r\nzwei\r\n".encode("utf-16-le"), f"expected UTF-16 with its BOM and CRLF kept, saw {saved[:40]!r}")

@test("D9", "Text editor: keeps Latin-1 and the file's permissions")
def _(c):
    open_in_editor(c, "latin.txt", b"caf\xe9\n")
    path = os.path.join(c.app.home, "latin.txt")
    if c.system == "windows":
        # Windows keeps permissions in the file's access list: give it one of its own (only this account, nothing
        # inherited), which the save must keep.
        icacls = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "icacls.exe")
        me = subprocess.run(["whoami"], capture_output=True, text=True).stdout.strip()
        subprocess.run([icacls, path, "/inheritance:r", "/grant:r", f"{me}:F"], capture_output=True)
        access = lambda: subprocess.run([icacls, path], capture_output=True, text=True, errors="replace").stdout.replace(path, "").split()
        before = access()
    else:
        os.chmod(path, 0o640)
    editor(c, "type", "x")
    editor(c, "save")
    c.until(lambda s: not c.tab(s)["editor"].get("edited"), "expected the save to finish")
    c.expect(file_bytes(c, "latin.txt") == b"xcaf\xe9\n", f"expected Latin-1 kept, saw {file_bytes(c, 'latin.txt')!r}")
    if c.system == "windows":
        c.expect(access() == before, f"expected the access list kept, saw {access()} (was {before})")
    else:
        c.expect(os.stat(path).st_mode & 0o777 == 0o640, f"expected the permissions kept, saw {oct(os.stat(path).st_mode & 0o777)}")

def refused(c, name, data, words):
    with open(os.path.join(c.app.home, name), "wb") as f:
        f.write(data)
    explorer_at_home(c, files=False)
    c.until(lambda s: name in items(c, s), f"expected {name} in the list")
    c.bridge.call("explorer-select", names=[name])
    try:
        c.command("explorer.edit", settle=2)
    except Outcome:
        raise
    s = c.until(lambda s: s.get("dialogs"), f"expected a message that {name} can't be edited", timeout=15)
    dialog = s["dialogs"][0]
    seen = (dialog.get("heading", "") + " " + dialog.get("text", "")).lower()
    c.answer(dialog["responses"][0])
    c.until(lambda s: c.tab(s).get("kind") != "editor", "expected no editor tab left open")
    return seen

@test("D10", "Text editor: refuses files over 20 MB")
def _(c):
    refused(c, "huge.txt", b"a" * (21 * 1024 * 1024), ("mb",))

@test("D10", "Text editor: refuses binary files")
def _(c):
    refused(c, "blob.txt", bytes(range(256)) * 64, ("text",))
def info(c, **request):
    """The newest Get Info window's state, after editing it as given (octal, toggle, owner, group, recursive, action)."""
    try:
        return c.bridge.call("info", **request)
    except Exception as error:
        if "unknown op" in str(error):
            c.unverified("the Get Info window isn't driven by the bridge yet")
        raise

def symbolic(mode):
    """`ls -l`'s rwx text for a mode, with s/S and t/T."""
    out = ""
    for shift, special, letter in ((6, 0o4000, "s"), (3, 0o2000, "s"), (0, 0o1000, "t")):
        r, w, x = (mode >> shift) & 4, (mode >> shift) & 2, (mode >> shift) & 1
        out += ("r" if r else "-") + ("w" if w else "-")
        out += (letter if x else letter.upper()) if mode & special else ("x" if x else "-")
    return out

def info_on(c, selection):
    """Selects items and opens Get Info on them; waits until it has loaded."""
    c.bridge.call("explorer-select", names=selection + [n + "/" for n in selection])
    c.command("explorer.info", settle=1.5)
    return c.until(lambda s: (lambda i: i.get("open") and not i.get("busy") and i.get("names"))(info(c)), "expected Get Info to show the items",
                   timeout=15) and info(c)

def host_items(c):
    """The test host's explorer in a fresh folder holding one.txt and the folder tree (a.txt and deep/ inside)."""
    account = host_explorer(c)
    home, name = host_folder(c, account, "g")
    upload(c, local_tree(c, os.path.join(c.app.home, "g-source")))
    c.until(lambda s: {"one.txt", "tree"} <= set(names(c, s)) and transfers_done(c, s, 1), "expected the items on the host", timeout=30)
    return account, home, name

@test("G1", "Get Info: name, location, kind, size, modified, permissions")
def _(c):
    account, home, name = host_items(c)
    try:
        i = info_on(c, ["one.txt"])
        c.expect(i["names"] == ["one.txt"] and i["location"].rstrip("/").endswith(name), f"expected one.txt in {name}, saw {i['names']} in {i['location']!r}")
        c.expect(i.get("size") == 4 and i.get("modified"), f"expected its size (4 bytes) and date, saw size {i.get('size')}")
        c.expect(i["symbolic"] == symbolic(int(i["octal"], 8)), f"expected the rwx text to match the octal {i['octal']}, saw {i['symbolic']!r}")
        info(c, action="close")
        i = info_on(c, ["one.txt", "tree"])
        c.expect(sorted(i["names"]) == ["one.txt", "tree"] and i["folders"] == ["tree"], f"expected both items, saw {i['names']}")
        info(c, action="close")
    finally:
        remove_host_folder(c, home, name)

@test("G2", "Get Info: permission checkboxes, special bits and the octal field in step")
def _(c):
    account, home, name = host_items(c)
    try:
        info_on(c, ["one.txt"])
        i = info(c, octal="640")
        c.until(lambda s: info(c)["symbolic"] == "rw-r-----", "expected 640 to show as rw-r-----")
        i = info(c, toggle=[0o001])
        c.until(lambda s: info(c)["octal"].lstrip("0") == "641" and info(c)["symbolic"] == "rw-r----x", "expected others' execute to make it 641")
        info(c, toggle=[0o4000])
        c.until(lambda s: info(c)["octal"] == "4641" and info(c)["symbolic"] == "rwSr----x", "expected set-UID to make it 4641 (rwS…)")
        info(c, octal="640", action="apply")
        c.until(lambda s: not info(c).get("busy") and not info(c).get("changed"), "expected Apply to finish", timeout=15)
        info(c, action="close")
        c.until(lambda s: info_on(c, ["one.txt"])["octal"].lstrip("0") == "640", "expected 640 kept on the host after Apply", timeout=20)
        info(c, action="close")
    finally:
        remove_host_folder(c, home, name)

@test("G3", "Get Info: owner and group looked up on the host")
def _(c):
    account, home, name = host_items(c)
    try:
        i = info_on(c, ["one.txt"])
        c.expect(i["owner"] == account["user"], f"expected the owner by name, {account['user']}, saw {i['owner']!r}")
        c.expect(i["group"] != "", "expected a group")
        info(c, owner="no-such-user-herbs", action="apply")
        c.until(lambda s: not info(c).get("busy") and info(c).get("message", info(c).get("error", "")), "expected an unknown owner to be refused with a message", timeout=15)
        info(c, action="revert")
        c.until(lambda s: info(c)["owner"] == account["user"] and not info(c).get("busy"), "expected the owner unchanged", timeout=15)
        info(c, action="close")
    finally:
        remove_host_folder(c, home, name)

@test("G5", "Get Info: Revert, and Apply to enclosed items")
def _(c):
    account, home, name = host_items(c)
    try:
        i = info_on(c, ["one.txt"])
        original = i["octal"]
        c.expect(not i["hasFolders"], "expected no Apply to enclosed items for a file")
        info(c, octal="600")
        c.until(lambda s: info(c).get("changed"), "expected the edit to count as a change")
        info(c, action="revert")
        c.until(lambda s: info(c)["octal"] == original and not info(c).get("changed"), "expected Revert to bring back the values on the host", timeout=15)
        info(c, action="close")
        i = info_on(c, ["tree"])
        c.expect(i["hasFolders"], "expected Apply to enclosed items for a folder")
        info(c, octal="700", recursive=True, action="apply")
        # With Apply to enclosed items ticked there is always something to apply, so wait for the message instead.
        c.until(lambda s: (lambda i: not i.get("busy") and "applied" in (i.get("message", "") + i.get("notice", "")).lower())(info(c)),
                "expected Apply to finish with “Changes applied.”", timeout=20)
        info(c, action="close")
        c.bridge.call("explorer-go", path=f"{home}/{name}/tree")
        c.until(lambda s: "a.txt" in names(c, s), "expected the tree's files", timeout=10)
        c.until(lambda s: info_on(c, ["a.txt"])["octal"].lstrip("0") == "700", "expected the file inside changed to 700 too", timeout=20)
        info(c, action="close")
    finally:
        remove_host_folder(c, home, name)

@test("G6", "Get Info on this computer")
def _(c):
    c.only("mac", "linux", reason="on Windows, this PC's items open Windows' own Properties")
    explorer_at_home(c)
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt")
    i = info_on(c, ["note.txt"])
    c.expect(i["names"] == ["note.txt"] and i["size"] == 6, f"expected note.txt (6 bytes), saw {i['names']} size {i.get('size')}")
    info(c, octal="600", action="apply")
    c.until(lambda s: not info(c).get("busy") and not info(c).get("changed"), "expected Apply to finish", timeout=10)
    mode = os.stat(os.path.join(c.app.home, "note.txt")).st_mode & 0o777
    c.expect(mode == 0o600, f"expected the file's mode 600 on disk, saw {oct(mode)}")
    info(c, action="close")

@test("G4", "Get Info's Hidden and Locked set the file's own flags, and take them off again")
def _(c):
    c.only("mac", reason="Mac only")
    import stat
    explorer_at_home(c)
    path = os.path.join(c.app.home, "note.txt")
    c.until(lambda s: "note.txt" in items(c, s), "expected note.txt")
    def flags():
        return bool(os.stat(path).st_flags & stat.UF_HIDDEN), bool(os.stat(path).st_flags & stat.UF_IMMUTABLE)
    def apply(wanted, **change):
        info(c, action="apply", **change)
        c.until(lambda s: flags() == wanted and not info(c).get("busy"), f"expected hidden and locked {wanted} on disk, saw {flags()}", timeout=10)
        c.notes.append(subprocess.run(["ls", "-lO", path], capture_output=True, text=True).stdout.strip())
    try:
        i = info_on(c, ["note.txt"])
        c.expect(i["hidden"] is False and i["locked"] is False and flags() == (False, False), f"expected neither at first, saw {i} {flags()}")
        apply((False, True), locked=True)
        try:
            open(path, "a").close()
            raise Outcome("broken", "a locked file can still be written")
        except PermissionError:
            pass
        info(c, action="close")
        c.expect(info_on(c, ["note.txt"])["locked"] is True, "Get Info doesn't show Locked when opened again")
        apply((False, False), locked=False)
        apply((True, False), hidden=True)
        info(c, action="close")
        c.command("explorer.reload", settle=1)
        c.until(lambda s: "note.txt" not in items(c, s), "expected the hidden file out of the list")
        c.command("explorer.hidden", settle=1)
        c.until(lambda s: "note.txt" in items(c, s), "expected Show Hidden Files to list it")
        c.expect(info_on(c, ["note.txt"])["hidden"] is True, "Get Info doesn't show Hidden when opened again")
        apply((False, False), hidden=False)
        info(c, action="close")
        c.command("explorer.hidden", settle=1)
        c.until(lambda s: "note.txt" in items(c, s), "expected it listed again once it isn't hidden")
    finally:
        if os.path.exists(path):
            os.chflags(path, 0)

def host_explorer(c):
    """Connects to the test host and shows its files in the explorer."""
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("toggle-explorer", settle=2)
    c.until(lambda s: c.tab(s).get("explorer", {}).get("remote"), "expected the host's files", timeout=15)
    return account


def administrator(c, s=None):
    return c.tab(s).get("explorer", {}).get("administrator")


def enter_administrator(c, account, password):
    """Presses the lock button and answers the sudo password question."""
    c.command("explorer.administrator", settle=1.5)
    s = c.until(lambda s: s.get("dialogs"), "expected the sudo password question", timeout=10)
    dialog = s["dialogs"][0]
    ok = next(r for r in dialog["responses"] if r.lower() not in ("cancel", "not now"))
    c.answer(ok, [password], heading=dialog["heading"])


@test("A1", "The lock button starts Administrator mode on the connected host, after the sudo password")
def _(c):
    account = host_explorer(c)
    enter_administrator(c, account, account["password"])
    c.until(lambda s: administrator(c, s), "expected Administrator mode", timeout=15)

@test("A2", "In Administrator mode the explorer works as root")
def _(c):
    account = host_explorer(c)
    enter_administrator(c, account, account["password"])
    c.until(lambda s: administrator(c, s), "expected Administrator mode", timeout=15)
    if c.bridge.call("explorer-go", path="/root") == "unsupported":
        c.unverified("this platform's test bridge can't drive the explorer yet")
    # /root can be listed only as root; a fresh account's folder there holds at least its dotfiles.
    c.until(lambda s: c.tab(s)["explorer"].get("path", "").rstrip("/") == "/root" and c.tab(s)["explorer"].get("items") is not None,
            "expected to list /root as root", timeout=10)
    s = c.state()
    c.expect(not s.get("dialogs") or not any("permission" in d["heading"].lower() for d in s["dialogs"]), "listing /root was refused")

@test("A3", "A wrong sudo password doesn't start Administrator mode")
def _(c):
    account = host_explorer(c)
    enter_administrator(c, account, "wrong-" + str(int(time.time())))
    time.sleep(4)
    c.expect(not administrator(c), "Administrator mode started with a wrong password")

@test("A5", "Leaving Administrator mode")
def _(c):
    account = host_explorer(c)
    enter_administrator(c, account, account["password"])
    c.until(lambda s: administrator(c, s), "expected Administrator mode", timeout=15)
    c.command("explorer.administrator", settle=1.5)
    c.until(lambda s: not administrator(c, s), "expected Administrator mode to end", timeout=10)

@test("A4", "Deleting as root: only folders nobody else can write to, in scratch folders made for the test")
def _(c):
    account = host_explorer(c)
    home = f"/home/{account['user']}"
    name = f"a4-{int(time.time())}"
    base = f"{home}/{name}"
    def as_root(script, marker):
        """Runs a script with sudo in the tab's own session; its password goes in at sudo's prompt."""
        c.type(f"clear; sudo -k; sudo sh -c '{script}' && echo {marker[:2]}''{marker[2:]}" + c.app.enter, settle=1.5)
        c.until(lambda s: "password" in c.text(s).lower().split("sudo -k")[-1], "expected sudo to ask for the password", timeout=10)
        c.type(account["password"] + c.app.enter, settle=0.5)
        c.until(lambda s: marker in c.text(s), f"expected {marker}", timeout=15)
    as_root(f"umask 022; mkdir {base} {base}/safe {base}/safe/inner {base}/loose {base}/grouped {base}/deep {base}/deep/open {base}/keep; "
            f"for d in safe safe/inner loose grouped deep/open keep; do echo x > {base}/$d/file.txt; done; mkdir {base}/theirs; echo x > {base}/theirs/file.txt; "
            f"ln -s {base}/keep {base}/safe/link; chmod 777 {base}/loose {base}/deep/open; chgrp {account['user']} {base}/grouped; chmod 775 {base}/grouped; "
            f"chown {account['user']} {base}/theirs", "MADEA4")
    try:
        enter_administrator(c, account, account["password"])
        c.until(lambda s: administrator(c, s), "expected Administrator mode", timeout=15)
        def there(path):
            return typed_line(c, f"echo TH''ERE[$(ls -A {base}/{path} 2>/dev/null | tr '\\n' ,)]", "THERE").strip(",")
        def delete(folder, item):
            c.bridge.call("explorer-go", path=folder)
            c.until(lambda s: c.tab(s)["explorer"].get("path", "").rstrip("/") == folder and item in names(c, s), f"expected {item} in {folder}", timeout=15)
            c.bridge.call("explorer-select", names=[item, item + "/"])
            c.command("explorer.delete", settle=1.2)
            s = c.until(lambda s: s.get("dialogs"), "expected Delete to ask first")
            c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"))
        delete(base, "safe")
        c.until(lambda s: "safe" not in names(c, s), "expected root's own folder deleted", timeout=15)
        kept = there("keep")
        c.expect(kept == "file.txt", f"the folder a link inside the deleted one points to holds {kept!r}, not file.txt")
        def refused(folder, item, inside):
            delete(folder, item)
            said = lambda s: [d["heading"] + " " + d.get("text", "") for d in s.get("dialogs", [])] + [c.tab(s)["explorer"].get("status") or ""]
            s = c.until(lambda s: any("wasn't deleted as root" in t for t in said(s)), f"expected deleting {item} as root refused with the reason", timeout=15)
            c.notes.append(next(t for t in said(s) if "wasn't deleted as root" in t)[:200])
            if s.get("dialogs"):
                c.answer(s["dialogs"][-1]["responses"][0])
            c.expect(there(inside) == "file.txt", f"deleting {item} was refused, but what's in it is gone: {there(inside)!r}")
        refused(base, "loose", "loose")                  # anyone may write to it
        refused(base, "theirs", "theirs")                # another account's
        refused(base, "grouped", "grouped")              # another group may write to it
        refused(base, "deep", "deep/open")               # root's, with a folder inside that anyone may write to
        refused(home, name, "keep")                      # the folder holding it is another account's
    finally:
        c.command("explorer.administrator", settle=1.5)
        as_root(f"case {base} in /home/*/a4-[0-9]*) rm -rf {base};; esac", "GONEA4")

# ---------------------------------------------------------------- L: Saved logins

def vault_rows(c, query, *values):
    """Reads the test copy's saved-logins database, as any program of this account could."""
    import contextlib, sqlite3
    path = os.path.join(c.app.data_folder(), "logins.sqlite3")
    with contextlib.closing(sqlite3.connect(path)) as db:
        return db.execute(query, values).fetchall()


def vault_meta(c):
    return {key: bytes(value, "utf-8") if isinstance(value, str) else bytes(value) for key, value in vault_rows(c, "SELECT key, value FROM meta")}


def on_disk(c, secret):
    """Whether a secret can be read in any file of the test copy's data folder."""
    folder = c.app.data_folder()
    return [f for f in os.listdir(folder) if os.path.isfile(os.path.join(folder, f)) and secret.encode() in open(os.path.join(folder, f), "rb").read()]


def create_admin(c, password):
    """Opens Manage Logins in a fresh copy and creates the Administrator Password."""
    c.command("manage-logins", settle=1.5)
    c.until(lambda s: has_dialog(s, "Create an Administrator Password"), "expected the first use to explain the Administrator Password")
    c.answer("Create Administrator Password…", heading="Create an Administrator Password")
    c.answer("Create Password", [password, password], heading="Create Administrator Password")
    c.until(lambda s: logins(c).get("open") and logins(c)["protection"], "expected the Manage Logins window", timeout=15)


def unlock_after_relaunch(c, password, refused=()):
    """Starts the copy again and unlocks its logins; each password in `refused` is turned down first."""
    c.relaunch()
    c.command("manage-logins", settle=1.5)
    s = c.until(lambda s: has_dialog(s, "Unlock Saved Logins"), "expected the logins locked at start")
    for wrong in refused:
        c.answer("Unlock", [wrong], heading="Unlock Saved Logins")
        s = c.until(lambda s: has_dialog(s, "Unlock Saved Logins") and "isn't correct" in s["dialogs"][-1]["text"], f"expected {wrong!r} turned down", timeout=15)
    c.answer("Unlock", [password], heading="Unlock Saved Logins")
    c.until(lambda s: logins(c).get("open") and not logins(c)["locked"], "expected the right password to unlock the logins", timeout=15)


def exported(c, password=None):
    """Every saved login as Export writes it: the readable passwords, to prove they came through."""
    path = os.path.join(c.app.home, f"export-{time.time_ns()}")
    os.makedirs(path)
    logins(c, "check-all", True)
    c.bridge.call("choose-file", path=path)
    logins(c, "export")
    c.until(lambda s: has_dialog(s, "Export"), "expected Export to ask first")
    c.answer("Export", [password] if password else [], heading="Export Login Data?")
    file = os.path.join(path, "logins_export.csv")
    c.until(lambda s: os.path.exists(file), "expected logins_export.csv", timeout=10)
    return open(file, encoding="utf-8").read()


@test("L1", "Several logins for one host; host names ignore case, usernames don't")
def _(c):
    open_logins(c)
    add_login(c, "Srv.Example", 22, "alice", "pw-a")
    add_login(c, "srv.example", 22, "bob", "pw-b")
    add_login(c, "srv.example", 2222, "alice", "pw-c")
    add_login(c, "srv.example", 22, "Alice", "pw-d")
    c.expect(len(logins(c)["rows"]) == 4, f"expected four logins for one host, saw {logins(c)['rows']}")
    # The same login with the host in other letters replaces the first one.
    logins(c, "new")
    fill_login(c, "SRV.EXAMPLE", 22, "alice", "pw-new")
    c.until(lambda s: len(logins(c)["rows"]) == 4 and not logins(c)["editing"], "expected SRV.EXAMPLE to be the same host as Srv.Example")
    rows = vault_rows(c, "SELECT LOWER(host), port, username, ciphertext, scheme FROM logins ORDER BY port, username")
    found = [(h, p, u, t if isinstance(t, str) else bytes(t).decode(), s) for h, p, u, t, s in rows]
    c.expect(found == [("srv.example", 22, "Alice", "pw-d", "plain"), ("srv.example", 22, "alice", "pw-new", "plain"),
                       ("srv.example", 22, "bob", "pw-b", "plain"), ("srv.example", 2222, "alice", "pw-c", "plain")], f"the database holds {found}")


@test("L2", "Administrator Password: AES-GCM under PBKDF2 with 600,000 rounds; locked at start, unlocked once a session")
def _(c):
    import hashlib
    password, secret = "L2-admin-pass", "L2-login-secret-9173"
    create_admin(c, password)
    add_login(c, "l2.example", 22, "lena", secret)
    add_login(c, "l2b.example", 22, "lena", secret)
    meta = vault_meta(c)
    c.expect(meta.get("protection") == b"password" and meta.get("iterations") == b"600000" and len(meta.get("salt", b"")) == 16,
             f"the database says {meta.get('protection')}, {meta.get('iterations')} rounds and a salt of {len(meta.get('salt', b''))} bytes")
    rows = vault_rows(c, "SELECT ciphertext, nonce, tag, scheme FROM logins")
    c.expect(len(rows) == 2 and all(s == "admin" and len(n) == 12 and len(t) == 16 and len(x) == len(secret) for x, n, t, s in rows),
             f"a sealed login isn't a 12-byte nonce, a 16-byte tag and text of its own length: {[(len(x), len(n), len(t), s) for x, n, t, s in rows]}")
    c.expect(rows[0][1] != rows[1][1] and bytes(rows[0][0]) != bytes(rows[1][0]), "two logins with one password share a nonce or a ciphertext")
    for text in (secret, password):
        c.expect(not on_disk(c, text), f"a password can be read in {on_disk(c, text)}")
    # The key is what the salt and those rounds give: opened here with another program's AES-GCM, where there is one.
    key = hashlib.pbkdf2_hmac("sha256", password.encode(), meta["salt"], 600_000)
    opened = open_aes_gcm(key, *(bytes(v) for v in rows[0][:3]))
    if opened is not None:
        c.expect(opened == secret.encode(), "the login doesn't open with the key its salt and 600,000 rounds give")
        c.notes.append("the sealed login opens outside the app with AES-256-GCM and the PBKDF2 key")
    unlock_after_relaunch(c, password, refused=("wrong-" + password,))
    c.expect([r["host"] for r in logins(c)["rows"]] == ["l2.example", "l2b.example"], f"unlocked, it shows {logins(c)['rows']}")
    # Once per session: another part that needs the logins doesn't ask again.
    c.command("connect", settle=1.5)
    s = c.state()
    c.expect(has_window(s, "Connect via SSH") and not has_dialog(s, "Unlock"), f"Connect via SSH asks again: {[d['heading'] for d in s['dialogs']]}")


def open_aes_gcm(key, ciphertext, nonce, tag):
    """The text sealed with AES-256-GCM, or None where this Python has no library that can open it."""
    try:
        from cryptography.hazmat.primitives.ciphers.aead import AESGCM
    except ImportError:
        return open_with_cryptokit(key, ciphertext, nonce, tag)
    return AESGCM(key).decrypt(nonce, ciphertext + tag, None)


def open_with_cryptokit(key, ciphertext, nonce, tag):
    if sys.platform != "darwin":
        return None
    program = ("import CryptoKit\nimport Foundation\n"
               "func data(_ h: String) -> Data { var d = Data(); var i = h.startIndex; while i < h.endIndex { let j = h.index(i, offsetBy: 2); d.append(UInt8(h[i..<j], radix: 16)!); i = j }; return d }\n"
               "let a = readLine()!.split(separator: \" \").map { data(String($0)) }\n"
               "let box = try AES.GCM.SealedBox(nonce: AES.GCM.Nonce(data: a[1]), ciphertext: a[2], tag: a[3])\n"
               "print(String(data: try AES.GCM.open(box, using: SymmetricKey(data: a[0])), encoding: .utf8)!)\n")
    import tempfile
    with tempfile.TemporaryDirectory() as folder:
        source = os.path.join(folder, "main.swift")
        open(source, "w").write(program)
        subprocess.run(["swiftc", source, "-o", os.path.join(folder, "open")], check=True, capture_output=True)
        done = subprocess.run([os.path.join(folder, "open")], input=f"{key.hex()} {nonce.hex()} {ciphertext.hex()} {tag.hex()}\n", capture_output=True, text=True)
    return done.stdout.strip().encode()


@test("L3", "Changing the Administrator Password re-encrypts everything; removing it asks")
def _(c):
    first, second, secret = "L3-first-pass", "L3-second-pass", "L3-login-secret-4410"
    create_admin(c, first)
    add_login(c, "l3.example", 22, "max", secret)
    before, meta = vault_rows(c, "SELECT ciphertext, nonce, scheme FROM logins"), vault_meta(c)
    logins(c, "admin")
    c.until(lambda s: has_dialog(s, "Change Administrator Password"), "expected the change question")
    c.answer("Change Password", ["not-the-password", second, second], heading="Change Administrator Password")
    s = c.until(lambda s: has_dialog(s, "Change") and "isn't correct" in s["dialogs"][-1]["text"], "expected the wrong current password turned down", timeout=15)
    c.answer("Change Password", [first, second, second + "x"], heading="Change Administrator Password")
    c.until(lambda s: has_dialog(s, "Change") and "don't match" in s["dialogs"][-1]["text"], "expected two different new passwords turned down")
    c.expect(vault_meta(c) == meta, "a refused change altered the database")
    c.answer("Change Password", [first, second, second], heading="Change Administrator Password")
    c.until(lambda s: not s.get("dialogs") and vault_meta(c)["salt"] != meta["salt"], "expected a new salt after the change", timeout=15)
    after = vault_rows(c, "SELECT ciphertext, nonce, scheme FROM logins")
    c.expect(after != before and after[0][2] == "admin" and bytes(after[0][0]) != bytes(before[0][0]), "the saved login wasn't encrypted again")
    c.expect(not on_disk(c, secret), f"the login's password can be read in {on_disk(c, secret)}")
    unlock_after_relaunch(c, second, refused=(first,))
    c.expect(secret in exported(c, second), "the login's password didn't come through the change")
    # Removing it: blank new fields, and a question whose default is Cancel.
    def remove(answer):
        logins(c, "admin")
        c.until(lambda s: has_dialog(s, "Change Administrator Password"), "expected the change question")
        c.answer("Change Password", [second, "", ""], heading="Change Administrator Password")
        s = c.until(lambda s: has_dialog(s, "Remove the Administrator Password?"), "expected removing it to ask", timeout=15)
        c.expect(s["dialogs"][-1]["default"] == "Cancel", f"the question's default is {s['dialogs'][-1]['default']!r}")
        c.answer(answer, heading="Remove the Administrator Password?")
    remove("Cancel")
    c.expect(vault_meta(c)["protection"] == b"password" and not on_disk(c, secret), "Cancel removed it anyway")
    if c.state().get("dialogs"):
        c.answer("Cancel", heading="Change Administrator Password")
    remove("Remove Password")
    c.until(lambda s: vault_meta(c)["protection"] == b"plain", "expected the Administrator Password removed", timeout=15)
    meta = vault_meta(c)
    c.expect(not {"salt", "iterations", "check"} & set(meta), f"its salt, rounds or check value stayed: {sorted(meta)}")
    c.expect(vault_rows(c, "SELECT scheme FROM logins") == [("plain",)] and on_disk(c, secret), "the login isn't plain text after removing it")
    c.expect(secret in exported(c), "the login's password didn't come through the removal")


@test("L4", "Plain text needs an explicit choice and a second confirmation")
def _(c):
    c.command("manage-logins", settle=1.5)
    s = c.until(lambda s: has_dialog(s, "Create an Administrator Password"), "expected the first use to ask")
    c.expect(s["dialogs"][-1]["default"] == "Create Administrator Password…", f"the first question's default is {s['dialogs'][-1]['default']!r}")
    c.answer("Store as Plain Text", heading="Create an Administrator Password")
    s = c.until(lambda s: has_dialog(s, "Store saved logins as plain text?"), "expected a second question")
    c.expect(s["dialogs"][-1]["default"] == "Cancel", f"the second question's default is {s['dialogs'][-1]['default']!r}")
    c.expect("protection" not in vault_meta(c), "one choice was enough to store plain text")
    c.answer("Cancel", heading="Store saved logins as plain text?")
    c.expect("protection" not in vault_meta(c), "Cancel chose plain text anyway")
    # Nothing was chosen, so a login can't be saved without the question coming back.
    c.relaunch()
    c.command("manage-logins", settle=1.5)
    c.until(lambda s: has_dialog(s, "Create an Administrator Password"), "expected the first use to ask again")
    c.answer("Store as Plain Text", heading="Create an Administrator Password")
    c.answer("Store as Plain Text", heading="Store saved logins as plain text?")
    c.until(lambda s: logins(c).get("open") and vault_meta(c).get("protection") == b"plain", "expected plain text once confirmed")
    add_login(c, "l4.example", 22, "nina", "L4-readable")
    c.expect(vault_rows(c, "SELECT scheme FROM logins") == [("plain",)], "the login isn't stored as plain text")
    # And an Administrator Password can be created later, which encrypts it.
    logins(c, "admin")
    c.until(lambda s: has_dialog(s, "Create Administrator Password"), "expected Create Administrator Password")
    c.answer("Create Password", ["short", "short"], heading="Create Administrator Password")
    c.until(lambda s: s.get("dialogs") and "8 characters" in s["dialogs"][-1]["text"], "expected a short password turned down")
    c.answer("Create Password", ["L4-later-pass", "L4-later-pass"], heading="Create Administrator Password")
    c.until(lambda s: vault_rows(c, "SELECT scheme FROM logins") == [("admin",)], "expected the plain login encrypted", timeout=15)

@test("L5", "First use explains the Administrator Password")
def _(c):
    c.command("connect", settle=2)
    c.until(lambda s: has_dialog(s, "Administrator") or has_window(s, "Administrator"), "expected the Administrator Password explanation")
def logins(c, action=None, value=None):
    """The Manage Logins window's state, after pressing one of its controls."""
    try:
        request = {} if action is None else {"action": action, "value": value}
        return c.bridge.call("logins", **request)
    except Exception as error:
        if "unknown op" in str(error):
            c.unverified("the Manage Logins window isn't driven by the bridge yet")
        raise

def pick(responses, *words, avoid=("cancel", "not now", "later")):
    """The first response containing one of the words (titles or ids), else the first that isn't a way out."""
    for word in words:
        for response in responses:
            if word in response.lower():
                return response
    return next(r for r in responses if r.lower() not in avoid)

def open_logins(c):
    """Opens Manage Logins in the fresh test copy, choosing plain-text storage when it asks how to keep them."""
    c.command("manage-logins", settle=1.5)
    for _ in range(4):
        s = c.state()
        if logins(c).get("open"):
            return
        if s.get("dialogs"):
            dialog = s["dialogs"][0]
            c.answer(pick(dialog["responses"], "plain"), heading=dialog["heading"])
        else:
            time.sleep(0.8)
    c.until(lambda s: logins(c).get("open"), "expected the Manage Logins window")

PROTECTION = ("administrator password", "plain text")

def settle_protection(c, rounds=4):
    """Answers the questions about how to keep saved logins (first use), choosing plain text."""
    for _ in range(rounds):
        s = c.state()
        dialog = (s.get("dialogs") or [None])[0]
        if not dialog or not any(word in dialog["heading"].lower() for word in PROTECTION):
            return
        c.answer(pick(dialog["responses"], "plain"), heading=dialog["heading"])

def fill_login(c, host, port, user, password):
    """Fills in New Login or Edit Login and saves."""
    deadline = time.time() + 8
    while time.time() < deadline:
        try:
            form = c.bridge.call("login-form")
        except Exception:
            form = {"open": False}
        if form.get("open"):
            c.bridge.call("login-form", host=host, port=port, username=user, password=password, action="save")
            time.sleep(0.8)
            return
        s = c.state()
        dialog = (s.get("dialogs") or [None])[0]
        if dialog and dialog["heading"] in ("New Login", "Edit Login"):
            c.answer(pick(dialog["responses"], "save"), [host, str(port), user, password], heading=dialog["heading"])
            return
        if dialog:
            # How to keep saved logins, asked on first use.
            c.answer(pick(dialog["responses"], "plain"), heading=dialog["heading"])
        time.sleep(0.5)
    raise Outcome("broken", "expected the New Login form")

def add_login(c, host, port, user, password):
    logins(c, "new")
    fill_login(c, host, port, user, password)
    return c.until(lambda s: any(r["host"] == host and r["username"] == user for r in logins(c)["rows"]), f"expected {user}@{host} in the list")

@test("L6", "Manage Logins: the list shows host, port, username, a hidden password and how it's stored")
def _(c):
    open_logins(c)
    add_login(c, "alpha.example", 2222, "alice", "s3cret-test")
    add_login(c, "beta.example", 22, "bob", "")
    rows = {r["host"]: r for r in logins(c)["rows"]}
    a, b = rows["alpha.example"], rows["beta.example"]
    c.expect((a["port"], a["username"]) == (2222, "alice"), f"expected port 2222 and alice, saw {a}")
    c.expect("s3cret" not in a["password"] and a["password"].strip("•") == "", f"expected the password hidden, saw {a['password']!r}")
    c.expect("key" in b["password"].lower(), f"expected an empty password to read as SSH keys, saw {b['password']!r}")
    c.expect(a["stored"] == "Plain text", f"expected Plain text, saw {a['stored']!r}")

@test("L7", "Manage Logins: locked at start, it asks for the Administrator Password; Skip shows an unlock bar")
def _(c):
    password = "L7-admin-" + str(int(time.time()))
    c.command("manage-logins", settle=1.5)
    s = c.until(lambda s: has_dialog(s, "Administrator"), "expected the first use to explain the Administrator Password")
    c.answer(pick(s["dialogs"][0]["responses"], "create"), heading=s["dialogs"][0]["heading"])
    s = c.until(lambda s: has_dialog(s, "Create Administrator Password"), "expected to be asked for a new Administrator Password")
    c.answer(pick(s["dialogs"][0]["responses"], "create"), [password, password], heading="Create Administrator Password")
    c.until(lambda s: logins(c).get("open"), "expected the Manage Logins window")
    add_login(c, "l7.example", 22, "lena", "pw-l7")
    c.expect(logins(c)["rows"][0]["stored"] == "Encrypted", f"expected the login encrypted, saw {logins(c)['rows']}")
    # Opened again, the app starts with its logins locked.
    c.relaunch()
    c.command("manage-logins", settle=1.5)
    s = c.until(lambda s: has_dialog(s, "Unlock"), "expected Manage Logins to ask for the Administrator Password first")
    c.expect("Skip" in s["dialogs"][0]["responses"], f"expected a Skip button, saw {s['dialogs'][0]['responses']}")
    c.answer("Skip", heading=s["dialogs"][0]["heading"])
    state = c.until(lambda s: logins(c).get("open"), "expected Skip to open Manage Logins") and logins(c)
    c.expect(state["locked"] and state["lockedCount"] == 1 and state["rows"] == [],
             f"expected the encrypted login hidden behind the unlock bar, saw locked={state['locked']} "
             f"lockedCount={state['lockedCount']} rows={state['rows']}")
    logins(c, "unlock")
    s = c.until(lambda s: has_dialog(s, "Unlock"), "expected the unlock bar's Unlock… to ask for the password")
    c.answer("Unlock", [password], heading=s["dialogs"][0]["heading"])
    c.until(lambda s: [r["host"] for r in logins(c)["rows"]] == ["l7.example"] and not logins(c)["locked"],
            "expected the encrypted login shown once unlocked")

@test("L8", "Manage Logins: Edit changes a login")
def _(c):
    open_logins(c)
    add_login(c, "gamma.example", 22, "carol", "pw-one")
    index = next(i for i, r in enumerate(logins(c)["rows"]) if r["host"] == "gamma.example")
    logins(c, "edit", index)
    fill_login(c, "gamma.example", 2200, "carol", "pw-two")
    c.until(lambda s: any(r["host"] == "gamma.example" and r["port"] == 2200 for r in logins(c)["rows"]), "expected Edit to change the port")
    c.expect(len([r for r in logins(c)["rows"] if r["host"] == "gamma.example"]) == 1, "expected the edited login to replace the old one")

@test("L9", "Manage Logins: Import a CSV, all or nothing")
def _(c):
    open_logins(c)
    good = os.path.join(c.app.home, "logins_in.csv")
    with open(good, "w", encoding="utf-8") as f:
        f.write("host,port,username,password\nimp1.example,22,dave,pw1\nimp2.example,2022,erin,\n")
    c.bridge.call("choose-file", path=good)
    logins(c, "import")
    time.sleep(1)
    settle_protection(c)
    c.until(lambda s: {"imp1.example", "imp2.example"} <= {r["host"] for r in logins(c)["rows"]}, "expected both imported logins", timeout=10)
    s = c.state()
    if s.get("dialogs"):
        c.answer(s["dialogs"][0]["responses"][0])
    bad = os.path.join(c.app.home, "logins_bad.csv")
    with open(bad, "w", encoding="utf-8") as f:
        f.write("host,port,username,password\nimp3.example,22,frank,pw\nimp4.example,notaport,gina,pw\n")
    c.bridge.call("choose-file", path=bad)
    logins(c, "import")
    s = c.until(lambda s: s.get("dialogs"), "expected a broken CSV to be refused with a message", timeout=10)
    c.answer(s["dialogs"][0]["responses"][0])
    c.expect("imp3.example" not in {r["host"] for r in logins(c)["rows"]}, "expected nothing imported from a CSV with a bad row")

def expect_private(c, path):
    """The file at `path` is readable only by this account: mode 600, or on Windows (which has no Unix modes) an
    access list naming this account alone, with nothing inherited."""
    if c.system == "windows":
        listing = subprocess.run([os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "icacls.exe"), path],
                                 capture_output=True, text=True, errors="replace").stdout
        entries = [line.strip()[len(path):].strip() if line.strip().startswith(path) else line.strip() for line in listing.splitlines()]
        entries = [e for e in entries if ":(" in e]
        me = subprocess.run(["whoami"], capture_output=True, text=True).stdout.strip().lower()
        c.expect(len(entries) == 1 and entries[0].lower().startswith(me + ":") and "(I)" not in entries[0],
                 f"expected the file readable only by {me}, saw {entries}")
    else:
        mode = os.stat(path).st_mode & 0o777
        c.expect(mode == 0o600, f"expected the file readable only by you, saw {oct(mode)}")

@test("L10", "Manage Logins: Export the ticked logins, readable only by you")
def _(c):
    open_logins(c)
    add_login(c, "exp1.example", 22, "hank", "pw-h")
    add_login(c, "exp2.example", 22, "ivy", "pw-i")
    rows = logins(c)["rows"]
    logins(c, "check", next(i for i, r in enumerate(rows) if r["host"] == "exp1.example"))
    c.until(lambda s: logins(c)["export"].replace("…", "") == "Export (1)", f"expected Export (1), saw {logins(c)['export']!r}")
    folder = os.path.join(c.app.home, "export-here")
    os.makedirs(folder, exist_ok=True)
    c.bridge.call("choose-file", path=folder)
    logins(c, "export")
    for _ in range(3):
        s = c.state()
        if os.path.exists(os.path.join(folder, "logins_export.csv")):
            break
        if s.get("dialogs"):
            dialog = s["dialogs"][0]
            c.answer(pick(dialog["responses"], "export", "ok"), heading=dialog["heading"])
        time.sleep(1)
    path = os.path.join(folder, "logins_export.csv")
    c.until(lambda s: os.path.exists(path), "expected logins_export.csv written", timeout=8)
    text = open(path, encoding="utf-8").read()
    c.expect("exp1.example" in text and "exp2.example" not in text, f"expected only the ticked login exported, saw {text!r}")
    expect_private(c, path)
    if logins(c).get("checkAll") is False:
        raise Outcome("missing", "the list has no select-all checkbox in its heading")
    logins(c, "check-all", True)
    c.until(lambda s: all(r["checked"] for r in logins(c)["rows"]), "expected the heading's checkbox to tick every login")

@test("L11", "Manage Logins: Delete asks first, with Cancel as the default")
def _(c):
    open_logins(c)
    add_login(c, "del.example", 22, "jack", "pw-j")
    index = next(i for i, r in enumerate(logins(c)["rows"]) if r["host"] == "del.example")
    logins(c, "delete", index)
    s = c.until(lambda s: s.get("dialogs"), "expected a question before the login is deleted")
    dialog = s["dialogs"][0]
    responses = dialog["responses"]
    # Return must never delete: the default is Cancel, or (macOS with a destructive button) there is no default.
    # Bridges that don't report the default list the buttons in the order they were added, the default first.
    default = dialog["default"] if "default" in dialog else responses[0]
    c.expect(default is None or default.lower() == "cancel", f"expected Cancel (or nothing) as the default, saw {default!r} of {responses}")
    c.answer(next(r for r in responses if r.lower() == "cancel"))
    c.expect(any(r["host"] == "del.example" for r in logins(c)["rows"]), "expected Cancel to keep the login")
    logins(c, "delete", index)
    s = c.until(lambda s: s.get("dialogs"), "expected the question again")
    c.answer(pick(s["dialogs"][0]["responses"], "delete"))
    c.until(lambda s: not any(r["host"] == "del.example" for r in logins(c)["rows"]), "expected Delete to remove the login")

def passwords(c, action=None, value=None):
    try:
        request = {} if action is None else {"action": action, "value": value}
        return c.bridge.call("passwords", **request)
    except Exception as error:
        if "unknown op" in str(error):
            c.unverified("Snippets isn't driven by this platform's bridge yet")
        raise

def open_passwords(c):
    """Opens Manage Passwords, choosing plain-text storage if it asks how to keep saved passwords."""
    c.command("manage-passwords", settle=1.5)
    if c.state().get("dialogs"):
        settle_protection(c)
    c.until(lambda s: passwords(c).get("open"), "expected the Manage Snippets window")

def fill_password(c, name, password, description):
    """Fills in New or Edit Password and saves."""
    deadline = time.time() + 8
    while time.time() < deadline:
        try:
            form = c.bridge.call("password-form")
        except Exception:
            form = {"open": False}
        if form.get("open"):
            c.bridge.call("password-form", name=name, password=password, description=description, action="save")
            time.sleep(0.8)
            return
        dialog = (c.state().get("dialogs") or [None])[0]
        if dialog and dialog["heading"] in ("New Snippet", "Edit Snippet"):
            c.answer(pick(dialog["responses"], "save"), [name, password, description], heading=dialog["heading"])
            return
        if dialog:
            c.answer(pick(dialog["responses"], "plain"), heading=dialog["heading"])
        time.sleep(0.5)
    raise Outcome("broken", "expected the New Snippet form")

def add_password(c, name, password, description=""):
    passwords(c, "new")
    fill_password(c, name, password, description)
    return c.until(lambda s: any(r["name"] == name for r in passwords(c)["rows"]), f"expected {name} in Manage Passwords")

@test("L12", "Snippets: choosing one types only its text, without Return")
def _(c):
    open_passwords(c)
    add_password(c, "nas sudo", "Typed-Pw-42", "root on the NAS")
    menu = c.bridge.call("saved-passwords")
    entry = next((e for e in menu if e["title"] == "nas sudo"), None)
    c.expect(entry is not None, f"expected nas sudo in the toolbar's menu, saw {[e['title'] for e in menu]}")
    c.expect(entry["help"] == "root on the NAS", f"expected its description as the hover hint, saw {entry['help']!r}")
    c.expect(menu[-1]["title"].startswith("Manage Snippets"), "expected Manage Snippets… at the end of the menu")
    # A prompt that reads a line without echo, like sudo's.
    c.run("stty -echo; read -r P; stty echo; echo \"GOT:$P:\"", "set /p P=& call echo GOT:%P%:", settle=1.2)
    c.bridge.call("saved-passwords", choose=entry["action"])
    time.sleep(1.2)
    c.expect("GOT:" not in c.text().replace("GOT:$P:", "").replace("GOT:%P%:", ""), "expected no Return after the password")
    c.type(c.app.enter, settle=1.2)
    c.until(lambda s: "GOT:Typed-Pw-42:" in c.text(s), "expected the password typed into the terminal")

@test("L13", "Manage Snippets: Edit and Delete")
def _(c):
    open_passwords(c)
    add_password(c, "db", "pw-one", "database")
    index = next(i for i, r in enumerate(passwords(c)["rows"]) if r["name"] == "db")
    row = passwords(c)["rows"][index]
    c.expect(row["password"].strip("•") == "" and "pw-one" not in str(row), f"expected the password hidden, saw {row}")
    c.expect(row["stored"] == "Plain text", f"expected Plain text, saw {row['stored']!r}")
    passwords(c, "edit", index)
    fill_password(c, "db", "pw-two", "database (changed)")
    c.until(lambda s: any(r["description"] == "database (changed)" for r in passwords(c)["rows"]), "expected Edit to change the description")
    c.expect(len(passwords(c)["rows"]) == 1, "expected the edit to replace the entry")
    passwords(c, "delete", 0)
    s = c.until(lambda s: s.get("dialogs"), "expected a question before the password is deleted")
    dialog = s["dialogs"][0]
    default = dialog["default"] if "default" in dialog else dialog["responses"][0]
    c.expect(default is None or default.lower() == "cancel", f"expected Cancel (or nothing) as the default, saw {default!r}")
    c.answer(pick(dialog["responses"], "delete"))
    c.until(lambda s: not passwords(c)["rows"], "expected Delete to remove it")

# ---------------------------------------------------------------- U: MultiExec and Run Command on Hosts

def multiexec_with(c, panes=3):
    for _ in range(panes - 1):
        c.command("split-vertical", settle=1.2)
    c.command("multiexec", settle=1.2)
    c.until(lambda s: c.window(s)["multiExec"], "expected MultiExec on")

@test("U1", "Every terminal joins the grid, included")
def _(c):
    multiexec_with(c)
    c.until(lambda s: c.window(s)["excluded"] == [] and len(c.panes(s)) == 3, "expected three included terminals")

@test("U2", "Typing reaches every included terminal once; an excluded one is left out")
def _(c):
    multiexec_with(c)
    mark = c.say("ALLOFUS", settle=2)
    s = c.until(lambda s: all(mark in p["text"] for p in c.panes(s)), "expected the line in every terminal")
    counts = [p["text"].count(mark) for p in c.panes(s)]
    c.expect(all(n == 1 for n in counts), f"expected each terminal to run it once, saw {counts}")
    typing = c.pane()["number"]
    other = next(p["number"] for p in c.panes() if p["number"] != typing)
    c.bridge.call("include", pane=other, on=False)
    c.until(lambda s: c.window(s)["excluded"] == [other], f"expected terminal {other} left out")
    only = c.say("SOMEOFUS", settle=2)
    s = c.until(lambda s: only in c.pane(s)["text"], "expected the line in the typing terminal")
    seen = {p["number"]: only in p["text"] for p in c.panes(s)}
    want = {n: n != other for n in seen}
    c.expect(seen == want, f"expected every terminal but {other} to get it, saw {seen}")

@test("U3", "Leave MultiExec")
def _(c):
    multiexec_with(c, 2)
    c.command("multiexec")
    c.until(lambda s: not c.window(s)["multiExec"], "expected MultiExec off")

@test("U4", "Close All")
def _(c):
    multiexec_with(c, 2)
    c.probe("close-all")

@test("U5", "Text the app types isn't broadcast")
def _(c):
    multiexec_with(c, 2)
    c.command("clear-to-start", settle=1)
    c.bridge.call("profile-set", key="startupCommand", value="echo QUIET" + ("\"\"" if c.app.shell == "posix" else "^") + "ONE")
    c.command("split-vertical", settle=2.5)
    s = c.state()
    counts = [p["text"].count("QUIETONE") for p in c.panes(s)]
    c.expect(counts[-1] >= 1 and sum(counts[:-1]) == 0, f"expected the new pane's startup command in that pane only, saw {counts}")

@test("U5", "Connecting in a new tab while MultiExec is on types only into that tab")
def _(c):
    multiexec_with(c, 2)
    before = [p["text"] for p in c.panes()]
    c.command("new-tab", settle=1.5)
    # A port nothing listens on: the login fails fast, but the launcher line is typed into the new tab all the same.
    c.bridge.call("connect", host="127.0.0.1", port=1, user="nobody", password="")
    time.sleep(4)
    c.expect(c.app.alive(), "the app crashed while connecting")
    c.command("tab-1", settle=1)
    after = [p["text"] for p in c.panes()]
    leaked = [i + 1 for i, (a, b) in enumerate(zip(before, after)) if "herbs" in b[len(a):] or "nobody@" in b[len(a):]]
    c.expect(not leaked, f"the login was typed into MultiExec terminal(s) {leaked} too")

@test("U5", "With MultiExec on and a tab connected, connecting a new tab works and nothing crashes")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("multiexec", settle=1.5)
    c.command("new-tab", settle=1.5)
    account, s = connect_test_host(c)
    c.expect(c.app.alive(), "the app crashed while the second tab connected")
    expect_connected(c, account, s)
    states = [t.get("connection", {}).get("state") for t in c.tabs()]
    c.expect(states == ["connected", "connected"], f"expected both tabs connected, saw {states}")

@test("U6", "Run Command on Hosts window")
def _(c):
    c.command("run-on-hosts", settle=1.5)
    c.until(lambda s: has_window(s, "Run Command") or has_window(s, "Hosts"), "expected the Run Command on Hosts window")
@test("U7", "Run Command on Hosts runs on the host and reports the result")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("run-on-hosts", settle=1.5)
    try:
        state = c.bridge.call("hosts-state")
    except bridge_module.BridgeError as error:
        if "unknown op" in str(error):
            c.unverified("this platform's test bridge can't drive Run Command on Hosts yet")
        raise
    host = next((h for h in state["hosts"] if h.startswith(account["user"] + "@")), None)
    c.expect(host is not None, f"the tab's connection isn't offered as a host: {state['hosts']}")
    c.bridge.call("hosts-run", hosts=[host], command="echo RAN-ON-$(hostname); exit 3")
    deadline = time.time() + 30
    while time.time() < deadline:
        state = c.bridge.call("hosts-state")
        if not state["running"] and state["results"]:
            break
        time.sleep(0.5)
    result = next((r for r in state["results"] if r["host"] == host), None)
    c.expect(result is not None, f"no result for {host}: {state}")
    c.expect("RAN-ON-" in result["output"], f"expected the command's output, saw {result['output']!r}")
    c.expect(result["summary"].startswith("exit 3"), f"expected exit 3 reported, saw {result['summary']!r}")

# ---------------------------------------------------------------- Y, Z

def uia_node(nodes, identifier):
    return next((n for n in nodes if n.get("identifier") == identifier), None)


@test("Y1", "Every drawn control has a name, and buttons a hover text")
def _(c):
    nodes = c.uia()
    drawn = [n for n in nodes if n.get("identifier", "").startswith(("toolbar.", "tabStrip.", "window."))]
    # The Mac draws the window buttons itself, so only the ten toolbar buttons are the app's (one tab, so no strip).
    c.expect(len(drawn) >= (10 if c.system == "mac" else 12), f"UI Automation shows only {len(drawn)} toolbar, tab and window controls")
    unnamed = [n["identifier"] for n in drawn if not n.get("name")]
    c.expect(not unnamed, f"controls without a name: {unnamed}")
    hintless = [n["identifier"] for n in drawn if n["identifier"].startswith("toolbar.") and n["role"] == "Button" and not n.get("help")]
    c.expect(not hintless, f"toolbar buttons without a hover text: {hintless}")
    repeated = [n["identifier"] for n in drawn if n.get("help") and n.get("name") and n["help"].startswith(n["name"])]
    c.expect(not repeated, f"hover texts that repeat the control's name: {repeated}")
    c.command("toggle-explorer", settle=1.5)
    nodes = c.uia(need=("explorer.back",))
    explorer = [n for n in nodes if n.get("identifier", "").startswith("explorer.")]
    for identifier in ("explorer.back", "explorer.up", "explorer.home", "explorer.bookmarkFolder", "explorer.actions", "explorer.place.1"):
        node = uia_node(explorer, identifier)
        c.expect(node and node.get("name"), f"the explorer's {identifier} isn't named for screen readers (saw {[n['identifier'] for n in explorer]})")


@test("Y1", "Screen readers read the terminal's text, and hear new output")
def _(c):
    word = c.say("READ" + "ME42")
    nodes = c.uia(find="DME4", need=("terminal",))
    terminal = next((n for n in nodes if n.get("identifier") == "terminal"), None)
    c.expect(terminal, "the terminal isn't in the UI Automation tree: " + "; ".join(f"{n['depth']}:{n['role']}:{n.get('identifier', n.get('name', ''))}" for n in nodes))
    c.expect(terminal.get("name") == "Terminal 1", f"the terminal is named {terminal.get('name')!r}")
    c.expect(word in (terminal.get("text") or ""), "the terminal's Text pattern doesn't have the output")
    prompt = [line for line in c.text().splitlines() if line.strip()][-1].strip()
    c.expect(terminal.get("caretLine", "").strip() == prompt, f"the caret's line isn't the prompt {prompt!r}: {terminal.get('caretLine')!r}")
    c.expect((terminal.get("foundWord") or "").strip() == word, f"the word around the output is {terminal.get('foundWord')!r}")
    c.expect(terminal.get("lineRects", 0) >= 1, "the caret's line has no place on screen")
    c.say("NEW" + "LINE7")
    pane = c.until(lambda s: "NEWLINE7" in (c.pane(s).get("announcement") or ""), "new output isn't announced")
    announcement = c.pane(pane)["announcement"]
    c.expect("echo" not in announcement, f"the announcement repeats the typed command: {announcement!r}")
    # Screen readers get it from a live region of its own, not only the bridge.
    live = uia_node(c.uia(need=("terminal.announcement",)), "terminal.announcement")
    c.expect(live and "NEWLINE7" in (live.get("name") or ""), f"the announcement isn't a live region screen readers see: {live!r}")
    # Output that comes a while after Return is read too, its first line included.
    c.run('sleep 1; echo SL""OW9', "ping -n 2 127.0.0.1 >nul & echo SL^OW9", settle=0.2)
    pane = c.until(lambda s: "SLOW9" in (c.pane(s).get("announcement") or ""), "output that comes late isn't announced")


@test("Y1", "Hints name this computer and its keys: Show File Explorer, the find bar's buttons and options")
def _(c):
    if c.system != "mac":
        switch = uia_node(c.uia(need=("toolbar.switchView",)), "toolbar.switchView") or {}
        c.expect("Browse files on this computer" in switch.get("help", ""), f"Show File Explorer's hint is {switch.get('help')!r}")
    c.command("find-in-terminal", settle=1)
    nodes = c.uia(need=("findBar.next",))
    keys = {"previous": "Shift+Enter", "next": "Enter", "close": "Esc"}
    for key, shortcut in keys.items():
        node = uia_node(nodes, f"findBar.{key}")
        c.expect(node and node.get("name") and node.get("help"), f"findBar.{key} has no name or description: {node}")
        # UI Automation has no place AccessKit puts a shortcut in, so Windows names it in the description;
        # atspi.py doesn't read key bindings.
        if c.system == "windows":
            c.expect(node["help"].endswith(f"Shortcut: {shortcut}."), f"findBar.{key}'s description doesn't end with its shortcut {shortcut}: {node['help']!r}")
    for key, name in (("matchCase", "Match Case"), ("regularExpression", "Regular Expression"), ("wholeWord", "Whole Word")):
        node = uia_node(nodes, f"findBar.{key}")
        c.expect(node and node.get("name") == name and node.get("help"), f"findBar.{key} isn't named {name!r} with a description: {node}")


@test("Y2", "The selected tab and toggle buttons report their state")
def _(c):
    nodes = c.uia()
    c.expect((uia_node(nodes, "toolbar.multiExec") or {}).get("toggle") == "Off", "MultiExec isn't a toggle button that is off")
    # The tab strip shows once there are two tabs.
    c.command("new-tab", settle=1.5)
    nodes = c.uia(need=("tabStrip.tab.2",))
    c.expect((uia_node(nodes, "tabStrip.tab.2") or {}).get("selected") is True and uia_node(nodes, "tabStrip.tab.1").get("selected") is False,
             "the new tab isn't the one reported as selected")
    nodes = c.uia(press="tabStrip.tab.1")
    c.until(lambda s: c.tabs(s)[0]["selected"], "selecting tab 1 through UI Automation didn't switch to it")
    nodes = c.uia(press="toolbar.multiExec")
    c.until(lambda s: c.window(s).get("multiExec") or c.window(s).get("multiExecOn"), "toggling MultiExec through UI Automation didn't turn it on")
    c.expect(uia_node(c.uia(), "toolbar.multiExec").get("toggle") == "On", "MultiExec doesn't report On")
    c.command("multiexec")
    c.command("toggle-explorer", settle=1.5)
    nodes = c.uia(press="explorer.bookmarkFolder")
    c.expect(uia_node(nodes, "explorer.bookmarkFolder").get("toggle") == "On", "Bookmark doesn't report On after toggling it")
    selected = [n["name"] for n in nodes if n.get("identifier", "").startswith("explorer.place.") and n.get("selected")]
    c.expect(selected, "no place in the side pane is reported as the current one")

@test("Y3", "Password fields have labels screen readers read")
def _(c):
    c.command("connect", settle=1.5)
    s = c.until(lambda s: has_window(s, "Connect") or has_dialog(s, "Administrator") or s.get("dialogs"), "expected Connect via SSH or the Administrator Password")
    # A new copy asks about the Administrator Password first; its form has the password fields.
    if has_dialog(s, "Administrator"):
        c.answer("Create Administrator Password…")
    nodes = c.uia()
    fields = [n for n in nodes if n.get("atspiRole") == "password text" or (n.get("role") == "Edit" and "password" in n.get("name", "").lower())]
    c.expect(fields, "no password field in the tree: " + "; ".join(f"{n['role']}:{n.get('name', '')}" for n in nodes if n.get("role") in ("Edit", "password text")))
    unnamed = [n for n in fields if not n.get("name")]
    c.expect(not unnamed, f"password fields without a label: {unnamed}")
@test("Y4", "The visual bell flashes at most twice a second")
def _(c):
    if "bellFlashes" not in c.pane():
        c.unverified("this platform's test bridge doesn't report the visual bell yet")
    c.bridge.call("profile-set", key="bell", value="visual")
    bells = "\u0007" * 3
    c.run(f"printf '{bells}'", f"echo {bells}", settle=0.3)
    first = c.until(lambda s: c.pane(s)["bellFlashes"] >= 1, "the visual bell didn't flash")
    c.expect(c.pane(first)["bellFlashes"] == 1, f"three bells at once flashed {c.pane(first)['bellFlashes']} times")
    time.sleep(0.6)
    c.run(f"printf '{bells}'", f"echo {bells}", settle=0.3)
    c.until(lambda s: c.pane(s)["bellFlashes"] == 2, "a bell half a second later didn't flash again")

@test("Y4", "Reduce Motion stops the animations and softens the visual bell")
def _(c):
    if "reduceMotion" not in c.state():
        c.unverified("this platform's test bridge doesn't report Reduce Motion yet")
    c.bridge.call("profile-set", key="bell", value="visual")
    try:
        # This copy's setting only: the system's own (and the person's desktop) stay as they are.
        c.bridge.call("reduce-motion", on=True)
        s = c.until(lambda s: s["reduceMotion"] and s["animationTime"] == 0, "expected the animations off with Reduce Motion")
        c.run("printf '\\a'", "echo \u0007", settle=0.3)
        s = c.until(lambda s: c.pane(s)["bellFlashes"] >= 1, "the visual bell didn't flash")
        c.expect(c.pane(s)["bellGentle"], "expected the gentle flash with Reduce Motion")
        c.bridge.call("reduce-motion", on=False)
        s = c.until(lambda s: not s["reduceMotion"] and s["animationTime"] > 0, "expected the animations back without Reduce Motion")
        time.sleep(0.6)
        c.run("printf '\\a'", "echo \u0007", settle=0.3)
        s = c.until(lambda s: c.pane(s)["bellFlashes"] >= 2, "the visual bell didn't flash again")
        c.expect(not c.pane(s)["bellGentle"], "expected the usual flash without Reduce Motion")
    finally:
        c.bridge.call("reduce-motion", on=None)
@test("Y5", "Shared identifiers")
def _(c):
    expected = ["toolbar.newTab", "toolbar.connect", "toolbar.snippets", "toolbar.exportSession", "toolbar.takeScreenshot",
                "toolbar.switchView", "toolbar.multiExec", "toolbar.keepOnTop", "toolbar.search", "toolbar.mainMenu", "terminal"]
    nodes = c.uia(need=tuple(expected))
    missing = [i for i in expected if not uia_node(nodes, i)]
    c.expect(not missing, f"identifiers missing from the accessibility tree: {missing}")
def frame_size(nodes):
    """The main window's size as screen readers get it: its frame, the first window at the top of the tree."""
    frame = next((n for n in nodes if n.get("role") == "Window" and n.get("depth", 0) == 0 and n.get("rect")), None)
    return frame["rect"][2:] if frame else None
@test("Y6", "The window's size on the accessibility bus follows the window")
def _(c):
    # On Wayland the window takes a size the app asks for at once, with no resize event, so the frame screen readers
    # read kept the window's first size (AF1). The Mac and Windows report it from a resize event.
    c.only("linux", reason="the Mac and Windows send a resize event, which AccessKit already follows")
    def matches(size):
        frame = frame_size(c.uia())
        return frame is not None and abs(frame[0] - size[0]) < 1.5 and abs(frame[1] - size[1]) < 1.5, frame
    def settled(size):
        # AccessKit gets a new size on the window's next frame: give it a few.
        deadline = time.time() + 5
        ok, frame = matches(size)
        while not ok and time.time() < deadline:
            time.sleep(0.5)
            ok, frame = matches(size)
        return ok, frame
    size = c.window()["size"]
    ok, frame = settled(size)
    c.expect(ok, f"the window draws at {size} but AT-SPI reports its frame as {frame}")
    c.bridge.call("resize-grid", columns=90, rows=26)
    s = c.until(lambda s: c.window(s).get("size") and abs(c.window(s)["size"][0] - size[0]) > 10, "the window didn't take the 90 × 26 size")
    resized = c.window(s)["size"]
    ok, frame = settled(resized)
    c.expect(ok, f"after the resize the window draws at {resized} but AT-SPI still reports its frame as {frame}")
@test("Z1", "Settings and profiles that can't be read are set aside, not overwritten")
def _(c):
    c.bridge.call("profile-add", name="Z1 Before")
    damaged = b'{"profiles": [ this is not JSON'
    def damage(data):
        settings = os.path.join(data, "settings.json")
        c.expect(os.path.exists(settings), "expected the test copy to have saved its settings")
        with open(settings, "wb") as f:
            f.write(damaged)
    c.relaunch(damage)
    data = c.app.data_folder()
    aside = [f for f in os.listdir(data) if f.startswith("settings.json.unreadable-")]
    c.expect(len(aside) == 1, f"expected the unreadable settings set aside, saw {sorted(os.listdir(data))}")
    c.expect(open(os.path.join(data, aside[0]), "rb").read() == damaged, "expected the set-aside file unchanged")
    c.expect("Z1 Before" not in c.state()["profiles"], "expected the app to start from the default settings")
    c.bridge.call("profile-add", name="Z1 After")
    c.until(lambda s: "Z1 After" in open(os.path.join(data, "settings.json"), encoding="utf-8").read(),
            "expected new settings saved again")
    c.expect(open(os.path.join(data, aside[0]), "rb").read() == damaged, "expected saving to leave the set-aside file alone")

@test("Z2", "A login database that can't be opened: an in-memory store, and Manage Logins off")
def _(c):
    def damage(data):
        # A folder where the database file belongs can't be opened as one, on every system.
        path = os.path.join(data, "logins.sqlite3")
        if os.path.exists(path):
            os.remove(path)
        os.makedirs(path)
    c.relaunch(damage)
    s = c.state()
    if "loginsUnavailable" not in s:
        c.unverified("this platform's test bridge doesn't report the saved-logins database yet")
    c.expect(s["loginsUnavailable"], "expected the saved logins reported unavailable")
    c.expect(c.bridge.call("probe", name="manage-logins") == "disabled", "expected Manage Logins… turned off")
    c.run("echo Z2-still-works", settle=1)
    c.until(lambda s: "Z2-still-works" in c.text(s).replace("echo Z2-still-works", ""), "expected the terminal to keep working")

@test("Z3", "Exported files are readable only by you (sessions here; logins in L10)")
def _(c):
    c.say("Z3SECRET")
    folder = os.path.join(c.app.home, "z3")
    os.makedirs(folder, exist_ok=True)
    path = os.path.join(folder, "session.txt")
    with open(path, "w") as f:
        f.write("an older file anyone could read\n")
    if c.system != "windows":
        os.chmod(path, 0o644)
    c.bridge.call("choose-file", path=path)
    c.command("export-session", settle=1.5)
    c.until(lambda s: "Z3SECRET" in open(path, encoding="utf-8", errors="replace").read(), "expected the session exported")
    expect_private(c, path)

SYSTEM_PLACES = {"mac": ("/usr/lib/", "/System/Library/", "/usr/bin/", "/bin/", "/usr/sbin/", "/sbin/", "/usr/libexec/"),
                 "linux": ("/usr/lib/", "/lib/", "/usr/lib64/", "/lib64/", "/usr/bin/", "/bin/", "/usr/sbin/", "/sbin/", "/usr/libexec/"),
                 "windows": ((os.environ.get("SystemRoot") or r"C:\Windows").lower().rstrip("\\") + "\\",)}

def processes(system):
    """[(pid, parent pid, program path)] of every process this account can see."""
    if system == "mac":
        table = [line.split(None, 2) for line in subprocess.run(["ps", "-axo", "pid=,ppid=,comm="], capture_output=True, text=True).stdout.splitlines()]
        return [(row[0], row[1], row[2]) for row in table if len(row) == 3]
    if system == "linux":
        found = []
        for entry in os.listdir("/proc"):
            if entry.isdigit():
                try:
                    with open(f"/proc/{entry}/stat") as f:
                        parent = f.read().rsplit(")", 1)[1].split()[1]
                    found.append((entry, parent, os.readlink(f"/proc/{entry}/exe")))
                except (OSError, IndexError):
                    pass
        return found
    import ctypes
    from ctypes import wintypes
    class Entry(ctypes.Structure):
        _fields_ = [("size", wintypes.DWORD), ("usage", wintypes.DWORD), ("pid", wintypes.DWORD), ("heap", ctypes.c_void_p),
                    ("module", wintypes.DWORD), ("threads", wintypes.DWORD), ("parent", wintypes.DWORD), ("priority", ctypes.c_long),
                    ("flags", wintypes.DWORD), ("name", ctypes.c_wchar * 260)]
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    k.OpenProcess.restype = wintypes.HANDLE
    snap, entry, found, born = k.CreateToolhelp32Snapshot(2, 0), Entry(), [], {}
    entry.size = ctypes.sizeof(Entry)
    more = k.Process32FirstW(snap, ctypes.byref(entry))
    while more:
        path = entry.name
        handle = k.OpenProcess(0x1000, False, entry.pid)
        if handle:
            buffer, size = ctypes.create_unicode_buffer(1024), wintypes.DWORD(1024)
            if k.QueryFullProcessImageNameW(handle, 0, buffer, ctypes.byref(size)):
                path = buffer.value
            times = [wintypes.FILETIME() for _ in range(4)]
            if k.GetProcessTimes(handle, *[ctypes.byref(t) for t in times]):
                born[str(entry.pid)] = times[0].dwHighDateTime << 32 | times[0].dwLowDateTime
            k.CloseHandle(handle)
        found.append((str(entry.pid), str(entry.parent), path))
        more = k.Process32NextW(snap, ctypes.byref(entry))
    k.CloseHandle(snap)
    # Windows keeps a process's parent id after the parent ends, and may give that id to a later process: a parent
    # started after its "child" is such a reused id, not the parent.
    return [(pid, "" if born.get(parent, 0) > born.get(pid, 1 << 63) else parent, path) for pid, parent, path in found]

def libraries_loaded(c, pid):
    """The libraries mapped into the running program."""
    if c.system == "mac":
        # Only libraries from outside macOS's own places: the system's come from its shared cache under other names.
        mapped = subprocess.run(["vmmap", "-w", str(pid)], capture_output=True, text=True).stdout
        return sorted(set(re.findall(r"/(?:opt|usr/local|Users)/\S+\.(?:dylib|so)\b", mapped))) or ["/usr/lib/dyld"]
    if c.system == "linux":
        with open(f"/proc/{pid}/maps") as f:
            # Shared libraries only: name.so or name.so.N (ld.so.cache is mapped too, and it isn't one).
            paths = {line.split(None, 5)[5].strip() for line in f if len(line.split(None, 5)) == 6}
            return sorted(p for p in paths if re.search(r"\.so(\.\d+)*$", p))
    out = subprocess.run(["powershell", "-NoProfile", "-Command", f"(Get-Process -Id {pid}).Modules | ForEach-Object {{ $_.FileName }}"],
                         capture_output=True, text=True, encoding="utf-8", errors="replace").stdout
    return sorted({line.strip() for line in out.splitlines() if line.strip()})

def outside_system(c, paths):
    places = SYSTEM_PLACES[c.system]
    own = os.path.realpath(c.app.exe)
    def inside(p):
        return (p.lower() if c.system == "windows" else p).startswith(places)
    return sorted(p for p in paths if os.path.isabs(p) and os.path.realpath(p) != own and not inside(p))

@test("Z5", "Self-contained: only the system's own libraries, and only its own programs while it runs")
def _(c):
    if c.system == "mac":
        listed = subprocess.run(["otool", "-L", c.app.exe], capture_output=True, text=True).stdout.splitlines()[1:]
        libraries = [line.split(" (")[0].strip() for line in listed]
        c.expect(libraries and all(l.startswith(SYSTEM_PLACES["mac"][:2]) for l in libraries), f"it needs {[l for l in libraries if not l.startswith(SYSTEM_PLACES['mac'][:2])]}")
    elif c.system == "linux":
        listed = subprocess.run(["ldd", c.app.exe], capture_output=True, text=True).stdout.splitlines()
        c.expect(not [l for l in listed if "not found" in l], f"it needs libraries this system hasn't got: {[l.strip() for l in listed if 'not found' in l]}")
        libraries = [l.split("=>")[-1].split(" (")[0].strip() for l in listed if "/" in l]
    else:
        libraries = []  # Windows names a DLL by file name only; the ones loaded are checked below.
    c.expect(libraries or c.system == "windows", "no libraries listed")
    c.expect(not outside_system(c, libraries), f"it needs {outside_system(c, libraries)}")
    pid, seen = c.app.process.pid, set()
    import threading
    stop = threading.Event()
    def watch():
        while not stop.is_set():
            table = processes(c.system)
            family = {str(pid)}
            for _ in range(6):
                family |= {row[0] for row in table if row[1] in family}
            seen.update(row[2] for row in table if row[0] in family)
            time.sleep(0.02)
    thread = threading.Thread(target=watch, daemon=True)
    thread.start()
    try:
        c.command("new-tab", settle=1.5)
        c.command("split-vertical", settle=1.5)
        c.run("echo hello", settle=1)
        c.command("toggle-explorer", settle=2)
        c.command("explorer.reload", settle=1)
        c.command("toggle-explorer", settle=1)
        c.command("take-screenshot", settle=1.5)
        if ssh_account():
            connect_test_host(c)
            c.command("toggle-explorer", settle=3)
            c.command("toggle-explorer", settle=1)
    finally:
        stop.set(); thread.join(3)
    # What's mapped into the running program too, not only what it says it needs.
    loaded = libraries_loaded(c, pid)
    c.expect(loaded, "the running program's libraries couldn't be read")
    foreign = outside_system(c, loaded)
    c.expect(not foreign, f"libraries from outside the system are loaded: {foreign}")
    programs = sorted(p for p in seen if os.path.realpath(p) != os.path.realpath(c.app.exe))
    c.notes.append("programs it started: " + ", ".join(programs))
    outside = outside_system(c, programs)
    c.expect(not outside, f"it started programs that aren't part of the system: {outside}")

# ---------------------------------------------------------------- Picks from the comparison with other terminals

def press(c, *keys, mods=(), root=False, settle=0.8):
    """Presses keys with modifiers held through the window toolkit's own input (egui's raw input)."""
    result = c.bridge.call("keys", keys=list(keys), modifiers=list(mods), root=root)
    if result == "unsupported":
        c.unverified("this platform's test bridge can't press keys in this window")
    time.sleep(settle)


def shortcut(c, mac, pc):
    """The modifiers of a shortcut: `mac` on the Mac, `pc` on Linux and Windows."""
    return mac if c.system == "mac" else pc


def screen_row(c, needle, state=None):
    """The row on screen of the last line that is exactly `needle` (None when it isn't in view)."""
    p = c.pane(state)
    lines = p["text"].split("\n")
    index = max((i for i, line in enumerate(lines) if line.strip() == needle), default=None)
    if index is None:
        return None
    row = index - p["history"] + p["scrolledBack"]
    return row if 0 <= row < p["rows"] else None


def double_click(c, row, column):
    for kind in ("down", "up", "down", "up"):
        c.bridge.call("mouse", kind=kind, row=row, column=column)
        time.sleep(0.05)
    time.sleep(0.6)


def select_word(c, word):
    row = c.until(lambda s: screen_row(c, word, s) is not None, f"expected {word} on screen")
    double_click(c, screen_row(c, word), 1)
    c.until(lambda s: c.pane(s)["selectionLine"] is not None, f"expected {word} selected")


@test("B16", "The bell sounds and flashes by default")
def _(c):
    c.expect(c.pane()["bell"] == "both", f"a new profile's bell is {c.pane()['bell']!r}, not sound and flash")
    c.run("printf '\u0007'", "echo \u0007", settle=0.3)
    c.until(lambda s: c.pane(s)["bellRings"] >= 1, "the bell wasn't handed to the system to sound")
    c.until(lambda s: c.pane(s)["bellFlashes"] >= 1, "the window didn't flash for the bell")


@test("R13", "Alt works as Meta by default on Linux: Alt+b moves back a word")
def _(c):
    c.only("linux", reason="Option types special characters on the Mac, as in Terminal; Command Prompt has no Meta")
    c.expect(c.pane()["optionAsMeta"], "a new profile doesn't use Alt as Meta")
    c.type("echo abc def", settle=0.5)
    press(c, "B", mods=["alt"])
    c.type("X" + c.app.enter, settle=1)
    c.until(lambda s: "abc Xdef" in c.text(s).splitlines(), "expected Alt+b to move back a word (typing X before def)")


@test("R14", "The cursor blinks only when the desktop's cursors blink (Linux)")
def _(c):
    c.only("linux", reason="GNOME's cursor-blink setting; on the Mac and Windows the profile alone decides")
    read = subprocess.run(["gsettings", "get", "org.gnome.desktop.interface", "cursor-blink"], capture_output=True, text=True)
    if read.returncode != 0:
        c.unverified(f"gsettings couldn't read cursor-blink: {read.stderr.strip()}")
    desktop = read.stdout.strip() == "true"
    c.until(lambda s: c.pane(s)["cursorBlinks"] == desktop, f"expected the cursor to {'blink' if desktop else 'stay still'} as the desktop's do")
    if desktop:
        p = open_settings(c, "Text")
        p.set("Blinking cursor", False)
        c.until(lambda s: not c.pane(s)["cursorBlinks"], "expected the profile's own choice to stop the blinking")
        p.finish()


@test("T12", "Alt+9 goes to tab 9 on Linux")
def _(c):
    c.only("linux", reason="Alt+9 / ⌘9 is the last tab on the Mac and Windows, as in Terminal")
    for _ in range(9):
        c.command("new-tab", settle=0.6)
    c.until(lambda s: len(c.tabs(s)) == 10, "expected 10 tabs")
    press(c, "9", mods=["alt"])
    c.until(lambda s: c.tab(s)["name"] == "Terminal 9" and [t["name"] for t in c.tabs(s)].index("Terminal 9") == 8,
            "expected Alt+9 to select the ninth tab")


@test("T13", "New tabs open at the end of the strip on Linux")
def _(c):
    c.command("new-tab"); c.command("new-tab")
    c.command("tab-1")
    c.command("new-tab")
    names = [t["name"] for t in c.tabs()]
    expected = ["Terminal 1", "Terminal 2", "Terminal 3", "Terminal 4"] if c.system == "linux" else ["Terminal 1", "Terminal 4", "Terminal 2", "Terminal 3"]
    c.expect(names == expected, f"the tabs are {names}, expected {expected}")
    c.expect(c.tab()["name"] == "Terminal 4", f"the new tab isn't selected ({c.tab()['name']})")


@test("W23", "A minimized window keeps working: titles, bells, the shell's exit, commands")
def _(c):
    c.only("mac", "linux", "windows")
    c.command("new-tab", settle=1.5)
    c.command("tab-1")
    before = c.pane()["bellRings"]
    later = os.path.join(c.app.home, "later.py")
    with open(later, "w", encoding="utf-8", newline="\n") as f:
        f.write("import sys, time\ntime.sleep(4)\nsys.stdout.write('\\033]0;HIDDEN-TITLE\\007\\007')\nsys.stdout.flush()\ntime.sleep(3)\n")
    c.run(("python3 " if c.app.shell == "posix" else "python ") + later + ("; exit" if c.app.shell == "posix" else " & exit"), settle=0.3)
    c.bridge.call("menu", path="Window ▸ Minimize")
    time.sleep(1.5)
    # Only `state` from here on: every other request draws a frame by itself.
    slowest = 0.0
    for _ in range(4):
        began = time.time(); c.state(); slowest = max(slowest, time.time() - began)
    c.expect(slowest < 2, f"the minimized window answers slowly ({slowest:.1f} s)")
    seen = {"title": False, "bell": False}
    def both(s):
        seen["title"] |= "HIDDEN-TITLE" in c.window(s)["title"] + c.tabs(s)[0]["name"] + c.window(s)["subtitle"]
        seen["bell"] |= c.pane(s)["bellRings"] > before
        return all(seen.values())
    c.until(both, "expected the program's title and bell taken in while the window is minimized", timeout=10)
    c.until(lambda s: len(c.tabs(s)) == 1, "expected the tab closed when its shell ended, while the window is minimized", timeout=12)
    c.command("new-tab", settle=1.5)
    c.until(lambda s: len(c.tabs(s)) == 2, "expected the minimized window to take commands")

@test("W23", "A minimized window with a program running asks before it closes")
def _(c):
    c.run("sleep 60", "ping -n 60 127.0.0.1 >nul", settle=1.5)
    c.bridge.call("menu", path="Window ▸ Minimize")
    time.sleep(1.5)
    c.bridge.call("close-window")
    s = c.until(lambda s: s.get("dialogs"), "expected the minimized window to ask before closing")
    c.answer(next(r for r in s["dialogs"][-1]["responses"] if r.lower() == "cancel"))
    c.until(lambda s: not s.get("dialogs") and c.tabs(s), "expected Cancel to keep the window and its program")

@test("W21", "Ctrl+Shift+Q closes the window on Linux")
def _(c):
    c.only("linux", reason="Ctrl+Shift+Q quits on Windows; ⌘Q quits on the Mac")
    c.command("new-window", settle=2)
    c.until(lambda s: len(s["windows"]) == 2, "expected a second window")
    press(c, "Q", mods=["ctrl", "shift"], root=True, settle=1.5)
    c.until(lambda s: len(s["windows"]) == 1, "expected Ctrl+Shift+Q to close one window and leave the app running")
    c.expect("Close Window" in menu_titles(c, "Window"), "the Window menu has no Close Window")


def menu_titles(c, submenu):
    menu = c.bridge.call("menus")["main"]
    items = next((m["items"] for m in menu if m.get("title") == submenu), [])
    return [i.get("title") for i in items]


@test("P7", "⌘W closes the pane while a tab has several")
def _(c):
    c.command("split-vertical", settle=1.5)
    c.until(lambda s: len(c.panes(s)) == 2, "expected two panes")
    press(c, "W", mods=shortcut(c, ["command"], ["ctrl", "shift"]), settle=1.5)
    c.until(lambda s: len(c.panes(s)) == 1 and len(c.tabs(s)) == 1 and len(s["windows"]) == 1,
            "expected ⌘W to close only the focused pane")


@test("W22", "⇧⌘S exports the selected text; Take Screenshot is ⌥⇧⌘S")
def _(c):
    c.probe("export-selected-text", enabled=False)
    c.expect(c.bridge.call("probe", name="export-selected-text") == "disabled", "Export Selected Text works with nothing selected")
    c.say("EXPORTME")
    c.say("NOTME")
    select_word(c, "EXPORTME")
    folder = os.path.join(c.app.home, "w22")
    os.makedirs(folder, exist_ok=True)
    path = os.path.join(folder, "selection.txt")
    c.bridge.call("choose-file", path=path)
    press(c, "S", mods=shortcut(c, ["command", "shift"], ["ctrl", "alt"]), settle=1.5)
    c.until(lambda s: os.path.exists(path), "expected ⇧⌘S to save the selection")
    saved = open(path, encoding="utf-8", newline="\n").read()
    c.expect(saved == "EXPORTME\n", f"the file holds {saved!r}, not the selected word")
    expect_private(c, path)
    c.app.set_clipboard(text="")
    press(c, "S", mods=shortcut(c, ["command", "shift", "alt"], ["ctrl", "alt", "shift"]), settle=2.5)
    c.until(lambda s: c.app.clipboard()["image"], "expected ⌥⇧⌘S to put a picture of the session on the clipboard", timeout=10)


def find_lines(c, word, count, s=None):
    """The rows (grid lines) of the printed lines that are exactly `word`, top to bottom."""
    p = c.pane(s)
    lines = p["text"].split("\n")
    rows = [i - p["history"] for i, line in enumerate(lines) if line.strip() == word]
    return rows if len(rows) == count else None


@test("B17", "Find: Return goes to the next match, Shift+Return to the previous one")
def _(c):
    for _ in range(3):
        c.say("FINDME", settle=0.5)
    rows = c.until(lambda s: find_lines(c, "FINDME", 3, s), "expected the word printed three times")
    rows = find_lines(c, "FINDME", 3)
    c.bridge.call("find", text="findme")
    c.until(lambda s: c.pane(s)["find"].get("matchLine") == rows[2], "expected the search to start at the match nearest the prompt")
    press(c, "Enter", mods=["shift"])
    c.until(lambda s: c.pane(s)["find"].get("matchLine") == rows[1], "expected Shift+Return to go to the match above")
    press(c, "Enter")
    c.until(lambda s: c.pane(s)["find"].get("matchLine") == rows[2], "expected Return to go to the match below")


@test("B18", "Find keys: ⌘G and ⇧⌘G, ⌘E uses the selection, ⌘J jumps to it")
def _(c):
    for word in ("FINDME", "OTHER", "FINDME", "FINDME"):
        c.say(word, settle=0.5)
    c.until(lambda s: find_lines(c, "FINDME", 3, s), "expected the word printed three times")
    rows = find_lines(c, "FINDME", 3)
    c.bridge.call("find", text="findme")
    c.until(lambda s: c.pane(s)["find"].get("matchLine") == rows[2], "expected the search to start nearest the prompt")
    # Previous is ⇧⌘G on the Mac, Ctrl+Shift+H elsewhere (Ptyxis's keys); Next is ⌘G or Ctrl+Shift+G.
    press(c, "G" if c.system == "mac" else "H", mods=shortcut(c, ["command", "shift"], ["ctrl", "shift"]))
    c.until(lambda s: c.pane(s)["find"].get("matchLine") == rows[1], "expected ⇧⌘G to go to the previous match")
    press(c, "G", mods=shortcut(c, ["command"], ["ctrl", "shift"]))
    c.until(lambda s: c.pane(s)["find"].get("matchLine") == rows[2], "expected ⌘G to go to the next match")
    press(c, "Escape")
    c.until(lambda s: not c.pane(s)["find"]["shown"], "expected Esc to close the find bar")
    # ⌘E: the selected word becomes the search, and the selection is the current match.
    select_word(c, "OTHER")
    press(c, "E", mods=shortcut(c, ["command"], ["ctrl", "alt"]))
    s = c.until(lambda s: c.pane(s)["find"]["shown"] and c.pane(s)["find"]["text"] == "OTHER",
                "expected ⌘E to search for the selected word")
    c.expect(c.pane(s)["find"].get("matchLine") == c.pane(s)["selectionLine"], "expected the selection to be the current match")
    press(c, "Escape")


@test("B19", "⌘J scrolls the selection back into view")
def _(c):
    # One command prints the word and then enough lines to push it into the scrollback (typing would clear a selection).
    c.run("echo JU\"\"MPME; seq 1 60", "echo JU^MPME & for /l %i in (1,1,60) do @echo %i", settle=2)
    c.until(lambda s: c.pane(s)["history"] > 5 and screen_row(c, "JUMPME", s) is None, "expected the word scrolled out of sight")
    for _ in range(80):
        if screen_row(c, "JUMPME") is not None:
            break
        c.bridge.call("mouse", kind="wheel", row=3, column=3, delta=1)
        time.sleep(0.08)
    select_word(c, "JUMPME")
    for _ in range(80):
        if c.pane()["scrolledBack"] == 0:
            break
        c.bridge.call("mouse", kind="wheel", row=3, column=3, delta=-1)
        time.sleep(0.08)
    s = c.until(lambda s: c.pane(s)["scrolledBack"] == 0 and c.pane(s)["selectionLine"] is not None, "expected the view back at the bottom with the word still selected")
    c.expect(screen_row(c, "JUMPME", s) is None, "the selected word is still in view at the bottom")
    press(c, "J", mods=shortcut(c, ["command"], ["ctrl", "shift"]))
    c.until(lambda s: screen_row(c, "JUMPME", s) is not None, "expected ⌘J to scroll the selected word into view")


@test("B20", "Select None clears the selection")
def _(c):
    c.say("SELECTME")
    select_word(c, "SELECTME")
    c.expect("Select None" in [i["title"] for i in c.context_menu()], "the right-click menu has no Select None")
    if c.system == "mac":
        press(c, "A", mods=["command", "shift"])
    else:
        c.command("select-none")
    c.until(lambda s: c.pane(s)["selectionLine"] is None, "expected Select None to clear the selection")


@test("B21", "A short \"Copied\" notice when text is copied")
def _(c):
    c.say("COPYNOTE")
    select_word(c, "COPYNOTE")
    c.app.set_clipboard(text="")
    press(c, "C", mods=shortcut(c, ["command"], ["ctrl", "shift"]), settle=0.3)
    c.until(lambda s: c.window(s)["notice"] == "Copied to clipboard", "expected a Copied to clipboard notice")
    c.expect(c.app.clipboard()["text"] == "COPYNOTE", f"the clipboard holds {c.app.clipboard()['text']!r}")
    c.until(lambda s: c.window(s)["notice"] is None, "expected the notice to go away after a moment", timeout=5)


@test("T14", "Close Other Tabs asks while another tab runs a program, then keeps only this tab")
def _(c):
    c.command("new-tab", settle=1.2)
    c.say("KEEPME")
    c.command("new-tab", settle=1.2)
    c.run("sleep 30", "ping -n 31 127.0.0.1 >nul", settle=1.5)
    c.command("tab-2")
    c.command("close-other-tabs", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected a question while the third tab runs a program")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() == "cancel"))
    c.until(lambda s: len(c.tabs(s)) == 3, "expected Cancel to keep every tab")
    c.command("close-other-tabs", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected the question again")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"))
    c.until(lambda s: len(c.tabs(s)) == 1 and "KEEPME" in c.text(s), "expected only the tab with KEEPME left")


@test("T15", "Duplicate Tab opens the same folder and profile beside the tab")
def _(c):
    folder = os.path.join(c.app.home, "dup folder")
    os.makedirs(folder, exist_ok=True)
    c.run(f"cd '{folder}'", f'cd /d "{folder}"', settle=1)
    c.command("new-tab", settle=1.2)
    c.command("tab-1")
    c.command("duplicate-tab", settle=2)
    s = c.until(lambda s: len(c.tabs(s)) == 3, "expected a third tab")
    names = [t["name"] for t in c.tabs(s)]
    c.expect(c.tab(s)["name"] == names[1], f"the duplicate isn't next to the first tab: {names}, selected {c.tab(s)['name']}")
    c.pwd()
    # cmd prints an empty line after the folder, so look at the last few lines.
    c.until(lambda s: any("dup folder" in line for line in c.text(s).splitlines()[-3:]),
            "expected the duplicate to start in the same folder")
    c.expect(c.pane()["profile"] == c.tabs()[0]["panes"][0]["profile"], "the duplicate has another profile")


@test("T15", "Duplicate Tab of a connected tab connects to the same host")
def _(c):
    account, s = connect_test_host(c)
    expect_connected(c, account, s)
    c.command("duplicate-tab", settle=2)
    deadline = time.time() + 30
    while time.time() < deadline:
        s = c.state()
        text = c.text(s)
        if "(yes/no" in text.splitlines()[-1:][0] if text.splitlines() else False:
            c.type("yes" + c.app.enter, settle=1)
        elif text.rstrip().lower().endswith("password:"):
            c.type(account["password"] + c.app.enter, settle=2)
        elif connection(c, s).get("state") == "connected" and logged_in(c, account, s):
            break
        time.sleep(0.5)
    s = c.state()
    c.expect(len(c.tabs(s)) == 2, f"expected two tabs, saw {len(c.tabs(s))}")
    expect_connected(c, account, s)


@test("M10", "Shell menu: Use Option as Meta Key and Allow Mouse Reporting")
def _(c):
    titles = menu_titles(c, "Shell")
    for title in (meta_item(c), "Allow Mouse Reporting"):
        c.expect(title in titles, f"the Shell menu has no {title}")
    was = c.pane()["optionAsMeta"]
    c.command("option-as-meta")
    c.until(lambda s: c.pane(s)["optionAsMeta"] == (not was), "expected the menu item to switch Option as Meta")
    c.command("option-as-meta")
    # A program asks for the mouse; a double-click goes to it, not to a selection.
    posix_shell(c)
    c.type("echo MO\"\"USEME; printf '\\033[?1000h'\r", settle=1.5)
    c.until(lambda s: screen_row(c, "MOUSEME", s) is not None, "expected MOUSEME on screen")
    row = screen_row(c, "MOUSEME")
    double_click(c, row, 1)
    c.expect(c.pane()["selectionLine"] is None, "a double-click selected text while the program had the mouse")
    if c.system == "mac":
        press(c, "R", mods=["command"])
    else:
        c.command("mouse-reporting")
    double_click(c, row, 1)
    c.until(lambda s: c.pane(s)["selectionLine"] is not None, "expected a double-click to select once mouse reporting was off")
    c.type("printf '\\033[?1000l'\r", settle=1)


@test("B22", "Ctrl+wheel (⌘+wheel on the Mac) zooms")
def _(c):
    base = c.pane()["fontSize"]
    c.bridge.call("mouse", kind="wheel", row=3, column=3, delta=1, command=True)
    c.until(lambda s: c.pane(s)["fontSize"] == base + 1, "expected a notch of the wheel with ⌘/Ctrl to make the text bigger")
    c.bridge.call("mouse", kind="wheel", row=3, column=3, delta=-1, command=True)
    c.until(lambda s: c.pane(s)["fontSize"] == base, "expected a notch the other way to make it smaller")
    c.expect(c.pane()["scrolledBack"] == 0, "the wheel scrolled the terminal as well as zooming")


@test("R15", "Copy on select, as an option")
def _(c):
    p = open_settings(c, "Terminal")
    p.require(("Copy text when it's selected", "toggle"))
    c.expect(p.value("Copy text when it's selected") is False, "copy on select is on by default")
    p.set("Copy text when it's selected", True)
    c.until(lambda s: s["settings"]["copyOnSelect"], "expected the setting to turn on")
    p.finish()
    c.app.set_clipboard(text="")
    c.say("AUTOCOPY")
    select_word(c, "AUTOCOPY")
    c.until(lambda s: c.app.clipboard()["text"] == "AUTOCOPY", "expected selecting to copy the word")


@test("R16", "Right-click pastes, as an option")
def _(c):
    p = open_settings(c, "Terminal")
    p.require(("Right-click pastes", "toggle"))
    c.expect(p.value("Right-click pastes") is False, "right-click paste is on by default")
    p.set("Right-click pastes", True)
    c.until(lambda s: s["settings"]["rightClickPastes"], "expected the setting to turn on")
    p.finish()
    c.app.set_clipboard(text='echo RC""PASTED' if c.app.shell == "posix" else "echo RC^PASTED")
    for kind in ("down", "up"):
        c.bridge.call("mouse", kind=kind, row=1, column=5, button="secondary")
        time.sleep(0.1)
    c.type(c.app.enter, settle=1.2)
    c.until(lambda s: "RCPASTED" in c.text(s).splitlines(), "expected a right-click to paste the clipboard")


@test("B23", "Paste Selection (⇧⌘V; Shift+Insert elsewhere) types the selected text without copying it")
def _(c):
    word = "pwd" if c.app.shell == "posix" else "cd"
    c.run("echo p\"\"wd", "echo c^d", settle=1)
    select_word(c, word)
    c.app.set_clipboard(text="NOT THIS")
    press(c, "V" if c.system == "mac" else "Insert", mods=["command", "shift"] if c.system == "mac" else ["shift"], settle=1)
    c.until(lambda s: c.text(s).splitlines()[-1].strip().endswith(f"$ {word}"), "expected the selected word typed at the prompt")
    c.expect(c.app.clipboard()["text"] == "NOT THIS", "Paste Selection changed the clipboard")
    c.type(c.app.enter, settle=0.5)


@test("T16", "A tab takes its name from the title its shell sets, and goes back to its number without one")
def _(c):
    c.until(lambda s: c.tab(s)["name"] == "Terminal 1", "expected a shell that set no title to leave the tab as Terminal 1")
    c.run(r"printf '\033]0;Build Logs\007'", "title Build Logs", settle=1)
    c.until(lambda s: c.tab(s)["name"] == "Build Logs", "expected the tab named after the shell's title")
    if c.app.shell == "posix":
        c.run(r"printf '\033]0;\007'", settle=1)
        c.until(lambda s: c.tab(s)["name"] == "Terminal 1", "expected an empty title to give the tab its number back")
    c.run(r"printf '\033]0;Build Logs\007'", "title Build Logs", settle=1)
    c.command("rename-tab", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected the Rename dialog")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"), ["Mine"])
    c.until(lambda s: c.tab(s)["name"] == "Mine", "expected a name you gave to win over the shell's title")


# A program that reads one line and shows it with its control characters visible: `cat -v` on the Mac and Linux,
# Python's ascii() on Windows.
def show_input_line(c):
    c.run("cat -v", 'python -c "print(ascii(input()))"', settle=1.5)


def posix_shell(c):
    """Makes sure the tab runs a POSIX shell: on Windows it logs in to the test host. Windows' console layer keeps
    a local program's requests for the mouse or bracketed paste to itself, so the terminal never sees them."""
    if c.app.shell != "posix":
        account, s = connect_test_host(c)
        expect_connected(c, account, s)


@test("B24", "A drop is sent as a bracketed paste when the program asks for one")
def _(c):
    path = os.path.join(c.app.home, "dropped.txt")
    open(path, "w").close()
    posix_shell(c)
    c.type("printf '\\033[?2004h'; cat -v\r", settle=1.2)
    c.bridge.call("drop", paths=[path])
    time.sleep(0.6)
    c.type("\r", settle=1.2)
    c.until(lambda s: any("^[[200~" in line and "dropped.txt" in line and "^[[201~" in line for line in c.text(s).splitlines()),
            "expected the dropped path between the bracketed-paste marks")
    c.type("\x03", settle=0.5)
    c.type("printf '\\033[?2004l'\r", settle=0.5)


@test("B25", "Esc and other control characters are taken out of pasted text")
def _(c):
    show_input_line(c)
    # An Esc would start a key sequence and a Ctrl+C would stop the program; Tab and the text around them stay.
    c.app.set_clipboard(text="SAFE\x1b[31mRED\x03\x7fEND")
    c.command("paste", settle=0.8)
    c.type(c.app.enter, settle=1.2)
    shown = "SAFE[31mREDEND"
    c.until(lambda s: any(line.strip().strip("'") == shown for line in c.text(s).splitlines()),
            f"expected the program to read {shown} with no control characters")
    if c.app.shell == "posix":
        c.type("\x03", settle=0.5)


def osc52(c, text):
    """Has a program in the tab ask to put `text` on the clipboard (OSC 52), as vim or tmux do over ssh."""
    if c.app.shell == "posix":
        c.run(f"printf '\\033]52;c;%s\\007' \"$(printf '{text}' | base64)\"", settle=1)
    else:
        c.run(None, f"python -c \"import base64,sys;sys.stdout.write(chr(27)+']52;c;'+base64.b64encode(b'{text}').decode()+chr(7))\"", settle=2)


@test("B26", "A program setting the clipboard (OSC 52) asks first; Always Allow in This Tab stops the asking")
def _(c):
    question = "Let a program set the clipboard?"
    asking = lambda s: next((d for d in s.get("dialogs") or [] if d.get("heading") == question), None)
    c.app.set_clipboard(text="BEFORE")
    osc52(c, "FIRST ASK")
    s = c.until(asking, "expected a question before the program sets the clipboard")
    c.expect("FIRST ASK" in asking(s).get("text", ""), f"the question doesn't show what would be copied: {asking(s)!r}")
    c.expect(asking(s).get("default") == "Don't Allow", "Don't Allow isn't the default answer")
    c.answer("Don't Allow", heading=question)
    c.expect(c.app.clipboard()["text"] == "BEFORE", "the clipboard changed although the program wasn't allowed")
    osc52(c, "SECOND ASK")
    c.until(asking, "expected the question again")
    c.answer("Allow", heading=question)
    c.until(lambda s: c.app.clipboard()["text"] == "SECOND ASK", "expected Allow to set the clipboard")
    osc52(c, "THIRD ASK")
    c.until(asking, "expected the question again after a one-time Allow")
    c.answer("Always Allow in This Tab", heading=question)
    c.until(lambda s: c.app.clipboard()["text"] == "THIRD ASK", "expected Always Allow to set the clipboard")
    osc52(c, "NO ASK")
    c.until(lambda s: c.app.clipboard()["text"] == "NO ASK" and not asking(s), "expected this tab to set the clipboard without asking now")
    # Another tab still asks.
    c.command("new-tab", settle=1.5)
    osc52(c, "OTHER TAB")
    c.until(asking, "expected a new tab to ask again")
    c.answer("Don't Allow", heading=question)


@test("B27", "A double-click selects a word as Ptyxis does: a,b whole, foo;bar split")
def _(c):
    c.run("echo 'WORD,PART;REST'", "echo WORD,PART;REST", settle=1)
    c.until(lambda s: screen_row(c, "WORD,PART;REST", s) is not None, "expected the line on screen")
    row = screen_row(c, "WORD,PART;REST")
    for column, word in ((1, "WORD,PART"), (11, "REST")):
        double_click(c, row, column)
        c.until(lambda s: c.pane(s)["selectionLine"] is not None, "expected a double-click to select")
        c.command("copy", settle=0.6)
        c.until(lambda s: c.app.clipboard()["text"] == word, f"expected a double-click at column {column} to select {word}")


@test("B28", "On Linux, selecting text makes it the primary selection, and a middle-click pastes it")
def _(c):
    c.only("linux", reason="the primary selection and middle-click paste are Linux's, as in Ptyxis and xterm")
    c.app.set_clipboard(text="NOT THE CLIPBOARD")
    c.run("echo PRI\"\"MARY", settle=1)
    select_word(c, "PRIMARY")
    c.until(lambda s: c.app.clipboard().get("primary") == "PRIMARY", "expected selecting a word to make it the primary selection")
    c.expect(c.app.clipboard()["text"] == "NOT THE CLIPBOARD", "selecting changed the clipboard")
    c.type("echo ", settle=0.3)
    for kind in ("down", "up"):
        c.bridge.call("mouse", kind=kind, row=1, column=5, button="middle")
        time.sleep(0.1)
    time.sleep(0.5)
    c.until(lambda s: c.text(s).splitlines()[-1].strip().endswith("$ echo PRIMARY"), "expected a middle-click to paste the primary selection")
    c.type(c.app.enter, settle=0.5)


@test("B29", "Secure Keyboard Entry stays on when the app is opened again, as in Terminal.app")
def _(c):
    c.only("mac", reason="a macOS feature")
    settings = lambda: c.state()["settings"]
    c.expect(not settings().get("secureKeyboardEntry"), "expected Secure Keyboard Entry off at first")
    c.command("secure-keyboard-entry")
    c.until(lambda s: s["settings"].get("secureKeyboardEntry") and s["settings"].get("systemSecureInput"),
            "expected Secure Keyboard Entry on, and macOS to report secure input")
    c.relaunch()
    c.until(lambda s: s["settings"].get("secureKeyboardEntry") and s["settings"].get("systemSecureInput"),
            "expected Secure Keyboard Entry still on after opening the app again")
    c.command("secure-keyboard-entry")
    c.until(lambda s: not s["settings"].get("secureKeyboardEntry") and not s["settings"].get("systemSecureInput"),
            "expected the menu item to turn it off again")


@test("B30", "On Linux the zoom is kept per tab, as in Ptyxis, and session restore keeps it")
def _(c):
    c.only("linux", reason="Linux keeps the zoom per tab, as Ptyxis does; the Mac and Windows keep it in the profile")
    base = c.pane()["fontSize"]
    c.command("zoom-in")
    c.until(lambda s: c.pane(s)["fontSize"] == base + 1, "expected Bigger to zoom the tab in")
    c.command("new-tab", settle=1.5)
    c.until(lambda s: len(c.tabs(s)) == 2 and c.pane(s)["fontSize"] == base + 1, "expected a new tab to start at the current tab's zoom")
    c.command("zoom-out"); c.command("zoom-out")
    c.until(lambda s: c.pane(s)["fontSize"] == base - 1, "expected Smaller twice to zoom the second tab out")
    c.command("tab-1", settle=1)
    c.until(lambda s: c.pane(s)["fontSize"] == base + 1, "expected the first tab to keep its own zoom")
    snapshot = c.bridge.call("session-snapshot")
    c.bridge.call("session-open", windows=snapshot)
    s = c.until(lambda s: len(s["windows"]) == 2 and len(c.tabs(s)) == 2, "expected the session reopened in a second window", timeout=10)
    sizes = [t["panes"][0]["fontSize"] for t in c.tabs(s)]
    c.expect(sizes == [base + 1, base - 1], f"expected session restore to keep each tab's zoom, saw {sizes}")
    c.command("zoom-reset")
    c.until(lambda s: c.pane(s)["fontSize"] == base, "expected Default to clear the tab's zoom")


@test("T17", "Undo Close Tab reopens the last closed tab where it was, with its name, folder and splits")
def _(c):
    folder = os.path.join(c.app.home, "undo folder")
    os.makedirs(folder, exist_ok=True)
    c.run(f"cd '{folder}'", f'cd /d "{folder}"', settle=1)
    c.command("rename-tab", settle=1.2)
    s = c.until(lambda s: s.get("dialogs"), "expected the Rename dialog")
    c.answer(next(r for r in s["dialogs"][0]["responses"] if r.lower() != "cancel"), ["Closed Tab"])
    c.command("split-vertical", settle=1.5)
    c.command("new-tab", settle=1.5)
    c.command("close-other-tabs", settle=1.5)
    c.until(lambda s: len(c.tabs(s)) == 1 and c.tabs(s)[0]["name"] != "Closed Tab", "expected Close Other Tabs to close the renamed tab")
    c.probe("undo-close-tab")
    c.command("undo-close-tab", settle=2)
    s = c.until(lambda s: len(c.tabs(s)) == 2, "expected Undo Close Tab to bring the tab back")
    tabs = c.tabs(s)
    c.expect(tabs[0]["name"] == "Closed Tab", f"expected the tab back in its place with its name, saw {[t['name'] for t in tabs]}")
    c.expect(c.tab(s)["name"] == "Closed Tab", "expected the reopened tab selected")
    c.expect(len(tabs[0]["panes"]) == 2, f"expected the closed tab's split back, saw {len(tabs[0]['panes'])} panes")
    c.pwd()
    c.until(lambda s: any(l.strip().endswith("undo folder") for l in c.text(s).splitlines()), "expected the tab back in its folder")
    c.probe("undo-close-tab", enabled=False)


@test("T18", "Pin Tab keeps a tab at the start of the strip, and Close Other Tabs spares it, as in Ptyxis")
def _(c):
    c.command("new-tab", settle=1.2)
    c.command("new-tab", settle=1.2)
    c.say("PINNED")
    c.command("pin-tab")
    s = c.until(lambda s: c.tabs(s)[0]["pinned"], "expected Pin Tab to move the tab to the start of the strip")
    c.expect("PINNED" in c.text(s) and c.tab(s)["pinned"], "expected the pinned tab to stay selected")
    c.command("tab-3")
    c.command("move-tab-left")
    c.command("move-tab-left", settle=0.6)
    c.until(lambda s: c.tabs(s)[0]["pinned"], "expected a tab not to move in front of a pinned tab")
    c.command("close-other-tabs", settle=1.5)
    s = c.until(lambda s: len(c.tabs(s)) == 2, "expected Close Other Tabs to keep the pinned tab")
    c.expect(c.tabs(s)[0]["pinned"] and not c.tabs(s)[1]["pinned"], f"expected the pinned tab first, saw {c.tabs(s)}")
    snapshot = c.bridge.call("session-snapshot")
    c.expect(snapshot[0]["tabs"][0].get("pinned") is True, f"expected session restore to keep the pin, saw {snapshot[0]['tabs'][0]}")
    c.command("tab-1")
    c.command("pin-tab")
    c.until(lambda s: not any(t["pinned"] for t in c.tabs(s)), "expected the menu item to unpin the tab")


@test("B31", "An Option-drag (Ctrl-drag on Linux and Windows) selects a rectangle, as in Ptyxis and Terminal.app")
def _(c):
    c.run("printf 'ABCD\\nEFGH\\n'", "echo ABCD& echo EFGH", settle=1)
    c.until(lambda s: screen_row(c, "EFGH", s), "expected the two lines on screen")
    row = screen_row(c, "EFGH")
    key = {"alt": True} if c.system == "mac" else {"ctrl": True}
    c.bridge.call("mouse", kind="down", row=row - 1, column=1, **key)
    time.sleep(0.1)
    c.bridge.call("mouse", kind="move", row=row - 1, column=2, **key)
    time.sleep(0.1)
    c.bridge.call("mouse", kind="move", row=row, column=2, **key)
    time.sleep(0.1)
    c.bridge.call("mouse", kind="up", row=row, column=2, **key)
    time.sleep(0.4)
    c.until(lambda s: c.pane(s)["selectionLine"] is not None, "expected the drag to select")
    c.command("copy", settle=0.6)
    text = c.app.clipboard()["text"]
    c.expect(text.replace("\r\n", "\n").split("\n") == ["BC", "FG"], f"expected the rectangle BC / FG copied, saw {text!r}")


def triple_click(c, row, column):
    for kind in ("down", "up") * 3:
        c.bridge.call("mouse", kind=kind, row=row, column=column)
        time.sleep(0.05)
    time.sleep(0.6)


@test("B32", "Copy as HTML, Paste Escaped Selection and Advanced Paste, as in Ptyxis and iTerm2")
def _(c):
    c.run("printf '\\033[31mRED\\033[0m TEXT\\n'", "python -c \"print('\\x1b[31mRED\\x1b[0m TEXT')\"", settle=1)
    c.until(lambda s: screen_row(c, "RED TEXT", s), "expected the red word on screen")
    row = screen_row(c, "RED TEXT")
    double_click(c, row, 1)
    c.command("copy-as-html", settle=0.6)
    board = c.app.clipboard()
    c.expect(board["text"] == "RED", f"expected Copy as HTML to keep the plain text beside the HTML, saw {board['text']!r}")
    html = board.get("html") or ""
    c.expect("<pre" in html and ">RED</span>" in html and "color:#" in html, f"expected the word in a colored span, saw {html!r}")
    # Paste Escaped Selection types the selected line quoted, so the shell prints it as it is.
    literal = "a&b %x% (y)"
    c.run(f"printf '%s\\n' '{literal}'", "echo a^&b %x% (y)", settle=1)
    c.until(lambda s: screen_row(c, literal, s), "expected the line on screen")
    row = screen_row(c, literal)
    triple_click(c, row, 0)
    c.type("printf '%s\\n' " if c.app.shell == "posix" else "echo ", settle=0.4)
    c.command("paste-escaped-selection", settle=0.6)
    c.type(c.app.enter, settle=1.2)
    c.until(lambda s: [l.strip() for l in c.text(s).splitlines()].count(literal) >= 2, "expected Paste Escaped Selection to keep the line literal")
    # Advanced Paste shows the clipboard's text to change before it's typed.
    c.app.set_clipboard(text="echo BEFORE")
    c.command("advanced-paste", settle=0.8)
    s = c.until(lambda s: has_dialog(s, "Advanced Paste"), "expected Advanced Paste to show the text")
    c.expect("echo BEFORE" in s["dialogs"][0].get("text", ""), f"expected the clipboard's text in it, saw {s['dialogs'][0]}")
    c.answer("Paste", ['echo AFT""ER' if c.app.shell == "posix" else "echo AFT^ER"], heading="Advanced Paste")
    c.type(c.app.enter, settle=1.2)
    c.until(lambda s: "AFTER" in [l.strip() for l in c.text(s).splitlines()], "expected the changed text pasted")


@test("B33", "A paste with line breaks is shown first, to check or change, as in MobaXterm")
def _(c):
    c.app.set_clipboard(text="echo L1\necho L2\n")
    c.command("paste", settle=0.8)
    s = c.until(lambda s: has_dialog(s, "Paste 2 lines?"), "expected a paste with line breaks to ask first")
    c.answer("Cancel", heading="Paste 2 lines?")
    time.sleep(0.6)
    c.expect("echo L1" not in c.text(), "expected Cancel to paste nothing")
    c.command("paste", settle=0.8)
    c.until(lambda s: has_dialog(s, "Paste 2 lines?"), "expected the question again")
    c.answer("Paste", ['echo CHAN""GED' if c.app.shell == "posix" else "echo CHAN^GED"], heading="Paste 2 lines?")
    # A shell with bracketed paste (bash 5 on Linux) waits for Return after a pasted line break anyway.
    c.type(c.app.enter, settle=1)
    c.until(lambda s: "CHANGED" in [l.strip() for l in c.text(s).splitlines()], "expected the changed text pasted and run")
    p = open_settings(c, "Terminal")
    p.require(("Ask before pasting several lines", "toggle"))
    c.expect(p.value("Ask before pasting several lines") is True, "expected the question on by default")
    p.set("Ask before pasting several lines", False)
    c.until(lambda s: not s["settings"]["askBeforeMultilinePaste"], "expected the setting to turn off")
    p.finish()
    c.app.set_clipboard(text='echo NO""ASK1\necho NO""ASK2\n' if c.app.shell == "posix" else "echo NO^ASK1\r\necho NO^ASK2\r\n")
    c.command("paste", settle=1.5)
    c.expect(not has_dialog(c.state(), "Paste 2 lines?"), "expected no question with the setting off")
    c.type(c.app.enter, settle=1)
    c.until(lambda s: "NOASK2" in [l.strip() for l in c.text(s).splitlines()], "expected the paste typed at once with the setting off")


@test("R17", "Ask before closing skips Terminal's listed programs; When the shell exits: close, close if clean, or keep the tab")
def _(c):
    p = open_settings(c, "Terminal")
    p.require(("When the shell exits", "choice"), ("Except for", "text"))
    c.expect("tmux" in p.value("Except for") and "less" in p.value("Except for"), f"expected Terminal's list by default, saw {p.value('Except for')!r}")
    c.expect(p.value("When the shell exits") == "Close the tab", "expected a tab to close when its shell exits, by default")
    # A listed program (tail; more on Windows) doesn't make closing ask.
    c.command("new-tab", settle=1.2)
    c.run("tail -f /dev/null", "more", settle=1.5)
    c.command("close-tab", settle=1.2)
    c.until(lambda s: len(c.tabs(s)) == 1 and not s.get("dialogs"), "expected closing a tab that runs a listed program not to ask")
    p.set("When the shell exits", "Keep the tab open")
    c.command("new-tab", settle=1.2)
    c.type("exit" + c.app.enter, settle=1.5)
    c.until(lambda s: len(c.tabs(s)) == 2 and "[Process completed]" in c.text(s), "expected the tab kept open with a note after exit")
    p.set("When the shell exits", "Close if the shell exited cleanly")
    c.command("new-tab", settle=1.2)
    c.type("exit 3" + c.app.enter, settle=1.5)
    c.until(lambda s: len(c.tabs(s)) == 3 and "[Process exited with code 3]" in c.text(s), "expected a failed shell's tab kept, with its exit code")
    c.command("new-tab", settle=1.2)
    c.type("exit" + c.app.enter, settle=1.5)
    c.until(lambda s: len(c.tabs(s)) == 3, "expected a clean exit to close the tab")
    p.finish()


@test("B34", "⌘-click (Ctrl+click on Linux and Windows) opens web addresses, file paths and OSC 8 links, and shows the target on hover")
def _(c):
    key = {"command": True, "hold": True}
    link = lambda s: c.pane(s).get("link") or {}
    url = "https://example.com/ht?a=1&b=2"
    c.run(f"printf '%s\\n' 'see {url}.'", f"echo see {url.replace('&', '^&')}.", settle=1)
    c.until(lambda s: screen_row(c, f"see {url}.", s) is not None, "expected the address on screen")
    row = screen_row(c, f"see {url}.")
    c.bridge.call("mouse", kind="move", row=row, column=10)
    s = c.until(lambda s: link(s).get("target") == url, "expected the address found under the pointer")
    c.expect(not link(s).get("shown"), f"expected it not underlined without the key, saw {link(s)}")
    c.bridge.call("mouse", kind="move", row=row, column=12, **key)
    c.until(lambda s: link(s).get("shown"), f"expected the address underlined while the key is held, with its trailing dot left out")
    for kind in ("down", "up"):
        c.bridge.call("mouse", kind=kind, row=row, column=12, **key)
        time.sleep(0.1)
    c.until(lambda s: s.get("opened") == [url], "expected the click to open the address")
    for kind in ("down", "up"):
        c.bridge.call("mouse", kind=kind, row=row, column=12)
        time.sleep(0.1)
    time.sleep(0.5)
    c.expect(c.state().get("opened") == [url], "expected a click without the key not to open it")
    # An OSC 8 link shows its target on hover, without the key.
    c.run("printf '\\033]8;;https://example.com/osc8\\033\\\\OSC8 HERE\\033]8;;\\033\\\\\\n'",
          "python -c \"print('\\x1b]8;;https://example.com/osc8\\x1b\\\\OSC8 HERE\\x1b]8;;\\x1b\\\\')\"", settle=1)
    c.until(lambda s: screen_row(c, "OSC8 HERE", s) is not None, "expected the OSC 8 link's text on screen")
    row = screen_row(c, "OSC8 HERE")
    c.bridge.call("mouse", kind="move", row=row, column=6)
    c.until(lambda s: link(s).get("osc8") and link(s).get("shown") and link(s).get("target") == "https://example.com/osc8",
            "expected the OSC 8 link underlined with its target shown on hover")
    for kind in ("down", "up"):
        c.bridge.call("mouse", kind=kind, row=row, column=1, **key)
        time.sleep(0.1)
    c.until(lambda s: s.get("opened", [])[-1:] == ["https://example.com/osc8"], "expected the click to open the OSC 8 link's target")
    # A path opens when it's on this computer, from the shell's folder; one that isn't there isn't a link.
    folder = os.path.join(c.app.home, "linkdir")
    os.makedirs(os.path.join(folder, "sub"), exist_ok=True)
    open(os.path.join(folder, "sub", "linked.txt"), "w").write("x")
    c.run(f"cd '{folder}'", f'cd /d "{folder}"', settle=1)
    c.run("echo sub/linked.txt:12 sub/missing.txt", settle=1)
    c.until(lambda s: screen_row(c, "sub/linked.txt:12 sub/missing.txt", s) is not None, "expected the paths on screen")
    row = screen_row(c, "sub/linked.txt:12 sub/missing.txt")
    c.bridge.call("mouse", kind="move", row=row, column=22, **key)
    c.until(lambda s: link(s).get("target") == "sub/missing.txt" and not link(s).get("usable") and not link(s).get("shown"),
            "expected a path that isn't there not to be a link")
    c.bridge.call("mouse", kind="move", row=row, column=4, **key)
    c.until(lambda s: link(s).get("usable") and link(s).get("shown"), "expected the file found from the shell's folder, without its line number")
    for kind in ("down", "up"):
        c.bridge.call("mouse", kind=kind, row=row, column=4, **key)
        time.sleep(0.1)
    s = c.until(lambda s: len(s.get("opened", [])) == 3, "expected the click to open the file")
    opened = s["opened"][-1]
    c.expect(os.path.exists(opened) and os.path.samefile(opened, os.path.join(folder, "sub", "linked.txt")), f"expected the file itself opened, saw {opened!r}")


@test("B35", "Return marks the line; ⌘↑/⌘↓ (Ctrl+Shift+↑/↓ on Linux and Windows) jump between marks; Select Last Command and Clear to Previous Mark, as in Terminal.app")
def _(c):
    def enter(line):
        c.type(line, settle=0.3)
        c.bridge.call("keys", keys=["Enter"])
        time.sleep(1.0)
    seq = "seq 1 60" if c.app.shell == "posix" else "for /l %i in (1,1,60) do @echo %i"
    # Keys reach a terminal in the front window only.
    c.bridge.call("window-focus", on=True)
    enter("echo MARK1")
    enter("echo MARK2")
    enter(seq)
    c.until(lambda s: c.pane(s)["marks"] == 3 and "60" in [l.strip() for l in c.text(s).splitlines()], "expected each Return to mark its line")
    jump = (["command"], "ArrowUp", "ArrowDown") if c.system == "mac" else (["ctrl", "shift"], "ArrowUp", "ArrowDown")
    keys = lambda key: c.bridge.call("keys", keys=[key], modifiers=jump[0])
    keys(jump[1])
    c.until(lambda s: c.pane(s)["topRow"].endswith(seq), "expected the key to scroll the last command's line to the top")
    keys(jump[1])
    c.until(lambda s: c.pane(s)["topRow"].endswith("echo MARK2"), "expected it again to go to the command before")
    c.command("next-mark", settle=0.5)
    c.until(lambda s: c.pane(s)["topRow"].endswith(seq), "expected Jump to Next Mark to go forward")
    keys(jump[2])
    c.until(lambda s: c.pane(s)["scrolledBack"] == 0, "expected the key past the last mark to go back to the bottom")
    c.command("select-last-command", settle=0.6)
    selected = c.bridge.call("mouse", kind="read")["selection"].replace("\r\n", "\n").rstrip("\n").split("\n")
    c.expect(selected[0].rstrip().endswith(seq) and selected[-1].strip() == "60", f"expected the command and its output selected, saw {selected[:2]}…{selected[-2:]}")
    c.command("clear-to-previous-mark", settle=0.8)
    s = c.state()
    lines = [l.strip() for l in c.text(s).splitlines()]
    c.expect("60" not in lines and not any(l.endswith(seq) for l in lines), f"expected the last command and its output gone, saw {lines[-4:]}")
    # cmd puts a blank line after each command's output.
    shown = [l for l in lines if l]
    c.expect(shown[-2:-1] == ["MARK2"] and shown[-1].startswith("$"), f"expected the output before it to run into the prompt, saw {lines[-4:]}")
    c.expect(c.pane(s)["marks"] == 2, f"expected the cleared command's mark gone, saw {c.pane(s)['marks']}")


@test("B36", "Print… prints the whole session, scrollback included, as pages through the system's print service")
def _(c):
    c.run("seq 1 400", "for /l %i in (1,1,400) do @echo %i", settle=3)
    c.until(lambda s: "400" in [l.strip() for l in c.text(s).splitlines()], "expected the 400 lines", timeout=20)
    path = os.path.join(c.app.home, "printed.pdf")
    c.bridge.call("choose-file", path=path)
    c.command("print", settle=1)
    s = c.until(lambda s: c.window(s).get("printedPages") or s.get("dialogs"), "expected the pages printed", timeout=60)
    c.expect(not s.get("dialogs"), f"expected no error, saw {s.get('dialogs')}")
    pages = c.window(s)["printedPages"]
    c.expect(4 <= pages <= 10, f"expected 400 rows on 4 to 10 pages, saw {pages}")
    # Windows' spooler writes the file a little later.
    deadline = time.time() + 30
    while time.time() < deadline and not (os.path.exists(path) and os.path.getsize(path) > 10000):
        time.sleep(0.5)
    c.expect(os.path.exists(path) and open(path, "rb").read(5) == b"%PDF-", "expected the print job's PDF")
    c.expect(os.path.getsize(path) > 10000, f"expected pages with text in them, saw {os.path.getsize(path)} bytes")
    if c.system == "mac":
        # The page in its place on the paper: half an inch above the first line, not moved by the printer's margins.
        import png
        picture = os.path.join(c.app.home, "printed.png")
        subprocess.run(["sips", "-s", "format", "png", path, "--out", picture], check=True, capture_output=True)
        p = png.Picture(picture)
        ink = [y for y in range(p.height // 2) if any(sum(p.pixel(x, y)) < 500 for x in range(20, p.width - 20))]
        c.notes.append(f"the first line starts {ink[0]} points from the top")
        c.expect(34 <= ink[0] <= 42, f"the first line is {ink[0]} points from the top, not half an inch")
    titles = menu_titles(c, "Shell")
    c.expect("Print…" in titles, f"expected Print… in the Shell menu, saw {titles}")


@test("B37", "Read-Only keeps typing, pastes and drops from the terminal's program, and its badge turns it off")
def _(c):
    c.bridge.call("window-focus", on=True)
    c.say("BEFORE")
    c.command("read-only", settle=0.5)
    c.until(lambda s: c.pane(s)["readOnly"], "expected Read-Only to turn on")
    before = c.text()
    c.bridge.call("keys", text="echo TYPED")
    c.app.set_clipboard(text="echo PASTED")
    c.command("paste", settle=0.6)
    c.bridge.call("drop", paths=[c.app.home])
    time.sleep(1.0)
    c.expect(c.text() == before, f"expected nothing to reach the program, saw {c.text()[len(before):]!r}")
    shell = next(i for i in c.bridge.call("menus")["main"] if i["title"] == "Shell")["items"]
    item = next(i for i in shell if i["title"] == "Read-Only")
    c.expect(item["checked"] is True, f"expected the menu item ticked, saw {item}")
    # The program still prints, and another pane isn't affected.
    c.command("split-vertical", settle=1.5)
    c.say("OTHERPANE")
    c.command("next-pane", settle=0.5)
    c.until(lambda s: c.pane(s)["readOnly"], "expected the first pane still read-only")
    c.command("read-only", settle=0.5)
    c.until(lambda s: not c.pane(s)["readOnly"], "expected the command to turn it off again")
    c.say("AFTER")


@test("B38", "The terminal inspector shows what the focused terminal runs and how it's set up, as it changes")
def _(c):
    c.command("inspector", settle=1)
    s = c.until(lambda s: c.window(s).get("inspector"), "expected the inspector to open")
    c.expect("Terminal Inspector" in s["toplevels"], f"expected its own window, saw {s['toplevels']}")
    shown = c.window(s)["inspector"]
    pane = c.pane(s)
    c.expect(shown["Size"] == f"{pane['columns']} × {pane['rows']}", f"expected the size, saw {shown['Size']}")
    c.expect(shown["Shell process"] == str(pane["pid"]), f"expected the shell's process, saw {shown['Shell process']}")
    c.expect(shown["Running"] == "The shell" and shown["Screen"] == "Main", f"expected the idle shell, saw {shown}")
    look = lambda s: c.window(s).get("inspector") or {}
    c.run("sleep 8", "ping -n 8 127.0.0.1", settle=1)
    c.until(lambda s: look(s)["Running"].startswith(("sleep (", "PING (", "ping (")), "expected the program in front to show")
    c.command("read-only", settle=0.5)
    c.until(lambda s: look(s)["Read-only"] == "On", "expected Read-Only to show")
    c.command("read-only", settle=0.5)
    c.command("new-tab", settle=1.2)
    s = c.until(lambda s: look(s).get("Shell process") == str(c.pane(s)["pid"]), "expected it to follow the current tab")
    c.command("inspector", settle=0.8)
    c.until(lambda s: not c.window(s).get("inspector"), "expected the command to close it")


@test("T19", "Move Tab to New Window moves the tab with everything running in it, as in Ptyxis and MobaXterm")
def _(c):
    c.probe("move-tab-to-new-window", enabled=False)
    c.expect(c.bridge.call("probe", name="move-tab-to-new-window") == "disabled", "expected a window's only tab to stay")
    c.command("new-tab", settle=1.2)
    c.command("split-vertical", settle=1.2)
    c.say("MOVING")
    s = c.state()
    pids = [p["pid"] for p in c.panes(s)]
    c.command("move-tab-to-new-window", settle=1.5)
    s = c.until(lambda s: len(s["windows"]) == 2, "expected a second window")
    old, new = s["windows"]
    c.expect(len(old["tabs"]) == 1 and len(new["tabs"]) == 1, f"expected one tab in each window, saw {len(old['tabs'])} and {len(new['tabs'])}")
    c.expect([p["pid"] for p in new["tabs"][0]["panes"]] == pids, "expected the same shells running in the moved tab")
    c.expect("MOVING" in c.text(s), "expected the moved tab's text")
    c.say("STILLHERE")
    c.command("new-tab", settle=1.2)
    c.until(lambda s: len(s["windows"][1]["tabs"]) == 2, "expected the new window to take tabs of its own")


@test("T20", "Session restore brings back each pane's scrollback and its shell's own history, as in Terminal.app")
def _(c):
    c.bridge.call("keep-session")
    powershell = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
    c.bridge.call("scene-shell", path=powershell if c.system == "windows" else "/bin/bash")
    c.command("new-tab", settle=4)
    c.command("tab-1")
    c.command("close-tab", settle=1.5)
    quoted = lambda word: f"echo {word[:2]}''{word[2:]}" if c.system == "windows" else f"echo {word[:2]}\"\"{word[2:]}"
    c.type(quoted("KEPTONE") + c.app.enter, settle=1.5)
    c.type(quoted("KEPTTWO") + c.app.enter, settle=1.5)
    c.until(lambda s: "KEPTTWO" in [l.strip() for l in c.text(s).splitlines()], "expected the commands run")
    c.command("split-vertical", settle=4)
    c.type(quoted("OTHERPANE") + c.app.enter, settle=2)

    def private(data):
        folder = os.path.join(data, "sessions")
        names = os.listdir(folder)
        c.expect(sum(n.endswith(".scrollback") for n in names) == 2, f"expected a scrollback file for each pane, saw {names}")
        if os.name != "nt":
            modes = {oct(os.stat(os.path.join(folder, n)).st_mode & 0o777) for n in names}
            c.expect(modes == {"0o600"}, f"expected the files readable only by this account, saw {modes}")

    c.relaunch(prepare=private)
    # The scene's shell is chosen at launch; the restored panes run the plain one until it's set again, so reopen once
    # more with the integrated shell for the history.
    s = c.until(lambda s: len(c.panes(s)) == 2, "expected both panes back", timeout=15)
    texts = [p["text"] for p in c.panes(s)]
    for word, text in (("KEPTTWO", texts[0]), ("OTHERPANE", texts[1])):
        lines = [l.strip() for l in text.splitlines()]
        c.expect(word in lines, f"expected {word} in its pane's scrollback, saw {lines}")
        c.expect(any(l.startswith("[Restored ") for l in lines), f"expected the note under it, saw {lines}")
        c.expect(lines.index(word) < next(i for i, l in enumerate(lines) if l.startswith("[Restored ")), "expected the note after what was restored")
    c.expect("OTHERPANE" not in texts[0] and "KEPTTWO" not in texts[1], "expected each pane to have only its own lines")
    snapshot = c.bridge.call("session-snapshot")
    c.bridge.call("scene-shell", path=powershell if c.system == "windows" else "/bin/bash")
    c.bridge.call("session-open", windows=snapshot)
    c.until(lambda s: len(s["windows"]) == 2 and len(c.panes(s)) == 2, "expected the session opened again", timeout=15)
    time.sleep(5)
    before = [l.strip() for l in c.text().splitlines()].count("KEPTTWO")
    c.type("\x1b[A" + c.app.enter, settle=2)
    c.until(lambda s: [l.strip() for l in c.text(s).splitlines()].count("KEPTTWO") == before + 1, "expected ↑ to bring back the first pane's own last command")


@test("S11", "After a cd on the host, the explorer opens in that folder; elsewhere it stays where you left it")
def _(c):
    account, _s = connect_test_host(c)
    path = lambda s: c.tab(s).get("explorer", {}).get("path", "").rstrip("/")
    c.command("toggle-explorer", settle=2)
    c.until(lambda s: path(s) == f"/home/{account['user']}", "expected the explorer in the remote home first", timeout=15)
    c.command("toggle-explorer", settle=0.8)
    c.type("cd /usr/share" + c.app.enter, settle=1.5)
    c.command("toggle-explorer", settle=1)
    c.until(lambda s: path(s) == "/usr/share", "expected the explorer to follow the cd", timeout=15)
    # A folder browsed to stays while the shell hasn't moved.
    c.bridge.call("explorer-go", path="/etc")
    c.until(lambda s: path(s) == "/etc", "expected the explorer to go to /etc", timeout=10)
    c.command("toggle-explorer", settle=0.8)
    c.command("toggle-explorer", settle=4)
    c.expect(path(c.state()) == "/etc", f"expected the explorer where it was left, saw {path(c.state())}")
    # A shell started inside the shell counts too, as it's the one in front.
    c.command("toggle-explorer", settle=0.8)
    c.type("bash --norc" + c.app.enter, settle=1.5)
    c.type("cd /var/log" + c.app.enter, settle=1.5)
    c.command("toggle-explorer", settle=1)
    c.until(lambda s: path(s) == "/var/log", "expected the explorer to follow the shell in front", timeout=15)


@test("R18", "Settings ▸ Shortcuts: a command's keys can be changed, as in Hyper and Ptyxis")
def _(c):
    mac = c.system == "mac"
    held = ["command", "shift"] if mac else ["ctrl", "shift"]
    shown = lambda key: ("⇧⌘" if mac else "Ctrl+Shift+") + key
    page = lambda: {x["label"]: x for x in c.bridge.call("settings-page", page="Shortcuts")["controls"]}
    row = "Main Menu ▸ New Tab"
    press = lambda key, mods=held: (c.bridge.call("keys", window="settings", keys=[key], modifiers=mods), time.sleep(0.8))
    c.bridge.call("window-focus", on=True)
    c.expect(row in page(), f"expected New Tab among the shortcuts, saw {list(page())[:8]}")
    old = page()[row]["value"]
    tabs = len(c.tabs())

    def click(label):
        c.bridge.call("settings-set", page="Shortcuts", label=label, value=None)
        time.sleep(0.5)

    def closed():
        c.bridge.call("close-settings")
        time.sleep(0.5)

    click(row)
    c.expect(page()["Note"]["value"].startswith("Press the new keys"), f"expected the row to listen, saw {page()['Note']}")
    press("A", [])
    c.expect("can't be used" in page()["Note"]["value"], f"expected plain typing refused, saw {page()['Note']}")
    press("O")
    c.expect("Tab Overview" in page()["Note"]["value"], f"expected Tab Overview's keys refused by its name, saw {page()['Note']}")
    c.expect(page()[row]["value"] == old, f"expected {old} kept, saw {page()[row]}")
    press("Y")
    c.expect(page()[row]["value"] == shown("Y"), f"expected {shown('Y')}, saw {page()[row]}")
    closed()
    menu = lambda: next(i for i in c.bridge.call("menus")["main"] if i.get("title") == "New Tab")["shortcut"]
    c.expect(menu() == shown("Y"), f"expected the menu to show {shown('Y')}, saw {menu()}")
    main = lambda key, mods=held: (c.bridge.call("keys", keys=[key], modifiers=mods), time.sleep(1.0))
    main("Y")
    c.until(lambda s: len(c.tabs(s)) == tabs + 1, "expected the new keys to open a tab")
    main("T", ["command"] if mac else held)
    c.expect(len(c.tabs()) == tabs + 1, "expected the old keys to open nothing")
    # It lasts, and Restore Defaults asks before putting everything back.
    c.relaunch()
    c.bridge.call("window-focus", on=True)
    c.expect(menu() == shown("Y"), f"expected {shown('Y')} after a relaunch, saw {menu()}")
    tabs = len(c.tabs())
    main("Y")
    c.until(lambda s: len(c.tabs(s)) == tabs + 1, "expected the new keys to work after a relaunch")
    # Keys given to a command without any.
    page()
    click("Shell ▸ Pin Tab")
    press("Y")
    c.expect("New Tab" in page()["Note"]["value"], f"expected the changed keys to count as taken, saw {page()['Note']}")
    press("U")
    closed()
    main("U")
    c.until(lambda s: c.tab(s).get("pinned"), "expected the keys given to Pin Tab to pin the tab")
    page()
    click("Restore Defaults")
    c.expect(page()[row]["value"] == shown("Y"), "expected nothing put back before the answer")
    c.bridge.call("answer", response="Restore")
    time.sleep(0.6)
    c.expect(page()[row]["value"] == old and page()["Shell ▸ Pin Tab"]["value"] == "", f"expected the defaults, saw {page()[row]}")
    closed()


@test("B39", "Ctrl+C and Ctrl+X reach the program on every system")
def _(c):
    c.bridge.call("window-focus", on=True)
    time.sleep(0.5)
    sleep = "ping -n 30 127.0.0.1" if c.system == "windows" else "sleep 30"
    c.type(sleep + c.app.enter, settle=2)
    c.bridge.call("keys", keys=["C"], modifiers=["ctrl"])
    time.sleep(1)
    c.type("echo DO\"\"NE" + c.app.enter if c.system != "windows" else "echo DONE" + c.app.enter, settle=0.5)
    c.until(lambda s: "DONE" in [l.strip().strip('"') for l in c.text(s).splitlines()], "expected Ctrl+C to stop the program")
    if c.system != "windows":
        c.type("cat -v" + c.app.enter, settle=1)
        c.bridge.call("keys", keys=["X"], modifiers=["ctrl"])
        time.sleep(0.5)
        c.type(c.app.enter, settle=0.5)
        c.until(lambda s: "^X" in c.text(s), "expected Ctrl+X to reach the program")
        c.bridge.call("keys", keys=["C"], modifiers=["ctrl"])

@test("B40", "Macros: what's typed is recorded with its pauses, kept encrypted and played again, as in MobaXterm")
def _(c):
    macros = lambda **more: c.bridge.call("macros", **more)
    choose = lambda item: (c.bridge.call("menu", path="Shell ▸ Macros ▸ " + item), time.sleep(0.5))
    items = lambda: [i.get("title") for m in c.bridge.call("menus")["main"] if m.get("title") == "Shell"
                     for sub in m["items"] if sub.get("title") == "Macros" for i in sub["items"]]
    question = "Save the recorded macro?"
    saved = lambda: [r["name"] for r in (macros()["manage"] or {}).get("rows", [])]
    lines = lambda s, word: sum(l.strip().strip('"') == word for l in c.text(s).splitlines())
    word = lambda w: (w[:3] + '""' + w[3:]) if c.system != "windows" else w
    c.bridge.call("window-focus", on=True)
    c.expect("No Macros" in items() and "Start Recording" in items(), f"expected an empty Macros menu, saw {items()}")
    # Nothing typed: nothing to name.
    choose("Start Recording")
    c.expect(macros()["recording"], "expected a recording")
    choose("Stop Recording…")
    c.expect(not macros()["recording"] and not c.state()["dialogs"], "expected an empty recording just to end")

    choose("Start Recording")
    c.bridge.call("keys", text="echo " + word("MACONE"))
    c.bridge.call("keys", keys=["Enter"])
    time.sleep(1.2)
    c.app.set_clipboard(text="echo " + word("MACTWO"))
    c.command("paste", settle=0.5)
    c.bridge.call("keys", keys=["Enter"])
    c.until(lambda s: lines(s, "MACTWO") >= 1, "expected the commands to run while recording")
    choose("Stop Recording…")
    s = c.until(lambda s: has_dialog(s, question), "expected to be asked for a name")
    c.answer("Keep Recording", heading=question)
    c.expect(macros()["recording"], "expected Keep Recording to go on")
    choose("Stop Recording…")
    c.answer("Save", [""], heading=question)
    # First use: the Administrator Password's explanation, then the form.
    c.until(lambda s: has_dialog(s, "Create an Administrator Password"), "expected the first-use explanation before saving")
    c.answer("Create Administrator Password…", heading="Create an Administrator Password")
    c.until(lambda s: has_dialog(s, "Create Administrator Password"), "expected to be asked for a new Administrator Password")
    c.answer("Create Password", ["test-password", "test-password"], heading="Create Administrator Password")
    time.sleep(1.5)
    c.until(lambda s: has_dialog(s, question), "expected an empty name to be refused, keeping the recording")
    c.answer("Save", ["Deploy"], heading=question)
    c.until(lambda s: not s["dialogs"], "expected the macro saved")
    c.expect(not macros()["recording"] and "Deploy" in items(), f"expected Deploy in the menu, saw {items()}")

    # Played again, with its pause: the second line isn't there at once.
    before = (lines(None, "MACONE"), lines(None, "MACTWO"))
    c.bridge.call("menu", path="Shell ▸ Macros ▸ Deploy")
    time.sleep(0.5)
    c.expect(macros()["playing"] == "Deploy" and lines(None, "MACTWO") == before[1], "expected the pause before the second line")
    c.until(lambda s: (lines(s, "MACONE"), lines(s, "MACTWO")) == (before[0] + 1, before[1] + 1), "expected both lines typed again")
    c.until(lambda s: not macros()["playing"], "expected it to end")
    # Esc stops it, and switching tabs doesn't send the rest elsewhere.
    choose("Deploy")
    c.bridge.call("keys", keys=["Escape"])
    c.until(lambda s: not macros()["playing"], "expected Esc to stop it")
    time.sleep(1.5)
    c.expect(lines(None, "MACTWO") == before[1] + 1, "expected the second line not typed after Esc")
    c.type("\x03", settle=0.5)
    c.command("new-tab", settle=2.0)
    c.command("tab-1", settle=0.6)
    c.bridge.call("menu", path="Shell ▸ Macros ▸ Deploy")
    c.command("tab-2", settle=2.5)
    c.expect("MACTWO" not in c.text(), "expected the rest of the macro to stay with its terminal")
    c.command("tab-1", settle=0.6)
    c.until(lambda s: lines(s, "MACTWO") == before[1] + 2, "expected the macro finished in its own tab")

    # Nothing in plain text: the database and the settings.
    data = c.app.data_folder()
    for name in os.listdir(data):
        path = os.path.join(data, name)
        if os.path.isfile(path) and not name.startswith("session"):
            c.expect(b"MACONE" not in open(path, "rb").read().replace(b'""', b""), f"expected nothing readable in {name}")

    # Manage Macros: rename and delete, after a relaunch that locks them.
    c.relaunch()
    c.bridge.call("window-focus", on=True)
    c.expect("Unlock…" in items() and "Deploy" not in items(), f"expected the macros locked after a relaunch, saw {items()}")
    choose("Manage Macros…")
    c.until(lambda s: has_dialog(s, "Unlock Saved Logins"), "expected the Administrator Password asked")
    c.answer("Unlock", ["test-password"], heading="Unlock Saved Logins")
    c.until(lambda s: saved() == ["Deploy"], "expected Deploy listed")
    c.expect(macros()["manage"]["rows"][0]["types"].startswith("2 lines"), f"expected its length, saw {macros()['manage']['rows']}")
    macros(action="select", value="Deploy")
    macros(action="rename")
    macros(action="name", value="Deploy web")
    macros(action="save")
    c.until(lambda s: saved() == ["Deploy web"] and "Deploy web" in items(), "expected the new name in the window and the menu")
    c.bridge.call("menu", path="Shell ▸ Macros ▸ Deploy web")
    c.until(lambda s: lines(s, "MACTWO") >= 1, "expected it to play after a relaunch")
    macros(action="select", value="Deploy web")
    macros(action="delete")
    s = c.until(lambda s: s.get("dialogs"), "expected a question before it's deleted")
    c.expect((s["dialogs"][-1].get("default") or "cancel").lower() == "cancel", "expected Cancel as the default")
    c.answer("Delete")
    c.until(lambda s: saved() == [] and "No Macros" in items(), "expected it gone")


@test("T21", "Tab Overview shows every tab as a small live picture to pick one from, as in Ptyxis")
def _(c):
    c.bridge.call("window-focus", on=True)
    c.say("FIRSTTAB")
    for _i in range(3):
        c.command("new-tab", settle=1.0)
    c.command("tab-1", settle=0.6)
    overview = lambda s: c.window(s).get("overview")
    key = (["command", "shift"], "O") if c.system == "mac" else (["ctrl", "shift"], "O")
    c.bridge.call("keys", keys=[key[1]], modifiers=key[0])
    s = c.until(lambda s: overview(s) and len(overview(s)["cards"]) == 4, "expected the key to show the four tabs")
    c.expect(len(c.panes(s)) == 1, "expected Ctrl+Shift+O not to split any more")
    c.expect(overview(s)["selected"] == 1, f"expected the current tab's card selected, saw {overview(s)['selected']}")
    # Keys move between the cards and reach no terminal.
    before = c.text()
    c.bridge.call("keys", text="hidden typing")
    c.bridge.call("keys", keys=["ArrowRight"])
    c.until(lambda s: overview(s)["selected"] == 2, "expected → to move to the second card")
    c.bridge.call("keys", keys=["ArrowDown"])
    c.until(lambda s: overview(s)["selected"] == 4, "expected ↓ to move to the card below")
    c.bridge.call("keys", keys=["Escape"])
    s = c.until(lambda s: not overview(s), "expected Esc to leave the overview")
    c.expect(c.tabs(s)[0]["selected"] and c.text(s) == before, f"expected the tab as it was, saw {c.text(s)[len(before):]!r}")
    c.command("tab-overview", settle=0.6)
    c.bridge.call("keys", keys=["ArrowRight"])
    c.bridge.call("keys", keys=["Enter"])
    c.until(lambda s: not overview(s) and c.tabs(s)[1]["selected"], "expected Return to go to the second tab")
    c.command("tab-overview", settle=0.8)
    s = c.until(lambda s: overview(s) and overview(s)["cards"], "expected the overview again")
    x, y, w, h = overview(s)["cards"][2]
    c.bridge.call("pointer", kind="click", x=x + w / 2, y=y + h / 2)
    c.until(lambda s: not overview(s) and c.tabs(s)[2]["selected"], "expected a click to go to the third tab")
    c.expect("Tab Overview" in menu_titles(c, "Window"), "expected Tab Overview in the Window menu")
    # Split Horizontally has a key of its own.
    c.bridge.call("keys", keys=["D"], modifiers=["command", "shift"] if c.system == "mac" else ["ctrl", "shift"])
    c.until(lambda s: len(c.panes(s)) == 2, "expected Split Horizontally's key to split")
