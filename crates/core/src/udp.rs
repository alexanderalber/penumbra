//! Receiving UDP datagrams with a time limit, without losing any to that limit.
//!
//! A socket's own read timeout must not be used for this. On Windows, a receive that times out
//! while a datagram arrives takes the datagram along: it is neither returned nor left in the
//! socket's buffer. That hits the message sent once and alone, such as a cue. An [`Inbox`] waits
//! with `poll` instead, which only looks at the socket, and receives without blocking.
//!
//! Nothing another machine sends is an error of the socket either: see [`Inbox::receive`].

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// A bound UDP socket to receive from.
#[derive(Debug)]
pub struct Inbox(UdpSocket);

impl Inbox {
    /// Takes the socket over and makes it non-blocking, for sends as well.
    pub fn new(socket: UdpSocket) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self(socket))
    }

    /// The socket, for its address, its options and sending.
    pub fn socket(&self) -> &UdpSocket {
        &self.0
    }

    /// The next datagram, as soon as it is there; `None` when none came within `timeout`. It may
    /// also be `None` earlier (a signal, a datagram the system discarded), so call it in a loop.
    ///
    /// A datagram larger than `buf` is dropped on Windows and cut to `buf` elsewhere. An error
    /// means that the socket itself failed.
    pub fn receive(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<(usize, SocketAddr)>> {
        if let Some(got) = self.waiting(buf)? {
            return Ok(Some(got));
        }
        let limit = Timespec::try_from(timeout).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        match poll(&mut [PollFd::new(&self.0, PollFlags::IN)], Some(&limit)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => Ok(None),
            Ok(_) => self.waiting(buf),
            Err(e) => Err(e.into()),
        }
    }

    /// A datagram that has arrived already.
    fn waiting(&self, buf: &mut [u8]) -> io::Result<Option<(usize, SocketAddr)>> {
        match self.0.recv_from(buf) {
            Ok(got) => Ok(Some(got)),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => Ok(None),
            Err(e) if from_outside(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// Whether a failed receive is about one datagram and leaves the socket in order. Windows reports
/// a datagram larger than the buffer (`WSAEMSGSIZE`) and, on the next receive, what became of one
/// sent earlier: nobody listens there (`WSAECONNRESET`), or it ran out of hops (`WSAENETRESET`).
/// Anyone on the network can cause all three.
fn from_outside(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(10040 | 10052 | 10054))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Instant;

    fn inbox() -> (Inbox, SocketAddr) {
        let inbox = Inbox::new(UdpSocket::bind("127.0.0.1:0").unwrap()).unwrap();
        let to = inbox.socket().local_addr().unwrap();
        (inbox, to)
    }

    #[test]
    fn an_empty_inbox_waits_for_its_timeout() {
        let (inbox, _) = inbox();
        let started = Instant::now();
        assert!(inbox.receive(&mut [0; 16], Duration::from_millis(60)).unwrap().is_none());
        // The system's timer may be a tick early.
        assert!(started.elapsed() >= Duration::from_millis(40), "{:?}", started.elapsed());
    }

    #[test]
    fn a_datagram_larger_than_the_buffer_is_no_error() {
        let (inbox, to) = inbox();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.send_to(&[1; 100], to).unwrap();
        sender.send_to(b"next", to).unwrap();
        let mut buf = [0u8; 16];
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            match inbox.receive(&mut buf, Duration::from_millis(50)).unwrap() {
                Some((4, _)) => return assert_eq!(&buf[..4], b"next"),
                // Cut to the buffer, where the system does that.
                Some((n, _)) => assert_eq!(n, buf.len()),
                None => {}
            }
        }
        panic!("the datagram after it never came");
    }

    #[test]
    fn an_answer_that_nobody_listens_is_no_error() {
        let (inbox, to) = inbox();
        // A port that is closed again: Windows reports it on the inbox's next receive.
        let closed = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        inbox.socket().send_to(b"anyone?", closed).unwrap();
        UdpSocket::bind("127.0.0.1:0").unwrap().send_to(b"next", to).unwrap();
        let mut buf = [0u8; 16];
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            if let Some((n, _)) = inbox.receive(&mut buf, Duration::from_millis(50)).unwrap() {
                return assert_eq!(&buf[..n], b"next");
            }
        }
        panic!("the datagram after it never came");
    }

    /// Single datagrams, each sent only after the one before was taken, at times spread around
    /// the end of the receiver's wait, on a busy machine. With a read timeout on the socket, many
    /// of these senders lose one on Windows.
    #[test]
    fn a_datagram_that_arrives_as_the_wait_ends_is_not_lost() {
        const TIMEOUT: Duration = Duration::from_millis(15);
        let done = AtomicBool::new(false);
        let lost: u64 = std::thread::scope(|s| {
            // The loss needs a receiver that is slow to wake.
            for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
                s.spawn(|| {
                    while !done.load(Ordering::Acquire) {
                        std::hint::spin_loop();
                    }
                });
            }
            let pairs: Vec<_> = (0..64u64)
                .map(|pair| {
                    let (inbox, to) = inbox();
                    let done = &done;
                    let taken = std::sync::Arc::new(AtomicU64::new(0));
                    let seen = taken.clone();
                    s.spawn(move || {
                        let mut buf = [0u8; 16];
                        while !done.load(Ordering::Acquire) {
                            if let Some((n, _)) = inbox.receive(&mut buf, TIMEOUT).unwrap() {
                                let id = u64::from_le_bytes(buf[..n].try_into().unwrap());
                                seen.store(id, Ordering::Release);
                            }
                        }
                    });
                    s.spawn(move || {
                        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
                        for id in 1..=100u64 {
                            std::thread::sleep(Duration::from_micros((id * 7919 + pair * 611) % 32_000));
                            sender.send_to(&id.to_le_bytes(), to).unwrap();
                            let sent = Instant::now();
                            while taken.load(Ordering::Acquire) != id {
                                // Long enough for a machine under load: a lost one never comes.
                                if sent.elapsed() > Duration::from_secs(20) {
                                    return 1;
                                }
                                std::thread::sleep(Duration::from_millis(1));
                            }
                        }
                        0
                    })
                })
                .collect();
            let lost = pairs.into_iter().map(|p| p.join().unwrap()).sum();
            done.store(true, Ordering::Release);
            lost
        });
        assert_eq!(lost, 0, "senders whose datagram never arrived");
    }
}
