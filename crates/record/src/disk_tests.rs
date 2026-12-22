//! Recordings on a disk that fills up, played by a [`Volume`] of the tests' own.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use penumbra_core::NodeId;
use penumbra_core::scratch::ScratchDir;
use penumbra_video::Limits;

use crate::audio::AudioBlock;
use crate::disk::{MARGIN, Volume};
use crate::{Bytes, Codec, Fps, Frame, H264Encoder, H264Preset, Hub, Recording, Settings, Status};
use crate::{WavFormat, WavSettings};

/// A disk with this many bytes free; `u64::MAX` does not say.
struct Tiny(AtomicU64);

impl Tiny {
    fn new(free: u64) -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(free)))
    }

    fn set(&self, free: u64) {
        self.0.store(free, Ordering::Release);
    }
}

impl Volume for Tiny {
    fn free(&self, _: &Path) -> Option<u64> {
        Some(self.0.load(Ordering::Acquire)).filter(|f| *f != u64::MAX)
    }

    fn write(&self, grows: u64) -> std::io::Result<()> {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |f| {
                if f == u64::MAX { Some(f) } else { f.checked_sub(grows) }
            })
            .map(|_| ())
            .map_err(|_| std::io::ErrorKind::StorageFull.into())
    }

    fn every(&self) -> Duration {
        Duration::from_millis(5)
    }
}

fn start(hub: &Hub, node: u64, path: &Path) -> Recording {
    let codec = if path.extension().is_some_and(|e| e == "mov") { Codec::Prores422 } else { Codec::H264 };
    let s = Settings {
        path: path.to_path_buf(),
        codec,
        width: 128,
        height: 96,
        fps: Fps { num: 30, den: 1 },
        threads: 2,
        queue: 4,
        h264: H264Preset::Fast,
        encoder: H264Encoder::Cpu,
    };
    hub.start(NodeId(node), s).unwrap()
}

/// Pushes frames `from..to`, with sound, as far as the recording takes them.
fn push(rec: &Recording, from: i64, to: i64) {
    for index in from..to {
        let mut frame = Frame { index, planes: Box::new(Bytes(vec![2; rec.layout().bytes()])) };
        rec.push_audio(AudioBlock { at: index * 1600, rate: 48_000, channels: vec![vec![0.1; 1600]; 2] });
        while rec.is_running() {
            match rec.push(frame) {
                Ok(()) => break,
                Err(f) => frame = f,
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn until(what: &str, f: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        if Instant::now() > deadline {
            eprintln!("waited in vain: {what}");
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}

fn done(hub: &Hub, node: u64) -> Status {
    until("done", || hub.status(NodeId(node)).unwrap().done);
    hub.status(NodeId(node)).unwrap()
}

#[test]
fn a_movie_on_a_disk_that_fills_up_is_finished_and_plays() {
    for name in ["full.mp4", "full.mov"] {
        let dir = ScratchDir::new("record-disk-full").unwrap();
        let disk = Tiny::new(1 << 40);
        let hub = Hub::with_volume(disk.clone());
        let rec = start(&hub, 1, &dir.join(name));
        push(&rec, 0, 30);
        assert!(until("frames", || rec.status().frames >= 29));
        // Something else takes nearly all of the disk, then the rest of it.
        disk.set(MARGIN);
        push(&rec, 30, 40);
        until("the recording to stop by itself", || hub.status(NodeId(1)).unwrap().done);
        disk.set(0);
        drop(rec);
        let s = done(&hub, 1);
        let movie = penumbra_video::open(Path::new(&s.file), &Limits::default());
        let frames = movie.map(|m| m.info().frames as u64);
        assert!(frames.as_ref().is_ok_and(|f| *f >= 30), "{name}: {frames:?}, {s:?}");
        assert_eq!(frames, Ok(s.frames), "{name}: what was queued is in the file");
        assert!(crate::audio::read(Path::new(&s.file)).unwrap().unwrap().seconds() >= 0.99, "{name}");
        assert!(s.error.as_ref().is_some_and(|e| e.contains("disk")), "{s:?}");
    }
}

#[test]
fn a_low_disk_warns_and_a_disk_without_an_answer_records() {
    let dir = ScratchDir::new("record-disk-low").unwrap();
    let disk = Tiny::new(MARGIN + (500 << 20));
    let hub = Hub::with_volume(disk.clone());
    let rec = start(&hub, 1, &dir.join("low.mp4"));
    push(&rec, 0, 5);
    assert!(until("the warning", || rec.status().disk_seconds.is_some()));
    assert!(rec.is_running());
    // From here on the disk does not say what is free, and takes everything.
    disk.set(u64::MAX);
    assert!(until("no answer", || rec.status().disk_free.is_none()));
    push(&rec, 5, 10);
    drop(rec);
    let s = done(&hub, 1);
    assert_eq!((s.error, s.frames, s.disk_full), (None, 10, false));
}

#[test]
fn this_machine_says_what_is_free_also_for_a_folder_to_come() {
    let dir = ScratchDir::new("record-disk-os").unwrap();
    assert!(crate::disk::Os.free(&dir).is_some_and(|f| f > 0));
    assert!(crate::disk::Os.free(&dir.join("not/yet")).is_some_and(|f| f > 0));
    assert!(crate::disk::Os.free(Path::new("")).is_some_and(|f| f > 0));
}

#[test]
fn a_full_disk_gets_no_new_file() {
    let dir = ScratchDir::new("record-disk-none").unwrap();
    let hub = Hub::with_volume(Tiny::new(MARGIN));
    let rec = start(&hub, 1, &dir.join("none.mp4"));
    let s = done(&hub, 1);
    assert!(s.disk_full && s.error.is_some_and(|e| e.contains("is full")));
    drop(rec);
    let wav = WavSettings { path: dir.join("none.wav"), format: WavFormat::Pcm24 };
    let sound = hub.start_sound(NodeId(2), wav).unwrap();
    assert!(until("the sound to end", || sound.status().done));
    assert!(sound.status().disk_full);
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 0);
}

#[test]
fn recordings_side_by_side_keep_room_for_each_other() {
    let dir = ScratchDir::new("record-disk-two").unwrap();
    let disk = Tiny::new(1 << 40);
    let hub = Hub::with_volume(disk.clone());
    let (a, b) = (start(&hub, 1, &dir.join("a.mp4")), start(&hub, 2, &dir.join("b.mp4")));
    push(&a, 0, 5);
    push(&b, 0, 5);
    // Room for one of them to finish (16 MB of buffers each), not for both.
    disk.set(MARGIN + (24 << 20));
    assert!(until("one to stop", || !a.is_running() || !b.is_running()));
    drop((a, b));
    for node in [1, 2] {
        let s = done(&hub, node);
        let frames = penumbra_video::open(Path::new(&s.file), &Limits::default()).unwrap().info().frames;
        assert_eq!(frames, 5, "{s:?}");
    }
}

#[test]
fn a_sound_recording_ends_before_the_disk_is_full() {
    let dir = ScratchDir::new("record-disk-wav").unwrap();
    let disk = Tiny::new(1 << 40);
    let hub = Hub::with_volume(disk.clone());
    let wav = WavSettings { path: dir.join("take.wav"), format: WavFormat::Pcm24 };
    let rec = hub.start_sound(NodeId(1), wav).unwrap();
    rec.push(AudioBlock { at: 0, rate: 48_000, channels: vec![vec![0.5; 4800]] });
    assert!(until("the sound", || rec.status().samples == 4800));
    disk.set(MARGIN);
    assert!(until("the end", || rec.status().done));
    let s = rec.status();
    assert!(s.disk_full && s.error.is_some());
    assert_eq!(crate::wav::read(Path::new(&s.file)).unwrap().channels[0].len(), 4800);
}

/// A disk whose next answer, once `asked` is set, comes only when `answer` allows it, and is that
/// it is nearly full.
#[derive(Default)]
struct Stalling {
    asked: AtomicBool,
    waiting: AtomicBool,
    answer: AtomicBool,
}

impl Volume for Stalling {
    fn free(&self, _: &Path) -> Option<u64> {
        if !self.asked.load(Ordering::Acquire) {
            return Some(MARGIN * 100);
        }
        self.waiting.store(true, Ordering::Release);
        until("the disk may answer", || self.answer.load(Ordering::Acquire));
        Some(MARGIN / 2)
    }

    fn every(&self) -> Duration {
        Duration::from_millis(5)
    }
}

/// The room for the queued sound was kept, so it belongs into the file.
#[test]
fn a_sound_recording_that_ends_for_the_disk_keeps_what_is_queued() {
    let dir = ScratchDir::new("record-disk-wav-queue").unwrap();
    let disk = Arc::new(Stalling::default());
    let hub = Hub::with_volume(disk.clone());
    let wav = WavSettings { path: dir.join("take.wav"), format: WavFormat::Pcm24 };
    let rec = hub.start_sound(NodeId(1), wav).unwrap();
    let block = |k: i64| AudioBlock { rate: 48_000, at: k * 4800, channels: vec![vec![0.5; 4800]] };
    rec.push(block(0));
    assert!(until("the first block is in the file", || rec.status().samples == 4800));
    disk.asked.store(true, Ordering::Release);
    assert!(until("the recording asks the disk", || disk.waiting.load(Ordering::Acquire)));
    for k in 1..=10 {
        rec.push(block(k));
    }
    disk.answer.store(true, Ordering::Release);
    assert!(until("the recording has ended", || rec.status().done));
    let s = rec.status();
    assert!(s.disk_full && s.error.is_some(), "{s:?}");
    assert_eq!(crate::wav::read(Path::new(&s.file)).unwrap().channels[0].len(), 11 * 4800);
}

#[test]
fn the_room_kept_holds_the_index() {
    let dir = ScratchDir::new("record-disk-index").unwrap();
    for name in ["index.mp4", "index.mov"] {
        let hub = Hub::new();
        let rec = start(&hub, 1, &dir.join(name));
        push(&rec, 0, 3000);
        drop(rec);
        let s = done(&hub, 1);
        let sound = s.audio.as_ref().unwrap().samples;
        let index = index_bytes(&std::fs::read(&s.file).unwrap());
        let bound = (64 << 10) + 64 * s.frames + sound / 1024 * 8;
        assert!(index > 1000 && index <= bound, "{name}: {index} bytes of index, {bound} kept free");
    }
}

/// Bytes of the `moov` box of a movie file.
fn index_bytes(file: &[u8]) -> u64 {
    let mut at = 0;
    while let Some(head) = file.get(at..at + 8) {
        let size = u32::from_be_bytes(head[..4].try_into().unwrap());
        if &head[4..] == b"moov" {
            return u64::from(size);
        }
        at += size as usize;
    }
    panic!("no index");
}
