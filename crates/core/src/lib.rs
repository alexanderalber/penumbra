//! The vocabulary every other penumbra crate shares: show time in integer ticks, ids, names
//! and parameter paths, parameter values and their metadata, the common error type, a lock
//! that survives a panic elsewhere, joining
//! a thread that may never end ([`sync`]), receiving from a UDP socket ([`udp`]) and a TCP stream with time limits ([`tcp`]),
//! finding the files that ship with penumbra ([`shipped`]).
//!
//! No GPU, no UI, no threads (one thread-local: the node being cooked, [`cooking`]).

pub mod bind;
pub mod chan;
pub mod cooking;
pub mod declare;
pub mod error;
pub mod files;
pub mod id;
pub mod pace;
pub mod palette;
pub mod param;
pub mod path;
pub mod scratch;
pub mod shipped;
pub mod sync;
pub mod table;
pub mod tcp;
pub mod time;
pub mod udp;
pub mod value;

pub use bind::{Cell, Index, NumberFormat};
pub use chan::{Channel, Chans, SampleAxis};
pub use error::Error;
pub use id::{GroupId, NodeId};
pub use pace::{PaceSource, Pacer};
pub use param::{
    BindTarget, ChoiceDoc, ChoiceHelp, Condition, Curve, MORE, ParamHelp, ParamKind, ParamSpec, Range,
    Resolves, Special, Unit,
};
pub use path::{Name, NodePath, ParamPart, ParamPath};
pub use sync::lock;
pub use table::Table;
pub use time::{Advance, FrameTime, LatePolicy, Rate, ShowClock, TICKS_PER_SECOND, Tick};
pub use value::Value;
