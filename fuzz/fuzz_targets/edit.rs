#![no_main]
//! Edit recipes and the pictures they make: JSON, a NUL, and a raw file. The recipe that reads must
//! be written and read as itself, the render must not panic, and a DNG saved must open again, which
//! saving checks.

use fcs_raw::edit::{Control, DevelopParams, Editor, View};
use libfuzzer_sys::fuzz_target;

fuzz_target!(init: {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).use_current_thread();
    pool.build_global().expect("the first pool");
}, |data: &[u8]| {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    let Ok(json) = std::str::from_utf8(&data[..end]) else { return };
    let params = match DevelopParams::from_json(json) {
        Ok(params) => params,
        Err(_) => match DevelopParams::default().with_preset(json) {
            Ok(params) => params,
            Err(_) => return,
        },
    };
    let again = DevelopParams::from_json(&params.to_json()).expect("a recipe reads back");
    assert_eq!(again, params);
    let file = data.get(end + 1..).unwrap_or_default();
    // Small, as some filters reach far: this is for what they do at the edges.
    let Ok(raw) = fcs_raw::decode_within(file, 1 << 14) else { return };
    let saved = fcs_raw::export::Dng::new().encode(&raw);
    assert!(!matches!(saved, Err(fcs_raw::Error::Damaged(_))) || raw.partial, "{:?}", saved.err());
    let editor = Editor::new(raw);
    let _ = editor.render_rgb8(&params, &View::full(), &Control::default());
    let _ = editor.render(&params, &View::fit(16), &Control::default());
});
