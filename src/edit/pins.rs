//! Every stage of the editor, one at a time and together, gives what it gave: see
//! [`crate::pinned`].

use super::frame::Frame;
use super::look::{Given, Look};
use super::mask::Ready;
use super::optics::Lens;
use super::tests::{RGGB, scene, sensor, x_trans};
use super::*;
use crate::dng::opcodes::{Radial, Warp};
use crate::pinned::{chance, gist, pinned, runs};
use crate::{Cfa, Rect};

/// Noise from `least` up by at most 1.
fn grain(least: f32) -> impl Fn(usize) -> f32 {
    move |i| least + chance(i) as f32 / u32::MAX as f32
}

fn pixels(n: usize, least: f32) -> Vec<[f32; 3]> {
    let v = grain(least);
    (0..n)
        .map(|i| [v(3 * i), v(3 * i + 1), v(3 * i + 2)])
        .collect()
}

fn flat(pixels: &[[f32; 3]]) -> impl Iterator<Item = f32> {
    pixels.iter().flatten().copied()
}

/// Light in steps, some of it past white, with noise.
fn steps(x: f32, y: f32) -> [f32; 3] {
    let light = 2f32.powf(((x / 13.0) as i32 + (y / 17.0) as i32 % 3) as f32 / 1.5 - 6.0);
    let noise = 1.0 + 0.1 * grain(-0.5)((y as usize) * 977 + x as usize);
    [0.6 * light * noise, light * noise, 0.8 * light * noise]
}

fn filters() -> [(&'static str, Cfa); 5] {
    [
        ("rggb", Cfa::bayer(RGGB)),
        ("grbg", Cfa::bayer([1, 0, 2, 1])),
        ("x-trans", x_trans()),
        ("wide", Cfa::new(4, 2, &[0, 1, 1, 2, 1, 2, 0, 1]).unwrap()),
        ("tall", Cfa::new(2, 4, &[0, 1, 1, 2, 1, 0, 2, 1]).unwrap()),
    ]
}

#[test]
fn slower_demosaics_give_what_they_gave() {
    let mut lines = Vec::new();
    for (w, h) in [(1, 1), (1, 6), (6, 1), (2, 2), (4, 3), (13, 11), (8, 17)] {
        let own = grain(-0.1);
        let plane: Vec<f32> = (0..w * h).map(|i| own(i) * own(i / 7)).collect();
        for (name, cfa) in filters() {
            if let Some(bayer) = cfa.as_bayer() {
                let made = hq::lmmse(&plane, w, h, bayer);
                lines.push(format!("lmmse {name}-{w}x{h} {}", gist(flat(&made), 33)));
            }
            for passes in [1, 2, 3] {
                let made = hq::homogeneous(&plane, w, h, &cfa, passes);
                let gist = gist(flat(&made), 33);
                lines.push(format!("ways {name}-{w}x{h}-{passes} {gist}"));
            }
        }
        // Next to nothing of a signal: how it is told from noise is all there is to see.
        let faint: Vec<f32> = plane.iter().map(|v| v * v * 1e-9).collect();
        let made = hq::lmmse(&faint, w, h, RGGB);
        let gist = gist(made.iter().map(|p| p[1] * 1e9), 33);
        lines.push(format!("lmmse faint-{w}x{h} {gist}"));
    }
    pinned("edit_demosaic", &lines, |_| 2e-6);
}

#[test]
fn detail_is_what_it_was() {
    let mut lines = Vec::new();
    let noise = [[1e-3, 1e-4], [8e-4, 2e-4], [2e-3, 1e-4]];
    let mut settings = Vec::new();
    for (light, colour) in [(0.0, 0.0), (0.6, 0.0), (0.0, 0.7), (0.4, 0.3)] {
        for (filter, fringe) in [(false, 0.0), (true, 0.0), (false, 0.8), (true, 0.4)] {
            for (amount, radius) in [(0.0, 1.0), (0.8, 0.5), (1.5, 1.7)] {
                let mut own = DetailParams {
                    luminance_noise: light,
                    color_noise: colour,
                    color_filter: filter,
                    ..DetailParams::default()
                };
                own.capture = Sharpen {
                    amount,
                    radius,
                    ..Sharpen::default()
                };
                settings.push((own, fringe));
            }
        }
    }
    for (k, (own, fringe)) in settings.iter().enumerate() {
        for (cfa, bin) in [
            (None, 1),
            (Some(2), 1),
            (Some(6), 1),
            (Some(2), 2),
            (Some(6), 6),
        ] {
            let detail = Detail::new(own, *fringe, noise, cfa, bin);
            let cfa = cfa.unwrap_or(0);
            lines.push(format!("reach {k}-{cfa}-{bin} {}", detail.reach()));
            // Each size with some of the settings.
            let sizes = [(0, 3), (3, 0), (1, 1), (5, 3), (47, 39), (39, 47)];
            let (w, h) = sizes[k % 6];
            let mut block = Block::new(4..4 + w, 6..6 + h);
            block.data = pixels(w * h, -0.05);
            for (i, p) in block.data.iter_mut().enumerate() {
                // A bright patch in the dark, purple about its edge.
                let (x, y) = ((i % w) as f32 - 20.0, (i / w) as f32 - 18.0);
                let far = x.hypot(y);
                let tint = if (8.0..13.0).contains(&far) { 2.5 } else { 1.0 };
                let light = if far < 11.0 { 0.9 } else { 0.03 };
                *p = [p[0] * light * tint, p[1] * light, p[2] * light * tint];
            }
            detail.apply(&mut block, &mut Default::default());
            let gist = gist(flat(&block.data), 47 * 39);
            lines.push(format!("made {k}-{cfa}-{bin} {gist}"));
        }
    }
    for amount in [0.0, 0.01, 1.0] {
        for radius in [0.1, 0.25, 0.33, 0.34, 1.0, 1.4] {
            let by = Sharpen {
                amount,
                radius,
                ..Sharpen::default()
            };
            let reach = detail::output_reach(by);
            let mut data = pixels(20 * 9, 0.0);
            detail::sharpen_output(&mut data, 20, 9, by);
            let gist = gist(flat(&data), 180);
            lines.push(format!("output {amount}-{radius} {reach} {gist}"));
        }
    }
    pinned("edit_detail", &lines, |_| 2e-6);
}

#[test]
fn frames_and_lenses_lie_where_they_did() {
    let mut lines = Vec::new();
    let mut raw = sensor(Some(Cfa::bayer(RGGB)), 260, 180, scene);
    raw.active_area = (0, 0, 260, 180);
    let plain = Lens::new(&raw, None, &OpticsParams::default());
    let mut settings = Vec::new();
    for crop in [(8, 6, 240, 160), (8, 6, 241, 160), (3, 5, 97, 171)] {
        for orientation in 1..=8 {
            settings.push((crop, orientation, FrameParams::default()));
        }
        for angle in [90.0, 180.0, 270.0, 360.0, 3.0, -41.0, 45.0] {
            for (vertical, horizontal) in [(0.0, 0.0), (0.7, 0.0), (0.0, -0.4), (-1.0, 1.0)] {
                for own in [None, Some([0.1, 0.2, 0.5, 0.7]), Some([0.0, 0.0, 1.0, 1.0])] {
                    let params = FrameParams {
                        angle,
                        vertical,
                        horizontal,
                        crop: own,
                        ..FrameParams::default()
                    };
                    settings.push((crop, 6, params));
                }
            }
        }
    }
    for (k, (crop, orientation, params)) in settings.iter().enumerate() {
        raw.crop = *crop;
        raw.orientation = *orientation;
        for longest in [None, Some(0), Some(50), Some(5000)] {
            if longest.is_some() && k % 7 != 0 {
                continue;
            }
            let frame = Frame::new(&raw, params, longest);
            let key = format!("{k}-{}", longest.map_or(-1, |n| n as i32));
            let (w, h) = frame.size;
            let ends = frame.reach(&plain, w / 3..w, 0..h / 2 + 1);
            let places = [(0.0, 0.0), (w as f64 * 0.7, h as f64 * 0.4)].map(|(x, y)| {
                let at = frame.upright(x, y);
                [at, frame.corrected(at)]
            });
            lines.push(format!(
                "frame {key} {w}x{h} {:?} {:.5} {} {places:.5?} {:.4} {:.4} {:.4} {:.4}",
                frame.crop,
                frame.scale,
                frame.is_exact(&plain),
                ends[0].start,
                ends[0].end,
                ends[1].start,
                ends[1].end,
            ));
        }
    }
    // Every correction of a lens, alone and together.
    raw.crop = (8, 6, 240, 160);
    let bent = |by: f32| -> Vec<f32> {
        (0..9)
            .map(|i| 1.0 + by * (i as f32 / 8.0).powi(2))
            .collect()
    };
    let profile = LensProfile {
        name: String::new(),
        distortion: Some([bent(-0.05), bent(-0.06), bent(-0.04)]),
        vignetting: Some(bent(-0.4)),
    };
    let planes = |n: usize| Warp {
        planes: (0..n)
            .map(|k| [1.0 + 0.01 * k as f64, -0.03, 0.01, 0.0, 0.002, -0.001])
            .collect(),
        centre: [0.45, 0.52],
        radial: Radial::Even,
    };
    for (k, warp) in [None, Some(planes(1)), Some(planes(3))]
        .into_iter()
        .enumerate()
    {
        raw.warp = warp;
        for own in [None, Some(&profile)] {
            for (barrel, sides, corners) in [
                (0.0, [0.0, 0.0], 0.0),
                (0.8, [0.0, 0.0], 0.0),
                (-0.5, [2.0, 0.0], 0.6),
                (0.0, [0.0, -3.0], -0.4),
            ] {
                let params = OpticsParams {
                    barrel,
                    red_blue_scale: sides,
                    corners,
                    ..OpticsParams::default()
                };
                let lens = Lens::new(&raw, own, &params);
                let is = [lens.is_neutral(), lens.is_lit(), lens.is_coloured()];
                let at = [[8.0, 6.0], [128.0, 86.0], [200.0, 30.0], [260.0, 180.0]];
                let from = at.map(|at| [0, 1, 2].map(|c| lens.source(c, at)));
                let gains = at.map(|at| lens.gain(at));
                lines.push(format!(
                    "lens {k}-{}-{barrel}-{corners} {} {from:.4?} {gains:.5?}",
                    own.is_some(),
                    runs(is),
                ));
            }
        }
    }
    pinned("edit_frame", &lines, |_| 2e-4);
}

/// In millionths.
fn micro(noise: [[f32; 2]; 3]) -> [[f32; 2]; 3] {
    noise.map(|n| n.map(|v| v * 1e6))
}

#[test]
fn samples_are_read_as_they_were() {
    let mut lines = Vec::new();
    let (w, h) = (97, 83);
    let mut kinds: Vec<(&str, Raw)> = filters()
        .into_iter()
        .map(|(name, cfa)| (name, sensor(Some(cfa), w, h, steps)))
        .collect();
    kinds.push(("grey", sensor(None, w, h, steps)));
    let mut full = sensor(None, w * 3, h, steps);
    (full.width, full.cpp) = (w, 3);
    full.black.levels = vec![100.0, 90.0, 110.0];
    kinds.push(("full", full));
    for (name, mut raw) in kinds {
        raw.active_area = (3, 2, w as u32 - 5, h as u32 - 3);
        raw.crop = (1, 2, w as u32 - 9, h as u32 - 8);
        if raw.cpp == 1 {
            // Samples stuck at the top and at the bottom, here and there.
            for (k, v) in raw.data.iter_mut().enumerate() {
                match chance(k) % 101 {
                    0 => *v = 4095,
                    1 => *v = 0,
                    // Just as far off as is let be, or past it.
                    2 => *v = v.saturating_mul(2),
                    3 => *v = *v / 2 + 50,
                    _ => {}
                }
            }
        }
        let noise = noise::of(&raw);
        lines.push(format!("noise {name} {:.3?}", micro(noise)));
        for (k, (hot_pixels, green_balance, demosaic)) in [
            (false, false, Demosaic::Fast),
            (true, false, Demosaic::Fast),
            (false, true, Demosaic::Detail),
            (true, true, Demosaic::DetailThreePass),
        ]
        .into_iter()
        .enumerate()
        {
            let params = SensorParams {
                hot_pixels,
                green_balance,
                demosaic,
                ..SensorParams::default()
            };
            let own = Sensor::new(&raw, &params);
            let step = Sensor::bin_step(&raw);
            let mut bins = vec![1, step, step * 2];
            bins.dedup();
            for bin in bins {
                let (bw, bh) = Sensor::size(&raw, bin);
                for (j, (xs, ys)) in [
                    (0..bw, 0..bh),
                    (bw / 3..bw - 1, bh / 2..bh),
                    (bw / 2..bw / 2 + 1, 1..3),
                ]
                .into_iter()
                .enumerate()
                {
                    let made = own.rgb(bin, xs, ys);
                    let gist = gist(flat(&made.data), 3 * 1024);
                    lines.push(format!("rgb {name}-{k}-{bin}-{j} {gist}"));
                }
            }
        }
        // What surrounds each place.
        let params = SensorParams::default();
        let own = Sensor::new(&raw, &params);
        let guide = Guide::new(&raw, &own);
        for (k, at) in [[0.0, 0.0], [40.3, 33.9], [91.0, 12.5], [300.0, 300.0]]
            .into_iter()
            .enumerate()
        {
            lines.push(format!("around {name}-{k} {:.5?}", guide.at(at)));
        }
        lines.push(format!("air {name} {:.5?}", guide.air));
    }
    // Areas too small to tell noise by.
    let mut raw = sensor(Some(Cfa::bayer(RGGB)), 240, 160, steps);
    for n in 14..24 {
        raw.active_area = (4, 2, 200, n);
        let across = micro(noise::of(&raw));
        raw.active_area = (4, 2, n, 150);
        let down = micro(noise::of(&raw));
        lines.push(format!("noise {n} {across:.3?} {down:.3?}"));
    }
    pinned("edit_sensor", &lines, |_| 5e-6);
}

#[test]
fn grey_cards_are_taken_or_refused_as_they_were() {
    let mut lines = Vec::new();
    let said = |raw: &Raw, area: Rect| match grey_card(raw, area) {
        Ok(found) => format!("{found:.5?}"),
        Err(e) => e.to_string(),
    };
    let grey = |level: f32| sensor(Some(Cfa::bayer(RGGB)), 80, 60, move |_, _| [level; 3]);
    for n in 3..11 {
        lines.push(format!("small {n} {}", said(&grey(0.3), (4, 6, n, 8))));
    }
    for k in 0..9 {
        let level = 0.001 + 0.0005 * k as f32;
        lines.push(format!("dark {k} {}", said(&grey(level), (4, 6, 40, 40))));
        let mut raw = grey(0.3);
        // More and more of the reds clipped: a hundredth of 400 is four.
        (0..k).for_each(|i| raw.data[(10 * 80 + 10) + 4 * i] = 4100);
        lines.push(format!("clipped {k} {}", said(&raw, (4, 6, 40, 40))));
        // One corner lighter, by a little more each time.
        let raw = sensor(Some(Cfa::bayer(RGGB)), 80, 60, move |x, y| {
            let by = if x < 24.0 && y < 24.0 {
                0.03 * k as f32
            } else {
                0.0
            };
            [0.3, 0.3 * (1.0 + by), 0.2]
        });
        lines.push(format!("uneven {k} {}", said(&raw, (4, 6, 40, 40))));
    }
    let mut full = sensor(None, 90, 20, |x, _| {
        [0.2 + 0.1 * ((x as usize) % 3) as f32; 3]
    });
    (full.width, full.cpp, full.black.levels) = (30, 3, vec![100.0; 3]);
    (full.active_area, full.crop) = ((0, 0, 30, 20), (0, 0, 30, 20));
    lines.push(format!("full whole {}", said(&full, (2, 3, 20, 15))));
    full.floats = Some(full.data.iter().map(|&v| v.into()).collect());
    lines.push(format!("full floats {}", said(&full, (2, 3, 20, 15))));
    // Light of every temperature, and back.
    for kelvin in [2000.0, 2857.0, 5003.0, 6504.0, 12_000.0, 24_000.0] {
        for tint in [-60.0, 0.0, 40.0] {
            let xy = white::chromaticity(kelvin, tint);
            let (k, t) = white::temperature_and_tint(xy);
            lines.push(format!("light {kelvin}-{tint} {xy:.5?} {k:.0} {t:.1}"));
        }
    }
    for xy in [[0.2, 0.2], [0.6, 0.35], [0.25, 0.4]] {
        let (k, t) = white::temperature_and_tint(xy);
        lines.push(format!("light {}-{} {k:.0} {t:.1}", xy[0], xy[1]));
    }
    pinned("edit_white", &lines, |key| {
        if key.starts_with("light") { 1.01 } else { 2e-5 }
    });
}

#[test]
fn colour_and_tone_are_what_they_were() {
    let mut lines = Vec::new();
    for (k, points) in [
        vec![],
        vec![[0.0, 0.0]],
        vec![[0.0, 0.0], [1.0, 1.0]],
        vec![[0.0, 0.1], [1e-4, 0.4], [1.0, 1.0]],
        vec![[0.0, 0.1], [1.01e-4, 0.4], [1.0, 1.0]],
        vec![[0.0, 0.0], [0.5, 1.1], [1.0, 1.0]],
        vec![[0.1, 0.2], [0.3, 0.7], [0.5, 0.6], [0.7, 0.9], [0.9, 0.9]],
        vec![[0.0, 0.9], [0.2, 0.7], [0.6, 0.1], [1.0, 0.0]],
        vec![[0.0, 0.0], [0.7, 0.2], [0.6, 0.1], [1.0, 0.0]],
    ]
    .into_iter()
    .enumerate()
    {
        let curve = Curve(points);
        let table: Vec<String> = match curve.table().filter(|_| curve.is_usable()) {
            Some(table) => (0..=20)
                .map(|i| format!("{:.5}", table.at(i as f32 / 20.0)))
                .collect(),
            None => Vec::new(),
        };
        lines.push(format!(
            "curve {k} {} {}",
            curve.is_neutral(),
            table.join(" ")
        ));
    }
    let tint = |hue: f32| Tint {
        hue,
        saturation: 0.6,
        luminance: -0.3,
    };
    let colours: Vec<[f32; 3]> = pixels(60, -0.02);
    for k in 0..6 {
        let mut params = ColorParams::default();
        match k {
            1 => params.saturation = -0.4,
            2 => params.vibrance = 0.7,
            3 => params.vibrance = -0.6,
            4 => {
                for (i, mix) in params.mixer.iter_mut().enumerate() {
                    let v = |j: usize| grain(-0.5)(i * 3 + j);
                    (mix.hue, mix.saturation, mix.luminance) = (v(0), v(1), v(2));
                }
            }
            5 => {
                params.grading.shadows = tint(30.0);
                params.grading.midtones = tint(140.0);
                params.grading.highlights = tint(250.0);
                params.grading.global = tint(320.0);
                params.grading.balance = 0.3;
            }
            _ => {}
        }
        let mixer = mix::Mixer::new(&params);
        let made: Vec<_> = colours.iter().map(|&c| mixer.apply(c, 0.1, 0.0)).collect();
        let gist = gist(flat(&made), 45);
        lines.push(format!("mix {k} {} {gist}", mixer.is_neutral()));
    }
    pinned("edit_colour", &lines, |_| 2e-5);
}

#[test]
fn masks_cover_what_they_did() {
    let mut lines = Vec::new();
    let feathers = [0.0, 0.3];
    let mut kinds = Vec::new();
    for feather in feathers {
        for angle in [0.0, 30.0] {
            kinds.push(Kind::Radial {
                centre: [0.4, 0.5],
                radii: [0.25, 0.125],
                angle,
                feather,
            });
        }
        for points in [
            vec![[0.5, 0.5]],
            vec![[0.1, 0.2], [0.7, 0.6], [0.7, 0.6], [1.0, 0.0]],
        ] {
            kinds.push(Kind::Brush {
                points,
                radius: 0.125,
                feather,
            });
        }
    }
    for (from, to) in [([0.2, 0.3], [0.8, 0.5]), ([0.4, 0.4], [0.4, 0.4])] {
        kinds.push(Kind::Linear { from, to });
    }
    let (n, m) = (33, 17);
    let places = || (0..n * m).map(|i| [(i % n) as f32 / 32.0, (i / n) as f32 / 16.0]);
    for (k, kind) in kinds.iter().enumerate() {
        for join in [Join::Add, Join::Subtract, Join::Intersect] {
            for (w, h) in [(300.0, 200.0), (200.0, 300.0)] {
                let mask = Mask {
                    shapes: vec![Shape {
                        join,
                        kind: kind.clone(),
                    }],
                    ..Mask::default()
                };
                let ready = Ready::new(&mask, w, h, &[]);
                let gist = gist(places().map(|at| ready.place(at)), n * m / 3);
                lines.push(format!("place {k}-{join:?}-{w} {gist}"));
            }
        }
    }
    for feather in [0.0, 0.2] {
        for (k, (least, most)) in [(0.25, 0.75), (0.0, 1.0), (0.5, 0.5)]
            .into_iter()
            .enumerate()
        {
            let mask = Mask {
                luminance: Some(LuminanceRange {
                    least,
                    most,
                    feather,
                }),
                hue: Some(HueRange {
                    hue: 350.0,
                    width: 30.0,
                    feather: feather * 100.0,
                }),
                invert: k == 2,
                amount: 0.8,
                ..Mask::default()
            };
            let ready = Ready::new(&mask, 300.0, 200.0, &[]);
            let by_light = (0..=16).map(|i| ready.weight(1.0, i as f32 / 16.0, (350.0, 0.1)));
            let by_hue = (0..36).map(|i| ready.weight(0.9, 0.5, (i as f32 * 10.0, 0.03)));
            let (light, hue) = (gist(by_light, 4), gist(by_hue, 6));
            lines.push(format!("weight {feather}-{k} {light} {hue}"));
        }
    }
    pinned("edit_mask", &lines, |_| 2e-6);
}

/// Whole renders: what each stage is given by the others, and which of them run at all.
#[test]
fn renders_are_what_they_were() {
    let mut lines = Vec::new();
    let mut raw = sensor(Some(Cfa::bayer(RGGB)), 90, 70, |x, y| {
        scene(x * 1.6, y * 1.6)
    });
    raw.active_area = (2, 2, 86, 66);
    raw.crop = (4, 3, 78, 58);
    let mut settings: Vec<(&str, DevelopParams)> = Vec::new();
    let mut add = |name, change: &dyn Fn(&mut DevelopParams)| {
        let mut p = DevelopParams::default();
        change(&mut p);
        settings.push((name, p));
    };
    let warm = |p: &mut DevelopParams| {
        p.white_balance = WhiteBalance::Neutral([0.8, 1.0, 0.5]);
        p.exposure = -0.7;
    };
    add("plain", &|_| ());
    add("pixel", &|p| {
        warm(p);
        p.sensor.highlights = Highlights::Pixel;
    });
    add("spatial", &|p| {
        warm(p);
        p.sensor.highlights = Highlights::Spatial;
    });
    add("darker", &|p| p.exposure = -2.0);
    add("hazy", &|p| {
        warm(p);
        p.tone.dehaze = 0.6;
    });
    add("hazier", &|p| p.tone.dehaze = -0.6);
    add("clear", &|p| {
        warm(p);
        (p.tone.texture, p.tone.clarity) = (0.5, -0.7);
    });
    add("contrast", &|p| p.tone.contrast = 0.5);
    add("shadows", &|p| {
        (p.tone.shadows, p.tone.highlights) = (0.8, -0.6)
    });
    let local = |p: &mut DevelopParams, n: usize| {
        for k in 0..n {
            let from = [k as f32 / n as f32, 0.2];
            p.local.push(LocalEdit {
                mask: Mask {
                    shapes: vec![Shape {
                        join: Join::Add,
                        kind: Kind::Linear {
                            from,
                            to: [from[0] + 0.1, 0.3],
                        },
                    }],
                    luminance: (k % 2 == 1).then_some(LuminanceRange {
                        least: 0.3,
                        most: 0.8,
                        feather: 0.1,
                    }),
                    ..Mask::default()
                },
                exposure: 0.1 * k as f32 - 0.3,
                warmth: 0.3,
                tint: -0.2,
                saturation: 0.2,
                ..LocalEdit::default()
            });
        }
    };
    add("one-local", &|p| local(p, 1));
    add("two-local", &|p| {
        warm(p);
        local(p, 2);
        p.local[1].tone.clarity = 0.8;
        p.local[0].tone.shadows = 0.8;
    });
    add("many-local", &|p| local(p, 17));
    add("linear", &|p| {
        warm(p);
        p.display = Display::Linear;
    });
    add("filmic", &|p| {
        warm(p);
        p.display = Display::Filmic(Filmic::default());
    });
    add("agx", &|p| p.display = Display::Agx);
    add("aces", &|p| p.display = Display::Aces);
    add("optics", &|p| {
        p.optics.barrel = 0.5;
        p.optics.corners = 0.5;
        p.detail.output = Sharpen {
            amount: 0.5,
            radius: 1.0,
            ..Sharpen::default()
        };
    });
    add("sides", &|p| p.optics.red_blue_scale = [3.0, -2.0]);
    add("leaning", &|p| {
        (p.frame.angle, p.frame.horizontal) = (17.0, 1.0);
        p.frame.crop = Some([0.0, 0.0, 1.0, 1.0]);
    });
    for (name, angle) in [("leaning-left", -20.0), ("leaning-right", 20.0)] {
        add(name, &|p| {
            p.frame.angle = angle;
            p.frame.crop = Some([0.0, 0.0, 1.0, 1.0]);
        });
    }
    let control = Control::default();
    for (name, params) in &settings {
        for (k, view) in [
            View::full(),
            View::fit(31),
            View::full()
                .space(ColorSpace::AdobeRgb)
                .region((9, 7, 11, 13)),
        ]
        .iter()
        .enumerate()
        {
            let editor = Editor::new(&raw);
            let made = editor.render(params, view, &control).unwrap();
            let gist = gist(made.pixels.iter().copied(), 78 * 3 * 15);
            lines.push(format!("render {name}-{k} {gist}"));
        }
    }
    // Long enough for its bends to be looked up between places.
    let long = sensor(Some(Cfa::bayer(RGGB)), 1100, 12, |x, y| {
        scene(x / 9.0, y * 4.0)
    });
    let mut params = DevelopParams::default();
    (params.frame.angle, params.optics.barrel) = (0.2, 0.3);
    params.frame.crop = Some([0.0, 0.0, 1.0, 1.0]);
    let made = Editor::new(&long).render(&params, &View::full(), &control);
    let gist_of = |made: &RgbF32| gist(made.pixels.iter().copied(), 3 * 1100);
    let made = made.unwrap();
    lines.push(format!("render long {}", gist_of(&made)));
    // Any part of it, though it ends between two of those places, and lies off the sensor.
    for (x, w) in [(0, 3), (5, 8), (513, 40), (1089, 11)] {
        for (y, h) in [(0, 2), (4, 5), (10, 2)] {
            let mut tight = Editor::new(&long);
            tight.set_cache_limit(0);
            let view = View::full().region((x, y, w, h));
            let part = tight.render(&params, &view, &control).unwrap();
            let rows = (y..y + h).flat_map(|y| &made.pixels[(y * 1100 + x) * 3..][..w * 3]);
            let off = rows.zip(&part.pixels).map(|(a, b)| (a - b).abs());
            assert!(off.fold(0.0, f32::max) < 2e-5, "{x}+{w} {y}+{h}");
        }
    }
    // Levels of light as whole numbers, each in the middle of what it stands for.
    let ramp = sensor(None, 256, 1, |x, _| [x / 256.0; 3]);
    let params = DevelopParams {
        display: Display::Linear,
        baseline_exposure: Some(0.0),
        ..DevelopParams::default()
    };
    for space in [
        ColorSpace::Srgb,
        ColorSpace::AdobeRgb,
        ColorSpace::LinearProPhoto,
    ] {
        let (editor, view) = (Editor::new(&ramp), View::full().space(space));
        let bytes = editor.render_rgb8(&params, &view, &control).unwrap().pixels;
        let words = editor
            .render_rgb16(&params, &view, &control)
            .unwrap()
            .pixels;
        lines.push(format!("levels {space:?}-8 {bytes:?}"));
        lines.push(format!("levels {space:?}-16 {words:?}"));
    }
    pinned("edit_renders", &lines, |_| 2e-5);
}

/// What a render keeps, and how it tells of its progress, whatever room it has.
#[test]
fn renders_keep_and_tell_what_they_did() {
    let mut lines = Vec::new();
    // One thread, for progress in order.
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let raw = sensor(Some(Cfa::bayer(RGGB)), 96, 1100, |x, y| {
        scene(x / 4.0, y / 9.0)
    });
    let mut params = DevelopParams::default();
    params.frame.angle = 1.0;
    params.detail.output.amount = 0.4;
    let whole = 96 * 1100 * 12;
    let mut last = None;
    for (k, room) in [
        0,
        whole / 16,
        whole / 8,
        whole / 4 - 1,
        whole / 4,
        whole / 2,
        whole,
        whole * 4 / 3,
        whole * 2 - 1,
        whole * 2,
        whole * 4 - 1,
        whole * 4,
        whole * 9,
    ]
    .into_iter()
    .enumerate()
    {
        for (name, view) in [
            ("full", View::full()),
            ("part", View::full().region((20, 90, 50, 700))),
            ("small", View::fit(200)),
            ("corner", View::fit(200).region((0, 150, 5, 20))),
        ] {
            if name != "full" && k % 3 != 0 && k != 2 {
                continue;
            }
            let mut editor = Editor::new(&raw);
            editor.set_cache_limit(room);
            let told = Mutex::new(Vec::new());
            let tell = |v: f32| told.lock().unwrap().push(v);
            let control = Control::default().progress(&tell);
            let made = pool
                .install(|| editor.render(&params, &view, &control))
                .unwrap();
            let told = told.into_inner().unwrap();
            let kept: Vec<String> = editor
                .kept()
                .iter()
                .map(|(_, b)| format!("{}+{} {}+{}", b.x, b.w, b.y, b.h))
                .collect();
            let gist = gist(told.iter().copied(), 1 + told.len() / 8);
            lines.push(format!("keeps {k}-{name} {} {gist} {kept:?}", told.len()));
            if name == "full" {
                let before = last.get_or_insert_with(|| made.pixels.clone());
                let same = before.iter().zip(&made.pixels);
                assert!(same.into_iter().all(|(a, b)| (a - b).abs() < 1e-5), "{k}");
            }
        }
    }
    pinned("edit_keeps", &lines, |_| 1e-5);
}

/// A look's own shortcuts: what is only asked for when it is needed.
#[test]
fn a_look_asks_for_no_more_than_it_needs() {
    let raw = sensor(Some(Cfa::bayer(RGGB)), 32, 24, scene);
    let mut params = DevelopParams::default();
    let asks = |params: &DevelopParams, scene: bool| {
        let space = ColorSpace::Srgb;
        let look = Look::new(&raw, Given::default(), params, None, space, scene).unwrap();
        [look::needs_guide(params, scene), look.is_placed()]
    };
    assert_eq!(asks(&params, false), [false, false]);
    params.tone.clarity = 0.1;
    assert_eq!(asks(&params, false), [true, false]);
    // Light as it was has no tone.
    assert_eq!(asks(&params, true), [false, false]);
    params.tone.clarity = 0.0;
    params.local.push(LocalEdit::default());
    assert_eq!(asks(&params, false), [false, true]);
    params.sensor.highlights = Highlights::Spatial;
    assert_eq!(asks(&params, true), [true, false]);
}

/// Single pixels of every mixture of clipped and not, by a camera whose green is the darkest.
#[test]
fn pixels_come_out_as_they_did() {
    let mut lines = Vec::new();
    let mut raw = sensor(Some(Cfa::bayer(RGGB)), 64, 48, scene);
    let mut profile = crate::dng::tests::two_lights().profile.unwrap();
    profile.set_gains(crate::dng::gain_table::tests::sloped());
    let mut params = DevelopParams {
        white_balance: WhiteBalance::Neutral([0.9, 0.6, 0.8]),
        ..DevelopParams::default()
    };
    params.sensor.highlights = Highlights::Spatial;
    params.local.push(LocalEdit {
        exposure: 0.7,
        ..LocalEdit::default()
    });
    for (name, display, gains) in [
        ("linear", Display::Linear, false),
        ("agx", Display::Agx, false),
        ("own", Display::Rendering, true),
    ] {
        params.display = display;
        raw.profile = gains.then(|| profile.clone());
        let editor = Editor::new(&raw);
        let guide = editor.guide(&params.sensor);
        for scene in [false, true] {
            let look = Look::new(
                &raw,
                Given::default(),
                &params,
                Some(guide.clone()),
                ColorSpace::Srgb,
                scene,
            );
            let look = look.unwrap();
            let plan = editor.plan(&params, &View::full());
            for (k, (x, y)) in [(2, 3), (40, 30)].into_iter().enumerate() {
                let at = plan.at(x, y);
                let levels = [0.1, 0.6, 0.97, 1.3];
                let each = (0..64).map(|i| [i / 16, i / 4 % 4, i % 4].map(|i| levels[i]));
                let made: Vec<_> = each.map(|p| look.pixel(p, Some(&at))).collect();
                let gist = gist(flat(&made), 12);
                lines.push(format!("look {name}-{scene}-{k} {gist}"));
            }
        }
    }
    // Around it all is red: what is made of a clipped red is no more than an EV over it.
    let raw = sensor(Some(Cfa::bayer(RGGB)), 64, 48, |_, _| [0.6, 0.03, 0.05]);
    let editor = Editor::new(&raw);
    let guide = editor.guide(&params.sensor);
    let look = Look::new(
        &raw,
        Given::default(),
        &params,
        Some(guide.clone()),
        ColorSpace::Srgb,
        true,
    )
    .unwrap();
    let at = editor.plan(&params, &View::full()).at(20, 20);
    for (r, g) in [(2.0, 0.1), (2.0, 0.5), (2.4, 0.5), (2.4, 0.6)] {
        let made = look.pixel([r, g, g], Some(&at));
        lines.push(format!("look red-{r}-{g} {}", gist(made, 3)));
    }
    pinned("edit_look", &lines, |_| 2e-5);
}
