//! How a picture lies on its surface: mirrored or not, and turned in steps of 90 degrees. Eight ways in
//! all, the ones a square tile fits back into its hole.

use penumbra_gpu::surfaces::Section;

/// The picture is mirrored left to right first, if at all, and then turned clockwise. Each of the eight
/// ways is one value of this only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    mirrored: bool,
    /// Quarter turns clockwise, 0 to 3.
    quarters: u8,
}

impl Turn {
    /// A quarter turn clockwise.
    pub const CLOCKWISE: Self = Self { mirrored: false, quarters: 1 };
    pub const MIRROR_LEFT_RIGHT: Self = Self { mirrored: true, quarters: 0 };
    pub const MIRROR_TOP_BOTTOM: Self = Self { mirrored: true, quarters: 2 };

    /// Turned clockwise by `degrees`; `None` unless these are whole quarters from 0 to 270.
    pub fn by(degrees: u32) -> Option<Self> {
        let quarters = u8::try_from(degrees / 90).ok().filter(|q| *q < 4 && degrees.is_multiple_of(90))?;
        Some(Self { mirrored: false, quarters })
    }

    /// Whether the picture is mirrored left to right, before it turns.
    pub fn is_mirrored(self) -> bool {
        self.mirrored
    }

    /// How far it is turned clockwise: 0, 90, 180 or 270.
    pub fn degrees(self) -> u32 {
        u32::from(self.quarters) * 90
    }

    /// This one first, then `next`.
    pub fn then(self, next: Self) -> Self {
        // Seen in a mirror, a turn goes the other way.
        let turned = if next.mirrored { 4 - self.quarters } else { self.quarters };
        Self { mirrored: self.mirrored != next.mirrored, quarters: (turned + next.quarters) % 4 }
    }

    /// What takes this one back.
    pub fn inverse(self) -> Self {
        if self.mirrored { self } else { Self { mirrored: false, quarters: (4 - self.quarters) % 4 } }
    }

    /// Where the point `p` of the picture lies on the surface, both from 0 to 1 from the top left.
    pub fn place(self, [x, y]: [f64; 2]) -> [f64; 2] {
        let x = if self.mirrored { 1.0 - x } else { x };
        match self.quarters {
            0 => [x, y],
            1 => [1.0 - y, x],
            2 => [1.0 - x, 1.0 - y],
            _ => [y, 1.0 - x],
        }
    }

    /// The part `x, y, width, height` of a picture as it lies on the surface.
    pub fn section(self, [x, y, w, h]: [f64; 4]) -> Section {
        let back = |at: f64, size: f64, back: bool| if back { (at + size, -size) } else { (at, size) };
        let (x, w) = back(x, w, self.mirrored != (self.quarters >= 2));
        let (y, h) = back(y, h, matches!(self.quarters, 1 | 2));
        Section { part: [x, y, w, h].map(|v| v as f32), swap: self.quarters % 2 == 1 }
    }
}

/// The eight ways.
#[cfg(test)]
pub(crate) fn all() -> impl Iterator<Item = Turn> {
    (0..8).map(|i| Turn { mirrored: i >= 4, quarters: i % 4 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
    }

    #[test]
    fn the_eight_ways_are_a_group_that_place_follows() {
        let p = [0.2, 0.3];
        assert!(near(Turn::CLOCKWISE.place([0.0, 0.0]), [1.0, 0.0]), "the top left goes to the top right");
        assert!(near(Turn::MIRROR_LEFT_RIGHT.place(p), [0.8, 0.3]));
        assert!(near(Turn::MIRROR_TOP_BOTTOM.place(p), [0.2, 0.7]));
        for a in all() {
            assert_eq!(a.then(a.inverse()), Turn::default());
            for b in all() {
                assert!(near(a.then(b).place(p), b.place(a.place(p))), "{a:?} {b:?}");
            }
            // The section is the way back, from the surface into the part.
            let s = a.section([0.5, 0.25, 0.25, 0.5]);
            let [u, v] = a.place(p).map(|v| v as f32);
            let [u, v] = if s.swap { [v, u] } else { [u, v] };
            let [x, y, w, h] = s.part;
            assert!(near([x + u * w, y + v * h].map(f64::from), [0.55, 0.4]), "{a:?}");
        }
        assert_eq!(
            [0, 90, 270, 360, 45].map(|d| Turn::by(d).map(Turn::degrees)),
            [Some(0), Some(90), Some(270), None, None]
        );
    }
}
