//! The creative tools through the whole editor: each does what it says, by whole pictures and by parts
//! of them, and nothing where it is not asked for.

use super::stage::{Beyond, Output};
use super::tests::{RGGB, apart, everything, plain_sensor, quiet, scene, sensor};
use super::*;
use crate::Cfa;
use crate::develop::color;
use googletest::prelude::*;
use rstest::rstest;

fn half() -> Mask {
    Mask {
        shapes: vec![Shape {
            join: Join::Add,
            kind: Kind::Linear {
                from: [0.45, 0.5],
                to: [0.55, 0.5],
            },
        }],
        ..Mask::default()
    }
}

fn swapped() -> Lut {
    // Red and blue change places.
    let mut text = "LUT_3D_SIZE 2\n".to_owned();
    for i in 0..8 {
        text += &format!("{} {} {}\n", i >> 2 & 1, i >> 1 & 1, i & 1);
    }
    Lut::from_cube("swap", &text).unwrap()
}

/// Settings that use one of the tools each.
fn tool(name: &str) -> DevelopParams {
    let mut p = DevelopParams::default();
    let mut local = LocalEdit {
        mask: half(),
        ..LocalEdit::default()
    };
    match name {
        "black_and_white" => {
            p.color.black_and_white = Some(BlackAndWhite {
                mixer: [0.5, 0.2, 0.0, -0.5, 0.0, -0.8, 0.0, 0.3],
            });
        }
        "calibration" => {
            p.color.calibration.red.hue = 0.5;
            p.color.calibration.shadow_tint = 0.4;
        }
        "lut" => {
            p.color.lut = Some(LutParams {
                name: "swap".into(),
                ..LutParams::default()
            });
        }
        "vignette" => p.effects.vignette.amount = -0.8,
        "grain" => p.effects.grain.amount = 0.8,
        "masking" => (p.detail.capture.amount, p.detail.capture.masking) = (2.0, 0.6),
        "output_masking" => (p.detail.output.amount, p.detail.output.masking) = (1.0, 0.4),
        "hdr" => {
            p.exposure = 1.0;
            p.display = Display::Hdr(HdrDisplay::default());
        }
        "local_curve" => local.curve = Curve(vec![[0.0, 0.2], [1.0, 0.8]]),
        "local_hue" => local.hue = 0.5,
        "local_sharpness" => local.sharpness = 2.0,
        "local_noise" => (local.luminance_noise, local.color_noise) = (0.5, 0.8),
        "local_defringe" => local.defringe = 1.0,
        _ => unreachable!("{name}"),
    }
    if name.starts_with("local") {
        p.local.push(local);
    }
    p
}

fn photo() -> Raw {
    sensor(Some(Cfa::bayer(RGGB)), 160, 120, |x, y| {
        let grain = 0.02 * super::tests::noise(y as usize * 160 + x as usize);
        scene(x, y).map(|v| v + grain)
    })
}

fn edited(raw: &Raw) -> Editor<&Raw> {
    let mut editor = Editor::new(raw);
    editor.set_lut(Some(swapped()));
    editor
}

#[rstest]
fn each_tool_changes_the_picture_alike_in_tiles_and_after_saving(
    #[values(
        "black_and_white",
        "calibration",
        "lut",
        "vignette",
        "grain",
        "masking",
        "output_masking",
        "hdr",
        "local_curve",
        "local_hue",
        "local_sharpness",
        "local_noise",
        "local_defringe"
    )]
    name: &str,
    #[values(None, Some(97))] longest: Option<usize>,
) {
    let raw = photo();
    let mut params = tool(name);
    // As the finished pictures are placed: turned and cropped.
    params.frame.angle = 4.0;
    let view = View {
        longest,
        ..View::full()
    };
    let editor = edited(&raw);
    let whole = editor.render(&params, &view, &quiet()).unwrap();
    let plain = DevelopParams {
        frame: params.frame,
        ..Default::default()
    };
    let without = editor.render(&plain, &view, &quiet()).unwrap();
    // A preview is too small for a sharpness of 0.8 of the picture's own pixels only at a quarter.
    assert_that!(apart(&whole, &without), gt(0.005), "{name}");

    let saved = DevelopParams::from_json(&params.to_json()).unwrap();
    assert_that!(saved, eq(&params));
    // A strip at a time, and a part alone.
    let mut small = edited(&raw);
    small.set_cache_limit(1000);
    assert_that!(small.render(&saved, &view, &quiet()).unwrap(), eq(&whole));
    let region = (13, 21, 40, 30);
    let part = small
        .render(&saved, &view.region(region), &quiet())
        .unwrap();
    for (y, row) in part.pixels.chunks_exact(region.2 * 3).enumerate() {
        let at = ((region.1 + y) * whole.width + region.0) * 3;
        for (a, b) in row.iter().zip(&whole.pixels[at..]) {
            assert_that!(*a, near(*b, 1.0 / 50_000.0), "{name}");
        }
    }
    // Nothing of these is the scene's own light.
    let scene = |p: &DevelopParams| editor.render_linear(p, &view, &quiet()).unwrap();
    if !matches!(name, "masking" | "hdr") {
        assert_that!(apart(&scene(&params), &scene(&plain)), eq(0.0), "{name}");
    }
}

/// An edit without any of these is saved as 0.3.0 saved it, which refuses what it does not know.
#[gtest]
fn settings_that_are_not_used_are_not_written() {
    let mut params = DevelopParams::default();
    params.local.push(LocalEdit::default());
    expect_that!(params.to_json(), eq(include_str!("written_by_0.3.0.json")));
}

#[rstest]
#[case::masking(r#"{"detail":{"capture":{"masking":1.1}}}"#)]
#[case::bw(r#"{"color":{"black_and_white":{"mixer":[2,0,0,0,0,0,0,0]}}}"#)]
#[case::primary(r#"{"color":{"calibration":{"red":{"hue":-1.5}}}}"#)]
#[case::shadow(r#"{"color":{"calibration":{"shadow_tint":1.5}}}"#)]
#[case::lut(r#"{"color":{"lut":{"name":"x","amount":2}}}"#)]
#[case::space(r#"{"color":{"lut":{"name":"x","space":"cmyk"}}}"#)]
#[case::vignette(r#"{"effects":{"vignette":{"amount":-2}}}"#)]
#[case::feather(r#"{"effects":{"vignette":{"feather":-0.1}}}"#)]
#[case::grain(r#"{"effects":{"grain":{"size":1.5}}}"#)]
#[case::hdr(r#"{"display":{"hdr":{"headroom":6}}}"#)]
#[case::hue(r#"{"local":[{"hue":1.5}]}"#)]
#[case::sharpness(r#"{"local":[{"sharpness":4}]}"#)]
#[case::noise(r#"{"local":[{"color_noise":-2}]}"#)]
#[case::denoiser(r#"{"detail":{"denoiser":{"name":"x","amount":2}}}"#)]
#[case::curve(r#"{"local":[{"curve":[[0,0],[0,1]]}]}"#)]
fn tools_out_of_range_are_refused(#[case] json: &str) {
    assert_that!(DevelopParams::from_json(json), err(anything()));
}

#[gtest]
fn a_lookup_table_is_the_one_the_edit_was_made_with() {
    let raw = photo();
    let params = tool("lut");
    let editor = edited(&raw);
    let recorded = editor.recorded(&params).unwrap();
    let made_with = recorded.made_with.as_ref().unwrap();
    expect_that!(made_with.lut_domain, some(eq([[0.0; 3], [1.0; 3]])));
    expect_that!(editor.problems(&recorded), is_empty());
    let plain = editor.render(&params, &View::full(), &quiet()).unwrap();
    let again = editor.render(&recorded, &View::full(), &quiet()).unwrap();
    expect_that!(again, eq(&plain));

    let without = Editor::new(&raw);
    let missing = Dependency::Lut("swap".into(), Problem::Missing);
    expect_that!(without.problems(&params), elements_are![eq(&missing)]);
    expect_that!(
        without.render(&params, &View::full(), &quiet()),
        err(anything())
    );
    let mut other = Editor::new(&raw);
    let one = Lut::from_cube("swap", "LUT_1D_SIZE 2\n0 0 0\n1 1 1").unwrap();
    other.set_lut(Some(one.clone()));
    let changed = Dependency::Lut("swap".into(), Problem::Changed);
    expect_that!(other.problems(&recorded), elements_are![eq(&changed)]);
    // Without a record it is only the name that counts.
    expect_that!(other.problems(&params), is_empty());
    let wanted = made_with.lut.as_ref().unwrap();
    expect_that!(wanted.find_lut(&[one.clone(), swapped()]), ok(eq(&1)));
    expect_that!(wanted.find_lut(&[one]), err(eq(&Problem::Changed)));
}

/// Means of 5 x 5 pixels, or what a test wants of it.
#[derive(Debug, Default)]
struct Means {
    print: String,
    /// Squares it was given.
    given: AtomicU64,
    broken: bool,
}

impl Denoiser for Means {
    fn name(&self) -> &str {
        "means"
    }

    fn fingerprint(&self) -> String {
        self.print.clone()
    }

    fn size(&self) -> usize {
        24
    }

    fn reach(&self) -> usize {
        // Less than it takes, as networks often tell: every square's edge shows.
        1
    }

    fn denoise(&self, tile: &mut NoisyTile) -> crate::Result<()> {
        self.given.fetch_add(1, Ordering::Relaxed);
        if self.broken {
            tile.pixels[tile.side * 2 + 2][1] = f32::NAN;
            return Ok(());
        }
        let (n, from) = (tile.side, tile.pixels.to_vec());
        assert_eq!((n, from.len()), (26, 26 * 26));
        for (i, out) in tile.pixels.iter_mut().enumerate() {
            let near = |v: usize| v.saturating_sub(2)..(v + 3).min(n);
            let (xs, ys) = (near(i % n), near(i / n));
            let count = (xs.len() * ys.len()) as f32;
            let all = ys.flat_map(|y| xs.clone().map(move |x| y * n + x));
            *out = all.fold([0.0; 3], |s, i| {
                [0, 1, 2].map(|c| s[c] + from[i][c] / count)
            });
        }
        Ok(())
    }
}

/// What a denoiser that does not say is given: squares of 256 pixels and 32 around, mirrored past the edges.
#[googletest::test]
fn a_denoiser_is_given_the_squares_it_is_told_of() {
    #[derive(Debug)]
    struct Looks;
    impl Denoiser for Looks {
        fn name(&self) -> &str {
            "looks"
        }

        fn fingerprint(&self) -> String {
            String::new()
        }

        fn denoise(&self, tile: &mut NoisyTile) -> crate::Result<()> {
            assert_eq!((tile.side, tile.pixels.len()), (320, 320 * 320));
            // The photo starts 32 pixels in, both ways, and is 160 by 120.
            let at = |x: usize, y: usize| tile.pixels[(y + 32) * 320 + x + 32];
            for i in 0..32 {
                assert_eq!(tile.pixels[40 * 320 + 31 - i], at(i, 8));
                assert_eq!(tile.pixels[(31 - i) * 320 + 40], at(8, i));
                assert_eq!(at(160 + i, 8), at(159 - i, 8));
                assert_eq!(at(8, 120 + i), at(8, 119 - i));
            }
            Ok(())
        }
    }
    let raw = photo();
    let mut editor = Editor::new(&raw);
    editor.set_denoiser(Some(Arc::new(Looks))).unwrap();
    let mut params = DevelopParams::default();
    params.detail.denoiser = Some(DenoiserParams {
        name: "looks".into(),
        amount: 1.0,
    });
    let plain = editor.render(&DevelopParams::default(), &View::full(), &quiet());
    let made = editor.render(&params, &View::full(), &quiet());
    // It changes nothing.
    expect_that!(apart(&made.unwrap(), &plain.unwrap()), lt(1e-5));
}

fn with_means(raw: &Raw, means: Means) -> (Editor<&Raw>, Arc<Means>) {
    let mut editor = Editor::new(raw);
    let means = Arc::new(means);
    editor.set_denoiser(Some(means.clone())).unwrap();
    (editor, means)
}

fn denoised(amount: f32) -> DevelopParams {
    let mut params = DevelopParams::default();
    params.detail.denoiser = Some(DenoiserParams {
        name: "means".into(),
        amount,
    });
    params
}

/// Whatever the program's noise reduction does at the edges of what it is given, a part of a picture is as
/// it is in the whole, and nothing is done twice that is still kept.
#[rstest]
#[case::full(None)]
#[case::preview(Some(60))]
fn a_programs_noise_reduction_is_the_same_in_parts(#[case] longest: Option<usize>) {
    let raw = photo();
    let (editor, means) = with_means(&raw, Means::default());
    let mut params = denoised(1.0);
    params.detail.capture.amount = 0.5;
    params.detail.color_noise = 0.5;
    let view = View {
        longest,
        ..View::full().space(ColorSpace::LinearSrgb)
    };
    let whole = editor.render(&params, &view, &quiet()).unwrap();
    let squares = means.given.load(Ordering::Relaxed);
    assert_that!(squares, gt(1));

    // Other settings, and less of it, do not ask for it again.
    params.exposure = 1.0;
    params.detail.capture.amount = 0.0;
    params.detail.denoiser = denoised(0.5).detail.denoiser;
    editor.render(&params, &view, &quiet()).unwrap();
    assert_that!(means.given.load(Ordering::Relaxed), eq(squares));

    let mut params = denoised(1.0);
    params.detail.capture.amount = 0.5;
    params.detail.color_noise = 0.5;
    let (mut small, _) = with_means(&raw, Means::default());
    small.set_cache_limit(1000);
    assert_that!(small.render(&params, &view, &quiet()).unwrap(), eq(&whole));
    let (x, y, w, h) = (13, 11, 30, 20);
    let part = view.region((x, y, w, h));
    let part = small.render(&params, &part, &quiet()).unwrap();
    for (row, line) in part.pixels.chunks_exact(w * 3).enumerate() {
        let at = ((y + row) * whole.width + x) * 3;
        assert_that!(line, eq(&whole.pixels[at..][..w * 3]));
    }
}

/// All of it is what it gives, none of it the photo, and half lies between.
#[gtest]
fn a_programs_noise_reduction_is_mixed_in_light() {
    let raw = photo();
    let (editor, means) = with_means(&raw, Means::default());
    let light = |p: &DevelopParams| {
        let view = View::full();
        editor.render_linear(p, &view, &quiet()).unwrap().pixels
    };
    let plain = light(&DevelopParams::default());
    expect_that!(light(&denoised(0.0)), eq(&plain));
    expect_that!(means.given.load(Ordering::Relaxed), eq(0));
    let (half, all) = (light(&denoised(0.5)), light(&denoised(1.0)));
    let mut most = 0f32;
    for ((plain, half), all) in plain.iter().zip(&half).zip(&all) {
        most = most.max((plain - all).abs());
        // Clipped highlights are made up from what is around them.
        if plain.max(*all) < 0.8 {
            assert_that!(*half, near((plain + all) / 2.0, 1e-3));
        }
    }
    expect_that!(most, gt(0.02));
}

#[gtest]
fn a_programs_noise_reduction_is_the_one_the_edit_was_made_with() {
    let raw = photo();
    let of = |print: &str| Means {
        print: print.into(),
        ..Means::default()
    };
    let params = denoised(1.0);
    let (editor, means) = with_means(&raw, of("1"));
    let recorded = editor.recorded(&params).unwrap();
    let made_with = recorded.made_with.as_ref().unwrap();
    let wanted = Resource::of_denoiser(&*means);
    expect_that!(made_with.denoiser, some(eq(&wanted)));
    expect_that!(editor.problems(&recorded), is_empty());
    let saved = DevelopParams::from_json(&recorded.to_json()).unwrap();
    expect_that!(saved, eq(&recorded));

    let missing = Dependency::Denoiser("means".into(), Problem::Missing);
    let without = Editor::new(&raw);
    expect_that!(without.problems(&params), elements_are![eq(&missing)]);
    let view = View::full();
    expect_that!(without.render(&params, &view, &quiet()), err(anything()));
    let changed = Dependency::Denoiser("means".into(), Problem::Changed);
    let (other, _) = with_means(&raw, of("2"));
    expect_that!(other.problems(&recorded), elements_are![eq(&changed)]);
    expect_that!(other.problems(&params), is_empty());
}

#[gtest]
fn a_programs_noise_reduction_that_fails_ends_the_render() {
    let raw = photo();
    let broken = Means {
        broken: true,
        ..Means::default()
    };
    let (editor, _) = with_means(&raw, broken);
    let done = editor.render(&denoised(1.0), &View::full(), &quiet());
    expect_that!(
        done.unwrap_err().to_string(),
        contains_substring("not a number")
    );

    /// Squares of no size.
    #[derive(Debug)]
    struct Nothing;
    impl Denoiser for Nothing {
        fn name(&self) -> &str {
            ""
        }
        fn fingerprint(&self) -> String {
            String::new()
        }
        fn size(&self) -> usize {
            0
        }
        fn denoise(&self, _: &mut NoisyTile) -> crate::Result<()> {
            Ok(())
        }
    }
    let mut editor = Editor::new(&raw);
    expect_that!(
        editor.set_denoiser(Some(Arc::new(Nothing))),
        err(anything())
    );
}

/// An editor is shared between threads and survives a panic, as in 0.3.0.
#[test]
fn an_editor_is_as_free_as_it_was() {
    fn free<T: Send + Sync + std::panic::UnwindSafe + std::panic::RefUnwindSafe>() {}
    free::<Editor<Raw>>();
}

/// Up to the middle tones the two pictures are the same, and past them the brighter one goes on.
#[gtest]
fn a_picture_for_an_hdr_display_goes_with_the_one_for_any() {
    // Steps of light, the last of them the sensor's white.
    let raw = plain_sensor(None, 160, 40, |x, _| {
        [2f32.powf((x / 10.0).floor() / 2.0 - 7.5); 3]
    });
    let editor = Editor::new(&raw);
    let at = |display: Display, exposure: f32| {
        let params = DevelopParams {
            display,
            exposure,
            ..DevelopParams::default()
        };
        let view = View::full().space(ColorSpace::LinearSrgb);
        let picture = editor.render(&params, &view, &quiet()).unwrap();
        let step = |i: usize| picture.pixels[(20 * 160 + i * 10 + 5) * 3];
        (0..16).map(step).collect::<Vec<f32>>()
    };
    for exposure in [0.0, 2.0] {
        let sdr = at(Display::Rendering, exposure);
        let hdr = at(Display::Hdr(HdrDisplay::from_nits(1000.0)), exposure);
        let peak = 1000.0 / 203.0;
        for (s, h) in sdr.iter().zip(&hdr) {
            match *s < 0.49 {
                true => expect_that!(*h, near(*s, 2e-3)),
                false => expect_that!(*h, ge(*s - 0.03)),
            }
            expect_that!(*h, le(peak + 1e-3));
        }
        expect_that!(hdr.windows(2).all(|w| w[1] > w[0]), eq(true), "{hdr:?}");
        if exposure == 2.0 {
            expect_that!(*hdr.last().unwrap(), gt(2.0));
        }
        // A brighter display shows more, one that ends at white no more than white.
        let more = at(Display::Hdr(HdrDisplay::from_nits(4000.0)), exposure);
        expect_that!(more.last().unwrap(), ge(hdr.last().unwrap()));
        let none = at(Display::Hdr(HdrDisplay { headroom: 0.0 }), exposure);
        expect_that!(none.iter().all(|v| *v <= 1.0 + 1e-4), eq(true));
    }
    expect_that!(HdrDisplay::from_nits(203.0).headroom, eq(0.0));
    expect_that!(HdrDisplay::from_nits(f32::NAN).headroom, eq(0.0));
}

/// Grain in the picture, an edge, and an even part: masking leaves the last be.
#[gtest]
fn masked_sharpening_leaves_what_is_even() {
    let raw = plain_sensor(None, 200, 100, |x, y| {
        let grain = 0.004 * super::tests::noise(y as usize * 200 + x as usize);
        [if x < 100.0 { 0.2 } else { 0.6 } + grain; 3]
    });
    let editor = Editor::new(&raw);
    let of = |masking: f32| {
        let mut params = DevelopParams::default();
        (params.detail.output.amount, params.detail.output.masking) = (2.0, masking);
        editor.render(&params, &View::full(), &quiet()).unwrap()
    };
    let spread = |p: &RgbF32| {
        let even: Vec<f32> = (0..60 * 60)
            .map(|i| p.pixels[((20 + i / 60) * 200 + 10 + i % 60) * 3])
            .collect();
        let mean = even.iter().sum::<f32>() / even.len() as f32;
        (even.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / even.len() as f32).sqrt()
    };
    // How far the edge's bright side goes over what is beyond it.
    let halo = |p: &RgbF32| p.pixels[(50 * 200 + 100) * 3] - p.pixels[(50 * 200 + 130) * 3];
    let plain = editor
        .render(&DevelopParams::default(), &View::full(), &quiet())
        .unwrap();
    let (all, masked) = (of(0.0), of(0.8));
    expect_that!(spread(&all), gt(1.5 * spread(&plain)));
    expect_that!(spread(&masked), lt(1.1 * spread(&plain)));
    expect_that!(halo(&masked), gt(0.7 * halo(&all)));
}

/// A local edit's detail is that of the whole picture where its mask is full, and none where it is not.
#[gtest]
fn a_local_edits_detail_stays_in_its_mask() {
    let raw = photo();
    let editor = Editor::new(&raw);
    let render = |p: &DevelopParams| editor.render(p, &View::full(), &quiet()).unwrap();
    let mut global = DevelopParams::default();
    global.detail.color_noise = 0.8;
    global.detail.luminance_noise = 0.5;
    let (plain, all, local) = (
        render(&DevelopParams::default()),
        render(&global),
        render(&tool("local_noise")),
    );
    let part = |p: &RgbF32, xs: Range<usize>| {
        let rows = p.pixels.chunks_exact(p.width * 3);
        rows.flat_map(|r| r[xs.start * 3..xs.end * 3].to_vec())
            .collect::<Vec<f32>>()
    };
    let same = |a: Vec<f32>, b: Vec<f32>| {
        a.iter()
            .zip(&b)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max)
    };
    expect_that!(same(part(&local, 0..70), part(&all, 0..70)), lt(1e-5));
    expect_that!(same(part(&local, 90..160), part(&plain, 90..160)), lt(1e-5));
    expect_that!(same(part(&all, 0..70), part(&plain, 0..70)), gt(0.01));
    // Less noise reduction than the rest, as well as more.
    let mut less = global.clone();
    less.local.push(LocalEdit {
        mask: half(),
        luminance_noise: -1.0,
        color_noise: -1.0,
        ..LocalEdit::default()
    });
    let less = render(&less);
    expect_that!(same(part(&less, 0..70), part(&plain, 0..70)), lt(1e-5));
    expect_that!(same(part(&less, 90..160), part(&all, 90..160)), lt(1e-5));
}

#[gtest]
fn black_and_white_has_no_colour_in_the_finished_picture() {
    let raw = photo();
    let editor = Editor::new(&raw);
    let view = View::full().space(ColorSpace::LinearSrgb);
    let made = editor
        .render(&tool("black_and_white"), &view, &quiet())
        .unwrap();
    for p in made.pixels.as_chunks::<3>().0 {
        let most = p.iter().copied().fold(f32::MIN, f32::max);
        let least = p.iter().copied().fold(f32::MAX, f32::min);
        assert_that!(most - least, lt(2e-3));
    }
}

/// A shader that knows nothing of a tool is not given a picture that needs it.
#[rstest]
#[case("black_and_white", "black and white")]
#[case("calibration", "calibration")]
#[case("lut", "a lookup table")]
#[case("vignette", "a vignette or grain")]
#[case("grain", "a vignette or grain")]
#[case("local_curve", "a local edit's curve")]
#[case("local_hue", "a local edit's hue")]
#[case("local_noise", "a local edit's detail")]
fn a_shader_is_not_asked_for_what_it_cannot_do(#[case] name: &str, #[case] why: &'static str) {
    let raw = photo();
    let editor = edited(&raw);
    let params = tool(name);
    for output in [Output::Bytes, Output::Light] {
        let stage = editor.stage_as(&params, &View::full(), &quiet(), output);
        assert_that!(stage.unwrap().err(), some(eq(Beyond::Setting(why))));
    }
    let stage = editor.stage(&params, &View::full(), &quiet()).unwrap();
    assert_that!(stage.is_none(), eq(true));
}

/// Sharpening and the HDR spaces are done to light alone. What finishes that light, given the editor's own
/// where there is nothing left to do, gives the editor's own picture.
#[gtest]
fn light_is_finished_as_the_editor_does() -> googletest::Result<()> {
    let raw = photo();
    let editor = Editor::new(&raw);
    let part = View::full().region((10, 5, 20, 12));
    let mut params = DevelopParams::default();
    params.detail.output.amount = 1.0;
    let plain = DevelopParams::default();
    for (params, view) in [(&params, part), (&plain, part.space(ColorSpace::Rec2100Pq))] {
        let bytes = editor.stage_as(params, &view, &quiet(), Output::Bytes)?;
        expect_that!(bytes.err(), some(eq(Beyond::Bytes)));
        let stage = editor.stage_as(params, &view, &quiet(), Output::Light)?;
        let stage = stage.map_err(|why| why.to_string()).or_fail()?;
        // The light of all that the stage wants, which is more than the part if it is to be sharpened.
        let reach = super::detail::output_reach(params.detail.output);
        let (w, h) = stage.size();
        let around = (10 - reach.min(10), 5 - reach.min(5), w, h);
        let around = View::full().region(around).space(view.space);
        let light = editor.render(&plain, &around, &quiet())?;
        let light: Vec<[f32; 3]> = light.pixels.as_chunks::<3>().0.to_vec();
        expect_that!(
            stage.rgb8(light.clone())?,
            eq(&editor.render_rgb8(params, &view, &quiet())?)
        );
        expect_that!(
            stage.rgb16(light.clone())?,
            eq(&editor.render_rgb16(params, &view, &quiet())?)
        );
        expect_that!(stage.rgbf32(light[1..].to_vec()), err(anything()));
        expect_that!(
            stage.rgbf32(light)?,
            eq(&editor.render(params, &view, &quiet())?)
        );
    }
    Ok(())
}

#[test]
fn encoded_light_is_what_curves_see() {
    // The middle of a local curve through 0.2 to 0.8 is where it was.
    let raw = plain_sensor(None, 40, 40, |_, _| [color::srgb_decode(0.5); 3]);
    let mut params = tool("local_curve");
    params.display = Display::Linear;
    params.local[0].mask = Mask::default();
    let editor = Editor::new(&raw);
    let view = View::full();
    let with = editor.render(&params, &view, &quiet()).unwrap();
    params.local.clear();
    let without = editor.render(&params, &view, &quiet()).unwrap();
    let encoded = |p: &RgbF32| color::srgb_encode(p.pixels[0]);
    let want = 0.2 + 0.6 * encoded(&without);
    assert_that!(encoded(&with), near(want, 2e-3));
}

/// What an overlay shows is what the edit does: by its shapes, and by brightness besides.
#[rstest]
fn an_overlay_is_where_the_edit_is(
    #[values(false, true)] ranged: bool,
    #[values(None, Some(97))] longest: Option<usize>,
) {
    let raw = photo();
    let mut params = DevelopParams::default();
    params.frame.angle = 4.0;
    // Exposure alone, and nothing that bends it: how much of it there is can be told.
    params.display = Display::Linear;
    params.sensor.highlights = Highlights::Pixel;
    let plain = params.clone();
    params.local.push(LocalEdit::default());
    params.local.push(LocalEdit {
        mask: Mask {
            shapes: vec![Shape {
                join: Join::Add,
                kind: Kind::Polygon {
                    points: vec![[0.2, 0.1], [0.9, 0.3], [0.5, 0.9]],
                    feather: 0.1,
                },
            }],
            luminance: ranged.then_some(LuminanceRange {
                least: 0.5,
                most: 1.0,
                feather: 0.1,
            }),
            ..Mask::default()
        },
        exposure: 1.0,
        ..LocalEdit::default()
    });
    let mut editor = Editor::new(&raw);
    let view = View {
        longest,
        ..View::full()
    };
    let overlay = editor.render_mask(&params, 1, &view, &quiet()).unwrap();
    let of = |p: &DevelopParams| editor.render(p, &view, &quiet()).unwrap();
    let (with, without) = (of(&params), of(&plain));
    assert_that!(
        (overlay.width, overlay.height),
        eq((with.width, with.height))
    );
    let mut seen = [0; 2];
    for (i, v) in overlay.data.iter().enumerate() {
        let (a, b) = (without.pixels[i * 3 + 1], with.pixels[i * 3 + 1]);
        if a < 0.02 {
            continue;
        }
        let part = (b / a).log2();
        assert_that!(part, near(f32::from(*v) / 255.0, 0.01), "pixel {i}");
        seen[usize::from(*v > 0)] += 1;
    }
    assert_that!(seen, each(gt(300)));
    // A part of it, without room to keep anything.
    editor.set_cache_limit(0);
    let part = view.region((20, 10, 40, 30));
    let part = editor.render_mask(&params, 1, &part, &quiet()).unwrap();
    for (y, row) in part.data.as_chunks::<40>().0.iter().enumerate() {
        let at = (10 + y) * overlay.width + 20;
        assert_that!(row[..], eq(&overlay.data[at..at + 40]));
    }
    assert_that!(
        editor.render_mask(&params, 2, &view, &quiet()),
        err(anything())
    );
}

/// An overlay taller than what is made at once is the same as in short parts.
#[googletest::test]
fn an_overlay_of_a_tall_photo_goes_on_below() {
    let light = |_: f32, y: f32| [(y * 0.05).sin().abs(); 3];
    let raw = sensor(Some(Cfa::bayer(RGGB)), 16, 1200, light);
    let mut params = DevelopParams::default();
    params.local.push(LocalEdit {
        mask: Mask {
            luminance: Some(LuminanceRange {
                least: 0.5,
                most: 1.0,
                feather: 0.3,
            }),
            ..Mask::default()
        },
        exposure: 1.0,
        ..LocalEdit::default()
    });
    let mut editor = Editor::new(&raw);
    editor.set_cache_limit(0);
    let of = |view: &View| editor.render_mask(&params, 0, view, &quiet()).unwrap();
    let whole = of(&View::full());
    let parts: Vec<u8> = (0..12)
        .flat_map(|k| of(&View::full().region((0, k * 100, 16, 100))).data)
        .collect();
    expect_true!(whole.data == parts);
    expect_true!(whole.data.contains(&0) && whole.data.contains(&255));
}

/// What the tools promise together: an edit that uses all of them, in perspective, turned and
/// cropped, is the same picture whole, in tiles of any cut and after it was saved, at every size.
#[rstest]
fn an_edit_with_every_tool_is_the_same_in_tiles_and_after_saving(
    #[values(None, Some(150), Some(64))] longest: Option<usize>,
    #[values(None, Some([0.2, 0.15, 0.6, 0.7]))] crop: Option<[f32; 4]>,
) {
    let raw = photo();
    let mut params = everything();
    params.frame.horizontal = -0.3;
    params.frame.crop = crop;
    for name in ["calibration", "lut", "local_curve", "local_noise"] {
        let one = tool(name);
        if name == "calibration" {
            params.color.calibration = one.color.calibration;
        }
        params.color.lut = one.color.lut.or(params.color.lut);
        params.local.extend(one.local);
    }
    let points = vec![[0.3, 0.3], [0.5, 0.7], [0.8, 0.4]];
    let painted = [
        Kind::Airbrush {
            points: points.clone(),
            flow: vec![0.9, 0.3, 0.7],
            radius: 0.1,
            feather: 0.7,
        },
        Kind::Polygon {
            points: points.clone(),
            feather: 0.03,
        },
    ];
    for kind in painted {
        let mut local = LocalEdit {
            hue: 0.3,
            sharpness: 1.0,
            exposure: 0.5,
            ..LocalEdit::default()
        };
        local.mask.shapes.push(Shape {
            join: Join::Add,
            kind,
        });
        params.local.push(local);
    }
    params.effects.vignette.amount = -0.5;
    params.effects.grain.amount = 0.5;
    params.detail.capture.masking = 0.4;
    params.detail.output.masking = 0.3;
    params.spots.push(Spot {
        at: [0.6, 0.3],
        from: [0.7, 0.35],
        radius: 0.03,
        ..Spot::default()
    });
    params.strokes.push(Stroke {
        points: vec![[0.2, 0.6], [0.45, 0.65]],
        from: [0.2, 0.75],
        radius: 0.02,
        ..Stroke::default()
    });
    let view = View {
        longest,
        ..View::full()
    };
    let whole = edited(&raw).render(&params, &view, &quiet()).unwrap();
    let saved = DevelopParams::from_json(&params.to_json()).unwrap();
    assert_that!(saved, eq(&params));
    #[cfg(feature = "metadata")]
    {
        let mut xmp = crate::metadata::Xmp::default();
        xmp.set_recipe(&params);
        let read = crate::metadata::Xmp::parse(xmp.to_packet().unwrap().as_bytes()).unwrap();
        assert_that!(read.recipe().unwrap(), some(eq(&params)));
    }
    let mut tight = edited(&raw);
    tight.set_cache_limit(0);
    // Cut where nothing lines up, so that masks, spots and strokes all cross an edge.
    let cuts = |n: usize| [0, n / 5, n / 2 + 1, n - n / 7, n];
    let mut off = 0.0f32;
    for ys in cuts(whole.height).windows(2) {
        for xs in cuts(whole.width).windows(2) {
            let region = (xs[0], ys[0], xs[1] - xs[0], ys[1] - ys[0]);
            let part = tight
                .render(&saved, &view.region(region), &quiet())
                .unwrap();
            for (y, row) in part.pixels.chunks_exact(region.2 * 3).enumerate() {
                let at = ((region.1 + y) * whole.width + region.0) * 3;
                let each = row.iter().zip(&whole.pixels[at..]);
                off = each.map(|(a, b)| (a - b).abs()).fold(off, f32::max);
            }
        }
    }
    assert_that!(off, le(1.0 / 50_000.0));
}

/// A face is where its pixels are, however the picture is turned, leaned, cropped and sized.
#[cfg(feature = "metadata")]
#[gtest]
#[rstest]
fn a_region_goes_where_its_pixels_go(
    #[values(1, 2, 3, 4, 5, 6, 7, 8)] orientation: u16,
    #[values(None, Some(120))] longest: Option<usize>,
) {
    use crate::metadata::{Region, Regions};
    let (w, h) = (300usize, 200usize);
    // Bright from 180 to 220 across and 60 to 90 down.
    let inside = |x: usize, y: usize| (180..220).contains(&x) && (60..90).contains(&y);
    let mut raw = plain_sensor(None, w, h, |x, y| {
        [if inside(x as usize, y as usize) {
            0.8
        } else {
            0.0
        }; 3]
    });
    raw.orientation = orientation;
    let mut regions = Regions::new(w as u32, h as u32);
    let size = [40.0 / 300.0, 30.0 / 200.0];
    regions.list.push(Region::face(
        200.0 / 300.0,
        75.0 / 200.0,
        size[0],
        size[1],
        Some("Ada"),
    ));
    regions.list.push(Region::new(0.01, 0.99, 0.01, 0.01));
    let mut params = DevelopParams::default();
    params.frame.angle = 7.0;
    params.frame.vertical = 0.2;
    params.frame.crop = Some([0.15, 0.15, 0.75, 0.75]);
    let view = View {
        longest,
        ..View::full()
    };
    let editor = Editor::new(&raw);
    let picture = editor.render(&params, &view, &quiet()).unwrap();
    let moved = editor.regions(&params, &view, &regions).unwrap();
    expect_that!(
        moved.size,
        some(eq((picture.width as u32, picture.height as u32)))
    );
    // The corner's is cropped away.
    assert_that!(moved.list, len(eq(1)));
    let mut ends = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
    for (i, p) in picture.pixels.as_chunks::<3>().0.iter().enumerate() {
        if p[1] > 0.4 {
            for (end, v) in ends.iter_mut().zip([i % picture.width, i / picture.width]) {
                *end = [end[0].min(v as f64), end[1].max(v as f64 + 1.0)];
            }
        }
    }
    let face = &moved.list[0];
    expect_that!(face.name.as_deref(), some(eq("Ada")));
    let sizes = [picture.width, picture.height].map(|n| n as f64);
    for (k, (middle, size)) in [(face.x, face.width), (face.y, face.height)]
        .iter()
        .enumerate()
    {
        let [from, to] = [middle - size / 2.0, middle + size / 2.0].map(|v| v * sizes[k]);
        expect_that!(from, near(ends[k][0], 2.0));
        expect_that!(to, near(ends[k][1], 2.0));
    }
    // And in a part of the view alone.
    let region = (
        picture.width / 4,
        picture.height / 5,
        picture.width / 2,
        picture.height / 2,
    );
    let part = editor
        .regions(&params, &view.region(region), &regions)
        .unwrap();
    if let Some(one) = part.list.first() {
        let x = region.0 as f64 + one.x * region.2 as f64;
        expect_that!(x, le(ends[0][1]));
        expect_that!(x, ge(ends[0][0]));
    }
}
