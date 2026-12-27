//! Animation discovery and playback.
//!
//! Bevy binds animation curves to entities by `AnimationTargetId`: a hash of the
//! chain of node names from the animation root (a top-level scene node) down to
//! the animated node. A clip from *another* file can therefore drive the current
//! model if every node it animates exists in the model under the same name path.
//!
//! * [`scan_folder`] parses the JSON part of every glTF in the browsed folder on a
//!   background thread (no meshes/textures are decoded) and records each
//!   animation's target ids, replicating `bevy_gltf`'s path rules exactly.
//! * [`index_model`] computes the target ids of the spawned model and adds the
//!   `AnimationPlayer` / `AnimationTargetId` / `AnimatedBy` components that the
//!   glTF loader only adds when the model file itself contains animations.
//! * [`apply_animation`] loads the chosen file's clip and plays it on the model.

use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use bevy::{
    animation::{AnimatedBy, AnimationTargetId, RepeatAnimation, graph::AnimationNodeIndex},
    asset::{AssetPath, LoadState},
    gltf::Gltf,
    mesh::skinning::SkinnedMesh,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, block_on, poll_once},
};

use crate::{
    browser::{Browser, is_model_file},
    model::Viewer,
};

// ---------------------------------------------------------------------------
// Folder scan
// ---------------------------------------------------------------------------

pub struct ScannedAnim {
    pub index: usize,
    pub name: String,
    pub duration: f32,
    pub targets: HashSet<AnimationTargetId>,
}

pub struct FileScan {
    pub has_meshes: bool,
    pub animations: Vec<ScannedAnim>,
}

type ScanResult = (PathBuf, Option<SystemTime>, Result<FileScan, String>);

/// Results of scanning model files for animations, cached by path + mtime.
#[derive(Resource, Default)]
pub struct AnimLibrary {
    cache: HashMap<PathBuf, (Option<SystemTime>, Arc<FileScan>)>,
    tasks: Vec<Task<ScanResult>>,
    seen_generation: Option<u64>,
}

impl AnimLibrary {
    pub fn get(&self, path: &Path) -> Option<&FileScan> {
        self.cache.get(path).map(|(_, scan)| scan.as_ref())
    }

    pub fn scanning(&self) -> usize {
        self.tasks.len()
    }
}

/// Starts background scans whenever the browsed folder changes and collects results.
pub fn scan_folder(browser: Res<Browser>, mut library: ResMut<AnimLibrary>) {
    if library.seen_generation != Some(browser.generation) {
        library.seen_generation = Some(browser.generation);
        let pool = AsyncComputeTaskPool::get();
        for entry in browser.entries.iter().filter(|e| !e.is_dir) {
            let mtime = std::fs::metadata(&entry.path)
                .and_then(|m| m.modified())
                .ok();
            if library
                .cache
                .get(&entry.path)
                .is_some_and(|(cached, _)| *cached == mtime && mtime.is_some())
            {
                continue;
            }
            let path = entry.path.clone();
            library.tasks.push(pool.spawn(async move {
                let result = scan_file(&path);
                (path, mtime, result)
            }));
        }
    }

    let mut finished = Vec::new();
    library.tasks.retain_mut(|task| match block_on(poll_once(task)) {
        Some(result) => {
            finished.push(result);
            false
        }
        None => true,
    });
    for (path, mtime, result) in finished {
        match result {
            Ok(scan) => {
                library.cache.insert(path, (mtime, Arc::new(scan)));
            }
            Err(err) => debug!("animation scan of {} failed: {err}", path.display()),
        }
    }
}

/// Reads only the JSON of a `.gltf` / `.glb` (skipping the binary chunk of a GLB).
fn read_gltf_json(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let mut header = [0u8; 20];
    let n = file.read(&mut header)?;
    if n >= 20 && &header[0..4] == b"glTF" {
        let len = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
        if &header[16..20] != b"JSON" {
            return Err(std::io::Error::other("GLB does not start with a JSON chunk"));
        }
        let mut json = vec![0u8; len];
        file.read_exact(&mut json)?;
        Ok(json)
    } else {
        let mut data = header[..n].to_vec();
        file.read_to_end(&mut data)?;
        Ok(data)
    }
}

fn scan_file(path: &Path) -> Result<FileScan, String> {
    if !is_model_file(path) {
        return Err("not a glTF file".into());
    }
    let json = read_gltf_json(path).map_err(|e| e.to_string())?;
    let doc = gltf::Gltf::from_slice_without_validation(&json).map_err(|e| e.to_string())?;

    // Same rules as bevy_gltf's `collect_path` / `node_name`.
    let mut paths: HashMap<usize, Vec<String>> = HashMap::new();
    fn collect(
        node: &gltf::Node,
        parent: &[String],
        paths: &mut HashMap<usize, Vec<String>>,
        visited: &mut HashSet<usize>,
    ) {
        let mut path = parent.to_vec();
        path.push(
            node.name()
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("GltfNode{}", node.index())),
        );
        visited.insert(node.index());
        for child in node.children() {
            if !visited.contains(&child.index()) {
                collect(&child, &path, paths, visited);
            }
        }
        paths.insert(node.index(), path);
    }
    for scene in doc.scenes() {
        for node in scene.nodes() {
            collect(&node, &[], &mut paths, &mut HashSet::new());
        }
    }

    let animations = doc
        .animations()
        .map(|anim| {
            let mut targets = HashSet::new();
            let mut duration = 0.0f32;
            for channel in anim.channels() {
                if let Some(path) = paths.get(&channel.target().node().index()) {
                    targets.insert(AnimationTargetId::from_iter(path.iter()));
                }
                if let Some(max) = channel.sampler().input().max()
                    && let Some(t) = max.get(0).and_then(|v| v.as_f64())
                {
                    duration = duration.max(t as f32);
                }
            }
            ScannedAnim {
                index: anim.index(),
                name: anim
                    .name()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("Animation {}", anim.index())),
                duration,
                targets,
            }
        })
        .filter(|a| !a.targets.is_empty())
        .collect();

    Ok(FileScan {
        has_meshes: doc.meshes().len() > 0,
        animations,
    })
}

// ---------------------------------------------------------------------------
// Current model + playback
// ---------------------------------------------------------------------------

pub struct Playing {
    pub file: PathBuf,
    pub index: usize,
    pub name: String,
    pub clip: Handle<AnimationClip>,
    pub node: AnimationNodeIndex,
}

#[derive(Resource)]
pub struct ModelAnim {
    /// The model root these targets were computed for.
    pub indexed_root: Option<Entity>,
    pub targets: HashSet<AnimationTargetId>,
    /// Top-level scene nodes, each carrying an `AnimationPlayer`.
    pub players: Vec<Entity>,
    /// Model has a skeleton or its own animations (worth suggesting folder animations).
    pub rigged: bool,
    pub playing: Option<Playing>,
    pub request: Option<(PathBuf, usize)>,
    pub error: Option<String>,
    pub looping: bool,
    pub speed: f32,
    /// Keeps an external file's assets alive while its clip is in use.
    source: Option<(PathBuf, Handle<Gltf>)>,
}

impl Default for ModelAnim {
    fn default() -> Self {
        Self {
            indexed_root: None,
            targets: HashSet::new(),
            players: Vec::new(),
            rigged: false,
            playing: None,
            request: None,
            error: None,
            looping: true,
            speed: 1.0,
            source: None,
        }
    }
}

impl ModelAnim {
    pub fn is_compatible(&self, targets: &HashSet<AnimationTargetId>) -> bool {
        !targets.is_empty() && targets.is_subset(&self.targets)
    }
}

/// After a model spawns: record its animation target ids and make every top-level
/// node an animation root so clips from other files can drive it.
#[allow(clippy::too_many_arguments)]
pub fn index_model(
    mut commands: Commands,
    viewer: Res<Viewer>,
    mut anim: ResMut<ModelAnim>,
    children: Query<&Children>,
    names: Query<&Name>,
    skinned: Query<(), With<SkinnedMesh>>,
    clips: Res<Assets<AnimationClip>>,
    gltfs: Res<Assets<Gltf>>,
) {
    let Some(root) = viewer.root else {
        if anim.indexed_root.is_some() {
            *anim = ModelAnim {
                looping: anim.looping,
                speed: anim.speed,
                ..default()
            };
        }
        return;
    };
    if anim.indexed_root == Some(root) || viewer.framing_wait.is_some() {
        return;
    }
    // Model root -> spawned scene entity -> top-level glTF nodes.
    let top: Vec<Entity> = children
        .get(root)
        .into_iter()
        .flat_map(|c| c.iter())
        .flat_map(|scene| children.get(scene).into_iter().flat_map(|c| c.iter()))
        .collect();
    if top.is_empty() {
        return;
    }

    fn walk(
        entity: Entity,
        player: Entity,
        path: &mut Vec<Name>,
        ctx: &mut (
            &mut Commands,
            &Query<&Children>,
            &Query<&Name>,
            &mut HashSet<AnimationTargetId>,
        ),
    ) {
        let Ok(name) = ctx.2.get(entity) else {
            return;
        };
        path.push(name.clone());
        let id = AnimationTargetId::from_names(path.iter());
        ctx.3.insert(id);
        ctx.0.entity(entity).insert((id, AnimatedBy(player)));
        if let Ok(kids) = ctx.1.get(entity) {
            for kid in kids.iter() {
                walk(kid, player, path, ctx);
            }
        }
        path.pop();
    }

    let mut targets = HashSet::new();
    {
        let mut ctx = (&mut commands, &children, &names, &mut targets);
        for &node in &top {
            walk(node, node, &mut Vec::new(), &mut ctx);
        }
    }
    for &node in &top {
        commands.entity(node).insert(AnimationPlayer::default());
    }

    let own_anims = viewer
        .gltf
        .as_ref()
        .and_then(|h| gltfs.get(h))
        .is_some_and(|g| !g.animations.is_empty());
    let has_skin = top
        .iter()
        .any(|&n| children.iter_descendants(n).any(|e| skinned.contains(e)));

    // Keep playing the same animation when switching to a compatible model.
    let previous = anim.playing.take().filter(|p| {
        clips.get(&p.clip).is_some_and(|clip| {
            clip.curves().keys().all(|id| targets.contains(id))
        })
    });
    anim.request = previous.map(|p| (p.file, p.index));
    anim.indexed_root = Some(root);
    anim.targets = targets;
    anim.players = top;
    anim.rigged = has_skin || own_anims;
    anim.error = None;
}

/// Loads the requested clip (from the current or another file) and plays it.
#[allow(clippy::too_many_arguments)]
pub fn apply_animation(
    mut commands: Commands,
    viewer: Res<Viewer>,
    mut anim: ResMut<ModelAnim>,
    asset_server: Res<AssetServer>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut players: Query<&mut AnimationPlayer>,
) {
    let Some((path, index)) = anim.request.clone() else {
        return;
    };
    if anim.indexed_root.is_none() || anim.indexed_root != viewer.root {
        return; // model not ready yet
    }

    let handle = if viewer.current_file.as_ref() == Some(&path) {
        viewer.gltf.clone()
    } else {
        if anim.source.as_ref().is_none_or(|(p, _)| *p != path) {
            let h = asset_server.load::<Gltf>(AssetPath::from(path.clone()));
            anim.source = Some((path.clone(), h));
        }
        anim.source.as_ref().map(|(_, h)| h.clone())
    };
    let Some(handle) = handle else {
        anim.request = None;
        return;
    };

    match asset_server.load_state(&handle) {
        LoadState::Failed(err) => {
            anim.error = Some(err.to_string());
            anim.request = None;
        }
        LoadState::Loaded => {
            anim.request = None;
            let Some(gltf) = gltfs.get(&handle) else {
                return;
            };
            let Some(clip) = gltf.animations.get(index).cloned() else {
                anim.error = Some(format!("Animation {index} not found"));
                return;
            };
            let name = gltf
                .named_animations
                .iter()
                .find(|(_, h)| **h == clip)
                .map(|(n, _)| n.to_string())
                .unwrap_or_else(|| format!("Animation {index}"));

            let (graph, node) = AnimationGraph::from_clip(clip.clone());
            let graph = graphs.add(graph);
            let repeat = if anim.looping {
                RepeatAnimation::Forever
            } else {
                RepeatAnimation::Never
            };
            for &entity in &anim.players {
                commands
                    .entity(entity)
                    .insert(AnimationGraphHandle(graph.clone()));
                if let Ok(mut player) = players.get_mut(entity) {
                    player.stop_all();
                    player.play(node).set_repeat(repeat).set_speed(anim.speed);
                }
            }
            anim.error = None;
            anim.playing = Some(Playing {
                file: path,
                index,
                name,
                clip,
                node,
            });
        }
        _ => {}
    }
}

