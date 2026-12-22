//! Opt-in global Git hook: a named hook in an included config fragment that
//! tells mac-apfs-tool about checkouts, merges and new worktrees in any
//! repository, plus the queue of repositories found that way.
use crate::msg::{self, Msg, err, shown};
use crate::repo::{self, HOOKS, SIGNAL};
use crate::worktree::git;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// The hook name is `mac-apfs-tool-<id>`, with the id generated once per data
// directory. The fixed name below is only recognised to report a conflict.
const NAME_PREFIX: &str = "mac-apfs-tool-";
const LEGACY_NAME: &str = "mac-apfs-tool";
const HEADER: &str =
    "# mac-apfs-tool: managed global Git hook. Do not edit; the app rewrites this file.\n";
const EXCLUDE_HEADER: &str = "# mac-apfs-tool: per-repository exclusion of the global Git hook. Included from a repository's local configuration by the app; do not edit.\n";
const FRAGMENT: &str = "git-hook.gitconfig";
const HOOK_ID: &str = "hook-id";
const LOCK: &str = "hooks.lock";
const QUEUE: &str = "discovered.jsonl";
const QUEUE_LOCK: &str = "discovered.lock";
const QUEUE_CAP: u64 = 256 * 1024;
const FRAGMENT_CAP: u64 = 1024 * 1024;
const CONFIG_CAP: u64 = 16 * 1024 * 1024;
// The comment line of the one `[include]` block each registration owns. A block
// is recognised byte for byte; anything else is the user's.
const GLOBAL_COMMENT: &str = "# mac-apfs-tool global hook";
const EXCLUDE_COMMENT: &str = "# mac-apfs-tool hook exclusion";
const FD_BOUND: libc::c_int = 65536;
const HOOK_BUDGET: Duration = Duration::from_secs(2);
const ENTRIES: &str = r"^hook\.mac-apfs-tool[-.]";

fn env(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

// ---------------------------------------------------------------- data files

fn data_dir() -> io::Result<PathBuf> {
    let dir = match env("MAC_APFS_TOOL_DATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env("HOME").ok_or_else(|| err(Msg::HomeNotSet))?)
            .join("Library/Application Support/mac-apfs-tool"),
    };
    if !dir.is_absolute() {
        return Err(err(Msg::DataDirNotAbsolute));
    }
    Ok(dir)
}

// Creates the 0700 data directory and returns its canonical path.
fn ensure_data_dir() -> io::Result<PathBuf> {
    let dir = data_dir()?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let dir = dir.canonicalize()?;
    let meta = fs::metadata(&dir)?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
        return Err(err(Msg::DataDirNotOwned));
    }
    if meta.mode() & 0o777 != 0o700 {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

fn fragment_path() -> io::Result<PathBuf> {
    let dir = data_dir()?;
    Ok(dir.canonicalize().unwrap_or(dir).join(FRAGMENT))
}

// The app-owned file that disables the hook in one repository. It is named
// after the installation's hook name and is never deleted.
fn exclusion_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("exclude-{name}.gitconfig"))
}

fn exclusion_text(name: &str) -> String {
    format!("{EXCLUDE_HEADER}[hook \"{name}\"]\n\tenabled = false\n")
}

// Opens a private regular file without following a final symlink or blocking
// on a special file. Anything but a regular file with one link is refused.
fn open_safe(path: &Path, create: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(err(Msg::UnsafeFileType {
            path: path.to_path_buf(),
        }));
    }
    Ok(file)
}

// Reads a regular, single-link file without following a final symlink.
fn read_owned(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(err(Msg::UnsafeFileType {
            path: path.to_path_buf(),
        }));
    }
    let mut data = Vec::new();
    file.take(max + 1).read_to_end(&mut data)?;
    if data.len() as u64 > max {
        return Err(err(Msg::FileTooLarge {
            path: path.to_path_buf(),
        }));
    }
    Ok(data)
}

fn write_atomic(dir: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let written = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written.and_then(|()| fs::rename(&tmp, dir.join(name))) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    let _ = File::open(dir).and_then(|d| d.sync_all());
    Ok(())
}

fn app_lock(dir: &Path) -> io::Result<File> {
    let file = open_safe(&dir.join(LOCK), true)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(err(Msg::OtherOperation)),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

// ----------------------------------------------------------------- hook name

fn read_hook_id(dir: &Path) -> io::Result<Option<String>> {
    match read_owned(&dir.join(HOOK_ID), 64) {
        Ok(data) => {
            let id = data.trim_ascii();
            if id.len() == 8 && id.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                Ok(Some(String::from_utf8_lossy(id).into_owned()))
            } else {
                Err(err(Msg::InvalidHookIdFile))
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

// The installation-specific hook name. It is generated once and kept, so that
// exclusions survive a remove and a reinstall. Only `create` may write.
fn hook_name(dir: &Path, create: bool) -> io::Result<Option<String>> {
    if let Some(id) = read_hook_id(dir)? {
        return Ok(Some(format!("{NAME_PREFIX}{id}")));
    }
    if !create {
        return Ok(None);
    }
    let mut bytes = [0u8; 4];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    write_atomic(dir, HOOK_ID, format!("{id}\n").as_bytes())?;
    Ok(Some(format!("{NAME_PREFIX}{id}")))
}

// ------------------------------------------------------------ hook command

const COMMAND_HEAD: &str = "__mat() { exe='";
const COMMAND_MID: &str = "'; if [";

fn hook_command(exe: &str) -> String {
    let exe = exe.replace('\'', "'\\''");
    format!(
        r#"{COMMAND_HEAD}{exe}{COMMAND_MID} "$#" -eq 3 ] && [ "$3" = 1 ]; then case "$1" in ''|*[!0]*) ;; *) ( [ -x "$exe" ] && MAC_APFS_TOOL_HOOK=global-sync exec "$exe" hook "$@" ) </dev/null >/dev/null 2>&1 || :; return 0 ;; esac; fi; ( [ -x "$exe" ] && MAC_APFS_TOOL_HOOK=global exec "$exe" hook "$@" ) </dev/null >/dev/null 2>&1 & return 0; }}; __mat"#
    )
}

// The executable inside a command this tool generated, or None for any other
// text, including an older format.
fn managed_exe(command: &str) -> Option<String> {
    let rest = command.strip_prefix(COMMAND_HEAD)?;
    rest.match_indices(COMMAND_MID).find_map(|(at, _)| {
        let exe = rest[..at].replace("'\\''", "'");
        (hook_command(&exe) == command).then_some(exe)
    })
}

fn runnable(exe: &str) -> bool {
    fs::metadata(exe).is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
}

// Git config values need quoting: `;`, `#` and `"` are otherwise syntax.
fn config_quote(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn fragment_text(name: &str, exe: &str) -> String {
    let mut text = format!(
        "{HEADER}[hook \"{name}\"]\n\tcommand = {}\n",
        config_quote(&hook_command(exe))
    );
    for event in HOOKS {
        text.push_str(&format!("\tevent = {event}\n"));
    }
    text
}

fn executable() -> io::Result<String> {
    std::env::current_exe()?
        .canonicalize()?
        .into_os_string()
        .into_string()
        .map_err(|_| err(Msg::InvalidExecutablePath))
}

// ------------------------------------------------------------- git helpers

fn git_command() -> Command {
    git(&std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")))
}

struct Entry {
    origin: Vec<u8>,
    key: String,
    value: Option<Vec<u8>>,
}

impl Entry {
    fn file(&self) -> Option<PathBuf> {
        self.origin
            .strip_prefix(b"file:")
            .map(|p| PathBuf::from(OsStr::from_bytes(p)))
    }

    fn is_file(&self, path: &Path) -> bool {
        self.file().is_some_and(|p| same_file(&p, path))
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (a.canonicalize(), b.canonicalize()),
            (Ok(a), Ok(b)) if a == b
        )
}

// `--show-scope --show-origin -z` prints scope NUL origin NUL key\nvalue NUL.
fn parse_entries(out: &[u8]) -> Vec<Entry> {
    let mut parts: Vec<_> = out.split(|&b| b == 0).collect();
    parts.pop();
    parts
        .chunks_exact(3)
        .filter_map(|c| {
            let (key, value) = match c[2].iter().position(|&b| b == b'\n') {
                Some(i) => (&c[2][..i], Some(c[2][i + 1..].to_vec())),
                None => (c[2], None),
            };
            Some(Entry {
                origin: c[1].to_vec(),
                key: String::from_utf8(key.to_vec()).ok()?,
                value,
            })
        })
        .collect()
}

// Reads from `--global` or from `--file TARGET`, with or without includes.
fn config_entries(source: &[&OsStr], includes: bool, pattern: &str) -> io::Result<Vec<Entry>> {
    let mut command = git_command();
    // With GIT_CONFIG_GLOBAL set, Git expands includes even for
    // `--file ... --no-includes`. A file read names its file, so the
    // variable has no job there.
    if source.first().is_some_and(|s| *s == OsStr::new("--file")) {
        command.env_remove("GIT_CONFIG_GLOBAL");
    }
    let out = command
        .arg("config")
        .args(source)
        .args(["--show-origin", "--show-scope", "-z"])
        .arg(if includes {
            "--includes"
        } else {
            "--no-includes"
        })
        .args(["--get-regexp", pattern])
        .output()?;
    match out.status.code() {
        Some(0) => Ok(parse_entries(&out.stdout)),
        Some(1) => Ok(vec![]),
        _ => Err(err(Msg::GitConfigFailed {
            detail: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        })),
    }
}

fn find_git() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("git"))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
        })
}

// ------------------------------------------------------------------- probe

struct Probe {
    runs: bool,
    format: bool,
    note: String,
}

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Runs in a throwaway repository with an isolated config, using the same git
// as everything else. Checks that a named hook runs and that `hook list`
// prints the entry formats the coverage check parses. The user's system,
// global and environment configuration are all out of reach, and everything
// is written with `--local` inside the temporary repository.
fn run_probe() -> io::Result<Probe> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let dir = std::env::temp_dir().canonicalize()?.join(format!(
        "mac-apfs-tool-probe-{}-{}",
        std::process::id(),
        nanos.as_nanos()
    ));
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let _cleanup = Cleanup(dir.clone());
    let run = |args: &[&str]| {
        git(&dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &dir)
            .env("XDG_CONFIG_HOME", dir.join("xdg"))
            .args(args)
            .output()
    };
    let unsupported = |note: Msg| {
        Ok(Probe {
            runs: false,
            format: false,
            note: note.to_string(),
        })
    };
    for args in [
        &["init", "-q", "--template="][..],
        &["config", "--local", "hook.probe.command", ": > ran"],
        &["config", "--local", "hook.probe.event", "post-checkout"],
    ] {
        if !run(args)?.status.success() {
            return unsupported(Msg::GitRejectsNamedHooks);
        }
    }
    let hook = run(&["hook", "run", "post-checkout"])?;
    if !hook.status.success() || !dir.join("ran").exists() {
        return unsupported(Msg::GitSkipsNamedHooks);
    }
    let list = |expected: &[u8]| -> io::Result<bool> {
        let out = run(&["hook", "list", "-z", "post-checkout"])?;
        Ok(out.stdout == expected)
    };
    let mut format = list(b"probe\0")?;
    if !run(&["config", "--local", "hook.probe.enabled", "false"])?
        .status
        .success()
    {
        format = false;
    }
    format = format && list(b"disabled\tprobe\0")?;
    Ok(Probe {
        runs: true,
        format,
        note: String::new(),
    })
}

fn probe() -> &'static Probe {
    static PROBE: OnceLock<Probe> = OnceLock::new();
    PROBE.get_or_init(|| {
        run_probe().unwrap_or_else(|e| Probe {
            runs: false,
            format: false,
            note: Msg::GitUnusable {
                detail: e.to_string(),
            }
            .to_string(),
        })
    })
}

// ------------------------------------------------------------- destination

struct Destination {
    path: PathBuf,
    // The file every read and write of an action lands in: `path` itself for a
    // regular file, otherwise the end of the symlink chain (or of a symlinked
    // directory in the path).
    target: PathBuf,
}

impl Destination {
    fn resolved(&self) -> &Path {
        &self.target
    }
}

// Follows symlinks to a file that may not exist yet, like Git's lock file does.
fn resolve(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..40 {
        let Ok(meta) = fs::symlink_metadata(&current) else {
            break;
        };
        if !meta.file_type().is_symlink() {
            break;
        }
        let Ok(link) = fs::read_link(&current) else {
            break;
        };
        current = if link.is_absolute() {
            link
        } else {
            current.parent().unwrap_or(Path::new("/")).join(link)
        };
    }
    if let Ok(canonical) = current.canonicalize() {
        return canonical;
    }
    match (
        current.parent().and_then(|p| p.canonicalize().ok()),
        current.file_name(),
    ) {
        (Some(parent), Some(name)) => parent.join(name),
        _ => current,
    }
}

// Mirrors how git picks the file `git config --global` writes.
fn destination() -> io::Result<Destination> {
    let path = match env("GIT_CONFIG_GLOBAL") {
        Some(path) => PathBuf::from(path),
        None => {
            let home = PathBuf::from(env("HOME").ok_or_else(|| err(Msg::HomeNotSet))?);
            let user = home.join(".gitconfig");
            let xdg = env("XDG_CONFIG_HOME")
                .map_or_else(|| home.join(".config"), PathBuf::from)
                .join("git/config");
            if user.exists() || !xdg.exists() {
                user
            } else {
                xdg
            }
        }
    };
    let path = std::path::absolute(path)?;
    let target = resolve(&path);
    Ok(Destination { path, target })
}

// The identity of a regular file, or None when nothing is there yet. A symlink
// or any other kind of file is refused: the writes must land in a file the
// caller approved.
fn identity(path: &Path) -> io::Result<Option<(u64, u64)>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some((m.dev(), m.ino()))),
        Ok(_) => Err(err(Msg::GitConfigTargetNotRegular {
            path: path.to_path_buf(),
        })),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

// What the caller approved: the destination and the file it resolves to. It is
// resolved once, under the lock, and that file is the only one an action reads
// or writes. Every write re-checks that nothing moved underneath it.
struct Pin {
    dest: Destination,
    id: Option<(u64, u64)>,
    // The target's parent directory, opened by the first edit and held: the
    // undo of that edit goes through the same descriptor, never through a path
    // that may point somewhere else by then.
    dir: Option<File>,
    // What the last edit wrote and what it replaced, for `undo`.
    written: Option<Written>,
}

impl Pin {
    fn acquire(expected: &OsStr, expected_target: &OsStr) -> io::Result<Pin> {
        let current = destination()?;
        if current.path.as_os_str() != expected {
            return Err(err(Msg::DestinationChanged {
                expected: PathBuf::from(expected),
                now: current.path,
            }));
        }
        if current.target.as_os_str() != expected_target {
            return Err(err(Msg::TargetChanged {
                expected: PathBuf::from(expected_target),
                now: current.target,
            }));
        }
        let id = identity(&current.target)?;
        Ok(Pin {
            dest: current,
            id,
            dir: None,
            written: None,
        })
    }

    // The destination still resolves to the approved file.
    fn resolves(&self) -> io::Result<()> {
        let current = destination()?;
        if current.path != self.dest.path || current.target != self.dest.target {
            return Err(err(Msg::TargetChangedDuringOperation {
                expected: self.dest.target.clone(),
                now: current.target,
            }));
        }
        Ok(())
    }

    // Also the file itself is the one that was seen last.
    fn check(&self) -> io::Result<()> {
        self.resolves()?;
        if identity(&self.dest.target)? != self.id {
            return Err(err(Msg::ConfigFileReplacedDuringOperation {
                path: self.dest.target.clone(),
            }));
        }
        Ok(())
    }

    // One edit of the approved file, through its pinned directory: the
    // destination must still lead to it right before the rename. Returns whether
    // anything was written. The new identity is recorded.
    fn edit(&mut self, check: &Check, edit: &mut Edit) -> io::Result<bool> {
        self.check()?;
        let dir = match self.dir.take() {
            Some(dir) => dir,
            None => open_dir(&self.dest.target)?,
        };
        let result = edit_with(
            &dir,
            &self.dest.target,
            self.id,
            &|| self.resolves(),
            &|| {},
            check,
            edit,
        );
        self.dir = Some(dir);
        let written = result?;
        if let Some(written) = written {
            self.id = Some(written.id);
            self.written = Some(written);
            return Ok(true);
        }
        Ok(false)
    }

    // Puts back the exact bytes the last edit replaced, through the directory
    // held since that edit (the destination may have moved meanwhile, and the
    // file that was written is still the one to fix). Git is not asked: known
    // good prior content needs no validation. Refused, and reported, when the
    // file is no longer the one that was written, with the content written.
    fn undo(&mut self) -> io::Result<()> {
        let (Some(dir), Some(written)) = (&self.dir, self.written.take()) else {
            return Ok(());
        };
        self.id = restore_in(dir, &self.dest.target, &written)?;
        Ok(())
    }
}

// ------------------------------------------------------------ pinned writer

type Id = Option<(u64, u64)>;
type Edit<'a> = dyn FnMut(&[u8]) -> io::Result<Option<Vec<u8>>> + 'a;
// One entry of `git config --list -z`: the key and its value, if it has one.
type Item = (Vec<u8>, Option<Vec<u8>>);
// Whether the entries Git reads from the new content are exactly the old ones
// plus or minus what the edit meant to add or remove.
type Check<'a> = dyn Fn(&[Item], &[Item]) -> bool + 'a;

fn cstring(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| err(Msg::InvalidFileName))
}

fn open_at(dir: &File, name: &CStr, flags: libc::c_int, mode: u32) -> io::Result<File> {
    // SAFETY: the directory descriptor is open for the call and the name is NUL
    // terminated.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC,
            mode as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a descriptor nobody else owns.
    Ok(unsafe { File::from_raw_fd(fd) })
}

// The identity of what `name` is in the directory right now, without following
// a symlink: None when nothing is there, an error for anything but a regular
// file.
fn stat_at(dir: &File, name: &CStr) -> io::Result<Id> {
    // SAFETY: an all-zero stat is a valid value for fstatat to fill in.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid descriptor, NUL terminated name and a stat to write to.
    let rc = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            &raw mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(e)
        };
    }
    if st.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err(err(Msg::TargetNoLongerRegular));
    }
    Ok(Some((st.st_dev as u64, st.st_ino)))
}

// Takes Git's own lock (`NAME.lock`, created exclusively) and removes it again
// unless the rename took it.
struct LockFile<'a> {
    dir: &'a File,
    name: &'a CStr,
    armed: bool,
}

impl Drop for LockFile<'_> {
    fn drop(&mut self) {
        if self.armed {
            // SAFETY: valid descriptor and NUL terminated name.
            unsafe {
                libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0);
            }
        }
    }
}

// Opens a file's parent directory once, without following a symlink at its
// end, and proves that the descriptor is the directory the path names now.
fn open_dir(file: &Path) -> io::Result<File> {
    let Some(parent) = file.parent() else {
        return Err(err(Msg::InvalidConfigPath {
            path: file.to_path_buf(),
        }));
    };
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(parent)?;
    let (seen, opened) = (fs::metadata(parent)?, dir.metadata()?);
    if (seen.dev(), seen.ino()) != (opened.dev(), opened.ino()) {
        return Err(err(Msg::ConfigFileReplaced));
    }
    Ok(dir)
}

// The entries Git reads from one file, without expanding includes. With
// GIT_CONFIG_GLOBAL set Git expands them even for `--file ... --no-includes`,
// so the variable goes.
fn list_items(file: &Path) -> io::Result<Vec<Item>> {
    let out = git_command()
        .env_remove("GIT_CONFIG_GLOBAL")
        .args(["config", "--file"])
        .arg(file)
        .args(["--no-includes", "--list", "-z"])
        .output()?;
    if !out.status.success() {
        return Err(err(Msg::GitConfigFailed {
            detail: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        }));
    }
    let mut parts: Vec<_> = out.stdout.split(|&b| b == 0).collect();
    parts.pop();
    Ok(parts
        .into_iter()
        .map(|part| match part.iter().position(|&b| b == b'\n') {
            Some(i) => (part[..i].to_vec(), Some(part[i + 1..].to_vec())),
            None => (part.to_vec(), None),
        })
        .collect())
}

// Asks Git to read the old and the new content before anything is renamed. A
// copy in a private temporary directory is read, never the file itself, so the
// answer cannot depend on a path that moves. Anything that Git cannot read, or
// that does not preserve every existing key and value, is refused.
fn validate(old: &[u8], new: &[u8], check: &Check) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let dir = std::env::temp_dir().canonicalize()?.join(format!(
        "mac-apfs-tool-config-{}-{}-{}",
        std::process::id(),
        nanos.as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let _cleanup = Cleanup(dir.clone());
    let (old_file, new_file) = (dir.join("old"), dir.join("new"));
    fs::write(&old_file, old)?;
    fs::write(&new_file, new)?;
    if check(&list_items(&old_file)?, &list_items(&new_file)?) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            Msg::ConfigDropsKeys,
        ))
    }
}

// The entry an edit adds: one `include.path` with this value, after all others.
fn appends(path: &Path) -> impl Fn(&[Item], &[Item]) -> bool + use<> {
    let added: Item = (
        b"include.path".to_vec(),
        Some(path.as_os_str().as_bytes().to_vec()),
    );
    move |old, new| {
        new.len() == old.len() + 1 && new[..old.len()] == *old && new[old.len()] == added
    }
}

// The entries an edit removes: any number of `include.path` with this value and
// nothing else, the rest in the same order.
fn removes(path: &Path) -> impl Fn(&[Item], &[Item]) -> bool + use<> {
    let gone: Item = (
        b"include.path".to_vec(),
        Some(path.as_os_str().as_bytes().to_vec()),
    );
    move |old, new| {
        let mut rest = new.iter().peekable();
        for item in old {
            if rest.peek() == Some(&item) {
                rest.next();
            } else if *item != gone {
                return false;
            }
        }
        rest.next().is_none()
    }
}

// The entries an edit removes, all of them: no `include.path` with this value is
// left and everything else is the same, in the same order. An edit that cannot
// get there is refused before anything is written.
fn removes_all(path: &Path) -> impl Fn(&[Item], &[Item]) -> bool + use<> {
    let gone: Item = (
        b"include.path".to_vec(),
        Some(path.as_os_str().as_bytes().to_vec()),
    );
    move |old, new| new.iter().eq(old.iter().filter(|item| **item != gone))
}

// The identity of the file that was written, for the unit tests.
#[cfg(test)]
fn edit_in(
    dir: &File,
    file: &Path,
    id: Id,
    valid: &dyn Fn() -> io::Result<()>,
    between: &dyn Fn(),
    check: &Check,
    edit: &mut Edit,
) -> io::Result<Id> {
    Ok(edit_with(dir, file, id, valid, between, check, edit)?.map(|w| w.id))
}

// What one write left behind: enough to put the file back exactly as it was,
// without asking Git anything.
struct Written {
    // The identity of the file that was written.
    id: (u64, u64),
    // What it held before (None: the file did not exist) and its mode.
    original: Option<(Vec<u8>, u32)>,
    // What was written.
    content: Vec<u8>,
}

// Edits one approved file without ever writing through a path that can be
// retargeted. The parent directory is opened once by the caller (no symlink at
// its end, see `open_dir`) and every later step is relative to that descriptor: Git's lock
// file is taken exclusively, the file is read by name without following a
// symlink and must still be the one that was approved, and `edit` gets the old
// content and returns the new one, or None when nothing has to change. Git must
// read both, and `check` must accept the entries of the two, before the new
// content goes to the lock file. Only after `valid` (the destination still leads
// here) and a last identity check does the lock file replace the file in the
// same directory. Any failure removes the lock file and leaves the file as it
// was. Returns what was written (its identity and the bytes before and after),
// None when nothing had to change. `between` runs after the new content is on
// disk, before the last checks; tests use it to move things at the worst moment.
// `dir` is the descriptor `open_dir` returned and the caller keeps, so that an
// undo reaches the directory that was edited, whatever the path leads to now.
fn edit_with(
    dir: &File,
    file: &Path,
    id: Id,
    valid: &dyn Fn() -> io::Result<()>,
    between: &dyn Fn(),
    check: &Check,
    edit: &mut Edit,
) -> io::Result<Option<Written>> {
    let Some(base) = file.file_name() else {
        return Err(err(Msg::InvalidConfigPath {
            path: file.to_path_buf(),
        }));
    };
    valid()?;
    let name = cstring(base.as_bytes())?;
    let mut lock_bytes = base.as_bytes().to_vec();
    lock_bytes.extend_from_slice(b".lock");
    let lock_name = cstring(&lock_bytes)?;
    // A new file gets the default permissions; an existing one keeps its own.
    let create_mode = if id.is_some() { 0o600 } else { 0o666 };
    let mut lock = open_at(
        dir,
        &lock_name,
        libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY | libc::O_NOFOLLOW,
        create_mode,
    )
    .map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            err(Msg::ConfigLockHeld {
                lock: String::from_utf8_lossy(lock_name.as_bytes()).into_owned(),
                file: file.to_path_buf(),
            })
        } else {
            e
        }
    })?;
    let mut guard = LockFile {
        dir,
        name: &lock_name,
        armed: true,
    };
    let (old, mode) = match open_at(
        dir,
        &name,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        0,
    ) {
        Ok(current) => {
            let meta = current.metadata()?;
            if !meta.is_file() || id != Some((meta.dev(), meta.ino())) {
                return Err(err(Msg::ConfigFileReplaced));
            }
            let mut data = Vec::new();
            current.take(CONFIG_CAP + 1).read_to_end(&mut data)?;
            if data.len() as u64 > CONFIG_CAP {
                return Err(err(Msg::ConfigTooLarge {
                    file: file.to_path_buf(),
                }));
            }
            (data, Some(meta.mode() & 0o7777))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound && id.is_none() => (Vec::new(), None),
        Err(_) => return Err(err(Msg::ConfigFileReplaced)),
    };
    let Some(new) = edit(&old)? else {
        return Ok(None);
    };
    validate(&old, &new, check)?;
    let original = mode.map(|mode| (old, mode));
    if let Some(mode) = mode {
        lock.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    lock.write_all(&new)?;
    lock.sync_all()?;
    drop(lock);
    between();
    valid()?;
    if stat_at(dir, &name)? != id {
        return Err(err(Msg::ConfigFileReplaced));
    }
    // SAFETY: valid descriptor and NUL terminated names, both in the directory.
    let renamed = unsafe {
        libc::renameat(
            dir.as_raw_fd(),
            lock_name.as_ptr(),
            dir.as_raw_fd(),
            name.as_ptr(),
        )
    };
    if renamed != 0 {
        return Err(io::Error::last_os_error());
    }
    guard.armed = false;
    let _ = dir.sync_all();
    let id = stat_at(dir, &name)?.ok_or_else(|| err(Msg::ConfigFileReplaced))?;
    Ok(Some(Written {
        id,
        original,
        content: new,
    }))
}

// Undoes a write by putting back the bytes it replaced, through the directory
// descriptor kept since then. The lock is taken like for any edit, and the file
// must still be the one that was written, holding what was written: a file that
// changed since (a user, Git, another tool) is refused and left alone. The
// prior content was in the file before and needs no validation, so this works
// when Git does not. A file that did not exist is removed again. Returns the
// identity of the restored file.
//
// The file keeps the mode it has now: a permission the user tightened since
// the write is not loosened by the undo. The content and identity are checked
// again right before the rename or unlink, which narrows (as Git's own lock
// and rename do, it cannot close) the window for an editor saving in place.
fn restore_in(dir: &File, file: &Path, written: &Written) -> io::Result<Id> {
    let Some(base) = file.file_name() else {
        return Err(err(Msg::InvalidConfigPath {
            path: file.to_path_buf(),
        }));
    };
    let name = cstring(base.as_bytes())?;
    let mut lock_bytes = base.as_bytes().to_vec();
    lock_bytes.extend_from_slice(b".lock");
    let lock_name = cstring(&lock_bytes)?;
    let mut lock = open_at(
        dir,
        &lock_name,
        libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY | libc::O_NOFOLLOW,
        0o600,
    )
    .map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            err(Msg::ConfigLockHeldOnUndo {
                lock: String::from_utf8_lossy(lock_name.as_bytes()).into_owned(),
                file: file.to_path_buf(),
            })
        } else {
            e
        }
    })?;
    let mut guard = LockFile {
        dir,
        name: &lock_name,
        armed: true,
    };
    let current = open_at(
        dir,
        &name,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        0,
    )
    .map_err(|_| err(Msg::ConfigFileReplaced))?;
    let meta = current.metadata()?;
    if !meta.is_file() || written.id != (meta.dev(), meta.ino()) {
        return Err(err(Msg::ConfigFileReplaced));
    }
    let changed = || {
        err(Msg::ChangedAfterOurEdit {
            file: file.to_path_buf(),
        })
    };
    // Reads from the start through the open descriptor, so the same inode is
    // compared each time.
    let unchanged = || -> io::Result<bool> {
        let mut data = vec![0u8; written.content.len() + 1];
        let mut n = 0;
        while n < data.len() {
            let read = current.read_at(&mut data[n..], n as u64)?;
            if read == 0 {
                break;
            }
            n += read;
        }
        Ok(data[..n] == written.content[..])
    };
    if !unchanged()? {
        return Err(changed());
    }
    let Some((original, _)) = &written.original else {
        if !unchanged()? {
            return Err(changed());
        }
        if stat_at(dir, &name)? != Some(written.id) {
            return Err(err(Msg::ConfigFileReplaced));
        }
        // SAFETY: valid descriptor and NUL terminated name, in the directory.
        if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let _ = dir.sync_all();
        return Ok(None);
    };
    let mode = meta.permissions().mode() & 0o7777;
    lock.set_permissions(fs::Permissions::from_mode(mode))?;
    lock.write_all(original)?;
    lock.sync_all()?;
    drop(lock);
    // Slowest check first; the pathname identity last, right before the rename.
    if !unchanged()? || current.metadata()?.permissions().mode() & 0o7777 != mode {
        return Err(changed());
    }
    if stat_at(dir, &name)? != Some(written.id) {
        return Err(err(Msg::ConfigFileReplaced));
    }
    // SAFETY: valid descriptor and NUL terminated names, both in the directory.
    let renamed = unsafe {
        libc::renameat(
            dir.as_raw_fd(),
            lock_name.as_ptr(),
            dir.as_raw_fd(),
            name.as_ptr(),
        )
    };
    if renamed != 0 {
        return Err(io::Error::last_os_error());
    }
    guard.armed = false;
    let _ = dir.sync_all();
    stat_at(dir, &name)?
        .map(Some)
        .ok_or_else(|| err(Msg::ConfigFileReplaced))
}

// A config value in Git's quoting, from raw bytes.
fn quote_bytes(value: &[u8]) -> Vec<u8> {
    let mut out = vec![b'"'];
    for &b in value {
        match b {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'"' => out.extend_from_slice(b"\\\""),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\t' => out.extend_from_slice(b"\\t"),
            _ => out.push(b),
        }
    }
    out.push(b'"');
    out
}

// The exact text one registration owns: a section of its own at the end of the
// file, with a comment line that tells what it is.
fn include_block(comment: &str, path: &Path) -> Vec<u8> {
    let mut block = format!("[include]\n\t{comment}\n\tpath = ").into_bytes();
    block.extend(quote_bytes(path.as_os_str().as_bytes()));
    block.push(b'\n');
    block
}

// Whether the last line is continued on the next one: an odd run of backslashes
// right before the final line end. Git joins whatever comes next to that line.
fn ends_in_continuation(data: &[u8]) -> bool {
    let mut end = data.len();
    if data.ends_with(b"\n") {
        end -= 1;
        if data[..end].ends_with(b"\r") {
            end -= 1;
        }
    }
    data[..end]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count()
        % 2
        == 1
}

// The old content, a line end if it lacks one, an empty line if its last line
// is continued (the block would otherwise become part of that value), then the
// block.
fn append_block(old: &[u8], block: &[u8]) -> Vec<u8> {
    let mut data = old.to_vec();
    if !data.is_empty() && !data.ends_with(b"\n") {
        data.push(b'\n');
    }
    if ends_in_continuation(&data) {
        data.push(b'\n');
    }
    data.extend_from_slice(block);
    data
}

// A config value the way Git reads it from the text after `=`: quotes group,
// `\n`, `\t`, `\b`, `\\` and `\"` escape, an unquoted `#` or `;` starts a
// comment and unquoted trailing blanks go. None for anything else (a line
// continuation, an unknown escape, an open quote).
fn config_value(text: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut quoted, mut keep) = (Vec::new(), false, 0);
    let mut bytes = text.iter().copied();
    while let Some(b) = bytes.next() {
        match b {
            b'\n' => break,
            b'\r' => {}
            b'\\' => {
                out.push(match bytes.next()? {
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'b' => 8,
                    b @ (b'\\' | b'"') => b,
                    _ => return None,
                });
                keep = out.len();
            }
            b'"' => {
                quoted = !quoted;
                keep = out.len();
            }
            b'#' | b';' if !quoted => break,
            b => {
                out.push(b);
                if quoted || !b.is_ascii_whitespace() {
                    keep = out.len();
                }
            }
        }
    }
    if quoted {
        return None;
    }
    out.truncate(keep);
    Some(out)
}

// The content without any plain `path = VALUE` line, in an `[include]` section,
// whose value is exactly `path`, however it is quoted, and how many there were.
// What Git would read differently (a continued value, a key on the header's own
// line) is left alone.
fn strip_plain_includes(data: &[u8], path: &Path) -> (Vec<u8>, usize) {
    let wanted = path.as_os_str().as_bytes();
    let (mut out, mut found, mut in_include) = (Vec::with_capacity(data.len()), 0, false);
    for line in data.split_inclusive(|&b| b == b'\n') {
        let text = line.trim_ascii_start();
        if text.starts_with(b"[") {
            let name = text[1..].split(|&b| b == b']').next().unwrap_or_default();
            in_include = name.trim_ascii().eq_ignore_ascii_case(b"include");
        } else if in_include
            && let Some(rest) = text.get(..4).filter(|k| k.eq_ignore_ascii_case(b"path"))
            && let Some(value) = text[rest.len()..].trim_ascii_start().strip_prefix(b"=")
            && config_value(value.trim_ascii_start()).as_deref() == Some(wanted)
        {
            found += 1;
            continue;
        }
        out.extend_from_slice(line);
    }
    (out, found)
}

// Whether what follows a block still belongs to the block's section: the next
// line that is not blank or a comment is a key, not a new section (or nothing).
fn section_continues(rest: &[u8]) -> bool {
    for line in rest.split(|&b| b == b'\n') {
        let line = line.trim_ascii_start();
        if line.is_empty() || line.starts_with(b"#") || line.starts_with(b";") {
            continue;
        }
        return !line.starts_with(b"[");
    }
    false
}

// The content without any copy of the block (each starting a line), and how
// many copies there were. Keys someone added under the block's `[include]` stay
// where they are: then only the comment and the path go and the header stays.
fn strip_blocks(data: &[u8], block: &[u8]) -> (Vec<u8>, usize) {
    let header_end = block.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut out = Vec::with_capacity(data.len());
    let mut found = 0;
    let mut at = 0;
    while at < data.len() {
        if data[at..].starts_with(block) && (at == 0 || data[at - 1] == b'\n') {
            found += 1;
            let keep = if section_continues(&data[at + block.len()..]) {
                header_end
            } else {
                0
            };
            out.extend_from_slice(&block[..keep]);
            at += block.len();
        } else {
            out.push(data[at]);
            at += 1;
        }
    }
    (out, found)
}

// The destination must never be the fragment itself or anything in the data
// directory: the fragment is rewritten, and including a file in
// itself loops.
fn alias_reason(dest: &Destination) -> io::Result<Option<Msg>> {
    let fragment = fragment_path()?;
    let raw = data_dir()?;
    let canonical = fragment.parent().map(Path::to_path_buf).unwrap_or_default();
    for path in [dest.path.as_path(), dest.resolved()] {
        if same_file(path, &fragment) || path.starts_with(&canonical) || path.starts_with(&raw) {
            return Ok(Some(Msg::AliasIsFragment));
        }
    }
    if let (Ok(a), Ok(b)) = (fs::metadata(dest.resolved()), fs::metadata(&fragment))
        && a.dev() == b.dev()
        && a.ino() == b.ino()
    {
        return Ok(Some(Msg::AliasLinksFragment));
    }
    Ok(None)
}

fn refuse_alias(dest: &Destination) -> io::Result<()> {
    match alias_reason(dest)? {
        Some(reason) => Err(err(Msg::Unchanged {
            reason: reason.to_string(),
        })),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------- fragment

enum Fragment {
    Absent,
    Ours(Vec<u8>),
    Foreign(Msg),
}

// The file at the fragment path is ours when it is a regular single-link file
// that either starts with our header or is the registered fragment.
fn inspect_fragment(fragment: &Path, registered: bool) -> io::Result<Fragment> {
    match fs::symlink_metadata(fragment) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Fragment::Absent),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() || m.nlink() != 1 => {
            return Ok(Fragment::Foreign(Msg::ForeignNotRegular));
        }
        Ok(_) => {}
    }
    let Ok(data) = read_owned(fragment, FRAGMENT_CAP) else {
        return Ok(Fragment::Foreign(Msg::ForeignUnreadable));
    };
    if registered || data.starts_with(HEADER.as_bytes()) {
        Ok(Fragment::Ours(data))
    } else {
        Ok(Fragment::Foreign(Msg::ForeignNotOurs))
    }
}

// Rewrites the fragment, or refuses to replace a file that is not ours.
fn write_fragment(dir: &Path, text: &str, registered: bool) -> io::Result<Option<Vec<u8>>> {
    let previous = match inspect_fragment(&dir.join(FRAGMENT), registered)? {
        Fragment::Absent => None,
        Fragment::Ours(data) => Some(data),
        Fragment::Foreign(why) => {
            return Err(err(Msg::FragmentForeignRefused {
                why: why.to_string(),
            }));
        }
    };
    write_atomic(dir, FRAGMENT, text.as_bytes())?;
    Ok(previous)
}

fn restore_fragment(dir: &Path, previous: Option<Vec<u8>>) {
    let _ = match previous {
        Some(data) => write_atomic(dir, FRAGMENT, &data),
        None => fs::remove_file(dir.join(FRAGMENT)),
    };
}

// ------------------------------------------------------------------- state

#[derive(Serialize)]
struct Status {
    state: &'static str,
    reasons: Vec<String>,
    name: Option<String>,
    destination: PathBuf,
    destination_target: PathBuf,
    fragment: PathBuf,
    git_path: Option<PathBuf>,
    git_version: Option<String>,
    executable: String,
}

struct Facts {
    // Direct include.path entries for the fragment in the destination file.
    direct: usize,
    // Other `include.path` or `includeIf.*.path` entries there that point at the
    // fragment, by its path or by file identity (a link, a relative path).
    aliases: usize,
    // Git could not read the effective global configuration, for a reason that
    // is not the fragment.
    effective_error: Option<String>,
    // Keys that come from the fragment are present, by whatever route.
    indirect: bool,
    // Git cannot expand the includes because of the fragment.
    broken: bool,
    enabled: bool,
    fragment: Option<Vec<u8>>,
    conflicts: Vec<String>,
    notes: Vec<String>,
    // Git could not be asked at all.
    git_error: Option<String>,
}

fn push_once(reasons: &mut Vec<String>, reason: String) {
    if !reasons.contains(&reason) {
        reasons.push(reason);
    }
}

// Git's own reading of a boolean. A value it cannot parse leaves the hook on.
fn effective_enabled(key: &str) -> io::Result<bool> {
    let out = git_command()
        .args([
            "config",
            "--global",
            "--includes",
            "--type=bool",
            "--get",
            key,
        ])
        .output()?;
    Ok(!(out.status.success() && out.stdout.trim_ascii() == b"false"))
}

// Every include in the destination file, with or without a condition.
const INCLUDES: &str = r"^(include|includeif\..*)\.path$";

// Whether an include value names the fragment's file: the same file, however
// it is spelled (`~`, a relative path, a symlink).
fn refers_to(value: &[u8], dest: &Destination, fragment: &Path) -> bool {
    let Ok(wanted) = fs::metadata(fragment) else {
        return false;
    };
    let value = Path::new(OsStr::from_bytes(value));
    let mut candidates = vec![];
    if let Ok(rest) = value.strip_prefix("~") {
        candidates.extend(env("HOME").map(|home| PathBuf::from(home).join(rest)));
    } else if value.is_absolute() {
        candidates.push(value.to_path_buf());
    } else {
        for base in [dest.path.parent(), dest.target.parent()]
            .into_iter()
            .flatten()
        {
            candidates.push(base.join(value));
        }
    }
    candidates
        .iter()
        .any(|c| fs::metadata(c).is_ok_and(|m| m.dev() == wanted.dev() && m.ino() == wanted.ino()))
}

// Whether a Git error message names the fragment, by its path or by any path
// that is the same file (an alias through which another file includes it).
fn names_fragment(message: &str, fragment: &Path) -> bool {
    if message.contains(fragment.to_string_lossy().as_ref()) {
        return true;
    }
    let Ok(wanted) = fs::metadata(fragment) else {
        return false;
    };
    let same = |path: &str| {
        fs::metadata(path.trim()).is_ok_and(|m| m.dev() == wanted.dev() && m.ino() == wanted.ino())
    };
    message.lines().any(|line| {
        line.split_once(" in file ")
            .is_some_and(|(_, path)| same(path))
            || line
                .split('\'')
                .enumerate()
                .any(|(i, piece)| i % 2 == 1 && same(piece))
    })
}

fn gather(
    dest: &Destination,
    fragment: &Path,
    name: Option<&str>,
    facts: &mut Facts,
) -> io::Result<()> {
    let target = dest.resolved();
    // Only the destination file itself, without expanding includes, so that a
    // broken fragment cannot hide its registration.
    let includes = if target.exists() {
        config_entries(&[OsStr::new("--file"), target.as_os_str()], false, INCLUDES)?
    } else {
        vec![]
    };
    let wanted = fragment.as_os_str().as_bytes();
    for entry in &includes {
        let Some(value) = entry.value.as_deref() else {
            continue;
        };
        if entry.key == "include.path" && value == wanted {
            facts.direct += 1;
        } else if value == wanted || refers_to(value, dest, fragment) {
            facts.aliases += 1;
        }
    }
    if facts.direct > 1 {
        push_once(&mut facts.conflicts, Msg::IncludeAppearsTwice.to_string());
    }
    if facts.aliases > 0 {
        push_once(
            &mut facts.conflicts,
            Msg::OtherIncludeEntry {
                target: shown(target),
            }
            .to_string(),
        );
    }
    let all = match config_entries(&[OsStr::new("--global")], true, ENTRIES) {
        Ok(all) => all,
        Err(e) if names_fragment(&e.to_string(), fragment) => {
            facts.broken = true;
            if facts.direct == 0 {
                facts.indirect = true;
                push_once(
                    &mut facts.conflicts,
                    Msg::FragmentReachedUnreadable.to_string(),
                );
            } else {
                facts.notes.push(
                    Msg::GitCannotReadFragment {
                        detail: e.to_string(),
                    }
                    .to_string(),
                );
            }
            return Ok(());
        }
        Err(e) if matches!(msg::message(&e), Some(Msg::GitConfigFailed { .. })) => {
            facts.effective_error = Some(e.to_string());
            push_once(
                &mut facts.conflicts,
                Msg::GitCannotReadGlobal {
                    detail: e.to_string(),
                }
                .to_string(),
            );
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let prefix = name.map(|n| format!("hook.{n}."));
    let legacy = format!("hook.{LEGACY_NAME}.");
    let mut routes: HashMap<&str, usize> = HashMap::new();
    let mut has_enabled = false;
    for entry in &all {
        let ours = prefix.as_ref().is_some_and(|p| entry.key.starts_with(p));
        let old = entry.key.starts_with(&legacy);
        if !ours && !old {
            continue;
        }
        if entry.is_file(fragment) {
            facts.indirect = true;
            // `event` legitimately holds two values; `command` is single.
            if ours && entry.key.ends_with(".command") {
                *routes.entry(entry.key.as_str()).or_default() += 1;
            }
            continue;
        }
        if old {
            push_once(
                &mut facts.conflicts,
                Msg::LegacyHook {
                    name: LEGACY_NAME.to_owned(),
                    origin: String::from_utf8_lossy(&entry.origin).into_owned(),
                    key: entry.key.clone(),
                }
                .to_string(),
            );
        } else if prefix
            .as_ref()
            .is_some_and(|p| &entry.key[p.len()..] == "enabled")
        {
            has_enabled = true;
        } else {
            push_once(
                &mut facts.conflicts,
                Msg::ForeignKey {
                    key: entry.key.clone(),
                    origin: String::from_utf8_lossy(&entry.origin).into_owned(),
                }
                .to_string(),
            );
        }
    }
    if routes.values().any(|&n| n > 1) {
        push_once(
            &mut facts.conflicts,
            Msg::FragmentIncludedByManyRoutes.to_string(),
        );
    }
    if facts.direct == 0 && facts.indirect {
        push_once(
            &mut facts.conflicts,
            Msg::FragmentReachedByOther.to_string(),
        );
    }
    if has_enabled && let Some(name) = name {
        facts.enabled = effective_enabled(&format!("hook.{name}.enabled"))?;
    }
    Ok(())
}

fn read_state(dest: &Destination) -> io::Result<(Status, Facts)> {
    let fragment = fragment_path()?;
    let exe = executable()?;
    let git_version = git_command()
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let mut facts = Facts {
        direct: 0,
        aliases: 0,
        effective_error: None,
        indirect: false,
        broken: false,
        enabled: true,
        fragment: None,
        conflicts: vec![],
        notes: vec![],
        git_error: None,
    };
    let name = match hook_name(&data_dir()?, false) {
        Ok(name) => name,
        Err(e) => {
            facts.conflicts.push(e.to_string());
            None
        }
    };
    let alias = alias_reason(dest)?;
    let probe = probe();
    let aliased = alias.is_some();
    if let Some(reason) = alias {
        facts.conflicts.push(reason.to_string());
    } else if let Err(e) = gather(dest, &fragment, name.as_deref(), &mut facts) {
        if probe.runs {
            return Err(e);
        }
        facts.git_error = Some(e.to_string());
    }
    if facts.git_error.is_none() && !aliased {
        match inspect_fragment(&fragment, facts.direct > 0)? {
            Fragment::Absent => {}
            Fragment::Ours(data) => facts.fragment = Some(data),
            Fragment::Foreign(why) => facts.conflicts.push(
                Msg::FragmentForeignConflict {
                    why: why.to_string(),
                }
                .to_string(),
            ),
        }
    }
    let current = name.as_ref().map(|n| fragment_text(n, &exe));
    let mut reasons = Vec::new();
    let state = if !probe.runs {
        reasons.push(probe.note.clone());
        "unsupported"
    } else if !facts.conflicts.is_empty() {
        "conflict"
    } else if facts.direct == 0 {
        "missing"
    } else if facts.broken
        || current.is_none()
        || facts.fragment.as_deref() != current.as_deref().map(str::as_bytes)
    {
        if !facts.broken {
            facts.notes.push(Msg::FragmentStale.to_string());
        }
        "stale"
    } else if !facts.enabled {
        "disabled"
    } else {
        "installed"
    };
    reasons.extend(facts.conflicts.iter().cloned());
    reasons.extend(facts.notes.iter().cloned());
    let status = Status {
        state,
        reasons,
        name,
        destination: dest.path.clone(),
        destination_target: dest.target.clone(),
        fragment,
        git_path: find_git(),
        git_version,
        executable: exe,
    };
    Ok((status, facts))
}

fn print(status: &Status) -> io::Result<()> {
    println!("{}", serde_json::to_string(status)?);
    Ok(())
}

// A state read that could not use Git must not look like "nothing to do".
fn require_git(facts: &Facts) -> io::Result<()> {
    match &facts.git_error {
        Some(e) => Err(err(Msg::GitUnusable { detail: e.clone() })),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------- commands

fn install(expected: &OsStr, expected_target: &OsStr) -> io::Result<()> {
    Pin::acquire(expected, expected_target)?;
    let dir = ensure_data_dir()?;
    let _lock = app_lock(&dir)?;
    // Resolved once, under the lock. This file is the only one read or written.
    let mut pin = Pin::acquire(expected, expected_target)?;
    refuse_alias(&pin.dest)?;
    let name = hook_name(&dir, true)?.ok_or_else(|| err(Msg::CannotCreateHookId))?;
    let (before, facts) = read_state(&pin.dest)?;
    if matches!(before.state, "unsupported" | "conflict") {
        return Err(err(Msg::CannotInstall {
            state: before.state.to_owned(),
            reasons: before.reasons.join("; "),
        }));
    }
    let fragment = dir.join(FRAGMENT);
    let previous = write_fragment(
        &dir,
        &fragment_text(&name, &executable()?),
        facts.direct > 0,
    )?;
    let added = facts.direct == 0;
    let block = include_block(GLOBAL_COMMENT, &fragment);
    let included = if added {
        pin.edit(&appends(&fragment), &mut |old| {
            Ok(Some(append_block(old, &block)))
        })
        .map(|_| ())
    } else {
        Ok(())
    };
    // The state is read from the approved file, and the destination must still
    // lead to it when the answer comes back.
    let after = included
        .and_then(|()| read_state(&pin.dest))
        .and_then(|(after, _)| pin.check().map(|()| after));
    match after {
        Ok(after) if matches!(after.state, "installed" | "disabled") => print(&after),
        other => {
            // The exact bytes the edit replaced go back, without asking Git.
            let undone = if added { pin.undo() } else { Ok(()) };
            restore_fragment(&dir, previous);
            let failure = match other {
                Ok(after) => Msg::HookStateAfterInstall {
                    state: after.state.to_owned(),
                    reasons: after.reasons.join("; "),
                }
                .to_string(),
                Err(e) => e.to_string(),
            };
            Err(match undone {
                Ok(()) => io::Error::other(failure),
                Err(e) => err(Msg::UndoFailed {
                    failure,
                    target: shown(&pin.dest.target),
                    cause: e.to_string(),
                }),
            })
        }
    }
}

// What removal leaves in the fragment: its header and nothing else, so that a
// route to it that is still around (an includeIf, a link) reaches no hook.
fn inert_fragment(dir: &Path) -> io::Result<()> {
    write_atomic(dir, FRAGMENT, HEADER.as_bytes())
}

fn remove(expected: &OsStr, expected_target: &OsStr) -> io::Result<()> {
    Pin::acquire(expected, expected_target)?;
    let dir = ensure_data_dir()?;
    let _lock = app_lock(&dir)?;
    let mut pin = Pin::acquire(expected, expected_target)?;
    refuse_alias(&pin.dest)?;
    let (before, facts) = read_state(&pin.dest)?;
    require_git(&facts)?;
    let mut kept = false;
    if facts.direct == 0 && facts.indirect {
        return Err(err(Msg::FragmentReachedRemoveManually));
    }
    if facts.direct > 0 {
        // Only the block the app wrote goes. An include the user edited or
        // wrote by hand is theirs: change nothing and say so.
        let block = include_block(GLOBAL_COMMENT, &before.fragment);
        let direct = facts.direct;
        pin.edit(&removes(&before.fragment), &mut |old| {
            let (rest, found) = strip_blocks(old, &block);
            if found == 0 || direct > found {
                return Err(err(Msg::IncludeNotOurBlock {
                    target: shown(&before.destination_target),
                }));
            }
            Ok(Some(rest))
        })?;
        let (_, after) = read_state(&pin.dest)?;
        pin.check()?;
        if after.direct != 0 {
            return Err(err(Msg::IncludeStillPresent));
        }
        // The fragment is never deleted: another route to it may exist, and a
        // file with no hook in it is harmless there. It is rewritten only when
        // it carries our header: a file without it is somebody else's, maybe
        // with real settings that another config still includes.
        match inspect_fragment(&before.fragment, false)? {
            Fragment::Ours(_) => inert_fragment(&dir)?,
            Fragment::Foreign(_) => kept = true,
            Fragment::Absent => {}
        }
    }
    let (mut status, _) = read_state(&pin.dest)?;
    if kept {
        push_once(&mut status.reasons, Msg::HookFileKept.to_string());
    }
    print(&status)
}

fn repair() -> io::Result<()> {
    let dir = ensure_data_dir()?;
    let _lock = app_lock(&dir)?;
    let dest = destination()?;
    refuse_alias(&dest)?;
    let (_, facts) = read_state(&dest)?;
    require_git(&facts)?;
    if facts.direct == 0 {
        return Err(err(Msg::NotInstalledUnchanged));
    }
    let name = hook_name(&dir, true)?.ok_or_else(|| err(Msg::CannotCreateHookId))?;
    write_fragment(&dir, &fragment_text(&name, &executable()?), true)?;
    print(&read_state(&dest)?.0)
}

fn local_includes(root: &Path, path: &Path) -> io::Result<bool> {
    let out = git(root)
        .args([
            "config",
            "--local",
            "--fixed-value",
            "--get",
            "include.path",
        ])
        .arg(path)
        .output()?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(err(Msg::GitConfigFailed {
            detail: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        })),
    }
}

// Writes the app-owned exclusion file when it is absent or differs. It is never
// deleted: an include that still points at it must keep working. A file that is
// there and does not carry our header is somebody else's and is left alone.
fn ensure_exclusion_file(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let file = format!("exclude-{name}.gitconfig");
    let path = dir.join(&file);
    let text = exclusion_text(name);
    match fs::symlink_metadata(&path) {
        Ok(m) if !m.is_file() || m.nlink() != 1 => {
            return Err(err(Msg::UnsafeFileType {
                path: path.to_path_buf(),
            }));
        }
        Ok(_) => {
            let current = read_owned(&path, FRAGMENT_CAP)?;
            if current == text.as_bytes() {
                return Ok(path);
            }
            if !current.starts_with(EXCLUDE_HEADER.as_bytes()) {
                return Err(err(Msg::ExclusionFileNotOurs { path }));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    write_atomic(dir, &file, text.as_bytes())?;
    Ok(path)
}

// The file `git config --local` writes, resolved the way Git's lock file does.
fn local_config(repo: &repo::Repository) -> PathBuf {
    resolve(&repo.common.join("config"))
}

// The repository's local configuration, edited through the pinned writer. The
// parent directory is opened by the first edit and held, so that an undo of that
// edit goes through the same descriptor.
struct Local {
    config: PathBuf,
    id: Id,
    dir: Option<File>,
    written: Option<Written>,
}

impl Local {
    fn new(config: PathBuf) -> io::Result<Local> {
        let id = identity(&config)?;
        Ok(Local {
            config,
            id,
            dir: None,
            written: None,
        })
    }

    fn edit(&mut self, check: &Check, edit: &mut Edit) -> io::Result<Id> {
        let dir = match self.dir.take() {
            Some(dir) => dir,
            None => open_dir(&self.config)?,
        };
        let config = &self.config;
        let result = edit_with(
            &dir,
            config,
            self.id,
            &|| {
                if resolve(config) == *config {
                    Ok(())
                } else {
                    Err(err(Msg::LocalConfigChanged))
                }
            },
            &|| {},
            check,
            edit,
        );
        self.dir = Some(dir);
        let written = result?;
        let id = written.as_ref().map(|w| w.id);
        if written.is_some() {
            self.id = id;
            self.written = written;
        }
        Ok(id)
    }

    // Puts back the exact bytes the last edit replaced, through the held
    // directory and without asking Git. Refused when the file changed since.
    fn undo(&mut self) -> io::Result<()> {
        let (Some(dir), Some(written)) = (&self.dir, self.written.take()) else {
            return Ok(());
        };
        self.id = restore_in(dir, &self.config, &written)?;
        Ok(())
    }
}

// Whether the exclusion is in force now. Only a clear answer is a success: the
// hook still running (`covered`, `stale`) or an answer that could not be had
// (`unknown`, a failed read) is not. `partial` is: some worktree is meant to
// keep it on and the app keeps its marker.
fn verify(repo: &repo::Repository, path: &Path, roots: &[PathBuf]) -> Result<(), Msg> {
    if !matches!(local_includes(&repo.trees[0].path, path), Ok(true)) {
        return Err(Msg::ExclusionUnverified);
    }
    match coverage(roots) {
        "covered" | "stale" => Err(Msg::LocalSettingKeepsHook),
        "unknown" => Err(Msg::ExclusionUnverified),
        _ => Ok(()),
    }
}

// Disables the hook for this repository through an include of an app-owned
// file, so `hook.<name>.enabled` in the user's own configuration is never
// written, overwritten or deleted. The include is a section of its own at the
// end of the local configuration, so that it follows the user's own settings
// there. When something with a higher priority still keeps the hook on in every
// worktree, or the result cannot be confirmed, the include is taken out again
// and the call fails. An include that was there before the call is not ours to
// take out: it is verified the same way and left in place.
fn exclude(repo: &repo::Repository, dir: &Path, name: &str, roots: &[PathBuf]) -> io::Result<()> {
    let root = &repo.trees[0].path;
    let path = ensure_exclusion_file(dir, name)?;
    if local_includes(root, &path)? {
        return verify(repo, &path, roots).map_err(err);
    }
    let block = include_block(EXCLUDE_COMMENT, &path);
    let mut local = Local::new(local_config(repo))?;
    local.edit(&appends(&path), &mut |old| {
        Ok(Some(append_block(old, &block)))
    })?;
    if let Err(message) = verify(repo, &path, roots) {
        let undone = local.undo();
        return Err(match undone {
            Ok(()) => err(message),
            Err(e) => err(Msg::ExcludeUndoFailed {
                message: message.to_string(),
                cause: e.to_string(),
            }),
        });
    }
    Ok(())
}

// Removes every copy of the include `exclude` added, the exact block and any
// plain `include.path` line with that value, in one pinned edit of the local
// configuration (no write through Git), then proves none is left.
fn include(repo: &repo::Repository, dir: &Path, name: &str) -> io::Result<()> {
    let root = &repo.trees[0].path;
    let path = exclusion_path(dir, name);
    let block = include_block(EXCLUDE_COMMENT, &path);
    let config = local_config(repo);
    // Whatever the line-based edit cannot reach (a key on the section header's
    // own line, a continued value, a file Git reads differently) makes the new
    // content still list the include: that is refused before the write, so the
    // file is never half fixed.
    let manual = || {
        err(Msg::ExclusionNotRemovable {
            path: shown(&path),
            config: shown(&config),
        })
    };
    let mut wrote = false;
    Local::new(config.clone())?
        .edit(&removes_all(&path), &mut |old| {
            let (rest, blocks) = strip_blocks(old, &block);
            let (rest, plain) = strip_plain_includes(&rest, &path);
            wrote = blocks + plain > 0;
            Ok(wrote.then_some(rest))
        })
        .map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidData {
                manual()
            } else {
                e
            }
        })?;
    // Still listed after no write: a copy the line-based edit cannot reach
    // (say, on the section header's own line), and nothing changed. Listed
    // after a write: something put it back since, which is not "no change".
    if local_includes(root, &path)? {
        if !wrote {
            return Err(manual());
        }
        return Err(err(Msg::ExclusionIncludeReturned {
            config: shown(&config),
            path: shown(&path),
        }));
    }
    Ok(())
}

fn repository(action: &str, path: &Path) -> io::Result<()> {
    // The lock is held through the opt-in check and the marker change.
    let existing = data_dir()?;
    let guard = match action {
        "exclude" | "include" => {
            let dir = ensure_data_dir()?;
            Some((app_lock(&dir)?, dir))
        }
        "track" if !existing.is_dir() => {
            return Err(err(Msg::NotInstalledNothingRegistered));
        }
        "track" | "untrack" if existing.is_dir() => {
            let dir = ensure_data_dir()?;
            Some((app_lock(&dir)?, dir))
        }
        _ => None,
    };
    let repo = repo::load(path, false)?;
    let opted_in = || -> io::Result<bool> {
        let (_, facts) = read_state(&destination()?)?;
        require_git(&facts)?;
        Ok(facts.direct > 0)
    };
    match action {
        "track" => {
            if !opted_in()? {
                return Err(err(Msg::NotInstalledNothingRegistered));
            }
            repo::track(&repo)?;
        }
        "untrack" => repo::untrack(&repo)?,
        "exclude" => {
            let (_, dir) = guard
                .as_ref()
                .ok_or_else(|| io::Error::other(crate::USAGE))?;
            let name = hook_name(dir, true)?.ok_or_else(|| err(Msg::CannotCreateHookId))?;
            let roots: Vec<_> = repo.trees.iter().map(|t| t.path.clone()).collect();
            // Disabled by the user already: nothing to add, nothing to undo.
            if coverage(&roots) != "user-disabled" {
                exclude(&repo, dir, &name, &roots)?;
            }
            // The marker only goes when no worktree still runs the hook: with
            // one still enabled, dropping it would lose refreshes.
            if matches!(coverage(&roots), "excluded" | "user-disabled" | "off") {
                repo::untrack(&repo)?;
            }
        }
        _ => {
            let (_, dir) = guard
                .as_ref()
                .ok_or_else(|| io::Error::other(crate::USAGE))?;
            if let Some(name) = hook_name(dir, false)? {
                include(&repo, dir, &name)?;
            }
            if opted_in()? {
                repo::track(&repo)?;
            }
        }
    }
    repo::emit(&repo::load(path, true)?)
}

// ---------------------------------------------------------------- coverage

#[derive(PartialEq, Clone, Copy)]
enum Slot {
    Absent,
    On,
    Off,
}

fn slot(root: &Path, name: &str, event: &str) -> io::Result<Option<Slot>> {
    let out = git(root).args(["hook", "list", "-z", event]).output()?;
    // Exit status 1 only means that there are no hooks for the event.
    if !matches!(out.status.code(), Some(0 | 1)) {
        return Ok(None);
    }
    let mut slot = Slot::Absent;
    for item in out.stdout.split(|&b| b == 0) {
        if item == name.as_bytes() {
            slot = Slot::On;
        } else if item == format!("disabled\t{name}").as_bytes() {
            slot = Slot::Off;
        }
    }
    Ok(Some(slot))
}

#[derive(PartialEq, Clone, Copy)]
enum Origin {
    Ours,
    // Ours, but of an older format or pointing at an executable that is gone.
    Stale,
    Foreign,
}

// Where the effective command comes from, and whether it still works.
fn command_state(root: &Path, name: &str, fragment: &Path) -> io::Result<Origin> {
    let out = git(root)
        .args(["config", "--show-origin", "-z", "--get-all"])
        .arg(format!("hook.{name}.command"))
        .output()?;
    let mut parts: Vec<_> = out.stdout.split(|&b| b == 0).collect();
    parts.pop();
    let Some(last) = parts
        .chunks_exact(2)
        .next_back()
        .filter(|_| out.status.success())
    else {
        return Ok(Origin::Foreign);
    };
    let ours = last[0]
        .strip_prefix(b"file:")
        .is_some_and(|p| same_file(Path::new(OsStr::from_bytes(p)), fragment));
    if !ours {
        return Ok(Origin::Foreign);
    }
    let exe = std::str::from_utf8(last[1]).ok().and_then(managed_exe);
    Ok(if exe.is_some_and(|exe| runnable(&exe)) {
        Origin::Ours
    } else {
        Origin::Stale
    })
}

fn app_excluded(root: &Path, name: &str) -> io::Result<bool> {
    let dir = data_dir()?;
    local_includes(
        root,
        &exclusion_path(&dir.canonicalize().unwrap_or(dir), name),
    )
}

fn coverage_of(roots: &[PathBuf]) -> io::Result<&'static str> {
    let probe = probe();
    let Some(first) = roots.first() else {
        return Ok("unknown");
    };
    if !probe.runs || !probe.format {
        return Ok("unknown");
    }
    let Some(name) = hook_name(&data_dir()?, false)? else {
        return Ok("off");
    };
    let fragment = fragment_path()?;
    let (mut on, mut off, mut disabled, mut mixed) = (0, 0, 0, false);
    let (mut foreign, mut stale) = (false, false);
    for root in roots {
        let mut slots = Vec::new();
        for event in HOOKS {
            let Some(s) = slot(root, &name, event)? else {
                return Ok("unknown");
            };
            slots.push(s);
        }
        match (slots[0], slots[1]) {
            (Slot::On, Slot::On) => {
                on += 1;
                match command_state(root, &name, &fragment)? {
                    Origin::Ours => {}
                    Origin::Stale => stale = true,
                    Origin::Foreign => foreign = true,
                }
            }
            (Slot::Absent, Slot::Absent) => off += 1,
            (Slot::Off, Slot::Off) => disabled += 1,
            _ => mixed = true,
        }
    }
    Ok(
        if mixed || [on, off, disabled].iter().filter(|&&n| n > 0).count() > 1 {
            "partial"
        } else if on > 0 {
            if foreign {
                "unknown"
            } else if stale {
                "stale"
            } else {
                "covered"
            }
        } else if off > 0 {
            "off"
        } else if app_excluded(first, &name)? {
            "excluded"
        } else {
            "user-disabled"
        },
    )
}

/// Whether the app-owned exclusion is registered in the repository's local
/// configuration, whatever else decides the coverage.
pub(crate) fn excluded_by_app(roots: &[PathBuf]) -> bool {
    let (Some(first), Ok(dir)) = (roots.first(), data_dir()) else {
        return false;
    };
    matches!(hook_name(&dir, false), Ok(Some(name)) if app_excluded(first, &name).unwrap_or(false))
}

/// Coverage of the global hook for commands run in these worktrees.
pub(crate) fn coverage(roots: &[PathBuf]) -> &'static str {
    coverage_of(roots).unwrap_or("unknown")
}

// ------------------------------------------------------------------ queue

#[derive(Serialize, Deserialize, Clone)]
struct Record {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    root_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    common: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    common_b64: Option<String>,
    at: u64,
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
        for _ in chunk.len()..3 {
            out.push('=');
        }
    }
    out
}

fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.as_bytes();
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::new();
    for chunk in text.chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&b| b == b'=').count();
        if pad > 2 {
            return None;
        }
        let mut n = 0u32;
        for &b in &chunk[..4 - pad] {
            n = n << 6 | B64.iter().position(|&c| c == b)? as u32;
        }
        n <<= 6 * pad as u32;
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    Some(out)
}

fn encode(bytes: &[u8]) -> (Option<String>, Option<String>) {
    match std::str::from_utf8(bytes) {
        Ok(text) => (Some(text.to_string()), None),
        Err(_) => (None, Some(b64_encode(bytes))),
    }
}

fn decode(text: &Option<String>, encoded: &Option<String>) -> Option<Vec<u8>> {
    match (text, encoded) {
        (Some(text), None) => Some(text.as_bytes().to_vec()),
        (None, Some(encoded)) => b64_decode(encoded),
        _ => None,
    }
}

impl Record {
    fn new(root: &Path, common: &Path) -> Self {
        let (root, root_b64) = encode(root.as_os_str().as_bytes());
        let (common, common_b64) = encode(common.as_os_str().as_bytes());
        Record {
            root,
            root_b64,
            common,
            common_b64,
            at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        }
    }

    fn common_bytes(&self) -> Option<Vec<u8>> {
        decode(&self.common, &self.common_b64)
    }
}

// Complete lines only. A torn final line or a corrupt line is ignored.
fn parse_queue(data: &[u8]) -> Vec<Record> {
    let Some(end) = data.iter().rposition(|&b| b == b'\n') else {
        return vec![];
    };
    data[..end]
        .split(|&b| b == b'\n')
        .filter_map(|line| serde_json::from_slice::<Record>(line).ok())
        .filter(|r| r.common_bytes().is_some())
        .collect()
}

fn read_all(file: &File, max: u64) -> io::Result<Option<Vec<u8>>> {
    let len = file.metadata()?.len();
    if len > max {
        return Ok(None);
    }
    let mut data = vec![0; len as usize];
    file.read_exact_at(&mut data, 0)?;
    Ok(Some(data))
}

// The queued root still exists and is a worktree of the queued common dir.
fn root_is_live(record: &Record, common: &Path) -> bool {
    let Some(root) = decode(&record.root, &record.root_b64) else {
        return false;
    };
    let root = PathBuf::from(OsStr::from_bytes(&root));
    git_dir_of(&root)
        .and_then(|git_dir| common_dir_of(&git_dir))
        .is_ok_and(|found| found == common)
}

fn append_discovery(root: &Path, common: &Path) -> io::Result<()> {
    // Never creates the data directory: without it nothing was ever opted in.
    let dir = data_dir()?;
    let lock = open_safe(&dir.join(QUEUE_LOCK), true)?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    let queue = open_safe(&dir.join(QUEUE), true)?;
    let Some(mut data) = read_all(&queue, QUEUE_CAP)? else {
        return Ok(());
    };
    // A torn last line is cut off, not completed: finishing it would revive a
    // record nobody confirmed and duplicate it on the next append.
    let complete = data.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    if complete < data.len() {
        queue.set_len(complete as u64)?;
        data.truncate(complete);
    }
    let key = common.as_os_str().as_bytes();
    let records = parse_queue(&data);
    if let Some(queued) = records
        .iter()
        .find(|r| r.common_bytes().as_deref() == Some(key))
    {
        if root_is_live(queued, common) {
            return Ok(());
        }
        // The queued worktree is gone: the record now points at this one.
        let mut rewritten = Vec::new();
        for record in &records {
            let record = if record.common_bytes().as_deref() == Some(key) {
                Record::new(root, common)
            } else {
                record.clone()
            };
            rewritten.extend(serde_json::to_vec(&record)?);
            rewritten.push(b'\n');
        }
        if rewritten.len() as u64 > QUEUE_CAP {
            return Ok(());
        }
        return write_atomic(&dir, QUEUE, &rewritten);
    }
    let mut line = serde_json::to_vec(&Record::new(root, common))?;
    line.push(b'\n');
    if data.len() as u64 + line.len() as u64 > QUEUE_CAP {
        return Ok(());
    }
    queue.write_all_at(&line, data.len() as u64)
}

// Git strips every trailing CR and LF from `gitdir:` files and `commondir`,
// and nothing else: spaces and embedded newlines are part of the path.
fn trim_eol(mut bytes: &[u8]) -> &[u8] {
    while let [rest @ .., b'\n' | b'\r'] = bytes {
        bytes = rest;
    }
    bytes
}

// Follows symlinks, like Git does for `.git` and its files.
fn read_link_file(path: &Path) -> io::Result<Vec<u8>> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return Err(err(Msg::UnexpectedGitDirFile));
    }
    fs::read(path)
}

// Finds the Git directory without starting Git.
fn git_dir(cwd: &Path) -> io::Result<PathBuf> {
    match env("GIT_DIR") {
        Some(dir) => Ok(cwd.join(dir)),
        None => git_dir_of(cwd),
    }
}

// The Git directory of a worktree root, whatever the environment says.
fn git_dir_of(cwd: &Path) -> io::Result<PathBuf> {
    let dot = cwd.join(".git");
    if fs::metadata(&dot)?.is_dir() {
        return Ok(dot);
    }
    let text = read_link_file(&dot)?;
    let target = text
        .strip_prefix(b"gitdir: ")
        .map(trim_eol)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| err(Msg::UnexpectedDotGit))?;
    Ok(cwd.join(OsStr::from_bytes(target)))
}

fn common_dir(git_dir: &Path) -> io::Result<PathBuf> {
    if let Some(dir) = env("GIT_COMMON_DIR") {
        return std::path::absolute(dir)?.canonicalize();
    }
    common_dir_of(git_dir)
}

fn common_dir_of(git_dir: &Path) -> io::Result<PathBuf> {
    match read_link_file(&git_dir.join("commondir")) {
        Ok(text) => git_dir
            .join(OsStr::from_bytes(trim_eol(&text)))
            .canonicalize(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => git_dir.canonicalize(),
        Err(e) => Err(e),
    }
}

fn notify() -> io::Result<()> {
    let cwd = std::env::current_dir()?;
    let common = common_dir(&git_dir(&cwd)?)?;
    match repo::touch(&common.join(SIGNAL), false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            append_discovery(&cwd.canonicalize()?, &common)
        }
        result => result,
    }
}

// The descriptors this process has open, from /dev/fd, collected before any is
// closed. The directory's own descriptor is not part of the answer. None when
// /dev/fd cannot be read.
fn open_descriptors() -> Option<Vec<libc::c_int>> {
    // SAFETY: the path is a NUL terminated literal.
    let dir = unsafe { libc::opendir(c"/dev/fd".as_ptr()) };
    if dir.is_null() {
        return None;
    }
    // SAFETY: `dir` is the open directory stream from above.
    let own = unsafe { libc::dirfd(dir) };
    let mut fds = Vec::new();
    loop {
        // SAFETY: `dir` is open; the entry is only read before the next call.
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            break;
        }
        // SAFETY: readdir returned a valid entry whose name is NUL terminated.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if let Some(fd) = name
            .to_str()
            .ok()
            .and_then(|n| n.parse::<libc::c_int>().ok())
            && fd >= 3
            && fd != own
        {
            fds.push(fd);
        }
    }
    // SAFETY: closes the stream and its descriptor, once.
    unsafe { libc::closedir(dir) };
    Some(fds)
}

// Git's pipes and anything else the caller left open must not outlive Git's
// wait because this process holds them: close every descriptor above stderr
// before doing anything else, whatever the soft limit says now. Errors are
// ignored.
fn close_inherited_fds() {
    let close = |fd: libc::c_int| {
        // SAFETY: closing a descriptor number cannot violate memory safety; a
        // number that is not open just fails with EBADF.
        unsafe {
            libc::close(fd);
        }
    };
    match open_descriptors() {
        Some(fds) => fds.into_iter().for_each(close),
        // No /dev/fd: every number up to a fixed bound.
        None => (3..FD_BOUND).for_each(close),
    }
}

fn signal_with_budget() {
    let (done, wait) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().spawn(move || {
        let _ = notify();
        let _ = done.send(());
    });
    if spawned.is_ok() {
        let _ = wait.recv_timeout(HOOK_BUDGET);
    }
}

fn creation_args(args: &[OsString]) -> bool {
    matches!(args, [old, _, flag] if flag == "1"
        && !old.is_empty() && old.as_bytes().iter().all(|&b| b == b'0'))
}

// The process that ran the hook, past the shells in between, and when it
// started.
fn hook_caller() -> Option<(libc::pid_t, SystemTime)> {
    // SAFETY: getppid has no preconditions.
    let mut pid = unsafe { libc::getppid() };
    for _ in 0..4 {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: the buffer holds one proc_bsdinfo.
        let bytes = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if pid <= 1 || bytes != size {
            return None;
        }
        // SAFETY: libproc filled the whole structure.
        let info = unsafe { info.assume_init() };
        // SAFETY: the kernel terminates the name within its buffer.
        let name = unsafe { CStr::from_ptr(info.pbi_comm.as_ptr()) };
        if !matches!(name.to_bytes(), b"sh" | b"bash" | b"dash" | b"zsh" | b"ksh") {
            let started = Duration::from_secs(info.pbi_start_tvsec)
                + Duration::from_micros(info.pbi_start_tvusec);
            return Some((pid, SystemTime::UNIX_EPOCH + started));
        }
        pid = info.pbi_ppid as libc::pid_t;
    }
    None
}

fn registered_root(admin: &Path) -> Option<PathBuf> {
    let link = read_link_file(&admin.join("gitdir")).ok()?;
    let dot = admin.join(OsStr::from_bytes(trim_eol(&link)));
    if dot.file_name()? != ".git" || !fs::symlink_metadata(&dot).ok()?.is_file() {
        return None;
    }
    let root = dot.parent()?.canonicalize().ok()?;
    (git_dir_of(&root).ok()?.canonicalize().ok()? == admin).then_some(root)
}

fn main_worktree(root: &Path, common: &Path) -> Option<PathBuf> {
    let read = crate::worktree::read;
    let listing = read(root, &["worktree", "list", "--porcelain", "-z"]).ok()?;
    let mut fields = listing
        .split(|b| *b == 0)
        .take_while(|field| !field.is_empty());
    let path = fields.next()?.strip_prefix(b"worktree ")?;
    if fields.any(|field| field == b"bare") {
        return None;
    }
    let path = Path::new(OsStr::from_bytes(path)).canonicalize().ok()?;
    if path == common {
        // With a separate Git directory, Git lists the admin directory as
        // the main worktree. Only an explicit core.worktree identifies its root.
        let configured = read(
            root,
            &[
                "config",
                "--local",
                "--includes",
                "--path",
                "--null",
                "--get",
                "core.worktree",
            ],
        )
        .ok()?;
        let configured = configured.strip_suffix(b"\0").filter(|p| !p.is_empty())?;
        let path = common
            .join(OsStr::from_bytes(configured))
            .canonicalize()
            .ok()?;
        return (path != common).then_some(path);
    }
    (git_dir_of(&path).ok()?.canonicalize().ok()? == common).then_some(path)
}

fn share_new_worktree(started: SystemTime) -> Option<bool> {
    let root = std::env::current_dir().ok()?.canonicalize().ok()?;
    let admin = git_dir_of(&root).ok()?.canonicalize().ok()?;
    let common = common_dir_of(&admin).ok()?;
    let worktrees = common.join("worktrees");
    let device = root.metadata().ok()?.dev();
    if admin == common
        || admin.parent()? != worktrees
        || registered_root(&admin)? != root
        || admin.metadata().ok()?.dev() != device
        // Leaving an unborn branch passes the arguments of a creation too.
        // Only a new worktree is younger than the command that ran the hook.
        || admin.metadata().ok()?.created().ok()? < started
    {
        return None;
    }

    let read = crate::worktree::read;
    let top = read(&root, &["rev-parse", "--show-toplevel"]).ok()?;
    let top = top.strip_suffix(b"\n")?;
    if Path::new(OsStr::from_bytes(top)).canonicalize().ok()? != root {
        return None;
    }

    let on_device = |path: &Path| {
        path != root
            && path
                .metadata()
                .is_ok_and(|m| m.is_dir() && m.dev() == device)
    };
    let mut seeds: Vec<_> = main_worktree(&root, &common)
        .filter(|path| on_device(path))
        .into_iter()
        .collect();

    let mut linked: Vec<_> = fs::read_dir(worktrees)
        .ok()?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_dir() || entry.path() == admin {
                return None;
            }
            let path = registered_root(&entry.path())?;
            if !on_device(&path) || common_dir_of(&entry.path()).ok()? != common {
                return None;
            }
            Some((entry.metadata().ok()?.modified().ok()?, path))
        })
        .collect();
    linked.sort_unstable_by(|a, b| b.cmp(a));
    seeds.extend(
        linked
            .into_iter()
            .map(|(_, path)| path)
            .take(4 - seeds.len()),
    );
    Some(crate::worktree::share_checkout(&root, &admin, &seeds).unwrap_or(false))
}

/// Both global modes close inherited descriptors and always return success.
pub fn hook(args: &[OsString]) -> bool {
    let Some(mode) = env("MAC_APFS_TOOL_HOOK") else {
        return false;
    };
    if mode != "global" && mode != "global-sync" {
        return false;
    }
    close_inherited_fds();
    let started = (mode == "global-sync" && creation_args(args))
        .then(hook_caller)
        .flatten()
        .filter(|&(git, _)| crate::worktree::handle_checkout_signals(git))
        .map(|(_, started)| started);
    signal_with_budget();
    if started.and_then(share_new_worktree) == Some(true) {
        signal_with_budget();
    }
    true
}

fn locked_queue(dir: &Path, exclusive: bool, wait: Duration) -> io::Result<File> {
    let lock = open_safe(&dir.join(QUEUE_LOCK), true)?;
    let start = Instant::now();
    loop {
        let result = if exclusive {
            lock.try_lock()
        } else {
            lock.try_lock_shared()
        };
        match result {
            Ok(()) => return Ok(lock),
            Err(TryLockError::WouldBlock) if start.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(TryLockError::WouldBlock) => return Err(err(Msg::QueueBusy)),
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
}

fn read_queue(dir: &Path) -> io::Result<Vec<Record>> {
    match open_safe(&dir.join(QUEUE), false) {
        Ok(file) => Ok(read_all(&file, QUEUE_CAP)?
            .map(|data| parse_queue(&data))
            .ok_or_else(|| err(Msg::QueueTooLarge))?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e),
    }
}

fn print_queue(records: &[Record]) -> io::Result<()> {
    println!("{}", serde_json::json!({ "discovered": records }));
    Ok(())
}

fn discovered(action: &str, target: Option<&OsStr>, root: Option<&OsStr>) -> io::Result<()> {
    let Some(dir) = data_dir().ok().filter(|d| d.is_dir()) else {
        return print_queue(&[]);
    };
    if action == "list" {
        let _lock = locked_queue(&dir, false, Duration::from_secs(2))?;
        return print_queue(&read_queue(&dir)?);
    }
    let _lock = locked_queue(&dir, true, Duration::from_secs(5))?;
    let records = read_queue(&dir)?;
    let kept: Vec<_> = match target {
        None => vec![],
        Some(target) => {
            let wanted = target.as_bytes();
            let canonical = Path::new(target).canonicalize().ok();
            // The root is compared byte for byte with the stored one, which is
            // what the app passes: a canonical form would also match a stale
            // root that became a link to a live replacement.
            let wanted_root = root.map(OsStrExt::as_bytes);
            records
                .into_iter()
                .filter(|r| {
                    let same_common = r.common_bytes().is_some_and(|c| {
                        c == wanted
                            || canonical
                                .as_ref()
                                .is_some_and(|p| p.as_os_str().as_bytes() == c)
                    });
                    // With a root, the record goes only when it still names it:
                    // a record the hook rewrote since is a fresh one.
                    let same_root = wanted_root
                        .is_none_or(|raw| decode(&r.root, &r.root_b64).is_some_and(|b| b == raw));
                    !(same_common && same_root)
                })
                .collect()
        }
    };
    let mut data = Vec::new();
    for record in &kept {
        data.extend(serde_json::to_vec(record)?);
        data.push(b'\n');
    }
    write_atomic(&dir, QUEUE, &data)?;
    print_queue(&kept)
}

// --------------------------------------------------------------------- CLI

pub fn run(args: &[OsString]) -> io::Result<()> {
    let word = |i: usize| args.get(i).and_then(|a| a.to_str());
    match (word(1), word(2), args.len()) {
        (Some("global"), Some("status"), 3) => print(&read_state(&destination()?)?.0),
        (Some("global"), Some("repair"), 3) => repair(),
        (Some("global"), Some(action @ ("install" | "remove")), 7)
            if args[3] == "--destination" && args[5] == "--target" =>
        {
            if action == "install" {
                install(&args[4], &args[6])
            } else {
                remove(&args[4], &args[6])
            }
        }
        (Some(action @ ("exclude" | "include" | "track" | "untrack")), _, 3) => {
            repository(action, Path::new(&args[2]))
        }
        (Some("discovered"), Some(action @ ("list" | "clear")), 3) => {
            discovered(action, None, None)
        }
        (Some("discovered"), Some("drop"), 4 | 5) => {
            discovered("drop", Some(&args[3]), args.get(4).map(OsString::as_os_str))
        }
        _ => Err(io::Error::other(crate::USAGE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_raw_bytes() {
        for bytes in [
            &b""[..],
            b"a",
            b"ab",
            b"abc",
            b"/tmp/\xff\xfe/x",
            &[0, 255, 128],
        ] {
            assert_eq!(b64_decode(&b64_encode(bytes)).as_deref(), Some(bytes));
        }
        assert_eq!(b64_encode(b"Man"), "TWFu");
        assert_eq!(b64_encode(b"Ma"), "TWE=");
        assert!(b64_decode("TW=u").is_none());
        assert!(b64_decode("abc").is_none());
    }

    #[test]
    fn records_keep_non_utf8_paths_as_base64() {
        let root = Path::new(OsStr::from_bytes(b"/r/\xffroot"));
        let common = Path::new(OsStr::from_bytes(b"/r/\xffroot/.git"));
        let record = Record::new(root, common);
        assert!(record.root.is_none() && record.common.is_none());
        let line = serde_json::to_string(&record).unwrap();
        let back: Record = serde_json::from_str(&line).unwrap();
        assert_eq!(
            back.common_bytes().as_deref(),
            Some(common.as_os_str().as_bytes())
        );
        let utf8 = Record::new(Path::new("/a"), Path::new("/a/.git"));
        assert_eq!(utf8.common.as_deref(), Some("/a/.git"));
        assert!(utf8.common_b64.is_none());
    }

    #[test]
    fn queue_ignores_torn_and_corrupt_lines() {
        let good =
            serde_json::to_string(&Record::new(Path::new("/a"), Path::new("/a/.git"))).unwrap();
        let data = format!("{good}\nnot json\n{{\"common\":\"/x\",\"at\":1}}\n{{\"root\":\"/torn");
        let records = parse_queue(data.as_bytes());
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].common.as_deref(), Some("/x"));
    }

    #[test]
    fn config_value_quoting_survives_special_characters() {
        let command = hook_command("/a b/it's;#\"x\\y");
        assert_eq!(
            config_quote(&command),
            format!("\"{}\"", command.replace('\\', "\\\\").replace('"', "\\\""))
        );
        assert!(command.contains("'/a b/it'\\''s;#\"x\\y'"));
    }

    #[test]
    fn the_executable_is_recovered_only_from_our_own_command() {
        for exe in ["/a/b", "/a b/it's", "/x' ] && y exec 'z", "/q'\\''r"] {
            assert_eq!(managed_exe(&hook_command(exe)).as_deref(), Some(exe));
        }
        assert_eq!(managed_exe("true"), None);
        assert_eq!(
            managed_exe(&format!("{} # edited", hook_command("/a"))),
            None
        );
    }

    #[test]
    fn shell_and_cli_agree_on_creation_arguments() {
        let dir = std::env::temp_dir().join(format!("mat-hook-shell-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("hook 'test'");
        fs::write(
            &exe,
            "#!/bin/sh\nprintf '%s' \"$MAC_APFS_TOOL_HOOK\" > \"$HOOK_LOG\"\nexit 42\n",
        )
        .unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let command = format!(r#"{} "$@""#, hook_command(exe.to_str().unwrap()));
        let sha1 = "0".repeat(40);
        let sha256 = "0".repeat(64);
        for (i, (args, sync)) in [
            (vec![sha1.as_str(), "new", "1"], true),
            (vec![sha256.as_str(), "new", "1"], true),
            (vec!["", "new", "1"], false),
            (vec!["000x", "new", "1"], false),
            (vec!["0000", "new", "0"], false),
            (vec!["0000", "new", "1", "extra"], false),
            (vec!["0"], false),
            (vec!["1"], false),
            (vec![], false),
        ]
        .into_iter()
        .enumerate()
        {
            let log = dir.join(i.to_string());
            assert_eq!(
                creation_args(&args.iter().map(OsString::from).collect::<Vec<_>>()),
                sync
            );
            let result = Command::new("/bin/sh")
                .args(["-ec", &command, "hook"])
                .args(args)
                .env("HOOK_LOG", &log)
                .output()
                .unwrap();
            assert!(
                result.status.success() && result.stdout.is_empty() && result.stderr.is_empty()
            );
            let deadline = Instant::now() + Duration::from_secs(2);
            let expected = if sync { "global-sync" } else { "global" };
            while fs::read_to_string(&log).as_deref().ok() != Some(expected) {
                assert!(
                    !sync && Instant::now() < deadline,
                    "wrong or missing mode for {i}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    // A child that lingers must not keep a descriptor it inherited: the reader
    // of the pipe sees the end of the file while the child is still alive.
    #[test]
    fn inherited_descriptors_are_closed_while_the_process_lingers() {
        let mut fds = [0; 2];
        // SAFETY: `fds` has room for the two descriptors pipe fills in.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (read, write) = (fds[0], fds[1]);
        // SAFETY: the child only calls close, usleep and _exit.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            // SAFETY: only async-signal-safe calls run in the child.
            unsafe {
                libc::close(read);
                // Inherited descriptors above stderr, as Git's pipes are: one
                // low, and one above the soft limit the process lives with now.
                libc::dup2(write, 9);
                libc::dup2(write, 100);
                libc::close(write);
                let limit = libc::rlimit {
                    rlim_cur: 50,
                    rlim_max: libc::RLIM_INFINITY,
                };
                libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit);
                close_inherited_fds();
                libc::usleep(1_500_000);
                libc::_exit(0);
            }
        }
        // SAFETY: closing our copy of the write end.
        unsafe { libc::close(write) };
        let start = Instant::now();
        let mut byte = 0u8;
        // SAFETY: reads at most one byte into a valid buffer.
        let n = unsafe { libc::read(read, (&raw mut byte).cast(), 1) };
        let waited = start.elapsed();
        // SAFETY: both descriptors belong to this test.
        unsafe { libc::close(read) };
        let mut status = 0;
        // SAFETY: reaps the child started above.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        assert_eq!(n, 0, "the pipe must reach end of file");
        assert!(waited < Duration::from_millis(700), "waited {waited:?}");
    }

    // ------------------------------------------------------- pinned writer

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("mac-apfs-tool-unit-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn append(text: &'static str) -> impl FnMut(&[u8]) -> io::Result<Option<Vec<u8>>> {
        move |old| Ok(Some(append_block(old, text.as_bytes())))
    }

    // An edit that Git must read, with no opinion on what it changes.
    fn edit_pinned(
        file: &Path,
        id: Id,
        valid: &dyn Fn() -> io::Result<()>,
        between: &dyn Fn(),
        edit: &mut Edit,
    ) -> io::Result<Id> {
        let dir = open_dir(file)?;
        edit_in(&dir, file, id, valid, between, &|_, _| true, edit)
    }

    // The link that leads to the file is retargeted after the new content is on
    // disk and before the rename: neither file may change, no lock may remain.
    #[test]
    fn a_retarget_between_the_write_and_the_rename_changes_nothing() {
        let dir = Scratch::new("retarget");
        let (approved, other, link) = (
            dir.0.join("approved.cfg"),
            dir.0.join("other.cfg"),
            dir.0.join("link.cfg"),
        );
        fs::write(&approved, "[user]\n\tname = a\n").unwrap();
        fs::write(&other, "[user]\n\tname = b\n").unwrap();
        std::os::unix::fs::symlink(&approved, &link).unwrap();
        let id = identity(&approved).unwrap();
        let moved = || {
            fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(&other, &link).unwrap();
        };
        let leads_here = || {
            if resolve(&link) == approved {
                Ok(())
            } else {
                Err(io::Error::other("moved"))
            }
        };
        let e = edit_pinned(
            &approved,
            id,
            &leads_here,
            &moved,
            &mut append("[include]\n\tpath = x\n"),
        )
        .unwrap_err();
        assert_eq!(e.to_string(), "moved");
        assert_eq!(
            fs::read_to_string(&approved).unwrap(),
            "[user]\n\tname = a\n"
        );
        assert_eq!(fs::read_to_string(&other).unwrap(), "[user]\n\tname = b\n");
        assert!(!dir.0.join("approved.cfg.lock").exists());
    }

    // The file is replaced by another one while the lock is held: the swapped-in
    // file is never overwritten.
    #[test]
    fn a_file_replaced_during_the_write_is_not_overwritten() {
        let dir = Scratch::new("replaced");
        let file = dir.0.join("c.cfg");
        fs::write(&file, "[a]\n\tk = one\n").unwrap();
        let id = identity(&file).unwrap();
        let swap = || {
            fs::remove_file(&file).unwrap();
            fs::write(&file, "theirs\n").unwrap();
        };
        let e = edit_pinned(&file, id, &|| Ok(()), &swap, &mut append("[x]\n")).unwrap_err();
        assert!(crate::msg::english(&e).contains("replaced"), "{e}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs\n");
        assert!(!dir.0.join("c.cfg.lock").exists());
    }

    #[test]
    fn an_existing_lock_blocks_the_edit_and_survives_it() {
        let dir = Scratch::new("lock");
        let file = dir.0.join("c.cfg");
        fs::write(&file, "one\n").unwrap();
        fs::write(dir.0.join("c.cfg.lock"), "git").unwrap();
        let id = identity(&file).unwrap();
        let e = edit_pinned(&file, id, &|| Ok(()), &|| {}, &mut append("[x]\n")).unwrap_err();
        assert!(
            crate::msg::english(&e).contains("Another operation is in progress"),
            "{e}"
        );
        assert_eq!(fs::read(dir.0.join("c.cfg.lock")).unwrap(), b"git");
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\n");
    }

    #[test]
    fn an_edit_keeps_the_mode_creates_missing_files_and_can_decline() {
        let dir = Scratch::new("mode");
        let file = dir.0.join("c.cfg");
        fs::write(&file, "[a]\n\tk = one").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let id = identity(&file).unwrap();
        let written = edit_pinned(&file, id, &|| Ok(()), &|| {}, &mut append("[x]\n"))
            .unwrap()
            .unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "[a]\n\tk = one\n[x]\n");
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o7777, 0o640);
        assert_eq!(Some(written), identity(&file).unwrap());
        let declined =
            edit_pinned(&file, Some(written), &|| Ok(()), &|| {}, &mut |_| Ok(None)).unwrap();
        assert_eq!(declined, None);
        assert!(!dir.0.join("c.cfg.lock").exists());

        let fresh = dir.0.join("new.cfg");
        let made = edit_pinned(&fresh, None, &|| Ok(()), &|| {}, &mut append("[y]\n")).unwrap();
        assert!(made.is_some());
        assert_eq!(fs::read_to_string(&fresh).unwrap(), "[y]\n");
        // A file that appeared where none was approved is not touched.
        let late = dir.0.join("late.cfg");
        fs::write(&late, "mine\n").unwrap();
        assert!(edit_pinned(&late, None, &|| Ok(()), &|| {}, &mut append("[z]\n")).is_err());
        assert_eq!(fs::read_to_string(&late).unwrap(), "mine\n");
    }

    #[test]
    fn only_a_whole_block_is_removed_and_keys_added_under_it_stay() {
        let block = include_block(GLOBAL_COMMENT, Path::new("/d/frag"));
        let text = String::from_utf8(block.clone()).unwrap();
        let strip = |data: &str| {
            let (out, n) = strip_blocks(data.as_bytes(), &block);
            (String::from_utf8(out).unwrap(), n)
        };
        assert_eq!(strip(&text), (String::new(), 1));
        assert_eq!(
            strip(&format!("[a]\n\tk = v\n{text}[b]\n\tk = w\n")),
            ("[a]\n\tk = v\n[b]\n\tk = w\n".into(), 1)
        );
        // `git config --add include.path` puts its line under the block.
        assert_eq!(
            strip(&format!("{text}\tpath = /else\n")),
            ("[include]\n\tpath = /else\n".into(), 1)
        );
        // Not at the start of a line, or edited: not ours.
        assert_eq!(strip(&format!("x{text}")).1, 0);
        assert_eq!(strip("[include]\n\tpath = \"/d/frag\"\n").1, 0);
        assert_eq!(strip(&format!("{text}{text}")), (String::new(), 2));
        assert_eq!(
            append_block(b"a", b"[i]\n"),
            b"a\n[i]\n".to_vec(),
            "a missing newline is added first"
        );
    }

    #[test]
    fn paths_are_quoted_like_git_reads_them() {
        assert_eq!(
            quote_bytes(b"/a b\\\"c\n\td#;"),
            b"\"/a b\\\\\\\"c\\n\\td#;\""
        );
    }

    #[test]
    fn git_strips_only_trailing_line_ends() {
        assert_eq!(trim_eol(b"/a\nb/c\r\n\n"), b"/a\nb/c");
        assert_eq!(trim_eol(b"/a "), b"/a ");
        assert_eq!(trim_eol(b"\n"), b"");
    }

    #[test]
    fn a_continued_last_line_gets_an_empty_line_before_the_block() {
        let block = b"[include]\n\tpath = \"/p\"\n";
        let with = |old: &[u8]| {
            let new = append_block(old, block);
            assert!(new.starts_with(old));
            new
        };
        // An odd run of backslashes continues the line, with or without a final
        // line end, and also before a CRLF.
        assert_eq!(
            with(b"k = 0\\\n"),
            b"k = 0\\\n\n[include]\n\tpath = \"/p\"\n"
        );
        assert_eq!(with(b"k = 0\\"), b"k = 0\\\n\n[include]\n\tpath = \"/p\"\n");
        assert_eq!(
            with(b"k = 0\\\r\n"),
            b"k = 0\\\r\n\n[include]\n\tpath = \"/p\"\n"
        );
        // An even run is an escaped backslash, and no backslash is nothing.
        assert_eq!(
            with(b"k = 0\\\\\n"),
            b"k = 0\\\\\n[include]\n\tpath = \"/p\"\n"
        );
        assert_eq!(with(b"k = 0\n"), b"k = 0\n[include]\n\tpath = \"/p\"\n");
        assert_eq!(with(b""), block);
    }

    #[test]
    fn git_reads_a_continued_file_unchanged_after_the_append() {
        let scratch = Scratch::new("continued");
        let path = Path::new("/d/frag");
        let block = include_block(GLOBAL_COMMENT, path);
        let old: &[u8] = b"[core]\n\trepositoryformatversion = 0\\\n";
        let new = append_block(old, &block);
        validate(old, &new, &appends(path)).unwrap();
        // What the append used to do: the block became part of the value.
        let mut joined = old.to_vec();
        joined.extend_from_slice(&block);
        assert!(validate(old, &joined, &appends(path)).is_err());
        drop(scratch);
    }

    #[test]
    fn content_that_git_cannot_read_or_that_changes_a_value_is_never_written() {
        let dir = Scratch::new("validate");
        let file = dir.0.join("c.cfg");
        let original = "[a]\n\tk = one\n";
        fs::write(&file, original).unwrap();
        let id = identity(&file).unwrap();
        let run = |edit: &mut Edit, check: &Check| {
            let dir = open_dir(&file).unwrap();
            edit_in(&dir, &file, id, &|| Ok(()), &|| {}, check, edit)
        };
        // A check that refuses.
        let e = run(&mut append("[x]\n"), &|_, _| false).unwrap_err();
        assert!(crate::msg::english(&e).contains("does not preserve"), "{e}");
        // New content that Git cannot read.
        let e = run(&mut append("[x\n"), &|_, _| true).unwrap_err();
        assert!(crate::msg::english(&e).contains("git config failed"), "{e}");
        // A change of an existing value, even if Git can read it.
        let e = run(
            &mut |_| Ok(Some(b"[a]\n\tk = two\n".to_vec())),
            &appends(Path::new("/p")),
        )
        .unwrap_err();
        assert!(crate::msg::english(&e).contains("does not preserve"), "{e}");
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
        assert!(!dir.0.join("c.cfg.lock").exists());
        // An old content that Git cannot read is not rewritten either.
        let broken = dir.0.join("broken.cfg");
        fs::write(&broken, "[a\n").unwrap();
        let id = identity(&broken).unwrap();
        let handle = open_dir(&broken).unwrap();
        let e = edit_in(
            &handle,
            &broken,
            id,
            &|| Ok(()),
            &|| {},
            &|_, _| true,
            &mut append("[x]\n"),
        )
        .unwrap_err();
        assert!(crate::msg::english(&e).contains("git config failed"), "{e}");
        assert_eq!(fs::read_to_string(&broken).unwrap(), "[a\n");
        assert!(!dir.0.join("broken.cfg.lock").exists());
    }

    #[test]
    fn the_checks_accept_only_the_entries_the_edit_meant_to_change() {
        let item = |key: &str, value: &str| -> Item {
            (key.as_bytes().to_vec(), Some(value.as_bytes().to_vec()))
        };
        let (a, p, q) = (
            item("a.k", "v"),
            item("include.path", "/p"),
            item("include.path", "/q"),
        );
        let w = item("a.k", "w");
        let add = appends(Path::new("/p"));
        assert!(add(std::slice::from_ref(&a), &[a.clone(), p.clone()]));
        assert!(!add(std::slice::from_ref(&a), &[p.clone(), a.clone()]));
        assert!(!add(std::slice::from_ref(&a), &[a.clone(), q.clone()]));
        assert!(!add(std::slice::from_ref(&a), std::slice::from_ref(&a)));
        let gone = removes(Path::new("/p"));
        assert!(gone(
            &[a.clone(), p.clone(), q.clone(), p.clone()],
            &[a.clone(), q.clone()]
        ));
        assert!(gone(&[a.clone(), p.clone()], &[a.clone(), p.clone()]));
        assert!(!gone(&[a.clone(), q.clone()], std::slice::from_ref(&a)));
        assert!(!gone(
            &[a.clone(), p.clone()],
            &[a.clone(), p.clone(), q.clone()]
        ));
        assert!(!gone(&[a.clone(), p.clone()], &[w]));
    }

    // The undo of an edit goes through the directory that was edited, even when
    // the path has been given to another directory since.
    #[test]
    fn an_undo_through_the_held_directory_never_follows_a_swapped_path() {
        let scratch = Scratch::new("held");
        let (dir, moved) = (scratch.0.join("conf"), scratch.0.join("conf.moved"));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("c.cfg");
        let original = "[a]\n\tk = one\n";
        fs::write(&file, original).unwrap();
        let path = Path::new("/p");
        let block = include_block(GLOBAL_COMMENT, path);
        let held = open_dir(&file).unwrap();
        let written = edit_in(
            &held,
            &file,
            identity(&file).unwrap(),
            &|| Ok(()),
            &|| {},
            &appends(path),
            &mut |old| Ok(Some(append_block(old, &block))),
        )
        .unwrap();
        // The directory is replaced by another one holding a decoy.
        fs::rename(&dir, &moved).unwrap();
        fs::create_dir(&dir).unwrap();
        let decoy = format!("[decoy]\n\tk = 1\n{}", String::from_utf8_lossy(&block));
        fs::write(&file, &decoy).unwrap();
        let strip = &mut |old: &[u8]| {
            let (rest, found) = strip_blocks(old, &block);
            Ok((found > 0).then_some(rest))
        };
        // By path, the new file is not the one that was written: refused.
        let e = open_dir(&file)
            .and_then(|d| {
                edit_in(
                    &d,
                    &file,
                    written,
                    &|| Ok(()),
                    &|| {},
                    &removes(path),
                    strip,
                )
            })
            .unwrap_err();
        assert!(crate::msg::english(&e).contains("replaced"), "{e}");
        // Through the held descriptor, the edited file is the one restored.
        let undone = edit_in(
            &held,
            &file,
            written,
            &|| Ok(()),
            &|| {},
            &removes(path),
            strip,
        )
        .unwrap();
        assert!(undone.is_some());
        assert_eq!(fs::read_to_string(moved.join("c.cfg")).unwrap(), original);
        assert_eq!(fs::read_to_string(&file).unwrap(), decoy);
    }

    #[test]
    fn plain_include_lines_are_found_in_every_form_git_reads_or_writes() {
        let path = Path::new("/d/exclude-x.gitconfig");
        let strip = |data: &str| {
            let (out, n) = strip_plain_includes(data.as_bytes(), path);
            (String::from_utf8(out).unwrap(), n)
        };
        assert_eq!(
            strip("[include]\n\tpath = /d/exclude-x.gitconfig\n"),
            ("[include]\n".into(), 1)
        );
        assert_eq!(
            strip("[Include]\n\tPATH=\"/d/exclude-x.gitconfig\" # c\n\tpath = /d/e\\\\x\n"),
            ("[Include]\n\tpath = /d/e\\\\x\n".into(), 1)
        );
        // Other keys, other values, other sections and a continued value stay.
        let keep = "[include]\n\tpath = /else\n\tpathx = /d/exclude-x.gitconfig\n[x]\n\tpath = /d/exclude-x.gitconfig\n[include]\n\tpath = /d/exclude-x.gitconfig\\\n";
        assert_eq!(strip(keep), (keep.into(), 0));
        // A value without a line end at the end of the file.
        assert_eq!(
            strip("[include]\n\tpath = \"/d/exclude-x.gitconfig\""),
            ("[include]\n".into(), 1)
        );
        assert_eq!(config_value(b"a \"b \" # c"), Some(b"a b ".to_vec()));
        assert_eq!(config_value(b"\"open"), None);
        assert_eq!(config_value(b"x\\q"), None);
    }

    #[test]
    fn removes_all_accepts_only_a_listing_with_no_copy_left() {
        let item = |key: &str, value: &str| -> Item {
            (key.as_bytes().to_vec(), Some(value.as_bytes().to_vec()))
        };
        let (a, p, q) = (
            item("a.k", "v"),
            item("include.path", "/p"),
            item("include.path", "/q"),
        );
        let all = removes_all(Path::new("/p"));
        assert!(all(
            &[a.clone(), p.clone(), q.clone(), p.clone()],
            &[a.clone(), q.clone()]
        ));
        assert!(all(std::slice::from_ref(&a), std::slice::from_ref(&a)));
        // One copy that the edit could not reach is not a partial success.
        assert!(!all(
            &[p.clone(), a.clone(), p.clone()],
            &[a.clone(), p.clone()]
        ));
        assert!(!all(&[a.clone(), p.clone()], &[a.clone(), p.clone()]));
        // Nothing else may go or move.
        assert!(!all(
            &[a.clone(), q.clone(), p.clone()],
            std::slice::from_ref(&a)
        ));
        assert!(!all(&[a.clone(), q.clone()], &[q.clone(), a.clone()]));
    }

    // The undo puts back the exact bytes, needs no Git, and leaves a file that
    // changed since the write, or was swapped, alone.
    #[test]
    fn restoring_puts_back_the_original_bytes_and_refuses_a_changed_file() {
        let scratch = Scratch::new("restore");
        let file = scratch.0.join("c.cfg");
        let original: &[u8] = b"\xef\xbb\xbf[a]\r\n\tk = one\\\n";
        fs::write(&file, original).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let held = open_dir(&file).unwrap();
        let write = |held: &File| {
            edit_with(
                held,
                &file,
                identity(&file).unwrap(),
                &|| Ok(()),
                &|| {},
                &|_, _| true,
                &mut append("[x]\n"),
            )
            .unwrap()
            .unwrap()
        };
        let written = write(&held);
        assert_ne!(fs::read(&file).unwrap(), original);
        let id = restore_in(&held, &file, &written).unwrap();
        assert_eq!(fs::read(&file).unwrap(), original);
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o7777, 0o640);
        assert_eq!(id, identity(&file).unwrap());
        assert!(!scratch.0.join("c.cfg.lock").exists());

        // A permission tightened after the write stays: the undo restores the
        // bytes, not the looser mode they had.
        let written = write(&held);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        restore_in(&held, &file, &written).unwrap();
        assert_eq!(fs::read(&file).unwrap(), original);
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o7777, 0o600);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();

        // Changed since the write: refused, left as it is.
        let written = write(&held);
        let mut changed = fs::read(&file).unwrap();
        changed.extend_from_slice(b"[theirs]\n");
        fs::write(&file, &changed).unwrap();
        let e = restore_in(&held, &file, &written).unwrap_err();
        assert!(crate::msg::english(&e).contains("changed after"), "{e}");
        assert_eq!(fs::read(&file).unwrap(), changed);
        assert!(!scratch.0.join("c.cfg.lock").exists());

        // Swapped for another file with the same content: refused too.
        fs::write(&file, original).unwrap();
        let written = write(&held);
        let content = fs::read(&file).unwrap();
        fs::remove_file(&file).unwrap();
        fs::write(&file, &content).unwrap();
        let e = restore_in(&held, &file, &written).unwrap_err();
        assert!(crate::msg::english(&e).contains("replaced"), "{e}");
        assert_eq!(fs::read(&file).unwrap(), content);

        // A file the write created is removed again.
        let fresh = scratch.0.join("new.cfg");
        let written = edit_with(
            &held,
            &fresh,
            None,
            &|| Ok(()),
            &|| {},
            &|_, _| true,
            &mut append("[x]\n"),
        )
        .unwrap()
        .unwrap();
        assert!(fresh.exists());
        assert_eq!(restore_in(&held, &fresh, &written).unwrap(), None);
        assert!(!fresh.exists());
    }
}
