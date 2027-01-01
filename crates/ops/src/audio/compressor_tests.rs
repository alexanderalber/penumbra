//! `audio.compressor`: the static curve against its formula, attack and release times, steering
//! by a second sound of any rate, one gain for all channels, block independence, no clicks,
//! hostile input.

use penumbra_audio::Hub;
use penumbra_core::{Channel, Chans, Name};
use penumbra_graph::{Data, Op, Port};

use super::compressor::{COMPRESSOR, Settings, State, levels, reduction_of};
use super::oscillator::noise;
use super::tests::{F, connect, create, set};

const RATE: f64 = 48_000.0;

const PLAIN: Settings = Settings { threshold: -24.0, ratio: 4.0, attack: 0.01, release: 0.2, gain: 0.0 };

fn chans(rate: f64, channels: &[(&str, &[f64])]) -> Chans {
    let ch = |(n, s): &(&str, &[f64])| Channel { name: Name::new(n).unwrap(), samples: s.to_vec() };
    Chans::new(rate, channels.iter().map(ch).collect()).unwrap()
}

fn sine(amplitude: f64, hz: f64, n: usize) -> Vec<f64> {
    (0..n).map(|i| amplitude * (std::f64::consts::TAU * hz * i as f64 / RATE).sin()).collect()
}

fn amp(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

fn db(a: f64) -> f64 {
    20.0 * a.log10()
}

fn peak(x: &[f64]) -> f64 {
    x.iter().fold(0.0, |m, v| m.max(v.abs()))
}

/// `x` steered by itself.
fn alone(state: &mut State, x: &[f64], s: &Settings) -> (Vec<f64>, f64) {
    let (out, down) = state.run(&chans(RATE, &[("ch1", x)]), &levels([x].into_iter(), x.len()), s).unwrap();
    (out.channels()[0].samples.clone(), down)
}

/// A steady tone settles on the curve: outside the knee threshold + over / ratio, at the
/// threshold itself the knee's (1 - 1 / ratio) * knee / 8, below it unchanged.
#[test]
fn a_steady_tone_settles_on_the_curve() {
    for (level, want) in [(-40.0, -40.0), (-27.0, -27.0), (-24.0, -24.5625), (-20.0, -23.0), (0.0, -18.0)] {
        assert!((level - reduction_of(amp(level), -24.0, 4.0) - want).abs() < 1e-9, "{level}");
        let (y, down) = alone(&mut State::default(), &sine(amp(level), 1000.0, 96_000), &PLAIN);
        let got = db(peak(&y[90_000..]));
        // Between two crests of a wave the gain rises by a hair.
        assert!((got - want).abs() < 0.08, "{level} dB in: {got} dB out, want {want}");
        assert!((level - want - down).abs() < 0.08, "{down}");
    }
    let limiter = Settings { ratio: 100.0, gain: 6.0, ..PLAIN };
    let (y, _) = alone(&mut State::default(), &sine(1.0, 1000.0, 96_000), &limiter);
    assert!((db(peak(&y[90_000..])) - (-24.0 + 0.24 + 6.0)).abs() < 0.1);
    // Ratio 1 and full scale: the very same samples.
    let x = sine(1.0, 1000.0, 4800);
    assert_eq!(alone(&mut State::default(), &x, &Settings { ratio: 1.0, ..PLAIN }).0, x);
}

/// 63 % of the reduction after `attack`, 37 % left after `release`, whatever the threshold.
#[test]
fn attack_and_release_take_their_times() {
    let music = vec![0.1; 48_000];
    for (threshold, attack, release) in [(-24.0, 0.05, 0.3), (-60.0, 0.01, 0.1)] {
        let s = Settings { threshold, attack, release, ..PLAIN };
        let full = reduction_of(1.0, threshold, 4.0);
        let mut state = State::default();
        let mut after = |level: f64, seconds: f64| {
            let n = (seconds * RATE).round() as usize;
            state.run(&chans(RATE, &[("m", &music[..n])]), &vec![level; n], &s).unwrap().1 / full
        };
        let up = after(1.0, attack);
        assert!((up - 0.632).abs() < 0.002, "{up}");
        after(1.0, 0.9);
        // The attack's own smoothing comes on top.
        let left = after(0.0, release + attack);
        assert!((left - 0.368).abs() < 0.03, "{left}");
    }
}

/// The same samples and the same end, however the sound is cut.
#[test]
fn blocks_make_no_difference() {
    let x: Vec<f64> = (0..20_000).map(|i| noise(i, 3) * if i / 3000 % 2 == 0 { 1.0 } else { 0.01 }).collect();
    let whole = alone(&mut State::default(), &x, &PLAIN);
    for size in [1, 7, 735, 4096] {
        let mut state = State::default();
        let mut got = Vec::new();
        let mut down = 0.0;
        for b in x.chunks(size) {
            let (y, d) = alone(&mut state, b, &PLAIN);
            got.extend(y);
            down = d;
        }
        assert_eq!((got, down), whole, "blocks of {size}");
    }
}

/// One gain for both sides: their ratio stays.
#[test]
fn a_stereo_picture_does_not_wander() {
    let (l, r) = (sine(0.8, 500.0, 9600), sine(0.2, 500.0, 9600));
    let input = chans(RATE, &[("l", &l), ("r", &r)]);
    let (out, _) = State::default().run(&input, &levels([&l[..], &r[..]].into_iter(), 9600), &PLAIN).unwrap();
    for (a, b) in out.channels()[0].samples.iter().zip(&out.channels()[1].samples) {
        assert!((a - 4.0 * b).abs() < 1e-12);
    }
}

/// Params that jump every block: the gain moves no faster than the shortest attack, and it never
/// exceeds what `gain` says.
#[test]
fn jumping_params_do_not_click() {
    let mut state = State::default();
    let x = vec![0.5; 800];
    let mut all = Vec::new();
    for k in 0..60 {
        let odd = k % 2 == 1;
        let s = Settings {
            threshold: if odd { -60.0 } else { 0.0 },
            ratio: if odd { 20.0 } else { 1.5 },
            attack: 0.0,
            release: 0.0,
            gain: if odd { 0.0 } else { 6.0 },
        };
        all.extend(alone(&mut state, &x, &s).0);
    }
    let worst = all.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
    // 50 dB in a millisecond's time constant is steep, a jump would be the whole amplitude.
    assert!(worst < 0.12, "{worst}");
    assert!(peak(&all) <= 0.5 * amp(6.0) + 1e-12);
}

#[test]
fn hostile_input_stays_finite() {
    let bad = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, -1e300, 0.5, f64::MIN_POSITIVE];
    let hostile = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1e300, 1e300, 0.0];
    for v in hostile {
        let s = Settings { threshold: v, ratio: v, attack: v, release: v, gain: v };
        for rate in [1.0, 8000.0, 1e9] {
            let mut state = State::default();
            for _ in 0..3 {
                let l = levels([&bad[..]].into_iter(), bad.len());
                assert!(l.iter().all(|x| x.is_finite()));
                let (out, down) = state.run(&chans(rate, &[("ch1", &bad)]), &l, &s).unwrap();
                assert!(down.is_finite() && down >= 0.0);
                let y = &out.channels()[0].samples;
                assert!(y.iter().all(|x| x.is_finite() && x.abs() <= 1000.0 * amp(24.0)), "{v}: {y:?}");
            }
        }
    }
    // A level that is no number moves nothing.
    let (_, down) = State::default().run(&chans(RATE, &[("a", &[1.0])]), &[f64::NAN], &PLAIN).unwrap();
    assert!(down.is_finite());
    let none = Chans::empty(RATE).unwrap();
    assert!(State::default().run(&none, &[], &PLAIN).unwrap().0.channels().is_empty());
}

fn osc(path: &str, hz: f64, amplitude: f64, rate: i64) -> Vec<Op> {
    vec![
        create(path, "audio.oscillator"),
        set(&format!("{path}.frequency"), hz),
        set(&format!("{path}.amplitude"), amplitude),
        set(&format!("{path}.rate"), rate),
    ]
}

fn cook(f: &mut F, path: &str) -> [Option<Data>; 2] {
    let id = f.net.resolve(&path.parse().unwrap()).unwrap();
    f.cooker.cook(&f.net, f.clock.now(), &[id], &[]);
    [0, 1].map(|output| f.cooker.output(Port { node: id, output }).cloned())
}

fn meter(f: &mut F) -> (f64, f64) {
    let c = cook(f, "/c")[1].clone().unwrap();
    let c = c.get::<Chans>().unwrap();
    assert_eq!(c.len(), 1);
    (c.value(Some("factor")).unwrap(), c.value(Some("reduction")).unwrap())
}

/// The second sound pushes the first down, in step and at another rate; silent it leaves the
/// music alone although that is loud; unwired the music steers itself.
#[test]
fn a_second_sound_steers_the_first() {
    for rate in [48_000, 44_100] {
        let mut ops = osc("/music", 440.0, 0.5, 48_000);
        ops.extend(osc("/kick", 1000.0, 0.0, rate));
        ops.extend([create("/c", COMPRESSOR), connect("/music", "/c", 0), connect("/kick", "/c", 1)]);
        let mut f = F::new(&ops);
        let frames = |f: &mut F, n: usize| {
            for _ in 0..n {
                f.clock.advance(1);
                cook(f, "/c");
            }
        };
        frames(&mut f, 30);
        assert_eq!(meter(&mut f), (1.0, 0.0), "{rate}: silent");
        assert_eq!(f.block("/c"), f.block("/music"));
        f.edit(&[set("/kick.amplitude", 1.0)]);
        frames(&mut f, 30);
        let (factor, down) = meter(&mut f);
        assert!((down - 18.0).abs() < 0.2, "{rate}: {down}");
        assert!((db(factor) + down).abs() < 1e-9);
        assert!((db(peak(&f.block("/c")) / 0.5) + 18.0).abs() < 0.2);
        f.edit(&[set("/kick.amplitude", 0.0)]);
        frames(&mut f, 12);
        let (_, left) = meter(&mut f);
        assert!(left > 18.0 * 0.3 && left < 18.0 * 0.45, "{rate}: {left} after 0.2 s");
        f.edit(&[Op::Disconnect { to: "/c".parse().unwrap(), input: 1 }]);
        frames(&mut f, 60);
        let (_, own) = meter(&mut f);
        assert!((own - reduction_of(0.5, -24.0, 4.0)).abs() < 0.2, "{rate}: {own}");
        let id = f.net.resolve(&"/c".parse().unwrap()).unwrap();
        assert_eq!(f.cooker.status(id).and_then(|s| s.warning), None);
    }
}

/// A recook at the same tick starts from the block's start, also when the second sound is the one
/// that changed; edits there and back leave no trace.
#[test]
fn a_recook_at_the_same_tick_counts_once() {
    let ops = || {
        let mut ops = osc("/music", 440.0, 0.5, 48_000);
        ops.extend(osc("/kick", 100.0, 0.5, 48_000));
        ops.extend([create("/c", COMPRESSOR), connect("/music", "/c", 0), connect("/kick", "/c", 1)]);
        ops
    };
    let (mut f, mut reference) = (F::new(&ops()), F::new(&ops()));
    for k in 0..6 {
        f.clock.advance(1);
        reference.clock.advance(1);
        let want = reference.block("/c");
        assert_eq!(f.block("/c"), want);
        if k == 2 {
            f.edit(&[set("/c.threshold", -50.0)]);
            assert_ne!(f.block("/c"), want);
            f.edit(&[set("/c.threshold", -24.0)]);
            assert_eq!(f.block("/c"), want);
            f.edit(&[set("/kick.frequency", 3000.0)]);
            assert_ne!(f.block("/c"), want, "the new kick acts at once");
            f.edit(&[set("/kick.frequency", 100.0)]);
            let back = f.block("/c");
            let off = back.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            assert!(off < 1e-12, "{off}");
        }
    }
}

/// A device that delivered nothing hands on the last block, whatever the params do; without a
/// sound on a wired second input nothing steers.
#[test]
fn a_device_block_is_turned_down_once() {
    let mut f = F::new(&[
        create("/in", "audio.device_in"),
        set("/in.device", "test"),
        create("/voice", "audio.device_in"),
        set("/voice.device", "voice"),
        create("/c", COMPRESSOR),
        connect("/in", "/c", 0),
        connect("/voice", "/c", 1),
    ]);
    f.cooker.provide(Hub::new());
    let hub = f.cooker.resource::<Hub>().unwrap().clone();
    hub.feed("test", 48_000, 1, &[0.0; 16]).unwrap();
    f.clock.advance(1);
    cook(&mut f, "/c");
    hub.feed("test", 48_000, 1, &[1.0; 1000]).unwrap();
    f.clock.advance(1);
    let first = cook(&mut f, "/c")[0].clone().unwrap();
    assert_eq!(first.get::<Chans>().unwrap().channels()[0].samples, vec![1.0; 1000]);
    f.clock.advance(1);
    f.edit(&[set("/c.gain", 6.0)]);
    assert!(cook(&mut f, "/c")[0].clone().unwrap().same(&first));
    // Nothing on the first input.
    let mut f = F::new(&[create("/c", COMPRESSOR)]);
    assert!(f.cook("/c").unwrap_err().contains("connect sound to in"));
}
