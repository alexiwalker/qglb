//! Takes the small pictures in the lists.
//!
//! A few stations work side by side, each with a camera and a render layer of its own.
//! One more belongs to the card under the pointer and keeps drawing while it turns.

use std::path::PathBuf;

use bevy::{
    asset::LoadState,
    camera::{ClearColorConfig, RenderTarget, visibility::RenderLayers},
    gltf::Gltf,
    light::NotShadowCaster,
    prelude::*,
    render::{
        gpu_readback::{Readback, ReadbackComplete},
        render_resource::{TextureFormat, TextureUsages},
    },
};

use crate::{
    animation,
    bridge::{PICTURE_SIZE, Picture, PictureJob},
    camera::OrbitCamera,
    look,
    model::{self, bounds, descendants, tidy},
};

const STATIONS: usize = 4;
const TURNING: usize = STATIONS;
const YAW: f32 = 0.5;
/// Frames for a pose to reach the picture: transforms, then bounds and the camera.
const SETTLE: u32 = 3;
/// Give up on a picture after this many frames.
const PATIENCE: u32 = 600;

/// Whether shaders are still being compiled, which leaves holes in the picture.
#[derive(Resource, Default)]
pub struct Compiling(pub bool);

struct Station {
    camera: Entity,
    layer: usize,
    image: Handle<Image>,
    /// The model standing there, which may be of use for the next picture.
    path: Option<PathBuf>,
    file: Option<Handle<Gltf>>,
    root: Option<Entity>,
    players: Vec<Entity>,
    /// Where everything was before any clip moved it.
    rest: Vec<(Entity, Transform)>,
    clip_file: Option<Handle<Gltf>>,
    job: Option<PictureJob>,
    stage: Stage,
    age: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Idle,
    Load,
    /// Frames since the pose was set.
    Settle(u32),
    /// The camera is in place; frames since.
    Aim(u32),
    /// Waiting for the picture.
    Read,
    /// Showing a turning model.
    Live,
}

#[derive(Resource, Default)]
pub struct Studio {
    stations: Vec<Station>,
    queue: Vec<PictureJob>,
    pub done: Vec<Picture>,
    turn: Option<(PictureJob, f32)>,
    /// Frames left to read back after the last turn.
    fresh: u32,
}

impl Studio {
    pub fn want(&mut self, jobs: Vec<PictureJob>) {
        self.queue = jobs;
        let stations = &self.stations;
        self.queue.retain(|job| {
            !stations
                .iter()
                .take(STATIONS)
                .any(|s| s.job.as_ref().is_some_and(|j| j.id == job.id))
        });
    }

    pub fn turn(&mut self, turn: Option<(PictureJob, f32)>) {
        self.turn = turn;
        self.fresh = 6;
    }

    pub fn is_busy(&self) -> bool {
        !self.queue.is_empty()
            || self.stations.iter().enumerate().any(|(i, station)| {
                if i == TURNING {
                    self.turn.is_some() && (station.stage != Stage::Live || self.fresh > 0)
                } else {
                    station.stage != Stage::Idle
                }
            })
    }
}

pub fn set_up(world: &mut World) {
    let sky = look::sky(&mut world.resource_mut::<Assets<Image>>());
    let all: RenderLayers = (1..=STATIONS + 1).collect();
    world.spawn((
        DirectionalLight {
            illuminance: 7_000.0,
            ..default()
        },
        Transform::from_xyz(1.6, 3.0, 2.0).looking_at(Vec3::ZERO, Vec3::Y),
        all.clone(),
    ));
    for i in 0..=STATIONS {
        let mut image = Image::new_target_texture(
            PICTURE_SIZE,
            PICTURE_SIZE,
            TextureFormat::Bgra8UnormSrgb,
            None,
        );
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let image = world.resource_mut::<Assets<Image>>().add(image);
        let camera = world
            .spawn((
                Camera3d::default(),
                Camera {
                    order: -10 - i as isize,
                    is_active: false,
                    clear_color: ClearColorConfig::Custom(Color::NONE),
                    ..default()
                },
                RenderTarget::from(image.clone()),
                RenderLayers::layer(i + 1),
                sky.clone(),
                Transform::default(),
            ))
            .observe(received)
            .id();
        world.resource_mut::<Studio>().stations.push(Station {
            camera,
            layer: i + 1,
            image,
            path: None,
            file: None,
            root: None,
            players: Vec::new(),
            rest: Vec::new(),
            clip_file: None,
            job: None,
            stage: Stage::Idle,
            age: 0,
        });
    }
}

fn received(picture: On<ReadbackComplete>, mut studio: ResMut<Studio>, mut commands: Commands) {
    let studio = &mut *studio;
    let Some(i) = studio
        .stations
        .iter()
        .position(|s| s.camera == picture.entity)
    else {
        return;
    };
    let station = &mut studio.stations[i];
    if i == TURNING {
        if station.stage == Stage::Live
            && let Some(job) = &station.job
        {
            studio.done.push(Picture {
                id: job.id.clone(),
                turning: true,
                pixels: Some(straighten(&picture.data)),
            });
        }
        return;
    }
    commands.entity(picture.entity).remove::<Readback>();
    if station.stage == Stage::Read
        && let Some(job) = station.job.take()
    {
        station.stage = Stage::Idle;
        studio.done.push(Picture {
            id: job.id,
            turning: false,
            pixels: Some(straighten(&picture.data)),
        });
    }
}

/// Undoes the darkening of see-through edge pixels, which gpui does not expect.
fn straighten(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    for pixel in out.as_chunks_mut::<4>().0 {
        let alpha = f32::from(pixel[3]) / 255.0;
        if alpha > 0.0 && alpha < 1.0 {
            for channel in &mut pixel[..3] {
                let linear = (f32::from(*channel) / 255.0).powf(2.2) / alpha;
                *channel = (linear.min(1.0).powf(1.0 / 2.2) * 255.0) as u8;
            }
        }
    }
    out
}

fn clear(world: &mut World, station: &mut Station) {
    if let Some(root) = station.root.take() {
        world.despawn(root);
    }
    station.path = None;
    station.file = None;
    station.players.clear();
    station.rest.clear();
}

fn set_active(world: &mut World, station: &Station, active: bool) {
    if let Some(mut camera) = world.get_mut::<Camera>(station.camera)
        && camera.is_active != active
    {
        camera.is_active = active;
    }
}

/// Hands out work. Runs before scenes are spawned.
pub fn assign(world: &mut World) {
    let mut studio = std::mem::take(&mut *world.resource_mut::<Studio>());
    if studio.stations.is_empty() {
        *world.resource_mut::<Studio>() = studio;
        return;
    }
    for i in 0..STATIONS {
        let station = &mut studio.stations[i];
        if station.stage != Stage::Idle {
            continue;
        }
        // Rather the model that is already standing there.
        let next = studio
            .queue
            .iter()
            .position(|job| Some(&job.id.model) == station.path.as_ref())
            .or_else(|| (!studio.queue.is_empty()).then_some(0));
        match next {
            Some(next) => {
                let job = studio.queue.remove(next);
                begin(world, station, job);
            }
            None => {
                set_active(world, station, false);
                if station.root.is_some() {
                    station.age += 1;
                    // The list may want more poses of the same model in a moment.
                    if station.age > 5 {
                        clear(world, station);
                    }
                }
            }
        }
    }
    let station = &mut studio.stations[TURNING];
    match &studio.turn {
        Some((job, _)) if station.job.as_ref().map(|j| &j.id) != Some(&job.id) => {
            begin(world, station, job.clone());
        }
        None if station.job.is_some() => {
            station.job = None;
            station.stage = Stage::Idle;
            world.entity_mut(station.camera).remove::<Readback>();
            set_active(world, station, false);
            clear(world, station);
        }
        _ => {}
    }
    *world.resource_mut::<Studio>() = studio;
}

fn begin(world: &mut World, station: &mut Station, job: PictureJob) {
    if station.path.as_ref() != Some(&job.id.model) {
        clear(world, station);
        station.file = Some(
            world
                .resource::<AssetServer>()
                .load(bevy::asset::AssetPath::from(job.id.model.clone())),
        );
        station.path = Some(job.id.model.clone());
    }
    station.clip_file = job
        .id
        .clip
        .as_ref()
        .map(|clip| animation::load(world, clip));
    station.job = Some(job);
    station.stage = Stage::Load;
    station.age = 0;
}

fn failed(world: &World, handle: &Option<Handle<Gltf>>) -> bool {
    handle.as_ref().is_some_and(|handle| {
        matches!(
            world.resource::<AssetServer>().load_state(handle),
            LoadState::Failed(_)
        )
    })
}

fn loaded(world: &World, handle: &Option<Handle<Gltf>>) -> bool {
    handle.as_ref().is_none_or(|handle| {
        matches!(
            world.resource::<AssetServer>().load_state(handle),
            LoadState::Loaded
        )
    })
}

/// Moves every station on by a step. Runs after scenes are spawned.
pub fn work(world: &mut World) {
    let mut studio = std::mem::take(&mut *world.resource_mut::<Studio>());
    let compiling = world.resource::<Compiling>().0;
    let yaw = studio.turn.as_ref().map_or(YAW, |(_, yaw)| *yaw);
    for i in 0..studio.stations.len() {
        let station = &mut studio.stations[i];
        if matches!(station.stage, Stage::Idle) {
            continue;
        }
        station.age += 1;
        let hopeless = failed(world, &station.file)
            || failed(world, &station.clip_file)
            || (station.age > PATIENCE && station.stage != Stage::Live);
        if hopeless {
            world.entity_mut(station.camera).remove::<Readback>();
            set_active(world, station, false);
            clear(world, station);
            station.stage = Stage::Idle;
            // The turning station keeps its job, so that it isn't tried again and again.
            if i == TURNING {
                continue;
            }
            if let Some(job) = station.job.take() {
                studio.done.push(Picture {
                    id: job.id,
                    turning: false,
                    pixels: None,
                });
            }
            continue;
        }
        match station.stage {
            Stage::Idle | Stage::Read => {}
            Stage::Load => {
                if loaded(world, &station.file)
                    && loaded(world, &station.clip_file)
                    && stand(world, station)
                {
                    pose(world, station);
                    set_active(world, station, true);
                    station.stage = Stage::Settle(0);
                }
            }
            Stage::Settle(n) if n < SETTLE => station.stage = Stage::Settle(n + 1),
            Stage::Settle(_) => {
                aim(world, station, if i == TURNING { yaw } else { YAW });
                station.stage = Stage::Aim(0);
            }
            Stage::Aim(_) if compiling => station.stage = Stage::Aim(0),
            Stage::Aim(n) if n < 2 => station.stage = Stage::Aim(n + 1),
            Stage::Aim(_) => {
                let readback = Readback::texture(station.image.clone());
                world.entity_mut(station.camera).insert(readback);
                station.stage = if i == TURNING {
                    Stage::Live
                } else {
                    Stage::Read
                };
                studio.fresh = 6;
            }
            Stage::Live => {
                if studio.fresh > 0 {
                    studio.fresh -= 1;
                    aim(world, station, yaw);
                }
            }
        }
    }
    *world.resource_mut::<Studio>() = studio;
}

/// Puts the loaded model in front of the camera. False until it is there.
fn stand(world: &mut World, station: &mut Station) -> bool {
    let Some(root) = station.root else {
        let scene = station.file.as_ref().and_then(|file| {
            let gltf = world.resource::<Assets<Gltf>>().get(file)?;
            gltf.scenes.get(model::default_scene(gltf)).cloned()
        });
        if let Some(scene) = scene {
            station.root = Some(
                world
                    .spawn((WorldAssetRoot(scene), Visibility::Hidden))
                    .id(),
            );
        }
        return false;
    };
    if !station.rest.is_empty() {
        return true;
    }
    let Some(players) = animation::rig(world, root) else {
        return false;
    };
    station.players = players;
    tidy(world, root);
    for entity in descendants(world, root) {
        let mut entity = world.entity_mut(entity);
        entity.remove::<(PointLight, SpotLight, DirectionalLight)>();
        entity.insert((RenderLayers::layer(station.layer), NotShadowCaster));
        if let Some(transform) = entity.get::<Transform>().copied() {
            station.rest.push((entity.id(), transform));
        }
    }
    if let Some(mut visibility) = world.get_mut::<Visibility>(root) {
        *visibility = Visibility::Inherited;
    }
    true
}

/// Freezes the model halfway through the clip.
fn pose(world: &mut World, station: &Station) {
    for &player in &station.players {
        if let Some(mut player) = world.get_mut::<AnimationPlayer>(player) {
            player.stop_all();
        }
    }
    for (entity, rest) in &station.rest {
        if let Some(mut transform) = world.get_mut::<Transform>(*entity) {
            *transform = *rest;
        }
    }
    let Some(job) = &station.job else { return };
    if let (Some(clip), Some(file)) = (&job.id.clip, &station.clip_file)
        && let Some(asset) = animation::find_clip(world, file, clip.index, job.remap.as_ref())
    {
        let half = world
            .resource::<Assets<AnimationClip>>()
            .get(&asset)
            .map_or(0.0, |clip| clip.duration() * 0.5);
        animation::start(world, &station.players, asset, |active| {
            active.seek_to(half).pause();
        });
    }
}

fn aim(world: &mut World, station: &Station, yaw: f32) {
    let Some(found) = station.root.and_then(|root| bounds(world, root)) else {
        return;
    };
    // The same distance from every side, so that a turning model doesn't pump.
    let mut orbit = OrbitCamera {
        yaw: YAW,
        ..default()
    };
    orbit.fit(found, 1.0, 1.12);
    orbit.yaw = yaw;
    world
        .entity_mut(station.camera)
        .insert((orbit.transform(), orbit.projection()));
}
