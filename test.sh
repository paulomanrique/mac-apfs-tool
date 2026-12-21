#!/bin/sh
set -eu
cd "$(dirname "$0")"
export MACOSX_DEPLOYMENT_TARGET=14.0
swiftc -parse-as-library -D MAC_APFS_TOOL_TEST app/Sources/*.swift app/Tests/Smoke.swift -o target/mac-apfs-tool-smoke
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
python3 - <<'PY'
from pathlib import Path
import tempfile, subprocess

with tempfile.TemporaryDirectory(prefix="mac-apfs-tool-test-") as folder:
    root = Path(folder).resolve()
    for name in ("atlas-web", "orbit-api"):
        src = root / name
        def git(*args):
            subprocess.run(["git", "-C", src, *args], check=True)
        src.mkdir()
        git("init", "--template=", "-q", "-b", "main")
        (src / "example").write_bytes(b"sample" * 250000)
        git("add", "example")
        git("-c", "user.name=fixture", "-c", "user.email=fixture@localhost", "commit", "-qm", "test")
        if name == "atlas-web":
            git("worktree", "add", "-q", "--detach", "../wt 1")
            git("worktree", "add", "-q", "-b", "feat/dashboard", "../wt 2")
        else:
            git("worktree", "add", "-q", "-b", "feat/cache", "../wt 3")
    subprocess.run(["target/mac-apfs-tool-smoke", root], check=True)
PY
