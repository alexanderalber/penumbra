//! The cook time in the status bar: the smoothed pass time as a button, and on click the last
//! seconds' passes as a plot with the numbers behind them and the machine's CPU and GPU load,
//! on NVIDIA GPUs also the GPU's power, temperature, clock and what holds the clock back. Beside
//! the cook time the status bar shows the video memory share, the popup ends with the memory
//! section ([`crate::memory`]).
//!
//! While the popup is open the GPU times the nodes' work (as `cook.meter {time_gpu}` does): the
//! plot gets a line for the GPU time per pass, the numbers the GPU time and the nodes that take
//! most of it, and the status bar the GPU time beside the cook time while it is measured.

use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, PopupCloseBehavior, RectAlign, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};
use penumbra_engine::Engine;
use penumbra_engine::meter::{CookMeter, GpuSummary, WINDOW};
use penumbra_system::GpuSensors;

use crate::{automation, memory, theme};

const PLOT_SIZE: egui::Vec2 = vec2(360.0, 120.0);
const PASS: Color32 = Color32::from_gray(120);
const GPU: Color32 = theme::INFO;
/// GPU timing stays on this long after the popup was last drawn.
const GPU_HOLD: Duration = Duration::from_secs(2);
/// Nodes the popup names with the most GPU time.
const GPU_TOP: usize = 3;
/// Characters of a node path in the popup's left column.
const PATH_CHARS: usize = 16;

/// The status bar entry and its popup; `fps` is the show rate, whose frame time the plot draws
/// as its reference line.
pub fn status_with_bars(
    ui: &mut Ui,
    engine: &Engine,
    fps: f64,
    show_bars: bool,
    auto: &mut automation::Registry,
) {
    // Monospace and padded, so a cook time growing a digit does not shift everything to its
    // right.
    let text = match engine.cook_smoothed() {
        Some(ms) => format!("cook {ms:>6.2} ms"),
        None => "cook      - ms".to_string(),
    };
    let mut hint = "Time per cook pass, smoothed over about a second. Click for the last seconds, the GPU \
                    time, the load and the memory"
        .to_string();
    let mut job = LayoutJob::default();
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    job.append(&text, 0.0, TextFormat::simple(font.clone(), theme::TEXT_WEAK));
    if let Some(gpu) = gpu_entry(engine.gpu_smoothed()) {
        job.append(&gpu, font.size, TextFormat::simple(font.clone(), theme::TEXT_WEAK));
        hint = format!(
            "{hint}\n\nGPU time per pass, smoothed: the GPU running the nodes' work. Timed while the popup is open"
        );
    }
    if let Some((vram, colour)) = memory::status_text(&engine.memory()) {
        job.append(&vram, font.size, TextFormat::simple(font, colour));
        hint = format!(
            "{hint}

{}",
            memory::status_hint()
        );
    }
    let r = ui.add(egui::Button::new(job).frame_when_inactive(false)).on_hover_text(hint);
    auto.add("status.cook", r.rect, "cook time");
    let toggle = if show_bars {
        // Eclipse live cook sparkline bars (16 recent passes, newest bar highlighted in green).
        let (bars_rect, bars_r) = ui.allocate_exact_size(vec2(62.0, 18.0), Sense::click());
        if ui.is_rect_visible(bars_rect) {
            let budget = (1000.0 / if fps.is_finite() && fps > 0.0 { fps } else { 60.0 }).max(1.0);
            let n = 16usize;
            let slice = engine.recent_cook_ms(n);
            let peak = slice.iter().copied().fold(budget * 0.5, f64::max).max(1.0);
            let p = ui.painter();
            let pad = n.saturating_sub(slice.len());
            for i in 0..n {
                let x = bars_rect.left() + i as f32 * 4.0;
                let ms = i.checked_sub(pad).and_then(|j| slice.get(j).copied()).unwrap_or(0.0);
                let h = if ms > 0.0 { ((ms / peak) as f32 * 16.0).clamp(2.5, 17.0) } else { 2.0 };
                let color = if i == n - 1 && !slice.is_empty() {
                    theme::ACCENT
                } else if ms > budget {
                    theme::WARNING
                } else {
                    theme::TEXT_WEAK.gamma_multiply(if ms > 0.0 { 0.85 } else { 0.25 })
                };
                let bar = egui::Rect::from_min_size(pos2(x, bars_rect.bottom() - h), vec2(2.5, h));
                p.rect_filled(bar, egui::CornerRadius::same(1), color);
            }
        }
        r.union(bars_r)
    } else {
        r
    };
    egui::Popup::from_toggle_button_response(&toggle)
        .align(RectAlign::TOP_START)
        .gap(4.0)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| details(ui, engine, fps, auto));
}

fn details(ui: &mut Ui, engine: &Engine, fps: f64, auto: &mut automation::Registry) {
    // Timestamp queries cost CPU time per command encoder, so they run only while someone looks.
    engine.keep_gpu_timing(GPU_HOLD);
    let now = Instant::now();
    let meter = engine.cook_meter();
    let load = engine.load().latest();
    let s = meter.summary(now);
    let gpu = meter.gpu_summary(now);
    ui.set_width(PLOT_SIZE.x);
    let fps = if fps.is_finite() && fps > 0.0 { fps } else { 60.0 };
    let r = plot(ui, &meter, s.high_ms.max(gpu.high_ms.unwrap_or(0.0)), 1000.0 / fps, now);
    auto.add("cook.plot", r.rect, "cook time plot");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.label(RichText::new("\u{2014} each pass").color(PASS).small());
        ui.label(RichText::new("\u{2014} smoothed (1 s)").color(theme::ACCENT).small());
        if gpu.passes > 0 {
            ui.label(RichText::new("\u{2014} GPU (1 s)").color(GPU).small());
        }
        ui.label(RichText::new(format!("- - {}", fps_label(fps))).color(theme::WARNING).small());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("last {:.0} s", WINDOW.as_secs_f64())).color(theme::TEXT_WEAK).small(),
            );
        });
    });
    ui.add_space(4.0);
    let ms = |v: f64| if s.passes > 0 { format!("{v:.2} ms") } else { "-".to_string() };
    let percent = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:.0} %"));
    let rows = [
        ("last pass", ms(s.last_ms), "The newest cook pass"),
        (
            "smoothed",
            ms(s.smoothed_ms),
            "First-order lag with a time constant of 1 s (the status bar's number)",
        ),
        ("median", ms(s.median_ms), "Half the passes of the last 8 s were faster"),
        ("1 % high", ms(s.high_ms), "One pass in a hundred of the last 8 s was slower (99th percentile)"),
        ("slowest", ms(s.max_ms), "The slowest pass of the last 8 s"),
        (
            "cook thread",
            if s.passes > 0 { format!("{:.0} % busy", s.busy * 100.0) } else { "-".to_string() },
            "Share of the last 8 s the cook thread spent in passes. Near 100 % the cook thread cannot \
             keep up, even when the CPU as a whole looks idle",
        ),
    ];
    let gpu_rows = gpu_rows(&gpu, &engine.gpu_top(GPU_TOP));
    let load_rows = [
        ("CPU", percent(load.cpu), "All cores of the machine, every process (as Task Manager)"),
        (
            "GPU",
            percent(load.gpu),
            "The busiest GPU engine, every process (as Task Manager). Cook passes only queue GPU \
             work: a slow GPU shows here, not in the pass times",
        ),
    ];
    let grid = egui::Grid::new("cook_numbers").num_columns(2).min_col_width(memory::NAME_WIDTH);
    grid.spacing(vec2(16.0, 2.0)).show(ui, |ui| {
        for (name, value, hint) in rows {
            ui.label(RichText::new(name).color(theme::TEXT_WEAK)).on_hover_text(hint);
            ui.label(RichText::new(value).monospace());
            ui.end_row();
        }
        for (name, value, hint) in gpu_rows {
            ui.label(RichText::new(name).color(theme::TEXT_WEAK)).on_hover_text(hint);
            ui.label(RichText::new(value).monospace());
            ui.end_row();
        }
        for (name, value, hint) in load_rows {
            ui.label(RichText::new(name).color(theme::TEXT_WEAK)).on_hover_text(hint);
            ui.label(RichText::new(value).monospace());
            ui.end_row();
        }
        for (name, value, hint) in load.nvidia.as_ref().map(sensor_rows).unwrap_or_default() {
            ui.label(RichText::new(name).color(theme::TEXT_WEAK)).on_hover_text(hint);
            ui.label(RichText::new(value).monospace());
            ui.end_row();
        }
    });
    if let Some(e) = &load.error {
        ui.label(RichText::new(e).color(theme::TEXT_WEAK).small());
    }
    if let Some(n) = load.nvidia.as_ref().filter(|n| !n.matched) {
        ui.label(
            RichText::new(format!("GPU sensors: {} (not found as the adapter penumbra renders on)", n.name))
                .color(theme::TEXT_WEAK)
                .small(),
        );
    }
    let view = engine.view();
    let held = view.status.values().map(|s| s.gpu_bytes).filter(|b| *b > 0);
    let nodes = held.fold((0, 0), |(sum, n), b| (sum + b, n + 1));
    memory::section(ui, &engine.memory(), nodes, PLOT_SIZE.x, auto);
}

/// The status bar's GPU part: the smoothed GPU time per pass while the meter has one, else
/// nothing (never a 0 that was not measured).
fn gpu_entry(smoothed: Option<f64>) -> Option<String> {
    smoothed.map(|ms| format!("gpu {ms:>6.2} ms"))
}

/// The popup's GPU rows: the GPU time per pass and its 1 % high, then the nodes with the most
/// (`top`: path, kind, ms). No row without a GPU; one saying so where the GPU cannot time.
fn gpu_rows(s: &GpuSummary, top: &[(String, String, f64)]) -> Vec<(String, String, String)> {
    let mut rows = Vec::new();
    let time = "GPU time per pass, smoothed over about a second: the GPU running the nodes' work, summed \
                over the nodes. Timed while this popup is open. Thumbnails, outputs and the editor's own \
                drawing are not counted";
    match (s.state, s.smoothed_ms) {
        ("no GPU", _) => return rows,
        ("unsupported", _) => {
            rows.push((
                "GPU time".to_string(),
                "unsupported".to_string(),
                "This GPU cannot time its work: it lacks timestamp queries inside command encoders"
                    .to_string(),
            ));
            return rows;
        }
        (_, None) => rows.push(("GPU time".to_string(), "measuring".to_string(), time.to_string())),
        (_, Some(ms)) => rows.push(("GPU time".to_string(), format!("{ms:.2} ms"), time.to_string())),
    }
    if let Some(high) = s.high_ms {
        rows.push((
            "GPU 1 % high".to_string(),
            format!("{high:.2} ms"),
            "One timed pass in a hundred of the last 8 s took the GPU longer".to_string(),
        ));
    }
    for (path, kind, ms) in top {
        rows.push((
            short_path(path, PATH_CHARS),
            format!("{ms:.2} ms"),
            format!("{path} ({kind}): GPU time per pass"),
        ));
    }
    rows
}

/// A node path of at most `max` characters: a longer one keeps its end behind an ellipsis.
fn short_path(path: &str, max: usize) -> String {
    let n = path.chars().count();
    if n <= max {
        return path.to_string();
    }
    let tail: String = path.chars().skip(n + 1 - max.max(1)).collect();
    format!("\u{2026}{tail}")
}

/// The NVIDIA GPU's rows; a value the GPU did not report gets no row.
fn sensor_rows(n: &GpuSensors) -> Vec<(&'static str, String, String)> {
    let mut rows = Vec::new();
    let power = match (n.power_w, n.power_limit_w) {
        (Some(w), Some(limit)) => Some(format!("{w:.0} / {limit:.0} W")),
        (Some(w), None) => Some(format!("{w:.0} W")),
        _ => None,
    };
    if let Some(power) = power {
        rows.push((
            "GPU power",
            power,
            format!("{}: power draw and the limit the driver holds it to", n.name),
        ));
    }
    if let Some(t) = n.temperature_c {
        rows.push(("GPU temp", format!("{t} \u{b0}C"), format!("{}: the GPU die", n.name)));
    }
    if let Some(mhz) = n.clock_mhz {
        rows.push(("GPU clock", format!("{mhz} MHz"), format!("{}: graphics clock", n.name)));
    }
    if let Some(reasons) = &n.limited_by {
        rows.push((
            "GPU held by",
            if reasons.is_empty() { "nothing".to_string() } else { reasons.join(", ") },
            format!(
                "{}: what keeps the clock below its maximum right now. \"idle\" is normal without \
                 work; \"power cap\" or \"thermal\" under load mean the GPU runs as fast as its \
                 power limit or cooling allows",
                n.name
            ),
        ));
    }
    rows
}

/// The passes of the last [`WINDOW`], newest on the right, with one frame at the show rate
/// (`frame_ms`) as a dashed line, and the smoothed GPU time of the timed passes. The
/// scale reaches the 1 % high, not the slowest pass: one hitch (a shader compiling) would
/// otherwise flatten everything else; passes above it are cut off at the top.
fn plot(ui: &mut Ui, meter: &CookMeter, high_ms: f64, frame_ms: f64, now: Instant) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(PLOT_SIZE, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let highest = meter
        .samples(now)
        .chain(meter.gpu_samples(now))
        .map(|s| s.smoothed)
        .fold(frame_ms.max(high_ms), f64::max);
    let top = scale(highest * 1.15);
    let window = WINDOW.as_secs_f64();
    let point = |at: Instant, ms: f64| {
        let ago = now.saturating_duration_since(at).as_secs_f64();
        let x = rect.right() - (ago / window) as f32 * rect.width();
        let y = rect.bottom() - (ms / top).min(1.0) as f32 * rect.height();
        pos2(x, y)
    };
    let passes: Vec<_> = meter.samples(now).map(|s| point(s.at, s.ms)).collect();
    let smoothed: Vec<_> = meter.samples(now).map(|s| point(s.at, s.smoothed)).collect();
    let gpu: Vec<_> = meter.gpu_samples(now).map(|s| point(s.at, s.smoothed)).collect();
    painter.add(Shape::line(passes, Stroke::new(1.0, PASS)));
    painter.add(Shape::line(gpu, Stroke::new(1.5, GPU)));
    painter.add(Shape::line(smoothed, Stroke::new(1.5, theme::ACCENT)));
    let y = rect.bottom() - (frame_ms / top) as f32 * rect.height();
    painter.extend(Shape::dashed_line(
        &[pos2(rect.left(), y), pos2(rect.right(), y)],
        Stroke::new(1.0, theme::WARNING),
        6.0,
        4.0,
    ));
    painter.text(
        rect.left_top() + vec2(4.0, 2.0),
        egui::Align2::LEFT_TOP,
        format!("{top} ms"),
        egui::FontId::monospace(10.0),
        theme::TEXT_WEAK,
    );
    r
}

/// A rate for the legend: whole rates without decimals, others (29.97) with two.
fn fps_label(fps: f64) -> String {
    if (fps - fps.round()).abs() < 0.005 { format!("{fps:.0} fps") } else { format!("{fps:.2} fps") }
}

/// The plot's top: the next round number of milliseconds at or above `ms`.
fn scale(ms: f64) -> f64 {
    let mut decade = 1.0;
    loop {
        for step in [1.0, 2.0, 2.5, 5.0] {
            if step * decade >= ms || decade >= 1e6 {
                return step * decade;
            }
        }
        decade *= 10.0;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_scale_rounds_up() {
        assert_eq!(super::scale(19.2), 20.0);
        assert_eq!(super::scale(20.5), 25.0);
        assert_eq!(super::scale(26.0), 50.0);
        assert_eq!(super::scale(130.0), 200.0);
    }

    #[test]
    fn gpu_time_shows_only_what_was_measured() {
        use penumbra_engine::meter::GpuSummary;
        assert_eq!(super::gpu_entry(None), None);
        assert_eq!(super::gpu_entry(Some(12.987)).as_deref(), Some("gpu  12.99 ms"));
        let names = |rows: Vec<(String, String, String)>| -> Vec<(String, String)> {
            rows.into_iter().map(|(n, v, _)| (n, v)).collect()
        };
        let no_gpu = GpuSummary { state: "no GPU", ..Default::default() };
        assert!(super::gpu_rows(&no_gpu, &[]).is_empty());
        // A GPU that cannot time says so, and never shows a time.
        let apple = GpuSummary { state: "unsupported", ..Default::default() };
        assert_eq!(names(super::gpu_rows(&apple, &[])), [("GPU time".into(), "unsupported".into())]);
        let starting = GpuSummary { state: "on", ..Default::default() };
        assert_eq!(names(super::gpu_rows(&starting, &[])), [("GPU time".into(), "measuring".into())]);
        let on = GpuSummary {
            state: "on",
            passes: 400,
            smoothed_ms: Some(13.04),
            high_ms: Some(14.5),
            ..Default::default()
        };
        let top = [("/morph".to_string(), "tex.shader".to_string(), 12.6)];
        assert_eq!(
            names(super::gpu_rows(&on, &top)),
            [
                ("GPU time".into(), "13.04 ms".into()),
                ("GPU 1 % high".into(), "14.50 ms".into()),
                ("/morph".into(), "12.60 ms".into())
            ]
        );
    }

    #[test]
    fn a_long_path_keeps_its_end() {
        assert_eq!(super::short_path("/morph", 16), "/morph");
        assert_eq!(super::short_path("/scene/inner/deep/blur", 10), "\u{2026}deep/blur");
        assert_eq!(super::short_path("/scene/inner/deep/blur", 10).chars().count(), 10);
    }

    #[test]
    fn the_legend_names_the_rate() {
        assert_eq!(super::fps_label(50.0), "50 fps");
        assert_eq!(super::fps_label(60.0), "60 fps");
        assert_eq!(super::fps_label(30000.0 / 1001.0), "29.97 fps");
    }
}
