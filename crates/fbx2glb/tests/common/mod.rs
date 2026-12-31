//! Compares a converted file with what the FBX file says, corner by corner.

use std::collections::HashMap;

use fbx2glb::{Format, Model};
use glam::{DMat4, DQuat, DVec3, DVec4};

#[derive(Debug, Default)]
pub struct Report {
    /// The largest distance between the same corner in both, in parts of the model's size.
    pub worst: f64,
    pub place: String,
    pub corners: usize,
    pub moments: usize,
    /// Meshes that don't have the same number of corners.
    pub uneven: Vec<String>,
}

type Glb = (gltf::Document, Vec<gltf::buffer::Data>);

pub fn read(model: &Model) -> Glb {
    let bytes = model.to_bytes(Format::Glb).expect("bytes");
    let glb = gltf::Glb::from_slice(&bytes).expect("a GLB container");
    let mut json = gltf::json::Root::from_slice(&glb.json).expect("JSON");
    // The reader doesn't know this one's list, and refuses nothing over it.
    json.extensions_required.clear();
    let document = gltf::Document::from_json(json).expect("valid glTF");
    let data = glb.bin.map(|bin| bin.into_owned()).unwrap_or_default();
    (document, vec![gltf::buffer::Data(data)])
}

struct Pose {
    t: DVec3,
    r: DQuat,
    s: DVec3,
}

fn at<T: Copy>(times: &[f32], values: &[T], time: f64, mix: impl Fn(T, T, f64) -> T) -> T {
    let next = times.partition_point(|&t| f64::from(t) <= time);
    if next == 0 {
        return values[0];
    }
    if next == times.len() {
        return values[next - 1];
    }
    let (a, b) = (f64::from(times[next - 1]), f64::from(times[next]));
    mix(values[next - 1], values[next], (time - a) / (b - a))
}

/// Where all corners of all triangles are, by the name of the node, at some time in a clip.
pub fn corners((doc, data): &Glb, clip: Option<(usize, f64)>) -> HashMap<usize, Vec<DVec3>> {
    let mut poses: Vec<Pose> = doc
        .nodes()
        .map(|node| {
            let (t, r, s) = node.transform().decomposed();
            Pose {
                t: DVec3::from_array(t.map(f64::from)),
                r: DQuat::from_array(r.map(f64::from)).normalize(),
                s: DVec3::from_array(s.map(f64::from)),
            }
        })
        .collect();
    let mut shapes: HashMap<usize, Vec<f64>> = HashMap::new();
    if let Some((clip, time)) = clip {
        for channel in doc.animations().nth(clip).expect("the clip").channels() {
            let reader = channel.reader(|b| data.get(b.index()).map(|d| &d.0[..]));
            let times: Vec<f32> = reader.read_inputs().expect("times").collect();
            let node = channel.target().node().index();
            let lerp = |a: DVec3, b: DVec3, f: f64| a.lerp(b, f);
            let vecs = |v: Vec<[f32; 3]>| -> Vec<DVec3> {
                v.into_iter()
                    .map(|v| DVec3::from_array(v.map(f64::from)))
                    .collect()
            };
            use gltf::animation::util::ReadOutputs as O;
            match reader.read_outputs().expect("values") {
                O::Translations(v) => poses[node].t = at(&times, &vecs(v.collect()), time, lerp),
                O::Scales(v) => poses[node].s = at(&times, &vecs(v.collect()), time, lerp),
                O::Rotations(v) => {
                    let v: Vec<DQuat> = v
                        .into_f32()
                        .map(|q| DQuat::from_array(q.map(f64::from)).normalize())
                        .collect();
                    poses[node].r = at(&times, &v, time, |a, b, f| a.slerp(b, f));
                }
                O::MorphTargetWeights(v) => {
                    let v: Vec<f64> = v.into_f32().map(f64::from).collect();
                    let n = v.len() / times.len();
                    let rows: Vec<&[f64]> = v.chunks(n).collect();
                    let next = times.partition_point(|&t| f64::from(t) <= time);
                    let a = next.saturating_sub(1);
                    let b = next.min(times.len() - 1);
                    let span = f64::from(times[b] - times[a]);
                    let f = if span > 0.0 {
                        (time - f64::from(times[a])) / span
                    } else {
                        0.0
                    };
                    let mixed = rows[a].iter().zip(rows[b]).map(|(a, b)| a + (b - a) * f);
                    shapes.insert(node, mixed.collect());
                }
            }
        }
    }

    let mut worlds = vec![DMat4::IDENTITY; poses.len()];
    let mut open: Vec<(gltf::Node, DMat4)> = doc
        .default_scene()
        .expect("a scene")
        .nodes()
        .map(|n| (n, DMat4::IDENTITY))
        .collect();
    while let Some((node, parent)) = open.pop() {
        let pose = &poses[node.index()];
        let world = parent * DMat4::from_scale_rotation_translation(pose.s, pose.r, pose.t);
        worlds[node.index()] = world;
        open.extend(node.children().map(|child| (child, world)));
    }

    let mut out = HashMap::new();
    for node in doc.nodes() {
        let Some(mesh) = node.mesh() else { continue };
        let skin: Option<Vec<DMat4>> = node.skin().map(|skin| {
            let reader = skin.reader(|b| data.get(b.index()).map(|d| &d.0[..]));
            let binds = reader.read_inverse_bind_matrices().expect("binds");
            skin.joints()
                .zip(binds)
                .map(|(joint, bind)| {
                    let bind = DMat4::from_cols_array(&std::array::from_fn(|i| {
                        f64::from(bind[i / 4][i % 4])
                    }));
                    worlds[joint.index()] * bind
                })
                .collect()
        });
        let weights = shapes.get(&node.index()).cloned().unwrap_or_else(|| {
            mesh.weights()
                .unwrap_or_default()
                .iter()
                .map(|&w| f64::from(w))
                .collect()
        });
        let list: &mut Vec<DVec3> = out.entry(node.index()).or_default();
        for part in mesh.primitives() {
            let reader = part.reader(|b| data.get(b.index()).map(|d| &d.0[..]));
            let double = |v: [f32; 3]| DVec3::from_array(v.map(f64::from));
            let mut points: Vec<DVec3> = reader
                .read_positions()
                .expect("positions")
                .map(double)
                .collect();
            for (target, weight) in reader.read_morph_targets().zip(&weights) {
                for (point, offset) in points.iter_mut().zip(target.0.expect("offsets")) {
                    *point += double(offset) * *weight;
                }
            }
            if let Some(skin) = &skin {
                let joints = reader.read_joints(0).expect("joints").into_u16();
                let pulls = reader.read_weights(0).expect("weights").into_f32();
                for (point, (joints, pulls)) in points.iter_mut().zip(joints.zip(pulls)) {
                    let mut sum = DVec4::ZERO;
                    for (joint, pull) in joints.into_iter().zip(pulls) {
                        sum += skin[joint as usize] * point.extend(1.0) * f64::from(pull);
                    }
                    *point = sum.truncate();
                }
            } else {
                for point in &mut points {
                    *point = worlds[node.index()].transform_point3(*point);
                }
            }
            let indices = reader.read_indices().expect("indices").into_u32();
            list.extend(indices.map(|i| points[i as usize]));
        }
    }
    out
}

/// The FBX file with nothing about it changed but its units and axes, at the top.
fn original(fbx: &[u8]) -> Option<ufbx::SceneRoot> {
    let options = ufbx::LoadOpts {
        target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_unit_meters: 1.0,
        evaluate_skinning: true,
        ..Default::default()
    };
    ufbx::load_memory(fbx, options).ok()
}

fn truth(scene: &ufbx::Scene, rest: &ufbx::Scene) -> Vec<(String, Vec<DVec3>)> {
    let mut out = Vec::new();
    for node in &scene.nodes {
        let Some(mesh) = &node.mesh else { continue };
        // Models that come and go are always there in glTF.
        let rest = &rest.nodes[node.element.typed_id as usize];
        let shown = ufbx::find_prop(&rest.element.props, "Visibility");
        if shown.map_or(!rest.visible, |shown| shown.value_vec4.x == 0.0) {
            continue;
        }
        let m = &node.geometry_to_world;
        let world = DMat4::from_cols_array(&[
            m.m00, m.m10, m.m20, 0.0, m.m01, m.m11, m.m21, 0.0, //
            m.m02, m.m12, m.m22, 0.0, m.m03, m.m13, m.m23, 1.0,
        ]);
        let mut list = Vec::new();
        let mut buffer = vec![0; mesh.max_face_triangles * 3];
        for part in &mesh.material_parts {
            for &face in &part.face_indices {
                let count = mesh.triangulate_face(&mut buffer, mesh.faces[face as usize]);
                for &corner in &buffer[..count as usize * 3] {
                    let p = mesh.skinned_position[corner as usize];
                    let p = DVec3::new(p.x, p.y, p.z);
                    list.push(if mesh.skinned_is_local {
                        world.transform_point3(p)
                    } else {
                        p
                    });
                }
            }
        }
        if !list.is_empty() {
            out.push((node.element.name.to_string(), list));
        }
    }
    out
}

/// How far a converted file is from the original, over all of its clips.
pub fn compare(fbx: &[u8], model: &Model) -> Option<Report> {
    let scene = original(fbx)?;
    let glb = read(model);
    let clips: Vec<Option<String>> = glb
        .0
        .animations()
        .map(|clip| clip.name().map(str::to_string))
        .collect();
    let mut report = Report::default();

    let mut check = |clip: Option<(usize, f64)>,
                     anim: Option<&ufbx::Anim>,
                     time: f64,
                     label: &str| {
        let want = match anim {
            None => truth(&scene, &scene),
            Some(anim) => {
                let options = ufbx::EvaluateOpts {
                    evaluate_skinning: true,
                    ..Default::default()
                };
                let posed = ufbx::evaluate_scene(&scene, anim, time, options);
                truth(&posed.unwrap_or_else(|_| panic!("no pose")), &scene)
            }
        };
        let have = corners(&glb, clip);
        let mut have: Vec<(usize, Vec<DVec3>)> = have.into_iter().collect();
        have.sort_by_key(|(node, _)| *node);
        report.moments += 1;
        if want.len() != have.len() {
            report
                .uneven
                .push(format!("{label}: {} meshes for {}", have.len(), want.len()));
            return;
        }
        for ((name, want), (_, have)) in want.iter().zip(&have) {
            if want.len() != have.len() {
                report
                    .uneven
                    .push(format!("{label} {name}: {} for {}", have.len(), want.len()));
                continue;
            }
            report.corners += want.len();
            let low = want.iter().copied().fold(DVec3::INFINITY, DVec3::min);
            let high = want.iter().copied().fold(DVec3::NEG_INFINITY, DVec3::max);
            let size = (high - low)
                .length()
                .max(high.abs().max(low.abs()).length() * 0.1);
            let mut worst = 0.0;
            for (a, b) in want.iter().zip(have) {
                let off = a.distance(*b) / size.max(1e-9);
                // NaN counts as wrong, too.
                worst = if off.is_nan() {
                    f64::INFINITY
                } else {
                    off.max(worst)
                };
            }
            if worst > 1e-5 && want.len() < 200_000 {
                // A face with many corners may be cut up in another way.
                let once = |all: &[DVec3]| -> Vec<DVec3> {
                    let grain = |v: f64| (v / size * 1e6).round() as i64;
                    let seen: HashMap<[i64; 3], DVec3> =
                        all.iter().map(|p| (p.to_array().map(grain), *p)).collect();
                    seen.into_values().collect()
                };
                let (want, have) = (&once(want), &once(have));
                let near = |from: &[DVec3], to: &[DVec3]| {
                    let nearest = |a: &DVec3| {
                        to.iter()
                            .map(|b| a.distance_squared(*b))
                            .fold(f64::INFINITY, f64::min)
                    };
                    from.iter().map(nearest).fold(0.0, f64::max).sqrt()
                };
                worst = worst.min(near(want, have).max(near(have, want)) / size.max(1e-9));
            }
            if worst > report.worst {
                report.worst = worst;
                report.place = format!("{label} {name}");
            }
        }
    };

    check(None, None, 0.0, "rest");
    if glb.0.animations().len() == 0 && !scene.anim_stacks.is_empty() {
        return Some(report);
    }
    let mut from = 0;
    for (i, name) in clips.iter().enumerate() {
        let name = name.clone().unwrap_or_default();
        let found = (from..scene.anim_stacks.len())
            .find(|&s| *scene.anim_stacks[s].element.name == *name)
            .expect("the clip in the FBX file");
        from = found + 1;
        let stack = &scene.anim_stacks[found];
        let baked = ufbx::bake_anim(&scene, &stack.anim, Default::default()).expect("a clip");
        // Between the frames, files with a key for each frame say nothing of use.
        let frames: Vec<f64> = baked
            .nodes
            .iter()
            .flat_map(|node| node.rotation_keys.iter().map(|key| key.time))
            .chain(
                baked
                    .nodes
                    .iter()
                    .flat_map(|n| n.translation_keys.iter().map(|k| k.time)),
            )
            .collect();
        let (begin, end) = (baked.playback_time_begin, baked.playback_time_end);
        for part in [0.0, 0.17, 0.31, 0.5, 0.73, 0.89, 1.0] {
            let time = begin + (end - begin) * part;
            let off = |frame: &f64| (frame - time).abs();
            let near = frames.iter().min_by(|a, b| off(a).total_cmp(&off(b)));
            let time = near.copied().unwrap_or(time).clamp(begin, end) - begin;
            check(
                Some((i, time)),
                Some(&stack.anim),
                begin + time,
                &format!("{name} {time:.3}s"),
            );
        }
    }
    Some(report)
}

/// Converts a file with the animations taken from a second reading of it.
pub fn remade(path: &std::path::Path) -> Result<Model, fbx2glb::Error> {
    let (model, other) = (fbx2glb::Source::open(path)?, fbx2glb::Source::open(path)?);
    let picks: Vec<fbx2glb::Pick> = (0..other.clips().len())
        .map(|clip| fbx2glb::Pick {
            source: &other,
            clip,
            name: other.clips()[clip].name.clone(),
        })
        .collect();
    fbx2glb::merge(&model, &picks)
}
