//! The "add node" dialog, after TouchDesigner's OP Create Dialog: a search field on top, a row
//! of tabs below it, all types of the active tab in columns (each family from a new column in
//! its colour, alphabetical, top to bottom, then the next column), and one line about the type
//! under the pointer at the bottom. A pointer that stays on a type shows all there is to say
//! about it beside it ([`DETAIL_AFTER`]). Most tabs hold one family or a few small ones (nine tabs
//! were too many); the colours tell them apart, and a heading over each family's columns says
//! what it holds, since the colours alone left one guessing which block was which.
//!
//! Two tabs hold a topic instead, `mapping` and `simulations` ([`TOPICS`]): node types of any
//! family that serve it, and the component files whose `shelf` names it. Each type has one tab:
//! a type a topic takes is not in its family's tab, so `tex.scan` is under `mapping` and
//! nowhere else. The search finds it from every tab.
//!
//! Within a family the common types come first, the family's component ports after them behind a
//! line. The live inputs (`in`) and the scan workflow (`scan and shapes`) follow in columns of
//! their own under a heading ([`penumbra_graph::Block`]), so the types placed by hand every day
//! are not spread out between them. The content library has a tab of its own, `library`, in the
//! components' colour. It shows one shelf at a time, because nobody reads through dozens of
//! names. The shelves come from the components' own `shelf` param, one or two levels; a first
//! level that names a topic sends the component to that topic's tab instead. The user's and the
//! project's components are all on `mine` as well. At the right edge
//! the tab shows the picture of the component under the pointer, if it has one, and the foot its
//! `about` line.
//!
//! Typing does not hide types: those whose name does not contain the text are greyed out, so
//! the grid keeps its shape and the eye its places. Spaces, underscores and dots do not count.
//! The library tab is the exception: there typing shows the matches of all shelves in one list,
//! found by name, shelf or `about` line, since greying one shelf would not find the others.
//! A type is also found by a tag that starts with the text: a TouchDesigner name (`chop to`
//! finds `tex.from_chan`) or a file name extension it reads (`fbx` finds `geo.file`). The
//! summary names the tag. Families with a match are marked in their tab (bright text, a bar
//! underneath), the others dimmed. Enter takes the first match of the active tab: the type
//! named exactly so, then one whose name starts with the text, then any other found by its
//! name, then one found by a tag. Tab switches to the next tab, Shift+Tab to the one before;
//! while searching, both pass over tabs without a match. A TouchDesigner family word at the
//! start or end of the text (`noise top`, `lfo chop`, `particle pop`) opens the first tab with a
//! match in that family: the family's own tab when it has one, else a topic's. When the whole
//! text finds nothing, the word also narrows the search: that family alone, the rest of the
//! text. When the whole text finds something (`particle pop` is a tag of `pts.particles`), every
//! family is searched and the word only picks the tab. A word whose family has no match keeps
//! the active tab if that tab has a match, else opens the first tab with one: `chop to` is a tag
//! of `tex.from_chan`, and no chan type matches. A text without a family word never switches the
//! tab.
//! The dialog has one size for all tabs ([`Room`]), and so one place: near the edge of the window a
//! size per tab moved the tabs away from under the pointer. The columns of a
//! tab are as wide as its longest name, and the dialog is as low as its widest tab allows: the
//! others share their types out over the room that tab takes anyway.
//! Escape or a click outside closes. Opened by double-click on empty canvas or Tab in the
//! editor, on the tab of the selected node's type, and by "Replace node..." in the node menu,
//! where choosing replaces that node.
//!
//! The component ports (`tex.in`, `chan.out`, ...) are greyed out and cannot be chosen at the
//! top level of the project: there they have no component whose sockets they would be.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{
    Align2, Color32, CornerRadius, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use penumbra_graph::{Block, NodeTypes};

use crate::icons::{self, Icon};
use crate::{automation, theme};

/// Families always offered, by tab and in this order, even before they have node types; the
/// tabs by topic follow, then `library`, then other families found in the registry,
/// alphabetically, one tab each.
const GROUPS: [&[&str]; 8] = [
    &["tex"],
    &["chan"],
    &["audio"],
    &["table"],
    &["pts"],
    &["geo", "mat", "light", "view"],
    &["out"],
    &["script", "comp", "ui"],
];
/// The tabs by topic: the node types each holds, a whole family by its bare name. A type here
/// leaves its family's tab. The families appear in the tab in the order they first come here.
/// Component files join a topic's tab when the first level of their `shelf` is its name.
///
/// `mapping` holds what setting up projectors and screens needs: the mappers, the scan and what
/// draws on its result. Both projectors stay in their family: `out.projector` is the output most projects
/// use, mapped or not, and `light.projector` is looked for beside the other lights. General
/// tools that mapping also uses (`tex.remap`, `tex.transform`, `tex.primitive`, `view.camera`,
/// `mat.occluder`) stay in their family too, where TouchDesigner users look for them.
/// `simulations` holds the types that simulate something over time. `vol` holds only the smoke's
/// volumes, so it goes whole. So does `physics`, the bodies that fall and collide, with the
/// ports and the null of its groups of bodies.
/// Building blocks that are general tools (`tex.feedback`,
/// `chan.feedback`, `tex.scatter`, `tex.optical_flow`) stay in their family.
pub const TOPICS: [(&str, &[&str]); 2] = [
    (
        "mapping",
        &[
            "tex.mapper",
            "tex.surface_mapper",
            "tex.blend_weight",
            "tex.face_content",
            "tex.scan",
            "tex.scan_pattern",
            "tex.shape_content",
            "tex.shapes",
            "view.screen_mapper",
        ],
    ),
    (
        "simulations",
        &["tex.fluid", "tex.liquid", "tex.liquid_emitter", "tex.render_volume", "vol", "physics"],
    ),
];
/// The tab of the component files on offer: penumbra's library, the user's and the project's
/// `components/`. Not a family of node types; it takes the colour of `comp`.
pub const LIBRARY: &str = "library";
/// Names of the tabs holding several families, by their first family; a tab of one family is named
/// by it.
const NAMES: [(&str, &str); 2] = [("geo", "render"), ("script", "system")];
/// What a tab by topic says where that is not the topic itself: a long name costs the dialog width.
const TOPIC_NAMES: [(&str, &str); 1] = [("simulations", "simulate")];
/// The headings over the families of a shared tab; a family missing here is headed by its name.
const HEADINGS: [(&str, &str); 15] = [
    ("tex", "pictures"),
    ("chan", "channels"),
    ("audio", "sound"),
    ("table", "tables"),
    ("pts", "points"),
    ("out", "outputs"),
    (LIBRARY, "components"),
    ("geo", "geometry"),
    ("mat", "materials"),
    ("light", "lights"),
    ("view", "cameras"),
    ("vol", "volumes"),
    ("script", "scripts"),
    ("comp", "components"),
    ("ui", "notes"),
];
/// Height of the heading row.
const HEADING: f32 = 18.0;
/// Most types per column. The widest tab needs so many columns with it; [`Room`] then takes as few
/// rows as fit into those.
const ROWS: usize = 12;
/// Height of a type in the grid.
const CELL: f32 = 22.0;
/// Room beside the name in a cell, both sides and the seam to the next column together.
const CELL_PAD: f32 = 16.0;
/// Widest column. A longer name is cut off; the foot shows it whole.
const MAX_CELL: f32 = 180.0;
/// Font size of the names in the grid, of a heading and of a component file's place.
const NAME_TEXT: f32 = 14.0;
const HEADING_TEXT: f32 = 13.0;
const PLACE_TEXT: f32 = 11.0;
const MIN_WIDTH: f32 = 600.0;
/// The shelf of everything that is the user's or the project's, whatever its own shelf says.
const MINE: &str = "mine";
/// The shelf of components that name none, and of those beside a second level.
const OTHER: &str = "other";
/// Height of a row of shelves.
const SHELF_ROW: f32 = 22.0;
/// Largest room for a component's picture, at the right edge of the library tab.
const PICTURE: egui::Vec2 = vec2(288.0, 162.0);
/// The width the picture has at least; the columns get the rest.
const PICTURE_LEAST: f32 = 192.0;
/// Room between the grid and the picture.
const PICTURE_GAP: f32 = 8.0;
/// How long the pointer stays on a type until the details show, in seconds.
const DETAIL_AFTER: f64 = 2.0;
const DETAIL_WIDTH: f32 = 380.0;
/// Fewest characters that pass for a short text: the foot does not shorten to less.
const SHORT_LEAST: usize = 24;
/// Fewest characters the search looks for in shelves and `about` lines: shorter ones match
/// nearly every line.
const TEXT_SEARCH_MIN: usize = 3;
/// Largest preview file read.
const MAX_PREVIEW_BYTES: u64 = 16 << 20;
/// Largest preview side decoded.
const MAX_PREVIEW_SIDE: u32 = 8192;
/// Most memory a preview may take while it is decoded.
const MAX_PREVIEW_ALLOC: u64 = 256 << 20;

pub struct AddDialog {
    /// Where the node goes, in graph units.
    pub at: Pos2,
    /// Where the dialog opens, in points.
    screen: Pos2,
    filter: String,
    focus: bool,
    /// The key of the active tab ([`Tab::key`]); the editor opens the next dialog on it. A node
    /// type or a family given to [`AddDialog::new`] stands for its tab until the first frame.
    pub tab: String,
    /// What choosing does, beside the search field, when it is not adding a node ("replace
    /// noise1 with").
    pub title: Option<String>,
    /// Whether the node goes into a component, where the component ports can be chosen.
    pub in_component: bool,
    /// The shelf of the library tab; the editor opens the next dialog on it.
    pub shelf: ShelfChoice,
    /// The pictures shown so far by component name; `None` for one that has no usable picture.
    previews: BTreeMap<String, Option<egui::TextureHandle>>,
    /// The search text whose family word last opened a tab.
    jumped: String,
    /// The type under the pointer and since when, by egui's clock.
    hover: Option<(String, f64)>,
}

/// Which shelf the library tab shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShelfChoice {
    pub top: String,
    /// The second level shown last, by first level.
    pub sub: BTreeMap<String, String>,
}

/// A first-level shelf: its name, how many components stand on it and its second level, each
/// with its count. Empty when nothing on it names a second level.
#[derive(Clone, Debug, PartialEq)]
struct Shelf {
    name: String,
    count: usize,
    subs: Vec<(String, usize)>,
}

/// The one or two levels of a `shelf` text. Further levels are ignored.
fn levels(shelf: &str) -> (Option<&str>, Option<&str>) {
    let mut parts = shelf.split('/').map(str::trim).filter(|p| !p.is_empty());
    let top = parts.next();
    (top, parts.next())
}

/// The shelves `o` stands on: its own, and for anything not shipped also `mine`, where its own
/// first level is the second level.
fn places_of(o: &Offered) -> Vec<(&str, Option<&str>)> {
    let (top, sub) = levels(&o.shelf);
    if o.place == "penumbra" {
        return vec![(top.unwrap_or(OTHER), sub)];
    }
    let mut places = vec![(MINE, top)];
    if let Some(top) = top {
        places.push((top, sub));
    }
    places
}

/// The shelves of `library`: `mine` first, `other` last, the rest by name.
fn shelves(library: &[Offered]) -> Vec<Shelf> {
    let mut found: BTreeMap<&str, (usize, BTreeMap<Option<&str>, usize>)> = BTreeMap::new();
    for o in library {
        for (top, sub) in places_of(o) {
            let shelf = found.entry(top).or_default();
            shelf.0 += 1;
            *shelf.1.entry(sub).or_default() += 1;
        }
    }
    let mut out: Vec<Shelf> = found
        .into_iter()
        .map(|(name, (count, by_sub))| {
            let loose = by_sub.get(&None).copied().unwrap_or(0);
            let mut subs: Vec<(String, usize)> =
                by_sub.iter().filter_map(|(s, n)| Some(((*s)?.to_string(), *n))).collect();
            if !subs.is_empty() && loose > 0 {
                subs.push((OTHER.to_string(), loose));
            }
            Shelf { name: name.to_string(), count, subs }
        })
        .collect();
    let rank = |name: &str| match name {
        MINE => 0,
        OTHER => 2,
        _ => 1,
    };
    out.sort_by_key(|s| (rank(&s.name), s.name.to_lowercase()));
    out
}

/// The shelf `choice` means among `shelves`: what it names, else the first; and the second level
/// likewise, if the shelf has one.
fn active_shelf<'a>(shelves: &'a [Shelf], choice: &ShelfChoice) -> Option<(&'a Shelf, Option<&'a str>)> {
    let shelf = shelves.iter().find(|s| s.name == choice.top).or_else(|| shelves.first())?;
    let wanted = choice.sub.get(&shelf.name);
    let sub = shelf.subs.iter().find(|(n, _)| Some(n) == wanted).or_else(|| shelf.subs.first());
    Some((shelf, sub.map(|(n, _)| n.as_str())))
}

/// The components the library tab lists: while searching the matches of all shelves, those
/// found by name first; else the active shelf, by name.
fn listed(
    library: &[Offered],
    shelves: &[Shelf],
    choice: &ShelfChoice,
    usable: Usable<'_>,
    filter: &str,
) -> Vec<Offered> {
    let by_name = |o: &Offered| o.name.to_lowercase();
    if !filter.is_empty() {
        let mut hits: Vec<Offered> = library
            .iter()
            .filter(|o| usable.hit(&format!("{LIBRARY_MARK}{}", o.name), filter))
            .cloned()
            .collect();
        hits.sort_by_key(|o| (!matches(&o.name, filter), by_name(o)));
        return hits;
    }
    let Some((shelf, sub)) = active_shelf(shelves, choice) else { return Vec::new() };
    let stands_here = |o: &&Offered| {
        places_of(o)
            .iter()
            .any(|(t, s)| *t == shelf.name && (sub.is_none() || Some(s.unwrap_or(OTHER)) == sub))
    };
    let mut on: Vec<Offered> = library.iter().filter(stands_here).cloned().collect();
    on.sort_by_key(by_name);
    on
}

/// A component's picture as an image, smaller than the file. `None` for a missing, oversized or
/// broken file: the tab then shows no picture.
fn read_preview(path: &Path) -> Option<egui::ColorImage> {
    if std::fs::metadata(path).ok()?.len() > MAX_PREVIEW_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PREVIEW_SIDE);
    limits.max_image_height = Some(MAX_PREVIEW_SIDE);
    limits.max_alloc = Some(MAX_PREVIEW_ALLOC);
    reader.limits(limits);
    let picture = reader.decode().ok()?.thumbnail(2 * PICTURE.x as u32, 2 * PICTURE.y as u32).to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, picture.as_raw()))
}

pub enum Outcome {
    Open,
    Close,
    Chosen(String),
    /// Take the component file of this name out of the library (`comp.remove`); the dialog
    /// stays open.
    Remove(String),
}

/// A tab of the dialog: the families it shows, each from a new column, and for a tab by topic
/// the topic, which then picks the types of those families (and the component files) it holds.
#[derive(Clone, Debug, PartialEq)]
struct Tab {
    families: Vec<String>,
    topic: Option<&'static str>,
}

impl Tab {
    fn family(families: &[&str]) -> Self {
        Self { families: families.iter().map(|f| (*f).to_string()).collect(), topic: None }
    }

    /// What the editor and the automation id (`add.tab.<key>`) name it by: its topic, else its
    /// first family.
    fn key(&self) -> &str {
        self.topic.unwrap_or_else(|| self.families.first().map_or("", String::as_str))
    }

    /// What it says: its topic or name, else its families.
    fn name(&self) -> String {
        if let Some(topic) = self.topic {
            return topic_name(topic).to_string();
        }
        let first = self.families.first().map_or("", String::as_str);
        NAMES
            .iter()
            .find(|(f, _)| *f == first)
            .map_or_else(|| self.families.join(" "), |(_, n)| (*n).to_string())
    }

    /// Whether its name is written across its families' segments, rather than one per segment.
    fn named(&self) -> bool {
        self.topic.is_some() || self.families.len() > 1
    }

    /// The `library` tab, of the component files on the shelves.
    fn is_library(&self) -> bool {
        self.topic.is_none() && self.families.iter().any(|f| f == LIBRARY)
    }
}

/// The topic whose tab holds `kind`, if any ([`TOPICS`]).
pub fn topic_of(kind: &str) -> Option<&'static str> {
    let family = kind.split_once('.').map_or(kind, |(f, _)| f);
    TOPICS.iter().find(|(_, members)| members.iter().any(|m| *m == kind || *m == family)).map(|(t, _)| *t)
}

/// What the tab of `topic` says.
pub fn topic_name(topic: &str) -> &str {
    TOPIC_NAMES.iter().find(|(t, _)| *t == topic).map_or(topic, |(_, name)| *name)
}

/// The topic a component file's `shelf` sends it to: its first level, when that names one.
fn topic_of_shelf(shelf: &str) -> Option<&'static str> {
    let (top, _) = levels(shelf);
    let top = top?;
    TOPICS.iter().map(|(t, _)| *t).find(|t| t.eq_ignore_ascii_case(top))
}

/// The component files `tab` holds, by name: those whose shelf names its topic, or for the
/// `library` tab all others; none for a tab of families.
fn files_of(tab: &Tab, library: &[Offered]) -> Vec<Offered> {
    if tab.topic.is_none() && !tab.is_library() {
        return Vec::new();
    }
    let mut files: Vec<Offered> =
        library.iter().filter(|o| topic_of_shelf(&o.shelf) == tab.topic).cloned().collect();
    if tab.topic.is_some() {
        files.sort_by_key(|o| o.name.to_lowercase());
    }
    files
}

/// The tabs: those of [`GROUPS`], those by topic, `library`, then a tab for each other family
/// the registry knows. A topic's tab shows its families in the order [`TOPICS`] names them, and
/// [`LIBRARY`] after them when a component file is on it.
fn tabs(types: &NodeTypes, library: &[Offered]) -> Vec<Tab> {
    let mut out: Vec<Tab> = GROUPS.iter().map(|g| Tab::family(g)).collect();
    for (topic, members) in TOPICS {
        let mut families: Vec<String> = Vec::new();
        for m in members {
            let family = m.split_once('.').map_or(*m, |(f, _)| f).to_string();
            if !families.contains(&family) {
                families.push(family);
            }
        }
        if library.iter().any(|o| topic_of_shelf(&o.shelf) == Some(topic)) {
            families.push(LIBRARY.to_string());
        }
        out.push(Tab { families, topic: Some(topic) });
    }
    // A family a topic takes whole needs no tab of its own.
    let placed = |f: &str| {
        GROUPS.iter().any(|g| g.contains(&f)) || TOPICS.iter().any(|(_, members)| members.contains(&f))
    };
    let mut extra: Vec<String> = types
        .kinds()
        .filter(|k| *k != penumbra_graph::broken::BROKEN_KIND)
        .filter_map(|k| k.split_once('.').map(|(f, _)| f.to_string()))
        .filter(|f| !placed(f))
        .collect();
    extra.sort();
    extra.dedup();
    out.push(Tab::family(&[LIBRARY]));
    out.extend(extra.iter().map(|f| Tab::family(&[f.as_str()])));
    out
}

/// The tab `wanted` means: the tab with that key, else the tab of the node type or family it
/// names (the family's own tab before a topic's), else the first.
fn tab_for(tabs: &[Tab], wanted: &str) -> usize {
    let family = wanted.split_once('.').map_or(wanted, |(f, _)| f);
    let topic = if wanted.contains('.') { topic_of(wanted) } else { None };
    let holds = |t: &Tab| t.families.iter().any(|f| f == family);
    tabs.iter()
        .position(|t| t.key() == wanted)
        .or_else(|| topic.and_then(|topic| tabs.iter().position(|t| t.topic == Some(topic))))
        .or_else(|| tabs.iter().position(|t| t.topic.is_none() && holds(t)))
        .or_else(|| tabs.iter().position(holds))
        .unwrap_or(0)
}

/// The tab a family word opens: the first with a match in `family`, the family's own tab before
/// the others. When `family` has no match, the `active` tab if it has one of another family,
/// else the first such tab; the family's own tab when no tab has a match at all.
/// `has_match(i, family)`: whether tab `i` has a match, in `family` alone when one is given.
fn family_tab(
    tabs: &[Tab],
    family: &str,
    active: usize,
    has_match: impl Fn(usize, Option<&str>) -> bool,
) -> usize {
    let home = tab_for(tabs, family);
    std::iter::once(home)
        .chain(0..tabs.len())
        .find(|&i| has_match(i, Some(family)))
        .or_else(|| std::iter::once(active).chain(0..tabs.len()).find(|&i| has_match(i, None)))
        .unwrap_or(home)
}

/// Everything `tab` offers, in grid order; `files` its component files ([`files_of`]).
fn tab_kinds(types: &NodeTypes, tab: &Tab, files: &[Offered]) -> Vec<String> {
    tab.families.iter().flat_map(|f| kinds_of(types, f, tab.topic, files)).collect()
}

/// A type in the grid: its column and row, and its family.
struct Cell {
    col: usize,
    row: usize,
    kind: String,
    family: String,
}

/// Columns under one heading: a family's common types or one of its blocks.
struct Section {
    family: String,
    block: Option<Block>,
    first: usize,
    last: usize,
}

/// The room of every tab between the row of tabs and the foot.
#[derive(Clone, Debug, PartialEq)]
struct Room {
    width: f32,
    /// Rows of the grid below a row of headings.
    rows: usize,
    /// The same below the library's two rows of shelves, which take more room.
    shelf_rows: usize,
    height: f32,
    /// The width of a column, by tab.
    cells: Vec<f32>,
}

impl Room {
    /// The lowest room that is no wider than the widest of `tabs` with [`ROWS`] rows, or than
    /// `least`. `files`: each tab's component files. Of the library the fullest shelf counts.
    /// `gap`: the space between two rows of widgets; `text`: the width of a text at a font size.
    fn of(
        types: &NodeTypes,
        tabs: &[Tab],
        files: &[Vec<Offered>],
        least: f32,
        gap: f32,
        text: &dyn Fn(&str, f32) -> f32,
    ) -> Self {
        let name = |kind: &String| {
            // The user's own component files name their place at the right.
            let place = kind
                .strip_prefix(LIBRARY_MARK)
                .and_then(|n| files.iter().flatten().find(|o| o.name == n))
                .map_or("", |o| if o.place == "penumbra" { "" } else { o.place });
            let place = if place.is_empty() { 0.0 } else { text(place, PLACE_TEXT) + 6.0 };
            text(short(kind), NAME_TEXT) + place
        };
        let sizes: Vec<(bool, Vec<usize>, f32)> = tabs
            .iter()
            .zip(files)
            .map(|(t, files)| {
                let mut sections = Vec::new();
                let mut widest = 0.0_f32;
                for f in &t.families {
                    for (block, kinds) in sections_of(types, f, t.topic, files) {
                        if kinds.is_empty() {
                            continue;
                        }
                        widest = widest.max(text(heading(t, f, block), HEADING_TEXT));
                        widest = kinds.iter().map(name).fold(widest, f32::max);
                        sections.push(kinds.len());
                    }
                }
                if t.is_library() {
                    let fullest = shelves(files)
                        .iter()
                        .map(|s| s.subs.iter().map(|(_, n)| *n).max().unwrap_or(s.count))
                        .max();
                    sections = vec![fullest.unwrap_or(0)];
                }
                (t.is_library(), sections, (widest + CELL_PAD).min(MAX_CELL).ceil())
            })
            .collect();
        let with = |rows: usize| {
            let height = HEADING + gap + rows as f32 * CELL;
            let shelf_rows = (((height - 2.0 * (SHELF_ROW + gap)) / CELL) as usize).max(1);
            let width = sizes
                .iter()
                .map(|(library, sections, cell)| {
                    let (rows, beside) =
                        if *library { (shelf_rows, PICTURE_GAP + PICTURE_LEAST) } else { (rows, 0.0) };
                    sections.iter().map(|n| n.div_ceil(rows)).sum::<usize>() as f32 * cell + beside
                })
                .fold(0.0, f32::max);
            (width, rows, shelf_rows, height)
        };
        let width = with(ROWS).0.max(least);
        let (_, rows, shelf_rows, height) =
            (1..=ROWS).map(with).find(|(w, ..)| *w <= width).unwrap_or_else(|| with(ROWS));
        let cells = sizes.iter().map(|(_, _, cell)| *cell).collect();
        Self { width, rows, shelf_rows, height, cells }
    }

    /// The columns of the library beside the picture, for columns `cell` wide, and the width
    /// left for the picture.
    fn beside(&self, cell: f32) -> (usize, f32) {
        let columns = (((self.width - PICTURE_LEAST - PICTURE_GAP) / cell) as usize).max(1);
        let left = self.width - columns as f32 * cell - PICTURE_GAP;
        (columns, left.min(PICTURE.x))
    }
}

/// The types of a tab, each family and each block of it from a new column, shared out evenly over
/// as few columns of at most `most` rows as it needs; empty ones take no room. `files`: the
/// component files it shows.
fn cells(types: &NodeTypes, tab: &Tab, files: &[Offered], most: usize) -> (Vec<Cell>, Vec<Section>) {
    let all: Vec<(&String, Option<Block>, Vec<String>)> = tab
        .families
        .iter()
        .flat_map(|f| sections_of(types, f, tab.topic, files).into_iter().map(move |(b, k)| (f, b, k)))
        .collect();
    let mut out = Vec::new();
    let mut sections = Vec::new();
    let mut col = 0;
    for (family, block, kinds) in all {
        let columns = kinds.len().div_ceil(most.max(1));
        if columns == 0 {
            continue;
        }
        let rows = kinds.len().div_ceil(columns);
        for (i, kind) in kinds.into_iter().enumerate() {
            out.push(Cell { col: col + i / rows, row: i % rows, kind, family: family.clone() });
        }
        sections.push(Section { family: family.clone(), block, first: col, last: col + columns - 1 });
        col += columns;
    }
    (out, sections)
}

/// Everything `family` offers in the tab of `topic` (none: its own tab), in grid order.
fn kinds_of(types: &NodeTypes, family: &str, topic: Option<&str>, files: &[Offered]) -> Vec<String> {
    sections_of(types, family, topic, files).into_iter().flat_map(|(_, kinds)| kinds).collect()
}

/// The kinds of `family` in the tab of `topic` (none: the family's own tab, without the types
/// a topic takes) by section: its common types sorted by their short name (`comp.base` first)
/// and its component ports (`tex.in`, `tex.out`) after them behind a gap ([`GAP`]), so they do
/// not read as a source and a sink; then each [`Block`], empty or not. [`LIBRARY`] holds the
/// component files it is given as `@name`, in the order given.
fn sections_of(
    types: &NodeTypes,
    family: &str,
    topic: Option<&str>,
    files: &[Offered],
) -> Vec<(Option<Block>, Vec<String>)> {
    if family == LIBRARY {
        return vec![(None, files.iter().map(|o| format!("{LIBRARY_MARK}{}", o.name)).collect())];
    }
    let in_family = |k: &&str| k.split_once('.').is_some_and(|(f, _)| f == family) && topic_of(k) == topic;
    let block_of = |k: &str| types.desc(k).and_then(|d| d.block);
    let is_port = |k: &str| types.desc(k).is_some_and(|d| d.port.is_some());
    let listed: Vec<&str> = types
        .kinds()
        .filter(in_family)
        // Only loading a project makes a placeholder of a node that did not load.
        .filter(|k| *k != penumbra_graph::broken::BROKEN_KIND)
        .collect();
    let sorted = |keep: &dyn Fn(&str) -> bool| {
        let mut kinds: Vec<String> = listed.iter().filter(|k| keep(k)).map(|k| (*k).to_string()).collect();
        kinds.sort_by_key(|k| (*k != penumbra_ops::comp::COMP_KIND, short(k).to_lowercase()));
        kinds
    };
    let mut common = sorted(&|k| !is_port(k) && block_of(k).is_none());
    let ports = sorted(&|k| is_port(k));
    if !ports.is_empty() {
        if !common.is_empty() {
            common.push(GAP.to_string());
        }
        common.extend(ports);
    }
    let mut out = vec![(None, common)];
    for block in Block::ALL {
        out.push((Some(block), sorted(&|k| !is_port(k) && block_of(k) == Some(block))));
    }
    out
}

/// A component file on offer and where it lies: `project` (the project's `components/`),
/// `library` (the user's library) or `penumbra` (shipped).
#[derive(Clone, Debug, PartialEq)]
pub struct Offered {
    pub name: String,
    pub place: &'static str,
    /// Its place in the library, as its `shelf` param says; may be empty.
    pub shelf: String,
    /// What it does, in one line; may be empty.
    pub about: String,
    pub preview: Option<PathBuf>,
}

/// The empty cell before a family's component ports: a line, not a choice.
const GAP: &str = "";

/// Marks a component file among the kinds of the `library` tab.
pub const LIBRARY_MARK: char = '@';

fn short(kind: &str) -> &str {
    if let Some(name) = kind.strip_prefix(LIBRARY_MARK) {
        return name;
    }
    kind.split_once('.').map_or(kind, |(_, s)| s)
}

/// Enter's choice among `kinds` (in grid order) for the trimmed, lower-case `filter`: the type
/// named exactly so, then one whose name starts with it, then any found by its name, then one
/// found by a tag. So `noise` takes `tex.noise`, not `tex.denoise` above it.
fn enter_choice<'k>(
    kinds: impl Iterator<Item = &'k str> + Clone,
    usable: Usable<'_>,
    filter: &str,
) -> Option<String> {
    let hits = kinds.filter(|k| usable.hit(k, filter));
    let by_name = hits.clone().filter(|k| usable.tag(k, filter).is_none());
    // Spaces, underscores and dots do not count, as in the search itself.
    let plain =
        |t: &str| t.chars().filter(|c| !matches!(c, ' ' | '_' | '.')).collect::<String>().to_lowercase();
    let wanted = plain(filter);
    let name = |k: &&str| plain(short(k));
    by_name
        .clone()
        .find(|k| name(k) == wanted)
        .or_else(|| by_name.clone().find(|k| name(k).starts_with(&wanted)))
        .or_else(|| by_name.clone().next())
        .or_else(|| hits.clone().next())
        .map(str::to_string)
}

/// The tab Tab (or with `back` Shift+Tab) moves to from `active`: the next one that `wanted`
/// takes, all the way round to `active` itself. When none is wanted, the next one.
fn next_tab<T>(groups: &[T], active: usize, back: bool, wanted: impl Fn(&T) -> bool) -> usize {
    let n = groups.len();
    if n == 0 {
        return 0;
    }
    let step = |i: usize| if back { (active + n - i % n) % n } else { (active + i) % n };
    (1..=n).map(step).find(|&g| groups.get(g).is_some_and(&wanted)).unwrap_or_else(|| step(1))
}

/// Whether `kind` is of `family`; any kind when no family is given.
fn in_family(kind: &str, family: Option<&str>) -> bool {
    family.is_none_or(|f| kind.split_once('.').is_some_and(|(k, _)| k == f))
}

fn matches(kind: &str, filter: &str) -> bool {
    kind != GAP && penumbra_graph::name_found(kind, filter)
}

/// What can be chosen where the node goes: everything inside a component, everything but the
/// component ports at the top level.
#[derive(Clone, Copy)]
struct Usable<'a> {
    types: &'a NodeTypes,
    in_component: bool,
    library: &'a [Offered],
    /// The only family the search finds in, named by a TouchDesigner family word in the text
    /// ([`penumbra_graph::Search`]).
    family: Option<&'a str>,
}

impl Usable<'_> {
    fn allows(self, kind: &str) -> bool {
        self.in_component || self.types.desc(kind).is_none_or(|d| d.port.is_none())
    }

    /// A choice for the search: usable here, and containing the text in its name, starting a
    /// tag with it or, for a component file, naming it in its shelf or `about` line.
    fn hit(self, kind: &str, filter: &str) -> bool {
        self.allows(kind)
            && in_family(kind, self.family)
            && (matches(kind, filter) || self.tag(kind, filter).is_some() || self.says(kind, filter))
    }

    /// Whether the component file `kind` has `filter` (lower case) in its shelf or `about` line.
    fn says(self, kind: &str, filter: &str) -> bool {
        let Some(name) = kind.strip_prefix(LIBRARY_MARK) else { return false };
        filter.chars().count() >= TEXT_SEARCH_MIN
            && self.library.iter().any(|o| {
                o.name == name
                    && (o.about.to_lowercase().contains(filter) || o.shelf.to_lowercase().contains(filter))
            })
    }

    /// The tag the search finds `kind` by when its name does not contain the text.
    fn tag(self, kind: &str, filter: &str) -> Option<String> {
        if kind == GAP || matches(kind, filter) {
            return None;
        }
        self.types.tag_found(kind, filter)
    }
}

impl AddDialog {
    /// `tab`: the key of the tab to open on, or a node type or family, whose tab it opens on.
    pub fn new(screen: Pos2, at: Pos2, tab: &str) -> Self {
        Self {
            at,
            screen,
            filter: String::new(),
            focus: true,
            tab: tab.to_string(),
            title: None,
            in_component: false,
            shelf: ShelfChoice::default(),
            previews: BTreeMap::new(),
            jumped: String::new(),
            hover: None,
        }
    }

    /// `library`: the component files on offer, shown in the `library` tab; choosing one gives
    /// `@name`.
    pub fn show(
        &mut self,
        ui: &Ui,
        types: &NodeTypes,
        library: &[Offered],
        auto: &mut automation::Registry,
    ) -> Outcome {
        let tabs = tabs(types, library);
        let files: Vec<Vec<Offered>> = tabs.iter().map(|t| files_of(t, library)).collect();
        let typed = self.filter.trim().to_lowercase();
        let search = types.search(&typed);
        let filter = search.text.clone();
        let usable = Usable { types, in_component: self.in_component, library, family: search.family };
        let match_in = |i: usize, family: Option<&str>| {
            filter.is_empty()
                || tabs.get(i).zip(files.get(i)).is_some_and(|(t, f)| {
                    tab_kinds(types, t, f).iter().any(|k| in_family(k, family) && usable.hit(k, &filter))
                })
        };
        let has_match = |i: usize| match_in(i, None);
        let mut active = tab_for(&tabs, &self.tab);
        // A family word typed (`noise top`, also `particle pop`, which a tag finds whole) opens a
        // tab with a match in that family, once per text, so Tab still moves on from there.
        match search.word {
            Some(f) if self.jumped != typed => {
                active = family_tab(&tabs, f, active, match_in);
                self.jumped.clone_from(&typed);
            }
            Some(_) => {}
            None => self.jumped.clear(),
        }
        let mut outcome = Outcome::Open;

        // Keys first, so Tab does not move the focus out of the search field.
        // Consume Shift+Tab before plain Tab because Modifiers::NONE matches when Shift is held.
        let (enter, escape, back, tab) = ui.input_mut(|i| {
            (
                i.key_pressed(Key::Enter),
                i.consume_key(egui::Modifiers::NONE, Key::Escape),
                i.consume_key(egui::Modifiers::SHIFT, Key::Tab),
                i.consume_key(egui::Modifiers::NONE, Key::Tab),
            )
        });
        if (tab || back) && !tabs.is_empty() {
            let indices: Vec<usize> = (0..tabs.len()).collect();
            active = next_tab(&indices, active, back, |&i| has_match(i));
            self.focus = true;
            // egui moves the focus on Tab before the key is consumed here; without this the
            // close button gets it, and the next Enter presses it instead of choosing.
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        let empty = Tab { families: Vec::new(), topic: None };
        let current = tabs.get(active).unwrap_or(&empty);
        let own: &[Offered] = files.get(active).map_or(&[], Vec::as_slice);
        self.tab = current.key().to_string();
        if escape {
            outcome = Outcome::Close;
        }

        // Wide enough for the row of tabs, which may not wrap.
        let row: f32 = tabs.iter().map(|t| tab_widths(ui, t).iter().sum::<f32>()).sum::<f32>()
            + TAB_GAP * tabs.len().saturating_sub(1) as f32;
        let least = row.max(MIN_WIDTH).ceil();
        let text = |t: &str, size: f32| {
            ui.painter().layout_no_wrap(t.to_string(), FontId::proportional(size), Color32::WHITE).size().x
        };
        let room = Room::of(types, &tabs, &files, least, ui.spacing().item_spacing.y, &text);
        let width = room.width;
        let cell = room.cells.get(active).copied().unwrap_or(MAX_CELL);

        let on_library = current.is_library();
        let shelves = shelves(own);
        let mut shown =
            if on_library { listed(own, &shelves, &self.shelf, usable, &filter) } else { own.to_vec() };
        let hits = shown.len();
        let rows = if on_library { room.shelf_rows } else { room.rows };
        let (columns, picture) = room.beside(cell);
        if on_library {
            // A search can find more than there is room for; the best matches come first.
            shown.truncate(columns * rows);
        }
        let (cells, sections) = cells(types, current, &shown, rows);
        let first = enter_choice(cells.iter().map(|c| c.kind.as_str()), usable, &filter);
        if enter && let Some(k) = &first {
            outcome = Outcome::Chosen(k.clone());
        }

        let area = egui::Area::new(ui.scope_id().with("add_dialog"))
            .order(egui::Order::Foreground)
            .fixed_pos(self.screen)
            .constrain_to(ui.ctx().content_rect())
            .show(ui.ctx(), |ui| {
                theme::card_frame(0.0)
                    .shadow(egui::Shadow {
                        offset: [0, 12],
                        blur: 28,
                        spread: 0,
                        color: Color32::from_rgba_unmultiplied(0, 0, 0, 170),
                    })
                    .show(ui, |ui| {
                        ui.set_width(width);
                        self.search_row(ui, auto, &mut outcome);
                        ui.add_space(2.0);
                        self.tabs(ui, &tabs, &files, active, usable, &filter, auto);
                        ui.separator();
                        let bottom = ui.cursor().min.y + room.height;
                        if on_library {
                            self.shelf_rows(ui, &shelves, &filter, (hits, shown.len()), width, auto);
                        }
                        headings(ui, current, &sections, width, cell, auto);
                        let top = ui.cursor().min;
                        let beside = Rect::from_min_max(
                            pos2(top.x + width - picture, top.y),
                            pos2(top.x + width, bottom),
                        );
                        let grid_width = if on_library { columns as f32 * cell } else { width };
                        let grid = Grid {
                            cells: &cells,
                            tab: current,
                            size: vec2(grid_width, bottom - ui.cursor().min.y),
                            cell: vec2(cell, CELL),
                            filter: &filter,
                            first: first.as_deref(),
                            library,
                            usable,
                        };
                        let hovered = grid.show(ui, auto, &mut outcome);
                        ui.separator();
                        // The summary of the type under the pointer (or of Enter's choice).
                        let about = hovered.map(|(kind, _)| kind).or(first.as_deref());
                        if on_library {
                            self.picture(ui, beside, about, library);
                        }
                        foot(ui, about, usable, library, &filter);
                        self.detail(ui, hovered, usable, library, auto);
                    });
            });
        let outside = ui.input(|i| i.pointer.any_pressed())
            && ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| !area.response.rect.contains(p));
        if outside && matches!(outcome, Outcome::Open) {
            outcome = Outcome::Close;
        }
        outcome
    }

    /// The search field and the close button.
    fn search_row(&mut self, ui: &mut Ui, auto: &mut automation::Registry, outcome: &mut Outcome) {
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.filter).hint_text("Add a node").desired_width(260.0),
            );
            auto.add("add.filter", edit.rect, "search");
            if self.focus {
                edit.request_focus();
                self.focus = false;
            }
            if let Some(title) = &self.title {
                ui.label(egui::RichText::new(title).color(theme::ACCENT));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let r = icons::small_button(ui, Icon::Remove).on_hover_text("Close (Esc)");
                auto.add("add.close", r.rect, "close");
                // Enter's choice wins over a press of the button in the same frame.
                if r.clicked() && matches!(outcome, Outcome::Open) {
                    *outcome = Outcome::Close;
                }
                theme::keycap(ui, "esc");
            });
        });
    }

    /// The rows of shelves of the library tab. They keep their room while searching and on a
    /// shelf without a second level, so the grid stays where it is.
    fn shelf_rows(
        &mut self,
        ui: &mut Ui,
        shelves: &[Shelf],
        filter: &str,
        (hits, shown): (usize, usize),
        width: f32,
        auto: &mut automation::Registry,
    ) {
        let row = |ui: &mut Ui, draw: &mut dyn FnMut(&mut Ui)| {
            ui.allocate_ui_with_layout(
                vec2(width, SHELF_ROW),
                egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.set_min_height(SHELF_ROW);
                    draw(ui);
                },
            );
        };
        if !filter.is_empty() {
            let text = if hits == 1 {
                "1 match on all shelves".to_string()
            } else if shown < hits {
                format!("{hits} matches on all shelves, the first {shown} shown")
            } else {
                format!("{hits} matches on all shelves")
            };
            row(ui, &mut |ui| {
                ui.label(egui::RichText::new(text.as_str()).color(theme::TEXT_WEAK));
            });
            row(ui, &mut |_| {});
            return;
        }
        let Some((active, sub)) = active_shelf(shelves, &self.shelf) else {
            row(ui, &mut |_| {});
            row(ui, &mut |_| {});
            return;
        };
        let active_name = active.name.clone();
        let mut picked = None;
        row(ui, &mut |ui| {
            for s in shelves {
                let id = format!("add.shelf.{}", s.name.replace(' ', "_"));
                if shelf_button(ui, &s.name, s.count, s.name == active_name, false, id, auto).clicked() {
                    picked = Some(s.name.clone());
                }
            }
        });
        let mut picked_sub = None;
        row(ui, &mut |ui| {
            for (name, count) in &active.subs {
                let id = format!("add.shelf.{}.{}", active_name.replace(' ', "_"), name.replace(' ', "_"));
                if shelf_button(ui, name, *count, Some(name.as_str()) == sub, true, id, auto).clicked() {
                    picked_sub = Some(name.clone());
                }
            }
        });
        if let Some(name) = picked_sub {
            self.shelf.sub.insert(active_name.clone(), name);
            self.focus = true;
        }
        self.shelf.top = active_name;
        if let Some(name) = picked {
            self.shelf.top = name;
            self.focus = true;
        }
    }

    /// What there is to say about the type `hovered`, beside its cell, once the pointer has been on
    /// it for [`DETAIL_AFTER`].
    fn detail(
        &mut self,
        ui: &Ui,
        hovered: Option<(&str, Rect)>,
        usable: Usable<'_>,
        library: &[Offered],
        auto: &mut automation::Registry,
    ) {
        let Some((kind, cell)) = hovered else {
            self.hover = None;
            return;
        };
        let now = ui.input(|i| i.time);
        let since = match &self.hover {
            Some((k, since)) if k == kind => *since,
            _ => {
                self.hover = Some((kind.to_string(), now));
                now
            }
        };
        let left = DETAIL_AFTER - (now - since);
        if left > 0.0 {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
            return;
        }
        let Some((label, text)) = about_text(kind, usable, library, "") else { return };
        // In the library not to the right, where the picture is.
        let (align, others) = if kind.starts_with(LIBRARY_MARK) {
            (egui::RectAlign::BOTTOM_START, [egui::RectAlign::TOP_START, egui::RectAlign::RIGHT_START])
        } else {
            (egui::RectAlign::RIGHT_START, [egui::RectAlign::LEFT_START, egui::RectAlign::RIGHT_END])
        };
        let mut tip = egui::Tooltip::always_open(
            ui.ctx().clone(),
            ui.layer_id(),
            ui.scope_id().with("add_detail"),
            cell,
        );
        tip.popup = tip.popup.align(align).align_alternatives(&others).width(DETAIL_WIDTH);
        let shown = tip.show(|ui| {
            ui.label(egui::RichText::new(label).color(theme::TEXT).strong());
            ui.label(egui::RichText::new(text).color(theme::TEXT));
            let Some(desc) = usable.types.desc(kind) else { return };
            let mut line = |what: &str, list: Vec<String>| {
                if !list.is_empty() {
                    let text = format!("{what}: {}", list.join(", "));
                    ui.label(egui::RichText::new(text).color(theme::TEXT_WEAK));
                }
            };
            let inputs = desc.listed_inputs().into_iter();
            line("Inputs", inputs.map(|i| format!("{} ({})", i.name, theme::kind_name(i.kind))).collect());
            // A run of outputs by its first and last, as the inputs are.
            let outputs = desc.outputs.iter().enumerate().filter_map(|(k, o)| {
                let kind = theme::kind_name(o.kind);
                match desc.output_runs.iter().find(|r| r.contains(k)) {
                    Some(r) if r.first == k && r.len > 1 => {
                        let last = desc.outputs.get(r.first + r.len - 1)?;
                        Some(format!("{} .. {} ({kind})", o.name, last.name))
                    }
                    Some(r) if r.first != k => None,
                    _ => Some(format!("{} ({kind})", o.name)),
                }
            });
            line("Outputs", outputs.collect());
            line("Also found as", usable.types.tags(kind));
        });
        if let Some(shown) = shown {
            auto.add("add.detail", shown.response.rect, kind);
        }
    }

    /// The right edge of the library tab: the picture of the component `about` names, its name and
    /// its shelf.
    fn picture(&mut self, ui: &Ui, room: Rect, about: Option<&str>, library: &[Offered]) {
        let entry = about
            .and_then(|k| k.strip_prefix(LIBRARY_MARK))
            .and_then(|name| library.iter().find(|o| o.name == name));
        let Some(entry) = entry else { return };
        let picture = self.preview(ui, entry);
        let painter = ui.painter_at(room);
        let size = vec2(room.width(), room.width() * PICTURE.y / PICTURE.x);
        let frame = Rect::from_min_size(room.min, size);
        match picture {
            Some(picture) => {
                let size = picture.resolution_vec2();
                let fit = size * (frame.width() / size.x).min(frame.height() / size.y);
                let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                let shown = Rect::from_center_size(frame.center(), fit);
                painter.image(picture.id(), shown, whole, Color32::WHITE);
            }
            None => {
                let line = Stroke::new(1.0, Color32::from_gray(60));
                painter.rect_stroke(frame.shrink(0.5), CornerRadius::ZERO, line, StrokeKind::Inside);
                let (font, gray) = (FontId::proportional(12.0), Color32::from_gray(95));
                painter.text(frame.center(), Align2::CENTER_CENTER, "no picture", font, gray);
            }
        }
        let name = painter.text(
            frame.left_bottom() + vec2(0.0, 6.0),
            Align2::LEFT_TOP,
            &entry.name,
            FontId::proportional(14.0),
            theme::TEXT,
        );
        let shelf = if entry.shelf.is_empty() { MINE } else { entry.shelf.as_str() };
        painter.text(
            name.left_bottom() + vec2(0.0, 2.0),
            Align2::LEFT_TOP,
            shelf.replace('/', " / "),
            FontId::proportional(11.0),
            theme::family_color(LIBRARY),
        );
    }

    /// The picture of `entry`, decoded the first time it is shown.
    fn preview(&mut self, ui: &Ui, entry: &Offered) -> Option<egui::TextureHandle> {
        self.previews
            .entry(entry.name.clone())
            .or_insert_with(|| {
                let image = read_preview(entry.preview.as_deref()?)?;
                Some(ui.ctx().load_texture(
                    format!("library {}", entry.name),
                    image,
                    egui::TextureOptions::LINEAR,
                ))
            })
            .clone()
    }

    /// The row of tabs, a segment per family coloured like its node headers; a named tab
    /// writes its name across them. `files`: each tab's component files.
    #[allow(clippy::too_many_arguments)]
    fn tabs(
        &mut self,
        ui: &mut Ui,
        tabs: &[Tab],
        files: &[Vec<Offered>],
        active: usize,
        usable: Usable<'_>,
        filter: &str,
        auto: &mut automation::Registry,
    ) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = TAB_GAP;
            for (i, t) in tabs.iter().enumerate() {
                let own = files.get(i).map_or(&[][..], Vec::as_slice);
                let r = tab(ui, t, i == active, usable, own, filter, auto);
                if r.clicked() {
                    self.tab = t.key().to_string();
                    self.focus = true;
                }
            }
        });
    }
}

/// A shelf of the library tab: filled when active on the first level, underlined on the second.
fn shelf_button(
    ui: &mut Ui,
    name: &str,
    count: usize,
    active: bool,
    second: bool,
    id: String,
    auto: &mut automation::Registry,
) -> egui::Response {
    let color = theme::family_color(LIBRARY);
    let text = if active { Color32::WHITE } else { theme::TEXT };
    let label = ui.painter().layout_no_wrap(name.to_string(), FontId::proportional(13.0), text);
    let number =
        ui.painter().layout_no_wrap(count.to_string(), FontId::proportional(11.0), text.gamma_multiply(0.65));
    let width = label.size().x + number.size().x + 22.0;
    let (rect, r) = ui.allocate_exact_size(vec2(width, SHELF_ROW), Sense::click());
    if second {
        if active {
            let bar = Rect::from_min_max(
                rect.left_bottom() + vec2(3.0, -2.0),
                rect.right_bottom() - vec2(3.0, 0.0),
            );
            ui.painter().rect_filled(bar, CornerRadius::ZERO, color);
        }
    } else {
        let fill = match (active, r.hovered()) {
            (true, _) => color,
            (false, true) => color.gamma_multiply(0.45),
            (false, false) => color.gamma_multiply(0.22),
        };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    }
    let left = rect.min.x + 8.0;
    let number_at = pos2(left + label.size().x + 5.0, rect.center().y - number.size().y / 2.0);
    ui.painter().galley(pos2(left, rect.center().y - label.size().y / 2.0), label, text);
    ui.painter().galley(number_at, number, text);
    auto.add(id, rect, name);
    r
}

/// Room between two tabs: wider than a seam, so a tab of several families reads as one.
const TAB_GAP: f32 = 6.0;
/// Font size of a tab's text.
const TAB_TEXT: f32 = 14.0;

/// The widths of the segments of `tab`, one per family. A named tab shares its width out
/// evenly among them; a tab of one family fits its name.
fn tab_widths(ui: &Ui, tab: &Tab) -> Vec<f32> {
    let n = tab.families.len().max(1);
    let text =
        |t: String| ui.painter().layout_no_wrap(t, FontId::proportional(TAB_TEXT), Color32::WHITE).size().x;
    if tab.named() {
        let even = (text(tab.name()) + 16.0) / n as f32;
        return vec![even.max(12.0); n];
    }
    tab.families.iter().map(|f| (text(f.clone()) + 16.0).max(40.0)).collect()
}

/// One tab of the dialog; `files` its component files, `filter` the search text.
fn tab(
    ui: &mut Ui,
    t: &Tab,
    active: bool,
    usable: Usable<'_>,
    files: &[Offered],
    filter: &str,
    auto: &mut automation::Registry,
) -> egui::Response {
    let name = t.name();
    let named = t.named();
    // While searching: which families have a match?
    let mut any_bright = false;
    let segments: Vec<(&String, bool, Option<Arc<egui::Galley>>)> = t
        .families
        .iter()
        .map(|f| {
            let kinds = kinds_of(usable.types, f, t.topic, files);
            let hit = !filter.is_empty() && kinds.iter().any(|k| usable.hit(k, filter));
            let bright = if filter.is_empty() { !kinds.is_empty() } else { hit };
            any_bright |= bright;
            let text = if bright { Color32::WHITE } else { theme::TEXT_WEAK };
            let galley = (!named)
                .then(|| ui.painter().layout_no_wrap(f.clone(), FontId::proportional(TAB_TEXT), text));
            (f, hit, galley)
        })
        .collect();
    // A named tab is bright when any of its families is.
    let title_text = if any_bright { Color32::WHITE } else { theme::TEXT_WEAK };
    let title =
        named.then(|| ui.painter().layout_no_wrap(name.clone(), FontId::proportional(TAB_TEXT), title_text));
    let widths = tab_widths(ui, t);
    let (rect, r) = ui.allocate_exact_size(vec2(widths.iter().sum(), 22.0), Sense::click());
    let mut x = rect.min.x;
    for ((f, hit, galley), w) in segments.iter().zip(&widths) {
        let seg = Rect::from_min_size(pos2(x, rect.min.y), vec2(*w, rect.height()));
        x += w;
        let color = theme::family_color(f);
        let fill = match (active, r.hovered()) {
            (true, _) => color,
            (false, true) => color.gamma_multiply(0.55),
            (false, false) => color.gamma_multiply(0.35),
        };
        ui.painter().rect_filled(seg, CornerRadius::ZERO, fill);
        if let Some(galley) = galley {
            let at = seg.center() - galley.size() / 2.0;
            ui.painter().galley(at, galley.clone(), Color32::WHITE);
        }
        if *hit {
            let bar = Rect::from_min_max(
                seg.left_bottom() + vec2(4.0, -3.0),
                seg.right_bottom() + vec2(-4.0, -1.0),
            );
            ui.painter().rect_filled(bar, CornerRadius::ZERO, Color32::WHITE);
        }
    }
    if let Some(title) = title {
        let at = rect.center() - title.size() / 2.0;
        ui.painter().galley(at, title, Color32::WHITE);
    }
    let hit = segments.iter().any(|(_, hit, _)| *hit);
    let label = if hit { format!("{name} (match)") } else { name };
    auto.add(format!("add.tab.{}", t.key()), rect, label);
    r
}

/// The heading of a section of `tab`: its block's, else in a shared tab its family's. A family in a
/// tab of its own has none, since the tab says it already.
fn heading<'a>(tab: &Tab, family: &'a str, block: Option<Block>) -> &'a str {
    match block {
        Some(b) => b.heading(),
        None if tab.families.len() > 1 => {
            HEADINGS.iter().find(|(f, _)| *f == family).map_or(family, |(_, h)| *h)
        }
        None => "",
    }
}

/// A tab of several families or blocks: a heading over each, with a line in its family's colour
/// across its columns ([`heading`]). `cell`: the width of a column.
fn headings(
    ui: &mut Ui,
    tab: &Tab,
    sections: &[Section],
    width: f32,
    cell: f32,
    auto: &mut automation::Registry,
) {
    if sections.len() <= 1 {
        return;
    }
    let (row, _) = ui.allocate_exact_size(vec2(width, HEADING), Sense::hover());
    let painter = ui.painter_at(row);
    for Section { family, block, first, last } in sections {
        let left = row.min.x + *first as f32 * cell + 1.0;
        let right = row.min.x + (*last + 1) as f32 * cell - 1.0;
        let heading = heading(tab, family, *block);
        let id = match block {
            Some(_) => format!("{family}.{}", heading.replace(' ', "_")),
            None => family.clone(),
        };
        let r = painter.text(
            pos2(left + 5.0, row.center().y - 1.0),
            Align2::LEFT_CENTER,
            heading,
            FontId::proportional(HEADING_TEXT),
            theme::TEXT,
        );
        if !heading.is_empty() {
            auto.add(format!("add.heading.{id}"), r, heading);
        }
        painter.line_segment(
            [pos2(left, row.max.y - 1.0), pos2(right, row.max.y - 1.0)],
            Stroke::new(2.0, theme::family_color(family)),
        );
    }
}

/// The grid of the active tab, column by column, top to bottom.
struct Grid<'a> {
    cells: &'a [Cell],
    tab: &'a Tab,
    /// The room it takes, whatever the cells need.
    size: egui::Vec2,
    /// The size of a cell.
    cell: egui::Vec2,
    /// The search text, trimmed and lower case.
    filter: &'a str,
    /// The first match, Enter's choice.
    first: Option<&'a str>,
    library: &'a [Offered],
    usable: Usable<'a>,
}

impl<'a> Grid<'a> {
    /// Draws the grid; a click on a type chooses it. Returns the type under the pointer and
    /// its cell.
    fn show(
        &self,
        ui: &mut Ui,
        auto: &mut automation::Registry,
        outcome: &mut Outcome,
    ) -> Option<(&'a str, Rect)> {
        let on_library = self.tab.is_library();
        let (grid, _) = ui.allocate_exact_size(self.size, Sense::hover());
        let painter = ui.painter_at(grid);
        if self.cells.is_empty() {
            let text = if on_library && !self.filter.is_empty() {
                "no component has this name or says this".to_string()
            } else if on_library {
                "no component files yet: \"Save to the library\" in a component's menu adds one".to_string()
            } else {
                format!("no {} node types yet", self.tab.name())
            };
            painter.text(
                grid.left_top() + vec2(6.0, CELL / 2.0),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(14.0),
                theme::TEXT_WEAK,
            );
        }
        let mut hovered = None;
        for Cell { col, row, kind, family } in self.cells {
            let (col, row) = (*col, *row);
            let color = theme::family_color(family);
            let cell = Rect::from_min_size(
                grid.min + vec2(col as f32 * self.cell.x, row as f32 * self.cell.y),
                self.cell,
            )
            .shrink2(vec2(1.0, 0.5));
            if kind == GAP {
                let y = cell.center().y;
                painter.line_segment(
                    [pos2(cell.min.x + 6.0, y), pos2(cell.max.x - 6.0, y)],
                    Stroke::new(1.0, theme::TEXT_WEAK),
                );
                continue;
            }
            let allowed = self.usable.allows(kind);
            let sense = if allowed { Sense::click() } else { Sense::hover() };
            let r = ui.interact(cell, ui.scope_id().with(("add", kind.as_str())), sense);
            let label = if allowed { kind.clone() } else { format!("{kind} (only in a component)") };
            auto.add(format!("add.{kind}"), cell, label);
            let hit = self.usable.hit(kind, self.filter);
            let fill = match (hit, r.hovered()) {
                (_, true) if allowed => color.gamma_multiply(1.4),
                (_, true) => color.gamma_multiply(0.3),
                (true, false) => color.gamma_multiply(if row % 2 == 0 { 0.8 } else { 0.65 }),
                (false, false) => color.gamma_multiply(0.2),
            };
            painter.rect_filled(cell, CornerRadius::ZERO, fill);
            if self.first == Some(kind.as_str()) && !self.filter.is_empty() {
                painter.rect_stroke(
                    cell,
                    CornerRadius::ZERO,
                    Stroke::new(1.0, Color32::WHITE),
                    StrokeKind::Inside,
                );
            }
            painter.with_clip_rect(cell.intersect(painter.clip_rect())).text(
                cell.left_center() + vec2(6.0, 0.0),
                Align2::LEFT_CENTER,
                short(kind),
                FontId::proportional(NAME_TEXT),
                if hit { theme::TEXT } else { Color32::from_gray(95) },
            );
            let mut removing = false;
            if let Some(name) = kind.strip_prefix(LIBRARY_MARK)
                && self.library_file(ui, &painter, cell, &r, name, auto)
            {
                *outcome = Outcome::Remove(name.to_string());
                removing = true;
            }
            if r.hovered() {
                hovered = Some((kind.as_str(), cell));
            }
            if r.clicked() && allowed && !removing {
                *outcome = Outcome::Chosen(kind.clone());
            }
        }
        hovered
    }

    /// A component file rather than a node type: where it comes from, at the right, and under
    /// the pointer a button that takes it out of the library (there was no way to). True when
    /// that button was clicked.
    fn library_file(
        &self,
        ui: &Ui,
        painter: &egui::Painter,
        cell: Rect,
        r: &egui::Response,
        name: &str,
        auto: &mut automation::Registry,
    ) -> bool {
        let place = self.library.iter().find(|o| o.name == name).map_or("", |o| o.place);
        // penumbra's own components are nearly all there is: naming each would only crowd the
        // names. They stay in its library, so they have no button to take them out.
        if place == "penumbra" {
            return false;
        }
        let place_text = || {
            painter.text(
                cell.right_center() - vec2(6.0, 0.0),
                Align2::RIGHT_CENTER,
                place,
                FontId::proportional(PLACE_TEXT),
                theme::TEXT_WEAK,
            );
        };
        let cross = Rect::from_center_size(
            cell.right_center() - vec2(4.0 + CELL / 2.0, 0.0),
            vec2(CELL - 4.0, CELL - 4.0),
        );
        let x = ui.interact(cross, ui.scope_id().with(("remove", name)), Sense::click());
        auto.add(format!("add.remove.{name}"), cross, name);
        if r.hovered() || x.hovered() {
            if x.hovered() {
                painter.rect_filled(cross, CornerRadius::same(3), theme::NEGATIVE);
            }
            painter.text(cross.center(), Align2::CENTER_CENTER, "×", FontId::proportional(15.0), theme::TEXT);
            let from = if place == "project" { "the project's components" } else { "the library" };
            x.clone().on_hover_text(format!(
                "Removes `{name}` from {from}. The file moves into a `removed` folder beside it"
            ));
        } else {
            place_text();
        }
        x.clicked()
    }
}

/// What to call the type or component file `kind` and what it does. The name says by which tag the
/// search text `filter` found it and where a component file of the user's own lies.
fn about_text(kind: &str, usable: Usable<'_>, library: &[Offered], filter: &str) -> Option<(String, String)> {
    if let Some(name) = kind.strip_prefix(LIBRARY_MARK) {
        let entry = library.iter().find(|o| o.name == name)?;
        let label = match entry.place {
            "project" => format!("{name} (from the project's components/)"),
            "penumbra" => name.to_string(),
            _ => format!("{name} (from the library)"),
        };
        let text = match entry.about.as_str() {
            "" => "This component has no description yet.",
            about => about,
        };
        return Some((label, text.to_string()));
    }
    if !usable.allows(kind) {
        let text = "Open a component to add an input or output socket.";
        return Some((kind.to_string(), text.to_string()));
    }
    let label = match usable.tag(kind, filter) {
        Some(tag) => format!("{kind} (tag `{tag}`)"),
        None => kind.to_string(),
    };
    Some((label, usable.types.desc(kind)?.summary.clone()))
}

/// The start of `text` that `fits`, up to the end of a sentence or a clause: summaries say in
/// their first words what a node is and explain it after. All of `text` when it fits, and when
/// no such start is long enough to tell something; it is then cut off where the room ends.
fn shortened(text: &str, fits: impl Fn(&str) -> bool) -> &str {
    if fits(text) {
        return text;
    }
    let mut depth = 0_i32;
    let mut code = false;
    let mut ends = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '`' => code = !code,
            '(' if !code => depth += 1,
            ')' if !code => depth -= 1,
            '.' | ':' | ';' if !code && depth == 0 && chars.peek().is_some_and(|(_, n)| *n == ' ') => {
                ends.push(i);
            }
            _ => {}
        }
    }
    ends.into_iter()
        .rev()
        .filter_map(|end| text.get(..end))
        .take_while(|t| t.chars().count() >= SHORT_LEAST)
        .find(|t| fits(t))
        .unwrap_or(text)
}

/// The foot: one line about the type or component file `kind` ([`about_text`]).
fn foot(ui: &mut Ui, kind: Option<&str>, usable: Usable<'_>, library: &[Offered], filter: &str) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let height = ui.text_style_height(&egui::TextStyle::Body).max(22.0);
    let (room, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    // Draw the Eclipse `enter` keycap on the right of the footer.
    let key_w = 46.0;
    let key_rect = Rect::from_min_size(pos2(room.max.x - key_w, room.center().y - 10.0), vec2(key_w, 20.0));
    ui.painter().rect_filled(
        key_rect,
        CornerRadius::same(8),
        Color32::from_rgba_premultiplied(20, 20, 20, 20),
    );
    ui.painter().rect_stroke(
        key_rect,
        CornerRadius::same(8),
        Stroke::new(1.0, theme::HAIRLINE),
        StrokeKind::Inside,
    );
    ui.painter().text(
        key_rect.center(),
        Align2::CENTER_CENTER,
        "enter",
        FontId::proportional(10.5),
        Color32::from_rgb(182, 193, 185),
    );
    let Some((label, text)) = kind.and_then(|k| about_text(k, usable, library, filter)) else { return };
    let text_w = (room.width() - key_w - 8.0).max(20.0);
    let line = |text: &str| format!("{label}: {text}");
    let fits = |text: &str| {
        let galley = ui.painter().layout_no_wrap(line(text), font.clone(), theme::TEXT_WEAK);
        galley.size().x <= text_w
    };
    let text = line(shortened(&text, fits));
    let mut job = egui::text::LayoutJob::simple(text, font.clone(), theme::TEXT_WEAK, text_w);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos2(room.min.x, room.center().y - galley.size().y / 2.0), galley, theme::TEXT_WEAK);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_and_the_scan_workflow_follow_the_common_types() {
        let types = penumbra_ops::builtin_types().unwrap();
        let tex = sections_of(&types, "tex", None, &[]);
        let blocks: Vec<Option<Block>> = tex.iter().map(|(b, _)| *b).collect();
        assert_eq!(blocks, [None, Some(Block::In), Some(Block::ScanAndShapes)]);
        let common = &tex[0].1;
        assert!(common.contains(&"tex.blur".to_string()));
        assert!(!common.contains(&"tex.video_in".to_string()));
        assert_eq!(common[common.len() - 3..], [GAP, "tex.in", "tex.out"], "ports last, after a line");
        assert_eq!(tex[1].1, ["tex.ndi_in", "tex.screen_in", "tex.spout_in", "tex.video_in"]);
        assert!(tex[2].1.is_empty(), "the scan workflow is under mapping");
        let mapping = sections_of(&types, "tex", Some("mapping"), &[]);
        assert_eq!(mapping[0].1, ["tex.mapper", "tex.surface_mapper"]);
        assert!(mapping[1].1.is_empty());
        assert_eq!(
            mapping[2].1,
            [
                "tex.blend_weight",
                "tex.face_content",
                "tex.scan",
                "tex.scan_pattern",
                "tex.shape_content",
                "tex.shapes"
            ]
        );
        let chan = sections_of(&types, "chan", None, &[]);
        assert!(chan[1].1.contains(&"chan.osc_in".to_string()));
        let audio = sections_of(&types, "audio", None, &[]);
        assert_eq!(audio[1].1, ["audio.device_in"], "the device is a live input");
        assert!(audio[0].1.contains(&"audio.oscillator".to_string()));
        let out = sections_of(&types, "out", None, &[]);
        for sender in ["out.osc", "out.midi", "out.data"] {
            assert!(out[0].1.contains(&sender.to_string()), "{sender} sits with the other outputs");
        }
    }

    #[test]
    fn the_dialog_is_as_low_as_its_widest_tab_allows() {
        let types = penumbra_ops::builtin_types().unwrap();
        let many: Vec<Offered> =
            (0..40).map(|i| offered(&format!("c{i}"), "penumbra", "one shelf", "")).collect();
        let tabs = tabs(&types, &many);
        let files: Vec<Vec<Offered>> = tabs.iter().map(|t| files_of(t, &many)).collect();
        let text = |t: &str, size: f32| t.chars().count() as f32 * size * 0.55;
        let room = Room::of(&types, &tabs, &files, 600.0, 3.0, &text);
        assert!(room.rows <= ROWS && room.shelf_rows < room.rows, "{room:?}");
        for ((tab, files), cell) in tabs.iter().zip(&files).zip(&room.cells) {
            let (rows, width) = if tab.is_library() {
                let (columns, picture) = room.beside(*cell);
                assert!(picture >= PICTURE_LEAST && columns * room.shelf_rows >= files.len());
                (room.shelf_rows, columns as f32 * cell)
            } else {
                (room.rows, room.width)
            };
            let (cells, sections) = cells(&types, tab, files, rows);
            assert!(
                cells.iter().all(|c| c.row < rows && (c.col + 1) as f32 * cell <= width),
                "{}",
                tab.key()
            );
            // No section leaves a column nearly empty while another is full.
            for s in &sections {
                let height = |col: usize| cells.iter().filter(|c| c.col == col).count();
                let spare = height(s.first) - height(s.last);
                assert!(spare <= s.last - s.first, "{} {}: {spare}", tab.key(), s.family);
            }
        }
    }

    #[test]
    fn the_foot_shortens_a_text_where_a_clause_ends() {
        let within = |n: usize| move |t: &str| t.chars().count() <= n;
        let text = "Shapes a sound by its frequencies: removes the lows; or the highs. More follows";
        assert_eq!(shortened(text, within(200)), text);
        assert_eq!(shortened(text, within(70)), &text[..65]);
        assert_eq!(shortened(text, within(60)), &text[..51]);
        assert_eq!(shortened(text, within(40)), &text[..33]);
        assert_eq!(shortened(text, within(20)), text, "nothing short enough: cut off by the room");
        let growth = "Growth: frost crystals that melt where people stand";
        assert_eq!(shortened(growth, within(30)), growth, "one word tells nothing");
        let code = "Reads the text of a file (`a: b`, c. d) and hands it on: line by line";
        assert_eq!(shortened(code, within(60)), &code[..55], "not inside brackets or code");
    }

    #[test]
    fn the_library_is_a_tab_of_its_own() {
        let types = penumbra_ops::builtin_types().unwrap();
        let library = [offered("water", "penumbra", "", ""), offered("Mine", "library", "", "")];
        let tabs = tabs(&types, &library);
        assert!(tabs.contains(&Tab::family(&[LIBRARY])));
        assert_eq!(kinds_of(&types, LIBRARY, None, &library).len(), 2, "the tab's search sees all of them");
        assert_eq!(kinds_of(&types, "comp", None, &library), ["comp.base"], "comp keeps its own types");
    }

    fn offered(name: &str, place: &'static str, shelf: &str, about: &str) -> Offered {
        Offered { name: name.into(), place, shelf: shelf.into(), about: about.into(), preview: None }
    }

    fn names(list: &[Offered]) -> Vec<&str> {
        list.iter().map(|o| o.name.as_str()).collect()
    }

    /// Shelves about things that are not pictures: nothing in the dialog knows a topic.
    fn stock() -> Vec<Offered> {
        vec![
            offered("cue_stack", "penumbra", "show/cues", "Steps through a list of looks."),
            offered("fade_all", "penumbra", "dmx/safety", "Fades every channel to zero."),
            offered("par_row", "penumbra", "dmx/fixtures", "A row of lamps."),
            offered("loose", "penumbra", "dmx", "Beside the second level."),
            offered("watchdog", "penumbra", "tools", "Warns when the frame rate drops."),
            offered("nameless", "penumbra", "", ""),
            offered("my_cue", "library", "show/cues", ""),
            offered("scratch", "project", "", ""),
        ]
    }

    fn choose(top: &str, sub: Option<&str>) -> ShelfChoice {
        let mut choice = ShelfChoice { top: top.into(), ..Default::default() };
        if let Some(sub) = sub {
            choice.sub.insert(top.into(), sub.into());
        }
        choice
    }

    #[test]
    fn shelves_come_from_the_components() {
        let found = shelves(&stock());
        let order: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(order, ["mine", "dmx", "show", "tools", "other"], "mine first, other last");
        let dmx = &found[1];
        assert_eq!(dmx.count, 3);
        assert_eq!(dmx.subs, [("fixtures".into(), 1), ("safety".into(), 1), ("other".into(), 1)]);
        assert!(found[3].subs.is_empty(), "one level, no second row");
        let mine = &found[0];
        assert_eq!(mine.count, 2);
        assert_eq!(
            mine.subs,
            [("show".to_string(), 1), ("other".to_string(), 1)],
            "by their own first level"
        );
        assert_eq!(levels(" a / b /c"), (Some("a"), Some("b")), "two levels, trimmed");
        assert_eq!(levels("/"), (None, None));
    }

    #[test]
    fn the_tab_shows_one_shelf() {
        let types = penumbra_ops::builtin_types().unwrap();
        let library = stock();
        let found = shelves(&library);
        let usable = Usable { types: &types, in_component: false, library: &library, family: None };
        let on = |c: &ShelfChoice| listed(&library, &found, c, usable, "");
        assert_eq!(names(&on(&choose("dmx", Some("safety")))), ["fade_all"]);
        assert_eq!(names(&on(&choose("dmx", Some("other")))), ["loose"], "beside the second level");
        assert_eq!(names(&on(&choose("dmx", None))), ["par_row"], "the first second level by default");
        assert_eq!(names(&on(&choose("show", Some("cues")))), ["cue_stack", "my_cue"], "the user's too");
        assert_eq!(names(&on(&choose("mine", Some("show")))), ["my_cue"]);
        assert_eq!(names(&on(&choose("mine", Some("other")))), ["scratch"]);
        assert_eq!(names(&on(&choose("gone", None))), ["my_cue"], "a shelf that left: the first");
        assert_eq!(names(&on(&choose("other", None))), ["nameless"]);
    }

    #[test]
    fn the_search_reaches_every_shelf_and_the_about_lines() {
        let types = penumbra_ops::builtin_types().unwrap();
        let library = stock();
        let found = shelves(&library);
        let usable = Usable { types: &types, in_component: false, library: &library, family: None };
        let shelf = choose("tools", None);
        let search = |f: &str| listed(&library, &found, &shelf, usable, f);
        assert_eq!(names(&search("fade")), ["fade_all"], "from another shelf");
        assert_eq!(names(&search("frame rate")), ["watchdog"], "by what it says");
        assert_eq!(names(&search("safety")), ["fade_all"], "by its shelf");
        assert_eq!(names(&search("cue")), ["cue_stack", "my_cue"]);
        assert_eq!(names(&search("zzz")), Vec::<&str>::new());
        assert_eq!(names(&search("ro")), ["par_row"], "two letters look at names only");
        let lamps = search("lamps");
        let kinds: Vec<String> = lamps.iter().map(|o| format!("@{}", o.name)).collect();
        let first = enter_choice(kinds.iter().map(String::as_str), usable, "lamps");
        assert_eq!(first.as_deref(), Some("@par_row"), "Enter takes one found by its line");
    }

    #[test]
    fn a_broken_preview_shows_no_picture() {
        assert!(read_preview(Path::new("no such file.png")).is_none());
        let file = std::env::temp_dir().join(format!("penumbra-preview-{}.png", std::process::id()));
        std::fs::write(&file, b"not a picture").unwrap();
        assert!(read_preview(&file).is_none());
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn the_component_ports_are_offered_only_inside_a_component() {
        let types = penumbra_ops::builtin_types().unwrap();
        let top = Usable { types: &types, in_component: false, library: &[], family: None };
        let inside = Usable { types: &types, in_component: true, library: &[], family: None };
        assert!(!top.allows("tex.in") && !top.allows("chan.out"));
        assert!(top.allows("tex.noise") && top.allows("out.video"));
        assert!(inside.allows("tex.in") && inside.allows("tex.noise"));
        assert!(!top.hit("tex.in", "tex.in"), "the search passes over a port at the top level");
        assert!(inside.hit("tex.in", "tex.in"));
    }

    /// What a follower of a TouchDesigner POP tutorial types finds the node that does the job, and
    /// what has no counterpart finds no points node.
    #[test]
    fn touchdesigner_pop_names_find_the_points_nodes() {
        let types = penumbra_ops::builtin_types().unwrap();
        let found = |typed: &str, kind: &str| {
            let search = types.search(typed);
            let u = Usable { types: &types, in_component: false, library: &[], family: search.family };
            u.hit(kind, &search.text.to_lowercase())
        };
        for (typed, kind) in [
            ("particle pop", "pts.particles"),
            ("particle", "pts.particles"),
            ("proximity pop", "pts.proximity"),
            ("plexus", "pts.proximity"),
            ("noise pop", "pts.noise"),
            ("feedback pop", "pts.feedback"),
            ("math mix pop", "pts.math"),
            ("math combine pop", "pts.math"),
            ("attribute pop", "pts.math"),
            ("pattern pop", "pts.math"),
            ("limit pop", "pts.math"),
            ("lookup texture pop", "pts.lookup_tex"),
            ("neighbor pop", "pts.neighbor"),
            ("trail pop", "pts.trail"),
            ("line mat", "geo.from_pts"),
            ("point sprite mat", "geo.from_pts"),
            ("glsl pop", "pts.shader"),
            ("glsl mat", "mat.shader"),
            ("material shader", "mat.shader"),
            ("top to pop", "pts.from_tex"),
            ("pop to top", "tex.from_pts"),
            ("function top", "tex.math"),
            ("math top", "tex.math"),
            ("sop to pop", "pts.from_geo"),
            ("sprinkle pop", "pts.from_geo"),
            ("pop to sop", "geo.from_pts"),
            ("chop to pop", "pts.from_chan"),
            ("pop to chop", "chan.from_pts"),
            ("analyze pop", "chan.from_pts"),
            ("dat to pop", "pts.from_table"),
            ("pop to dat", "table.from_pts"),
            ("point file in pop", "pts.file"),
            ("field pop", "pts.field"),
            ("force pop", "pts.force"),
            ("force radial pop", "pts.force"),
            ("transform pop", "pts.transform"),
            ("random pop", "pts.random"),
            ("delete pop", "pts.delete"),
            ("merge pop", "pts.merge"),
            ("switch pop", "pts.switch"),
            ("null pop", "pts.null"),
            ("grid pop", "pts.generate"),
            ("sphere pop", "pts.generate"),
            ("box pop", "pts.generate"),
            ("circle pop", "pts.generate"),
            ("line pop", "pts.generate"),
            ("rectangle pop", "pts.generate"),
            ("point generator pop", "pts.generate"),
        ] {
            assert!(found(typed, kind), "`{typed}` does not find {kind}");
        }
        assert!(!found("particle", "pts.generate"), "a generator makes no particles");
        let pts: Vec<String> = types.kinds().filter(|k| k.starts_with("pts.")).map(str::to_string).collect();
        for typed in [
            "ray pop",
            "polygonize pop",
            "extrude pop",
            "skin pop",
            "copy pop",
            "cache pop",
            "sort pop",
            "group pop",
        ] {
            for kind in &pts {
                assert!(!found(typed, kind), "`{typed}` finds {kind}, which does not do its job");
            }
        }
    }

    /// What a TouchDesigner user types for a TOP, by its name there or as its nodes are labelled.
    #[test]
    fn touchdesigner_top_names_find_the_picture_nodes() {
        let types = penumbra_ops::builtin_types().unwrap();
        for (typed, kind) in [
            ("chanmix", "tex.channel_mix"),
            ("chanmix top", "tex.channel_mix"),
            ("channel mix", "tex.channel_mix"),
            ("crop", "tex.crop"),
            ("crop top", "tex.crop"),
            ("bloom", "tex.bloom"),
            ("bloom top", "tex.bloom"),
            ("function", "tex.math"),
            ("expression", "tex.math"),
            ("ramp top", "tex.ramp"),
            ("text top", "tex.text"),
        ] {
            let search = types.search(typed);
            let u = Usable { types: &types, in_component: false, library: &[], family: search.family };
            assert!(u.hit(kind, &search.text.to_lowercase()), "`{typed}` does not find {kind}");
        }
    }

    #[test]
    fn a_tag_finds_a_type_its_name_does_not() {
        let types = penumbra_ops::builtin_types().unwrap();
        let u = Usable { types: &types, in_component: false, library: &[], family: None };
        assert!(u.hit("geo.file", "fbx"), "the extensions geo.file reads are its tags");
        assert_eq!(u.tag("geo.file", "fbx").as_deref(), Some("fbx"));
        assert!(!u.hit("tex.blur", "fbx"));
        assert!(u.hit("tex.slope", "slope") && u.tag("tex.slope", "slope").is_none(), "by its name");
        assert!(u.hit("chan.derivative", "slope"), "and another by a tag, though a name has the text");
        assert!(u.hit("tex.from_chan", "chopto") && u.hit("tex.from_chan", "chop to"));
        assert!(!u.hit("tex.from_chan", "to"), "a tag is found from its start");
        assert!(u.hit("tex.lens_distort", "lens distort"), "spaces count as nothing");
        assert!(u.tag("tex.lens_distort", "lens distort").is_none());
        for words in ["quadReproject", "quad reproject", "off-axis", "window", "tv", "projection mapping"] {
            assert!(u.hit("view.screen_mapper", words), "{words}");
        }
    }

    #[test]
    fn a_touchdesigner_family_word_narrows_the_search_to_its_family() {
        let types = penumbra_ops::builtin_types().unwrap();
        let search = types.search("noise top");
        assert_eq!((search.text.as_str(), search.family), ("noise", Some("tex")));
        assert_eq!(types.search("chop lfo").family, Some("chan"), "at the start as well");
        assert_eq!(types.search("noise").family, None, "a plain search searches every family");
        let chop_to = types.search("chop to");
        assert_eq!((chop_to.family, chop_to.word), (None, Some("chan")), "a tag holding the word wins");
        assert_eq!(types.search("noise").word, None);
        assert_eq!(types.search("top").family, None, "the word alone is a plain search");
        for (text, kind) in
            [("osc out chop", "out.osc"), ("midi out chop", "out.midi"), ("dmx out chop", "out.dmx")]
        {
            assert_eq!(types.search(text).family, None, "{text}: its CHOP is an output here");
            assert!(types.tag_found(kind, text).is_some(), "{text}");
        }
        let u = Usable { types: &types, in_component: false, library: &[], family: search.family };
        assert!(u.hit("tex.noise", &search.text) && !u.hit("chan.noise", &search.text));
        let tabs = tabs(&types, &[]);
        let opens_from = |text: &str, active: &str| {
            let search = types.search(text);
            let family = search.word.unwrap_or_default();
            let u = Usable { types: &types, in_component: false, library: &[], family: search.family };
            let i = family_tab(&tabs, family, tab_for(&tabs, active), |i, f| {
                tab_kinds(&types, &tabs[i], &[]).iter().any(|k| in_family(k, f) && u.hit(k, &search.text))
            });
            (tabs[i].key().to_string(), search.text)
        };
        let opens = |text: &str| opens_from(text, "tex");
        let (key, text) = opens("noise top");
        assert_eq!(key, "tex");
        let kinds = tab_kinds(&types, &tabs[tab_for(&tabs, "tex")], &[]);
        let first = enter_choice(kinds.iter().map(String::as_str), u, &text);
        assert_eq!(first.as_deref(), Some("tex.noise"));
        // A tex type that the mapping tab took: its family word opens that tab.
        assert_eq!(types.search("scan top").family, Some("tex"));
        assert_eq!(opens("scan top"), ("mapping".to_string(), "scan".to_string()));
        assert_eq!(opens("zzz top").0, "tex", "no match: the family's own tab");
        assert_eq!(opens("lfo chop").0, "chan");
        // A tag finds the whole text, and the word's family has the match: its tab opens.
        assert_eq!(opens("particle pop"), ("pts".to_string(), "particle pop".to_string()));
        assert_eq!(opens_from("particle pop", "geo").0, "pts");
        // The tags found lie in other families: the active tab stays when it has one of them,
        // else the first tab with one opens.
        assert!(types.tag_found("tex.from_chan", "chop to").is_some());
        assert_eq!(opens_from("chop to", "chan").0, "tex", "chan has no match");
        assert_eq!(opens_from("chop to", "table").0, "table", "table.from_chan is a match");
        assert_eq!(opens_from("dmx out chop", "tex").0, "out");
    }

    fn keys(tabs: &[Tab]) -> Vec<&str> {
        tabs.iter().map(Tab::key).collect()
    }

    #[test]
    fn every_type_has_one_tab() {
        let types = penumbra_ops::builtin_types().unwrap();
        let tabs = tabs(&types, &[]);
        assert_eq!(
            keys(&tabs),
            [
                "tex",
                "chan",
                "audio",
                "table",
                "pts",
                "geo",
                "out",
                "script",
                "mapping",
                "simulations",
                "library"
            ],
            "no family is left without a tab"
        );
        let homes: Vec<Vec<String>> = tabs.iter().map(|t| tab_kinds(&types, t, &[])).collect();
        for kind in types.kinds().filter(|k| *k != penumbra_graph::broken::BROKEN_KIND) {
            let found: Vec<&str> = tabs
                .iter()
                .zip(&homes)
                .filter(|(_, h)| h.iter().any(|k| k == kind))
                .map(|(t, _)| t.key())
                .collect();
            assert_eq!(found.len(), 1, "{kind} is in {found:?}");
        }
        for (topic, members) in TOPICS {
            for m in members {
                let known = if m.contains('.') {
                    types.desc(m).is_some()
                } else {
                    types.kinds().any(|k| k.starts_with(&format!("{m}.")))
                };
                assert!(known, "{topic} names {m}, which is no type or family");
            }
        }
    }

    #[test]
    fn the_tabs_by_topic_hold_their_types() {
        let types = penumbra_ops::builtin_types().unwrap();
        let tabs = tabs(&types, &[]);
        let of = |key: &str| {
            let tab = tabs.iter().find(|t| t.key() == key).unwrap();
            tab_kinds(&types, tab, &[]).into_iter().filter(|k| k != GAP).collect::<Vec<_>>()
        };
        assert_eq!(
            of("mapping"),
            [
                "tex.mapper",
                "tex.surface_mapper",
                "tex.blend_weight",
                "tex.face_content",
                "tex.scan",
                "tex.scan_pattern",
                "tex.shape_content",
                "tex.shapes",
                "view.screen_mapper",
            ]
        );
        assert_eq!(
            of("simulations"),
            [
                "tex.fluid",
                "tex.liquid",
                "tex.liquid_emitter",
                "tex.render_volume",
                "vol.emitter",
                "vol.null",
                "vol.obstacle",
                "vol.smoke",
                "vol.in",
                "vol.out",
                "physics.bodies",
                "physics.field",
                "physics.joint",
                "physics.null",
                "physics.rigid_bodies",
                "physics.in",
                "physics.out"
            ]
        );
        assert!(!tabs.iter().any(|t| t.key() == "physics"), "a family a topic takes whole has no tab");
        assert!(of("table").iter().any(|k| k == "table.text"));
        assert!(of("table").iter().any(|k| k == "table.from_chan"));
        let tex = of("tex");
        for gone in
            ["tex.mapper", "tex.scan", "tex.fluid", "tex.liquid", "tex.liquid_emitter", "tex.render_volume"]
        {
            assert!(!tex.iter().any(|k| k == gone), "{gone} left tex");
        }
        for stays in ["tex.remap", "tex.feedback", "tex.scatter", "tex.blob_track"] {
            assert!(tex.iter().any(|k| k == stays), "{stays} stays in tex");
        }
        assert!(of("out").iter().any(|k| k == "out.projector"), "the output stays in out");
        assert!(of("out").iter().any(|k| k == "out.video"));
        let rendering = of("geo");
        assert!(rendering.iter().any(|k| k == "light.spot"));
        assert!(rendering.iter().any(|k| k == "light.projector"), "beside the other lights");
        assert!(!rendering.iter().any(|k| k.starts_with("vol.")));
        assert!(of("chan").iter().any(|k| k == "chan.feedback"));
    }

    #[test]
    fn a_component_whose_shelf_names_a_topic_is_in_its_tab() {
        let types = penumbra_ops::builtin_types().unwrap();
        let library = [
            offered("ripples", "penumbra", "simulations", "Waves that spread from where people stand."),
            offered("sand", "library", "Simulations/granular", "Grains that pile up."),
            offered("water", "penumbra", "scanned objects", "A box as a tank of water."),
            offered("aligned", "project", "mapping", ""),
        ];
        let tabs = tabs(&types, &library);
        let tab = |key: &str| tabs.iter().find(|t| t.key() == key).unwrap();
        let sims = tab("simulations");
        assert_eq!(sims.families.last().map(String::as_str), Some(LIBRARY), "a column of components");
        assert_eq!(names(&files_of(sims, &library)), ["ripples", "sand"], "by the shelf's first level");
        assert!(tab_kinds(&types, sims, &files_of(sims, &library)).contains(&"@sand".to_string()));
        assert_eq!(names(&files_of(tab("mapping"), &library)), ["aligned"]);
        let on_shelves = files_of(tab(LIBRARY), &library);
        assert_eq!(names(&on_shelves), ["water"], "one tab each");
        let found = shelves(&on_shelves);
        assert!(found.iter().all(|s| s.name != "simulations" && s.name != "mine"), "{found:?}");
        assert!(files_of(tab("tex"), &library).is_empty());
        let without = super::tabs(&types, &[]);
        let sims = without.iter().find(|t| t.key() == "simulations").unwrap();
        assert!(!sims.families.iter().any(|f| f == LIBRARY), "no empty column of components");
        // The search finds one by its name, its line and its shelf.
        let u = Usable { types: &types, in_component: false, library: &library, family: None };
        assert!(u.hit("@ripples", "ripp") && u.hit("@ripples", "people") && u.hit("@sand", "simul"));
    }

    #[test]
    fn a_type_opens_its_tab_and_the_search_finds_it_from_any() {
        let types = penumbra_ops::builtin_types().unwrap();
        let tabs = tabs(&types, &[]);
        let at = |wanted: &str| tabs[tab_for(&tabs, wanted)].key();
        assert_eq!(at("tex.noise"), "tex");
        assert_eq!(at("tex.scan"), "mapping");
        assert_eq!(at("out.projector"), "out");
        assert_eq!(at("out.video"), "out");
        assert_eq!(at("vol.smoke"), "simulations");
        assert_eq!(at("tex.liquid"), "simulations");
        assert_eq!(at("tex.liquid_emitter"), "simulations");
        assert_eq!(at("vol"), "simulations", "a family a topic takes whole");
        assert_eq!(at("physics.rigid_bodies"), "simulations");
        assert_eq!(at("physics.bodies"), "simulations");
        assert_eq!(at("physics.field"), "simulations");
        assert_eq!(at("light"), "geo");
        assert_eq!(at("mapping"), "mapping");
        assert_eq!(at("nothing"), "tex");
        let u = Usable { types: &types, in_component: false, library: &[], family: None };
        let matched = |text: &str| -> Vec<bool> {
            tabs.iter().map(|t| tab_kinds(&types, t, &[]).iter().any(|k| u.hit(k, text))).collect()
        };
        let with = |text: &str| -> Vec<&str> {
            tabs.iter().zip(matched(text)).filter(|(_, m)| *m).map(|(t, _)| t.key()).collect()
        };
        assert_eq!(with("scan pattern"), ["mapping"]);
        assert_eq!(with("smoke"), ["simulations"]);
        assert_eq!(with("projector"), ["geo", "out", "mapping"], "both projectors, and the scan by its tag");
        for text in ["simulation", "physics"] {
            assert!(with(text).contains(&"simulations"), "{text}: {:?}", with(text));
        }
        for text in ["projection mapping", "corner pin", "structured light", "edge blend"] {
            assert!(with(text).contains(&"mapping"), "{text}: {:?}", with(text));
        }
        // Tab from tex passes over every tab without a match.
        let smoke = matched("smoke");
        assert_eq!(tabs[next_tab(&smoke, 0, false, |m| *m)].key(), "simulations");
        assert_eq!(tabs[next_tab(&smoke, 8, true, |m| *m)].key(), "simulations", "and round");
    }

    #[test]
    fn tab_passes_over_tabs_without_a_match() {
        let tabs = [false, true, false, true];
        let next = |active: usize, back: bool| next_tab(&tabs, active, back, |t| *t);
        assert_eq!(next(1, false), 3);
        assert_eq!(next(3, false), 1, "all the way round");
        assert_eq!(next(1, true), 3, "Shift+Tab goes back");
        assert_eq!(next(0, true), 3);
        assert_eq!(next_tab(&[true, false], 0, false, |t| *t), 0, "the only match stays");
        assert_eq!(next_tab(&[false, false, false], 0, false, |t| *t), 1, "no match: the next one");
        assert_eq!(next_tab(&[false, false, false], 0, true, |t| *t), 2);
        assert_eq!(next_tab::<bool>(&[], 0, false, |t| *t), 0);
    }

    #[test]
    fn enter_takes_the_exact_name_before_one_that_only_contains_it() {
        let types = penumbra_ops::builtin_types().unwrap();
        let u = Usable { types: &types, in_component: false, library: &[], family: None };
        let kinds = ["tex.denoise", "tex.level", "tex.noise", "tex.lens_distort", "geo.file"];
        let choice = |f: &str| enter_choice(kinds.iter().copied(), u, f);
        assert_eq!(choice("noise").as_deref(), Some("tex.noise"));
        assert_eq!(choice("nois").as_deref(), Some("tex.noise"), "a name starting with the text");
        assert_eq!(choice("oise").as_deref(), Some("tex.denoise"), "else the first containing it");
        assert_eq!(choice("lens distort").as_deref(), Some("tex.lens_distort"));
        assert_eq!(choice("fbx").as_deref(), Some("geo.file"), "a tag last");
        assert_eq!(choice("zzz"), None);
    }

    /// What someone who comes for projection mapping types, and the node Enter creates then in
    /// the `mapping` tab.
    #[test]
    fn the_words_for_mapping_create_the_node_that_does_it() {
        let types = penumbra_ops::builtin_types().unwrap();
        let tabs = tabs(&types, &[]);
        let u = Usable { types: &types, in_component: false, library: &[], family: None };
        let kinds = tab_kinds(&types, &tabs[tab_for(&tabs, "mapping")], &[]);
        let choice = |f: &str| enter_choice(kinds.iter().map(String::as_str), u, f);
        for text in ["kantan", "kantan mapper", "kantanmapper", "surface mapper"] {
            assert_eq!(choice(text).as_deref(), Some("tex.surface_mapper"), "{text}");
        }
        for text in ["corner pin", "stoner", "projection mapping", "keystone"] {
            assert_eq!(choice(text).as_deref(), Some("tex.mapper"), "{text}");
        }
    }
}
