//! `chan.tap_tempo` in a network.

use super::controls::{ButtonId, Buttons, Holder};
use super::tests::{F, create, set};
use penumbra_core::ParamPath;
use penumbra_graph::Op;

fn bind(param: &str, from: &str) -> Op {
    Op::Bind {
        param: ParamPath::parse(param).unwrap(),
        component: None,
        from: from.parse().unwrap(),
        channel: None,
        cell: None,
        format: None,
        from_param: None,
    }
}

/// A `chan.tap_tempo` `/t` with a button `/tap` on `tap` and `/one` on `downbeat`, and `/other`,
/// which has nothing to do with them.
struct Tapped {
    f: F,
    buttons: Buttons,
}

impl Tapped {
    fn new(ops: &[Op]) -> Self {
        let mut base = vec![
            create("/other", "chan.constant"),
            create("/tap", "chan.button"),
            create("/one", "chan.button"),
            create("/t", "chan.tap_tempo"),
            bind("/t.tap", "/tap"),
            bind("/t.downbeat", "/one"),
        ];
        base.extend_from_slice(ops);
        let mut f = F::new(&base);
        let buttons = Buttons::new();
        f.cooker.provide(buttons.clone());
        f.value("/other");
        Self { f, buttons }
    }

    /// Moves `n` frames on, one by one, while only `/other` is shown.
    fn run(&mut self, n: u64) {
        for _ in 0..n {
            self.f.clock.advance(1);
            self.f.value("/other");
        }
    }

    fn press(&mut self, path: &str) {
        let id = self.f.net.resolve(&path.parse().unwrap()).unwrap();
        self.buttons.tap(id, Holder::Command);
    }

    /// `n` taps, one every `every` frames, the first now.
    fn tap(&mut self, n: usize, every: u64) {
        for k in 0..n {
            if k > 0 {
                self.run(every - 1);
            }
            self.press("/tap");
            self.run(1);
        }
    }

    fn get(&mut self, channel: &str) -> f64 {
        self.f.chans("/t").value(Some(channel)).unwrap()
    }
}

#[test]
fn taps_of_a_button_set_the_tempo_while_nothing_shows_the_node() {
    let mut t = Tapped::new(&[]);
    assert_eq!((t.get("bpm"), t.get("locked"), t.get("beats_per_bar")), (120.0, 1.0, 4.0));
    t.run(7);
    // Three taps change nothing, the fourth sets the tempo: 36 frames are 100 bpm.
    t.tap(3, 36);
    assert_eq!(t.get("bpm"), 120.0);
    t.run(35);
    t.press("/tap");
    t.run(1);
    assert!((t.get("bpm") - 100.0).abs() < 1e-9, "{}", t.get("bpm"));
    // The beat falls on where the next taps would.
    for _ in 0..5 {
        t.run(35);
        assert_eq!(t.get("tick"), 0.0);
        t.run(1);
        assert_eq!(t.get("tick"), 1.0);
        assert!(t.get("beat") < 1e-6);
    }
    // One tap alone, much later, changes nothing.
    t.run(200);
    let before = t.get("beats");
    t.tap(1, 1);
    assert!((t.get("beats") - before - 1.0 / 36.0).abs() < 1e-9);
    assert!((t.get("bpm") - 100.0).abs() < 1e-9);
}

#[test]
fn the_later_of_param_and_taps_counts() {
    let mut t = Tapped::new(&[set("/t.bpm", 90.0)]);
    t.tap(6, 30);
    assert!((t.get("bpm") - 120.0).abs() < 1e-9);
    t.run(11);
    let before = t.get("beats");
    t.f.edit(&[set("/t.bpm", 140.0)]);
    // The beat goes on from where it is.
    assert_eq!((t.get("bpm"), t.get("beats")), (140.0, before));
    t.tap(6, 30);
    assert!((t.get("bpm") - 120.0).abs() < 1e-9);
    // Other params leave the tapped tempo alone.
    t.f.edit(&[set("/t.beats_per_bar", 3_i64), set("/t.offset", 20.0)]);
    assert!((t.get("bpm") - 120.0).abs() < 1e-9);
    // A bound tempo: tapping holds until the channel changes.
    t.f.edit(&[create("/c", "chan.constant"), set("/c.value0", 75.0), bind("/t.bpm", "/c")]);
    assert_eq!(t.get("bpm"), 75.0);
    t.tap(5, 30);
    assert!((t.get("bpm") - 120.0).abs() < 1e-9);
    t.f.edit(&[set("/c.value0", 76.0)]);
    assert_eq!(t.get("bpm"), 76.0);
    // A seek back starts over.
    t.tap(5, 30);
    t.f.edit(&[set("/t.offset", 0.0)]);
    t.f.clock.seek(0);
    assert_eq!((t.get("bpm"), t.get("beats")), (76.0, 0.0));
}

#[test]
fn the_one_moves_the_bar_and_the_beat() {
    let mut t = Tapped::new(&[]);
    // Beats fall every 30 frames. 40 frames in, 1.33 beats: this is the one.
    t.run(40);
    t.press("/one");
    t.run(1);
    assert_eq!((t.get("bar_beat"), t.get("downbeat")), (0.0, 1.0));
    // A read within the frame repeats it, the next frame does not.
    assert_eq!(t.get("downbeat"), 1.0);
    t.run(1);
    assert_eq!(t.get("downbeat"), 0.0);
    // From the second beat after it on it is right to the frame.
    t.run(58);
    let mut ticks = Vec::new();
    let mut downbeats = Vec::new();
    for k in 60..=300_u64 {
        t.run(1);
        if t.get("tick") == 1.0 {
            ticks.push(k);
        }
        if t.get("downbeat") == 1.0 {
            downbeats.push(k);
        }
    }
    assert_eq!(ticks, [60, 90, 120, 150, 180, 210, 240, 270, 300]);
    assert_eq!(downbeats, [120, 240]);
}

#[test]
fn the_one_counts_as_a_tap_while_tapping() {
    let mut t = Tapped::new(&[]);
    t.run(50);
    t.tap(4, 40);
    t.run(39);
    t.press("/one");
    t.run(1);
    assert!((t.get("bpm") - 90.0).abs() < 1e-9);
    assert_eq!((t.get("bar_beat"), t.get("tick")), (0.0, 1.0));
    t.run(160);
    assert_eq!((t.get("bar_beat"), t.get("downbeat")), (0.0, 1.0));
}

#[test]
fn no_tick_is_lost_or_doubled_by_uneven_taps() {
    // Taps that wander by three frames either way, with a tap off the beat now and then: the beat
    // moves with each, and still ticks once per number.
    let mut t = Tapped::new(&[]);
    let mut was = t.get("beats");
    let mut counted = was.floor();
    for k in 0..120_u64 {
        t.press("/tap");
        for _ in 0..(28 + (k * 5) % 7 + if k % 11 == 0 { 9 } else { 0 }) {
            t.run(1);
            let (beats, tick) = (t.get("beats"), t.get("tick"));
            assert!(beats > was, "it runs on: {was} {beats}");
            assert!((t.get("beat") - (beats - beats.floor())).abs() < 1e-9);
            was = beats;
            counted += tick;
            assert_eq!(counted, beats.floor(), "tap {k}");
        }
    }
}

#[test]
fn it_runs_for_a_night_without_drift() {
    // 128 bpm: 8 beats are 225 frames. Eight hours, a cook now and then, then frame by frame.
    let mut t = Tapped::new(&[set("/t.bpm", 128.0)]);
    for _ in 0..(8 * 3600 * 60 / 225) {
        t.f.clock.advance(225);
        t.f.value("/other");
    }
    let beats = t.get("beats");
    assert!((beats - 61_440.0).abs() < 1e-6, "{beats}");
    let mut ticks = 0.0;
    for _ in 0..2250 {
        t.run(1);
        ticks += t.get("tick");
    }
    assert_eq!(ticks, 80.0);
}

#[test]
fn offset_moves_the_beat_ahead_and_any_value_is_safe() {
    let mut t = Tapped::new(&[set("/t.offset", 100.0)]);
    // 100 ms are six frames: beats at 24, 54, ...
    t.run(23);
    assert_eq!(t.get("tick"), 0.0);
    t.run(1);
    assert_eq!((t.get("tick"), t.get("bar_beat")), (1.0, 1.0));
    // Back by six frames: beat 1 comes again and does not tick again, beat 2 does.
    t.f.edit(&[set("/t.offset", 0.0)]);
    let mut ticks = Vec::new();
    for k in 25..=95 {
        t.run(1);
        if t.get("tick") == 1.0 {
            ticks.push(k);
        }
    }
    assert_eq!(ticks, [60, 90]);
    for bad in [f64::NAN, f64::INFINITY, -1e300, 0.0] {
        for param in ["/t.offset", "/t.bpm"] {
            let types = crate::builtin_types().unwrap();
            if let Ok(applied) = t.f.net.apply(&types, &[set(param, bad)]) {
                t.f.net = std::sync::Arc::new(applied.network.clone());
            }
            t.run(1);
            assert!((0.0..1.0).contains(&t.get("beat")) && t.get("bpm") >= 20.0, "{param} {bad}");
        }
    }
}

impl Tapped {
    /// The button at `place` on the body of `/t`.
    fn on_node(&self, place: u8) -> ButtonId {
        ButtonId { node: self.f.net.resolve(&"/t".parse().unwrap()).unwrap(), place }
    }
}

#[test]
fn the_buttons_on_the_node_tap_beside_what_is_bound() {
    let mut t = Tapped::new(&[]);
    let (tap, one) = (t.on_node(0), t.on_node(1));
    // Held and never let go, it is one tap.
    t.buttons.hold(tap, Holder::Editor, true);
    t.run(100);
    assert_eq!(t.get("bpm"), 120.0);
    t.buttons.hold(tap, Holder::Editor, false);
    t.run(200);
    // In turn on the node and on the button that is bound: 36 frames are 100 bpm.
    for k in 0..4 {
        if k % 2 == 0 {
            t.buttons.tap(tap, Holder::Editor)
        } else {
            t.press("/tap")
        }
        t.run(1);
        if k < 3 {
            t.run(35);
        }
    }
    assert!((t.get("bpm") - 100.0).abs() < 1e-9, "{}", t.get("bpm"));
    // The one counts while the bound button is held down.
    let bound = t.f.net.resolve(&"/one".parse().unwrap()).unwrap();
    t.buttons.hold(bound, Holder::Command, true);
    t.run(200);
    t.buttons.tap(one, Holder::Editor);
    t.run(1);
    assert_eq!((t.get("bar_beat"), t.get("downbeat")), (0.0, 1.0));
    assert!((t.get("bpm") - 100.0).abs() < 1e-9);
}

#[test]
fn two_presses_between_two_frames_are_two_rises() {
    let mut t = Tapped::new(&[]);
    let one = t.on_node(1);
    t.run(50);
    t.buttons.tap(one, Holder::Editor);
    t.buttons.tap(one, Holder::Editor);
    // The first puts the bar on frame 51, the second two frames later: 60 frames on, two beats are
    // over.
    t.run(63);
    assert!((t.get("bar") * 4.0 - 2.0).abs() < 1e-6, "{}", t.get("bar"));
}
