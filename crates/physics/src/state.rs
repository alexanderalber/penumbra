//! What carries bodies over into another world, such as the one after a restart of the program:
//! where each body is and how it moves ([`World::states`]), and where the points stand that
//! joints hang from ([`World::hooks`]). Contacts and joints are not part of it. The solver works
//! them out anew from where the bodies are. One thing is lost with them that nobody can name from
//! outside: the order in which the solver takes the joints. A contact between tied bodies changes
//! that order for good, and each order leaves other remainders in the joints' gaps. So a chain
//! whose links have struck each other swings on a little differently from the first step, by less
//! than those gaps.

use std::collections::{HashMap, VecDeque};

use super::*;

/// Tells contents apart: the same numbers in the same order give the same print, in every run of
/// the program and on every machine.
#[derive(Clone, Copy, Debug)]
pub struct Print(u64);

impl Default for Print {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Print {
    pub fn word(&mut self, w: u64) {
        self.0 = (self.0 ^ w).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23);
    }

    /// Zero and minus zero are the same number.
    pub fn numbers(&mut self, numbers: &[f32]) {
        for v in numbers {
            self.word(u64::from((v + 0.0).to_bits()));
        }
    }

    pub fn shape(&mut self, shape: &Shape) {
        match shape {
            Shape::Box { center, half } => {
                self.word(1);
                self.numbers(center);
                self.numbers(half);
            }
            Shape::Sphere { center, radius } => {
                self.word(2);
                self.numbers(center);
                self.numbers(&[*radius]);
            }
            Shape::Hull { points } => {
                self.word(3);
                self.word(points.len() as u64);
                self.numbers(points.as_flattened());
            }
        }
    }

    /// To a ten-thousandth: a body that came to a place on its way and one put there differ by
    /// rounding.
    fn pose(&mut self, pose: &Pose) {
        let (t, r) = (pose.translation, pose.rotation);
        let r = if r.w < 0.0 { -r } else { r };
        self.numbers(&[t.x, t.y, t.z, r.x, r.y, r.z, r.w].map(|v| (v * 1e4).round()));
    }

    pub fn done(self) -> u64 {
        let h = (self.0 ^ (self.0 >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^ (h >> 33)
    }
}

/// Most steps it takes to let bodies sleep again.
const LULLS: usize = 8;

/// How far the length of a rotation may be from 1.
const ROUNDING: f32 = 1e-3;

/// Where a body is and how it moves, in the solver's own numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyState {
    pub translate: [f32; 3],
    /// A quaternion of length 1: x, y, z, w.
    pub rotation: [f32; 4],
    /// Metres per second, of the centre of mass.
    pub velocity: [f32; 3],
    /// Radians per second about x, y and z.
    pub spin: [f32; 3],
    /// Whether the solver had let it fall asleep.
    pub asleep: bool,
}

impl BodyState {
    /// Whether a world takes it: every number is finite and the rotation is one.
    pub fn is_sound(&self) -> bool {
        let numbers = self.translate.iter().chain(&self.rotation).chain(&self.velocity).chain(&self.spin);
        let length: f32 = self.rotation.iter().map(|v| v * v).sum();
        numbers.copied().all(f32::is_finite) && (length - 1.0).abs() <= ROUNDING
    }

    pub(super) fn pose(&self) -> Pose {
        let [x, y, z, w] = self.rotation;
        Pose::from_parts(within(self.translate), Rotation::from_xyzw(x, y, z, w))
    }
}

/// Where the point of the world stands that a body hangs from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HookState {
    pub group: usize,
    /// The number of the body in its group, from 0.
    pub body: usize,
    pub at: [f32; 3],
}

impl World {
    /// Where every body of `group` is and how it moves, in the order they were added. A body
    /// the solver switched off stands still where it was. None for a body whose place is not a
    /// number.
    pub fn states(&self, group: usize) -> Vec<Option<BodyState>> {
        let Some(g) = self.group(group) else { return Vec::new() };
        let state = |b: &Body| {
            let body = self.world.bodies.get(b.body)?;
            let (t, r) = (body.translation(), body.rotation());
            let moves = body.is_enabled() && !body.is_fixed();
            let speed = |v: Vector| if moves && v.is_finite() { [v.x, v.y, v.z] } else { [0.0; 3] };
            let state = BodyState {
                translate: [t.x, t.y, t.z],
                rotation: [r.x, r.y, r.z, r.w],
                velocity: speed(body.linvel()),
                spin: speed(body.angvel()),
                asleep: body.is_sleeping(),
            };
            state.is_sound().then_some(state)
        };
        g.bodies.iter().map(state).collect()
    }

    /// Where the points of the world stand that joints hang from.
    pub fn hooks(&self) -> Vec<HookState> {
        let hook = |link: &joint::Link| {
            let at = self.world.bodies.get(link.hook?)?.translation();
            let b = link.joint.b;
            at.is_finite().then_some(HookState { group: b.group, body: b.body, at: [at.x, at.y, at.z] })
        };
        self.links.iter().filter_map(hook).collect()
    }

    /// Adds a body to `group` as [`World::add`] does, but where `state` has it and moving as it
    /// says. Only its scale comes from `start`. A body of a group that is not dynamic stands
    /// where `start` puts it. An error also for a state that is not sound
    /// ([`BodyState::is_sound`]).
    pub fn resume(&mut self, group: usize, start: &Start, state: &BodyState) -> Result<(), String> {
        if !state.is_sound() {
            return Err("a body's state must be finite and its rotation one".into());
        }
        self.insert(group, start, Some(state))
    }

    /// A print of everything that decides whether a body at rest stays at rest, apart from the
    /// places of the dynamic bodies: the settings, the materials, what does not move on its own
    /// and where it stands, what pushes, pulls and ties the bodies.
    pub fn surroundings(&self) -> u64 {
        let mut p = Print::default();
        let s = &self.settings;
        p.numbers(&s.gravity);
        p.numbers(&[s.friction, s.bounce, s.damping, s.spin_damping]);
        p.numbers(s.floor.as_slice());
        p.word(s.plane as u64);
        for (k, g) in self.groups.iter().enumerate() {
            let Some(g) = g else { continue };
            p.word(k as u64);
            p.word(g.mode as u64);
            p.word(g.bodies.len() as u64);
            p.numbers(&[g.material.friction, g.material.bounce, g.material.density]);
            if g.mode != Mode::Dynamic {
                p.shape(&g.shape);
                for b in &g.bodies {
                    p.numbers(&b.scale);
                    if let Some(body) = self.world.bodies.get(b.body) {
                        p.pose(body.position());
                    }
                }
                continue;
            }
            p.numbers(&[g.spring.pull, g.spring.stiffness, g.spring.damping]);
            for push in &g.pushes {
                p.numbers(&push.push);
                p.numbers(&push.twist);
            }
            for (k, target) in g.targets.iter().enumerate().filter_map(|(k, t)| Some((k, (*t)?))) {
                p.word(k as u64);
                p.numbers(&[target.x, target.y, target.z]);
            }
        }
        for f in &self.fields {
            p.word(f.kind as u64);
            p.word(f.falloff as u64);
            p.numbers(&[f.strength, f.radius]);
            p.numbers(&f.position);
            p.numbers(&f.direction);
        }
        for o in self.obstacles.iter().flatten() {
            p.word(o.print);
            if let Some(body) = self.world.bodies.get(o.body) {
                p.pose(body.position());
            }
        }
        for joint in self.links.iter().map(|l| &l.joint) {
            p.word(joint.kind as u64);
            let mut anchor = |a: &Anchor| {
                p.word(a.group as u64);
                p.word(a.body as u64);
                p.numbers(&a.at);
            };
            anchor(&joint.b);
            match &joint.a {
                Hold::World(at) => p.numbers(at),
                Hold::Body(a) => anchor(a),
            }
            p.numbers(&joint.axis);
            p.numbers(&joint.turn);
            p.numbers(joint.limits.as_ref().map_or(&[], |l| l.as_slice()));
            p.numbers(&[joint.length]);
            p.word(u64::from(joint.collide));
        }
        p.done()
    }

    /// Puts the bodies that slept when their states were taken back to sleep, without moving a
    /// body: `states` has those of each dynamic group, by group. Without it a heap that was
    /// resumed settles once more. With it the heap lies on exactly as it lay until something
    /// wakes it; then bodies in it may slip, some by tens of centimetres. The solver builds on
    /// contact points, lever arms and impulses of earlier steps, and the saved poses cannot
    /// bring those back. Only for a world whose [`World::surroundings`] are what they were: a
    /// body whose support is gone would sleep on in the air.
    ///
    /// The solver wakes bodies that touch for the first time, and bodies that touch sleep
    /// together or not at all. So the bodies meet in steps too short to move them, and fall
    /// asleep in the solver's own way.
    pub fn lull(&mut self, states: &[(usize, &[Option<BodyState>])]) {
        let mut sleepers = Vec::new();
        let mut were = Vec::new();
        for (group, states) in states {
            let Some(g) = self.group(*group).filter(|g| g.mode == Mode::Dynamic) else { continue };
            for (k, b) in g.bodies.iter().enumerate() {
                let Some(body) = self.world.bodies.get(b.body) else { continue };
                were.push((b.body, *body.position(), body.linvel(), body.angvel()));
                if states.get(k).copied().flatten().is_some_and(|s| s.asleep) {
                    sleepers.push(b.body);
                }
            }
        }
        if sleepers.is_empty() {
            return;
        }
        // A joint closes what is left of its gap within one step, at any speed that takes. In
        // these steps it is to tie and not to pull.
        self.loosen(true);
        self.world.integration_parameters.dt = MIN_STEP;
        let awake = |world: &PhysicsWorld, h: RigidBodyHandle| {
            world.bodies.get(h).is_some_and(|b| b.is_enabled() && !b.is_sleeping())
        };
        for _ in 0..LULLS {
            for handle in &sleepers {
                if let Some(body) = self.world.bodies.get_mut(*handle) {
                    let activation = body.activation_mut();
                    activation.time_since_can_sleep = activation.time_until_sleep;
                }
            }
            self.world.step();
            if !sleepers.iter().any(|h| awake(&self.world, *h)) {
                break;
            }
        }
        self.loosen(false);
        for (handle, pose, speed, spin) in were {
            if awake(&self.world, handle)
                && let Some(body) = self.world.bodies.get_mut(handle)
            {
                body.set_position(pose, false);
                body.set_linvel(speed, false);
                body.set_angvel(spin, false);
            }
        }
    }

    /// Brings the dynamic `groups` that were just resumed back to what they hang on. A driven or
    /// fixed body, or a point of the world, may stand elsewhere now than it did when the states
    /// were taken. This counts as a jump: what hangs on it alone goes there with it, and
    /// nothing is pulled across the gap. Bodies of other dynamic groups stay where they are, and
    /// what is tied to them is drawn to them slowly. `stood` has the states of the bodies of driven and
    /// fixed groups, by group, `hooks` those of the points, both from when the states were
    /// taken.
    pub fn follow(&mut self, groups: &[usize], stood: &[(usize, &[Option<BodyState>])], hooks: &[HookState]) {
        if self.links.is_empty() {
            return;
        }
        self.tie();
        let mut jumps = Vec::new();
        let mut jumped = |world: &PhysicsWorld, handle: RigidBodyHandle, from: Pose| {
            let Some(to) = world.bodies.get(handle).map(|b| short(&from, *b.position())) else { return };
            let way = (to.translation - from.translation).length();
            let turned = from.rotation.dot(to.rotation) < 1.0 - 1e-6;
            if way > 1e-5 * (1.0 + from.translation.length()) || turned {
                jumps.push((handle, from, to));
            }
        };
        for (group, states) in stood {
            let Some(g) = self.group(*group).filter(|g| g.mode != Mode::Dynamic) else { continue };
            for (body, state) in g.bodies.iter().zip(*states) {
                if let Some(state) = state.filter(BodyState::is_sound) {
                    jumped(&self.world, body.body, state.pose());
                }
            }
        }
        // A body may hang from several points: the first joint of it takes the first.
        let mut points: HashMap<(usize, usize), VecDeque<[f32; 3]>> = HashMap::new();
        for hook in hooks.iter().filter(|h| h.at.iter().all(|v| v.is_finite())) {
            points.entry((hook.group, hook.body)).or_default().push_back(hook.at);
        }
        for link in &self.links {
            let Some(hook) = link.hook else { continue };
            let of = (link.joint.b.group, link.joint.b.body);
            if let Some(at) = points.get_mut(&of).and_then(VecDeque::pop_front) {
                jumped(&self.world, hook, Pose::from_translation(within(at)));
            }
        }
        let fresh = groups.iter().filter_map(|g| self.group(*g)).flat_map(|g| &g.bodies);
        let fresh = fresh.map(|b| b.body).collect();
        self.carry_some(&jumps, Some(&fresh));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn run(world: &mut World, frames: usize) {
        for _ in 0..frames {
            world.step(DT, 1);
        }
    }

    /// Boxes and balls of 0.4 m dropped in loose layers onto the floor.
    fn heap(n: usize) -> Vec<Start> {
        let side = (n as f32 / 8.0).sqrt().ceil().max(2.0) as usize;
        let place = |k: usize| {
            let (x, y, z) = (k % side, k / side % side, k / side / side);
            [
                x as f32 * 0.45 + 0.1 * (z % 3) as f32,
                y as f32 * 0.45 + 0.07 * (z % 2) as f32,
                0.3 + 0.5 * z as f32,
            ]
        };
        let turn = |k: usize| [(k * 37 % 90) as f32, (k * 53 % 90) as f32, (k * 11 % 90) as f32];
        (0..n).map(|k| Start { translate: place(k), rotate_degrees: turn(k), ..Start::default() }).collect()
    }

    fn shape(group: usize) -> Shape {
        match group {
            0 => Shape::Box { center: [0.0; 3], half: [0.2; 3] },
            _ => Shape::Sphere { center: [0.0; 3], radius: 0.2 },
        }
    }

    fn farthest(a: &World, b: &World, group: usize) -> f64 {
        let pairs = a.placements(group).into_iter().zip(b.placements(group));
        let far = |(a, b): (Placement, Placement)| {
            (0..3).map(|k| (a.translate[k] - b.translate[k]).powi(2)).sum::<f64>().sqrt()
        };
        pairs.map(far).fold(0.0, f64::max)
    }

    /// A world of `starts` shared out among a group of boxes and one of balls, resumed where the
    /// bodies of `old` are.
    fn build(starts: &[Start], old: Option<&World>) -> World {
        let mut w = World::new(Settings { damping: 0.5, spin_damping: 0.5, ..Settings::default() });
        for g in 0..2 {
            w.set_group(g, shape(g), Material::default(), Mode::Dynamic).unwrap();
            let states = old.map(|s| s.states(g)).unwrap_or_default();
            for (k, s) in starts.iter().skip(g).step_by(2).enumerate() {
                match states.get(k) {
                    Some(state) => w.resume(g, s, &state.unwrap()).unwrap(),
                    _ => w.add(g, s).unwrap(),
                }
            }
        }
        w
    }

    fn lull(world: &mut World, old: &World) {
        assert_eq!(world.surroundings(), old.surroundings());
        let (a, b) = (old.states(0), old.states(1));
        world.lull(&[(0, &a), (1, &b)]);
    }

    fn lie(world: &World) -> usize {
        (0..2).flat_map(|g| world.states(g)).filter(|s| s.unwrap().asleep).count()
    }

    /// Whether the bodies of `group` stand and are turned alike, but for rounding.
    fn unmoved(a: &World, b: &World, group: usize) -> bool {
        let pose = |w: &World, k: usize| w.states(group)[k].unwrap().pose();
        let turn = |k| pose(a, k).rotation.dot(pose(b, k).rotation).abs();
        farthest(a, b, group) < 1e-5 && (0..a.group_len(group)).all(|k| turn(k) > 1.0 - 1e-6)
    }

    #[test]
    fn a_settled_heap_lies_on_where_it_lay_and_still_reacts() {
        let starts = heap(120);
        let mut old = build(&starts, None);
        run(&mut old, 900);
        assert_eq!(lie(&old), 120);
        let mut new = build(&starts, Some(&old));
        assert_eq!((0..2).map(|g| farthest(&old, &new, g)).fold(0.0, f64::max), 0.0);
        lull(&mut new, &old);
        for _ in 0..300 {
            new.step(DT, 1);
            assert_eq!(lie(&new), 120, "nothing wakes it");
        }
        for g in 0..2 {
            assert!(unmoved(&old, &new, g), "{}", farthest(&old, &new, g));
        }
        // Woken, or never put to sleep, it may slip: the solver builds on contact points, lever arms
        // and impulses of earlier steps, which the poses do not bring back. How far depends on the
        // heap down to rounding, so on the machine as well: of 60 heaps shifted a little, 11 moved
        // by more than 0.1 m, the worst by about 0.3 m, at up to 1.4 m/s. The limits leave room above
        // that. They say that the heap does not burst apart, and not that it lies still.
        for asleep in [true, false] {
            let mut stirred = build(&starts, Some(&old));
            if asleep {
                lull(&mut stirred, &old);
                stirred.world.wake_up_all(true);
            }
            let mut most = 0.0f32;
            for _ in 0..300 {
                stirred.step(DT, 1);
                let speeds = (0..2).flat_map(|g| stirred.motions(g));
                most = speeds.map(|m| vector(m.velocity).length()).fold(most, f32::max);
            }
            let moved = farthest(&old, &stirred, 0).max(farthest(&old, &stirred, 1));
            println!("asleep before {asleep}: {moved} m, {most} m/s");
            assert!(moved < 0.5 && most < 2.0, "asleep before {asleep}: {moved} m, {most} m/s");
            // It comes to rest again.
            run(&mut stirred, 600);
            assert_eq!(lie(&stirred), 120, "asleep before {asleep}");
        }
        // Something heavy falls into it: the bodies wake and make room.
        new.set_group(2, shape(1), Material { density: 30.0, ..Material::default() }, Mode::Dynamic).unwrap();
        new.add(2, &Start { translate: [0.5, 0.5, 4.0], ..Start::default() }).unwrap();
        run(&mut new, 90);
        assert!(farthest(&old, &new, 0).max(farthest(&old, &new, 1)) > 0.1);
        assert!(new.placements(2)[0].translate[2] > 0.15, "it lies on the floor or on the heap");
    }

    #[test]
    fn a_tower_that_sleeps_on_falls_when_its_support_goes() {
        let boxes = |world: &mut World, group: usize, mode: Mode| {
            world.set_group(group, shape(0), Material::default(), mode).unwrap();
        };
        let at = |x: f32, z: f32| Start { translate: [x, 0.0, z], ..Start::default() };
        let make = |old: Option<&World>| {
            let mut w = World::new(Settings::default());
            boxes(&mut w, 0, Mode::Dynamic);
            boxes(&mut w, 1, Mode::Fixed);
            w.place(1, &[at(0.0, 3.0)], 0.0).unwrap();
            for k in 0..4 {
                let start = at(0.0, 3.4 + 0.4 * k as f32);
                match old {
                    Some(old) => w.resume(0, &start, &old.states(0)[k].unwrap()).unwrap(),
                    None => w.add(0, &start).unwrap(),
                }
            }
            w
        };
        let mut old = make(None);
        run(&mut old, 240);
        let mut new = make(Some(&old));
        new.lull(&[(0, &old.states(0))]);
        run(&mut new, 60);
        assert!(unmoved(&old, &new, 0));
        new.place(1, &[at(9.0, 3.0)], 0.5).unwrap();
        run(&mut new, 120);
        assert!(new.placements(0).iter().all(|p| p.translate[2] < 1.7), "{:?}", new.placements(0));
    }

    #[test]
    fn an_obstacle_that_stands_in_the_heap_now_flings_nobody() {
        let starts = heap(60);
        let mut old = build(&starts, None);
        run(&mut old, 600);
        // A slab on edge through the middle of the heap, and one that lies in it.
        for flat in [false, true] {
            let corner = |a: f32, b: f32| if flat { [a, b, 0.3] } else { [0.5, a, b] };
            let mut new = World::new(old.settings());
            let mesh = Obstacle {
                vertices: vec![corner(-3.0, -3.0), corner(3.0, -3.0), corner(3.0, 3.0), corner(-3.0, 3.0)],
                triangles: vec![[0, 1, 2], [0, 2, 3]],
                place: Place::default(),
            };
            new.set_obstacles(vec![mesh]).unwrap();
            for g in 0..2 {
                new.set_group(g, shape(g), Material::default(), Mode::Dynamic).unwrap();
                for (start, state) in starts.iter().skip(g).step_by(2).zip(old.states(g)) {
                    new.resume(g, start, &state.unwrap()).unwrap();
                }
            }
            assert_ne!(new.surroundings(), old.surroundings());
            let mut most = 0.0f32;
            for _ in 0..120 {
                new.step(DT, 1);
                most = most.max(fastest(&new));
            }
            println!("flat {flat}: {most} m/s");
            assert!(most < 4.0, "flat {flat}: {most} m/s");
        }
    }

    /// A chain of eight links that hangs from a point at x, or from a driven body there; resumed
    /// where the links of `old` are.
    fn chain(x: f32, driven: bool, old: Option<&World>) -> World {
        let settings = Settings { floor: None, damping: 0.1, spin_damping: 0.1, ..Settings::default() };
        let mut w = World::new(settings);
        let link = Shape::Box { center: [0.0; 3], half: [0.04, 0.04, 0.125] };
        w.set_group(0, link, Material::default(), Mode::Dynamic).unwrap();
        w.set_group(1, shape(0), Material::default(), Mode::Driven).unwrap();
        let handle = [x, if driven { 0.0 } else { 9.0 }, 5.0];
        w.add(1, &Start { translate: handle, scale: [0.1; 3], ..Start::default() }).unwrap();
        let end = |group, body, z| Anchor { group, body, at: [0.0, 0.0, z] };
        for k in 0..8 {
            // Straight out to the side, so it swings.
            let translate = [x + 0.125 + 0.25 * k as f32, 0.0, 5.0];
            let start = Start { translate, rotate_degrees: [0.0, -90.0, 0.0], ..Start::default() };
            match old {
                Some(old) => w.resume(0, &start, &old.states(0)[k].unwrap()).unwrap(),
                None => w.add(0, &start).unwrap(),
            }
        }
        let first = if driven { Hold::Body(end(1, 0, 0.0)) } else { Hold::World([x, 0.0, 5.0]) };
        let joint = |k: usize| {
            let a = if k == 0 { first } else { Hold::Body(end(0, k - 1, -0.125)) };
            Joint::new(a, end(0, k, 0.125))
        };
        w.set_joints(&(0..8).map(joint).collect::<Vec<_>>(), 0.5).unwrap();
        w
    }

    fn widest(world: &World) -> f32 {
        (0..world.joint_count()).filter_map(|k| world.joint_gap(k)).fold(0.0, f32::max)
    }

    fn fastest(world: &World) -> f32 {
        world.motions(0).iter().map(|m| vector(m.velocity).length()).fold(0.0, f32::max)
    }

    #[test]
    fn a_swinging_chain_swings_on() {
        for driven in [false, true] {
            let mut old = chain(0.0, driven, None);
            run(&mut old, 50);
            assert!(fastest(&old) > 2.0);
            let mut new = chain(0.0, driven, Some(&old));
            new.follow(&[0], &[(1, &old.states(1))], &old.hooks());
            assert_eq!(new.placements(0), old.placements(0));
            // The links have not struck each other yet, so where they are and how they move is
            // all there is to know: both take the same steps. A speed, a turn or a hold that
            // came over even slightly wrong shows here.
            for frame in 1..=60 {
                old.step(DT, 1);
                new.step(DT, 1);
                let apart = farthest(&old, &new, 0);
                assert!(apart < 1e-5, "frame {frame}: {apart}");
                assert!(widest(&new) < 0.02, "frame {frame}: {}", widest(&new));
            }
        }
    }

    /// How much the links of a chain hold per kilogram of one of them, in joules, the spin left
    /// out.
    fn energy(world: &World) -> f64 {
        let speeds = world.motions(0).into_iter().map(|m| f64::from(vector(m.velocity).length_squared()));
        let links = world.placements(0).into_iter().zip(speeds);
        links.map(|(p, squared)| 9.81 * p.translate[2] + 0.5 * squared).sum()
    }

    #[test]
    fn a_chain_whose_links_struck_each_other_swings_on() {
        let mut old = chain(0.0, false, None);
        for _ in 0..30 {
            run(&mut old, 40);
            let mut new = chain(0.0, false, Some(&old));
            new.follow(&[0], &[], &old.hooks());
            assert_eq!(new.states(0), old.states(0), "places, turns and speeds to the last bit");
            let before = energy(&old);
            old.step(DT, 1);
            new.step(DT, 1);
            // The two may take the joints in another order now. Either puts a link where its
            // joints want it but for the gap it leaves in each, so the two are apart by the gaps
            // of both at most, added up along the chain: some millimetres, and a tenth of that
            // as a rule. A link that hung elsewhere or flew off shows as more.
            let gaps = f64::from(widest(&old) + widest(&new)) * new.len() as f64;
            let apart = farthest(&old, &new, 0);
            assert!(apart <= gaps, "{apart} m apart with gaps of {gaps} m");
            // Later the two are different swings, and what holds for every swing is left to
            // ask: the chain stays in one piece and nothing drives it.
            for frame in 1..=60 {
                new.step(DT, 1);
                assert!(widest(&new) < 0.02, "frame {frame}: {}", widest(&new));
                assert!(energy(&new) < before * 1.01, "frame {frame}: {before} grew to {}", energy(&new));
            }
        }
    }

    #[test]
    fn a_chain_at_rest_sleeps_on() {
        for driven in [false, true] {
            let mut old = chain(0.0, driven, None);
            old.apply(Settings { damping: 5.0, spin_damping: 5.0, ..old.settings() });
            run(&mut old, 2400);
            assert!(old.states(0).iter().all(|s| s.unwrap().asleep));
            let mut new = chain(0.0, driven, Some(&old));
            new.apply(old.settings());
            let states = old.states(0);
            new.follow(&[0], &[(1, &old.states(1))], &old.hooks());
            assert_eq!(new.surroundings(), old.surroundings());
            new.lull(&[(0, &states)]);
            run(&mut new, 120);
            assert!(unmoved(&old, &new, 0), "{}", farthest(&old, &new, 0));
            assert!(new.states(0).iter().all(|s| s.unwrap().asleep));
        }
    }

    #[test]
    fn what_hangs_goes_along_when_its_hold_stands_elsewhere() {
        for driven in [false, true] {
            for way in [0.3f32, 4.0] {
                let mut old = chain(0.0, driven, None);
                run(&mut old, 50);
                let before = old.placements(0);
                let speed = fastest(&old);
                let mut new = chain(way, driven, Some(&old));
                new.follow(&[0], &[(1, &old.states(1))], &old.hooks());
                for (a, b) in new.placements(0).iter().zip(&before) {
                    let off = a.translate[0] - b.translate[0] - f64::from(way);
                    assert!(off.abs() < 1e-4 && (a.translate[2] - b.translate[2]).abs() < 1e-4);
                }
                let mut most = 0.0f32;
                for _ in 0..30 {
                    old.step(DT, 1);
                    new.step(DT, 1);
                    most = most.max(fastest(&new) - fastest(&old));
                }
                assert!(most < 0.3, "moved by {way}: {most} m/s faster than {speed}");
            }
        }
    }

    #[test]
    fn the_surroundings_tell_what_would_wake_a_heap() {
        let make = |change: usize| {
            let gravity = [0.0, 0.0, if change == 1 { 9.81 } else { -9.81 }];
            let floor = (change != 2).then_some(0.0);
            let mut w = World::new(Settings { gravity, floor, ..Settings::default() });
            w.set_group(0, shape(0), Material::default(), Mode::Dynamic).unwrap();
            w.add(0, &Start::default()).unwrap();
            let mode = if change == 3 { Mode::Driven } else { Mode::Fixed };
            w.set_group(1, shape(0), Material::default(), mode).unwrap();
            let x = if change == 4 { 3.01 } else { 3.0 };
            w.add(1, &Start { translate: [x, 0.0, 1.0], ..Start::default() }).unwrap();
            let height = if change == 5 { 1.1 } else { 1.0 };
            let mesh = Obstacle {
                vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, height]],
                triangles: vec![[0, 1, 2]],
                place: Place {
                    translate: [0.0, if change == 6 { 5.0 } else { 4.0 }, 0.0],
                    ..Place::default()
                },
            };
            w.set_obstacles(vec![mesh]).unwrap();
            let b = Anchor { group: 0, body: 0, at: [0.0; 3] };
            let length = if change == 7 { 2.0 } else { 1.0 };
            w.set_joints(&[Joint { length, ..Joint::new(Hold::World([0.0; 3]), b) }], 0.5).unwrap();
            let target = (change != 8).then_some([0.0, 0.0, 3.0]);
            w.set_targets(0, &[target], Spring::default());
            let wind = Field { strength: if change == 9 { 2.0 } else { 1.0 }, ..Field::default() };
            w.set_fields(&[wind]).unwrap();
            w.set_pushes(0, &[Push { push: [if change == 10 { 1.0 } else { 0.0 }; 3], ..Push::default() }]);
            w
        };
        let same = make(0);
        assert_eq!(same.surroundings(), make(0).surroundings());
        for change in 1..=10 {
            assert_ne!(same.surroundings(), make(change).surroundings(), "change {change}");
        }
        // The places of the dynamic bodies do not count, nor how a driven body came to its own.
        let mut moved = make(3);
        for x in [3.1, 2.9, 3.0] {
            let row =
                Start { translate: [x, 0.0, 1.0], rotate_degrees: [0.0, 0.0, 360.0], ..Start::default() };
            moved.place(1, &[row], 0.5).unwrap();
            moved.step(DT, 2);
        }
        assert_eq!(moved.surroundings(), make(3).surroundings());
    }

    #[test]
    fn states_no_body_can_be_in_are_errors() {
        let mut w = World::new(Settings::default());
        w.set_group(0, shape(0), Material::default(), Mode::Dynamic).unwrap();
        let good = BodyState {
            translate: [0.0, 0.0, 1.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            velocity: [0.0; 3],
            spin: [0.0; 3],
            asleep: false,
        };
        for bad in [
            BodyState { translate: [f32::NAN, 0.0, 0.0], ..good },
            BodyState { rotation: [0.0; 4], ..good },
            BodyState { rotation: [1.0; 4], ..good },
            BodyState { velocity: [0.0, f32::INFINITY, 0.0], ..good },
            BodyState { spin: [f32::NAN; 3], ..good },
        ] {
            assert!(w.resume(0, &Start::default(), &bad).is_err(), "{bad:?}");
        }
        assert!(w.is_empty());
        // Finite and beyond the limits: brought within them.
        let wild =
            BodyState { translate: [f32::MAX; 3], velocity: [f32::MAX; 3], spin: [f32::MIN; 3], ..good };
        w.resume(0, &Start::default(), &wild).unwrap();
        w.resume(0, &Start::default(), &BodyState { asleep: true, ..good }).unwrap();
        w.follow(
            &[0, 9],
            &[(0, &[None]), (7, &[Some(wild)])],
            &[HookState { group: 9, body: 9, at: [f32::NAN; 3] }],
        );
        w.lull(&[(0, &[None, Some(good), None]), (7, &[Some(wild)]), (0, &w.states(0))]);
        run(&mut w, 60);
        assert_eq!(w.disabled(), 0);
        assert!(w.states(0).iter().all(Option::is_some) && w.states(3).is_empty());
        // A body the solver switched off stands still where it was.
        let handle = w.groups[0].as_ref().unwrap().bodies[1].body;
        w.world.bodies.get_mut(handle).unwrap().set_linvel(Vector::NAN, true);
        w.step(DT, 1);
        assert_eq!(w.disabled(), 1);
        let state = w.states(0)[1].unwrap();
        assert!(state.velocity == [0.0; 3] && state.translate[2] > 0.0, "{state:?}");
    }

    #[test]
    fn in_a_plane_a_resumed_body_stays_in_it() {
        let state = BodyState {
            translate: [1.0, 0.3, 2.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            velocity: [1.0; 3],
            spin: [1.0; 3],
            asleep: false,
        };
        let mut w = World::new(Settings { plane: Plane::Xz, ..Settings::default() });
        w.set_group(0, shape(0), Material::default(), Mode::Dynamic).unwrap();
        w.resume(0, &Start::default(), &state).unwrap();
        run(&mut w, 30);
        let now = w.states(0)[0].unwrap();
        assert_eq!(now.translate[1], 0.3);
        assert!(now.translate[0] > 1.4 && now.rotation[0].abs() < 1e-5 && now.rotation[1] > 0.1, "{now:?}");
    }
}
