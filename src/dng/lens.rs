//! A camera's own lens data as DNG opcodes, for the programs that read a DNG and not the maker note.

use super::opcodes::{Late, Radial, Warp};
use crate::Raw;
use crate::raw::{between, filling};

/// How many places from the middle to the corner a table is fitted at.
const PLACES: usize = 128;

/// [`Raw::lens`] as opcodes, and how far those are from it at worst.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fitted {
    /// WarpRectilinear2, of DNG 1.6.
    pub warp: Warp,
    /// WarpRectilinear, for readers that do not know that one.
    pub older: Warp,
    pub late: Late,
    /// How many stops brighter all of the picture is besides.
    pub exposure: f32,
    /// In parts of half the picture's diagonal.
    pub bend: f64,
    /// In parts of the light.
    pub light: f64,
}

/// The factors by which the sum of the powers `of` a point's first number is nearest to its second, by
/// least squares, the third being how much it counts.
fn fitted<const N: usize>(
    of: [i32; N],
    points: impl Iterator<Item = (f64, f64, f64)>,
) -> Option<[f64; N]> {
    let mut rows = [[0.0; N]; N];
    let mut sums = [0.0; N];
    for (x, y, weight) in points {
        let powers = of.map(|p| x.powi(p));
        for i in 0..N {
            (0..N).for_each(|j| rows[i][j] += powers[i] * powers[j] * weight);
            sums[i] += powers[i] * y * weight;
        }
    }
    for k in 0..N {
        let most = (k..N).max_by(|&a, &b| rows[a][k].abs().total_cmp(&rows[b][k].abs()))?;
        rows.swap(k, most);
        sums.swap(k, most);
        if rows[k][k].abs() < 1e-14 {
            return None;
        }
        for i in (0..N).filter(|&i| i != k) {
            let by = rows[i][k] / rows[k][k];
            (0..N).for_each(|j| rows[i][j] -= by * rows[k][j]);
            sums[i] -= by * sums[k];
        }
    }
    Some(std::array::from_fn(|i| sums[i] / rows[i][i]))
}

fn sum(terms: &[f64], x: f64) -> f64 {
    terms.iter().rev().fold(0.0, |sum, k| sum * x + k)
}

/// The opcodes for `raw`, `None` where it has no such data, has opcodes of its own, or what it has
/// cannot be said by them.
pub(crate) fn opcodes(raw: &Raw) -> Option<Fitted> {
    let lens = raw.lens.as_ref().filter(|_| raw.warp.is_none())?;
    if !lens.is_usable() {
        return None;
    }
    // An editor evens out the light once, and so does whoever reads the DNG.
    let light = lens.vignetting.as_ref();
    let light = light.filter(|_| !raw.corrected.vignetting);
    if lens.distortion.is_none() && light.is_none() {
        return None;
    }
    let [x, y, w, h] = <[u32; 4]>::from(raw.crop).map(f64::from);
    let (.., aw, ah) = raw.active_area;
    let [aw, ah] = [aw, ah].map(f64::from);
    // The data goes by the picture's middle and corner, the opcodes by the active area's.
    let centre = [x + w / 2.0, y + h / 2.0];
    let half = w.hypot(h) / 2.0;
    let far = centre[0].max(aw - centre[0]);
    let far = far.hypot(centre[1].max(ah - centre[1]));
    let scale = |c: usize, r: f64| match &lens.distortion {
        Some(tables) => between(&tables[c], r * (tables[c].len() - 1) as f64),
        None => 1.0,
    };
    let zoom = match lens.distortion {
        Some(_) => filling([w / 2.0, h / 2.0], |c, p| {
            let by = scale(c, p[0].hypot(p[1]) / half);
            p.map(|v| v * by)
        }),
        None => 1.0,
    };
    // Of a place `r` from the middle, the corner of the active area at 1.
    let own = |r: f64| r * far / (zoom * half);
    let source = |c: usize, r: f64| scale(c, own(r)) / zoom;
    let corner = half / far;
    let places = || (0..=PLACES).map(|i| i as f64 / PLACES as f64 * corner);
    // Where the picture is drawn in, its corners come from past the data's end, which is all there is
    // to go by. The new opcode can be held to the same.
    let end = (zoom * half / far).min(1.0);
    let (mut planes, mut older) = (Vec::new(), Vec::new());
    let mut bend = 0.0f64;
    for c in 0..3 {
        // What counts is how far a place is off, which grows with the distance.
        let points = || places().map(|r| (r, source(c, r), r + 0.05));
        let known = points().filter(|p| p.0 <= end);
        let terms: [f64; 9] = fitted(std::array::from_fn(|i| i as i32), known)?;
        let off = places().map(|r| (sum(&terms, r.min(end)) - source(c, r)).abs() * r * far / half);
        bend = off.fold(bend, f64::max);
        let mut all = [0.0; 15];
        all[..9].copy_from_slice(&terms);
        planes.push(all);
        let held = points().map(|(r, to, weight)| (r, to, if r > end { 0.1 } else { weight }));
        let [k0, k1, k2, k3] = fitted([0, 2, 4, 6], held)?;
        older.push([k0, k1, k2, k3, 0.0, 0.0]);
    }
    let at = [centre[0] / aw, centre[1] / ah];
    let mut late = Late::default();
    let (mut worst, mut exposure) = (0.0f64, 0.0);
    if let Some(table) = light {
        // The gain comes after the warp: by where a pixel is, for the light of where it was. It is 1
        // in the middle, so what the camera's is there is said as exposure.
        let left = |r: f64| {
            let from = r * source(1, r) * far / half;
            between(table, from * (table.len() - 1) as f64)
        };
        let gain = |r: f64| left(0.0) / left(r);
        let points = places().map(|r| (r, gain(r) - 1.0, 1.0 / gain(r)));
        let terms: [f64; 5] = fitted([2, 4, 6, 8, 10], points)?;
        let given = |r: f64| 1.0 + r * r * sum(&terms, r * r);
        worst = places()
            .map(|r| (given(r) / gain(r) - 1.0).abs())
            .fold(0.0, f64::max);
        late = Late::vignette(terms, at);
        exposure = -left(0.0).log2() as f32;
    }
    let warp = |planes, radial| Warp {
        planes,
        centre: at,
        radial,
    };
    Some(Fitted {
        warp: warp(
            vec![[0.0; 6]; 3],
            Radial::Powers {
                terms: planes,
                ranges: vec![[0.0, end]; 3],
                reciprocal: false,
            },
        ),
        older: warp(older, Radial::Even),
        late,
        exposure,
        bend,
        light: worst,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LensProfile;
    use googletest::prelude::*;

    /// The opcodes land where the camera's own data does, and light the picture alike, whatever the
    /// colour and the place; what the samples have already is left alone.
    #[gtest]
    fn opcodes_say_what_the_lens_data_does() {
        let grey = crate::Rgb8 {
            width: 400,
            height: 300,
            pixels: vec![100; 400 * 300 * 3],
        };
        let mut raw = crate::rendered::linear(&grey, 1);
        raw.crop = (10, 6, 380, 288);
        expect_that!(opcodes(&raw), none());
        for sign in [-1.0f32, 1.0] {
            let bent = |by: f32| {
                let at = |i: usize| (i as f32 / 16.0).powi(2);
                (0..17)
                    .map(|i| 1.0 + sign * (by * at(i) - 0.02 * at(i) * at(i)))
                    .collect()
            };
            let light: Vec<f32> = (0..17)
                .map(|i| 0.9 - 0.4 * (i as f32 / 16.0).powi(2))
                .collect();
            raw.lens = Some(LensProfile {
                name: String::new(),
                distortion: Some([0.05f32, 0.049, 0.052].map(bent)),
                vignetting: Some(light),
            });
            let fitted = opcodes(&raw).unwrap();
            expect_that!(fitted.bend, lt(4e-4));
            expect_that!(fitted.light, lt(4e-3));
            raw.corrected.vignetting = true;
            expect_that!(opcodes(&raw).unwrap().late, eq(&Late::default()));
            raw.corrected.vignetting = false;
        }
        raw.warp = Some(opcodes(&raw).unwrap().older);
        expect_that!(opcodes(&raw), none());
    }
}
