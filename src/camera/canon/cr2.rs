//! Canon's TIFF-based raws: CR2, and the EOS-1D and 1Ds's TIF.

use crate::camera::balance::CANON_COLOR_DATA;
use crate::camera::ycc::{Chroma, ycc_rgb};
use crate::camera::{Image, White, maker_note_ifd, masked_black, shifted, strips};
use crate::codecs::jpeg::{self, lossless_bits, lossless_frame};
use crate::geometry;
use crate::tiff::tags::*;
use crate::tiff::{Ifd, Tiff};
use crate::{Cfa, Error, Result};
use rayon::prelude::*;

pub(crate) const CR2_SLICES: u16 = 50752;
/// The filter at the sensor's corner: 1 RGGB, 3 GBRG (measured on 102 files); any other is left
/// to the preview.
pub(crate) const CR2_FILTER: u16 = 0xc5e0;
pub(crate) const CANON_SENSOR_INFO: u16 = 0x00e0;
/// What sRAW's chroma adds to its luma, measured on 16 cameras: those of the 50D's time, and
/// the 40D and the later ones. It gives the sensor's colour, balanced.
const SRAW_50D: Chroma = [[0.0, 5.59], [-1.375, -2.865], [7.09, 0.0]];
const SRAW: Chroma = [[0.0, 1.0], [-0.19, -0.5], [1.0, 0.0]];
/// Where the EOS-1D and 1Ds TIF keep their lossless JPEG, in the maker note.
pub(crate) const CANON_RAW_DATA: u16 = 0x0081;

/// Canon CR2: the raw image is IFD3's lossless JPEG, cut into vertical slices that follow
/// one another in the stream (tag 0xc640: the count of full slices, their width, and the
/// last one's width). The maker note's SensorInfo gives the area the sensor exposes.
pub(crate) fn image(tiff: &Tiff, chain: &[Ifd], max_pixels: usize) -> Result<Image> {
    let raw = chain.get(3).ok_or("CR2 has no raw image directory")?;
    if tiff.uint_or(raw, COMPRESSION, 0)? != OLD_JPEG {
        return Err(Error::Unsupported(
            "CR2 raw image is not lossless JPEG".into(),
        ));
    }
    let stream = strips(tiff, raw)?;
    let slices = tiff.get(raw, CR2_SLICES)?.unwrap_or_default();
    let image = lossless(tiff, &chain[0], &stream, &slices, max_pixels)?;
    let filter = match tiff.uint(raw, CR2_FILTER) {
        Ok(1) => [0, 1, 1, 2],
        Ok(3) => [1, 2, 0, 1],
        _ => return Ok(image),
    };
    // Three samples a pixel (sRAW) have no filter.
    if image.data.len() != image.width * image.height {
        return Ok(image);
    }
    Ok(Image {
        cfa: Some(Cfa::bayer(shifted(filter, image.area.0, image.area.1))),
        ..image
    })
}

/// The EOS-1D and 1Ds write TIF: the maker note points at a lossless JPEG whose rows are
/// each two sensor rows, as one CR2 slice the width of a JPEG row's samples a component.
pub(crate) fn tif(tiff: &Tiff, ifd0: &Ifd, max_pixels: usize) -> Result<Image> {
    let none = "Canon file has no raw image fcs-raw can find";
    let at = maker_note_ifd(tiff, ifd0)
        .and_then(|note| tiff.uint(&note, CANON_RAW_DATA).ok())
        .ok_or(none)? as usize;
    let stream = tiff.bytes.get(at..).ok_or(none)?;
    let (_, jw, _, _) = lossless_frame(stream).ok_or(none)?;
    lossless(tiff, ifd0, stream, &[0.0, jw as f64, jw as f64], max_pixels)
}

/// A Canon lossless JPEG cut into `slices` (count, width, last width), whole if none.
pub(crate) fn lossless(
    tiff: &Tiff,
    ifd0: &Ifd,
    stream: &[u8],
    slices: &[f64],
    max_pixels: usize,
) -> Result<Image> {
    let (jh, jw, comps, luma) =
        lossless_frame(stream).ok_or("CR2 raw image has no lossless JPEG frame")?;
    let bits = lossless_bits(stream).unwrap_or(16);
    let widths: Vec<usize> = match slices[..] {
        [n, w, last] if (0.0..64.0).contains(&n) && w > 0.0 => {
            let mut v = vec![w as usize; n as usize];
            v.push(last as usize);
            v
        }
        _ => vec![jw * comps],
    };
    // The widths come from the file: a wrapped sum could pass the tiling check below.
    let width = widths
        .iter()
        .try_fold(0usize, |a, &w| a.checked_add(w))
        .ok_or("CR2 slices are too wide")?;
    let total = jh
        .checked_mul(jw * comps)
        .ok_or_else(|| Error::TooLarge("CR2 is too large".into()))?;
    if total > max_pixels {
        // The image's own size, which its slices give, not the JPEG frame's.
        let (mut w, mut h) = (width, total.checked_div(width).unwrap_or(0));
        if luma > 1 {
            (w, h) = (w / comps * 2, h * (luma / 2));
        }
        return Err(Error::TooLarge(format!(
            "CR2 image of {w}x{h} is too large"
        )));
    }
    if width == 0 || total % width != 0 {
        return Err(
            format!("CR2 slices of {widths:?} do not tile a {jw}x{jh}x{comps} frame").into(),
        );
    }
    let height = total / width;
    if total / 8 > stream.len() {
        return Err("CR2 claims more samples than its data can hold".into());
    }
    if luma == 1
        && let Some(data) = in_slices(stream, &widths, width, total)
    {
        return whole_frame(tiff, ifd0, data, width, height, bits);
    }
    let samples = jpeg::decode_lossless(stream, total..=total, false)?;
    // Slice by slice, each its rows top to bottom, back into the image's rows.
    let mut starts = Vec::with_capacity(widths.len());
    let mut at = 0;
    for &sw in &widths {
        starts.push(at);
        at += sw * height;
    }
    let mut data = vec![0u16; total];
    data.par_chunks_exact_mut(width)
        .enumerate()
        .for_each(|(y, row)| {
            let mut x0 = 0;
            for (&sw, &start) in widths.iter().zip(&starts) {
                row[x0..x0 + sw].copy_from_slice(&samples[start + y * sw..][..sw]);
                x0 += sw;
            }
        });
    if luma > 1 {
        // The version of its colour data dates a camera: 3 is the 40D, 6 to 9 the 50D to the 60D.
        // shortcut: only the 40D was measured below 6; check a 1D Mark III's black if one turns up.
        let version = maker_note_ifd(tiff, ifd0)
            .and_then(|note| tiff.uint(&note, CANON_COLOR_DATA).ok())
            .unwrap_or_default();
        let (chroma, black) = match version {
            1..=3 => (&SRAW, Some([512.0; 4])),
            6..=9 => (&SRAW_50D, None),
            _ => (&SRAW, None),
        };
        let (data, w, h) = ycc_rgb(&data, width / comps, height, luma, chroma);
        return Ok(Image {
            width: w,
            height: h,
            data,
            cfa: None,
            hint: None,
            area: (0, 0, w as u32, h as u32),
            crop: (0, 0, w as u32, h as u32),
            black,
            white: White::Bits(16),
        });
    }
    whole_frame(tiff, ifd0, data, width, height, bits)
}

/// The image of an undamaged stream, slice by slice, each its rows top to bottom, put where it
/// belongs as it is read.
pub(crate) fn in_slices(
    stream: &[u8],
    widths: &[usize],
    width: usize,
    total: usize,
) -> Option<Vec<u16>> {
    // No camera's are narrow, and each row of each is kept track of.
    widths.iter().all(|&w| w >= 64).then_some(())?;
    let mut data = vec![0u16; total];
    let mut slices: Vec<Vec<&mut [u16]>> = Vec::new();
    slices.resize_with(widths.len(), || Vec::with_capacity(total / width));
    for mut row in data.chunks_exact_mut(width) {
        for (slice, &w) in slices.iter_mut().zip(widths) {
            slice.push(row.split_off_mut(..w)?);
        }
    }
    jpeg::lossless_into(stream, total, slices.into_iter().flatten())?;
    Some(data)
}

/// What a CR2's maker note says of its whole frame's samples, `bits` deep.
pub(crate) fn whole_frame(
    tiff: &Tiff,
    ifd0: &Ifd,
    data: Vec<u16>,
    width: usize,
    height: usize,
    bits: u32,
) -> Result<Image> {
    let (area, black) = match maker_note_ifd(tiff, ifd0)
        .and_then(|note| tiff.get(&note, CANON_SENSOR_INFO).ok()?)
    {
        Some(info) if info.len() > 8 => {
            let [left, top, right, bottom] = [info[5], info[6], info[7], info[8]].map(|v| v as u32);
            let area = geometry::active_area(
                width as u32,
                height as u32,
                top,
                left,
                bottom + 1,
                right + 1,
            )
            .unwrap_or((0, 0, width as u32, height as u32));
            (area, masked_black(&data, width, area))
        }
        _ => ((0, 0, width as u32, height as u32), None),
    };
    Ok(Image {
        width,
        height,
        data,
        cfa: None,
        hint: None,
        area,
        crop: (0, 0, area.2, area.3),
        black,
        white: White::Bits(bits),
    })
}
