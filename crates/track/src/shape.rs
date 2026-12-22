//! How a region lies: the turned rectangle that stands for it.
//!
//! The rectangle has the region's area, its proportions and its direction, all from the
//! region's moments, so every pixel counts a little and a stray one hardly shows. The moments of
//! second order give the long axis of an oblong region. They say nothing about a square one, whose
//! second moments are the same in every direction; its fourth moment turns with it four times as
//! fast and gives the direction of its sides. A disc has neither, and no direction.
//!
//! Angles are degrees, counter-clockwise as seen on the picture, 0 upright.

/// From this ratio of its sides up a region has a long side, and its long axis is its direction.
const OBLONG: f64 = 1.3;
/// The least fourth moment (over the square of the second) that shows four sides: 0.6 for a
/// square, 0 for a disc.
const SQUARE: f64 = 0.25;

/// The central moments of a region, in pixels, y up.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Moments {
    /// Pixels.
    pub area: f64,
    /// Means of x x, x y, y y.
    pub xx: f64,
    pub xy: f64,
    pub yy: f64,
    /// Mean of (x + i y)^4, real and imaginary part.
    pub fourth: [f64; 2],
}

/// A turned rectangle in pixels: `angle` is how far its `width` side is turned from the picture's
/// x axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub angle: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    fn oblong(&self) -> bool {
        self.width.max(self.height) >= OBLONG * self.width.min(self.height)
    }
}

impl Moments {
    /// Adds the pixel at `(x, y)` from the region's centre, y down as rows run.
    pub(crate) fn add(&mut self, x: f64, y: f64) {
        let y = -y;
        let (re, im) = (x * x - y * y, 2.0 * x * y);
        self.area += 1.0;
        self.xx += x * x;
        self.xy += x * y;
        self.yy += y * y;
        self.fourth[0] += re * re - im * im;
        self.fourth[1] += 2.0 * re * im;
    }

    /// The sums so far as means. A pixel is a square, which adds a twelfth to both spreads.
    pub(crate) fn finish(&mut self) {
        let n = self.area.max(1.0);
        self.xx = self.xx / n + 1.0 / 12.0;
        self.xy /= n;
        self.yy = self.yy / n + 1.0 / 12.0;
        self.fourth = self.fourth.map(|v| v / n);
    }

    /// The spreads along and across the direction `angle`.
    fn spreads(&self, angle: f64) -> [f64; 2] {
        let (s, c) = angle.to_radians().sin_cos();
        let along = c * c * self.xx + 2.0 * s * c * self.xy + s * s * self.yy;
        [along.max(0.0), (self.xx + self.yy - along).max(0.0)]
    }

    /// The rectangle at `angle` with the region's area and its proportions there.
    fn at(&self, angle: f64) -> Rect {
        let [w, h] = self.spreads(angle).map(|v| (12.0 * v).sqrt());
        let scale = if w * h > 0.0 { (self.area / (w * h)).sqrt() } else { 1.0 };
        Rect { angle, width: w * scale, height: h * scale }
    }

    /// The long axis of an oblong region (true), or one of the four directions of a square one's
    /// sides (false); `None` for a region without a direction.
    fn direction(&self) -> Option<(f64, bool)> {
        let axis = 0.5 * (2.0 * self.xy).atan2(self.xx - self.yy).to_degrees();
        let [long, short] = self.spreads(axis);
        if long >= OBLONG * OBLONG * short {
            return Some((axis, true));
        }
        let [re, im] = self.fourth;
        let second = self.xx + self.yy;
        (re.hypot(im) >= SQUARE * second * second).then(|| (0.25 * (-im).atan2(-re).to_degrees(), false))
    }

    /// The rectangle of a region seen for the first time: turned by at most 45 degrees either
    /// way, so `width` is the side nearer to horizontal. Without a direction it is upright.
    pub fn rect(&self) -> Rect {
        let angle = self.direction().map_or(0.0, |(a, _)| near(a, 0.0, 90.0));
        self.at(wrap(angle))
    }

    /// The rectangle of a region that was `before` in the picture before. A rectangle looks the
    /// same turned by half a turn, a square by a quarter: of those the one nearest to `before` is
    /// taken, so the angle follows the region round and round, and the long side of an oblong one
    /// keeps its name. A region that lost its direction keeps the angle.
    pub fn follow(&self, before: &Rect) -> Rect {
        let angle = match self.direction() {
            None => before.angle,
            Some((axis, true)) if before.oblong() => {
                let axis = if before.width >= before.height { axis } else { axis + 90.0 };
                near(axis, before.angle, 180.0)
            }
            Some((axis, _)) => near(axis, before.angle, 90.0),
        };
        self.at(wrap(angle))
    }
}

/// Of `angle` plus any multiple of `step`, the one nearest to `to`.
fn near(angle: f64, to: f64, step: f64) -> f64 {
    angle + ((to - angle) / step).round() * step
}

/// Into -180 (not included) to 180.
fn wrap(angle: f64) -> f64 {
    let a = angle.rem_euclid(360.0);
    if a > 180.0 { a - 360.0 } else { a }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The moments of the pixels whose centres `inside` holds, about their mean.
    fn moments(inside: impl Fn(f64, f64) -> bool) -> Moments {
        let mut pixels = Vec::new();
        for y in 0..100 {
            for x in 0..100 {
                // An odd offset, so no shape sits exactly on the raster.
                let (x, y) = (f64::from(x) - 49.63, f64::from(y) - 50.21);
                if inside(x, y) {
                    pixels.push((x, y));
                }
            }
        }
        let n = pixels.len() as f64;
        let (cx, cy) = pixels.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n));
        let mut m = Moments::default();
        for (x, y) in pixels {
            m.add(x - cx, y - cy);
        }
        m.finish();
        m
    }

    /// A `w` x `h` rectangle turned counter-clockwise on the picture.
    fn rectangle(w: f64, h: f64, degrees: f64) -> Moments {
        let (s, c) = degrees.to_radians().sin_cos();
        // Rows run down, so the turn is mirrored.
        moments(move |x, y| (c * x - s * y).abs() <= w / 2.0 && (s * x + c * y).abs() <= h / 2.0)
    }

    fn close(r: Rect, angle: f64, w: f64, h: f64) {
        assert!(
            (r.angle - angle).abs() < 1.5 && (r.width - w).abs() < 0.6 && (r.height - h).abs() < 0.6,
            "{r:?} is not {w} x {h} at {angle}"
        );
    }

    #[test]
    fn a_rectangle_gives_its_angle_and_sides() {
        close(rectangle(30.0, 12.0, 0.0).rect(), 0.0, 30.0, 12.0);
        close(rectangle(30.0, 12.0, 25.0).rect(), 25.0, 30.0, 12.0);
        close(rectangle(30.0, 12.0, -40.0).rect(), -40.0, 30.0, 12.0);
        // Turned further, the other side is the one nearer to horizontal.
        close(rectangle(30.0, 12.0, 70.0).rect(), -20.0, 12.0, 30.0);
        close(rectangle(12.0, 30.0, 0.0).rect(), 0.0, 12.0, 30.0);
    }

    #[test]
    fn a_square_gives_the_angle_of_its_sides() {
        for angle in [0.0, 10.0, 30.0, -30.0, 44.0] {
            close(rectangle(16.0, 16.0, angle).rect(), angle, 16.0, 16.0);
            close(rectangle(18.0, 15.0, angle).rect(), angle, 18.0, 15.0);
        }
    }

    #[test]
    fn a_disc_has_no_direction() {
        for r in [4.0, 8.0, 20.0] {
            let m = moments(|x, y| x.hypot(y) <= r);
            assert_eq!(m.direction(), None, "radius {r}");
            let side = r * std::f64::consts::PI.sqrt();
            close(m.rect(), 0.0, side, side);
            let before = Rect { angle: 37.0, width: 10.0, height: 10.0 };
            assert_eq!(m.follow(&before).angle, 37.0, "the angle stays");
        }
        // An ellipse has a long axis.
        let m = moments(|x, y| (x / 20.0).hypot(y / 10.0) <= 1.0);
        assert!(m.rect().angle.abs() < 1.0 && m.rect().width > 1.9 * m.rect().height, "{:?}", m.rect());
    }

    #[test]
    fn a_followed_rectangle_turns_on_past_its_likenesses() {
        for (w, h) in [(30.0, 12.0), (12.0, 30.0), (16.0, 16.0)] {
            let mut rect = rectangle(w, h, 0.0).rect();
            for step in 1..=80 {
                let turned = f64::from(step) * 10.0;
                rect = rectangle(w, h, turned).follow(&rect);
                close(rect, wrap(turned), w, h);
            }
        }
        // Seen again after a long gap an oblong one has kept its long side.
        close(rectangle(30.0, 12.0, 70.0).follow(&rectangle(30.0, 12.0, 0.0).rect()), 70.0, 30.0, 12.0);
    }

    #[test]
    fn a_single_pixel_is_a_square_of_one() {
        let mut m = Moments::default();
        m.add(0.0, 0.0);
        m.finish();
        assert_eq!(m.rect(), Rect { angle: 0.0, width: 1.0, height: 1.0 });
    }
}
