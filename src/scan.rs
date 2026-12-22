use crate::apfs::{self, Stamp};
use crate::holders;
use crate::msg::{Msg, err};
use crate::signals;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::os::macos::fs::MetadataExt as MacMetadataExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
const MAX_WORKERS: usize = 8;

/// What a pass does when a file or directory changes or vanishes while it
/// runs. Strict aborts on any change it detects (and says nothing about a
/// change it cannot detect). Tolerant leaves the affected item out of the
/// report and counts it in `omitted`. Every entry point chooses explicitly:
/// read-only scans are tolerant, anything that precedes a mutation is strict.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Policy {
    Strict,
    Tolerant,
}

/// The tool's own stamp check failed: the file is no longer what the
/// inventory recorded. It is recognized by downcast, never by `ErrorKind`.
#[derive(Debug)]
struct Changed(PathBuf);

impl fmt::Display for Changed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = Msg::FileChangedDuringScan {
            path: self.0.clone(),
        };
        write!(f, "{message}")
    }
}

impl std::error::Error for Changed {}

/// Outcomes a changing tree can explain. Everything else (EIO, missing clone
/// IDs, a byte mismatch behind an equal hash) is a real failure in both
/// policies.
fn omittable(e: &io::Error) -> bool {
    if let Some(inner) = e.get_ref()
        && (inner.is::<Changed>() || inner.is::<apfs::NotLocalFile>())
    {
        return true;
    }
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::PermissionDenied
    ) || e.raw_os_error() == Some(libc::ELOOP)
}

fn tolerated(policy: Policy, e: &io::Error) -> bool {
    policy == Policy::Tolerant && omittable(e)
}

// While comparing, a file truncated under the reader surfaces as a short read.
fn tolerated_read(policy: Policy, e: &io::Error) -> bool {
    tolerated(policy, e) || (policy == Policy::Tolerant && e.kind() == io::ErrorKind::UnexpectedEof)
}

fn tolerate<T>(policy: Policy, result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if tolerated(policy, &e) => Ok(None),
        Err(e) => Err(e),
    }
}

#[derive(Clone, Default, serde::Serialize)]
struct Progress {
    pass: &'static str,
    reviewed: usize,
    targets: usize,
    replaced: usize,
    phase: &'static str,
    #[serde(serialize_with = "display_path")]
    path: PathBuf,
    dirs: usize,
    files: usize,
    skipped: usize,
    checked: usize,
    candidates: usize,
    hashes: usize,
    hash_bytes: Option<(u64, u64)>,
    comparisons: usize,
    groups: usize,
    // Tasks resolved in the current phase (omissions included) and the number
    // the phase will resolve. A zero total means there is no determinate bar.
    done: usize,
    total: usize,
    // Workers currently hashing a file of 8 MiB or more.
    #[serde(skip)]
    large: usize,
    // The most recently started file, shown again once no byte counter is.
    #[serde(skip)]
    latest: PathBuf,
}

fn display_path<S: serde::Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

/// Shared progress. `state` is only ever held for short field updates.
/// `output` orders the writers: a writer takes it first, snapshots the state,
/// releases the state, then writes. Later lines therefore always carry later
/// snapshots, and a reader that stops draining stderr can only block the
/// writer that holds `output`, never a worker.
struct Tracker {
    state: Mutex<Progress>,
    output: Mutex<()>,
}

impl Tracker {
    fn new(state: Progress) -> Self {
        Self {
            state: Mutex::new(state),
            output: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Progress> {
        self.state.lock().unwrap()
    }

    // Progress is optional. Losing the UI must not interrupt an offline exchange.
    fn emit(&self) {
        let _turn = self.output.lock().unwrap();
        let line = {
            let p = self.lock();
            if p.pass.is_empty() {
                return;
            }
            serde_json::to_string(&*p).unwrap()
        };
        let _ = writeln!(io::stderr(), "mac-apfs-tool-progress {line}");
    }
}

type Updates<'a> = Option<&'a Tracker>;

// Keep filesystem calls and terminal output outside the lock. A separate
// reporter can still identify the current path when a read stalls.
fn update(
    progress: Updates<'_>,
    phase: &'static str,
    path: &Path,
    count: impl FnOnce(&mut Progress),
) {
    if let Some(tracker) = progress {
        let mut p = tracker.lock();
        p.phase = phase;
        // While one large file shows its byte counter, the path stays on it.
        path.clone_into(&mut p.latest);
        if p.hash_bytes.is_none() {
            path.clone_into(&mut p.path);
        }
        count(&mut p);
    }
}

fn emit(progress: Updates<'_>) {
    if let Some(tracker) = progress {
        tracker.emit();
    }
}

// A phase announces its total up front, including when there is no work.
fn begin(progress: Updates<'_>, phase: &'static str, total: usize) {
    if let Some(tracker) = progress {
        {
            let mut p = tracker.lock();
            p.phase = phase;
            p.done = 0;
            p.total = total;
            p.hash_bytes = None;
        }
        tracker.emit();
    }
}

fn resolved(progress: Updates<'_>) {
    if let Some(tracker) = progress {
        tracker.lock().done += 1;
    }
}

impl Progress {
    // A byte counter is always published with its owner's path. When the
    // counter goes away the path returns to the most recently started file.
    fn show_bytes(&mut self, bytes: Option<(u64, u64)>, owner: &Path) {
        let shown = self.hash_bytes.is_some();
        self.hash_bytes = bytes;
        if bytes.is_some() {
            owner.clone_into(&mut self.path);
        } else if shown {
            self.path.clone_from(&self.latest);
        }
    }

    fn show(&self, elapsed: Duration) {
        let secs = elapsed.as_secs();
        if self.candidates == 0 {
            eprintln!(
                "[{secs}s] {}  dirs={} files={} skipped={}  {:?}",
                self.phase, self.dirs, self.files, self.skipped, self.path
            );
        } else {
            let bytes = self
                .hash_bytes
                .map(|(done, total)| format!(" ({}/{} MiB)", done / MIB, total.div_ceil(MIB)))
                .unwrap_or_default();
            eprintln!(
                "[{secs}s] {}{bytes}  APFS={}/{} hashes={} comparisons={} groups={}  {:?}",
                self.phase,
                self.checked,
                self.candidates,
                self.hashes,
                self.comparisons,
                self.groups,
                self.path
            );
        }
    }
}

#[derive(Default, PartialEq, Eq)]
struct Inventory {
    files: BTreeMap<PathBuf, (Stamp, usize)>,
    skipped: usize,
    // Entries and directories a tolerant walk could not read. A directory
    // counts once however many files it hides.
    omitted: usize,
}

fn inventory(root: &Path, progress: Updates<'_>, policy: Policy) -> io::Result<Inventory> {
    let mut result = Inventory::default();
    collect(root, progress, &mut result, None, policy, Trees::Standard)?;
    Ok(result)
}

// Preserve recovery data from both the original and the standalone tool.
pub(crate) fn reserved(name: &std::ffi::OsStr) -> bool {
    let name = name.as_bytes();
    [b".mac-apfs-tool-".as_slice(), b".vdisk-"]
        .iter()
        .any(|prefix| {
            name.get(..prefix.len())
                .is_some_and(|part| part.eq_ignore_ascii_case(prefix))
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trees {
    Standard,
    Copies,
}

pub(crate) fn other_vcs_store(name: &std::ffi::OsStr) -> bool {
    let name = name.as_bytes();
    name.eq_ignore_ascii_case(b".hg") || name.eq_ignore_ascii_case(b".svn")
}

fn collect(
    root: &Path,
    progress: Updates<'_>,
    result: &mut Inventory,
    tree: Option<usize>,
    policy: Policy,
    trees: Trees,
) -> io::Result<()> {
    // The root failing is always an error, in both policies.
    let dev = root.metadata()?.dev();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        update(progress, "Reading directory", &dir, |p| p.dirs += 1);
        let nested = dir != root;
        let listing = match fs::read_dir(&dir) {
            Ok(listing) => listing,
            Err(e) if nested && tolerated(policy, &e) => {
                result.omitted += 1;
                continue;
            }
            Err(e) => return Err(e),
        };
        for entry in listing {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) if nested && tolerated(policy, &e) => {
                    result.omitted += 1;
                    break;
                }
                Err(e) => return Err(e),
            };
            let path = entry.path();
            update(progress, "Reading metadata", &path, |p| {
                p.files = result.files.len();
                p.skipped = result.skipped;
            });
            let name = entry.file_name();
            if trees == Trees::Copies && other_vcs_store(&name) {
                result.skipped += 1;
                continue;
            }
            let m = match entry.metadata() {
                Ok(m) => m,
                Err(e) if tolerated(policy, &e) => {
                    result.omitted += 1;
                    continue;
                }
                Err(e) => return Err(e),
            };
            if reserved(&name)
                || name.as_bytes().eq_ignore_ascii_case(b".git")
                || m.dev() != dev
                || apfs::dataless(&m)
            {
                result.skipped += 1;
            } else if m.is_dir() {
                // A nested Git checkout belongs to its own inventory, even when
                // Git registers it as another worktree of this repository.
                let checkout = if tree.is_some() {
                    match path.join(".git").try_exists() {
                        Ok(found) => found,
                        Err(e) if tolerated(policy, &e) => {
                            result.omitted += 1;
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                } else {
                    false
                };
                if checkout {
                    result.skipped += 1;
                } else {
                    dirs.push(path);
                }
            } else if m.is_file() && m.nlink() == 1 && m.len() > 0 {
                result
                    .files
                    .insert(path, (Stamp::from(&m), tree.unwrap_or_default()));
            } else {
                result.skipped += 1;
            }
        }
    }
    update(progress, "Grouping by size", root, |p| {
        p.files = result.files.len();
        p.skipped = result.skipped;
    });
    if progress.is_some() && tree.is_none() {
        eprintln!(
            "{}",
            Msg::InventoryComplete {
                files: result.files.len(),
                skipped: result.skipped,
            }
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Entry<'a> {
    path: &'a Path,
    stamp: Stamp,
    tree: usize,
}

impl Entry<'_> {
    fn open(self) -> io::Result<File> {
        let f = apfs::open(self.path)?;
        self.validate(&f)?;
        Ok(f)
    }

    fn validate(self, f: &File) -> io::Result<()> {
        if Stamp::from(&f.metadata()?) != self.stamp {
            return Err(io::Error::other(Changed(self.path.to_owned())));
        }
        Ok(())
    }

    fn hash(self, limit: u64, progress: Updates<'_>) -> io::Result<blake3::Hash> {
        let f = self.open()?;
        let mut hasher = blake3::Hasher::new();
        let mut reader = (&f).take(limit);
        match progress {
            Some(tracker) if limit >= 8 * MIB => {
                // Byte progress is shown only while exactly one worker owns a
                // large file, so the counter always describes that file.
                {
                    let mut p = tracker.lock();
                    p.large += 1;
                    p.show_bytes(None, self.path);
                }
                let copied = (|| {
                    while reader.limit() > 0 {
                        {
                            let mut p = tracker.lock();
                            let bytes = (p.large == 1).then(|| (limit - reader.limit(), limit));
                            p.show_bytes(bytes, self.path);
                        }
                        if io::copy(&mut reader.by_ref().take(8 * MIB), &mut hasher)? == 0 {
                            break;
                        }
                    }
                    Ok::<(), io::Error>(())
                })();
                {
                    let mut p = tracker.lock();
                    p.large -= 1;
                    p.show_bytes(None, self.path);
                }
                copied?;
            }
            _ => {
                io::copy(&mut reader, &mut hasher)?;
            }
        }
        self.validate(&f)?;
        Ok(hasher.finalize())
    }
}

enum Cmp {
    Same,
    Differs,
    // One or both files changed under the comparison. Nothing was learned.
    Stale { left: bool, right: bool },
}

fn stale(policy: Policy, validated: io::Result<()>) -> io::Result<bool> {
    match validated {
        Ok(()) => Ok(false),
        Err(e) if tolerated(policy, &e) => Ok(true),
        Err(e) => Err(e),
    }
}

// Both descriptors are validated even when the byte comparison itself fails:
// a truncated file shows up as a short read and must count as a change.
fn compare(left: Entry<'_>, right: Entry<'_>, policy: Policy) -> io::Result<Cmp> {
    // Open both sides before deciding, so a vanished seed does not hide a
    // vanished target: each side is judged on its own.
    let (a, b) = match (left.open(), right.open()) {
        (Ok(a), Ok(b)) => (a, b),
        (a, b) => {
            let left = stale(policy, a.map(drop))?;
            let right = stale(policy, b.map(drop))?;
            return Ok(Cmp::Stale { left, right });
        }
    };
    let same = match apfs::equal(&a, &b).map(|digest| digest.is_some()) {
        Ok(same) => Ok(same),
        Err(e) if tolerated_read(policy, &e) => Err(e),
        Err(e) => return Err(e),
    };
    let left_stale = stale(policy, left.validate(&a))?;
    let right_stale = stale(policy, right.validate(&b))?;
    if left_stale || right_stale {
        return Ok(Cmp::Stale {
            left: left_stale,
            right: right_stale,
        });
    }
    // A read error with both files unchanged is not explained by the tree.
    Ok(if same? { Cmp::Same } else { Cmp::Differs })
}

#[derive(Default)]
struct Report<'a> {
    shared: usize,
    shared_bytes: HashMap<usize, u64>,
    groups: Vec<Vec<Entry<'a>>>,
    // Inventory files the analysis had to leave out.
    invalid: HashSet<&'a Path>,
    // Targets whose bytes an earlier member of their stream already counts.
    uncounted: HashSet<&'a Path>,
}

fn workers() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    match std::env::var("MAC_APFS_TOOL_THREADS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
    {
        Some(n) if n >= 1 => n.min(MAX_WORKERS),
        _ => cores.min(MAX_WORKERS),
    }
}

// Run `count` independent tasks on up to `threads` workers and return the
// results in task order. On the first error nobody takes new work, workers
// finish the task in hand, and the error of the lowest task index is returned.
// One worker runs inline, which keeps the sequential path the reference.
fn parallel<T: Send>(
    count: usize,
    threads: usize,
    task: impl Fn(usize) -> io::Result<T> + Sync,
) -> io::Result<Vec<T>> {
    let workers = threads.min(count);
    if workers <= 1 {
        return (0..count).map(task).collect();
    }
    // Claiming a task and recording a failure take the same lock, so no task
    // starts once an error is recorded.
    let queue = Mutex::new((0usize, None::<(usize, io::Error)>));
    let parts = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..workers {
            handles.push(scope.spawn(|| {
                let mut done = Vec::new();
                loop {
                    let k = {
                        let mut q = queue.lock().unwrap();
                        if q.1.is_some() || q.0 >= count {
                            break;
                        }
                        q.0 += 1;
                        q.0 - 1
                    };
                    match task(k) {
                        Ok(value) => done.push((k, value)),
                        Err(e) => {
                            let mut q = queue.lock().unwrap();
                            if q.1.as_ref().is_none_or(|(first, _)| k < *first) {
                                q.1 = Some((k, e));
                            }
                        }
                    }
                }
                done
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    if let Some((_, e)) = queue.into_inner().unwrap().1 {
        return Err(e);
    }
    let mut ordered: Vec<Option<T>> = std::iter::repeat_with(|| None).take(count).collect();
    for (k, value) in parts.into_iter().flatten() {
        ordered[k] = Some(value);
    }
    Ok(ordered
        .into_iter()
        .map(|value| value.expect("every task completed"))
        .collect())
}

// One global hashing phase. Each task is an entry and how many bytes to hash.
fn hash_all(
    entries: &[Entry<'_>],
    tasks: &[(usize, u64)],
    phase: &'static str,
    threads: usize,
    policy: Policy,
    progress: Updates<'_>,
) -> io::Result<Vec<Option<blake3::Hash>>> {
    begin(progress, phase, tasks.len());
    let hashes = parallel(tasks.len(), threads, |k| {
        let (index, limit) = tasks[k];
        let entry = entries[index];
        update(progress, phase, entry.path, |p| p.hashes += 1);
        let hash = tolerate(policy, entry.hash(limit, progress));
        resolved(progress);
        hash
    })?;
    emit(progress);
    Ok(hashes)
}

// Group members by hash and keep the groups with at least two files. A member
// with no hash was omitted and is recorded as invalid.
fn bucket(
    members: &[usize],
    hashes: &[Option<blake3::Hash>],
    invalid: &mut [bool],
) -> Vec<Vec<usize>> {
    let mut by_hash = HashMap::<blake3::Hash, Vec<usize>>::new();
    for (&index, hash) in members.iter().zip(hashes) {
        match hash {
            Some(hash) => by_hash.entry(*hash).or_default().push(index),
            None => invalid[index] = true,
        }
    }
    let mut buckets: Vec<_> = by_hash.into_values().filter(|v| v.len() > 1).collect();
    buckets.sort_by_key(|v| v[0]);
    buckets
}

// The seed and targets for one set of equal files in copies mode. The reference
// (tree 0) can seed clones and is never a target. Another stream frees its data
// only when every member moves, so it is taken whole or not at all, and counts
// once: the members after the first are already credited as shared.
fn copies_group(
    entries: &[Entry<'_>],
    streams: &HashMap<usize, &[usize]>,
    usable: &[bool],
    group: &[usize],
    uncounted: &mut HashSet<usize>,
) -> Option<Vec<usize>> {
    let (rep, seed) = group
        .iter()
        .flat_map(|&rep| streams[&rep].iter().map(move |&i| (rep, i)))
        .filter(|&(_, i)| usable[i])
        .min_by_key(|&(rep, i)| {
            let shared = streams[&rep].len() > 1;
            (
                entries[i].tree != 0,
                !shared,
                entries[i].tree,
                entries[i].path,
            )
        })?;
    let mut chosen = vec![seed];
    for other in group.iter().filter(|&&other| other != rep) {
        let members = streams[other];
        if members.iter().all(|&i| usable[i] && entries[i].tree != 0) {
            chosen.extend(members);
            uncounted.extend(&members[1..]);
        }
    }
    (chosen.len() > 1).then_some(chosen)
}

// Four global phases, each fanned out over a worker pool. Whatever depends on
// the order of results is decided sequentially between the phases, so a static
// tree yields the same report for any number of workers.
fn analyze<'a>(
    inventory: &'a Inventory,
    progress: Updates<'_>,
    policy: Policy,
    trees: Trees,
) -> io::Result<Report<'a>> {
    let threads = workers();
    let entries: Vec<Entry<'a>> = inventory
        .files
        .iter()
        .map(|(path, &(stamp, tree))| Entry { path, stamp, tree })
        .collect();
    let mut invalid = vec![false; entries.len()];

    let mut sizes = BTreeMap::<(u64, u64), Vec<usize>>::new();
    for (index, entry) in entries.iter().enumerate() {
        sizes
            .entry((entry.stamp.dev, entry.stamp.size))
            .or_default()
            .push(index);
    }
    let groups: Vec<(u64, Vec<usize>)> = sizes
        .into_iter()
        .filter(|(_, members)| members.len() > 1)
        .map(|((_, size), mut members)| {
            // Charge an existing shared stream to the primary worktree first.
            if members.iter().any(|&i| entries[i].tree != 0) {
                members.sort_by_key(|&i| entries[i].tree);
            }
            (size, members)
        })
        .collect();
    let candidates = groups
        .iter()
        .map(|(_, members)| members.len())
        .sum::<usize>();
    if let Some(tracker) = progress {
        let plain = {
            let mut p = tracker.lock();
            p.candidates = candidates;
            p.pass.is_empty()
        };
        if plain {
            eprintln!("{}", Msg::ComparingStarted { candidates });
        }
    }

    // 1. Checking clones: stream ID of every file in a same-size group.
    begin(progress, "Checking clones", candidates);
    let order: Vec<usize> = groups
        .iter()
        .flat_map(|(_, members)| members.iter().copied())
        .collect();
    let ids = parallel(order.len(), threads, |k| {
        let entry = entries[order[k]];
        update(progress, "Checking clones", entry.path, |p| p.checked += 1);
        let id = tolerate(policy, entry.open().and_then(|f| apfs::stream(&f)));
        resolved(progress);
        id
    })?;
    emit(progress);
    // Collapse equal streams. The first member of a stream is its
    // representative and is the only one that takes part in later phases.
    let mut streams: Vec<(u64, Vec<usize>)> = Vec::new();
    let mut per_size: Vec<(u64, Vec<usize>)> = Vec::new();
    let mut ids = ids.into_iter();
    for (size, members) in &groups {
        let mut by_id = BTreeMap::<u64, usize>::new();
        for &index in members {
            let Some(id) = ids.next().expect("one stream ID per file") else {
                invalid[index] = true;
                continue;
            };
            let stream = *by_id.entry(id).or_insert_with(|| {
                streams.push((*size, Vec::new()));
                streams.len() - 1
            });
            streams[stream].1.push(index);
        }
        if by_id.len() >= 2 {
            per_size.push((
                *size,
                by_id.values().map(|&stream| streams[stream].1[0]).collect(),
            ));
        }
    }

    // 2. Hashing prefixes: 1 KiB of every stream representative.
    let prefix_tasks: Vec<(usize, u64)> = per_size
        .iter()
        .flat_map(|(_, reps)| reps.iter().map(|&i| (i, 1024)))
        .collect();
    let prefixes = hash_all(
        &entries,
        &prefix_tasks,
        "Hashing prefixes",
        threads,
        policy,
        progress,
    )?;
    let mut buckets: Vec<(u64, Vec<usize>)> = Vec::new();
    let mut at = 0;
    for (size, reps) in &per_size {
        let found = bucket(reps, &prefixes[at..at + reps.len()], &mut invalid);
        at += reps.len();
        buckets.extend(found.into_iter().map(|members| (*size, members)));
    }

    // 3. Hashing contents: a file of at most 1 KiB is fully covered by its prefix.
    let (large, mut duplicates): (Vec<_>, Vec<_>) =
        buckets.into_iter().partition(|(size, _)| *size > 1024);
    let content_tasks: Vec<(usize, u64)> = large
        .iter()
        .flat_map(|(size, members)| members.iter().map(|&i| (i, *size)))
        .collect();
    let contents = hash_all(
        &entries,
        &content_tasks,
        "Hashing contents",
        threads,
        policy,
        progress,
    )?;
    at = 0;
    for (size, members) in &large {
        let found = bucket(members, &contents[at..at + members.len()], &mut invalid);
        at += members.len();
        duplicates.extend(found.into_iter().map(|group| (*size, group)));
    }
    duplicates.sort_by_key(|(_, members)| members[0]);

    // 4. Comparing bytes. A stream counts as shared while two of its members
    // are still valid, and only its representative can appear in a group.
    let mut shared = vec![false; entries.len()];
    for (_, members) in &streams {
        if members.iter().filter(|&&i| !invalid[i]).count() >= 2 {
            shared[members[0]] = true;
        }
    }
    let mut uncounted = HashSet::new();
    let mut finals: Vec<Vec<usize>> = Vec::new();
    if trees == Trees::Copies {
        let by_first: HashMap<usize, &[usize]> = streams
            .iter()
            .map(|(_, members)| (members[0], members.as_slice()))
            .collect();
        let members: Vec<usize> = duplicates
            .iter()
            .flat_map(|(_, group)| group.iter().flat_map(|i| by_first[i]).copied())
            .collect();
        let checked = parallel(members.len(), threads, |k| {
            let entry = entries[members[k]];
            tolerate(policy, entry.open().and_then(|f| ordinary(&f)))
        })?;
        let mut usable = vec![false; entries.len()];
        for (&i, ok) in members.iter().zip(checked) {
            usable[i] = ok == Some(true);
            invalid[i] |= ok.is_none();
        }
        for (_, group) in std::mem::take(&mut duplicates) {
            let group = copies_group(&entries, &by_first, &usable, &group, &mut uncounted);
            finals.extend(group);
        }
    }
    for (_, mut group) in duplicates {
        // Prefer an already shared seed. Replacing just one member
        // of a second shared set cannot free that set's data.
        group.sort_by_key(|&i| (!shared[i], entries[i].tree, entries[i].path));
        let mut first = true;
        group.retain(|&i| {
            let keep = first || !shared[i];
            first = false;
            keep
        });
        if group.len() >= 2 {
            finals.push(group);
        }
    }
    let comparisons: Vec<(usize, usize)> = finals
        .iter()
        .flat_map(|group| group[1..].iter().map(|&other| (group[0], other)))
        .collect();
    if let Some(tracker) = progress {
        tracker.lock().groups = finals.len();
    }
    begin(progress, "Comparing bytes", comparisons.len());
    let compared = parallel(comparisons.len(), threads, |k| {
        let (seed, other) = comparisons[k];
        update(progress, "Comparing bytes", entries[other].path, |p| {
            p.comparisons += 1
        });
        let result = compare(entries[seed], entries[other], policy);
        resolved(progress);
        match result? {
            Cmp::Differs => Err(err(Msg::ByteComparisonDisagrees)),
            outcome => Ok(outcome),
        }
    })?;
    emit(progress);

    let mut report = Report::default();
    let mut at = 0;
    for group in &finals {
        let outcomes = &compared[at..at + group.len() - 1];
        at += group.len() - 1;
        let mut inconclusive = false;
        for (&other, outcome) in group[1..].iter().zip(outcomes) {
            if let Cmp::Stale { left, right } = outcome {
                inconclusive = true;
                invalid[group[0]] |= left;
                invalid[other] |= right;
            }
        }
        // An inconclusive comparison withholds the whole group.
        if !inconclusive {
            report
                .groups
                .push(group.iter().map(|&i| entries[i]).collect());
        }
    }
    report.groups.sort_by_key(|g| g[0].path);
    report.uncounted = uncounted.into_iter().map(|i| entries[i].path).collect();
    // Credits come from the streams as they stand at the end: for each stream
    // the valid members minus one, charged to the tree of each later member.
    for (size, members) in &streams {
        for &i in members.iter().filter(|&&i| !invalid[i]).skip(1) {
            if trees == Trees::Copies && entries[i].tree == 0 {
                continue;
            }
            report.shared += 1;
            *report.shared_bytes.entry(entries[i].tree).or_default() += size;
        }
    }
    report.invalid = entries
        .iter()
        .zip(&invalid)
        .filter(|(_, bad)| **bad)
        .map(|(entry, _)| entry.path)
        .collect();
    Ok(report)
}

// A reader that went away, as in a pipe to `head`, must not stop an exchange
// halfway.
fn print(line: std::fmt::Arguments<'_>) {
    let _ = writeln!(io::stdout(), "{line}");
}

fn print_report(inventory: &Inventory, report: &Report<'_>) {
    let mut candidates = 0u64;
    let mut bytes = 0u128;
    for group in &report.groups {
        let n = (group.len() - 1) as u64;
        candidates += n;
        bytes += u128::from(group[0].stamp.size) * u128::from(n);
        print(format_args!("{} bytes per file", group[0].stamp.size));
        for entry in group {
            print(format_args!("  {:?}", entry.path));
        }
    }
    print(format_args!(
        "files={} skipped={} already_shared={} duplicate_groups={} candidates={} candidate_logical_bytes={} omitted={}",
        inventory.files.len() - report.invalid.len(),
        inventory.skipped,
        report.shared,
        report.groups.len(),
        candidates,
        bytes,
        inventory.omitted + report.invalid.len()
    ));
}

pub enum Mode {
    Scan,
    Quiet,
    Watch,
}

pub fn run(root: &Path, mode: Mode) -> io::Result<()> {
    match mode {
        Mode::Watch => return audit(root, true, None),
        Mode::Quiet => return audit(root, false, None),
        Mode::Scan => {}
    }
    let start = Instant::now();
    eprintln!(
        "{}",
        Msg::Scanning {
            root: root.to_owned()
        }
    );
    let state = Tracker::new(Progress {
        phase: "Opening directory",
        path: root.to_owned(),
        ..Progress::default()
    });
    std::thread::scope(|scope| {
        let (stop, receiver) = mpsc::channel::<()>();
        let progress = &state;
        scope.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                receiver.recv_timeout(Duration::from_secs(2))
            {
                let snapshot = progress.lock().clone();
                snapshot.show(start.elapsed());
            }
        });
        let result = audit(root, false, Some(&state));
        drop(stop);
        result
    })
    .inspect_err(|_| {
        let last = state.lock().clone();
        last.show(start.elapsed());
    })?;
    eprintln!(
        "{}",
        Msg::ScanComplete {
            secs: format!("{:.2}", start.elapsed().as_secs_f64())
        }
    );
    Ok(())
}

// Errors the watch loop recovers from on its next pass. A tolerant pass turns
// changes inside the tree into omissions, so these are mostly the root itself
// disappearing or a signal interrupting a call.
fn transient(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<Changed>())
        || matches!(
            e.kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof
        )
}

fn audit(root: &Path, watch: bool, progress: Updates<'_>) -> io::Result<()> {
    let root = root.canonicalize()?;
    let mut previous = None;
    loop {
        let pass = (|| -> io::Result<()> {
            let current = inventory(&root, progress, Policy::Tolerant)?;
            if previous.as_ref() != Some(&current) {
                let report = analyze(&current, progress, Policy::Tolerant, Trees::Standard)?;
                update(progress, "Writing report", &root, |p| {
                    p.groups = report.groups.len();
                    p.done = 0;
                    p.total = 0;
                });
                print_report(&current, &report);
                // Only a complete report stands in for the next pass. After a
                // partial one the same inventory is analyzed again.
                previous = (current.omitted + report.invalid.len() == 0).then_some(current);
            }
            Ok(())
        })();
        if let Err(e) = pass {
            if !watch || !transient(&e) {
                return Err(e);
            }
            eprintln!(
                "{}",
                Msg::TreeChangedRetrying {
                    cause: e.to_string()
                }
            );
        }
        if !watch {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(60));
    }
}

// Mutation is explicitly offline. Advisory locks cannot protect an editor
// which ignores locks and keeps writing to the original inode after a swap.
fn ordinary(file: &File) -> io::Result<bool> {
    let m = file.metadata()?;
    // SAFETY: geteuid has no preconditions.
    Ok(m.uid() == unsafe { libc::geteuid() }
        && m.nlink() == 1
        && m.st_flags() == 0
        && m.mode() & 0o7000 == 0
        && !apfs::has_acl(file)?
        && apfs::safe_attrs(file)?.is_some())
}

fn same_metadata(a: &Metadata, b: &Metadata) -> bool {
    a.uid() == b.uid()
        && a.gid() == b.gid()
        && a.mode() == b.mode()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.dev() == b.dev()
        && b.nlink() == 1
        && a.st_flags() == b.st_flags()
}

const BATCH_SIZE: usize = 1024;
const BATCH_AGE: Duration = Duration::from_secs(5);

pub(crate) struct Exchange<'a> {
    pub(crate) path: PathBuf,
    stage: &'a Path,
    pub(crate) temp: PathBuf,
    // The file recording `path`, when the caller keeps one from the start.
    marker: Option<PathBuf>,
    original: Stamp,
    installed: Stamp,
    // The content both files had before the swap. A write through a mapping can
    // leave every stamp as it was.
    digest: blake3::Hash,
    swapped_at: Instant,
}

fn replace<'a>(
    seed: Entry<'_>,
    victim: Entry<'_>,
    stage: &'a Path,
    number: usize,
) -> io::Result<Option<Exchange<'a>>> {
    let source = seed.open()?;
    let original = victim.open()?;
    if !ordinary(&source)?
        || !ordinary(&original)?
        || apfs::stream(&source)? == apfs::stream(&original)?
    {
        return Ok(None);
    }
    for file in [&source, &original] {
        // The lock on a source used just before can outlive its descriptor for
        // an instant, in a process that was being started.
        let mut tries = 0;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if tries < 4 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(fs::TryLockError::WouldBlock) => return Ok(None),
                Err(fs::TryLockError::Error(e)) => return Err(e),
            }
        }
    }
    let old = original.metadata()?;
    let temp = stage.join(format!("exchange-{number}"));
    apfs::clone_to(&source, &temp)?;
    let candidate = apfs::open(&temp)?;
    // A new file takes the group of its directory, which can differ.
    if candidate.metadata()?.gid() != old.gid() {
        let _ = std::os::unix::fs::fchown(&candidate, None, Some(old.gid()));
    }
    let new = candidate.metadata()?;
    if new.uid() != old.uid() || new.gid() != old.gid() || !ordinary(&candidate)? {
        fs::remove_file(temp)?;
        return Ok(None);
    }
    candidate.set_permissions(old.permissions())?;
    candidate.set_times(
        fs::FileTimes::new()
            .set_modified(old.modified()?)
            .set_accessed(old.accessed()?),
    )?;
    let Some(digest) = apfs::equal(&original, &candidate)? else {
        return Err(err(Msg::CloneChanged));
    };
    let new = candidate.metadata()?;
    if !same_metadata(&old, &new) || apfs::stream(&candidate)? != apfs::stream(&source)? {
        return Err(err(Msg::CloneChanged));
    }
    apfs::barrier(&candidate)?;
    // Record the affected name before exchange. A stopped run never reuses
    // this directory, so an operator can identify either version of the file.
    let marker = stage.join(format!("target-{number}"));
    let mut record = File::create_new(&marker)?;
    record.write_all(victim.path.as_os_str().as_bytes())?;
    apfs::barrier(&record)?;
    // Both numbered names must be findable after a crash too.
    apfs::barrier_dir(stage)?;
    victim.validate(&original)?;
    if Stamp::from(&fs::symlink_metadata(victim.path)?) != victim.stamp {
        return Err(err(Msg::TargetChangedBeforeExchange));
    }
    apfs::swap(&temp, victim.path)?;
    let mut exchange = Exchange::swapped(
        victim.path,
        stage,
        &temp,
        victim.stamp,
        Stamp::from(&new),
        digest,
    );
    exchange.marker = Some(marker);
    // A new attribute, link or mode shows only in the change time, which the
    // swap updated too. The state from before the swap gets the file restored.
    if !ordinary(&original).unwrap_or(false)
        || !original
            .metadata()
            .is_ok_and(|now| same_metadata(&old, &now))
    {
        exchange.original = victim.stamp;
    }
    Ok(Some(exchange))
}

fn identity(stamp: Stamp) -> (u64, u64) {
    (stamp.dev, stamp.ino)
}

impl<'a> Exchange<'a> {
    // Call right after the swap, with the states from before it. From here on
    // the pair must be settled. If a side was written or replaced meanwhile,
    // keeping its old state makes the settlement restore or preserve it.
    pub(crate) fn swapped(
        path: &Path,
        stage: &'a Path,
        temp: &Path,
        original: Stamp,
        installed: Stamp,
        digest: blake3::Hash,
    ) -> Self {
        let now = |path: &Path, before: Stamp| {
            fs::symlink_metadata(path)
                .map(|m| Stamp::from(&m))
                .ok()
                .filter(|after| after.same_but_renamed(&before))
                .unwrap_or(before)
        };
        Self {
            path: path.to_owned(),
            stage,
            temp: temp.to_owned(),
            marker: None,
            original: now(temp, original),
            installed: now(path, installed),
            digest,
            swapped_at: Instant::now(),
        }
    }

    fn stopped(&self, cause: io::Error) -> io::Error {
        stopped_at(cause, &self.path, self.stage)
    }

    fn discard_displaced(&self) -> io::Result<()> {
        fs::remove_file(&self.temp)?;
        self.marker.as_ref().map_or(Ok(()), fs::remove_file)
    }

    // Whether the file at `path` still has the content of the exchange.
    fn unchanged(&self, path: &Path, stamp: Stamp) -> io::Result<bool> {
        let entry = Entry {
            path,
            stamp,
            tree: 0,
        };
        Ok(entry.hash(u64::MAX, None)? == self.digest
            && Stamp::from(&fs::symlink_metadata(path)?) == stamp)
    }

    fn undo(&self) -> io::Result<Stamp> {
        let before = fs::symlink_metadata(&self.path)?;
        if Stamp::from(&before) != self.installed
            || !self.unchanged(&self.path, self.installed)?
            || identity(Stamp::from(&fs::symlink_metadata(&self.temp)?)) != identity(self.original)
        {
            return Err(err(Msg::CannotSettleExchange));
        }
        apfs::swap(&self.temp, &self.path)?;
        let after = fs::symlink_metadata(&self.temp)?;
        let stamp = Stamp::from(&after);
        // APFS updates ctime during a swap. Check the remaining metadata
        // now and compare the bytes after the second writer query.
        if identity(stamp) != identity(self.installed)
            || identity(Stamp::from(&fs::symlink_metadata(&self.path)?)) != identity(self.original)
            || !same_metadata(&before, &after)
            || !ordinary(&apfs::open(&self.temp)?)?
        {
            return Err(err(Msg::CannotSettleExchange));
        }
        Ok(stamp)
    }
}

fn stopped_at(cause: io::Error, path: &Path, stage: &Path) -> io::Error {
    err(Msg::StoppedAt {
        cause: cause.to_string(),
        path: path.to_owned(),
        stage: stage.to_owned(),
    })
}

// Delete the displaced originals that nothing wrote to and nothing can still
// write to, and put the others back. Whatever stays uncertain keeps both files.
pub(crate) fn settle_batch(
    batch: &mut Vec<Exchange<'_>>,
    query: impl Fn() -> io::Result<HashSet<(u64, u64)>>,
    mut completed: impl FnMut(&Path),
) -> io::Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let batch = std::mem::take(batch);
    let query = || query().map_err(|e| e.to_string());
    let unknown = |cause: &String| {
        err(Msg::CannotCheckWriters {
            cause: cause.clone(),
        })
    };
    let mut unsettled = Vec::new();
    let mut undone = Vec::new();
    let held = query();
    // Read the contents only now: no writer is left to change them later.
    let untouched = parallel(batch.len(), workers(), |k| {
        let exchange = &batch[k];
        Ok(held
            .as_ref()
            .is_ok_and(|held| !held.contains(&identity(exchange.original)))
            && exchange
                .unchanged(&exchange.temp, exchange.original)
                .unwrap_or(false))
    })?;
    for (exchange, untouched) in batch.into_iter().zip(untouched) {
        if untouched {
            match exchange.discard_displaced() {
                Ok(()) => completed(&exchange.path),
                Err(e) => unsettled.push((exchange, e)),
            }
        } else {
            match exchange.undo() {
                Ok(stamp) => undone.push((exchange, stamp)),
                Err(e) => unsettled.push((exchange, e)),
            }
        }
    }
    // The clones taken back can have found a writer too. An unknown first
    // answer leaves each restored pair for inspection.
    if !undone.is_empty() {
        let held = held.and_then(|_| query());
        for (exchange, stamp) in undone {
            let result = match &held {
                Err(cause) => Err(unknown(cause)),
                Ok(held) if held.contains(&identity(stamp)) => Err(err(Msg::CannotSettleExchange)),
                Ok(_) => match exchange.unchanged(&exchange.temp, stamp) {
                    Ok(true) => exchange.discard_displaced(),
                    Ok(false) => Err(err(Msg::CannotSettleExchange)),
                    Err(e) => Err(e),
                },
            };
            if let Err(e) = result {
                unsettled.push((exchange, e));
            }
        }
    }
    let mut unsettled = unsettled.into_iter();
    let Some((first, cause)) = unsettled.next() else {
        return Ok(());
    };
    let first = first.stopped(cause);
    let others: Vec<_> = unsettled.map(|(exchange, _)| exchange.stage).collect();
    if others.is_empty() {
        return Err(first);
    }
    let mut stages: Vec<_> = others.iter().map(|stage| format!("{stage:?}")).collect();
    stages.sort_unstable();
    stages.dedup();
    let stages = stages.join(", ");
    Err(err(Msg::MoreUnsettled {
        first: first.to_string(),
        pairs: others.len(),
        stages,
    }))
}

pub(crate) const EXCHANGE: &str = ".mac-apfs-tool-exchange";
pub(crate) const LEGACY_EXCHANGE: &str = ".vdisk-exchange";

pub(crate) fn offline_location(root: &Path, home: Option<&Path>) -> bool {
    root.parent().is_some()
        && !home.is_some_and(|h| h.starts_with(root))
        && !root.components().any(|c| {
            c.as_os_str().as_bytes().eq_ignore_ascii_case(b".git") || reserved(c.as_os_str())
        })
}

fn offline_stage(root: &Path) -> io::Result<PathBuf> {
    if fs::symlink_metadata(root)?.is_symlink() {
        return Err(err(Msg::ExpectedDirectoryNotSymlink));
    }
    let root = root.canonicalize()?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(fs::canonicalize)
        .transpose()?;
    if !offline_location(&root, home.as_deref()) {
        return Err(err(Msg::ChooseInactiveDirectory));
    }
    let stage = root.join(EXCHANGE);
    for pending in [&stage, &root.join(LEGACY_EXCHANGE)] {
        if pending.try_exists()? {
            return Err(err(Msg::InspectPreviousExchange {
                path: pending.to_path_buf(),
            }));
        }
    }
    Ok(stage)
}

pub fn dedup(root: &Path) -> io::Result<()> {
    let stage = offline_stage(root)?;
    let inventory = inventory(&root.canonicalize()?, None, Policy::Strict)?;
    let report = analyze(&inventory, None, Policy::Strict, Trees::Standard)?;
    print_report(&inventory, &report);
    if report.groups.is_empty() {
        return Ok(());
    }
    let replaced = apply(report, &[stage], true, None)?;
    print(format_args!("replaced={replaced}"));
    Ok(())
}

fn apply(
    report: Report<'_>,
    stages: &[PathBuf],
    verbose: bool,
    progress: Updates<'_>,
) -> io::Result<usize> {
    let caught = signals::catch()?;
    let replaced = apply_batches(
        report,
        stages,
        verbose,
        progress,
        (BATCH_SIZE, BATCH_AGE),
        holders::writable_files,
    )?;
    drop(caught);
    // A request during the last settlement also skips what would follow.
    if signals::requested() {
        return Err(err(Msg::StoppedOnRequest));
    }
    Ok(replaced)
}

fn apply_batches(
    report: Report<'_>,
    stages: &[PathBuf],
    verbose: bool,
    progress: Updates<'_>,
    (batch_size, batch_age): (usize, Duration),
    query: impl Fn() -> io::Result<HashSet<(u64, u64)>>,
) -> io::Result<usize> {
    let targets = report.groups.iter().map(|g| g.len() - 1).sum();
    if let Some(tracker) = progress {
        {
            let mut p = tracker.lock();
            p.phase = "Replacing";
            p.hash_bytes = None;
            p.path.clear();
            p.targets = targets;
            p.done = 0;
            p.total = targets;
        }
        tracker.emit();
    }
    let mut created = vec![false; stages.len()];
    let mut batch = Vec::<Exchange<'_>>::new();
    let mut number = 0;
    let mut replaced = 0;
    let mut settle = |batch: &mut Vec<Exchange<'_>>| {
        settle_batch(batch, &query, |path| {
            replaced += 1;
            if let Some(tracker) = progress {
                tracker.lock().replaced = replaced;
            }
            if verbose {
                print(format_args!("shared {path:?}"));
            }
        })
    };
    let result = (|| -> io::Result<()> {
        for group in report.groups {
            for &victim in &group[1..] {
                if signals::requested() {
                    return Err(err(Msg::StoppedOnRequest));
                }
                update(progress, "Replacing", victim.path, |_| {});
                let stage = &stages[victim.tree];
                let exchanged = (|| {
                    if !created[victim.tree] {
                        fs::DirBuilder::new().mode(0o700).create(stage)?;
                        created[victim.tree] = true;
                        apfs::barrier_dir(stage)?;
                        if let Some(parent) = stage.parent() {
                            apfs::barrier_dir(parent)?;
                        }
                    }
                    number += 1;
                    replace(group[0], victim, stage, number)
                })()
                .map_err(|e| stopped_at(e, victim.path, stage))?;
                if let Some(exchange) = exchanged {
                    batch.push(exchange);
                }
                if let Some(tracker) = progress {
                    let mut p = tracker.lock();
                    p.reviewed += 1;
                    p.done = p.reviewed;
                }
                if batch.len() >= batch_size
                    || batch
                        .first()
                        .is_some_and(|first| first.swapped_at.elapsed() >= batch_age)
                {
                    settle(&mut batch)?;
                }
            }
        }
        Ok(())
    })();
    let end = settle(&mut batch);
    let mut result = match (result, end) {
        (Err(first), Err(second)) => Err(err(Msg::ExchangeErrors {
            first: first.to_string(),
            second: second.to_string(),
        })),
        (first, second) => first.and(second),
    };
    for (stage, used) in stages.iter().zip(created) {
        if used
            && let Err(e) = fs::remove_dir(stage)
            && result.is_ok()
        {
            result = Err(stopped_at(e, stage.parent().unwrap_or(stage), stage));
        }
    }
    result?;
    Ok(replaced)
}

#[derive(Default, serde::Serialize)]
pub struct Totals {
    size: u64,
    shared: u64,
    potential: u64,
    files: usize,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pass {
    Scan,
    Prepare,
    Verify,
}

pub struct Scanned {
    pub totals: Vec<Totals>,
    pub replaced: usize,
    pub omitted: usize,
}

pub fn repository(roots: &[PathBuf], pass: Pass, trees: Trees) -> io::Result<Scanned> {
    if std::env::var("MAC_APFS_TOOL_PROGRESS").as_deref() != Ok("1") {
        return repository_pass(roots, pass, None, trees);
    }
    let state = Tracker::new(Progress {
        pass: match pass {
            Pass::Scan => "scan",
            Pass::Prepare => "prepare",
            Pass::Verify => "verify",
        },
        phase: "Opening directory",
        path: roots[0].clone(),
        ..Progress::default()
    });
    let progress = Some(&state);
    emit(progress);
    let result = std::thread::scope(|scope| {
        let (stop, receiver) = mpsc::channel::<()>();
        let timer = &state;
        scope.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                receiver.recv_timeout(Duration::from_millis(500))
            {
                timer.emit();
            }
        });
        let result = repository_pass(roots, pass, progress, trees);
        drop(stop);
        result
    });
    emit(progress);
    result
}

fn repository_pass(
    roots: &[PathBuf],
    pass: Pass,
    progress: Updates<'_>,
    trees: Trees,
) -> io::Result<Scanned> {
    // Only the read-only scan tolerates a changing tree. The passes around a
    // replacement must stop at any change they detect.
    let (policy, offline) = match pass {
        Pass::Scan => (Policy::Tolerant, false),
        Pass::Prepare => (Policy::Strict, true),
        Pass::Verify => (Policy::Strict, false),
    };
    let stages = if offline {
        roots
            .iter()
            .map(|root| offline_stage(root))
            .collect::<io::Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let mut inventory = Inventory::default();
    for (index, root) in roots.iter().enumerate() {
        collect(root, progress, &mut inventory, Some(index), policy, trees)?;
    }
    emit(progress);
    let report = analyze(&inventory, progress, policy, trees)?;
    update(progress, "Summarizing", &roots[0], |p| {
        p.groups = report.groups.len();
        p.done = 0;
        p.total = 0;
    });
    let mut totals: Vec<Totals> = roots.iter().map(|_| Totals::default()).collect();
    for (path, (stamp, index)) in &inventory.files {
        if report.invalid.contains(path.as_path()) {
            continue;
        }
        totals[*index].size += stamp.size;
        totals[*index].files += 1;
    }
    for (&index, &bytes) in &report.shared_bytes {
        totals[index].shared = bytes;
    }
    for group in &report.groups {
        for entry in &group[1..] {
            if !report.uncounted.contains(entry.path) {
                totals[entry.tree].potential += entry.stamp.size;
            }
        }
    }
    let omitted = inventory.omitted + report.invalid.len();
    let replaced = if offline {
        apply(report, &stages, false, progress)?
    } else {
        0
    };
    Ok(Scanned {
        totals,
        replaced,
        omitted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ExchangeFixture(PathBuf);

    impl ExchangeFixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "mac-apfs-exchange-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            let dir = dir.canonicalize().unwrap();
            for name in ["home", "data", "tree"] {
                fs::create_dir(dir.join(name)).unwrap();
            }
            Self(dir)
        }

        fn entry(&self, name: &str) -> PathBuf {
            let path = self.0.join("tree").join(name);
            fs::write(&path, [b'a'; 4096]).unwrap();
            path
        }

        fn stage(&self) -> PathBuf {
            self.0.join("tree").join(EXCHANGE)
        }
    }

    impl Drop for ExchangeFixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn entry(path: &Path) -> Entry<'_> {
        Entry {
            path,
            stamp: Stamp::from(&fs::metadata(path).unwrap()),
            tree: 0,
        }
    }

    #[test]
    fn exchange_holder_child() {
        let Some(path) = std::env::var_os("MAC_APFS_TEST_HOLDER_FILE") else {
            return;
        };
        let mode = std::env::var("MAC_APFS_TEST_HOLDER_MODE").unwrap();
        let mut file = Some(
            fs::OpenOptions::new()
                .read(true)
                .write(mode != "reader")
                .open(path)
                .unwrap(),
        );
        let mapping = if mode == "mapping" {
            use std::os::fd::AsRawFd;
            // SAFETY: the file is 4096 bytes and the mapping starts at offset zero.
            let address = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    file.take().unwrap().as_raw_fd(),
                    0,
                )
            };
            assert_ne!(address, libc::MAP_FAILED);
            Some(address)
        } else {
            None
        };
        println!("holder-ready");
        io::stdout().flush().unwrap();
        let mut command = [0];
        if io::stdin().read_exact(&mut command).is_err() {
            return;
        }
        if mode == "writer" {
            file.as_mut().unwrap().write_all(b"b").unwrap();
        }
        if let Some(address) = mapping {
            // SAFETY: the mapping is still live and writable.
            unsafe {
                address.cast::<u8>().write_volatile(b'b');
                assert_eq!(libc::msync(address, 4096, libc::MS_SYNC), 0);
                assert_eq!(libc::munmap(address, 4096), 0);
            }
        }
    }

    // A process that holds `path` in the given way, and writes on request.
    fn holder(fixture: &ExchangeFixture, path: &Path, mode: &str) -> std::process::Child {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "scan::tests::exchange_holder_child",
                "--nocapture",
            ])
            .env("HOME", fixture.0.join("home"))
            .env("MAC_APFS_TOOL_DATA_DIR", fixture.0.join("data"))
            .env("MAC_APFS_TEST_HOLDER_FILE", path)
            .env("MAC_APFS_TEST_HOLDER_MODE", mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        loop {
            let mut line = String::new();
            assert_ne!(stdout.read_line(&mut line).unwrap(), 0, "holder exited");
            if line.contains("holder-ready") {
                break;
            }
        }
        // Closing the pipe would make the child fail.
        child.stdout = Some(stdout.into_inner());
        child
    }

    fn exchange_with_holder(mode: &str, expected_replaced: usize) {
        let fixture = ExchangeFixture::new();
        let (seed, target) = (fixture.entry("a"), fixture.entry("b"));
        let original = entry(&target).stamp.ino;
        let stage = fixture.stage();
        let mut child = holder(&fixture, &target, mode);
        let calls = Cell::new(0);
        let tracker = Tracker::new(Progress::default());
        let count = apply_batches(
            Report {
                groups: vec![vec![entry(&seed), entry(&target)]],
                ..Report::default()
            },
            std::slice::from_ref(&stage),
            false,
            Some(&tracker),
            (BATCH_SIZE, BATCH_AGE),
            || {
                if calls.get() == 0 {
                    assert_ne!(
                        entry(&target).stamp.ino,
                        original,
                        "the initial swap happened"
                    );
                }
                calls.set(calls.get() + 1);
                holders::inspect([child.id() as libc::pid_t])
            },
        );
        // Keep the holder live across both queries, then have it write
        // through its original descriptor or mapping after settlement.
        child.stdin.take().unwrap().write_all(b"w").unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(count.unwrap(), expected_replaced);
        assert_eq!(calls.get(), 2 - expected_replaced);
        assert_eq!(tracker.lock().reviewed, 1);
        assert_eq!(tracker.lock().replaced, expected_replaced);
        assert!(!stage.exists());
        let bytes = fs::read(&target).unwrap();
        if expected_replaced == 0 {
            assert_eq!(entry(&target).stamp.ino, original);
            assert_eq!(bytes[0], b'b');
            assert_eq!(&bytes[1..], &[b'a'; 4095]);
        } else {
            assert_ne!(entry(&target).stamp.ino, original);
            assert_eq!(bytes, [b'a'; 4096]);
        }
    }

    #[test]
    fn restores_original_held_by_writable_descriptor() {
        exchange_with_holder("writer", 0);
    }

    #[test]
    fn restores_original_held_by_shared_mapping_without_descriptor() {
        exchange_with_holder("mapping", 0);
    }

    #[test]
    fn completes_exchange_with_read_only_descriptor() {
        exchange_with_holder("reader", 1);
    }

    fn settles_in_batches(limits: (usize, Duration), queries: usize) {
        let fixture = ExchangeFixture::new();
        let paths: Vec<_> = (0..6).map(|i| fixture.entry(&i.to_string())).collect();
        let stage = fixture.stage();
        let calls = Cell::new(0);
        let count = apply_batches(
            Report {
                groups: vec![paths.iter().map(|path| entry(path)).collect()],
                ..Report::default()
            },
            std::slice::from_ref(&stage),
            false,
            None,
            limits,
            || {
                calls.set(calls.get() + 1);
                Ok(HashSet::new())
            },
        )
        .unwrap();
        assert_eq!(calls.get(), queries);
        assert_eq!(count, 5);
        assert!(!stage.exists());
    }

    #[test]
    fn settles_multiple_batches_and_removes_stage() {
        settles_in_batches((2, BATCH_AGE), 3);
    }

    #[test]
    fn settles_a_batch_that_is_old_enough_before_it_is_full() {
        settles_in_batches((BATCH_SIZE, Duration::ZERO), 5);
    }

    // The query of a real run has to find the holder among all processes.
    #[test]
    fn a_real_run_restores_a_file_another_process_holds() {
        let fixture = ExchangeFixture::new();
        let (seed, held, free) = (fixture.entry("a"), fixture.entry("b"), fixture.entry("c"));
        let original = entry(&held).stamp.ino;
        let stage = fixture.stage();
        let mut child = holder(&fixture, &held, "writer");
        let count = apply(
            Report {
                groups: vec![vec![entry(&seed), entry(&held), entry(&free)]],
                ..Report::default()
            },
            std::slice::from_ref(&stage),
            false,
            None,
        );
        child.stdin.take().unwrap().write_all(b"w").unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(count.unwrap(), 1);
        assert_eq!(entry(&held).stamp.ino, original);
        assert_eq!(fs::read(&held).unwrap()[0], b'b');
        assert!(!stage.exists());
    }

    struct Mapping(*mut libc::c_void);

    impl Mapping {
        fn new(path: &Path, write: bool) -> Self {
            use std::os::fd::AsRawFd;
            let file = fs::OpenOptions::new().read(true).write(write).open(path);
            let file = file.unwrap();
            let protection = libc::PROT_READ | if write { libc::PROT_WRITE } else { 0 };
            // SAFETY: the file is 4096 bytes and the mapping starts at offset zero.
            let address = unsafe {
                let (map, fd) = (libc::MAP_SHARED, file.as_raw_fd());
                libc::mmap(std::ptr::null_mut(), 4096, protection, map, fd, 0)
            };
            assert_ne!(address, libc::MAP_FAILED);
            Self(address)
        }

        fn write(&self) {
            // SAFETY: only called on a live writable mapping.
            unsafe { self.0.cast::<u8>().write_volatile(b'b') };
        }
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: the mapping is still live.
            unsafe { libc::munmap(self.0, 4096) };
        }
    }

    // While somebody else has the file mapped, a write through a mapping that
    // is gone again does not show in its times.
    #[test]
    fn restores_an_original_written_through_a_mapping_that_is_gone() {
        let fixture = ExchangeFixture::new();
        let (seed, target) = (fixture.entry("a"), fixture.entry("b"));
        let original = entry(&target).stamp.ino;
        let stage = fixture.stage();
        let _reader = Mapping::new(&target, false);
        let writer = Cell::new(Some(Mapping::new(&target, true)));
        let count = apply_batches(
            Report {
                groups: vec![vec![entry(&seed), entry(&target)]],
                ..Report::default()
            },
            std::slice::from_ref(&stage),
            false,
            None,
            (BATCH_SIZE, BATCH_AGE),
            || {
                if let Some(writer) = writer.take() {
                    writer.write();
                }
                Ok(HashSet::new())
            },
        )
        .unwrap();
        assert_eq!(count, 0);
        assert_eq!(entry(&target).stamp.ino, original);
        assert_eq!(fs::read(&target).unwrap()[0], b'b');
        assert!(!stage.exists());
    }

    #[test]
    fn keeps_a_clone_written_through_a_mapping_that_is_gone() {
        let fixture = ExchangeFixture::new();
        let (seed, target) = (fixture.entry("a"), fixture.entry("b"));
        let stage = fixture.stage();
        fs::DirBuilder::new().mode(0o700).create(&stage).unwrap();
        let exchange = replace(entry(&seed), entry(&target), &stage, 1)
            .unwrap()
            .unwrap();
        let original = identity(exchange.original);
        let _reader = Mapping::new(&target, false);
        Mapping::new(&target, true).write();
        settle_batch(
            &mut vec![exchange],
            || Ok(HashSet::from([original])),
            |_| panic!("counted"),
        )
        .unwrap_err();
        assert_eq!(fs::read(&target).unwrap()[0], b'b');
        assert_eq!(identity(entry(&stage.join("exchange-1")).stamp), original);
    }

    #[test]
    fn names_every_stage_with_an_unsettled_pair() {
        let fixture = ExchangeFixture::new();
        let seed = fixture.entry("a");
        let targets = ["b", "c", "d"].map(|name| fixture.entry(name));
        let stages = ["one", "two"].map(|name| fixture.0.join(name));
        for stage in &stages {
            fs::create_dir(stage).unwrap();
        }
        let mut batch: Vec<_> = targets
            .iter()
            .zip([&stages[0], &stages[1], &stages[1]])
            .enumerate()
            .map(|(i, (target, stage))| {
                replace(entry(&seed), entry(target), stage, i)
                    .unwrap()
                    .unwrap()
            })
            .collect();
        let failure = settle_batch(
            &mut batch,
            || Err(io::Error::from_raw_os_error(libc::ENOENT)),
            |_| panic!("counted"),
        )
        .unwrap_err();
        let failure = crate::msg::english(&failure);
        assert!(failure.contains(targets[0].to_str().unwrap()), "{failure}");
        assert!(failure.contains("2 more files"), "{failure}");
        for stage in &stages {
            assert!(failure.contains(stage.to_str().unwrap()), "{failure}");
        }
    }

    #[test]
    fn keeps_both_versions_and_record_when_both_changed() {
        let fixture = ExchangeFixture::new();
        let (seed, target) = (fixture.entry("a"), fixture.entry("b"));
        let stage = fixture.stage();
        fs::DirBuilder::new().mode(0o700).create(&stage).unwrap();
        let exchange = replace(entry(&seed), entry(&target), &stage, 1)
            .unwrap()
            .unwrap();
        fs::write(&exchange.temp, b"edited original").unwrap();
        fs::write(&target, b"edited clone").unwrap();
        let mut batch = vec![exchange];
        let failure =
            settle_batch(&mut batch, || Ok(HashSet::new()), |_| panic!("counted")).unwrap_err();
        let failure = crate::msg::english(&failure);
        assert!(failure.contains(target.to_str().unwrap()), "{failure}");
        assert!(failure.contains(stage.to_str().unwrap()), "{failure}");
        assert_eq!(fs::read(&target).unwrap(), b"edited clone");
        assert_eq!(
            fs::read(stage.join("exchange-1")).unwrap(),
            b"edited original"
        );
        assert_eq!(
            fs::read(stage.join("target-1")).unwrap(),
            target.as_os_str().as_bytes()
        );
    }

    #[test]
    fn keeps_displaced_clone_if_held_after_undo() {
        let fixture = ExchangeFixture::new();
        let (seed, target) = (fixture.entry("a"), fixture.entry("b"));
        let stage = fixture.stage();
        fs::DirBuilder::new().mode(0o700).create(&stage).unwrap();
        let exchange = replace(entry(&seed), entry(&target), &stage, 1)
            .unwrap()
            .unwrap();
        let original = identity(exchange.original);
        let clone = identity(exchange.installed);
        let calls = Cell::new(0);
        let failure = settle_batch(
            &mut vec![exchange],
            || {
                let held = if calls.get() == 0 { original } else { clone };
                calls.set(calls.get() + 1);
                Ok(HashSet::from([held]))
            },
            |_| panic!("counted"),
        )
        .unwrap_err();
        assert!(crate::msg::english(&failure).contains(stage.to_str().unwrap()));
        assert_eq!(calls.get(), 2);
        assert_eq!(identity(entry(&target).stamp), original);
        assert_eq!(identity(entry(&stage.join("exchange-1")).stamp), clone);
        assert!(stage.join("target-1").exists());
    }

    #[test]
    fn retains_the_pair_when_the_writer_query_is_unknown() {
        let fixture = ExchangeFixture::new();
        let (seed, target) = (fixture.entry("a"), fixture.entry("b"));
        let original = identity(entry(&target).stamp);
        let stage = fixture.stage();
        let report = Report {
            groups: vec![vec![entry(&seed), entry(&target)]],
            ..Report::default()
        };
        let calls = Cell::new(0);
        let failure = apply_batches(
            report,
            std::slice::from_ref(&stage),
            false,
            None,
            (1, BATCH_AGE),
            || {
                calls.set(calls.get() + 1);
                Err(io::Error::from_raw_os_error(libc::ENOENT))
            },
        )
        .unwrap_err();
        let failure = crate::msg::english(&failure);
        assert!(failure.contains(stage.to_str().unwrap()), "{failure}");
        assert_eq!(calls.get(), 1);
        assert_ne!(identity(entry(&stage.join("exchange-1")).stamp), original);
        assert_eq!(identity(entry(&target).stamp), original);
        assert!(stage.join("target-1").exists());
    }

    #[test]
    fn only_changes_a_tree_can_explain_are_omittable() {
        let changed = io::Error::other(Changed(PathBuf::from("x")));
        assert!(omittable(&changed));
        // Whatever the process language, it is the scan's "changed" message.
        let message = Msg::FileChangedDuringScan {
            path: PathBuf::from("x"),
        };
        assert_eq!(changed.to_string(), message.to_string());
        assert!(omittable(&io::Error::other(apfs::NotLocalFile(
            PathBuf::from("x")
        ))));
        for kind in [
            io::ErrorKind::NotFound,
            io::ErrorKind::NotADirectory,
            io::ErrorKind::PermissionDenied,
        ] {
            assert!(omittable(&io::Error::from(kind)));
        }
        assert!(omittable(&io::Error::from_raw_os_error(libc::ELOOP)));
        // The OS uses Interrupted too; it is not this tool's "changed" signal.
        assert!(!omittable(&io::Error::from(io::ErrorKind::Interrupted)));
        assert!(!omittable(&io::Error::from_raw_os_error(libc::EIO)));
        assert!(!omittable(&err(Msg::CloneIdsUnavailable)));
        let eof = io::Error::from(io::ErrorKind::UnexpectedEof);
        assert!(!tolerated(Policy::Tolerant, &eof));
        assert!(tolerated_read(Policy::Tolerant, &eof));
        assert!(!tolerated_read(Policy::Strict, &eof));
        assert!(!tolerated(Policy::Strict, &changed));
    }

    #[test]
    fn compare_judges_each_side_when_files_vanish() {
        let dir = std::env::temp_dir().join(format!("mac-apfs-tool-cmp-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // The temp dir sits behind /var -> /private/var; opens refuse symlinks.
        let dir = dir.canonicalize().unwrap();
        let (seed, other) = (dir.join("seed"), dir.join("other"));
        for path in [&seed, &other] {
            fs::write(path, b"same bytes").unwrap();
        }
        let entry = |path: &Path| Stamp::from(&fs::metadata(path).unwrap());
        let (a, b) = (entry(&seed), entry(&other));
        let left = Entry {
            path: &seed,
            stamp: a,
            tree: 0,
        };
        let right = Entry {
            path: &other,
            stamp: b,
            tree: 1,
        };
        assert!(matches!(
            compare(left, right, Policy::Tolerant),
            Ok(Cmp::Same)
        ));
        fs::remove_file(&seed).unwrap();
        fs::remove_file(&other).unwrap();
        assert!(matches!(
            compare(left, right, Policy::Tolerant),
            Ok(Cmp::Stale {
                left: true,
                right: true
            })
        ));
        assert!(compare(left, right, Policy::Strict).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn byte_counter_carries_its_owner_and_path_falls_back_after() {
        let mut p = Progress::default();
        let (a, b) = (Path::new("/large/a"), Path::new("/small/b"));
        p.show_bytes(Some((1, 9)), a);
        assert_eq!((p.path.as_path(), p.hash_bytes), (a, Some((1, 9))));
        // Another worker starts a file while the counter is shown.
        p.latest = b.to_owned();
        assert_eq!(p.path, a);
        p.show_bytes(None, a);
        assert_eq!((p.path.as_path(), p.hash_bytes), (b, None));
    }

    #[test]
    fn parallel_keeps_task_order_and_stops_at_the_first_error() {
        for threads in [1, 4, 8] {
            let ordered = parallel(200, threads, |k| Ok(k * 2)).unwrap();
            assert_eq!(ordered, (0..200).map(|k| k * 2).collect::<Vec<_>>());
        }
        for threads in [1, 8] {
            let started = AtomicUsize::new(0);
            let failed = parallel(2000, threads, |k| {
                started.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(1));
                if k == 5 || k == 7 {
                    Err(io::Error::other(format!("task {k}")))
                } else {
                    Ok(k)
                }
            })
            .unwrap_err();
            assert_eq!(failed.to_string(), "task 5");
            assert!(started.load(Ordering::Relaxed) < 200);
        }
    }
}
