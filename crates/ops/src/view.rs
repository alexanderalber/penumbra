//! `view.camera`: one camera as data, wired into `tex.render`'s `camera` input (which needs
//! one) or a projector light, so a single node says where several others see from and a
//! calibrated projector is kept in one place.
//!
//! The camera is a pinhole as `calib` models projectors, built from the params (position,
//! target, field of view, roll, lens shift), or a calibrated `calib::Camera` as JSON (what
//! `calib.solve` returns); or orthographic, a parallel view whose `size` is how high it sees.
//! On the wire it does not know the picture's size yet; the render fits it to its own
//! ([`Viewpoint::view`]).

use penumbra_calib::{Camera, Intrinsics, Pose};
use penumbra_core::{Curve, Error, ParamSpec, Unit, Value};
use penumbra_gpu::geo::Mat4;
use penumbra_gpu::render::View;
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDef, NodeDesc, NodeTypes, Operator,
};
use penumbra_mesh::Bounds;

use crate::geo::{UP_AXIS, perspective};

pub const CAMERA: &str = "view.camera";

/// The camera's params, in panel order.
pub const CAMERA_PARAMS: [&str; 11] = [
    "position",
    "target",
    "projection",
    "fov",
    "size",
    "roll",
    "shift",
    "calibration",
    "points",
    "near",
    "far",
];

pub const PROJECTIONS: [&str; 2] = ["perspective", "orthographic"];

/// A camera on a `view` connection, for a picture of any size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewpoint {
    pub pose: Pose,
    pub lens: Lens,
    /// Nearest and farthest distance drawn.
    pub near: f64,
    pub far: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lens {
    /// Vertical field of view in degrees, lens shift in picture sizes (positive: the picture
    /// moves right and up); fits any picture.
    Fov { degrees: f64, shift: [f64; 2] },
    /// A calibrated lens in the pixels of the picture it was calibrated for; scaled to others.
    Calibrated(Intrinsics),
    /// Orthographic: parallel rays, `height` world units seen from the picture's bottom to its
    /// top, the width as the picture's aspect says; `shift` as [`Lens::Fov`]'s.
    Ortho { height: f64, shift: [f64; 2] },
    /// The picture is a flat screen in the world and fills it whatever the picture's size
    /// (`view.screen_mapper`). `sides`: the screen's left, right, top and bottom edge as slopes
    /// from the optical axis (x right, y down, at depth 1). `size`: its width and height in
    /// metres, which the picture's aspect should follow. `tolerance`: how far off, in metres, a
    /// measured corner may be.
    Screen { sides: [f64; 4], size: [f64; 2], tolerance: f64 },
}

/// Smallest height an orthographic camera sees.
pub const MIN_ORTHO_HEIGHT: f64 = 1e-4;

impl Viewpoint {
    /// The camera the params describe (see [`register`]).
    pub fn from_params(cx: &CookContext<'_>) -> Result<Self, CookError> {
        let (near, far) = (cx.float("near")?, cx.float("far")?);
        if !(near > 0.0 && far > near) {
            return Err(CookError::failed("`far` must be beyond `near`"));
        }
        let json = cx.text("calibration")?.trim();
        if !json.is_empty() {
            let c: Camera = serde_json::from_str(json)
                .map_err(|e| CookError::failed(format!("`calibration` is not a camera calibration: {e}")))?;
            if c.intrinsics.size.contains(&0) {
                return Err(CookError::failed("`calibration` has no picture size"));
            }
            return Ok(Self { pose: c.pose, lens: Lens::Calibrated(c.intrinsics), near, far });
        }
        let v = |name: &str| {
            cx.param(name)
                .and_then(|v| v.components())
                .ok_or_else(|| CookError::failed(format!("`{name}` must be numbers")))
        };
        let three = |name: &str| match v(name)? {
            &[x, y, z] => Ok([x, y, z]),
            _ => Err(CookError::failed(format!("`{name}` must be three numbers"))),
        };
        let shift = match v("shift")? {
            &[x, y] => [x, y],
            _ => [0.0; 2],
        };
        let (eye, target) = (three("position")?, three("target")?);
        // Straight up or down, the picture's top points to +y.
        let pose = Pose::look_at(eye, target, UP_AXIS)
            .or_else(|| Pose::look_at(eye, target, [0.0, 1.0, 0.0]))
            .ok_or_else(|| CookError::failed("`position` and `target` are the same point"))?
            .rolled(cx.float("roll")?);
        let lens = if cx.text("projection")? == "orthographic" {
            Lens::Ortho { height: cx.float("size")?.max(MIN_ORTHO_HEIGHT), shift }
        } else {
            Lens::Fov { degrees: cx.float("fov")?, shift }
        };
        Ok(Self { pose, lens, near, far })
    }

    /// The pinhole for a picture of `size`; what does not fit goes to `warn`. `None` for an
    /// orthographic camera, which is no pinhole.
    pub fn pinhole(&self, size: (u32, u32), warn: impl Fn(String)) -> Option<Camera> {
        let intrinsics = match self.lens {
            Lens::Fov { degrees, shift } => perspective(size, degrees, shift),
            Lens::Calibrated(mut c) => {
                // The calibration's pixels scaled to this picture's.
                let [w0, h0] = c.size.map(|v| f64::from(v.max(1)));
                let (sx, sy) = (f64::from(size.0) / w0, f64::from(size.1) / h0);
                if (sx / sy - 1.0).abs() > 0.01 {
                    warn(format!(
                        "the camera was calibrated for {}x{}, another aspect ratio than {}x{}",
                        c.size[0], c.size[1], size.0, size.1
                    ));
                }
                if c.distortion != [0.0; 2] {
                    warn("lens distortion is not rendered".into());
                }
                c.focal = [c.focal[0] * sx, c.focal[1] * sy];
                c.principal = [c.principal[0] * sx, c.principal[1] * sy];
                c.size = [size.0, size.1];
                c
            }
            Lens::Screen { sides: [left, right, top, bottom], size: [width, height], tolerance } => {
                let (w, h) = (f64::from(size.0), f64::from(size.1));
                // What a width and a height wrong by the tolerance make of the screen's aspect.
                let passes = tolerance / width + tolerance / height;
                if ((w / h) / (width / height) - 1.0).abs() > passes {
                    warn(format!(
                        "the picture of {}x{} has another aspect ratio than this screen of {width:.2} x \
                         {height:.2} m, which fits with {}x{}. The picture is right only if it still fills the \
                         screen from corner to corner, as when a converter squeezes it",
                        size.0,
                        size.1,
                        (h * width / height).round(),
                        size.1
                    ));
                }
                let focal = [w / (right - left), h / (bottom - top)];
                Intrinsics {
                    size: [size.0, size.1],
                    focal,
                    principal: [-left * focal[0], -top * focal[1]],
                    distortion: [0.0; 2],
                }
            }
            Lens::Ortho { .. } => return None,
        };
        Some(Camera { intrinsics, pose: self.pose })
    }

    /// World to clip space for a picture of `size` (as `calib::Camera::clip_from_world`: x right
    /// and y up in -1..1, depth 0 at `near` to 1 at `far`). `None` when it cannot be made.
    pub fn clip_from_world(&self, size: (u32, u32), warn: impl Fn(String)) -> Option<Mat4> {
        let Lens::Ortho { height, shift } = self.lens else {
            return self.pinhole(size, warn)?.clip_from_world(self.near, self.far);
        };
        let (near, far) = (self.near, self.far);
        if !(near > 0.0 && far > near && far.is_finite() && height > 0.0 && height.is_finite()) {
            return None;
        }
        let aspect = f64::from(size.0.max(1)) / f64::from(size.1.max(1));
        let (sx, sy) = (2.0 / (height * aspect), 2.0 / height);
        let [r0, r1, r2] = self.pose.rotation_matrix();
        let t = self.pose.translation;
        // Camera space x right, y down, z ahead; clip y up. The shift moves the picture as a
        // pinhole's lens shift does.
        let depth = 1.0 / (far - near);
        let m = [
            [r0[0] * sx, r0[1] * sx, r0[2] * sx, t[0] * sx - 2.0 * shift[0]],
            [-r1[0] * sy, -r1[1] * sy, -r1[2] * sy, -t[1] * sy - 2.0 * shift[1]],
            [r2[0] * depth, r2[1] * depth, r2[2] * depth, (t[2] - near) * depth],
            [0.0, 0.0, 0.0, 1.0],
        ];
        m.iter().flatten().all(|v| v.is_finite()).then_some(m)
    }

    /// The render view for a picture of `size`; `None` when the camera cannot be drawn.
    pub fn view(&self, size: (u32, u32), warn: impl Fn(String)) -> Option<View> {
        let clip = self.clip_from_world(size, warn)?;
        let [_, _, r2] = self.pose.rotation_matrix();
        Some(View {
            clip_from_world: clip,
            view_z: [r2[0], r2[1], r2[2], self.pose.translation[2]],
            eye: self.position(),
            parallel: self.is_parallel(),
            // Several screens show one scene, each with a picture plane of its own.
            sprites_to_eye: matches!(self.lens, Lens::Screen { .. }),
        })
    }

    /// An orthographic camera.
    pub fn is_parallel(&self) -> bool {
        matches!(self.lens, Lens::Ortho { .. })
    }

    /// Where the camera is; what the pose's rounding leaves of a zero is zero.
    pub fn position(&self) -> [f64; 3] {
        let p = Camera { intrinsics: perspective((1, 1), 40.0, [0.0; 2]), pose: self.pose }.position();
        let scale = p.iter().fold(1.0f64, |m, v| m.max(v.abs()));
        p.map(|v| if v.abs() < 1e-12 * scale { 0.0 } else { v })
    }

    /// The direction it looks in (unit length).
    pub fn forward(&self) -> [f64; 3] {
        self.pose.rotation_matrix()[2]
    }

    /// The vertical field of view in degrees (a calibrated lens's at its centre, a screen's from
    /// edge to edge); `None` for an orthographic camera.
    pub fn fov(&self) -> Option<f64> {
        match self.lens {
            Lens::Fov { degrees, .. } => Some(degrees),
            Lens::Calibrated(c) => {
                Some((2.0 * (0.5 * f64::from(c.size[1]) / c.focal[1].abs().max(1e-9)).atan()).to_degrees())
            }
            Lens::Screen { sides: [_, _, top, bottom], .. } => {
                Some((bottom.atan() - top.atan()).to_degrees())
            }
            Lens::Ortho { .. } => None,
        }
    }
}

/// Why param `name` of a `view.camera` does not count: the calibration replaces it, or the
/// projection leaves it unused. `None` while it counts.
fn inactive(node: &NodeDef, desc: &NodeDesc, name: &str) -> Option<&'static str> {
    let text = |n: &str| node.param(desc, n).and_then(Value::as_str).unwrap_or("").trim().to_string();
    if !text("calibration").is_empty()
        && ["position", "target", "projection", "fov", "size", "roll", "shift"].contains(&name)
    {
        return Some("The calibration replaces this while it is set");
    }
    match (text("projection").as_str(), name) {
        ("orthographic", "fov") => Some("Orthographic: `size` says how much the camera sees"),
        ("orthographic", _) => None,
        (_, "size") => Some("Perspective: `fov` says how much the camera sees"),
        _ => None,
    }
}

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let more = penumbra_core::MORE;
    let desc = NodeDesc::new(
        CAMERA,
        "Sets the viewpoint and lens for a 3D scene. Position the camera and aim it at a target. Connect it to tex.render or light.projector.",
    )
    .param(
        ParamSpec::vec3("position", [2.4, -3.2, 1.6]).range(-10.0, 10.0).doc("Where the camera is, in metres (z up)"),
    )
    .param(
        ParamSpec::vec3("target", [0.0; 3])
            .range(-10.0, 10.0)
            .doc("The point the camera looks at, in metres. The target stays in the picture's centre unless shift moves it"),
    )
    .param(
        ParamSpec::choice("projection", &PROJECTIONS)
            .doc("How the scene is flattened into the picture; a calibration is always perspective")
            .choice_doc("perspective", "rays from one point, farther things smaller (fov sets the angle)")
            .choice_doc("orthographic", "parallel rays, sizes kept at any distance (size sets the height seen)"),
    )
    .param(
        ParamSpec::float("fov", 40.0)
            .clamp(1.0, 170.0)
            .range(5.0, 120.0)
            .unit(Unit::Degrees)
            .doc("Vertical field of view (perspective): smaller zooms in, larger sees more"),
    )
    .param(
        ParamSpec::float("size", 2.0)
            .clamp(MIN_ORTHO_HEIGHT, 1e5)
            .range(0.1, 20.0)
            .curve(Curve::Log)
            .unit(Unit::Metres)
            .doc("How much the picture sees from bottom to top (orthographic); the width follows the picture's aspect"),
    )
    .param(
        ParamSpec::float("roll", 0.0)
            .clamp(-360.0, 360.0)
            .range(-180.0, 180.0)
            .unit(Unit::Degrees)
            .doc("Turn about the view axis; positive tilts the picture's top to the right"),
    )
    .param(
        ParamSpec::vec2("shift", [0.0; 2])
            .range(-1.0, 1.0)
            .group(more)
            .doc("Lens shift in picture sizes: [0, 0.5] moves the picture up by half its height"),
    )
    .param(ParamSpec::text("calibration", "").group(more).doc(
        "A camera calibration as JSON (the `camera` that calib.solve returns). When set, the calibration replaces position, target, projection, fov, size, roll and shift",
    ))
    .param(ParamSpec::text("points", "").group(more).doc(
        "The point pairs this camera is fitted to, as JSON. The calib.points commands edit it and calib.points.solve turns it into the calibration; the camera itself does not read it",
    ))
    .param(
        ParamSpec::float("near", 0.05)
            .clamp(1e-4, 1e4)
            .curve(Curve::Log)
            .group(more)
            .doc("Nearest distance drawn, in metres from the camera; anything closer is cut away (orthographic too: nothing behind the camera is drawn)"),
    )
    .param(
        ParamSpec::float("far", 100.0)
            .clamp(1e-3, 1e6)
            .curve(Curve::Log)
            .group(more)
            .doc("Farthest distance drawn, in metres from the camera; anything beyond is left out"),
    )
    .output("out", DataKind::View);
    types.register(FnNodeType::new(desc, || Box::new(CameraNode) as Box<dyn Operator>).inactive(inactive))?;
    types.register(FnNodeType::new(
        NodeDesc::new("view.null", "Passes the camera view through unchanged. Connect other nodes here so you can replace the camera with one wire.")
            .input("in", DataKind::View)
            .output("out", DataKind::View),
        || Box::new(crate::Null) as Box<dyn Operator>,
    ))?;
    Ok(())
}

struct CameraNode;

impl Operator for CameraNode {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        Ok(Cooked::Outputs(vec![Data::new(DataKind::View, Viewpoint::from_params(cx)?)]))
    }
}

/// A camera as one flies it: where it is, the point it looks at (which orbiting turns about),
/// its roll and field of view, or for an orthographic camera how high it sees. The viewer's own
/// camera, and what steering a camera node edits (`position`, `target`, `roll`, `fov`, `size`
/// are the camera params). Pure math, so the commands, the mouse and the SpaceMouse all move it
/// alike.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Orbit {
    pub eye: [f64; 3],
    pub target: [f64; 3],
    /// Degrees; positive tilts the picture's top to the right (as the `roll` param).
    pub roll: f64,
    /// Vertical field of view in degrees.
    pub fov: f64,
    /// Orthographic: the height it sees (world units) instead of the field of view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ortho: Option<f64>,
}

/// The field of view an orbit keeps for a camera without one (orthographic).
const DEFAULT_FOV: f64 = 40.0;

/// Highest and lowest elevation orbiting and looking reach: straight up or down the picture's
/// top would be undefined.
const MAX_ELEVATION: f64 = 89.0;
/// Nearest the eye comes to the target.
const MIN_DISTANCE: f64 = 1e-4;

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add_scaled(a: [f64; 3], b: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s]
}

fn length(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// Azimuth (degrees from +x towards +y), elevation (degrees above the xy plane) and length.
fn spherical(v: [f64; 3]) -> (f64, f64, f64) {
    let len = length(v);
    if len.is_nan() || len <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    (v[1].atan2(v[0]).to_degrees(), (v[2] / len).clamp(-1.0, 1.0).asin().to_degrees(), len)
}

fn from_spherical(az: f64, el: f64, len: f64) -> [f64; 3] {
    let (az, el) = (az.to_radians(), el.to_radians());
    [len * el.cos() * az.cos(), len * el.cos() * az.sin(), len * el.sin()]
}

impl Orbit {
    /// The pose, as `view.camera` makes it from the same numbers.
    pub fn pose(&self) -> Option<Pose> {
        Pose::look_at(self.eye, self.target, UP_AXIS)
            .or_else(|| Pose::look_at(self.eye, self.target, [0.0, 1.0, 0.0]))
            .map(|p| p.rolled(self.roll))
    }

    pub fn viewpoint(&self, near: f64, far: f64) -> Option<Viewpoint> {
        let lens = match self.ortho {
            Some(height) => Lens::Ortho { height, shift: [0.0; 2] },
            None => Lens::Fov { degrees: self.fov, shift: [0.0; 2] },
        };
        Some(Viewpoint { pose: self.pose()?, lens, near, far })
    }

    /// The orbit that sees as `v` does, looking at a point `focus` ahead: along the optical axis,
    /// or towards the middle of a screen, which may lie far beside the axis.
    pub fn from_viewpoint(v: &Viewpoint, focus: f64) -> Self {
        let eye = v.position();
        let [right, down, mut forward] = v.pose.rotation_matrix();
        if let Lens::Screen { sides: [x0, x1, y0, y1], .. } = v.lens {
            let to = add_scaled(add_scaled(forward, right, 0.5 * (x0 + x1)), down, 0.5 * (y0 + y1));
            forward = to.map(|c| c / length(to));
        }
        let target = add_scaled(eye, forward, focus.max(MIN_DISTANCE));
        let ortho = match v.lens {
            Lens::Ortho { height, .. } => Some(height),
            _ => None,
        };
        let level = Orbit { eye, target, roll: 0.0, fov: v.fov().unwrap_or(DEFAULT_FOV), ortho };
        // The roll is the turn from the level camera's down to this one's: an upright screen stays
        // upright, also seen from the side.
        let roll = match level.pose() {
            Some(p) => {
                let [x0, y0, _] = p.rotation_matrix();
                let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                (-dot(down, x0)).atan2(dot(down, y0)).to_degrees()
            }
            None => 0.0,
        };
        Orbit { roll, ..level }
    }

    pub fn distance(&self) -> f64 {
        length(sub(self.eye, self.target))
    }

    /// The camera's right, up and forward in the world (unit length).
    pub fn axes(&self) -> Option<([f64; 3], [f64; 3], [f64; 3])> {
        let [x, y, z] = self.pose()?.rotation_matrix();
        Some((x, [-y[0], -y[1], -y[2]], z))
    }

    /// Turns the eye about the target: `yaw` about the world's up (positive: counter-clockwise
    /// seen from above), `pitch` up and down (positive: the eye rises), in degrees.
    pub fn orbit(&mut self, yaw: f64, pitch: f64) {
        let (az, el, len) = spherical(sub(self.eye, self.target));
        let el = (el + pitch).clamp(-MAX_ELEVATION, MAX_ELEVATION);
        self.eye = add_scaled(self.target, from_spherical(az + yaw, el, len.max(MIN_DISTANCE)), 1.0);
    }

    /// Turns the view about the eye (flying): `yaw` positive turns right, `pitch` positive
    /// looks up, in degrees.
    pub fn look(&mut self, yaw: f64, pitch: f64) {
        let (az, el, len) = spherical(sub(self.target, self.eye));
        let el = (el + pitch).clamp(-MAX_ELEVATION, MAX_ELEVATION);
        self.target = add_scaled(self.eye, from_spherical(az - yaw, el, len.max(MIN_DISTANCE)), 1.0);
    }

    /// Moves eye and target together in the camera's frame, in world units.
    pub fn travel(&mut self, right: f64, up: f64, forward: f64) {
        let Some((r, u, f)) = self.axes() else { return };
        for (axis, amount) in [(r, right), (u, up), (f, forward)] {
            self.eye = add_scaled(self.eye, axis, amount);
            self.target = add_scaled(self.target, axis, amount);
        }
    }

    /// [`Orbit::travel`] sideways in picture heights at the target's distance: (1, 0) moves the
    /// camera right by as much as the picture shows from top to bottom there (an orthographic
    /// camera's height at any distance).
    pub fn pan(&mut self, right: f64, up: f64) {
        let height = match self.ortho {
            Some(h) => h,
            None => 2.0 * self.distance() * (0.5 * self.fov.to_radians()).tan(),
        };
        self.travel(right * height, up * height, 0.0);
    }

    /// Moves the eye towards the target (`factor` < 1) or away from it; an orthographic camera,
    /// where distance changes nothing in the picture, sees `factor` times as high instead.
    pub fn dolly(&mut self, factor: f64) {
        if !(factor.is_finite() && factor > 0.0) {
            return;
        }
        if let Some(h) = self.ortho {
            self.ortho = Some((h * factor).max(MIN_ORTHO_HEIGHT));
            return;
        }
        let offset = sub(self.eye, self.target);
        let len = length(offset);
        if len.is_nan() || len <= 0.0 {
            return;
        }
        let new = (len * factor).max(MIN_DISTANCE);
        self.eye = add_scaled(self.target, offset, new / len);
    }

    /// All numbers finite and the eye apart from the target.
    pub fn is_valid(&self) -> bool {
        self.eye.iter().chain(&self.target).chain([&self.roll, &self.fov]).all(|v| v.is_finite())
            && self.distance() > 0.0
            && self.ortho.is_none_or(|h| h.is_finite() && h > 0.0)
    }
}

/// Where a camera goes to see all of a bounding box: [`frame_bounds`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framing {
    pub eye: [f64; 3],
    /// The centre of the box.
    pub target: [f64; 3],
    /// How high an orthographic camera sees; `None` for a perspective one.
    pub height: Option<f64>,
}

/// A camera at `position` looking at `target` moved to see all of `bounds` in a picture of
/// `aspect` (width over height): it looks at the box's centre from the direction it looked from
/// (from the front, right and above if `position` and `target` coincide). A perspective camera
/// of vertical field of view `fov_degrees` moves so the bounding sphere fills the narrower side;
/// an orthographic one (`ortho`) sees the sphere across the narrower side and stays as far as it
/// was, at least clear of the sphere.
pub fn frame_bounds(
    bounds: &Bounds,
    position: [f64; 3],
    target: [f64; 3],
    fov_degrees: f64,
    aspect: f64,
    ortho: bool,
) -> Framing {
    let fov = fov_degrees.to_radians();
    let center = bounds.center().map(f64::from);
    let s = bounds.size().map(f64::from);
    let radius = (0.5 * (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt()).max(1e-3);
    let mut dir = [position[0] - target[0], position[1] - target[1], position[2] - target[2]];
    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    dir = if len > 1e-9 { dir.map(|c| c / len) } else { crate::geo::FRONT_RIGHT_ABOVE };
    let (distance, height) = if ortho {
        (len.max(radius * 2.0), 2.0 * radius * 1.02 / aspect.min(1.0))
    } else {
        let half = (0.5 * fov).tan().min((0.5 * fov).tan() * aspect).atan();
        (radius / half.sin().max(1e-3) * 1.02, 0.0)
    };
    let eye = [0, 1, 2]
        .map(|k| center.get(k).copied().unwrap_or(0.0) + dir.get(k).copied().unwrap_or(0.0) * distance);
    Framing { eye, target: center, height: ortho.then_some(height) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < 1e-9)
    }

    #[test]
    fn an_orbit_round_trips_through_a_viewpoint() {
        let o = Orbit { eye: [2.0, -3.0, 1.5], target: [0.2, 0.1, 0.4], roll: 17.0, fov: 40.0, ortho: None };
        let v = o.viewpoint(0.1, 100.0).unwrap();
        let back = Orbit::from_viewpoint(&v, o.distance());
        assert!(close(back.eye, o.eye) && close(back.target, o.target), "{back:?}");
        assert!((back.roll - o.roll).abs() < 1e-9 && (back.fov - o.fov).abs() < 1e-9);
    }

    #[test]
    fn the_free_view_of_a_screen_starts_at_the_middle_of_the_screen() {
        // A screen far to the right of the viewer and above.
        let eye = [0.0, -2.0, 1.0];
        let lens = Lens::Screen { sides: [1.0, 1.5, -0.8, -0.4], size: [1.0, 0.8], tolerance: 0.01 };
        let pose = Pose::look_at(eye, [0.0, 0.0, 1.0], UP_AXIS).unwrap();
        let v = Viewpoint { pose, lens, near: 0.1, far: 100.0 };
        let o = Orbit::from_viewpoint(&v, 3.0);
        assert!(close(o.eye, eye) && (o.distance() - 3.0).abs() < 1e-9, "{o:?}");
        let to = sub(o.target, o.eye);
        // The middle of the screen, 1 m ahead: 1.25 to the right and 0.6 up.
        assert!((to[0] / to[1] - 1.25).abs() < 1e-9 && (to[2] / to[1] - 0.6).abs() < 1e-9, "{to:?}");
        assert!(o.roll.abs() < 1e-9, "an upright screen stays upright: {o:?}");
    }

    #[test]
    fn orbiting_keeps_the_target_and_distance() {
        let mut o = Orbit { eye: [0.0, -4.0, 0.0], target: [0.0; 3], roll: 0.0, fov: 40.0, ortho: None };
        o.orbit(90.0, 0.0);
        // Counter-clockwise from above: from -y to +x.
        assert!(close(o.eye, [4.0, 0.0, 0.0]), "{:?}", o.eye);
        o.orbit(0.0, 200.0);
        assert!((o.distance() - 4.0).abs() < 1e-9);
        assert!(o.eye[2] < 4.0 && o.eye[2] > 3.99, "stops short of the pole: {:?}", o.eye);
        assert!(o.pose().is_some());
    }

    #[test]
    fn looking_travelling_panning_and_dollying() {
        let mut o = Orbit { eye: [0.0, -4.0, 0.0], target: [0.0; 3], roll: 0.0, fov: 90.0, ortho: None };
        let (right, up, forward) = o.axes().unwrap();
        assert!(
            close(right, [1.0, 0.0, 0.0]) && close(up, [0.0, 0.0, 1.0]) && close(forward, [0.0, 1.0, 0.0])
        );
        o.look(90.0, 0.0);
        // Turning right from looking along +y looks along +x.
        assert!(close(o.target, [4.0, -4.0, 0.0]), "{:?}", o.target);
        let mut o = Orbit { eye: [0.0, -4.0, 0.0], target: [0.0; 3], roll: 0.0, fov: 90.0, ortho: None };
        o.travel(1.0, 2.0, 3.0);
        assert!(close(o.eye, [1.0, -1.0, 2.0]) && close(o.target, [1.0, 3.0, 2.0]));
        let mut o = Orbit { eye: [0.0, -4.0, 0.0], target: [0.0; 3], roll: 0.0, fov: 90.0, ortho: None };
        // 90 degrees at distance 4 shows 8 from top to bottom.
        o.pan(0.5, 0.0);
        assert!(close(o.eye, [4.0, -4.0, 0.0]));
        o.dolly(0.25);
        assert!((o.distance() - 1.0).abs() < 1e-9 && close(o.target, [4.0, 0.0, 0.0]));
        o.dolly(f64::NAN);
        assert!((o.distance() - 1.0).abs() < 1e-9);
        // Rolled, right turns towards down.
        let rolled = Orbit { roll: 90.0, ..o };
        let (right, _, _) = rolled.axes().unwrap();
        assert!(close(right, [0.0, 0.0, -1.0]), "{right:?}");
    }

    #[test]
    fn an_orthographic_view_is_parallel_and_pans_and_dollies_by_its_size() {
        let o = Orbit { eye: [0.0, -4.0, 0.0], target: [0.0; 3], roll: 0.0, fov: 40.0, ortho: Some(2.0) };
        let v = o.viewpoint(0.1, 100.0).unwrap();
        let view = v.view((200, 100), |_| {}).unwrap();
        assert!(view.parallel && view.clip_from_world[3] == [0.0, 0.0, 0.0, 1.0]);
        let clip = |p: [f64; 3]| -> [f64; 4] {
            std::array::from_fn(|r| {
                let m = view.clip_from_world[r];
                m[0] * p[0] + m[1] * p[1] + m[2] * p[2] + m[3]
            })
        };
        // 2 high, 4 wide: (1, y, 0.5) is at the right half's middle and the top, at any depth.
        for y in [0.0, 5.0, 50.0] {
            let c = clip([1.0, y, 1.0]);
            assert!((c[0] - 0.5).abs() < 1e-9 && (c[1] - 1.0).abs() < 1e-9 && c[3] == 1.0, "{c:?}");
        }
        // Depth 0 at near, 1 at far.
        assert!(clip([0.0, -3.9, 0.0])[2].abs() < 1e-9 && (clip([0.0, 96.0, 0.0])[2] - 1.0).abs() < 1e-9);
        // The shift moves the picture as a pinhole's does.
        let shifted = Viewpoint { lens: Lens::Ortho { height: 2.0, shift: [0.0, 0.5] }, ..v };
        let m = shifted.clip_from_world((200, 100), |_| {}).unwrap();
        assert!((m[1][3] + 1.0).abs() < 1e-9, "{m:?}");
        // Back to an orbit, then pan by picture heights and dolly by size.
        let mut back = Orbit::from_viewpoint(&v, 4.0);
        assert_eq!(back.ortho, Some(2.0));
        back.pan(0.5, 0.0);
        assert!(close(back.eye, [1.0, -4.0, 0.0]), "{:?}", back.eye);
        back.dolly(0.5);
        assert_eq!(back.ortho, Some(1.0));
        assert!((back.distance() - 4.0).abs() < 1e-9);
        assert!(!Orbit { ortho: Some(f64::NAN), ..back }.is_valid());
    }

    #[test]
    fn framing_sees_the_whole_box_from_where_the_camera_looked() {
        let b = Bounds { min: [-1.0, -1.0, -1.0], max: [1.0, 1.0, 3.0] };
        // From straight in front, perspective, a square picture.
        let f = frame_bounds(&b, [0.0, -5.0, 1.0], [0.0, 0.0, 1.0], 60.0, 1.0, false);
        assert_eq!(f.target, [0.0, 0.0, 1.0]);
        assert_eq!(f.height, None);
        let radius = 0.5 * 24f64.sqrt();
        let distance = radius / 30f64.to_radians().sin() * 1.02;
        assert!(close(f.eye, [0.0, -distance, 1.0]), "{f:?}");
        // A wide picture: the height is the narrower side, so as far.
        assert_eq!(frame_bounds(&b, [0.0, -5.0, 1.0], [0.0, 0.0, 1.0], 60.0, 2.0, false), f);
        // Orthographic: as far as it was, seeing the sphere across the narrower side.
        let o = frame_bounds(&b, [0.0, -50.0, 1.0], [0.0, 0.0, 1.0], 60.0, 0.5, true);
        assert!(close(o.eye, [0.0, -50.0, 1.0]), "{o:?}");
        assert!((o.height.unwrap() - 2.0 * radius * 1.02 / 0.5).abs() < 1e-9);
        // No direction: from the front, right and above.
        let d = frame_bounds(&b, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], 60.0, 1.0, false);
        assert!(d.eye[1] < 0.0 && d.eye[0] > 0.0 && d.eye[2] > 1.0, "{d:?}");
    }
}
