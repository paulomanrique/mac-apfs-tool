//! Native, mount-free worktree creation and duplicate auditing.
#[cfg(target_os = "macos")]
mod apfs;
#[cfg(target_os = "macos")]
mod copies;
#[cfg(target_os = "macos")]
mod find;
#[cfg(target_os = "macos")]
mod global;
#[cfg(target_os = "macos")]
mod msg;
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
  mac-apfs-tool repo find DIR
  mac-apfs-tool repo dedup --offline REPO SCOPE
  mac-apfs-tool copies find DIR
  mac-apfs-tool copies deps DIR
  mac-apfs-tool copies scan ROOT ROOT...
  mac-apfs-tool copies dedup --offline SCOPE ROOT ROOT...
  mac-apfs-tool hooks status|install|remove REPO
  mac-apfs-tool hooks global status
  mac-apfs-tool hooks global install|remove --destination PATH --target PATH
  mac-apfs-tool hooks global repair
  mac-apfs-tool hooks exclude|include|track|untrack REPO
  mac-apfs-tool hooks discovered list|clear
  mac-apfs-tool hooks discovered drop COMMON_DIR [ROOT]
  mac-apfs-tool hook [ARGS]
  mac-apfs-tool worktree REPO NEW_PATH [REVISION] [-b NEW_BRANCH]

Repository, copies and hooks commands return JSON. Use the scope from the corresponding scan for offline dedup.
Hooks notify mac-apfs-tool of checkouts and merges without touching working files.
The global hook is opt-in. Install and remove take the destination and target from hooks global status.
Hook runs globally only with MAC_APFS_TOOL_HOOK=global, which Git's hook command sets.
Scan reports progress on stderr unless --quiet is set.
Repo find lists the repositories under DIR without running Git.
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
        // Global mode never prints and never fails, so it cannot disturb Git.
        Some("hook") if std::env::var_os("MAC_APFS_TOOL_HOOK").is_some_and(|v| v == "global") => {
            global::hook();
            Ok(())
        }
        Some("hooks")
            if args.get(1).and_then(|a| a.to_str()).is_some_and(|a| {
                matches!(
                    a,
                    "global" | "exclude" | "include" | "track" | "untrack" | "discovered"
                )
            }) =>
        {
            global::run(&args)
        }
        Some("copies") => copies::run(&args[1..]),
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
