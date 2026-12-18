//! Declares the window's one command, so that only the capability file can
//! allow it.
fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&["bridge"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("the Tauri configuration is valid");
}
