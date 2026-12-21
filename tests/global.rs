#![cfg(target_os = "macos")]
//! The opt-in global Git hook. Every test runs with its own Git configuration,
//! home, XDG directory and data directory, and never touches the real ones.

use serde_json::Value;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_mac-apfs-tool");
const CAP: usize = 256 * 1024;

struct Env {
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    gc: PathBuf,
    explicit: bool,
    path: Option<String>,
}

impl Env {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mac-apfs-tool-global-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        Env {
            data: root.join("data"),
            gc: root.join("gitconfig"),
            home,
            root,
            explicit: true,
            path: None,
        }
    }

    fn cmd(&self, bin: &str, dir: &Path) -> Command {
        let mut c = Command::new(bin);
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            if text.starts_with("GIT_")
                || text.starts_with("MAC_APFS_TOOL_")
                || text == "XDG_CONFIG_HOME"
            {
                c.env_remove(name);
            }
        }
        c.current_dir(dir)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@localhost")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@localhost")
            .env("MAC_APFS_TOOL_DATA_DIR", &self.data);
        if self.explicit {
            c.env("GIT_CONFIG_GLOBAL", &self.gc);
        }
        if let Some(path) = &self.path {
            c.env("PATH", path);
        }
        c
    }

    fn cli_in(&self, dir: &Path, args: &[&str]) -> Output {
        self.cmd(BIN, dir).args(args).output().unwrap()
    }

    fn cli(&self, args: &[&str]) -> Output {
        self.cli_in(&self.root, args)
    }

    fn json_in(&self, dir: &Path, args: &[&str]) -> Value {
        serde_json::from_str(&ok(self.cli_in(dir, args))).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        self.json_in(&self.root, args)
    }

    fn status(&self) -> Value {
        self.json(&["hooks", "global", "status"])
    }

    fn destination(&self) -> String {
        self.status()["destination"].as_str().unwrap().to_string()
    }

    fn install_with(&self, bin: &str) -> Output {
        let out = self
            .cmd(bin, &self.root)
            .args(["hooks", "global", "status"])
            .output()
            .unwrap();
        let status: Value = serde_json::from_slice(&out.stdout).unwrap();
        let dest = status["destination"].as_str().unwrap();
        self.cmd(bin, &self.root)
            .args(["hooks", "global", "install", "--destination", dest])
            .output()
            .unwrap()
    }

    fn install(&self) -> Value {
        serde_json::from_str(&ok(self.install_with(BIN))).unwrap()
    }

    fn remove(&self) -> Output {
        let dest = self.destination();
        self.cli(&["hooks", "global", "remove", "--destination", &dest])
    }

    fn git_raw(&self, dir: &Path, args: &[&str]) -> Output {
        self.cmd("git", dir).args(args).output().unwrap()
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        ok(self.git_raw(dir, args))
    }

    fn repo(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        self.git(&self.root, &["init", "-q", "--template=", name]);
        self.git(&path, &["commit", "-q", "--allow-empty", "-m", "fixture"]);
        path
    }

    fn fragment(&self) -> PathBuf {
        self.data.join("git-hook.gitconfig")
    }

    fn queue(&self) -> Vec<Value> {
        self.json(&["hooks", "discovered", "list"])["discovered"]
            .as_array()
            .unwrap()
            .clone()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn ok(out: Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn fails(out: &Output, needle: &str) {
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains(needle), "{needle:?} not in {stderr}");
}

fn marker(repo: &Path) -> PathBuf {
    repo.join(".git/mac-apfs-tool-worktrees-changed")
}

fn age(path: &Path) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(1000))
        .unwrap();
}

fn touched(path: &Path) -> bool {
    path.metadata().unwrap().modified().unwrap() > UNIX_EPOCH + Duration::from_secs(2000)
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::MetadataExt;
    path.metadata().unwrap().mode() & 0o777
}

#[test]
fn install_status_remove_round_trip() {
    let e = Env::new();
    let status = e.status();
    assert_eq!(status["state"], "missing");
    assert_eq!(status["destination"], e.gc.to_str().unwrap());
    assert!(status["destination_target"].is_null());
    assert_eq!(status["reasons"].as_array().unwrap().len(), 0);
    assert!(
        status["git_version"]
            .as_str()
            .unwrap()
            .starts_with("git version ")
    );
    assert!(status["git_path"].as_str().unwrap().ends_with("/git"));
    assert_eq!(
        status["executable"],
        Path::new(BIN).canonicalize().unwrap().to_str().unwrap()
    );
    assert!(!e.data.exists());

    let installed = e.install();
    assert_eq!(installed["state"], "installed");
    assert_eq!(installed["fragment"], e.fragment().to_str().unwrap());
    assert_eq!(mode(&e.data), 0o700);
    assert_eq!(mode(&e.fragment()), 0o600);
    let fragment = fs::read_to_string(e.fragment()).unwrap();
    assert!(fragment.starts_with("[hook \"mac-apfs-tool\"]\n"));
    assert!(fragment.contains("\tevent = post-checkout\n\tevent = post-merge\n"));
    let config = fs::read_to_string(&e.gc).unwrap();
    assert!(config.contains(e.fragment().to_str().unwrap()), "{config}");
    let command = e.git(
        &e.root,
        &[
            "config",
            "--global",
            "--includes",
            "--get",
            "hook.mac-apfs-tool.command",
        ],
    );
    assert!(command.starts_with("__mat() { [ -x '"), "{command}");
    assert!(command.contains("MAC_APFS_TOOL_HOOK=global"));
    assert!(command.trim_end().ends_with("; return 0; }; __mat"));
    assert_eq!(e.status()["state"], "installed");

    // Installing again does not duplicate the include.
    assert_eq!(e.install()["state"], "installed");
    assert_eq!(fs::read_to_string(&e.gc).unwrap(), config);

    fs::write(e.fragment(), "outdated\n").unwrap();
    assert_eq!(e.status()["state"], "stale");
    assert_eq!(e.json(&["hooks", "global", "repair"])["state"], "installed");
    assert_eq!(fs::read_to_string(e.fragment()).unwrap(), fragment);

    let removed: Value = serde_json::from_str(&ok(e.remove())).unwrap();
    assert_eq!(removed["state"], "missing");
    assert!(!e.fragment().exists());
    assert!(!fs::read_to_string(&e.gc).unwrap().contains("include"));
    assert_eq!(
        serde_json::from_str::<Value>(&ok(e.remove())).unwrap()["state"],
        "missing"
    );
    assert_eq!(e.status()["state"], "missing");
}

#[test]
fn global_enabled_false_is_reported_as_disabled() {
    let e = Env::new();
    e.install();
    e.git(
        &e.root,
        &["config", "--global", "hook.mac-apfs-tool.enabled", "false"],
    );
    assert_eq!(e.status()["state"], "disabled");
    let repo = e.repo("repo");
    assert_eq!(
        e.json_in(&repo, &["repo", "inspect", "."])["global"],
        "user-disabled"
    );
}

#[test]
fn symlinked_destination_is_reported_and_written_through() {
    let mut e = Env::new();
    e.explicit = false;
    let real = e.root.join("dotfiles-gitconfig");
    File::create(&real).unwrap();
    let link = e.home.join(".gitconfig");
    symlink(&real, &link).unwrap();
    let status = e.status();
    assert_eq!(status["destination"], link.to_str().unwrap());
    assert_eq!(status["destination_target"], real.to_str().unwrap());
    assert_eq!(e.install()["state"], "installed");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        fs::read_to_string(&real)
            .unwrap()
            .contains(e.fragment().to_str().unwrap())
    );
    ok(e.remove());
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(!fs::read_to_string(&real).unwrap().contains("include"));
}

#[test]
fn destination_follows_gits_own_choice() {
    let mut e = Env::new();
    let user = e.home.join(".gitconfig");
    let xdg = e.home.join(".config/git/config");

    e.explicit = false;
    assert_eq!(
        e.destination(),
        user.to_str().unwrap(),
        "neither file exists"
    );

    fs::create_dir_all(xdg.parent().unwrap()).unwrap();
    File::create(&xdg).unwrap();
    assert_eq!(e.destination(), xdg.to_str().unwrap(), "XDG only");
    assert_eq!(e.install()["state"], "installed");
    assert!(fs::read_to_string(&xdg).unwrap().contains("include"));
    assert!(!user.exists());
    ok(e.remove());

    File::create(&user).unwrap();
    assert_eq!(e.destination(), user.to_str().unwrap(), "both files");
    assert_eq!(e.install()["state"], "installed");
    assert!(fs::read_to_string(&user).unwrap().contains("include"));
    assert!(!fs::read_to_string(&xdg).unwrap().contains("include"));
    ok(e.remove());

    e.explicit = true;
    assert_eq!(
        e.destination(),
        e.gc.to_str().unwrap(),
        "GIT_CONFIG_GLOBAL wins"
    );
}

#[test]
fn a_changed_destination_is_refused_and_nothing_changes() {
    let mut e = Env::new();
    e.explicit = false;
    let user = e.home.join(".gitconfig");
    let xdg = e.home.join(".config/git/config");
    fs::create_dir_all(xdg.parent().unwrap()).unwrap();
    File::create(&xdg).unwrap();
    let seen = e.destination();
    assert_eq!(seen, xdg.to_str().unwrap());
    // The user creates ~/.gitconfig after the app read the status.
    File::create(&user).unwrap();
    let out = e.cli(&["hooks", "global", "install", "--destination", &seen]);
    fails(&out, "destination changed");
    let out = e.cli(&["hooks", "global", "remove", "--destination", &seen]);
    fails(&out, "destination changed");
    assert!(!e.fragment().exists());
    assert_eq!(fs::read(&xdg).unwrap(), b"");
    assert_eq!(fs::read(&user).unwrap(), b"");
    let out = e.cli(&["hooks", "global", "install", "--destination", "/nowhere"]);
    fails(&out, "destination changed");
    let out = e.cli(&["hooks", "global", "install"]);
    assert!(!out.status.success());
}

#[test]
fn foreign_keys_conflict_but_removal_still_works() {
    let e = Env::new();
    e.install();
    let before = fs::read(e.fragment()).unwrap();
    let foreign = e.root.join("foreign.cfg");
    fs::write(&foreign, "[hook \"mac-apfs-tool\"]\n\tevent = pre-push\n").unwrap();
    let mut config = fs::OpenOptions::new().append(true).open(&e.gc).unwrap();
    writeln!(config, "[include]\n\tpath = {}", foreign.display()).unwrap();
    drop(config);

    let status = e.status();
    assert_eq!(status["state"], "conflict");
    let reasons = status["reasons"].to_string();
    assert!(
        reasons.contains("Foreign key hook.mac-apfs-tool.event"),
        "{reasons}"
    );
    let out = e.cli(&[
        "hooks",
        "global",
        "install",
        "--destination",
        &e.destination(),
    ]);
    fails(&out, "conflict");
    assert_eq!(fs::read(e.fragment()).unwrap(), before);

    let removed: Value = serde_json::from_str(&ok(e.remove())).unwrap();
    assert_eq!(removed["state"], "conflict", "the foreign key is reported");
    assert!(!e.fragment().exists());
    let config = fs::read_to_string(&e.gc).unwrap();
    assert!(!config.contains("git-hook.gitconfig"), "{config}");
    assert!(config.contains("foreign.cfg"));
}

#[test]
fn duplicate_and_indirect_registrations_are_conflicts() {
    let e = Env::new();
    e.install();
    let fragment = e.fragment();
    let fragment = fragment.to_str().unwrap();
    e.git(
        &e.root,
        &["config", "--global", "--add", "include.path", fragment],
    );
    let status = e.status();
    assert_eq!(status["state"], "conflict");
    assert!(status["reasons"].to_string().contains("more than once"));
    fails(
        &e.cli(&[
            "hooks",
            "global",
            "install",
            "--destination",
            &e.destination(),
        ]),
        "conflict",
    );
    assert_eq!(
        serde_json::from_str::<Value>(&ok(e.remove())).unwrap()["state"],
        "missing"
    );
    assert!(!fs::read_to_string(&e.gc).unwrap().contains("git-hook"));

    e.install();
    let other = e.root.join("other.cfg");
    fs::write(&other, format!("[include]\n\tpath = {fragment}\n")).unwrap();
    fs::write(&e.gc, format!("[include]\n\tpath = {}\n", other.display())).unwrap();
    let status = e.status();
    assert_eq!(status["state"], "conflict");
    assert!(
        status["reasons"]
            .to_string()
            .contains("another included file")
    );
    fails(
        &e.cli(&[
            "hooks",
            "global",
            "install",
            "--destination",
            &e.destination(),
        ]),
        "conflict",
    );
    fails(&e.remove(), "another included file");
}

#[test]
fn a_busy_app_lock_stops_mutations_but_not_status() {
    let e = Env::new();
    fs::create_dir(&e.data).unwrap();
    fs::set_permissions(&e.data, fs::Permissions::from_mode(0o700)).unwrap();
    let held = File::create(e.data.join("hooks.lock")).unwrap();
    held.lock().unwrap();
    let dest = e.destination();
    fails(
        &e.cli(&["hooks", "global", "install", "--destination", &dest]),
        "Another operation is in progress",
    );
    fails(
        &e.cli(&["hooks", "global", "remove", "--destination", &dest]),
        "Another operation is in progress",
    );
    fails(
        &e.cli(&["hooks", "global", "repair"]),
        "Another operation is in progress",
    );
    let repo = e.repo("repo");
    fails(
        &e.cli_in(&repo, &["hooks", "exclude", "."]),
        "Another operation is in progress",
    );
    assert!(!e.gc.exists());
    assert_eq!(e.status()["state"], "missing");
    drop(held);
    assert_eq!(e.install()["state"], "installed");
}

#[test]
fn checkout_switch_merge_and_worktree_add_touch_a_tracked_marker() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.json_in(&repo, &["hooks", "track", "."]);
    let marker = marker(&repo);
    assert!(marker.is_file());
    let step = |what: &str, args: &[&str], dir: &Path| {
        age(&marker);
        e.git(dir, args);
        assert!(touched(&marker), "{what} did not touch the marker");
    };
    step("checkout", &["checkout", "-q", "-b", "feature"], &repo);
    e.git(
        &repo,
        &["commit", "-q", "--allow-empty", "-m", "feature work"],
    );
    step("switch", &["switch", "-q", "-"], &repo);
    step("merge", &["merge", "-q", "--no-edit", "feature"], &repo);
    step(
        "worktree add",
        &["worktree", "add", "-q", "-b", "other", "../linked"],
        &repo,
    );
    step(
        "checkout in a linked worktree",
        &["checkout", "-q", "-b", "more"],
        &e.root.join("linked"),
    );
    assert_eq!(e.queue().len(), 0, "a tracked repository is never queued");
}

#[test]
fn git_passes_the_three_post_checkout_arguments_to_the_cli() {
    let e = Env::new();
    let status = e.install();
    let exe = status["executable"].as_str().unwrap();
    let recorder = e.root.join("record.sh");
    let log = e.root.join("record.log");
    script(
        &recorder,
        &format!(
            "echo \"$# $@ mode=$MAC_APFS_TOOL_HOOK\" >> '{}'\n",
            log.display()
        ),
    );
    let fragment = fs::read_to_string(e.fragment()).unwrap();
    assert_eq!(fragment.matches(exe).count(), 2);
    fs::write(
        e.fragment(),
        fragment.replace(exe, recorder.to_str().unwrap()),
    )
    .unwrap();

    let repo = e.repo("repo");
    e.git(&repo, &["worktree", "add", "-q", "-b", "wt", "../wt"]);
    e.git(&repo, &["checkout", "-q", "-b", "other"]);
    let log = fs::read_to_string(&log).unwrap();
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    for line in &lines {
        let words: Vec<_> = line.split(' ').collect();
        assert_eq!(&words[..2], ["4", "hook"], "{line}");
        assert_eq!(words[2].len(), 40, "{line}");
        assert_eq!(words[3].len(), 40, "{line}");
        assert_eq!(words[4], "1", "{line}");
        assert_eq!(words[5], "mode=global");
    }
    assert!(
        lines[0]
            .split(' ')
            .nth(2)
            .unwrap()
            .chars()
            .all(|c| c == '0')
    );
}

#[test]
fn quoted_executable_and_data_paths_work() {
    let mut e = Env::new();
    e.data = e.root.join("data dir 'with quote'");
    let bin_dir = e.root.join("bin dir 'q' \"d\"");
    fs::create_dir(&bin_dir).unwrap();
    let copy = bin_dir.join("mac-apfs-tool");
    fs::copy(BIN, &copy).unwrap();
    let copy_str = copy.to_str().unwrap();
    let installed: Value = serde_json::from_str(&ok(e.install_with(copy_str))).unwrap();
    assert_eq!(installed["state"], "installed");
    assert_eq!(
        installed["executable"],
        copy.canonicalize().unwrap().to_str().unwrap()
    );
    let repo = e.repo("repo");
    ok(e.cmd(copy_str, &repo)
        .args(["hooks", "track", "."])
        .output()
        .unwrap());
    age(&marker(&repo));
    e.git(&repo, &["checkout", "-q", "-b", "feature"]);
    assert!(touched(&marker(&repo)));
}

#[test]
fn a_broken_binary_or_payload_never_fails_git() {
    let e = Env::new();
    let bin_dir = e.root.join("bin");
    fs::create_dir(&bin_dir).unwrap();
    let copy = bin_dir.join("mac-apfs-tool");
    fs::copy(BIN, &copy).unwrap();
    let copy_str = copy.to_str().unwrap();
    ok(e.install_with(copy_str));
    let repo = e.repo("repo");
    ok(e.cmd(copy_str, &repo)
        .args(["hooks", "track", "."])
        .output()
        .unwrap());
    let marker = marker(&repo);
    let quiet = |out: Output| {
        assert!(out.status.success(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!stderr.contains("mac-apfs-tool"), "{stderr}");
        assert!(!stderr.to_lowercase().contains("usage"), "{stderr}");
        assert!(out.stdout.is_empty());
    };

    // Missing executable.
    let moved = bin_dir.join("moved");
    fs::rename(&copy, &moved).unwrap();
    age(&marker);
    quiet(e.git_raw(&repo, &["checkout", "-q", "-b", "a"]));
    assert!(!touched(&marker));

    // An older CLI that rejects `hook ARGS` with a usage error.
    script(
        &copy,
        "if [ \"$1\" = hook ] && [ $# -gt 1 ]; then echo usage >&2; exit 1; fi\nexit 0\n",
    );
    quiet(e.git_raw(&repo, &["checkout", "-q", "-b", "b"]));
    assert!(!touched(&marker));

    // A payload error: the marker is not an empty regular file.
    fs::remove_file(&copy).unwrap();
    fs::rename(&moved, &copy).unwrap();
    fs::write(&marker, "not empty").unwrap();
    quiet(e.git_raw(&repo, &["checkout", "-q", "-b", "c"]));
    assert_eq!(fs::read(&marker).unwrap(), b"not empty");

    // The hook itself is silent and exits 0 on the same payload error.
    let out = e
        .cmd(BIN, &repo)
        .args(["hook", "x", "y", "1"])
        .env("MAC_APFS_TOOL_HOOK", "global")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
    // Outside any repository it is just as quiet.
    let out = e
        .cmd(BIN, &e.root)
        .arg("hook")
        .env("MAC_APFS_TOOL_HOOK", "global")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
}

#[test]
fn legacy_hook_calls_keep_their_behaviour() {
    let e = Env::new();
    let repo = e.repo("repo");
    assert!(!marker(&repo).exists());
    ok(e.cli_in(&repo, &["hook"]));
    assert!(marker(&repo).is_file());
    // Arguments are only accepted in global mode, as in older versions.
    let out = e.cli_in(&repo, &["hook", "a", "b", "1"]);
    fails(&out, "Usage");
    let out = e.cli_in(&e.root, &["hook"]);
    assert!(!out.status.success());
}

#[test]
fn the_hook_never_creates_a_marker_and_queues_an_untracked_repo_once() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    for branch in ["a", "b", "c"] {
        e.git(&repo, &["checkout", "-q", "-b", branch]);
    }
    e.git(&repo, &["switch", "-q", "a"]);
    e.git(&repo, &["merge", "-q", "--no-edit", "b"]);
    assert!(!marker(&repo).exists());
    let queue = e.queue();
    assert_eq!(queue.len(), 1, "{queue:?}");
    assert_eq!(queue[0]["common"], repo.join(".git").to_str().unwrap());
    assert_eq!(queue[0]["root"], repo.to_str().unwrap());
    assert!(queue[0]["at"].as_u64().unwrap() > 1_700_000_000);

    // A second repository is queued by its common directory, even when the
    // hook runs in a linked worktree.
    let other = e.repo("other");
    e.git(
        &other,
        &["worktree", "add", "-q", "-b", "wt", "../other-wt"],
    );
    e.git(&other, &["checkout", "-q", "-b", "later"]);
    let queue = e.queue();
    assert_eq!(queue.len(), 2, "{queue:?}");
    assert_eq!(queue[1]["common"], other.join(".git").to_str().unwrap());
    assert!(!marker(&other).exists());

    // Tracking it stops further discovery and starts touching the marker.
    e.json_in(&other, &["hooks", "track", "."]);
    age(&marker(&other));
    e.git(&other, &["checkout", "-q", "-b", "again"]);
    assert!(touched(&marker(&other)));
    assert_eq!(e.queue().len(), 2);

    // Drop and clear.
    let dropped = e.json(&[
        "hooks",
        "discovered",
        "drop",
        other.join(".git").to_str().unwrap(),
    ]);
    assert_eq!(dropped["discovered"].as_array().unwrap().len(), 1);
    assert_eq!(e.queue()[0]["common"], repo.join(".git").to_str().unwrap());
    assert_eq!(
        e.json(&["hooks", "discovered", "clear"])["discovered"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(e.queue().len(), 0);
    assert_eq!(fs::read(e.data.join("discovered.jsonl")).unwrap(), b"");
}

#[test]
fn a_torn_last_line_is_ignored_and_not_extended() {
    let e = Env::new();
    e.install();
    let queue = e.data.join("discovered.jsonl");
    let good = "{\"root\":\"/old\",\"common\":\"/old/.git\",\"at\":1}\n";
    let torn = "{\"root\":\"/tor";
    fs::write(&queue, format!("{good}{torn}")).unwrap();
    assert_eq!(e.queue().len(), 1);
    let repo = e.repo("repo");
    e.git(&repo, &["checkout", "-q", "-b", "feature"]);
    let found = e.queue();
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[1]["common"], repo.join(".git").to_str().unwrap());
    let text = fs::read_to_string(&queue).unwrap();
    assert!(text.starts_with(&format!("{good}{torn}\n")), "{text}");
    for line in text.lines().filter(|l| *l != torn) {
        serde_json::from_str::<Value>(line).unwrap();
    }
    // Clearing compacts the torn line away.
    e.json(&["hooks", "discovered", "drop", "/old/.git"]);
    let text = fs::read_to_string(&queue).unwrap();
    assert!(!text.contains("/tor") && !text.contains("/old"), "{text}");
}

fn spawn_hooks(e: &Env, repos: &[PathBuf]) {
    let kids: Vec<_> = repos
        .iter()
        .map(|repo| {
            e.cmd(BIN, repo)
                .args(["hook", "a", "b", "1"])
                .env("MAC_APFS_TOOL_HOOK", "global")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for kid in kids {
        let out = kid.wait_with_output().unwrap();
        assert!(out.status.success());
        assert!(out.stdout.is_empty() && out.stderr.is_empty());
    }
}

fn queue_commons(e: &Env) -> Vec<String> {
    let text = fs::read_to_string(e.data.join("discovered.jsonl")).unwrap();
    assert!(text.is_empty() || text.ends_with('\n'), "torn queue");
    text.lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["common"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

#[test]
fn concurrent_appenders_stay_within_the_cap_and_never_duplicate() {
    let e = Env::new();
    e.install();
    let repos: Vec<_> = (0..24)
        .map(|i| {
            let name = format!("r{i}");
            e.git(&e.root, &["init", "-q", "--template=", &name]);
            e.root.join(name)
        })
        .collect();

    // Plenty of room: contended appenders may skip, but never corrupt.
    spawn_hooks(&e, &repos);
    let commons = queue_commons(&e);
    let mut unique = commons.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), commons.len());
    assert!(!commons.is_empty() && commons.len() <= 24);
    // Running them again one at a time finds every repository exactly once.
    for repo in &repos {
        spawn_hooks(&e, std::slice::from_ref(repo));
    }
    assert_eq!(queue_commons(&e).len(), 24);

    // Nearly full queue: the cap holds under contention.
    e.json(&["hooks", "discovered", "clear"]);
    let mut full = String::new();
    for i in 0.. {
        let line = format!("{{\"root\":\"/p/{i}\",\"common\":\"/p/{i}/.git\",\"at\":1}}\n");
        if full.len() + line.len() > CAP - 300 {
            break;
        }
        full.push_str(&line);
    }
    let prefilled = full.lines().count();
    fs::write(e.data.join("discovered.jsonl"), &full).unwrap();
    spawn_hooks(&e, &repos);
    let size = fs::metadata(e.data.join("discovered.jsonl")).unwrap().len() as usize;
    assert!(size <= CAP, "{size} > {CAP}");
    let commons = queue_commons(&e);
    assert!(
        commons.len() <= prefilled + 2,
        "{} appended",
        commons.len() - prefilled
    );
    let mut unique = commons.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), commons.len());
}

#[test]
fn unsafe_queue_files_are_refused_without_blocking_git() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let queue = e.data.join("discovered.jsonl");
    let victim = e.root.join("victim");
    fs::write(&victim, "keep").unwrap();

    symlink(&victim, &queue).unwrap();
    e.git(&repo, &["checkout", "-q", "-b", "a"]);
    assert_eq!(fs::read(&victim).unwrap(), b"keep");
    assert!(!e.cli(&["hooks", "discovered", "list"]).status.success());
    assert!(!e.cli(&["hooks", "discovered", "clear"]).status.success());
    assert_eq!(fs::read(&victim).unwrap(), b"keep");
    fs::remove_file(&queue).unwrap();

    ok(Command::new("mkfifo").arg(&queue).output().unwrap());
    let start = Instant::now();
    e.git(&repo, &["checkout", "-q", "-b", "b"]);
    assert!(start.elapsed() < Duration::from_secs(5));
    fails(&e.cli(&["hooks", "discovered", "list"]), "Unsafe file type");
    fs::remove_file(&queue).unwrap();

    let lock = e.data.join("discovered.lock");
    let _ = fs::remove_file(&lock);
    symlink(&victim, &lock).unwrap();
    e.git(&repo, &["checkout", "-q", "-b", "c"]);
    assert_eq!(fs::read(&victim).unwrap(), b"keep");
    assert!(!queue.exists());
    fs::remove_file(&lock).unwrap();

    // A hard-linked queue is refused as well.
    fs::write(&queue, "").unwrap();
    fs::hard_link(&queue, e.root.join("second-name")).unwrap();
    e.git(&repo, &["checkout", "-q", "-b", "d"]);
    assert_eq!(fs::read(&queue).unwrap(), b"");
}

#[test]
fn a_held_queue_lock_never_delays_git() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    fs::write(e.data.join("discovered.lock"), "").unwrap();
    let held = File::open(e.data.join("discovered.lock")).unwrap();
    held.lock().unwrap();
    let start = Instant::now();
    let out = e
        .cmd(BIN, &repo)
        .args(["hook", "a", "b", "1"])
        .env("MAC_APFS_TOOL_HOOK", "global")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert!(
        start.elapsed() < Duration::from_millis(1500),
        "{:?}",
        start.elapsed()
    );
    e.git(&repo, &["checkout", "-q", "-b", "feature"]);
    drop(held);
    assert_eq!(e.queue().len(), 0, "nothing was appended while it was held");
}

#[test]
fn exclude_and_include_round_trip() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let tracked = e.json_in(&repo, &["hooks", "track", "."]);
    assert_eq!(tracked["global"], "covered");
    let local = |key: &str| {
        e.git_raw(&repo, &["config", "--local", "--get", key])
            .stdout
    };

    let excluded = e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(excluded["global"], "excluded");
    assert_eq!(local("hook.mac-apfs-tool.enabled"), b"false\n");
    assert_eq!(local("mac-apfs-tool.excluded"), b"true\n");
    assert!(!marker(&repo).exists());
    e.git(&repo, &["checkout", "-q", "-b", "feature"]);
    assert!(!marker(&repo).exists());
    assert_eq!(
        e.queue().len(),
        0,
        "an excluded repository is not rediscovered"
    );
    assert_eq!(
        e.json_in(&repo, &["hooks", "status", "."])["global"],
        "excluded"
    );

    let included = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(included["global"], "covered");
    assert!(local("hook.mac-apfs-tool.enabled").is_empty());
    assert!(local("mac-apfs-tool.excluded").is_empty());
    assert!(marker(&repo).is_file());
    age(&marker(&repo));
    e.git(&repo, &["checkout", "-q", "-b", "second"]);
    assert!(touched(&marker(&repo)));
}

#[test]
fn a_users_own_enabled_false_is_preserved() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.git(
        &repo,
        &["config", "--local", "hook.mac-apfs-tool.enabled", "false"],
    );
    assert_eq!(
        e.json_in(&repo, &["hooks", "status", "."])["global"],
        "user-disabled"
    );
    let out = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(out["global"], "user-disabled");
    assert_eq!(
        e.git(&repo, &["config", "--local", "hook.mac-apfs-tool.enabled"]),
        "false\n"
    );
    // Excluding on top of it and including again keeps the tagged state clean.
    e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(
        e.json_in(&repo, &["hooks", "include", "."])["global"],
        "covered"
    );
}

#[test]
fn a_worktree_scoped_override_makes_coverage_partial() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.json_in(&repo, &["hooks", "track", "."]);
    e.git(&repo, &["worktree", "add", "-q", "-b", "wt", "../wt"]);
    assert_eq!(
        e.json_in(&repo, &["repo", "inspect", "."])["global"],
        "covered"
    );
    e.git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    e.git(
        &repo,
        &[
            "config",
            "--worktree",
            "hook.mac-apfs-tool.enabled",
            "false",
        ],
    );
    let inspect = e.json_in(&repo, &["repo", "inspect", "."]);
    assert_eq!(inspect["global"], "partial");
    assert_eq!(inspect["trees"].as_array().unwrap().len(), 2);
}

#[test]
fn a_local_override_of_the_command_is_not_reported_as_covered() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.git(
        &repo,
        &["config", "--local", "hook.mac-apfs-tool.command", "true"],
    );
    assert_eq!(
        e.json_in(&repo, &["repo", "inspect", "."])["global"],
        "unknown"
    );
}

#[test]
fn unsupported_git_is_reported_and_blocks_install() {
    let mut e = Env::new();
    let fake = e.root.join("fake");
    fs::create_dir(&fake).unwrap();
    script(
        &fake.join("git"),
        "if [ \"$1\" = --version ]; then echo 'git version 2.30.0'; exit 0; fi\nexit 1\n",
    );
    e.path = Some(format!("{}:/usr/bin:/bin", fake.display()));
    let status = e.status();
    assert_eq!(status["state"], "unsupported");
    assert_eq!(status["git_version"], "git version 2.30.0");
    assert_eq!(status["git_path"], fake.join("git").to_str().unwrap());
    assert!(!status["reasons"].as_array().unwrap().is_empty());
    fails(
        &e.cli(&[
            "hooks",
            "global",
            "install",
            "--destination",
            &e.destination(),
        ]),
        "unsupported",
    );
    assert!(!e.fragment().exists() && !e.gc.exists());

    // No git at all.
    let empty = e.root.join("empty");
    fs::create_dir(&empty).unwrap();
    e.path = Some(empty.display().to_string());
    let status = e.status();
    assert_eq!(status["state"], "unsupported");
    assert!(status["git_path"].is_null() && status["git_version"].is_null());
}

#[test]
fn non_utf8_paths_are_kept_as_base64_in_the_queue() {
    let e = Env::new();
    e.install();
    // APFS refuses such names, so the queue file is written by hand.
    let common = b"/x/\xff/.git";
    let encoded = "L3gv/y8uZ2l0";
    let queue = e.data.join("discovered.jsonl");
    fs::write(
        &queue,
        format!(
            "{{\"root_b64\":\"L3gv/w==\",\"common_b64\":\"{encoded}\",\"at\":5}}\n{{\"root\":\"/u\",\"common\":\"/u/.git\",\"at\":6}}\n"
        ),
    )
    .unwrap();
    let list = e.queue();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["common_b64"], encoded);
    assert!(list[0].get("common").is_none());
    let out = e
        .cmd(BIN, &e.root)
        .args(["hooks", "discovered", "drop"])
        .arg(OsStr::from_bytes(common))
        .output()
        .unwrap();
    let left: Value = serde_json::from_str(&ok(out)).unwrap();
    assert_eq!(left["discovered"].as_array().unwrap().len(), 1);
    assert_eq!(left["discovered"][0]["common"], "/u/.git");
}

#[test]
fn track_is_gated_on_opt_in_and_untrack_respects_local_scripts() {
    let e = Env::new();
    let repo = e.repo("repo");
    fails(&e.cli_in(&repo, &["hooks", "track", "."]), "not installed");
    assert!(!marker(&repo).exists());

    e.install();
    e.json_in(&repo, &["hooks", "track", "."]);
    assert_eq!(fs::metadata(marker(&repo)).unwrap().len(), 0);
    e.json_in(&repo, &["hooks", "untrack", "."]);
    assert!(!marker(&repo).exists());
    e.json_in(&repo, &["hooks", "untrack", "."]);

    // Managed local scripts still depend on the marker.
    assert_eq!(
        e.json_in(&repo, &["hooks", "install", "."])["hooks"],
        "installed"
    );
    e.json_in(&repo, &["hooks", "track", "."]);
    e.json_in(&repo, &["hooks", "untrack", "."]);
    assert!(marker(&repo).is_file());
    e.json_in(&repo, &["hooks", "remove", "."]);
    e.json_in(&repo, &["hooks", "untrack", "."]);
    assert!(!marker(&repo).exists());

    // A marker with content is somebody else's file.
    fs::write(marker(&repo), "mine").unwrap();
    e.json_in(&repo, &["hooks", "untrack", "."]);
    assert_eq!(fs::read(marker(&repo)).unwrap(), b"mine");
}

#[test]
fn repository_json_gains_only_the_global_field() {
    let e = Env::new();
    let repo = e.repo("repo");
    let before = e.json_in(&repo, &["repo", "inspect", "."]);
    assert_eq!(before["global"], "off");
    e.install();
    let after = e.json_in(&repo, &["repo", "inspect", "."]);
    assert_eq!(after["global"], "covered");
    let mut keys: Vec<_> = after.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "common", "global", "hooks", "missing", "omitted", "replaced", "scope", "signal",
            "trees"
        ]
    );
    assert!(
        e.json_in(&repo, &["repo", "scan", "."])
            .get("global")
            .is_some()
    );
    // Local hook installation keeps its original output.
    let local = e.json_in(&repo, &["hooks", "install", "."]);
    assert!(local.get("global").is_none());
    assert_eq!(local["hooks"], "installed");
}
