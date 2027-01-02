//! penumbra app. Started without arguments it opens the project open last (the demo project
//! when there is none or it no longer opens; the demo and the examples are made afresh on
//! every open, so this one too), the control channel and a window, plus a
//! fullscreen output window per display that an active `out.projector` names.
//!
//! Arguments: `--project DIR` (project directory; a folder without a project gets one after a yes
//! to the question the app asks first; default: the project open last, else the demo project in the user's data directory; the project menu opens others
//! while it runs), `--port N`
//! (control channel port, default from `PENUMBRA_PORT` or 9880), `--fresh` (discard what
//! feedback loops, caches and other nodes kept from the last run; locked nodes keep their
//! outputs).
//!
//! `--headless SCRIPT` runs the UI without a window, driven by a script of control-channel
//! requests (see `penumbra_ui::headless`), prints each reply and exits; `ui.screenshot` in
//! the script saves what the window would show. Without `--project` it works on a fresh copy
//! of the demo in the temp directory, so the real demo project is left alone. `--software`
//! renders on WARP instead of the GPU, `--size WxH` sets the window size in points, `--scale F`
//! the pixels per point (2 draws the same layout at twice the resolution each way). A headless
//! run plays no sound on a device (its frames come too slowly for a speaker); `--speakers` lets
//! `out.audio` open its devices after all. A headless run leaves the project folder as it found
//! it: it writes `project.ron` only when the script calls `project.save`, and neither the editor
//! layout nor a state snapshot unless the script asks for one. `--save` makes it save like the
//! app does (autosave, the save on closing, the layout and the periodic state snapshot).
//! `--no-save` names the default and is accepted for scripts written when saving was.
//!
//! When the GPU device is lost or the editor window fails, the app records it in
//! `gpu-lost.json` in its data directory, shows a message box (not with
//! `PENUMBRA_NO_CRASH_DIALOG` set) and exits with code 3; the next start opens the project with
//! the clock stopped and says why (see `host`). In show mode (`show.lock`, kept in
//! `show-mode.json` there) it starts itself again instead, with `--after-crash-of PID`: the new
//! process waits for the old one to end and opens the project with the clock running. When the
//! window did not open at all (no GPU yet), it does so after a growing delay, counted with
//! `--failed-starts N`.

mod host;
mod log_out;
mod window_memory;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eframe::egui;
use penumbra_core::lock;
use penumbra_engine::{Engine, control, projects};
use penumbra_project::{Content, FILE_NAME, Session};
use penumbra_ui::{AppOptions, Bridge, PenumbraApp};
use serde_json::Value;

fn main() -> std::process::ExitCode {
    log_out::init();
    let _last_lines = LastLines;
    // The commit the build script found, for the About window and `app.about`.
    penumbra_ui::about::set_build(option_env!("PENUMBRA_COMMIT"), option_env!("PENUMBRA_COMMIT_DATE"));
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Lets the last log lines out when `main` ends, by a panic too.
struct LastLines;

impl Drop for LastLines {
    fn drop(&mut self) {
        log_out::flush();
    }
}

/// The project open when the app last ran, if there is one and it opens; `None` for the demo.
/// The demo itself goes the demo's way below. An example's copy is made afresh first; if that
/// fails (the shipped examples are gone), the copy opens as it is.
fn open_last(types: &Arc<penumbra_graph::NodeTypes>) -> Option<Session> {
    let file = projects::default_recent_file().ok()?;
    let dir = projects::read_last(&file)?;
    if projects::is_demo(&dir) {
        return None;
    }
    let template = projects::refresh(&dir, types).unwrap_or_else(|e| {
        log::warn!("cannot make {} afresh: {e}; opening it as it is", dir.display());
        Content::default()
    });
    match Session::open(&dir, types.clone(), &template) {
        Ok(session) => Some(session),
        Err(e) => {
            log::warn!("cannot open the last project {}: {e}; opening the demo", dir.display());
            None
        }
    }
}

struct Args {
    port: u16,
    project: Option<PathBuf>,
    headless: Option<PathBuf>,
    software: bool,
    size: Option<[f32; 2]>,
    /// Pixels per point of a headless run.
    scale: Option<f32>,
    fresh: bool,
    /// A headless run may play on the output devices.
    speakers: bool,
    /// A headless run saves like the app does (`--save`); without it, only `project.save` writes.
    save: bool,
    /// `--no-save`: the headless default, said out loud.
    no_save: bool,
    /// Started again by show mode after this process crashed (`--after-crash-of PID`).
    after_crash_of: Option<u32>,
    /// How many starts in a row had failed before this one (`--failed-starts N`, from show mode).
    failed_starts: u32,
}

/// The folder to ask about before opening it: `--project` named one without a project, and
/// someone is there to answer. A headless run and a restart in show mode must not wait for a
/// click.
fn folder_to_confirm(args: &Args) -> Option<&Path> {
    if args.headless.is_some() || args.after_crash_of.is_some() {
        return None;
    }
    let dir = args.project.as_deref()?;
    (!dir.join(FILE_NAME).exists()).then_some(dir)
}

/// Opening a project writes its file at once, so a wrong folder has to be caught before that.
fn confirmed_new_project(dir: &Path) -> bool {
    let answer = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Info)
        .set_title("penumbra")
        .set_description(format!(
            "This folder has no penumbra project yet. Create one here?\n\n{}",
            dir.display()
        ))
        .set_buttons(rfd::MessageButtons::YesNo)
        .show();
    matches!(answer, rfd::MessageDialogResult::Yes)
}

fn run() -> Result<(), String> {
    let args = parse_args(std::env::args().skip(1))?;
    if let Some(dir) = &args.project
        && (args.headless.is_none() || args.save)
    {
        projects::refuse_bundle(dir).map_err(|e| e.0)?;
    }
    if let Some(dir) = folder_to_confirm(&args)
        && !confirmed_new_project(dir)
    {
        log::info!("no project made in {}", dir.display());
        return Ok(());
    }
    if args.headless.is_some() && !args.speakers {
        // Before the project opens, so no bus ever opens a device.
        penumbra_engine::keep_off_devices();
    }
    if let Some(pid) = args.after_crash_of {
        // The crashed process still holds the port and the output windows until it is gone.
        log::info!("started again by show mode; waiting for process {pid} to end");
        if !penumbra_system::process::wait_for_exit(pid, AFTER_CRASH_WAIT) {
            log::warn!("process {pid} has not ended after {} s; starting anyway", AFTER_CRASH_WAIT.as_secs());
        }
    }
    let types = Arc::new(penumbra_ops::builtin_types().map_err(|e| e.to_string())?);
    let mut scratch = None;
    let session = match (&args.project, &args.headless) {
        // The show ran from this project a moment ago: a file that is not there now is waited
        // for, where a normal start would make a new project.
        (Some(dir), None) if args.after_crash_of.is_some() => Session::open_existing(dir, types),
        (Some(dir), _) => Session::open(dir, types, &Content::default()).map_err(|e| e.to_string())?,
        (None, Some(_)) => {
            let dir = std::env::temp_dir().join("penumbra").join(format!("headless-{}", std::process::id()));
            // A leftover from an earlier run with the same process id would not be the demo.
            let _ = std::fs::remove_dir_all(&dir);
            scratch = Some(dir.clone());
            let template = projects::prepare_demo(&dir, &types).map_err(|e| e.0)?;
            Session::open(&dir, types, &template).map_err(|e| e.to_string())?
        }
        (None, None) => match open_last(&types) {
            Some(session) => session,
            None => {
                let dir = projects::demo_dir().map_err(|e| format!("{e}; pass --project DIR"))?;
                let template = projects::fresh_demo(&dir, &types).map_err(|e| e.0)?;
                Session::open(&dir, types, &template).map_err(|e| e.to_string())?
            }
        },
    };
    if args.headless.is_some() && !args.save {
        session.set_autosave(false);
        log::info!("headless without --save: the project folder is written only where the script asks");
    }
    let dir = session.dir().to_path_buf();
    let session = Arc::new(session);
    log::info!("project: {}", session.file().display());
    // Before the engine starts, which is when Python is looked for.
    match penumbra_engine::script_choice::default_file() {
        Ok(file) => penumbra_engine::script_choice::load(file),
        Err(e) => log::warn!("a Python chosen for script nodes is not kept across restarts: {e}"),
    }
    let engine = Engine::start(session).map_err(|e| e.to_string())?;
    let instance: host::InstanceSlot = Arc::new(Mutex::new(None));
    close_with_console(&engine, &instance, args.headless.is_some());
    engine.set_shipped_library(penumbra_engine::components::shipped_source());
    if args.fresh {
        // Before the GPU arrives, so the start restore leaves the state out.
        engine.state().start_fresh(engine.session().dir());
    }

    if let Some(script) = &args.headless {
        let result = headless(&engine, script, &args);
        engine.shutdown();
        if let Some(dir) = scratch {
            let _ = std::fs::remove_dir_all(dir);
        }
        return result;
    }

    match projects::default_recent_file() {
        Ok(file) => engine.set_recent_file(Some(file)),
        Err(e) => log::warn!("no list of recent projects: {e}"),
    }
    match penumbra_engine::show::default_file() {
        Ok(file) => {
            if engine.set_show_file(Some(file)) {
                log::info!("show mode is on: the project is locked");
            }
        }
        Err(e) => log::warn!("show mode is not kept across restarts: {e}"),
    }
    after_crash(&engine, args.after_crash_of.is_some());
    engine.remember(&dir);

    let (bridge, requests) = Bridge::new();
    // The app with a window: the `?` buttons and `help.open` may start the browser.
    bridge.allow_browser();
    let mut registry = penumbra_engine::engine_registry(&engine);
    penumbra_ui::control::register(&mut registry, &bridge);
    let registry = Arc::new(registry);
    let handler = Arc::clone(&registry);
    let control = match control::serve(
        args.port,
        Arc::new(move |m: &str, p: &Value, a| handler.dispatch_as(m, p, a)),
    ) {
        Ok(addr) => {
            log::info!("control channel listening on {addr}");
            Ok(addr.port())
        }
        Err(e) => {
            // The editor still works without it; say so instead of refusing to start.
            log::error!("control channel unavailable on 127.0.0.1:{}: {e}", args.port);
            Err(format!("127.0.0.1:{}: {e}", args.port))
        }
    };

    let mut viewport =
        egui::ViewportBuilder::default().with_title("penumbra").with_inner_size([1600.0, 1000.0]);
    if let Some(icon) = app_icon() {
        viewport = viewport.with_icon(icon);
    }
    let mut options =
        eframe::NativeOptions { viewport, renderer: eframe::Renderer::Wgpu, ..Default::default() };
    // DX12 on Windows: with Vulkan, one shared device throttles the UI to the projectors' vsync
    // (measured). `WGPU_BACKEND` still overrides; Linux keeps Vulkan.
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        if cfg!(windows) && std::env::var_os("WGPU_BACKEND").is_none() {
            setup.instance_descriptor.backends = wgpu::Backends::DX12;
        }
        // A clean out-of-memory error near the GPU's budget, before the driver gets into trouble.
        setup.instance_descriptor.memory_budget_thresholds = penumbra_gpu::vram::memory_thresholds();
        // The same device serves the cook thread (textures up to 16384 pixels).
        setup.device_descriptor = Arc::new(penumbra_gpu::device_descriptor);
    }
    let result = run_window(&engine, instance, options, control, requests, bridge, args.failed_starts);
    // Normally done in `on_exit` already; repeated here for a window that failed to open.
    engine.shutdown();
    result
}

/// Ends the app properly when its console window is closed, also in show mode: Windows leaves
/// about 5 seconds, enough to finish the recordings and write what is unsaved. Ctrl+C and
/// Ctrl+Break end it as properly, in show mode only when pressed twice. A `headless` run ends at
/// once with Ctrl+C.
fn close_with_console(engine: &Arc<Engine>, instance: &host::InstanceSlot, headless: bool) {
    use penumbra_system::console::{CONFIRM, Event, Interrupts, Press, on_event};
    let (engine, instance) = (Arc::downgrade(engine), Arc::downgrade(instance));
    let interrupts = Mutex::new(Interrupts::default());
    let watched = on_event(move |event| {
        let Some(engine) = engine.upgrade() else { return event == Event::Closed };
        if event == Event::Closed {
            log::warn!("the console window was closed: closing penumbra");
            engine.shutdown_hurried();
            close_window(&instance);
            return true;
        }
        if headless {
            return false;
        }
        let show = engine.show_on() && !engine.shutting_down();
        let press = lock(&interrupts).press(std::time::Instant::now(), show);
        match press {
            Press::Same => {}
            Press::Ask => log::warn!(
                "Ctrl+C: the show is on and goes on. To end it, wait a second and press Ctrl+C again within {} seconds",
                CONFIRM.as_secs()
            ),
            Press::Close => {
                log::warn!(
                    "Ctrl+C: closing penumbra. Ctrl+C once more ends it at once, recordings unfinished"
                );
                let instance = instance.clone();
                // On a thread of its own, since the next Ctrl+C waits until this one is answered.
                let closing = std::thread::Builder::new().name("console-close".into()).spawn(move || {
                    engine.shutdown();
                    close_window(&instance);
                    // No window yet, or one that does not answer. Everything is saved by now.
                    std::process::exit(0);
                });
                if let Err(e) = closing {
                    log::error!("cannot close in good order: {e}");
                    return false;
                }
            }
            Press::Kill => {
                log::warn!("Ctrl+C again: ending penumbra at once");
                log_out::flush();
                return false;
            }
        }
        true
    });
    if let Err(e) = watched {
        log::warn!(
            "closing the console window or Ctrl+C will end penumbra without finishing recordings: {e}"
        );
    }
}

/// Closes the editor window, which does the rest (its layout, the outputs), and the process ends
/// with it. Returns when there is no window, or it did not end the process in time.
fn close_window(instance: &std::sync::Weak<Mutex<Option<(wgpu::Instance, egui::Context)>>>) {
    let ctx = instance.upgrade().and_then(|slot| lock(&slot).as_ref().map(|(_, ctx)| ctx.clone()));
    if let Some(ctx) = ctx {
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        log_out::flush();
        std::thread::sleep(CONSOLE_CLOSE);
    }
    log_out::flush();
}

/// Longer than Windows waits for a program whose console was closed.
const CONSOLE_CLOSE: std::time::Duration = std::time::Duration::from_secs(10);

/// How long a process started again by show mode waits for the crashed one to end.
const AFTER_CRASH_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Arms the crash marker for this run and, when the last run left one (a lost GPU device, a
/// failed editor window), stops the show clock before the first frame and says why: the
/// project file still holds whatever caused the crash, and running it at once would repeat it.
/// Started again by show mode (`restarted`), the clock runs on instead, at the frame it would
/// have reached without the crash; show mode's restart count is what stops a crash that repeats.
fn after_crash(engine: &Engine, restarted: bool) {
    let file = match penumbra_engine::crash::default_file() {
        Ok(file) => file,
        Err(e) => {
            log::warn!("no crash marker: {e}");
            return;
        }
    };
    let marker = penumbra_engine::crash::take(&file);
    if let Some(marker) = &marker
        && restarted
        && engine.show_on()
    {
        log::warn!("the last run ended abnormally ({}); show mode runs on", marker.reason);
        let fps = engine.view().time.map_or(60.0, |t| t.rate.as_f64());
        if let Some(frame) =
            penumbra_engine::crash::resume_frame(marker, penumbra_engine::show::now_ms(), fps)
        {
            engine.seek(frame);
        }
        engine.play(true);
        engine.set_notice(Some(penumbra_engine::crash::show_notice(marker)));
    } else if let Some(marker) = marker {
        log::warn!("the last run ended abnormally ({}); starting paused", marker.reason);
        engine.play(false);
        engine.set_notice(Some(penumbra_engine::crash::notice(&marker)));
    }
    engine.set_crash_marker(Some(file));
}

/// The window icon, chosen once at start for the taskbar's colour: a plain sphere on a light
/// taskbar, the sphere in a ring on a dark one or when the colour is unknown (the icon in the
/// exe). `None` leaves eframe's default, an empty icon the one the system shows by itself: a
/// macOS app has its own in the bundle, sharper than these pictures.
fn app_icon() -> Option<Arc<egui::IconData>> {
    if penumbra_core::shipped::bundle().is_some() {
        return Some(Arc::new(egui::IconData::default()));
    }
    let png: &[u8] = if penumbra_system::appearance::taskbar_is_light() == Some(true) {
        include_bytes!("../../../assets/app-icon/penumbra-light.png")
    } else {
        include_bytes!("../../../assets/app-icon/penumbra.png")
    };
    match eframe::icon_data::from_png_bytes(png) {
        Ok(icon) => Some(Arc::new(icon)),
        Err(e) => {
            log::warn!("no app icon: {e}");
            None
        }
    }
}

/// Runs the editor window and the output windows until the editor closes. The event loop is
/// ours, not eframe's, so the output windows' events stay with us (see `host`).
fn run_window(
    engine: &Arc<Engine>,
    instance: host::InstanceSlot,
    options: eframe::NativeOptions,
    control: Result<u16, String>,
    requests: std::sync::mpsc::Receiver<penumbra_ui::UiRequest>,
    bridge: Arc<Bridge>,
    failed_starts: u32,
) -> Result<(), String> {
    let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event()
        .build()
        .map_err(|e| format!("cannot start the event loop: {e}"))?;
    let slot = Arc::clone(&instance);
    let app_engine = Arc::clone(engine);
    let eframe_app = eframe::create_native(
        "penumbra",
        options,
        Box::new(move |cc| {
            if let Some(rs) = &cc.wgpu_render_state {
                *lock(&slot) = Some((rs.instance.clone(), cc.egui_ctx.clone()));
            }
            let window = penumbra_ui::window_place::default_file()
                .map_err(|e| log::warn!("the editor window's place is not kept: {e}"))
                .ok();
            let app_options = AppOptions {
                control,
                requests: Some(requests),
                bridge: Some(bridge),
                spacenav: true,
                window,
            };
            Ok(Box::new(PenumbraApp::new(cc, app_engine, app_options)))
        }),
        &event_loop,
    );
    // Show mode starts the app again after a crash with these (see `host::restart_args`).
    let args = std::env::args().skip(1).collect();
    let mut host = host::Host::new(eframe_app, Arc::clone(engine), instance, args, failed_starts);
    let result = event_loop.run_app(&mut host).map_err(|e| format!("the window failed: {e}"));
    host.outputs.shutdown();
    result
}

fn headless(engine: &Arc<Engine>, script: &Path, args: &Args) -> Result<(), String> {
    let text = std::fs::read_to_string(script).map_err(|e| format!("{}: {e}", script.display()))?;
    let mut options = penumbra_ui::headless::Options { software: args.software, ..Default::default() };
    if let Some(size) = args.size {
        options.size = size;
    }
    if let Some(scale) = args.scale {
        options.pixels_per_point = scale;
    }
    // Each reply as soon as its line is done, so whoever reads the output can follow the run.
    let mut stdout = std::io::stdout();
    penumbra_ui::headless::run_with(engine.clone(), &text, &options, &mut |method, reply| {
        use std::io::Write;
        if writeln!(stdout, "{method}: {reply}").and_then(|()| stdout.flush()).is_err() {
            log::warn!("cannot print the reply to {method}");
        }
    })
}

fn parse_size(text: &str) -> Result<[f32; 2], String> {
    let bad = || format!("--size wants WIDTHxHEIGHT in points, e.g. 1600x1000, not `{text}`");
    let (w, h) = text.split_once('x').ok_or_else(bad)?;
    let w: f32 = w.parse().map_err(|_| bad())?;
    let h: f32 = h.parse().map_err(|_| bad())?;
    if !(200.0..=8192.0).contains(&w) || !(200.0..=8192.0).contains(&h) {
        return Err(bad());
    }
    Ok([w, h])
}

/// Pixels per point from 0.5 to 4.
fn parse_scale(text: &str) -> Result<f32, String> {
    let bad = || format!("--scale wants pixels per point from 0.5 to 4, e.g. 2, not `{text}`");
    let v: f32 = text.parse().map_err(|_| bad())?;
    if !(0.5..=4.0).contains(&v) {
        return Err(bad());
    }
    Ok(v)
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut port = None;
    let mut parsed = Args {
        port: 0,
        project: None,
        headless: None,
        software: false,
        size: None,
        scale: None,
        fresh: false,
        speakers: false,
        save: false,
        no_save: false,
        after_crash_of: None,
        failed_starts: 0,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                let value = args.next().ok_or("--port needs a value")?;
                port = Some(control::parse_port(&value)?);
            }
            "--project" => {
                parsed.project = Some(PathBuf::from(args.next().ok_or("--project needs a directory")?))
            }
            "--headless" => {
                parsed.headless = Some(PathBuf::from(args.next().ok_or("--headless needs a script")?))
            }
            "--software" => parsed.software = true,
            "--fresh" => parsed.fresh = true,
            "--speakers" => parsed.speakers = true,
            "--save" => parsed.save = true,
            "--no-save" => parsed.no_save = true,
            "--after-crash-of" => {
                let value = args.next().ok_or("--after-crash-of needs a process id")?;
                parsed.after_crash_of = Some(
                    value
                        .parse()
                        .map_err(|_| format!("--after-crash-of wants a process id, not `{value}`"))?,
                );
            }
            "--failed-starts" => {
                let value = args.next().ok_or("--failed-starts needs a number")?;
                parsed.failed_starts =
                    value.parse().map_err(|_| format!("--failed-starts wants a number, not `{value}`"))?;
            }
            "--size" => parsed.size = Some(parse_size(&args.next().ok_or("--size needs WIDTHxHEIGHT")?)?),
            "--scale" => parsed.scale = Some(parse_scale(&args.next().ok_or("--scale needs a factor")?)?),
            other => {
                return Err(format!(
                    "unknown argument `{other}`; usage: penumbra [--project DIR] [--port N] [--fresh] \
                     [--headless SCRIPT [--software] [--size WxH] [--scale F] [--speakers] [--save]]"
                ));
            }
        }
    }
    if (parsed.save || parsed.no_save) && parsed.headless.is_none() {
        return Err("--save and --no-save work in a headless run only (--headless SCRIPT); the app with a window always saves".into());
    }
    if parsed.save && parsed.no_save {
        return Err("--save and --no-save contradict each other; a headless run without either saves nothing by itself".into());
    }
    parsed.port = match port {
        Some(p) => p,
        None => control::port_from_env()?,
    };
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn args(list: &[&str]) -> impl Iterator<Item = String> {
        list.iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn arguments() {
        assert_eq!(parse_args(args(&["--port", "1234"])).unwrap().port, 1234);
        assert!(parse_args(args(&["--port"])).is_err());
        assert!(parse_args(args(&["--port", "x"])).is_err());
        assert!(parse_args(args(&["--bogus"])).is_err());
        let a = parse_args(args(&["--project", "some/dir", "--port", "1"])).unwrap();
        assert_eq!(a.project, Some(PathBuf::from("some/dir")));
        assert!(parse_args(args(&["--project"])).is_err());
        let h = parse_args(args(&["--headless", "s.jsonl", "--software", "--size", "800x600"])).unwrap();
        assert_eq!(h.headless, Some(PathBuf::from("s.jsonl")));
        assert!(h.software);
        assert_eq!(h.size, Some([800.0, 600.0]));
        assert!(parse_args(args(&["--size", "huge"])).is_err());
        assert!(parse_args(args(&["--size", "10x10"])).is_err());
        assert_eq!(parse_args(args(&["--scale", "2"])).unwrap().scale, Some(2.0));
        assert!(parse_args(args(&["--scale", "9"])).is_err());
        assert!(parse_args(args(&["--scale", "x"])).is_err());
        assert_eq!(parse_args(args(&["--after-crash-of", "42"])).unwrap().after_crash_of, Some(42));
        assert!(parse_args(args(&["--after-crash-of", "x"])).is_err());
        assert_eq!(parse_args(args(&["--failed-starts", "3"])).unwrap().failed_starts, 3);
        assert!(parse_args(args(&["--failed-starts", "-1"])).is_err());
        assert!(parse_args(args(&["--headless", "s", "--save"])).unwrap().save);
        assert!(!parse_args(args(&["--headless", "s"])).unwrap().save);
        let quiet = parse_args(args(&["--headless", "s", "--no-save"])).unwrap();
        assert!(!quiet.save, "the default, accepted");
        assert!(parse_args(args(&["--save"])).is_err(), "only for a headless run");
        assert!(parse_args(args(&["--no-save"])).is_err(), "only for a headless run");
        assert!(parse_args(args(&["--headless", "s", "--save", "--no-save"])).is_err());
    }

    #[test]
    fn only_a_window_on_a_folder_without_a_project_asks() {
        let dir = std::env::temp_dir().join(format!("penumbra-app-confirm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let text = dir.to_string_lossy().into_owned();

        let window = parse_args(args(&["--project", &text, "--port", "1"])).unwrap();
        assert_eq!(folder_to_confirm(&window), Some(dir.as_path()), "the folder does not exist yet");
        let headless = parse_args(args(&["--project", &text, "--port", "1", "--headless", "s"])).unwrap();
        assert_eq!(folder_to_confirm(&headless), None);
        let restart =
            parse_args(args(&["--project", &text, "--port", "1", "--after-crash-of", "7"])).unwrap();
        assert_eq!(folder_to_confirm(&restart), None);
        let no_folder = parse_args(args(&["--port", "1"])).unwrap();
        assert_eq!(folder_to_confirm(&no_folder), None);

        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(folder_to_confirm(&window), Some(dir.as_path()), "an existing folder without a project");
        std::fs::write(dir.join(FILE_NAME), "").unwrap();
        assert_eq!(folder_to_confirm(&window), None, "a project is there");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_demo_project_opens() {
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let demo = penumbra_project::parse(projects::DEMO, &types).unwrap();
        let dir = std::env::temp_dir().join(format!("penumbra-app-demo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let session = Session::open(&dir, types, &demo).unwrap();
        assert_eq!(session.doc().snapshot().len(), 27, "21 nodes and 6 notes");
        assert_eq!(session.status(Instant::now()).file_error, None);
        drop(session);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The examples ship in every package, so a change to the project format, or a node type or
    /// input renamed, must not leave one that no longer opens.
    #[test]
    fn the_examples_open() {
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut count = 0;
        for entry in std::fs::read_dir(&root).unwrap() {
            let dir = entry.unwrap().path();
            if !dir.is_dir() {
                continue;
            }
            let text = std::fs::read_to_string(dir.join("project.ron")).unwrap();
            let content = penumbra_project::parse(&text, &types)
                .unwrap_or_else(|e| panic!("{}: {}", dir.display(), e.0));
            assert!(content.nodes.len() > 1, "{}", dir.display());
            // Shaders and scripts the project names are beside it.
            for part in text.split("\"file\": \"").skip(1) {
                let name = part.split('"').next().unwrap();
                assert!(dir.join(name).is_file(), "{}: {name} is missing", dir.display());
            }
            count += 1;
        }
        assert!(count >= 7, "only {count} examples found");
    }

    /// The content library ships in every package and is offered in the add dialog: every
    /// entry must load, bring the files its nodes name, declare its shaders' params, have a
    /// preview and be in the catalog.
    #[test]
    fn the_library_loads() {
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library");
        let catalog = std::fs::read_to_string(root.join("README.md")).unwrap();
        let mut count = 0;
        for entry in std::fs::read_dir(&root).unwrap() {
            let dir = entry.unwrap().path();
            if !dir.is_dir() {
                continue;
            }
            let name = dir.file_name().unwrap().to_str().unwrap().to_string();
            let file = dir.join(format!("{name}.comp.ron"));
            let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            let comp = penumbra_project::component::parse(&text, &types)
                .unwrap_or_else(|e| panic!("{}: {}", file.display(), e.0));
            assert!(comp.nodes.len() > 1, "{name}");
            // The files its nodes name lie in its own folder, under the path a project gets them.
            for part in text.split("\"file\": \"").skip(1) {
                let path = part.split('"').next().unwrap();
                let inside = path.strip_prefix(&format!("library/{name}/")).unwrap_or_else(|| {
                    panic!("{name}: {path} is not in library/{name}/");
                });
                let source = dir.join(inside);
                assert!(source.is_file(), "{name}: {path} is missing");
                if path.ends_with(".wgsl") {
                    let code = std::fs::read_to_string(&source).unwrap();
                    penumbra_gpu::header::parse(&code).unwrap_or_else(|e| panic!("{path}: {}", e.0));
                }
            }
            assert!(dir.join("preview.png").is_file(), "{name} has no preview.png");
            assert!(catalog.contains(&format!("### {name}\n")), "{name} is not in library/README.md");
            count += 1;
        }
        assert!(count >= 10, "only {count} library entries found");
    }
}
