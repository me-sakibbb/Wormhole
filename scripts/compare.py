"""Compares Wormhole with other download managers on the local test server.

usage: compare.py OUT.json [--runs N] [--only TEXT] [--web] [--defaults]
                  [--aria2 PATH] [--gopeed PATH] [--motrix FOLDER] [--ab FOLDER] [--idm] [--fdm] [--jd]

The programs take turns, and the contents of every file are checked. Windows only.
Prepare them first, each at its own maximum of connections per file:
  IDM          Options, Connection: 32. Must be running.
  FDM          uses at most 15. Must be running. Its download folder must be the one in FDM_DIR.
  JDownloader  Advanced Settings: GeneralSettings Max Chunks Per File 20, RemoteAPI Deprecated Api
               Enabled on (localhost only, port 3128). Must be running.
  Gopeed       PATH is its command line program, built from cmd/gopeed of its source. Up to 256.
  Motrix       FOLDER is the unpacked zip. Its own aria2 runs with the options of its "maximum" profile: 64.
  AB Download Manager  FOLDER is the unpacked zip. This script writes its settings, with 256 connections, and
               starts it. Use it only on a PC where nobody uses that program, such as GitHub's.
--defaults leaves each program at the connections it uses when nobody changes a setting.
--web downloads files from large public servers instead. The line of the PC decides those results.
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
    "Same, with a 10 GB file": (10000 * MB, "cap=2500000"),
    "Limit of 1 MB/s per connection": (100 * MB, "cap=1000000"),
    "Limit of 10 MB/s per connection, 300 MB": (300 * MB, "cap=10000000"),
    "Same, with 100 ms delay": (100 * MB, "cap=2500000&latency=100"),
    "Same, with 100 ms delay, 3 GB": (3000 * MB, "cap=2500000&latency=100"),
    "Same, and connections keep breaking": (100 * MB, "cap=2500000&reset=4000000"),
    "Same, and connections keep breaking, 3 GB": (3000 * MB, "cap=2500000&reset=4000000"),
    "Same, and 1 in 5 connections is very slow": (100 * MB, "cap=2500000&slow=5"),
    "Same, and 1 in 5 connections is very slow, 3 GB": (3000 * MB, "cap=2500000&slow=5"),
    "Your own connection is the limit (100 Mbit/s)": (100 * MB, "total=12500000"),
    "Same, and the server is far away": (100 * MB, "total=12500000&rtt=80"),
    "Your own connection is the limit (1 Gbit/s), 1 GB": (1000 * MB, "total=125000000"),
    "Your own connection is the limit (1 Gbit/s), 10 GB": (10000 * MB, "total=125000000"),
    "Nothing limits the speed, 1 GB": (1000 * MB, ""),
    "Nothing limits the speed, 3 GB": (3000 * MB, ""),
    "Nothing limits the speed, 10 GB": (10000 * MB, ""),
    # Last, because JDownloader stays careful with an address that has refused connections.
    "Same, and at most 6 connections": (100 * MB, "cap=2500000&maxconn=6"),
    "Same, and at most 6 connections, 1 GB": (1000 * MB, "cap=2500000&maxconn=6"),
}


# Large companies' servers only, so that nobody's small server has to carry the test.
WEB = {
    "Linux source code, kernel.org": "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.tar.xz",
    "Go, Google": "https://dl.google.com/go/go1.24.0.windows-amd64.zip",
    "Firefox, Mozilla": "https://ftp.mozilla.org/pub/firefox/releases/140.0/win64/en-US/Firefox%20Setup%20140.0.msi",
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


class Waiting:
    """Wormhole already running, as its app is. Told what to download through its input."""

    def __init__(self, exe, *switches, trace=None):
        env = {**os.environ, "WORMHOLE_TRACE": str(time.time())} if trace else None
        self.p = subprocess.Popen([exe, "get", "-", "-q", "--no-memory", *switches], stdin=subprocess.PIPE,
                                  stdout=subprocess.DEVNULL, stderr=trace or subprocess.DEVNULL, env=env, text=True, encoding="utf-8")
        time.sleep(0.5)

    def get(self, url, name, d, size):
        t = time.perf_counter()
        self.p.stdin.write(f"{d}\t{url}\n")
        self.p.stdin.flush()
        return arrived(f"{d}/{name}", size, t), Path(d) / name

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


class AbDownloadManager:
    API = "http://127.0.0.1:15151"
    KEY = {"X-Api-Key": "benchmark"}

    def __init__(self, folder, connections):
        config = Path.home() / ".abdm" / "config"
        config.mkdir(parents=True, exist_ok=True)
        # An unfinished file gets another name, so that the right name means it is complete.
        (config / "appSettings.json").write_text(json.dumps({
            "threadCount": connections, "apiAuthEnabled": True, "apiAuthKey": self.KEY["X-Api-Key"], "appendExtensionToIncompleteDownloads": True, "autoStartOnBoot": False,
            "showDownloadProgressDialog": False, "showDownloadCompletionDialog": False, "notificationSound": False}))
        self.p = subprocess.Popen([Path(folder) / "ABDownloadManager.exe", "--background"])
        for _ in range(60):
            time.sleep(1)
            try:
                urllib.request.urlopen(urllib.request.Request(f"{self.API}/queues", headers=self.KEY), timeout=5).read()
                break
            except OSError:
                pass  # Still starting.
        else:
            raise SystemExit("AB Download Manager did not start")
        time.sleep(5)

    def get(self, url, name, d, size):
        body = json.dumps({"downloadSource": {"type": "http", "link": url}, "folder": d, "name": name, "startDownload": True})
        ask = urllib.request.Request(f"{self.API}/start-headless-download", body.encode(), {"Content-Type": "application/json", **self.KEY})
        t = time.perf_counter()
        urllib.request.urlopen(ask, timeout=20).read()
        return arrived(f"{d}/{name}", size, t), Path(d) / name

    def tidy(self, failed):
        pass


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


def once(tool, base, query, size, want, url=None):
    global LIMIT
    LIMIT = max(90, size // (12 * MB))
    # An SSD is fast only for the first few GB. This lets it recover, so that nobody pays for the program before.
    time.sleep(size / MB / 150)
    d = tempfile.mkdtemp(prefix="whbench")
    # Some programs always take the name from the address.
    name = urllib.parse.unquote(url.rsplit("/", 1)[1]) if url else os.path.basename(d) + ".bin"
    t = None
    try:
        t, path = tool.get(url or f"{base}/{name}?size={size}&{query}", name, d, size)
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
    ap.add_argument("--web", action="store_true")
    ap.add_argument("--defaults", action="store_true")
    for n in ("aria2", "gopeed", "motrix", "ab"):
        ap.add_argument(f"--{n}")
    for n in ("idm", "fdm", "jd"):
        ap.add_argument(f"--{n}", action="store_true")
    a = ap.parse_args()
    tools = {"Wormhole": Command(lambda u, n, d: [WH, "get", u, "-d", d, "-q", "--no-memory"])}
    if a.fdm:
        FDM_DIR.mkdir(exist_ok=True)
        tools["Free Download Manager"] = Fdm()
    if a.aria2:
        many = [] if a.defaults else ["-x16", "-s16", "-k1M", "--file-allocation=none"]
        tools["aria2"] = Command(lambda u, n, d: [a.aria2, "-q", *many, "-d", d, "-o", n, u])
    if a.gopeed:
        tools["Gopeed"] = Command(lambda u, n, d: [a.gopeed, "-C", "16" if a.defaults else "256", "-D", d, u])
    if a.motrix:
        extra = Path(a.motrix) / "resources" / "extra"
        # Its profiles "auto", which is the default, and "maximum".
        profile = ["-s16", "-k4M", "--disk-cache=32M"] if a.defaults else ["-s64", "-k1M", "--disk-cache=64M"]
        tools["Motrix"] = Command(lambda u, n, d: [extra / "win32" / "x64" / "aria2c.exe", f"--conf-path={extra / 'aria2.conf'}", "-q", "-x64", *profile,
                                                   "--file-allocation=none", "-d", d, "-o", n, u])
    if a.ab:
        tools["AB Download Manager"] = AbDownloadManager(a.ab, 8 if a.defaults else 256)
    if a.jd:
        tools["JDownloader"] = JDownloader()
    if a.idm:
        tools["IDM"] = Idm()
    ctypes.windll.kernel32.SetThreadExecutionState(0x80000001)  # Keeps the PC awake until this ends.
    results, sums, used = {}, {}, {}

    def turns(label, get):
        times = {n: [] for n in tools}
        for i in range(a.runs):
            order = list(tools.items())
            for name, tool in order[i % len(order):] + order[: i % len(order)]:
                times[name].append(get(tool))
        results[label] = times
        for name, ts in times.items():
            good = [t for t in ts if t]
            print(f"{label:46} {name:22} {statistics.median(good) if good else float('nan'):6.2f} s  {len(good)}/{len(ts)}  {ts}", flush=True)
        Path(a.out).write_text(json.dumps({"connections": used, "seconds": results}, indent=1))

    if a.web:
        for label, url in WEB.items():
            if a.only in label:
                with urllib.request.urlopen(url) as r:
                    data = r.read()
                turns(label, lambda tool: once(tool, None, None, len(data), hashlib.sha256(data).hexdigest(), url))
        return
    # Shows that every program really has the setting it should have.
    for name, tool in tools.items():
        with Server() as s:
            size = 200 * MB
            with urllib.request.urlopen(f"{s.base}/f.bin?size={size}") as r:
                want = hashlib.sha256(r.read()).hexdigest()
            once(tool, s.base, "cap=2500000", size, want)
            with urllib.request.urlopen(f"{s.base}/stats") as r:
                used[name] = json.loads(r.read())["connections"]
    print("connections opened for 200 MB:", used, flush=True)
    for label, (size, query) in SCENARIOS.items():
        if a.only != label and (a.only not in label or a.only in SCENARIOS):
            continue
        with Server() as s:
            if size not in sums:
                sums[size] = hashlib.sha256()
                with urllib.request.urlopen(f"{s.base}/f.bin?size={size}") as r:
                    while part := r.read(1 << 20):
                        sums[size].update(part)
            turns(label, lambda tool: once(tool, s.base, query, size, sums[size].hexdigest()))


if __name__ == "__main__":
    main()
