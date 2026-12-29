//! The card's pictures against the editor's own.

#[path = "../../photo.rs"]
mod photo;

use fcs_raw::edit::{
    Alpha, Control, Curve, DevelopParams, Display, Editor, Filmic, Highlights, HueRange, Join,
    Kind, LocalEdit, LuminanceRange, Mask, Rendering, Shape, Tint, View,
};
use fcs_raw::{ColorSpace, Raw, Rgb8};
use fcs_raw_gpu::Gpu;

/// The computer's card, or else a processor that acts as one, as CI's do.
fn any_card() -> Gpu {
    let gpu = Gpu::new();
    if gpu.name().is_some() {
        return gpu;
    }
    let instance = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    let instance = wgpu::Instance::new(instance);
    let opened = pollster::block_on(async {
        let adapter = instance.request_adapter(&Default::default()).await.ok()?;
        let wanted = wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        };
        adapter.request_device(&wanted).await.ok()
    });
    opened.map_or(Gpu::none(), |(device, queue)| Gpu::on(device, queue))
}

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

const CHANGES: [Change; 27] = [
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
            assert!(done.on_gpu, "{what} was not done by {name}");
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
    assert!(done.on_gpu);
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
        assert!(done.on_gpu && apart(&own, &done.image).0 <= 1);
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
    assert!(!done.on_gpu);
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
    assert!(!done.on_gpu);
    assert_ne!(done.image, own(&params));
    // Sharpening for output is too.
    (params.detail.output.amount, params.detail.output.radius) = (1.0, 1.0);
    let done = Gpu::new().render_rgb8(&editor, &params, &view, &control);
    let done = done.unwrap();
    assert!(!done.on_gpu);
    assert_eq!(done.image, own(&params));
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
