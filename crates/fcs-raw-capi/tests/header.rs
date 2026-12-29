//! The header that is in the repository is the one the source makes.

#[test]
fn the_header_is_the_sources() {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = cbindgen::Config::from_file(here.join("cbindgen.toml")).unwrap();
    let mut made = Vec::new();
    let lib = cbindgen::Builder::new().with_config(config);
    let lib = lib.with_src(here.join("src/lib.rs")).generate().unwrap();
    lib.write(&mut made);
    let made = String::from_utf8(made).unwrap().replace('\r', "");
    let path = here.join("include/fcs_raw.h");
    if std::env::var_os("FCS_RAW_PIN").is_some() {
        std::fs::write(&path, &made).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap().replace('\r', "");
    assert!(
        kept == made,
        "run with FCS_RAW_PIN=1 to write include/fcs_raw.h anew"
    );
}
