//! Orbit camera: left-drag rotates, right/middle-drag pans, wheel zooms.

use bevy::{
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit},
    prelude::*,
    window::PrimaryWindow,
};

#[derive(Component)]
pub struct OrbitCamera {
    pub focus: Vec3,
    pub radius: f32,
    pub yaw: f32,
    pub pitch: f32,
    dragging: bool,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            focus: Vec3::ZERO,
            radius: 5.0,
            yaw: 0.6,
            pitch: -0.4,
            dragging: false,
        }
    }
}

impl OrbitCamera {
    pub fn frame(&mut self, center: Vec3, radius: f32) {
        self.focus = center;
        // Distance at which a sphere of `radius` fits a ~45° vertical FOV, with some margin.
        self.radius = (radius / (std::f32::consts::FRAC_PI_8).sin() * 1.1).max(0.01);
        self.yaw = 0.6;
        self.pitch = -0.4;
    }
}

/// The 3D viewport area in logical window coordinates, written by the UI each frame.
#[derive(Resource, Default)]
pub struct ViewportRect(pub Option<Rect>);

pub fn orbit_input(
    mut cam: Single<&mut OrbitCamera>,
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    window: Single<&Window, With<PrimaryWindow>>,
    viewport: Res<ViewportRect>,
) {
    let over_viewport = match (window.cursor_position(), viewport.0) {
        (Some(pos), Some(rect)) => rect.contains(pos),
        _ => false,
    };

    let any = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
    if buttons.any_just_pressed(any) && over_viewport {
        cam.dragging = true;
    }
    if !buttons.any_pressed(any) {
        cam.dragging = false;
    }

    let delta = motion.delta;
    if cam.dragging && delta != Vec2::ZERO {
        if buttons.pressed(MouseButton::Left) {
            cam.yaw -= delta.x * 0.006;
            cam.pitch = (cam.pitch - delta.y * 0.006).clamp(-1.55, 1.55);
        } else {
            let rot = rotation(&cam);
            let scale = cam.radius * 0.0015;
            let pan = (rot * Vec3::X) * -delta.x * scale + (rot * Vec3::Y) * delta.y * scale;
            cam.focus += pan;
        }
    }

    if over_viewport && scroll.delta.y != 0.0 {
        let steps = match scroll.unit {
            MouseScrollUnit::Line => scroll.delta.y,
            MouseScrollUnit::Pixel => scroll.delta.y / 40.0,
        };
        cam.radius = (cam.radius * 0.88f32.powf(steps)).max(1e-4);
    }
}

fn rotation(cam: &OrbitCamera) -> Quat {
    Quat::from_euler(EulerRot::YXZ, cam.yaw, cam.pitch, 0.0)
}

pub fn apply_orbit(mut q: Single<(&OrbitCamera, &mut Transform, &mut Projection)>) {
    let (cam, ref mut transform, ref mut projection) = *q;
    let rot = rotation(cam);
    transform.rotation = rot;
    transform.translation = cam.focus + rot * Vec3::Z * cam.radius;

    // Keep depth precision sensible for both tiny and huge models.
    if let Projection::Perspective(p) = projection.as_mut() {
        p.near = (cam.radius * 0.005).max(1e-5);
        p.far = cam.radius * 1000.0;
    }
}
