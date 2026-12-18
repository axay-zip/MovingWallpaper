//! Embeds the manifest in this crate's own tests and examples.
//!
//! Cargo does not pass link arguments on to other crates, so every program that
//! uses `DesktopLayer` must embed `app.manifest` in its own build script.
fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo");
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{dir}/app.manifest");
}
