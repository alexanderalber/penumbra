//! Whether an output window still covers its display.
//!
//! A fullscreen window is sized once, when it opens. If the projector then changes its mode
//! (another resolution after a signal change, or a new desktop scaling), Windows can leave the
//! window at its old size: a picture that covers a part of the wall, or one that is cut off.
//! [`Fit`] compares the two rectangles, and once a difference has stood still for [`SETTLED`]
//! asks for the window to be fitted, then for a new window. If that does not help either it lets
//! the difference be, until the display changes again.

use std::time::{Duration, Instant};

/// How long a difference has to stand still: a mode change takes a moment, and the system may
/// still resize the window itself.
const SETTLED: Duration = Duration::from_secs(1);
/// A difference up to this many pixels at an edge is rounding between displays of different
/// scaling.
const ROUNDING: u32 = 2;

/// Position and size in physical desktop pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub position: [i32; 2],
    pub size: [u32; 2],
}

impl Rect {
    fn covers(&self, other: &Rect) -> bool {
        let edges = |r: &Rect| {
            let [x, y] = r.position.map(i64::from);
            let [w, h] = r.size.map(i64::from);
            [x, y, x + w, y + h]
        };
        edges(self).iter().zip(edges(other)).all(|(a, b)| a.abs_diff(b) <= u64::from(ROUNDING))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Move and size the window to its display.
    Refit,
    /// Close the window and open a new one.
    Reopen,
}

/// One display's output. Outlives the window, so a new one that does not fit either is not
/// replaced for ever.
#[derive(Default)]
pub struct Fit {
    /// The window and display that differ, and since when.
    differ: Option<(Rect, Rect, Instant)>,
    asked: u32,
}

impl Fit {
    pub fn tick(&mut self, window: Rect, display: Rect, now: Instant) -> Option<Ask> {
        if window.covers(&display) {
            *self = Self::default();
            return None;
        }
        match self.differ {
            Some((w, d, since)) if (w, d) == (window, display) => {
                if now.saturating_duration_since(since) < SETTLED {
                    return None;
                }
            }
            before => {
                if before.is_none_or(|(_, d, _)| d != display) {
                    self.asked = 0;
                }
                self.differ = Some((window, display, now));
                return None;
            }
        }
        self.differ = Some((window, display, now));
        self.asked = self.asked.saturating_add(1);
        match self.asked {
            1 => Some(Ask::Refit),
            2 => Some(Ask::Reopen),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(250);

    fn rect(x: i32, w: u32, h: u32) -> Rect {
        Rect { position: [x, 0], size: [w, h] }
    }

    /// The asks of `ticks` ticks with nothing changing, and the tick they came in.
    fn asks(fit: &mut Fit, now: &mut Instant, window: Rect, display: Rect, ticks: u32) -> Vec<(u32, Ask)> {
        (0..ticks)
            .filter_map(|i| {
                *now += TICK;
                fit.tick(window, display, *now).map(|a| (i, a))
            })
            .collect()
    }

    #[test]
    fn a_window_left_at_the_old_size_is_fitted_then_replaced_then_left_alone() {
        let (mut fit, mut now) = (Fit::default(), Instant::now());
        let (old, new) = (rect(1920, 1920, 1080), rect(1920, 1280, 800));
        assert_eq!(asks(&mut fit, &mut now, old, old, 20), []);
        assert_eq!(asks(&mut fit, &mut now, old, new, 100), [(4, Ask::Refit), (8, Ask::Reopen)]);
        // The display changes again: from the start.
        assert_eq!(asks(&mut fit, &mut now, old, rect(1920, 1024, 768), 5), [(4, Ask::Refit)]);
        // Fitted.
        let small = rect(1920, 1024, 768);
        assert_eq!(asks(&mut fit, &mut now, small, small, 20), []);
        assert_eq!(asks(&mut fit, &mut now, small, new, 5), [(4, Ask::Refit)]);
    }

    #[test]
    fn a_window_that_only_moved_is_fitted_too() {
        let (mut fit, mut now) = (Fit::default(), Instant::now());
        let asks = asks(&mut fit, &mut now, rect(1000, 1920, 1080), rect(1920, 1920, 1080), 5);
        assert_eq!(asks, [(4, Ask::Refit)]);
    }

    #[test]
    fn a_window_that_is_still_settling_is_left_alone() {
        let (mut fit, mut now) = (Fit::default(), Instant::now());
        for w in 0..40 {
            assert_eq!(asks(&mut fit, &mut now, rect(0, 1000 + w * 10, 800), rect(0, 1920, 1080), 3), []);
        }
    }

    #[test]
    fn rounding_is_no_difference() {
        let (mut fit, mut now) = (Fit::default(), Instant::now());
        let window = Rect { position: [-1, 1], size: [1921, 1079] };
        assert_eq!(asks(&mut fit, &mut now, window, rect(0, 1920, 1080), 20), []);
    }
}
