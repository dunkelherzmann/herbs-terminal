#!/usr/bin/env python3
"""Runs the feature tests against the app and writes the results.

  python3 parity/tests/run.py [--exe PATH] [--only W1,T3] [--out .investigation/rust/full.json]

Run it in the desktop session of the machine that runs the app. Each test starts a fresh private copy of the app
and stops it afterwards. On macOS the run gets a desktop of its own in Mission Control (see mac_desktop.py); on
Linux and Windows the master-control skill watches each copy in the background (--no-observe turns it off): a
crash, a hang, a write outside the test folders or a change to the real app's settings marks the test broken;
error lines in its log are printed as notes.

`report.py` turns the results into parity/results/<platform>.md.
"""
import argparse, json, os, signal, subprocess, sys, time, traceback
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import bridge, mac_desktop, suite

def main():
    # Test titles use characters such as "▸"; Windows consoles default to a narrower encoding.
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8", errors="replace")
        except (AttributeError, ValueError):
            pass
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", default="rust", choices=["rust"], help="the app to test (only this one)")
    parser.add_argument("--only", default="")
    parser.add_argument("--out", default="")
    parser.add_argument("--exe", default="")
    parser.add_argument("--no-observe", action="store_true", help="don't watch the app in the background")
    parser.add_argument("--no-desktop", action="store_true",
                        help="Mac: don't add a Mission Control desktop for the run (the test copy uses a private one)")
    args = parser.parse_args()
    # A stopped run still removes its desktop: SIGTERM ends it through the same `finally` as Ctrl-C.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    repo = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    out = args.out or os.path.join(repo, "parity", "results", f"{args.platform}.json")
    only = set(filter(None, args.only.split(",")))
    app = bridge.for_platform(args.platform, repo, args.exe)
    previous = []
    if only and os.path.exists(out):
        previous = [r for r in json.load(open(out, encoding="utf-8"))["results"] if r["id"] not in only]
    os.makedirs(os.path.dirname(out), exist_ok=True)
    results = []
    watcher = None if args.no_observe else observer_for(args.platform, os.path.dirname(out))
    desktop = watchable_desktop(args.platform, args.no_desktop)
    accessibility_was = linux_accessibility(True)
    try:
        run_all(app, only, watcher, previous, results, out, args.platform)
    finally:
        if accessibility_was is False:
            linux_accessibility(False)
        if desktop:
            why = mac_desktop.remove(desktop["space"])
            print(f"DESKTOP    removed desktop {desktop['number']}" if not why else f"WARNING    couldn't remove desktop "
                  f"{desktop['number']} ({why}); remove it in Mission Control", flush=True)
    if watcher:
        watcher.close()
    print("results:", out)
    # A caller such as `mctl test` reads only the exit code: a run that tested nothing, or found any test not
    # working, fails; a feature this system hasn't got by design (n/a) is no fault. Results kept from an earlier run
    # (--only) aren't judged again.
    if not results:
        print("FAILED     no test ran", flush=True)
        return 1
    return 1 if any(r["status"] not in ("works", "n/a") and not r.get("owed_to") for r in results) else 0


# Faults already proven and handed to a crew piece of their own: (feature, system) -> the piece that owes the fix.
# They still show in the results and the report, marked with that piece, but don't fail the exit code; an unlisted
# fault still does. Remove an entry when its piece lands.
KNOWN_BROKEN = {
    ("Y1", "macos"): "AN1-announce-output", ("Y1", "linux"): "AN1-announce-output",
    ("Y1", "windows"): "AN1-announce-output",
    ("S3", "windows"): "TS1-windows-typed-ssh", ("S8", "windows"): "TS1-windows-typed-ssh",
    ("S9", "windows"): "TS1-windows-typed-ssh",
    ("W17", "linux"): "NE1-narrow-explorer-toolbar", ("E4", "linux"): "NE1-narrow-explorer-toolbar",
}


def this_system():
    return {"darwin": "macos", "win32": "windows"}.get(sys.platform, "linux")


def owed_to(fid, status, system=None):
    """The piece that owes the fix when this feature is a known fault on this system and the test didn't pass."""
    if status in ("works", "n/a"):
        return None
    return KNOWN_BROKEN.get((fid, system or this_system()))

def watchable_desktop(platform, skip):
    """On the Mac, a Mission Control desktop for this run that the person at the Mac can switch to and watch."""
    if platform != "rust" or skip or sys.platform != "darwin":
        return None
    desktop, why = mac_desktop.add()
    if not desktop:
        print(f"WARNING    couldn't add a desktop in Mission Control ({why}); the test copy uses a private one", flush=True)
        return None
    os.environ["HERBS_TEST_SPACE"] = str(desktop["space"])
    print(f"DESKTOP    the tests run on desktop {desktop['number']} (switch to it in Mission Control to watch)", flush=True)
    return desktop

def run_all(app, only, watcher, previous, results, out, platform):
    for fid, tests in suite.TESTS.items():
        if only and fid not in only:
            continue
        for title, body in tests:
            started = time.time()
            if isinstance(body, str):
                status, detail, seen = "unverified", body, None
            else:
                status, detail, seen = run_one(app, body, watcher, f"{fid} {title}")
            results.append({"id": fid, "test": title, "status": status, "detail": detail, "seconds": round(time.time() - started, 1)})
            owner = owed_to(fid, status)
            if owner:
                results[-1]["owed_to"] = owner
            if not isinstance(body, str) and getattr(run_one, "notes", None):
                results[-1]["notes"] = run_one.notes
            if seen and (seen["problems"] or seen["notes"]):
                results[-1]["observer"] = {"problems": seen["problems"], "notes": seen["notes"]}
            print(f"{status.upper():10} {fid:4} {title}" + (f"  — {detail}" if detail and status != "works" else "")
                  + (f"  [known, owed to {owner}]" if owner else ""), flush=True)
            # Saved after every test, so an interrupted run keeps what it found.
            with open(out, "w", encoding="utf-8") as f:
                json.dump({"platform": platform, "run": time.strftime("%Y-%m-%d %H:%M"), "results": previous + results},
                          f, indent=1, ensure_ascii=False)

A11Y_STATUS = ["gdbus", "call", "--session", "--dest", "org.a11y.Bus", "--object-path", "/org/a11y/bus", "--method"]


def linux_accessibility(on):
    """Linux: AccessKit joins the AT-SPI bus only while the desktop's accessibility is on (org.a11y.Status
    IsEnabled), as when a screen reader runs; the tree tests need it. Sets it and returns what it was, so the run
    puts it back; None elsewhere or when the bus can't be asked."""
    if not sys.platform.startswith("linux"):
        return None
    try:
        was = subprocess.run(A11Y_STATUS + ["org.freedesktop.DBus.Properties.Get", "org.a11y.Status", "IsEnabled"],
                             capture_output=True, text=True, timeout=10).stdout
        subprocess.run(A11Y_STATUS + ["org.freedesktop.DBus.Properties.Set", "org.a11y.Status", "IsEnabled",
                                      f"<{'true' if on else 'false'}>"], capture_output=True, timeout=10)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return "true" in was if was else None


def observer_for(platform, results):
    """The background watch (master-control skill) on Linux and Windows: crashes, hangs, writes outside the test
    folders, error lines in the app's log. None on macOS, or where the skill isn't installed."""
    scripts = os.path.expanduser("~/.agents/library/master-control/scripts")
    if sys.platform == "darwin" or not os.path.exists(os.path.join(scripts, "observer.py")):
        return None
    sys.path.insert(0, scripts)
    import observer
    # Moving a test file to the Trash (E8) writes there by design.
    if sys.platform.startswith("linux"):
        settings = dict(allow=["/tmp/", "~/.local/share/Trash/"])
    else:
        # Printing (B36) makes Windows' own print driver, inside the app, keep its work files there.
        printing = os.path.join(os.environ.get("USERPROFILE", ""), r"AppData\LocalLow\Temp\Microsoft")
        settings = dict(allow=[r"C:\$Recycle.Bin", printing])
    watcher = observer.Observer(os.path.join(results, f"observer-{platform}"), **settings).start()
    print(f"OBSERVER   watching the test copy (timeline in {watcher.out})", flush=True)
    return watcher

def run_one(app, body, watcher=None, name=""):
    if watcher:
        watcher.arm()
    try:
        app.start()
    except Exception as error:
        return "error", f"the app didn't start: {error}", None
    process = getattr(app, "process", None)
    space = os.environ.get("HERBS_TEST_SPACE")
    if space and process and not getattr(run_one, "placed", False):
        # Once per run: say which desktop the first test copy's windows are on, so the log shows they went there.
        time.sleep(1)
        placed = mac_desktop.windows(process.pid)
        run_one.placed = True
        away = [w for w, on in placed.items() if on != [int(space)]]
        print(f"DESKTOP    {len(placed)} window(s) checked, all on desktop space {space}" if placed and not away else
              f"WARNING    window(s) not only on the test desktop: {placed}", flush=True)
    if watcher and process:
        watcher.begin(name, process.pid)
    context = suite.Context(app)
    parts = []  # what the watch saw of each copy a relaunch quit on purpose
    if watcher and process:
        def stopped():
            if watcher.test:
                parts.append(watcher.end(expect_exit=True))
            watcher.arm()
        def started():
            if getattr(app, "process", None):
                watcher.begin(name, app.process.pid)
        context.on_stopped, context.on_started = stopped, started
    try:
        body(context)
        status, detail = "works", ""
    except suite.Outcome as outcome:
        status, detail = outcome.status, outcome.detail
    except bridge.BridgeError as error:
        status, detail = ("broken", f"the app stopped answering ({error})") if not app.alive() else ("error", str(error))
    except Exception as error:
        status, detail = "error", "".join(traceback.format_exception_only(type(error), error)).strip()
    if status != "broken" and not app.alive():
        status, detail = "broken", "the app crashed or quit during the test"
    try:
        # Windows reports whether its windows went to the test desktop; a failure there is said, not hidden.
        desktop = app.bridge.call("state", timeout=3).get("testDesktop") or {}
        if desktop and not getattr(run_one, "reported", False):
            run_one.reported = True
            print(f"DESKTOP    test desktop {'on' if desktop.get('active') else 'off'}: {desktop.get('moved', 0)} window(s) moved, "
                  f"{desktop.get('failed', 0)} failed", flush=True)
        if desktop.get("failed"):
            print(f"WARNING    {desktop['failed']} window(s) couldn't move to the test desktop; they opened on the one in use", flush=True)
        elif desktop.get("active") and not desktop.get("moved"):
            print("WARNING    no window moved to the test desktop", flush=True)
    except Exception:
        pass
    seen = None
    if watcher and (watcher.test or parts):
        if watcher.test:
            parts.append(watcher.end())
        seen = {"problems": [p for part in parts for p in part["problems"]],
                "notes": [n for part in parts for n in part["notes"]]}
        for line in watcher_lines(seen):
            print(line, flush=True)
        if seen["problems"] and status in ("works", "unverified"):
            status, detail = "broken", "observer: " + "; ".join(p["kind"] for p in seen["problems"])
    try:
        app.stop()
    except Exception:
        pass
    for note in context.notes:
        print(f"  note     {note}", flush=True)
    run_one.notes = list(context.notes)
    return status, detail, seen

def watcher_lines(seen):
    lines = []
    for item in seen["problems"]:
        lines.append("  PROBLEM  " + json.dumps(item, ensure_ascii=False)[:400])
    for item in seen["notes"]:
        if item["kind"] != "connections":  # the SSH tests connect by design
            lines.append("  note     " + json.dumps(item, ensure_ascii=False)[:400])
    return lines

if __name__ == "__main__":
    sys.exit(main())
