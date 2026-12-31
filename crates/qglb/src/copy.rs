//! Puts Bevy's picture on its backdrop, and fetches it from the GPU where gpui can't
//! reach it there. That is so on Windows, where gpui draws with Direct3D 11.

use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui_wgpu::wgpu;

const SHADER: &str = "
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;

struct Backdrop {
    inner: vec4<f32>,
    outer: vec4<f32>,
}
@group(0) @binding(2) var<uniform> backdrop: Backdrop;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// One triangle that covers the whole target.
@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Corner {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Corner(vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

@fragment
fn fragment(corner: Corner) -> @location(0) vec4<f32> {
    let front = textureSample(picture, smooth_sampler, corner.uv);
    let away = length((corner.uv - vec2(0.5, 0.42)) / vec2(0.75, 0.7));
    let back = mix(backdrop.inner.rgb, backdrop.outer.rgb, clamp(away, 0.0, 1.0));
    // The front has been multiplied by its alpha in linear light, then encoded.
    let sum = pow(front.rgb, vec3(2.2)) + pow(back, vec3(2.2)) * (1.0 - front.a);
    // A little noise hides the bands in a dark gradient.
    let noise = fract(sin(dot(corner.position.xy, vec2(12.9898, 78.233))) * 43758.5453) - 0.5;
    return vec4<f32>(pow(sum, vec3(1.0 / 2.2)) + noise / 255.0, 1.0);
}
";

/// Draws Bevy's picture over the backdrop.
pub struct Copier {
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    backdrop: wgpu::Buffer,
}

impl Copier {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewport_copy"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("viewport_copy"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let backdrop = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport_backdrop"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            sampler,
            backdrop,
        }
    }

    pub fn copy(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        from: &wgpu::TextureView,
        backdrop: [[f32; 3]; 2],
        to: &wgpu::TextureView,
    ) {
        let colors: Vec<u8> = backdrop
            .iter()
            .flat_map(|[r, g, b]| [*r, *g, *b, 1.0])
            .flat_map(f32::to_le_bytes)
            .collect();
        queue.write_buffer(&self.backdrop, 0, &colors);
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewport_copy"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(from),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.backdrop.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport_copy"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: to,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
    }
}

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

/// Fetches pictures of one size.
pub struct Fetcher {
    device: wgpu::Device,
    queue: wgpu::Queue,
    copier: Copier,
    target: wgpu::Texture,
    buffer: wgpu::Buffer,
    /// Rows in the buffer are a little longer than those of the picture.
    stride: u32,
    /// Memory of a picture that has been shown.
    spare: Option<Arc<Vec<u8>>>,
}

impl Fetcher {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) -> Self {
        let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        Self {
            device: device.clone(),
            queue: queue.clone(),
            copier: Copier::new(device, FORMAT),
            target: device.create_texture(&wgpu::TextureDescriptor {
                label: Some("viewport_fetch"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            }),
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("viewport_fetch"),
                size: u64::from(stride) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            stride,
            spare: None,
        }
    }

    /// Waits for the GPU, and returns tight rows of BGRA pixels.
    pub fn fetch(
        &mut self,
        from: &wgpu::TextureView,
        backdrop: [[f32; 3]; 2],
    ) -> Result<Arc<Vec<u8>>> {
        let to = self.target.create_view(&Default::default());
        self.copier
            .copy(&self.device, &self.queue, from, backdrop, &to);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.stride),
                    rows_per_image: None,
                },
            },
            self.target.size(),
        );
        self.queue.submit([encoder.finish()]);

        let (done, result) = std::sync::mpsc::channel();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |outcome| {
                let _ = done.send(outcome);
            });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .context("Waiting for the picture")?;
        result.recv()?.context("Reading the picture")?;

        let mut pixels = self
            .spare
            .take()
            .and_then(|spare| Arc::try_unwrap(spare).ok())
            .unwrap_or_default();
        pixels.clear();
        {
            let rows = self.buffer.slice(..).get_mapped_range()?;
            let row = self.target.width() as usize * 4;
            for line in rows.chunks_exact(self.stride as usize) {
                pixels.extend_from_slice(&line[..row]);
            }
        }
        self.buffer.unmap();
        Ok(Arc::new(pixels))
    }

    /// Takes back the memory of a picture, to be used for a later one.
    pub fn recycle(&mut self, pixels: Arc<Vec<u8>>) {
        self.spare = Some(pixels);
    }
}
