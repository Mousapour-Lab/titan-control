fn main() {
    slint_build::compile("ui/main.slint").expect("failed to compile Slint UI");
    embed_administrator_manifest();
}

/// Embed `app.manifest` (requireAdministrator) into the MSVC executable.
///
/// The MSVC linker is told to use our manifest and to drop its default
/// `asInvoker` entry, so there is exactly one execution level. Other targets
/// are left alone.
fn embed_administrator_manifest() {
    println!("cargo:rerun-if-changed=app.manifest");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let manifest = std::path::Path::new(&manifest_dir).join("app.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
}
