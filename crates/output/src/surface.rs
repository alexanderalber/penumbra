//! When an output window's surface has to be configured (again), and when to stop trying.
//!
//! wgpu gives no picture of a surface it could not configure: a configure that fails can take
//! the working swap chain with it, and from then on every request for a texture is an error
//! until a configure works. So the presentation thread asks for textures only while the last
//! configure worked ([`Upkeep::next`]) and otherwise configures again, waiting longer each time.
//! If that does not help for [`GIVE_UP`], the thread ends with an error, and the manager opens a
//! new window with a new surface.

use std::time::{Duration, Instant};

/// How long configuring may go on failing before the window is given up for a new one.
pub const GIVE_UP: Duration = Duration::from_secs(5);

/// The longest wait between two configures while a surface has no picture.
pub const MAX_BACKOFF: Duration = Duration::from_millis(100);

/// The wait before configure number `retries + 1` of a streak: none for the first, then
/// doubling from 1 ms up to [`MAX_BACKOFF`].
fn backoff(retries: u32) -> Duration {
    match retries {
        0 => Duration::ZERO,
        n => Duration::from_millis(1u64 << (n - 1).min(16)).min(MAX_BACKOFF),
    }
}

/// What the presentation thread does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Ask for the next surface texture.
    Acquire,
    /// Configure the surface at this size after this wait.
    Configure { size: (u32, u32), wait: Duration },
    /// Minimised and without a working surface: look again after [`MAX_BACKOFF`].
    Sleep,
    /// Configuring keeps failing: end, for a new window.
    GiveUp,
}

/// Follows one surface through configures and requests for its texture.
pub struct Upkeep {
    /// The size of the last configure if it worked and the surface has not asked for another.
    configured: Option<(u32, u32)>,
    /// Configures in a row without a frame in between.
    retries: u32,
    /// Since when configures fail, or work without giving a usable surface.
    failing: Option<Instant>,
}

impl Upkeep {
    /// For a surface just configured at `size`.
    pub fn new(size: (u32, u32)) -> Self {
        Self { configured: Some(size), retries: 0, failing: None }
    }

    /// What to do for a window of `size` (zero while it is minimised).
    pub fn next(&mut self, size: (u32, u32), now: Instant) -> Next {
        let minimised = size.0 == 0 || size.1 == 0;
        match self.configured {
            Some(at) if at == size || minimised => return Next::Acquire,
            // Each configure waits for the GPU to idle: not for a window nobody sees, and it is
            // no reason to open another window either.
            None if minimised => {
                self.failing = None;
                return Next::Sleep;
            }
            _ => {}
        }
        if self.failing.is_some_and(|since| now.saturating_duration_since(since) >= GIVE_UP) {
            return Next::GiveUp;
        }
        Next::Configure { size, wait: backoff(self.retries) }
    }

    /// The configure at `size` worked, or did not. `true` for the first failure of a streak,
    /// the one worth a line in the log.
    pub fn configured(&mut self, size: (u32, u32), worked: bool, now: Instant) -> bool {
        self.retries = self.retries.saturating_add(1);
        self.configured = worked.then_some(size);
        let first = !worked && self.failing.is_none();
        if first {
            self.failing = Some(now);
        }
        first
    }

    /// A texture came. How many configures it took if more than one, the normal number after a
    /// resize or a change of the display's mode.
    pub fn frame(&mut self) -> Option<u32> {
        let retries = std::mem::take(&mut self.retries);
        self.failing = None;
        (retries > 1).then_some(retries)
    }

    /// The surface is outdated or lost: it needs a configure. If the cause persists (a display
    /// renegotiating its signal), that goes on with the longest wait in between for as long as
    /// the configures work: a new window would fare no better. `true` when it is worth a line in
    /// the log: once, when the first configure did not help.
    pub fn outdated(&mut self) -> bool {
        self.configured = None;
        self.failing = None;
        self.retries == 1
    }

    /// The surface counts as not configured although the last configure worked. `true` for the
    /// first time in a streak.
    pub fn invalid(&mut self, now: Instant) -> bool {
        self.configured = None;
        let first = self.failing.is_none();
        if first {
            self.failing = Some(now);
        }
        first
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: (u32, u32) = (1920, 1080);
    const SMALL: (u32, u32) = (1280, 720);

    fn working() -> (Upkeep, Instant) {
        let (mut s, now) = (Upkeep::new(HD), Instant::now());
        assert_eq!(s.next(HD, now), Next::Acquire);
        assert_eq!(s.frame(), None);
        (s, now)
    }

    #[test]
    fn backoff_starts_immediate_and_is_capped() {
        assert_eq!(backoff(0), Duration::ZERO);
        assert_eq!(backoff(1), Duration::from_millis(1));
        assert_eq!(backoff(2), Duration::from_millis(2));
        assert_eq!(backoff(7), Duration::from_millis(64));
        assert_eq!(backoff(8), MAX_BACKOFF);
        assert_eq!(backoff(u32::MAX), MAX_BACKOFF);
    }

    #[test]
    fn a_new_size_whose_configure_failed_is_tried_again() {
        let (mut s, now) = working();
        assert_eq!(s.next(SMALL, now), Next::Configure { size: SMALL, wait: Duration::ZERO });
        assert!(s.configured(SMALL, false, now), "the first failure is logged");
        assert_eq!(s.next(SMALL, now), Next::Configure { size: SMALL, wait: Duration::from_millis(1) });
        assert!(!s.configured(SMALL, false, now), "and only the first");
        assert_eq!(s.next(SMALL, now), Next::Configure { size: SMALL, wait: Duration::from_millis(2) });
        s.configured(SMALL, true, now);
        assert_eq!(s.next(SMALL, now), Next::Acquire);
        assert_eq!(s.frame(), Some(3));
        assert_eq!(s.next(SMALL, now), Next::Acquire);
    }

    #[test]
    fn a_surface_that_counts_as_not_configured_is_configured_again() {
        let (mut s, now) = working();
        assert!(s.invalid(now));
        assert_eq!(s.next(HD, now), Next::Configure { size: HD, wait: Duration::ZERO });
        s.configured(HD, true, now);
        assert_eq!(s.next(HD, now), Next::Acquire);
        assert!(!s.invalid(now), "logged once per streak");
        assert_eq!(s.next(HD, now), Next::Configure { size: HD, wait: Duration::from_millis(1) });
    }

    /// Runs `s` until it gives up, `step` standing for one configure that did not help.
    fn until_given_up(
        s: &mut Upkeep,
        start: Instant,
        step: impl Fn(&mut Upkeep, Instant),
    ) -> (Duration, u32) {
        let (mut now, mut tries) = (start, 0);
        while let Next::Configure { wait, .. } = s.next(HD, now) {
            now += wait;
            step(s, now);
            tries += 1;
            assert!(now - start < GIVE_UP * 3, "it never gives up");
        }
        assert_eq!(s.next(HD, now), Next::GiveUp);
        (now - start, tries)
    }

    #[test]
    fn a_surface_that_stays_broken_is_given_up_without_a_busy_loop() {
        let (mut s, now) = working();
        s.outdated();
        let (took, tries) = until_given_up(&mut s, now, |s, now| {
            s.configured(HD, false, now);
        });
        assert!(took >= GIVE_UP && took < GIVE_UP * 2, "{took:?}");
        assert!(tries < 100, "{tries}");

        // The same if the configures work and the surface is still not usable.
        let (mut s, now) = working();
        s.invalid(now);
        until_given_up(&mut s, now, |s, now| {
            s.configured(HD, true, now);
            assert_eq!(s.next(HD, now), Next::Acquire);
            s.invalid(now);
        });
    }

    #[test]
    fn an_outdated_surface_is_never_given_up_while_configures_work() {
        let (mut s, start) = working();
        let mut now = start;
        let mut lines = 0;
        for _ in 0..1000 {
            lines += u32::from(s.outdated());
            let Next::Configure { wait, .. } = s.next(HD, now) else { panic!("given up") };
            now += wait;
            s.configured(HD, true, now);
            assert_eq!(s.next(HD, now), Next::Acquire);
        }
        assert!(now - start > GIVE_UP * 10);
        assert_eq!(lines, 1);
        assert_eq!(s.frame(), Some(1000));
    }

    #[test]
    fn a_minimised_window_waits_and_is_configured_when_it_is_back() {
        let (mut s, now) = working();
        assert_eq!(s.next((0, 0), now), Next::Acquire, "a surface that works is left alone");
        s.outdated();
        assert_eq!(s.next((0, 0), now), Next::Sleep);
        s.invalid(now);
        let later = now + GIVE_UP * 100;
        assert_eq!(s.next((0, 0), later), Next::Sleep);
        assert!(matches!(s.next(HD, later), Next::Configure { size: HD, .. }), "no reason to give up");
    }
}
