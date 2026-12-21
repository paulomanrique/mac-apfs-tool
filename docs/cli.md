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
when file identities, sizes, timestamps or the skipped count change. Stop it
with Ctrl-C. There is no persistent index. A report with `omitted=0` is
complete and stands in for the next pass. A partial report is printed, but
the next pass analyzes the tree again even when the inventory is unchanged,
so watch recovers once the transient condition clears.

### Changing trees and `omitted`

Read-only commands (`scan`, `watch`, `repo scan`) tolerate a tree that
changes while they run. A file that vanishes, is replaced or modified between
being listed and being read, a symlink swapped in, a file that stops being a
local regular file, and a directory that cannot be listed (permission denied,
removed, no longer a directory) are left out of the report instead of
aborting it. Each one counts once in `omitted`: a file is excluded from
`size` and `files`, a directory counts once however many files it hides. If
a byte comparison cannot be completed because either file changed, the whole
duplicate group is withheld from `potential`. Existing sharing (`shared`)
is computed at the end from the streams of the files that are still valid.
Plain `scan` appends ` omitted=N` to the end of its summary line, and
`repo scan` adds a top-level `omitted` number to its JSON (0 on a static
tree). Treat any total with `omitted > 0` as partial, including zero.

Everything else still fails the command: I/O errors, missing APFS clone IDs,
a byte difference behind an equal hash, and the scanned root itself (or Git
discovery for `repo`) being unreadable.

Anything that precedes a replacement is strict: standalone `dedup --offline`
and both passes of `repo dedup --offline` (the preparing pass and the
verifying scan) stop at the first change or unreadable directory they
detect, and a failure in the inventory changes nothing. Strict mode detects
changes only when it reads them. It does not make a live tree safe to
consolidate.

The scanner skips nested volumes, symlinks, multiply linked files, empty
files, dataless entries, `.git` and names beginning with `.mac-apfs-tool-` or the legacy `.vdisk-` prefix.
Other ignored files such as installed dependencies are in scope. Reports
include file paths. Choose a specific local folder and keep the output private.

1. Group files by size. Within a size group, use APFS stream IDs to collapse
   existing full clones and prefer an already shared source.
2. Hash up to 1 KiB with BLAKE3. Only matching prefixes need a full hash.
3. Hash the full contents of matching files larger than 1 KiB.
4. Compare matching files byte for byte and check for changes during reads.

The inventory walk is sequential. Each of the four analysis phases above runs
on a pool of worker threads (up to 8, bounded by the number of CPUs) over all
size groups at once. Decisions that depend on order, such as which file
represents a stream or seeds a group, are made between the phases, so the
report is the same for any number of workers.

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

Each candidate is cloned under a private `.mac-apfs-tool-exchange` directory.
A write barrier (`F_BARRIERFSYNC`) orders the clone, the `target` marker and
the directory entries before an atomic name swap. A device that rejects
barriers gets a full flush instead. The displaced file stays there until the
command checks both identities, metadata and bytes again. A successful
exchange removes the old copy. The batch has no global rollback.

A stopped run can leave this directory behind in one of these states:

- `target` alone, possibly partial: stopped before the swap. The destination
  is the untouched original.
- `exchange` and `target`: stopped around the swap or during its
  verification. `exchange` may be either version.
- `target` alone after a completed exchange, or an empty directory: stopped
  during cleanup.

Inspect `target` (the raw destination path, when present), `exchange` and the
named destination against the backup. Preserve both on uncertainty. After a
power loss the last exchanges may be rolled back to their original files,
which is safe; the reported count is not durable until the next scan. A
subsequent run refuses to reuse that directory and stops if a legacy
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
Git order, unavailable linked paths, scope, hook status and signal path. It
also carries `global`, the coverage of the opt-in global hook (see below).
`repo scan` adds per-tree totals in logical bytes (`size`, `shared`,
`potential`) and a file count, and a top-level `omitted` count of files and
directories the scan could not read (see Changing trees above). Repository
scans skip nested Git checkouts during traversal and visit registered
worktrees individually. They compare only within a single device. A separate
clone is a separate repository.

For live repository progress, set `MAC_APFS_TOOL_PROGRESS=1`. During `repo scan` and
`repo dedup`, standard error then carries `mac-apfs-tool-progress ` followed by a JSON
object per line at pass boundaries and every 500 ms. Paths may be sensitive.
The final JSON report stays on standard output. During replacement, `reviewed`
includes skipped files and `replaced` counts completed exchanges.

Every event also carries `done` and `total` for the current phase. `phase` is
one of the inventory phases (`Reading directory`, `Reading metadata`,
`Grouping by size`), then `Checking clones`, `Hashing prefixes`,
`Hashing contents`, `Comparing bytes`, `Replacing` (offline only) and
`Summarizing`. `done` counts resolved tasks, omitted ones included. `total` is
set when the phase starts, so a phase with nothing to do is announced with
`total` 0 and `done` 0. `Replacing` reports `reviewed` as `done` and
`targets` as `total`. Inventory, grouping and summarizing also have `total` 0:
show counters, not a bar. The older counters (`checked`, `candidates`,
`hashes`, `comparisons`, `groups`, `reviewed`, `targets`, `replaced`) keep their
meaning. While several workers run, `path` is the latest path any of them
started. `hash_bytes` appears only while exactly one worker is hashing a file
of 8 MiB or more and is empty otherwise. Events are written in order by a
single writer that never holds the progress state, so a slow reader of
standard error can delay the scan's own phase changes but never stalls the
workers.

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

## Global Git hook (opt-in)

One named hook in the user's global Git configuration tells mac-apfs-tool
about checkouts, merges and new worktrees in any repository, whichever tool
started them, and finds repositories that are not tracked yet. It needs a Git
with named configuration hooks (checked on Apple Git 2.54.0). Nothing is installed unless you
ask for it, and removing it restores the configuration.

```sh
tool=target/release/mac-apfs-tool
"$tool" hooks global status
"$tool" hooks global install --destination PATH   # the destination from status
"$tool" hooks global remove --destination PATH
"$tool" hooks global repair
"$tool" hooks exclude|include|track|untrack ~/Code/project
"$tool" hooks discovered list|clear
"$tool" hooks discovered drop /path/to/project/.git
```

Every command prints JSON on standard output.

### Files

They live in `~/Library/Application Support/mac-apfs-tool/` (mode 0700), or in
`MAC_APFS_TOOL_DATA_DIR` when that is set, which the tests use.

- `git-hook.gitconfig` (0600) holds the complete `[hook "mac-apfs-tool"]`
  section: one `command` and the events `post-checkout` and `post-merge`. It is
  written through a temporary file, fsync and rename.
- `hooks.lock` is a non-blocking exclusive lock held by install, remove,
  repair, exclude and include. A busy lock reports "Another operation is in
  progress".
- `discovered.jsonl` and `discovered.lock` are the discovery queue.

Install adds a single `include.path` for the fragment to the global Git
configuration. The fragment is never copied into it.

### The hook command

```sh
__mat() { [ -x 'EXE' ] && MAC_APFS_TOOL_HOOK=global 'EXE' hook "$@" </dev/null >/dev/null 2>&1; return 0; }; __mat
```

`EXE` is the absolute, single-quote escaped path of the executable that ran
`install`. In the fragment the whole line is a quoted, escaped Git value. Git
appends `"$@"`, so the three post-checkout arguments reach the CLI. Output goes
to `/dev/null` and the function always returns 0, so a missing or older
executable, a usage error or a blocked pipe cannot fail or stall Git. Move the
executable and the state becomes `stale`: run `repair`.

With `MAC_APFS_TOOL_HOOK=global`, `mac-apfs-tool hook [ARGS]` never prints and
always exits 0. It runs on a worker thread and the process ends after 2
seconds whatever happened. It starts no Git process:

1. It finds the Git directory from `$GIT_DIR`, or `./.git` (a directory, or a
   `gitdir:` file), and the common directory from `commondir`.
2. If `mac-apfs-tool-worktrees-changed` already exists there, it opens it
   without creating it, with the same no-follow, regular-file, single-link and
   empty checks as the local scripts, and updates its timestamp. The global
   hook never creates the marker.
3. Otherwise it appends a discovery record, unless it would be a duplicate or
   the queue is full or locked.

Without the environment variable, `hook` with no arguments behaves as before
and `hook ARGS` is a usage error.

### Discovery queue

`discovered.jsonl` holds one JSON object per line:
`{"root":…,"common":…,"at":UNIX_SECONDS}`. A path that is not UTF-8 is stored
as base64 of its raw bytes in `root_b64` or `common_b64` instead.

- Appending takes a non-blocking lock on `discovered.lock` and skips when it is
  busy. It skips a common directory that is already queued, and anything that
  would take the file past 256 KiB. The files are opened without following
  symlinks and must be regular, single-link files, or the hook does nothing.
  A trailing line without a newline, or a line that is not valid JSON, is
  ignored when reading and never extended.
- `hooks discovered list` prints `{"discovered":[…]}`. `clear` and
  `drop COMMON_DIR` rewrite the queue through a temporary file and rename while
  holding the lock, which also removes torn and invalid lines, and print the
  remaining records. `drop` matches the stored common directory bytes, or the
  canonical form of its argument.
- A repository with the marker is tracked and is not queued. Remembering
  ignored repositories is up to the app.

### Install, remove and repair

The destination is the file `git config --global` writes: `GIT_CONFIG_GLOBAL`
if it is set, otherwise `~/.gitconfig` if it exists, otherwise
`$XDG_CONFIG_HOME/git/config` (default `~/.config/git/config`) if it exists,
otherwise `~/.gitconfig`. `status` reports it as `destination` and, for a
symlink, its target as `destination_target`. `install` and `remove` require
`--destination PATH` and refuse, changing nothing, if it no longer matches the
current destination.

`status` returns `state`, `reasons`, `destination`, `destination_target`,
`fragment`, `git_path`, `git_version` and `executable`. `state` is one of:

- `unsupported`: the Git on `PATH` is missing or does not run named hooks from
  configuration. A probe in a temporary repository with an isolated
  configuration decides this with that same `git`. `reasons` says why.
- `missing`: no include for the fragment.
- `installed`: exactly one direct `include.path` for the fragment, in the
  destination file, with the current fragment.
- `stale`: the fragment differs from what this executable would write or is
  gone.
- `disabled`: installed, but the user set `hook.mac-apfs-tool.enabled=false`
  globally.
- `conflict`: `reasons` lists what is wrong, for example a
  `hook.mac-apfs-tool.*` key that does not come from the fragment (the
  user's own `enabled` is allowed), more than one include, an include in a
  file other than the destination, or the fragment reached through another
  included file.

Ownership is read with `git config --global --includes --show-origin
--show-scope --get-regexp` plus a direct `--no-includes` read of
`include.path`.

- `install` takes the lock, refuses on `unsupported` or `conflict`, writes the
  fragment, runs `git config --global --add include.path FRAGMENT` unless the
  include exists, then reads the state again, which must be `installed` or
  `disabled`.
- `remove` takes the lock, runs `git config --global --fixed-value
  --unset-all include.path FRAGMENT`, reads the state again and deletes the
  fragment. It works even when a foreign key is present, which it reports. An
  include reached through another file is not touched.
- `repair` rewrites only the fragment, for an installed include.

### Per repository

- `hooks exclude REPO` sets `hook.mac-apfs-tool.enabled=false` and
  `mac-apfs-tool.excluded=true` in the repository's local configuration, then
  untracks it.
- `hooks include REPO` removes both only when the tag is present, then tracks.
  A user's own `enabled=false` without the tag stays and is reported as
  `user-disabled`.
- `hooks track REPO` creates the marker. It refuses unless the global hook is
  installed. `hooks untrack REPO` removes the marker only when it is an empty
  regular file and no local scripts, custom hook paths or foreign hook files
  exist.

`repo inspect`, `repo scan`, `hooks status` and these four commands print the
repository JSON with one extra field, `global`. It is read per worktree from
`git -C WORKTREE hook list -z EVENT` for both events and from where the
effective `hook.mac-apfs-tool.command` comes from, and means that commands run
in those worktrees will notify:

- `covered`: both events are enabled in every worktree and the command is the
  fragment's.
- `off`: the hook does not run in any worktree.
- `excluded`: disabled in every worktree and tagged by `hooks exclude`.
- `user-disabled`: disabled in every worktree by something else.
- `partial`: it differs between worktrees or events, for example a
  worktree-scoped override.
- `unknown`: Git cannot be probed, `hook list` prints a format that is not
  recognised, a command was overridden, or a query failed.

A `git worktree add` started from a repository where the hook is excluded or
disabled may not notify. A tool whose Git lacks named hooks never notifies;
refreshing the app still finds its worktrees. Git's `hook list` prints
`NAME` for an enabled entry and `disabled<TAB>NAME` for a disabled one (checked
on Apple Git 2.54.0). The probe verifies both shapes at run time.
