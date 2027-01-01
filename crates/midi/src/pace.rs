//! How fast the beat of a tempo source really moves. A source says a tempo, and its beat may
//! move at another one: the grid of a sound file gives the file's own tempo, also while the file
//! plays at another speed, and in a break without beats one beat takes as long as the break.
//!
//! [`Pace`] measures the beat against the tempo in short stretches and keeps the **share**: 1 when
//! the beat moves as the tempo says, 1.5 for a file played half as fast again. The share is a mean
//! over the last stretches that agree, so a seek or a corrected beat changes nothing.
//!
//! **A break** is a beat that suddenly crawls. The share then stays as it was, and the clock goes
//! on alone until the beat moves again ([`Played::crawls`]). Two whole beats that crawl alike are
//! no break but a slow tempo, and become the share.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The shortest stretch measured: one in beats, and one in seconds, since a frame may come some
/// milliseconds late.
const STRETCH: (f64, f64) = (0.25, 0.125);
/// The stretches the share is a mean over: some four seconds.
const KEPT: usize = 32;
/// The last stretches, whose middle says which ones agree. More than half of them have to move
/// otherwise for another share, so one uneven beat is none.
const NEAR: usize = 12;
/// How far from their middle a stretch may lie, as a part of it. Beats found in a sound lie up to
/// some hundredths of a second off.
const STRAY: f64 = 0.15;
/// A beat slower than this part of its speed before crawls.
const CRAWL: f64 = 0.35;
/// Beats that crawl alike until they are a tempo.
const SLOW: f64 = 2.0;
/// A longer gap between two readings is left out: the beat may have gone anywhere.
const GAP: Duration = Duration::from_millis(250);
/// After a longer one the measurement starts over.
const FORGET: Duration = Duration::from_secs(10);

/// The tempo at which a source's beat really moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Played {
    pub bpm: f64,
    /// The beat nearly stands while the music goes on: where it is says nothing now.
    pub crawls: bool,
}

/// Beats that crawl, without the stretch in which that began.
#[derive(Clone, Copy, Debug)]
struct Crawl {
    moved: f64,
    told: f64,
    slowest: f64,
    fastest: f64,
}

/// See the module's text. Pure: it is told the time.
#[derive(Clone, Debug)]
pub(crate) struct Pace {
    last: Option<(Instant, f64)>,
    /// The stretch being measured: seconds, beats by the tempo, beats moved.
    time: f64,
    told: f64,
    moved: f64,
    shares: VecDeque<f64>,
    share: f64,
    crawl: Option<Crawl>,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            last: None,
            time: 0.0,
            told: 0.0,
            moved: 0.0,
            shares: VecDeque::with_capacity(KEPT),
            share: 1.0,
            crawl: None,
        }
    }
}

impl Pace {
    /// Takes in what the source said at `now`: its tempo, and its place in beats, of which only the
    /// fraction counts. Both are numbers, and the tempo is above 0.
    pub(crate) fn read(&mut self, now: Instant, bpm: f64, at: f64) -> Played {
        if let Some((then, before)) = self.last {
            let gap = now.saturating_duration_since(then);
            if gap > FORGET {
                *self = Self::default();
            } else if gap <= GAP {
                let time = gap.as_secs_f64();
                let told = time * bpm / 60.0;
                // Whole beats are unknown: the move closest to the one expected.
                let expected = (told * self.share).max(0.25);
                let moved = at - before;
                self.time += time;
                self.told += told;
                self.moved += moved - (moved - expected).round();
                if self.time >= STRETCH.1 && self.told * self.share >= STRETCH.0 {
                    let (told, moved) = (self.told, self.moved);
                    (self.time, self.told, self.moved) = (0.0, 0.0, 0.0);
                    self.stretch(told, moved);
                }
            }
        }
        self.last = Some((now, at));
        Played { bpm: self.tempo(bpm), crawls: self.crawl.is_some_and(|c| c.told > 0.0) }
    }

    /// The tempo at which the beat moves when the source says `bpm`.
    pub(crate) fn tempo(&self, bpm: f64) -> f64 {
        bpm * self.share
    }

    fn stretch(&mut self, told: f64, moved: f64) {
        let share = moved / told;
        if share < CRAWL * self.share {
            let Some(c) = &mut self.crawl else {
                let (slowest, fastest) = (f64::INFINITY, 0.0);
                self.crawl = Some(Crawl { moved: 0.0, told: 0.0, slowest, fastest });
                return;
            };
            (c.moved, c.told) = (c.moved + moved, c.told + told);
            (c.slowest, c.fastest) = (c.slowest.min(share), c.fastest.max(share));
            if c.moved >= SLOW && c.fastest < 1.5 * c.slowest {
                self.share = c.moved / c.told;
                self.shares.clear();
                self.crawl = None;
            }
            return;
        }
        self.crawl = None;
        if self.shares.len() >= KEPT {
            self.shares.pop_front();
        }
        self.shares.push_back(share);
        let mut near: Vec<f64> = self.shares.iter().rev().take(NEAR).copied().collect();
        near.sort_by(f64::total_cmp);
        let middle = near.get(near.len() / 2).copied().unwrap_or(1.0);
        let (sum, n) = self
            .shares
            .iter()
            .filter(|s| (**s - middle).abs() <= STRAY * middle)
            .fold((0.0, 0u32), |(sum, n), s| (sum + s, n + 1));
        // One stretch alone may hold a seek.
        if n >= 2 && sum > 0.0 {
            let share = sum / f64::from(n);
            // Closer to 1 than the frames' unevenness allows to tell is 1.
            let unsure = 0.005 + 0.08 / f64::from(n);
            self.share = if (share - 1.0).abs() < unsure { 1.0 } else { share };
        }
    }
}
