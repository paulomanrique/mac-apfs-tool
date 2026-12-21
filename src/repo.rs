//! Repository protocol shared by the macOS app and the standalone CLI.
use crate::scan;
use crate::worktree::{git, read};
use serde::Serialize;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub(crate) const HOOKS: [&str; 2] = ["post-checkout", "post-merge"];
pub(crate) const SIGNAL: &str = "mac-apfs-tool-worktrees-changed";

#[derive(Serialize)]
pub(crate) struct Tree {
    pub(crate) path: PathBuf,
    branch: String,
    totals: Option<scan::Totals>,
}

#[derive(Serialize)]
pub(crate) struct Repository {
    pub(crate) common: PathBuf,
    signal: PathBuf,
    scope: String,
    pub(crate) hooks: &'static str,
    pub(crate) trees: Vec<Tree>,
    missing: Vec<PathBuf>,
    replaced: usize,
    omitted: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    global: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    excluded_by_app: Option<bool>,
}

fn git_path(root: &Path, arg: &str) -> io::Result<PathBuf> {
    let output = read(root, &["rev-parse", "--path-format=absolute", arg])?;
    let path = std::str::from_utf8(&output).map_err(io::Error::other)?;
    Path::new(path.strip_suffix('\n').unwrap_or(path)).canonicalize()
}

pub(crate) fn discover(root: &Path) -> io::Result<Repository> {
    let root = root.canonicalize()?;
    if git_path(&root, "--show-toplevel")? != root {
        return Err(io::Error::other(
            "Selecione a raiz do repositório ou de uma worktree.",
        ));
    }
    let common = git_path(&root, "--git-common-dir")?;
    let mut repo = Repository {
        signal: common.join(SIGNAL),
        common,
        scope: String::new(),
        hooks: "missing",
        trees: vec![],
        missing: vec![],
        replaced: 0,
        omitted: 0,
        global: None,
        excluded_by_app: None,
    };
    let listing = read(&root, &["worktree", "list", "--porcelain", "-z"])?;
    let listing = std::str::from_utf8(&listing).map_err(io::Error::other)?;
    let mut scope = blake3::Hasher::new();
    scope.update(repo.common.as_os_str().as_encoded_bytes());
    for record in listing.split("\0\0").filter(|s| !s.is_empty()) {
        let mut fields = record.split('\0');
        let raw = fields
            .next()
            .and_then(|s| s.strip_prefix("worktree "))
            .ok_or_else(|| io::Error::other("Invalid Git worktree record"))?;
        if fields.clone().any(|f| f == "bare") {
            return Err(io::Error::other("Repositórios bare não são suportados."));
        }
        let path = PathBuf::from(raw);
        if !path.join(".git").try_exists()? && !repo.trees.is_empty() {
            repo.missing.push(path);
            continue;
        }
        let path = path.canonicalize()?;
        if git_path(&path, "--show-toplevel")? != path
            || git_path(&path, "--git-common-dir")? != repo.common
            || repo.trees.iter().any(|tree| tree.path == path)
        {
            return Err(io::Error::other(format!("Worktree inválida: {path:?}")));
        }
        let meta = path.metadata()?;
        scope.update(&[0]);
        scope.update(path.as_os_str().as_encoded_bytes());
        scope.update(&meta.dev().to_le_bytes());
        scope.update(&meta.ino().to_le_bytes());
        let branch = fields
            .clone()
            .find_map(|s| s.strip_prefix("branch refs/heads/"))
            .map(String::from)
            .unwrap_or_else(|| {
                let head = fields.find_map(|s| s.strip_prefix("HEAD ")).unwrap_or("");
                format!("HEAD · {}", head.chars().take(8).collect::<String>())
            });
        let custom = git(&path)
            .args(["config", "--get", "core.hooksPath"])
            .output()?;
        match custom.status.code() {
            Some(0) => repo.hooks = "custom",
            Some(1) => (),
            _ => return Err(io::Error::other("Falha ao verificar core.hooksPath")),
        }
        repo.trees.push(Tree {
            path,
            branch,
            totals: None,
        });
    }
    if !repo.trees.iter().any(|t| t.path == root) {
        return Err(io::Error::other("Worktree não registrada."));
    }
    repo.scope = scope.finalize().to_hex().to_string();
    Ok(repo)
}

const HEADER: &str = "#!/bin/sh\n# mac-apfs-tool\nexe='";

const LEGACY_HEADER: &str = "#!/bin/sh\n# Grove APFS\nexe='";

fn script(header: &str, exe: &str) -> String {
    let escaped = exe.replace('\'', "'\\''");
    format!(
        "{header}{escaped}'\nif test -x \"$exe\"; then\n  \"$exe\" hook </dev/null || :\nfi\nexit 0\n"
    )
}

// The desktop bundle and a standalone CLI may have different install paths.
// Accept only a byte-for-byte reconstruction of the complete generated hook.
fn managed(path: &Path) -> io::Result<Option<bool>> {
    let data = fs::read(path)?;
    let Ok(body) = std::str::from_utf8(&data) else {
        return Ok(None);
    };
    let legacy = body.starts_with(LEGACY_HEADER);
    let (header, executable) = if legacy {
        (LEGACY_HEADER, "vdisk-native")
    } else {
        (HEADER, "mac-apfs-tool")
    };
    let Some((escaped, _)) = body.strip_prefix(header).and_then(|s| s.split_once("'\n")) else {
        return Ok(None);
    };
    let exe = escaped.replace("'\\''", "'");
    let tool = Path::new(&exe);
    if !tool.is_absolute() || !tool.ends_with(executable) || script(header, &exe) != body {
        return Ok(None);
    }
    Ok(Some(
        !legacy
            && tool
                .metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0),
    ))
}

fn hooks(repo: &mut Repository, action: &str) -> io::Result<()> {
    let dir = repo.common.join("hooks");
    let mut stale = false;
    let mut owned = Vec::new();
    let mut absent = Vec::new();
    if repo.hooks != "custom" {
        match fs::symlink_metadata(&dir) {
            Ok(m) if !m.is_dir() => repo.hooks = "conflict",
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        if repo.hooks != "conflict" {
            for name in HOOKS {
                let path = dir.join(name);
                match fs::symlink_metadata(&path) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => absent.push(path),
                    Err(e) => return Err(e),
                    Ok(m)
                        if m.is_file()
                            && m.nlink() == 1
                            && m.mode() & 0o100 != 0
                            && m.len() < 8192 =>
                    {
                        if let Some(active) = managed(&path)? {
                            stale |= !active;
                            owned.push(path);
                        } else {
                            repo.hooks = "conflict";
                        }
                    }
                    _ => repo.hooks = "conflict",
                }
            }
        }
        if repo.hooks != "conflict" {
            repo.hooks = if stale {
                "stale"
            } else if absent.is_empty() {
                "installed"
            } else if owned.is_empty() {
                "missing"
            } else {
                "partial"
            };
        }
    }
    if action == "status" {
        return Ok(());
    }
    if matches!(repo.hooks, "custom" | "conflict") {
        return Err(io::Error::other(
            "Hooks personalizados ou existentes preservados. Nenhuma alteração.",
        ));
    }
    match action {
        "install" => {
            if stale {
                return Err(io::Error::other(
                    "Remova os hooks antigos antes de reinstalar.",
                ));
            }
            let exe = std::env::current_exe()?.canonicalize()?;
            let body = script(
                HEADER,
                exe.to_str()
                    .ok_or_else(|| io::Error::other("Invalid executable path"))?,
            );
            if !dir.try_exists()? {
                fs::create_dir(&dir)?;
            }
            for path in absent {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)?;
                file.write_all(body.as_bytes())?;
                file.set_permissions(fs::Permissions::from_mode(0o755))?;
            }
            repo.hooks = "installed";
        }
        "remove" => {
            for path in owned {
                fs::remove_file(path)?;
            }
            repo.hooks = "missing";
        }
        _ => return Err(io::Error::other(crate::USAGE)),
    }
    Ok(())
}

// Updates the marker's timestamp. Only `create` may make the file; both modes
// refuse symlinks, hard links and anything that is not an empty regular file.
pub(crate) fn touch(marker: &Path, create: bool) -> io::Result<()> {
    let file = OpenOptions::new()
        .write(true)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(marker)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() != 0 {
        return Err(io::Error::other("Unexpected mac-apfs-tool marker"));
    }
    file.set_modified(std::time::SystemTime::now())
}

fn notify() -> io::Result<()> {
    touch(
        &git_path(Path::new("."), "--git-common-dir")?.join(SIGNAL),
        true,
    )
}

/// Creates the marker so the global hook updates it instead of discovering.
pub(crate) fn track(repo: &Repository) -> io::Result<()> {
    touch(&repo.common.join(SIGNAL), true)
}

/// Removes the marker when it is an empty regular file and no managed local
/// scripts, custom hook paths or foreign scripts may still rely on it.
pub(crate) fn untrack(repo: &Repository) -> io::Result<()> {
    if repo.hooks != "missing" {
        return Ok(());
    }
    let marker = repo.common.join(SIGNAL);
    match fs::symlink_metadata(&marker) {
        Ok(m) if m.is_file() && m.nlink() == 1 && m.len() == 0 => fs::remove_file(&marker),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn set_coverage(repo: &mut Repository) {
    let roots: Vec<_> = repo.trees.iter().map(|t| t.path.clone()).collect();
    repo.global = Some(crate::global::coverage(&roots));
    repo.excluded_by_app = Some(crate::global::excluded_by_app(&roots));
}

/// Repository state with local hook status, optionally with global coverage.
pub(crate) fn load(path: &Path, coverage: bool) -> io::Result<Repository> {
    let mut repo = discover(path)?;
    hooks(&mut repo, "status")?;
    if coverage {
        set_coverage(&mut repo);
    }
    Ok(repo)
}

pub(crate) fn emit(repo: &Repository) -> io::Result<()> {
    println!("{}", serde_json::to_string(repo)?);
    Ok(())
}

pub fn run(args: &[OsString]) -> io::Result<()> {
    let (path, action, scan, expected, coverage) = match args {
        [cmd] if cmd == "hook" => return notify(),
        [cmd, op, path] if cmd == "hooks" => {
            (path, op.to_str().unwrap_or(""), false, None, op == "status")
        }
        [cmd, op, path] if cmd == "repo" && (op == "inspect" || op == "scan") => {
            (path, "status", op == "scan", None, true)
        }
        [cmd, op, dir] if cmd == "repo" && op == "find" => {
            return crate::find::run(Path::new(dir));
        }
        [cmd, op, flag, path, scope] if cmd == "repo" && op == "dedup" && flag == "--offline" => {
            (path, "status", true, Some(scope), false)
        }
        _ => return Err(io::Error::other(crate::USAGE)),
    };
    let mut repo = discover(Path::new(path))?;
    hooks(&mut repo, action)?;
    if coverage {
        set_coverage(&mut repo);
    }
    if scan {
        let roots: Vec<_> = repo.trees.iter().map(|t| t.path.clone()).collect();
        if let Some(scope) = expected {
            if scope.to_str() != Some(&repo.scope) {
                return Err(io::Error::other(
                    "As worktrees mudaram. Atualize a análise antes de confirmar.",
                ));
            }
            repo.replaced = scan::repository(&roots, scan::Pass::Prepare)?.replaced;
        }
        let pass = if expected.is_some() {
            scan::Pass::Verify
        } else {
            scan::Pass::Scan
        };
        let scanned = scan::repository(&roots, pass)?;
        repo.omitted = scanned.omitted;
        for (tree, total) in repo.trees.iter_mut().zip(scanned.totals) {
            tree.totals = Some(total);
        }
    }
    emit(&repo)
}
