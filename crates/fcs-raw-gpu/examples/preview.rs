//! How long a preview takes on the graphics card and on the processor: for each file, the first one
//! and then the median and 95th percentile of 120 in a row, each with another value of one setting.
//! Also how far apart the two are at the most, and how much is sent to the card.
//!
//! cargo run --release --example preview -- <longest side> <file>...
//! RAYON_NUM_THREADS=4 has the processor use four threads; WGPU_BACKEND chooses Vulkan or DX12, and
//! PREVIEW_CARD=<part of its name> a card, a processor that acts as one too.

use fcs_raw::edit::{
    Control, DevelopParams, Editor, Join, Kind, LocalEdit, Mask, Shape, View, WhiteBalance,
};
use fcs_raw_gpu::Gpu;
use std::time::{Duration, Instant};

type Slider = (&'static str, fn(&mut DevelopParams, f32));

/// Each moves its setting to `v`, 0 to 1.
const SLIDERS: [Slider; 6] = [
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
    ("colour mixer", |p, v| p.color.mixer[5].saturation = v),
    ("a mask's exposure", |p, v| {
        p.local = vec![mask(0.5)];
        p.local[0].exposure = v;
    }),
    ("a mask's place", |p, v| p.local = vec![mask(v)]),
];

fn mask(x: f32) -> LocalEdit {
    let mut edit = LocalEdit::default();
    edit.mask = Mask::default();
    edit.mask.shapes.push(Shape {
        join: Join::Add,
        kind: Kind::Radial {
            centre: [x, 0.5],
            radii: [0.2, 0.3],
            angle: 0.0,
            feather: 0.5,
        },
    });
    edit.exposure = 1.0;
    edit
}

const COUNT: usize = 120;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// The card whose name has `part` in it.
fn named(part: &str) -> Gpu {
    let instance = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    let instance = wgpu::Instance::new(instance);
    let all = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    let names = all.iter().map(|a| a.get_info());
    names.for_each(|i| println!("{} ({}, {:?})", i.name, i.backend, i.device_type));
    let card = all.iter().find(|a| a.get_info().name.contains(part));
    let card = card.expect("no such card");
    let wanted = wgpu::DeviceDescriptor {
        required_limits: card.limits(),
        ..Default::default()
    };
    let (device, queue) = pollster::block_on(card.request_device(&wanted)).unwrap();
    Gpu::on(device, queue)
}

fn main() {
    let start = Instant::now();
    let gpu = std::env::var("PREVIEW_CARD").map_or_else(|_| Gpu::new(), |part| named(&part));
    println!(
        "{} ready in {:.0} ms",
        gpu.name().as_deref().unwrap_or("no card"),
        ms(start.elapsed())
    );
    let mut args = std::env::args().skip(1);
    let view = View::fit(args.next().unwrap().parse().unwrap());
    let quiet = Control::default();
    println!("| File | Setting | Card: median, p95 | Processor: median, p95 | Most apart |");
    println!("|---|---|---|---|---|");
    for file in args {
        let raw = fcs_raw::decode(&std::fs::read(&file).unwrap()).unwrap();
        let name = std::path::Path::new(&file).file_stem().unwrap();
        let name = name.to_string_lossy();
        let editor = Editor::new(&raw);
        let plain = DevelopParams::default();
        // The stages that stay the processor's are done, and what the card adds is seen alone.
        let stage = editor.stage(&plain, &view, &quiet).unwrap().unwrap();
        let sent = stage.light().len() * 12;
        drop(stage);
        let begun = Instant::now();
        let first = gpu.render_rgb8(&editor, &plain, &view, &quiet).unwrap();
        println!(
            "| {name}: {} x {} | first, {} MB sent | {:.1} ms | | on the card: {} |",
            first.image.width,
            first.image.height,
            sent >> 20,
            ms(begun.elapsed()),
            first.on_gpu
        );
        for (slider, set) in SLIDERS {
            let run = |on_card: bool| {
                let mut params = plain.clone();
                set(&mut params, 0.0);
                gpu.render_rgb8(&editor, &params, &view, &quiet).unwrap();
                let mut times: Vec<f64> = (0..COUNT)
                    .map(|i| {
                        set(&mut params, (i as f32 + 0.5) / COUNT as f32);
                        let start = Instant::now();
                        match on_card {
                            true => drop(gpu.render_rgb8(&editor, &params, &view, &quiet)),
                            false => drop(editor.render_rgb8(&params, &view, &quiet)),
                        }
                        ms(start.elapsed())
                    })
                    .collect();
                times.sort_by(f64::total_cmp);
                (times[COUNT / 2], times[COUNT * 95 / 100])
            };
            let (card, own) = (run(true), run(false));
            let mut params = plain.clone();
            set(&mut params, 0.7);
            let one = gpu.render_rgb8(&editor, &params, &view, &quiet).unwrap();
            let two = editor.render_rgb8(&params, &view, &quiet).unwrap();
            let pairs = one.image.pixels.iter().zip(&two.pixels);
            let apart = pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            println!(
                "| | {slider} | {:.1}, {:.1} ms | {:.1}, {:.1} ms | {apart} |",
                card.0, card.1, own.0, own.1
            );
        }
    }
}
