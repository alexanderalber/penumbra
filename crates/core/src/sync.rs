//! Locking that survives a panic in another thread, and joining a thread that may never end.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Locks `m`, also when a thread panicked while holding it. A panic is caught and reported where
/// it happens; the data is used as that thread left it, rather than every later lock failing too.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long a shutdown waits for the threads that call a driver: longer than their longest wait
/// with a time limit, a second for a connection.
pub const DRIVER_WAIT: Duration = Duration::from_secs(2);

/// Joins `thread` if it ends by `deadline`. `false` when it did not: it is then left to end by
/// itself or with the process, since nothing can call it back out of a driver.
#[must_use]
pub fn join_by(thread: JoinHandle<()>, deadline: Instant) -> bool {
    while !thread.is_finished() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(Duration::from_millis(2)));
    }
    thread.join().ok();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_that_never_ends_is_left_behind() {
        let (stuck, release) = std::sync::mpsc::channel::<()>();
        let start = Instant::now();
        let thread = std::thread::spawn(move || {
            release.recv().ok();
        });
        assert!(!join_by(thread, start + Duration::from_millis(50)));
        assert!(start.elapsed() >= Duration::from_millis(50));
        drop(stuck);
        // One that ends is joined, and a finished one also after the deadline.
        assert!(join_by(std::thread::spawn(|| ()), start + Duration::from_secs(60)));
        let done = std::thread::spawn(|| ());
        while !done.is_finished() {
            std::thread::yield_now();
        }
        assert!(join_by(done, start));
    }
}
