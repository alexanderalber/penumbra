//! `view.screen_mapper`: the camera of a screen that is a window into a 3D scene. Screens stand
//! in a room at any angle; each shows its part of one scene, right as seen from one viewer's
//! position (TouchDesigner's quadReproject).
//!
//! The viewer's eye is the pinhole and the screen its picture plane: the optical axis is at a
//! right angle to the screen, and the picture's edges are the screen's ([`Lens::Screen`], an
//! off-axis projection). So a point of the scene lands where the line from it to the eye crosses
//! the screen, whatever the screen's place and turn, and lines go on from one screen to the next.
//!
//! The screen comes as its four corners, which a tape measure gives whatever the turn. Measured
//! corners are never quite a rectangle; the nearest one is taken ([`Screen::fit`]), and a node
//! whose corners are further off than a tape's error says by how much.
//!
//! A tracked viewer walks anywhere, also past a screen and behind it. The picture then is the one
//! for the place nearest to them that still lies before the screen ([`Screen::held`]), so it goes
//! on without a jump in either direction.

use std::sync::Arc;

use penumbra_calib::Pose;
use penumbra_core::{Curve, Error, ParamSpec};
use penumbra_gpu::geo::{Geo, Model};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDef, NodeDesc, NodeTypes, Operator,
};
use penumbra_mesh::prim;

use crate::view::{Lens, Viewpoint};

pub const SCREEN_MAPPER: &str = "view.screen_mapper";

/// The corner params, in the order of [`Screen::fit`]'s corners.
pub const CORNERS: [&str; 4] = ["top_left", "top_right", "bottom_right", "bottom_left"];
/// The index of the `screen` output.
const SCREEN: usize = 1;
/// Largest distance of a measured corner from the fitted rectangle that passes without a word: this
/// many diagonals of the screen, and at least as many metres as a tape is wrong on any screen.
const TOLERANCE: f64 = 0.01;
const TAPE_ERROR: f64 = 0.01;
/// From this distance on, in diagonals of the fitted rectangle, the corners are a mistake.
const MISTAKE: f64 = 0.2;
/// A side shorter than this, in diagonals of the screen, is no side: the corners lie on a line.
const MIN_SIDE: f64 = 1e-3;
/// Nearest the picture's eye comes to the screen's plane, in diagonals of the screen: 5 cm for a 20
/// inch set, 30 cm for a projection 3 m across. From there the corners lie 79 degrees off the middle,
/// whatever the screen's size. Closer, the picture changes faster and faster and shows ever less
/// that anybody can make out, until it has no meaning in the plane itself.
const MIN_DISTANCE: f64 = 0.1;
/// Where the cut at the glass lies, in distances of the screen: a little before it, so rounding
/// makes no holes in what lies on the glass.
const CUT: f64 = 1.0 - 1e-4;
/// Largest coordinate taken, in metres: beyond it the picture's own numbers get too coarse.
const MAX_COORDINATE: f64 = 1e6;

type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn along(a: V3, b: V3, s: f64) -> V3 {
    [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn length(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// A length for a message: metres from one metre on, else centimetres.
fn measure(metres: f64) -> String {
    if metres >= 1.0 { format!("{metres:.2} m") } else { format!("{:.1} cm", metres * 100.0) }
}

/// A flat rectangle in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub center: V3,
    /// Unit length, towards the picture's right edge.
    pub right: V3,
    /// Unit length, towards the picture's top edge.
    pub up: V3,
    pub width: f64,
    pub height: f64,
}

impl Screen {
    /// The rectangle nearest to four measured corners (top left, top right, bottom right, bottom
    /// left): the one with the least sum of squared distances to them. `None` when they span no
    /// area.
    pub fn fit(corners: [V3; 4]) -> Option<Self> {
        // A quarter of the corners' sum, each with its sign.
        let quarter = |signs: [f64; 4]| {
            corners.iter().zip(signs).fold([0.0; 3], |sum, (c, sign)| along(sum, *c, 0.25 * sign))
        };
        let center = quarter([1.0, 1.0, 1.0, 1.0]);
        // Half the width and half the height, as the corners have them: not quite at a right angle.
        let a = quarter([-1.0, 1.0, 1.0, -1.0]);
        let b = quarter([1.0, 1.0, -1.0, -1.0]);
        let (la, lb) = (length(a), length(b));
        let diagonal = 2.0 * la.hypot(lb);
        // Written so that NaN counts as no side.
        let side = |l: f64| l > 0.0 && 2.0 * l > MIN_SIDE * diagonal;
        if !(side(la) && side(lb) && diagonal.is_finite()) {
            return None;
        }
        // In the plane of `a` and `b`, with `x` along `a`: the right angle that maximises
        // (a . right)^2 + (b . up)^2, which leaves the least for the distances.
        let x = a.map(|c| c / la);
        let b_x = dot(b, x);
        let rest = along(b, x, -b_x);
        let b_y = length(rest);
        if 2.0 * b_y <= MIN_SIDE * diagonal {
            return None;
        }
        let y = rest.map(|c| c / b_y);
        let turn = 0.5 * (-2.0 * b_x * b_y).atan2(la * la - b_x * b_x + b_y * b_y);
        let (s, c) = turn.sin_cos();
        let right = along(x.map(|v| c * v), y, s);
        let up = along(y.map(|v| c * v), x, -s);
        let (width, height) = (2.0 * dot(a, right), 2.0 * dot(b, up));
        let ok = width > MIN_SIDE * diagonal && height > MIN_SIDE * diagonal;
        ok.then_some(Self { center, right, up, width, height })
    }

    /// Its corners, in the order of [`CORNERS`].
    pub fn corners(&self) -> [V3; 4] {
        [(-0.5, 0.5), (0.5, 0.5), (0.5, -0.5), (-0.5, -0.5)]
            .map(|(x, y)| along(along(self.center, self.right, x * self.width), self.up, y * self.height))
    }

    pub fn diagonal(&self) -> f64 {
        self.width.hypot(self.height)
    }

    /// Largest distance of one of `corners` from its corner here.
    pub fn error(&self, corners: [V3; 4]) -> f64 {
        self.corners().iter().zip(corners).map(|(a, b)| length(sub(*a, b))).fold(0.0, f64::max)
    }

    /// Whether `corners`, which this was fitted to, are no measurement of a rectangle: one is
    /// mistyped, or two neighbours are swapped. Swapped ones leave a strip as thin as the tape's
    /// error, far thinner than they are away from it.
    pub fn is_far_from(&self, corners: [V3; 4]) -> bool {
        let off = self.error(corners);
        off > MISTAKE * self.diagonal() || off > self.width.min(self.height)
    }

    /// Largest distance of a measured corner from its corner here that passes without a word.
    pub fn tolerance(&self) -> f64 {
        (TOLERANCE * self.diagonal()).max(TAPE_ERROR)
    }

    /// Unit length, out of the picture towards who looks at it.
    pub fn front(&self) -> V3 {
        cross(self.right, self.up)
    }

    /// How far `viewer` stands before the screen's plane; negative behind it.
    pub fn distance(&self, viewer: V3) -> f64 {
        dot(sub(viewer, self.center), self.front())
    }

    /// `viewer`, or the place beside them that is [`MIN_DISTANCE`] before the screen's plane when
    /// they are closer or behind it; and how far before it that is.
    pub fn held(&self, viewer: V3) -> (V3, f64) {
        let (d, least) = (self.distance(viewer), MIN_DISTANCE * self.diagonal());
        if d >= least { (viewer, d) } else { (along(viewer, self.front(), least - d), least) }
    }

    /// The camera at `viewer` whose picture is this screen, drawing depths from `near` to `far`
    /// (at a right angle to the screen). `None` when `viewer` is not before the screen.
    pub fn viewpoint(&self, viewer: V3, near: f64, far: f64) -> Option<Viewpoint> {
        let d = self.distance(viewer);
        // Written so that NaN counts as not before it.
        let before = d > 0.0;
        if !before {
            return None;
        }
        let pose = Pose::look_at(viewer, along(viewer, self.front(), -1.0), self.up)?;
        let to = sub(self.center, viewer);
        // The screen's edges as slopes from the optical axis, x right and y down.
        let (x, y) = (dot(to, self.right), -dot(to, self.up));
        let (w, h) = (0.5 * self.width, 0.5 * self.height);
        let lens = Lens::Screen {
            sides: [(x - w) / d, (x + w) / d, (y - h) / d, (y + h) / d],
            size: [self.width, self.height],
            tolerance: self.tolerance(),
        };
        Some(Viewpoint { pose, lens, near, far })
    }

    /// Model to world for an upright rectangle facing -y ([`prim::grid`]), as wide and high as
    /// this.
    fn world(&self) -> penumbra_gpu::geo::Mat4 {
        let (r, f, u, c) = (self.right, self.front().map(|v| -v), self.up, self.center);
        [[r[0], f[0], u[0], c[0]], [r[1], f[1], u[1], c[1]], [r[2], f[2], u[2], c[2]], [0.0, 0.0, 0.0, 1.0]]
    }
}

/// Why `near` does not count.
fn inactive(node: &NodeDef, desc: &NodeDesc, name: &str) -> Option<&'static str> {
    let cut = node.param(desc, "in_front").and_then(penumbra_core::Value::as_str) == Some("cut");
    (cut && name == "near").then_some("With `in_front` on cut the picture starts at the screen")
}

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let more = penumbra_core::MORE;
    let mut desc = NodeDesc::new(
        SCREEN_MAPPER,
        "Turns a screen in the room into a window onto a 3D scene, seen from one viewer's position. Use one node and one tex.render per screen. Lines of the scene then continue from screen to screen, at any distance and angle.",
    )
    .param(ParamSpec::vec3("viewer", [0.0, -3.0, 0.0]).range(-10.0, 10.0).doc(
        "Where the viewer's eyes are, in metres (z up). The pictures are right from this place. Bind it to a tracker to follow a person. When they pass a screen or go behind it, its picture stays as seen from just in front of it",
    ));
    // 16:9, 1.6 m wide, at the origin, where new geometry appears.
    for (name, at, doc) in [
        (
            CORNERS[0],
            [-0.8, 0.0, 0.45],
            "Where the top left corner of the screen's picture is in the room, in metres, from the same origin as `viewer`. Measure the lit area without the frame. On a screen that lies on its side, take the corner where the picture's top left is",
        ),
        (CORNERS[1], [0.8, 0.0, 0.45], "The top right corner of the screen's picture, in metres"),
        (CORNERS[2], [0.8, 0.0, -0.45], "The bottom right corner of the screen's picture, in metres"),
        (CORNERS[3], [-0.8, 0.0, -0.45], "The bottom left corner of the screen's picture, in metres"),
    ] {
        desc = desc.param(ParamSpec::vec3(name, at).range(-10.0, 10.0).doc(doc));
    }
    let desc = desc
        .param(
            ParamSpec::choice("in_front", &["show", "cut"])
                .doc("What happens to parts of the scene between the viewer and the screen")
                .choice_doc("show", "they are drawn, and continue on the screens around")
                .choice_doc("cut", "they are left out: the scene begins behind the glass"),
        )
        .param(ParamSpec::float("near", 0.05).clamp(1e-4, 1e4).curve(Curve::Log).group(more).doc(
            "Nearest distance drawn, in metres from the viewer, measured at a right angle to the screen",
        ))
        .param(ParamSpec::float("far", 100.0).clamp(1e-3, 1e6).curve(Curve::Log).group(more).doc(
            "Farthest distance drawn, in metres from the viewer, measured at a right angle to the screen",
        ))
        .output("out", DataKind::View)
        .describe_output("out", "The camera for `camera` of tex.render. Its picture fills the screen from corner to corner. Give tex.render the screen's aspect ratio")
        .output("screen", DataKind::Geo)
        .describe_output(
            "screen",
            "The screen as a rectangle in the room, with the picture upright on it. Collect the screens of a room with geo.merge to check the measurements, or give each one its picture to try the installation out",
        )
        .lazy_output("screen");
    types.register(
        FnNodeType::new(desc, || Box::new(ScreenMapper::default()) as Box<dyn Operator>).inactive(inactive),
    )
}

#[derive(Default)]
struct ScreenMapper {
    /// The rectangle made last, for its size, so a moving screen does not upload one a frame.
    model: Option<([f32; 2], Arc<Model>)>,
    /// The camera made last. It stays while none can be made.
    view: Option<Data>,
}

impl ScreenMapper {
    fn geo(&mut self, cx: &CookContext<'_>, screen: &Screen) -> Result<Geo, CookError> {
        let size = [screen.width as f32, screen.height as f32];
        let model = match &self.model {
            Some((s, model)) if *s == size => model.clone(),
            _ => {
                let (model, _) = Model::upload(crate::gpu(cx)?, prim::grid(size, 1)?, "screen")?;
                let model = Arc::new(model);
                self.model = Some((size, model.clone()));
                model
            }
        };
        let mut geo = Geo::single(model);
        for item in &mut geo.items {
            item.world = screen.world();
        }
        Ok(geo)
    }
}

fn point(cx: &CookContext<'_>, name: &str) -> Result<V3, String> {
    match cx.param(name).and_then(|v| v.components()) {
        Some(&[x, y, z]) if [x, y, z].iter().all(|c| c.abs() <= MAX_COORDINATE) => Ok([x, y, z]),
        _ => Err(format!("`{name}` must be three distances in metres")),
    }
}

/// The camera of `screen` as the other params say, or why there is none.
fn view(cx: &CookContext<'_>, screen: &Screen) -> Result<Viewpoint, String> {
    let viewer = point(cx, "viewer")?;
    let (eye, distance) = screen.held(viewer);
    let meant = screen.distance(viewer);
    if meant < -distance {
        cx.warn(format!(
            "the viewer is {} behind the screen. The picture is made as seen from {} in front of it. If the \
             viewer does stand in front, the corners go round the wrong way: swap left and right",
            measure(-meant),
            measure(distance)
        ));
    } else if meant < distance {
        cx.warn(format!(
            "the viewer is very close to the plane of the screen. The picture is made as seen from {} in front \
             of it",
            measure(distance)
        ));
    }
    let number = |name: &str| cx.float(name).map_err(|_| format!("`{name}` must be a distance in metres"));
    let far = number("far")?;
    let cut = cx.param("in_front").and_then(penumbra_core::Value::as_str) == Some("cut");
    let near = if cut { distance * CUT } else { number("near")? };
    let short = || format!("the screen is {} away and `far` ends before it. Raise `far`", measure(distance));
    if cut && far <= distance {
        return Err(short());
    }
    if far <= near {
        return Err("`far` must be beyond `near`".into());
    }
    if far <= distance {
        cx.warn(short());
    } else if near > distance {
        cx.warn(format!(
            "the screen is only {} away, closer than `near`: the scene just behind the screen is missing. \
             Lower `near`",
            measure(distance)
        ));
    }
    screen.viewpoint(eye, near, far).ok_or_else(|| "no picture can be made for this viewer and screen".into())
}

impl Operator for ScreenMapper {
    fn gpu_bytes(&self) -> u64 {
        self.model.as_ref().map_or(0, |(_, m)| m.bytes())
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let mut corners = [[0.0; 3]; 4];
        for (corner, name) in corners.iter_mut().zip(CORNERS) {
            *corner = point(cx, name).map_err(CookError::failed)?;
        }
        let screen = Screen::fit(corners).ok_or_else(|| {
            CookError::failed(
                "the four corners span no area: two are the same point, all lie on a line, or two are swapped. \
                 Go around the screen: top left, top right, bottom right, bottom left",
            )
        })?;
        let off = screen.error(corners);
        if screen.is_far_from(corners) {
            return Err(CookError::failed(format!(
                "the four corners are no rectangle: they are up to {} away from the nearest one. One is wrong, or \
                 two are swapped. Go around the screen: top left, top right, bottom right, bottom left",
                measure(off)
            )));
        }
        if off > screen.tolerance() {
            cx.warn(format!(
                "the corners are up to {} away from a flat rectangle. The picture is made for the nearest one, \
                 {} x {}. Measure the corners again",
                measure(off),
                measure(screen.width),
                measure(screen.height)
            ));
        }
        // The rectangle needs only the corners, so what is wrong with the picture is a warning.
        match view(cx, &screen) {
            Ok(view) => self.view = Some(Data::new(DataKind::View, view)),
            Err(why) => cx.warn(why),
        }
        let view = self.view.clone().unwrap_or_else(|| Data::skipped(DataKind::View));
        let geo = if cx.output_wanted(SCREEN) {
            Data::new(DataKind::Geo, self.geo(cx, &screen)?)
        } else {
            Data::skipped(DataKind::Geo)
        };
        Ok(Cooked::Outputs(vec![view, geo]))
    }
}

#[cfg(test)]
mod tests;
