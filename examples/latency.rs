//! How long the editor takes to answer a slider: for each file, the time to decode it and to the
//! first preview, and then the median and 95th percentile of 60 renders in a row, each with
//! another value of one setting, at three views: a proxy 1280 pixels long, a preview of 2560,
//! and 1920 x 1280 of the picture at full size.
//!
//! cargo run --release --example latency -- <file>...
//! LATENCY_CACHE=<MB> sets the editor's cache, and LATENCY_SETTING=<name> tries that one alone.

use fcs_raw::edit::{
    BlackAndWhite, Control, DevelopParams, Editor, Join, Kind, LocalEdit, Lut, LutParams, Mask,
    Shape, View, WhiteBalance,
};
use std::time::Instant;

type Slider = (&'static str, fn(&mut DevelopParams, f32));

/// Each moves its setting to `v`, 0 to 1.
const SLIDERS: [Slider; 13] = [
    ("exposure", |p, v| p.exposure = v),
    ("white balance", |p, v| {
        p.white_balance = WhiteBalance::Temperature {
            kelvin: 4000.0 + 3000.0 * v,
            tint: 0.0,
        }
    }),
    ("shadows and clarity", |p, v| {
        (p.tone.shadows, p.tone.clarity) = (v, v / 2.0)
    }),
    ("dehaze", |p, v| p.tone.dehaze = v),
    ("colour mixer", |p, v| p.color.mixer[5].saturation = v),
    ("a mask's place", |p, v| {
        let kind = Kind::Radial {
            centre: [v, 0.5],
            radii: [0.2, 0.3],
            angle: 0.0,
            feather: 0.5,
        };
        let mut edit = LocalEdit::default();
        edit.mask = Mask::default();
        edit.mask.shapes.push(Shape {
            join: Join::Add,
            kind,
        });
        edit.exposure = 1.0;
        p.local = vec![edit];
    }),
    ("straightening", |p, v| p.frame.angle = 4.0 * v),
    ("noise", |p, v| p.detail.luminance_noise = 0.1 + 0.9 * v),
    ("black and white", |p, v| {
        let mut own = BlackAndWhite::default();
        own.mixer[5] = -v;
        p.color.black_and_white = Some(own);
    }),
    ("primaries", |p, v| p.color.calibration.red.hue = v),
    ("lookup table", |p, v| {
        let mut own = LutParams::default();
        (own.name, own.amount) = ("table".into(), v);
        p.color.lut = Some(own);
    }),
    ("vignette", |p, v| p.effects.vignette.amount = -v),
    ("grain", |p, v| p.effects.grain.amount = 0.1 + 0.9 * v),
];

const COUNT: usize = 60;

/// A table of 33 colours each way that darkens a little.
fn table() -> Lut {
    let level = |i: usize| (i as f32 / 32.0).powf(1.1);
    let mut text = "LUT_3D_SIZE 33\n".to_owned();
    for i in 0..33 * 33 * 33 {
        let [r, g, b] = [i % 33, i / 33 % 33, i / 1089].map(level);
        text += &format!("{r} {g} {b}\n");
    }
    Lut::from_cube("table", &text).unwrap()
}

fn main() {
    println!("| File | MP | View | Setting | Median | p95 |\n|---|---|---|---|---|---|");
    for file in std::env::args().skip(1) {
        let bytes = std::fs::read(&file).unwrap();
        let start = Instant::now();
        let raw = fcs_raw::decode(&bytes).unwrap();
        let decoded = start.elapsed();
        let mut editor = Editor::new(&raw);
        editor.set_lut(Some(table()));
        if let Ok(limit) = std::env::var("LATENCY_CACHE") {
            editor.set_cache_limit(limit.parse::<usize>().unwrap() << 20);
        }
        let plain = DevelopParams::default();
        let quiet = Control::default();
        let first = editor
            .render_rgb8(&plain, &View::fit(2560), &quiet)
            .unwrap();
        let opened = start.elapsed();
        drop(first);
        let (w, h) = editor.size(&plain, None).unwrap();
        let mp = (w * h) as f64 / 1e6;
        let name = std::path::Path::new(&file)
            .file_stem()
            .unwrap()
            .to_string_lossy();
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
        println!(
            "| {name} | {mp:.0} | open | decode {:.0} ms, first preview after {:.0} ms | | |",
            ms(decoded),
            ms(opened)
        );
        let part = (w / 4, h / 4, w.min(1920), h.min(1280));
        let views = [
            ("proxy 1280", View::fit(1280)),
            ("preview 2560", View::fit(2560)),
            ("100% 1920 x 1280", View::full().region(part)),
        ];
        for (view_name, view) in views {
            let only = std::env::var("LATENCY_SETTING").ok();
            let wanted = |s: &&Slider| only.as_ref().is_none_or(|only| s.0 == only);
            for &(slider, set) in SLIDERS.iter().filter(wanted) {
                let mut params = plain.clone();
                // What the setting itself does not change is there already.
                editor.render_rgb8(&params, &view, &quiet).unwrap();
                let mut times: Vec<f64> = (0..COUNT)
                    .map(|i| {
                        set(&mut params, (i as f32 + 0.5) / COUNT as f32);
                        let start = Instant::now();
                        editor.render_rgb8(&params, &view, &quiet).unwrap();
                        ms(start.elapsed())
                    })
                    .collect();
                times.sort_by(f64::total_cmp);
                let (median, late) = (times[COUNT / 2], times[COUNT * 95 / 100]);
                println!("| | | {view_name} | {slider} | {median:.1} ms | {late:.1} ms |");
            }
        }
    }
}
