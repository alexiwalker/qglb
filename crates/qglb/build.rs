//! Puts the application manifest into `qglb.exe`; does nothing for other systems.
//!
//! gpui-kit leaves this to the app. Without it Windows loads the old version of
//! `comctl32.dll`, which has no `TaskDialogIndirect`, and refuses to start the program.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=windows/qglb.rc");
    println!("cargo:rerun-if-changed=windows/qglb.manifest.xml");
    embed_resource::compile(
        "windows/qglb.rc",
        embed_resource::ParamsIncludeDirs(["windows"]),
    )
    .manifest_required()
    .unwrap();
    link_small();
}

/// The profile `small` in Cargo.toml, told by its `opt-level`, can't set these itself. They
/// are for LLD, Rust's own linker on this system. Windows' linker merges equal functions
/// anyway.
fn link_small() {
    println!("cargo:rerun-if-changed=small.ld");
    let var = |name| std::env::var(name).unwrap_or_default();
    if var("TARGET") == "x86_64-unknown-linux-gnu" && var("OPT_LEVEL") == "z" {
        // Equal functions become one, and the table of addresses to adjust is packed.
        println!("cargo:rustc-link-arg-bins=-Wl,--icf=all,-z,pack-relative-relocs");
        // Only right with `panic = "abort"`, which Cargo doesn't let us check here.
        let script = format!("{}/small.ld", var("CARGO_MANIFEST_DIR"));
        println!("cargo:rustc-link-arg-bins=-Wl,--no-eh-frame-hdr,-T,{script}");
    }
}
