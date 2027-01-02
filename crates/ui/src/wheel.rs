//! Eclipse radial Family wheel (`370x370`): hold `A` (or toggle with `Shift+Tab`), flick towards
//! one of the 11 fixed family directions, and release/click to open the Add Palette straight on
//! that family's tab.

use std::f32::consts::{FRAC_PI_2, TAU};

use egui::epaint::{Mesh, Vertex};
use egui::{
    Align2, Color32, CornerRadius, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::{automation, theme};

/// Outer radius of the 11-slice ring (`370x370` footprint -> 180 px radius + 5 px margin).
pub const OUTER_R: f32 = 180.0;
/// Inner radius of the slices, clearing the 120x120 Moon hub.
pub const INNER_R: f32 = 68.0;
/// Mid-radius where each slice's colour dot and label sit.
const LABEL_R: f32 = 128.0;
/// Side length of the central rounded-square Moon hub.
const MOON_SIZE: f32 = 120.0;
/// Pixel gap kept between adjacent slices.
const SLICE_GAP: f32 = 3.5;
/// Segments along each slice's outer and inner arcs.
const ARC_STEPS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slice {
    /// Tab key in [`crate::add_dialog`] (`"geo"` for `render`, `"simulations"` for `simulate`, ...).
    pub key: &'static str,
    /// Label shown on the slice and in the Moon hub.
    pub name: &'static str,
    /// Pastel family colour from `penumbra eclipse` tokens.
    pub color: Color32,
}

/// The 11 families in fixed clockwise order starting at 12 o'clock, matching `Eclipse design system.bleed`.
pub const SLICES: [Slice; 11] = [
    Slice { key: "tex", name: "tex", color: Color32::from_rgb(211, 186, 245) },
    Slice { key: "chan", name: "chan", color: Color32::from_rgb(195, 229, 162) },
    Slice { key: "audio", name: "audio", color: Color32::from_rgb(131, 214, 233) },
    Slice { key: "table", name: "table", color: Color32::from_rgb(165, 201, 255) },
    Slice { key: "pts", name: "pts", color: Color32::from_rgb(139, 218, 194) },
    Slice { key: "geo", name: "render", color: Color32::from_rgb(239, 188, 141) },
    Slice { key: "out", name: "out", color: Color32::from_rgb(193, 198, 223) },
    Slice { key: "script", name: "system", color: Color32::from_rgb(218, 221, 155) },
    Slice { key: "mapping", name: "mapping", color: Color32::from_rgb(130, 217, 212) },
    Slice { key: "simulations", name: "simulate", color: Color32::from_rgb(249, 180, 162) },
    Slice { key: "library", name: "library", color: Color32::from_rgb(231, 193, 136) },
];

pub enum WheelOutcome {
    Open,
    Close,
    /// Open the Add Palette at `at` (graph) / `screen`, pre-selected on `tab` (or default if `None`).
    Pick {
        tab: Option<&'static str>,
        screen: Pos2,
        at: Pos2,
    },
}

/// Active radial Family wheel state.
pub struct FamilyWheel {
    /// Center in screen points (clamped inside the viewport).
    pub center: Pos2,
    /// Position in graph coordinates where the new node will land.
    pub at: Pos2,
    /// Key being held (`Some(Key::A)` for hold-flick-release, `None` for Shift+Tab click mode).
    pub hold_key: Option<Key>,
}

impl FamilyWheel {
    pub fn open(center: Pos2, at: Pos2, hold_key: Option<Key>, bounds: Rect) -> Self {
        let pad = OUTER_R + 12.0;
        let clamped = pos2(
            center.x.clamp(bounds.left() + pad, (bounds.right() - pad).max(bounds.left() + pad)),
            center.y.clamp(bounds.top() + pad, (bounds.bottom() - pad).max(bounds.top() + pad)),
        );
        Self { center: clamped, at, hold_key }
    }

    pub fn show(&self, ui: &Ui, auto: &mut automation::Registry) -> WheelOutcome {
        let mut outcome = WheelOutcome::Open;
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            return WheelOutcome::Close;
        }
        let pointer = ui.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()));
        let hovered = pointer.and_then(|p| slice_at(self.center, p));

        let size = (OUTER_R + 6.0) * 2.0;
        let origin = self.center - vec2(size / 2.0, size / 2.0);
        let area = egui::Area::new(egui::Id::unique("eclipse_family_wheel"))
            .order(egui::Order::Foreground)
            .fixed_pos(origin)
            .show(ui.ctx(), |ui| {
                let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
                let c = rect.center();
                let p = ui.painter();

                let step = TAU / SLICES.len() as f32;
                let idle_fill = Color32::from_rgba_premultiplied(40, 44, 49, 212);
                let idle_stroke = Stroke::new(1.0, theme::HAIRLINE);

                for (i, slice) in SLICES.iter().enumerate() {
                    let mid_a = -FRAC_PI_2 + i as f32 * step;
                    let active = hovered == Some(i);
                    let fill = if active { slice.color } else { idle_fill };
                    let a0 = mid_a - step / 2.0;
                    let a1 = mid_a + step / 2.0;
                    paint_sector(
                        p,
                        c,
                        INNER_R,
                        OUTER_R,
                        a0,
                        a1,
                        SLICE_GAP,
                        fill,
                        if active { Stroke::NONE } else { idle_stroke },
                    );

                    let label_center = c + vec2(mid_a.cos(), mid_a.sin()) * LABEL_R;
                    let hit_rect = Rect::from_center_size(label_center, vec2(68.0, 38.0));
                    auto.add(format!("wheel.{}", slice.name), hit_rect, slice.name);

                    let dot_color = if active { theme::ACCENT_INK } else { slice.color };
                    let text_color = if active { theme::ACCENT_INK } else { theme::TEXT };
                    p.circle_filled(label_center - vec2(0.0, 7.0), 4.0, dot_color);
                    p.text(
                        label_center + vec2(0.0, 7.0),
                        Align2::CENTER_CENTER,
                        slice.name,
                        FontId::proportional(11.5),
                        text_color,
                    );
                }

                // Central Moon hub (120x120, r=42, #1B1E21 fill, 2px #8DFFB4 stroke).
                let moon = Rect::from_center_size(c, vec2(MOON_SIZE, MOON_SIZE));
                auto.add("wheel.center", moon, "add");
                p.rect_filled(
                    moon.expand(4.0),
                    CornerRadius::same(46),
                    Color32::from_rgba_premultiplied(6, 18, 10, 90),
                );
                p.rect_filled(moon, CornerRadius::same(42), Color32::from_rgb(27, 30, 33));
                p.rect_stroke(
                    moon,
                    CornerRadius::same(42),
                    Stroke::new(2.0, Color32::from_rgb(141, 255, 180)),
                    StrokeKind::Inside,
                );

                let (title, hint) = match hovered.and_then(|i| SLICES.get(i)) {
                    Some(s) => (s.name, if self.hold_key.is_some() { "release" } else { "click" }),
                    None => ("add", if self.hold_key.is_some() { "hold" } else { "pick" }),
                };
                p.text(
                    c - vec2(0.0, 8.0),
                    Align2::CENTER_CENTER,
                    title,
                    FontId::proportional(15.0),
                    theme::TEXT,
                );
                p.text(
                    c + vec2(0.0, 11.0),
                    Align2::CENTER_CENTER,
                    hint,
                    FontId::proportional(10.5),
                    Color32::from_rgb(182, 193, 185),
                );

                resp
            });

        // Hold-flick-release mode: letting go of the hold key picks the hovered slice (or default).
        if let Some(key) = self.hold_key {
            let still_down = ui.input(|i| i.key_down(key));
            if !still_down {
                return WheelOutcome::Pick {
                    tab: hovered.and_then(|i| SLICES.get(i)).map(|s| s.key),
                    screen: self.center,
                    at: self.at,
                };
            }
        }

        // Click mode (works in both Shift+Tab mode and while holding): clicking a slice or Moon picks it.
        if area.inner.clicked() {
            let dist = pointer.map_or(0.0, |pt| pt.distance(self.center));
            if dist <= OUTER_R + 6.0 {
                outcome = WheelOutcome::Pick {
                    tab: hovered.and_then(|i| SLICES.get(i)).map(|s| s.key),
                    screen: self.center,
                    at: self.at,
                };
            } else {
                outcome = WheelOutcome::Close;
            }
        } else if ui.input(|i| i.pointer.any_pressed())
            && pointer.is_some_and(|pt| pt.distance(self.center) > OUTER_R + 6.0)
        {
            outcome = WheelOutcome::Close;
        }
        outcome
    }
}

/// Returns which of the 11 slices `pointer` falls into relative to `center`, or `None` inside the
/// central Moon deadzone.
pub fn slice_at(center: Pos2, pointer: Pos2) -> Option<usize> {
    let d = pointer - center;
    if d.length() < INNER_R {
        return None;
    }
    let step = TAU / SLICES.len() as f32;
    // Shift angle so 12 o'clock (-PI/2) is the centre of slice 0.
    let a = (d.y.atan2(d.x) + FRAC_PI_2 + step / 2.0).rem_euclid(TAU);
    let idx = (a / step).floor() as usize;
    Some(idx % SLICES.len())
}

/// Paints an annular sector with parallel `gap` margins using a triangle strip mesh so the
/// concave inner arc tessellates cleanly without artifacts.
#[allow(clippy::too_many_arguments)]
fn paint_sector(
    painter: &egui::Painter,
    center: Pos2,
    r_in: f32,
    r_out: f32,
    a0: f32,
    a1: f32,
    gap: f32,
    fill: Color32,
    stroke: Stroke,
) {
    let half_in = (gap * 0.5 / r_in).min((a1 - a0) * 0.35);
    let half_out = (gap * 0.5 / r_out).min((a1 - a0) * 0.35);
    let in0 = a0 + half_in;
    let in1 = a1 - half_in;
    let out0 = a0 + half_out;
    let out1 = a1 - half_out;

    let mut mesh = Mesh::default();
    let mut outline = Vec::with_capacity((ARC_STEPS + 1) * 2);
    for i in 0..=ARC_STEPS {
        let t = i as f32 / ARC_STEPS as f32;
        let ao = out0 + (out1 - out0) * t;
        let ai = in0 + (in1 - in0) * t;
        let po = center + vec2(ao.cos(), ao.sin()) * r_out;
        let pi = center + vec2(ai.cos(), ai.sin()) * r_in;
        mesh.vertices.push(Vertex { pos: po, uv: egui::epaint::WHITE_UV, color: fill });
        mesh.vertices.push(Vertex { pos: pi, uv: egui::epaint::WHITE_UV, color: fill });
        outline.push(po);
    }
    for i in (0..=ARC_STEPS).rev() {
        let t = i as f32 / ARC_STEPS as f32;
        let ai = in0 + (in1 - in0) * t;
        outline.push(center + vec2(ai.cos(), ai.sin()) * r_in);
    }
    for i in 0..ARC_STEPS as u32 {
        let base = i * 2;
        mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
    }
    painter.add(egui::Shape::mesh(mesh));
    if stroke.width > 0.0 && stroke.color != Color32::TRANSPARENT {
        painter.add(egui::Shape::closed_line(outline, stroke));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_match_the_eleven_fixed_slices() {
        let c = pos2(200.0, 200.0);
        assert_eq!(slice_at(c, c), None, "center deadzone");
        assert_eq!(slice_at(c, c + vec2(0.0, -50.0)), None, "inside Moon deadzone");
        // 12 o'clock is slice 0 (tex).
        assert_eq!(slice_at(c, c + vec2(0.0, -120.0)), Some(0));
        // Every slice's own mid-angle resolves back to that exact slice.
        let step = TAU / SLICES.len() as f32;
        for (i, slice) in SLICES.iter().enumerate() {
            let a = -FRAC_PI_2 + i as f32 * step;
            let pt = c + vec2(a.cos(), a.sin()) * LABEL_R;
            assert_eq!(slice_at(c, pt), Some(i), "slice {}", slice.name);
        }
    }
}
