use crate::apfs::{self, Stamp};
use crate::msg::{Msg, err};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::io::{self, Seek};
use std::os::macos::fs::MetadataExt as MacMetadataExt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) fn git(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(root);
    // Every Git process starts from the user's files only: no repository,
    // config file or config value injected through the environment. Only
    // GIT_CONFIG_GLOBAL, GIT_CONFIG_NOSYSTEM, HOME, XDG_CONFIG_HOME and PATH
    // keep their meaning.
    for name in [
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
    ] {
        cmd.env_remove(name);
    }
    for (name, _) in std::env::vars_os() {
        let bytes = name.as_bytes();
        if bytes.starts_with(b"GIT_CONFIG_KEY_") || bytes.starts_with(b"GIT_CONFIG_VALUE_") {
            cmd.env_remove(&name);
        }
    }
    cmd
}

fn execute(cmd: &mut Command) -> io::Result<()> {
    let status = cmd.status()?;
    if !status.success() {
        return Err(err(Msg::CommandFailed {
            command: format!("{cmd:?}"),
            status: status.to_string(),
        }));
    }
    Ok(())
}

pub(crate) fn read(root: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let out = git(root).args(args).output()?;
    if !out.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }
    Ok(out.stdout)
}

fn eligible(file: &File) -> io::Result<bool> {
    let m = file.metadata()?;
    Ok(m.len() > 0
        && m.nlink() == 1
        && m.st_flags() == 0
        && m.mode() & 0o7000 == 0
        && !apfs::has_acl(file)?)
}

// Only the private checkout can be replaced. Verify the actual clone after
// creation so even a concurrent write to the source cannot leak into the tree.
fn share(src: &Path, checkout: &Path, scratch: &Path) -> io::Result<u64> {
    let source = match apfs::open(src) {
        Ok(f) => f,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) || e.raw_os_error() == Some(libc::ELOOP) =>
        {
            return Ok(0);
        }
        Err(e) => return Err(e),
    };
    let expected = apfs::open(checkout)?;
    let m = expected.metadata()?;
    if verified_clone(&source, &expected, &m, scratch)? {
        fs::rename(scratch, checkout)?;
        return Ok(m.len());
    }
    Ok(0)
}

fn verified_clone(
    source: &File,
    mut expected: &File,
    m: &Metadata,
    scratch: &Path,
) -> io::Result<bool> {
    let seed = source.metadata()?;
    if seed.dev() != m.dev() || seed.len() != m.len() || !eligible(source)? || !eligible(expected)?
    {
        return Ok(false);
    }
    if apfs::safe_attrs(expected)?.is_none() || apfs::safe_attrs(source)?.is_none() {
        return Ok(false);
    }
    apfs::clone_to(source, scratch)?;
    let mut verify = || -> io::Result<bool> {
        let cloned = apfs::open(scratch)?;
        let c = cloned.metadata()?;
        expected.rewind()?;
        if c.uid() != m.uid()
            || c.gid() != m.gid()
            || !eligible(&cloned)?
            || apfs::safe_attrs(&cloned)?.is_none()
            || !apfs::equal(expected, &cloned)?
        {
            return Ok(false);
        }
        cloned.set_permissions(m.permissions())?;
        Ok(true)
    };
    let result = verify();
    if !matches!(result, Ok(true)) {
        fs::remove_file(scratch)?;
    }
    result
}

// Stop accepting new files after two minutes. Workers finish their current
// files before refreshing the index.
const SHARE_BUDGET: Duration = Duration::from_secs(120);
const REFRESH_BUDGET: Duration = Duration::from_secs(60);
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

// Only the standalone foreground hook installs these handlers.
pub(crate) fn handle_checkout_signals() -> bool {
    // SAFETY: zero is a valid starting state for sigaction. The handler only
    // performs a lock-free atomic store.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = interrupt as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) == 0
            && libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) == 0
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn share_tracked_file(
    dest: &Path,
    relative: &Path,
    seeds: &[PathBuf],
    scratch: &Path,
) -> io::Result<bool> {
    let expected = apfs::open(dest)?;
    let m = expected.metadata()?;
    let stream = apfs::stream(&expected)?;
    let mut sources = Vec::with_capacity(seeds.len());
    for seed in seeds {
        if let Ok(source) = apfs::open(&seed.join(relative))
            && let Ok(meta) = source.metadata()
            && meta.dev() == m.dev()
            && meta.len() == m.len()
        {
            if apfs::stream(&source).is_ok_and(|id| id == stream) {
                return Ok(false);
            }
            sources.push(source);
        }
    }

    for source in sources {
        if !verified_clone(&source, &expected, &m, scratch)? {
            continue;
        }
        let clone = apfs::open(scratch)?;
        clone.set_modified(m.modified()?)?;
        if Stamp::from(&apfs::open(dest)?.metadata()?) != Stamp::from(&m) {
            return Ok(false);
        }
        apfs::replace(scratch, dest)?;
        return Ok(true);
    }
    Ok(false)
}

fn refresh_index(root: &Path, admin: &Path, scratch: &Path) -> io::Result<()> {
    struct IndexLock(PathBuf);

    impl Drop for IndexLock {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    // Hold the normal Git lock while refreshing a private copy. If Git has
    // to be killed, its lock is inside our scratch directory and both locks
    // can be cleaned without touching a lock belonging to another writer.
    let index = admin.join("index");
    let lock = admin.join("index.lock");
    File::create_new(&lock)?;
    let _lock = IndexLock(lock);
    let private = scratch.join("index");
    fs::copy(&index, &private)?;

    let mut child = git(root)
        .args(["update-index", "-q", "--refresh"])
        .env("GIT_INDEX_FILE", &private)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let stop = Instant::now() + REFRESH_BUDGET;
    let mut terminate = None;
    loop {
        if let Some(status) = child.try_wait()? {
            // Status 1 can also mean some entries were dirty. Git can still
            // have refreshed the other entries in its copy of the index.
            if terminate.is_none() && matches!(status.code(), Some(0 | 1)) {
                apfs::replace(&private, &index)?;
            }
            return Ok(());
        }
        let now = Instant::now();
        if let Some(grace) = terminate {
            if now >= grace {
                let _ = child.kill();
                child.wait()?;
                return Ok(());
            }
        } else if now >= stop {
            // SAFETY: the child remains ours until reaped by try_wait/wait.
            // Give Git a chance to clean up its private index lock.
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
            terminate = Some(now + Duration::from_secs(1));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub(crate) fn share_checkout(root: &Path, admin: &Path, seeds: &[PathBuf]) -> io::Result<bool> {
    if seeds.is_empty() || INTERRUPTED.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let deadline = Instant::now() + SHARE_BUDGET;
    let listing = read(root, &["ls-files", "-z", "--stage"])?;
    let files: Vec<_> = listing
        .split(|b| *b == 0)
        .filter_map(|entry| {
            let tab = entry.iter().position(|&b| b == b'\t')?;
            let (mode_and_stage, name) = (&entry[..tab], &entry[tab + 1..]);
            // Stage zero regular files only. In particular a gitlink is never a
            // candidate even if its path has since become a regular file.
            if !(mode_and_stage.starts_with(b"100644 ") || mode_and_stage.starts_with(b"100755 "))
                || !mode_and_stage.ends_with(b" 0")
                || name.split(|b| *b == b'/').any(|part| {
                    part.is_empty()
                        || matches!(part, b"." | b"..")
                        || part.eq_ignore_ascii_case(b".git")
                })
            {
                return None;
            }
            Some(Path::new(OsStr::from_bytes(name)))
        })
        .collect();
    if files.is_empty() {
        return Ok(false);
    }

    let scratch = admin.join(format!("mac-apfs-tool-share-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&scratch)?;
    let scratch = Scratch(scratch);
    let next = AtomicUsize::new(0);
    let replaced = AtomicBool::new(false);
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(files.len());
    thread::scope(|scope| {
        for worker in 0..workers {
            let candidate = scratch.0.join(worker.to_string());
            let (next, replaced, files) = (&next, &replaced, &files);
            let _ = thread::Builder::new().spawn_scoped(scope, move || {
                while Instant::now() < deadline && !INTERRUPTED.load(Ordering::Relaxed) {
                    let Some(relative) = files.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    if share_tracked_file(&root.join(relative), relative, seeds, &candidate)
                        .unwrap_or(false)
                    {
                        replaced.store(true, Ordering::Relaxed);
                    } else {
                        let _ = fs::remove_file(&candidate);
                    }
                }
            });
        }
    });
    let replaced = replaced.into_inner();
    if replaced {
        let _ = refresh_index(root, admin, &scratch.0);
    }
    Ok(replaced)
}

fn populate(src: &Path, dest: &Path, tracked: &HashSet<PathBuf>) -> io::Result<()> {
    execute(git(dest).args(["read-tree", "HEAD"]))?;
    // Private staging keeps newly opened user files out of the replacement path.
    let name = format!(".mac-apfs-tool-stage-{}", std::process::id());
    let stage = dest.join(&name);
    fs::DirBuilder::new().mode(0o700).create(&stage)?;
    let tree = stage.join("tree");
    fs::create_dir(&tree)?;
    execute(git(dest).args(["checkout-index", "--all", &format!("--prefix={name}/tree/")]))?;
    let scratch = stage.join("candidate");
    let mut shared = 0;
    let mut logical = 0u128;
    let mut dirs = vec![PathBuf::new()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(tree.join(&dir))? {
            let entry = entry?;
            let relative = dir.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                dirs.push(relative);
            } else if kind.is_file() && tracked.contains(&relative) {
                let from = src.join(relative);
                let m = match fs::symlink_metadata(&from) {
                    Ok(m) => m,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                        ) =>
                    {
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                if !m.is_file() || apfs::dataless(&m) || m.dev() != entry.metadata()?.dev() {
                    continue;
                }
                let bytes = share(&from, &entry.path(), &scratch)?;
                if bytes > 0 {
                    shared += 1;
                    logical += u128::from(bytes);
                }
            }
        }
    }
    // Never overwrite a path created in the destination during checkout.
    let entries = fs::read_dir(&tree)?.collect::<io::Result<Vec<_>>>()?;
    for entry in entries {
        apfs::publish(&entry.path(), &dest.join(entry.file_name()))?;
    }
    fs::remove_dir(tree)?;
    fs::remove_dir(stage)?;
    execute(git(dest).args(["update-index", "--refresh"]))?;
    let head = read(dest, &["rev-parse", "HEAD"])?;
    let oid = std::str::from_utf8(&head).map_err(io::Error::other)?.trim();
    execute(git(dest).args([
        "hook",
        "run",
        "--ignore-missing",
        "post-checkout",
        "--",
        &"0".repeat(oid.len()),
        oid,
        "1",
    ]))?;
    println!("worktree={dest:?} cloned_files={shared} cloned_logical_bytes={logical}");
    Ok(())
}

pub fn run(args: &[OsString]) -> io::Result<()> {
    let src = Path::new(&args[0]).canonicalize()?;
    let target = Path::new(&args[1]);
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let dest = parent.join(
        target
            .file_name()
            .ok_or_else(|| err(Msg::ExpectedDirectoryName))?,
    );
    let unused = match fs::symlink_metadata(&dest) {
        Ok(_) => false,
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(e) => return Err(e),
    };
    if !unused || dest.starts_with(&src) {
        return Err(err(Msg::ChooseUnusedPath));
    }
    if src.metadata()?.dev() != parent.metadata()?.dev() {
        return Err(err(Msg::SameVolume));
    }
    if read(&src, &["rev-parse", "--show-prefix"])? != b"\n" {
        return Err(err(Msg::RepoMustBeRoot));
    }
    if read(
        &src,
        &["config", "--bool", "--default=false", "core.sparseCheckout"],
    )? == b"true\n"
    {
        return Err(err(Msg::SparseCheckoutUnsupported));
    }
    let mut rest = &args[2..];
    let mut rev = OsStr::new("HEAD");
    if let Some(first) = rest.first()
        && !first.as_bytes().starts_with(b"-")
    {
        rev = first;
        rest = &rest[1..];
    }
    let mut add = git(&src);
    add.args(["worktree", "add", "--no-checkout"]);
    match rest {
        [] => {
            add.arg("--detach");
        }
        [flag, name] if flag == "-b" && !name.as_bytes().starts_with(b"-") => {
            add.arg("-b").arg(name);
        }
        _ => return Err(io::Error::other(crate::USAGE)),
    }
    let tracked = read(&src, &["ls-files", "-z"])?
        .split(|&b| b == 0)
        .map(|s| PathBuf::from(OsString::from_vec(s.to_vec())))
        .collect();
    execute(add.arg(&dest).arg(rev))?;
    populate(&src, &dest, &tracked).map_err(|e| {
        err(Msg::WorktreeRetained {
            cause: e.to_string(),
            path: dest.clone(),
        })
    })
}
