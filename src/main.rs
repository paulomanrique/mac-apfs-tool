//! Native, mount-free worktree creation and duplicate auditing.
#[cfg(target_os = "macos")]
mod apfs;
#[cfg(target_os = "macos")]
mod repo;
#[cfg(target_os = "macos")]
mod scan;
#[cfg(target_os = "macos")]
mod worktree;

const USAGE: &str = "Usage on macOS:
  mac-apfs-tool scan [--quiet] DIR
  mac-apfs-tool watch DIR
  mac-apfs-tool dedup --offline DIR
  mac-apfs-tool repo inspect|scan REPO
  mac-apfs-tool repo dedup --offline REPO SCOPE
  mac-apfs-tool hooks status|install|remove REPO
  mac-apfs-tool hook
  mac-apfs-tool worktree REPO NEW_PATH [REVISION] [-b NEW_BRANCH]

Repository commands return JSON. Use the scope from repo scan for offline dedup.
Hooks notify mac-apfs-tool of checkouts and merges without touching working files.
Scan reports progress on stderr unless --quiet is set.
Scan and watch are read-only. Watch checks once a minute.
Dedup replaces files. Only use it on a backed-up, inactive directory with all writers stopped.
Worktrees default to detached HEAD. Use -b to create a branch.";

fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        println!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    }
    #[cfg(target_os = "macos")]
    let result = match args[0].to_str() {
        Some("scan") if args.len() == 2 => scan::run(args[1].as_ref(), scan::Mode::Scan),
        Some("scan") if args.len() == 3 && args[1] == "--quiet" => {
            scan::run(args[2].as_ref(), scan::Mode::Quiet)
        }
        Some("watch") if args.len() == 2 => scan::run(args[1].as_ref(), scan::Mode::Watch),
        Some("dedup") if args.len() == 3 && args[1] == "--offline" => scan::dedup(args[2].as_ref()),
        Some("repo" | "hooks" | "hook") => repo::run(&args),
        Some("worktree") if args.len() >= 3 => worktree::run(&args[1..]),
        _ => Err(std::io::Error::other(USAGE)),
    };
    #[cfg(not(target_os = "macos"))]
    let result: std::io::Result<()> = Err(std::io::Error::other("APFS support requires macOS"));
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mac-apfs-tool: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
