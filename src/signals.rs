// A request to stop, noticed between two files instead of in the middle of an
// exchange.
use std::sync::atomic::{AtomicBool, Ordering};

static REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn request(_: libc::c_int) {
    REQUESTED.store(true, Ordering::Relaxed);
}

pub(crate) fn requested() -> bool {
    REQUESTED.load(Ordering::Relaxed)
}

const SIGNALS: [libc::c_int; 4] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT];

// Puts the previous handling back when dropped.
pub(crate) struct Caught(Vec<(libc::c_int, libc::sigaction)>);

impl Drop for Caught {
    fn drop(&mut self) {
        for (signal, previous) in &self.0 {
            // SAFETY: sigaction itself reported this action for this signal.
            unsafe { libc::sigaction(*signal, previous, std::ptr::null_mut()) };
        }
    }
}

// While the result lives the caller has to look at `requested`: the signals no
// longer end the process.
pub(crate) fn catch() -> std::io::Result<Caught> {
    let mut caught = Caught(Vec::new());
    for signal in SIGNALS {
        // SAFETY: zero is a valid starting state for sigaction. The handler
        // only performs a lock-free atomic store.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            let mut previous = std::mem::zeroed();
            action.sa_sigaction = request as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(signal, &action, &mut previous) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            caught.0.push((signal, previous));
        }
    }
    Ok(caught)
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;

    const CHILD: &str = "MAC_APFS_TEST_SIGNAL_CHILD";

    // In a process of its own: the handling belongs to the whole process.
    #[test]
    fn a_signal_ends_the_process_again_once_released() {
        if std::env::var_os(CHILD).is_some() {
            let caught = super::catch().unwrap();
            // SAFETY: raising a signal in this disposable process is harmless.
            unsafe { libc::raise(libc::SIGTERM) };
            assert!(super::requested());
            drop(caught);
            unsafe { libc::raise(libc::SIGTERM) };
            return;
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "signals::tests::a_signal_ends_the_process_again_once_released",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert_eq!(output.status.signal(), Some(libc::SIGTERM), "{output:?}");
    }
}
