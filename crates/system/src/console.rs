//! What happens when the console window is closed, or Ctrl+C or Ctrl+Break is pressed in it
//! (Windows). The system asks every program in the console, on a thread it makes for that. After
//! a close it ends the program when the answer returns or after about 5 seconds; after Ctrl+C it
//! ends it only when the program does not deal with the key. [`on_event`] is where a program does
//! that, and [`Interrupts`] says what a press of Ctrl+C means.
//!
//! One of the crate's `unsafe` modules: the call that registers the handler.
#![cfg_attr(windows, allow(unsafe_code))]

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use penumbra_core::Error;

/// What the console told the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Its window was closed (also a terminal's tab). The process ends when the function returns,
    /// and after about 5 seconds whether it did or not.
    Closed,
    /// Ctrl+C or Ctrl+Break. The system may ask one thing at a time, so the function returns soon.
    Interrupted,
}

type OnEvent = Box<dyn Fn(Event) -> bool + Send + Sync>;

static ON_EVENT: OnceLock<OnEvent> = OnceLock::new();

/// Runs `f` on a thread of the system's when the console window is closed and when Ctrl+C or
/// Ctrl+Break is pressed. `f` says whether it dealt with it; if not, the process ends at once, as
/// without this. Once per process. Does nothing outside Windows.
pub fn on_event(f: impl Fn(Event) -> bool + Send + Sync + 'static) -> Result<(), Error> {
    if ON_EVENT.set(Box::new(f)).is_err() {
        return Err(Error::new("the console's events are handled already"));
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
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT};
    let event = match event {
        CTRL_CLOSE_EVENT => Event::Closed,
        CTRL_C_EVENT | CTRL_BREAK_EVENT => Event::Interrupted,
        _ => return 0,
    };
    let Some(f) = ON_EVENT.get() else { return 0 };
    // A panic must not reach the system's frames.
    i32::from(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(event))).unwrap_or(false))
}

/// A press this soon after the one before is a held key or a nervous double press, and counts as
/// the same one.
pub const SAME_PRESS: Duration = Duration::from_secs(1);
/// How long the first Ctrl+C in a show waits for the second.
pub const CONFIRM: Duration = Duration::from_secs(10);

/// What to do about a press of Ctrl+C.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Part of the press before: nothing.
    Same,
    /// The show is on: say that a second one within [`CONFIRM`] ends it.
    Ask,
    /// End the program in good order.
    Close,
    /// Asked for while the program was closing already: end it at once.
    Kill,
}

/// The presses of Ctrl+C so far. The first one closes the program; in a show it takes a second,
/// because Ctrl+C in a console is also how text is copied. One more while the program closes ends
/// it at once.
#[derive(Debug, Default)]
pub struct Interrupts {
    last: Option<Instant>,
    asked: Option<Instant>,
    closing: bool,
}

impl Interrupts {
    pub fn press(&mut self, now: Instant, show: bool) -> Press {
        let last = self.last.replace(now);
        if last.is_some_and(|t| now.saturating_duration_since(t) < SAME_PRESS) {
            return Press::Same;
        }
        if self.closing {
            return Press::Kill;
        }
        if show && self.asked.is_none_or(|t| now.saturating_duration_since(t) > CONFIRM) {
            self.asked = Some(now);
            return Press::Ask;
        }
        self.closing = true;
        Press::Close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Presses at these milliseconds, in a show or not, and what they mean.
    fn presses(show: bool, at: &[u64]) -> Vec<Press> {
        let start = Instant::now();
        let mut i = Interrupts::default();
        at.iter().map(|ms| i.press(start + Duration::from_millis(*ms), show)).collect()
    }

    #[test]
    fn one_press_closes_and_one_more_ends_at_once() {
        use Press::*;
        assert_eq!(presses(false, &[0, 2000]), [Close, Kill]);
        // Held down: the key repeats after half a second, then about 30 times a second.
        assert_eq!(presses(false, &[0, 500, 533, 566, 1400]), [Close, Same, Same, Same, Same]);
    }

    #[test]
    fn a_show_goes_on_until_a_second_press_confirms() {
        use Press::*;
        assert_eq!(presses(true, &[0]), [Ask]);
        assert_eq!(presses(true, &[0, 3000, 6000]), [Ask, Close, Kill]);
        assert_eq!(presses(true, &[0, 200]), [Ask, Same], "copying twice does not end a show");
        let held: Vec<u64> = std::iter::once(0).chain((500..5000).step_by(33)).collect();
        assert!(presses(true, &held)[1..].iter().all(|p| *p == Same), "nor does a held key");
        assert_eq!(presses(true, &[0, 60_000]), [Ask, Ask], "too late: asked again");
    }

    #[cfg(windows)]
    const CHILD: &str = "PENUMBRA_TEST_CONSOLE_CHILD";

    /// In a child process with a console of its own (no window), since the event goes to every
    /// program of the console.
    #[cfg(windows)]
    #[test]
    fn a_key_the_program_deals_with_does_not_end_it() {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let test = "console::tests::interrupted_child";
        let run = |mode: &str| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([test, "--exact", "--ignored"])
                .env(CHILD, mode)
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .unwrap()
                .status
                .code()
        };
        assert_eq!(run("handled"), Some(0));
        // STATUS_CONTROL_C_EXIT, the system's own answer to Ctrl+C.
        assert_eq!(run("refused"), Some(0xC000_013A_u32 as i32));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "the child process of a_key_the_program_deals_with_does_not_end_it"]
    fn interrupted_child() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use windows_sys::Win32::System::Console::{
            CTRL_BREAK_EVENT, CTRL_C_EVENT, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
        };
        static RUNS: AtomicU32 = AtomicU32::new(0);
        let Ok(mode) = std::env::var(CHILD) else { return };
        on_event(move |e| {
            assert_eq!(e, Event::Interrupted);
            RUNS.fetch_add(1, Ordering::AcqRel);
            mode == "handled"
        })
        .unwrap();
        assert!(on_event(|_| true).is_err(), "once per process");
        // SAFETY: plain calls with constant arguments. The first undoes a parent's request to
        // ignore Ctrl+C, which children inherit.
        unsafe { SetConsoleCtrlHandler(None, 0) };
        for (n, key) in [CTRL_C_EVENT, CTRL_BREAK_EVENT].into_iter().enumerate() {
            // SAFETY: as above; 0 is the caller's own console.
            assert_ne!(unsafe { GenerateConsoleCtrlEvent(key, 0) }, 0);
            let deadline = Instant::now() + Duration::from_secs(20);
            while RUNS.load(Ordering::Acquire) as usize <= n {
                assert!(Instant::now() < deadline, "the key arrived");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        // Were a key not dealt with, the system would end the process about now.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(handler(windows_sys::Win32::System::Console::CTRL_LOGOFF_EVENT), 0);
    }
}
