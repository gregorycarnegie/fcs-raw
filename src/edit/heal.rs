//! Spots taken out, dust on the sensor most of all, with a part of the picture from elsewhere.
//! Places are fractions of the upright frame, as a mask's are, and each spot's pixels are looked up
//! on the sensor at their own places: a spot is the same at any size, under any crop and in tiles.

use super::curve::smooth;
use super::{
    Block, Control, DevelopParams, Editor, FrameParams, Plan, Progress, Sampler, Sensor, View,
};
use crate::{Error, Raw, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::borrow::Borrow;
use std::sync::Mutex;

/// A round spot shown as another part of the picture is. All of them take from the picture as it
/// was without any, and where two overlap the later one is seen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Spot {
    /// Its middle, as fractions of the upright frame.
    pub at: super::Place,
    /// The middle of the part to show there.
    pub from: super::Place,
    /// Its radius as a fraction of the upright frame's longer side: up to a half.
    pub radius: f32,
    /// How much of the radius it fades over: 0 to 1.
    pub feather: f32,
    /// Whether to fit the part's light and colour to what is around the spot, so that no edge
    /// shows; or else to copy it as it is.
    pub blend: bool,
}

impl Default for Spot {
    fn default() -> Self {
        Self {
            at: [0.5; 2],
            from: [0.5; 2],
            radius: 0.01,
            feather: 0.3,
            blend: true,
        }
    }
}

/// A path taken out as a [`Spot`] is: a wire, a hair, a scratch. All of it is shown as what lies beside
/// it, as far away and in the same direction everywhere.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Stroke {
    /// The places it goes through, as fractions of the upright frame: up to 4096.
    pub points: Vec<super::Place>,
    /// What to show at the first of them; the others take from as far away.
    pub from: super::Place,
    /// Half its width as a fraction of the upright frame's longer side: up to a half.
    pub radius: f32,
    /// How much of the radius it fades over: 0 to 1.
    pub feather: f32,
    /// As [`Spot::blend`].
    pub blend: bool,
}

impl Default for Stroke {
    fn default() -> Self {
        let Spot {
            from,
            radius,
            feather,
            blend,
            ..
        } = Spot::default();
        Self {
            points: Vec::new(),
            from,
            radius,
            feather,
            blend,
        }
    }
}

/// The most places to a [`Stroke`].
pub(super) const MAX_POINTS: usize = 4096;

/// Places around a spot where its light is compared, and how far out they are, in radii.
const AROUND: usize = 32;
const RING: f64 = 1.15;
/// How far along a stroke those are that count for a place in it, in radii.
const ALONG: f64 = 8.0;
/// What is added to light before its logarithm: noise around black says nothing of its ratio.
const FLOOR: f32 = 0.002;

/// Places as far as `out` from `middle`, all around.
fn circle(middle: [f64; 2], out: f64) -> impl Iterator<Item = [f64; 2]> {
    (0..AROUND).map(move |i| {
        let (sin, cos) = (i as f64 / AROUND as f64 * std::f64::consts::TAU).sin_cos();
        [middle[0] + cos * out, middle[1] + sin * out]
    })
}

/// What is taken out: all that is within `radius` of a line through `points`, in the upright frame's
/// pixels.
struct Path {
    points: Vec<[f64; 2]>,
    /// How far along each point is.
    along: Vec<f64>,
    radius: f64,
    /// The first corner of a grid over it, its cells' sides, how many there are each way, and the
    /// segments that reach each.
    corner: [f64; 2],
    side: f64,
    cells: [usize; 2],
    index: Vec<Vec<u32>>,
}

impl Path {
    fn new(points: Vec<[f64; 2]>, radius: f64) -> Self {
        let mut along = vec![0.0; points.len()];
        for i in 1..points.len() {
            let [a, b] = [points[i - 1], points[i]];
            along[i] = along[i - 1] + (b[0] - a[0]).hypot(b[1] - a[1]);
        }
        // As far as the ring is looked at.
        let reach = 2.0 * RING * radius;
        let ends = |k: usize| {
            let all = points.iter().map(|p| p[k]);
            let least = all.clone().fold(f64::INFINITY, f64::min) - reach;
            (least, all.fold(f64::NEG_INFINITY, f64::max) + reach)
        };
        let ends = [ends(0), ends(1)];
        let longer = (ends[0].1 - ends[0].0).max(ends[1].1 - ends[1].0);
        let side = (longer / 256.0).max(reach);
        let cells = ends.map(|(from, to)| ((to - from) / side) as usize + 1);
        let corner = ends.map(|(from, _)| from);
        let mut index = vec![Vec::new(); cells[0] * cells[1]];
        for i in 0..points.len().saturating_sub(1).max(1) {
            let (a, b) = (points[i], points[(i + 1).min(points.len() - 1)]);
            let span = |k: usize| {
                let cell = |v: f64| (((v - corner[k]) / side).max(0.0) as usize).min(cells[k] - 1);
                cell(a[k].min(b[k]) - reach)..=cell(a[k].max(b[k]) + reach)
            };
            for y in span(1) {
                for x in span(0) {
                    index[y * cells[0] + x].push(i as u32);
                }
            }
        }
        Self {
            points,
            along,
            radius,
            corner,
            side,
            cells,
            index,
        }
    }

    /// How far `p` is from the line, and how far along that is, if it is no further than the ring.
    fn nearest(&self, p: [f64; 2]) -> Option<(f64, f64)> {
        let mut cell = [0; 2];
        for k in 0..2 {
            let at = (p[k] - self.corner[k]) / self.side;
            if !(at >= 0.0 && at < self.cells[k] as f64) {
                return None;
            }
            cell[k] = at as usize;
        }
        let segments = &self.index[cell[1] * self.cells[0] + cell[0]];
        let each = segments.iter().map(|&i| {
            let i = i as usize;
            let a = self.points[i];
            let Some(b) = self.points.get(i + 1) else {
                return ((p[0] - a[0]).hypot(p[1] - a[1]), 0.0);
            };
            let way = [b[0] - a[0], b[1] - a[1]];
            let length = way[0] * way[0] + way[1] * way[1];
            let t = (p[0] - a[0]) * way[0] + (p[1] - a[1]) * way[1];
            let t = if length > 0.0 {
                (t / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let far = (p[0] - a[0] - way[0] * t).hypot(p[1] - a[1] - way[1] * t);
            (far, self.along[i] + t * length.sqrt())
        });
        each.min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Places around it as far out as the ring, evenly, and how far along each is.
    fn ring(&self) -> Vec<([f64; 2], f64)> {
        let out = RING * self.radius;
        if let [middle] = self.points[..] {
            return circle(middle, out).map(|p| (p, 0.0)).collect();
        }
        let step = out * std::f64::consts::TAU / AROUND as f64;
        let mut all: Vec<[f64; 2]> = Vec::new();
        for ends in self.points.windows(2) {
            let [a, b] = [ends[0], ends[1]];
            let way = [b[0] - a[0], b[1] - a[1]];
            let length = way[0].hypot(way[1]);
            let side = [-way[1], way[0]].map(|v| v / length.max(1e-9) * out);
            for i in 0..(length / step).ceil() as usize {
                let t = i as f64 * step / length;
                let on = [a[0] + way[0] * t, a[1] + way[1] * t];
                all.push([on[0] + side[0], on[1] + side[1]]);
                all.push([on[0] - side[0], on[1] - side[1]]);
            }
        }
        all.extend(self.points.iter().flat_map(|&p| circle(p, out)));
        // Those of one part that are within another are not at the edge; nor is one next to another.
        let mut taken = std::collections::HashSet::new();
        let kept = all.into_iter().filter_map(|p| {
            let (far, along) = self.nearest(p)?;
            let cell = p.map(|v| (v / (0.7 * step)).round() as i64);
            (far > 0.999 * out && taken.insert(cell)).then_some((p, along))
        });
        kept.collect()
    }
}

impl<R: Borrow<Raw>> Editor<R> {
    /// Puts `plan`'s spots into `block`, the rendered picture's pixels before any.
    pub(super) fn heal(&self, plan: &Plan, block: &mut Block, progress: &Progress) -> Result<()> {
        let frame = &plan.frame;
        let size = frame.upright;
        let longer = size[0].max(size[1]);
        let own = |at: &super::Place| [0, 1].map(|k| f64::from(at[k]) * size[k]);
        let spots = plan.params.spots.iter().map(|s| {
            let path = Path::new(vec![own(&s.at)], f64::from(s.radius) * longer);
            (path, s.from, s.feather, s.blend)
        });
        let strokes = plan.params.strokes.iter().filter(|s| !s.points.is_empty());
        let strokes = strokes.map(|s| {
            let path = Path::new(
                s.points.iter().map(own).collect(),
                f64::from(s.radius) * longer,
            );
            (path, s.from, s.feather, s.blend)
        });
        for (path, from, feather, blend) in spots.chain(strokes) {
            progress.check()?;
            let first = path.points[0];
            let radius = path.radius;
            // By whole pixels of the sensor's, which resamples it no more than the rest.
            let away = [0, 1].map(|k| (f64::from(from[k]) * size[k] - first[k]).round());
            let around = |out: f64| {
                let points = path.points.iter();
                points.flat_map(move |&p| circle(p, out * radius))
            };
            // Its box in the rendered picture. The ring's corners are a little inside the circle.
            let mut ends = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
            for p in around(1.01) {
                let at = frame.rendered(p);
                for k in 0..2 {
                    ends[k] = [ends[k][0].min(at[k]), ends[k][1].max(at[k])];
                }
            }
            let held = |[from, to]: [f64; 2], start: usize, n: usize| {
                let from = (from.floor() - 1.0).max(start as f64) as usize;
                from..((to.ceil() + 1.0).max(0.0) as usize).min(start + n)
            };
            let (xs, ys) = (
                held(ends[0], block.x, block.w),
                held(ends[1], block.y, block.h),
            );
            // A frame that turns the spot away gives numbers that are none, and an empty box.
            if xs.is_empty() || ys.is_empty() {
                continue;
            }
            // The sensor's pixels about a place, by where the ring around it comes from.
            let camera = |away: [f64; 2]| -> Result<Sampler> {
                let edge = around(RING + 0.3).map(|p| [p[0] + away[0], p[1] + away[1]]);
                let whole = Sensor::size(self.raw(), plan.bin);
                let from = self.camera(plan, plan.reached(edge, whole), progress, 0.0)?;
                Ok(Sampler::new(plan, whole, from))
            };
            let theirs = camera(away)?;
            let inside = |p: [f64; 2]| (0..2).all(|k| (0.0..=size[k]).contains(&p[k]));
            let shifted = |p: [f64; 2]| [p[0] + away[0], p[1] + away[1]];
            // Each place of the ring, how far along it is, and how much brighter ours is there.
            let mut fit = Vec::new();
            if blend {
                let ours = camera([0.0; 2])?;
                let ring = path.ring().into_par_iter();
                let ring = ring.filter(|(p, _)| inside(*p) && inside(shifted(*p)));
                let ring = ring.map(|(p, along)| {
                    let (a, b) = (
                        mean(plan, &ours, p, radius),
                        mean(plan, &theirs, shifted(p), radius),
                    );
                    let by = [0, 1, 2].map(|c| ((a[c] + FLOOR) / (b[c] + FLOOR)).ln());
                    (p, along, by)
                });
                fit = ring.collect();
                fit.sort_by(|a, b| a.1.total_cmp(&b.1));
            }
            let places = theirs.places;
            let within = |k: usize| (k as f64 + 0.5) / places as f64;
            let (x0, y0, width) = (block.x, block.y, block.w);
            let rows = block.data.par_chunks_mut(width).enumerate();
            let rows = rows.skip(ys.start - y0).take(ys.len());
            rows.for_each(|(row, data)| {
                let y = y0 + row;
                for x in xs.clone() {
                    let upright = |i: usize, j: usize| {
                        let p = frame.upright(x as f64 + within(i), y as f64 + within(j));
                        [p[0] * size[0], p[1] * size[1]]
                    };
                    let p = frame.upright(x as f64 + 0.5, y as f64 + 0.5);
                    let p = [0, 1].map(|k| p[k] * size[k]);
                    // Off the picture there is nothing to show.
                    let Some((far, along)) = path.nearest(p) else {
                        continue;
                    };
                    let out = far / radius;
                    if out.is_nan() || out >= 1.0 || !inside(shifted(p)) {
                        continue;
                    }
                    let mut sum = [0.0f32; 3];
                    for (i, j) in (0..places).flat_map(|j| (0..places).map(move |i| (i, j))) {
                        let v = theirs.at(plan, shifted(upright(i, j)));
                        (0..3).for_each(|c| sum[c] += v[c]);
                    }
                    let mut shown = sum.map(|v| v / (places * places) as f32);
                    // Poisson's integral over a disc: the smoothest change that is, all around, the one
                    // the ring asks for. Over a stroke the same weights come close to it, and of a long
                    // one only what is near by counts.
                    let reach = ALONG * radius;
                    let start = fit.partition_point(|(_, s, _)| *s < along - reach);
                    let near = fit[start..]
                        .iter()
                        .take_while(|(_, s, _)| *s <= along + reach);
                    let (mut by, mut all) = ([0.0f64; 3], 0.0);
                    for (q, s, change) in near {
                        let fades = 1.0 - ((s - along) / reach).powi(2);
                        let weight = fades / ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2));
                        all += weight;
                        (0..3).for_each(|c| by[c] += weight * f64::from(change[c]));
                    }
                    if all > 0.0 {
                        shown = [0, 1, 2].map(|c| {
                            (shown[c].max(0.0) + FLOOR) * (by[c] / all).exp() as f32 - FLOOR
                        });
                    }
                    let part = smooth((1.0 - out as f32) / feather.max(1e-6));
                    let own = &mut data[x - x0];
                    (0..3).for_each(|c| own[c] += (shown[c] - own[c]) * part);
                }
            });
        }
        Ok(())
    }

    /// Where to take from for a [`Spot`] at `points` or a [`Stroke`] through them, `radius` wide as
    /// theirs: the place for their `from`. It is near by, as light and as even as what is around them,
    /// and touches neither them nor what `params` already take out. `None` if there is no such place.
    pub fn find_source(
        &self,
        params: &DevelopParams,
        points: &[super::Place],
        radius: f32,
    ) -> Result<Option<super::Place>> {
        let raw = self.ready(params)?;
        let stroke = Stroke {
            points: points.to_vec(),
            radius,
            ..Stroke::default()
        };
        if points.is_empty() || !stroke.is_usable() {
            return Err(Error::Inconsistent(
                "a spot's places are out of range".into(),
            ));
        }
        // The whole upright frame, as small as leaves the spot some pixels.
        let (_, _, w, h) = raw.crop;
        let longer = f64::from(w.max(h));
        let fine = 10.0 / f64::from(radius);
        let mut whole = params.clone();
        whole.frame = FrameParams {
            orientation: params.frame.orientation,
            ..FrameParams::default()
        };
        let view = View::fit(fine.min(longer).max(64.0) as usize);
        let plan = self.plan(&whole, &view);
        let size = plan.frame.upright;
        let own = |at: &super::Place| [0, 1].map(|k| f64::from(at[k]) * size[k]);
        let path = |points: &[super::Place], radius: f32| {
            let radius = f64::from(radius) * longer;
            Path::new(points.iter().map(own).collect(), radius)
        };
        let ours = path(points, radius);
        let radius = ours.radius;
        let spots = params.spots.iter().map(|s| path(&[s.at], s.radius));
        let strokes = params.strokes.iter().filter(|s| !s.points.is_empty());
        let taken: Vec<Path> = spots
            .chain(strokes.map(|s| path(&s.points, s.radius)))
            .collect();
        let control = Control::default();
        let progress = Progress {
            control: &control,
            latest: &self.latest,
            done: Mutex::default(),
        };
        let edge = ours.points.iter().flat_map(|&p| circle(p, 8.0 * radius));
        let whole = Sensor::size(raw, plan.bin);
        let from = self.camera(&plan, plan.reached(edge, whole), &progress, 0.0)?;
        let sampler = Sampler::new(&plan, whole, from);
        let every = |all: Vec<[f64; 2]>| {
            let step = all.len().div_ceil(256).max(1);
            all.into_iter().step_by(step).collect::<Vec<_>>()
        };
        let ring = every(ours.ring().into_iter().map(|(p, _)| p).collect());
        // The middle, and two circles in it.
        let middle = every(ours.points.clone()).into_iter().flat_map(|p| {
            let inner = circle(p, 0.4 * radius).step_by(4);
            inner.chain(circle(p, 0.8 * radius).step_by(2)).chain([p])
        });
        let middle: Vec<[f64; 2]> = middle.collect();
        let light = |p: [f64; 2]| {
            let v = mean(&plan, &sampler, p, radius);
            v.map(|v| (v.max(0.0) + FLOOR).ln())
        };
        let spread = |all: &[[f32; 3]]| {
            let n = all.len().max(1) as f32;
            (0..3)
                .map(|c| {
                    let mean = all.iter().map(|v| v[c]).sum::<f32>() / n;
                    all.iter().map(|v| (v[c] - mean).powi(2)).sum::<f32>() / n
                })
                .sum::<f32>()
        };
        let at_ring: Vec<[f32; 3]> = ring.iter().map(|&p| light(p)).collect();
        let even = spread(&at_ring);
        let inside = |p: [f64; 2]| (0..2).all(|k| (0.0..=size[k]).contains(&p[k]));
        let near = [2.5, 3.2, 4.2, 5.5].into_iter().flat_map(|far| {
            circle([0.0; 2], far * radius)
                .step_by(2)
                .map(move |away| (far, away))
        });
        let mut best: Option<(f32, [f64; 2])> = None;
        for (far, away) in near {
            let shifted = |p: &[f64; 2]| [p[0] + away[0], p[1] + away[1]];
            let clear =
                |p: [f64; 2], path: &Path| path.nearest(p).is_none_or(|(far, _)| far > path.radius);
            let usable = |p: [f64; 2]| {
                inside(p) && clear(p, &ours) && taken.iter().all(|path| clear(p, path))
            };
            if !ring.iter().chain(&middle).all(|p| usable(shifted(p))) {
                continue;
            }
            let theirs = ring.iter().map(|p| light(shifted(p)));
            let off: Vec<[f32; 3]> = theirs
                .zip(&at_ring)
                .map(|(b, a)| [0, 1, 2].map(|c| a[c] - b[c]))
                .collect();
            let within: Vec<[f32; 3]> = middle.iter().map(|p| light(shifted(p))).collect();
            // How unlike the two rings are but for how light they are, and how much more goes on in what
            // is to be shown than around what it hides. Of two as good, the nearer.
            let wrong = spread(&off) + (spread(&within) - even).max(0.0) + 1e-6 * far as f32;
            if best.is_none_or(|(least, _)| wrong < least) {
                best = Some((wrong, away));
            }
        }
        Ok(best
            .map(|(_, away)| [0, 1].map(|k| (f64::from(points[0][k]) + away[k] / size[k]) as f32)))
    }
}

/// The light about `p`, a quarter of `radius` across.
fn mean(plan: &Plan, of: &Sampler, p: [f64; 2], radius: f64) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    for i in 0..25 {
        let by = [i % 5, i / 5].map(|v| (f64::from(v) - 2.0) * 0.06 * radius);
        let v = of.at(plan, [p[0] + by[0], p[1] + by[1]]);
        (0..3).for_each(|c| sum[c] += v[c].max(0.0) / 25.0);
    }
    sum
}

impl Stroke {
    pub(super) fn is_usable(&self) -> bool {
        let place = |p: &super::Place| p.iter().all(|v| (0.0..=1.0).contains(v));
        self.points.len() <= MAX_POINTS
            && self.points.iter().chain([&self.from]).all(place)
            && (1e-5..=0.5).contains(&self.radius)
            && (0.0..=1.0).contains(&self.feather)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    /// How far a place is from a line of two legs, and how far along it that is, by hand.
    #[googletest::test]
    fn places_beside_a_stroke_know_how_far_along_they_are() {
        let path = Path::new(vec![[100.0, 100.0], [160.0, 100.0], [160.0, 180.0]], 10.0);
        for (place, far, along) in [
            ([130.0, 94.0], 6.0, 30.0),
            ([90.0, 100.0], 10.0, 0.0),
            ([165.0, 140.0], 5.0, 100.0),
            ([160.0, 190.0], 10.0, 140.0),
        ] {
            let found = path.nearest(place);
            expect_that!(
                found,
                some((near(far, 1e-9), near(along, 1e-9))),
                "{place:?}"
            );
        }
        expect_that!(path.nearest([400.0, 400.0]), none());
    }
}
