//! MIDI clock out: 24 clocks per beat, with start and stop, timed on a thread of its own.
//!
//! - **What it follows.** An `out.midi` hands in the tempo and the place in the bar once per frame
//!   ([`ClockOut::follow`]). A frame comes up to some milliseconds late, and a picture that takes
//!   long to draw leaves some out. So a frame only steers: between the readings the beat goes on
//!   at the tempo, and a difference in phase is made up for by running at most [`STEER`] faster or
//!   slower ([`Follower`]).
//! - **The tempo** it goes at is the one the source's beat really moves at ([`crate::pace`]), which a
//!   sound file at another speed does not say. While the beat crawls through a break, the clock
//!   goes on alone.
//! - **Start** goes out right before the clock on the first beat of a bar, and the clocks before
//!   it already tell the tempo. When the source moves its bar by whole beats (a seek, a tapped
//!   downbeat), stop and start go out on the first beat of the next bar and the clocks run on
//!   through it.
//! - **Late clocks.** A receiver counts clocks, so one that is not sent leaves it behind. After a
//!   stall (a driver that blocks, a machine that sleeps) the clocks go on at their distance from
//!   where they stopped, and the phase is caught up as any other difference. No two clocks follow
//!   each other at once.
//! - **Stop** goes out when the source stops ([`ClockOut::stop`]), the show stands still
//!   ([`crate::Hub::show_runs`]), readings stay away for [`LAPSE`] passes, the [`ClockOut`] is
//!   dropped or the hub shuts down.
//! - **One thread per output with a clock,** so a driver that blocks holds up no other. It sleeps
//!   between the clocks and waits without waking while there is nothing to follow. No lock that the
//!   cook takes is held while the driver has a byte.

use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use penumbra_core::lock;
use serde::Serialize;

use crate::clock::PER_BEAT;
use crate::hub::{Inner, Output};
use crate::pace::{Pace, Played};

/// Slowest and fastest tempo it sends, in beats per minute.
pub const BPM: [f64; 2] = [20.0, 400.0];
/// How much faster or slower than the tempo it runs at most to make up for a difference in phase.
const STEER: f64 = 0.1;
/// The least time between two clocks, in seconds: at the fastest tempo, steered faster. It holds at
/// any tempo, so whatever a source gives, no more clocks than that go out.
const LEAST: f64 = 60.0 / (400.0 * 24.0 * (1.0 + STEER));
/// Seconds in which a small difference in phase shrinks to about a third.
const SETTLE: f64 = 1.0;
/// Clocks the source's bar has to lie elsewhere before the receiver is started anew: a bar that is
/// off for one reading at its edge is none that moved.
const MOVED: i64 = 48;
/// Cook passes without a reading after which the clock stops: half a second at 60 fps. Counted in
/// passes, so a frame that takes seconds does not stop a drum machine.
const LAPSE: u32 = 30;
/// Without any pass for this long nothing cooks any more, and the clock stops as well.
const COAST: Duration = Duration::from_secs(10);
/// The longest sleep between looking for a new reading.
const NAP: Duration = Duration::from_millis(10);

const CLOCK: u8 = 0xF8;
const START: u8 = 0xFA;
pub(crate) const STOP: u8 = 0xFC;

/// The tempo and the place in the bar at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beat {
    pub bpm: f64,
    /// Beats since the first beat of the bar, with the fraction. `None` when the source has only a
    /// tempo: the clock then starts at once and keeps its own beat.
    pub at: Option<f64>,
    /// Beats in the bar; 1 when the source has no bars.
    pub per_bar: u32,
}

/// A clock as `midi.status` shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct SentClock {
    /// Start was sent, and no stop since.
    pub playing: bool,
    pub bpm: f64,
    /// Clocks sent.
    pub clocks: u64,
}

/// `b - a` in seconds, negative when `b` is the earlier one.
fn seconds(a: Instant, b: Instant) -> f64 {
    if b >= a {
        b.saturating_duration_since(a).as_secs_f64()
    } else {
        -a.saturating_duration_since(b).as_secs_f64()
    }
}

/// `beat` at the tempo it is really played at, and whether it crawls through a break.
fn played(pace: &mut Pace, now: Instant, beat: Beat) -> (Beat, bool) {
    let Some(at) = beat.at else { return (beat, false) };
    let Played { bpm, crawls } = pace.read(now, beat.bpm, at);
    (Beat { bpm, ..beat }, crawls)
}

/// When the clocks are due and which one carries a start. Pure: it is told the time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Follower {
    /// The beat was at `pos` at the time `at` and goes on at `rate` beats per second.
    at: Instant,
    pos: f64,
    rate: f64,
    /// The next clock, counted from a first beat of a bar as `pos` is.
    next: i64,
    per_bar: i64,
    /// The receiver was started on a first beat as counted here.
    started: bool,
    /// The clock from which on the source's bar lay elsewhere.
    moved: Option<i64>,
    /// The source's beat crawls through a break: no start until it says where it is.
    crawls: bool,
    /// When the last clock went out.
    fired: Option<Instant>,
}

impl Follower {
    pub(crate) fn new(now: Instant, beat: Beat) -> Self {
        let pos = beat.at.unwrap_or(0.0);
        Self {
            at: now,
            pos,
            rate: beat.bpm / 60.0,
            // `as`: within a bar. A clock that was due a moment ago still goes out: the source may
            // have begun on the first beat right now.
            next: (pos * f64::from(PER_BEAT) - 0.25).ceil() as i64,
            per_bar: i64::from(beat.per_bar.max(1)),
            started: false,
            moved: None,
            crawls: false,
            fired: None,
        }
    }

    fn pos(&self, now: Instant) -> f64 {
        self.pos + seconds(self.at, now) * self.rate
    }

    /// Takes in what the source said at `now`. While its beat `crawls`, only the tempo counts.
    pub(crate) fn read(&mut self, now: Instant, beat: Beat, crawls: bool) {
        let mut pos = self.pos(now);
        let mut rate = beat.bpm / 60.0;
        self.per_bar = i64::from(beat.per_bar.max(1));
        self.crawls = crawls;
        if crawls {
            self.moved = None;
        } else if let Some(at) = beat.at {
            let bar = self.per_bar as f64;
            let off = at - pos;
            let off = off - bar * (off / bar).round();
            let whole = off.round();
            rate *= 1.0 + ((off - whole) / (SETTLE * rate)).clamp(-STEER, STEER);
            if whole == 0.0 {
                self.moved = None;
            } else if !self.started || self.next - *self.moved.get_or_insert(self.next) >= MOVED {
                // Counted as the source counts from now on. The receiver learns it from the start
                // on the next first beat.
                pos += whole;
                // `as`: at most half a bar.
                self.next += whole as i64 * i64::from(PER_BEAT);
                self.started = false;
                self.moved = None;
            }
        }
        (self.at, self.pos, self.rate) = (now, pos, rate);
    }

    /// Seconds from `now` until the next clock goes out, negative when it is late.
    pub(crate) fn wait(&self, now: Instant) -> f64 {
        let least = self.fired.map_or(f64::NEG_INFINITY, |at| LEAST - seconds(at, now));
        self.due(now).max(least)
    }

    /// Seconds from `now` until the next clock's place in the beat.
    fn due(&self, now: Instant) -> f64 {
        (self.next as f64 / f64::from(PER_BEAT) - self.pos(now)) / self.rate
    }

    /// The next clock goes out at `now`; whether a start goes before it.
    pub(crate) fn fire(&mut self, now: Instant) -> bool {
        if -self.due(now) * self.rate * f64::from(PER_BEAT) > 0.5 {
            // Late by more than half a clock: the receiver is behind, and the next clock follows
            // at the usual distance.
            (self.at, self.pos) = (now, self.next as f64 / f64::from(PER_BEAT));
        }
        self.fired = Some(now);
        let first = self.next.rem_euclid(self.per_bar * i64::from(PER_BEAT)) == 0;
        self.next += 1;
        let start = first && !self.started && !self.crawls;
        self.started |= start;
        start
    }
}

#[derive(Default)]
struct State {
    /// The last reading, when it was taken and whether its beat crawls; `None` while there is
    /// nothing to follow.
    reading: Option<(Instant, Beat, bool)>,
    pace: Pace,
    /// The last place in the bar handed in, also after a stop.
    last: Option<f64>,
    /// Passes since the last reading.
    passes: u32,
    quit: bool,
    /// The thread panicked.
    lost: bool,
}

/// What a [`ClockOut`] and its thread share.
pub(crate) struct Clocked {
    output: String,
    state: Mutex<State>,
    changed: Condvar,
}

impl Clocked {
    pub(crate) fn new(output: &str) -> Self {
        Self { output: output.to_string(), state: Mutex::default(), changed: Condvar::new() }
    }

    /// Ends the thread, which sends the stop first.
    pub(crate) fn quit(&self) {
        lock(&self.state).quit = true;
        self.changed.notify_all();
    }

    /// The thread panicked.
    pub(crate) fn lose(&self) {
        lock(&self.state).lost = true;
        self.quit();
    }

    pub(crate) fn quitting(&self) -> bool {
        lock(&self.state).quit
    }

    /// A cook pass is over. Without a show that `runs`, nothing is followed.
    pub(crate) fn pass(&self, runs: bool) {
        let mut st = lock(&self.state);
        st.passes = st.passes.saturating_add(1);
        if !runs || st.passes > LAPSE {
            st.reading = None;
        }
    }
}

/// The MIDI clock of one output, made by [`crate::Hub::clock_to`]. Dropping it stops the clock.
pub struct ClockOut {
    pub(crate) shared: Arc<Clocked>,
    pub(crate) hub: Weak<Inner>,
}

impl ClockOut {
    /// The output it was made for.
    pub fn output(&self) -> &str {
        &self.shared.output
    }

    /// Its thread broke off: it stays silent, and [`crate::Hub::clock_to`] makes another.
    pub fn lost(&self) -> bool {
        lock(&self.shared.state).lost
    }

    /// Goes along with `beat`, which is what the source says now. Gives the tempo at which its
    /// beat really moves. One outside [`BPM`], a place that is no number and one that stands still
    /// count as no reading.
    pub fn follow(&self, beat: Beat) -> f64 {
        let sane = beat.bpm.is_finite() && beat.bpm > 0.0 && beat.at.is_none_or(f64::is_finite);
        if !sane || !self.hub.upgrade().is_some_and(|h| h.runs()) {
            return beat.bpm;
        }
        let beat = Beat { at: beat.at.map(|at| at.rem_euclid(f64::from(beat.per_bar.max(1)))), ..beat };
        let mut st = lock(&self.shared.state);
        let stands = beat.at.is_some() && beat.at == st.last;
        st.last = beat.at;
        if stands {
            return st.pace.tempo(beat.bpm);
        }
        let now = Instant::now();
        let (beat, crawls) = played(&mut st.pace, now, beat);
        if !(BPM[0]..=BPM[1]).contains(&beat.bpm) {
            return beat.bpm;
        }
        st.passes = 0;
        let idle = st.reading.replace((now, beat, crawls)).is_none();
        drop(st);
        if idle {
            self.shared.changed.notify_all();
        }
        beat.bpm
    }

    /// The source stopped: the stop goes out now. [`ClockOut::follow`] starts again.
    pub fn stop(&self) {
        lock(&self.shared.state).reading = None;
    }
}

impl Drop for ClockOut {
    fn drop(&mut self) {
        self.shared.quit();
    }
}

/// The thread's side: what it holds of the output and what the receiver was told.
#[derive(Default)]
struct Player {
    follower: Option<Follower>,
    /// The moment of the reading taken in last.
    read: Option<Instant>,
    sink: Option<Arc<Output>>,
    sent: SentClock,
}

impl Player {
    /// Stops the receiver if it plays, and lets go of the output. A stop that cannot be sent goes
    /// out when the output is opened again.
    fn halt(&mut self, inner: &Inner, output: &str) {
        (self.follower, self.read) = (None, None);
        self.sent.playing = false;
        // Also to a device that is about to close.
        let sink = self.sink.take();
        if inner.started(output)
            && let Some(sink) = sink.or_else(|| inner.sink(output))
        {
            match sink.send_first(&[STOP]) {
                Ok(()) => inner.note_start(output, false),
                Err(e) => sink.fail(e),
            }
        }
        inner.clock_status(output, 0, self.sent);
    }

    /// The output as it is open now. One that was opened anew forgot that it plays.
    fn renew(&mut self, inner: &Inner, output: &str) -> Option<Arc<Output>> {
        let now = inner.sink(output);
        let same = match (&self.sink, &now) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            if self.sink.is_some() {
                self.halt(inner, output);
            }
            self.sink = now;
        }
        self.sink.clone()
    }

    /// Sends the clock that is due, with the start or stop that goes with it. `false` when it could
    /// not: try again a little later.
    fn clock(&mut self, inner: &Inner, output: &str) -> bool {
        let Some(sink) = self.renew(inner, output) else { return false };
        let Some(f) = &mut self.follower else { return false };
        let mut messages = Vec::with_capacity(3);
        if f.fire(Instant::now()) {
            if inner.started(output) {
                messages.push(STOP);
            }
            messages.push(START);
        }
        messages.push(CLOCK);
        let mut count = 0;
        for m in messages {
            if m == START {
                inner.note_start(output, true);
            }
            if let Err(e) = sink.send_first(&[m]) {
                // The next poll opens it anew and sends a stop, and the start comes with the bar
                // after that.
                sink.fail(e);
                self.sink = None;
                self.sent.playing = false;
                self.follower = None;
                break;
            }
            count += 1;
            match m {
                START => self.sent.playing = true,
                STOP => {
                    self.sent.playing = false;
                    inner.note_start(output, false);
                }
                _ => self.sent.clocks += 1,
            }
        }
        inner.clock_status(output, count, self.sent);
        self.sink.is_some()
    }
}

/// The thread of one clock.
pub(crate) fn run(hub: &Weak<Inner>, shared: &Clocked) {
    if !penumbra_system::process::raise_thread_priority() {
        log::debug!("the MIDI clock runs at normal priority");
    }
    let output = shared.output.as_str();
    let mut player = Player::default();
    while let Some(inner) = hub.upgrade() {
        let (quit, reading) = {
            let st = lock(&shared.state);
            (st.quit, st.reading.filter(|(at, ..)| at.elapsed() < COAST))
        };
        let Some((at, beat, crawls)) = reading.filter(|_| !quit) else {
            player.halt(&inner, output);
            if quit {
                break;
            }
            drop(inner);
            let mut st = lock(&shared.state);
            // One too old to follow is taken away, so the wait lasts until there is a new one.
            if st.reading.is_some_and(|(at, ..)| at.elapsed() >= COAST) {
                st.reading = None;
            }
            drop(
                shared
                    .changed
                    .wait_while(st, |st| !st.quit && st.reading.is_none())
                    .unwrap_or_else(PoisonError::into_inner),
            );
            continue;
        };
        if player.read != Some(at) {
            player.read = Some(at);
            player.sent.bpm = beat.bpm;
            match &mut player.follower {
                Some(f) => f.read(at, beat, crawls),
                None => player.follower = Some(Follower::new(at, beat)),
            }
        }
        let wait = player.follower.as_ref().map_or(NAP.as_secs_f64(), |f| f.wait(Instant::now()));
        if wait <= 0.0 && player.clock(&inner, output) {
            continue;
        }
        drop(inner);
        let nap = if wait > 0.0 { wait.min(NAP.as_secs_f64()) } else { NAP.as_secs_f64() };
        std::thread::sleep(Duration::from_secs_f64(nap));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Hub;
    use penumbra_osc::Hub as OscHub;

    /// A source and a clock that follows it, in made-up time.
    struct Run {
        start: Instant,
        /// The time now, in seconds.
        t: f64,
        pace: Pace,
        follower: Option<Follower>,
        /// When each clock went out, and whether a start went before it.
        sent: Vec<(f64, bool)>,
    }

    impl Run {
        fn new() -> Self {
            Self { start: Instant::now(), t: 0.0, pace: Pace::default(), follower: None, sent: Vec::new() }
        }

        fn at(&self, t: f64) -> Instant {
            self.start + Duration::from_secs_f64(t)
        }

        /// Goes on for `time` seconds at 60 frames per second. Each frame is up to 4 ms late, and
        /// `beat` says what the source gives at a time.
        fn go(&mut self, time: f64, beat: impl Fn(f64) -> Beat) {
            let end = self.t + time;
            while self.t < end {
                let frame = (self.t * 60.0 + 1e-6).floor() as u64 + 1;
                let next = frame as f64 / 60.0;
                let late = (frame * 7919 % 41) as f64 / 41.0 * 0.004;
                if (50..53).contains(&(frame % 97)) {
                    // A picture that took long: no reading for 50 ms.
                    self.clocks_until(next);
                    self.t = next;
                    continue;
                }
                let (at, now) = (self.at(self.t), beat(self.t));
                let read = self.start + Duration::from_secs_f64(self.t + late);
                let (now, crawls) = played(&mut self.pace, read, now);
                match &mut self.follower {
                    Some(f) => f.read(read, now, crawls),
                    None => self.follower = Some(Follower::new(at, now)),
                }
                self.clocks_until(next + late);
                self.t = next;
            }
        }

        /// Sends the clocks due before `t`.
        fn clocks_until(&mut self, t: f64) {
            let until = self.at(t);
            while let Some(wait) = self.follower.map(|f| f.wait(until)).filter(|w| *w < 0.0) {
                let due = t + wait;
                let due = due.max(self.sent.last().map_or(0.0, |s| s.0));
                let now = self.at(due);
                let start = self.follower.as_mut().unwrap().fire(now);
                self.sent.push((due, start));
            }
        }

        fn gaps(&self, from: f64) -> Vec<f64> {
            let on: Vec<f64> = self.sent.iter().map(|s| s.0).filter(|t| *t >= from).collect();
            on.windows(2).map(|w| w[1] - w[0]).collect()
        }

        fn starts(&self) -> Vec<f64> {
            self.sent.iter().filter(|s| s.1).map(|s| s.0).collect()
        }

        /// How far the clock is from `beats` at its end, counted from its last start, in beats.
        fn off(&self, beats: f64) -> f64 {
            let from = self.sent.iter().rposition(|s| s.1).unwrap();
            let clocks = (self.sent.len() - from - 1) as f64;
            clocks / 24.0 - beats
        }
    }

    fn four(bpm: f64, beats: f64) -> Beat {
        Beat { bpm, at: Some(beats.rem_euclid(4.0)), per_bar: 4 }
    }

    #[test]
    fn clocks_are_even_and_the_start_is_on_the_one() {
        for bpm in [20.0, 60.0, 128.0, 174.0, 400.0] {
            let mut r = Run::new();
            let beats = |t: f64| t * bpm / 60.0 + 1.3;
            r.go(60.0, |t| four(bpm, beats(t)));
            let one = 2.7 * 60.0 / bpm;
            let starts = r.starts();
            assert_eq!(starts.len(), 1, "{bpm}");
            assert!((starts[0] - one).abs() < 0.006, "{bpm}: {starts:?} for {one}");
            // The clocks before it tell the tempo.
            assert!(r.sent[0].0 < 0.01 + 60.0 / bpm / 24.0, "{bpm}");
            let want = 60.0 / bpm / 24.0;
            // The first one may be a little late.
            for g in r.gaps(r.sent[1].0) {
                assert!((g - want).abs() < 0.0015, "{bpm}: a gap of {g} for {want}");
            }
            assert!(r.off(beats(r.t) - 4.0).abs() < 0.06, "{bpm}: {}", r.off(beats(r.t) - 4.0));
        }
    }

    #[test]
    fn it_glides_to_a_moved_beat_and_another_tempo() {
        for (jump, to) in [(0.45, 120.0), (-0.45, 120.0), (0.2, 90.0), (0.0, 180.0)] {
            let mut r = Run::new();
            r.go(10.0, |t| four(120.0, t * 2.0));
            let at = 20.0 + jump;
            r.go(20.0, |t| four(to, at + (t - 10.0) * to / 60.0));
            let want = 60.0 / to / 24.0;
            for g in r.gaps(10.05) {
                assert!(g > want / 1.12 && g < want * 1.13, "{jump} {to}: {g} for {want}");
            }
            assert_eq!(r.starts().len(), 1, "{jump} {to}: the bar did not move");
            assert!(r.off(at + 20.0 * to / 60.0).abs() < 0.06, "{jump} {to}");
        }
    }

    #[test]
    fn a_moved_bar_starts_the_receiver_anew_on_the_next_one() {
        let mut r = Run::new();
        r.go(10.0, |t| four(120.0, t * 2.0));
        // Two beats on, as after a tap on the first beat: beat 21 is the first of a bar now.
        r.go(20.0, |t| four(120.0, t * 2.0 + 3.0));
        let starts = r.starts();
        assert_eq!(starts.len(), 2, "{starts:?}");
        // Two beats to be sure, and then the next first beat.
        assert!((starts[1] - 12.5).abs() < 0.006, "{starts:?}");
        for g in r.gaps(0.0) {
            assert!((g - 1.0 / 48.0).abs() < 0.0015, "the clocks go on through it: {g}");
        }
        // A bar that is off for a moment is not one that moved.
        let mut r = Run::new();
        for _ in 0..10 {
            r.go(1.0, |t| four(120.0, t * 2.0));
            r.go(0.1, |t| four(120.0, t * 2.0 + 1.0));
        }
        assert_eq!(r.starts().len(), 1);
    }

    #[test]
    fn no_source_makes_a_flood() {
        // Another place in every frame, and a tempo that goes up and down.
        let mut r = Run::new();
        let wild = |t: f64| ((t * 1234.567).sin() * 43758.5453).rem_euclid(1.0);
        r.go(30.0, |t| Beat {
            bpm: if wild(t) > 0.5 { 400.0 } else { 20.0 },
            at: Some(wild(t + 1.0) * 7.0),
            per_bar: 1 + (wild(t + 2.0) * 7.0) as u32,
        });
        assert!(r.sent.len() <= 30 * 176, "{}", r.sent.len());
        for g in r.gaps(0.0) {
            assert!(g > 1.0 / 176.1 - 1e-6, "{g}");
        }
    }

    #[test]
    fn a_stall_is_caught_up_without_a_burst() {
        let mut r = Run::new();
        r.go(10.0, |t| four(120.0, t * 2.0));
        // The driver holds on to a clock for a second and a bit.
        let (stalled, clocks) = (r.t + 1.2, r.sent.len());
        r.sent.push((stalled, false));
        let now = r.at(stalled);
        r.follower.as_mut().unwrap().fire(now);
        r.t = stalled;
        r.go(20.0, |t| four(120.0, t * 2.0));
        let gaps = r.gaps(stalled);
        assert!(gaps.iter().all(|g| *g > 1.0 / 48.0 / 1.12), "{gaps:?}");
        assert!(r.sent.len() > clocks + 900);
        // Whole beats behind: the receiver is started anew.
        assert_eq!(r.starts().len(), 2);
        assert!((r.off(r.t * 2.0).rem_euclid(4.0) + 2.0).rem_euclid(4.0) - 2.0 < 0.06);
    }

    #[test]
    fn a_source_with_only_a_tempo_starts_at_once() {
        let mut r = Run::new();
        r.go(5.0, |_| Beat { bpm: 120.0, at: None, per_bar: 1 });
        assert_eq!(r.starts(), [0.0]);
        assert!((r.sent.len() as f64 - 240.0).abs() <= 2.0, "{}", r.sent.len());
    }

    /// The beats of a sound file as `chan.beat_grid` reads them: a place on a frame of 20 ms each,
    /// four to the bar, and a break without beats is one long beat. The tempo stays the file's own.
    struct File {
        beats: Vec<f64>,
        bpm: f64,
        speed: f64,
    }

    impl File {
        /// 120 bpm but for the breaks, given as the beat they begin on and their length in seconds.
        fn new(speed: f64, count: usize, breaks: &[(usize, f64)]) -> Self {
            let (mut at, mut beats) = (0.0, Vec::new());
            for i in 0..count {
                beats.push((at * 50.0 + 0.3 * (i % 3) as f64).round() / 50.0);
                at += breaks.iter().find(|b| b.0 == i).map_or(0.5, |b| b.1);
            }
            Self { beats, bpm: 120.0, speed }
        }

        /// The beat with its fraction at the time `t` in the file.
        fn beat(&self, t: f64) -> f64 {
            let i = self.beats.partition_point(|b| *b <= t).clamp(1, self.beats.len() - 1);
            let (a, b) = (self.beats[i - 1], self.beats[i]);
            (i - 1) as f64 + (t - a) / (b - a)
        }

        fn at(&self, t: f64) -> Beat {
            four(self.bpm, self.beat(t * self.speed))
        }
    }

    /// How a clock did: starts, and by how many milliseconds it was off the source, at the starts
    /// and at any clock from `from` seconds on.
    fn score(r: &Run, source: impl Fn(f64) -> Beat, from: f64, bpm: f64) -> (usize, f64, f64) {
        let (mut starts, mut at_start, mut later, mut n) = (0, 0.0f64, 0.0f64, None);
        for (t, start) in &r.sent {
            n = if *start { Some(0) } else { n.map(|n: i64| n + 1) };
            let Some(n) = n else { continue };
            let off = (n as f64 / 24.0 - source(*t).at.unwrap() + 2.0).rem_euclid(4.0) - 2.0;
            let off = off.abs() * 60_000.0 / bpm;
            if *start {
                starts += 1;
                at_start = at_start.max(off);
            }
            if *t >= from {
                later = later.max(off);
            }
        }
        (starts, at_start, later)
    }

    #[test]
    fn a_file_at_another_speed_is_followed_at_the_speed_it_plays() {
        for speed in [0.5, 0.95, 1.0, 1.02, 1.05, 1.2, 1.5, 2.0] {
            for from in [0.0, 1.3] {
                let f = File::new(speed, 300, &[]);
                let source = |t: f64| f.at(t + from / speed);
                let mut r = Run::new();
                r.go(60.0, source);
                let (starts, _, later) = score(&r, source, 10.0, 120.0 * speed);
                assert_eq!(starts, 1, "{speed} {from}: {:?}", r.starts());
                // The beats in the file lie up to 20 ms off themselves.
                assert!(later < 25.0, "{speed} {from}: {later} ms off");
            }
        }
        // Changed while it plays, and far too slow for a clock that says 120: a new start once.
        for (before, after) in [(1.0, 1.5), (1.5, 1.0), (1.0, 0.5), (1.0, 1.05), (1.0, 0.25)] {
            let f = File::new(1.0, 300, &[]);
            let source =
                |t: f64| f.at(if t < 20.0 { t * before } else { 20.0 * before + (t - 20.0) * after });
            let mut r = Run::new();
            r.go(60.0, source);
            let (starts, _, later) = score(&r, source, 40.0, 120.0 * after);
            assert!(starts <= 2, "{before} {after}: {:?}", r.starts());
            assert!(later < 40.0, "{before} {after}: {later} ms off");
        }
    }

    #[test]
    fn a_break_is_played_through() {
        for speed in [1.0, 1.2] {
            for length in [4.0, 4.25, 16.0, 16.13, 16.37, 40.0, 40.25] {
                for place in 0..4 {
                    // With and without one beat found in the middle of it.
                    for parts in [&[1.0][..], &[0.4, 0.6]] {
                        let what = format!("{speed} {length} {place} {parts:?}");
                        let breaks: Vec<_> =
                            parts.iter().enumerate().map(|(i, p)| (40 + place + i, p * length)).collect();
                        let f = File::new(speed, 150, &breaks);
                        let end = f.beats[40 + place + parts.len()] / speed;
                        let mut r = Run::new();
                        r.go(end + 20.0, |t| f.at(t));
                        let (_, _, later) = score(&r, |t| f.at(t), end + 8.0, 120.0 * speed);
                        let starts = r.starts();
                        assert!(starts.len() <= 2, "{what}: {starts:?}");
                        assert!(
                            starts.iter().skip(1).all(|t| (end..end + 4.5).contains(t)),
                            "{what}: {starts:?}"
                        );
                        assert!(later < 25.0, "{what}: {later} ms off");
                        let want = 0.5 / 24.0 / speed;
                        for g in r.gaps(10.0) {
                            assert!(g > want / 1.2 && g < want * 1.2, "{what}: {g} for {want}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_seek_or_a_loop_of_the_file_starts_it_anew_once() {
        for speed in [1.0, 1.5] {
            for jump in [0.1, 0.3, 1.0, 1.6, 7.25] {
                let f = File::new(speed, 300, &[]);
                let source = |t: f64| f.at(if t < 20.0 { t } else { t + jump });
                let mut r = Run::new();
                r.go(50.0, source);
                let (starts, _, later) = score(&r, source, 30.0, 120.0 * speed);
                assert!(starts <= 2, "{speed} {jump}: {:?}", r.starts());
                assert!(later < 25.0, "{speed} {jump}: {later} ms off");
            }
            // 38 beats and a bit, so the bar lies elsewhere in every pass.
            let f = File::new(speed, 39, &[(37, 0.7)]);
            let pass = f.beats[38] / speed;
            let source = |t: f64| f.at(t.rem_euclid(pass));
            let mut r = Run::new();
            // Up to the last beat, which takes longer than the clock says.
            r.go(pass * 5.0 - 0.8, source);
            assert_eq!(r.starts().len(), 5, "{speed}: {:?}", r.starts());
            let (_, _, later) = score(&r, source, pass * 4.0 + 8.0, 120.0 * speed);
            assert!(later < 25.0, "{speed}: {later} ms off");
        }
    }

    /// Follows 240 beats per minute for `time`, a frame every 5 ms, from the first beat of a bar.
    fn follow(clock: &ClockOut, time: Duration) {
        let start = Instant::now();
        while start.elapsed() < time {
            clock.follow(four(240.0, start.elapsed().as_secs_f64() * 4.0 + 1e-4));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn sent(hub: &Hub) -> Vec<u8> {
        hub.captured("Drums").concat()
    }

    fn eventually(what: &str, mut is: impl FnMut() -> bool) {
        let start = Instant::now();
        while !is() {
            assert!(start.elapsed() < Duration::from_secs(10), "waited for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// One start, then clocks, then one stop at the end.
    fn whole_run(bytes: &[u8]) -> bool {
        let start = bytes.iter().position(|b| *b == START);
        let at = |b: u8| bytes.iter().filter(|x| **x == b).count();
        start.is_some_and(|s| bytes.get(s + 1) == Some(&CLOCK))
            && (at(START), at(STOP)) == (1, 1)
            && bytes.last() == Some(&STOP)
    }

    #[test]
    fn every_end_sends_one_stop() {
        type End = (&'static str, fn(&Hub, ClockOut) -> Option<ClockOut>);
        let ends: [End; 5] = [
            ("dropped", |_, clock| {
                drop(clock);
                None
            }),
            ("stopped", |_, clock| {
                clock.stop();
                Some(clock)
            }),
            ("paused", |hub, clock| {
                hub.show_runs(false);
                Some(clock)
            }),
            ("no readings", |hub, clock| {
                for _ in 0..=LAPSE {
                    hub.show_runs(true);
                }
                Some(clock)
            }),
            ("shut down", |hub, clock| {
                hub.shutdown();
                Some(clock)
            }),
        ];
        for (what, end) in ends {
            let hub = Hub::new(OscHub::new());
            hub.capture("Drums");
            let clock = hub.clock_to("Drums").unwrap().unwrap();
            follow(&clock, Duration::from_millis(300));
            assert!(hub.output("Drums").and_then(|s| s.clock).is_some_and(|c| c.playing), "{what}");
            let clock = end(&hub, clock);
            let mut bytes = Vec::new();
            eventually(what, || {
                bytes.extend(sent(&hub));
                bytes.contains(&STOP)
            });
            std::thread::sleep(Duration::from_millis(60));
            bytes.extend(sent(&hub));
            assert!(whole_run(&bytes), "{what}: {bytes:x?}");
            drop(clock);
            // Nothing is left behind.
            eventually("the thread to end", || hub.clock_to("Drums").is_ok_and(|c| c.is_some()));
            hub.shutdown();
        }
    }

    #[test]
    fn a_beat_that_stands_still_and_nonsense_are_no_reading() {
        let hub = Hub::new(OscHub::new());
        hub.capture("Drums");
        let clock = hub.clock_to("Drums").unwrap().unwrap();
        for bpm in [f64::NAN, f64::INFINITY, -120.0, 0.0, 19.0, 100_000.0] {
            clock.follow(four(bpm, 0.0));
        }
        clock.follow(Beat { bpm: 120.0, at: Some(f64::NAN), per_bar: 4 });
        clock.follow(Beat { bpm: 120.0, at: Some(f64::INFINITY), per_bar: 0 });
        std::thread::sleep(Duration::from_millis(50));
        assert!(sent(&hub).is_empty());
        follow(&clock, Duration::from_millis(200));
        // The pass counter runs on while the source gives the same place again and again.
        for _ in 0..=LAPSE {
            clock.follow(four(240.0, 1.5));
            hub.show_runs(true);
        }
        let mut bytes = Vec::new();
        eventually("the stop", || {
            bytes.extend(sent(&hub));
            bytes.last() == Some(&STOP)
        });
        assert!(whole_run(&bytes), "{bytes:x?}");
        hub.shutdown();
    }

    #[test]
    fn a_long_frame_does_not_stop_it() {
        let hub = Hub::new(OscHub::new());
        hub.capture("Drums");
        let clock = hub.clock_to("Drums").unwrap().unwrap();
        follow(&clock, Duration::from_millis(100));
        sent(&hub);
        // Nothing cooks for half a second: 48 clocks at this tempo.
        std::thread::sleep(Duration::from_millis(500));
        let bytes = sent(&hub);
        assert!(bytes.iter().all(|b| *b == CLOCK), "{bytes:x?}");
        assert!((20..60).contains(&bytes.len()), "{}", bytes.len());
        hub.shutdown();
    }

    #[test]
    fn one_output_takes_one_clock() {
        let hub = Hub::new(OscHub::new());
        hub.capture("Drums");
        hub.capture("Synth");
        let first = hub.clock_to("Drums").unwrap().unwrap();
        assert!(hub.clock_to("Drums").is_err_and(|e| e.contains("another out.midi")));
        assert!(hub.clock_to("Synth").is_ok_and(|c| c.is_some()));
        drop(first);
        eventually("the first to end", || hub.clock_to("Drums").is_ok_and(|c| c.is_some()));
        hub.shutdown();
    }
}
