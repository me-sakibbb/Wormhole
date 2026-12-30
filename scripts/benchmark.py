"""Compares Wormhole with seven other download managers on GitHub's machines and publishes the result.

usage: benchmark.py run [--ref BRANCH] [--runs N] [--only TEXT] [--method running|started]
       benchmark.py collect RUN...
       benchmark.py draw

run      starts the Benchmark workflow on what is pushed to the branch, waits for it (several hours for
         everything) and goes on with collect. If this PC is switched off meanwhile, use collect later.
collect  takes the results of finished runs, by their numbers, into docs/benchmarks-ci.json, then draws.
         Tests that were not part of a run keep their earlier results.
draw     writes the graph of the README and the tables of docs/BENCHMARKS.md from that file.

Needs GitHub's command line tool, logged in. Nothing is installed or measured on this PC. At the end it prints
who won what. The sentences in README.md, docs/BENCHMARKS.md and site/index.html are written by hand: check
them against that, and look at the connections it prints, since a program that opened too few was not measured fairly.
"""
import argparse, json, re, statistics, subprocess, sys, tempfile, time
from pathlib import Path

import compare, compare_chart

DOCS = Path(__file__).resolve().parent.parent / "docs"
FILE = DOCS / "benchmarks-ci.json"
WORKFLOW = "benchmark.yml"
ORDER = ["Wormhole", "IDM", "Free Download Manager", "JDownloader", "AB Download Manager", "Gopeed", "Motrix", "aria2"]
SHORT = {"Free Download Manager": "FDM"}
LABELS = {
    "The site limits each connection": "The site limits each connection to 2.5 MB/s",
    "Same, with a 1 GB file": "Same, 1 GB",
    "Same, with a 3 GB file": "Same, 3 GB",
    "Same, with a 10 GB file": "Same, 10 GB",
    "Limit of 1 MB/s per connection": "Limit of 1 MB/s per connection",
    "Limit of 10 MB/s per connection, 300 MB": "Limit of 10 MB/s per connection, 300 MB",
    "Same, with 100 ms delay": "Limit of 2.5 MB/s, and 100 ms delay",
    "Same, with 100 ms delay, 3 GB": "Same, 3 GB",
    "Same, and connections keep breaking": "Limit of 2.5 MB/s, and connections keep breaking",
    "Same, and connections keep breaking, 3 GB": "Same, 3 GB",
    "Same, and 1 in 5 connections is very slow": "Limit of 2.5 MB/s, and 1 in 5 connections is very slow",
    "Same, and 1 in 5 connections is very slow, 3 GB": "Same, 3 GB",
    "Same, and at most 6 connections": "Limit of 2.5 MB/s, and at most 6 connections",
    "Same, and at most 6 connections, 1 GB": "Same, 1 GB",
    "Your own connection is the limit (100 Mbit/s)": "Your own connection is the limit (100 Mbit/s)",
    "Same, and the server is far away": "Same, and the server is far away",
    "Your own connection is the limit (1 Gbit/s), 1 GB": "Your own connection is the limit (1 Gbit/s), 1 GB",
    "Your own connection is the limit (1 Gbit/s), 10 GB": "Same, 10 GB",
    "Nothing limits the speed, 1 GB": "Nothing limits the speed, 1 GB",
    "Nothing limits the speed, 3 GB": "Same, 3 GB",
    "Nothing limits the speed, 10 GB": "Same, 10 GB",
    "Linux source code, kernel.org": "Real site: kernel.org, 148 MB",
    "Go, Google": "Real site: Google, 87 MB",
    "Firefox, Mozilla": "Real site: Mozilla, 73 MB",
    "Android Studio, Google, 1.2 GB": "Real site: Google, 1.2 GB",
}
LEVEL = 0.05  # Seconds that count as a draw.


def gh(*args):
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True, encoding="utf-8").stdout


def start(a):
    ref = a.ref or subprocess.run(["git", "branch", "--show-current"], capture_output=True, text=True).stdout.strip()

    def newest():
        found = json.loads(gh("run", "list", "--workflow", WORKFLOW, "--branch", ref, "--event", "workflow_dispatch", "-L", "1", "--json", "databaseId"))
        return found[0]["databaseId"] if found else 0

    tests = [t for t in [*compare.SCENARIOS, *compare.WEB] if a.only in t]
    if not tests:
        raise SystemExit("no such test")
    before = newest()
    gh("workflow", "run", WORKFLOW, "--ref", ref, "-f", "what=full", "-f", f"runs={a.runs}", "-f", f"method={a.method}", "-f", f"tests={json.dumps(tests)}")
    for _ in range(30):
        time.sleep(3)
        if (run := newest()) != before:
            break
    else:
        raise SystemExit("GitHub did not start the run")
    print(f"run {run} on {ref}, {len(tests)} tests. To collect it later: python scripts/benchmark.py collect {run}", flush=True)
    while True:
        time.sleep(60)
        try:
            state = json.loads(gh("run", "view", str(run), "--json", "status"))["status"]
        except subprocess.CalledProcessError:
            continue  # The line was down for a moment.
        if state == "completed":
            return run


def dump(data):
    """JSON with each list of times on one line."""
    return re.sub(r"\[[^\[\]{}]*\]", lambda m: "[" + ", ".join(x.strip() for x in m[0][1:-1].split(",")) + "]", json.dumps(data, indent=1)) + "\n"


def collect(runs):
    data = json.loads(FILE.read_text("utf-8"))
    for run in runs:
        jobs = json.loads(gh("run", "view", str(run), "--json", "jobs,createdAt"))
        day = jobs["createdAt"][:10]
        for j in jobs["jobs"]:
            if j["conclusion"] not in ("success", "skipped"):
                print(f"run {run}: {j['name']} ended with {j['conclusion'] or 'nothing yet'}")
        with tempfile.TemporaryDirectory() as d:
            gh("run", "download", str(run), "-p", "result-*", "-D", d)
            for path in sorted(Path(d).rglob("*.json")):
                r = json.loads(path.read_text("utf-8"))
                place = data["results"].setdefault(r["method"], {}).setdefault(r["setting"], {})
                for test, seconds in r["seconds"].items():
                    place[test] = {"run": run, "date": day, "versions": r["versions"], "disk": r["disk"], "connections": r["connections"],
                                   "seconds": {n: seconds[n] for n in ORDER if n in seconds}}
    for settings in data["results"].values():
        for setting, tests in settings.items():
            settings[setting] = {t: tests[t] for t in LABELS if t in tests}
    FILE.write_text(dump(data), "utf-8", newline="\n")


def middle(times):
    good = [t for t in times if t]
    return statistics.median(good) if good else None


def cell(times, best):
    m = middle(times)
    if m is None:
        return "not finished"
    s = f"{m:.2f} s" if m < 10 else f"{m:.1f} s"
    if None in times:
        s += " †"
    return f"**{s}**" if m <= best + LEVEL else s


def table(tests):
    names = [n for n in ORDER if any(n in t["seconds"] for t in tests.values())]
    out = ["| 100 MB file, unless noted | " + " | ".join(SHORT.get(n, n) for n in names) + " | Disk |", "|---" * (len(names) + 2) + "|"]
    for test, t in tests.items():
        times = t["seconds"]
        best = min(filter(None, map(middle, times.values())))
        cells = [cell(times[n], best) if n in times else "not measured" for n in names]
        out.append(f"| {LABELS[test]} | {' | '.join(cells)} | {t['disk']} MB/s |")
    return "\n".join(out)


def summary(tests):
    won, level, behind = [], [], []
    for test, t in tests.items():
        own = middle(t["seconds"]["Wormhole"])
        others = {n: m for n, ts in t["seconds"].items() if n != "Wormhole" and (m := middle(ts))}
        first = min(others, key=others.get)
        if own is None or own > others[first] + LEVEL:
            behind.append(f"{test}: Wormhole {own}, {first} {others[first]}")
        else:
            (won if own < others[first] - LEVEL else level).append(test)
    return won, level, behind


def draw():
    results = json.loads(FILE.read_text("utf-8"))["results"]
    compare_chart.draw(results["running"]["highest"])
    page = DOCS / "BENCHMARKS.md"
    text = page.read_text("utf-8")
    for method, settings in results.items():
        for setting, tests in settings.items():
            text, n = re.subn(rf"(<!-- {method} {setting}[^\n]*-->\n).*?(\n<!-- end -->)", lambda m: m[1] + table(tests) + m[2], text, flags=re.S)
            if n != 1:
                raise SystemExit(f"docs/BENCHMARKS.md has no place for the table '{method} {setting}'")
            won, level, behind = summary(tests)
            print(f"\n{method}, {setting}: Wormhole fastest in {len(won)} of {len(tests)} tests, level in {len(level)}, behind in {len(behind)}", *behind, sep="\n  ")
            opened = [t["connections"] for t in tests.values() if t["connections"]]
            spread = {n: sorted({o[n] for o in opened if n in o}) for n in ORDER}
            print("  connections opened for 200 MB:", ", ".join(f"{n} {v[0]}-{v[-1]}" for n, v in spread.items() if v))
    page.write_text(text, "utf-8", newline="\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="what", required=True)
    r = sub.add_parser("run")
    r.add_argument("--ref", help="branch on GitHub, normally the current one")
    r.add_argument("--runs", type=int, default=5)
    r.add_argument("--only", default="", help="only tests whose name contains this")
    r.add_argument("--method", choices=["running", "started"], default="running")
    c = sub.add_parser("collect")
    c.add_argument("run", type=int, nargs="+")
    sub.add_parser("draw")
    a = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")
    if a.what != "draw":
        collect([start(a)] if a.what == "run" else a.run)
    draw()


if __name__ == "__main__":
    main()
