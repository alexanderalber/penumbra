//! The app's log on stderr, written by a thread of its own.
//!
//! A write to stderr can block for as long as somebody likes: text selected in a Windows console
//! holds every write until the selection is gone, and a pipe nobody reads fills up. So no thread
//! that logs writes itself. A line goes into a bounded queue, and the writer thread takes it from
//! there. When the queue is full the line is left out and counted; the log says how many are
//! missing once the writer gets on.
//!
//! What must come out before the process ends waits for the writer with [`Log::flush`], for a
//! limited time. A process that Windows ends at once (an access violation) loses the lines of its
//! last moment.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use penumbra_core::lock;

/// Lines that may wait for the writer.
const QUEUE: usize = 4096;

/// How long the last lines may take when the process ends.
const LAST_LINES: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Shared {
    /// Lines put into the queue.
    queued: AtomicU64,
    /// Lines left out since the log last said so.
    dropped: AtomicU64,
    /// Lines written. Only the writer and [`Log::flush`] take this lock.
    written: Mutex<u64>,
    progress: Condvar,
}

/// The queue's end for the threads that log. A `Write` whose every call is one whole line.
#[derive(Clone)]
pub struct Log {
    tx: SyncSender<Vec<u8>>,
    shared: Arc<Shared>,
}

impl Log {
    /// Starts the writer thread for `sink`, with room for `queue` lines.
    pub fn start(sink: impl Write + Send + 'static, queue: usize) -> std::io::Result<Self> {
        let (tx, rx) = sync_channel(queue);
        let shared = Arc::new(Shared::default());
        let theirs = Arc::clone(&shared);
        std::thread::Builder::new().name("log".into()).spawn(move || write_lines(sink, &rx, &theirs))?;
        Ok(Log { tx, shared })
    }

    /// Queues one line; never waits.
    pub fn line(&self, line: Vec<u8>) {
        match self.tx.try_send(line) {
            Ok(()) => self.shared.queued.fetch_add(1, Ordering::AcqRel),
            Err(_) => self.shared.dropped.fetch_add(1, Ordering::AcqRel),
        };
    }

    /// Waits until everything queued so far is written, for `timeout` at most; whether it is.
    pub fn flush(&self, timeout: Duration) -> bool {
        let goal = self.shared.queued.load(Ordering::Acquire);
        let end = Instant::now() + timeout;
        let mut written = lock(&self.shared.written);
        while *written < goal {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            written = match self.shared.progress.wait_timeout(written, left) {
                Ok((guard, _)) => guard,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        true
    }
}

impl Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.line(buf.to_vec());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The writer thread. A sink that fails (its console was closed) is written to all the same: the
/// next line may work again, and there is nobody to tell.
fn write_lines(mut sink: impl Write, rx: &Receiver<Vec<u8>>, shared: &Shared) {
    let mut since_note = 0;
    loop {
        // The lines left out came after those waiting, so the note follows them.
        let next = match rx.try_recv() {
            Ok(line) if since_note < QUEUE => Some(line),
            other => {
                since_note = 0;
                let dropped = shared.dropped.swap(0, Ordering::AcqRel);
                if dropped > 0 {
                    let _ = writeln!(sink, "[{dropped} log lines left out: the log could not be written]");
                    let _ = sink.flush();
                }
                match other {
                    Ok(line) => Some(line),
                    Err(TryRecvError::Empty) => rx.recv().ok(),
                    Err(TryRecvError::Disconnected) => None,
                }
            }
        };
        let Some(line) = next else { return };
        since_note += 1;
        let _ = sink.write_all(&line);
        let _ = sink.flush();
        *lock(&shared.written) += 1;
        shared.progress.notify_all();
    }
}

static LOG: OnceLock<Log> = OnceLock::new();

/// Sends the log and the messages of panics to stderr through the queue. `RUST_LOG` and
/// `RUST_LOG_STYLE` work as usual. Without a writer thread the log goes to stderr directly.
pub fn init() {
    let mut builder = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    let choice = match std::env::var("RUST_LOG_STYLE").as_deref() {
        Ok("always") => anstream::ColorChoice::Always,
        Ok("never") => anstream::ColorChoice::Never,
        // Colours on a terminal, none in a file or a pipe.
        _ => anstream::AutoStream::choice(&std::io::stderr()),
    };
    let sink = anstream::AutoStream::new(std::io::stderr(), choice);
    match Log::start(sink, QUEUE) {
        Ok(log) => {
            // The sink takes the colours out again where they do not belong.
            builder
                .write_style(env_logger::WriteStyle::Always)
                .target(env_logger::Target::Pipe(Box::new(log.clone())));
            if LOG.set(log).is_ok() {
                std::panic::set_hook(Box::new(|info| {
                    if let Some(log) = LOG.get() {
                        panicked(log, info);
                    }
                }));
            }
            builder.init();
        }
        Err(e) => {
            builder.init();
            log::warn!("the log has no thread of its own: {e}");
        }
    }
}

/// Lets the last lines out before the process ends.
pub fn flush() {
    if let Some(log) = LOG.get() {
        log.flush(LAST_LINES);
    }
}

/// Logs a panic the way Rust prints it. Most panics are caught and the thread goes on, so it does
/// not wait here; only a panic that ends the process does.
fn panicked(log: &Log, info: &std::panic::PanicHookInfo<'_>) {
    let what = (info.payload().downcast_ref::<&str>().copied())
        .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
        .unwrap_or("a panic without a message");
    let thread = std::thread::current();
    let place = info.location().map(|l| format!(" at {l}")).unwrap_or_default();
    let mut text = format!("\nthread '{}' panicked{place}:\n{what}\n", thread.name().unwrap_or("<unnamed>"));
    let trace = std::backtrace::Backtrace::capture();
    if trace.status() == std::backtrace::BacktraceStatus::Captured {
        text.push_str(&format!("stack backtrace:\n{trace}\n"));
    }
    log.line(text.into_bytes());
    if ends_the_process(what) {
        log.flush(LAST_LINES);
    }
}

/// Whether Rust aborts after the panic `what`: one that may not unwind, with the standard
/// library's own words for it.
fn ends_the_process(what: &str) -> bool {
    what.starts_with("panic in a function that cannot unwind")
        || what.starts_with("panic in a destructor during cleanup")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A console with text selected: writes wait until the gate opens.
    #[derive(Clone, Default)]
    struct Console(Arc<Gate>);

    #[derive(Default)]
    struct Gate {
        /// Whether writes pass, and what was written.
        state: Mutex<(bool, Vec<u8>)>,
        opened: Condvar,
    }

    impl Console {
        fn stuck() -> Self {
            Self::default()
        }

        fn release(&self) {
            lock(&self.0.state).0 = true;
            self.0.opened.notify_all();
        }

        fn text(&self) -> String {
            String::from_utf8(lock(&self.0.state).1.clone()).unwrap()
        }
    }

    impl Write for Console {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let mut state = lock(&self.0.state);
            while !state.0 {
                state = self.0.opened.wait(state).unwrap();
            }
            state.1.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn logger(target: Box<dyn Write + Send>) -> env_logger::Logger {
        env_logger::Builder::new()
            .filter_level(log::LevelFilter::Info)
            .format(|buf, record| writeln!(buf, "{}", record.args()))
            .target(env_logger::Target::Pipe(target))
            .build()
    }

    fn say(logger: &env_logger::Logger, text: &str) {
        use log::Log as _;
        logger.log(&log::Record::builder().level(log::Level::Info).args(format_args!("{text}")).build());
    }

    #[test]
    fn a_stuck_console_holds_up_no_thread_that_logs() {
        let console = Console::stuck();
        let log = Log::start(console.clone(), 8).unwrap();
        let logger = logger(Box::new(log.clone()));
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for i in 0..100 {
                say(&logger, &format!("line {i}"));
            }
            done.send(()).unwrap();
        });
        finished.recv_timeout(Duration::from_secs(10)).expect("the thread that logs hangs");
        assert!(!log.flush(Duration::from_millis(50)), "nothing can be out yet");

        console.release();
        assert!(log.flush(Duration::from_secs(10)));
        // The writer looks for left-out lines after the queue is empty.
        let end = Instant::now() + Duration::from_secs(10);
        while !console.text().contains("left out") && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let text = console.text();
        let written = text.lines().filter(|l| l.starts_with("line ")).count();
        assert!((8..=9).contains(&written), "{text}");
        assert!(text.starts_with("line 0\nline 1\n"), "{text}");
        assert!(text.contains(&format!("[{} log lines left out", 100 - written)), "{text}");
    }

    #[test]
    fn the_last_lines_are_out_after_a_flush() {
        let console = Console::stuck();
        console.release();
        let log = Log::start(console.clone(), 1000).unwrap();
        let logger = logger(Box::new(log.clone()));
        for i in 0..500 {
            say(&logger, &format!("line {i}"));
        }
        assert!(log.flush(Duration::from_secs(10)));
        assert!(console.text().ends_with("line 499\n"));
    }

    #[test]
    fn a_panic_that_aborts_is_told_from_one_that_is_caught() {
        assert!(ends_the_process("panic in a function that cannot unwind"));
        assert!(!ends_the_process("index out of bounds"));
    }
}
