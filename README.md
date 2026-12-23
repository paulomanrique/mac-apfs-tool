# mac-apfs-tool

Inspect duplicate files across Git worktrees and share identical contents
using [native APFS clones](https://developer.apple.com/documentation/xcode/reducing-your-app-s-disk-usage).
The Rust CLI and SwiftUI app work directly with ordinary macOS directories.
No mounted volume, kernel extension or background service is required.

![mac-apfs-tool showing logical size, existing sharing and potential savings for two test repositories](docs/dashboard.png)

**Experimental.** Start with a read-only scan. Consolidation replaces files
and requires that nothing is writing to the worktrees. Read the
[offline safeguards](docs/cli.md#consolidate-existing-copies-offline) first.

## Install

Download the app from the
[latest release](https://github.com/paulomanrique/mac-apfs-tool/releases/latest),
unzip it and move it to Applications. It is signed and notarized, and needs
macOS 14 or later on Apple silicon. The command-line tool is inside the app, at
`mac-apfs-tool.app/Contents/MacOS/mac-apfs-tool`.

The interface is in English and Brazilian Portuguese (Settings > Language).
Add as many folders as you like in its Configuration. The app finds the Git
repositories in them, with their registered worktrees even outside those
folders, copies of projects outside Git and repeated dependencies. Independent
clones of a remote are separate repositories.

## Build from source

Use macOS 14 or later with local APFS storage, Apple Command Line Tools,
Git with `git hook run`, and Rust via rustup. The repository pins Rust 1.90.
Python 3 is used by the desktop smoke test and the APFS experiment.

```sh
git clone https://github.com/paulomanrique/mac-apfs-tool.git
cd mac-apfs-tool
./build.sh
open target/release/mac-apfs-tool.app
```

The build produces a locally signed desktop app and a standalone CLI. See the
[app guide](app/README.md#signed-release) to sign and notarize it.

## Command line

For a CLI-only build, run `cargo build --release --locked`.

```sh
tool=target/release/mac-apfs-tool
"$tool" --help
"$tool" scan ~/Code/project
"$tool" repo scan ~/Code/project
"$tool" hooks status ~/Code/project
```

- `scan` audits a directory and reports progress on stderr. `watch` repeats
  the inventory every minute. Both leave files untouched.
- `repo scan` returns JSON with per-worktree totals. Scans include ignored
  dependencies and exclude Git metadata.
- `copies` finds whole copies of a project outside Git, such as Mercurial
  checkouts, and measures or consolidates them.
- `worktree` creates a Git worktree, verifying eligible clones against
  Git's actual checkout before publishing them.
- Optional `post-checkout` and `post-merge` hooks signal the desktop app to
  refresh. Install them per repository, or once for every repository with
  `hooks global install` on Git with named hooks (2.54 or later). The global
  hook also shares the files of every new worktree before `git worktree add`
  returns, whichever tool creates it, and lists repositories the app does not
  track yet.

## What the numbers mean

If 20 copies of a file share one APFS stream, the dashboard counts 19 copies
as shared. Editing one clone keeps the others independent. Removing one
checkout leaves the other copies intact. Use Git's worktree commands to
manage linked checkouts and keep the shared Git repository available.

Potential savings count matching logical bytes before lock and metadata checks.
Physical space reclaimed varies with snapshots, partial block sharing and
clones outside the scan. The app shows current estimates, not a lifetime total.

## Guides and verification

- [Desktop setup and progress](app/README.md)
- [CLI commands, hook management and recovery](docs/cli.md)
- [Reproducible APFS experiment](experiments/macos-apfs-worktrees/README.md)

After building, run `cargo test --release --locked` and `./test.sh` on APFS.
The tests create disposable repositories.

## License

[MIT](LICENSE). You can use, change and sell it, including in commercial
products, as long as you keep the copyright and license notice. The app
includes [third-party software](THIRD-PARTY-NOTICES.txt) under its own licenses.

See [CONTRIBUTING](CONTRIBUTING.md) to help, and [SECURITY](SECURITY.md) to
report a vulnerability.
