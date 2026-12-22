//! Where a file player (`tex.video_file`, `audio.file`) stands in a show, as kept across a crash
//! restart ([`penumbra_graph::Operator::show_place`]).
//!
//! The place is where the playhead was at the last whole second of the show clock, so it changes
//! about once a second. Every player goes back to the same moment of the show that way, and a
//! picture and its sound stay as far apart as they were, to the millisecond.

use serde::{Deserialize, Serialize};

/// Largest kept place read.
const MAX_PLACE_BYTES: usize = 8192;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FilePlace {
    /// The file as resolved.
    pub file: String,
    /// The playhead, seconds, counted on through the passes of a looping file.
    pub seconds: f64,
}

impl FilePlace {
    /// The place of a playhead at `playhead` seconds, moving at `speed`, at show time `now`.
    pub fn of(file: &str, playhead: f64, speed: f64, now: f64) -> Self {
        let seconds = playhead - now.rem_euclid(1.0) * speed;
        let seconds = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        // Rounded, so that the last digits of a sum over many frames do not change it.
        Self { file: file.to_string(), seconds: (seconds * 1000.0).round() / 1000.0 }
    }

    pub fn to_text(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    pub fn parse(place: &str) -> Result<Self, String> {
        if place.len() > MAX_PLACE_BYTES {
            return Err(format!("a place of {} bytes is not a file player's", place.len()));
        }
        let p: Self = serde_json::from_str(place).map_err(|e| format!("not a file player's place: {e}"))?;
        if !(p.seconds.is_finite() && (0.0..=1e9).contains(&p.seconds)) {
            return Err(format!("{} seconds is no place in a file", p.seconds));
        }
        Ok(p)
    }
}
