"""Makes the release build and puts the plugin zip in dist/.

The build leaves no folder names of this machine in the DLL.
"""
import hashlib
import json
import os
import subprocess
import zipfile
from pathlib import Path

root = Path(__file__).resolve().parent.parent
plugin = json.loads((root / "plugin.json").read_text(encoding="utf-8"))

flags = [f"--remap-path-prefix={root}=.", f"--remap-path-prefix={Path.home()}=~", "-Clink-arg=/PDBALTPATH:%_PDB%"]
env = {**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)}
subprocess.run(["cargo", "build", "--release", "--locked", "--target", "i686-pc-windows-msvc"], cwd=root, env=env, check=True)
dll = root / "target/i686-pc-windows-msvc/release" / plugin["entry"]
if Path.home().name.encode().lower() in dll.read_bytes().lower():
    raise SystemExit("the DLL names this machine's user folder")


def pack(name, files):
    out = root / "dist" / name
    out.parent.mkdir(exist_ok=True)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for f in files:
            info = zipfile.ZipInfo(f.name)  # a fixed date, so the same input gives the same file
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, f.read_bytes())
    return out


made = [
    pack(f"{plugin['id']}-{plugin['version']}.zip", [root / "plugin.json", dll, root / "README.md", root / "LICENSE"]),
]
for f in [dll, *made]:
    print(f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}")
