//! Shows Bevy's picture inside the gpui window.
//!
//! Where gpui draws with wgpu, Bevy draws into a texture on gpui's own device. While gpui
//! paints, that texture is copied into one gpui can place among its other elements.
//! Elsewhere Bevy has a device of its own, and its pictures travel through main memory.

use std::sync::Arc;

use anyhow::Result;

use gpui_kit::{Bounds, DevicePixels, DynamicTexture, Pixels, Window, point, size};
use gpui_wgpu::{WgpuContext, WgpuDynamicTexture};

use crate::{
    bridge::{Command, Content, Frame, Shared},
    copy::Copier,
    engine::Engine,
};

pub struct Viewport {
    shared: Arc<Shared>,
    /// Handed to Bevy when it starts.
    changed: Option<async_channel::Sender<()>>,
    engine: Option<Engine>,
    /// Commands from before Bevy was running.
    waiting: Vec<Command>,
    size: (u32, u32),
    picture: Option<Picture>,
    upload: Option<Upload>,
    /// sRGB colours in the middle of the backdrop and at its edge.
    pub backdrop: [[f32; 3]; 2],
    sent_backdrop: Option<[[f32; 3]; 2]>,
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

/// A picture that came through main memory.
struct Upload {
    texture: DynamicTexture,
    size: (u32, u32),
    serial: u64,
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
            upload: None,
            sent_backdrop: None,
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
        // None on Windows. The variable is there to try that path elsewhere.
        let gpu = gpui_wgpu::wgpu_context().filter(|_| std::env::var_os("QGLB_COPY").is_none());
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
        if self.sent_backdrop != Some(self.backdrop) {
            self.sent_backdrop = Some(self.backdrop);
            self.send(Command::Backdrop(self.backdrop));
        }
        if let Some(changed) = self.changed.take() {
            let engine = Engine::start(gpu.as_ref(), self.shared.clone(), changed)?;
            for command in self.waiting.drain(..) {
                engine.send(command);
            }
            self.engine = Some(engine);
        }

        let Some(frame) = self.shared.frame() else {
            return Ok(());
        };
        match (&frame.content, &gpu) {
            (Content::Shared(view), Some(gpu)) => {
                self.paint_shared(gpu, view, &frame, bounds, window)?;
            }
            (Content::Copied(pixels), _) => self.paint_copied(pixels, &frame, bounds, window)?,
            (Content::Shared(_), None) => anyhow::bail!("gpui no longer draws with wgpu"),
        }
        self.shared.mark_painted(frame.serial);
        Ok(())
    }

    fn paint_shared(
        &mut self,
        gpu: &WgpuContext,
        view: &gpui_wgpu::wgpu::TextureView,
        frame: &Frame,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) -> Result<()> {
        // Right after a resize the newest frame still has the old size; it is
        // stretched until the next one arrives.
        if self.picture.as_ref().is_none_or(|p| p.size != frame.size) {
            let copier = match self.picture.take() {
                Some(picture) => picture.copier,
                None => Copier::new(&gpu.device, gpu.color_texture_format()),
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
                        .copy(&gpu.device, &gpu.queue, view, self.backdrop, target);
                    Ok(())
                })?;
                picture.serial = frame.serial;
                picture.backdrop = self.backdrop;
            }
            picture.target.paint(window, bounds)?;
        }
        Ok(())
    }

    fn paint_copied(
        &mut self,
        pixels: &[u8],
        frame: &Frame,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) -> Result<()> {
        let whole = size(
            DevicePixels(frame.size.0 as i32),
            DevicePixels(frame.size.1 as i32),
        );
        let stride = frame.size.0 * 4;
        let texture = match &mut self.upload {
            Some(upload) if upload.size == frame.size => {
                if upload.serial != frame.serial {
                    let all = Bounds {
                        origin: point(DevicePixels(0), DevicePixels(0)),
                        size: whole,
                    };
                    window.update_dynamic_texture(upload.texture, all, pixels, stride)?;
                    upload.serial = frame.serial;
                }
                upload.texture
            }
            old => {
                let texture = window.create_dynamic_texture(whole, pixels, stride)?;
                let new = Upload {
                    texture,
                    size: frame.size,
                    serial: frame.serial,
                };
                if let Some(old) = old.replace(new) {
                    window.remove_dynamic_texture(old.texture);
                }
                texture
            }
        };
        window.paint_dynamic_texture(bounds, texture)
    }
}
