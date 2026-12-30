//! Bevy without a window, on its own thread. It draws with gpui's wgpu device if there is
//! one, and otherwise opens its own.

use std::{
    sync::{
        Arc,
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    thread::JoinHandle,
    time::Duration,
};

use bevy::{
    animation::ActiveAnimation,
    app::{AnimationSystems, PluginsState, TerminalCtrlCHandlerPlugin},
    asset::UnapprovedPathMode,
    audio::AudioPlugin,
    camera::{ManualTextureViewHandle, RenderTarget, visibility::RenderLayers},
    gltf::Gltf,
    log::LogPlugin,
    prelude::*,
    render::{
        RenderApp, RenderPlugin,
        pipelined_rendering::PipelinedRenderingPlugin,
        render_resource::PipelineCache,
        renderer::{RenderAdapter, RenderAdapterInfo, RenderDevice, RenderInstance, RenderQueue},
        settings::RenderCreation,
        texture::{ManualTextureView, ManualTextureViews},
    },
    window::ExitCondition,
    winit::WinitPlugin,
};
use gpui_wgpu::{WgpuContext, wgpu};

use crate::{
    animation::{self, ModelAnim, Request},
    bridge::{
        Command, Content, Frame, GuestState, MOST_MODELS, Node, NodeKind, Playback, Shared,
        Snapshot,
    },
    camera::{self, OrbitCamera},
    copy::Fetcher,
    guests::{self, Follower, Guests, Place},
    look::{self, Look, LookPlugin, Pointing},
    model::{self, Helper, Viewer, children},
    studio::{self, Compiling, Studio},
};

const TARGET: ManualTextureViewHandle = ManualTextureViewHandle(1);

/// Frames drawn after the last change before Bevy goes to sleep, so that work
/// spread over several frames (uploads, bounds, shadows) gets to the screen.
const SETTLE_FRAMES: u32 = 10;

/// The running Bevy thread. Dropping it stops the thread.
pub struct Engine {
    commands: Option<Sender<Command>>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    /// `changed` gets a message whenever `shared` holds something new, and closes
    /// if Bevy stops.
    pub fn start(
        gpu: Option<&WgpuContext>,
        shared: Arc<Shared>,
        changed: async_channel::Sender<()>,
    ) -> std::io::Result<Self> {
        let (commands, inbox) = channel();
        let own_device = gpu.is_none();
        let creation = gpu.map_or_else(RenderCreation::default, |gpu| {
            RenderCreation::manual(
                RenderDevice::from((*gpu.device).clone()),
                RenderQueue::new((*gpu.queue).clone()),
                RenderAdapterInfo::new(gpu.adapter.get_info()),
                RenderAdapter::new(gpu.adapter.clone()),
                RenderInstance::new(gpu.instance.clone()),
            )
        });
        let thread = std::thread::Builder::new()
            .name("bevy".into())
            .spawn(move || run(creation, own_device, inbox, shared, changed))?;
        Ok(Self {
            commands: Some(commands),
            thread: Some(thread),
        })
    }

    pub fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            // Fails only once Bevy has stopped, which the UI hears about separately.
            let _ = commands.send(command);
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Bevy must let go of the device before gpui tears it down.
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn build(creation: RenderCreation) -> App {
    let mut app = App::new();
    app.insert_resource(GlobalAmbientLight {
        color: Color::WHITE,
        brightness: 0.0,
        ..default()
    })
    .add_plugins(
        DefaultPlugins
            .build()
            .set(RenderPlugin {
                render_creation: creation,
                ..default()
            })
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(AssetPlugin {
                // We load models from arbitrary absolute paths, not just `assets/`.
                unapproved_path_mode: UnapprovedPathMode::Allow,
                ..default()
            })
            // main.rs has set that up already.
            .disable::<LogPlugin>()
            // gpui owns the window and the event loop.
            .disable::<WinitPlugin>()
            .disable::<TerminalCtrlCHandlerPlugin>()
            // A frame must be on the GPU queue by the time `App::update` returns.
            .disable::<PipelinedRenderingPlugin>()
            .disable::<AudioPlugin>(),
    )
    .init_resource::<Viewer>()
    .init_resource::<ModelAnim>()
    .init_resource::<Guests>()
    .init_resource::<Studio>()
    .init_resource::<Compiling>()
    // The viewport puts the backdrop behind the picture.
    .insert_resource(ClearColor(Color::NONE))
    .add_plugins(LookPlugin)
    .add_systems(Startup, studio::set_up)
    .add_systems(
        Update,
        (
            model::process_load_request,
            model::spawn_when_loaded,
            guests::spawn,
            studio::assign,
            guests::follow_camera,
            camera::apply_orbit,
        )
            .chain(),
    )
    // Scenes are spawned between `Update` and `PostUpdate`.
    .add_systems(
        PostUpdate,
        (
            animation::prepare_model,
            animation::play_request,
            guests::work,
            look::apply_look,
            model::frame_model,
            studio::work,
        )
            .chain()
            .before(AnimationSystems),
    );
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    // Waking from sleep must not make an animation jump.
    app.world_mut()
        .resource_mut::<Time<Virtual>>()
        .set_max_delta(Duration::from_millis(50));
    app
}

fn run(
    creation: RenderCreation,
    own_device: bool,
    inbox: Receiver<Command>,
    shared: Arc<Shared>,
    changed: async_channel::Sender<()>,
) {
    let mut app = build(creation);
    let device = app.world().resource::<RenderDevice>().wgpu_device().clone();
    let queue: wgpu::Queue = (**app.world().resource::<RenderQueue>()).clone();
    if own_device {
        let gpu = app.world().resource::<RenderAdapterInfo>();
        eprintln!(
            "Drawing models with {} ({:?}, {} {})",
            gpu.name, gpu.backend, gpu.driver, gpu.driver_info
        );
    }
    let mut fetcher: Option<((u32, u32), Fetcher)> = None;
    let mut backdrop = Default::default();
    let mut frame: Option<Picture> = None;
    let mut serial = 0;
    let mut last = Snapshot::default();
    let mut awake = SETTLE_FRAMES;

    loop {
        if awake == 0 {
            // Nothing moves: sleep until the UI wants something.
            let Ok(command) = inbox.recv() else { return };
            apply(app.world_mut(), command, &device, &mut frame, &mut backdrop);
            awake = SETTLE_FRAMES;
        }
        loop {
            match inbox.try_recv() {
                Ok(command) => {
                    apply(app.world_mut(), command, &device, &mut frame, &mut backdrop);
                    awake = SETTLE_FRAMES;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        let compiling = is_compiling(&app);
        app.world_mut().resource_mut::<Compiling>().0 = compiling;
        app.update();
        if app.should_exit().is_some() {
            return;
        }

        let snapshot = snapshot(app.world());
        awake = if is_busy(&app, &snapshot) {
            SETTLE_FRAMES
        } else {
            awake - 1
        };
        if snapshot != last {
            last = snapshot.clone();
            shared.set_snapshot(snapshot);
        }
        let done = std::mem::take(&mut app.world_mut().resource_mut::<Studio>().done);
        if !done.is_empty() {
            shared.add_pictures(done);
        }
        if let Some(frame) = &mut frame {
            serial += 1;
            let content = if own_device {
                if fetcher.as_ref().is_none_or(|(size, _)| *size != frame.size) {
                    let (width, height) = frame.size;
                    fetcher = Some((frame.size, Fetcher::new(&device, &queue, width, height)));
                }
                let (_, fetcher) = fetcher.as_mut().expect("it was just made");
                match fetcher.fetch(&frame.view, backdrop) {
                    Ok(pixels) => Content::Copied(pixels),
                    Err(error) => {
                        eprintln!("{error:#}");
                        return;
                    }
                }
            } else {
                Content::Shared(frame.view.clone())
            };
            let old = shared.set_frame(Frame {
                content,
                size: frame.size,
                serial,
            });
            if let (Some((_, fetcher)), Some(Content::Copied(pixels))) =
                (&mut fetcher, old.map(|old| old.content))
            {
                fetcher.recycle(pixels);
            }
        }
        // Full means the UI has yet to handle an earlier message, which will do.
        let _ = changed.try_send(());
        shared.wait_painted(serial, Duration::from_millis(100));
    }
}

fn is_compiling(app: &App) -> bool {
    app.get_sub_app(RenderApp)
        .and_then(|render| render.world().get_resource::<PipelineCache>())
        .is_some_and(|cache| cache.waiting_pipelines().next().is_some())
}

/// Whether the picture may still change without the UI asking for anything.
fn is_busy(app: &App, snapshot: &Snapshot) -> bool {
    let viewer = app.world().resource::<Viewer>();
    let world = app.world();
    is_compiling(app)
        || snapshot.loading
        || viewer.framing.is_some()
        || world.resource::<Studio>().is_busy()
        || world
            .resource::<Guests>()
            .0
            .iter()
            .any(|guest| guest.is_busy() || guest.is_loading())
        || world.resource::<ModelAnim>().request.is_some()
        || snapshot.playback.as_ref().is_some_and(|p| p.running)
        || (world.resource::<Look>().drawing.spin && viewer.root.is_some())
}

fn apply(
    world: &mut World,
    command: Command,
    device: &wgpu::Device,
    frame: &mut Option<Picture>,
    backdrop: &mut [[f32; 3]; 2],
) {
    match command {
        Command::Open(path) => {
            world.resource_mut::<ModelAnim>().request = None;
            world.resource_mut::<Viewer>().pending_load = Some(path);
        }
        Command::Resize(width, height) => *frame = Some(resize(world, device, width, height)),
        Command::Backdrop(colors) => *backdrop = colors,
        Command::Drawing(drawing) => {
            let mut look = world.resource_mut::<Look>();
            look.stale = true;
            look.drawing = drawing;
        }
        Command::Inks { grid, accent, odd } => {
            let mut look = world.resource_mut::<Look>();
            look.stale = true;
            look.grid = Color::srgb_from_array(grid);
            look.accent = Color::srgb_from_array(accent);
            look.odd = Color::srgb_from_array(odd);
        }
        Command::Orbit(delta) => with_camera(world, |camera| camera.orbit(delta)),
        Command::Pan(delta) => with_camera(world, |camera| camera.pan(delta)),
        Command::Zoom(steps) => with_camera(world, |camera| camera.zoom(steps)),
        Command::Frame => {
            let mut viewer = world.resource_mut::<Viewer>();
            if viewer.root.is_some() {
                viewer.framing = Some(0);
            }
            for guest in &mut world.resource_mut::<Guests>().0 {
                guest.framing = Some(0);
            }
        }
        Command::SelectScene(index) => world.resource_mut::<Viewer>().select_scene(index),
        Command::SetVisible(entity, visible) => set_visible(world, entity, visible),
        Command::SetAllVisible(visible) => {
            if let Some(root) = world.resource::<Viewer>().root {
                set_all_visible(world, root, visible);
            }
        }
        Command::Play { clip, fit, paused } => {
            world.resource_mut::<ModelAnim>().request = Some(Request { clip, fit, paused });
        }
        Command::Compare(paths) => guests::invite(world, paths),
        Command::Follow(clips) => guests::follow(world, clips),
        Command::Mark(marks) => {
            let places: Vec<usize> = places(world);
            let mut pointing = world.resource_mut::<Pointing>();
            pointing.marks = default();
            for (place, marks) in places.into_iter().zip(marks) {
                pointing.marks[place] = marks;
            }
        }
        Command::Point(at) => world.resource_mut::<Pointing>().at = at,
        Command::TogglePlaying => with_animation(world, |anim| {
            if anim.is_finished() {
                anim.replay();
                anim.resume();
            } else if anim.is_paused() {
                anim.resume();
            } else {
                anim.pause();
            }
        }),
        Command::Stop => {
            let mut anim = world.resource_mut::<ModelAnim>();
            anim.playing = None;
            anim.request = None;
            world.resource_mut::<Viewer>().respawn();
        }
        Command::Seek(time) => with_animation(world, |anim| {
            anim.seek_to(time);
        }),
        Command::Speed(speed) => {
            world.resource_mut::<ModelAnim>().speed = speed;
            with_animation(world, |anim| {
                anim.set_speed(speed);
            });
        }
        Command::Looping(looping) => {
            world.resource_mut::<ModelAnim>().looping = looping;
            with_animation(world, |anim| {
                anim.set_repeat(animation::repeat(looping));
            });
        }
        Command::Pictures(jobs) => world.resource_mut::<Studio>().want(jobs),
        Command::Turn(turn) => world.resource_mut::<Studio>().turn(turn),
    }
}

/// The places of the models, in the order the UI has them.
fn places(world: &World) -> Vec<usize> {
    std::iter::once(0)
        .chain(world.resource::<Guests>().0.iter().map(|g| g.place))
        .collect()
}

/// What the camera draws into.
struct Picture {
    view: wgpu::TextureView,
    size: (u32, u32),
}

/// Points the camera at a new texture, creating the camera the first time.
fn resize(world: &mut World, device: &wgpu::Device, width: u32, height: u32) -> Picture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("viewport"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[wgpu::TextureFormat::Bgra8Unorm],
    });
    world.resource_mut::<ManualTextureViews>().insert(
        TARGET,
        ManualTextureView {
            texture_view: texture.create_view(&default()).into(),
            size: UVec2::new(width, height),
            view_format: wgpu::TextureFormat::Bgra8UnormSrgb,
        },
    );

    let mut cameras = world.query_filtered::<(), With<OrbitCamera>>();
    if cameras.iter(world).next().is_none() {
        let sky = look::sky(&mut world.resource_mut::<Assets<Image>>());
        world
            .spawn((
                Camera3d::default(),
                RenderTarget::TextureView(TARGET),
                OrbitCamera::default(),
                Place(0),
                sky.clone(),
            ))
            // All cameras point the same way, so one light will do.
            .with_child(look::fill_light(
                (0..MOST_MODELS).fold(RenderLayers::none(), |all, place| {
                    all | guests::layer(place)
                }),
            ));
        guests::cameras(world, RenderTarget::TextureView(TARGET), sky);
    }
    world.resource_mut::<Viewer>().size = UVec2::new(width, height);
    guests::lay_out(world);

    Picture {
        // gpui works with colours that are already sRGB encoded, so it reads the
        // texture through a view that doesn't decode them.
        view: texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(wgpu::TextureFormat::Bgra8Unorm),
            usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
            ..default()
        }),
        size: (width, height),
    }
}

fn with_camera(world: &mut World, change: impl FnOnce(&mut OrbitCamera)) {
    if let Ok(mut camera) = world
        .query_filtered::<&mut OrbitCamera, Without<Follower>>()
        .single_mut(world)
    {
        change(&mut camera);
    }
}

fn with_animation(world: &mut World, change: impl Fn(&mut ActiveAnimation)) {
    let anim = world.resource::<ModelAnim>();
    let Some(node) = anim.playing.as_ref().map(|p| p.node) else {
        return;
    };
    for entity in anim.driving.clone() {
        if let Some(mut player) = world.get_mut::<AnimationPlayer>(entity)
            && let Some(active) = player.animation_mut(node)
        {
            change(active);
        }
    }
}

fn set_visible(world: &mut World, entity: Entity, visible: bool) {
    if let Some(mut visibility) = world.get_mut::<Visibility>(entity) {
        *visibility = if visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }
}

fn set_all_visible(world: &mut World, parent: Entity, visible: bool) {
    for child in children(world, parent) {
        // Colliders and the like have a switch of their own.
        if world.get::<Helper>(child).is_some() {
            continue;
        }
        set_visible(world, child, visible);
        // Hiding the top is enough; showing has to undo every hidden node.
        if visible {
            set_all_visible(world, child, visible);
        }
    }
}

// ---------------------------------------------------------------------------
// What the panels show
// ---------------------------------------------------------------------------

fn snapshot(world: &World) -> Snapshot {
    let viewer = world.resource::<Viewer>();
    let anim = world.resource::<ModelAnim>();
    let gltf = viewer
        .gltf
        .as_ref()
        .and_then(|handle| world.resource::<Assets<Gltf>>().get(handle));

    let mut out = Snapshot {
        file: viewer.current_file.clone(),
        loading: viewer.needs_spawn || viewer.pending_load.is_some(),
        error: viewer.error.clone(),
        scene: viewer.scene_index.unwrap_or(0),
        size: viewer.bounds.map(|(min, max)| max - min),
        anim_error: anim.error.clone(),
        playback: playback(world, anim),
        guests: world
            .resource::<Guests>()
            .0
            .iter()
            .map(|guest| GuestState {
                path: guest.path.clone(),
                loading: guest.is_loading(),
                error: guest.error.clone(),
            })
            .collect(),
        ..default()
    };
    let pointing = world.resource::<Pointing>();
    let places = places(world);
    out.spots = places.iter().map(|&place| pointing.spots[place]).collect();
    out.pointed = pointing
        .found
        .and_then(|(place, id)| Some((places.iter().position(|&other| other == place)?, id)));
    if let Some(gltf) = gltf {
        out.scenes = (0..gltf.scenes.len())
            .map(|i| {
                gltf.named_scenes
                    .iter()
                    .find(|(_, handle)| **handle == gltf.scenes[i])
                    .map_or_else(|| format!("Scene {i}"), |(name, _)| name.to_string())
            })
            .collect();
    }
    if let Some(root) = viewer.root {
        for child in children(world, root) {
            add_node(world, child, 0, true, &mut out.nodes);
        }
    }
    out
}

fn playback(world: &World, anim: &ModelAnim) -> Option<Playback> {
    let playing = anim.playing.as_ref()?;
    let active = anim
        .driving
        .first()
        .and_then(|&entity| world.get::<AnimationPlayer>(entity))
        .and_then(|player| player.animation(playing.node));
    let duration = world
        .resource::<Assets<AnimationClip>>()
        .get(&playing.asset)
        .map_or(0.0, |clip| clip.duration());
    Some(Playback {
        clip: playing.clip.clone(),
        duration,
        time: active.map_or(0.0, |a| a.seek_time().clamp(0.0, duration)),
        running: active.is_some_and(|a| !a.is_paused() && !a.is_finished()),
    })
}

fn add_node(world: &World, entity: Entity, depth: usize, parent_shown: bool, out: &mut Vec<Node>) {
    let node = world.entity(entity);
    let kind = if node.contains::<Mesh3d>() {
        NodeKind::Mesh
    } else if node.contains::<PointLight>()
        || node.contains::<SpotLight>()
        || node.contains::<DirectionalLight>()
    {
        NodeKind::Light
    } else if node.contains::<Camera>() {
        NodeKind::Camera
    } else {
        NodeKind::Group
    };
    let visible = node.get::<Visibility>() != Some(&Visibility::Hidden);
    let kids = children(world, entity);
    out.push(Node {
        entity,
        depth,
        name: node
            .get::<Name>()
            .map_or_else(|| format!("<{entity}>"), |name| name.to_string()),
        kind,
        visible,
        shown: parent_shown && visible,
        has_children: !kids.is_empty(),
    });
    for kid in kids {
        add_node(world, kid, depth + 1, parent_shown && visible, out);
    }
}
