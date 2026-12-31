//! Materials and their pictures.
//!
//! Most FBX files describe how shiny things are in a way that is older than what glTF
//! uses, so this is the one part that can't be exact.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use image::{DynamicImage, GenericImageView as _, ImageFormat};
use serde_json::{Value, json};

use crate::{
    buffer::{Use, number},
    mesh::Seen,
    scene::Converter,
};

#[derive(Default)]
pub struct Images {
    pub images: Vec<Value>,
    pub samplers: Vec<Value>,
    pub textures: Vec<Value>,
    /// What became of each file, by its bytes.
    known: HashMap<Vec<u8>, Option<usize>>,
}

/// A colour as the file has it, brought to the linear scale that glTF works with.
fn linear(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn color(map: &ufbx::MaterialMap, factor: &ufbx::MaterialMap) -> [f64; 3] {
    let by = if factor.has_value {
        factor.value_vec4.x
    } else {
        1.0
    };
    let c = map.value_vec4;
    [c.x, c.y, c.z].map(|v| v * by)
}

fn texture(map: &ufbx::MaterialMap) -> Option<&ufbx::Texture> {
    let texture = map.texture.as_ref().filter(|_| map.texture_enabled)?;
    // The first picture of several laid over each other.
    match texture.file_textures.first() {
        Some(file) if texture.type_ != ufbx::TextureType::File => Some(file),
        _ => Some(texture),
    }
}

/// How much of a picture can be seen through, where it is used.
#[derive(PartialEq)]
enum Alpha {
    Solid,
    /// Holes, with hardly anything in between.
    Cut,
    Blend,
}

impl Converter<'_> {
    /// Adds a material, or finds the same one again, and gives its number.
    pub fn material(&mut self, material: &ufbx::Material, mesh: &ufbx::Mesh, seen: Seen) -> usize {
        let name = material.element.name.to_string();
        let pbr = &material.pbr;
        let old = matches!(
            material.shader_type,
            ufbx::ShaderType::FbxLambert | ufbx::ShaderType::FbxPhong | ufbx::ShaderType::Unknown
        );
        let light = |c: [f64; 3]| if old { c.map(linear) } else { c }.map(number);

        let mut surface = json!({
            "metallicFactor": number(pbr.metalness.value_vec4.x).clamp(0.0, 1.0),
            "roughnessFactor": if pbr.roughness.has_value {
                number(pbr.roughness.value_vec4.x).clamp(0.0, 1.0)
            } else {
                0.8
            },
        });
        if let Some(info) = self.rough_and_metal(material, mesh) {
            surface["metallicRoughnessTexture"] = info;
            // The picture has it all.
            surface["metallicFactor"] = 1.0.into();
            surface["roughnessFactor"] = 1.0.into();
        }
        let mut out = json!({ "name": name, "doubleSided": true });

        // How solid the whole of it is.
        let mut solid = if pbr.opacity.has_value && pbr.opacity.texture.is_none() {
            let o = pbr.opacity.value_vec4;
            let parts = pbr.opacity.value_components.max(1);
            if parts >= 3 {
                (o.x + o.y + o.z) / 3.0
            } else {
                o.x
            }
        } else if material.fbx.transparency_color.has_value
            && material.fbx.transparency_color.texture.is_none()
        {
            let [r, g, b] = color(
                &material.fbx.transparency_color,
                &material.fbx.transparency_factor,
            );
            1.0 - (r + g + b) / 3.0
        } else {
            1.0
        };
        solid = solid.clamp(0.0, 1.0);
        if solid <= 0.0 {
            // Some programs fill this in the wrong way round. Nobody ships a model that
            // can't be seen.
            self.warn(format!("{name} is see-through throughout, and made solid."));
            solid = 1.0;
        }

        let mut alpha = Alpha::Solid;
        let base = texture(&pbr.base_color);
        let mut base_color = light(color(&pbr.base_color, &pbr.base_factor));
        // One says how solid it is, the others how clear.
        let clear = &material.fbx;
        let clear =
            texture(&clear.transparency_color).or_else(|| texture(&clear.transparency_factor));
        let inverted = texture(&pbr.opacity).is_none();
        let holes = texture(&pbr.opacity).or(clear);
        let holes =
            holes.filter(|holes| base.is_some_and(|base| *holes.filename != *base.filename));
        let mask = holes.and_then(|holes| self.picture(holes));
        if let Some(base) = base
            && let Some(bytes) = self.picture(base)
        {
            let merged = mask.and_then(|mask| with_alpha(&bytes, &mask, inverted));
            let bytes = merged.unwrap_or(bytes);
            let set = self.uv_set(base, mesh);
            alpha = see_through(&bytes, seen, set);
            if let Some(info) = self.texture(base, bytes, mesh) {
                surface["baseColorTexture"] = info;
                // The picture takes the place of the colour.
                base_color = [1.0; 3];
            }
        }
        if !pbr.base_color.has_value && surface["baseColorTexture"].is_null() {
            base_color = [0.8; 3];
        }
        let [r, g, b] = base_color;
        surface["baseColorFactor"] = json!([r, g, b, number(solid)]);
        out["pbrMetallicRoughness"] = surface;
        if solid < 0.999 || alpha == Alpha::Blend {
            out["alphaMode"] = "BLEND".into();
        } else if alpha == Alpha::Cut {
            out["alphaMode"] = "MASK".into();
        }

        // Normal maps are often found where a height map should be.
        let normal = texture(&pbr.normal_map).or_else(|| texture(&material.fbx.normal_map));
        let bump = texture(&material.fbx.bump);
        if let Some(map) = normal.or(bump)
            && let Some(bytes) = self.picture(map)
        {
            if normal.is_some() || is_normal_map(&bytes) {
                if let Some(info) = self.texture(map, bytes, mesh) {
                    out["normalTexture"] = info;
                }
            } else {
                self.warn(format!("The height map of {name} is left out."));
            }
        }

        let glow = light(color(&pbr.emission_color, &pbr.emission_factor));
        let glow_map = texture(&pbr.emission_color);
        if let Some(map) = glow_map
            && let Some(bytes) = self.picture(map)
            && let Some(info) = self.texture(map, bytes, mesh)
        {
            out["emissiveTexture"] = info;
            out["emissiveFactor"] = json!([1.0, 1.0, 1.0]);
        } else if glow != [0.0; 3] {
            out["emissiveFactor"] = json!(glow);
        }

        if old && pbr.specular_color.has_value {
            let mut shine = json!({});
            if let Some(map) = texture(&pbr.specular_color)
                && let Some(bytes) = self.picture(map)
                && let Some(info) = self.texture(map, bytes, mesh)
            {
                shine["specularColorTexture"] = info;
            } else {
                shine["specularColorFactor"] =
                    json!(light(color(&pbr.specular_color, &pbr.specular_factor)));
            }
            out["extensions"] = json!({ "KHR_materials_specular": shine });
            self.extensions.insert("KHR_materials_specular");
        }
        match self.materials.iter().position(|other| *other == out) {
            Some(known) => known,
            None => {
                self.materials.push(out);
                self.materials.len() - 1
            }
        }
    }

    /// Roughness and metalness share one picture in glTF, but are two in most FBX files.
    fn rough_and_metal(&mut self, material: &ufbx::Material, mesh: &ufbx::Mesh) -> Option<Value> {
        let pbr = &material.pbr;
        // Smoothness is the same upside down.
        let smooth = texture(&pbr.glossiness).filter(|_| texture(&pbr.roughness).is_none());
        let rough = texture(&pbr.roughness).or(smooth);
        let metal = texture(&pbr.metalness);
        let main = rough.or(metal)?;
        let mut open = |map: Option<&ufbx::Texture>| {
            let map = map?;
            decode(&self.picture(map)?, &map.filename)
        };
        let (rough, metal) = (open(rough), open(metal));
        let size = [&rough, &metal]
            .into_iter()
            .flatten()
            .map(|image| image.dimensions());
        let (width, height) = size.max()?;
        let plane = |image: Option<DynamicImage>, otherwise: f64| match image {
            Some(image) if image.dimensions() == (width, height) => image.to_luma8(),
            Some(image) => {
                let filter = image::imageops::FilterType::Triangle;
                image.resize_exact(width, height, filter).to_luma8()
            }
            None => {
                let value = (otherwise.clamp(0.0, 1.0) * 255.0).round() as u8;
                image::GrayImage::from_pixel(width, height, image::Luma([value]))
            }
        };
        let is_smooth = smooth.is_some() && rough.is_some();
        let roughness = &pbr.roughness;
        let otherwise = if roughness.has_value {
            roughness.value_vec4.x
        } else {
            0.8
        };
        let rough = plane(rough, otherwise);
        let metal = plane(metal, pbr.metalness.value_vec4.x);
        let packed = image::RgbImage::from_fn(width, height, |x, y| {
            let rough = rough.get_pixel(x, y)[0];
            let rough = if is_smooth { 255 - rough } else { rough };
            image::Rgb([255, rough, metal.get_pixel(x, y)[0]])
        });
        let png = to_png(&packed.into())?;
        self.texture(main, png, mesh)
    }

    fn uv_set(&self, texture: &ufbx::Texture, mesh: &ufbx::Mesh) -> usize {
        let mut sets = mesh.uv_sets.iter();
        sets.position(|set| *set.name == *texture.uv_set)
            .unwrap_or(0)
    }

    /// The contents of a picture file, from inside the FBX file or next to it.
    fn picture(&mut self, texture: &ufbx::Texture) -> Option<Vec<u8>> {
        if !texture.content.is_empty() {
            return Some(texture.content.to_vec());
        }
        let name = last_part(&texture.filename);
        let given = self.files.get(&name.to_lowercase()).cloned();
        let found = given.or_else(|| {
            self.folder
                .and_then(|folder| {
                    places(folder, texture)
                        .into_iter()
                        .find(|path| path.is_file())
                })
                .and_then(|path| std::fs::read(path).ok())
        });
        if found.is_none() {
            self.warn(format!("The texture {name} is missing."));
            if !self.missing.contains(&name) {
                self.missing.push(name);
            }
        }
        found
    }

    /// Adds a texture, and gives what a material needs to refer to it.
    fn texture(
        &mut self,
        texture: &ufbx::Texture,
        bytes: Vec<u8>,
        mesh: &ufbx::Mesh,
    ) -> Option<Value> {
        if mesh.uv_sets.is_empty() {
            return None;
        }
        if texture.has_uv_transform {
            self.warn("Moved, turned or scaled textures are put back in their place.");
        }
        let name = last_part(&texture.filename);
        let image = match self.images.known.get(&bytes) {
            Some(known) => *known,
            None => {
                let image = self.image(&name, &bytes);
                self.images.known.insert(bytes, image);
                image
            }
        }?;
        let wrap = |mode| {
            if mode == ufbx::WrapMode::Clamp {
                33071
            } else {
                10497
            }
        };
        let sampler = json!({
            "magFilter": 9729,
            "minFilter": 9987,
            "wrapS": wrap(texture.wrap_u),
            "wrapT": wrap(texture.wrap_v),
        });
        let sampler = find_or_add(&mut self.images.samplers, sampler);
        let whole = json!({ "source": image, "sampler": sampler });
        let index = find_or_add(&mut self.images.textures, whole);
        let mut info = json!({ "index": index });
        let set = self.uv_set(texture, mesh);
        if set > 0 {
            info["texCoord"] = set.into();
        }
        Some(info)
    }

    fn image(&mut self, name: &str, bytes: &[u8]) -> Option<usize> {
        // glTF only takes these two.
        let (kind, view) = match image::guess_format(bytes) {
            Ok(ImageFormat::Png) => ("image/png", self.buffer.bytes(bytes, Use::Other)),
            Ok(ImageFormat::Jpeg) => ("image/jpeg", self.buffer.bytes(bytes, Use::Other)),
            _ => match decode(bytes, name).and_then(|image| to_png(&image)) {
                Some(png) => ("image/png", self.buffer.bytes(&png, Use::Other)),
                None => {
                    self.warn(format!(
                        "The texture {name} is of a kind that can't be read."
                    ));
                    return None;
                }
            },
        };
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        self.images.images.push(json!({
            "name": stem,
            "mimeType": kind,
            "bufferView": view,
        }));
        Some(self.images.images.len() - 1)
    }
}

fn find_or_add(list: &mut Vec<Value>, value: Value) -> usize {
    list.iter()
        .position(|other| *other == value)
        .unwrap_or_else(|| {
            list.push(value);
            list.len() - 1
        })
}

/// The end of a path from any system.
pub fn last_part(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

/// Where a picture may be. The paths in the file are those of its maker's computer.
fn places(folder: &Path, texture: &ufbx::Texture) -> Vec<PathBuf> {
    let name = last_part(&texture.filename);
    let relative = texture.relative_filename.replace('\\', "/");
    // Exporters put them in `model.fbm`.
    let parents = relative
        .rsplit('/')
        .nth(1)
        .map(|dir| folder.join(dir).join(&name));
    let mut places = vec![folder.join(&relative)];
    places.extend(parents);
    places.push(folder.join(&name));
    places.push(folder.join("textures").join(&name));
    places
}

fn decode(bytes: &[u8], name: &str) -> Option<DynamicImage> {
    image::load_from_memory(bytes).ok().or_else(|| {
        // TGA files have nothing at their start to know them by.
        let format = ImageFormat::from_path(name).ok()?;
        image::load_from_memory_with_format(bytes, format).ok()
    })
}

fn to_png(image: &DynamicImage) -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Puts a picture of the holes into the picture that has them.
fn with_alpha(base: &[u8], holes: &[u8], inverted: bool) -> Option<Vec<u8>> {
    let mut base = decode(base, "")?.to_rgba8();
    let holes = decode(holes, "")?;
    let has_alpha = holes.color().has_alpha() && holes.to_rgba8().pixels().any(|p| p[3] < 255);
    let holes = holes
        .resize_exact(
            base.width(),
            base.height(),
            image::imageops::FilterType::Triangle,
        )
        .to_rgba8();
    for (pixel, hole) in base.pixels_mut().zip(holes.pixels()) {
        pixel[3] = if has_alpha {
            hole[3]
        } else {
            let sum: u32 = hole.0[..3].iter().map(|&v| u32::from(v)).sum();
            let mean = (sum / 3) as u8;
            if inverted { 255 - mean } else { mean }
        };
    }
    to_png(&base.into())
}

/// Looks at the parts of the picture that are on the mesh. Files rarely say whether the
/// alpha in a picture means anything.
fn see_through(bytes: &[u8], seen: Seen, set: usize) -> Alpha {
    let (Some(uvs), Some(image)) = (seen.uvs.get(set), decode(bytes, "")) else {
        return Alpha::Solid;
    };
    if !image.color().has_alpha() {
        return Alpha::Solid;
    }
    let (width, height) = image.dimensions();
    let (mut all, mut clear, mut between) = (0usize, 0usize, 0usize);
    let image = image.to_rgba8();
    // Points inside of each triangle; its corners often lie on the edge of a hole.
    const INSIDE: [[f32; 3]; 4] = [
        [0.34, 0.33, 0.33],
        [0.6, 0.2, 0.2],
        [0.2, 0.6, 0.2],
        [0.2, 0.2, 0.6],
    ];
    for corners in seen.indices.as_chunks::<3>().0 {
        for part in INSIDE {
            let at = |axis: usize| {
                let sum: f32 = (0..3)
                    .map(|i| uvs[corners[i] as usize][axis] * part[i])
                    .sum();
                sum.rem_euclid(1.0)
            };
            let x = ((at(0) * width as f32) as u32).min(width - 1);
            let y = ((at(1) * height as f32) as u32).min(height - 1);
            all += 1;
            match image.get_pixel(x, y)[3] {
                0..=16 => clear += 1,
                17..=238 => between += 1,
                _ => {}
            }
        }
    }
    if (clear + between) * 200 < all {
        Alpha::Solid
    } else if between * 2 > all {
        // Glass, rather than hair or leaves.
        Alpha::Blend
    } else {
        Alpha::Cut
    }
}

/// Normal maps are light blue all over.
fn is_normal_map(bytes: &[u8]) -> bool {
    let Some(image) = decode(bytes, "") else {
        return false;
    };
    let small = image.thumbnail(32, 32).to_rgb8();
    let count = small.pixels().len().max(1) as f32;
    let mean = |i: usize| small.pixels().map(|p| f32::from(p[i])).sum::<f32>() / count;
    mean(2) > 180.0 && (90.0..165.0).contains(&mean(0)) && (90.0..165.0).contains(&mean(1))
}
