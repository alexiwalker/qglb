//! Orbit camera, moved by the UI: drags rotate or pan it, the wheel zooms.

use bevy::prelude::*;

const FIELD_OF_VIEW: f32 = 0.55;

#[derive(Component)]
pub struct OrbitCamera {
    pub focus: Vec3,
    pub radius: f32,
    pub yaw: f32,
    pub pitch: f32,
    /// The box last fitted, to fit it again when the viewport changes shape. Empty
    /// once the camera has been moved by hand.
    pub fitted: Option<(Vec3, Vec3)>,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            focus: Vec3::ZERO,
            radius: 5.0,
            yaw: 0.5,
            pitch: -0.16,
            fitted: None,
        }
    }
}

impl OrbitCamera {
    /// Moves so the box fills a picture of the given shape, seen from the current angle.
    /// Uses the box's outline rather than a sphere round it, so that tall and flat
    /// things fill the picture as well.
    pub fn fit(&mut self, (min, max): (Vec3, Vec3), aspect: f32, margin: f32) {
        let half = (max - min) * 0.5;
        let (sin, cos) = (self.yaw.sin().abs(), self.yaw.cos().abs());
        let width = cos * half.x + sin * half.z;
        let depth = sin * half.x + cos * half.z;
        let height = half.y * self.pitch.cos() + depth * self.pitch.abs().sin();
        self.focus = (min + max) * 0.5;
        self.radius = (height.max(width / aspect) * margin / (FIELD_OF_VIEW * 0.5).tan()
            + depth * 0.8)
            .max(1e-3);
    }

    /// Turns around the focus by a mouse movement in logical pixels.
    pub fn orbit(&mut self, delta: Vec2) {
        self.fitted = None;
        self.yaw -= delta.x * 0.008;
        self.pitch = (self.pitch - delta.y * 0.008).clamp(-1.5, 1.5);
    }

    /// Slides sideways by a mouse movement in logical pixels.
    pub fn pan(&mut self, delta: Vec2) {
        self.fitted = None;
        let rot = self.rotation();
        let scale = self.radius * 0.0008;
        self.focus += (rot * Vec3::X) * -delta.x * scale + (rot * Vec3::Y) * delta.y * scale;
    }

    /// Moves closer by a number of wheel steps.
    pub fn zoom(&mut self, steps: f32) {
        self.fitted = None;
        self.radius = (self.radius * 0.88f32.powf(steps)).max(1e-4);
    }

    fn rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
    }

    pub fn transform(&self) -> Transform {
        let rotation = self.rotation();
        Transform::from_translation(self.focus + rotation * Vec3::Z * self.radius)
            .with_rotation(rotation)
    }

    pub fn projection(&self) -> Projection {
        // Keep depth precision sensible for both tiny and huge models.
        Projection::Perspective(PerspectiveProjection {
            fov: FIELD_OF_VIEW,
            near: (self.radius * 0.005).max(1e-5),
            far: self.radius * 1000.0,
            ..default()
        })
    }
}

pub fn apply_orbit(
    mut cameras: Query<(&OrbitCamera, &mut Transform, &mut Projection), Changed<OrbitCamera>>,
) {
    for (orbit, mut transform, mut projection) in &mut cameras {
        *transform = orbit.transform();
        *projection = orbit.projection();
    }
}
