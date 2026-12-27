//! Loading, spawning and framing the selected glTF file.

use std::path::PathBuf;

use bevy::{
    asset::{AssetPath, LoadState},
    camera::primitives::Aabb,
    gltf::Gltf,
    prelude::*,
    window::PrimaryWindow,
};

use crate::camera::OrbitCamera;

/// Marks the entity that holds the currently displayed scene.
#[derive(Component)]
pub struct ModelRoot;

#[derive(Resource, Default)]
pub struct Viewer {
    /// File requested by the browser / CLI / drag-and-drop, handled next frame.
    pub pending_load: Option<PathBuf>,
    pub current_file: Option<PathBuf>,
    pub gltf: Option<Handle<Gltf>>,
    /// Which glTF scene to show; `None` means the file's default scene.
    pub scene_index: Option<usize>,
    pub root: Option<Entity>,
    pub needs_spawn: bool,
    /// Frames spent waiting for meshes to get bounds before framing the camera.
    pub framing_wait: Option<u32>,
    pub error: Option<String>,
    /// Respawn without re-framing the camera (used to reset an animated pose).
    pub keep_camera: bool,
}

impl Viewer {
    /// Respawn the current scene, restoring its rest pose, without moving the camera.
    pub fn respawn(&mut self) {
        self.needs_spawn = true;
        self.keep_camera = true;
    }

    pub fn select_scene(&mut self, index: usize) {
        self.scene_index = Some(index);
        self.needs_spawn = true;
    }
}

pub fn process_load_request(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut viewer: ResMut<Viewer>,
    mut window: Single<&mut Window, With<PrimaryWindow>>,
) {
    let Some(path) = viewer.pending_load.take() else {
        return;
    };
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    if let Some(root) = viewer.root.take() {
        commands.entity(root).despawn();
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    window.title = format!("qglb — {name}");

    viewer.gltf = Some(asset_server.load::<Gltf>(AssetPath::from(path.clone())));
    viewer.current_file = Some(path);
    viewer.scene_index = None;
    viewer.needs_spawn = true;
    viewer.framing_wait = None;
    viewer.error = None;
}

pub fn spawn_scene_when_loaded(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    gltfs: Res<Assets<Gltf>>,
    mut viewer: ResMut<Viewer>,
) {
    if !viewer.needs_spawn {
        return;
    }
    let Some(handle) = viewer.gltf.clone() else {
        return;
    };
    match asset_server.load_state(&handle) {
        LoadState::Failed(err) => {
            viewer.error = Some(err.to_string());
            viewer.needs_spawn = false;
        }
        LoadState::Loaded => {
            let Some(gltf) = gltfs.get(&handle) else {
                return;
            };
            let index = viewer.scene_index.unwrap_or_else(|| {
                gltf.default_scene
                    .as_ref()
                    .and_then(|d| gltf.scenes.iter().position(|s| s == d))
                    .unwrap_or(0)
            });
            viewer.needs_spawn = false;
            let Some(scene) = gltf.scenes.get(index) else {
                viewer.error = Some("File contains no scenes".into());
                return;
            };
            if let Some(old) = viewer.root.take() {
                commands.entity(old).despawn();
            }
            let root = commands
                .spawn((Name::new("Scene"), ModelRoot, WorldAssetRoot(scene.clone())))
                .id();
            viewer.scene_index = Some(index);
            viewer.root = Some(root);
            viewer.framing_wait = (!viewer.keep_camera).then_some(0);
            viewer.keep_camera = false;
        }
        _ => {}
    }
}

/// Once the scene has spawned and bounds are computed, point the camera at it.
/// Also deactivates any cameras embedded in the glTF so they don't render over ours.
pub fn frame_model(
    mut viewer: ResMut<Viewer>,
    children: Query<&Children>,
    meshes: Query<(Option<&Aabb>, &GlobalTransform), With<Mesh3d>>,
    mut cameras: Query<&mut Camera, Without<OrbitCamera>>,
    mut orbit: Single<&mut OrbitCamera>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    if keys.just_pressed(KeyCode::KeyF) && viewer.root.is_some() {
        viewer.framing_wait = Some(0);
    }
    let (Some(root), Some(wait)) = (viewer.root, viewer.framing_wait) else {
        return;
    };

    let mut total = 0;
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    let mut with_bounds = 0;
    for entity in children.iter_descendants(root) {
        if let Ok(mut camera) = cameras.get_mut(entity) {
            camera.is_active = false;
        }
        let Ok((aabb, transform)) = meshes.get(entity) else {
            continue;
        };
        total += 1;
        let Some(aabb) = aabb else { continue };
        with_bounds += 1;
        let (c, h) = (Vec3::from(aabb.center), Vec3::from(aabb.half_extents));
        for corner in 0..8 {
            let sign = Vec3::new(
                if corner & 1 == 0 { -1.0 } else { 1.0 },
                if corner & 2 == 0 { -1.0 } else { 1.0 },
                if corner & 4 == 0 { -1.0 } else { 1.0 },
            );
            let p = transform.transform_point(c + h * sign);
            min = min.min(p);
            max = max.max(p);
        }
    }

    // Wait until every mesh has bounds (or give up after a while, e.g. for empty scenes).
    let ready = total > 0 && with_bounds == total;
    if !ready && wait < 60 {
        viewer.framing_wait = Some(wait + 1);
        return;
    }
    viewer.framing_wait = None;
    if with_bounds > 0 {
        let center = (min + max) * 0.5;
        let radius = ((max - min) * 0.5).length();
        orbit.frame(center, radius);
    }
}
