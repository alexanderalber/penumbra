//! One test, many times, on a busy machine: several copies at once, all kept to a few cores.
//! Finds a test that passes alone and fails now and then in CI.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Copies of the test that run at once, and the cores they share.
const COPIES: usize = 5;
const CORES: usize = 2;
/// How long new runs start when the command names no number of runs.
const DEFAULT_TIME: Duration = Duration::from_secs(50);
/// A run that takes longer is ended and counts as failed.
const RUN_LIMIT: Duration = Duration::from_secs(300);

pub fn run(root: &Path, args: &[String]) -> Result<(), String> {
    let (krate, test, runs) = match args {
        [krate, test] => (krate, test, None),
        [krate, test, runs] => {
            let n: usize = runs.parse().map_err(|_| format!("`{runs}` is no number of runs; {}", usage()))?;
            (krate, test, Some(n.max(1)))
        }
        _ => return Err(usage()),
    };
    let (package, dir) = find_package(root, krate)?;
    let exes = super::test_exes(&package, &[])?;
    let (exe, name) = find_test(&exes, &dir, test)?;
    let out = root.join("target").join("stress");
    let short = name.rsplit("::").next().unwrap_or(&name).to_string();
    clear(&out, &short)?;
    pin();
    eprintln!("xtask: {package}: {name}, {COPIES} at once on {CORES} cores");

    let start = Instant::now();
    let next = AtomicUsize::new(0);
    let failed = Mutex::new(Vec::new());
    let done = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..COPIES {
            s.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Ordering::Relaxed);
                    if runs.map_or(start.elapsed() >= DEFAULT_TIME, |runs| n >= runs) {
                        return;
                    }
                    let file = out.join(format!("{short}-{n}.txt"));
                    if let Err(why) = one(&exe, &dir, &name, &file) {
                        eprintln!("xtask: run {n}: {why}: {}", file.display());
                        if let Ok(mut failed) = failed.lock() {
                            failed.push(n);
                        }
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    let (failed, done) = (failed.lock().map_or(0, |f| f.len()), done.load(Ordering::Relaxed));
    let took = start.elapsed().as_secs_f64();
    if done == 0 || failed > 0 {
        return Err(format!("stress: {failed} of {done} runs failed in {took:.0} s; see {}", out.display()));
    }
    eprintln!("xtask: stress: all {done} runs passed in {took:.0} s");
    Ok(())
}

fn usage() -> String {
    "usage: cargo xtask stress CRATE TEST [RUNS], for example \
     `cargo xtask stress engine a_locked_node_keeps_its_output 200`"
        .to_string()
}

/// The package and folder of `krate`: `engine`, `penumbra-engine`.
fn find_package(root: &Path, krate: &str) -> Result<(String, PathBuf), String> {
    for group in ["crates", "apps"] {
        let Ok(entries) = std::fs::read_dir(root.join(group)) else { continue };
        for dir in entries.flatten().map(|e| e.path()) {
            let Ok(manifest) = std::fs::read_to_string(dir.join("Cargo.toml")) else { continue };
            let Some(name) =
                manifest.lines().find_map(|l| l.strip_prefix("name = \"")).and_then(|l| l.strip_suffix('"'))
            else {
                continue;
            };
            if name == krate || dir.file_name().is_some_and(|n| n == krate) {
                return Ok((name.to_string(), dir));
            }
        }
    }
    Err(format!("no crate `{krate}` in crates/ or apps/; {}", usage()))
}

/// The program that holds `test` and the test's full name. `test` may leave out the modules in
/// front.
fn find_test(exes: &[PathBuf], dir: &Path, test: &str) -> Result<(PathBuf, String), String> {
    let mut found = Vec::new();
    for exe in exes {
        let listed = Command::new(exe)
            .arg("--list")
            .current_dir(dir)
            .output()
            .map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
        for name in String::from_utf8_lossy(&listed.stdout).lines().filter_map(|l| l.strip_suffix(": test")) {
            if name == test {
                return Ok((exe.clone(), name.to_string()));
            }
            if name.strip_suffix(test).is_some_and(|front| front.ends_with("::")) {
                found.push((exe.clone(), name.to_string()));
            }
        }
    }
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!("no test is called `{test}`")),
        many => {
            let names: Vec<&str> = many.iter().map(|(_, n)| n.as_str()).collect();
            Err(format!("several tests are called `{test}`: {}", names.join(", ")))
        }
    }
}

/// Makes `out`, without what an earlier stress of the same test left there.
fn clear(out: &Path, short: &str) -> Result<(), String> {
    let bad = |e: std::io::Error| format!("{}: {e}", out.display());
    std::fs::create_dir_all(out).map_err(bad)?;
    for file in std::fs::read_dir(out).map_err(bad)?.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let old = name
            .strip_suffix(".txt")
            .and_then(|n| n.rsplit_once('-'))
            .is_some_and(|(test, n)| test == short && n.parse::<usize>().is_ok());
        if old {
            std::fs::remove_file(file.path()).map_err(bad)?;
        }
    }
    Ok(())
}

/// Keeps this process, and so every test it starts, to [`CORES`] cores. Where the system cannot,
/// the copies still compete with each other.
fn pin() {
    let id = std::process::id();
    let mut command = if cfg!(windows) {
        let mut c = Command::new("powershell");
        let mask = (1u32 << CORES) - 1;
        c.args(["-NoProfile", "-Command", &format!("(Get-Process -Id {id}).ProcessorAffinity = {mask}")]);
        c
    } else {
        let mut c = Command::new("taskset");
        c.args(["-pc", &format!("0-{}", CORES - 1), &id.to_string()]);
        c
    };
    let pinned = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if !pinned.is_ok_and(|s| s.success()) {
        eprintln!("xtask: cannot keep the tests to {CORES} cores here; they run on all of them");
    }
}

/// Runs the test once with its output in `file`, which goes when it passed.
fn one(exe: &Path, dir: &Path, name: &str, file: &Path) -> Result<(), String> {
    let output = std::fs::File::create(file).map_err(|e| format!("cannot write the output: {e}"))?;
    let errors = output.try_clone().map_err(|e| format!("cannot write the output: {e}"))?;
    let mut child = Command::new(exe)
        .args(["--exact", name])
        .current_dir(dir)
        .env("CARGO_MANIFEST_DIR", dir)
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(errors)
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < RUN_LIMIT => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("not done after {} s", RUN_LIMIT.as_secs()));
            }
            Err(e) => return Err(format!("lost the test: {e}")),
        }
    };
    if !status.success() {
        return Err(format!("failed ({status})"));
    }
    // An ignored test, or none by that name, ends well too.
    let text = std::fs::read(file).map_err(|e| format!("cannot read the output: {e}"))?;
    if !String::from_utf8_lossy(&text).contains("test result: ok. 1 passed") {
        return Err("the test did not run (is it ignored?)".to_string());
    }
    let _ = std::fs::remove_file(file);
    Ok(())
}
