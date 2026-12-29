//! Has programs look for the shared library by its name, not in the folder it was built in.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let system = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let name = match system.as_str() {
        "macos" => "-Wl,-install_name,@rpath/libfcs_raw_capi.dylib",
        "linux" => "-Wl,-soname,libfcs_raw_capi.so",
        _ => return,
    };
    println!("cargo::rustc-cdylib-link-arg={name}");
}
