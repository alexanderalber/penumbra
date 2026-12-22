//! A script node and a numpy that takes long to import. A process of its own: a process imports
//! numpy once, and this one gets a stand-in whose import takes longer than any call may.

#[cfg(test)]
mod script_numpy {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use penumbra_core::{Chans, NodePath, ParamPath, Rate, ShowClock, Value};
    use penumbra_gpu::{AdapterChoice, Gpu};
    use penumbra_graph::{Cooker, JobPool, Network, Op, Port};

    /// Busy for 3 s, which the watchdog can end, then what a picture input needs of numpy.
    const NUMPY: &str = r#"
import time
end = time.perf_counter() + 3
while time.perf_counter() < end:
    pass

class Array:
    def __init__(self):
        self.flags = self
    def reshape(self, *shape):
        self.shape = shape
        return self

def frombuffer(blob, dtype, count, offset):
    return Array()

answer = 42.0
"#;

    fn create(path: &str, kind: &str) -> Op {
        Op::Create { path: NodePath::parse(path).unwrap(), kind: kind.into(), params: Default::default() }
    }

    fn set(p: &str, v: impl Into<Value>) -> Op {
        Op::Set { param: ParamPath::parse(p).unwrap(), value: v.into() }
    }

    #[test]
    fn a_slow_numpy_import_is_no_timeout() {
        if penumbra_script::host().install().is_err() {
            eprintln!("no Python, skipped");
            return;
        }
        let gpu = match Gpu::headless(AdapterChoice::Software) {
            Ok(g) => g,
            Err(e) if cfg!(windows) => panic!("WARP must exist on Windows: {e}"),
            Err(_) => return,
        };
        let dir = penumbra_core::scratch::ScratchDir::new("slow-numpy").unwrap();
        std::fs::write(dir.join("numpy.py"), NUMPY).unwrap();
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let mut cooker = Cooker::new(types.clone(), Arc::new(JobPool::new(2).unwrap()));
        cooker.set_base_dir(Some(dir.to_path_buf()));
        cooker.provide(gpu.clone());
        let mut net = Arc::new(Network::new());
        let mut clock = ShowClock::new(Rate::FPS_60, Default::default());
        // Applies `ops`, then cooks `/s` until its channel is `want`. It may never show an error.
        let mut cook = |ops: &[Op], want: f64| {
            net = Arc::new(net.apply(&types, ops).unwrap().network);
            let id = net.resolve(&"/s".parse().unwrap()).unwrap();
            let start = Instant::now();
            loop {
                gpu.poll();
                clock.advance(1);
                cooker.cook(&net, clock.now(), &[id], &[]);
                assert_eq!(cooker.status(id).unwrap().error, None);
                let out = cooker.output(Port { node: id, output: 0 });
                if out.and_then(|d| d.get::<Chans>()).and_then(|c| c.value(None)) == Some(want) {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(60), "no {want}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };

        // A script that has nothing to do with arrays does not import it.
        let without = "import sys\ndef cook(cx):\n    cx.out['v'] = 1 + ('numpy' in sys.modules)\n";
        cook(&[create("/s", "script.python"), set("/s.timeout", 1.0), set("/s.code", without)], 1.0);
        // A picture wired to it later does, without a word about pictures in the script.
        cook(
            &[
                create("/c", "tex.constant"),
                set("/c.width", 4i64),
                set("/c.height", 4i64),
                Op::Connect { from: "/c".parse().unwrap(), output: 0, to: "/s".parse().unwrap(), input: 4 },
            ],
            2.0,
        );
        // A script that imports it inside `cook`.
        let inside = "import sys\nsys.modules.pop('numpy')\ndef cook(cx):\n    import numpy\n    cx.out['v'] = numpy.answer\n";
        cook(&[set("/s.code", inside)], 42.0);
    }
}
