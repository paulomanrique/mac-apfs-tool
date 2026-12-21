# Native APFS tools

Experimental macOS CLI. Worktrees are ordinary directories on one APFS
volume. They remain usable without a running service. There is no mount,
compression, system extension or automatic modification of active files.

From the repository root, build and inspect a directory with

```sh
cargo build --release --locked
target/release/mac-apfs-tool scan ~/Code/my-project
```

## Read-only audit

`scan DIR` reports its current phase, counts and path on standard error every
two seconds, including while waiting for I/O. Large file hashes also show
MiB processed. The APFS counter tracks files checked for existing clones
among same-size candidates. Hashing and comparison may continue after this
counter reaches its total. Redirect stdout to save just the final report, or
use `scan --quiet DIR` to suppress progress. Both streams can contain paths.

`watch DIR` stays in the foreground
and repeats the inventory every 60 seconds. It reruns content analysis only
when file identities, sizes, timestamps or the skipped count change. An
active tree can change mid-scan. Watch retries transient changes on its next
pass. Stop it with Ctrl-C. There is no persistent index.

The scanner skips nested volumes, symlinks, multiply linked files, empty
files, dataless entries, `.git` and names beginning with `.mac-apfs-tool-` or the legacy `.vdisk-` prefix.
Other ignored files such as installed dependencies are in scope. Reports
include file paths. Choose a specific local folder and keep the output private.

1. Group files by size. Within a size group, use APFS stream IDs to collapse
   existing full clones and prefer an already shared source.
2. Hash up to 1 KiB with BLAKE3. Only matching prefixes need a full hash.
3. Compare matching files byte for byte and check for changes during reads.

`already_shared` counts additional names with matching APFS stream IDs
inside the scan. Each group shows a reference path first. A group with
several existing clone sets keeps them intact. Only independent copies are
candidates. `candidate_logical_bytes` sums those file lengths before metadata
and lock checks. It is an estimate of duplicate content. Actual disk usage
depends on partially shared blocks, clones outside the root, snapshots and
filesystem allocation.

## Create a worktree

```sh
target/release/mac-apfs-tool worktree ~/Code/project ~/Code/project-fix HEAD -b fix
```

Use a trusted Git repository root and an unused path outside it on the same
APFS volume. The parent must exist. Without `-b NEW_BRANCH` the checkout is
detached. The revision defaults to HEAD. Requires a Git with `git hook run`.

Git registers the worktree and materializes the requested index in a private
staging directory. This needs temporary room for a full checkout. Only tracked,
eligible regular files with identical bytes can share storage. A mismatch
keeps Git's version. The tool verifies each clone against the checkout,
uses the requested permissions, publishes top-level entries without
overwriting existing names, refreshes the index and invokes post-checkout.
Do not start editors or other writers until the command exits. Normal Git
filters and hooks can execute repository-specific code.

Sparse checkout is refused. Recursive submodule setup and LFS workflows have
not been qualified. On failure check `git worktree list`, `git status` and
the partial directory, including hidden staging files. Publication is per
entry. The command leaves the branch and registered worktree for inspection.

## Consolidate existing copies offline

**Only use this on a backed-up, inactive directory you control.** Stop all
writers, including editors, builds and background jobs. Avoid databases,
live repositories, cloud-sync roots and virtual disk backing directories.
An open file descriptor can outlive a rename. Advisory locks do not prevent
an uncooperative writer from continuing to use the displaced inode.

```sh
target/release/mac-apfs-tool scan /path/to/inactive-copy
target/release/mac-apfs-tool dedup --offline /path/to/inactive-copy
target/release/mac-apfs-tool scan /path/to/inactive-copy
```

The second command rescans and modifies eligible files. It requires the
explicit offline flag. It skips busy locks, special mode bits, flags,
other owners, extended ACLs and extended attributes except matching
macOS provenance. The candidate must match owner, group, permissions,
modification time and contents before installation. File identity, birth
time and change time can change. Directory timestamps can change too.

Each candidate is cloned under a private `.mac-apfs-tool-exchange` directory and
synced before an atomic name swap. The displaced file stays there until
the command checks both identities, metadata and bytes again. A successful
exchange removes the old copy. The batch has no global rollback. A stopped
run can leave this directory behind. Inspect `target` (the raw destination
path, when present), `exchange` and the named destination against the backup.
The exchange file may be either version. Preserve both on uncertainty.
A subsequent run refuses to reuse that directory and stops if a legacy
`.vdisk-exchange` directory is present.

## Verification

Run `cargo test --release --locked` on macOS with APFS.
The tests use disposable local repositories and directories. The original
[APFS experiment](../experiments/macos-apfs-worktrees/README.md) measured
a simpler prototype on an identical clean commit.

## Repositories and Git hooks

The [mac-apfs-tool desktop app](../app/README.md) uses these commands.
Run them on trusted, non-bare Git working trees with UTF-8 paths and refs.

```sh
tool=target/release/mac-apfs-tool
"$tool" repo inspect ~/Code/project
"$tool" repo scan ~/Code/project
"$tool" hooks status ~/Code/project
"$tool" hooks install ~/Code/project
"$tool" hooks remove ~/Code/project
```

`repo inspect` returns JSON with the Git common directory, worktrees in
Git order, unavailable linked paths, scope, hook status and signal path.
`repo scan` adds per-tree totals in logical bytes (`size`, `shared`,
`potential`) and a file count. Repository scans skip nested Git checkouts
during traversal and visit registered worktrees individually. They compare
only within a single device. A separate clone is a separate repository.

For live repository progress, set `MAC_APFS_TOOL_PROGRESS=1`. During `repo scan` and
`repo dedup`, standard error then carries `mac-apfs-tool-progress ` followed by a JSON
object per line at pass boundaries and every 500 ms. Paths may be sensitive.
The final JSON report stays on standard output. During replacement, `reviewed`
includes skipped files and `replaced` counts completed exchanges.

After reviewing every path and meeting the offline requirements above,
`mac-apfs-tool repo dedup --offline REPO SCOPE` accepts the `scope` string
from the scan. This identifies the Git common path and the available
worktree root paths, devices and inodes. The tool rechecks the set of roots,
analyzes the current files, consolidates candidates and returns a fresh
scan with the number of replacements. The scope does not freeze files or
prevent concurrent writes.

The installer adds local `post-checkout` and `post-merge` scripts to the
shared Git hooks directory. Both call `mac-apfs-tool hook` to update the
timestamp of an empty file named `mac-apfs-tool-worktrees-changed` in the common
Git directory. The scripts do not scan, deduplicate or require a running app.
They record the absolute executable path and let Git finish if the tool
is missing. After moving the executable, remove stale hooks and reinstall.

Existing custom scripts, symlinks and `core.hooksPath` configurations are
left alone. For a custom hook manager, invoke the absolute path to
`mac-apfs-tool hook` from the checkout root in both events and preserve the
original hook's exit status. Custom installations remain marked as custom.
