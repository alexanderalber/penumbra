//! Blob tracking on the CPU: pure functions and one stateful [`Tracker`], tested against
//! synthetic pictures.
//!
//! A frame arrives as a small [`Image`] (the GPU shrinks the camera picture before it is read
//! back, so everything here runs on a few hundred thousand pixels at most). The tracker
//!
//! 1. marks the pixels that differ from a learned background, or that are bright
//!    ([`Detect`]), as a [`Mask`];
//! 2. lets the background follow slow changes in the room ([`Settings::adapt`]);
//! 3. removes specks and fills holes ([`Mask::open`], [`Mask::close`]);
//! 4. finds the connected regions ([`components`]) and keeps those of a sensible size;
//! 5. matches them to the blobs of the frames before, so a blob keeps its id while it moves
//!    and through a short gap ([`Settings::reach`], [`Settings::hold`]);
//! 6. gives each the turned rectangle that stands for it ([`Moments`]), its angle followed from
//!    frame to frame.
//!
//! Coordinates are fractions of the picture, origin top left, as surface coordinates are.

mod blobs;
mod mask;
mod shape;

pub use blobs::{Blob, Detect, Settings, Tracker};
pub use mask::{Mask, Region, components};
pub use shape::{Moments, Rect};

/// Straight (not premultiplied) linear RGB, rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub data: Vec<[f32; 3]>,
}

impl Image {
    /// `None` when `data` does not hold `width * height` pixels.
    pub fn new(width: usize, height: usize, data: Vec<[f32; 3]>) -> Option<Self> {
        (width.checked_mul(height) == Some(data.len())).then_some(Image { width, height, data })
    }

    /// A picture of one colour.
    pub fn filled(width: usize, height: usize, color: [f32; 3]) -> Self {
        Image { width, height, data: vec![color; width.saturating_mul(height)] }
    }

    /// The picture at another size, each pixel the mean of what it covers.
    pub fn resized(&self, width: usize, height: usize) -> Image {
        let mut out = Image::filled(width, height, [0.0; 3]);
        if self.width == 0 || self.height == 0 || width == 0 || height == 0 {
            return out;
        }
        // The old pixels of a new one: every one it touches, at least one.
        let span = |i: usize, new: usize, old: usize| {
            let from = (i * old / new).min(old - 1);
            from..((i + 1) * old).div_ceil(new).clamp(from + 1, old)
        };
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0.0f32; 3];
                let mut n = 0.0f32;
                for oy in span(y, height, self.height) {
                    for ox in span(x, width, self.width) {
                        if let Some(c) = self.get(ox, oy) {
                            sum = [sum[0] + c[0], sum[1] + c[1], sum[2] + c[2]];
                            n += 1.0;
                        }
                    }
                }
                out.set(x, y, sum.map(|v| v / n.max(1.0)));
            }
        }
        out
    }

    pub fn get(&self, x: usize, y: usize) -> Option<[f32; 3]> {
        if x >= self.width {
            return None;
        }
        self.data.get(y.checked_mul(self.width)?.checked_add(x)?).copied()
    }

    pub fn set(&mut self, x: usize, y: usize, color: [f32; 3]) {
        if x >= self.width {
            return;
        }
        if let Some(p) =
            y.checked_mul(self.width).and_then(|i| i.checked_add(x)).and_then(|i| self.data.get_mut(i))
        {
            *p = color;
        }
    }
}

/// Rec. 709 luminance of linear RGB.
pub fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

#[cfg(test)]
mod tests;
