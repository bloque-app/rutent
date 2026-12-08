//! A stop asked by a signal (`CLEAN-STOP`, `T-013-11`).
//!
//! The platform holds a provider's releases at a start only after an unclean end: its record ends `Closed` when the
//! host is dropped, and a start on `Closed` holds nothing. A supervisor stops the core host with `TERM` (every deploy and
//! reboot), and an operator's terminal with `INT`; left to their default action, both end the process before the host
//! is dropped, so every start would look unclean and hold every provider until the operator confirms its releases.
//!
//! [`on_signals`] makes `TERM` and `INT` set a flag instead, and [`asked`] reads it: the serving loop
//! ([`crate::timer::serve`]) reads it before each call or tick, so it ends after the one in flight, and `main` returns,
//! dropping the host. A `KILL`, or a crash, is still an unclean end, held by design.

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether a stop was asked.
static ASKED: AtomicBool = AtomicBool::new(false);

/// The handler: it stores to an atomic and nothing else, which is all a signal handler may safely do.
extern "C" fn on_signal(_: libc::c_int) {
    ASKED.store(true, Ordering::SeqCst);
}

/// `TERM` and `INT` from now on ask a stop ([`asked`]) instead of ending the process.
///
/// # Errors
///
/// Where the operating system refuses a handler.
pub fn on_signals() -> std::io::Result<()> {
    let handler: extern "C" fn(libc::c_int) = on_signal;
    for signal in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: the action is zeroed, then given an empty mask and a handler that only stores to an atomic
        // (async-signal-safe); `SA_RESTART` lets an interrupted system call go on, as the loop reads the flag within
        // its listening period anyway.
        let installed = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            action.sa_flags = libc::SA_RESTART;
            libc::sigaction(signal, &action, std::ptr::null_mut())
        };
        if installed != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Whether `TERM` or `INT` asked a stop since [`on_signals`].
pub fn asked() -> bool {
    ASKED.load(Ordering::SeqCst)
}
