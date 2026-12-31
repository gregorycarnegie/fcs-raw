//! The editor as a whole, on made-up sensors.

use super::*;
use crate::develop::color;
use crate::develop::tests::raw;
use crate::{Cfa, HueSatMap};
use googletest::prelude::*;
use rstest::rstest;
use std::sync::atomic::AtomicUsize;

pub(super) const RGGB: [u8; 4] = [0, 1, 1, 2];

/// A 12-bit-like sensor of `w` x `h` whose light at a place is `scene`'s, by channel, 1 its
/// white.
pub(super) fn sensor(
    cfa: Option<Cfa>,
    w: usize,
    h: usize,
    scene: impl Fn(f32, f32) -> [f32; 3],
) -> Raw {
    let level = |x: usize, y: usize| {
        let light = scene(x as f32 + 0.5, y as f32 + 0.5);
        let v = light[usize::from(cfa.map_or(0, |cfa| cfa.at(y, x)))];
        (100.0 + v * 4000.0).round().clamp(0.0, 4100.0) as u16
    };
    let data = (0..w * h).map(|i| level(i % w, i / w)).collect();
    let mut raw = raw(1, None, data, w, h);
    raw.cfa = cfa;
    raw.black.levels = vec![100.0];
    raw.white = [4100.0; 3];
    raw.neutral = [0.5, 1.0, 0.7];
    raw.xyz_to_cam =
        color::xyz_to_cam_for(&[[1.6, -0.5, -0.1], [-0.2, 1.5, -0.3], [0.0, -0.5, 1.5]]);
    raw.exposure = 0.3;
    raw.tone_curve = Some(crate::develop::DEFAULT_TONE_CURVE.to_vec());
    raw
}

pub(super) fn x_trans() -> Cfa {
    let rows = [1, 1, 0, 1, 1, 2, 1, 1, 2, 1, 1, 0, 2, 0, 1, 0, 2, 1];
    let more = [1, 1, 2, 1, 1, 0, 1, 1, 0, 1, 1, 2, 0, 2, 1, 2, 0, 1];
    Cfa::new(6, 6, &[rows, more].concat()).unwrap()
}

/// Smooth light with an edge, a bright spot that clips, and some colour.
pub(super) fn scene(x: f32, y: f32) -> [f32; 3] {
    let wave = 0.25 + 0.2 * (x / 17.0).sin() * (y / 23.0).cos();
    let edge = if x > 70.0 && y > 40.0 { 2.2 } else { 1.0 };
    let spot = 3.0 * (-((x - 40.0).powi(2) + (y - 60.0).powi(2)) / 90.0).exp();
    [
        0.5 * (wave * edge + spot),
        wave * edge * 0.9 + spot,
        0.7 * (wave + spot),
    ]
}

/// How far two pictures are apart at most.
pub(super) fn apart(a: &RgbF32, b: &RgbF32) -> f32 {
    assert_that!((a.width, a.height), eq((b.width, b.height)));
    let each = a.pixels.iter().zip(&b.pixels).map(|(a, b)| (a - b).abs());
    each.fold(0.0, f32::max)
}

pub(super) fn quiet() -> Control<'static> {
    Control::default()
}

/// Settings that use every stage.
pub(super) fn everything() -> DevelopParams {
    let mut p = DevelopParams {
        exposure: 0.4,
        white_balance: WhiteBalance::Temperature {
            kelvin: 4300.0,
            tint: 5.0,
        },
        ..DevelopParams::default()
    };
    p.sensor.hot_pixels = true;
    p.sensor.green_balance = true;
    p.sensor.highlights = Highlights::Spatial;
    p.optics.barrel = 0.2;
    p.optics.red_blue_scale = [1.0, -1.0];
    p.optics.corners = 0.5;
    p.optics.defringe = 0.5;
    p.detail.luminance_noise = 0.3;
    p.detail.color_noise = 0.5;
    p.detail.color_filter = true;
    p.detail.capture.amount = 0.7;
    p.detail.output.amount = 0.5;
    p.tone = ToneParams {
        contrast: 0.2,
        highlights: -0.5,
        shadows: 0.5,
        whites: 0.1,
        blacks: -0.1,
        texture: 0.2,
        clarity: 0.3,
        dehaze: 0.2,
    };
    p.curves.parametric.darks = 0.3;
    p.curves.channels[2] = Curve(vec![[0.0, 0.05], [0.5, 0.5], [1.0, 0.95]]);
    p.color.vibrance = 0.3;
    p.color.mixer[1].saturation = 0.3;
    p.color.grading.shadows = Tint {
        hue: 250.0,
        saturation: 0.2,
        luminance: 0.1,
    };
    p.frame.angle = 3.0;
    p.frame.vertical = 0.1;
    p.local.push(LocalEdit {
        mask: Mask {
            shapes: vec![Shape {
                join: Join::Add,
                kind: Kind::Radial {
                    centre: [0.4, 0.5],
                    radii: [0.3, 0.3],
                    angle: 20.0,
                    feather: 0.5,
                },
            }],
            luminance: Some(LuminanceRange {
                least: 0.2,
                most: 0.9,
                feather: 0.2,
            }),
            ..Mask::default()
        },
        exposure: 0.7,
        warmth: 0.5,
        ..LocalEdit::default()
    });
    p
}

#[test]
fn default_settings_give_what_develop_gives() {
    for cfa in [Some(Cfa::bayer(RGGB)), Some(x_trans()), None] {
        for recover in [false, true] {
            let mut raw = sensor(cfa, 96, 90, scene);
            raw.recover_highlights = recover;
            raw.exposure = 0.7;
            raw.look_table = Some(HueSatMap {
                divisions: [2, 2, 1],
                srgb_value: false,
                entries: vec![[4.0, 1.1, 0.98]; 4],
            });
            let mut params = DevelopParams::default();
            if recover {
                params.sensor.highlights = Highlights::Pixel;
            }
            let own = Editor::new(&raw)
                .render_rgb16(&params, &View::full(), &quiet())
                .unwrap();
            let want = raw.develop16().unwrap();
            // `develop` looks its colours up between points of a lattice, and clips as it
            // demosaics; the editor after. An 8-bit level or two at an edge.
            let off: Vec<i32> = own
                .pixels
                .iter()
                .zip(&want.pixels)
                .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
                .collect();
            let mean = off.iter().sum::<i32>() as f32 / off.len() as f32;
            assert_that!(mean, lt(120.0), "{:?} {recover}", cfa.map(|c| c.size()));
        }
    }
}

#[test]
fn a_saved_edit_gives_the_same_pixels_and_leaves_the_source_alone() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 160, 120, scene);
    let before = raw.data.clone();
    let editor = Editor::new(&raw);
    let (one, two) = (
        everything(),
        DevelopParams {
            exposure: -0.5,
            ..DevelopParams::default()
        },
    );
    let render =
        |e: &Editor<&Raw>, p: &DevelopParams| e.render(p, &View::full(), &quiet()).unwrap();
    let first = render(&editor, &one);
    let second = render(&editor, &two);
    assert_that!(first, not(eq(&second)));
    // Through the file and another editor, and through this one's caches.
    let saved = DevelopParams::from_json(&one.to_json()).unwrap();
    assert_that!(render(&Editor::new(&raw), &saved), eq(&first));
    assert_that!(render(&editor, &one), eq(&first));
    assert_that!(render(&editor, &two), eq(&second));
    assert_that!(raw.data, eq(&before));
}

#[test]
fn light_above_white_and_colours_outside_the_space_are_kept() {
    // A floating-point file's ramp to four times white, then below black.
    let mut linear = raw(3, None, vec![0; 64 * 3], 64, 1);
    linear.floats = Some(
        (0..64 * 3)
            .map(|i| (i / 3) as f32 * 1000.0 / 16.0 - 100.0)
            .collect(),
    );
    let light = linear.render_linear(ColorSpace::LinearSrgb).unwrap();
    for (x, p) in light.pixels.as_chunks::<3>().0.iter().enumerate() {
        assert_that!(p[1], near(x as f32 / 16.0 - 0.1, 1e-3));
    }
    // Exposure and white balance too: twice the light, and red against blue.
    let mut params = DevelopParams {
        exposure: 1.0,
        ..DevelopParams::default()
    };
    params.white_balance = WhiteBalance::Neutral([0.5, 1.0, 1.0]);
    let editor = Editor::new(&linear);
    let more = editor
        .render_linear(&params, &View::full(), &quiet())
        .unwrap();
    let last = &more.pixels[63 * 3..];
    assert_that!(last[0], near(2.0 * 2.0 * 3.8375, 0.01));
    assert_that!(last[2], near(2.0 * 3.8375, 0.01));

    // A pure green of a wide sensor is a negative red in sRGB.
    let mut wide = raw(3, None, vec![0, 800, 0], 1, 1);
    wide.xyz_to_cam =
        color::xyz_to_cam_for(&[[1.6, -0.6, 0.0], [-0.2, 1.4, -0.2], [0.0, -0.4, 1.4]]);
    let green = wide.render_linear(ColorSpace::LinearSrgb).unwrap().pixels;
    assert_that!(green[0], lt(-0.3));
    assert_that!(green[2], lt(-0.2));
    // In a space that holds it, it is not, and it comes back the same.
    let aces = wide.render_linear(ColorSpace::Aces2065_1).unwrap();
    let back = aces.into_space(ColorSpace::LinearSrgb).pixels;
    for (a, b) in back.iter().zip(&green) {
        assert_that!(*a, near(*b, 2e-4));
    }
}

#[test]
fn samples_that_are_no_numbers_do_not_spread() {
    let mut linear = raw(3, None, vec![0; 9 * 3], 3, 3);
    linear.xyz_to_cam = color::xyz_to_cam_for(&color::IDENTITY);
    let mut floats = vec![500.0f32; 27];
    (floats[12], floats[13], floats[14]) = (f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
    linear.floats = Some(floats);
    let light = linear.render_linear(ColorSpace::LinearSrgb).unwrap().pixels;
    assert_that!(light.iter().all(|v| v.is_finite()), eq(true));
    // To what a matrix of floats keeps beside the infinite one.
    assert_that!(light[12], near(0.0, 0.1));
    assert_that!(light[13], near(65536.0, 1.0));
    let plain = [&light[..12], &light[15..]].concat();
    assert_that!(plain, each(near(0.5, 1e-3)));
    let finished = Editor::new(&linear)
        .render(&everything(), &View::full(), &quiet())
        .unwrap();
    assert_that!(finished.pixels.iter().all(|v| v.is_finite()), eq(true));
}

#[rstest]
#[case::bayer(Some(Cfa::bayer(RGGB)), None)]
#[case::x_trans(Some(x_trans()), None)]
#[case::grey(None, None)]
#[case::small(Some(Cfa::bayer(RGGB)), Some(150))]
#[case::small_x_trans(Some(x_trans()), Some(100))]
fn a_region_is_that_part_of_the_whole(#[case] cfa: Option<Cfa>, #[case] longest: Option<usize>) {
    // More than one tile each way.
    let raw = sensor(cfa, 700, 430, |x, y| scene(x / 4.0, y / 4.0));
    for mut params in [DevelopParams::default(), everything()] {
        for demosaic in [Demosaic::Fast, Demosaic::DetailThreePass] {
            params.sensor.demosaic = demosaic;
            let view = View {
                longest,
                ..View::full()
            };
            let whole = Editor::new(&raw).render(&params, &view, &quiet()).unwrap();
            // Without room to keep anything, strip by strip.
            let mut tight = Editor::new(&raw);
            tight.set_cache_limit(0);
            assert_that!(
                apart(&tight.render(&params, &view, &quiet()).unwrap(), &whole),
                lt(2e-5)
            );
            assert_that!(tight.cached(), eq(0));
            let (w, h) = (whole.width, whole.height);
            for (x, y, rw, rh) in [
                (0, 0, w / 2, h / 2),
                (w / 3, h / 3, w / 3, h / 2),
                (w - 9, h - 7, 9, 7),
            ] {
                let part = tight
                    .render(&params, &view.region((x, y, rw, rh)), &quiet())
                    .unwrap();
                let want = RgbF32 {
                    width: rw,
                    height: rh,
                    pixels: (y..y + rh)
                        .flat_map(|y| &whole.pixels[(y * w + x) * 3..][..rw * 3])
                        .copied()
                        .collect(),
                    space: whole.space,
                };
                assert_that!(apart(&part, &want), lt(2e-5));
            }
        }
    }
}

#[test]
fn small_pictures_look_like_the_whole() {
    // Without the spot, whose clipping is another at another size.
    let light = |x: f32, y: f32| scene(x / 8.0 + 60.0, y / 8.0 - 30.0).map(|v| v * 0.7);
    for cfa in [Some(Cfa::bayer(RGGB)), Some(x_trans()), None] {
        let raw = sensor(cfa, 720, 480, light);
        let editor = Editor::new(&raw);
        let mut params = DevelopParams::default();
        params.tone.shadows = 0.5;
        params.tone.clarity = 0.3;
        let whole = editor.render(&params, &View::full(), &quiet()).unwrap();
        let small = editor.render(&params, &View::fit(120), &quiet()).unwrap();
        assert_that!((small.width, small.height), eq((120, 80)));
        let mut off = 0.0;
        for y in 0..80 {
            for x in 0..120 {
                for c in 0..3 {
                    let cell = (0..36)
                        .map(|i| whole.pixels[((y * 6 + i / 6) * 720 + x * 6 + i % 6) * 3 + c]);
                    let mean = cell.sum::<f32>() / 36.0;
                    off += (small.pixels[(y * 120 + x) * 3 + c] - mean).abs();
                }
            }
        }
        assert_that!(off / (120.0 * 80.0 * 3.0), lt(0.008));
    }
}

#[rstest]
#[case(1, [0, 1, 2, 3, 4, 5])]
#[case(3, [5, 4, 3, 2, 1, 0])]
#[case(6, [3, 0, 4, 1, 5, 2])]
#[case(8, [2, 5, 1, 4, 0, 3])]
fn pictures_come_out_upright(#[case] orientation: u16, #[case] order: [usize; 6]) {
    // Three across and two down, each its own grey.
    let data: Vec<u16> = (0..6).map(|i| 100 * (i as u16 + 1)).collect();
    let mut raw = raw(1, None, data, 3, 2);
    raw.orientation = orientation;
    let out = Editor::new(&raw)
        .render(&DevelopParams::default(), &View::full(), &quiet())
        .unwrap();
    assert_that!(out.width, eq(if orientation > 4 { 2 } else { 3 }));
    let got: Vec<usize> = out
        .pixels
        .chunks(3)
        .map(|p| (p[0] * 10.0).round() as usize - 1)
        .collect();
    assert_that!(got, eq(&order));
}

/// A picture can be a few pixels, and what looks around each still has to work.
#[rstest]
#[case::bayer(Some(Cfa::new(2, 2, &RGGB).unwrap()))]
#[case::x_trans(Some(x_trans()))]
#[case::grey(None)]
#[gtest]
fn the_smallest_pictures_render_with_every_setting(#[case] cfa: Option<Cfa>) {
    for (w, h) in [
        (1, 1),
        (1, 2),
        (2, 1),
        (2, 2),
        (3, 2),
        (1, 9),
        (5, 5),
        (7, 3),
    ] {
        let raw = sensor(cfa, w, h, scene);
        for params in [DevelopParams::default(), everything()] {
            let got = Editor::new(&raw).render_linear(&params, &View::full(), &quiet());
            // Turning or mending may leave nothing of one, which is said.
            if let Ok(got) = got {
                expect_true!(got.pixels.iter().all(|v| v.is_finite()), "{w}x{h}");
            }
        }
        let mut hazy = DevelopParams::default();
        hazy.tone.dehaze = 0.5;
        hazy.tone.shadows = 0.5;
        let got = Editor::new(&raw).render_linear(&hazy, &View::full(), &quiet());
        expect_that!(got.map(|p| (p.width, p.height)), ok(eq((w, h))));
    }
}

#[test]
fn settings_change_only_the_stages_after_them() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 160, 120, scene);
    let editor = Editor::new(&raw);
    let blocks =
        || -> Vec<*const Block> { editor.kept().iter().map(|(_, b)| Arc::as_ptr(b)).collect() };
    let mut params = DevelopParams::default();
    params.optics.barrel = 0.1;
    let mut render = |change: &dyn Fn(&mut DevelopParams)| {
        change(&mut params);
        editor.render(&params, &View::full(), &quiet()).unwrap();
        blocks()
    };
    let first = render(&|_| ());
    assert_that!(first.len(), eq(2));
    let same = |a: &[*const Block]| a.iter().all(|b| first.contains(b));
    // Colour is made of what is kept.
    let next = render(&|p| {
        p.exposure = 1.0;
        p.white_balance = WhiteBalance::Neutral([0.6, 1.0, 0.6]);
        p.sensor.highlights = Highlights::Pixel;
        p.detail.output.amount = 1.0;
    });
    assert_that!(same(&next), eq(true));
    // A crop is another place, of the same camera colour.
    let next = render(&|p| p.frame.crop = Some([0.1, 0.1, 0.5, 0.5]));
    assert_that!(next.len(), eq(3));
    assert_that!(next.iter().filter(|b| first.contains(b)).count(), eq(2));
    // A demosaic is another of both.
    let next = render(&|p| p.sensor.demosaic = Demosaic::Detail);
    assert_that!(next.len(), eq(5));
    editor.clear();
    assert_that!(editor.cached(), eq(0));
}

#[test]
fn the_cache_forgets_the_oldest_past_its_limit() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 160, 120, scene);
    let mut editor = Editor::new(&raw);
    let picture = 160 * 120 * 12;
    editor.set_cache_limit(4 * picture);
    for angle in 0..8 {
        let mut params = DevelopParams::default();
        params.frame.angle = angle as f32;
        editor.render(&params, &View::full(), &quiet()).unwrap();
        assert_that!(editor.cached(), le(4 * picture));
    }
    assert_that!(editor.cached(), gt(2 * picture));
}

#[test]
fn renders_stop_when_asked_or_when_a_newer_one_wins() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 160, 120, scene);
    let editor = Editor::new(&raw);
    let params = DevelopParams::default();
    let stopped = |control: Control| {
        let result = editor.render(&params, &View::full(), &control);
        matches!(result, Err(Error::Cancelled(_)))
    };
    let old = editor.ticket();
    let new = editor.ticket();
    assert_that!(stopped(Control::default().ticket(old)), eq(true));
    assert_that!(stopped(Control::default().ticket(new)), eq(false));
    let ended = |control: Control| matches!(editor.check(&control), Err(Error::Cancelled(_)));
    assert_that!(ended(Control::default().ticket(old)), eq(true));
    assert_that!(ended(Control::default().ticket(new)), eq(false));
    assert_that!(ended(Control::default().cancel(&true.into())), eq(true));
    // One that begins and is then overtaken, and one told to stop halfway.
    editor.clear();
    let late = editor.ticket();
    let overtake = |_: f32| {
        editor.ticket();
    };
    assert_that!(
        stopped(Control::default().ticket(late).progress(&overtake)),
        eq(true)
    );
    editor.clear();
    let cancel = AtomicBool::new(false);
    let halfway = |done: f32| cancel.store(done > 0.3, Ordering::Relaxed);
    assert_that!(
        stopped(Control::default().cancel(&cancel).progress(&halfway)),
        eq(true)
    );
}

/// Other languages have it as a number.
#[gtest]
fn a_ticket_is_a_number_and_back() {
    let raw = sensor(None, 16, 16, scene);
    let editor = Editor::new(&raw);
    let numbers = [(); 2].map(|()| u64::from(editor.ticket()));
    expect_that!(numbers, eq([1, 2]));
    expect_that!(numbers.map(|n| u64::from(Ticket::from(n))), eq(numbers));
}

/// Of three renders the second waits while the first is made, and by its turn there is a third.
#[test]
fn an_overtaken_render_does_not_begin() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 160, 120, scene);
    let editor = Editor::new(&raw);
    let render = |ticket, progress: &(dyn Fn(f32) + Sync)| {
        let control = Control::default().ticket(ticket).progress(progress);
        editor.render(&DevelopParams::default(), &View::full(), &control)
    };
    let cancelled = |r: crate::Result<RgbF32>| matches!(r, Err(Error::Cancelled(_)));
    let [first, second] = [(); 2].map(|()| std::sync::Barrier::new(2));
    let (begun, met) = (AtomicBool::new(false), std::sync::Once::new());
    std::thread::scope(|s| {
        let ticket = editor.ticket();
        let hold = |_: f32| {
            met.call_once(|| {
                first.wait();
                second.wait();
            });
        };
        let a = s.spawn(move || render(ticket, &hold));
        first.wait();
        let ticket = editor.ticket();
        let tell = |_: f32| begun.store(true, Ordering::Relaxed);
        let b = s.spawn(move || render(ticket, &tell));
        // Time for it to begin, if it would.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let last = editor.ticket();
        second.wait();
        assert!(cancelled(a.join().unwrap()));
        assert!(cancelled(b.join().unwrap()));
        assert!(!begun.load(Ordering::Relaxed));
        assert!(render(last, &|_| ()).is_ok());
    });
}

/// A thread that waits for its part of a picture takes up another tile, and must not wait for itself.
#[test]
fn tiles_rendered_by_rayons_threads_end() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 240, 180, scene);
    let mut params = DevelopParams::default();
    params.tone.shadows = 0.4;
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..12 {
            let editor = Editor::new(&raw);
            let tiles = (0..48usize).into_par_iter();
            tiles.for_each(|i| {
                let view = View::full().region((i % 8 * 24, i / 8 * 24, 24, 24));
                let control = Control::default().ticket(Ticket(0));
                editor.render(&params, &view, &control).unwrap();
            });
        }
        tell.send(())
    });
    let ended = told.recv_timeout(std::time::Duration::from_secs(60));
    assert!(ended.is_ok(), "they wait for each other");
}

#[test]
fn progress_only_rises_and_ends_at_one() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 160, 120, scene);
    let heard = Mutex::new(Vec::new());
    let count = AtomicUsize::new(0);
    let tell = |v: f32| {
        count.fetch_add(1, Ordering::Relaxed);
        heard.lock().unwrap().push(v);
    };
    let control = Control::default().progress(&tell);
    Editor::new(&raw)
        .render(&everything(), &View::full(), &control)
        .unwrap();
    let heard = heard.into_inner().unwrap();
    assert_that!(heard.len(), gt(3));
    assert_that!(heard.is_sorted(), eq(true));
    assert_that!(heard.last(), some(eq(&1.0)));
}

#[test]
fn unusable_settings_and_regions_are_refused() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 32, 24, scene);
    let editor = Editor::new(&raw);
    let try_with = |params: &DevelopParams, view: &View| editor.render(params, view, &quiet());
    let plain = DevelopParams::default();
    for region in [(0, 0, 0, 5), (30, 0, 3, 1), (usize::MAX, 0, 2, 1)] {
        assert_that!(
            try_with(&plain, &View::full().region(region)),
            err(anything())
        );
    }
    let bad = DevelopParams {
        exposure: f32::NAN,
        ..plain.clone()
    };
    assert_that!(try_with(&bad, &View::full()), err(anything()));
    let named = DevelopParams {
        profile: Some("Missing".into()),
        ..plain
    };
    assert_that!(try_with(&named, &View::full()), err(anything()));
}

/// How far from the scene's own light a rendering of it is, by root mean square.
fn error_of(raw: &Raw, params: &DevelopParams, light: impl Fn(f32, f32) -> [f32; 3]) -> f32 {
    let editor = Editor::new(raw);
    let got = editor
        .render_linear(params, &View::full(), &quiet())
        .unwrap();
    let (w, h) = (got.width, got.height);
    let mut sum = 0.0;
    for y in 8..h - 8 {
        for x in 8..w - 8 {
            let want = light(x as f32 + 0.5, y as f32 + 0.5);
            sum += (0..3)
                .map(|c| (got.pixels[(y * w + x) * 3 + c] - want[c]).powi(2))
                .sum::<f32>();
        }
    }
    (sum / ((w - 16) * (h - 16) * 3) as f32).sqrt()
}

/// A sensor that takes sRGB as it is.
pub(super) fn plain_sensor(
    cfa: Option<Cfa>,
    w: usize,
    h: usize,
    light: impl Fn(f32, f32) -> [f32; 3],
) -> Raw {
    let mut raw = sensor(cfa, w, h, light);
    (raw.neutral, raw.xyz_to_cam, raw.exposure) = ([1.0; 3], None, 0.0);
    raw
}

/// Unit noise that is the same every time.
pub(super) fn noise(i: usize) -> f32 {
    let mut s = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut next = || {
        s = (s ^ (s >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        s = (s ^ (s >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB) ^ (s >> 31);
        (s >> 40) as f32 / (1u64 << 24) as f32
    };
    (0..12).map(|_| next()).sum::<f32>() - 6.0
}

#[test]
fn slower_demosaics_keep_more_detail() {
    // Rings that grow finer, the same in all colours but for their strength.
    let rings = |x: f32, y: f32| {
        let r2 = (x - 10.0).powi(2) + (y - 10.0).powi(2);
        let v = 0.4 + 0.25 * (r2 / 90.0).cos();
        [v, 0.9 * v, 0.7 * v + 0.05]
    };
    for (cfa, limit) in [(Cfa::bayer(RGGB), 0.8), (x_trans(), 0.9)] {
        let raw = plain_sensor(Some(cfa), 144, 144, rings);
        let by = |demosaic| {
            let mut params = DevelopParams::default();
            params.sensor.demosaic = demosaic;
            error_of(&raw, &params, rings)
        };
        let (fast, detail, more) = (
            by(Demosaic::Fast),
            by(Demosaic::Detail),
            by(Demosaic::DetailThreePass),
        );
        assert_that!(
            detail,
            lt(limit * fast),
            "{:?}: {fast} {detail} {more}",
            cfa.size()
        );
        assert_that!(
            more,
            le(1.05 * detail),
            "{:?}: {fast} {detail} {more}",
            cfa.size()
        );
    }
}

#[test]
fn noise_goes_and_edges_stay() {
    let light = |x: f32, _: f32| if x < 72.0 { [0.05; 3] } else { [0.4; 3] };
    for cfa in [Some(Cfa::bayer(RGGB)), Some(x_trans())] {
        let mut raw = plain_sensor(cfa, 144, 144, light);
        let (scale, offset) = (1e-3f32, 1e-5f32);
        for (i, v) in raw.data.iter_mut().enumerate() {
            let own = (f32::from(*v) - 100.0) / 4000.0;
            let own = own + (scale * own + offset).sqrt() * noise(i);
            *v = (100.0 + own * 4000.0).round().max(0.0) as u16;
        }
        // Found from the picture itself, near enough.
        let [found, _, _] = super::noise::of(&raw);
        assert_that!(found[0] * 0.4 + found[1], near(scale * 0.4 + offset, 2e-4));
        raw.noise = Some([[scale, offset]; 3]);
        let clean = error_of(
            &plain_sensor(cfa, 144, 144, light),
            &DevelopParams::default(),
            light,
        );
        let mut params = DevelopParams::default();
        let noisy = error_of(&raw, &params, light);
        params.detail.luminance_noise = 1.0;
        params.detail.color_noise = 1.0;
        let quiet = error_of(&raw, &params, light);
        // Beside what the demosaic misses at the edge without any.
        let more = |error: f32| (error * error - clean * clean).max(0.0).sqrt();
        assert_that!(
            more(quiet),
            lt(0.4 * more(noisy)),
            "{clean} {noisy} {quiet}"
        );
    }
}

#[test]
fn quiet_darks_keep_their_colour() {
    let light = |_: f32, _: f32| [0.004, 0.003, 0.002];
    let mut raw = plain_sensor(Some(Cfa::bayer(RGGB)), 144, 144, light);
    raw.neutral = [0.4, 1.0, 0.6];
    let (scale, offset) = (1e-3f32, 1e-5f32);
    for (i, v) in raw.data.iter_mut().enumerate() {
        let own = (f32::from(*v) - 100.0) / 4000.0;
        let own = own + (scale * own + offset).sqrt() * noise(i);
        *v = (100.0 + own * 4000.0).round().max(0.0) as u16;
    }
    raw.noise = Some([[scale, offset]; 3]);
    let mean = |amount: f32| -> [f32; 3] {
        let mut params = DevelopParams::default();
        params.detail.color_noise = amount;
        params.detail.luminance_noise = amount;
        let editor = Editor::new(&raw);
        let out = editor
            .render_linear(&params, &View::full(), &quiet())
            .unwrap();
        let of = |c: usize| out.pixels.iter().skip(c).step_by(3).sum::<f32>() / (144.0 * 144.0);
        [of(0), of(1), of(2)]
    };
    let (noisy, quiet) = (mean(0.0), mean(1.0));
    for c in 0..3 {
        assert_that!(quiet[c], near(noisy[c], 0.03 * noisy[c]));
    }
}

/// What an editor keeps of one picture must never be taken for another's: every space's 8-bit
/// levels, regions beside each other, and the guide of a sensor that has been mended since.
#[test]
fn what_is_kept_is_only_used_for_its_own() {
    let mut raw = plain_sensor(Some(Cfa::bayer(RGGB)), 300, 200, |x, y| {
        scene(x / 4.0, y / 4.0)
    });
    for i in (150..raw.data.len()).step_by(4 * 300 + 8) {
        raw.data[i] = 4095;
    }
    let mut params = DevelopParams::default();
    params.tone.shadows = 0.8;
    for space in [
        ColorSpace::Srgb,
        ColorSpace::DisplayP3,
        ColorSpace::AdobeRgb,
        ColorSpace::LinearProPhoto,
    ] {
        let editor = Editor::new(&raw);
        let view = View::fit(60).space(space);
        let eight = editor.render_rgb8(&params, &view, &quiet()).unwrap();
        let float = editor.render(&params, &view, &quiet()).unwrap();
        for (a, b) in eight.pixels.iter().zip(&float.pixels) {
            assert_that!(
                f32::from(*a),
                near(space.encode(b.clamp(0.0, 1.0)) * 255.0, 0.6)
            );
        }
    }

    // Room for the regions, not for the whole.
    let mut editor = Editor::new(&raw);
    editor.set_cache_limit(400_000);
    for mended in [false, true] {
        params.sensor.hot_pixels = mended;
        for (x, y) in [(20, 20), (60, 20), (20, 60), (0, 0), (150, 90)] {
            let view = View::full().region((x, y, 60, 50));
            let got = editor.render(&params, &view, &quiet()).unwrap();
            let want = Editor::new(&raw).render(&params, &view, &quiet()).unwrap();
            assert_that!(apart(&got, &want), lt(2e-5));
        }
    }
}

#[test]
fn hot_pixels_go_and_points_of_light_stay() {
    let mut raw = plain_sensor(Some(Cfa::bayer(RGGB)), 64, 64, |x, y| {
        let star = 0.8 * (-((x - 40.5).powi(2) + (y - 20.5).powi(2)) / 2.0).exp();
        [0.1 + star; 3]
    });
    raw.data[30 * 64 + 21] = 4000;
    raw.data[45 * 64 + 50] = 0;
    let mut params = DevelopParams::default();
    let at = |params: &DevelopParams, x: usize, y: usize| {
        let out = Editor::new(&raw)
            .render_linear(params, &View::full(), &quiet())
            .unwrap();
        out.pixels[(y * 64 + x) * 3 + 1]
    };
    let star = at(&params, 40, 20);
    assert_that!(at(&params, 21, 30), gt(0.5));
    params.sensor.hot_pixels = true;
    assert_that!(at(&params, 21, 30), near(0.1, 0.01));
    assert_that!(at(&params, 50, 45), near(0.1, 0.01));
    assert_that!(at(&params, 40, 20), eq(star));
}

#[test]
fn uneven_greens_are_evened() {
    let mut raw = plain_sensor(Some(Cfa::bayer(RGGB)), 64, 64, |_, _| [0.3; 3]);
    for y in (1..64).step_by(2) {
        for x in (0..64).step_by(2) {
            raw.data[y * 64 + x] = 100 + 1260;
        }
    }
    let mut params = DevelopParams::default();
    let spread = |params: &DevelopParams| {
        let out = Editor::new(&raw)
            .render_linear(params, &View::full(), &quiet())
            .unwrap();
        let greens = out.pixels.iter().skip(1).step_by(3).copied();
        greens.clone().fold(0.0, f32::max) - greens.fold(1.0, f32::min)
    };
    assert_that!(spread(&params), gt(0.01));
    params.sensor.green_balance = true;
    assert_that!(spread(&params), lt(0.001));
}

#[rstest]
#[case::one([1.6, 0.8, 0.6])]
#[case::two([1.6, 1.4, 0.6])]
#[case::three([1.8, 1.5, 1.3])]
fn clipped_colours_take_after_their_surroundings(#[case] bright: [f32; 3]) {
    // Bright in the middle, by more than the sensor holds, all of one colour.
    let light = move |x: f32, y: f32| {
        let r2 = (x - 64.0).powi(2) + (y - 64.0).powi(2);
        let by = 0.15 + 0.85 * (-r2 / 500.0).exp();
        bright.map(|v| v * by)
    };
    let raw = plain_sensor(Some(Cfa::bayer(RGGB)), 128, 128, light);
    let by = |highlights| {
        let mut params = DevelopParams::default();
        params.sensor.highlights = highlights;
        params.optics = OpticsParams::default();
        error_of(&raw, &params, light)
    };
    let (clip, pixel, spatial) = (
        by(Highlights::Clip),
        by(Highlights::Pixel),
        by(Highlights::Spatial),
    );
    assert_that!(spatial, lt(0.75 * clip), "{clip} {pixel} {spatial}");
    // The way into what clipped is about as smooth as pixel by pixel, which makes up less.
    let roughest = |highlights| {
        let mut params = DevelopParams::default();
        params.sensor.highlights = highlights;
        let editor = Editor::new(&raw);
        let out = editor
            .render_linear(&params, &View::full(), &quiet())
            .unwrap();
        let row = &out.pixels[64 * 128 * 3..][..128 * 3];
        let steps = row.windows(4).map(|p| (p[3] - p[0]).abs());
        steps.fold(0.0, f32::max)
    };
    let (pixel, spatial) = (roughest(Highlights::Pixel), roughest(Highlights::Spatial));
    assert_that!(spatial, le(1.8 * pixel));
}

/// A colour profile file of one D65 matrix, `red` its red over a plain one's, for the camera
/// `camera`, with a tone curve and an exposure offset.
pub(super) fn dcp(red: u32, camera: &str) -> ColorProfile {
    use crate::dng::tests::{Field, build, image_fields};
    let text = |tag, s: &str| Field(tag, 2, s.bytes().chain([0]).map(u32::from).collect());
    let one = 1000;
    let diagonal = [red, one, one].into_iter().enumerate();
    let mut matrix = vec![0; 9];
    diagonal.for_each(|(i, v)| matrix[i * 4] = v);
    let mut fields = image_fields(1, 1, 8, 1, 34892, 1);
    fields.extend([
        text(50708, camera),
        text(50936, "House"),
        Field(
            50721,
            10,
            matrix.into_iter().flat_map(|v| [v, one]).collect(),
        ),
        Field(50778, 3, vec![21]),
        Field(
            50940,
            11,
            [0.0f32, 0.0, 0.5, 0.7, 1.0, 1.0].map(f32::to_bits).to_vec(),
        ),
        Field(51109, 10, vec![1, 2]),
    ]);
    let mut file = build(fields, &[vec![1]], false, true);
    file[2..4].copy_from_slice(b"RC");
    ColorProfile::from_dcp(&file).unwrap()
}

/// The middle of an even grey picture `params` make.
fn middle(editor: &Editor<&Raw>, params: &DevelopParams) -> [f32; 3] {
    let out = editor.render(params, &View::full(), &quiet()).unwrap();
    out.pixels.as_chunks::<3>().0[out.width * (out.height / 2) + out.width / 2]
}

#[gtest]
fn a_given_profile_is_used_and_reported() {
    let mut raw = plain_sensor(Some(Cfa::bayer(RGGB)), 32, 32, |_, _| [0.2, 0.2, 0.2]);
    raw.shot.make = Some("Acme".into());
    raw.shot.model = Some("One".into());
    let mut editor = Editor::new(&raw);
    // Asked for but not given; given but for another camera.
    let mut params = DevelopParams {
        profile: Some("House".into()),
        ..Default::default()
    };
    expect_that!(
        editor.render(&params, &View::full(), &quiet()),
        err(anything())
    );
    expect_that!(
        editor.set_profile(Some(dcp(1000, "Acme Two"))),
        err(anything())
    );
    editor.set_profile(Some(dcp(1000, "Acme One"))).unwrap();
    let used = editor.profile_used(&params).unwrap();
    expect_that!(used.source, eq(crate::ColorSource::Profile));
    expect_that!(used.name.as_deref(), some(eq("House")));
    expect_that!(used.given, eq(true));
    let given = middle(&editor, &params);
    params.rendering = Rendering::Neutral;
    let light = middle(&editor, &params);
    // Half a stop more, and then its curve.
    expect_that!(light[1], near(0.2 * 2f32.sqrt(), 1e-3));
    expect_that!(given[1], gt(1.4 * light[1]));
    // Its matrix is what a change of light goes by.
    let warm = |red| {
        let mut editor = Editor::new(&raw);
        editor.set_profile(Some(dcp(red, "Acme One"))).unwrap();
        let mut params = params.clone();
        params.white_balance = WhiteBalance::Temperature {
            kelvin: 6504.0,
            tint: 0.0,
        };
        middle(&editor, &params)
    };
    let (plain, less) = (warm(1000), warm(900));
    expect_that!(less[0], gt(1.05 * plain[0]));
}

/// The camera's picture style is in a matrix fitted to its preview, and in the tone curve; the
/// calibrated and neutral renderings are the same whatever it was.
#[gtest]
fn calibrated_colour_does_not_depend_on_the_picture_style() {
    let light = |x: f32, _: f32| [0.1 + x / 300.0, 0.2, 0.3 - x / 400.0];
    let styled = |saturation: f32, contrast: f32| {
        let mut raw = plain_sensor(Some(Cfa::bayer(RGGB)), 48, 32, light);
        raw.color_source = crate::ColorSource::Preview;
        raw.shot.make = Some("Canon".into());
        let grey = 1.0 - saturation;
        let fitted = std::array::from_fn(|r| {
            std::array::from_fn(|c| grey / 3.0 + if r == c { saturation } else { 0.0 })
        });
        raw.xyz_to_cam = color::xyz_to_cam_for(&fitted);
        raw.tone_curve = Some(vec![[0.0, 0.0], [0.2, 0.2 / contrast], [1.0, 1.0]]);
        raw
    };
    let (vivid, faithful) = (styled(1.6, 1.4), styled(1.0, 1.0));
    for rendering in [
        Rendering::File,
        Rendering::Calibrated,
        Rendering::Neutral,
        Rendering::PreviewMatched,
    ] {
        let params = DevelopParams {
            rendering,
            ..DevelopParams::default()
        };
        let [a, b] = [&vivid, &faithful].map(|raw| {
            let editor = Editor::new(raw);
            let used = editor.profile_used(&params).unwrap();
            (
                editor.render(&params, &View::full(), &quiet()).unwrap(),
                used.source,
            )
        });
        let measured = matches!(rendering, Rendering::Calibrated | Rendering::Neutral);
        let far = apart(&a.0, &b.0);
        if measured {
            expect_that!(far, eq(0.0), "{rendering:?}");
            expect_that!(a.1, eq(crate::ColorSource::Maker));
        } else {
            expect_that!(far, gt(0.05), "{rendering:?}");
            expect_that!(a.1, eq(crate::ColorSource::Preview));
        }
    }
}

/// A camera's own measured colours come after a file's or a given profile, and before its maker's.
#[gtest]
fn a_measured_camera_has_its_own_colours_where_none_are_given() {
    let mut raw = crate::develop::tests::raw(
        1,
        Some([0, 1, 1, 2]),
        (0..48 * 32).map(|i| 2000 + i * 37 % 9000).collect(),
        48,
        32,
    );
    raw.color_source = crate::ColorSource::Preview;
    raw.neutral = [0.5, 1.0, 0.6];
    raw.xyz_to_cam = color::xyz_to_cam_for(&color::IDENTITY);
    let used = |raw: &Raw, params: &DevelopParams| {
        let editor = Editor::new(raw);
        let picture = editor.render(params, &View::full(), &quiet()).unwrap();
        (editor.profile_used(params).unwrap(), picture)
    };
    let neutral = DevelopParams {
        rendering: Rendering::Neutral,
        ..Default::default()
    };
    let old = DevelopParams {
        measured_colors: 0,
        ..neutral.clone()
    };
    for (make, model, name) in [
        (
            "Canon",
            "Canon EOS 5D",
            Some("Canon EOS 5D, rawtoaces-data"),
        ),
        (
            "Canon",
            "Canon EOS REBEL T3i",
            Some("Canon EOS 600D, rawtoaces-data"),
        ),
        (
            "NIKON CORPORATION",
            "NIKON D800",
            Some("Nikon D800E, rawtoaces-data"),
        ),
        ("SONY", "ILCE-7RM5", Some("Sony ILCE-7RM4, rawtoaces-data")),
        ("Canon", "Canon EOS 5D Mark", None),
        ("SONY", "EOS 5D", None),
        ("", "", None),
    ] {
        raw.shot.make = Some(make.into());
        raw.shot.model = Some(model.into());
        let (is, one) = used(&raw, &neutral);
        expect_that!(is.name.as_deref(), eq(name), "{model}");
        expect_false!(is.given);
        let (was, two) = used(&raw, &old);
        expect_that!(was.source, eq(crate::ColorSource::Maker));
        let source = match name {
            Some(_) => crate::ColorSource::Measured,
            None => crate::ColorSource::Maker,
        };
        expect_that!(is.source, eq(source));
        expect_that!(one != two, eq(name.is_some()), "{model}");
    }
    raw.shot.make = Some("Canon".into());
    raw.shot.model = Some("Canon EOS 5D".into());
    // Version 2 is another picture in the light of a bulb, and is known by its name.
    let warm = DevelopParams {
        measured_colors: 2,
        white_balance: WhiteBalance::Temperature {
            kelvin: 2700.0,
            tint: 0.0,
        },
        ..neutral.clone()
    };
    let (is, one) = used(&raw, &warm);
    let two = used(
        &raw,
        &DevelopParams {
            measured_colors: 1,
            ..warm
        },
    );
    expect_that!(
        is.name.as_deref(),
        some(eq("Canon EOS 5D, rawtoaces-data, warm skin"))
    );
    expect_that!(is.source, eq(crate::ColorSource::Measured));
    expect_that!(
        two.0.name.as_deref(),
        some(eq("Canon EOS 5D, rawtoaces-data"))
    );
    expect_true!(one != two.1);
    // The picture the camera made still goes first where it is asked for.
    let (is, _) = used(&raw, &DevelopParams::default());
    expect_that!(is.source, eq(crate::ColorSource::Preview));
    // And what an edit was made with, whatever there is now.
    let recorded = Editor::new(&raw).recorded(&old).unwrap();
    let later = DevelopParams {
        measured_colors: 1,
        ..recorded
    };
    expect_that!(used(&raw, &later).0.source, eq(crate::ColorSource::Maker));
}

/// Distortion and darkened corners are each corrected once: by the DNG's opcodes, or else by the
/// profile given, or else by the camera's own data.
#[gtest]
fn every_lens_correction_runs_once() {
    use crate::dng::opcodes::{Radial, Warp};
    // Everything 5% nearer the centre, and half the light left at the corners.
    let profile = |scale: f32, left: f32| LensProfile {
        name: "made up".into(),
        distortion: Some([(); 3].map(|()| vec![scale; 3])),
        vignetting: Some(vec![left; 3]),
    };
    let grid = |x: f32, y: f32| {
        let line = |v: f32| (v / 6.0).sin() * 0.1;
        [0.2 + line(x) + line(y); 3]
    };
    let render = |raw: &Raw, given: Option<LensProfile>| {
        let mut editor = Editor::new(raw);
        editor.set_lens(given).unwrap();
        editor
            .render_linear(&DevelopParams::default(), &View::full(), &quiet())
            .unwrap()
    };
    let plain = plain_sensor(Some(Cfa::bayer(RGGB)), 96, 64, grid);
    let (own, other) = (profile(0.95, 0.5), profile(0.9, 0.8));
    let given = |p: &LensProfile| render(&plain, Some(p.clone()));
    // The camera's own data does what the same profile given does, and gives way to another.
    let mut noted = plain.clone();
    noted.lens = Some(own.clone());
    expect_that!(render(&noted, None), eq(&given(&own)));
    expect_that!(render(&noted, Some(other.clone())), eq(&given(&other)));
    expect_that!(apart(&given(&own), &given(&other)), gt(0.01));
    // Data that version 0.2 could not read stays out of the edits it saved.
    let old = DevelopParams::from_json(r#"{"version":1}"#).unwrap();
    let render_old = |raw: &Raw| {
        let picture = Editor::new(raw).render_linear(&old, &View::full(), &quiet());
        picture.unwrap()
    };
    expect_that!(render_old(&noted), eq(&given(&own)));
    noted.lens.as_mut().unwrap().name = crate::metadata::LENS_DATA_2.into();
    expect_that!(render(&noted, None), eq(&given(&own)));
    expect_that!(render_old(&noted), eq(&render(&plain, None)));
    // Opcodes that did both leave nothing to do, whatever else there is.
    let mut dng = plain.clone();
    dng.warp = Some(Warp {
        planes: vec![[1.02, 0.01, 0.0, 0.0, 0.0, 0.0]],
        centre: [0.5, 0.5],
        radial: Radial::Even,
    });
    dng.corrected.vignetting = true;
    let alone = render(&dng, None);
    dng.lens = Some(own.clone());
    expect_that!(render(&dng, None), eq(&alone));
    expect_that!(render(&dng, Some(other.clone())), eq(&alone));
    // Opcodes that only warped leave the corners to the profile.
    dng.corrected.vignetting = false;
    let mut bright = alone.clone();
    bright.pixels.iter_mut().for_each(|v| *v /= 0.8);
    expect_that!(apart(&render(&dng, Some(other)), &bright), lt(1e-4));
}

/// A lens that draws red, green and blue in by a little different amounts, and darkens corners.
const DRAWN_IN: [f64; 3] = [0.063, 0.06, 0.057];

/// What that lens makes of `scene`, whose places count from the middle.
fn through_the_lens(cfa: Option<Cfa>, dim: f64, scene: impl Fn(usize, f64, f64) -> f32) -> Raw {
    let (w, h) = (360.0f64, 240.0);
    let half = w.hypot(h) / 2.0;
    sensor(cfa, w as usize, h as usize, |x, y| {
        let (x, y) = (f64::from(x) - w / 2.0, f64::from(y) - h / 2.0);
        let r = x.hypot(y).max(1e-9) / half;
        [0, 1, 2].map(|c| {
            // Where light that lands at r was headed.
            let mut to = r;
            for _ in 0..50 {
                to = r / (1.0 - DRAWN_IN[c] * to * to);
            }
            (1.0 - dim * r * r) as f32 * scene(c, x * to / r, y * to / r)
        })
    })
}

/// The profile of [`through_the_lens`].
fn drawn_in(dim: f64) -> LensProfile {
    let table =
        |f: &dyn Fn(f64) -> f64| (0..=128).map(|i| f(f64::from(i) / 128.0) as f32).collect();
    LensProfile {
        name: "made up".into(),
        distortion: Some(DRAWN_IN.map(|k| table(&|r| 1.0 - k * r * r))),
        vignetting: Some(table(&|r| 1.0 - dim * r * r)),
    }
}

/// The scene's light in a picture of that lens, corrected or not.
fn seen(raw: &Raw, lens: Option<LensProfile>) -> RgbF32 {
    let mut editor = Editor::new(raw);
    editor.set_lens(lens).unwrap();
    // The sensor's own channels, but for their strength.
    let view = View::full().space(crate::ColorSpace::LinearSrgb);
    editor
        .render_linear(&DevelopParams::default(), &view, &quiet())
        .unwrap()
}

/// How far from a straight line the darkest places of each row are at most, near each of `at`.
fn bend(picture: &RgbF32, at: &[f64]) -> f64 {
    let bends = at.iter().map(|&at| {
        let places: Vec<(f64, f64)> = (10..picture.height - 10)
            .map(|y| {
                let (mut sum, mut all) = (0.0, 0.0);
                for x in (at - 14.0) as usize..(at + 14.0) as usize {
                    let light = f64::from(picture.pixels[(y * picture.width + x) * 3 + 1]);
                    let dark = (0.4 - light / 0.5).max(0.0);
                    sum += dark * (x as f64 + 0.5);
                    all += dark;
                }
                (y as f64, sum / all)
            })
            .collect();
        let n = places.len() as f64;
        let mean = |f: &dyn Fn(&(f64, f64)) -> f64| places.iter().map(f).sum::<f64>() / n;
        let (my, mx) = (mean(&|p| p.0), mean(&|p| p.1));
        let slope = mean(&|p| (p.0 - my) * (p.1 - mx)) / mean(&|p| (p.0 - my).powi(2));
        let off = places.iter().map(|p| (p.1 - mx - slope * (p.0 - my)).abs());
        off.fold(0.0, f64::max)
    });
    bends.fold(0.0, f64::max)
}

#[gtest]
fn a_lens_profile_straightens_a_grid() {
    let line = |v: f64| (-((v + 20.0).rem_euclid(40.0) - 20.0).powi(2) / 8.0).exp();
    let grid = |_, x, _| (0.5 * (1.0 - 0.9 * line(x))) as f32;
    let raw = through_the_lens(None, 0.0, grid);
    let lines = |scale: f64| [-3.0, -2.0, -1.0, 1.0, 2.0, 3.0].map(|k| 180.0 + 40.0 * k * scale);
    // Of 1.4 pixels, less than a tenth of one is left.
    let straight = bend(&seen(&raw, Some(drawn_in(0.0))), &lines(1.0));
    expect_that!(bend(&seen(&raw, None), &lines(0.97)), gt(1.2));
    expect_that!(straight, lt(0.1));
}

#[gtest]
fn a_lens_profile_flattens_a_flat_field() {
    let raw = through_the_lens(Some(Cfa::bayer(RGGB)), 0.6, |c, _, _| [0.25, 0.5, 0.35][c]);
    let spread = |p: &RgbF32| {
        let green = p.pixels.iter().skip(1).step_by(3);
        let (low, high) = green.fold((f32::MAX, 0.0f32), |(l, h), &v| (l.min(v), h.max(v)));
        high / low - 1.0
    };
    expect_that!(spread(&seen(&raw, None)), gt(1.4));
    expect_that!(spread(&seen(&raw, Some(drawn_in(0.6)))), lt(0.004));
}

#[gtest]
fn a_lens_profile_brings_the_channels_together() {
    // Dark to bright 130 pixels out, over some 3.
    let edge = |c: usize, x: f64, _| {
        ([0.25, 0.5, 0.35][c] * (0.1 + 0.9 / (1.0 + (-(x - 130.0) / 1.2).exp()))) as f32
    };
    let raw = through_the_lens(Some(Cfa::bayer(RGGB)), 0.0, edge);
    // Where a channel is half as bright as it gets.
    let place = |p: &RgbF32, c: usize| {
        let row: Vec<f32> = (0..360)
            .map(|x| p.pixels[(120 * 360 + x) * 3 + c])
            .collect();
        let half = (row[280] + row[340]) / 2.0;
        let i = (280..340).find(|&i| row[i + 1] >= half).unwrap();
        i as f32 + (half - row[i]) / (row[i + 1] - row[i])
    };
    let split = |p: &RgbF32| (place(p, 2) - place(p, 0)).abs();
    expect_that!(split(&seen(&raw, None)), gt(0.4));
    expect_that!(split(&seen(&raw, Some(drawn_in(0.0)))), lt(0.1));
}

/// Linear light as given, in sRGB.
fn linear(w: usize, h: usize, light: impl Fn(f32, f32) -> [f32; 3]) -> Raw {
    let mut raw = raw(3, None, vec![0; w * h * 3], w, h);
    let at = |i: usize| light((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
    raw.floats = Some((0..w * h).flat_map(at).map(|v| 1000.0 * v).collect());
    raw
}

/// Every control of tone by itself, at one end or the other.
fn tone_controls() -> Vec<(String, DevelopParams)> {
    let one = |name: &str, change: &dyn Fn(&mut DevelopParams, f32)| {
        [-1.0, 1.0].map(|by| {
            let mut p = DevelopParams::default();
            change(&mut p, by);
            (format!("{name} {by}"), p)
        })
    };
    let mut all = [
        one("contrast", &|p, v| p.tone.contrast = v),
        one("highlights", &|p, v| p.tone.highlights = v),
        one("shadows", &|p, v| p.tone.shadows = v),
        one("whites", &|p, v| p.tone.whites = v),
        one("blacks", &|p, v| p.tone.blacks = v),
        one("texture", &|p, v| p.tone.texture = v),
        one("clarity", &|p, v| p.tone.clarity = v),
        one("dehaze", &|p, v| p.tone.dehaze = v),
        one("curve highlights", &|p, v| {
            p.curves.parametric.highlights = v
        }),
        one("curve lights", &|p, v| p.curves.parametric.lights = v),
        one("curve darks", &|p, v| p.curves.parametric.darks = v),
        one("curve shadows", &|p, v| p.curves.parametric.shadows = v),
    ]
    .concat();
    for display in [
        Display::Filmic(Filmic::default()),
        Display::Agx,
        Display::Aces,
    ] {
        let p = DevelopParams {
            display,
            ..Default::default()
        };
        all.push((format!("{display:?}"), p));
    }
    all
}

#[gtest]
fn gradients_stay_smooth_and_grey_under_every_control() {
    // Grey that doubles nine times.
    let raw = linear(576, 48, |x, _| [(x / 64.0 - 9.0).exp2(); 3]);
    let editor = Editor::new(&raw);
    for (name, params) in tone_controls() {
        let out = editor
            .render_rgb16(&params, &View::full(), &quiet())
            .unwrap();
        let row: Vec<i32> = out.pixels[24 * 576 * 3..][..576 * 3]
            .iter()
            .map(|v| i32::from(*v))
            .collect();
        let steps = row.windows(4).step_by(3).map(|p| p[3] - p[0]);
        let (least, most) = (steps.clone().min().unwrap(), steps.max().unwrap());
        let colour = row
            .chunks(3)
            .map(|p| (p[0] - p[1]).abs().max((p[2] - p[1]).abs()))
            .max()
            .unwrap();
        // Never back, in no leaps, and no more colour than rounding gives.
        let limit = if params.tone.dehaze > 0.0 { 1500 } else { 600 };
        expect_that!(least, ge(0), "{name}");
        expect_that!(most, lt(limit), "{name}");
        expect_that!(colour, le(1), "{name}");
    }
}

#[gtest]
fn settings_that_say_nothing_change_nothing() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 96, 72, scene);
    let editor = Editor::new(&raw);
    let render = |p: &DevelopParams| editor.render(p, &View::full(), &quiet()).unwrap();
    let mut idle = DevelopParams::default();
    let line = Curve(vec![[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]);
    idle.curves.master = line.clone();
    idle.curves.channels = [line.clone(), line.clone(), line];
    idle.frame.crop = Some([0.0, 0.0, 1.0, 1.0]);
    idle.local.push(LocalEdit::default());
    idle.color.grading.shadows.hue = 200.0;
    expect_that!(
        apart(&render(&idle), &render(&DevelopParams::default())),
        lt(1e-5)
    );
}

#[gtest]
fn edges_get_no_halos() {
    let edge = linear(400, 240, |x, _| [if x < 200.0 { 0.03 } else { 0.4 }; 3]);
    let editor = Editor::new(&edge);
    for (name, params) in tone_controls() {
        let out = editor.render(&params, &View::full(), &quiet()).unwrap();
        let row: Vec<f32> = out.pixels[120 * 400 * 3..][..1200]
            .iter()
            .step_by(3)
            .copied()
            .map(color::srgb_encode)
            .collect();
        let far = |r: std::ops::Range<usize>, plateau: f32| {
            row[r]
                .iter()
                .map(|v| (v - plateau).abs())
                .fold(0.0, f32::max)
        };
        let halo = far(20..199, row[20]).max(far(201..380, row[380]));
        expect_that!(halo, lt(0.04), "{name}");
    }
}

/// The middle of what is brightest in a picture, as fractions of it.
fn brightest(p: &RgbF32) -> Place {
    let (mut sum, mut all) = ([0.0f32; 2], 0.0);
    for (i, v) in p.pixels.iter().skip(1).step_by(3).enumerate() {
        let by = (v - 0.3).max(0.0);
        sum[0] += by * ((i % p.width) as f32 + 0.5);
        sum[1] += by * ((i / p.width) as f32 + 0.5);
        all += by;
    }
    [
        sum[0] / all / p.width as f32,
        sum[1] / all / p.height as f32,
    ]
}

#[rstest]
#[case::plain(FrameParams::default())]
#[case::cropped(FrameParams { crop: Some([0.2, 0.1, 0.6, 0.7]), ..Default::default() })]
#[case::straightened(FrameParams { angle: 7.0, ..Default::default() })]
#[case::leaning(FrameParams { vertical: 0.5, horizontal: -0.3, ..Default::default() })]
#[case::all(FrameParams { angle: -11.0, vertical: 0.3, horizontal: 0.2, crop: Some([0.1, 0.1, 0.8, 0.8]), ..Default::default() })]
#[case::turned(FrameParams { angle: 90.0, ..Default::default() })]
fn a_mark_and_its_mask_are_where_the_frame_says(
    #[case] frame: FrameParams,
    #[values(1, 6, 8)] orientation: u16,
    #[values(None, Some(160))] longest: Option<usize>,
) {
    // A mark on the sensor, and where it is once upright.
    let (x, y) = (190.0f32, 90.0);
    let mut raw = linear(320, 240, |px, py| {
        [0.1 + 0.8 * (-((px - x).powi(2) + (py - y).powi(2)) / 40.0).exp(); 3]
    });
    raw.orientation = orientation;
    let (u, v) = (x / 320.0, y / 240.0);
    let mark = match orientation {
        6 => [1.0 - v, u],
        8 => [v, 1.0 - u],
        _ => [u, v],
    };
    let mut params = DevelopParams {
        frame,
        ..Default::default()
    };
    let editor = Editor::new(&raw);
    let view = View {
        longest,
        ..View::full()
    };
    let plain = editor.render_linear(&params, &view, &quiet()).unwrap();
    let found = editor.to_upright(&params, brightest(&plain)).unwrap();
    for k in 0..2 {
        assert_that!(found[k], near(mark[k], 0.004));
    }
    // A mask put there darkens the mark, and nothing else.
    params.local.push(LocalEdit {
        mask: Mask {
            shapes: vec![Shape {
                join: Join::Add,
                kind: Kind::Radial {
                    centre: mark,
                    radii: [0.12, 0.12],
                    angle: 0.0,
                    feather: 0.2,
                },
            }],
            ..Mask::default()
        },
        exposure: -2.0,
        ..LocalEdit::default()
    });
    let params = DevelopParams::from_json(&params.to_json()).unwrap();
    let without = DevelopParams {
        local: Vec::new(),
        ..params.clone()
    };
    let [with, without] = [&params, &without].map(|p| editor.render(p, &view, &quiet()).unwrap());
    let (w, h) = (with.width, with.height);
    for i in (0..w * h).step_by(7) {
        let here = [(i % w) as f32 + 0.5, (i / w) as f32 + 0.5];
        let at = editor
            .to_upright(&params, [here[0] / w as f32, here[1] / h as f32])
            .unwrap();
        let r = ((at[0] - mark[0]) / 0.12).hypot((at[1] - mark[1]) / 0.12);
        if without.pixels[i * 3 + 1] == 0.0 {
            continue; // Past the picture's edge.
        }
        let changed = with.pixels[i * 3 + 1] / without.pixels[i * 3 + 1];
        if r < 0.75 {
            assert_that!(changed, lt(0.5), "{here:?} {r}");
        } else if r > 1.3 {
            assert_that!(changed, near(1.0, 1e-3), "{here:?} {r}");
        }
    }
}

/// How strong the false colour of a picture of greys is, and how far its light is from `light`.
fn grey_errors(raw: &Raw, params: &DevelopParams, light: impl Fn(f32, f32) -> f32) -> [f32; 2] {
    let out = Editor::new(raw)
        .render_linear(params, &View::full(), &quiet())
        .unwrap();
    let (w, h) = (out.width, out.height);
    let mut sum = [0.0f32; 2];
    for (i, p) in out.pixels.chunks(3).enumerate() {
        let (x, y) = (i % w, i / w);
        if (8..w - 8).contains(&x) && (8..h - 8).contains(&y) {
            sum[0] += (p[0] - p[1]).powi(2) + (p[2] - p[1]).powi(2);
            let own = 0.25 * p[0] + 0.5 * p[1] + 0.25 * p[2];
            sum[1] += (own - light(x as f32 + 0.5, y as f32 + 0.5)).powi(2);
        }
    }
    sum.map(|v| (v / ((w - 16) * (h - 16)) as f32).sqrt())
}

#[rstest]
#[case::bayer(Cfa::bayer(RGGB))]
#[case::x_trans(x_trans())]
fn the_colour_filter_takes_out_false_colour_alone(#[case] cfa: Cfa) {
    let rings = |x: f32, y: f32| 0.4 + 0.25 * ((x * x + y * y) / 160.0).cos();
    let raw = plain_sensor(Some(cfa), 144, 144, |x, y| [rings(x, y); 3]);
    let mut params = DevelopParams::default();
    let [before, light] = grey_errors(&raw, &params, rings);
    params.detail.color_filter = true;
    let [after, still] = grey_errors(&raw, &params, rings);
    assert_that!(after, lt(0.55 * before));
    assert_that!(still, lt(1.35 * light));
}

#[gtest]
fn sharpening_steepens_edges_more_than_noise() {
    // An edge the lens blurred, at the sensor; then the same at half the size, for the output.
    let edge = |x: f32, _: f32| [0.1 + 0.3 / (1.0 + (-(x - 72.0) / 0.8).exp()); 3];
    let mut raw = plain_sensor(Some(Cfa::bayer(RGGB)), 144, 96, edge);
    let (scale, offset) = (4e-4f32, 1e-6f32);
    for (i, v) in raw.data.iter_mut().enumerate() {
        let own = (f32::from(*v) - 100.0) / 4000.0;
        let own = own + (scale * own + offset).sqrt() * noise(i);
        *v = (100.0 + own * 4000.0).round().max(0.0) as u16;
    }
    // How steep the edge is, and how uneven the flat beside it.
    let measure = |params: &DevelopParams, view: View, noise: f32| {
        let mut raw = raw.clone();
        raw.noise = Some([[scale * noise, offset * noise]; 3]);
        let out = Editor::new(&raw).render(params, &view, &quiet()).unwrap();
        let w = out.width;
        let rows = 8..out.height - 8;
        let column = |x: usize| rows.clone().map(move |y| (y * w + x) * 3 + 1);
        let n = rows.len() as f32;
        let mean = |x: usize| column(x).map(|i| out.pixels[i]).sum::<f32>() / n;
        let steps = (w / 2 - 4..w / 2 + 4).map(|x| mean(x + 1) - mean(x));
        let off = |x: usize| {
            let own = mean(x);
            column(x)
                .map(|i| (out.pixels[i] - own).powi(2))
                .sum::<f32>()
                / n
        };
        let flat = (8..w / 4).map(off).sum::<f32>() / (w / 4 - 8) as f32;
        [steps.fold(0.0, f32::max), flat.sqrt()]
    };
    let (none, full) = (DevelopParams::default(), View::full());
    let mut capture = none.clone();
    capture.detail.capture.amount = 1.0;
    let plain = measure(&none, full, 1.0);
    let known = measure(&capture, full, 1.0);
    let blind = measure(&capture, full, 1e-6);
    expect_that!(known[0], gt(1.05 * plain[0]));
    // Told of the noise, it adds little more than half of what it does if not.
    expect_that!(known[1] - plain[1], lt(0.6 * (blind[1] - plain[1])));
    // Output sharpening is of the pixels there are after resizing, and none of the sensor's.
    let mut output = none.clone();
    output.detail.output.amount = 1.0;
    let small = View::fit(72);
    let (soft, sharp) = (measure(&none, small, 1.0), measure(&output, small, 1.0));
    expect_that!(sharp[0], gt(1.25 * soft[0]));
}

#[gtest]
fn a_size_is_told_without_rendering() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 60, 40, scene);
    let editor = Editor::new(&raw);
    let mut params = DevelopParams::default();
    expect_that!(editor.size(&params, None), ok(eq((60, 40))));
    expect_that!(editor.size(&params, Some(30)), ok(eq((30, 20))));
    params.frame.orientation = Some(6);
    expect_that!(editor.size(&params, None), ok(eq((40, 60))));
    params.exposure = f32::NAN;
    expect_that!(editor.size(&params, None), err(anything()));
}

/// The oldest go first, and only as many as have to.
#[gtest]
fn what_is_kept_fits_its_limit() {
    let raw = sensor(None, 2, 2, scene);
    let mut editor = Editor::new(&raw);
    let block = |n: usize| Arc::new(Block::new(0..n, 0..1));
    let kept = |editor: &Editor<&Raw>| {
        let kept: Vec<String> = editor.kept().iter().map(|(k, _)| k.clone()).collect();
        kept.join("")
    };
    editor.set_cache_limit(60 * 12);
    for (name, n) in [("a", 20), ("b", 20), ("c", 20)] {
        editor.keep(name, &block(n));
    }
    expect_that!(kept(&editor), eq("abc"));
    editor.keep("d", &block(41));
    expect_that!(kept(&editor), eq("d"));
    expect_that!(editor.cached(), eq(41 * 12));

    // The sensor's picture, only with room beside it for a preview.
    let raw = sensor(Some(Cfa::bayer(RGGB)), 40, 30, scene);
    let bytes = 40 * 30 * 12;
    let params = DevelopParams::default();
    for (limit, kept) in [(bytes, 0), (bytes / 3 * 4 - 4, 0), (bytes / 3 * 4, 1)] {
        let mut editor = Editor::new(&raw);
        editor.set_cache_limit(limit);
        let (control, plan) = (quiet(), editor.plan(&params, &View::full()));
        let progress = Progress {
            control: &control,
            latest: &editor.latest,
            done: Mutex::new(0.0),
        };
        let made = editor
            .camera(&plan, (0..40, 0..30), &progress, 1.0)
            .unwrap();
        expect_that!((made.w, made.h), eq((40, 30)));
        expect_that!(editor.kept().len(), eq(kept), "{limit}");
    }
    // And a render's own, only where it and what sharpening looks at past it take half.
    let mut params = DevelopParams::default();
    params.detail.output = Sharpen {
        amount: 0.5,
        radius: 1.5,
        ..Sharpen::default()
    };
    let (editor, reach) = (
        Editor::new(&raw),
        detail::output_reach(params.detail.output),
    );
    let place = editor.plan(&params, &View::full()).place;
    let half = 40 * (30 + 2 * reach) * 12;
    for (limit, kept) in [(2 * half - 2, false), (2 * half, true)] {
        let mut editor = Editor::new(&raw);
        editor.set_cache_limit(limit);
        editor.render(&params, &View::full(), &quiet()).unwrap();
        let found = editor.kept().iter().any(|(k, _)| *k == place);
        expect_that!(found, eq(kept), "{limit}");
    }
}

/// What surrounds a place is worked out again only where it was from other samples.
#[gtest]
fn a_guide_is_kept_for_its_samples() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 40, 30, scene);
    let editor = Editor::new(&raw);
    let of = |hot_pixels| {
        editor.guide(&SensorParams {
            hot_pixels,
            ..SensorParams::default()
        })
    };
    let (first, again) = (of(true), of(true));
    expect_true!(Arc::ptr_eq(&first, &again));
    let other = of(false);
    expect_false!(Arc::ptr_eq(&first, &other));
    expect_true!(Arc::ptr_eq(&other, &of(false)));
}

/// However small a picture is asked for, at least two of its pixels are left each way.
#[gtest]
fn pixels_are_joined_up_to_half_the_picture() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 80, 60, scene);
    let (editor, params) = (Editor::new(&raw), DevelopParams::default());
    let bin = |longest| editor.plan(&params, &View::fit(longest)).bin;
    expect_that!([80, 40, 20, 1].map(bin), eq([1, 2, 4, 30]));
}

/// The scene's light is nobody's taste, sharpened or not.
#[gtest]
fn linear_light_is_not_sharpened_for_display() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 40, 30, scene);
    let editor = Editor::new(&raw);
    let mut params = DevelopParams::default();
    let light = |params: &DevelopParams| editor.render_linear(params, &View::full(), &quiet());
    let plain = light(&params).unwrap();
    params.detail.output.amount = 0.8;
    expect_that!(light(&params), ok(eq(&plain)));
}

#[gtest]
fn an_empty_crop_is_no_picture() {
    for (w, h) in [(0, 30), (40, 0)] {
        let mut raw = sensor(Some(Cfa::bayer(RGGB)), 40, 30, scene);
        raw.crop = (0, 0, w, h);
        let made = Editor::new(&raw).render(&DevelopParams::default(), &View::full(), &quiet());
        expect_that!(
            made.unwrap_err().to_string(),
            contains_substring("empty crop")
        );
    }
}

/// A place off the picture still gives a pixel of it to look at.
#[rstest]
#[case(4.0..6.0, 2.0, 0..5)]
#[case(12.0..14.0, 2.0, 4..9)]
#[case(-50.0..-40.0, 1.0, 0..1)]
#[case(100.0..101.0, 1.0, 9..10)]
fn what_is_near_is_in_the_picture(
    #[case] at: std::ops::Range<f64>,
    #[case] bin: f64,
    #[case] want: std::ops::Range<usize>,
) {
    assert_that!(super::nearby(at, bin, 10), eq(&want));
}
