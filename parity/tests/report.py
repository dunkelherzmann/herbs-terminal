#!/usr/bin/env python3
"""Turns a run of the GUI tests into parity/results/<platform>.md: one line per feature, with what its tests found.

  python3 parity/tests/report.py [--platform macos|linux|windows] [--results .investigation/rust/full.json]

--platform names the system the run was on and defaults to the system this script runs on.
Reads the feature list in parity/features.md and the results `run.py` wrote. Text between the
`<!-- status -->` and `<!-- /status -->` lines of an existing page (where work stands) is kept when it is rewritten.
"""
import argparse, collections, json, os, re, sys

PLATFORMS = {"macos": "macOS", "linux": "Linux", "windows": "Windows"}

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def features():
    groups, names = [], {}
    for line in open(os.path.join(REPO, "parity", "features.md"), encoding="utf-8"):
        m = re.match(r"## ([A-Z]): (.+)", line)
        if m:
            groups.append((m.group(1), m.group(2), []))
            continue
        m = re.match(r"- \*\*([A-Z]\d+)\*\* (.+)", line)
        if m:
            names[m.group(1)] = m.group(2).strip()
            groups[-1][2].append(m.group(1))
    return groups, names


def rollup(results):
    """One status per feature from its tests: the worst outcome wins."""
    if not results:
        return "untested", "no test yet"
    statuses = [r["status"] for r in results]
    for status in ("broken", "missing", "error"):
        hits = [r for r in results if r["status"] == status]
        if hits:
            return status, "; ".join(f"{h['test']}: {h['detail']}" for h in hits)
    if all(s == "n/a" for s in statuses):
        return "n/a", results[0]["detail"]
    if "unverified" in statuses:
        reasons = "; ".join(sorted({r["detail"] for r in results if r["status"] == "unverified"}))
        return ("partly checked" if "works" in statuses else "unverified"), reasons
    return "works", ""


LABEL = {"works": "Works", "partly checked": "Works (partly checked)", "broken": "**Broken**", "missing": "Missing",
         "error": "Test error", "unverified": "Not checked", "n/a": "N/A", "untested": "No test"}
ORDER = ["works", "partly checked", "broken", "missing", "unverified", "error", "n/a", "untested"]


def short(text, limit=160):
    text = text.replace("|", "/").replace("\n", " ")
    # The pages are public: no account or address of the test host.
    text = re.sub(r"[\w.-]+@\d+(\.\d+){3}|\d+(\.\d+){3}", "the test host", text)
    text = re.sub(r"[\w-]+@[\w-]+(?=[:'\s])", "the test host", text)
    return text if len(text) <= limit else text[:limit - 1].rsplit(" ", 1)[0] + "…"


def this_platform():
    return {"darwin": "macos", "win32": "windows"}.get(sys.platform, "linux")


def kept_status(path):
    """The status block of the page being rewritten, markers included, or nothing."""
    try:
        text = open(path, encoding="utf-8").read()
    except OSError:
        return []
    m = re.search(r"<!-- status -->.*?<!-- /status -->", text, re.S)
    return [m.group(0), ""] if m else []


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", choices=sorted(PLATFORMS), default=this_platform(),
                        help="the system the run was on (default: this one)")
    parser.add_argument("--results", default=os.path.join(REPO, ".investigation", "rust", "full.json"))
    args = parser.parse_args()
    groups, names = features()
    data = json.load(open(args.results, encoding="utf-8-sig"))
    by_id = collections.defaultdict(list)
    for r in data["results"]:
        by_id[r["id"]].append(r)
    status = {fid: rollup(by_id.get(fid, [])) for fid in names}
    counts = collections.Counter(s for s, _ in status.values())

    path = os.path.join(REPO, "parity", "results", f"{args.platform}.md")
    out = [f"# Feature check: {PLATFORMS[args.platform]}", "",
           f"What the GUI tests found for each of the {len(names)} features in `parity/features.md`, from the run of "
           f"{data['run']}. Each test starts a fresh private copy of the app and drives it through its test bridge "
           "(`parity/tests/BRIDGE.md`). `parity/tests/report.py` writes this page; rerun the tests and the report "
           "rather than editing it.", "",
           *kept_status(path),
           "**Statuses:** Works (every check passed) · Works (partly checked: some checks passed, the rest need a person) · "
           "**Broken** (a check failed) · Missing (no such command, or greyed out) · Not checked (needs a person or "
           "something the bridge can't reach; the reason is given) · Test error (the test itself failed) · No test.", "",
           "## Summary", "",
           "| " + " | ".join(LABEL[o].strip("*") for o in ORDER if counts.get(o)) + " |",
           "|" + "---|" * len([o for o in ORDER if counts.get(o)]),
           "| " + " | ".join(str(counts[o]) for o in ORDER if counts.get(o)) + " |", ""]
    for g, gname, ids in groups:
        out += [f"## {g}: {gname}", "", "| Id | Feature | Result |", "|---|---|---|"]
        for fid in ids:
            s, detail = status[fid]
            cell = LABEL[s] + (f": {short(detail, 140)}" if s not in ("works",) and detail and s != "untested" else "")
            owners = sorted({r["owed_to"] for r in by_id.get(fid, []) if r.get("owed_to")})
            if owners:
                cell += f" (known; owed to {', '.join(owners)})"
            out.append(f"| {fid} | {short(names[fid], 90)} | {cell} |")
        out.append("")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    open(path, "w", encoding="utf-8").write("\n".join(out))
    print(f"wrote parity/results/{args.platform}.md:", ", ".join(f"{counts[o]} {LABEL[o].strip('*').lower()}" for o in ORDER if counts.get(o)))


if __name__ == "__main__":
    main()
