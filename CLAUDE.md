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
- The GUI is localized: English is the source text, with 47 translations in
  `app/Resources/<lang>.lproj`. Add every new string to all of them, and CLI
  prose to `src/msg.rs` and every `src/messages/<lang>.json`;
  `app/Tests/localization.py` and the Rust tests find what is missing.
  Keep actions visible from click through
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
  inactive directories and confirmation of every affected root. The one
  exception is the visible, opt-in automatic sharing of quiet `node_modules`
  and `vendor` folders inside folders the user chose, only while the app is
  open (`app/Sources/Watch.swift`); never extend it to project files. Never ask for
  a backup: every exchange is verified before the old file goes.
  Preserve uncertain exchanges for inspection, including legacy staging
  directories. Advisory locks cannot protect an active writer.
- Let Git prepare the checkout in a private staging directory. Validate
  contents, modes and filters. Never hard-link editable working files.
- Keep hooks fast and optional. Ordinary checkouts, branch switches and merges
  only signal a refresh. Preserve foreign scripts, custom hook paths and
  compatibility with previously managed hooks without silently rewriting user
  configuration.

## Git integration

Hooks come per repository or as one opt-in global hook (`src/global.rs`): an
app-owned fragment registered with a single exact `include.path` in the global
Git config. Publish the fragment before registering it and unregister before
deleting it. Decide ownership by key origin, pin the write destination shown to
the user, and preserve user keys and exclusions. The global hook never creates
markers, prints nothing and returns 0. Its detached signal starts no Git
process. A creation-form post-checkout runs in the foreground and may use Git
and replace verified tracked files only in a newly created linked worktree.
Feature-detect named hooks, avoid taking over `core.hooksPath`, and test with
isolated `HOME`, `GIT_CONFIG_GLOBAL`, `XDG_CONFIG_HOME` and
`MAC_APFS_TOOL_DATA_DIR`. Keep existing clients working when unavailable.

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
