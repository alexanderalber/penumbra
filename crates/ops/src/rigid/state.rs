//! What the solver hands to the state snapshots, so that the bodies go on after a restart: per
//! group a print of what its bodies start from, and where each body is and how it moves.
//!
//! A snapshot outlives the process, so a group is known by its content ([`print_of`]) and by the
//! number of its `bodies` input. A group with the same content goes on, one that was changed
//! meanwhile starts over. Joints and contacts are not kept: they follow from the inputs and from
//! where the bodies are.
//!
//! The bytes are read back from a file, so everything in them is checked: version, counts
//! against the length before anything is allocated, every flag, every number, every rotation.
//! Bytes with a fault in them are refused as a whole, and the node says so: a body left out on
//! its own would start over among the others, and nobody would know why.

use penumbra_physics::{BodyState, HookState, MAX_BODIES, MAX_GROUPS, MAX_JOINTS, Mode, Print};

use super::group::Bodies;
use penumbra_graph::MAX_RUN;

const MAGIC: &[u8; 4] = b"PNRB";
const VERSION: u32 = 1;

/// Bytes of a group before its bodies, of a body and of a hook.
const GROUP: usize = 16;
const BODY: usize = 56;
const HOOK: usize = 20;

/// Most bodies a snapshot holds: those of a full world, and as many that still wait for their
/// groups.
const MOST_BODIES: usize = 2 * MAX_BODIES;
const MOST_GROUPS: usize = 2 * MAX_GROUPS;

/// A body's flags.
const ASLEEP: u32 = 1;
const KNOWN: u32 = 2;

/// How long the bodies of a group wait while their input shows another group, in seconds of
/// show time. A model or a table may take a moment to become what it was.
const PATIENCE: f64 = 10.0;

/// The bodies of one group.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// The number of the `bodies` input the group came in by.
    pub input: usize,
    /// What its bodies start from ([`print_of`]).
    pub print: u64,
    /// Whether the solver moves the bodies. Of the others only the places are of use, for what
    /// hangs on them.
    pub dynamic: bool,
    /// By row. None for a body that starts at its row.
    pub bodies: Vec<Option<BodyState>>,
    /// How long it has waited, in seconds.
    waited: f64,
}

impl Group {
    pub fn new(input: usize, print: u64, dynamic: bool, bodies: Vec<Option<BodyState>>) -> Self {
        Self { input, print, dynamic, bodies, waited: 0.0 }
    }
}

/// Everything a snapshot holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    /// [`penumbra_physics::World::surroundings`] when the snapshot was taken.
    pub surroundings: u64,
    pub groups: Vec<Group>,
    pub hooks: Vec<HookState>,
    /// The inputs whose groups have come back from here since. Not part of a snapshot.
    pub back: Vec<usize>,
}

/// Tells what the bodies of a group start from: who moves them, the shape they collide as, and
/// for a dynamic group its rows. The same content has the same print in every run.
pub fn print_of(bodies: &Bodies) -> u64 {
    let mut p = Print::default();
    p.word(bodies.mode as u64);
    p.shape(&bodies.shape);
    if bodies.mode == Mode::Dynamic {
        p.word(bodies.starts.len() as u64);
        for s in &bodies.starts {
            for part in [s.translate, s.rotate_degrees, s.scale, s.velocity, s.spin] {
                p.numbers(&part);
            }
        }
    }
    p.done()
}

impl Saved {
    /// For each dynamic group of `now` (input and print) the number of the group here whose
    /// bodies it takes over. A group wired to another input than before is found by its print.
    pub fn matches(&self, now: &[(usize, u64)]) -> Vec<(usize, usize)> {
        self.pairs(now, true, &[(true, true), (false, true)])
    }

    /// The same for the driven and fixed groups of `now`, whose bodies tell where they stood. One
    /// whose shape changed on the same input is still the same hold.
    pub fn held(&self, now: &[(usize, u64)]) -> Vec<(usize, usize)> {
        self.pairs(now, false, &[(true, true), (false, true), (true, false)])
    }

    /// Pairs each group of `now` with one here that is not taken yet. `rounds` says, one after
    /// the other, whether the input and whether the print must be the same.
    fn pairs(&self, now: &[(usize, u64)], dynamic: bool, rounds: &[(bool, bool)]) -> Vec<(usize, usize)> {
        let mut found: Vec<(usize, usize)> = Vec::new();
        for (same_input, same_print) in rounds {
            for (input, print) in now {
                if found.iter().any(|(i, _)| i == input) {
                    continue;
                }
                let fits = |(k, g): &(usize, &Group)| {
                    g.dynamic == dynamic
                        && (!same_print || g.print == *print)
                        && (!same_input || g.input == *input)
                        && !found.iter().any(|(_, taken)| taken == k)
                };
                if let Some((k, _)) = self.groups.iter().enumerate().find(fits) {
                    found.push((*input, k));
                }
            }
        }
        found
    }

    /// The points of the world that bodies of the groups `resumed` hung from (the input of each
    /// now, and its number here), by the input the group is on now. Of two groups kept for one
    /// input, the one that was still waited for comes second and hung from nothing.
    pub fn hooks_of(&self, resumed: &[(usize, usize)]) -> Vec<HookState> {
        let now = |h: &HookState| {
            let then = self.groups.iter().position(|g| g.input == h.group)?;
            let (group, _) = *resumed.iter().find(|(_, k)| *k == then)?;
            Some(HookState { group, ..*h })
        };
        self.hooks.iter().filter_map(now).collect()
    }

    /// Drops the groups `taken`, and those that have waited long enough: `seconds` have passed
    /// since the last call. A group whose input failed waits on without end (`failed`), one
    /// whose input is not wired goes at once (`wired`). Returns whether any bodies still wait.
    pub fn wait(
        &mut self,
        taken: &[usize],
        seconds: f64,
        failed: &[usize],
        wired: impl Fn(usize) -> bool,
    ) -> bool {
        let mut k = 0;
        self.groups.retain_mut(|g| {
            let gone = taken.contains(&k);
            k += 1;
            if !failed.contains(&g.input) {
                g.waited += seconds;
            }
            !gone && wired(g.input) && (!g.dynamic || g.waited <= PATIENCE)
        });
        self.groups.iter().any(|g| g.dynamic)
    }

    /// Adds the groups of `waiting` that are not in here, as far as there is room.
    pub fn add_waiting(&mut self, waiting: &Saved) {
        for g in waiting.groups.iter().filter(|g| g.dynamic) {
            let known = self.groups.iter().any(|h| (h.input, h.print) == (g.input, g.print));
            let count: usize = self.groups.iter().map(|g| g.bodies.len()).sum();
            if !known && self.groups.len() < MOST_GROUPS && count + g.bodies.len() <= MOST_BODIES {
                self.groups.push(g.clone());
            }
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let count: usize = self.groups.iter().map(|g| g.bodies.len()).sum();
        let mut out =
            Vec::with_capacity(24 + self.groups.len() * GROUP + count * BODY + self.hooks.len() * HOOK);
        // `as`: counts and numbers below the limits above.
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.surroundings.to_le_bytes());
        out.extend_from_slice(&(self.groups.len() as u32).to_le_bytes());
        out.extend_from_slice(&(self.hooks.len() as u32).to_le_bytes());
        let numbers = |out: &mut Vec<u8>, v: &[f32]| v.iter().for_each(|v| out.extend(v.to_le_bytes()));
        for g in &self.groups {
            out.extend_from_slice(&g.print.to_le_bytes());
            out.extend_from_slice(&(g.input as u16).to_le_bytes());
            out.extend_from_slice(&u16::from(g.dynamic).to_le_bytes());
            out.extend_from_slice(&(g.bodies.len() as u32).to_le_bytes());
            for body in &g.bodies {
                let Some(b) = body else {
                    out.extend_from_slice(&[0; BODY]);
                    continue;
                };
                let flags = KNOWN | if b.asleep { ASLEEP } else { 0 };
                out.extend_from_slice(&flags.to_le_bytes());
                for part in [&b.translate[..], &b.rotation, &b.velocity, &b.spin] {
                    numbers(&mut out, part);
                }
            }
        }
        for h in &self.hooks {
            out.extend_from_slice(&(h.group as u32).to_le_bytes());
            out.extend_from_slice(&(h.body as u32).to_le_bytes());
            numbers(&mut out, &h.at);
        }
        out
    }

    /// Reads what [`Saved::encode`] wrote, or says why the bytes are something else.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut r = Reader(bytes);
        if r.take::<4>()? != *MAGIC {
            return Err("the kept bodies are in no format known here".into());
        }
        let version = r.u32()?;
        if version != VERSION {
            return Err(format!("the kept bodies have format version {version}; this build reads {VERSION}"));
        }
        let surroundings = r.u64()?;
        let (groups, hooks) = (r.count(GROUP, MOST_GROUPS)?, r.count(HOOK, MAX_JOINTS)?);
        let mut out = Self { surroundings, ..Self::default() };
        let mut room = MOST_BODIES;
        for _ in 0..groups {
            let print = r.u64()?;
            let input = usize::from(r.u16()?);
            let dynamic = match r.u16()? {
                0 => false,
                1 => true,
                _ => return Err("a kept group is of no kind".into()),
            };
            let count = r.count(BODY, room)?;
            room -= count;
            let mut bodies = Vec::with_capacity(count);
            for _ in 0..count {
                // A body that starts at its row is all zeros.
                let blank = r.0.get(..BODY).is_some_and(|b| b.iter().all(|v| *v == 0));
                let flags = r.u32()?;
                let state = BodyState {
                    translate: r.numbers()?,
                    rotation: r.numbers()?,
                    velocity: r.numbers()?,
                    spin: r.numbers()?,
                    asleep: flags & ASLEEP != 0,
                };
                let known = flags & KNOWN != 0;
                if flags & !(KNOWN | ASLEEP) != 0 || !(known || blank) {
                    return Err(format!("body {} of a kept group has flags of no kind", bodies.len() + 1));
                }
                if known && !state.is_sound() {
                    return Err(format!("body {} of a kept group is nowhere", bodies.len() + 1));
                }
                bodies.push(known.then_some(state));
            }
            let twice = out.groups.iter().any(|g| (g.input, g.print) == (input, print));
            if input >= MAX_RUN || twice {
                return Err(format!("a kept group on `bodies{input}` is one too many"));
            }
            out.groups.push(Group::new(input, print, dynamic, bodies));
        }
        for _ in 0..hooks {
            // `as`: a number beyond every group and body names none.
            let (group, body) = (r.u32()? as usize, r.u32()? as usize);
            out.hooks.push(HookState { group, body, at: r.numbers()? });
        }
        if !r.0.is_empty() {
            return Err(format!("the kept bodies end {} bytes early", r.0.len()));
        }
        Ok(out)
    }
}

/// The bytes not read yet.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let (head, rest) = self.0.split_first_chunk().ok_or("the kept bodies are cut short")?;
        self.0 = rest;
        Ok(*head)
    }

    fn u16(&mut self) -> Result<u16, String> {
        self.take().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.take().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, String> {
        self.take().map(u64::from_le_bytes)
    }

    fn numbers<const N: usize>(&mut self) -> Result<[f32; N], String> {
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.take().map(f32::from_le_bytes)?;
        }
        Ok(out)
    }

    /// A count of things of `size` bytes each, at most `most`, that the bytes left can hold.
    fn count(&mut self, size: usize, most: usize) -> Result<usize, String> {
        let n = usize::try_from(self.u32()?).unwrap_or(usize::MAX);
        if n > most {
            return Err(format!("the kept bodies name {n} of what there are {most} at most"));
        }
        if n.saturating_mul(size) > self.0.len() {
            return Err("the kept bodies are cut short".into());
        }
        Ok(n)
    }
}
