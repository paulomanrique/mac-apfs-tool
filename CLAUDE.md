# mac-apfs-tool

## Product direction

Keep Git worktrees fast on macOS, especially large checkouts with many small
files. Use native APFS copy-on-write clones on the same volume. Keep normal
filesystem operations independent of the app. Avoid filesystem interception,
compression and long-running services. Measure both latency and sharing.

## Architecture

- The Rust CLI is the single implementation of scanning, Git discovery,
  checkout creation, hook management and offline consolidation. See
  `src/apfs.rs`, `src/scan.rs`, `src/repo.rs` and `src/worktree.rs`.
- SwiftUI in `app/Sources` invokes the bundled CLI. Keep the executable name,
  bundle, shell scripts, progress stream and Codable models in sync.
- The GUI uses Brazilian Portuguese. Keep actions visible from click through
  completion. Show the active repository, stage, elapsed time, file and real
  counters. Use a determinate bar only with a known total. Retain the last
  consolidation result across refreshes and distinguish failed scans from zero.
- Keep stdout machine-readable for repository commands. The app requests
  progress on stderr with `MAC_APFS_TOOL_PROGRESS=1`. Never publish actual
  user paths, reports, preferences or logs in fixtures or screenshots.

## Data integrity

- Compare regular files by device, size, APFS stream, prefix, full hash and
  bytes as appropriate. Revalidate identities and metadata around changes.
  Count each extra full clone once. Report logical estimates and distinguish
  existing sharing from possible savings.
- Keep scans read-only. Consolidation requires an explicit offline operation,
  backup, inactive directories and confirmation of every affected root.
  Preserve uncertain exchanges for inspection, including legacy staging
  directories. Advisory locks cannot protect an active writer.
- Let Git prepare the checkout in a private staging directory. Validate
  contents, modes and filters. Never hard-link editable working files.
- Keep hooks fast and optional. Installed hooks only signal a refresh.
  Preserve foreign scripts and custom hook paths. Never replace files on
  checkout or merge. Preserve compatibility with previously managed hooks
  without silently rewriting user configuration.

## Planned Git integration

The current installer is per repository. The intended next step is a single
opt-in installation in the wizard and settings, with status, removal, exclusions
and discovery of repositories encountered through Git. A local Git 2.54
experiment confirmed named hooks can coexist with repository scripts.
Feature-detect support, avoid taking over `core.hooksPath`, and test with
isolated Git configuration. Keep existing clients working when unavailable.

## Verification

Run from the root on macOS with APFS. Use disposable fixtures, never a real
checkout for mutation tests.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --release
./build.sh
./test.sh
codesign --verify --deep --strict target/release/mac-apfs-tool.app
```

Inspect the rendered test screens in `target/` for UI changes. Keep the
[CLI guide](docs/cli.md), [app guide](app/README.md) and README current.
