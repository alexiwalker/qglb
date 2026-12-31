# fbx2glb

Converts FBX files to glTF, without the FBX SDK, a browser or an upload.

```sh
cargo install --path crates/fbx2glb

fbx2glb Idle.fbx                 # makes Idle.glb next to it
fbx2glb Idle.fbx out/idle.gltf   # the name decides: .glb is binary, .gltf is text
fbx2glb *.fbx                    # a .glb for each
```

Files that exist are only replaced with `--force`. A `.gltf` holds all of its data, so there
is no `.bin` file or texture folder to lose.

## One model, many animations

An FBX file can hold any number of animations, and doesn't need a model. This adds the
animations of other files to a model, and only the ones you pick:

```sh
fbx2glb --list pack.fbx                             # what is in there

fbx2glb hero.fbx --add Run.fbx -o hero.glb          # everything that moves in Run.fbx
fbx2glb hero.fbx --add pack.fbx:wave,3=Jump         # by name or number, with a new name
fbx2glb hero.fbx --clips none --add Run.fbx         # without the model's own
```

Bones are matched by name, whatever is before it (`mixamorig:Hips` is `mixamorig1_Hips`). On
the skeleton an animation was made for, the result is exact. On a body of other proportions,
the bones turn alike and the steps are scaled, so hands and feet may be a few centimetres off.

## As a library

```rust
let model = fbx2glb::convert_file("Idle.fbx".as_ref())?;
model.save("Idle.glb".as_ref())?;                      // or .gltf
let bytes = model.to_bytes(fbx2glb::Format::Glb)?;     // or keep it in memory
for warning in &model.warnings { eprintln!("{warning}"); }

use fbx2glb::{Pick, Source};
let (hero, run) = (Source::open("hero.fbx".as_ref())?, Source::open("Run.fbx".as_ref())?);
for clip in run.clips() { println!("{} {} s", clip.title, clip.seconds); }
let pick = Pick { source: &run, clip: 0, name: "Run".into() };
fbx2glb::merge(&hero, &[pick])?.save("hero.glb".as_ref())?;
```

## What it carries over

- Meshes, with all texture coordinates, vertex colours and several materials
- Skeletons and skins, with the names from the FBX file as they are (`mixamorig:Hips`)
- All animations, except those in which nothing happens, such as Mixamo's `Take 001`
- Blend shapes and their animations
- Colours, and textures from inside the file or next to it: base colour, normals, glow,
  roughness, metalness, specular colour and transparency

The result is in metres, with Y up.

## What can't be exact

The program says so whenever one of these comes up, except for the first.

- Most FBX files describe shininess in a way that is older than glTF's, so it is an estimate.
- glTF viewers support 4 bones per point. The strongest 4 are kept.
- Dual quaternion skinning becomes the ordinary kind.
- Blend shapes with steps in between go straight to their last one.
- Cameras, lights, hidden meshes, height maps, and moved or scaled textures are left out.

## In a browser

`crates/fbx2glb-web` wraps this library in a wasm module.

## Checking it

`cargo test -p fbx2glb` converts the files in `tests/files`, and compares where every corner of every
triangle is with the FBX file, at several moments of each animation. The same for any files:

```sh
cargo run --release -p fbx2glb --example compare -- *.fbx
```

FBX files are read by [ufbx](https://github.com/ufbx/ufbx), which is compiled from C, so
building this needs a C compiler.
