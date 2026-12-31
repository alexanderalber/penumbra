//! `physics.rigid_bodies`: rigid bodies that fall, collide and come to rest. Each `bodies` input
//! takes one group ([`group::Bodies`], made by `physics.bodies`): a table of starts, a model, a
//! collision shape and a material. All groups live in one world and collide with each other.
//! The node hands out the bodies as geometry, each group drawn as its own model, and as a table
//! of where they are now, in the columns `geo.instance` reads. The solver runs on the CPU
//! (`penumbra-physics`), one step per show frame, on the cook thread.
//!
//! A dynamic group starts over when its starts or its collision shape change; the other groups
//! go on. A driven or fixed group follows its table instead: the solver places its bodies anew
//! whenever the table changes. Materials, obstacles and the params change while the bodies move.
//! So do the push and the target a group gives each of its dynamic bodies.
//!
//! An obstacle that is moved or turned pushes the bodies it meets: the solver takes it from its
//! old place to its new one within the frame. One whose size or mesh changes is built anew
//! where it is now, and pushes nothing.
//!
//! Each `field` input takes a table of fields ([`field`], made by `physics.field`): a
//! pull to a point, a wind, a whirl. The fields speed up the dynamic bodies on every frame, and
//! give them a kick when their trigger turns on.
//!
//! Each `joint` input takes a table of joints ([`joint`], made by `physics.joint`): what ties two
//! bodies together or hangs them from a point. A joint holds as long as its bodies exist, and
//! again when they come back.
//!
//! The bodies go into the state snapshots ([`state`]), so after a restart they go on from where
//! they were.
//!
//! Two more outputs draw the bodies as pictures through the camera on `camera` ([`picture`]):
//! where they are, and how fast each place of them moves. They are what `tex.liquid` takes as
//! moving obstacles.

use std::sync::Arc;

use penumbra_core::{Curve, Error, ParamSpec, Table, Tick, Unit, Value};
use penumbra_gpu::geo::{Item, Mat4, Model, Removed, mul};
use penumbra_gpu::render::MAX_DRAWS;
use penumbra_gpu::{Geo, Gpu, ShapeMode, ShapePoly, Shapes, Tex, TexRing};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, MAX_RUN, NodeDesc, NodeTypes, Operator,
    StateItem,
};
use penumbra_mesh::Mesh;
use penumbra_physics::{
    BodyState, Field, Joint, JointState, MAX_BODIES, MAX_FIELDS, MAX_GROUPS, MAX_JOINTS, MAX_SUBSTEPS,
    MIN_STEP, Mode, Motion, Obstacle, Place, Placement, Plane, Settings, World,
};

use crate::geo::trs;
use crate::tex::fluid::step;
use crate::tex::{MAX_SIDE, side};
use crate::view::Viewpoint;

pub mod field;
pub mod group;
pub mod joint;
pub mod picture;
mod state;

use group::Bodies;
use state::Saved;

pub const KIND: &str = "physics.rigid_bodies";

/// The columns of the `table` output: the ones `geo.instance` reads, then the number of the
/// `bodies` input the body came in by.
pub const OUT_COLUMNS: [&str; 10] = ["tx", "ty", "tz", "rx", "ry", "rz", "sx", "sy", "sz", "group"];

/// Choices of `plane`, in the order of [`plane_of`].
pub const PLANES: [&str; 4] = ["off", "xy", "xz", "yz"];

/// The `obstacles` input, after the run of `bodies` inputs.
const OBSTACLES: usize = MAX_RUN;

/// The run of `field` inputs, after `obstacles`.
const FIELDS: usize = OBSTACLES + 1;

/// The `camera` input, after the run of `field` inputs.
const CAMERA: usize = FIELDS + MAX_RUN;

/// The run of `joint` inputs, after `camera`.
const JOINTS: usize = CAMERA + 1;

/// The outputs, by index.
const GEO_OUT: usize = 0;
const TABLE_OUT: usize = 1;
const MASK_OUT: usize = 2;
const VELOCITY_OUT: usize = 3;

/// How far the velocity picture reaches beyond a body's edge, in pixels: a reader that samples
/// between pixels on the edge still finds the full velocity there.
const VELOCITY_MARGIN: f32 = 2.0;

// Every `bodies` input is a group of its own in the world.
const _: () = assert!(MAX_RUN <= MAX_GROUPS);

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    group::register(types)?;
    field::register(types)?;
    joint::register(types)?;
    types.register(FnNodeType::new(
        NodeDesc::new(
            KIND,
            "Simulates rigid bodies falling and colliding. Connect groups from physics.bodies to let them interact. Get the result as geometry and a table of positions.",
        )
        .param(
            ParamSpec::vec3("gravity", [0.0, 0.0, -9.81])
                .range(-20.0, 20.0)
                .doc("The pull on every body, in metres per second squared; z is up, so -9.81 in z is the earth's"),
        )
        .param(
            ParamSpec::choice("plane", &PLANES)
                .doc("Holds every dynamic body in one plane, for 2D scenes such as balls on a wall. Each body keeps its place across the plane and turns only about the plane's normal. Driven and fixed bodies, obstacles and the floor stay as they are. A switch acts at once and starts nothing over")
                .choice_doc("off", "bodies move and turn every way")
                .choice_doc("xy", "level, like a table top: bodies keep their z and turn about z")
                .choice_doc("xz", "upright, like a wall that faces along y: bodies keep their y and turn about y")
                .choice_doc("yz", "upright, like a wall that faces along x: bodies keep their x and turn about x"),
        )
        .param(ParamSpec::bool("floor", true).doc("A level floor without end that the bodies land on"))
        .param(
            ParamSpec::float("floor_height", 0.0)
                .clamp(-1e4, 1e4)
                .range(-5.0, 5.0)
                .unit(Unit::Metres)
                .doc("How high the floor lies, along z"),
        )
        .param(
            ParamSpec::float("friction", 0.5)
                .clamp(0.0, 10.0)
                .range(0.0, 2.0)
                .doc("How much the floor and the obstacles grip: 0 slides like ice, 1 holds like rubber. A body on them slides by the mean of this and its group's `friction`"),
        )
        .param(
            ParamSpec::float("bounce", 0.0)
                .clamp(0.0, 1.0)
                .doc("How much of its speed a body keeps when it hits the floor or an obstacle: 0 lands dead, 1 bounces for ever. The larger of this and the group's `bounce` counts"),
        )
        .param(
            ParamSpec::float("damping", 0.0)
                .clamp(0.0, 1000.0)
                .range(0.0, 5.0)
                .more()
                .doc("Slows every body down as thick air would: the share of its speed it loses per second"),
        )
        .param(
            ParamSpec::float("spin_damping", 0.0)
                .clamp(0.0, 1000.0)
                .range(0.0, 5.0)
                .more()
                .doc("Slows every body's turning down: the share of its spin it loses per second"),
        )
        .param(
            ParamSpec::float("speed", 1.0)
                .clamp(0.0, 16.0)
                .range(0.0, 4.0)
                .doc("How fast time runs for the bodies: 0 holds them still, 0.25 is slow motion. While they are held, a kick from a physics.field does nothing"),
        )
        .param(
            ParamSpec::int("substeps", 1)
                .clamp(1.0, f64::from(MAX_SUBSTEPS))
                .more()
                .doc("Solver steps per frame: raise it when fast bodies pass through thin things or a tall stack wobbles. Each step costs the same again"),
        )
        .param(
            ParamSpec::float("jump", 0.5)
                .clamp(0.0, 1e6)
                .range(0.0, 5.0)
                .unit(Unit::Metres)
                .more()
                .doc("How far a driven body or an obstacle may move in one frame and still push what is in its way. Moved farther, it is put at its new place at once and pushes nothing. This keeps a tracker that loses a blob and finds it elsewhere from sweeping the scene. A turn of more than 90 degrees in one frame counts as too far at any value. 0: driven bodies and obstacles never push"),
        )
        .param(ParamSpec::bool("reset", false).doc("Puts every body of every group back to its start, every frame while on"))
        .param(
            ParamSpec::bool("persist", true)
                .more()
                .doc("Keep the bodies in the state snapshots, so a restart carries on from where they were. A dynamic group whose table, model, `shape` or `mode` changed meanwhile starts over"),
        )
        .param(
            ParamSpec::int("width", 1920)
                .clamp(1.0, MAX_SIDE)
                .curve(Curve::Log)
                .unit(Unit::Pixels)
                .group("pictures")
                .doc("Width of the `mask` and `velocity` pictures, in pixels. Give them the shape of the picture they go into, such as the tex.liquid's"),
        )
        .param(
            ParamSpec::int("height", 1080)
                .clamp(1.0, MAX_SIDE)
                .curve(Curve::Log)
                .unit(Unit::Pixels)
                .group("pictures")
                .doc("Height of the `mask` and `velocity` pictures, in pixels"),
        )
        .input_run(
            "bodies",
            DataKind::Bodies,
            1,
            "A group of bodies from physics.bodies. The groups of all these inputs collide with each other, 4000 bodies in all at most. A dynamic group whose table or shape changes starts over; the others go on. A driven or fixed group follows its table",
        )
        .input("obstacles", DataKind::Geo)
        .describe_input(
            "obstacles",
            "Geometry that the bodies land on and bounce off, hollows and all. An obstacle that is moved or turned, by a geo.transform with a bound param for one, carries along the bodies on it and pushes those in its way. One that changes its size or its mesh jumps and pushes nothing",
        )
        .input_run(
            "field",
            DataKind::Table,
            1,
            "A field from physics.field: a pull to a point, a wind or a whirl that speeds up the dynamic bodies of every group, and a kick on a trigger. A table with the same columns works as well and may hold a field per row: type, strength, tx, ty, tz, dx, dy, dz, radius, falloff, kick, trigger. 64 fields in all at most",
        )
        .input("camera", DataKind::View)
        .describe_input(
            "camera",
            "A view.camera that the `mask` and `velocity` pictures see the bodies through. Wire the camera that a tex.render draws the bodies with, and the pictures line up with the drawing. An orthographic camera that looks straight at the `plane` gives exact velocities",
        )
        .input_run(
            "joint",
            DataKind::Table,
            1,
            "A joint from physics.joint: it ties two bodies together, hangs a body from a point, or makes a chain of a whole group. A table with the same columns works as well and may hold a joint per row, such as the limbs of a puppet. 4000 joints in all at most. A joint that changes starts no body over",
        )
        .output("out", DataKind::Geo)
        .describe_output("out", "Every body where it is now, drawn as the model of its group. A group without a model shows boxes of 1 m")
        .lazy_output("out")
        .output("table", DataKind::Table)
        .describe_output("table", "One row per body, group after group in the order of the inputs: tx ty tz rx ry rz sx sy sz, the columns geo.instance reads, and `group`, the number of the `bodies` input (0 for `bodies0`)")
        .lazy_output("table")
        .output("mask", DataKind::Tex)
        .describe_output("mask", "White where a body is, seen through `camera`, on transparent black. Each body is the outline of what it collides as. For `obstacles` of tex.liquid")
        .lazy_output("mask")
        .output("velocity", DataKind::Tex)
        .describe_output("velocity", "How fast each place of each body moves, seen through `camera`. Red is the speed to the right in picture widths per second, green the speed down in picture heights per second. A spinning body moves faster at its rim. Alpha is the mask. For `obstacle_velocity` of tex.liquid")
        .lazy_output("velocity")
        .stateful()
        .time_dependent(),
        || Box::new(RigidBodies::default()) as Box<dyn Operator>,
    ))?;
    types.register(FnNodeType::new(
        NodeDesc::new("physics.null", "Passes a group of bodies through unchanged. Connect the solver here so you can replace the group with one wire.")
            .input("in", DataKind::Bodies)
            .output("out", DataKind::Bodies),
        || Box::new(crate::Null) as Box<dyn Operator>,
    ))?;
    Ok(())
}

/// What the solver knows about the group on one `bodies` input.
struct Slot {
    /// The group as it was last taken over.
    data: Data,
    /// Why the group, or the last of its bodies, is not in the world.
    note: Option<String>,
    /// Tells what its bodies started from ([`state::print_of`]).
    print: u64,
}

struct RigidBodies {
    world: Option<World>,
    last: Option<Tick>,
    /// By the number of the `bodies` input.
    slots: Vec<Option<Slot>>,
    /// What the obstacles were built from.
    obstacles: Option<Vec<Form>>,
    /// Why the obstacles are not in the world.
    obstacle_note: Option<String>,
    /// What making the `out` geometry found, said again on every cook while it holds.
    draw_note: Option<String>,
    /// The box of 1 m a group without a model is drawn as.
    unit: Option<Arc<Model>>,
    /// Whether the trigger of each field was on in the last cook. A field is known by
    /// the number of its `field` input and of its row there, so a field that comes or goes
    /// elsewhere does not pass its trigger on to another.
    triggers: Vec<((usize, usize), bool)>,
    /// The joints as they were last handed to the world.
    ties: Ties,
    /// The `mask` and `velocity` pictures.
    rings: [TexRing; 2],
    drawer: Option<Shapes>,
    /// What drawing the pictures found, said again on every cook while it holds.
    picture_note: Option<String>,
    /// The share of the solver's speeds the `velocity` picture on the output shows: 0 while it
    /// shows bodies that stand still, or while there is none.
    velocity_rate: f32,
    persist: bool,
    /// Bodies from a state snapshot whose groups have not come yet.
    waiting: Option<Saved>,
}

impl Default for RigidBodies {
    fn default() -> Self {
        Self {
            world: None,
            last: None,
            slots: Vec::new(),
            obstacles: None,
            obstacle_note: None,
            draw_note: None,
            unit: None,
            triggers: Vec::new(),
            ties: Ties::default(),
            rings: Default::default(),
            drawer: None,
            picture_note: None,
            velocity_rate: 0.0,
            persist: true,
            waiting: None,
        }
    }
}

/// What the world's joints were laid out from, and what came of it.
#[derive(Default)]
struct Ties {
    /// The table on each wired `joint` input, by the input's number.
    tables: Vec<(usize, Data)>,
    /// How many bodies each group is to have, by the number of its `bodies` input.
    bodies: Vec<(usize, usize)>,
    /// Per joint in the world the input and the row it came from.
    from: Vec<(usize, usize)>,
    /// What kept rows from being joints.
    notes: Vec<String>,
}

impl Ties {
    /// Hands the joints of `tables` to `world`, unless neither they nor the number of bodies
    /// in a group changed. `bodies` names each group there is and how many bodies it has. A
    /// point that a body hangs from travels up to `jump` metres and is put elsewhere beyond.
    fn update(
        &mut self,
        world: &mut World,
        tables: &[(usize, &Data)],
        bodies: Vec<(usize, usize)>,
        jump: f32,
    ) {
        let same = self.bodies == bodies
            && self.tables.len() == tables.len()
            && self.tables.iter().zip(tables).all(|((i, old), (k, new))| i == k && old.same(new));
        if same {
            return;
        }
        self.notes.clear();
        self.from.clear();
        let mut joints: Vec<Joint> = Vec::new();
        for (i, data) in tables {
            let Some(table) = data.get::<Table>() else { continue };
            let (rows, left_out) = match joint::from_table(table) {
                Ok(read) => read,
                Err(e) => {
                    self.notes.push(format!("`joint{i}`: {e}"));
                    continue;
                }
            };
            let there = table.num_rows().saturating_sub(1);
            if there > MAX_JOINTS {
                self.notes
                    .push(format!("`joint{i}` has {there} rows: those after {MAX_JOINTS} are left out"));
            }
            if let Some(first) = left_out.first() {
                self.notes.push(format!(
                    "`joint{i}`, row {first}: it is left out, it holds a cell that is not a number or a word that is no choice{}",
                    more(left_out.len())
                ));
            }
            let mut failed: Vec<(usize, String)> = Vec::new();
            for (line, row) in &rows {
                // One more than there is room for, to tell a full list from one cut short.
                let room = (MAX_JOINTS + 1).saturating_sub(joints.len());
                let count = |g: usize| bodies.iter().find(|(k, _)| *k == g).map(|(_, n)| *n);
                match joint::expand(row, count, room) {
                    Ok(laid) => {
                        self.from.extend(laid.iter().map(|_| (*i, *line)));
                        joints.extend(laid);
                    }
                    Err(e) => failed.push((*line, e)),
                }
            }
            if let Some((line, why)) = failed.first() {
                self.notes.push(format!("`joint{i}`, row {line}: {why}{}", more(failed.len())));
            }
        }
        if joints.len() > MAX_JOINTS {
            joints.truncate(MAX_JOINTS);
            self.from.truncate(MAX_JOINTS);
            self.notes.push(format!("more than {MAX_JOINTS} joints: the rest are left out"));
        }
        if let Err(e) = world.set_joints(&joints, jump) {
            self.notes.push(format!("{e}: the joints stay as they were"));
        }
        self.tables = tables.iter().map(|(i, data)| (*i, (*data).clone())).collect();
        self.bodies = bodies;
    }

    /// What keeps joints of the list from holding, as `world` is now.
    fn slack(&self, world: &World) -> Vec<String> {
        let why = [
            (JointState::Missing, "the solver has left out a body it names"),
            (JointState::Idle, "the solver moves neither of its ends: one must be a body of a dynamic group"),
        ];
        let note = |(state, why): (JointState, &str)| {
            let here = self.from.iter().enumerate().filter(|(k, _)| world.joint_state(*k) == Some(state));
            let found: Vec<&(usize, usize)> = here.map(|(_, from)| from).collect();
            found.first().map(|(i, line)| format!("`joint{i}`, row {line}: {why}{}", more(found.len())))
        };
        why.into_iter().filter_map(note).collect()
    }
}

/// How a note about the first of `count` joints names the others.
fn more(count: usize) -> String {
    match count {
        0 | 1 => String::new(),
        n => format!(" (and {} more like it)", n - 1),
    }
}

impl Operator for RigidBodies {
    fn gpu_bytes(&self) -> u64 {
        self.unit.as_ref().map_or(0, |m| m.bytes()) + self.rings.iter().map(TexRing::bytes).sum::<u64>()
    }

    fn trim(&mut self) {
        for ring in &mut self.rings {
            ring.trim();
        }
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let wired = |k: usize| cx.def().inputs.get(k).is_some_and(Option::is_some);
        let mut groups: Vec<(usize, &Data, &Bodies)> = Vec::new();
        // Wired inputs that deliver nothing: the first that may still come, and those that
        // will not until something changes upstream.
        let (mut awaited, mut failed) = (None, Vec::new());
        for i in 0..MAX_RUN {
            match cx.input(i) {
                Some(data) => match data.get::<Bodies>() {
                    Some(bodies) => groups.push((i, data, bodies)),
                    None => awaited = awaited.or(Some(i)),
                },
                None if wired(i) && cx.input_stuck(i) => failed.push(i),
                None if wired(i) => awaited = awaited.or(Some(i)),
                None => {}
            }
        }
        if let Some(i) = awaited {
            cx.warn(format!("waiting for the group on `bodies{i}`"));
            return Err(CookError::Pending);
        }
        let names = failed.iter().map(|i| format!("`bodies{i}`")).collect::<Vec<_>>().join(", ");
        if groups.is_empty() {
            return Err(CookError::failed(match failed.len() {
                0 => "connect a physics.bodies: a group of bodies to move".to_string(),
                _ => format!("the node on {names} failed, so there is no group of bodies to move"),
            }));
        }
        let mut input_note = (!failed.is_empty())
            .then(|| format!("the node on {names} failed: the solver runs without its bodies"));
        let obstacle_geo = match cx.input_as::<Geo>(OBSTACLES) {
            Some(g) => Some(g),
            None if wired(OBSTACLES) && cx.input_stuck(OBSTACLES) => {
                let note = "the node on `obstacles` failed: the solver runs without obstacles";
                input_note = Some(input_note.map_or(note.to_string(), |n| format!("{n}; {note}")));
                None
            }
            None if wired(OBSTACLES) => {
                cx.warn("waiting for the geometry on `obstacles`");
                return Err(CookError::Pending);
            }
            None => None,
        };
        let mut fields: Vec<((usize, usize), field::Row)> = Vec::new();
        let mut table_notes: Vec<String> = Vec::new();
        for i in 0..MAX_RUN {
            let table = match cx.input_as::<Table>(FIELDS + i) {
                Some(table) => table,
                None if wired(FIELDS + i) && cx.input_stuck(FIELDS + i) => {
                    table_notes.push(format!("the node on `field{i}` failed: the solver runs without it"));
                    continue;
                }
                None if wired(FIELDS + i) => {
                    cx.warn(format!("waiting for the table on `field{i}`"));
                    return Err(CookError::Pending);
                }
                None => continue,
            };
            match field::from_table(table, MAX_FIELDS + 1 - fields.len()) {
                Ok((found, left_out)) => {
                    fields.extend(found.into_iter().map(|(line, row)| ((i, line), row)));
                    if left_out > 0 {
                        table_notes.push(format!(
                            "`field{i}`: {left_out} rows are left out, they hold a cell that is not a number or a type that does not exist"
                        ));
                    }
                }
                Err(e) => table_notes.push(format!("`field{i}`: {e}")),
            }
            if fields.len() > MAX_FIELDS {
                table_notes.push(format!("more than {MAX_FIELDS} fields: the rest are left out"));
                fields.truncate(MAX_FIELDS);
                break;
            }
        }
        let mut joint_tables: Vec<(usize, &Data)> = Vec::new();
        for i in 0..MAX_RUN {
            match cx.input(JOINTS + i) {
                Some(data) if data.get::<Table>().is_some() => joint_tables.push((i, data)),
                None if wired(JOINTS + i) && cx.input_stuck(JOINTS + i) => {
                    table_notes.push(format!("the node on `joint{i}` failed: the solver runs without it"));
                }
                _ if wired(JOINTS + i) => {
                    cx.warn(format!("waiting for the table on `joint{i}`"));
                    return Err(CookError::Pending);
                }
                _ => {}
            }
        }
        let jump = cx.float("jump")? as f32;
        let settings = settings(cx)?;
        let now = cx.time().tick;
        let period = 1.0 / cx.rate().as_f64().max(1.0);

        self.persist = cx.bool("persist")?;
        let reset = cx.bool("reset")?;
        if reset {
            self.waiting = None;
        }
        let built = self.world.is_none() || reset;
        if built {
            self.world = None;
            self.slots.clear();
            self.obstacles = None;
            self.ties = Ties::default();
            self.last = None;
        }
        self.slots.resize_with(MAX_RUN, || None);
        // A world just built shows its start; time moves it from the next frame on.
        let speed = cx.float("speed")?.max(0.0);
        let passed = if built { 0.0 } else { step(now, self.last, period) };
        let dt = passed * speed;
        self.last = Some(now);
        // Whether the solver takes this frame as time at all.
        let moving = dt as f32 >= MIN_STEP;
        // How fast the bodies move for whoever watches, as a share of the solver's speeds. Those
        // are in the solver's own time: `speed` stretches it, and a frame without a step stops it.
        // `as`: a share of at most 16.
        let rate = if moving { speed as f32 } else { 0.0 };
        let Self { world, slots, triggers, ties, waiting, .. } = self;
        let world = world.get_or_insert_with(|| World::new(settings));
        world.apply(settings);
        let steady: Vec<Field> = fields.iter().map(|(_, row)| row.field).collect();
        if let Err(e) = world.set_fields(&steady) {
            table_notes.push(e);
        }
        // A field kicks when its trigger turns on: it was off in the cook before. A field
        // seen for the first time with its trigger on does not kick. Neither does one whose
        // trigger turns on while time stands: nothing moves then, and kicks saved up for
        // later would all come at once.
        for (key, row) in &fields {
            let was_on = triggers.iter().find(|(k, _)| k == key).is_none_or(|(_, on)| *on);
            if row.trigger && !was_on && row.kick != 0.0 && moving {
                let _ = world.kick(&Field { strength: row.kick, ..row.field });
            }
        }
        *triggers = fields.iter().map(|(key, row)| (*key, row.trigger)).collect();
        let mut changed = built;

        // Groups whose wire left, materials that changed, and the groups to start over.
        for (i, slot) in slots.iter_mut().enumerate() {
            if slot.is_some() && !groups.iter().any(|(g, _, _)| *g == i) {
                world.remove_group(i);
                *slot = None;
                changed = true;
            }
        }
        let mut restart: Vec<(usize, &Data, &Bodies, u64)> = Vec::new();
        for &(i, data, bodies) in &groups {
            match slots.get_mut(i).and_then(Option::as_mut) {
                Some(slot) if slot.data.same(data) => {
                    // A group the world had no room for gets its missing bodies once another
                    // group has made room.
                    let short = world.has_group(i) && world.group_len(i) < bodies.starts.len();
                    if slot.note.is_some() && short && world.len() < MAX_BODIES {
                        slot.note = fill(world, i, bodies, jump);
                        changed = true;
                    }
                }
                Some(slot) if slot.data.get::<Bodies>().is_some_and(|old| goes_on(old, bodies)) => {
                    world.set_material(i, bodies.material);
                    steer(world, i, bodies);
                    if bodies.mode != Mode::Dynamic {
                        // Before the step, so that a driven body travels to its row in it.
                        slot.note = fill(world, i, bodies, jump);
                    }
                    slot.data = data.clone();
                    changed = true;
                }
                _ => restart.push((i, data, bodies, state::print_of(bodies))),
            }
        }
        // Bodies from a state snapshot: the groups they belong to start over from there.
        let resumed = waiting.as_ref().map_or_else(Vec::new, |saved| {
            let new = |i: usize| restart.iter().find(|(k, ..)| *k == i).map(|(.., print)| *print);
            let old = |i: usize| slots.get(i).and_then(Option::as_ref).map(|s| s.print);
            let dynamic = groups.iter().filter(|(_, _, bodies)| bodies.mode == Mode::Dynamic);
            let prints = dynamic.filter_map(|(i, ..)| Some((*i, new(*i).or_else(|| old(*i))?)));
            saved.matches(&prints.collect::<Vec<_>>())
        });
        for &(i, data, bodies) in &groups {
            let running = !restart.iter().any(|(k, ..)| *k == i);
            if running && resumed.iter().any(|(k, _)| *k == i) {
                restart.push((i, data, bodies, state::print_of(bodies)));
            }
        }
        for (i, ..) in &restart {
            world.expire(*i);
        }
        let counts = groups.iter().map(|(i, _, bodies)| (*i, bodies.starts.len())).collect();
        ties.update(world, &joint_tables, counts, jump);
        let (forms, places, instanced_note) = obstacle_parts(obstacle_geo);
        let mut move_note = None;
        if self.obstacles.as_ref().is_some_and(|old| same_forms(old, &forms)) {
            // Only moved, if at all: before the step, so that they travel in it and push.
            // Obstacles that failed when they were built cannot be moved either, and their
            // note says why they are missing.
            if let Err(e) = world.move_obstacles(&places, jump)
                && self.obstacle_note.is_none()
            {
                move_note = Some(format!("{e}: the obstacles stay where they were"));
            }
        } else {
            let obstacles = obstacles_of(obstacle_geo, &forms, &places);
            // Kept even when they fail, so a mesh that cannot be collided with is not tried
            // again on every frame.
            self.obstacles = Some(forms);
            self.obstacle_note = world
                .set_obstacles(obstacles)
                .err()
                .map(|e| format!("{e}: the bodies fall through the obstacles"));
            changed = true;
        }

        world.step(dt as f32, u32::try_from(cx.int("substeps")?).unwrap_or(1));
        let disabled_note = match world.disabled() {
            0 => None,
            off => Some(format!(
                "{off} bodies or obstacles dropped out: a number in them grew past what the solver can hold. They stay where they were and collide with nothing. `reset` brings them back"
            )),
        };

        if let Some(saved) = waiting {
            saved.back.retain(|i| !restart.iter().any(|(k, ..)| k == i));
            saved.back.extend(resumed.iter().map(|(i, _)| *i));
        }
        // A group starts after the step, so the frame it starts in shows it where its table
        // places it, while the other groups have moved on.
        for (i, data, bodies, print) in restart {
            let kept = resumed.iter().find(|(k, _)| *k == i).zip(waiting.as_ref());
            let states = kept.and_then(|((_, k), saved)| saved.groups.get(*k)).map(|g| g.bodies.as_slice());
            let note = start_group(world, i, bodies, states.unwrap_or_default());
            steer(world, i, bodies);
            if let Some(slot) = slots.get_mut(i) {
                *slot = Some(Slot { data: data.clone(), note, print });
            }
            changed = true;
        }
        if let Some(saved) = waiting {
            if !resumed.is_empty() {
                settle(world, saved, &resumed, &groups);
            }
            let taken: Vec<usize> = resumed.iter().map(|(_, k)| *k).collect();
            if !saved.wait(&taken, passed, &failed, wired) {
                *waiting = None;
            }
        }

        let slack = ties.slack(world);

        // A `velocity` picture of bodies in motion must not stay on the output once they are
        // held: tex.liquid would go on pushing with it.
        let still = !moving
            && self.velocity_rate == 0.0
            && !changed
            && !cx.params_changed()
            && !cx.inputs_changed()
            && !cx.first_cook()
            && !cx.outputs_wanted_changed();
        let outputs = if still {
            None
        } else {
            let placed: Vec<(usize, &Bodies, Vec<Placement>)> =
                groups.iter().map(|&(i, _, bodies)| (i, bodies, world.placements(i))).collect();
            let geo = if cx.output_wanted(GEO_OUT) {
                if self.unit.is_none() && placed.iter().any(|(_, bodies, _)| bodies.model.is_none()) {
                    self.unit = unit_model(cx.resource::<Gpu>());
                }
                let (geo, note) = geo_of(&placed, self.unit.as_ref());
                self.draw_note = note;
                Data::new(DataKind::Geo, geo)
            } else {
                self.draw_note = None;
                Data::skipped(DataKind::Geo)
            };
            let table = if cx.output_wanted(TABLE_OUT) {
                let table = table_of(&placed).map_err(|e| CookError::failed(e.to_string()))?;
                Data::new(DataKind::Table, table)
            } else {
                Data::skipped(DataKind::Table)
            };
            let wanted = [cx.output_wanted(MASK_OUT), cx.output_wanted(VELOCITY_OUT)];
            let pictures = if wanted.contains(&true) {
                let moves: Vec<(&Bodies, Vec<Placement>, Vec<Motion>)> = placed
                    .into_iter()
                    .map(|(i, bodies, places)| (bodies, places, seen_at(world.motions(i), rate)))
                    .collect();
                let (pictures, note) = pictures((&mut self.rings, &mut self.drawer), cx, &moves, wanted)?;
                self.picture_note = note;
                self.velocity_rate = if wanted[1] { rate } else { 0.0 };
                pictures
            } else {
                self.picture_note = None;
                self.velocity_rate = 0.0;
                [Data::skipped(DataKind::Tex), Data::skipped(DataKind::Tex)]
            };
            let [mask, velocity] = pictures;
            Some(vec![geo, table, mask, velocity])
        };
        let notes: Vec<&str> = slots
            .iter()
            .flatten()
            .filter_map(|s| s.note.as_ref())
            .chain(&self.obstacle_note)
            .chain(&move_note)
            .chain(&disabled_note)
            .chain(&instanced_note)
            .chain(&self.draw_note)
            .chain(&self.picture_note)
            .chain(&input_note)
            .chain(&table_notes)
            .chain(&self.ties.notes)
            .chain(&slack)
            .map(String::as_str)
            .collect();
        if !notes.is_empty() {
            cx.warn(notes.join("; "));
        }
        Ok(outputs.map_or(Cooked::Unchanged, Cooked::Outputs))
    }

    fn save_state(&self) -> Option<Vec<StateItem>> {
        if !self.persist {
            return None;
        }
        let mut saved = Saved::default();
        if let Some(world) = &self.world {
            let tied = world.joint_count() > 0;
            for (i, slot) in self.slots.iter().enumerate() {
                let (Some(slot), Some(mode)) = (slot, world.mode(i)) else { continue };
                let dynamic = mode == Mode::Dynamic;
                // The place of a driven or fixed body is of use only for what hangs on it.
                if dynamic || tied {
                    saved.groups.push(state::Group::new(i, slot.print, dynamic, world.states(i)));
                }
            }
            saved.surroundings = world.surroundings();
            saved.hooks = world.hooks();
        }
        match &self.waiting {
            Some(waiting) if self.world.is_none() => saved = waiting.clone(),
            Some(waiting) => saved.add_waiting(waiting),
            None => {}
        }
        let any = saved.groups.iter().any(|g| g.dynamic && !g.bodies.is_empty());
        any.then(|| vec![StateItem::Bytes(saved.encode())])
    }

    fn restore_state(&mut self, items: Vec<StateItem>) -> Result<(), String> {
        let [StateItem::Bytes(bytes)] = items.as_slice() else {
            return Err("the solver keeps its bodies as one block of bytes".into());
        };
        self.waiting = Some(Saved::decode(bytes)?);
        Ok(())
    }
}

/// Brings the groups just resumed from `saved` back to what they hang on, and to rest as they
/// were: `resumed` has the input of each and its number there, `groups` what is on the inputs
/// now. A body at rest may lie on one of another group, so they rest only once every dynamic
/// group is back. Groups resumed before the last one settle on their own until then.
fn settle(world: &mut World, saved: &Saved, resumed: &[(usize, usize)], groups: &[(usize, &Data, &Bodies)]) {
    let others = groups.iter().filter(|(_, _, bodies)| bodies.mode != Mode::Dynamic);
    let others: Vec<(usize, u64)> = others.map(|(i, _, bodies)| (*i, state::print_of(bodies))).collect();
    let states = |(i, k): &(usize, usize)| Some((*i, saved.groups.get(*k)?.bodies.as_slice()));
    let held: Vec<_> = saved.held(&others).iter().filter_map(states).collect();
    let fresh: Vec<usize> = resumed.iter().map(|(i, _)| *i).collect();
    world.follow(&fresh, &held, &saved.hooks_of(resumed));
    let mut dynamic = groups.iter().filter(|(_, _, bodies)| bodies.mode == Mode::Dynamic);
    if dynamic.all(|(i, ..)| saved.back.contains(i)) && world.surroundings() == saved.surroundings {
        world.lull(&resumed.iter().filter_map(states).collect::<Vec<_>>());
    }
}

/// The solver's `motions` as they look while its time runs at `rate` times the frames' time.
fn seen_at(mut motions: Vec<Motion>, rate: f32) -> Vec<Motion> {
    for m in &mut motions {
        m.velocity = m.velocity.map(|v| v * rate);
        m.spin = m.spin.map(|w| w * rate);
    }
    motions
}

/// The `mask` and `velocity` pictures of the bodies `moves`, those in `wanted`, drawn with
/// `rings` and `drawer`; also what kept them empty, if anything did.
fn pictures(
    (rings, drawer): (&mut [TexRing; 2], &mut Option<Shapes>),
    cx: &CookContext<'_>,
    moves: &[(&Bodies, Vec<Placement>, Vec<Motion>)],
    wanted: [bool; 2],
) -> Result<([Data; 2], Option<String>), CookError> {
    let skipped = [Data::skipped(DataKind::Tex), Data::skipped(DataKind::Tex)];
    // The bodies move on without the pictures.
    let Ok(gpu) = crate::gpu(cx) else {
        return Ok((
            skipped,
            Some("there is no GPU to draw the `mask` and `velocity` pictures on".to_string()),
        ));
    };
    let size = (side(cx, "width")?, side(cx, "height")?);
    let camera = cx.input_as::<Viewpoint>(CAMERA);
    let clip = camera.and_then(|c| c.clip_from_world(size, |m| cx.warn(m)));
    let note = match (camera, clip) {
        (None, _) => Some(
            "connect a view.camera to `camera`: without it the `mask` and `velocity` pictures stay empty",
        ),
        (Some(_), None) => {
            Some("the camera on `camera` cannot see: the `mask` and `velocity` pictures stay empty")
        }
        _ => None,
    };
    let drawn = clip.map(|c| picture::drawn(moves, &picture::Seen::new(c, size))).unwrap_or_default();
    let polys: Vec<ShapePoly<'_>> = drawn
        .iter()
        .zip(0u32..)
        .map(|(d, id)| ShapePoly { points: &d.outline, color: [1.0; 4], id, motion: d.motion })
        .collect();
    let drawer = drawer.get_or_insert_with(Shapes::new);
    let modes = [ShapeMode::Mask, ShapeMode::Velocity { margin: VELOCITY_MARGIN }];
    let mut out = skipped;
    for (((slot, ring), mode), wanted) in out.iter_mut().zip(rings.iter_mut()).zip(modes).zip(wanted) {
        if wanted {
            let target: Tex = ring.next(gpu, size.0, size.1, KIND)?;
            drawer.render(gpu, &target, &polys, mode)?;
            *slot = Data::new(DataKind::Tex, target);
        }
    }
    Ok((out, note.map(str::to_string)))
}

/// Whether the bodies of `new` may go on from where those of `old` are: the same collision
/// shape, moved by the same hand, and for bodies the solver moves the same starts. The material
/// and the look may differ, and so may the rows of bodies that follow their table.
fn goes_on(old: &Bodies, new: &Bodies) -> bool {
    old.shape == new.shape && old.mode == new.mode && (new.mode != Mode::Dynamic || old.starts == new.starts)
}

/// Makes group `index` of `world` anew from `bodies`, every body at its start, or where `states`
/// has it. Returns what kept bodies out, if anything did.
fn start_group(
    world: &mut World,
    index: usize,
    bodies: &Bodies,
    states: &[Option<BodyState>],
) -> Option<String> {
    if let Err(e) = world.set_group(index, bodies.shape.clone(), bodies.material, bodies.mode) {
        world.remove_group(index);
        return Some(format!("`bodies{index}`: {e}: its bodies are left out"));
    }
    for (start, state) in bodies.starts.iter().zip(states) {
        // A world that is full is said below.
        let _ = match state {
            Some(state) => world.resume(index, start, state),
            None => world.add(index, start),
        };
    }
    fill(world, index, bodies, 0.0)
}

/// Brings group `index` of `world` in line with the rows of `bodies`. A dynamic group gets
/// the bodies it still lacks, each at its start. A driven or fixed group is placed: every
/// body at its row, except where the row is held. Row k is body k either way. Returns what
/// kept bodies out, if anything did: the world takes only so many.
fn fill(world: &mut World, index: usize, bodies: &Bodies, jump: f32) -> Option<String> {
    let rows = bodies.starts.len();
    let placed = match bodies.mode {
        Mode::Dynamic => {
            bodies.starts.iter().skip(world.group_len(index)).try_for_each(|start| world.add(index, start))
        }
        _ => world.place_held(index, &bodies.starts, &bodies.held, jump),
    };
    let rest = rows.saturating_sub(world.group_len(index));
    placed.err().map(|e| format!("`bodies{index}`: {e} in all: the last {rest} of this group are left out"))
}

/// Hands the pushes and the targets of `bodies` to group `index` of `world`. They act on the
/// bodies as they move and start nothing over.
fn steer(world: &mut World, index: usize, bodies: &Bodies) {
    world.set_pushes(index, &bodies.pushes);
    world.set_targets(index, &bodies.targets, bodies.spring);
}

fn settings(cx: &CookContext<'_>) -> Result<Settings, CookError> {
    let gravity = match cx.param("gravity") {
        Some(Value::Vec3(v)) => v.map(|g| g as f32),
        _ => Settings::default().gravity,
    };
    Ok(Settings {
        gravity,
        plane: plane_of(cx.text("plane")?),
        floor: cx.bool("floor")?.then_some(cx.float("floor_height")? as f32),
        friction: cx.float("friction")? as f32,
        bounce: cx.float("bounce")? as f32,
        damping: cx.float("damping")? as f32,
        spin_damping: cx.float("spin_damping")? as f32,
    })
}

/// The plane a choice of `plane` names; no plane for any other text.
pub fn plane_of(name: &str) -> Plane {
    match name {
        "xy" => Plane::Xy,
        "xz" => Plane::Xz,
        "yz" => Plane::Yz,
        _ => Plane::Off,
    }
}

/// A box of 1 m on the GPU, or none without a GPU or when the upload fails.
fn unit_model(gpu: Option<&Gpu>) -> Option<Arc<Model>> {
    let mesh = penumbra_mesh::prim::cuboid([1.0; 3]).ok()?;
    Model::upload(gpu?, mesh, "physics body").ok().map(|(model, _)| Arc::new(model))
}

/// Every body as geometry: the model of its group, placed where the body is. A group without a
/// model is drawn as `unit`, one whose model is empty not at all. Also a note when the renderer's
/// limit of draws cut the bodies short.
fn geo_of(groups: &[(usize, &Bodies, Vec<Placement>)], unit: Option<&Arc<Model>>) -> (Geo, Option<String>) {
    let mut items: Vec<Item> = Vec::new();
    let mut removed: Vec<Removed> = Vec::new();
    let mut offset = 0u32;
    let mut left_out = 0usize;
    let stand_in = unit.map(|u| Geo::single(u.clone())).unwrap_or_default();
    for (_, bodies, placements) in groups {
        let geo = bodies.model.as_ref().unwrap_or(&stand_in);
        let model = &geo.items;
        // One past the highest part id of the model, so every body keeps part ids of its own.
        let parts = geo.part_count();
        let (first, mut drawn) = (offset, 0usize);
        for p in placements {
            if items.len() + model.len() > MAX_DRAWS {
                left_out += 1;
                continue;
            }
            let m = trs(p.translate, p.rotate_degrees, p.scale.map(f64::from));
            items.extend(model.iter().map(|i| Item {
                world: mul(&m, &i.world),
                part_offset: i.part_offset.saturating_add(offset),
                ..i.clone()
            }));
            offset = offset.saturating_add(parts);
            drawn += 1;
        }
        let gone = geo.removed_in_copies(drawn).into_iter();
        removed.extend(gone.map(|r| Removed { part_offset: r.part_offset.saturating_add(first), ..r }));
    }
    let note = (left_out > 0)
        .then(|| format!("the renderer draws {MAX_DRAWS} pieces at most: {left_out} bodies are not shown"));
    (Geo { items, removed, preview: None }, note)
}

/// The items of `geo` that can be obstacles: the copies placed by textures are left out, since
/// where they are is known on the GPU only.
fn solid(geo: Option<&Geo>) -> impl Iterator<Item = &Item> {
    geo.map(|g| g.items.as_slice()).unwrap_or_default().iter().filter(|i| i.instances.is_none())
}

/// Per obstacle of `geo` what its mesh is built from and where it stands, and a note about
/// what was left out.
fn obstacle_parts(geo: Option<&Geo>) -> (Vec<Form>, Vec<Place>, Option<String>) {
    let (forms, places) = solid(geo)
        .map(|i| {
            let (form, place) = split(&i.world);
            ((i.model.id, form), place)
        })
        .unzip();
    let left_out = geo.is_some_and(|g| g.items.iter().any(|i| i.instances.is_some()));
    let note = left_out.then(|| {
        "copies placed by textures (geo.tex_instance) are no obstacles: the bodies pass through".into()
    });
    (forms, places, note)
}

/// The obstacles of `geo`, built from `forms` and standing at `places` ([`obstacle_parts`]).
fn obstacles_of(geo: Option<&Geo>, forms: &[Form], places: &[Place]) -> Vec<Obstacle> {
    let parts = solid(geo).zip(forms).zip(places);
    parts.map(|((item, (_, form)), place)| shaped(item.model.mesh(), form, *place)).collect()
}

/// `mesh` standing where `world` puts it, as an obstacle.
pub fn obstacle_of(mesh: &Mesh, world: &Mat4) -> Obstacle {
    let (form, place) = split(world);
    shaped(mesh, &form, place)
}

/// `mesh` sized and sheared by `form`, as an obstacle at `place`.
fn shaped(mesh: &Mesh, form: &[[f64; 3]; 3], place: Place) -> Obstacle {
    let formed = |p: [f32; 3]| {
        let [x, y, z] = p.map(f64::from);
        form.map(|r| (r[0] * x + r[1] * y + r[2] * z) as f32)
    };
    Obstacle {
        vertices: mesh.vertices.iter().map(|v| formed(v.position)).collect(),
        triangles: mesh.indices.as_chunks::<3>().0.to_vec(),
        place,
    }
}

/// Whether obstacles built from `old` still have the forms `new`: the same models in the same
/// order, sized and sheared alike. The split of a matrix that only turns gives its form anew
/// on every frame, off by rounding, so alike allows for a millionth.
fn same_forms(old: &[Form], new: &[Form]) -> bool {
    let alike = |a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]| {
        let size = a.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
        a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() <= 1e-6 * size)
    };
    old.len() == new.len() && old.iter().zip(new).all(|((ia, fa), (ib, fb))| ia == ib && alike(fa, fb))
}

/// What the mesh of an obstacle is built from: its model, and the part of its matrix that
/// changes its form (size and shear). While both stay, the obstacle only moves.
type Form = (u64, [[f64; 3]; 3]);

/// Splits where an item stands into the part that changes its form and the part that only
/// moves it: `world` is the move (a turn, then a shift) applied after the form. A matrix that
/// flattens the item has no turn to take out: all but its shift then counts as form.
pub fn split(world: &Mat4) -> ([[f64; 3]; 3], Place) {
    let [[a, b, c, tx], [d, e, f, ty], [g, h, i, tz], _] = *world;
    let shift = [tx, ty, tz].map(|v| v as f32);
    let whole = ([[a, b, c], [d, e, f], [g, h, i]], Place { translate: shift, ..Place::default() });
    let dot = |p: [f64; 3], q: [f64; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    // The columns, made square to each other one after the other (Gram-Schmidt): the turn is
    // what is left of them, the form is what was taken off.
    let (c0, c1, c2) = ([a, d, g], [b, e, h], [c, f, i]);
    let size = dot(c0, c0).max(dot(c1, c1)).max(dot(c2, c2)).sqrt();
    let unit = |v: [f64; 3]| {
        let len = dot(v, v).sqrt();
        (len.is_finite() && len > 1e-9 * size && len > 0.0).then(|| (v.map(|x| x / len), len))
    };
    let less = |v: [f64; 3], q: [f64; 3], by: f64| [v[0] - by * q[0], v[1] - by * q[1], v[2] - by * q[2]];
    let Some((q0, u00)) = unit(c0) else { return whole };
    let u01 = dot(q0, c1);
    let Some((q1, u11)) = unit(less(c1, q0, u01)) else { return whole };
    let (u02, u12) = (dot(q0, c2), dot(q1, c2));
    let Some((q2, u22)) = unit(less(less(c2, q0, u02), q1, u12)) else { return whole };
    // A mirror is form: a turn never mirrors.
    let cross = [q0[1] * q1[2] - q0[2] * q1[1], q0[2] * q1[0] - q0[0] * q1[2], q0[0] * q1[1] - q0[1] * q1[0]];
    let (q2, u22) = if dot(cross, q2) < 0.0 { (q2.map(|x| -x), -u22) } else { (q2, u22) };
    let turn = [[q0[0], q1[0], q2[0]], [q0[1], q1[1], q2[1]], [q0[2], q1[2], q2[2]]];
    let place = Place { translate: shift, turn: turn.map(|r| r.map(|v| v as f32)) };
    ([[u00, u01, u02], [0.0, u11, u12], [0.0, 0.0, u22]], place)
}

/// The placements as a table: the column names, then one row per body, group after group.
/// Places are written as the solver holds them (single precision), angles to a ten-thousandth
/// of a degree.
fn table_of(groups: &[(usize, &Bodies, Vec<Placement>)]) -> Result<Table, Error> {
    let count: usize = groups.iter().map(|(_, _, p)| p.len()).sum();
    let mut rows = Vec::with_capacity(count.min(MAX_BODIES) + 1);
    rows.push(OUT_COLUMNS.iter().map(ToString::to_string).collect());
    for (index, _, placements) in groups {
        let group = index.to_string();
        for p in placements {
            let mut row: Vec<String> = Vec::with_capacity(OUT_COLUMNS.len());
            row.extend(p.translate.iter().map(|v| (*v as f32).to_string()));
            row.extend(p.rotate_degrees.iter().map(|v| {
                let rounded = (v * 1e4).round() / 1e4;
                // No "-0".
                if rounded == 0.0 { "0".to_string() } else { rounded.to_string() }
            }));
            row.extend(p.scale.iter().map(ToString::to_string));
            row.push(group.clone());
            rows.push(row);
        }
    }
    Table::new(rows)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use penumbra_core::{FrameTime, NodePath, ParamPath, Rate, Table, Tick, Value};
    use penumbra_graph::{Cooker, JobPool, Kept, Network, Op, Port};
    use penumbra_mesh::prim;
    use penumbra_physics::{Material, Shape, Start};

    use super::group::shape_of;
    use super::*;
    use crate::builtin_types;
    use crate::geo::placements;

    const IDENTITY: Mat4 = penumbra_gpu::geo::IDENTITY;

    fn create(path: &str, kind: &str) -> Op {
        Op::Create { path: NodePath::parse(path).unwrap(), kind: kind.into(), params: Default::default() }
    }

    fn set(p: &str, v: impl Into<Value>) -> Op {
        Op::Set { param: ParamPath::parse(p).unwrap(), value: v.into() }
    }

    fn connect(from: &str, to: &str, input: u32) -> Op {
        Op::Connect { from: from.parse().unwrap(), output: 0, to: to.parse().unwrap(), input }
    }

    /// A `table.text` at `/t<n>` holding `text`, wired into a `physics.bodies` at `/b<n>`, wired
    /// into input `n` of the solver at `/r`.
    fn group(n: u32, text: &str) -> Vec<Op> {
        let (t, b) = (format!("/t{n}"), format!("/b{n}"));
        vec![
            create(&t, "table.text"),
            set(&format!("{t}.text"), text),
            set(&format!("{t}.format"), "csv"),
            create(&b, group::KIND),
            connect(&t, &b, 0),
            connect(&b, "/r", n),
        ]
    }

    /// A network of the solver at `/r` and one group per text ([`group`]).
    struct Rig {
        types: Arc<penumbra_graph::NodeTypes>,
        net: Arc<Network>,
        cooker: Cooker,
        frame: i64,
        /// The outputs somebody reads; both are made only while read.
        shown: Vec<usize>,
    }

    impl Rig {
        fn new(texts: &[&str]) -> Self {
            let types = Arc::new(builtin_types().unwrap());
            let mut ops = vec![create("/r", KIND)];
            for (n, text) in texts.iter().enumerate() {
                ops.extend(group(n as u32, text));
            }
            let net = Arc::new(Network::new().apply(&types, &ops).unwrap().network);
            let cooker = Cooker::new(types.clone(), Arc::new(JobPool::new(1).unwrap()));
            Self { types, net, cooker, frame: 0, shown: vec![GEO_OUT, TABLE_OUT] }
        }

        fn apply(&mut self, ops: &[Op]) {
            self.net = Arc::new(self.net.apply(&self.types, ops).unwrap().network);
        }

        /// Cooks `frames` show frames at 60 a second.
        fn cook(&mut self, frames: i64) {
            let id = self.net.resolve(&"/r".parse().unwrap()).unwrap();
            for _ in 0..frames {
                let time = FrameTime {
                    frame: self.frame,
                    tick: Tick::from_seconds(self.frame as f64 / 60.0),
                    rate: Rate::FPS_60,
                };
                let shown: Vec<Port> =
                    self.shown.iter().map(|output| Port { node: id, output: *output as u32 }).collect();
                self.cooker.cook_showing(&self.net, time, &[id], &[], &shown);
                self.frame += 1;
            }
        }

        /// Cooks `frames` show frames at 60 a second and returns the table and the warning.
        fn run(&mut self, frames: i64) -> (Table, Option<String>) {
            let id = self.net.resolve(&"/r".parse().unwrap()).unwrap();
            self.cook(frames);
            let status = self.cooker.status(id).unwrap();
            assert!(status.error.is_none(), "{:?}", status.error);
            let port = Port { node: id, output: TABLE_OUT as u32 };
            let out = self.cooker.output(port).unwrap().get::<Table>().unwrap().clone();
            (out, status.warning)
        }

        /// The warning of the node at `path`.
        fn warning(&self, path: &str) -> Option<String> {
            let id = self.net.resolve(&path.parse().unwrap()).unwrap();
            self.cooker.status(id).unwrap().warning
        }
    }

    fn number(table: &Table, row: usize, col: usize) -> f64 {
        table.cell(row, col).parse().unwrap()
    }

    #[test]
    fn bodies_start_where_the_table_puts_them_then_fall_and_rest() {
        let mut rig = Rig::new(&["tx,ty,tz,sx\n0,0,3\n5,0,2,2"]);
        let (out, warning) = rig.run(1);
        assert_eq!(warning, None);
        assert_eq!(out.rows()[0], OUT_COLUMNS);
        assert_eq!(out.rows()[1], ["0", "0", "3", "0", "0", "0", "1", "1", "1", "0"]);
        assert_eq!(out.rows()[2], ["5", "0", "2", "0", "0", "0", "2", "1", "1", "0"]);
        let (out, _) = rig.run(2);
        assert!(number(&out, 1, 2) < 3.0, "time moves the bodies from the second frame on");
        let (out, _) = rig.run(300);
        assert!((number(&out, 1, 2) - 0.5).abs() < 0.02, "{}", out.cell(1, 2));
        assert!((number(&out, 2, 2) - 0.5).abs() < 0.02, "{}", out.cell(2, 2));
        assert!((number(&out, 2, 0) - 5.0).abs() < 0.02);
        // What comes out is what geo.instance reads.
        let (places, warning) = placements(&out);
        assert_eq!((places.len(), warning), (2, None));
        // Without a GPU there is no box to draw the bodies as: the geometry is empty, no error.
        let id = rig.net.resolve(&"/r".parse().unwrap()).unwrap();
        let geo = rig.cooker.output(Port { node: id, output: GEO_OUT as u32 }).unwrap();
        assert!(geo.get::<Geo>().unwrap().items.is_empty());
    }

    #[test]
    fn pictures_without_a_gpu_are_named_and_the_bodies_move_on() {
        let mut rig = Rig::new(&["tz
3"]);
        rig.shown = vec![TABLE_OUT, MASK_OUT, VELOCITY_OUT];
        let (out, warning) = rig.run(30);
        assert!(number(&out, 1, 2) < 2.9, "the body falls");
        assert!(warning.is_some_and(|w| w.contains("no GPU")));
    }

    #[test]
    fn reset_and_a_new_table_start_over_and_params_do_not() {
        let mut rig = Rig::new(&["tz\n3"]);
        let (out, _) = rig.run(30);
        let fallen = number(&out, 1, 2);
        assert!(fallen < 2.9);
        // Gravity turned off: the body keeps its speed and goes on from where it is.
        rig.apply(&[set("/r.gravity", Value::Vec3([0.0; 3]))]);
        let (out, _) = rig.run(2);
        let z = number(&out, 1, 2);
        assert!(z < fallen && z > 0.6, "{z}");
        // So it does when its group gets another material.
        rig.apply(&[set("/b0.friction", 0.1), set("/b0.density", 5.0)]);
        let (out, _) = rig.run(2);
        assert!(number(&out, 1, 2) < z, "a new material does not start the bodies over");
        rig.apply(&[set("/r.reset", true)]);
        assert_eq!(rig.run(3).0.cell(1, 2), "3");
        rig.apply(&[set("/r.reset", false), set("/r.speed", 0.0)]);
        assert_eq!(rig.run(10).0.cell(1, 2), "3", "speed 0 holds the bodies");
        rig.apply(&[set("/r.speed", 1.0), set("/r.gravity", Value::Vec3([0.0, 0.0, -9.81]))]);
        assert!(number(&rig.run(10).0, 1, 2) < 3.0);
        rig.apply(&[set("/t0.text", "tz\n7\n9")]);
        let (out, _) = rig.run(1);
        assert_eq!((out.num_rows(), out.cell(1, 2), out.cell(2, 2)), (3, "7", "9"));
        // The shape is part of the start: balls instead of boxes begin again.
        rig.run(20);
        rig.apply(&[set("/b0.shape", "sphere")]);
        assert_eq!(rig.run(1).0.cell(1, 2), "7");
    }

    #[test]
    fn a_table_that_does_not_fit_warns_at_its_group() {
        let mut rig = Rig::new(&["a,b\n1,2"]);
        let (out, warning) = rig.run(2);
        assert_eq!((out.num_rows(), warning), (1, None));
        assert!(rig.warning("/b0").unwrap().contains("names the columns"));
        // A row with a cell that is no number is a body all the same, at the cell's default.
        let mut rig = Rig::new(&["tz\n1\nhigh\n2"]);
        let (out, _) = rig.run(1);
        assert_eq!((out.num_rows(), out.cell(2, 2), out.cell(3, 2)), (4, "0", "2"));
        assert!(rig.warning("/b0").unwrap().contains("row 2"));
    }

    #[test]
    fn a_solver_without_a_group_says_what_to_connect() {
        let types = Arc::new(builtin_types().unwrap());
        let net = Arc::new(Network::new().apply(&types, &[create("/r", KIND)]).unwrap().network);
        let mut cooker = Cooker::new(types, Arc::new(JobPool::new(1).unwrap()));
        let id = net.resolve(&"/r".parse().unwrap()).unwrap();
        let time = FrameTime { frame: 0, tick: Tick::from_seconds(0.0), rate: Rate::FPS_60 };
        cooker.cook(&net, time, &[id], &[]);
        assert!(cooker.status(id).unwrap().error.unwrap().contains("physics.bodies"));
    }

    #[test]
    fn a_group_that_fails_is_named_and_the_others_go_on() {
        // A physics.bodies without a table is in error. Alone on the solver it is the error.
        let types = Arc::new(builtin_types().unwrap());
        let ops = [create("/r", KIND), create("/b0", group::KIND), connect("/b0", "/r", 0)];
        let net = Arc::new(Network::new().apply(&types, &ops).unwrap().network);
        let mut cooker = Cooker::new(types, Arc::new(JobPool::new(1).unwrap()));
        let id = net.resolve(&"/r".parse().unwrap()).unwrap();
        let time = FrameTime { frame: 0, tick: Tick::from_seconds(0.0), rate: Rate::FPS_60 };
        cooker.cook(&net, time, &[id], &[]);
        let error = cooker.status(id).unwrap().error.unwrap();
        assert!(error.contains("`bodies0`") && error.contains("failed"), "{error}");
        // Beside a group that works it is a warning, and the working group's bodies fall.
        let mut rig = Rig::new(&["tz\n3"]);
        rig.apply(&[create("/broken", group::KIND), connect("/broken", "/r", 1)]);
        let (out, warning) = rig.run(30);
        let warning = warning.unwrap();
        assert!(warning.contains("`bodies1`") && warning.contains("without its bodies"), "{warning}");
        assert!(out.num_rows() == 2 && number(&out, 1, 2) < 2.9);
        // Mended, it joins the world and the warning goes.
        let mut ops = vec![create("/t1", "table.text"), set("/t1.text", "tz\n7"), set("/t1.format", "csv")];
        ops.push(connect("/t1", "/broken", 0));
        rig.apply(&ops);
        let (out, warning) = rig.run(2);
        assert_eq!((out.num_rows(), warning), (3, None));
    }

    /// The text of a table with one row at `x`, 0.5 m over the floor.
    fn row_at(x: f64) -> String {
        format!("tx,tz\n{x},0.5")
    }

    #[test]
    fn a_driven_group_follows_its_table_and_pushes_what_is_in_its_way() {
        // Group 0: a box at rest at the origin. Group 1: a box the table moves.
        let mut rig = Rig::new(&["tz\n0.5", &row_at(-3.0)]);
        rig.apply(&[set("/b1.mode", "driven")]);
        let (out, warning) = rig.run(60);
        assert_eq!((out.num_rows(), warning), (3, None));
        assert_eq!((out.cell(2, 0), out.cell(2, 2)), ("-3", "0.5"), "gravity does not move a driven body");
        // The table moves its row by 5 cm a frame (3 m/s), through the box at rest.
        for k in 1..=120 {
            rig.apply(&[set("/t1.text", row_at(-3.0 + 0.05 * f64::from(k)))]);
            let (out, _) = rig.run(1);
            let (pushed, driven) = (number(&out, 1, 0), number(&out, 2, 0));
            // The frame a row changes in shows the body there: it does not lag a frame.
            assert!((driven - (-3.0 + 0.05 * f64::from(k))).abs() < 1e-4, "frame {k}: {driven}");
            assert!(pushed > driven + 0.95 || k < 30, "frame {k}: the driven box is inside the other");
        }
        // Let go of, the pushed box slides on a little and stops.
        let (out, _) = rig.run(120);
        let pushed = number(&out, 1, 0);
        assert!(pushed > 3.95 && pushed < 8.0, "pushed ahead: {pushed}");
        // A row that moves farther than `jump` in a frame puts the body there: to the far
        // side of the box it pushed, which is not swept along.
        rig.apply(&[set("/t1.text", row_at(12.0))]);
        let (out, _) = rig.run(30);
        assert_eq!(out.cell(2, 0), "12");
        assert_eq!(number(&out, 1, 0), pushed);
        // Rows come and go with their bodies, and row k stays body k.
        rig.apply(&[set("/t1.text", "tx,tz,sx\n8,0.5,1\n8,3,2\n8,6,1")]);
        let (out, _) = rig.run(1);
        assert_eq!(out.num_rows(), 5);
        assert_eq!((out.cell(3, 2), out.cell(3, 6), out.cell(4, 9)), ("3", "2", "1"));
        rig.apply(&[set("/t1.text", "tx,tz,sx\n8,0.5,3")]);
        let (out, warning) = rig.run(1);
        assert_eq!((out.num_rows(), out.cell(2, 6), warning), (3, "3", None));
    }

    #[test]
    fn time_that_stands_holds_no_driven_body_back() {
        let mut rig = Rig::new(&["tz\n0.5", &row_at(-3.0)]);
        rig.apply(&[set("/b1.mode", "driven")]);
        rig.run(60);
        rig.apply(&[set("/r.speed", 0.0)]);
        for k in 1..=60 {
            rig.apply(&[set("/t1.text", row_at(-3.0 + 0.1 * f64::from(k)))]);
            rig.run(1);
        }
        let (out, _) = rig.run(1);
        assert_eq!(out.cell(2, 0), "3", "the body is where its row is");
        rig.apply(&[set("/r.speed", 1.0)]);
        let (out, _) = rig.run(30);
        assert!(number(&out, 1, 0).abs() < 1e-3, "nothing was pushed meanwhile: {}", out.cell(1, 0));
    }

    #[test]
    fn a_fixed_group_holds_what_lands_on_it_and_a_switch_of_mode_starts_it_over() {
        // Group 0: a box hung at 2 m, with a speed its mode ignores. Group 1: a box dropped
        // on it.
        let mut rig = Rig::new(&["tz,vx,wz\n2,3,90", "tz\n5"]);
        rig.apply(&[set("/b0.mode", "fixed")]);
        let (out, warning) = rig.run(240);
        assert_eq!(warning, None);
        assert_eq!(out.rows()[1][..6], ["0", "0", "2", "0", "0", "0"], "it hangs where its row puts it");
        assert!((number(&out, 2, 2) - 3.0).abs() < 0.03, "the other rests on it: {}", out.cell(2, 2));
        // A change to the table moves it at once, and does not start anything over: the box
        // that rested on it falls on from where it is.
        rig.apply(&[set("/t0.text", "tx,tz\n6,2")]);
        let (out, _) = rig.run(1);
        assert_eq!((out.cell(1, 0), out.cell(1, 2)), ("6", "2"));
        assert!(number(&out, 2, 2) < 3.1 && number(&out, 2, 2) > 2.9);
        let (out, _) = rig.run(120);
        assert!((number(&out, 2, 2) - 0.5).abs() < 0.03, "{}", out.cell(2, 2));
        // Released, the fixed box starts from its row and falls too.
        rig.apply(&[set("/b0.mode", "dynamic")]);
        let (out, _) = rig.run(1);
        assert_eq!(out.cell(1, 2), "2");
        let (out, _) = rig.run(120);
        assert!((number(&out, 1, 2) - 0.5).abs() < 0.03, "{}", out.cell(1, 2));
        // Density does nothing for a body nothing moves: the param says so.
        let types = builtin_types().unwrap();
        let desc = types.get(group::KIND).unwrap().desc();
        let density = desc.params.iter().find(|p| p.name.as_str() == "density").unwrap();
        assert!(density.applies_label().contains("dynamic"), "{}", density.applies_label());
    }

    #[test]
    fn a_speed_at_the_start_throws_the_body() {
        let mut rig = Rig::new(&["tz,vx,wz\n1,2,90"]);
        rig.apply(&[set("/r.gravity", Value::Vec3([0.0; 3])), set("/r.floor", false)]);
        // The first frame shows the start; 60 more are one second.
        let (out, _) = rig.run(61);
        assert!((number(&out, 1, 0) - 2.0).abs() < 0.02, "{}", out.cell(1, 0));
        assert!((number(&out, 1, 5) - 90.0).abs() < 1.0, "{}", out.cell(1, 5));
    }

    #[test]
    fn a_ball_of_one_group_lands_on_a_box_of_another() {
        // Group 0: a box of 1 m at rest on the floor. Group 1: a ball of 1 m dropped on it.
        let mut rig = Rig::new(&["tz\n0.5", "tz\n4"]);
        rig.apply(&[set("/b1.shape", "sphere")]);
        let (out, warning) = rig.run(300);
        assert_eq!((out.num_rows(), warning), (3, None));
        assert_eq!((out.cell(1, 9), out.cell(2, 9)), ("0", "1"), "the group column names the input");
        assert!((number(&out, 1, 2) - 0.5).abs() < 0.02, "the box stays: {}", out.cell(1, 2));
        assert!((number(&out, 2, 2) - 1.5).abs() < 0.03, "the ball rests on it: {}", out.cell(2, 2));
        // The box's group leaves: its row goes, and the ball falls on to the floor.
        rig.apply(&[Op::Disconnect { to: "/r".parse().unwrap(), input: 0 }]);
        let (out, _) = rig.run(120);
        assert_eq!((out.num_rows(), out.cell(1, 9)), (2, "1"));
        assert!((number(&out, 1, 2) - 0.5).abs() < 0.03, "{}", out.cell(1, 2));
    }

    #[test]
    fn a_changed_group_starts_over_and_the_others_go_on() {
        let mut rig = Rig::new(&["tz,vx\n1,1", "tx,tz,vx\n0,5,1"]);
        rig.apply(&[set("/r.gravity", Value::Vec3([0.0; 3])), set("/r.floor", false)]);
        let (out, _) = rig.run(31);
        let (a, b) = (number(&out, 1, 0), number(&out, 2, 0));
        assert!((a - 0.5).abs() < 0.02 && (b - 0.5).abs() < 0.02, "{a} {b}");
        rig.apply(&[set("/t1.text", "tx,tz,vx\n9,5,1\n9,7,1")]);
        let (out, _) = rig.run(1);
        assert_eq!(out.num_rows(), 4);
        assert!(number(&out, 1, 0) > a, "group 0 went on: {}", out.cell(1, 0));
        assert_eq!((out.cell(2, 0), out.cell(3, 0)), ("9", "9"), "group 1 shows its new start");
        let (out, _) = rig.run(30);
        assert!((number(&out, 1, 0) - 1.0).abs() < 0.04, "{}", out.cell(1, 0));
        assert!((number(&out, 2, 0) - 9.5).abs() < 0.02, "{}", out.cell(2, 0));
    }

    #[test]
    fn bodies_beyond_the_limit_of_the_world_are_left_out_with_a_warning() {
        // Two groups of 2500 bodies, far apart and at rest in empty space.
        let rows = |y: usize| -> String {
            let mut text = String::from("tx,ty");
            for k in 0..2500 {
                text.push_str(&format!("\n{},{y}", k * 3));
            }
            text
        };
        let mut rig = Rig::new(&[&rows(0), &rows(10)]);
        rig.apply(&[set("/r.gravity", Value::Vec3([0.0; 3])), set("/r.floor", false)]);
        let (out, warning) = rig.run(2);
        assert_eq!(out.num_rows(), 1 + MAX_BODIES);
        assert_eq!((out.cell(2500, 9), out.cell(2501, 9)), ("0", "1"));
        let warning = warning.unwrap();
        assert!(warning.contains("`bodies1`") && warning.contains("the last 1000"), "{warning}");
    }

    #[test]
    fn the_shape_follows_the_model_and_the_choice() {
        let mesh = prim::moved(prim::cuboid([2.0, 4.0, 6.0]).unwrap(), [1.0, 0.0, 0.0]);
        let (shape, note) = shape_of("box", [(&mesh, &IDENTITY)].into_iter());
        assert_eq!((shape, note), (Shape::Box { center: [1.0, 0.0, 0.0], half: [1.0, 2.0, 3.0] }, None));
        let (shape, _) = shape_of("sphere", [(&mesh, &IDENTITY)].into_iter());
        assert_eq!(shape, Shape::Sphere { center: [1.0, 0.0, 0.0], radius: 3.0 });
        // Where the model stands counts: twice as big, one up.
        let world = trs([0.0, 0.0, 1.0], [0.0; 3], [2.0; 3]);
        let (shape, _) = shape_of("box", [(&mesh, &world)].into_iter());
        assert_eq!(shape, Shape::Box { center: [2.0, 0.0, 1.0], half: [2.0, 4.0, 6.0] });
        let (shape, note) = shape_of("hull", [(&mesh, &IDENTITY)].into_iter());
        assert!(matches!(shape, Shape::Hull { .. }) && note.is_none());
        // A flat model has no hull: its box stands in, and the node says so.
        let flat = prim::plane([1.0, 1.0]).unwrap();
        let (shape, note) = shape_of("hull", [(&flat, &IDENTITY)].into_iter());
        assert!(matches!(shape, Shape::Box { .. }));
        assert!(note.unwrap().contains("box around the model"));
        // No model: a box of 1 m, or a ball as wide.
        assert_eq!(shape_of("hull", std::iter::empty()).0, Shape::Box { center: [0.0; 3], half: [0.5; 3] });
        assert_eq!(shape_of("sphere", std::iter::empty()).0, Shape::Sphere { center: [0.0; 3], radius: 0.5 });
    }

    #[test]
    fn bodies_land_on_a_mesh_where_it_stands() {
        // A slab 4 x 4 x 0.2 lifted to z = 2: its top is at 2.1.
        let slab = prim::cuboid([4.0, 4.0, 0.2]).unwrap();
        let world_of_slab = trs([0.0, 0.0, 2.0], [0.0; 3], [1.0; 3]);
        let obstacle = obstacle_of(&slab, &world_of_slab);
        assert_eq!(obstacle.triangles.len(), 12);
        let mut world = World::new(Settings::default());
        world
            .set_group(0, shape_of("box", std::iter::empty()).0, Material::default(), Mode::Dynamic)
            .unwrap();
        world.set_obstacles(vec![obstacle]).unwrap();
        world.add(0, &Start { translate: [0.0, 0.0, 4.0], ..Start::default() }).unwrap();
        for _ in 0..300 {
            world.step(1.0 / 60.0, 1);
        }
        let z = world.placements(0)[0].translate[2];
        assert!((z - 2.6).abs() < 0.03, "{z}");
    }

    /// The matrix `split` took apart, put together again: the turn times the form, then the shift.
    fn joined(form: &[[f64; 3]; 3], place: &Place) -> [[f64; 4]; 3] {
        std::array::from_fn(|r| {
            std::array::from_fn(|c| match c {
                3 => f64::from(place.translate[r]),
                _ => (0..3).map(|k| f64::from(place.turn[r][k]) * form[k][c]).sum(),
            })
        })
    }

    #[test]
    fn a_matrix_splits_into_a_form_and_a_move() {
        let unit = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let near = |a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]| {
            a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() < 1e-9)
        };
        // Moved and turned only: the form is that of the model, whatever the turn. Two turns
        // of one model are therefore the same obstacle at another place.
        let (form_a, place_a) = split(&trs([1.0, 2.0, 3.0], [20.0, -35.0, 70.0], [1.0; 3]));
        let (form_b, place_b) = split(&trs([-4.0, 0.0, 0.5], [170.0, 80.0, -160.0], [1.0; 3]));
        assert!(near(&form_a, &unit) && near(&form_b, &unit), "{form_a:?} {form_b:?}");
        assert_eq!(place_a.translate, [1.0, 2.0, 3.0]);
        assert_ne!(place_a.turn, place_b.turn);
        assert!(same_forms(&[(7, form_a)], &[(7, form_b)]));
        assert!(!same_forms(&[(7, form_a)], &[(8, form_b)]), "another model is another obstacle");
        assert!(!same_forms(&[(7, form_a)], &[(7, form_b), (7, form_b)]));
        // A size is form, and stays the same form while the obstacle turns.
        let (wide, _) = split(&trs([0.0; 3], [0.0, 0.0, 30.0], [2.0, 1.0, 0.5]));
        let (wide_turned, _) = split(&trs([5.0, 0.0, 0.0], [40.0, 10.0, -80.0], [2.0, 1.0, 0.5]));
        assert!(near(&wide, &[[2.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.5]]), "{wide:?}");
        assert!(same_forms(&[(7, wide)], &[(7, wide_turned)]));
        assert!(!same_forms(&[(7, wide)], &[(7, form_a)]), "a new size is a new obstacle");
        // Every split gives back its matrix, a mirror and a shear included, and its turn is
        // a rotation: square columns, no mirror.
        let mut sheared = trs([1.0, -2.0, 0.25], [15.0, 25.0, 35.0], [1.5, -0.7, 2.0]);
        sheared[0][1] += 0.4;
        sheared[2][0] -= 0.3;
        for world in [trs([3.0, 1.0, 2.0], [10.0, 20.0, 30.0], [-1.0, 2.0, 3.0]), sheared, IDENTITY] {
            let (form, place) = split(&world);
            let back = joined(&form, &place);
            for r in 0..3 {
                for c in 0..4 {
                    assert!((back[r][c] - world[r][c]).abs() < 1e-5, "{world:?} came back as {back:?}");
                }
            }
            let t = place.turn.map(|r| r.map(f64::from));
            for a in 0..3 {
                for b in 0..3 {
                    let dot: f64 = (0..3).map(|k| t[k][a] * t[k][b]).sum();
                    assert!((dot - if a == b { 1.0 } else { 0.0 }).abs() < 1e-5);
                }
            }
            let det = t[0][0] * (t[1][1] * t[2][2] - t[1][2] * t[2][1])
                - t[0][1] * (t[1][0] * t[2][2] - t[1][2] * t[2][0])
                + t[0][2] * (t[1][0] * t[2][1] - t[1][1] * t[2][0]);
            assert!((det - 1.0).abs() < 1e-5, "the turn mirrors: {det}");
        }
        // A matrix that flattens has no turn to take out: all of it but the shift is form,
        // and a matrix that is not a number does not panic.
        let flat = trs([1.0, 2.0, 3.0], [0.0, 30.0, 0.0], [1.0, 1.0, 0.0]);
        let (form, place) = split(&flat);
        assert_eq!(place, Place { translate: [1.0, 2.0, 3.0], ..Place::default() });
        assert!((form[0][0] - flat[0][0]).abs() < 1e-12);
        let _ = split(&[[f64::NAN; 4]; 4]);
        let _ = split(&[[0.0; 4]; 4]);
    }

    #[test]
    fn a_turned_slab_holds_a_body_as_one_baked_into_the_world_did() {
        // A slab 4 x 4 x 0.2, tilted by 90 degrees about x so that its 4 x 4 face stands
        // upright in the plane y = 0, then lifted: its top edge is at z = 3.
        let slab = prim::cuboid([4.0, 4.0, 0.2]).unwrap();
        let obstacle = obstacle_of(&slab, &trs([0.0, 0.0, 1.0], [90.0, 0.0, 0.0], [1.0; 3]));
        assert!(obstacle.vertices.iter().all(|v| v[2].abs() == 0.1), "the mesh stays in its own space");
        let mut world = World::new(Settings::default());
        world
            .set_group(0, shape_of("box", std::iter::empty()).0, Material::default(), Mode::Dynamic)
            .unwrap();
        world.set_obstacles(vec![obstacle]).unwrap();
        world.add(0, &Start { translate: [0.0, 0.0, 5.0], ..Start::default() }).unwrap();
        for _ in 0..300 {
            world.step(1.0 / 60.0, 1);
        }
        // The box of 1 m balances on the 0.2 m wide top edge, or has tipped off it to the floor.
        let p = world.placements(0)[0].translate;
        assert!((p[2] - 3.5).abs() < 0.03 || p[2] < 1.0, "{p:?}");
        assert!(p[1].abs() > 0.55 || (p[2] - 3.5).abs() < 0.03, "it is not inside the slab: {p:?}");
    }

    #[test]
    fn the_angles_that_come_out_turn_a_copy_as_the_body_is_turned() {
        // Bodies that start turned and stay so: nothing pulls, nothing spins. What comes out,
        // read as geo.instance reads it, is the turn that went in, also where the y turn
        // looks straight along an axis and the angles themselves come out as others.
        let turns = [[20.0, -35.0, 70.0], [170.0, 80.0, -160.0], [-40.0, 90.0, 25.0], [0.0, 0.0, 359.0]];
        let mut text = String::from("tx,rx,ry,rz");
        for (k, [rx, ry, rz]) in turns.iter().enumerate() {
            text.push_str(&format!("\n{},{rx},{ry},{rz}", k * 5));
        }
        let mut rig = in_space(&[&text]);
        let (out, _) = rig.run(20);
        let places: Vec<_> = placements(&out).0.into_iter().map(|(m, _)| m).collect();
        assert_eq!(places.len(), turns.len());
        for (k, degrees) in turns.iter().enumerate() {
            let want = trs([k as f64 * 5.0, 0.0, 0.0], *degrees, [1.0; 3]);
            for r in 0..3 {
                for c in 0..4 {
                    let (got, want) = (places[k][r][c], want[r][c]);
                    assert!((got - want).abs() < 2e-3, "{degrees:?}, row {r}, column {c}: {got} for {want}");
                }
            }
        }
        // A body that spins comes out turned by as much as it spun: 90 degrees a second
        // about x for a third of a second.
        let mut rig = in_space(&["wx\n90"]);
        let (out, _) = rig.run(21);
        let places: Vec<_> = placements(&out).0.into_iter().map(|(m, _)| m).collect();
        let want = trs([0.0; 3], [30.0, 0.0, 0.0], [1.0; 3]);
        for r in 0..3 {
            for c in 0..3 {
                assert!((places[0][r][c] - want[r][c]).abs() < 0.02, "{:?}", places[0]);
            }
        }
    }

    /// A `physics.field` at `/f<n>` with `params`, wired into `field<n>` of the solver at `/r`.
    fn field(n: u32, params: &[(&str, Value)]) -> Vec<Op> {
        let path = format!("/f{n}");
        let mut ops = vec![create(&path, field::KIND)];
        ops.extend(params.iter().map(|(name, value)| set(&format!("{path}.{name}"), value.clone())));
        ops.push(connect(&path, "/r", FIELDS as u32 + n));
        ops
    }

    /// A rig of the groups `texts` in empty space: no gravity, no floor.
    fn in_space(texts: &[&str]) -> Rig {
        let mut rig = Rig::new(texts);
        rig.apply(&[set("/r.gravity", Value::Vec3([0.0; 3])), set("/r.floor", false)]);
        rig
    }

    #[test]
    fn a_wind_blows_the_dynamic_bodies_and_a_table_holds_several_fields() {
        // Group 0 is dynamic, group 1 fixed.
        let mut rig = in_space(&["tz\n1", "tx,tz\n5,1"]);
        rig.apply(&[set("/b1.mode", "fixed")]);
        let along_x = Value::Vec3([1.0, 0.0, 0.0]);
        rig.apply(&field(0, &[("type", "wind".into()), ("strength", 2.0.into()), ("direction", along_x)]));
        // The first frame shows the start; 60 more are one second at 2 m/s^2: 1 m.
        let (out, warning) = rig.run(61);
        assert_eq!(warning, None);
        assert!((number(&out, 1, 0) - 1.0).abs() < 0.05, "{}", out.cell(1, 0));
        assert_eq!((out.cell(2, 0), out.cell(2, 2)), ("5", "1"), "a fixed body feels no wind");
        // Switched off, the body keeps its 2 m/s and gains none.
        rig.apply(&[set("/f0.strength", 0.0)]);
        let (out, _) = rig.run(60);
        assert!((number(&out, 1, 0) - 3.0).abs() < 0.1, "{}", out.cell(1, 0));
        // A table in place of the node, with two winds against the way: 4 m/s^2 together stop
        // the body within half a second and send it back.
        let fields = "type,strength,dx\nwind,-2,1\n1,-2,1";
        let mut ops = vec![create("/ft", "table.text"), set("/ft.text", fields), set("/ft.format", "csv")];
        ops.push(connect("/ft", "/r", FIELDS as u32 + 1));
        rig.apply(&ops);
        let (out, warning) = rig.run(60);
        assert_eq!(warning, None);
        assert!((number(&out, 1, 0) - 3.0).abs() < 0.15, "back where it was: {}", out.cell(1, 0));
        // A row that cannot be read is left out and said; the other rows act.
        rig.apply(&[set("/ft.text", "type,strength,dx\nstorm,-2,1\nwind,0,1\nwind,,1\nwind,x,1")]);
        let (out, warning) = rig.run(30);
        let warning = warning.unwrap();
        assert!(warning.contains("`field1`") && warning.contains("2 rows are left out"), "{warning}");
        let coasting = number(&out, 1, 0);
        assert!((coasting - 2.0).abs() < 0.15, "it went on at -2 m/s: {coasting}");
        // The table of a group wired in by mistake is no field, and the node says what is missing.
        rig.apply(&[set("/ft.text", "tx,ty,tz\n1,2,3")]);
        let (_, warning) = rig.run(2);
        let warning = warning.unwrap();
        assert!(warning.contains("`field1`") && warning.contains("`strength`"), "{warning}");
        // A node in error on a field input is named, and the solver runs on.
        rig.apply(&[create("/empty", "table.from_chan"), connect("/empty", "/r", FIELDS as u32 + 2)]);
        let (out, warning) = rig.run(30);
        let warning = warning.unwrap();
        assert!(warning.contains("the node on `field2` failed"), "{warning}");
        assert!(number(&out, 1, 0) < coasting - 0.5, "the body moves on: {}", out.cell(1, 0));
    }

    #[test]
    fn a_point_pulls_within_its_radius() {
        // Two bodies 3 m and 8 m from a point that reaches 5 m.
        let mut rig = in_space(&["tx\n3\n8"]);
        rig.apply(&field(0, &[("strength", 4.0.into()), ("radius", 5.0.into())]));
        let (out, warning) = rig.run(31);
        assert_eq!(warning, None);
        // Half a second at 4 m/s^2: half a metre nearer.
        assert!((number(&out, 1, 0) - 2.5).abs() < 0.05, "{}", out.cell(1, 0));
        assert_eq!(out.cell(2, 0), "8", "out of reach");
        // The place of the point is a param like any other: moved beyond the first body, the
        // point pulls it the other way. A negative strength pushes away.
        rig.apply(&[set("/f0.position", Value::Vec3([8.0, 0.0, 3.0])), set("/f0.strength", -4.0)]);
        let (out, _) = rig.run(60);
        assert!(number(&out, 2, 2) < -0.5, "pushed down, away from the point above: {}", out.cell(2, 2));
        assert_eq!(out.cell(2, 0), "8");
    }

    #[test]
    fn a_kick_comes_once_each_time_its_trigger_turns_on() {
        let mut rig = in_space(&["tz\n1"]);
        let along_x = Value::Vec3([4.0, 0.0, 0.0]);
        let gust = [("type", "wind".into()), ("strength", 0.0.into()), ("kick", 3.0.into())];
        rig.apply(&field(0, &gust));
        rig.apply(&[set("/f0.direction", along_x)]);
        let (out, _) = rig.run(30);
        assert_eq!(out.cell(1, 0), "0", "no trigger, no kick");
        // The trigger turns on: 3 m/s from that frame on, however long it stays on.
        rig.apply(&[set("/f0.trigger", 1.0)]);
        let (out, _) = rig.run(60);
        assert!((number(&out, 1, 0) - 3.0).abs() < 0.06, "{}", out.cell(1, 0));
        rig.apply(&[set("/f0.trigger", 0.2)]);
        let (out, _) = rig.run(60);
        assert!((number(&out, 1, 0) - 6.0).abs() < 0.12, "{}", out.cell(1, 0));
        // On again: 3 m/s more.
        rig.apply(&[set("/f0.trigger", 0.9)]);
        let (out, _) = rig.run(60);
        assert!((number(&out, 1, 0) - 12.0).abs() < 0.2, "{}", out.cell(1, 0));
        // A field that comes with its trigger already on does not kick.
        let mut rig = in_space(&["tz\n1"]);
        rig.run(5);
        let mut held = gust.to_vec();
        held.push(("trigger", 1.0.into()));
        rig.apply(&field(0, &held));
        let (out, _) = rig.run(60);
        assert_eq!(out.cell(1, 0), "0", "the trigger was on when the field came");
        // Off and on again, it kicks: upwards, where a wind blows that is not told otherwise.
        rig.apply(&[set("/f0.trigger", 0.0)]);
        rig.run(1);
        rig.apply(&[set("/f0.trigger", 1.0)]);
        let (out, _) = rig.run(60);
        assert!((number(&out, 1, 2) - 4.0).abs() < 0.06, "{}", out.cell(1, 2));
    }

    /// A `table.text` at `path` holding `text`, wired into input `input` of the group `/b0`:
    /// 2 is `accelerations`, 3 is `targets`.
    fn steering(path: &str, text: &str, input: u32) -> Vec<Op> {
        vec![
            create(path, "table.text"),
            set(&format!("{path}.text"), text),
            set(&format!("{path}.format"), "csv"),
            connect(path, "/b0", input),
        ]
    }

    #[test]
    fn a_table_of_accelerations_pushes_each_body_and_starts_nothing_over() {
        // Three bodies, two rows: the third is not pushed.
        let mut rig = in_space(&["tx\n0\n3\n6"]);
        rig.apply(&steering("/push", "az,waz\n2\n-2,90", 2));
        let (out, warning) = rig.run(61);
        assert_eq!((warning, rig.warning("/b0")), (None, None));
        // One second at 2 m/s^2 up and down, and at 90 degrees/s^2 about z.
        assert!((number(&out, 1, 2) - 1.0).abs() < 0.05, "{}", out.cell(1, 2));
        assert!((number(&out, 2, 2) + 1.0).abs() < 0.05, "{}", out.cell(2, 2));
        assert!((number(&out, 2, 5) - 45.0).abs() < 2.0, "{}", out.cell(2, 5));
        assert_eq!((out.cell(3, 0), out.cell(3, 2), out.cell(1, 5)), ("6", "0", "0"));
        // Other pushes, more rows than bodies: every body goes on from where it is, at the
        // speed it has.
        rig.apply(&[set("/push.text", "az\n0\n0\n4\n9\n9")]);
        let (out, warning) = rig.run(60);
        assert_eq!((out.num_rows(), warning, rig.warning("/b0")), (4, None, None));
        assert!((number(&out, 1, 2) - 3.0).abs() < 0.1, "{}", out.cell(1, 2));
        assert!((number(&out, 2, 2) + 3.0).abs() < 0.1, "{}", out.cell(2, 2));
        assert!((number(&out, 3, 2) - 2.0).abs() < 0.1, "{}", out.cell(3, 2));
        // A row that is no number pushes nothing and keeps its place: the row after it still
        // pushes the second body.
        rig.apply(&[set("/push.text", "az\nup\n4")]);
        let (out, _) = rig.run(60);
        assert!(rig.warning("/b0").unwrap().contains("row 1 of `accelerations`"), "{:?}", rig.warning("/b0"));
        assert!((number(&out, 1, 2) - 5.0).abs() < 0.15, "it coasts at 2 m/s: {}", out.cell(1, 2));
        assert!((number(&out, 2, 2) + 3.0).abs() < 0.15, "braked to a halt and back: {}", out.cell(2, 2));
        // A table of something else is said.
        rig.apply(&[set("/push.text", "a,b\n1,2")]);
        rig.run(2);
        assert!(rig.warning("/b0").unwrap().contains("names the columns: ax"), "{:?}", rig.warning("/b0"));
        // Driven bodies take no push: they stay at their rows.
        rig.apply(&[set("/push.text", "az\n9\n9\n9"), set("/b0.mode", "driven")]);
        let (out, warning) = rig.run(30);
        assert_eq!((out.cell(1, 2), out.cell(3, 2), warning), ("0", "0", None));
    }

    #[test]
    fn targets_pull_the_bodies_into_a_figure_and_pull_0_lets_them_fall() {
        // Three boxes of 1 m at rest on the floor. Two have a target in the air.
        let mut rig = Rig::new(&["tx,tz\n0,0.5\n2,0.5\n4,0.5"]);
        rig.run(90);
        rig.apply(&steering("/to", "tx,ty,tz\n0,0,3\n2,1,3", 3));
        let (out, warning) = rig.run(240);
        assert_eq!((warning, rig.warning("/b0")), (None, None));
        let place = |out: &Table, row: usize| [number(out, row, 0), number(out, row, 1), number(out, row, 2)];
        let near = |p: [f64; 3], q: [f64; 3]| p.iter().zip(&q).all(|(a, b)| (a - b).abs() < 0.03);
        assert!(near(place(&out, 1), [0.0, 0.0, 3.0]), "{:?}", place(&out, 1));
        assert!(near(place(&out, 2), [2.0, 1.0, 3.0]), "{:?}", place(&out, 2));
        assert!(near(place(&out, 3), [4.0, 0.0, 0.5]), "no row, no pull: {:?}", place(&out, 3));
        // A target that moves starts nothing over: the body goes there from where it is.
        rig.apply(&[set("/to.text", "tx,ty,tz\n0,0,4\n2,1,3")]);
        let (out, _) = rig.run(3);
        let z = number(&out, 1, 2);
        assert!(z > 3.0 && z < 3.2, "on its way up from 3: {z}");
        let (out, _) = rig.run(240);
        assert!(near(place(&out, 1), [0.0, 0.0, 4.0]), "{:?}", place(&out, 1));
        // Half a pull holds them lower, no pull at all lets them fall to the floor.
        rig.apply(&[set("/b0.pull", 0.5)]);
        let (out, _) = rig.run(300);
        let z = number(&out, 2, 2);
        assert!(z < 2.9 && z > 2.5, "it sags by about 9.81 / 40: {z}");
        rig.apply(&[set("/b0.pull", 0.0)]);
        let (out, _) = rig.run(240);
        assert!((number(&out, 1, 2) - 0.5).abs() < 0.03, "{}", out.cell(1, 2));
        assert!((number(&out, 2, 2) - 0.5).abs() < 0.03, "{}", out.cell(2, 2));
        // Pulled again by a stiff spring, they are back within a second. A row that is no
        // number pulls nothing, the row after it keeps its body.
        let stiff =
            [set("/b0.pull", 1.0), set("/b0.stiffness", 400.0), set("/to.text", "tx,ty,tz\nup,0,3\n2,1,3")];
        rig.apply(&stiff);
        let (out, _) = rig.run(60);
        assert!(near(place(&out, 2), [2.0, 1.0, 3.0]), "{:?}", place(&out, 2));
        assert!((number(&out, 1, 2) - 0.5).abs() < 0.03, "{}", out.cell(1, 2));
        assert!(rig.warning("/b0").unwrap().contains("row 1 of `targets`"), "{:?}", rig.warning("/b0"));
        // The params of the spring say when they count.
        let types = builtin_types().unwrap();
        let desc = types.get(group::KIND).unwrap().desc();
        for name in ["pull", "stiffness", "pull_damping"] {
            let spec = desc.params.iter().find(|p| p.name.as_str() == name).unwrap();
            assert!(spec.applies_label().contains("targets"), "{name}: {}", spec.applies_label());
        }
    }

    fn place_of(out: &Table, row: usize) -> [f64; 3] {
        [number(out, row, 0), number(out, row, 1), number(out, row, 2)]
    }

    fn close(p: [f64; 3], q: [f64; 3], by: f64) -> bool {
        p.iter().zip(&q).all(|(a, b)| (a - b).abs() < by)
    }

    #[test]
    fn row_k_is_body_k_whatever_a_cell_holds() {
        // Dynamic: the second row has a cell that is no number. Its body starts with that cell
        // at 0 and keeps its number, so the third body still takes the third target.
        let mut rig = in_space(&["tx,ty\n0,0\nx,4\n6,0"]);
        rig.apply(&steering("/to", "tx,ty,tz\n0,0,3\n3,0,3\n6,0,3", 3));
        let (out, _) = rig.run(1);
        assert_eq!(out.num_rows(), 4, "three rows, three bodies");
        assert_eq!((out.cell(2, 0), out.cell(2, 1), out.cell(3, 0)), ("0", "4", "6"));
        let warning = rig.warning("/b0").unwrap();
        assert!(warning.contains("row 2") && warning.contains("not a number"), "{warning}");
        let (out, _) = rig.run(300);
        assert!(close(place_of(&out, 3), [6.0, 0.0, 3.0], 0.03), "{:?}", place_of(&out, 3));
        assert!(close(place_of(&out, 2), [3.0, 0.0, 3.0], 0.03), "{:?}", place_of(&out, 2));
        // Driven: a cell that turns bad for a frame holds its body where it is, and the rows
        // after it go on moving their own bodies.
        for mode in ["driven", "fixed"] {
            let mut rig = in_space(&["tx,tz\n0,5\n3,5\n6,5"]);
            rig.apply(&[set("/b0.mode", mode)]);
            rig.run(5);
            rig.apply(&[set("/t0.text", "tx,tz\n0.1,5\ninf,5\n6.1,5")]);
            let (out, _) = rig.run(1);
            assert_eq!(out.num_rows(), 4, "{mode}");
            let x = [1, 2, 3].map(|row| number(&out, row, 0));
            assert!(close(x, [0.1, 3.0, 6.1], 1e-4), "{mode}: {x:?}");
            assert!(rig.warning("/b0").unwrap().contains("row 2"), "{mode}");
            rig.apply(&[set("/t0.text", "tx,tz\n0.2,5\n3.1,5\n6.2,5")]);
            let (out, warning) = rig.run(1);
            let x = [1, 2, 3].map(|row| number(&out, row, 0));
            assert!(close(x, [0.2, 3.1, 6.2], 1e-4), "{mode}: {x:?}");
            assert_eq!((warning, rig.warning("/b0")), (None, None));
            // A new row with a bad cell appears, with that cell at 0.
            rig.apply(&[set("/t0.text", "tx,tz\n0.2,5\n3.1,5\n6.2,5\n-,7\n9,7")]);
            let (out, _) = rig.run(1);
            assert_eq!((out.num_rows(), out.cell(4, 0), out.cell(4, 2), out.cell(5, 0)), (6, "0", "7", "9"));
        }
    }

    #[test]
    fn the_first_4000_rows_are_the_bodies_and_headers_may_be_capitals() {
        // Row r starts 2 r up. Row 3 holds a bad cell: it is a body all the same, so the last
        // body is row 4000 and no row beyond it moves up.
        let mut text = String::from("TZ , Tx");
        for r in 1..=MAX_BODIES + 5 {
            text.push_str(&if r == 3 { "\nhigh,1".to_string() } else { format!("\n{},1", 2 * r) });
        }
        let mut rig = in_space(&[&text]);
        let (out, warning) = rig.run(1);
        assert_eq!((out.num_rows(), warning), (1 + MAX_BODIES, None));
        assert_eq!((out.cell(1, 2), out.cell(1, 0)), ("2", "1"), "the header is read whatever its case");
        assert_eq!(out.cell(MAX_BODIES, 2), (2 * MAX_BODIES).to_string());
        let warning = rig.warning("/b0").unwrap();
        assert!(warning.contains("row 3") && warning.contains("4000"), "{warning}");
        // So with the tables that steer.
        let mut rig = in_space(&["tx\n0\n3"]);
        rig.apply(&steering("/push", "AZ\n2\n-2", 2));
        let (out, _) = rig.run(61);
        assert!((number(&out, 1, 2) - 1.0).abs() < 0.05 && (number(&out, 2, 2) + 1.0).abs() < 0.05);
    }

    #[test]
    fn a_flattened_obstacle_stands_where_it_is_drawn() {
        // Flattened to a sheet, and squeezed beyond what a turn can be taken out of: neither
        // matrix splits, and both keep their shift.
        let flat = trs([10.0, 2.0, 3.0], [0.0; 3], [1.0, 1.0, 0.0]);
        let thin = trs([-4.0, 1.0, 0.5], [0.0, 30.0, 0.0], [1.0, 1.0, 1e-12]);
        for world in [flat, thin] {
            let (form, place) = split(&world);
            let back = joined(&form, &place);
            for r in 0..3 {
                for c in 0..4 {
                    assert!((back[r][c] - world[r][c]).abs() < 1e-6, "{world:?} came back as {back:?}");
                }
            }
        }
        // A box dropped over the sheet lands on it, 3 m up.
        let slab = prim::cuboid([4.0, 4.0, 0.2]).unwrap();
        let mut world = World::new(Settings::default());
        world
            .set_group(0, shape_of("box", std::iter::empty()).0, Material::default(), Mode::Dynamic)
            .unwrap();
        world.set_obstacles(vec![obstacle_of(&slab, &flat)]).unwrap();
        world.add(0, &Start { translate: [10.0, 2.0, 5.0], ..Start::default() }).unwrap();
        for _ in 0..300 {
            world.step(1.0 / 60.0, 1);
        }
        let z = world.placements(0)[0].translate[2];
        assert!((z - 3.5).abs() < 0.03, "{z}");
    }

    #[test]
    fn a_held_trigger_does_not_kick_when_a_field_before_it_goes() {
        let held = [
            ("type", "wind".into()),
            ("strength", 0.0.into()),
            ("kick", 3.0.into()),
            ("trigger", 1.0.into()),
        ];
        // A field on `field0`, and on `field1` one whose trigger is on from the start.
        let mut rig = in_space(&["tz\n1"]);
        rig.apply(&field(0, &[("strength", 0.0.into())]));
        rig.apply(&field(1, &held));
        assert_eq!(rig.run(30).0.cell(1, 2), "1", "the trigger was on when the field came");
        // The first field's wire goes: nothing rose, so nothing kicks.
        rig.apply(&[Op::Disconnect { to: "/r".parse().unwrap(), input: FIELDS as u32 }]);
        let (out, _) = rig.run(30);
        assert_eq!(out.cell(1, 2), "1", "it was kicked without a rise of its trigger");
        // So when the node before it fails, and when it works again.
        let mut rig = in_space(&["tz\n1"]);
        rig.apply(&field(0, &[("strength", 0.0.into())]));
        rig.apply(&field(1, &held));
        rig.run(30);
        rig.apply(&[create("/empty", "table.from_chan"), connect("/empty", "/r", FIELDS as u32)]);
        let (out, warning) = rig.run(30);
        assert!(warning.unwrap().contains("the node on `field0` failed"));
        assert_eq!(out.cell(1, 2), "1", "it was kicked when the field before it failed");
        rig.apply(&[connect("/f0", "/r", FIELDS as u32)]);
        assert_eq!(rig.run(30).0.cell(1, 2), "1", "it was kicked when the field before it came back");
        // A table whose first row goes while the second holds its trigger: a table before
        // this one does not shift it either.
        let mut rig = in_space(&["tz\n1"]);
        let table = |path: &str, text: &str, n: u32| {
            vec![
                create(path, "table.text"),
                set(&format!("{path}.text"), text),
                set(&format!("{path}.format"), "csv"),
                connect(path, "/r", FIELDS as u32 + n),
            ]
        };
        rig.apply(&table("/fa", "type,kick,trigger\nwind,0,0\nwind,0,0", 0));
        rig.apply(&table("/fb", "type,kick,trigger\nwind,3,1", 1));
        rig.run(30);
        rig.apply(&[set("/fa.text", "type,kick,trigger\nwind,0,0")]);
        assert_eq!(rig.run(30).0.cell(1, 2), "1", "it was kicked when a table before it lost a row");
    }

    #[test]
    fn a_group_cut_short_by_the_limit_is_filled_when_room_appears() {
        let rows = |count: usize, y: usize| -> String {
            let mut text = String::from("tx,ty");
            for k in 0..count {
                text.push_str(&format!("\n{},{y}", k * 3));
            }
            text
        };
        let mut rig = in_space(&[&rows(2500, 0), &rows(2500, 10)]);
        let (out, warning) = rig.run(2);
        assert_eq!(out.num_rows(), 1 + MAX_BODIES);
        assert!(warning.unwrap().contains("the last 1000"));
        // The first group shrinks: the second one's missing bodies come in, each at its row,
        // and the warning goes.
        rig.apply(&[set("/t0.text", rows(100, 0))]);
        let (out, warning) = rig.run(3);
        assert_eq!((out.num_rows(), warning), (1 + 100 + 2500, None));
        assert_eq!((out.cell(2600, 0), out.cell(2600, 1), out.cell(2600, 9)), ("7497", "10", "1"));
        // So with a driven group, and with a group whose neighbour is unwired.
        let mut rig = in_space(&[&rows(2500, 0), &rows(2500, 10)]);
        rig.apply(&[set("/b1.mode", "driven")]);
        assert!(rig.run(2).1.unwrap().contains("`bodies1`"));
        rig.apply(&[Op::Disconnect { to: "/r".parse().unwrap(), input: 0 }]);
        let (out, warning) = rig.run(3);
        assert_eq!((out.num_rows(), warning), (1 + 2500, None));
    }

    #[test]
    fn a_kick_while_time_stands_does_nothing() {
        let mut rig = in_space(&["tz\n1"]);
        rig.apply(&field(0, &[("type", "wind".into()), ("strength", 0.0.into()), ("kick", 3.0.into())]));
        rig.run(5);
        rig.apply(&[set("/r.speed", 0.0)]);
        rig.run(2);
        // Three rises of the trigger while the bodies are held.
        for _ in 0..3 {
            rig.apply(&[set("/f0.trigger", 1.0)]);
            rig.run(2);
            rig.apply(&[set("/f0.trigger", 0.0)]);
            rig.run(2);
        }
        rig.apply(&[set("/r.speed", 1.0)]);
        let (out, _) = rig.run(60);
        assert_eq!(out.cell(1, 2), "1", "the kicks were saved up and came all at once");
        // A trigger that rose while time stood and is still on does not kick later either;
        // the next rise does.
        rig.apply(&[set("/r.speed", 0.0)]);
        rig.run(2);
        rig.apply(&[set("/f0.trigger", 1.0)]);
        rig.run(2);
        rig.apply(&[set("/r.speed", 1.0)]);
        assert_eq!(rig.run(30).0.cell(1, 2), "1");
        rig.apply(&[set("/f0.trigger", 0.0)]);
        rig.run(1);
        rig.apply(&[set("/f0.trigger", 1.0)]);
        let (out, _) = rig.run(60);
        assert!((number(&out, 1, 2) - 4.0).abs() < 0.06, "{}", out.cell(1, 2));
    }

    #[test]
    fn the_outputs_are_made_only_for_who_reads_them_and_the_bodies_move_all_the_same() {
        let read = |rig: &Rig, output: usize| {
            let id = rig.net.resolve(&"/r".parse().unwrap()).unwrap();
            rig.cooker.output(Port { node: id, output: output as u32 }).unwrap().clone()
        };
        // Nobody reads: both outputs are placeholders.
        let mut rig = Rig::new(&["tz\n30"]);
        rig.shown = vec![];
        rig.cook(30);
        assert!(read(&rig, GEO_OUT).is_skipped() && read(&rig, TABLE_OUT).is_skipped());
        // A reader of the table arrives: the body has fallen meanwhile, about 1.2 m in half
        // a second.
        rig.shown = vec![TABLE_OUT];
        rig.cook(1);
        assert!(read(&rig, GEO_OUT).is_skipped());
        let z: f64 = read(&rig, TABLE_OUT).get::<Table>().unwrap().cell(1, 2).parse().unwrap();
        assert!(z < 29.0 && z > 28.4, "{z}");
        // Only the geometry is read: the table is a placeholder again.
        rig.shown = vec![GEO_OUT];
        rig.cook(2);
        assert!(read(&rig, TABLE_OUT).is_skipped() && read(&rig, GEO_OUT).get::<Geo>().is_some());
        // Time stands, and then a reader of the table arrives: it gets the table as it is.
        rig.apply(&[set("/r.speed", 0.0)]);
        rig.cook(3);
        rig.shown = vec![GEO_OUT, TABLE_OUT];
        rig.cook(1);
        let held: f64 = read(&rig, TABLE_OUT).get::<Table>().unwrap().cell(1, 2).parse().unwrap();
        assert!(held < z, "{held}");
        rig.cook(5);
        let later: f64 = read(&rig, TABLE_OUT).get::<Table>().unwrap().cell(1, 2).parse().unwrap();
        assert_eq!(held, later);
    }

    #[test]
    fn time_that_runs_back_and_a_reset_of_the_node() {
        let mut rig = Rig::new(&["tz\n30"]);
        let (out, _) = rig.run(30);
        let z = number(&out, 1, 2);
        // The clock jumps back: the bodies go on by a frame, they neither jump nor start over.
        rig.frame = 3;
        let (out, _) = rig.run(1);
        let after = number(&out, 1, 2);
        assert!(after < z && after > z - 0.2, "{z} then {after}");
        // The node's reset button puts every body back to its start.
        let id = rig.net.resolve(&"/r".parse().unwrap()).unwrap();
        assert!(matches!(rig.cooker.reset(id), penumbra_graph::ResetOutcome::Reset));
        assert_eq!(rig.run(1).0.cell(1, 2), "30");
        assert!(number(&rig.run(10).0, 1, 2) < 30.0);
    }

    #[test]
    fn inputs_that_fail_or_wait_are_named() {
        // A node in error on `obstacles`: named, and the bodies fall without it.
        let mut rig = Rig::new(&["tz\n3"]);
        rig.apply(&[create("/gt", "geo.transform"), connect("/gt", "/r", OBSTACLES as u32)]);
        let (out, warning) = rig.run(30);
        let warning = warning.unwrap();
        assert!(warning.contains("the node on `obstacles` failed"), "{warning}");
        assert!(number(&out, 1, 2) < 2.9);
        // The tables that steer a group: one in error is named at the group, which goes on.
        rig.apply(&[create("/empty", "table.from_chan"), connect("/empty", "/b0", 3)]);
        rig.run(2);
        let warning = rig.warning("/b0").unwrap();
        assert!(warning.contains("the node on `targets` failed"), "{warning}");
    }

    /// A `table.text` at `path` holding `text`, wired into input `n` of the run of joints.
    fn joints(path: &str, n: usize, text: &str) -> Vec<Op> {
        vec![
            create(path, "table.text"),
            set(&format!("{path}.text"), text),
            set(&format!("{path}.format"), "csv"),
            connect(path, "/r", (JOINTS + n) as u32),
        ]
    }

    /// The place of the body in row `row` of the solver's table.
    fn at(table: &Table, row: usize) -> [f64; 3] {
        [0, 1, 2].map(|col| number(table, row, col))
    }

    fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
        a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt()
    }

    #[test]
    fn a_joint_node_hangs_a_body_and_moves_with_its_params() {
        // A box of 1 m beside its hook, held by its middle 2 m from it.
        let mut rig = Rig::new(&["tx,tz\n2,5"]);
        rig.apply(&[
            create("/j", joint::KIND),
            set("/j.point", Value::Vec3([0.0, 0.0, 5.0])),
            set("/j.anchor_b", Value::Vec3([-2.0, 0.0, 0.0])),
            set("/j.type", "hinge"),
            connect("/j", "/r", JOINTS as u32),
        ]);
        let hook = [0.0, 0.0, 5.0];
        let (mut lowest, mut off) = (f64::MAX, 0.0f64);
        for _ in 0..180 {
            let (out, warning) = rig.run(1);
            assert_eq!(warning, None);
            let p = at(&out, 1);
            lowest = lowest.min(p[2]);
            off = off.max((distance(p, hook) - 2.0).abs());
        }
        assert!(off < 0.002, "the pendulum changes its length by {off}");
        assert!((lowest - 3.0).abs() < 0.02, "{lowest}");
        // Another hook: the body goes there from where it is, and does not start over.
        let before = at(&rig.run(1).0, 1);
        rig.apply(&[set("/j.point", Value::Vec3([0.1, 0.0, 5.0]))]);
        let (out, _) = rig.run(1);
        assert!(distance(at(&out, 1), before) < 0.3, "{:?} after {before:?}", at(&out, 1));
        let (out, _) = rig.run(60);
        assert!((distance(at(&out, 1), [0.1, 0.0, 5.0]) - 2.0).abs() < 0.01);
        // The wire gone, the body falls to the floor.
        rig.apply(&[Op::Disconnect { to: "/r".parse().unwrap(), input: JOINTS as u32 }]);
        let (out, _) = rig.run(240);
        assert!(at(&out, 1)[2] < 1.0);
    }

    #[test]
    fn a_chain_grows_with_its_group_and_comes_back_after_a_restart() {
        let text = |n: usize| {
            let rows: Vec<String> = (0..n).map(|k| format!("{},9,0.2,0.2,1", k)).collect();
            format!("tx,tz,sx,sy,sz\n{}", rows.join("\n"))
        };
        let mut rig = Rig::new(&[&text(4)]);
        rig.apply(&joints("/j", 0, "connect,pz,bz,lz\nchain,9,0.5,-0.5"));
        // The ends of two bodies that follow each other, the first end the hook.
        let gap = |out: &Table| {
            let mut end = [0.0, 0.0, 9.0];
            let mut worst = 0.0f64;
            for row in 1..out.num_rows() {
                let turn = [3, 4, 5].map(|col| number(out, row, col));
                let m = trs(at(out, row), turn, [1.0; 3]);
                let place = |z: f64| [0, 1, 2].map(|i| m[i][2] * z + m[i][3]);
                worst = worst.max(distance(end, place(0.5)));
                end = place(-0.5);
            }
            worst
        };
        let (out, warning) = rig.run(240);
        assert_eq!(warning, None);
        assert!(gap(&out) < 0.01, "{}", gap(&out));
        // More links start the group over, and they join the chain.
        rig.apply(&[set("/t0.text", text(6))]);
        let (out, _) = rig.run(1);
        assert_eq!((out.num_rows(), out.cell(6, 0)), (7, "5"), "back at the start");
        for wait in [240, 600] {
            let (out, warning) = rig.run(wait);
            assert_eq!(warning, None);
            assert!(gap(&out) < 0.01, "{}", gap(&out));
            rig.apply(&[set("/r.reset", true)]);
            rig.run(1);
            rig.apply(&[set("/r.reset", false)]);
        }
    }

    #[test]
    fn joints_that_hold_nothing_are_named_at_the_solver() {
        let mut rig = Rig::new(&["tz\n3\n5"]);
        rig.apply(&joints("/j0", 0, "body_a,body_b\n1,2\n2,2\n1,7\nx,1"));
        rig.apply(&joints("/j1", 1, "strength\n4"));
        let (_, warning) = rig.run(2);
        let warning = warning.unwrap();
        for says in [
            "`joint0`, row 4: it is left out",
            "`joint0`, row 2: it ties body 2 of `bodies0` to itself (and 1 more like it)",
            "`joint1`: the table needs a `body_b`",
        ] {
            assert!(warning.contains(says), "{says}: {warning}");
        }
        // A group the solver does not move has nothing to tie to the world.
        rig.apply(&[set("/b0.mode", "fixed"), set("/j0.text", "body_b\n1"), set("/j1.text", "")]);
        let warning = rig.run(2).1.unwrap();
        assert!(warning.contains("`joint0`, row 1: the solver moves neither"), "{warning}");
        rig.apply(&[set("/b0.mode", "dynamic")]);
        assert_eq!(rig.run(2).1, None);
        // A node that failed is named, and the bodies go on without it.
        rig.apply(&[create("/broken", "table.file"), connect("/broken", "/r", JOINTS as u32)]);
        let (out, warning) = rig.run(60);
        assert!(warning.is_some_and(|w| w.contains("`joint0`")));
        assert_eq!(out.num_rows(), 3);
    }

    #[test]
    fn a_joint_waits_for_a_body_the_full_world_left_out() {
        let full =
            format!("tx\n{}", (0..MAX_BODIES).map(|k| (3 * k).to_string()).collect::<Vec<_>>().join("\n"));
        let mut rig = Rig::new(&[&full, "ty,tz\n50,5"]);
        rig.apply(&[set("/b0.mode", "fixed")]);
        rig.apply(&joints("/j", 0, "group_b,py,pz\n1,50,5.5"));
        let (out, warning) = rig.run(3);
        assert_eq!(out.num_rows(), MAX_BODIES + 1);
        let warning = warning.unwrap();
        assert!(warning.contains("`joint0`, row 1: the solver has left out a body"), "{warning}");
        // Room appears: the body comes and hangs.
        rig.apply(&[set("/t0.text", "tx\n0")]);
        let (out, warning) = rig.run(120);
        assert_eq!((out.num_rows(), warning), (3, None));
        assert!((at(&out, 2)[2] - 5.0).abs() < 0.01, "{:?}", at(&out, 2));
        // As many joints as there is room for, and no more.
        let many = format!("body_b,group_b\n{}", ["1,1"; MAX_JOINTS].join("\n"));
        rig.apply(&[set("/j.text", many)]);
        rig.apply(&joints("/more", 1, "body_b,group_b\n1,1"));
        let warning = rig.run(2).1.unwrap();
        assert!(warning.contains("more than 4000 joints"), "{warning}");
    }

    impl Rig {
        fn id(&self, path: &str) -> penumbra_core::NodeId {
            self.net.resolve(&path.parse().unwrap()).unwrap()
        }

        /// What a state snapshot keeps of the solver, if anything.
        fn kept(&self) -> Option<Vec<u8>> {
            let id = self.id("/r");
            self.cooker.kept().into_iter().find(|(node, _)| *node == id).map(|(_, kept)| match kept {
                Kept::State(items) => match items.as_slice() {
                    [StateItem::Bytes(bytes)] => bytes.clone(),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            })
        }

        fn restore(&mut self, bytes: &[u8]) -> Result<(), String> {
            self.cooker.restore(self.id("/r"), Kept::State(vec![StateItem::Bytes(bytes.to_vec())]))
        }

        /// The same network in another process: `change` is edited while the app is closed, and
        /// the clock starts at zero. The state arrives before the first cook, as at a start.
        fn reopened(&self, change: &[Op]) -> Self {
            let cooker = Cooker::new(self.types.clone(), Arc::new(JobPool::new(1).unwrap()));
            let (types, net) = (self.types.clone(), self.net.clone());
            let mut new = Self { types, net, cooker, frame: 0, shown: self.shown.clone() };
            new.apply(change);
            let time = FrameTime { frame: 0, tick: Tick::from_seconds(0.0), rate: Rate::FPS_60 };
            new.cooker.cook(&new.net, time, &[], &[]);
            new.restore(&self.kept().expect("there is something to keep")).unwrap();
            new
        }
    }

    /// The farthest a body of `b` is from where it is in `a`, over the rows of group `group`.
    fn moved(a: &Table, b: &Table, group: &str) -> f64 {
        let rows = |t: &Table| -> Vec<[f64; 3]> {
            (1..t.num_rows()).filter(|r| t.cell(*r, 9) == group).map(|r| at(t, r)).collect()
        };
        let (a, b) = (rows(a), rows(b));
        assert!(!a.is_empty() && a.len() == b.len(), "{} and {} bodies", a.len(), b.len());
        a.into_iter().zip(b).map(|(a, b)| distance(a, b)).fold(0.0, f64::max)
    }

    /// Rows that drop 24 boxes of 0.4 m in a loose heap.
    fn heap() -> String {
        let row = |k: usize| {
            let (x, y, z) = (k % 2, k / 2 % 2, k / 4);
            let (x, y) = (0.45 * x as f64 + 0.1 * (z % 3) as f64, 0.45 * y as f64);
            format!("{x},{y},{},{},{},0.4,0.4,0.4", 0.3 + 0.5 * z as f64, k * 37 % 90, k * 53 % 90)
        };
        format!("tx,ty,tz,rx,ry,sx,sy,sz\n{}", (0..24).map(row).collect::<Vec<_>>().join("\n"))
    }

    /// A heap on `/b0`, settled, and a chain of five links on `/b1` that swings from 30 degrees
    /// aside. It never folds, so no link touches another.
    fn heap_and_chain() -> Rig {
        let (aside, down) = 30.0f64.to_radians().sin_cos();
        let place = |k: usize| (5.0 + aside * (k as f64 + 0.5), 9.0 - down * (k as f64 + 0.5));
        let row = |(x, z): (f64, f64)| format!("{x},{z},-30,0.1,0.1,1");
        let links: Vec<String> = (0..5).map(|k| row(place(k))).collect();
        let chain = format!("tx,tz,ry,sx,sy,sz\n{}", links.join("\n"));
        let mut rig = Rig::new(&[&heap(), &chain]);
        rig.apply(&joints("/j", 0, "connect,group_b,px,pz,bz,lz\nchain,1,5,9,0.5,-0.5"));
        rig.run(700);
        rig
    }

    #[test]
    fn bodies_go_on_after_a_restart_from_where_they_were() {
        let mut old = heap_and_chain();
        let (last, _) = old.run(1);
        let mut new = old.reopened(&[]);
        let (first, warning) = new.run(1);
        assert_eq!(warning, None);
        for group in ["0", "1"] {
            assert!(moved(&last, &first, group) < 1e-5, "group {group}: {}", moved(&last, &first, group));
        }
        // The heap does not stir. The chain goes on exactly as it would have: no link touched
        // another, so its places and speeds are all the solver knows of it, and a hundredth of a
        // millimetre is far above rounding. A speed, a spin or the hook lost in the snapshot,
        // or a frame of time too many, shows within the first frames. (Links that have struck
        // each other are solved in another order after a restart and part slowly: the solver's
        // own tests cover that.)
        let mut way = 0.0f64;
        for frame in 1..=60 {
            let ((a, _), (b, _)) = (old.run(1), new.run(1));
            assert!(moved(&last, &b, "0") < 1e-5, "frame {frame}: {}", moved(&last, &b, "0"));
            assert!(moved(&a, &b, "1") < 1e-5, "frame {frame}: {}", moved(&a, &b, "1"));
            way = way.max(moved(&last, &b, "1"));
        }
        assert!(way > 0.2, "the chain swings: {way} m");
        // The next restart finds them as well.
        let (last, _) = new.run(1);
        let (first, _) = new.reopened(&[]).run(1);
        assert!(moved(&last, &first, "0") < 1e-5 && moved(&last, &first, "1") < 1e-5);
    }

    #[test]
    fn a_group_changed_while_the_app_was_closed_starts_over_and_the_others_go_on() {
        let mut old = Rig::new(&["tz,vx\n3,1\n5,1", "ty,tz\n9,3"]);
        let (last, _) = old.run(20);
        let start = |t: &Table| (t.cell(1, 2) == "3", t.cell(3, 2) == "3");
        for (change, starts_over) in [
            (set("/t0.text", "tz,vx\n3,1\n5,2"), (true, false)),
            (set("/b1.shape", "sphere"), (false, true)),
            (set("/b1.mode", "driven"), (false, true)),
            // These act on the bodies as they move.
            (set("/b0.friction", 0.1), (false, false)),
            (set("/r.gravity", Value::Vec3([0.0; 3])), (false, false)),
            (set("/t0.text", "tz,vx\n3.0,1\n5,01"), (false, false)),
        ] {
            let (first, _) = old.reopened(std::slice::from_ref(&change)).run(1);
            assert_eq!(start(&first), starts_over, "{change:?}");
            for (group, over) in [("0", starts_over.0), ("1", starts_over.1)] {
                assert_eq!(moved(&last, &first, group) < 1e-5, !over, "{change:?}, group {group}");
            }
        }
        // Wired to another input, a group is still the same.
        let mut ops = vec![Op::Disconnect { to: "/r".parse().unwrap(), input: 1 }];
        ops.push(connect("/b1", "/r", 5));
        let (first, _) = old.reopened(&ops).run(1);
        assert!((first.cell(3, 9) == "5") && distance(at(&first, 3), at(&last, 3)) < 1e-5);
        // With gravity off the bodies keep the speed they had, and a heap that lay lies no more
        // than its surroundings let it.
        let mut heap = heap_and_chain();
        let (last, _) = heap.run(1);
        let mut up = heap.reopened(&[set("/r.gravity", Value::Vec3([0.0, 0.0, 9.81]))]);
        assert!(moved(&last, &up.run(60).0, "0") > 2.0, "it falls up");
        let free = Op::Disconnect { to: "/r".parse().unwrap(), input: JOINTS as u32 };
        assert!(moved(&last, &heap.reopened(&[free]).run(60).0, "1") > 2.0, "the chain falls");
    }

    #[test]
    fn bodies_wait_for_a_group_that_comes_late() {
        let mut old = Rig::new(&["tz\n30", "tx,tz\n9,30"]);
        let (last, _) = old.run(40);
        let wire = |on: bool| match on {
            true => connect("/t0", "/b0", 0),
            false => Op::Disconnect { to: "/b0".parse().unwrap(), input: 0 },
        };
        // The node on the first input fails, for longer than a changed group is waited for. The
        // other group goes on meanwhile, and a snapshot taken now loses nobody.
        let mut new = old.reopened(&[wire(false)]);
        let (out, warning) = new.run(900);
        assert!(out.num_rows() == 2 && warning.unwrap().contains("`bodies0`"));
        let mut again = new.reopened(&[]);
        for rig in [&mut new, &mut again] {
            rig.apply(&[wire(true)]);
            let (out, _) = rig.run(1);
            assert!(distance(at(&out, 1), at(&last, 1)) < 1e-5, "{:?}", at(&out, 1));
        }
        // The input shows another group at first. The right one is taken up once it comes
        // within ten seconds, and starts over like any other after that.
        for (frames, goes_on) in [(1, true), (500, true), (700, false)] {
            let mut new = old.reopened(&[set("/t0.text", "tz\n2")]);
            new.run(frames);
            assert!(new.kept().is_some());
            new.apply(&[set("/t0.text", "tz\n30")]);
            let (out, _) = new.run(1);
            assert_eq!(distance(at(&out, 1), at(&last, 1)) < 1e-5, goes_on, "after {frames} frames");
            // Once taken up, a change starts them over as ever.
            new.apply(&[set("/t0.text", "tz\n31")]);
            new.run(1);
            new.apply(&[set("/t0.text", "tz\n30")]);
            assert_eq!(new.run(1).0.cell(1, 2), "30");
        }
    }

    #[test]
    fn bodies_wait_for_a_table_that_loads() {
        let dir = penumbra_core::scratch::ScratchDir::new("rigid-late-table").unwrap();
        let file = dir.path().join("bodies.csv");
        std::fs::write(&file, "tz\n30\n33").unwrap();
        let mut old = Rig::new(&["tz\n1"]);
        old.apply(&[
            create("/file", "table.file"),
            set("/file.file", file.display().to_string()),
            connect("/file", "/b0", 0),
        ]);
        // Cooks until the solver has an output.
        let until_shown = |rig: &mut Rig| {
            let port = Port { node: rig.id("/r"), output: TABLE_OUT as u32 };
            for _ in 0..2000 {
                rig.cook(1);
                if let Some(out) = rig.cooker.output(port) {
                    return out.get::<Table>().unwrap().clone();
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            panic!("the table never came");
        };
        until_shown(&mut old);
        let (last, _) = old.run(40);
        let mut new = old.reopened(&[]);
        new.cook(1);
        assert_eq!(new.kept(), old.kept(), "kept while the table loads");
        let first = until_shown(&mut new);
        assert!(moved(&last, &first, "0") < 1e-5, "{}", moved(&last, &first, "0"));
    }

    #[test]
    fn a_state_put_back_into_a_running_world() {
        let mut rig = in_space(&["tz,vx\n1,1", "tz,vx\n5,1"]);
        let held = [
            ("type", "wind".into()),
            ("strength", 0.0.into()),
            ("kick", 3.0.into()),
            ("trigger", 1.0.into()),
        ];
        rig.apply(&field(0, &held));
        let (then, _) = rig.run(31);
        let kept = rig.kept().unwrap();
        // The second group changes meanwhile, so its saved bodies are not what it has now.
        rig.apply(&[set("/t1.text", "tz,vx\n6,1")]);
        let (before, _) = rig.run(60);
        rig.restore(&kept).unwrap();
        let (now, warning) = rig.run(1);
        assert_eq!(warning, None);
        assert!(moved(&then, &now, "0") < 1e-5, "back where it was");
        assert!(moved(&before, &now, "1") < 0.02, "the other group runs on");
        // They move as they did. The trigger that was on all the time kicks nobody, in this
        // world or in the next.
        let (later, _) = rig.run(60);
        assert!((number(&later, 1, 0) - number(&then, 1, 0) - 1.0).abs() < 0.02);
        assert_eq!((later.cell(1, 2), later.cell(2, 2)), ("1", "6"));
        let (out, _) = rig.reopened(&[]).run(30);
        assert_eq!((out.cell(1, 2), out.cell(2, 2)), ("1", "6"));
        // Held by `reset` the bodies are at their start, and what waited is gone.
        rig.restore(&kept).unwrap();
        rig.apply(&[set("/r.reset", true)]);
        assert_eq!(rig.run(1).0.cell(1, 0), "0");
        rig.apply(&[set("/r.reset", false), set("/r.speed", 0.0)]);
        assert_eq!(rig.run(5).0.cell(1, 0), "0");
        // While time stands the state is taken all the same.
        rig.restore(&kept).unwrap();
        assert!(moved(&then, &rig.run(1).0, "0") < 1e-5);
        // Switched off, nothing is kept.
        rig.apply(&[set("/r.persist", false)]);
        rig.run(1);
        assert_eq!(rig.kept(), None);
    }

    #[test]
    fn groups_wired_the_other_way_round_hang_on_where_they_hung() {
        // Two boxes hang from points 10 m apart, a group each.
        let mut old = Rig::new(&["tx,tz\n0.6,4.2", "tx,tz\n10,4"]);
        old.apply(&joints("/j", 0, "group_b,px,pz,bz\n0,0,5,1\n1,10,5,1"));
        let (last, _) = old.run(40);
        // While the app is closed the two swap their inputs, and the joints name them anew.
        let mut swap = vec![Op::Disconnect { to: "/r".parse().unwrap(), input: 0 }];
        swap.push(Op::Disconnect { to: "/r".parse().unwrap(), input: 1 });
        swap.extend([connect("/b1", "/r", 0), connect("/b0", "/r", 1)]);
        swap.push(set("/j.text", "group_b,px,pz,bz\n1,0,5,1\n0,10,5,1"));
        let mut new = old.reopened(&swap);
        let (first, warning) = new.run(1);
        assert_eq!(warning, None);
        for (row, was) in [(1, 2), (2, 1)] {
            let (now, then) = (at(&first, row), at(&last, was));
            assert!(distance(now, then) < 1e-4, "{now:?} hung at {then:?}");
        }
        for _ in 0..30 {
            let ((a, _), (b, _)) = (old.run(1), new.run(1));
            assert!(distance(at(&a, 1), at(&b, 2)) < 1e-3 && distance(at(&a, 2), at(&b, 1)) < 1e-3);
        }
    }

    #[test]
    fn groups_that_come_back_one_after_the_other_each_go_along_with_their_hold() {
        let mut old = Rig::new(&["tx,tz\n0.6,4.2", "tx,tz\n10.6,4.2"]);
        old.apply(&joints("/j", 0, "group_b,px,pz,bz\n0,0,5,1\n1,10,5,1"));
        let (last, _) = old.run(40);
        // Both points stand 3 m aside at the new start, and the second group shows another table
        // for a second. Its stand-in hangs from the second point meanwhile.
        let moved = set("/j.text", "group_b,py,pz,bz,px\n0,3,5,1,0\n1,3,5,1,10");
        let mut new = old.reopened(&[moved, set("/t1.text", "tx,ty,tz\n10,3,4")]);
        let along = |row: usize| {
            let [x, y, z] = at(&last, row);
            [x, y + 3.0, z]
        };
        let (first, _) = new.run(1);
        assert!(distance(at(&first, 1), along(1)) < 1e-3, "{:?}, not {:?}", at(&first, 1), along(1));
        assert_eq!(at(&first, 2), [10.0, 3.0, 4.0], "the stand-in is where its table puts it");
        let (before, _) = new.run(60);
        new.apply(&[set("/t1.text", "tx,tz\n10.6,4.2")]);
        let (now, _) = new.run(1);
        assert!(distance(at(&now, 2), along(2)) < 1e-3, "{:?}, not {:?}", at(&now, 2), along(2));
        assert!(distance(at(&now, 1), at(&before, 1)) < 0.2, "the first swings on meanwhile");
    }

    #[test]
    fn a_heap_that_comes_back_after_another_group_sleeps_on() {
        let mut old = Rig::new(&["tx,tz\n9,0.5", &heap()]);
        let (last, _) = old.run(700);
        let mut new = old.reopened(&[set("/t1.text", "tx,tz\n0,0.5")]);
        new.run(60);
        new.apply(&[set("/t1.text", heap())]);
        for _ in 0..60 {
            let (now, _) = new.run(1);
            assert!(moved(&last, &now, "1") < 1e-5, "{}", moved(&last, &now, "1"));
        }
    }

    #[test]
    fn a_new_joint_waits_for_the_group_that_starts_over() {
        // A table that puts the first body elsewhere, and in the same frame a joint that ties the
        // second one to it: 3 m apart, which is where the two are to be.
        let mut rig = in_space(&["tx\n6", "tx\n0"]);
        rig.run(3);
        rig.apply(&[set("/t0.text", "tx,vx\n3,1")]);
        rig.apply(&joints("/j", 0, "body_a,group_a,ax,group_b,bx\n1,0,-3,1,0"));
        let (out, warning) = rig.run(1);
        assert_eq!(warning, None);
        assert_eq!(at(&out, 1), [3.0, 0.0, 0.0]);
        // The body on its way out, 6 m off, did not draw at the second one.
        assert!(distance(at(&out, 2), [0.0; 3]) < 1e-5, "{:?}", at(&out, 2));
        // The new one does: it brings 1 m/s along, and the two share it.
        let (out, _) = rig.run(60);
        let (a, b) = (at(&out, 1)[0], at(&out, 2)[0]);
        assert!((a - b - 3.0).abs() < 0.01 && (b - 0.5).abs() < 0.05, "{a} and {b}");
    }

    #[test]
    fn rows_beyond_the_joints_there_can_be_are_named() {
        // Fewer joints than there may be: most rows name a body that does not exist.
        let mut rows = vec!["9"; MAX_JOINTS];
        rows.push("1");
        let mut rig = Rig::new(&["tz\n3"]);
        rig.apply(&joints("/j", 0, &format!("body_b\n{}", rows.join("\n"))));
        let warning = rig.run(2).1.unwrap();
        assert!(warning.contains("`joint0` has 4001 rows"), "{warning}");
        // Each a joint of its own.
        rig.apply(&[set("/j.text", format!("body_b\n{}", ["1"; MAX_JOINTS + 1].join("\n")))]);
        let warning = rig.run(1).1.unwrap();
        assert!(warning.contains("`joint0` has 4001 rows"), "{warning}");
        rig.apply(&[set("/j.text", format!("body_b\n{}", ["1"; MAX_JOINTS].join("\n")))]);
        assert_eq!(rig.run(1).1, None);
    }

    #[test]
    fn a_driven_body_that_stands_elsewhere_flings_nobody() {
        // A heap, and a driven box beside it. At the new start the box stands in
        // the middle of the heap, where its table puts it.
        let mut old = Rig::new(&[&heap(), "tx,tz\n-3,0.5"]);
        old.apply(&[set("/b1.mode", "driven")]);
        old.run(400);
        let mut new = old.reopened(&[set("/t1.text", "tx,tz\n0.3,0.5")]);
        let (mut last, _) = new.run(1);
        let mut fastest = 0.0f64;
        for _ in 0..120 {
            let (now, _) = new.run(1);
            fastest = fastest.max(moved(&last, &now, "0") * 60.0);
            last = now;
        }
        println!("{fastest} m/s");
        assert!(fastest < 5.0, "{fastest} m/s");
        // A chain on a driven body: the body starts 2 m aside, and the chain with it.
        let links = "tx,tz,sx,sy\n0,8.5,0.1,0.1\n0,7.5,0.1,0.1\n0,6.5,0.1,0.1";
        let mut old = Rig::new(&[links, "tz,sx,sy,sz\n9,0.1,0.1,0.1"]);
        old.apply(&[set("/b1.mode", "driven")]);
        old.apply(&joints("/j", 0, "connect,a,group_a,az,bz,lz\nchain,body,1,0,0.5,-0.5"));
        let (then, _) = old.run(60);
        let mut new = old.reopened(&[set("/t1.text", "tx,tz,sx,sy,sz\n2,9,0.1,0.1,0.1")]);
        for _ in 0..60 {
            let (now, warning) = new.run(1);
            assert_eq!(warning, None);
            for row in 1..=3 {
                let [x, y, z] = at(&then, row);
                assert!(distance(at(&now, row), [x + 2.0, y, z]) < 0.01, "{:?}", at(&now, row));
            }
        }
    }

    #[test]
    fn hostile_bytes_are_refused_and_the_bodies_go_on() {
        let mut rig = heap_and_chain();
        rig.run(1);
        let good = rig.kept().unwrap();
        assert!(Saved::decode(&good).is_ok());
        for n in 0..good.len() {
            assert!(Saved::decode(&good[..n]).is_err(), "cut to {n} bytes");
        }
        let mut long = good.clone();
        long.push(0);
        assert!(Saved::decode(&long).is_err());
        // Another version, huge counts, numbers that are none.
        let with = |from: usize, bytes: &[u8]| {
            let mut b = good.clone();
            b[from..from + bytes.len()].copy_from_slice(bytes);
            b
        };
        let first_body = 24 + 16 + 4;
        for (bad, says) in [
            (with(4, &2u32.to_le_bytes()), "version 2"),
            (with(16, &u32::MAX.to_le_bytes()), "at most"),
            (with(20, &u32::MAX.to_le_bytes()), "at most"),
            (with(20, &4000u32.to_le_bytes()), "cut short"),
            (with(24 + 12, &u32::MAX.to_le_bytes()), "at most"),
            (with(24 + 8, &9999u16.to_le_bytes()), "one too many"),
            (with(first_body, &f32::NAN.to_le_bytes()), "nowhere"),
            (with(first_body + 12, &[0; 16]), "nowhere"),
            // A body the flags no longer own up to, and flags that mean nothing.
            (with(first_body - 4, &0u32.to_le_bytes()), "flags"),
            (with(first_body - 4, &1u32.to_le_bytes()), "flags"),
            (with(first_body - 4, &6u32.to_le_bytes()), "flags"),
        ] {
            let why = Saved::decode(&bad).unwrap_err();
            assert!(why.contains(says), "{why}, not {says}");
            // Into the running world: an error, and the bodies stay where they are.
            let (before, _) = rig.run(1);
            assert!(rig.restore(&bad).unwrap_err().contains(says));
            assert!(moved(&before, &rig.run(1).0, "0") < 1e-5);
        }
        // Before the first cook: a warning, and the bodies start.
        let mut new = rig.reopened(&[]);
        new.restore(b"lots").unwrap();
        let (out, warning) = new.run(1);
        assert!(warning.unwrap().contains("not taken") && out.cell(1, 2) == "0.3");
        // Every byte turned over, one at a time: whatever still reads, no body panics the solver
        // or leaves it without numbers.
        let small = {
            let mut rig = Rig::new(&["tz\n3", "tx,tz\n4,3"]);
            rig.apply(&joints("/j", 0, "px,pz\n0,4"));
            rig.run(10);
            rig
        };
        let good = small.kept().unwrap();
        for k in 0..good.len() {
            let mut bad = good.clone();
            bad[k] ^= 0xff;
            let mut new = small.reopened(&[]);
            new.restore(&bad).unwrap();
            let (out, _) = new.run(5);
            assert_eq!(out.num_rows(), 3, "byte {k}");
            assert!((1..3).all(|row| at(&out, row).iter().all(|v| v.is_finite())));
        }
    }

    #[test]
    fn bodies_the_full_world_left_out_start_at_their_rows() {
        let rows = |count: usize, y: usize| {
            let rows: Vec<String> = (0..count).map(|k| format!("{},{y}", k * 3)).collect();
            format!("tx,ty\n{}", rows.join("\n"))
        };
        let mut old = in_space(&[&rows(2500, 0), &rows(2500, 10)]);
        old.apply(&[set("/t1.text", rows(2500, 10).replace("tx,ty", "tx,ty,vz"))]);
        old.apply(&field(0, &[("type", "wind".into()), ("strength", 1.0.into())]));
        let (last, _) = old.run(30);
        let mut new = old.reopened(&[]);
        let (first, warning) = new.run(1);
        assert!(warning.unwrap().contains("the last 1000"));
        assert!(moved(&last, &first, "1") < 1e-5 && number(&first, 1, 2) > 0.05);
        // The first group was cut down meanwhile: there is room for the rest of the second.
        let (first, warning) = old.reopened(&[set("/t0.text", rows(10, 0))]).run(1);
        assert_eq!((first.num_rows(), warning), (1 + 10 + 2500, None));
        assert!(number(&first, 11, 2) > 0.05, "this one goes on");
        assert_eq!(first.cell(2510, 2), "0", "this one starts");
    }

    #[test]
    #[ignore = "prints how long a snapshot of a full world takes"]
    fn what_a_snapshot_costs() {
        let row = |k: usize| format!("{},{},{}", k % 40 * 2, k / 40 % 10 * 2, k / 400 * 2 + 1);
        let rows: Vec<String> = (0..MAX_BODIES).map(row).collect();
        let mut rig = Rig::new(&[&format!("tx,ty,tz\n{}", rows.join("\n"))]);
        let chain = "connect,a,bz,lz\nchain,none,0.5,-0.5";
        for tied in [false, true] {
            if tied {
                rig.apply(&joints("/j", 0, chain));
            }
            rig.run(5);
            let mut times: Vec<f64> = (0..21)
                .map(|_| {
                    let started = std::time::Instant::now();
                    assert!(rig.kept().is_some());
                    started.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            times.sort_by(f64::total_cmp);
            let bytes = rig.kept().unwrap();
            let mut new = rig.reopened(&[]);
            let started = std::time::Instant::now();
            new.cook(1);
            println!(
                "tied {tied}: {} bytes, median {:.3} ms, most {:.3} ms, first cook {:.1} ms",
                bytes.len(),
                times[10],
                times[20],
                started.elapsed().as_secs_f64() * 1e3
            );
        }
    }
}
