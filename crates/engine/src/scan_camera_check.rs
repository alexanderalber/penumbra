//! What a camera's own corrections do to a scan's pictures, judged before the scan.
//!
//! A scan compares pictures: a pattern with its inverse, both with white and black. That works
//! while the same light gives the same picture. A camera that sets its exposure, its white balance
//! or its dynamic range by itself breaks it, and so does a projector that dims its lamp with the
//! picture. Two signs give them away: the picture goes on changing while the projector stands
//! still, and the picture stays as bright when the projector shows half its signal.

use serde_json::{Value as Json, json};

/// Least light over black (linear, 0 to 1) for a sample to count as lit by the projector.
const LIT: f32 = 0.01;
/// From here on (linear) a sample is clipped.
const CLIPPED: f32 = 0.95;
/// Fewest samples to judge by.
const MIN_SAMPLES: usize = 20;
/// The change of brightness, as a share, that a still projector's picture may show: noise and
/// mains flicker stay below it.
const STILL: f64 = 0.08;
/// The same for the balance of red or blue against green.
const COLOUR: f64 = 0.06;
/// Half the signal is about a fifth of the light. A camera with a flat profile makes it look like
/// half; one that sets its exposure again makes it look like all of it.
const STEP: f64 = 0.7;

/// What was measured. `None` where too few samples were lit, or not clipped.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraCheck {
    /// How much the brightness changed while the projector stood still, as a share.
    pub still: Option<f64>,
    /// How much the balance of red or blue against green changed meanwhile, as a share.
    pub colour: Option<f64>,
    /// The picture of half the signal over that of the full one, black taken off.
    pub step: Option<f64>,
}

/// A picture as samples of linear RGB.
type Samples = [[f32; 3]];

fn bright(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

fn clipped(c: [f32; 3]) -> bool {
    c.iter().any(|v| *v >= CLIPPED)
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.len() < MIN_SAMPLES {
        return None;
    }
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied()
}

/// How far a ratio is from 1, whichever way.
fn change(ratio: f64) -> f64 {
    if ratio > 0.0 { ratio.max(1.0 / ratio) - 1.0 } else { f64::INFINITY }
}

fn larger(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// How much brightness and colour changed from picture `a` to `b` of the same light, where it is
/// brighter than `black`.
fn drift(black: &Samples, a: &Samples, b: &Samples) -> (Option<f64>, Option<f64>) {
    let mut light = Vec::new();
    let mut balance = [Vec::new(), Vec::new()];
    for ((k, a), b) in black.iter().zip(a).zip(b) {
        if bright(*a) - bright(*k) < LIT {
            continue;
        }
        light.push(f64::from(bright(*b)) / f64::from(bright(*a)));
        if clipped(*a) || clipped(*b) || a.iter().chain(b).any(|v| *v <= 1e-4) {
            continue;
        }
        let sides = |[r, g, b]: [f32; 3]| [r / g, b / g].map(f64::from);
        for ((list, was), is) in balance.iter_mut().zip(sides(*a)).zip(sides(*b)) {
            list.push(is / was);
        }
    }
    let [red, blue] = balance.map(|v| median(v).map(change));
    (median(light).map(change), larger(red, blue))
}

/// Judges the pictures of black, of white early and late, and of half the signal early and late.
pub fn judge(black: &Samples, white: [&Samples; 2], half: [&Samples; 2]) -> CameraCheck {
    let (w, wc) = drift(black, white[0], white[1]);
    let (h, hc) = drift(black, half[0], half[1]);
    let mut step = Vec::new();
    for ((k, w), h) in black.iter().zip(white[1]).zip(half[1]) {
        let full = bright(*w) - bright(*k);
        if full >= LIT && !clipped(*w) {
            step.push(f64::from(bright(*h) - bright(*k)) / f64::from(full));
        }
    }
    CameraCheck { still: larger(w, h), colour: larger(wc, hc), step: median(step) }
}

impl CameraCheck {
    /// What to tell about the camera `name`: what was seen and what to do; `None` when it held still.
    pub fn warning(&self, name: &str) -> Option<String> {
        let percent = |v: f64| if v.is_finite() { format!("{:.0} %", v * 100.0) } else { "a lot".into() };
        let mut seen = Vec::new();
        if let Some(v) = self.still.filter(|v| *v > STILL) {
            seen.push(format!("its picture changed by {} while the projector's stood still", percent(v)));
        }
        if let Some(v) = self.colour.filter(|v| *v > COLOUR) {
            seen.push(format!("its colours shifted by {} while the projector's stood still", percent(v)));
        }
        if let Some(v) = self.step.filter(|v| *v > STEP) {
            seen.push(format!(
                "half the projector's signal still looked {} as bright as all of it, where about 20 % to 50 % is usual",
                percent(v)
            ));
        }
        if seen.is_empty() {
            return None;
        }
        Some(format!(
            "camera {name}: {}. The camera probably corrects its pictures by itself, which spoils a scan. Set \
             exposure, gain (ISO) and white balance to manual and turn off dynamic range (DRO, HDR, backlight \
             correction), then scan again. If they are, look for changing light in the room and for dynamic \
             contrast or a dynamic iris in the projector",
            seen.join("; ")
        ))
    }

    pub fn report(&self) -> Json {
        let round = |v: Option<f64>| v.filter(|v| v.is_finite()).map(|v| (v * 1000.0).round() / 1000.0);
        json!({
            "still_change": round(self.still),
            "colour_change": round(self.colour),
            "half_signal": round(self.step),
            "ok": self.warning("").is_none(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wall in light `level` under gain `gain`, red multiplied by `red`; half of it is lit.
    fn picture(level: f32, gain: f32, red: f32) -> Vec<[f32; 3]> {
        (0..200)
            .map(|i| {
                let paint = 0.3 + 0.4 * (i % 10) as f32 / 10.0;
                let light = if i < 100 { level * paint } else { 0.0 } + 0.02;
                [light * gain * red, light * gain, light * gain].map(|v| v.min(1.0))
            })
            .collect()
    }

    fn check(white: [f32; 2], half: [f32; 2], red: f32) -> CameraCheck {
        let (w, h) = (white.map(|g| picture(1.0, g, 1.0)), half.map(|g| picture(0.2, g, 1.0)));
        let late = picture(1.0, white[1], red);
        judge(&picture(0.0, 1.0, 1.0), [&w[0], &late], [&h[0], &h[1]])
    }

    #[test]
    fn a_camera_that_holds_still_passes() {
        let c = check([1.0, 1.0], [1.0, 1.0], 1.0);
        assert!(c.still.unwrap() < 1e-3 && (c.step.unwrap() - 0.2).abs() < 0.01, "{c:?}");
        assert_eq!(c.warning("/cam"), None);
        // A little flicker is no reason.
        assert_eq!(check([1.0, 1.04], [1.0, 0.97], 1.02).warning("/cam"), None);
    }

    #[test]
    fn automatic_exposure_shows_slow_and_fast() {
        // Slow: seen turning itself down.
        let w = check([1.0, 0.6], [0.6, 1.4], 1.0).warning("/cam").unwrap();
        assert!(w.contains("/cam") && w.contains("stood still") && w.contains("manual"), "{w}");
        // Fast: done before the first picture, so only the step tells.
        let c = check([1.0, 1.0], [4.6, 4.6], 1.0);
        assert!(c.still.unwrap() < 1e-3, "{c:?}");
        assert!(c.warning("/cam").unwrap().contains("half the projector's signal"), "{c:?}");
    }

    #[test]
    fn automatic_white_balance_shows_in_the_colours() {
        let w = check([1.0, 1.0], [1.0, 1.0], 0.85).warning("/cam").unwrap();
        assert!(w.contains("colours shifted"), "{w}");
    }

    #[test]
    fn clipped_or_unlit_pictures_are_not_judged() {
        // White clips everywhere: the step says nothing, and no false alarm comes of it.
        let [k, w, h] = [0.0, 1.0, 0.2].map(|level| picture(level, 9.0, 1.0));
        let c = judge(&k, [&w, &w], [&h, &h]);
        assert_eq!((c.step, c.warning("/cam")), (None, None), "{c:?}");
        let dark = picture(0.0, 1.0, 1.0);
        let c = judge(&dark, [&dark, &dark], [&dark, &dark]);
        assert_eq!(c, CameraCheck::default());
        assert_eq!(judge(&[], [&[], &[]], [&[], &[]]).warning("/cam"), None);
        assert_eq!(c.report()["ok"], true);
    }
}
