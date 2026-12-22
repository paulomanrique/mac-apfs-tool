//! Discovery and offline consolidation for project copies outside Git.
use crate::apfs;
use crate::msg::{Msg, err};
use crate::scan::{self, Pass, Trees};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirEntry, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MIN_ENTRIES: usize = 8;

struct Candidate<T = ()> {
    path: PathBuf,
    names: HashSet<OsString>,
    details: T,
}

#[derive(Serialize)]
struct Group {
    roots: Vec<PathBuf>,
}

#[derive(Serialize)]
struct Discovery<G> {
    groups: Vec<G>,
    skipped: usize,
}

#[derive(Clone, Copy)]
enum Search {
    Copies,
    Dependencies,
}

impl Search {
    fn max_depth(self) -> usize {
        match self {
            Self::Copies => 5,
            Self::Dependencies => 8,
        }
    }

    fn excludes(self, name: &OsStr) -> bool {
        match self {
            Self::Copies => name.as_bytes().starts_with(b".") || name == "node_modules",
            Self::Dependencies => vcs_store(name) || name == ".Trash",
        }
    }
}

enum Visit {
    Descend,
    Stop,
    Skip,
}

fn vcs_store(name: &OsStr) -> bool {
    name.as_bytes().eq_ignore_ascii_case(b".git") || scan::other_vcs_store(name)
}

fn directory(path: &Path) -> io::Result<(PathBuf, Metadata)> {
    let dir = path.canonicalize()?;
    let meta = dir.metadata()?;
    if !meta.is_dir() {
        return Err(err(Msg::NotADirectory { path: dir }));
    }
    Ok((dir, meta))
}

struct Walk {
    search: Search,
    dev: u64,
    home: Option<PathBuf>,
    skipped: usize,
}

impl Walk {
    fn new(search: Search, meta: &Metadata) -> Self {
        Self {
            search,
            dev: meta.dev(),
            home: std::env::var_os("HOME").and_then(|home| fs::canonicalize(home).ok()),
            skipped: 0,
        }
    }

    fn visit(
        &mut self,
        dir: &Path,
        meta: &Metadata,
        depth: usize,
        inspect: &mut impl FnMut(&Path, &Metadata, usize, &[DirEntry]) -> io::Result<Visit>,
    ) -> io::Result<()> {
        let listing = fs::read_dir(dir).and_then(|entries| entries.collect::<io::Result<Vec<_>>>());
        let result = listing.and_then(|entries| {
            if entries
                .iter()
                .any(|entry| entry.file_name() == "CACHEDIR.TAG")
            {
                return Ok(());
            }
            match inspect(dir, meta, depth, &entries)? {
                Visit::Descend if depth < self.search.max_depth() => {
                    self.descend(dir, depth, entries, inspect)?;
                }
                Visit::Skip => self.skipped += 1,
                _ => (),
            }
            Ok(())
        });
        match result {
            Err(_) if depth > 0 => {
                self.skipped += 1;
                Ok(())
            }
            result => result,
        }
    }

    fn descend(
        &mut self,
        dir: &Path,
        depth: usize,
        entries: Vec<DirEntry>,
        inspect: &mut impl FnMut(&Path, &Metadata, usize, &[DirEntry]) -> io::Result<Visit>,
    ) -> io::Result<()> {
        for entry in entries {
            let name = entry.file_name();
            let path = entry.path();
            if self.search.excludes(&name)
                || scan::reserved(&name)
                || (name == "Library" && self.home.as_deref() == Some(dir))
                || path.extension().is_some_and(|ext| {
                    [b"app".as_slice(), b"framework", b"bundle", b"photoslibrary"]
                        .iter()
                        .any(|suffix| ext.as_bytes().eq_ignore_ascii_case(suffix))
                })
            {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => (),
                Ok(_) => continue,
                Err(_) => {
                    self.skipped += 1;
                    continue;
                }
            }
            // DirEntry metadata does not follow symlinks.
            match entry.metadata() {
                Ok(m) if m.is_dir() && m.dev() == self.dev && !apfs::dataless(&m) => {
                    self.visit(&path, &m, depth + 1, inspect)?;
                }
                Ok(_) => (),
                Err(_) => self.skipped += 1,
            }
        }
        Ok(())
    }
}

fn component(parents: &mut [usize], mut index: usize) -> usize {
    while index != parents[index] {
        parents[index] = parents[parents[index]];
        index = parents[index];
    }
    index
}

fn name_index<T>(candidates: &[Candidate<T>]) -> HashMap<&OsStr, Vec<usize>> {
    let mut index: HashMap<&OsStr, Vec<usize>> = HashMap::new();
    for (i, candidate) in candidates.iter().enumerate() {
        for name in &candidate.names {
            index.entry(name).or_default().push(i);
        }
    }
    index
}

fn components<T>(candidates: &[Candidate<T>], threshold_fifths: usize) -> Vec<Vec<&Candidate<T>>> {
    let index = name_index(candidates);
    let mut parents: Vec<_> = (0..candidates.len()).collect();
    let mut sizes = vec![1; candidates.len()];
    let mut peers = HashSet::new();
    for (i, candidate) in candidates.iter().enumerate() {
        // Generate each pair once, even when it shares several rare names.
        peers.clear();
        for name in &candidate.names {
            peers.extend(
                index[name.as_os_str()]
                    .iter()
                    .copied()
                    .take_while(|&j| j < i),
            );
        }
        for &j in &peers {
            let peer = &candidates[j];
            if candidate.path.starts_with(&peer.path) || peer.path.starts_with(&candidate.path) {
                continue;
            }
            let left = component(&mut parents, i);
            let right = component(&mut parents, j);
            if left == right {
                continue;
            }
            let intersection = candidate.names.intersection(&peer.names).count();
            let union = candidate.names.len() + peer.names.len() - intersection;
            if 5 * intersection >= threshold_fifths * union {
                let (small, large) = if sizes[left] <= sizes[right] {
                    (left, right)
                } else {
                    (right, left)
                };
                parents[small] = large;
                sizes[large] += sizes[small];
            }
        }
    }

    let mut groups: HashMap<_, Vec<_>> = HashMap::new();
    for (i, candidate) in candidates.iter().enumerate() {
        groups
            .entry(component(&mut parents, i))
            .or_default()
            .push(candidate);
    }
    groups
        .into_values()
        .filter(|group| group.len() >= 2)
        .collect()
}

fn has_grouped_ancestor(path: &Path, grouped: &HashSet<&Path>) -> bool {
    path.ancestors()
        .skip(1)
        .any(|parent| grouped.contains(parent))
}

fn root_order(path: &Path) -> (usize, &[u8]) {
    (path.components().count(), path.as_os_str().as_bytes())
}

fn boilerplate(name: &OsStr) -> bool {
    let bytes = name.as_bytes();
    let stem = bytes
        .split(|&byte| byte == b'.' || byte == b'-')
        .next()
        .unwrap_or(bytes);
    [
        b"readme".as_slice(),
        b"license",
        b"licence",
        b"copying",
        b"changelog",
    ]
    .iter()
    .any(|word| stem.eq_ignore_ascii_case(word))
        || [
            "src",
            "tests",
            "docs",
            "examples",
            "Makefile",
            "Cargo.toml",
            "Cargo.lock",
            ".cargo-ok",
            ".cargo_vcs_info.json",
            "package.json",
            "package-lock.json",
        ]
        .iter()
        .any(|word| bytes.eq_ignore_ascii_case(word.as_bytes()))
}

// Whether two sorted sets share at least `least` items and the given part of
// their union. Stops at the first difference too many.
fn similar(a: &[usize], b: &[usize], least: usize, (part, whole): (usize, usize)) -> bool {
    let total = a.len() + b.len();
    let needed = (part * total).div_ceil(whole + part).max(least);
    let Some(mut spare) = total.checked_sub(2 * needed) else {
        return false;
    };
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let order = a[i].cmp(&b[j]);
        i += usize::from(order.is_le());
        j += usize::from(order.is_ge());
        if order.is_ne() {
            if spare == 0 {
                return false;
            }
            spare -= 1;
        }
    }
    a.len() - i + b.len() - j <= spare
}

fn copy_groups(candidates: &[Candidate]) -> Vec<Group> {
    // A name found in many folders says little about any of them, and would
    // pair them all.
    const MAX_FREQUENCY: usize = 32;
    // More copies than that of one project still agree on most of all their
    // names.
    const LEAST: usize = 5;
    const PART: (usize, usize) = (3, 4);
    // Folders that all draw on the same few names would otherwise be compared
    // each with every other.
    const MAX_PEERS: usize = 2000;

    let index = name_index(candidates);
    // Number the names from the rarest to the most common.
    let mut order: Vec<_> = index.keys().copied().collect();
    order.sort_unstable_by_key(|&name| (index[name].len(), name));
    let ids: HashMap<_, _> = order
        .iter()
        .enumerate()
        .map(|(i, &name)| (name, i))
        .collect();
    let rare = order.partition_point(|&name| index[name].len() <= MAX_FREQUENCY);
    let names: Vec<Vec<usize>> = candidates
        .iter()
        .map(|candidate| {
            let names = candidate.names.iter().map(OsString::as_os_str);
            let mut names: Vec<_> = names
                .filter(|name| !boilerplate(name))
                .map(|name| ids[name])
                .collect();
            names.sort_unstable();
            names
        })
        .collect();
    let signature = |i: usize| &names[i][..names[i].partition_point(|&name| name < rare)];
    // Two sets that share that part of their union also share one of the
    // rarest names of each, so looking those up finds every such pair.
    let prefix = |i: usize| {
        let len = names[i].len();
        let (part, whole) = PART;
        let size = if len < LEAST {
            0
        } else {
            len - (part * len).div_ceil(whole) + 1
        };
        &names[i][..size]
    };
    let mut prefixed = vec![Vec::new(); order.len()];
    for i in 0..candidates.len() {
        for &name in prefix(i) {
            prefixed[name].push(i);
        }
    }
    let mut grouped = HashSet::new();
    let mut grouped_ancestors = HashSet::new();
    let mut groups = Vec::new();
    let mut peers = Vec::new();
    let unavailable = |path, grouped: &HashSet<&Path>, ancestors: &HashSet<&Path>| {
        grouped.contains(path) || ancestors.contains(path) || has_grouped_ancestor(path, grouped)
    };
    for (i, candidate) in candidates.iter().enumerate() {
        let path = candidate.path.as_path();
        if unavailable(path, &grouped, &grouped_ancestors) {
            continue;
        }
        peers.clear();
        for &name in prefix(i) {
            let found = &prefixed[name];
            let next = found.partition_point(|&j| j <= i);
            let room = MAX_PEERS.saturating_sub(peers.len());
            peers.extend(found[next..].iter().take(room));
        }
        for &name in signature(i) {
            let found = &index[order[name]];
            peers.extend(found.iter().copied().rev().take_while(|&j| j > i));
        }
        peers.sort_unstable();
        peers.dedup();

        let mut members = HashSet::from([path]);
        let mut roots = vec![path.to_owned()];
        for &j in &peers {
            if !similar(signature(i), signature(j), 2, (3, 5))
                && !similar(&names[i], &names[j], LEAST, PART)
            {
                continue;
            }
            let other = candidates[j].path.as_path();
            if !unavailable(other, &grouped, &grouped_ancestors)
                && !has_grouped_ancestor(other, &members)
            {
                members.insert(other);
                roots.push(other.to_owned());
            }
        }
        if roots.len() >= 2 {
            for member in members {
                grouped.insert(member);
                grouped_ancestors.extend(member.ancestors().skip(1));
            }
            groups.push(Group { roots });
        }
    }
    groups
}

fn find(dir: &Path) -> io::Result<Discovery<Group>> {
    let (dir, meta) = directory(dir)?;
    let mut walk = Walk::new(Search::Copies, &meta);
    let mut candidates = Vec::new();
    if !apfs::dataless(&meta) && !inside_bare_git_store(dir.ancestors().skip(1))? {
        walk.visit(&dir, &meta, 0, &mut |dir, _, depth, entries| {
            let mut names: HashSet<_> = entries.iter().map(DirEntry::file_name).collect();
            if names.contains(OsStr::new(".git"))
                || (["HEAD", "objects", "refs"]
                    .iter()
                    .all(|name| names.contains(OsStr::new(name)))
                    && bare_git_store(dir)?)
            {
                return Ok(Visit::Stop);
            }
            let checkout = names.contains(OsStr::new(".hg")) || names.contains(OsStr::new(".svn"));
            if depth > 0 && names.len() >= MIN_ENTRIES {
                if dir.to_str().is_none() {
                    return Ok(Visit::Skip);
                }
                for ignored in [".DS_Store", ".hg", ".svn"] {
                    names.remove(OsStr::new(ignored));
                }
                candidates.push(Candidate {
                    path: dir.to_owned(),
                    names,
                    details: (),
                });
            }
            Ok(if checkout {
                Visit::Stop
            } else {
                Visit::Descend
            })
        })?;
    }

    candidates.sort_by(|a, b| root_order(&a.path).cmp(&root_order(&b.path)));
    let mut groups = copy_groups(&candidates);
    groups.sort_by(|a, b| {
        a.roots[0]
            .as_os_str()
            .as_bytes()
            .cmp(b.roots[0].as_os_str().as_bytes())
    });
    Ok(Discovery {
        groups,
        skipped: walk.skipped,
    })
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    NodeModules,
    Vendor,
}

#[derive(Serialize)]
struct DependencyRoot<'a> {
    path: &'a Path,
    changed: i64,
}

#[derive(Serialize)]
struct DependencyGroup<'a> {
    kind: Kind,
    roots: Vec<DependencyRoot<'a>>,
}

fn entry_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn bare_git_store(dir: &Path) -> io::Result<bool> {
    Ok(
        entry_metadata(&dir.join("HEAD"))?.is_some_and(|meta| meta.is_file())
            && entry_metadata(&dir.join("objects"))?.is_some_and(|meta| meta.is_dir())
            && entry_metadata(&dir.join("refs"))?.is_some_and(|meta| meta.is_dir()),
    )
}

fn inside_bare_git_store<'a>(dirs: impl Iterator<Item = &'a Path>) -> io::Result<bool> {
    for dir in dirs {
        if bare_git_store(dir)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn dependency_kind(dir: &Path) -> io::Result<Option<Kind>> {
    match dir.file_name().and_then(OsStr::to_str) {
        Some("node_modules") => Ok(Some(Kind::NodeModules)),
        Some("vendor")
            if entry_metadata(&dir.join("composer"))?.is_some_and(|m| m.is_dir())
                && entry_metadata(&dir.join("autoload.php"))?.is_some() =>
        {
            Ok(Some(Kind::Vendor))
        }
        _ => Ok(None),
    }
}

fn modified(meta: &Metadata) -> i64 {
    meta.ctime().max(meta.mtime())
}

fn signature(
    kind: Kind,
    dir: &Path,
    meta: &Metadata,
    entries: &[DirEntry],
) -> io::Result<Candidate<i64>> {
    let mut names = HashSet::new();
    let mut changed = modified(meta);
    let mut record_dir = |entry: &DirEntry| -> io::Result<bool> {
        if entry.file_type()?.is_dir() {
            let m = entry.metadata()?;
            if m.is_dir() && m.dev() == meta.dev() && !apfs::dataless(&m) {
                changed = changed.max(modified(&m));
                return Ok(true);
            }
        }
        Ok(false)
    };
    for entry in entries {
        let name = entry.file_name();
        let expand = match kind {
            Kind::NodeModules if name.as_bytes().starts_with(b".") => continue,
            Kind::NodeModules
                if name.as_bytes().starts_with(b"@") && entry.file_type()?.is_dir() =>
            {
                record_dir(entry)?
            }
            Kind::NodeModules => {
                record_dir(entry)?;
                names.insert(name);
                continue;
            }
            Kind::Vendor if name == "composer" || name == "bin" => continue,
            Kind::Vendor => record_dir(entry)?,
        };
        if !expand {
            continue;
        }
        for package in fs::read_dir(entry.path())? {
            let package = package?;
            let package_name = package.file_name();
            match kind {
                Kind::NodeModules if package_name.as_bytes().starts_with(b".") => continue,
                Kind::NodeModules => {
                    record_dir(&package)?;
                }
                Kind::Vendor if !record_dir(&package)? => continue,
                Kind::Vendor => (),
            }
            let mut qualified = name.clone();
            qualified.push("/");
            qualified.push(package_name);
            names.insert(qualified);
        }
    }
    Ok(Candidate {
        path: dir.to_owned(),
        names,
        details: changed,
    })
}

fn deps(dir: &Path) -> io::Result<String> {
    let (dir, meta) = directory(dir)?;
    let mut walk = Walk::new(Search::Dependencies, &meta);
    let home = walk.home.clone();
    let mut candidates = [Vec::new(), Vec::new()];
    if !apfs::dataless(&meta) {
        walk.visit(&dir, &meta, 0, &mut |dir, meta, depth, entries| {
            if depth == 0 {
                for ancestor in dir.ancestors() {
                    if ancestor.file_name().is_some_and(vcs_store)
                        || dependency_kind(ancestor)?.is_some()
                    {
                        return Ok(Visit::Stop);
                    }
                }
            }
            if dir.to_str().is_none() {
                return Ok(Visit::Skip);
            }
            let Some(kind) = dependency_kind(dir)? else {
                return Ok(Visit::Descend);
            };
            if entry_metadata(&dir.join(".git"))?.is_some()
                || !scan::offline_location(dir, home.as_deref())
                || entries.iter().any(|entry| {
                    let name = entry.file_name();
                    [scan::EXCHANGE, scan::LEGACY_EXCHANGE]
                        .iter()
                        .any(|pending| name.as_bytes().eq_ignore_ascii_case(pending.as_bytes()))
                })
            {
                return Ok(Visit::Skip);
            }
            let candidate = signature(kind, dir, meta, entries)?;
            if !candidate.names.is_empty() {
                candidates[kind as usize].push(candidate);
            }
            Ok(Visit::Stop)
        })?;
    }

    let mut groups = Vec::new();
    for kind in [Kind::NodeModules, Kind::Vendor] {
        for group in components(&candidates[kind as usize], 2) {
            let mut roots: Vec<_> = group
                .into_iter()
                .map(|candidate| DependencyRoot {
                    path: &candidate.path,
                    changed: candidate.details,
                })
                .collect();
            roots.sort_by(|a, b| root_order(a.path).cmp(&root_order(b.path)));
            groups.push(DependencyGroup { kind, roots });
        }
    }
    groups.sort_by_key(|group| group.roots[0].path.as_os_str().as_bytes());
    Ok(serde_json::to_string(&Discovery {
        groups,
        skipped: walk.skipped,
    })?)
}

fn scope(roots: &[PathBuf]) -> io::Result<String> {
    if roots.len() < 2 {
        return Err(err(Msg::CopiesNeedRoots));
    }
    let mut scope = blake3::Hasher::new();
    scope.update(b"mac-apfs-tool copies scope v1");
    let mut dev = None;
    let mut identities = HashMap::new();
    for path in roots {
        if path
            .components()
            .any(|c| scan::other_vcs_store(c.as_os_str()))
        {
            return Err(err(Msg::CopiesStoreRoot { path: path.clone() }));
        }
        if path.to_str().is_none()
            || !path.is_absolute()
            || path.canonicalize()?.as_os_str() != path.as_os_str()
        {
            return Err(err(Msg::CopiesCanonicalRoot { path: path.clone() }));
        }
        let meta = path.metadata()?;
        if !meta.is_dir() {
            return Err(err(Msg::NotADirectory { path: path.clone() }));
        }
        if meta.dev() != *dev.get_or_insert(meta.dev()) {
            return Err(err(Msg::SameVolume));
        }
        if entry_metadata(&path.join(".git"))?.is_some() {
            return Err(err(Msg::CopiesGitRoot { path: path.clone() }));
        }
        if inside_bare_git_store(path.ancestors())? {
            return Err(err(Msg::CopiesStoreRoot { path: path.clone() }));
        }
        if let Some(other) = identities.insert((meta.dev(), meta.ino()), path) {
            return Err(err(Msg::CopiesOverlap {
                path: path.clone(),
                other: other.clone(),
            }));
        }
        scope.update(&[0]);
        scope.update(path.as_os_str().as_bytes());
        scope.update(&meta.dev().to_le_bytes());
        scope.update(&meta.ino().to_le_bytes());
    }
    for path in roots {
        for ancestor in path.ancestors().skip(1) {
            let meta = ancestor.metadata()?;
            if let Some(other) = identities.get(&(meta.dev(), meta.ino())) {
                return Err(err(Msg::CopiesOverlap {
                    path: path.clone(),
                    other: (*other).clone(),
                }));
            }
        }
    }
    Ok(scope.finalize().to_hex().to_string())
}

#[derive(Serialize)]
struct Tree {
    path: PathBuf,
    totals: scan::Totals,
}

#[derive(Serialize)]
struct Report {
    scope: String,
    trees: Vec<Tree>,
    replaced: usize,
    omitted: usize,
}

fn scan(roots: Vec<PathBuf>, expected: Option<&OsStr>) -> io::Result<Report> {
    let scope = scope(&roots)?;
    let (pass, replaced) = if let Some(expected) = expected {
        if expected != scope.as_str() {
            return Err(err(Msg::CopiesChanged));
        }
        let prepared = scan::repository(&roots, Pass::Prepare, Trees::Copies)?;
        (Pass::Verify, prepared.replaced)
    } else {
        (Pass::Scan, 0)
    };
    let scanned = scan::repository(&roots, pass, Trees::Copies)?;
    let trees = roots
        .into_iter()
        .zip(scanned.totals)
        .map(|(path, totals)| Tree { path, totals })
        .collect();
    Ok(Report {
        scope,
        trees,
        replaced,
        omitted: scanned.omitted,
    })
}

pub(crate) fn run(args: &[OsString]) -> io::Result<()> {
    let line = match args {
        [op, dir] if op == "deps" => deps(Path::new(dir))?,
        [op, dir] if op == "find" => serde_json::to_string(&find(Path::new(dir))?)?,
        [op, roots @ ..] if op == "scan" => {
            serde_json::to_string(&scan(roots.iter().map(PathBuf::from).collect(), None)?)?
        }
        [op, flag, expected, roots @ ..] if op == "dedup" && flag == "--offline" => {
            serde_json::to_string(&scan(
                roots.iter().map(PathBuf::from).collect(),
                Some(expected),
            )?)?
        }
        _ => return Err(io::Error::other(crate::USAGE)),
    };
    println!("{line}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_matches_its_definition() {
        let set = |bits: usize| -> Vec<usize> { (0..7).filter(|i| bits >> i & 1 == 1).collect() };
        for (a, b) in (0..128_usize).flat_map(|a| (0..128).map(move |b| (a, b))) {
            let (common, union) = ((a & b).count_ones(), (a | b).count_ones());
            for (least, part, whole) in [(2, 3, 5), (5, 3, 4)] {
                let expected = common >= least && whole * common >= part * union;
                let fraction = (part as usize, whole as usize);
                let found = similar(&set(a), &set(b), least as usize, fraction);
                assert_eq!(found, expected, "{a:b} {b:b}");
            }
        }
    }

    // Of this thread, so that other tests do not count.
    fn cpu_time() -> std::time::Duration {
        // SAFETY: zero is a valid timespec and the destination is writable.
        let time = unsafe {
            let mut time: libc::timespec = std::mem::zeroed();
            assert_eq!(
                libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time),
                0
            );
            time
        };
        std::time::Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    }

    // Folders that share a small vocabulary, or little more than boilerplate.
    #[test]
    fn many_folders_with_common_names_stay_fast() {
        let mut seed = 1_u64;
        let mut random = |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % below
        };
        for few in [true, false] {
            let candidates: Vec<_> = (0..20_000)
                .map(|i| {
                    let mut names = HashSet::new();
                    while names.len() < if few { 2 } else { 10 } {
                        names.insert(OsString::from(format!("name{}", random(40))));
                    }
                    Candidate {
                        path: PathBuf::from(format!("/fixture/{i:05}")),
                        names,
                        details: (),
                    }
                })
                .collect();
            let start = cpu_time();
            copy_groups(&candidates);
            let elapsed = cpu_time() - start;
            println!("few {few}: {elapsed:?}");
            assert!(elapsed.as_secs() < 20, "few {few}: {elapsed:?}");
        }
    }
}
