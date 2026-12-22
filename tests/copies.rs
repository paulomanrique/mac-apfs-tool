#![cfg(target_os = "macos")]

use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_mac-apfs-tool");
const DATA: [u8; 8192] = [41; 8192];

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "mac-apfs-tool-copies-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let fixture = Self(path.canonicalize().unwrap());
        fixture.dir("home");
        fixture
    }

    fn dir(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn project(&self, name: &str, prefix: &str, count: usize) -> PathBuf {
        let path = self.dir(name);
        for i in 0..count {
            fs::write(path.join(format!("{prefix}{i}")), []).unwrap();
        }
        path
    }

    fn copy(&self, name: &str) -> PathBuf {
        let path = self.dir(name);
        file(&path.join("work"));
        file(&self.dir(&format!("{name}/.hg")).join("store"));
        file(&self.dir(&format!("{name}/nested/.SvN")).join("store"));
        path
    }

    fn command(&self, bin: &str) -> Command {
        let mut cmd = Command::new(bin);
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_")
                || name.to_string_lossy().starts_with("MAC_APFS_TOOL_")
            {
                cmd.env_remove(name);
            }
        }
        cmd.current_dir(&self.0)
            .env("HOME", self.0.join("home"))
            .env("XDG_CONFIG_HOME", self.0.join("home/.config"))
            .env("GIT_CONFIG_GLOBAL", self.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("MAC_APFS_TOOL_DATA_DIR", self.0.join("data"));
        cmd
    }

    fn copies(&self, args: &[&str], paths: &[&Path]) -> Output {
        self.command(BIN)
            .arg("copies")
            .args(args)
            .args(paths)
            .env("MAC_APFS_TOOL_PROGRESS", "1")
            .output()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn file(path: &Path) {
    fs::write(path, DATA).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o640)).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        .unwrap();
}

fn report(output: Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    serde_json::from_str(&stdout).unwrap()
}

fn refused(output: Output, reason: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(reason),
        "{output:?}"
    );
}

#[test]
fn find_groups_mercurial_copies_in_depth_then_byte_order() {
    let f = Fixture::new();
    let dir = f.dir("projects");
    let z = f.project("projects/z", "working-", 8);
    let b = f.project("projects/b", "working-", 8);
    let a = f.project("projects/a/deep", "working-", 8);
    for root in [&z, &b, &a] {
        fs::create_dir(root.join(".hg")).unwrap();
    }
    let g1 = f.project("projects/git-dir", "working-", 8);
    fs::create_dir(g1.join(".git")).unwrap();
    let g2 = f.project("projects/git-link", "working-", 8);
    symlink("missing", g2.join(".git")).unwrap();
    let g3 = f.project("projects/git-file", "working-", 8);
    fs::write(g3.join(".git"), b"anything").unwrap();
    f.project("projects/git-dir/hidden-copy", "working-", 8);
    assert_eq!(
        report(f.copies(&["find"], &[&dir])),
        json!({"groups": [{"roots": [b, z, a]}], "skipped": 0})
    );
    refused(
        f.copies(&["find"], &[&z.join("working-0")]),
        "Not a directory",
    );
}

#[test]
fn find_prunes_nested_groups_and_skips_excluded_directories() {
    let f = Fixture::new();
    let dir = f.0.join("home");
    let a = f.project("home/a", "root-", 8);
    let b = f.project("home/b", "root-", 8);
    for name in [
        "a/sub",
        "b/sub",
        "cache/nested",
        "node_modules/nested",
        "Library/nested",
        "package.FrAmEwOrK/nested",
        ".hidden/nested",
        "deep/2/3/4/5/6",
    ] {
        f.project(&format!("home/{name}"), "nested-", 8);
    }
    f.project("home/cache", "root-", 8);
    fs::write(dir.join("cache/CACHEDIR.TAG"), []).unwrap();
    symlink(f.project("outside", "root-", 8), dir.join("link")).unwrap();
    f.project("home/short-a", "short-", 7);
    f.project("home/short-b", "short-", 7);
    // This candidate would form a second group with the subfolders if they
    // survived the pruning pass.
    f.project("home/orphan", "nested-", 8);
    assert_eq!(
        report(f.copies(&["find"], &[&dir])),
        json!({"groups": [{"roots": [a, b]}], "skipped": 0})
    );
}

#[test]
fn find_requires_each_root_to_match_the_group_representative() {
    let f = Fixture::new();
    let mut roots = Vec::new();
    // Adjacent eight-entry windows share six names out of ten. The first
    // and third windows share four out of twelve and cannot group together.
    for (name, start) in [("a", 0), ("b", 2), ("c", 4), ("d", 7)] {
        let path = f.dir(name);
        for i in start..start + 8 {
            fs::write(path.join(format!("entry-{i}")), []).unwrap();
        }
        roots.push(path);
    }
    assert_eq!(
        report(f.copies(&["find"], &[&f.0])),
        json!({"groups": [{"roots": &roots[..2]}], "skipped": 0})
    );
}

#[test]
fn find_discounts_common_names_but_groups_four_large_copies() {
    let f = Fixture::new();
    let projects = f.dir("projects");
    let roots =
        ["a", "b", "c", "d"].map(|name| f.project(&format!("projects/{name}"), "entry-", 100));
    for (i, root) in roots.iter().enumerate().skip(1) {
        fs::remove_file(root.join(format!("entry-{i}"))).unwrap();
        fs::write(root.join(format!("extra-{i}")), []).unwrap();
    }
    let expected = json!({"groups": [{"roots": roots}], "skipped": 0});
    assert_eq!(report(f.copies(&["find"], &[&projects])), expected);

    let unrelated = f.dir("unrelated");
    for i in 0..40 {
        let path = f.project(
            &format!("unrelated/unrelated-{i}"),
            &format!("unique-{i}-"),
            2,
        );
        fs::create_dir(path.join("src")).unwrap();
        for j in 0..8 {
            fs::write(path.join(format!("template-{j}")), []).unwrap();
        }
        for name in [
            "README.md",
            "LICENSE",
            "Cargo.toml",
            "package.json",
            "Makefile",
            "docs",
            "tests",
            "examples",
        ] {
            fs::write(path.join(name), []).unwrap();
        }
    }
    assert_eq!(
        report(f.copies(&["find"], &[&unrelated])),
        json!({"groups": [], "skipped": 0})
    );
}

#[test]
fn find_keeps_nested_groups_when_their_parent_loses_its_only_match() {
    let f = Fixture::new();
    let a = f.project("outer/a", "outer-", 9);
    let b = f.project("outer/b", "outer-", 9);
    f.project("outer/a/copy", "middle-", 9);
    f.project("outer/z", "middle-", 9);
    let nested = f.project("outer/z/nested", "inner-", 9);
    let peer = f.project("outer/peer", "inner-", 9);
    assert_eq!(
        report(f.copies(&["find"], &[&f.0.join("outer")])),
        json!({"groups": [{"roots": [a, b]}, {"roots": [peer, nested]}], "skipped": 0})
    );
}

#[test]
fn bare_git_stores_and_their_contents_are_excluded() {
    let f = Fixture::new();
    let bare = f.project("bare", "entry-", 8);
    let ordinary = f.project("ordinary", "entry-", 8);
    for root in [&bare, &ordinary] {
        fs::write(root.join("HEAD"), b"ref: refs/heads/main").unwrap();
        fs::create_dir(root.join("objects")).unwrap();
    }
    fs::create_dir(bare.join("refs")).unwrap();
    // A regular file named refs does not make the other root a Git store.
    fs::write(ordinary.join("refs"), []).unwrap();
    let twin = f.project("twin", "entry-", 8);
    let nested = f.project("bare/objects/nested", "entry-", 8);
    assert_eq!(
        report(f.copies(&["find"], &[&f.0])),
        json!({"groups": [{"roots": [ordinary, twin]}], "skipped": 0})
    );
    f.project("bare/objects/other", "entry-", 8);
    assert_eq!(
        report(f.copies(&["find"], &[&bare.join("objects")])),
        json!({"groups": [], "skipped": 0})
    );
    for args in [&["scan"][..], &["dedup", "--offline", "wrong"][..]] {
        for root in [&bare, &nested] {
            refused(
                f.copies(args, &[&ordinary, root]),
                "version-control storage",
            );
        }
    }
}

#[test]
fn scan_and_dedup_refuse_overlapping_data_volume_aliases() {
    let f = Fixture::new();
    let root = f.dir("a");
    let nested = f.dir("a/nested");
    let alias =
        |path: &Path| Path::new("/System/Volumes/Data").join(path.strip_prefix("/").unwrap());
    assert_eq!(
        alias(&root).metadata().unwrap().ino(),
        root.metadata().unwrap().ino()
    );
    for args in [&["scan"][..], &["dedup", "--offline", "wrong"][..]] {
        for pair in [
            [root.as_path(), alias(&root).as_path()],
            [root.as_path(), alias(&nested).as_path()],
        ] {
            refused(f.copies(args, &pair), "cannot contain");
            refused(f.copies(args, &[pair[1], pair[0]]), "cannot contain");
        }
    }
}

#[test]
fn find_counts_unreadable_children_and_refuses_unreadable_start() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let f = Fixture::new();
    let blocked = f.dir("blocked");
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let child = f.copies(&["find"], &[&f.0]);
    let start = f.copies(&["find"], &[&blocked]);
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(report(child), json!({"groups": [], "skipped": 1}));
    assert_eq!(start.status.code(), Some(1));
    assert!(start.stdout.is_empty());
}

#[test]
fn deps_walks_worktrees_and_reports_only_eligible_outermost_directories() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let f = Fixture::new();
    let dir = f.0.join("home");
    let a = f.dir("home/z/node_modules");
    let b = f.dir("home/.worktrees/b/node_modules");
    let c = f.dir("home/one/2/3/4/5/6/7/node_modules");
    fs::create_dir(dir.join("z/.git")).unwrap();
    fs::write(dir.join(".worktrees/b/.git"), b"gitdir: elsewhere").unwrap();
    for root in [&a, &b, &c] {
        fs::create_dir_all(root.join("pkg/nested/node_modules/pkg")).unwrap();
    }
    for parent in [
        "z/.git",
        "z/.hg",
        "z/.SvN",
        ".Trash",
        "Library",
        "bundle.App",
        ".mac-apfs-tool-stage",
        "cached",
        "one/2/3/4/5/6/7/8",
    ] {
        f.dir(&format!("home/{parent}/node_modules/pkg"));
    }
    fs::write(dir.join("cached/CACHEDIR.TAG"), []).unwrap();
    fs::create_dir(dir.join("linked")).unwrap();
    symlink(&a, dir.join("linked/node_modules")).unwrap();
    let git_root = f.dir("home/rejected/node_modules");
    fs::create_dir(git_root.join("pkg")).unwrap();
    symlink("missing", git_root.join(".git")).unwrap();
    let pending = f.dir("home/pending/node_modules");
    fs::create_dir(pending.join("pkg")).unwrap();
    fs::create_dir(pending.join(".mac-apfs-tool-exchange")).unwrap();
    let non_utf8 = dir.join(OsStr::from_bytes(b"bad-\xff"));
    // APFS can reject invalid UTF-8 at creation time.
    let skipped = if fs::create_dir(&non_utf8).is_ok() {
        3
    } else {
        2
    };

    let result = report(f.copies(&["deps"], &[&dir]));
    assert_eq!(result["skipped"], skipped);
    assert_eq!(result["groups"].as_array().unwrap().len(), 1);
    let group = &result["groups"][0];
    assert_eq!(group["kind"], "node_modules");
    let roots = group["roots"].as_array().unwrap();
    assert_eq!(
        roots.iter().map(|root| &root["path"]).collect::<Vec<_>>(),
        vec![&json!(a), &json!(b), &json!(c)]
    );
    for start in [&a, &a.join("pkg"), &a.join("pkg/nested")] {
        assert_eq!(
            report(f.copies(&["deps"], &[start])),
            json!({"groups": [], "skipped": 0})
        );
    }
    report(f.copies(&["scan"], &[&a, &b, &c]));
}

#[test]
fn deps_groups_package_signatures_and_uses_directory_timestamps() {
    let f = Fixture::new();
    for (project, packages) in [
        ("a", &["shared", "pkg1", "@scope/pkg2"][..]),
        ("b", &["shared", "@scope/pkg2", "pkg3", "pkg4"][..]),
        ("c", &["pkg3", "pkg4"][..]),
        ("d", &["shared", "pkg5", "pkg6"][..]),
    ] {
        for package in packages {
            f.dir(&format!("{project}/node_modules/{package}"));
        }
        f.dir(&format!("{project}/node_modules/.cache"));
    }
    f.dir("empty/node_modules/.cache");
    f.dir("empty2/node_modules/.cache");
    for project in ["a", "b"] {
        let vendor = f.dir(&format!("{project}/vendor/nested/vendor"));
        fs::write(vendor.join("autoload.php"), []).unwrap();
        for package in ["composer", "bin/ignored", "org/package"] {
            fs::create_dir_all(vendor.join(package)).unwrap();
        }
        fs::write(vendor.join("org/plain-file"), []).unwrap();
    }
    let unrelated = f.dir("c/vendor");
    fs::write(unrelated.join("autoload.php"), []).unwrap();
    for package in ["composer", "bin/ignored", "org/different-package"] {
        fs::create_dir_all(unrelated.join(package)).unwrap();
    }
    fs::write(unrelated.join("org/plain-file"), []).unwrap();
    let changed = 2_000_000_000;
    for dir in [
        "a/node_modules/@scope/pkg2",
        "b/node_modules/@scope",
        "a/vendor/nested/vendor/org/package",
    ] {
        fs::File::open(f.0.join(dir))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(changed))
            .unwrap();
    }
    let result = report(f.copies(&["deps"], &[&f.0]));
    let groups = result["groups"].as_array().unwrap();
    assert_eq!(result["skipped"], 0);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["kind"], "node_modules");
    assert_eq!(groups[1]["kind"], "vendor");
    for (group, paths) in [
        (
            &groups[0],
            &["a/node_modules", "b/node_modules", "c/node_modules"][..],
        ),
        (
            &groups[1],
            &["a/vendor/nested/vendor", "b/vendor/nested/vendor"][..],
        ),
    ] {
        let roots = group["roots"].as_array().unwrap();
        assert_eq!(roots.len(), paths.len());
        for (root, path) in roots.iter().zip(paths) {
            assert_eq!(root["path"], json!(f.0.join(path)));
        }
        assert_eq!(roots[0]["changed"], changed);
    }
    assert_eq!(groups[0]["roots"][1]["changed"], changed);
    assert_eq!(
        report(f.copies(&["deps"], &[&f.0.join("a/vendor/nested/vendor/org")])),
        json!({"groups": [], "skipped": 0})
    );
}

#[test]
fn deps_counts_unreadable_directories_and_refuses_invalid_start() {
    let f = Fixture::new();
    let plain_file = f.0.join("plain-file");
    fs::write(&plain_file, []).unwrap();
    refused(f.copies(&["deps"], &[&plain_file]), "Not a directory");
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let blocked = f.dir("blocked");
    let scope = f.dir("project/node_modules/@blocked");
    for dir in [&blocked, &scope] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
    }
    let child = f.copies(&["deps"], &[&f.0]);
    let start = f.copies(&["deps"], &[&blocked]);
    for dir in [&blocked, &scope] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert_eq!(report(child), json!({"groups": [], "skipped": 2}));
    assert_eq!(start.status.code(), Some(1));
    assert!(start.stdout.is_empty());
}

#[test]
fn dedup_node_modules_preserves_executables_symlinks_and_pnpm_hard_links() {
    let f = Fixture::new();
    let store = f.dir("store").join("script");
    file(&store);
    let mut before = Vec::new();
    let mut modules = Vec::new();
    for project in ["a", "b"] {
        let bin = f.dir(&format!("{project}/node_modules/.bin"));
        let pkg = f.dir(&format!("{project}/node_modules/pkg"));
        let module = pkg.parent().unwrap().to_owned();
        let executable = pkg.join("cli");
        file(&executable);
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o751)).unwrap();
        symlink("../pkg/cli", bin.join("cli")).unwrap();
        fs::hard_link(&store, pkg.join("linked")).unwrap();
        before.push(executable.metadata().unwrap());
        modules.push(module);
    }
    let roots = [modules[0].as_path(), modules[1].as_path()];
    let scan = report(f.copies(&["scan"], &roots));
    let after = report(f.copies(
        &["dedup", "--offline", scan["scope"].as_str().unwrap()],
        &roots,
    ));
    assert_eq!(after["replaced"], 1);
    let store_inode = store.metadata().unwrap().ino();
    for (root, old) in roots.into_iter().zip(before) {
        let executable = root.join("pkg/cli").metadata().unwrap();
        assert_eq!(executable.mode(), old.mode());
        assert_eq!(executable.modified().unwrap(), old.modified().unwrap());
        assert_eq!(
            fs::read_link(root.join(".bin/cli")).unwrap(),
            Path::new("../pkg/cli")
        );
        let linked = root.join("pkg/linked").metadata().unwrap();
        assert_eq!(linked.ino(), store_inode);
        assert_eq!(linked.nlink(), 3);
        assert!(!root.join(".mac-apfs-tool-exchange").exists());
    }
}

#[test]
fn scan_and_dedup_keep_the_reference_and_vcs_stores_intact() {
    let f = Fixture::new();
    let a = f.copy("z-reference");
    // Copies of identical files within the reference must never be targets.
    file(&a.join("internal"));
    let b = f.copy("a-target");
    let roots = [a.as_path(), b.as_path()];
    let output = f.copies(&["scan"], &roots);
    let progress = String::from_utf8_lossy(&output.stderr);
    assert!(progress.contains("mac-apfs-tool-progress "));
    assert!(progress.contains("\"skipped\":4"));
    let before = report(output);
    assert_eq!(before["replaced"], 0);
    assert_eq!(before["omitted"], 0);
    assert_eq!(
        before["trees"],
        json!([
            {"path": a, "totals": {"size": 16384, "shared": 0, "potential": 0, "files": 2}},
            {"path": b, "totals": {"size": 8192, "shared": 0, "potential": 8192, "files": 1}}
        ])
    );
    let target = b.join("work");
    let old = target.metadata().unwrap();
    let untouched = [
        a.join("internal"),
        a.join("work"),
        a.join(".hg/store"),
        b.join(".hg/store"),
        b.join("nested/.SvN/store"),
    ]
    .map(|path| {
        let inode = path.metadata().unwrap().ino();
        (path, inode)
    });
    let scope = before["scope"].as_str().unwrap();
    assert_eq!(scope.len(), 64);
    let after = report(f.copies(&["dedup", "--offline", scope], &roots));
    assert_eq!(after["replaced"], 1);
    assert_eq!(after["trees"][1]["totals"]["shared"], 8192);
    let second_scan = report(f.copies(&["scan"], &roots));
    assert_eq!(second_scan["trees"], after["trees"]);
    assert_eq!(second_scan["trees"][1]["totals"]["potential"], 0);
    assert_eq!(second_scan["trees"][0]["totals"]["potential"], 0);

    let new = target.metadata().unwrap();
    assert_ne!(new.ino(), old.ino());
    assert_eq!(new.modified().unwrap(), old.modified().unwrap());
    assert_eq!(new.mode(), old.mode());
    assert_eq!(fs::read(target).unwrap(), DATA);
    for (path, inode) in untouched {
        assert_eq!(path.metadata().unwrap().ino(), inode);
    }
}

#[test]
fn dedup_refuses_wrong_scope_reordered_or_replaced_roots_and_pending_exchange() {
    let f = Fixture::new();
    let a = f.copy("a");
    let b = f.copy("b");
    let c = f.copy("c");
    let roots = [a.as_path(), b.as_path(), c.as_path()];
    let scan = report(f.copies(&["scan"], &roots));
    let scope = scan["scope"].as_str().unwrap();
    let inode = b.join("work").metadata().unwrap().ino();
    refused(
        f.copies(&["dedup", "--offline", "wrong"], &roots),
        "Run copies scan again",
    );
    refused(
        f.copies(&["dedup", "--offline", scope], &[&b, &a, &c]),
        "Run copies scan again",
    );
    let stage = f.dir("c/.mac-apfs-tool-exchange");
    refused(
        f.copies(&["dedup", "--offline", scope], &roots),
        "previous exchange",
    );
    assert!(stage.is_dir());
    assert!(!b.join(".mac-apfs-tool-exchange").exists());
    fs::remove_dir(stage).unwrap();
    fs::rename(&c, f.0.join("retired")).unwrap();
    f.copy("c");
    refused(
        f.copies(&["dedup", "--offline", scope], &roots),
        "Run copies scan again",
    );
    assert_eq!(b.join("work").metadata().unwrap().ino(), inode);
}

#[test]
fn scan_and_dedup_refuse_invalid_roots() {
    let f = Fixture::new();
    let a = f.dir("a");
    let nested = f.dir("a/nested");
    let store = f.dir("a/.hg/inside");
    let git = f.dir("git");
    symlink("missing", git.join(".git")).unwrap();
    let link = f.0.join("sym");
    symlink(&a, &link).unwrap();
    for args in [&["scan"][..], &["dedup", "--offline", "wrong"][..]] {
        refused(f.copies(args, &[&a]), "at least two");
        refused(f.copies(args, &[&a, &a]), "distinct");
        refused(f.copies(args, &[&nested, &a]), "cannot contain");
        refused(f.copies(args, &[&link, &git]), "canonical");
        refused(f.copies(args, &[Path::new("a"), &git]), "canonical");
        refused(f.copies(args, &[&a, &git]), "contains a .git");
        refused(f.copies(args, &[&a, &store]), "version-control storage");
    }
}

#[test]
fn git_repository_scans_still_include_mercurial_directories() {
    let f = Fixture::new();
    let repo = f.dir("repo");
    let output = f
        .command("git")
        .current_dir(&repo)
        .args(["init", "-q", "--template="])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    file(&f.dir("repo/.hg").join("store"));
    let output = f
        .command(BIN)
        .args(["repo", "scan"])
        .arg(&repo)
        .output()
        .unwrap();
    assert_eq!(
        report(output)["trees"][0]["totals"],
        json!({
            "size": 8192, "files": 1, "shared": 0, "potential": 0
        })
    );
}

fn clone(from: &Path, to: &Path) {
    let status = Command::new("/bin/cp")
        .args(["-c", "-p"])
        .args([from, to])
        .status()
        .unwrap();
    assert!(status.success());
}

fn quarantine(path: &Path) {
    let status = Command::new("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine", "0081;00000000;test;"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

fn totals(report: &Value, field: &str) -> Vec<u64> {
    let trees = report["trees"].as_array().unwrap();
    trees
        .iter()
        .map(|t| t["totals"][field].as_u64().unwrap())
        .collect()
}

fn scan_then_dedup(f: &Fixture, roots: &[&Path]) -> (Value, Value) {
    let before = report(f.copies(&["scan"], roots));
    let scope = before["scope"].as_str().unwrap();
    let after = report(f.copies(&["dedup", "--offline", scope], roots));
    (before, after)
}

#[test]
fn targets_that_share_only_with_each_other_move_to_the_reference_together() {
    let f = Fixture::new();
    let roots = ["a", "b", "c"].map(|name| f.dir(name));
    file(&roots[0].join("work"));
    file(&roots[1].join("work"));
    clone(&roots[1].join("work"), &roots[2].join("work"));
    let inode = roots[0].join("work").metadata().unwrap().ino();
    let paths = roots.each_ref().map(PathBuf::as_path);
    let (before, after) = scan_then_dedup(&f, &paths);
    // One extra copy exists on disk, so it counts once.
    assert_eq!(totals(&before, "potential"), [0, 8192, 0]);
    assert_eq!(totals(&before, "shared"), [0, 0, 8192]);
    assert_eq!(after["replaced"], 2);
    assert_eq!(totals(&after, "potential"), [0, 0, 0]);
    assert_eq!(totals(&after, "shared"), [0, 8192, 8192]);
    assert_eq!(roots[0].join("work").metadata().unwrap().ino(), inode);
}

#[test]
fn files_that_cannot_be_exchanged_neither_seed_nor_count() {
    let f = Fixture::new();
    let roots = ["a", "b", "c"].map(|name| f.dir(name));
    for root in &roots {
        file(&root.join("work"));
        file(&root.join("other"));
    }
    for name in ["work", "other"] {
        fs::write(roots[0].join(name), name.repeat(2048)).unwrap();
        fs::write(roots[1].join(name), name.repeat(2048)).unwrap();
        fs::write(roots[2].join(name), name.repeat(2048)).unwrap();
    }
    // An unusable reference: the copies still share with each other.
    quarantine(&roots[0].join("work"));
    // An unusable target: only the other one can share.
    quarantine(&roots[1].join("other"));
    let paths = roots.each_ref().map(PathBuf::as_path);
    let (before, after) = scan_then_dedup(&f, &paths);
    assert_eq!(totals(&before, "potential"), [0, 0, 8192 + 10240]);
    assert_eq!(after["replaced"], 2);
    assert_eq!(totals(&after, "potential"), [0, 0, 0]);
    assert_eq!(totals(&after, "shared"), [0, 0, 8192 + 10240]);
}

#[test]
fn many_copies_of_one_project_are_one_group() {
    for count in [9, 12, 33, 150] {
        let f = Fixture::new();
        for i in 0..count {
            let copy = f.project(&format!("tickets/copy{i:03}"), "part", 8);
            // Each copy has something of its own as well.
            fs::write(copy.join(format!("notes{i}")), []).unwrap();
        }
        let found = report(f.copies(&["find"], &[&f.0]));
        let groups = found["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 1, "{count} copies");
        assert_eq!(groups[0]["roots"].as_array().unwrap().len(), count);
    }
}

// Names that only some of the copies have do not split the group.
#[test]
fn many_copies_that_differ_a_little_are_one_group() {
    let half = |copy: &Path, i: usize| {
        if i.is_multiple_of(2) {
            fs::create_dir(copy.join("dist")).unwrap();
        }
    };
    let pairs = |copy: &Path, i: usize| fs::write(copy.join(format!("note{}", i / 2)), []).unwrap();
    let lacking = |copy: &Path, i: usize| {
        fs::remove_file(copy.join(format!("part{}", i % 12))).unwrap();
    };
    let several = |copy: &Path, i: usize| {
        for note in ["note", "plan"] {
            fs::write(copy.join(format!("{note}{}", i / 2)), []).unwrap();
        }
    };
    type Change = fn(&Path, usize);
    let changes: [Change; 4] = [half, pairs, lacking, several];
    for (case, (count, change)) in [33, 34, 40, 34].into_iter().zip(changes).enumerate() {
        let f = Fixture::new();
        for i in 0..count {
            change(&f.project(&format!("tickets/copy{i:03}"), "part", 12), i);
        }
        let found = report(f.copies(&["find"], &[&f.0]));
        let groups = found["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 1, "case {case}");
        assert_eq!(groups[0]["roots"].as_array().unwrap().len(), count);
    }
}
