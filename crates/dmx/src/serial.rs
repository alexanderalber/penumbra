//! The Enttec Open DMX USB: an FTDI FT232R behind an RS-485 driver, no microcontroller. The
//! host makes the whole signal through the serial port (FTDI's virtual COM port driver on
//! Windows, `ftdi_sio` on Linux): 250 kbaud, 8 data bits, no parity, 2 stop bits; a break (the
//! line held low for at least 88 us), the mark after it, then the start code 0 and 512 slots.
//! Without a microcontroller nothing repeats the frame, so a thread sends it again and again.
//!
//! The break goes through the driver as a USB request, so it lasts at least as long as the
//! sleep between setting and clearing it plus the USB round trips (the two calls take about
//! 3 ms here: far above the 88 us minimum, far below the one second maximum). The mark after the break is
//! the gap until the first data byte leaves, again at least one USB frame. A break must not
//! start before the previous frame has left the chip, or it cuts the last slots short; so after
//! writing, [`Line::send`] waits for the driver to drain and in any case until the frame's time on
//! the wire has passed. A driver that never drains is an error after [`WRITE_TIMEOUT`]. One that
//! cannot say how much is left can only be flushed, which has no time limit. Which kind it is shows
//! when the port opens, with nothing sent yet that could be stuck.

use std::io::Write;
use std::time::{Duration, Instant};

use serde::Serialize;
use serialport::{ClearBuffer, DataBits, FlowControl, Parity, SerialPort, SerialPortType, StopBits};

use crate::SLOTS;

/// The DMX512 bit rate.
pub const BAUD: u32 = 250_000;
/// FTDI's USB vendor id.
pub const FTDI_VID: u16 = 0x0403;
/// The FT232R's product id, which the Open DMX USB keeps (Enttec did not give it its own).
pub const FT232R_PID: u16 = 0x6001;
/// How long the break is asked to last. The USB round trips add to it.
pub const BREAK: Duration = Duration::from_micros(150);
/// One frame on the wire: start code and 512 slots of 11 bits each at 250 kbaud.
pub const FRAME_ON_WIRE: Duration = Duration::from_micros(11 * 4 * (SLOTS as u64 + 1));
/// Added to [`FRAME_ON_WIRE`] before the next break may start: the mark after the break and
/// the last USB packet still in the chip.
pub const DRAIN_MARGIN: Duration = Duration::from_millis(2);
/// How long a write may block before it counts as failed (a full frame takes 23 ms).
const WRITE_TIMEOUT: Duration = Duration::from_millis(250);
/// How often the driver is asked whether it has sent the frame.
const DRAIN_POLL: Duration = Duration::from_millis(1);

/// A serial port of this machine, for choosing one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PortInfo {
    /// What to open: `COM5`, `/dev/ttyUSB0`.
    pub name: String,
    /// USB vendor and product id, when it is a USB device.
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    pub serial: Option<String>,
    pub product: Option<String>,
    /// An FTDI FT232R, as the Open DMX USB is (other FT232R adapters look the same).
    pub open_dmx: bool,
}

/// The serial ports of this machine, FT232R ones first.
pub fn ports() -> Result<Vec<PortInfo>, String> {
    // Without libudev, the Linux listing `expect`s `/sys/class/tty` to exist.
    let list = std::panic::catch_unwind(serialport::available_ports)
        .map_err(|_| "cannot list the serial ports".to_string())?
        .map_err(|e| format!("cannot list the serial ports: {e}"))?;
    let mut out: Vec<PortInfo> = list
        .into_iter()
        .map(|p| match p.port_type {
            SerialPortType::UsbPort(u) => PortInfo {
                name: p.port_name,
                vid: Some(u.vid),
                pid: Some(u.pid),
                serial: u.serial_number,
                product: u.product,
                open_dmx: u.vid == FTDI_VID && u.pid == FT232R_PID,
            },
            _ => PortInfo {
                name: p.port_name,
                vid: None,
                pid: None,
                serial: None,
                product: None,
                open_dmx: false,
            },
        })
        .collect();
    out.sort_by(|a, b| b.open_dmx.cmp(&a.open_dmx).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

/// The first FT232R's port, the Open DMX USB if one is plugged in.
pub fn find_open_dmx() -> Option<String> {
    ports().ok()?.into_iter().find(|p| p.open_dmx).map(|p| p.name)
}

/// How long the parts of one frame took, as seen from the host.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// From asking for the break to the call that clears it returning.
    pub brk: Duration,
    /// Writing the frame until the driver had sent it.
    pub write: Duration,
}

/// An open Open DMX USB.
pub struct Line {
    port: Box<dyn SerialPort>,
    name: String,
    /// The driver says how much it still has to send.
    tells: bool,
}

impl Line {
    /// Opens `name` with DMX's line settings.
    pub fn open(name: &str) -> Result<Line, String> {
        let mut port = serialport::new(name, BAUD)
            .data_bits(DataBits::Eight)
            .parity(Parity::None)
            .stop_bits(StopBits::Two)
            .flow_control(FlowControl::None)
            .timeout(WRITE_TIMEOUT)
            .open()
            .map_err(|e| format!("cannot open {name}: {e}"))?;
        // As Enttec's and QLC+'s drivers do; RTS is not wired to the line driver on every
        // revision, but low is the documented state.
        port.write_request_to_send(false).ok();
        port.clear(ClearBuffer::All).ok();
        Ok(Line::on(port, name))
    }

    fn on(port: Box<dyn SerialPort>, name: &str) -> Line {
        let tells = port.bytes_to_write().is_ok();
        Line { port, name: name.to_string(), tells }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sends one frame: break, mark, start code 0 and `slots` (cut or padded to 512).
    pub fn send(&mut self, slots: &[u8]) -> Result<Timing, String> {
        let mut frame = [0u8; SLOTS + 1];
        for (d, s) in frame.iter_mut().skip(1).zip(slots) {
            *d = *s;
        }
        let t0 = Instant::now();
        self.port.set_break().map_err(|e| self.failed("break", e))?;
        std::thread::sleep(BREAK);
        self.port.clear_break().map_err(|e| self.failed("break", e))?;
        let t1 = Instant::now();
        self.port.write_all(&frame).map_err(|e| self.failed("write", e))?;
        self.drain().map_err(|e| self.failed("write", e))?;
        // The driver reports the data as sent while the last of it still sits in the chip
        // (measured with FTDI's VCP driver: 20.4 ms for a frame that takes 22.6 ms on the wire,
        // from a mark after the break of unknown length). A break then would cut the last
        // slots, so none starts before the frame and a margin can have left.
        let on_wire = t1.elapsed();
        if let Some(rest) = (FRAME_ON_WIRE + DRAIN_MARGIN).checked_sub(on_wire) {
            std::thread::sleep(rest);
        }
        Ok(Timing { brk: t1 - t0, write: on_wire })
    }

    /// Waits until the driver has sent what was written. A flush alone has no time limit, so it
    /// comes only once the queue is empty, or when this driver never said how much is in it. One
    /// that did, if only when the port opened, and no longer does is in trouble.
    fn drain(&mut self) -> std::io::Result<()> {
        let start = Instant::now();
        loop {
            match self.port.bytes_to_write() {
                Ok(0) => {
                    self.tells = true;
                    break;
                }
                Ok(_) => self.tells = true,
                Err(e) if self.tells => return Err(e.into()),
                Err(_) => break,
            }
            if start.elapsed() >= WRITE_TIMEOUT {
                // Closing the port must not wait for it either.
                self.port.clear(ClearBuffer::Output).ok();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "the driver does not send what was written",
                ));
            }
            std::thread::sleep(DRAIN_POLL);
        }
        self.port.flush()
    }

    fn failed(&self, what: &str, e: impl std::fmt::Display) -> String {
        format!("{} {what}: {e}", self.name)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    use serialport::Result;

    use super::*;

    /// A port whose driver takes every write and sends `per_ask` bytes of it each time it is asked
    /// how much is left.
    struct Fake {
        queued: Arc<AtomicU32>,
        flushes: Arc<AtomicU64>,
        per_ask: u32,
        /// How often the driver answers that question before it refuses.
        answers: AtomicU32,
    }

    impl Read for Fake {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
    }

    impl Write for Fake {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.queued.fetch_add(u32::try_from(buf.len()).unwrap(), Ordering::Relaxed);
            Ok(buf.len())
        }

        /// The real one waits here for as long as it takes.
        fn flush(&mut self) -> io::Result<()> {
            if self.answers.load(Ordering::Relaxed) == 0 {
                self.queued.store(0, Ordering::Relaxed);
            }
            assert_eq!(self.queued.load(Ordering::Relaxed), 0, "this flush would never return");
            self.flushes.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    impl SerialPort for Fake {
        fn name(&self) -> Option<String> {
            None
        }
        fn baud_rate(&self) -> Result<u32> {
            Ok(BAUD)
        }
        fn data_bits(&self) -> Result<DataBits> {
            Ok(DataBits::Eight)
        }
        fn flow_control(&self) -> Result<FlowControl> {
            Ok(FlowControl::None)
        }
        fn parity(&self) -> Result<Parity> {
            Ok(Parity::None)
        }
        fn stop_bits(&self) -> Result<StopBits> {
            Ok(StopBits::Two)
        }
        fn timeout(&self) -> Duration {
            WRITE_TIMEOUT
        }
        fn set_baud_rate(&mut self, _: u32) -> Result<()> {
            Ok(())
        }
        fn set_data_bits(&mut self, _: DataBits) -> Result<()> {
            Ok(())
        }
        fn set_flow_control(&mut self, _: FlowControl) -> Result<()> {
            Ok(())
        }
        fn set_parity(&mut self, _: Parity) -> Result<()> {
            Ok(())
        }
        fn set_stop_bits(&mut self, _: StopBits) -> Result<()> {
            Ok(())
        }
        fn set_timeout(&mut self, _: Duration) -> Result<()> {
            Ok(())
        }
        fn write_request_to_send(&mut self, _: bool) -> Result<()> {
            Ok(())
        }
        fn write_data_terminal_ready(&mut self, _: bool) -> Result<()> {
            Ok(())
        }
        fn read_clear_to_send(&mut self) -> Result<bool> {
            Ok(false)
        }
        fn read_data_set_ready(&mut self) -> Result<bool> {
            Ok(false)
        }
        fn read_ring_indicator(&mut self) -> Result<bool> {
            Ok(false)
        }
        fn read_carrier_detect(&mut self) -> Result<bool> {
            Ok(false)
        }
        fn bytes_to_read(&self) -> Result<u32> {
            Ok(0)
        }
        fn bytes_to_write(&self) -> Result<u32> {
            let answers = self.answers.load(Ordering::Relaxed);
            if answers == 0 {
                return Err(serialport::Error::new(serialport::ErrorKind::Unknown, "not supported"));
            }
            self.answers.store(answers - 1, Ordering::Relaxed);
            let left = self.queued.load(Ordering::Relaxed).saturating_sub(self.per_ask);
            self.queued.store(left, Ordering::Relaxed);
            Ok(left)
        }
        fn clear(&self, _: ClearBuffer) -> Result<()> {
            self.queued.store(0, Ordering::Relaxed);
            Ok(())
        }
        fn try_clone(&self) -> Result<Box<dyn SerialPort>> {
            Err(serialport::Error::new(serialport::ErrorKind::Unknown, "not here"))
        }
        fn set_break(&self) -> Result<()> {
            Ok(())
        }
        fn clear_break(&self) -> Result<()> {
            Ok(())
        }
    }

    fn line(per_ask: u32, answers: u32) -> (Line, Arc<AtomicU32>, Arc<AtomicU64>) {
        let (queued, flushes) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU64::new(0)));
        let port =
            Fake { queued: queued.clone(), flushes: flushes.clone(), per_ask, answers: answers.into() };
        (Line::on(Box::new(port), "fake"), queued, flushes)
    }

    #[test]
    fn a_frame_waits_for_the_driver_to_drain() {
        let (mut l, queued, flushes) = line(200, u32::MAX);
        let t = l.send(&[1; SLOTS]).unwrap();
        assert_eq!((queued.load(Ordering::Relaxed), flushes.load(Ordering::Relaxed)), (0, 1));
        assert!(t.write < WRITE_TIMEOUT, "{t:?}");
    }

    #[test]
    fn a_driver_that_never_drains_is_an_error() {
        let (mut l, queued, flushes) = line(0, u32::MAX);
        let start = Instant::now();
        let e = l.send(&[1; SLOTS]).unwrap_err();
        assert!(e.contains("does not send"), "{e}");
        assert!(start.elapsed() >= WRITE_TIMEOUT);
        // Nothing is left for closing the port to wait for.
        assert_eq!((queued.load(Ordering::Relaxed), flushes.load(Ordering::Relaxed)), (0, 0));
    }

    #[test]
    fn a_driver_that_does_not_say_how_much_is_left_still_sends() {
        let (mut l, queued, flushes) = line(200, 0);
        for n in 1..=3 {
            l.send(&[1; SLOTS]).unwrap();
            assert_eq!((queued.load(Ordering::Relaxed), flushes.load(Ordering::Relaxed)), (0, n));
        }
    }

    #[test]
    fn a_driver_that_stops_answering_is_an_error() {
        // Opening takes one question, a frame three.
        let (mut l, _, flushes) = line(200, 4);
        l.send(&[1; SLOTS]).unwrap();
        let e = l.send(&[1; SLOTS]).unwrap_err();
        assert!(e.contains("not supported"), "{e}");
        assert_eq!(flushes.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_driver_that_stops_answering_in_its_first_frame_is_an_error() {
        let (mut l, _, flushes) = line(200, 1);
        let e = l.send(&[1; SLOTS]).unwrap_err();
        assert!(e.contains("not supported"), "{e}");
        assert_eq!(flushes.load(Ordering::Relaxed), 0, "a flush may never come back");
    }
}
