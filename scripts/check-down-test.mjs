// scripts/check.sh skips a machine marked down (`slot.py down`: reroute and don't hold work for a
// machine that stops answering), prints "<machine>: skipped (down), owed", records the owed check (`slot.py owe`) and
// passes if the machines that answer pass. Run on a throwaway repository with stand-ins for slot.py and mc-exec.
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const scripts = path.dirname(fileURLToPath(import.meta.url));

// The stand-in slot.py: run takes the first lane of linux|linux-vm not in $STUB_DOWN and runs the command with {lane}
// and SLOT_LANE set to it, as slot.py does, logging "slot RESOURCE"; down answers from $STUB_DOWN, owe prints and logs.
const slot = `import os, subprocess, sys
a = sys.argv[1:]
if a[0] == "run":
    open(os.environ["LOG"], "a").write("slot %s\\n" % a[1])
    lanes = a[1].split("|")
    lane = next((l for l in lanes if l not in os.environ.get("STUB_DOWN", "").split()), lanes[0])
    cmd = a[a.index("--") + 1:]
    if len(lanes) > 1:
        cmd = [c.replace("{lane}", lane) for c in cmd]
    sys.exit(subprocess.call(cmd, env=dict(os.environ, SLOT_LANE=lane)))
if a[0] == "down":
    sys.exit(0 if a[1] in os.environ.get("STUB_DOWN", "").split() else 1)
if a[0] == "owe":
    open(os.environ["LOG"], "a").write("owe %s %s\\n" % (a[1], os.path.realpath(a[2])))
    print("%s: skipped (down), owed" % a[1])
    sys.exit(0)
sys.exit(2)
`;
// The stand-in mc-exec: logs the machine (and whether its tests run one at a time), reports passing tests, fails on
// $FAIL_HOST.
const mcExec = `#!/bin/sh
case "$*" in *RUST_TEST_THREADS=1*) echo "mc-exec $1 one test at a time" >>"$LOG" ;; *) echo "mc-exec $1" >>"$LOG" ;; esac
[ "$1" = "$FAIL_HOST" ] && { echo "error: failed"; exit 1; }
echo "test result: ok. 3 passed; 0 failed"
echo "test stub ... ok"
echo "ok 1 - stub"
exit 0
`;

function check(machines, { down = "", failHost = "", linuxHost = "" } = {}) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "check-down-test-"));
    try {
        const repo = path.join(dir, "repo"), home = path.join(dir, "home"), log = path.join(dir, "log");
        const write = (file, text, mode = 0o755) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text, { mode }); };
        for (const name of ["check.sh", "keep-failed-log.sh"]) {
            if (fs.existsSync(path.join(scripts, name))) write(path.join(repo, "scripts", name), fs.readFileSync(path.join(scripts, name)));
        }
        write(path.join(repo, "scripts/mc-exec"), mcExec);
        write(path.join(repo, ".gitignore"), ".build/\n");
        write(path.join(home, ".agents/library/owner-preferences/scripts/slot.py"), slot);
        const git = (...args) => spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-C", repo, ...args]);
        spawnSync("git", ["init", "-q", "-b", "main", repo]);
        git("add", "."); git("commit", "-qm", "base");
        const env = { ...process.env, HOME: home, PATH: `${path.join(repo, "scripts")}:${process.env.PATH}`, LOG: log, STUB_DOWN: down, FAIL_HOST: failHost };
        for (const name of Object.keys(env)) if (/(^|_)(LINUX|WINDOWS)_HOST$/.test(name)) delete env[name];
        if (linuxHost) env.HT_LINUX_HOST = linuxHost;
        const run = spawnSync("sh", [path.join(repo, "scripts/check.sh"), ...machines], { encoding: "utf8", env, cwd: repo });
        let calls = [];
        try { calls = [...new Set(fs.readFileSync(log, "utf8").trim().split("\n"))].sort(); } catch {}
        return { status: run.status, out: run.stdout + run.stderr, calls, repo: fs.realpathSync(repo) };
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
}

test("Linux and Windows up: both run under their slots and pass, nothing is owed", () => {
    const r = check(["linux", "windows"]);
    assert.equal(r.status, 0, r.out);
    assert.match(r.out, /^linux: passed/m);
    assert.match(r.out, /^windows: passed/m);
    assert.deepEqual(r.calls, ["mc-exec linux", "mc-exec windows", "slot linux|linux-vm", "slot windows"]);
});

test("The Linux worker down: the Linux check runs on linux-vm, and nothing is owed", () => {
    const r = check(["linux"], { down: "linux" });
    assert.equal(r.status, 0, r.out);
    assert.match(r.out, /^linux: passed/m);
    assert.deepEqual(r.calls, ["mc-exec linux-vm", "mc-exec linux-vm one test at a time", "slot linux|linux-vm"]);
});

test("HT_LINUX_HOST pins the Linux check to that machine and its own slot", () => {
    const vm = check(["linux"], { linuxHost: "linux-vm" });
    assert.equal(vm.status, 0, vm.out);
    assert.deepEqual(vm.calls, ["mc-exec linux-vm", "mc-exec linux-vm one test at a time", "slot linux-vm"]);
    const other = check(["linux"], { linuxHost: "zbook" });
    assert.equal(other.status, 0, other.out);
    assert.deepEqual(other.calls, ["mc-exec zbook", "slot linux"]);
});

test("The pinned Linux machine down: skipped and owed, though linux-vm is up", () => {
    const r = check(["linux"], { down: "linux", linuxHost: "linux" });
    assert.equal(r.status, 0, r.out);
    assert.match(r.out, /^linux: skipped \(down\), owed$/m);
    assert.deepEqual(r.calls, [`owe linux ${r.repo}`]);
});

test("Windows down: skipped and owed, and the run passes on Linux", () => {
    const r = check(["linux", "windows"], { down: "windows" });
    assert.equal(r.status, 0, r.out);
    assert.match(r.out, /^linux: passed/m);
    assert.match(r.out, /^windows: skipped \(down\), owed$/m);
    assert.doesNotMatch(r.out, /^windows: (passed|FAILED)/m);
    assert.deepEqual(r.calls, ["mc-exec linux", `owe windows ${r.repo}`, "slot linux|linux-vm"]);
});

test("Windows down and Linux failing: the run still fails", () => {
    const r = check(["linux", "windows"], { down: "windows", failHost: "linux" });
    assert.equal(r.status, 1, r.out);
    assert.match(r.out, /^linux: FAILED/m);
    assert.match(r.out, /^windows: skipped \(down\), owed$/m);
});

test("Both down (Linux's every lane): nothing runs, both owed, the run passes", () => {
    const r = check(["linux", "windows"], { down: "linux linux-vm windows" });
    assert.equal(r.status, 0, r.out);
    assert.match(r.out, /^linux: skipped \(down\), owed$/m);
    assert.match(r.out, /^windows: skipped \(down\), owed$/m);
    assert.deepEqual(r.calls, [`owe linux ${r.repo}`, `owe windows ${r.repo}`]);
});

test("Only Linux asked for and it is down: nothing runs, it is owed, and the run says nothing ran", () => {
    const r = check(["linux"], { down: "linux linux-vm" });
    assert.equal(r.status, 0, r.out);
    assert.match(r.out, /^linux: skipped \(down\), owed$/m);
    assert.match(r.out, /nothing ran/);
    assert.deepEqual(r.calls, [`owe linux ${r.repo}`]);
});
