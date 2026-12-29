//! What a program shows beside a picture: histogram, parade, and which pixels are clipped, by the
//! display or already by the sensor; and a picture as a printer would make it.

use super::{Control, DevelopParams, Editor, View};
use crate::develop::color;
use crate::{ColorSpace, Raw, Result, Rgb8};
use rayon::prelude::*;
use std::borrow::Borrow;

/// How a picture's 8-bit samples are spread, as the view's space encodes them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Scopes {
    /// Pixels at each level of red, green and blue.
    pub histogram: [[u32; 256]; 3],
    /// Pixels at each level of brightness: the three added up as they are encoded, by their
    /// share of the space's light.
    pub luminance: [u32; 256],
    /// Columns of the parade: [`Scopes::COLUMNS`], or a narrower picture's width.
    pub columns: usize,
    /// Per channel, column and level, in that order, the pixels there.
    pub parade: Vec<u32>,
    /// Per pixel, which channels are at the display's most (1 red, 2 green, 4 blue) and at its
    /// least (8, 16 and 32).
    pub display_clipped: Vec<u8>,
    /// Per pixel, which channels the sensor clipped (1 red, 2 green, 4 blue), whatever was made of
    /// them since: lowering the exposure brings none back. None for a floating-point file.
    pub sensor_clipped: Vec<u8>,
}

impl Scopes {
    /// The most columns of a parade.
    pub const COLUMNS: usize = 256;

    pub(super) fn of(picture: &Rgb8, space: ColorSpace, sensor_clipped: Vec<u8>) -> Self {
        let columns = picture.width.clamp(1, Self::COLUMNS);
        let to_srgb = color::inverse(&space.srgb_to()).unwrap_or(color::IDENTITY);
        let share: [f32; 3] = std::array::from_fn(|c| {
            let of = |k: usize| color::XYZ_FROM_SRGB[1][k] * to_srgb[k][c];
            (0..3).map(of).sum()
        });
        let none = || (vec![0u32; 3 * columns * 256], [0u32; 256]);
        let row = picture.width.max(1) * 3;
        let rows = picture.pixels.par_chunks(row * 32);
        let counted = rows.fold(none, |(mut parade, mut luminance), rows| {
            for (i, p) in rows.as_chunks::<3>().0.iter().enumerate() {
                let column = i % picture.width * columns / picture.width;
                for (c, &v) in p.iter().enumerate() {
                    parade[(c * columns + column) * 256 + usize::from(v)] += 1;
                }
                let light: f32 = (0..3).map(|c| share[c] * f32::from(p[c])).sum();
                // Held to a level: ACES's blue counts for less than none, so its yellow is over white.
                luminance[usize::from((light + 0.5) as u8)] += 1;
            }
            (parade, luminance)
        });
        let (parade, luminance) = counted.reduce(none, |mut a, b| {
            a.0.iter_mut().zip(b.0).for_each(|(a, b)| *a += b);
            a.1.iter_mut().zip(b.1).for_each(|(a, b)| *a += b);
            a
        });
        let mut histogram = [[0; 256]; 3];
        for (i, &n) in parade.iter().enumerate() {
            histogram[i / (columns * 256)][i % 256] += n;
        }
        let clipped = |p: &[u8; 3]| {
            let bits = (0..3).map(|c| u8::from(p[c] == 255) << c | u8::from(p[c] == 0) << (c + 3));
            bits.sum()
        };
        Self {
            histogram,
            luminance,
            columns,
            parade,
            display_clipped: picture
                .pixels
                .as_chunks::<3>()
                .0
                .iter()
                .map(clipped)
                .collect(),
            sensor_clipped,
        }
    }
}

/// A picture as another device would show it: see [`Editor::render_proof`].
#[cfg(feature = "icc")]
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Proof {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Samples to a pixel: [`IccTransform::channels`](crate::IccTransform::channels).
    pub channels: usize,
    /// The samples of the display the transform is for.
    pub samples: Vec<u8>,
    /// Which pixels have a colour that is out of reach.
    pub out_of_gamut: Vec<bool>,
}

#[cfg(feature = "icc")]
impl Proof {
    /// Paints the pixels out of reach in `color`, which must have [`Proof::channels`] samples.
    pub fn paint(&mut self, color: &[u8]) -> Result<()> {
        if color.len() != self.channels {
            return Err(crate::Error::Inconsistent(format!(
                "a colour of {} samples for a proof of {}",
                color.len(),
                self.channels
            )));
        }
        let pixels = self.samples.chunks_exact_mut(self.channels);
        for (p, _) in pixels.zip(&self.out_of_gamut).filter(|(_, out)| **out) {
            p.copy_from_slice(color);
        }
        Ok(())
    }
}

impl<R: Borrow<Raw>> Editor<R> {
    /// [`Editor::render_rgb8`], and what to show beside it.
    pub fn render_scopes(
        &self,
        params: &DevelopParams,
        view: &View,
        control: &Control,
    ) -> Result<(Rgb8, Scopes)> {
        let mut clipped = Vec::new();
        let picture = self.rgb8(params, view, control, Some(&mut clipped))?;
        let scopes = Scopes::of(&picture, view.space, clipped);
        Ok((picture, scopes))
    }

    /// The finished picture through `transform`, for a display or as a proof of a printer on one,
    /// and which of its colours the device cannot come within `far` of
    /// ([`IccTransform::out_of_gamut`](crate::IccTransform::out_of_gamut)). It is rendered once,
    /// and in the widest space, whatever [`View::space`] says.
    #[cfg(feature = "icc")]
    pub fn render_proof(
        &self,
        params: &DevelopParams,
        view: &View,
        control: &Control,
        transform: &crate::IccTransform,
        far: f32,
    ) -> Result<Proof> {
        let picture = self.render(params, &view.space(ColorSpace::LinearProPhoto), control)?;
        Ok(Proof {
            width: picture.width,
            height: picture.height,
            channels: transform.channels(),
            samples: transform.to_8(&picture)?,
            out_of_gamut: transform.out_of_gamut(&picture, far)?,
        })
    }
}
