//! The software GPU of this crate's tests.

use std::sync::{Mutex, MutexGuard, OnceLock};

use penumbra_core::lock;
use penumbra_gpu::{AdapterChoice, Gpu};

/// The software device all tests of the process share. Two WARP devices at work at once can crash
/// the process inside `d3d10warp.dll`, and the tests run on many threads. `None` where no software
/// adapter exists; on Windows WARP always does, so there it is an error.
pub(crate) fn gpu() -> Option<Gpu> {
    static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
    GPU.get_or_init(open).clone()
}

/// A device of the test's own, for a test that ends it or measures the whole device. One such
/// test runs at a time: the guard keeps the next one out, so hold it until the end.
pub(crate) fn own_gpu() -> Option<(MutexGuard<'static, ()>, Gpu)> {
    static ONE: Mutex<()> = Mutex::new(());
    let turn = lock(&ONE);
    Some((turn, open()?))
}

fn open() -> Option<Gpu> {
    match Gpu::headless(AdapterChoice::Software) {
        Ok(g) => Some(g),
        Err(e) if cfg!(windows) => panic!("WARP must exist on Windows: {e}"),
        Err(e) => {
            eprintln!("skipping GPU tests: {e}");
            None
        }
    }
}
