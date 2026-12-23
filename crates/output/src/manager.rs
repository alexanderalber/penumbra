//! Keeps the output windows in line with the projector nodes, on the event loop thread.
//!
//! A few times per second ([`Outputs::tick`]): enumerate the displays (winit for position,
//! size and refresh rate, the system crate for stable ids), resolve every active projector's
//! display, open a window for each display that has a projector and close the others, choose
//! the window that paces the show clock, and report everything to the [`OutputBoard`], where
//! the projector nodes and `output.list` read it. While windows are open the displays are kept
//! from sleeping.
//!
//! A projector with `window` on gets a desktop window of its own instead, keyed by the node
//! ([`WINDOW`]): resizable, allowed on the editor's display, never pacing the show clock. Its
//! close button turns the node's `active` off. It opens where the node's `window_place` says and
//! writes its place there when the user moves it ([`crate::place`]); with `borderless` on it has
//! no title bar or frame, and a drag on the picture moves it (on its edge, resizes it).
//!
//! A projector whose display cannot be found for certain shows nothing: a show must not end up
//! on another wall. Its node gets the error, and every change of what a projector is shown on
//! (or why not) is logged once. A display that drops out for a moment (a glitch in the
//! enumeration) keeps its window for [`GRACE_TICKS`] while the window is still on it.
//!
//! No projector opens on the display that shows the editor. In show mode it is the other way
//! round: the output stays and the editor moves ([`crate::aside`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use penumbra_core::NodeId;
use penumbra_engine::Engine;
use penumbra_gpu::Gpu;
use penumbra_ops::keyboard::{Key, Source};
use penumbra_ops::out::{DisplayInfo, OutputBoard, ProjectorState};
use penumbra_system::pointer::Monitor;
use penumbra_system::{DisplayDetails, KeepAwake, Problem};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key as LogicalKey, ModifiersState, PhysicalKey};
use winit::monitor::MonitorHandle;
use winit::window::{Fullscreen, WindowId, WindowLevel};

use crate::aside::{Aside, EditorMove};
use crate::fit::{Ask, Fit, Rect};
use crate::place::{Action, Keeper, Place};
use crate::window::OutputWindow;

/// How often displays and projectors are looked at.
pub const TICK: Duration = Duration::from_millis(250);
/// A display may pace the show clock when its refresh rate is this close to the show rate.
const PACE_TOLERANCE: f64 = 0.01;
/// How many ticks a projector stays on its window after its display stopped resolving.
pub const GRACE_TICKS: u32 = 4;
/// The start of the key of a projector's own desktop window (`window` on), in place of a
/// display id.
pub const WINDOW: &str = "window ";
/// The size a projector's desktop window opens at, in logical pixels.
const WINDOW_SIZE: (f64, f64) = (960.0, 540.0);

/// Whether `key` names a projector's desktop window rather than a display.
fn is_window(key: &str) -> bool {
    key.starts_with(WINDOW)
}

/// What a projector with `window` on asks of its desktop window.
struct DeskWant {
    title: String,
    node: NodeId,
    borderless: bool,
    place: [f64; 4],
}

/// An open desktop window's state beside its [`OutputWindow`].
struct Desk {
    keeper: Keeper,
    borderless: bool,
    /// The pointer over it, window pixels, for a drag on a borderless window.
    cursor: Option<PhysicalPosition<f64>>,
}

/// Where a projector was last shown.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    /// The id as the projector stores it.
    stored: String,
    display: String,
    os_name: String,
    target: String,
    /// Ticks its display has not resolved since.
    lost: u32,
}

/// A display whose window failed, and when it is tried again.
struct Failure {
    error: String,
    failures: u32,
    retry_at: Instant,
}

/// The first retry after a window failed; each further failure doubles it, up to
/// [`MAX_RETRY_AFTER`]. A display whose first surface setup failed (a driver still busy after
/// a mode change) would otherwise stay black until the display set changes.
const RETRY_AFTER: Duration = Duration::from_secs(2);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);

/// How long to wait before the next try after `failures` failures in a row.
fn retry_after(failures: u32) -> Duration {
    RETRY_AFTER.saturating_mul(1 << failures.saturating_sub(1).min(8)).min(MAX_RETRY_AFTER)
}

/// A window that showed its picture this long was fine: its failure starts a new count.
const RAN_WELL: Duration = Duration::from_secs(60);

/// Notes that a window for `display` that was open for `ran` stopped with `error` at `now`. After
/// it ran well the next one opens at once, so the audience sees the desktop as briefly as possible.
fn note_stopped(
    failed: &mut BTreeMap<String, Failure>,
    display: &str,
    error: String,
    ran: Duration,
    now: Instant,
) {
    if ran >= RAN_WELL {
        failed.insert(display.to_string(), Failure { error, failures: 0, retry_at: now });
    } else {
        note_failure(failed, display, error, now);
    }
}

/// Notes that the window for `display` failed with `error` at `now`.
fn note_failure(failed: &mut BTreeMap<String, Failure>, display: &str, error: String, now: Instant) {
    let failures = failed.get(display).map_or(0, |f| f.failures).saturating_add(1);
    let retry_at = now + retry_after(failures);
    failed.insert(display.to_string(), Failure { error, failures, retry_at });
}

/// The output windows of the app.
pub struct Outputs {
    engine: Arc<Engine>,
    gpu: Option<(wgpu::Instance, Gpu)>,
    windows: Vec<OutputWindow>,
    last_tick: Option<Instant>,
    /// Displays whose window failed to open, with the error, so it is not retried every tick
    /// but after a wait that grows with each failure; cleared when the display set changes.
    failed: BTreeMap<String, Failure>,
    last_displays: Vec<String>,
    /// Where each projector was last shown, for the grace and the log.
    shown: BTreeMap<NodeId, Shown>,
    /// What was last reported per projector, so changes are logged once.
    reported: BTreeMap<NodeId, ProjectorState>,
    /// Keeps the displays from sleeping while windows are open: Windows would otherwise turn
    /// the projectors off after its idle timeout, in the middle of a show.
    awake: KeepAwake,
    /// The modifiers held over the output windows: a key pressed with Ctrl, Alt or the
    /// Windows key is a shortcut, not a key for the show.
    modifiers: ModifiersState,
    /// The open desktop windows (`window` on), by key.
    desks: HashMap<String, Desk>,
    aside: Aside,
    /// Whether each display's window covers it, by display id.
    fits: BTreeMap<String, Fit>,
    /// Where the editor window is to go, until the app takes it.
    editor_move: Option<EditorMove>,
}

impl Outputs {
    pub fn new(engine: Arc<Engine>) -> Self {
        engine.board().update(|s| s.managed = true);
        Self {
            engine,
            gpu: None,
            windows: Vec::new(),
            last_tick: None,
            failed: BTreeMap::new(),
            last_displays: Vec::new(),
            shown: BTreeMap::new(),
            reported: BTreeMap::new(),
            awake: KeepAwake::new(),
            modifiers: ModifiersState::empty(),
            desks: HashMap::new(),
            aside: Aside::default(),
            fits: BTreeMap::new(),
            editor_move: None,
        }
    }

    /// The instance that created the shared device (eframe's), for the windows' surfaces.
    pub fn attach_gpu(&mut self, instance: wgpu::Instance, gpu: Gpu) {
        self.gpu = Some((instance, gpu));
    }

    fn board(&self) -> &OutputBoard {
        self.engine.board()
    }

    /// Handles an event of an output window; `false` when `id` is not one.
    pub fn window_event(&mut self, id: WindowId, event: &WindowEvent) -> bool {
        let Some(w) = self.windows.iter().find(|w| w.window.id() == id) else { return false };
        match event {
            WindowEvent::Resized(size) => w.resized(size.width, size.height),
            // A projector's desktop window closes like any window: its node turns inactive.
            WindowEvent::CloseRequested if is_window(&w.display) => {
                for node in w.nodes() {
                    if let Err(e) = penumbra_engine::projector::close_window(&self.engine, node) {
                        log::warn!("output {}: cannot close: {e}", w.display);
                    }
                }
            }
            // Alt+F4 on a projector during a show must not close it; projectors close by
            // deactivating or deleting their node.
            WindowEvent::CloseRequested => log::info!("output {}: close ignored", w.display),
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(d) = self.desks.get_mut(&w.display) {
                    d.cursor = Some(*position);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(d) = self.desks.get_mut(&w.display) {
                    d.cursor = None;
                }
            }
            // A borderless window has no title bar to grab: the picture moves it, its edge
            // resizes it.
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                if let Some(d) = self.desks.get(&w.display).filter(|d| d.borderless)
                    && let Some(at) = d.cursor
                {
                    let size = w.window.inner_size();
                    let done = match crate::place::grip(at.x, at.y, [size.width, size.height]) {
                        Some(direction) => w.window.drag_resize_window(direction),
                        None => w.window.drag_window(),
                    };
                    if let Err(e) = done {
                        log::debug!("output {}: cannot drag: {e}", w.display);
                    }
                }
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::KeyboardInput { event, .. } => {
                let keyboard = self.engine.keyboard();
                if keyboard.wanted() {
                    let down = event.state == ElementState::Pressed;
                    let shortcut = self.modifiers.control_key()
                        || self.modifiers.alt_key()
                        || self.modifiers.super_key();
                    let key = if down && !shortcut { key_of(event) } else { None };
                    keyboard.key(Source::Output, &format!("{:?}", event.physical_key), key, down);
                }
            }
            // Keys held when the focus goes elsewhere never see their release here.
            WindowEvent::Focused(false) => {
                self.modifiers = ModifiersState::empty();
                self.engine.keyboard().release_all(Source::Output);
            }
            _ => {}
        }
        true
    }

    /// Where the editor window has to go, off a display with an output, if anywhere. The app owns
    /// that window, so it asks after every [`Outputs::tick`].
    pub fn take_editor_move(&mut self) -> Option<EditorMove> {
        self.editor_move.take()
    }

    /// When the event loop should wake next for [`Outputs::tick`].
    pub fn next_tick(&self) -> Instant {
        self.last_tick.map_or_else(Instant::now, |t| t + TICK)
    }

    /// Reconciles windows with projectors, at most every [`TICK`].
    pub fn tick(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if self.last_tick.is_some_and(|t| now < t + TICK) {
            return;
        }
        self.last_tick = Some(now);
        let monitors: Vec<MonitorHandle> = event_loop.available_monitors().collect();
        let editor = self.board().state().editor;
        let (details, infos) = describe(&monitors, editor);
        let ids: Vec<String> = infos.iter().map(|d| d.id.clone()).collect();
        if ids != self.last_displays {
            log::info!("displays: {}", ids.join(", "));
            self.failed.clear();
            self.last_displays = ids;
        }
        let show = self.engine.show_on();
        let displays_changed = self.aside.look(&infos, show, now);

        // Which display each projector goes to.
        let frame = self.engine.output();
        let mut states: BTreeMap<NodeId, ProjectorState> = BTreeMap::new();
        let mut wanted: BTreeMap<String, Vec<NodeId>> = BTreeMap::new();
        // What each desktop window is to be.
        let mut desks: BTreeMap<String, DeskWant> = BTreeMap::new();
        for p in frame.projectors.iter().filter(|p| p.active && (p.window || !p.display.is_empty())) {
            let mut state = ProjectorState::default();
            if p.window {
                let key = format!("{WINDOW}{}", p.path);
                state.display = Some(key.clone());
                desks.insert(
                    key.clone(),
                    DeskWant {
                        title: format!("penumbra {}", p.path),
                        node: p.node,
                        borderless: p.borderless,
                        place: p.window_place,
                    },
                );
                wanted.entry(key).or_default().push(p.node);
                self.shown.remove(&p.node);
                states.insert(p.node, state);
                continue;
            }
            // The ids the other projectors store, which a display followed by its model must
            // not be claimed by.
            let others: Vec<&str> = frame
                .projectors
                .iter()
                .filter(|o| o.node != p.node && !o.display.trim().is_empty())
                .map(|o| o.display.as_str())
                .collect();
            let resolved = penumbra_system::resolve_following(&p.display, &details, &others);
            match resolved.problem(&p.display, &details) {
                Some(Problem::Error(e)) => state.error = Some(e),
                Some(Problem::Warning(w)) => state.warning = Some(w),
                None => {}
            }
            match resolved.display() {
                Some(d)
                    if infos.iter().any(|i| i.id == d.id && i.editor) && self.aside.refuses(&d.id, show) =>
                {
                    state.error = Some(format!(
                        "`{}` shows the editor; move the editor to another display, or give this projector another display",
                        d.id
                    ));
                    self.shown.remove(&p.node);
                }
                Some(d) => {
                    state.display = Some(d.id.clone());
                    wanted.entry(d.id.clone()).or_default().push(p.node);
                    let now = Shown {
                        stored: p.display.clone(),
                        display: d.id.clone(),
                        os_name: d.os_name.clone(),
                        target: d.target.clone(),
                        lost: 0,
                    };
                    if let Some(before) = self.shown.insert(p.node, now)
                        && before.display == d.id
                        && before.target != d.target
                    {
                        log::info!(
                            "projector {}: `{}` moved from {} to {}, following it",
                            self.path(p.node),
                            d.id,
                            before.target,
                            d.target
                        );
                    }
                }
                None => match self.hold(p.node, &p.display, &monitors, &details) {
                    Some(display) => {
                        // The error is not shown yet: the display may be back next tick.
                        state = ProjectorState { display: Some(display.clone()), ..Default::default() };
                        wanted.entry(display).or_default().push(p.node);
                    }
                    None => {
                        self.shown.remove(&p.node);
                    }
                },
            }
            states.insert(p.node, state);
        }
        self.shown.retain(|node, _| states.contains_key(node));

        self.fits.retain(|display, _| wanted.contains_key(display));

        // Close windows nobody wants, whose display went away or moved, that do not fit their
        // display any more, or whose thread died.
        let mut i = 0;
        while let Some(w) = self.windows.get(i) {
            let on_its_display =
                w.window.current_monitor().and_then(|m| m.name()).is_none_or(|n| n == w.os_name);
            let keep = wanted.contains_key(&w.display)
                && (is_window(&w.display) || on_its_display)
                && w.failed().is_none()
                && fits(&mut self.fits, w, &infos, now);
            if keep {
                i += 1;
                continue;
            }
            if let Some(e) = w.failed() {
                note_stopped(&mut self.failed, &w.display, e, now.saturating_duration_since(w.opened), now);
            }
            log::info!("output {}: closing", w.display);
            let mut w = self.windows.remove(i);
            self.desks.remove(&w.display);
            w.stop();
        }
        let rects = rects(&infos);

        // Open the missing ones.
        for (display, nodes) in &wanted {
            let waiting = self.failed.get(display).is_some_and(|f| now < f.retry_at);
            if self.windows.iter().any(|w| &w.display == display) || waiting {
                continue;
            }
            if let Some(want) = desks.get(display) {
                let (place, keeper) = Keeper::open(want.place, &rects);
                if let Some(problem) = keeper.problem() {
                    log::warn!("output {display}: {problem}");
                }
                match self.open_window(event_loop, display, want, place) {
                    Ok(w) => {
                        log::info!("output {display}: open as a window at {place:?}");
                        w.set_nodes(nodes.clone());
                        self.windows.push(w);
                        let desk = Desk { keeper, borderless: want.borderless, cursor: None };
                        self.desks.insert(display.clone(), desk);
                    }
                    Err(e) => {
                        log::error!("output {display}: {e}");
                        note_failure(&mut self.failed, display, e, now);
                    }
                }
                continue;
            }
            let Some(info) = infos.iter().find(|d| &d.id == display) else { continue };
            let Some(monitor) = monitors.iter().find(|m| m.name().as_deref() == Some(info.os_name.as_str()))
            else {
                continue;
            };
            match self.open(event_loop, monitor, info) {
                Ok(w) => {
                    log::info!("output {display}: open, {}x{}", info.size[0], info.size[1]);
                    w.set_nodes(nodes.clone());
                    self.windows.push(w);
                }
                Err(e) => {
                    log::error!("output {display}: {e}");
                    note_failure(&mut self.failed, display, e, now);
                }
            }
        }
        for w in &self.windows {
            w.set_nodes(wanted.get(&w.display).cloned().unwrap_or_default());
            if let Some(hz) = infos.iter().find(|d| d.id == w.display).and_then(|d| d.refresh_hz) {
                w.set_refresh(hz);
            }
        }
        self.keep_places(&desks, &rects, now);
        let outputs: BTreeMap<String, Option<Instant>> = wanted
            .keys()
            .filter(|d| !is_window(d))
            .map(|d| {
                let window = self.windows.iter().find(|w| &w.display == d);
                (d.clone(), window.and_then(OutputWindow::last_picture))
            })
            .collect();
        let ask = self.aside.tick(&infos, &outputs, editor, show, now);
        let comes_back = matches!(ask, Some(EditorMove::To { restore: true, .. }));
        if let Some(ask) = ask {
            if comes_back {
                log::info!("the editor window comes back: {ask:?}");
            } else {
                log::warn!("the editor window is on the display of an output in show mode: {ask:?}");
            }
            self.editor_move = Some(ask);
        }
        // Whatever the system moved onto the outputs' displays goes behind them, also if the
        // editor does not answer. Not when the editor comes back: it is to have the focus.
        if show && (displays_changed || (ask.is_some() && !comes_back)) {
            for w in self.windows.iter().filter(|w| !is_window(&w.display)) {
                raise(&w.window);
            }
        }
        for state in states.values_mut() {
            // While a window is open again for the display, its last failure is not shown.
            let failure = state
                .display
                .as_ref()
                .filter(|d| !self.windows.iter().any(|w| &w.display == *d))
                .and_then(|d| self.failed.get(d));
            if let Some(f) = failure {
                state.error = Some(format!("the output window failed: {}", f.error));
            }
            // A desktop window's picture is as large as the window.
            if let Some(w) =
                state.display.as_ref().and_then(|d| self.windows.iter().find(|w| &w.display == d))
                && is_window(&w.display)
            {
                let s = w.window.inner_size();
                state.size = Some([s.width.max(1), s.height.max(1)]);
                if let Some(problem) = self.desks.get(&w.display).and_then(|d| d.keeper.problem())
                    && state.warning.is_none()
                {
                    state.warning = Some(problem.to_string());
                }
            }
        }
        self.report(&frame.projectors, &states, &infos);

        // The window that paces: the first (by id) whose refresh rate matches the show rate.
        let rate = self.engine.view().time.map_or(60.0, |t| 1.0 / t.rate.period().as_secs_f64().max(1e-6));
        let pacer = self
            .windows
            .iter()
            .filter(|w| !is_window(&w.display))
            .filter(|w| {
                infos.iter().any(|d| {
                    d.id == w.display
                        && d.refresh_hz.is_some_and(|hz| (hz / rate - 1.0).abs() <= PACE_TOLERANCE)
                })
            })
            .map(|w| w.display.clone())
            .min();
        for w in &self.windows {
            w.set_paces(Some(&w.display) == pacer.as_ref());
        }

        let awake = self.awake.update(self.windows.len());
        let windows = self.windows.iter().map(OutputWindow::info).collect();
        self.board().update(|s| {
            s.displays = infos;
            s.windows = windows;
            s.keeps_display_awake = awake;
            s.projectors = states;
        });
    }

    /// Keeps each desktop window and its node's `window_place` in line, and its frame as
    /// `borderless` says.
    fn keep_places(&mut self, wants: &BTreeMap<String, DeskWant>, rects: &[Monitor], now: Instant) {
        for w in &self.windows {
            let (Some(desk), Some(want)) = (self.desks.get_mut(&w.display), wants.get(&w.display)) else {
                continue;
            };
            if desk.borderless != want.borderless {
                desk.borderless = want.borderless;
                w.window.set_decorations(!want.borderless);
            }
            let seen = seen(&w.window);
            match desk.keeper.tick(now, want.place, seen, rects) {
                Action::Nothing => {}
                Action::Move(p) => {
                    log::info!("output {}: moving the window to {p:?}", w.display);
                    place_window(&w.window, p);
                }
                Action::Write(p) => {
                    if let Err(e) =
                        penumbra_engine::projector::keep_window_place(&self.engine, want.node, p.to_param())
                    {
                        log::debug!("output {}: cannot keep the window's place yet: {e}", w.display);
                        desk.keeper.write_failed();
                    }
                }
            }
        }
    }

    /// Whether projector `node`, whose display did not resolve this tick, keeps its window for
    /// now: within [`GRACE_TICKS`], with the id unchanged, its window still open on the same
    /// desktop display and that display not taken by another monitor. Returns the display id it
    /// keeps.
    fn hold(
        &mut self,
        node: NodeId,
        stored: &str,
        monitors: &[MonitorHandle],
        details: &[DisplayDetails],
    ) -> Option<String> {
        let shown = self.shown.get_mut(&node)?;
        shown.lost += 1;
        let shown = shown.clone();
        let window = self.windows.iter().find(|w| w.display == shown.display)?;
        let on_it =
            window.window.current_monitor().and_then(|m| m.name()).is_some_and(|n| n == shown.os_name);
        let listed = monitors.iter().any(|m| m.name().as_deref() == Some(shown.os_name.as_str()));
        // A display named by the system crate under the same OS name but with another id is
        // another monitor now; one named only by winit (the system crate failed) may be the same.
        let not_taken = details
            .iter()
            .find(|d| d.os_name == shown.os_name)
            .is_none_or(|d| d.id == shown.display || d.target_id.is_none());
        if shown.lost > GRACE_TICKS || shown.stored != stored || !on_it || !listed || !not_taken {
            return None;
        }
        if shown.lost == 1 {
            log::info!(
                "projector {}: `{}` not found, keeping its window for up to {} ms",
                self.path(node),
                shown.display,
                u128::from(GRACE_TICKS) * TICK.as_millis()
            );
        }
        Some(shown.display)
    }

    /// The node's path for log lines.
    fn path(&self, node: NodeId) -> String {
        let net = self.engine.session().doc().snapshot();
        net.path_of(node).map_or_else(|| format!("{node:?}"), |p| p.to_string())
    }

    /// Logs every projector whose state changed since the last tick, once.
    fn report(
        &mut self,
        projectors: &[penumbra_ops::out::ProjectorFrame],
        states: &BTreeMap<NodeId, ProjectorState>,
        infos: &[DisplayInfo],
    ) {
        for (node, state) in states {
            if self.reported.get(node) == Some(state) {
                continue;
            }
            let path = self.path(*node);
            let stored = projectors.iter().find(|p| p.node == *node).map_or("", |p| p.display.as_str());
            if let Some(e) = &state.error {
                log::warn!("projector {path} (display `{stored}`): {e}");
            } else if let Some(w) = &state.warning {
                log::warn!("projector {path} (display `{stored}`): {w}");
            }
            if let Some(d) = &state.display {
                let how = infos.iter().find(|i| &i.id == d).map_or(String::new(), |i| {
                    format!(" ({}, {}, {})", i.os_name, i.target, i.serial.as_deref().unwrap_or("no serial"))
                });
                log::info!("projector {path}: shown on `{d}`{how}");
            } else {
                log::info!("projector {path}: nothing shown");
            }
        }
        self.reported = states.clone();
    }

    fn open(
        &self,
        event_loop: &ActiveEventLoop,
        monitor: &MonitorHandle,
        info: &DisplayInfo,
    ) -> Result<OutputWindow, String> {
        let Some((instance, gpu)) = &self.gpu else {
            return Err("no GPU yet".into());
        };
        let attrs = winit::window::Window::default_attributes()
            .with_title(format!("penumbra output {}", info.id))
            .with_fullscreen(Some(Fullscreen::Borderless(Some(monitor.clone()))))
            .with_active(false);
        let window =
            Arc::new(event_loop.create_window(attrs).map_err(|e| format!("cannot open the window: {e}"))?);
        window.set_cursor_visible(false);
        OutputWindow::start(
            window,
            info.id.clone(),
            info.os_name.clone(),
            info.refresh_hz.unwrap_or(60.0),
            instance,
            gpu.clone(),
            Arc::clone(&self.engine),
        )
    }

    /// A projector's desktop window: resizable, at `place`, or at [`WINDOW_SIZE`] where the
    /// system puts new windows; presenting at the primary display's refresh rate.
    fn open_window(
        &self,
        event_loop: &ActiveEventLoop,
        key: &str,
        want: &DeskWant,
        place: Option<Place>,
    ) -> Result<OutputWindow, String> {
        let Some((instance, gpu)) = &self.gpu else {
            return Err("no GPU yet".into());
        };
        let attrs = winit::window::Window::default_attributes()
            .with_title(want.title.as_str())
            .with_decorations(!want.borderless)
            .with_active(false);
        let attrs = match place {
            Some(p) => attrs
                .with_position(PhysicalPosition::new(p.x, p.y))
                .with_inner_size(PhysicalSize::new(p.width, p.height)),
            None => attrs.with_inner_size(winit::dpi::LogicalSize::new(WINDOW_SIZE.0, WINDOW_SIZE.1)),
        };
        let window =
            Arc::new(event_loop.create_window(attrs).map_err(|e| format!("cannot open the window: {e}"))?);
        // Once more after it opened: a window created on a display with another scaling than
        // the one it starts from may have been scaled on the way.
        if let Some(p) = place {
            place_window(&window, p);
        }
        let refresh = event_loop
            .primary_monitor()
            .and_then(|m| m.refresh_rate_millihertz())
            .map_or(60.0, |mhz| f64::from(mhz) / 1000.0);
        OutputWindow::start(
            window,
            key.to_string(),
            String::new(),
            refresh,
            instance,
            gpu.clone(),
            Arc::clone(&self.engine),
        )
    }

    /// Stops every output thread and closes the windows (app exit).
    pub fn shutdown(&mut self) {
        for mut w in self.windows.drain(..) {
            w.stop();
        }
        self.awake.update(0);
        self.board().update(|s| {
            s.windows.clear();
            s.keeps_display_awake = false;
            s.managed = false;
        });
    }
}

/// Whether an output's window covers its display, or may still: `false` when it has to be
/// replaced. Fits it if it has the wrong place or size. Only on Windows; elsewhere the window
/// manager sizes fullscreen windows, and their size need not be the display's.
fn fits(fits: &mut BTreeMap<String, Fit>, w: &OutputWindow, infos: &[DisplayInfo], now: Instant) -> bool {
    if !cfg!(windows) || is_window(&w.display) {
        return true;
    }
    let Some(info) = infos.iter().find(|d| d.id == w.display && d.os_name == w.os_name) else { return true };
    let Some(at) = seen(&w.window) else { return true };
    let window = Rect { position: [at.x, at.y], size: [at.width, at.height] };
    let display = Rect { position: info.position, size: info.size };
    match fits.entry(w.display.clone()).or_default().tick(window, display, now) {
        None => true,
        Some(Ask::Refit) => {
            log::warn!(
                "output {}: the window is at {window:?}, its display at {display:?}: fitting it",
                w.display
            );
            let ([x, y], [width, height]) = (info.position, info.size);
            place_window(&w.window, Place { x, y, width, height });
            true
        }
        Some(Ask::Reopen) => {
            log::warn!("output {}: the window still does not fit, opening a new one", w.display);
            false
        }
    }
}

/// Puts an output in front of the other windows, the taskbar included. It takes the focus with
/// it, so only when the displays changed or the editor is in the way. Only on Windows, where a
/// window made topmost for a moment stays in front; elsewhere the window manager keeps
/// fullscreen windows in front.
fn raise(window: &winit::window::Window) {
    if cfg!(windows) {
        window.set_window_level(WindowLevel::AlwaysOnTop);
        window.set_window_level(WindowLevel::Normal);
    }
}

/// The window's place now; `None` while minimised or maximised, which is no place to keep.
fn seen(window: &winit::window::Window) -> Option<Place> {
    if window.is_minimized() == Some(true) || window.is_maximized() {
        return None;
    }
    let at = window.outer_position().ok()?;
    let size = window.inner_size();
    (size.width > 0 && size.height > 0).then_some(Place {
        x: at.x,
        y: at.y,
        width: size.width,
        height: size.height,
    })
}

/// Moves and sizes the window: the position first, then the size at the scale of the display it
/// landed on.
fn place_window(window: &winit::window::Window, p: Place) {
    window.set_outer_position(PhysicalPosition::new(p.x, p.y));
    let _ = window.request_inner_size(PhysicalSize::new(p.width, p.height));
}

/// The displays' rectangles on the desktop, physical pixels.
fn rects(infos: &[DisplayInfo]) -> Vec<Monitor> {
    infos
        .iter()
        .map(|d| {
            let (w, h) =
                (i32::try_from(d.size[0]).unwrap_or(i32::MAX), i32::try_from(d.size[1]).unwrap_or(i32::MAX));
            Monitor {
                os_name: d.os_name.clone(),
                left: d.position[0],
                top: d.position[1],
                right: d.position[0].saturating_add(w),
                bottom: d.position[1].saturating_add(h),
            }
        })
        .collect()
}

/// The displays winit sees, named by the system crate where it knows them (Windows) and by
/// winit's own name otherwise (Linux: the connector, e.g. `DP-1`).
/// The key a key event means: by what the layout puts on it (a letter as labelled), else by
/// its place (Shift+1 is still 1, a digit on a layout whose number row types other characters).
fn key_of(event: &KeyEvent) -> Option<Key> {
    let logical = match &event.logical_key {
        LogicalKey::Character(c) => Key::parse(c.as_str()),
        LogicalKey::Named(n) => Key::parse(&format!("{n:?}")),
        _ => None,
    };
    logical.or_else(|| match event.physical_key {
        PhysicalKey::Code(code) => Key::parse(&format!("{code:?}")),
        PhysicalKey::Unidentified(_) => None,
    })
}

fn describe(monitors: &[MonitorHandle], editor: Option<[i32; 4]>) -> (Vec<DisplayDetails>, Vec<DisplayInfo>) {
    let named = penumbra_system::displays().unwrap_or_else(|e| {
        log::warn!("display names: {e}");
        Vec::new()
    });
    let mut details = Vec::new();
    let mut infos = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, m) in monitors.iter().enumerate() {
        let os_name = m.name().unwrap_or_else(|| format!("display {}", i + 1));
        if !seen.insert(os_name.clone()) {
            continue;
        }
        let refresh = m.refresh_rate_millihertz().map(|mhz| f64::from(mhz) / 1000.0);
        let d = named.iter().find(|d| d.os_name == os_name).cloned().unwrap_or_else(|| DisplayDetails {
            id: os_name.clone(),
            os_name: os_name.clone(),
            monitor: os_name.clone(),
            connector: "other",
            refresh_hz: refresh,
            ..Default::default()
        });
        let (pos, size) = (m.position(), m.size());
        infos.push(DisplayInfo {
            id: d.id.clone(),
            monitor: d.monitor.clone(),
            edid: d.edid.clone(),
            serial: d.serial.clone(),
            target: d.target.clone(),
            connector: d.connector.to_string(),
            os_name,
            size: [size.width, size.height],
            position: [pos.x, pos.y],
            refresh_hz: d.refresh_hz.or(refresh),
            editor: false,
        });
        details.push(d);
    }
    if let Some(rect) = editor {
        mark_editor(&mut infos, rect);
    }
    (details, infos)
}

/// Marks the display with the largest share of the editor window (`x, y, w, h` in physical
/// desktop pixels).
fn mark_editor(infos: &mut [DisplayInfo], [x, y, w, h]: [i32; 4]) {
    let overlap = |d: &DisplayInfo| {
        let (dx, dy) = (i64::from(d.position[0]), i64::from(d.position[1]));
        let (dw, dh) = (i64::from(d.size[0]), i64::from(d.size[1]));
        let ox = (i64::from(x) + i64::from(w)).min(dx + dw) - i64::from(x).max(dx);
        let oy = (i64::from(y) + i64::from(h)).min(dy + dh) - i64::from(y).max(dy);
        ox.max(0) * oy.max(0)
    };
    let best = infos.iter().enumerate().map(|(i, d)| (overlap(d), i)).max();
    if let Some((area, i)) = best
        && area > 0
        && let Some(d) = infos.get_mut(i)
    {
        d.editor = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_window_is_tried_again_later_and_later() {
        assert_eq!(retry_after(1), RETRY_AFTER);
        assert_eq!(retry_after(2), RETRY_AFTER * 2);
        assert_eq!(retry_after(40), MAX_RETRY_AFTER);
        let mut failed = BTreeMap::new();
        let now = Instant::now();
        note_failure(&mut failed, "DP-1", "no surface".into(), now);
        note_failure(&mut failed, "DP-1", "no surface".into(), now);
        let f = &failed["DP-1"];
        assert_eq!((f.failures, f.retry_at), (2, now + RETRY_AFTER * 2));
        // Failures of a show days ago do not count for a window that ran well since.
        note_stopped(&mut failed, "DP-1", "no picture".into(), RAN_WELL, now);
        assert_eq!((failed["DP-1"].failures, failed["DP-1"].retry_at), (0, now));
        note_stopped(&mut failed, "DP-1", "no picture".into(), Duration::ZERO, now);
        assert_eq!((failed["DP-1"].failures, failed["DP-1"].retry_at), (1, now + RETRY_AFTER));
    }

    fn info(id: &str, x: i32, w: u32) -> DisplayInfo {
        DisplayInfo {
            id: id.into(),
            monitor: id.into(),
            os_name: id.into(),
            size: [w, 1080],
            position: [x, 0],
            refresh_hz: Some(60.0),
            ..DisplayInfo::default()
        }
    }

    #[test]
    fn the_editor_is_where_most_of_it_is() {
        let mut list = vec![info("a", 0, 3840), info("b", 3840, 1920)];
        mark_editor(&mut list, [3000, 100, 1600, 900]);
        assert_eq!(list.iter().map(|d| d.editor).collect::<Vec<_>>(), [true, false]);
        let mut list = vec![info("a", 0, 3840), info("b", 3840, 1920)];
        mark_editor(&mut list, [3700, 100, 1600, 900]);
        assert_eq!(list.iter().map(|d| d.editor).collect::<Vec<_>>(), [false, true]);
        let mut list = vec![info("a", 0, 3840)];
        mark_editor(&mut list, [-5000, 0, 100, 100]);
        assert!(!list[0].editor);
    }
}
