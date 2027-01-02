//! Icons for action buttons, after the website's convention (`alexanderalber.github.io`,
//! `assets/js/icons.js`): 24x24 path data, no fill, stroke 2 with round caps, stroked in the
//! button's text colour. In the viewer's frame ([`crate::frame`]) icons stand alone, for tools,
//! toggles and actions alike: each has a tooltip that says what it does and names its key, and
//! an action on what is selected is in the right-click menu too, as a word. Elsewhere (params,
//! dialogs, the status bar) only buttons that perform an action get an icon, beside their word;
//! choices, toggles and tabs there stay words. Removal is an X everywhere. The path data is the website's where it has the icon (`play`,
//! `pause`, `remove`, `reset`), so both read as one family; `undo`, `redo` and `take_over` are
//! drawn here in the same style, `bind` is Feather's `link` (MIT), which the website's set
//! lacks, and `info` is Feather's `info` (MIT), a circled "i". The viewer's icons are drawn here.
//!
//! The painter understands the SVG path subset the icons use (`M L H V Q C Z A`, absolute and
//! relative); anything else ends the path, it never panics.

use egui::{Atom, Color32, Pos2, Rect, Response, Shape, Stroke, Ui, Vec2, pos2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Remove,
    Reset,
    Undo,
    Redo,
    TakeOver,
    Bind,
    Folder,
    Info,
    Lock,
    User,
    Claude,
    Codex,
    Antigravity,
    OpenCode,
    Agent,
    File,
    Osc,
    Select,
    Rect,
    Ellipse,
    Poly,
    Grid,
    Explode,
    Pin,
    Window,
    Fit,
    Picture,
    Cube,
    Camera,
    CameraHere,
    ScaleAuto,
    ScaleShared,
    ScaleLanes,
    Meters,
    Plot,
    Merge,
    Split,
    Eye,
    EyeOff,
    Quad,
    Path,
    Forward,
    Backward,
    Duplicate,
    Crop,
    Turn,
    MirrorLeftRight,
    MirrorTopBottom,
}

impl Icon {
    pub const ALL: [Icon; 50] = [
        Icon::Play,
        Icon::Pause,
        Icon::Remove,
        Icon::Reset,
        Icon::Undo,
        Icon::Redo,
        Icon::TakeOver,
        Icon::Bind,
        Icon::Folder,
        Icon::Info,
        Icon::Lock,
        Icon::User,
        Icon::Claude,
        Icon::Codex,
        Icon::Antigravity,
        Icon::OpenCode,
        Icon::Agent,
        Icon::File,
        Icon::Osc,
        Icon::Select,
        Icon::Rect,
        Icon::Ellipse,
        Icon::Poly,
        Icon::Grid,
        Icon::Explode,
        Icon::Pin,
        Icon::Window,
        Icon::Fit,
        Icon::Picture,
        Icon::Cube,
        Icon::Camera,
        Icon::CameraHere,
        Icon::ScaleAuto,
        Icon::ScaleShared,
        Icon::ScaleLanes,
        Icon::Meters,
        Icon::Plot,
        Icon::Merge,
        Icon::Split,
        Icon::Eye,
        Icon::EyeOff,
        Icon::Quad,
        Icon::Path,
        Icon::Forward,
        Icon::Backward,
        Icon::Duplicate,
        Icon::Crop,
        Icon::Turn,
        Icon::MirrorLeftRight,
        Icon::MirrorTopBottom,
    ];

    /// The `d` attributes of the icon's paths.
    fn paths(self) -> &'static [&'static str] {
        match self {
            Icon::Play => &["M6 4l13 8-13 8z"],
            Icon::Pause => &["M8 4v16", "M16 4v16"],
            Icon::Remove => &["M18 6L6 18", "M6 6l12 12"],
            Icon::Reset => &["M3 12a9 9 0 1 0 3-6.7", "M3 4v5h5"],
            // A hooked arrow back to the left, and its mirror image.
            Icon::Undo => &["M9 14L4 9l5-5", "M4 9h11a5 5 0 0 1 0 10h-4"],
            Icon::Redo => &["M15 14l5-5-5-5", "M20 9H9a5 5 0 0 0 0 10h4"],
            // An arrow entering a door frame: take the editing over.
            Icon::TakeOver => &["M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4", "M10 17l5-5-5-5", "M15 12H3"],
            // Two chain links: drive a param with a channel.
            Icon::Bind => &[
                "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71",
                "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71",
            ],
            // A folder with a tab: the project menu.
            Icon::Folder => &["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"],
            // A circled "i": what a param means.
            Icon::Info => &["M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0", "M12 16v-4", "M12 8h.01"],
            // A padlock: show mode.
            Icon::Lock => &["M5 11h14v10H5z", "M8 11V7a4 4 0 0 1 8 0v4"],
            // Person silhouette: user edits in the change log.
            Icon::User => {
                &["M8.2 7.5a3.8 3.8 0 1 0 7.6 0a3.8 3.8 0 1 0-7.6 0", "M4.5 20.5a7.5 6.5 0 0 1 15 0"]
            }
            // Ten-ray starburst: Claude edits.
            Icon::Claude => &[
                "M12 2.8L12 21.2",
                "M17.4 4.6L6.6 19.4",
                "M20.7 9.2L3.3 14.8",
                "M20.7 14.8L3.3 9.2",
                "M17.4 19.4L6.6 4.6",
            ],
            // Scalloped cloud with a prompt inside: Codex edits.
            Icon::Codex => &[
                "M7.9 4.9a4.4 4.4 0 0 1 8.2 0a4.4 4.4 0 0 1 4.1 7.1a4.4 4.4 0 0 1-4.1 7.1a4.4 4.4 0 0 1-8.2 0a4.4 4.4 0 0 1-4.1-7.1a4.4 4.4 0 0 1 4.1-7.1z",
                "M8.2 9.5l3 2.5-3 2.5",
                "M12.6 14.5h3.2",
            ],
            // Sweeping arch: Antigravity edits.
            Icon::Antigravity => {
                &["M5 20C8.2 16 8.8 4.2 12 4.2C15.2 4.2 15.8 16 19 20", "M7.8 16.5Q12 12.5 16.2 16.5"]
            }
            // Nested portrait rectangles: OpenCode edits.
            Icon::OpenCode => &["M5.5 3.5h13v17h-13z", "M9.5 8h5v8h-5z"],
            // Robot head: any other agent on the control channel.
            Icon::Agent => &[
                "M10 4.5h4",
                "M12 4.5v3.5",
                "M7.5 8h9a4 4 0 0 1 4 4v4a4 4 0 0 1-4 4h-9a4 4 0 0 1-4-4v-4a4 4 0 0 1 4-4z",
                "M9.5 12.5v3",
                "M14.5 12.5v3",
            ],
            // Folded page: project file merges.
            Icon::File => &["M6 3h8l4 4v14H6z", "M14 3v4h4"],
            // Signal waves: OSC edits.
            Icon::Osc => &[
                "M12 12h.01",
                "M8.5 8.5a5 5 0 0 0 0 7",
                "M15.5 8.5a5 5 0 0 1 0 7",
                "M5.5 5.5a9 9 0 0 0 0 13",
                "M18.5 5.5a9 9 0 0 1 0 13",
            ],
            // An arrow pointer.
            Icon::Select => &["M5 3l14 8-6 2-3 6z"],
            Icon::Rect => &["M4 6h16v12H4z"],
            Icon::Ellipse => &["M3 12a9 6 0 1 0 18 0a9 6 0 1 0-18 0"],
            Icon::Poly => &["M12 3l9 7-4 10H7L3 10z"],
            // A window of four panes: the alignment grid.
            Icon::Grid => &["M4 4h16v16H4z", "M4 12h16", "M12 4v16"],
            // Four strokes out of the middle: copies become shapes of their own.
            Icon::Explode => &["M9 9L4 4", "M15 9l5-5", "M9 15l-5 5", "M15 15l5 5"],
            // A drawing pin.
            Icon::Pin => &["M12 21v-7", "M6 14h12l-3-4V4H9v6z"],
            // An arrow leaving a frame: a window of its own.
            Icon::Window => &["M14 4h6v6", "M20 4l-9 9", "M18 14v6H4V6h6"],
            // Four corners: the whole picture.
            Icon::Fit => &["M4 9V4h5", "M15 4h5v5", "M20 15v5h-5", "M9 20H4v-5"],
            // A framed landscape: the render's own picture.
            Icon::Picture => &["M3 5h18v14H3z", "M3 16l5-5 4 4 3-3 6 5"],
            // A cube: look around in the scene.
            Icon::Cube => &["M12 3l8 4.5v9L12 21l-8-4.5v-9z", "M4 7.5l8 4.5 8-4.5", "M12 12v9"],
            // A film camera: move the render's camera.
            Icon::Camera => &["M3 7h11v10H3z", "M14 11l7-4v10l-7-4"],
            // A film camera with an arrow into it: bring the camera here.
            Icon::CameraHere => &["M3 12h11v8H3z", "M14 15l7-3v8l-7-3", "M8.5 2v6", "M5.5 5.5l3 3 3-3"],
            // An "A": the scale chosen by itself.
            Icon::ScaleAuto => &["M5 20L12 4l7 16", "M8 14h8"],
            // Two curves on one pair of axes.
            Icon::ScaleShared => &["M4 4v16h16", "M7 15l4-5 4 3 5-7", "M7 8l5 2 8 6"],
            // Three curves, a lane each.
            Icon::ScaleLanes => &["M4 6l4-2 4 3 4-3 4 2", "M4 13l4-2 4 3 4-3 4 2", "M4 20l4-2 4 3 4-3 4 2"],
            // Level bars.
            Icon::Meters => &["M6 20v-9", "M12 20V4", "M18 20v-6"],
            // A curve on its axes.
            Icon::Plot => &["M4 4v16h16", "M7 15l4-6 4 4 5-7"],
            // Two arrows towards each other: regions become one.
            Icon::Merge => &["M3 12h6", "M6 9l3 3-3 3", "M21 12h-6", "M18 9l-3 3 3 3", "M12 4v16"],
            // Two arrows away from each other.
            Icon::Split => &[
                "M9 12H3",
                "M6 9l-3 3 3 3",
                "M15 12h6",
                "M18 9l3 3-3 3",
                "M12 4v3",
                "M12 10.5v3",
                "M12 17v3",
            ],
            Icon::Eye => {
                &["M2 12A11 11 0 0 1 22 12A11 11 0 0 1 2 12z", "M9.5 12a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0"]
            }
            Icon::EyeOff => &["M2 12A11 11 0 0 1 22 12A11 11 0 0 1 2 12z", "M4 4l16 16"],
            // A face seen at an angle: four corners.
            Icon::Quad => &["M4 6l16-2-1 15-14 1z"],
            // An outline with a curved edge.
            Icon::Path => &["M4 20A16 16 0 0 1 20 4V20z"],
            Icon::Forward => &["M12 20V5", "M6 11l6-6 6 6"],
            Icon::Backward => &["M12 4v15", "M6 13l6 6 6-6"],
            // Two sheets, one over the other.
            Icon::Duplicate => &["M8 8h12v12H8z", "M4 16V4h12"],
            // Crop marks: a part of a picture.
            Icon::Crop => &["M7 2v15h15", "M2 7h15v15"],
            // A circle that runs clockwise.
            Icon::Turn => &["M21 12a9 9 0 1 1-3-6.7", "M21 4v5h-5"],
            // A shape and its image on the other side of an axis.
            Icon::MirrorLeftRight => &["M12 3v18", "M8 6v12H2z", "M16 6v12h6z"],
            Icon::MirrorTopBottom => &["M3 12h18", "M6 8h12V2z", "M6 16h12v6z"],
        }
    }
}

/// Size of an icon in a button, in points (the website renders them at 14 px).
pub const SIZE: f32 = 14.0;

/// Paints `icon` into `rect` (scaled from 24x24) in `color`.
pub fn paint(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let scale = rect.width().min(rect.height()) / 24.0;
    let origin = rect.center() - Vec2::splat(12.0 * scale);
    let stroke = Stroke::new((2.0 * scale).max(1.0), color);
    for d in icon.paths() {
        for (points, closed) in polylines(d) {
            let pts: Vec<Pos2> = points.iter().map(|p| origin + p.to_vec2() * scale).collect();
            match pts.as_slice() {
                [] => {}
                [p] => {
                    painter.circle_filled(*p, stroke.width / 2.0, color);
                }
                _ => {
                    // Round caps: a dot at each open end.
                    if !closed && let (Some(a), Some(b)) = (pts.first(), pts.last()) {
                        painter.circle_filled(*a, stroke.width / 2.0, color);
                        painter.circle_filled(*b, stroke.width / 2.0, color);
                    }
                    let shape =
                        if closed { Shape::closed_line(pts, stroke) } else { Shape::line(pts, stroke) };
                    painter.add(shape);
                }
            }
        }
    }
}

/// A button with an icon before its text. The icon takes the button's text colour (weak when
/// disabled), as on the website.
pub fn button(ui: &mut Ui, icon: Icon, text: &str) -> Response {
    let id = egui::IdSalt::new(("icon", icon as u8, text));
    let atom = Atom::custom(id, Vec2::splat(SIZE));
    let r = if text.is_empty() {
        egui::Button::new(atom).atom_ui(ui)
    } else {
        egui::Button::new((atom, text)).atom_ui(ui)
    };
    if let Some(rect) = r.rect(id) {
        let visuals = ui.style().interact(&r.response);
        let color = if r.response.enabled() {
            visuals.fg_stroke.color
        } else {
            ui.visuals().widgets.noninteractive.fg_stroke.color.gamma_multiply(0.5)
        };
        paint(ui.painter(), rect, icon, color);
    }
    r.response
}

/// An icon-only button without a frame (inline, e.g. a param's reset).
pub fn small_button(ui: &mut Ui, icon: Icon) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(SIZE + 4.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let color =
            if r.hovered() { ui.visuals().strong_text_color() } else { ui.visuals().weak_text_color() };
        paint(ui.painter(), rect.shrink(2.0), icon, color);
    }
    r
}

/// The circled "i" that opens a param's help: smaller than [`small_button`] and weak, so a
/// column of them beside the param names stays quiet; strong when hovered, in the accent colour
/// while its help is `open`. Clickable even in a disabled `ui` (the param panel while Claude
/// edits): reading the help changes nothing, so `clicked` comes from the pointer then.
pub fn info_button(ui: &mut Ui, open: bool) -> (Response, bool) {
    let side = SIZE - 1.0;
    let (rect, r) = ui.allocate_exact_size(vec2(side, side), egui::Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    let clicked =
        if r.enabled() { r.clicked() } else { hovered && ui.input(|i| i.pointer.primary_clicked()) };
    if ui.is_rect_visible(rect) {
        let color = if open {
            crate::theme::ACCENT
        } else if hovered {
            ui.visuals().strong_text_color()
        } else {
            crate::theme::TEXT_WEAK.gamma_multiply(0.8)
        };
        paint(ui.painter(), rect.shrink(0.5), Icon::Info, color);
    }
    (r, clicked)
}

/// The path as polylines in icon units, with whether each is closed.
fn polylines(d: &str) -> Vec<(Vec<Pos2>, bool)> {
    let mut out: Vec<(Vec<Pos2>, bool)> = Vec::new();
    let mut cur: Vec<Pos2> = Vec::new();
    let mut at = pos2(0.0, 0.0);
    let mut start = at;
    let mut tokens = Tokens { s: d.as_bytes(), i: 0 };
    let mut command = b'M';
    while let Some(c) = tokens.command_or_number() {
        if let Some(cmd) = c {
            command = cmd;
        }
        let rel = command.is_ascii_lowercase();
        let base = if rel { at.to_vec2() } else { Vec2::ZERO };
        match command.to_ascii_uppercase() {
            b'M' => {
                let (Some(x), Some(y)) = (tokens.number(), tokens.number()) else { break };
                if cur.len() > 1 {
                    out.push((std::mem::take(&mut cur), false));
                }
                at = pos2(x, y) + base;
                start = at;
                cur = vec![at];
                // Further pairs after a moveto are linetos.
                command = if rel { b'l' } else { b'L' };
            }
            b'L' => {
                let (Some(x), Some(y)) = (tokens.number(), tokens.number()) else { break };
                at = pos2(x, y) + base;
                cur.push(at);
            }
            b'H' => {
                let Some(x) = tokens.number() else { break };
                at.x = x + base.x;
                cur.push(at);
            }
            b'V' => {
                let Some(y) = tokens.number() else { break };
                at.y = y + base.y;
                cur.push(at);
            }
            b'Q' => {
                let (Some(cx), Some(cy), Some(x), Some(y)) =
                    (tokens.number(), tokens.number(), tokens.number(), tokens.number())
                else {
                    break;
                };
                let c = pos2(cx, cy) + base;
                let to = pos2(x, y) + base;
                quad(&mut cur, at, c, to);
                at = to;
            }
            b'C' => {
                let (Some(c1x), Some(c1y), Some(c2x), Some(c2y), Some(x), Some(y)) = (
                    tokens.number(),
                    tokens.number(),
                    tokens.number(),
                    tokens.number(),
                    tokens.number(),
                    tokens.number(),
                ) else {
                    break;
                };
                let c1 = pos2(c1x, c1y) + base;
                let c2 = pos2(c2x, c2y) + base;
                let to = pos2(x, y) + base;
                cubic(&mut cur, at, c1, c2, to);
                at = to;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep), Some(x), Some(y)) = (
                    tokens.number(),
                    tokens.number(),
                    tokens.number(),
                    tokens.flag(),
                    tokens.flag(),
                    tokens.number(),
                    tokens.number(),
                ) else {
                    break;
                };
                let to = pos2(x, y) + base;
                arc(&mut cur, at, to, vec2(rx, ry), rot, large, sweep);
                at = to;
            }
            b'Z' => {
                if cur.len() > 1 {
                    out.push((std::mem::take(&mut cur), true));
                }
                at = start;
                cur = vec![at];
            }
            _ => break,
        }
    }
    if !cur.is_empty() {
        // A lone point is a dot (zero-length path with a round cap).
        let dot = cur.len() == 2 && cur.first() == cur.last();
        if dot {
            cur.truncate(1);
        }
        if cur.len() > 1 || dot {
            out.push((cur, false));
        }
    }
    out
}

/// Appends a quadratic Bezier curve from `a` through `c` to `b`.
fn quad(out: &mut Vec<Pos2>, a: Pos2, c: Pos2, b: Pos2) {
    const STEPS: usize = 16;
    for i in 1..=STEPS {
        let t = i as f32 / STEPS as f32;
        let u = 1.0 - t;
        let p = a.to_vec2() * (u * u) + c.to_vec2() * (2.0 * u * t) + b.to_vec2() * (t * t);
        out.push(p.to_pos2());
    }
}

/// Appends a cubic Bezier curve from `a` through `c1`, `c2` to `b`.
fn cubic(out: &mut Vec<Pos2>, a: Pos2, c1: Pos2, c2: Pos2, b: Pos2) {
    const STEPS: usize = 20;
    for i in 1..=STEPS {
        let t = i as f32 / STEPS as f32;
        let u = 1.0 - t;
        let p = a.to_vec2() * (u * u * u)
            + c1.to_vec2() * (3.0 * u * u * t)
            + c2.to_vec2() * (3.0 * u * t * t)
            + b.to_vec2() * (t * t * t);
        out.push(p.to_pos2());
    }
}

/// Appends an SVG elliptical arc from `a` to `b` (endpoint parameterisation, SVG spec F.6.5).
fn arc(out: &mut Vec<Pos2>, a: Pos2, b: Pos2, r: Vec2, rot_deg: f32, large: bool, sweep: bool) {
    let (mut rx, mut ry) = (r.x.abs(), r.y.abs());
    if rx < 1e-6 || ry < 1e-6 || a == b {
        out.push(b);
        return;
    }
    let (sin, cos) = rot_deg.to_radians().sin_cos();
    let d = (a - b) / 2.0;
    let p = vec2(cos * d.x + sin * d.y, -sin * d.x + cos * d.y);
    let lambda = (p.x * p.x) / (rx * rx) + (p.y * p.y) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * p.y * p.y - ry * ry * p.x * p.x;
    let den = rx * rx * p.y * p.y + ry * ry * p.x * p.x;
    let mut k = if den > 0.0 { (num / den).max(0.0).sqrt() } else { 0.0 };
    if large == sweep {
        k = -k;
    }
    let c1 = vec2(k * rx * p.y / ry, -k * ry * p.x / rx);
    let mid = (a.to_vec2() + b.to_vec2()) / 2.0;
    let center = vec2(cos * c1.x - sin * c1.y, sin * c1.x + cos * c1.y) + mid;
    let angle = |v: Vec2| v.y.atan2(v.x);
    let theta1 = angle(vec2((p.x - c1.x) / rx, (p.y - c1.y) / ry));
    let mut delta = angle(vec2((-p.x - c1.x) / rx, (-p.y - c1.y) / ry)) - theta1;
    let tau = std::f32::consts::TAU;
    if sweep && delta < 0.0 {
        delta += tau;
    } else if !sweep && delta > 0.0 {
        delta -= tau;
    }
    let steps = ((delta.abs() / tau * 48.0).ceil() as usize).clamp(2, 64);
    for i in 1..=steps {
        let t = theta1 + delta * i as f32 / steps as f32;
        let (s, c) = t.sin_cos();
        let e = vec2(rx * c, ry * s);
        out.push((center + vec2(cos * e.x - sin * e.y, sin * e.x + cos * e.y)).to_pos2());
    }
}

struct Tokens<'a> {
    s: &'a [u8],
    i: usize,
}

impl Tokens<'_> {
    fn skip(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace() || *c == b',') {
            self.i += 1;
        }
    }

    /// `Some(Some(cmd))` for a command letter, `Some(None)` when a number follows (an implicit
    /// repeat of the last command), `None` at the end.
    fn command_or_number(&mut self) -> Option<Option<u8>> {
        self.skip();
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() {
            self.i += 1;
            Some(Some(c))
        } else {
            Some(None)
        }
    }

    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let begin = self.i;
        let mut seen_dot = false;
        let mut seen_digit = false;
        if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
            self.i += 1;
        }
        while let Some(c) = self.s.get(self.i) {
            match c {
                b'0'..=b'9' => seen_digit = true,
                b'.' if !seen_dot => seen_dot = true,
                _ => break,
            }
            self.i += 1;
        }
        if !seen_digit {
            self.i = begin;
            return None;
        }
        std::str::from_utf8(self.s.get(begin..self.i)?).ok()?.parse().ok().filter(|v: &f32| v.is_finite())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_parses_into_the_box() {
        for icon in Icon::ALL {
            for d in icon.paths() {
                let lines = polylines(d);
                assert!(!lines.is_empty(), "{icon:?}: {d}");
                for (pts, _) in lines {
                    for p in pts {
                        assert!(
                            (0.0..=24.0).contains(&p.x) && (0.0..=24.0).contains(&p.y),
                            "{icon:?}: {p:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn paths_follow_the_svg_rules() {
        // Relative moves and implicit linetos, compact numbers.
        let l = polylines("M6 4l13 8-13 8z");
        assert_eq!(l.len(), 1);
        assert!(l[0].1, "closed");
        assert_eq!(l[0].0, vec![pos2(6.0, 4.0), pos2(19.0, 12.0), pos2(6.0, 20.0)]);
        // A half circle from (0, 5) to (10, 5) around (5, 5) passes (5, 0) or (5, 10).
        let l = polylines("M0 5a5 5 0 0 1 10 0");
        let mid = l[0].0.iter().fold(f32::INFINITY, |m, p| m.min(p.y));
        assert!((mid - 0.0).abs() < 0.1, "sweep 1 goes through the top: {mid}");
        // Quadratic and cubic Beziers sample smoothly between endpoints.
        let q = polylines("M0 10Q10 0 20 10");
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].0.first(), Some(&pos2(0.0, 10.0)));
        assert_eq!(q[0].0.last(), Some(&pos2(20.0, 10.0)));
        assert!((q[0].0[8].y - 5.0).abs() < 0.1, "midpoint of Q(0,10;10,0;20,10) is y=5");
        let c = polylines("M5 20C8 16 9 4 12 4");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].0.last(), Some(&pos2(12.0, 4.0)));
        // Garbage or truncated curves end the path quietly.
        assert!(polylines("M1 1 Q 2 2").is_empty());
        assert!(polylines("M1 1 X 2 2").is_empty());
        assert!(polylines("").is_empty());
    }
}
