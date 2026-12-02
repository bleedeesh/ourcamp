//! The screen stays on while a stream is watched (ADR-0108). Watching is not input: without
//! this Windows takes the viewer for away and turns the monitor off mid-stream, as a video
//! player would not let it.

use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};

/// Keeps the display and the system awake for as long as it lives.
///
/// The request belongs to the thread that made it (and goes with it), so the guard is made
/// and dropped on the same long-lived thread: the viewer's render thread.
pub struct KeepDisplayOn(());

impl KeepDisplayOn {
    pub fn new() -> Self {
        // SAFETY: only sets this thread's execution state; no pointers involved.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED)
        };
        Self(())
    }
}

impl Drop for KeepDisplayOn {
    fn drop(&mut self) {
        // SAFETY: as above; `ES_CONTINUOUS` alone takes this thread's request back.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Power::EXECUTION_STATE;

    /// Sets the thread's state to `state` and returns what it was.
    fn swap(state: EXECUTION_STATE) -> EXECUTION_STATE {
        // SAFETY: as above.
        unsafe { SetThreadExecutionState(state) }
    }

    #[test]
    fn the_display_is_asked_for_while_the_guard_lives_and_released_after() {
        std::thread::spawn(|| {
            let awake = KeepDisplayOn::new();
            let held = swap(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
            assert!(held.contains(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED));
            drop(awake);
            let after = swap(ES_CONTINUOUS);
            assert!(!after.contains(ES_DISPLAY_REQUIRED));
            assert!(!after.contains(ES_SYSTEM_REQUIRED));
        })
        .join()
        .unwrap();
    }
}
