#![cfg(target_os = "macos")]
//! `repo find DIR`. Every test runs in its own canonical temporary directory
//! with an isolated home, Git configuration and data directory.

use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_mac-apfs-tool");

struct Env {
    root: PathBuf,
    path: Option<PathBuf>,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Env {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mac-apfs-tool-find-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        fs::create_dir(root.join("home")).unwrap();
        Env { root, path: None }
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
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("home/.config"))
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@localhost")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@localhost")
            .env("MAC_APFS_TOOL_DATA_DIR", self.root.join("data"));
        if let Some(path) = &self.path {
            c.env("PATH", path);
        }
        c
    }

    fn git(&self, dir: &Path, args: &[&str]) {
        // No background maintenance: it would still be writing to the fixture
        // while a test looks at it.
        let quiet = ["-c", "maintenance.auto=false", "-c", "gc.auto=0"];
        let out = self
            .cmd("git", dir)
            .args(quiet)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A main repository with one commit at `root/rel`.
    fn repo(&self, rel: &str) -> PathBuf {
        let path = self.root.join(rel);
        fs::create_dir_all(&path).unwrap();
        self.git(&path, &["init", "-q", "-b", "main"]);
        self.git(&path, &["commit", "-q", "--allow-empty", "-m", "first"]);
        path
    }

    /// A linked worktree of `main` at `root/rel`.
    fn worktree(&self, main: &Path, rel: &str) -> PathBuf {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        self.git(
            main,
            &["worktree", "add", "-q", "--detach", path.to_str().unwrap()],
        );
        path
    }

    fn dir(&self, rel: &str) -> PathBuf {
        let path = self.root.join(rel);
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// Runs `repo find DIR` and fails the test, instead of hanging, when the
    /// command does not exit within ten seconds.
    fn find(&self, dir: &Path) -> Output {
        let mut child = self
            .cmd(BIN, &self.root)
            .args(["repo", "find"])
            .arg(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Both pipes are drained while the deadline runs, so a large report
        // cannot block the child on a full pipe.
        fn drain(
            mut pipe: impl std::io::Read + Send + 'static,
        ) -> std::thread::JoinHandle<Vec<u8>> {
            std::thread::spawn(move || {
                let mut data = Vec::new();
                pipe.read_to_end(&mut data).unwrap();
                data
            })
        }
        let stdout = drain(child.stdout.take().unwrap());
        let stderr = drain(child.stderr.take().unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("repo find did not exit within 10 seconds");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Output {
            status,
            stdout: stdout.join().unwrap(),
            stderr: stderr.join().unwrap(),
        }
    }

    fn json(&self, dir: &Path) -> Value {
        let out = self.find(dir);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stderr.is_empty());
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(text.matches('\n').count(), 1, "one JSON line: {text:?}");
        serde_json::from_str(&text).unwrap()
    }
}

fn entry(root: &Path) -> Value {
    json!({"root": root, "common": root.join(".git")})
}

fn report(entries: &[Value], skipped: usize) -> Value {
    json!({"repositories": entries, "skipped": skipped})
}

#[test]
fn finds_repositories_at_any_depth_sorted_by_root() {
    let env = Env::new();
    let parent = env.dir("parent");
    let zed = env.repo("parent/zed");
    let nested = env.repo("parent/org/repo");
    let alpha = env.repo("parent/alpha");
    env.dir("parent/empty/dir");
    assert_eq!(
        env.json(&parent),
        report(&[entry(&alpha), entry(&nested), entry(&zed)], 0)
    );
}

#[test]
fn an_empty_folder_is_a_valid_result() {
    let env = Env::new();
    let parent = env.dir("parent/inner");
    assert_eq!(env.json(&parent), report(&[], 0));
}

#[test]
fn a_repository_with_worktrees_inside_and_outside_is_one_entry_with_the_main_root() {
    let env = Env::new();
    let parent = env.dir("parent");
    let main = env.repo("parent/main");
    // Sorts before the main root, so order cannot be what picks it.
    env.worktree(&main, "parent/aaa-inside");
    env.worktree(&main, "elsewhere/outside");
    assert_eq!(env.json(&parent), report(&[entry(&main)], 0));
}

#[test]
fn a_folder_with_only_a_linked_worktree_reports_that_worktree() {
    let env = Env::new();
    let main = env.repo("home-of-main/main");
    let wt = env.worktree(&main, "only-worktrees/wt");
    assert_eq!(
        env.json(&env.root.join("only-worktrees")),
        report(&[json!({"root": wt, "common": main.join(".git")})], 0)
    );
}

#[test]
fn several_linked_worktrees_of_a_missing_main_yield_the_first_by_path() {
    let env = Env::new();
    let main = env.repo("away/main");
    let b = env.worktree(&main, "only/b");
    let a = env.worktree(&main, "only/nested/a");
    let found = env.json(&env.root.join("only"));
    // "b" < "nested/a" byte for byte.
    assert_eq!(
        found,
        report(&[json!({"root": b, "common": main.join(".git")})], 0)
    );
    assert!(a.exists());
}

#[test]
fn hidden_node_modules_and_the_inside_of_a_repository_are_not_walked() {
    let env = Env::new();
    let parent = env.dir("parent");
    let app = env.repo("parent/app");
    // Repositories under node_modules, hidden folders and another repository.
    env.repo("parent/app/node_modules/x");
    env.repo("parent/app/.cache/y");
    env.repo("parent/app/vendor/inner");
    env.repo("parent/plain/node_modules/z");
    env.repo("parent/.hidden/h");
    assert_eq!(env.json(&parent), report(&[entry(&app)], 0));
}

#[test]
fn a_submodule_is_not_listed() {
    let env = Env::new();
    let lib = env.repo("src/lib");
    let app = env.repo("parent/app");
    let out = env
        .cmd("git", &app)
        .args(["-c", "protocol.file.allow=always", "submodule", "add", "-q"])
        .arg(&lib)
        .arg("sub")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The walk never enters the repository, so it never sees the submodule.
    assert_eq!(
        env.json(&env.root.join("parent")),
        report(&[entry(&app)], 0)
    );
    // Asked directly, a submodule checkout is not a repository to list, and it
    // is not a possibly missed one either, so it is not counted.
    assert_eq!(env.json(&app.join("sub")), report(&[], 0));
    // A submodule checkout found by the walk is left out the same way.
    let gitdir = app.join(".git/modules/sub");
    assert!(gitdir.is_dir());
    let loose = env.dir("loose/sub");
    fs::write(
        loose.join(".git"),
        format!("gitdir: {}\n", gitdir.display()),
    )
    .unwrap();
    assert_eq!(env.json(&env.root.join("loose")), report(&[], 0));
}

#[test]
fn symlinks_are_not_followed() {
    let env = Env::new();
    let parent = env.dir("parent");
    let real = env.repo("parent/real");
    let target = env.repo("elsewhere/target");
    symlink(&target, parent.join("link-to-repo")).unwrap();
    symlink(env.root.join("elsewhere"), parent.join("link-to-folder")).unwrap();
    // A symlinked .git entry is not a root either.
    let odd = env.dir("parent/odd");
    symlink(real.join(".git"), odd.join(".git")).unwrap();
    assert_eq!(env.json(&parent), report(&[entry(&real)], 1));
    // A symlink as DIR itself resolves to the canonical target.
    assert_eq!(
        env.json(&parent.join("link-to-repo")),
        report(&[entry(&target)], 0)
    );
}

#[test]
fn a_repository_or_worktree_root_returns_itself() {
    let env = Env::new();
    let main = env.repo("main");
    env.repo("main/vendor/inner");
    assert_eq!(env.json(&main), report(&[entry(&main)], 0));
    let wt = env.worktree(&main, "wt");
    assert_eq!(
        env.json(&wt),
        report(&[json!({"root": wt, "common": main.join(".git")})], 0)
    );
}

#[test]
fn something_that_is_not_a_directory_is_an_error() {
    let env = Env::new();
    let file = env.root.join("file");
    fs::write(&file, "x").unwrap();
    for target in [file, env.root.join("missing")] {
        let out = env.find(&target);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
}

#[test]
fn unparseable_git_entries_and_unreadable_folders_are_counted() {
    let env = Env::new();
    let parent = env.dir("parent");
    let good = env.repo("parent/good");
    fs::write(env.dir("parent/garbage").join(".git"), "not a pointer").unwrap();
    fs::write(
        env.dir("parent/dangling").join(".git"),
        "gitdir: ../nowhere\n",
    )
    .unwrap();
    fs::create_dir(env.dir("parent/headless").join(".git")).unwrap();
    // A directory named HEAD is not a HEAD file.
    fs::create_dir_all(env.dir("parent/headdir").join(".git/HEAD")).unwrap();
    let locked = env.dir("parent/locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let found = env.json(&parent);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(found, report(&[entry(&good)], 5));
}

#[test]
fn a_relative_git_pointer_resolves_against_its_directory() {
    let env = Env::new();
    let main = env.repo("away/main");
    let wt = env.worktree(&main, "only/wt");
    let gitdir = fs::read_to_string(wt.join(".git")).unwrap();
    let gitdir = Path::new(gitdir.trim().strip_prefix("gitdir: ").unwrap());
    let relative = gitdir.strip_prefix(&env.root).unwrap();
    fs::write(
        wt.join(".git"),
        format!("gitdir: ../../{}\n", relative.display()),
    )
    .unwrap();
    assert_eq!(
        env.json(&env.root.join("only")),
        report(&[json!({"root": wt, "common": main.join(".git")})], 0)
    );
}

#[test]
fn the_walk_stops_eight_levels_below_the_folder() {
    let env = Env::new();
    let parent = env.dir("parent");
    let deep = env.repo("parent/1/2/3/4/5/6/7/8");
    env.repo("parent/1/2/3/4/5/6/7/8/9");
    env.repo("parent/a/b/c/d/e/f/g/h/i");
    assert_eq!(env.json(&parent), report(&[entry(&deep)], 0));
}

#[test]
fn it_never_runs_git() {
    let mut env = Env::new();
    let parent = env.dir("parent");
    let main = env.repo("parent/main");
    env.worktree(&main, "parent/wt");
    // A `git` that records every call comes first on PATH.
    let shim = env.dir("shim");
    let marker = env.root.join("git-was-run");
    let script = shim.join("git");
    fs::write(
        &script,
        format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut path = shim.into_os_string();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    env.path = Some(PathBuf::from(path));
    // The shim is the `git` a child process finds, so it can see a run.
    env.cmd("git", &env.root).arg("status").output().unwrap();
    assert!(marker.exists(), "the shim is not first on PATH");
    fs::remove_file(&marker).unwrap();
    assert_eq!(env.json(&parent), report(&[entry(&main)], 0));
    assert!(!marker.exists(), "repo find ran git");
}

#[test]
fn the_command_writes_nothing() {
    let env = Env::new();
    let parent = env.dir("parent");
    env.repo("parent/main");
    let before = snapshot(&env.root);
    env.json(&parent);
    assert_eq!(snapshot(&env.root), before);
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    use std::os::unix::fs::MetadataExt;
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            }
            out.push((entry.path(), meta.ino(), meta.modified().unwrap()));
        }
    }
    out.sort();
    out
}

#[test]
fn a_commondir_that_is_a_fifo_or_too_big_is_skipped_without_waiting() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let env = Env::new();
    let parent = env.dir("parent");
    let good = env.repo("parent/good");
    for (name, fifo) in [("fifo", true), ("big", false)] {
        let gitdir = env.dir(&format!("meta/{name}"));
        let commondir = gitdir.join("commondir");
        if fifo {
            let c = CString::new(commondir.as_os_str().as_bytes()).unwrap();
            // SAFETY: `c` is a valid NUL-terminated path.
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
        } else {
            fs::write(&commondir, vec![b'a'; 128 * 1024]).unwrap();
        }
        fs::write(
            env.dir(&format!("parent/{name}")).join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
    }
    let start = std::time::Instant::now();
    assert_eq!(env.json(&parent), report(&[entry(&good)], 2));
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

/// Moves the administrative directory of the linked worktree at `wt` (of
/// `main`) to a new name and returns its new path.
fn move_admin_dir(main: &Path, wt: &Path, name: &str) -> PathBuf {
    let gitdir = fs::read_to_string(wt.join(".git")).unwrap();
    let old = PathBuf::from(gitdir.trim().strip_prefix("gitdir: ").unwrap());
    let new = main.join(".git/worktrees").join(name);
    fs::rename(&old, &new).unwrap();
    new
}

#[test]
fn a_gitdir_path_with_a_newline_is_followed_as_git_does() {
    let env = Env::new();
    let main = env.repo("away/main");
    let wt = env.worktree(&main, "only/wt");
    let admin = move_admin_dir(&main, &wt, "with\nnewline");
    assert!(admin.to_str().unwrap().contains('\n'));
    let expected = report(&[json!({"root": wt, "common": main.join(".git")})], 0);
    fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
    assert_eq!(env.json(&env.root.join("only")), expected);
    // Only trailing line ends are stripped, CRLF included; one inside stays.
    fs::write(wt.join(".git"), format!("gitdir: {}\r\n", admin.display())).unwrap();
    assert_eq!(env.json(&env.root.join("only")), expected);
    fs::write(wt.join(".git"), format!("gitdir: {}", admin.display())).unwrap();
    assert_eq!(env.json(&env.root.join("only")), expected);
}

#[test]
fn a_commondir_with_trailing_line_ends_is_followed() {
    let env = Env::new();
    let main = env.repo("away/main");
    let wt = env.worktree(&main, "only/wt");
    let gitdir = fs::read_to_string(wt.join(".git")).unwrap();
    let gitdir = PathBuf::from(gitdir.trim().strip_prefix("gitdir: ").unwrap());
    fs::write(gitdir.join("commondir"), "../..\r\n").unwrap();
    assert_eq!(
        env.json(&env.root.join("only")),
        report(&[json!({"root": wt, "common": main.join(".git")})], 0)
    );
}

#[test]
fn a_pointer_without_the_space_after_the_colon_is_unparseable() {
    let env = Env::new();
    let main = env.repo("away/main");
    let wt = env.worktree(&main, "only/wt");
    let gitdir = fs::read_to_string(wt.join(".git")).unwrap();
    let gitdir = gitdir.trim().strip_prefix("gitdir: ").unwrap();
    // The target is a real linked worktree directory, so only the prefix is wrong.
    fs::write(wt.join(".git"), format!("gitdir:{gitdir}\n")).unwrap();
    assert_eq!(env.json(&env.root.join("only")), report(&[], 1));
    fs::write(env.dir("only/x").join(".git"), "gitdir:/x\n").unwrap();
    assert_eq!(env.json(&env.root.join("only/x")), report(&[], 1));
}

#[test]
fn a_pointer_into_an_ordinary_directory_is_counted_not_taken_for_a_submodule() {
    let env = Env::new();
    let empty = env.dir("meta/empty");
    fs::write(
        env.dir("parent/odd").join(".git"),
        format!("gitdir: {}\n", empty.display()),
    )
    .unwrap();
    assert_eq!(env.json(&env.root.join("parent")), report(&[], 1));
}

#[test]
fn a_broken_worktree_pointer_cannot_hide_a_valid_sibling() {
    let env = Env::new();
    let main = env.repo("away/main");
    let good = env.worktree(&main, "parent/b-good");
    // An administrative directory with a commondir to the same repository but
    // no HEAD sorts first and must not stand for the repository.
    let admin = env.dir("meta/broken");
    fs::write(
        admin.join("commondir"),
        format!("{}\n", main.join(".git").display()),
    )
    .unwrap();
    fs::write(
        env.dir("parent/a-broken").join(".git"),
        format!("gitdir: {}\n", admin.display()),
    )
    .unwrap();
    assert_eq!(
        env.json(&env.root.join("parent")),
        report(&[json!({"root": good, "common": main.join(".git")})], 1)
    );
}

#[test]
fn a_pointer_ends_at_a_nul_as_in_git() {
    let env = Env::new();
    let main = env.repo("away/main");
    let wt = env.worktree(&main, "parent/wt");
    let pointer = fs::read(wt.join(".git")).unwrap();
    let mut with_nul = pointer.strip_suffix(b"\n").unwrap_or(&pointer).to_vec();
    with_nul.extend_from_slice(b"\0trailing junk\n");
    fs::write(wt.join(".git"), with_nul).unwrap();
    assert_eq!(
        env.json(&env.root.join("parent")),
        report(&[json!({"root": wt, "common": main.join(".git")})], 0)
    );
}

#[test]
fn a_copied_worktree_pointer_is_counted_and_the_real_checkout_listed() {
    let env = Env::new();
    let main = env.repo("away/main");
    let real = env.worktree(&main, "parent/b-real");
    // Git registered the administrative directory to b-real; a copy of its
    // pointer elsewhere does not stand for the repository.
    fs::copy(real.join(".git"), env.dir("parent/a-copy").join(".git")).unwrap();
    assert_eq!(
        env.json(&env.root.join("parent")),
        report(&[json!({"root": real, "common": main.join(".git")})], 1)
    );
}

#[test]
fn submodules_of_a_linked_worktree_or_a_separate_git_dir_are_not_counted() {
    let env = Env::new();
    let lib = env.repo("src/lib");
    let add = |superproject: &Path| {
        env.git(
            superproject,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                lib.to_str().unwrap(),
                "sub",
            ],
        )
    };
    // Git keeps a linked worktree's submodules in .git/worktrees/<wt>/modules.
    let main = env.repo("away/main");
    let linked = env.worktree(&main, "parent/linked");
    add(&linked);
    assert_eq!(env.json(&linked.join("sub")), report(&[], 0));
    // And a separate git dir's submodules in <git dir>/modules.
    let separate = env.dir("parent/separate");
    let metadata = env.root.join("metadata");
    env.git(
        &env.root,
        &[
            "init",
            "-q",
            "--separate-git-dir",
            metadata.to_str().unwrap(),
            separate.to_str().unwrap(),
        ],
    );
    add(&separate);
    assert_eq!(env.json(&separate.join("sub")), report(&[], 0));
}

#[test]
fn a_separate_git_dir_under_a_modules_folder_is_counted_not_dropped() {
    let env = Env::new();
    let work = env.dir("parent/project");
    let store = env.dir("data/modules").join("project.git");
    env.git(
        &env.root,
        &[
            "init",
            "-q",
            "--separate-git-dir",
            store.to_str().unwrap(),
            work.to_str().unwrap(),
        ],
    );
    assert_eq!(env.json(&env.root.join("parent")), report(&[], 1));
}

#[test]
fn a_newline_before_a_nul_stays_in_the_path_as_in_git() {
    let env = Env::new();
    let main = env.repo("away/main");
    let wt = env.worktree(&main, "parent/wt");
    let pointer = fs::read(wt.join(".git")).unwrap();
    let mut odd = pointer.strip_suffix(b"\n").unwrap_or(&pointer).to_vec();
    // Git trims line ends from the end of the file, then reads up to the NUL:
    // the path keeps the newline and no longer resolves.
    odd.extend_from_slice(b"\n\0junk");
    fs::write(wt.join(".git"), odd).unwrap();
    assert_eq!(env.json(&env.root.join("parent")), report(&[], 1));
}
