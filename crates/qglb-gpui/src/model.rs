//! Loading, spawning and framing the selected glTF file.

use std::path::PathBuf;

use bevy::{
    asset::{AssetPath, LoadState},
    gltf::Gltf,
    mesh::{
        VertexAttributeValues,
        skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
    },
    prelude::*,
};

use crate::{animation::ModelAnim, camera::OrbitCamera, guests::Follower, library::is_helper};

/// A collider, particle emitter or the like, which isn't part of the picture.
#[derive(Component)]
pub struct Helper;

/// Room left around the model, as a part of its size.
pub const MARGIN: f32 = 1.3;

/// How many vertices of a mesh are looked at to find its size.
const MAX_POINTS: usize = 20_000;

#[derive(Resource, Default)]
pub struct Viewer {
    /// File requested by the UI, handled next frame.
    pub pending_load: Option<PathBuf>,
    pub current_file: Option<PathBuf>,
    pub gltf: Option<Handle<Gltf>>,
    /// Which glTF scene to show; `None` means the file's default scene.
    pub scene_index: Option<usize>,
    pub root: Option<Entity>,
    pub needs_spawn: bool,
    /// Frames since the model took its pose, while the camera waits to be pointed at it.
    pub framing: Option<u32>,
    pub bounds: Option<(Vec3, Vec3)>,
    pub error: Option<String>,
    /// Respawn without re-framing the camera (used to reset an animated pose).
    pub keep_camera: bool,
    /// Width divided by height of the model's part of the viewport.
    pub aspect: f32,
    /// The whole viewport, in pixels.
    pub size: UVec2,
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

pub fn children(world: &World, entity: Entity) -> Vec<Entity> {
    world
        .get::<Children>(entity)
        .map(|c| c.iter().collect())
        .unwrap_or_default()
}

/// `parent`'s descendants, parents first.
pub fn descendants(world: &World, parent: Entity) -> Vec<Entity> {
    let mut out = children(world, parent);
    let mut i = 0;
    while let Some(&entity) = out.get(i) {
        out.extend(children(world, entity));
        i += 1;
    }
    out
}

pub fn process_load_request(world: &mut World) {
    let Some(path) = world.resource_mut::<Viewer>().pending_load.take() else {
        return;
    };
    let gltf = world
        .resource::<AssetServer>()
        .load::<Gltf>(AssetPath::from(path.clone()));
    let mut viewer = world.resource_mut::<Viewer>();
    let root = viewer.root.take();
    *viewer = Viewer {
        current_file: Some(path),
        gltf: Some(gltf),
        needs_spawn: true,
        aspect: viewer.aspect,
        size: viewer.size,
        ..default()
    };
    if let Some(root) = root {
        world.despawn(root);
    }
    let mut anim = world.resource_mut::<ModelAnim>();
    anim.playing = None;
    anim.error = None;
}

pub fn spawn_when_loaded(world: &mut World) {
    let viewer = world.resource::<Viewer>();
    if !viewer.needs_spawn {
        return;
    }
    let Some(handle) = viewer.gltf.clone() else {
        return;
    };
    let scene = match world.resource::<AssetServer>().load_state(&handle) {
        LoadState::Loaded => {
            let Some(gltf) = world.resource::<Assets<Gltf>>().get(&handle) else {
                return;
            };
            let index = viewer.scene_index.unwrap_or_else(|| default_scene(gltf));
            gltf.scenes
                .get(index)
                .map(|scene| (index, scene.clone()))
                .ok_or_else(|| "The file has nothing to show".to_string())
        }
        LoadState::Failed(error) => Err(error.to_string()),
        _ => return,
    };
    let mut viewer = world.resource_mut::<Viewer>();
    viewer.needs_spawn = false;
    let keep_camera = std::mem::take(&mut viewer.keep_camera);
    let (index, scene) = match scene {
        Ok(scene) => scene,
        Err(error) => {
            viewer.error = Some(error);
            return;
        }
    };
    let old = viewer.root.take();
    if let Some(old) = old {
        world.despawn(old);
    }
    // Out of sight until the camera points at it.
    let visibility = if keep_camera {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    let root = world.spawn((WorldAssetRoot(scene), visibility)).id();
    let mut viewer = world.resource_mut::<Viewer>();
    viewer.scene_index = Some(index);
    viewer.root = Some(root);
    viewer.framing = (!keep_camera).then_some(0);
}

pub fn default_scene(gltf: &Gltf) -> usize {
    gltf.default_scene
        .as_ref()
        .and_then(|default| gltf.scenes.iter().position(|scene| scene == default))
        .unwrap_or(0)
}

/// Hides what isn't part of the picture, and stops cameras in the file from drawing.
pub fn tidy(world: &mut World, root: Entity) {
    for entity in descendants(world, root) {
        if let Some(mut camera) = world.get_mut::<Camera>(entity) {
            camera.is_active = false;
        }
        if world
            .get::<Name>(entity)
            .is_some_and(|name| is_helper(name))
        {
            world
                .entity_mut(entity)
                .insert((Helper, Visibility::Hidden));
        }
    }
}

/// The box round everything that shows, in its current pose. `None` if nothing does.
pub fn bounds(world: &World, root: Entity) -> Option<(Vec3, Vec3)> {
    let meshes = world.resource::<Assets<Mesh>>();
    let binds = world.resource::<Assets<SkinnedMeshInverseBindposes>>();
    let mut min = Vec3::MAX;
    let mut max = Vec3::MIN;
    let mut open = children(world, root);
    while let Some(entity) = open.pop() {
        if world.get::<Helper>(entity).is_some() {
            continue;
        }
        open.extend(children(world, entity));
        let (Some(mesh), Some(place)) = (
            world
                .get::<Mesh3d>(entity)
                .and_then(|mesh| meshes.get(&mesh.0)),
            world.get::<GlobalTransform>(entity),
        ) else {
            continue;
        };
        let Some(VertexAttributeValues::Float32x3(points)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            continue;
        };
        let place = place.to_matrix();
        // Where each joint takes the vertices that hang on it.
        let joints: Option<Vec<Mat4>> = world.get::<SkinnedMesh>(entity).and_then(|skin| {
            let binds = binds.get(&skin.inverse_bindposes)?;
            skin.joints
                .iter()
                .zip(binds.iter())
                .map(|(&joint, bind)| {
                    Some(world.get::<GlobalTransform>(joint)?.to_matrix() * *bind)
                })
                .collect()
        });
        let skin = match (
            joints,
            mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX),
            mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT),
        ) {
            (
                Some(joints),
                Some(VertexAttributeValues::Uint16x4(indices)),
                Some(VertexAttributeValues::Float32x4(weights)),
            ) => Some((joints, indices, weights)),
            _ => None,
        };
        let step = points.len() / MAX_POINTS + 1;
        for i in (0..points.len()).step_by(step) {
            let mut moved = place;
            if let Some((joints, indices, weights)) = &skin
                && let (Some(indices), Some(weights)) = (indices.get(i), weights.get(i))
            {
                moved = indices
                    .iter()
                    .zip(weights)
                    .filter_map(|(&joint, &weight)| Some(*joints.get(joint as usize)? * weight))
                    .fold(Mat4::ZERO, |sum, part| sum + part);
            }
            let p = moved.transform_point3(Vec3::from_array(points[i]));
            min = min.min(p);
            max = max.max(p);
        }
    }
    (min.x <= max.x && min.is_finite() && max.is_finite()).then_some((min, max))
}

/// Once the model stands in its first pose, points the camera at it and shows it.
pub fn frame_model(world: &mut World) {
    let viewer = world.resource::<Viewer>();
    let (Some(root), Some(wait)) = (viewer.root, viewer.framing) else {
        return;
    };
    let aspect = viewer.aspect;
    let anim = world.resource::<ModelAnim>();
    if anim.ready != Some(root) {
        // A scene without any nodes never gets ready.
        let mut viewer = world.resource_mut::<Viewer>();
        viewer.framing = (wait < 120).then_some(wait + 1);
        return;
    }
    if anim.request.is_some() {
        world.resource_mut::<Viewer>().framing = Some(0);
        return;
    }
    // A pose set this frame reaches the bounds two frames on.
    if wait < 3 {
        world.resource_mut::<Viewer>().framing = Some(wait + 1);
        return;
    }
    let found = bounds(world, root);
    let mut viewer = world.resource_mut::<Viewer>();
    viewer.framing = None;
    viewer.bounds = found;
    if let Some(mut visibility) = world.get_mut::<Visibility>(root) {
        *visibility = Visibility::Inherited;
    }
    if let Some(found) = found
        && let Ok(mut orbit) = world
            .query_filtered::<&mut OrbitCamera, Without<Follower>>()
            .single_mut(world)
    {
        (orbit.yaw, orbit.pitch) = (0.5, -0.16);
        orbit.fit(found, aspect, MARGIN);
        orbit.fitted = Some(found);
    }
}

/// Keeps a model that was framed, and not moved since, framed in a new viewport shape.
pub fn refit(world: &mut World) {
    let aspect = world.resource::<Viewer>().aspect;
    if let Ok(mut orbit) = world
        .query_filtered::<&mut OrbitCamera, Without<Follower>>()
        .single_mut(world)
        && let Some(fitted) = orbit.fitted
    {
        orbit.fit(fitted, aspect, MARGIN);
    }
}
