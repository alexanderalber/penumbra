//! Presses as pulses that the nodes of a frame can count.
//!
//! A press comes at any time: from a device's thread, between two frames, twice within one. The
//! nodes that make channels of presses (`chan.osc_in`'s triggers, `chan.midi_in`'s notes,
//! `chan.button`, `chan.keyboard_in`, `chan.spacemouse_in`) turn each into one rise from 0 to 1,
//! so what is bound to the channel sees every press once:
//!
//! - A press comes up at the next frame and stays up for one frame, or while it is held.
//! - Two presses that arrive before the same frame, or one that arrives while the channel is up,
//!   come out one after the other, with a frame at 0 between them.
//! - A cook between two frames (a read over the control channel) gives what the frame before
//!   gave and takes nothing away ([`CookContext::frames_since_visit`]).
//! - Presses that still wait when the node is no longer read (locked, its scene not shown) are
//!   dropped. Those that come meanwhile show as one when it is read again. `chan.osc_in` keeps
//!   both, since every GO of a cue list counts.
//!
//! [`CookContext::frames_since_visit`]: penumbra_graph::CookContext::frames_since_visit

/// Presses waiting to come out, at most: a desk's double press is two.
pub(crate) const MAX_QUEUED: u32 = 8;

/// One button, key or address as a channel of 0 and 1.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Pulse {
    /// The press count when last looked at; `None` before the first look.
    seen: Option<u64>,
    /// Presses that did not come out yet.
    queued: u32,
    high: bool,
    waiting: bool,
}

impl Pulse {
    /// A pulse that takes every press after the first `presses`. A default one starts with the
    /// count it first sees, so presses from before its node existed do not come out.
    pub(crate) fn after(presses: u64) -> Self {
        Self { seen: Some(presses), ..Self::default() }
    }

    /// The channel at this cook: `presses` counts the presses so far, `held` says whether it is
    /// down now, and `visit` is the node's `frames_since_visit`.
    pub(crate) fn step(&mut self, presses: u64, held: bool, visit: Option<u64>) -> f64 {
        match self.seen {
            None => {
                self.seen = Some(presses);
                self.high = held;
            }
            Some(_) if visit == Some(0) => {}
            Some(seen) => {
                // A count that started over (the device was opened anew) goes on from there.
                let new = u32::try_from(presses.saturating_sub(seen)).unwrap_or(u32::MAX);
                // What was pressed while nothing read the node is over: it shows once, and no
                // burst comes out when the node is read again. Presses that waited since before
                // are older still.
                let new = if visit.is_some_and(|frames| frames > 1) {
                    self.queued = 0;
                    new.min(1)
                } else {
                    new
                };
                self.seen = Some(presses);
                self.queued = self.queued.saturating_add(new).min(MAX_QUEUED);
                if self.high && self.queued > 0 {
                    // Down first, or the next press would not be a rise.
                    self.high = false;
                } else if self.queued > 0 {
                    self.queued -= 1;
                    self.high = true;
                } else {
                    self.high = held;
                }
            }
        }
        self.waiting = self.seen != Some(presses) || self.queued > 0 || self.high != held;
        if self.high { 1.0 } else { 0.0 }
    }

    /// Whether the channel changes at the next frame without a new event: the node wakes itself.
    pub(crate) fn waiting(&self) -> bool {
        self.waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEXT: Option<u64> = Some(1);

    #[test]
    fn presses_come_out_one_after_the_other() {
        let mut p = Pulse::default();
        // Presses from before the first look do not come out.
        assert_eq!(p.step(4, false, None), 0.0);
        assert!(!p.waiting());
        // Two presses within one frame: 1, 0, 1, 0.
        let out: Vec<f64> = (0..5).map(|_| p.step(6, false, NEXT)).collect();
        assert_eq!(out, [1.0, 0.0, 1.0, 0.0, 0.0]);
        assert!(!p.waiting());
        // A press while the pulse is up comes out after it fell.
        assert_eq!([7, 8, 8, 8].map(|n| p.step(n, false, NEXT)), [1.0, 0.0, 1.0, 0.0]);
        // A burst is capped; a count that started over goes on from its new value.
        p.step(1000, false, NEXT);
        let rises = (0..40).filter(|_| p.step(1000, false, NEXT) == 1.0).count();
        assert_eq!(rises, MAX_QUEUED as usize - 1);
        assert_eq!([2, 3, 3].map(|n| p.step(n, false, NEXT)), [0.0, 1.0, 0.0]);
        // The first press of a control nobody knew.
        assert_eq!(Pulse::after(0).step(1, false, NEXT), 1.0);
    }

    #[test]
    fn a_held_press_stays_up_and_a_new_one_rises_again() {
        let mut p = Pulse::after(0);
        assert_eq!([(1, true), (1, true), (1, false)].map(|(n, h)| p.step(n, h, NEXT)), [1.0, 1.0, 0.0]);
        p.step(2, true, NEXT);
        // Let go and pressed again within one frame.
        assert_eq!([3, 3, 3].map(|n| p.step(n, true, NEXT)), [0.0, 1.0, 1.0]);
        assert!(!p.waiting());
    }

    #[test]
    fn cooks_within_a_frame_agree_and_take_nothing_away() {
        let mut p = Pulse::after(0);
        p.step(0, false, NEXT);
        assert_eq!([1, 2].map(|n| p.step(n, false, Some(0))), [0.0, 0.0]);
        assert!(p.waiting(), "the next frame has to cook");
        assert_eq!(p.step(2, false, NEXT), 1.0);
        assert_eq!([2, 2].map(|n| p.step(n, false, Some(0))), [1.0, 1.0]);
        assert_eq!([2, 2, 2].map(|n| p.step(n, false, NEXT)), [0.0, 1.0, 0.0]);
    }

    #[test]
    fn presses_while_nothing_read_the_node_come_out_once() {
        let mut p = Pulse::after(0);
        assert_eq!([Some(500), NEXT, NEXT].map(|v| p.step(5, false, v)), [1.0, 0.0, 0.0]);
        assert!(!p.waiting());
    }

    #[test]
    fn presses_that_waited_are_dropped_when_the_node_was_away() {
        let mut p = Pulse::after(0);
        assert_eq!([p.step(4, false, NEXT), p.step(4, false, NEXT)], [1.0, 0.0]);
        assert!(p.waiting(), "three wait");
        assert_eq!([Some(500), NEXT, NEXT].map(|v| p.step(4, false, v)), [0.0; 3]);
        assert!(!p.waiting());
        // One that came while the node was away still shows, and only that one.
        p.step(8, false, NEXT);
        assert_eq!([Some(500), NEXT, NEXT].map(|v| p.step(9, false, v)), [0.0, 1.0, 0.0]);
        assert!(!p.waiting());
    }
}
