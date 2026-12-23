#!/usr/bin/env python3
"""Write THIRD-PARTY-NOTICES.txt with the license of every crate in the binary.

Run it after changing a dependency. CI fails when the file is out of date.
"""
import json, subprocess, sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent
target = "aarch64-apple-darwin"
# The license file used for each crate, in order of preference.
names = ("LICENSE-MIT", "LICENSE-MIT0", "LICENSE_CC0", "LICENSE")

def cargo(*args):
    return subprocess.check_output(["cargo", *args], cwd=root, text=True)

# Build tools and procedural macros do not end up in the binary.
tree = cargo("tree", "--locked", "--target", target, "-e", "normal,no-proc-macro",
             "--prefix", "none", "-f", "{p}")
linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                            "--filter-platform", target))
parts = ["mac-apfs-tool includes the software below, each under its own license.\n"]
for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
    if package["source"] is None or (package["name"], "v" + package["version"]) not in linked:
        continue
    folder = Path(package["manifest_path"]).parent
    text = next((folder / name for name in names if (folder / name).is_file()), None)
    if text is None:
        sys.exit(f"no known license file in {package['name']} {package['version']}")
    parts.append(f"{package['name']} {package['version']}\n{package['repository']}\n\n"
                 + text.read_text(encoding="utf-8").strip() + "\n")
parts.append("Rust standard library\nhttps://github.com/rust-lang/rust\n\n"
             "Its notices come with the Rust toolchain. The app has them in\n"
             "Contents/Resources/RUST-LIBRARY-NOTICES.html.\n")
(root / "THIRD-PARTY-NOTICES.txt").write_text(("\n" + "=" * 78 + "\n\n").join(parts), encoding="utf-8")
