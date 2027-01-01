//! Node types: what a node declares and how it cooks.

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Weak};

use penumbra_core::{Condition, Error, Name, ParamKind, ParamSpec, Value};
use serde::{Deserialize, Serialize};

use crate::cook::{CookContext, InputChoice};
use crate::job::JobStatus;
use crate::network::NodeDef;

/// The family of data flowing along a connection. An output connects only to an input of the same
/// kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataKind {
    Tex,
    Chan,
    Table,
    Geo,
    /// A material, put on geometry by `geo.assign_material`.
    Mat,
    /// Lights for a render.
    Light,
    /// One camera: where it is, where it looks, its lens (`view.camera`).
    View,
    /// Sound: a gapless stream of samples, carried as `penumbra_core::Chans` (named channels
    /// sharing one sample rate). A `chan` output is read by its last sample, the value now; an
    /// audio output is a block that continues the block before it, so every sample counts.
    ///
    /// The block contract:
    ///
    /// - A generator on the show clock (`audio.oscillator`) at `r` samples per second, cooked
    ///   at show tick `now` after tick `prev`, outputs the samples from `round(prev * r)` up
    ///   to, not including, `round(now * r)`, counted from tick 0 in integer arithmetic. So
    ///   consecutive blocks join without a gap or an overlap, and the sum of their lengths
    ///   never drifts from the elapsed time: 800 samples per frame at 48 kHz and 60 fps; a rate
    ///   that does not divide evenly by the frame rate alternates the block lengths (735 and
    ///   736 at 44.1 kHz and 60 fps).
    /// - After skipped frames, a generator outputs one block for all the ticks that elapsed,
    ///   up to half a second. After a longer gap, a seek backwards or its first cook, it outputs
    ///   one frame's worth and starts over there.
    /// - A recook at the same tick (a param changed while the show is paused) replaces that
    ///   frame's block: the same samples counted, computed again. A consumer that queues blocks
    ///   takes one per advance of the show tick.
    /// - A source on a device clock (`audio.device_in`, an NDI source's audio) outputs what
    ///   arrived since its last cook, whatever its length, and hands the same result on
    ///   (`Data::same`) while nothing new came.
    /// - `audio.mix` converts inputs at other sample rates to its own and queues those not in
    ///   step with its first input. The `out.audio` nodes on one device must share one rate.
    Audio,
    /// A volume: a grid of cells filling a box in space, as a 3D simulation makes it
    /// (`vol.smoke`) and a ray-march draws it (`tex.render_volume`).
    Vol,
    /// One group of rigid bodies: where each starts, the model they are drawn as, what they
    /// collide as and what they are made of (`physics.bodies`), for a solver to move
    /// (`physics.rigid_bodies`).
    Bodies,
    /// Points on the GPU: a list of attributes (position, colour, scale, ...) with an element per
    /// point (`pts.generate`), drawn through `geo.from_pts`.
    Pts,
}

/// One cooked output. The payload type belongs to the crate that implements the family (a GPU
/// texture handle lives in `gpu`, which this crate does not know), so it is type-erased here;
/// cloning is an `Arc` clone.
#[derive(Clone)]
pub struct Data {
    kind: DataKind,
    value: Arc<dyn Any + Send + Sync>,
}

impl Data {
    pub fn new<T: Any + Send + Sync>(kind: DataKind, value: T) -> Self {
        Self::shared(kind, Arc::new(value))
    }

    /// A value another thread made ready, without a copy.
    pub fn shared<T: Any + Send + Sync>(kind: DataKind, value: Arc<T>) -> Self {
        Self { kind, value }
    }

    pub fn kind(&self) -> DataKind {
        self.kind
    }

    pub fn get<T: Any>(&self) -> Option<&T> {
        self.value.downcast_ref()
    }

    /// What a lazy output ([`NodeDesc::lazy_output`]) holds while nothing reads it: of the
    /// declared kind, but with no value ([`Data::get`] gives `None`).
    pub fn skipped(kind: DataKind) -> Self {
        Self::new(kind, Skipped)
    }

    /// Whether this is a [`Data::skipped`] placeholder.
    pub fn is_skipped(&self) -> bool {
        self.value.is::<Skipped>()
    }

    /// Whether both are the same cooked result (not merely equal).
    pub fn same(&self, other: &Data) -> bool {
        Arc::ptr_eq(&self.value, &other.value)
    }

    /// The address of the cooked result, to tell later whether a node still holds the same one
    /// without keeping it alive. Equal for [`Data::same`] results; a result dropped meanwhile
    /// may share it with a new one, which [`Data::key`] rules out.
    pub fn address(&self) -> usize {
        Arc::as_ptr(&self.value).cast::<()>() as usize
    }

    /// Names the cooked result without keeping it alive, to tell later whether a node still holds the
    /// same one.
    pub fn key(&self) -> DataKey {
        DataKey(Arc::downgrade(&self.value))
    }
}

/// A cooked result named without holding it ([`Data::key`]).
#[derive(Clone)]
pub struct DataKey(Weak<dyn Any + Send + Sync>);

impl DataKey {
    /// Whether this names `data`. The weak reference keeps the allocation, so no other result can come
    /// to live at the same address.
    pub fn is(&self, data: &Data) -> bool {
        std::ptr::addr_eq(self.0.as_ptr(), Arc::as_ptr(&data.value))
    }
}

/// The value of [`Data::skipped`].
struct Skipped;

impl fmt::Debug for Data {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Data({:?})", self.kind)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InputSpec {
    pub name: String,
    pub kind: DataKind,
    pub doc: String,
    /// The input sees what its source held before this frame's cook: it is no dependency, the
    /// source may lie downstream, and a wire into it may close a loop (tex.feedback's
    /// `previous`).
    pub previous: bool,
    /// A `chan` input the node's choice of inputs reads ([`InputChooser`]): it cooks before the
    /// choice and is always needed (`tex.sequence`'s `sequence`).
    pub steers: bool,
}

impl InputSpec {
    pub fn new(name: &str, kind: DataKind) -> Self {
        Self { name: name.to_string(), kind, doc: String::new(), previous: false, steers: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OutputSpec {
    pub name: String,
    pub kind: DataKind,
    /// What the output holds, for the reference and the editor's port tooltip; worth writing
    /// for every output of a node with several.
    pub doc: String,
    /// Made only while something reads it ([`NodeDesc::lazy_output`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lazy: bool,
}

impl OutputSpec {
    pub fn new(name: &str, kind: DataKind) -> Self {
        Self { name: name.to_string(), kind, doc: String::new(), lazy: false }
    }
}

/// Most inputs a run may have ([`NodeDesc::input_run`]).
pub const MAX_RUN: usize = 64;

/// Whether `mask` ([`Operator::reads_inputs`]) has input `index`.
pub fn reads(mask: u64, index: usize) -> bool {
    index < 64 && (mask >> index) & 1 == 1
}

/// Whether `mask` ([`Operator::writes_outputs`]) has output `index`.
pub fn writes(mask: u64, index: usize) -> bool {
    reads(mask, index)
}

/// A run of inputs of one kind, `prefix0`, `prefix1`, ... ([`NodeDesc::input_run`]): a node that
/// takes any number of them, such as the layers of a composite. Every slot is declared, so names
/// and indices work as for any input; only what is shown follows the wiring
/// ([`NodeDesc::shown_inputs`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InputRun {
    pub prefix: String,
    pub kind: DataKind,
    /// The index of `prefix0` among the node's inputs.
    pub first: usize,
    pub len: usize,
    /// Slots shown on a node with nothing wired into the run.
    pub shown: usize,
}

impl InputRun {
    pub fn contains(&self, index: usize) -> bool {
        (self.first..self.first + self.len).contains(&index)
    }
}

/// A run of outputs of one kind ([`NodeDesc::output_run`]): `name`, `name1`, `name2`, ... The
/// node makes some of them ([`Operator::writes_outputs`]); a node shows those and the wired
/// ones ([`NodeDesc::shown_outputs`]). Every slot is declared, so names and indices work as for
/// any output.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OutputRun {
    pub kind: DataKind,
    /// The index of the run's first output among the node's outputs.
    pub first: usize,
    pub len: usize,
}

impl OutputRun {
    pub fn contains(&self, index: usize) -> bool {
        (self.first..self.first + self.len).contains(&index)
    }
}

/// One line of a node type's input list as the reference and `node.kinds` show it: a run is one
/// line.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ListedInput {
    /// The input's name, or for a run its first and last name (`in0 .. in63`).
    pub name: String,
    pub kind: DataKind,
    pub doc: String,
    /// For a run: how many slots it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<usize>,
    /// [`InputSpec::previous`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub previous: bool,
}

/// What a node does at the edge of a component: an input node is fed from outside the component and
/// shows as an input of it; an output node is read from outside and shows as an output of it. Both
/// pass their one input on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PortRole {
    In,
    Out,
}

/// A block of its family a node type is listed in, after the family's common types: the add
/// dialog gives each block columns of its own under a heading, and `node.kinds` reports it, so
/// the control channel sees the same groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Block {
    /// Live pictures and channels from outside: cameras, other programs, controllers, the
    /// network. Files are not in it: a file is part of the project, an input comes and goes.
    #[serde(rename = "inputs")]
    In,
    /// The steps of a structured-light scan and what draws on its result. Placed by the scan
    /// commands far more often than by hand, so they stay out of the way of the common types.
    #[serde(rename = "scan and shapes")]
    ScanAndShapes,
}

impl Block {
    /// The blocks in the order they follow the common types.
    pub const ALL: [Block; 2] = [Block::In, Block::ScanAndShapes];

    /// The heading over the block, as `node.kinds` names it.
    pub fn heading(self) -> &'static str {
        match self {
            Block::In => "inputs",
            Block::ScanAndShapes => "scan and shapes",
        }
    }
}

/// Everything a node type declares about itself. Owned data rather than `&'static`, because
/// some node types (the shader node) derive their parameters from a file.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NodeDesc {
    /// `family.name`, e.g. `tex.noise`. This is what the project file stores.
    pub kind: String,
    pub summary: String,
    pub params: Vec<ParamSpec>,
    pub inputs: Vec<InputSpec>,
    /// Empty for sinks (`out` family).
    pub outputs: Vec<OutputSpec>,
    /// Reads the show clock, so it recooks whenever time moves. A node that reads the clock
    /// without declaring it gets a warning (see [`CookContext::time`]); dirty tracking depends on
    /// the declaration being right.
    pub time_dependent: bool,
    /// May hold child nodes (a component).
    pub container: bool,
    /// An input or output of the component it sits in ([`PortRole`]).
    pub port: Option<PortRole>,
    /// The block of its family it is listed in ([`Block`]); none for the common types.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<Block>,
    /// Accepts parameters beyond `params`, declared per instance at cook time (the shader node
    /// reads them from its file, [`Operator::params`]). Such values are only checked for being
    /// finite when set; the operator checks them against its own declaration.
    pub extra_params: bool,
    /// Holds what earlier cooks made beyond its params: a feedback loop's frame, a cache's or a
    /// time machine's frames, a learned background, a running sum. `node.reset` starts such a
    /// node over ([`Cooker::reset`](crate::Cooker::reset)), and the editor offers a reset button.
    pub stateful: bool,
    /// Its first output's channels usually carry many samples each (a trail, an audio block):
    /// the editor gives it a taller body with a plot.
    pub sampled: bool,
    /// Cooked in every pass, whether anything reads it or not, so it sees every change of its
    /// params and bound channels as it happens: a clock that starts over when its `run` turns
    /// on must see `run` turn off while its picture is not shown. Only for cheap nodes; what
    /// its bindings and inputs need cooks with it.
    pub eager: bool,
    /// A text or choice param bound to it without naming a channel or a cell reads the first cell
    /// of its first `table` output, not its channel: a dropdown hands out its entry's name, so a
    /// choice follows it by name whatever the order of its own entries. A number param still
    /// reads the channel.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub binds_by_name: bool,
    /// The runs among `inputs` ([`InputRun`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<InputRun>,
    /// The runs among `outputs` ([`OutputRun`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub output_runs: Vec<OutputRun>,
    /// Inputs that had another name: (old, new). Files written before the rename still load
    /// ([`NodeDesc::input_index`]); they are written with the new name.
    #[serde(skip)]
    pub renamed_inputs: Vec<(String, String)>,
}

impl NodeDesc {
    pub fn new(kind: &str, summary: &str) -> Self {
        Self {
            kind: kind.to_string(),
            summary: summary.to_string(),
            params: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            time_dependent: false,
            container: false,
            port: None,
            block: None,
            extra_params: false,
            stateful: false,
            sampled: false,
            eager: false,
            binds_by_name: false,
            runs: Vec::new(),
            output_runs: Vec::new(),
            renamed_inputs: Vec::new(),
        }
    }

    pub fn param(mut self, spec: ParamSpec) -> Self {
        self.params.push(spec);
        self
    }

    pub fn input(mut self, name: &str, kind: DataKind) -> Self {
        self.inputs.push(InputSpec::new(name, kind));
        self
    }

    /// A run of [`MAX_RUN`] inputs of `kind` called `prefix0`, `prefix1`, ..., of which a node
    /// shows the wired ones and one free slot, at least `shown` ([`InputRun`]). `doc` describes
    /// the run as a whole.
    pub fn input_run(self, prefix: &str, kind: DataKind, shown: usize, doc: &str) -> Self {
        self.input_run_of(prefix, kind, MAX_RUN, shown, doc)
    }

    /// [`NodeDesc::input_run`] of `len` slots (1 to [`MAX_RUN`]), for a node with a param per
    /// slot, such as a mixer's gain per input.
    pub fn input_run_of(mut self, prefix: &str, kind: DataKind, len: usize, shown: usize, doc: &str) -> Self {
        let len = len.clamp(1, MAX_RUN);
        let first = self.inputs.len();
        for i in 0..len {
            let spec = InputSpec { doc: doc.to_string(), ..InputSpec::new(&format!("{prefix}{i}"), kind) };
            self.inputs.push(spec);
        }
        self.runs.push(InputRun { prefix: prefix.to_string(), kind, first, len, shown: shown.clamp(1, len) });
        self
    }

    /// Files that name input `old` mean `new`, declared before.
    pub fn renamed_input(mut self, old: &str, new: &str) -> Self {
        self.renamed_inputs.push((old.to_string(), new.to_string()));
        self
    }

    /// The index of the input called `name`, or of the input it was renamed to.
    pub fn input_index(&self, name: &str) -> Option<usize> {
        let find = |n: &str| self.inputs.iter().position(|i| i.name == n);
        find(name).or_else(|| {
            let (_, new) = self.renamed_inputs.iter().find(|(old, _)| old == name)?;
            find(new)
        })
    }

    /// The run input `index` belongs to.
    pub fn run_of(&self, index: usize) -> Option<&InputRun> {
        self.runs.iter().find(|r| r.contains(index))
    }

    /// The inputs a node of this type shows, given which are wired: every input outside a run;
    /// of a run its slots up to the last wired one and one free slot after it, at least the
    /// run's `shown`. A gap stays shown, since the order of a run counts (a composite's layers,
    /// a switch's index).
    pub fn shown_inputs(&self, wired: impl Fn(usize) -> bool) -> Vec<usize> {
        let mut shown = Vec::with_capacity(self.inputs.len().min(16));
        let mut i = 0;
        while i < self.inputs.len() {
            match self.run_of(i) {
                Some(run) => {
                    let used = (0..run.len).rev().find(|k| wired(run.first + k)).map_or(0, |k| k + 2);
                    let n = used.max(run.shown).min(run.len);
                    shown.extend(run.first..run.first + n);
                    i = run.first + run.len;
                }
                None => {
                    shown.push(i);
                    i += 1;
                }
            }
        }
        shown
    }

    /// The input a wire of `kind` goes to when no input is named: the first of that kind, or
    /// when that is wired and part of a run, the first free slot of the run.
    pub fn free_input(&self, kind: DataKind, wired: impl Fn(usize) -> bool) -> Option<usize> {
        let first = self.inputs.iter().position(|i| i.kind == kind)?;
        if !wired(first) {
            return Some(first);
        }
        match self.run_of(first) {
            Some(run) => (run.first..run.first + run.len).find(|i| !wired(*i)).or(Some(first)),
            None => Some(first),
        }
    }

    /// The input list with each run as one line ([`ListedInput`]).
    pub fn listed_inputs(&self) -> Vec<ListedInput> {
        let mut list = Vec::new();
        let mut i = 0;
        while let Some(spec) = self.inputs.get(i) {
            match self.run_of(i) {
                Some(run) => {
                    let last = self.inputs.get(run.first + run.len - 1).map_or("", |s| s.name.as_str());
                    list.push(ListedInput {
                        name: format!("{} .. {last}", spec.name),
                        kind: run.kind,
                        doc: spec.doc.clone(),
                        run: Some(run.len),
                        previous: false,
                    });
                    i = run.first + run.len;
                }
                None => {
                    list.push(ListedInput {
                        name: spec.name.clone(),
                        kind: spec.kind,
                        doc: spec.doc.clone(),
                        run: None,
                        previous: spec.previous,
                    });
                    i += 1;
                }
            }
        }
        list
    }

    /// The input names for an error message, a run as its first and last name.
    pub fn input_names(&self) -> String {
        self.listed_inputs().into_iter().map(|l| l.name).collect::<Vec<_>>().join(", ")
    }

    /// A `chan` input the choice of inputs reads ([`InputSpec::steers`]).
    pub fn input_steering(mut self, name: &str) -> Self {
        self.inputs.push(InputSpec { steers: true, ..InputSpec::new(name, DataKind::Chan) });
        self
    }

    /// An input that reads its source's previous result ([`InputSpec::previous`]).
    pub fn input_previous(mut self, name: &str, kind: DataKind) -> Self {
        self.inputs.push(InputSpec { previous: true, ..InputSpec::new(name, kind) });
        self
    }

    pub fn output(mut self, name: &str, kind: DataKind) -> Self {
        self.outputs.push(OutputSpec::new(name, kind));
        self
    }

    /// A run of `len` outputs of `kind` ([`OutputRun`]): `name`, then `name1` to `name<len-1>`,
    /// so a node whose first output was `name` keeps its wires when it grows a run. `doc`
    /// describes every output of the run.
    pub fn output_run(mut self, name: &str, kind: DataKind, len: usize, doc: &str) -> Self {
        let len = len.clamp(1, MAX_RUN);
        let first = self.outputs.len();
        for k in 0..len {
            let n = if k == 0 { name.to_string() } else { format!("{name}{k}") };
            self.outputs.push(OutputSpec { doc: doc.to_string(), ..OutputSpec::new(&n, kind) });
        }
        self.output_runs.push(OutputRun { kind, first, len });
        self
    }

    /// The output run output `index` belongs to.
    pub fn output_run_of(&self, index: usize) -> Option<&OutputRun> {
        self.output_runs.iter().find(|r| r.contains(index))
    }

    /// The outputs a node of this type shows, given which are used (wired, or made by the node,
    /// [`Operator::writes_outputs`]): every output outside a run; of a run its slots up to the
    /// last used one, at least the first. A gap stays shown, so the slots keep their places.
    pub fn shown_outputs(&self, used: impl Fn(usize) -> bool) -> Vec<usize> {
        let mut shown = Vec::with_capacity(self.outputs.len().min(8));
        let mut i = 0;
        while i < self.outputs.len() {
            match self.output_run_of(i) {
                Some(run) => {
                    let n = (0..run.len).rev().find(|k| used(run.first + k)).map_or(1, |k| k + 1);
                    shown.extend(run.first..run.first + n);
                    i = run.first + run.len;
                }
                None => {
                    shown.push(i);
                    i += 1;
                }
            }
        }
        shown
    }

    /// Describes the output `name` declared before ([`OutputSpec::doc`]); unknown names are
    /// ignored here; a test in `penumbra-ops` checks that every output of a node with several is
    /// described.
    pub fn describe_output(mut self, name: &str, doc: &str) -> Self {
        if let Some(o) = self.outputs.iter_mut().find(|o| o.name == name) {
            o.doc = doc.to_string();
        }
        self
    }

    /// Marks the output `name` declared before as lazy: costly to make and often unused, so the
    /// node makes it only while something reads it ([`CookContext::output_wanted`]) and puts
    /// [`Data::skipped`] there otherwise. A change in whether it is read recooks the node.
    pub fn lazy_output(mut self, name: &str) -> Self {
        if let Some(o) = self.outputs.iter_mut().find(|o| o.name == name) {
            o.lazy = true;
        }
        self
    }

    /// Describes the input `name` declared before ([`InputSpec::doc`]).
    pub fn describe_input(mut self, name: &str, doc: &str) -> Self {
        if let Some(i) = self.inputs.iter_mut().find(|i| i.name == name) {
            i.doc = doc.to_string();
        }
        self
    }

    pub fn time_dependent(mut self) -> Self {
        self.time_dependent = true;
        self
    }

    pub fn container(mut self) -> Self {
        self.container = true;
        self
    }

    /// An input or output of its component: one input and one output of the same kind.
    pub fn port(mut self, role: PortRole) -> Self {
        self.port = Some(role);
        self
    }

    /// Lists the type in a block of its family ([`NodeDesc::block`]).
    pub fn block(mut self, block: Block) -> Self {
        self.block = Some(block);
        self
    }

    pub fn extra_params(mut self) -> Self {
        self.extra_params = true;
        self
    }

    /// Declares [`NodeDesc::stateful`].
    pub fn stateful(mut self) -> Self {
        self.stateful = true;
        self
    }

    /// Declares [`NodeDesc::eager`].
    pub fn eager(mut self) -> Self {
        self.eager = true;
        self
    }

    /// Declares [`NodeDesc::binds_by_name`].
    pub fn binds_by_name(mut self) -> Self {
        self.binds_by_name = true;
        self
    }

    /// Declares [`NodeDesc::sampled`].
    pub fn sampled(mut self) -> Self {
        self.sampled = true;
        self
    }

    pub fn param_spec(&self, name: &str) -> Option<&ParamSpec> {
        self.params.iter().find(|p| p.name == name)
    }

    /// A condition of `p` names a choice param of this type with values it has, or an input of
    /// it.
    fn check_condition(&self, p: &ParamSpec, c: &Condition) -> Result<(), Error> {
        match c {
            Condition::Choice { param, values } => {
                let Some(spec) = self.param_spec(param).filter(|s| s.name != p.name) else {
                    return Err(Error::new(format!("applies with `{param}`, which is no other param")));
                };
                let ParamKind::Choice(choices) = &spec.kind else {
                    return Err(Error::new(format!("applies with `{param}`, which is no choice")));
                };
                if values.is_empty() {
                    return Err(Error::new(format!("applies with `{param}` but names no value")));
                }
                if let Some(v) = values.iter().find(|v| !choices.contains(v)) {
                    return Err(Error::new(format!(
                        "applies with `{param}` {v}, which is not one of its choices"
                    )));
                }
            }
            Condition::Wired { input } => {
                if !self.inputs.iter().any(|i| i.name == *input) {
                    return Err(Error::new(format!("applies while `{input}` is wired, which is no input")));
                }
            }
            Condition::Unbound { param } => {
                if *param == p.name || self.param_spec(param).is_none() {
                    return Err(Error::new(format!(
                        "applies while `{param}` is not bound, which is no other param"
                    )));
                }
            }
            Condition::Positive { param } => {
                let number = |s: &ParamSpec| matches!(s.kind, ParamKind::Float | ParamKind::Int);
                if *param == p.name || !self.param_spec(param).is_some_and(number) {
                    return Err(Error::new(format!(
                        "applies with `{param}` above 0, which is no other number param"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Why param `name` of `node` does nothing at the moment ([`ParamSpec::inapplicable`]): a
    /// sentence for the panel's hover text, `None` while it does something or for a param the
    /// type does not declare. `bound` gives the values bound params cook with; others come from
    /// the node.
    pub fn inapplicable(
        &self,
        node: &NodeDef,
        name: &str,
        bound: impl Fn(&str) -> Option<Value>,
    ) -> Option<String> {
        let spec = self.param_spec(name)?;
        if spec.applies.is_empty() {
            return None;
        }
        spec.inapplicable(
            |p| bound(p).or_else(|| node.param(self, p).cloned()),
            |input| self.input_index(input).and_then(|i| node.inputs.get(i)).is_some_and(Option::is_some),
            |p| node.is_bound(p),
        )
    }

    /// Kind syntax, unique valid names, valid param specs.
    pub fn validate(&self) -> Result<(), Error> {
        let ctx = || format!("node type `{}`", self.kind);
        let Some((family, name)) = self.kind.split_once('.') else {
            return Err(Error::new("kind must be `family.name`").context(ctx()));
        };
        let lower = |s: &str| {
            s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        };
        if !lower(family) || !lower(name) {
            return Err(Error::new("kind parts must be lower case letters, digits and `_`").context(ctx()));
        }
        let mut seen = Vec::new();
        for p in &self.params {
            p.validate_spec().map_err(|e| e.context(ctx()))?;
            if seen.contains(&p.name.as_str()) {
                return Err(Error::new(format!("param `{}` declared twice", p.name)).context(ctx()));
            }
            seen.push(&p.name);
        }
        for p in &self.params {
            for c in &p.applies {
                self.check_condition(p, c)
                    .map_err(|e| e.context(format!("param `{}`", p.name)).context(ctx()))?;
            }
        }
        if self.port.is_some() {
            let one = |n: usize| n == 1;
            let same =
                matches!((self.inputs.first(), self.outputs.first()), (Some(i), Some(o)) if i.kind == o.kind);
            if !(one(self.inputs.len()) && one(self.outputs.len()) && same && !self.container) {
                return Err(Error::new("a component port has one input and one output of the same kind")
                    .context(ctx()));
            }
        }
        for (what, names) in [
            ("input", self.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>()),
            ("output", self.outputs.iter().map(|o| o.name.as_str()).collect()),
        ] {
            for (i, n) in names.iter().enumerate() {
                Name::new(n).map_err(|e| e.context(format!("{what} {i}")).context(ctx()))?;
                if names.iter().take(i).any(|m| m == n) {
                    return Err(Error::new(format!("{what} `{n}` declared twice")).context(ctx()));
                }
            }
        }
        for (old, new) in &self.renamed_inputs {
            if self.inputs.iter().any(|i| i.name == *old) || !self.inputs.iter().any(|i| i.name == *new) {
                return Err(Error::new(format!("input rename `{old}` -> `{new}` does not fit the inputs"))
                    .context(ctx()));
            }
        }
        Ok(())
    }
}

/// What a successful cook produced.
pub enum Cooked {
    /// New outputs, one per declared output, in order.
    Outputs(Vec<Data>),
    /// The previous outputs still hold (e.g. an asynchronous node whose job has not finished);
    /// downstream nodes are not recooked.
    Unchanged,
}

/// One piece of a node's state kept across a restart: what [`Operator::save_state`] hands out and
/// [`Operator::restore_state`] gets back from the snapshot on disk.
#[derive(Clone, Debug)]
pub enum StateItem {
    /// Data as it flows between nodes. The host knows how to store textures, channels and
    /// tables; other kinds (geometry) are left out of the snapshot.
    Data(Data),
    /// Anything else, in the operator's own encoding (a tracker's ids and positions as JSON,
    /// say). Read back from disk, so the operator must treat it as hostile.
    Bytes(Vec<u8>),
}

/// Why a cook produced nothing new. Either way the last good outputs stay in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CookError {
    /// No result yet; an asynchronous job is on its way. Not shown as an error.
    Pending,
    Failed(String),
}

impl CookError {
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }
}

impl From<Error> for CookError {
    fn from(e: Error) -> Self {
        Self::Failed(e.0)
    }
}

/// Which inputs a node needs this frame, decided from its parameters (bound ones already
/// evaluated), its wiring and the channels on its steering inputs ([`InputSpec::steers`]),
/// before anything upstream of its other inputs cooks: the indices of the needed inputs, or
/// `None` for all of them. Inputs left out are not cooked for this node and read as nothing in
/// its cook; steering inputs are always needed (they cook first, so the choice can read them). Must be cheap and depend on nothing but what
/// [`InputChoice`] offers, since the cooker also asks it to judge whether a picture is current.
pub type InputChooser = fn(&InputChoice<'_>) -> Option<Vec<usize>>;

/// A registered node type: its declaration and a factory for its runtime state.
pub trait NodeType: Send + Sync {
    fn desc(&self) -> &NodeDesc;
    /// A fresh operator. Called when a node is created, when its kind changes and after an
    /// operator panicked.
    fn create(&self) -> Box<dyn Operator>;
    /// Picks the inputs a node of this type needs ([`InputChooser`]); `None`, the default,
    /// needs every input, always.
    fn input_chooser(&self) -> Option<InputChooser> {
        None
    }

    /// Prepares what the nodes of this type need before their first cook, off the cook thread
    /// ([`WarmUp`]). Does nothing by default.
    fn warm_up(&self, _resource: &dyn Any) -> Result<(), Error> {
        Ok(())
    }

    /// Why param `name` of `node` does not count with its other params as they are (the param
    /// panel greys it and says why); `None`, the default, while it counts.
    fn inactive(&self, _node: &NodeDef, _name: &str) -> Option<&'static str> {
        None
    }
}

/// A node type's preparation for the first cook, such as compiling its shaders, so that the
/// first node of the type does not stall the cook thread. Gets a resource of the app's (the
/// GPU); a hook that does not know the resource does nothing.
pub type WarmUp = Arc<dyn Fn(&dyn Any) -> Result<(), Error> + Send + Sync>;

/// [`NodeType::inactive`] as a function of the node, its type and the param.
pub type Inactive = fn(&NodeDef, &NodeDesc, &str) -> Option<&'static str>;

/// The runtime state of one node, owned by the cooker, living as long as the node does (so hot
/// reload keeps caches, streams and tracking ids of nodes that did not change).
pub trait Operator: Send {
    /// Produce the outputs. Runs on the cook thread and must not block: anything slow goes into a
    /// job ([`CookContext::spawn`]).
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError>;

    /// State of the node's asynchronous job, if it has one.
    fn job_status(&self) -> Option<JobStatus> {
        None
    }

    /// Whether this instance depends on the show time, if that differs from the type's
    /// declaration ([`NodeDesc::time_dependent`]): a shader that reads the time, a noise with a
    /// speed. Asked before every cook, so it may change with the parameters of the last cook.
    fn time_dependent(&self) -> Option<bool> {
        None
    }

    /// Parameters this instance declares beyond its type's (see [`NodeDesc::extra_params`]), as
    /// known after the last cook.
    fn params(&self) -> Option<Vec<ParamSpec>> {
        None
    }

    /// Inputs this instance reads whether they are wired or not, as known after the last cook:
    /// bit `i` is input `i` (the first 64 inputs only). A shader that samples `in5` reads input
    /// 5 even while nothing is wired there. The editor shows such an input of a run as if it
    /// were wired ([`NodeDesc::shown_inputs`]). 0 by default.
    fn reads_inputs(&self) -> u64 {
        0
    }

    /// Outputs of an output run ([`NodeDesc::output_run`]) this instance makes, as known after
    /// the last cook: bit `i` is output `i` (the first 64 outputs only). A shader whose `main`
    /// returns `@location(1)` makes output 1. The editor shows such outputs
    /// ([`NodeDesc::shown_outputs`]). 0 by default.
    fn writes_outputs(&self) -> u64 {
        0
    }

    /// How input `input`'s pixels relate to this node's output pixels: the same frame for most
    /// nodes. Metadata for `res.analyze`; no behaviour depends on it.
    fn density(&self, def: &NodeDef, desc: &NodeDesc, input: usize) -> Density {
        let _ = (def, desc, input);
        Density::SAME
    }

    /// Whether the `width` and `height` params set this instance's resolution, so
    /// `res.optimize` may change them. False for nodes whose size follows an input or a file.
    fn sets_size(&self, def: &NodeDef, desc: &NodeDesc) -> bool {
        let _ = (def, desc);
        false
    }

    /// State worth keeping across a restart (a feedback loop's last frame, a held cache, later
    /// a tracker's ids), or `None` when there is nothing to keep now. Called on the cook thread
    /// whenever a state snapshot is taken, so it must be cheap: hand out handles (`Data` is an
    /// `Arc`), not copies; the host reads textures back without waiting.
    fn save_state(&self) -> Option<Vec<StateItem>> {
        None
    }

    /// Takes back what [`Operator::save_state`] returned in an earlier run (or earlier in this one,
    /// `state.restore`): the items come from a file on disk and may not fit (another version, another
    /// size), which is an error, never a panic. Called before the operator's first cook when the
    /// state arrives early, otherwise between two cooks; the node cooks again afterwards.
    fn restore_state(&mut self, items: Vec<StateItem>) -> Result<(), String> {
        let _ = items;
        Err("this node keeps no state".into())
    }

    /// Where the operator stands in a show, in its own encoding (a cue list's step and seconds),
    /// or `None` when there is nothing to keep. Show mode asks a few times per second and keeps
    /// the answer across a crash restart, so it must be cheap, small and change seldom: at most
    /// about once a second while nothing happens.
    fn show_place(&self) -> Option<String> {
        None
    }

    /// Takes back what [`Operator::show_place`] returned before a crash restart. The text comes
    /// from a file on disk and may not fit (another version, a show edited meanwhile): an error,
    /// never a panic. Called before the operator's first cook or between two cooks; the node
    /// cooks again afterwards.
    fn restore_show_place(&mut self, place: &str) -> Result<(), String> {
        let _ = place;
        Err("this node keeps no place in a show".into())
    }

    /// Lets go of what the operator only needs while it cooks often: spare textures it would
    /// render the next result into, intermediate pictures. Its outputs and its state stay as
    /// they are, and the next cook makes what it needs anew. Called on the cook thread once
    /// the node has not cooked for a while (a piece not shown, a still that was made once),
    /// so the video memory of what is not on show goes back.
    fn trim(&mut self) {}

    /// Bytes on the GPU this operator keeps: its texture rings (the current output among them),
    /// intermediate pictures, stacks of frames, meshes, readback buffers. What it only passes on
    /// from its inputs belongs to the node that made it and is not counted again. Called on the
    /// cook thread after every cook, so it must only add up sizes it knows. 0 by default.
    fn gpu_bytes(&self) -> u64 {
        0
    }
}

/// How the pixels of a node's input relate to the pixels of its output, for `res.analyze`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Density {
    /// How far the input's texture coordinates move per unit of the output's, the same
    /// everywhere: rows are the input's u and v, columns the output's u and v. The identity
    /// for a filter and for a resize (the whole frame becomes the whole frame); 0.5 on the
    /// diagonal for a transform that scales up by 2, whose input therefore needs twice the
    /// resolution of its output.
    Linear([[f64; 2]; 2]),
    /// Varies across the picture (a mapper's homography and mesh); the analysis asks the
    /// node's own model.
    Varying,
    /// The input is not shown pixel for pixel (a lookup table): no demand on it.
    Unrelated,
}

impl Density {
    pub const SAME: Density = Density::Linear([[1.0, 0.0], [0.0, 1.0]]);

    /// The input needs `factor` times the output's resolution along each axis (2: the node
    /// magnifies by 2).
    pub fn needs(factor: [f64; 2]) -> Density {
        let inv = |f: f64| if f.is_finite() && f > 1e-9 { 1.0 / f } else { 1.0 };
        Density::Linear([[inv(factor[0]), 0.0], [0.0, inv(factor[1])]])
    }

    /// The resolution (across, down) the input needs when the output needs `out`; `None` for
    /// [`Density::Varying`] and [`Density::Unrelated`]. Along each of the input's axes it is one
    /// over the distance the input moves per needed output pixel, along the output's steepest
    /// direction: exact for scales, rotations and transposes.
    pub fn demand(&self, out: [f64; 2]) -> Option<[f64; 2]> {
        let Density::Linear(j) = self else { return None };
        let axis = |row: [f64; 2]| {
            let len = (row[0] / out[0].max(1e-9)).hypot(row[1] / out[1].max(1e-9));
            if len.is_finite() && len > 1e-12 { 1.0 / len } else { 0.0 }
        };
        let [u, v] = *j;
        Some([axis(u), axis(v)])
    }
}

/// All node types known to a process, by kind, and the kinds they were known by before.
#[derive(Default, Clone)]
pub struct NodeTypes {
    types: BTreeMap<String, Arc<dyn NodeType>>,
    /// Old kind -> the kind it is now ([`NodeTypes::renamed_kind`]).
    renamed: BTreeMap<String, String>,
    /// Kind -> the words a search finds it by besides its name ([`NodeTypes::tag`]).
    tags: BTreeMap<String, Vec<String>>,
}

impl NodeTypes {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a type after validating its declaration. A kind can be registered only once.
    pub fn register(&mut self, node_type: impl NodeType + 'static) -> Result<(), Error> {
        let desc = node_type.desc();
        desc.validate()?;
        if self.types.contains_key(&desc.kind) {
            return Err(Error::new(format!("node type `{}` registered twice", desc.kind)));
        }
        if let Some(new) = self.renamed.get(&desc.kind) {
            return Err(Error::new(format!("`{}` is the old name of `{new}`", desc.kind)));
        }
        self.types.insert(desc.kind.clone(), Arc::new(node_type));
        Ok(())
    }

    /// Says that nodes of kind `old` are of kind `new` now. Readers of node kinds as text (the
    /// project file, component files, copied nodes, commands) take `old` as `new`
    /// ([`NodeTypes::current_kind`]), so files written before the rename keep loading. `new`
    /// must be registered and `old` must not be, and an old kind is renamed only once.
    pub fn renamed_kind(&mut self, old: &str, new: &str) -> Result<(), Error> {
        if !self.types.contains_key(new) {
            return Err(Error::new(format!("`{old}` is renamed to `{new}`, which is not registered")));
        }
        if self.types.contains_key(old) {
            return Err(Error::new(format!("`{old}` is renamed to `{new}`, but is registered itself")));
        }
        if let Some(before) = self.renamed.get(old) {
            return Err(Error::new(format!("`{old}` is renamed twice, to `{before}` and to `{new}`")));
        }
        self.renamed.insert(old.to_string(), new.to_string());
        Ok(())
    }

    /// The kind `kind` is known by now, when it is an old name ([`NodeTypes::renamed_kind`]).
    pub fn current_kind(&self, kind: &str) -> Option<&str> {
        self.renamed.get(kind).map(String::as_str)
    }

    /// Every old kind with the kind it is now.
    pub fn renamed_kinds(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.renamed.iter().map(|(o, n)| (o.as_str(), n.as_str()))
    }

    /// Gives `kind` words a search finds it by besides its name: the name another program gives a
    /// node that does the same (`slope` for `chan.derivative`), a word for what it reads. `kind`
    /// must be registered.
    pub fn tag(&mut self, kind: &str, words: &[&str]) -> Result<(), Error> {
        if !self.types.contains_key(kind) {
            return Err(Error::new(format!("`{kind}` is tagged, but is not registered")));
        }
        let list = self.tags.entry(kind.to_string()).or_default();
        for word in words {
            let word = word.trim().to_lowercase();
            if search_form(&word).is_empty() {
                return Err(Error::new(format!("`{kind}` has an empty tag")));
            }
            if !list.contains(&word) {
                list.push(word);
            }
        }
        Ok(())
    }

    /// The words a search finds `kind` by besides its name: its tags, then the file name
    /// extensions its file params take, so `fbx` finds the node that reads FBX files.
    pub fn tags(&self, kind: &str) -> Vec<String> {
        let mut out = self.tags.get(kind).cloned().unwrap_or_default();
        for spec in self.desc(kind).map_or(&[][..], |d| d.params.as_slice()) {
            if let ParamKind::File { extensions } = &spec.kind {
                for e in extensions {
                    if !out.contains(e) {
                        out.push(e.clone());
                    }
                }
            }
        }
        out
    }

    /// The first tag of `kind` that starts with the search `text` ([`search_form`]); `None` for
    /// an empty text. From the start only, since a short text is found inside many tags (`in`
    /// in every `... in`).
    pub fn tag_found(&self, kind: &str, text: &str) -> Option<String> {
        let text = search_form(text);
        if text.is_empty() {
            return None;
        }
        self.tags(kind).into_iter().find(|t| search_form(t).starts_with(&text))
    }

    /// Reads a search `text`. A TouchDesigner family word at its end or start (`noise top`,
    /// `CHOP lfo`) narrows the search to that family, with the rest as the text. Only when the
    /// whole text finds nothing: a tag may hold such a word (`chop to`). Either way the search
    /// remembers the family the word names.
    pub fn search(&self, text: &str) -> Search {
        let whole = Search { text: text.to_string(), family: None, word: None };
        let Some((family, rest)) = family_word(text) else { return whole };
        let found = self.kinds().any(|k| name_found(k, text) || self.tag_found(k, text).is_some());
        if found {
            Search { word: Some(family), ..whole }
        } else {
            Search { text: rest, family: Some(family), word: Some(family) }
        }
    }

    pub fn get(&self, kind: &str) -> Option<&Arc<dyn NodeType>> {
        self.types.get(kind)
    }

    pub fn desc(&self, kind: &str) -> Option<&NodeDesc> {
        self.types.get(kind).map(|t| t.desc())
    }

    pub fn kinds(&self) -> impl Iterator<Item = &str> + '_ {
        self.types.keys().map(String::as_str)
    }
}

/// A search text, kind or tag as a search compares it: lower case, without spaces, underscores,
/// dashes and dots. So `lens distort` finds `tex.lens_distort` and `chopto` finds the tag
/// `chop to`.
pub fn search_form(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-' | '.') && !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether the name of `kind` contains the search `text` ([`search_form`]); any kind for an
/// empty text.
pub fn name_found(kind: &str, text: &str) -> bool {
    search_form(kind).contains(&search_form(text))
}

/// TouchDesigner's family words and the family each stands for here, so `noise top` finds
/// `tex.noise` and `lfo chop` finds `chan.lfo`.
const FAMILY_WORDS: [(&str, &str); 7] = [
    ("top", "tex"),
    ("chop", "chan"),
    ("dat", "table"),
    ("sop", "geo"),
    ("pop", "pts"),
    ("mat", "mat"),
    ("comp", "comp"),
];

/// A search text as the add dialog and `node.kinds` read it ([`NodeTypes::search`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Search {
    /// What names and tags are searched for.
    pub text: String,
    /// The only family searched, named by a family word in the text.
    pub family: Option<&'static str>,
    /// The family a family word in the text names, also when the whole text found something
    /// and so every family is searched (`particle pop` finds `pts.particles` by a tag).
    pub word: Option<&'static str>,
}

impl Search {
    /// Whether `kind` is in the family searched; every kind when the text names none.
    pub fn in_family(&self, kind: &str) -> bool {
        self.family.is_none_or(|f| kind.split_once('.').is_some_and(|(k, _)| k == f))
    }
}

/// The family a TouchDesigner family word at the end or the start of `text` stands for, and the
/// rest of the text. `None` when no such word is there or nothing else is.
fn family_word(text: &str) -> Option<(&'static str, String)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let family = |w: &str| FAMILY_WORDS.iter().find(|(t, _)| w.eq_ignore_ascii_case(t)).map(|(_, f)| *f);
    if let Some((last, rest)) = words.split_last()
        && !rest.is_empty()
        && let Some(f) = family(last)
    {
        return Some((f, rest.join(" ")));
    }
    let (first, rest) = words.split_first()?;
    if rest.is_empty() {
        return None;
    }
    Some((family(first)?, rest.join(" ")))
}

/// A [`NodeType`] made from a declaration and a closure, for simple nodes.
pub struct FnNodeType<F> {
    desc: NodeDesc,
    create: F,
    chooser: Option<InputChooser>,
    warm_up: Option<WarmUp>,
    inactive: Option<Inactive>,
}

impl<F: Fn() -> Box<dyn Operator> + Send + Sync> FnNodeType<F> {
    pub fn new(desc: NodeDesc, create: F) -> Self {
        Self { desc, create, chooser: None, warm_up: None, inactive: None }
    }

    /// Prepares with `warm_up` before the first cook ([`NodeType::warm_up`]).
    pub fn warm_up(
        mut self,
        warm_up: impl Fn(&dyn Any) -> Result<(), Error> + Send + Sync + 'static,
    ) -> Self {
        self.warm_up = Some(Arc::new(warm_up));
        self
    }

    /// Says with `inactive` which params do not count ([`NodeType::inactive`]).
    pub fn inactive(mut self, inactive: Inactive) -> Self {
        self.inactive = Some(inactive);
        self
    }

    /// Needs only the inputs `chooser` picks ([`NodeType::input_chooser`]).
    pub fn choose_inputs(mut self, chooser: InputChooser) -> Self {
        self.chooser = Some(chooser);
        self
    }
}

impl<F: Fn() -> Box<dyn Operator> + Send + Sync> NodeType for FnNodeType<F> {
    fn desc(&self) -> &NodeDesc {
        &self.desc
    }

    fn create(&self) -> Box<dyn Operator> {
        (self.create)()
    }

    fn input_chooser(&self) -> Option<InputChooser> {
        self.chooser
    }

    fn warm_up(&self, resource: &dyn Any) -> Result<(), Error> {
        self.warm_up.as_ref().map_or(Ok(()), |f| f(resource))
    }

    fn inactive(&self, node: &NodeDef, name: &str) -> Option<&'static str> {
        self.inactive.and_then(|f| f(node, &self.desc, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs() -> NodeDesc {
        NodeDesc::new("test.runs", "")
            .input("mask", DataKind::Tex)
            .input_run("in", DataKind::Tex, 2, "layers")
            .input_run("chan", DataKind::Chan, 1, "")
            .renamed_input("layer1", "in0")
    }

    #[test]
    fn a_run_shows_its_wired_slots_and_one_free_one() {
        let d = runs();
        d.validate().unwrap();
        let chan0 = 1 + MAX_RUN;
        assert_eq!(d.inputs.len(), 1 + 2 * MAX_RUN);
        // Nothing wired: the run's minimum.
        assert_eq!(d.shown_inputs(|_| false), vec![0, 1, 2, chan0]);
        // in3 wired, in0 to in2 free: the gap stays, in4 is the free slot.
        assert_eq!(d.shown_inputs(|i| i == 4), vec![0, 1, 2, 3, 4, 5, chan0]);
        assert_eq!(d.shown_inputs(|i| i == chan0), vec![0, 1, 2, chan0, chan0 + 1]);
        // All wired: no free slot past the last.
        assert_eq!(d.shown_inputs(|_| true).len(), 1 + 2 * MAX_RUN);
    }

    #[test]
    fn a_wire_without_an_input_takes_the_next_free_slot_of_a_run() {
        let d = runs();
        assert_eq!(d.free_input(DataKind::Tex, |_| false), Some(0));
        // `mask` is no run: a second wire replaces it.
        assert_eq!(d.free_input(DataKind::Tex, |i| i == 0), Some(0));
        assert_eq!(d.free_input(DataKind::Chan, |i| i == 1 + MAX_RUN), Some(2 + MAX_RUN));
        assert_eq!(d.free_input(DataKind::Geo, |_| false), None);
    }

    #[test]
    fn a_family_word_at_either_end_names_the_family() {
        assert_eq!(family_word("noise top"), Some(("tex", "noise".to_string())));
        assert_eq!(family_word("CHOP lfo"), Some(("chan", "lfo".to_string())));
        assert_eq!(family_word("table dat"), Some(("table", "table".to_string())));
        assert_eq!(family_word("constant mat"), Some(("mat", "constant".to_string())));
        assert_eq!(family_word("base comp"), Some(("comp", "base".to_string())));
        assert_eq!(family_word("lens distort top"), Some(("tex", "lens distort".to_string())));
        assert_eq!(family_word("sphere sop"), Some(("geo", "sphere".to_string())));
        assert_eq!(family_word("top"), None, "nothing else to search for");
        assert_eq!(family_word("noise"), None);
        assert_eq!(family_word("stop motion"), None, "a whole word only");
    }

    #[test]
    fn old_input_names_find_the_new_ones() {
        let d = runs();
        assert_eq!(d.input_index("layer1"), Some(1));
        assert_eq!(d.input_index("in63"), Some(MAX_RUN));
        assert_eq!(d.input_index("in64"), None);
        assert_eq!(d.input_names(), "mask, in0 .. in63, chan0 .. chan63");
        let listed = d.listed_inputs();
        assert_eq!(listed[1].run, Some(MAX_RUN));
        assert_eq!(listed[1].doc, "layers");
        // A rename onto nothing, or from a name still declared, is refused.
        assert!(runs().renamed_input("x", "nope").validate().is_err());
        assert!(runs().renamed_input("mask", "in1").validate().is_err());
    }

    fn synth() -> NodeDesc {
        NodeDesc::new("test.synth", "")
            .param(ParamSpec::choice("preset", &["pluck", "kick"]))
            .param(ParamSpec::float("note", 0.0).applies_when("preset", &["pluck"]))
            .param(ParamSpec::float("threshold", 0.0).applies_when_wired("play"))
            .param(
                ParamSpec::float("both", 0.0).applies_when("preset", &["pluck"]).applies_when_wired("play"),
            )
            .input("play", DataKind::Chan)
    }

    #[test]
    fn a_param_applies_by_choice_and_wiring() {
        let d = synth();
        d.validate().unwrap();
        let mut node = NodeDef {
            id: penumbra_core::NodeId(1),
            name: Name::new("s").unwrap(),
            parent: None,
            kind: d.kind.clone(),
            params: BTreeMap::new(),
            inputs: vec![None],
            previous: vec![false],
            binds: BTreeMap::new(),
            locked: false,
            pos: None,
        };
        let none = |_: &str| None;
        assert_eq!(d.inapplicable(&node, "note", none), None, "the default preset is pitched");
        assert_eq!(
            d.inapplicable(&node, "threshold", none).unwrap(),
            "Does something only while play is wired"
        );
        assert_eq!(d.inapplicable(&node, "preset", none), None);
        node.params.insert(Name::new("preset").unwrap(), Value::Text("kick".into()));
        assert_eq!(d.inapplicable(&node, "note", none).unwrap(), "Does nothing with preset kick");
        assert_eq!(
            d.inapplicable(&node, "both", none).unwrap(),
            "Does nothing with preset kick. Does something only while play is wired"
        );
        // A bound value counts over the stored one.
        let pluck = |p: &str| (p == "preset").then(|| Value::Text("pluck".into()));
        assert_eq!(d.inapplicable(&node, "note", pluck), None);
        node.inputs[0] = Some(crate::Port { node: penumbra_core::NodeId(2), output: 0 });
        assert_eq!(d.inapplicable(&node, "threshold", none), None);
        assert_eq!(
            d.param_spec("both").unwrap().applies_label(),
            "only with preset pluck and only while play is wired"
        );
    }

    #[test]
    fn a_condition_must_name_what_the_type_declares() {
        let bad = |p: ParamSpec| synth().param(p).validate().is_err();
        assert!(bad(ParamSpec::float("x", 0.0).applies_when("nope", &["pluck"])));
        assert!(bad(ParamSpec::float("x", 0.0).applies_when("note", &["pluck"])), "no choice");
        assert!(bad(ParamSpec::float("x", 0.0).applies_when("preset", &["bell"])), "no such value");
        assert!(bad(ParamSpec::float("x", 0.0).applies_when("preset", &[])));
        assert!(bad(ParamSpec::float("x", 0.0).applies_when_wired("gate")));
        assert!(bad(ParamSpec::float("x", 0.0).applies_unless_bound("nope")));
        assert!(bad(ParamSpec::float("x", 0.0).applies_unless_bound("x")), "itself");
        assert!(!bad(ParamSpec::float("x", 0.0).applies_unless_bound("note")));
        assert!(!bad(ParamSpec::float("x", 0.0).applies_when("preset", &["kick"])));
        assert!(bad(ParamSpec::float("x", 0.0).applies_above_zero("preset")), "no number");
        assert!(bad(ParamSpec::float("x", 0.0).applies_above_zero("x")), "itself");
        let wide = |v: f64| {
            let d = synth()
                .param(ParamSpec::float("line", v))
                .param(ParamSpec::float("x", 0.0).applies_above_zero("line"));
            d.validate().unwrap();
            d.param_spec("x").unwrap().inapplicable(
                |p| d.param_spec(p).map(|s| s.default.clone()),
                |_| false,
                |_| false,
            )
        };
        assert_eq!(wide(0.0).unwrap(), "Does something only with line above 0");
        assert_eq!(wide(0.1), None);
    }

    #[test]
    fn density_demand_follows_scale_rotation_and_transpose() {
        let close = |a: Option<[f64; 2]>, b: [f64; 2]| {
            let a = a.unwrap();
            assert!((a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9, "{a:?} vs {b:?}");
        };
        close(Density::SAME.demand([1920.0, 1080.0]), [1920.0, 1080.0]);
        // Magnified by 2 across: the input needs twice the pixels across.
        close(Density::needs([2.0, 1.0]).demand([1920.0, 1080.0]), [3840.0, 1080.0]);
        // Transposed: the input's u runs down the output.
        close(Density::Linear([[0.0, 1.0], [1.0, 0.0]]).demand([1920.0, 1080.0]), [1080.0, 1920.0]);
        // A square output turned by 45 degrees: each input axis runs diagonally.
        let (c, s) = (std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2);
        close(Density::Linear([[c, -s], [s, c]]).demand([1000.0, 1000.0]), [1000.0, 1000.0]);
        assert_eq!(Density::Varying.demand([1.0, 1.0]), None);
        assert_eq!(Density::Unrelated.demand([1.0, 1.0]), None);
    }

    struct Nothing;
    impl Operator for Nothing {
        fn cook(&mut self, _cx: &CookContext<'_>) -> Result<Cooked, CookError> {
            Ok(Cooked::Unchanged)
        }
    }

    fn ty(desc: NodeDesc) -> FnNodeType<impl Fn() -> Box<dyn Operator> + Send + Sync> {
        FnNodeType::new(desc, || Box::new(Nothing) as Box<dyn Operator>)
    }

    #[test]
    fn registration_validates() {
        let mut types = NodeTypes::new();
        assert!(
            types.register(ty(NodeDesc::new("chan.lfo", "LFO").param(ParamSpec::float("rate", 1.0)))).is_ok()
        );
        assert!(types.register(ty(NodeDesc::new("chan.lfo", "again"))).is_err());
        assert!(types.register(ty(NodeDesc::new("nofamily", ""))).is_err());
        assert!(types.register(ty(NodeDesc::new("Tex.noise", ""))).is_err());
        let twice =
            NodeDesc::new("chan.x", "").param(ParamSpec::float("a", 0.0)).param(ParamSpec::int("a", 0));
        assert!(types.register(ty(twice)).is_err());
        let inputs = NodeDesc::new("chan.y", "").input("a", DataKind::Chan).input("a", DataKind::Chan);
        assert!(types.register(ty(inputs)).is_err());
        let bad_param = NodeDesc::new("chan.z", "").param(ParamSpec::float("x", 9.0).clamp(0.0, 1.0));
        assert!(types.register(ty(bad_param)).is_err());
        assert_eq!(types.kinds().collect::<Vec<_>>(), ["chan.lfo"]);
    }

    #[test]
    fn kind_renames_are_validated() {
        let mut types = NodeTypes::new();
        types.register(ty(NodeDesc::new("chan.lfo", "LFO"))).unwrap();
        types.register(ty(NodeDesc::new("chan.wave", "Wave"))).unwrap();
        assert!(types.renamed_kind("chan.osc", "chan.nope").is_err(), "the new kind is not registered");
        assert!(types.renamed_kind("chan.wave", "chan.lfo").is_err(), "the old kind is still registered");
        types.renamed_kind("chan.osc", "chan.lfo").unwrap();
        assert!(types.renamed_kind("chan.osc", "chan.wave").is_err(), "renamed twice");
        assert!(types.register(ty(NodeDesc::new("chan.osc", "again"))).is_err(), "an old name is taken");
        assert_eq!(types.current_kind("chan.osc"), Some("chan.lfo"));
        assert_eq!(types.current_kind("chan.lfo"), None);
        assert!(types.desc("chan.osc").is_none(), "an old name is no kind of its own");
    }

    #[test]
    fn data_downcasts() {
        let d = Data::new(DataKind::Chan, 2.5f64);
        assert_eq!(d.get::<f64>(), Some(&2.5));
        assert_eq!(d.get::<f32>(), None);
        assert!(d.same(&d.clone()));
        assert!(!d.same(&Data::new(DataKind::Chan, 2.5f64)));
    }
}
