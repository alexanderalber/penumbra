//! Opening and creating projects while the app runs (`project.open`, `project.new`,
//! `project.save_as`, `project.demo`, `project.examples`, `project.example`, `project.recent`),
//! the demo project, the shipped examples and the list of recent projects.
//!
//! A project is a directory with a `project.ron`. Opening one switches the running engine over
//! ([`Engine::open_project`]); the window, the GPU and the outputs stay.
//!
//! The recent projects are a small JSON file in the user's data directory
//! ([`default_recent_file`]), newest first. The demo project is left out: the menu offers it
//! separately. So are the examples, which the menu lists too. The same file names the project
//! open last, whichever it was (the demo and the examples included), which a start without
//! arguments opens again ([`read_last`]).
//!
//! The examples ship in an `examples` folder ([`penumbra_core::shipped`] says where). penumbra saves into the project it has open, so an example is
//! not opened in place but copied into `examples` in [`data_dir`]. That copy is made afresh on
//! every open, as is the demo: whatever was changed, saved node state and the editor layout
//! included, goes, so a broken experiment never outlives a reopen. Within a run both save as
//! usual. "Save copy as" (`project.save_as`) turns either into a project of the user's own.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use penumbra_core::Error;
use penumbra_graph::NodeTypes;
use penumbra_project::{BACKUP_NAME, Content, FILE_NAME, Session, TEMP_NAME};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::command::{CommandError, FnCommand, Registry, args};
use crate::copying::{self, refuse_occupied};
use crate::engine::{Engine, NOT_SAVED, Unsaved};

/// How many recent projects are kept.
pub const RECENT_MAX: usize = 12;
/// A larger recent file is not read (it is a few hundred bytes when penumbra wrote it).
const RECENT_MAX_BYTES: u64 = 256 * 1024;

/// Content of a new demo project: reaction-diffusion growing around the title. Noise seeds a
/// feedback loop of blur and sharpen, which grows spots and stripes; the title, blurred into a
/// shield, keeps the pattern out of the letters.
pub const DEMO: &str = r##"(
    version: 2,
    nodes: {
        "/noise": (kind: "tex.noise", params: {"width": 640, "height": 360, "keep_size": true, "frequency": 1.27, "octaves": 1, "speed": 0.05}, pos: [600.0, 0.0]),
        "/paper": (kind: "tex.constant", params: {"width": 640, "height": 360, "keep_size": true, "color": [1.0, 1.0, 1.0, 1.0]}, pos: [0.0, 56.0]),
        "/title": (kind: "tex.text", params: {"text": "penumbra", "size": 110.0, "style": "Bold", "color": [0.0, 0.0, 0.0, 1.0], "width": 640, "height": 360, "keep_size": true}, pos: [0.0, 184.0]),
        "/stencil": (kind: "tex.composite", inputs: {"in0": "paper", "in1": "title"}, pos: [200.0, 131.0]),
        "/soften": (kind: "tex.blur", params: {"size": 8.0}, inputs: {"in": "stencil"}, pos: [400.0, 131.0]),
        "/shield": (kind: "tex.level", params: {"gamma": 0.1}, inputs: {"in": "soften"}, pos: [600.0, 131.0]),
        "/seed": (kind: "tex.composite", params: {"op": "multiply"}, inputs: {"in0": "noise", "in1": "shield"}, pos: [800.0, 22.0]),
        "/loop": (kind: "tex.feedback", inputs: {"initial": "seed", "previous": "drift"}, pos: [1000.0, 0.0]),
        "/mix": (kind: "tex.cross", params: {"cross": 0.529}, inputs: {"a": "loop", "b": "seed"}, pos: [1200.0, 29.0]),
        "/blur": (kind: "tex.blur", params: {"size": 6.0}, inputs: {"in": "mix"}, pos: [1400.0, 29.0]),
        "/sharpen": (kind: "tex.shader", params: {"file": "sharpen.wgsl", "amount": 0.99}, inputs: {"in0": "blur"}, pos: [1600.0, 54.0]),
        "/keep": (kind: "tex.composite", params: {"op": "multiply"}, inputs: {"in0": "sharpen", "in1": "shield"}, pos: [1800.0, 112.0]),
        "/drift": (kind: "tex.transform", inputs: {"in": "keep"}, binds: {"rotate": "wobble"}, pos: [2000.0, 112.0]),
        "/wobble": (kind: "chan.noise", params: {"frequency": 0.01, "amplitude": 0.04}, pos: [1800.0, 462.0]),
        "/full": (kind: "tex.fit", params: {"fit": "stretch"}, inputs: {"in": "drift"}, pos: [2200.0, 112.0]),
        "/palette0": (kind: "tex.ramp", params: {"width": 256, "height": 1, "keys": "0 0.8308 0.624 0.1878\n0.1 0.8308 0.624 0.1878\n0.3 0.6867 0.1046 0.0561\n0.5 0.521 0.0222 0.0545\n0.7 0.0887 0.0176 0.0382\n0.9 0.0865 0.1845 0.1946\n1 0.0865 0.1845 0.1946"}, pos: [2000.0, 241.0]),
        "/palette1": (kind: "tex.ramp", params: {"width": 256, "height": 1, "keys": "0 0.0529 0.0482 0.0685\n0.1 0.0529 0.0482 0.0685\n0.3 0.1714 0.1221 0.1559\n0.5 0.4452 0.2159 0.227\n0.7 0.8632 0.4508 0.3372\n0.9 0.9216 0.7682 0.5089\n1 0.9216 0.7682 0.5089"}, pos: [2000.0, 369.0]),
        "/palette2": (kind: "tex.ramp", params: {"width": 256, "height": 1, "keys": "0 0.0343 0.0395 0.0395\n0.1 0.0343 0.0395 0.0395\n0.3 0.0 0.1144 0.147\n0.5 0.0 0.2582 0.3372\n0.7 0.0 0.4508 0.5972\n0.9 0.0 0.7305 0.9647\n1 0.0 0.7305 0.9647"}, pos: [2000.0, 498.0]),
        "/palette3": (kind: "tex.ramp", params: {"width": 256, "height": 1, "keys": "0 0.0296 0.0 0.0296\n0.1 0.0296 0.0 0.0296\n0.3 0.0648 0.0 0.0648\n0.5 0.117 0.0091 0.0648\n0.7 0.521 0.0648 0.0648\n0.9 0.8632 0.1683 0.0529\n1 0.8632 0.1683 0.0529"}, pos: [2000.0, 626.0]),
        "/palettes": (kind: "tex.switch", params: {"blend": true}, inputs: {"in0": "palette0", "in1": "palette1", "in2": "palette2", "in3": "palette3"}, pos: [2200.0, 439.0]),
        "/show": (kind: "tex.lookup", inputs: {"in": "full", "lut": "palettes"}, pos: [2400.0, 277.0]),
        "/about_loop": (kind: "ui.note", params: {"text": "# Reaction-diffusion\nEvery frame, the loop from `loop` to `drift` blurs and sharpens its own last picture. Spots and stripes grow out of the noise in `seed`.\n- `amount` on `sharpen` sets the pattern: try 1 or 0.97\n- `cross` on `mix` sets how much of `seed` comes back each frame", "width": 790, "height": 130}, pos: [1000.0, -151.0]),
        "/about_title": (kind: "ui.note", params: {"text": "# The title stays clear\n`shield` is black inside the letters and white around them. `seed` and `keep` are multiplied by it, so no pattern grows in the letters. Change the word in `title`.", "width": 550, "height": 95}, pos: [200.0, 310.0]),
        "/about_colours": (kind: "ui.note", params: {"text": "# Colours\n`palettes` holds four colour ramps. `show` colours the grey pattern with the ramp that `index` on `palettes` picks; between two whole numbers it blends them.", "width": 330, "height": 115}, pos: [2200.0, 580.0]),
        "/about_seed": (kind: "ui.note", params: {"text": "# Seed\n`noise` changes slowly (`speed` 0.05). `seed` is `noise` times `shield`. It starts the loop and comes back into it through `mix`.\n- `frequency` on `noise`: size of the first spots", "width": 560, "height": 115}, pos: [400.0, -150.0]),
        "/about_motion": (kind: "ui.note", params: {"text": "# Motion\n`wobble` sets `rotate` on `drift`: a few hundredths of a degree, wandering. The loop adds up the turns. The pattern swirls slowly.\n- `amplitude` on `wobble`: 0 stops the swirl", "width": 420, "height": 135}, pos: [1550.0, 540.0]),
        "/about_size": (kind: "ui.note", params: {"text": "# Size\nThe loop runs at 640x360 (`keep_size` on `noise`, `paper`, `title`). `full` stretches the result to the output size.", "width": 520, "height": 95}, pos: [1830.0, -150.0]),
    },
)"##;

/// The demo's shader, written next to the project when missing.
pub const DEMO_SHADER: &str =
    "// A strong 5 x 5 sharpen, clamped to 0..1. With a blur before it in a feedback loop, the pair
// grows reaction-diffusion patterns: spots and stripes. Edit and save: the node reloads.
// The kernel is binomial with its centre replaced, divided by its sum. The pattern only forms
// near a threshold of blur against sharpen: try amount 1, or 0.97.
// @param amount float = 1 0..1.3 -- 1: centre -225 (sum -5), 0: centre -840
@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    var b = array<f32, 5>(1.0, 4.0, 6.0, 4.0, 1.0);
    let centre = -840.0 + params.amount * 615.0;
    var sum = vec4f(0.0);
    var total = 0.0;
    for (var j = 0; j < 5; j++) {
        for (var i = 0; i < 5; i++) {
            var w = b[i] * b[j];
            if (i == 2 && j == 2) {
                w = centre;
            }
            let uv = v.uv + vec2f(f32(i - 2), f32(j - 2)) * pn.texel;
            sum += w * textureSampleLevel(in0, pn_clamp, uv, 0.0);
            total += w;
        }
    }
    let s = select(sum, sum / total, abs(total) > 1e-3);
    return clamp(s, vec4f(0.0), vec4f(1.0));
}
";

/// penumbra's directory in the user's data directory: `%LOCALAPPDATA%\penumbra` on Windows,
/// `$XDG_DATA_HOME/penumbra` (or `~/.local/share/penumbra`) elsewhere. Outside any repository,
/// so autosave never touches tracked files.
pub fn data_dir() -> Result<PathBuf, Error> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("LOCALAPPDATA").ok_or_else(|| Error::new("LOCALAPPDATA is not set"))?
    } else {
        match var("XDG_DATA_HOME") {
            Some(d) => d,
            None => var("HOME")
                .ok_or_else(|| Error::new("neither XDG_DATA_HOME nor HOME is set"))?
                .join(".local/share"),
        }
    };
    Ok(base.join("penumbra"))
}

/// The demo project's directory, `demo` in [`data_dir`].
pub fn demo_dir() -> Result<PathBuf, Error> {
    Ok(data_dir()?.join("demo"))
}

/// Where opened examples are copied to, `examples` in [`data_dir`].
pub fn examples_copy_dir() -> Result<PathBuf, Error> {
    Ok(data_dir()?.join("examples"))
}

/// The shipped `examples` directory: in one of [`penumbra_core::shipped::places`], the
/// first one holding examples (cargo keeps an `examples` directory of its own beside the
/// executable in a checkout).
pub fn examples_source() -> Option<PathBuf> {
    penumbra_core::shipped::places()
        .into_iter()
        .map(|d| d.join("examples"))
        .find(|d| !list_examples(d).is_empty())
}

/// The examples in `source`: its subdirectories holding a project file, by name.
pub fn list_examples(source: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(source) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.path().join(FILE_NAME).is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    names.sort();
    names
}

/// Where the copy of example `name` from `source` goes in `copies`; an error unless `source`
/// has that example (so `name` cannot reach outside `copies`).
fn example_copy(source: &Path, name: &str, copies: &Path) -> Result<PathBuf, Error> {
    if !list_examples(source).iter().any(|n| n == name) {
        return Err(Error::new(format!("there is no example named `{name}` in {}", source.display())));
    }
    Ok(copies.join(name))
}

/// Makes the copy of example `name` from `source` in `copies` afresh: whatever the folder held
/// (changes, saved state, layout) goes first.
pub fn copy_example(source: &Path, name: &str, copies: &Path) -> Result<PathBuf, Error> {
    let to = example_copy(source, name, copies)?;
    clear_dir(&to)?;
    copying::begin(&to)?;
    copying::tree(&source.join(name), &to, &[])?;
    Ok(to)
}

/// Deletes everything inside `dir` (missing is fine). The directory itself stays, since a
/// file watcher may still hold it open. Only for the demo and the examples' copies in
/// [`data_dir`]: a folder the user picked may hold anything ([`crate::copying`]).
fn clear_dir(dir: &Path) -> Result<(), Error> {
    let fail = |p: &Path, e: std::io::Error| Error::new(format!("cannot delete {}: {e}", p.display()));
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(fail(dir, e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| fail(dir, e))?;
        let path = entry.path();
        let is_dir = entry.file_type().map_err(|e| fail(&path, e))?.is_dir();
        if is_dir {
            std::fs::remove_dir_all(&path).map_err(|e| fail(&path, e))?;
        } else {
            std::fs::remove_file(&path).map_err(|e| fail(&path, e))?;
        }
    }
    Ok(())
}

/// Whether `dir` is the demo project.
pub fn is_demo(dir: &Path) -> bool {
    demo_dir().is_ok_and(|demo| same_dir(&demo, dir))
}

/// The example whose copy `dir` is, by name.
pub fn example_of(dir: &Path) -> Option<String> {
    let copies = examples_copy_dir().ok()?;
    let dir = absolute(dir);
    if !same_dir(&copies, dir.parent()?) {
        return None;
    }
    dir.file_name()?.to_str().map(str::to_string)
}

/// Whether `dir` is made afresh on every open (the demo or a copy of an example), so changes
/// there do not outlive a reopen. The menu lists these on their own, not among the recent ones.
pub fn starts_fresh(dir: &Path) -> bool {
    is_demo(dir) || example_of(dir).is_some()
}

/// The list of recent projects, `recent.json` in [`data_dir`].
pub fn default_recent_file() -> Result<PathBuf, Error> {
    Ok(data_dir()?.join("recent.json"))
}

/// Writes the demo's shader into `dir` if it is missing; returns the demo content, the
/// template for a demo project without a project file.
pub fn prepare_demo(dir: &Path, types: &NodeTypes) -> Result<Content, Error> {
    let shader = dir.join("sharpen.wgsl");
    if !shader.exists() {
        std::fs::create_dir_all(dir).map_err(|e| Error::new(format!("{}: {e}", dir.display())))?;
        std::fs::write(&shader, DEMO_SHADER).map_err(|e| Error::new(format!("{}: {e}", shader.display())))?;
    }
    penumbra_project::parse(DEMO, types).map_err(|e| e.context("demo"))
}

/// Makes the demo project in `dir` afresh: whatever the folder held goes, the shader is written
/// again; returns the content its project file is to be made from.
pub fn fresh_demo(dir: &Path, types: &NodeTypes) -> Result<Content, Error> {
    clear_dir(dir)?;
    prepare_demo(dir, types)
}

/// Makes `dir` afresh if it is the demo or an example's copy, for a start that opens it again;
/// returns the template for a missing project file. Other projects are left alone.
pub fn refresh(dir: &Path, types: &NodeTypes) -> Result<Content, Error> {
    if is_demo(dir) {
        return fresh_demo(dir, types);
    }
    if let Some(name) = example_of(dir) {
        let source = examples_source().ok_or_else(|| Error::new("no examples folder beside penumbra"))?;
        copy_example(&source, &name, &examples_copy_dir()?)?;
    }
    Ok(Content::default())
}

/// `dir` made absolute (not resolved through links), for comparing and listing.
fn absolute(dir: &Path) -> PathBuf {
    std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// `dir` as compared: absolute, lower case on Windows.
fn comparable(dir: &Path) -> PathBuf {
    let dir = absolute(dir);
    if cfg!(windows) { PathBuf::from(dir.to_string_lossy().to_lowercase()) } else { dir }
}

/// Where `dir` really is, every link on the way followed. What does not exist yet has no links.
fn real(dir: &Path) -> PathBuf {
    let mut real = PathBuf::new();
    for part in absolute(dir).components() {
        if part == Component::ParentDir {
            real.pop();
            continue;
        }
        real.push(part);
        // `C:` without its root would be the current folder there.
        if real.has_root()
            && let Ok(found) = real.canonicalize()
        {
            real = found;
        }
    }
    real
}

/// Whether `inner` really is `outer` or lies below it.
fn within(inner: &Path, outer: &Path) -> bool {
    comparable(&real(inner)).starts_with(comparable(&real(outer)))
}

/// Whether two project directories are the same (case-insensitive on Windows).
pub fn same_dir(a: &Path, b: &Path) -> bool {
    let (a, b) = (absolute(a), absolute(b));
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

#[derive(Default, serde::Serialize, Deserialize)]
struct RecentFile {
    #[serde(default)]
    projects: Vec<PathBuf>,
    /// The project open last, also when it is the demo or an example.
    #[serde(default)]
    last: Option<PathBuf>,
}

/// The recent file with every entry, also those whose project is gone. A missing, large or
/// broken file is an empty one.
fn read_file(file: &Path) -> RecentFile {
    let too_large = std::fs::metadata(file).map(|m| m.len() > RECENT_MAX_BYTES).unwrap_or(true);
    if too_large {
        return RecentFile::default();
    }
    let Ok(text) = std::fs::read_to_string(file) else { return RecentFile::default() };
    let mut recent = serde_json::from_str::<RecentFile>(&text).unwrap_or_default();
    recent.projects.truncate(RECENT_MAX);
    recent
}

/// The recent projects in `file`, newest first, only those that still have a project file.
pub fn read_recent(file: &Path) -> Vec<PathBuf> {
    read_file(file).projects.into_iter().filter(|d| d.join(FILE_NAME).is_file()).collect()
}

/// The project open last according to `file`, if it still has a project file.
pub fn read_last(file: &Path) -> Option<PathBuf> {
    read_file(file).last.filter(|d| d.join(FILE_NAME).is_file())
}

/// Notes `dir` as the project open last and puts it on top of the recent projects in `file` (the
/// demo project and the examples are left out of that list).
pub fn remember(file: &Path, dir: &Path) -> Result<(), Error> {
    let dir = absolute(dir);
    let mut recent = read_file(file);
    recent.last = Some(dir.clone());
    if !starts_fresh(&dir) {
        recent.projects.retain(|d| !same_dir(d, &dir) && d.join(FILE_NAME).is_file());
        recent.projects.insert(0, dir);
        recent.projects.truncate(RECENT_MAX);
    }
    let text =
        serde_json::to_string_pretty(&recent).map_err(|e| Error::new(format!("recent projects: {e}")))?;
    crate::show::write_atomic(file, &text).map_err(|e| Error::new(format!("cannot write {}", e.0)))
}

/// What opening a project did, for the reply and the status bar.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Opened {
    pub dir: String,
    /// `false` when the project was open already.
    pub switched: bool,
}

/// Switches to the project in `dir` (made from `template` when it has no project file).
fn switch(engine: &Arc<Engine>, dir: &Path, template: &Content, unsaved: Unsaved) -> Result<Opened, Error> {
    refuse_bundle(dir)?;
    let shown = absolute(dir).display().to_string();
    let old = engine.session();
    if same_dir(old.dir(), dir) {
        return Ok(Opened { dir: shown, switched: false });
    }
    // Before the new project's file is made: a refused switch leaves nothing behind.
    if unsaved == Unsaved::Refuse {
        let saved = old.save_changes(std::time::Instant::now());
        saved.map_err(|e| Error::new(format!("{NOT_SAVED}: {e}")))?;
    }
    let types = engine.types().clone();
    let session = Arc::new(Session::open(&absolute(dir), types, template)?);
    engine.open_project(session, unsaved)?;
    log::info!("project: {shown}");
    Ok(Opened { dir: shown, switched: true })
}

/// Opens the existing project in `dir`.
pub fn open(engine: &Arc<Engine>, dir: &Path, unsaved: Unsaved) -> Result<Opened, Error> {
    if !dir.join(FILE_NAME).is_file() {
        return Err(Error::new(format!(
            "{} holds no {FILE_NAME}; project.new makes a project there",
            dir.display()
        )));
    }
    switch(engine, dir, &Content::default(), unsaved)
}

/// Whether a new project may go to `dir`.
fn check_new(dir: &Path) -> Result<(), Error> {
    refuse_afresh(dir)?;
    if dir.join(FILE_NAME).exists() {
        return Err(Error::new(format!("{} is a project already; project.open opens it", dir.display())));
    }
    if dir.is_file() {
        return Err(Error::new(format!("{} is a file, not a directory", dir.display())));
    }
    Ok(())
}

/// Makes an empty project in `dir` (created if missing; other files there stay) and opens it.
pub fn create(engine: &Arc<Engine>, dir: &Path, unsaved: Unsaved) -> Result<Opened, Error> {
    check_new(dir)?;
    switch(engine, dir, &Content::default(), unsaved)
}

/// Switches to `dir` after `fill` made it afresh (and returned the template for its project
/// file). That happens once the open project is closed, so the open project may be `dir`
/// itself; its closing state snapshot is skipped then, and changes that cannot be written do
/// not hold it up, since the folder is replaced anyway.
pub(crate) fn open_fresh<F>(
    engine: &Arc<Engine>,
    dir: &Path,
    unsaved: Unsaved,
    fill: F,
) -> Result<Opened, Error>
where
    F: FnOnce(&Path) -> Result<Content, Error>,
{
    let target = absolute(dir);
    let shown = target.display().to_string();
    let (old, generation) = engine.current();
    let reopen = same_dir(old.dir(), &target);
    let types = engine.types().clone();
    let unsaved = if reopen { Unsaved::Discard(generation) } else { unsaved };
    engine.replace_project(!reopen, unsaved, move || {
        let template = fill(&target)?;
        Ok(Arc::new(Session::open(&target, types, &template)?))
    })?;
    log::info!("project (fresh): {shown}");
    Ok(Opened { dir: shown, switched: true })
}

/// Opens the demo project, made afresh (also when it is open: then it starts over).
pub fn open_demo(engine: &Arc<Engine>, unsaved: Unsaved) -> Result<Opened, Error> {
    let dir = demo_dir()?;
    let types = engine.types().clone();
    open_fresh(engine, &dir, unsaved, move |d| fresh_demo(d, &types))
}

/// Opens the shipped example `name` from a fresh copy in the user's data directory (also when
/// it is open: then it starts over).
pub fn open_example(engine: &Arc<Engine>, name: &str, unsaved: Unsaved) -> Result<Opened, Error> {
    let source = examples_source().ok_or_else(|| Error::new("no examples folder beside penumbra"))?;
    let copies = examples_copy_dir()?;
    let dir = example_copy(&source, name, &copies)?;
    open_fresh(engine, &dir, unsaved, |_| copy_example(&source, name, &copies).map(|_| Content::default()))
}

/// An error for the folders of the demo and the examples and everything in them: opening the demo
/// or an example deletes what is there.
fn refuse_afresh(dir: &Path) -> Result<(), Error> {
    if [demo_dir(), examples_copy_dir()].iter().flatten().any(|afresh| within(dir, afresh)) {
        return Err(Error::new(format!(
            "{} belongs to the demo and the examples, which are made afresh on every open; pick another folder",
            dir.display()
        )));
    }
    Ok(())
}

/// An error for a folder inside the macOS app penumbra runs from, such as a shipped example: an
/// open project writes into its folder, and a changed app no longer matches its signature.
pub fn refuse_bundle(dir: &Path) -> Result<(), Error> {
    match penumbra_core::shipped::bundle() {
        Some(app) => refuse_inside(dir, &app),
        None => Ok(()),
    }
}

fn refuse_inside(dir: &Path, app: &Path) -> Result<(), Error> {
    if !within(dir, app) {
        return Ok(());
    }
    Err(Error::new(format!(
        "{} is inside the app {}, where nothing may change; project.example opens a copy of a shipped example, for anything else pick another folder",
        dir.display(),
        app.display()
    )))
}

/// Whether a copy of the project in `current` may go to `target`.
fn check_target(target: &Path, current: &Path) -> Result<(), Error> {
    if target.is_file() {
        return Err(Error::new(format!("{} is a file, not a folder", target.display())));
    }
    refuse_bundle(target)?;
    refuse_afresh(target)?;
    refuse_occupied(target)?;
    if within(target, current) {
        return Err(Error::new("the copy cannot go inside the project itself"));
    }
    Ok(())
}

/// Writes the open project into `dir` (new, or an empty folder) and switches to the copy, a
/// project like any other. Everything in the project folder goes along (shaders, scripts,
/// media, the layout) except the state folder, of which only the latest snapshot is taken, so
/// feedback loops and locked nodes go on where they were. Changes the open project cannot write
/// (its disk is full) go into the copy only. When it fails, nothing is deleted: what is copied by
/// then stays, and the error names the folder.
pub fn save_copy(engine: &Arc<Engine>, dir: &Path) -> Result<Opened, Error> {
    let target = absolute(dir);
    let (project, generation) = engine.current();
    let current = absolute(project.dir());
    check_target(&target, &current)?;
    let shown = target.display().to_string();
    let types = engine.types().clone();
    let mut copied = false;
    let opened = engine.replace_project(true, Unsaved::Discard(generation), || {
        // The old project is closed by now: its state is on disk, and its changes are unless
        // they could not be written.
        copying::begin(&target)?;
        let changes = copy_project(&project, &current, &target)
            .map_err(|e| Error::new(format!("{e}. An unfinished copy stays in {shown}")))?;
        copied = true;
        open_copy(&target, types, changes.as_deref())
    });
    if copied {
        opened.map_err(|e| Error::new(format!("{e}. The copy in {shown} is finished but did not open")))?;
    } else {
        opened?;
    }
    log::info!("project (copy): {shown}");
    Ok(Opened { dir: shown, switched: true })
}

/// Opens the copy in `target`. `changes`: what was written as its project file when no other file
/// holds that. The project that has them is let go only when the copy opened with them.
fn open_copy(target: &Path, types: Arc<NodeTypes>, changes: Option<&str>) -> Result<Arc<Session>, Error> {
    let session = Session::open(target, types, &Content::default())?;
    if changes.is_some_and(|text| !session.loaded(text)) {
        return Err(Error::new(format!("the {FILE_NAME} there does not hold what was written into it")));
    }
    Ok(Arc::new(session))
}

/// Copies the closed `project` in `current` to `target`, for [`save_copy`]. Returns the project
/// file's text when it has changes that `current` does not hold.
fn copy_project(project: &Session, current: &Path, target: &Path) -> Result<Option<String>, Error> {
    // The document, when the file does not hold all of it.
    let changes = if project.has_changes() { Some(project.copy_text()?) } else { None };
    let file = current.join(FILE_NAME);
    let there = std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file());
    let backup = there && changes.as_ref().is_some_and(|c| c.keep_file);
    let mut skip = vec![crate::state::DIR, TEMP_NAME, FILE_NAME];
    if backup {
        skip.push(BACKUP_NAME);
    }
    copying::tree(current, target, &skip)?;
    let latest = crate::state::dir_of(current).join(crate::state::LATEST);
    if latest.is_file() {
        let state = target.join(crate::state::DIR);
        copying::dir(&state)?;
        copying::file(&latest, &state.join(crate::state::LATEST))?;
    }
    if backup {
        copying::file(&file, &target.join(BACKUP_NAME))?;
    }
    // Last: a copy that is not whole does not look like a project.
    match &changes {
        Some(changes) => copying::project_file(target, changes.text.as_bytes())?,
        None if there => {
            let open = std::fs::File::open(&file);
            copying::project_file(target, open.map_err(|e| Error::new(format!("{}: {e}", file.display())))?)?;
        }
        None => {}
    }
    Ok(changes.map(|c| c.text))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameArg {
    name: String,
    #[serde(default)]
    discard: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirArg {
    dir: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenArg {
    dir: PathBuf,
    #[serde(default)]
    discard: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscardArg {
    #[serde(default)]
    discard: bool,
}

/// What `discard` of a command that opens a project asks for, about the project open now.
fn unsaved(e: &Engine, discard: bool) -> Unsaved {
    if discard { Unsaved::Discard(e.generation()) } else { Unsaved::Refuse }
}

/// The reply of the commands that open a project; with the nodes that loaded under a new kind
/// name and what the project opened without, when there are any.
fn reply(e: &Engine, r: Result<Opened, Error>) -> Result<Json, CommandError> {
    let opened = r.map_err(|err| {
        if err.0.starts_with(NOT_SAVED) {
            CommandError(format!(
                "{err}. Clear the cause, or keep them in a copy elsewhere with project.save_as; discard: true \
                 opens the other project without them"
            ))
        } else {
            err.into()
        }
    })?;
    let mut out = json!({"dir": opened.dir, "switched": opened.switched});
    let status = e.session().status(std::time::Instant::now());
    let mut notes = Vec::new();
    if let Some(obj) = out.as_object_mut() {
        if !status.renamed.is_empty() {
            obj.insert("renamed".into(), json!(status.renamed));
            notes.push(
                "these nodes name an old kind and loaded as the new one; the next save writes the new name",
            );
        }
        if !status.left_out.is_empty() {
            obj.insert("left_out".into(), json!(status.left_out));
            notes.push(
                "the project opened without the parts in left_out, each with the reason; the file keeps them \
                 until the next save, which copies it to project.ron.bak first",
            );
        }
        if !notes.is_empty() {
            obj.insert("note".into(), json!(notes.join(". ")));
        }
    }
    Ok(out)
}

/// Registers `project.open`, `project.new`, `project.save_as`, `project.demo`,
/// `project.examples`, `project.example` and `project.recent`.
pub fn register(registry: &mut Registry, engine: &Arc<Engine>) {
    let e = Arc::clone(engine);
    registry.register(FnCommand::new(
        "project.open",
        "Close this project (state saved, changes written) and open the one in dir. Refused when the changes cannot be written; discard: true goes on without them; {dir, discard?}",
        move |p| {
            let a: OpenArg = args(p)?;
            reply(&e, open(&e, &a.dir, unsaved(&e, a.discard)))
        },
    ));
    let e = Arc::clone(engine);
    registry.register(FnCommand::new(
        "project.new",
        "Make an empty project in dir (created if missing, must hold no project.ron) and open it; discard as in project.open; {dir, discard?}",
        move |p| {
            let a: OpenArg = args(p)?;
            reply(&e, create(&e, &a.dir, unsaved(&e, a.discard)))
        },
    ));
    let e = Arc::clone(engine);
    registry.register(FnCommand::new(
        "project.save_as",
        "Copy the open project (its files and the latest state snapshot) into dir (new or empty) and open the copy, a project of its own. Changes this project cannot write (a full disk) go into the copy; {dir}",
        move |p| reply(&e, save_copy(&e, &args::<DirArg>(p)?.dir)),
    ));
    let e = Arc::clone(engine);
    registry.register(FnCommand::new(
        "project.demo",
        "Open the demo project, made afresh: changes, state and layout from before are gone; discard as in project.open; {discard?}",
        move |p| {
            let a: DiscardArg = args(p)?;
            reply(&e, open_demo(&e, unsaved(&e, a.discard)))
        },
    ));
    registry.register(FnCommand::new(
        "project.examples",
        "The examples shipped with penumbra, by name, and where they lie",
        move |p| {
            args::<crate::commands::Empty>(p)?;
            let source = examples_source();
            let names = source.as_deref().map(list_examples).unwrap_or_default();
            Ok(json!({"examples": names, "dir": source.map(|d| d.display().to_string())}))
        },
    ));
    let e = Arc::clone(engine);
    registry.register(FnCommand::new(
        "project.example",
        "Open a shipped example from a fresh copy in the user's data folder (the shipped one stays \
         as it is). Changes last until the example is opened again; project.save_as keeps them; discard as in project.open; {name, discard?}",
        move |p| {
            let a: NameArg = args(p)?;
            reply(&e, open_example(&e, &a.name, unsaved(&e, a.discard)))
        },
    ));
    let e = Arc::clone(engine);
    registry.register(FnCommand::new(
        "project.recent",
        "Recently opened projects, newest first (the demo is not listed), and the open one",
        move |p| {
            args::<crate::commands::Empty>(p)?;
            let recent: Vec<String> = e.recent().iter().map(|d| d.display().to_string()).collect();
            Ok(json!({"recent": recent, "open": absolute(e.session().dir()).display().to_string()}))
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use penumbra_core::scratch::ScratchDir;

    fn temp(name: &str) -> ScratchDir {
        ScratchDir::new(&format!("projects-{name}")).unwrap()
    }

    #[test]
    fn recent_list_keeps_the_newest_first_and_drops_what_is_gone() {
        let root = temp("recent");
        let file = root.join("recent.json");
        let dirs: Vec<PathBuf> = (0..3).map(|i| root.join(format!("p{i}"))).collect();
        for d in &dirs {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join(FILE_NAME), "(version: 1)").unwrap();
            remember(&file, d).unwrap();
        }
        remember(&file, &dirs[0]).unwrap();
        let list = read_recent(&file);
        assert_eq!(list.len(), 3);
        assert!(same_dir(&list[0], &dirs[0]));
        assert!(same_dir(&list[1], &dirs[2]));
        std::fs::remove_file(dirs[2].join(FILE_NAME)).unwrap();
        assert_eq!(read_recent(&file).len(), 2);
        for i in 0..RECENT_MAX + 3 {
            let d = root.join(format!("q{i}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(FILE_NAME), "(version: 1)").unwrap();
            remember(&file, &d).unwrap();
        }
        assert_eq!(read_recent(&file).len(), RECENT_MAX);
    }

    #[test]
    fn nothing_opens_inside_the_app() {
        let root = temp("bundle");
        let app = root.join("penumbra.app");
        let example = app.join("Contents/Resources/examples/waves");
        std::fs::create_dir_all(&example).unwrap();
        let e = refuse_inside(&example, &app).unwrap_err();
        assert!(e.0.contains("project.example"), "{}", e.0);
        // A folder that is not there yet, and a way in through another one.
        assert!(refuse_inside(&app.join("new"), &app).is_err());
        std::fs::create_dir(root.join("mine")).unwrap();
        assert!(refuse_inside(&root.join("mine/../penumbra.app/x"), &app).is_err());
        assert!(refuse_inside(&root.join("mine"), &app).is_ok());
        assert!(refuse_inside(&root.join("penumbra.app projects"), &app).is_ok());
        // This test program is in no app.
        assert!(refuse_bundle(&root).is_ok());
    }

    #[test]
    fn the_last_project_is_kept_also_when_the_list_leaves_it_out() {
        let root = temp("last");
        let file = root.join("recent.json");
        assert_eq!(read_last(&file), None);
        let p = root.join("p");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join(FILE_NAME), "(version: 1)").unwrap();
        remember(&file, &p).unwrap();
        assert!(read_last(&file).is_some_and(|d| same_dir(&d, &p)));
        // The demo is the last project but stays off the list.
        let demo = demo_dir().unwrap();
        remember(&file, &demo).unwrap();
        let list = read_recent(&file);
        assert_eq!(list.len(), 1);
        assert!(same_dir(&list[0], &p));
        let last = read_file(&file).last.unwrap();
        assert!(same_dir(&last, &demo));
        // A last project without a project file any more is none.
        remember(&file, &p).unwrap();
        std::fs::remove_file(p.join(FILE_NAME)).unwrap();
        assert_eq!(read_last(&file), None);
    }

    /// Such a project would be deleted when the demo or an example opens next.
    #[test]
    fn no_project_goes_where_the_demo_and_the_examples_are_made_afresh() {
        let current = temp("current");
        let free = current.with_file_name("penumbra-projects-free");
        check_target(&free, &current).unwrap();
        let (demo, examples) = (demo_dir().unwrap(), examples_copy_dir().unwrap());
        for lost in [demo.join("rescue"), demo, examples.join("x/deep/er"), examples.join("x"), examples] {
            let e = check_target(&lost, &current).unwrap_err().0;
            assert!(e.contains("made afresh"), "{}: {e}", lost.display());
            let e = check_new(&lost).unwrap_err().0;
            assert!(e.contains("made afresh"), "{}: {e}", lost.display());
        }
        check_new(&free).unwrap();
    }

    /// Makes `link` lead to the folder `to`.
    fn link_dir(to: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, link).unwrap();
        // A junction, which needs no rights; a symbolic link does on Windows.
        #[cfg(windows)]
        {
            let paths = [link, to].map(|p| p.display().to_string().replace('/', "\\"));
            let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).args(paths).output();
            let made = made.unwrap();
            assert!(made.status.success(), "{made:?}");
        }
    }

    /// The copy would copy itself until the disk is full.
    #[test]
    fn no_copy_goes_into_the_project_through_a_link() {
        let root = temp("through");
        let (project, link) = (root.join("project"), root.join("link"));
        std::fs::create_dir_all(project.join("media")).unwrap();
        link_dir(&project.join("media"), &link);
        let inside =
            [link.join("copy"), link.join("copy/deeper"), project.join("media/../copy"), link.clone()];
        for target in inside {
            let e = check_target(&target, &project).unwrap_err().0;
            assert!(e.contains("inside the project"), "{}: {e}", target.display());
        }
        // The project itself opened through a link.
        let by_link = root.join("by-link");
        link_dir(&project, &by_link);
        assert!(check_target(&project.join("copy"), &by_link).is_err());
        assert!(!project.join("media/copy").exists(), "nothing is made to find out");
        check_target(&root.join("project-2"), &by_link).unwrap();
        for link in [link, by_link] {
            std::fs::remove_dir(&link).or_else(|_| std::fs::remove_file(&link)).unwrap();
        }
    }

    #[test]
    fn a_copy_that_does_not_hold_the_changes_does_not_open() {
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let root = temp("open-copy");
        let text = "(version: 2, nodes: {\"/work\": (kind: \"chan.constant\")})";
        copying::project_file(root.path(), text.as_bytes()).unwrap();
        let copy = open_copy(root.path(), types.clone(), Some(text)).unwrap();
        assert!(copy.doc().snapshot().resolve(&"/work".parse().unwrap()).is_some());
        // Emptied, another project's, or gone before it opened.
        for other in [Some(""), Some("(version: 2, nodes: {})"), None] {
            match other {
                Some(other) => std::fs::write(root.join(FILE_NAME), other).unwrap(),
                None => std::fs::remove_file(root.join(FILE_NAME)).unwrap(),
            }
            let e = open_copy(root.path(), types.clone(), Some(text)).map(|_| ()).unwrap_err().0;
            assert!(e.contains("does not hold what was written"), "{e}");
        }
        // Without changes the project itself holds everything.
        open_copy(root.path(), types, None).unwrap();
    }

    #[test]
    fn an_example_is_copied_afresh_every_time() {
        let root = temp("examples");
        let source = root.join("examples");
        for name in ["b", "a"] {
            std::fs::create_dir_all(source.join(name).join("sub")).unwrap();
            std::fs::write(source.join(name).join(FILE_NAME), "(version: 1)").unwrap();
            std::fs::write(source.join(name).join("sub").join("x.wgsl"), "// x").unwrap();
        }
        std::fs::create_dir_all(source.join("not-a-project")).unwrap();
        std::fs::write(source.join("README.md"), "# Examples").unwrap();
        assert_eq!(list_examples(&source), ["a", "b"]);

        let copies = root.join("copies");
        let dir = copy_example(&source, "a", &copies).unwrap();
        assert!(dir.join("sub").join("x.wgsl").is_file());
        // A second open drops what the user changed, saved state and layout included.
        std::fs::write(dir.join(FILE_NAME), "(version: 1, nodes: {})").unwrap();
        std::fs::create_dir_all(dir.join("state")).unwrap();
        std::fs::write(dir.join("state").join("latest.pnstate"), "x").unwrap();
        std::fs::write(dir.join("layout.ron"), "()").unwrap();
        copy_example(&source, "a", &copies).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(FILE_NAME)).unwrap(), "(version: 1)");
        assert!(!dir.join("state").exists());
        assert!(!dir.join("layout.ron").exists());
        assert!(dir.join("sub").join("x.wgsl").is_file());
        for bad in ["c", "not-a-project", "..", "../examples/a", ""] {
            assert!(copy_example(&source, bad, &copies).is_err(), "{bad}");
        }
    }

    /// The shipped examples and the demo load whole: no node of theirs is kept as a
    /// placeholder of a node that did not load, and every node has its place, so they open
    /// as they were arranged (and the editor's layout files hold none).
    #[test]
    fn the_shipped_examples_and_the_demo_load_whole() {
        use penumbra_graph::{Network, Params};
        let types = penumbra_ops::builtin_types().unwrap();
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let names = list_examples(&source);
        assert!(names.len() >= 5, "{names:?}");
        let mut texts: Vec<(String, String)> = names
            .iter()
            .map(|n| (n.clone(), std::fs::read_to_string(source.join(n).join(FILE_NAME)).unwrap()))
            .collect();
        texts.push(("demo".into(), DEMO.to_string()));
        for (name, text) in texts {
            let content = penumbra_project::parse(&text, &types).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(penumbra_project::load(&text, &types).unwrap(), content, "{name}");
            let unplaced: Vec<_> =
                content.nodes.iter().filter(|(_, n)| n.pos.is_none()).map(|(p, _)| p).collect();
            assert!(unplaced.is_empty(), "{name}: without a place: {unplaced:?}");
            let ops = penumbra_project::diff(&Content::default(), &content);
            Network::new().apply_with(&types, &ops, Params::Keep).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        for n in &names {
            let layout = std::fs::read_to_string(source.join(n).join(penumbra_project::legacy::LAYOUT_FILE));
            let layout = layout.unwrap_or_default();
            assert!(!layout.contains("nodes:"), "{n}: positions belong in the project");
            assert!(!layout.contains("thumbnail"), "{n}: thumbnails are a project setting");
        }
    }

    #[test]
    fn a_broken_recent_file_is_an_empty_list() {
        let root = temp("broken");
        let file = root.join("recent.json");
        assert!(read_recent(&file).is_empty());
        std::fs::write(&file, "{\"projects\": 7").unwrap();
        assert!(read_recent(&file).is_empty());
        std::fs::write(&file, [0xffu8, 0xfe, 0x00]).unwrap();
        assert!(read_recent(&file).is_empty());
        // Writing over it starts a new list.
        let d = root.join("p");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(FILE_NAME), "(version: 1)").unwrap();
        remember(&file, &d).unwrap();
        assert_eq!(read_recent(&file).len(), 1);
    }
}
