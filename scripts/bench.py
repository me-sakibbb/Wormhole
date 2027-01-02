"""Compares Wormhole with other tools against the local test server.

usage: bench.py capped|line|raw|crash|ablate|disk|web [--aria2 PATH] [--old PATH] [--runs N]
"""
import argparse, hashlib, json, os, random, shutil, statistics, subprocess, sys, tempfile, threading, time, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "release"
WH = str(BIN / "wormhole.exe")


class Server:
    def __enter__(self):
        self.p = subprocess.Popen([str(BIN / "wormhole-testserver.exe"), "127.0.0.1:0"], stdout=subprocess.PIPE, text=True)
        self.base = self.p.stdout.readline().split("/file.bin")[0]
        return self

    def __exit__(self, *_):
        self.p.kill()
        self.p.wait()


def tools(a):
    t = {
        "wormhole": lambda u, d: [WH, "get", u, "-d", d, "-q", "--no-memory", *a.extra.split()],
        "curl": lambda u, d: ["curl.exe", "-s", "-o", f"{d}/f", u],
    }
    if a.old:
        t["old wormhole"] = lambda u, d: [a.old, "get", u, "-d", d, "-q", "--no-memory"]
    if a.aria2:
        t["aria2 x16"] = lambda u, d: [a.aria2, "-q", "-x16", "-s16", "-k1M", "--file-allocation=none", "-d", d, "-o", "f", u]
    return t


def once(cmd, url, size):
    d = tempfile.mkdtemp(prefix="whbench")
    try:
        t = time.perf_counter()
        r = subprocess.run(cmd(url, d), capture_output=True, text=True)
        t = time.perf_counter() - t
        files = list(Path(d).iterdir())
        ok = r.returncode == 0 and len(files) == 1 and files[0].stat().st_size == size
        return t if ok else None
    finally:
        shutil.rmtree(d, ignore_errors=True)


def report(rows, size):
    for name, scenario, times in sorted(rows, key=lambda r: (r[1], r[0])):
        good = [t for t in times if t]
        if not good:
            print(f"{scenario:28} {name:12} FAILED")
            continue
        m = statistics.median(good)
        print(f"{scenario:28} {name:12} {m:7.2f} s median  {size/1e6/m:7.1f} MB/s  (min {min(good):.2f}, max {max(good):.2f}, {len(good)}/{len(times)} ok)")


def capped(a):
    """One tool at a time, in turns, so that they do not slow each other down."""
    size = 100_000_000
    scenarios = {
        "cap 2.5 MB/s each": "cap=2500000",
        "cap + 100 ms latency": "cap=2500000&latency=100",
        "cap + resets": "cap=2500000&reset=4000000",
        "cap + 1 in 5 very slow": "cap=2500000&slow=5",
        "limit of 6 connections": "cap=2500000&maxconn=6",
    }
    with Server() as s:
        for label, q in scenarios.items():
            # One connection at a fixed rate always takes 40 s here, so curl is left out.
            t = {n: c for n, c in tools(a).items() if n != "curl"}
            alternate(t, f"{s.base}/f.bin?size={size}&{q}", size, a.runs, label)


LINES = {
    "100 MB, 100 Mbit/s": (100, "total=12500000"),
    "100 MB, far away": (100, "total=12500000&rtt=80"),
    "20 MB": (20, "total=12500000"),
    "20 MB, far away": (20, "total=12500000&rtt=80"),
    "1 GB, 1 Gbit/s": (1000, "total=125000000"),
    "1 GB, 100 Mbit/s": (1000, "total=12500000"),
}


def line(a):
    """The user's own connection is the limit. Shows what each program wastes of it.
    "floor" is eight curls that discard the data: as fast as this server can be."""

    def floor(url, size):
        step = size // 8
        ps = [subprocess.Popen(["curl.exe", "-s", "-o", "NUL", "-r", f"{i * step}-{size - 1 if i == 7 else (i + 1) * step - 1}", url]) for i in range(8)]
        return all([p.wait() == 0 for p in ps])

    def get(cmd):
        def run(url, size):
            d = tempfile.mkdtemp(prefix="whbench")
            r = subprocess.run(cmd(url, d), capture_output=True)
            run.folder = d
            return r.returncode == 0

        return run

    kinds = {"floor": floor} | {n: get(c) for n, c in tools(a).items() if n != "curl"}
    if a.ablate:
        kinds |= {" ".join(f): get(variant(*f)) for f in ([x] for x in a.ablate)}
    for label, (mb, q) in LINES.items():
        if a.only not in label:
            continue
        size, rows = mb * 1_000_000, {n: [] for n in kinds}
        for i in range(a.runs):
            order = list(kinds.items())
            for name, run in order[i % len(order):] + order[: i % len(order)]:
                with Server() as s:
                    t = time.perf_counter()
                    ok = run(f"{s.base}/f.bin?size={size}&{q}", size)
                    t, end = time.perf_counter() - t, time.perf_counter()
                    x = json.load(urllib.request.urlopen(f"{s.base}/stats"))
                    asked = time.perf_counter() - end
                if name != "floor":
                    shutil.rmtree(run.folder, ignore_errors=True)
                if ok:
                    rows[name].append((t, (x["sent"] - size) / 1e6, t + asked - x["begun"], x["last"] - asked, x["connections"]))
        print(label)
        for name, rs in rows.items():
            if not rs:
                print(f"  {name:16} FAILED")
                continue
            m = [statistics.median(c) for c in zip(*rs)]
            print(f"  {name:16} {m[0]:7.3f} s median (min {min(r[0] for r in rs):.3f}, max {max(r[0] for r in rs):.3f}, {len(rs)}/{a.runs} ok)"
                  f"  wasted {m[1]:5.2f} MB  before connecting {m[2]:.3f} s  after the last byte {m[3]:.3f} s  {m[4]:.0f} connections", flush=True)


def raw(a):
    size = 1_000_000_000
    times = {n: [] for n in tools(a)}
    with Server() as s:
        for i in range(a.runs):
            order = list(tools(a).items())
            for name, cmd in order[i % len(order):] + order[: i % len(order)]:
                times[name].append(once(cmd, f"{s.base}/f.bin?size={size}", size))
    report([(n, "no limits (loopback)", t) for n, t in times.items()], size)


def variant(*flags):
    return lambda u, d: [WH, "get", u, "-d", d, "-q", "--no-memory", *flags]


def ablate(a):
    """Switches off one technique at a time."""
    size, rows, jobs = 100_000_000, [], []
    variants = {
        "all on": [], "no tuning": ["--fixed"], "no steal": ["--no-steal"], "no hedge": ["--no-hedge"],
        "no recycle": ["--no-recycle"], "no s/h/r": ["--no-steal", "--no-hedge", "--no-recycle"],
    }
    scenarios = {"even connections": "cap=1500000", "1 in 5 very slow": "cap=1500000&slow=5"}

    def job(name, flags, label, q):
        with Server() as s:
            rows.append((name, label, [once(variant(*flags), f"{s.base}/f.bin?size={size}&{q}", size) for _ in range(a.runs)]))

    for label, q in scenarios.items():
        for name, flags in variants.items():
            jobs.append(threading.Thread(target=job, args=(name, flags, label, q)))
    [j.start() for j in jobs]
    [j.join() for j in jobs]
    report(rows, size)


def recycle(a):
    """Does replacing slow connections help when the number of connections is limited?"""
    size, rows, jobs = 150_000_000, [], []

    def job(name, flags, q):
        with Server() as s:
            rows.append((name, q, [once(variant("-x", "12", "-s", "12", *flags), f"{s.base}/f.bin?size={size}&{q}", size) for _ in range(a.runs)]))

    for q in ("cap=1500000&slow=3", "cap=1500000&slow=5"):
        for name, flags in {"recycle": [], "no recycle": ["--no-recycle"]}.items():
            jobs.append(threading.Thread(target=job, args=(name, flags, q)))
    [j.start() for j in jobs]
    [j.join() for j in jobs]
    report(rows, size)


def alternate(variants, url, size, runs, label):
    times = {n: [] for n in variants}
    for i in range(runs):
        order = list(variants.items())
        for name, cmd in order[i % len(order):] + order[: i % len(order)]:
            times[name].append(once(cmd, url, size))
    report([(n, label, t) for n, t in times.items()], size)


def disk(a):
    size = 1_000_000_000
    v = {"buffered": ["--buffered"], "unbuffered": []}
    with Server() as s:
        alternate({n: variant(*f) for n, f in v.items()}, f"{s.base}/f.bin?size={size}", size, a.runs, "disk mode")


def web(a):
    """Real servers. Keep the traffic modest."""
    for url in a.url:
        head = subprocess.run(["curl.exe", "-sIL", url], capture_output=True, text=True).stdout.lower()
        size = int(head.rsplit("content-length:", 1)[1].split()[0])
        follow = dict(tools(a), curl=lambda u, d: ["curl.exe", "-sL", "-o", f"{d}/f", u])
        alternate(follow, url, size, a.runs, url.split("/")[2][:28])


def crash(a):
    """Kills the process at random moments, resumes, and compares hashes."""
    # Progress is not saved in the last 10 s, so a shorter download would never be resumed.
    size = 220_000_000

    def digest(p):
        with open(p, "rb") as f:
            return hashlib.file_digest(f, "sha256").hexdigest()

    with Server() as s:
        url = f"{s.base}/f.bin?size={size}&cap=1000000"
        d = tempfile.mkdtemp(prefix="whcrash")
        subprocess.run(["curl.exe", "-s", "-o", f"{d}/want", f"{s.base}/f.bin?size={size}"], check=True)
        kills = resumed = 0
        for trial in range(3):
            out = f"{d}/{trial}"
            for last in (False, False, True):
                p = subprocess.Popen([WH, "get", url, "-d", out, "-q", "--no-memory", "-x", "16"], stdout=subprocess.PIPE, text=True)
                try:
                    p.wait(None if last else random.uniform(2.0, 6.0))
                    break
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()
                    kills += 1
            text = p.stdout.read().strip()
            resumed += "resumed from" in text
            same = p.returncode == 0 and digest(f"{out}/f.bin") == digest(f"{d}/want")
            print("crash test:", "identical" if same else "CORRUPT", "|", text.split("|", 1)[-1].strip())
            if not same:
                sys.exit(1)
        print(f"killed {kills} times, resumed {resumed} of 3")
        if not resumed:
            sys.exit("nothing was resumed")
        shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["capped", "line", "raw", "crash", "ablate", "recycle", "disk", "web"])
    ap.add_argument("--aria2")
    ap.add_argument("--old", help="an earlier wormhole.exe to compare with")
    ap.add_argument("--only", default="", help="for line: cases whose name contains this")
    ap.add_argument("--ablate", nargs="*", default=[], type=lambda f: "--" + f, help="for line: also run with these switches, without the dashes")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--url", action="append", default=[])
    ap.add_argument("--extra", default="", help="extra options for Wormhole")
    a = ap.parse_args()
    globals()[a.mode](a)
