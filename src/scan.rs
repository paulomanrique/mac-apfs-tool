use crate::apfs;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::os::macos::fs::MetadataExt as MacMetadataExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;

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
}

fn display_path<S: serde::Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

type Updates<'a> = Option<&'a Mutex<Progress>>;

// Keep filesystem calls and terminal output outside the lock. A separate
// reporter can still identify the current path when a read stalls.
fn update(
    progress: Updates<'_>,
    phase: &'static str,
    path: &Path,
    count: impl FnOnce(&mut Progress),
) {
    if let Some(state) = progress {
        let mut p = state.lock().unwrap();
        p.phase = phase;
        p.hash_bytes = None;
        path.clone_into(&mut p.path);
        count(&mut p);
    }
}

// Progress is optional. Losing the UI must not interrupt an offline exchange.
fn emit(progress: Updates<'_>) {
    if let Some(state) = progress {
        let p = state.lock().unwrap();
        if !p.pass.is_empty() {
            let _ = writeln!(
                io::stderr(),
                "mac-apfs-tool-progress {}",
                serde_json::to_string(&*p).unwrap()
            );
        }
    }
}

impl Progress {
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(m: &Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            changed: (m.ctime(), m.ctime_nsec()),
            modified: (m.mtime(), m.mtime_nsec()),
        }
    }
}

#[derive(Default, PartialEq, Eq)]
struct Inventory {
    files: BTreeMap<PathBuf, (Stamp, usize)>,
    skipped: usize,
}

fn inventory(root: &Path, progress: Updates<'_>) -> io::Result<Inventory> {
    let mut result = Inventory::default();
    collect(root, progress, &mut result, None)?;
    Ok(result)
}

// Preserve recovery data from both the original and the standalone tool.
fn reserved(name: &std::ffi::OsStr) -> bool {
    let name = name.as_bytes();
    [b".mac-apfs-tool-".as_slice(), b".vdisk-"]
        .iter()
        .any(|prefix| {
            name.get(..prefix.len())
                .is_some_and(|part| part.eq_ignore_ascii_case(prefix))
        })
}

fn collect(
    root: &Path,
    progress: Updates<'_>,
    result: &mut Inventory,
    tree: Option<usize>,
) -> io::Result<()> {
    let dev = root.metadata()?.dev();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        update(progress, "Reading directory", &dir, |p| p.dirs += 1);
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            update(progress, "Reading metadata", &path, |p| {
                p.files = result.files.len();
                p.skipped = result.skipped;
            });
            let m = entry.metadata()?;
            if reserved(&entry.file_name())
                || entry.file_name().as_bytes().eq_ignore_ascii_case(b".git")
                || m.dev() != dev
                || apfs::dataless(&m)
            {
                result.skipped += 1;
            } else if m.is_dir() {
                // A nested Git checkout belongs to its own inventory, even when
                // Git registers it as another worktree of this repository.
                if tree.is_some() && path.join(".git").try_exists()? {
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
            "Inventory complete  files={} skipped={}  Grouping by size",
            result.files.len(),
            result.skipped
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Entry<'a> {
    path: &'a Path,
    stamp: Stamp,
    shared: bool,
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
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                format!("file changed during scan: {:?}", self.path),
            ));
        }
        Ok(())
    }

    fn hash(self, limit: u64, progress: Updates<'_>) -> io::Result<blake3::Hash> {
        let f = self.open()?;
        let mut hasher = blake3::Hasher::new();
        let mut reader = (&f).take(limit);
        if let Some(state) = progress
            && limit >= 8 * MIB
        {
            while reader.limit() > 0 {
                state.lock().unwrap().hash_bytes = Some((limit - reader.limit(), limit));
                if io::copy(&mut reader.by_ref().take(8 * MIB), &mut hasher)? == 0 {
                    break;
                }
            }
        } else {
            io::copy(&mut reader, &mut hasher)?;
        }
        self.validate(&f)?;
        Ok(hasher.finalize())
    }

    fn matches(self, other: Self) -> io::Result<bool> {
        let left = self.open()?;
        let right = other.open()?;
        let same = apfs::equal(&left, &right)?;
        self.validate(&left)?;
        other.validate(&right)?;
        Ok(same)
    }
}

#[derive(Default)]
struct Report<'a> {
    shared: usize,
    shared_bytes: HashMap<usize, u64>,
    groups: Vec<Vec<Entry<'a>>>,
}

fn hashed<'a>(
    files: Vec<Entry<'a>>,
    limit: u64,
    progress: Updates<'_>,
) -> io::Result<Vec<Vec<Entry<'a>>>> {
    let mut hashes = HashMap::<_, Vec<_>>::new();
    let phase = if limit == 1024 {
        "Hashing prefixes"
    } else {
        "Hashing contents"
    };
    for file in files {
        update(progress, phase, file.path, |p| p.hashes += 1);
        hashes
            .entry(file.hash(limit, progress)?)
            .or_default()
            .push(file);
    }
    Ok(hashes.into_values().filter(|v| v.len() > 1).collect())
}

fn analyze<'a>(inventory: &'a Inventory, progress: Updates<'_>) -> io::Result<Report<'a>> {
    let mut sizes = HashMap::<_, Vec<_>>::new();
    for (path, &(stamp, tree)) in &inventory.files {
        sizes
            .entry((stamp.dev, stamp.size))
            .or_default()
            .push(Entry {
                path,
                stamp,
                shared: false,
                tree,
            });
    }
    if let Some(state) = progress {
        let candidates = sizes
            .values()
            .filter(|v| v.len() > 1)
            .map(Vec::len)
            .sum::<usize>();
        let mut p = state.lock().unwrap();
        p.candidates = candidates;
        if p.pass.is_empty() {
            eprintln!("Checking APFS clones and comparing contents  same_size_files={candidates}");
        } else {
            p.phase = "Checking clones";
            drop(p);
            emit(progress);
        }
    }
    let mut report = Report::default();
    for ((_, size), mut files) in sizes.into_iter().filter(|(_, v)| v.len() > 1) {
        // Charge an existing shared stream to the primary worktree first.
        if files.iter().any(|entry| entry.tree != 0) {
            files.sort_by_key(|entry| entry.tree);
        }
        let mut streams = BTreeMap::<u64, Entry>::new();
        for entry in files {
            update(progress, "Checking clones", entry.path, |p| {
                p.checked += 1;
                p.groups = report.groups.len();
            });
            let id = apfs::stream(&entry.open()?)?;
            if let Some(existing) = streams.get_mut(&id) {
                existing.shared = true;
                report.shared += 1;
                *report.shared_bytes.entry(entry.tree).or_default() += size;
            } else {
                streams.insert(id, entry);
            }
        }
        if streams.len() < 2 {
            continue;
        }
        for bucket in hashed(streams.into_values().collect(), 1024, progress)? {
            let candidates = if size <= 1024 {
                vec![bucket]
            } else {
                hashed(bucket, size, progress)?
            };
            for mut group in candidates {
                // Prefer an already shared seed. Replacing just one member
                // of a second shared set cannot free that set's data.
                group.sort_by_key(|e| (!e.shared, e.tree, e.path));
                let mut first = true;
                group.retain(|e| {
                    let keep = first || !e.shared;
                    first = false;
                    keep
                });
                if group.len() < 2 {
                    continue;
                }
                for other in &group[1..] {
                    update(progress, "Comparing bytes", other.path, |p| {
                        p.comparisons += 1;
                        p.groups = report.groups.len();
                    });
                    if !group[0].matches(*other)? {
                        return Err(io::Error::other("byte comparison disagrees with hash"));
                    }
                }
                report.groups.push(group);
            }
        }
    }
    report.groups.sort_by_key(|g| g[0].path);
    Ok(report)
}

fn print_report(inventory: &Inventory, report: &Report<'_>) {
    let mut candidates = 0u64;
    let mut bytes = 0u128;
    for group in &report.groups {
        let n = (group.len() - 1) as u64;
        candidates += n;
        bytes += u128::from(group[0].stamp.size) * u128::from(n);
        println!("{} bytes per file", group[0].stamp.size);
        for entry in group {
            println!("  {:?}", entry.path);
        }
    }
    println!(
        "files={} skipped={} already_shared={} duplicate_groups={} candidates={} candidate_logical_bytes={}",
        inventory.files.len(),
        inventory.skipped,
        report.shared,
        report.groups.len(),
        candidates,
        bytes
    );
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
    eprintln!("Scanning {root:?} (read-only)");
    let state = Mutex::new(Progress {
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
                let snapshot = progress.lock().unwrap().clone();
                snapshot.show(start.elapsed());
            }
        });
        let result = audit(root, false, Some(&state));
        drop(stop);
        result
    })
    .inspect_err(|_| {
        let last = state.lock().unwrap().clone();
        last.show(start.elapsed());
    })?;
    eprintln!("Scan complete in {:.2}s", start.elapsed().as_secs_f64());
    Ok(())
}

fn audit(root: &Path, watch: bool, progress: Updates<'_>) -> io::Result<()> {
    let root = root.canonicalize()?;
    let mut previous = None;
    loop {
        let pass = (|| -> io::Result<()> {
            let current = inventory(&root, progress)?;
            if previous.as_ref() != Some(&current) {
                let report = analyze(&current, progress)?;
                update(progress, "Writing report", &root, |p| {
                    p.groups = report.groups.len()
                });
                print_report(&current, &report);
                previous = Some(current);
            }
            Ok(())
        })();
        if let Err(e) = pass {
            if !watch
                || !matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted
                        | io::ErrorKind::NotFound
                        | io::ErrorKind::UnexpectedEof
                )
            {
                return Err(e);
            }
            eprintln!("Tree changed during scan, retrying next interval ({e})");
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

fn replace(seed: Entry<'_>, victim: Entry<'_>, stage: &Path) -> io::Result<bool> {
    let source = seed.open()?;
    let original = victim.open()?;
    if !ordinary(&source)?
        || !ordinary(&original)?
        || apfs::stream(&source)? == apfs::stream(&original)?
    {
        return Ok(false);
    }
    for file in [&source, &original] {
        match file.try_lock() {
            Ok(()) => (),
            Err(fs::TryLockError::WouldBlock) => return Ok(false),
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    let old = original.metadata()?;
    let temp = stage.join("exchange");
    apfs::clone_to(&source, &temp)?;
    let candidate = apfs::open(&temp)?;
    let new = candidate.metadata()?;
    if new.uid() != old.uid()
        || new.gid() != old.gid()
        || !ordinary(&candidate)?
        || apfs::safe_attrs(&candidate)? != apfs::safe_attrs(&original)?
    {
        fs::remove_file(temp)?;
        return Ok(false);
    }
    candidate.set_permissions(old.permissions())?;
    candidate.set_times(
        fs::FileTimes::new()
            .set_modified(old.modified()?)
            .set_accessed(old.accessed()?),
    )?;
    if !same_metadata(&old, &candidate.metadata()?)
        || !apfs::equal(&original, &candidate)?
        || apfs::stream(&candidate)? != apfs::stream(&source)?
    {
        return Err(io::Error::other("clone content or metadata changed"));
    }
    candidate.sync_all()?;
    // Record the affected name before exchange. A stopped run never reuses
    // this directory, so an operator can identify either version of the file.
    let marker = stage.join("target");
    let mut record = File::create_new(&marker)?;
    record.write_all(victim.path.as_os_str().as_bytes())?;
    record.sync_all()?;
    victim.validate(&original)?;
    if Stamp::from(&fs::symlink_metadata(victim.path)?) != victim.stamp {
        return Err(io::Error::other("target changed before exchange"));
    }
    apfs::swap(&temp, victim.path)?;
    // A competing rename could have displaced a different object. Preserve
    // both names on ANY uncertainty after the atomic exchange.
    let displaced = fs::symlink_metadata(&temp)?;
    let installed = fs::symlink_metadata(victim.path)?;
    if displaced.ino() != old.ino()
        || installed.ino() != new.ino()
        || !same_metadata(&old, &displaced)
        || !same_metadata(&old, &installed)
        || !apfs::equal(&apfs::open(&temp)?, &apfs::open(victim.path)?)?
    {
        return Err(io::Error::other("post-exchange verification failed"));
    }
    if !ordinary(&original)?
        || apfs::safe_attrs(&original)? != apfs::safe_attrs(&candidate)?
        || Stamp::from(&fs::symlink_metadata(&temp)?) != Stamp::from(&displaced)
        || Stamp::from(&fs::symlink_metadata(victim.path)?) != Stamp::from(&installed)
    {
        return Err(io::Error::other(
            "files changed during post-exchange verification",
        ));
    }
    fs::remove_file(temp)?;
    fs::remove_file(marker)?;
    Ok(true)
}

fn offline_stage(root: &Path) -> io::Result<PathBuf> {
    if fs::symlink_metadata(root)?.is_symlink() {
        return Err(io::Error::other("expected a directory, not a symlink"));
    }
    let root = root.canonicalize()?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(fs::canonicalize)
        .transpose()?;
    if root.parent().is_none()
        || home.is_some_and(|h| h.starts_with(&root))
        || root.components().any(|c| {
            c.as_os_str().as_bytes().eq_ignore_ascii_case(b".git") || reserved(c.as_os_str())
        })
    {
        return Err(io::Error::other(
            "choose a specific inactive data directory",
        ));
    }
    let stage = root.join(".mac-apfs-tool-exchange");
    for pending in [&stage, &root.join(".vdisk-exchange")] {
        if pending.try_exists()? {
            return Err(io::Error::other(format!(
                "inspect previous exchange at {pending:?} before continuing"
            )));
        }
    }
    Ok(stage)
}

pub fn dedup(root: &Path) -> io::Result<()> {
    let stage = offline_stage(root)?;
    let inventory = inventory(&root.canonicalize()?, None)?;
    let report = analyze(&inventory, None)?;
    print_report(&inventory, &report);
    if report.groups.is_empty() {
        return Ok(());
    }
    let replaced = apply(report, &[stage], true, None)?;
    println!("replaced={replaced}");
    Ok(())
}

fn apply(
    report: Report<'_>,
    stages: &[PathBuf],
    verbose: bool,
    progress: Updates<'_>,
) -> io::Result<usize> {
    if let Some(state) = progress {
        let mut p = state.lock().unwrap();
        p.phase = "Replacing";
        p.hash_bytes = None;
        p.path.clear();
        p.targets = report.groups.iter().map(|g| g.len() - 1).sum();
        drop(p);
        emit(progress);
    }
    let mut created = vec![false; stages.len()];
    let mut replaced = 0;
    for group in report.groups {
        for &victim in &group[1..] {
            update(progress, "Replacing", victim.path, |_| {});
            let stage = &stages[victim.tree];
            if !created[victim.tree] {
                fs::DirBuilder::new().mode(0o700).create(stage)?;
                created[victim.tree] = true;
            }
            let changed = replace(group[0], victim, stage).map_err(|e| {
                io::Error::other(format!(
                    "{e}. Stopped at {:?}. Inspect both the target and {stage:?} before continuing.",
                    victim.path
                ))
            })?;
            if changed {
                replaced += 1;
                if verbose {
                    println!("shared {:?}", victim.path);
                }
            }
            if let Some(state) = progress {
                let mut p = state.lock().unwrap();
                p.reviewed += 1;
                p.replaced = replaced;
            }
        }
    }
    for (stage, used) in stages.iter().zip(created) {
        if used {
            fs::remove_dir(stage)?;
        }
    }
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

pub fn repository(roots: &[PathBuf], pass: Pass) -> io::Result<(Vec<Totals>, usize)> {
    let offline = pass == Pass::Prepare;
    if std::env::var("MAC_APFS_TOOL_PROGRESS").as_deref() != Ok("1") {
        return repository_pass(roots, offline, None);
    }
    let state = Mutex::new(Progress {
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
        scope.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                receiver.recv_timeout(Duration::from_millis(500))
            {
                emit(progress);
            }
        });
        let result = repository_pass(roots, offline, progress);
        drop(stop);
        result
    });
    emit(progress);
    result
}

fn repository_pass(
    roots: &[PathBuf],
    offline: bool,
    progress: Updates<'_>,
) -> io::Result<(Vec<Totals>, usize)> {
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
        collect(root, progress, &mut inventory, Some(index))?;
    }
    emit(progress);
    let report = analyze(&inventory, progress)?;
    update(progress, "Summarizing", &roots[0], |p| {
        p.groups = report.groups.len()
    });
    let mut totals: Vec<Totals> = roots.iter().map(|_| Totals::default()).collect();
    for (stamp, index) in inventory.files.values() {
        totals[*index].size += stamp.size;
        totals[*index].files += 1;
    }
    for (&index, &bytes) in &report.shared_bytes {
        totals[index].shared = bytes;
    }
    for group in &report.groups {
        for entry in &group[1..] {
            totals[entry.tree].potential += entry.stamp.size;
        }
    }
    let replaced = if offline {
        apply(report, &stages, false, progress)?
    } else {
        0
    };
    Ok((totals, replaced))
}
