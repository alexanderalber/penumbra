//! `physics.joint`: what ties bodies together, as a table, for the `joint` inputs of
//! `physics.rigid_bodies`. Those inputs read any table by its column names ([`COLUMNS`]), so a
//! table made by hand works as well and may hold many joints, one per row. A row may stand for
//! many joints: a chain ties every body of a group to the next. The solver lays such a row out
//! ([`expand`]), since it knows how many bodies a group has.

use penumbra_core::{Error, ParamSpec, Table, Unit, Value};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, MAX_RUN, NodeDesc, NodeTypes, Operator,
};
use penumbra_physics::{Anchor, Hold, Joint, JointKind, MAX_ANCHOR, MAX_BODIES, MAX_JOINTS};

pub const KIND: &str = "physics.joint";

/// Choices of `type`, in the order a table may number them from 0.
pub const TYPES: [&str; 4] = ["ball", "hinge", "fixed", "rope"];

/// Choices of `connect`, in the order a table may number them from 0.
pub const CONNECTS: [&str; 3] = ["pair", "chain", "rows"];

/// Choices of `a`, in the order a table may number them from 0.
pub const ENDS: [&str; 3] = ["world", "body", "none"];

/// The column names of a table of joints, as `physics.joint` writes them.
pub const COLUMNS: [&str; 30] = [
    "type",
    "connect",
    "a",
    "group_a",
    "body_a",
    "group_b",
    "body_b",
    "count",
    "px",
    "py",
    "pz",
    "ax",
    "ay",
    "az",
    "bx",
    "by",
    "bz",
    "lx",
    "ly",
    "lz",
    "dx",
    "dy",
    "dz",
    "rx",
    "ry",
    "rz",
    "angle_min",
    "angle_max",
    "length",
    "collide",
];

/// Largest place and largest length in metres.
const MAX_PLACE: f64 = 1e6;

/// `collide` counts as on above this.
const ON: f64 = 0.5;

/// Which bodies a row ties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connect {
    /// One body to one.
    Pair,
    /// Every body of group b to the next, the first to a.
    Chain,
    /// The bodies of group a to those of group b, row by row.
    Rows,
}

/// What end a of a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    World,
    Body,
    /// Nothing: a chain that lies free.
    None,
}

/// One row of a table of joints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub kind: JointKind,
    pub connect: Connect,
    pub a: End,
    /// A group is named by the number of its `bodies` input, a body by its row under the
    /// header, counted from 1.
    pub group_a: i64,
    pub body_a: i64,
    pub group_b: i64,
    pub body_b: i64,
    /// How many bodies of group b a chain or rows tie; 0 or less: all there are.
    pub count: i64,
    pub point: [f32; 3],
    pub anchor_a: [f32; 3],
    pub anchor_b: [f32; 3],
    /// Where a body of a chain holds the next.
    pub link: [f32; 3],
    pub axis: [f32; 3],
    pub turn: [f32; 3],
    pub angles: [f32; 2],
    pub length: f32,
    pub collide: bool,
}

/// `physics.joint`'s defaults, and what stands in for a column a table does not have. The
/// anchors are the bottom and the top of the box of 1 m that a group without a model has.
const DEFAULT: Row = Row {
    kind: JointKind::Ball,
    connect: Connect::Pair,
    a: End::World,
    group_a: 0,
    body_a: 1,
    group_b: 0,
    body_b: 1,
    count: 0,
    point: [0.0, 0.0, 3.0],
    anchor_a: [0.0, 0.0, -0.5],
    anchor_b: [0.0, 0.0, 0.5],
    link: [0.0, 0.0, -0.5],
    axis: [0.0, 1.0, 0.0],
    turn: [0.0; 3],
    angles: [-180.0, 180.0],
    length: 1.0,
    collide: false,
};

fn desc() -> NodeDesc {
    let d = DEFAULT;
    let last_group = MAX_RUN as f64 - 1.0;
    let last_body = MAX_BODIES as f64;
    let reach = f64::from(MAX_ANCHOR);
    NodeDesc::new(
        KIND,
        "Ties bodies of a physics.rigid_bodies together, or hangs them from a point: a ball joint, a hinge, a rigid connection or a rope, for a pendulum, a whole chain or a puppet",
    )
    .param(
        ParamSpec::choice("type", &TYPES)
            .doc("What the joint leaves free")
            .choice_doc("ball", "the two anchors stay together, the bodies turn every way about them")
            .choice_doc("hinge", "the anchors stay together, the bodies turn about `axis` only, between `angle_min` and `angle_max`")
            .choice_doc("fixed", "the bodies hold each other rigidly, as if they were one piece")
            .choice_doc("rope", "the anchors are at most `length` apart, and may come nearer"),
    )
    .param(
        ParamSpec::choice("connect", &CONNECTS)
            .doc("Which bodies it ties")
            .choice_doc("pair", "`body_b` to what `a` says: one joint")
            .choice_doc("chain", "`body_b` to what `a` says, then each body of `group_b` to the next row: a whole chain from one node")
            .choice_doc("rows", "`body_b` to `body_a`, the row after it to the row after that, and so on: a joint per row"),
    )
    .param(
        ParamSpec::choice("a", &ENDS)
            .doc("What `body_b` hangs on")
            .choice_doc("world", "a place in the room: `point`")
            .choice_doc("body", "the body `body_a` of `group_a`. It may be driven or fixed: the others then hang on a body that your table moves")
            .choice_doc("none", "nothing, for a chain that lies free"),
    )
    .param(
        ParamSpec::int("group_a", d.group_a)
            .clamp(0.0, last_group)
            .range(0.0, 8.0)
            .applies_when("a", &["body"])
            .doc("The group of body a: the number of its `bodies` input on the solver, 0 for `bodies0`"),
    )
    .param(
        ParamSpec::int("body_a", d.body_a)
            .clamp(1.0, last_body)
            .range(1.0, 20.0)
            .applies_when("a", &["body"])
            .doc("Which body of `group_a`: its row in the group's table, 1 for the first row under the column names"),
    )
    .param(
        ParamSpec::int("group_b", d.group_b)
            .clamp(0.0, last_group)
            .range(0.0, 8.0)
            .doc("The group of body b: the number of its `bodies` input on the solver, 0 for `bodies0`. For a chain the group its links are in"),
    )
    .param(
        ParamSpec::int("body_b", d.body_b)
            .clamp(1.0, last_body)
            .range(1.0, 20.0)
            .doc("Which body of `group_b`: its row in the group's table, 1 for the first row under the column names. For a chain its first link"),
    )
    .param(
        ParamSpec::int("count", d.count)
            .clamp(0.0, last_body)
            .range(0.0, 100.0)
            .special(0.0, "all")
            .applies_when("connect", &["chain", "rows"])
            .doc("How many bodies of `group_b` the joint ties, from `body_b` on. 0: all that follow"),
    )
    .param(
        ParamSpec::vec3("point", d.point.map(f64::from))
            .clamp(-MAX_PLACE, MAX_PLACE)
            .range(-10.0, 10.0)
            .unit(Unit::Metres)
            .applies_when("a", &["world"])
            .doc("The place in the room that the body hangs from"),
    )
    .param(
        ParamSpec::vec3("anchor_a", d.anchor_a.map(f64::from))
            .clamp(-reach, reach)
            .range(-1.0, 1.0)
            .unit(Unit::Metres)
            .applies_when("a", &["body"])
            .doc("Where the joint holds body a, from the origin of its model. It turns with the body and grows with its size (sx sy sz). 0 0 -0.5 is the bottom of a box of 1 m"),
    )
    .param(
        ParamSpec::vec3("anchor_b", d.anchor_b.map(f64::from))
            .clamp(-reach, reach)
            .range(-1.0, 1.0)
            .unit(Unit::Metres)
            .doc("Where the joint holds body b, from the origin of its model. It turns with the body and grows with its size (sx sy sz). 0 0 0.5 is the top of a box of 1 m. Every link of a chain hangs by this place"),
    )
    .param(
        ParamSpec::vec3("link", d.link.map(f64::from))
            .clamp(-reach, reach)
            .range(-1.0, 1.0)
            .unit(Unit::Metres)
            .applies_when("connect", &["chain"])
            .doc("Where a link of a chain holds the next one, from the origin of its model: the end opposite `anchor_b`"),
    )
    .param(
        ParamSpec::vec3("axis", d.axis.map(f64::from))
            .clamp(-1e3, 1e3)
            .range(-1.0, 1.0)
            .applies_when("type", &["hinge"])
            .doc("The line the hinge turns about, in the space of body a, or of the room when `a` is world. Only the direction counts. With a `plane` on the solver every hinge turns about the plane's normal"),
    )
    .param(
        ParamSpec::vec3("turn", d.turn.map(f64::from))
            .clamp(-3600.0, 3600.0)
            .range(-180.0, 180.0)
            .unit(Unit::Degrees)
            .applies_when("type", &["hinge", "fixed"])
            .doc("How body b is turned against body a (or the room) where a hinge is at 0 degrees, and where a fixed joint holds it: degrees about x, then y, then z"),
    )
    .param(
        ParamSpec::float("angle_min", f64::from(d.angles[0]))
            .clamp(-360.0, 360.0)
            .range(-180.0, 180.0)
            .unit(Unit::Degrees)
            .applies_when("type", &["hinge"])
            .doc("How far the hinge turns backwards. When it is a full turn or more from here to `angle_max`, the hinge turns all the way round"),
    )
    .param(
        ParamSpec::float("angle_max", f64::from(d.angles[1]))
            .clamp(-360.0, 360.0)
            .range(-180.0, 180.0)
            .unit(Unit::Degrees)
            .applies_when("type", &["hinge"])
            .doc("How far the hinge turns forwards: counterclockwise seen from where `axis` points to. An elbow has 0 and 140"),
    )
    .param(
        ParamSpec::float("length", f64::from(d.length))
            .clamp(0.001, MAX_PLACE)
            .range(0.0, 10.0)
            .unit(Unit::Metres)
            .applies_when("type", &["rope"])
            .doc("How far the anchors of a rope may be apart"),
    )
    .param(
        ParamSpec::bool("collide", d.collide)
            .doc("On, the two bodies of a joint collide with each other too. Off, they may overlap: links meet end to end and an arm sits in its shoulder. They collide with all other bodies either way"),
    )
    .output("out", DataKind::Table)
    .describe_output(
        "out",
        "One row under a row of column names, for a `joint` input of physics.rigid_bodies: type, connect, a, group_a, body_a, group_b, body_b, count, then px py pz (`point`), ax ay az and bx by bz (the anchors), lx ly lz (`link`), dx dy dz (`axis`), rx ry rz (`turn`), angle_min, angle_max, length, collide",
    )
}

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(desc(), || Box::new(JointNode) as Box<dyn Operator>))
}

fn kind_of(name: &str) -> Option<JointKind> {
    match name {
        "ball" | "0" => Some(JointKind::Ball),
        "hinge" | "1" => Some(JointKind::Hinge),
        "fixed" | "2" => Some(JointKind::Fixed),
        "rope" | "3" => Some(JointKind::Rope),
        _ => None,
    }
}

fn connect_of(name: &str) -> Option<Connect> {
    match name {
        "pair" | "0" => Some(Connect::Pair),
        "chain" | "1" => Some(Connect::Chain),
        "rows" | "2" => Some(Connect::Rows),
        _ => None,
    }
}

fn end_of(name: &str) -> Option<End> {
    match name {
        "world" | "0" => Some(End::World),
        "body" | "1" => Some(End::Body),
        "none" | "2" => Some(End::None),
        _ => None,
    }
}

/// `row` as a table: the column names and one row. Numbers are written so they read back exactly.
fn table_of(row: &Row) -> Result<Table, Error> {
    let kind = match row.kind {
        JointKind::Ball => "ball",
        JointKind::Hinge => "hinge",
        JointKind::Fixed => "fixed",
        JointKind::Rope => "rope",
    };
    let connect = match row.connect {
        Connect::Pair => "pair",
        Connect::Chain => "chain",
        Connect::Rows => "rows",
    };
    let a = match row.a {
        End::World => "world",
        End::Body => "body",
        End::None => "none",
    };
    let mut cells: Vec<String> = [kind, connect, a].map(str::to_string).to_vec();
    let bodies = [row.group_a, row.body_a, row.group_b, row.body_b, row.count];
    cells.extend(bodies.iter().map(ToString::to_string));
    let vectors = [row.point, row.anchor_a, row.anchor_b, row.link, row.axis, row.turn];
    cells.extend(vectors.iter().flatten().chain(&row.angles).map(ToString::to_string));
    cells.push(row.length.to_string());
    cells.push(if row.collide { "1" } else { "0" }.to_string());
    Table::new(vec![COLUMNS.iter().map(ToString::to_string).collect(), cells])
}

struct JointNode;

impl Operator for JointNode {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let vec3 = |name: &str| match cx.param(name) {
            Some(Value::Vec3(v)) => v.map(|x| x as f32),
            _ => [0.0; 3],
        };
        let row = Row {
            kind: kind_of(cx.text("type")?).unwrap_or(DEFAULT.kind),
            connect: connect_of(cx.text("connect")?).unwrap_or(DEFAULT.connect),
            a: end_of(cx.text("a")?).unwrap_or(DEFAULT.a),
            group_a: cx.int("group_a")?,
            body_a: cx.int("body_a")?,
            group_b: cx.int("group_b")?,
            body_b: cx.int("body_b")?,
            count: cx.int("count")?,
            point: vec3("point"),
            anchor_a: vec3("anchor_a"),
            anchor_b: vec3("anchor_b"),
            link: vec3("link"),
            axis: vec3("axis"),
            turn: vec3("turn"),
            angles: [cx.float("angle_min")? as f32, cx.float("angle_max")? as f32],
            length: cx.float("length")? as f32,
            collide: cx.bool("collide")?,
        };
        let table = table_of(&row).map_err(|e| CookError::failed(e.to_string()))?;
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Table, table)]))
    }
}

/// What a table of joints holds: the joints, each with the number of its row, and the numbers
/// of the rows that were left out.
type Read = (Vec<(usize, Row)>, Vec<usize>);

/// The joints of a table whose first row names the columns ([`COLUMNS`]), each with the number
/// of its row (1 for the first under the header), and the numbers of the rows that were left
/// out: those with a cell that is no finite number, or with a word nobody knows. At most
/// [`MAX_JOINTS`] rows are read. Numbers beyond the params' bounds are brought within them,
/// but for the numbers of bodies and groups, which then name nothing. A column that is missing
/// takes `physics.joint`'s default, and so does an empty cell; without a column `a` a table
/// with `group_a` or `body_a` ties bodies. `Err` for a table with rows but without any column
/// that says what to tie: it is some other table, wired here by mistake.
pub fn from_table(table: &Table) -> Result<Read, String> {
    let Some((header, rows)) = table.rows().split_first() else { return Ok((Vec::new(), Vec::new())) };
    if rows.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let col = |name: &str| header.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    if ["connect", "group_b", "body_b"].iter().all(|name| col(name).is_none()) {
        return Err("the table needs a `body_b`, a `group_b` or a `connect` column in its first row".into());
    }
    // Looked up once: a table may have thousands of rows.
    let index = COLUMNS.map(col);
    let named =
        |name: &str| COLUMNS.iter().position(|c| *c == name).and_then(|k| index.get(k).copied().flatten());
    let d = Row {
        a: if named("group_a").or(named("body_a")).is_some() { End::Body } else { DEFAULT.a },
        ..DEFAULT
    };
    let mut out = Vec::new();
    let mut left_out = Vec::new();
    for (k, row) in rows.iter().enumerate().take(MAX_JOINTS) {
        let cell = |name: &str| {
            named(name).and_then(|c| row.get(c)).map(|cell| cell.trim()).filter(|cell| !cell.is_empty())
        };
        let number = |name: &str, or: f64| match cell(name) {
            None => Some(or),
            Some(cell) => cell.parse::<f64>().ok().filter(|v| v.is_finite()),
        };
        let within =
            |name: &str, or: f32, most: f64| number(name, f64::from(or)).map(|v| v.clamp(-most, most) as f32);
        let vec3 = |names: [&str; 3], or: [f32; 3], most: f64| {
            // A place given in part is 0 in the rest.
            let or = if names.iter().any(|n| named(n).is_some()) { [0.0; 3] } else { or };
            let [x, y, z] = names;
            Some([within(x, or[0], most)?, within(y, or[1], most)?, within(z, or[2], most)?])
        };
        // `as`: saturates, and a number no body has names none.
        let whole = |name: &str, or: i64| number(name, or as f64).map(|v| v.round() as i64);
        // A choice written as a word, or as its number the way a channel carries it.
        let word = |name: &str| {
            let cell = cell(name)?.to_ascii_lowercase();
            Some(cell.parse::<f64>().map_or(cell.clone(), |n| format!("{n}")))
        };
        let reach = f64::from(MAX_ANCHOR);
        let read = || -> Option<Row> {
            Some(Row {
                kind: word("type").map_or(Some(d.kind), |w| kind_of(&w))?,
                connect: word("connect").map_or(Some(d.connect), |w| connect_of(&w))?,
                a: word("a").map_or(Some(d.a), |w| end_of(&w))?,
                group_a: whole("group_a", d.group_a)?,
                body_a: whole("body_a", d.body_a)?,
                group_b: whole("group_b", d.group_b)?,
                body_b: whole("body_b", d.body_b)?,
                count: whole("count", d.count)?,
                point: vec3(["px", "py", "pz"], d.point, MAX_PLACE)?,
                anchor_a: vec3(["ax", "ay", "az"], d.anchor_a, reach)?,
                anchor_b: vec3(["bx", "by", "bz"], d.anchor_b, reach)?,
                link: vec3(["lx", "ly", "lz"], d.link, reach)?,
                axis: vec3(["dx", "dy", "dz"], d.axis, 1e3)?,
                turn: vec3(["rx", "ry", "rz"], d.turn, 3600.0)?,
                angles: [within("angle_min", d.angles[0], 360.0)?, within("angle_max", d.angles[1], 360.0)?],
                length: within("length", d.length, MAX_PLACE)?,
                collide: number("collide", 0.0)? > ON,
            })
        };
        match read() {
            Some(row) => out.push((k + 1, row)),
            None => left_out.push(k + 1),
        }
    }
    Ok((out, left_out))
}

/// The joints `row` stands for, `room` of them at most. `rows` says how many bodies the group
/// on a `bodies` input has, none for an input without a group. `Err` says why there is none.
pub fn expand(row: &Row, rows: impl Fn(usize) -> Option<usize>, room: usize) -> Result<Vec<Joint>, String> {
    // A body as the solver counts it, from 0, and how many its group has from there on.
    let body = |group: i64, body: i64| -> Result<(usize, usize, usize), String> {
        let found = usize::try_from(group).ok().and_then(|g| rows(g).map(|n| (g, n)));
        let Some((g, n)) = found else { return Err(format!("there is no group on `bodies{group}`")) };
        match usize::try_from(body.saturating_sub(1)) {
            Ok(k) if k < n => Ok((g, k, n - k)),
            _ => Err(format!("`bodies{group}` has no body {body}, its bodies are 1 to {n}")),
        }
    };
    let joint = |a: Hold, b: Anchor| Joint {
        kind: row.kind,
        axis: row.axis,
        turn: row.turn,
        limits: Some(row.angles),
        length: row.length,
        collide: row.collide,
        ..Joint::new(a, b)
    };
    let (group_b, first_b, have_b) = body(row.group_b, row.body_b)?;
    let end_b = |k: usize| Anchor { group: group_b, body: first_b + k, at: row.anchor_b };
    // What the first body hangs on, and how many bodies that group has from there on.
    let first = match (row.a, row.connect) {
        (End::World, _) => Some((Hold::World(row.point), usize::MAX)),
        (End::Body, _) => {
            let (group, body, have) = body(row.group_a, row.body_a)?;
            Some((Hold::Body(Anchor { group, body, at: row.anchor_a }), have))
        }
        (End::None, Connect::Chain) => None,
        (End::None, _) => return Err("`a` is none, which only a chain may have".into()),
    };
    let wanted = usize::try_from(row.count).ok().filter(|n| *n > 0).unwrap_or(usize::MAX);
    let ties = match row.connect {
        Connect::Pair => 1,
        Connect::Chain | Connect::Rows => wanted.min(have_b),
    };
    if let Some((Hold::Body(a), _)) = first
        && a.group == group_b
    {
        let own = format!("body {} of `bodies{group_b}`", row.body_a);
        if a.body == first_b {
            return Err(format!("it ties {own} to itself"));
        }
        if row.connect == Connect::Chain && (first_b..first_b + ties).contains(&a.body) {
            return Err(format!("the chain hangs on a link of its own, {own}"));
        }
    }
    let mut out: Vec<Joint> = Vec::new();
    match (row.connect, first) {
        (Connect::Rows, Some((a, have_a))) => {
            let along = |k: usize| match a {
                Hold::World(point) => Hold::World(point),
                Hold::Body(a) => Hold::Body(Anchor { body: a.body + k, ..a }),
            };
            out.extend((0..ties.min(have_a).min(room)).map(|k| joint(along(k), end_b(k))));
        }
        (_, first) => {
            out.extend(first.map(|(a, _)| joint(a, end_b(0))));
            let next = |k: usize| joint(Hold::Body(Anchor { at: row.link, ..end_b(k - 1) }), end_b(k));
            out.extend((1..ties).take(room).map(next));
            out.truncate(room);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` as a table: cells split at commas.
    fn table(text: &str) -> Table {
        Table::new(text.lines().map(|l| l.split(',').map(str::to_string).collect()).collect()).unwrap()
    }

    /// The joints of the first row of `text` with groups of 5 and 3 bodies.
    fn laid_out(text: &str) -> Result<Vec<Joint>, String> {
        let (rows, left_out) = from_table(&table(text)).unwrap();
        assert!(left_out.is_empty());
        expand(&rows[0].1, |g| [5, 3].get(g).copied(), MAX_JOINTS)
    }

    /// A group and a body, both from 0.
    type Who = (usize, usize);

    /// Who is tied to whom; none for the world.
    fn pairs(joints: &[Joint]) -> Vec<(Option<Who>, Who)> {
        let a = |j: &Joint| match j.a {
            Hold::World(_) => None,
            Hold::Body(a) => Some((a.group, a.body)),
        };
        joints.iter().map(|j| (a(j), (j.b.group, j.b.body))).collect()
    }

    #[test]
    fn the_node_table_reads_back_as_its_joint() {
        let other = Row {
            kind: JointKind::Hinge,
            connect: Connect::Chain,
            a: End::None,
            group_a: 3,
            body_a: 12,
            group_b: 63,
            body_b: 4000,
            count: 7,
            point: [1.5, -0.1, 0.123_456_79],
            anchor_a: [1.0, 2.0, 3.0],
            anchor_b: [4.0, 5.0, 6.0],
            link: [7.0, 8.0, 9.0],
            axis: [0.0, 1.0, -1e-7],
            turn: [10.0, 20.0, 30.0],
            angles: [-30.0, 45.0],
            length: 2.5,
            collide: true,
        };
        for row in [DEFAULT, other] {
            let t = table_of(&row).unwrap();
            assert_eq!((t.num_rows(), t.rows()[0].len()), (2, COLUMNS.len()));
            assert_eq!(from_table(&t).unwrap(), (vec![(1, row)], vec![]));
        }
    }

    #[test]
    fn a_table_made_by_hand_needs_few_columns() {
        let (rows, left_out) =
            from_table(&table("Type,body_a, body_b ,az\n,1,2,-0.2\nHINGE,2,3,\n3,3,4,1e9")).unwrap();
        assert!(left_out.is_empty());
        let want = Row { a: End::Body, body_b: 2, anchor_a: [0.0, 0.0, -0.2], ..DEFAULT };
        assert_eq!(rows[0], (1, want));
        assert_eq!((rows[1].1.kind, rows[1].1.anchor_a, rows[1].1.body_a), (JointKind::Hinge, [0.0; 3], 2));
        assert_eq!((rows[2].1.kind, rows[2].1.anchor_a[2]), (JointKind::Rope, MAX_ANCHOR));
        // Without a body a the body hangs from a point.
        let (rows, _) = from_table(&table("body_b,pz\n2,5")).unwrap();
        assert_eq!((rows[0].1.a, rows[0].1.point), (End::World, [0.0, 0.0, 5.0]));
        // Tables of something else.
        assert!(from_table(&table("tx,ty,tz\n1,2,3")).is_err());
        assert!(from_table(&table("type,strength\nwind,2")).is_err());
        assert_eq!(from_table(&table("")).unwrap(), (vec![], vec![]));
        assert_eq!(from_table(&table("a,b")).unwrap(), (vec![], vec![]));
    }

    #[test]
    fn bad_rows_are_left_out_by_number() {
        let text = "type,body_b,bx,collide\nball,1,0,0\nglue,1,0,0\nball,first,0,0\nball,1,nan,0\nball,1,inf,0\nball,1e300,-1e300,1";
        let (rows, left_out) = from_table(&table(text)).unwrap();
        assert_eq!(left_out, [2, 3, 4, 5]);
        assert_eq!(rows.iter().map(|(k, _)| *k).collect::<Vec<_>>(), [1, 6]);
        let last = rows[1].1;
        assert_eq!((last.body_b, last.anchor_b[0], last.collide), (i64::MAX, -MAX_ANCHOR, true));
        assert!(expand(&last, |_| Some(5), 10).is_err(), "no such body");
    }

    #[test]
    fn a_row_ties_a_pair_a_chain_or_two_groups_row_by_row() {
        assert_eq!(pairs(&laid_out("body_b\n2").unwrap()), [(None, (0, 1))]);
        let pair = laid_out("group_a,body_a,group_b,body_b\n0,5,1,3").unwrap();
        assert_eq!(pairs(&pair), [(Some((0, 4)), (1, 2))]);
        let chain = laid_out("connect,group_b,bz,lz\nchain,1,0.2,-0.3").unwrap();
        assert_eq!(pairs(&chain), [(None, (1, 0)), (Some((1, 0)), (1, 1)), (Some((1, 1)), (1, 2))]);
        assert_eq!(chain[0].a, Hold::World([0.0, 0.0, 3.0]));
        let upper = Anchor { group: 1, body: 0, at: [0.0, 0.0, -0.3] };
        assert_eq!((chain[1].a, chain[1].b.at), (Hold::Body(upper), [0.0, 0.0, 0.2]));
        // Part of a group, free or hung on a body of it.
        let free = laid_out("connect,a,body_b,count\nchain,none,2,3").unwrap();
        assert_eq!(pairs(&free), [(Some((0, 1)), (0, 2)), (Some((0, 2)), (0, 3))]);
        let hung = laid_out("connect,body_a,body_b\nchain,1,4").unwrap();
        assert_eq!(pairs(&hung), [(Some((0, 0)), (0, 3)), (Some((0, 3)), (0, 4))]);
        // Row by row as far as both groups go.
        let rows = laid_out("connect,group_a,body_a,group_b\nrows,0,4,1").unwrap();
        assert_eq!(pairs(&rows), [(Some((0, 3)), (1, 0)), (Some((0, 4)), (1, 1))]);
        // A chain ends where there is no more room.
        let (rows, _) = from_table(&table("connect\nchain")).unwrap();
        assert_eq!(expand(&rows[0].1, |_| Some(4000), 10).unwrap().len(), 10);
    }

    #[test]
    fn a_row_that_names_nobody_says_so() {
        for (text, says) in [
            ("group_b\n2", "no group on `bodies2`"),
            ("group_b\n-1", "no group on `bodies-1`"),
            ("body_b\n6", "`bodies0` has no body 6, its bodies are 1 to 5"),
            ("body_b\n0", "no body 0"),
            ("body_b\n-1e300", "no body"),
            ("body_a,body_b\n9,1", "no body 9"),
            ("body_a,body_b\n2,2", "body 2 of `bodies0` to itself"),
            ("connect,body_a,body_b\nrows,2,2", "to itself"),
            ("connect,body_a,body_b\nchain,3,1", "a link of its own"),
            ("a,body_b\nnone,1", "only a chain"),
        ] {
            let error = laid_out(text).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
    }
}
