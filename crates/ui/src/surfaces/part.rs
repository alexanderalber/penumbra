//! Choosing the part of its input a surface shows: the input's picture with a box over it. Drag the
//! box to move it, its corners and sides to change its size; a double click takes the whole
//! picture.

use egui::{Color32, Pos2, Rect, Stroke, Ui, pos2, vec2};
use penumbra_gpu::Tex;

use super::canvas::{SQUARE, dot, square};
use super::{Do, Grab, Scene, SurfaceEditor, SurfaceInputs};
use crate::textures::Textures;
use crate::{Action, automation, frame, theme};

/// Smallest width and height of a part drawn with the mouse, in input sizes.
const MIN: f64 = 0.01;
/// The sides have handles from this length on, in points.
const ROOMY: f32 = 40.0;

/// Where on the box its corners (0 to 3, from the top left clockwise) and sides (4 to 7, from
/// the top clockwise) are.
const PLACES: [[f64; 2]; 8] =
    [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.5, 0.0], [1.0, 0.5], [0.5, 1.0], [0.0, 0.5]];

/// The part `[x, y, width, height]` moved by `d`, or one of its corners and sides; it stays in the
/// picture.
pub(super) fn moved(part: [f64; 4], handle: Option<usize>, d: [f64; 2]) -> [f64; 4] {
    let [x, y, w, h] = part;
    let Some(place) = handle.and_then(|k| PLACES.get(k)) else {
        return [(x + d[0]).clamp(0.0, (1.0 - w).max(0.0)), (y + d[1]).clamp(0.0, (1.0 - h).max(0.0)), w, h];
    };
    let axis = |at: f64, size: f64, place: f64, d: f64| {
        let (mut lo, mut hi) = (at, at + size);
        if place == 0.0 {
            lo = (lo + d).min(hi - MIN).max(0.0);
        } else if place == 1.0 {
            hi = (hi + d).max(lo + MIN).min(1.0);
        }
        (lo, hi - lo)
    };
    let (x, w) = axis(x, w, place[0], d[0]);
    let (y, h) = axis(y, h, place[1], d[1]);
    [x, y, w, h]
}

impl SurfaceEditor {
    /// The picture of the selected surface's input, if it has one.
    pub(super) fn input_picture<'a>(&self, input: &SurfaceInputs<'a>, scene: &Scene) -> Option<&'a Tex> {
        let surface = self.index().and_then(|i| scene.list.get(i))?;
        let port = input.source(surface.input)?;
        input.outputs.get(&port.node)?.get(port.output as usize)?.get::<Tex>()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn part_canvas(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        textures: &mut Textures,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let Some((index, surface)) = self.index().and_then(|i| Some((i, scene.list.get(i)?))) else { return };
        self.wants = input.source(surface.input);
        let tex = self.input_picture(input, scene);
        let size = tex.map_or((1920, 1080), Tex::size);
        let picture = self.part_view.picture(area, size.0 as f32 / size.1.max(1) as f32);
        let painter = ui.painter_at(area);
        painter.rect_filled(picture, egui::CornerRadius::ZERO, Color32::BLACK);
        if let Some(port) = self.wants
            && let Some(id) = tex.and_then(|t| textures.show((port.node, port.output), t))
        {
            let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(id, picture, all, Color32::WHITE);
        }
        frame::picture_edge(&painter, picture);

        let editable = input.can_edit && scene.error.is_none();
        let response = self.canvas_response(ui, area, editable);
        let places = |part: [f64; 4]| {
            PLACES.map(|[u, v]| {
                let at = vec2((part[0] + u * part[2]) as f32, (part[1] + v * part[3]) as f32);
                picture.min + at * picture.size()
            })
        };
        let at = places(surface.part);
        let shown = Rect::from_two_pos(at[0], at[2]);
        // A side too short for a handle of its own leaves the room to the corners.
        let handles: Vec<(usize, Pos2)> = (0..)
            .zip(at)
            .filter(|(k, _)| match k {
                4 | 6 => shown.width() >= ROOMY,
                5 | 7 => shown.height() >= ROOMY,
                _ => true,
            })
            .collect();
        let reach = (shown.width().min(shown.height()) * 0.25).min(super::canvas::GRAB);
        let hit = |p: Pos2| {
            let reach = if shown.contains(p) { reach } else { super::canvas::GRAB };
            let near = handles.iter().map(|(k, h)| (*k, h.distance(p))).filter(|(_, d)| *d <= reach);
            near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| k)
        };
        self.part_view.steer(ui, &response, area);
        let acts = self.menu_acts(input, scene);
        if let Some(what) = self.part_view.menu(&response, &acts, auto) {
            self.run(what, input, scene, actions);
        }
        if editable {
            if let Some(p) = self.drag_starts(ui, &response) {
                let grab = match hit(p) {
                    Some(k) => Some(Grab::Part(Some(k))),
                    None => shown.contains(p).then_some(Grab::Part(None)),
                };
                if let Some(grab) = grab {
                    self.start(grab, Some(index), p, input);
                }
            }
            self.go_on(ui, &response, picture, input, actions);
            if response.double_clicked() {
                self.run(Do::WholePicture, input, scene, actions);
            }
        }
        if self.takes_keys(ui, &response) {
            let px = [1.0 / f64::from(size.0.max(1)), 1.0 / f64::from(size.1.max(1))];
            self.keys(ui, input, scene, px, response.hovered(), actions);
        }

        // What the surface leaves out is darker.
        let clip = shown.intersect(picture);
        let shade = Color32::from_black_alpha(150);
        for r in [
            picture.with_max_y(clip.min.y),
            picture.with_min_y(clip.max.y),
            Rect::from_min_max(pos2(picture.min.x, clip.min.y), pos2(clip.min.x, clip.max.y)),
            Rect::from_min_max(pos2(clip.max.x, clip.min.y), pos2(picture.max.x, clip.max.y)),
        ] {
            painter.rect_filled(r, egui::CornerRadius::ZERO, shade);
        }
        let color = scene.shown.get(index).map_or(theme::TEXT, |s| super::canvas::color(s.color, 255));
        let stroke = Stroke::new(2.0, color);
        painter.rect_stroke(shown, egui::CornerRadius::ZERO, stroke, egui::StrokeKind::Middle);
        let hovered = response.hover_pos().filter(|_| self.drag.is_none()).and_then(hit);
        for (k, p) in handles {
            let held = self.drag.as_ref().is_some_and(|d| d.grab == Grab::Part(Some(k)));
            let fill = super::canvas::fill(held, hovered == Some(k), theme::handle(255));
            if k < 4 {
                dot(&painter, p, 6.0, fill)
            } else {
                square(&painter, p, fill)
            }
            auto.add(format!("viewer.part.{k}"), Rect::from_center_size(p, vec2(SQUARE, SQUARE)), "handle");
        }
        let middle = Rect::from_center_size(shown.center(), vec2(SQUARE, SQUARE));
        auto.add("viewer.part.box", middle, "the part shown");
    }
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn a_part_stays_in_the_picture_whatever_is_dragged() {
        let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
        let part = [0.25, 0.25, 0.5, 0.5];
        assert!(near(moved(part, None, [0.1, -0.1]), [0.35, 0.15, 0.5, 0.5]));
        assert!(near(moved(part, None, [9.0, -9.0]), [0.5, 0.0, 0.5, 0.5]), "keeps its size at the edge");
        assert!(near(moved(part, Some(0), [-0.1, 0.1]), [0.15, 0.35, 0.6, 0.4]), "the other corner stays");
        assert!(near(moved(part, Some(2), [9.0, 9.0]), [0.25, 0.25, 0.75, 0.75]));
        assert!(near(moved(part, Some(5), [-9.0, 9.0]), [0.25, 0.25, 0.01, 0.5]), "a side moves one way");
    }
}
