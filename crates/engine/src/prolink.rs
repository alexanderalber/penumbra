//! Pro DJ Link in the engine: the hub's listeners follow the `chan.prolink_in` nodes (each
//! holds a reader), and simulated players stand in for real ones.
//!
//! Commands: `prolink.status`, `prolink.simulate`, `prolink.inject`.

use std::net::Ipv4Addr;
use std::sync::Arc;

use penumbra_prolink::link::MAX_SIMULATED;
use penumbra_prolink::packet::{ANNOUNCE_PORT, BEAT_PORT, STATUS_PORT};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::command::{CommandError, Registry, args};
use crate::commands::{engine_commands, no_args};
use crate::engine::Engine;

type CmdResult<T> = std::result::Result<T, CommandError>;

/// Bytes one `prolink.inject` takes at most: one datagram.
const MAX_BYTES: usize = 2048;

pub fn register(registry: &mut Registry, engine: &Arc<Engine>) {
    let mut add = engine_commands(registry, engine);
    add(
        "prolink.status",
        "Pro DJ Link: the ports listened on, the devices heard (number, name, kind, address, playing, master, on air, bpm), the keep-alive this computer sends to join, simulated players",
        prolink_status,
    );
    add(
        "prolink.simulate",
        "Simulated Pro DJ Link players inside penumbra, for trying a project without DJ gear: {players? (1 to 4, 0 stops; default 1), bpm? (default 128), pitch? (percent, default 0)}. Player 1 is the tempo master",
        prolink_simulate,
    );
    add(
        "prolink.inject",
        "Take in a Pro DJ Link datagram as if it had arrived: {port (50000, 50001 or 50002), bytes: [81, 115, ...], from? (IPv4, default 127.0.0.1)}. For replaying a capture",
        prolink_inject,
    );
}

fn prolink_status(e: &Engine, p: &Json) -> CmdResult<Json> {
    no_args(p)?;
    serde_json::to_value(e.prolink().status()).map_err(|err| err.to_string().into())
}

fn prolink_simulate(e: &Engine, p: &Json) -> CmdResult<Json> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        players: Option<u8>,
        bpm: Option<f64>,
        pitch: Option<f64>,
    }
    let a: A = args(p)?;
    let players = a.players.unwrap_or(1);
    if players > MAX_SIMULATED {
        return Err(format!("`players` is 0 to {MAX_SIMULATED}").into());
    }
    let bpm = a.bpm.unwrap_or(128.0);
    let pitch = a.pitch.unwrap_or(0.0);
    if !(-100.0..=100.0).contains(&pitch) {
        return Err("`pitch` is -100 to 100 percent".into());
    }
    e.prolink().simulate(players, bpm, pitch).map_err(CommandError::from)?;
    Ok(json!({"players": players, "bpm": bpm, "pitch": pitch}))
}

fn prolink_inject(e: &Engine, p: &Json) -> CmdResult<Json> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        port: u16,
        bytes: Vec<u8>,
        from: Option<String>,
    }
    let a: A = args(p)?;
    if ![ANNOUNCE_PORT, BEAT_PORT, STATUS_PORT].contains(&a.port) {
        return Err("`port` is 50000, 50001 or 50002".into());
    }
    if a.bytes.len() > MAX_BYTES {
        return Err(format!("at most {MAX_BYTES} bytes").into());
    }
    let from = match a.from.as_deref().map(str::trim) {
        None | Some("") => Ipv4Addr::LOCALHOST,
        Some(t) => t
            .parse::<Ipv4Addr>()
            .map_err(|_| CommandError::from(format!("`from`: `{t}` is no IPv4 address")))?,
    };
    let link = e.prolink();
    let before = link.status().packets;
    link.inject(a.port, &a.bytes, from);
    let read = link.status().packets > before;
    Ok(json!({"port": a.port, "bytes": a.bytes.len(), "read": read}))
}
