//! Sony's SRF, the DSC-F828's. The samples lie at a fixed place, two to a big-endian 32-bit
//! word, each word XORed with the next of a stream that a key starts. That key is in a header
//! encrypted the same way, under one of a list of keys at another fixed place.
//!
//! Written for fcs-raw from `sony_decrypt` and `sony_load_raw` of dcraw 9.28 (Dave Coffin,
//! copyright 1997-2018, <https://www.dechifro.org/dcraw/>), whose terms leave everything but
//! its Foveon code "free for all uses". The offsets, the generator and white are its; the
//! frame, the black level and the development are fcs-raw's own.

use crate::camera::{Image, White};
use crate::develop::cmyg;
use crate::{Error, Result};
use std::ops::Range;

pub(crate) const MODEL: &str = "DSC-F828";

/// The list of keys, which opens with a byte that says how many words on the header's is.
const KEYS: usize = 200_896;
const HEADER: usize = 164_600;
/// The word of the header's bytes that is the samples' key, little-endian.
const SAMPLES_KEY: Range<usize> = 22..26;
const SAMPLES: usize = 862_144;
const WHITE: f32 = 0x3ff0 as f32;

/// Measured on the F828: where the picture is, and the masked columns beside it.
const PICTURE: Range<usize> = 6..3293;
const MASKED: Range<usize> = 3293..3343;
/// Emerald and red over blue and green, as [`cmyg::emerald`] numbers them.
const FILTER: [usize; 4] = [3, 0, 2, 1];

/// XOR `data`, whole words of it, with the stream `key` starts. The stream is its own
/// inverse.
pub(crate) fn unlock(data: &mut [u8], key: u32) {
    // The last 127 words, the oldest at `at`.
    let mut last = [0u32; 127];
    let mut state = key;
    for word in &mut last[..4] {
        state = state.wrapping_mul(48_828_125).wrapping_add(1);
        *word = state;
    }
    last[3] = last[3] << 1 | (last[0] ^ last[2]) >> 31;
    for i in 4..127 {
        last[i] = (last[i - 4] ^ last[i - 2]) << 1 | (last[i - 3] ^ last[i - 1]) >> 31;
    }
    let mut at = 0;
    for bytes in data.as_chunks_mut::<4>().0 {
        // A word is the XOR of those 127 and 63 before it.
        last[at] ^= last[(at + 64) % 127];
        *bytes = (u32::from_be_bytes(*bytes) ^ last[at]).to_be_bytes();
        at = (at + 1) % 127;
    }
}

/// The key of the samples.
fn samples_key(file: &[u8]) -> Option<u32> {
    let at = KEYS + 4 * usize::from(*file.get(KEYS)?);
    let key = u32::from_be_bytes(*file.get(at..)?.first_chunk()?);
    let mut header: [u8; 40] = *file.get(HEADER..)?.first_chunk()?;
    unlock(&mut header, key);
    header[SAMPLES_KEY].try_into().map(u32::from_le_bytes).ok()
}

/// The `w` x `h` samples of an SRF, developed to three a pixel.
pub(crate) fn image(file: &[u8], w: usize, h: usize, max_pixels: usize) -> Result<Image> {
    if w < MASKED.end || !w.is_multiple_of(2) || h == 0 || w.saturating_mul(h) > max_pixels {
        return Err(Error::size("Sony SRF", w, h, max_pixels));
    }
    let key = samples_key(file).ok_or("Sony SRF ends before its keys")?;
    let mut samples = file
        .get(SAMPLES..)
        .and_then(|rest| rest.get(..w * h * 2))
        .ok_or("Sony SRF ends before its samples do")?
        .to_vec();
    unlock(&mut samples, key);
    let words = samples.as_chunks::<2>().0;
    let data: Vec<u16> = words.iter().map(|&b| u16::from_be_bytes(b)).collect();
    // Samples have 14 bits. Under a wrong key three in four would have more.
    if data.iter().filter(|&&v| v >> 14 != 0).count() > data.len() / 2 {
        return Err("Sony SRF samples do not decrypt".into());
    }
    let masked = data.chunks_exact(w).flat_map(|row| &row[MASKED]);
    let sum: u64 = masked.map(|&v| u64::from(v)).sum();
    let black = sum as f32 / (MASKED.len() * h) as f32;
    let image = Image {
        width: w,
        height: h,
        data,
        cfa: None,
        hint: None,
        area: (0, 0, w as u32, h as u32),
        crop: (PICTURE.start as u32, 0, PICTURE.len() as u32, h as u32),
        black: Some([black; 4]),
        white: White::Stated(WHITE),
    };
    Ok(cmyg::emerald(image, FILTER))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    /// An SRF of `samples` under `key`, its first bytes left for the tags.
    pub(crate) fn file(samples: &[u16], key: u32) -> Vec<u8> {
        const HEADER_KEY: u32 = 0x1357_9bdf;
        let mut out = vec![0; SAMPLES];
        out[KEYS] = 3;
        out[KEYS + 12..][..4].copy_from_slice(&HEADER_KEY.to_be_bytes());
        let header = &mut out[HEADER..][..40];
        header[SAMPLES_KEY].copy_from_slice(&key.to_le_bytes());
        unlock(header, HEADER_KEY);
        let mut coded: Vec<u8> = samples.iter().flat_map(|v| v.to_be_bytes()).collect();
        unlock(&mut coded, key);
        out.extend(coded);
        out
    }

    /// Zeros show the stream itself. The sums are of what dcraw 9.28's own function, compiled
    /// from its source, makes of the same keys; the second sets both top bits its start mixes.
    #[rstest]
    #[case(0x2468_ace0, 0x22a0_b45c_773d_bad6)]
    #[case(46, 0xede9_7e15_ee52_b36c)]
    fn the_stream_is_dcraws(#[case] key: u32, #[case] expected: u64) {
        let mut data = [0; 4002];
        unlock(&mut data, key);
        let sum = data[..4000]
            .iter()
            .fold(0xcbf2_9ce4_8422_2325, |sum: u64, &v| {
                (sum ^ u64::from(v)).wrapping_mul(0x100_0000_01b3)
            });
        assert_eq!(sum, expected);
        // Bytes short of a word are left alone.
        assert_eq!(data[4000..], [0, 0]);
    }

    #[gtest]
    fn a_file_must_hold_its_samples_and_its_right_key() {
        let (w, h) = (3344, 2);
        let samples = vec![1000; w * h];
        let whole = file(&samples, 7);
        let error = |file: &[u8], w, h, cap| {
            let error = image(file, w, h, cap).err();
            error.map_or(String::new(), |e| e.to_string())
        };
        expect_that!(error(&whole, w, h, w * h), eq(""));
        expect_that!(
            error(&whole[..whole.len() - 1], w, h, w * h),
            contains_substring("before its samples")
        );
        expect_that!(
            error(&whole[..KEYS], w, h, w * h),
            contains_substring("before its keys")
        );
        let mut wrong = whole.clone();
        wrong[KEYS + 12] ^= 1;
        expect_that!(
            error(&wrong, w, h, w * h),
            contains_substring("do not decrypt")
        );
        let size = |w, h, cap| image(&whole, w, h, cap).err();
        expect_true!(matches!(size(w, h, w * h - 1), Some(Error::TooLarge(_))));
        // A row without all the masked columns, an odd one, and none.
        for (w, h) in [(3342, h), (3345, h), (w, 0)] {
            expect_true!(matches!(size(w, h, 1 << 20), Some(Error::Damaged(_))));
        }
    }

    #[gtest]
    fn half_the_samples_may_pass_14_bits() {
        let (w, h) = (3344, 2);
        let mut samples = vec![1000; w * h];
        samples[..w].fill(0x4000);
        expect_true!(image(&file(&samples, 7), w, h, w * h).is_ok());
        samples[w] = 0x4000;
        expect_true!(image(&file(&samples, 7), w, h, w * h).is_err());
    }
}
