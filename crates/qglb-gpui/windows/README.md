# qglb on Windows

gpui draws with Direct3D 11 on Windows, so Bevy opens a GPU device of its own there. Each
picture is read back and handed to gpui as pixels (`src/copy.rs`, `src/viewport.rs`).
Set `QGLB_COPY=1` to use the same path on Linux.

- **Build on Linux:** `crates/qglb-gpui/windows/build.sh`
- **Build on Windows:** install [Rust](https://rustup.rs) and the "Desktop development with
  C++" part of the Visual Studio Build Tools, then `cargo build --release -p qglb-gpui`.
- **Messages and crashes:** `%APPDATA%\qglb\log.txt`, started anew each time.
- **Settings:** `%APPDATA%\qglb\settings.json`
- **Another graphics API:** set `WGPU_BACKEND` to `vulkan` or `dx12`.

`shaders/` holds gpui's shaders, compiled beforehand since Microsoft's compiler only runs on
Windows. `.cargo/config.toml` points gpui to them. After an update of gpui, run `shaders.sh`.

`qglb.manifest.xml` is a copy of gpui's application manifest, put into the `.exe` by `build.rs`.
Without it Windows refuses to start the program (`TaskDialogIndirect could not be located`).
