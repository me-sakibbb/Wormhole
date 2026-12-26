"""Compares Wormhole with other download managers on the local test server.

usage: compare.py OUT.json [--runs N] [--only TEXT] [--aria2 PATH] [--idm] [--fdm] [--jd]

The programs take turns, and the contents of every file are checked. Windows only.
Prepare them first, each at its own maximum of connections per file:
  IDM          Options, Connection: 32. Must be running.
  FDM          uses at most 15. Must be running. Its download folder must be the one in FDM_DIR.
  JDownloader  Advanced Settings: GeneralSettings Max Chunks Per File 20, RemoteAPI Deprecated Api
               Enabled on (localhost only, port 3128). Must be running.
The clock starts when a program is told to begin. JDownloader first inspects a link, which is not counted.
"""
import argparse, ctypes, hashlib, json, os, shutil, statistics, subprocess, tempfile, time, urllib.parse, urllib.request
from ctypes import wintypes
from pathlib import Path

from bench import WH, Server

IDM = r"C:\Program Files (x86)\Internet Download Manager\IDMan.exe"
FDM = r"C:\Program Files\Softdeluxe\Free Download Manager\fdm.exe"
JD = r"C:\Program Files\JDownloader\JDownloader2.exe"
FDM_DIR = Path(tempfile.gettempdir()) / "whbench-fdm"
LIMIT = 90  # Seconds per download; longer for files above 1 GB.
MB = 1_000_000
SCENARIOS = {
    "The site limits each connection": (100 * MB, "cap=2500000"),
    "Same, with a 1 GB file": (1000 * MB, "cap=2500000"),
    "Same, with a 3 GB file": (3000 * MB, "cap=2500000"),
    "Same, with 100 ms delay": (100 * MB, "cap=2500000&latency=100"),
    "Same, and connections keep breaking": (100 * MB, "cap=2500000&reset=4000000"),
    "Same, and 1 in 5 connections is very slow": (100 * MB, "cap=2500000&slow=5"),
    "Your own connection is the limit (100 Mbit/s)": (100 * MB, "total=12500000"),
    "Your own connection is the limit (1 Gbit/s), 1 GB": (1000 * MB, "total=125000000"),
    "Nothing limits the speed, 1 GB": (1000 * MB, ""),
    "Nothing limits the speed, 3 GB": (3000 * MB, ""),
    # Last, because JDownloader stays careful with an address that has refused connections.
    "Same, and at most 6 connections": (100 * MB, "cap=2500000&maxconn=6"),
}


def digest(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def arrived(path, size, start):
    """Waits for the finished file and returns the time it took."""
    while time.perf_counter() - start < LIMIT:
        try:
            if os.path.getsize(path) == size:
                return time.perf_counter() - start
        except OSError:
            pass  # Not there yet.
        time.sleep(0.005)
    return None


class Command:
    """A program that ends when the download does."""

    def __init__(self, args):
        self.args = args

    def get(self, url, name, d, size):
        t = time.perf_counter()
        try:
            r = subprocess.run(self.args(url, name, d), capture_output=True, timeout=LIMIT)
        except subprocess.TimeoutExpired:
            return None, None
        t = time.perf_counter() - t
        return (t if r.returncode == 0 else None), Path(d) / name

    def tidy(self, failed):
        pass


class Idm:
    def get(self, url, name, d, size):
        t = time.perf_counter()
        subprocess.Popen([IDM, "/n", "/d", url, "/p", d, "/f", name])
        return arrived(f"{d}/{name}", size, t), Path(d) / name

    def tidy(self, failed):
        close_windows("Download complete")
        if failed:
            subprocess.run(["taskkill", "/f", "/im", "IDMan.exe"], capture_output=True)
            time.sleep(1)
            subprocess.Popen([IDM])
            time.sleep(4)


class Fdm:
    def get(self, url, name, d, size):
        t = time.perf_counter()
        subprocess.Popen([FDM, "-fs", url])
        return arrived(FDM_DIR / name, size, t), FDM_DIR / name

    def tidy(self, failed):
        for f in FDM_DIR.iterdir():
            f.unlink(missing_ok=True)


class JDownloader:
    def call(self, path, *args):
        q = "&".join(urllib.parse.quote(json.dumps(a)) for a in args)
        with urllib.request.urlopen(f"http://127.0.0.1:3128{path}?{q}", timeout=20) as r:
            return json.loads(r.read() or b"{}").get("data")

    def restart(self):
        """Makes it forget which addresses refused connections."""
        subprocess.run(["taskkill", "/f", "/im", "JDownloader2.exe"], capture_output=True)
        time.sleep(2)
        subprocess.Popen([JD])
        for _ in range(60):
            time.sleep(1)
            try:
                self.call("/linkgrabberv2/isCollecting")
                break
            except OSError:
                pass  # Still starting.
        time.sleep(5)

    def get(self, url, name, d, size):
        if "maxconn" in url:
            self.restart()
        self.call("/linkgrabberv2/addLinks", {"links": f"directhttp://{url}", "destinationFolder": d, "autostart": False,
                                              "packageName": name, "overwritePackagizerRules": True})
        for _ in range(200):
            links = self.call("/linkgrabberv2/queryLinks", {"availability": True, "maxResults": -1, "startAt": 0})
            if links and links[0].get("availability") == "ONLINE":
                break
            time.sleep(0.1)
        else:
            return None, None
        time.sleep(0.5)
        t = time.perf_counter()
        self.call("/linkgrabberv2/moveToDownloadlist", [x["uuid"] for x in links], [])
        self.call("/downloadcontroller/start")
        return arrived(f"{d}/{name}", size, t), Path(d) / name

    def tidy(self, failed):
        if failed:
            self.call("/downloadcontroller/stop")
            time.sleep(2)
        for api in ("/downloadsV2", "/linkgrabberv2"):
            links = self.call(f"{api}/queryLinks", {"maxResults": -1, "startAt": 0}) or []
            if links:
                self.call(f"{api}/removeLinks", [x["uuid"] for x in links], [])


def close_windows(title):
    user = ctypes.windll.user32

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def visit(h, _):
        text = ctypes.create_unicode_buffer(200)
        user.GetWindowTextW(h, text, 200)
        if text.value == title:
            user.PostMessageW(h, 0x10, 0, 0)
        return True

    user.EnumWindows(visit, 0)


def once(tool, base, query, size, want):
    global LIMIT
    LIMIT = max(90, size // (12 * MB))
    # An SSD is fast only for the first few GB. This lets it recover, so that nobody pays for the program before.
    time.sleep(size / MB / 150)
    d = tempfile.mkdtemp(prefix="whbench")
    name = os.path.basename(d) + ".bin"
    t = None
    try:
        t, path = tool.get(f"{base}/{name}?size={size}&{query}", name, d, size)
        if t:
            time.sleep(0.3)
            if digest(path) != want:
                raise SystemExit(f"{type(tool).__name__}: wrong contents, or looked at too early")
        return t and round(t, 3)
    finally:
        tool.tidy(t is None)
        shutil.rmtree(d, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--only", default="")
    ap.add_argument("--aria2")
    for n in ("idm", "fdm", "jd"):
        ap.add_argument(f"--{n}", action="store_true")
    a = ap.parse_args()
    tools = {"Wormhole": Command(lambda u, n, d: [WH, "get", u, "-d", d, "-q", "--no-memory"])}
    if a.fdm:
        FDM_DIR.mkdir(exist_ok=True)
        tools["Free Download Manager"] = Fdm()
    if a.aria2:
        tools["aria2"] = Command(lambda u, n, d: [a.aria2, "-q", "-x16", "-s16", "-k1M", "--file-allocation=none", "-d", d, "-o", n, u])
    if a.jd:
        tools["JDownloader"] = JDownloader()
    if a.idm:
        tools["IDM"] = Idm()
    ctypes.windll.kernel32.SetThreadExecutionState(0x80000001)  # Keeps the PC awake until this ends.
    results, sums = {}, {}
    for label, (size, query) in SCENARIOS.items():
        if a.only not in label:
            continue
        with Server() as s:
            if size not in sums:
                sums[size] = hashlib.sha256()
                with urllib.request.urlopen(f"{s.base}/f.bin?size={size}") as r:
                    while part := r.read(1 << 20):
                        sums[size].update(part)
            times = {n: [] for n in tools}
            for i in range(a.runs):
                order = list(tools.items())
                for name, tool in order[i % len(order):] + order[: i % len(order)]:
                    times[name].append(once(tool, s.base, query, size, sums[size].hexdigest()))
        results[label] = times
        for name, ts in times.items():
            good = [t for t in ts if t]
            print(f"{label:46} {name:22} {statistics.median(good) if good else float('nan'):6.2f} s  {len(good)}/{len(ts)}  {ts}", flush=True)
        Path(a.out).write_text(json.dumps({"seconds": results}, indent=1))


if __name__ == "__main__":
    main()
