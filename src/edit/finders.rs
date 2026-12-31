//! Settings worked out for the caller: the turn and perspective that make lines level or upright,
//! and what takes the lens's colour fringes away.

use super::params::{DevelopParams, FrameParams, OpticsParams};
use super::{Block, Control, Editor, Frame, Place, Progress, View};
use crate::{Error, Raw, Result};
use rayon::prelude::*;
use std::borrow::Borrow;
use std::sync::Mutex;

/// The side of the squares edges are looked at in, and about how many of them.
const SQUARE: usize = 96;
const SQUARES: f64 = 400.0;
/// The fewest squares with an edge to go by.
const LEAST: usize = 12;

/// The numbers that solve `rows`: three equations, each with its right side last.
fn solved(mut rows: [[f64; 4]; 3]) -> Option<[f64; 3]> {
    for i in 0..3 {
        let best = (i..3).max_by(|&a, &b| rows[a][i].abs().total_cmp(&rows[b][i].abs()))?;
        rows.swap(i, best);
        let own = rows[i];
        if own[i].abs() < 1e-30 {
            return None;
        }
        for (j, row) in rows.iter_mut().enumerate() {
            if j != i {
                let by = row[i] / own[i];
                (0..4).for_each(|k| row[k] -= by * own[k]);
            }
        }
    }
    Some([0, 1, 2].map(|i| rows[i][3] / rows[i][i]))
}

/// How far red and blue are moved outwards from green in `square`, in pixels, where it shows: its
/// pixels in rows of `width`, and the way out from the picture's centre.
fn moved(square: &[[f32; 3]], width: usize, out: [f64; 2]) -> [Option<f64>; 2] {
    let height = square.len() / width;
    // Where the sensor clipped, each channel has edges of its own.
    if square.iter().flatten().any(|&v| v > 0.9) {
        return [None; 2];
    }
    // Each pixel with its eight neighbours, for less noise; the outermost have none and stay 0.
    let mut means = vec![[0.0f64; 3]; square.len()];
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            let mean = &mut means[y * width + x];
            for p in (y - 1..y + 2).flat_map(|y| &square[y * width + x - 1..y * width + x + 2]) {
                (0..3).for_each(|c| mean[c] += f64::from(p[c]) / 9.0);
            }
        }
    }
    let mean = |x: usize, y: usize| means[y * width + x];
    // A channel as so much of green's, moved so far: by least squares.
    let mut sums = [[[0.0; 4]; 3]; 2];
    let (mut all, mut count) = ([[0.0; 2]; 2], 0.0);
    for y in 2..height - 2 {
        for x in 2..width - 2 {
            let own = mean(x, y);
            let across = (mean(x + 1, y)[1] - mean(x - 1, y)[1]) / 2.0;
            let down = (mean(x, y + 1)[1] - mean(x, y - 1)[1]) / 2.0;
            let by = [1.0, own[1], across * out[0] + down * out[1]];
            count += 1.0;
            for (side, c) in [0, 2].into_iter().enumerate() {
                for (row, a) in sums[side].iter_mut().zip(by) {
                    (0..3).for_each(|k| row[k] += a * by[k]);
                    row[3] += a * own[c];
                }
                all[side][0] += own[c];
                all[side][1] += own[c] * own[c];
            }
        }
    }
    [0, 1].map(|side| {
        let sums = sums[side];
        let slope = (sums[2][2] / count).sqrt() / (sums[0][1] / count).max(1e-6);
        let [plain, much, steep] = solved(sums)?;
        let [sum, squares] = all[side];
        let varies = squares - sum * sum / count;
        let told = plain * sums[0][3] + much * sums[1][3] + steep * sums[2][3];
        // An edge to see it by, and one that is green's as well.
        let good = slope > 0.01 && much > 0.0 && squares - told < 0.05 * varies;
        good.then_some(-steep / much)
    })
}

impl<R: Borrow<Raw>> Editor<R> {
    /// The frame of `params` with the turn and the perspective that make `lines` level or upright,
    /// whichever each is nearer to: walls, horizons, door frames. A line is its two ends, in
    /// fractions of the upright frame, as a [`Spot`](super::Spot)'s place is; see
    /// [`Editor::to_upright`].
    ///
    /// One line turns the picture. Two that should be parallel lean it too, and it takes two of
    /// each kind to do both. The crop is left as it is.
    pub fn find_upright(
        &self,
        params: &DevelopParams,
        lines: &[[Place; 2]],
    ) -> Result<FrameParams> {
        params.check()?;
        self.raw().check()?;
        let size = Frame::new(self.raw(), &params.frame, None).upright;
        let ends = |line: &[Place; 2]| line.map(|p| [0, 1].map(|k| f64::from(p[k]) * size[k]));
        let lines: Vec<[[f64; 2]; 2]> = lines.iter().map(ends).collect();
        let long = |[a, b]: &[[f64; 2]; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
        let on = |p: &[f64; 2]| (0..2).all(|k| (-size[k]..=2.0 * size[k]).contains(&p[k]));
        if !lines.iter().all(|l| l.iter().all(on) && long(l) >= 1.0) {
            return Err(Error::Inconsistent(
                "a line has no length or is far off the picture".into(),
            ));
        }
        // An eighth of a turn, and leans of 1, are the most.
        const MOST: [f64; 3] = [std::f64::consts::FRAC_PI_4, 1.0, 1.0];
        let framed = |[angle, vertical, horizontal]: [f64; 3]| FrameParams {
            angle: angle.to_degrees() as f32,
            vertical: vertical as f32,
            horizontal: horizontal as f32,
            ..params.frame
        };
        // The sine of what each line is off by.
        let off = |by: [f64; 3]| -> Vec<f64> {
            let frame = Frame::new(self.raw(), &framed(by), None);
            let each = lines.iter().map(|line| {
                let upright = (line[1][1] - line[0][1]).abs() > (line[1][0] - line[0][0]).abs();
                let [a, b] = line.map(|p| frame.rendered(p));
                let [x, y] = [b[0] - a[0], b[1] - a[1]];
                let away = if upright {
                    x * y.signum()
                } else {
                    y * x.signum()
                };
                away / x.hypot(y).max(1e-9)
            });
            each.collect()
        };
        let free = if lines.len() > 1 { 3 } else { lines.len() };
        let mut by = [0.0; 3];
        for _ in 0..40 {
            let now = off(by);
            // A little of the settings' own size keeps them small where the lines leave it open.
            let mut sums = [[0.0; 4]; 3];
            for (i, row) in sums.iter_mut().enumerate() {
                row[i] = 1e-6;
                row[3] = -1e-6 * by[i];
            }
            let steps: [Vec<f64>; 3] = std::array::from_fn(|i| {
                let mut to = by;
                to[i] += 1e-3;
                let there = off(to);
                there
                    .iter()
                    .zip(&now)
                    .map(|(a, b)| (a - b) / 1e-3)
                    .collect()
            });
            for (i, row) in sums.iter_mut().enumerate().take(free) {
                for (n, off) in now.iter().enumerate() {
                    (0..free).for_each(|k| row[k] += steps[i][n] * steps[k][n]);
                    row[3] -= steps[i][n] * off;
                }
            }
            let Some(step) = solved(sums) else {
                break;
            };
            for i in 0..3 {
                by[i] = (by[i] + step[i]).clamp(-MOST[i], MOST[i]);
            }
            if step.iter().all(|s| s.abs() < 1e-7) {
                break;
            }
        }
        Ok(framed(by))
    }

    /// The [`OpticsParams::red_blue_scale`] that takes away the colour fringes the lens has left,
    /// worked out from the picture's edges, after what the file or a profile corrects by the rest
    /// of `params`. `None` where the picture has too few edges away from its middle to go by.
    ///
    /// It makes a part of the picture at full size a few times over, so it takes about as long as
    /// a render of it.
    pub fn find_red_blue_scale(
        &self,
        params: &DevelopParams,
        control: &Control,
    ) -> Result<Option<[f32; 2]>> {
        self.ready(params)?;
        // The upright frame, before anything else is done to it.
        let mut plain = DevelopParams {
            optics: OpticsParams {
                red_blue_scale: [0.0; 2],
                ..params.optics.clone()
            },
            frame: FrameParams {
                orientation: params.frame.orientation,
                ..FrameParams::default()
            },
            measured_colors: params.measured_colors,
            ..DevelopParams::default()
        };
        plain.sensor = params.sensor.clone();
        let progress = Progress {
            control,
            latest: &self.latest,
            done: Mutex::new(0.0),
        };
        let _turn = self.turn(control);
        let mut scale = [0.0f64; 2];
        const ROUNDS: usize = 3;
        for _ in 0..ROUNDS {
            plain.optics.red_blue_scale = scale.map(|v| v as f32);
            let plan = self.plan(&plain, &View::full());
            let [w, h] = plan.frame.upright;
            let half = w.hypot(h) / 2.0;
            // Fringes grow with the distance from the middle: squares near it say little.
            let every = (w * h / SQUARES).sqrt().max(SQUARE as f64);
            let along = |n: f64| {
                let count = ((n - SQUARE as f64) / every).floor().max(0.0);
                let first = (n - SQUARE as f64 - count * every) / 2.0;
                (0..=count as usize).map(move |i| (first + i as f64 * every).max(0.0) as usize)
            };
            let squares: Vec<([usize; 2], [f64; 2], f64)> = along(h)
                .flat_map(|y| along(w).map(move |x| [x, y]))
                .filter_map(|at| {
                    let middle = SQUARE as f64 / 2.0;
                    let away = [
                        at[0] as f64 + middle - w / 2.0,
                        at[1] as f64 + middle - h / 2.0,
                    ];
                    let r = away[0].hypot(away[1]);
                    (r > 0.4 * half).then(|| (at, away.map(|v| v / r), r))
                })
                .collect();
            let mut found: [Vec<(f64, f64)>; 2] = Default::default();
            let share = 1.0 / (ROUNDS * squares.len().max(1)) as f32;
            let mut made = Vec::with_capacity(squares.len());
            for ([x, y], out, r) in squares {
                progress.check()?;
                let (xs, ys) = (
                    x..(x + SQUARE).min(w as usize),
                    y..(y + SQUARE).min(h as usize),
                );
                if xs.len() >= 8 && ys.len() >= 8 {
                    made.push((self.placed(&plan, xs, ys, &progress, share)?, out, r));
                }
            }
            let look = |(block, out, r): &(Block, [f64; 2], f64)| {
                moved(&block.data, block.w, *out).map(|by| by.map(|by| (by / r * 1000.0, *r)))
            };
            for each in made.par_iter().map(look).collect::<Vec<_>>() {
                for (found, by) in found.iter_mut().zip(each) {
                    found.extend(by);
                }
            }
            if found.iter().any(|f| f.len() < LEAST) {
                return Ok(None);
            }
            for (scale, found) in scale.iter_mut().zip(&mut found) {
                found.sort_by(|a, b| a.0.total_cmp(&b.0));
                // The middle one, those farther out counting for more.
                let half = found.iter().map(|f| f.1).sum::<f64>() / 2.0;
                let mut sum = 0.0;
                let middle = found.iter().find(|f| {
                    sum += f.1;
                    sum >= half
                });
                *scale += middle.map_or(0.0, |f| f.0);
            }
        }
        // What no lens does is not a fringe.
        let sane = scale.iter().all(|v| v.abs() <= 10.0);
        Ok(sane.then(|| scale.map(|v| v as f32)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Spot;
    use super::super::tests::{noise, plain_sensor, quiet};
    use super::*;
    use crate::Cfa;
    use googletest::prelude::*;

    /// Lines drawn along what a turned and leaned frame shows as level and upright give that frame.
    #[gtest]
    fn lines_give_the_frame_that_straightens_them() {
        let raw = plain_sensor(None, 300, 200, |_, _| [0.5; 3]);
        let editor = Editor::new(&raw);
        let framed = |angle, vertical, horizontal| {
            let frame = FrameParams {
                angle,
                vertical,
                horizontal,
                ..FrameParams::default()
            };
            DevelopParams {
                frame,
                ..DevelopParams::default()
            }
        };
        let upright = [[[0.1, 0.1], [0.1, 0.9]], [[0.8, 0.95], [0.8, 0.2]]];
        let level = [[[0.1, 0.2], [0.9, 0.2]], [[0.9, 0.9], [0.2, 0.9]]];
        let from = DevelopParams::default();
        let found = |params: &DevelopParams, lines: &[[Place; 2]]| {
            let drawn = lines
                .iter()
                .map(|l| l.map(|p| editor.to_upright(params, p).unwrap()));
            editor
                .find_upright(&from, &drawn.collect::<Vec<_>>())
                .unwrap()
        };
        for (angle, vertical, horizontal) in [
            (0.0, 0.0, 0.0),
            (3.0, 0.4, -0.3),
            (-12.0, -0.6, 0.5),
            (20.0, 0.0, 0.9),
        ] {
            let params = framed(angle, vertical, horizontal);
            let near_to = |f: FrameParams, off: f32| {
                expect_that!(f.angle, near(angle, off * 20.0));
                expect_that!(f.vertical, near(vertical, off));
                expect_that!(f.horizontal, near(horizontal, off));
            };
            near_to(found(&params, &[upright, level].concat()), 2e-3);
            // A pair of one kind makes its own lines straight, whatever else it leaves.
            for pair in [upright, level] {
                let mut params_found = from.clone();
                params_found.frame = found(&params, &pair);
                let frame = |p: &DevelopParams| Frame::new(&raw, &p.frame, None);
                for line in pair {
                    let [a, b] = line.map(|p| {
                        let [u, v] = editor.to_upright(&params, p).unwrap().map(f64::from);
                        frame(&params_found).rendered([u * 300.0, v * 200.0])
                    });
                    let away = [(a[0] - b[0]).abs(), (a[1] - b[1]).abs()];
                    expect_that!(away[0].min(away[1]), lt(0.05), "{angle} {line:?}");
                }
            }
        }
        // One line turns alone, and none changes nothing.
        let one = found(&framed(5.0, 0.0, 0.0), &level[..1]);
        expect_that!(one.angle, near(5.0, 1e-3));
        expect_that!((one.vertical, one.horizontal), eq((0.0, 0.0)));
        let mut own = framed(7.0, 0.1, 0.2);
        own.frame.crop = Some([0.1, 0.1, 0.5, 0.5]);
        let none = editor.find_upright(&own, &[]).unwrap();
        expect_that!(none.crop, eq(own.frame.crop));
        for wrong in [
            [[0.5, 0.5]; 2],
            [[0.5, 0.5], [f32::NAN, 0.5]],
            [[0.5, 0.5], [9.0, 0.5]],
        ] {
            expect_that!(editor.find_upright(&from, &[wrong]), err(anything()));
        }
    }

    /// A soft spot, red's moved outwards and blue's inwards, tells by how much, whichever way out is.
    #[googletest::test]
    fn what_red_and_blue_are_moved_by_is_told() {
        for out in [[1.0, 0.0], [0.0, 1.0], [0.6, 0.8], [-0.8, 0.6]] {
            let spot = |x: f64, y: f64| 0.1 + 0.6 * (-(x * x + y * y) / 60.0).exp();
            let square: Vec<[f32; 3]> = (0..32 * 24)
                .map(|i| {
                    let (x, y) = ((i % 32) as f64 - 14.0, (i / 32) as f64 - 13.0);
                    let at = |by: f64| spot(x - by * out[0], y - by * out[1]);
                    [0.7 * at(0.3), at(0.0), 1.2 * at(-0.2)].map(|v| v as f32)
                })
                .collect();
            let [red, blue] = super::moved(&square, 32, out);
            expect_that!(red, some(near(0.3, 0.02)), "{out:?}");
            expect_that!(blue, some(near(-0.2, 0.02)), "{out:?}");
        }
    }

    /// Red's and blue's images larger and smaller than green's by so much are found to be.
    #[gtest]
    fn a_lenss_fringes_are_found_from_its_edges() {
        let (w, h) = (900usize, 600usize);
        let bayer = Some(Cfa::bayer([0, 1, 1, 2]));
        let of = |sides: [f32; 2], edges: f32| {
            // Soft-edged tiles of several greys and colours, turned a little.
            let light = move |x: f32, y: f32, c: usize| {
                let by = match c {
                    0 => 1.0 + sides[0] / 1000.0,
                    2 => 1.0 + sides[1] / 1000.0,
                    _ => 1.0,
                };
                let (mx, my) = (w as f32 / 2.0, h as f32 / 2.0);
                let (x, y) = ((x - mx) / by, (y - my) / by);
                let (u, v) = ((0.9 * x + 0.3 * y) / 23.0, (0.9 * y - 0.3 * x) / 31.0);
                let wave = |v: f32| ((v.sin() * 4.0).clamp(-1.5, 1.5)).sin();
                let grey = 0.3 + edges * 0.2 * wave(u) * wave(v);
                grey * [0.7, 1.0, 0.6][c]
            };
            let mut raw = plain_sensor(bayer, w, h, |x, y| [0, 1, 2].map(|c| light(x, y, c)));
            for (i, v) in raw.data.iter_mut().enumerate() {
                *v = (f32::from(*v) + 12.0 * noise(i)).max(0.0) as u16;
            }
            raw
        };
        let params = DevelopParams::default();
        for sides in [[0.6, -0.4], [-2.0, 1.5], [0.0, 0.0]] {
            let raw = of(sides, 1.0);
            let editor = Editor::new(&raw);
            let found = editor
                .find_red_blue_scale(&params, &quiet())
                .unwrap()
                .unwrap();
            for side in 0..2 {
                expect_that!(found[side], near(sides[side], 0.06), "{sides:?} {found:?}");
            }
            // What the settings do besides has no part in it.
            let mut other = params.clone();
            other.exposure = 1.0;
            other.frame.angle = 5.0;
            other.optics.red_blue_scale = [3.0, 3.0];
            other.spots = vec![Spot::default()];
            let again = editor.find_red_blue_scale(&other, &quiet()).unwrap();
            expect_that!(again, some(eq(found)));
        }
        let flat = of([1.0, 1.0], 0.0);
        let found = Editor::new(&flat)
            .find_red_blue_scale(&params, &quiet())
            .unwrap();
        expect_that!(found, none());
    }
}
