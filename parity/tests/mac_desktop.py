"""A Mission Control desktop for one GUI test run on the Mac: added before the first test, removed after the last.

The tests' windows go there (the test copy reads HERBS_TEST_SPACE), so the person at the Mac can switch to it and
watch. Adding and removing it opens Mission Control for a moment: ask them first (Master Control `take_over` on
`master`). If it can't be added, the test copy makes a private desktop of its own instead, as before.
"""
import hashlib, json, os, subprocess, sys, tempfile

SOURCE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "mac_desktop.swift")

def helper():
    """The compiled helper, rebuilt when its source changes."""
    digest = hashlib.sha256(open(SOURCE, "rb").read()).hexdigest()[:12]
    folder = os.path.join(tempfile.gettempdir(), "herbs-mac-desktop")
    path = os.path.join(folder, f"mac_desktop-{digest}")
    if not os.path.exists(path):
        os.makedirs(folder, exist_ok=True)
        subprocess.run(["swiftc", "-O", SOURCE, "-o", path], check=True, capture_output=True)
    return path

def add():
    """The new desktop's space number and its place in Mission Control, or (None, why)."""
    try:
        done = subprocess.run([helper(), "add"], capture_output=True, text=True, timeout=30)
    except Exception as error:
        return None, str(error)
    if done.returncode != 0:
        return None, done.stderr.strip()
    return json.loads(done.stdout), ""

def remove(space):
    try:
        done = subprocess.run([helper(), "remove", str(space)], capture_output=True, text=True, timeout=30)
    except Exception as error:
        return str(error)
    return "" if done.returncode == 0 else done.stderr.strip()

def windows(pid):
    """{window number: [desktops it is on]} for a process's windows, or {} if that can't be read."""
    try:
        done = subprocess.run([helper(), "windows", str(pid)], capture_output=True, text=True, timeout=10)
        return json.loads(done.stdout) if done.returncode == 0 else {}
    except Exception:
        return {}

if __name__ == "__main__":
    print(add() if sys.argv[1:] == ["add"] else remove(sys.argv[2]))
