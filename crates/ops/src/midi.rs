//! MIDI nodes.
//!
//! - **`chan.midi_in`** reads a MIDI controller (a device by a part of its name, or every
//!   input) and makes every control it moved a channel holding its latest value: `cc_1_7` for
//!   control change 7 on MIDI channel 1 (0 to 1), `note_1_36` for a key or pad (1 while held;
//!   a tap shorter than a frame still shows for one frame) with `note_1_36_vel` its velocity,
//!   `bend_1` (-1 to 1), `pressure_1`, `program_1`. MIDI clock from the device becomes a tempo
//!   with the same channels as `chan.beat_analysis` (`bpm`, `beat`, `tick`, `bar`,
//!   `bar_beat`), plus `beats`, `playing` and `clock`. Learn binds a param to the next control
//!   moved (the engine does that, through the OSC hub). The node recooks when something
//!   arrives, and every frame while the clock plays. An unplugged device keeps its values, and
//!   one that comes back under another name takes its controls over as they move.
//! - **`out.midi`** sends its input's channels to a device, named as `chan.midi_in` makes
//!   them (`cc_1_7`, `note_1_36`; `cc_7` and `note_36` on the node's `channel`): pad lights,
//!   motor faders, another program. Only what changed is sent, and everything again when the
//!   device is opened anew. A note whose channel is gone from the input goes off. With `clock` it
//!   also sends MIDI clock, start and stop, following the beat channels among its input
//!   ([`penumbra_midi::clock_out`]).
//!
//! The devices belong to the engine's [`Hub`], which opens what [`wants`] lists after every
//! change of the network.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use penumbra_core::chan::MAX_CHANNELS;
use penumbra_core::{Channel, Chans, Error, Name, ParamSpec, Table, Unit, Value};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, Network, NodeDesc, NodeTypes, Operator,
};
use penumbra_midi::hub::{Holder, Hub, Want, Watch, matches};
use penumbra_midi::{Beat, ClockOut, Control, Event, Snapshot, clock_out, encode};

use crate::osc::Made;
use crate::pulse::Pulse;

/// Kind of the MIDI input node.
pub const MIDI_IN: &str = "chan.midi_in";
/// Kind of the MIDI output node.
pub const MIDI_OUT: &str = "out.midi";

/// The clock's channels, in their order.
pub const CLOCK_CHANNELS: [&str; 8] = ["bpm", "beat", "tick", "bar", "bar_beat", "beats", "playing", "clock"];

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            MIDI_IN,
            "Reads MIDI controls and clock signals. Each fader, knob, pad or key gets its own channel. Use the MIDI clock to follow the tempo.",
        )
        .block(penumbra_graph::Block::In)
        .param(ParamSpec::text("device", "").doc(
            "Part of the device's name, any case, e.g. `easy control` (the … menu lists them); empty: every MIDI input",
        ))
        .param(
            ParamSpec::int("beats_per_bar", 4)
                .clamp(1.0, 64.0)
                .range(2.0, 8.0)
                .doc("Beats in one bar of the MIDI clock: how often bar and bar_beat come round"),
        )
        .param(ParamSpec::bool("pairs", false).more().doc(
            "14-bit controls: control changes 32 to 63 make the controls 0 to 31 finer instead of being controls of their own. Only for a device that sends such pairs",
        ))
        .output("out", DataKind::Chan)
        .output("messages", DataKind::Table)
        .describe_output(
            "out",
            "A channel per control moved: cc_1_7 (control change 7 on MIDI channel 1, 0 to 1), note_1_36 (1 while held) and note_1_36_vel, bend_1 (-1 to 1), pressure_1, program_1. With MIDI clock: bpm, beat, tick, bar, bar_beat as chan.beat_analysis has them, beats (since the start), playing, clock (1 while clocks arrive)",
        )
        .describe_output("messages", "Every control moved: device, channel name, count, value"),
        || Box::new(MidiIn::default()) as Box<dyn Operator>,
    ))?;
    types.register(FnNodeType::new(
        NodeDesc::new(
            MIDI_OUT,
            "Sends channels to a MIDI device: pad lights, motor faders, another program. With `clock` the other device also follows the tempo.",
        )
        .param(ParamSpec::text("device", "").doc(
            "Part of the output's name, any case, e.g. `easy control` (the … menu lists them)",
        ))
        .param(
            ParamSpec::int("channel", 1)
                .clamp(1.0, 16.0)
                .doc("MIDI channel for channels named without one: cc_7, note_36"),
        )
        .param(
            ParamSpec::float("rate", 60.0)
                .clamp(1.0, 1000.0)
                .range(1.0, 120.0)
                .unit(Unit::Hertz)
                .more()
                .doc("Sends per second at most"),
        )
        .param(ParamSpec::bool("clock", false).doc(
            "Sends MIDI clock, so that a drum machine, a synth or another program plays in time with the show. Wire in the tempo: chan.tap_tempo, chan.beat_grid, chan.beat_analysis, chan.prolink_in or chan.midi_in. Start goes out on the first beat of a bar. Stop goes out when `playing` of the source falls to 0, when its beat stands still and when the show is paused. A chan.beat_analysis stops it too when its `locked` and `coasting` are both 0: some seconds after the music ends. A break whose rhythm it still hears plays on for up to 30 s",
        ))
        .input("chans", DataKind::Chan)
        .describe_input(
            "chans",
            "Channels named as chan.midi_in makes them: cc_1_7 (0 to 1), note_1_36 (above 0 is on, its value the velocity, or note_1_36_vel's when that channel is there too), bend_1 (-1 to 1), pressure_1, program_1; cc_7, note_36 and so on use `channel`. A chan.midi_in wired straight in sends its controls back. For `clock` the channels bpm, beat, bar and bar_beat, which every tempo node makes; use chan.merge to send controls too",
        )
        .time_dependent(),
        || Box::new(MidiOut::default()) as Box<dyn Operator>,
    ))?;
    Ok(())
}

/// The inputs and outputs the network's MIDI nodes want (stored params).
pub fn wants(net: &Network, types: &NodeTypes) -> (Vec<Want>, Vec<String>) {
    let text = |kind: &str, n: &penumbra_graph::NodeDef, name: &str| -> String {
        types
            .desc(kind)
            .and_then(|d| n.param(d, name))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for n in net.nodes() {
        if n.kind == MIDI_IN {
            let pairs = types.desc(MIDI_IN).and_then(|d| n.param(d, "pairs")).and_then(Value::as_bool);
            inputs.push(Want { device: text(MIDI_IN, n, "device"), pairs: pairs.unwrap_or(false) });
        } else if n.kind == MIDI_OUT {
            let d = text(MIDI_OUT, n, "device");
            if !d.is_empty() {
                outputs.push(d);
            }
        }
    }
    (inputs, outputs)
}

fn hub_of<'a>(cx: &'a CookContext<'_>) -> Result<&'a Hub, CookError> {
    cx.resource::<Hub>().ok_or_else(|| CookError::failed("MIDI is not available in this process"))
}

/// Why nothing reads: no such device, or it is not open yet.
fn missing(hub: &Hub, pattern: &str, outputs: bool) -> CookError {
    if !hub.config().enabled {
        return CookError::failed("MIDI is switched off (midi.config enabled)");
    }
    let ports = hub.ports();
    if let Some(e) = ports.error {
        return CookError::failed(e);
    }
    let list = if outputs { &ports.outputs } else { &ports.inputs };
    let what = if outputs { "output" } else { "input" };
    if let Some(name) = list.iter().find(|p| matches(pattern, p)) {
        return CookError::failed(format!("opening {name}"));
    }
    if list.is_empty() {
        return CookError::failed(format!("this machine has no MIDI {what}: plug the device in"));
    }
    CookError::failed(format!("no MIDI {what} matches `{}`; there are: {}", pattern.trim(), list.join(", ")))
}

/// Per input its store version and whether it was connected; the device and beats per bar.
type Seen = (Vec<(u64, bool)>, String, i64);

#[derive(Default)]
struct MidiIn {
    watch: Option<Watch>,
    /// The store versions, whether each input was connected, and the params of the last cook.
    seen: Option<Seen>,
    /// Every note's gate.
    notes: BTreeMap<(String, Control), Pulse>,
    /// The whole beat at the last frame, for `tick`, and the `tick` it gave.
    last_beat: Option<i64>,
    tick: bool,
    /// The last cook was a read between two frames, which repeats `tick`: the next frame has to
    /// cook, even when nothing came since, or the tick would stay up.
    repeated: bool,
    /// The clock's device, `playing` and `clock` at the last cook: a stop or the clocks falling
    /// silent change them without a new message.
    last_clock: Option<(String, bool, bool)>,
    /// Who made each channel at the last cook.
    makers: BTreeMap<String, Maker>,
}

/// Who made a channel, for a second device that makes it too.
struct Maker {
    device: String,
    connected: bool,
    /// When its control last moved.
    at: Option<Instant>,
    /// Its place in the channels.
    index: usize,
}

impl Maker {
    /// Whether this one makes the channel `name` and not `first`, when one of the two is unplugged:
    /// perhaps the same device under its old name. The control that moved last counts. But a device
    /// that is unplugged only holds what it made at the last cook (`before`): a note that did not
    /// show while it was there could be let go by nobody.
    fn takes_over(&self, first: &Maker, name: &str, before: &BTreeMap<String, Maker>) -> bool {
        let holds = |m: &Maker| m.connected || before.get(name).is_none_or(|b| b.device == m.device);
        match (holds(self), holds(first)) {
            (true, false) => true,
            (false, true) => false,
            _ => self.at > first.at,
        }
    }
}

/// The input whose clock counts: the first that ticks, else the one it was at the last cook (so
/// a tempo that fell silent holds), else the first that ever ticked.
fn clock_of<'a>(inputs: &'a [Snapshot], last: Option<&str>) -> Option<&'a Snapshot> {
    let heard = || inputs.iter().filter(|s| s.clock.clocks > 0);
    heard()
        .find(|s| s.clock.ticking)
        .or_else(|| heard().find(|s| Some(s.name.as_str()) == last))
        .or_else(|| heard().next())
}

fn fract(x: f64) -> f64 {
    x - x.floor()
}

impl Operator for MidiIn {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let hub = hub_of(cx)?;
        if self.watch.is_none() {
            let waker = cx.waker();
            self.watch = Some(hub.watch(Arc::new(move || waker.wake())));
        }
        if let Some(w) = &self.watch {
            w.ack();
        }
        let pattern = cx.text("device")?.to_string();
        let per_bar = cx.int("beats_per_bar")?.clamp(1, 64);
        let inputs: Vec<Snapshot> = hub.inputs(&pattern);
        if inputs.is_empty() {
            return Err(missing(hub, &pattern, false));
        }
        // An input unplugged or back changes the warning, not the store.
        let versions: Vec<(u64, bool)> = inputs.iter().map(|s| (s.store.version, s.connected)).collect();
        let last_device = self.last_clock.as_ref().map(|(name, _, _)| name.as_str());
        let ticker = clock_of(&inputs, last_device);
        let clock = ticker.map(|s| s.clock);
        let pulsing = self.notes.values().any(Pulse::waiting);
        let seen = (versions, pattern.clone(), per_bar);
        let clock_now = ticker.map(|s| (s.name.clone(), s.clock.playing, s.clock.ticking));
        if !cx.params_changed()
            && !cx.first_cook()
            && !pulsing
            && !self.repeated
            && clock.is_none_or(|c| !c.playing)
            && clock_now == self.last_clock
            && self.seen.as_ref() == Some(&seen)
        {
            return Ok(Cooked::Unchanged);
        }
        // Notes of a device the node did not read before start as they are: what was played
        // earlier does not come out now.
        let new_device = cx.first_cook() || self.seen.as_ref().is_some_and(|s| s.1 != pattern);
        if new_device {
            self.notes.clear();
        }
        self.seen = Some(seen);
        if self.last_clock.as_ref().map(|c| &c.0) != clock_now.as_ref().map(|c| &c.0) {
            // Another device's beats: no beat began because their count is higher.
            self.last_beat = None;
        }
        self.last_clock = clock_now;
        // The clock's channels always fit: the devices' stop short of them.
        let mut devices = Made::new(MAX_CHANNELS - if clock.is_some() { CLOCK_CHANNELS.len() } else { 0 });
        let mut taken: BTreeMap<String, Maker> = BTreeMap::new();
        let mut clashes = Vec::new();
        let mut rows =
            vec![vec!["device".to_string(), "channel".to_string(), "count".to_string(), "value".to_string()]];
        let mut push = |name: String, value: f64, device: &str, connected, at, made: &mut Made| {
            let samples = vec![if value.is_finite() { value } else { 0.0 }];
            let index = made.channels.len();
            let maker = Maker { device: device.to_string(), connected, at, index };
            if let Some(first) = taken.get_mut(&name) {
                if first.connected && connected {
                    if first.device != device {
                        clashes.push(format!("{device} and {} both make `{name}`", first.device));
                    }
                } else if maker.takes_over(first, &name, &self.makers)
                    && let Some(ch) = made.channels.get_mut(first.index)
                {
                    // In the place the channel has.
                    ch.samples = samples;
                    *first = Maker { index: first.index, ..maker };
                }
                return;
            }
            let Ok(n) = Name::new(&name) else { return };
            if made.full() {
                return;
            }
            taken.insert(name, maker);
            made.channels.push(Channel { name: n, samples });
        };
        self.repeated = cx.frames_since_visit() == Some(0);
        let mut again = self.repeated;
        for input in &inputs {
            for e in &input.store.entries {
                let name = e.control.channel();
                rows.push(vec![
                    input.name.clone(),
                    name.clone(),
                    e.count.to_string(),
                    format!("{}", e.value),
                ]);
                if let Control::Note { .. } = e.control {
                    let start = if new_device { Pulse::default() } else { Pulse::after(0) };
                    let pulse = self.notes.entry((input.name.clone(), e.control)).or_insert(start);
                    let gate = pulse.step(e.presses, e.value >= 0.5, cx.frames_since_visit());
                    again |= pulse.waiting();
                    push(name.clone(), gate, &input.name, input.connected, e.at, &mut devices);
                    let vel = format!("{name}_vel");
                    push(vel, e.velocity, &input.name, input.connected, e.at, &mut devices);
                } else {
                    push(name, e.value, &input.name, input.connected, e.at, &mut devices);
                }
            }
        }
        if let Some(c) = clock {
            let beats = c.beats;
            let whole = beats.floor();
            // `as`: a beat count far below 2^63.
            let whole_i = whole as i64;
            // A beat that begins between two frames ticks in the next one, also when a read
            // over the control channel cooks the node before it.
            if cx.frames_since_visit() != Some(0) || self.last_beat.is_none() {
                self.tick = c.playing && self.last_beat.is_some_and(|b| whole_i > b);
                self.last_beat = Some(whole_i);
            }
            let tick = self.tick;
            let bars = beats / per_bar as f64;
            let values = [
                c.bpm,
                fract(beats),
                if tick { 1.0 } else { 0.0 },
                fract(bars),
                (whole_i.rem_euclid(per_bar)) as f64,
                beats,
                if c.playing { 1.0 } else { 0.0 },
                if c.ticking { 1.0 } else { 0.0 },
            ];
            let mut beat = Made::new(MAX_CHANNELS);
            for (name, v) in CLOCK_CHANNELS.iter().zip(values) {
                push((*name).to_string(), v, "the clock", true, None, &mut beat);
            }
            devices.channels.extend(beat.channels);
            // The beat glides between clocks, and `tick` falls again at the next frame. While
            // clocks arrive, a later cook must see them fall silent: no message says so.
            again |= c.playing || c.ticking || tick;
        }
        self.makers = taken;
        if again {
            cx.waker().wake();
        }
        let mut warnings: Vec<String> = inputs
            .iter()
            .filter(|s| !s.connected)
            .map(|s| format!("{} is unplugged: its channels hold their last values", s.name))
            .collect();
        if let Some(c) = clashes.first() {
            warnings.push(format!("{c}; the first is kept"));
        }
        warnings.extend(devices.warning("`device`"));
        if !warnings.is_empty() {
            cx.warn(warnings.join("; "));
        }
        let chans = Chans::new(cx.rate().as_f64(), devices.channels)?;
        Ok(Cooked::Outputs(vec![
            Data::new(DataKind::Chan, chans),
            Data::new(DataKind::Table, Table::new(rows)?),
        ]))
    }
}

/// What a channel named `name` with `value` sends, on MIDI channel `default` when the name
/// has none; `None` for a name that is no MIDI control. A note's velocity channel
/// (`note_1_36_vel`) and the clock's channels send nothing, so a `chan.midi_in` can be wired
/// straight in.
pub fn event_of(name: &str, value: f64, default: u8) -> Option<Option<(Control, Event)>> {
    let v = if value.is_finite() { value } else { 0.0 };
    // `as`: clamped into 0 to 127 (or 16383) first.
    let seven = |x: f64| (x.clamp(0.0, 1.0) * 127.0).round() as u8;
    if name.ends_with("_vel") || CLOCK_CHANNELS.contains(&name) {
        return Some(None);
    }
    let parts: Vec<&str> = name.split('_').collect();
    let (kind, rest): (&str, &[&str]) = match parts.as_slice() {
        ["key", "pressure", rest @ ..] => ("key_pressure", rest),
        [kind, rest @ ..] => (kind, rest),
        [] => return None,
    };
    let nums: Option<Vec<u8>> = rest.iter().map(|p| p.parse::<u8>().ok()).collect();
    let nums = nums?;
    let (channel, number) = match (kind, nums.as_slice()) {
        ("cc" | "note" | "key_pressure", [c, n]) => (*c, Some(*n)),
        ("cc" | "note" | "key_pressure", [n]) => (default, Some(*n)),
        ("bend" | "pressure" | "program", [c]) => (*c, None),
        ("bend" | "pressure" | "program", []) => (default, None),
        _ => return None,
    };
    if !(1..=16).contains(&channel) || number.is_some_and(|n| n > 127) {
        return None;
    }
    let n = number.unwrap_or(0);
    Some(Some(match kind {
        "cc" => (Control::Cc { channel, number: n }, Event::Control { channel, number: n, value: seven(v) }),
        "note" => {
            // Velocity 0 is a note off; lights take it as "off".
            let velocity = if v > 0.0 { seven(v).max(1) } else { 0 };
            (Control::Note { channel, note: n }, Event::NoteOn { channel, note: n, velocity })
        }
        "key_pressure" => (
            Control::KeyPressure { channel, note: n },
            Event::KeyPressure { channel, note: n, value: seven(v) },
        ),
        "bend" => {
            // `as`: clamped into 0 to 16383 first.
            let value = ((v.clamp(-1.0, 1.0) + 1.0) * 8191.5).round().clamp(0.0, 16383.0) as u16;
            (Control::Bend { channel }, Event::Bend { channel, value })
        }
        "pressure" => (Control::Pressure { channel }, Event::Pressure { channel, value: seven(v) }),
        // `as`: clamped into 0 to 127 first.
        _ => (
            Control::Program { channel },
            Event::Program { channel, number: v.round().clamp(0.0, 127.0) as u8 },
        ),
    }))
}

/// Whether an unknown name looks like a MIDI control that is misspelt. The other channels of a
/// tempo source (`locked`, `level`) are none.
fn meant_for_midi(name: &str) -> bool {
    let kind = name.split('_').next().unwrap_or(name);
    ["cc", "note", "bend", "pressure", "program", "key"].contains(&kind)
}

/// What the channels say about the beat.
enum Heard {
    /// There is no `bpm`.
    Nothing,
    /// `playing` is 0, or the source hears no beat any more.
    Stopped,
    Beat(Beat),
}

/// Reads the beat channels as the tempo nodes make them. `per_bar` is the beats per bar known so
/// far: a source without `beats_per_bar` tells it only by how far `bar` is behind `bar_beat`, and
/// says nothing at the start of a bar.
fn beat_of(chans: &Chans, per_bar: &mut u32) -> Heard {
    let v = |name: &str| chans.value(Some(name));
    let Some(bpm) = v("bpm") else { return Heard::Nothing };
    if ["playing", "linked"].iter().any(|n| v(n).is_some_and(|on| on < 0.5)) {
        return Heard::Stopped;
    }
    // The beat of a chan.beat_analysis runs on by itself when the music stops.
    if let (Some(locked), Some(coasting)) = (v("locked"), v("coasting"))
        && locked < 0.5
        && coasting < 0.5
    {
        return Heard::Stopped;
    }
    let (at, beats) = match (v("beat"), v("bar_beat"), v("bar")) {
        (None, ..) => (None, Some(1.0)),
        (Some(beat), Some(bar_beat), bar) => {
            let at = bar_beat + beat;
            let told = v("beats_per_bar").or_else(|| bar.filter(|b| *b > 0.01).map(|b| at / b));
            (Some(at), told)
        }
        (Some(beat), None, _) => (Some(beat), Some(1.0)),
    };
    if let Some(beats) = beats {
        // `as`: clamped into 1 to 64 first.
        *per_bar = beats.round().clamp(1.0, 64.0) as u32;
    }
    Heard::Beat(Beat { bpm, at, per_bar: *per_bar })
}

#[derive(Default)]
struct MidiOut {
    /// The output and its generation the `sent` map belongs to.
    target: Option<(String, u64)>,
    /// Show time of the last send, in seconds.
    last: Option<f64>,
    /// What was sent last, per control.
    sent: BTreeMap<Control, Vec<u8>>,
    /// The notes sent as on and not yet as off.
    on: BTreeSet<Control>,
    /// Says the same to the other nodes that send to this output.
    holder: Option<Holder>,
    clock: Option<ClockOut>,
    /// Beats per bar of the clock's source, as far as it said.
    per_bar: Option<u32>,
}

impl MidiOut {
    /// Sends a note off for every note that is on and not in `there`: its channel is gone, so
    /// nothing else would. One that another node holds on the same output stays on there. `false`
    /// when the queue is full; the rest go at the next cook.
    fn let_go(&mut self, hub: &Hub, there: &BTreeSet<Control>) -> bool {
        let gone: Vec<Control> = self.on.difference(there).copied().collect();
        for control in gone {
            if let Control::Note { channel, note } = control
                && self.let_go_of(channel, note)
                && let Some(bytes) = encode(&Event::NoteOn { channel, note, velocity: 0 })
                && !hub.send(&target_name(&self.target), bytes)
            {
                return false;
            }
            self.on.remove(&control);
            self.sent.remove(&control);
        }
        true
    }

    /// Hands the beat among `chans` to the MIDI clock of the output `name`. What keeps the clock
    /// from running, as a warning.
    fn send_clock(&mut self, hub: &Hub, name: &str, chans: &Chans) -> Option<String> {
        if self.clock.as_ref().is_some_and(|c| c.lost()) {
            self.clock = None;
        }
        if self.clock.is_none() {
            match hub.clock_to(name) {
                Ok(clock) => self.clock = clock,
                Err(e) => return Some(e),
            }
        }
        let clock = self.clock.as_ref()?;
        match beat_of(chans, self.per_bar.get_or_insert(4)) {
            Heard::Nothing => {
                clock.stop();
                Some(
                    "`clock` needs a tempo: wire in a chan.tap_tempo or another node with a channel `bpm`"
                        .into(),
                )
            }
            Heard::Stopped => {
                clock.stop();
                None
            }
            Heard::Beat(beat) => {
                let bpm = clock.follow(beat);
                let [slowest, fastest] = clock_out::BPM;
                // 0 is a source that has no tempo yet.
                (bpm != 0.0 && !(slowest..=fastest).contains(&bpm))
                    .then(|| format!("no clock goes out at {bpm:.1} bpm, only from {slowest} to {fastest}"))
            }
        }
    }

    /// Whether no other node holds the note, which this one does no more.
    fn let_go_of(&self, channel: u8, note: u8) -> bool {
        self.holder.as_ref().is_none_or(|h| h.let_go(&target_name(&self.target), channel, note))
    }
}

impl Operator for MidiOut {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let hub = hub_of(cx)?;
        let pattern = cx.text("device")?.trim().to_string();
        let name = hub.output_for(&pattern);
        // A clock it does not send keeps no other node from sending one.
        let clock = cx.bool("clock")?;
        let wired = cx.def().inputs.first().is_some_and(Option::is_some);
        if !clock || !wired || self.clock.as_ref().is_some_and(|c| Some(c.output()) != name.as_deref()) {
            self.clock = None;
        }
        if pattern.is_empty() {
            return Err(CookError::failed("name the device in `device` (the … menu lists them)"));
        }
        let Some(name) = name else { return Err(missing(hub, &pattern, true)) };
        let status = hub.output(&name);
        let Some(status) = status.filter(|s| s.connected) else {
            return Err(match hub.output(&name).and_then(|s| s.error) {
                Some(e) => CookError::failed(format!("{name}: {e}")),
                None => CookError::failed(format!("opening {name}")),
            });
        };
        let target = (name.clone(), status.generation);
        if self.target.as_ref() != Some(&target) {
            // A device opened anew forgot what it showed: everything goes again.
            self.sent.clear();
            self.on.clear();
            self.holder.get_or_insert_with(|| hub.holder()).clear();
            self.target = Some(target);
        } else if cx.params_changed() {
            self.sent.clear();
        }
        let Some(chans) = cx.input_as::<Chans>(0) else {
            if !wired {
                // The wire was pulled. A wire that brings nothing yet keeps the notes.
                self.let_go(hub, &BTreeSet::new());
            }
            return Err(crate::waiting(cx));
        };
        // In every frame, whatever `rate` says.
        if clock && let Some(warning) = self.send_clock(hub, &name, chans) {
            cx.warn(warning);
        }
        let now = cx.time().seconds();
        let period = 1.0 / cx.float("rate")?.max(1.0);
        if let Some(last) = self.last
            && now >= last
            && now - last < period * 0.9
            && !self.sent.is_empty()
        {
            return Ok(Cooked::Outputs(Vec::new()));
        }
        self.last = Some(now);
        let default = u8::try_from(cx.int("channel")?.clamp(1, 16)).unwrap_or(1);
        let mut unknown = Vec::new();
        let mut full = false;
        let mut there = BTreeSet::new();
        // A note held with a velocity channel beside it (as chan.midi_in makes them) goes with
        // that velocity.
        let velocities: BTreeMap<String, f64> = chans
            .channels()
            .iter()
            .filter_map(|ch| Some((ch.name.as_str().strip_suffix("_vel")?.to_string(), ch.value())))
            .collect();
        for ch in chans.channels() {
            let name = ch.name.to_string();
            let mut value = ch.value();
            if name.starts_with("note_")
                && value > 0.0
                && let Some(v) = velocities.get(&name).filter(|v| **v > 0.0)
            {
                value = *v;
            }
            match event_of(&name, value, default) {
                None if clock && !meant_for_midi(&name) => {}
                None => unknown.push(name),
                Some(None) => {}
                Some(Some((control, event))) => {
                    there.insert(control);
                    let Some(bytes) = encode(&event) else { continue };
                    if self.sent.get(&control) == Some(&bytes) {
                        continue;
                    }
                    if hub.send(&target_name(&self.target), bytes.clone()) {
                        self.sent.insert(control, bytes);
                        if let Event::NoteOn { channel, note, velocity } = event {
                            if velocity > 0 {
                                self.on.insert(control);
                                if let Some(h) = &self.holder {
                                    h.hold(&target_name(&self.target), channel, note);
                                }
                            } else {
                                self.on.remove(&control);
                                self.let_go_of(channel, note);
                            }
                        }
                    } else {
                        full = true;
                    }
                }
            }
        }
        full |= !self.let_go(hub, &there);
        let mut warnings = Vec::new();
        if let Some(first) = unknown.first() {
            warnings.push(format!(
                "{} channels are no MIDI control and are not sent, e.g. `{first}` (cc_1_7, note_36, bend_1 are)",
                unknown.len()
            ));
        }
        if full {
            warnings.push("the MIDI queue is full: some messages wait for the next frame".to_string());
        }
        if !warnings.is_empty() {
            cx.warn(warnings.join("; "));
        }
        Ok(Cooked::Outputs(Vec::new()))
    }
}

fn target_name(target: &Option<(String, u64)>) -> String {
    target.as_ref().map(|(n, _)| n.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_names_become_messages() {
        let ev = |n: &str, v: f64| event_of(n, v, 2).flatten().map(|(_, e)| e);
        assert_eq!(ev("cc_1_7", 1.0), Some(Event::Control { channel: 1, number: 7, value: 127 }));
        assert_eq!(ev("cc_7", 0.5), Some(Event::Control { channel: 2, number: 7, value: 64 }));
        assert_eq!(ev("note_36", 0.0), Some(Event::NoteOn { channel: 2, note: 36, velocity: 0 }));
        assert_eq!(ev("note_10_36", 0.001), Some(Event::NoteOn { channel: 10, note: 36, velocity: 1 }));
        assert_eq!(ev("bend_1", 0.0), Some(Event::Bend { channel: 1, value: 8192 }));
        assert_eq!(ev("bend", 1.0), Some(Event::Bend { channel: 2, value: 16383 }));
        assert_eq!(ev("program_3", 5.2), Some(Event::Program { channel: 3, number: 5 }));
        assert_eq!(
            ev("key_pressure_1_60", 1.0),
            Some(Event::KeyPressure { channel: 1, note: 60, value: 127 })
        );
        // Sent by nothing, but no warning: what a chan.midi_in makes besides its controls.
        assert_eq!(event_of("note_1_36_vel", 1.0, 1), Some(None));
        assert_eq!(event_of("bpm", 120.0, 1), Some(None));
        for bad in ["fader1", "cc_17_1", "cc_1_200", "cc", "note_a", "cc_1_2_3"] {
            assert_eq!(event_of(bad, 1.0, 1), None, "{bad}");
        }
    }

    /// The channels of the nodes that make a tempo send no control, and with `clock` on they are no
    /// misspelt ones either.
    #[test]
    fn a_tempo_source_can_be_wired_in() {
        let sources = crate::audio::FEATURES
            .iter()
            .chain(&crate::audio::beat_grid::CHANNELS)
            .chain(&crate::chan::tap_tempo::CHANNELS)
            .chain(&CLOCK_CHANNELS)
            .chain(&["on_air", "pitch", "track_bpm", "following", "linked", "p1_playing", "p1_bpm"]);
        for name in sources {
            assert_eq!(event_of(name, 1.0, 1).flatten(), None, "{name}");
            assert!(!meant_for_midi(name), "{name}");
        }
        for name in ["cc_17_1", "note_a", "bend_x", "key_pressure_1_200"] {
            assert!(event_of(name, 1.0, 1).is_none() && meant_for_midi(name), "{name}");
        }
    }

    #[test]
    fn the_beat_is_read_from_the_channels() {
        let chans = |values: &[(&str, f64)]| {
            let of = |(n, v): &(&str, f64)| Channel { name: Name::new(n).unwrap(), samples: vec![*v] };
            Chans::new(60.0, values.iter().map(of).collect()).unwrap()
        };
        let mut per_bar = 4;
        let mut beat = |values: &[(&str, f64)]| match beat_of(&chans(values), &mut per_bar) {
            Heard::Beat(b) => Some((b.bpm, b.at, b.per_bar)),
            Heard::Stopped | Heard::Nothing => None,
        };
        // A waltz whose source says nothing about its bars: told by `bar`, and kept over its start.
        let waltz = [("bpm", 90.0), ("beat", 0.5), ("bar_beat", 1.0), ("bar", 0.5)];
        assert_eq!(beat(&waltz), Some((90.0, Some(1.5), 3)));
        let one = [("bpm", 90.0), ("beat", 0.0), ("bar_beat", 0.0), ("bar", 0.0)];
        assert_eq!(beat(&one), Some((90.0, Some(0.0), 3)));
        let five = [("bpm", 90.0), ("beat", 0.0), ("bar_beat", 0.0), ("bar", 0.0), ("beats_per_bar", 5.0)];
        assert_eq!(beat(&five), Some((90.0, Some(0.0), 5)));
        // No bars, no beat, stopped, nothing.
        assert_eq!(beat(&[("bpm", 90.0), ("beat", 0.25)]), Some((90.0, Some(0.25), 1)));
        assert_eq!(beat(&[("bpm", 90.0)]), Some((90.0, None, 1)));
        assert_eq!(beat(&[("bpm", 90.0), ("beat", 0.25), ("playing", 0.0)]), None);
        assert_eq!(beat(&[("bpm", 90.0), ("beat", 0.0), ("playing", 1.0), ("linked", 0.0)]), None);
        assert_eq!(beat(&[("beat", 0.25)]), None);
        // Music that stopped: the beat of a chan.beat_analysis runs on by itself.
        let heard =
            |locked, coasting| [("bpm", 90.0), ("beat", 0.25), ("locked", locked), ("coasting", coasting)];
        assert_eq!(beat(&heard(0.0, 0.0)), None);
        assert!(beat(&heard(0.0, 1.0)).is_some() && beat(&heard(1.0, 0.0)).is_some());
        assert!(beat(&[("bpm", 90.0), ("beat", 0.25), ("locked", 0.0)]).is_some());
        let huge =
            [("bpm", 1e300), ("beat", 1e300), ("bar_beat", -1e300), ("bar", 0.02), ("beats_per_bar", 1e300)];
        assert_eq!(beat(&huge).map(|b| b.2), Some(64));
    }
}
