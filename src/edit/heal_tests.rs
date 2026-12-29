//! Spots taken out: against the picture there would be without them, and alike at every size,
//! turn and tile.

use super::tests::{RGGB, apart, plain_sensor, quiet};
use super::*;
use crate::Cfa;
use googletest::prelude::*;
use rstest::rstest;

const SIZE: [f32; 2] = [360.0, 240.0];
/// The middle of a speck of dust, and its radius, in pixels.
const DUST: [f32; 3] = [130.0, 100.0, 12.0];

/// Light that changes evenly across the picture, dimmed by 30% where there is dust.
fn photo(dusty: bool) -> Raw {
    plain_sensor(Some(Cfa::bayer(RGGB)), 360, 240, move |x, y| {
        let light = 0.15 + 0.3 * x / SIZE[0] + 0.1 * y / SIZE[1];
        let off = (x - DUST[0]).hypot(y - DUST[1]) < DUST[2];
        let dim = if dusty && off { 0.7 } else { 1.0 };
        [light * dim, light * 0.8 * dim, light * 0.6 * dim]
    })
}

fn spot() -> Spot {
    Spot {
        at: [DUST[0] / SIZE[0], DUST[1] / SIZE[1]],
        from: [220.0 / SIZE[0], 150.0 / SIZE[1]],
        radius: 22.0 / SIZE[0],
        ..Spot::default()
    }
}

fn with(spots: Vec<Spot>) -> DevelopParams {
    DevelopParams {
        spots,
        ..DevelopParams::default()
    }
}

#[rstest]
#[case::whole(None)]
#[case::small(Some(120))]
fn dust_goes_without_a_trace(#[case] longest: Option<usize>) {
    let view = View {
        longest,
        ..View::full()
    };
    let render =
        |raw: &Raw, p: &DevelopParams| Editor::new(raw).render(p, &view, &quiet()).unwrap();
    let clean = render(&photo(false), &with(vec![]));
    let dusty = photo(true);
    let before = apart(&render(&dusty, &with(vec![])), &clean);
    let after = apart(&render(&dusty, &with(vec![spot()])), &clean);
    assert_that!(before, gt(0.05));
    assert_that!(after, lt(0.006));
    // A plain copy has the light of where it came from.
    let copied = Spot {
        blend: false,
        ..spot()
    };
    assert_that!(
        apart(&render(&dusty, &with(vec![copied])), &clean),
        gt(0.05)
    );
}

/// The logarithm of light in each channel: a slope, whose ratio to a part of it elsewhere is the same
/// everywhere.
fn slope(x: f32, y: f32) -> [f32; 3] {
    [
        x / 150.0 - 2.5,
        y / 100.0 - 2.6,
        0.2 - x / 200.0 - y / 300.0,
    ]
}

/// A saddle, whose ratio to a part of it elsewhere is a slope.
fn saddle(x: f32, y: f32) -> [f32; 3] {
    let (x, y) = ((x - 180.0) / 100.0, (y - 120.0) / 100.0);
    let bent = x * x - y * y;
    [0.4 * bent - 2.0, 0.7 * x * y - 1.8, -0.5 * bent - 1.5]
}

/// What a ring around asks for has one smoothest answer, which is the light as it was: in the
/// middle, and where the ring is partly off the picture's edge.
#[rstest]
#[case::middle(saddle, [130.0, 100.0], [230.0, 150.0], 0.001)]
#[case::edge(slope, [14.0, 100.0], [230.0, 150.0], 0.02)]
fn steep_light_is_healed_as_it_was(
    #[case] light: fn(f32, f32) -> [f32; 3],
    #[case] dust: [f32; 2],
    #[case] from: [f32; 2],
    #[case] most: f32,
) {
    let photo = |dusty: bool| {
        plain_sensor(Some(Cfa::bayer(RGGB)), 360, 240, move |x, y| {
            let off = (x - dust[0]).hypot(y - dust[1]) < 12.0;
            let dim = if dusty && off { 0.7 } else { 1.0 };
            light(x, y).map(|v| v.exp() * dim)
        })
    };
    let spot = Spot {
        at: [dust[0] / SIZE[0], dust[1] / SIZE[1]],
        from: [from[0] / SIZE[0], from[1] / SIZE[1]],
        ..spot()
    };
    let render = |dusty, spots| {
        let made = Editor::new(photo(dusty)).render_linear(&with(spots), &View::full(), &quiet());
        made.unwrap()
    };
    let clean = render(false, vec![]);
    let healed = apart(&render(true, vec![spot]), &clean);
    assert!(healed < most, "{healed}");
}

/// The ring's light is a mean of many pixels', so that noise in it does not tint the spot, and near
/// black what is added to it keeps the ratio in bounds.
#[gtest]
fn noise_and_darkness_do_not_change_a_spots_light() {
    let healed = |at: fn(f32, f32) -> f32, blend| {
        let raw = plain_sensor(None, 360, 240, move |x, y| [at(x, y); 3]);
        let spot = Spot {
            blend,
            feather: 0.0,
            ..spot()
        };
        let view = View::full();
        let made = Editor::new(&raw).render_linear(&with(vec![spot]), &view, &quiet());
        made.unwrap()
    };
    let noisy = |x: f32, y: f32| {
        let seed = (y as u32 * 360 + x as u32).wrapping_mul(0x9E37_79B1);
        0.2 + 0.1 * ((seed ^ seed >> 15).wrapping_mul(0x85EB_CA77) >> 24) as f32 / 255.0
    };
    let off = apart(&healed(noisy, true), &healed(noisy, false));
    expect_that!(off, lt(0.008));
    let dark = |x: f32, _: f32| if x < 175.0 { 0.001 } else { 0.004 };
    let light = healed(dark, true).pixels[(100 * 360 + 130) * 3];
    expect_that!(light, near(0.001, 1e-5));
}

/// A spot is looked for in the rendered picture by the way back from where its pixels come from.
#[rstest]
fn a_frame_is_followed_both_ways(
    #[values(0.0, 7.0, -20.0)] angle: f32,
    #[values([0.0, 0.0], [0.4, -0.3])] lean: [f32; 2],
    #[values(None, Some([0.1, 0.2, 0.6, 0.5]))] crop: Option<[f32; 4]>,
    #[values(None, Some(90))] longest: Option<usize>,
) {
    let mut p = DevelopParams::default();
    (p.frame.angle, p.frame.vertical, p.frame.horizontal) = (angle, lean[0], lean[1]);
    p.frame.crop = crop;
    let frame = Frame::new(&photo(false), &p.frame, longest);
    let (w, h) = (frame.size.0 as f64, frame.size.1 as f64);
    for at in [[0.5, 0.5], [w / 3.0, h / 4.0], [w - 0.5, h / 2.0], [w, h]] {
        let there = frame.upright(at[0], at[1]);
        let back = frame.rendered([0, 1].map(|k| there[k] * frame.upright[k]));
        assert!(
            (0..2).all(|k| (back[k] - at[k]).abs() < 1e-6),
            "{at:?} {back:?}"
        );
    }
}

/// Turned, leaning, cropped and small, a tile is that part of the whole, spots and all.
#[rstest]
#[case::plain(0.0, 0.0, None, None)]
#[case::turned(7.0, 0.3, Some([0.1, 0.1, 0.7, 0.8]), None)]
#[case::small(-20.0, -0.2, None, Some(200))]
fn a_tile_has_the_spots_of_the_whole(
    #[case] angle: f32,
    #[case] vertical: f32,
    #[case] crop: Option<[f32; 4]>,
    #[case] longest: Option<usize>,
    #[values(1, 6)] orientation: u16,
    #[values(false, true)] tight: bool,
) {
    let turned = |[x, y]: [f32; 2]| match orientation {
        6 => [1.0 - y, x],
        _ => [x, y],
    };
    let spot = Spot {
        at: turned(spot().at),
        from: turned(spot().from),
        ..spot()
    };
    let mut p = with(vec![spot]);
    p.frame.angle = angle;
    p.frame.vertical = vertical;
    p.frame.crop = crop;
    p.frame.orientation = Some(orientation);
    let raw = photo(true);
    // The whole is made with room to keep all of the sensor, which hides what is not asked for.
    let (roomy, mut editor) = (Editor::new(&raw), Editor::new(&raw));
    if tight {
        editor.set_cache_limit(0);
    }
    let render = |editor: &Editor<&Raw>, region| {
        let view = View {
            longest,
            region,
            ..View::full()
        };
        editor.render(&p, &view, &quiet()).unwrap()
    };
    let whole = render(&roomy, None);
    let plain = DevelopParams {
        spots: vec![],
        ..p.clone()
    };
    let view = View {
        longest,
        ..View::full()
    };
    let without = roomy.render(&plain, &view, &quiet()).unwrap();
    assert_that!(apart(&whole, &without), gt(0.02));
    let (w, h) = (whole.width, whole.height);
    for (x, y) in [(0, 0), (w / 2, 0), (0, h / 2), (w / 2, h / 2)] {
        let part = render(&editor, Some((x, y, w / 2, h / 2)));
        let same = (0..h / 2).all(|j| {
            let own = &part.pixels[j * (w / 2) * 3..][..w / 2 * 3];
            let of = &whole.pixels[((y + j) * w + x) * 3..][..w / 2 * 3];
            own.iter().zip(of).all(|(a, b)| (a - b).abs() < 2e-5)
        });
        assert_that!(same, eq(true), "tile at {x}, {y}");
    }
}

/// A small picture's spot is the large one's made small.
#[gtest]
fn a_preview_shows_the_spot_as_the_whole_does() {
    let raw = photo(true);
    let editor = Editor::new(&raw);
    let p = with(vec![Spot {
        blend: false,
        ..spot()
    }]);
    let whole = editor.render_linear(&p, &View::full(), &quiet()).unwrap();
    let small = editor.render_linear(&p, &View::fit(120), &quiet()).unwrap();
    let mean = |x: usize, y: usize, c: usize| {
        let of = (0..9).map(|i| whole.pixels[((y * 3 + i / 3) * 360 + x * 3 + i % 3) * 3 + c]);
        of.sum::<f32>() / 9.0
    };
    let made_small = RgbF32 {
        pixels: (0..small.pixels.len())
            .map(|i| mean(i / 3 % 120, i / 360, i % 3))
            .collect(),
        ..small.clone()
    };
    expect_that!(apart(&small, &made_small), lt(0.03));
}

/// A hard-edged copy is of all the pixels whose middles are in the spot and no other, wherever
/// between pixels its own is.
#[rstest]
#[case([130.0, 100.0], 22.0)]
#[case([150.4, 118.6], 100.0)]
#[case([130.52, 100.52], 5.5)]
#[case([130.02, 99.98], 5.52)]
#[case([130.5, 100.5], 3.01)]
fn a_copy_fills_its_circle(
    #[case] at: [f32; 2],
    #[case] radius: f32,
    // The sensor's pixels to one of the picture's.
    #[values(1, 3)] small: usize,
) {
    let raw = photo(true);
    let editor = Editor::new(&raw);
    let (w, h) = (360 / small, 240 / small);
    let by = small as f32;
    let render = |spots| {
        let made = editor.render(&with(spots), &View::fit(w), &quiet());
        made.unwrap().pixels
    };
    let plain = render(vec![]);
    let got = render(vec![Spot {
        at: [at[0] / SIZE[0], at[1] / SIZE[1]],
        from: [(at[0] + 90.0) / SIZE[0], (at[1] + 15.0) / SIZE[1]],
        radius: radius / SIZE[0],
        blend: false,
        feather: 0.0,
        ..Spot::default()
    }]);
    for i in 0..w * h {
        let (x, y) = (i % w, i / w);
        let out = ((x as f32 + 0.5) * by - at[0]).hypot((y as f32 + 0.5) * by - at[1]);
        let of = match out < radius {
            true => i + 15 / small * w + 90 / small,
            false => i,
        };
        for c in 0..3 {
            let (got, want) = (got[i * 3 + c], plain[of * 3 + c]);
            assert!((got - want).abs() < 1e-6, "{x} {y}: {got} {want}");
        }
    }
}

/// What a hard-edged copy shows is the picture there, to the pixel, and nothing off the picture is.
#[gtest]
fn a_copy_is_exact_and_ends_at_the_picture() {
    let raw = photo(true);
    let editor = Editor::new(&raw);
    let render = |p: &DevelopParams| editor.render(p, &View::full(), &quiet()).unwrap();
    let plain = render(&with(vec![]));
    let copy = Spot {
        blend: false,
        feather: 0.0,
        ..spot()
    };
    let got = render(&with(vec![copy.clone()]));
    let at = |p: &RgbF32, x: usize, y: usize| p.pixels[(y * 360 + x) * 3..][..3].to_vec();
    for (x, y) in [(130, 100), (120, 95), (140, 110)] {
        expect_that!(at(&got, x, y), eq(&at(&plain, x + 90, y + 50)));
    }
    expect_that!(at(&got, 130, 124), eq(&at(&plain, 130, 124)));
    // Its part starts past the left edge: that side of the spot stays.
    let edge = Spot {
        from: [0.0, 0.5],
        ..copy
    };
    let got = render(&with(vec![edge]));
    expect_that!(at(&got, 115, 100), eq(&at(&plain, 115, 100)));
    expect_that!(at(&got, 135, 100), eq(&at(&plain, 5, 120)));
}

#[gtest]
fn spots_off_the_picture_or_of_no_size_are_refused() {
    let fine = |change: &dyn Fn(&mut Spot)| {
        let mut s = spot();
        change(&mut s);
        with(vec![s]).check().is_ok()
    };
    expect_that!(fine(&|_| ()), eq(true));
    expect_that!(fine(&|s| s.at = [1.1, 0.5]), eq(false));
    expect_that!(fine(&|s| s.from = [0.5, -0.1]), eq(false));
    expect_that!(fine(&|s| s.radius = 0.0), eq(false));
    expect_that!(fine(&|s| s.radius = 0.6), eq(false));
    expect_that!(fine(&|s| s.feather = f32::NAN), eq(false));
    // Edits without any say nothing of them, as before there were.
    expect_that!(with(vec![]).to_json().contains("spots"), eq(false));
    let p = with(vec![spot()]);
    expect_that!(DevelopParams::from_json(&p.to_json()), ok(eq(&p)));
}
