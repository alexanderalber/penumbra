//! The disk under a recording: how much is free, and stopping before nothing is.
//!
//! A movie file plays only once its index is written, and the index is written last, on the
//! same disk. So a recording stops itself while the disk still has room for the index and for
//! what is on its way. The thread of each recording looks every [`CHECK_EVERY`] ([`Watch`]).
//!
//! What is kept free is the sum of:
//! - [`MARGIN`], once for the process: other programs writing between two looks, the file
//!   system's own tables.
//! - For every recording under way or being finished: its index so far, what waits in its queues
//!   and buffers, and [`AHEAD_SECONDS`] at the highest rate it has written at.
//!
//! The sum takes in recordings to other disks as well. Whether two folders share a disk cannot
//! be told reliably (two shares of one server, a mounted folder), and the price is stopping a
//! few MB early.
//!
//! A disk that does not say what is free (some network drives) is not watched; a failing write
//! still ends the recording there.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Result as IoResult, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use penumbra_core::lock;

/// How often a recording looks at the free space.
pub const CHECK_EVERY: Duration = Duration::from_secs(2);
/// Bytes kept free beside what the recordings need themselves.
pub const MARGIN: u64 = 256 << 20;
/// Seconds of writing at a recording's highest rate it keeps free: two looks missed while a
/// frame is waited for, and as much again.
pub const AHEAD_SECONDS: f64 = 8.0;
/// The node warns when the disk lasts for less than this at the present rate, seconds.
pub const WARN_SECONDS: f64 = 30.0 * 60.0;
/// The node warns when less than this is left above what is kept free, whatever the rate.
pub const WARN_BYTES: u64 = 1 << 30;
/// Time constant of the smoothed rates, seconds.
const SMOOTH_SECONDS: f64 = 60.0;

/// The disks as recordings see them: what is free and what each write may still take. Tests put
/// one of their own in place ([`crate::Hub::with_volume`]) to fill a disk without filling one.
pub trait Volume: Send + Sync {
    /// Bytes this process may still write in `folder`; `None` when the disk does not say.
    fn free(&self, folder: &Path) -> Option<u64>;

    /// Asked before a recording's file is written to, with the bytes the file grows by.
    fn write(&self, grows: u64) -> IoResult<()> {
        let _ = grows;
        Ok(())
    }

    /// Most bytes a WAV file takes, header included: its sizes are 32-bit.
    fn wav_limit(&self) -> u64 {
        u64::from(u32::MAX)
    }

    /// How often a recording asks for the free space.
    fn every(&self) -> Duration {
        CHECK_EVERY
    }
}

/// The disks of this machine.
pub struct Os;

impl Volume for Os {
    fn free(&self, folder: &Path) -> Option<u64> {
        // The folder may not exist yet: the nearest one above it that does is on the same disk.
        let folder = if folder.as_os_str().is_empty() { Path::new(".") } else { folder };
        let folder = std::path::absolute(folder).ok()?;
        let there = folder.ancestors().find(|p| p.is_dir())?;
        // Second try with the resolved name, which may be longer than 260 characters.
        os::free(there).or_else(|| os::free(&there.canonicalize().ok()?))
    }
}

/// The operating system's question for the free space.
#[cfg(windows)]
#[allow(unsafe_code)]
mod os {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;

    pub fn free(folder: &Path) -> Option<u64> {
        let mut name: Vec<u16> = folder.as_os_str().encode_wide().collect();
        // The name of a network share needs the backslash at its end.
        if name.last() != Some(&u16::from(b'\\')) {
            name.push(u16::from(b'\\'));
        }
        name.push(0);
        let (mut free, mut total) = (0u64, 0u64);
        // SAFETY: `name` is a null-terminated wide string and the two out-pointers are to live
        // locals; all three outlive the call, which keeps none of them.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(name.as_ptr()), Some(&mut free), Some(&mut total), None) }
            .ok()?;
        // Some network file systems answer with zeros.
        (total > 0).then_some(free)
    }
}

/// The operating system's question for the free space.
#[cfg(unix)]
mod os {
    use std::path::Path;

    pub fn free(folder: &Path) -> Option<u64> {
        let s = rustix::fs::statvfs(folder).ok()?;
        // Some network file systems answer with zeros.
        (s.f_blocks > 0).then(|| s.f_bavail.saturating_mul(s.f_frsize))
    }
}

#[cfg(not(any(windows, unix)))]
mod os {
    pub fn free(_folder: &std::path::Path) -> Option<u64> {
        None
    }
}

/// What the recordings under way need, by a number of their own.
#[derive(Default)]
struct Needs {
    next: u64,
    by_recording: BTreeMap<u64, u64>,
}

/// The disks and what the recordings of one hub keep free on them. Clones share both.
#[derive(Clone)]
pub(crate) struct Disks {
    pub volume: Arc<dyn Volume>,
    needs: Arc<Mutex<Needs>>,
}

impl Default for Disks {
    fn default() -> Self {
        Self::new(Arc::new(Os))
    }
}

impl Disks {
    pub fn new(volume: Arc<dyn Volume>) -> Self {
        Self { volume, needs: Arc::default() }
    }

    /// Watches the disk of `folder` for one recording, until the watch is dropped. Fails when
    /// the disk is too full to start at all; `load` is what the recording needs at its start.
    pub fn watch(&self, folder: &Path, load: Load) -> Result<Watch, String> {
        let id = {
            let mut n = lock(&self.needs);
            n.next += 1;
            let id = n.next;
            n.by_recording.insert(id, load.hold);
            id
        };
        let mut watch = Watch {
            disks: self.clone(),
            id,
            folder: folder.to_path_buf(),
            looked: None,
            peak: 0.0,
            own: None,
            seen: 0.0,
        };
        match watch.look(load, Instant::now()) {
            Some(s) if s.full => Err(format!(
                "the disk of {} is full: {} free, and a recording keeps {} free to finish its file",
                folder.display(),
                size(s.free),
                size(s.keep)
            )),
            _ => Ok(watch),
        }
    }
}

/// What a recording has written and needs.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Load {
    /// Bytes put into the file so far.
    pub written: u64,
    /// Bytes still to come if it stopped now: queues, buffers, the index.
    pub hold: u64,
}

/// One look at the disk.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Space {
    pub free: u64,
    /// Bytes the recordings keep free.
    pub keep: u64,
    /// The recording has to stop now.
    pub full: bool,
    /// Seconds until it has to at the present rate, when the node should warn.
    pub low: Option<f64>,
}

/// Looks at the disk of one recording; dropping it gives back what the recording kept free.
pub(crate) struct Watch {
    disks: Disks,
    id: u64,
    folder: PathBuf,
    /// The last look: when, bytes written, bytes free.
    looked: Option<(Instant, u64, u64)>,
    /// Highest rate between two looks, bytes per second.
    peak: f64,
    /// Smoothed rate of the recording, bytes per second.
    own: Option<f64>,
    /// Smoothed rate at which the free space shrinks: other recordings and programs too.
    seen: f64,
}

impl Drop for Watch {
    fn drop(&mut self) {
        lock(&self.disks.needs).by_recording.remove(&self.id);
    }
}

impl Watch {
    /// Whether the next look is due.
    pub fn due(&self, now: Instant) -> bool {
        self.looked.is_none_or(|(t, ..)| now.saturating_duration_since(t) >= self.disks.volume.every())
    }

    /// Asks the disk; `None` when it does not say.
    pub fn look(&mut self, load: Load, now: Instant) -> Option<Space> {
        let free = self.disks.volume.free(&self.folder);
        let shown = free.or(self.looked.map(|(.., f)| f)).unwrap_or(0);
        if let Some((then, written, before)) = self.looked {
            let dt = now.saturating_duration_since(then).as_secs_f64();
            if dt > 0.0 {
                // `as`: byte counts to rates.
                let rate = load.written.saturating_sub(written) as f64 / dt;
                let shrinks = before.saturating_sub(shown) as f64 / dt;
                let k = 1.0 - (-dt / SMOOTH_SECONDS).exp();
                self.peak = self.peak.max(rate);
                self.own = Some(self.own.map_or(rate, |o| o + k * (rate - o)));
                self.seen += k * (shrinks - self.seen);
            }
        }
        self.looked = Some((now, load.written, shown));
        // `as`: bytes, saturating.
        let need = load.hold.saturating_add((self.peak * AHEAD_SECONDS) as u64);
        let keep = {
            let mut n = lock(&self.disks.needs);
            n.by_recording.insert(self.id, need);
            n.by_recording.values().fold(MARGIN, |a, b| a.saturating_add(*b))
        };
        let free = free?;
        let left = free.saturating_sub(keep);
        let rate = self.own.unwrap_or(0.0).max(self.seen);
        let seconds = if rate > 0.0 { left as f64 / rate } else { f64::MAX };
        let low = (seconds < WARN_SECONDS || left < WARN_BYTES).then_some(seconds);
        Some(Space { free, keep, full: free < keep, low })
    }
}

/// Why a recording stopped itself at `space`.
pub(crate) fn stopped(space: Space) -> String {
    format!(
        "the disk is nearly full ({} free): the recording stopped while its file could still be finished",
        size(space.free)
    )
}

/// The warning of a node whose recording has `free` bytes and about `seconds` left.
pub fn warning(free: u64, seconds: f64) -> String {
    let lasts = if seconds < 2.0 * WARN_SECONDS {
        format!(", enough for about {:.0} min", (seconds / 60.0).floor())
    } else {
        String::new()
    };
    format!(
        "the disk is getting full: {} free{lasts}; the recording stops by itself before it is full, and its \
         file stays whole",
        size(free)
    )
}

/// `bytes` as people read it.
pub(crate) fn size(bytes: u64) -> String {
    // `as`: a byte count to show.
    let mb = bytes as f64 / 1e6;
    if mb < 1000.0 { format!("{mb:.0} MB") } else { format!("{:.1} GB", mb / 1000.0) }
}

/// Whether `kind` says the disk (or the quota) is full.
fn is_full(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::StorageFull | ErrorKind::QuotaExceeded)
}

/// The file of a recording. It remembers a write that failed because the disk is full.
pub(crate) struct DiskFile {
    file: File,
    volume: Arc<dyn Volume>,
    pos: u64,
    len: u64,
    full: Arc<AtomicBool>,
}

impl DiskFile {
    /// `file` is empty.
    pub fn new(file: File, volume: Arc<dyn Volume>) -> Self {
        Self { file, volume, pos: 0, len: 0, full: Arc::default() }
    }

    /// Set once a write failed for lack of space.
    pub fn full(&self) -> Arc<AtomicBool> {
        self.full.clone()
    }

    pub fn sync_all(&self) -> IoResult<()> {
        self.file.sync_all()
    }
}

impl Write for DiskFile {
    fn write(&mut self, buf: &[u8]) -> IoResult<usize> {
        let end = self.pos.saturating_add(buf.len() as u64);
        let wrote =
            self.volume.write(end.saturating_sub(self.len)).and_then(|()| self.file.write(buf)).inspect_err(
                |e| {
                    if is_full(e.kind()) {
                        self.full.store(true, Ordering::Release);
                    }
                },
            )?;
        self.pos = self.pos.saturating_add(wrote as u64);
        self.len = self.len.max(self.pos);
        Ok(wrote)
    }

    fn flush(&mut self) -> IoResult<()> {
        self.file.flush()
    }
}

impl Seek for DiskFile {
    fn seek(&mut self, to: SeekFrom) -> IoResult<u64> {
        self.pos = self.file.seek(to)?;
        Ok(self.pos)
    }
}

impl Read for DiskFile {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        let n = self.file.read(buf)?;
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}
