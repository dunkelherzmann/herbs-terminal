"""The test copy's windows on the Mac as VoiceOver sees them, and pictures of them, both through Master Control: its
agent on this Mac is the one allowed to read accessibility and the screen. Nothing here moves the pointer, types or
brings a window forward.
"""
import hashlib, json, os, subprocess, tempfile, time

SOURCE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "mac_ax.swift")
MCTL = os.path.expanduser("~/.local/opt/master-control/mctl")


def helper():
    """The compiled reader, rebuilt when its source changes."""
    digest = hashlib.sha256(open(SOURCE, "rb").read()).hexdigest()[:12]
    folder = os.path.join(tempfile.gettempdir(), "herbs-mac-desktop")
    path = os.path.join(folder, f"mac_ax-{digest}")
    if not os.path.exists(path):
        os.makedirs(folder, exist_ok=True)
        subprocess.run(["swiftc", "-O", SOURCE, "-o", path], check=True, capture_output=True)
    return path


def call(tool, **arguments):
    """A Master Control tool on this Mac: its answer, or {"error": why}."""
    done = subprocess.run([MCTL, "call", "master", tool, json.dumps(arguments)], capture_output=True, text=True, timeout=90)
    try:
        return json.loads(done.stdout)
    except ValueError:
        return {"error": (done.stdout + done.stderr).strip()[:300] or "no answer from Master Control"}


def tree(pid, press=None, find=None):
    """Every element of the process's windows, in uia.ps1's shape, after pressing the element `press`. The app starts
    describing its windows when it's first asked, so the first read only wakes it: read again until they're there."""
    for attempt in range(16):
        nodes = read(pid)
        if isinstance(nodes, list) and any("." in n.get("identifier", "") or n.get("identifier") == "terminal" for n in nodes):
            return read(pid, press, find) if press or find else nodes
        time.sleep(0.5)
    return nodes


def read(pid, press=None, find=None):
    argv = [helper(), str(pid)] + (["--press", press] if press else []) + (["--find", find] if find else [])
    answer = call("exec", argv=argv, timeout_s=60)
    try:
        return json.loads(answer["stdout"])
    except (KeyError, ValueError):
        return {"error": f"Master Control: {str(answer)[:300]}"}


def window_picture(number, path):
    """A picture of one window by its number, saved at `path`, wherever it is: Master Control's own screenshot takes
    only what's on the desktop in use, and the tests run on another. True when the picture arrived."""
    call("exec", argv=["/usr/sbin/screencapture", "-x", "-o", f"-l{number}", path], timeout_s=30)
    return os.path.exists(path)
