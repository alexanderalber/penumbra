//! The Pro DJ Link packets this crate reads, and the keep-alive it sends.
//!
//! Layouts follow Deep Symmetry's analysis of the protocol
//! (<https://djl-analysis.deepsymmetry.org>). Every packet starts with the same ten bytes
//! ([`HEADER`]) and names its type at offset 0x0a. Every reader here checks the length before
//! it reads and returns `None` for anything it does not know: the network is hostile input.
//!
//! - Port 50000: keep-alives (type 0x06), every device about every 1.5 s. Name, number, address.
//! - Port 50001: beat packets (type 0x28) from a player on every beat while it plays an analysed
//!   track, and from a mixer on every beat of the tempo master.
//! - Port 50002: status packets, sent only to devices that announced themselves: players
//!   (type 0x0a) with play state, master, on air, tempo and pitch; mixers (type 0x29) with the
//!   master flag.

use std::net::Ipv4Addr;

/// The ten bytes every Pro DJ Link packet starts with (`Qspt1WmJOL`).
pub const HEADER: [u8; 10] = *b"Qspt1WmJOL";
/// Keep-alives and device numbers.
pub const ANNOUNCE_PORT: u16 = 50000;
/// Beat packets.
pub const BEAT_PORT: u16 = 50001;
/// Status packets.
pub const STATUS_PORT: u16 = 50002;
/// Length of the keep-alive [`keep_alive`] makes.
pub const KEEP_ALIVE_LEN: usize = 0x36;
/// A pitch of 0 % on the wire; twice this is +100 %.
const PITCH_ZERO: f64 = 1_048_576.0;

/// Flag bits of a player's status packet (offset 0x89) and a mixer's (offset 0x27).
pub mod flag {
    pub const ON_AIR: u8 = 1 << 3;
    pub const SYNC: u8 = 1 << 4;
    pub const MASTER: u8 = 1 << 5;
    pub const PLAYING: u8 = 1 << 6;
}

/// One packet, as far as this crate reads it.
#[derive(Clone, Debug, PartialEq)]
pub enum Packet {
    /// A device says it is there (port 50000).
    KeepAlive(KeepAlive),
    /// A beat (port 50001).
    Beat(Beat),
    /// A player's status (port 50002).
    Player(PlayerStatus),
    /// A mixer's status (port 50002).
    Mixer(MixerStatus),
}

#[derive(Clone, Debug, PartialEq)]
pub struct KeepAlive {
    pub number: u8,
    pub name: String,
    pub mac: [u8; 6],
    pub ip: Ipv4Addr,
    /// The kind of device as it says: 1 player, 2 or 3 mixer, 4 a computer with rekordbox.
    pub kind: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Beat {
    pub number: u8,
    pub name: String,
    /// The track's tempo (without the pitch), in beats per minute.
    pub bpm: f64,
    /// The pitch in percent: 0 plays at the track's tempo, 8 is 8 % faster.
    pub pitch: f64,
    /// Beat within the bar, 1 to 4.
    pub beat_in_bar: u8,
    /// Milliseconds to the next beat at 0 % pitch; `None` when the track ends first.
    pub next_beat_ms: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerStatus {
    pub number: u8,
    pub name: String,
    /// The flags at 0x89 ([`flag`]).
    pub flags: u8,
    /// The play state at 0x7b: 3 playing, 4 looping, 5 paused, 6 at cue, 0 no track.
    pub play_state: u8,
    /// The track's tempo, `None` without a track.
    pub bpm: Option<f64>,
    pub pitch: f64,
    /// The beat number in the track, `None` without an analysed track.
    pub beat: Option<u32>,
    /// Beat within the bar, 1 to 4, 0 without an analysed track.
    pub beat_in_bar: u8,
}

impl PlayerStatus {
    /// Moving through the track: playing, looping, cue play.
    pub fn playing(&self) -> bool {
        matches!(self.play_state, 0x03 | 0x04 | 0x07 | 0x12)
            || (self.play_state == 0x08 && self.flags & flag::PLAYING != 0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MixerStatus {
    pub number: u8,
    pub name: String,
    /// The flags at 0x27 ([`flag`]); only the master bit means something.
    pub flags: u8,
}

fn u16_at(p: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*p.get(at)?, *p.get(at + 1)?]))
}

fn u32_at(p: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*p.get(at)?, *p.get(at + 1)?, *p.get(at + 2)?, *p.get(at + 3)?]))
}

/// A name padded with zeros, cut at the first zero; bytes that are no ASCII text are left out.
fn name_at(p: &[u8], at: usize, len: usize) -> Option<String> {
    let bytes = p.get(at..at + len)?;
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    Some(
        bytes
            .get(..end)?
            .iter()
            .filter(|b| b.is_ascii_graphic() || **b == b' ')
            .map(|b| char::from(*b))
            .collect::<String>()
            .trim()
            .to_string(),
    )
}

/// Pitch in percent from its four bytes on the wire.
fn pitch_of(raw: u32) -> f64 {
    let p = (f64::from(raw) - PITCH_ZERO) / PITCH_ZERO * 100.0;
    // A pitch past ±100 % is no pitch a player has.
    if p.is_finite() { p.clamp(-100.0, 100.0) } else { 0.0 }
}

/// Tempo from its two bytes (100 times the tempo); `None` for 0xffff, "no track".
fn bpm_of(raw: u16) -> Option<f64> {
    (raw != 0xffff && raw != 0).then(|| f64::from(raw) / 100.0)
}

/// Reads a datagram that arrived on `port`; `None` for anything else.
pub fn parse(port: u16, p: &[u8]) -> Option<Packet> {
    if p.get(..HEADER.len())? != HEADER {
        return None;
    }
    let kind = *p.get(0x0a)?;
    match (port, kind) {
        (ANNOUNCE_PORT, 0x06) => {
            if p.len() < KEEP_ALIVE_LEN {
                return None;
            }
            let mut mac = [0u8; 6];
            mac.copy_from_slice(p.get(0x26..0x2c)?);
            let ip = Ipv4Addr::new(*p.get(0x2c)?, *p.get(0x2d)?, *p.get(0x2e)?, *p.get(0x2f)?);
            Some(Packet::KeepAlive(KeepAlive {
                number: *p.get(0x24)?,
                name: name_at(p, 0x0c, 20)?,
                mac,
                ip,
                kind: *p.get(0x34)?,
            }))
        }
        (BEAT_PORT, 0x28) => {
            if p.len() < 0x60 {
                return None;
            }
            let next = u32_at(p, 0x24)?;
            Some(Packet::Beat(Beat {
                number: *p.get(0x21)?,
                name: name_at(p, 0x0b, 20)?,
                bpm: bpm_of(u16_at(p, 0x5a)?)?,
                pitch: pitch_of(u32_at(p, 0x54)?),
                beat_in_bar: (*p.get(0x5c)?).clamp(1, 4),
                next_beat_ms: (next != u32::MAX).then_some(next),
            }))
        }
        (STATUS_PORT, 0x0a) => {
            // The shortest players' status (pre-nexus) is 0xd0 bytes; everything read here
            // lies below 0xa7.
            if p.len() < 0xa7 {
                return None;
            }
            let beat = u32_at(p, 0xa0)?;
            Some(Packet::Player(PlayerStatus {
                number: *p.get(0x21)?,
                name: name_at(p, 0x0b, 20)?,
                flags: *p.get(0x89)?,
                play_state: *p.get(0x7b)?,
                bpm: bpm_of(u16_at(p, 0x92)?),
                pitch: pitch_of(u32_at(p, 0x8c)?),
                beat: (beat != u32::MAX).then_some(beat),
                beat_in_bar: (*p.get(0xa6)?).min(4),
            }))
        }
        (STATUS_PORT, 0x29) => {
            if p.len() < 0x28 {
                return None;
            }
            Some(Packet::Mixer(MixerStatus {
                number: *p.get(0x21)?,
                name: name_at(p, 0x0b, 20)?,
                flags: *p.get(0x27)?,
            }))
        }
        _ => None,
    }
}

/// The keep-alive that announces this machine as device `number` (a player, as virtual players
/// in other tools do), sent to port 50000 about every 1.5 s. Once the players see it they send
/// their status to port 50002 of `ip`.
pub fn keep_alive(number: u8, name: &str, mac: [u8; 6], ip: Ipv4Addr) -> [u8; KEEP_ALIVE_LEN] {
    let mut p = [0u8; KEEP_ALIVE_LEN];
    let mut put = |at: usize, bytes: &[u8]| {
        if let Some(dst) = p.get_mut(at..at + bytes.len()) {
            dst.copy_from_slice(bytes);
        }
    };
    put(0, &HEADER);
    put(0x0a, &[0x06, 0x00]);
    let name: Vec<u8> = name.bytes().filter(u8::is_ascii_graphic).take(19).collect();
    put(0x0c, &name);
    // Structure: a player's keep-alive, its length, the number, "a player", MAC and IP.
    put(0x20, &[0x01, 0x02]);
    put(0x22, &[0x00, 0x36]);
    put(0x24, &[number, 0x01]);
    put(0x26, &mac);
    put(0x2c, &ip.octets());
    // Peers seen, then the device kind (player) and the byte newer players send.
    put(0x30, &[0x01, 0x00, 0x00, 0x00, 0x01, 0x64]);
    p
}

/// Packets as the devices send them, for tests and for the simulated player
/// (`prolink.simulate`).
pub mod make {
    use super::*;

    fn put(p: &mut [u8], at: usize, bytes: &[u8]) {
        if let Some(dst) = p.get_mut(at..at + bytes.len()) {
            dst.copy_from_slice(bytes);
        }
    }

    fn base(len: usize, kind: u8, number: u8, name: &str) -> Vec<u8> {
        let mut p = vec![0u8; len];
        put(&mut p, 0, &HEADER);
        put(&mut p, 0x0a, &[kind]);
        let name: Vec<u8> = name.bytes().take(20).collect();
        put(&mut p, 0x0b, &name);
        put(&mut p, 0x21, &[number]);
        p
    }

    /// Four bytes of pitch for `percent`.
    fn pitch_raw(percent: f64) -> u32 {
        // `as`: clamped to the wire's range first.
        (PITCH_ZERO * (1.0 + percent.clamp(-100.0, 100.0) / 100.0)).round() as u32
    }

    /// Two bytes of tempo for `bpm`.
    fn bpm_raw(bpm: f64) -> u16 {
        // `as`: clamped below 0xffff ("no track") first.
        (bpm * 100.0).round().clamp(0.0, 65_534.0) as u16
    }

    /// A beat packet of player `number`.
    pub fn beat(number: u8, name: &str, bpm: f64, pitch: f64, beat_in_bar: u8) -> Vec<u8> {
        let mut p = base(0x60, 0x28, number, name);
        put(&mut p, 0x1f, &[0x01]);
        put(&mut p, 0x22, &0x3cu16.to_be_bytes());
        let ms = if bpm > 0.0 { (60_000.0 / bpm).round().clamp(0.0, 1e9) } else { 0.0 };
        // `as`: clamped first.
        put(&mut p, 0x24, &(ms as u32).to_be_bytes());
        put(&mut p, 0x54, &pitch_raw(pitch).to_be_bytes());
        put(&mut p, 0x5a, &bpm_raw(bpm).to_be_bytes());
        put(&mut p, 0x5c, &[beat_in_bar]);
        put(&mut p, 0x5f, &[number]);
        p
    }

    /// A status packet of player `number` (a nexus player's length).
    pub fn player(number: u8, name: &str, flags: u8, play_state: u8, bpm: f64, pitch: f64) -> Vec<u8> {
        let mut p = base(0xd4, 0x0a, number, name);
        put(&mut p, 0x20, &[0x03]);
        put(&mut p, 0x24, &[number]);
        put(&mut p, 0x7b, &[play_state]);
        put(&mut p, 0x89, &[flags]);
        put(&mut p, 0x8c, &pitch_raw(pitch).to_be_bytes());
        put(&mut p, 0x92, &bpm_raw(bpm).to_be_bytes());
        put(&mut p, 0xa0, &17u32.to_be_bytes());
        put(&mut p, 0xa6, &[2]);
        p
    }

    /// A status packet of mixer `number`.
    pub fn mixer(number: u8, name: &str, flags: u8) -> Vec<u8> {
        let mut p = base(0x38, 0x29, number, name);
        put(&mut p, 0x24, &[number]);
        put(&mut p, 0x27, &[flags]);
        p
    }

    /// The keep-alive of a player `number` at `ip`.
    pub fn announce(number: u8, name: &str, ip: Ipv4Addr) -> Vec<u8> {
        keep_alive(number, name, [2, 0, 0, 0, 0, number], ip).to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_devices_send() {
        let Some(Packet::Beat(b)) = parse(BEAT_PORT, &make::beat(2, "CDJ-2000NXS2", 128.0, 2.5, 3)) else {
            panic!("no beat")
        };
        assert_eq!((b.number, b.beat_in_bar, b.name.as_str()), (2, 3, "CDJ-2000NXS2"));
        assert!((b.bpm - 128.0).abs() < 1e-9 && (b.pitch - 2.5).abs() < 1e-3, "{b:?}");
        assert_eq!(b.next_beat_ms, Some(469));

        let Some(Packet::Player(s)) =
            parse(STATUS_PORT, &make::player(1, "CDJ-2000NXS2", flag::MASTER | flag::PLAYING, 3, 124.0, 0.0))
        else {
            panic!("no status")
        };
        assert!(s.playing() && s.flags & flag::MASTER != 0);
        assert_eq!((s.bpm, s.beat, s.beat_in_bar), (Some(124.0), Some(17), 2));
        assert!(s.pitch.abs() < 1e-9);

        let Some(Packet::Mixer(m)) = parse(STATUS_PORT, &make::mixer(33, "DJM-900NXS2", 0xf0)) else {
            panic!("no mixer")
        };
        assert_eq!((m.number, m.name.as_str()), (33, "DJM-900NXS2"));

        let ip = Ipv4Addr::new(169, 254, 1, 2);
        let Some(Packet::KeepAlive(k)) = parse(ANNOUNCE_PORT, &make::announce(3, "XDJ-XZ", ip)) else {
            panic!("no keep-alive")
        };
        assert_eq!((k.number, k.name.as_str(), k.ip, k.kind), (3, "XDJ-XZ", ip, 1));
    }

    #[test]
    fn hostile_packets_are_nothing() {
        let beat = make::beat(2, "CDJ-2000NXS2", 128.0, 0.0, 1);
        // Every cut of a real packet, on every port.
        for n in 0..beat.len() {
            for port in [ANNOUNCE_PORT, BEAT_PORT, STATUS_PORT] {
                let _ = parse(port, &beat[..n]);
            }
            assert!(parse(BEAT_PORT, &beat[..n]).is_none(), "{n}");
        }
        // The right type on the wrong port, a wrong header, garbage.
        assert!(parse(STATUS_PORT, &beat).is_none());
        let mut bad = beat.clone();
        bad[0] = b'X';
        assert!(parse(BEAT_PORT, &bad).is_none());
        let mut x: u32 = 1;
        for len in [0usize, 11, 0x60, 0x200, 1500] {
            let mut p: Vec<u8> = (0..len)
                .map(|_| {
                    x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (x >> 24) as u8
                })
                .collect();
            if p.len() >= 11 {
                p[..10].copy_from_slice(&HEADER);
            }
            for kind in [0x06, 0x0a, 0x28, 0x29] {
                if let Some(k) = p.get_mut(0x0a) {
                    *k = kind;
                }
                for port in [ANNOUNCE_PORT, BEAT_PORT, STATUS_PORT] {
                    if let Some(Packet::Beat(b)) = parse(port, &p) {
                        assert!(b.bpm.is_finite() && b.pitch.abs() <= 100.0);
                    }
                }
            }
        }
        // A beat without a track's tempo says nothing.
        let mut none = make::beat(2, "CDJ-2000NXS2", 128.0, 0.0, 1);
        none[0x5a..0x5c].copy_from_slice(&[0xff, 0xff]);
        assert!(parse(BEAT_PORT, &none).is_none());
    }

    #[test]
    fn keep_alive_layout() {
        let p = keep_alive(7, "penumbra", [1, 2, 3, 4, 5, 6], Ipv4Addr::new(10, 0, 0, 9));
        assert_eq!(&p[..10], &HEADER);
        assert_eq!((p[0x0a], p[0x21], p[0x23], p[0x24], p[0x25]), (0x06, 0x02, 0x36, 7, 1));
        assert_eq!(&p[0x0c..0x14], b"penumbra");
        assert_eq!(&p[0x26..0x2c], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(&p[0x2c..0x30], &[10, 0, 0, 9]);
    }
}
