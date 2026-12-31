//! Renders [`fcs_raw::edit::Editor`]'s pictures with their colour, tones, curves, local edits and
//! display done on a graphics card, by `wgpu`: at most one 8-bit level from what the editor makes
//! itself, and sooner where the processor has few cores or the preview is large. In 16 bits and floats too,
//! and for HDR displays.
//!
//! ```no_run
//! use fcs_raw::edit::{Control, DevelopParams, Editor, View};
//!
//! let editor = Editor::new(fcs_raw::decode(&std::fs::read("photo.cr3")?)?);
//! let gpu = fcs_raw_gpu::Gpu::new();
//! let view = View::fit(2560);
//! let done = gpu.render_rgb8(&editor, &DevelopParams::default(), &view, &Control::default())?;
//! println!("{} x {}, on the card: {}", done.image.width, done.image.height, done.on_gpu());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Decoding, detail, lens and frame are still the processor's, so a change to those takes as long as
//! ever. **Whatever a card cannot do the editor does**: where there is none, where it has too little
//! memory or stops working, and for the few settings [`fcs_raw::edit::Editor::stage_as`] names. So
//! [`Gpu::render_rgb8`] fails only as the editor's own would, and [`Rendered::fallback`] says why it was the
//! editor.
//!
//! Starting a card takes up to a second or two: make one [`Gpu`], early and on a thread of its own,
//! and keep it. It holds the buffers of the last picture.

#![forbid(unsafe_code)]

use fcs_raw::edit::stage::{self, Beyond, GROUP, Output, Stage};
use fcs_raw::edit::{Control, DevelopParams, Editor, View};
use fcs_raw::{Raw, Result, Rgb8, Rgb16, RgbF32};
use rayon::prelude::*;
use std::borrow::Borrow;
use std::sync::{Mutex, PoisonError};
use wgpu::{BufferUsages, ErrorFilter};

/// A rendered picture.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Rendered<T = Rgb8> {
    /// Its samples, as the editor's method of the same name gives them.
    pub image: T,
    /// Why the editor made it, or `None` if the card did.
    pub fallback: Option<Fallback>,
}

impl<T> Rendered<T> {
    /// Whether the card made it. If not, the editor did.
    pub fn on_gpu(&self) -> bool {
        self.fallback.is_none()
    }
}

/// Why a picture was not made by a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fallback {
    /// There is none, or it does not run the shader.
    NoCard,
    /// The settings or the size are not for one.
    Beyond(Beyond),
    /// It had too little memory or stopped working.
    Failed,
}

impl std::fmt::Display for Fallback {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::NoCard => f.write_str("there is no graphics card to use"),
            Self::Beyond(why) => why.fmt(f),
            Self::Failed => f.write_str("the graphics card had too little memory or failed"),
        }
    }
}

/// A graphics card made ready, or none. It may be used from several threads, one render at a time.
pub struct Gpu {
    card: Option<Card>,
}

struct Card {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    held: Mutex<Held>,
}

/// A buffer with room for as much as was last put in it, and what that was.
#[derive(Default)]
struct Kept(Option<(wgpu::Buffer, String)>);

#[derive(Default)]
struct Held {
    light: Kept,
    places: Kept,
    weights: Kept,
    around: Kept,
    numbers: Kept,
    made: Kept,
    back: Kept,
}

impl Default for Gpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Gpu {
    /// The fastest card there is, if there is one. A processor that acts as a card is passed over,
    /// as the editor is faster. `WGPU_BACKEND` chooses among Vulkan, Direct3D 12 and Metal.
    pub fn new() -> Self {
        let options = wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        };
        Self::open(|instance| {
            let adapter = pollster::block_on(instance.request_adapter(&options)).ok();
            adapter.filter(|a| a.get_info().device_type != wgpu::DeviceType::Cpu)
        })
    }

    /// The first card with `part` in its name, a processor that acts as one too, if there is one.
    pub fn named(part: &str) -> Self {
        Self::open(|instance| {
            let all = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
            all.into_iter().find(|a| a.get_info().name.contains(part))
        })
    }

    /// The card that `choose` finds. One at a time and by one instance that stays: Vulkan's loader for Linux,
    /// 1.4.341 at least, frees drivers that others may be looking through, and crashes.
    fn open(choose: impl FnOnce(&wgpu::Instance) -> Option<wgpu::Adapter>) -> Self {
        static INSTANCE: Mutex<Option<wgpu::Instance>> = Mutex::new(None);
        let mut held = INSTANCE.lock().unwrap_or_else(PoisonError::into_inner);
        let instance = held.get_or_insert_with(|| {
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env())
        });
        let opened = choose(instance).and_then(|adapter| {
            let wanted = wgpu::DeviceDescriptor {
                required_limits: adapter.limits(),
                ..Default::default()
            };
            pollster::block_on(adapter.request_device(&wanted)).ok()
        });
        opened.map_or(Self::none(), |(device, queue)| Self::on(device, queue))
    }

    /// No card: the editor renders everything.
    pub fn none() -> Self {
        Self { card: None }
    }

    /// The card that a program has already opened, such as its window's.
    pub fn on(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let scope = device.push_error_scope(ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fcs-raw stage"),
            source: wgpu::ShaderSource::Wgsl(stage::shader().into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("fcs-raw stage"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let sound = pollster::block_on(scope.pop()).is_none();
        Self {
            card: sound.then(|| Card {
                device,
                queue,
                pipeline,
                held: Mutex::default(),
            }),
        }
    }

    /// The card's name and what it is run by, or `None` without one.
    pub fn name(&self) -> Option<String> {
        let info = self.card.as_ref()?.device.adapter_info();
        Some(format!("{} ({})", info.name, info.backend))
    }

    /// As [`Editor::render_rgb8`], to within a level of each sample. Once the card has started on a
    /// picture it finishes that, but one that `control` has stopped by then is not returned.
    pub fn render_rgb8<R: Borrow<Raw>>(
        &self,
        editor: &Editor<R>,
        params: &DevelopParams,
        view: &View,
        control: &Control,
    ) -> Result<Rendered> {
        let bytes = self.stage(
            editor,
            params,
            view,
            control,
            Output::Bytes,
            |card, stage| {
                let wanted = || editor.check(control).is_ok();
                Ok(card.bytes(stage, &wanted))
            },
        );
        let light = match bytes? {
            Err(Fallback::Beyond(Beyond::Bytes)) => {
                self.light(editor, params, view, control, |s, light| s.rgb8(light))?
            }
            other => other,
        };
        or_else(light, || editor.render_rgb8(params, view, control))
    }

    /// As [`Editor::render_rgb16`], to within the same share of white as [`Gpu::render`].
    pub fn render_rgb16<R: Borrow<Raw>>(
        &self,
        editor: &Editor<R>,
        params: &DevelopParams,
        view: &View,
        control: &Control,
    ) -> Result<Rendered<Rgb16>> {
        let light = self.light(editor, params, view, control, |s, light| s.rgb16(light))?;
        or_else(light, || editor.render_rgb16(params, view, control))
    }

    /// As [`Editor::render`], to within a ten-thousandth of white, or of what is brighter. Where
    /// settings make thousands of times of a dark pixel or take most of its light as haze, the card's rounding
    /// can come out as more.
    pub fn render<R: Borrow<Raw>>(
        &self,
        editor: &Editor<R>,
        params: &DevelopParams,
        view: &View,
        control: &Control,
    ) -> Result<Rendered<RgbF32>> {
        let light = self.light(editor, params, view, control, |s, light| s.rgbf32(light))?;
        or_else(light, || editor.render(params, view, control))
    }

    /// What `finish` makes of the light of a render, or why there is none.
    fn light<R: Borrow<Raw>, T>(
        &self,
        editor: &Editor<R>,
        params: &DevelopParams,
        view: &View,
        control: &Control,
        finish: impl FnOnce(&Stage, Vec<[f32; 3]>) -> Result<T>,
    ) -> Result<std::result::Result<T, Fallback>> {
        self.stage(
            editor,
            params,
            view,
            control,
            Output::Light,
            |card, stage| {
                let light = card.light(stage, &|| editor.check(control).is_ok());
                light.map(|light| finish(stage, light)).transpose()
            },
        )
    }

    /// What `make` has a card do with the stage of a render, or why there is none.
    fn stage<R: Borrow<Raw>, T>(
        &self,
        editor: &Editor<R>,
        params: &DevelopParams,
        view: &View,
        control: &Control,
        output: Output,
        make: impl FnOnce(&Card, &Stage) -> Result<Option<T>>,
    ) -> Result<std::result::Result<T, Fallback>> {
        let Some(card) = &self.card else {
            return Ok(Err(Fallback::NoCard));
        };
        Ok(match editor.stage_as(params, view, control, output)? {
            Ok(stage) => make(card, &stage)?.ok_or(Fallback::Failed),
            Err(why) => Err(Fallback::Beyond(why)),
        })
    }
}

/// The card's picture, or `own` where it made none. If it gave up because it was stopped, that says so at
/// once.
fn or_else<T>(
    card: std::result::Result<T, Fallback>,
    own: impl FnOnce() -> Result<T>,
) -> Result<Rendered<T>> {
    Ok(match card {
        Ok(image) => Rendered {
            image,
            fallback: None,
        },
        Err(why) => Rendered {
            image: own()?,
            fallback: Some(why),
        },
    })
}

impl Card {
    /// The bytes of `stage`. `None` if the card cannot, or if the picture is no longer `wanted`.
    fn bytes(&self, stage: &Stage, wanted: &dyn Fn() -> bool) -> Option<Rgb8> {
        let (width, height) = stage.size();
        let pixels = self.render(stage, 4, wanted, |seen| {
            let mut out = vec![0; width * height * 3];
            let rows = out.par_chunks_mut(3 << 14).zip(seen.par_chunks(4 << 14));
            rows.for_each(|(out, seen)| {
                let seen = seen.as_chunks::<4>().0;
                for (o, p) in out.as_chunks_mut::<3>().0.iter_mut().zip(seen) {
                    *o = [p[0], p[1], p[2]];
                }
            });
            out
        })?;
        Some(Rgb8 {
            width,
            height,
            pixels,
        })
    }

    /// The light of `stage`, as [`Card::bytes`].
    fn light(&self, stage: &Stage, wanted: &dyn Fn() -> bool) -> Option<Vec<[f32; 3]>> {
        self.render(stage, 12, wanted, |seen| {
            let pixels = seen.par_chunks_exact(12);
            pixels.map(bytemuck::pod_read_unaligned).collect()
        })
    }

    /// What `take` makes of what the shader does, `each` bytes a pixel.
    fn render<T>(
        &self,
        stage: &Stage,
        each: usize,
        wanted: &dyn Fn() -> bool,
        take: impl FnOnce(&[u8]) -> T,
    ) -> Option<T> {
        let (width, height) = stage.size();
        let memory = self.device.push_error_scope(ErrorFilter::OutOfMemory);
        let sound = self.device.push_error_scope(ErrorFilter::Validation);
        let done = self.run(stage, width * height * each, wanted, take);
        let failed = [sound.pop(), memory.pop()].map(|e| pollster::block_on(e).is_some());
        let failed = failed != [false; 2];
        if failed || done.is_none() && wanted() {
            // Whatever was half done is not to be gone by. What a stopped render put in is whole.
            *self.held.lock().unwrap_or_else(PoisonError::into_inner) = Held::default();
        }
        done.filter(|_| !failed)
    }

    fn run<T>(
        &self,
        stage: &Stage,
        size: usize,
        wanted: &dyn Fn() -> bool,
        take: impl FnOnce(&[u8]) -> T,
    ) -> Option<T> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let held = &mut *held;
        // Another render may have had the card until now.
        let go_on = || wanted().then_some(());
        go_on()?;
        self.fill(&mut held.light, stage.light_key(), || {
            stage.light().into_flattened()
        })?;
        go_on()?;
        self.fill(&mut held.places, stage.places_key(), || stage.places())?;
        go_on()?;
        self.fill(&mut held.weights, stage.weights_key(), || stage.weights())?;
        self.fill(&mut held.around, stage.around_key(), || {
            stage.around().to_vec()
        })?;
        let numbers = stage.numbers();
        self.room(&mut held.numbers, numbers.len() * 4, IN)?;
        self.room(
            &mut held.made,
            size,
            BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        )?;
        self.room(
            &mut held.back,
            size,
            BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        )?;
        let buffer = |k: &Kept| k.0.as_ref().map(|(buffer, _)| buffer.clone());
        let (made, back) = (buffer(&held.made)?, buffer(&held.back)?);
        let numbers_in = buffer(&held.numbers)?;
        self.queue
            .write_buffer(&numbers_in, 0, bytemuck::cast_slice(&numbers));

        let bound = [
            buffer(&held.light)?,
            buffer(&held.places)?,
            buffer(&held.weights)?,
            buffer(&held.around)?,
            numbers_in,
            made.clone(),
        ];
        let entries: Vec<_> = (0..)
            .zip(&bound)
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let (width, height) = stage.size();
        let groups = |v: usize| u32::try_from(v).ok().map(|v| v.div_ceil(GROUP));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(groups(width)?, groups(height)?, 1);
        }
        go_on()?;
        let size = size as u64;
        encoder.copy_buffer_to_buffer(&made, 0, &back, 0, size);
        self.queue.submit([encoder.finish()]);

        let (tell, hear) = std::sync::mpsc::channel();
        back.map_async(wgpu::MapMode::Read, ..size, move |done| {
            let _ = tell.send(done);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        hear.recv().ok()?.ok()?;
        let seen = back.get_mapped_range(..size).ok()?;
        let out = take(&seen);
        drop(seen);
        back.unmap();
        go_on()?;
        Some(out)
    }

    /// Has `kept` hold what `key` names.
    fn fill(&self, kept: &mut Kept, key: String, made: impl FnOnce() -> Vec<f32>) -> Option<()> {
        if kept.0.as_ref().is_some_and(|(_, own)| *own == key) {
            return Some(());
        }
        let made = made();
        let buffer = self.room(kept, made.len() * 4, IN)?;
        self.queue
            .write_buffer(&buffer.0, 0, bytemuck::cast_slice(&made));
        buffer.1 = key;
        Some(())
    }

    /// Has `kept` hold `size` bytes of anything.
    fn room<'a>(
        &self,
        kept: &'a mut Kept,
        size: usize,
        usage: BufferUsages,
    ) -> Option<&'a mut (wgpu::Buffer, String)> {
        let size = size as u64;
        let limits = self.device.limits();
        if size
            > limits
                .max_buffer_size
                .min(limits.max_storage_buffer_binding_size)
        {
            return None;
        }
        // Not kept when it is far too large either: a full-size picture's would never go.
        let fits = |b: &wgpu::Buffer| (size..=size * 4 + (1 << 20)).contains(&b.size());
        if !kept.0.as_ref().is_some_and(|(buffer, _)| fits(buffer)) {
            // The old one goes first, to have its room.
            kept.0 = None;
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            });
            kept.0 = Some((buffer, String::new()));
        }
        kept.0.as_mut()
    }
}

/// What the shader reads.
const IN: BufferUsages = BufferUsages::STORAGE.union(BufferUsages::COPY_DST);

#[cfg(test)]
#[path = "../tests/card/mod.rs"]
mod card;

#[cfg(test)]
#[path = "../../photo.rs"]
mod photo;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Stopped at any step, there is no picture, and the next one is as if nothing had been.
    #[test]
    fn a_render_can_be_stopped_once_the_card_has_it() {
        let gpu = card::any_card();
        let Some(card) = &gpu.card else { return };
        let editor = Editor::new(fcs_raw::decode(&photo::dng()).unwrap());
        let (params, control) = (DevelopParams::default(), Control::default());
        let whole = gpu.render_rgb8(&editor, &params, &View::fit(100), &control);
        let whole = whole.unwrap().image;
        let stage = editor.stage(&params, &View::fit(100), &control);
        let stage = stage.unwrap().unwrap();
        for steps in 0..5 {
            *card.held.lock().unwrap() = Held::default();
            let asked = Cell::new(0);
            let wanted = || asked.replace(asked.get() + 1) < steps;
            assert!(card.bytes(&stage, &wanted).is_none(), "after {steps}");
            let held = card.held.lock().unwrap().light.0.is_some();
            assert_eq!(held, steps > 0, "after {steps}");
            assert_eq!(card.bytes(&stage, &|| true).unwrap(), whole);
        }
    }
}
