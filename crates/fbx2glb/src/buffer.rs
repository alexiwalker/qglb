//! Packs numbers into the one buffer that everything shares.

use serde_json::{Value, json};

/// What a stretch of the buffer is for.
#[derive(Clone, Copy, PartialEq)]
pub enum Use {
    Vertices,
    Indices,
    Other,
}

#[derive(Default)]
pub struct Buffer {
    pub data: Vec<u8>,
    pub views: Vec<Value>,
    pub accessors: Vec<Value>,
}

impl Buffer {
    /// Adds bytes as they are, and gives the number of their view.
    pub fn bytes(&mut self, bytes: &[u8], purpose: Use) -> usize {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        let mut view = json!({
            "buffer": 0,
            "byteOffset": self.data.len(),
            "byteLength": bytes.len(),
        });
        match purpose {
            Use::Vertices => view["target"] = 34962.into(),
            Use::Indices => view["target"] = 34963.into(),
            Use::Other => {}
        }
        self.data.extend(bytes);
        self.views.push(view);
        self.views.len() - 1
    }

    fn accessor(&mut self, view: usize, component: u32, kind: &str, count: usize) -> usize {
        self.accessors.push(json!({
            "bufferView": view,
            "componentType": component,
            "type": kind,
            "count": count,
        }));
        self.accessors.len() - 1
    }

    pub fn floats<const N: usize>(&mut self, values: &[[f32; N]], purpose: Use) -> usize {
        let bytes: Vec<u8> = values
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let view = self.bytes(&bytes, purpose);
        let kind = match N {
            1 => "SCALAR",
            2 => "VEC2",
            3 => "VEC3",
            4 => "VEC4",
            _ => "MAT4",
        };
        self.accessor(view, 5126, kind, values.len())
    }

    /// Floats together with their smallest and largest values.
    pub fn bounded<const N: usize>(&mut self, values: &[[f32; N]], purpose: Use) -> usize {
        let accessor = self.floats(values, purpose);
        let bound = |pick: fn(f32, f32) -> f32| {
            let all = values.iter().copied();
            all.reduce(|a, b| std::array::from_fn(|i| pick(a[i], b[i])))
                .map(|bound| bound.to_vec())
        };
        self.accessors[accessor]["min"] = json!(bound(f32::min));
        self.accessors[accessor]["max"] = json!(bound(f32::max));
        accessor
    }

    /// Corners of triangles, in the smallest type that holds them.
    pub fn indices(&mut self, indices: &[u32]) -> usize {
        // The largest number of a type has a meaning of its own.
        let small = indices.iter().all(|&i| i < u32::from(u16::MAX));
        let bytes: Vec<u8> = if small {
            indices
                .iter()
                .flat_map(|&i| (i as u16).to_le_bytes())
                .collect()
        } else {
            indices.iter().flat_map(|i| i.to_le_bytes()).collect()
        };
        let view = self.bytes(&bytes, Use::Indices);
        self.accessor(
            view,
            if small { 5123 } else { 5125 },
            "SCALAR",
            indices.len(),
        )
    }

    pub fn joints(&mut self, joints: &[[u16; 4]]) -> usize {
        let small = joints.iter().flatten().all(|&j| j <= u16::from(u8::MAX));
        let bytes: Vec<u8> = if small {
            joints.iter().flatten().map(|&j| j as u8).collect()
        } else {
            joints
                .iter()
                .flatten()
                .flat_map(|j| j.to_le_bytes())
                .collect()
        };
        let view = self.bytes(&bytes, Use::Vertices);
        self.accessor(view, if small { 5121 } else { 5123 }, "VEC4", joints.len())
    }
}

/// A number that JSON and glTF can hold.
pub fn number(value: f64) -> f32 {
    let value = value as f32;
    if value.is_finite() { value } else { 0.0 }
}
