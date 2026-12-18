"""Checks of the runner itself, with a stand-in app and observer: python3 parity/tests/test_run.py"""
import os, sys, unittest
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import run, suite


class Process:
    def __init__(self, pid):
        self.pid, self.exit = pid, None


class FakeApp:
    """Starts a new process each time; `crash_on_quit` makes the next quit end with a crash code."""
    platform = "rust"

    def __init__(self):
        self.bridge, self.process, self.next_pid, self.crash_on_quit = None, None, 100, False

    def start(self, fresh=True):
        self.next_pid += 1
        self.process = Process(self.next_pid)

    def stop(self):
        if self.process and self.process.exit is None:
            self.process.exit = 0xC0000005 if self.crash_on_quit else 0
            self.crash_on_quit = False

    def alive(self):
        return bool(self.process and self.process.exit is None)

    def data_folder(self):
        return "/nonexistent"


class FakeWatcher:
    """Judges a watched process's end the way master-control's observer does: any exit before `end` is a problem
    unless `expect_exit`, and a crash code always is."""

    def __init__(self, app):
        self.app, self.test = app, None

    def arm(self):
        pass

    def begin(self, name, pid):
        self.test = {"name": name, "process": self.app.process}

    def end(self, failed=False, expect_exit=False):
        test, self.test = self.test, None
        code, problems = test["process"].exit, []
        if code is not None and (code & 0x80000000 or not expect_exit):
            problems.append({"kind": "crashed" if code & 0x80000000 else "the app ended before the test did"})
        return {"test": test["name"], "problems": problems, "notes": []}


class RelaunchWatched(unittest.TestCase):
    def setUp(self):
        self.app = FakeApp()
        self.watcher = FakeWatcher(self.app)

    def test_a_planned_relaunch_is_not_an_early_end(self):
        status, detail, seen = run.run_one(self.app, lambda c: c.relaunch(), self.watcher, "L7 test")
        self.assertEqual((status, detail), ("works", ""))
        self.assertEqual(seen["problems"], [])

    def test_the_copy_opened_again_is_watched(self):
        pids = []
        def body(c):
            c.relaunch()
            pids.append(self.watcher.test and self.watcher.test["process"].pid)
        run.run_one(self.app, body, self.watcher, "Z1 test")
        self.assertEqual(pids, [self.app.process.pid])

    def test_a_crash_while_quitting_for_the_relaunch_still_counts(self):
        def body(c):
            self.app.crash_on_quit = True
            c.relaunch()
        status, detail, seen = run.run_one(self.app, body, self.watcher, "Z2 test")
        self.assertEqual((status, detail), ("broken", "observer: crashed"))

    def test_an_early_end_of_the_copy_opened_again_still_counts(self):
        def body(c):
            c.relaunch()
            self.app.process.exit = 0
        status, _, seen = run.run_one(self.app, body, self.watcher, "Z2 test")
        self.assertEqual(status, "broken")
        self.assertEqual([p["kind"] for p in seen["problems"]], ["the app ended before the test did"])


class ExitCode(unittest.TestCase):
    """A caller such as `mctl test` reads only the exit code: any result other than 'works' must turn it non-zero."""

    def run_main(self, tests, only=""):
        import bridge, tempfile
        from unittest import mock
        out = os.path.join(tempfile.mkdtemp(), "rust.json")
        argv = ["run.py", "--no-observe", "--no-desktop", "--out", out] + (["--only", only] if only else [])
        with mock.patch.object(bridge, "for_platform", lambda *a: FakeApp()), \
             mock.patch.object(suite, "TESTS", tests), mock.patch.object(sys, "argv", argv), \
             mock.patch("sys.stdout"):
            return run.main()

    def test_all_working_exits_0(self):
        self.assertEqual(self.run_main({"A1": [("passes", lambda c: None)]}), 0)

    def test_a_failure_exits_1(self):
        def fails(c):
            raise suite.Outcome("missing", "no such command")
        self.assertEqual(self.run_main({"A1": [("passes", lambda c: None)], "A2": [("fails", fails)]}), 1)

    def test_an_error_exits_1(self):
        def errs(c):
            raise ValueError("boom")
        self.assertEqual(self.run_main({"A1": [("errs", errs)]}), 1)

    def test_not_part_of_this_system_exits_0(self):
        # A feature this system doesn't have by design (n/a) is no fault; one left unchecked ('unverified') is.
        def elsewhere(c):
            raise suite.Outcome("n/a", "a macOS feature")
        self.assertEqual(self.run_main({"A1": [("passes", lambda c: None)], "A2": [("elsewhere", elsewhere)]}), 0)

    def test_unverified_exits_1(self):
        self.assertEqual(self.run_main({"A1": [("passes", lambda c: None)], "A2": [("checked by hand", "needs a person")]}), 1)

    def test_a_run_that_tests_nothing_exits_1(self):
        self.assertEqual(self.run_main({"A1": [("passes", lambda c: None)]}, only="Z9"), 1)


class KnownBroken(unittest.TestCase):
    """A fault listed in run.KNOWN_BROKEN for this system is reported with its owner and doesn't fail the run;
    the same fault unlisted, or listed only for another system, still does."""

    def fails(self, c):
        raise suite.Outcome("broken", "not announced")

    def run_main(self, tests, known):
        from unittest import mock
        with mock.patch.object(run, "KNOWN_BROKEN", known), mock.patch.object(run, "this_system", lambda: "linux"):
            return ExitCode.run_main(self, tests)

    def test_a_listed_fault_exits_0(self):
        self.assertEqual(self.run_main({"A1": [("passes", lambda c: None)], "Y1": [("fails", self.fails)]},
                                       {("Y1", "linux"): "AN1"}), 0)

    def test_an_unlisted_fault_still_exits_1(self):
        self.assertEqual(self.run_main({"Y1": [("fails", self.fails)], "S3": [("fails", self.fails)]},
                                       {("Y1", "linux"): "AN1"}), 1)

    def test_a_fault_listed_for_another_system_exits_1(self):
        self.assertEqual(self.run_main({"S3": [("fails", self.fails)]}, {("S3", "windows"): "TS1"}), 1)

    def test_owner_only_when_the_test_did_not_pass(self):
        from unittest import mock
        with mock.patch.object(run, "KNOWN_BROKEN", {("Y1", "linux"): "AN1"}):
            self.assertEqual(run.owed_to("Y1", "broken", "linux"), "AN1")
            self.assertIsNone(run.owed_to("Y1", "works", "linux"))
            self.assertIsNone(run.owed_to("Y1", "broken", "windows"))


if __name__ == "__main__":
    unittest.main()
