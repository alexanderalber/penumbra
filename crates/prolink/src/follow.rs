//! Which device to follow, and its tempo, beat and bar at a moment.
//!
//! A player sends a beat packet on every beat while it plays an analysed track; a mixer sends
//! one on every beat of the tempo master. Between two packets the beat glides on at the tempo
//! the last one gave. It stops just short of the next beat until that packet comes, so a packet
//! a little late does not make the beat jump back. A packet lost for good (more than a quarter
//! of a beat late) lets it run on freely, and after [`STALE_BEATS`] beats without a packet the
//! device counts as stopped. An offset moves the beat ahead or back after that, so how fresh a
//! packet is does not depend on it.

use std::time::{Duration, Instant};

use serde::Serialize;

/// Beats without a beat packet after which a device counts as stopped.
pub const STALE_BEATS: f64 = 2.5;
/// Fraction of a beat late after which the next packet counts as lost and the beat runs on.
const LATE: f64 = 0.25;
/// Status older than this says nothing any more (players send it about five times a second).
pub const STATUS_FRESH: Duration = Duration::from_secs(2);

/// What a device said in its last beat packet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beats {
    /// When the packet arrived.
    pub at: Instant,
    /// The track's tempo.
    pub track_bpm: f64,
    /// Pitch in percent.
    pub pitch: f64,
    /// Beat within the bar, 1 to 4.
    pub beat_in_bar: u8,
    /// Beat packets from this device so far.
    pub count: u64,
    /// When this run of beats began (the first packet after a stop).
    pub since: Instant,
}

impl Beats {
    /// The tempo with the pitch in, in beats per minute.
    pub fn bpm(&self) -> f64 {
        let b = self.track_bpm * (1.0 + self.pitch / 100.0);
        if b.is_finite() { b.max(0.0) } else { 0.0 }
    }

    /// Seconds per beat, `None` without a tempo.
    fn interval(&self) -> Option<f64> {
        let b = self.bpm();
        (b > 1.0).then_some(60.0 / b)
    }

    /// Whether packets still come at `now`.
    pub fn live(&self, now: Instant) -> bool {
        let Some(i) = self.interval() else { return false };
        now.saturating_duration_since(self.at).as_secs_f64() <= i * STALE_BEATS
    }

    /// Beats since this device's first packet, with the fraction, at `now` moved ahead by
    /// `offset` seconds. Below 0 while a negative offset still reaches before the first packet.
    pub fn position(&self, now: Instant, offset: f64) -> f64 {
        // `as`: a packet count far below 2^53.
        let base = self.count.saturating_sub(1) as f64;
        let Some(i) = self.interval() else { return base };
        let since = now.saturating_duration_since(self.at).as_secs_f64() / i;
        let since = if since < 1.0 + LATE { since.min(0.999) } else { since.min(STALE_BEATS) };
        base + since + offset / i
    }

    /// Beat within the bar, 0 to 3, at `now` moved ahead by `offset` seconds.
    pub fn bar_beat(&self, now: Instant, offset: f64) -> u8 {
        let first = i64::from(self.beat_in_bar.clamp(1, 4)) - 1;
        // `as`: a packet count far below 2^53.
        let base = self.count.saturating_sub(1) as f64;
        // `as`: whole beats from the last packet, a few, and more only for a wide offset.
        let ahead = (self.position(now, offset) - base).floor() as i64;
        u8::try_from(first.saturating_add(ahead).rem_euclid(4)).unwrap_or(0)
    }
}

/// The kind of a device, from its number and what it said.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Player,
    Mixer,
    /// rekordbox on a computer, or another program.
    Computer,
}

/// What a device said, as far as following needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub number: u8,
    pub kind: Kind,
    pub beats: Option<Beats>,
    /// The last status: when it came, playing, master, on air, the track's tempo, the pitch.
    pub status: Option<Status>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    pub at: Instant,
    pub playing: bool,
    pub master: bool,
    pub on_air: bool,
    pub track_bpm: Option<f64>,
    pub pitch: f64,
}

impl Seen {
    fn status(&self, now: Instant) -> Option<&Status> {
        self.status.as_ref().filter(|s| now.saturating_duration_since(s.at) <= STATUS_FRESH)
    }

    /// Master by its status.
    pub fn master(&self, now: Instant) -> bool {
        self.status(now).is_some_and(|s| s.master)
    }

    /// Playing: by its status where it sends one, else by its beats.
    pub fn playing(&self, now: Instant) -> bool {
        match (self.kind, self.status(now)) {
            (Kind::Player, Some(s)) => s.playing,
            _ => self.beats.is_some_and(|b| b.live(now)),
        }
    }

    /// The tempo with the pitch in: from the beats while they come, else from the status.
    pub fn bpm(&self, now: Instant) -> f64 {
        if let Some(b) = self.beats.filter(|b| b.live(now)) {
            return b.bpm();
        }
        match self.status(now) {
            Some(Status { track_bpm: Some(t), pitch, .. }) => {
                let b = t * (1.0 + pitch / 100.0);
                if b.is_finite() { b.max(0.0) } else { 0.0 }
            }
            _ => self.beats.map_or(0.0, |b| b.bpm()),
        }
    }
}

/// How the device to follow was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Asked for by number.
    Chosen,
    /// It says it is the tempo master.
    Master,
    /// A mixer: its beats are the master's.
    Mixer,
    /// The player that has been playing longest; no device says which is master.
    Longest,
}

/// The device to follow: `player` by number, or with 0 the tempo master as well as it can be
/// told. `None` while nothing fits.
pub fn choose(devices: &[Seen], player: u8, now: Instant) -> Option<(u8, Why)> {
    if player != 0 {
        return devices.iter().any(|d| d.number == player).then_some((player, Why::Chosen));
    }
    let beating = |d: &&Seen| d.beats.is_some_and(|b| b.live(now));
    // The master by its status: a player whose beats come, a mixer that is master itself.
    if let Some(d) = devices.iter().filter(|d| d.master(now)).find(beating) {
        return Some((d.number, Why::Master));
    }
    if let Some(d) = devices.iter().filter(|d| d.kind == Kind::Mixer).find(beating) {
        return Some((d.number, Why::Mixer));
    }
    if let Some(d) = devices.iter().find(|d| d.master(now)) {
        return Some((d.number, Why::Master));
    }
    devices
        .iter()
        .filter(|d| d.kind == Kind::Player && d.playing(now))
        .filter_map(|d| Some((d, d.beats.filter(|b| b.live(now))?)))
        .min_by_key(|(_, b)| b.since)
        .map(|(d, _)| (d.number, Why::Longest))
}

/// The followed device at a moment, as a reader wants it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Follow {
    /// The device followed, 0 for none.
    pub number: u8,
    /// Tempo with the pitch in.
    pub bpm: f64,
    /// The track's tempo.
    pub track_bpm: f64,
    pub pitch: f64,
    /// Beats since the device's first beat packet, with the fraction.
    pub beats: f64,
    /// Beat within the bar, 0 to 3.
    pub bar_beat: u8,
    /// Its beats come.
    pub beating: bool,
    pub playing: bool,
    pub on_air: bool,
}

/// Device `number` among `devices` at `now`, its beat and bar moved ahead by `offset` seconds.
pub fn follow(devices: &[Seen], number: u8, now: Instant, offset: f64) -> Follow {
    let Some(d) = devices.iter().find(|d| d.number == number) else { return Follow::default() };
    let status = d.status(now);
    let beats = d.beats;
    Follow {
        number,
        bpm: d.bpm(now),
        track_bpm: beats
            .filter(|b| b.live(now))
            .map(|b| b.track_bpm)
            .or_else(|| status.and_then(|s| s.track_bpm))
            .unwrap_or(0.0),
        pitch: beats.filter(|b| b.live(now)).map(|b| b.pitch).or(status.map(|s| s.pitch)).unwrap_or(0.0),
        beats: beats.map_or(0.0, |b| b.position(now, offset)),
        bar_beat: beats.map_or(0, |b| b.bar_beat(now, offset)),
        beating: beats.is_some_and(|b| b.live(now)),
        playing: d.playing(now),
        on_air: status.is_some_and(|s| s.on_air),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beats(at: Instant, bpm: f64, beat_in_bar: u8, count: u64) -> Beats {
        Beats { at, track_bpm: bpm, pitch: 0.0, beat_in_bar, count, since: at }
    }

    #[test]
    fn the_beat_glides_and_waits_for_the_next_packet() {
        let t = Instant::now();
        let b = beats(t, 120.0, 4, 10);
        let at = |s: f64| t + Duration::from_secs_f64(s);
        assert!((b.position(at(0.25), 0.0) - 9.5).abs() < 1e-9);
        // Just past where the next beat should be: held short of it.
        assert!((b.position(at(0.55), 0.0) - 9.999).abs() < 1e-9);
        assert_eq!(b.bar_beat(at(0.25), 0.0), 3);
        // A packet lost for good: it runs on, into the next bar.
        assert!((b.position(at(0.75), 0.0) - 10.5).abs() < 1e-9);
        assert_eq!(b.bar_beat(at(0.75), 0.0), 0);
        assert!(b.live(at(1.2)) && !b.live(at(1.3)));
        let mut pitched = b;
        pitched.pitch = 10.0;
        assert!((pitched.bpm() - 132.0).abs() < 1e-9);
    }

    #[test]
    fn an_offset_moves_the_beat_and_nothing_else() {
        let t = Instant::now();
        let devices = |beat: u64| {
            // `as`: 0 to 3.
            let at = t + Duration::from_millis(500 * beat);
            let b = beats(at, 120.0, (beat % 4) as u8 + 1, beat + 1);
            [Seen { number: 1, kind: Kind::Player, beats: Some(b), status: None }]
        };
        // 120 BPM: beat 40, looked at right as its packet arrives and half a beat later.
        for offset in [0.0, 0.2, 1.5, 5.0, -0.2, -1.5, -5.0] {
            for late in [0.0, 0.25] {
                let now = t + Duration::from_secs_f64(20.0 + late);
                let f = follow(&devices(40), 1, now, offset);
                assert!(f.beating && f.playing, "{offset} s: {f:?}");
                assert_eq!(f.bpm, 120.0);
                let expected = 40.0 + (late + offset) * 2.0;
                assert!((f.beats - expected).abs() < 1e-6, "{offset} s: {} for {expected}", f.beats);
                assert_eq!(i64::from(f.bar_beat), ((expected + 1e-6).floor() as i64).rem_euclid(4));
            }
        }
        // Stopped is stopped, whatever the offset.
        let later = t + Duration::from_secs(22);
        assert!(!follow(&devices(40), 1, later, -5.0).beating);
    }

    #[test]
    fn the_master_wins_then_the_mixer_then_the_longest_playing() {
        let t = Instant::now();
        let player = |number: u8, since: Instant, master: bool| Seen {
            number,
            kind: Kind::Player,
            beats: Some(Beats { since, ..beats(t, 124.0, 1, 5) }),
            status: master.then_some(Status {
                at: t,
                playing: true,
                master: true,
                on_air: true,
                track_bpm: Some(124.0),
                pitch: 0.0,
            }),
        };
        let early = t - Duration::from_secs(60);
        let mut devices = vec![player(1, t, false), player(2, early, false)];
        assert_eq!(choose(&devices, 0, t), Some((2, Why::Longest)));
        devices.push(Seen {
            number: 33,
            kind: Kind::Mixer,
            beats: Some(beats(t, 124.0, 1, 3)),
            status: None,
        });
        assert_eq!(choose(&devices, 0, t), Some((33, Why::Mixer)));
        devices[0] = player(1, t, true);
        assert_eq!(choose(&devices, 0, t), Some((1, Why::Master)));
        assert_eq!(choose(&devices, 2, t), Some((2, Why::Chosen)));
        assert_eq!(choose(&devices, 4, t), None);
        let f = follow(&devices, 1, t + Duration::from_millis(100), 0.0);
        assert!(f.beating && f.playing && f.on_air && (f.bpm - 124.0).abs() < 1e-9);
        // Long silent: nothing beats, nobody is followed.
        assert_eq!(choose(&devices, 0, t + Duration::from_secs(10)), None);
    }
}
