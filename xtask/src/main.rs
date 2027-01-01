//! Project automation. `cargo xtask` with no arguments runs `ci`.
//!
//! - `ci`: everything that must pass before a commit: `fmt`, `clippy`, `test`, `linux`, `layers`,
//!   `notices`. `layers` and `notices` read only the dependency set and their own configuration,
//!   so `ci` skips them while all of that is the same as when they last passed (run on their own,
//!   they always run).
//! - `fmt`: `cargo fmt --check`.
//! - `clippy`: clippy on all targets with `-D warnings`.
//! - `test`: the workspace tests; those of `penumbra-ui` run one process per test.
//! - `slow`: the tests `test` leaves out because they take minutes: those of `chan.beat_grid` that
//!   run the beat network, and the ones in a module `slow` of `penumbra-ops` and `penumbra-gpu`
//!   (simulations that run for many frames on the software GPU). Not part of `ci`; run before a
//!   release.
//! - `stress CRATE TEST [RUNS]`: one test many times, five copies at once on two cores, to find
//!   one that fails now and then. Without `RUNS` it goes on for about a minute. Fails when a run
//!   failed, and keeps the output of those in `target/stress/`.
//! - `linux`: clippy for `x86_64-unknown-linux-gnu` from Windows, so Windows-only code cannot
//!   creep in. Clippy includes `cargo check`.
//! - `layers`: lower crates must not depend on GPU or UI crates.
//! - `bless`: rewrite the golden images (`crates/ops/tests/golden/`) from the current renders on
//!   the software adapter. Look at the result before committing it.
//! - `docs`: rewrite the generated reference (`docs/reference/`) from the node types and
//!   commands, and `docs/penumbra.html`, the single page with all the docs that the `?` on a
//!   node opens. `test` fails while any of it is out of date.
//! - `notices`: the third-party notices a build must ship with, written to
//!   `target/THIRD-PARTY-NOTICES.html` by cargo-about (`about.toml`, `about.hbs`). Fails when a
//!   dependency's licence is not accepted in `about.toml` or cannot be determined.
//! - `dist`: a release build for the machine it runs on, packed with everything it needs, the
//!   documentation, the examples, the content library and the beat network (`assets/models`):
//!   `target/dist/penumbra-VERSION-windows-x64.zip` on Windows,
//!   `penumbra-VERSION-linux-x64.tar.gz` on Linux and `penumbra-VERSION-macos-arm64.dmg` on
//!   macOS (named after the processor built on). The zip and the tar hold a folder with
//!   everything beside the executable, the disk image an app bundle (`macos.rs`), signed ad hoc
//!   and not notarized. On Windows the package holds `dxcompiler.dll` (DXC, the shader
//!   compiler wgpu's DX12 backend prefers), downloaded from Microsoft's release once. Not part
//!   of `ci`.
//! - `deb` (Linux): a Debian package of the folder the last `dist` made,
//!   `target/dist/penumbra-VERSION-linux-x64.deb` (`deb.rs`). Needs `dpkg-deb`. The release
//!   workflow does not build it.
//! - `dxc` (Windows): puts `dxcompiler.dll` into `target/debug/` and `target/release/`, so the
//!   builds `cargo run` starts compile shaders with DXC too. Without it they use FXC, which is
//!   several times slower.
//! - `mcp`: a release build of `penumbra-cli` copied to `target/mcp/`, the place an MCP client
//!   configuration should point at. A running MCP server locks its exe, and every Claude Code
//!   session runs one, so a server started from `target/release/` blocks every later release
//!   build. The copy is renamed aside while it runs and replaced; the running servers keep the
//!   old file until their session reconnects.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

#[cfg(target_os = "linux")]
mod deb;
#[cfg(windows)]
mod dxc;
#[cfg(target_os = "macos")]
mod macos;
mod stress;

const LINUX_TARGET: &str = "x86_64-unknown-linux-gnu";

/// Native link libraries that cannot be found when checking for Linux from Windows. Declaring
/// them through `--config` overrides the sys crates' build scripts. Passed on the command line
/// rather than kept in `.cargo/config.toml`, so normal builds on a real Linux machine still run the
/// build scripts.
const LINUX_LINK_OVERRIDES: &[&str] = &[
    "target.x86_64-unknown-linux-gnu.alsa.rustc-link-lib=[\"asound\"]",
    "target.x86_64-unknown-linux-gnu.libudev.rustc-link-lib=[\"udev\"]",
];

/// Which crates may not reach which: (crate, forbidden dependencies). `core`, `graph` and
/// `project` stay headless; `gpu`, `ops` and `engine` use wgpu but no UI. `system` is OS code and
/// `video` decodes files, both without GPU or windows; `output` has windows (winit) but no egui.
/// `script` and `pyhost` (Python) `audio` (input devices, analysis), `midi` (MIDI devices), `dmx` (serial port, UDP) and
/// `camera` (capture devices), `track` (blob tracking), `record` (movie encoding) and `net`
/// (serial ports, UDP and TCP) are headless too.
const UI: &[&str] = &["egui", "eframe", "egui-wgpu", "egui-winit", "winit"];
const EGUI: &[&str] = &["egui", "eframe", "egui-wgpu", "egui-winit"];
const UI_AND_GPU: &[&str] = &["egui", "eframe", "egui-wgpu", "egui-winit", "winit", "wgpu"];
const LAYERS: &[(&str, &[&str])] = &[
    ("penumbra-core", UI_AND_GPU),
    ("penumbra-graph", UI_AND_GPU),
    ("penumbra-project", UI_AND_GPU),
    ("penumbra-gpu", UI),
    ("penumbra-ops", UI),
    ("penumbra-engine", UI),
    ("penumbra-system", UI_AND_GPU),
    ("penumbra-video", UI_AND_GPU),
    ("penumbra-calib", UI_AND_GPU),
    ("penumbra-mesh", UI_AND_GPU),
    ("fbx-reader", UI_AND_GPU),
    ("penumbra-osc", UI_AND_GPU),
    ("penumbra-net", UI_AND_GPU),
    ("penumbra-http", UI_AND_GPU),
    ("penumbra-midi", UI_AND_GPU),
    ("penumbra-audio", UI_AND_GPU),
    ("penumbra-nn", UI_AND_GPU),
    ("penumbra-dmx", UI_AND_GPU),
    ("penumbra-record", UI_AND_GPU),
    ("penumbra-camera", UI_AND_GPU),
    ("penumbra-track", UI_AND_GPU),
    ("penumbra-script", UI_AND_GPU),
    ("penumbra-pyhost", UI_AND_GPU),
    ("penumbra-screen", UI),
    ("penumbra-spout", UI),
    ("penumbra-ndi", UI),
    ("penumbra-output", EGUI),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let task = args.first().map_or("ci", String::as_str);
    let result = match task {
        "ci" => ci(),
        "fmt" => fmt(),
        "clippy" => clippy(),
        "test" => test(),
        "slow" => slow(),
        "stress" => root().and_then(|root| stress::run(root, args.get(1..).unwrap_or_default())),
        "linux" => linux(),
        "layers" => layers(),
        "bless" => bless(),
        "docs" => docs(),
        "notices" => notices(),
        "dist" => dist(),
        "mcp" => mcp(),
        #[cfg(target_os = "linux")]
        "deb" => root()
            .and_then(|root| deb::pack(root, &dist_platform()?, env!("CARGO_PKG_VERSION")))
            .map(|package| eprintln!("xtask: {} written", package.display())),
        #[cfg(windows)]
        "dxc" => root().and_then(dxc::install),
        other => Err(format!(
            "unknown task `{other}`; tasks: ci, fmt, clippy, test, slow, stress, linux, layers, bless, docs, notices, dist, deb, mcp, dxc"
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

fn ci() -> Result<(), String> {
    let start = Instant::now();
    fmt()?;
    clippy()?;
    test()?;
    linux()?;
    unless_unchanged("layers", layers_key(), layers)?;
    unless_unchanged("notices", notices_key(), notices)?;
    eprintln!("xtask: ci passed in {:.0} s", start.elapsed().as_secs_f64());
    Ok(())
}

fn fmt() -> Result<(), String> {
    cargo(&["fmt", "--all", "--check"])
}

fn clippy() -> Result<(), String> {
    cargo(&["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"])
}

fn test() -> Result<(), String> {
    cargo(&["test", "--workspace", "--exclude", "penumbra-ui"])?;
    test_ui()
}

/// The tests of `penumbra-ui`, each in a process of its own, as many at once as there are cores.
/// These tests drive the whole UI on the software adapter. One process runs only one of them at a
/// time, because two software devices compiling shaders at once can crash it, so in a single
/// process they would take five times as long.
fn test_ui() -> Result<(), String> {
    let start = Instant::now();
    let dir = root()?.join("crates").join("ui");
    let exe = ui_test_exe()?;
    let listed = Command::new(&exe)
        .arg("--list")
        .current_dir(&dir)
        .output()
        .map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
    let text = String::from_utf8_lossy(&listed.stdout);
    let names: Vec<&str> = text.lines().filter_map(|l| l.strip_suffix(": test")).collect();
    if !listed.status.success() || names.is_empty() {
        return Err(format!("no tests listed by {}", exe.display()));
    }
    eprintln!("xtask: penumbra-ui: {} tests, one process each", names.len());

    let next = AtomicUsize::new(0);
    let run_all = || {
        let mut failed = Vec::new();
        while let Some(name) = names.get(next.fetch_add(1, Ordering::Relaxed)) {
            let run = Command::new(&exe)
                .args(["--exact", name])
                .current_dir(&dir)
                .env("CARGO_MANIFEST_DIR", &dir)
                .output();
            match run {
                Ok(o) if o.status.success() => {}
                Ok(o) => {
                    eprintln!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
                    failed.push((*name).to_string());
                }
                Err(e) => {
                    eprintln!("cannot run {name}: {e}");
                    failed.push((*name).to_string());
                }
            }
        }
        failed
    };
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let failed: Vec<String> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..cores).map(|_| s.spawn(run_all)).collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_else(|_| vec!["a thread of xtask itself".to_string()]))
            .collect()
    });
    if !failed.is_empty() {
        return Err(format!("penumbra-ui: {} failed: {}", failed.len(), failed.join(", ")));
    }
    eprintln!("xtask: penumbra-ui: passed in {:.0} s", start.elapsed().as_secs_f64());
    Ok(())
}

/// Builds the test program of `penumbra-ui` and says where it is.
fn ui_test_exe() -> Result<PathBuf, String> {
    test_exes("penumbra-ui", &["--lib"])?
        .into_iter()
        .next()
        .ok_or_else(|| "cargo named no test program of penumbra-ui".to_string())
}

/// Builds the test programs of `package` (those `which` picks) and says where they are.
fn test_exes(package: &str, which: &[&str]) -> Result<Vec<PathBuf>, String> {
    let mut args = vec!["test", "-p", package, "--no-run", "--message-format=json"];
    args.extend(which);
    eprintln!("xtask: cargo {}", args.join(" "));
    let built = cargo_command()
        .args(&args)
        .current_dir(root()?)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !built.status.success() {
        return Err(format!("`cargo {}` failed ({})", args.join(" "), built.status));
    }
    let text = String::from_utf8_lossy(&built.stdout);
    Ok(text
        .lines()
        // Not the crate's own programs, which cargo builds beside the tests.
        .filter(|line| line.contains("\"test\":true}"))
        .filter_map(|line| {
            let (_, rest) = line.split_once("\"executable\":\"")?;
            let (path, _) = rest.split_once('"')?;
            Some(PathBuf::from(path.replace("\\\\", "\\")))
        })
        .collect())
}

fn slow() -> Result<(), String> {
    cargo(&["test", "-p", "penumbra-ops", "--lib", "--", "--ignored", "audio::beat_grid_tests", "::slow::"])?;
    cargo(&["test", "-p", "penumbra-gpu", "--lib", "--", "--ignored", "::slow::"])
}

fn bless() -> Result<(), String> {
    let args = ["test", "-p", "penumbra-ops", "golden"];
    eprintln!("xtask: PENUMBRA_BLESS=1 cargo {}", args.join(" "));
    let status = cargo_command()
        .args(args)
        .env("PENUMBRA_BLESS", "1")
        .status()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() {
        return Err(format!("blessing failed ({status})"));
    }
    eprintln!(
        "xtask: golden images rewritten; check `git diff --stat crates/ops/tests/golden` and look at them"
    );
    Ok(())
}

fn docs() -> Result<(), String> {
    let args = ["test", "-p", "penumbra-ui", "reference_docs_are_current"];
    eprintln!("xtask: PENUMBRA_BLESS=1 cargo {}", args.join(" "));
    let status = cargo_command()
        .args(args)
        .env("PENUMBRA_BLESS", "1")
        .status()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() {
        return Err(format!("writing the reference failed ({status})"));
    }
    eprintln!("xtask: reference rewritten; check `git diff docs/reference docs/penumbra.html`");
    Ok(())
}

fn root() -> Result<&'static Path, String> {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().ok_or_else(|| "xtask has no parent directory".into())
}

fn notices() -> Result<(), String> {
    let root = root()?;
    let template = root.join("about.hbs");
    let out = notices_file(root);
    let (template, out) = (template.to_string_lossy(), out.to_string_lossy());
    let args = ["about", "generate", "--workspace", "--locked", "--fail", "-o", &out, &template];
    eprintln!("xtask: cargo {}", args.join(" "));
    let status = cargo_command()
        .args(args)
        .current_dir(root)
        .status()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() {
        return Err(format!(
            "generating the notices failed ({status})\n(if cargo-about is missing: `cargo install cargo-about --locked --features cli`)"
        ));
    }
    eprintln!("xtask: notices written to {out}");
    Ok(())
}

fn notices_file(root: &Path) -> std::path::PathBuf {
    root.join("target").join("THIRD-PARTY-NOTICES.html")
}

/// Runs `step` unless it passed before with exactly the same inputs. `key` hashes everything the
/// step reads (`None`: something could not be read, so the step runs); the key of the last pass
/// is kept in `target/xtask-NAME.inputs`.
fn unless_unchanged(name: &str, key: Option<String>, step: fn() -> Result<(), String>) -> Result<(), String> {
    let stamp = root()?.join("target").join(format!("xtask-{name}.inputs"));
    if let Some(key) = &key
        && std::fs::read_to_string(&stamp).is_ok_and(|s| s == *key)
    {
        eprintln!("xtask: {name}: inputs unchanged since it last passed");
        return Ok(());
    }
    step()?;
    if let Some(key) = key {
        if let Some(dir) = stamp.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        std::fs::write(&stamp, key).map_err(|e| format!("cannot write {}: {e}", stamp.display()))?;
    }
    Ok(())
}

/// What `layers` reads: cargo's version, `Cargo.lock`, every manifest in the workspace and the
/// layering rules themselves.
fn layers_key() -> Option<String> {
    inputs_key(&["--version"], &[], &format!("{LAYERS:?}"))
}

/// What `notices` reads: cargo-about's version, `Cargo.lock`, every manifest, `about.toml` and
/// `about.hbs`, plus the notices file itself, so a missing or overwritten file is made again. The
/// crate sources behind a locked version or git revision do not change. cargo-about takes about
/// ten seconds on all cores, so this is worth skipping.
fn notices_key() -> Option<String> {
    let root = root().ok()?;
    let files = [root.join("about.toml"), root.join("about.hbs"), notices_file(root)];
    inputs_key(&["about", "--version"], &files, "")
}

/// A hash of the output of `cargo VERSION_ARGS`, `Cargo.lock`, every manifest in the workspace,
/// `files` and `extra`. `None` when any of it cannot be read.
fn inputs_key(version_args: &[&str], files: &[std::path::PathBuf], extra: &str) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let root = root().ok()?;
    let version = cargo_command().args(version_args).output().ok().filter(|o| o.status.success())?;
    let mut all =
        vec![root.join("Cargo.lock"), root.join("Cargo.toml"), root.join("xtask").join("Cargo.toml")];
    for group in ["crates", "apps"] {
        let mut members: Vec<_> = std::fs::read_dir(root.join(group))
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path().join("Cargo.toml")))
            .filter(|p| p.is_file())
            .collect();
        members.sort();
        all.extend(members);
    }
    all.extend(files.iter().cloned());
    let mut hasher = std::hash::DefaultHasher::new();
    version.stdout.hash(&mut hasher);
    extra.hash(&mut hasher);
    for file in &all {
        file.hash(&mut hasher);
        std::fs::read(file).ok()?.hash(&mut hasher);
    }
    Some(format!("{:016x}", hasher.finish()))
}

/// The Windows target, named explicitly so that the static CRT applies to the shipped binaries
/// only, not to build scripts and proc macros.
const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";

/// The programs and what ships beside them, from the target directory.
#[cfg(windows)]
const DIST_BINARIES: &[&str] = &["penumbra.exe", "penumbra-cli.exe", "pyhost.dll"];
#[cfg(target_os = "macos")]
const DIST_BINARIES: &[&str] = &["penumbra", "penumbra-cli", "libpyhost.dylib"];
#[cfg(not(any(windows, target_os = "macos")))]
const DIST_BINARIES: &[&str] = &["penumbra", "penumbra-cli", "libpyhost.so"];

/// The README and the notes for Claude Code that ship in the folder, per system.
#[cfg(windows)]
const DIST_TEXTS: (&str, &str) = (include_str!("../dist/README.txt"), include_str!("../dist/CLAUDE.md"));
#[cfg(target_os = "macos")]
const DIST_TEXTS: (&str, &str) =
    (include_str!("../dist/README-macos.txt"), include_str!("../dist/CLAUDE-unix.md"));
#[cfg(not(any(windows, target_os = "macos")))]
const DIST_TEXTS: (&str, &str) =
    (include_str!("../dist/README-linux.txt"), include_str!("../dist/CLAUDE-unix.md"));

/// The package's name after the version: the system and the processor it is built for.
fn dist_platform() -> Result<String, String> {
    let os = match std::env::consts::OS {
        "windows" => return Ok("windows-x64".into()),
        "macos" => "macos",
        "linux" => "linux",
        other => return Err(format!("dist does not build for {other}")),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => return Err(format!("dist does not build for {other}")),
    };
    Ok(format!("{os}-{arch}"))
}

/// Scripts beside the exe that add and remove the folder entry in Explorer's right-click menu.
/// They read the exe's place when they run, since a zip can be unpacked anywhere.
const EXPLORER_MENU_SCRIPTS: &[(&str, &str)] = &[
    ("Add to Explorer menu.cmd", include_str!("../dist/Add to Explorer menu.cmd")),
    ("Remove from Explorer menu.cmd", include_str!("../dist/Remove from Explorer menu.cmd")),
];

fn dist() -> Result<(), String> {
    let platform = dist_platform()?;
    let root = root()?;
    notices()?;

    // On Windows a static C runtime, so the exe does not need the Visual C++ redistributable,
    // which a fresh Windows may lack. pyhost is built explicitly: the app's build makes only its
    // rlib.
    let mut args = vec!["build", "--release", "--locked"];
    if cfg!(windows) {
        args.extend(["--target", WINDOWS_TARGET]);
    }
    let packages = ["-p", "penumbra", "-p", "penumbra-cli", "-p", "penumbra-pyhost"];
    eprintln!("xtask: cargo {} {}", args.join(" "), packages.join(" "));
    let status = cargo_command()
        .args(args)
        .args(packages)
        .env("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS", "-C target-feature=+crt-static")
        .current_dir(root)
        .status()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() {
        return Err(format!("the release build failed ({status})"));
    }

    let version = env!("CARGO_PKG_VERSION");
    let name = format!("penumbra-{version}-{platform}");
    let dist = root.join("target").join("dist");
    let stage = dist.join(&name);
    if stage.exists() {
        std::fs::remove_dir_all(&stage).map_err(|e| format!("cannot clear {}: {e}", stage.display()))?;
    }
    // Where the programs go and where everything they read goes: one folder, except in an app.
    #[cfg(target_os = "macos")]
    let (programs, shared) = (macos::programs(&stage), macos::resources(&stage));
    #[cfg(not(target_os = "macos"))]
    let (programs, shared) = (stage.clone(), stage.clone());
    for dir in [&programs, &shared] {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }

    let release = if cfg!(windows) {
        root.join("target").join(WINDOWS_TARGET).join("release")
    } else {
        root.join("target").join("release")
    };
    let mut files: Vec<(PathBuf, PathBuf)> =
        DIST_BINARIES.iter().map(|f| (release.join(f), programs.join(f))).collect();
    files.push((notices_file(root), shared.join("THIRD-PARTY-NOTICES.html")));
    for licence in ["LICENSE-MIT", "LICENSE-APACHE"] {
        files.push((root.join(licence), shared.join(licence)));
    }
    #[cfg(windows)]
    let dxc = dxc::fetch(root)?;
    #[cfg(windows)]
    files.extend(dxc::FILES.iter().map(|(inside, name)| (dxc.join(inside), programs.join(name))));
    for (from, to) in &files {
        std::fs::copy(from, to).map_err(|e| format!("cannot copy {}: {e}", from.display()))?;
    }
    // On Windows its line endings, whatever the checkout has: the README is for people opening
    // it in whatever editor a double-click picks.
    let (readme, claude) = DIST_TEXTS;
    let mut readme = readme.replace("{version}", version).replace("\r\n", "\n");
    if cfg!(windows) {
        readme = readme.replace('\n', "\r\n");
    }
    std::fs::write(stage.join("README.txt"), readme).map_err(|e| format!("cannot write README.txt: {e}"))?;
    if cfg!(windows) {
        // Windows line endings: cmd.exe misreads labels and blocks in a batch file with bare LF.
        for (name, text) in EXPLORER_MENU_SCRIPTS {
            let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
            std::fs::write(stage.join(name), text).map_err(|e| format!("cannot write {name}: {e}"))?;
        }
    }
    // For a Claude Code session started in the unpacked folder, which reads CLAUDE.md on its own.
    // On macOS the README says where it is: nothing may be written in the app, so a session
    // starts elsewhere.
    std::fs::write(shared.join("CLAUDE.md"), claude).map_err(|e| format!("cannot write CLAUDE.md: {e}"))?;

    // The documentation of exactly this version, readable offline. Getting started shows the
    // screenshot by a path relative to docs/, so it keeps that place.
    copy_dir(&root.join("docs"), &shared.join("docs"))?;
    copy_dir(&root.join("examples"), &shared.join("examples"))?;
    // The content library: components with their shaders, offered in the add dialog.
    copy_dir(&root.join("library"), &shared.join("library"))?;
    std::fs::create_dir_all(shared.join("assets")).map_err(|e| format!("cannot create assets: {e}"))?;
    let shot = root.join("assets").join("screenshot.png");
    std::fs::copy(&shot, shared.join("assets").join("screenshot.png"))
        .map_err(|e| format!("cannot copy {}: {e}", shot.display()))?;
    // The beat tracker's network and its licence. All of these are found at run time by
    // `penumbra_core::shipped`.
    copy_dir(&root.join("assets").join("models"), &shared.join("assets").join("models"))?;

    #[cfg(target_os = "macos")]
    let package = {
        let image = dist.join(format!("{name}.dmg"));
        macos::pack(root, &stage, &image, version, DIST_BINARIES)?;
        image
    };
    #[cfg(not(target_os = "macos"))]
    let package = archive(&dist, &name)?;
    eprintln!("xtask: {} written", package.display());
    Ok(())
}

/// Packs the folder `name` in `dist`: a zip on Windows, a gzipped tar elsewhere.
#[cfg(not(target_os = "macos"))]
fn archive(dist: &Path, name: &str) -> Result<PathBuf, String> {
    // Windows' own tar (bsdtar) writes zip archives, `-a` picks the format from the extension.
    // Named by full path: the GNU tar of Git for Windows may come first on PATH and cannot.
    // Elsewhere a gzipped tar, which keeps the executables' permission to run.
    let (tar, flags, extension) = if cfg!(windows) {
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        (Path::new(&system).join("System32").join("tar.exe"), ["-a", "-cf"].as_slice(), "zip")
    } else {
        (PathBuf::from("tar"), ["-czf"].as_slice(), "tar.gz")
    };
    let zip = dist.join(format!("{name}.{extension}"));
    if zip.exists() {
        std::fs::remove_file(&zip).map_err(|e| format!("cannot remove {}: {e}", zip.display()))?;
    }
    let status = Command::new(&tar)
        .args(flags)
        .arg(&zip)
        .arg(name)
        .current_dir(dist)
        .status()
        .map_err(|e| format!("cannot run tar: {e}"))?;
    if !status.success() {
        return Err(format!("packing failed ({status})"));
    }
    Ok(zip)
}

/// What `penumbra-cli` needs beside it to run; the DLL is loaded only by script nodes, which
/// the MCP server does not run, so a locked DLL is no error.
const MCP_FILES: &[(&str, bool)] = &[("penumbra-cli.exe", true), ("pyhost.dll", false)];

fn mcp() -> Result<(), String> {
    let root = root()?;
    let release = root.join("target").join("release");
    let dir = root.join("target").join("mcp");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // A server started from the build output (the set-up before this task existed) locks the
    // exe there too, and cargo cannot replace it; moved aside, the link step writes a new one.
    move_aside(&release.join("penumbra-cli.exe"))?;
    cargo(&["build", "--release", "-p", "penumbra-cli", "-p", "penumbra-pyhost"])?;
    for (file, required) in MCP_FILES {
        let from = release.join(file);
        let to = dir.join(file);
        move_aside(&to)?;
        match std::fs::copy(&from, &to) {
            Ok(_) => {}
            Err(e) if !required => eprintln!("xtask: {} not copied: {e}", from.display()),
            Err(e) => return Err(format!("cannot copy {}: {e}", from.display())),
        }
    }
    eprintln!("xtask: MCP server at {}", dir.join("penumbra-cli.exe").display());
    eprintln!("xtask: running sessions keep the old server until they reconnect (/mcp in Claude Code)");
    Ok(())
}

/// Renames `path` to `<name>.<time>.old` when it exists. A file a running process holds cannot
/// be overwritten or deleted, but it can be renamed. Earlier `.old` files beside it are removed
/// where nothing holds them any more.
fn move_aside(path: &Path) -> Result<(), String> {
    let Some(parent) = path.parent() else { return Ok(()) };
    let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            let stale = entry.path();
            let stale_name = stale.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
            if stale_name.starts_with(&format!("{name}.")) && stale_name.ends_with(".old") {
                let _ = std::fs::remove_file(&stale);
            }
        }
    }
    if !path.exists() {
        return Ok(());
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let aside = parent.join(format!("{name}.{stamp}.old"));
    std::fs::rename(path, &aside).map_err(|e| format!("cannot move {} aside: {e}", path.display()))
}

/// Copies a directory tree of plain files.
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("cannot create {}: {e}", to.display()))?;
    let entries = std::fs::read_dir(from).map_err(|e| format!("cannot read {}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", from.display()))?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &target)?;
        } else {
            std::fs::copy(&path, &target).map_err(|e| format!("cannot copy {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

fn linux() -> Result<(), String> {
    let mut args = vec!["clippy", "--workspace", "--all-targets", "--target", LINUX_TARGET];
    for o in LINUX_LINK_OVERRIDES {
        args.extend(["--config", o]);
    }
    args.extend(["--", "-D", "warnings"]);
    cargo(&args).map_err(|e| format!("{e}\n(if the target is missing: `rustup target add {LINUX_TARGET}`)"))
}

fn layers() -> Result<(), String> {
    eprintln!("xtask: layers");
    let mut broken = Vec::new();
    for (krate, forbidden) in LAYERS {
        let out = cargo_command()
            .args(["tree", "--quiet", "-p", krate, "-e", "normal", "--target", "all"])
            .args(["--prefix", "none", "--format", "{p}"])
            .output()
            .map_err(|e| format!("cannot run cargo tree: {e}"))?;
        if !out.status.success() {
            return Err(format!("cargo tree -p {krate} failed: {}", String::from_utf8_lossy(&out.stderr)));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        for name in text.lines().filter_map(|l| l.split_whitespace().next()) {
            if forbidden.contains(&name) && !broken.iter().any(|(k, n)| k == krate && n == name) {
                broken.push((*krate, name.to_string()));
            }
        }
    }
    if broken.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = broken.iter().map(|(k, n)| format!("{k} depends on {n}")).collect();
    Err(format!("layering violated:\n  {}", list.join("\n  ")))
}

fn cargo_bin() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".into())
}

/// A cargo command with the `PATH` of the shell that started `cargo xtask`.
///
/// `cargo xtask` runs through `cargo run`, which puts the target directory and the toolchain's
/// library directory in front of `PATH`. pyo3's build script reruns whenever `PATH` changes, so
/// with that `PATH` passed on, every `cargo` command typed in between and the next `cargo xtask`
/// would each rebuild pyo3 and all crates above it.
fn cargo_command() -> Command {
    let mut command = Command::new(cargo_bin());
    if let Some(path) = shell_path() {
        command.env("PATH", path);
    }
    command
}

/// `PATH` without the leading entries `cargo run` added: directories in the target directory
/// this program runs from and the toolchain's `rustlib`. `None` when there is nothing to remove.
fn shell_path() -> Option<std::ffi::OsString> {
    let path = std::env::var_os("PATH")?;
    let exe = std::env::current_exe().ok()?;
    let target = exe.parent()?.parent()?;
    let entries: Vec<std::path::PathBuf> = std::env::split_paths(&path).collect();
    let added = entries
        .iter()
        .take_while(|p| p.starts_with(target) || p.components().any(|c| c.as_os_str() == "rustlib"))
        .count();
    if added == 0 {
        return None;
    }
    std::env::join_paths(entries.get(added..)?).ok()
}

fn cargo(args: &[&str]) -> Result<(), String> {
    eprintln!("xtask: cargo {}", args.join(" "));
    let status = cargo_command().args(args).status().map_err(|e| format!("cannot run cargo: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("`cargo {}` failed ({status})", args.join(" "))) }
}
