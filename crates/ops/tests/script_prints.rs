//! What a script prints reaches the log, but a script that prints every frame does not flood it.
//! A process of its own, for its logger.

#[cfg(test)]
mod script_prints {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use penumbra_core::{Chans, NodePath, ParamPath, Rate, ShowClock, Value};
    use penumbra_graph::{Cooker, JobPool, Network, Op, Port};

    struct Kept(Mutex<Vec<String>>);

    impl log::Log for Kept {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            if record.target().starts_with("penumbra_ops::script") {
                self.0.lock().unwrap().push(record.args().to_string());
            }
        }
        fn flush(&self) {}
    }

    static LOG: Kept = Kept(Mutex::new(Vec::new()));

    #[test]
    fn printing_every_frame_does_not_flood_the_log() {
        if penumbra_script::host().install().is_err() {
            eprintln!("no Python, skipped");
            return;
        }
        log::set_logger(&LOG).unwrap();
        log::set_max_level(log::LevelFilter::Info);
        let code = "n = 0\ndef cook(cx):\n    global n\n    n += 1\n    print('frame', n)\n    cx.out['n'] = n + 0 * cx.time\n";
        let set = |p: &str, v: Value| Op::Set { param: ParamPath::parse(p).unwrap(), value: v };
        let ops = [
            Op::Create {
                path: NodePath::parse("/s").unwrap(),
                kind: "script.python".into(),
                params: Default::default(),
            },
            set("/s.timeout", 10.0.into()),
            set("/s.code", code.into()),
        ];
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let net = Arc::new(Network::new().apply(&types, &ops).unwrap().network);
        let id = net.resolve(&"/s".parse().unwrap()).unwrap();
        let mut cooker = Cooker::new(types, Arc::new(JobPool::new(2).unwrap()));
        let mut clock = ShowClock::new(Rate::FPS_60, Default::default());
        let start = Instant::now();
        let calls = loop {
            clock.advance(1);
            cooker.cook(&net, clock.now(), &[id], &[]);
            assert_eq!(cooker.status(id).unwrap().error, None);
            let out = cooker.output(Port { node: id, output: 0 });
            let n = out.and_then(|d| d.get::<Chans>()).and_then(|c| c.value(None)).unwrap_or(0.0);
            if n >= 1000.0 {
                break n as usize;
            }
            assert!(start.elapsed() < Duration::from_secs(120), "only {n} calls");
            if n == 0.0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let took = start.elapsed().as_secs() as usize;
        // The count of what is left out comes at the latest when the node goes.
        drop(cooker);

        let log = LOG.0.lock().unwrap().join("\n");
        let shown: Vec<&str> = log.lines().filter(|l| l.contains("frame ")).collect();
        assert!(shown.len() <= 102 + took, "{} lines in {took} s", shown.len());
        for n in 1..=100 {
            assert!(shown.iter().any(|l| l.ends_with(&format!("frame {n}"))), "line {n} is missing");
        }
        let left_out: usize = log
            .lines()
            .filter_map(|l| l.split_once(" more printed")?.0.rsplit(['(', ' ']).next()?.parse::<usize>().ok())
            .sum();
        assert_eq!(shown.len() + left_out, calls, "{log}");
    }
}
