//! The editor's look ("Eclipse": near-black panels, one green accent, pastel families): colours,
//! font and small glyphs shared by the panels.

use egui::{Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};
use penumbra_graph::DataKind;

pub const TEXT: Color32 = Color32::from_rgb(238, 244, 239);
pub const TEXT_WEAK: Color32 = Color32::from_rgb(152, 162, 156);
/// The label of a param that does nothing at the moment: dimmer than [`TEXT_WEAK`], still
/// readable on the panel.
pub const TEXT_IDLE: Color32 = Color32::from_rgb(124, 133, 128);
pub const ACCENT: Color32 = Color32::from_rgb(77, 255, 138);
/// The accent as a text colour on [`ACCENT_SOFT`].
const ACCENT_HOT: Color32 = Color32::from_rgb(141, 255, 180);
/// Behind what is selected: the accent at 15 % on a panel.
const ACCENT_SOFT: Color32 = Color32::from_rgb(34, 63, 48);
/// What is neither good nor bad, where the green accent would read as "good" or meet another green.
pub const INFO: Color32 = Color32::from_rgb(131, 188, 248);
/// Claude's colour: the editing-mode tint, its change-log entries, nodes it just touched.
pub const CLAUDE: Color32 = Color32::from_rgb(131, 188, 248);
pub const FILE: Color32 = Color32::from_rgb(90, 200, 180);
/// Components' turquoise: their header, and a param that takes its value from its component
/// (its row, the link above the node).
pub const COMPONENT: Color32 = Color32::from_rgb(130, 217, 212);
pub const ERROR: Color32 = Color32::from_rgb(247, 133, 123);
pub const WARNING: Color32 = Color32::from_rgb(244, 198, 120);
/// A single channel's value bar while the value is negative.
pub const NEGATIVE: Color32 = Color32::from_rgb(225, 95, 85);

/// Panels, and wells sunk into them (text fields, plots).
const PANEL: Color32 = Color32::from_rgb(27, 30, 33);
const WELL: Color32 = Color32::from_rgb(22, 24, 27);
/// Buttons and fields, the same under the pointer, and the edge around both.
const RAISED: Color32 = Color32::from_rgb(45, 48, 50);
const HOVER: Color32 = Color32::from_rgb(59, 61, 64);
const EDGE: Color32 = Color32::from_rgb(61, 64, 66);

/// Editor background while the user edits (near black) and while Claude edits (dark blue).
pub const BG_USER: Color32 = Color32::from_rgb(24, 25, 27);
pub const BG_CLAUDE: Color32 = Color32::from_rgb(18, 30, 58);

/// How long the window takes to turn blue when Claude takes the turn, and back when it ends.
pub const FADE_SECONDS: f32 = 0.5;

/// `a` at 0, `b` at 1, in between on the way.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

/// Inter for all proportional text; egui's own fonts stay behind it for the glyphs it lacks.
pub fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let inter = egui::FontData::from_static(effectcraft_text::fonts::INTER_REGULAR);
    fonts.font_data.insert("Inter".into(), inter.into());
    fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "Inter".into());
    fonts
}

/// The look while the user edits.
fn eclipse() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0, EDGE);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = WELL;
    v.code.bg_color = RAISED;
    v.weak_text_color = Some(TEXT_WEAK);
    v.hyperlink_color = ACCENT_HOT;
    v.warn_fg_color = WARNING;
    v.error_fg_color = ERROR;
    v.selection.bg_fill = ACCENT_SOFT;
    v.selection.stroke = Stroke::new(1.0, ACCENT_HOT);
    let w = &mut v.widgets;
    for (w, fill, edge, text) in [
        (&mut w.noninteractive, PANEL, EDGE, Color32::from_rgb(182, 193, 185)),
        (&mut w.inactive, RAISED, EDGE, TEXT),
        (&mut w.hovered, HOVER, TEXT_IDLE, Color32::WHITE),
        (&mut w.active, HOVER, ACCENT, Color32::WHITE),
        (&mut w.open, HOVER, EDGE, TEXT),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, edge);
        w.fg_stroke.color = text;
    }
    v
}

/// The whole window's look: [`eclipse`] while the user edits (`claude` 0), the same turned
/// dark blue while Claude edits (`claude` 1), so the mode reads as a global theme switch (every
/// panel, not only the editor). Values in between are the fade from one to the other. Widgets
/// stay usable to look at; editing ones are disabled by the panels.
pub fn visuals(claude: f32) -> egui::Visuals {
    let mut v = eclipse();
    if claude <= 0.0 {
        return v;
    }
    // Every near-grey of the theme moved towards blue, keeping its brightness order.
    let blue = |g: Color32| {
        let l = f32::from(g.r());
        let c = |k: f32| (l * k).round().clamp(0.0, 255.0) as u8;
        let full = Color32::from_rgba_premultiplied(c(0.62), c(0.95), c(1.75).max(g.r()), g.a());
        mix(g, full, claude)
    };
    v.panel_fill = blue(v.panel_fill);
    v.window_fill = blue(v.window_fill);
    v.extreme_bg_color = blue(v.extreme_bg_color);
    v.faint_bg_color = blue(v.faint_bg_color);
    v.code.bg_color = blue(v.code.bg_color);
    v.window_stroke.color = blue(v.window_stroke.color);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.bg_fill = blue(w.bg_fill);
        w.weak_bg_fill = blue(w.weak_bg_fill);
        w.bg_stroke.color = blue(w.bg_stroke.color);
    }
    v
}

/// Background of picture areas (viewer) and of the canvas, from the user's (0) to Claude's (1).
pub fn picture_bg(claude: f32) -> Color32 {
    mix(Color32::from_rgb(17, 18, 20), Color32::from_rgb(10, 16, 32), claude)
}

/// The editor's background, from the user's (0) to Claude's (1).
pub fn editor_bg(claude: f32) -> Color32 {
    mix(BG_USER, BG_CLAUDE, claude)
}

/// How long nodes touched by Claude or the file stay outlined.
pub const RECENT_SECONDS: f32 = 8.0;

/// A data kind as the project file and the docs name it.
pub fn kind_name(kind: DataKind) -> &'static str {
    match kind {
        DataKind::Tex => "tex",
        DataKind::Chan => "chan",
        DataKind::Table => "table",
        DataKind::Geo => "geo",
        DataKind::Mat => "mat",
        DataKind::Light => "light",
        DataKind::View => "view",
        DataKind::Audio => "audio",
        DataKind::Vol => "vol",
        DataKind::Bodies => "bodies",
        DataKind::Pts => "pts",
    }
}

pub fn kind_color(kind: DataKind) -> Color32 {
    match kind {
        DataKind::Tex => Color32::from_rgb(211, 186, 245),
        DataKind::Chan => Color32::from_rgb(195, 229, 162),
        DataKind::Table => Color32::from_rgb(165, 201, 255),
        DataKind::Geo => Color32::from_rgb(239, 188, 141),
        DataKind::Mat => Color32::from_rgb(244, 177, 204),
        DataKind::Light => Color32::from_rgb(232, 216, 151),
        DataKind::View => Color32::from_rgb(193, 198, 223),
        // Cyan: between table's blue and the components' turquoise, away from chan's green, since
        // audio and channels sit side by side most.
        DataKind::Audio => Color32::from_rgb(131, 214, 233),
        // Smoke grey with a blue cast: apart from view's lighter grey and the other hues.
        DataKind::Vol => Color32::from_rgb(164, 188, 203),
        // Coral: away from geo's orange and mat's pink, the two kinds its nodes sit between.
        DataKind::Bodies => Color32::from_rgb(249, 180, 162),
        // Mint: between chan's green and audio's cyan.
        DataKind::Pts => Color32::from_rgb(139, 218, 194),
    }
}

/// Colour of channel `i` in curves and lists: the family's green first, then distinct hues.
pub fn channel_color(i: usize) -> Color32 {
    const COLORS: [Color32; 6] = [
        Color32::from_rgb(195, 229, 162),
        Color32::from_rgb(239, 188, 141),
        Color32::from_rgb(165, 201, 255),
        Color32::from_rgb(244, 177, 204),
        Color32::from_rgb(232, 216, 151),
        Color32::from_rgb(211, 186, 245),
    ];
    COLORS.get(i % COLORS.len()).copied().unwrap_or(Color32::WHITE)
}

/// The colours of the audio meters (the viewer's and the analysis' `meters` output alike).
pub fn meters_palette() -> penumbra_ops::meters::Palette {
    penumbra_ops::meters::Palette {
        text: TEXT.to_array(),
        text_weak: TEXT_WEAK.to_array(),
        accent: ACCENT.to_array(),
        warning: WARNING.to_array(),
        error: ERROR.to_array(),
        channels: [0, 1, 2, 3].map(|i| channel_color(i).to_array()),
    }
}

/// Header colour of a node family (`tex`, `chan`, ...).
pub fn family_color(family: &str) -> Color32 {
    let c = match family {
        "tex" => kind_color(DataKind::Tex),
        "chan" => kind_color(DataKind::Chan),
        "table" => kind_color(DataKind::Table),
        "geo" => kind_color(DataKind::Geo),
        "mat" => kind_color(DataKind::Mat),
        "light" => kind_color(DataKind::Light),
        "view" => kind_color(DataKind::View),
        "audio" => kind_color(DataKind::Audio),
        "vol" => kind_color(DataKind::Vol),
        "physics" => kind_color(DataKind::Bodies),
        "pts" => kind_color(DataKind::Pts),
        // Scripts output channels and tables: neither family's colour, Python's yellow.
        "script" => Color32::from_rgb(218, 221, 155),
        // Components hold nodes of every family: a colour of their own, turquoise, away from
        // tex's violet (the two looked alike).
        // The library tab of the add dialog holds component files: their colour.
        "comp" | "library" => COMPONENT,
        // Notes: the sand of the names in them.
        "ui" => Color32::from_rgb(231, 193, 136),
        _ => Color32::from_gray(120),
    };
    // Pastel, so white text on it needs the dark body behind to show through.
    c.gamma_multiply(0.38)
}

/// The plate behind the viewer's block of fields: a little lighter than the panel it lies on.
pub const VIEWER_BLOCK: Color32 = Color32::from_rgba_premultiplied(9, 9, 9, 9);
/// The line around a picture being edited, so what is dragged outside shows where it is cut off.
pub const PICTURE_EDGE: Color32 = Color32::from_rgba_premultiplied(60, 60, 60, 60);

/// Handles and lines of a mapping over the picture.
pub fn handle(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 200, 80, alpha)
}

/// A note's box on the canvas: slightly transparent, so the grid and wires show through.
pub const NOTE_FILL: Color32 = Color32::from_rgba_premultiplied(33, 36, 40, 225);
/// A name in backticks in a note's text.
pub const NOTE_NAME: Color32 = Color32::from_rgb(231, 193, 136);
/// A note's edge.
pub const NOTE_EDGE: Color32 = EDGE;

/// A node body that costs nothing, and what the half-transparent header colour lies on.
pub const NODE_BODY: Color32 = Color32::from_rgb(35, 39, 43);

/// Node body colour for a cook load (share of the recent time spent cooking): neutral when cheap,
/// towards red as a node takes half a frame or more.
pub fn load_tint(load: f64) -> Color32 {
    let base = NODE_BODY;
    let hot = Color32::from_rgb(130, 40, 36);
    let t = if load.is_finite() { (load / 0.5).clamp(0.0, 1.0) as f32 } else { 1.0 };
    // Below about 2 % of the time nothing shows, so ordinary nodes stay calm.
    let t = ((t - 0.04) / 0.96).max(0.0).sqrt();
    lerp(base, hot, t)
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix =
        |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// A checkerboard behind pictures, so transparency is visible.
pub fn checker(painter: &egui::Painter, rect: Rect, zoom: f32) {
    painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_gray(60));
    let cell = (8.0 * zoom).max(4.0);
    let cols = (rect.width() / cell).ceil() as i32;
    let rows = (rect.height() / cell).ceil() as i32;
    if cols * rows > 4096 {
        return;
    }
    for y in 0..rows {
        for x in 0..cols {
            if (x + y) % 2 == 0 {
                continue;
            }
            let min = rect.min + vec2(x as f32 * cell, y as f32 * cell);
            let r = Rect::from_min_size(min, vec2(cell, cell)).intersect(rect);
            painter.rect_filled(r, CornerRadius::ZERO, Color32::from_gray(80));
        }
    }
}

/// A small padlock centred at `c`.
pub fn lock_glyph(painter: &egui::Painter, c: Pos2, zoom: f32) {
    let body = Rect::from_center_size(c + vec2(0.0, 2.0 * zoom), vec2(9.0 * zoom, 7.0 * zoom));
    painter.rect_filled(body, CornerRadius::same(1), Color32::WHITE);
    let shackle = Rect::from_center_size(pos2(c.x, c.y - 2.5 * zoom), vec2(6.0 * zoom, 7.0 * zoom));
    painter.rect_stroke(
        shackle,
        CornerRadius::same(3),
        Stroke::new(1.5 * zoom, Color32::WHITE),
        StrokeKind::Middle,
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_meters_texture_has_the_ui_colours() {
        // The analysis' meters output draws outside the UI with the standard set; it must not drift.
        assert_eq!(super::meters_palette(), penumbra_ops::meters::Palette::STANDARD);
    }
}
