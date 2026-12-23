//! Node types for this crate's tests. Channel data is one channel `value` at 60 Hz.

use std::time::{Duration, Instant};

use penumbra_core::{Chans, Name, NodePath, ParamSpec};

use crate::cook::CookContext;
use crate::job::{AsyncSlot, JobStatus};
use crate::network::Op;
use crate::node::{CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator, StateItem};

pub fn create(path: &str, kind: &str) -> Op {
    Op::Create { path: NodePath::parse(path).unwrap(), kind: kind.to_string(), params: Default::default() }
}

pub fn chans(v: f64) -> Chans {
    Name::new("value").and_then(|n| Chans::single(n, v, 60.0)).unwrap()
}

fn chan(v: f64) -> Result<Cooked, CookError> {
    Ok(Cooked::Outputs(vec![Data::new(DataKind::Chan, chans(v))]))
}

fn input(cx: &CookContext<'_>, i: usize) -> f64 {
    cx.input_as::<Chans>(i).and_then(|c| c.value(None)).unwrap_or(0.0)
}

/// A closure as an operator.
struct F<C>(C);

impl<C: FnMut(&CookContext<'_>) -> Result<Cooked, CookError> + Send> Operator for F<C> {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        (self.0)(cx)
    }
}

fn simple<C>(types: &mut NodeTypes, desc: NodeDesc, cook: C)
where
    C: Fn(&CookContext<'_>) -> Result<Cooked, CookError> + Clone + Send + Sync + 'static,
{
    types.register(FnNodeType::new(desc, move || Box::new(F(cook.clone())) as Box<dyn Operator>)).unwrap();
}

pub fn test_types() -> NodeTypes {
    let mut t = NodeTypes::new();
    let value = || ParamSpec::float("value", 0.0);
    simple(
        &mut t,
        NodeDesc::new("test.const", "A number").param(value()).output("out", DataKind::Chan),
        |cx| chan(cx.float("value")?),
    );
    simple(
        &mut t,
        NodeDesc::new("test.add", "a + b")
            .input("a", DataKind::Chan)
            .input("b", DataKind::Chan)
            .output("out", DataKind::Chan),
        |cx| chan(input(cx, 0) + input(cx, 1)),
    );
    simple(
        &mut t,
        NodeDesc::new("test.time", "Seconds").time_dependent().output("out", DataKind::Chan),
        |cx| chan(cx.time().seconds()),
    );
    simple(
        &mut t,
        NodeDesc::new("test.exact", "1 while the clock waits for every frame, else 0")
            .time_dependent()
            .output("out", DataKind::Chan),
        |cx| {
            cx.time();
            chan(if cx.exact_frames() { 1.0 } else { 0.0 })
        },
    );
    simple(
        &mut t,
        NodeDesc::new("test.visit", "Frames since the cooker last came by, -1 for never")
            .param(ParamSpec::float("nudge", 0.0))
            .output("out", DataKind::Chan),
        |cx| {
            // `as`: a small count.
            chan(cx.frames_since_visit().map_or(-1.0, |frames| frames as f64))
        },
    );
    simple(
        &mut t,
        NodeDesc::new("test.since", "Seconds since last in use, -1 for none")
            .time_dependent()
            .output("out", DataKind::Chan),
        |cx| {
            cx.time();
            chan(cx.since_last_use().unwrap_or(-1.0))
        },
    );
    simple(
        &mut t,
        NodeDesc::new("test.sneaky", "Reads time undeclared").output("out", DataKind::Chan),
        |cx| chan(cx.time().seconds()),
    );
    simple(
        &mut t,
        NodeDesc::new("test.fail", "Fails on request")
            .param(value())
            .param(ParamSpec::bool("fail", false))
            .output("out", DataKind::Chan),
        |cx| {
            if cx.bool("fail")? { Err(CookError::failed("asked to fail")) } else { chan(cx.float("value")?) }
        },
    );
    simple(
        &mut t,
        NodeDesc::new("test.panic", "Panics on request")
            .param(ParamSpec::bool("boom", false))
            .input("in", DataKind::Chan)
            .output("out", DataKind::Chan),
        |cx| if cx.bool("boom")? { panic!("boom") } else { chan(1.0) },
    );
    simple(&mut t, NodeDesc::new("test.liar", "Wrong output count").output("out", DataKind::Chan), |_| {
        Ok(Cooked::Outputs(vec![
            Data::new(DataKind::Chan, chans(1.0)),
            Data::new(DataKind::Chan, chans(2.0)),
        ]))
    });
    simple(
        &mut t,
        NodeDesc::new("test.slowcook", "Takes 2 ms").param(value()).output("out", DataKind::Chan),
        |cx| {
            std::thread::sleep(Duration::from_millis(2));
            chan(cx.float("value")?)
        },
    );
    simple(&mut t, NodeDesc::new("test.tex", "A texture").output("out", DataKind::Tex), |_| {
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, ())]))
    });
    simple(
        &mut t,
        NodeDesc::new(
            "test.stuck",
            "2 with a result on its input, 1 when the input is stuck, 0 while it waits",
        )
        .input("in", DataKind::Chan)
        .output("out", DataKind::Chan),
        |cx| {
            chan(if cx.input(0).is_some() {
                2.0
            } else if cx.input_stuck(0) {
                1.0
            } else {
                0.0
            })
        },
    );
    simple(&mut t, NodeDesc::new("test.sink", "Consumes").input("in", DataKind::Chan), |_| {
        Ok(Cooked::Outputs(vec![]))
    });
    simple(&mut t, NodeDesc::new("test.group", "Holds nodes").container(), |_| Ok(Cooked::Outputs(vec![])));
    simple(&mut t, NodeDesc::new("test.ref", "Names another node").param(ParamSpec::node("node")), |_| {
        Ok(Cooked::Outputs(vec![]))
    });
    simple(
        &mut t,
        NodeDesc::new("test.select", "The first output of the node it names, as tex.select")
            .param(ParamSpec::node("node"))
            .output("out", DataKind::Chan),
        |cx| match cx.referenced("node")?.and_then(|outs| outs.first()) {
            Some(d) => Ok(Cooked::Outputs(vec![d.clone()])),
            None => Err(CookError::Pending),
        },
    );
    simple(
        &mut t,
        NodeDesc::new("test.scale", "Its input times `value`")
            .param(value())
            .input("in", DataKind::Chan)
            .output("out", DataKind::Chan),
        |cx| chan(input(cx, 0) * cx.float("value")?),
    );
    simple(
        &mut t,
        NodeDesc::new("test.comp", "A component")
            .param(ParamSpec::text(crate::PARAMS, "").multiline())
            .param(ParamSpec::bool(crate::RESET, false))
            .container(),
        |_| Ok(Cooked::Outputs(vec![])),
    );
    let pass = |cx: &CookContext<'_>| match cx.input(0) {
        Some(d) => Ok(Cooked::Outputs(vec![d.clone()])),
        None => Err(CookError::failed("nothing connected")),
    };
    simple(
        &mut t,
        NodeDesc::new("test.in", "Component input")
            .input("in", DataKind::Chan)
            .output("out", DataKind::Chan)
            .port(crate::PortRole::In),
        pass,
    );
    simple(
        &mut t,
        NodeDesc::new("test.out", "Component output")
            .input("in", DataKind::Chan)
            .output("out", DataKind::Chan)
            .port(crate::PortRole::Out),
        pass,
    );
    t.register(FnNodeType::new(
        NodeDesc::new("test.open", "Params per instance; reads the file `file` and a provided f64")
            .param(ParamSpec::file("file", &[]))
            .extra_params()
            .output("out", DataKind::Chan),
        || Box::new(Open::default()) as Box<dyn Operator>,
    ))
    .unwrap();
    t.register(FnNodeType::new(
        NodeDesc::new(
            "test.late",
            "Declares `gain` once it has cooked, as a shader once compiled; puts out gain",
        )
        .extra_params()
        .output("out", DataKind::Chan),
        || Box::new(Late(false)) as Box<dyn Operator>,
    ))
    .unwrap();
    t.register(FnNodeType::new(
        NodeDesc::new(
            "test.slow",
            "value * 2 after `ms` milliseconds, off the cook thread; a negative value fails",
        )
        .param(value())
        .param(ParamSpec::int("ms", 10))
        .output("out", DataKind::Chan),
        || Box::new(Slow::default()) as Box<dyn Operator>,
    ))
    .unwrap();
    // Passes the wired input at `index` (counted over wired inputs); with `skip` it needs only
    // that one, else all.
    let pick_desc = NodeDesc::new("test.pick", "One of its inputs")
        .param(ParamSpec::float("index", 0.0))
        .param(ParamSpec::bool("skip", false))
        .input("a", DataKind::Chan)
        .input("b", DataKind::Chan)
        .input("c", DataKind::Chan)
        .output("out", DataKind::Chan);
    let pick = |cx: &CookContext<'_>| {
        let wired: Vec<usize> = (0..3).filter(|i| cx.def().inputs[*i].is_some()).collect();
        let i = cx.float("index")?.max(0.0) as usize;
        let slot = *wired.get(i.min(wired.len().saturating_sub(1))).ok_or(CookError::Pending)?;
        match cx.input(slot) {
            Some(d) => Ok(Cooked::Outputs(vec![d.clone()])),
            None => Err(CookError::Pending),
        }
    };
    t.register(FnNodeType::new(pick_desc, move || Box::new(F(pick)) as Box<dyn Operator>).choose_inputs(
        |cx| {
            if !cx.bool("skip")? {
                return None;
            }
            let wired: Vec<usize> = (0..3).filter(|i| cx.connected(*i)).collect();
            let i = cx.float("index")?.max(0.0) as usize;
            Some(wired.get(i.min(wired.len().saturating_sub(1))).copied().into_iter().collect())
        },
    ))
    .unwrap();
    // Outputs `a` and `b` as their params; an output whose param did not change is handed on
    // as the same data.
    t.register(FnNodeType::new(
        NodeDesc::new("test.pair", "Two numbers, each kept while its param stays")
            .param(ParamSpec::float("a", 0.0))
            .param(ParamSpec::float("b", 0.0))
            .output("a", DataKind::Chan)
            .output("b", DataKind::Chan),
        || Box::new(Pair::default()) as Box<dyn Operator>,
    ))
    .unwrap();
    // `out` is `value`; the lazy `extra` is `value + 100` while read, skipped otherwise.
    simple(
        &mut t,
        NodeDesc::new("test.lazy", "A number, and a lazy second one")
            .param(value())
            .output("out", DataKind::Chan)
            .output("extra", DataKind::Chan)
            .lazy_output("extra"),
        |cx| {
            let v = cx.float("value")?;
            let extra = if cx.output_wanted(1) {
                Data::new(DataKind::Chan, chans(v + 100.0))
            } else {
                Data::skipped(DataKind::Chan)
            };
            Ok(Cooked::Outputs(vec![Data::new(DataKind::Chan, chans(v)), extra]))
        },
    );
    simple(
        &mut t,
        NodeDesc::new("test.previous", "Its input's value from the frame before, 0 before it has one")
            .input_previous("previous", DataKind::Chan)
            .output("out", DataKind::Chan)
            .time_dependent(),
        |cx| chan(input(cx, 0)),
    );
    simple(
        &mut t,
        NodeDesc::new(
            "test.loop",
            "A feedback: `previous` once it has a value, else `initial`; `repeat` runs its loop several times a frame",
        )
        .stateful()
        .param(ParamSpec::int(crate::REPEAT, 1).clamp(1.0, crate::MAX_REPEAT as f64))
        .param(ParamSpec::bool("boom", false))
        .input("initial", DataKind::Chan)
        .input_previous("previous", DataKind::Chan)
        .output("out", DataKind::Chan)
        .time_dependent(),
        |cx| {
            if cx.bool("boom")? {
                panic!("boom");
            }
            match (cx.input(1), cx.input(0)) {
                (Some(d), _) | (None, Some(d)) => Ok(Cooked::Outputs(vec![d.clone()])),
                (None, None) => Err(CookError::Pending),
            }
        },
    );
    simple(
        &mut t,
        NodeDesc::new(
            "test.run",
            "Its input times 10 plus its run number plus 1: the runs' order in the digits",
        )
        .input("in", DataKind::Chan)
        .output("out", DataKind::Chan),
        |cx| chan(input(cx, 0) * 10.0 + f64::from(cx.run().0) + 1.0),
    );
    t.register(FnNodeType::new(
        NodeDesc::new("test.counter", "Counts its cooks (time-dependent); keeps the count as state")
            .time_dependent()
            .output("out", DataKind::Chan),
        || Box::new(Counter(0)) as Box<dyn Operator>,
    ))
    .unwrap();
    t.register(FnNodeType::new(
        NodeDesc::new(
            "test.sim",
            "Starts at its input's value and adds 1 each cook (time-dependent); stateful",
        )
        .stateful()
        .time_dependent()
        .input("seed", DataKind::Chan)
        .output("out", DataKind::Chan),
        || Box::new(Sim(None)) as Box<dyn Operator>,
    ))
    .unwrap();
    t.register(FnNodeType::new(
        NodeDesc::new("test.trims", "Puts out how often it was trimmed before this cook")
            .param(ParamSpec::float("value", 0.0))
            .output("out", DataKind::Chan),
        || Box::new(Trims(0)) as Box<dyn Operator>,
    ))
    .unwrap();
    t.register(FnNodeType::new(
        NodeDesc::new("test.asks", "Cooks, but panics when asked anything else")
            .input("in", DataKind::Chan)
            .output("out", DataKind::Chan),
        || Box::new(Asks { time: false }) as Box<dyn Operator>,
    ))
    .unwrap();
    t.register(FnNodeType::new(
        NodeDesc::new(
            "test.asks_time",
            "Cooks, reads the time, panics when asked whether it follows the clock",
        )
        .output("out", DataKind::Chan),
        || Box::new(Asks { time: true }) as Box<dyn Operator>,
    ))
    .unwrap();
    t
}

/// Cooks to 1; asking it anything else panics. With `time`, it reads the show time, so the
/// cooker asks [`Operator::time_dependent`] right after the cook.
struct Asks {
    time: bool,
}

impl Operator for Asks {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        if self.time {
            let _ = cx.time();
        }
        chan(1.0)
    }

    fn time_dependent(&self) -> Option<bool> {
        if self.time { panic!("asked about time") } else { None }
    }

    fn job_status(&self) -> Option<JobStatus> {
        panic!("asked about a job")
    }

    fn params(&self) -> Option<Vec<ParamSpec>> {
        panic!("asked for params")
    }

    fn density(&self, _def: &crate::NodeDef, _desc: &NodeDesc, _input: usize) -> crate::Density {
        panic!("asked for a density")
    }

    fn sets_size(&self, _def: &crate::NodeDef, _desc: &NodeDesc) -> bool {
        panic!("asked about the size")
    }
}

/// Counts [`Operator::trim`] calls and puts the count out.
struct Trims(u64);

impl Operator for Trims {
    fn cook(&mut self, _cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        chan(self.0 as f64)
    }

    fn trim(&mut self) {
        self.0 += 1;
    }

    /// 1000 bytes until the first trim, as if it let go of a spare texture.
    fn gpu_bytes(&self) -> u64 {
        if self.0 == 0 { 1000 } else { 0 }
    }
}

/// Counts cooks; the count is its state, saved as text.
/// `test.sim`: its first cook takes the seed, every later one adds 1.
struct Sim(Option<f64>);

impl Operator for Sim {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let _ = cx.time();
        let v = match self.0 {
            None => input(cx, 0),
            Some(v) => v + 1.0,
        };
        self.0 = Some(v);
        chan(v)
    }
}

struct Counter(u64);

impl Operator for Counter {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let _ = cx.time();
        self.0 += 1;
        chan(self.0 as f64)
    }

    fn save_state(&self) -> Option<Vec<StateItem>> {
        Some(vec![StateItem::Bytes(self.0.to_string().into_bytes())])
    }

    fn restore_state(&mut self, items: Vec<StateItem>) -> Result<(), String> {
        let [StateItem::Bytes(b)] = items.as_slice() else { return Err("expected one count".into()) };
        self.0 = std::str::from_utf8(b).ok().and_then(|t| t.parse().ok()).ok_or("not a count")?;
        Ok(())
    }
}

/// Declares `gain` per instance; time-dependent while `animate` is set; output is
/// `gain * provided f64 * length of file` (+ seconds when animated).
#[derive(Default)]
struct Open {
    animate: bool,
    watch: Option<crate::FileWatch>,
}

impl Operator for Open {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        for name in cx.def().params.keys() {
            if !["file", "gain", "animate"].contains(&name.as_str()) {
                cx.warn(format!("unknown param `{name}`"));
            }
        }
        self.animate = cx.param("animate").and_then(penumbra_core::Value::as_bool).unwrap_or(false);
        let gain = cx.param("gain").and_then(penumbra_core::Value::as_f64).unwrap_or(1.0);
        let factor = cx.resource::<f64>().copied().unwrap_or(1.0);
        let path = cx.resolve_path(cx.text("file")?)?;
        if self.watch.as_ref().is_none_or(|w| w.path() != path) {
            self.watch = Some(cx.watch_file(&path));
        }
        let len = std::fs::metadata(&path).map(|m| m.len() as f64).unwrap_or(0.0);
        let t = if self.animate { cx.time().seconds() } else { 0.0 };
        chan(gain * factor * len + t)
    }

    fn time_dependent(&self) -> Option<bool> {
        Some(self.animate)
    }

    fn params(&self) -> Option<Vec<ParamSpec>> {
        Some(vec![ParamSpec::float("gain", 1.0), ParamSpec::bool("animate", false)])
    }

    fn density(&self, _def: &crate::NodeDef, _desc: &NodeDesc, _input: usize) -> crate::Density {
        crate::Density::needs([2.0; 2])
    }
}

/// Knows its params only after its first cook.
struct Late(bool);

impl Operator for Late {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        self.0 = true;
        chan(cx.param("gain").and_then(penumbra_core::Value::as_f64).unwrap_or(1.0))
    }

    fn params(&self) -> Option<Vec<ParamSpec>> {
        self.0.then(|| vec![ParamSpec::float("gain", 1.0)])
    }
}

#[derive(Default)]
struct Slow {
    slot: AsyncSlot<f64>,
}

impl Operator for Slow {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let fresh = self.slot.poll();
        if cx.first_cook() || cx.params_changed() {
            let value = cx.float("value")?;
            let ms = u64::try_from(cx.int("ms")?).unwrap_or(0);
            self.slot.start(cx.spawn(move |job| {
                let until = Instant::now() + Duration::from_millis(ms);
                while Instant::now() < until {
                    if job.cancelled() {
                        return Err("cancelled".into());
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                if value < 0.0 {
                    return Err("a negative value".into());
                }
                Ok(value * 2.0)
            }));
        }
        match (fresh, self.slot.latest()) {
            (true, Some(v)) => chan(*v),
            (_, None) if self.slot.error().is_some() => Err(CookError::failed("the job failed")),
            (_, None) => Err(CookError::Pending),
            (false, Some(_)) => Ok(Cooked::Unchanged),
        }
    }

    fn job_status(&self) -> Option<JobStatus> {
        Some(self.slot.status())
    }
}

#[derive(Default)]
struct Pair {
    last: [Option<(f64, Data)>; 2],
}

impl Operator for Pair {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let mut outs = Vec::new();
        for (i, name) in ["a", "b"].into_iter().enumerate() {
            let v = cx.float(name)?;
            let data = match &self.last[i] {
                Some((old, d)) if *old == v => d.clone(),
                _ => Data::new(DataKind::Chan, chans(v)),
            };
            self.last[i] = Some((v, data.clone()));
            outs.push(data);
        }
        Ok(Cooked::Outputs(outs))
    }
}
