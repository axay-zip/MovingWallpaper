//! Embeds the app manifest (Windows 10 support and per-monitor scaling), which
//! the desktop windows need. The file lives with the platform crate.
fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo");
    let manifest = format!("{dir}/../platform-windows/app.manifest");
    println!("cargo:rerun-if-changed={manifest}");
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{manifest}");
}
