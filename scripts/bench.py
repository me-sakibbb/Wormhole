"""Compares Wormhole with other tools against the local test server.

usage: bench.py capped|raw|crash|ablate|disk|web [--aria2 PATH] [--runs N]
"""
import argparse, hashlib, os, random, shutil, statistics, subprocess, sys, tempfile, threading, time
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
    size = 100_000_000
    scenarios = {
        "cap 2.5 MB/s each": "cap=2500000",
        "cap + 100 ms latency": "cap=2500000&latency=100",
        "cap + resets": "cap=2500000&reset=4000000",
        "cap + 1 in 5 very slow": "cap=2500000&slow=5",
        "limit of 6 connections": "cap=2500000&maxconn=6",
    }
    rows, jobs = [], []

    def job(name, cmd, label, q, runs):
        with Server() as s:
            rows.append((name, label, [once(cmd, f"{s.base}/f.bin?size={size}&{q}", size) for _ in range(runs)]))

    for label, q in scenarios.items():
        for name, cmd in tools(a).items():
            if name == "curl" and label != "cap 2.5 MB/s each":
                continue  # One connection at a fixed rate: one scenario says it all.
            jobs.append(threading.Thread(target=job, args=(name, cmd, label, q, 1 if name == "curl" else a.runs)))
    [j.start() for j in jobs]
    [j.join() for j in jobs]
    report(rows, size)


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
    size = 60_000_000

    def digest(p):
        with open(p, "rb") as f:
            return hashlib.file_digest(f, "sha256").hexdigest()

    with Server() as s:
        url = f"{s.base}/f.bin?size={size}&cap=1000000"
        d = tempfile.mkdtemp(prefix="whcrash")
        subprocess.run(["curl.exe", "-s", "-o", f"{d}/want", f"{s.base}/f.bin?size={size}"], check=True)
        kills = 0
        for trial in range(3):
            out = f"{d}/{trial}"
            while True:
                p = subprocess.Popen([WH, "get", url, "-d", out, "-q", "--no-memory", "-x", "16"], stdout=subprocess.PIPE, text=True)
                try:
                    p.wait(random.uniform(1.0, 4.5))
                    break
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()
                    kills += 1
            text = p.stdout.read().strip()
            same = p.returncode == 0 and digest(f"{out}/f.bin") == digest(f"{d}/want")
            print("crash test:", "identical" if same else "CORRUPT", "|", text.split("|", 1)[-1].strip())
            if not same:
                sys.exit(1)
        print(f"killed {kills} times")
        shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["capped", "raw", "crash", "ablate", "recycle", "disk", "web"])
    ap.add_argument("--aria2")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--url", action="append", default=[])
    ap.add_argument("--extra", default="", help="extra options for Wormhole")
    a = ap.parse_args()
    globals()[a.mode](a)
