//! Bayer demosaicing by colour difference along the row and along the column. Each direction's
//! green less red or blue is Hamilton and Adams's (US patent 5629734, 1997); the two are smoothed
//! along their own direction and weighed by the inverse of their squared gradients, after
//! Pekkucuksen and Altunbasak, "Gradient based threshold free color filter array interpolation"
//! (ICIP 2010), with a shorter reach. No choice is made between them, so it vectorises well;
//! edges reflect the image, keeping the filter pattern in step.
//!
//! Other patterns (X-Trans) are demosaiced by colour difference: green from its nearest
//! samples, then red and blue as green plus the nearby difference from green.

use std::ops::Range;
use wide::f32x8;

/// A colour filter's repeating pattern (0 red, 1 green, 2 blue), row by row from the
/// active area's top-left corner: 2x2 for Bayer sensors, 6x6 for X-Trans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cfa {
    width: usize,
    height: usize,
    colours: [u8; 36],
}

impl Cfa {
    /// A 2x2 pattern; colours past blue are taken as blue.
    pub fn bayer(colours: [u8; 4]) -> Self {
        let mut c = [0; 36];
        for (o, v) in c.iter_mut().zip(colours) {
            *o = v.min(2);
        }
        Cfa {
            width: 2,
            height: 2,
            colours: c,
        }
    }

    /// A pattern of up to 6x6, or `None` if the colours do not fill it or one is not red,
    /// green or blue.
    pub fn new(width: usize, height: usize, colours: &[u8]) -> Option<Self> {
        if !(1..=6).contains(&width)
            || !(1..=6).contains(&height)
            || colours.len() != width * height
            || colours.iter().any(|&c| c > 2)
        {
            return None;
        }
        let mut c = [0; 36];
        c[..colours.len()].copy_from_slice(colours);
        Some(Cfa {
            width,
            height,
            colours: c,
        })
    }

    /// The colour at row `y`, column `x` of the active area.
    pub fn at(&self, y: usize, x: usize) -> u8 {
        self.colours[y % self.height * self.width + x % self.width]
    }

    /// The pattern's width and height.
    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// The four colours of a 2x2 pattern.
    pub fn as_bayer(&self) -> Option<[u8; 4]> {
        (self.size() == (2, 2)).then(|| [0, 1, 2, 3].map(|i| self.colours[i]))
    }
}

/// Rows made one at a time, the last few of them kept: a row of the demosaic reads those near it,
/// and a whole image of floats costs more to get from the system than to work out.
struct Window {
    rows: Vec<f32>,
    width: usize,
    /// The row each slot holds.
    held: Vec<usize>,
}

impl Window {
    /// Room for `count` rows, none made yet.
    fn new(count: usize, width: usize) -> Self {
        Window {
            rows: vec![0.0; count * width],
            width,
            held: vec![usize::MAX; count],
        }
    }

    /// Forget the rows made, those to come being `width` long.
    fn reset(&mut self, width: usize) {
        self.width = width;
        self.rows.resize(self.held.len() * width, 0.0);
        self.held.fill(usize::MAX);
    }

    /// Have `make` make row `y` unless it is held already.
    fn need(&mut self, y: usize, make: impl FnOnce(&mut [f32])) {
        let slot = y % self.held.len();
        if self.held[slot] != y {
            make(&mut self.rows[slot * self.width..][..self.width]);
            self.held[slot] = y;
        }
    }

    /// Row `y`, one of the last few made.
    fn row(&self, y: usize) -> &[f32] {
        &self.rows[y % self.held.len() * self.width..][..self.width]
    }
}

/// The rows a demosaic keeps between one row and the next.
pub struct Lines([Window; 3]);

impl Lines {
    /// Forget the rows held: other columns are next.
    pub fn reset(&mut self) {
        for window in &mut self.0 {
            window.reset(window.width);
        }
    }
}

/// Demosaic `plane` under any pattern by colour difference, into interleaved RGB clamped
/// to [0, 1]: green from the green samples around each pixel (orthogonal ones counting
/// twice as much as diagonal ones, the next ring out if there are none), then red and blue
/// as green plus the difference from green at that colour's samples within two pixels,
/// nearer ones counting more.
#[cfg(test)]
pub fn by_difference(plane: &[f32], width: usize, height: usize, cfa: &Cfa) -> Vec<f32> {
    let d = Difference::new(width, height, *cfa, |y, row: &mut [f32]| {
        row.copy_from_slice(&plane[y * width..(y + 1) * width])
    });
    let mut lines = d.lines();
    all_rows(width, height, |y, row| d.row(y, &mut lines, row))
}

/// Demosaic `plane` (`width` x `height`, values in [0, 1]) under the 2x2 filter `cfa`
/// (0 red, 1 green, 2 blue, row by row) into interleaved RGB clamped to [0, 1].
#[cfg(test)]
pub fn directional(plane: &[f32], width: usize, height: usize, cfa: [u8; 4]) -> Vec<f32> {
    let m = Directional::new(
        width,
        height,
        cfa,
        |y, xs: Range<usize>, row: &mut [f32]| row.copy_from_slice(&plane[y * width..][xs]),
    );
    let mut lines = m.lines();
    all_rows(width, height, |y, row| m.row(y, 0..width, &mut lines, row))
}

/// Every row of a `width` x `height` image as `row` fills them, interleaved.
#[cfg(test)]
fn all_rows(width: usize, height: usize, mut row: impl FnMut(usize, &mut [f32])) -> Vec<f32> {
    let mut planes = vec![0.0f32; width * 3];
    let mut out = Vec::new();
    for y in 0..height {
        row(y, &mut planes);
        out.extend((0..width * 3).map(|i| planes[i % 3 * width + i / 3]));
    }
    out
}

/// The demosaic by colour difference (green from its nearest samples, then red and blue) a row
/// at a time, from the plane's rows as `fill` fills them.
pub struct Difference<F> {
    fill: F,
    width: usize,
    height: usize,
    cfa: Cfa,
    /// Per pattern position, then radius (1 to 3) and colour: the neighbours [`Self::mean`]
    /// weighs away from the image's edges, in its order, with their weights.
    taps: Vec<[[Vec<Tap>; 3]; 3]>,
    /// Per row of the pattern: green within one pixel, then red and blue within two, eight
    /// pixels at a time.
    wide: Vec<[Option<Taps>; 3]>,
    clip: bool,
}

/// A neighbour's row and column offsets, and its weight.
type Tap = (isize, isize, f32);

/// [`Tap`]s of a pattern row's positions eight at a time, from each of its columns on.
struct Taps {
    radius: usize,
    /// By rows down from two above and columns across from two before: 0 for the positions whose
    /// tap it is not, which leaves their sums as they are.
    weights: Vec<[[f32x8; 5]; 5]>,
    total: Vec<f32x8>,
}

impl Taps {
    /// The weighted mean at the eight pixels from column `x` on, `rows` those from two above.
    #[inline(always)]
    fn mean(&self, rows: &[&[f32]; 5], x: usize) -> f32x8 {
        // Everything the eight read, one bounds check a row.
        let near = rows.map(|row| row[x - 2..].first_chunk::<12>().unwrap_or(&[0.0; 12]));
        let phase = x % self.total.len();
        let weights = &self.weights[phase];
        let sum = if self.radius == 1 {
            Self::sum::<1>(weights, near)
        } else {
            Self::sum::<2>(weights, near)
        };
        sum / self.total[phase]
    }

    #[inline(always)]
    fn sum<const RADIUS: usize>(weights: &[[f32x8; 5]; 5], near: [&[f32; 12]; 5]) -> f32x8 {
        let mut sum = f32x8::ZERO;
        for (down, (weights, near)) in weights.iter().zip(near).enumerate() {
            for (across, &weight) in weights.iter().enumerate() {
                let far = down.abs_diff(2).max(across.abs_diff(2));
                if (1..=RADIUS).contains(&far) {
                    sum += weight * eight(near, across);
                }
            }
        }
        sum
    }
}

/// The eight of `row` from `x` on.
#[inline(always)]
fn eight(row: &[f32], x: usize) -> f32x8 {
    f32x8::from(&row[x..x + 8])
}

impl<F: Fn(usize, &mut [f32])> Difference<F> {
    /// How far [`Self::mean`] reaches.
    const REACH: usize = 3;

    pub fn new(width: usize, height: usize, cfa: Cfa, fill: F) -> Self {
        let (pw, ph) = cfa.size();
        let taps: Vec<[[Vec<Tap>; 3]; 3]> = (0..pw * ph)
            .map(|phase| {
                let (py, px) = (phase / pw, phase % pw);
                std::array::from_fn(|r| {
                    let radius = r as isize + 1;
                    std::array::from_fn(|want| {
                        let mut taps = Vec::new();
                        for dy in -radius..=radius {
                            for dx in -radius..=radius {
                                // Positions offset by whole patterns, so never negative.
                                let (yy, xx) =
                                    ((py + 6 * ph) as isize + dy, (px + 6 * pw) as isize + dx);
                                if (dy, dx) != (0, 0)
                                    && cfa.at(yy as usize, xx as usize) == want as u8
                                {
                                    taps.push((dy, dx, 1.0 / (dy * dy + dx * dx) as f32));
                                }
                            }
                        }
                        taps
                    })
                })
            })
            .collect();
        let eights = |py: usize, radius: isize, want: usize| {
            let at = |px: usize| &taps[py * pw + px % pw][radius as usize - 1][want];
            // A position of another colour with no tap looks farther out: a pixel at a time.
            if (0..pw).any(|px| usize::from(cfa.at(py, px)) != want && at(px).is_empty()) {
                return None;
            }
            let lanes = |px: usize, of: &dyn Fn(usize) -> f32| {
                f32x8::from(std::array::from_fn::<f32, 8, _>(|l| of(px + l)))
            };
            let weight = |px: usize, down: usize, across: usize| {
                let tap = (down as isize - 2, across as isize - 2);
                let tap = at(px).iter().find(|t| (t.0, t.1) == tap);
                tap.map_or(0.0, |t| t.2)
            };
            let square = |px| {
                std::array::from_fn(|down| {
                    std::array::from_fn(|across| lanes(px, &|px| weight(px, down, across)))
                })
            };
            let total = |px: usize| at(px).iter().fold(0.0, |total, t| total + t.2);
            Some(Taps {
                radius: radius as usize,
                weights: (0..pw).map(square).collect(),
                total: (0..pw).map(|px| lanes(px, &total)).collect(),
            })
        };
        let wide = (0..ph)
            .map(|py| [eights(py, 2, 0), eights(py, 1, 1), eights(py, 2, 2)])
            .collect();
        Difference {
            fill,
            width,
            height,
            cfa,
            taps,
            wide,
            clip: true,
        }
    }

    /// Without holding what comes out to [0, 1].
    pub fn unclipped(self) -> Self {
        Self {
            clip: false,
            ..self
        }
    }

    pub fn lines(&self) -> Lines {
        // Of the plane, and of green with the plane's difference from it after it.
        Lines([
            Window::new(11, self.width),
            Window::new(7, 2 * self.width),
            Window::new(0, 0),
        ])
    }

    /// The `want` samples' `value` within `radius` of (`y`, `x`), weighted by inverse squared
    /// distance, or `None` without any.
    fn mean(
        &self,
        y: usize,
        x: usize,
        radius: isize,
        want: u8,
        value: impl Fn(usize, usize) -> f32,
    ) -> Option<f32> {
        let (mut sum, mut weight) = (0.0f32, 0.0f32);
        let inside = y >= Self::REACH
            && x >= Self::REACH
            && y + Self::REACH < self.height
            && x + Self::REACH < self.width;
        if inside {
            let (pw, ph) = self.cfa.size();
            let phase = (y % ph) * pw + x % pw;
            for &(dy, dx, w) in &self.taps[phase][radius as usize - 1][usize::from(want)] {
                sum += w * value(y.wrapping_add_signed(dy), x.wrapping_add_signed(dx));
                weight += w;
            }
            return (weight > 0.0).then_some(sum / weight);
        }
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let (yy, xx) = (y as isize + dy, x as isize + dx);
                if (dy, dx) == (0, 0) || yy < 0 || xx < 0 {
                    continue;
                }
                let (yy, xx) = (yy as usize, xx as usize);
                if yy >= self.height || xx >= self.width || self.cfa.at(yy, xx) != want {
                    continue;
                }
                let w = 1.0 / (dy * dy + dx * dx) as f32;
                sum += w * value(yy, xx);
                weight += w;
            }
        }
        (weight > 0.0).then_some(sum / weight)
    }

    /// The columns of row `y` to work out eight at a time under `taps`.
    fn eights(&self, y: usize, taps: &Option<Taps>) -> std::iter::StepBy<std::ops::Range<usize>> {
        let r = Self::REACH;
        let inside = taps.is_some() && y >= r && y + r < self.height && self.width >= 2 * r;
        let count = if inside { (self.width - 2 * r) / 8 } else { 0 };
        (r..r + count * 8).step_by(8)
    }

    /// Which of the eight pixels from (`y`, `x`) on are `colour`.
    fn own(&self, y: usize, x: usize, colour: u8) -> f32x8 {
        let own = |l| f32::from(u8::from(self.cfa.at(y, x + l) == colour));
        f32x8::from(std::array::from_fn::<f32, 8, _>(own)).simd_gt(f32x8::ZERO)
    }

    /// Row `y`'s green, then how far the plane is from it.
    fn green(&self, y: usize, plane: &Window, out: &mut [f32]) {
        let (green, apart) = out.split_at_mut(self.width);
        let own = plane.row(y);
        let sample = |y: usize, x: usize| plane.row(y)[x];
        let taps = &self.wide[y % self.cfa.size().1][1];
        let eights = self.eights(y, taps);
        let (from, to) = (Self::REACH, Self::REACH + 8 * eights.len());
        if let Some(taps) = taps
            && eights.len() > 0
        {
            let rows = std::array::from_fn(|k| plane.row(y + k - 2));
            let greens: Vec<f32x8> = (0..self.cfa.size().0).map(|x| self.own(y, x, 1)).collect();
            for x in eights {
                let mean = taps.mean(&rows, x);
                let v = greens[x % greens.len()].select(eight(own, x), mean);
                green[x..x + 8].copy_from_slice(&v.to_array());
            }
        }
        for x in (0..self.width).filter(|x| !(from..to).contains(x)) {
            green[x] = if self.cfa.at(y, x) == 1 {
                own[x]
            } else {
                self.mean(y, x, 1, 1, sample)
                    .or_else(|| self.mean(y, x, 2, 1, sample))
                    .unwrap_or(own[x])
            };
        }
        for ((d, v), g) in apart.iter_mut().zip(own).zip(green) {
            *d = v - *g;
        }
    }

    /// Row `y`'s red, then its green, then its blue.
    pub fn row(&self, y: usize, Lines([plane, green, _]): &mut Lines, out: &mut [f32]) {
        let (width, last) = (self.width, self.height - 1);
        for near in y.saturating_sub(3)..=(y + 3).min(last) {
            for row in near.saturating_sub(2)..=(near + 2).min(last) {
                plane.need(row, |out| (self.fill)(row, out));
            }
            green.need(near, |out| self.green(near, plane, out));
        }
        let (plane, green) = (&*plane, &*green);
        let (own, g) = (plane.row(y), &green.row(y)[..width]);
        let difference = |y: usize, x: usize| green.row(y)[width + x];
        for (c, out) in out.chunks_exact_mut(width).enumerate() {
            if c == 1 {
                out.copy_from_slice(g);
            } else {
                let colour = c as u8;
                let taps = &self.wide[y % self.cfa.size().1][c];
                let eights = self.eights(y, taps);
                let (from, to) = (Self::REACH, Self::REACH + 8 * eights.len());
                if let Some(taps) = taps
                    && eights.len() > 0
                {
                    let rows = std::array::from_fn(|k| &green.row(y + k - 2)[width..]);
                    let here: Vec<f32x8> = (0..self.cfa.size().0)
                        .map(|x| self.own(y, x, colour))
                        .collect();
                    for x in eights {
                        let v = eight(g, x) + taps.mean(&rows, x);
                        let v = here[x % here.len()].select(eight(own, x), v);
                        out[x..x + 8].copy_from_slice(&v.to_array());
                    }
                }
                for x in (0..width).filter(|x| !(from..to).contains(x)) {
                    out[x] = if self.cfa.at(y, x) == colour {
                        own[x]
                    } else {
                        g[x] + self
                            .mean(y, x, 2, colour, difference)
                            .or_else(|| self.mean(y, x, 3, colour, difference))
                            .unwrap_or(0.0)
                    };
                }
            }
            if self.clip {
                out.iter_mut().for_each(|v| *v = v.clamp(0.0, 1.0));
            }
        }
    }
}

/// The least a direction's squared gradients count as: flat areas and noise favour neither.
const LEVEL: f32 = 1e-4;

/// The Bayer demosaic a row at a time, from the plane's rows as `fill` fills the columns asked
/// for of them. Its steps run a little past the columns they need, whole vectors throughout.
pub struct Directional<F> {
    fill: F,
    width: usize,
    height: usize,
    cfa: [u8; 4],
    clip: bool,
}

impl<F: Fn(usize, Range<usize>, &mut [f32])> Directional<F> {
    /// Rows and columns kept on every side: one more than are read, an even number keeping the
    /// pattern in step.
    const PAD: usize = 6;

    /// How much longer a kept row is than the columns asked for: [`Self::PAD`] either side, and
    /// room for the vectors that run past them.
    const LONGER: usize = 20;

    pub fn new(width: usize, height: usize, cfa: [u8; 4], fill: F) -> Self {
        Directional {
            fill,
            width,
            height,
            cfa,
            clip: true,
        }
    }

    /// Without holding what comes out to [0, 1].
    pub fn unclipped(self) -> Self {
        Self {
            clip: false,
            ..self
        }
    }

    /// For any columns: [`Lines::reset`] says when others are next.
    pub fn lines(&self) -> Lines {
        Lines([Window::new(6, 0), Window::new(5, 0), Window::new(3, 0)])
    }

    /// Whether row `y` starts with green.
    fn green_first(&self, y: usize) -> bool {
        self.cfa[(y & 1) * 2] == 1
    }

    /// The columns `xs` and [`Self::PAD`] on either side of row `y - PAD` of the plane, reflected
    /// where outside the image. Reflecting about the edge pixels keeps every padded pixel's
    /// filter colour that of its position.
    fn padded(&self, y: usize, xs: &Range<usize>, out: &mut [f32]) {
        // Both count from `PAD` before the first.
        let reflect = |i: usize, n: usize| -> usize {
            let period = (2 * (n - 1)).max(1);
            let i = (i + Self::PAD * period - Self::PAD) % period;
            i.min(period - i)
        };
        let columns = xs.start.saturating_sub(Self::PAD)..(xs.end + Self::PAD).min(self.width);
        let from = columns.start + Self::PAD - xs.start;
        let to = from + columns.len();
        (self.fill)(reflect(y, self.height), columns, &mut out[from..to]);
        for i in (0..from).chain(to..xs.len() + 2 * Self::PAD) {
            out[i] = out[reflect(xs.start + i, self.width) + Self::PAD - xs.start];
        }
    }

    /// Green less the other colour of a row, along it, then green less the other colour of each
    /// column, along that: one of the two sampled, the other from the pixels either side,
    /// corrected by how the sampled one curves. `rows` are the plane's from two above.
    fn apart(green_first: bool, rows: [&[f32]; 5], out: &mut [f32]) {
        let (across, down) = out.split_at_mut(rows[0].len());
        let sign = if green_first { -0.25 } else { 0.25 };
        let sign =
            f32x8::from([0, 1, 2, 3, 4, 5, 6, 7].map(|l| if l % 2 == 0 { sign } else { -sign }));
        for x in (2..across.len() - 9).step_by(8) {
            // Everything the eight read, one bounds check a row.
            let near = rows.map(|row| row[x - 2..].first_chunk::<12>().unwrap_or(&[0.0; 12]));
            let v = |down: usize, across: usize| eight(near[down], across);
            let apart =
                |beside: f32x8, far: f32x8| sign * (f32x8::splat(2.0) * (beside - v(2, 2)) - far);
            let row = apart(v(2, 1) + v(2, 3), v(2, 0) + v(2, 4));
            let column = apart(v(1, 2) + v(3, 2), v(0, 2) + v(4, 2));
            across[x..x + 8].copy_from_slice(&row.to_array());
            down[x..x + 8].copy_from_slice(&column.to_array());
        }
    }

    /// Green less the sampled colour at a row's red or blue pixels: along the row and along the
    /// column, each smoothed that way and weighed by the other's gradients nearby. `rows` are
    /// [`Self::apart`]'s from two above; room for the gradients follows in `out`.
    fn difference(rows: [&[f32]; 5], out: &mut [f32]) {
        let width = out.len() / 3;
        let (out, gradients) = out.split_at_mut(width);
        let (steep_across, steep_down) = gradients.split_at_mut(width);
        let rows = rows.map(|row| row.split_at(width));
        // Those the eight at `x` read of a row, from the one before.
        fn near(row: &[f32], x: usize) -> &[f32; 10] {
            row[x - 1..].first_chunk().unwrap_or(&[0.0; 10])
        }
        let square = |v: f32x8| v * v;
        for x in (3..width - 9).step_by(8) {
            let across = [1, 2, 3].map(|k| near(rows[k].0, x));
            let down = rows.map(|row| near(row.1, x));
            let a = across.map(|row| square(eight(row, 2) - eight(row, 0)));
            let d = [1, 2, 3].map(|k| square(eight(down[k + 1], 1) - eight(down[k - 1], 1)));
            steep_across[x..x + 8].copy_from_slice(&(a[0] + a[1] + a[2]).to_array());
            steep_down[x..x + 8].copy_from_slice(&(d[0] + d[1] + d[2]).to_array());
        }
        let (half, quarter) = (f32x8::splat(0.5), f32x8::splat(0.25));
        for x in (4..width - 9).step_by(8) {
            let [a, d] = [&*steep_across, &*steep_down].map(|steep| {
                let steep = near(steep, x);
                eight(steep, 0) + eight(steep, 1) + eight(steep, 2) + f32x8::splat(LEVEL)
            });
            let here = near(rows[2].0, x);
            let [above, down, below] = [1, 2, 3].map(|k| eight(near(rows[k].1, x), 1));
            let row = half * eight(here, 1) + quarter * (eight(here, 0) + eight(here, 2));
            let column = half * down + quarter * (above + below);
            let v = (d * row + a * column) / (a + d);
            out[x..x + 8].copy_from_slice(&v.to_array());
        }
    }

    /// The red of row `y`'s columns `xs`, then their green, then their blue. `xs` starts at an
    /// even column.
    pub fn row(&self, y: usize, xs: Range<usize>, lines: &mut Lines, out: &mut [f32]) {
        let Lines([plane, apart, difference]) = lines;
        let kept = xs.len() + Self::LONGER;
        if plane.width != kept {
            plane.reset(kept);
            apart.reset(2 * kept);
            difference.reset(3 * kept);
        }
        // Rows are kept by their number from `PAD` above the image.
        let y = y + Self::PAD;
        // Each step asks for rows only when it runs: those a kept row was made from may be gone.
        for near in y - 1..=y + 1 {
            difference.need(near, |out| {
                for row in near - 2..=near + 2 {
                    apart.need(row, |out| {
                        for row in row - 2..=row + 2 {
                            plane.need(row, |out| self.padded(row, &xs, out));
                        }
                        let rows = std::array::from_fn(|k| plane.row(row + k - 2));
                        Self::apart(self.green_first(row), rows, out);
                    });
                }
                Self::difference(std::array::from_fn(|k| apart.row(near + k - 2)), out);
            });
        }
        let samples = plane.row(y);
        let [above, here, below] = [y - 1, y, y + 1].map(|y| difference.row(y));
        let first = self.green_first(y);
        let greens = f32x8::from(std::array::from_fn::<f32, 8, _>(|l| {
            if (l % 2 == 0) == first { -1.0 } else { 1.0 }
        }))
        .simd_lt(f32x8::ZERO);
        let (red, rest) = out.split_at_mut(xs.len());
        let (green, blue) = rest.split_at_mut(xs.len());
        // The colour the row samples beside green, and the other.
        let (own, other) = if self.cfa[(y & 1) * 2 + usize::from(first)] == 0 {
            (red, blue)
        } else {
            (blue, red)
        };
        let (half, quarter) = (f32x8::splat(0.5), f32x8::splat(0.25));
        let outs = own
            .chunks_mut(8)
            .zip(green.chunks_mut(8))
            .zip(other.chunks_mut(8));
        for (k, ((own, green), other)) in outs.enumerate() {
            let x = k * 8 + Self::PAD;
            let centre = eight(samples, x);
            // Everything the eight read, one bounds check a row.
            let [above, here, below] = [above, here, below]
                .map(|row| row[x - 1..].first_chunk::<10>().unwrap_or(&[0.0; 10]));
            let g = centre + eight(here, 1);
            let diagonal = eight(above, 0) + eight(above, 2) + eight(below, 0) + eight(below, 2);
            let along_row = centre - half * (eight(here, 0) + eight(here, 2));
            let along_column = centre - half * (eight(above, 1) + eight(below, 1));
            // At green, and at the row's other colour.
            for (out, at_green, at_own) in [
                (own, along_row, centre),
                (green, centre, g),
                (other, along_column, g - quarter * diagonal),
            ] {
                let v = greens.select(at_green, at_own);
                let v = match self.clip {
                    true => crate::develop::color::clamp8(v, 0.0, 1.0).to_array(),
                    false => v.to_array(),
                };
                match out.as_mut_array::<8>() {
                    Some(out) => *out = v,
                    None => out.copy_from_slice(&v[..out.len()]),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;
    use rstest::rstest;

    const PATTERNS: [[u8; 4]; 4] = [[0, 1, 1, 2], [2, 1, 1, 0], [1, 0, 2, 1], [1, 2, 0, 1]];

    /// Fujifilm's X-Trans pattern.
    const XTRANS: [u8; 36] = [
        1, 1, 0, 1, 1, 2, 1, 1, 2, 1, 1, 0, 2, 0, 1, 0, 2, 1, 1, 1, 2, 1, 1, 0, 1, 1, 0, 1, 1, 2,
        0, 2, 1, 2, 0, 1,
    ];

    #[gtest]
    fn patterns_wrap_and_refuse_what_is_not_a_filter() {
        let x = Cfa::new(6, 6, &XTRANS).unwrap();
        expect_that!(x.at(7, 8), eq(x.at(1, 2)));
        expect_that!(x.as_bayer(), none());
        expect_that!(Cfa::bayer([0, 1, 1, 2]).as_bayer(), some(eq([0, 1, 1, 2])));
        expect_that!(Cfa::new(6, 6, &XTRANS[..35]), none());
        expect_that!(Cfa::new(2, 2, &[0, 1, 3, 2]), none());
        expect_that!(Cfa::new(7, 1, &[1; 7]), none());
    }

    proptest! {
        #[test]
        fn a_flat_colour_survives_any_pattern(
            rgb in [0.05f32..0.95, 0.05f32..0.95, 0.05f32..0.95],
            bayer in any::<bool>(),
        ) {
            let cfa = if bayer { Cfa::bayer([1, 0, 2, 1]) } else { Cfa::new(6, 6, &XTRANS).unwrap() };
            let (w, h) = (13, 11);
            let plane: Vec<f32> = (0..w * h).map(|i| rgb[usize::from(cfa.at(i / w, i % w))]).collect();
            let out = by_difference(&plane, w, h, &cfa);
            for px in out.chunks(3) {
                for c in 0..3 {
                    prop_assert!((px[c] - rgb[c]).abs() < 1e-5);
                }
            }
        }
    }

    #[gtest]
    fn a_gradient_stays_a_gradient_under_x_trans() {
        // Grey ramping left to right: every channel follows it to within a step.
        let cfa = Cfa::new(6, 6, &XTRANS).unwrap();
        let (w, h) = (24, 12);
        let plane: Vec<f32> = (0..w * h).map(|i| (i % w) as f32 / w as f32).collect();
        let out = by_difference(&plane, w, h, &cfa);
        for y in 2..h - 2 {
            for x in 2..w - 2 {
                for c in 0..3 {
                    let v = out[(y * w + x) * 3 + c];
                    expect_that!((v - x as f32 / w as f32).abs(), lt(1.0 / w as f32));
                }
            }
        }
    }

    /// A flat colour mosaicked under `cfa`.
    fn mosaic(rgb: [f32; 3], width: usize, height: usize, cfa: [u8; 4]) -> Vec<f32> {
        (0..width * height)
            .map(|i| rgb[cfa[((i / width) & 1) * 2 + ((i % width) & 1)] as usize])
            .collect()
    }

    #[rstest]
    fn a_flat_colour_comes_back_everywhere(
        #[values(0, 1, 2, 3)] pattern: usize,
        #[values((8, 6), (1, 1), (2, 3), (5, 2))] size: (usize, usize),
    ) {
        let (width, height) = size;
        let rgb = [0.6, 0.3, 0.1];
        let cfa = PATTERNS[pattern];
        let out = directional(&mosaic(rgb, width, height, cfa), width, height, cfa);
        assert_that!(out.len(), eq(width * height * 3));
        // The filters' weights sum to one, so a flat field is reproduced exactly; the
        // tiniest images reflect onto themselves and are only held in range.
        if width >= 3 && height >= 3 {
            for px in out.as_chunks::<3>().0 {
                assert_that!(
                    px,
                    elements_are![near(0.6, 1e-5), near(0.3, 1e-5), near(0.1, 1e-5)]
                );
            }
        }
    }

    #[gtest]
    fn sampled_values_pass_through() {
        let (width, height) = (6, 6);
        let cfa = PATTERNS[0];
        let plane: Vec<f32> = (0..width * height).map(|i| (i % 7) as f32 / 7.0).collect();
        let out = directional(&plane, width, height, cfa);
        for (i, &v) in plane.iter().enumerate() {
            let colour = cfa[((i / width) & 1) * 2 + ((i % width) & 1)] as usize;
            expect_that!(out[i * 3 + colour], near(v, 1e-6));
        }
    }

    #[rstest]
    fn linear_ramps_are_reproduced_away_from_the_edges(#[values(0, 1, 2, 3)] pattern: usize) {
        // Each channel its own plane a + bx + cy, slopes distinct and non-zero in both
        // directions: the symmetric filters reproduce any plane exactly, so a tap
        // moved to the wrong side shows wherever the slope along it is non-zero.
        let planes = [
            (0.2, 0.011, 0.023),
            (0.3, 0.031, -0.013),
            (0.6, -0.017, 0.007),
        ];
        let (width, height) = (19, 15);
        let cfa = PATTERNS[pattern];
        let value = |c: usize, x: usize, y: usize| {
            let (a, b, d) = planes[c];
            a + b * x as f32 + d * y as f32
        };
        let plane: Vec<f32> = (0..width * height)
            .map(|i| {
                let (x, y) = (i % width, i / width);
                value(usize::from(cfa[(y & 1) * 2 + (x & 1)]), x, y)
            })
            .collect();
        let out = directional(&plane, width, height, cfa);
        for y in 5..height - 5 {
            for x in 5..width - 5 {
                for c in 0..3 {
                    assert_that!(out[(y * width + x) * 3 + c], near(value(c, x, y), 1e-5));
                }
            }
        }
    }

    #[test]
    fn padding_reflects_about_the_edge_pixels() {
        // A 5x3 plane numbered row by row; six reflected pixels on every side, more than there are.
        let plane: Vec<f32> = (0..15).map(|v| v as f32).collect();
        let m = Directional::new(5, 3, PATTERNS[0], |y, xs: Range<usize>, row: &mut [f32]| {
            row.copy_from_slice(&plane[y * 5..][xs])
        });
        let row = |r: usize| {
            let mut out = vec![0.0; 17];
            m.padded(r, &(0..5), &mut out);
            out
        };
        let columns = [2, 3, 4, 3, 2, 1, 0, 1, 2, 3, 4, 3, 2, 1, 0, 1, 2];
        let rows = [2, 1, 0, 1, 2, 1, 0, 1, 2, 1, 0, 1, 2, 1, 0];
        for (r, from) in rows.into_iter().enumerate() {
            assert_that!(row(r), eq(&columns.map(|x| (from * 5 + x) as f32)));
        }
    }

    /// Every row made once, and none longer than it need be.
    #[gtest]
    fn rows_are_made_once() {
        let (width, height) = (21, 40);
        let made = std::cell::Cell::new(0);
        let m = Directional::new(width, height, PATTERNS[0], |_, _, row: &mut [f32]| {
            made.set(made.get() + 1);
            row.fill(0.5);
        });
        let mut lines = m.lines();
        all_rows(width, height, |y, row| m.row(y, 0..width, &mut lines, row));
        // The image's, and the five it reads above and below it.
        expect_that!(made.get(), eq(height + 10));
        expect_that!(lines.0[0].width, eq(width + 20));
    }

    proptest! {
        /// The method as its formulas have it, a pixel at a time.
        #[test]
        fn every_pixel_is_what_the_formulas_give(pattern in 0usize..4, seed in any::<u32>()) {
            const W: isize = 19;
            const H: isize = 13;
            let mut s = seed | 1;
            let plane: Vec<f32> = (0..W * H)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    0.3 + (s % 1001) as f32 / 4000.0
                })
                .collect();
            let cfa = PATTERNS[pattern];
            let colour = |y: isize, x: isize| cfa[((y & 1) * 2 + (x & 1)) as usize];
            let mirror = |i: isize, n: isize| if i.abs() < n { i.abs() } else { 2 * n - 2 - i };
            let v = |y: isize, x: isize| plane[(mirror(y, H) * W + mirror(x, W)) as usize];
            // Green less the other colour along (`dy`, `dx`).
            let apart = |y: isize, x: isize, (dy, dx): (isize, isize)| {
                let mean = |k: isize| (v(y - k * dy, x - k * dx) + v(y + k * dy, x + k * dx)) / 2.0;
                let other = mean(1) + (v(y, x) - mean(2)) / 2.0;
                if colour(y, x) == 1 { v(y, x) - other } else { other - v(y, x) }
            };
            let steep = |y: isize, x: isize, along: (isize, isize)| {
                let step = |y: isize, x: isize| {
                    apart(y + along.0, x + along.1, along) - apart(y - along.0, x - along.1, along)
                };
                let near = (0..9).map(|i| step(y + i / 3 - 1, x + i % 3 - 1).powi(2));
                near.sum::<f32>() + 1e-4
            };
            let difference = |y: isize, x: isize| {
                let [row, column] = [(0, 1), (1, 0)].map(|(dy, dx)| {
                    let beside = apart(y - dy, x - dx, (dy, dx)) + apart(y + dy, x + dx, (dy, dx));
                    let smooth = apart(y, x, (dy, dx)) / 2.0 + beside / 4.0;
                    (smooth, 1.0 / steep(y, x, (dy, dx)))
                });
                (row.0 * row.1 + column.0 * column.1) / (row.1 + column.1)
            };
            let out = directional(&plane, W as usize, H as usize, cfa);
            for (i, px) in out.as_chunks::<3>().0.iter().enumerate() {
                let (y, x) = (i as isize / W, i as isize % W);
                let mean = |at: &[(isize, isize)]| {
                    at.iter().map(|(dy, dx)| difference(y + dy, x + dx)).sum::<f32>()
                        / at.len() as f32
                };
                let mut want = [v(y, x); 3];
                if colour(y, x) == 1 {
                    want[usize::from(colour(y, x + 1))] -= mean(&[(0, -1), (0, 1)]);
                    want[usize::from(colour(y + 1, x))] -= mean(&[(-1, 0), (1, 0)]);
                } else {
                    want[1] += difference(y, x);
                    want[usize::from(colour(y + 1, x + 1))] =
                        want[1] - mean(&[(-1, -1), (-1, 1), (1, -1), (1, 1)]);
                }
                for c in 0..3 {
                    prop_assert!((px[c] - want[c].clamp(0.0, 1.0)).abs() < 1e-4);
                }
            }
        }
    }

    #[rstest]
    fn a_sharp_grey_edge_stays_grey(
        #[values(0, 1, 2, 3)] pattern: usize,
        #[values(false, true)] upright: bool,
    ) {
        // Dark to light between two columns or two rows, in which only one direction is smooth.
        let (width, height) = (24, 24);
        let grey = |i: usize| {
            let along = if upright { i % width } else { i / width };
            if along < 11 { 0.2 } else { 0.8 }
        };
        let plane: Vec<f32> = (0..width * height).map(grey).collect();
        let out = directional(&plane, width, height, PATTERNS[pattern]);
        for (i, px) in out.as_chunks::<3>().0.iter().enumerate() {
            assert_that!(*px, each(near(grey(i), 1e-3)));
        }
    }

    proptest! {
        #[test]
        fn output_stays_in_range(
            width in 1usize..30, height in 1usize..12, pattern in 0usize..4,
            seed in any::<u32>(), from in 0usize..30, count in 0usize..30,
        ) {
            let mut s = seed | 1;
            let plane: Vec<f32> = (0..width * height)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    (s % 1001) as f32 / 1000.0
                })
                .collect();
            let out = directional(&plane, width, height, PATTERNS[pattern]);
            prop_assert!(out.iter().all(|v| (0.0..=1.0).contains(v)));
            // Any columns alone are what they are among the rest.
            let from = from % width / 2 * 2;
            let to = from + 1 + count % (width - from);
            let m = Directional::new(width, height, PATTERNS[pattern], |y, xs: Range<usize>, row: &mut [f32]| {
                row.copy_from_slice(&plane[y * width..][xs])
            });
            let (mut lines, mut part) = (m.lines(), vec![0.0; (to - from) * 3]);
            for y in 0..height {
                m.row(y, from..to, &mut lines, &mut part);
                for (i, v) in part.iter().enumerate() {
                    let (c, x) = (i / (to - from), from + i % (to - from));
                    prop_assert_eq!(*v, out[(y * width + x) * 3 + c]);
                }
            }
        }
    }

    /// Colours too rare to be near every pixel leave no holes.
    #[test]
    fn rare_colours_leave_no_holes() {
        let mut colours = [0; 36];
        (colours[7], colours[8]) = (1, 2);
        let cfa = Cfa::new(6, 6, &colours).unwrap();
        let (w, h) = (41, 37);
        let out = by_difference(&vec![0.25; w * h], w, h, &cfa);
        assert!(
            out.iter().all(|&v| (v - 0.25).abs() < 1e-6 || v == 0.0),
            "{out:?}"
        );
        assert!(out.iter().any(|&v| v != 0.0));
    }

    /// Rows held are of the columns they were made for.
    #[gtest]
    fn rows_are_made_again_for_other_columns() {
        let mut lines = Lines(std::array::from_fn(|_| Window::new(3, 4)));
        for made in [true, false] {
            for window in &mut lines.0 {
                let mut again = false;
                window.need(5, |_| again = true);
                expect_that!(again, eq(made));
            }
        }
        lines.reset();
        let mut again = false;
        lines.0[2].need(5, |_| again = true);
        expect_that!(again, eq(true));
    }
}
