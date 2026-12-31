//! The card's pictures against the editor's own.

mod card;
#[path = "../../photo.rs"]
mod photo;

use card::any_card;

use fcs_raw::edit::{
    Alpha, Control, Curve, DevelopParams, Display, Editor, Filmic, HdrDisplay, Highlights,
    HueRange, Join, Kind, LocalEdit, LuminanceRange, Mask, Rendering, Shape, Tint, View,
    stage::Beyond,
};
use fcs_raw::{ColorSpace, Raw, Rgb8};
use fcs_raw_gpu::{Fallback, Gpu};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

fn photo() -> Raw {
    fcs_raw::decode(&photo::dng()).unwrap()
}

/// How far apart two pictures are at the most, and how many samples are apart at all.
fn apart(a: &Rgb8, b: &Rgb8) -> (u8, usize) {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let off = a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b));
    (off.clone().max().unwrap(), off.filter(|&v| v > 0).count())
}

fn local(kind: Kind, change: impl FnOnce(&mut LocalEdit)) -> LocalEdit {
    let mut edit = LocalEdit::default();
    edit.mask = Mask::default();
    edit.mask.shapes.push(Shape {
        join: Join::Add,
        kind,
    });
    change(&mut edit);
    edit
}

fn round() -> Kind {
    Kind::Radial {
        centre: [0.6, 0.5],
        radii: [0.4, 0.5],
        angle: 20.0,
        feather: 0.7,
    }
}

type Change = (&'static str, fn(&mut DevelopParams));

const CHANGES: [Change; 30] = [
    ("nothing", |_| {}),
    ("exposure", |p| p.exposure = 1.7),
    ("darker", |p| p.exposure = -2.0),
    ("calibrated", |p| p.rendering = Rendering::Calibrated),
    ("neutral", |p| p.rendering = Rendering::Neutral),
    ("clipped", |p| p.sensor.highlights = Highlights::Clip),
    ("spatial", |p| {
        (p.sensor.highlights, p.exposure) = (Highlights::Spatial, -1.0)
    }),
    ("linear", |p| p.display = Display::Linear),
    ("filmic", |p| p.display = Display::Filmic(Filmic::default())),
    ("agx", |p| p.display = Display::Agx),
    ("aces", |p| p.display = Display::Aces),
    ("hdr", |p| {
        (p.display, p.exposure) = (Display::Hdr(HdrDisplay::from_nits(1000.0)), 1.5)
    }),
    ("hdr curves", |p| {
        p.display = Display::Hdr(HdrDisplay::from_nits(4000.0));
        p.curves.master = Curve(vec![[0.0, 0.05], [0.4, 0.3], [1.0, 0.95]]);
        (p.rendering, p.color.saturation) = (Rendering::Neutral, 0.3);
    }),
    ("sharpened", |p| {
        (p.detail.output.amount, p.detail.output.radius) = (1.0, 1.5);
        p.exposure = 0.5;
    }),
    ("tones", |p| {
        (p.tone.contrast, p.tone.highlights, p.tone.shadows) = (0.6, -0.8, 0.9);
        (p.tone.whites, p.tone.blacks) = (0.5, -0.7);
    }),
    ("presence", |p| {
        (p.tone.texture, p.tone.clarity, p.tone.dehaze) = (0.7, -0.6, 0.8)
    }),
    ("haze", |p| p.tone.dehaze = -0.7),
    ("curves", |p| {
        p.curves.master = Curve(vec![[0.0, 0.05], [0.4, 0.3], [1.0, 0.95]]);
        p.curves.channels[2] = Curve(vec![[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]]);
        p.curves.parametric.shadows = 0.5;
    }),
    ("mixer", |p| {
        for (i, m) in p.color.mixer.iter_mut().enumerate() {
            let v = i as f32 / 4.0 - 0.9;
            (m.hue, m.saturation, m.luminance) = (v, -v, v);
        }
    }),
    ("vibrance", |p| {
        (p.color.vibrance, p.color.saturation) = (0.8, 0.2)
    }),
    ("dull", |p| {
        (p.color.vibrance, p.color.saturation) = (-0.8, -0.3)
    }),
    ("grading", |p| {
        let mut tint = Tint::default();
        (tint.hue, tint.saturation, tint.luminance) = (210.0, 0.8, 0.2);
        p.color.grading.shadows = tint;
        tint.hue = 40.0;
        p.color.grading.highlights = tint;
        p.color.grading.balance = 0.4;
    }),
    ("frame", |p| (p.frame.angle, p.exposure) = (7.0, 0.5)),
    ("corners", |p| p.optics.corners = 0.8),
    ("a mask upright", |p| {
        p.frame.orientation = Some(6);
        p.local = vec![local(round(), |e| e.exposure = 1.0)];
    }),
    ("a mask", |p| {
        p.local = vec![local(round(), |e| {
            (e.exposure, e.warmth, e.tint, e.saturation) = (1.0, 0.8, -0.5, 0.6);
            (e.tone.shadows, e.tone.clarity, e.tone.dehaze) = (0.7, 0.8, 0.4);
        })]
    }),
    ("masks by colour", |p| {
        let light = local(round(), |e| {
            e.exposure = -1.0;
            e.mask.luminance = Some(LuminanceRange {
                least: 0.3,
                most: 0.7,
                feather: 0.2,
            });
            e.mask.invert = true;
        });
        let hue = local(round(), |e| {
            e.saturation = -0.8;
            e.mask.hue = Some(HueRange {
                hue: 40.0,
                width: 50.0,
                feather: 30.0,
            });
        });
        p.local = vec![light, hue];
    }),
    ("shapes joined", |p| {
        let mut edit = local(round(), |e| e.exposure = 1.2);
        let line = Kind::Linear {
            from: [0.2, 0.1],
            to: [0.8, 0.7],
        };
        let mut hard = round();
        if let Kind::Radial {
            feather, centre, ..
        } = &mut hard
        {
            (*feather, *centre) = (0.0, [0.4, 0.4]);
        }
        for (join, kind) in [(Join::Intersect, line), (Join::Subtract, hard)] {
            edit.mask.shapes.push(Shape { join, kind });
        }
        let stroke = Kind::Brush {
            points: vec![[0.2, 0.3], [0.5, 0.4], [0.7, 0.8]],
            radius: 0.1,
            feather: 0.5,
        };
        let mut all = LocalEdit::default();
        all.exposure = -0.5;
        p.local = vec![edit, local(stroke, |e| e.saturation = -1.0), all];
    }),
    ("another's mask", |p| {
        let name = "face".to_owned();
        p.local = vec![local(Kind::Alpha { name }, |e| e.exposure = 1.0)];
    }),
    ("all together", |p| {
        p.exposure = 0.7;
        p.sensor.highlights = Highlights::Spatial;
        (p.tone.shadows, p.tone.clarity, p.tone.contrast) = (0.8, 0.5, 0.3);
        p.curves.parametric.highlights = -0.4;
        (p.color.vibrance, p.color.mixer[1].hue) = (0.4, 0.5);
        p.local = vec![local(round(), |e| (e.exposure, e.tone.shadows) = (0.6, -0.5)); 20];
        p.local.iter_mut().for_each(|e| e.mask.amount = 0.05);
    }),
];

#[test]
fn the_card_is_at_most_a_level_from_the_editor() {
    let gpu = any_card();
    let Some(name) = gpu.name() else {
        // `FCS_RAW_GPU=1` where there has to be one.
        let wanted = std::env::var("FCS_RAW_GPU").is_ok_and(|v| v == "1");
        assert!(!wanted, "no card");
        eprintln!("no graphics card: nothing compared");
        return;
    };
    let mut editor = Editor::new(photo());
    let ramp = (0..64).map(|i| i as f32 / 63.0).collect();
    editor.set_alpha("face", Some(Alpha::new(8, 8, ramp).unwrap()));
    let control = Control::default();
    let part = View::full().region((40, 30, 141, 111));
    let spaces = [
        View::full(),
        View::fit(140).space(ColorSpace::DisplayP3),
        part.space(ColorSpace::AdobeRgb),
        part.space(ColorSpace::LinearProPhoto),
    ];
    let mut worst = 0;
    for (what, change) in CHANGES {
        let mut params = DevelopParams::default();
        change(&mut params);
        for view in &spaces {
            // The card's first, or it would be of light the editor had ready.
            let done = gpu.render_rgb8(&editor, &params, view, &control).unwrap();
            assert_eq!(done.fallback, None, "{what} was not done by {name}");
            let own = editor.render_rgb8(&params, view, &control).unwrap();
            let (most, count) = apart(&own, &done.image);
            println!(
                "{what}, {:?}: {most} at most, {count} of {}",
                view.space,
                own.pixels.len()
            );
            worst = worst.max(most);
        }
    }
    assert!(worst <= 1, "{worst} levels apart");
}

/// Vulkan's loader 1.4.341 for Linux crashed at that now and then.
#[test]
fn cards_can_be_opened_at_once() {
    let names = std::thread::scope(|s| {
        let all = [(); 8].map(|()| s.spawn(|| any_card().name()));
        all.map(|one| one.join().unwrap())
    });
    assert!(names.iter().all(|name| *name == names[0]), "{names:?}");
}

/// How far `made` is from `own` at the most, for each sample of what it is or of white if that is more.
fn strays(own: &[f32], made: &[f32]) -> f32 {
    assert_eq!(own.len(), made.len());
    let off = own.iter().zip(made);
    off.map(|(a, b)| (a - b).abs() / a.abs().max(1.0))
        .fold(0.0, f32::max)
}

#[test]
fn light_and_16_bits_are_the_editors() {
    let gpu = any_card();
    if gpu.name().is_none() {
        return;
    }
    let mut editor = Editor::new(photo());
    let ramp = (0..64).map(|i| i as f32 / 63.0).collect();
    editor.set_alpha("face", Some(Alpha::new(8, 8, ramp).unwrap()));
    let control = Control::default();
    let part = View::full().region((40, 30, 141, 111));
    let mut worst = (0.0f32, 0);
    for (what, change) in CHANGES {
        let mut params = DevelopParams::default();
        change(&mut params);
        for view in [
            View::fit(140).space(ColorSpace::Rec2100Pq),
            part.space(ColorSpace::Rec2100Hlg),
            part.space(ColorSpace::LinearRec2020),
            View::full(),
        ] {
            let done = gpu.render(&editor, &params, &view, &control).unwrap();
            assert_eq!(done.fallback, None, "{what}");
            let own = editor.render(&params, &view, &control).unwrap();
            let stray = strays(&own.pixels, &done.image.pixels);
            let done = gpu.render_rgb16(&editor, &params, &view, &control);
            let done = done.unwrap();
            assert_eq!(done.fallback, None, "{what}");
            let own = editor.render_rgb16(&params, &view, &control).unwrap();
            let pairs = own.pixels.iter().zip(&done.image.pixels);
            let most = pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            println!("{what}, {:?}: {stray:.1e}, {most} of 65535", view.space);
            worst = (worst.0.max(stray), worst.1.max(most));
        }
    }
    println!("at most {:.1e} and {} of 65535", worst.0, worst.1);
    assert!(worst.0 <= 1e-4 && worst.1 <= 64, "{worst:?}");
}

prop_compose! {
    fn number()(v in prop_oneof![Just(-1.0f32), Just(0.0), Just(1.0), -1.0f32..=1.0]) -> f32 { v }
}

fn curve() -> impl Strategy<Value = Curve> {
    let end = 0.0f32..=1.0;
    let points = (end.clone(), end.clone(), end.clone(), end)
        .prop_map(|(a, b, c, d)| Curve(vec![[0.0, a], [0.1 + 0.8 * b, c], [1.0, d]]));
    prop_oneof![Just(Curve::default()), points]
}

fn display() -> impl Strategy<Value = Display> {
    prop_oneof![
        Just(DevelopParams::default().display),
        Just(Display::Linear),
        Just(Display::Agx),
        Just(Display::Aces),
        (1.0f32..16.0).prop_map(|white| {
            Display::Filmic(Filmic {
                white,
                ..Filmic::default()
            })
        }),
        (203.0f32..10_000.0).prop_map(|nits| Display::Hdr(HdrDisplay::from_nits(nits))),
    ]
}

fn shape() -> impl Strategy<Value = Kind> {
    let place = || prop::array::uniform2(-0.5f32..1.5);
    prop_oneof![
        (place(), place()).prop_map(|(from, to)| Kind::Linear { from, to }),
        (
            place(),
            prop::array::uniform2(0.001f32..2.0),
            -360.0f32..360.0,
            0.0f32..=1.0
        )
            .prop_map(|(centre, radii, angle, feather)| Kind::Radial {
                centre,
                radii,
                angle,
                feather
            }),
    ]
}

fn local_edit() -> impl Strategy<Value = LocalEdit> {
    let ranges = (any::<[bool; 3]>(), prop::array::uniform4(0.0f32..=1.0));
    (
        shape(),
        prop::array::uniform8(number()),
        -5.0f32..=5.0,
        ranges,
    )
        .prop_map(|(kind, v, exposure, ([light, hue, invert], r))| {
            local(kind, |e| {
                e.exposure = exposure;
                (e.warmth, e.tint, e.saturation) = (v[0], v[1], v[2]);
                (e.tone.shadows, e.tone.highlights, e.tone.contrast) = (v[3], v[4], v[5]);
                (e.tone.clarity, e.tone.dehaze) = (v[6], v[7]);
                e.mask.invert = invert;
                e.mask.luminance = light.then_some(LuminanceRange {
                    least: r[0].min(r[1]),
                    most: r[0].max(r[1]),
                    feather: r[2],
                });
                e.mask.hue = hue.then_some(HueRange {
                    hue: r[0] * 360.0,
                    width: r[1] * 180.0,
                    feather: r[2] * 180.0,
                });
            })
        })
}

/// Settings from end to end of what they may be, for all that the card does.
fn settings() -> impl Strategy<Value = DevelopParams> {
    let highlights = prop_oneof![
        Just(Highlights::Clip),
        Just(Highlights::Pixel),
        Just(Highlights::Spatial)
    ];
    let rendering = prop_oneof![
        Just(DevelopParams::default().rendering),
        Just(Rendering::Calibrated),
        Just(Rendering::Neutral)
    ];
    let tone = prop::array::uniform8(number());
    let mixer = prop::collection::vec(prop::array::uniform3(number()), 8);
    let grading = prop::array::uniform4((0.0f32..=360.0, 0.0f32..=1.0, number()));
    let color = (number(), number(), mixer, grading, number());
    let frame = (-45.0f32..=45.0, prop::option::of(1u16..=8), number());
    let sharp = prop_oneof![Just((0.0f32, 1.0f32)), (0.0f32..=2.0, 0.3f32..=3.0)];
    let curves = (curve(), curve(), prop::array::uniform4(number()));
    let whole = (-8.0f32..=8.0, highlights, rendering, display());
    let locals = prop::collection::vec(local_edit(), 0..4);
    (whole, tone, color, frame, sharp, curves, locals).prop_map(
        |((exposure, highlights, rendering, display), t, color, frame, sharp, curves, locals)| {
            let mut p = DevelopParams::default();
            (p.exposure, p.sensor.highlights) = (exposure, highlights);
            (p.rendering, p.display) = (rendering, display);
            (p.tone.contrast, p.tone.highlights, p.tone.shadows) = (t[0], t[1], t[2]);
            (p.tone.whites, p.tone.blacks, p.tone.texture) = (t[3], t[4], t[5]);
            (p.tone.clarity, p.tone.dehaze) = (t[6], t[7]);
            (p.color.saturation, p.color.vibrance) = (color.0, color.1);
            for (m, v) in p.color.mixer.iter_mut().zip(color.2) {
                (m.hue, m.saturation, m.luminance) = (v[0], v[1], v[2]);
            }
            let g = &mut p.color.grading;
            let tints = [
                &mut g.shadows,
                &mut g.midtones,
                &mut g.highlights,
                &mut g.global,
            ];
            for (tint, v) in tints.into_iter().zip(color.3) {
                (tint.hue, tint.saturation, tint.luminance) = v;
            }
            g.balance = color.4;
            (p.frame.angle, p.frame.orientation, p.optics.corners) = frame;
            (p.detail.output.amount, p.detail.output.radius) = sharp;
            (p.curves.master, p.curves.channels[1]) = (curves.0, curves.1);
            let c = &mut p.curves.parametric;
            (c.shadows, c.darks, c.lights, c.highlights) =
                (curves.2[0], curves.2[1], curves.2[2], curves.2[3]);
            p.local = locals;
            p
        },
    )
}

/// How far the editor's own picture moves when settings do by a hundred-thousandth. Where haze is taken out
/// of the dark and what is left is made thousands of times as bright, that is as far as rounding takes the
/// card's: its logarithms are good to a few parts in a million.
fn moved(editor: &Editor, params: &DevelopParams, view: &View) -> f32 {
    let render = |params: &DevelopParams| editor.render(params, view, &Control::default()).unwrap();
    let own = render(params).pixels;
    let by = |by: f32| {
        let mut params = params.clone();
        let mut edit = LocalEdit::default();
        (edit.warmth, edit.exposure, edit.tone.dehaze) = (by, by, by);
        (edit.tone.texture, edit.tone.clarity) = (by, by);
        params.local.push(edit);
        if let Display::Filmic(film) = &mut params.display {
            (film.toe, film.shoulder) = (film.toe + by, film.shoulder + by);
        }
        strays(&own, &render(&params).pixels)
    };
    by(1e-5).max(by(-1e-5))
}

/// Any settings at once, and pictures down to a pixel and to a row, whose sizes are not a workgroup's.
/// `FCS_RAW_GPU_CASES` has it try more.
#[test]
fn any_settings_and_sizes_are_the_editors() {
    let gpu = any_card();
    if gpu.name().is_none() {
        return;
    }
    let editor = Editor::new(photo());
    let control = Control::default();
    let cases = std::env::var("FCS_RAW_GPU_CASES").map_or(200, |n| n.parse().unwrap());
    let config = Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    };
    let spaces = prop::sample::select(vec![
        ColorSpace::Srgb,
        ColorSpace::DisplayP3,
        ColorSpace::AdobeRgb,
        ColorSpace::LinearRec2020,
        ColorSpace::Rec2100Pq,
        ColorSpace::Rec2100Hlg,
    ]);
    let sizes = prop_oneof![1usize..4, 7usize..10, 1usize..70];
    let part = (0.0f64..1.0, 0.0f64..1.0, sizes.clone(), sizes);
    let longest = prop::option::of(1usize..300);
    let all = (settings(), spaces, longest, prop::option::of(part));
    let worst = std::cell::Cell::new((0u8, 0.0f32));
    let touchy = std::cell::Cell::new(0);
    // The same ones each time.
    let random = TestRng::deterministic_rng(RngAlgorithm::ChaCha);
    let mut runner = TestRunner::new_with_rng(config, random);
    let done = runner.run(&all, |(params, space, longest, part)| {
        let whole = longest.map_or(View::full(), View::fit).space(space);
        let mut view = whole;
        let (w, h) = editor.size(&params, longest).unwrap();
        if let Some((x, y, pw, ph)) = part {
            let (pw, ph) = (pw.min(w), ph.min(h));
            let at = |v: f64, n: usize| (v * (n + 1) as f64) as usize;
            view = view.region((at(x, w - pw), at(y, h - ph), pw, ph));
        }
        let made = gpu.render(&editor, &params, &view, &control).unwrap();
        prop_assert_eq!(made.fallback, None);
        let own = editor.render(&params, &view, &control).unwrap();
        let stray = strays(&own.pixels, &made.image.pixels);
        let made = gpu.render_rgb8(&editor, &params, &view, &control).unwrap();
        prop_assert_eq!(made.fallback, None);
        let own = editor.render_rgb8(&params, &view, &control).unwrap();
        let (most, _) = apart(&own, &made.image);
        let (a, b) = worst.get();
        worst.set((a.max(most), b.max(stray)));
        // The first step of Adobe RGB's power from black is two levels.
        let step = if space == ColorSpace::AdobeRgb { 2 } else { 1 };
        if most > step || stray > 1e-4 {
            touchy.set(touchy.get() + 1);
            // Of the whole picture: a pixel of it alone may be one that does not move.
            let moved = moved(&editor, &params, &whole);
            prop_assert!(most <= step || moved > 1e-5, "{most} levels apart, {moved}");
            prop_assert!(stray <= 100.0 * moved, "{stray} apart, {moved}");
        }
        Ok(())
    });
    let (worst, touchy) = (worst.get(), touchy.get());
    println!("{cases} settings: {worst:?} at the most, {touchy} of them touchy");
    assert!(touchy * 5 <= cases);
    done.unwrap();
}

/// Floats do not clip, whatever is asked for: what is over white stays. A part of the picture, by an
/// editor that has no more of it.
#[test]
fn a_photo_of_floats_is_the_same_too() {
    let gpu = any_card();
    if gpu.name().is_none() {
        return;
    }
    let mut raw = photo();
    raw.floats = Some(raw.data.iter().map(|&v| f32::from(v) * 3.0).collect());
    let editor = Editor::new(raw);
    let mut params = DevelopParams::default();
    (params.exposure, params.sensor.highlights) = (-1.0, Highlights::Clip);
    let view = View::full().region((140, 30, 161, 111));
    let control = Control::default();
    let done = gpu.render_rgb8(&editor, &params, &view, &control).unwrap();
    assert!(done.on_gpu());
    let own = editor.render_rgb8(&params, &view, &control).unwrap();
    assert!(apart(&own, &done.image).0 <= 1);
}

/// What the card holds is of the editor and the mask it was made for.
#[test]
fn another_mask_or_editor_is_not_taken_for_the_last() {
    let gpu = any_card();
    if gpu.name().is_none() {
        return;
    }
    let mut params = DevelopParams::default();
    let name = "face".to_owned();
    params.local = vec![local(Kind::Alpha { name }, |e| e.exposure = 2.0)];
    let mask = |v: f32| Some(Alpha::new(1, 1, vec![v]).unwrap());
    let (view, control) = (View::fit(100), Control::default());
    let same = |editor: &Editor| {
        let own = editor.render_rgb8(&params, &view, &control).unwrap();
        let done = gpu.render_rgb8(editor, &params, &view, &control).unwrap();
        assert!(done.on_gpu() && apart(&own, &done.image).0 <= 1);
    };
    let (mut one, mut other) = (Editor::new(photo()), Editor::new(photo()));
    one.set_alpha("face", mask(1.0));
    same(&one);
    one.set_alpha("face", mask(0.0));
    same(&one);
    other.set_alpha("face", mask(1.0));
    same(&other);
}

#[test]
fn what_a_card_cannot_do_the_editor_does() {
    let editor = Editor::new(photo());
    let (view, control) = (View::fit(100), Control::default());
    let mut params = DevelopParams::default();
    let own = |p: &DevelopParams| editor.render_rgb8(p, &view, &control).unwrap();
    let none = Gpu::none();
    assert_eq!(none.name(), None);
    let done = none.render_rgb8(&editor, &params, &view, &control).unwrap();
    assert!(!done.on_gpu());
    assert_eq!(done.image, own(&params));
    // Gains of a photo's own for each place are the editor's alone: here one, of a half.
    let mut gains = Vec::new();
    (0..2).for_each(|_| gains.extend(1u32.to_le_bytes()));
    gains.extend([1.0f64, 1.0, 0.0, 0.0].map(f64::to_le_bytes).concat());
    gains.extend(1u32.to_le_bytes());
    let light = [0.2f32, 0.2, 0.2, 0.2, 0.2, 0.5];
    gains.extend(light.map(f32::to_le_bytes).concat());
    let with = photo::dng_with(vec![(52525, 7, gains.len(), gains)]);
    let gained = Editor::new(fcs_raw::decode(&with).unwrap());
    let done = any_card().render_rgb8(&gained, &params, &view, &control);
    let done = done.unwrap();
    assert!(!done.on_gpu());
    assert_ne!(done.image, own(&params));
    // Black and white is too, which is said.
    params.color.black_and_white = Some(Default::default());
    let gpu = any_card();
    let done = gpu.render_rgb8(&editor, &params, &view, &control).unwrap();
    assert_eq!(done.image, own(&params));
    let why = match gpu.name() {
        Some(_) => Fallback::Beyond(Beyond::Setting("black and white")),
        None => Fallback::NoCard,
    };
    assert_eq!(done.fallback, Some(why));
    // A picture that the editor would not keep.
    params.color.black_and_white = None;
    let mut small = Editor::new(photo());
    small.set_cache_limit(1000);
    let done = gpu.render_rgb8(&small, &params, &view, &control).unwrap();
    assert_eq!(done.image, own(&params));
    if gpu.name().is_some() {
        assert_eq!(done.fallback, Some(Fallback::Beyond(Beyond::Size)));
    }
    // Errors are the editor's too.
    params.exposure = f32::NAN;
    assert!(
        Gpu::new()
            .render_rgb8(&editor, &params, &view, &control)
            .is_err()
    );
}

#[test]
fn a_cancelled_render_is_an_error() {
    let editor = Editor::new(photo());
    let stop = true.into();
    let control = Control::default().cancel(&stop);
    let done = Gpu::new().render_rgb8(&editor, &DevelopParams::default(), &View::full(), &control);
    assert!(matches!(done, Err(fcs_raw::Error::Cancelled(_))));
}
