//! Triangles, the bones they hang on, and the shapes they can take.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::{
    buffer::{Use, number},
    scene::{Converter, vec3},
};

/// All that tells one vertex from another. Floats go by their bits.
#[derive(PartialEq, Eq, Hash)]
struct Key {
    point: u32,
    normal: [u32; 3],
    uvs: Vec<[u32; 2]>,
    color: [u32; 4],
}

/// Which bones pull at a point of the mesh, and how much.
type Pull = ([u16; 4], [f32; 4]);

struct Shape {
    name: String,
    /// The FBX number of the channel that sets how much of it is seen.
    channel: u32,
    weight: f32,
    /// How far each point moves, and how its normal changes.
    offsets: HashMap<u32, ([f32; 3], [f32; 3])>,
}

impl Converter<'_> {
    /// Gives a node its mesh, if it has one.
    pub fn geometry(&mut self, node: &ufbx::Node, out: &mut Value) {
        let Some(mesh) = &node.mesh else { return };
        let mesh: &ufbx::Mesh = mesh;
        if !is_visible(node) {
            self.warn(format!("{} is hidden, and left out.", node.element.name));
            return;
        }
        let shapes = self.shapes(mesh);
        let pulls = self.skin(node, mesh, out);

        let mut parts = Vec::new();
        for part in &mesh.material_parts {
            if part.num_triangles > 0 {
                parts.push(self.part(node, mesh, part, pulls.as_deref(), &shapes));
            }
        }
        if parts.is_empty() {
            if let Some(out) = out.as_object_mut() {
                out.remove("skin");
            }
            return;
        }
        let mut result = json!({ "primitives": parts });
        // The mesh itself often has no name.
        let name = match &*mesh.element.name {
            "" => &*node.element.name,
            name => name,
        };
        if !name.is_empty() {
            result["name"] = name.into();
        }
        if !shapes.is_empty() {
            let weights: Vec<f32> = shapes.iter().map(|shape| shape.weight).collect();
            let names: Vec<&str> = shapes.iter().map(|shape| &*shape.name).collect();
            result["weights"] = json!(weights);
            // Not in the standard, but what everybody does.
            result["extras"] = json!({ "targetNames": names });
            let channels = shapes.iter().map(|shape| shape.channel).collect();
            let number = self.numbers[&node.element.typed_id];
            self.morphs.push((number, channels));
        }
        self.meshes.push(result);
        out["mesh"] = (self.meshes.len() - 1).into();
    }

    fn part(
        &mut self,
        node: &ufbx::Node,
        mesh: &ufbx::Mesh,
        part: &ufbx::MeshPart,
        pulls: Option<&[Pull]>,
        shapes: &[Shape],
    ) -> Value {
        let mut known: HashMap<Key, u32> = HashMap::new();
        let mut indices: Vec<u32> = Vec::with_capacity(part.num_triangles * 3);
        let mut points: Vec<u32> = Vec::new();
        let mut positions: Vec<[f32; 3]> = Vec::new();
        let mut normals: Vec<[f32; 3]> = Vec::new();
        let mut uvs: Vec<Vec<[f32; 2]>> = vec![Vec::new(); mesh.uv_sets.len()];
        let mut colors: Vec<[f32; 4]> = Vec::new();

        let mut corners = vec![0u32; mesh.max_face_triangles * 3];
        for &face in &part.face_indices {
            let count = mesh.triangulate_face(&mut corners, mesh.faces[face as usize]) as usize;
            for &corner in &corners[..count * 3] {
                let corner = corner as usize;
                let point = mesh.vertex_indices[corner];
                let normal = if mesh.vertex_normal.exists {
                    unit(vec3(mesh.vertex_normal[corner]))
                } else {
                    [0.0, 1.0, 0.0]
                };
                let uv: Vec<[f32; 2]> = mesh
                    .uv_sets
                    .iter()
                    .map(|set| {
                        let uv = set.vertex_uv[corner];
                        // Pictures start at the top in glTF.
                        [number(uv.x), number(1.0 - uv.y)]
                    })
                    .collect();
                let color = if mesh.vertex_color.exists {
                    let c = mesh.vertex_color[corner];
                    [c.x, c.y, c.z, c.w].map(|v| number(v).clamp(0.0, 1.0))
                } else {
                    [1.0; 4]
                };
                let key = Key {
                    point,
                    normal: normal.map(f32::to_bits),
                    uvs: uv.iter().map(|uv| uv.map(f32::to_bits)).collect(),
                    color: color.map(f32::to_bits),
                };
                let index = *known.entry(key).or_insert_with(|| {
                    points.push(point);
                    positions.push(vec3(mesh.vertex_position[corner]));
                    normals.push(normal);
                    for (all, uv) in uvs.iter_mut().zip(uv) {
                        all.push(uv);
                    }
                    colors.push(color);
                    points.len() as u32 - 1
                });
                indices.push(index);
            }
        }

        let mut attributes = json!({
            "POSITION": self.buffer.bounded(&positions, Use::Vertices),
            "NORMAL": self.buffer.floats(&normals, Use::Vertices),
        });
        for (i, uvs) in uvs.iter().enumerate() {
            attributes[format!("TEXCOORD_{i}")] = self.buffer.floats(uvs, Use::Vertices).into();
        }
        if mesh.vertex_color.exists {
            attributes["COLOR_0"] = self.buffer.floats(&colors, Use::Vertices).into();
        }
        if let Some(pulls) = pulls {
            let pull = |point: &u32| pulls[*point as usize];
            let joints: Vec<_> = points.iter().map(|point| pull(point).0).collect();
            let weights: Vec<_> = points.iter().map(|point| pull(point).1).collect();
            attributes["JOINTS_0"] = self.buffer.joints(&joints).into();
            attributes["WEIGHTS_0"] = self.buffer.floats(&weights, Use::Vertices).into();
        }
        let mut out = json!({ "attributes": attributes, "indices": self.buffer.indices(&indices) });

        let targets: Vec<Value> = shapes
            .iter()
            .map(|shape| {
                let offset = |point: &u32| shape.offsets.get(point).copied().unwrap_or_default();
                let moved: Vec<_> = points.iter().map(|point| offset(point).0).collect();
                let turned: Vec<_> = points.iter().map(|point| offset(point).1).collect();
                let mut target = json!({ "POSITION": self.buffer.bounded(&moved, Use::Vertices) });
                if turned.iter().flatten().any(|v| *v != 0.0) {
                    target["NORMAL"] = self.buffer.floats(&turned, Use::Vertices).into();
                }
                target
            })
            .collect();
        if !targets.is_empty() {
            // All targets of a mesh must have the same parts.
            let bend = targets.iter().all(|target| target["NORMAL"].is_u64());
            let trimmed: Vec<Value> = targets
                .into_iter()
                .map(|mut target| {
                    if !bend && let Some(target) = target.as_object_mut() {
                        target.remove("NORMAL");
                    }
                    target
                })
                .collect();
            out["targets"] = trimmed.into();
        }

        // A copy of a mesh may have materials of its own.
        let i = part.index as usize;
        let own = node.materials.get(i).or_else(|| mesh.materials.get(i));
        if let Some(material) = own {
            let seen = Seen {
                uvs: &uvs,
                indices: &indices,
            };
            out["material"] = self.material(material, mesh, seen).into();
        }
        out
    }

    /// Makes the skin, and says for every point of the mesh which of its joints pull.
    fn skin(&mut self, node: &ufbx::Node, mesh: &ufbx::Mesh, out: &mut Value) -> Option<Vec<Pull>> {
        let skin = mesh.skin_deformers.first()?;
        if mesh.skin_deformers.len() > 1 {
            self.warn(format!(
                "{} has several skins. Only the first is kept.",
                node.element.name
            ));
        }
        if matches!(
            skin.skinning_method,
            ufbx::SkinningMethod::DualQuaternion | ufbx::SkinningMethod::BlendedDqLinear
        ) {
            self.warn(format!(
                "{} bends in a way that glTF doesn't have (dual quaternions). Its joints will look \
                 a bit thinner.",
                node.element.name
            ));
        }
        if skin.max_weights_per_vertex > 4 {
            self.warn(format!(
                "Some points of {} hang on up to {} bones. The strongest 4 are kept.",
                node.element.name, skin.max_weights_per_vertex
            ));
        }
        let mut joints: Vec<usize> = Vec::new();
        let mut binds: Vec<[f32; 16]> = Vec::new();
        let slots: Vec<Option<u16>> = skin
            .clusters
            .iter()
            .map(|cluster| {
                let bone = cluster.bone_node.as_ref()?;
                joints.push(*self.numbers.get(&bone.element.typed_id)?);
                binds.push(matrix(&cluster.geometry_to_bone));
                Some(joints.len() as u16 - 1)
            })
            .collect();
        if joints.is_empty() {
            return None;
        }

        // A point that hangs on nothing stays with the mesh itself.
        let mut spare = None;
        let pulls = (0..mesh.num_vertices)
            .map(|point| {
                let mut pull: Vec<(u16, f64)> = Vec::new();
                if let Some(vertex) = skin.vertices.get(point) {
                    let from = vertex.weight_begin as usize;
                    for weight in &skin.weights.as_ref()[from..from + vertex.num_weights as usize] {
                        if let Some(slot) = slots[weight.cluster_index as usize]
                            && weight.weight > 0.0
                        {
                            pull.push((slot, weight.weight));
                        }
                    }
                }
                pull.sort_by(|a, b| b.1.total_cmp(&a.1));
                pull.truncate(4);
                if pull.is_empty() {
                    let slot = *spare.get_or_insert_with(|| {
                        joints.push(self.numbers[&node.element.typed_id]);
                        binds.push(matrix(&node.geometry_to_node));
                        joints.len() as u16 - 1
                    });
                    pull.push((slot, 1.0));
                }
                let sum: f64 = pull.iter().map(|(_, weight)| weight).sum();
                let mut result = ([0; 4], [0.0; 4]);
                for (i, (slot, weight)) in pull.into_iter().enumerate() {
                    result.0[i] = slot;
                    result.1[i] = (weight / sum) as f32;
                }
                result
            })
            .collect();

        let skin = json!({
            "joints": joints,
            "inverseBindMatrices": self.buffer.floats(&binds, Use::Other),
        });
        self.skins.push(skin);
        out["skin"] = (self.skins.len() - 1).into();
        Some(pulls)
    }

    fn shapes(&mut self, mesh: &ufbx::Mesh) -> Vec<Shape> {
        let mut shapes = Vec::new();
        for channel in mesh
            .blend_deformers
            .iter()
            .flat_map(|blend| &blend.channels)
        {
            let Some(shape) = &channel.target_shape else {
                continue;
            };
            if channel.keyframes.len() > 1 {
                self.warn(format!(
                    "The steps on the way to the shape {} are left out.",
                    channel.element.name
                ));
            }
            let offsets = shape
                .offset_vertices
                .iter()
                .enumerate()
                .map(|(i, &point)| {
                    let moved = shape.position_offsets.get(i).copied().map(vec3);
                    let turned = shape.normal_offsets.get(i).copied().map(vec3);
                    // Blender also says how much of each offset counts.
                    let part = shape.offset_weights.get(i).map_or(1.0, |&w| number(w));
                    let scaled = |v: [f32; 3]| v.map(|v| v * part);
                    (
                        point,
                        (
                            scaled(moved.unwrap_or_default()),
                            scaled(turned.unwrap_or_default()),
                        ),
                    )
                })
                .collect();
            shapes.push(Shape {
                name: channel.element.name.to_string(),
                channel: channel.element.element_id,
                weight: number(channel.weight),
                offsets,
            });
        }
        shapes
    }
}

/// 3ds Max once wrote this as a percentage, which the reader takes for "hidden".
pub fn is_visible(node: &ufbx::Node) -> bool {
    match ufbx::find_prop(&node.element.props, "Visibility") {
        Some(prop) => prop.value_vec4.x > 0.0 || prop.value_int > 0,
        None => node.visible,
    }
}

/// The triangles that a material is seen on.
#[derive(Clone, Copy)]
pub struct Seen<'a> {
    pub uvs: &'a [Vec<[f32; 2]>],
    pub indices: &'a [u32],
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let length = v.iter().map(|v| v * v).sum::<f32>().sqrt();
    if length > 1e-6 {
        v.map(|v| v / length)
    } else {
        [0.0, 1.0, 0.0]
    }
}

/// Column by column, as glTF wants it.
fn matrix(m: &ufbx::Matrix) -> [f32; 16] {
    [
        m.m00, m.m10, m.m20, 0.0, //
        m.m01, m.m11, m.m21, 0.0, //
        m.m02, m.m12, m.m22, 0.0, //
        m.m03, m.m13, m.m23, 1.0,
    ]
    .map(number)
}
