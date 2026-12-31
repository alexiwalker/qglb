//! Clips, as plain keyframes.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::{
    buffer::{Use, number},
    merge::{Pairing, Pick, Source, unique},
    scene::{Converter, quat, vec3},
};

/// How often curves that are more than straight lines are looked at, per second.
const RATE: f64 = 60.0;

/// The clip being put together.
struct Clip {
    samplers: Vec<Value>,
    channels: Vec<Value>,
    end: f32,
    longest: f32,
}

impl Converter<'_> {
    pub fn animate(&mut self) {
        for stack in &self.scene.anim_stacks {
            self.take(
                self.scene,
                stack,
                stack.element.name.to_string(),
                None,
                false,
            );
        }
    }

    /// Puts in the picked animations, from whichever files they are.
    pub fn animate_with(&mut self, model: &Source, picks: &[Pick]) {
        let mut names = HashSet::new();
        // One file often has several of them.
        let mut pairings: HashMap<*const Source, Pairing> = HashMap::new();
        for pick in picks {
            let Some(stack) = pick.source.scene.anim_stacks.get(pick.clip) else {
                continue;
            };
            let name = unique(&pick.name, &mut names);
            if std::ptr::eq(pick.source, model) {
                self.take(self.scene, stack, name, None, true);
                continue;
            }
            let pairing = pairings
                .entry(pick.source)
                .or_insert_with(|| Pairing::new(&pick.source.scene, self.scene));
            self.take(&pick.source.scene, stack, name, Some(pairing), true);
        }
    }

    fn take(
        &mut self,
        scene: &ufbx::Scene,
        stack: &ufbx::AnimStack,
        name: String,
        pairing: Option<&Pairing>,
        picked: bool,
    ) {
        match bake(scene, stack) {
            // Mixamo adds a clip in which nothing happens.
            Ok(baked) if baked.nodes.is_empty() && baked.elements.is_empty() => {
                if picked {
                    self.warn(format!("{name} is left out. There is nothing in it."));
                }
            }
            Ok(baked) => self.clip(scene, name, stack, &baked, pairing),
            Err(error) => {
                self.warn(format!("The animation {name} is broken: {error}"));
            }
        }
    }

    fn clip(
        &mut self,
        scene: &ufbx::Scene,
        name: String,
        stack: &ufbx::AnimStack,
        baked: &ufbx::BakedAnim,
        pairing: Option<&Pairing>,
    ) {
        let endless = goes_on(stack);
        let mut clip = Clip {
            samplers: Vec::new(),
            channels: Vec::new(),
            end: number(baked.playback_duration),
            longest: 0.0,
        };
        let (mut lost, mut found, mut stiff) = (0, 0, false);
        for track in &baked.nodes {
            let partner = match pairing {
                Some(pairing) => match pairing.bones.get(&track.typed_id) {
                    Some(partner) => Some((pairing, partner)),
                    None => {
                        let helper = scene.nodes[track.typed_id as usize].is_scale_helper;
                        if helper && !track.constant_scale {
                            stiff = true;
                        } else if !helper && !is_still(track) {
                            lost += 1;
                        }
                        continue;
                    }
                },
                None => None,
            };
            let node = partner.map_or(track.typed_id, |(_, partner)| partner.node);
            let Some(&target) = self.numbers.get(&node) else {
                continue;
            };
            found += 1;
            let rest = &self.scene.nodes[node as usize].local_transform;
            // The reader can do this itself, but then bones under a parent that changes its
            // size end up in the wrong place (ufbx 0.11.8, `trim_start_time`).
            let begin = baked.playback_time_begin;
            let mut turns: Vec<_> = track
                .rotation_keys
                .iter()
                .map(|k| (k.time - begin, quat(k.value)))
                .collect();
            let mut moves: Vec<_> = track
                .translation_keys
                .iter()
                .map(|k| (k.time - begin, vec3(k.value)))
                .collect();
            let mut sizes: Vec<_> = track
                .scale_keys
                .iter()
                .map(|k| (k.time - begin, vec3(k.value)))
                .collect();
            if endless {
                let node = &scene.nodes[track.typed_id as usize];
                let count = (baked.playback_duration * RATE).ceil().clamp(1.0, 36_000.0);
                let poses: Vec<_> = (0..=count as u32)
                    .map(|i| {
                        let time = baked.playback_duration * f64::from(i) / count;
                        (
                            time,
                            ufbx::evaluate_transform(&stack.anim, node, begin + time),
                        )
                    })
                    .collect();
                turns = thin(poses.iter().map(|(t, pose)| (*t, quat(pose.rotation))));
                moves = thin(poses.iter().map(|(t, pose)| (*t, vec3(pose.translation))));
                sizes = thin(poses.iter().map(|(t, pose)| (*t, vec3(pose.scale))));
            }
            if let Some((pairing, partner)) = partner {
                if let Some(shift) = &partner.shift {
                    let turn = ufbx::matrix_to_transform(shift).rotation;
                    for (_, value) in &mut turns {
                        *value = quat(ufbx::quat_mul(turn, whole(*value)));
                    }
                    for (_, value) in &mut moves {
                        let [x, y, z] = value.map(f64::from);
                        *value = vec3(ufbx::transform_position(shift, ufbx::Vec3 { x, y, z }));
                    }
                }
                if !pairing.same_build && partner.top {
                    // A smaller model takes smaller steps.
                    for (_, value) in &mut moves {
                        *value = value.map(|v| (f64::from(v) * pairing.scale) as f32);
                    }
                }
                // How far apart bones are is up to the model, unless it is what moves.
                let steady = |keys: &[(f64, [f32; 3])]| match keys.first() {
                    Some((_, first)) => !differs(keys, *first, 1e-5),
                    None => true,
                };
                if !partner.top && (steady(&moves) || !pairing.same_build) {
                    moves.clear();
                }
                if steady(&sizes) {
                    sizes.clear();
                }
            }
            // Turns are kept even if they are those of the rest pose, since the clip may
            // be played on a model that rests in another one.
            self.track(&mut clip, target, "rotation", turns);
            if differs(&moves, vec3(rest.translation), 1e-6) {
                self.track(&mut clip, target, "translation", moves);
            }
            if differs(&sizes, vec3(rest.scale), 1e-6) {
                self.track(&mut clip, target, "scale", sizes);
            }
        }
        for (target, channels) in self.morphs.clone() {
            if self.shape_track(&mut clip, scene, baked, target, &channels) {
                found += 1;
            }
        }
        if found == 0 && pairing.is_some() {
            self.warn(format!(
                "{name} is left out. None of its bones have the names of those in the model."
            ));
            return;
        }
        if stiff {
            self.warn(format!(
                "Some bones stretch in {name}, which this model isn't made for. They don't."
            ));
        }
        if lost > 0 {
            let all = lost + found;
            self.warn(format!(
                "{name} moves {all} bones, and the model lacks {lost} of them."
            ));
        }
        if pairing.is_some_and(|pairing| !pairing.same_build) {
            self.warn(format!(
                "{name} was made for a body of other proportions. Hands and feet may be a bit \
                 off."
            ));
        }
        if clip.channels.is_empty() {
            return;
        }
        let mut out = json!({ "samplers": clip.samplers, "channels": clip.channels });
        if !name.is_empty() {
            out["name"] = name.into();
        }
        self.animations.push(out);
    }

    fn track<const N: usize>(
        &mut self,
        clip: &mut Clip,
        target: usize,
        path: &str,
        keys: Vec<(f64, [f32; N])>,
    ) {
        let mut times: Vec<[f32; 1]> = Vec::with_capacity(keys.len());
        let mut values = Vec::with_capacity(keys.len());
        for (time, value) in keys {
            if time <= 0.0 {
                // Only the last one before the start matters.
                times.clear();
                values.clear();
            }
            let time = number(time).max(0.0);
            // Two steps may be too close for the smaller numbers of glTF.
            if times.last().is_none_or(|last| time > last[0]) {
                times.push([time]);
                values.push(value);
            }
        }
        let Some((&[last], &value)) = times.last().zip(values.last()) else {
            return;
        };
        // One track has to last as long as the clip, or it would end with its last change.
        if clip.longest < clip.end {
            if last < clip.end {
                times.push([clip.end]);
                values.push(value);
            }
            clip.longest = clip.end;
        }
        let input = self.buffer.bounded(&times, Use::Other);
        let output = self.buffer.floats(&values, Use::Other);
        self.add(clip, target, path, input, output);
    }

    fn add(&self, clip: &mut Clip, target: usize, path: &str, input: usize, output: usize) {
        clip.channels.push(json!({
            "sampler": clip.samplers.len(),
            "target": { "node": target, "path": path },
        }));
        clip.samplers.push(json!({
            "input": input,
            "output": output,
            "interpolation": "LINEAR",
        }));
    }

    /// glTF wants the weights of all shapes of a mesh in one track.
    fn shape_track(
        &mut self,
        clip: &mut Clip,
        scene: &ufbx::Scene,
        baked: &ufbx::BakedAnim,
        target: usize,
        channels: &[u32],
    ) -> bool {
        // In another file, the same shape has the same name.
        let own = std::ptr::eq(scene, self.scene);
        let there = |channel: u32| {
            if own {
                return Some(channel);
            }
            let name = &self.scene.elements[channel as usize].name;
            let mut all = scene.blend_channels.iter();
            all.find(|other| *other.element.name == **name)
                .map(|other| other.element.element_id)
        };
        let tracks: Vec<Option<&ufbx::BakedProp>> = channels
            .iter()
            .map(|&channel| {
                let channel = there(channel)?;
                let element = baked.elements.iter().find(|e| e.element_id == channel)?;
                element
                    .props
                    .iter()
                    .find(|prop| &*prop.name == "DeformPercent")
            })
            .collect();
        let mut times: Vec<f64> = tracks
            .iter()
            .flatten()
            .flat_map(|track| track.keys.iter().map(|key| key.time))
            .collect();
        if times.is_empty() {
            return false;
        }
        times.sort_by(f64::total_cmp);
        let begin = baked.playback_time_begin;
        times.retain(|time| *time >= begin);
        times.dedup_by_key(|time| number(*time - begin));
        if times.is_empty() {
            return false;
        }

        let mut values: Vec<[f32; 1]> = Vec::with_capacity(times.len() * channels.len());
        for &time in &times {
            for (track, &channel) in tracks.iter().zip(channels) {
                values.push([number(match track {
                    Some(track) => ufbx::evaluate_baked_vec3(&track.keys, time).x / 100.0,
                    None => {
                        let mut all = self.scene.blend_channels.iter();
                        all.find(|c| c.element.element_id == channel)
                            .map_or(0.0, |c| c.weight)
                    }
                })]);
            }
        }
        let times: Vec<[f32; 1]> = times.iter().map(|&time| [number(time - begin)]).collect();
        clip.longest = clip.longest.max(times[times.len() - 1][0]);
        let input = self.buffer.bounded(&times, Use::Other);
        let output = self.buffer.floats(&values, Use::Other);
        self.add(clip, target, "weights", input, output);
        true
    }
}

fn bake(scene: &ufbx::Scene, stack: &ufbx::AnimStack) -> Result<ufbx::BakedAnimRoot, String> {
    let options = ufbx::BakeOpts {
        resample_rate: RATE,
        // A minute between two keys. Far fewer would cut the corners of slow curves.
        max_keyframe_segments: 3600,
        key_reduction_enabled: true,
        key_reduction_rotation: true,
        ..Default::default()
    };
    ufbx::bake_anim(scene, &stack.anim, options).map_err(|error| error.description.to_string())
}

/// How long a clip is, and whether anything changes in it.
pub fn extent(scene: &ufbx::Scene, stack: &ufbx::AnimStack) -> (f64, bool) {
    let Ok(baked) = bake(scene, stack) else {
        return (0.0, false);
    };
    let shapes = |element: &ufbx::BakedElement| {
        let mut props = element.props.iter();
        props.any(|prop| &*prop.name == "DeformPercent" && !prop.constant_value)
    };
    let seconds = baked.playback_duration;
    let changes = baked.nodes.iter().any(|track| !is_still(track))
        || baked.elements.iter().any(shapes)
        || (goes_on(stack) && !baked.nodes.is_empty());
    (seconds, seconds > 0.0 && changes)
}

/// The nodes that a clip has something to say about.
pub fn moved(scene: &ufbx::Scene, stack: &ufbx::AnimStack) -> Vec<u32> {
    let Ok(baked) = bake(scene, stack) else {
        return Vec::new();
    };
    let nodes = baked.nodes.iter().map(|track| track.typed_id);
    nodes
        .filter(|&node| !scene.nodes[node as usize].is_scale_helper)
        .collect()
}

fn is_still(track: &ufbx::BakedNode) -> bool {
    track.constant_translation && track.constant_rotation && track.constant_scale
}

fn whole(q: [f32; 4]) -> ufbx::Quat {
    let [x, y, z, w] = q.map(f64::from);
    ufbx::Quat { x, y, z, w }
}

/// Whether some curve repeats, or runs on, beyond its last key. The reader leaves that out.
fn goes_on(stack: &ufbx::AnimStack) -> bool {
    let props = stack.layers.iter().flat_map(|layer| &layer.anim_props);
    let mut curves = props.flat_map(|prop| prop.anim_value.curves.iter().flatten());
    curves.any(|curve| {
        let flat = ufbx::ExtrapolationMode::Constant;
        curve.pre_extrapolation.mode != flat || curve.post_extrapolation.mode != flat
    })
}

/// Drops the keys in the middle of stretches where nothing changes.
fn thin<const N: usize>(keys: impl Iterator<Item = (f64, [f32; N])>) -> Vec<(f64, [f32; N])> {
    let mut out: Vec<(f64, [f32; N])> = Vec::new();
    for key in keys {
        if let [.., a, b] = &out[..]
            && a.1 == key.1
            && b.1 == key.1
        {
            out.pop();
        }
        out.push(key);
    }
    out
}

/// Whether the keys do anything but repeat the rest pose.
fn differs(keys: &[(f64, [f32; 3])], rest: [f32; 3], by: f32) -> bool {
    keys.iter()
        .any(|(_, value)| value.iter().zip(rest).any(|(a, b)| (a - b).abs() > by))
}
