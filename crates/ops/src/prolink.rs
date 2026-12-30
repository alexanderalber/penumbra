//! **`chan.prolink_in`**: the tempo, beat and bar of Pioneer and AlphaTheta DJ gear on the LAN
//! (Pro DJ Link), with the same channels as `chan.beat_analysis` and a MIDI clock in
//! `chan.midi_in`, so a patch made for one takes the other.
//!
//! The node follows one device: the tempo master by default, or a player by number. The beat
//! comes from the players' own beat packets, so it holds through breaks without a kick and
//! needs no listening. Channels per player say which play, which is master and which is on
//! air. The listeners belong to the engine's [`Link`]; the node holds a reader while it
//! exists.

use std::sync::Arc;
use std::time::{Duration, Instant};

use penumbra_core::{Channel, Chans, Error, Name, ParamSpec, Table};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator,
};
use penumbra_prolink::link::{DEFAULT_NUMBER, Reader};
use penumbra_prolink::{Kind, Link, Why, choose, follow};

/// Kind of the Pro DJ Link node.
pub const PROLINK_IN: &str = "chan.prolink_in";

/// Beats in a Pro DJ Link bar: the players count 1 to 4.
const PER_BAR: f64 = 4.0;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            PROLINK_IN,
            "Reads tempo, beat and bar over Pro DJ Link. Follow Pioneer or AlphaTheta players and mixers on the network, including CDJs, XDJs and DJM mixers.",
        )
        .block(penumbra_graph::Block::In)
        .param(ParamSpec::int("player", 0).clamp(0.0, 64.0).range(0.0, 6.0).doc(
            "The device to follow: 0 is the tempo master, 1 to 6 a player by the number on its screen, 33 a mixer",
        ))
        .param(
            ParamSpec::float("offset", 0.0)
                .clamp(-5000.0, 5000.0)
                .range(-200.0, 200.0)
                .doc("Milliseconds to move beat and bar ahead by, to make up for the projector's delay. Negative values move them later"),
        )
        .param(ParamSpec::bool("join", true).doc(
            "Announce this computer to the players as a device of its own, so they send which plays, which is master and which is on air. Off: only listen; the beat still comes, and the master is guessed",
        ))
        .param(
            ParamSpec::int("number", i64::from(DEFAULT_NUMBER))
                .clamp(1.0, 32.0)
                .range(1.0, 16.0)
                .more()
                .doc("The device number this computer announces with join on. Take one no player or mixer uses: players have 1 to 6"),
        )
        .output("out", DataKind::Chan)
        .output("devices", DataKind::Table)
        .describe_output(
            "out",
            "Channels to bind: bpm (with the pitch in), beat and bar rise from 0 to 1, tick is 1 in the frame a beat begins, bar_beat counts the beats in the bar from 0, beats since the device's first beat; playing, on_air, pitch (percent), track_bpm of the device followed, following (its number, 0 for none), linked (1 while its beats come). Per player n: pn_playing, pn_master, pn_on_air, pn_bpm",
        )
        .describe_output("devices", "Every device heard: number, name, kind, address, playing, master, on air, bpm"),
        || Box::new(ProlinkIn::default()) as Box<dyn Operator>,
    ))?;
    Ok(())
}

#[derive(Default)]
struct ProlinkIn {
    reader: Option<Reader>,
    /// The device followed and its whole beat at the last frame, for `tick`, and the `tick` it gave.
    last_beat: Option<(u8, i64)>,
    tick: bool,
    /// When the node first saw no device, for the hint.
    since: Option<Instant>,
}

fn fract(x: f64) -> f64 {
    x - x.floor()
}

fn flag(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

impl Operator for ProlinkIn {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let link = cx
            .resource::<Link>()
            .ok_or_else(|| CookError::failed("Pro DJ Link is not available in this process"))?;
        let join = if cx.bool("join")? {
            Some(u8::try_from(cx.int("number")?.clamp(1, 32)).unwrap_or(DEFAULT_NUMBER))
        } else {
            None
        };
        if self.reader.is_none() {
            let waker = cx.waker();
            let r = link
                .reader(cx.def().name.as_str(), join, Arc::new(move || waker.wake()))
                .map_err(CookError::failed)?;
            self.reader = Some(r);
        }
        let Some(reader) = &self.reader else { return Ok(Cooked::Outputs(Vec::new())) };
        reader.set_join(join);
        let player = u8::try_from(cx.int("player")?.clamp(0, 64)).unwrap_or(0);
        let offset = cx.float("offset")?.clamp(-5000.0, 5000.0) / 1000.0;
        let now = Instant::now();
        let reading = reader.read(now);

        let mut warnings = Vec::new();
        let closed: Vec<String> = reading.ports.iter().filter_map(|p| p.error.clone()).collect();
        if !closed.is_empty() && reading.ports.iter().all(|p| !p.open) && reading.devices.is_empty() {
            return Err(CookError::failed(closed.join("; ")));
        }
        warnings.extend(closed);
        if let Some(p) = &reading.join.problem {
            warnings.push(p.clone());
        }
        if reading.devices.is_empty() {
            let since = *self.since.get_or_insert(now);
            if now.saturating_duration_since(since) > Duration::from_secs(3) {
                warnings.push(
                    "no Pro DJ Link device heard: connect this computer to the players' network (LAN cable to the mixer, the players' switch or the LINK port), and turn on the players; prolink.simulate tries it without".to_string(),
                );
            } else {
                // Look again once the hint is due.
                cx.waker().wake();
            }
        } else {
            self.since = None;
        }

        let chosen = choose(&reading.seen, player, now);
        if player != 0 && chosen.is_none() && !reading.devices.is_empty() {
            warnings.push(format!("no device {player} on the network"));
        }
        let number = chosen.map_or(0, |(n, _)| n);
        if let Some((_, Why::Longest)) = chosen {
            let note = if join.is_some() {
                "no device says which is the tempo master; following the player that plays longest"
            } else {
                "following the player that plays longest; with join on, the players say which is master"
            };
            warnings.push(note.to_string());
        }
        let f = follow(&reading.seen, number, now, offset);
        // `as`: a beat count far below 2^63.
        let whole = f.beats.floor() as i64;
        // A beat that begins between two frames ticks in the next one, also when a read over the
        // control channel cooks the node before it. Such a read repeats the frame's tick only
        // while the node follows the same device.
        let same = self.last_beat.is_some_and(|(n, _)| n == number);
        if cx.frames_since_visit() != Some(0) || !same {
            self.tick = f.beating && self.last_beat.is_some_and(|(n, b)| n == number && whole > b);
            self.last_beat = Some((number, whole));
        }
        let tick = self.tick;
        let bar = (f64::from(f.bar_beat) + fract(f.beats)) / PER_BAR;

        let mut values: Vec<(String, f64)> = vec![
            ("bpm".into(), f.bpm),
            ("beat".into(), if f.beating { fract(f.beats) } else { 0.0 }),
            ("tick".into(), flag(tick)),
            ("bar".into(), if f.beating { bar } else { 0.0 }),
            ("bar_beat".into(), f64::from(f.bar_beat)),
            ("beats".into(), f.beats),
            ("playing".into(), flag(f.playing)),
            ("on_air".into(), flag(f.on_air)),
            ("pitch".into(), f.pitch),
            ("track_bpm".into(), f.track_bpm),
            ("following".into(), f64::from(number)),
            ("linked".into(), flag(f.beating)),
        ];
        for d in reading.devices.iter().filter(|d| d.kind == Kind::Player) {
            let n = d.number;
            values.push((format!("p{n}_playing"), flag(d.playing)));
            values.push((format!("p{n}_master"), flag(d.master)));
            values.push((format!("p{n}_on_air"), flag(d.on_air)));
            values.push((format!("p{n}_bpm"), d.bpm));
        }
        let mut channels = Vec::with_capacity(values.len());
        for (name, v) in values {
            channels.push(Channel {
                name: Name::new(&name)?,
                samples: vec![if v.is_finite() { v } else { 0.0 }],
            });
        }

        let mut rows: Vec<Vec<String>> = vec![
            ["number", "name", "kind", "address", "playing", "master", "on_air", "bpm", "status"]
                .iter()
                .map(ToString::to_string)
                .collect(),
        ];
        for d in &reading.devices {
            let kind = match d.kind {
                Kind::Player => "player",
                Kind::Mixer => "mixer",
                Kind::Computer => "computer",
            };
            rows.push(vec![
                d.number.to_string(),
                d.name.clone(),
                if d.simulated { format!("{kind} (simulated)") } else { kind.to_string() },
                d.address.clone().unwrap_or_default(),
                u8::from(d.playing).to_string(),
                u8::from(d.master).to_string(),
                u8::from(d.on_air).to_string(),
                format!("{:.2}", d.bpm),
                u8::from(d.status).to_string(),
            ]);
        }

        // The beat glides between packets, and `tick` falls again at the next frame.
        if f.beating || tick || reading.devices.iter().any(|d| d.beating) {
            cx.waker().wake();
        }
        if !warnings.is_empty() {
            cx.warn(warnings.join("; "));
        }
        let chans = Chans::new(cx.rate().as_f64(), channels)?;
        Ok(Cooked::Outputs(vec![
            Data::new(DataKind::Chan, chans),
            Data::new(DataKind::Table, Table::new(rows)?),
        ]))
    }
}
