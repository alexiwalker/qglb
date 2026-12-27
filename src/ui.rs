//! egui panels: folder browser (left), glTF structure (right), viewport in between.

use bevy::{
    animation::{ActiveAnimation, RepeatAnimation},
    camera::Viewport, gltf::Gltf, prelude::*, window::PrimaryWindow,
};
use bevy_egui::{
    EguiContexts,
    egui::{self, LayerId, RichText, Ui, UiBuilder, collapsing_header::CollapsingState},
};

use crate::{
    animation::{AnimLibrary, ModelAnim},
    browser::Browser,
    camera::{OrbitCamera, ViewportRect},
    model::Viewer,
};

type NodeData<'a> = (
    Option<&'a Name>,
    Option<&'a Children>,
    Has<Mesh3d>,
    Has<PointLight>,
    Has<SpotLight>,
    Has<DirectionalLight>,
    Has<Camera>,
);

#[allow(clippy::too_many_arguments)]
pub fn ui_system(
    mut contexts: EguiContexts,
    mut browser: ResMut<Browser>,
    mut viewer: ResMut<Viewer>,
    mut viewport_rect: ResMut<ViewportRect>,
    gltfs: Res<Assets<Gltf>>,
    nodes: Query<NodeData>,
    mut visibility: Query<&mut Visibility>,
    mut camera: Single<&mut Camera, With<OrbitCamera>>,
    window: Single<&Window, With<PrimaryWindow>>,
    mut anim: ResMut<ModelAnim>,
    library: Res<AnimLibrary>,
    mut players: Query<&mut AnimationPlayer>,
    clips: Res<Assets<AnimationClip>>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    let mut root_ui = Ui::new(
        ctx.clone(),
        "root".into(),
        UiBuilder::new()
            .layer_id(LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );

    let left = egui::Panel::left("browser")
        .resizable(true)
        .default_size(240.0)
        .show(&mut root_ui, |ui| browser_panel(ui, &mut browser, &mut viewer))
        .response
        .rect;

    let right = egui::Panel::right("structure")
        .resizable(true)
        .default_size(300.0)
        .show(&mut root_ui, |ui| {
            structure_panel(
                ui,
                &mut viewer,
                &gltfs,
                &nodes,
                &mut visibility,
                &mut AnimUi {
                    anim: &mut anim,
                    library: &library,
                    browser: &browser,
                    players: &mut players,
                    clips: &clips,
                },
            )
        })
        .response
        .rect;

    // Status overlay in the viewport.
    let full = ctx.viewport_rect();
    let view = egui::Rect::from_min_max(
        egui::pos2(left.right(), full.top()),
        egui::pos2(right.left(), full.bottom()),
    );
    if let Some(msg) = viewport_message(&viewer) {
        egui::Area::new("status".into())
            .fixed_pos(view.left_top() + egui::vec2(12.0, 10.0))
            .order(egui::Order::Background)
            .show(ctx, |ui| ui.label(msg));
    }

    // Fit the 3D camera to the gap between the panels.
    viewport_rect.0 = Some(Rect::new(view.left(), view.top(), view.right(), view.bottom()));
    let scale = window.scale_factor();
    let win = UVec2::new(window.physical_width(), window.physical_height());
    let pos = UVec2::new((view.left() * scale) as u32, (view.top() * scale) as u32).min(win);
    let size = UVec2::new(
        ((view.width() * scale) as u32).min(win.x - pos.x),
        ((view.height() * scale) as u32).min(win.y - pos.y),
    );
    if size.x > 0 && size.y > 0 {
        camera.viewport = Some(Viewport {
            physical_position: pos,
            physical_size: size,
            ..default()
        });
    }
    Ok(())
}

fn viewport_message(viewer: &Viewer) -> Option<RichText> {
    if let Some(err) = &viewer.error {
        return Some(RichText::new(format!("⚠ {err}")).color(egui::Color32::LIGHT_RED));
    }
    if viewer.current_file.is_none() {
        return Some(RichText::new("Select a .glb / .gltf file on the left, or drop one here"));
    }
    if viewer.needs_spawn {
        return Some(RichText::new("Loading…"));
    }
    None
}

fn browser_panel(ui: &mut Ui, browser: &mut Browser, viewer: &mut Viewer) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let parent = browser.dir.parent().map(|p| p.to_path_buf());
        if ui
            .add_enabled(parent.is_some(), egui::Button::new("⬆"))
            .on_hover_text("Parent folder")
            .clicked()
            && let Some(parent) = parent
        {
            browser.navigate(parent);
        }
        if ui.button("⟳").on_hover_text("Refresh").clicked() {
            browser.refresh();
        }
        let name = browser
            .dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| browser.dir.display().to_string());
        ui.strong(name).on_hover_text(browser.dir.display().to_string());
    });
    ui.separator();

    if let Some(err) = &browser.error {
        ui.colored_label(egui::Color32::LIGHT_RED, err);
    }

    // Up/Down steps through the model files in this folder (skipping sub-folders).
    let active = viewer
        .pending_load
        .clone()
        .or_else(|| viewer.current_file.clone());
    let mut scroll_to_active = false;
    if !ui.ctx().egui_wants_keyboard_input() {
        let step = ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                1
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                -1
            } else {
                0
            }
        });
        if step != 0 {
            let files: Vec<_> = browser.entries.iter().filter(|e| !e.is_dir).collect();
            let current = files.iter().position(|e| Some(&e.path) == active.as_ref());
            let next = match current {
                Some(i) => i.saturating_add_signed(step).min(files.len().saturating_sub(1)),
                None if step > 0 => 0,
                None => files.len().saturating_sub(1),
            };
            if let Some(entry) = files.get(next)
                && Some(&entry.path) != active.as_ref()
            {
                viewer.pending_load = Some(entry.path.clone());
                scroll_to_active = true;
            }
        }
    }
    let active = viewer
        .pending_load
        .clone()
        .or_else(|| viewer.current_file.clone());

    let mut navigate_to = None;
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        if browser.entries.is_empty() && browser.error.is_none() {
            ui.weak("No folders or glTF files here");
        }
        for entry in &browser.entries {
            if entry.is_dir {
                if ui
                    .selectable_label(false, format!("📁 {}", entry.name))
                    .clicked()
                {
                    navigate_to = Some(entry.path.clone());
                }
            } else {
                let selected = active.as_ref() == Some(&entry.path);
                let response = ui.selectable_label(selected, format!("🗋 {}", entry.name));
                if selected && scroll_to_active {
                    response.scroll_to_me(None);
                }
                if response.clicked() && !selected {
                    viewer.pending_load = Some(entry.path.clone());
                }
            }
        }
    });
    if let Some(dir) = navigate_to {
        browser.navigate(dir);
    }
}

fn structure_panel(
    ui: &mut Ui,
    viewer: &mut Viewer,
    gltfs: &Assets<Gltf>,
    nodes: &Query<NodeData>,
    visibility: &mut Query<&mut Visibility>,
    anim_ui: &mut AnimUi,
) {
    ui.add_space(4.0);
    let Some(gltf) = viewer.gltf.as_ref().and_then(|h| gltfs.get(h)) else {
        ui.weak("No model loaded");
        return;
    };

    if let Some(file) = viewer.current_file.as_ref().and_then(|f| f.file_name()) {
        ui.strong(file.to_string_lossy());
    }
    egui::Grid::new("stats").num_columns(2).show(ui, |ui| {
        for (label, n) in [
            ("Scenes", gltf.scenes.len()),
            ("Nodes", gltf.nodes.len()),
            ("Meshes", gltf.meshes.len()),
            ("Materials", gltf.materials.len()),
            ("Skins", gltf.skins.len()),
            ("Animations", gltf.animations.len()),
        ] {
            ui.weak(label);
            ui.label(n.to_string());
            ui.end_row();
        }
    });

    // Scene picker (only interesting when the file has more than one).
    if gltf.scenes.len() > 1 {
        let current = viewer.scene_index.unwrap_or(0);
        let scene_name = |i: usize| {
            gltf.named_scenes
                .iter()
                .find(|(_, h)| **h == gltf.scenes[i])
                .map(|(n, _)| format!("{i}: {n}"))
                .unwrap_or_else(|| format!("Scene {i}"))
        };
        let mut picked = current;
        egui::ComboBox::from_label("Scene")
            .selected_text(scene_name(current))
            .show_ui(ui, |ui| {
                for i in 0..gltf.scenes.len() {
                    ui.selectable_value(&mut picked, i, scene_name(i));
                }
            });
        if picked != current {
            viewer.select_scene(picked);
        }
    }

    ui.separator();
    animation_section(ui, viewer, gltf, anim_ui);

    ui.separator();
    let Some(root) = viewer.root else {
        return;
    };
    let top: Vec<Entity> = nodes
        .get(root)
        .ok()
        .and_then(|n| n.1)
        .map(|c| c.iter().collect())
        .unwrap_or_default();

    ui.horizontal(|ui| {
        if ui.small_button("Show all").clicked() {
            set_all(root, nodes, visibility, Visibility::Inherited);
        }
        if ui.small_button("Hide all").clicked() {
            set_all(root, nodes, visibility, Visibility::Hidden);
        }
        if ui.small_button("Frame (F)").clicked() {
            viewer.framing_wait = Some(0);
        }
    });

    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
        if top.is_empty() {
            ui.weak("Scene is empty (or still spawning)");
        }
        for entity in top {
            node_ui(ui, entity, nodes, visibility, true, 0);
        }
    });
}

fn node_ui(
    ui: &mut Ui,
    entity: Entity,
    nodes: &Query<NodeData>,
    visibility: &mut Query<&mut Visibility>,
    parent_visible: bool,
    depth: usize,
) {
    let Ok((name, children, mesh, point, spot, dir, cam)) = nodes.get(entity) else {
        return;
    };
    let label = name
        .map(|n| n.as_str().to_owned())
        .unwrap_or_else(|| format!("<{entity}>"));
    let kind = if mesh {
        Some("mesh")
    } else if point || spot || dir {
        Some("light")
    } else if cam {
        Some("camera")
    } else {
        None
    };

    let mut visible = visibility
        .get(entity)
        .map(|v| *v != Visibility::Hidden)
        .unwrap_or(true);
    let effective = parent_visible && visible;

    let mut header = |ui: &mut Ui| {
        let text = if effective {
            RichText::new(&label)
        } else {
            RichText::new(&label).weak()
        };
        if ui.checkbox(&mut visible, text).changed()
            && let Ok(mut v) = visibility.get_mut(entity)
        {
            *v = if visible {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
        if let Some(kind) = kind {
            ui.weak(kind);
        }
    };

    let kids: Vec<Entity> = children.map(|c| c.iter().collect()).unwrap_or_default();
    if kids.is_empty() {
        ui.horizontal(|ui| {
            // Line leaves up with collapsible siblings (which have an arrow).
            ui.add_space(ui.spacing().indent);
            header(ui);
        });
    } else {
        let id = ui.make_persistent_id(entity);
        CollapsingState::load_with_default_open(ui.ctx(), id, depth < 2)
            .show_header(ui, header)
            .body(|ui| {
                for child in kids {
                    node_ui(ui, child, nodes, visibility, effective, depth + 1);
                }
            });
    }
}

fn set_all(
    root: Entity,
    nodes: &Query<NodeData>,
    visibility: &mut Query<&mut Visibility>,
    value: Visibility,
) {
    let Ok((_, Some(children), ..)) = nodes.get(root) else {
        return;
    };
    for child in children.iter() {
        if let Ok(mut v) = visibility.get_mut(child) {
            *v = value;
        }
        if value == Visibility::Inherited {
            set_all(child, nodes, visibility, value);
        }
    }
}

pub struct AnimUi<'a, 'w, 's, 'p> {
    anim: &'a mut ModelAnim,
    library: &'a AnimLibrary,
    browser: &'a Browser,
    players: &'a mut Query<'w, 's, &'p mut AnimationPlayer>,
    clips: &'a Assets<AnimationClip>,
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn animation_section(ui: &mut Ui, viewer: &mut Viewer, gltf: &Gltf, a: &mut AnimUi) {
    let own: Vec<(usize, String, f32)> = gltf
        .animations
        .iter()
        .enumerate()
        .map(|(i, clip)| {
            let name = gltf
                .named_animations
                .iter()
                .find(|(_, h)| *h == clip)
                .map(|(n, _)| n.to_string())
                .unwrap_or_else(|| format!("Animation {i}"));
            let duration = a.clips.get(clip).map(|c| c.duration()).unwrap_or(0.0);
            (i, name, duration)
        })
        .collect();

    // Compatible animations from other files in the folder.
    let current = viewer.current_file.clone();
    let mut external = Vec::new();
    if a.anim.rigged {
        for entry in a.browser.entries.iter().filter(|e| !e.is_dir) {
            if Some(&entry.path) == current.as_ref() {
                continue;
            }
            let Some(scan) = a.library.get(&entry.path) else {
                continue;
            };
            let anims: Vec<_> = scan
                .animations
                .iter()
                .filter(|an| a.anim.is_compatible(&an.targets))
                .map(|an| (an.index, an.name.clone(), an.duration))
                .collect();
            if !anims.is_empty() {
                external.push((entry.path.clone(), !scan.has_meshes, anims));
            }
        }
    }

    if own.is_empty() && !a.anim.rigged {
        ui.weak("No animations");
        return;
    }

    egui::CollapsingHeader::new(RichText::new("Animations").strong())
        .default_open(true)
        .show(ui, |ui| {
            if let Some(err) = &a.anim.error {
                ui.colored_label(egui::Color32::LIGHT_RED, err);
            }
            playback_controls(ui, viewer, a);

            egui::ScrollArea::vertical()
                .id_salt("anim_list")
                .max_height(280.0)
                .show(ui, |ui| {
                    let playing = a.anim.playing.as_ref().map(|p| (p.file.clone(), p.index));
                    let mut request = None;
                    let mut row = |ui: &mut Ui, path: &std::path::PathBuf, i: usize, name: &str, dur: f32| {
                        let active = playing.as_ref() == Some(&(path.clone(), i));
                        ui.horizontal(|ui| {
                            if ui.selectable_label(active, name).clicked() {
                                request = Some((path.clone(), i));
                            }
                            if dur > 0.0 {
                                ui.weak(format!("{dur:.1}s"));
                            }
                        });
                    };

                    if let Some(path) = &current
                        && !own.is_empty()
                    {
                        ui.weak("In this file");
                        for (i, name, dur) in &own {
                            row(ui, path, *i, name, *dur);
                        }
                    }

                    if a.anim.rigged {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.weak("From this folder");
                            if a.library.scanning() > 0 {
                                ui.spinner();
                            }
                        });
                        if external.is_empty() && a.library.scanning() == 0 {
                            ui.weak("  none compatible");
                        }
                        for (path, anim_only, anims) in &external {
                            let id = ui.make_persistent_id(("anim_file", path));
                            CollapsingState::load_with_default_open(ui.ctx(), id, true)
                                .show_header(ui, |ui| {
                                    ui.label(format!("🗋 {}", file_name(path)));
                                    if *anim_only {
                                        ui.weak("anim only");
                                    }
                                })
                                .body(|ui| {
                                    for (i, name, dur) in anims {
                                        row(ui, path, *i, name, *dur);
                                    }
                                });
                        }
                    }
                    if let Some(req) = request {
                        a.anim.request = Some(req);
                    }
                });
        });
}

fn playback_controls(ui: &mut Ui, viewer: &mut Viewer, a: &mut AnimUi) {
    let Some(playing) = &a.anim.playing else {
        if a.anim.request.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak("Loading animation…");
            });
        }
        return;
    };
    let node = playing.node;
    let duration = a.clips.get(&playing.clip).map(|c| c.duration()).unwrap_or(0.0);
    let external = viewer.current_file.as_ref() != Some(&playing.file);

    ui.horizontal(|ui| {
        ui.strong(&playing.name);
        if external {
            ui.weak(format!("from {}", file_name(&playing.file)));
        }
    });

    let state = a.anim.players.first().and_then(|&e| {
        a.players
            .get(e)
            .ok()
            .and_then(|p| p.animation(node).map(|an| (an.is_paused(), an.is_finished(), an.seek_time())))
    });
    let (paused, finished, time) = state.unwrap_or((true, true, 0.0));

    let mut action: Option<AnimAction> = None;
    ui.horizontal(|ui| {
        let icon = if paused || finished { "▶" } else { "⏸" };
        if ui.button(icon).clicked() {
            action = Some(if finished {
                AnimAction::Replay
            } else if paused {
                AnimAction::Resume
            } else {
                AnimAction::Pause
            });
        }
        if ui
            .button("⏹")
            .on_hover_text("Stop and restore the rest pose")
            .clicked()
        {
            a.anim.playing = None;
            viewer.respawn();
        }
        if ui.checkbox(&mut a.anim.looping, "Loop").changed() {
            let repeat = if a.anim.looping {
                RepeatAnimation::Forever
            } else {
                RepeatAnimation::Never
            };
            action = Some(AnimAction::Repeat(repeat));
        }
    });

    let mut t = time.min(duration.max(0.0));
    ui.horizontal(|ui| {
        if ui
            .add(egui::Slider::new(&mut t, 0.0..=duration.max(0.001)).show_value(false))
            .changed()
        {
            action = Some(AnimAction::Seek(t));
        }
        ui.weak(format!("{t:.2} / {duration:.2}s"));
    });
    ui.horizontal(|ui| {
        if ui
            .add(egui::Slider::new(&mut a.anim.speed, 0.0..=3.0).text("speed"))
            .changed()
        {
            action = Some(AnimAction::Speed(a.anim.speed));
        }
    });

    if let Some(action) = action {
        for &e in &a.anim.players {
            if let Ok(mut player) = a.players.get_mut(e)
                && let Some(an) = player.animation_mut(node)
            {
                action.apply(an);
            }
        }
    }
    ui.add_space(4.0);
}

#[derive(Clone, Copy)]
enum AnimAction {
    Replay,
    Resume,
    Pause,
    Repeat(RepeatAnimation),
    Seek(f32),
    Speed(f32),
}

impl AnimAction {
    fn apply(self, an: &mut ActiveAnimation) {
        match self {
            Self::Replay => {
                an.replay();
                an.resume();
            }
            Self::Resume => {
                an.resume();
            }
            Self::Pause => {
                an.pause();
            }
            Self::Repeat(r) => {
                an.set_repeat(r);
            }
            Self::Seek(t) => {
                an.seek_to(t);
            }
            Self::Speed(v) => {
                an.set_speed(v);
            }
        }
    }
}
