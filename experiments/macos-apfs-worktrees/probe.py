"""Measure Git checkout vs APFS cloning on generated files in a private repo."""
import ctypes
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time

# Darwin sys/attr.h and sys/clonefile.h. Fail the trial if cloning is unavailable.
lib = ctypes.CDLL(None, use_errno=True)
CLONE_NOFOLLOW = 1
FSOPT_ATTR_CMN_EXTENDED = 0x20
ATTR_CMNEXT_CLONEID = 0x100
lib.clonefile.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint32]
lib.getattrlist.argtypes = [ctypes.c_char_p, ctypes.c_void_p, ctypes.c_void_p,
                            ctypes.c_size_t, ctypes.c_ulong]


def clone_id(path):
    attrs = struct.pack("=HH5I", 5, 0, 0, 0, 0, 0, ATTR_CMNEXT_CLONEID)
    result = ctypes.create_string_buffer(12)
    if lib.getattrlist(os.fsencode(path), attrs, result, len(result), FSOPT_ATTR_CMN_EXTENDED):
        raise OSError(ctypes.get_errno(), "getattrlist", path)
    length, stream = struct.unpack("=IQ", result.raw)
    if length != 12 or not stream:
        raise RuntimeError("APFS clone ID unavailable")
    return stream


def git(root, *args):
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    return subprocess.check_output(
        ["git", "-c", "core.hooksPath=/dev/null", "-C", root, *args], env=env
    )


def materialize(src, dst, files, use_clones):
    if not use_clones:
        git(src, "worktree", "add", "-q", "--detach", dst, "HEAD")
        return
    git(src, "worktree", "add", "-q", "--detach", "--no-checkout", dst, "HEAD")
    git(dst, "read-tree", "HEAD")
    # Only for a known clean, generated fixture of regular files at one commit.
    for directory in sorted({p.parent for p in files}):
        (dst / directory).mkdir()
    for path in files:
        if lib.clonefile(os.fsencode(src / path), os.fsencode(dst / path), CLONE_NOFOLLOW):
            raise OSError(ctypes.get_errno(), "clonefile", path)
    git(dst, "update-index", "--refresh")


def trial(src, dst, files, use_clones):
    start = time.monotonic()
    materialize(src, dst, files, use_clones)
    created = time.monotonic()
    if git(dst, "status", "--porcelain"):
        raise RuntimeError("dirty worktree")
    checked = time.monotonic()
    shared = sum(clone_id(src / p) == clone_id(dst / p) for p in files)
    if use_clones and shared != len(files):
        raise RuntimeError("missing clones")
    changed = files[::100]
    for path in changed:
        with (dst / path).open("r+b") as f:
            f.write(b"changed")
    if git(src, "status", "--porcelain") or any(
        (src / p).read_bytes() == (dst / p).read_bytes() for p in changed
    ):
        raise RuntimeError("edits were not isolated")
    if use_clones and any(clone_id(src / p) == clone_id(dst / p) for p in changed):
        raise RuntimeError("modified files still report the original stream ID")
    modified = set(git(dst, "diff", "--name-only").decode().splitlines())
    if modified != set(map(str, changed)):
        raise RuntimeError("unexpected Git diff")
    # Restore the generated edits before ordinary worktree removal.
    git(dst, "restore", "--worktree", ".")
    start_remove = time.monotonic()
    git(src, "worktree", "remove", dst)
    print(json.dumps(dict(mode="clonefile" if use_clones else "git", files=len(files),
                          shared_streams=shared, edits=len(changed),
                          create_s=created-start, status_s=checked-created,
                          remove_s=time.monotonic()-start_remove)), flush=True)


def main():
    if sys.platform != "darwin":
        raise SystemExit("macOS with APFS required")
    with tempfile.TemporaryDirectory(prefix="apfs-worktrees-") as tmp:
        root = Path(tmp).resolve()
        src = root / "seed"
        src.mkdir()
        git(src, "init", "-q", "--template=")
        files = []
        for i in range(64):
            (src / f"d{i}").mkdir()
            for j in range(64):
                path = Path(f"d{i}/f{j}.txt")
                (src / path).write_bytes((str(path).encode() + b"\n").ljust(8192, b"x"))
                files.append(path)
        git(src, "add", ".")
        git(src, "-c", "user.name=fixture", "-c", "user.email=fixture@localhost",
            "commit", "-qm", "Fixture")
        for use_clones in [False, True, True, False]:
            trial(src, root / "work", files, use_clones)
        git(src, "fsck", "--full")


if __name__ == "__main__":
    main()
