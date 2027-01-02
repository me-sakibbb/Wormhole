"""Compares variants of Wormhole with each other, in turns on one machine.

usage: lab.py OUT.json --test TEXT [--runs N] [--old PATH] [--pause SECONDS] NAME=SWITCHES...
example: lab.py out.json --test "The site limits each connection" now= many="-s 128" cached=--buffered
TEXT is a test of compare.py, or "web" or "web, big file". "old" as NAME uses the program given with --old, started for every file.
"old-running" keeps it running like the others, which is the fair way from 0.5.0 on.
Prints the medians, and for each variant what one download spent its time on.
"""
import argparse, hashlib, json, os, statistics, subprocess, time, urllib.request
from pathlib import Path

import compare
from bench import WH, Server

# Only for comparing variants: too slow with eight programs.
ONLY_HERE = {
    "Nothing limits the speed, 20 GB": (20000 * compare.MB, ""),
    "Nothing limits the speed, 3 GB disc image": (3000 * compare.MB, "iso"),
}


class Traced(compare.Command):
    """Starts Wormhole for every download, as earlier versions can only be measured this way."""

    def get(self, url, name, d, size):
        env = {**os.environ, "WORMHOLE_TRACE": str(time.time())}
        t = time.perf_counter()
        r = subprocess.run(self.args(url, name, d), capture_output=True, text=True, env=env, timeout=compare.LIMIT)
        t = time.perf_counter() - t
        self.trace = r.stderr
        return (t if r.returncode == 0 else None), Path(d) / name


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--test", required=True)
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--old")
    ap.add_argument("--pause", type=float, default=0, help="seconds between two rounds, as a user's downloads do not follow at once")
    ap.add_argument("variants", nargs="+")
    a = ap.parse_args()
    compare.DISK = compare.disk_speed()
    kinds = {}
    for v in a.variants:
        name, _, switches = v.partition("=")
        if name == "old":
            kinds[name] = Traced(lambda u, n, d, s=switches.split(): [a.old, "get", u, "-d", d, "-q", "--no-memory", *s])
        else:
            kinds[name] = compare.Waiting(a.old if name == "old-running" else WH, *switches.split(), trace=open(f"trace-{name}.txt", "w+"))
    results = {}

    def turns(label, get):
        times = {n: [] for n in kinds}
        for i in range(a.runs):
            time.sleep(a.pause if i else 0)
            order = list(kinds.items())
            for name, tool in order[i % len(order):] + order[: i % len(order)]:
                times[name].append(get(tool))
        results[label] = times
        print(f"\n{label}")
        for name, ts in times.items():
            good = [t for t in ts if t]
            print(f"  {name:14} {statistics.median(good) if good else float('nan'):7.3f} s  {ts}")
        for name, tool in kinds.items():
            if isinstance(tool, compare.Waiting):
                text = Path(f"trace-{name}.txt").read_text()
                # The slowest run of this test tells the most.
                slowest = max(range(a.runs), key=lambda i: times[name][i] or float("inf"))
                last = "asked for" + text.split("asked for")[-a.runs:][slowest]
            else:
                last = tool.trace
            print(f"\n  trace of {name}, slowest run\n{last.rstrip()}", flush=True)
        Path(a.out).write_text(json.dumps(results, indent=1))

    if a.test in compare.WEB:
        for label, url in compare.WEB[a.test].items():
            size, want = compare.known(url)
            turns(label, lambda tool: compare.once(tool, None, None, size, want, url))
        return
    size, query = (compare.SCENARIOS | ONLY_HERE)[a.test]
    with Server() as s:
        want = hashlib.sha256()
        with urllib.request.urlopen(f"{s.base}/f.bin?size={size}") as r:
            while part := r.read(1 << 20):
                want.update(part)
        turns(a.test, lambda tool: compare.once(tool, s.base, query, size, want.hexdigest()))


if __name__ == "__main__":
    main()
