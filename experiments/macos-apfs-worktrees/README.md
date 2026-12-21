# Native worktrees on APFS

This experiment asks whether Git worktrees can share file data without a
filesystem service in the path of every open, rename, fsync and unlink.
Run `python3 experiments/macos-apfs-worktrees/probe.py` on macOS with Git
and a temporary directory on APFS. It creates its own repository and performs
no mounts, network operations or changes to existing repositories.

## What it measures

The seed has 4,096 regular files of 8 KiB each, in 64 directories. Both paths
create a detached worktree at the same commit. The baseline uses Git checkout.
The candidate registers a [worktree without checkout](https://git-scm.com/docs/git-worktree),
loads the Git index, clones each generated file with Darwin's `clonefile`,
and refreshes the index. Creation includes index refresh. The first status
and ordinary removal are timed separately. The order is Git, clone, clone, Git.

The probe compares APFS data stream identifiers (`ATTR_CMNEXT_CLONEID`)
for every corresponding file. It edits every hundredth file in place, checks
that the seed stays clean and that Git reports exactly the expected changes,
then restores the edited paths before removal. A final Git fsck checks the repo.
The [APFS clone mechanism](https://developer.apple.com/documentation/xcode/reducing-your-app-s-disk-usage)
shares file contents until a write. Equal stream IDs identify full clones.
They do not quantify net disk savings including inodes, metadata or snapshots.

## Local observations

On macOS 27.2.1 arm64 with Apple Git 2.54.0, two consecutive runs yielded
these medians across four trials per method. The ordinary Git creation times
varied from 0.29 to 1.35 seconds. These timings describe a synthetic fixture
with warm caches and a Python implementation. They do not predict build times.

| Method | Matching streams | Creation | First status | Removal |
| --- | ---: | ---: | ---: | ---: |
| Git | 0 / 4,096 | 0.499 s | 0.065 s | 0.222 s |
| APFS clones | 4,096 / 4,096 | 0.837 s | 0.015 s | 0.156 s |

All 41 edited clones received distinct stream IDs from their sources in each
trial. Both repositories passed Git fsck. Creation was slower at the median.
The reason to pursue this is sharing without a mounted filesystem.

## Scope

This prototype uses an isolated fixture with no hooks, filters or local edits.
The [production CLI](../../docs/cli.md) checks Git's actual checkout before
sharing a file and handles mismatches conservatively. Files created later by
builds or other clients need a separate scan. The tool does not compress data.
