//! `chan.audio_waveform` in a network: the newest samples, the standing picture, the layouts,
//! the block contract.

use penumbra_audio::Hub;
use penumbra_core::{Chans, Name};
use penumbra_graph::{Data, Op, Port};

use super::tests::{F, connect, create, set};
use super::waveform::WAVEFORM;

fn tone(path: &str, hz: f64, name: &str) -> Vec<Op> {
    vec![
        create(path, "audio.oscillator"),
        set(&format!("{path}.frequency"), hz),
        set(&format!("{path}.amplitude"), 0.5),
        set(&format!("{path}.name"), name),
    ]
}

fn data(f: &mut F, path: &str) -> Option<Data> {
    let id = f.net.resolve(&path.parse().unwrap()).unwrap();
    f.cooker.cook(&f.net, f.clock.now(), &[id], &[]);
    f.cooker.output(Port { node: id, output: 0 }).cloned()
}

fn wave(f: &mut F) -> Chans {
    data(f, "/w").unwrap().get::<Chans>().unwrap().clone()
}

fn channel<'a>(c: &'a Chans, name: &str) -> &'a [f64] {
    &c.get(name).unwrap().samples
}

fn error(f: &mut F) -> String {
    data(f, "/w");
    let id = f.net.resolve(&"/w".parse().unwrap()).unwrap();
    f.cooker.status(id).and_then(|s| s.error).unwrap_or_default()
}

/// Without `steady` it is the sound's last samples across blocks, with silence before the first;
/// with it a tone shows the same picture in every frame.
#[test]
fn a_tone_stands_still_when_steady_and_runs_when_not() {
    let mut ops = tone("/o", 437.0, "ch1");
    ops.extend([create("/w", WAVEFORM), set("/w.steady", false), connect("/o", "/w", 0)]);
    let mut f = F::new(&ops);
    let mut heard = f.block("/o");
    let c = wave(&mut f);
    assert_eq!((c.len(), c.rate()), (1024, 48_000.0));
    assert!(channel(&c, "ch1")[..224].iter().all(|v| *v == 0.0));
    assert_eq!(channel(&c, "ch1")[224..], heard[..]);
    for _ in 0..10 {
        f.clock.advance(1);
        heard.extend(f.block("/o"));
        let c = wave(&mut f);
        assert_eq!(channel(&c, "ch1"), &heard[heard.len() - 1024..]);
    }
    f.edit(&[set("/w.steady", true)]);
    let step = 0.5 * std::f64::consts::TAU * 437.0 / 48_000.0;
    let first = wave(&mut f);
    let first = channel(&first, "ch1");
    assert!(first[0] >= 0.0 && first[0] <= step && first[1] > first[0], "{:?}", &first[..2]);
    for _ in 0..30 {
        f.clock.advance(1);
        let c = wave(&mut f);
        // The crossing falls between two samples: at most one step apart.
        for (a, b) in channel(&c, "ch1").iter().zip(first) {
            assert!((a - b).abs() <= step * 1.001, "{a} {b}");
        }
    }
}

#[test]
fn the_layouts_name_the_channels_for_points() {
    let mut ops = tone("/l", 200.0, "left");
    ops.extend([
        create("/w", WAVEFORM),
        set("/w.length", 256),
        set("/w.layout", "line"),
        connect("/l", "/w", 0),
    ]);
    let mut f = F::new(&ops);
    for _ in 0..3 {
        f.clock.advance(1);
        wave(&mut f);
    }
    let c = wave(&mut f);
    assert_eq!(c.names().map(Name::as_str).collect::<Vec<_>>(), ["x", "z"]);
    let x = channel(&c, "x");
    assert_eq!((x[0], x[255], c.len()), (-1.0, 1.0, 256));
    assert!(x.windows(2).all(|p| p[1] > p[0]));
    f.edit(&[set("/w.layout", "channels")]);
    let plain = wave(&mut f);
    assert_eq!(channel(&plain, "left"), channel(&c, "z"));
    f.edit(&[set("/w.channel", "right")]);
    let e = error(&mut f);
    assert!(e.contains("no channel `right`") && e.contains("left"), "{e}");
    // One channel as a figure: both ways the same, with a warning.
    f.edit(&[set("/w.layout", "figure"), set("/w.channel", "")]);
    let c = wave(&mut f);
    assert_eq!(channel(&c, "x"), channel(&c, "z"));
    let id = f.net.resolve(&"/w".parse().unwrap()).unwrap();
    assert!(f.cooker.status(id).and_then(|s| s.warning).is_some_and(|w| w.contains("two sound channels")));
}

/// A device's two channels as a figure and mixed as a line; a block that did not change counts
/// once, whatever the params do meanwhile, and a device that stops keeps its picture.
#[test]
fn a_device_block_counts_once_and_the_picture_stays() {
    let mut f = F::new(&[
        create("/in", "audio.device_in"),
        set("/in.device", "test"),
        create("/w", WAVEFORM),
        set("/w.length", 8),
        set("/w.steady", false),
        connect("/in", "/w", 0),
    ]);
    f.cooker.provide(Hub::new());
    let hub = f.cooker.resource::<Hub>().unwrap().clone();
    hub.feed("test", 44_100, 2, &[0.0; 16]).unwrap();
    data(&mut f, "/w");
    let feed = |values: &[f32]| hub.feed("test", 44_100, 2, values).unwrap();
    feed(&[0.1, -0.1, 0.2, -0.2, 0.3, -0.3]);
    f.clock.advance(1);
    let near = |got: &[f64], want: &[f64]| {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?} {want:?}");
    };
    let c = wave(&mut f);
    near(channel(&c, "ch1"), &[0.0, 0.0, 0.0, 0.0, 0.0, 0.1, 0.2, 0.3]);
    for layout in ["figure", "line", "channels"] {
        f.clock.advance(1);
        f.edit(&[set("/w.layout", layout)]);
        let c = wave(&mut f);
        match layout {
            "figure" => {
                near(channel(&c, "x"), &[0.0, 0.0, 0.0, 0.0, 0.0, 0.1, 0.2, 0.3]);
                near(channel(&c, "z"), &[0.0, 0.0, 0.0, 0.0, 0.0, -0.1, -0.2, -0.3]);
            }
            "line" => near(channel(&c, "z"), &[0.0; 8]),
            _ => near(channel(&c, "ch2"), &[0.0, 0.0, 0.0, 0.0, 0.0, -0.1, -0.2, -0.3]),
        }
    }
    feed(&[0.4, -0.4, 0.5, -0.5]);
    f.clock.advance(1);
    near(channel(&wave(&mut f), "ch1"), &[0.0, 0.0, 0.0, 0.1, 0.2, 0.3, 0.4, 0.5]);
    // Another rate starts over. The device's first block at it is lost on the way.
    hub.feed("test", 48_000, 2, &[0.0; 16]).unwrap();
    f.clock.advance(1);
    data(&mut f, "/w");
    hub.feed("test", 48_000, 2, &[0.7, 0.7]).unwrap();
    f.clock.advance(1);
    let c = wave(&mut f);
    assert_eq!(c.rate(), 48_000.0);
    near(channel(&c, "ch1"), &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.7]);
}

/// Another sound of the same name starts over; hostile lengths are held; nothing wired says so.
#[test]
fn another_wire_starts_over_and_lengths_are_held() {
    let mut ops = tone("/a", 440.0, "ch1");
    ops.extend(tone("/b", 0.0, "ch1"));
    ops.extend([create("/w", WAVEFORM), connect("/a", "/w", 0)]);
    let mut f = F::new(&ops);
    f.clock.advance(1);
    assert!(channel(&wave(&mut f), "ch1").iter().any(|v| v.abs() > 0.4));
    f.edit(&[connect("/b", "/w", 0)]);
    assert!(channel(&wave(&mut f), "ch1").iter().all(|v| *v == 0.0));
    for (asked, len) in [(-5_i64, 2), (0, 2), (1 << 40, super::waveform::MAX_LENGTH)] {
        // Set past the clamp, as a file from elsewhere may.
        f.edit(&[set("/w.length", asked)]);
        for steady in [true, false] {
            f.edit(&[set("/w.steady", steady), set("/w.layout", "line")]);
            assert_eq!(wave(&mut f).len(), len);
        }
    }
    let mut f = F::new(&[create("/w", WAVEFORM)]);
    assert!(error(&mut f).contains("connect sound"));
}
