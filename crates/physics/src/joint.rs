//! Joints: what ties two bodies together, or a body to a point of the world. The caller hands
//! over the whole list ([`World::set_joints`]); the world makes a joint as soon as both its
//! bodies exist, and makes it again when they come back. A joint is worked out from its
//! description and from where its bodies are, and remembers nothing besides.

use std::collections::HashSet;

use super::*;

/// Most joints a world holds.
pub const MAX_JOINTS: usize = 4000;

/// The farthest an anchor lies from the origin of its body's model, along an axis, in the
/// model's metres. Farther counts as this.
pub const MAX_ANCHOR: f32 = 1e3;

/// The shortest rope, in metres.
pub const MIN_ROPE: f32 = 1e-3;

/// How fast a joint whose ends start apart pulls them together at first, in metres per second.
/// Without a limit the solver closes any gap within one step, and the body arrives spinning.
pub const CLOSING_SPEED: f32 = 10.0;

/// How far a hinge or a rigid joint turns its bodies on the way to where it holds them, in
/// radians per metre that [`CLOSING_SPEED`] allows.
const CLOSING_SPIN: f32 = 1.0;

/// Solver iterations a body on a joint gets on top of the usual ones, with everything it is
/// tied to or touches. They cut the gaps in a swinging chain to a quarter.
const EXTRA_ITERATIONS: usize = 4;

/// What a joint leaves free.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JointKind {
    /// The two anchors stay together; the bodies turn freely about them.
    #[default]
    Ball,
    /// The anchors stay together and the bodies turn about one axis only.
    Hinge,
    /// The bodies hold each other rigidly.
    Fixed,
    /// The anchors are at most `length` apart.
    Rope,
}

/// Where a joint holds a body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub group: usize,
    /// The number of the body in its group, from 0.
    pub body: usize,
    /// In the space of the body's shape, before its scale.
    pub at: [f32; 3],
}

/// What a body hangs on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    /// A point of the world, in metres.
    World([f32; 3]),
    Body(Anchor),
}

/// A joint between `a` and the body at `b`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    pub kind: JointKind,
    pub a: Hold,
    pub b: Anchor,
    /// The axis of a hinge, in the space of `a`. Only the direction counts; without one it is y.
    pub axis: [f32; 3],
    /// How b is turned against a where a hinge is at 0 degrees and where a rigid joint holds
    /// it: degrees about x, then y, then z.
    pub turn: [f32; 3],
    /// How far a hinge turns from there about its axis, in degrees: the least and the most, in
    /// either order. None, or a full turn and more: all the way round.
    pub limits: Option<[f32; 2]>,
    /// Of a rope, in metres.
    pub length: f32,
    /// Whether the two bodies collide with each other.
    pub collide: bool,
}

impl Joint {
    /// A ball joint between `a` and `b`.
    pub fn new(a: Hold, b: Anchor) -> Self {
        Self {
            kind: JointKind::Ball,
            a,
            b,
            axis: [0.0, 1.0, 0.0],
            turn: [0.0; 3],
            limits: None,
            length: 1.0,
            collide: false,
        }
    }

    /// The joint with its numbers inside what the solver takes. An error for a number that is
    /// not finite and for a joint from a body to itself.
    fn checked(self) -> Result<Self, String> {
        let at = match self.a {
            Hold::World(p) => p,
            Hold::Body(a) => a.at,
        };
        let limits = self.limits.unwrap_or_default();
        let vectors = at.iter().chain(&self.b.at).chain(&self.axis).chain(&self.turn);
        if !vectors.chain(&limits).chain([&self.length]).all(|v| v.is_finite()) {
            return Err("a joint's numbers must be finite".into());
        }
        let near = |p: [f32; 3]| p.map(|v| v.clamp(-MAX_ANCHOR, MAX_ANCHOR));
        let a = match self.a {
            Hold::World(p) => Hold::World(p.map(|v| v.clamp(-MAX_PLACE, MAX_PLACE))),
            Hold::Body(a) if (a.group, a.body) == (self.b.group, self.b.body) => {
                return Err("a joint needs two different bodies".into());
            }
            Hold::Body(a) => Hold::Body(Anchor { at: near(a.at), ..a }),
        };
        Ok(Self {
            a,
            b: Anchor { at: near(self.b.at), ..self.b },
            length: self.length.clamp(MIN_ROPE, MAX_PLACE),
            ..self
        })
    }
}

/// What has become of a joint ([`World::joint_state`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JointState {
    /// It holds its bodies from the next step on.
    Works,
    /// A body it names is not in the world. It holds as soon as the body is.
    Missing,
    /// The solver moves neither of its ends, so there is nothing to hold.
    Idle,
}

/// A joint of the list, and the solver's joint made from it.
pub(super) struct Link {
    pub(super) joint: Joint,
    made: Option<Tied>,
    /// The body without a shape that stands at the point of the world the joint hangs from. The
    /// caller moves it, as a body of a driven group.
    pub(super) hook: Option<RigidBodyHandle>,
    /// Where the hook is to be once the next step is over.
    target: Option<Pose>,
}

impl Link {
    fn new(joint: Joint) -> Self {
        Self { joint, made: None, hook: None, target: None }
    }

    /// Takes what the solver knows of the joint out of `world`.
    fn drop(&mut self, world: &mut PhysicsWorld) {
        if let Some(tied) = self.made.take() {
            untie(world, &tied);
        }
        if let Some(hook) = self.hook.take() {
            world.remove_body(hook);
        }
        self.target = None;
    }

    /// The hook and the place it is sent to, for the next step.
    pub(super) fn sent(&mut self) -> Option<(RigidBodyHandle, &mut Option<Pose>)> {
        self.hook.map(|hook| (hook, &mut self.target))
    }
}

/// A joint the solver knows.
struct Tied {
    handle: ImpulseJointHandle,
    ends: [RigidBodyHandle; 2],
    /// What it was made from besides the description: the scales of its ends and the plane.
    from: ([[f32; 3]; 2], Plane),
    data: GenericJoint,
    /// The fastest it closes the gap between its ends, in metres per second, while they still
    /// come together from where the joint found them. None once they have met.
    closing: Option<f32>,
}

/// One end of a joint in the world.
struct End {
    body: RigidBodyHandle,
    scale: [f32; 3],
    at: [f32; 3],
    /// Whether the solver moves it.
    moves: bool,
}

impl World {
    /// Replaces every joint. A joint that stays the same at its place in the list goes on
    /// undisturbed, one that changes acts anew from where the bodies are. A joint whose body
    /// is missing waits for it.
    ///
    /// The point of the world a joint hangs from moves as a driven body does: it travels to its
    /// new place within the next [`World::step`] and draws the body along. Farther than `jump`
    /// metres it is put there at once, and what hangs on it alone with it.
    ///
    /// An error, and the joints stay as they were: for more than [`MAX_JOINTS`], for a number
    /// that is not finite and for a joint from a body to itself. A finite number beyond the
    /// limits counts as the limit.
    pub fn set_joints(&mut self, joints: &[Joint], jump: f32) -> Result<(), String> {
        if joints.len() > MAX_JOINTS {
            return Err(format!("a world holds {MAX_JOINTS} joints at most"));
        }
        let checked = joints.iter().map(|j| j.checked()).collect::<Result<Vec<Joint>, String>>()?;
        for mut gone in self.links.split_off(checked.len().min(self.links.len())) {
            gone.drop(&mut self.world);
        }
        let mut wanted = checked.into_iter();
        // Points put elsewhere at once, for what hangs on them.
        let mut jumps = Vec::new();
        for (link, joint) in self.links.iter_mut().zip(wanted.by_ref()) {
            if link.joint == joint {
                continue;
            }
            let of = |j: &Joint| (j.b.group, j.b.body);
            match (link.joint.a, joint.a) {
                (Hold::World(from), Hold::World(to)) if of(&link.joint) == of(&joint) => {
                    if let Some(hook) = link.hook.filter(|_| from != to)
                        && let Some(from) = self.world.bodies.get(hook).map(|b| *b.position())
                    {
                        let to = Pose::from_translation(vector(to));
                        if aim(&mut self.world, hook, &mut link.target, to, jump) {
                            jumps.push((hook, from, to));
                        }
                    }
                }
                (Hold::Body(_), Hold::Body(_)) => {}
                _ => link.drop(&mut self.world),
            }
            // Anything but the point: the next step works the solver's joint out anew.
            let moved = matches!(joint.a, Hold::World(_)) && link.joint == Joint { a: link.joint.a, ..joint };
            if let Some(tied) = link.made.as_mut().filter(|_| !moved) {
                tied.from.0 = [[0.0; 3]; 2];
            }
            link.joint = joint;
        }
        self.links.extend(wanted.map(Link::new));
        self.carry(&jumps);
        Ok(())
    }

    /// Joints in the list, those that wait for a body included.
    pub fn joint_count(&self) -> usize {
        self.links.len()
    }

    /// What has become of joint `k` of the list; none beyond its end.
    pub fn joint_state(&self, k: usize) -> Option<JointState> {
        let joint = &self.links.get(k)?.joint;
        let moves = |anchor: &Anchor| -> Option<bool> {
            let group = self.group(anchor.group)?;
            group.bodies.get(anchor.body).map(|_| group.mode == Mode::Dynamic)
        };
        let a = match &joint.a {
            Hold::World(_) => Some(false),
            Hold::Body(anchor) => moves(anchor),
        };
        Some(match a.zip(moves(&joint.b)) {
            None => JointState::Missing,
            Some((false, false)) => JointState::Idle,
            Some(_) => JointState::Works,
        })
    }

    /// How far the two anchors of joint `k` are apart, in metres; for a rope how much longer
    /// than its length it is stretched. In a [`Plane`] only the way within the plane counts.
    /// None while the joint holds nothing.
    pub fn joint_gap(&self, k: usize) -> Option<f32> {
        let link = self.links.get(k)?;
        let tied = link.made.as_ref()?;
        let gap = apart(&self.world, tied)?.0;
        Some(if link.joint.kind == JointKind::Rope { (gap - link.joint.length).max(0.0) } else { gap })
    }

    /// The end of a joint at `anchor`, or none while its body is missing.
    fn end(&self, anchor: &Anchor) -> Option<End> {
        let group = self.group(anchor.group)?;
        let body = group.bodies.get(anchor.body)?;
        Some(End { body: body.body, scale: body.scale, at: anchor.at, moves: group.mode == Mode::Dynamic })
    }

    /// Brings the solver's joints in line with the list and with the bodies there are: makes
    /// those whose bodies have come, forgets those whose bodies went, and works out anew
    /// those whose description, scale or plane changed.
    pub(super) fn tie(&mut self) {
        let plane = self.settings.plane;
        for k in 0..self.links.len() {
            let Some(joint) = self.links.get(k).map(|l| l.joint) else { break };
            let b = self.end(&joint.b);
            let other = match &joint.a {
                Hold::World(_) => None,
                Hold::Body(anchor) => self.end(anchor),
            };
            let old = |anchor: &Anchor| self.group(anchor.group).is_some_and(|g| g.expires);
            let expires = old(&joint.b) || matches!(&joint.a, Hold::Body(a) if old(a));
            let Some(link) = self.links.get_mut(k) else { break };
            let a = match joint.a {
                Hold::World(point) => {
                    let body = *link.hook.get_or_insert_with(|| {
                        let hook = RigidBodyBuilder::kinematic_position_based();
                        self.world.insert_body(hook.translation(vector(point)))
                    });
                    Some(End { body, scale: [1.0; 3], at: [0.0; 3], moves: false })
                }
                Hold::Body(_) => other,
            };
            let ends = a.zip(b).filter(|(a, b)| a.moves || b.moves);
            let Some((a, b)) = ends else {
                if let Some(tied) = link.made.take() {
                    untie(&mut self.world, &tied);
                }
                continue;
            };
            let (handles, from) = ([a.body, b.body], ([a.scale, b.scale], plane));
            // The solver drops a joint with either of its bodies, and a body that comes back
            // is another one.
            let same = |t: &Tied| t.ends == handles && self.world.impulse_joints.contains(t.handle);
            if link.made.as_ref().is_some_and(|t| !same(t))
                && let Some(tied) = link.made.take()
            {
                untie(&mut self.world, &tied);
            }
            // A joint of a group about to be replaced stays as it is or waits for the bodies to
            // come: made with the old ones it would fling what they are tied to.
            if expires {
                if let Some(tied) = link.made.take_if(|t| t.from != from) {
                    untie(&mut self.world, &tied);
                }
                continue;
            }
            // In a plane a driven end may have left the depth the joint was made at.
            let held = plane != Plane::Off && !(a.moves && b.moves);
            if link.made.as_ref().is_some_and(|t| t.from == from && !held) {
                continue;
            }
            let Some(data) = made_of(&self.world, &joint, [&a, &b], plane) else { continue };
            if let Some(tied) = &mut link.made {
                tied.from = from;
                if alike(&tied.data, &data) {
                    continue;
                }
                if let Some(known) = self.world.impulse_joints.get_mut(tied.handle, true) {
                    known.data = data;
                }
                tied.data = data;
                tied.closing = Some(CLOSING_SPEED);
            } else {
                let handle = self.world.insert_impulse_joint(a.body, b.body, data);
                link.made = Some(Tied { handle, ends: handles, from, data, closing: Some(CLOSING_SPEED) });
            }
            for body in handles {
                stir(&mut self.world, body);
            }
        }
    }

    /// Holds back every joint whose ends have not met yet, so that it closes the gap at
    /// [`CLOSING_SPEED`], over the solver step of `dt` seconds that is to follow. The speed
    /// grows the longer it takes: ends that a load keeps apart meet in the end. Ends that have
    /// met are held as hard as the solver can, whatever draws them apart.
    pub(super) fn ease(&mut self, dt: f32) {
        let iterations = self.world.integration_parameters.num_solver_iterations + EXTRA_ITERATIONS;
        // `as`: a handful of iterations.
        let short = dt / iterations as f32;
        for link in &mut self.links {
            let Some(tied) = link.made.as_mut() else { continue };
            let Some(speed) = tied.closing else { continue };
            let Some((gap, turn)) = apart(&self.world, tied) else { continue };
            // The time the gap is to take at least. A joint not held back closes it in one
            // iteration. The solver itself draws in a rope slowly.
            let time = (gap / speed).max(turn / (speed * CLOSING_SPIN));
            let far = time > short && link.joint.kind != JointKind::Rope;
            let Some(known) = self.world.impulse_joints.get_mut(tied.handle, false) else { continue };
            if far {
                // A spring so strongly damped that nothing but time closes it: the share of
                // the gap it takes per second is 1 / `time`.
                let damping_ratio = 1e3;
                let w = 2.0 * damping_ratio / (time - short).max(1e-6);
                known.data.softness =
                    SpringCoefficients { natural_frequency: w / std::f32::consts::TAU, damping_ratio };
                tied.closing = Some(speed * (1.0 + dt));
            } else {
                known.data.softness = tied.data.softness;
                tied.closing = None;
            }
        }
    }

    /// Lets every joint tie its bodies without pulling them, or hold them again as hard as it did.
    pub(super) fn loosen(&mut self, loose: bool) {
        for tied in self.links.iter().filter_map(|l| l.made.as_ref()) {
            if let Some(known) = self.world.impulse_joints.get_mut(tied.handle, false) {
                known.data.softness = match loose {
                    true => SpringCoefficients { natural_frequency: 1e-3, damping_ratio: 1.0 },
                    false => tied.data.softness,
                };
            }
        }
    }

    /// Takes the bodies that hang on bodies the caller put elsewhere along to the new place:
    /// `jumps` names each such body, where it stood and where it stands now. Bodies that hang
    /// on anything that did not jump as well stay, and their joints pull them back together.
    pub(super) fn carry(&mut self, jumps: &[(RigidBodyHandle, Pose, Pose)]) {
        self.carry_some(jumps, None);
    }

    /// As [`World::carry`], but of the bodies the solver moves only those in `only` go along, if
    /// it is given. The others hold what is tied to them, as a body that did not jump does.
    pub(super) fn carry_some(
        &mut self,
        jumps: &[(RigidBodyHandle, Pose, Pose)],
        only: Option<&HashSet<RigidBodyHandle>>,
    ) {
        if self.links.is_empty() {
            return;
        }
        let mut seen: HashSet<RigidBodyHandle> = HashSet::new();
        for (first, _, _) in jumps {
            // Every body reached over joints through bodies the solver moves.
            let mut hanging: Vec<RigidBodyHandle> = Vec::new();
            let mut holds: Vec<&(RigidBodyHandle, Pose, Pose)> = Vec::new();
            let mut held = false;
            let mut open = neighbours(&self.world, *first);
            while let Some(next) = open.pop() {
                let Some(body) = self.world.bodies.get(next) else { continue };
                if !body.is_dynamic() {
                    match jumps.iter().find(|(h, _, _)| *h == next) {
                        Some(jump) if holds.iter().any(|(h, _, _)| *h == jump.0) => {}
                        Some(jump) => holds.push(jump),
                        None => held = true,
                    }
                } else if only.is_some_and(|only| !only.contains(&next)) {
                    held = true;
                } else if seen.insert(next) {
                    hanging.push(next);
                    open.extend(neighbours(&self.world, next));
                }
            }
            if held {
                self.part(&holds);
                continue;
            }
            let plane = self.settings.plane;
            let moved = match holds.as_slice() {
                // Hung on one body they swing round with it, as if all were one piece.
                [(_, from, to)] if plane == Plane::Off => to * from.inverse(),
                holds => {
                    // `as`: a count of bodies.
                    let way: Vector = holds.iter().map(|(_, f, t)| t.translation - f.translation).sum();
                    Pose::from_translation(plane.along(way / holds.len().max(1) as f32))
                }
            };
            for handle in hanging {
                let Some(to) = self.world.bodies.get(handle).map(|b| moved * b.position()) else { continue };
                let near = |v: Vector| v.clamp(Vector::splat(-MAX_PLACE), Vector::splat(MAX_PLACE));
                let to = Pose::from_parts(near(to.translation), to.rotation.normalize());
                if to.is_finite() {
                    put(&mut self.world, handle, to);
                }
            }
        }
    }

    /// Lets the joints of the bodies in `holds`, which were put elsewhere, draw their other
    /// ends after them slowly.
    fn part(&mut self, holds: &[&(RigidBodyHandle, Pose, Pose)]) {
        for tied in self.links.iter_mut().filter_map(|l| l.made.as_mut()) {
            if holds.iter().any(|(h, _, _)| tied.ends.contains(h)) {
                tied.closing = Some(CLOSING_SPEED);
            }
        }
    }
}

/// The bodies that joints tie to `body`.
fn neighbours(world: &PhysicsWorld, body: RigidBodyHandle) -> Vec<RigidBodyHandle> {
    let joints = world.impulse_joints.attached_joints(body);
    joints.map(|(a, b, _, _)| if a == body { b } else { a }).collect()
}

/// Wakes the bodies that joints tie to `body`, which the caller moves: the solver lets them
/// sleep on.
pub(super) fn wake_tied(world: &mut PhysicsWorld, body: RigidBodyHandle) {
    for handle in neighbours(world, body) {
        world.wake_up(handle, true);
    }
}

/// Takes a joint out of the solver and wakes its bodies.
fn untie(world: &mut PhysicsWorld, tied: &Tied) {
    world.remove_impulse_joint(tied.handle);
    for body in tied.ends {
        stir(world, body);
    }
}

/// Wakes `body` after a joint of it came, went or changed, has its contacts worked out anew,
/// since a joint decides whether its two bodies collide, and gives it the solver iterations
/// its joints need.
fn stir(world: &mut PhysicsWorld, body: RigidBodyHandle) {
    let tied = world.impulse_joints.attached_joints(body).next().is_some();
    let Some(b) = world.bodies.get_mut(body) else { return };
    let extra = if tied { EXTRA_ITERATIONS } else { 0 };
    if b.additional_solver_iterations() != extra {
        b.set_additional_solver_iterations(extra);
    }
    let colliders = b.colliders().to_vec();
    for collider in colliders {
        if let Some(collider) = world.colliders.get_mut(collider) {
            refresh(collider);
        }
    }
    world.wake_up(body, true);
}

/// How far the ends of a joint are from where it holds them: metres, and radians for what it
/// does not let turn.
fn apart(world: &PhysicsWorld, tied: &Tied) -> Option<(f32, f32)> {
    let [a, b] = tied.ends.map(|h| world.bodies.get(h).map(|b| *b.position()));
    let (a, b) = (a? * tied.data.local_frame1, b? * tied.data.local_frame2);
    let turn = a.rotation.inverse() * b.rotation;
    let mut way = a.rotation.inverse() * (b.translation - a.translation);
    if !(tied.data.locked_axes | tied.data.coupled_axes).contains(JointAxesMask::LIN_X) {
        // In a plane, where x is its normal.
        way.x = 0.0;
    }
    // The turn about the joint's own axis, x, is free for a hinge.
    let locked = if tied.data.locked_axes.contains(JointAxesMask::ANG_X) {
        Vector::new(turn.x, turn.y, turn.z)
    } else if tied.data.locked_axes.contains(JointAxesMask::ANG_Y) {
        Vector::new(0.0, turn.y, turn.z)
    } else {
        Vector::ZERO
    };
    Some((way.length(), 2.0 * locked.length().min(1.0).asin()))
}

/// Whether two descriptions of a joint say the same, but for the rounding of a frame that was
/// worked out anew.
fn alike(old: &GenericJoint, new: &GenericJoint) -> bool {
    let near = |a: &Pose, b: &Pose| {
        (a.translation - b.translation).length() <= 1e-5 * (1.0 + a.translation.length())
            && a.rotation.dot(b.rotation).abs() >= 1.0 - 1e-6
    };
    near(&old.local_frame1, &new.local_frame1)
        && near(&old.local_frame2, &new.local_frame2)
        && (old.locked_axes, old.limit_axes) == (new.locked_axes, new.limit_axes)
        && old.limits == new.limits
        && old.contacts_enabled == new.contacts_enabled
}

/// The solver's joint for `joint` between `ends`, or none while a body is missing.
fn made_of(world: &PhysicsWorld, joint: &Joint, ends: [&End; 2], plane: Plane) -> Option<GenericJoint> {
    let mut data = match joint.kind {
        JointKind::Ball => GenericJoint::new(JointAxesMask::LOCKED_SPHERICAL_AXES),
        JointKind::Hinge => GenericJoint::new(JointAxesMask::LOCKED_REVOLUTE_AXES),
        JointKind::Fixed => GenericJoint::new(JointAxesMask::LOCKED_FIXED_AXES),
        JointKind::Rope => RopeJoint::new(joint.length).data,
    };
    data.contacts_enabled = joint.collide;
    if let Some([p, q]) = joint.limits.filter(|_| joint.kind == JointKind::Hinge) {
        let [least, most] = [p.min(q), p.max(q)];
        if most - least < 360.0 {
            data.set_limits(JointAxis::AngX, [least.to_radians(), most.to_radians()]);
        }
    }
    let [a, b] = ends;
    let axis = vector(joint.axis).try_normalize().unwrap_or(Vector::Y);
    let turn = rotation(joint.turn);
    let (at_a, at_b) = (scaled(a.at, a.scale), scaled(b.at, b.scale));
    let Some(n) = plane.normal() else {
        // The joint's own x is the axis of a hinge.
        let frame = Rotation::from_rotation_arc(Vector::X, axis);
        data.local_frame1 = Pose::from_parts(at_a, frame);
        data.local_frame2 = Pose::from_parts(at_b, (turn.inverse() * frame).normalize());
        return Some(data);
    };
    // In a plane the bodies turn about its normal only, so every joint does. The joint's own x
    // is the normal, whatever way the bodies are tilted, and nothing is held along it or about
    // the two other axes: the bodies cannot move that way, and the solver would divide by next
    // to nothing and throw them about.
    let [pa, pb] = [a, b].map(|end| world.bodies.get(end.body).map(|b| *b.position()));
    let (pa, pb) = (pa?.rotation, pb?.rotation);
    let tilt = about(pa, n).inverse() * pa;
    let normal = if (tilt * axis).dot(n) < 0.0 { -n } else { n };
    let frame = tilt.inverse() * Rotation::from_rotation_arc(Vector::X, normal);
    data.local_frame1 = Pose::from_parts(at_a, frame.normalize());
    // How far b is turned about the normal from where the joint is at 0 degrees.
    let off = about(pb * (pa * turn).inverse(), n);
    let frame = pb.inverse() * off * pa * frame;
    data.local_frame2 = Pose::from_parts(at_b, frame.normalize());
    let within = JointAxesMask::LIN_Y | JointAxesMask::LIN_Z;
    if joint.kind == JointKind::Rope {
        data.coupled_axes = within;
        data.limit_axes = JointAxesMask::empty();
        // The first of the two axes holds the length for both.
        data.set_limits(JointAxis::LinY, [0.0, joint.length]);
    } else {
        data.locked_axes &= within | JointAxesMask::ANG_X;
    }
    Some(data)
}

/// The part of `turn` that goes about the axis `n`.
fn about(turn: Rotation, n: Vector) -> Rotation {
    let along = n * n.dot(Vector::new(turn.x, turn.y, turn.z));
    let part = Rotation::from_xyzw(along.x, along.y, along.z, turn.w);
    if part.length_squared() > 1e-12 { part.normalize() } else { Rotation::IDENTITY }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn run(world: &mut World, seconds: f32) {
        for _ in 0..(seconds / DT).round() as usize {
            world.step(DT, 1);
        }
    }

    /// A world without a floor whose group 0 holds boxes of `size` at `places`.
    fn boxes(size: [f32; 3], places: &[[f32; 3]]) -> World {
        let mut world = World::new(Settings { floor: None, ..Settings::default() });
        group(&mut world, 0, size, Mode::Dynamic, places);
        world
    }

    fn group(world: &mut World, group: usize, size: [f32; 3], mode: Mode, places: &[[f32; 3]]) {
        let shape = Shape::Box { center: [0.0; 3], half: size.map(|s| s * 0.5) };
        world.set_group(group, shape, Material::default(), mode).unwrap();
        for place in places {
            world.add(group, &at(*place)).unwrap();
        }
    }

    fn at(translate: [f32; 3]) -> Start {
        Start { translate, ..Start::default() }
    }

    fn end(group: usize, body: usize, at: [f32; 3]) -> Anchor {
        Anchor { group, body, at }
    }

    fn place(world: &World, group: usize, body: usize) -> Vector {
        vector(world.placements(group)[body].translate.map(|v| v as f32))
    }

    fn speed(world: &World, group: usize, body: usize) -> f32 {
        vector(world.motions(group)[body].velocity).length()
    }

    fn widest(world: &World) -> f32 {
        (0..world.joint_count()).filter_map(|k| world.joint_gap(k)).fold(0.0, f32::max)
    }

    /// The fastest of `count` bodies of group 0, in metres per second.
    fn fastest(world: &World, count: usize) -> f32 {
        (0..count).map(|k| speed(world, 0, k)).fold(0.0, f32::max)
    }

    const LINK: f32 = 0.25;

    /// A chain of `n` links of [`LINK`] in group 0, stretched out along x at 10 m height and
    /// hung from its first link, with a joint of `kind` at each end of each link.
    fn chain(n: usize, kind: JointKind) -> World {
        let places: Vec<[f32; 3]> = (0..n).map(|k| [LINK * (k as f32 + 0.5), 0.0, 10.0]).collect();
        let mut world = boxes([LINK, 0.1, 0.1], &places);
        let (near, far) = ([-LINK * 0.5, 0.0, 0.0], [LINK * 0.5, 0.0, 0.0]);
        let joints: Vec<Joint> = (0..n)
            .map(|k| {
                let a = match k {
                    0 => Hold::World([0.0, 0.0, 10.0]),
                    _ => Hold::Body(end(0, k - 1, far)),
                };
                Joint { kind, ..Joint::new(a, end(0, k, near)) }
            })
            .collect();
        world.set_joints(&joints, 0.5).unwrap();
        world
    }

    /// The energy of group 0 against z = 0, in joules per kilogram of one body (all weigh
    /// the same), the spin left out.
    fn energy(world: &World, n: usize) -> f32 {
        (0..n).map(|k| 9.81 * place(world, 0, k).z + 0.5 * speed(world, 0, k).powi(2)).sum()
    }

    #[test]
    fn a_chain_that_whips_for_minutes_stays_together_and_gains_no_energy() {
        let n = 20;
        let mut world = chain(n, JointKind::Ball);
        let start = energy(&world, n);
        let (mut gap, mut most) = (0.0f32, f32::MIN);
        for _ in 0..60 * 120 {
            world.step(DT, 1);
            gap = gap.max(widest(&world));
            most = most.max(energy(&world, n));
        }
        println!("gap {gap}, energy {start} most {most}");
        assert!(gap < 0.02, "{gap}");
        assert!(most < start * 1.01, "{start} grew to {most}");
        // It hangs and swings: the free end is far below the hook.
        assert!(place(&world, 0, n - 1).z < 8.0);
    }

    /// The widest gap, in metres, in a chain of 20 links that swings for half a minute with a
    /// ball `times` as heavy as a link at its end.
    fn gap_under(times: f32, substeps: u32) -> f32 {
        let mut world = chain(20, JointKind::Ball);
        let ball = Shape::Sphere { center: [0.0; 3], radius: 0.25 };
        let volume = 4.0 / 3.0 * std::f32::consts::PI * 0.25f32.powi(3);
        let heavy = Material { density: times * LINK * 0.01 / volume, ..Material::default() };
        world.set_group(1, ball, heavy, Mode::Dynamic).unwrap();
        world.add(1, &at([20.0 * LINK + 0.25, 0.0, 10.0])).unwrap();
        let mut joints: Vec<Joint> = world.links.iter().map(|l| l.joint).collect();
        let last = Hold::Body(end(0, 19, [LINK * 0.5, 0.0, 0.0]));
        joints.push(Joint::new(last, end(1, 0, [-0.25, 0.0, 0.0])));
        world.set_joints(&joints, 0.5).unwrap();
        let mut gap = 0.0f32;
        for _ in 0..60 * 30 {
            world.step(DT, substeps);
            gap = gap.max(widest(&world));
        }
        assert!(place(&world, 1, 0).z < 10.0);
        gap
    }

    #[test]
    fn a_chain_holds_a_heavy_ball() {
        for (times, substeps, most) in [(10.0, 1, 0.04), (100.0, 1, 0.2), (100.0, 4, 0.03), (1000.0, 4, 0.2)]
        {
            let gap = gap_under(times, substeps);
            println!("{times} times a link, {substeps} substeps: {gap}");
            assert!(gap < most, "{times} times a link, {substeps} substeps: {gap}");
        }
    }

    #[test]
    fn a_pendulum_keeps_its_length_and_its_beat() {
        // A ball on an arm of 1 m, let go at 10 degrees.
        let (sin, cos) = 10f32.to_radians().sin_cos();
        let mut world = boxes([0.1; 3], &[[sin, 0.0, 3.0 - cos]]);
        let mut joint = Joint::new(Hold::World([0.0, 0.0, 3.0]), end(0, 0, [0.0, 0.0, 1.0]));
        joint.kind = JointKind::Hinge;
        // The body starts upright, the arm aslant: the arm as it stands is given to the body.
        joint.b.at = [-sin, 0.0, cos];
        world.set_joints(&[joint], 0.5).unwrap();
        let (mut worst, mut crossings) = (0.0f32, Vec::new());
        let mut before = sin;
        for frame in 1..=60 * 60 {
            world.step(DT, 1);
            let p = place(&world, 0, 0);
            worst = worst.max(((p - Vector::new(0.0, 0.0, 3.0)).length() - 1.0).abs());
            assert!(p.y.abs() < 1e-3, "a hinge about y swings in x and z: {p}");
            if before > 0.0 && p.x <= 0.0 {
                crossings.push(frame as f32 * DT);
            }
            before = p.x;
        }
        println!("length off by {worst}");
        assert!(worst < 2e-3, "{worst}");
        let beat = (crossings.last().unwrap() - crossings[0]) / (crossings.len() - 1) as f32;
        // With the box's own spin and the width of the swing: 2.0115 s.
        println!("beat {beat}, {} swings", crossings.len());
        assert!((beat - 2.0115).abs() < 0.02, "{beat}");
        assert!(crossings.len() > 28, "it still swings after a minute");
    }

    #[test]
    fn a_joint_waits_for_its_body_and_holds_it_again_after_a_restart() {
        let mut world = boxes([0.2; 3], &[[0.0, 0.0, 3.0]]);
        let hung = Joint::new(Hold::World([0.0, 0.0, 3.1]), end(0, 0, [0.0, 0.0, 0.1]));
        let below = Joint::new(Hold::Body(end(0, 0, [0.0, 0.0, -0.1])), end(5, 1, [0.0, 0.0, 0.1]));
        world.set_joints(&[hung, below], 0.5).unwrap();
        assert_eq!(world.joint_state(1), Some(JointState::Missing));
        run(&mut world, 1.0);
        assert!((place(&world, 0, 0).z - 3.0).abs() < 0.01);
        assert_eq!(world.joint_gap(1), None);
        // Its group comes, first without the body the joint names, then with it.
        group(&mut world, 5, [0.2; 3], Mode::Dynamic, &[[3.0, 0.0, 2.8]]);
        run(&mut world, 0.5);
        assert!(place(&world, 5, 0).z < 2.0, "the first body of the group falls");
        world.add(5, &at([0.0, 0.0, 2.8])).unwrap();
        run(&mut world, 2.0);
        assert!((place(&world, 5, 1).z - 2.8).abs() < 0.02, "the second hangs");
        assert!(widest(&world) < 0.005);
        // Each of the two groups starts over, and what is left holds on.
        for g in [5, 0] {
            world.remove_group(g);
            assert_eq!(world.joint_state(1), Some(JointState::Missing));
            run(&mut world, 0.2);
            let places: &[[f32; 3]] =
                if g == 0 { &[[0.0, 0.0, 3.0]] } else { &[[3.0, 0.0, 9.0], [0.0, 0.0, 2.8]] };
            group(&mut world, g, [0.2; 3], Mode::Dynamic, places);
            run(&mut world, 3.0);
            assert_eq!(world.joint_state(1), Some(JointState::Works));
            assert!(widest(&world) < 0.01, "{}", widest(&world));
            assert!((place(&world, 5, 1).z - 2.8).abs() < 0.05, "{}", place(&world, 5, 1));
        }
        // Without the joint it falls, asleep or not.
        world.set_joints(&[hung], 0.5).unwrap();
        run(&mut world, 0.5);
        assert!(place(&world, 5, 1).z < 2.0);
        assert!((place(&world, 0, 0).z - 3.0).abs() < 0.01);
    }

    #[test]
    fn ends_far_apart_come_together_without_a_fling() {
        for kind in [JointKind::Ball, JointKind::Hinge, JointKind::Fixed, JointKind::Rope] {
            let mut world = boxes([0.2; 3], &[[5.0, 0.0, 3.0]]);
            let hung = Joint::new(Hold::World([0.0, 0.0, 3.0]), end(0, 0, [0.0, 0.0, 0.1]));
            world.set_joints(&[Joint { kind, turn: [0.0, 120.0, 0.0], ..hung }], 0.5).unwrap();
            let mut most = 0.0f32;
            for _ in 0..180 {
                world.step(DT, 1);
                most = most.max(speed(&world, 0, 0));
            }
            let spin = vector(world.motions(0)[0].spin).length();
            println!("{kind:?}: {most} m/s, spin {spin}, gap {}", widest(&world));
            assert!(most < 1.3 * CLOSING_SPEED, "{kind:?}: {most}");
            assert!(widest(&world) < 0.02, "{kind:?}: {}", widest(&world));
        }
    }

    #[test]
    fn a_hinge_stops_at_its_limits_and_a_rigid_joint_keeps_its_turn() {
        // An arm hinged at its left end, level at 0 degrees. A turn about y lowers its far end.
        let arm = |limits, kind| {
            let mut world = boxes([1.0, 0.1, 0.1], &[[0.5, 0.0, 3.0]]);
            let mut joint = Joint::new(Hold::World([0.0, 0.0, 3.0]), end(0, 0, [-0.5, 0.0, 0.0]));
            (joint.kind, joint.limits) = (kind, limits);
            world.set_joints(&[joint], 0.5).unwrap();
            world
        };
        let mut world = arm(Some([30.0, -20.0]), JointKind::Hinge);
        run(&mut world, 5.0);
        let p = place(&world, 0, 0);
        let angle = (3.0 - p.z).atan2(p.x).to_degrees();
        println!("rests at {angle}");
        assert!((angle - 30.0).abs() < 1.0, "{angle}");
        // All the way round is no limit at all.
        let mut world = arm(Some([-180.0, 180.0]), JointKind::Hinge);
        let mut lowest = f32::MAX;
        for _ in 0..120 {
            world.step(DT, 1);
            lowest = lowest.min(place(&world, 0, 0).z);
        }
        assert!(lowest < 2.51, "{lowest}");
        // A rigid joint holds the arm level.
        let mut world = arm(None, JointKind::Fixed);
        run(&mut world, 5.0);
        assert!((place(&world, 0, 0) - Vector::new(0.5, 0.0, 3.0)).length() < 0.01);
    }

    #[test]
    fn a_rope_lets_its_ends_come_near_and_no_farther_than_its_length() {
        let mut world = boxes([0.2; 3], &[[0.0, 0.0, 2.5]]);
        let mut joint = Joint::new(Hold::World([0.0, 0.0, 3.0]), end(0, 0, [0.0; 3]));
        (joint.kind, joint.length) = (JointKind::Rope, 2.0);
        world.set_joints(&[joint], 0.5).unwrap();
        run(&mut world, 0.3);
        let z = place(&world, 0, 0).z;
        assert!((z - (2.5 - 0.5 * 9.81 * 0.09)).abs() < 0.05, "slack, it falls: {z}");
        let mut lowest = f32::MAX;
        for _ in 0..240 {
            world.step(DT, 1);
            lowest = lowest.min(place(&world, 0, 0).z);
        }
        println!("rope lowest {lowest}");
        assert!(lowest > 0.95, "{lowest}");
        assert!((place(&world, 0, 0).z - 1.0).abs() < 0.02);
    }

    #[test]
    fn tied_bodies_pass_through_each_other_unless_they_are_to_collide() {
        for collide in [false, true] {
            // Two boxes of 1 m on a rope, the first flies at the second.
            let mut world = boxes([1.0; 3], &[]);
            world.apply(Settings { gravity: [0.0; 3], floor: None, ..Settings::default() });
            world.add(0, &Start { velocity: [2.0, 0.0, 0.0], ..at([0.0; 3]) }).unwrap();
            world.add(0, &at([2.0, 0.0, 0.0])).unwrap();
            let mut joint = Joint::new(Hold::Body(end(0, 0, [0.0; 3])), end(0, 1, [0.0; 3]));
            (joint.kind, joint.length, joint.collide) = (JointKind::Rope, 5.0, collide);
            world.set_joints(&[joint], 0.5).unwrap();
            run(&mut world, 0.9);
            let way = |world: &World| place(world, 0, 1).x - place(world, 0, 0).x;
            if collide {
                assert!(way(&world) > 0.98, "{}", way(&world));
                continue;
            }
            assert!((way(&world) - 0.2).abs() < 0.05, "{}", way(&world));
            // The joint gone, they push each other out.
            world.set_joints(&[], 0.5).unwrap();
            run(&mut world, 2.0);
            let apart = (place(&world, 0, 1) - place(&world, 0, 0)).abs().max_element();
            assert!(apart > 0.95, "{apart}");
        }
    }

    /// A body in a driven group 1, with a chain of three boxes of group 0 under it.
    fn puppet() -> World {
        let mut world = boxes([0.2; 3], &[[0.0, 0.0, 2.8], [0.0, 0.0, 2.6], [0.0, 0.0, 2.4]]);
        group(&mut world, 1, [0.2; 3], Mode::Driven, &[[0.0, 0.0, 3.0]]);
        let (top, bottom) = ([0.0, 0.0, 0.1], [0.0, 0.0, -0.1]);
        let joint = |a, body| Joint::new(Hold::Body(a), end(0, body, top));
        let joints = [joint(end(1, 0, bottom), 0), joint(end(0, 0, bottom), 1), joint(end(0, 1, bottom), 2)];
        world.set_joints(&joints, 0.5).unwrap();
        world
    }

    #[test]
    fn what_hangs_on_a_driven_body_follows_it_also_out_of_its_sleep() {
        let mut world = puppet();
        run(&mut world, 3.0);
        // The driven body counts as well.
        assert_eq!(world.asleep(), 4, "it hangs still");
        let mut gap = 0.0f32;
        for k in 1..=180 {
            world.place(1, &[at([k as f32 * 0.01, 0.0, 3.0])], 0.5).unwrap();
            world.step(DT, 1);
            gap = gap.max(widest(&world));
        }
        assert!(gap < 0.01, "{gap}");
        run(&mut world, 1.0);
        for k in 0..3 {
            assert!((place(&world, 0, k).x - 1.8).abs() < 0.5, "body {k}: {}", place(&world, 0, k));
        }
    }

    #[test]
    fn a_jump_takes_along_what_hangs_on_the_body_alone() {
        let mut world = puppet();
        run(&mut world, 1.0);
        world.place(1, &[at([8.0, 2.0, 5.0])], 0.5).unwrap();
        let mut fastest_seen = 0.0f32;
        for _ in 0..60 {
            world.step(DT, 1);
            fastest_seen = fastest_seen.max(fastest(&world, 3));
        }
        assert!((place(&world, 0, 2) - Vector::new(8.0, 2.0, 4.4)).length() < 0.02);
        assert!(fastest_seen < 0.1, "nothing swings: {fastest_seen}");
        // So it is while time stands.
        world.place(1, &[at([8.1, 2.0, 5.0])], 0.5).unwrap();
        world.step(0.0, 1);
        assert!((place(&world, 0, 2).x - 8.1).abs() < 0.02);
        // Tied to the world as well it stays, and the joints draw it out between the two.
        let mut joints: Vec<Joint> = world.links.iter().map(|l| l.joint).collect();
        joints.push(Joint::new(Hold::World([8.1, 2.0, 4.3]), end(0, 2, [0.0, 0.0, -0.1])));
        world.set_joints(&joints, 0.5).unwrap();
        run(&mut world, 1.0);
        world.place(1, &[at([0.0, 2.0, 5.0])], 0.5).unwrap();
        world.step(DT, 1);
        assert!(place(&world, 0, 2).x > 7.0);
        run(&mut world, 1.0);
        assert!(fastest(&world, 3) < 400.0 && world.disabled() == 0);
    }

    #[test]
    fn in_a_plane_a_joint_holds_within_the_plane_and_leaves_the_depths_alone() {
        for (plane, side) in [(Plane::Xz, Vector::Y), (Plane::Yz, Vector::X)] {
            for kind in [JointKind::Ball, JointKind::Hinge, JointKind::Fixed, JointKind::Rope] {
                // Links tilted every way, each at a depth of its own, on a hinge whose axis
                // is not the plane's normal.
                let mut world = World::new(Settings { plane, floor: None, ..Settings::default() });
                let shape = Shape::Box { center: [0.0; 3], half: [0.05, 0.05, 0.125] };
                world.set_group(0, shape, Material::default(), Mode::Dynamic).unwrap();
                let across = |k: usize| (Vector::ONE - Vector::Z - side) * (0.2 * k as f32);
                for k in 0..5 {
                    let p = across(k) + side * (0.1 * k as f32) + Vector::Z * 3.0;
                    let rotate_degrees = [20.0 * k as f32, 10.0, 30.0];
                    world.add(0, &Start { rotate_degrees, ..at([p.x, p.y, p.z]) }).unwrap();
                }
                let joints: Vec<Joint> = (0..5)
                    .map(|k| {
                        let a = match k {
                            0 => Hold::World([0.0, 0.0, 3.0]),
                            _ => Hold::Body(end(0, k - 1, [0.0, 0.0, -0.125])),
                        };
                        let mut joint = Joint::new(a, end(0, k, [0.0, 0.0, 0.125]));
                        (joint.kind, joint.axis, joint.length) = (kind, [0.6, 0.5, 0.2], 0.1);
                        joint
                    })
                    .collect();
                let depths: Vec<f32> = (0..5).map(|k| place(&world, 0, k).dot(side)).collect();
                world.set_joints(&joints, 0.5).unwrap();
                run(&mut world, 20.0);
                let gap = widest(&world);
                println!("{plane:?} {kind:?}: gap {gap}, speed {}", fastest(&world, 5));
                assert!(gap < 0.02, "{plane:?} {kind:?}: {gap}");
                for (k, depth) in depths.iter().enumerate() {
                    assert!((place(&world, 0, k).dot(side) - depth).abs() < 1e-4);
                }
                assert!(place(&world, 0, 4).z < 2.95 || kind == JointKind::Fixed);
                assert!(fastest(&world, 5) < 8.0, "{}", fastest(&world, 5));
                // The plane gone, the joints draw the bodies together in depth as well.
                world.apply(Settings { floor: None, damping: 2.0, spin_damping: 2.0, ..Settings::default() });
                run(&mut world, 5.0);
                assert!(widest(&world) < 0.02, "{plane:?} {kind:?} freed: {}", widest(&world));
            }
        }
    }

    #[test]
    fn a_point_that_moves_draws_its_body_as_a_driven_body_does() {
        // A rod hung from a point, and one hung from a driven body, both moved at 1 m/s.
        let swing = |driven: bool| {
            let mut world = boxes([0.1, 0.1, 2.0], &[[0.0, 0.0, 2.0]]);
            // Out of the rod's way while nothing hangs from it.
            let y = if driven { 0.0 } else { 5.0 };
            group(&mut world, 1, [0.1; 3], Mode::Driven, &[[0.0, y, 3.0]]);
            let top = end(0, 0, [0.0, 0.0, 1.0]);
            let mut path = Vec::new();
            for frame in 0..300 {
                let x = (frame as f32 * DT).min(1.0);
                world.place(1, &[at([x, y, 3.0])], 0.5).unwrap();
                let a = if driven { Hold::Body(end(1, 0, [0.0; 3])) } else { Hold::World([x, 0.0, 3.0]) };
                world.set_joints(&[Joint::new(a, top)], 0.5).unwrap();
                world.step(DT, 2);
                path.push(place(&world, 0, 0).x);
            }
            path
        };
        let (point, body) = (swing(false), swing(true));
        let off = point.iter().zip(&body).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(off < 0.01, "{off}");
        assert!(body.iter().any(|x| *x > 1.2), "it swings past the point");
        // A point that jumps takes its body along as it hangs.
        let mut world = boxes([0.2; 3], &[[0.0, 0.0, 2.0]]);
        let hung = |x| Joint::new(Hold::World([x, 0.0, 3.0]), end(0, 0, [0.0, 0.0, 1.0]));
        world.set_joints(&[hung(0.0)], 0.5).unwrap();
        run(&mut world, 0.5);
        world.set_joints(&[hung(50.0)], 0.5).unwrap();
        world.step(DT, 1);
        assert!((place(&world, 0, 0) - Vector::new(50.0, 0.0, 2.0)).length() < 0.01);
        // The same place in the list, another body: that one is drawn there, nothing carried.
        group(&mut world, 2, [0.2; 3], Mode::Dynamic, &[[0.0, 5.0, 2.0]]);
        let other = Joint { b: end(2, 0, [0.0, 0.0, 1.0]), ..hung(0.0) };
        world.set_joints(&[other], 0.5).unwrap();
        world.step(DT, 1);
        assert!((place(&world, 0, 0).x - 50.0).abs() < 0.01);
        run(&mut world, 2.0);
        assert!(widest(&world) < 0.01 && place(&world, 0, 0).z < 0.0);
        // Hooks go with their joints.
        world.set_joints(&[], 0.5).unwrap();
        assert_eq!(world.world.rigid_bodies().count(), world.len());
    }

    #[test]
    fn a_joint_changes_while_its_body_moves() {
        let mut world = boxes([0.2; 3], &[[1.0, 0.0, 3.0]]);
        let mut joint = Joint::new(Hold::World([0.0, 0.0, 3.0]), end(0, 0, [-1.0, 0.0, 0.0]));
        world.set_joints(&[joint], 0.5).unwrap();
        run(&mut world, 0.4);
        let (before, was) = (place(&world, 0, 0), speed(&world, 0, 0));
        assert!(was > 1.0);
        // The hook moves a little: the body is drawn along and not put back to its start.
        joint.a = Hold::World([0.05, 0.0, 3.0]);
        world.set_joints(&[joint], 0.5).unwrap();
        world.step(DT, 1);
        assert!((place(&world, 0, 0) - before).length() < 0.15);
        assert!((speed(&world, 0, 0) - was).abs() < 1.0, "{} after {was}", speed(&world, 0, 0));
        // A hook that moves wakes a body that hangs still.
        world.apply(Settings { floor: None, damping: 5.0, spin_damping: 5.0, ..Settings::default() });
        run(&mut world, 20.0);
        assert_eq!(world.asleep(), 1);
        joint.a = Hold::World([0.5, 0.0, 3.0]);
        world.set_joints(&[joint], 0.5).unwrap();
        run(&mut world, 10.0);
        let p = place(&world, 0, 0);
        assert!((p - Vector::new(0.5, 0.0, 2.0)).length() < 0.02, "{p}");
        // A scale takes the anchor along.
        group(&mut world, 1, [0.2; 3], Mode::Driven, &[[5.0, 0.0, 3.0]]);
        joint.a = Hold::Body(end(1, 0, [0.0, 0.0, -0.1]));
        world.set_joints(&[joint], 0.5).unwrap();
        run(&mut world, 10.0);
        assert!((place(&world, 0, 0).z - 1.9).abs() < 0.02);
        world.place(1, &[Start { scale: [1.0, 1.0, 3.0], ..at([5.0, 0.0, 3.0]) }], 0.5).unwrap();
        run(&mut world, 10.0);
        assert!((place(&world, 0, 0).z - 1.7).abs() < 0.02, "{}", place(&world, 0, 0));
    }

    #[test]
    fn fields_and_springs_move_tied_bodies_and_the_joints_hold() {
        let mut world = chain(8, JointKind::Ball);
        let wind =
            Field { kind: FieldKind::Wind, strength: 30.0, direction: [0.0, 1.0, 0.0], ..Field::default() };
        world.set_fields(&[wind]).unwrap();
        world.apply(Settings { floor: None, damping: 1.0, ..Settings::default() });
        run(&mut world, 10.0);
        let tip = place(&world, 0, 7);
        assert!(tip.y > 1.5, "the wind blows the chain aside: {tip}");
        assert!(widest(&world) < 0.02, "{}", widest(&world));
        // A target out of reach draws the chain straight towards it.
        world.set_fields(&[]).unwrap();
        let mut targets = [None; 8];
        targets[7] = Some([0.0, -5.0, 10.0]);
        world.set_targets(0, &targets, Spring::default());
        run(&mut world, 10.0);
        let tip = place(&world, 0, 7);
        println!("tip {tip}, gap {}", widest(&world));
        assert!(tip.y < -1.4 && widest(&world) < 0.05, "{tip} {}", widest(&world));
    }

    #[test]
    fn hostile_joints_are_errors_or_harmless() {
        let mut world = boxes([0.2; 3], &[[0.0, 0.0, 3.0], [1.0, 0.0, 3.0]]);
        let good = Joint::new(Hold::World([0.0, 0.0, 3.0]), end(0, 0, [0.0; 3]));
        world.set_joints(&[good], 0.5).unwrap();
        let nan = f32::NAN;
        let bad = [
            Joint { a: Hold::World([nan, 0.0, 0.0]), ..good },
            Joint { b: end(0, 0, [0.0, f32::INFINITY, 0.0]), ..good },
            Joint { axis: [nan; 3], ..good },
            Joint { turn: [0.0, nan, 0.0], ..good },
            Joint { limits: Some([0.0, nan]), ..good },
            Joint { length: f32::INFINITY, ..good },
            Joint { a: Hold::Body(end(0, 0, [1.0; 3])), ..good },
        ];
        for joint in bad {
            assert!(world.set_joints(&[good, joint], 0.5).is_err(), "{joint:?}");
            assert_eq!(world.joint_count(), 1, "the joints stay as they were");
        }
        assert!(world.set_joints(&vec![good; MAX_JOINTS + 1], 0.5).is_err());
        // Bodies and groups that do not exist are waited for.
        let nobody = Joint { b: end(usize::MAX, usize::MAX, [0.0; 3]), ..good };
        world.set_joints(&[nobody, Joint { a: Hold::Body(end(0, 99, [0.0; 3])), ..good }], 0.5).unwrap();
        run(&mut world, 0.1);
        assert_eq!(
            (world.joint_state(0), world.joint_state(1)),
            (Some(JointState::Missing), Some(JointState::Missing))
        );
        assert_eq!(world.joint_state(2), None);
        // Numbers no scene has: every kind, joints that contradict each other, and loops.
        let huge = [f32::MAX, -f32::MAX, f32::MAX];
        for kind in [JointKind::Ball, JointKind::Hinge, JointKind::Fixed, JointKind::Rope] {
            let mut world = boxes([0.2; 3], &[[0.0, 0.0, 3.0], [1.0, 0.0, 3.0]]);
            let tie = Joint { kind, ..Joint::new(Hold::Body(end(0, 0, [0.1; 3])), end(0, 1, [-0.1; 3])) };
            let joints = [
                Joint {
                    kind,
                    axis: [0.0; 3],
                    turn: [1e30; 3],
                    length: -5.0,
                    limits: Some([1e30, -1e30]),
                    ..good
                },
                Joint { kind, b: end(0, 1, huge), ..good },
                Joint { kind, a: Hold::World(huge), ..good },
                tie,
                tie,
                Joint {
                    a: Hold::Body(tie.b),
                    b: end(0, 0, huge),
                    axis: huge,
                    limits: Some([0.0, 0.0]),
                    ..tie
                },
            ];
            world.set_joints(&joints, 0.5).unwrap();
            run(&mut world, 5.0);
            for p in world.placements(0) {
                assert!(p.translate.iter().all(|v| v.is_finite()), "{kind:?}: {p:?}");
            }
            println!("{kind:?} disabled {} {:?}", world.disabled(), world.placements(0)[0].translate);
        }
    }

    #[test]
    fn a_joint_nobody_moves_is_idle_until_the_solver_moves_an_end() {
        let mut world = boxes([0.2; 3], &[]);
        group(&mut world, 1, [0.2; 3], Mode::Fixed, &[[0.0, 0.0, 3.0]]);
        world.set_joints(&[Joint::new(Hold::World([0.0; 3]), end(1, 0, [0.0; 3]))], 0.5).unwrap();
        run(&mut world, 0.5);
        assert_eq!((world.joint_state(0), world.joint_gap(0)), (Some(JointState::Idle), None));
        group(&mut world, 1, [0.2; 3], Mode::Dynamic, &[[0.0, 0.0, 3.0]]);
        run(&mut world, 5.0);
        assert!(place(&world, 1, 0).length() < 0.05);
    }
}
