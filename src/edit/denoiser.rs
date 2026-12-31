//! A program's own noise reduction, such as a neural network, in place of or before the editor's.

use super::sensor::{Block, Sensor};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Noise reduction that a program brings, given to an editor by
/// [`Editor::set_denoiser`](super::Editor::set_denoiser) and used by the edits that name it in
/// [`DetailParams::denoiser`](super::DetailParams::denoiser).
///
/// It is given the photo in squares of one size, always the same ones, so a part of a picture comes out as
/// the whole would whatever it does. What it makes is kept with what else the editor keeps
/// ([`Editor::set_cache_limit`](super::Editor::set_cache_limit)), and no other setting but
/// [`SensorParams`](super::SensorParams) and the size of a preview has it run again.
pub trait Denoiser: std::fmt::Debug + Send + Sync {
    /// What edits call it.
    fn name(&self) -> &str;

    /// Tells it from every other that makes something else of the same pixels: a hash of the model
    /// and of its settings, say. It is saved with edits.
    fn fingerprint(&self) -> String;

    /// Pixels to a side of what is used of each square, 1 to 4096.
    fn size(&self) -> usize {
        256
    }

    /// Pixels around those that it is given to see, up to 1024: a square's side is
    /// `size() + 2 * reach()`.
    fn reach(&self) -> usize {
        32
    }

    /// Takes the noise out of `tile`. A render calls this for one square after another, and renders
    /// on other threads may at the same time. An error ends the render with it.
    fn denoise(&self, tile: &mut NoisyTile) -> Result<()>;
}

/// A square of a photo for a [`Denoiser`]: camera colour after the demosaic and white balance, before
/// highlights, the lens and all else.
#[derive(Debug)]
#[non_exhaustive]
pub struct NoisyTile<'a> {
    /// The pixels, row after row, to be changed: light, not encoded, 1 where the first channel
    /// clips. They can be less than 0 and more than 1. Past the photo's edges it is mirrored.
    pub pixels: &'a mut [[f32; 3]],
    /// Pixels to a side.
    pub side: usize,
    /// The sensor's pixels each way that were made one, for a preview; 1 at full size.
    pub bin: usize,
    /// The noise to expect in each channel: the variance at a level `x` is `[0] * x + [1]`. It is
    /// of single pixels, and the demosaic has spread it.
    pub noise: [[f32; 2]; 3],
}

/// The [`Denoiser`] an edit is made with, which must then be given to the [`Editor`](super::Editor): it is
/// not saved with the edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct DenoiserParams {
    /// [`Denoiser::name`].
    pub name: String,
    /// How much of it: 0 to 1.
    pub amount: f32,
}

impl Default for DenoiserParams {
    fn default() -> Self {
        Self {
            name: String::new(),
            amount: 1.0,
        }
    }
}

/// Refuses squares no picture can be made of.
pub(super) fn check(denoiser: &dyn Denoiser) -> Result<()> {
    let (size, reach) = (denoiser.size(), denoiser.reach());
    if (1..=4096).contains(&size) && reach <= 1024 {
        return Ok(());
    }
    Err(Error::Inconsistent(format!(
        "denoiser {:?} asks for squares of {size} pixels with {reach} around",
        denoiser.name()
    )))
}

/// The pixels `at` and `reach` around them, those outside of `0..most` mirrored.
fn mirrored(at: &Range<usize>, reach: usize, most: usize) -> Vec<usize> {
    let around = -(reach as isize)..(at.len() + reach) as isize;
    let within = |i: isize| {
        let i = (at.start as isize + i).rem_euclid(2 * most as isize) as usize;
        i.min(2 * most - 1 - i)
    };
    around.map(within).collect()
}

/// The square at `column` and `row` of a photo `w` by `h`, denoised: the part inside the photo.
pub(super) fn square(
    denoiser: &dyn Denoiser,
    sensor: &Sensor,
    (bin, noise): (usize, [[f32; 2]; 3]),
    (w, h): (usize, usize),
    (column, row): (usize, usize),
) -> Result<Block> {
    let (size, reach) = (denoiser.size(), denoiser.reach());
    let side = size + 2 * reach;
    let of = |i: usize| i * size..(i + 1) * size;
    let across = mirrored(&of(column), reach, w);
    let down = mirrored(&of(row), reach, h);
    let span = |at: &[usize]| {
        let least = at.iter().copied().min().unwrap_or(0);
        least..at.iter().copied().max().map_or(least, |most| most + 1)
    };
    let from = sensor.rgb(bin, span(&across), span(&down));
    let mut pixels = Vec::with_capacity(side * side);
    for y in &down {
        let line = &from.data[(y - from.y) * from.w..][..from.w];
        pixels.extend(across.iter().map(|x| line[x - from.x]));
    }
    denoiser.denoise(&mut NoisyTile {
        pixels: &mut pixels,
        side,
        bin,
        noise,
    })?;
    let (xs, ys) = (of(column), of(row));
    let mut block = Block::new(xs.start..xs.end.min(w), ys.start..ys.end.min(h));
    let wide = block.w;
    let lines = pixels.chunks_exact(side).skip(reach);
    for (out, line) in block.data.chunks_exact_mut(wide).zip(lines) {
        out.copy_from_slice(&line[reach..][..wide]);
    }
    if !block.data.as_flattened().iter().all(|v| v.is_finite()) {
        return Err(Error::Inconsistent(format!(
            "denoiser {:?} gave what is not a number",
            denoiser.name()
        )));
    }
    Ok(block)
}
