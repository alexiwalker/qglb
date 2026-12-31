//! One model, with animations picked from any number of files.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use crate::{Error, Model, animation, load, scene::Converter};

/// An FBX file that has been read, to take a model or animations from.
pub struct Source {
    /// The name of the file, without its ending.
    pub name: String,
    pub(crate) scene: ufbx::SceneRoot,
    pub(crate) folder: Option<PathBuf>,
    pub(crate) files: HashMap<String, Vec<u8>>,
    clips: Vec<Clip>,
    outline: OnceLock<Outline>,
}

/// What of a file decides whether its animations go with a model. Small enough to keep
/// for many files, unlike a whole [`Source`].
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Outline {
    /// All nodes. Those that don't count as bones have no name.
    pub bones: Vec<Bone>,
    /// For each clip, which of the nodes it moves.
    pub moved: Vec<Vec<u32>>,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Bone {
    pub name: String,
    pub parent: Option<u32>,
    pub at: [f64; 3],
}

/// An animation in a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    /// What the FBX file calls it, which is often the same for all files.
    pub name: String,
    /// A name to tell it from others: the one in the file if it means anything, or else
    /// that of the file.
    pub title: String,
    pub seconds: f64,
    /// Whether anything changes in it. Many files have a clip that is only there for show.
    pub moves: bool,
}

/// An animation for the merged file.
pub struct Pick<'a> {
    pub source: &'a Source,
    /// Which of [`Source::clips`].
    pub clip: usize,
    /// What to call it.
    pub name: String,
}

/// How well an animation goes with a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    /// The bones that the animation moves and the model has.
    pub matched: usize,
    /// All bones that the animation moves.
    pub total: usize,
    /// Whether the bones are as long as those the animation was made for.
    pub same_build: bool,
}

impl Source {
    pub fn open(path: &Path) -> Result<Self, Error> {
        let bytes = std::fs::read(path).map_err(|error| Error::Read(path.to_path_buf(), error))?;
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let mut source = Self::read(&name, &bytes)?;
        source.folder = path.parent().map(Path::to_path_buf);
        Ok(source)
    }

    /// Reads the contents of an FBX file. `name` is that of the file, without its ending.
    pub fn read(name: &str, fbx: &[u8]) -> Result<Self, Error> {
        let scene = load(fbx)?;
        let clips = list(name, &scene);
        Ok(Self {
            name: name.to_string(),
            scene,
            folder: None,
            files: HashMap::new(),
            clips,
            outline: OnceLock::new(),
        })
    }

    /// Hands over a texture that the file refers to, for where there are no folders.
    pub fn add_file(&mut self, name: &str, bytes: Vec<u8>) {
        self.files.insert(name.to_lowercase(), bytes);
    }

    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }

    /// Whether there is anything to see, and not only bones.
    pub fn has_model(&self) -> bool {
        self.scene.meshes.iter().any(|mesh| mesh.num_triangles > 0)
    }

    /// The names of the textures that aren't inside the file.
    pub fn textures(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .scene
            .textures
            .iter()
            .filter(|texture| texture.content.is_empty() && !texture.filename.is_empty())
            .map(|texture| crate::material::last_part(&texture.filename))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// How many nodes hang below each other at most.
    pub fn depth(&self) -> usize {
        let nodes = self.scene.nodes.iter();
        nodes
            .map(|node| node.node_depth as usize)
            .max()
            .unwrap_or(0)
    }

    pub fn outline(&self) -> &Outline {
        self.outline.get_or_init(|| Outline {
            bones: bones(&self.scene),
            moved: self
                .scene
                .anim_stacks
                .iter()
                .map(|stack| animation::moved(&self.scene, stack))
                .collect(),
        })
    }

    /// How well a clip of this file goes with the model of another.
    pub fn fit(&self, clip: usize, model: &Source) -> Fit {
        self.outline().fit(clip, model.outline())
    }
}

impl Outline {
    /// The same as [`Source::fit`].
    pub fn fit(&self, clip: usize, model: &Outline) -> Fit {
        let moved = self.moved.get(clip).map_or(&[][..], Vec::as_slice);
        let pairs = Pairs::new(&self.bones, &model.bones);
        Fit {
            matched: moved
                .iter()
                .filter(|&&node| pairs.ids.contains_key(&node))
                .count(),
            total: moved.len(),
            same_build: pairs.same_build(),
        }
    }
}

fn bones(scene: &ufbx::Scene) -> Vec<Bone> {
    let nodes = scene.nodes.iter();
    nodes
        .map(|node| Bone {
            name: if node.is_root || node.is_scale_helper {
                String::new()
            } else {
                node.element.name.to_string()
            },
            parent: node.parent.as_ref().map(|parent| parent.element.typed_id),
            at: {
                let m = &node.node_to_world;
                [m.m03, m.m13, m.m23]
            },
        })
        .collect()
}

/// Which bones of two files have the same names.
struct Pairs {
    /// From the animation's node to the model's.
    ids: HashMap<u32, u32>,
    /// Between bones that belong together in both files: how long that is in the
    /// animation's, in the model's, and how much that differs.
    short: f64,
    long: f64,
    off: f64,
}

impl Pairs {
    fn new(clip: &[Bone], model: &[Bone]) -> Self {
        let mut exact: HashMap<&str, u32> = HashMap::new();
        let mut loose: HashMap<String, u32> = HashMap::new();
        fn named(bones: &[Bone]) -> impl Iterator<Item = (u32, &Bone)> {
            (0..).zip(bones).filter(|(_, bone)| !bone.name.is_empty())
        }
        for (id, bone) in named(model) {
            exact.entry(&bone.name).or_insert(id);
            loose.entry(bare(&bone.name)).or_insert(id);
        }
        let mut taken = HashSet::new();
        let mut ids: HashMap<u32, u32> = HashMap::new();
        for pass in [true, false] {
            for (id, bone) in named(clip) {
                let partner = if pass {
                    exact.get(&*bone.name)
                } else {
                    loose.get(&bare(&bone.name))
                };
                if let Some(&partner) = partner
                    && !ids.contains_key(&id)
                    && taken.insert(partner)
                {
                    ids.insert(id, partner);
                }
            }
        }

        let theirs: HashSet<u32> = ids.values().copied().collect();
        let above = |bones: &[Bone], id: u32, counts: &dyn Fn(u32) -> bool| {
            let mut next = bones[id as usize].parent;
            while let Some(id) = next {
                if counts(id) {
                    break;
                }
                next = bones[id as usize].parent;
            }
            next
        };
        let distance = |bones: &[Bone], a: u32, b: u32| {
            let (a, b) = (bones[a as usize].at, bones[b as usize].at);
            let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            d.iter().map(|v| v * v).sum::<f64>().sqrt()
        };
        let (mut short, mut long, mut off) = (0.0, 0.0, 0.0);
        for (&a, &b) in &ids {
            let above_a = above(clip, a, &|id| ids.contains_key(&id));
            let above_b = above(model, b, &|id| theirs.contains(&id));
            if let (Some(x), Some(y)) = (above_a, above_b)
                && ids[&x] == y
            {
                let (one, other) = (distance(clip, a, x), distance(model, b, y));
                short += one;
                long += other;
                off += (one - other).abs();
            }
        }
        Self {
            ids,
            short,
            long,
            off,
        }
    }

    fn same_build(&self) -> bool {
        self.off <= self.short * 0.02
    }
}

/// Converts the model of one file, with the given animations and no others.
pub fn merge(model: &Source, picks: &[Pick]) -> Result<Model, Error> {
    Converter::new(&model.scene, model.folder.as_deref(), &model.files).run(Some((model, picks)))
}

/// The same without the body: the bones of a file, and animations for them. For use on
/// other models with these bones.
pub fn animations(bones: &Source, picks: &[Pick]) -> Result<Model, Error> {
    let mut converter = Converter::new(&bones.scene, None, &bones.files);
    converter.bodiless = true;
    converter.run(Some((bones, picks)))
}

fn list(file: &str, scene: &ufbx::Scene) -> Vec<Clip> {
    let mut clips: Vec<Clip> = scene
        .anim_stacks
        .iter()
        .map(|stack| {
            let (seconds, moves) = animation::extent(scene, stack);
            Clip {
                name: stack.element.name.to_string(),
                title: match telling(&stack.element.name) {
                    Some(name) => name,
                    // The file is named after what moves in it.
                    None if !moves && !stack.element.name.is_empty() => &stack.element.name,
                    None => file,
                }
                .to_string(),
                seconds,
                moves,
            }
        })
        .collect();
    // The clips that move come first, so that they get the plain name of the file.
    let mut order: Vec<usize> = (0..clips.len()).collect();
    order.sort_by_key(|&i| !clips[i].moves);
    let mut taken = HashSet::new();
    for i in order {
        clips[i].title = unique(&clips[i].title, &mut taken);
    }
    clips
}

/// Adds a number to a name if there is one like it.
pub(crate) fn unique(name: &str, taken: &mut HashSet<String>) -> String {
    let mut result = name.to_string();
    let mut number = 2;
    while !taken.insert(result.clone()) {
        result = format!("{name} {number}");
        number += 1;
    }
    result
}

/// The part of a clip's name that says something: `Run` of `Armature|Run|Layer0`.
fn telling(name: &str) -> Option<&str> {
    name.split('|').map(str::trim).rev().find(|part| {
        let part = part.to_lowercase();
        let numbered = |start: &str| {
            part.strip_prefix(start)
                .is_some_and(|rest| rest.trim().chars().all(|c| c.is_ascii_digit()))
        };
        let empty = [
            "",
            "mixamo.com",
            "default take",
            "unreal take",
            "(internal)",
            "scene",
        ];
        !empty.contains(&&*part)
            && !["take", "layer", "baselayer", "animlayer", "animstack"]
                .iter()
                .any(|start| numbered(start))
            // What Blender puts first is the name of the skeleton.
            && !(name.contains('|') && name.trim_start().to_lowercase().starts_with(&part))
    })
}

/// A bone's name without what only says where it is from: `mixamorig1:Hips` is `hips`.
fn bare(name: &str) -> String {
    let name = name
        .rsplit([':', '|'])
        .next()
        .unwrap_or(name)
        .to_lowercase();
    if let Some(rest) = name.strip_prefix("mixamorig") {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        if let Some(rest) = rest.strip_prefix('_') {
            return rest.to_string();
        }
    }
    name
}

/// What has to happen to an animation's bone to fit the model's.
pub(crate) struct Partner {
    /// The model's node.
    pub node: u32,
    /// From the space the bone is in to that of the model's, where they aren't the same.
    pub shift: Option<ufbx::Matrix>,
    /// Whether no bone above it is part of both.
    pub top: bool,
}

/// Which bones of two files are the same.
pub(crate) struct Pairing {
    /// By the node of the animation.
    pub bones: HashMap<u32, Partner>,
    pub same_build: bool,
    /// How high the model's hips are, compared to those the animation was made for.
    pub scale: f64,
}

impl Pairing {
    pub fn new(clip: &ufbx::Scene, model: &ufbx::Scene) -> Self {
        let pairs = Pairs::new(&bones(clip), &bones(model));
        let same_build = pairs.same_build();
        let Pairs {
            ids, short, long, ..
        } = pairs;

        let theirs: HashSet<u32> = ids.values().copied().collect();
        let mut bones = HashMap::new();
        for (&id, &partner) in &ids {
            let (a, b) = (&clip.nodes[id as usize], &model.nodes[partner as usize]);
            let above_a = above(a, |id| ids.contains_key(&id));
            let above_b = above(b, |id| theirs.contains(&id));
            let paired = match (above_a, above_b) {
                (Some(x), Some(y)) => ids[&x.element.typed_id] == y.element.typed_id,
                (None, None) => true,
                _ => false,
            };
            // Where both hang on the same bone directly, there is nothing to shift.
            let shift = if paired {
                let from = space(a, above_a);
                let to = space(b, above_b);
                let shift = ufbx::matrix_mul(&ufbx::matrix_invert(&to), &from);
                (!is_nothing(&shift)).then_some(shift)
            } else {
                None
            };
            bones.insert(
                id,
                Partner {
                    node: partner,
                    shift,
                    top: above_a.is_none(),
                },
            );
        }
        // Bones that stretch without their children have a node of their own for that.
        for (&id, &partner) in &ids {
            let helper = |node: &ufbx::Node| Some(node.scale_helper.as_ref()?.element.typed_id);
            if let Some(from) = helper(&clip.nodes[id as usize])
                && let Some(node) = helper(&model.nodes[partner as usize])
            {
                let partner = Partner {
                    node,
                    shift: None,
                    top: false,
                };
                bones.insert(from, partner);
            }
        }
        Self {
            bones,
            same_build,
            scale: stride(clip, model, &ids).unwrap_or(if short > 1e-6 && long > 1e-6 {
                long / short
            } else {
                1.0
            }),
        }
    }
}

/// How much higher the hips of the model are over its feet than in the animation's file.
fn stride(clip: &ufbx::Scene, model: &ufbx::Scene, ids: &HashMap<u32, u32>) -> Option<f64> {
    let height = |node: &ufbx::Node| node.node_to_world.m13;
    let (&foot, &foot_there) = ids.iter().min_by(|a, b| {
        let of = |id: &u32| height(&model.nodes[*id as usize]);
        // Several may be on the ground, and any run should pick the same.
        of(a.1).total_cmp(&of(b.1)).then(a.1.cmp(b.1))
    })?;
    // From the foot up to the hips, along the bones and straight.
    let leg = |foot: &ufbx::Node, counts: &dyn Fn(u32) -> bool| {
        let (mut length, mut top) = (0.0, foot);
        while let Some(next) = above(top, counts) {
            length += distance(top, next);
            top = next;
        }
        (length, height(top) - height(foot))
    };
    let theirs: HashSet<u32> = ids.values().copied().collect();
    let (short, low) = leg(&clip.nodes[foot as usize], &|id| ids.contains_key(&id));
    let (long, high) = leg(&model.nodes[foot_there as usize], &|id| {
        theirs.contains(&id)
    });
    if short < 1e-6 || long < 1e-6 {
        return None;
    }
    // A file without a model may have any pose in it, in which only the lengths are true.
    let standing = (low / short - high / long).abs() < 0.15 && low > 0.0 && high > 0.0;
    Some(if standing { high / low } else { long / short })
}

/// The nearest node above that counts.
fn above(node: &ufbx::Node, counts: impl Fn(u32) -> bool) -> Option<&ufbx::Node> {
    let mut next = node.parent.as_deref();
    while let Some(node) = next {
        if counts(node.element.typed_id) {
            return Some(node);
        }
        next = node.parent.as_deref();
    }
    None
}

fn distance(a: &ufbx::Node, b: &ufbx::Node) -> f64 {
    let (a, b) = (&a.node_to_world, &b.node_to_world);
    let d = [a.m03 - b.m03, a.m13 - b.m13, a.m23 - b.m23];
    d.iter().map(|v| v * v).sum::<f64>().sqrt()
}

/// Where the parent of a node is, seen from a node further up, or from the world.
fn space(node: &ufbx::Node, from: Option<&ufbx::Node>) -> ufbx::Matrix {
    let mut result = ufbx::Matrix {
        m00: 1.0,
        m11: 1.0,
        m22: 1.0,
        ..Default::default()
    };
    let mut next = node.parent.as_deref();
    while let Some(parent) = next {
        if from.is_some_and(|from| from.element.typed_id == parent.element.typed_id) {
            break;
        }
        result = ufbx::matrix_mul(&parent.node_to_parent, &result);
        next = parent.parent.as_deref();
    }
    result
}

fn is_nothing(m: &ufbx::Matrix) -> bool {
    let off = |v: f64, plain: f64| (v - plain).abs() < 1e-6;
    let straight = [m.m00, m.m11, m.m22].iter().all(|&v| off(v, 1.0));
    let rest = [
        m.m01, m.m02, m.m10, m.m12, m.m20, m.m21, m.m03, m.m13, m.m23,
    ];
    straight && rest.iter().all(|&v| off(v, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_names_that_say_something() {
        assert_eq!(telling("wiggle"), Some("wiggle"));
        assert_eq!(telling("Skeleton|Spin"), Some("Spin"));
        assert_eq!(telling("Armature|Run|Layer0"), Some("Run"));
        for name in ["mixamo.com", "Take 001", "", "Armature|mixamo.com|Layer0"] {
            assert_eq!(telling(name), None, "{name}");
        }
    }

    #[test]
    fn bone_names_without_their_origin() {
        for name in [
            "mixamorig:Hips",
            "mixamorig1:Hips",
            "mixamorig_Hips",
            "hips",
        ] {
            assert_eq!(bare(name), "hips");
        }
    }
}
