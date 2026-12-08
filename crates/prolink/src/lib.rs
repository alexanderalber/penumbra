//! Pro DJ Link in: the tempo, beats and bars of Pioneer and AlphaTheta players and mixers on
//! the LAN.
//!
//! - [`packet`]: the packets read (keep-alives, beats, player and mixer status) and the
//!   keep-alive sent, each checked against its length.
//! - [`follow`]: which device to follow (the tempo master, a mixer, or a player by number) and
//!   its beat between two packets.
//! - [`link`]: the listeners on UDP 50000 to 50002, the devices heard, the keep-alive that makes
//!   the players send their status, and simulated players.
//! - [`nic`]: this machine's interface towards the devices.
//!
//! Track metadata, waveforms and the players' databases are not read. No GPU, no UI, no graph:
//! the node type lives in `penumbra-ops`, the commands in `penumbra-engine`.

pub mod follow;
pub mod link;
pub mod nic;
pub mod packet;

pub use follow::{Follow, Kind, Why, choose, follow};
pub use link::{Device, Link, Reader, Reading, Status};
