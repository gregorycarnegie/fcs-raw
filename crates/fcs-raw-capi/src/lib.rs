//! The C interface of [`fcs_raw`], whose header is `include/fcs_raw.h`. What is not C's own business is in
//! [`plain`], which `fcs-raw-py` uses too.

pub mod plain;

use fcs_raw::edit::{Control, DevelopParams, Editor, Ticket, View};
use fcs_raw::metadata::{Metadata, Sidecar};
use fcs_raw::{Error, Result};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// The interface this library has: `major << 16 | minor`. A program compiled with this header gives
/// this to `fcs_open`. Within a major, functions and names are only added.
pub const FCS_ABI: u32 = 1 << 16;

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
/// or after it is closed.
#[allow(non_camel_case_types)]
pub struct fcs_editor {
    editor: Editor,
    about: Metadata,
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
            let editor = Editor::new(fcs_raw::decode(bytes)?);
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
            let raw = editor
                .as_ref()
                .ok_or_else(|| missing("editor"))?
                .editor
                .raw();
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
            let own = &editor.as_ref().ok_or_else(|| missing("editor"))?.editor;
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
    unsafe { editor.as_ref() }.map_or(0, |e| e.editor.ticket().into())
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
            own: editor.as_ref().ok_or_else(|| missing("editor"))?,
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
            let own = &a.own.editor;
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
/// `format`, one of `jpeg`, `png`, `tiff` and `jxl`, and if need be `quality`, `compress`, `bits`, `keep` (`all`,
/// `rights` or `nothing`), `redact` (a list of `location` and `identifiers`) and `profile`.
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
            let (own, about) = (&a.own.editor, &a.own.about);
            let file = plain::export(own, about, &a.params, &a.view, options, &a.control)?;
            give(out, handed(file));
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
