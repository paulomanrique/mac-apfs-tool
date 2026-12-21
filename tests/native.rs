#![cfg(target_os = "macos")]

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mac-apfs-tool-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn run(root: &Path, bin: &str, args: &[&str]) -> Output {
    let mut cmd = Command::new(bin);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(name);
        }
    }
    cmd.current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(args)
        .output()
        .unwrap()
}
fn success(result: Output) -> String {
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}
fn git(root: &Path, args: &[&str]) -> String {
    success(run(root, "git", args))
}
const BIN: &str = env!("CARGO_BIN_EXE_mac-apfs-tool");

#[test]
fn scan_excludes_symlinks_hardlinks_git_and_equal_prefixes() {
    let t = Temp::new();
    let root = &t.0;
    let mut bytes = vec![42u8; 8192];
    fs::write(root.join("a"), &bytes).unwrap();
    fs::write(root.join("b"), &bytes).unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(root.join(".git/ignored"), &bytes).unwrap();
    fs::write(root.join("hard"), &bytes).unwrap();
    fs::hard_link(root.join("hard"), root.join("link")).unwrap();
    symlink("a", root.join("sym")).unwrap();
    symlink(".", root.join("cycle")).unwrap();
    bytes[8000] = 0;
    fs::write(root.join("different"), &bytes).unwrap();
    let out = success(run(root, BIN, &["scan", "."]));
    assert!(out.contains("files=3 skipped=5 already_shared=0 duplicate_groups=1 candidates=1 candidate_logical_bytes=8192"),"{out}");
    assert!(!out.contains("different"));
    assert_eq!(fs::read(root.join("a")).unwrap(), vec![42u8; 8192]);
}

fn repo(root: &Path) -> PathBuf {
    git(root, &["init", "-q", "--template=", "repo"]);
    let src = root.join("repo");
    fs::create_dir(src.join("src")).unwrap();
    fs::write(src.join("src/main"), [77u8; 8192]).unwrap();
    fs::write(src.join("changed"), b"data").unwrap();
    fs::write(src.join("line\nbreak"), b"tracked").unwrap();
    fs::write(src.join("empty"), b"").unwrap();
    symlink("changed", src.join("sym")).unwrap();
    git(&src, &["add", "."]);
    git(
        &src,
        &[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@localhost",
            "commit",
            "-qm",
            "fixture",
        ],
    );
    src
}

#[test]
fn worktree_shares_clean_files_only_and_isolates_writes() {
    let t = Temp::new();
    let src = repo(&t.0);
    let dst = t.0.join("new tree");
    fs::write(src.join("changed"), b"edit").unwrap();
    fs::write(src.join("private"), b"secret").unwrap();
    fs::set_permissions(src.join("src/main"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir_all(src.join(".git/hooks")).unwrap();
    let hook = src.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        b"#!/bin/sh\ntest -f src/main && echo \"$3\" >> ../hook-result\n",
    )
    .unwrap();
    fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
    let out = success(run(
        &t.0,
        BIN,
        &["worktree", "repo", "new tree", "-b", "test-native"],
    ));
    assert!(
        out.contains("cloned_files=2 cloned_logical_bytes=8199"),
        "{out}"
    );
    assert_eq!(fs::read_to_string(t.0.join("hook-result")).unwrap(), "1\n");
    assert_eq!(git(&dst, &["branch", "--show-current"]), "test-native\n");
    assert_eq!(git(&dst, &["status", "--porcelain"]), "");
    assert_eq!(fs::read(dst.join("changed")).unwrap(), b"data");
    assert!(!dst.join("private").exists());
    assert_eq!(
        fs::read_link(dst.join("sym")).unwrap(),
        Path::new("changed")
    );
    assert_eq!(dst.join("src/main").metadata().unwrap().mode() & 0o111, 0);
    let report = success(run(&t.0, BIN, &["scan", "."]));
    assert!(report.contains("already_shared=2"), "{report}");
    fs::write(dst.join("src/main"), [66u8; 8192]).unwrap();
    assert_eq!(fs::read(src.join("src/main")).unwrap(), [77u8; 8192]);
    assert_eq!(fs::read(src.join("changed")).unwrap(), b"edit");
    git(&dst, &["restore", "src/main"]);
    git(&src, &["worktree", "remove", "../new tree"]);
    git(&src, &["fsck", "--full"]);
}

#[test]
fn refuses_existing_target_before_registering_worktree() {
    let t = Temp::new();
    let src = repo(&t.0);
    let before = git(&src, &["worktree", "list", "--porcelain"]);
    fs::create_dir(t.0.join("other")).unwrap();
    assert!(
        !run(&t.0, BIN, &["worktree", "repo", "other"])
            .status
            .success()
    );
    assert!(
        !run(&t.0, BIN, &["worktree", "repo", "repo/nested"])
            .status
            .success()
    );
    assert_eq!(git(&src, &["worktree", "list", "--porcelain"]), before);
}

#[test]
fn offline_dedup_needs_explicit_flag_and_preserves_modes_times_and_edits() {
    let t = Temp::new();
    let dir = &t.0;
    for name in ["a", "b", "c"] {
        fs::write(dir.join(name), [17u8; 8192]).unwrap();
    }
    let b = dir.join("b");
    fs::set_permissions(&b, fs::Permissions::from_mode(0o750)).unwrap();
    let before = b.metadata().unwrap();
    assert!(!run(dir, BIN, &["dedup", "."]).status.success());
    assert_eq!(b.metadata().unwrap().ino(), before.ino());
    let out = success(run(dir, BIN, &["dedup", "--offline", "."]));
    assert!(out.contains("replaced=2"), "{out}");
    let after = b.metadata().unwrap();
    assert_ne!(before.ino(), after.ino());
    assert_eq!(before.mode(), after.mode());
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    let out = success(run(dir, BIN, &["scan", "."]));
    assert!(out.contains("already_shared=2 duplicate_groups=0"), "{out}");
    fs::write(&b, [23u8; 8192]).unwrap();
    assert_eq!(fs::read(dir.join("a")).unwrap(), [17u8; 8192]);
    assert_eq!(fs::read(dir.join("c")).unwrap(), [17u8; 8192]);
}

#[test]
fn offline_dedup_skips_locked_files_and_custom_attributes() {
    let t = Temp::new();
    let dir = &t.0;
    for name in ["a", "b", "c"] {
        fs::write(dir.join(name), [42u8; 4096]).unwrap();
    }
    let held = fs::File::open(dir.join("b")).unwrap();
    held.lock().unwrap();
    success(run(dir, "xattr", &["-w", "user.test", "marker", "c"]));
    let out = success(run(dir, BIN, &["dedup", "--offline", "."]));
    assert!(out.contains("replaced=0"), "{out}");
    assert_eq!(
        success(run(dir, "xattr", &["-p", "user.test", "c"])),
        "marker\n"
    );
    drop(held);
    let out = success(run(dir, BIN, &["dedup", "--offline", "."]));
    assert!(out.contains("replaced=1"), "{out}");
}

#[test]
fn independent_file_joins_existing_clones_without_replacing_either() {
    let t = Temp::new();
    let dir = &t.0;
    for name in ["z", "y"] {
        fs::write(dir.join(name), [7u8; 4096]).unwrap();
    }
    success(run(dir, BIN, &["dedup", "--offline", "."]));
    let ids = || ["y", "z"].map(|p| dir.join(p).metadata().unwrap().ino());
    let saved = ids();
    fs::write(dir.join("a"), [7u8; 4096]).unwrap();
    let out = success(run(dir, BIN, &["dedup", "--offline", "."]));
    assert!(out.contains("replaced=1"), "{out}");
    assert_eq!(ids(), saved);
    let out = success(run(dir, BIN, &["scan", "."]));
    assert!(out.contains("already_shared=2 duplicate_groups=0"), "{out}");
}

#[test]
fn detached_worktree_uses_requested_commit_and_git_line_endings() {
    let t = Temp::new();
    let src = repo(&t.0);
    fs::write(src.join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
    fs::write(src.join("file.txt"), "content\n").unwrap();
    git(&src, &["add", "."]);
    git(
        &src,
        &[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@localhost",
            "commit",
            "-qm",
            "line endings",
        ],
    );
    success(run(&t.0, BIN, &["worktree", "repo", "head"]));
    let head = t.0.join("head");
    assert_eq!(fs::read(head.join("file.txt")).unwrap(), b"content\r\n");
    assert_eq!(git(&head, &["status", "--porcelain"]), "");
    assert_eq!(git(&head, &["branch", "--show-current"]), "");
    git(&src, &["worktree", "remove", "../head"]);
    success(run(&t.0, BIN, &["worktree", "repo", "old", "HEAD~1"]));
    assert!(!t.0.join("old/file.txt").exists());
    git(&src, &["worktree", "remove", "../old"]);
}

#[test]
fn previous_exchange_is_preserved_and_prevents_reentry() {
    let t = Temp::new();
    let dir = &t.0;
    let stage = dir.join(".mac-apfs-tool-exchange");
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("exchange"), b"preserve").unwrap();
    for name in ["a", "b"] {
        fs::write(dir.join(name), b"same").unwrap();
    }
    let before = dir.join("b").metadata().unwrap().ino();
    assert!(!run(dir, BIN, &["dedup", "--offline", "."]).status.success());
    assert_eq!(dir.join("b").metadata().unwrap().ino(), before);
    assert_eq!(fs::read(stage.join("exchange")).unwrap(), b"preserve");
}

#[test]
fn scan_progress_is_on_stderr_and_quiet_preserves_the_report() {
    let t = Temp::new();
    for name in ["a", "b"] {
        fs::File::create(t.0.join(name))
            .unwrap()
            .set_len(9 * 1024 * 1024 + 1)
            .unwrap();
    }
    let scan = run(&t.0, BIN, &["scan", "."]);
    let progress = String::from_utf8_lossy(&scan.stderr);
    assert!(progress.starts_with("Scanning "), "{progress}");
    assert!(
        progress.contains("Inventory complete  files=2"),
        "{progress}"
    );
    assert!(progress.contains("same_size_files=2"), "{progress}");
    assert!(progress.contains("Scan complete in "), "{progress}");
    let out = success(scan);
    assert!(out.contains("duplicate_groups=1"), "{out}");
    let quiet = run(&t.0, BIN, &["scan", "--quiet", "."]);
    assert!(quiet.stderr.is_empty(), "{quiet:?}");
    assert_eq!(out, success(quiet));
}

fn json(root: &Path, args: &[&str]) -> serde_json::Value {
    serde_json::from_str(&success(run(root, BIN, args))).unwrap()
}

#[test]
fn repository_dedup_checks_scope_and_accounts_for_nested_worktrees_once() {
    let t = Temp::new();
    let src = repo(&t.0);
    let initial = json(&src, &["repo", "scan", "."]);
    let nested = src.join("nested tree");
    git(
        &src,
        &["worktree", "add", "--detach", "nested tree", "HEAD"],
    );
    let outsider = t.0.join("unrelated");
    fs::write(&outsider, [77u8; 8192]).unwrap();
    let ino = outsider.metadata().unwrap().ino();
    assert!(
        !run(
            &src,
            BIN,
            &[
                "repo",
                "dedup",
                "--offline",
                ".",
                initial["scope"].as_str().unwrap()
            ]
        )
        .status
        .success()
    );
    let scan = json(&nested, &["repo", "scan", "."]);
    let rows = scan["trees"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["totals"]["size"], 8203);
    assert_eq!(rows[1]["totals"]["potential"], 8203);
    assert_eq!(rows[1]["totals"]["shared"], 0);
    assert!(rows[1]["branch"].as_str().unwrap().starts_with("HEAD"));
    let after = json(
        &src,
        &[
            "repo",
            "dedup",
            "--offline",
            ".",
            scan["scope"].as_str().unwrap(),
        ],
    );
    assert_eq!(after["replaced"], 3);
    assert_eq!(after["trees"][1]["totals"]["shared"], 8203);
    assert_eq!(after["trees"][1]["totals"]["potential"], 0);
    assert_eq!(after["trees"][0]["totals"]["shared"], 0);
    fs::write(nested.join("changed"), "new").unwrap();
    assert_eq!(fs::read(src.join("changed")).unwrap(), b"data");
    assert_eq!(outsider.metadata().unwrap().ino(), ino);
}

#[test]
fn hooks_handle_real_checkouts_and_preserve_existing_integrations() {
    let t = Temp::new();
    let src = repo(&t.0);
    let dir = src.join(".git/hooks");
    fs::create_dir_all(&dir).unwrap();
    let custom = dir.join("post-merge");
    fs::write(&custom, b"other integration").unwrap();
    assert_eq!(json(&src, &["hooks", "status", "."])["hooks"], "conflict");
    assert!(!run(&src, BIN, &["hooks", "install", "."]).status.success());
    assert!(!dir.join("post-checkout").exists());
    assert_eq!(fs::read(&custom).unwrap(), b"other integration");
    fs::remove_file(custom).unwrap();
    git(&src, &["config", "core.hooksPath", ".husky"]);
    assert_eq!(json(&src, &["hooks", "status", "."])["hooks"], "custom");
    assert!(!run(&src, BIN, &["hooks", "install", "."]).status.success());
    git(&src, &["config", "--unset", "core.hooksPath"]);
    for _ in 0..2 {
        assert_eq!(json(&src, &["hooks", "install", "."])["hooks"], "installed");
    }
    let marker = src.join(".git/mac-apfs-tool-worktrees-changed");
    assert!(!marker.exists());
    git(
        &src,
        &["worktree", "add", "--detach", "../new tree", "HEAD"],
    );
    assert!(marker.is_file());
    let dst = t.0.join("new tree");
    fs::remove_file(&marker).unwrap();
    git(&dst, &["checkout", "-q", "-b", "feature/test"]);
    assert!(marker.is_file());
    assert_eq!(json(&dst, &["hooks", "status", "."])["hooks"], "installed");
    assert_eq!(json(&dst, &["hooks", "remove", "."])["hooks"], "missing");
    assert!(!dir.join("post-checkout").exists());
    assert!(!dir.join("post-merge").exists());
    assert_eq!(
        json(&src, &["repo", "scan", "."])["trees"][1]["totals"]["shared"],
        0
    );
}

#[test]
fn desktop_and_standalone_hooks_interoperate_and_modified_scripts_are_preserved() {
    let t = Temp::new();
    let src = repo(&t.0);
    let nested = t.0.join("mac-apfs-tool's App Bundle");
    fs::create_dir(&nested).unwrap();
    let tool = nested.join("mac-apfs-tool");
    fs::copy(BIN, &tool).unwrap();
    success(run(
        &src,
        tool.to_str().unwrap(),
        &["hooks", "install", "."],
    ));
    assert_eq!(json(&src, &["hooks", "status", "."])["hooks"], "installed");
    git(&src, &["checkout", "-q", "-b", "topic"]);
    assert!(src.join(".git/mac-apfs-tool-worktrees-changed").exists());
    fs::remove_file(tool).unwrap();
    assert_eq!(json(&src, &["hooks", "status", "."])["hooks"], "stale");
    let script = src.join(".git/hooks/post-checkout");
    let mut body = fs::read(&script).unwrap();
    body.extend_from_slice(b"# local edits\n");
    fs::write(&script, &body).unwrap();
    assert!(!run(&src, BIN, &["hooks", "remove", "."]).status.success());
    assert_eq!(fs::read(script).unwrap(), body);
    assert!(src.join(".git/hooks/post-merge").exists());
}

#[test]
fn repository_progress_streams_phases_without_changing_json_report() {
    let t = Temp::new();
    let src = repo(&t.0);
    git(&src, &["worktree", "add", "--detach", "../wt", "HEAD"]);
    let initial = json(&src, &["repo", "scan", "."]);
    let scope = initial["scope"].as_str().unwrap();
    let out = Command::new(BIN)
        .current_dir(&src)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("MAC_APFS_TOOL_PROGRESS", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["repo", "dedup", "--offline", ".", scope])
        .output()
        .unwrap();
    let events: Vec<serde_json::Value> = std::str::from_utf8(&out.stderr)
        .unwrap()
        .lines()
        .map(|line| {
            serde_json::from_str(line.strip_prefix("mac-apfs-tool-progress ").unwrap()).unwrap()
        })
        .collect();
    let result: serde_json::Value = serde_json::from_str(&success(out)).unwrap();
    assert_eq!(result["replaced"], 3);
    assert_eq!(events.first().unwrap()["pass"], "prepare");
    assert_eq!(events.last().unwrap()["pass"], "verify");
    let mut replacing = events.iter().filter(|e| e["phase"] == "Replacing");
    let start = replacing.next().unwrap();
    assert_eq!(start["targets"], 3);
    assert_eq!(start["reviewed"], 0);
    let finish = replacing.next_back().unwrap();
    assert_eq!(finish["reviewed"], 3);
    assert_eq!(finish["replaced"], result["replaced"]);
    assert_eq!(finish["targets"], finish["reviewed"]);
}

#[test]
fn legacy_exchange_and_hooks_require_explicit_recovery() {
    let t = Temp::new();
    let src = repo(&t.0);
    let stage = src.join(".vdisk-exchange");
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("exchange"), b"data").unwrap();
    let scan = json(&src, &["repo", "scan", "."]);
    assert_eq!(scan["trees"][0]["totals"]["potential"], 0);
    assert!(
        !run(&src, BIN, &["dedup", "--offline", "."])
            .status
            .success()
    );
    assert_eq!(fs::read(stage.join("exchange")).unwrap(), b"data");

    let hooks = src.join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    let old = hooks.join("post-checkout");
    let script = b"#!/bin/sh\n# Grove APFS\nexe='/old/vdisk-native'\nif test -x \"$exe\"; then\n  \"$exe\" hook </dev/null || :\nfi\nexit 0\n";
    fs::write(&old, script).unwrap();
    fs::set_permissions(&old, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(json(&src, &["hooks", "status", "."])["hooks"], "stale");
    assert!(!run(&src, BIN, &["hooks", "install", "."]).status.success());
    assert_eq!(fs::read(&old).unwrap(), script);
    assert_eq!(json(&src, &["hooks", "remove", "."])["hooks"], "missing");
    assert_eq!(json(&src, &["hooks", "install", "."])["hooks"], "installed");
    assert!(fs::read_to_string(old).unwrap().contains("# mac-apfs-tool"));
}
