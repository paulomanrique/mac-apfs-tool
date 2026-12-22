//! Discovery and offline consolidation for project copies outside Git.
use crate::apfs;
use crate::msg::{Msg, err};
use crate::scan::{self, Pass, Trees};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 5;
const MIN_ENTRIES: usize = 8;
const MAX_NAME_FREQUENCY: usize = 200;

struct Candidate {
    path: PathBuf,
    names: HashSet<OsString>,
}

#[derive(Serialize)]
struct Group {
    roots: Vec<PathBuf>,
}

#[derive(Serialize)]
struct Discovery {
    groups: Vec<Group>,
    skipped: usize,
}

struct Walk {
    dev: u64,
    home: Option<PathBuf>,
    candidates: Vec<Candidate>,
    skipped: usize,
}

impl Walk {
    fn visit(&mut self, dir: &Path, depth: usize) -> io::Result<()> {
        let listing = fs::read_dir(dir).and_then(|entries| entries.collect::<io::Result<Vec<_>>>());
        let entries = match listing {
            Ok(entries) => entries,
            Err(e) if depth == 0 => return Err(e),
            Err(_) => {
                self.skipped += 1;
                return Ok(());
            }
        };
        let mut names: HashSet<_> = entries.iter().map(fs::DirEntry::file_name).collect();
        if names.contains(OsStr::new("CACHEDIR.TAG")) || names.contains(OsStr::new(".git")) {
            return Ok(());
        }
        let checkout = names.contains(OsStr::new(".hg")) || names.contains(OsStr::new(".svn"));
        if depth > 0 && names.len() >= MIN_ENTRIES {
            for ignored in [".DS_Store", ".hg", ".svn"] {
                names.remove(OsStr::new(ignored));
            }
            self.candidates.push(Candidate {
                path: dir.to_owned(),
                names,
            });
        }
        if depth == MAX_DEPTH || checkout {
            return Ok(());
        }
        for entry in entries {
            let name = entry.file_name();
            let path = entry.path();
            if name.as_bytes().starts_with(b".")
                || name == "node_modules"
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
                    self.visit(&path, depth + 1)?;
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

fn components(candidates: &[Candidate]) -> Vec<Vec<&Path>> {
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
            if hits.len() <= MAX_NAME_FREQUENCY {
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
            if 5 * intersection >= 3 * union {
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
            .push(candidate.path.as_path());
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

fn find(dir: &Path) -> io::Result<Discovery> {
    let dir = dir.canonicalize()?;
    let meta = dir.metadata()?;
    if !meta.is_dir() {
        return Err(err(Msg::NotADirectory { path: dir }));
    }
    let mut walk = Walk {
        dev: meta.dev(),
        home: std::env::var_os("HOME").and_then(|home| fs::canonicalize(home).ok()),
        candidates: Vec::new(),
        skipped: 0,
    };
    if !apfs::dataless(&meta) {
        walk.visit(&dir, 0)?;
    }

    // Prune against all original groups before rebuilding connections.
    let grouped: HashSet<_> = components(&walk.candidates).into_iter().flatten().collect();
    let nested: HashSet<_> = walk
        .candidates
        .iter()
        .filter(|candidate| has_grouped_ancestor(&candidate.path, &grouped))
        .map(|candidate| candidate.path.clone())
        .collect();
    walk.candidates
        .retain(|candidate| !nested.contains(&candidate.path));

    let components = components(&walk.candidates);
    let grouped = components.iter().flatten().copied().collect();
    let mut groups = Vec::new();
    for group in components {
        let mut roots = Vec::new();
        for path in group {
            if path.to_str().is_none() {
                walk.skipped += 1;
            } else if !has_grouped_ancestor(path, &grouped) {
                roots.push(path.to_owned());
            }
        }
        if roots.len() >= 2 {
            roots.sort_by(|a, b| {
                (a.components().count(), a.as_os_str().as_bytes())
                    .cmp(&(b.components().count(), b.as_os_str().as_bytes()))
            });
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
        match fs::symlink_metadata(path.join(".git")) {
            Ok(_) => return Err(err(Msg::CopiesGitRoot { path: path.clone() })),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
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
