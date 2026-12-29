//! Scopes, proofs and masks from outside, against what a program would work out by itself.

use super::tests::{RGGB, scene, sensor, x_trans};
use super::*;
use crate::Cfa;
use googletest::prelude::*;
use rstest::rstest;

fn quiet() -> Control<'static> {
    Control::default()
}

fn params(json: &str) -> DevelopParams {
    DevelopParams::from_json(json).unwrap()
}

/// The longest side, and the part.
type Seen = (Option<usize>, Option<(usize, usize, usize, usize)>);

/// Every view a program shows: all of it, a proxy, a part, and a part of a proxy.
const VIEWS: [Seen; 4] = [
    (None, None),
    (Some(50), None),
    (None, Some((13, 9, 40, 31))),
    (Some(60), Some((5, 7, 30, 20))),
];

fn view((longest, region): Seen) -> View {
    View {
        longest,
        region,
        ..View::full()
    }
}

#[rstest]
fn scopes_count_what_a_scan_does(#[values(0, 1, 2, 3)] which: usize) {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 90, 72, scene);
    let editor = Editor::new(&raw);
    let params = params(r#"{"exposure":0.8,"tone":{"blacks":-1,"contrast":0.6}}"#);
    let view = view(VIEWS[which]);
    let (picture, scopes) = editor.render_scopes(&params, &view, &quiet()).unwrap();
    let plain = editor.render_rgb8(&params, &view, &quiet()).unwrap();
    assert_that!(picture, eq(&plain));
    let pixels = picture.pixels.as_chunks::<3>().0;
    let mut histogram = [[0; 256]; 3];
    let mut parade = vec![0; 3 * scopes.columns * 256];
    assert_that!(scopes.columns, eq(picture.width));
    for (i, p) in pixels.iter().enumerate() {
        for c in 0..3 {
            histogram[c][usize::from(p[c])] += 1;
            parade[(c * picture.width + i % picture.width) * 256 + usize::from(p[c])] += 1;
        }
        let bits = scopes.display_clipped[i];
        for (c, &v) in p.iter().enumerate() {
            assert_that!(bits >> c & 1 == 1, eq(v == 255));
            assert_that!(bits >> (c + 3) & 1 == 1, eq(v == 0));
        }
    }
    assert_that!(scopes.histogram, eq(&histogram));
    assert_that!(scopes.parade, eq(&parade));
    let count: u32 = scopes.luminance.iter().sum();
    assert_that!(count as usize, eq(pixels.len()));
}

/// Of greys, brightness is the level itself, in every space.
#[rstest]
fn a_grey_is_as_bright_as_its_level(
    #[values(ColorSpace::Srgb, ColorSpace::AdobeRgb, ColorSpace::LinearProPhoto)] space: ColorSpace,
) {
    let raw = sensor(None, 40, 30, |x, _| [x / 45.0; 3]);
    let (_, scopes) = Editor::new(&raw)
        .render_scopes(
            &DevelopParams::default(),
            &View::full().space(space),
            &quiet(),
        )
        .unwrap();
    assert_that!(scopes.luminance, eq(&scopes.histogram[1]));
}

/// ACES's blue has a negative share of the light: neither end goes round to the other.
#[gtest]
fn brightness_stays_within_the_levels() {
    let pixels = vec![255, 255, 0, 0, 0, 255];
    let picture = Rgb8 {
        width: 2,
        height: 1,
        pixels,
    };
    let scopes = Scopes::of(&picture, ColorSpace::Aces2065_1, Vec::new());
    expect_that!(scopes.luminance[255], eq(1));
    expect_that!(scopes.luminance[0], eq(1));
}

/// The sensor's clipping stays whatever the exposure; the display's goes and comes with it.
#[rstest]
#[gtest]
fn the_sensors_clipping_is_not_the_displays(#[values(false, true)] tight: bool) {
    // Green alone clips on the left, all three on the right, and nothing between.
    let raw = sensor(Some(Cfa::bayer(RGGB)), 96, 64, |x, _| match x {
        x if x < 32.0 => [0.2, 1.5, 0.2],
        x if x < 64.0 => [0.3, 0.3, 0.3],
        _ => [1.5; 3],
    });
    let mut editor = Editor::new(&raw);
    if tight {
        editor.set_cache_limit(1);
    }
    let at = |ev: f32, x: usize| {
        let params = params(&format!(r#"{{"exposure":{ev}}}"#));
        let (picture, scopes) = editor
            .render_scopes(&params, &View::full(), &quiet())
            .unwrap();
        let i = 32 * picture.width + x;
        (scopes.sensor_clipped[i], scopes.display_clipped[i] & 7)
    };
    for ev in [-6.0, 0.0, 5.0] {
        expect_that!(at(ev, 16).0, eq(2));
        expect_that!(at(ev, 48).0, eq(0));
        expect_that!(at(ev, 80).0, eq(7));
    }
    expect_that!(at(-6.0, 80).1, eq(0));
    expect_that!(at(5.0, 48).1, eq(7));
}

/// More than a strip high, and whether the editor made the whole before or has room for nothing.
#[rstest]
fn a_parts_clipping_is_that_part_of_the_wholes(#[values(false, true)] tight: bool) {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 90, 1200, |x, y| {
        [0.1 + x / 60.0, 1.4 - x / 90.0, 0.4 + y / 1100.0]
    });
    let mut editor = Editor::new(&raw);
    if tight {
        editor.set_cache_limit(1);
    }
    let of = |view: &View| {
        let made = editor.render_scopes(&DevelopParams::default(), view, &quiet());
        let (picture, scopes) = made.unwrap();
        (picture.width, scopes.sensor_clipped)
    };
    let (w, whole) = of(&View::full());
    let (x, y, across, down) = (13, 9, 40, 1100);
    let rows = (y..y + down).flat_map(|y| &whole[y * w + x..][..across]);
    let part: Vec<u8> = rows.copied().collect();
    assert!(part.contains(&0) && part.iter().any(|&v| v > 3));
    assert!(of(&View::full().region((x, y, across, down))).1 == part);
}

#[rstest]
fn eight_bits_of_an_hdr_space_are_its_own(
    #[values(ColorSpace::Rec2100Pq, ColorSpace::Rec2100Hlg)] space: ColorSpace,
) {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 60, 40, scene);
    let editor = Editor::new(&raw);
    let (params, view) = (DevelopParams::default(), View::full().space(space));
    let light = editor.render(&params, &view, &quiet()).unwrap();
    let light = light.pixels.as_chunks::<3>().0;
    let level = |v: f32| (v * 255.0).round() as u8;
    let want: Vec<u8> = light
        .iter()
        .flat_map(|&p| space.encode_rgb(p).map(level))
        .collect();
    let got = editor.render_rgb8(&params, &view, &quiet()).unwrap();
    assert!(got.pixels == want);
}

#[cfg(feature = "icc")]
#[rstest]
fn a_proof_warns_as_its_transform_does(#[values(0, 1, 2, 3)] which: usize) {
    use crate::{IccProfile, IccTransform, Intent};
    let raw = sensor(Some(Cfa::bayer(RGGB)), 90, 72, |x, y| {
        [0.9 * (x / 90.0), 0.3, 0.6 * (y / 72.0)]
    });
    let editor = Editor::new(&raw);
    let params = params(r#"{"color":{"saturation":0.9}}"#);
    let view = view(VIEWS[which]);
    let srgb = IccProfile::of(ColorSpace::Srgb);
    let display = IccProfile::of(ColorSpace::DisplayP3);
    let way = IccTransform::proof(&srgb, Intent::Relative, true, &display, false).unwrap();
    let mut proof = editor
        .render_proof(&params, &view, &quiet(), &way, 2.0)
        .unwrap();
    let wide = editor
        .render(&params, &view.space(ColorSpace::LinearProPhoto), &quiet())
        .unwrap();
    assert_that!((proof.width, proof.height), eq((wide.width, wide.height)));
    assert_that!(proof.samples, eq(&way.to_8(&wide).unwrap()));
    assert_that!(
        proof.out_of_gamut,
        eq(&way.out_of_gamut(&wide, 2.0).unwrap())
    );
    assert_that!(
        proof.out_of_gamut,
        all![contains(eq(&true)), contains(eq(&false))]
    );
    let plain = proof.clone();
    assert_that!(proof.paint(&[1, 2]), err(anything()));
    proof.paint(&[255, 0, 255]).unwrap();
    let pairs = proof.samples.chunks(3).zip(plain.samples.chunks(3));
    for ((now, was), out) in pairs.zip(&proof.out_of_gamut) {
        assert_that!(now, eq(if *out { &[255, 0, 255] } else { was }));
    }
}

const FACE: &str = r#"{"local":[{"mask":{"shapes":[{"kind":{"alpha":{"name":"face"}}}]},
    "exposure":1.5}]FRAME}"#;

/// A mask from outside is where a shape of the same outline is, in every view, and under a
/// rotated crop.
#[rstest]
fn a_mask_from_outside_lies_over_the_upright_frame(
    #[values(
        "",
        r#","frame":{"angle":7,"crop":[0.15,0.2,0.6,0.7]}"#,
        r#","frame":{"orientation":6}"#
    )]
    frame: &str,
    #[values(0, 1, 2, 3)] which: usize,
    #[values(false, true)] fuji: bool,
) {
    let cfa = if fuji { x_trans() } else { Cfa::bayer(RGGB) };
    let raw = sensor(Some(cfa), 90, 72, scene);
    let mut editor = Editor::new(&raw);
    // A gradient, whose own numbers any size of mask gives.
    let (w, h) = (300, 200);
    let ramp = |x: usize| ((x as f32 + 0.5) / w as f32 / 0.8 - 0.125).clamp(0.0, 1.0);
    let smooth = |t: f32| 1.0 - t * t * (3.0 - 2.0 * t);
    let data = (0..w * h).map(|i| smooth(ramp(i % w))).collect();
    editor.set_alpha("face", Some(Alpha::new(w, h, data).unwrap()));
    let outside = params(&FACE.replace("FRAME", frame));
    let shape = r#"{"linear":{"from":[0.1,0],"to":[0.9,0]}}"#;
    let inside = FACE.replace(r#"{"alpha":{"name":"face"}}"#, shape);
    let inside = params(&inside.replace("FRAME", frame));
    let view = view(VIEWS[which]);
    let [a, b] = [&outside, &inside].map(|p| editor.render(p, &view, &quiet()).unwrap());
    let off = a.pixels.iter().zip(&b.pixels).map(|(a, b)| (a - b).abs());
    assert_that!(off.fold(0.0, f32::max), lt(2e-3));
}

#[gtest]
fn a_mask_from_outside_is_asked_for_by_name() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 60, 48, scene);
    let mut editor = Editor::new(&raw);
    let params = params(&FACE.replace("FRAME", ""));
    expect_that!(params.alphas(), eq(&["face"]));
    let missing = [Dependency::Alpha("face".into(), Problem::Missing)];
    expect_that!(editor.problems(&params), eq(&missing));
    expect_that!(
        editor.render(&params, &View::full(), &quiet()),
        err(anything())
    );
    let of = |v: f32| Some(Alpha::new(2, 1, vec![v, 1.0]).unwrap());
    editor.set_alpha("face", of(0.0));
    editor.set_alpha("sky", of(0.5));
    let saved = editor.recorded(&params).unwrap();
    let alphas = &saved.made_with.as_ref().unwrap().alphas;
    expect_that!(
        alphas.iter().map(|a| &*a.name).collect::<Vec<_>>(),
        eq(&["face"])
    );
    let saved = DevelopParams::from_json(&saved.to_json()).unwrap();
    expect_that!(
        editor.render(&saved, &View::full(), &quiet()),
        ok(anything())
    );
    editor.set_alpha("face", of(0.1));
    let changed = [Dependency::Alpha("face".into(), Problem::Changed)];
    expect_that!(editor.problems(&saved), eq(&changed));
    editor.set_alpha("face", None);
    expect_that!(editor.problems(&saved), eq(&missing));
}

#[gtest]
fn a_masks_numbers_fill_it_and_are_parts() {
    let of = |w, h, data: &[f32]| Alpha::new(w, h, data.to_vec()).is_ok();
    expect_that!(of(2, 1, &[0.0, 1.0]), eq(true));
    expect_that!(of(2, 2, &[0.0, 1.0]), eq(false));
    expect_that!(of(0, 0, &[]), eq(false));
    expect_that!(of(1, 1, &[1.01]), eq(false));
    expect_that!(of(1, 1, &[-0.01]), eq(false));
    expect_that!(of(1, 1, &[f32::NAN]), eq(false));
    expect_that!(of(usize::MAX, 2, &[0.0]), eq(false));
}

/// Between its pixels' middles a mask is evenly mixed, and past the outermost it is as they are.
#[gtest]
fn a_mask_is_even_between_its_pixels() {
    let mask = Alpha::new(3, 2, vec![0.0, 0.5, 1.0, 1.0, 0.5, 0.2]).unwrap();
    let at = |x: f32, y: f32| mask.at([x / 3.0, y / 2.0]);
    for (x, y, want) in [
        (0.5, 0.5, 0.0),
        (1.5, 0.5, 0.5),
        (2.5, 1.5, 0.2),
        (1.25, 0.5, 0.375),
        (0.5, 1.0, 0.5),
        // A quarter of the way across, three of the way down.
        (1.75, 1.25, 0.25 * 0.625 + 0.75 * 0.425),
        (0.0, 0.0, 0.0),
        (3.0, 2.0, 0.2),
    ] {
        expect_that!(at(x, y), near(want, 1e-6), "{x} {y}");
    }
}

#[gtest]
fn what_an_edit_lacks_is_said_in_words() {
    let said = |d: Dependency| d.to_string();
    let name = || "House".to_string();
    expect_that!(
        said(Dependency::Profile(name(), Problem::Missing)),
        eq("colour profile \"House\" was not given")
    );
    expect_that!(
        said(Dependency::Alpha(name(), Problem::Changed)),
        eq("mask \"House\" is not the one the edit was made with")
    );
}

#[gtest]
fn black_is_clipped_in_its_own_bits() {
    let pixels = vec![0, 9, 9, 9, 0, 9, 9, 9, 0, 255, 0, 255];
    let (width, height) = (4, 1);
    let picture = Rgb8 {
        width,
        height,
        pixels,
    };
    let scopes = Scopes::of(&picture, ColorSpace::Srgb, Vec::new());
    expect_that!(scopes.display_clipped, eq(&[8, 16, 32, 1 | 16 | 4]));
}
