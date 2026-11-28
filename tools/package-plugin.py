#!/usr/bin/env python3
"""Build an installable plugin ZIP from a manifest and a compiled executable."""
import argparse
import json
from pathlib import Path
import re
from zipfile import ZipFile, ZIP_DEFLATED

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("manifest", type=Path)
parser.add_argument("program", type=Path)
parser.add_argument("output", type=Path)
parser.add_argument("assets", type=Path, nargs="*", help="runtime files or license notices")
args = parser.parse_args()
manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
plugin_id = manifest.get("id", "")
if manifest.get("api") != 1 or not re.fullmatch(r"[a-z0-9-]{1,64}", plugin_id):
    parser.error("expected a manifest for plugin API 1 with a valid ID")
program = "plugin.exe" if args.program.suffix.lower() == ".exe" else "plugin"
files = [(args.manifest, "plugin.json"), (args.program, program)]
files.extend((asset, asset.name) for asset in args.assets)
if len({name for _, name in files}) != len(files):
    parser.error("duplicate filename in package")
for path, _ in files:
    if not path.is_file():
        parser.error(f"missing file: {path}")
with ZipFile(args.output, "x", compression=ZIP_DEFLATED) as archive:
    for path, name in files:
        archive.write(path, f"{plugin_id}/{name}")
