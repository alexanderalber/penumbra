//! `chan.tap_tempo`: a tempo set by hand, with the beat channels of `chan.beat_analysis`.
//!
//! **The tempo** comes from two places, and the later one counts: the param `bpm` when its value
//! changes, or the taps. A cook cannot write a param, and a write from outside would make an edit
//! per tap, so the tapped tempo is state of the node; the channel `bpm` shows it. In show mode it
//! outlasts a crash.
//!
//! **The beat** is computed from one fixed point (a time, a beat number, a tempo) that moves only
//! when the tempo or the phase is set, so nothing adds up over the hours. The beat never runs
//! backwards: where a correction puts it ahead it jumps there, and where it has to go back it runs
//! slower for one beat until it is right. So no tick comes twice and none is left out.
//!
//! **The taps** come one per frame at most, up to a frame late and as uneven as a hand is. The
//! tempo is the median over the slopes between all pairs of the last taps (Theil and Sen), and
//! the phase the median of what is left, after leaving out taps that lie off the beat.
//!
//! **The presses** come from the params `tap` and `downbeat` and from the two buttons on the node's
//! body, held in the [`Buttons`] hub. Each of the four rises on its own, so a key held down does
//! not hide a click.
//!
//! It cooks in every frame, shown or not: a tap lasts one frame.

use penumbra_core::{Channel, Chans, Error, Name, ParamSpec, Tick};
use penumbra_graph::{CookContext, CookError, Cooked, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator};

use super::controls::{ButtonId, Buttons, TAP_BUTTONS, TAP_TEMPO};
use super::out;
use crate::pulse::Pulse;

/// Slowest and fastest tempo, in beats per minute.
const BPM: [f64; 2] = [20.0, 400.0];
const DEFAULT_BPM: f64 = 120.0;
/// Taps that make a tempo: a bar counted in.
const MIN_TAPS: usize = 4;
/// Most taps looked at, the last ones.
const MAX_TAPS: usize = 16;
/// After this many seconds without a tap the next one starts a new measurement.
const PAUSE: f64 = 2.0;
/// A tap this soon after another is the same one (a pad that bounces), in seconds.
const BOUNCE: f64 = 0.12;
/// How far off the beat a tap may lie to count, in beats.
const OFF_BEAT: f64 = 0.2;
/// The last three gaps are a new tempo when each is this close to their mean and the mean is
/// further than this from the gaps before.
const NEW_TEMPO: f64 = 0.12;

/// The channels, in order. All but the last two are named as on `chan.beat_analysis`.
pub(crate) const CHANNELS: [&str; 9] =
    ["beat", "tick", "bar", "bar_beat", "bpm", "beats_per_bar", "locked", "downbeat", "beats"];

/// Registers `chan.tap_tempo`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            TAP_TEMPO,
            "Sets the tempo by hand. Click `tap` on the node on every beat, then `1` on the first beat of a \
             bar. A key, a pad or a chan.button can tap too, or you type the tempo. The beat channels are named as on chan.beat_analysis, so one can replace the other.",
        )
        .stateful()
        .param(ParamSpec::float("bpm", DEFAULT_BPM).clamp(BPM[0], BPM[1]).range(60.0, 200.0).doc(
            "The tempo in beats per minute until you tap. Tapping does not change this param: the \
                 channel `bpm` shows the tempo in use. A new value here replaces the tapped tempo, also \
                 when it comes from a binding. The project saves this param and not the tapped tempo, \
                 and `node.reset` goes back to it",
        ))
        .param(ParamSpec::float("tap", 0.0).range(0.0, 1.0).doc(
            "Each rise past 0.5 is a tap, like a click on the button `tap` on the node. Bind it to a key's \
             gate, a MIDI pad or a chan.button and tap on every beat. The fourth tap sets tempo and beat, each one after it makes them more exact, up \
             to 16. A tap off the beat is left out. After 2 seconds without a tap a new count starts, and \
             fewer than four taps change nothing",
        ))
        .param(ParamSpec::float("downbeat", 0.0).range(0.0, 1.0).doc(
            "Each rise past 0.5 says: this is the first beat of the bar. The button `1` on the node does the \
             same. The beat moves there too. While you \
             are tapping it counts as one of the taps",
        ))
        .param(
            ParamSpec::int("beats_per_bar", 4)
                .clamp(1.0, 64.0)
                .range(2.0, 8.0)
                .doc("Beats in one bar (4 for 4/4, 3 for a waltz): how often bar and bar_beat come round"),
        )
        .param(
            ParamSpec::float("offset", 0.0)
                .clamp(-5000.0, 5000.0)
                .range(-200.0, 200.0)
                .doc("Milliseconds to move beat and bar ahead by, to make up for the projector's delay"),
        )
        .output("out", DataKind::Chan)
        .describe_output(
            "out",
            "Channels to bind: beat and bar rise from 0 to 1, tick and downbeat are 1 in the frame a beat or \
             bar begins, bar_beat counts the beats in the bar from 0, bpm is the tempo in use, beats counts \
             since the start. locked is always 1. It cooks in every frame, shown or not, and so does what it \
             is wired to. A seek back starts over",
        )
        .time_dependent()
        .eager(),
        || Box::new(TapTempo::default()) as Box<dyn Operator>,
    ))
}

/// The middle of `v`, or the mean of the two in the middle. 0 for none.
fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    let at = |i: usize| v.get(i).copied().unwrap_or(0.0);
    (at(v.len().saturating_sub(1) / 2) + at(v.len() / 2)) / 2.0
}

fn gaps(taps: &[f64]) -> Vec<f64> {
    taps.iter().zip(taps.iter().skip(1)).map(|(a, b)| b - a).collect()
}

/// Whether the last three gaps between `taps` are even and unlike those before.
fn new_tempo(taps: &[f64]) -> bool {
    let mut gaps = gaps(taps);
    let last = gaps.split_off(gaps.len().saturating_sub(3));
    if last.len() < 3 || gaps.is_empty() {
        return false;
    }
    let mean = last.iter().sum::<f64>() / last.len() as f64;
    let apart = |a: f64, b: f64| (a / b - 1.0).abs() > NEW_TEMPO;
    !last.iter().any(|&g| apart(g, mean)) && apart(mean, median(&mut gaps))
}

/// The even beat that `taps` (seconds, rising, at most [`MAX_TAPS`]) lie on: the seconds from one
/// beat to the next, and a time a beat falls on, near the last tap. `None` for too few taps, or
/// taps without a common beat.
fn beat_of(taps: &[f64]) -> Option<(f64, f64)> {
    if taps.len() < MIN_TAPS {
        return None;
    }
    let gap = median(&mut gaps(taps));
    // The longest row of taps in which each lies a whole number of beats after the one before.
    // Each tap is tried as the first, since that one may be the one off the beat.
    let mut row: Vec<(f64, f64)> = Vec::new();
    for start in 0..taps.len() {
        let mut on: Vec<(f64, f64)> = Vec::new();
        for &t in taps.iter().skip(start) {
            let Some(&(number, last)) = on.last() else {
                on.push((0.0, t));
                continue;
            };
            let beats = (t - last) / gap;
            let whole = beats.round();
            if whole >= 1.0 && (beats - whole).abs() <= OFF_BEAT {
                on.push((number + whole, t));
            }
        }
        if on.len() > row.len() {
            row = on;
        }
    }
    if row.len() < MIN_TAPS - 1 || row.len() * 2 <= taps.len() {
        return None;
    }
    let mut slopes = Vec::new();
    for (i, a) in row.iter().enumerate() {
        slopes.extend(row.iter().skip(i + 1).map(|b| (b.1 - a.1) / (b.0 - a.0)));
    }
    let period = median(&mut slopes);
    if !(60.0 / BPM[1]..=60.0 / BPM[0]).contains(&period) {
        return None;
    }
    let first = median(&mut row.iter().map(|(number, t)| t - number * period).collect::<Vec<_>>());
    let number = row.last().map_or(0.0, |r| r.0);
    Some((period, first + number * period))
}

/// The seconds from `from` to `to`.
fn seconds(from: Tick, to: Tick) -> f64 {
    Tick(to.0.saturating_sub(from.0)).seconds()
}

/// The running beat: `beats` at the time `at`, going on at `bpm`.
#[derive(Clone, Copy, Debug)]
struct Line {
    at: Tick,
    beats: f64,
    bpm: f64,
    /// How far ahead of the line the beat still was at `at`. It is gone after one beat.
    ahead: f64,
}

impl Line {
    fn start(at: Tick, bpm: f64) -> Self {
        Self { at, beats: 0.0, bpm, ahead: 0.0 }
    }

    /// The beat number with its fraction, `offset` seconds ahead of the time `now`.
    fn beats(&self, now: Tick, offset: f64) -> f64 {
        let run = seconds(self.at, now) * self.bpm / 60.0;
        self.beats + run + self.ahead * (1.0 - run).clamp(0.0, 1.0) + offset * self.bpm / 60.0
    }

    /// Goes on from where the beat is at another tempo.
    fn set_bpm(&mut self, now: Tick, bpm: f64) {
        *self = Self { at: now, beats: self.beats(now, 0.0), bpm, ahead: 0.0 };
    }

    /// Takes over a tempo and a phase: the beat is `phase` beats past a whole one now. Which one
    /// is the nearest to where the beat is.
    fn align(&mut self, now: Tick, bpm: f64, phase: f64) {
        let is = self.beats(now, 0.0);
        let beats = phase + (is - phase).round();
        *self = Self { at: now, beats, bpm, ahead: (is - beats).max(0.0) };
    }
}

/// Whether a value rose past 0.5.
#[derive(Clone, Copy, Default)]
struct Rise(bool);

impl Rise {
    fn step(&mut self, value: f64) -> bool {
        let was = std::mem::replace(&mut self.0, value > 0.5);
        self.0 && !was
    }
}

#[derive(Default)]
struct TapTempo {
    line: Option<Line>,
    /// The tempo in use, also between a restored show and the first cook.
    bpm: f64,
    /// The value of the param `bpm` at the last cook.
    typed: Option<f64>,
    /// The taps of this count, the last ones.
    taps: Vec<Tick>,
    tap: Rise,
    one: Rise,
    /// The same for the buttons on the node's body, in the order of [`TAP_BUTTONS`].
    clicks: [(Pulse, Rise); TAP_BUTTONS.len()],
    /// The number of a beat that is the first of a bar.
    bar_at: f64,
    last: Option<Tick>,
    /// The last beat that ticked, and the last that began a bar.
    ticked: Option<f64>,
    began: Option<f64>,
    /// `tick` and `downbeat` in this frame.
    now: [bool; 2],
}

impl TapTempo {
    /// Which of the buttons on the node's body went down.
    fn clicked(&mut self, cx: &CookContext<'_>) -> [bool; TAP_BUTTONS.len()] {
        let mut rose = [false; TAP_BUTTONS.len()];
        // Without the hub (a cooker outside the app) nobody can press them.
        let Some(hub) = cx.resource::<Buttons>() else { return rose };
        for (place, ((pulse, rise), rose)) in (0u8..).zip(self.clicks.iter_mut().zip(&mut rose)) {
            let view = hub.check_in(ButtonId { node: cx.node(), place }, cx.waker());
            *rose = rise.step(pulse.step(view.presses, view.held, cx.frames_since_visit()));
            if pulse.waiting() {
                cx.waker().wake();
            }
        }
        rose
    }

    /// Adds a tap at `now` and takes over the beat of the taps, if they have one.
    fn tapped(&mut self, now: Tick, line: &mut Line) -> bool {
        if let Some(&last) = self.taps.last() {
            let gap = seconds(last, now);
            if gap < BOUNCE {
                return false;
            }
            if gap > PAUSE {
                self.taps.clear();
            }
        }
        self.taps.push(now);
        // From now backwards, so the numbers stay small however long the show runs.
        let mut times: Vec<f64> = self.taps.iter().map(|&t| seconds(now, t)).collect();
        let keep = if new_tempo(&times) { MIN_TAPS } else { MAX_TAPS };
        let drop = times.len().saturating_sub(keep);
        times.drain(..drop);
        self.taps.drain(..drop);
        let Some((period, beat_at)) = beat_of(&times) else { return false };
        self.bpm = 60.0 / period;
        line.align(now, self.bpm, -beat_at / period);
        true
    }
}

impl Operator for TapTempo {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let now = cx.time().tick;
        if self.last.is_some_and(|last| now < last) {
            *self = Self::default();
        }
        // What is up at the start did not rise.
        let before = self.last.replace(now);
        let first = before.is_none();
        let typed = cx.float("bpm")?;
        let typed = if typed.is_finite() { typed.clamp(BPM[0], BPM[1]) } else { DEFAULT_BPM };
        let another = self.typed.replace(typed) != Some(typed);
        if another {
            self.bpm = typed;
            self.taps.clear();
        }
        let mut line = self.line.unwrap_or(Line::start(now, self.bpm));
        if another {
            line.set_bpm(now, typed);
        }
        let clicks = self.clicked(cx);
        let tap = (self.tap.step(cx.float("tap")?) || clicks[0]) && !first;
        let one = (self.one.step(cx.float("downbeat")?) || clicks[1]) && !first;
        let measured = (tap || one) && self.tapped(now, &mut line);
        if one {
            if !measured {
                line.align(now, self.bpm, 0.0);
            }
            self.bar_at = line.beats.round();
        }
        self.line = Some(line);

        let offset = cx.float("offset")? / 1000.0;
        let beats = line.beats(now, if offset.is_finite() { offset } else { 0.0 });
        let number = beats.floor();
        let beat = (beats - number).clamp(0.0, 1.0 - f64::EPSILON);
        let per_bar = cx.int("beats_per_bar")?.clamp(1, 64) as f64;
        let bar_beat = (number - self.bar_at).rem_euclid(per_bar);
        // Cooked again at the same time it repeats what it gave. A beat that a tap then puts here
        // ticks in the next frame.
        if before != Some(now) {
            let ticked = self.ticked.unwrap_or(number);
            let tick = number > ticked;
            // A smaller `offset` puts the beat back; the beats it repeats do not tick again, but a
            // long way back does not silence the tick for as long.
            if tick || number < ticked - 1.0 || first {
                self.ticked = Some(number);
            }
            let begins = bar_beat == 0.0 && self.began != Some(number);
            if begins {
                self.began = Some(number);
            }
            self.now = [tick, begins && !first];
        }
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        let values = [
            beat,
            flag(self.now[0]),
            (bar_beat + beat) / per_bar,
            bar_beat,
            self.bpm,
            per_bar,
            1.0,
            flag(self.now[1]),
            beats,
        ];
        let mut channels = Vec::with_capacity(values.len());
        for (name, value) in CHANNELS.iter().zip(values) {
            channels.push(Channel { name: Name::new(name)?, samples: vec![value] });
        }
        out(Chans::new(cx.rate().as_f64(), channels)?)
    }

    /// The tapped tempo and the value of `bpm` it replaced.
    fn show_place(&self) -> Option<String> {
        let typed = self.typed.filter(|t| *t != self.bpm)?;
        Some(format!("{} {typed}", self.bpm))
    }

    fn restore_show_place(&mut self, place: &str) -> Result<(), String> {
        let numbers: Vec<f64> = place.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        let &[bpm, typed] = numbers.as_slice() else { return Err("no tapped tempo".into()) };
        if ![bpm, typed].iter().all(|n| (BPM[0]..=BPM[1]).contains(n)) {
            return Err("a tapped tempo out of range".into());
        }
        // The next cook puts `typed` back in place of it when the param reads another value.
        (self.bpm, self.typed) = (bpm, Some(typed));
        if let (Some(line), Some(now)) = (&mut self.line, self.last) {
            line.set_bpm(now, bpm);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uneven by up to `width`, the same in every run.
    fn uneven(k: usize, width: f64) -> f64 {
        ((k as f64 * 12.9898 + 4.1).sin() * 43758.547).rem_euclid(1.0) * width - width / 2.0
    }

    /// `n` taps at `bpm`, uneven by 30 ms in all and seen at the next frame of 60 in a second.
    fn taps(n: usize, bpm: f64) -> Vec<f64> {
        (0..n).map(|k| ((k as f64 * 60.0 / bpm + uneven(k, 0.03)) * 60.0).ceil() / 60.0).collect()
    }

    #[test]
    fn more_taps_make_the_tempo_more_exact() {
        for bpm in [72.0, 100.0, 128.0, 174.0] {
            for (n, within) in [(4, 0.05), (8, 0.02), (16, 0.007)] {
                let (period, at) = beat_of(&taps(n, bpm)).unwrap();
                assert!((60.0 / period / bpm - 1.0).abs() < within, "{n} taps at {bpm}: {}", 60.0 / period);
                let want = (n - 1) as f64 * 60.0 / bpm;
                assert!((at - want).abs() < 0.03, "{n} taps at {bpm}: {at} for {want}");
            }
        }
        assert_eq!(beat_of(&taps(3, 120.0)), None);
        assert_eq!(beat_of(&[]), None);
    }

    #[test]
    fn a_tap_off_the_beat_or_left_out_does_not_throw_the_tempo() {
        for n in [5, 8, 16] {
            for k in 0..n {
                let mut late = taps(n, 120.0);
                late[k] += 0.17;
                let (period, at) = beat_of(&late).unwrap();
                assert!((60.0 / period - 120.0).abs() < 5.0, "tap {k} of {n}: {}", 60.0 / period);
                assert!(((at / period) - (at / period).round()).abs() < 0.12, "tap {k} of {n}: {at}");
                let mut missed = taps(n + 1, 120.0);
                missed.remove(k);
                let (period, _) = beat_of(&missed).unwrap();
                assert!((60.0 / period - 120.0).abs() < 5.0, "without {k} of {n}: {}", 60.0 / period);
            }
        }
        // No beat at all, and one faster than any.
        assert_eq!(beat_of(&[0.0, 0.3, 1.0, 1.2, 2.3, 2.7, 4.0]), None);
        assert_eq!(beat_of(&[0.0, 0.125, 0.25, 0.375, 0.5]), None);
    }

    #[test]
    fn a_new_tempo_shows_after_four_taps() {
        let mut both = taps(10, 120.0);
        let from = both[9];
        assert!(!new_tempo(&both));
        for k in 1..=3 {
            assert!(!new_tempo(&both), "{k}");
            both.push(from + f64::from(k) * 60.0 / 90.0);
        }
        assert!(new_tempo(&both));
        assert!(!new_tempo(&[]) && !new_tempo(&[1.0]) && !new_tempo(&taps(4, 100.0)));
    }

    #[test]
    fn the_beat_never_runs_backwards() {
        let tick = |s: f64| Tick::from_seconds(s);
        for phase in [0.0, 0.2, 0.5, 0.7, 0.99] {
            for bpm in [40.0, 120.0, 390.0] {
                let mut line = Line::start(tick(0.0), 120.0);
                let before = line.beats(tick(3.3), 0.0);
                line.align(tick(3.3), bpm, phase);
                let mut was = line.beats(tick(3.3), 0.0);
                assert!(was >= before - 1e-9 && was <= before + 0.5, "{phase} {bpm}: {before} {was}");
                for k in 1..200 {
                    let now = line.beats(tick(3.3 + f64::from(k) / 60.0), 0.0);
                    assert!(now > was, "{phase} {bpm}");
                    was = now;
                }
                // Right from one beat later on.
                let later = line.beats(tick(3.3 + 2.0 * 60.0 / bpm), 0.0);
                assert!((later - phase - (later - phase).round()).abs() < 1e-6, "{phase} {bpm}: {later}");
            }
        }
    }

    #[test]
    fn a_kept_tempo_comes_back_and_nonsense_does_not() {
        let mut t = TapTempo { bpm: 127.93, typed: Some(120.0), ..TapTempo::default() };
        let place = t.show_place().unwrap();
        let mut again = TapTempo::default();
        again.restore_show_place(&place).unwrap();
        assert_eq!((again.bpm, again.typed), (127.93, Some(120.0)));
        for bad in ["", "1", "NaN 120", "120 inf", "1e9 120", "a b", "120 120 120"] {
            assert!(again.restore_show_place(bad).is_err(), "{bad}");
        }
        t.bpm = 120.0;
        assert_eq!(t.show_place(), None);
    }
}
