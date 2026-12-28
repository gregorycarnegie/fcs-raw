//! Slower demosaics that keep more detail.
//!
//! Bayer: each pixel's green less red or blue is estimated along the row and along the column
//! by a linear minimum mean square error estimator, and the two are weighed by how sure each
//! is: Zhang and Wu, "Color demosaicking via directional linear minimum mean square-error
//! estimation", IEEE Transactions on Image Processing 14 (2005). Written from the paper.
//!
//! X-Trans: the picture is made along four directions, and each pixel takes those in which its
//! surroundings change least: Hirakawa and Parks, "Adaptive homogeneity-directed demosaicing
//! algorithm" (2005), with the four directions and repeated passes Frank Markesteijn brought to
//! this filter. The interpolation along a direction is this crate's own: every sample near
//! enough counts by how far along and beside the direction it is.

use crate::develop::demosaic::Cfa;

/// Light as it is told apart: its square root, a dark one's sign kept.
fn root(v: f32) -> f32 {
    v.abs().sqrt().copysign(v)
}

fn square(v: f32) -> f32 {
    v * v.abs()
}

/// `i` past `reach` steps back or on, turned back at the ends of `n`: the same colour is there.
fn turned(i: usize, by: isize, n: usize) -> usize {
    let period = (2 * (n as isize - 1)).max(1);
    let i = (i as isize + by).rem_euclid(period);
    i.min(period - i) as usize
}

/// The mosaic `plane`, `w` x `h` under the 2 x 2 filter `cfa`, in full colour, not clipped.
pub(crate) fn lmmse(plane: &[f32], w: usize, h: usize, cfa: [u8; 4]) -> Vec<[f32; 3]> {
    let colour = |y: usize, x: usize| usize::from(cfa[y % 2 * 2 + x % 2]);
    let v: Vec<f32> = plane.iter().map(|&v| root(v)).collect();
    // Green less the other colour, by the row and then by the column.
    let apart = |step: usize| {
        let mut out = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let at = |by: isize| match step {
                    1 => v[y * w + turned(x, by, w)],
                    _ => v[turned(y, by, h) * w + x],
                };
                let here = v[y * w + x];
                let other = (at(-1) + at(1)) / 2.0 + (2.0 * here - at(-2) - at(2)) / 4.0;
                out[y * w + x] = if colour(y, x) == 1 {
                    here - other
                } else {
                    other - here
                };
            }
        }
        out
    };
    /// A Gaussian of deviation 2, as the paper gives it.
    const LOW: [f32; 9] = [4.0, 9.0, 15.0, 23.0, 26.0, 23.0, 15.0, 9.0, 4.0];
    // The estimate and the variance of its error, along one direction.
    let estimate = |step: usize| {
        let raw = apart(step);
        let (n, lines) = if step == 1 { (w, h) } else { (h, w) };
        let index = |line: usize, i: usize| {
            if step == 1 {
                line * w + i
            } else {
                i * w + line
            }
        };
        let mut out = vec![[0.0f32; 2]; w * h];
        let mut own = vec![0.0f32; n + 8];
        let mut low = vec![0.0f32; n + 8];
        for line in 0..lines {
            for (i, o) in own.iter_mut().enumerate() {
                *o = raw[index(line, turned(i, -4, n))];
            }
            for i in 0..n {
                let sum: f32 = LOW.iter().zip(&own[i..i + 9]).map(|(k, v)| k * v).sum();
                low[i + 4] = sum / 128.0;
            }
            for i in 0..4.min(n) {
                low[3 - i] = low[4 + turned(0, -(i as isize) - 1, n)];
                low[n + 4 + i] = low[4 + turned(n - 1, i as isize + 1, n)];
            }
            for i in 0..n {
                let near = &low[i..i + 9];
                let mean = near.iter().sum::<f32>() / 9.0;
                let signal = near.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / 9.0;
                let noise = near.iter().zip(&own[i..i + 9]);
                let noise = noise.map(|(a, b)| (a - b) * (a - b)).sum::<f32>() / 9.0;
                let trust = signal / (signal + noise + 1e-9);
                let guess = mean + trust * (own[i + 4] - mean);
                out[index(line, i)] = [guess, signal * (1.0 - trust) + 1e-9];
            }
        }
        out
    };
    let (across, down) = (estimate(1), estimate(w.max(2)));
    let mut rgb = vec![[0.0f32; 3]; w * h];
    for (i, o) in rgb.iter_mut().enumerate() {
        let c = colour(i / w, i % w);
        o[c] = v[i];
        if c != 1 {
            let ([a, ea], [d, ed]) = (across[i], down[i]);
            o[1] = v[i] + (a * ed + d * ea) / (ea + ed);
        }
    }
    // Red and blue where the other of them is, from the corners; then at green, from beside.
    let fill = |rgb: &mut [[f32; 3]], greens: bool| {
        for y in 0..h {
            for x in 0..w {
                let c = colour(y, x);
                if (c == 1) != greens {
                    continue;
                }
                let near = if greens {
                    [(0, -1), (0, 1), (-1, 0), (1, 0)]
                } else {
                    [(-1, -1), (-1, 1), (1, -1), (1, 1)]
                };
                let green = rgb[y * w + x][1];
                for want in [0, 2] {
                    if want == c {
                        continue;
                    }
                    let sum: f32 = near
                        .iter()
                        .map(|&(dy, dx)| {
                            let p = rgb[turned(y, dy, h) * w + turned(x, dx, w)];
                            p[want] - p[1]
                        })
                        .sum();
                    rgb[y * w + x][want] = green + sum / 4.0;
                }
            }
        }
    };
    if w > 1 && h > 1 {
        fill(&mut rgb, false);
        fill(&mut rgb, true);
    }
    rgb.iter_mut().for_each(|p| *p = p.map(square));
    rgb
}

/// The directions looked along: down and across.
const WAYS: [(f32, f32); 4] = [
    (0.0, 1.0),
    (1.0, 0.0),
    (
        std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    ),
    (
        std::f32::consts::FRAC_1_SQRT_2,
        -std::f32::consts::FRAC_1_SQRT_2,
    ),
];

/// How far samples are looked for.
const REACH: isize = 3;

/// A sample to count: how far down and across, and by how much.
type Tap = (isize, isize, f32);

/// By direction, then place in the pattern, then colour: the samples near it to make it up from,
/// weights adding up to 1.
fn taps(cfa: &Cfa) -> Vec<Vec<[Vec<Tap>; 3]>> {
    let (pw, ph) = cfa.size();
    let of = |way: (f32, f32), phase: usize| {
        let (py, px) = (phase / pw + 6 * ph, phase % pw + 6 * pw);
        std::array::from_fn(|want| {
            let mut taps: Vec<Tap> = Vec::new();
            for dy in -REACH..=REACH {
                for dx in -REACH..=REACH {
                    let at = cfa.at(py.wrapping_add_signed(dy), px.wrapping_add_signed(dx));
                    if (dy, dx) == (0, 0) || usize::from(at) != want {
                        continue;
                    }
                    let (dyf, dxf) = (dy as f32, dx as f32);
                    let along = dyf * way.0 + dxf * way.1;
                    let beside = dyf * way.1 - dxf * way.0;
                    let far = along * along / 1.6 + beside * beside / 0.35;
                    taps.push((dy, dx, (-far).exp()));
                }
            }
            let total: f32 = taps.iter().map(|t| t.2).sum();
            taps.retain(|t| t.2 > total * 0.01);
            let total: f32 = taps.iter().map(|t| t.2).sum();
            taps.iter_mut().for_each(|t| t.2 /= total);
            taps
        })
    };
    let ways = WAYS.iter();
    ways.map(|&way| (0..pw * ph).map(|phase| of(way, phase)).collect())
        .collect()
}

/// The mosaic `plane`, `w` x `h` under any filter, in full colour, not clipped; `passes` is 1 or
/// more.
pub(crate) fn homogeneous(
    plane: &[f32],
    w: usize,
    h: usize,
    cfa: &Cfa,
    passes: usize,
) -> Vec<[f32; 3]> {
    let (pw, ph) = cfa.size();
    let v: Vec<f32> = plane.iter().map(|&v| root(v)).collect();
    let taps = taps(cfa);
    let index = |y: usize, x: usize, dy: isize, dx: isize| {
        // Held to the edge: the pattern is not the same backwards.
        let yy = y.saturating_add_signed(dy).min(h - 1);
        let xx = x.saturating_add_signed(dx).min(w - 1);
        yy * w + xx
    };
    let inside = |y: usize, x: usize, t: &Tap| {
        y.checked_add_signed(t.0).is_some_and(|y| y < h)
            && x.checked_add_signed(t.1).is_some_and(|x| x < w)
    };
    // The mean by `taps` of `of`, those outside the picture left out; `None` if all are.
    let mean = |y: usize, x: usize, taps: &[Tap], of: &dyn Fn(usize) -> f32| {
        let whole = y >= 3 && x >= 3 && y + 3 < h && x + 3 < w;
        let (mut sum, mut total) = (0.0, 0.0);
        for t in taps.iter().filter(|t| whole || inside(y, x, t)) {
            sum += t.2 * of(index(y, x, t.0, t.1));
            total += t.2;
        }
        (total > 0.0).then_some(sum / total)
    };
    let colours: Vec<u8> = (0..w * h).map(|i| cfa.at(i / w, i % w)).collect();
    let mut ways: Vec<Vec<[f32; 3]>> = Vec::new();
    for taps in &taps {
        let of = |i: usize| &taps[i / w % ph * pw + i % w % pw];
        let mut rgb: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let green = match colours[i] {
                    1 => v[i],
                    _ => mean(i / w, i % w, &of(i)[1], &|j| v[j]).unwrap_or(v[i]),
                };
                [v[i], green, v[i]]
            })
            .collect();
        for pass in 0..passes {
            if pass > 0 {
                // Green again, now that red and blue are known at the greens around: how far
                // apart they are changes less from pixel to pixel than green does.
                let greens: Vec<f32> = (0..w * h)
                    .map(|i| {
                        let c = usize::from(colours[i]);
                        if c == 1 {
                            return v[i];
                        }
                        let apart = |j: usize| rgb[j][1] - rgb[j][c];
                        let by = mean(i / w, i % w, &of(i)[1], &apart);
                        by.map_or(rgb[i][1], |by| v[i] + by)
                    })
                    .collect();
                rgb.iter_mut().zip(greens).for_each(|(p, g)| p[1] = g);
            }
            for c in [0, 2] {
                let made: Vec<f32> = (0..w * h)
                    .map(|i| {
                        if usize::from(colours[i]) == c {
                            return v[i];
                        }
                        let apart = |j: usize| v[j] - rgb[j][1];
                        let by = mean(i / w, i % w, &of(i)[c], &apart);
                        rgb[i][1] + by.unwrap_or(0.0)
                    })
                    .collect();
                rgb.iter_mut().zip(made).for_each(|(p, v)| p[c] = v);
            }
        }
        ways.push(rgb);
    }
    // How much each pixel's brightness and colours turn along each direction.
    let steps: Vec<Vec<f32>> = ways
        .iter()
        .zip(WAYS)
        .map(|(rgb, way)| {
            let (dy, dx) = (way.0.round() as isize, way.1.round() as isize);
            let seen = |i: usize| {
                let [r, g, b] = rgb[i];
                let y = 0.26 * r + 0.68 * g + 0.06 * b;
                [y, (b - y) * 0.56, (r - y) * 0.68]
            };
            (0..w * h)
                .map(|i| {
                    let (y, x) = (i / w, i % w);
                    let (a, b) = (seen(index(y, x, -dy, -dx)), seen(index(y, x, dy, dx)));
                    let here = seen(i);
                    (0..3).map(|k| (2.0 * here[k] - a[k] - b[k]).powi(2)).sum()
                })
                .collect()
        })
        .collect();
    // In how many of the nine pixels around each a direction is among the smoothest, then how
    // many of those there are around that.
    let like: Vec<[u8; 4]> = (0..w * h)
        .map(|i| {
            let least = steps.iter().map(|s| s[i]).fold(f32::INFINITY, f32::min);
            std::array::from_fn(|k| u8::from(steps[k][i] <= 8.0 * least + 1e-9))
        })
        .collect();
    let around = |of: &[[u8; 4]], reach: isize| -> Vec<[u8; 4]> {
        let sum = |i: usize, down: bool, of: &[[u8; 4]]| {
            let mut sum = [0u8; 4];
            for by in -reach..=reach {
                let j = index(
                    i / w,
                    i % w,
                    if down { by } else { 0 },
                    if down { 0 } else { by },
                );
                (0..4).for_each(|k| sum[k] += of[j][k]);
            }
            sum
        };
        let across: Vec<_> = (0..w * h).map(|i| sum(i, false, of)).collect();
        (0..w * h).map(|i| sum(i, true, &across)).collect()
    };
    let score = around(&like, 2);
    (0..w * h)
        .map(|i| {
            let most = score[i].iter().copied().max().unwrap_or(0);
            let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
            for (rgb, score) in ways.iter().zip(score[i]) {
                if u32::from(score) * 8 >= u32::from(most) * 7 {
                    (0..3).for_each(|c| sum[c] += rgb[i][c]);
                    n += 1.0;
                }
            }
            sum.map(|v| square(v / n))
        })
        .collect()
}
