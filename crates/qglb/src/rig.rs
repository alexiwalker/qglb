//! Playing a clip on a model with a different rig.
//!
//! Files can only be linked by the names of their bones, so [`pair`] first pairs those
//! up. Names have to agree in what they say, the bones have to be connected in the same
//! way, and enough of them have to be there in both rigs. When that isn't so it says why,
//! and the clip isn't offered. Whether the result looks sensible is not its business: a
//! dog with the bones of a person gets to walk like one.
//!
//! [`bake`] then carries the motion over. How far each bone of the clip's rig has turned
//! from its rest pose is applied to the rest pose of the model's bone. The model keeps
//! the lengths of its own bones; only its hips are moved, by as much as its legs are longer.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

use bevy::{
    animation::{AnimationTargetId, animated_field, animation_curves::AnimatableCurve},
    curve::{SampleAutoCurve, interval},
    math::Affine3A,
    prelude::{AnimationClip, Quat, Transform, Vec3},
};

use crate::library::{is_helper, read_document};

/// Samples per second of a clip that was carried over.
const RATE: f32 = 60.0;
const MAX_SAMPLES: usize = 20_000;

pub struct Bone {
    /// Its place in the file.
    node: usize,
    pub id: AnimationTargetId,
    parent: Option<usize>,
    /// Whether the mesh hangs on it, rather than it being a mere node.
    pub joint: bool,
    pub name: String,
    key: Key,
    rest: Transform,
    /// The rest pose in the space of the file.
    place: Vec3,
    turn: Quat,
}

/// All named nodes of a file, parents before their children.
#[derive(Default)]
pub struct Rig {
    pub bones: Vec<Bone>,
    pub joints: usize,
    /// The bones that make up a body, if it looks like one.
    parts: HashMap<(Side, Part), usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Side {
    Middle,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Part {
    Hips,
    /// The topmost bone of the back, which carries the arms.
    Chest,
    Neck,
    Head,
    Shoulder,
    UpperArm,
    Forearm,
    Hand,
    Thigh,
    Shin,
    Foot,
    Toes,
}

/// What a name says, without the habits of the program that wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    side: Side,
    word: String,
}

impl Key {
    fn new(name: &str) -> Self {
        // `mixamorig:Hips` and `mixamorig_Hips` are both the hips.
        let name = name.rsplit([':', '|']).next().unwrap_or(name);
        let lower = name.to_ascii_lowercase();
        let mut start = 0;
        for prefix in ["mixamorig", "bip001", "bip01", "def-", "org-", "b_"] {
            if let Some(rest) = lower.strip_prefix(prefix) {
                start = name.len() - rest.len();
                break;
            }
        }
        // Mixamo numbers its rigs: `mixamorig1_Hips`.
        if start > 0 && lower.starts_with("mixamorig") {
            start += lower[start..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
        }
        let mut words: Vec<String> = Vec::new();
        for piece in name[start..].split(|c: char| !c.is_alphanumeric()) {
            // `LeftUpLeg` is three words.
            let mut word = String::new();
            let mut small = false;
            for c in piece.chars() {
                if c.is_uppercase() && small {
                    words.push(std::mem::take(&mut word));
                }
                small = c.is_lowercase();
                word.extend(c.to_lowercase());
            }
            if !word.is_empty() {
                words.push(word);
            }
        }
        let mut side = Side::Middle;
        words.retain(|word| {
            let this = match word.as_str() {
                "l" | "left" => Side::Left,
                "r" | "right" => Side::Right,
                _ => return true,
            };
            side = this;
            false
        });
        Self {
            side,
            word: words.concat(),
        }
    }

    /// Names like `Bone.004` are given out by number and mean nothing in another file.
    fn is_telling(&self) -> bool {
        let word = self.word.trim_end_matches(|c: char| c.is_ascii_digit());
        !matches!(
            word,
            "" | "bone" | "joint" | "node" | "gltfnode" | "object" | "null"
        )
    }

    fn part(&self) -> Option<Part> {
        Some(match (self.side, self.word.as_str()) {
            (Side::Middle, "hips" | "hip" | "pelvis") => Part::Hips,
            (Side::Middle, "neck" | "neck1" | "neck01") => Part::Neck,
            (Side::Middle, "head") => Part::Head,
            (Side::Middle, _) => return None,
            (_, "shoulder" | "clavicle" | "collarbone" | "collar") => Part::Shoulder,
            (_, "arm" | "upperarm" | "uparm") => Part::UpperArm,
            (_, "forearm" | "lowerarm" | "lowarm") => Part::Forearm,
            (_, "hand") => Part::Hand,
            (_, "thigh" | "upleg" | "upperleg" | "leg1" | "leg01") => Part::Thigh,
            (_, "leg" | "shin" | "calf" | "lowerleg" | "lowleg" | "leg2" | "leg02") => Part::Shin,
            (_, "foot" | "foot1" | "foot01") => Part::Foot,
            (_, "toe" | "toes" | "toebase" | "ball" | "foot2" | "foot02") => Part::Toes,
            _ => return None,
        })
    }
}

const SIDES: [Side; 2] = [Side::Left, Side::Right];
/// The limbs, from the body outwards.
const ARM: [Part; 4] = [Part::Shoulder, Part::UpperArm, Part::Forearm, Part::Hand];
const LEG: [Part; 4] = [Part::Thigh, Part::Shin, Part::Foot, Part::Toes];

impl Rig {
    pub fn read(doc: &gltf::Document) -> Self {
        let skinned: Vec<bool> = {
            let mut skinned = vec![false; doc.nodes().len()];
            for joint in doc.skins().flat_map(|skin| skin.joints()) {
                skinned[joint.index()] = true;
            }
            skinned
        };
        // A file with nothing but animations may have no skin.
        let bare = !skinned.contains(&true);
        let mut rig = Self::default();
        if bare && doc.animations().len() == 0 {
            return rig;
        }

        fn visit(
            node: &gltf::Node,
            names: &mut Vec<String>,
            parent: Option<usize>,
            above: Affine3A,
            joint: &dyn Fn(&gltf::Node) -> bool,
            rig: &mut Rig,
        ) {
            let name = node
                .name()
                .map_or_else(|| format!("GltfNode{}", node.index()), str::to_string);
            if is_helper(&name) {
                return;
            }
            let (translation, rotation, scale) = node.transform().decomposed();
            let rest = Transform {
                translation: translation.into(),
                rotation: Quat::from_array(rotation).normalize(),
                scale: scale.into(),
            };
            let place = above * rest.compute_affine();
            let key = Key::new(&name);
            names.push(name.clone());
            let index = rig.bones.len();
            rig.bones.push(Bone {
                node: node.index(),
                id: AnimationTargetId::from_iter(names.iter()),
                parent,
                joint: joint(node),
                name,
                key,
                rest,
                place: place.translation.into(),
                turn: rotation_of(place),
            });
            for child in node.children() {
                visit(&child, names, Some(index), place, joint, rig);
            }
            names.pop();
        }
        let joint = |node: &gltf::Node| skinned[node.index()] || (bare && node.mesh().is_none());
        if let Some(scene) = doc.default_scene().or_else(|| doc.scenes().next()) {
            for node in scene.nodes() {
                visit(
                    &node,
                    &mut Vec::new(),
                    None,
                    Affine3A::IDENTITY,
                    &joint,
                    &mut rig,
                );
            }
        }
        rig.joints = rig.bones.iter().filter(|bone| bone.joint).count();
        rig.drop_numbers();
        rig.find_parts();
        rig
    }

    /// Some exporters end every name with a running number: `b_Hip_01`, `b_Spine01_02`.
    fn drop_numbers(&mut self) {
        fn split(name: &str) -> Option<(&str, u32)> {
            let (name, number) = name.rsplit_once('_')?;
            Some((name, number.parse().ok()?))
        }
        let numbers: HashSet<u32> = self
            .bones
            .iter()
            .filter(|bone| bone.joint)
            .filter_map(|bone| Some(split(&bone.name)?.1))
            .collect();
        if self.joints >= 4 && numbers.len() * 10 >= self.joints * 9 {
            for bone in &mut self.bones {
                if let Some((name, _)) = split(&bone.name) {
                    bone.key = Key::new(name);
                }
            }
        }
    }

    /// What most joints' names start with, such as `mixamorig:`.
    pub fn prefix(&self) -> &str {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for bone in self.bones.iter().filter(|bone| bone.joint) {
            if let Some(at) = bone.name.find([':', '_']) {
                *counts.entry(&bone.name[..=at]).or_default() += 1;
            }
        }
        counts
            .into_iter()
            .find(|(_, count)| self.joints > 3 && count * 10 > self.joints * 6)
            .map_or("", |(prefix, _)| prefix)
    }

    fn is_below(&self, bone: usize, above: usize) -> bool {
        std::iter::successors(self.bones[bone].parent, |&b| self.bones[b].parent)
            .any(|b| b == above)
    }

    /// Finds the parts of the body by name, and drops those that hang in the wrong place.
    fn find_parts(&mut self) {
        let mut found: HashMap<(Side, Part), usize> = HashMap::new();
        for (i, bone) in self.bones.iter().enumerate() {
            if bone.joint
                && let Some(part) = bone.key.part()
            {
                found.entry((bone.key.side, part)).or_insert(i);
            }
        }
        let Some(&hips) = found.get(&(Side::Middle, Part::Hips)) else {
            return;
        };
        self.parts.insert((Side::Middle, Part::Hips), hips);
        for side in SIDES {
            for limb in [ARM, LEG] {
                let mut above = hips;
                for part in limb {
                    if let Some(&bone) = found.get(&(side, part))
                        && self.is_below(bone, above)
                    {
                        self.parts.insert((side, part), bone);
                        above = bone;
                    }
                }
            }
        }
        let mut above = hips;
        for part in [Part::Neck, Part::Head] {
            if let Some(&bone) = found.get(&(Side::Middle, part))
                && self.is_below(bone, above)
            {
                self.parts.insert((Side::Middle, part), bone);
                above = bone;
            }
        }
        if let Some(&chest) = self.back().last() {
            self.parts.insert((Side::Middle, Part::Chest), chest);
        }
    }

    fn part(&self, side: Side, part: Part) -> Option<usize> {
        self.parts.get(&(side, part)).copied()
    }

    /// The bones between the hips and the neck, from the bottom up.
    fn back(&self) -> Vec<usize> {
        let (Some(hips), Some(top)) = (
            self.part(Side::Middle, Part::Hips),
            self.part(Side::Middle, Part::Neck)
                .or_else(|| self.part(Side::Middle, Part::Head)),
        ) else {
            return Vec::new();
        };
        let mut back: Vec<usize> =
            std::iter::successors(self.bones[top].parent, |&b| self.bones[b].parent)
                .take_while(|&b| b != hips)
                .collect();
        back.reverse();
        back
    }

    /// Which way the body faces.
    fn front(&self) -> Option<Vec3> {
        let place = |side| self.part(side, Part::Thigh).map(|b| self.bones[b].place);
        let across = place(Side::Left)? - place(Side::Right)?;
        across.cross(Vec3::Y).with_y(0.0).try_normalize()
    }
}

fn rotation_of(place: Affine3A) -> Quat {
    place.to_scale_rotation_translation().1.normalize()
}

/// How to carry clips from one rig over to another.
#[derive(Clone, Debug)]
pub struct Pairing {
    /// A bone of the model and the one of the clip's rig that it follows.
    pub pairs: Vec<(usize, usize)>,
    /// Turns the clip's rig to face the way the model does.
    facing: Quat,
    /// Whether nearly every bone was paired by its own name.
    pub sure: bool,
    /// How many of the bones that matter are paired, out of how many.
    pub count: (usize, usize),
    /// Why there is no point in playing a clip across, if there isn't.
    pub problem: Option<String>,
}

/// Pairs the bones of a clip's rig with those of a model.
pub fn pair(clip: &Rig, model: &Rig) -> Pairing {
    // The clip's bone for each of the model's, by name.
    let mut named: HashMap<&Key, usize> = HashMap::new();
    for joint in [true, false] {
        for (i, bone) in clip.bones.iter().enumerate() {
            if bone.joint == joint && bone.key.is_telling() {
                named.entry(&bone.key).or_insert(i);
            }
        }
    }
    let mut from: Vec<Option<usize>> = vec![None; model.bones.len()];
    let mut taken = HashSet::new();
    for joint in [true, false] {
        for (i, bone) in model.bones.iter().enumerate() {
            if bone.joint == joint
                && let Some(&source) = named.get(&bone.key)
                && (bone.joint || clip.bones[source].joint)
                && taken.insert(source)
            {
                from[i] = Some(source);
            }
        }
    }
    // The same name in another place is a different bone. The next one up that is paired
    // has to be above it in both rigs.
    for i in 0..from.len() {
        let Some(source) = from[i] else { continue };
        let above = std::iter::successors(model.bones[i].parent, |&b| model.bones[b].parent)
            .find_map(|b| from[b]);
        if above.is_some_and(|above| !clip.is_below(source, above)) {
            from[i] = None;
        }
    }

    // Mostly the same rig if nearly all of the joints of either are in the other.
    let same = (0..from.len())
        .filter(|&i| from[i].is_some_and(|s| clip.bones[s].joint) && model.bones[i].joint)
        .count();
    let mut sure = same >= 4 && same * 10 >= clip.joints.min(model.joints) * 9;

    let mut facing = Quat::IDENTITY;
    let mut count = (same, clip.joints.max(model.joints));
    let hips = |rig: &Rig| rig.part(Side::Middle, Part::Hips).is_some();
    let bodies = hips(clip) && hips(model);
    if bodies {
        // Two bodies: go by their parts, which may have other names.
        let mut both = 0;
        for (&(side, part), &source) in &clip.parts {
            if let Some(bone) = model.part(side, part) {
                from[bone] = Some(source);
                both += 1;
            }
        }
        count = (both, clip.parts.len() + model.parts.len() - both);
        sure &= both * 10 >= count.1 * 8;

        let (a, b) = (clip.back(), model.back());
        if !a.is_empty() && (a.len() != b.len() || b.iter().any(|&bone| from[bone].is_none())) {
            for (i, &bone) in b.iter().enumerate() {
                // The top of the back follows the top, and so on down.
                let place = (i + 1) as f32 / b.len() as f32 * a.len() as f32;
                from[bone] = Some(a[(place.round() as usize).max(1) - 1]);
            }
        }
        if let (Some(a), Some(b)) = (clip.front(), model.front()) {
            facing = Quat::from_rotation_arc(a, b);
        }
    }

    let (both, all) = count;
    let problem = if model.joints == 0 {
        Some("the model has no skeleton".into())
    } else if clip.joints == 0 {
        Some("the animation isn't for a skeleton".into())
    } else if both == 0 {
        Some("no bones in common".into())
    } else if !sure && (both < 4 || both * 10 < all * 6) {
        let main = if bodies { "main " } else { "" };
        Some(format!("only {both} of {all} {main}bones in common"))
    } else {
        None
    };
    Pairing {
        pairs: listed(&from),
        facing,
        sure: sure && problem.is_none(),
        count,
        problem,
    }
}

fn listed(from: &[Option<usize>]) -> Vec<(usize, usize)> {
    from.iter()
        .enumerate()
        .filter_map(|(i, source)| Some((i, (*source)?)))
        .collect()
}

impl Pairing {
    /// Makes a bone of the model follow another one of the clip's, or none.
    pub fn set(&mut self, bone: usize, source: Option<usize>) {
        self.pairs.retain(|pair| pair.0 != bone);
        self.pairs.extend(source.map(|source| (bone, source)));
        // By hand is good enough.
        self.problem = None;
    }

    /// The same from the other end: which bone of the model is to follow `source`.
    pub fn set_follower(&mut self, source: usize, bone: Option<usize>) {
        self.pairs.retain(|pair| pair.1 != source);
        if let Some(bone) = bone {
            self.set(bone, Some(source));
        }
        self.problem = None;
    }

    pub fn follower(&self, source: usize) -> Option<usize> {
        self.pairs.iter().find(|p| p.1 == source).map(|p| p.0)
    }
}

/// How two rigs are related, going by what [`pair`] found.
#[derive(Clone, Debug, PartialEq)]
pub enum Relation {
    Same,
    /// One was probably made from the other, or both from a third.
    Family {
        /// Joints that only the second has, and that only the first has.
        more: usize,
        fewer: usize,
        /// Whether those only hang on the ends, rather than sit between shared bones.
        ends: bool,
    },
    /// Alike enough to share clips.
    Similar {
        both: usize,
        all: usize,
    },
    Unrelated,
}

pub fn relate(first: &Rig, second: &Rig, pairing: &Pairing) -> Relation {
    if pairing.problem.is_some() {
        return Relation::Unrelated;
    }
    // `second` plays the part of the clip's rig.
    let paired: Vec<_> = pairing
        .pairs
        .iter()
        .filter(|(a, b)| first.bones[*a].joint && second.bones[*b].joint)
        .collect();
    let named = paired
        .iter()
        .filter(|(a, b)| first.bones[*a].key == second.bones[*b].key)
        .count();
    // The body in the same words, whatever else hangs on it.
    let core = {
        let shared: Vec<_> = first
            .parts
            .iter()
            .filter_map(|(part, &a)| Some((a, *second.parts.get(part)?)))
            .collect();
        let least = first.parts.len().min(second.parts.len());
        shared.len() >= 6
            && shared.len() * 10 >= least * 9
            && shared
                .iter()
                .all(|&(a, b)| first.bones[a].key == second.bones[b].key)
    };
    if !pairing.sure && !core {
        let (both, all) = pairing.count;
        return Relation::Similar { both, all };
    }
    let extra = |rig: &Rig, used: HashSet<usize>| {
        let extra: Vec<usize> = (0..rig.bones.len())
            .filter(|i| rig.bones[*i].joint && !used.contains(i))
            .collect();
        let between = used
            .iter()
            .filter(|&&bone| {
                std::iter::successors(rig.bones[bone].parent, |&b| rig.bones[b].parent)
                    // A root above the whole of it doesn't count.
                    .take_while(|&b| rig.bones[b].joint)
                    .any(|b| !used.contains(&b) && used.iter().any(|&other| rig.is_below(b, other)))
            })
            .count();
        (extra.len(), between == 0)
    };
    let (fewer, ends_a) = extra(first, paired.iter().map(|p| p.0).collect());
    let (more, ends_b) = extra(second, paired.iter().map(|p| p.1).collect());
    if more == 0 && fewer == 0 && named == paired.len() {
        return Relation::Same;
    }
    Relation::Family {
        more,
        fewer,
        ends: ends_a && ends_b,
    }
}

/// A bone in one or more of the rigs that are compared.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Its number in each rig.
    pub cells: Vec<Option<usize>>,
    pub depth: usize,
    pub has_children: bool,
    /// Whether it isn't a joint in every one of them.
    pub odd: bool,
    pub is_hand: bool,
}

/// Lays the rigs over each other, as one tree. `partner(a, bone, b)` is the bone of rig
/// `b` that goes with one of rig `a`.
pub fn table(rigs: &[&Rig], partner: &dyn Fn(usize, usize, usize) -> Option<usize>) -> Vec<Row> {
    struct Work<'a> {
        rigs: &'a [&'a Rig],
        below: Vec<HashMap<Option<usize>, Vec<usize>>>,
        partner: &'a dyn Fn(usize, usize, usize) -> Option<usize>,
        seen: Vec<HashSet<usize>>,
        rows: Vec<Row>,
    }
    impl Work<'_> {
        fn add(&mut self, rig: usize, bone: usize, depth: usize) {
            let cells: Vec<_> = (0..self.rigs.len())
                .map(|other| {
                    if other == rig {
                        return Some(bone);
                    }
                    (self.partner)(rig, bone, other)
                        // One bone may stand for two of the first rig, but not turn up again.
                        .filter(|found| rig == 0 || !self.seen[other].contains(found))
                })
                .collect();
            let rigs = self.rigs;
            let bones: Vec<Option<&Bone>> = rigs
                .iter()
                .zip(&cells)
                .map(|(rig, cell)| cell.map(|i| &rig.bones[i]))
                .collect();
            let row = self.rows.len();
            self.rows.push(Row {
                depth,
                has_children: false,
                odd: bones.iter().any(|b| b.is_none_or(|b| !b.joint)),
                is_hand: bones
                    .iter()
                    .flatten()
                    .any(|bone| bone.key.part() == Some(Part::Hand)),
                cells: cells.clone(),
            });
            for (rig, cell) in cells.iter().enumerate() {
                self.seen[rig].extend(cell);
            }
            for (rig, cell) in cells.iter().enumerate() {
                let Some(cell) = cell else { continue };
                for child in self.below[rig]
                    .get(&Some(*cell))
                    .cloned()
                    .unwrap_or_default()
                {
                    if !self.seen[rig].contains(&child) {
                        self.rows[row].has_children = true;
                        self.add(rig, child, depth + 1);
                    }
                }
            }
        }
    }

    let mut below = Vec::new();
    for rig in rigs {
        let mut map: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        for (i, bone) in rig.bones.iter().enumerate().filter(|(_, bone)| bone.joint) {
            let parent = bone.parent.filter(|&parent| rig.bones[parent].joint);
            map.entry(parent).or_default().push(i);
        }
        below.push(map);
    }
    let tops: Vec<Vec<usize>> = below
        .iter()
        .map(|map| map.get(&None).cloned().unwrap_or_default())
        .collect();
    let mut work = Work {
        rigs,
        below,
        partner,
        seen: vec![HashSet::new(); rigs.len()],
        rows: Vec::new(),
    };
    for (rig, tops) in tops.into_iter().enumerate() {
        for top in tops {
            if !work.seen[rig].contains(&top) {
                work.add(rig, top, 0);
            }
        }
    }
    work.rows
}

/// One curve of the clip.
struct Channel {
    bone: usize,
    times: Vec<f32>,
    values: Values,
    interpolation: gltf::animation::Interpolation,
}

enum Values {
    Move(Vec<Vec3>),
    Turn(Vec<Quat>),
    Scale(Vec<Vec3>),
}

impl Channel {
    fn apply(&self, t: f32, to: &mut Transform) {
        use gltf::animation::Interpolation::*;
        let last = self.times.len() - 1;
        let next = self.times.partition_point(|&time| time <= t);
        let (a, b) = (next.saturating_sub(1), next.min(last));
        let span = self.times[b] - self.times[a];
        let part = if span > 0.0 && self.interpolation != Step {
            ((t - self.times[a]) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cubic = self.interpolation == CubicSpline;
        // Cubic curves keep a tangent on either side of each value.
        let mix = |v: &[Vec3]| {
            if cubic {
                hermite(
                    v[a * 3 + 1],
                    v[a * 3 + 2] * span,
                    v[b * 3 + 1],
                    v[b * 3] * span,
                    part,
                )
            } else {
                v[a].lerp(v[b], part)
            }
        };
        match &self.values {
            Values::Move(v) => to.translation = mix(v),
            Values::Scale(v) => to.scale = mix(v),
            Values::Turn(v) if cubic => {
                let (p, m) = (v[a * 3 + 1], v[a * 3 + 2] * span);
                let (q, n) = (v[b * 3 + 1], v[b * 3] * span);
                to.rotation = hermite(p, m, q, n, part).normalize();
            }
            Values::Turn(v) => to.rotation = v[a].slerp(v[b], part),
        }
    }

    fn is_sound(&self) -> bool {
        let count = match &self.values {
            Values::Move(v) | Values::Scale(v) => v.len(),
            Values::Turn(v) => v.len(),
        };
        let cubic = self.interpolation == gltf::animation::Interpolation::CubicSpline;
        !self.times.is_empty() && count == self.times.len() * if cubic { 3 } else { 1 }
    }
}

fn hermite<T>(p: T, m: T, q: T, n: T, t: f32) -> T
where
    T: std::ops::Mul<f32, Output = T> + std::ops::Add<Output = T>,
{
    let (t2, t3) = (t * t, t * t * t);
    p * (2.0 * t3 - 3.0 * t2 + 1.0)
        + m * (t3 - 2.0 * t2 + t)
        + q * (3.0 * t2 - 2.0 * t3)
        + n * (t3 - t2)
}

/// The place and turn of every bone at one moment.
fn pose(rig: &Rig, local: &[Transform]) -> Vec<Affine3A> {
    let mut out: Vec<Affine3A> = Vec::with_capacity(local.len());
    for (bone, local) in rig.bones.iter().zip(local) {
        let above = bone.parent.map_or(Affine3A::IDENTITY, |parent| out[parent]);
        out.push(above * local.compute_affine());
    }
    out
}

/// Which clip to carry over, between which rigs.
#[derive(Clone)]
pub struct Adaptation {
    pub clip: Arc<crate::library::ModelFile>,
    pub model: Arc<crate::library::ModelFile>,
    pub pairing: Arc<Pairing>,
}

impl std::fmt::Debug for Adaptation {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:?} on {:?}", self.clip.path, self.model.path)
    }
}

impl Adaptation {
    pub fn bake(&self, index: usize) -> Option<AnimationClip> {
        bake(
            &self.clip.path,
            index,
            &self.clip.rig,
            &self.model.rig,
            &self.pairing,
        )
    }
}

fn channels(path: &Path, index: usize, rig: &Rig) -> Option<Vec<Channel>> {
    let (doc, buffers) = read_document(path)?;
    let bones: HashMap<usize, usize> = rig
        .bones
        .iter()
        .enumerate()
        .map(|(i, bone)| (bone.node, i))
        .collect();
    let animation = doc.animations().nth(index)?;
    let channels = animation.channels().filter_map(|channel| {
        use gltf::animation::util::ReadOutputs::*;
        let reader = channel.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
        let channel = Channel {
            bone: *bones.get(&channel.target().node().index())?,
            times: reader.read_inputs()?.collect(),
            values: match reader.read_outputs()? {
                Translations(v) => Values::Move(v.map(Vec3::from).collect()),
                Scales(v) => Values::Scale(v.map(Vec3::from).collect()),
                Rotations(v) => Values::Turn(v.into_f32().map(Quat::from_array).collect()),
                MorphTargetWeights(_) => return None,
            },
            interpolation: channel.sampler().interpolation(),
        };
        channel.is_sound().then_some(channel)
    });
    Some(channels.collect())
}

/// A clip in terms of the model's bones.
struct Motion {
    duration: f32,
    /// How each bone is turned, at even steps. Empty for those that stay at rest.
    turns: Vec<Vec<Quat>>,
    /// The bone that carries the body, and where it goes.
    carrier: Option<usize>,
    moves: Vec<Vec3>,
}

/// Makes a clip for the model out of one for another rig.
fn bake(
    path: &Path,
    index: usize,
    clip: &Rig,
    model: &Rig,
    pairing: &Pairing,
) -> Option<AnimationClip> {
    let motion = carry(path, index, clip, model, pairing)?;
    let mut out = AnimationClip::default();
    let span = interval(0.0, motion.duration).ok()?;
    for (bone, turns) in model.bones.iter().zip(motion.turns) {
        if let Ok(curve) = SampleAutoCurve::new(span, turns) {
            out.add_curve_to_target(
                bone.id,
                AnimatableCurve::new(animated_field!(Transform::rotation), curve),
            );
        }
    }
    if let Some(carrier) = motion.carrier
        && let Ok(curve) = SampleAutoCurve::new(span, motion.moves)
    {
        out.add_curve_to_target(
            model.bones[carrier].id,
            AnimatableCurve::new(animated_field!(Transform::translation), curve),
        );
    }
    out.set_duration(motion.duration);
    Some(out)
}

fn carry(path: &Path, index: usize, clip: &Rig, model: &Rig, pairing: &Pairing) -> Option<Motion> {
    let channels = channels(path, index, clip)?;
    let duration = channels
        .iter()
        .filter_map(|channel| channel.times.last().copied())
        .fold(0.0, f32::max);
    if channels.is_empty() || !duration.is_finite() {
        return None;
    }
    // A clip can be a single pose.
    let duration = duration.max(1.0 / RATE);
    let facing = pairing.facing;
    let mut from: Vec<Option<usize>> = vec![None; model.bones.len()];
    for &(bone, source) in &pairing.pairs {
        from[bone] = Some(source);
    }

    // The arms of one rig may rest stretched out and those of the other hang down. Turn
    // the model's limbs to where the clip's rest, so that the motion starts from there.
    let mut align = vec![Quat::IDENTITY; model.bones.len()];
    for side in SIDES {
        for limb in [
            [Part::UpperArm, Part::Forearm, Part::Hand],
            [Part::Thigh, Part::Shin, Part::Foot],
        ] {
            for ends in limb.windows(2) {
                let along = |rig: &Rig| {
                    let (a, b) = (rig.part(side, ends[0])?, rig.part(side, ends[1])?);
                    (rig.bones[b].place - rig.bones[a].place).try_normalize()
                };
                if let (Some(a), Some(b)) = (along(clip), along(model))
                    && let Some(bone) = model.part(side, ends[0])
                {
                    align[bone] = Quat::from_rotation_arc(b, facing * a);
                }
            }
        }
        // A hand goes on from the arm, and fingers from the hand.
        if let (Some(arm), Some(hand)) = (
            model.part(side, Part::Forearm),
            model.part(side, Part::Hand),
        ) {
            align[hand] = align[arm];
            for i in hand..model.bones.len() {
                if model.is_below(i, hand) {
                    align[i] = align[arm];
                }
            }
        }
    }
    // What to put behind the clip's turn, to get the model's.
    let behind: Vec<Quat> = (0..model.bones.len())
        .map(|i| {
            from[i].map_or(Quat::IDENTITY, |source| {
                (facing * clip.bones[source].turn).inverse() * align[i] * model.bones[i].turn
            })
        })
        .collect();

    // Whatever carries the body moves as well as turns, further if the legs are longer.
    let carrier = model
        .part(Side::Middle, Part::Hips)
        .filter(|&bone| from[bone].is_some())
        .or_else(|| {
            let moves = |source: usize| {
                channels
                    .iter()
                    .any(|c| c.bone == source && matches!(c.values, Values::Move(_)))
            };
            (0..from.len()).find(|&i| model.bones[i].joint && from[i].is_some_and(moves))
        });
    let length = |rig: &Rig, bone: fn(&(usize, usize)) -> usize| -> f32 {
        let is_leg = |i: usize| {
            [Part::Shin, Part::Foot]
                .iter()
                .any(|&part| SIDES.iter().any(|&side| rig.part(side, part) == Some(i)))
        };
        let legs = SIDES
            .iter()
            .all(|&side| rig.part(side, Part::Foot).is_some());
        pairing
            .pairs
            .iter()
            .map(bone)
            .filter(|&i| !legs || is_leg(i))
            .filter_map(|i| {
                let bone = &rig.bones[i];
                Some(bone.place.distance(rig.bones[bone.parent?].place))
            })
            .sum()
    };
    let (a, b) = (length(clip, |pair| pair.1), length(model, |pair| pair.0));
    let longer = if a > 1e-6 && b > 1e-6 { b / a } else { 1.0 };

    let samples = ((duration * RATE).ceil() as usize + 1).clamp(2, MAX_SAMPLES);
    let mut turns: Vec<Vec<Quat>> = vec![Vec::new(); model.bones.len()];
    let mut moves = Vec::with_capacity(samples);
    for sample in 0..samples {
        let t = duration * sample as f32 / (samples - 1) as f32;
        let mut local: Vec<Transform> = clip.bones.iter().map(|bone| bone.rest).collect();
        for channel in &channels {
            channel.apply(t, &mut local[channel.bone]);
        }
        let theirs = pose(clip, &local);

        let mut ours: Vec<Affine3A> = Vec::with_capacity(model.bones.len());
        for (i, bone) in model.bones.iter().enumerate() {
            let above = bone
                .parent
                .map_or(Affine3A::IDENTITY, |parent| ours[parent]);
            let mut local = bone.rest;
            if let Some(source) = from[i] {
                let turn = facing * rotation_of(theirs[source]) * behind[i];
                local.rotation = (rotation_of(above).inverse() * turn).normalize();
                turns[i].push(local.rotation);
                if carrier == Some(i) {
                    let moved = Vec3::from(theirs[source].translation) - clip.bones[source].place;
                    let place = bone.place + facing * moved * longer;
                    local.translation = above.inverse().transform_point3(place);
                    moves.push(local.translation);
                }
            }
            ours.push(above * local.compute_affine());
        }
    }

    Some(Motion {
        duration,
        turns,
        carrier,
        moves,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> (Side, String) {
        let key = Key::new(name);
        (key.side, key.word)
    }

    #[test]
    fn names_say_the_same_whoever_wrote_them() {
        assert_eq!(key("mixamorig:LeftToe_End"), key("mixamorig1_LeftToe_End"));
        assert_eq!(key("mixamorig:LeftUpLeg"), (Side::Left, "upleg".into()));
        assert_eq!(key("upper_arm.L"), key("upperarm.l"));
        assert_eq!(Key::new("lowerarm.r").part(), Some(Part::Forearm));
        assert!(!Key::new("Bone.004").is_telling());
        assert!(Key::new("mixamorig_Spine1").is_telling());
    }

    /// A rig out of `name parent x y z` lines, each place in the space of the file.
    fn rig(lines: &str) -> Rig {
        let bones: Vec<(&str, &str, Vec3)> = lines
            .lines()
            .filter_map(|line| {
                let words: Vec<_> = line.split_whitespace().collect();
                let [name, parent, x, y, z] = words[..] else {
                    return None;
                };
                let place = [x, y, z].map(|v| v.parse().unwrap());
                Some((name, parent, Vec3::from(place)))
            })
            .collect();
        let at = |name: &str| bones.iter().position(|bone| bone.0 == name);
        let nodes: Vec<_> = bones
            .iter()
            .map(|(name, parent, place)| {
                let below: Vec<_> = (0..bones.len()).filter(|&i| bones[i].1 == *name).collect();
                let from = at(parent).map_or(Vec3::ZERO, |i| bones[i].2);
                let mut node = serde_json::json!({
                    "name": name, "translation": (*place - from).to_array()
                });
                if !below.is_empty() {
                    node["children"] = below.into();
                }
                node
            })
            .collect();
        let json = serde_json::json!({
            "asset": {"version": "2.0"}, "scenes": [{"nodes": [0]}], "nodes": nodes,
            "skins": [{"joints": (0..bones.len()).collect::<Vec<_>>()}],
        });
        let json = serde_json::to_vec(&json).unwrap();
        Rig::read(
            &gltf::Gltf::from_slice_without_validation(&json)
                .unwrap()
                .document,
        )
    }

    const PERSON: &str = "Hips - 0 1 0\n Spine Hips 0 1.2 0\n Head Spine 0 1.6 0
        LeftArm Spine .2 1.5 0\n LeftForeArm LeftArm .5 1.5 0
        RightArm Spine -.2 1.5 0\n RightForeArm RightArm -.5 1.5 0
        LeftUpLeg Hips .1 .9 0\n LeftLeg LeftUpLeg .1 .5 0\n LeftFoot LeftLeg .1 .1 0
        RightUpLeg Hips -.1 .9 0\n RightLeg RightUpLeg -.1 .5 0\n RightFoot RightLeg -.1 .1 0";

    #[test]
    fn only_rigs_that_are_alike_are_paired() {
        let person = rig(PERSON);
        let renamed = rig(&PERSON
            .replace("Left", "mixamorig:Left")
            .replace("Right", "mixamorig:Right"));
        assert!(pair(&person, &renamed).sure);

        // The same body in the words of another program, with one bone more.
        let other = rig(
            "pelvis - 0 1 0\n spine_01 pelvis 0 1.1 0\n spine_02 spine_01 0 1.3 0
            head spine_02 0 1.6 0
            upperarm_l spine_02 .2 1.5 0\n lowerarm_l upperarm_l .3 1.2 0
            upperarm_r spine_02 -.2 1.5 0\n lowerarm_r upperarm_r -.3 1.2 0
            thigh_l pelvis .1 .9 0\n calf_l thigh_l .1 .5 0\n foot_l calf_l .1 .1 0
            thigh_r pelvis -.1 .9 0\n calf_r thigh_r -.1 .5 0\n foot_r calf_r -.1 .1 0",
        );
        let pairing = pair(&person, &other);
        assert!(!pairing.sure);
        assert_eq!(pairing.pairs.len(), other.bones.len());

        assert!(matches!(
            relate(&other, &person, &pairing),
            Relation::Similar { .. }
        ));

        // Human names on four legs will do.
        let dog = rig(
            "pelvis - 0 .6 -.5\n spine pelvis 0 .6 0\n head spine 0 .8 .6
            upperarm_l spine .1 .6 .5\n lowerarm_l upperarm_l .1 .3 .5
            upperarm_r spine -.1 .6 .5\n lowerarm_r upperarm_r -.1 .3 .5
            thigh_l pelvis .1 .5 -.5\n calf_l thigh_l .1 .3 -.5
            thigh_r pelvis -.1 .5 -.5\n calf_r thigh_r -.1 .3 -.5",
        );
        assert_eq!(pair(&person, &dog).problem, None);

        let ghost = rig("hips - 0 1 0\n spine hips 0 1.2 0\n head spine 0 1.6 0
            arm_l spine .2 1.5 0\n forearm_l arm_l .5 1.5 0
            arm_r spine -.2 1.5 0\n forearm_r arm_r -.5 1.5 0");
        assert_eq!(
            pair(&person, &ghost).problem.unwrap(),
            "only 7 of 13 main bones in common"
        );

        // Numbered names agree without meaning anything.
        let chain = |name: &str| {
            (0..8)
                .map(|i| format!("{name}{i} {name}{} 0 {i} 0\n", i - 1))
                .collect::<String>()
        };
        let (a, b) = (rig(&chain("Bone.00")), rig(&chain("Bone.00")));
        assert_eq!(pair(&a, &b).problem.unwrap(), "no bones in common");
        let tails = rig(&chain("tail"));
        assert_eq!(
            relate(&tails, &tails, &pair(&tails, &tails)),
            Relation::Same
        );

        // A number that every name ends with says nothing either.
        let numbered = rig("b_Hip_01 - 0 1 0\n b_Spine_02 b_Hip_01 0 2 0
            b_Neck_03 b_Spine_02 0 3 0\n b_Head_04 b_Neck_03 0 4 0");
        assert!(numbered.bones[2].key.part() == Some(Part::Neck));
    }

    #[test]
    fn grown_rigs_are_family() {
        let person = rig(PERSON);
        let more = "\n LeftToe_End LeftFoot .1 0 .1\n RightToe_End RightFoot -.1 0 .1";
        let grown = rig(&format!("{PERSON}{more}"));
        let pairing = pair(&grown, &person);
        let family = |more, fewer, ends| Relation::Family { more, fewer, ends };
        assert_eq!(relate(&person, &grown, &pairing), family(2, 0, true));

        // A joint in the middle of a leg.
        let split = rig(&PERSON.replace(
            "LeftLeg LeftUpLeg",
            "LeftKnee LeftUpLeg .1 .6 0\n LeftLeg LeftKnee",
        ));
        let between = relate(&person, &split, &pair(&split, &person));
        assert_eq!(between, family(1, 0, false));

        let back = pair(&person, &grown);
        let rows = table(&[&person, &grown], &|rig, bone, _| match rig {
            0 => pairing.pairs.iter().find(|p| p.0 == bone).map(|p| p.1),
            _ => back.pairs.iter().find(|p| p.0 == bone).map(|p| p.1),
        });
        assert_eq!(rows.len(), grown.bones.len());
        assert_eq!(rows.iter().filter(|row| row.odd).count(), 2);
        let toe = rows.iter().find(|row| row.odd).unwrap();
        assert_eq!((toe.cells[0], toe.depth), (None, 4));
    }

    /// Checks rigs on this computer: `QGLB_RIGS=a.glb:b.glb cargo test -- --nocapture`.
    #[test]
    fn real_files() {
        let Ok(list) = std::env::var("QGLB_RIGS") else {
            return;
        };
        let rigs: Vec<_> = list
            .split(':')
            .map(|path| {
                let (doc, _) = read_document(Path::new(path)).unwrap();
                (Path::new(path), doc.animations().len(), Rig::read(&doc))
            })
            .collect();
        for (path, clips, a) in rigs.iter().filter(|rig| rig.1 > 0) {
            println!("{}", path.display());
            for (to, _, b) in &rigs {
                let name = to.file_name().unwrap().to_string_lossy();
                let pairing = pair(a, b);
                println!("  {name}: {:?}", relate(b, a, &pairing));
                match &pairing.problem {
                    Some(why) => println!("    no, {why}"),
                    None => {
                        let mut worst = (0.0f32, None);
                        let mut low = f32::MAX;
                        for index in 0..*clips {
                            let Some(motion) = carry(path, index, a, b, &pairing) else {
                                println!("  {name}: clip {index} can't be read");
                                continue;
                            };
                            let channels = channels(path, index, a).unwrap();
                            let count = motion.moves.len();
                            for i in 0..count {
                                let t = motion.duration * i as f32 / (count - 1) as f32;
                                let mut x: Vec<_> = a.bones.iter().map(|b| b.rest).collect();
                                channels.iter().for_each(|c| c.apply(t, &mut x[c.bone]));
                                let mut y: Vec<_> = b.bones.iter().map(|b| b.rest).collect();
                                for (to, turns) in y.iter_mut().zip(&motion.turns) {
                                    to.rotation = turns.get(i).copied().unwrap_or(to.rotation);
                                }
                                y[motion.carrier.unwrap()].translation = motion.moves[i];
                                let (x, y) = (pose(a, &x), pose(b, &y));
                                for side in SIDES {
                                    for (p, q) in [
                                        (Part::UpperArm, Part::Forearm),
                                        (Part::Forearm, Part::Hand),
                                        (Part::Thigh, Part::Shin),
                                        (Part::Shin, Part::Foot),
                                    ] {
                                        let along = |rig: &Rig, at: &[Affine3A]| {
                                            let (p, q) = (rig.part(side, p)?, rig.part(side, q)?);
                                            Some(Vec3::from(at[q].translation - at[p].translation))
                                        };
                                        if let (Some(u), Some(v)) = (along(a, &x), along(b, &y)) {
                                            let off = (pairing.facing * u).angle_between(v);
                                            if off > worst.0 {
                                                worst = (off, Some((side, p, index)));
                                            }
                                        }
                                    }
                                    if let Some(foot) = b.part(side, Part::Foot) {
                                        low =
                                            low.min(y[foot].translation.y - b.bones[foot].place.y);
                                    }
                                }
                            }
                        }
                        println!(
                            "    {} {:?}, {} pairs, limbs off by up to {:.2} degrees {:?}, feet at least {low:.3} from rest",
                            if pairing.sure { "sure" } else { "ask" },
                            pairing.count,
                            pairing.pairs.len(),
                            worst.0.to_degrees(),
                            worst.1,
                        );
                    }
                }
            }
        }
    }
}
