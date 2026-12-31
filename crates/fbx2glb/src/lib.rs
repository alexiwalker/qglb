//! Converts FBX files to glTF.
//!
//! ```no_run
//! let model = fbx2glb::convert_file("Idle.fbx".as_ref())?;
//! model.save("Idle.glb".as_ref())?;
//! // Or without touching the disk:
//! let glb = model.to_bytes(fbx2glb::Format::Glb);
//! # Ok::<(), fbx2glb::Error>(())
//! ```

mod animation;
mod buffer;
mod material;
mod merge;
mod mesh;
mod scene;

use std::{
    fmt,
    path::{Path, PathBuf},
};

use base64::Engine as _;
pub use merge::{Bone, Clip, Fit, Outline, Pick, Source, animations, merge};
use serde_json::Value;

#[derive(Debug)]
pub enum Error {
    Read(PathBuf, std::io::Error),
    Write(PathBuf, std::io::Error),
    /// It isn't an FBX file, or a broken one.
    Fbx(String),
    /// There is nothing in it that glTF can hold.
    Empty,
    /// More than a GLB file can address.
    TooLarge,
    /// The name to save under ends in neither `.glb` nor `.gltf`.
    Format(PathBuf),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(path, error) => write!(f, "couldn't read {}: {error}", path.display()),
            Self::Write(path, error) => write!(f, "couldn't write {}: {error}", path.display()),
            Self::Fbx(error) => write!(f, "couldn't understand the FBX file: {error}"),
            Self::Empty => write!(f, "the FBX file has no models, bones or animations"),
            Self::TooLarge => write!(f, "the result would be over 4 GB"),
            Self::Format(path) => {
                write!(f, "{} should end in .glb or .gltf", path.display())
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(_, error) | Self::Write(_, error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// One binary file.
    Glb,
    /// One text file, with the data inside it as base64.
    Gltf,
}

impl Format {
    /// What the end of a file's name asks for.
    pub fn of(path: &Path) -> Option<Self> {
        let end = path.extension()?.to_str()?;
        if end.eq_ignore_ascii_case("glb") {
            Some(Self::Glb)
        } else if end.eq_ignore_ascii_case("gltf") {
            Some(Self::Gltf)
        } else {
            None
        }
    }
}

/// A converted file.
pub struct Model {
    json: Value,
    data: Vec<u8>,
    /// What couldn't be carried over as it was.
    pub warnings: Vec<String>,
    /// The files of textures that couldn't be found.
    pub missing: Vec<String>,
}

/// How much of everything a model has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub nodes: usize,
    pub meshes: usize,
    pub triangles: usize,
    /// The bones of the largest skin.
    pub joints: usize,
    pub materials: usize,
    pub images: usize,
    pub animations: usize,
}

impl Model {
    pub fn json(&self) -> &Value {
        &self.json
    }

    pub fn summary(&self) -> Summary {
        let list = |name: &str| self.json[name].as_array().map_or(&[][..], Vec::as_slice);
        let accessors = list("accessors");
        let triangles = list("meshes")
            .iter()
            .flat_map(|mesh| mesh["primitives"].as_array().into_iter().flatten())
            .filter_map(|part| accessors.get(part["indices"].as_u64()? as usize))
            .filter_map(|indices| indices["count"].as_u64())
            .sum::<u64>() as usize
            / 3;
        Summary {
            nodes: list("nodes").len(),
            meshes: list("meshes").len(),
            triangles,
            joints: list("skins")
                .iter()
                .filter_map(|skin| Some(skin["joints"].as_array()?.len()))
                .max()
                .unwrap_or(0),
            materials: list("materials").len(),
            images: list("images").len(),
            animations: list("animations").len(),
        }
    }

    /// The whole file, as it would be saved.
    pub fn to_bytes(&self, format: Format) -> Result<Vec<u8>, Error> {
        let mut json = self.json.clone();
        if !self.data.is_empty() {
            json["buffers"] = serde_json::json!([{ "byteLength": self.data.len() }]);
        }
        if format == Format::Gltf {
            if !self.data.is_empty() {
                let text = base64::engine::general_purpose::STANDARD.encode(&self.data);
                json["buffers"][0]["uri"] =
                    format!("data:application/octet-stream;base64,{text}").into();
            }
            return Ok(json.to_string().into_bytes());
        }

        let mut text = json.to_string().into_bytes();
        text.resize(text.len().next_multiple_of(4), b' ');
        let padded = self.data.len().next_multiple_of(4);
        let mut total = 12 + 8 + text.len();
        if padded > 0 {
            total += 8 + padded;
        }
        let size = |n: usize| u32::try_from(n).map_err(|_| Error::TooLarge);
        let mut out = Vec::with_capacity(total);
        out.extend(b"glTF");
        out.extend(2u32.to_le_bytes());
        out.extend(size(total)?.to_le_bytes());
        out.extend(size(text.len())?.to_le_bytes());
        out.extend(b"JSON");
        out.extend(text);
        if padded > 0 {
            out.extend(size(padded)?.to_le_bytes());
            out.extend(b"BIN\0");
            out.extend(&self.data);
            out.resize(total, 0);
        }
        Ok(out)
    }

    /// Saves as `.glb` or `.gltf`, whichever the path ends in. Replaces what is there.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let format = Format::of(path).ok_or_else(|| Error::Format(path.to_path_buf()))?;
        let bytes = self.to_bytes(format)?;
        // Never leave half a file behind.
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{}.part", std::process::id()));
        let draft = path.with_file_name(name);
        std::fs::write(&draft, bytes)
            .and_then(|()| std::fs::rename(&draft, path))
            .map_err(|error| {
                let _ = std::fs::remove_file(&draft);
                Error::Write(path.to_path_buf(), error)
            })
    }
}

pub fn convert_file(path: &Path) -> Result<Model, Error> {
    let bytes = std::fs::read(path).map_err(|error| Error::Read(path.to_path_buf(), error))?;
    convert(&bytes, path.parent())
}

/// Converts the contents of an FBX file. Textures that aren't inside it are looked for in
/// `folder`.
pub fn convert(fbx: &[u8], folder: Option<&Path>) -> Result<Model, Error> {
    let scene = load(fbx)?;
    scene::Converter::new(&scene, folder, &Default::default()).run(None)
}

/// Reads an FBX file the way [`convert`] does: in metres, with Y up.
#[doc(hidden)]
pub fn load(fbx: &[u8]) -> Result<ufbx::SceneRoot, Error> {
    let options = ufbx::LoadOpts {
        target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_unit_meters: 1.0,
        // Into the vertices, so that no node ends up with a scale of 0.01.
        space_conversion: ufbx::SpaceConversion::ModifyGeometry,
        // glTF knows neither transforms that skip the children nor ones that children
        // only take over in part.
        geometry_transform_handling: ufbx::GeometryTransformHandling::ModifyGeometry,
        inherit_mode_handling: ufbx::InheritModeHandling::Compensate,
        generate_missing_normals: true,
        normalize_normals: true,
        clean_skin_weights: true,
        // Blender puts its own materials into the old fields in a way of its own.
        use_blender_pbr_material: true,
        ..Default::default()
    };
    ufbx::load_memory(fbx, options).map_err(|error| {
        let info = error.info();
        let mut text = error.description.to_string();
        if !info.is_empty() {
            text = format!("{text} ({info})");
        }
        Error::Fbx(text)
    })
}
