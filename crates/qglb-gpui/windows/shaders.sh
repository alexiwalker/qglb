#!/bin/sh
# Compiles gpui's Windows shaders into windows/shaders, with vkd3d-compiler (package vkd3d).
# Only needed after an update of gpui-fast-d3d11.
set -e
cd "$(dirname "$0")"
crate=$(ls -d "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/gpui-fast-d3d11-0.1.22 | head -n 1)
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
# gpui's build script completes the source with a function of its own.
cat > "$work/source.rs" <<END
#[path = "$crate/src/fast/rounded_clip_shader_build.rs"]
mod build;
fn main() {
    let source = std::fs::read_to_string("$crate/src/shaders.hlsl").unwrap();
    print!("{}", build::source(&source, ""));
}
END
rustc --edition 2024 -Adead_code "$work/source.rs" -o "$work/source"
"$work/source" > "$work/all.hlsl"
for part in quad opaque_quad shadow path_tile underline monochrome_sprite subpixel_sprite polychrome_sprite; do
  vkd3d-compiler -x hlsl -b dxbc-tpf -p vs_4_1 -e "${part}_vertex" -o "shaders/${part}_vs.cso" "$work/all.hlsl"
  vkd3d-compiler -x hlsl -b dxbc-tpf -p ps_4_1 -e "${part}_fragment" -o "shaders/${part}_ps.cso" "$work/all.hlsl"
done
