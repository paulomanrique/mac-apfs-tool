use crate::apfs;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::macos::fs::MetadataExt as MacMetadataExt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::Command;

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
        return Err(io::Error::other(format!("{cmd:?} returned {status}")));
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
    if source.metadata()?.len() != m.len() || !eligible(&source)? || !eligible(&expected)? {
        return Ok(0);
    }
    let Some(attrs) = apfs::safe_attrs(&expected)? else {
        return Ok(0);
    };
    if apfs::safe_attrs(&source)?.is_none() {
        return Ok(0);
    }
    apfs::clone_to(&source, scratch)?;
    let cloned = apfs::open(scratch)?;
    let c = cloned.metadata()?;
    if c.uid() != m.uid()
        || c.gid() != m.gid()
        || !eligible(&cloned)?
        || apfs::safe_attrs(&cloned)? != Some(attrs)
        || !apfs::equal(&expected, &cloned)?
    {
        fs::remove_file(scratch)?;
        return Ok(0);
    }
    cloned.set_permissions(m.permissions())?;
    fs::rename(scratch, checkout)?;
    Ok(m.len())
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
            .ok_or_else(|| io::Error::other("expected a new directory name"))?,
    );
    let unused = match fs::symlink_metadata(&dest) {
        Ok(_) => false,
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(e) => return Err(e),
    };
    if !unused || dest.starts_with(&src) {
        return Err(io::Error::other(
            "choose an unused path outside the source worktree",
        ));
    }
    if src.metadata()?.dev() != parent.metadata()?.dev() {
        return Err(io::Error::other(
            "source and destination must be on the same APFS volume",
        ));
    }
    if read(&src, &["rev-parse", "--show-prefix"])? != b"\n" {
        return Err(io::Error::other("REPO must be a working tree root"));
    }
    if read(
        &src,
        &["config", "--bool", "--default=false", "core.sparseCheckout"],
    )? == b"true\n"
    {
        return Err(io::Error::other("sparse checkout is unsupported"));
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
        io::Error::other(format!(
            "{e}. Worktree retained at {dest:?}. Inspect it with git worktree list before cleanup."
        ))
    })
}
