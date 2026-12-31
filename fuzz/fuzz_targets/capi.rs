#![no_main]
//! The C interface, with what a program may give it: a byte for the function, and what goes to it,
//! apart from each other by NULs. Every call has to end as `fcs_raw.h` says: with `FCS_OK`, or a number
//! and a message; a panic that it would catch stops the fuzzer. Files that are decoded are for `raw`.

use fcs_raw_capi::*;
use libfuzzer_sys::fuzz_target;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

#[path = "../../crates/photo.rs"]
mod photo;

/// A buffer for the library to set, which goes back to it.
struct Buffer(fcs_buffer);

impl Buffer {
    fn new() -> Self {
        let data = null_mut();
        Self(fcs_buffer {
            data,
            len: 0,
            align: 0,
        })
    }

    fn bytes(&self) -> &[u8] {
        if self.0.data.is_null() {
            return &[];
        }
        assert!(self.0.data.addr().is_multiple_of(self.0.align));
        // SAFETY: the library set it.
        unsafe { std::slice::from_raw_parts(self.0.data, self.0.len) }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        let Buffer(fcs_buffer { data, len, align }) = *self;
        // SAFETY: as the library set it, and once.
        unsafe { fcs_free(fcs_buffer { data, len, align }) };
    }
}

fuzz_target!(init: {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).use_current_thread();
    pool.build_global().expect("the first pool");
}, |data: &[u8]| {
    static PHOTO: OnceLock<Vec<u8>> = OnceLock::new();
    let photo = PHOTO.get_or_init(photo::dng);
    let Some((&call, rest)) = data.split_first() else { return };
    // The last has the rest, NULs too: a file.
    let mut parts = rest.splitn(3, |&b| b == 0);
    let [a, b, c] = std::array::from_fn(|_| parts.next().unwrap_or_default());
    let (mut out, mut more, mut last, mut message) =
        (Buffer::new(), Buffer::new(), Buffer::new(), Buffer::new());
    let mut editor = null_mut();
    let (mut w, mut h) = (0, 0);
    let small = br#"{"longest":32}"#;
    // SAFETY: every pointer is to what is alive here, with its own length; what is `null` may be.
    let code = unsafe {
        let (pa, na, pb, nb, pc, nc) = (a.as_ptr(), a.len(), b.as_ptr(), b.len(), c.as_ptr(), c.len());
        let (view, seen) = (small.as_ptr(), small.len());
        let said = &raw mut message.0;
        let to = &raw mut out.0;
        assert_eq!(fcs_open(FCS_ABI, photo.as_ptr(), photo.len(), &mut editor, said), FCS_OK);
        match call % 19 {
            0 => fcs_inspect(rest.as_ptr(), rest.len(), to, said),
            1 => fcs_capabilities(rest.as_ptr(), rest.len(), to, said),
            2 => fcs_updated(photo.as_ptr(), photo.len(), rest.as_ptr(), rest.len(), to, said),
            3 => fcs_updated(pc, nc, pa, na, to, said),
            4 => fcs_set_profile(editor, rest.as_ptr(), rest.len(), said),
            5 => {
                // One that is taken is to be rendered with.
                match fcs_set_lens(editor, pc, nc, pa, na, said) {
                    FCS_OK => fcs_render(editor, pb, nb, view, seen, 8, null(), 0, &mut w, &mut h, to, said),
                    code => code,
                }
            }
            6 => match fcs_set_lut(editor, pa, na, pc, nc, said) {
                FCS_OK => fcs_render(editor, pb, nb, view, seen, 8, null(), 0, &mut w, &mut h, to, said),
                code => code,
            },
            7 => {
                let floats: Vec<f32> = c.as_chunks().0.iter().map(|v| f32::from_le_bytes(*v)).collect();
                let width = b.len();
                let height = floats.len() / width.max(1);
                fcs_set_alpha(editor, pa, na, width, height, floats.as_ptr(), said)
            }
            8 => {
                let (files, lens) = ([pc, pc], [nc, nc / 2]);
                let kind = [&b"profile"[..], b"lens", b"lut"][b.len() % 3];
                let (kind, len) = (kind.as_ptr(), kind.len());
                fcs_find(editor, pa, na, kind, len, files.as_ptr(), lens.as_ptr(), 2, pb, nb, to, said)
            }
            9 => fcs_check(editor, rest.as_ptr(), rest.len(), to, said),
            10 => fcs_recorded(editor, rest.as_ptr(), rest.len(), to, said),
            11 => {
                let place = |i: usize| c.as_chunks().0.get(i).map_or(0.3, |v| f32::from_le_bytes(*v));
                let (mut x, mut y) = (place(0), place(1));
                fcs_to_upright(editor, pa, na, &mut x, &mut y, said);
                let _ = std::mem::replace(&mut message, Buffer::new());
                fcs_grey_card(editor, pa, na, place(0), place(1), place(2), place(3), to, &raw mut message.0)
            }
            12 => fcs_scopes(
                editor, pa, na, pb, nb, null(), 0, &mut w, &mut h, to, &raw mut more.0, &raw mut last.0, said,
            ),
            13 => fcs_proof(
                editor, pa, na, view, seen, pc, nc, pb, nb, null(), 0, &mut w, &mut h, to, &raw mut more.0, said,
            ),
            14 => fcs_export(editor, pa, na, view, seen, pb, nb, null(), to, said),
            15 => fcs_export_device(editor, pa, na, view, seen, pc, nc, pb, nb, null(), to, said),
            16 => fcs_dng(editor, rest.as_ptr(), rest.len(), to, said),
            17 => fcs_size(editor, pa, na, b.len(), &mut w, &mut h, said),
            _ => fcs_render(editor, pa, na, pb, nb, 8 << (c.len() % 4), null(), 0, &mut w, &mut h, to, said),
        }
    };
    // SAFETY: it was opened, and no call has it any more.
    unsafe { fcs_close(editor) };
    assert_ne!(code, FCS_PANIC);
    assert_eq!(code == FCS_OK, message.bytes().is_empty(), "{code}");
    assert!(std::str::from_utf8(message.bytes()).is_ok());
    // On an error nothing else is set.
    assert!(code == FCS_OK || (out.bytes().is_empty() && more.bytes().is_empty() && last.bytes().is_empty()));
});
