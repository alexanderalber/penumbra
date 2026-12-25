//! Keeps the editor window off the displays of a running show.
//!
//! When the operator's monitor goes away, the system moves its windows to a display that is
//! left: a projector. Outside show mode a projector never opens over the editor, so its output
//! closes and the user keeps the editor. In show mode the output has to stay, so the editor goes:
//! to a display that shows no output, or, when there is none, it is minimised until one is back.
//!
//! It makes way for a picture only. While an output cannot open or its surface does not work, the
//! editor stays, and one that was minimised comes back once the picture has been gone for
//! [`GONE`]: the operator would otherwise be left with an empty desktop. An output that is opened
//! again has its picture back sooner, and the editor does not move.
//!
//! The operator has the last word. An editor they bring up again on a projector (Alt+Tab, for
//! lack of another display) stays there until the displays change. And a projector that was
//! refused when show mode began, because the editor was on its display, stays refused while the
//! editor is there: turning show mode on must not cover the only screen.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use penumbra_ops::out::DisplayInfo;

/// What is to happen to the editor window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorMove {
    /// Move it to this corner, in physical desktop pixels; `restore` when it is minimised.
    To {
        position: [i32; 2],
        restore: bool,
    },
    Minimise,
}

/// The wait before the editor is asked again to move, and how often it is asked at most.
const AGAIN: Duration = Duration::from_secs(1);
const MOST: u32 = 3;
/// How long a display must be there before a minimised editor is shown on it: while displays
/// come and go, one may be a projector that is not recognised yet.
const SETTLED: Duration = Duration::from_secs(2);
/// How long an output counts as showing after its last picture: longer than a window takes to give
/// up a broken surface and the next one to open.
const GONE: Duration = Duration::from_secs(10);
/// Where the editor goes on a display it was not on before, and the least part of it that has
/// to stay on the display so its title bar can be grabbed.
const INSET: i32 = 40;
const GRIP: i32 = 200;

/// The pictures of one display's output.
struct Pictures {
    /// The last one, before the first since when the output is wanted.
    last: Instant,
    any: bool,
}

impl Pictures {
    fn gone(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) >= GONE
    }

    fn showing(&self, now: Instant) -> bool {
        self.any && !self.gone(now)
    }
}

#[derive(Default)]
pub struct Aside {
    /// The display the editor is on, or was on before it was minimised.
    last_on: Option<String>,
    /// The display the editor was on when show mode was last off.
    refused: Option<String>,
    /// The displays that are to show an output. Outlives their windows.
    pictures: BTreeMap<String, Pictures>,
    /// The displays that had an output during this show; the editor does not go there even
    /// while a projector on them is off.
    used: BTreeSet<String>,
    /// The last display without an output that the editor was on, and its place there.
    home: Option<(String, [i32; 2])>,
    displays: Vec<String>,
    /// Since when `displays` is unchanged.
    since: Option<Instant>,
    asked: u32,
    last: Option<Instant>,
    /// The editor was minimised here, for the output on this display, and is to come back when
    /// there is a display for it or that output has no picture.
    parked: Option<String>,
    /// It was seen minimised since.
    gone: bool,
}

impl Aside {
    /// Whether a projector on `display` stays closed because the editor is there. A minimised
    /// editor still counts as being where it was: minimising it must not cover its display with
    /// an output.
    pub fn refuses(&self, infos: &[DisplayInfo], display: &str, show: bool) -> bool {
        let on = infos.iter().find(|d| d.editor).map(|d| d.id.as_str()).or(self.last_on.as_deref());
        on == Some(display) && (!show || self.refused.as_deref() == Some(display))
    }

    /// Takes note of the displays; once per tick, before [`Aside::refuses`]. Returns whether
    /// they changed.
    pub fn look(&mut self, infos: &[DisplayInfo], show: bool, now: Instant) -> bool {
        let on = infos.iter().find(|d| d.editor).map(|d| d.id.as_str());
        if on.is_some() {
            self.last_on = on.map(str::to_string);
        }
        if !show {
            self.refused = self.last_on.clone();
        } else if on.is_some() && on != self.refused.as_deref() {
            self.refused = None;
        }
        let changed = !self.displays.iter().eq(infos.iter().map(|d| &d.id));
        if changed {
            self.displays = infos.iter().map(|d| d.id.clone()).collect();
            self.since = Some(now);
            self.asked = 0;
            self.last = None;
            self.gone = false;
        }
        changed
    }

    /// What to do with the editor window now that the displays in `outputs` are to show an output;
    /// with each the time of its window's last picture, if it has a window that had one. `editor`
    /// is the editor's place (`x, y, w, h`), `None` while it is minimised.
    pub fn tick(
        &mut self,
        infos: &[DisplayInfo],
        outputs: &BTreeMap<String, Option<Instant>>,
        editor: Option<[i32; 4]>,
        show: bool,
        now: Instant,
    ) -> Option<EditorMove> {
        if !show {
            self.used.clear();
        }
        self.used.extend(outputs.keys().cloned());
        self.pictures.retain(|display, _| outputs.contains_key(display));
        for (display, picture) in outputs {
            let p = self.pictures.entry(display.clone()).or_insert(Pictures { last: now, any: false });
            if let Some(at) = *picture {
                *p = Pictures { last: if p.any { p.last.max(at) } else { at }, any: true };
            }
        }
        if self.parked.is_some() && editor.is_none() && !self.gone {
            self.gone = true;
            self.asked = 0;
        }
        let on = infos.iter().find(|d| d.editor).filter(|_| editor.is_some());
        let covered = on.filter(|d| show && self.pictures.get(&d.id).is_some_and(|p| p.showing(now)));
        if let (Some(d), Some([x, y, ..]), None) = (on, editor, covered) {
            // A projector without a picture is no place to come back to.
            if !self.used.contains(&d.id) {
                self.home = Some((d.id.clone(), [x - d.position[0], y - d.position[1]]));
            }
            self.parked = None;
            self.gone = false;
            self.asked = 0;
            self.last = None;
            return None;
        }
        if covered.is_none() && self.parked.is_none() {
            return None;
        }
        if self.asked >= MOST || self.last.is_some_and(|t| now.saturating_duration_since(t) < AGAIN) {
            return None;
        }
        let restore = editor.is_none();
        let ask = match (self.place(infos).or_else(|| self.uncovered(infos, now)), covered) {
            (Some(position), Some(_)) => EditorMove::To { position, restore },
            (Some(position), None) => {
                if self.since.is_none_or(|t| now.saturating_duration_since(t) < SETTLED) {
                    return None;
                }
                EditorMove::To { position, restore }
            }
            // Back although it was minimised: the operator wants it here.
            (None, Some(_)) if self.gone => return None,
            (None, Some(d)) => {
                self.parked = Some(d.id.clone());
                EditorMove::Minimise
            }
            (None, None) => return None,
        };
        self.asked += 1;
        self.last = Some(now);
        Some(ask)
    }

    /// Where a minimised editor goes when the output it made way for has no picture any more: back
    /// to that display.
    fn uncovered(&self, infos: &[DisplayInfo], now: Instant) -> Option<[i32; 2]> {
        let display = self.parked.as_ref()?;
        let d = infos.iter().find(|d| &d.id == display)?;
        self.pictures.get(display)?.gone(now).then(|| place_on(d, [INSET, INSET]))
    }

    /// Where the editor can go: the display it was on last, else the first one that showed no
    /// output during this show.
    fn place(&self, infos: &[DisplayInfo]) -> Option<[i32; 2]> {
        let free = |d: &&DisplayInfo| !self.used.contains(&d.id);
        let home = self.home.as_ref().and_then(|(id, at)| {
            let d = infos.iter().filter(free).find(|d| &d.id == id)?;
            Some((d, *at))
        });
        let (d, at) = home.or_else(|| infos.iter().find(free).map(|d| (d, [INSET, INSET])))?;
        Some(place_on(d, at))
    }
}

/// `at` on the display `d`, in desktop pixels.
fn place_on(d: &DisplayInfo, at: [i32; 2]) -> [i32; 2] {
    let along = |start: i32, size: u32, at: i32| {
        let size = i32::try_from(size).unwrap_or(i32::MAX);
        start.saturating_add(at.min(size.saturating_sub(GRIP)).max(0))
    };
    [along(d.position[0], d.size[0], at[0]), along(d.position[1], d.size[1], at[1])]
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(250);

    fn display(id: &str, x: i32, editor: bool) -> DisplayInfo {
        DisplayInfo {
            id: id.into(),
            os_name: id.into(),
            size: [1920, 1080],
            position: [x, 0],
            editor,
            ..DisplayInfo::default()
        }
    }

    struct Rig {
        aside: Aside,
        now: Instant,
        show: bool,
        /// The outputs that show no picture now.
        dark: Vec<&'static str>,
    }

    impl Rig {
        /// One tick with outputs wanted on `wanted`: the displays that get one, and the ask.
        fn tick(
            &mut self,
            infos: &[DisplayInfo],
            wanted: &[&str],
            editor: Option<[i32; 4]>,
        ) -> (Vec<String>, Option<EditorMove>) {
            self.now += TICK;
            self.aside.look(infos, self.show, self.now);
            let outputs: BTreeSet<String> = infos
                .iter()
                .filter(|d| wanted.contains(&d.id.as_str()))
                .filter(|d| !self.aside.refuses(infos, &d.id, self.show))
                .map(|d| d.id.clone())
                .collect();
            let pictures = outputs
                .iter()
                .map(|d| (d.clone(), (!self.dark.contains(&d.as_str())).then_some(self.now)))
                .collect();
            let ask = self.aside.tick(infos, &pictures, editor, self.show, self.now);
            (outputs.into_iter().collect(), ask)
        }
    }

    /// An operator's monitor `op` with the editor and two projectors.
    fn running(show: bool) -> Rig {
        let mut rig = Rig { aside: Aside::default(), now: Instant::now(), show: false, dark: Vec::new() };
        let infos = [display("op", 0, true), display("p1", 1920, false), display("p2", 3840, false)];
        rig.tick(&infos, &["p1", "p2"], Some([100, 50, 1200, 800]));
        rig.show = show;
        let (outputs, ask) = rig.tick(&infos, &["p1", "p2"], Some([100, 50, 1200, 800]));
        assert_eq!((outputs.len(), ask), (2, None));
        rig
    }

    const ON_P1: Option<[i32; 4]> = Some([100, 50, 1200, 800]);

    #[test]
    fn without_the_operators_monitor_the_output_stays_and_the_editor_is_minimised() {
        let mut rig = running(true);
        let left = [display("p1", 0, true), display("p2", 1920, false)];
        let (outputs, ask) = rig.tick(&left, &["p1", "p2"], ON_P1);
        assert_eq!(outputs, ["p1", "p2"]);
        assert_eq!(ask, Some(EditorMove::Minimise));

        // Minimised, and the monitor comes back: the editor returns to it, once it is settled.
        let hidden = [display("p1", 0, false), display("p2", 1920, false)];
        assert_eq!(rig.tick(&hidden, &["p1", "p2"], None).1, None);
        let back = [display("op", 0, false), display("p1", 1920, false), display("p2", 3840, false)];
        assert_eq!(rig.tick(&back, &["p1", "p2"], None).1, None);
        let ask = (0..12).find_map(|_| rig.tick(&back, &["p1", "p2"], None).1);
        assert_eq!(ask, Some(EditorMove::To { position: [100, 50], restore: true }));
        let there = [display("op", 0, true), display("p1", 1920, false), display("p2", 3840, false)];
        for _ in 0..20 {
            assert_eq!(rig.tick(&there, &["p1", "p2"], ON_P1).1, None);
        }
    }

    #[test]
    fn the_editor_moves_to_a_display_without_an_output() {
        let mut rig = running(true);
        let left = [display("p1", 0, true), display("p2", 1920, false), display("side", 3840, false)];
        let (outputs, ask) = rig.tick(&left, &["p1", "p2"], ON_P1);
        assert_eq!(outputs, ["p1", "p2"]);
        assert_eq!(ask, Some(EditorMove::To { position: [3880, 40], restore: false }));
        // Asked again if it did not move, not in every tick and not for ever.
        let asks = (0..100).filter(|_| rig.tick(&left, &["p1", "p2"], ON_P1).1.is_some()).count();
        assert_eq!(asks, 2);
    }

    #[test]
    fn a_projector_that_is_off_for_a_moment_is_no_place_for_the_editor() {
        let mut rig = running(true);
        let left = [display("p1", 0, true), display("p2", 1920, false)];
        assert_eq!(rig.tick(&left, &["p1"], ON_P1).1, Some(EditorMove::Minimise));
    }

    #[test]
    fn an_editor_the_operator_brings_back_stays() {
        let mut rig = running(true);
        let left = [display("p1", 0, true), display("p2", 1920, false)];
        rig.tick(&left, &["p1", "p2"], ON_P1);
        let hidden = [display("p1", 0, false), display("p2", 1920, false)];
        rig.tick(&hidden, &["p1", "p2"], None);
        for _ in 0..50 {
            let (outputs, ask) = rig.tick(&left, &["p1", "p2"], ON_P1);
            assert_eq!((outputs.len(), ask), (2, None), "the output runs on behind it");
        }
        // The monitor is back: the editor goes there at once.
        let back = [display("op", 0, false), display("p1", 1920, true), display("p2", 3840, false)];
        let ask = rig.tick(&back, &["p1", "p2"], Some([2000, 50, 1200, 800])).1;
        assert!(matches!(ask, Some(EditorMove::To { position: [100, 50], .. })), "{ask:?}");
    }

    #[test]
    fn outside_show_mode_the_editor_wins() {
        let mut rig = running(false);
        let left = [display("p1", 0, true), display("p2", 1920, false)];
        for _ in 0..20 {
            let (outputs, ask) = rig.tick(&left, &["p1", "p2"], ON_P1);
            assert_eq!((outputs.as_slice(), ask), (["p2".to_string()].as_slice(), None));
        }
        // Nor does show mode then cover the display it is turned on from.
        rig.show = true;
        for _ in 0..20 {
            assert_eq!(rig.tick(&left, &["p1", "p2"], ON_P1), (vec!["p2".to_string()], None));
        }
    }

    #[test]
    fn minimising_the_editor_does_not_cover_its_display() {
        let mut rig = Rig { aside: Aside::default(), now: Instant::now(), show: false, dark: Vec::new() };
        let up = [display("p1", 0, true)];
        let hidden = [display("p1", 0, false)];
        for show in [false, true] {
            rig.show = show;
            assert_eq!(rig.tick(&up, &["p1"], ON_P1), (Vec::new(), None));
            assert_eq!(rig.tick(&hidden, &["p1"], None), (Vec::new(), None));
        }
    }

    #[test]
    fn a_start_in_show_mode_opens_the_output_under_the_editor() {
        let mut rig = Rig { aside: Aside::default(), now: Instant::now(), show: true, dark: Vec::new() };
        let infos = [display("p1", 0, true)];
        let (outputs, ask) = rig.tick(&infos, &["p1"], ON_P1);
        assert_eq!((outputs.as_slice(), ask), (["p1".to_string()].as_slice(), Some(EditorMove::Minimise)));
    }

    #[test]
    fn the_editor_stays_while_the_output_has_no_picture() {
        let mut rig = Rig { aside: Aside::default(), now: Instant::now(), show: true, dark: vec!["p1"] };
        let infos = [display("p1", 0, true)];
        for _ in 0..200 {
            assert_eq!(rig.tick(&infos, &["p1"], ON_P1).1, None, "it is all the operator sees");
        }
        rig.dark.clear();
        assert_eq!(rig.tick(&infos, &["p1"], ON_P1).1, Some(EditorMove::Minimise));
    }

    /// The operator's monitor is gone and the editor minimised; what is left of the displays,
    /// with the editor up and minimised.
    fn parked() -> (Rig, [DisplayInfo; 2], [DisplayInfo; 2]) {
        let mut rig = running(true);
        let up = [display("p1", 0, true), display("p2", 1920, false)];
        let hidden = [display("p1", 0, false), display("p2", 1920, false)];
        assert_eq!(rig.tick(&up, &["p1", "p2"], ON_P1).1, Some(EditorMove::Minimise));
        for _ in 0..20 {
            assert_eq!(rig.tick(&hidden, &["p1", "p2"], None).1, None);
        }
        (rig, up, hidden)
    }

    #[test]
    fn a_minimised_editor_comes_back_when_the_output_stays_dark() {
        let (mut rig, up, hidden) = parked();
        rig.dark = vec!["p1"];
        let start = rig.now;
        let ask = (0..200).find_map(|_| rig.tick(&hidden, &["p1", "p2"], None).1);
        assert_eq!(ask, Some(EditorMove::To { position: [40, 40], restore: true }));
        assert!(rig.now - start >= GONE);
        // There it stays, until the output has a picture again.
        for _ in 0..200 {
            assert_eq!(rig.tick(&up, &["p1", "p2"], ON_P1).1, None);
        }
        rig.dark.clear();
        assert_eq!(rig.tick(&up, &["p1", "p2"], ON_P1).1, Some(EditorMove::Minimise));
        // The operator's monitor is back: the editor goes to its place there, not to p1.
        let back = [display("op", 0, false), display("p1", 1920, false), display("p2", 3840, false)];
        let ask = (0..20).find_map(|_| rig.tick(&back, &["p1", "p2"], None).1);
        assert_eq!(ask, Some(EditorMove::To { position: [100, 50], restore: true }));
    }

    #[test]
    fn an_output_that_is_opened_again_does_not_move_the_editor() {
        let (mut rig, _, hidden) = parked();
        // Dark for 8 s, and for a moment not wanted at all.
        for _ in 0..3 {
            rig.dark = vec!["p1"];
            for _ in 0..32 {
                assert_eq!(rig.tick(&hidden, &["p1", "p2"], None).1, None);
            }
            rig.dark.clear();
            assert_eq!(rig.tick(&hidden, &["p1", "p2"], None).1, None);
            assert_eq!(rig.tick(&hidden, &["p2"], None).1, None);
        }
        // Nor an editor the operator brought up in front of it.
        let (mut rig, up, _) = parked();
        for i in 0..100 {
            rig.dark = if i % 10 < 8 { vec!["p1"] } else { Vec::new() };
            assert_eq!(rig.tick(&up, &["p1", "p2"], ON_P1).1, None);
        }
    }

    #[test]
    fn the_editor_does_not_move_to_a_projector_without_a_picture() {
        let mut rig = running(true);
        rig.dark = vec!["p2"];
        let left = [display("p1", 0, true), display("p2", 1920, false)];
        assert_eq!(rig.tick(&left, &["p1", "p2"], ON_P1).1, Some(EditorMove::Minimise));
    }
}
