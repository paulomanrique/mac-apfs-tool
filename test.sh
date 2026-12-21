#!/bin/sh
set -eu
cd "$(dirname "$0")"
export MACOSX_DEPLOYMENT_TARGET=14.0
swiftc -parse-as-library -D MAC_APFS_TOOL_TEST app/Sources/*.swift app/Tests/Smoke.swift -o target/mac-apfs-tool-smoke
python3 - <<'PY'
from pathlib import Path
import os, tempfile, subprocess

with tempfile.TemporaryDirectory(prefix="mac-apfs-tool-test-") as folder:
    root = Path(folder).resolve()
    # Git and the smoke test run with no inherited GIT_* variable and with the
    # home, configuration and app data directory inside the temporary folder.
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    home, xdg = root / "env" / "home", root / "env" / "xdg"
    home.mkdir(parents=True)
    xdg.mkdir()
    env.update({
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(xdg),
        "GIT_CONFIG_GLOBAL": str(root / "env" / "gitconfig"),
        "GIT_CONFIG_NOSYSTEM": "1",
        "MAC_APFS_TOOL_DATA_DIR": str(root / "env" / "data"),
    })
    repos = root / "repos"
    repos.mkdir()
    for name in ("atlas-web", "orbit-api"):
        src = repos / name
        def git(*args):
            subprocess.run(["git", "-C", src, *args], check=True, env=env)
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
    subprocess.run(["target/mac-apfs-tool-smoke", repos], check=True, env=env)
PY
