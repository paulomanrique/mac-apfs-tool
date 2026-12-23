#!/bin/sh
set -eu
cd "$(dirname "$0")"

# The language resources first: they are cheap to check and a wrong one would
# make the per-language runs below fail for a confusing reason.
python3 - <<'PY'
import json, plistlib, re, subprocess, sys
from pathlib import Path

resources = Path("app/Resources")
languages = ["en", "pt-BR"]
# printf-style specifiers, positional ones included; %% is not one.
spec = re.compile(r"%(?!%)(\d+\$)?[-+ #0]*\d*(?:\.\d+)?(?:hh|h|ll|l|q|L|z|t|j)?[@dDiuUxXoOfeEgGcCsSpaAF]|%(\d+\$)?#@\w+@")
problems = []

def specs(text):
    return [m.group(0) for m in spec.finditer(text.replace("%%", ""))]

def strings(language):
    path = resources / f"{language}.lproj" / "Localizable.strings"
    return json.loads(subprocess.check_output(["plutil", "-convert", "json", "-o", "-", str(path)]))

def plurals(language):
    with open(resources / f"{language}.lproj" / "Localizable.stringsdict", "rb") as handle:
        return plistlib.load(handle)

base, other = languages
for language in languages:
    for name in ("Localizable.strings", "Localizable.stringsdict"):
        if not (resources / f"{language}.lproj" / name).is_file():
            problems.append(f"{language}.lproj/{name} is missing")
if problems:
    sys.exit("\n".join(problems))

tables = {language: strings(language) for language in languages}
dicts = {language: plurals(language) for language in languages}

a, b = tables[base], tables[other]
for key in sorted(a.keys() - b.keys()): problems.append(f"{other}: missing key {key!r}")
for key in sorted(b.keys() - a.keys()): problems.append(f"{base}: missing key {key!r}")
for key in sorted(a.keys() & b.keys()):
    if specs(a[key]) != specs(b[key]):
        problems.append(f"format specifiers differ for {key!r}: {specs(a[key])} vs {specs(b[key])}")
    if specs(key) != specs(a[key]):
        problems.append(f"{base}: the value of {key!r} must use the specifiers of its key")
    if not b[key].strip():
        problems.append(f"{other}: empty value for {key!r}")

a, b = dicts[base], dicts[other]
for key in sorted(a.keys() - b.keys()): problems.append(f"{other}: missing plural key {key!r}")
for key in sorted(b.keys() - a.keys()): problems.append(f"{base}: missing plural key {key!r}")
for key in sorted(a.keys() & b.keys()):
    x, y = a[key], b[key]
    if specs(x["NSStringLocalizedFormatKey"]) != specs(y["NSStringLocalizedFormatKey"]):
        problems.append(f"plural format differs for {key!r}")
    variables = {k for k in x if k != "NSStringLocalizedFormatKey"}
    if variables != {k for k in y if k != "NSStringLocalizedFormatKey"}:
        problems.append(f"plural variables differ for {key!r}")
    for variable in variables:
        for language, entry in ((base, x), (other, y)):
            if "other" not in entry[variable]:
                problems.append(f"{language}: {key!r} has no 'other' form")
        for field in ("NSStringFormatSpecTypeKey", "NSStringFormatValueTypeKey"):
            if x[variable].get(field) != y[variable].get(field):
                problems.append(f"plural {field} differs for {key!r}")
        forms = {k for k in x[variable] if not k.startswith("NSString")}
        if forms != {k for k in y[variable] if not k.startswith("NSString")}:
            problems.append(f"plural forms differ for {key!r}")
        for form in forms & {k for k in y[variable] if not k.startswith("NSString")}:
            if specs(x[variable][form]) != specs(y[variable][form]):
                problems.append(f"plural specifiers differ for {key!r} ({form})")
for language in languages:
    for key in sorted(tables[language].keys() & dicts[language].keys()):
        problems.append(f"{language}: {key!r} is both a string and a plural entry")

if problems:
    sys.exit("localization parity check failed:\n" + "\n".join(problems))
print(f"localization parity: {len(tables[base])} strings, {len(dicts[base])} plural entries, {len(languages)} languages")
PY

# No Portuguese text may be left in the sources: the keys are English, and the
# Portuguese wording lives in pt-BR.lproj. Comments are not checked; the one
# literal that may carry accents is the language's own name.
python3 - <<'PY'
import re, sys
from pathlib import Path

def literals(src):
    i, n = 0, len(src)
    while i < n:
        if src.startswith("//", i):
            while i < n and src[i] != "\n": i += 1
        elif src.startswith("/*", i):
            i = src.index("*/", i) + 2
        elif src.startswith('"""', i):
            j = src.index('"""', i + 3); yield i, src[i + 3:j]; i = j + 3
        elif src[i] == '"':
            j = i + 1; out = ""
            while True:
                ch = src[j]
                if ch == "\\" and src[j + 1] == "(":
                    k, depth = j + 2, 1
                    while depth:
                        if src[k] == "(": depth += 1
                        elif src[k] == ")": depth -= 1
                        elif src[k] == '"':
                            k += 1
                            while src[k] != '"':
                                if src[k] == "\\": k += 1
                                k += 1
                        k += 1
                    out += "\0"; j = k
                elif ch == "\\": out += src[j:j + 2]; j += 2
                elif ch == '"': break
                else: out += ch; j += 1
            yield i, out; i = j + 1
        else:
            i += 1

accented = re.compile("[À-ÖØ-öø-ÿ]")
found = []
for path in sorted(Path("app/Sources").glob("*.swift")):
    src = path.read_text(encoding="utf-8")
    for position, text in literals(src):
        if accented.search(text) and text != "Português (Brasil)":
            found.append(f"{path}:{src.count(chr(10), 0, position) + 1}: {text!r}")
if found:
    sys.exit("accented string literal in app/Sources (use an English key and pt-BR.lproj):\n" + "\n".join(found))
print("no accented literals in app/Sources")
PY

swiftc -target "$(uname -m)-apple-macosx14.0" -parse-as-library -D MAC_APFS_TOOL_TEST app/Sources/*.swift app/Tests/Smoke.swift -o target/mac-apfs-tool-smoke
# The smoke binary is not a bundle: the language folders sit next to it, which
# is where its main bundle looks for them.
rm -rf target/en.lproj target/pt-BR.lproj
cp -R app/Resources/*.lproj target/
rm -f target/mac-apfs-tool-*-en.png target/mac-apfs-tool-*-pt.png
python3 - <<'PY'
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import os, sys, tempfile, subprocess

# The app runs once per language, both at the same time, each with its own
# fixtures and renders (target/mac-apfs-tool-<screen>-en.png and -pt.png).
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

languages = ("en", "pt-BR")
with ThreadPoolExecutor(len(languages)) as pool:
    codes = dict(zip(languages, pool.map(smoke, languages)))
failed = [f"{language} (exit {code})" for language, code in codes.items() if code]
if failed:
    sys.exit("smoke test failed: " + ", ".join(failed))
PY
