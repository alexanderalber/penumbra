//! The Pro DJ Link hub: one listener per port while some reader wants it, what the devices
//! said, the keep-alive that makes the players send their status, and a simulated player.
//!
//! - **Listening** binds UDP 50000, 50001 and 50002 on every interface, as Pro DJ Link
//!   needs: the devices broadcast and send to fixed ports. A port another program holds
//!   (rekordbox on the same machine) is tried again every second, and the reader sees why.
//! - **Joining** (a reader asks for it with a device number): once a device has been heard,
//!   the hub sends a player's keep-alive every 1.5 s from the interface that reaches it, to the
//!   broadcast address and to every device. The players then send their status (play, master,
//!   on air) to port 50002. Nothing is sent before a device was heard, so a network without DJ
//!   gear sees nothing of it. A device that already holds the number stops the sending.
//! - **Readers** ([`Link::reader`]) get a snapshot and a call when something changed: a beat,
//!   a device coming or going, play, master or on air. The last reader dropped stops the
//!   listeners.
//! - **Simulation** ([`Link::simulate`]): players inside the process that send what real ones
//!   would, for trying a project without a device. The packets go through the same reading as
//!   those from the network.
//!
//! Hostile input: every datagram goes through [`crate::packet::parse`], devices are kept for
//! at most [`MAX_DEVICES`], and one that falls silent for [`GONE`] is forgotten.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use penumbra_core::lock;
use penumbra_core::udp::Inbox;
use serde::Serialize;

use crate::follow::{Beats, Kind, STATUS_FRESH, Seen, Status as SeenStatus};
use crate::nic::{self, Local};
use crate::packet::{self, ANNOUNCE_PORT, BEAT_PORT, Packet, STATUS_PORT, flag};

/// Devices kept at most; a DJ network has a handful.
pub const MAX_DEVICES: usize = 32;
/// A device silent this long is forgotten.
pub const GONE: Duration = Duration::from_secs(5);
/// How often the keep-alive goes out while joined.
pub const KEEP_ALIVE: Duration = Duration::from_millis(1500);
/// The name this machine goes by on the network.
pub const NAME: &str = "penumbra";
/// The device number other tools use for a listening computer: outside the players' 1 to 6.
pub const DEFAULT_NUMBER: u8 = 7;
/// How long one receive blocks, and so how fast a listener notices a stop.
const RECV_TIMEOUT: Duration = Duration::from_millis(100);
/// How often a port that could not be bound is tried again.
const RETRY: Duration = Duration::from_secs(1);
/// Players a simulation may have.
pub const MAX_SIMULATED: u8 = 4;

/// One port's listener, as the status shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PortStatus {
    pub port: u16,
    pub open: bool,
    /// Why it could not be bound (tried again every second).
    pub error: Option<String>,
}

/// The keep-alive, as the status shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct JoinStatus {
    /// The number asked for, `None` while no reader wants to join.
    pub number: Option<u8>,
    /// This machine's address towards the devices, once one was heard.
    pub address: Option<String>,
    /// Where the keep-alive is broadcast.
    pub broadcast: Option<String>,
    /// Keep-alives sent.
    pub sent: u64,
    /// Why nothing is sent: the number is taken, sending failed.
    pub problem: Option<String>,
}

/// One device, as readers and the status see it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Device {
    pub number: u8,
    pub name: String,
    pub kind: Kind,
    pub address: Option<String>,
    pub playing: bool,
    pub master: bool,
    pub on_air: bool,
    /// Tempo with the pitch in.
    pub bpm: f64,
    /// Its beat packets come.
    pub beating: bool,
    /// It sends its status (only to a machine that joined).
    pub status: bool,
    /// A simulated player.
    pub simulated: bool,
    /// Seconds since it was last heard.
    pub age: f64,
}

/// `prolink.status`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub readers: Vec<String>,
    pub ports: Vec<PortStatus>,
    pub join: JoinStatus,
    pub devices: Vec<Device>,
    /// Packets read, all ports.
    pub packets: u64,
    /// Datagrams that were no packet this reads.
    pub dropped: u64,
    /// Simulated players, 0 for none.
    pub simulated: u8,
}

/// What a reader gets.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    /// The devices, for [`crate::follow`].
    pub seen: Vec<Seen>,
    pub devices: Vec<Device>,
    pub ports: Vec<PortStatus>,
    pub join: JoinStatus,
}

struct Entry {
    number: u8,
    name: String,
    ip: Option<Ipv4Addr>,
    kind: Kind,
    last: Instant,
    beats: Option<Beats>,
    status: Option<SeenStatus>,
    simulated: bool,
}

impl Entry {
    fn seen(&self) -> Seen {
        Seen { number: self.number, kind: self.kind, beats: self.beats, status: self.status }
    }

    fn device(&self, now: Instant) -> Device {
        let s = self.seen();
        Device {
            number: self.number,
            name: self.name.clone(),
            kind: self.kind,
            address: self.ip.map(|ip| ip.to_string()),
            playing: s.playing(now),
            master: s.master(now),
            on_air: self
                .status
                .is_some_and(|st| st.on_air && now.saturating_duration_since(st.at) <= STATUS_FRESH),
            bpm: s.bpm(now),
            beating: self.beats.is_some_and(|b| b.live(now)),
            status: self.status.is_some_and(|st| now.saturating_duration_since(st.at) <= STATUS_FRESH),
            simulated: self.simulated,
            age: now.saturating_duration_since(self.last).as_secs_f64(),
        }
    }
}

/// The kind of a device from its number and the kind byte of its keep-alive. Players are 1 to
/// 6, mixers from 33 (0x21).
fn kind_of(number: u8, byte: Option<u8>) -> Kind {
    match (number, byte) {
        (1..=6, _) => Kind::Player,
        (0x21..=0x28, _) | (_, Some(2 | 3)) => Kind::Mixer,
        _ => Kind::Computer,
    }
}

#[derive(Default)]
struct State {
    devices: BTreeMap<u8, Entry>,
    ports: BTreeMap<u16, PortStatus>,
    join: JoinStatus,
    /// When a device with this machine's number was last heard. Kept apart from `devices`, which
    /// may have no room for it.
    conflict: Option<Instant>,
    /// The interface the keep-alive goes out on, found towards this device address.
    local: Option<(Ipv4Addr, Local)>,
    packets: u64,
    dropped: u64,
}

struct Want {
    label: String,
    join: Option<u8>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

struct Running {
    stop: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
}

struct Inner {
    state: Mutex<State>,
    readers: Mutex<BTreeMap<u64, Want>>,
    running: Mutex<Option<Running>>,
    /// Listeners whose last reader left, until they have ended.
    stopping: Mutex<Vec<JoinHandle<()>>>,
    simulation: Mutex<Option<(u8, Running)>>,
    next: AtomicU64,
    /// The interface the listeners bind, `None` for none at all (tests).
    interface: Option<Ipv4Addr>,
}

/// The Pro DJ Link side of the process. Cheap to clone.
#[derive(Clone)]
pub struct Link {
    inner: Arc<Inner>,
}

impl Default for Link {
    fn default() -> Self {
        Self::new()
    }
}

/// One reader's way in. Dropping it forgets the reader; the last one stops the listeners.
pub struct Reader {
    inner: Arc<Inner>,
    id: u64,
}

impl Link {
    /// Listens on every interface once a reader asks.
    pub fn new() -> Self {
        Self::on(Some(Ipv4Addr::UNSPECIFIED))
    }

    /// Opens no port: readers see only simulated and injected packets. For tests, which must
    /// not open ports on the network (Windows asks about each new test program).
    pub fn offline() -> Self {
        Self::on(None)
    }

    /// Listens on `interface` (the loopback in tests), or nowhere for `None`.
    pub fn on(interface: Option<Ipv4Addr>) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State::default()),
                readers: Mutex::new(BTreeMap::new()),
                running: Mutex::new(None),
                stopping: Mutex::new(Vec::new()),
                simulation: Mutex::new(None),
                next: AtomicU64::new(1),
                interface,
            }),
        }
    }

    /// A reader, starting the listeners if it is the first. `label` names it in the status
    /// (a node path); `join` is the device number to announce, `None` to only listen; `wake`
    /// is called when something changed.
    pub fn reader(
        &self,
        label: &str,
        join: Option<u8>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Reader, String> {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.inner.readers).insert(id, Want { label: label.to_string(), join, wake });
        self.inner.update_join();
        let mut running = lock(&self.inner.running);
        if running.is_none()
            && let Some(interface) = self.inner.interface
        {
            reap(&self.inner.stopping);
            let stop = Arc::new(AtomicBool::new(false));
            let mut handles = Vec::new();
            for port in [ANNOUNCE_PORT, BEAT_PORT, STATUS_PORT] {
                let (inner, halt) = (self.inner.clone(), stop.clone());
                let spawned = std::thread::Builder::new()
                    .name(format!("prolink {port}"))
                    .spawn(move || listen_guarded(&inner, interface, port, &halt));
                match spawned {
                    Ok(h) => handles.push(h),
                    Err(e) => {
                        stop.store(true, Ordering::Release);
                        lock(&self.inner.stopping).extend(handles);
                        lock(&self.inner.readers).remove(&id);
                        return Err(format!("cannot start the Pro DJ Link listener: {e}"));
                    }
                }
            }
            *running = Some(Running { stop, handles });
        }
        Ok(Reader { inner: self.inner.clone(), id })
    }

    /// Takes a datagram in as if it had arrived on `port` from `from`: for trying a project
    /// without a device (`prolink.inject`).
    pub fn inject(&self, port: u16, bytes: &[u8], from: Ipv4Addr) {
        self.inner.take(port, bytes, from, Instant::now(), false);
    }

    /// Starts `players` simulated players (1 to [`MAX_SIMULATED`]) at `bpm` with `pitch`, player
    /// 1 the master; 0 stops them. They are there whether or not a reader listens.
    pub fn simulate(&self, players: u8, bpm: f64, pitch: f64) -> Result<(), String> {
        let old = lock(&self.inner.simulation).take();
        if let Some((n, r)) = old {
            r.stop.store(true, Ordering::Release);
            for h in r.handles {
                h.join().ok();
            }
            let mut st = lock(&self.inner.state);
            st.devices.retain(|_, d| !d.simulated || d.number > n);
            drop(st);
            self.inner.wake_all();
        }
        let players = players.min(MAX_SIMULATED);
        if players == 0 {
            return Ok(());
        }
        if !(bpm.is_finite() && (20.0..=400.0).contains(&bpm)) {
            return Err("`bpm` is 20 to 400".to_string());
        }
        let pitch = if pitch.is_finite() { pitch.clamp(-100.0, 100.0) } else { 0.0 };
        let stop = Arc::new(AtomicBool::new(false));
        let (inner, s) = (self.inner.clone(), stop.clone());
        let h = std::thread::Builder::new()
            .name("prolink simulation".to_string())
            .spawn(move || simulate(&inner, players, bpm, pitch, &s))
            .map_err(|e| format!("cannot start the simulation: {e}"))?;
        *lock(&self.inner.simulation) = Some((players, Running { stop, handles: vec![h] }));
        Ok(())
    }

    pub fn status(&self) -> Status {
        let now = Instant::now();
        let readers = lock(&self.inner.readers).values().map(|w| w.label.clone()).collect();
        let simulated = lock(&self.inner.simulation).as_ref().map_or(0, |(n, _)| *n);
        let st = lock(&self.inner.state);
        Status {
            readers,
            ports: st.ports.values().cloned().collect(),
            join: st.join.clone(),
            devices: st.devices.values().map(|d| d.device(now)).collect(),
            packets: st.packets,
            dropped: st.dropped,
            simulated,
        }
    }

    /// Stops the listeners and the simulation and waits for their threads.
    pub fn shutdown(&self) {
        self.simulate(0, 0.0, 0.0).ok();
        let running = lock(&self.inner.running).take();
        if let Some(r) = running {
            r.stop.store(true, Ordering::Release);
            for h in r.handles {
                h.join().ok();
            }
        }
        for h in std::mem::take(&mut *lock(&self.inner.stopping)) {
            h.join().ok();
        }
    }
}

/// Joins the listeners that have ended.
fn reap(stopping: &Mutex<Vec<JoinHandle<()>>>) {
    let mut s = lock(stopping);
    let (done, running): (Vec<_>, Vec<_>) = s.drain(..).partition(JoinHandle::is_finished);
    *s = running;
    drop(s);
    for h in done {
        h.join().ok();
    }
}

impl Reader {
    /// What the devices said, at `now`.
    pub fn read(&self, now: Instant) -> Reading {
        let st = lock(&self.inner.state);
        Reading {
            seen: st.devices.values().map(Entry::seen).collect(),
            devices: st.devices.values().map(|d| d.device(now)).collect(),
            ports: st.ports.values().cloned().collect(),
            join: st.join.clone(),
        }
    }

    /// Changes the device number this reader announces, `None` to only listen.
    pub fn set_join(&self, join: Option<u8>) {
        let changed = {
            let mut readers = lock(&self.inner.readers);
            match readers.get_mut(&self.id) {
                Some(w) if w.join != join => {
                    w.join = join;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.inner.update_join();
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let empty = {
            let mut readers = lock(&self.inner.readers);
            readers.remove(&self.id);
            readers.is_empty()
        };
        self.inner.update_join();
        if !empty {
            return;
        }
        let mut running = lock(&self.inner.running);
        // A reader may have come between the two locks; only an empty hub stops.
        if lock(&self.inner.readers).is_empty()
            && let Some(r) = running.take()
        {
            r.stop.store(true, Ordering::Release);
            lock(&self.inner.stopping).extend(r.handles);
            let mut st = lock(&self.inner.state);
            st.ports.clear();
            st.devices.retain(|_, d| d.simulated);
        }
    }
}

impl Inner {
    fn wake_all(&self) {
        let wakers: Vec<_> = lock(&self.readers).values().map(|w| w.wake.clone()).collect();
        for w in wakers {
            w();
        }
    }

    /// The number the first reader that joins asks for.
    fn update_join(&self) {
        let number = lock(&self.readers).values().find_map(|w| w.join);
        let mut st = lock(&self.state);
        if st.join.number != number {
            st.join = JoinStatus { number, ..JoinStatus::default() };
            st.local = None;
            st.conflict = None;
        }
    }

    fn set_port(&self, port: u16, open: bool, error: Option<String>) {
        let changed = {
            let mut st = lock(&self.state);
            let p = st.ports.entry(port).or_insert_with(|| PortStatus { port, ..PortStatus::default() });
            let changed = p.open != open || p.error != error;
            p.open = open;
            p.error = error;
            changed
        };
        if changed {
            self.wake_all();
        }
    }

    /// Takes one datagram in; wakes the readers when it changed something they see.
    fn take(&self, port: u16, bytes: &[u8], from: Ipv4Addr, now: Instant, simulated: bool) {
        let changed = {
            let mut st = lock(&self.state);
            let Some(p) = packet::parse(port, bytes) else {
                st.dropped += 1;
                return;
            };
            st.packets += 1;
            take_packet(&mut st, p, from, now, simulated)
        };
        if changed {
            self.wake_all();
        }
    }

    /// Forgets devices silent for [`GONE`], and a number conflict when its device is.
    fn expire(&self, now: Instant) {
        let changed = {
            let mut st = lock(&self.state);
            let before = st.devices.len();
            st.devices.retain(|_, d| now.saturating_duration_since(d.last) <= GONE);
            let mut changed = st.devices.len() != before;
            if st.conflict.is_some_and(|at| now.saturating_duration_since(at) > GONE) {
                st.conflict = None;
                st.join.problem = None;
                changed = true;
            }
            changed
        };
        if changed {
            self.wake_all();
        }
    }
}

/// Applies one packet to the state; whether a reader would see a difference.
fn take_packet(st: &mut State, p: Packet, from: Ipv4Addr, now: Instant, simulated: bool) -> bool {
    let number = match &p {
        Packet::KeepAlive(k) => k.number,
        Packet::Beat(b) => b.number,
        Packet::Player(s) => s.number,
        Packet::Mixer(m) => m.number,
    };
    if number == 0 {
        return false;
    }
    let own = st.join.number == Some(number) && st.local.as_ref().is_some_and(|(_, l)| l.ip == from);
    if own && !simulated {
        // This machine's own keep-alive, heard back.
        return false;
    }
    if st.join.number == Some(number) && !simulated {
        if let Packet::KeepAlive(k) = &p {
            st.conflict = Some(now);
            st.join.problem = Some(format!(
                "device number {} is taken by {} ({}); choose another `number`",
                k.number, k.name, k.ip
            ));
        } else if st.conflict.is_some() {
            st.conflict = Some(now);
        }
    }
    let fresh = !st.devices.contains_key(&number);
    if fresh && st.devices.len() >= MAX_DEVICES {
        return false;
    }
    let name = match &p {
        Packet::KeepAlive(k) => k.name.clone(),
        Packet::Beat(b) => b.name.clone(),
        Packet::Player(s) => s.name.clone(),
        Packet::Mixer(m) => m.name.clone(),
    };
    let kind_byte = if let Packet::KeepAlive(k) = &p { Some(k.kind) } else { None };
    let e = st.devices.entry(number).or_insert_with(|| Entry {
        number,
        name: name.clone(),
        ip: None,
        kind: kind_of(number, kind_byte),
        last: now,
        beats: None,
        status: None,
        simulated,
    });
    e.last = now;
    if !name.is_empty() {
        e.name = name;
    }
    if !from.is_unspecified() {
        e.ip = Some(from);
    }
    if kind_byte.is_some() {
        e.kind = kind_of(number, kind_byte);
    }
    match p {
        Packet::KeepAlive(_) => fresh,
        Packet::Beat(b) => {
            let (count, since) = match e.beats {
                Some(old) if old.live(now) => (old.count + 1, old.since),
                Some(old) => (old.count + 1, now),
                None => (1, now),
            };
            e.beats = Some(Beats {
                at: now,
                track_bpm: b.bpm,
                pitch: b.pitch,
                beat_in_bar: b.beat_in_bar,
                count,
                since,
            });
            true
        }
        Packet::Player(s) => {
            let new = SeenStatus {
                at: now,
                playing: s.playing(),
                master: s.flags & flag::MASTER != 0,
                on_air: s.flags & flag::ON_AIR != 0,
                track_bpm: s.bpm,
                pitch: s.pitch,
            };
            let old = e.status.replace(new);
            fresh
                || old.is_none_or(|o| {
                    o.playing != new.playing
                        || o.master != new.master
                        || o.on_air != new.on_air
                        || o.track_bpm != new.track_bpm
                        || (o.pitch - new.pitch).abs() > 1e-6
                        || now.saturating_duration_since(o.at) > STATUS_FRESH
                })
        }
        Packet::Mixer(m) => {
            let new = SeenStatus {
                at: now,
                playing: true,
                master: m.flags & flag::MASTER != 0,
                on_air: false,
                track_bpm: None,
                pitch: 0.0,
            };
            let old = e.status.replace(new);
            fresh
                || old.is_none_or(|o| {
                    o.master != new.master || now.saturating_duration_since(o.at) > STATUS_FRESH
                })
        }
    }
}

fn listen_guarded(inner: &Arc<Inner>, interface: Ipv4Addr, port: u16, stop: &AtomicBool) {
    // A panic in here must not take the process along; the port then stays closed.
    let outcome =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listen(inner, interface, port, stop)));
    if outcome.is_err() {
        inner.set_port(
            port,
            false,
            Some("the listener failed; remove and add the node to restart it".to_string()),
        );
    }
}

fn bind(interface: Ipv4Addr, port: u16) -> Result<Inbox, String> {
    let s = UdpSocket::bind((interface, port)).map_err(|e| {
        format!("cannot listen on UDP port {port} ({e}); another program may hold it, such as rekordbox on this machine")
    })?;
    if port == ANNOUNCE_PORT {
        s.set_broadcast(true).map_err(|e| format!("cannot send broadcasts: {e}"))?;
    }
    Inbox::new(s).map_err(|e| format!("cannot set up the socket: {e}"))
}

fn listen(inner: &Arc<Inner>, interface: Ipv4Addr, port: u16, stop: &AtomicBool) {
    let mut socket: Option<Inbox> = None;
    let mut retry_at: Option<Instant> = None;
    let mut next_keep_alive = Instant::now();
    let mut buf = vec![0u8; 2048];
    while !stop.load(Ordering::Acquire) {
        if socket.is_none() && retry_at.is_none_or(|t| Instant::now() >= t) {
            match bind(interface, port) {
                Ok(s) => {
                    socket = Some(s);
                    retry_at = None;
                    inner.set_port(port, true, None);
                }
                Err(e) => {
                    retry_at = Some(Instant::now() + RETRY);
                    inner.set_port(port, false, Some(e));
                }
            }
        }
        let Some(s) = socket.as_ref() else {
            std::thread::sleep(RECV_TIMEOUT);
            continue;
        };
        match s.receive(&mut buf, RECV_TIMEOUT) {
            Ok(Some((n, from))) => {
                let now = Instant::now();
                if let SocketAddr::V4(from) = from {
                    inner.take(port, buf.get(..n).unwrap_or_default(), *from.ip(), now, false);
                }
            }
            Ok(None) => {}
            Err(e) => {
                socket = None;
                retry_at = Some(Instant::now() + RETRY);
                inner.set_port(port, false, Some(format!("receiving failed: {e}")));
                continue;
            }
        }
        if port == ANNOUNCE_PORT {
            let now = Instant::now();
            inner.expire(now);
            if now >= next_keep_alive {
                next_keep_alive = now + KEEP_ALIVE;
                keep_alive(inner, s.socket());
            }
        }
    }
    lock(&inner.state).ports.remove(&port);
}

/// Sends this machine's keep-alive, when a reader wants to join and a device was heard.
fn keep_alive(inner: &Inner, s: &UdpSocket) {
    let (number, targets, local) = {
        let mut st = lock(&inner.state);
        let Some(number) = st.join.number else { return };
        if st.conflict.is_some() {
            return;
        }
        let targets: Vec<Ipv4Addr> = st
            .devices
            .values()
            .filter(|d| !d.simulated)
            .filter_map(|d| d.ip)
            .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
            .collect();
        let Some(first) = targets.first().copied() else { return };
        let local = match st.local {
            Some((towards, l)) if targets.contains(&towards) => l,
            _ => {
                let Some(l) = nic::towards(first) else {
                    st.join.problem = Some(format!("no route to {first}"));
                    return;
                };
                st.local = Some((first, l));
                st.join.address = Some(l.ip.to_string());
                st.join.broadcast = Some(l.broadcast.to_string());
                l
            }
        };
        (number, targets, local)
    };
    let p = packet::keep_alive(number, NAME, local.mac, local.ip);
    let mut sent = 0;
    let mut error = None;
    for to in std::iter::once(local.broadcast).chain(targets) {
        match s.send_to(&p, (to, ANNOUNCE_PORT)) {
            Ok(_) => sent += 1,
            Err(e) => error = Some(format!("sending the keep-alive to {to} failed: {e}")),
        }
    }
    let mut st = lock(&inner.state);
    st.join.sent += u64::from(sent > 0);
    if st.conflict.is_none() {
        st.join.problem = error;
    }
}

/// The simulated players: keep-alives every 1.5 s, status every 200 ms, a beat packet on
/// every beat. Player 1 is the master; the others play at the same tempo, a little apart.
fn simulate(inner: &Inner, players: u8, bpm: f64, pitch: f64, stop: &AtomicBool) {
    let start = Instant::now();
    let tempo = bpm * (1.0 + pitch / 100.0);
    let interval = Duration::from_secs_f64(60.0 / tempo.max(1.0));
    let ip = |n: u8| Ipv4Addr::new(127, 0, 0, 10 + n);
    let name = |n: u8| format!("simulated {n}");
    let mut beats: Vec<(Instant, u64)> =
        (1..=players).map(|n| (start + interval.mul_f64(f64::from(n - 1) * 0.25), 0)).collect();
    let mut next_status = start;
    let mut next_alive = start;
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        if now >= next_alive {
            next_alive = now + KEEP_ALIVE;
            for n in 1..=players {
                inner.take(ANNOUNCE_PORT, &packet::make::announce(n, &name(n), ip(n)), ip(n), now, true);
            }
        }
        if now >= next_status {
            next_status = now + Duration::from_millis(200);
            for n in 1..=players {
                let flags = flag::PLAYING | flag::ON_AIR | flag::SYNC | if n == 1 { flag::MASTER } else { 0 };
                let p = packet::make::player(n, &name(n), flags, 0x03, bpm, pitch);
                inner.take(STATUS_PORT, &p, ip(n), now, true);
            }
        }
        for (i, (at, count)) in beats.iter_mut().enumerate() {
            if now >= *at {
                let n = u8::try_from(i + 1).unwrap_or(1);
                // `as`: 0 to 3, plus one.
                let in_bar = (*count % 4) as u8 + 1;
                inner.take(BEAT_PORT, &packet::make::beat(n, &name(n), bpm, pitch, in_bar), ip(n), now, true);
                *count += 1;
                *at += interval;
            }
        }
        let next = beats.iter().map(|(at, _)| *at).chain([next_status, next_alive]).min().unwrap_or(now);
        std::thread::sleep(next.saturating_duration_since(Instant::now()).min(Duration::from_millis(50)));
    }
}

#[cfg(test)]
mod tests {
    use penumbra_core::scratch::eventually;

    use super::*;
    use crate::follow::{Why, choose, follow};
    use crate::packet::make;

    fn quiet() -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(|| {})
    }

    #[test]
    fn packets_make_devices_and_beats() {
        let link = Link::offline();
        let ip = Ipv4Addr::new(169, 254, 0, 2);
        link.inject(ANNOUNCE_PORT, &make::announce(2, "CDJ-3000", ip), ip);
        link.inject(BEAT_PORT, &make::beat(2, "CDJ-3000", 126.0, 0.0, 4), ip);
        link.inject(BEAT_PORT, &[1, 2, 3], ip);
        let st = link.status();
        assert_eq!((st.packets, st.dropped), (2, 1));
        let d = &st.devices[0];
        assert_eq!((d.number, d.kind, d.name.as_str()), (2, Kind::Player, "CDJ-3000"));
        assert!(d.beating && d.playing && (d.bpm - 126.0).abs() < 1e-9);
        assert_eq!(d.address.as_deref(), Some("169.254.0.2"));
    }

    #[test]
    fn a_simulated_master_is_followed() {
        let link = Link::offline();
        link.simulate(2, 120.0, 0.0).unwrap();
        // The listeners start with the reader; the simulation runs without them too.
        let seen = || -> Vec<_> { lock(&link.inner.state).devices.values().map(Entry::seen).collect() };
        eventually("a beat of the master", || {
            let now = Instant::now();
            let devices = seen();
            choose(&devices, 0, now) == Some((1, Why::Master)) && follow(&devices, 1, now, 0.0).beats >= 1.0
        });
        assert_eq!(link.status().simulated, 2);
        let devices = seen();
        let now = Instant::now();
        assert_eq!(choose(&devices, 0, now), Some((1, Why::Master)));
        let f = follow(&devices, 1, now, 0.0);
        assert!(f.beating && f.playing && (f.bpm - 120.0).abs() < 1e-9, "{f:?}");
        assert!(f.beats >= 1.0, "{f:?}");
        link.simulate(0, 0.0, 0.0).unwrap();
        assert!(link.status().devices.is_empty());
        assert!(link.simulate(1, 1000.0, 0.0).is_err());
    }

    #[test]
    fn a_number_conflict_ends_with_its_device_also_with_no_room_for_it() {
        let link = Link::offline();
        let _reader = link.reader("test", Some(200), quiet()).unwrap();
        let ip = |n: u8| Ipv4Addr::new(169, 254, 0, n);
        let start = Instant::now();
        let announce = |n: u8, secs: u64| {
            let now = start + Duration::from_secs(secs);
            link.inner.take(ANNOUNCE_PORT, &make::announce(n, "CDJ-3000", ip(n)), ip(n), now, false);
            link.inner.expire(now);
        };
        let all = |secs: u64| (1..=u8::try_from(MAX_DEVICES).unwrap()).for_each(|n| announce(n, secs));
        all(0);
        announce(200, 0);
        assert_eq!(link.status().devices.len(), MAX_DEVICES);
        assert!(link.status().join.problem.is_some_and(|p| p.contains("taken")));
        // It stays while the device is heard, and goes when it has fallen silent; the others stay.
        all(4);
        announce(200, 4);
        all(8);
        assert!(link.status().join.problem.is_some());
        all(10);
        assert_eq!(link.status().join.problem, None);
        assert_eq!(link.status().devices.len(), MAX_DEVICES);
    }

    #[test]
    fn joining_announces_once_a_device_is_heard() {
        // The real ports on the loopback only: no firewall question. Skipped where another
        // program holds them.
        let link = Link::on(Some(Ipv4Addr::LOCALHOST));
        let reader = link.reader("test", Some(9), quiet()).unwrap();
        eventually("the ports", || {
            let ports = link.status().ports;
            !ports.is_empty() && ports.iter().all(|p| p.open || p.error.is_some())
        });
        let st = link.status();
        if st.ports.iter().any(|p| !p.open) {
            eprintln!("skipped: {:?}", st.ports);
            return;
        }
        assert_eq!(st.join.sent, 0, "nothing is sent before a device was heard");
        // A device on the loopback: the keep-alive goes out towards it.
        let ip = Ipv4Addr::LOCALHOST;
        let s = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        // A datagram larger than any packet does not close the port under the next one.
        // Both again until they are heard, as players do: UDP may lose one.
        eventually("the device", || {
            s.send_to(&[0; 4000], (ip, ANNOUNCE_PORT)).unwrap();
            s.send_to(&make::announce(3, "XDJ-1000MK2", ip), (ip, ANNOUNCE_PORT)).unwrap();
            link.status().devices.iter().any(|d| d.number == 3)
        });
        // Longer than a keep-alive's interval.
        std::thread::sleep(Duration::from_millis(1800));
        let st = link.status();
        // The loopback address is no target; nothing went out and nothing broke.
        assert_eq!(st.join.problem, None, "{st:?}");
        // A device holding the number stops the sending.
        link.inject(
            ANNOUNCE_PORT,
            &make::announce(9, "CDJ-3000", Ipv4Addr::new(10, 1, 1, 1)),
            Ipv4Addr::new(10, 1, 1, 1),
        );
        assert!(link.status().join.problem.is_some_and(|p| p.contains("taken")));
        drop(reader);
        link.shutdown();
        assert!(link.status().ports.is_empty());
    }
}
