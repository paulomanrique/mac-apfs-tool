//! Opt-in global Git hook: a named hook in an included config fragment that
//! tells mac-apfs-tool about checkouts, merges and new worktrees in any
//! repository, plus the queue of repositories found that way.
use crate::repo::{self, HOOKS, SIGNAL};
use crate::worktree::git;
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const NAME: &str = "mac-apfs-tool";
const KEY_PREFIX: &str = "hook.mac-apfs-tool.";
const FRAGMENT: &str = "git-hook.gitconfig";
const LOCK: &str = "hooks.lock";
const QUEUE: &str = "discovered.jsonl";
const QUEUE_LOCK: &str = "discovered.lock";
const QUEUE_CAP: u64 = 256 * 1024;
const HOOK_BUDGET: Duration = Duration::from_secs(2);
const ENTRIES: &str = r"^(hook\.mac-apfs-tool\.|include\.path$)";

fn err(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

fn env(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

// ---------------------------------------------------------------- data files

fn data_dir() -> io::Result<PathBuf> {
    let dir = match env("MAC_APFS_TOOL_DATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env("HOME").ok_or_else(|| err("HOME is not set"))?)
            .join("Library/Application Support/mac-apfs-tool"),
    };
    if !dir.is_absolute() {
        return Err(err("The data directory must be an absolute path"));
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
        return Err(err("The data directory is not a directory owned by you"));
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
        return Err(err(format!("Unsafe file type: {path:?}")));
    }
    Ok(file)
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
        Err(TryLockError::WouldBlock) => Err(err("Another operation is in progress")),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

// ------------------------------------------------------------ hook command

fn hook_command(exe: &str) -> String {
    let exe = exe.replace('\'', "'\\''");
    format!(
        "__mat() {{ [ -x '{exe}' ] && MAC_APFS_TOOL_HOOK=global '{exe}' hook \"$@\" </dev/null >/dev/null 2>&1; return 0; }}; __mat"
    )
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

fn fragment_text(exe: &str) -> String {
    let mut text = format!(
        "[hook \"{NAME}\"]\n\tcommand = {}\n",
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
        .map_err(|_| err("Invalid executable path"))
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

fn global_entries(includes: bool, pattern: &str) -> io::Result<Vec<Entry>> {
    let out = git_command()
        .args(["config", "--global", "--show-origin", "--show-scope", "-z"])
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
        _ => Err(err(format!(
            "git config failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

fn global_config(args: &[&OsStr]) -> io::Result<()> {
    let out = git_command()
        .args(["config", "--global"])
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(err(format!(
            "git config failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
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
// prints the entry formats the coverage check parses.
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
            .env_remove("GIT_CONFIG_PARAMETERS")
            .args(args)
            .output()
    };
    let unsupported = |note: &str| {
        Ok(Probe {
            runs: false,
            format: false,
            note: note.into(),
        })
    };
    for args in [
        &["init", "-q", "--template="][..],
        &["config", "hook.probe.command", ": > ran"],
        &["config", "hook.probe.event", "post-checkout"],
    ] {
        if !run(args)?.status.success() {
            return unsupported("git does not accept named hooks in configuration");
        }
    }
    let hook = run(&["hook", "run", "post-checkout"])?;
    if !hook.status.success() || !dir.join("ran").exists() {
        return unsupported("git does not run named hooks from configuration");
    }
    let list = |expected: &[u8]| -> io::Result<bool> {
        let out = run(&["hook", "list", "-z", "post-checkout"])?;
        Ok(out.stdout == expected)
    };
    let mut format = list(b"probe\0")?;
    if !run(&["config", "hook.probe.enabled", "false"])?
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
            note: format!("git cannot be used: {e}"),
        })
    })
}

// ------------------------------------------------------------- destination

struct Destination {
    path: PathBuf,
    target: Option<PathBuf>,
}

// Mirrors how git picks the file `git config --global` writes.
fn destination() -> io::Result<Destination> {
    let path = match env("GIT_CONFIG_GLOBAL") {
        Some(path) => PathBuf::from(path),
        None => {
            let home = PathBuf::from(env("HOME").ok_or_else(|| err("HOME is not set"))?);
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
    let target = match fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_symlink() => {
            path.canonicalize().or_else(|_| fs::read_link(&path)).ok()
        }
        _ => None,
    };
    Ok(Destination { path, target })
}

fn pinned(expected: &OsStr) -> io::Result<()> {
    let current = destination()?;
    if current.path.as_os_str() != expected {
        return Err(err(format!(
            "The Git configuration destination changed: expected {expected:?}, now {:?}. Nothing was changed.",
            current.path
        )));
    }
    Ok(())
}

// ------------------------------------------------------------------- state

#[derive(Serialize)]
struct Status {
    state: &'static str,
    reasons: Vec<String>,
    destination: PathBuf,
    destination_target: Option<PathBuf>,
    fragment: PathBuf,
    git_path: Option<PathBuf>,
    git_version: Option<String>,
    executable: String,
}

#[derive(Default)]
struct Facts {
    // Direct include.path entries for the fragment in the destination file.
    direct: usize,
    // The fragment's keys are present although no direct include exists.
    indirect: bool,
}

fn read_state() -> io::Result<(Status, Facts)> {
    let dest = destination()?;
    let fragment = fragment_path()?;
    let exe = executable()?;
    let git_version = git_command()
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let mut status = Status {
        state: "missing",
        reasons: vec![],
        destination: dest.path.clone(),
        destination_target: dest.target,
        fragment: fragment.clone(),
        git_path: find_git(),
        git_version,
        executable: exe.clone(),
    };
    let mut facts = Facts::default();
    let probe = probe();
    if !probe.runs {
        status.state = "unsupported";
        status.reasons.push(probe.note.clone());
        return Ok((status, facts));
    }
    let all = global_entries(true, ENTRIES)?;
    let direct = global_entries(false, r"^include\.path$")?;
    let fragment_value = fragment.as_os_str().as_bytes();
    let ours: Vec<_> = direct
        .iter()
        .filter(|e| e.value.as_deref() == Some(fragment_value))
        .collect();
    facts.direct = ours.iter().filter(|e| e.is_file(&dest.path)).count();
    if ours.len() > facts.direct {
        status
            .reasons
            .push("The include for the fragment is in a file other than the destination".into());
    }
    if facts.direct > 1 {
        status
            .reasons
            .push("The include for the fragment appears more than once".into());
    }
    let mut enabled = true;
    for entry in all.iter().filter(|e| e.key.starts_with(KEY_PREFIX)) {
        let var = &entry.key[KEY_PREFIX.len()..];
        let from_fragment = entry.is_file(&fragment);
        facts.indirect |= from_fragment;
        if from_fragment {
            continue;
        }
        if var == "enabled" {
            enabled = !matches!(
                entry.value.as_deref(),
                Some(b"false" | b"no" | b"off" | b"0")
            );
        } else {
            status.reasons.push(format!(
                "Foreign key {} in {}",
                entry.key,
                String::from_utf8_lossy(&entry.origin)
            ));
        }
    }
    if facts.direct == 0 && facts.indirect {
        status
            .reasons
            .push("The fragment is reached through another included file".into());
    }
    status.state = if !status.reasons.is_empty() {
        "conflict"
    } else if facts.direct == 0 {
        "missing"
    } else if fs::read(&fragment).ok().as_deref() != Some(fragment_text(&exe).as_bytes()) {
        "stale"
    } else if !enabled {
        "disabled"
    } else {
        "installed"
    };
    Ok((status, facts))
}

fn print(status: &Status) -> io::Result<()> {
    println!("{}", serde_json::to_string(status)?);
    Ok(())
}

// ---------------------------------------------------------------- commands

fn install(expected: &OsStr) -> io::Result<()> {
    pinned(expected)?;
    let dir = ensure_data_dir()?;
    let _lock = app_lock(&dir)?;
    pinned(expected)?;
    let (before, facts) = read_state()?;
    if matches!(before.state, "unsupported" | "conflict") {
        return Err(err(format!(
            "The global hook cannot be installed ({}): {}. Nothing was changed.",
            before.state,
            before.reasons.join("; ")
        )));
    }
    write_atomic(&dir, FRAGMENT, fragment_text(&executable()?).as_bytes())?;
    let fragment = fragment_path()?;
    if facts.direct == 0 {
        global_config(&[
            "--add".as_ref(),
            "include.path".as_ref(),
            fragment.as_os_str(),
        ])?;
    }
    let (after, _) = read_state()?;
    if !matches!(after.state, "installed" | "disabled") {
        if facts.direct == 0 {
            let _ = unset_include(&fragment);
        }
        return Err(err(format!(
            "The global hook is {} after installing: {}",
            after.state,
            after.reasons.join("; ")
        )));
    }
    print(&after)
}

fn unset_include(fragment: &Path) -> io::Result<()> {
    global_config(&[
        "--fixed-value".as_ref(),
        "--unset-all".as_ref(),
        "include.path".as_ref(),
        fragment.as_os_str(),
    ])
}

fn remove(expected: &OsStr) -> io::Result<()> {
    pinned(expected)?;
    let dir = ensure_data_dir()?;
    let _lock = app_lock(&dir)?;
    pinned(expected)?;
    let (before, facts) = read_state()?;
    if before.state == "unsupported" {
        return Err(err(format!(
            "git cannot be used: {}",
            before.reasons.join("; ")
        )));
    }
    if facts.direct == 0 && facts.indirect {
        return Err(err(
            "The fragment is reached through another included file. Remove that include by hand.",
        ));
    }
    if facts.direct > 0 {
        unset_include(&before.fragment)?;
        let (_, after) = read_state()?;
        if after.direct != 0 {
            return Err(err("The include for the fragment is still present"));
        }
    }
    match fs::remove_file(&before.fragment) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    print(&read_state()?.0)
}

fn repair() -> io::Result<()> {
    let dir = ensure_data_dir()?;
    let _lock = app_lock(&dir)?;
    let (before, facts) = read_state()?;
    if before.state == "unsupported" || facts.direct == 0 {
        return Err(err(format!(
            "The global hook is not installed ({}). Nothing was changed.",
            before.state
        )));
    }
    write_atomic(&dir, FRAGMENT, fragment_text(&executable()?).as_bytes())?;
    print(&read_state()?.0)
}

fn local_bool(root: &Path, key: &str) -> io::Result<Option<bool>> {
    let out = git(root)
        .args(["config", "--local", "--type=bool", "--get", key])
        .output()?;
    match out.status.code() {
        Some(0) => Ok(Some(out.stdout.trim_ascii() == b"true")),
        Some(1) => Ok(None),
        _ => Err(err(format!(
            "git config failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

fn local_set(root: &Path, key: &str, value: Option<&str>) -> io::Result<()> {
    let mut cmd = git(root);
    cmd.args(["config", "--local"]);
    match value {
        Some(value) => cmd.args([key, value]),
        None => cmd.args(["--unset-all", key]),
    };
    let out = cmd.output()?;
    // Exit status 5 means there was nothing to unset.
    let nothing_to_unset = value.is_none() && out.status.code() == Some(5);
    if !out.status.success() && !nothing_to_unset {
        return Err(err(format!(
            "git config failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

fn opted_in() -> io::Result<bool> {
    Ok(!matches!(read_state()?.0.state, "missing" | "unsupported"))
}

fn repository(action: &str, path: &Path) -> io::Result<()> {
    let _lock = match action {
        "exclude" | "include" => Some(app_lock(&ensure_data_dir()?)?),
        _ => None,
    };
    let repo = repo::load(path, false)?;
    let root = &repo.trees[0].path;
    match action {
        "track" => {
            if !opted_in()? {
                return Err(err(
                    "The global hook is not installed. Nothing was tracked.",
                ));
            }
            repo::track(&repo)?;
        }
        "untrack" => repo::untrack(&repo)?,
        "exclude" => {
            local_set(root, "mac-apfs-tool.excluded", Some("true"))?;
            local_set(root, "hook.mac-apfs-tool.enabled", Some("false"))?;
            repo::untrack(&repo)?;
        }
        _ => {
            // Only undo what exclude did. A user's own enabled=false stays.
            if local_bool(root, "mac-apfs-tool.excluded")? == Some(true) {
                if local_bool(root, "hook.mac-apfs-tool.enabled")? == Some(false) {
                    local_set(root, "hook.mac-apfs-tool.enabled", None)?;
                }
                local_set(root, "mac-apfs-tool.excluded", None)?;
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

fn slot(root: &Path, event: &str) -> io::Result<Option<Slot>> {
    let out = git(root).args(["hook", "list", "-z", event]).output()?;
    // Exit status 1 only means that there are no hooks for the event.
    if !matches!(out.status.code(), Some(0 | 1)) {
        return Ok(None);
    }
    let mut slot = Slot::Absent;
    for item in out.stdout.split(|&b| b == 0) {
        if item == NAME.as_bytes() {
            slot = Slot::On;
        } else if item == format!("disabled\t{NAME}").as_bytes() {
            slot = Slot::Off;
        }
    }
    Ok(Some(slot))
}

// True when the effective command is the one from our fragment.
fn command_is_ours(root: &Path, fragment: &Path) -> io::Result<bool> {
    let out = git(root)
        .args(["config", "--show-origin", "-z", "--get-all"])
        .arg(format!("{KEY_PREFIX}command"))
        .output()?;
    let mut parts: Vec<_> = out.stdout.split(|&b| b == 0).collect();
    parts.pop();
    Ok(out.status.success()
        && parts
            .chunks_exact(2)
            .next_back()
            .and_then(|c| c[0].strip_prefix(b"file:"))
            .is_some_and(|p| same_file(Path::new(OsStr::from_bytes(p)), fragment)))
}

fn coverage_of(roots: &[PathBuf]) -> io::Result<&'static str> {
    let probe = probe();
    let Some(first) = roots.first() else {
        return Ok("unknown");
    };
    if !probe.runs || !probe.format {
        return Ok("unknown");
    }
    let fragment = fragment_path()?;
    let (mut on, mut off, mut disabled, mut mixed, mut foreign) = (0, 0, 0, false, false);
    for root in roots {
        let mut slots = Vec::new();
        for event in HOOKS {
            let Some(s) = slot(root, event)? else {
                return Ok("unknown");
            };
            slots.push(s);
        }
        match (slots[0], slots[1]) {
            (Slot::On, Slot::On) => {
                on += 1;
                foreign |= !command_is_ours(root, &fragment)?;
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
            if foreign { "unknown" } else { "covered" }
        } else if off > 0 {
            "off"
        } else if local_bool(first, "mac-apfs-tool.excluded")? == Some(true) {
            "excluded"
        } else {
            "user-disabled"
        },
    )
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

fn append_discovery(root: &Path, common: &Path) -> io::Result<()> {
    // Never creates the data directory: without it nothing was ever opted in.
    let dir = data_dir()?;
    let lock = open_safe(&dir.join(QUEUE_LOCK), true)?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    let queue = open_safe(&dir.join(QUEUE), true)?;
    let Some(data) = read_all(&queue, QUEUE_CAP)? else {
        return Ok(());
    };
    let key = common.as_os_str().as_bytes();
    if parse_queue(&data)
        .iter()
        .any(|r| r.common_bytes().as_deref() == Some(key))
    {
        return Ok(());
    }
    // A torn last line must not swallow the new record.
    let mut line = Vec::new();
    if data.last().is_some_and(|&b| b != b'\n') {
        line.push(b'\n');
    }
    line.extend(serde_json::to_vec(&Record::new(root, common))?);
    line.push(b'\n');
    if data.len() as u64 + line.len() as u64 > QUEUE_CAP {
        return Ok(());
    }
    queue.write_all_at(&line, data.len() as u64)
}

fn read_link_file(path: &Path) -> io::Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > 4096 {
        return Err(err("Unexpected Git directory file"));
    }
    fs::read(path)
}

// Finds the Git directory without starting Git.
fn git_dir(cwd: &Path) -> io::Result<PathBuf> {
    if let Some(dir) = env("GIT_DIR") {
        return Ok(cwd.join(dir));
    }
    let dot = cwd.join(".git");
    if fs::symlink_metadata(&dot)?.is_dir() {
        return Ok(dot);
    }
    let text = read_link_file(&dot)?;
    let target = text
        .strip_prefix(b"gitdir: ")
        .ok_or_else(|| err("Unexpected .git file"))?;
    let end = target
        .iter()
        .position(|&b| b == b'\n')
        .unwrap_or(target.len());
    Ok(cwd.join(OsStr::from_bytes(&target[..end])))
}

fn common_dir(git_dir: &Path) -> io::Result<PathBuf> {
    if let Some(dir) = env("GIT_COMMON_DIR") {
        return std::path::absolute(dir)?.canonicalize();
    }
    match read_link_file(&git_dir.join("commondir")) {
        Ok(text) => {
            let end = text.iter().position(|&b| b == b'\n').unwrap_or(text.len());
            git_dir.join(OsStr::from_bytes(&text[..end])).canonicalize()
        }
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

/// `mac-apfs-tool hook` in global mode. Never prints and never fails: a worker
/// does the work and the process ends after the budget whatever happened.
pub fn hook() {
    let (done, wait) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().spawn(move || {
        let _ = notify();
        let _ = done.send(());
    });
    if spawned.is_ok() {
        let _ = wait.recv_timeout(HOOK_BUDGET);
    }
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
            Err(TryLockError::WouldBlock) => return Err(err("The discovery queue is busy")),
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
}

fn read_queue(dir: &Path) -> io::Result<Vec<Record>> {
    match open_safe(&dir.join(QUEUE), false) {
        Ok(file) => Ok(read_all(&file, QUEUE_CAP)?
            .map(|data| parse_queue(&data))
            .ok_or_else(|| err("The discovery queue is larger than expected"))?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e),
    }
}

fn print_queue(records: &[Record]) -> io::Result<()> {
    println!("{}", serde_json::json!({ "discovered": records }));
    Ok(())
}

fn discovered(action: &str, target: Option<&OsStr>) -> io::Result<()> {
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
            records
                .into_iter()
                .filter(|r| {
                    r.common_bytes().is_none_or(|c| {
                        c != wanted
                            && canonical
                                .as_ref()
                                .is_none_or(|p| p.as_os_str().as_bytes() != c)
                    })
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
        (Some("global"), Some("status"), 3) => print(&read_state()?.0),
        (Some("global"), Some("repair"), 3) => repair(),
        (Some("global"), Some(action @ ("install" | "remove")), 5)
            if args[3] == "--destination" =>
        {
            if action == "install" {
                install(&args[4])
            } else {
                remove(&args[4])
            }
        }
        (Some(action @ ("exclude" | "include" | "track" | "untrack")), _, 3) => {
            repository(action, Path::new(&args[2]))
        }
        (Some("discovered"), Some(action @ ("list" | "clear")), 3) => discovered(action, None),
        (Some("discovered"), Some("drop"), 4) => discovered("drop", Some(&args[3])),
        _ => Err(err(crate::USAGE)),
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
}
