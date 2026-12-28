//! Turning a picture upright, by EXIF's orientation.

/// `pixels`, `width` x `height` of `N` samples, turned to be upright by an EXIF `orientation`:
/// the new width, height and samples. Anything but 2 to 8 leaves them as they are.
pub(crate) fn upright<T: Copy + Default>(
    width: usize,
    height: usize,
    channels: usize,
    pixels: Vec<T>,
    orientation: u16,
) -> (usize, usize, Vec<T>) {
    if !(2..=8).contains(&orientation) {
        return (width, height, pixels);
    }
    let (w, h) = size(width, height, orientation);
    let mut out = vec![T::default(); w * h * channels];
    let row = (w * channels).max(1);
    for (y, line) in out.chunks_exact_mut(row).enumerate() {
        for (x, o) in line.chunks_exact_mut(channels).enumerate() {
            let (sx, sy) = stored(width, height, orientation, x, y);
            o.copy_from_slice(&pixels[(sy * width + sx) * channels..][..channels]);
        }
    }
    (w, h, out)
}

/// An upright picture's size, from the stored one's.
pub(crate) fn size(width: usize, height: usize, orientation: u16) -> (usize, usize) {
    match orientation {
        5..=8 => (height, width),
        _ => (width, height),
    }
}

/// Where the pixel at `x`, `y` of the upright picture is in the stored one.
fn stored(width: usize, height: usize, orientation: u16, x: usize, y: usize) -> (usize, usize) {
    match orientation {
        2 => (width - 1 - x, y),
        3 => (width - 1 - x, height - 1 - y),
        4 => (x, height - 1 - y),
        5 => (y, x),
        6 => (y, height - 1 - x),
        7 => (width - 1 - y, height - 1 - x),
        8 => (width - 1 - y, x),
        _ => (x, y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    /// 3 x 2 pixels, a letter each, as EXIF's own table of the eight has them.
    #[rstest]
    #[case(1, 3, "abcdef")]
    #[case(2, 3, "cbafed")]
    #[case(3, 3, "fedcba")]
    #[case(4, 3, "defabc")]
    #[case(5, 2, "adbecf")]
    #[case(6, 2, "daebfc")]
    #[case(7, 2, "fcebda")]
    #[case(8, 2, "cfbead")]
    #[case(9, 3, "abcdef")]
    fn each_orientation_turns_as_exif_has_it(
        #[case] orientation: u16,
        #[case] width: usize,
        #[case] want: &str,
    ) {
        let (w, h, out) = upright(3, 2, 1, b"abcdef".to_vec(), orientation);
        assert_that!((w, h), eq((width, 6 / width)));
        assert_that!(out, eq(&want.as_bytes().to_vec()));
        // A pixel's samples stay together.
        let pair = |c: &u8| [*c, c.to_ascii_uppercase()];
        let two = b"abcdef".iter().flat_map(pair).collect();
        let want: Vec<u8> = want.as_bytes().iter().flat_map(pair).collect();
        assert_that!(upright(3, 2, 2, two, orientation).2, eq(&want));
    }
}
