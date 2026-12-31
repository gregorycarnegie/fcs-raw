//! The Python module `fcs_raw`. See README.md for its use and `fcs_raw.pyi` for its types.

#![allow(missing_docs, reason = "nothing here is for Rust to call")]

use fcs_raw::edit::{Control, DevelopParams, Editor, Ticket, View};
use fcs_raw::metadata::{Metadata, Sidecar as Beside};
use fcs_raw::{ColorProfile, Error, Raw};
use fcs_raw_capi::plain;
use pyo3::exceptions::{PyBufferError, PyException, PyOSError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyString};
use pyo3::{create_exception, ffi};
use std::ffi::{c_int, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard};
use std::time::Duration;

create_exception!(fcs_raw, RawError, PyException);
create_exception!(fcs_raw, UnrecognizedError, RawError);
create_exception!(fcs_raw, UnsupportedError, RawError);
create_exception!(fcs_raw, TooLargeError, RawError);
create_exception!(fcs_raw, DamagedError, RawError);
create_exception!(fcs_raw, CancelledError, RawError);
create_exception!(fcs_raw, ChangedError, RawError);

fn raised(e: Error) -> PyErr {
    let text = e.to_string();
    match e {
        Error::Unrecognized(_) => UnrecognizedError::new_err(text),
        Error::Unsupported(_) => UnsupportedError::new_err(text),
        Error::TooLarge(_) => TooLargeError::new_err(text),
        Error::Damaged(_) => DamagedError::new_err(text),
        Error::Inconsistent(_) => PyValueError::new_err(text),
        Error::Cancelled(_) => CancelledError::new_err(text),
        Error::Changed(_) => ChangedError::new_err(text),
        Error::Io(_) => PyOSError::new_err(text),
        _ => RawError::new_err(text),
    }
}

/// JSON as Python's own values.
fn loaded<'py>(py: Python<'py>, json: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import("json")?.call_method1("loads", (json,))
}

/// Python's values as JSON.
fn dumped(value: &Bound<PyAny>) -> PyResult<String> {
    let json = value.py().import("json")?.call_method1("dumps", (value,))?;
    json.extract()
}

/// A recipe as `None`, text, or a dictionary, which is of this library's version if it does not say.
fn recipe(value: Option<&Bound<PyAny>>) -> PyResult<DevelopParams> {
    let Some(value) = value else {
        return Ok(DevelopParams::default());
    };
    let json = match value.cast::<PyString>() {
        Ok(text) => text.extract()?,
        Err(_) => {
            let all = value.py().get_type::<PyDict>().call1((value,))?;
            all.call_method1("setdefault", ("version", fcs_raw::edit::PARAMS_VERSION))?;
            dumped(&all)?
        }
    };
    plain::recipe(&json).map_err(raised)
}

fn seen(
    py: Python,
    longest: Option<usize>,
    region: Option<(usize, usize, usize, usize)>,
    space: &str,
) -> PyResult<View> {
    let all = PyDict::new(py);
    all.set_item("longest", longest)?;
    all.set_item("region", region)?;
    all.set_item("space", space)?;
    plain::view(&dumped(&all)?).map_err(raised)
}

/// Runs `work` with Python's other threads free to run, and stops it by the flag it is given if Python
/// gets a signal, such as Ctrl+C.
fn away<T: Send>(
    py: Python,
    stop: &AtomicBool,
    work: impl FnOnce(&AtomicBool) -> fcs_raw::Result<T> + Send,
) -> PyResult<T> {
    py.detach(|| {
        std::thread::scope(|scope| {
            let (tell, hear) = channel();
            scope.spawn(move || {
                let _ = tell.send(work(stop));
            });
            let mut signalled = None;
            loop {
                match hear.recv_timeout(Duration::from_millis(50)) {
                    Ok(done) => {
                        // Whether or not it was finished before it could be stopped.
                        return match signalled {
                            Some(e) => Err(e),
                            None => done.map_err(raised),
                        };
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(RawError::new_err("a bug in fcs-raw: it panicked"));
                    }
                    Err(RecvTimeoutError::Timeout) if signalled.is_none() => {
                        signalled = Python::attach(|py| py.check_signals()).err();
                        if signalled.is_some() {
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        })
    })
}

/// What a photo's file holds, without decoding its picture.
#[pyfunction]
fn inspect<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyAny>> {
    let found = py.detach(|| fcs_raw::inspect(data)).map_err(raised)?;
    loaded(py, &plain::inspection(&found).to_string())
}

/// What a photo's file says of it.
#[pyfunction]
fn metadata<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyAny>> {
    let found = py
        .detach(|| fcs_raw::metadata::read(data))
        .map_err(raised)?;
    loaded(py, &plain::metadata(&found).to_string())
}

/// What can be done with a photo's file.
#[pyfunction]
fn capabilities<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyAny>> {
    let can = py.detach(|| plain::capabilities(data)).map_err(raised)?;
    loaded(py, &can.to_string())
}

/// A copy of a file with its metadata changed, and its picture as it was.
#[pyfunction]
#[pyo3(signature = (data, *, recipe=None, **change))]
fn updated<'py>(
    py: Python<'py>,
    data: &[u8],
    recipe: Option<&Bound<PyAny>>,
    change: Option<&Bound<PyDict>>,
) -> PyResult<Bound<'py, PyBytes>> {
    let all = options(py, change)?;
    if recipe.is_some() {
        all.set_item("recipe", loaded(py, &self::recipe(recipe)?.to_json())?)?;
    }
    if let Some(taken) = all.get_item("taken")?
        && taken.hasattr("isoformat")?
    {
        all.set_item("taken", taken.call_method0("isoformat")?)?;
    }
    let change = dumped(&all)?;
    let file = py.detach(|| plain::updated(data, &change));
    Ok(PyBytes::new(py, &file.map_err(raised)?))
}

/// The named arguments a function was given, as a dictionary of its own.
fn options<'py>(py: Python<'py>, given: Option<&Bound<PyDict>>) -> PyResult<Bound<'py, PyDict>> {
    let all = PyDict::new(py);
    if let Some(given) = given {
        all.update(given.as_mapping())?;
    }
    Ok(all)
}

enum Samples {
    Eight(Vec<u8>),
    Sixteen(Vec<u16>),
    Floats(Vec<f32>),
}

/// A picture: rows of pixels of samples, by Python's buffer protocol.
#[pyclass(frozen)]
struct Image {
    samples: Samples,
    shape: [ffi::Py_ssize_t; 3],
    strides: [ffi::Py_ssize_t; 3],
}

impl Image {
    fn new(width: usize, height: usize, channels: usize, samples: Samples) -> Self {
        let size = match samples {
            Samples::Eight(_) => 1,
            Samples::Sixteen(_) => 2,
            Samples::Floats(_) => 4,
        };
        let [h, w, c] = [height, width, channels].map(|v| v as ffi::Py_ssize_t);
        Self {
            samples,
            shape: [h, w, c],
            strides: [w * c * size, c * size, size],
        }
    }
}

#[pymethods]
impl Image {
    #[getter]
    fn width(&self) -> isize {
        self.shape[1]
    }

    #[getter]
    fn height(&self) -> isize {
        self.shape[0]
    }

    #[getter]
    fn shape(&self) -> (isize, isize, isize) {
        self.shape.into()
    }

    /// Lends Python the samples as they are.
    ///
    /// # Safety
    /// Python calls it, with a `view` to fill in.
    unsafe fn __getbuffer__(
        slf: Bound<Self>,
        view: *mut ffi::Py_buffer,
        flags: c_int,
    ) -> PyResult<()> {
        if view.is_null() {
            return Err(PyBufferError::new_err("no view to fill in"));
        }
        if flags & ffi::PyBUF_WRITABLE == ffi::PyBUF_WRITABLE {
            return Err(PyBufferError::new_err("an Image is read-only"));
        }
        let own = slf.get();
        let (data, bytes, size, format) = match &own.samples {
            Samples::Eight(v) => (v.as_ptr().cast::<c_void>(), v.len(), 1, c"B"),
            Samples::Sixteen(v) => (v.as_ptr().cast(), v.len() * 2, 2, c"H"),
            Samples::Floats(v) => (v.as_ptr().cast(), v.len() * 4, 4, c"f"),
        };
        let asked = |flag: c_int| flags & flag == flag;
        let or_none = |wanted: bool, p: *mut ffi::Py_ssize_t| match wanted {
            true => p,
            false => std::ptr::null_mut(),
        };
        // SAFETY: `view` is good to write to. The samples, the shape and the strides are in an object that
        // never changes, and which the view keeps alive by the reference in `obj`.
        unsafe {
            (*view).buf = data.cast_mut();
            (*view).len = bytes as ffi::Py_ssize_t;
            (*view).readonly = 1;
            (*view).itemsize = size;
            (*view).format = match asked(ffi::PyBUF_FORMAT) {
                true => format.as_ptr().cast_mut(),
                false => std::ptr::null_mut(),
            };
            (*view).ndim = 3;
            (*view).shape = or_none(asked(ffi::PyBUF_ND), own.shape.as_ptr().cast_mut());
            (*view).strides = or_none(asked(ffi::PyBUF_STRIDES), own.strides.as_ptr().cast_mut());
            (*view).suboffsets = std::ptr::null_mut();
            (*view).internal = std::ptr::null_mut();
            (*view).obj = slf.into_ptr();
        }
        Ok(())
    }
}

/// Stops the renders it was given to.
#[pyclass(frozen)]
struct Cancel(Arc<AtomicBool>);

#[pymethods]
impl Cancel {
    #[new]
    fn new() -> Self {
        Self(Arc::default())
    }

    /// Stops them, and those to come.
    fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Lets it be used again.
    fn clear(&self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// The flag of `cancel`, or one of this render's own. A signal sets it too, as it does the render.
fn flag(cancel: Option<&Bound<Cancel>>) -> Arc<AtomicBool> {
    cancel.map_or_else(Arc::default, |c| c.get().0.clone())
}

fn control(stop: &AtomicBool, ticket: Option<u64>) -> Control<'_> {
    let control = Control::default().cancel(stop);
    match ticket {
        Some(ticket) => control.ticket(Ticket::from(ticket)),
        None => control,
    }
}

/// A mask's width, height and samples, from rows of 32-bit floats by the buffer protocol, such as a numpy
/// array's.
fn rows(mask: &Bound<PyAny>) -> PyResult<(usize, usize, Vec<f32>)> {
    let view = mask
        .py()
        .import("builtins")?
        .call_method1("memoryview", (mask,))?;
    let shape: Vec<usize> = view.getattr("shape")?.extract()?;
    let format: String = view.getattr("format")?.extract()?;
    let ([height, width], "f") = (&shape[..], format.trim_start_matches(['<', '='])) else {
        return Err(PyValueError::new_err("a mask is rows of 32-bit floats"));
    };
    // In rows of the machine's own floats, whatever the view's strides are.
    let bytes = view.call_method0("tobytes")?;
    let bytes = bytes.cast::<PyBytes>()?.as_bytes();
    let samples = bytes.as_chunks().0.iter().map(|b| f32::from_ne_bytes(*b));
    Ok((*width, *height, samples.collect()))
}

/// A photo that was decoded, ready to be rendered, from several threads if need be.
#[pyclass(frozen)]
struct Photo {
    editor: RwLock<Editor<Raw>>,
    about: Metadata,
}

impl Photo {
    /// The editor for a render. One that panicked left it as good as it was. With Python's lock given up:
    /// what holds this one may want that.
    fn own(&self) -> RwLockReadGuard<'_, Editor<Raw>> {
        self.editor.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the editor when the renders under way are done.
    fn change<T>(&self, how: impl FnOnce(&mut Editor<Raw>) -> T) -> T {
        how(&mut self.editor.write().unwrap_or_else(PoisonError::into_inner))
    }
}

#[pymethods]
impl Photo {
    #[new]
    fn new(py: Python, data: &[u8]) -> PyResult<Self> {
        // shortcut: decoding is not stopped by Ctrl+C, as it takes no flag; it is a second at most.
        py.detach(|| {
            Ok(Self {
                editor: RwLock::new(Editor::new(fcs_raw::decode(data)?)),
                about: fcs_raw::metadata::read(data).unwrap_or_default(),
            })
        })
        .map_err(raised)
    }

    /// The width and height that a render of the whole picture has.
    #[pyo3(signature = (recipe=None, longest=None))]
    fn size(
        &self,
        py: Python,
        recipe: Option<&Bound<PyAny>>,
        longest: Option<usize>,
    ) -> PyResult<(usize, usize)> {
        let params = self::recipe(recipe)?;
        py.detach(|| self.own().size(&params, longest))
            .map_err(raised)
    }

    /// The sensor's samples as they were decoded.
    fn samples(&self, py: Python) -> Image {
        py.detach(|| {
            let own = self.own();
            let raw = own.raw();
            let samples = match plain::samples(raw) {
                Ok(floats) => Samples::Floats(floats.to_vec()),
                Err(whole) => Samples::Sixteen(whole.to_vec()),
            };
            Image::new(raw.width, raw.height, raw.cpp, samples)
        })
    }

    /// A number for the next render: those given an earlier one stop.
    fn ticket(&self, py: Python) -> u64 {
        py.detach(|| self.own().ticket().into())
    }

    /// Gives it the camera profile `dcp`, a DCP file, or takes that away.
    fn set_profile(&self, py: Python, dcp: Option<&[u8]>) -> PyResult<()> {
        py.detach(|| {
            let profile = dcp.map(ColorProfile::from_dcp).transpose()?;
            self.change(|own| own.set_profile(profile))
        })
        .map_err(raised)
    }

    /// Gives it the lens profile in `file`, an LCP or a file of Lensfun's database, or takes that away.
    #[pyo3(signature = (file, **options))]
    fn set_lens(
        &self,
        py: Python,
        file: Option<&[u8]>,
        options: Option<&Bound<PyDict>>,
    ) -> PyResult<()> {
        let options = dumped(self::options(py, options)?.as_any())?;
        py.detach(|| {
            let lens = file.map(|f| plain::lens(f, &options, self.own().raw(), &self.about));
            let lens = lens.transpose()?;
            self.change(|own| own.set_lens(lens))
        })
        .map_err(raised)
    }

    /// Gives it the lookup table in `cube`, a `.cube` file, by the name a recipe has, or takes that away.
    #[pyo3(signature = (cube, name=""))]
    fn set_lut(&self, py: Python, cube: Option<&[u8]>, name: &str) -> PyResult<()> {
        py.detach(|| {
            let lut = cube.map(|c| plain::lut(name, c)).transpose()?;
            self.change(|own| own.set_lut(lut));
            Ok(())
        })
        .map_err(raised)
    }

    /// Gives it a mask that a recipe calls by `name`, rows of floats of 0 to 1, or takes that away.
    fn set_alpha(&self, py: Python, name: &str, mask: Option<&Bound<PyAny>>) -> PyResult<()> {
        let mask = mask.map(rows).transpose()?;
        py.detach(|| {
            let alpha = mask.map(|(w, h, samples)| plain::alpha(w, h, &samples));
            let alpha = alpha.transpose()?;
            self.change(|own| own.set_alpha(name, alpha));
            Ok(())
        })
        .map_err(raised)
    }

    /// Which of `files` the recipe was made with.
    #[pyo3(signature = (recipe, kind, files, **options))]
    fn find<'py>(
        &self,
        py: Python<'py>,
        recipe: Option<&Bound<PyAny>>,
        kind: &str,
        files: Vec<Vec<u8>>,
        options: Option<&Bound<PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let params = self::recipe(recipe)?;
        let options = dumped(self::options(py, options)?.as_any())?;
        let found = py.detach(|| {
            let files: Vec<&[u8]> = files.iter().map(Vec::as_slice).collect();
            plain::find(&self.own(), &self.about, &params, kind, &files, &options)
        });
        loaded(py, &found.map_err(raised)?.to_string())
    }

    /// What keeps the recipe from being rendered here as it was made, and whose colours it has.
    #[pyo3(signature = (recipe=None))]
    fn check<'py>(
        &self,
        py: Python<'py>,
        recipe: Option<&Bound<PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let params = self::recipe(recipe)?;
        let found = py.detach(|| plain::checked(&self.own(), &params));
        loaded(py, &found.to_string())
    }

    /// The recipe with what it is rendered with here.
    #[pyo3(signature = (recipe=None))]
    fn recorded<'py>(
        &self,
        py: Python<'py>,
        recipe: Option<&Bound<PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let params = self::recipe(recipe)?;
        let made = py.detach(|| self.own().recorded(&params));
        loaded(py, &made.map_err(raised)?.to_json())
    }

    /// The light it was taken in, by its camera.
    fn as_shot<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let light = py.detach(|| plain::light(self.own().raw()));
        loaded(py, &light.to_string())
    }

    /// The white balance for a part of the upright picture to be grey.
    #[pyo3(signature = (area, recipe=None))]
    fn grey_card<'py>(
        &self,
        py: Python<'py>,
        area: [f32; 4],
        recipe: Option<&Bound<PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let params = self::recipe(recipe)?;
        let balance = py.detach(|| plain::grey(self.own().raw(), &params, area));
        loaded(py, &balance.map_err(raised)?.to_string())
    }

    /// A place in the picture the recipe renders as one in the whole upright picture.
    #[pyo3(signature = (place, recipe=None))]
    fn to_upright(
        &self,
        py: Python,
        place: [f32; 2],
        recipe: Option<&Bound<PyAny>>,
    ) -> PyResult<(f32, f32)> {
        let params = self::recipe(recipe)?;
        let there = py.detach(|| self.own().to_upright(&params, place));
        there.map(Into::into).map_err(raised)
    }

    /// Renders in 8 bits, and measures that.
    #[pyo3(signature = (recipe=None, *, longest=None, region=None, space="srgb", cancel=None, ticket=None))]
    #[allow(clippy::too_many_arguments)]
    fn scopes<'py>(
        &self,
        py: Python<'py>,
        recipe: Option<&Bound<PyAny>>,
        longest: Option<usize>,
        region: Option<(usize, usize, usize, usize)>,
        space: &str,
        cancel: Option<&Bound<Cancel>>,
        ticket: Option<u64>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let params = self::recipe(recipe)?;
        let view = seen(py, longest, region, space)?;
        let (w, h, found, text) = away(py, &flag(cancel), |stop| {
            let control = control(stop, ticket);
            let (image, found) = self.own().render_scopes(&params, &view, &control)?;
            let text = plain::scopes(&found).to_string();
            Ok((image.width, image.height, found, text))
        })?;
        let all = loaded(py, &text)?;
        let map = |v| Image::new(w, h, 1, Samples::Eight(v));
        all.set_item(
            "display_clipped",
            Bound::new(py, map(found.display_clipped))?,
        )?;
        let sensor = Some(found.sensor_clipped).filter(|v| !v.is_empty());
        let sensor = sensor.map(|v| Bound::new(py, map(v))).transpose()?;
        all.set_item("sensor_clipped", sensor)?;
        Ok(all)
    }

    /// Renders the picture as a device would show it, and which pixels are out of its gamut.
    #[pyo3(signature = (icc, recipe=None, *, longest=None, region=None, cancel=None, ticket=None, **options))]
    #[allow(clippy::too_many_arguments)]
    fn proof(
        &self,
        py: Python,
        icc: &[u8],
        recipe: Option<&Bound<PyAny>>,
        longest: Option<usize>,
        region: Option<(usize, usize, usize, usize)>,
        cancel: Option<&Bound<Cancel>>,
        ticket: Option<u64>,
        options: Option<&Bound<PyDict>>,
    ) -> PyResult<(Image, Image)> {
        let params = self::recipe(recipe)?;
        let view = seen(py, longest, region, "srgb")?;
        let options = dumped(self::options(py, options)?.as_any())?;
        away(py, &flag(cancel), |stop| {
            let control = control(stop, ticket);
            let made = plain::proof(&self.own(), &params, &view, icc, &options, &control)?;
            let (w, h) = (made.width, made.height);
            let far = made.out_of_gamut.into_iter().map(u8::from).collect();
            Ok((
                Image::new(w, h, made.channels, Samples::Eight(made.samples)),
                Image::new(w, h, 1, Samples::Eight(far)),
            ))
        })
    }

    /// A DNG of its samples.
    #[pyo3(signature = (**options))]
    fn dng<'py>(
        &self,
        py: Python<'py>,
        options: Option<&Bound<PyDict>>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let options = dumped(self::options(py, options)?.as_any())?;
        let file = py.detach(|| plain::dng(self.own().raw(), &self.about, &options));
        Ok(PyBytes::new(py, &file.map_err(raised)?))
    }

    /// Renders red, green and blue.
    #[pyo3(signature = (recipe=None, *, longest=None, region=None, space="srgb", depth=None, cancel=None, ticket=None))]
    #[allow(clippy::too_many_arguments)]
    fn render(
        &self,
        py: Python,
        recipe: Option<&Bound<PyAny>>,
        longest: Option<usize>,
        region: Option<(usize, usize, usize, usize)>,
        space: &str,
        depth: Option<&Bound<PyAny>>,
        cancel: Option<&Bound<Cancel>>,
        ticket: Option<u64>,
    ) -> PyResult<Image> {
        let params = self::recipe(recipe)?;
        let view = seen(py, longest, region, space)?;
        let depth = depth.map_or(Ok("8".to_owned()), |d| d.str()?.extract())?;
        away(py, &flag(cancel), |stop| {
            let control = control(stop, ticket);
            let editor = self.own();
            Ok(match depth.as_str() {
                "8" => {
                    let i = editor.render_rgb8(&params, &view, &control)?;
                    Image::new(i.width, i.height, 3, Samples::Eight(i.pixels))
                }
                "16" => {
                    let i = editor.render_rgb16(&params, &view, &control)?;
                    Image::new(i.width, i.height, 3, Samples::Sixteen(i.pixels))
                }
                "f32" => {
                    let i = editor.render(&params, &view, &control)?;
                    Image::new(i.width, i.height, 3, Samples::Floats(i.pixels))
                }
                other => {
                    let text = format!("depth is {other:?}, not 8, 16 or \"f32\"");
                    return Err(Error::Inconsistent(text));
                }
            })
        })
    }

    /// Renders, and makes a file of it.
    #[pyo3(signature = (format, recipe=None, *, longest=None, region=None, space="srgb", icc=None, cancel=None, **options))]
    #[allow(clippy::too_many_arguments)]
    fn export<'py>(
        &self,
        py: Python<'py>,
        format: &str,
        recipe: Option<&Bound<PyAny>>,
        longest: Option<usize>,
        region: Option<(usize, usize, usize, usize)>,
        space: &str,
        icc: Option<&[u8]>,
        cancel: Option<&Bound<Cancel>>,
        options: Option<&Bound<PyDict>>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let params = self::recipe(recipe)?;
        let view = seen(py, longest, region, space)?;
        let all = self::options(py, options)?;
        all.set_item("format", format)?;
        let options = dumped(&all)?;
        let file = away(py, &flag(cancel), |stop| {
            let control = Control::default().cancel(stop);
            plain::export(
                &self.own(),
                &self.about,
                &params,
                &view,
                &options,
                icc,
                &control,
            )
        })?;
        Ok(PyBytes::new(py, &file))
    }
}

/// The XMP file beside a photo.
#[pyclass(frozen)]
struct Sidecar(Mutex<Beside>);

impl Sidecar {
    fn own(&self) -> std::sync::MutexGuard<'_, Beside> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[pymethods]
impl Sidecar {
    /// Opens the sidecar of `photo`, or starts one if it has none.
    #[new]
    fn new(photo: PathBuf) -> PyResult<Self> {
        let own = Beside::open(Beside::find(photo)).map_err(raised)?;
        Ok(Self(Mutex::new(own)))
    }

    #[getter]
    fn path(&self) -> PathBuf {
        self.own().path().to_owned()
    }

    /// Its `recipe`, or `None`, and its `fields`.
    fn read<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let said = plain::sidecar(&self.own().xmp).map_err(raised)?;
        loaded(py, &said.to_string())
    }

    /// Sets the recipe, and fields: `None` takes one out, and what is not named stays.
    #[pyo3(signature = (*, recipe=None, fields=None))]
    fn change(
        &self,
        py: Python,
        recipe: Option<&Bound<PyAny>>,
        fields: Option<&Bound<PyDict>>,
    ) -> PyResult<()> {
        let all = PyDict::new(py);
        if recipe.is_some() {
            all.set_item("recipe", loaded(py, &self::recipe(recipe)?.to_json())?)?;
        }
        if let Some(fields) = fields {
            all.set_item("fields", fields)?;
        }
        plain::change(&mut self.own().xmp, &dumped(&all)?).map_err(raised)
    }

    /// Writes it. `ChangedError` if another program has since it was opened: open it again.
    fn save(&self) -> PyResult<()> {
        self.own().save().map_err(raised)
    }
}

/// Camera RAW decoding, editing, metadata and export.
#[pymodule(name = "fcs_raw")]
fn python(m: &Bound<PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add("RawError", py.get_type::<RawError>())?;
    m.add("UnrecognizedError", py.get_type::<UnrecognizedError>())?;
    m.add("UnsupportedError", py.get_type::<UnsupportedError>())?;
    m.add("TooLargeError", py.get_type::<TooLargeError>())?;
    m.add("DamagedError", py.get_type::<DamagedError>())?;
    m.add("CancelledError", py.get_type::<CancelledError>())?;
    m.add("ChangedError", py.get_type::<ChangedError>())?;
    m.add_function(wrap_pyfunction!(inspect, m)?)?;
    m.add_function(wrap_pyfunction!(metadata, m)?)?;
    m.add_function(wrap_pyfunction!(capabilities, m)?)?;
    m.add_function(wrap_pyfunction!(updated, m)?)?;
    m.add_class::<Image>()?;
    m.add_class::<Cancel>()?;
    m.add_class::<Photo>()?;
    m.add_class::<Sidecar>()
}
