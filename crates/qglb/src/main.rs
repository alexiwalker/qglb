//! qglb — a minimal glTF / GLB viewer.
//!
//! Usage: `qglb [path/to/model.glb | path/to/folder]`

mod animation;
mod browser;
mod camera;
mod model;
mod ui;

use std::path::PathBuf;

use bevy::{
    asset::UnapprovedPathMode,
    audio::AudioPlugin,
    log::{Level, LogPlugin},
    camera::{CameraOutputMode, visibility::RenderLayers},
    prelude::*,
    render::render_resource::BlendState,
};
use bevy_egui::{EguiGlobalSettings, EguiPlugin, EguiPrimaryContextPass, PrimaryEguiContext};

use browser::Browser;
use camera::OrbitCamera;
use model::Viewer;

fn main() {
    let arg = std::env::args_os().nth(1).map(PathBuf::from);
    let (start_dir, start_file) = browser::resolve_start(arg);

    App::new()
        .insert_resource(ClearColor(Color::srgb(0.12, 0.12, 0.14)))
        .insert_resource(GlobalAmbientLight {
            color: Color::WHITE,
            brightness: 400.0,
            ..default()
        })
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "qglb".into(),
                        ..default()
                    }),
                    ..default()
                })
                .set(AssetPlugin {
                    // We load models from arbitrary absolute paths, not just `assets/`.
                    unapproved_path_mode: UnapprovedPathMode::Allow,
                    ..default()
                })
                // Quiet startup: only warnings and errors. `RUST_LOG=info` still overrides this.
                .set(LogPlugin {
                    level: Level::WARN,
                    filter: "wgpu=error,naga=error".into(),
                    ..default()
                })
                // No sound in a model viewer; also avoids ALSA chatter on Linux.
                .disable::<AudioPlugin>(),
        )
        .add_plugins(EguiPlugin::default())
        .insert_resource(Browser::new(start_dir))
        .insert_resource(Viewer {
            pending_load: start_file,
            ..default()
        })
        .init_resource::<camera::ViewportRect>()
        .init_resource::<animation::AnimLibrary>()
        .init_resource::<animation::ModelAnim>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                browser::handle_file_drop,
                model::process_load_request,
                model::spawn_scene_when_loaded,
                model::frame_model,
                animation::scan_folder,
                animation::index_model,
                animation::apply_animation,
                camera::orbit_input,
                camera::apply_orbit,
            )
                .chain(),
        )
        .add_systems(EguiPrimaryContextPass, ui::ui_system)
        .run();
}

fn setup(mut commands: Commands, mut egui_settings: ResMut<EguiGlobalSettings>) {
    // The 3D camera gets a viewport between the side panels, so egui needs its own
    // full-window camera instead of attaching to the 3D one.
    egui_settings.auto_create_primary_context = false;

    commands
        .spawn((Camera3d::default(), OrbitCamera::default()))
        .with_children(|cam| {
            // Headlight: follows the camera so the model is always lit from the viewer's side.
            cam.spawn((
                DirectionalLight {
                    illuminance: 6_000.0,
                    shadow_maps_enabled: true,
                    ..default()
                },
                Transform::from_xyz(-1.0, 1.5, 1.0).looking_at(Vec3::ZERO, Vec3::Y),
            ));
        });

    commands.spawn((
        PrimaryEguiContext,
        Camera2d,
        RenderLayers::none(),
        Camera {
            order: 1,
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
    ));
}
