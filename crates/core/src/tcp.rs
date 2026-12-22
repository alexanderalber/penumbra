//! Reading and writing a TCP stream with a time limit, without the socket's own timeouts.
//!
//! Those must not be used on Windows. A `recv` that times out while bytes arrive now and then
//! returns "Overlapped I/O operation is in progress" (error 997), which says that the system has
//! not finished with the read, so it may still write to a buffer the caller has freed. The bytes
//! are not returned. A `send` that times out may have sent its bytes all the same, so repeating it
//! sends them twice. A [`Stream`] waits with `poll` instead, which only looks at the socket,
//! and reads and writes without blocking.

use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// A TCP connection whose reads and writes give up after a while, with [`ErrorKind::TimedOut`].
/// Nothing was read or written then, so the call can be repeated.
#[derive(Debug)]
pub struct Stream {
    socket: TcpStream,
    read: Duration,
    write: Duration,
}

impl Stream {
    /// Takes the socket over; one read waits for at most `read`, one write for at most `write`.
    /// The socket becomes non-blocking, and so does every clone of it.
    pub fn new(socket: TcpStream, read: Duration, write: Duration) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self { socket, read, write })
    }

    /// The socket, for its addresses, its options and shutting it down.
    pub fn socket(&self) -> &TcpStream {
        &self.socket
    }

    /// Runs `op` until it no longer has to wait, for `limit` at most.
    fn within(
        &self,
        limit: Duration,
        wait_for: PollFlags,
        mut op: impl FnMut(&TcpStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let started = Instant::now();
        let mut woken = false;
        loop {
            match op(&self.socket) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                done => return done,
            }
            if woken {
                // `poll` also returns for a peer that closed its sending side, even when only
                // room to write was asked for. Without a pause this would spin.
                std::thread::sleep(Duration::from_millis(1));
            }
            let left = limit.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Err(ErrorKind::TimedOut.into());
            }
            woken = match ready(&self.socket, wait_for, left) {
                Ok(what) if what.is_empty() => return Err(ErrorKind::TimedOut.into()),
                Ok(_) => true,
                Err(e) if e.kind() == ErrorKind::Interrupted => false,
                Err(e) => return Err(e),
            };
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.within(self.read, PollFlags::IN, |mut s| s.read(buf))
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.within(self.write, PollFlags::OUT, |mut s| s.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        (&self.socket).flush()
    }
}

/// Whether `socket` takes more bytes, waiting for at most `timeout`. After a yes, one write of a
/// few hundred bytes does not block, on a blocking socket either.
pub fn writable(socket: &TcpStream, timeout: Duration) -> io::Result<bool> {
    Ok(ready(socket, PollFlags::OUT, timeout)?.contains(PollFlags::OUT))
}

/// What `poll` reports about `socket`; empty when nothing happened within `timeout`.
fn ready(socket: &TcpStream, what: PollFlags, timeout: Duration) -> io::Result<PollFlags> {
    let limit = Timespec::try_from(timeout).map_err(|_| io::Error::from(ErrorKind::InvalidInput))?;
    let mut fds = [PollFd::new(socket, what)];
    poll(&mut fds, Some(&limit))?;
    let [fd] = fds;
    Ok(fd.revents())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Shutdown, TcpListener};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    const LONG: Duration = Duration::from_secs(20);

    /// A stream with these limits, and the other end.
    fn pair(read: Duration, write: Duration) -> (Stream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        peer.set_nodelay(true).unwrap();
        (Stream::new(listener.accept().unwrap().0, read, write).unwrap(), peer)
    }

    #[test]
    fn a_silent_stream_times_out_and_a_closed_one_ends() {
        let (mut stream, peer) = pair(Duration::from_millis(60), LONG);
        // The fault is too rare for a short test to meet, so look at the cause.
        assert_eq!(stream.socket().read_timeout().unwrap(), None);
        assert_eq!(stream.socket().write_timeout().unwrap(), None);
        let started = Instant::now();
        assert_eq!(stream.read(&mut [0; 16]).unwrap_err().kind(), ErrorKind::TimedOut);
        // The system's timer may be a tick early.
        assert!(started.elapsed() >= Duration::from_millis(40), "{:?}", started.elapsed());
        drop(peer);
        assert_eq!(stream.read(&mut [0; 16]).unwrap(), 0);
    }

    /// The peer makes room at about the time the writes give up. It has closed its own sending
    /// side, which `poll` reports as well.
    #[test]
    fn a_write_that_times_out_wrote_nothing() {
        let (mut stream, mut peer) = pair(LONG, Duration::from_millis(10));
        assert!(writable(stream.socket(), Duration::ZERO).unwrap());
        peer.shutdown(Shutdown::Write).unwrap();
        let reader = std::thread::spawn(move || {
            let mut got = Vec::new();
            let mut buf = vec![0u8; 1 << 16];
            let started = Instant::now();
            for i in 0u64.. {
                if started.elapsed() < Duration::from_secs(1) {
                    std::thread::sleep(Duration::from_micros((i * 7919) % 20_000));
                }
                match peer.read(&mut buf).unwrap() {
                    0 => break,
                    n => got.extend_from_slice(&buf[..n]),
                }
            }
            got
        });
        let bytes: Vec<u8> = (0..=250).cycle().take(251 + (1 << 14)).collect();
        let (mut sent, mut timeouts) = (0, 0);
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(1) {
            match stream.write(&bytes[sent % 251..]) {
                Ok(n) => sent += n,
                Err(e) => {
                    assert_eq!(e.kind(), ErrorKind::TimedOut);
                    timeouts += 1;
                }
            }
        }
        drop(stream);
        let got = reader.join().unwrap();
        assert!(timeouts > 0);
        assert_eq!(got.len(), sent);
        assert!(got.iter().enumerate().all(|(i, b)| usize::from(*b) == i % 251));
    }

    #[test]
    fn a_full_stream_is_not_writable() {
        let (mut stream, peer) = pair(LONG, Duration::from_millis(200));
        peer.shutdown(Shutdown::Write).unwrap();
        while stream.write(&[0; 1 << 14]).is_ok() {}
        assert!(!writable(stream.socket(), Duration::from_millis(50)).unwrap());
    }

    #[test]
    fn a_slow_reader_gets_all_of_a_long_write() {
        let (mut stream, mut peer) = pair(LONG, LONG);
        let bytes: Vec<u8> = (0..=250).cycle().take(8 << 20).collect();
        let reader = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let mut got = Vec::new();
            peer.read_to_end(&mut got).unwrap();
            got
        });
        stream.write_all(&bytes).unwrap();
        drop(stream);
        assert!(reader.join().unwrap() == bytes);
    }

    /// Single messages, each sent only after the one before was read, at times spread around the
    /// end of the reader's wait.
    #[test]
    fn bytes_that_arrive_as_the_wait_ends_are_read() {
        let pairs: Vec<_> = (0..32u64)
            .map(|pair_no| {
                let (mut stream, mut peer) = pair(Duration::from_millis(10), LONG);
                let taken = Arc::new(AtomicU64::new(0));
                let seen = taken.clone();
                let reader = std::thread::spawn(move || {
                    let mut buf = [0u8; 64];
                    loop {
                        match stream.read(&mut buf) {
                            Ok(0) => return,
                            Ok(n) => {
                                seen.fetch_add(n as u64, Ordering::AcqRel);
                            }
                            Err(e) => assert_eq!(e.kind(), ErrorKind::TimedOut, "{e}"),
                        }
                    }
                });
                std::thread::spawn(move || {
                    for i in 1..=100u64 {
                        std::thread::sleep(Duration::from_micros((i * 7919 + pair_no * 611) % 20_000));
                        peer.write_all(&i.to_le_bytes()).unwrap();
                        let sent = Instant::now();
                        while taken.load(Ordering::Acquire) != i * 8 {
                            assert!(sent.elapsed() < LONG, "message {i} never arrived");
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                    drop(peer);
                    reader.join().unwrap();
                })
            })
            .collect();
        for p in pairs {
            p.join().unwrap();
        }
    }
}
