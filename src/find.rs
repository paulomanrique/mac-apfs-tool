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
    /// A submodule checkout. It is neither listed nor counted: it belongs to
    /// the repository that contains it.
    Submodule,
    /// A `.git` entry that may hide a repository the walk cannot use: a broken
    /// pointer, a symlink, a `.git` directory without `HEAD`, an unreadable
    /// entry or a path JSON cannot carry. It is counted.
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

/// What a `.git` pointer file leads to.
enum Pointer {
    /// A linked worktree, with its canonical common directory.
    Linked(PathBuf),
    /// A git directory without `commondir`: a submodule, which is not a
    /// repository the walk was asked to find.
    Submodule,
    /// A pointer that cannot be followed to a usable git directory.
    Unusable,
}

/// Reads Git's text as Git does: trailing `\n` and `\r` bytes are dropped from
/// the end of the file first, then the text ends at a NUL, where Git's C string
/// ends (so a newline before a NUL stays in the path).
fn strip_line_end(mut data: &[u8]) -> &[u8] {
    while let [rest @ .., b'\n' | b'\r'] = data {
        data = rest;
    }
    data.split(|&b| b == 0).next().unwrap_or_default()
}

/// A path named by one of Git's text files, resolved against `base`.
fn resolve(base: &Path, file: &Path) -> Option<PathBuf> {
    let data = read_small(file)?;
    let text = strip_line_end(&data);
    if text.is_empty() {
        return None;
    }
    base.join(OsStr::from_bytes(text)).canonicalize().ok()
}

/// Git's shared storage: a common directory holds `objects` and `refs`.
fn is_common_dir(common: &Path) -> bool {
    common.join("objects").is_dir() && common.join("refs").is_dir()
}

/// An absorbed submodule's git directory lives in a `modules` folder of its
/// superproject's git directory: `.git/modules/<name>`, but also
/// `.git/worktrees/<wt>/modules/<name>` for a linked worktree,
/// `<separate-git-dir>/modules/<name>`, and nested for nested submodules.
fn in_submodule_store(gitdir: &Path) -> bool {
    gitdir.ancestors().skip(1).any(|store| {
        store.file_name().is_some_and(|name| name == "modules")
            && store.parent().is_some_and(|owner| {
                has_head(owner) && (is_common_dir(owner) || owner.join("commondir").is_file())
            })
    })
}

/// Git accepts a git directory whose `HEAD` is a file or a symlink.
fn has_head(gitdir: &Path) -> bool {
    fs::symlink_metadata(gitdir.join("HEAD"))
        .is_ok_and(|head| head.is_file() || head.file_type().is_symlink())
}

/// Reads a `.git` pointer file the way Git does: the whole file, minus trailing
/// line ends, must be `gitdir: ` followed by the path (which may hold any byte
/// up to a NUL, a newline included). The named git directory is a linked worktree
/// when it has a `commondir`, which is resolved against it.
fn follow_pointer(dir: &Path, pointer: &Path) -> Pointer {
    let Some(data) = read_small(pointer) else {
        return Pointer::Unusable;
    };
    let Some(target) = strip_line_end(&data).strip_prefix(b"gitdir: ") else {
        return Pointer::Unusable;
    };
    if target.is_empty() {
        return Pointer::Unusable;
    }
    let Ok(gitdir) = dir.join(OsStr::from_bytes(target)).canonicalize() else {
        return Pointer::Unusable;
    };
    if !gitdir.is_dir() || !has_head(&gitdir) {
        return Pointer::Unusable;
    }
    let commondir = gitdir.join("commondir");
    match fs::symlink_metadata(&commondir) {
        // Only an absorbed submodule (in a superproject's `.git/modules` store)
        // is left out silently. Any other git directory without `commondir`
        // may be a repository: it is counted.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return if in_submodule_store(&gitdir) {
                Pointer::Submodule
            } else {
                Pointer::Unusable
            };
        }
        Err(_) => return Pointer::Unusable,
        Ok(_) => (),
    }
    // Git registered the administrative directory to one checkout: its
    // `gitdir` file must lead back to this `.git`, or the pointer is a copy.
    let Ok(this) = pointer.canonicalize() else {
        return Pointer::Unusable;
    };
    if resolve(&gitdir, &gitdir.join("gitdir")).as_deref() != Some(this.as_path()) {
        return Pointer::Unusable;
    }
    match resolve(&gitdir, &commondir) {
        Some(common) if common.is_dir() && is_common_dir(&common) => Pointer::Linked(common),
        _ => Pointer::Unusable,
    }
}

fn probe(dir: &Path) -> Probe {
    let git = dir.join(".git");
    let meta = match fs::symlink_metadata(&git) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Probe::Absent,
        Err(_) => return Probe::Skip,
    };
    let (common, linked) = if meta.is_dir() {
        (
            has_head(&git).then(|| git.canonicalize().ok()).flatten(),
            false,
        )
    } else if meta.is_file() {
        match follow_pointer(dir, &git) {
            Pointer::Linked(common) => (Some(common), true),
            Pointer::Submodule => return Probe::Submodule,
            Pointer::Unusable => (None, true),
        }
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
                Probe::Submodule => (),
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
        Probe::Submodule => (),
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
