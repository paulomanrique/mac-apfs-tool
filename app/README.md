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

### Signed release

To run the app on other Macs, sign it with a Developer ID Application
certificate and have Apple notarize it. Save the notary credentials once with
`xcrun notarytool store-credentials PROFILE`, then run

```sh
MAC_APFS_TOOL_SIGN_IDENTITY="Developer ID Application: NAME (TEAM)" \
MAC_APFS_TOOL_NOTARY_PROFILE=PROFILE ./release.sh
```

It uploads the built app to Apple, attaches the ticket and writes
`target/mac-apfs-tool.zip`. The app runs on the processor architecture it was
built on. `MAC_APFS_TOOL_SIGN_IDENTITY` alone also works with `./build.sh`, to
sign without notarizing.

## First run

1. Add as many folders as you like: a folder with all your projects, a single
   repository, or both. The app remembers the folders and finds what each one
   holds (see [Folders](#folders)).
2. Optionally enable the [global Git hook](#global-git-hook) once, or install
   hooks for each repository.
3. **Analyze** reads the local files, including untracked and
   Git-ignored files such as dependencies. Nothing is measured before you press
   it, at the end of the guide or on the [Overview](#overview). Use the sidebar
   to filter results. Analyze again after edits outside Git or after adding or
   removing worktrees.
4. **Deduplicate** targets the repository and its listed worktrees.
   **Deduplicate pending** targets the visible repositories with candidates.
   Check the complete list and the [offline safeguards](../docs/cli.md#consolidate-existing-copies-offline).
   Stop every writer first. A file that another of your processes still has
   open for writing gets its original back, but the check cannot see processes
   of other users.
   mac-apfs-tool refuses changes in the set of available worktree roots and rescans
   before replacing files. The batch has no global rollback. After a failure,
   inspect the reported path and any remaining `.mac-apfs-tool-exchange` directories.

## Folders

**Configuration** holds the list of folders, the only places the app looks in.
Each search of a folder finds:

- Git repositories, with `repo find`: one per repository up to eight levels deep
  (hidden folders and `node_modules` are skipped), with all their registered
  worktrees, including those outside the folder. Separate clones of the same
  remote remain separate.
- Groups of [copies that are not Git worktrees](#other-duplicated-files) and of
  repeated `node_modules` and `vendor` folders, with `copies find` and
  `copies deps`, up to five and eight levels deep.

The row of a folder says what was found, or that some items could not be read.
Adding a folder searches it at once and measures nothing: what is new waits on
the Overview. **Analyze** there searches every folder again, so repositories
cloned or deleted since the last time are picked up, and **Search again** only
searches. A search is read-only and can be cancelled, which changes nothing.
Loose files that repeat in unrelated folders are not looked for.

The minus button of a folder takes away what was found only in it. The minus
button of a repository ignores that one: searches leave it out until its folder
is added again or **Show ignored again** clears the list. Neither touches your
files or installed hooks; only the app's own marker of the repository is removed. A repository or worktree added on its own is not listed apart from a
folder around it that holds the same repository.

Earlier versions kept repositories and folders of copies in separate lists. The
first launch joins them, and brings back repositories ignored inside those
folders. Automatic sharing is turned off if the joined list has folders it was not
accepted for.

## Overview

The app measures when you ask, not when it opens. Until the first analysis the
Overview shows one large **Analyze** button over the folders you chose. It
searches every folder and measures all of it, read-only, and can be cancelled.

With numbers, the top card consolidates everything: the estimated savings, the
duplicates still to share, and a bar that splits the logical size into
**Savings** (already shared), **Potential** (could be shared) and **Unique
data**. Below it, each chosen folder is a group with its own totals and the same
bar, drawn to the scale of the largest folder so the bars compare the folders
too. A group lists the repositories and the [other duplicated
files](#other-duplicated-files) found in that folder; an item inside two chosen
folders is listed under the inner one. A repository counts with all its
worktrees, wherever they are, and one in none of the folders goes to a last
group, **Repositories**. Bytes count once in the totals: a copy inside a
worktree, or inside a copy of another group, adds no size, and of what it could
share only the part outside that repository or copy is added, since the rest is
already in its numbers. Where copies and repositories overlap the totals are an
estimate; the rows of each group keep their own figures.

The numbers of the last analysis are kept in the app's preferences, so the next
launch shows them at once, with **Last analysis** saying how old the oldest one
is, and measures nothing. They come back only for what is still the same: a
repository whose worktrees were added, removed or replaced since then, and a
copy with a folder that is another directory now, wait for the next analysis.
**Analyze** in the header runs it again.

Only two things run without a click: a repository whose numbers are on screen
is measured again when its Git hook signals a checkout or merge, or when the app
itself shared files inside one of its worktrees (a group of copies or of
dependencies; it waits while another operation or a panel is open), and the
opt-in [automatic sharing](#other-duplicated-files) of dependency folders.

## Upgrading from Grove

On first launch the app imports the saved checkout list from the earlier
app preferences if available. The original preferences remain unchanged.
Use **Configuration** to remove and reinstall previously managed scripts
marked **Reinstall needed**. The new executable has its own signal
file. Edited or third-party hooks are left untouched.

## Following an operation

The fixed status area shows the repository, elapsed time, current file and
counters during scans and offline consolidation. The three consolidation
steps are analysis, APFS replacement and verification. The bar is
determinate whenever the CLI reports a known total for the current phase:
clone check (files), prefix and content hashing (reads), byte comparison
(comparisons) and replacement (candidates reviewed). Counting files, grouping
by size and summarizing have no known total, so they show counters only. A CLI
that predates the `done` and `total` progress fields still works: only the
replacement bar is shown.
The final message lists substitutions and skipped candidates or reports
an interruption. It stays available after automatic scans until dismissed,
another consolidation starts or the app quits. A failed scan is excluded
from the displayed totals.

**Cancel** is offered for read-only refreshes (**Analyze**, hook events, the
refresh button of a repository), from the moment they start. It
sends SIGTERM to the running scan, which writes nothing, and the button reads
**Canceling…** until the process has exited. No further repository is
launched and a result that finishes after the request is discarded. Cancelling
is not a failure: the repository being scanned and those not yet scanned keep
their previous totals and last scan time, and no error is recorded. Hook events
seen before the batch started do not restart the cancelled repositories; a
newer event still does. A muted line, **Analysis canceled**, stays until the
next refresh. Searching folders can be cancelled too. Consolidation and hook
changes cannot.

## Partial results

A read-only scan skips files and folders that change, vanish or cannot be read
while it runs (for example a build writing in a worktree). The CLI reports how
many in `omitted`, and the totals exclude them. A repository with `omitted > 0`
shows **Partial analysis** under its header, the overview adds **Partial
totals** (also when the totals are zero), and the consolidation
confirmation marks the repository as partial. Consolidation rescans every
folder strictly and stops if an item is still unreadable or changes.

## Reading the numbers

The table shows logical sizes of scanned files. **Savings** counts extra
names already sharing an APFS stream, including clones created outside mac-apfs-tool.
**Potential** counts independent duplicate bytes before metadata and lock
checks. Files on different volumes cannot share storage. Within each repository,
the primary checkout takes priority when choosing which name accounts for an
existing stream. The sum includes duplicates inside one checkout too. These
are current estimates. Snapshots and partial block sharing affect physical
allocation. No historical savings counter is maintained.

Hooks only signal checkout and merge events. mac-apfs-tool checks the local marker
every four seconds while open and idle, and measures again a repository whose
numbers are on screen. One never analyzed waits for **Analyze**, and nothing is
scanned on launch. There is no background daemon. A failed scan can be retried
with **Analyze** or the refresh button of the repository. See the [CLI protocol](../docs/cli.md#repositories-and-git-hooks)
for hook conflicts and integration with custom hook managers.

## Global Git hook

The **Global Git hook** card in **Configuration** (and in step 2 of the
first-run wizard, which recommends it) manages the opt-in hook described in
the [CLI guide](../docs/cli.md#global-git-hook-opt-in). Nothing is installed
until you press **Turn on for all repositories**. The card shows the
state the CLI reports, and what the installation writes: one `include.path`
line in the file `git config --global` writes (a symlink shows its target).

| State | Label | Actions |
| --- | --- | --- |
| `installed` | Active for all repositories | Remove |
| `missing` | Off | Turn on for all repositories |
| `stale` | Needs repair | Repair, Remove |
| `disabled` | Disabled in your Git configuration | Remove |
| `conflict` | Existing configuration kept | Remove (the CLI explains a refusal) |
| `unsupported` | Unavailable in this Git version | none (needs Git 2.54 or newer) |
| status failed | Couldn't check | Check |

A failed status is shown as an error, never as "missing". Installing and
removing pass the destination from the last status, and the CLI refuses when it
changed. Activating also tracks every added repository (a per-repository
failure is listed and does not undo the installation). Both commands always
pass `--target`: the status's `destination_target`, or the destination when the
status has none. Removing does not untrack. The app reads the status before it
adds the first folder (at launch and in the wizard), and whenever a status says
the hook is installed it registers every repository that has no marker yet,
decided by its effective coverage (covered, partial, stale, unknown or not
reported): one that is excluded, disabled in its own configuration or outside
the hook is left alone, while a partly excluded one (`excluded_by_app` with
partial coverage) still gets its marker. The same rule applies when a folder is
added. Ignoring a
repository untracks it in the background; adding the same folder again waits for
that, so the new marker is never removed afterwards.

With the hook installed, each repository row shows its coverage (**Covered by the
global hook**, **Excluded from the global hook**, **Disabled in the repository
configuration**, **Partial coverage in worktrees**, **Outside the global hook**) and offers
**Include** whenever the app's exclusion is registered (`excluded_by_app`, even
when the coverage is partial), or **Exclude from the global hook** for a repository
that is not excluded and is covered or partly covered. A disabled hook's
explanation names the key from the status (`hook.<name>.enabled`). The overview shows **Hooks active**
for a repository covered by either kind of hook, and the attention dot in
the sidebar only for repositories covered by neither. A CLI that does not
report `global` leaves the coverage unknown.

**Found by Git** lists repositories the hook saw that are neither added
nor ignored: **Add** adds the repository, and its folder when no chosen folder
contains it (and removes it from the queue); with automatic sharing on, it then
covers that folder too, and the list says so,
**Ignore** remembers its common directory in the app preferences
(`ignoredDiscoveries`) and removes it from the queue, **Clear** empties the
queue. Before adding, the app runs `repo inspect` on the folder and requires
the same common directory the record names, checking the answer it actually
adds (the one after waiting for a pending forget); otherwise nothing is added or
tracked, that exact record is dropped and a message says so. The same happens
when the folder cannot be inspected and no longer exists. Any other inspection
failure keeps the record and shows the error. Drops name the record's common
directory and root (`hooks discovered drop COMMON_DIR ROOT`); a CLI that
refuses the root as a usage error gets the drop again without it. Requests to
the queue (list, drop, clear) run one after the other in the order they were
made, and only the newest answer is shown, so an older read never brings back
rows a clear removed. A failed read, drop or clear is reported under the card. **Show ignored again** clears the ignored list
and searches the folders. Ignoring a repository in the list, or removing its
folder, also asks the CLI to untrack it (best effort).
Repositories with non-UTF-8 paths are not listed. The queue is kept only on
this Mac.

The global hook shares a new worktree's files before `git worktree add`
returns, so a repository it covers is never offered anything. Checkouts and
merges only signal. In a repository the hook does not cover, when a refresh
finds a worktree the app has not seen before and there are duplicate bytes, a card
offers **Share the new worktrees' files…**, which opens the usual consolidation
confirmation (nothing changes until it is confirmed, and cancelling keeps the
offer). **Dismiss** marks the new worktrees as seen, and so does a
consolidation of that repository that runs. The offer is shown only while the
repository's latest refresh succeeded with measurements. The worktrees seen so
far are kept per repository in `knownWorktrees` and follow the current
inventory after each successful inspect or scan, each with the identity of its
directory (device and file system number): a path that vanished is forgotten,
and a path whose directory is another one now counts as new, so a worktree
recreated there is offered again. Preferences that hold only paths (written by
earlier versions) are still read, as known without an identity, and get one on
the next save. The first time a
repository is seen, nothing is offered. A new worktree without duplicates is
marked as seen quietly.

## Other duplicated files

Each folder's group on the [Overview](#overview) also lists copies of a project
that are not Git worktrees, such as a Mercurial checkout copied to another
folder, and `node_modules` or Composer `vendor` folders installed more than
once, found in the [configured folders](#folders). **Analyze** runs
`copies scan` on each group found and shows the estimated savings per copy.
Dependencies
inside a copied project are measured with the project; when a folder outside it
has the same ones, one of the copies stands for them all. Dependencies inside a
Git worktree also count in that repository's totals. The first folder of a
group is the reference and is never changed. **Deduplicate** asks for
confirmation with every path listed. A folder that could not be read
is reported, and cancelling a search keeps the previous results. See
[copies outside Git](../docs/cli.md#copies-outside-git).

**Share node_modules and vendor automatically** is off until you turn it on.
While the app is open, it then follows the system's file events for the chosen
folders and shares a new or updated dependency folder after 5 minutes without
changes, edits inside a package included, with a copy already shared. It also
looks 5 minutes after the app starts and every 30 minutes. Right before an
exchange it asks the system for the events still held back, and shares nothing
without that answer: it starts following the folders again, and after three
unanswered attempts in a row it waits until the folders or the switch change.
Turning it off stops a look at once; files already being exchanged are finished
first, and quitting the app waits for them. There is no background service.
Project copies are never shared without a confirmation.

## Languages

English is the development language and the text of every source string. The
app has 47 translations, all generated by AI; corrections are
[welcome](../CONTRIBUTING.md#translations). It follows the macOS language list
unless told otherwise: the header of **Configuration**, and of the first-run
guide, has a menu with **System default** and every language of the app, each
under its own name. The menu shows the language chosen, so it can be found in
any language; **Settings** (⌘,) has the same picker. The
choice is the app's own `AppleLanguages` preference (such as `["pt-BR"]`;
**System default** removes the key, and the macOS list applies again). It
applies after a restart, so the picker then shows "The new language applies
after the app restarts." and **Restart now**, which opens a new instance of the
app and quits the running one. The button waits while an operation is running.
Numbers, sizes and dates follow the locale macOS gives the app for its language
and region, never fixed separators. Arabic, Hebrew, Persian and Urdu lay the
window out from right to left.

Every call to the CLI carries `MAC_APFS_TOOL_LANG`, set to the language the
app resolved (such as `en` or `pt-BR`), so the CLI's messages are in the
language the window shows.

Text lives in `app/Resources/<language>.lproj`: `Localizable.strings` for plain
strings and `Localizable.stringsdict` for the ones that change with a number
(files replaced, worktrees, repositories that failed). The key is the English
text. Views write `Text("…")` or `Button("…")`; code that is not a view uses
`String(localized:)`, or `plural(_:_:)` for a `.stringsdict` entry. Keep each
sentence whole, with `%@` and `%lld` for the values, so a language can order
them as it needs (`%2$@` is the second value). `build.sh` copies the `.lproj`
folders into `Contents/Resources`, `Info.plist` lists them in
`CFBundleLocalizations`, and the picker shows what the bundle has.

### Adding a language

1. Copy `app/Resources/en.lproj` to `app/Resources/<code>.lproj` (for example
   `ro.lproj`) and translate the values. Keep every key, specifier and plural
   variable, and give each plural entry the forms the language needs (`one`,
   `few`, `many`, `other`). Show the number with its specifier, not as a
   literal `1`: in many languages `one` covers other numbers too.
2. Copy `src/messages/pt-BR.json` to `src/messages/<code>.json` and translate
   the English texts of `src/msg.rs` there. Add the code to `translations!` in
   `src/msg.rs`.
3. Add the code to `CFBundleLocalizations` in `app/Info.plist`, and its plural
   forms to `app/Tests/localization.py` if they are not just `one` and `other`.
4. In a right-to-left language, start a text with `\U200F` (`&#x200F;` in the
   `.stringsdict` format) when it begins with a Latin word or a value: macOS
   takes the direction of a line from its first letter. A new right-to-left
   language also goes into `RIGHT_TO_LEFT` in `app/Tests/localization.py`.
5. Run `cargo test`, `./build.sh` and `./test.sh <code>`, and look at the
   screens in `target/`.

## Tests

After building, run `./test.sh`. This compiles a Swift smoke test,
creates disposable repositories and worktrees, checks saved selections, a
real checkout event, scoped deduplication and hook removal. It decodes old
and new progress and report schemas, and uses a fake tool to prove that
cancelling stops the child process, launches no further repository and keeps
the previous totals. It also drives the global hook through the built CLI
(status, install, stale and repair, track, exclude and include, discovery by a
real checkout, ignore and adopt, forget, remove), checks discovery filtering
and the new-worktree offers (including recreated directories and the older
path-only preferences). A fake CLI covers the discovery queue's ordering and the
drop with and without the root, which repositories get a marker by coverage, and
what adopting a record does when the folder changed or cannot be inspected. Then it renders the native views to
`target/mac-apfs-tool-<screen>-<language>.png`, including the `global-*`
screens.

`test.sh` first runs `app/Tests/localization.py`: every language must have the
same keys and the same values in each text, in any order, and the plural forms
it needs, in `.strings` and `.stringsdict`; the languages must match
`Info.plist` and `src/messages`; and no string literal in `app/Sources` may
keep a translated text. It then runs the smoke test once per language, launched
with `-AppleLanguages`, with the `.lproj` folders copied next to the test
executable in `target/`: English, Brazilian Portuguese and Arabic, or the
languages named on the command line (`./test.sh de ja`). The renders end in the
language code (`-pt-BR.png`), and each assertion on app text uses the localized
string of that run. One text with a number is tried in every language with
several numbers in each run, as a sample of the plural forms. Every store of the test keeps its preferences in a file under the temporary
folder, so a run leaves nothing in `~/Library/Preferences`. The test also covers the language
setting in one of those files (never the real domain), the restart's
configuration (a new instance; nothing is relaunched) and that every CLI call
carries `MAC_APFS_TOOL_LANG`. The one check of CLI wording (the note about a
hook file that is not the app's) sets `MAC_APFS_TOOL_LANG=pt-BR` for that call,
whatever the app's language.

Every Git and CLI call in the smoke test (fixture setup in `test.sh` and in
Swift included) runs with every inherited `GIT_*` variable removed, and with
`GIT_CONFIG_GLOBAL`, `GIT_CONFIG_NOSYSTEM=1`, `HOME`, `XDG_CONFIG_HOME` and
`MAC_APFS_TOOL_DATA_DIR` pointing into one temporary directory
(`Native(tool:environment:)` and `Smoke.git`, used only by tests), so a caller's
`GIT_DIR` or `GIT_CONFIG_COUNT` cannot redirect Git, and the real Git
configuration and the real app data are never read or written. The hook runs
detached, so the checks wait (at most 5 s) for its marker and discovery record. The screens use fixture paths only. Run `cargo test --release --locked`
on APFS for the CLI integration tests.
