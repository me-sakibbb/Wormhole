"""Installs IDM, Free Download Manager and JDownloader and prepares them for compare.py.

usage: rivals.py highest|default [--here]

Meant for GitHub's machines, which are thrown away afterwards. --here is needed anywhere else, because
this really installs the three programs, and IDM is a 30-day trial.
highest gives each its own maximum of connections per file: IDM 32, FDM 15, JDownloader 20.
default leaves them as they are after installing: IDM 8, FDM 15, JDownloader 1.
Every installer comes from its maker's own server and must carry its maker's signature. They are not kept
or passed on, because their licenses do not allow that. The versions end up in rivals.json.
"""
import json, os, re, sqlite3, subprocess, sys, tempfile, time, urllib.request, winreg
from pathlib import Path

from compare import FDM, FDM_DIR, IDM, JD, JDownloader, start_fdm

AGENT = {"User-Agent": "Mozilla/5.0"}
WINGET = "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/manifests/a/AppWork/JDownloader/2.0/AppWork.JDownloader.installer.yaml"


def text(url):
    with urllib.request.urlopen(urllib.request.Request(url, headers=AGENT), timeout=60) as r:
        return r.read().decode("utf-8", "replace")


def powershell(command):
    return subprocess.run(["powershell", "-NoProfile", "-Command", command], capture_output=True, text=True, check=True).stdout.strip()


def version(path):
    return powershell(f"(Get-Item -LiteralPath '{path}').VersionInfo.ProductVersion").replace(", ", ".")


def kill(name):
    subprocess.run(["taskkill", "/f", "/im", name], capture_output=True)
    time.sleep(2)


def until(what, check, seconds=180):
    for _ in range(seconds):
        if check():
            return
        time.sleep(1)
    raise SystemExit(f"{what} did not happen within {seconds} s")


def install(url, maker, *switches, good=(0,)):
    path = Path(tempfile.mkdtemp(prefix="whrival")) / "setup.exe"
    for left in (2, 1, 0):
        r = subprocess.run(["curl.exe", "-fsSL", "--max-time", "300", "-A", AGENT["User-Agent"], "-o", path, url])
        if r.returncode == 0:
            break
        if not left:
            raise SystemExit(f"could not download {url}")
        time.sleep(10)
    signed = powershell(f"$s = Get-AuthenticodeSignature -LiteralPath '{path}'; \"$($s.Status) $($s.SignerCertificate.Subject)\"")
    if not signed.startswith("Valid ") or f"O={maker}" not in signed:
        raise SystemExit(f"{url}: not signed by {maker}: {signed}")
    code = subprocess.run([path, *switches], timeout=600).returncode
    if code not in good:
        raise SystemExit(f"{url}: the installer ended with {code}")
    print(f"installed {url}", flush=True)


def idm(highest):
    page = text("https://www.internetdownloadmanager.com/download.html")
    install(re.search(r"https://[\w.]*internetdownloadmanager\.com/idman\w+\.exe", page)[0], "Tonec Inc.", "/skipdlgs")
    until("installing IDM", lambda: os.path.exists(IDM))
    time.sleep(5)
    kill("IDMan.exe")
    if highest:
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, r"Software\DownloadManager") as k:
            winreg.SetValueEx(k, "MaxConnectionsNumber", 0, winreg.REG_DWORD, 32)
    subprocess.Popen([IDM])
    return version(IDM)


def fdm():
    install("https://files2.freedownloadmanager.org/6/latest/fdm_x64_setup.exe", "Softdeluxe LLC",
            "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/ALLUSERS")
    db = Path(os.environ["LOCALAPPDATA"]) / "Softdeluxe" / "Free Download Manager" / "db.sqlite"
    start_fdm()

    def ready():
        try:
            c = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
            try:
                return c.execute("select count(*) from Settings").fetchone()[0] > 0
            finally:
                c.close()
        except sqlite3.Error:
            return False  # Not there yet.

    until("the first start of FDM", ready)
    time.sleep(3)
    kill("fdm.exe")
    FDM_DIR.mkdir(exist_ok=True)
    c = sqlite3.connect(db)
    c.execute("insert or replace into Settings values('FixedDownloadPath', ?)", (str(FDM_DIR),))
    c.commit()
    c.close()
    start_fdm()
    return version(FDM)


def jdownloader(highest):
    # winget's list names the current address.
    url = re.search(r"https://installer\.jdownloader\.org/\S*windows-amd64\S*\.exe", text(WINGET))[0]
    install(url, "AppWork GmbH", "-q", good=(0, 22))
    folder = Path(JD).parent
    subprocess.Popen([JD])
    # It fetches the rest of itself first.
    until("the first start of JDownloader", (folder / "cfg" / "org.jdownloader.settings.GeneralSettings.json").exists, 300)
    time.sleep(20)
    kill("JDownloader2.exe")
    api = {"deprecatedapienabled": True, "deprecatedapilocalhostonly": True, "deprecatedapiport": 3128}
    general = {"maxsimultanedownloads": 1, **({"maxchunksperfile": 20} if highest else {})}
    for name, values in (("api.RemoteAPIConfig", api), ("settings.GeneralSettings", general)):
        path = folder / "cfg" / f"org.jdownloader.{name}.json"
        old = json.loads(path.read_text("utf-8")) if path.exists() else {}
        path.write_text(json.dumps({**old, **values}), "utf-8")
    JDownloader().restart()
    return f"2, revision {json.loads((folder / 'build.json').read_text('utf-8'))['JDownloaderRevision']}"


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in ("highest", "default"):
        raise SystemExit(__doc__)
    if not os.environ.get("GITHUB_ACTIONS") and "--here" not in sys.argv:
        raise SystemExit("This installs three programs on this PC. Add --here if you want that.")
    highest = sys.argv[1] == "highest"
    versions = {"IDM": idm(highest), "Free Download Manager": fdm(), "JDownloader": jdownloader(highest)}
    Path("rivals.json").write_text(json.dumps(versions))
    print(versions)


if __name__ == "__main__":
    main()
