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

**Only use this on an inactive directory you control.** Stop all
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
other owners, extended ACLs and extended attributes except
macOS provenance, which macOS sets itself to the application running the tool.
The candidate must match owner, group, permissions,
modification time and contents before installation. File identity, birth
time and change time can change. Directory timestamps can change too.

Each candidate is cloned under a private `.mac-apfs-tool-exchange` directory.
A write barrier (`F_BARRIERFSYNC`) makes the numbered `exchange-N` file and
`target-N` path record durable before an atomic name swap. A device that
rejects barriers gets a full flush instead. The command compares the clone with
the original byte for byte before the swap, records the hash of that content
and keeps the displaced original in the stage.

After 1,024 swaps or about five seconds, and at the end of the run, the
command settles the pending exchanges. It looks for writable descriptors,
descriptors held through Mach ports and shared writable memory mappings of
each original in the user's processes, three times over with a new process
list each time. Only then does it read the original again, and removes it if no process can write to it and its hash and
identity are the recorded ones. An original that is still held or has changed
goes back to its place, provided the installed clone still has the recorded
content, and is not counted as replaced. The displaced clone gets the same
check before it is removed. If any answer is missing, both versions stay and
the error names the target, the stage and how many other files are affected.

Processes of other users, including root, cannot be inspected. Neither can a
descriptor that is in transit in a socket. One that keeps moving between
numbers or processes can still escape all three readings, which makes that
unlikely but not impossible. Keep all writers stopped.

SIGINT, SIGTERM, SIGHUP and SIGQUIT during the exchanges stop the run after
the current file. The command settles what it exchanged and exits with an
error. A closed output pipe does not stop it.

A run that is killed, or a crash, can leave one or more numbered pairs, unpaired files, or an
empty stage. Each `target-N` contains the raw destination path and can be
partial if the run stopped before the swap. Compare the matching
`exchange-N` and the named destination. Either version can be in the stage.
Older runs used the unnumbered names `exchange` and `target`. A later run
refuses to reuse a leftover stage, including a legacy `.vdisk-exchange`.

## Copies outside Git

Use these commands for independent project copies, including copies of a
Mercurial or Subversion checkout.

```sh
tool=target/release/mac-apfs-tool
"$tool" copies find /path/to/projects
"$tool" copies scan /path/to/reference /path/to/copy
"$tool" copies dedup --offline SCOPE /path/to/reference /path/to/copy
```

`copies find DIR` reads directory entries and metadata without opening files
or running a version-control command. It resolves `DIR` to its canonical path
and looks up to five levels below it on the same device. The walk skips
symlinks, dot-directories, `node_modules`, reserved staging names,
`Library` directly under `HOME`, dataless directories and macOS packages
ending in `.app`, `.framework`, `.bundle` or `.photoslibrary`
(case-insensitive). A directory containing `CACHEDIR.TAG` or a `.git` entry
of any type is excluded with its contents, as is a bare Git store with a
`HEAD` file and `objects` and `refs` directories. A directory with `.hg` or `.svn`
can be a root, and the walk stops there.

A candidate must have at least eight entries. Its signature is the set of
entry names, including hidden names, with `.DS_Store`, `.hg` and `.svn`
removed. Matching ignores common boilerplate. A member resembles the first
root in one of two ways: among names found in at most 32 candidates, they
share at least two and at least 60% of their union; or among all names, they
share at least five and at least 75% of their union, which also matches more
than 32 copies of one project. Above 32 copies the shared names count only
for that stricter rule, so copies that differ more can split or be left out.
It compares each root with at most about 2,000 later candidates, to stay fast
in very large trees. The first roots are considered in depth and
path order, and only reported groups exclude overlapping candidates.

The command prints one JSON line:

```json
{"groups":[{"roots":["/path/to/reference","/path/to/copy"]}],"skipped":0}
```

Roots in each group are ordered by depth, then path bytes. Groups are ordered
by the path bytes of their first root. Unreadable directories and candidate
roots with non-UTF-8 paths count in `skipped`. Groups with fewer than two
roots are left out. An unreadable or non-directory starting path is an error.

`copies scan` and `copies dedup` need at least two distinct, canonical,
absolute UTF-8 directory paths on the same device. Roots must refer to
different directories and may not contain one another, even through path
aliases. A root may not have a `.git` entry or be in a bare Git store. The
first root is the reference.
Sharing and potential savings are charged to later roots. A file that
cannot be exchanged, for example one with a quarantine attribute, neither
seeds clones nor counts as potential. Files that already share data with each
other but not with the reference are moved together and count once. The scan skips
`.hg` and `.svn` entries at every depth, case-insensitively, along with the
usual repository scan exclusions. Hard-linked files are skipped, including
working files already hard-linked between copies. Mercurial stores often
contain hard-linked files.

Both commands print one JSON line. Totals are logical bytes and file counts,
and `omitted` counts entries the scan had to leave out because they could not
be read or that changed during the scan. Set `MAC_APFS_TOOL_PROGRESS=1` for JSON
progress events on standard error, as with `repo scan`.

```json
{"scope":"<hex>","trees":[{"path":"/path/to/reference","totals":{"size":8192,"shared":0,"potential":0,"files":1}},{"path":"/path/to/copy","totals":{"size":8192,"shared":0,"potential":8192,"files":1}}],"replaced":0,"omitted":0}
```

Use the scope from `copies scan` with the same roots in the same order.
The scope checks the paths, devices and directory identities. A change to
that scope requires a new scan. Deduplication applies the offline precautions
above to every root before replacing any file. Stop all writers
before confirming. The resulting totals come from a verification
scan and `replaced` counts the files exchanged.

### Installed dependency folders

Run `copies deps DIR` to find similar `node_modules` and Composer `vendor`
folders, including those in Git repositories and linked worktrees. It reads
only directory entries and metadata, up to eight levels below the canonical
starting path on the same device. The walk enters dot-directories except for
version-control stores, `.Trash` and reserved staging directories. It uses
the same filesystem exclusions for symlinks, volumes, caches, packages and
`Library` as `copies find`. It stops at the outermost dependency folder and
returns no groups when started inside one.

A Composer `vendor` folder contains `autoload.php` and a `composer` directory.
Signatures use direct names in `node_modules` (expanding scoped packages and
ignoring dot entries) or `vendorname/package` directories in Composer folders
(ignoring `composer` and `bin`). Folders of the same kind are linked when their
signatures share at least 40% of their combined package names. Connected groups
of two or more roots use the same ordering as `copies find`.

```json
{"groups":[{"kind":"node_modules","roots":[{"path":"/path/to/a/node_modules","changed":1700000000},{"path":"/path/to/b/node_modules","changed":1700000001}]}],"skipped":0}
```

`changed` is the latest directory ctime or mtime observed for the signature,
in whole Unix seconds. Unreadable directories, non-UTF-8 paths, and dependency
roots ineligible for offline deduplication count in `skipped`. Pass the roots
of a group to `copies scan` in the order reported.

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

### Finding repositories in a folder

```sh
"$tool" repo find ~/Code
```

`repo find DIR` lists the Git repositories under a parent folder so a whole
folder can be added in one step. It is read-only, never runs Git and prints one
JSON line on standard output:

```json
{"repositories":[{"root":"/Users/me/Code/app","common":"/Users/me/Code/app/.git"}],"skipped":0}
```

`root` is a repository or worktree root to give to `repo inspect`, which lists
every worktree of the repository wherever it lives. `common` is the canonical
Git common directory. Paths are canonical and `repositories` is sorted by
`root`. An empty list is a valid result (exit 0). A `DIR` that is not a
directory is an error (exit 1, nothing on standard output).

Rules:

- If `DIR` itself has a `.git` entry, the result is only that root.
- Otherwise the walk is depth first, up to 8 levels below `DIR`. It does not
  follow symlinks, stays on the device of `DIR`, and skips directories whose
  name starts with `.` and directories named `node_modules`.
- A directory with a `.git` entry is a root and is never entered. A `.git`
  directory whose `HEAD` is a file or a symlink is a main worktree whose common
  directory is that directory. A `.git` file is read as Git reads it: trailing
  `\n` and `\r` are dropped from the end of the file, then the text ends at a
  NUL, and the rest must be `gitdir: PATH` (with the space; `PATH` is relative
  to the directory and may contain a newline). `PATH` must be a git directory
  with a `HEAD` file or symlink. It is a linked worktree when `PATH/commondir`
  exists, `PATH/gitdir` leads back to this `.git` (so a copied pointer does not
  count), and `commondir` (read the same way, resolved against `PATH`) is a
  directory holding `objects` and `refs`. With no `commondir` and `PATH` inside
  a superproject's `.git/modules` store it is an absorbed submodule, neither
  listed nor counted.
- Roots are grouped by common directory and each repository appears once:
  its main worktree when it is under `DIR`, otherwise the linked worktree
  with the first path (byte order). Worktrees never appear as separate
  repositories, and a folder of worktrees whose main repository lives elsewhere
  still yields that repository.
- `skipped` counts what the walk may have missed, so a caller can tell a
  complete result from a partial one: directories it could not read, `.git`
  entries it could not use (a pointer that is not `gitdir: PATH` or whose
  `PATH` is not a git directory with `HEAD`, a `gitdir` backlink that leads
  elsewhere, a `commondir` that cannot be read or does not resolve to shared
  storage, a git directory without `commondir` outside a `.git/modules` store
  (such as a `--separate-git-dir` repository), a symlink or other non-file `.git`, a `.git`
  directory whose `HEAD` is not a file or symlink) and roots whose paths are not
  UTF-8. They never fail the command. Absorbed submodules are not counted, and
  neither are
  directories skipped by the rules above (hidden, `node_modules`, other
  devices, beyond the depth limit).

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

## Language

User-facing messages are in English by default. Set `MAC_APFS_TOOL_LANG` to a
language code to get another one: the files in
[`src/messages`](../src/messages) are the codes available. Case does not
matter, and a locale such as `de_AT.UTF-8` works too: a region without its own
texts uses the closest ones (`pt` is Brazilian Portuguese, `es-MX` is `es-419`,
`zh-TW` is `zh-Hant`). Any other value, or none, keeps English. `LANG` and
`LC_*` are not read. The variable is read once per process. The translations
were generated by AI.

Only human text is translated: error messages on standard error, the
`reasons` strings and other prose inside JSON, and the sentences of the plain
progress lines on standard error. JSON keys and identifier values (`installed`,
`missing`, `conflict`, `stale`, the coverage values, `excluded_by_app` and so
on), the `phase` names of the progress stream (`Reading directory`, ...), the
`key=value` report lines of `scan` and `dedup` and this usage text stay
unchanged and in English. Git's own error output is passed through as Git
wrote it. The `mac-apfs-tool hook` process stays silent in every language.

## Global Git hook (opt-in)

One named hook in the user's global Git configuration tells mac-apfs-tool
about checkouts, merges and new worktrees in any repository, whichever tool
started them, and finds repositories that are not tracked yet. It needs a Git
with named configuration hooks (checked on Apple Git 2.54.0). Nothing is
installed unless you ask for it, and removing it takes out the one block it added.

```sh
tool=target/release/mac-apfs-tool
"$tool" hooks global status
"$tool" hooks global install --destination PATH --target PATH   # both from status
"$tool" hooks global remove --destination PATH --target PATH
"$tool" hooks global repair
"$tool" hooks exclude|include|track|untrack ~/Code/project
"$tool" hooks discovered list|clear
"$tool" hooks discovered drop /path/to/project/.git [/path/to/worktree]
```

Every command prints JSON on standard output.

### Git environment

Every Git process the tool starts runs without `GIT_CONFIG`,
`GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_n`,
`GIT_CONFIG_VALUE_n`, `GIT_DIR`, `GIT_WORK_TREE`, `GIT_COMMON_DIR`,
`GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY`, `GIT_NAMESPACE` and `GIT_PREFIX`, so
a caller's environment cannot redirect a read or a write. `GIT_CONFIG_GLOBAL`,
`GIT_CONFIG_NOSYSTEM`, `HOME`, `XDG_CONFIG_HOME` and `PATH` are kept, because
they decide which global file Git uses. The support probe also runs with
`GIT_CONFIG_GLOBAL=/dev/null` and `GIT_CONFIG_NOSYSTEM=1` and writes its keys
with `git config --local` in its own temporary repository, so it can never
touch the user's configuration. Direct reads and writes of a configuration file
name that file with `git config --file` (without `GIT_CONFIG_GLOBAL`, which
makes Git expand includes even with `--no-includes`).

### Files

They live in `~/Library/Application Support/mac-apfs-tool/` (mode 0700), or in
`MAC_APFS_TOOL_DATA_DIR` when that is set, which the tests use.

- `hook-id` (0600) holds the installation's hook name suffix: 8 lowercase hex
  digits, generated once, kept across `remove` and a new `install`, and never
  replaced when it is damaged (status reports a `conflict`). The hook is named
  `mac-apfs-tool-<id>`, so another tool's or the user's hook cannot collide
  with it. The earlier fixed name `mac-apfs-tool` is recognised only to report a
  conflict. `status` returns the name as `name`, `null` until the id exists.
- `git-hook.gitconfig` (0600) starts with the header comment
  `# mac-apfs-tool: managed global Git hook. Do not edit; the app rewrites this
  file.` and holds the complete `[hook "mac-apfs-tool-<id>"]` section: one
  `command` and the events `post-checkout` and `post-merge`. It is written
  through a temporary file, fsync and rename. It is never deleted: `remove`
  rewrites it to an inert version, the header comment alone with no `[hook]`
  section, and `install` and `repair` write the hook back.
- `hooks.lock` is a non-blocking exclusive lock held by install, remove,
  repair, exclude, include, track and untrack. A busy lock reports "Another
  operation is in progress".
- `exclude-<name>.gitconfig` (0600) is the per-repository exclusion: a header
  comment and `[hook "<name>"]` with `enabled = false`. It is written
  atomically when it is absent or, carrying that header, differs, and is never
  deleted, so an include that still points at it keeps working. A file there
  without the header is somebody else's: `exclude` fails and writes nothing.
- `discovered.jsonl` and `discovered.lock` are the discovery queue.

Install appends one block, at the end of the global Git configuration (a
newline is added first when the file does not end with one, and an empty line
when its last line ends in a backslash, because Git would otherwise join the
block to that line's value), and the fragment is never copied into it:

```ini
[include]
	# mac-apfs-tool global hook
	path = "FRAGMENT"
```

`FRAGMENT` is the absolute fragment path, with `\`, `"`, newline and tab
escaped as Git reads them. The block is recognised byte for byte.

A file at the fragment path is replaced only when it carries the header, or is
the registered fragment and is a regular single-link file inside the data
directory. A symlink, a hard-linked file or a file without the header is a
`conflict` and is left alone. `remove` rewrites the fragment only when it
removed our registration in that call and the file carries the header; a file
without it may hold the user's own settings that another config still
includes, so it stays byte for byte and the status reports "The hook file
does not belong to the app and was kept." in `reasons`.

### The hook command

```sh
__mat() { exe='EXE'; if [ "$#" -eq 3 ] && [ "$3" = 1 ]; then case "$1" in ''|*[!0]*) ;; *) ( [ -x "$exe" ] && MAC_APFS_TOOL_HOOK=global-sync exec "$exe" hook "$@" ) </dev/null >/dev/null 2>&1 || :; return 0 ;; esac; fi; ( [ -x "$exe" ] && MAC_APFS_TOOL_HOOK=global exec "$exe" hook "$@" ) </dev/null >/dev/null 2>&1 & return 0; }; __mat
```

`EXE` is the absolute, single-quote escaped path of the executable that ran
`install`. In the fragment the whole line is a quoted, escaped Git value. Git
appends `"$@"`. A post-checkout with exactly three arguments, an all-zero
previous object ID and a branch checkout flag of 1 runs in the foreground.
Other checkouts, switches and merges run detached. Both forms redirect all
three standard streams, tolerate a missing executable and always return 0.
Run `repair` if an old command or a moved executable makes the fragment
`stale`.

Both global modes close inherited descriptors above stderr before doing any
work. They list and close descriptors via `/dev/fd`, falling back to closing
each descriptor number below 65536 when that directory is unavailable. The
detached form waits up to 2 seconds for the signal and starts no Git process.
The signal works as follows:

1. It finds the Git directory from `$GIT_DIR`, or `./.git`: a directory
   (including a symlink to one, as Git accepts it) or a `gitdir:` file. The
   common directory comes from `commondir`. Like Git, it removes only trailing
   `\r` and `\n` characters from the text of a `gitdir:` file and of
   `commondir`; other trailing characters, spaces included, are part of the
   path, and a path with an embedded newline works.
2. If `mac-apfs-tool-worktrees-changed` already exists there, it opens it
   without creating it, with the same no-follow, regular-file, single-link and
   empty checks as the local scripts, and updates its timestamp. The global
   hook never creates the marker.
3. Otherwise it appends a discovery record, unless it would be a duplicate or
   the queue is full or locked.

The foreground form checks the arguments again, sends the same signal, then
shares tracked regular files only in a verified new linked worktree. It tries
up to four worktrees on the same volume, with the main worktree first when
available. New means that the worktree's Git directory is younger than the
command that ran the hook. It verifies a private clone against the destination
file, preserves its mode and modification time, and checks its identity before
exchanging both. The displaced files stay in `mac-apfs-tool-share-PID` in the
worktree's Git directory until the same settlement as in an offline
consolidation removes them or puts them back. If that stays uncertain, the
directory is kept, with the path of each `exchange-N` in `exchange-N.target`.
It stops starting files after 120 seconds, on a signal, or when the Git command
is gone, and settles the exchanges already made. After a replacement, it
refreshes a private copy of the Git index with a 60-second timeout, publishes it
if the index did not change meanwhile, and signals again. Creation takes longer because `git worktree add` waits for
these steps to finish. When `git clone` passes the same creation arguments, it
waits for the initial signal and the linked-worktree check.

Without the environment variable, `hook` with no arguments behaves as before
and `hook ARGS` is a usage error.

### Discovery queue

`discovered.jsonl` holds one JSON object per line:
`{"root":…,"common":…,"at":UNIX_SECONDS}`. A path that is not UTF-8 is stored
as base64 of its raw bytes in `root_b64` or `common_b64` instead.

- Appending takes a non-blocking lock on `discovered.lock` and skips when it is
  busy. It skips a common directory that is already queued, and anything that
  would take the file past 256 KiB. When the common directory is queued but
  its recorded root no longer exists or is no longer a worktree of that
  directory (checked from the root's `.git`, not from the environment), the
  record's root is replaced by the current one in the same locked rewrite, so
  a deleted worktree cannot keep the repository stuck on a dead path. A live
  recorded root is left alone. The files are opened without following
  symlinks and must be regular, single-link files, or the hook does nothing.
  Under the lock, a final line without a newline (a torn write) is cut off
  back to the last complete line before the new record is appended, so it is
  neither revived by the append nor duplicated. A line that is not valid JSON
  is ignored when reading.
- `hooks discovered list` prints `{"discovered":[…]}`. `clear` and
  `drop COMMON_DIR [ROOT]` rewrite the queue through a temporary file and rename
  while holding the lock, which also removes torn and invalid lines, and print
  the remaining records. `drop` matches the stored common directory bytes, or
  the canonical form of its argument. With `ROOT` it drops only a record whose
  common directory matches and whose stored root equals `ROOT` byte for byte
  (no canonicalization: the app passes the stored value, and a stale root that
  became a link to a live replacement must not match it): a record the hook
  replaced since, because the queued root was gone, names another root and
  stays. Without `ROOT`, every
  record of that common directory goes.
- A repository with the marker is tracked and is not queued. Remembering
  ignored repositories is up to the app.

### Install, remove and repair

The destination is the file `git config --global` writes: `GIT_CONFIG_GLOBAL`
if it is set, otherwise `~/.gitconfig` if it exists, otherwise
`$XDG_CONFIG_HOME/git/config` (default `~/.config/git/config`) if it exists,
otherwise `~/.gitconfig`. `status` reports it as `destination` and the fully resolved path of the file
Git writes as `destination_target`, always a string (equal to `destination`
for a regular file; a symlink, or a symlinked directory in the path, is
followed to its end).

`install` and `remove` require `--destination PATH --target PATH`, the two
values from `status`. Under `hooks.lock` the tool resolves the destination once
and refuses, changing nothing, unless it still resolves to that target. That
file is then the only one the action reads or writes. The tool writes it
itself, never through `git config` and never through the destination path:

1. It opens the target's parent directory once (`O_DIRECTORY|O_NOFOLLOW`) and
   keeps the descriptor; every later step is relative to it.
2. It takes Git's own lock, `NAME.lock`, with `O_CREAT|O_EXCL|O_NOFOLLOW`. If it
   exists, Git (or another tool) is editing and the action fails with "Another
   operation is in progress" and leaves that lock alone.
3. It reads the target by name without following a symlink and requires the
   device and inode that were approved.
4. Git must read the old and the new content (`git config --file COPY
   --no-includes --list -z` on two private temporary copies, without
   `GIT_CONFIG_GLOBAL`), and every entry that existed must still have the same
   value: the new list is the old one plus the one `include.path` that was
   added, or minus the `include.path` entries that were removed, nothing else
   (`hooks include` demands all of them gone). Otherwise the lock file is
   removed and nothing changes.
5. It writes the new content to the lock file with the target's mode and fsyncs
   it.
6. It checks again that the destination still resolves to the target and that
   the target still has the approved identity, renames the lock file over the
   target inside the pinned directory, and fsyncs the directory.

Any failure removes the lock file and leaves the target as it was, so a
destination that is retargeted at any moment can never lead the write to a file
nobody approved, and nothing has to be undone through a path that moved. The
same writer edits the repository's own `config` for `hooks exclude` and
`hooks include`. The directory descriptor of the first edit is kept: if
`install` fails after its write, or `hooks exclude` has to take its block out
again, the undo runs through that same descriptor, never through a path that
may lead elsewhere by then. The undo does not depend on Git: the writer records
the exact bytes it replaced and the bytes it wrote. The undo takes the lock,
requires that the file still has the identity and the content that were
written, and writes the original bytes back without asking Git anything, since
known good prior content needs no validation. The file keeps its current mode,
so a permission tightened since the write stays tightened. Content and mode,
then the pathname's identity, are checked once more right before the rename
(content and identity before the unlink of a file the write created; its mode
is not compared); like Git's own lock and rename, this narrows but cannot
close the window for an editor that saves in place at that moment. A file that
changed since (or was replaced) is left alone and the failure is reported:
`install` appends "Could not undo the change in <file>: <cause>" to its
error, `hooks exclude` "Could not undo the include: <cause>".

Before any write, `install`, `remove` and `repair` refuse (the state is a
`conflict` whose reason says so) when the destination or its resolved target is
the fragment, lies inside the data directory, or is the same file as the
fragment.

`status` returns `state`, `reasons`, `name`, `destination`,
`destination_target` (always present), `fragment`, `git_path`, `git_version` and `executable`.
`state` is one of:

- `unsupported`: the Git on `PATH` is missing or does not run named hooks from
  configuration. A probe in a temporary repository with an isolated
  configuration decides this with that same `git`. `reasons` says why.
- `missing`: no direct include for the fragment. A fragment that `remove`
  made inert is `missing` as long as nothing registers it.
- `installed`: exactly one direct `include.path` for the fragment, in the
  destination file, with the current fragment.
- `stale`: the fragment differs from what this executable would write, is
  gone, or Git cannot expand it (for example a malformed fragment). `reasons`
  says which. Includes in the destination are read with
  `git config --file TARGET --no-includes`, so a broken fragment cannot hide
  them, and `repair` or `remove` still work. When expanding the configuration
  fails with an error that names a path whose file identity (device and inode)
  is the fragment's, even through a link or another spelling, that is the
  fragment failing, not a hard error.
- `disabled`: installed, but `hook.<name>.enabled` is false globally. Booleans
  are read like Git does (`false`, `no`, `off`, `0` and the empty value are
  false). A value Git cannot parse leaves the hook running, so it counts as
  enabled.
- `conflict`: `reasons` lists what is wrong, for example a `hook.<name>.*` key
  that does not come from the fragment (the user's own `enabled` is allowed), a
  hook with the earlier fixed name in another file, more than one include, an
  include in a file other than the destination, the fragment reached through
  another included file, the same fragment reachable through more than one
  route (a direct include plus an indirect one), another `include.path` or
  `includeIf.<condition>.path` in the destination that refers to the fragment
  by path or by file identity (`~`, a relative path, a link), or an effective
  configuration Git cannot read for a reason other than the fragment.

- `install` takes the lock, refuses on `unsupported` or `conflict`, writes the
  fragment, appends the block to the resolved file unless the include exists,
  then reads the state again, which must be `installed` or `disabled`. On
  failure it removes the block it added and restores the previous fragment.
- `remove` takes the lock and deletes exactly the block above, byte for byte
  (every copy of it; keys someone added under its `[include]` stay, under the
  header). If a direct include of the fragment exists that is not exactly that
  block (the user edited it, or wrote another one), it fails with "Remova o
  include manualmente" (a `conflict`) and changes nothing. It does not depend on
  the named-hook probe and works when the fragment is malformed or a foreign key
  is present. It never deletes the fragment: when it removed our registration
  and the file is ours, the fragment is rewritten to the header comment alone,
  so any route to it that is still around (an `includeIf`, a link, another
  included file) reaches no hook. Other entries that refer to it are still
  reported by `status`; remove them by hand.
- `repair` rewrites only the fragment, for a direct include, with no probe. It
  is what fixes a malformed, outdated or moved-executable fragment.

### Per repository

- `hooks exclude REPO` is app-owned and never touches `hook.<name>.enabled` in
  the user's configuration. If the hook is already disabled there by something
  else (`user-disabled`) it writes nothing. Otherwise it makes sure
  `exclude-<name>.gitconfig` exists in the data directory (a file there without
  the header fails the command) and appends to the end of the repository's
  local configuration, as a section of its own, the block
  `[include]`, `# mac-apfs-tool hook exclusion`, `path = "<data dir>/exclude-<name>.gitconfig"`
  (once), so that it follows the user's own settings in that file. Right after,
  it reads the coverage, and only a clear answer is a success: if the hook is
  still `covered` (or `stale`) in every worktree, because something with a
  higher priority such as a worktree-scoped setting keeps it on, it removes the
  block again (through the descriptor of the first edit) and fails with "A
  local setting keeps the hook active in this repository. Nothing was changed.";
  if the include cannot be read back, or the coverage is `unknown` (Git could
  not be asked), it also removes the block and fails with "Could not
  confirm that the exclusion applies to this repository. Nothing was changed.". When
  the include was already there, `exclude` runs the same check and fails the
  same way, but leaves the include in place: this call did not add it.
  It then removes the marker (`untrack`) only when the resulting coverage is
  `excluded`, `user-disabled` or `off`, that is, when no worktree still runs the
  hook; with one still enabled (`partial`) the marker stays, so refreshes are
  not lost and `include` remains reachable.
- `hooks include REPO` removes every copy of that include, in one pinned edit
  of the local configuration and no write through Git: the exact block, and any
  plain `path = VALUE` line in an `[include]` section whose value is exactly
  that path, quoted or not, as an older version or a duplicate left it. The new
  content must list no `include.path` equal to that path, and every other entry
  unchanged; when a copy is out of reach of a line-based edit (the path on the
  `[include]` header's own line, a continued value) nothing is written, the
  file and the marker stay as they were, and it fails with "The exclusion include could not be removed completely. Remove the
  include of <path> from <config> manually. Nothing was changed.". A concurrent `config.lock` makes it fail with nothing changed, and without
  tracking. It checks with a read that none remains and fails otherwise, before
  it tracks. It
  removes nothing else, never deletes the exclusion file, and tracks when the
  hook is installed. A user-written
  `enabled` value, true or false, is never read, changed or deleted, and other
  `include.path` values stay. The earlier `mac-apfs-tool.excluded` tag does not
  exist.
- `hooks track REPO` creates the marker. It refuses unless our own registration
  is present (the direct include for the fragment in the destination); a
  foreign `hook.<name>.*` key does not count. It holds `hooks.lock` through the
  check and the marker creation. `hooks untrack REPO` takes the same lock and
  removes the marker only when it is an empty regular file and no local
  scripts, custom hook paths or foreign hook files exist.

`repo inspect`, `repo scan`, `hooks status` and these four commands print the
repository JSON with two extra fields. `excluded_by_app` is a boolean, always
present next to `global`: whether the app-owned exclusion include is registered
in the repository's local configuration, whatever the coverage is. `global` is
read per worktree from
`git -C WORKTREE hook list -z EVENT` for both events and from where the
effective `hook.<name>.command` comes from, and means that commands run in
those worktrees will notify:

- `covered`: both events are enabled in every worktree and the effective
  command is the fragment's, is exactly the command this tool writes, and its
  executable exists and is runnable.
- `stale`: the effective command is ours but its executable is gone or not
  runnable (for example it was moved), so the hook would do nothing.
- `off`: the hook does not run in any worktree, or no hook id exists yet.
- `excluded`: disabled in every worktree while the app-owned exclusion include
  is registered (`excluded_by_app`).
- `user-disabled`: disabled in every worktree by something else (a value the
  user wrote, for example `hook.<name>.enabled = false`).
- `partial`: it differs between worktrees or events, for example a
  worktree-scoped override.
- `unknown`: Git cannot be probed, `hook list` prints a format that is not
  recognised, a command was overridden by something that is not ours, or a
  query failed.

A `git worktree add` started from a repository where the hook is excluded or
disabled may not notify. A tool whose Git lacks named hooks never notifies;
refreshing the app still finds its worktrees. Git's `hook list` prints
`NAME` for an enabled entry and `disabled<TAB>NAME` for a disabled one (checked
on Apple Git 2.54.0). The probe verifies both shapes at run time.
