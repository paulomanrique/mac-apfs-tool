#!/bin/sh
set -eu
cd "$(dirname "$0")"

# Usage: ./test.sh [LANGUAGE...]
# Runs the app in each language given: by default English, Brazilian Portuguese
# and Arabic, which lays the window out from right to left.
[ $# -gt 0 ] || set -- en pt-BR ar
for language in "$@"; do
  case $language in */*) false ;; *) [ -d "app/Resources/$language.lproj" ] ;; esac || { echo "test.sh: no app/Resources/$language.lproj" >&2; exit 2; }
done

# The language files first: they are cheap to check, and a wrong one would make
# the runs below fail for a confusing reason.
python3 app/Tests/localization.py

swiftc -target "$(uname -m)-apple-macosx14.0" -parse-as-library -D MAC_APFS_TOOL_TEST app/Sources/*.swift app/Tests/Smoke.swift -o target/mac-apfs-tool-smoke
# The smoke binary is not a bundle: the language folders sit next to it, which
# is where its main bundle looks for them.
rm -rf target/*.lproj
cp -R app/Resources/*.lproj target/
rm -f target/mac-apfs-tool-*.png
python3 - "$@" <<'PY'
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import os, sys, tempfile, subprocess

# The app runs once per language, a few at the same time, each with its own
# fixtures and renders (target/mac-apfs-tool-<screen>-<language>.png).
def smoke(language):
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
        print(f"smoke test: {language}", flush=True)
        return subprocess.run(["target/mac-apfs-tool-smoke", repos, "-AppleLanguages", f"({language})"],
                              env=env).returncode

languages = sys.argv[1:]
with ThreadPoolExecutor(min(4, len(languages))) as pool:
    codes = dict(zip(languages, pool.map(smoke, languages)))
failed = [f"{language} (exit {code})" for language, code in codes.items() if code]
if failed:
    sys.exit("smoke test failed: " + ", ".join(failed))
PY
