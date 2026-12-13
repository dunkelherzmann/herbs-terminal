"""Talks to the app's test bridge, and starts and stops the test copy.

The bridge is a pair of files in the test copy's private folder: the runner writes `request.json`, the app answers
in `response.json` (`app/src/bridge.rs`). Nothing here touches the user's own app or settings: the test copy's
files live in a temporary folder.
"""
import json, os, platform, shutil, subprocess, tempfile, time


class BridgeError(Exception):
    pass


class Bridge:
    def __init__(self, folder):
        self.folder = folder
        self.next_id = int(time.time() * 1000) % 1_000_000_000

    def call(self, op, timeout=10, **arguments):
        self.next_id += 1
        request = dict(arguments, op=op, id=self.next_id)
        # Closed to other accounts whatever the umask: the app refuses a folder they could write in.
        os.makedirs(os.path.dirname(self.folder), mode=0o700, exist_ok=True)
        os.makedirs(self.folder, exist_ok=True)
        temporary = os.path.join(self.folder, "request.tmp")
        with open(temporary, "w", encoding="utf-8") as f:
            json.dump(request, f)
        # On Windows the swap fails while the app has the previous request open; it lets go within moments.
        for attempt in range(40):
            try:
                os.replace(temporary, os.path.join(self.folder, "request.json"))
                break
            except PermissionError:
                if attempt == 39:
                    raise
                time.sleep(0.05)
        deadline = time.time() + timeout
        path = os.path.join(self.folder, "response.json")
        while time.time() < deadline:
            try:
                with open(path, encoding="utf-8-sig") as f:
                    response = json.load(f)
                if response.get("id") == self.next_id:
                    if not response.get("ok"):
                        raise BridgeError(response.get("error", "failed"))
                    return response.get("result")
            except (OSError, ValueError):
                pass
            time.sleep(0.05)
        raise BridgeError(f"no answer to {op} in {timeout} s (did the app quit?)")


class App:
    """One platform's parity copy with its bridge. Subclasses know how to start and stop it."""
    platform = "?"
    shell = "posix"          # how to type commands: "posix" (sh) or "cmd" (Command Prompt)
    home = ""                # the scene's home folder, where the shell starts
    enter = "\r"

    def __init__(self):
        self.bridge = Bridge(self.bridge_folder())
        self.process = None

    def bridge_folder(self):
        raise NotImplementedError

    def start(self, settle=2.5, fresh=True):
        """Starts the test copy: `fresh` with empty folders, otherwise again on the files the last one left."""
        shutil.rmtree(self.bridge.folder, ignore_errors=True)
        self.launch(fresh)
        deadline = time.time() + 40
        while time.time() < deadline:
            try:
                state = self.bridge.call("state", timeout=1)
                if state and state.get("windows"):
                    time.sleep(settle)
                    return
            except BridgeError:
                pass
            time.sleep(0.3)
        raise BridgeError("the app didn't start its test bridge")

    def launch(self, fresh=True):
        raise NotImplementedError

    def stop(self):
        raise NotImplementedError

    def alive(self):
        try:
            self.bridge.call("state", timeout=3)
            return True
        except BridgeError:
            return False

    # The app's clipboard. The test copy keeps a private one of its own (never the user's), which the bridge reads
    # and fills.
    def clipboard(self):
        """{"text": ..., "files": [paths], "image": bool}"""
        return self.bridge.call("clipboard")

    def set_clipboard(self, text=None, files=None):
        """Puts text, or files as the system's file manager copies them, on the app's clipboard."""
        if files is not None:
            self.bridge.call("clipboard-set", files=files)
        else:
            self.bridge.call("clipboard-set", text=text)

    def clipboard_has_image(self):
        return self.clipboard()["image"]


class RustApp(App):
    """The test copy (target/debug/herbs-terminal, or --exe), opened in the background."""
    platform = "rust"

    def __init__(self, repo, exe=None):
        self.repo = repo
        program = "herbs-terminal.exe" if os.name == "nt" else "herbs-terminal"
        self.exe = exe or os.path.join(repo, "target", "debug", program)
        # A test copy on Windows runs Command Prompt (the app's own choice there); elsewhere /bin/sh.
        if os.name == "nt":
            self.shell = "cmd"
        self.home = os.path.realpath(os.path.join(tempfile.gettempdir(), "herbs-parity"))
        super().__init__()

    def bridge_folder(self):
        return os.path.join(tempfile.gettempdir(), "herbs-parity-app", "bridge")

    def data_folder(self):
        """Where the test copy keeps its settings, profiles and logins."""
        return os.path.join(tempfile.gettempdir(), "herbs-parity-app", "data")

    def launch(self, fresh=True):
        self.quit_running()
        for folder in ("herbs-parity", "herbs-parity-app") if fresh else ():
            shutil.rmtree(os.path.join(tempfile.gettempdir(), folder), ignore_errors=True)
        os.makedirs(self.home, exist_ok=True)
        environment = dict(os.environ, HERBS_PARITY="1")
        log = open(os.path.join(tempfile.gettempdir(), "herbs-rust-tests-app.log"), "a")
        self.process = subprocess.Popen([self.exe, "--parity-scene", "main", "--test-bridge", "--test-desktop"], env=environment,
                                        stdout=log, stderr=subprocess.STDOUT)

    def quit_running(self):
        if self.process and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(5)
            except subprocess.TimeoutExpired:
                self.process.kill()
        self.process = None

    def stop(self):
        try:
            self.bridge.call("quit", timeout=3)
        except BridgeError:
            pass
        if self.process:
            try:
                self.process.wait(5)
            except subprocess.TimeoutExpired:
                pass
        self.quit_running()


def for_platform(name, repo, exe=None):
    if name == "rust":
        return RustApp(repo, exe or None)
    raise SystemExit(f"unknown app {name}")
