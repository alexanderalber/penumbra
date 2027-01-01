//! `chan.range`, `chan.count`, `chan.switch`, `chan.analyze` and `chan.delay` in a network.

use super::tests::{F, connect, create, set};
use penumbra_core::{Chans, ParamPath, Value};
use penumbra_graph::Op;

fn bind(param: &str, component: Option<u8>, from: &str) -> Op {
    Op::Bind {
        param: ParamPath::parse(param).unwrap(),
        component,
        from: from.parse().unwrap(),
        channel: None,
        cell: None,
        format: None,
        from_param: None,
    }
}

fn values(c: &Chans) -> Vec<(&str, f64)> {
    c.channels().iter().map(|c| (c.name.as_str(), c.value())).collect()
}

impl F {
    /// Sets constant `/c` to `x`, cooks `path` and moves one frame on.
    fn frame(&mut self, x: f64, path: &str) -> f64 {
        self.edit(&[set("/c.value0", x)]);
        let v = self.value(path);
        self.clock.advance(1);
        v
    }
}

#[test]
fn range_converts_each_channel_with_a_bound_end() {
    let mut f = F::new(&[
        create("/c", "chan.constant"),
        set("/c.rows", 2_i64),
        set("/c.value0", 0.5),
        set("/c.value1", 3.0),
        create("/hi", "chan.constant"),
        set("/hi.value0", 80.0),
        create("/r", "chan.range"),
        connect("/c", "/r", 0),
        set("/r.to", Value::Vec2([20.0, 0.0])),
        bind("/r.to", Some(1), "/hi"),
    ]);
    assert_eq!(values(&f.chans("/r")), [("chan0", 50.0), ("chan1", 200.0)]);
    f.edit(&[set("/r.clamp", true), set("/r.curve", "ease_in")]);
    assert_eq!(values(&f.chans("/r")), [("chan0", 35.0), ("chan1", 80.0)]);
    f.edit(&[set("/r.from", Value::Vec2([2.0, 2.0]))]);
    assert_eq!(values(&f.chans("/r")), [("chan0", 20.0), ("chan1", 80.0)]);
}

fn counter(ops: &[Op]) -> F {
    let mut base = vec![create("/c", "chan.constant"), create("/n", "chan.count"), connect("/c", "/n", 0)];
    base.extend_from_slice(ops);
    F::new(&base)
}

#[test]
fn count_takes_each_press_once() {
    let mut f = counter(&[set("/n.hysteresis", 0.2)]);
    // Up at the start is no rise. A press held for three frames counts once, a trembling level
    // counts again only from below 0.3.
    let input = [1.0, 0.0, 1.0, 1.0, 1.0, 0.0, 1.0, 0.4, 0.6, 0.31, 0.6, 0.3, 0.6];
    let seen: Vec<f64> = input.iter().map(|&x| f.frame(x, "/n")).collect();
    assert_eq!(seen, [0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 3.0]);
    // Cooked again within a frame.
    f.edit(&[set("/c.value0", 0.0)]);
    f.value("/n");
    f.edit(&[set("/c.value0", 1.0)]);
    assert_eq!([f.value("/n"), f.value("/n")], [4.0, 4.0]);
    // A press during `reset` does not count, nor does one that is still held when it ends.
    f.edit(&[set("/n.reset", true)]);
    assert_eq!([0.0, 1.0, 0.0, 1.0].map(|x| f.frame(x, "/n")), [0.0; 4]);
    f.edit(&[set("/n.reset", false)]);
    assert_eq!([1.0, 0.0, 1.0].map(|x| f.frame(x, "/n")), [0.0, 0.0, 1.0]);
    // A seek back starts over.
    f.clock.seek(0);
    assert_eq!([1.0, 0.0, 1.0].map(|x| f.frame(x, "/n")), [0.0, 0.0, 1.0]);
}

#[test]
fn count_loops_or_stops_at_max() {
    let presses = |f: &mut F, n: usize| -> Vec<f64> {
        (0..n).map(|_| [f.frame(0.0, "/n"), f.frame(1.0, "/n")][1]).collect()
    };
    let mut f = counter(&[set("/n.limit", "loop"), set("/n.max", 2_i64)]);
    assert_eq!(presses(&mut f, 7), [1.0, 2.0, 0.0, 1.0, 2.0, 0.0, 1.0]);
    let mut f = counter(&[set("/n.limit", "clamp"), set("/n.max", 2_i64)]);
    assert_eq!(presses(&mut f, 4), [1.0, 2.0, 2.0, 2.0]);
    // A lower `max` holds at once; without a limit the count goes on from there.
    f.edit(&[set("/n.max", 1_i64)]);
    assert_eq!(f.value("/n"), 1.0);
    f.edit(&[set("/n.limit", "none")]);
    assert_eq!(presses(&mut f, 2), [2.0, 3.0]);
}

#[test]
fn count_sees_a_press_while_nothing_shows_it() {
    let mut f = counter(&[create("/other", "chan.constant")]);
    for x in [0.0, 1.0, 0.0, 1.0, 0.0] {
        f.frame(x, "/other");
    }
    assert_eq!(f.value("/n"), 2.0);
}

#[test]
fn count_watches_the_newest_sample_of_a_trail() {
    // The trail's samples fall differently between the frames in each round.
    for lead in 0..6 {
        let mut f = F::new(&[
            create("/c", "chan.constant"),
            create("/t", "chan.trail"),
            set("/t.length", 1.0),
            set("/t.rate", 100.0),
            create("/n", "chan.count"),
            connect("/c", "/t", 0),
            connect("/t", "/n", 0),
        ]);
        for _ in 0..lead {
            f.frame(0.0, "/n");
        }
        assert_eq!([0.0, 1.0, 1.0, 0.0, 0.0, 1.0].map(|x| f.frame(x, "/n")).last(), Some(&2.0), "{lead}");
        // A trail that stands still brings nothing new, whatever its last samples are.
        f.edit(&[set("/t.active", false)]);
        for _ in 0..120 {
            assert_eq!(f.frame(1.0, "/n"), 2.0, "{lead}");
        }
        assert_eq!(f.chans("/n").len(), 1);
    }
}

#[test]
fn count_goes_on_after_a_crash_restart() {
    let mut f = counter(&[set("/n.limit", "loop"), set("/n.max", 4_i64)]);
    let id = f.net.resolve(&"/n".parse().unwrap()).unwrap();
    let place = |f: &F| f.cooker.show_places().into_iter().find(|(n, _)| *n == id).map(|(_, p)| p);
    f.frame(0.0, "/n");
    assert_eq!(place(&f), None, "nothing counted, nothing to keep");
    for x in [1.0, 0.0, 1.0, 0.0, 1.0] {
        f.frame(x, "/n");
    }
    let kept = place(&f).unwrap();
    // A key still down after the restart is no press.
    let mut g = counter(&[set("/n.limit", "loop"), set("/n.max", 4_i64)]);
    g.cooker.restore_show_place(id, kept.clone()).unwrap();
    assert_eq!([1.0, 0.0, 1.0, 0.0, 1.0].map(|x| g.frame(x, "/n")), [3.0, 3.0, 4.0, 4.0, 0.0]);
    // A channel that comes later (a phone that connects again) finds its count.
    let mut g = counter(&[set("/c.name0", "other")]);
    g.cooker.restore_show_place(id, kept.clone()).unwrap();
    assert_eq!(g.frame(0.0, "/n"), 0.0);
    assert_eq!(place(&g), Some(kept.clone()), "kept for the next restart");
    g.edit(&[set("/c.name0", "chan0")]);
    assert_eq!([0.0, 1.0].map(|x| g.frame(x, "/n")), [3.0, 4.0]);
    for bad in ["", "[]", "{\"chan0\": -1}", "{\"chan0\": 1.5}", "{\"a b/\": 1}"] {
        assert!(g.cooker.restore_show_place(id, bad.to_string()).is_err(), "{bad}");
    }
    // A reset forgets it.
    g.cooker.restore_show_place(id, kept).unwrap();
    g.edit(&[set("/n.reset", true)]);
    g.frame(0.0, "/n");
    assert_eq!(place(&g), None);
}

#[test]
fn switch_picks_and_fades() {
    let mut f = F::new(&[
        create("/a", "chan.constant"),
        set("/a.value0", 1.0),
        create("/b", "chan.constant"),
        set("/b.name0", "other"),
        set("/b.value0", 3.0),
        create("/s", "chan.switch"),
        connect("/a", "/s", 0),
        connect("/b", "/s", 3),
    ]);
    let mut at = |index: f64, blend: bool| {
        f.edit(&[set("/s.index", index), set("/s.blend", blend)]);
        let c = f.chans("/s");
        (c.names().next().unwrap().to_string(), c.value(None).unwrap())
    };
    assert_eq!(at(0.75, false), ("chan0".into(), 1.0));
    assert_eq!(at(0.75, true), ("chan0".into(), 2.5));
    for index in [1.0, 1.5, 9.0] {
        assert_eq!(at(index, true), ("other".into(), 3.0));
    }
    assert_eq!(at(-2.0, true), ("chan0".into(), 1.0));
}

#[test]
fn analyze_measures_channels_and_samples() {
    let mut f = F::new(&[
        create("/c", "chan.constant"),
        set("/c.rows", 3_i64),
        set("/c.value0", 3.0),
        set("/c.value1", 4.0),
        create("/t", "chan.trail"),
        create("/m", "chan.analyze"),
        connect("/c", "/t", 0),
        connect("/t", "/m", 0),
        set("/m.measure", "length"),
    ]);
    f.value("/m");
    f.edit(&[set("/c.value0", 0.0)]);
    f.clock.advance(1);
    // Sample by sample over the channels, then over the two samples of each.
    assert_eq!(f.chans("/m").get("value").unwrap().samples, [5.0, 4.0]);
    f.edit(&[set("/m.measure", "mean"), set("/m.over", "samples")]);
    assert_eq!(values(&f.chans("/m")), [("chan0", 1.5), ("chan1", 4.0), ("chan2", 0.0)]);
    f.edit(&[set("/m.measure", "max_index"), set("/m.over", "channels")]);
    assert_eq!(f.value("/m"), 1.0);
}

fn delayed(seconds: f64) -> F {
    F::new(&[
        create("/c", "chan.constant"),
        create("/d", "chan.delay"),
        connect("/c", "/d", 0),
        set("/d.delay", seconds),
    ])
}

#[test]
fn delay_gives_the_input_back_later() {
    let mut f = delayed(0.1);
    let input: Vec<f64> = (0..60).map(|k| f64::from(k + 1)).collect();
    let seen: Vec<f64> = input.iter().map(|&x| f.frame(x, "/d")).collect();
    // The first value until the time has passed, then six frames late.
    let want: Vec<f64> = (0..60).map(|k: i32| f64::from((k - 6).max(0) + 1)).collect();
    assert_eq!(seen, want);
    // Cooked twice in a frame it gives the same.
    assert_eq!(f.value("/d"), f.value("/d"));
    // A seek back starts over; no delay passes the input on.
    f.clock.seek(0);
    assert_eq!([7.0, 8.0].map(|x| f.frame(x, "/d")), [7.0, 7.0]);
    f.edit(&[set("/d.delay", 0.0)]);
    assert_eq!([9.0, 10.0].map(|x| f.frame(x, "/d")), [9.0, 10.0]);
}

#[test]
fn delay_loses_no_one_frame_press() {
    // Presses of one frame, twenty frames apart. Frames cooked unevenly, and a time that swings.
    for swing in [0.0, 0.15] {
        let mut f = delayed(0.25);
        let steps = [1_u64, 1, 2, 1, 3, 1, 1];
        let (mut frame, mut rises, mut presses, mut was) = (0_u64, 0, 0, 0.0);
        for k in 0..900_usize {
            // The press falls on a frame that cooks, the last one early enough to come out.
            let step = steps[k % steps.len()];
            let x = if k % 20 == 10 && k < 880 { 1.0 } else { 0.0 };
            presses += i32::from(x == 1.0);
            let delay = 0.25 + swing * (frame as f64 / 60.0 * 2.0).sin();
            f.edit(&[set("/c.value0", x), set("/d.delay", delay)]);
            let v = f.value("/d");
            assert!(v == 0.0 || v == 1.0, "a press comes out whole");
            rises += i32::from(v == 1.0 && was == 0.0);
            was = v;
            f.clock.advance(step);
            frame += step;
        }
        assert_eq!((presses, rises), (44, 44), "swing {swing}");
    }
}

#[test]
fn delay_follows_a_time_that_changes_without_jumps() {
    // A ramp of one per second and a time that swings between 0.2 and 1 s: the output never moves
    // faster than both together, and always is the input at that time to within a frame.
    let mut f = delayed(1.0);
    let mut before: Option<f64> = None;
    for k in 0..600 {
        let t = f64::from(k) / 60.0;
        let delay = 0.6 + 0.4 * (t * 1.5).cos();
        f.edit(&[set("/d.delay", delay)]);
        let v = f.frame(t, "/d");
        if t > 1.1 {
            assert!((v - (t - delay)).abs() <= 1.01 / 60.0, "{t}: {v}");
            assert!((v - before.unwrap()).abs() <= 3.01 / 60.0, "{t}");
        }
        before = Some(v);
    }
    // Back to a longer time it had before: the values are still there.
    f.edit(&[set("/d.delay", 1.0)]);
    assert!((f.frame(10.0, "/d") - 9.0).abs() <= 1.01 / 60.0);
    // Any time at all is safe.
    for delay in [f64::NAN, f64::INFINITY, -1.0, 1e300, 0.0] {
        f.net.apply(&crate::builtin_types().unwrap(), &[set("/d.delay", delay)]).ok().inspect(|a| {
            f.net = std::sync::Arc::new(a.network.clone());
        });
        assert!(f.frame(1.0, "/d").is_finite());
    }
}

#[test]
fn delay_starts_over_after_a_rest_longer_than_itself() {
    let mut f = delayed(1.0);
    for k in 0..120 {
        f.frame(f64::from(k), "/d");
    }
    // Not read for 5 s: what it kept is long over.
    f.clock.advance(300);
    for _ in 0..60 {
        assert_eq!(f.frame(7.0, "/d"), 7.0);
    }
    // A shorter rest keeps what is still to come.
    let mut f = delayed(3.0);
    for k in 0..240 {
        f.frame(f64::from(k), "/d");
    }
    f.clock.advance(60);
    assert_eq!(f.frame(500.0, "/d"), 120.0);
}

#[test]
fn delay_keeps_a_trail_as_it_is() {
    let mut f = F::new(&[
        create("/lfo", "chan.lfo"),
        create("/t", "chan.trail"),
        set("/t.length", 0.5),
        create("/d", "chan.delay"),
        connect("/lfo", "/t", 0),
        connect("/t", "/d", 0),
        set("/d.delay", 0.5),
    ]);
    let mut trails = Vec::new();
    for k in 0..90 {
        let late = f.chans("/d");
        trails.push(f.chans("/t"));
        assert_eq!(late, trails[(k as usize).saturating_sub(30)], "frame {k}");
        f.clock.advance(1);
    }
}

#[test]
fn delay_shortens_when_too_much_would_stay() {
    // 60 000 samples per frame: 140 frames fit, 2.3 s.
    let mut f = F::new(&[
        create("/lfo", "chan.lfo"),
        create("/t", "chan.trail"),
        set("/t.length", 60.0),
        set("/t.rate", 1000.0),
        create("/d", "chan.delay"),
        connect("/lfo", "/t", 0),
        connect("/t", "/d", 0),
        set("/d.delay", 5.0),
    ]);
    // Fills the trail in one step.
    f.value("/d");
    f.clock.advance(60 * 61);
    let id = f.net.resolve(&"/d".parse().unwrap()).unwrap();
    for _ in 0..200 {
        f.value("/d");
        f.clock.advance(1);
    }
    let warning = f.cooker.status(id).unwrap().warning.unwrap();
    assert!(warning.contains("5.0 s") && warning.contains("2.3 s late"), "{warning}");
    f.edit(&[set("/d.delay", 1.0)]);
    f.value("/d");
    assert_eq!(f.cooker.status(id).unwrap().warning, None);
}
