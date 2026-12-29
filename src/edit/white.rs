//! White balance: temperature and tint, the light a camera's neutral stands for, and a neutral
//! taken from a grey part of the picture.

use crate::develop::color::{self, Matrix};
use crate::dng::colour::Light;
use crate::geometry::Rect;
use crate::{ColorProfile, Error, Raw, Result};
use serde::{Deserialize, Serialize};

/// Which light white is balanced for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum WhiteBalance {
    /// The camera's own, as the file has it.
    #[default]
    AsShot,
    /// A light by its colour temperature and tint.
    Temperature {
        /// The correlated colour temperature, in kelvin: 1667 to 25,000.
        kelvin: f32,
        /// How far the light is from a black body's of that temperature: 3000 times the
        /// distance in CIE 1960 (u, v), so 10 is 0.0033, greater than 0 for greener light,
        /// which turns the picture more magenta. Daylight is about 10. From -150 to 150.
        tint: f32,
    },
    /// What the camera makes of white, per channel, as [`Raw::neutral`]: [`grey_card`]'s.
    Neutral([f32; 3]),
}

/// Units of tint in one of CIE 1960 (u, v).
const TINT: f64 = 3000.0;

/// The temperatures that may be asked for, and those a light can be said to have.
pub(crate) const KELVIN: [f32; 2] = [1667.0, 25_000.0];

/// A black body's place in CIE 1960 (u, v), by Krystek's fit ("An algorithm to calculate
/// correlated colour temperature", Color Research and Application 10, 1985): within 9e-5 from
/// 1000 to 15,000 K, and it stays smooth past that.
fn black_body(kelvin: f64) -> [f64; 2] {
    let t = kelvin;
    let u = (0.860_117_757 + 1.541_182_54e-4 * t + 1.286_412_12e-7 * t * t)
        / (1.0 + 8.424_202_35e-4 * t + 7.081_451_63e-7 * t * t);
    let v = (0.317_398_726 + 4.228_062_45e-5 * t + 4.204_816_91e-8 * t * t)
        / (1.0 - 2.897_418_16e-5 * t + 1.614_560_53e-7 * t * t);
    [u, v]
}

/// The way across the black body's curve at `kelvin`, away from green: a unit normal.
fn across(kelvin: f64) -> [f64; 2] {
    // By equal steps of inverse temperature, which the curve is even in.
    let step = |by: f64| black_body(1e6 / (1e6 / kelvin + by));
    let (a, b) = (step(-0.5), step(0.5));
    let (du, dv) = (b[0] - a[0], b[1] - a[1]);
    let length = du.hypot(dv).max(f64::MIN_POSITIVE);
    // Towards warmer, u grows: turned a quarter, v does.
    [-dv / length, du / length]
}

/// The chromaticity of light of `kelvin` and `tint`.
pub(crate) fn chromaticity(kelvin: f32, tint: f32) -> [f32; 2] {
    let kelvin = f64::from(kelvin);
    let ([u, v], [nu, nv]) = (black_body(kelvin), across(kelvin));
    let by = f64::from(tint) / TINT;
    let (u, v) = (u + nu * by, v + nv * by);
    let sum = 2.0 * u - 8.0 * v + 4.0;
    [(3.0 * u / sum) as f32, (2.0 * v / sum) as f32]
}

/// The temperature and tint of light of chromaticity `xy`, held to [`KELVIN`].
pub(crate) fn temperature_and_tint([x, y]: [f32; 2]) -> (f32, f32) {
    let (x, y) = (f64::from(x), f64::from(y));
    let sum = -2.0 * x + 12.0 * y + 3.0;
    let (u, v) = (4.0 * x / sum, 6.0 * y / sum);
    // How far along the curve the light is past `mired`: 0 at its foot on the curve.
    let past = |mired: f64| {
        let kelvin = 1e6 / mired;
        let ([bu, bv], [nu, nv]) = (black_body(kelvin), across(kelvin));
        (u - bu) * nv - (v - bv) * nu
    };
    let [least, most] = KELVIN.map(|k| 1e6 / f64::from(k));
    let (mut cool, mut warm) = (most, least);
    for _ in 0..60 {
        let mired = (cool + warm) / 2.0;
        match past(mired) > 0.0 {
            true => cool = mired,
            false => warm = mired,
        }
    }
    let kelvin = 1e6 / ((cool + warm) / 2.0);
    let ([bu, bv], [nu, nv]) = (black_body(kelvin), across(kelvin));
    let tint = ((u - bu) * nu + (v - bv) * nv) * TINT;
    (kelvin as f32, tint as f32)
}

/// What a typical camera makes of D65: the median of 159 models' own matrices, of the DNGs of
/// raw.pixls.us. A tenth of them have a red under 0.36, and a tenth over 0.56; blue, under 0.60 and
/// over 0.88. A file without a colour profile does not say, so its temperatures are only as
/// good as this.
const DAYLIGHT: [f32; 3] = [0.443, 1.0, 0.724];

/// How a file's colour goes from the sensor's to the scene's in one light.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Balance {
    pub neutral: [f32; 3],
    pub xyz_to_cam: Option<Matrix>,
    pub hue_sat_map: Option<color::HueSatMap>,
    /// The light, when there is a matrix to know it by.
    pub xy: Option<[f32; 2]>,
}

/// XYZ to camera as a file's one matrix has it, and typically exposed: for a file that has no
/// profile, whose matrix takes white to white and does not say how strong each channel is.
fn typical(matrix: &Matrix) -> Matrix {
    let d65 = color::apply(matrix, color::D65);
    let scale = std::array::from_fn(|c| DAYLIGHT[c] / d65[c]);
    color::mul(&color::diag(scale), matrix)
}

/// `wanted` for `raw`, whose colour is by `profile` where there is one.
pub(crate) fn balance(
    raw: &Raw,
    profile: Option<&ColorProfile>,
    matrix: Option<Matrix>,
    wanted: WhiteBalance,
) -> Result<Balance> {
    let unusable = || Error::Inconsistent("no light has this white balance".into());
    let light = match wanted {
        WhiteBalance::AsShot => Light::Neutral(raw.neutral),
        WhiteBalance::Neutral(neutral) => {
            if !neutral.iter().all(|v| v.is_finite() && *v > 0.0) {
                return Err(unusable());
            }
            Light::Neutral(neutral)
        }
        WhiteBalance::Temperature { kelvin, tint } => {
            if !(KELVIN[0]..=KELVIN[1]).contains(&kelvin) || !(-150.0..=150.0).contains(&tint) {
                return Err(unusable());
            }
            Light::Xy(chromaticity(kelvin, tint))
        }
    };
    if let Some(profile) = profile {
        let lit = profile.lit(light).ok_or_else(unusable)?;
        return Ok(Balance {
            neutral: lit.neutral,
            xyz_to_cam: Some(lit.xyz_to_cam),
            hue_sat_map: lit.hue_sat_map,
            xy: Some(lit.xy),
        });
    }
    let camera = matrix.as_ref().map(typical);
    let (neutral, xy) = match (light, camera) {
        (Light::Neutral(neutral), camera) => {
            let seen = camera.and_then(|m| color::inverse(&m));
            let xy = seen.and_then(|m| color::xyz_to_xy(color::apply(&m, neutral)));
            (neutral, xy)
        }
        (Light::Xy(xy), Some(camera)) => {
            let neutral = color::apply(&camera, color::xy_to_xyz(xy));
            if !neutral.iter().all(|&v| v > 0.0) {
                return Err(unusable());
            }
            (neutral, Some(xy))
        }
        (Light::Xy(_), None) => {
            return Err(Error::Unsupported(
                "file has no colour matrix to balance by temperature with".into(),
            ));
        }
    };
    Ok(Balance {
        neutral,
        xyz_to_cam: matrix,
        hue_sat_map: None,
        xy,
    })
}

/// The temperature and tint of the light `raw` was taken in, by its own white balance; `None`
/// without a colour matrix. Approximate, to a few hundred kelvin, unless [`Raw::profile`]
/// is there.
pub fn as_shot(raw: &Raw) -> Option<(f32, f32)> {
    let balance = balance(
        raw,
        raw.profile.as_ref(),
        raw.xyz_to_cam,
        WhiteBalance::AsShot,
    );
    balance.ok()?.xy.map(temperature_and_tint)
}

/// The white balance that makes grey what `raw` has at `area` (of its active area: `x`, `y`,
/// width and height), a grey card or anything else without a colour.
///
/// Refuses an area outside the picture or of fewer than 16 samples of a colour, one where a
/// hundredth of the samples are clipped, one too dark to tell from noise, and one of several
/// colours or tones: whose cells' colour strays from the mean's by a tenth or more.
pub fn grey_card(raw: &Raw, area: Rect) -> Result<WhiteBalance> {
    raw.check()?;
    let refuse = |why: &str| Err(Error::Inconsistent(format!("grey area {why}")));
    let (x, y, w, h) = area;
    let (ax, ay, aw, ah) = raw.active_area;
    let inside = |at: u32, n: u32, of: u32| at.checked_add(n).is_some_and(|end| end <= of);
    if !inside(x, w, aw) || !inside(y, h, ah) {
        return refuse("leaves the picture");
    }
    if raw.cpp == 1 && raw.cfa.is_none() {
        return refuse("is of a picture without colour");
    }
    // Four by four cells, each with its own mean.
    let mut cells = [[[0.0f64; 2]; 3]; 16];
    let mut clipped = [0u32; 3];
    for row in 0..h {
        for column in 0..w {
            let (py, px) = ((y + row) as usize, (x + column) as usize);
            let at = ((ay as usize + py) * raw.width + ax as usize + px) * raw.cpp;
            let cell = (row * 4 / h * 4 + column * 4 / w) as usize;
            for s in 0..raw.cpp {
                let v = match &raw.floats {
                    Some(floats) => floats[at + s],
                    None => f32::from(raw.data[at + s]),
                };
                let c = raw.cfa.map_or(s, |cfa| usize::from(cfa.at(py, px)));
                let black = raw.black.at(py, px, s, raw.cpp);
                let level = (v - black) / (raw.white[s] - black).max(1.0);
                clipped[c] += u32::from(level >= crate::develop::CLIPPING[0]);
                if level.is_finite() {
                    cells[cell][c][0] += f64::from(level);
                    cells[cell][c][1] += 1.0;
                }
            }
        }
    }
    let total = |c: usize| {
        cells
            .iter()
            .fold([0.0; 2], |t, cell| [t[0] + cell[c][0], t[1] + cell[c][1]])
    };
    let totals = [0, 1, 2].map(total);
    if totals.iter().any(|t| t[1] < 16.0) {
        return refuse("is too small");
    }
    if (0..3).any(|c| f64::from(clipped[c]) > 0.01 * totals[c][1]) {
        return refuse("is overexposed");
    }
    let mean = totals.map(|t| t[0] / t[1]);
    if mean.iter().any(|&v| v < 0.002) {
        return refuse("is too dark");
    }
    let strays = |cell: &[[f64; 2]; 3]| {
        let own = cell.map(|t| t[0] / t[1].max(1.0));
        (0..3).any(|c| cell[c][1] > 0.0 && (own[c] / mean[c] - 1.0).abs() > 0.1)
    };
    if cells.iter().any(strays) {
        return refuse("is of more than one tone");
    }
    let most = mean.iter().copied().fold(0.0, f64::max);
    Ok(WhiteBalance::Neutral(mean.map(|v| (v / most) as f32)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;
    use rstest::rstest;

    #[rstest]
    // The CIE's own correlated temperatures, and their distances from the black body.
    #[case::a(color::white_of(17).unwrap(), 2856.0, 0.0)]
    #[case::d50(color::D50, 5003.0, 9.7)]
    #[case::d65(color::D65, 6504.0, 9.6)]
    #[case::d75(color::white_of(22).unwrap(), 7504.0, 9.5)]
    fn standard_lights_have_their_temperature_and_tint(
        #[case] white: [f32; 3],
        #[case] kelvin: f32,
        #[case] tint: f32,
    ) {
        let (k, t) = temperature_and_tint(color::xyz_to_xy(white).unwrap());
        assert_that!(k, near(kelvin, kelvin * 0.004));
        assert_that!(t, near(tint, 0.6));
    }

    proptest! {
        /// To a thousandth of the temperature and a twentieth of a unit of tint.
        #[test]
        fn temperatures_go_there_and_back(kelvin in 1700f32..20_000.0, tint in -100f32..100.0) {
            let (k, t) = temperature_and_tint(chromaticity(kelvin, tint));
            prop_assert!((k / kelvin - 1.0).abs() < 1e-3, "{k} for {kelvin}");
            prop_assert!((t - tint).abs() < 0.05, "{t} for {tint}");
        }
    }

    /// A DNG calibrated under illuminant A and D65: what each light makes of white is the
    /// matrix's own answer, and comes back as that light.
    #[rstest]
    #[case::under_a(2856.0, 0.0)]
    #[case::between(4000.0, -20.0)]
    #[case::under_d65(6504.0, 9.6)]
    fn neutrals_stand_for_their_light_under_both_calibrations(
        #[case] kelvin: f32,
        #[case] tint: f32,
    ) {
        let raw = crate::dng::tests::two_lights();
        let of = |wanted| balance(&raw, raw.profile.as_ref(), None, wanted).unwrap();
        let by_light = of(WhiteBalance::Temperature { kelvin, tint });
        let by_neutral = of(WhiteBalance::Neutral(by_light.neutral));
        let (k, t) = temperature_and_tint(by_neutral.xy.unwrap());
        assert_that!(k, near(kelvin, kelvin * 2e-3));
        assert_that!(t, near(tint, 0.2));
        // Its matrix is blended for that light, not the shot's.
        let as_shot = of(WhiteBalance::AsShot);
        assert_that!(as_shot.neutral, eq(raw.neutral));
        let (got, want) = (as_shot.xyz_to_cam.unwrap(), raw.xyz_to_cam.unwrap());
        for (got, want) in got.iter().flatten().zip(want.iter().flatten()) {
            assert_that!(*got, near(*want, 1e-4));
        }
    }

    #[rstest]
    #[case::too_cold(WhiteBalance::Temperature { kelvin: 1000.0, tint: 0.0 })]
    #[case::not_a_number(WhiteBalance::Temperature { kelvin: f32::NAN, tint: 0.0 })]
    #[case::too_green(WhiteBalance::Temperature { kelvin: 5000.0, tint: 151.0 })]
    #[case::black(WhiteBalance::Neutral([0.0, 1.0, 1.0]))]
    fn no_light_is_refused(#[case] wanted: WhiteBalance) {
        let raw = crate::dng::tests::two_lights();
        assert_that!(balance(&raw, None, raw.xyz_to_cam, wanted), err(anything()));
    }

    /// 16 x 16 pixels under an RGGB filter, `level` of white at each.
    fn card(level: impl Fn(usize, usize) -> f32) -> Raw {
        let mut raw = crate::dng::tests::two_lights();
        let data = (0..256).map(|i| (level(i % 16, i / 16) * 1000.0) as u16 + 64);
        (raw.width, raw.height, raw.data) = (16, 16, data.collect());
        raw.active_area = (0, 0, 16, 16);
        raw.crop = raw.active_area;
        raw.black.levels = vec![64.0];
        raw.white = [1064.0; 3];
        raw
    }

    fn cast(x: usize, y: usize) -> f32 {
        [0.2, 0.4, 0.4, 0.3][y % 2 * 2 + x % 2]
    }

    #[gtest]
    fn a_grey_card_gives_the_neutral_it_was_shot_in() {
        let raw = card(cast);
        let WhiteBalance::Neutral(neutral) = grey_card(&raw, (4, 4, 12, 12)).unwrap() else {
            panic!("a grey card gives a neutral");
        };
        expect_that!(
            neutral,
            elements_are![near(0.5, 1e-3), eq(&1.0), near(0.75, 1e-3)]
        );
    }

    #[rstest]
    #[case::outside((8, 8, 9, 8), cast, "leaves")]
    #[case::past_counting((u32::MAX, 0, 2, 2), cast, "leaves")]
    #[case::small((0, 0, 4, 4), cast, "too small")]
    #[case::empty((0, 0, 0, 0), cast, "too small")]
    #[case::clipped((0, 0, 16, 16), |x, y| if x < 2 { 1.0 } else { cast(x, y) }, "overexposed")]
    #[case::dark((0, 0, 16, 16), |_, _| 0.001, "too dark")]
    #[case::uneven((0, 0, 16, 16), |x, y| cast(x, y) * if x < 8 { 1.0 } else { 1.5 }, "more than one")]
    fn unusable_grey_areas_are_refused(
        #[case] area: Rect,
        #[case] level: fn(usize, usize) -> f32,
        #[case] why: &str,
    ) {
        let error = grey_card(&card(level), area).unwrap_err().to_string();
        assert_that!(error, contains_substring(why));
    }

    /// A file without a profile goes by its matrix, made as strong as cameras are.
    #[gtest]
    fn the_shots_own_light_is_told() {
        let mut raw = crate::dng::tests::two_lights();
        let (kelvin, tint) = as_shot(&raw).unwrap();
        let own = raw
            .profile
            .as_ref()
            .unwrap()
            .lit(Light::Neutral(raw.neutral))
            .unwrap();
        expect_that!((kelvin, tint), eq(temperature_and_tint(own.xy)));
        raw.profile = None;
        raw.neutral = DAYLIGHT;
        let (kelvin, tint) = as_shot(&raw).unwrap();
        expect_that!(kelvin, near(6504.0, 30.0));
        expect_that!(tint, near(9.6, 1.0));
        raw.xyz_to_cam = None;
        expect_that!(as_shot(&raw), none());
    }

    /// The card is where the area says, in a sensor with a border, as integers and floats.
    #[gtest]
    fn a_grey_card_is_found_in_its_place() {
        let mut raw = card(cast);
        let whole = grey_card(&raw, (4, 4, 12, 12)).unwrap();
        let (w, h) = (22, 20);
        let inner = raw.data.clone();
        raw.data = (0..w * h)
            .map(|i| match (i % w, i / w) {
                (x, y) if x >= 6 && y >= 4 => inner[(y - 4) * 16 + x - 6],
                _ => 60_000,
            })
            .collect();
        (raw.width, raw.height) = (w, h);
        raw.active_area = (6, 4, 16, 16);
        raw.crop = (0, 0, 16, 16);
        expect_that!(grey_card(&raw, (4, 4, 12, 12)).unwrap(), eq(whole));
        raw.floats = Some(raw.data.iter().map(|&v| v.into()).collect());
        raw.data = vec![0; w * h];
        expect_that!(grey_card(&raw, (4, 4, 12, 12)).unwrap(), eq(whole));
        raw.cfa = None;
        let error = grey_card(&raw, (4, 4, 12, 12)).unwrap_err().to_string();
        expect_that!(error, contains_substring("without colour"));
        // Three samples a pixel, whose rows are cells of their own.
        let mut linear = card(cast);
        linear.cfa = None;
        linear.cpp = 3;
        linear.black.levels = vec![64.0; 3];
        linear.data = [264, 464, 364].repeat(256);
        let WhiteBalance::Neutral(neutral) = grey_card(&linear, (1, 2, 9, 7)).unwrap() else {
            panic!("a grey card gives a neutral");
        };
        expect_that!(
            neutral,
            elements_are![near(0.5, 1e-3), eq(&1.0), near(0.75, 1e-3)]
        );
        // One cell in sixteen of another colour is enough to refuse it.
        for cell in 0..16 {
            let mut odd = linear.clone();
            for i in (0..256).filter(|i| i / 64 * 4 + i % 16 / 4 == cell) {
                odd.data[i * 3] = 330;
            }
            let error = grey_card(&odd, (0, 0, 16, 16)).unwrap_err().to_string();
            expect_that!(error, contains_substring("more than one"), "{cell}");
        }
    }

    /// Columns so few that each cell has one: half of them without a colour.
    #[gtest]
    fn a_cell_without_a_colour_strays_from_nothing() {
        expect_that!(grey_card(&card(cast), (0, 0, 4, 16)), ok(anything()));
    }
}
