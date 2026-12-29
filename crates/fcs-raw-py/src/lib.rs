//! The Python module `fcs_raw`. See README.md for its use and `fcs_raw.pyi` for its types.

#![allow(missing_docs, reason = "nothing here is for Rust to call")]

use fcs_raw::edit::{Control, DevelopParams, Editor, Ticket, View};
use fcs_raw::metadata::{Metadata, Sidecar as Beside};
use fcs_raw::{Error, Raw};
use fcs_raw_capi::plain;
use pyo3::exceptions::{PyBufferError, PyException, PyOSError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyString};
use pyo3::{create_exception, ffi};
use std::ffi::{c_int, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, PoisonError};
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

/// A photo that was decoded, ready to be rendered, from several threads if need be.
#[pyclass(frozen)]
struct Photo {
    editor: Editor<Raw>,
    about: Metadata,
}

#[pymethods]
impl Photo {
    #[new]
    fn new(py: Python, data: &[u8]) -> PyResult<Self> {
        // shortcut: decoding is not stopped by Ctrl+C, as it takes no flag; it is a second at most.
        py.detach(|| {
            Ok(Self {
                editor: Editor::new(fcs_raw::decode(data)?),
                about: fcs_raw::metadata::read(data).unwrap_or_default(),
            })
        })
        .map_err(raised)
    }

    /// The width and height that a render of the whole picture has.
    #[pyo3(signature = (recipe=None, longest=None))]
    fn size(
        &self,
        recipe: Option<&Bound<PyAny>>,
        longest: Option<usize>,
    ) -> PyResult<(usize, usize)> {
        let params = self::recipe(recipe)?;
        self.editor.size(&params, longest).map_err(raised)
    }

    /// The sensor's samples as they were decoded.
    fn samples(&self, py: Python) -> Image {
        let raw = self.editor.raw();
        let samples = py.detach(|| match plain::samples(raw) {
            Ok(floats) => Samples::Floats(floats.to_vec()),
            Err(whole) => Samples::Sixteen(whole.to_vec()),
        });
        Image::new(raw.width, raw.height, raw.cpp, samples)
    }

    /// A number for the next render: those given an earlier one stop.
    fn ticket(&self) -> u64 {
        self.editor.ticket().into()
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
        let editor = &self.editor;
        away(py, &flag(cancel), |stop| {
            let mut control = Control::default().cancel(stop);
            if let Some(ticket) = ticket {
                control = control.ticket(Ticket::from(ticket));
            }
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
    #[pyo3(signature = (format, recipe=None, *, longest=None, region=None, space="srgb", cancel=None, **options))]
    #[allow(clippy::too_many_arguments)]
    fn export<'py>(
        &self,
        py: Python<'py>,
        format: &str,
        recipe: Option<&Bound<PyAny>>,
        longest: Option<usize>,
        region: Option<(usize, usize, usize, usize)>,
        space: &str,
        cancel: Option<&Bound<Cancel>>,
        options: Option<&Bound<PyDict>>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let params = self::recipe(recipe)?;
        let view = seen(py, longest, region, space)?;
        let all = PyDict::new(py);
        if let Some(options) = options {
            all.update(options.as_mapping())?;
        }
        all.set_item("format", format)?;
        let options = dumped(&all)?;
        let file = away(py, &flag(cancel), |stop| {
            let control = Control::default().cancel(stop);
            plain::export(
                &self.editor,
                &self.about,
                &params,
                &view,
                &options,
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
    m.add_class::<Image>()?;
    m.add_class::<Cancel>()?;
    m.add_class::<Photo>()?;
    m.add_class::<Sidecar>()
}
