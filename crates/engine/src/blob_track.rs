//! Blob trackers in the engine. Commands: `blob_track.learn`, `blob_track.capture`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use penumbra_core::{NodeId, NodePath, Value};
use penumbra_ops::tex::blob_track::{BLOB_TRACK, BlobTracks};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::command::{CommandError, FnCommand, Registry, args};
use crate::commands::require;
use crate::engine::Engine;

type CmdResult<T> = std::result::Result<T, CommandError>;

/// How long `blob_track.capture` with `wait` waits past the node's own `wait`: the camera's
/// pictures and the analysis.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);

pub fn register(registry: &mut Registry, engine: &Arc<Engine>) {
    let e = Arc::clone(engine);
    registry.register(FnCommand::new(
        "blob_track.learn",
        "A tex.blob_track takes a frame as the background (the empty scene): {path, delay?} (seconds before it does, default 0). \
         With `mode` capture it asks for the even light first, as a capture does",
        move |p| learn_command(&e, p),
    ));
    let e = Arc::clone(engine);
    registry.register(FnCommand::new(
        "blob_track.capture",
        "A tex.blob_track in `mode` capture looks at the surface now: its channel `light` turns 1, it waits \
         for the light to reach the camera (`wait`), takes one picture and holds its blobs until the next \
         capture; {path, wait?} (true: return when done, with the number of blobs; default false)",
        move |p| capture_command(&e, p),
    ));
}

fn learn_command(e: &Engine, p: &Json) -> CmdResult<Json> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        path: NodePath,
        delay: Option<f64>,
    }
    let a: A = args(p)?;
    let delay = learn(e, &a.path, a.delay.unwrap_or(0.0))?;
    Ok(json!({"path": a.path.to_string(), "delay": delay.as_secs_f64()}))
}

/// `blob_track.learn`: the `tex.blob_track` at `path` takes the first frame after `delay`
/// seconds as its background. Returns the delay.
pub fn learn(e: &Engine, path: &NodePath, delay: f64) -> CmdResult<Duration> {
    let id = tracker(e, path)?;
    if !(0.0..=600.0).contains(&delay) {
        return Err(CommandError("`delay` must be 0 to 600 seconds".into()));
    }
    let delay = Duration::from_secs_f64(delay);
    let learned =
        e.on_cook(move |st| st.cooker.resource::<BlobTracks>().is_some_and(|t| t.learn(id, delay)))?;
    if !learned {
        return Err(not_cooked(path));
    }
    Ok(delay)
}

fn not_cooked(path: &NodePath) -> CommandError {
    CommandError(format!("{path} has not cooked yet (is it shown or connected?)"))
}

/// The `tex.blob_track` at `path`.
fn tracker(e: &Engine, path: &NodePath) -> CmdResult<NodeId> {
    let net = e.session().doc().snapshot();
    let id = require(&net, path)?;
    let kind = net.node(id).map(|n| n.kind.clone()).unwrap_or_default();
    if kind != BLOB_TRACK {
        return Err(CommandError(format!("{path} is a {kind}, not a {BLOB_TRACK}")));
    }
    Ok(id)
}

fn capture_command(e: &Engine, p: &Json) -> CmdResult<Json> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct A {
        path: NodePath,
        #[serde(default)]
        wait: bool,
    }
    let a: A = args(p)?;
    let before = capture(e, &a.path)?;
    if !a.wait {
        return Ok(json!({"path": a.path.to_string(), "started": true}));
    }
    let id = tracker(e, &a.path)?;
    let net = e.session().doc().snapshot();
    // A bound `wait` may be longer than the one written down; the slack covers the usual case.
    let own = net
        .node(id)
        .zip(e.types().desc(BLOB_TRACK))
        .and_then(|(n, d)| n.param(d, "wait").and_then(Value::as_f64))
        .unwrap_or(0.0);
    let deadline = Instant::now() + Duration::from_secs_f64(own.clamp(0.0, 60.0)) + CAPTURE_TIMEOUT;
    let trackers =
        e.on_cook(|st| st.cooker.resource::<BlobTracks>().cloned())?.ok_or_else(|| not_cooked(&a.path))?;
    loop {
        match trackers.captured(id, before) {
            Some(Ok(blobs)) => return Ok(json!({"path": a.path.to_string(), "blobs": blobs})),
            Some(Err(why)) => return Err(CommandError(format!("{}: {why}", a.path))),
            None if Instant::now() > deadline => {
                return Err(CommandError(format!(
                    "{}: the capture is not done in time (is the node still shown, is the show paused?)",
                    a.path
                )));
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// `blob_track.capture`: the `tex.blob_track` at `path` starts a capture. Returns how many it had
/// finished before.
pub fn capture(e: &Engine, path: &NodePath) -> CmdResult<u64> {
    let id = tracker(e, path)?;
    let net = e.session().doc().snapshot();
    let capturing = net
        .node(id)
        .zip(e.types().desc(BLOB_TRACK))
        .and_then(|(n, d)| n.param(d, "mode").and_then(Value::as_str))
        .is_some_and(|m| m == "capture");
    if !capturing {
        return Err(CommandError(format!("{path} looks at every picture; set its `mode` to capture")));
    }
    e.on_cook(move |st| st.cooker.resource::<BlobTracks>().and_then(|t| t.capture(id)))?
        .ok_or_else(|| not_cooked(path))
}
