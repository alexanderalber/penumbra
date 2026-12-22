//! What a script prints, for the log. A script that prints in every frame would write 200,000
//! lines an hour, so after the first [`BURST`] lines a node gets one line a second, and the log
//! says how many it left out.

use std::time::Instant;

/// Lines a node may log at once: a script's first ones all appear.
const BURST: f64 = 100.0;
/// Lines a second it gets back, up to [`BURST`].
const PER_SECOND: f64 = 1.0;

pub(super) struct Prints {
    /// The node's name, as last logged.
    name: String,
    /// The lines the node may log now, as of the time.
    left: f64,
    at: Option<Instant>,
    left_out: u64,
}

impl Default for Prints {
    fn default() -> Self {
        Self { name: String::new(), left: BURST, at: None, left_out: 0 }
    }
}

impl Prints {
    /// Logs what a call of the node `name` printed; see [`Self::take`].
    pub(super) fn log(&mut self, name: &str, text: &str, cut: u64) {
        if let Some(lines) = self.take(text, cut, Instant::now()) {
            log::info!("{name}: {lines}");
        }
        if self.name != name {
            self.name = name.to_string();
        }
    }

    /// Tells what is left untold and starts anew: another version's first lines all appear.
    pub(super) fn start_over(&mut self) {
        if let Some(rest) = self.rest() {
            log::info!("{}: {rest}", self.name);
        }
        *self = Self::default();
    }

    /// What to log of `text`, printed by a call that ended at `now`; `cut` lines after it did not
    /// get here.
    fn take(&mut self, text: &str, cut: u64, now: Instant) -> Option<String> {
        if let Some(at) = self.at.replace(now) {
            let back = now.saturating_duration_since(at).as_secs_f64() * PER_SECOND;
            self.left = (self.left + back).min(BURST);
        }
        let mut shown = String::new();
        for line in text.trim_end().lines() {
            if self.left >= 1.0 {
                self.left -= 1.0;
                if !shown.is_empty() {
                    shown.push('\n');
                }
                shown.push_str(line);
            } else {
                self.left_out += 1;
            }
        }
        self.left_out += cut;
        if shown.is_empty() {
            // Lines left out earlier are told once the node may log again.
            if self.left_out == 0 || self.left < 1.0 {
                return None;
            }
            self.left -= 1.0;
            return self.rest();
        }
        if let Some(rest) = self.rest() {
            shown.push('\n');
            shown.push_str(&rest);
        }
        Some(shown)
    }

    /// How many lines were left out since this was last told.
    fn rest(&mut self) -> Option<String> {
        let n = std::mem::take(&mut self.left_out);
        (n > 0).then(|| format!("({n} more printed lines left out)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_first_lines_come_through_then_one_a_second() {
        let mut p = Prints::default();
        let start = Instant::now();
        let mut logged = Vec::new();
        for frame in 0..600u32 {
            let now = start + Duration::from_secs(1) / 60 * frame;
            logged.extend(p.take(&format!("{frame}\n"), 0, now));
        }
        assert!(logged[..100].iter().enumerate().all(|(i, l)| *l == i.to_string()), "{logged:?}");
        // 100 used up in 1.7 s, with what came back meanwhile; then one a second for 8 s.
        assert!((108..=110).contains(&logged.len()), "{}", logged.len());
        assert!(logged[105].ends_with("\n(59 more printed lines left out)"), "{}", logged[105]);
    }

    #[test]
    fn one_call_that_prints_too_much_keeps_its_first_lines() {
        let mut p = Prints::default();
        let text: String = (0..150).map(|i| format!("{i}\n")).collect();
        let now = Instant::now();
        let log = p.take(&text, 7, now).unwrap();
        assert!(
            log.starts_with("0\n1\n") && log.ends_with("\n99\n(57 more printed lines left out)"),
            "{log}"
        );
        assert_eq!(p.take("x", 0, now), None);
        // Told with the next call that may log, even if it prints nothing.
        assert_eq!(p.take("", 0, now + Duration::from_secs(2)).unwrap(), "(1 more printed lines left out)");
        assert_eq!(p.take("", 0, now + Duration::from_secs(9)), None);
    }
}
