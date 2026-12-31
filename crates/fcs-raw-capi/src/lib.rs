//! The C interface of [`fcs_raw`], whose header is `include/fcs_raw.h`. What is not C's own business is in
//! [`plain`], which `fcs-raw-py` uses too.

pub mod plain;

use fcs_raw::edit::{Control, DevelopParams, Editor, Ticket, View};
use fcs_raw::metadata::{Metadata, Sidecar};
use fcs_raw::{ColorProfile, Error, Result};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock, RwLockReadGuard};

/// The interface this library has: `major << 16 | minor`. A program compiled with this header gives
/// this to `fcs_open`. Within a major, functions and names are only added.
pub const FCS_ABI: u32 = 1 << 16 | 1;

/// Bytes that belong to the library. Give each back once to `fcs_free`, and to nothing else.
#[repr(C)]
#[allow(non_camel_case_types)]
pub struct fcs_buffer {
    /// The first byte, on a boundary of `align`.
    pub data: *mut u8,
    /// How many bytes there are.
    pub len: usize,
    /// The bytes of a sample: 1, 2 or 4.
    pub align: usize,
}

/// A photo that was decoded, ready to be rendered. Several threads may use one at once, but none while
/// or after it is closed. To give it a profile, a mask or a table waits for the renders under way, and
/// holds up those that come after.
#[allow(non_camel_case_types)]
pub struct fcs_editor {
    editor: RwLock<Editor>,
    about: Metadata,
}

impl fcs_editor {
    /// The editor for a render. One that panicked left it as good as it was.
    fn own(&self) -> RwLockReadGuard<'_, Editor> {
        self.editor.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<T>(&self, how: impl FnOnce(&mut Editor) -> T) -> T {
        how(&mut self.editor.write().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Stops renders that were given it.
#[allow(non_camel_case_types)]
pub struct fcs_cancel(AtomicBool);

/// The XMP file beside a photo. One thread at a time may use one.
#[allow(non_camel_case_types)]
pub struct fcs_sidecar(Sidecar);

/// What the functions that can fail return when all is well. On anything else only `message` is set, to text
/// for people in UTF-8, and has to be freed.
pub const FCS_OK: i32 = 0;
/// The bytes are not of a photo that is known.
pub const FCS_UNRECOGNIZED: i32 = 1;
/// The file, a recipe or the interface is of a kind that this library does not do.
pub const FCS_UNSUPPORTED: i32 = 2;
/// It would take more room than is allowed.
pub const FCS_TOO_LARGE: i32 = 3;
/// The file is damaged.
pub const FCS_DAMAGED: i32 = 4;
/// The arguments make no sense, or not together.
pub const FCS_INCONSISTENT: i32 = 5;
/// The render was stopped, by its flag or a later ticket.
pub const FCS_CANCELLED: i32 = 6;
/// A file was not read or written.
pub const FCS_IO: i32 = 7;
/// Another program has changed the sidecar.
pub const FCS_CHANGED: i32 = 8;
/// An error of a kind added since this interface.
pub const FCS_OTHER: i32 = 99;
/// A panic was caught: a bug in the library.
pub const FCS_PANIC: i32 = 100;

/// Bytes the caller lends, `len` of them.
///
/// # Safety
/// `data` must be good to read for `len` bytes as long as `'a`, or `len` 0.
unsafe fn lent<'a>(data: *const u8, len: usize) -> &'a [u8] {
    match data.is_null() || len == 0 {
        true => &[],
        // SAFETY: the caller's promise.
        false => unsafe { std::slice::from_raw_parts(data, len) },
    }
}

/// # Safety
/// As [`lent`].
unsafe fn text<'a>(data: *const u8, len: usize) -> Result<&'a str> {
    // SAFETY: the caller's promise.
    let bytes = unsafe { lent(data, len) };
    std::str::from_utf8(bytes).map_err(|e| Error::Inconsistent(format!("not UTF-8: {e}")))
}

fn handed<T>(mut all: Vec<T>) -> fcs_buffer {
    all.shrink_to_fit();
    let all = Box::leak(all.into_boxed_slice());
    fcs_buffer {
        data: all.as_mut_ptr().cast(),
        len: size_of_val(all),
        align: align_of::<T>(),
    }
}

/// Puts `value` where `to` points, if it does.
///
/// # Safety
/// `to` must be null or good to write a `T` to.
unsafe fn put<T>(to: *mut T, value: T) {
    if !to.is_null() {
        // SAFETY: the caller's promise. What was there is not read.
        unsafe { to.write(value) };
    }
}

/// Puts `buffer` where `to` points, or frees it if that is nowhere.
///
/// # Safety
/// `to` must be null or good to write to.
unsafe fn give(to: *mut fcs_buffer, buffer: fcs_buffer) {
    // SAFETY: the caller's promise, and `buffer` is one of `handed`'s.
    unsafe {
        match to.is_null() {
            true => fcs_free(buffer),
            false => to.write(buffer),
        }
    }
}

fn missing(what: &str) -> Error {
    Error::Inconsistent(format!("{what} is NULL"))
}

/// # Safety
/// `editor` must be null or open for as long as `'a`.
unsafe fn opened<'a>(editor: *const fcs_editor) -> Result<&'a fcs_editor> {
    // SAFETY: the caller's promise.
    unsafe { editor.as_ref() }.ok_or_else(|| missing("editor"))
}

/// Runs `call`, and has what is wrong with it as a number and in `message`.
///
/// # Safety
/// `message` must be null or good to write to.
unsafe fn answer(message: *mut fcs_buffer, call: impl FnOnce() -> Result<()>) -> i32 {
    let (code, text) = match catch_unwind(AssertUnwindSafe(call)) {
        Ok(Ok(())) => return FCS_OK,
        Ok(Err(e)) => (plain::code(&e), e.to_string()),
        Err(_) => (FCS_PANIC, "a bug in fcs-raw: it panicked".to_owned()),
    };
    // SAFETY: the caller's promise.
    unsafe { give(message, handed(text.into_bytes())) };
    code
}

/// The interface this library has: `FCS_ABI` of the header it was made with.
#[unsafe(no_mangle)]
pub extern "C" fn fcs_abi() -> u32 {
    FCS_ABI
}

/// Gives back what the library made. A buffer whose `data` is NULL may be given too.
///
/// # Safety
/// `buffer` must be as the library set it, and not given back before.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_free(buffer: fcs_buffer) {
    fn back<T>(data: *mut u8, len: usize) {
        let all = std::ptr::slice_from_raw_parts_mut(data.cast::<T>(), len / size_of::<T>());
        // SAFETY: `handed` made it of a box of just these.
        drop(unsafe { Box::from_raw(all) });
    }
    match buffer.align {
        _ if buffer.data.is_null() => {}
        1 => back::<u8>(buffer.data, buffer.len),
        2 => back::<u16>(buffer.data, buffer.len),
        4 => back::<f32>(buffer.data, buffer.len),
        // None of this library's: left alone.
        _ => {}
    }
}

/// What a photo's file holds, as JSON in `json`, without decoding its picture.
///
/// # Safety
/// `bytes` must be good to read for `len` bytes; `json` and `message` to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_inspect(
    bytes: *const u8,
    len: usize,
    json: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let found = fcs_raw::inspect(lent(bytes, len))?;
            give(
                json,
                handed(plain::inspection(&found).to_string().into_bytes()),
            );
            Ok(())
        })
    }
}

/// What a photo's file says of it, as JSON in `json`.
///
/// # Safety
/// As `fcs_inspect`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_metadata(
    bytes: *const u8,
    len: usize,
    json: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let found = fcs_raw::metadata::read(lent(bytes, len))?;
            give(
                json,
                handed(plain::metadata(&found).to_string().into_bytes()),
            );
            Ok(())
        })
    }
}

/// What can be done with a photo's file, as JSON: whether it `opens`, from a `sensor`'s samples, can be saved as
/// `dng`, and where changes to its `metadata` go: `copy`, by `fcs_updated`; `signed_copy`, by that if it is told
/// what to do with the file's Content Credentials; or `sidecar`, and then `why`.
///
/// # Safety
/// As `fcs_inspect`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_capabilities(
    bytes: *const u8,
    len: usize,
    json: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let can = plain::capabilities(lent(bytes, len))?;
            give(json, handed(can.to_string().into_bytes()));
            Ok(())
        })
    }
}

/// A copy of a file with its metadata changed, and its picture as it was. `change` is JSON: `recipe` and `fields`
/// as for `fcs_sidecar_change`; `taken`, a time such as `2026-12-31T23:59:59+01:00`, or null to take it out; `shift`, by
/// how many seconds to move it; `offset`, how many minutes the camera's clock was ahead of UTC; `gps`, with
/// `latitude`, `longitude` and `altitude`, or null; `credentials`, one of `refuse`, `remove` and `keep`, for a file that is
/// signed; and `redact`, a list as for `fcs_export`.
///
/// # Safety
/// `bytes` and `change` must be good to read for their lengths; the rest to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_updated(
    bytes: *const u8,
    len: usize,
    change: *const u8,
    change_len: usize,
    out: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let file = plain::updated(lent(bytes, len), text(change, change_len)?)?;
            give(out, handed(file));
            Ok(())
        })
    }
}

/// Decodes a photo. `abi` is `FCS_ABI`: another major, or a later minor than the library's, is refused.
/// `bytes` are not needed after.
///
/// # Safety
/// `bytes` must be good to read for `len` bytes; `out` and `message` to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_open(
    abi: u32,
    bytes: *const u8,
    len: usize,
    out: *mut *mut fcs_editor,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            if abi >> 16 != FCS_ABI >> 16 || abi > FCS_ABI {
                let (own, given) = (FCS_ABI, abi);
                return Err(Error::Unsupported(format!(
                    "the library's interface is {own:#x}, not {given:#x}"
                )));
            }
            if out.is_null() {
                return Err(missing("out"));
            }
            let bytes = lent(bytes, len);
            let editor = RwLock::new(Editor::new(fcs_raw::decode(bytes)?));
            let about = fcs_raw::metadata::read(bytes).unwrap_or_default();
            out.write(Box::into_raw(Box::new(fcs_editor { editor, about })));
            Ok(())
        })
    }
}

/// Closes a photo. NULL may be given.
///
/// # Safety
/// `editor` must be from `fcs_open` and not closed, and in no other call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_close(editor: *mut fcs_editor) {
    if !editor.is_null() {
        // SAFETY: the caller's promise.
        drop(unsafe { Box::from_raw(editor) });
    }
}

/// The sensor's samples as decoded, row by row: 16-bit numbers, or 32-bit floats if `out`'s `align` is 4.
/// `channels` is 1 for a mosaic or a grey sensor, else 3.
///
/// # Safety
/// `editor` must be open; the rest good to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_samples(
    editor: *const fcs_editor,
    width: *mut usize,
    height: *mut usize,
    channels: *mut usize,
    out: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let own = opened(editor)?.own();
            let raw = own.raw();
            put(width, raw.width);
            put(height, raw.height);
            put(channels, raw.cpp);
            if !out.is_null() {
                out.write(match plain::samples(raw) {
                    Ok(floats) => handed(floats.to_vec()),
                    Err(whole) => handed(whole.to_vec()),
                });
            }
            Ok(())
        })
    }
}

/// The size a render of the whole picture has. `longest` is that of the view, or 0 for the full size.
///
/// # Safety
/// `editor` must be open, `recipe` good to read for `recipe_len` bytes, the rest to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_size(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    longest: usize,
    width: *mut usize,
    height: *mut usize,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let own = opened(editor)?.own();
            let params = plain::recipe(text(recipe, recipe_len)?)?;
            let (w, h) = own.size(&params, (longest > 0).then_some(longest))?;
            put(width, w);
            put(height, h);
            Ok(())
        })
    }
}

/// A number for the next render, as a slider moves: renders given an earlier one stop with
/// `Cancelled`. 0, which is no such number, if `editor` is NULL.
///
/// # Safety
/// `editor` must be open, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_ticket(editor: *const fcs_editor) -> u64 {
    // SAFETY: the caller's promise.
    unsafe { editor.as_ref() }.map_or(0, |e| e.own().ticket().into())
}

/// What a render is given.
struct Asked<'a> {
    own: &'a fcs_editor,
    params: DevelopParams,
    view: View,
    control: Control<'a>,
}

/// # Safety
/// `editor` must be open, the texts good to read, and `cancel` alive or null.
#[allow(clippy::too_many_arguments)]
unsafe fn asked<'a>(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    view: *const u8,
    view_len: usize,
    cancel: *const fcs_cancel,
    ticket: u64,
) -> Result<Asked<'a>> {
    // SAFETY: the caller's promises.
    unsafe {
        let mut control = Control::default();
        if let Some(cancel) = cancel.as_ref() {
            control = control.cancel(&cancel.0);
        }
        if ticket != 0 {
            control = control.ticket(Ticket::from(ticket));
        }
        Ok(Asked {
            own: opened(editor)?,
            params: plain::recipe(text(recipe, recipe_len)?)?,
            view: plain::view(text(view, view_len)?)?,
            control,
        })
    }
}

/// Renders red, green and blue of `sizeof(sample)` bytes each, row by row, to `out`.
///
/// `depth` is 8 for bytes, 16 for 16-bit numbers, or 32 for floats, where 1 is white and nothing is cut.
/// `recipe` is the settings as JSON, and `view` which part to render, how large and in which colours,
/// such as `{"longest": 1280, "region": [0, 0, 640, 480], "space": "display_p3"}`; either may be
/// empty. `cancel` may be NULL and `ticket` 0.
///
/// # Safety
/// `editor` must be open and `cancel` alive; the texts good to read; the rest to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_render(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    view: *const u8,
    view_len: usize,
    depth: u32,
    cancel: *const fcs_cancel,
    ticket: u64,
    width: *mut usize,
    height: *mut usize,
    out: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let a = asked(editor, recipe, recipe_len, view, view_len, cancel, ticket)?;
            let own = a.own.own();
            let (w, h, made) = match depth {
                8 => {
                    let i = own.render_rgb8(&a.params, &a.view, &a.control)?;
                    (i.width, i.height, handed(i.pixels))
                }
                16 => {
                    let i = own.render_rgb16(&a.params, &a.view, &a.control)?;
                    (i.width, i.height, handed(i.pixels))
                }
                32 => {
                    let i = own.render(&a.params, &a.view, &a.control)?;
                    (i.width, i.height, handed(i.pixels))
                }
                _ => return Err(Error::Inconsistent("depth is not 8, 16 or 32".into())),
            };
            put(width, w);
            put(height, h);
            give(out, made);
            Ok(())
        })
    }
}

/// Renders as `fcs_render` and makes a file of it, with the photo's metadata. `options` is JSON:
/// `format`, one of `jpeg`, `png`, `tiff`, `jxl` and `exr`, and if need be `quality`, `compress`, `bits`, `keep` (`all`,
/// `rights` or `nothing`), `redact` (a list of `location` and `identifiers`) and `profile`. A JPEG may have `chroma`
/// (`full`, `half_width` or `half`), `progressive` and `gain_map`, for how many cd/m² of an HDR display. An `exr`, and a
/// `tiff` of 32 `bits`, have the scene's light, before any tone curve.
///
/// # Safety
/// As `fcs_render`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_export(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    view: *const u8,
    view_len: usize,
    options: *const u8,
    options_len: usize,
    cancel: *const fcs_cancel,
    out: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let a = asked(editor, recipe, recipe_len, view, view_len, cancel, 0)?;
            let options = text(options, options_len)?;
            let (own, about) = (a.own.own(), &a.own.about);
            let file = plain::export(&own, about, &a.params, &a.view, options, None, &a.control)?;
            give(out, handed(file));
            Ok(())
        })
    }
}

/// Exports as `fcs_export` does, in the colours of the device whose ICC profile `icc` is: a `jpeg`, `png` or `tiff`,
/// as the profile's kind allows. `options` may have `intent`, one of `relative`, `perceptual`, `saturation`
/// and `absolute`, and `black_point`, true unless said. The view's `space` has no part in it.
///
/// # Safety
/// As `fcs_export`, and `icc` good to read for `icc_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_export_device(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    view: *const u8,
    view_len: usize,
    icc: *const u8,
    icc_len: usize,
    options: *const u8,
    options_len: usize,
    cancel: *const fcs_cancel,
    out: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let a = asked(editor, recipe, recipe_len, view, view_len, cancel, 0)?;
            let (options, icc) = (text(options, options_len)?, Some(lent(icc, icc_len)));
            let (own, about) = (a.own.own(), &a.own.about);
            let file = plain::export(&own, about, &a.params, &a.view, options, icc, &a.control)?;
            give(out, handed(file));
            Ok(())
        })
    }
}

/// A DNG of the photo's samples, without a render. `options` is JSON, or empty: `compress`; `lens`, whether what
/// the file says of its lens goes along as corrections; and `keep` and `redact` as for `fcs_export`.
///
/// # Safety
/// `editor` must be open, `options` good to read for `options_len` bytes, the rest to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_dng(
    editor: *const fcs_editor,
    options: *const u8,
    options_len: usize,
    out: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let editor = opened(editor)?;
            let options = text(options, options_len)?;
            let file = plain::dng(editor.own().raw(), &editor.about, options)?;
            give(out, handed(file));
            Ok(())
        })
    }
}

/// Gives a photo the camera profile `dcp`, a DCP file, or takes the one it was given away if `len` is 0. One
/// for another camera is refused.
///
/// # Safety
/// `editor` must be open, `dcp` good to read for `len` bytes, `message` to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_set_profile(
    editor: *const fcs_editor,
    dcp: *const u8,
    len: usize,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let profile = match lent(dcp, len) {
                [] => None,
                dcp => Some(ColorProfile::from_dcp(dcp)?),
            };
            opened(editor)?.change(|own| own.set_profile(profile))
        })
    }
}

/// Gives a photo the lens profile in `file`, an Adobe LCP or a file of Lensfun's database, or takes it away if
/// `len` is 0. `options` is JSON, or empty: `lens`, its name in Lensfun's; `focal_length`, `aperture`, `distance` in
/// metres and `crop_factor`, in place of what the photo says; and `straighten`, for a fisheye of
/// Lensfun's.
///
/// # Safety
/// As `fcs_set_profile`, and `options` good to read for `options_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_set_lens(
    editor: *const fcs_editor,
    file: *const u8,
    len: usize,
    options: *const u8,
    options_len: usize,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let editor = opened(editor)?;
            let options = text(options, options_len)?;
            let lens = match lent(file, len) {
                [] => None,
                file => Some(plain::lens(
                    file,
                    options,
                    editor.own().raw(),
                    &editor.about,
                )?),
            };
            editor.change(|own| own.set_lens(lens))
        })
    }
}

/// Gives a photo the lookup table in `cube`, a `.cube` file, by the name that a recipe's `lut` has, or takes it
/// away if `len` is 0.
///
/// # Safety
/// As `fcs_set_profile`, and `name` good to read for `name_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_set_lut(
    editor: *const fcs_editor,
    name: *const u8,
    name_len: usize,
    cube: *const u8,
    len: usize,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let name = text(name, name_len)?;
            let lut = match lent(cube, len) {
                [] => None,
                cube => Some(plain::lut(name, cube)?),
            };
            opened(editor)?.change(|own| own.set_lut(lut));
            Ok(())
        })
    }
}

/// Gives a photo a mask that a recipe calls by `name`: `width` times `height` numbers of 0 to 1, row by row, over the
/// whole upright picture. NULL for `samples` takes that mask away.
///
/// # Safety
/// `editor` must be open, `name` good to read for `name_len` bytes, `samples` for `width * height` floats,
/// `message` to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_set_alpha(
    editor: *const fcs_editor,
    name: *const u8,
    name_len: usize,
    width: usize,
    height: usize,
    samples: *const f32,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let name = text(name, name_len)?;
            let alpha = if samples.is_null() {
                None
            } else {
                let most = isize::MAX as usize / size_of::<f32>();
                let count = width.checked_mul(height).filter(|n| *n <= most);
                let count = count.ok_or_else(|| Error::TooLarge("the mask".into()))?;
                let samples = std::slice::from_raw_parts(samples, count);
                Some(plain::alpha(width, height, samples)?)
            };
            opened(editor)?.change(|own| own.set_alpha(name, alpha));
            Ok(())
        })
    }
}

/// Which of `count` files a recipe was made with, as JSON: `{"index": 1}`, or `{"problem": "changed"}`, one of
/// `missing`, `changed`, `ambiguous` and `incompatible`. `kind` is `profile`, for DCP files; `lens`, with `options` as for
/// `fcs_set_lens`; or `lut`.
///
/// # Safety
/// `editor` must be open; `files` and `lens` good to read for `count` pointers and lengths, and each of
/// those files for its length; the texts to read; the rest to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_find(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    kind: *const u8,
    kind_len: usize,
    files: *const *const u8,
    lens: *const usize,
    count: usize,
    options: *const u8,
    options_len: usize,
    json: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let editor = opened(editor)?;
            let params = plain::recipe(text(recipe, recipe_len)?)?;
            if count > 0 && (files.is_null() || lens.is_null()) {
                return Err(missing("files or lens"));
            }
            let all: Vec<&[u8]> = (0..count)
                .map(|i| lent(files.add(i).read(), lens.add(i).read()))
                .collect();
            let (kind, options) = (text(kind, kind_len)?, text(options, options_len)?);
            let own = editor.own();
            let found = plain::find(&own, &editor.about, &params, kind, &all, options)?;
            give(json, handed(found.to_string().into_bytes()));
            Ok(())
        })
    }
}

/// What keeps a recipe from being rendered here as it was made, as JSON: `problems`, each with its `kind`, `name`,
/// `problem` as for `fcs_find` and a `message` for people; and `colors`, whose colours the picture has: `source`,
/// `name` and whether they were `given`.
///
/// # Safety
/// `editor` must be open, `recipe` good to read for `recipe_len` bytes, the rest to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_check(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    json: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let params = plain::recipe(text(recipe, recipe_len)?)?;
            let found = plain::checked(&opened(editor)?.own(), &params);
            give(json, handed(found.to_string().into_bytes()));
            Ok(())
        })
    }
}

/// A recipe with what it is rendered with here, the profiles, masks and tables by their contents, as JSON
/// for `fcs_check` and `fcs_find` to go by elsewhere.
///
/// # Safety
/// As `fcs_check`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_recorded(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    json: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let made = plain::recorded(&opened(editor)?.own(), text(recipe, recipe_len)?)?;
            give(json, handed(made.into_bytes()));
            Ok(())
        })
    }
}

/// The light a photo was taken in, by its camera, as JSON: `temperature` in kelvins and `tint`, or null if that
/// is not known.
///
/// # Safety
/// `editor` must be open; the rest good to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_as_shot(
    editor: *const fcs_editor,
    json: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let light = plain::light(opened(editor)?.own().raw());
            give(json, handed(light.to_string().into_bytes()));
            Ok(())
        })
    }
}

/// What a recipe's `white_balance` is to be, as JSON, for a part of the picture to be grey: `width` by `height` from
/// `x` and `y`, of 0 to 1 of the whole upright picture, as `fcs_to_upright` gives them.
///
/// # Safety
/// As `fcs_check`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_grey_card(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    json: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let params = plain::recipe(text(recipe, recipe_len)?)?;
            let area = [x, y, width, height];
            let balance = plain::grey(opened(editor)?.own().raw(), &params, area)?;
            give(json, handed(balance.to_string().into_bytes()));
            Ok(())
        })
    }
}

/// Changes a place in the picture a recipe renders, `x` and `y` of 0 to 1 of its width and height, to the same
/// place in the whole upright picture, which masks, spots and grey areas are placed by.
///
/// # Safety
/// `editor` must be open, `recipe` good to read for `recipe_len` bytes, `x` and `y` to read and write,
/// `message` to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_to_upright(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    x: *mut f32,
    y: *mut f32,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let params = plain::recipe(text(recipe, recipe_len)?)?;
            if x.is_null() || y.is_null() {
                return Err(missing("x or y"));
            }
            let place = [x.read(), y.read()];
            let [there, down] = opened(editor)?.own().to_upright(&params, place)?;
            x.write(there);
            y.write(down);
            Ok(())
        })
    }
}

/// Renders as `fcs_render` does in 8 bits, and measures that: `json` has `histogram`, for red, green and blue 256
/// counts each; `luminance`, 256; and `parade`, for each channel, each of `columns` columns and each level a count.
/// For each pixel, a byte of `display_clipped` has which channels are at their most (1 red, 2 green, 4 blue) and
/// at their least (8, 16 and 32), and one of `sensor_clipped` which the sensor clipped; that is empty for a
/// file of floats.
///
/// # Safety
/// As `fcs_render`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_scopes(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    view: *const u8,
    view_len: usize,
    cancel: *const fcs_cancel,
    ticket: u64,
    width: *mut usize,
    height: *mut usize,
    json: *mut fcs_buffer,
    display_clipped: *mut fcs_buffer,
    sensor_clipped: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let a = asked(editor, recipe, recipe_len, view, view_len, cancel, ticket)?;
            let (image, found) = a.own.own().render_scopes(&a.params, &a.view, &a.control)?;
            put(width, image.width);
            put(height, image.height);
            let text = plain::scopes(&found).to_string();
            give(json, handed(text.into_bytes()));
            give(display_clipped, handed(found.display_clipped));
            give(sensor_clipped, handed(found.sensor_clipped));
            Ok(())
        })
    }
}

/// Renders the picture as the device of the ICC profile `icc` would show it, in 8 bits of red, green and blue
/// for a display. `options` is JSON, or empty: `intent` and `black_point` as for `fcs_export_device`; `paper`, whether to
/// show the paper's white; `display`, the space of what it is shown on, `srgb` if not said; `far`, how many ΔE00
/// out of reach is out of gamut, 2 if not said; and `paint`, a colour of three bytes to show that in.
/// `out_of_gamut` has a byte for each pixel, 1 where that is.
///
/// # Safety
/// As `fcs_render`, and `icc` and `options` good to read for their lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_proof(
    editor: *const fcs_editor,
    recipe: *const u8,
    recipe_len: usize,
    view: *const u8,
    view_len: usize,
    icc: *const u8,
    icc_len: usize,
    options: *const u8,
    options_len: usize,
    cancel: *const fcs_cancel,
    ticket: u64,
    width: *mut usize,
    height: *mut usize,
    out: *mut fcs_buffer,
    out_of_gamut: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let a = asked(editor, recipe, recipe_len, view, view_len, cancel, ticket)?;
            let (icc, options) = (lent(icc, icc_len), text(options, options_len)?);
            let own = a.own.own();
            let proof = plain::proof(&own, &a.params, &a.view, icc, options, &a.control)?;
            put(width, proof.width);
            put(height, proof.height);
            give(out, handed(proof.samples));
            let far = proof.out_of_gamut.into_iter().map(u8::from);
            give(out_of_gamut, handed(far.collect::<Vec<_>>()));
            Ok(())
        })
    }
}

/// A flag to stop renders by. Give it back to `fcs_cancel_free`.
#[unsafe(no_mangle)]
pub extern "C" fn fcs_cancel_new() -> *mut fcs_cancel {
    Box::into_raw(Box::new(fcs_cancel(AtomicBool::new(false))))
}

/// Stops the renders that were given `cancel`, from any thread, and those that will be if `stop` is not
/// 0; 0 lets it be used again.
///
/// # Safety
/// `cancel` must be from `fcs_cancel_new` and not freed, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_cancel_set(cancel: *const fcs_cancel, stop: i32) {
    // SAFETY: the caller's promise.
    if let Some(cancel) = unsafe { cancel.as_ref() } {
        cancel.0.store(stop != 0, Ordering::Relaxed);
    }
}

/// Frees a flag. NULL may be given.
///
/// # Safety
/// `cancel` must be from `fcs_cancel_new` and not freed, and no render may have it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_cancel_free(cancel: *mut fcs_cancel) {
    if !cancel.is_null() {
        // SAFETY: the caller's promise.
        drop(unsafe { Box::from_raw(cancel) });
    }
}

/// Opens the sidecar of the photo at `photo`, a path in UTF-8, or starts one if it has none.
///
/// # Safety
/// `photo` must be good to read for `photo_len` bytes; `out` and `message` to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_sidecar_open(
    photo: *const u8,
    photo_len: usize,
    out: *mut *mut fcs_sidecar,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let photo = PathBuf::from(text(photo, photo_len)?);
            if out.is_null() {
                return Err(missing("out"));
            }
            let own = Sidecar::open(Sidecar::find(photo))?;
            out.write(Box::into_raw(Box::new(fcs_sidecar(own))));
            Ok(())
        })
    }
}

/// What a sidecar has, as JSON: `recipe`, the settings, or null; and `fields`, such as `rating` and
/// `keywords`.
///
/// # Safety
/// `sidecar` must be open; the rest good to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_sidecar_read(
    sidecar: *const fcs_sidecar,
    json: *mut fcs_buffer,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let own = sidecar.as_ref().ok_or_else(|| missing("sidecar"))?;
            give(
                json,
                handed(plain::sidecar(&own.0.xmp)?.to_string().into_bytes()),
            );
            Ok(())
        })
    }
}

/// Changes a sidecar as JSON such as `{"recipe": {...}, "fields": {"rating": 5, "label": null}}` says:
/// null takes a field out, and what is not named stays. The file is as it was until `fcs_sidecar_save`.
///
/// # Safety
/// `sidecar` must be open, `json` good to read for `json_len` bytes, `message` to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_sidecar_change(
    sidecar: *mut fcs_sidecar,
    json: *const u8,
    json_len: usize,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            let own = sidecar.as_mut().ok_or_else(|| missing("sidecar"))?;
            plain::change(&mut own.0.xmp, text(json, json_len)?)
        })
    }
}

/// Writes a sidecar in the old one's place. If another program has changed it since it was opened,
/// that is `Changed` (8), and the file is left alone: open it again and make the change to that.
///
/// # Safety
/// `sidecar` must be open; `message` good to write to, or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_sidecar_save(
    sidecar: *mut fcs_sidecar,
    message: *mut fcs_buffer,
) -> i32 {
    // SAFETY: the caller's promises.
    unsafe {
        answer(message, || {
            sidecar.as_mut().ok_or_else(|| missing("sidecar"))?.0.save()
        })
    }
}

/// Closes a sidecar, without saving it. NULL may be given.
///
/// # Safety
/// `sidecar` must be from `fcs_sidecar_open` and not closed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fcs_sidecar_close(sidecar: *mut fcs_sidecar) {
    if !sidecar.is_null() {
        // SAFETY: the caller's promise.
        drop(unsafe { Box::from_raw(sidecar) });
    }
}
