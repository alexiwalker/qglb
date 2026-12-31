mod common;

use std::path::{Path, PathBuf};

use fbx2glb::{Error, Format, Model, Pick, Source, convert, convert_file, merge};

fn file(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/files")
        .join(name)
}

/// Converts a sample, and checks that every corner is where the FBX file has it.
fn exact(name: &str) -> Model {
    let bytes = std::fs::read(file(name)).unwrap();
    let model = convert(&bytes, None).unwrap();
    let report = common::compare(&bytes, &model).unwrap();
    assert!(report.uneven.is_empty(), "{report:?}");
    assert!(report.corners > 0 && report.worst < 1e-3, "{report:?}");
    model
}

#[test]
fn bones_that_change_their_size() {
    let model = exact("animated_bone_scale.fbx");
    assert_eq!(model.summary().animations, 1);
}

#[test]
fn shapes_with_weights_of_their_own() {
    let model = exact("weighted_shape.fbx");
    let json = model.json().to_string();
    assert!(json.contains("targetNames") && json.contains(r#""path":"weights""#));
}

#[test]
fn geometry_away_from_its_node() {
    exact("offset_geometry.fbx");
}

#[test]
fn a_mesh_moved_after_it_was_skinned() {
    exact("moved_skin.fbx");
}

#[test]
fn points_that_hang_on_no_bone() {
    let model = exact("half_skinned.fbx");
    // All joints of a skin have to be under one node.
    assert_eq!(
        model.json()["scenes"][0]["nodes"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn curves_that_go_on_after_their_last_key() {
    let bytes = std::fs::read(file("endless_curve.fbx")).unwrap();
    let report = common::compare(&bytes, &convert(&bytes, None).unwrap()).unwrap();
    // It jumps back in no time, which takes a frame in glTF.
    assert!(report.worst < 1e-2, "{report:?}");
}

#[test]
fn textures_inside_the_file() {
    let model = exact("embedded_textures.fbx");
    let material = &model.json()["materials"][0];
    let surface = &material["pbrMetallicRoughness"];
    assert!(surface["baseColorTexture"].is_object());
    // Two pictures in the FBX file, but one in glTF.
    assert!(surface["metallicRoughnessTexture"].is_object());
    assert!(material["emissiveTexture"].is_object());
    assert_eq!(
        model
            .warnings
            .iter()
            .filter(|w| w.contains("missing"))
            .count(),
        0
    );
}

#[test]
fn missing_textures_are_told() {
    let bytes = std::fs::read(file("textures_beside.fbx")).unwrap();
    let model = convert(&bytes, None).unwrap();
    assert_eq!(model.summary().images, 0);
    assert!(
        model
            .warnings
            .iter()
            .any(|warning| warning.contains("is missing"))
    );
}

#[test]
fn both_formats_hold_the_same() {
    let model = convert_file(&file("weighted_shape.fbx")).unwrap();
    let folder = std::env::temp_dir().join(format!("fbx2glb-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (glb, text) = (folder.join("a.glb"), folder.join("a.gltf"));
    model.save(&glb).unwrap();
    model.save(&text).unwrap();
    let (a, b) = (gltf::import(&glb).unwrap(), gltf::import(&text).unwrap());
    let refused = model.save(&folder.join("a.obj"));
    let left = std::fs::read_dir(&folder).unwrap().count();
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(a.0.accessors().count(), b.0.accessors().count());
    // The binary format may have a few zeros more at its end.
    assert!(a.1[0].starts_with(&b.1[0]));
    assert!(matches!(refused, Err(Error::Format(_))));
    assert_eq!(left, 2);
}

#[test]
fn formats_go_by_the_name() {
    assert_eq!(Format::of("x/Idle.GLB".as_ref()), Some(Format::Glb));
    assert_eq!(Format::of("Idle.gltf".as_ref()), Some(Format::Gltf));
    assert_eq!(Format::of("Idle".as_ref()), None);
}

#[test]
fn other_files_are_refused() {
    assert!(matches!(convert(b"not a model", None), Err(Error::Fbx(_))));
    let missing = convert_file("no such file.fbx".as_ref());
    assert!(matches!(missing, Err(Error::Read(..))));
}

#[test]
fn animations_from_another_file() {
    // Stretching bones, shapes, and a skeleton that isn't at the top.
    for name in [
        "animated_bone_scale.fbx",
        "weighted_shape.fbx",
        "moved_skin.fbx",
    ] {
        let model = common::remade(&file(name)).unwrap();
        let bytes = std::fs::read(file(name)).unwrap();
        let report = common::compare(&bytes, &model).unwrap();
        assert!(model.summary().animations > 0, "{name}");
        assert!(report.worst < 1e-3, "{name} {report:?}");
    }
}

#[test]
fn only_the_picked_animations() {
    let source = Source::open(&file("animated_bone_scale.fbx")).unwrap();
    assert!(source.has_model());
    assert_eq!(source.clips()[0].title, "deform");
    assert!(source.clips()[0].moves);
    assert_eq!(merge(&source, &[]).unwrap().summary().animations, 0);

    let other = Source::open(&file("animated_bone_scale.fbx")).unwrap();
    let pick = |source| Pick {
        source,
        clip: 0,
        name: "Bend".into(),
    };
    let both = merge(&source, &[pick(&source), pick(&other)]).unwrap();
    let names: Vec<&str> = both.json()["animations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|clip| clip["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Bend", "Bend 2"]);
}

#[test]
fn animations_for_other_skeletons() {
    let model = Source::open(&file("half_skinned.fbx")).unwrap();
    let other = Source::open(&file("animated_bone_scale.fbx")).unwrap();
    let fit = other.fit(0, &model);
    assert_eq!((fit.matched, fit.total), (0, 4));
    let pick = Pick {
        source: &other,
        clip: 0,
        name: "Bend".into(),
    };
    let result = merge(&model, &[pick]).unwrap();
    assert_eq!(result.summary().animations, 0);
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.contains("Bend is left out"))
    );
}

#[test]
fn textures_handed_over() {
    let bytes = std::fs::read(file("textures_beside.fbx")).unwrap();
    let mut source = Source::read("textures_beside", &bytes).unwrap();
    let missing = merge(&source, &[]).unwrap().missing;
    assert!(
        missing.contains(&"checkerboard_diffuse.png".to_string()),
        "{missing:?}"
    );
    let mut png = std::io::Cursor::new(Vec::new());
    let image = image::RgbImage::new(4, 4);
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    source.add_file("Checkerboard_Diffuse.png", png.into_inner());
    let model = merge(&source, &[]).unwrap();
    assert_eq!(model.summary().images, 1);
    assert_eq!(model.missing.len(), missing.len() - 1);
}

#[test]
fn animations_without_the_body() {
    for name in [
        "animated_bone_scale.fbx",
        "half_skinned.fbx",
        "moved_skin.fbx",
    ] {
        let source = Source::open(&file(name)).unwrap();
        let picks: Vec<Pick> = (0..source.clips().len())
            .map(|clip| Pick {
                source: &source,
                clip,
                name: source.clips()[clip].title.clone(),
            })
            .collect();
        let whole = merge(&source, &picks).unwrap();
        let bare = fbx2glb::animations(&source, &picks).unwrap();
        let (a, b) = (whole.summary(), bare.summary());
        assert_eq!((b.meshes, b.joints, b.images), (0, 0, 0), "{name}");
        assert_eq!((a.nodes, a.animations), (b.nodes, b.animations), "{name}");
        assert_eq!(whole.json()["scenes"], bare.json()["scenes"], "{name}");
        let glb = bare.to_bytes(Format::Glb).unwrap();
        gltf::Gltf::from_slice(&glb).unwrap();
    }
}
