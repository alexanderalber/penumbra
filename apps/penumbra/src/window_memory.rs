//! What penumbra's own windows (the editor, the viewer) are to look like when they come back.
//!
//! Windows and winit forget two things about a minimised window. Its inner size reads 0 x 0, and
//! when the scaling changes meanwhile (the display it was on is unplugged, and the one left has
//! another scaling), winit scales that and gives the window an inner size of 0 x 0 for good: it
//! comes back as a sliver of its frame. And it no longer reads as maximised, so an editor that is
//! brought back to another display would return smaller than it left.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

use winit::dpi::PhysicalSize;

/// How long a window must look the same before that counts as what the user wants. While displays
/// go away, the system moves and resizes windows, and the editor is asked to make way within a
/// quarter of a second.
const SETTLED: Duration = Duration::from_secs(1);

/// A window's last size, and the scaling it had then.
#[derive(Clone, Copy)]
struct Last {
    size: PhysicalSize<u32>,
    scale: f64,
    minimised: bool,
}

/// The last size of every window that had one, by window.
pub struct Sizes<K> {
    last: HashMap<K, Last>,
    /// The scaling now, of the windows whose scaling has changed.
    scales: HashMap<K, f64>,
}

impl<K> Default for Sizes<K> {
    fn default() -> Self {
        Self { last: HashMap::new(), scales: HashMap::new() }
    }
}

impl<K: Copy + Eq + Hash> Sizes<K> {
    /// The window's inner size changed; 0 x 0 when it was minimised. `scale` is the scaling of a
    /// window that has not said its own yet ([`Sizes::rescaled`]).
    pub fn resized(&mut self, window: K, size: PhysicalSize<u32>, scale: f64) {
        if size.width > 0 && size.height > 0 {
            let scale = self.scales.get(&window).copied().unwrap_or(scale);
            self.last.insert(window, Last { size, scale, minimised: false });
        } else if let Some(last) = self.last.get_mut(&window) {
            last.minimised = true;
        }
    }

    pub fn closed(&mut self, window: &K) {
        self.last.remove(window);
        self.scales.remove(window);
    }

    /// The window's scaling changes to `scale`: the size to give it if it is minimised, as large
    /// to the eye as it was. `None` leaves it to winit.
    pub fn rescaled(&mut self, window: K, scale: f64) -> Option<PhysicalSize<u32>> {
        self.scales.insert(window, scale);
        let last = self.last.get(&window).filter(|l| l.minimised && l.scale > 0.0)?;
        Some(last.size.to_logical::<f64>(last.scale).to_physical(scale))
    }
}

/// Whether the editor is maximised, or was before it was minimised or moved by the system.
#[derive(Default)]
pub struct Maximised {
    kept: Option<bool>,
    seen: Option<(bool, Instant)>,
}

impl Maximised {
    /// Takes note of the editor: whether it is maximised, `None` while it is minimised.
    pub fn look(&mut self, now: Instant, maximised: Option<bool>) {
        let Some(maximised) = maximised else {
            self.seen = None;
            return;
        };
        match self.seen {
            Some((m, since)) if m == maximised => {
                if now.saturating_duration_since(since) >= SETTLED {
                    self.kept = Some(maximised);
                }
            }
            _ => self.seen = Some((maximised, now)),
        }
    }

    pub fn wanted(&self) -> bool {
        self.kept.or(self.seen.map(|(m, _)| m)).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minimised_window_keeps_its_size_when_the_scaling_changes() {
        let size = PhysicalSize::<u32>::new;
        let mut s = Sizes::default();
        assert_eq!(s.rescaled(2, 1.0), None, "a window not seen yet");
        s.resized(1, size(1600, 800), 1.25);
        assert_eq!(s.rescaled(1, 1.0), None, "an open window is scaled by winit");
        s.resized(1, size(0, 0), 1.25);
        assert_eq!(s.rescaled(1, 1.25), Some(size(1600, 800)));
        s.resized(1, size(1000, 500), 1.0);
        s.resized(1, size(0, 0), 1.0);
        assert_eq!(s.rescaled(1, 1.0), Some(size(800, 400)), "smaller where things are smaller");
        assert_eq!(s.rescaled(1, 1.25), Some(size(1000, 500)), "and back as it was");
        s.closed(&1);
        assert_eq!(s.rescaled(1, 1.0), None);
    }

    #[test]
    fn an_editor_moved_by_the_system_is_still_wanted_maximised() {
        let mut m = Maximised::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert!(!m.wanted());
        m.look(at(0), Some(true));
        m.look(at(1000), Some(true));
        assert!(m.wanted());
        // Its display goes: a normal window for a moment, then minimised, then back.
        m.look(at(1100), Some(false));
        m.look(at(1350), Some(false));
        m.look(at(1600), None);
        m.look(at(9000), None);
        m.look(at(9100), Some(false));
        assert!(m.wanted());
        // The user makes it a normal window.
        m.look(at(10200), Some(false));
        assert!(!m.wanted());
    }
}
