//! Models that stand next to the open one, to compare them.
//!
//! Every model has a part of the picture, with a camera, a light, a floor and a render
//! layer of its own. The open model leads: the others copy its camera and its clock.

use std::path::PathBuf;

use bevy::{
    animation::graph::AnimationNodeIndex,
    asset::{AssetPath, LoadState},
    camera::{CameraOutputMode, ClearColorConfig, Viewport, visibility::RenderLayers},
    gltf::Gltf,
    light::EnvironmentMapLight,
    prelude::*,
    render::render_resource::BlendState,
};

use crate::{
    animation::{self, ModelAnim, Rest},
    bridge::{ClipId, Fit, MOST_MODELS, cells},
    camera::OrbitCamera,
    look::Look,
    model::{self, MARGIN, Viewer, bounds, tidy},
};

/// Which of the places something belongs to. The open model has the first.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub struct Place(pub usize);

/// Marks the cameras that follow the main one.
#[derive(Component)]
pub struct Follower;

/// Seen by no camera.
pub const NOWHERE: usize = 20;

/// The studio has the layers up to 5.
pub fn layer(place: usize) -> RenderLayers {
    RenderLayers::layer(if place == 0 { 0 } else { 5 + place })
}

pub struct Guest {
    pub path: PathBuf,
    pub place: usize,
    file: Handle<Gltf>,
    pub root: Option<Entity>,
    ready: bool,
    players: Vec<Entity>,
    rest: Rest,
    pub bounds: Option<(Vec3, Vec3)>,
    /// Frames since the model took its pose, while it waits to be shown.
    pub framing: Option<u32>,
    /// What it was told to play, until that is loaded.
    request: Option<(ClipId, Fit)>,
    clip_file: Option<Handle<Gltf>>,
    playing: Option<(ClipId, AnimationNodeIndex)>,
    pub error: Option<String>,
}

impl Guest {
    pub fn is_busy(&self) -> bool {
        self.error.is_none() && (self.framing.is_some() || self.request.is_some())
    }

    pub fn is_loading(&self) -> bool {
        self.error.is_none() && !self.ready
    }
}

#[derive(Resource, Default)]
pub struct Guests(pub Vec<Guest>);

/// Where a model stands and how large it is, for whatever belongs to its place.
#[derive(Clone, Copy)]
pub struct Stand {
    pub root: Entity,
    pub bounds: Option<(Vec3, Vec3)>,
    pub framing: bool,
}

pub fn stand(place: usize, viewer: &Viewer, guests: &Guests) -> Option<Stand> {
    if place == 0 {
        return Some(Stand {
            root: viewer.root?,
            bounds: viewer.bounds,
            framing: viewer.framing.is_some(),
        });
    }
    let guest = guests.0.iter().find(|guest| guest.place == place)?;
    Some(Stand {
        root: guest.root?,
        bounds: guest.bounds,
        framing: guest.framing.is_some(),
    })
}

/// Makes these the models next to the open one.
pub fn invite(world: &mut World, paths: Vec<PathBuf>) {
    let mut old = std::mem::take(&mut world.resource_mut::<Guests>().0);
    let mut guests: Vec<Guest> = Vec::new();
    for path in paths.into_iter().take(MOST_MODELS - 1) {
        if let Some(at) = old.iter().position(|guest| guest.path == path) {
            guests.push(old.remove(at));
            continue;
        }
        let file = world
            .resource::<AssetServer>()
            .load(AssetPath::from(path.clone()));
        guests.push(Guest {
            path,
            // Given out below.
            place: 0,
            file,
            root: None,
            ready: false,
            players: Vec::new(),
            rest: Rest::default(),
            bounds: None,
            framing: Some(0),
            request: None,
            clip_file: None,
            playing: None,
            error: None,
        });
    }
    for guest in old {
        if let Some(root) = guest.root {
            world.despawn(root);
        }
    }
    for i in 0..guests.len() {
        if guests[i].place == 0 {
            let free = (1..MOST_MODELS).find(|n| guests.iter().all(|guest| guest.place != *n));
            guests[i].place = free.unwrap_or(1);
        }
    }
    world.resource_mut::<Guests>().0 = guests;
    lay_out(world);
}

/// Tells each of the guests what to play, or to rest.
pub fn follow(world: &mut World, clips: Vec<(PathBuf, Option<(ClipId, Fit)>)>) {
    let mut guests = std::mem::take(&mut world.resource_mut::<Guests>().0);
    for (path, clip) in clips {
        let Some(guest) = guests.iter_mut().find(|guest| guest.path == path) else {
            continue;
        };
        if clip.is_none() && guest.ready {
            guest.rest.restore(world, &guest.players);
        }
        guest.playing = None;
        guest.request = clip;
    }
    world.resource_mut::<Guests>().0 = guests;
}

/// Divides the picture among the models.
pub fn lay_out(world: &mut World) {
    let size = world.resource::<Viewer>().size.max(UVec2::ONE);
    let places: Vec<usize> = std::iter::once(0)
        .chain(world.resource::<Guests>().0.iter().map(|g| g.place))
        .collect();
    let cells = cells(places.len(), size.x as f32, size.y as f32);
    let aspect = cells[0].size.0 * size.x as f32 / (cells[0].size.1 * size.y as f32);
    // In a narrow part, rather lose the tip of a sword than make its owner tiny.
    let spill = if places.len() > 1 { 1.4 } else { 1.0 };
    world.resource_mut::<Viewer>().aspect = aspect * spill;

    let mut cameras = world.query::<(&Place, &mut Camera, &mut Projection)>();
    for (place, mut camera, mut projection) in cameras.iter_mut(world) {
        let cell = places
            .iter()
            .position(|other| *other == place.0)
            .map(|i| cells[i]);
        camera.is_active = cell.is_some();
        // Bevy only looks at a manual texture's size again when the projection changes.
        projection.set_changed();
        let Some(cell) = cell else { continue };
        let corner = |x: f32, y: f32| (Vec2::new(x, y) * size.as_vec2()).round().as_uvec2();
        let from = corner(cell.at.0, cell.at.1);
        let to = corner(cell.at.0 + cell.size.0, cell.at.1 + cell.size.1);
        camera.viewport = (places.len() > 1).then(|| Viewport {
            physical_position: from,
            physical_size: (to - from).max(UVec2::ONE),
            ..default()
        });
    }
    model::refit(world);
}

/// The cameras of the guests, which stay idle until there are any.
pub fn cameras(world: &mut World, target: bevy::camera::RenderTarget, sky: EnvironmentMapLight) {
    for place in 1..MOST_MODELS {
        world.spawn((
            Camera3d::default(),
            Camera {
                order: place as isize,
                is_active: false,
                output_mode: CameraOutputMode::Write {
                    // Each has its own part, so there is nothing to blend with.
                    blend_state: Some(BlendState::REPLACE),
                    clear_color: ClearColorConfig::None,
                },
                ..default()
            },
            target.clone(),
            OrbitCamera::default(),
            Follower,
            Place(place),
            layer(place),
            sky.clone(),
        ));
    }
}

/// Points the other cameras the way the main one points, as far off for their model as
/// that is for the open one.
pub fn follow_camera(
    viewer: Res<Viewer>,
    guests: Res<Guests>,
    main: Query<&OrbitCamera, Without<Follower>>,
    mut others: Query<(&Place, &mut OrbitCamera), With<Follower>>,
) {
    let Ok(main) = main.single() else { return };
    // Always from the same side, or the distance would change while turning.
    let fitted = |bounds| {
        let mut orbit = OrbitCamera::default();
        orbit.fit(bounds, viewer.aspect, MARGIN);
        orbit
    };
    for (place, mut orbit) in &mut others {
        let Some(bounds) = stand(place.0, &viewer, &guests).and_then(|s| s.bounds) else {
            continue;
        };
        let own = fitted(bounds);
        let lead = viewer.bounds.map_or_else(|| fitted(bounds), fitted);
        let scale = own.radius / lead.radius;
        let radius = main.radius * scale;
        let focus = own.focus + (main.focus - lead.focus) * scale;
        let same = orbit.radius == radius
            && orbit.focus == focus
            && (orbit.yaw, orbit.pitch) == (main.yaw, main.pitch);
        if !same {
            *orbit = OrbitCamera {
                focus,
                radius,
                yaw: main.yaw,
                pitch: main.pitch,
                fitted: None,
            };
        }
    }
}

/// Spawns the guests whose files are loaded.
pub fn spawn(world: &mut World) {
    if world
        .resource::<Guests>()
        .0
        .iter()
        .all(|g| g.root.is_some())
    {
        return;
    }
    let mut guests = std::mem::take(&mut world.resource_mut::<Guests>().0);
    for guest in &mut guests {
        if guest.root.is_some() || guest.error.is_some() {
            continue;
        }
        match world.resource::<AssetServer>().load_state(&guest.file) {
            LoadState::Loaded => {
                let scene = world
                    .resource::<Assets<Gltf>>()
                    .get(&guest.file)
                    .and_then(|gltf| gltf.scenes.get(model::default_scene(gltf)).cloned());
                match scene {
                    Some(scene) => {
                        let root = world.spawn((WorldAssetRoot(scene), Visibility::Hidden));
                        guest.root = Some(root.id());
                    }
                    None => guest.error = Some("The file has nothing to show".into()),
                }
            }
            LoadState::Failed(error) => guest.error = Some(error.to_string()),
            _ => {}
        }
    }
    world.resource_mut::<Guests>().0 = guests;
}

/// Gets the guests moving, in step with the open model.
pub fn work(world: &mut World) {
    if world.resource::<Guests>().0.is_empty() {
        return;
    }
    let mut guests = std::mem::take(&mut world.resource_mut::<Guests>().0);
    for guest in &mut guests {
        prepare(world, guest);
        if guest.ready {
            play(world, guest);
            keep_time(world, guest);
            frame(world, guest);
        }
    }
    world.resource_mut::<Guests>().0 = guests;
}

fn prepare(world: &mut World, guest: &mut Guest) {
    let Some(root) = guest.root.filter(|_| !guest.ready) else {
        return;
    };
    let Some(players) = animation::rig(world, root) else {
        return;
    };
    tidy(world, root);
    guest.rest = Rest::of(world, root);
    for entity in model::descendants(world, root) {
        world
            .entity_mut(entity)
            .remove::<(PointLight, SpotLight, DirectionalLight)>()
            .insert(layer(guest.place));
    }
    guest.players = players;
    guest.ready = true;
    world.resource_mut::<Look>().stale = true;
}

fn play(world: &mut World, guest: &mut Guest) {
    let Some((clip, fit)) = guest.request.take() else {
        return;
    };
    let file = animation::load(world, &clip);
    match world.resource::<AssetServer>().load_state(&file) {
        LoadState::Loaded => {
            if let Some(asset) = animation::find_clip(world, &file, clip.index, &fit) {
                guest.rest.restore(world, &guest.players);
                let node = animation::start(world, &guest.players, asset, |_| ());
                guest.playing = Some((clip, node));
            }
        }
        // The open model's own request reports it.
        LoadState::Failed(_) => {}
        _ => guest.request = Some((clip, fit)),
    }
    guest.clip_file = Some(file);
}

/// Sets the guest's clip to where the open model's is.
fn keep_time(world: &mut World, guest: &Guest) {
    let Some((clip, node)) = &guest.playing else {
        return;
    };
    let anim = world.resource::<ModelAnim>();
    let Some(lead) = anim
        .playing
        .as_ref()
        .filter(|playing| playing.clip == *clip)
        .and_then(|playing| {
            let player = world.get::<AnimationPlayer>(*anim.driving.first()?)?;
            player.animation(playing.node).copied()
        })
    else {
        return;
    };
    for &entity in &guest.players {
        if let Some(mut player) = world.get_mut::<AnimationPlayer>(entity)
            && let Some(active) = player.animation_mut(*node)
        {
            *active = lead;
        }
    }
}

fn frame(world: &mut World, guest: &mut Guest) {
    let (Some(root), Some(wait)) = (guest.root, guest.framing) else {
        return;
    };
    if guest.request.is_some() {
        guest.framing = Some(0);
        return;
    }
    // As for the open model, a pose takes a few frames to reach the bounds.
    if wait < 3 {
        guest.framing = Some(wait + 1);
        return;
    }
    guest.framing = None;
    guest.bounds = bounds(world, root);
    if let Some(mut visibility) = world.get_mut::<Visibility>(root) {
        *visibility = Visibility::Inherited;
    }
}
