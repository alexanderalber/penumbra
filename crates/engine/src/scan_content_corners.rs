//! `scan.content_corners`: where the camera sees the four corners of the content.
//!
//! Several projectors may share one content picture, each through a `tex.mapper` of its own. A
//! scan says for every projector pixel where the camera sees it, and the mapper which place of
//! the content that pixel shows. Both together give pairs of a place in the content and a place
//! in the camera's picture, over all projectors; on a flat surface one homography fits them, and
//! it takes the content's corners to the camera. The median error tells whether the surface is
//! flat and whether the projectors agree.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use penumbra_calib::Homography;
use penumbra_calib::objects::Map;
use penumbra_core::{Name, NodePath, ParamPath, Value};
use penumbra_graph::{Network, Op};
use penumbra_ops::mapping::Mapping;
use penumbra_ops::out::Fit;
use penumbra_ops::tex::mapper::{CORNERS, MAPPER, Mappers, setup};
use penumbra_project::Actor;
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::command::{CommandError, FnCommand, Registry, args};
use crate::commands::{outcome, require};
use crate::engine::Engine;
use crate::scan::{CAMERA_MAP, PROJECTOR_MAP, read_map};
use crate::scan_align::{UNIT, check_lists, check_mappers, percentile, round};

type CmdResult<T> = std::result::Result<T, CommandError>;

/// Points of the content looked up per projector, across and down.
const GRID: usize = 64;
/// Fewest pairs of all projectors together.
const MIN_PAIRS: usize = 50;
/// Pairs within this many camera pixels always count as fitting.
const FLOOR_PX: f64 = 1.5;
/// A median error above this many camera pixels gets a warning.
const ROUGH_PX: f64 = 3.0;

pub fn register(registry: &mut Registry, engine: &Arc<Engine>) {
    let e = Arc::clone(engine);
    registry.register(FnCommand::new(
        "scan.content_corners",
        "Where the camera sees the four corners of the content on a flat surface, from scans (folders \
         scan.capture or scan.decode wrote) and the tex.mapper of each projector. With `node` the corners go \
         into its params corner_tl, corner_tr, corner_br and corner_bl, as one undo step: a \
         camera_to_surface from the library then shows the surface in the content's coordinates. Reports \
         the corners as shares of the camera's picture and the fit's error in camera pixels; {scans: \
         [folder, ...], mappers? ([tex.mapper path, ...], one per scan; without them every projector shows \
         the whole content, corner to corner), node?}",
        move |p| {
            let a: CornersArgs = args(p)?;
            corners(&e, &a)
        },
    ));
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CornersArgs {
    pub scans: Vec<PathBuf>,
    pub mappers: Option<Vec<NodePath>>,
    pub node: Option<NodePath>,
}

/// Pairs of a place in the content and where the camera sees it, in camera pixels.
#[derive(Default)]
struct Pairs {
    content: Vec<[f64; 2]>,
    camera: Vec<[f64; 2]>,
}

impl Pairs {
    /// Adds those of a projector: `region` is the part of the content it shows, `project` where a
    /// place of that region lands in its picture (both 0 to 1), `map` its `proj_to_cam`. Returns how
    /// many of them the scan measured.
    fn add(
        &mut self,
        map: &Map,
        camera: [f64; 2],
        region: [f64; 4],
        project: impl Fn([f64; 2]) -> Option<[f64; 2]>,
    ) -> usize {
        let before = self.content.len();
        let (w, h) = (map.width as f64, map.height as f64);
        for j in 0..GRID {
            for i in 0..GRID {
                let uv = [(i as f64 + 0.5) / GRID as f64, (j as f64 + 0.5) / GRID as f64];
                let Some([px, py]) = project(uv) else { continue };
                if !((0.0..1.0).contains(&px) && (0.0..1.0).contains(&py)) {
                    continue;
                }
                let at = (py * h) as usize * map.width + (px * w) as usize;
                // Blue is 1 where the scan measured the pixel and 0.5 where it filled it in.
                let Some([u, v, measured, _]) = map.rgba.get(at).copied() else { continue };
                if measured < 0.9 || !(u >= 0.0 && v >= 0.0) {
                    continue;
                }
                self.content.push([region[0] + uv[0] * region[2], region[1] + uv[1] * region[3]]);
                self.camera.push([f64::from(u) * camera[0], f64::from(v) * camera[1]]);
            }
        }
        self.content.len() - before
    }

    /// The content's corners in camera pixels, and the errors of the pairs, sorted.
    fn corners(&self) -> Result<([[f64; 2]; 4], Vec<f64>), String> {
        if self.content.len() < MIN_PAIRS {
            return Err(format!(
                "only {} of the content's points were measured; does the mapped picture lie on what was scanned?",
                self.content.len()
            ));
        }
        let fit = Homography::fit_robust(&self.content, &self.camera, FLOOR_PX).map_err(|e| e.to_string())?;
        let mut corners = [[0.0; 2]; 4];
        for (c, unit) in corners.iter_mut().zip(UNIT) {
            *c = fit
                .homography
                .apply(unit)
                .ok_or("a corner of the content lies at infinity for the camera")?;
        }
        let mut errors = fit.errors;
        errors.sort_by(f64::total_cmp);
        Ok((corners, errors))
    }
}

/// What the mapper at `path` does: as it drew last, else as its params say. The params alone do
/// only with `fit` stretch, the others depend on the size of the picture that comes in.
fn mapping(e: &Engine, net: &Network, path: &NodePath, shown: Option<&Mappers>) -> CmdResult<Arc<Mapping>> {
    let id = require(net, path)?;
    if let Some(m) = shown.and_then(|m| m.mapping(id)) {
        return Ok(m);
    }
    let (Some(node), Some(desc)) = (net.node(id), e.types().desc(MAPPER)) else {
        return Err(format!("{path} is gone").into());
    };
    let setup = setup(|name| node.param(desc, name))?;
    if setup.fit != Fit::Stretch {
        return Err(format!("{path} has not cooked yet (is it shown or connected?)").into());
    }
    Ok(Arc::new(Mapping::new(&setup, (1920, 1080), (1920, 1080))?))
}

fn corners(e: &Engine, a: &CornersArgs) -> CmdResult<Json> {
    check_lists(&a.scans, a.mappers.as_deref())?;
    let session = e.session();
    let net = session.doc().snapshot();
    if let Some(mappers) = &a.mappers {
        check_mappers(&net, mappers)?;
    }
    if let Some(node) = &a.node {
        require(&net, node)?;
    }
    let shown = e.on_cook(|st| st.cooker.resource::<Mappers>().cloned())?;
    let mut pairs = Pairs::default();
    let mut camera = None;
    let mut report = Vec::new();
    for (k, scan) in a.scans.iter().enumerate() {
        let folder = session.dir().join(scan);
        let map = read_map(&folder.join(PROJECTOR_MAP))?;
        let seen = read_map(&folder.join(CAMERA_MAP))?;
        let size = [seen.width as f64, seen.height as f64];
        if camera.is_some_and(|c| c != size) {
            return Err(format!("{}: this scan's camera picture has another size", scan.display()).into());
        }
        camera = Some(size);
        let mapper = a.mappers.as_ref().and_then(|m| m.get(k));
        let measured = match mapper {
            Some(path) => {
                let mapping = mapping(e, &net, path, shown.as_ref())?;
                pairs.add(&map, size, mapping.region, |uv| mapping.project(uv))
            }
            None => pairs.add(&map, size, [0.0, 0.0, 1.0, 1.0], Some),
        };
        report.push(json!({
            "scan": scan.display().to_string(),
            "mapper": mapper.map(ToString::to_string),
            "points": measured,
        }));
    }
    let camera = camera.ok_or("no scans")?;
    let (px, errors) = pairs.corners()?;
    let shares = px.map(|[x, y]| [round(x / camera[0]), round(y / camera[1])]);
    let error = |q: f64| (percentile(&errors, q) * 100.0).round() / 100.0;
    let mut warnings = Vec::new();
    if error(0.5) > ROUGH_PX {
        warnings.push(format!(
            "the corners fit only roughly (median error {} camera px): the surface is not flat, or a mapper changed \
             since the scan. On a surface that is not flat draw the content in the camera's picture instead",
            error(0.5)
        ));
    }
    if shares.iter().flatten().any(|v| !(-0.001..=1.001).contains(v)) {
        warnings
            .push("the camera does not see the whole content: a corner lies outside its picture".to_string());
    }
    let history = match &a.node {
        Some(node) => {
            let ops = CORNERS
                .iter()
                .zip(shares)
                .map(|(name, c)| {
                    let param = ParamPath::new(node.clone(), Name::new(name)?)?;
                    Ok(Op::Set { param, value: Value::Vec2(c) })
                })
                .collect::<CmdResult<Vec<Op>>>()?;
            let out = session
                .edit(Actor::Claude, &ops, None, "scan.content_corners", Instant::now())
                .map_err(|e| e.0)?;
            Some(outcome(&out))
        }
        None => None,
    };
    let named = |values: [[f64; 2]; 4]| -> serde_json::Map<String, Json> {
        CORNERS.iter().zip(values).map(|(name, c)| (name.to_string(), json!(c))).collect()
    };
    Ok(json!({
        "message": format!(
            "the content's corners from {} point(s) of {} projector(s), median error {} camera px{}",
            errors.len(),
            a.scans.len(),
            error(0.5),
            a.node.as_ref().map(|n| format!(", written to {n}")).unwrap_or_default()
        ),
        "corners": named(shares),
        "corners_px": named(px.map(|p| p.map(|v| (v * 10.0).round() / 10.0))),
        "error_px": {"median": error(0.5), "p90": error(0.9)},
        "projectors": report,
        "history": history,
        "warnings": warnings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two projectors that show the left and the right part of the content through mappers, a camera
    /// that sees the wall from the side: the corners come out where they are.
    #[test]
    fn two_projectors_give_the_corners_of_the_shared_content() {
        let camera = [640.0, 480.0];
        let truth = [[100.0, 80.0], [560.0, 120.0], [540.0, 400.0], [80.0, 430.0]];
        let wall = Homography::square_to_quad(truth).unwrap();
        let mut pairs = Pairs::default();
        for region in [[0.0, 0.0, 0.55, 1.0], [0.45, 0.0, 0.55, 1.0]] {
            // Where the region's corners sit in the projector's picture.
            let pin = [[0.1, 0.05], [0.95, 0.0], [0.9, 0.9], [0.0, 0.97]];
            let pin = Homography::square_to_quad(pin).unwrap();
            let back = pin.inverse().unwrap();
            let (w, h) = (192usize, 108usize);
            let mut rgba = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    let p = [(x as f64 + 0.5) / w as f64, (y as f64 + 0.5) / h as f64];
                    let uv = back.apply(p).unwrap();
                    let c =
                        wall.apply([region[0] + uv[0] * region[2], region[1] + uv[1] * region[3]]).unwrap();
                    // Every ninth pixel only filled in, with a wrong place.
                    let filled = (x + y * w) % 9 == 0;
                    let (u, v) = if filled { (0.9, 0.9) } else { (c[0] / camera[0], c[1] / camera[1]) };
                    rgba.push([u as f32, v as f32, if filled { 0.5 } else { 1.0 }, 1.0]);
                }
            }
            let map = Map { width: w, height: h, rgba };
            assert!(pairs.add(&map, camera, region, |uv| pin.apply(uv)) > 2000);
        }
        let (corners, errors) = pairs.corners().unwrap();
        for (c, t) in corners.iter().zip(truth) {
            assert!((c[0] - t[0]).hypot(c[1] - t[1]) < 2.0, "{c:?} is not {t:?}");
        }
        assert!(percentile(&errors, 0.5) < 2.0);
        assert!(Pairs::default().corners().unwrap_err().contains("only 0"));
    }
}
