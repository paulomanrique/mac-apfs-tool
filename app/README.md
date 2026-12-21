# mac-apfs-tool

A macOS 14+ SwiftUI app for the [native APFS CLI](../docs/cli.md).
Build locally with the repository Rust toolchain, Apple Command Line Tools
and Git. From the repository root, run

```sh
./build.sh
open target/release/mac-apfs-tool.app
```

The build produces an ad hoc signed app for the current machine. If you plan
to move it out of the build directory, do that before installing hooks.

## First run

1. Choose one or more trusted Git checkout roots. Selecting any linked worktree
   registers the same repository once. mac-apfs-tool stores the primary paths in local
   app preferences. Separate clones of the same remote remain separate.
2. Optionally install hooks for each repository. Open **Ajustes e hooks** to
   verify installation, remove managed hooks, add folders or forget a repository.
   Forgetting a repository leaves its files and hooks in place.
3. **Analisar worktrees** reads the local files, including untracked and
   Git-ignored files such as dependencies. Use the sidebar to filter results.
   Refresh after edits outside Git or after adding or removing worktrees.
4. **Deduplicar** targets the repository and its listed worktrees.
   **Deduplicar pendentes** targets the visible repositories with candidates.
   Check the complete list and the [offline safeguards](../docs/cli.md#consolidate-existing-copies-offline).
   Back up the directories and stop every writer first. Open editors, build
   tools, databases and sync clients can lose writes during replacement.
   mac-apfs-tool refuses changes in the set of available worktree roots and rescans
   before replacing files. The batch has no global rollback. After a failure,
   inspect the reported path and any remaining `.mac-apfs-tool-exchange` directories.

## Upgrading from Grove

On first launch the app imports the saved checkout list from the earlier
app preferences if available. The original preferences remain unchanged.
Use **Ajustes e hooks** to remove and reinstall previously managed scripts
marked **Reinstalação necessária**. The new executable has its own signal
file. Edited or third-party hooks are left untouched.

## Following an operation

The fixed status area shows the repository, elapsed time, current file and
counters during scans and offline consolidation. The three consolidation
steps are analysis, APFS replacement and verification. The bar measures
candidates reviewed during replacement. The other steps have no fixed total.
The final message lists substitutions and skipped candidates or reports
an interruption. It stays available after automatic scans until dismissed,
another consolidation starts or the app quits. A failed scan is excluded
from the displayed totals.

## Reading the numbers

The table shows logical sizes of scanned files. **Economia** counts extra
names already sharing an APFS stream, including clones created outside mac-apfs-tool.
**Potencial** counts independent duplicate bytes before metadata and lock
checks. Files on different volumes cannot share storage. Within each repository,
the primary checkout takes priority when choosing which name accounts for an
existing stream. The sum includes duplicates inside one checkout too. These
are current estimates. Snapshots and partial block sharing affect physical
allocation. No historical savings counter is maintained.

Hooks only signal checkout and merge events. mac-apfs-tool checks the local marker
every four seconds while open and idle, and scans registered repositories
on launch. There is no background daemon. A failed scan can be retried with
the refresh button. See the [CLI protocol](../docs/cli.md#repositories-and-git-hooks)
for hook conflicts and integration with custom hook managers.

## Tests

After building, run `./test.sh`. This compiles a Swift smoke test,
creates disposable repositories and worktrees, checks saved selections, a
real checkout event, scoped deduplication and hook removal, then renders the
native views to `target/mac-apfs-tool-*.png`. Run `cargo test --release --locked` on APFS for the CLI integration tests.
