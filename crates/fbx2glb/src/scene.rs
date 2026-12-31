//! The nodes, and what brings the other parts together.

use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

use serde_json::{Map, Value, json};

use crate::{
    Error, Model,
    buffer::{Buffer, number},
    material::Images,
    merge::{Pick, Source},
};

pub struct Converter<'a> {
    pub scene: &'a ufbx::Scene,
    pub folder: Option<&'a Path>,
    /// Textures that were handed over, by their names in small letters.
    pub files: &'a HashMap<String, Vec<u8>>,
    pub missing: Vec<String>,
    pub buffer: Buffer,
    pub images: Images,
    pub materials: Vec<Value>,
    pub meshes: Vec<Value>,
    pub skins: Vec<Value>,
    pub animations: Vec<Value>,
    pub extensions: BTreeSet<&'static str>,
    pub warnings: Vec<String>,
    /// The glTF number of each FBX node.
    pub numbers: HashMap<u32, usize>,
    /// The blend channels of each mesh node, in the order of its morph targets.
    pub morphs: Vec<(usize, Vec<u32>)>,
    /// To leave out everything that can be seen.
    pub bodiless: bool,
}

impl<'a> Converter<'a> {
    pub fn new(
        scene: &'a ufbx::Scene,
        folder: Option<&'a Path>,
        files: &'a HashMap<String, Vec<u8>>,
    ) -> Self {
        Self {
            scene,
            folder,
            files,
            missing: Vec::new(),
            buffer: Buffer::default(),
            images: Images::default(),
            materials: Vec::new(),
            meshes: Vec::new(),
            skins: Vec::new(),
            animations: Vec::new(),
            extensions: BTreeSet::new(),
            warnings: Vec::new(),
            numbers: HashMap::new(),
            morphs: Vec::new(),
            bodiless: false,
        }
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.warnings.contains(&text) {
            self.warnings.push(text);
        }
    }

    /// With picks, only those animations are put in. The source is that of the model.
    pub fn run(mut self, picks: Option<(&Source, &[Pick])>) -> Result<Model, Error> {
        // The root is not in the file, but made up by the reader, and usually does nothing.
        let root = &self.scene.root_node;
        let keep_root = !is_plain(&root.local_transform);
        let order: Vec<&ufbx::Node> = self
            .scene
            .nodes
            .iter()
            .map(|node| &**node)
            .filter(|node| keep_root || !node.is_root)
            .collect();
        for (number, node) in order.iter().enumerate() {
            self.numbers.insert(node.element.typed_id, number);
        }
        if order.is_empty() {
            return Err(Error::Empty);
        }

        let mut nodes: Vec<Value> = order.iter().map(|node| self.node(node)).collect();
        for (number, node) in order.iter().enumerate() {
            if self.bodiless {
                self.joints_only(node);
            } else {
                self.geometry(node, &mut nodes[number]);
            }
        }
        match picks {
            None => self.animate(),
            Some((model, picks)) => self.animate_with(model, picks),
        }

        let mut tops: Vec<usize> = if keep_root {
            vec![self.numbers[&root.element.typed_id]]
        } else {
            let tops = root.children.iter();
            tops.map(|node| self.numbers[&node.element.typed_id])
                .collect()
        };
        // All bones of a skin need something above them that they share.
        if self.skins_span(&tops) {
            nodes.push(json!({ "name": "Root", "children": tops }));
            tops = vec![nodes.len() - 1];
        }
        if self.bodiless {
            self.skins.clear();
        }
        let (cameras, lights) = (self.scene.cameras.len(), self.scene.lights.len());
        if cameras + lights > 0 {
            self.warn("Cameras and lights are left out.");
        }

        let mut json = json!({
            "asset": {
                "version": "2.0",
                "generator": concat!("fbx2glb ", env!("CARGO_PKG_VERSION")),
            },
            "scene": 0,
            "scenes": [{ "nodes": tops }],
            "nodes": nodes,
        });
        // Lists may not be empty in glTF.
        let mut add = |name: &str, list: Vec<Value>| {
            if !list.is_empty() {
                json[name] = list.into();
            }
        };
        add("meshes", self.meshes);
        add("skins", self.skins);
        add("materials", self.materials);
        add("textures", self.images.textures);
        add("images", self.images.images);
        add("samplers", self.images.samplers);
        add("animations", self.animations);
        add("accessors", self.buffer.accessors);
        add("bufferViews", self.buffer.views);
        let used = self.extensions.iter().map(|&name| name.into()).collect();
        add("extensionsUsed", used);
        Ok(Model {
            json,
            data: self.buffer.data,
            warnings: self.warnings,
            missing: self.missing,
        })
    }

    /// Notes what a skin would hang on, so that the nodes end up the same as with a body.
    fn joints_only(&mut self, node: &ufbx::Node) {
        let Some(mesh) = node.mesh.as_ref().filter(|_| crate::mesh::is_visible(node)) else {
            return;
        };
        let Some(skin) = mesh.skin_deformers.first() else {
            return;
        };
        let number = |node: &ufbx::Node| self.numbers.get(&node.element.typed_id).copied();
        let slots: Vec<Option<usize>> = skin
            .clusters
            .iter()
            .map(|cluster| number(cluster.bone_node.as_ref()?))
            .collect();
        let mut joints: Vec<usize> = slots.iter().copied().flatten().collect();
        if joints.is_empty() {
            return;
        }
        let hangs = |point: usize| {
            skin.vertices.get(point).is_some_and(|vertex| {
                let from = vertex.weight_begin as usize;
                skin.weights.as_ref()[from..from + vertex.num_weights as usize]
                    .iter()
                    .any(|w| w.weight > 0.0 && slots[w.cluster_index as usize].is_some())
            })
        };
        // Points that hang on nothing stay with the mesh itself.
        if !(0..mesh.num_vertices).all(hangs) {
            joints.extend(number(node));
        }
        self.skins.push(json!({ "joints": joints }));
    }

    /// Whether some skin has bones under more than one of these nodes.
    fn skins_span(&self, tops: &[usize]) -> bool {
        let mut parts: HashMap<usize, usize> = HashMap::new();
        for node in &self.scene.nodes {
            let mut top: &ufbx::Node = node;
            let own = self.numbers.get(&node.element.typed_id);
            while let Some(parent) = &top.parent {
                if self
                    .numbers
                    .get(&top.element.typed_id)
                    .is_some_and(|n| tops.contains(n))
                {
                    break;
                }
                top = parent;
            }
            let top = self.numbers.get(&top.element.typed_id);
            if let (Some(own), Some(top)) = (own, top) {
                parts.insert(*own, *top);
            }
        }
        self.skins.iter().any(|skin| {
            let joints = skin["joints"].as_array().into_iter().flatten();
            let mut tops = joints.filter_map(|joint| parts.get(&(joint.as_u64()? as usize)));
            let first = tops.next();
            tops.any(|top| Some(top) != first)
        })
    }

    fn node(&self, node: &ufbx::Node) -> Value {
        let mut out = Map::new();
        let mut name = node.element.name.to_string();
        if node.is_scale_helper
            && let Some(parent) = &node.parent
        {
            name = format!("{}_scale", parent.element.name);
        }
        if !name.is_empty() {
            out.insert("name".into(), name.into());
        }
        let t = &node.local_transform;
        if vec3(t.translation) != [0.0; 3] {
            out.insert("translation".into(), json!(vec3(t.translation)));
        }
        if quat(t.rotation) != [0.0, 0.0, 0.0, 1.0] {
            out.insert("rotation".into(), json!(quat(t.rotation)));
        }
        if vec3(t.scale) != [1.0; 3] {
            out.insert("scale".into(), json!(vec3(t.scale)));
        }
        if !node.children.is_empty() {
            let children: Vec<usize> = node
                .children
                .iter()
                .map(|child| self.numbers[&child.element.typed_id])
                .collect();
            out.insert("children".into(), json!(children));
        }
        out.into()
    }
}

pub fn vec3(v: ufbx::Vec3) -> [f32; 3] {
    [v.x, v.y, v.z].map(number)
}

pub fn quat(q: ufbx::Quat) -> [f32; 4] {
    let q = [q.x, q.y, q.z, q.w];
    let length = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if length > 1e-9 {
        q.map(|v| number(v / length))
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn is_plain(t: &ufbx::Transform) -> bool {
    vec3(t.translation) == [0.0; 3]
        && quat(t.rotation) == [0.0, 0.0, 0.0, 1.0]
        && vec3(t.scale) == [1.0; 3]
}
