//! What a recorder does when a recording ends by itself: it goes on in the next numbered file.
//!
//! While `record` stays on, the files belong together ([`Series::parts`]). After a fault the
//! next file starts after a pause, longer after each fault that follows closely ([`PAUSES`]);
//! when all of them have been waited for, or after [`MOST_FAULTS`] in all, the recorder gives
//! up, so a lasting fault leaves a handful of files. A full disk ends it at once: another file
//! would only fill what is left. So does a first file that never got ready (a folder that
//! cannot be made, no encoder), since trying again cannot help there.

use std::path::Path;
use std::time::{Duration, Instant};

/// Waits before the next file, by the faults so far that followed closely.
pub(super) const PAUSES: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(120),
    Duration::from_secs(300),
];
/// A file that ran for this long starts the pauses over.
pub(super) const LASTED: Duration = Duration::from_secs(60);
/// Most faults while `record` stays on.
pub(super) const MOST_FAULTS: usize = 50;
/// Most file names a warning lists.
const NAMES: usize = 4;

/// A recording that ended by itself.
pub(super) struct Ended {
    /// Its files, the ones before included.
    pub files: Vec<String>,
    pub why: String,
    /// It got as far as taking pictures or sound.
    pub ready: bool,
    pub disk_full: bool,
}

/// The files recorded since `record` turned on.
#[derive(Default)]
pub(super) struct Series {
    /// The files before the current one.
    parts: Vec<String>,
    /// Why the last of them ended.
    why: Option<String>,
    started: Option<Instant>,
    /// A file got ready once.
    ready: bool,
    in_row: usize,
    faults: usize,
    /// When the next file starts.
    next: Option<Instant>,
}

impl Series {
    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    pub fn why(&self) -> Option<&str> {
        self.why.as_deref()
    }

    /// A file was started.
    pub fn started(&mut self, now: Instant) {
        self.started = Some(now);
        self.next = None;
    }

    /// A file ended by itself; [`Series::waits`] says whether another follows.
    pub fn ended(&mut self, now: Instant, e: Ended) {
        self.ready |= e.ready;
        self.parts = e.files;
        self.why = Some(e.why);
        self.faults += 1;
        if self.started.take().is_some_and(|t| now.saturating_duration_since(t) >= LASTED) {
            self.in_row = 0;
        }
        let pause =
            PAUSES.get(self.in_row).filter(|_| self.ready && !e.disk_full && self.faults <= MOST_FAULTS);
        self.in_row += 1;
        self.next = pause.map(|p| now + *p);
    }

    /// The next file is due.
    pub fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|t| now >= t)
    }

    /// Seconds until the next file, while one is waited for.
    pub fn waits(&self, now: Instant) -> Option<u64> {
        // Rounded up: 1 s until it starts.
        self.next.map(|t| t.saturating_duration_since(now).as_secs() + 1)
    }

    /// What the node says about the faults so far; `files` are the recording's files, the one
    /// being written included.
    pub fn warning(&self, now: Instant, files: &[String]) -> Option<String> {
        let why = self.why.as_ref()?;
        if let Some(s) = self.waits(now) {
            return Some(format!("the recording was interrupted: {why}; it goes on in a new file in {s} s"));
        }
        let files = names(files);
        Some(format!("the recording was interrupted ({why}) and goes on in a new file; its files: {files}"))
    }
}

/// The error of a recording that ended with `why` and does not go on; `files` are its files.
pub(super) fn over(why: &str, files: &[String]) -> String {
    let parts = if files.len() > 1 { format!("; its files: {}", names(files)) } else { String::new() };
    format!("{why}; turn record off and on to try again{parts}")
}

/// `parts` and, when it is there, `file`.
pub(super) fn files(parts: &[String], file: &str, opened: bool) -> Vec<String> {
    parts.iter().cloned().chain(opened.then(|| file.to_string())).collect()
}

/// The file names of `files`, the middle ones of many left out.
fn names(files: &[String]) -> String {
    let all: Vec<String> = files
        .iter()
        .map(|f| Path::new(f).file_name().map_or_else(|| f.clone(), |n| n.to_string_lossy().into_owned()))
        .collect();
    match all.as_slice() {
        [first, .., last] if all.len() > NAMES => format!("{first} to {last} ({} files)", all.len()),
        _ => all.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fault(files: &[&str]) -> Ended {
        Ended {
            files: files.iter().map(|f| f.to_string()).collect(),
            why: "late".into(),
            ready: true,
            disk_full: false,
        }
    }

    #[test]
    fn a_lasting_fault_ends_after_a_handful_of_files() {
        let mut now = Instant::now();
        let mut s = Series::default();
        let mut files = 0;
        loop {
            s.started(now);
            files += 1;
            now += Duration::from_secs(5);
            s.ended(now, fault(&["a"]));
            if s.waits(now).is_none() {
                break;
            }
            assert!(!s.due(now));
            now += Duration::from_secs(300);
            assert!(s.due(now));
        }
        assert_eq!(files, 1 + PAUSES.len());
    }

    #[test]
    fn faults_far_apart_start_over_up_to_a_limit() {
        let mut now = Instant::now();
        let mut s = Series::default();
        let mut files = 0;
        loop {
            s.started(now);
            files += 1;
            now += LASTED;
            s.ended(now, fault(&["a"]));
            match s.waits(now) {
                Some(_) => now += PAUSES[0],
                None => break,
            }
            assert!(s.due(now), "the shortest pause every time");
        }
        assert_eq!(files, 1 + MOST_FAULTS);
    }

    #[test]
    fn a_full_disk_and_a_first_file_that_never_got_ready_end_it() {
        let now = Instant::now();
        let mut s = Series::default();
        s.ended(now, Ended { disk_full: true, ..fault(&["a"]) });
        assert_eq!(s.waits(now), None);
        let mut s = Series::default();
        s.ended(now, Ended { ready: false, ..fault(&[]) });
        assert_eq!(s.waits(now), None);
        // Later in the recording the same fault is waited out.
        let mut s = Series::default();
        s.ended(now, fault(&["a"]));
        s.ended(now, Ended { ready: false, ..fault(&["a"]) });
        assert!(s.waits(now).is_some());
    }

    #[test]
    fn the_warning_names_the_files() {
        let now = Instant::now();
        let mut s = Series::default();
        assert_eq!(s.warning(now, &["x".to_string()]), None);
        let files = ["d/a.mp4", "d/a_2.mp4", "d/a_3.mp4"].map(String::from);
        s.ended(now, fault(&["d/a.mp4", "d/a_2.mp4"]));
        assert!(s.warning(now, &[]).unwrap().contains("in a new file in 2 s"));
        s.started(now);
        assert!(s.warning(now, &files).unwrap().ends_with("a.mp4, a_2.mp4, a_3.mp4"));
        let many: Vec<String> = (0..9).map(|k| format!("f{k}")).collect();
        assert_eq!(names(&many), "f0 to f8 (9 files)");
    }
}
