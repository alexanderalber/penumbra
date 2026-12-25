//! The refresh of one display, as a pulse: the moments its next picture begins.
//!
//! An output window is meant to be paced by the display it is on. The swap chain alone does not
//! promise that. When Windows composes the window instead of handing its pictures straight to the
//! display, which another window in front of the editor is enough for, a buffer comes free at
//! the pace of the compositor, and with displays of different rates that may be the other
//! display's. So the output asks its own display.
//!
//! A thread of its own does the waiting: a display can go away in the middle of it, and whoever
//! waits for a pulse must get on without one ([`Vblank::wait`]). Only on Windows; elsewhere there
//! is no pulse.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use penumbra_core::lock;

/// How long to wait before a display that gave no pulse is looked for again.
const RETRY: Duration = Duration::from_millis(500);
/// Two pulses closer together than this are not a display's: the wait returned without one.
const TOO_SOON: Duration = Duration::from_millis(1);
/// So many of them in a row, and the display counts as giving none.
const MOST_TOO_SOON: u32 = 10;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// The last pulse; `None` while the display gives none.
    last: Mutex<Option<Instant>>,
    pulse: Condvar,
}

impl Shared {
    fn tell(&self, at: Option<Instant>) {
        *lock(&self.last) = at;
        self.pulse.notify_all();
    }
}

/// The pulse of one display. Its thread ends by itself after this is dropped.
pub struct Vblank {
    shared: Arc<Shared>,
    /// The last pulse handed out.
    seen: Option<Instant>,
    /// The pulse a wait ran out on: none is waited for until another one came.
    silent: Option<Instant>,
}

impl Vblank {
    /// Listens to the display with this system name (`\\.\DISPLAY2`). `None` where that is not
    /// possible. `prepare` runs first on the thread that waits, to raise its priority: it only
    /// sleeps and wakes, and whoever waits for a pulse is as late as it is.
    pub fn new(os_name: &str, prepare: fn()) -> Option<Self> {
        if !cfg!(windows) || os_name.is_empty() {
            return None;
        }
        let shared = Arc::new(Shared::default());
        let (theirs, name) = (Arc::clone(&shared), os_name.to_string());
        std::thread::Builder::new()
            .name(format!("vblank {os_name}"))
            .spawn(move || {
                prepare();
                listen(&theirs, &name);
            })
            .map_err(|e| log::warn!("{os_name}: no thread to wait for its refresh: {e}"))
            .ok()?;
        Some(Self::with(shared))
    }

    fn with(shared: Arc<Shared>) -> Self {
        Self { shared, seen: None, silent: None }
    }

    /// Waits for a pulse newer than the last one this returned, at most `timeout`; at once if
    /// one came meanwhile. `None` when the display gives none; after a wait in vain that is the
    /// answer without waiting, until a pulse comes again.
    pub fn wait(&mut self, timeout: Duration) -> Option<Instant> {
        let guard = lock(&self.shared.last);
        if guard.is_none() || (self.silent.is_some() && *guard == self.silent) {
            return None;
        }
        self.silent = None;
        let seen = self.seen;
        let (guard, _) = self
            .shared
            .pulse
            .wait_timeout_while(guard, timeout, |last| last.is_some() && *last == seen)
            .unwrap_or_else(PoisonError::into_inner);
        let last = *guard;
        if last.is_some() && last == seen {
            self.silent = last;
            return None;
        }
        self.seen = last;
        last
    }
}

impl Drop for Vblank {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// Looks for the display and tells its pulses until stopped. A display that cannot be found, or
/// whose wait fails, is looked for again: displays come back under the same name.
fn listen(shared: &Shared, name: &str) {
    let stopped = || shared.stop.load(Ordering::Relaxed);
    let mut told = false;
    while !stopped() {
        if let Some(display) = system::Display::find(name) {
            let mut last: Option<Instant> = None;
            let mut too_soon = 0;
            while !stopped() && display.wait() {
                let now = Instant::now();
                let soon = last.is_some_and(|l| now.saturating_duration_since(l) < TOO_SOON);
                last = Some(now);
                too_soon = if soon { too_soon + 1 } else { 0 };
                if too_soon >= MOST_TOO_SOON {
                    break;
                }
                if !soon {
                    shared.tell(last);
                }
            }
        }
        shared.tell(None);
        if !stopped() {
            if !told {
                log::info!("{name}: gives no refresh to wait for at the moment");
                told = true;
            }
            std::thread::sleep(RETRY);
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput};

    pub struct Display(IDXGIOutput);

    impl Display {
        pub fn find(name: &str) -> Option<Self> {
            // SAFETY: no arguments that could be invalid; the factory is counted by `windows`.
            let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
            // SAFETY: the calls take an index and answer with an error past the last one; the
            // description is returned by value.
            (0..).map_while(|a| unsafe { factory.EnumAdapters1(a) }.ok()).find_map(|adapter| {
                (0..).map_while(|o| unsafe { adapter.EnumOutputs(o) }.ok()).find_map(|output| {
                    let desc = unsafe { output.GetDesc() }.ok()?;
                    let wide: Vec<u16> = desc.DeviceName.iter().copied().take_while(|c| *c != 0).collect();
                    (String::from_utf16_lossy(&wide) == name).then_some(Self(output))
                })
            })
        }

        /// Blocks until the display's next vertical blank; `false` when it has none.
        pub fn wait(&self) -> bool {
            // SAFETY: the output is alive; the call takes nothing and only blocks.
            unsafe { self.0.WaitForVBlank() }.is_ok()
        }
    }
}

#[cfg(not(windows))]
mod system {
    pub struct Display;

    impl Display {
        pub fn find(_name: &str) -> Option<Self> {
            None
        }

        pub fn wait(&self) -> bool {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(20);

    #[test]
    fn a_pulse_is_handed_out_once() {
        let shared = Arc::new(Shared::default());
        let mut v = Vblank::with(Arc::clone(&shared));
        assert_eq!(v.wait(Duration::from_secs(60)), None, "no display, no wait");
        let first = Instant::now();
        shared.tell(Some(first));
        assert_eq!(v.wait(SHORT), Some(first));
        // The next one comes while it waits.
        let second = first + Duration::from_millis(16);
        let theirs = Arc::clone(&shared);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            theirs.tell(Some(second));
        });
        assert_eq!(v.wait(Duration::from_secs(60)), Some(second));
        t.join().unwrap();
    }

    #[test]
    fn a_silent_display_holds_nobody_up_twice() {
        let shared = Arc::new(Shared::default());
        let mut v = Vblank::with(Arc::clone(&shared));
        let first = Instant::now();
        shared.tell(Some(first));
        assert_eq!(v.wait(SHORT), Some(first));
        assert_eq!(v.wait(SHORT), None, "waited in vain");
        assert_eq!(v.wait(Duration::from_secs(60)), None, "without waiting");
        let later = first + Duration::from_secs(1);
        shared.tell(Some(later));
        assert_eq!(v.wait(SHORT), Some(later));
        // Gone while somebody waits.
        let theirs = Arc::clone(&shared);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            theirs.tell(None);
        });
        assert_eq!(v.wait(Duration::from_secs(60)), None);
        t.join().unwrap();
    }

    #[test]
    fn a_display_that_is_not_there_gives_none() {
        assert!(Vblank::new("", || ()).is_none());
        if let Some(mut v) = Vblank::new(r"\\.\DISPLAY987", || ()) {
            std::thread::sleep(SHORT);
            assert_eq!(v.wait(SHORT), None);
        }
    }
}
