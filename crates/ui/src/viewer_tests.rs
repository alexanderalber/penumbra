//! Where the viewer's controls lie when it is low or narrow.

use std::sync::Arc;

use egui::{Pos2, Rect, Vec2, vec2};
use penumbra_core::scratch::ScratchDir;
use penumbra_engine::Engine;
use serde_json::{Value as Json, json};

use crate::tests::{framed_engine, rect_of};

/// The elements with `node` in the viewer and `click` clicked, in a window of `size`, the viewer's top
/// edge pulled down by `lower` points.
fn laid_out(
    (name, node, click): (&str, &str, &str),
    size: [f32; 2],
    lower: Option<f32>,
) -> Vec<(String, Json)> {
    let run = |name: &str, script: &[Json]| {
        let (_dir, engine): (ScratchDir, Arc<Engine>) = if click.starts_with("viewer.surface") {
            crate::surfaces::tests::engine(name, crate::surfaces::tests::SCENE)
        } else {
            framed_engine(name)
        };
        let script: Vec<String> = script.iter().map(Json::to_string).collect();
        let options = crate::headless::Options { size, pixels_per_point: 1.0, software: true };
        let replies = crate::headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
        engine.shutdown();
        replies
    };
    let mut script = vec![
        json!({"method": "ui.select", "params": {"paths": [node]}}),
        json!({"wait_for": click}),
        json!({"method": "ui.click", "params": {"id": click}}),
        json!({"wait": 0.3}),
        json!({"method": "ui.elements", "params": {"prefix": "viewer"}}),
    ];
    if let Some(lower) = lower {
        // The edge's place is only known once the viewer is up.
        let first = run(&format!("{name}-first"), &script);
        let edge = rect_of(&first, 0, "viewer.edge").center();
        let drag =
            json!({"from": {"x": edge.x, "y": edge.y}, "to": {"x": edge.x, "y": edge.y + lower}, "steps": 5});
        script.insert(4, json!({"method": "ui.drag", "params": drag}));
        script.insert(5, json!({"wait": 0.3}));
    }
    run(name, &script)
}

fn apart(rects: &[(&str, Rect)]) {
    for (i, (a, ra)) in rects.iter().enumerate() {
        for (b, rb) in &rects[i + 1..] {
            let common = ra.intersect(*rb).size().max(Vec2::ZERO);
            assert!(common.x * common.y < 0.5, "{a} {ra} lies on {b} {rb}");
        }
    }
}

/// However low the viewer is, every tool is there, beside the picture and above the row.
#[test]
fn the_strip_shows_every_tool_in_a_low_viewer() {
    let shapes = ["viewer.tool.select", "viewer.tool.rect", "viewer.tool.ellipse", "viewer.tool.poly"];
    let surfaces = ["viewer.tool.select", "viewer.tool.quad", "viewer.tool.path", "viewer.grid"];
    for (name, node, click, tools) in [
        ("ui-viewer-low-shapes", "/s", "viewer.shape.0", shapes),
        ("ui-viewer-low-surfaces", "/m", "viewer.surface.a", surfaces),
    ] {
        let replies = laid_out((name, node, click), [1400.0, 900.0], Some(150.0));
        let canvas = rect_of(&replies, 0, "viewer");
        assert!(canvas.height() < 70.0, "{canvas} is low");
        let mut all = vec![("viewer", canvas)];
        all.extend(tools.map(|id| (id, rect_of(&replies, 0, id))));
        for (id, r) in &all {
            assert!(r.top() >= canvas.top() && r.bottom() <= canvas.bottom() + 0.5, "{id} {r} in {canvas}");
        }
        apart(&all);
    }
}

/// In the narrowest column the block's dropdown, icons and fields lie beside each other.
#[test]
fn the_block_fits_the_narrowest_column() {
    let size = [crate::layout::COLUMN_MIN / 0.3, 900.0];
    let first = ["viewer.pick", "viewer.hide", "viewer.forward", "viewer.backward", "viewer.duplicate"];
    let turns = ["viewer.turn", "viewer.mirror.left_right", "viewer.mirror.top_bottom"];
    let fields = ["viewer.delete", "viewer.name", "viewer.picture", "viewer.part", "viewer.soft"];
    let surface = [&first[..], &turns, &fields].concat();
    let shape =
        ["viewer.pick", "viewer.explode", "viewer.delete", "viewer.tag", "viewer.size.w", "viewer.size.h"];
    let more = ["viewer.repeat.cols", "viewer.repeat.rows", "viewer.every.x", "viewer.every.y"];
    let shape = [&shape[..], &more].concat();
    let mapper = ["viewer.reset", "viewer.mesh", "viewer.pick", "viewer.x", "viewer.y"];
    for (what, ids) in [
        (("ui-viewer-narrow", "/m", "viewer.surface.a"), &surface[..]),
        (("ui-viewer-narrow-shapes", "/s", "viewer.shape.0"), &shape),
        (("ui-viewer-narrow-mapper", "/m", "viewer.corner.0"), &mapper),
    ] {
        let replies = laid_out(what, size, None);
        let all: Vec<(&str, Rect)> = ids.iter().map(|id| (*id, rect_of(&replies, 0, id))).collect();
        let canvas = rect_of(&replies, 0, "viewer");
        assert!(canvas.width() < 240.0, "{canvas} is narrow");
        for (id, r) in &all {
            assert!(r.right() <= canvas.right() + 0.5 && r.width() >= 18.0, "{id} {r} in {canvas}");
        }
        apart(&all);
        assert!(rect_of(&replies, 0, "viewer.pick").width() > 49.5);
    }
}

/// A scanned region has the most icons: six beside its dropdown.
#[test]
fn six_icons_leave_room_for_the_dropdown() {
    use crate::frame::{Act, Block, pick};
    let acts: Vec<Act<'static, ()>> =
        ["a", "b", "c", "d", "e", "f"].map(|id| Act::new((), id, crate::icons::Icon::Undo, id, "")).to_vec();
    for width in [227.0, 260.0, 300.0, 400.0] {
        let mut auto = crate::automation::Registry::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, 88.0));
        let raw = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
        let draw = |ui: &mut egui::Ui| {
            let block = Block::new(ui, rect, "Region", acts.len());
            block.actions(ui, &acts, &mut auto);
            let name = ["a region with a long name".to_string()];
            block.head(ui, |ui| pick(ui, "pick", ui.available_width(), Some(0), "", &name, "", &mut auto));
        };
        egui::Context::default().run_ui(raw, draw).textures_delta.clear();
        let all: Vec<(&str, Rect)> = ["pick", "a", "b", "c", "d", "e", "f"]
            .map(|id| (id, auto.drawn(&format!("viewer.{id}")).unwrap().rect()))
            .to_vec();
        apart(&all);
        assert!(all[0].1.width() > 45.0, "{width}: {}", all[0].1);
        assert!(all[6].1.right() <= width, "{width}: {}", all[6].1);
    }
}
