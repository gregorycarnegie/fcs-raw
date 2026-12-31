#![no_main]
//! Edit recipes and the pictures they make: JSON, a NUL, and a raw file. The recipe that reads must
//! be written and read as itself, the render must not panic, and a DNG saved must open again, which
//! saving checks. A mask from elsewhere is called `a`, and a lookup table `t`.

use fcs_raw::edit::stage::Output;
use fcs_raw::edit::{Alpha, Control, DevelopParams, Editor, Lut, View};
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
    // Compressed or not, as the input's length is as good as chance.
    let dng = fcs_raw::export::Dng::new().compressed(data.len() % 2 == 0);
    let saved = dng.encode(&raw);
    assert!(!matches!(saved, Err(fcs_raw::Error::Damaged(_))) || raw.partial, "{:?}", saved.err());
    let mut editor = Editor::new(raw);
    let alpha = Alpha::new(3, 2, vec![0.0, 0.5, 1.0, 1.0, 0.25, 0.0]).expect("a mask");
    editor.set_alpha("a", Some(alpha));
    let turned = "LUT_3D_SIZE 2\n0 0 0\n0 1 0\n0 0 1\n0 1 1\n1 0 0\n1 1 0\n1 0 1\n1 1 1\n";
    editor.set_lut(Some(Lut::from_cube("t", turned).expect("a table")));
    let _ = editor.render_rgb8(&params, &View::full(), &Control::default());
    let _ = editor.render_scopes(&params, &View::fit(64), &Control::default());
    if let Ok(Some(stage)) = editor.stage(&params, &View::fit(16), &Control::default()) {
        let (w, h) = stage.size();
        assert_eq!(stage.light().len(), w * h);
        let places = stage.places().len();
        assert!(places == 1 || places == w * h * 5, "{places} numbers for {w} x {h}");
    }
    if let Ok(Ok(stage)) = editor.stage_as(&params, &View::fit(16), &Control::default(), Output::Light) {
        let light = stage.light();
        stage.rgb8(light.clone()).expect("as many pixels as it has");
        stage.rgb16(light).expect("as many pixels as it has");
    }
    let _ = editor.render(&params, &View::fit(16), &Control::default());
});
