//! The model files on disk: what is in them and which animations fit which model.
//!
//! Only the JSON part of each file is read here, on a background thread. Bevy loads a
//! file in full once it has to be drawn.
//!
//! Bevy binds animation curves to entities by `AnimationTargetId`: a hash of the names
//! from a top-level scene node down to the animated node. A clip from *another* file can
//! therefore drive a model if every node it animates exists in the model under the same
//! names. Exporters often rename the top node, so that one may differ; the clip's ids
//! are then translated (see [`Fit`]). Clips for other rigs are
//! up to [`crate::rig`].

use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::SystemTime,
};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use bevy::animation::AnimationTargetId;

use crate::{bridge::Fit, rig::Rig};

/// Folders are searched up to this many entries, in case someone opens `/`.
const MAX_ENTRIES: usize = 300_000;

/// How many steps a clip's wave has.
pub const WAVE_STEPS: usize = 120;

pub struct Clip {
    pub index: usize,
    /// What the file calls it.
    pub name: Option<String>,
    /// What to call it: its own name, or the file's if it is alone in there, since
    /// Mixamo for one gives every clip the same name.
    pub label: String,
    pub duration: f32,
    /// Each animated node, with a hash of its path below the top node.
    targets: Vec<(AnimationTargetId, u64)>,
}

pub struct ModelFile {
    pub path: PathBuf,
    pub bytes: u64,
    modified: Option<SystemTime>,
    pub triangles: usize,
    pub joints: usize,
    pub clips: Vec<Clip>,
    pub rig: Rig,
    ids: HashSet<AnimationTargetId>,
    by_tail: HashMap<u64, AnimationTargetId>,
}

impl ModelFile {
    /// A file that nothing is known about but where it is.
    pub fn unread(path: PathBuf, bytes: u64) -> Self {
        Self {
            path,
            bytes,
            modified: None,
            triangles: 0,
            joints: 0,
            clips: Vec::new(),
            rig: Rig::default(),
            ids: HashSet::new(),
            by_tail: HashMap::new(),
        }
    }

    /// Whether there is anything to look at, rather than only animations.
    pub fn is_model(&self) -> bool {
        self.triangles > 0
    }

    pub fn stem(&self) -> String {
        stem(&self.path)
    }

    /// Whether `clip` can drive this model and, if so, what has to be translated.
    pub fn fit(&self, clip: &Clip) -> Option<Fit> {
        if self.joints == 0 && self.clips.is_empty() {
            return None;
        }
        if clip.targets.iter().all(|(id, _)| self.ids.contains(id)) {
            return Some(Fit::Same);
        }
        let map: Option<HashMap<_, _>> = clip
            .targets
            .iter()
            .map(|(id, tail)| Some((*id, *self.by_tail.get(tail)?)))
            .collect();
        map.map(|map| Fit::Renamed(Arc::new(map)))
    }
}

/// Meshes that belong to the game rather than to the look of the model.
pub fn is_helper(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("collider_") || name.starts_with("particles_")
}

pub fn is_model_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf"))
}

/// Works out the folder and (optionally) the file to open from the command line.
pub fn resolve_start(arg: PathBuf) -> (PathBuf, Option<PathBuf>) {
    let path = dunce::canonicalize(&arg).unwrap_or(arg);
    match path.parent() {
        Some(parent) if !path.is_dir() => (parent.to_path_buf(), Some(path)),
        _ => (path, None),
    }
}

pub fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Orders names the way people do: `block_2` before `block_10`.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = 0u64;
                    while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                        n = n.saturating_mul(10).saturating_add(d.into());
                        chars.next();
                    }
                    n
                };
                match number(&mut a).cmp(&number(&mut b)) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(x), Some(y)) => {
                match x.to_lowercase().cmp(y.to_lowercase()) {
                    Ordering::Equal => {}
                    other => return other,
                }
                a.next();
                b.next();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The library
// ---------------------------------------------------------------------------

/// Every file found in the opened folders. Paths sort by folder, so everything inside
/// a folder is one run of the map.
#[derive(Default)]
pub struct Library {
    files: BTreeMap<PathBuf, Arc<ModelFile>>,
    /// Files that are shown but aren't in any opened folder.
    kept: HashMap<PathBuf, Arc<ModelFile>>,
}

impl Library {
    pub fn keep(&mut self, file: Arc<ModelFile>) {
        self.kept.insert(file.path.clone(), file);
    }

    pub fn insert(&mut self, file: Arc<ModelFile>) {
        self.files.insert(file.path.clone(), file);
    }

    pub fn forget(&mut self, path: &Path) {
        self.files.remove(path);
    }

    pub fn get(&self, path: &Path) -> Option<&Arc<ModelFile>> {
        self.files.get(path).or_else(|| self.kept.get(path))
    }

    /// The files in `dir`, with those of its subfolders if `deep`.
    pub fn under<'a>(
        &'a self,
        dir: &'a Path,
        deep: bool,
    ) -> impl Iterator<Item = &'a Arc<ModelFile>> {
        self.files
            .range(dir.to_path_buf()..)
            .map(|(_, file)| file)
            .take_while(move |file| file.path.starts_with(dir))
            .filter(move |file| deep || file.path.parent() == Some(dir))
    }

    /// The folders in `dir` that have files somewhere inside.
    pub fn folders(&self, dir: &Path) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for file in self.under(dir, true) {
            let mut rest = file.path.strip_prefix(dir).unwrap_or(&file.path).iter();
            if let (Some(first), Some(_)) = (rest.next(), rest.next()) {
                let folder = dir.join(first);
                if out.last() != Some(&folder) {
                    out.push(folder);
                }
            }
        }
        out.sort_by(|a, b| natural(&file_name(a), &file_name(b)));
        out
    }

    /// Takes in a finished search of `root`. Returns the files that are new or changed.
    pub fn replace(&mut self, root: &Path, found: Vec<Arc<ModelFile>>) -> Vec<PathBuf> {
        let mut old = self.remove(root);
        let mut changed = Vec::new();
        for file in found {
            if old
                .remove(&file.path)
                .is_none_or(|old| !Arc::ptr_eq(&old, &file))
            {
                changed.push(file.path.clone());
            }
            self.files.insert(file.path.clone(), file);
        }
        changed.extend(old.into_keys());
        changed
    }

    pub fn remove(&mut self, root: &Path) -> HashMap<PathBuf, Arc<ModelFile>> {
        let old = self.known(root);
        for path in old.keys() {
            self.files.remove(path);
        }
        old
    }

    pub fn known(&self, root: &Path) -> HashMap<PathBuf, Arc<ModelFile>> {
        self.under(root, true)
            .map(|file| (file.path.clone(), file.clone()))
            .collect()
    }
}

/// Finds and reads every model file in `root`. Files in `known` that haven't changed
/// are taken from there.
pub fn search(root: &Path, known: &HashMap<PathBuf, Arc<ModelFile>>) -> Vec<Arc<ModelFile>> {
    let paths = find(root, is_model_file);

    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .min(8);
    let work = || {
        let mut out = Vec::new();
        while let Some(path) = paths.get(next.fetch_add(1, Relaxed)) {
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            let modified = meta.modified().ok();
            match known.get(path) {
                Some(file) if file.modified == modified && file.bytes == meta.len() => {
                    out.push(file.clone());
                }
                _ => {
                    if let Some(file) = read_model(path, meta.len(), modified) {
                        out.push(Arc::new(file));
                    }
                }
            }
        }
        out
    };
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    })
}

/// The files in a folder and those below it that are `wanted`.
pub fn find(root: &Path, wanted: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    let mut entries = 0;
    while let Some(folder) = folders.pop() {
        let Ok(read) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in read.flatten() {
            entries += 1;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // `file_type` doesn't follow links, which could lead round in circles.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if kind.is_dir() {
                if name != "node_modules" && name != "target" {
                    folders.push(entry.path());
                }
            } else if wanted(&entry.path()) {
                paths.push(entry.path());
            }
        }
        if entries > MAX_ENTRIES {
            break;
        }
    }
    paths
}

/// The JSON of a `.gltf` or `.glb`, and the binary chunk of a `.glb` if `whole`.
fn read_parts(path: &Path, whole: bool) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = Vec::new();
    file.by_ref().take(20).read_to_end(&mut header).ok()?;
    if header.starts_with(b"glTF") {
        let length = u32::from_le_bytes(header.get(12..16)?.try_into().ok()?);
        if header.get(16..20)? != b"JSON" {
            return None;
        }
        let mut json = Vec::new();
        file.by_ref()
            .take(length.into())
            .read_to_end(&mut json)
            .ok()?;
        let mut binary = Vec::new();
        if whole {
            file.read_to_end(&mut binary).ok()?;
            binary.drain(..binary.len().min(8));
        }
        Some((json, binary))
    } else {
        file.read_to_end(&mut header).ok()?;
        Some((header, Vec::new()))
    }
}

/// A file with all of its data, if that is complete.
pub fn read_document(path: &Path) -> Option<(gltf::Document, Vec<Vec<u8>>)> {
    let (json, mut binary) = read_parts(path, true)?;
    let doc = gltf::Gltf::from_slice_without_validation(&json)
        .ok()?
        .document;
    let mut buffers = Vec::new();
    for buffer in doc.buffers() {
        buffers.push(match buffer.source() {
            gltf::buffer::Source::Bin => std::mem::take(&mut binary),
            gltf::buffer::Source::Uri(uri) => match uri.strip_prefix("data:") {
                Some(data) => BASE64_STANDARD.decode(data.split_once(',')?.1).ok()?,
                None => std::fs::read(path.parent()?.join(uri)).ok()?,
            },
        });
    }
    // The readers trust what the file says, so check that the data is all there.
    let complete = doc
        .buffers()
        .zip(&buffers)
        .all(|(b, d)| d.len() >= b.length())
        && doc.views().all(|v| {
            v.offset() + v.length() <= buffers.get(v.buffer().index()).map_or(0, Vec::len)
        });
    complete.then_some((doc, buffers))
}

pub fn read_model(path: &Path, bytes: u64, modified: Option<SystemTime>) -> Option<ModelFile> {
    let (json, _) = read_parts(path, false)?;
    let doc = gltf::Gltf::from_slice_without_validation(&json).ok()?;
    let mut file = ModelFile {
        path: path.to_path_buf(),
        bytes,
        modified,
        triangles: 0,
        joints: doc.skins().map(|s| s.joints().count()).max().unwrap_or(0),
        clips: Vec::new(),
        rig: Rig::read(&doc),
        ids: HashSet::new(),
        by_tail: HashMap::new(),
    };

    // Same rules as bevy_gltf's `collect_path` / `node_name`.
    let mut nodes: HashMap<usize, (AnimationTargetId, u64)> = HashMap::new();
    fn visit(
        node: &gltf::Node,
        names: &mut Vec<String>,
        shown: bool,
        nodes: &mut HashMap<usize, (AnimationTargetId, u64)>,
        triangles: &mut usize,
    ) {
        if nodes.contains_key(&node.index()) {
            return;
        }
        let name = node
            .name()
            .map_or_else(|| format!("GltfNode{}", node.index()), str::to_string);
        let shown = shown && !is_helper(&name);
        names.push(name);
        let mut tail = DefaultHasher::new();
        names[1..].hash(&mut tail);
        nodes.insert(
            node.index(),
            (AnimationTargetId::from_iter(names.iter()), tail.finish()),
        );
        if shown && let Some(mesh) = node.mesh() {
            for primitive in mesh.primitives() {
                let corners = primitive
                    .indices()
                    .or_else(|| primitive.get(&gltf::Semantic::Positions))
                    .map_or(0, |accessor| accessor.count());
                *triangles += corners / 3;
            }
        }
        for child in node.children() {
            visit(&child, names, shown, nodes, triangles);
        }
        names.pop();
    }
    for scene in doc.scenes() {
        for node in scene.nodes() {
            visit(
                &node,
                &mut Vec::new(),
                true,
                &mut nodes,
                &mut file.triangles,
            );
        }
    }
    file.ids = nodes.values().map(|(id, _)| *id).collect();
    // The top nodes themselves have nothing in common but being on top.
    let mut nothing = DefaultHasher::new();
    Vec::<String>::new().hash(&mut nothing);
    let nothing = nothing.finish();
    file.by_tail = nodes
        .values()
        .filter(|(_, tail)| *tail != nothing)
        .map(|(id, tail)| (*tail, *id))
        .collect();

    let alone = doc.animations().len() == 1;
    for animation in doc.animations() {
        let mut targets = Vec::new();
        let mut duration = 0.0f32;
        for channel in animation.channels() {
            if let Some(target) = nodes.get(&channel.target().node().index())
                && !targets.contains(target)
            {
                targets.push(*target);
            }
            if let Some(end) = channel.sampler().input().max()
                && let Some(end) = end.get(0).and_then(|v| v.as_f64())
            {
                duration = duration.max(end as f32);
            }
        }
        if !targets.is_empty() {
            let index = animation.index();
            file.clips.push(Clip {
                index,
                name: animation.name().map(str::to_string),
                label: match animation.name() {
                    _ if alone => stem(path),
                    Some(name) => name.to_string(),
                    None => format!("Animation {}", index + 1),
                },
                duration,
                targets,
            });
        }
    }
    Some(file)
}

// ---------------------------------------------------------------------------
// Waves
// ---------------------------------------------------------------------------

/// How much the whole skeleton turns in each part of a clip, in radians per second.
#[derive(Clone)]
pub struct Wave {
    pub steps: Arc<[f32]>,
    pub top: f32,
}

/// The waves of all clips in a file, by index.
pub fn waves(path: &Path) -> HashMap<usize, Wave> {
    let mut out = HashMap::new();
    let Some((doc, buffers)) = read_document(path) else {
        return out;
    };
    for animation in doc.animations() {
        let mut channels = Vec::new();
        let mut duration = 0.0f32;
        for channel in animation.channels() {
            let reader = channel.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
            let Some(times) = reader.read_inputs() else {
                continue;
            };
            let times: Vec<f32> = times.collect();
            duration = duration.max(times.last().copied().unwrap_or(0.0));
            if channel.sampler().interpolation() == gltf::animation::Interpolation::Linear
                && let Some(gltf::animation::util::ReadOutputs::Rotations(turns)) =
                    reader.read_outputs()
            {
                let turns: Vec<_> = turns.into_f32().map(bevy::math::Quat::from_array).collect();
                if !times.is_empty() && turns.len() == times.len() {
                    channels.push((times, turns));
                }
            }
        }
        if duration <= 0.0 {
            continue;
        }
        let step = duration / WAVE_STEPS as f32;
        let mut raw = [0.0f32; WAVE_STEPS];
        for (times, turns) in &channels {
            let at = |t: f32| {
                let next = times.partition_point(|&time| time <= t);
                if next == 0 || next == times.len() {
                    return turns[next.saturating_sub(1)];
                }
                let part = (t - times[next - 1]) / (times[next] - times[next - 1]);
                turns[next - 1].slerp(turns[next], part)
            };
            let mut last = at(0.0);
            for (i, sum) in raw.iter_mut().enumerate() {
                let now = at(step * (i + 1) as f32);
                *sum += last.angle_between(now) / step;
                last = now;
            }
        }
        let steps: Arc<[f32]> = (0..WAVE_STEPS)
            .map(|i| {
                let near = &raw[i.saturating_sub(2)..(i + 3).min(WAVE_STEPS)];
                near.iter().sum::<f32>() / near.len() as f32
            })
            .map(|v| if v.is_finite() { v } else { 0.0 })
            .collect();
        let top = steps.iter().copied().fold(0.0, f32::max);
        out.insert(animation.index(), Wave { steps, top });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_by_number() {
        let mut names = ["block_10", "Block_2", "block_1", "arch"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["arch", "block_1", "Block_2", "block_10"]);
    }

    /// Writes a file with a two-bone skeleton below `top`, and a clip if `animated`.
    fn write(dir: &Path, name: &str, top: &str, animated: bool) -> ModelFile {
        let animation = r#","animations":[{"channels":[{"sampler":0,"target":{"node":2,"path":"rotation"}}],
            "samplers":[{"input":0,"output":0}]}]"#;
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"name":"{top}","children":[1,3]}},{{"name":"hips","children":[2]}},{{"name":"spine"}},
                {{"name":"collider_body","mesh":0}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
            "accessors":[{{"componentType":5126,"count":3,"type":"SCALAR","max":[1.5]}}],
            "skins":[{{"joints":[1,2]}}]{}}}"#,
            if animated { animation } else { "" }
        );
        let path = dir.join(name);
        std::fs::write(&path, json).unwrap();
        read_model(&path, 0, None).unwrap()
    }

    #[test]
    fn clips_fit_models_with_the_same_bones() {
        let dir = std::env::temp_dir().join(format!("qglb-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clips = write(&dir, "Idle.gltf", "rig", true);
        let same = write(&dir, "same.gltf", "rig", false);
        let renamed = write(&dir, "renamed.gltf", "Armature", false);
        let library_files = search(&dir, &HashMap::new());
        std::fs::remove_dir_all(&dir).unwrap();

        let clip = &clips.clips[0];
        assert_eq!(clip.label, "Idle");
        assert_eq!(clip.duration, 1.5);
        assert_eq!(clips.triangles, 0, "colliders aren't something to look at");
        assert!(matches!(same.fit(clip), Some(Fit::Same)));
        assert!(matches!(renamed.fit(clip), Some(Fit::Renamed(_))));
        assert_eq!(library_files.len(), 3);
    }
}
