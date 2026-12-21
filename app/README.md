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
2. Optionally enable the [global Git hook](#global-git-hook) once, or install
   hooks for each repository. Open **Ajustes e hooks** to verify installation,
   remove managed hooks, add folders or forget a repository. Forgetting a
   repository leaves its files and hooks in place.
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

**Cancelar** is offered for read-only refreshes (launch, hook events, the
refresh button, the first scan after setup), from the moment they start. It
sends SIGTERM to the running scan, which writes nothing, and the button reads
**Cancelando…** until the process has exited. No further repository is
launched and a result that finishes after the request is discarded. Cancelling
is not a failure: the repository being scanned and those not yet scanned keep
their previous totals and last scan time, and no error is recorded. Hook events
seen before the batch started do not restart the cancelled repositories; a
newer event still does. A muted line, **Análise cancelada**, stays until the
next refresh. Consolidation, hook changes and adding folders cannot be
cancelled.

## Partial results

A read-only scan skips files and folders that change, vanish or cannot be read
while it runs (for example a build writing in a worktree). The CLI reports how
many in `omitted`, and the totals exclude them. A repository with `omitted > 0`
shows **Análise parcial** under its header, the overview adds **Totais
parciais** (also when the totals are zero), and the consolidation
confirmation marks the repository as partial. Consolidation rescans every
folder strictly and stops if an item is still unreadable or changes.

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

## Global Git hook

The **Hook global do Git** card in **Ajustes e hooks** (and in step 2 of the
first-run wizard, which recommends it) manages the opt-in hook described in
the [CLI guide](../docs/cli.md#global-git-hook-opt-in). Nothing is installed
until you press **Ativar para todos os repositórios**. The card shows the
state the CLI reports, and what the installation writes: one `include.path`
line in the file `git config --global` writes (a symlink shows its target).

| State | Label | Actions |
| --- | --- | --- |
| `installed` | Ativo em todos os repositórios | Remover |
| `missing` | Desativado | Ativar para todos os repositórios |
| `stale` | Reparo necessário | Reparar, Remover |
| `disabled` | Desativado na sua configuração do Git | Remover |
| `conflict` | Configuração existente preservada | Remover (the CLI explains a refusal) |
| `unsupported` | Indisponível nesta versão do Git | none (needs Git 2.54 or newer) |
| status failed | Não foi possível verificar | Verificar |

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
added. Forgetting a
repository untracks it in the background; adding the same folder again waits for
that, so the new marker is never removed afterwards.

With the hook installed, each repository row shows its coverage (**Coberto pelo
hook global**, **Excluído**, **Desativado na configuração do repositório**,
**Cobertura parcial nas worktrees**, **Fora do hook global**) and offers
**Incluir** whenever the app's exclusion is registered (`excluded_by_app`, even
when the coverage is partial), or **Excluir do hook global** for a repository
that is not excluded and is covered or partly covered. A disabled hook's
explanation names the key from the status (`hook.<name>.enabled`). The overview shows **Hooks ativos**
for a repository covered by either kind of hook, and the attention dot in
the sidebar only for repositories covered by neither. A CLI that does not
report `global` leaves the coverage unknown.

**Encontrados pelo Git** lists repositories the hook saw that are neither added
nor ignored: **Adicionar** adds the folder (and removes it from the queue),
**Ignorar** remembers its common directory in the app preferences
(`ignoredDiscoveries`) and removes it from the queue, **Limpar** empties the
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
rows a clear removed. A failed read, drop or clear is reported under the card. **Mostrar ignorados novamente** clears the ignored list. Forgetting a
repository also ignores it, and asks the CLI to untrack it (best effort).
Repositories with non-UTF-8 paths are not listed. The queue is kept only on
this Mac.

The hook only signals. When a refresh finds a worktree the app has not seen
before in a known repository, and that repository has duplicate bytes, a card
offers **Compartilhar arquivos…**, which opens the usual consolidation
confirmation (nothing changes until it is confirmed, and cancelling keeps the
offer). **Dispensar** marks the new worktrees as seen, and so does a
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
`target/mac-apfs-tool-*.png`, including the `global-*` screens.

Every Git and CLI call in the smoke test (fixture setup in `test.sh` and in
Swift included) runs with every inherited `GIT_*` variable removed, and with
`GIT_CONFIG_GLOBAL`, `GIT_CONFIG_NOSYSTEM=1`, `HOME`, `XDG_CONFIG_HOME` and
`MAC_APFS_TOOL_DATA_DIR` pointing into one temporary directory
(`Native(tool:environment:)` and `Smoke.git`, used only by tests), so a caller's
`GIT_DIR` or `GIT_CONFIG_COUNT` cannot redirect Git, and the real Git
configuration and the real app data are never read or written. The hook runs
detached, so the checks wait (at most 5 s) for its marker and discovery record. The screens use fixture paths only. Run `cargo test --release --locked`
on APFS for the CLI integration tests.
