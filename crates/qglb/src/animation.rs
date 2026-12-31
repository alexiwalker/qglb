//! Playing animations on a model, from its own file or from another one.

use bevy::{
    animation::{
        ActiveAnimation, AnimatedBy, AnimationTargetId, RepeatAnimation, graph::AnimationNodeIndex,
    },
    asset::{AssetPath, LoadState},
    gltf::Gltf,
    prelude::*,
};

use crate::{
    bridge::{ClipId, Fit},
    look::Look,
    model::{Viewer, children, descendants, tidy},
};

pub struct Playing {
    pub clip: ClipId,
    pub asset: Handle<AnimationClip>,
    pub node: AnimationNodeIndex,
}

pub struct Request {
    pub clip: ClipId,
    /// `None` if the model itself can't play it, but one next to it can.
    pub fit: Option<Fit>,
    pub paused: bool,
}

#[derive(Resource)]
pub struct ModelAnim {
    /// The model root that is ready to be animated, with its top-level nodes.
    pub ready: Option<Entity>,
    pub players: Vec<Entity>,
    /// The ones that the clip runs on: the model's, or a mere clock.
    pub driving: Vec<Entity>,
    clock: Option<Entity>,
    rest: Rest,
    pub playing: Option<Playing>,
    pub request: Option<Request>,
    pub error: Option<String>,
    pub looping: bool,
    pub speed: f32,
    /// Keeps another file's assets alive while its clip is in use.
    source: Option<Handle<Gltf>>,
}

impl Default for ModelAnim {
    fn default() -> Self {
        Self {
            ready: None,
            players: Vec::new(),
            driving: Vec::new(),
            clock: None,
            rest: Rest::default(),
            playing: None,
            request: None,
            error: None,
            looping: true,
            speed: 1.0,
            source: None,
        }
    }
}

/// Where everything was before any clip moved it.
#[derive(Default)]
pub struct Rest(Vec<(Entity, Transform)>);

impl Rest {
    pub fn of(world: &World, root: Entity) -> Self {
        let place = |entity| Some((entity, *world.get::<Transform>(entity)?));
        Self(
            descendants(world, root)
                .into_iter()
                .filter_map(place)
                .collect(),
        )
    }

    /// Stops the players and puts everything back.
    pub fn restore(&self, world: &mut World, players: &[Entity]) {
        for &player in players {
            if let Some(mut player) = world.get_mut::<AnimationPlayer>(player) {
                player.stop_all();
            }
        }
        for (entity, rest) in &self.0 {
            if let Some(mut transform) = world.get_mut::<Transform>(*entity) {
                *transform = *rest;
            }
        }
    }
}

/// Makes every top-level node of a spawned model an animation root, so that clips from
/// any file can drive it. The glTF loader only does so for a file with animations of its
/// own. Returns those nodes, or nothing if the model hasn't been spawned yet.
pub fn rig(world: &mut World, root: Entity) -> Option<Vec<Entity>> {
    // Model root -> spawned scene entity -> top-level glTF nodes.
    let top: Vec<Entity> = children(world, root)
        .into_iter()
        .flat_map(|scene| children(world, scene))
        .collect();
    if top.is_empty() {
        return None;
    }

    fn walk(world: &mut World, entity: Entity, player: Entity, path: &mut Vec<Name>) {
        let Some(name) = world.get::<Name>(entity).cloned() else {
            return;
        };
        path.push(name);
        let id = AnimationTargetId::from_names(path.iter());
        world.entity_mut(entity).insert((id, AnimatedBy(player)));
        for child in children(world, entity) {
            walk(world, child, player, path);
        }
        path.pop();
    }
    for &node in &top {
        walk(world, node, node, &mut Vec::new());
        world.entity_mut(node).insert(AnimationPlayer::default());
    }
    Some(top)
}

pub fn load(world: &World, clip: &ClipId) -> Handle<Gltf> {
    world
        .resource::<AssetServer>()
        .load(AssetPath::from(clip.file.clone()))
}

/// The clip from a loaded file, made to suit the model's bones if need be.
pub fn find_clip(
    world: &mut World,
    file: &Handle<Gltf>,
    index: usize,
    fit: &Fit,
) -> Option<Handle<AnimationClip>> {
    let clip = world
        .resource::<Assets<Gltf>>()
        .get(file)?
        .animations
        .get(index)?
        .clone();
    let remap = match fit {
        Fit::Same => return Some(clip),
        Fit::Renamed(remap) => remap,
        Fit::Adapted(adaptation) => {
            let clip = adaptation.bake(index)?;
            return Some(world.resource_mut::<Assets<AnimationClip>>().add(clip));
        }
    };
    let mut clips = world.resource_mut::<Assets<AnimationClip>>();
    let from = clips.get(&clip)?;
    let mut to = AnimationClip::default();
    for (id, curves) in from.curves() {
        if let Some(id) = remap.get(id) {
            to.curves_mut().insert(*id, curves.clone());
        }
    }
    to.set_duration(from.duration());
    Some(clips.add(to))
}

pub fn start(
    world: &mut World,
    players: &[Entity],
    clip: Handle<AnimationClip>,
    set_up: impl Fn(&mut ActiveAnimation),
) -> AnimationNodeIndex {
    let (graph, node) = AnimationGraph::from_clip(clip);
    let graph = world.resource_mut::<Assets<AnimationGraph>>().add(graph);
    for &entity in players {
        world
            .entity_mut(entity)
            .insert(AnimationGraphHandle(graph.clone()));
        if let Some(mut player) = world.get_mut::<AnimationPlayer>(entity) {
            player.stop_all();
            set_up(player.play(node));
        }
    }
    node
}

pub fn repeat(looping: bool) -> RepeatAnimation {
    if looping {
        RepeatAnimation::Forever
    } else {
        RepeatAnimation::Never
    }
}

/// Gets a newly spawned model ready to be animated.
pub fn prepare_model(world: &mut World) {
    let root = world.resource::<Viewer>().root;
    if world.resource::<ModelAnim>().ready == root {
        return;
    }
    let players = root.and_then(|root| {
        let players = rig(world, root)?;
        tidy(world, root);
        world.resource_mut::<Look>().stale = true;
        Some(players)
    });
    let rest = root.map(|root| Rest::of(world, root)).unwrap_or_default();
    let mut anim = world.resource_mut::<ModelAnim>();
    anim.rest = rest;
    anim.ready = root.filter(|_| players.is_some());
    anim.players = players.unwrap_or_default();
    anim.playing = None;
}

/// Loads the requested clip, from the model's or another file, and plays it.
pub fn play_request(world: &mut World) {
    let ready = world.resource::<ModelAnim>().ready;
    if ready.is_none() || ready != world.resource::<Viewer>().root {
        return;
    }
    let Some(request) = world.resource_mut::<ModelAnim>().request.take() else {
        return;
    };
    let viewer = world.resource::<Viewer>();
    let file = if viewer.current_file.as_ref() == Some(&request.clip.file) {
        viewer.gltf.clone()
    } else {
        None
    }
    .unwrap_or_else(|| load(world, &request.clip));

    let error = match world.resource::<AssetServer>().load_state(&file) {
        LoadState::Loaded => match find_clip(
            world,
            &file,
            request.clip.index,
            request.fit.as_ref().unwrap_or(&Fit::Same),
        ) {
            Some(asset) => {
                let mut anim = world.resource_mut::<ModelAnim>();
                let rest = std::mem::take(&mut anim.rest);
                let (players, looping, speed) = (anim.players.clone(), anim.looping, anim.speed);
                // What the last clip moved, this one may leave alone.
                rest.restore(world, &players);
                let players = if request.fit.is_some() {
                    players
                } else {
                    let clock = world.resource::<ModelAnim>().clock;
                    let clock =
                        clock.unwrap_or_else(|| world.spawn(AnimationPlayer::default()).id());
                    world.resource_mut::<ModelAnim>().clock = Some(clock);
                    vec![clock]
                };
                let node = start(world, &players, asset.clone(), |active| {
                    active.set_repeat(repeat(looping)).set_speed(speed);
                    if request.paused {
                        active.pause();
                    }
                });
                let mut anim = world.resource_mut::<ModelAnim>();
                anim.rest = rest;
                anim.driving = players;
                anim.playing = Some(Playing {
                    clip: request.clip,
                    asset,
                    node,
                });
                None
            }
            None => Some("The animation is no longer in its file".to_string()),
        },
        LoadState::Failed(error) => Some(error.to_string()),
        _ => {
            // Still loading: try again next frame.
            let mut anim = world.resource_mut::<ModelAnim>();
            anim.source = Some(file);
            anim.request = Some(request);
            return;
        }
    };
    let mut anim = world.resource_mut::<ModelAnim>();
    anim.source = Some(file);
    anim.error = error;
}
