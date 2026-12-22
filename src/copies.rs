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
const MAX_NAME_FREQUENCY: usize = 200;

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

fn components<T>(
    candidates: &[Candidate<T>],
    threshold_fifths: usize,
    max_name_frequency: usize,
) -> Vec<Vec<&Candidate<T>>> {
    let mut index: HashMap<&OsStr, Vec<usize>> = HashMap::new();
    for (i, candidate) in candidates.iter().enumerate() {
        for name in &candidate.names {
            index.entry(name).or_default().push(i);
        }
    }

    let mut parents: Vec<_> = (0..candidates.len()).collect();
    let mut sizes = vec![1; candidates.len()];
    let mut peers = HashSet::new();
    for (i, candidate) in candidates.iter().enumerate() {
        // Generate each pair once, even when it shares several rare names.
        peers.clear();
        for name in &candidate.names {
            let hits = &index[name.as_os_str()];
            if hits.len() <= max_name_frequency {
                peers.extend(hits.iter().copied().take_while(|&j| j < i));
            }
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

fn find(dir: &Path) -> io::Result<Discovery<Group>> {
    let (dir, meta) = directory(dir)?;
    let mut walk = Walk::new(Search::Copies, &meta);
    let mut candidates = Vec::new();
    if !apfs::dataless(&meta) {
        walk.visit(&dir, &meta, 0, &mut |dir, _, depth, entries| {
            let mut names: HashSet<_> = entries.iter().map(DirEntry::file_name).collect();
            if names.contains(OsStr::new(".git")) {
                return Ok(Visit::Stop);
            }
            let checkout = names.contains(OsStr::new(".hg")) || names.contains(OsStr::new(".svn"));
            if depth > 0 && names.len() >= MIN_ENTRIES {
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

    // Prune against all original groups before rebuilding connections.
    let grouped: HashSet<_> = components(&candidates, 3, MAX_NAME_FREQUENCY)
        .into_iter()
        .flatten()
        .map(|candidate| candidate.path.as_path())
        .collect();
    let nested: HashSet<_> = candidates
        .iter()
        .filter(|candidate| has_grouped_ancestor(&candidate.path, &grouped))
        .map(|candidate| candidate.path.clone())
        .collect();
    candidates.retain(|candidate| !nested.contains(&candidate.path));

    let components = components(&candidates, 3, MAX_NAME_FREQUENCY);
    let grouped = components
        .iter()
        .flatten()
        .map(|candidate| candidate.path.as_path())
        .collect();
    let mut groups = Vec::new();
    for group in components {
        let mut roots = Vec::new();
        for candidate in group {
            let path = candidate.path.as_path();
            if path.to_str().is_none() {
                walk.skipped += 1;
            } else if !has_grouped_ancestor(path, &grouped) {
                roots.push(path.to_owned());
            }
        }
        if roots.len() >= 2 {
            roots.sort_by(|a, b| root_order(a).cmp(&root_order(b)));
            groups.push(Group { roots });
        }
    }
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
        for group in components(&candidates[kind as usize], 2, usize::MAX) {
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
    for (i, path) in roots.iter().enumerate() {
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
        if let Some(other) = roots[..i]
            .iter()
            .find(|other| path.starts_with(other) || other.starts_with(path))
        {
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
