//! What happens when the console window is closed (Windows): the system asks every program in the
//! console once, on a thread it makes for that, and ends the program when the answer returns or
//! after about 5 seconds. [`on_close`] is where a program puts what it has to finish by then.
//!
//! One of the crate's `unsafe` modules: the call that registers the handler.
#![cfg_attr(windows, allow(unsafe_code))]

use std::sync::OnceLock;

use penumbra_core::Error;

type OnClose = Box<dyn Fn() + Send + Sync>;

static ON_CLOSE: OnceLock<OnClose> = OnceLock::new();

/// Runs `f` when the console window is closed (also a terminal's tab), on a thread of the
/// system's; the process ends when `f` returns, and after about 5 seconds whether it did or not.
/// Once per process. Ctrl+C and Ctrl+Break end the process at once, as without this. Does
/// nothing outside Windows.
pub fn on_close(f: impl Fn() + Send + Sync + 'static) -> Result<(), Error> {
    if ON_CLOSE.set(Box::new(f)).is_err() {
        return Err(Error::new("the console's closing is handled already"));
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
        // SAFETY: `handler` is a function of this program with the signature the call wants, so it
        // stays valid as long as the process.
        if unsafe { SetConsoleCtrlHandler(Some(handler), 1) } == 0 {
            return Err(Error::new(format!(
                "cannot watch the console window: {}",
                std::io::Error::last_os_error()
            )));
        }
    }
    Ok(())
}

/// Called by Windows on its own thread; 1 when the event is dealt with.
#[cfg(windows)]
extern "system" fn handler(event: u32) -> i32 {
    use windows_sys::Win32::System::Console::CTRL_CLOSE_EVENT;
    if event != CTRL_CLOSE_EVENT {
        return 0;
    }
    let Some(f) = ON_CLOSE.get() else { return 0 };
    // A panic must not reach the system's frames.
    i32::from(std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_ok())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::System::Console::{CTRL_C_EVENT, CTRL_CLOSE_EVENT};

    #[test]
    fn only_closing_the_window_runs_the_function() {
        static RUNS: AtomicU32 = AtomicU32::new(0);
        on_close(|| {
            RUNS.fetch_add(1, Ordering::Relaxed);
        })
        .unwrap();
        assert!(on_close(|| {}).is_err(), "once per process");
        assert_eq!((handler(CTRL_C_EVENT), RUNS.load(Ordering::Relaxed)), (0, 0));
        assert_eq!((handler(CTRL_CLOSE_EVENT), RUNS.load(Ordering::Relaxed)), (1, 1));
    }
}
