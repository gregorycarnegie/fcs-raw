//! The integer arithmetic the decoder trusts to stay inside the image: the sensor's active
//! area, the default crop inside it, a packed row's length, and where an upright picture's pixels
//! are in the stored one. Lean proves these, from an
//! Aeneas translation of this file (verification/); keep it free of crate imports.

/// A rectangle: left, top, width, height.
pub type Rect = (u32, u32, u32, u32);

/// DNG's ActiveArea (top, left, bottom, right) inside a `width` x `height` image, as a
/// rectangle; `None` when it is empty or leaves the image.
pub fn active_area(
    width: u32,
    height: u32,
    top: u32,
    left: u32,
    bottom: u32,
    right: u32,
) -> Option<Rect> {
    if top < bottom && bottom <= height && left < right && right <= width {
        Some((left, top, right - left, bottom - top))
    } else {
        None
    }
}

/// DNG's DefaultCrop (origin `x`, `y`; size `w`, `h`) inside an area of `width` x
/// `height`; `None` when it is empty or leaves the area.
pub fn default_crop(width: u32, height: u32, x: u32, y: u32, w: u32, h: u32) -> Option<Rect> {
    if w > 0 && h > 0 && x <= width && w <= width - x && y <= height && h <= height - y {
        Some((x, y, w, h))
    } else {
        None
    }
}

// Not `max` and `min`, which Aeneas does not translate.
fn larger(a: u32, b: u32) -> u32 {
    if a > b { a } else { b }
}

fn smaller(a: u32, b: u32) -> u32 {
    if a < b { a } else { b }
}

/// `crop`, which ends inside an image, held to the rectangle a TrimBounds opcode leaves of it,
/// which is not empty; or that rectangle, where they share nothing.
pub fn trimmed_crop(crop: Rect, top: u32, left: u32, bottom: u32, right: u32) -> Rect {
    let (x, y, w, h) = crop;
    let (x0, y0) = (larger(x, left), larger(y, top));
    let (x1, y1) = (smaller(x + w, right), smaller(y + h, bottom));
    if x0 < x1 && y0 < y1 {
        (x0, y0, x1 - x0, y1 - y0)
    } else {
        (left, top, right - left, bottom - top)
    }
}

/// The bytes of a row of `cols` samples of `bits` bits, rounded up to a whole byte as TIFF
/// starts every row on one; `None` when the bit count overflows.
// A plain match and arithmetic, not `?`, `map` or `div_ceil`: Aeneas translates these and
// GeometryProofs.lean proves this exact expression.
#[allow(clippy::manual_map, clippy::manual_div_ceil)]
pub fn row_bytes(cols: usize, bits: usize) -> Option<usize> {
    match cols.checked_mul(bits) {
        // Rounded up without `total + 7`, which could overflow.
        Some(total) => Some(total / 8 + (total % 8 + 7) / 8),
        None => None,
    }
}

/// The size of a picture turned upright by an EXIF `orientation`, from the stored one's.
// Not `5..=8`, here and below: plain patterns are what Aeneas translates.
#[allow(clippy::manual_range_patterns)]
pub fn upright_size(width: usize, height: usize, orientation: u16) -> (usize, usize) {
    match orientation {
        5 | 6 | 7 | 8 => (height, width),
        _ => (width, height),
    }
}

/// Where the pixel at `x`, `y` of the upright picture is in the stored one.
pub fn upright_source(
    width: usize,
    height: usize,
    orientation: u16,
    x: usize,
    y: usize,
) -> (usize, usize) {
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
    use proptest::prelude::*;
    use rstest::rstest;

    #[rstest]
    #[case::whole(10, 8, (0, 0, 8, 10), Some((0, 0, 10, 8)))]
    #[case::inset(10, 8, (1, 2, 7, 9), Some((2, 1, 7, 6)))]
    #[case::empty(10, 8, (3, 2, 3, 9), None)]
    #[case::no_width(10, 8, (0, 3, 8, 3), None)]
    #[case::past_the_bottom(10, 8, (0, 0, 9, 10), None)]
    #[case::past_the_right(10, 8, (0, 0, 8, 11), None)]
    fn active_area_cases(
        #[case] width: u32,
        #[case] height: u32,
        #[case] area: (u32, u32, u32, u32),
        #[case] expected: Option<Rect>,
    ) {
        let (top, left, bottom, right) = area;
        assert_that!(
            active_area(width, height, top, left, bottom, right),
            eq(expected)
        );
    }

    /// Of a crop from (2, 3) to (8, 7), what a trim leaves.
    #[rstest]
    #[case::around(0, 0, 9, 9, (2, 3, 6, 4))]
    #[case::same(3, 2, 7, 8, (2, 3, 6, 4))]
    #[case::inside(4, 3, 6, 7, (3, 4, 4, 2))]
    #[case::corner(5, 6, 9, 9, (6, 5, 2, 2))]
    #[case::right_of_it(3, 8, 7, 9, (8, 3, 1, 4))]
    #[case::left_of_it(3, 0, 7, 2, (0, 3, 2, 4))]
    #[case::below_it(7, 2, 9, 8, (2, 7, 6, 2))]
    #[case::above_it(1, 2, 3, 8, (2, 1, 6, 2))]
    fn a_trim_holds_the_crop(
        #[case] top: u32,
        #[case] left: u32,
        #[case] bottom: u32,
        #[case] right: u32,
        #[case] want: Rect,
    ) {
        assert_that!(
            trimmed_crop((2, 3, 6, 4), top, left, bottom, right),
            eq(want)
        );
    }

    #[rstest]
    #[case::exact_fit((3, 2, 7, 6), Some((3, 2, 7, 6)))]
    #[case::one_too_wide((3, 2, 8, 6), None)]
    #[case::one_too_tall((3, 2, 7, 7), None)]
    #[case::no_width((3, 2, 0, 6), None)]
    #[case::no_height((3, 2, 7, 0), None)]
    fn default_crop_cases(#[case] crop: (u32, u32, u32, u32), #[case] expected: Option<Rect>) {
        let (x, y, w, h) = crop;
        assert_that!(default_crop(10, 8, x, y, w, h), eq(expected));
    }

    #[gtest]
    fn row_bytes_rounds_up_and_refuses_overflow() {
        expect_that!(row_bytes(3, 12), some(eq(5)));
        expect_that!(row_bytes(2, 12), some(eq(3)));
        expect_that!(row_bytes(0, 12), some(eq(0)));
        expect_that!(row_bytes(usize::MAX, 2), none());
    }

    proptest! {
        /// Whatever it is given, a crop that is accepted lies inside its area.
        #[test]
        fn accepted_crops_lie_inside(
            width in any::<u32>(), height in any::<u32>(),
            x in any::<u32>(), y in any::<u32>(), w in any::<u32>(), h in any::<u32>(),
        ) {
            if let Some((cx, cy, cw, ch)) = default_crop(width, height, x, y, w, h) {
                prop_assert!(cw > 0 && ch > 0);
                prop_assert!(u64::from(cx) + u64::from(cw) <= u64::from(width));
                prop_assert!(u64::from(cy) + u64::from(ch) <= u64::from(height));
            }
        }
    }
}
