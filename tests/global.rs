#![cfg(target_os = "macos")]
//! The opt-in global Git hook. Every test runs with its own Git configuration,
//! home, XDG directory and data directory, and never touches the real ones.

use serde_json::Value;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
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
    lang: Option<&'static str>,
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
            lang: None,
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
        if let Some(lang) = self.lang {
            c.env("MAC_APFS_TOOL_LANG", lang);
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
        let target = status["destination_target"].as_str().unwrap();
        self.cmd(bin, &self.root)
            .args([
                "hooks",
                "global",
                "install",
                "--destination",
                dest,
                "--target",
                target,
            ])
            .output()
            .unwrap()
    }

    fn install(&self) -> Value {
        serde_json::from_str(&ok(self.install_with(BIN))).unwrap()
    }

    // `install` or `remove` with the destination and target the status shows.
    fn action(&self, action: &str) -> Output {
        let status = self.status();
        let dest = status["destination"].as_str().unwrap();
        let target = status["destination_target"].as_str().unwrap();
        self.cli(&[
            "hooks",
            "global",
            action,
            "--destination",
            dest,
            "--target",
            target,
        ])
    }

    fn remove(&self) -> Output {
        self.action("remove")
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

    // The installation-specific hook name from the status.
    fn name(&self) -> String {
        self.status()["name"].as_str().unwrap().to_string()
    }

    // `hook.<name>.<var>`
    fn key(&self, var: &str) -> String {
        format!("hook.{}.{var}", self.name())
    }

    // A git that does what the real one does, except for the given shell case.
    fn wrapper(&mut self, label: &str, case: &str) -> PathBuf {
        let real = self.status()["git_path"].as_str().unwrap().to_string();
        let dir = self.root.join(format!("wrapper-{label}"));
        fs::create_dir(&dir).unwrap();
        script(&dir.join("git"), &format!("{case}\nexec '{real}' \"$@\"\n"));
        self.path = Some(format!("{}:/usr/bin:/bin", dir.display()));
        dir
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

// The hook now runs detached, after Git has returned: poll for its effects.
fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn touched_soon(path: &Path) -> bool {
    wait_for(|| touched(path))
}

// Gives detached hooks time to finish before asserting that nothing happened.
fn settle() {
    std::thread::sleep(Duration::from_millis(600));
}

fn queue_len_soon(e: &Env, len: usize) -> bool {
    wait_for(|| e.queue().len() == len)
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::MetadataExt;
    path.metadata().unwrap().mode() & 0o777
}

const HEADER: &str =
    "# mac-apfs-tool: managed global Git hook. Do not edit; the app rewrites this file.\n";

// The exact text the app appends to the global configuration.
fn global_block(e: &Env) -> String {
    format!(
        "[include]\n\t# mac-apfs-tool global hook\n\tpath = \"{}\"\n",
        e.fragment().display()
    )
}

// What removal leaves in the fragment: the header and no hook.
fn assert_inert(e: &Env) {
    assert_eq!(fs::read_to_string(e.fragment()).unwrap(), HEADER);
}

#[test]
fn install_status_remove_round_trip() {
    let e = Env::new();
    let status = e.status();
    assert_eq!(status["state"], "missing");
    assert_eq!(status["destination"], e.gc.to_str().unwrap());
    assert_eq!(status["destination_target"], status["destination"]);
    assert!(status["name"].is_null(), "no id before the first install");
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
    let name = installed["name"].as_str().unwrap().to_string();
    assert!(
        name.starts_with("mac-apfs-tool-")
            && name.len() == "mac-apfs-tool-".len() + 8
            && name["mac-apfs-tool-".len()..]
                .chars()
                .all(|c| matches!(c, '0'..='9' | 'a'..='f')),
        "{name}"
    );
    assert_eq!(
        fs::read_to_string(e.data.join("hook-id")).unwrap(),
        format!("{}\n", &name["mac-apfs-tool-".len()..])
    );
    assert_eq!(mode(&e.data.join("hook-id")), 0o600);
    let fragment = fs::read_to_string(e.fragment()).unwrap();
    assert!(
        fragment.starts_with(
            "# mac-apfs-tool: managed global Git hook. Do not edit; the app rewrites this file.\n"
        ),
        "{fragment}"
    );
    assert!(fragment.contains(&format!("[hook \"{name}\"]\n")));
    assert!(fragment.contains("\tevent = post-checkout\n\tevent = post-merge\n"));
    let config = fs::read_to_string(&e.gc).unwrap();
    assert_eq!(config, global_block(&e));
    let command = e.git(
        &e.root,
        &[
            "config",
            "--global",
            "--includes",
            "--get",
            &format!("hook.{name}.command"),
        ],
    );
    assert!(command.starts_with("__mat() { exe='"), "{command}");
    assert!(command.contains(
        r#"MAC_APFS_TOOL_HOOK=global-sync exec "$exe" hook "$@" ) </dev/null >/dev/null 2>&1 || :; return 0"#
    ));
    assert!(command.trim_end().ends_with(
        r#"MAC_APFS_TOOL_HOOK=global exec "$exe" hook "$@" ) </dev/null >/dev/null 2>&1 & return 0; }; __mat"#
    ));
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
    // Removal never deletes the fragment: it is rewritten without the hook.
    assert_inert(&e);
    assert_eq!(fs::read_to_string(&e.gc).unwrap(), "");
    assert_eq!(
        serde_json::from_str::<Value>(&ok(e.remove())).unwrap()["state"],
        "missing"
    );
    assert_eq!(e.status()["state"], "missing");
    assert_eq!(e.status()["fragment"], e.fragment().to_str().unwrap());
    // The id outlives the installation: a reinstall keeps the name.
    assert_eq!(e.status()["name"], name);
    assert_eq!(e.install()["name"], name);
    assert_eq!(fs::read_to_string(e.fragment()).unwrap(), fragment);
}

#[test]
fn global_enabled_false_is_reported_as_disabled() {
    let e = Env::new();
    e.install();
    e.git(&e.root, &["config", "--global", &e.key("enabled"), "false"]);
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
    for action in ["install", "remove"] {
        let out = e.cli(&[
            "hooks",
            "global",
            action,
            "--destination",
            &seen,
            "--target",
            &seen,
        ]);
        fails(&out, "Git config destination changed");
    }
    assert!(!e.fragment().exists());
    assert_eq!(fs::read(&xdg).unwrap(), b"");
    assert_eq!(fs::read(&user).unwrap(), b"");
    let out = e.cli(&[
        "hooks",
        "global",
        "install",
        "--destination",
        "/nowhere",
        "--target",
        "/nowhere",
    ]);
    fails(&out, "Git config destination changed");
    let out = e.cli(&["hooks", "global", "install"]);
    assert!(!out.status.success());
    // --target is required.
    let out = e.cli(&["hooks", "global", "install", "--destination", &seen]);
    fails(&out, "Usage");
}

#[test]
fn foreign_keys_conflict_but_removal_still_works() {
    let e = Env::new();
    e.install();
    let before = fs::read(e.fragment()).unwrap();
    let foreign = e.root.join("foreign.cfg");
    let name = e.name();
    fs::write(&foreign, format!("[hook \"{name}\"]\n\tevent = pre-push\n")).unwrap();
    let mut config = fs::OpenOptions::new().append(true).open(&e.gc).unwrap();
    writeln!(config, "[include]\n\tpath = {}", foreign.display()).unwrap();
    drop(config);

    let status = e.status();
    assert_eq!(status["state"], "conflict");
    let reasons = status["reasons"].to_string();
    assert!(
        reasons.contains(&format!("Third-party key hook.{name}.event")),
        "{reasons}"
    );
    let out = e.action("install");
    fails(&out, "conflict");
    assert_eq!(fs::read(e.fragment()).unwrap(), before);

    let removed: Value = serde_json::from_str(&ok(e.remove())).unwrap();
    assert_eq!(removed["state"], "conflict", "the foreign key is reported");
    assert_inert(&e);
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
    assert!(
        status["reasons"]
            .to_string()
            .contains("appears more than once")
    );
    fails(&e.action("install"), "conflict");
    // The second copy is not the app's block: nothing is removed.
    let before = fs::read(&e.gc).unwrap();
    fails(&e.remove(), "Remove the include manually");
    assert_eq!(fs::read(&e.gc).unwrap(), before);
    assert!(
        fs::read_to_string(e.fragment())
            .unwrap()
            .contains("command")
    );
    fs::write(&e.gc, "").unwrap();

    e.install();
    let other = e.root.join("other.cfg");
    fs::write(&other, format!("[include]\n\tpath = {fragment}\n")).unwrap();
    fs::write(&e.gc, format!("[include]\n\tpath = {}\n", other.display())).unwrap();
    let status = e.status();
    assert_eq!(status["state"], "conflict");
    assert!(
        status["reasons"]
            .to_string()
            .contains("reached through another included file")
    );
    fails(&e.action("install"), "conflict");
    fails(&e.remove(), "reached through another included file");
}

#[test]
fn a_busy_app_lock_stops_mutations_but_not_status() {
    let e = Env::new();
    fs::create_dir(&e.data).unwrap();
    fs::set_permissions(&e.data, fs::Permissions::from_mode(0o700)).unwrap();
    let held = File::create(e.data.join("hooks.lock")).unwrap();
    held.lock().unwrap();
    fails(&e.action("install"), "Another operation is in progress");
    fails(&e.action("remove"), "Another operation is in progress");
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
        assert!(touched_soon(&marker), "{what} did not touch the marker");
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
    assert_eq!(fragment.matches(exe).count(), 1);
    fs::write(
        e.fragment(),
        fragment.replace(exe, recorder.to_str().unwrap()),
    )
    .unwrap();

    let repo = e.repo("repo");
    e.git(&repo, &["worktree", "add", "-q", "-b", "wt", "../wt"]);
    e.git(&repo, &["checkout", "-q", "-b", "other"]);
    assert!(wait_for(|| {
        fs::read_to_string(&log).is_ok_and(|l| l.lines().count() >= 2)
    }));
    settle();
    let log = fs::read_to_string(&log).unwrap();
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    for (line, mode) in lines.iter().zip(["mode=global-sync", "mode=global"]) {
        let words: Vec<_> = line.split(' ').collect();
        assert_eq!(&words[..2], ["4", "hook"], "{line}");
        assert_eq!(words[2].len(), 40, "{line}");
        assert_eq!(words[3].len(), 40, "{line}");
        assert_eq!(words[4], "1", "{line}");
        assert_eq!(words[5], mode);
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
    assert!(touched_soon(&marker(&repo)));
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
    settle();
    assert!(!touched(&marker));

    // An older CLI that rejects `hook ARGS` with a usage error.
    script(
        &copy,
        "if [ \"$1\" = hook ] && [ $# -gt 1 ]; then echo usage >&2; exit 1; fi\nexit 0\n",
    );
    quiet(e.git_raw(&repo, &["checkout", "-q", "-b", "b"]));
    settle();
    assert!(!touched(&marker));

    // A payload error: the marker is not an empty regular file.
    fs::remove_file(&copy).unwrap();
    fs::rename(&moved, &copy).unwrap();
    fs::write(&marker, "not empty").unwrap();
    quiet(e.git_raw(&repo, &["checkout", "-q", "-b", "c"]));
    settle();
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
    assert!(queue_len_soon(&e, 1));
    settle();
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
    assert!(queue_len_soon(&e, 2));
    settle();
    let queue = e.queue();
    assert_eq!(queue.len(), 2, "{queue:?}");
    assert_eq!(queue[1]["common"], other.join(".git").to_str().unwrap());
    assert!(!marker(&other).exists());

    // Tracking it stops further discovery and starts touching the marker.
    e.json_in(&other, &["hooks", "track", "."]);
    age(&marker(&other));
    e.git(&other, &["checkout", "-q", "-b", "again"]);
    assert!(touched_soon(&marker(&other)));
    settle();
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

fn hook_in(e: &Env, repo: &Path) {
    let out = e
        .cmd(BIN, repo)
        .args(["hook", "a", "b", "1"])
        .env("MAC_APFS_TOOL_HOOK", "global")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
}

#[test]
fn a_torn_last_line_is_ignored_and_cut_off() {
    let e = Env::new();
    e.install();
    let queue = e.data.join("discovered.jsonl");
    let good = "{\"root\":\"/old\",\"common\":\"/old/.git\",\"at\":1}\n";
    let torn = "{\"root\":\"/tor";
    fs::write(&queue, format!("{good}{torn}")).unwrap();
    assert_eq!(e.queue().len(), 1);
    let repo = e.repo("repo");
    hook_in(&e, &repo);
    let found = e.queue();
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[1]["common"], repo.join(".git").to_str().unwrap());
    let text = fs::read_to_string(&queue).unwrap();
    assert!(text.starts_with(good), "{text}");
    assert!(!text.contains("/tor"), "the torn line is gone: {text}");
    assert!(text.ends_with('\n'));
    for line in text.lines() {
        serde_json::from_str::<Value>(line).unwrap();
    }
    e.json(&["hooks", "discovered", "drop", "/old/.git"]);
    let text = fs::read_to_string(&queue).unwrap();
    assert!(!text.contains("/old"), "{text}");
}

#[test]
fn a_torn_final_record_is_not_revived_or_duplicated() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let common = repo.join(".git");
    let queue = e.data.join("discovered.jsonl");
    let good = "{\"root\":\"/old\",\"common\":\"/old/.git\",\"at\":1}\n";
    // A complete JSON record that only lost its newline.
    let torn = format!(
        "{{\"root\":\"{}\",\"common\":\"{}\",\"at\":1}}",
        repo.display(),
        common.display()
    );
    fs::write(&queue, format!("{good}{torn}")).unwrap();
    assert_eq!(e.queue().len(), 1, "an unterminated record is not read");
    hook_in(&e, &repo);
    hook_in(&e, &repo);
    let text = fs::read_to_string(&queue).unwrap();
    assert!(text.ends_with('\n'));
    let mine = text
        .lines()
        .filter(|l| l.contains(common.to_str().unwrap()))
        .count();
    assert_eq!(mine, 1, "{text}");
    assert_eq!(e.queue().len(), 2);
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
    settle();
    assert_eq!(fs::read(&victim).unwrap(), b"keep");
    assert!(!e.cli(&["hooks", "discovered", "list"]).status.success());
    assert!(!e.cli(&["hooks", "discovered", "clear"]).status.success());
    assert_eq!(fs::read(&victim).unwrap(), b"keep");
    fs::remove_file(&queue).unwrap();

    ok(Command::new("mkfifo").arg(&queue).output().unwrap());
    let start = Instant::now();
    e.git(&repo, &["checkout", "-q", "-b", "b"]);
    assert!(start.elapsed() < Duration::from_secs(5));
    settle();
    fails(&e.cli(&["hooks", "discovered", "list"]), "Unsafe file type");
    fs::remove_file(&queue).unwrap();

    let lock = e.data.join("discovered.lock");
    let _ = fs::remove_file(&lock);
    symlink(&victim, &lock).unwrap();
    e.git(&repo, &["checkout", "-q", "-b", "c"]);
    settle();
    assert_eq!(fs::read(&victim).unwrap(), b"keep");
    assert!(!queue.exists());
    fs::remove_file(&lock).unwrap();

    // A hard-linked queue is refused as well.
    fs::write(&queue, "").unwrap();
    fs::hard_link(&queue, e.root.join("second-name")).unwrap();
    e.git(&repo, &["checkout", "-q", "-b", "d"]);
    settle();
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
    settle();
    drop(held);
    assert_eq!(e.queue().len(), 0, "nothing was appended while it was held");
}

fn local_includes(e: &Env, repo: &Path) -> Vec<String> {
    let out = e.git_raw(repo, &["config", "--local", "--get-all", "include.path"]);
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(String::from)
        .collect()
}

fn local_value(e: &Env, repo: &Path, key: &str) -> String {
    String::from_utf8(e.git_raw(repo, &["config", "--local", "--get", key]).stdout).unwrap()
}

#[test]
fn exclude_and_include_round_trip() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let tracked = e.json_in(&repo, &["hooks", "track", "."]);
    assert_eq!(tracked["global"], "covered");
    assert_eq!(tracked["excluded_by_app"], false);
    let name = e.name();
    let enabled = format!("hook.{name}.enabled");
    let file = e.data.join(format!("exclude-{name}.gitconfig"));

    let excluded = e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(excluded["global"], "excluded");
    assert_eq!(excluded["excluded_by_app"], true);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        format!(
            "# mac-apfs-tool: per-repository exclusion of the global Git hook. Included from a repository's local configuration by the app; do not edit.\n[hook \"{name}\"]\n\tenabled = false\n"
        )
    );
    assert_eq!(mode(&file), 0o600);
    assert_eq!(local_includes(&e, &repo), [file.to_str().unwrap()]);
    assert!(
        local_value(&e, &repo, &enabled).is_empty(),
        "the user's own configuration is never written"
    );
    assert!(local_value(&e, &repo, "mac-apfs-tool.excluded").is_empty());
    assert!(!marker(&repo).exists());
    e.git(&repo, &["checkout", "-q", "-b", "feature"]);
    settle();
    assert!(!marker(&repo).exists());
    assert_eq!(
        e.queue().len(),
        0,
        "an excluded repository is not rediscovered"
    );
    let status = e.json_in(&repo, &["hooks", "status", "."]);
    assert_eq!(status["global"], "excluded");
    assert_eq!(status["excluded_by_app"], true);

    // Excluding again adds nothing.
    e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(local_includes(&e, &repo).len(), 1);

    let included = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(included["global"], "covered");
    assert_eq!(included["excluded_by_app"], false);
    assert!(local_includes(&e, &repo).is_empty());
    assert!(file.is_file(), "the exclusion file is never deleted");
    assert!(marker(&repo).is_file());
    age(&marker(&repo));
    e.git(&repo, &["checkout", "-q", "-b", "second"]);
    assert!(touched_soon(&marker(&repo)));
}

#[test]
fn a_users_own_enabled_false_is_preserved() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let enabled = e.key("enabled");
    e.git(&repo, &["config", "--local", &enabled, "false"]);
    let status = e.json_in(&repo, &["hooks", "status", "."]);
    assert_eq!(status["global"], "user-disabled");
    assert_eq!(status["excluded_by_app"], false);
    let out = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(out["global"], "user-disabled");
    assert_eq!(e.git(&repo, &["config", "--local", &enabled]), "false\n");
    // Excluding on top of a disabled hook adds nothing.
    let out = e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(out["global"], "user-disabled");
    assert_eq!(out["excluded_by_app"], false);
    assert!(local_includes(&e, &repo).is_empty());
    let out = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(out["global"], "user-disabled");
    assert_eq!(e.git(&repo, &["config", "--local", &enabled]), "false\n");
}

#[test]
fn exclude_and_include_never_erase_the_users_enabled_value() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let enabled = e.key("enabled");

    // The user enabled it on purpose (`On`): exclusion must not overwrite it,
    // and including must not delete it.
    e.git(&repo, &["config", "--local", &enabled, "On"]);
    e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(local_value(&e, &repo, &enabled), "On\n");
    e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(local_value(&e, &repo, &enabled), "On\n");

    // The user edits it to Off while the exclusion is registered: including
    // leaves their value, and the repository reads as the user's choice.
    e.json_in(&repo, &["hooks", "exclude", "."]);
    e.git(&repo, &["config", "--local", &enabled, "Off"]);
    let out = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(local_value(&e, &repo, &enabled), "Off\n");
    assert_eq!(out["global"], "user-disabled");
    assert_eq!(out["excluded_by_app"], false);
    assert!(local_includes(&e, &repo).is_empty());

    // Other include.path values are not ours to remove.
    e.git(&repo, &["config", "--local", "--unset", &enabled]);
    e.git(
        &repo,
        &[
            "config",
            "--local",
            "--add",
            "include.path",
            "/somewhere/else.cfg",
        ],
    );
    e.json_in(&repo, &["hooks", "exclude", "."]);
    e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(local_includes(&e, &repo), ["/somewhere/else.cfg"]);
}

#[test]
fn excluding_one_worktree_keeps_the_marker_and_the_undo() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.git(&repo, &["worktree", "add", "-q", "-b", "wt", "../wt"]);
    e.json_in(&repo, &["hooks", "track", "."]);
    // One worktree still runs the hook: it is partial, not excluded.
    e.git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    let wt = e.root.join("wt");
    e.git(&wt, &["config", "--worktree", &e.key("enabled"), "true"]);
    let out = e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(
        out["excluded_by_app"], true,
        "reported whatever the coverage"
    );
    assert_eq!(out["global"], "partial");
    assert!(marker(&repo).is_file(), "a worktree still runs the hook");
    // And the undo stays reachable.
    let out = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(out["excluded_by_app"], false);
    assert!(marker(&repo).is_file());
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
    e.git(&repo, &["config", "--worktree", &e.key("enabled"), "false"]);
    let inspect = e.json_in(&repo, &["repo", "inspect", "."]);
    assert_eq!(inspect["global"], "partial");
    assert_eq!(inspect["trees"].as_array().unwrap().len(), 2);
}

#[test]
fn a_local_override_of_the_command_is_not_reported_as_covered() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.git(&repo, &["config", "--local", &e.key("command"), "true"]);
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
    fails(&e.action("install"), "unsupported");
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
    fails(
        &e.cli_in(&repo, &["hooks", "track", "."]),
        "is not installed",
    );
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
fn repository_json_gains_only_the_global_fields() {
    let e = Env::new();
    let repo = e.repo("repo");
    let before = e.json_in(&repo, &["repo", "inspect", "."]);
    assert_eq!(before["global"], "off");
    assert_eq!(before["excluded_by_app"], false);
    e.install();
    let after = e.json_in(&repo, &["repo", "inspect", "."]);
    assert_eq!(after["global"], "covered");
    let mut keys: Vec<_> = after.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "common",
            "excluded_by_app",
            "global",
            "hooks",
            "missing",
            "omitted",
            "replaced",
            "scope",
            "signal",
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

// ------------------------------------------------------------ review fixes

#[test]
fn git_configuration_in_the_environment_never_reaches_the_probe_or_the_user_file() {
    let e = Env::new();
    let user = e.root.join("user.cfg");
    fs::write(&user, "[user]\n\tname = keep\n").unwrap();
    let evil = e.root.join("evil-ran");
    let touch = format!("touch '{}'", evil.display());
    let run = |args: &[&str]| {
        e.cmd(BIN, &e.root)
            .args(args)
            .env("GIT_CONFIG", &user)
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "hook.evil.command")
            .env("GIT_CONFIG_VALUE_0", &touch)
            .env("GIT_CONFIG_KEY_1", "hook.evil.event")
            .env("GIT_CONFIG_VALUE_1", "post-checkout")
            .env(
                "GIT_CONFIG_PARAMETERS",
                format!("'hook.evil2.command'='{touch}' 'hook.evil2.event'='post-checkout'"),
            )
            .env("GIT_DIR", e.root.join("nowhere"))
            .env("GIT_WORK_TREE", e.root.join("nowhere"))
            .output()
            .unwrap()
    };
    let status: Value = serde_json::from_str(&ok(run(&["hooks", "global", "status"]))).unwrap();
    assert_eq!(status["state"], "missing", "{status}");
    assert_eq!(
        fs::read_to_string(&user).unwrap(),
        "[user]\n\tname = keep\n"
    );
    assert!(
        !evil.exists(),
        "a hook from the environment ran in the probe"
    );

    // Installing under the same environment writes only the destination.
    let dest = status["destination"].as_str().unwrap();
    let target = status["destination_target"].as_str().unwrap();
    let out = run(&[
        "hooks",
        "global",
        "install",
        "--destination",
        dest,
        "--target",
        target,
    ]);
    assert_eq!(
        serde_json::from_str::<Value>(&ok(out)).unwrap()["state"],
        "installed"
    );
    assert_eq!(
        fs::read_to_string(&user).unwrap(),
        "[user]\n\tname = keep\n"
    );
    assert!(!evil.exists());
}

#[test]
fn a_destination_that_aliases_the_fragment_is_never_written() {
    let mut e = Env::new();
    fs::create_dir(&e.data).unwrap();
    fs::set_permissions(&e.data, fs::Permissions::from_mode(0o700)).unwrap();
    let mine = "[user]\n\tname = keep\n";
    let refused = |e: &Env, file: &Path| {
        assert_eq!(e.status()["state"], "conflict");
        for action in ["install", "remove"] {
            let out = e.action(action);
            assert!(!out.status.success(), "{out:?}");
        }
        assert!(!e.cli(&["hooks", "global", "repair"]).status.success());
        assert_eq!(fs::read_to_string(file).unwrap(), mine);
    };

    // GIT_CONFIG_GLOBAL is the fragment itself.
    fs::write(e.fragment(), mine).unwrap();
    e.gc = e.fragment();
    let reasons = e.status()["reasons"].to_string();
    assert!(
        reasons.contains("mac-apfs-tool data directory"),
        "{reasons}"
    );
    refused(&e, &e.fragment());

    // Anywhere inside the data directory.
    let inside = e.data.join("inside.cfg");
    fs::write(&inside, mine).unwrap();
    e.gc = inside.clone();
    refused(&e, &inside);

    // A symlink somewhere else that leads to the fragment.
    let link = e.root.join("link.cfg");
    symlink(e.fragment(), &link).unwrap();
    e.gc = link;
    refused(&e, &e.fragment());
    assert!(
        e.status()["destination_target"]
            .as_str()
            .unwrap()
            .ends_with("git-hook.gitconfig")
    );
}

#[test]
fn a_file_at_the_fragment_path_that_is_not_ours_is_never_replaced_or_deleted() {
    let e = Env::new();
    fs::create_dir(&e.data).unwrap();
    fs::set_permissions(&e.data, fs::Permissions::from_mode(0o700)).unwrap();
    let install = || e.action("install");

    // Somebody else's file.
    fs::write(e.fragment(), "mine\n").unwrap();
    assert_eq!(e.status()["state"], "conflict");
    fails(&install(), "conflict");
    assert_eq!(fs::read(e.fragment()).unwrap(), b"mine\n");
    assert!(!e.gc.exists());
    ok(e.remove());
    assert_eq!(
        fs::read(e.fragment()).unwrap(),
        b"mine\n",
        "no registration"
    );

    // A symlink: it is not replaced and its target is not touched.
    fs::remove_file(e.fragment()).unwrap();
    let victim = e.root.join("victim");
    fs::write(&victim, "keep").unwrap();
    symlink(&victim, e.fragment()).unwrap();
    fails(&install(), "conflict");
    ok(e.remove());
    assert_eq!(fs::read(&victim).unwrap(), b"keep");
    assert!(fs::symlink_metadata(e.fragment()).unwrap().is_symlink());
    fs::remove_file(e.fragment()).unwrap();

    // A hard-linked file with our header is refused as well.
    let header =
        "# mac-apfs-tool: managed global Git hook. Do not edit; the app rewrites this file.\n";
    fs::write(e.fragment(), header).unwrap();
    fs::hard_link(e.fragment(), e.root.join("other-name")).unwrap();
    fails(&install(), "conflict");
    fs::remove_file(e.root.join("other-name")).unwrap();

    // With our header it is ours, but still not deleted while unregistered.
    ok(e.remove());
    assert!(e.fragment().exists());
    assert_eq!(install_state(&install()), "installed");
    assert!(
        fs::read_to_string(e.fragment())
            .unwrap()
            .contains("command")
    );
}

fn install_state(out: &Output) -> String {
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    value["state"].as_str().unwrap().to_string()
}

#[test]
fn a_retargeted_symlink_is_refused_and_writes_go_to_the_pinned_target() {
    let e = Env::new();
    let first = e.root.join("first.cfg");
    let second = e.root.join("second.cfg");
    fs::write(&first, "").unwrap();
    fs::write(&second, "").unwrap();
    symlink(&first, &e.gc).unwrap();
    let status = e.status();
    assert_eq!(status["destination_target"], first.to_str().unwrap());
    let dest = status["destination"].as_str().unwrap().to_string();

    fs::remove_file(&e.gc).unwrap();
    symlink(&second, &e.gc).unwrap();
    for action in ["install", "remove"] {
        let out = e.cli(&[
            "hooks",
            "global",
            action,
            "--destination",
            &dest,
            "--target",
            first.to_str().unwrap(),
        ]);
        fails(&out, "Git config target changed");
    }
    assert_eq!(fs::read(&first).unwrap(), b"");
    assert_eq!(fs::read(&second).unwrap(), b"");
    assert!(!e.fragment().exists());

    let out = e.cli(&[
        "hooks",
        "global",
        "install",
        "--destination",
        &dest,
        "--target",
        second.to_str().unwrap(),
    ]);
    assert_eq!(install_state(&out), "installed");
    assert!(
        fs::read_to_string(&second)
            .unwrap()
            .contains(e.fragment().to_str().unwrap())
    );
    assert_eq!(fs::read(&first).unwrap(), b"");
    assert!(fs::symlink_metadata(&e.gc).unwrap().is_symlink());
    let out = e.cli(&[
        "hooks",
        "global",
        "remove",
        "--destination",
        &dest,
        "--target",
        second.to_str().unwrap(),
    ]);
    assert_eq!(install_state(&out), "missing");
    assert!(!fs::read_to_string(&second).unwrap().contains("include"));
}

#[test]
fn a_repo_local_hook_with_the_old_fixed_name_does_not_break_checkouts() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.git(
        &repo,
        &["config", "--local", "hook.mac-apfs-tool.command", "false"],
    );
    e.json_in(&repo, &["hooks", "track", "."]);
    age(&marker(&repo));
    let out = e.git_raw(&repo, &["checkout", "-q", "-b", "feature"]);
    assert!(out.status.success(), "{out:?}");
    assert!(touched_soon(&marker(&repo)));
    assert_eq!(
        e.json_in(&repo, &["repo", "inspect", "."])["global"],
        "covered"
    );
}

#[test]
fn the_hook_name_survives_remove_and_reinstall_with_its_exclusions() {
    let e = Env::new();
    let name = e.install()["name"].as_str().unwrap().to_string();
    let repo = e.repo("repo");
    e.json_in(&repo, &["hooks", "track", "."]);
    assert_eq!(
        e.json_in(&repo, &["hooks", "exclude", "."])["global"],
        "excluded"
    );
    ok(e.remove());
    assert_eq!(e.install()["name"], name.as_str());
    assert_eq!(
        e.json_in(&repo, &["repo", "inspect", "."])["global"],
        "excluded"
    );
    assert_eq!(
        local_includes(&e, &repo),
        [e.data
            .join(format!("exclude-{name}.gitconfig"))
            .to_str()
            .unwrap()]
    );
    // A damaged id is reported and never silently replaced.
    fs::write(e.data.join("hook-id"), "nonsense\n").unwrap();
    assert_eq!(e.status()["state"], "conflict");
}

#[test]
fn a_legacy_fixed_name_elsewhere_is_reported_as_a_conflict() {
    let e = Env::new();
    e.install();
    let other = e.root.join("legacy.cfg");
    fs::write(&other, "[hook \"mac-apfs-tool\"]\n\tevent = pre-push\n").unwrap();
    e.git(
        &e.root,
        &[
            "config",
            "--global",
            "--add",
            "include.path",
            other.to_str().unwrap(),
        ],
    );
    let status = e.status();
    assert_eq!(status["state"], "conflict");
    assert!(status["reasons"].to_string().contains("earlier version"));
}

#[test]
fn a_malformed_fragment_is_stale_and_can_be_repaired_or_removed() {
    let e = Env::new();
    e.install();
    let good = fs::read(e.fragment()).unwrap();
    let garbage = "[hook \"x\n\tcommand = =\n[[[\n";
    fs::write(e.fragment(), garbage).unwrap();
    let status = e.status();
    assert_eq!(status["state"], "stale", "{status}");
    assert!(!status["reasons"].as_array().unwrap().is_empty());
    assert_eq!(e.json(&["hooks", "global", "repair"])["state"], "installed");
    assert_eq!(fs::read(e.fragment()).unwrap(), good);

    // Ours (it has the header) and malformed: removal makes it inert.
    fs::write(e.fragment(), format!("{HEADER}{garbage}")).unwrap();
    let removed: Value = serde_json::from_str(&ok(e.remove())).unwrap();
    assert_eq!(removed["state"], "missing");
    assert_inert(&e);
    assert!(!fs::read_to_string(&e.gc).unwrap().contains("include"));
}

#[test]
fn repair_and_remove_work_when_git_lacks_named_hooks() {
    let mut e = Env::new();
    e.install();
    let good = fs::read(e.fragment()).unwrap();
    e.wrapper("nohooks", "if [ \"$1\" = hook ]; then exit 1; fi");
    assert_eq!(e.status()["state"], "unsupported");
    fs::write(e.fragment(), "outdated\n").unwrap();
    let repaired = e.json(&["hooks", "global", "repair"]);
    assert_eq!(repaired["state"], "unsupported");
    assert_eq!(fs::read(e.fragment()).unwrap(), good);
    fs::write(e.fragment(), format!("{HEADER}[[[\n")).unwrap();
    ok(e.remove());
    assert_inert(&e);
    assert!(!fs::read_to_string(&e.gc).unwrap().contains("include"));
}

#[test]
fn a_second_include_route_is_a_conflict_and_removal_leaves_the_fragment_inert() {
    let e = Env::new();
    e.install();
    let fragment = e.fragment();
    let other = e.root.join("other.cfg");
    fs::write(
        &other,
        format!("[include]\n\tpath = {}\n", fragment.display()),
    )
    .unwrap();
    e.git(
        &e.root,
        &[
            "config",
            "--global",
            "--add",
            "include.path",
            other.to_str().unwrap(),
        ],
    );
    let status = e.status();
    assert_eq!(status["state"], "conflict", "{status}");
    assert!(
        status["reasons"]
            .to_string()
            .contains("included more than once")
    );
    fails(&e.action("install"), "conflict");

    let removed: Value = serde_json::from_str(&ok(e.remove())).unwrap();
    assert_eq!(removed["state"], "missing", "{removed}");
    // Another file still includes it, and it reaches no hook.
    assert_inert(&e);
    assert_eq!(
        e.git_raw(
            &e.root,
            &[
                "config",
                "--global",
                "--includes",
                "--get-regexp",
                "^hook\\."
            ],
        )
        .status
        .code(),
        Some(1)
    );
    let config = fs::read_to_string(&e.gc).unwrap();
    assert!(!config.contains("git-hook.gitconfig"), "{config}");
    assert!(config.contains("other.cfg"));
}

#[test]
fn git_does_not_wait_for_the_hook_process() {
    let e = Env::new();
    let status = e.install();
    let exe = status["executable"].as_str().unwrap();
    let slow = e.root.join("slow.sh");
    let log = e.root.join("slow.log");
    script(
        &slow,
        &format!("sleep 2\necho done >> '{}'\n", log.display()),
    );
    let fragment = fs::read_to_string(e.fragment()).unwrap();
    fs::write(e.fragment(), fragment.replace(exe, slow.to_str().unwrap())).unwrap();
    let repo = e.repo("repo");
    let start = Instant::now();
    let out = e.git_raw(&repo, &["checkout", "-q", "-b", "feature"]);
    let elapsed = start.elapsed();
    assert!(out.status.success(), "{out:?}");
    assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
    assert!(
        elapsed < Duration::from_millis(1500),
        "git waited {elapsed:?} for the hook (and for its pipes)"
    );
    assert!(!log.exists(), "the hook is still running");
    assert!(wait_for(|| log.exists()), "the detached hook never ran");
    e.git(&repo, &["worktree", "add", "-q", "--detach", "../linked"]);
    assert_eq!(
        fs::read_to_string(&log).unwrap().lines().count(),
        2,
        "worktree add returned before the foreground hook"
    );
}

#[test]
fn a_symlinked_git_directory_and_a_newline_in_commondir_still_notify() {
    let e = Env::new();
    e.install();
    let run = |repo: &Path| {
        let out = e
            .cmd(BIN, repo)
            .args(["hook", "a", "b", "1"])
            .env("MAC_APFS_TOOL_HOOK", "global")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
    };

    // `.git` is a symlink to a directory elsewhere, which Git accepts.
    let linked = e.repo("symlinked");
    let store = e.root.join("store");
    fs::create_dir(&store).unwrap();
    fs::rename(linked.join(".git"), store.join("gitdir")).unwrap();
    symlink(store.join("gitdir"), linked.join(".git")).unwrap();
    e.git(&linked, &["status", "-s"]);
    // Git reports the directory behind such a `.git` as the repository, which
    // the app's own repository loading does not take, so opt in by hand.
    let marker = store.join("gitdir/mac-apfs-tool-worktrees-changed");
    fs::write(&marker, "").unwrap();
    age(&marker);
    run(&linked);
    assert!(touched(&marker), "the symlinked .git was not followed");
    age(&marker);
    e.git(&linked, &["checkout", "-q", "-b", "feature"]);
    assert!(touched_soon(&marker));

    // A repository whose path has a newline: the linked worktree's `.git`
    // file and an absolute `commondir` both hold it.
    let main = e.repo("main\nrepo");
    e.json_in(&main, &["hooks", "track", "."]);
    e.git(
        &main,
        &["worktree", "add", "-q", "-b", "wt", "../linked-wt"],
    );
    let worktree = e.root.join("linked-wt");
    let admin = main.join(".git/worktrees/linked-wt");
    fs::write(
        admin.join("commondir"),
        format!("{}\n", main.join(".git").display()),
    )
    .unwrap();
    let common = e.git(
        &worktree,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    assert_eq!(
        common.trim_end_matches('\n'),
        main.join(".git").to_str().unwrap()
    );
    settle();
    let marker = main.join(".git/mac-apfs-tool-worktrees-changed");
    age(&marker);
    run(&worktree);
    assert!(touched(&marker), "the newline in the paths was cut");
    age(&marker);
    run(&main);
    assert!(touched(&marker));
}

#[test]
fn a_foreign_global_key_does_not_open_the_track_gate_and_track_takes_the_lock() {
    let e = Env::new();
    let repo = e.repo("repo");
    // Keys of the old fixed name and of an unrelated hook with our prefix.
    e.git(
        &e.root,
        &["config", "--global", "hook.mac-apfs-tool.event", "pre-push"],
    );
    assert_eq!(e.status()["state"], "conflict");
    fails(
        &e.cli_in(&repo, &["hooks", "track", "."]),
        "is not installed",
    );
    assert!(!marker(&repo).exists());

    // After an install and a removal, a foreign key with our name is still
    // not a registration.
    e.git(
        &e.root,
        &["config", "--global", "--unset", "hook.mac-apfs-tool.event"],
    );
    e.install();
    ok(e.remove());
    e.git(&e.root, &["config", "--global", &e.key("command"), "true"]);
    assert_eq!(e.status()["state"], "conflict");
    fails(
        &e.cli_in(&repo, &["hooks", "track", "."]),
        "is not installed",
    );
    assert!(!marker(&repo).exists());
    e.git(
        &e.root,
        &["config", "--global", "--unset", &e.key("command")],
    );

    // The app lock is held through the check and the marker change.
    e.install();
    let held = File::create(e.data.join("hooks.lock")).unwrap();
    held.lock().unwrap();
    for action in ["track", "untrack"] {
        fails(
            &e.cli_in(&repo, &["hooks", action, "."]),
            "Another operation is in progress",
        );
    }
    assert!(!marker(&repo).exists());
    drop(held);
    e.json_in(&repo, &["hooks", "track", "."]);
    assert!(marker(&repo).is_file());
}

#[test]
fn enabled_is_read_like_git_and_a_moved_executable_makes_coverage_stale() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let enabled = e.key("enabled");
    for value in ["FALSE", "Off", "no", "0", ""] {
        e.git(&e.root, &["config", "--global", &enabled, value]);
        assert_eq!(e.status()["state"], "disabled", "enabled={value:?}");
        assert_eq!(
            e.json_in(&repo, &["repo", "inspect", "."])["global"],
            "user-disabled"
        );
    }
    for value in ["TRUE", "On", "1", "banana"] {
        e.git(&e.root, &["config", "--global", &enabled, value]);
        assert_eq!(e.status()["state"], "installed", "enabled={value:?}");
    }
    e.git(&e.root, &["config", "--global", "--unset", &enabled]);

    // The executable that installed the hook is moved away.
    let bin_dir = e.root.join("bin");
    fs::create_dir(&bin_dir).unwrap();
    let copy = bin_dir.join("mac-apfs-tool");
    fs::copy(BIN, &copy).unwrap();
    ok(e.install_with(copy.to_str().unwrap()));
    // The installed command is ours and its executable still runs.
    assert_eq!(
        e.status()["state"],
        "stale",
        "this binary writes another path"
    );
    let inspect = || e.json_in(&repo, &["repo", "inspect", "."])["global"].clone();
    assert_eq!(inspect(), "covered");
    let moved = bin_dir.join("moved");
    fs::rename(&copy, &moved).unwrap();
    assert_eq!(inspect(), "stale", "the executable is gone");
    assert_eq!(e.status()["state"], "stale");
    assert_eq!(e.json(&["hooks", "global", "repair"])["state"], "installed");
    assert_eq!(inspect(), "covered");
}

// ------------------------------------------------------- second review round

#[test]
fn a_symlink_introduced_after_the_status_is_never_written_through() {
    let e = Env::new();
    let status = e.status();
    let dest = status["destination"].as_str().unwrap().to_string();
    // A regular file when the status was read; target equals destination.
    assert_eq!(status["destination_target"], dest.as_str());
    fs::write(&e.gc, "").unwrap();
    let elsewhere = e.root.join("elsewhere.cfg");
    fs::write(&elsewhere, "[user]\n\tname = keep\n").unwrap();
    fs::remove_file(&e.gc).unwrap();
    symlink(&elsewhere, &e.gc).unwrap();
    for action in ["install", "remove"] {
        let out = e.cli(&[
            "hooks",
            "global",
            action,
            "--destination",
            &dest,
            "--target",
            &dest,
        ]);
        fails(&out, "Git config target changed");
    }
    assert_eq!(
        fs::read_to_string(&elsewhere).unwrap(),
        "[user]\n\tname = keep\n"
    );
    assert!(!e.fragment().exists());
}

#[test]
fn a_retarget_before_the_write_is_detected_and_nothing_is_written() {
    let mut e = Env::new();
    fs::write(&e.gc, "").unwrap();
    let status = e.status();
    let dest = status["destination"].as_str().unwrap().to_string();
    let elsewhere = e.root.join("elsewhere.cfg");
    fs::write(&elsewhere, "[user]\n\tname = keep\n").unwrap();
    // While the state is being read, just before the write, the destination
    // becomes a symlink to a file nobody approved.
    let swap = format!(
        "case \"$*\" in *\" --global --show-origin\"*) rm -f '{gc}'; ln -s '{to}' '{gc}';; esac",
        gc = e.gc.display(),
        to = elsewhere.display()
    );
    e.wrapper("swap", &swap);
    let out = e.cli(&[
        "hooks",
        "global",
        "install",
        "--destination",
        &dest,
        "--target",
        &dest,
    ]);
    fails(&out, "during the operation");
    assert_eq!(
        fs::read_to_string(&elsewhere).unwrap(),
        "[user]\n\tname = keep\n",
        "the unapproved file is untouched"
    );
    assert!(!e.fragment().exists(), "the fragment is restored too");
    assert!(!e.root.join("gitconfig.lock").exists());
}

#[test]
fn the_include_is_one_exact_block_and_removal_deletes_only_it() {
    let e = Env::new();
    // No trailing newline, and a mode that is not the default.
    let mine = "[user]\n\tname = keep";
    fs::write(&e.gc, mine).unwrap();
    fs::set_permissions(&e.gc, fs::Permissions::from_mode(0o640)).unwrap();
    assert_eq!(e.install()["state"], "installed");
    assert_eq!(
        fs::read_to_string(&e.gc).unwrap(),
        format!("{mine}\n{}", global_block(&e))
    );
    assert_eq!(mode(&e.gc), 0o640);
    assert!(!e.root.join("gitconfig.lock").exists());
    assert_eq!(
        e.git(&e.root, &["config", "--global", "user.name"]),
        "keep\n"
    );

    // The user adds more after it: only the block goes.
    let mut config = fs::OpenOptions::new().append(true).open(&e.gc).unwrap();
    writeln!(config, "[core]\n\teditor = vi").unwrap();
    drop(config);
    assert_eq!(
        serde_json::from_str::<Value>(&ok(e.remove())).unwrap()["state"],
        "missing"
    );
    assert_eq!(
        fs::read_to_string(&e.gc).unwrap(),
        format!("{mine}\n[core]\n\teditor = vi\n")
    );
    assert_eq!(mode(&e.gc), 0o640);
}

#[test]
fn a_path_that_needs_quoting_is_written_and_read_back_exactly() {
    let mut e = Env::new();
    e.data = e.root.join("da\"ta \\ #x;y");
    assert_eq!(e.install()["state"], "installed");
    assert_eq!(
        fs::read_to_string(&e.gc).unwrap(),
        "[include]\n\t# mac-apfs-tool global hook\n\tpath = \"".to_string()
            + &e.fragment()
                .to_str()
                .unwrap()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
            + "\"\n"
    );
    assert_eq!(e.status()["state"], "installed");
    assert_eq!(
        serde_json::from_str::<Value>(&ok(e.remove())).unwrap()["state"],
        "missing"
    );
    assert_eq!(fs::read_to_string(&e.gc).unwrap(), "");
}

#[test]
fn a_git_lock_file_blocks_the_write_and_is_left_alone() {
    let e = Env::new();
    let mine = "[user]\n\tname = keep\n";
    fs::write(&e.gc, mine).unwrap();
    let lock = e.root.join("gitconfig.lock");
    fs::write(&lock, "git is editing").unwrap();
    fails(&e.action("install"), "Another operation is in progress");
    assert_eq!(fs::read_to_string(&e.gc).unwrap(), mine);
    assert_eq!(fs::read(&lock).unwrap(), b"git is editing");
    assert!(!e.fragment().exists(), "the fragment is restored");

    fs::remove_file(&lock).unwrap();
    e.install();
    let installed = fs::read(&e.gc).unwrap();
    fs::write(&lock, "git is editing").unwrap();
    fails(&e.remove(), "Another operation is in progress");
    assert_eq!(fs::read(&e.gc).unwrap(), installed);
    assert_eq!(fs::read(&lock).unwrap(), b"git is editing");
    fs::remove_file(&lock).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&ok(e.remove())).unwrap()["state"],
        "missing"
    );
}

#[test]
fn a_hand_edited_include_is_a_conflict_and_nothing_changes() {
    let e = Env::new();
    e.install();
    let edited = format!("[include]\n\tpath = {}\n", e.fragment().display());
    fs::write(&e.gc, &edited).unwrap();
    let fragment = fs::read(e.fragment()).unwrap();
    assert_eq!(e.status()["state"], "installed");
    fails(&e.remove(), "Remove the include manually");
    assert_eq!(fs::read_to_string(&e.gc).unwrap(), edited);
    assert_eq!(fs::read(e.fragment()).unwrap(), fragment, "not made inert");
    assert_eq!(e.status()["state"], "installed");
}

#[test]
fn an_inert_fragment_that_is_not_registered_is_missing_and_repair_refuses() {
    let e = Env::new();
    e.install();
    ok(e.remove());
    assert_inert(&e);
    let status = e.status();
    assert_eq!(status["state"], "missing", "{status}");
    assert!(status["reasons"].as_array().unwrap().is_empty());
    fails(&e.cli(&["hooks", "global", "repair"]), "is not installed");
    assert_inert(&e);
    // Registered again by hand, it is stale and repair writes the hook back.
    fs::write(&e.gc, global_block(&e)).unwrap();
    assert_eq!(e.status()["state"], "stale");
    assert_eq!(e.json(&["hooks", "global", "repair"])["state"], "installed");
}

#[test]
fn removal_through_a_live_second_route_leaves_no_hook_behind() {
    let e = Env::new();
    e.install();
    let other = e.root.join("other.cfg");
    fs::write(
        &other,
        format!("[include]\n\tpath = {}\n", e.fragment().display()),
    )
    .unwrap();
    let mut config = fs::OpenOptions::new().append(true).open(&e.gc).unwrap();
    writeln!(config, "[include]\n\tpath = {}", other.display()).unwrap();
    drop(config);
    let name = e.name();
    let key = format!("hook.{name}.command");
    assert!(
        e.git_raw(
            &e.root,
            &["config", "--global", "--includes", "--get", &key]
        )
        .status
        .success()
    );
    ok(e.remove());
    assert_inert(&e);
    assert!(
        !e.git_raw(
            &e.root,
            &["config", "--global", "--includes", "--get", &key]
        )
        .status
        .success()
    );
}

fn local_config(repo: &Path) -> PathBuf {
    repo.join(".git/config")
}

#[test]
fn the_exclusion_include_is_its_own_block_at_the_end_of_the_local_configuration() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let enabled = e.key("enabled");
    // The user's own setting comes first and the exclusion follows it.
    e.git(&repo, &["config", "--local", &enabled, "true"]);
    let file = e.data.join(format!("exclude-{}.gitconfig", e.name()));
    let out = e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(out["global"], "excluded", "{out}");
    let config = fs::read_to_string(local_config(&repo)).unwrap();
    assert!(
        config.ends_with(&format!(
            "[include]\n\t# mac-apfs-tool hook exclusion\n\tpath = \"{}\"\n",
            file.display()
        )),
        "{config}"
    );
    assert!(config.contains("enabled = true"));
    e.json_in(&repo, &["hooks", "include", "."]);
    let after = fs::read_to_string(local_config(&repo)).unwrap();
    assert!(!after.contains("hook exclusion"), "{after}");
    assert!(after.contains("enabled = true"));
    assert!(local_includes(&e, &repo).is_empty());
}

#[test]
fn exclusion_that_cannot_win_is_undone_and_fails() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.json_in(&repo, &["hooks", "track", "."]);
    // A worktree-scoped setting beats anything in the local configuration.
    e.git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    e.git(&repo, &["config", "--worktree", &e.key("enabled"), "true"]);
    let before = fs::read(local_config(&repo)).unwrap();
    let out = e.cli_in(&repo, &["hooks", "exclude", "."]);
    fails(
        &out,
        "A local setting keeps the hook active in this repository. Nothing was changed.",
    );
    assert_eq!(fs::read(local_config(&repo)).unwrap(), before);
    assert!(local_includes(&e, &repo).is_empty());
    assert!(marker(&repo).is_file(), "still tracked");
    assert!(!local_config(&repo).with_extension("lock").exists());
    assert_eq!(
        e.json_in(&repo, &["hooks", "status", "."])["excluded_by_app"],
        false
    );
}

#[test]
fn include_removes_every_copy_of_the_exclusion_include_before_tracking() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.json_in(&repo, &["hooks", "track", "."]);
    e.json_in(&repo, &["hooks", "exclude", "."]);
    let file = e.data.join(format!("exclude-{}.gitconfig", e.name()));
    let file = file.to_str().unwrap();
    // Plain duplicates, as an older version or the user could leave.
    for _ in 0..2 {
        e.git(&repo, &["config", "--local", "--add", "include.path", file]);
    }
    e.git(
        &repo,
        &["config", "--local", "--add", "include.path", "/else.cfg"],
    );
    assert_eq!(local_includes(&e, &repo).len(), 4);
    let out = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(out["global"], "covered", "{out}");
    assert_eq!(out["excluded_by_app"], false);
    assert_eq!(local_includes(&e, &repo), ["/else.cfg"]);
    assert!(marker(&repo).is_file());
}

#[test]
fn an_exclusion_file_that_is_not_ours_is_never_replaced() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let file = e.data.join(format!("exclude-{}.gitconfig", e.name()));
    fs::write(&file, "mine\n").unwrap();
    let before = fs::read(local_config(&repo)).unwrap();
    fails(
        &e.cli_in(&repo, &["hooks", "exclude", "."]),
        "was not written by mac-apfs-tool",
    );
    assert_eq!(fs::read(&file).unwrap(), b"mine\n");
    assert_eq!(fs::read(local_config(&repo)).unwrap(), before);
    // One of ours that differs (an older text) is rewritten.
    fs::write(
        &file,
        "# mac-apfs-tool: per-repository exclusion of the global Git hook. Included from a repository's local configuration by the app; do not edit.\nold\n",
    )
    .unwrap();
    assert_eq!(
        e.json_in(&repo, &["hooks", "exclude", "."])["global"],
        "excluded"
    );
    assert!(
        fs::read_to_string(&file)
            .unwrap()
            .contains("enabled = false")
    );
}

#[test]
fn dropping_with_a_root_leaves_a_record_the_hook_replaced() {
    let e = Env::new();
    e.install();
    let main = e.repo("main");
    e.git(&main, &["worktree", "add", "-q", "-b", "one", "../one"]);
    e.git(&main, &["worktree", "add", "-q", "-b", "two", "../two"]);
    let (one, two) = (e.root.join("one"), e.root.join("two"));
    let common = main.join(".git");
    let common = common.to_str().unwrap();
    hook_in(&e, &one);
    assert_eq!(e.queue()[0]["root"], one.to_str().unwrap());
    // The app queued a drop for the dead root; the hook replaced the record.
    fs::remove_dir_all(&one).unwrap();
    hook_in(&e, &two);
    assert_eq!(e.queue()[0]["root"], two.to_str().unwrap());
    let out = e.json(&["hooks", "discovered", "drop", common, one.to_str().unwrap()]);
    assert_eq!(out["discovered"].as_array().unwrap().len(), 1, "{out}");
    assert_eq!(e.queue()[0]["root"], two.to_str().unwrap());
    // Without a root the record goes, as before; with its root as well.
    let out = e.json(&["hooks", "discovered", "drop", common, two.to_str().unwrap()]);
    assert_eq!(out["discovered"].as_array().unwrap().len(), 0);
    hook_in(&e, &two);
    assert_eq!(e.queue().len(), 1);
    assert_eq!(
        e.json(&["hooks", "discovered", "drop", common])["discovered"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

fn fragment_alias(e: &Env) -> PathBuf {
    let alias = e.root.join("alias.gitconfig");
    symlink(e.fragment(), &alias).unwrap();
    alias
}

#[test]
fn removal_keeps_the_fragment_while_an_include_if_still_refers_to_it() {
    let e = Env::new();
    e.install();
    let fragment = e.fragment();
    let mut config = fs::OpenOptions::new().append(true).open(&e.gc).unwrap();
    writeln!(
        config,
        "[includeIf \"gitdir:/nowhere/\"]\n\tpath = {}",
        fragment.display()
    )
    .unwrap();
    drop(config);
    let status = e.status();
    assert_eq!(status["state"], "conflict", "{status}");
    assert!(status["reasons"].to_string().contains("includeIf"));
    let removed: Value = serde_json::from_str(&ok(e.remove())).unwrap();
    assert_eq!(removed["state"], "conflict");
    assert!(fragment.exists(), "an inactive includeIf still needs it");
    assert_inert(&e);
    let config = fs::read_to_string(&e.gc).unwrap();
    assert!(config.contains("includeIf"), "{config}");
    assert!(!config.contains("[include]"), "{config}");

    // A relative spelling and a link to the fragment count as well.
    fs::write(&e.gc, "").unwrap();
    e.install();
    let alias = fragment_alias(&e);
    let mut config = fs::OpenOptions::new().append(true).open(&e.gc).unwrap();
    writeln!(
        config,
        "[includeIf \"gitdir:/nowhere/\"]\n\tpath = {}",
        alias.display()
    )
    .unwrap();
    drop(config);
    ok(e.remove());
    assert!(fragment.exists(), "reached through a link");
    assert_inert(&e);
}

#[test]
fn a_malformed_fragment_reached_through_a_link_is_not_a_hard_failure() {
    let e = Env::new();
    e.install();
    let alias = fragment_alias(&e);
    // Another file in the chain includes the fragment through the link, and
    // that is the path Git names when it cannot read it.
    let other = e.root.join("other.cfg");
    fs::write(&other, format!("[include]\n\tpath = {}\n", alias.display())).unwrap();
    e.git(
        &e.root,
        &[
            "config",
            "--global",
            "--add",
            "include.path",
            other.to_str().unwrap(),
        ],
    );
    fs::write(e.fragment(), "[hook \"x\n\tcommand = =\n[[[\n").unwrap();
    let status = e.status();
    assert_ne!(status["state"], "installed");
    assert!(
        !status["reasons"].as_array().unwrap().is_empty(),
        "{status}"
    );
    let repaired = e.json(&["hooks", "global", "repair"]);
    assert!(repaired["state"].is_string());
    assert!(
        fs::read_to_string(e.fragment())
            .unwrap()
            .starts_with("# mac-apfs-tool")
    );
    fs::write(e.fragment(), "[[[\n").unwrap();
    let removed: Value = serde_json::from_str(&ok(e.remove())).unwrap();
    assert!(removed["state"].is_string());
    assert!(e.fragment().exists(), "another route still reaches it");
}

#[test]
fn an_unreadable_effective_configuration_keeps_the_fragment() {
    let e = Env::new();
    e.install();
    let broken = e.root.join("broken.cfg");
    fs::write(&broken, "[[[\n").unwrap();
    e.git(
        &e.root,
        &[
            "config",
            "--global",
            "--add",
            "include.path",
            broken.to_str().unwrap(),
        ],
    );
    let status = e.status();
    assert_eq!(status["state"], "conflict", "{status}");
    ok(e.remove());
    assert!(
        e.fragment().exists(),
        "with the configuration unreadable nothing proves the fragment is unused"
    );
    assert_inert(&e);
    assert!(
        !fs::read_to_string(&e.gc)
            .unwrap()
            .contains("git-hook.gitconfig")
    );
}

#[test]
fn the_hook_closes_inherited_descriptors_before_anything_else() {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::process::CommandExt;
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    // SAFETY: both descriptors were just created and are owned here.
    let (mut reader, writer) = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
    let write_fd = writer.as_raw_fd();
    let mut command = e.cmd("git", &repo);
    command.args(["checkout", "-q", "-b", "feature"]);
    // SAFETY: only dup2 runs between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(write_fd, 9) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let start = Instant::now();
    let out = command.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    drop(writer);
    let mut sink = Vec::new();
    // The hook subshell is the last holder of fd 9, if it kept it.
    reader.read_to_end(&mut sink).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "the detached hook kept fd 9 for {:?}",
        start.elapsed()
    );
}

#[test]
fn a_dead_queued_worktree_is_replaced_by_the_current_one() {
    let e = Env::new();
    e.install();
    let main = e.repo("main");
    e.git(&main, &["worktree", "add", "-q", "-b", "one", "../one"]);
    e.git(&main, &["worktree", "add", "-q", "-b", "two", "../two"]);
    let one = e.root.join("one");
    let two = e.root.join("two");
    hook_in(&e, &one);
    let queue = e.queue();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0]["root"], one.to_str().unwrap());
    let other = e.repo("other");
    hook_in(&e, &other);

    // The queued root is still a live worktree: the record stays.
    hook_in(&e, &two);
    assert_eq!(e.queue()[0]["root"], one.to_str().unwrap());

    // It is deleted: the next sighting takes its place, under the cap, with
    // the other records untouched.
    fs::remove_dir_all(&one).unwrap();
    hook_in(&e, &two);
    let queue = e.queue();
    assert_eq!(queue.len(), 2, "{queue:?}");
    assert_eq!(queue[0]["root"], two.to_str().unwrap());
    assert_eq!(queue[0]["common"], main.join(".git").to_str().unwrap());
    assert_eq!(queue[1]["root"], other.to_str().unwrap());
    let text = fs::read_to_string(e.data.join("discovered.jsonl")).unwrap();
    assert!(text.ends_with('\n') && text.len() < CAP);
}

// A last line that ends in a backslash is continued by whatever follows it: an
// appended block must not become part of that value.
#[test]
fn a_continued_last_line_is_never_joined_to_an_appended_block() {
    let e = Env::new();
    let old = "[core]\n\trepositoryformatversion = 0\\\n";
    fs::write(&e.gc, old).unwrap();
    e.install();
    let config = fs::read_to_string(&e.gc).unwrap();
    assert_eq!(config, format!("{old}\n{}", global_block(&e)));
    let version = |dir: &Path, scope: &str| {
        e.git(
            dir,
            &["config", scope, "--get", "core.repositoryformatversion"],
        )
    };
    assert_eq!(version(&e.root, "--global"), "0\n");
    assert_eq!(e.status()["state"], "installed");
    // Removal takes the block and leaves the user's lines as they were.
    ok(e.remove());
    assert_eq!(fs::read_to_string(&e.gc).unwrap(), format!("{old}\n"));
    assert_eq!(version(&e.root, "--global"), "0\n");

    // The same in a repository's own configuration.
    e.install();
    let repo = e.repo("repo");
    fs::write(local_config(&repo), old).unwrap();
    let out = e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(out["global"], "excluded", "{out}");
    let file = e.data.join(format!("exclude-{}.gitconfig", e.name()));
    let config = fs::read_to_string(local_config(&repo)).unwrap();
    assert_eq!(
        config,
        format!(
            "{old}\n[include]\n\t# mac-apfs-tool hook exclusion\n\tpath = \"{}\"\n",
            file.display()
        )
    );
    assert_eq!(version(&repo, "--local"), "0\n");
    assert_eq!(local_includes(&e, &repo), [file.to_str().unwrap()]);
    e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(
        fs::read_to_string(local_config(&repo)).unwrap(),
        format!("{old}\n")
    );
    assert_eq!(version(&repo, "--local"), "0\n");
}

#[test]
fn removal_keeps_a_fragment_without_our_header_and_says_so() {
    let e = Env::new();
    e.install();
    // The user replaced the fragment with real settings, and another config
    // still includes it.
    let mine = "[user]\n\tname = keep\n";
    fs::write(e.fragment(), mine).unwrap();
    let other = e.root.join("other.cfg");
    fs::write(
        &other,
        format!("[include]\n\tpath = {}\n", e.fragment().display()),
    )
    .unwrap();
    let mut config = fs::OpenOptions::new().append(true).open(&e.gc).unwrap();
    writeln!(config, "[include]\n\tpath = {}", other.display()).unwrap();
    drop(config);
    let removed: Value = serde_json::from_str(&ok(e.remove())).unwrap();
    assert_eq!(fs::read_to_string(e.fragment()).unwrap(), mine);
    assert!(
        removed["reasons"]
            .to_string()
            .contains("The hook file does not belong to the app and was kept."),
        "{removed}"
    );
    let config = fs::read_to_string(&e.gc).unwrap();
    assert!(!config.contains(&global_block(&e)), "{config}");
    assert!(config.contains("other.cfg"));
    assert_eq!(
        e.git(
            &e.root,
            &["config", "--global", "--includes", "--get", "user.name"]
        ),
        "keep\n"
    );

    // With our header the same fragment is made inert, as before.
    fs::write(e.fragment(), format!("{HEADER}{mine}")).unwrap();
    fs::write(&e.gc, global_block(&e)).unwrap();
    ok(e.remove());
    assert_inert(&e);
}

fn logged_writes(log: &Path) -> String {
    fs::read_to_string(log).unwrap_or_default()
}

#[test]
fn include_removes_both_forms_of_every_copy_in_one_pinned_write() {
    let mut e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.json_in(&repo, &["hooks", "track", "."]);
    e.json_in(&repo, &["hooks", "exclude", "."]);
    let file = e.data.join(format!("exclude-{}.gitconfig", e.name()));
    let file = file.to_str().unwrap();
    let before = fs::read_to_string(local_config(&repo)).unwrap();
    // Duplicates by hand, quoted and plain, with other includes between.
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(local_config(&repo))
        .unwrap();
    write!(
        config,
        "[include]\n\tpath = {file}\n[include]\n\tpath = /else.cfg\n\tpath = \"{file}\"\n[user]\n\tname = keep\n"
    )
    .unwrap();
    drop(config);
    assert_eq!(local_includes(&e, &repo).len(), 4);
    // Git itself must not be asked to write anything.
    let log = e.root.join("git.log");
    e.wrapper("log", &format!("echo \"$@\" >> '{}'", log.display()));
    let out = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(out["excluded_by_app"], false);
    assert_eq!(out["global"], "covered", "{out}");
    assert_eq!(local_includes(&e, &repo), ["/else.cfg"]);
    let config = fs::read_to_string(local_config(&repo)).unwrap();
    assert!(config.contains("name = keep"), "{config}");
    assert!(
        config.starts_with(before.split("[include]").next().unwrap()),
        "{config}"
    );
    let log = logged_writes(&log);
    for write in ["--unset", "--add", "--replace", "--set", "--remove-section"] {
        assert!(!log.contains(write), "{log}");
    }
    assert!(marker(&repo).is_file());
}

#[test]
fn include_fails_on_a_lock_and_changes_neither_the_config_nor_the_marker() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.json_in(&repo, &["hooks", "track", "."]);
    e.json_in(&repo, &["hooks", "exclude", "."]);
    assert!(!marker(&repo).exists(), "excluded, so untracked");
    let file = e.data.join(format!("exclude-{}.gitconfig", e.name()));
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(local_config(&repo))
        .unwrap();
    writeln!(config, "[include]\n\tpath = {}", file.display()).unwrap();
    drop(config);
    let before = fs::read(local_config(&repo)).unwrap();
    let lock = repo.join(".git/config.lock");
    fs::write(&lock, "git is editing").unwrap();
    fails(
        &e.cli_in(&repo, &["hooks", "include", "."]),
        "Another operation is in progress",
    );
    assert_eq!(fs::read(local_config(&repo)).unwrap(), before);
    assert_eq!(fs::read(&lock).unwrap(), b"git is editing");
    assert!(!marker(&repo).exists(), "not tracked by the failed call");
    fs::remove_file(&lock).unwrap();
    e.json_in(&repo, &["hooks", "include", "."]);
    assert!(local_includes(&e, &repo).is_empty());
    assert!(marker(&repo).is_file());
}

#[test]
fn an_exclusion_that_is_already_present_must_still_win() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.json_in(&repo, &["hooks", "track", "."]);
    let out = e.json_in(&repo, &["hooks", "exclude", "."]);
    assert_eq!(out["global"], "excluded");
    // Something with a higher priority turns the hook on after the fact.
    e.git(&repo, &["config", "extensions.worktreeConfig", "true"]);
    e.git(&repo, &["config", "--worktree", &e.key("enabled"), "true"]);
    let before = fs::read(local_config(&repo)).unwrap();
    let out = e.cli_in(&repo, &["hooks", "exclude", "."]);
    fails(
        &out,
        "A local setting keeps the hook active in this repository. Nothing was changed.",
    );
    // The include was not added by this call: it stays.
    assert_eq!(fs::read(local_config(&repo)).unwrap(), before);
    assert_eq!(local_includes(&e, &repo).len(), 1);
    assert!(!local_config(&repo).with_extension("lock").exists());
}

#[test]
fn an_exclusion_that_cannot_be_confirmed_is_undone_and_fails() {
    let mut e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let before = fs::read(local_config(&repo)).unwrap();
    // Git can no longer list hooks: the coverage is unknown, not a success.
    e.wrapper(
        "nolist",
        "if [ \"$1\" = hook ] && [ \"$2\" = list ]; then exit 2; fi",
    );
    let out = e.cli_in(&repo, &["hooks", "exclude", "."]);
    fails(&out, "Could not confirm that the exclusion applies");
    assert_eq!(fs::read(local_config(&repo)).unwrap(), before);
    assert!(local_includes(&e, &repo).is_empty());
    assert!(!local_config(&repo).with_extension("lock").exists());
}

#[test]
fn dropping_a_root_matches_its_stored_bytes_and_not_a_link_to_a_replacement() {
    let e = Env::new();
    e.install();
    let main = e.repo("main");
    e.git(&main, &["worktree", "add", "-q", "-b", "one", "../one"]);
    e.git(&main, &["worktree", "add", "-q", "-b", "two", "../two"]);
    let (one, two) = (e.root.join("one"), e.root.join("two"));
    let common = main.join(".git");
    let common = common.to_str().unwrap();
    hook_in(&e, &one);
    fs::remove_dir_all(&one).unwrap();
    hook_in(&e, &two);
    assert_eq!(e.queue()[0]["root"], two.to_str().unwrap());
    // The stale root is now a link to the live replacement: its canonical form
    // is the replacement's root, which is not what the app stored for it.
    symlink(&two, &one).unwrap();
    let out = e.json(&["hooks", "discovered", "drop", common, one.to_str().unwrap()]);
    assert_eq!(out["discovered"].as_array().unwrap().len(), 1, "{out}");
    assert_eq!(e.queue()[0]["root"], two.to_str().unwrap());
    // The stored bytes still drop it.
    let out = e.json(&["hooks", "discovered", "drop", common, two.to_str().unwrap()]);
    assert_eq!(out["discovered"].as_array().unwrap().len(), 0);
}

// An `include` that cannot be taken out by whole lines (the path sits on the
// section header's own line) next to our block: the block alone is never
// removed, the file stays byte for byte and the marker state does not change.
#[test]
fn include_never_writes_a_partial_fix() {
    let e = Env::new();
    e.install();
    let repo = e.repo("repo");
    e.json_in(&repo, &["hooks", "track", "."]);
    e.json_in(&repo, &["hooks", "exclude", "."]);
    let name = e.name();
    let file = e.data.join(format!("exclude-{name}.gitconfig"));
    let config = repo.join(".git/config");
    assert!(!marker(&repo).exists());
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str(&format!("[include] path = \"{}\"\n", file.display()));
    fs::write(&config, &text).unwrap();
    let before = fs::read(&config).unwrap();
    assert_eq!(local_includes(&e, &repo).len(), 2);

    let out = e.cli_in(&repo, &["hooks", "include", "."]);
    assert!(!out.status.success(), "{out:?}");
    let message = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(message.contains("Remove the include of"), "{message}");
    assert!(message.contains(file.to_str().unwrap()), "{message}");
    assert!(message.contains("Nothing was changed"), "{message}");
    assert_eq!(fs::read(&config).unwrap(), before, "byte for byte");
    assert!(!repo.join(".git/config.lock").exists());
    assert!(!marker(&repo).exists(), "the marker state is unchanged");
    assert_eq!(local_includes(&e, &repo).len(), 2);

    // Only the copy on the header's line: nothing is written, and the message
    // is the "no change" one, not a concurrent edit.
    let block_only = String::from_utf8(before.clone()).unwrap();
    let inline = format!("[include] path = \"{}\"\n", file.display());
    let start = block_only.find("[include]\n").expect("our block");
    let end = block_only[start..].find(&inline).unwrap() + start;
    let only_inline = format!("{}{}", &block_only[..start], &block_only[end..]);
    fs::write(&config, &only_inline).unwrap();
    assert_eq!(local_includes(&e, &repo).len(), 1);
    let out = e.cli_in(&repo, &["hooks", "include", "."]);
    assert!(!out.status.success(), "{out:?}");
    let message = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        message.contains("Nothing was changed") && !message.contains("during the operation"),
        "{message}"
    );
    assert_eq!(fs::read_to_string(&config).unwrap(), only_inline);
    fs::write(&config, &before).unwrap();

    // Once the user removes that line by hand, the rest goes.
    fs::write(
        &config,
        String::from_utf8(before)
            .unwrap()
            .replace(&format!("[include] path = \"{}\"\n", file.display()), ""),
    )
    .unwrap();
    let out = e.json_in(&repo, &["hooks", "include", "."]);
    assert_eq!(out["excluded_by_app"], false);
    assert!(local_includes(&e, &repo).is_empty());
}

// A git that works until the file it is told to watch holds `needle`, then
// (once) appends `extra` to it if given, and fails every call from then on.
fn dying_git(e: &mut Env, label: &str, file: &Path, needle: &str, extra: Option<&str>) {
    let append = extra.map_or(String::new(), |x| {
        format!(
            "[ -e '{dir}/tampered' ] || {{ printf '%s\\n' '{x}' >> '{f}'; touch '{dir}/tampered'; }}; ",
            dir = e.root.display(),
            f = file.display()
        )
    });
    let case = format!(
        "if grep -q '{needle}' '{f}' 2>/dev/null; then {append}echo 'git is gone' >&2; exit 127; fi",
        f = file.display()
    );
    e.wrapper(label, &case);
}

#[test]
fn exclude_restores_the_original_bytes_when_git_is_gone_after_the_write() {
    let mut e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let config = repo.join(".git/config");
    let before = fs::read(&config).unwrap();
    dying_git(&mut e, "dead-exclude", &config, "hook exclusion", None);
    let out = e.cli_in(&repo, &["hooks", "exclude", "."]);
    assert!(!out.status.success(), "{out:?}");
    let message = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(message.contains("Could not confirm"), "{message}");
    assert!(!message.contains("desfazer"), "the undo worked: {message}");
    assert_eq!(fs::read(&config).unwrap(), before, "exact original bytes");
    assert!(!repo.join(".git/config.lock").exists());
}

#[test]
fn a_failed_undo_of_exclude_is_reported_and_the_changed_file_is_left_alone() {
    let mut e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let config = repo.join(".git/config");
    dying_git(
        &mut e,
        "tamper-exclude",
        &config,
        "hook exclusion",
        Some("[theirs]"),
    );
    let out = e.cli_in(&repo, &["hooks", "exclude", "."]);
    assert!(!out.status.success(), "{out:?}");
    let message = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(message.contains("Could not undo"), "{message}");
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.contains("[theirs]"), "their change stays: {text}");
    assert!(
        text.contains("hook exclusion"),
        "nothing was guessed: {text}"
    );
    assert!(!repo.join(".git/config.lock").exists());
}

#[test]
fn install_restores_the_original_bytes_when_git_is_gone_after_the_write() {
    let mut e = Env::new();
    let original = "\u{feff}[user]\r\n\tname = keep";
    fs::write(&e.gc, original).unwrap();
    fs::set_permissions(&e.gc, fs::Permissions::from_mode(0o640)).unwrap();
    let before = e.status();
    let (dest, target) = (
        before["destination"].as_str().unwrap().to_string(),
        before["destination_target"].as_str().unwrap().to_string(),
    );
    let gc = e.gc.clone();
    dying_git(&mut e, "dead-install", &gc, "global hook", None);
    let out = e.cli(&[
        "hooks",
        "global",
        "install",
        "--destination",
        &dest,
        "--target",
        &target,
    ]);
    assert!(!out.status.success(), "{out:?}");
    let message = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(message.contains("git is gone"), "{message}");
    assert!(!message.contains("desfazer"), "the undo worked: {message}");
    assert_eq!(fs::read(&e.gc).unwrap(), original.as_bytes());
    assert_eq!(mode(&e.gc), 0o640);
    assert!(!e.root.join("gitconfig.lock").exists());
    assert!(!e.fragment().exists(), "the fragment is restored too");
}

#[test]
fn a_failed_undo_of_install_is_part_of_its_error() {
    let mut e = Env::new();
    fs::write(&e.gc, "[user]\n\tname = keep\n").unwrap();
    let before = e.status();
    let (dest, target) = (
        before["destination"].as_str().unwrap().to_string(),
        before["destination_target"].as_str().unwrap().to_string(),
    );
    let gc = e.gc.clone();
    dying_git(
        &mut e,
        "tamper-install",
        &gc,
        "global hook",
        Some("[theirs]"),
    );
    let out = e.cli(&[
        "hooks",
        "global",
        "install",
        "--destination",
        &dest,
        "--target",
        &target,
    ]);
    assert!(!out.status.success(), "{out:?}");
    let message = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(message.contains("Could not undo"), "{message}");
    assert!(message.contains(&target), "{message}");
    let text = fs::read_to_string(&e.gc).unwrap();
    assert!(
        text.contains("[theirs]") && text.contains("global hook"),
        "{text}"
    );
    assert!(!e.root.join("gitconfig.lock").exists());
}

// The language comes only from MAC_APFS_TOOL_LANG: Portuguese for any value
// that starts with `pt` in any case, English for everything else.
#[test]
fn a_hook_conflict_reason_is_portuguese_with_pt_br() {
    let mut e = Env::new();
    e.install();
    let name = e.name();
    let foreign = e.root.join("foreign.cfg");
    fs::write(&foreign, format!("[hook \"{name}\"]\n\tevent = pre-push\n")).unwrap();
    let mut config = fs::OpenOptions::new().append(true).open(&e.gc).unwrap();
    writeln!(config, "[include]\n\tpath = {}", foreign.display()).unwrap();
    drop(config);

    let english = e.status();
    e.lang = Some("pt-BR");
    let status = e.status();
    // Identifiers stay the same; only the prose changes.
    assert_eq!(status["state"], "conflict");
    assert_eq!(status["state"], english["state"]);
    assert_eq!(status["name"], english["name"]);
    let reasons = status["reasons"].to_string();
    assert!(
        reasons.contains(&format!("Chave de terceiros hook.{name}.event")),
        "{reasons}"
    );
    assert!(!reasons.contains("Third-party"), "{reasons}");
    assert_ne!(reasons, english["reasons"].to_string());
}

#[test]
fn an_exclude_failure_is_portuguese_with_pt_br() {
    let mut e = Env::new();
    e.install();
    let repo = e.repo("repo");
    let before = fs::read(local_config(&repo)).unwrap();
    e.wrapper(
        "nolist",
        "if [ \"$1\" = hook ] && [ \"$2\" = list ]; then exit 2; fi",
    );
    e.lang = Some("pt-BR");
    let out = e.cli_in(&repo, &["hooks", "exclude", "."]);
    fails(
        &out,
        "Não foi possível confirmar que a exclusão vale neste repositório. Nenhuma alteração.",
    );
    assert_eq!(fs::read(local_config(&repo)).unwrap(), before);
}

#[test]
fn a_repository_error_is_portuguese_with_pt_br() {
    let mut e = Env::new();
    let repo = e.repo("repo");
    let sub = repo.join("sub");
    fs::create_dir(&sub).unwrap();
    fails(
        &e.cli_in(&sub, &["repo", "inspect", "."]),
        "Select the root of the repository or of a worktree.",
    );
    e.lang = Some("pt-BR");
    fails(
        &e.cli_in(&sub, &["repo", "inspect", "."]),
        "Selecione a raiz do repositório ou de uma worktree.",
    );
}

#[test]
fn the_language_variable_is_read_by_prefix_and_anything_else_is_english() {
    let mut e = Env::new();
    let repo = e.repo("repo");
    let sub = repo.join("sub");
    fs::create_dir(&sub).unwrap();
    let english = "Select the root of the repository or of a worktree.";
    let portuguese = "Selecione a raiz do repositório ou de uma worktree.";
    for (value, expected) in [
        ("pt", portuguese),
        ("pt_BR", portuguese),
        ("pt-BR", portuguese),
        ("PT", portuguese),
        ("Pt_br.UTF-8", portuguese),
        ("en", english),
        ("fr", english),
        ("", english),
        ("xpt", english),
    ] {
        e.lang = Some(value);
        let out = e.cli_in(&sub, &["repo", "inspect", "."]);
        fails(&out, expected);
        let other = if expected == english {
            portuguese
        } else {
            english
        };
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains(other),
            "{value:?}"
        );
    }
    // LANG and LC_* are not read.
    e.lang = None;
    let out = e
        .cmd(BIN, &sub)
        .env("LANG", "pt_BR.UTF-8")
        .env("LC_ALL", "pt_BR.UTF-8")
        .args(["repo", "inspect", "."])
        .output()
        .unwrap();
    fails(&out, english);
}

fn stream(path: &Path) -> u64 {
    let file = File::open(path).unwrap();
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: libc::ATTR_CMNEXT_CLONEID,
    };
    let mut out = [0u8; 12];
    // SAFETY: both buffers are live and sized for the requested attribute.
    assert_eq!(
        unsafe {
            libc::fgetattrlist(
                file.as_raw_fd(),
                (&raw mut attrs).cast(),
                out.as_mut_ptr().cast(),
                out.len(),
                libc::FSOPT_ATTR_CMN_EXTENDED,
            )
        },
        0,
        "{}",
        std::io::Error::last_os_error()
    );
    assert_eq!(&out[..4], &12u32.to_ne_bytes());
    let id = u64::from_ne_bytes(out[4..].try_into().unwrap());
    assert_ne!(id, 0);
    id
}

fn write_tracked(e: &Env, repo: &Path, files: &[(&str, &str)]) {
    for (name, bytes) in files {
        fs::write(repo.join(name), bytes).unwrap();
    }
    e.git(repo, &["add", "--all"]);
    e.git(repo, &["commit", "-qm", "tracked files"]);
}

fn clean_checkout(e: &Env, path: &Path) {
    // Check diff-files before status has any chance to refresh the index.
    e.git(path, &["diff-files", "--quiet"]);
    assert_eq!(e.git(path, &["status", "--porcelain"]), "");
}

#[test]
fn worktree_add_returns_with_verified_shared_files_and_a_refreshed_index() {
    let e = Env::new();
    let repo = e.repo("repo");
    let odd = "space 'quoted'\ncom acento é";
    let executable = repo.join(odd);
    fs::write(&executable, "shared executable\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(odd, repo.join("link")).unwrap();
    write_tracked(&e, &repo, &[("branch", "old"), ("modified", "committed")]);
    let branch = e
        .git(&repo, &["branch", "--show-current"])
        .trim()
        .to_owned();
    e.git(&repo, &["switch", "-qc", "different"]);
    write_tracked(&e, &repo, &[("branch", "new")]);
    e.git(&repo, &["switch", "-q", &branch]);
    e.git(&repo, &["config", "core.fileMode", "false"]);
    fs::write(repo.join("modified"), "localonly").unwrap();
    fs::write(repo.join("untracked"), "private").unwrap();
    age(&executable);
    let meta = executable.metadata().unwrap();
    e.install();
    e.git(&repo, &["worktree", "add", "-q", "../linked", "different"]);
    let linked = e.root.join("linked");
    let clone = linked.join(odd);
    assert_eq!(stream(&clone), stream(&executable));
    assert_ne!(clone.metadata().unwrap().ino(), meta.ino());
    assert_eq!(fs::read(&clone).unwrap(), b"shared executable\n");
    assert_eq!(mode(&clone), 0o755);
    assert_eq!(e.git(&linked, &["config", "core.fileMode"]).trim(), "false");
    assert!(touched(&clone));
    assert_eq!(executable.metadata().unwrap().ino(), meta.ino());
    assert_eq!(
        executable.metadata().unwrap().modified().unwrap(),
        meta.modified().unwrap()
    );
    assert_eq!(fs::read(linked.join("branch")).unwrap(), b"new");
    assert_eq!(fs::read(linked.join("modified")).unwrap(), b"committed");
    assert_ne!(stream(&linked.join("branch")), stream(&repo.join("branch")));
    assert_ne!(
        stream(&linked.join("modified")),
        stream(&repo.join("modified"))
    );
    assert_eq!(fs::read_link(linked.join("link")).unwrap(), Path::new(odd));
    assert!(!linked.join("untracked").exists());
    let admin = repo.join(".git/worktrees/linked");
    assert!(!fs::read_dir(admin).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("mac-apfs-tool-share-")
    }));
    clean_checkout(&e, &linked);

    e.git(&linked, &["worktree", "add", "-q", "--detach", "../nested"]);
    let nested = e.root.join("nested");
    assert_eq!(
        stream(&nested.join("branch")),
        stream(&linked.join("branch"))
    );
    clean_checkout(&e, &nested);
    e.git(
        &linked,
        &[
            "worktree",
            "add",
            "-q",
            "--no-checkout",
            "--detach",
            "../empty",
        ],
    );
    assert!(!e.root.join("empty").join(odd).exists());
}

#[test]
fn bare_repository_can_seed_from_an_existing_linked_worktree() {
    let e = Env::new();
    let repo = e.repo("repo");
    write_tracked(&e, &repo, &[("tracked", "data")]);
    e.git(&repo, &["clone", "-q", "--bare", ".", "../bare"]);
    let bare = e.root.join("bare");
    e.git(&bare, &["config", "core.splitIndex", "true"]);
    e.git(&bare, &["worktree", "add", "-q", "--detach", "../first"]);
    e.install();
    e.git(&bare, &["worktree", "add", "-q", "--detach", "../second"]);
    assert_eq!(
        stream(&e.root.join("first/tracked")),
        stream(&e.root.join("second/tracked"))
    );
    clean_checkout(&e, &e.root.join("second"));
}

#[test]
fn ordinary_git_events_leave_working_files_alone() {
    let e = Env::new();
    let repo = e.repo("repo");
    write_tracked(&e, &repo, &[("tracked", "data")]);
    let branch = e
        .git(&repo, &["branch", "--show-current"])
        .trim()
        .to_owned();
    e.git(&repo, &["worktree", "add", "-qb", "feature", "../linked"]);
    let linked = e.root.join("linked");
    write_tracked(&e, &linked, &[("feature", "data")]);
    e.git(&repo, &["switch", "-qc", "other"]);
    write_tracked(&e, &repo, &[("other", "data")]);
    e.install();
    let original = linked.join("tracked").metadata().unwrap().ino();
    e.git(&linked, &["switch", "-qc", "switched"]);
    e.git(&linked, &["merge", "-q", "--no-edit", "other"]);
    assert_eq!(linked.join("tracked").metadata().unwrap().ino(), original);
    e.git(&repo, &["clone", "-q", "-b", &branch, ".", "../clone"]);
    let clone = e.root.join("clone/tracked");
    let cloned = clone.metadata().unwrap().ino();
    settle();
    assert_eq!(linked.join("tracked").metadata().unwrap().ino(), original);
    assert_ne!(
        stream(&linked.join("tracked")),
        stream(&repo.join("tracked"))
    );
    assert_eq!(clone.metadata().unwrap().ino(), cloned);
    assert_ne!(stream(&clone), stream(&repo.join("tracked")));
}

#[test]
fn old_hook_command_only_notifies_until_repaired_and_exclusions_still_apply() {
    let e = Env::new();
    let repo = e.repo("repo");
    write_tracked(&e, &repo, &[("tracked", "data")]);
    let status = e.install();
    let exe = status["executable"].as_str().unwrap();
    let old = format!(
        "__mat() {{ ( [ -x '{exe}' ] && MAC_APFS_TOOL_HOOK=global exec '{exe}' hook \"$@\" ) </dev/null >/dev/null 2>&1 & return 0; }}; __mat"
    );
    let key = e.key("command");
    e.git(
        &repo,
        &[
            "config",
            "--file",
            e.fragment().to_str().unwrap(),
            &key,
            &old,
        ],
    );
    assert_eq!(e.status()["state"], "stale");
    e.json_in(&repo, &["hooks", "track", "."]);
    age(&marker(&repo));
    e.git(&repo, &["worktree", "add", "-q", "--detach", "../old"]);
    assert!(touched_soon(&marker(&repo)));
    assert_ne!(
        stream(&repo.join("tracked")),
        stream(&e.root.join("old/tracked"))
    );
    assert_eq!(e.json(&["hooks", "global", "repair"])["state"], "installed");
    e.json_in(&repo, &["hooks", "exclude", "."]);
    e.git(&repo, &["worktree", "add", "-q", "--detach", "../excluded"]);
    assert_ne!(
        stream(&repo.join("tracked")),
        stream(&e.root.join("excluded/tracked"))
    );
}

#[test]
fn foreground_hook_checks_arguments_and_preserves_existing_checkout_metadata() {
    let e = Env::new();
    let repo = e.repo("repo");
    fs::create_dir(repo.join("dir")).unwrap();
    write_tracked(
        &e,
        &repo,
        &[
            ("tracked", "data"),
            ("dir/file", "file"),
            ("sparse", "sparse"),
        ],
    );
    e.git(&repo, &["worktree", "add", "-q", "--detach", "../linked"]);
    let linked = e.root.join("linked");
    let tracked = linked.join("tracked");
    let original = tracked.metadata().unwrap().ino();
    age(&tracked);
    let modified = tracked.metadata().unwrap().modified().unwrap();
    let external = e.root.join("external");
    fs::rename(linked.join("dir"), &external).unwrap();
    symlink(&external, linked.join("dir")).unwrap();
    let external_file = external.join("file");
    let external_inode = external_file.metadata().unwrap().ino();
    e.git(&linked, &["update-index", "--skip-worktree", "sparse"]);
    fs::remove_file(linked.join("sparse")).unwrap();
    fs::write(linked.join("untracked"), "private").unwrap();

    let invoke = |args: &[&str]| {
        let out = e
            .cmd(BIN, &linked)
            .env("MAC_APFS_TOOL_HOOK", "global-sync")
            .arg("hook")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(),
            "{out:?}"
        );
    };
    invoke(&["1"]);
    invoke(&["abc", "new", "1"]);
    assert_eq!(tracked.metadata().unwrap().ino(), original);

    invoke(&[&"0".repeat(64), "new", "1"]);
    assert_eq!(stream(&tracked), stream(&repo.join("tracked")));
    assert_eq!(tracked.metadata().unwrap().modified().unwrap(), modified);
    assert_eq!(external_file.metadata().unwrap().ino(), external_inode);
    assert_eq!(fs::read_link(linked.join("dir")).unwrap(), external);
    assert!(!linked.join("sparse").exists());
    assert_eq!(fs::read(linked.join("untracked")).unwrap(), b"private");
}

#[test]
fn a_missing_executable_does_not_fail_worktree_add() {
    let e = Env::new();
    let repo = e.repo("repo");
    write_tracked(&e, &repo, &[("tracked", "data")]);
    let exe = e.root.join("removed 'exe'");
    fs::copy(BIN, &exe).unwrap();
    ok(e.install_with(exe.to_str().unwrap()));
    fs::remove_file(&exe).unwrap();
    e.git(&repo, &["worktree", "add", "-q", "--detach", "../linked"]);
    assert_ne!(
        stream(&e.root.join("linked/tracked")),
        stream(&repo.join("tracked"))
    );
    clean_checkout(&e, &e.root.join("linked"));
}

#[test]
fn configured_main_worktree_with_a_separate_git_dir_can_seed() {
    let e = Env::new();
    e.git(
        &e.root,
        &[
            "init",
            "-q",
            "--template=",
            "--separate-git-dir=admin",
            "main",
        ],
    );
    let main = e.root.join("main");
    e.git(&main, &["config", "core.worktree", "../main"]);
    write_tracked(&e, &main, &[("tracked", "data")]);
    e.install();
    e.git(&main, &["worktree", "add", "-q", "--detach", "../linked"]);
    let linked = e.root.join("linked");
    assert_eq!(
        stream(&main.join("tracked")),
        stream(&linked.join("tracked"))
    );
    clean_checkout(&e, &linked);
}

#[test]
fn a_file_held_for_writing_during_worktree_add_gets_its_original_back() {
    let e = Env::new();
    let repo = e.repo("repo");
    write_tracked(&e, &repo, &[("held", "data\n"), ("z", "other\n")]);
    fs::create_dir_all(repo.join(".git/info")).unwrap();
    fs::write(
        repo.join(".git/info/attributes"),
        "held filter=hold\nz filter=wait\n",
    )
    .unwrap();
    let held = e.root.join("linked/held");
    let (opened, go, done) = (
        e.root.join("opened"),
        e.root.join("go"),
        e.root.join("done"),
    );
    // Started while Git writes the first file, it opens that file and keeps it
    // open; Git only goes on to the next file, and the hook, after that.
    let writer = e.root.join("writer");
    script(
        &writer,
        &format!(
            "until [ -s '{0}' ]; do sleep 0.02; done\nexec 3>>'{0}'\ntouch '{1}'\n\
             n=0\nuntil [ -e '{2}' ] || [ $n -gt 500 ]; do sleep 0.02; n=$((n+1)); done\n\
             echo late >&3\ntouch '{3}'\n",
            held.display(),
            opened.display(),
            go.display(),
            done.display()
        ),
    );
    let (hold, wait) = (e.root.join("hold"), e.root.join("wait"));
    script(
        &hold,
        &format!("'{}' </dev/null >/dev/null 2>&1 &\ncat\n", writer.display()),
    );
    script(
        &wait,
        &format!(
            "n=0\nuntil [ -e '{}' ] || [ $n -gt 200 ]; do sleep 0.02; n=$((n+1)); done\ncat\n",
            opened.display()
        ),
    );
    for (name, command) in [("hold", &hold), ("wait", &wait)] {
        let command = format!("'{}'", command.display());
        e.git(
            &repo,
            &["config", &format!("filter.{name}.smudge"), &command],
        );
        e.git(&repo, &["config", &format!("filter.{name}.clean"), "cat"]);
    }
    e.install();
    e.git(&repo, &["worktree", "add", "-q", "--detach", "../linked"]);
    assert!(opened.exists());
    assert_eq!(
        stream(&e.root.join("linked/z")),
        stream(&repo.join("z")),
        "the others are shared"
    );
    fs::write(&go, "").unwrap();
    assert!(wait_for(|| done.exists()));
    assert_eq!(fs::read(&held).unwrap(), b"data\nlate\n");
    assert_eq!(fs::read(repo.join("held")).unwrap(), b"data\n");
}

#[test]
fn leaving_an_unborn_branch_in_an_existing_worktree_shares_nothing() {
    let e = Env::new();
    let repo = e.repo("repo");
    write_tracked(&e, &repo, &[("tracked", "data")]);
    e.git(&repo, &["worktree", "add", "-qb", "feature", "../linked"]);
    e.install();
    let linked = e.root.join("linked");
    e.git(&linked, &["checkout", "-q", "--orphan", "unborn"]);
    e.git(&linked, &["checkout", "-q", "feature"]);
    settle();
    assert_ne!(
        stream(&linked.join("tracked")),
        stream(&repo.join("tracked"))
    );
}

#[test]
fn the_index_is_not_locked_while_it_is_refreshed() {
    let e = Env::new();
    let repo = e.repo("repo");
    write_tracked(&e, &repo, &[("tracked", "data")]);
    fs::create_dir_all(repo.join(".git/info")).unwrap();
    fs::write(
        repo.join(".git/info/attributes"),
        "tracked filter=observe\n",
    )
    .unwrap();
    let (seen, locked) = (e.root.join("seen"), e.root.join("locked"));
    let observe = e.root.join("observe");
    script(
        &observe,
        &format!(
            "case \"$GIT_INDEX_FILE\" in *mac-apfs-tool-share-*) touch '{}'\n\
             [ ! -e '{}/.git/worktrees/linked/index.lock' ] || touch '{}' ;; esac\ncat\n",
            seen.display(),
            repo.display(),
            locked.display()
        ),
    );
    let command = format!("'{}'", observe.display());
    e.git(&repo, &["config", "filter.observe.clean", &command]);
    e.install();
    e.git(&repo, &["worktree", "add", "-q", "--detach", "../linked"]);
    assert!(seen.exists(), "the refresh read the file");
    assert!(!locked.exists());
    clean_checkout(&e, &e.root.join("linked"));
}
