//! Shows Bevy's picture inside the gpui window.
//!
//! Bevy draws into a texture on gpui's own wgpu device. While gpui paints, that
//! texture is copied into one gpui can place among its other elements.

use std::sync::Arc;

use anyhow::Result;
use gpui_kit::{Bounds, DevicePixels, Pixels, Window, size};
use gpui_wgpu::{WgpuContext, WgpuDynamicTexture, wgpu};

use crate::{
    bridge::{Command, Shared},
    engine::Engine,
};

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

pub struct Viewport {
    shared: Arc<Shared>,
    /// Handed to Bevy when it starts.
    changed: Option<async_channel::Sender<()>>,
    engine: Option<Engine>,
    /// Commands from before Bevy was running.
    waiting: Vec<Command>,
    size: (u32, u32),
    picture: Option<Picture>,
    /// sRGB colours in the middle of the backdrop and at its edge.
    pub backdrop: [[f32; 3]; 2],
    /// Why there is no picture, if something went wrong.
    pub error: Option<String>,
}

struct Picture {
    copier: Copier,
    target: WgpuDynamicTexture,
    size: (u32, u32),
    serial: u64,
    backdrop: [[f32; 3]; 2],
}

impl Viewport {
    pub fn new(shared: Arc<Shared>, changed: async_channel::Sender<()>) -> Self {
        Self {
            shared,
            changed: Some(changed),
            engine: None,
            waiting: Vec::new(),
            size: (0, 0),
            picture: None,
            backdrop: Default::default(),
            error: None,
        }
    }

    pub fn send(&mut self, command: Command) {
        match &self.engine {
            Some(engine) => engine.send(command),
            None => self.waiting.push(command),
        }
    }

    pub fn stop(&mut self) {
        self.picture = None;
        self.engine = None;
    }

    pub fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        if self.error.is_none()
            && let Err(error) = self.try_paint(bounds, window)
        {
            self.error = Some(format!("{error:#}"));
            window.refresh();
        }
    }

    fn try_paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Result<()> {
        let gpu = gpui_wgpu::wgpu_context()
            .ok_or_else(|| anyhow::anyhow!("This window isn't drawn with wgpu"))?;
        let scale = window.scale_factor();
        let device_size = |length: Pixels| (f32::from(length) * scale).round().max(1.0) as u32;
        let wanted = (
            device_size(bounds.size.width),
            device_size(bounds.size.height),
        );
        if wanted != self.size {
            self.size = wanted;
            self.send(Command::Resize(wanted.0, wanted.1));
        }
        if let Some(changed) = self.changed.take() {
            let engine = Engine::start(&gpu, self.shared.clone(), changed)?;
            for command in self.waiting.drain(..) {
                engine.send(command);
            }
            self.engine = Some(engine);
        }

        let Some(frame) = self.shared.frame() else {
            return Ok(());
        };
        // Right after a resize the newest frame still has the old size; it is
        // stretched until the next one arrives.
        if self.picture.as_ref().is_none_or(|p| p.size != frame.size) {
            let copier = match self.picture.take() {
                Some(picture) => picture.copier,
                None => Copier::new(&gpu),
            };
            self.picture = Some(Picture {
                copier,
                target: gpu.create_dynamic_texture(size(
                    DevicePixels(frame.size.0 as i32),
                    DevicePixels(frame.size.1 as i32),
                ))?,
                size: frame.size,
                serial: 0,
                backdrop: self.backdrop,
            });
        }
        if let Some(picture) = &mut self.picture {
            if picture.serial != frame.serial || picture.backdrop != self.backdrop {
                picture.target.render(window, |target| {
                    picture
                        .copier
                        .copy(&gpu, &frame.view, self.backdrop, target);
                    Ok(())
                })?;
                picture.serial = frame.serial;
                picture.backdrop = self.backdrop;
            }
            picture.target.paint(window, bounds)?;
        }
        self.shared.mark_painted(frame.serial);
        Ok(())
    }
}

struct Copier {
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    backdrop: wgpu::Buffer,
}

impl Copier {
    fn new(gpu: &WgpuContext) -> Self {
        let shader = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("viewport_copy"),
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            });
        let pipeline = gpu
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
                    targets: &[Some(gpu.color_texture_format().into())],
                }),
                multiview_mask: None,
                cache: None,
            });
        let sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let backdrop = gpu.device.create_buffer(&wgpu::BufferDescriptor {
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

    fn copy(
        &self,
        gpu: &WgpuContext,
        from: &wgpu::TextureView,
        backdrop: [[f32; 3]; 2],
        to: &wgpu::TextureView,
    ) {
        let colors: Vec<u8> = backdrop
            .iter()
            .flat_map(|[r, g, b]| [*r, *g, *b, 1.0])
            .flat_map(f32::to_le_bytes)
            .collect();
        gpu.queue.write_buffer(&self.backdrop, 0, &colors);
        let bindings = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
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
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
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
        gpu.queue.submit([encoder.finish()]);
    }
}
