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

// From here on the caller has to look at `requested`: the signals no longer end
// the process.
pub(crate) fn catch() -> bool {
    // SAFETY: zero is a valid starting state for sigaction. The handler only
    // performs a lock-free atomic store.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = request as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT]
            .into_iter()
            .all(|signal| libc::sigaction(signal, &action, std::ptr::null_mut()) == 0)
    }
}
