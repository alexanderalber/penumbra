//! The MIDI hub: the devices the network wants, opened and closed by one thread, what they
//! sent, and the bytes `out.midi` sends.
//!
//! - **Devices by name.** A want names a part of a device's name (`easy control`), empty for
//!   every input. The hub's thread lists the ports every [`POLL`] (and at once when the wants
//!   change), opens what is wanted and closes what is unplugged or no longer wanted, so a device
//!   that is plugged in again during a show comes back by itself. A device that cannot be
//!   opened (another program holds it; WinMM gives a port to one program at a time unless
//!   Windows MIDI Services is installed) is retried at every poll and its error shown.
//! - **What arrives** is read on the driver's thread ([`crate::message::Reader`]) into the
//!   device's [`Store`] and [`Clock`]; readers get a snapshot ([`Hub::inputs`]), and
//!   [`Hub::watch`] calls back when something changed. What a device sent stays when it is
//!   unplugged, so bindings hold their last value.
//! - **Learn:** every control change, note on, bend and pressure is also offered to the OSC
//!   hub's learn as `/midi/<device>/cc/<channel>/<number>` and so on ([`address`]), with the
//!   addresses busy when learn was armed passed over, as for OSC.
//! - **Hostile input:** a device is trusted no more than the network: the reader checks every
//!   byte, and each device may send at most [`MAX_RATE`] messages a second; more are dropped
//!   and counted. The release of a note that is held is taken in all the same. Start, stop,
//!   continue and song position still move the clock, but show up nowhere else.
//! - **Out:** [`Hub::send`] queues bytes for an output (at most [`MAX_QUEUED`]); the thread
//!   sends them, with no lock held while the driver has them. An output is opened while a want
//!   names it. One that fails to send is closed and opened again by the next poll, with a new
//!   [`OutputStatus::generation`], so the sender sends again what was lost. The hub releases every
//!   note that output had held first: the lost message may be a release that no sender knows of
//!   any more, and a note cut short is better than one that sounds on.
//! - **MIDI clock out:** [`Hub::clock_to`] gives an output a clock with a thread of its own
//!   ([`crate::clock_out`]), which sends between the messages of the queue.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use penumbra_core::lock;
use penumbra_core::sync::{DRIVER_WAIT, join_by};
use penumbra_osc::codec::{Arg, Message};
use penumbra_osc::hub::{BUSY, Hub as OscHub, Via};
use serde::Serialize;

use crate::clock::{Clock, ClockState};
use crate::clock_out::{self, ClockOut, Clocked, STOP, SentClock};
use crate::message::{Event, Reader};
use crate::store::{Control, Pairs, Store, control_of};

/// How often the ports are listed for devices plugged in or out.
pub const POLL: Duration = Duration::from_secs(1);
/// Messages per second one device may send; more are dropped.
pub const MAX_RATE: u64 = 20_000;
/// Messages waiting to be sent, all outputs together.
pub const MAX_QUEUED: usize = 4096;
/// An output that fails to send again within this time is not logged again.
const QUIET: Duration = Duration::from_secs(60);
/// Messages kept for [`Status::recent`].
pub const RECENT: usize = 32;
/// The client name the driver sees.
const CLIENT: &str = "penumbra";

/// Settings for this run. Not stored: every start has the defaults (`midi.config`).
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Off closes every device (the wants are kept for when it is on again).
    pub enabled: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// An input as the network wants it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Want {
    /// A part of the device's name, any case; empty: every input.
    pub device: String,
    /// Control changes 32 to 63 refine 0 to 31 (14-bit pairs).
    pub pairs: bool,
}

/// Whether `pattern` (a part of a name, any case; empty for all) names `name`.
pub fn matches(pattern: &str, name: &str) -> bool {
    let p = pattern.trim().to_lowercase();
    p.is_empty() || name.to_lowercase().contains(&p)
}

/// A device's name as it appears in addresses: lower case, anything but letters and digits a
/// single `_` (`WORLDE easy control` is `worlde_easy_control`).
pub fn device_key(name: &str) -> String {
    let mut key = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            key.push(c.to_ascii_lowercase());
        } else if !key.ends_with('_') && !key.is_empty() {
            key.push('_');
        }
    }
    let key = key.trim_end_matches('_').to_string();
    if key.is_empty() { "device".to_string() } else { key }
}

/// The OSC address of a device's control, as learn hears it: `/midi/<device>/cc/1/7`.
pub fn address(device_key: &str, control: &Control) -> String {
    format!("/midi/{device_key}{}", control.path())
}

/// Reads an address as [`address`] writes it: the device key and the control.
pub fn parse_address(address: &str) -> Option<(String, Control)> {
    let rest = address.strip_prefix("/midi/")?;
    let (key, path) = rest.split_once('/')?;
    Some((key.to_string(), Control::from_path(path)?))
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct InputStatus {
    pub name: String,
    /// The device's part of the addresses.
    pub key: String,
    pub connected: bool,
    /// Made by `midi.inject`, not a device.
    pub injected: bool,
    /// Why it could not be opened (retried at every poll).
    pub error: Option<String>,
    pub messages: u64,
    /// Bytes the reader skipped (system exclusive, garbage).
    pub skipped: u64,
    /// Messages over [`MAX_RATE`].
    pub dropped: u64,
    pub controls: usize,
    /// The 14-bit pairs are on.
    pub pairs: bool,
    pub clock: Option<ClockState>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct OutputStatus {
    pub name: String,
    pub connected: bool,
    pub error: Option<String>,
    /// Messages sent.
    pub sent: u64,
    /// Messages that failed or found the queue full.
    pub dropped: u64,
    pub last_error: Option<String>,
    /// Changes every time the output is opened, also after a send that failed, so a sender can
    /// send everything again.
    pub generation: u64,
    /// The MIDI clock an `out.midi` sends there.
    pub clock: Option<SentClock>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Recent {
    pub device: String,
    pub event: Event,
    /// Seconds ago.
    pub age: f64,
    #[serde(skip)]
    at: Option<Instant>,
}

/// The devices this machine has, as the last poll found them.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Ports {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    /// Why listing failed.
    pub error: Option<String>,
}

/// `midi.status`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub ports: Ports,
    pub wanted_inputs: Vec<Want>,
    pub wanted_outputs: Vec<String>,
    pub inputs: Vec<InputStatus>,
    pub outputs: Vec<OutputStatus>,
    pub recent: Vec<Recent>,
    pub queued_dropped: u64,
}

/// One input as a reader gets it.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub name: String,
    pub key: String,
    pub connected: bool,
    pub store: Store,
    pub clock: ClockState,
}

struct InputState {
    reader: Reader,
    store: Store,
    clock: Clock,
    pairs: Option<Pairs>,
    status: InputStatus,
    /// The learn generation and the addresses busy when it was armed.
    busy: (u64, BTreeSet<String>),
    /// The current second and the messages in it.
    window: (Option<Instant>, u64),
}

struct Input {
    name: String,
    key: String,
    state: Mutex<InputState>,
}

/// Bytes for the output of that name.
type Outgoing = (String, Vec<u8>);

/// A clock and its thread, which the shutdown takes out to wait for it.
type ClockThread = (Arc<Clocked>, Option<JoinHandle<()>>);

type WatchEntry = (u64, Arc<AtomicBool>, Arc<dyn Fn() + Send + Sync>);

pub(crate) struct Inner {
    osc: OscHub,
    config: Mutex<Config>,
    wanted: Mutex<(Vec<Want>, Vec<String>)>,
    /// Set when the wants or the config changed: the thread polls at once.
    dirty: AtomicBool,
    inputs: Mutex<BTreeMap<String, Arc<Input>>>,
    outputs: Mutex<BTreeMap<String, OutputStatus>>,
    /// Outputs that are no device: what is sent to them is kept ([`Hub::capture`]).
    captured: Mutex<BTreeMap<String, VecDeque<Vec<u8>>>>,
    /// The outputs as they are open now, for the threads of the clocks.
    sinks: Mutex<BTreeMap<String, Arc<Output>>>,
    /// The clocks sent, per output, until their thread has ended.
    clocks: Mutex<BTreeMap<String, ClockThread>>,
    /// The outputs whose device was told to start and not yet to stop, also while they are closed.
    started: Mutex<BTreeSet<String>>,
    /// The show clock moves in real time ([`Hub::show_runs`]).
    runs: AtomicBool,
    ports: Mutex<Ports>,
    watches: Mutex<Vec<WatchEntry>>,
    recent: Mutex<VecDeque<Recent>>,
    /// Who holds which note: output, MIDI channel and note, with the [`Holder`]s' ids.
    holds: Mutex<BTreeMap<(String, u8, u8), BTreeSet<u64>>>,
    queue: Mutex<Option<SyncSender<Outgoing>>>,
    queued_dropped: AtomicU64,
    thread: Mutex<Option<JoinHandle<()>>>,
    stop: AtomicBool,
    next_id: AtomicU64,
}

/// The MIDI hub, shared by the engine, the nodes and the commands (clones share it).
#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

/// Keeps a [`Hub::watch`] callback registered; dropping it unregisters.
pub struct Watch {
    id: u64,
    pending: Arc<AtomicBool>,
    hub: Weak<Inner>,
}

impl Watch {
    /// Allows the next callback (call before reading).
    pub fn ack(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(inner) = self.hub.upgrade() {
            lock(&inner.watches).retain(|(id, _, _)| *id != self.id);
        }
    }
}

/// One of the senders that keep notes on. Several may send to one output, and a note of theirs is
/// to go off only once none of them holds it any more. Dropping it lets go of all its notes.
pub struct Holder {
    id: u64,
    hub: Weak<Inner>,
}

impl Holder {
    /// Notes that this sender has the note on.
    pub fn hold(&self, output: &str, channel: u8, note: u8) {
        if let Some(inner) = self.hub.upgrade() {
            lock(&inner.holds).entry((output.to_string(), channel, note)).or_default().insert(self.id);
        }
    }

    /// Notes that this sender has it on no more; whether nobody else has.
    pub fn let_go(&self, output: &str, channel: u8, note: u8) -> bool {
        let Some(inner) = self.hub.upgrade() else { return true };
        let mut holds = lock(&inner.holds);
        let key = (output.to_string(), channel, note);
        let Some(ids) = holds.get_mut(&key) else { return true };
        ids.remove(&self.id);
        let free = ids.is_empty();
        if free {
            holds.remove(&key);
        }
        free
    }

    /// Lets go of every note, as after the output was opened anew.
    pub fn clear(&self) {
        if let Some(inner) = self.hub.upgrade() {
            lock(&inner.holds).retain(|_, ids| {
                ids.remove(&self.id);
                !ids.is_empty()
            });
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.clear();
    }
}

fn wake(inner: &Inner) {
    let watches: Vec<_> = lock(&inner.watches)
        .iter()
        .filter(|(_, pending, _)| !pending.swap(true, Ordering::AcqRel))
        .map(|(_, _, f)| f.clone())
        .collect();
    for f in watches {
        f();
    }
}

impl Inner {
    /// The output `name` as it is open now, unless sending to it failed.
    pub(crate) fn sink(&self, name: &str) -> Option<Arc<Output>> {
        lock(&self.sinks).get(name).filter(|o| lock(&o.failed).is_none()).cloned()
    }

    pub(crate) fn runs(&self) -> bool {
        self.runs.load(Ordering::Acquire)
    }

    /// Whether the device of the output `name` may still play to a clock.
    pub(crate) fn started(&self, name: &str) -> bool {
        lock(&self.started).contains(name)
    }

    /// Notes that a start goes to the output `name` (`true`: it may have arrived also when it
    /// failed), or that a stop was sent.
    pub(crate) fn note_start(&self, name: &str, start: bool) {
        let mut started = lock(&self.started);
        if start {
            started.insert(name.to_string());
        } else {
            started.remove(name);
        }
    }

    /// Notes `sent` messages of the clock on the output `name`, and how the clock stands.
    pub(crate) fn clock_status(&self, name: &str, sent: u64, clock: SentClock) {
        if let Some(s) = lock(&self.outputs).get_mut(name) {
            s.sent += sent;
            s.clock = Some(clock);
        }
    }
}

impl Hub {
    /// A hub whose controls are offered to `osc`'s learn.
    pub fn new(osc: OscHub) -> Self {
        Self {
            inner: Arc::new(Inner {
                osc,
                config: Mutex::new(Config::default()),
                wanted: Mutex::new((Vec::new(), Vec::new())),
                dirty: AtomicBool::new(false),
                inputs: Mutex::new(BTreeMap::new()),
                outputs: Mutex::new(BTreeMap::new()),
                captured: Mutex::new(BTreeMap::new()),
                sinks: Mutex::new(BTreeMap::new()),
                clocks: Mutex::new(BTreeMap::new()),
                started: Mutex::new(BTreeSet::new()),
                runs: AtomicBool::new(true),
                ports: Mutex::new(Ports::default()),
                watches: Mutex::new(Vec::new()),
                recent: Mutex::new(VecDeque::new()),
                holds: Mutex::new(BTreeMap::new()),
                queue: Mutex::new(None),
                queued_dropped: AtomicU64::new(0),
                thread: Mutex::new(None),
                stop: AtomicBool::new(false),
                next_id: AtomicU64::new(1),
            }),
        }
    }

    pub fn config(&self) -> Config {
        lock(&self.inner.config).clone()
    }

    /// Changes the settings; off closes every device at the next poll, which comes at once.
    pub fn set_config(&self, config: Config) {
        *lock(&self.inner.config) = config;
        self.inner.dirty.store(true, Ordering::Release);
        self.start();
    }

    /// The inputs and outputs the network wants. The thread starts with the first want.
    pub fn set_wanted(&self, inputs: &[Want], outputs: &[String]) {
        let mut inputs = inputs.to_vec();
        inputs.sort();
        inputs.dedup();
        let mut outputs: Vec<String> =
            outputs.iter().map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).collect();
        outputs.sort();
        outputs.dedup();
        {
            let mut w = lock(&self.inner.wanted);
            if w.0 == inputs && w.1 == outputs {
                return;
            }
            *w = (inputs, outputs);
        }
        // Pairs follow the wants at once, also for injected inputs.
        self.apply_pairs();
        self.inner.dirty.store(true, Ordering::Release);
        let any = {
            let w = lock(&self.inner.wanted);
            !w.0.is_empty() || !w.1.is_empty()
        };
        if any {
            self.start();
        }
    }

    fn apply_pairs(&self) {
        let wants = lock(&self.inner.wanted).0.clone();
        for input in lock(&self.inner.inputs).values() {
            let pairs = wants.iter().any(|w| w.pairs && matches(&w.device, &input.name));
            let mut st = lock(&input.state);
            if pairs != st.pairs.is_some() {
                st.pairs = pairs.then(Pairs::default);
                st.status.pairs = pairs;
            }
        }
    }

    /// Starts the thread if it does not run.
    fn start(&self) {
        let mut thread = lock(&self.inner.thread);
        if thread.is_some() {
            return;
        }
        let (tx, rx) = sync_channel(MAX_QUEUED);
        *lock(&self.inner.queue) = Some(tx);
        let weak = Arc::downgrade(&self.inner);
        match std::thread::Builder::new().name("midi".into()).spawn(move || run(&weak, &rx)) {
            Ok(t) => *thread = Some(t),
            Err(e) => lock(&self.inner.ports).error = Some(format!("cannot start the MIDI thread: {e}")),
        }
    }

    /// Calls `wake` when an input's store or clock changes, or a device comes or goes, at
    /// most once until [`Watch::ack`].
    pub fn watch(&self, wake: Arc<dyn Fn() + Send + Sync>) -> Watch {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let pending = Arc::new(AtomicBool::new(false));
        lock(&self.inner.watches).push((id, pending.clone(), wake));
        Watch { id, pending, hub: Arc::downgrade(&self.inner) }
    }

    /// The inputs `pattern` names that were ever opened or injected, in name order.
    pub fn inputs(&self, pattern: &str) -> Vec<Snapshot> {
        let now = Instant::now();
        lock(&self.inner.inputs)
            .values()
            .filter(|i| matches(pattern, &i.name))
            .map(|i| {
                let st = lock(&i.state);
                Snapshot {
                    name: i.name.clone(),
                    key: i.key.clone(),
                    connected: st.status.connected,
                    store: st.store.clone(),
                    clock: st.clock.state(now),
                }
            })
            .collect()
    }

    /// The name of the input whose address key is `key`.
    pub fn input_named_by_key(&self, key: &str) -> Option<String> {
        lock(&self.inner.inputs).values().find(|i| i.key == key).map(|i| i.name.clone())
    }

    /// The devices as the last poll found them.
    pub fn ports(&self) -> Ports {
        lock(&self.inner.ports).clone()
    }

    /// The output a want `pattern` opens: the first port it names.
    pub fn output_for(&self, pattern: &str) -> Option<String> {
        if pattern.trim().is_empty() {
            return None;
        }
        if let Some(name) = lock(&self.inner.captured).keys().find(|o| matches(pattern, o)) {
            return Some(name.clone());
        }
        lock(&self.inner.ports).outputs.iter().find(|o| matches(pattern, o)).cloned()
    }

    pub fn output(&self, name: &str) -> Option<OutputStatus> {
        lock(&self.inner.outputs).get(name).cloned()
    }

    /// A sender of notes, to tell its notes from those of others.
    pub fn holder(&self) -> Holder {
        Holder { id: self.inner.next_id.fetch_add(1, Ordering::Relaxed), hub: Arc::downgrade(&self.inner) }
    }

    /// A MIDI clock for the output `name`, on a thread of its own. `Ok(None)` while the clock
    /// before it still ends.
    ///
    /// # Errors
    /// Another [`ClockOut`] sends the clock there, or the thread does not start.
    pub fn clock_to(&self, name: &str) -> Result<Option<ClockOut>, String> {
        let mut clocks = lock(&self.inner.clocks);
        if let Some((there, _)) = clocks.get(name) {
            return if there.quitting() {
                Ok(None)
            } else {
                Err(format!("another out.midi sends the clock to {name}: only one can"))
            };
        }
        let shared = Arc::new(Clocked::new(name));
        let (weak, theirs, output) = (Arc::downgrade(&self.inner), shared.clone(), name.to_string());
        // The lock is held until the clock is entered, so the thread cannot take itself out before.
        let thread = std::thread::Builder::new()
            .name("midi clock".into())
            .spawn(move || {
                let run = std::panic::AssertUnwindSafe(|| clock_out::run(&weak, &theirs));
                if std::panic::catch_unwind(run).is_err() {
                    log::error!("the MIDI clock for {output} panicked; its node starts another");
                    theirs.lose();
                    // One that panics again and again is not started in every frame.
                    std::thread::sleep(POLL);
                }
                if let Some(inner) = weak.upgrade() {
                    if let Some(s) = lock(&inner.outputs).get_mut(&output) {
                        s.clock = None;
                    }
                    theirs.quit();
                    lock(&inner.clocks).remove(&output);
                }
            })
            .map_err(|e| format!("cannot start the thread of the MIDI clock: {e}"))?;
        clocks.insert(name.to_string(), (shared.clone(), Some(thread)));
        Ok(Some(ClockOut { shared, hub: Arc::downgrade(&self.inner) }))
    }

    /// After every cook pass: whether the show clock moves in real time. While it does not (the
    /// show is paused, or renders offline), every MIDI clock stands still.
    pub fn show_runs(&self, runs: bool) {
        self.inner.runs.store(runs, Ordering::Release);
        for (clock, _) in lock(&self.inner.clocks).values() {
            clock.pass(runs);
        }
    }

    /// Queues `bytes` for the output `name`; `false` when the queue is full or nothing runs.
    pub fn send(&self, name: &str, bytes: Vec<u8>) -> bool {
        if let Some(kept) = lock(&self.inner.captured).get_mut(name) {
            keep(kept, bytes);
            if let Some(s) = lock(&self.inner.outputs).get_mut(name) {
                s.sent += 1;
            }
            return true;
        }
        let sent = match lock(&self.inner.queue).as_ref() {
            Some(tx) => match tx.try_send((name.to_string(), bytes)) {
                Ok(()) => true,
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
            },
            None => false,
        };
        if !sent {
            self.inner.queued_dropped.fetch_add(1, Ordering::Relaxed);
        }
        sent
    }

    /// Makes an output `name` that is no device and keeps what is sent to it (the last
    /// [`MAX_QUEUED`] messages), for tests and for trying without a device.
    pub fn capture(&self, name: &str) {
        lock(&self.inner.captured).entry(name.to_string()).or_default();
        let sink = Output::new(Box::new(Kept { hub: Arc::downgrade(&self.inner), name: name.to_string() }));
        lock(&self.inner.sinks).entry(name.to_string()).or_insert_with(|| Arc::new(sink));
        let mut outputs = lock(&self.inner.outputs);
        let s = outputs
            .entry(name.to_string())
            .or_insert_with(|| OutputStatus { name: name.to_string(), ..Default::default() });
        if !s.connected {
            s.connected = true;
            s.generation += 1;
        }
    }

    /// What was sent to the captured output `name` since the last call.
    pub fn captured(&self, name: &str) -> Vec<Vec<u8>> {
        lock(&self.inner.captured).get_mut(name).map(|k| k.drain(..).collect()).unwrap_or_default()
    }

    /// Takes in `bytes` as if the input `name` had sent them (the input is made if it does not
    /// exist; it is not a device and no poll closes it). For tests and for trying without a
    /// device.
    pub fn inject(&self, name: &str, bytes: &[u8], stamp: Option<u64>) {
        let input = input_of(&self.inner, name);
        {
            let mut st = lock(&input.state);
            st.status.injected = true;
            st.status.connected = true;
        }
        let stamp = stamp.unwrap_or_else(micros_since_start);
        take(&self.inner, &input, stamp, bytes);
    }

    /// Shows the injected input `name` as unplugged until the next [`Hub::inject`], as a device
    /// that is gone. For tests.
    pub fn unplug(&self, name: &str) {
        if let Some(input) = lock(&self.inner.inputs).get(name) {
            lock(&input.state).status.connected = false;
        }
        wake(&self.inner);
    }

    pub fn status(&self) -> Status {
        let now = Instant::now();
        let (wanted_inputs, wanted_outputs) = lock(&self.inner.wanted).clone();
        let inputs = lock(&self.inner.inputs)
            .values()
            .map(|i| {
                let st = lock(&i.state);
                let mut s = st.status.clone();
                s.controls = st.store.entries.len();
                s.clock = (st.clock.clocks > 0).then(|| st.clock.state(now));
                s
            })
            .collect();
        let recent = lock(&self.inner.recent)
            .iter()
            .rev()
            .map(|r| {
                let mut r = r.clone();
                r.age = r.at.map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f64());
                r
            })
            .collect();
        Status {
            enabled: self.config().enabled,
            ports: self.ports(),
            wanted_inputs,
            wanted_outputs,
            inputs,
            outputs: lock(&self.inner.outputs).values().cloned().collect(),
            recent,
            queued_dropped: self.inner.queued_dropped.load(Ordering::Relaxed),
        }
    }

    /// Lists the ports now (for a menu), without waiting for the next poll.
    pub fn list_now(&self) -> Ports {
        let ports = list();
        *lock(&self.inner.ports) = ports.clone();
        ports
    }

    /// Stops the thread, which closes every device. A thread that a driver does not let go of is
    /// left behind after [`DRIVER_WAIT`]. The MIDI clocks end first, so that their stop goes out.
    pub fn shutdown(&self) {
        let clocks: Vec<_> = lock(&self.inner.clocks)
            .values_mut()
            .filter_map(|(clock, thread)| {
                clock.quit();
                thread.take()
            })
            .collect();
        let deadline = Instant::now() + DRIVER_WAIT;
        for t in clocks {
            if !join_by(t, deadline) {
                log::warn!("a MIDI clock is still in a driver; it is left behind");
            }
        }
        self.inner.stop.store(true, Ordering::Release);
        *lock(&self.inner.queue) = None;
        if let Some(t) = lock(&self.inner.thread).take()
            && !join_by(t, Instant::now() + DRIVER_WAIT)
        {
            log::warn!("the MIDI thread is still in a driver; it is left behind");
        }
    }
}

/// Microseconds on one clock for stamps that do not come from a driver.
fn micros_since_start() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    u64::try_from(Instant::now().saturating_duration_since(*start).as_micros()).unwrap_or(u64::MAX)
}

fn input_of(inner: &Inner, name: &str) -> Arc<Input> {
    let mut inputs = lock(&inner.inputs);
    if let Some(i) = inputs.get(name) {
        return i.clone();
    }
    let pairs = lock(&inner.wanted).0.iter().any(|w| w.pairs && matches(&w.device, name));
    let key = device_key(name);
    let input = Arc::new(Input {
        name: name.to_string(),
        key: key.clone(),
        state: Mutex::new(InputState {
            reader: Reader::new(),
            store: Store::default(),
            clock: Clock::new(),
            pairs: pairs.then(Pairs::default),
            status: InputStatus { name: name.to_string(), key, pairs, ..InputStatus::default() },
            busy: (0, BTreeSet::new()),
            window: (None, 0),
        }),
    });
    inputs.insert(name.to_string(), input.clone());
    input
}

/// What happens to a message over [`MAX_RATE`].
enum Over {
    Drop,
    /// Lost, it would leave a note held for good. Bounded, since it counts only for a note that is
    /// held and presses over the rate are dropped.
    Take,
    /// Lost, it would leave the clock playing or in the wrong place. Nothing bounds how many come,
    /// so the clock is all they reach.
    ClockOnly,
}

fn over_the_rate(e: &Event, store: &Store) -> Over {
    match *e {
        Event::Start | Event::Continue | Event::Stop | Event::SongPosition(_) => Over::ClockOnly,
        Event::NoteOff { channel, note }
            if store.get(&Control::Note { channel, note }).is_some_and(|held| held.value > 0.0) =>
        {
            Over::Take
        }
        _ => Over::Drop,
    }
}

/// Takes in what an input sent: into its store and clock, and to learn.
fn take(inner: &Inner, input: &Input, stamp: u64, bytes: &[u8]) {
    let now = Instant::now();
    let generation = inner.osc.learn_generation();
    let learning = inner.osc.learning();
    let mut events = Vec::new();
    let mut learn: Vec<Message> = Vec::new();
    let busy;
    let mut clock_moved = false;
    {
        let mut st = lock(&input.state);
        if learning && st.busy.0 != generation {
            let set = st
                .store
                .entries
                .iter()
                .filter(|e| e.at.is_some_and(|at| now.saturating_duration_since(at) < BUSY))
                .map(|e| address(&input.key, &e.control))
                .collect();
            st.busy = (generation, set);
        }
        let InputState { reader, .. } = &mut *st;
        reader.read(bytes, &mut |e| events.push(e));
        // The rate cap: a second's messages.
        let in_window =
            st.window.0.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(1));
        if !in_window {
            st.window = (Some(now), 0);
        }
        let mut room = MAX_RATE.saturating_sub(st.window.1);
        st.status.skipped = st.reader.skipped;
        events.retain(|e| {
            let mut keep = true;
            if room > 0 {
                room -= 1;
                st.window.1 += 1;
            } else {
                match over_the_rate(e, &st.store) {
                    Over::Drop => {
                        st.status.dropped += 1;
                        return false;
                    }
                    Over::Take => {}
                    Over::ClockOnly => {
                        keep = false;
                        clock_moved = true;
                    }
                }
            }
            st.status.messages += 1;
            match *e {
                Event::Clock => st.clock.clock(stamp, now),
                Event::Start => st.clock.start(),
                Event::Continue => st.clock.resume(),
                Event::Stop => st.clock.stop(),
                Event::SongPosition(p) => st.clock.song_position(p),
                _ => {
                    let InputState { pairs, store, .. } = &mut *st;
                    let Some((control, value, note)) = control_of(e, pairs.as_mut()) else { return true };
                    match note {
                        Some(velocity) => store.note(control, velocity, now),
                        None => store.set(control, value, now),
                    }
                    // A note's release and a program change bind nothing.
                    let offered = match note {
                        Some(v) => v.is_some(),
                        None => !matches!(control, Control::Program { .. }),
                    };
                    if learning && offered {
                        learn.push(Message::new(address(&input.key, &control), vec![Arg::Float(1.0)]));
                    }
                }
            }
            keep
        });
        busy = st.busy.clone();
    }
    if events.is_empty() {
        if clock_moved {
            wake(inner);
        }
        return;
    }
    {
        let mut recent = lock(&inner.recent);
        for e in events.iter().filter(|e| !matches!(e, Event::Clock)) {
            if recent.len() >= RECENT {
                recent.pop_front();
            }
            recent.push_back(Recent { device: input.name.clone(), event: *e, age: 0.0, at: Some(now) });
        }
    }
    if !learn.is_empty() {
        let is_busy = |a: &str| busy.0 == generation && busy.1.contains(a);
        let from = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
        inner.osc.feed(Via::Midi, 0, from, &learn, None, &is_busy);
    }
    wake(inner);
}

/// The ports of this machine, listed now (for a menu).
pub fn list() -> Ports {
    let mut ports = Ports::default();
    match MidiInput::new(CLIENT) {
        Ok(mi) => {
            ports.inputs = mi.ports().iter().filter_map(|p| mi.port_name(p).ok()).collect();
        }
        Err(e) => ports.error = Some(format!("cannot list MIDI inputs: {e}")),
    }
    match MidiOutput::new(CLIENT) {
        Ok(mo) => {
            ports.outputs = mo.ports().iter().filter_map(|p| mo.port_name(p).ok()).collect();
        }
        Err(e) => ports.error = Some(format!("cannot list MIDI outputs: {e}")),
    }
    ports
}

/// Where an output's bytes go: the driver, or a stand-in in the tests.
pub(crate) trait Sink: Send {
    /// May block while the driver does.
    fn send(&mut self, bytes: &[u8]) -> Result<(), String>;
}

/// An open output. The hub's thread sends to it, and the thread of its MIDI clock, one message at a
/// time. Nothing else may wait for `sink`: the driver may hold on to it.
pub(crate) struct Output {
    sink: Mutex<Box<dyn Sink>>,
    /// Clocks waiting for `sink`. They go before the next message of the hub's queue.
    first: AtomicU32,
    /// Why the clock could not send. The next poll opens the output anew.
    failed: Mutex<Option<String>>,
}

impl Output {
    fn new(sink: Box<dyn Sink>) -> Self {
        Self { sink: Mutex::new(sink), first: AtomicU32::new(0), failed: Mutex::new(None) }
    }

    fn send(&self, bytes: &[u8]) -> Result<(), String> {
        while self.first.load(Ordering::Acquire) > 0 {
            std::thread::yield_now();
        }
        lock(&self.sink).send(bytes)
    }

    /// Sends before what else waits: a real-time message.
    pub(crate) fn send_first(&self, bytes: &[u8]) -> Result<(), String> {
        self.first.fetch_add(1, Ordering::AcqRel);
        let mut sink = lock(&self.sink);
        self.first.fetch_sub(1, Ordering::AcqRel);
        sink.send(bytes)
    }

    pub(crate) fn fail(&self, why: String) {
        *lock(&self.failed) = Some(why);
    }
}

/// The output of [`Hub::capture`].
struct Kept {
    hub: Weak<Inner>,
    name: String,
}

impl Sink for Kept {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        if let Some(kept) = self.hub.upgrade()
            && let Some(kept) = lock(&kept.captured).get_mut(&self.name)
        {
            keep(kept, bytes.to_vec());
        }
        Ok(())
    }
}

fn keep(kept: &mut VecDeque<Vec<u8>>, bytes: Vec<u8>) {
    if kept.len() >= MAX_QUEUED {
        kept.pop_front();
    }
    kept.push_back(bytes);
}

impl Sink for MidiOutputConnection {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        MidiOutputConnection::send(self, bytes).map_err(|e| e.to_string())
    }
}

/// What the thread holds open.
#[derive(Default)]
struct Open {
    inputs: BTreeMap<String, MidiInputConnection<()>>,
    outputs: BTreeMap<String, Arc<Output>>,
    /// When an output last failed to send. One that fails for days is opened again every second,
    /// which the log says once.
    failed: BTreeMap<String, Instant>,
    /// Per output the notes that may sound on it, as status byte and note. Kept while it is closed.
    held: BTreeMap<String, BTreeSet<(u8, u8)>>,
}

impl Open {
    fn failed_lately(&self, name: &str) -> bool {
        self.failed.get(name).is_some_and(|at| at.elapsed() < QUIET)
    }

    /// Notes what `bytes` did to the notes of the output `name`. A press counts also when it failed
    /// to send, since the device may have got it, and a release only when it was sent.
    fn track(&mut self, name: &str, bytes: &[u8], sent: bool) {
        let [status, note, velocity] = *bytes else { return };
        let on = 0x90 | (status & 0x0F);
        match status & 0xF0 {
            0x90 if velocity > 0 => {
                self.held.entry(name.to_string()).or_default().insert((on, note));
            }
            0x80 | 0x90 if sent => {
                if let Some(held) = self.held.get_mut(name) {
                    held.remove(&(on, note));
                }
            }
            _ => {}
        }
    }

    /// Releases the notes that `sink`, just opened as `name`, may still hold from before. How many
    /// were released. After an error the rest stay for the next opening.
    fn release(&mut self, name: &str, sink: &mut dyn Sink) -> Result<u64, String> {
        let Some(held) = self.held.get_mut(name) else { return Ok(0) };
        let mut released = 0;
        while let Some(&(on, note)) = held.first() {
            sink.send(&[on, note, 0])?;
            held.pop_first();
            released += 1;
        }
        Ok(released)
    }
}

fn run(weak: &Weak<Inner>, rx: &Receiver<Outgoing>) {
    let mut open = Open::default();
    let mut last_poll: Option<Instant> = None;
    loop {
        let Some(inner) = weak.upgrade() else { break };
        if inner.stop.load(Ordering::Acquire) {
            break;
        }
        let due = inner.dirty.swap(false, Ordering::AcqRel) || last_poll.is_none_or(|t| t.elapsed() >= POLL);
        if due {
            // A panic in a driver must not take the show down: the poll is tried again.
            let polled =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| poll(&inner, weak, &mut open)));
            if polled.is_err() {
                lock(&inner.ports).error = Some("listing the MIDI devices failed (a driver panicked)".into());
            }
            last_poll = Some(Instant::now());
        }
        drop(inner);
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(first) => {
                let Some(inner) = weak.upgrade() else { break };
                send_one(&inner, &mut open, first);
                // Whatever else waits, without blocking.
                for _ in 0..MAX_QUEUED {
                    match rx.try_recv() {
                        Ok(m) => send_one(&inner, &mut open, m),
                        Err(_) => break,
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // Dropping the connections closes the devices.
    drop(open);
}

fn send_one(inner: &Inner, open: &mut Open, (name, bytes): Outgoing) {
    // No lock while the driver has the bytes: it may take its time, and the cook reads the
    // status of the outputs.
    let result = open.outputs.get(&name).map(|c| c.send(&bytes));
    if let Some(r) = &result {
        open.track(&name, &bytes, r.is_ok());
    }
    let status = |f: &dyn Fn(&mut OutputStatus)| match lock(&inner.outputs).get_mut(&name) {
        Some(s) => f(s),
        None => {
            inner.queued_dropped.fetch_add(1, Ordering::Relaxed);
        }
    };
    match result {
        Some(Ok(())) => status(&|s| s.sent += 1),
        // What was lost may be a note's release, and the sender thinks it sent. Closed here, the
        // output is opened again by the next poll, and the sender then sends everything.
        Some(Err(e)) => failed(inner, open, &name, e),
        None => status(&|s| s.dropped += 1),
    }
}

/// Closes the output `name` after it failed to send because of `e`. The next poll opens it again.
fn failed(inner: &Inner, open: &mut Open, name: &str, e: String) {
    // The last one to go closes the device, which must not happen under the lock.
    lock(&inner.sinks).remove(name);
    open.outputs.remove(name);
    if !open.failed_lately(name) {
        log::warn!("MIDI output {name}: {e}; it is opened again");
    }
    open.failed.insert(name.to_string(), Instant::now());
    if let Some(status) = lock(&inner.outputs).get_mut(name) {
        status.dropped += 1;
        status.connected = false;
        status.error = Some(format!("sending failed ({e}); opening it again"));
        status.last_error = Some(e);
    }
}

fn poll(inner: &Arc<Inner>, weak: &Weak<Inner>, open: &mut Open) {
    let enabled = lock(&inner.config).enabled;
    let (wants, out_wants) = lock(&inner.wanted).clone();
    let ports = list();
    *lock(&inner.ports) = ports.clone();
    let mut changed = false;

    // Inputs: every port a want names.
    let wanted: BTreeSet<String> = if enabled {
        ports.inputs.iter().filter(|p| wants.iter().any(|w| matches(&w.device, p))).cloned().collect()
    } else {
        BTreeSet::new()
    };
    let gone: Vec<String> = open.inputs.keys().filter(|n| !wanted.contains(*n)).cloned().collect();
    for name in gone {
        open.inputs.remove(&name);
        if let Some(i) = lock(&inner.inputs).get(&name) {
            lock(&i.state).status.connected = false;
        }
        log::info!("MIDI input {name} closed");
        changed = true;
    }
    // A device not wanted any more (or unplugged) but never closed by us, as after a failed
    // open, shows as not connected.
    for (name, i) in lock(&inner.inputs).iter() {
        let mut st = lock(&i.state);
        if !st.status.injected && !open.inputs.contains_key(name) && st.status.connected {
            st.status.connected = false;
            changed = true;
        }
    }
    for name in wanted {
        if open.inputs.contains_key(&name) {
            continue;
        }
        let input = input_of(inner, &name);
        match connect_input(weak, &input) {
            Ok(c) => {
                open.inputs.insert(name.clone(), c);
                let mut st = lock(&input.state);
                st.status.connected = true;
                st.status.error = None;
                log::info!("MIDI input {name} opened");
                changed = true;
            }
            Err(e) => {
                let mut st = lock(&input.state);
                if st.status.error.as_deref() != Some(e.as_str()) {
                    log::warn!("MIDI input {name}: {e}");
                    st.status.error = Some(e);
                    changed = true;
                }
            }
        }
    }

    // Outputs: the first port each want names.
    let wanted: BTreeSet<String> = if enabled {
        out_wants.iter().filter_map(|w| ports.outputs.iter().find(|p| matches(w, p)).cloned()).collect()
    } else {
        BTreeSet::new()
    };
    changed |= open_outputs(inner, open, &wanted, connect_output);
    if changed {
        wake(inner);
    }
}

/// Closes the outputs that are not in `wanted` and opens with `connect` those that are not open;
/// whether anything changed.
fn open_outputs(
    inner: &Inner,
    open: &mut Open,
    wanted: &BTreeSet<String>,
    connect: impl Fn(&str) -> Result<Box<dyn Sink>, String>,
) -> bool {
    let mut changed = false;
    open.failed.retain(|n, _| {
        let kept = wanted.contains(n);
        if !kept && let Some(s) = lock(&inner.outputs).get_mut(n) {
            // Gone, or not wanted any more: nobody opens it again.
            s.error = None;
        }
        kept
    });
    // Where a clock could not send.
    let broken: Vec<(String, String)> =
        open.outputs.iter().filter_map(|(n, o)| Some((n.clone(), lock(&o.failed).clone()?))).collect();
    for (name, e) in broken {
        failed(inner, open, &name, e);
        changed = true;
    }
    let gone: Vec<String> = open.outputs.keys().filter(|n| !wanted.contains(*n)).cloned().collect();
    for name in gone {
        // The last one to go closes the device, which must not happen under the lock. The thread
        // of a clock may hold it a little longer, to send the stop.
        lock(&inner.sinks).remove(&name);
        open.outputs.remove(&name);
        if let Some(s) = lock(&inner.outputs).get_mut(&name) {
            s.connected = false;
        }
        log::info!("MIDI output {name} closed");
        changed = true;
    }
    for name in wanted {
        if open.outputs.contains_key(name) {
            continue;
        }
        // As with every send, no lock while the driver has the bytes.
        let result = connect(name).and_then(|mut sink| {
            let mut sent = open
                .release(name, sink.as_mut())
                .map_err(|e| format!("releasing the notes it held failed ({e})"))?;
            if inner.started(name) {
                sink.send(&[STOP]).map_err(|e| format!("stopping its clock failed ({e})"))?;
                inner.note_start(name, false);
                sent += 1;
            }
            Ok((sink, sent))
        });
        let mut outputs = lock(&inner.outputs);
        let status = outputs
            .entry(name.clone())
            .or_insert_with(|| OutputStatus { name: name.clone(), ..Default::default() });
        match result {
            Ok((sink, sent)) => {
                let sink = Arc::new(Output::new(sink));
                open.outputs.insert(name.clone(), sink.clone());
                lock(&inner.sinks).insert(name.clone(), sink);
                status.connected = true;
                status.sent += sent;
                status.error = None;
                status.generation += 1;
                if !open.failed_lately(name) {
                    log::info!("MIDI output {name} opened");
                }
                changed = true;
            }
            Err(e) => {
                if status.error.as_deref() != Some(e.as_str()) {
                    log::warn!("MIDI output {name}: {e}");
                    status.error = Some(e);
                    changed = true;
                }
            }
        }
    }
    changed
}

fn connect_input(weak: &Weak<Inner>, input: &Arc<Input>) -> Result<MidiInputConnection<()>, String> {
    let mut mi = MidiInput::new(CLIENT).map_err(|e| e.to_string())?;
    mi.ignore(Ignore::SysexAndActiveSense);
    let port = mi
        .ports()
        .into_iter()
        .find(|p| mi.port_name(p).is_ok_and(|n| n == input.name))
        .ok_or("the device is gone")?;
    let (weak, target) = (weak.clone(), Arc::downgrade(input));
    let callback = move |stamp: u64, bytes: &[u8], _: &mut ()| {
        // The driver calls this on its own thread, where a panic would end the process.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let (Some(inner), Some(input)) = (weak.upgrade(), target.upgrade()) {
                take(&inner, &input, stamp, bytes);
            }
        }));
    };
    mi.connect(&port, "penumbra-in", callback, ()).map_err(|e| {
        format!("{e} (another program may hold it: under Windows a device is open in one program at a time)")
    })
}

fn connect_output(name: &str) -> Result<Box<dyn Sink>, String> {
    let mo = MidiOutput::new(CLIENT).map_err(|e| e.to_string())?;
    let port = mo
        .ports()
        .into_iter()
        .find(|p| mo.port_name(p).is_ok_and(|n| n == name))
        .ok_or("the device is gone")?;
    let connection = mo.connect(&port, "penumbra-out").map_err(|e| {
        format!("{e} (another program may hold it: under Windows a device is open in one program at a time)")
    })?;
    Ok(Box::new(connection))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_addresses() {
        assert_eq!(device_key("WORLDE easy control"), "worlde_easy_control");
        assert_eq!(device_key("2- nanoKONTROL2 (1)"), "2_nanokontrol2_1");
        assert_eq!(device_key("  ***  "), "device");
        let c = Control::Cc { channel: 1, number: 7 };
        let a = address("worlde_easy_control", &c);
        assert_eq!(a, "/midi/worlde_easy_control/cc/1/7");
        assert_eq!(parse_address(&a), Some(("worlde_easy_control".to_string(), c)));
        assert!(matches("", "x") && matches("EASY", "WORLDE easy control") && !matches("nano", "easy"));
    }

    #[test]
    fn injected_messages_reach_the_store_the_clock_and_learn() {
        let osc = OscHub::new();
        let hub = Hub::new(osc.clone());
        let woke = Arc::new(AtomicU64::new(0));
        let w = woke.clone();
        let watch = hub.watch(Arc::new(move || {
            w.fetch_add(1, Ordering::Relaxed);
        }));
        hub.inject("Test Device", &[0xB0, 7, 127], None);
        let snap = hub.inputs("test");
        assert_eq!(snap.len(), 1);
        let e = snap.first().and_then(|s| s.store.get(&Control::Cc { channel: 1, number: 7 })).cloned();
        assert_eq!(e.map(|e| e.value), Some(1.0));
        assert_eq!(woke.load(Ordering::Relaxed), 1);
        // Learn hears the next control moved, not the busy one.
        osc.learn(true);
        hub.inject("Test Device", &[0xB0, 7, 100], None);
        assert!(osc.take_heard().is_none(), "cc 7 was busy when learn was armed");
        hub.inject("Test Device", &[0x90, 36, 0, 0x90, 36, 90], None);
        let heard = osc.take_heard();
        assert_eq!(
            heard.map(|h| (h.via, h.address)),
            Some((Via::Midi, "/midi/test_device/note/1/36".to_string()))
        );
        watch.ack();
        // Clocks at 120 BPM.
        for i in 0..30u64 {
            hub.inject("Test Device", &[0xF8], Some(i * 20_833));
        }
        let clock = hub.inputs("test").first().map(|s| s.clock).unwrap_or_default();
        assert!((clock.bpm - 120.0).abs() < 0.05, "{}", clock.bpm);
    }

    #[test]
    fn pairs_follow_the_wants() {
        let hub = Hub::new(OscHub::new());
        hub.inject("Fine", &[0xB0, 1, 64, 0xB0, 33, 64], None);
        let n = hub.inputs("fine").first().map(|s| s.store.entries.len());
        assert_eq!(n, Some(2), "without pairs, cc 33 is a control of its own");
        // A want with pairs; the thread is not needed for an injected input.
        hub.set_wanted(&[Want { device: "fine".into(), pairs: true }], &[]);
        hub.inject("Fine", &[0xB0, 1, 64, 0xB0, 33, 64], None);
        let snap = hub.inputs("fine");
        let v =
            snap.first().and_then(|s| s.store.get(&Control::Cc { channel: 1, number: 1 })).map(|e| e.value);
        assert_eq!(v, Some(f64::from((64u16 << 7) | 64) / 16383.0));
        hub.shutdown();
    }

    #[test]
    fn a_flood_is_capped() {
        let hub = Hub::new(OscHub::new());
        let bytes: Vec<u8> = (0..30_000).flat_map(|i| [0xB0, 1, (i % 128) as u8]).collect();
        hub.inject("Flood", &bytes, None);
        let st = hub.status();
        let i = st.inputs.first().cloned().unwrap_or_default();
        assert_eq!((i.messages, i.dropped), (MAX_RATE, 30_000 - MAX_RATE));
    }

    #[test]
    fn a_flood_does_not_swallow_a_stop_or_a_release() {
        let hub = Hub::new(OscHub::new());
        hub.inject("Flood", &[0xFA, 0xF8, 0x90, 36, 100], Some(0));
        let mut bytes: Vec<u8> = (0..30_000).flat_map(|i| [0xB0, 1, (i % 128) as u8]).collect();
        // Over the rate: the stop, the held note's release, a release of a note nobody holds
        // and a press.
        bytes.extend([0xFC, 0x80, 36, 0, 0x80, 40, 0, 0x90, 41, 100]);
        hub.inject("Flood", &bytes, Some(1000));
        let snap = hub.inputs("flood").pop().unwrap();
        assert!(!snap.clock.playing, "the stop is lost");
        let note = |note: u8| snap.store.get(&Control::Note { channel: 1, note }).map(|e| e.value);
        assert_eq!((note(36), note(40), note(41)), (Some(0.0), None, None));
        let i = hub.status().inputs.pop().unwrap();
        assert_eq!(i.messages + i.dropped, 30_007);
        assert_eq!(i.messages, MAX_RATE + 2);
    }

    /// An output for the tests: hands every message to `f`.
    struct Fake<F>(F);

    impl<F: FnMut(&[u8]) -> Result<(), String> + Send> Sink for Fake<F> {
        fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
            (self.0)(bytes)
        }
    }

    #[test]
    fn a_driver_that_blocks_holds_up_nobody_else() {
        let hub = Hub::new(OscHub::new());
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let sender = {
            let hub = hub.clone();
            std::thread::spawn(move || {
                let mut open = Open::default();
                let mut slot = Some((entered_tx, released));
                let sink = Fake(move |_: &[u8]| {
                    if let Some((entered, released)) = slot.take() {
                        entered.send(()).ok();
                        released.recv().ok();
                    }
                    Ok(())
                });
                let sink = std::cell::RefCell::new(Some(Box::new(sink) as Box<dyn Sink>));
                open_outputs(&hub.inner, &mut open, &BTreeSet::from(["Slow".to_string()]), |_| {
                    sink.take().ok_or_else(|| "opened twice".to_string())
                });
                send_one(&hub.inner, &mut open, ("Slow".to_string(), vec![0x90, 1, 1]));
            })
        };
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = {
            let hub = hub.clone();
            std::thread::spawn(move || tx.send(hub.output("Slow")).ok())
        };
        let read = rx.recv_timeout(Duration::from_secs(5));
        release.send(()).unwrap();
        sender.join().unwrap();
        reader.join().unwrap();
        assert!(read.expect("the status waits for the driver").is_some_and(|s| s.connected));
        assert_eq!(hub.output("Slow").map(|s| s.sent), Some(1));
    }

    /// Plays 240 beats per minute to `clock` until `done`.
    fn play(clock: &ClockOut, what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            let t = start.elapsed().as_secs_f64();
            assert!(t < 10.0, "waited for {what}");
            clock.follow(crate::Beat { bpm: 240.0, at: Some((t * 4.0 + 1e-4) % 4.0), per_bar: 4 });
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_clock_goes_on_after_its_output_failed_and_after_it_was_unplugged() {
        let hub = Hub::new(OscHub::new());
        let mut open = Open::default();
        let wanted = BTreeSet::from(["Drums".to_string()]);
        let got = Arc::new(Mutex::new(Vec::new()));
        let bad = Arc::new(AtomicBool::new(false));
        let connect = |_: &str| -> Result<Box<dyn Sink>, String> {
            let (got, bad) = (got.clone(), bad.clone());
            Ok(Box::new(Fake(move |b: &[u8]| {
                if bad.load(Ordering::Relaxed) {
                    return Err("busy".to_string());
                }
                lock(&got).extend_from_slice(b);
                Ok(())
            })))
        };
        let took = |b: u8| lock(&got).contains(&b);
        open_outputs(&hub.inner, &mut open, &wanted, connect);
        let clock = hub.clock_to("Drums").unwrap().unwrap();
        play(&clock, "the start", || took(0xFA));
        // The clock finds the output broken and leaves it to the poll, which opens it anew.
        bad.store(true, Ordering::Relaxed);
        play(&clock, "the failure", || hub.inner.sink("Drums").is_none());
        assert!(open_outputs(&hub.inner, &mut open, &BTreeSet::new(), connect));
        let st = hub.output("Drums").unwrap();
        assert!(!st.connected && st.dropped == 1 && st.last_error.as_deref() == Some("busy"), "{st:?}");
        bad.store(false, Ordering::Relaxed);
        lock(&got).clear();
        open_outputs(&hub.inner, &mut open, &wanted, connect);
        assert_eq!(hub.output("Drums").map(|s| s.generation), Some(2));
        play(&clock, "another start", || took(0xFA));
        // Nobody knows what the device heard last, so a stop comes before anything else.
        assert_eq!(lock(&got).first(), Some(&0xFC));
        lock(&got).clear();
        // Closed while it plays: the stop still goes out.
        open_outputs(&hub.inner, &mut open, &BTreeSet::new(), connect);
        play(&clock, "the stop", || took(0xFC));
        lock(&got).clear();
        play(&clock, "nothing", || hub.output("Drums").is_some_and(|s| s.clock.is_some_and(|c| !c.playing)));
        assert!(lock(&got).is_empty());
        open_outputs(&hub.inner, &mut open, &wanted, connect);
        play(&clock, "the start once it is back", || took(0xFA));
        hub.shutdown();
        assert_eq!(lock(&got).last(), Some(&0xFC));
    }

    #[test]
    fn a_stop_that_could_not_be_sent_goes_out_once_the_output_is_back() {
        type End = fn(&Hub, ClockOut) -> Option<ClockOut>;
        let ends: [(&str, End); 2] = [
            ("paused", |hub, clock| {
                hub.show_runs(false);
                Some(clock)
            }),
            ("dropped", |_, _| None),
        ];
        for (what, end) in ends {
            let hub = Hub::new(OscHub::new());
            let mut open = Open::default();
            let wanted = BTreeSet::from(["Drums".to_string()]);
            let got = Arc::new(Mutex::new(Vec::new()));
            let bad = Arc::new(AtomicBool::new(false));
            let connect = |_: &str| -> Result<Box<dyn Sink>, String> {
                let (got, bad) = (got.clone(), bad.clone());
                Ok(Box::new(Fake(move |b: &[u8]| {
                    if bad.load(Ordering::Relaxed) {
                        return Err("busy".to_string());
                    }
                    lock(&got).extend_from_slice(b);
                    Ok(())
                })))
            };
            open_outputs(&hub.inner, &mut open, &wanted, connect);
            let clock = hub.clock_to("Drums").unwrap().unwrap();
            play(&clock, "the start", || lock(&got).contains(&0xFA));
            bad.store(true, Ordering::Relaxed);
            play(&clock, "the failure", || hub.inner.sink("Drums").is_none());
            let _kept = end(&hub, clock);
            std::thread::sleep(Duration::from_millis(50));
            bad.store(false, Ordering::Relaxed);
            lock(&got).clear();
            open_outputs(&hub.inner, &mut open, &wanted, connect);
            assert_eq!(*lock(&got), [0xFC], "{what}");
            // Once is enough.
            hub.shutdown();
            assert_eq!(*lock(&got), [0xFC], "{what}");
        }
    }

    #[test]
    fn a_clock_whose_driver_panics_can_be_made_anew() {
        let hub = Hub::new(OscHub::new());
        let mut open = Open::default();
        let got = Arc::new(Mutex::new(Vec::new()));
        let bad = Arc::new(AtomicBool::new(false));
        let connect = |_: &str| -> Result<Box<dyn Sink>, String> {
            let (got, bad) = (got.clone(), bad.clone());
            Ok(Box::new(Fake(move |b: &[u8]| {
                assert!(!bad.swap(false, Ordering::Relaxed), "a driver that panics");
                lock(&got).extend_from_slice(b);
                Ok(())
            })))
        };
        open_outputs(&hub.inner, &mut open, &BTreeSet::from(["Drums".to_string()]), connect);
        let clock = hub.clock_to("Drums").unwrap().unwrap();
        play(&clock, "the start", || lock(&got).contains(&0xFA));
        assert!(!clock.lost());
        bad.store(true, Ordering::Relaxed);
        play(&clock, "the panic", || clock.lost());
        lock(&got).clear();
        drop(clock);
        let start = Instant::now();
        let clock = loop {
            if let Some(clock) = hub.clock_to("Drums").unwrap() {
                break clock;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no clock again");
            std::thread::sleep(Duration::from_millis(5));
        };
        play(&clock, "another start", || lock(&got).contains(&0xFA));
        assert_eq!(lock(&got).iter().find(|b| **b != 0xF8), Some(&0xFC), "the device still played");
        hub.shutdown();
    }

    #[test]
    fn a_clock_in_a_driver_that_blocks_holds_up_nobody_and_makes_no_burst() {
        let hub = Hub::new(OscHub::new());
        let mut open = Open::default();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let times = Arc::new(Mutex::new(Vec::new()));
        let sink = {
            let times = times.clone();
            let mut slot = Some((entered_tx, released));
            Fake(move |_: &[u8]| {
                if lock(&times).len() == 5
                    && let Some((entered, released)) = slot.take()
                {
                    entered.send(()).ok();
                    released.recv().ok();
                }
                lock(&times).push(Instant::now());
                Ok(())
            })
        };
        let sink = std::cell::RefCell::new(Some(Box::new(sink) as Box<dyn Sink>));
        open_outputs(&hub.inner, &mut open, &BTreeSet::from(["Slow".to_string()]), |_| {
            sink.take().ok_or_else(|| "opened twice".to_string())
        });
        let clock = hub.clock_to("Slow").unwrap().unwrap();
        play(&clock, "the driver", || entered.try_recv().is_ok());
        // The cook's calls come back while the driver has the clock.
        let start = Instant::now();
        let mut calls = 0;
        play(&clock, "the calls", || {
            hub.show_runs(true);
            hub.output("Slow");
            hub.status();
            calls += 1;
            calls == 60
        });
        assert!(start.elapsed() < Duration::from_secs(5));
        release.send(()).unwrap();
        play(&clock, "clocks after it", || lock(&times).len() >= 40);
        hub.shutdown();
        // At 240 beats per minute a clock lasts 10.4 ms. The one held back is the sixth message.
        let times = lock(&times).clone();
        let after: Vec<Duration> = times.windows(2).skip(5).map(|w| w[1] - w[0]).collect();
        let close = after.iter().filter(|g| **g < Duration::from_millis(5)).count();
        assert!(close <= 2, "a burst: {after:?}");
    }

    #[test]
    fn a_driver_that_never_returns_does_not_hold_up_the_shutdown() {
        let hub = Hub::new(OscHub::new());
        let (stuck, release) = std::sync::mpsc::channel::<()>();
        *lock(&hub.inner.thread) = Some(std::thread::spawn(move || {
            release.recv().ok();
        }));
        let (tx, ended) = std::sync::mpsc::channel();
        let closing = std::thread::spawn(move || {
            hub.shutdown();
            tx.send(()).ok();
        });
        let ended = ended.recv_timeout(Duration::from_secs(10));
        drop(stuck);
        closing.join().unwrap();
        ended.expect("the shutdown waits for the driver");
    }

    #[test]
    fn a_failed_send_opens_the_output_anew() {
        let hub = Hub::new(OscHub::new());
        let mut open = Open::default();
        let wanted = BTreeSet::from(["Pads".to_string()]);
        // The first connection takes one message and fails at the next, the second one works.
        let got = Arc::new(Mutex::new(Vec::new()));
        let opened = AtomicU64::new(0);
        let connect = |_: &str| -> Result<Box<dyn Sink>, String> {
            let first = opened.fetch_add(1, Ordering::Relaxed) == 0;
            let got = got.clone();
            Ok(Box::new(Fake(move |b: &[u8]| {
                let mut got = lock(&got);
                if first && got.len() == 1 {
                    return Err("busy".to_string());
                }
                got.push(b.to_vec());
                Ok(())
            })))
        };
        let on = ("Pads".to_string(), vec![0x90, 36, 100]);
        let off = ("Pads".to_string(), vec![0x90, 36, 0]);
        assert!(open_outputs(&hub.inner, &mut open, &wanted, connect));
        send_one(&hub.inner, &mut open, on.clone());
        assert_eq!(hub.output("Pads").map(|s| (s.connected, s.generation)), Some((true, 1)));
        send_one(&hub.inner, &mut open, off.clone());
        let st = hub.output("Pads").unwrap();
        assert!(!st.connected, "a sender goes on as if the release had been sent");
        assert_eq!((st.sent, st.dropped, st.last_error.as_deref()), (1, 1, Some("busy")));
        assert!(st.error.is_some_and(|e| e.contains("busy")));
        // The next poll: a new generation, for which a sender sends everything again.
        assert!(open_outputs(&hub.inner, &mut open, &wanted, connect));
        let st = hub.output("Pads").unwrap();
        assert_eq!((st.connected, st.generation, st.error), (true, 2, None));
        send_one(&hub.inner, &mut open, off.clone());
        // The hub had released the note already: a sender may not name it any more.
        assert_eq!(*lock(&got), vec![on.1, off.1.clone(), off.1]);
        // Unplugged: closed, with no error that says it is opened again.
        open_outputs(&hub.inner, &mut open, &BTreeSet::new(), connect);
        assert!(hub.output("Pads").is_some_and(|s| !s.connected && s.error.is_none()));
    }

    /// Hands `bytes` to the output `Pads`, one message at a time.
    fn send_all(hub: &Hub, open: &mut Open, messages: &[[u8; 3]]) {
        for m in messages {
            send_one(&hub.inner, open, ("Pads".to_string(), m.to_vec()));
        }
    }

    #[test]
    fn a_release_lost_behind_a_failed_send_is_made_up_for() {
        let hub = Hub::new(OscHub::new());
        let mut open = Open::default();
        let wanted = BTreeSet::from(["Pads".to_string()]);
        // The driver refuses control change 7 while `bad`, and the note 41 while `worse`.
        let got = Arc::new(Mutex::new(Vec::new()));
        let (bad, worse) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(true)));
        let connect = |_: &str| -> Result<Box<dyn Sink>, String> {
            let (got, bad, worse) = (got.clone(), bad.clone(), worse.clone());
            Ok(Box::new(Fake(move |b: &[u8]| {
                if (bad.load(Ordering::Relaxed) && b[..2] == [0xB0, 7])
                    || (worse.load(Ordering::Relaxed) && b == [0x91, 41, 0])
                {
                    return Err("busy".to_string());
                }
                lock(&got).push(b.to_vec());
                Ok(())
            })))
        };
        open_outputs(&hub.inner, &mut open, &wanted, connect);
        // Three notes on, one of them off again; then a control change fails, and the releases
        // that wait behind it find the output closed.
        send_all(&hub, &mut open, &[[0x90, 36, 100], [0x90, 40, 100], [0x91, 41, 100], [0x80, 40, 0]]);
        lock(&got).clear();
        send_all(&hub, &mut open, &[[0xB0, 7, 1], [0x90, 36, 0], [0x91, 41, 0], [0x90, 50, 100]]);
        assert!(lock(&got).is_empty());
        // Opened again, the output takes one release and fails at the other: not open yet.
        open_outputs(&hub.inner, &mut open, &wanted, connect);
        let st = hub.output("Pads").unwrap();
        assert!(!st.connected && st.generation == 1, "{st:?}");
        assert!(st.error.is_some_and(|e| e.contains("busy")));
        // The next poll releases the rest, before a sender sends anything.
        worse.store(false, Ordering::Relaxed);
        open_outputs(&hub.inner, &mut open, &wanted, connect);
        assert_eq!(hub.output("Pads").map(|s| (s.connected, s.generation)), Some((true, 2)));
        assert_eq!(*lock(&got), vec![vec![0x90, 36, 0], vec![0x91, 41, 0]]);
        // Nothing is held now: another opening releases nothing.
        send_all(&hub, &mut open, &[[0xB0, 7, 1]]);
        open_outputs(&hub.inner, &mut open, &wanted, connect);
        assert_eq!(lock(&got).len(), 2);
    }

    #[test]
    fn transport_over_the_rate_only_moves_the_clock() {
        let hub = Hub::new(OscHub::new());
        let mut bytes: Vec<u8> = (0..MAX_RATE).flat_map(|i| [0xB0, 1, (i % 128) as u8]).collect();
        hub.inject("Flood", &bytes, None);
        let woke = Arc::new(AtomicU64::new(0));
        let w = woke.clone();
        let _watch = hub.watch(Arc::new(move || {
            w.fetch_add(1, Ordering::Relaxed);
        }));
        // A sender that goes mad with transport messages: every one still counts for the clock.
        bytes = [0xFA, 0xFC, 0xF2, 16, 0, 0xFB].repeat(10_000);
        hub.inject("Flood", &bytes, None);
        let input = hub.inputs("flood").pop().unwrap();
        assert_eq!(woke.load(Ordering::Relaxed), 1);
        assert_eq!(input.clock.beats, 95.0 / 24.0, "the last song position counts");
        let st = hub.status();
        assert!(
            st.recent.iter().all(|r| matches!(r.event, Event::Control { .. })),
            "transport over the rate goes the whole way: {:?}",
            st.recent.first()
        );
        let i = st.inputs.first().unwrap();
        assert_eq!((i.messages, i.dropped), (MAX_RATE + 40_000, 0));
    }
}
