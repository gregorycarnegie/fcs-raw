//! Raws stored as chroma-subsampled YCbCr: Canon's sRAW and mRAW, Sony's M and S sizes.

use crate::codecs::jpeg::{self, lossless_frame};
use crate::dng::Layout;
use crate::tiff::Tiff;
use crate::{Error, Result};
use rayon::prelude::*;

/// What Cb and Cr add to the luma for red, green and blue.
pub(crate) type Chroma = [[f32; 2]; 3];

/// JPEG's, which Sony's and Nikon's are.
pub(crate) const JPEG: Chroma = [[0.0, 1.402], [-0.344_136, -0.714_136], [1.772, 0.0]];

/// Subsampled YCbCr MCUs (Canon's sRAW 2x1 luma per MCU, its mRAW and Sony's 2x2), each
/// MCU's luma then Cb and Cr centred on 16384, as interleaved RGB the size of the luma
/// plane, chroma repeated over its MCU.
pub(crate) fn ycc_rgb(
    mcus: &[u16],
    cols: usize,
    rows: usize,
    luma: usize,
    chroma: &Chroma,
) -> (Vec<u16>, usize, usize) {
    let (sv, n) = (luma / 2, luma + 2);
    let (w, h) = (cols * 2, rows * sv);
    let mut rgb = vec![0u16; w * h * 3];
    for (i, mcu) in mcus.chunks_exact(n).enumerate() {
        let (r, m) = (i / cols, i % cols);
        let [cb, cr] = [mcu[luma], mcu[luma + 1]].map(|v| f32::from(v) - 16384.0);
        let lifts = chroma.map(|[b, r]| b * cb + r * cr);
        for (k, &y) in mcu[..luma].iter().enumerate() {
            let y = f32::from(y);
            let px = ((r * sv + k / 2) * w + m * 2 + k % 2) * 3;
            for (slot, lift) in rgb[px..px + 3].iter_mut().zip(lifts) {
                *slot = (y + lift).clamp(0.0, 65535.0) as u16;
            }
        }
    }
    (rgb, w, h)
}

/// Lossless tiles of chroma-subsampled YCbCr (Sony's M and S sizes, 2x1 or 2x2 luma per
/// MCU), as the MCUs of the whole image, `w / 2` across: each its luma then Cb and Cr.
/// Returned with the luma samples per MCU.
pub(crate) fn ycc_tiles(
    tiff: &Tiff,
    layout: &Layout,
    w: usize,
    h: usize,
) -> Result<(Vec<u16>, usize)> {
    let tile = |t: usize| -> Result<&[u8]> {
        let (start, len) = (layout.offsets[t] as usize, layout.counts[t] as usize);
        start
            .checked_add(len)
            .and_then(|end| tiff.bytes.get(start..end))
            .ok_or_else(|| "RAW tile lies outside the file".into())
    };
    let frame = lossless_frame(tile(0)?);
    let luma = match frame {
        Some((th, tw, n, luma @ (2 | 4)))
            if n == luma + 2 && tw * 2 == layout.tile_w && th * luma / 2 == layout.tile_h =>
        {
            luma
        }
        _ => {
            return Err(Error::Unsupported(
                "YCbCr RAW tile is not subsampled lossless JPEG".into(),
            ));
        }
    };
    let (n, sv) = (luma + 2, luma / 2);
    let (tw, th) = (layout.tile_w / 2, layout.tile_h / sv); // in MCUs
    let (cols, rows) = (w / 2, h / sv);
    let mut mcus = vec![0u16; cols * rows * n];
    let tiles_across = layout.across;
    in_bands(
        &mut mcus,
        th * cols * n,
        tiles_across,
        |t| {
            if lossless_frame(tile(t)?) != frame {
                return Err("YCbCr RAW tiles differ in their sampling".into());
            }
            let total = tw * th * n;
            jpeg::decode_subsampled(tile(t)?, total..=total, jpeg::Luma::Sony)
        },
        |out, t, samples| {
            let x0 = t % tiles_across * tw;
            let across = tw.min(cols.saturating_sub(x0));
            for (r, row) in samples.chunks_exact(tw * n).enumerate() {
                let at = (r * cols + x0) * n;
                if across > 0 && at + across * n <= out.len() {
                    out[at..][..across * n].copy_from_slice(&row[..across * n]);
                }
            }
        },
    )?;
    Ok((mcus, luma))
}

/// Decode tiles `across` to a band of `band_len` samples of `data` with `decode`, bands and
/// the tiles in each in parallel, and `place` each in its band; the first tile (in order)
/// that fails to decode gives the error.
pub(crate) fn in_bands(
    data: &mut [u16],
    band_len: usize,
    across: usize,
    decode: impl Fn(usize) -> Result<Vec<u16>> + Sync,
    place: impl Fn(&mut [u16], usize, Vec<u16>) + Sync,
) -> Result<()> {
    data.par_chunks_mut(band_len.max(1))
        .enumerate()
        .map(|(band, out)| {
            let tiles: Vec<Result<Vec<u16>>> = (band * across..(band + 1) * across)
                .into_par_iter()
                .map(&decode)
                .collect();
            for (t, samples) in (band * across..).zip(tiles) {
                place(out, t, samples?);
            }
            Ok(())
        })
        .collect::<Vec<Result<()>>>()
        .into_iter()
        .collect()
}
