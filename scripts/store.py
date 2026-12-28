"""Packs the browser extension for the Chrome and Edge stores.

usage: store.py OUT.zip

The files are the same as in the installer. Only the "key" in the manifest is left out, because the stores
refuse it and give the extension an ID of their own. crates/ipc has to know that ID before the store copy
can reach the app.
"""
import json, sys, zipfile
from pathlib import Path

EXTENSION = Path(__file__).resolve().parent.parent / "extension"

with zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED) as z:
    for f in sorted(EXTENSION.rglob("*")):
        if not f.is_file():
            continue
        name = f.relative_to(EXTENSION).as_posix()
        if name == "manifest.json":
            manifest = json.loads(f.read_text(encoding="utf-8"))
            del manifest["key"]
            z.writestr(name, json.dumps(manifest, indent=2) + "\n")
        else:
            z.write(f, name)
    print(f"{sys.argv[1]}: {len(z.namelist())} files, version {manifest['version']}")
