//! A script whose need for numpy shows only in what `cook` left behind. A process of its own: its
//! numpy is a stand-in, and a process imports numpy once.

#[cfg(test)]
mod late_numpy {
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    use penumbra_core::Value;
    use penumbra_script::{Call, CallOutput, Load, ScriptError, host};

    /// What a picture of 2 x 2 grey pixels needs of numpy.
    const NUMPY: &str = r#"
uint8 = "u8"

class Array:
    ndim = 2
    shape = (2, 2)
    dtype = uint8

    def __init__(self, rows):
        self.rows = rows

    def tobytes(self):
        return bytes(v for row in self.rows for v in row)

def asarray(rows):
    return Array(rows)

def ascontiguousarray(a):
    return a
"#;

    /// Counts its runs, as a script does that sends a cue in each, and hides the picture from
    /// the look for names that need numpy.
    const SCRIPT: &str = r#"
import sys
sys.modules.pop("numpy", None)
runs = 0

def cook(cx):
    global runs
    runs += 1
    print("run", runs)
    cx.out["runs"] = runs
    cx.out["time"] = cx.time or 0
    setattr(cx, "picture", [[runs, 2], [3, 4]])
"#;

    fn call(call: &Call<'_>) -> Result<CallOutput, ScriptError> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match host().call("test", call, Duration::from_secs(5), Box::new(|| {})) {
                Err(ScriptError::Busy) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                r => return r,
            }
        }
    }

    #[test]
    fn a_call_that_meets_numpy_at_its_end_does_not_run_twice() {
        if let Err(e) = host().install() {
            eprintln!("no Python, skipped: {e}");
            return;
        }
        let dir = penumbra_core::scratch::ScratchDir::new("late-numpy").unwrap();
        std::fs::write(dir.join("numpy.py"), NUMPY).unwrap();
        let load = |key: u64| {
            let load = Load {
                key,
                generation: 1,
                running: None,
                source: SCRIPT,
                label: "test.py",
                folder: Some(dir.path()),
            };
            host().load(&load, &|| false).unwrap()
        };
        let none = BTreeMap::new();
        let base = |key: u64| Call {
            key,
            generation: 1,
            time: Some((1.0, 60)),
            rate: 60.0,
            params: &none,
            chans: vec![None, None],
            tables: vec![None, None],
            pictures: vec![None, None],
            want_picture: true,
            want_mesh: false,
        };
        let value = |out: &CallOutput, name: &str| out.chans.value(Some(name));

        // The import takes a while, so the next call comes at a later time.
        load(1);
        assert!(matches!(call(&base(1)), Err(ScriptError::NeedsNumpy)));
        host().load_numpy("test", &|| false).unwrap();
        let out = call(&Call { time: Some((2.0, 120)), ..base(1) }).unwrap();
        assert_eq!((value(&out, "runs"), value(&out, "time")), (Some(1.0), Some(1.0)));
        assert_eq!(out.printed, "run 1");
        assert!(out.picture.is_some());
        // From then on every call runs.
        let out = call(&Call { time: Some((3.0, 180)), ..base(1) }).unwrap();
        assert_eq!((value(&out, "runs"), value(&out, "time")), (Some(2.0), Some(3.0)));

        // Other values than the call that waited had: what it made is out of date.
        load(2);
        assert!(matches!(call(&base(2)), Err(ScriptError::NeedsNumpy)));
        host().load_numpy("test", &|| false).unwrap();
        let params = BTreeMap::from([("speed".to_string(), Value::Float(2.0))]);
        let out = call(&Call { params: &params, ..base(2) }).unwrap();
        assert_eq!(value(&out, "runs"), Some(2.0));
    }
}
