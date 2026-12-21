//! `repo find DIR`: read-only discovery of Git repositories under a folder.
//!
//! The walk only looks at the file system and never starts Git, so it stays
//! fast on a folder with hundreds of repositories. It reports one root per
//! repository. The app runs `repo inspect` on that root, which lists every
//! worktree of the repository wherever it lives.
use crate::msg::{Msg, err};
use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// Directories below the chosen folder that the walk still looks at.
const MAX_DEPTH: usize = 8;
/// A `.git` pointer file is one short line. Anything bigger is not one.
const POINTER_LIMIT: u64 = 64 * 1024;

#[derive(Serialize)]
struct Entry {
    root: PathBuf,
    common: PathBuf,
}

#[derive(Serialize)]
struct Report {
    repositories: Vec<Entry>,
    skipped: usize,
}

/// A directory with a usable `.git` entry.
struct Root {
    path: PathBuf,
    common: PathBuf,
    /// False for a main worktree, true for a linked one.
    linked: bool,
}

enum Probe {
    /// No `.git` entry: an ordinary directory.
    Absent,
    Root(Root),
    /// A `.git` entry that is not a repository or worktree root we can use:
    /// a submodule, a broken pointer, a symlink or a unreadable entry.
    Skip,
}

fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

/// Reads a small regular file whole. The open never follows a symlink and never
/// waits (a FIFO or device returns at once and is refused by the type check), and
/// the read stops at the limit, so no entry can stall the walk or fill memory.
fn read_small(path: &Path) -> Option<Vec<u8>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > POINTER_LIMIT {
        return None;
    }
    let mut data = Vec::new();
    file.take(POINTER_LIMIT + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= POINTER_LIMIT).then_some(data)
}

/// Reads a `.git` pointer file and returns the common directory of the linked
/// worktree it names. A gitdir without `commondir` is not a linked worktree.
fn linked_common(dir: &Path, pointer: &Path) -> Option<PathBuf> {
    let data = read_small(pointer)?;
    let line = data.split(|&b| b == b'\n').next()?;
    let target = line.strip_prefix(b"gitdir:")?.trim_ascii();
    if target.is_empty() {
        return None;
    }
    let gitdir = dir.join(OsStr::from_bytes(target)).canonicalize().ok()?;
    let common = read_small(&gitdir.join("commondir"))?;
    let common = common.trim_ascii_end();
    if common.is_empty() {
        return None;
    }
    gitdir.join(OsStr::from_bytes(common)).canonicalize().ok()
}

fn probe(dir: &Path) -> Probe {
    let git = dir.join(".git");
    let meta = match fs::symlink_metadata(&git) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Probe::Absent,
        Err(_) => return Probe::Skip,
    };
    let (common, linked) = if meta.is_dir() {
        // A directory that Git would not accept has no HEAD.
        let common = fs::symlink_metadata(git.join("HEAD"))
            .ok()
            .and_then(|_| git.canonicalize().ok());
        (common, false)
    } else if meta.is_file() {
        (linked_common(dir, &git), true)
    } else {
        (None, false)
    };
    match common {
        // Paths that JSON cannot carry are skipped and counted.
        Some(common) if common.to_str().is_some() && dir.to_str().is_some() => Probe::Root(Root {
            path: dir.to_path_buf(),
            common,
            linked,
        }),
        _ => Probe::Skip,
    }
}

struct Walk {
    dev: u64,
    found: Vec<Root>,
    skipped: usize,
}

impl Walk {
    /// Lists the directories below `dir`, which is `depth` levels under the
    /// chosen folder and is not a root itself.
    fn visit(&mut self, dir: &Path, depth: usize) {
        let Ok(entries) = fs::read_dir(dir) else {
            self.skipped += 1;
            return;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                self.skipped += 1;
                continue;
            };
            // The type of a symlink is a symlink, so links are never followed.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => (),
                Ok(_) => continue,
                Err(_) => {
                    self.skipped += 1;
                    continue;
                }
            }
            let name = entry.file_name();
            if name.as_bytes().starts_with(b".") || name == "node_modules" {
                continue;
            }
            match entry.metadata() {
                Ok(meta) if meta.dev() == self.dev => (),
                Ok(_) => continue,
                Err(_) => {
                    self.skipped += 1;
                    continue;
                }
            }
            let path = entry.path();
            match probe(&path) {
                Probe::Root(root) => self.found.push(root),
                Probe::Skip => self.skipped += 1,
                Probe::Absent if depth + 1 < MAX_DEPTH => self.visit(&path, depth + 1),
                Probe::Absent => (),
            }
        }
    }
}

fn report(dir: &Path) -> io::Result<Report> {
    let dir = dir.canonicalize()?;
    let meta = fs::metadata(&dir)?;
    if !meta.is_dir() {
        return Err(err(Msg::NotADirectory { path: dir }));
    }
    let mut walk = Walk {
        dev: meta.dev(),
        found: vec![],
        skipped: 0,
    };
    match probe(&dir) {
        Probe::Root(root) => walk.found.push(root),
        Probe::Skip => walk.skipped += 1,
        Probe::Absent => walk.visit(&dir, 0),
    }
    // One root per common directory: the main worktree when it was found,
    // otherwise the first linked worktree by path.
    let mut picks: BTreeMap<PathBuf, Root> = BTreeMap::new();
    for root in walk.found {
        match picks.get(&root.common) {
            Some(held) if (held.linked, bytes(&held.path)) <= (root.linked, bytes(&root.path)) => {}
            _ => {
                picks.insert(root.common.clone(), root);
            }
        }
    }
    let mut repositories: Vec<_> = picks
        .into_values()
        .map(|r| Entry {
            root: r.path,
            common: r.common,
        })
        .collect();
    repositories.sort_by(|a, b| bytes(&a.root).cmp(bytes(&b.root)));
    Ok(Report {
        repositories,
        skipped: walk.skipped,
    })
}

pub(crate) fn run(dir: &Path) -> io::Result<()> {
    println!("{}", serde_json::to_string(&report(dir)?)?);
    Ok(())
}
