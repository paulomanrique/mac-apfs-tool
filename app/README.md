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
failure is listed and does not undo the installation). Removing does not
untrack. Adding a repository while the hook is installed tracks it too, except
one that is excluded or disabled in its own configuration.

With the hook installed, each repository row shows its coverage (**Coberto pelo
hook global**, **Excluído**, **Desativado na configuração do repositório**,
**Cobertura parcial nas worktrees**, **Fora do hook global**) and offers
**Excluir do hook global** or **Incluir**. The overview shows **Hooks ativos**
for a repository covered by either kind of hook, and the attention dot in
the sidebar only for repositories covered by neither. A CLI that does not
report `global` leaves the coverage unknown.

**Encontrados pelo Git** lists repositories the hook saw that are neither added
nor ignored: **Adicionar** adds the folder (and removes it from the queue),
**Ignorar** remembers its common directory in the app preferences
(`ignoredDiscoveries`) and removes it from the queue, **Limpar** empties the
queue. **Mostrar ignorados novamente** clears the ignored list. Forgetting a
repository also ignores it, and asks the CLI to untrack it (best effort).
Repositories with non-UTF-8 paths are not listed. The queue is kept only on
this Mac.

The hook only signals. When a refresh finds a worktree the app has not seen
before in a known repository, and that repository has duplicate bytes, a card
offers **Compartilhar arquivos…**, which opens the usual consolidation
confirmation (nothing changes until it is confirmed). **Dispensar** marks the
new worktrees as seen. The worktrees seen so far are kept per repository in
`knownWorktrees`; the first time a repository is seen, nothing is offered. A
new worktree without duplicates is marked as seen quietly.

## Tests

After building, run `./test.sh`. This compiles a Swift smoke test,
creates disposable repositories and worktrees, checks saved selections, a
real checkout event, scoped deduplication and hook removal. It decodes old
and new progress and report schemas, and uses a fake tool to prove that
cancelling stops the child process, launches no further repository and keeps
the previous totals. It also drives the global hook through the built CLI
(status, install, stale and repair, track, exclude and include, discovery by a
real checkout, ignore and adopt, forget, remove), checks discovery filtering
and the new-worktree offers, and then renders the native views to
`target/mac-apfs-tool-*.png`, including the `global-*` screens.

Every call to the built CLI in the smoke test runs with `GIT_CONFIG_GLOBAL`,
`GIT_CONFIG_NOSYSTEM=1`, `HOME`, `XDG_CONFIG_HOME` and `MAC_APFS_TOOL_DATA_DIR`
pointing into a temporary directory (`Native(tool:environment:)`, used only by
tests), so the real Git configuration and the real app data are never read or
written. The screens use fixture paths only. Run `cargo test --release --locked`
on APFS for the CLI integration tests.
