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
}
