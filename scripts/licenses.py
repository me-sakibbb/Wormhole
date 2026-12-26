"""Writes THIRD-PARTY-LICENSES.txt: the license texts of every library inside the app.

usage: python scripts/licenses.py      (after "pnpm install" in app)
Run it again whenever Cargo.lock or app/pnpm-lock.yaml changes.
"""
import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FILES = re.compile(r"(licen[sc]e|copying|notice|unlicense)", re.I)


def texts(folder):
    files = sorted(f for f in folder.iterdir() if f.is_file() and FILES.match(f.name))
    return ["\n".join(line.rstrip() for line in f.read_text("utf-8", "replace").splitlines()).strip() for f in files]


def crates():
    cmd = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc"]
    meta = json.loads(subprocess.run(cmd, cwd=ROOT, check=True, capture_output=True).stdout)
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    # Libraries used only by tests are not part of the app.
    todo, seen = [p["id"] for p in meta["packages"] if p["name"] in ("wormhole-app", "wormhole-host")], set()
    while todo:
        i = todo.pop()
        if i not in seen:
            seen.add(i)
            todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] != "dev" for k in d["dep_kinds"])]
    for p in meta["packages"]:
        if p["id"] in seen and p["source"]:
            yield p["name"], p["version"], p["license"], p["repository"], p["authors"], Path(p["manifest_path"]).parent


def scripts():
    for name in ("react", "react-dom", "scheduler", "@tauri-apps/api", "@tauri-apps/plugin-dialog"):
        folder = ROOT / "app/node_modules" / name
        if not folder.exists():  # Only needed by react-dom, so pnpm keeps it beside that.
            folder = (ROOT / "app/node_modules/react-dom").resolve().parent / name
        p = json.loads((folder / "package.json").read_text("utf-8"))
        repo = p.get("repository") or ""
        yield name, p["version"], p["license"], repo if isinstance(repo, str) else repo["url"], [], folder


groups, bare = {}, []
for name, version, license, repo, authors, folder in sorted([*crates(), *scripts()], key=lambda p: (p[0], p[1])):
    line = f"{name} {version} ({license}) {repo or ''}".strip()
    found = texts(folder)
    for text in found:
        groups.setdefault(text, []).append(line)
    if not found:
        bare.append(line + (f"\n    by {', '.join(authors)}" if authors else ""))

rule = "=" * 80
out = ["Wormhole contains the following libraries. Each keeps its own license.",
       "The source code of each is available at the address next to its name."]
for text, names in sorted(groups.items(), key=lambda g: g[1][0]):
    out += [rule, "\n".join(names), "-" * 80, text]
out += [rule, "These name their license but do not include its text. The texts of the same licenses are above.", "\n".join(bare)]
(ROOT / "THIRD-PARTY-LICENSES.txt").write_text("\n\n".join(out) + "\n", "utf-8", newline="\n")
print(f"{sum(map(len, groups.values()))} entries, {len(groups)} different texts, {len(bare)} without a text")
