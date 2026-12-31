//! Where each pixel of a rendered picture comes from: through its crop, rotation, perspective and
//! orientation, and the lens's distortion, back to the sensor. See [`super::FrameParams`].

use super::optics::Lens;
use super::params::FrameParams;
use crate::orient;
use crate::raw::Raw;

/// A rendered picture's place on the sensor.
#[derive(Clone, Debug)]
pub(crate) struct Frame {
    /// The default crop: its corner in the active area, and its size.
    corner: [f64; 2],
    stored: [f64; 2],
    pub orientation: u16,
    /// The size of the upright frame, and of the straightened one.
    pub upright: [f64; 2],
    sin_cos: (f64, f64),
    /// Perspective, by half the frame's diagonal.
    lean: [f64; 2],
    /// The crop: its corner in the straightened frame, and its size.
    pub crop: [f64; 4],
    /// Rendered pixels to one of the sensor's.
    pub scale: f64,
    /// The rendered picture's size.
    pub size: (usize, usize),
}

impl Frame {
    /// The frame of `raw` under `params`, at most `longest` pixels to its longer side.
    pub(crate) fn new(raw: &Raw, params: &FrameParams, longest: Option<usize>) -> Self {
        let (x, y, w, h) = raw.crop;
        let orientation = params.orientation.unwrap_or(raw.orientation);
        let (uw, uh) = orient::size(w as usize, h as usize, orientation);
        let upright = [uw as f64, uh as f64];
        let mut frame = Frame {
            corner: [f64::from(x), f64::from(y)],
            stored: [f64::from(w), f64::from(h)],
            orientation,
            upright,
            sin_cos: match params.angle.rem_euclid(360.0) {
                // The quarter turns to the pixel.
                0.0 => (0.0, 1.0),
                90.0 => (1.0, 0.0),
                180.0 => (0.0, -1.0),
                270.0 => (-1.0, 0.0),
                angle => f64::from(angle).to_radians().sin_cos(),
            },
            // At 1 the far edge is half as large as the near one's.
            lean: [params.horizontal, params.vertical].map(|v| f64::from(v) / 3.0),
            crop: [0.0; 4],
            scale: 1.0,
            size: (0, 0),
        };
        frame.crop = match params.crop {
            Some([x, y, w, h]) => {
                let [x, y, w, h] = [x, y, w, h].map(f64::from);
                // To whole pixels, as it is at full size.
                let (x, y) = ((x * upright[0]).round(), (y * upright[1]).round());
                [
                    x,
                    y,
                    (w * upright[0]).round().max(1.0),
                    (h * upright[1]).round().max(1.0),
                ]
            }
            None => frame.filled(),
        };
        let [_, _, w, h] = frame.crop;
        let longer = w.max(h);
        frame.scale = longest.map_or(1.0, |n| (n.max(1) as f64 / longer).min(1.0));
        frame.size = match frame.scale < 1.0 {
            true => {
                let side = |n: f64| (n * frame.scale).round().max(1.0);
                (side(w) as usize, side(h) as usize)
            }
            false => (w as usize, h as usize),
        };
        frame
    }

    /// The largest crop of the picture's own proportions about its centre that has picture
    /// everywhere.
    fn filled(&self) -> [f64; 4] {
        let [w, h] = self.upright;
        if self.sin_cos == (0.0, 1.0) && self.lean == [0.0; 2] {
            return [0.0, 0.0, w, h];
        }
        let within = |part: f64| {
            // A straight side stays one through a rotation and a perspective, so its corners do.
            [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
                .iter()
                .all(|&(x, y)| {
                    let at = [w / 2.0 * (1.0 + x * part), h / 2.0 * (1.0 + y * part)];
                    let [u, v] = self.straightened(at);
                    (0.0..=w).contains(&u) && (0.0..=h).contains(&v)
                })
        };
        let (mut least, mut most) = (0.0, 1.5);
        for _ in 0..40 {
            let part = (least + most) / 2.0;
            match within(part) {
                true => least = part,
                false => most = part,
            }
        }
        let size = [w, h].map(|n| (n * least).floor().max(1.0));
        // Off the straightened frame's edges it would not be a crop of it.
        let size = [size[0].min(w), size[1].min(h)];
        [
            ((w - size[0]) / 2.0).round(),
            ((h - size[1]) / 2.0).round(),
            size[0],
            size[1],
        ]
    }

    /// The place in the upright frame of one in the straightened frame, both in pixels.
    fn straightened(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [w, h] = self.upright;
        let half = w.hypot(h) / 2.0;
        let (sin, cos) = self.sin_cos;
        let (dx, dy) = (x - w / 2.0, y - h / 2.0);
        // Turned back.
        let (dx, dy) = (dx * cos + dy * sin, dy * cos - dx * sin);
        let depth = 1.0 + (self.lean[0] * dx + self.lean[1] * dy) / half;
        // Past the horizon there is nothing.
        let depth = if depth > 0.05 { depth } else { f64::NAN };
        [dx / depth + w / 2.0, dy / depth + h / 2.0]
    }

    /// Where the middle of rendered pixel (`x`, `y`), or a place in it, is in the upright frame,
    /// as fractions of it.
    pub(crate) fn upright(&self, x: f64, y: f64) -> [f64; 2] {
        let scale = [
            self.crop[2] / self.size.0 as f64,
            self.crop[3] / self.size.1 as f64,
        ];
        let at = self.straightened([self.crop[0] + x * scale[0], self.crop[1] + y * scale[1]]);
        [at[0] / self.upright[0], at[1] / self.upright[1]]
    }

    /// Where a place in the upright frame, in its pixels, is in the rendered picture: the way back
    /// from [`Frame::upright`].
    pub(crate) fn rendered(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [w, h] = self.upright;
        let half = w.hypot(h) / 2.0;
        let (sin, cos) = self.sin_cos;
        let (dx, dy) = (x - w / 2.0, y - h / 2.0);
        let near = 1.0 - (self.lean[0] * dx + self.lean[1] * dy) / half;
        let near = if near > 0.0 { near } else { f64::NAN };
        let (dx, dy) = (dx / near, dy / near);
        let at = [dx * cos - dy * sin + w / 2.0, dy * cos + dx * sin + h / 2.0];
        [
            (at[0] - self.crop[0]) * self.size.0 as f64 / self.crop[2],
            (at[1] - self.crop[1]) * self.size.1 as f64 / self.crop[3],
        ]
    }

    /// The place in the active area, in pixels, of one in the upright frame.
    pub(crate) fn corrected(&self, [u, v]: [f64; 2]) -> [f64; 2] {
        let (u, v) = match self.orientation {
            2 => (1.0 - u, v),
            3 => (1.0 - u, 1.0 - v),
            4 => (u, 1.0 - v),
            5 => (v, u),
            6 => (v, 1.0 - u),
            7 => (1.0 - v, 1.0 - u),
            8 => (1.0 - v, u),
            _ => (u, v),
        };
        [
            self.corner[0] + u * self.stored[0],
            self.corner[1] + v * self.stored[1],
        ]
    }

    /// Whether each rendered pixel is one of the sensor's, moved whole.
    pub(crate) fn is_exact(&self, lens: &Lens) -> bool {
        self.scale == 1.0
            && self.lean == [0.0; 2]
            && self.sin_cos.0.abs().fract() == 0.0
            && self.sin_cos.1.abs().fract() == 0.0
            // An odd size turned a quarter lands between pixels.
            && (self.sin_cos.0 == 0.0 || (self.upright[0] - self.upright[1]) % 2.0 == 0.0)
            && lens.is_neutral()
    }

    /// The columns and rows of the active area, in pixels, that the rendered pixels at `xs` and
    /// `ys` come from: from the first to past the last, not held to the area.
    pub(crate) fn reach(
        &self,
        lens: &Lens,
        xs: std::ops::Range<usize>,
        ys: std::ops::Range<usize>,
    ) -> [std::ops::Range<f64>; 2] {
        let mut ends = [(f64::INFINITY, f64::NEG_INFINITY); 2];
        // Straight sides stay straight but for the lens, which bends them evenly: looked at
        // every 32 pixels and at both ends, inside too as a turn may put the most there.
        let every = |r: &std::ops::Range<usize>| {
            let (start, end) = (r.start, r.end);
            (start..end).step_by(32).chain([end]).collect::<Vec<_>>()
        };
        let (xs, ys) = (every(&xs), every(&ys));
        for &y in &ys {
            for &x in &xs {
                let at = self.corrected(self.upright(x as f64, y as f64));
                for c in 0..3 {
                    let from = lens.source(c, at);
                    for k in 0..2 {
                        if from[k].is_finite() {
                            ends[k] = (ends[k].0.min(from[k]), ends[k].1.max(from[k]));
                        }
                    }
                }
            }
        }
        // What bends between the places looked at is under a pixel or two.
        ends.map(|(least, most)| match least <= most {
            true => least - 2.0..most + 2.0,
            false => 0.0..0.0,
        })
    }
}
