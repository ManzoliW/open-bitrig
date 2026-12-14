//! Keeps `rigd`'s own stdin, stdout and stderr out of its children on
//! Windows (docs/decisions/008-android-emulator.md, "Long-lived children").
//!
//! Windows' `CreateProcess`, as Rust's std calls it, passes every
//! *inheritable* handle of the parent to the child, not only the child's own
//! stdio. `rigd` inherits its std handles as inheritable, so they leaked into
//! everything it started, and on from there: a Gradle build's daemon (which
//! idles for 3 hours) kept `rigd`'s stdout and stderr pipes open after `rigd`
//! exited, so a service wrapper, `rigd > rigd.log` or a test harness waited
//! for it or found the log file locked.
//!
//! Clearing `HANDLE_FLAG_INHERIT` on the three handles at startup stops
//! that. Children that should share `rigd`'s console still get it:
//! `Stdio::inherit` makes its own inheritable duplicate for each spawn.
//!
//! This is the workspace's one use of `unsafe` (see the `unsafe_code` lint
//! in Cargo.toml): two Win32 calls on handles the process already owns.

/// Clears the inherit flag on `rigd`'s std handles. Errors (for example no
/// console and no redirected handle, so a null handle) are ignored: there is
/// nothing to leak then.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn keep_out_of_children() {
    use windows_sys::Win32::Foundation::{
        HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle only reads the process's std handle table; it
        // returns null or INVALID_HANDLE_VALUE when there is none, which are
        // skipped. SetHandleInformation only changes the inherit flag of a
        // handle this process owns (it is not closed or replaced), so no
        // other code's use of the handle is affected.
        unsafe {
            let handle = GetStdHandle(which);
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                continue;
            }
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

/// Nothing to do: on Unix, std opens what it creates with close-on-exec,
/// and a process's own stdio is meant to be shared with its children.
#[cfg(not(windows))]
pub fn keep_out_of_children() {}
