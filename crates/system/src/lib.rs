//! The show machine around penumbra: which displays are connected and how to name them
//! stably ([`display`]), and the operating-system settings that can ruin a show, checked and
//! fixed on request ([`checks`], the commands `system.check` and `system.fix`), among them
//! Win+P's display arrangement ([`arrangement`]). Also whether the
//! taskbar is light, for the app icon ([`appearance`]). How busy CPU and GPU are ([`load`]),
//! with NVIDIA GPUs' power, temperature and clock ([`nvml`]). Keeping the displays on while
//! output windows are open ([`awake`]). The console window's closing and Ctrl+C ([`console`]). Where the mouse pointer is ([`pointer`]).
//! Which file a name stands for ([`file_id`]).
//!
//! OS-specific code lives here and in the output crate only; the Windows calls are in one module
//! (the console's handler in [`console`], a file's number in [`file_id`]) and NVIDIA's library in another, with macOS process counters and thread priorities in
//! [`process`]: the crate's only `unsafe`. No graphics API, no UI.

pub mod appearance;
pub mod arrangement;
pub mod awake;
pub mod checks;
pub mod console;
pub mod display;
pub mod file_id;
pub mod load;
pub mod nvml;
pub mod pointer;
pub mod process;
#[cfg(windows)]
mod windows;

pub use awake::KeepAwake;
pub use checks::{Check, CheckStatus, Previous};
pub use display::{DisplayDetails, Problem, Resolved, displays, resolve, resolve_following};
pub use file_id::file_id;
pub use load::{GpuSensors, Load, LoadMeter};
pub use process::ProcessStats;
