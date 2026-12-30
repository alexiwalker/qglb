//! How the open model is drawn: light, floor, shading, and the lines on top of it.

use std::collections::{HashMap, HashSet};

use bevy::{
    asset::embedded_asset,
    camera::visibility::RenderLayers,
    light::{
        CascadeShadowConfigBuilder, DirectionalLightShadowMap, EnvironmentMapLight,
        NotShadowCaster, NotShadowReceiver,
    },
    mesh::{Indices, VertexAttributeValues, skinning::SkinnedMesh},
    pbr::wireframe::{Wireframe, WireframeConfig, WireframePlugin},
    prelude::*,
    reflect::TypePath,
    render::render_resource::{AsBindGroup, ShaderType},
    shader::ShaderRef,
};

use crate::{
    bridge::{Drawing, Shade},
    camera::OrbitCamera,
    model::{Helper, Viewer, descendants},
};

/// Edges beyond this many aren't outlined.
const MAX_EDGES: usize = 4000;

#[derive(Resource, Default)]
pub struct Look {
    pub drawing: Drawing,
    pub accent: Color,
    pub grid: Color,
    /// Set when the materials of the model have to be looked at again.
    pub stale: bool,
    pub edges: HashMap<AssetId<Mesh>, Vec<[Vec3; 2]>>,
}

#[derive(Clone, Copy, Default, Debug, ShaderType)]
struct FloorUniform {
    ink: Vec4,
    center: Vec3,
    step: f32,
    reach: f32,
    lines: f32,
}

#[derive(Asset, TypePath, AsBindGroup, Clone, Debug, Default)]
pub struct FloorMaterial {
    #[uniform(0)]
    floor: FloorUniform,
}

impl Material for FloorMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://qglb_gpui/grid.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    fn enable_shadows() -> bool {
        false
    }
}

#[derive(Asset, TypePath, AsBindGroup, Clone, Debug, Default)]
pub struct NormalsMaterial {}

impl Material for NormalsMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://qglb_gpui/normals.wesl".into()
    }

    fn specialize(
        _: &bevy::pbr::MaterialPipeline,
        descriptor: &mut bevy::render::render_resource::RenderPipelineDescriptor,
        _: &bevy::mesh::MeshVertexBufferLayoutRef,
        _: bevy::pbr::MaterialPipelineKey<Self>,
    ) -> Result<(), bevy::render::render_resource::SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

/// What a mesh is made of when it isn't shown as clay or by its normals.
#[derive(Component)]
struct Original(Handle<StandardMaterial>);

#[derive(Component)]
struct Floor;

#[derive(Component)]
struct KeyLight;

#[derive(Resource)]
struct Plain {
    clay: Handle<StandardMaterial>,
    normals: Handle<NormalsMaterial>,
}

pub struct LookPlugin;

impl Plugin for LookPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "grid.wesl");
        embedded_asset!(app, "normals.wesl");
        app.add_plugins((
            WireframePlugin::default(),
            MaterialPlugin::<FloorMaterial>::default(),
            MaterialPlugin::<NormalsMaterial>::default(),
        ))
        .insert_resource(DirectionalLightShadowMap { size: 2048 })
        .init_resource::<Look>()
        .add_systems(Startup, set_up)
        .add_systems(
            Update,
            (spin, place_floor, place_light)
                .chain()
                .before(crate::camera::apply_orbit),
        )
        .add_systems(
            PostUpdate,
            (draw_bones, draw_helpers).after(TransformSystems::Propagate),
        );
    }
}

fn set_up(
    mut commands: Commands,
    mut gizmos: ResMut<GizmoConfigStore>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut floors: ResMut<Assets<FloorMaterial>>,
    mut normals: ResMut<Assets<NormalsMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let (config, _) = gizmos.config_mut::<DefaultGizmoConfigGroup>();
    config.depth_bias = -1.0;
    config.line.width = 1.6;

    commands.insert_resource(Plain {
        clay: materials.add(StandardMaterial {
            base_color: Color::srgb(0.74, 0.72, 0.69),
            perceptual_roughness: 0.85,
            double_sided: true,
            cull_mode: None,
            ..default()
        }),
        normals: normals.add(NormalsMaterial {}),
    });
    commands.spawn((
        Floor,
        Mesh3d(meshes.add(Plane3d::new(Vec3::Y, Vec2::ONE))),
        MeshMaterial3d(floors.add(FloorMaterial::default())),
        NotShadowCaster,
        Visibility::Hidden,
    ));
    commands.spawn((
        KeyLight,
        DirectionalLight {
            illuminance: 7_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(1.6, 3.0, 2.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

/// Light that comes from everywhere, a little more from above.
pub fn sky(images: &mut Assets<Image>) -> EnvironmentMapLight {
    EnvironmentMapLight {
        intensity: 900.0,
        ..EnvironmentMapLight::hemispherical_gradient(
            images,
            Color::srgb(0.95, 0.97, 1.0),
            Color::srgb(0.75, 0.75, 0.77),
            Color::srgb(0.45, 0.43, 0.42),
        )
    }
}

/// A light at the viewer's shoulder, so the near side is never dark.
pub fn fill_light(layers: RenderLayers) -> impl Bundle {
    (
        DirectionalLight {
            illuminance: 2_500.0,
            ..default()
        },
        Transform::from_xyz(-1.0, 1.0, 1.4).looking_at(Vec3::ZERO, Vec3::Y),
        layers,
    )
}

fn spin(look: Res<Look>, time: Res<Time<Virtual>>, mut cameras: Query<&mut OrbitCamera>) {
    if look.drawing.spin {
        for mut orbit in &mut cameras {
            orbit.yaw += time.delta_secs() * 0.5;
        }
    }
}

/// 1, 2 or 5 times a power of ten.
fn round_step(size: f32) -> f32 {
    let power = 10f32.powf(size.max(1e-6).log10().floor());
    match size / power {
        n if n < 2.0 => power,
        n if n < 5.0 => power * 2.0,
        _ => power * 5.0,
    }
}

fn place_floor(
    look: Res<Look>,
    viewer: Res<Viewer>,
    mut floors: Query<
        (
            &mut Transform,
            &mut Visibility,
            &MeshMaterial3d<FloorMaterial>,
        ),
        With<Floor>,
    >,
    mut materials: ResMut<Assets<FloorMaterial>>,
) {
    if !look.is_changed() && !viewer.is_changed() {
        return;
    }
    let Ok((mut transform, mut visibility, material)) = floors.single_mut() else {
        return;
    };
    let Some((min, max)) = viewer.bounds.filter(|_| viewer.root.is_some()) else {
        *visibility = Visibility::Hidden;
        return;
    };
    let size = (max - min).max_element().max(1e-4);
    // Characters stand on the origin, even in a clip that starts in mid-air.
    let height = max.y - min.y;
    let ground = if min.y.abs() < height * 0.2 {
        0.0f32.min(min.y)
    } else {
        min.y
    };
    let reach = size * 6.0;
    let center = Vec3::new(
        (min.x + max.x) * 0.5,
        ground - size * 0.001,
        (min.z + max.z) * 0.5,
    );
    let step = round_step(size * 0.3);
    *transform = Transform::from_translation(center).with_scale(Vec3::splat(reach));
    *visibility = Visibility::Inherited;
    if let Some(mut material) = materials.get_mut(&material.0) {
        material.floor = FloorUniform {
            ink: look.grid.to_linear().to_vec4(),
            // Lines run through the origin, not through the middle of the model.
            center: Vec3::new(
                (center.x / (step * 5.0)).round() * step * 5.0,
                center.y,
                (center.z / (step * 5.0)).round() * step * 5.0,
            ),
            step,
            reach,
            lines: if look.drawing.grid { 1.0 } else { 0.0 },
        };
    }
}

/// Fits the shadow map to what the camera sees of the model.
fn place_light(
    mut commands: Commands,
    viewer: Res<Viewer>,
    cameras: Query<Ref<OrbitCamera>>,
    mut lights: Query<(Entity, &mut DirectionalLight), With<KeyLight>>,
) {
    let (Ok(orbit), Some((min, max))) = (cameras.single(), viewer.bounds) else {
        return;
    };
    if !orbit.is_changed() && !viewer.is_changed() {
        return;
    }
    let size = (max - min).length().max(1e-4);
    for (entity, mut light) in &mut lights {
        light.shadow_depth_bias = size * 0.004;
        light.shadow_normal_bias = 1.2;
        let near = (orbit.radius - size * 1.5).max(orbit.radius * 0.01);
        let far = orbit.radius + size * 2.0;
        commands.entity(entity).insert(
            CascadeShadowConfigBuilder {
                num_cascades: 2,
                minimum_distance: near,
                first_cascade_far_bound: near + (far - near) * 0.5,
                maximum_distance: far,
                ..default()
            }
            .build(),
        );
    }
}

/// Gives every mesh of the model the material and lines asked for.
pub fn apply_look(world: &mut World) {
    if !std::mem::take(&mut world.resource_mut::<Look>().stale) {
        return;
    }
    let look = world.resource::<Look>();
    let (drawing, accent) = (look.drawing, look.accent);
    let plain = world.resource::<Plain>();
    let (clay, normals) = (plain.clay.clone(), plain.normals.clone());
    {
        let mut config = world.resource_mut::<WireframeConfig>();
        if config.default_color != accent {
            config.default_color = accent;
        }
    }
    let Some(root) = world.resource::<Viewer>().root else {
        return;
    };
    for entity in descendants(world, root) {
        if world.get::<Mesh3d>(entity).is_none() {
            continue;
        }
        if world.get::<Original>(entity).is_none() {
            let Some(material) = world.get::<MeshMaterial3d<StandardMaterial>>(entity) else {
                continue;
            };
            let original = Original(material.0.clone());
            world.entity_mut(entity).insert(original);
        }
        let Some(original) = world.get::<Original>(entity).map(|o| o.0.clone()) else {
            continue;
        };
        let mut mesh = world.entity_mut(entity);
        match drawing.shade {
            Shade::Normals => {
                mesh.remove::<MeshMaterial3d<StandardMaterial>>()
                    .insert(MeshMaterial3d(normals.clone()));
            }
            shade => {
                let material = if shade == Shade::Clay {
                    clay.clone()
                } else {
                    original
                };
                mesh.remove::<MeshMaterial3d<NormalsMaterial>>()
                    .insert(MeshMaterial3d(material));
            }
        }
        if drawing.wire {
            mesh.insert(Wireframe);
        } else {
            mesh.remove::<Wireframe>();
        }
        mesh.remove::<NotShadowReceiver>();
    }
}

fn draw_bones(
    look: Res<Look>,
    viewer: Res<Viewer>,
    skins: Query<&SkinnedMesh>,
    parents: Query<&ChildOf>,
    places: Query<&GlobalTransform>,
    mut gizmos: Gizmos,
) {
    if !look.drawing.bones || viewer.root.is_none() || viewer.framing.is_some() {
        return;
    }
    let size = viewer.bounds.map_or(1.0, |(min, max)| (max - min).length());
    let mut joints: Vec<Entity> = skins
        .iter()
        .zip(skins.iter().map(|s| s.joints.first().copied()))
        .filter(|(_, first)| {
            first.is_some_and(|joint| {
                parents
                    .iter_ancestors(joint)
                    .any(|e| Some(e) == viewer.root)
            })
        })
        .flat_map(|(skin, _)| skin.joints.iter().copied())
        .collect();
    joints.sort();
    joints.dedup();
    let known: HashSet<Entity> = joints.iter().copied().collect();
    for joint in joints {
        let Ok(place) = places.get(joint) else {
            continue;
        };
        let at = place.translation();
        gizmos
            .sphere(Isometry3d::from_translation(at), size * 0.005, look.accent)
            .resolution(8);
        if let Ok(parent) = parents.get(joint)
            && known.contains(&parent.parent())
            && let Ok(parent) = places.get(parent.parent())
        {
            gizmos.line(parent.translation(), at, look.accent);
        }
    }
}

/// The edges of a mesh that show its shape, leaving out those across flat faces.
fn outline(mesh: &Mesh) -> Vec<[Vec3; 2]> {
    let Some(VertexAttributeValues::Float32x3(points)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return Vec::new();
    };
    let corners: Vec<usize> = match mesh.indices() {
        Some(Indices::U16(list)) => list.iter().map(|&i| i.into()).collect(),
        Some(Indices::U32(list)) => list.iter().map(|&i| i as usize).collect(),
        None => (0..points.len()).collect(),
    };
    // Vertices are split where normals differ, so compare by place.
    let key = |p: Vec3| p.to_array().map(|v| (v * 1e4).round() as i64);
    type Key = [i64; 3];
    let mut edges: HashMap<(Key, Key), (Vec3, Vec3, Vec3, bool)> = HashMap::new();
    for triangle in corners.as_chunks::<3>().0 {
        let Some(p) = triangle
            .iter()
            .map(|&i| points.get(i).copied().map(Vec3::from_array))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let normal = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
        for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
            let (ka, kb) = (key(a), key(b));
            let id = if ka < kb { (ka, kb) } else { (kb, ka) };
            edges
                .entry(id)
                .and_modify(|(_, _, other, flat)| *flat = other.dot(normal) > 0.999)
                .or_insert((a, b, normal, false));
        }
    }
    edges
        .into_values()
        .filter(|(_, _, _, flat)| !flat)
        .map(|(a, b, _, _)| [a, b])
        .take(MAX_EDGES)
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn draw_helpers(
    mut look: ResMut<Look>,
    viewer: Res<Viewer>,
    helpers: Query<Entity, With<Helper>>,
    kids: Query<&Children>,
    parents: Query<&ChildOf>,
    solids: Query<(&Mesh3d, &GlobalTransform)>,
    meshes: Res<Assets<Mesh>>,
    mut gizmos: Gizmos,
) {
    if !look.drawing.helpers || viewer.framing.is_some() {
        return;
    }
    // Drawing must not count as a change of the look.
    let look = look.bypass_change_detection();
    let mut seen = HashSet::new();
    for helper in &helpers {
        if !parents
            .iter_ancestors(helper)
            .any(|e| Some(e) == viewer.root)
        {
            continue;
        }
        for entity in std::iter::once(helper).chain(kids.iter_descendants(helper)) {
            if let Ok((mesh, place)) = solids.get(entity)
                && seen.insert(entity)
                && let Some(solid) = meshes.get(&mesh.0)
            {
                let edges = look
                    .edges
                    .entry(mesh.0.id())
                    .or_insert_with(|| outline(solid));
                for [a, b] in edges {
                    gizmos.line(
                        place.transform_point(*a),
                        place.transform_point(*b),
                        look.accent,
                    );
                }
            }
        }
    }
}
