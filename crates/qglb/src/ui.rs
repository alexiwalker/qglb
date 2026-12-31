//! The window: folders, the models in them, the open model and its animations.

mod bones;
mod clips;
mod convert;
mod folders;
mod models;
mod parts;
mod scene;
mod stage;
mod topbar;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use bevy::prelude::{Entity as NodeId, Vec2};
use gpui_kit::{
    App, AppContext as _, Bounds, Context, Div, Entity, ExternalPaths, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyBinding, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, PathPromptOptions, Pixels, Point, Render, RenderImage, Styled as _,
    Subscription, WeakEntity, Window, canvas,
    component::{
        VirtualListScrollHandle,
        input::{InputEvent, InputState},
        slider::{SliderEvent, SliderState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

use crate::{
    bridge::{
        ClipId, Command, Fit, Marks, PICTURE_SIZE, Picture, PictureId, PictureJob, Shared, Snapshot,
    },
    convert::{What, is_fbx},
    library::{self, Clip, Library, ModelFile, Wave, file_name, is_model_file, stem},
    rig::{self, Adaptation, Pairing, Relation},
    settings::{Settings, Source},
    theme::Palette,
    viewport::Viewport,
};
use clips::ClipLists;
use convert::Converter;
use parts::palette;

gpui_kit::actions!(
    viewer,
    [
        NextClip,
        PreviousClip,
        NextModel,
        PreviousModel,
        TogglePlaying,
        FrameModel,
        LargeView,
        ToggleClips,
        ToggleRig,
        ToggleGrid,
        ToggleBones,
        ToggleWire,
        ParentFolder,
        OpenFolder,
        Rescan,
        LeaveField
    ]
);

pub fn init(cx: &mut App) {
    let context = Some("Viewer");
    cx.bind_keys([
        KeyBinding::new("down", NextClip, context),
        KeyBinding::new("up", PreviousClip, context),
        KeyBinding::new("right", NextModel, context),
        KeyBinding::new("left", PreviousModel, context),
        KeyBinding::new("space", TogglePlaying, context),
        KeyBinding::new("f", FrameModel, context),
        KeyBinding::new("v", LargeView, context),
        KeyBinding::new("a", ToggleClips, context),
        KeyBinding::new("r", ToggleRig, context),
        KeyBinding::new("g", ToggleGrid, context),
        KeyBinding::new("b", ToggleBones, context),
        KeyBinding::new("w", ToggleWire, context),
        KeyBinding::new("backspace", ParentFolder, context),
        KeyBinding::new("escape", LeaveField, None),
        KeyBinding::new("ctrl-o", OpenFolder, None),
        KeyBinding::new("f5", Rescan, None),
    ]);
}

const TOP_BAR: f32 = 44.;
/// Recent folders that are remembered.
const RECENT: usize = 8;
/// Pictures kept, at a quarter of a megabyte each.
const PICTURES: usize = 400;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Menu {
    Subfolders,
    View,
    Theme,
    Sources,
    /// Where the converter saves to.
    Destination,
    Compare,
    /// The bones to choose from, in a row and a column of the rig.
    Pair(usize, usize),
}

/// A bone that was made to go with one of the open model's by hand.
struct HandPair {
    main: PathBuf,
    guest: PathBuf,
    bone: usize,
    follower: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Clips,
    Scene,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Divider {
    Folders,
    Models,
    ClipsHeight,
    ClipsWidth,
    RigWidth,
}

#[derive(Clone, Copy)]
enum Drag {
    Camera(MouseButton, Point<Pixels>),
    Scrub,
    /// Where the pointer and the size were at the start.
    Divider(Divider, Point<Pixels>, f32),
}

/// Sizes of the panes after fitting them into the window.
#[derive(Clone, Copy, Default, PartialEq)]
struct Panes {
    folders: f32,
    models: f32,
    right: f32,
    clips_height: f32,
    clips_width: f32,
    rig: f32,
    height: f32,
    /// What the converter is to make.
    make: f32,
}

struct Kept {
    image: Option<Arc<RenderImage>>,
    used: u64,
}

/// What the folder dialog was opened for.
#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    Open,
    Animations,
    /// To save converted files to.
    Destination,
    /// For what FBX files refer to.
    Textures,
}

/// By the clip's file and the model's.
type Pairings = HashMap<(PathBuf, PathBuf), Arc<Pairing>>;

pub struct Workspace {
    focus: FocusHandle,
    settings: Settings,
    saved: Settings,

    viewport: Rc<RefCell<Viewport>>,
    shared: Arc<Shared>,
    snapshot: Arc<Snapshot>,

    library: Library,
    searching: usize,
    /// The folder on show.
    folder: PathBuf,
    open_folders: HashSet<PathBuf>,
    find_model: Entity<InputState>,
    card_size: Entity<SliderState>,
    /// The models listed, in order.
    models: Rc<Vec<Arc<ModelFile>>>,

    /// The model last asked for, which Bevy may still be loading.
    model: Option<PathBuf>,
    clip: Option<ClipId>,
    /// Stopped by hand, showing the rest pose.
    resting: bool,
    paused: bool,
    find_clip: Entity<InputState>,
    clips: Rc<ClipLists>,
    /// How the rigs of a clip's file and a model compare, as far as was asked.
    pairings: RefCell<Pairings>,
    /// The clip files to play on a model though their rigs differ.
    forced: HashSet<(PathBuf, PathBuf)>,
    by_hand: Vec<HandPair>,

    /// The models next to the open one.
    guests: Vec<PathBuf>,
    relations: RefCell<HashMap<(PathBuf, PathBuf), (Relation, String)>>,
    table: Rc<bones::Table>,
    /// Rows of the table opened or closed by hand.
    toggled_bones: HashMap<usize, bool>,
    hovered_bone: Option<usize>,
    pinned_bone: Option<usize>,
    /// What Bevy was last told to mark.
    marks: Vec<Marks>,
    only_odd: bool,
    hide_body: bool,
    /// Where the viewport is, and where the button went down in it.
    stage_bounds: Rc<Cell<Bounds<Pixels>>>,
    pressed: Option<Point<Pixels>>,
    waves: HashMap<PathBuf, Option<Rc<HashMap<usize, Wave>>>>,

    pictures: HashMap<PictureId, Kept>,
    /// Pictures that the rows on screen need, gathered while drawing them.
    wanted: Vec<PictureJob>,
    asked: Vec<PictureId>,
    turning: Option<(PictureId, Option<Arc<RenderImage>>)>,
    frame: u64,

    tab: Tab,
    /// Nodes opened or closed by hand; the others follow their depth.
    toggled: HashMap<NodeId, bool>,
    menu: Option<Menu>,
    just_closed: Option<(Menu, Instant)>,
    large: bool,
    drag: Option<Drag>,
    body: Rc<Cell<Bounds<Pixels>>>,
    scrubber: Rc<Cell<Bounds<Pixels>>>,
    panes: Panes,
    message: Option<String>,

    converter: Converter,

    folders_scroll: VirtualListScrollHandle,
    models_scroll: VirtualListScrollHandle,
    clips_scroll: VirtualListScrollHandle,
    nodes_scroll: VirtualListScrollHandle,
    bones_scroll: VirtualListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut settings = Settings::load();
        let shared = Arc::<Shared>::default();
        let (changed, changes) = async_channel::bounded(1);
        let viewport = Rc::new(RefCell::new(Viewport::new(shared.clone(), changed)));
        cx.spawn_in(window, async move |this, cx| {
            while changes.recv().await.is_ok() {
                if this
                    .update_in(cx, |this, window, cx| this.engine_changed(window, cx))
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.viewport
                    .borrow_mut()
                    .error
                    .get_or_insert("The 3D view stopped working. See the terminal for why.".into());
                cx.notify();
            });
        })
        .detach();

        let field = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let find_model = field("Find a model", window, cx);
        let find_clip = field("Find an animation", window, cx);
        let card_size = cx.new(|_| {
            SliderState::new()
                .min(92.)
                .max(260.)
                .step(4.)
                .default_value(settings.card)
        });
        let converter = Converter::new(settings.convert.folder.clone(), window, cx);
        let mut subscriptions = vec![
            cx.subscribe(&find_model, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.list_models(cx);
                }
            }),
            cx.subscribe(&find_clip, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.list_clips(cx);
                }
            }),
            cx.subscribe(&card_size, |this, _, event, cx| match event {
                SliderEvent::Change(value) => {
                    this.settings.card = value.end();
                    cx.notify();
                }
                SliderEvent::Release(_) => this.save(),
            }),
            // Bevy has to stop before gpui closes the GPU they share.
            cx.on_release(|this, _| this.viewport.borrow_mut().stop()),
            cx.on_app_quit(|this, _| {
                this.viewport.borrow_mut().stop();
                async {}
            }),
        ];

        subscriptions.extend(converter.subscriptions(cx));

        // Folders may have gone since the last run.
        settings.roots.retain(|dir| dir.is_dir());
        let (folder, model) = match path {
            Some(path) => {
                let (folder, model) = library::resolve_start(path);
                (Some(folder), model)
            }
            None => (
                settings.folder.clone().filter(|dir| dir.is_dir()),
                settings.model.clone().filter(|file| file.is_file()),
            ),
        };
        let folder = folder
            .or_else(|| settings.roots.first().cloned())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"));

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            focus,
            saved: settings.clone(),
            settings,
            viewport,
            shared,
            snapshot: Default::default(),
            library: Library::default(),
            searching: 0,
            folder: folder.clone(),
            open_folders: HashSet::new(),
            find_model,
            card_size,
            models: Default::default(),
            model: None,
            clip: None,
            resting: false,
            paused: false,
            find_clip,
            clips: Default::default(),
            pairings: Default::default(),
            forced: HashSet::new(),
            by_hand: Vec::new(),
            guests: Vec::new(),
            relations: Default::default(),
            table: Default::default(),
            toggled_bones: HashMap::new(),
            hovered_bone: None,
            pinned_bone: None,
            marks: Vec::new(),
            only_odd: false,
            hide_body: false,
            stage_bounds: Default::default(),
            pressed: None,
            waves: HashMap::new(),
            pictures: HashMap::new(),
            wanted: Vec::new(),
            asked: Vec::new(),
            turning: None,
            frame: 0,
            tab: Tab::Clips,
            toggled: HashMap::new(),
            menu: None,
            just_closed: None,
            large: false,
            drag: None,
            body: Default::default(),
            scrubber: Default::default(),
            panes: Panes::default(),
            message: None,
            converter,
            folders_scroll: VirtualListScrollHandle::new(),
            models_scroll: VirtualListScrollHandle::new(),
            clips_scroll: VirtualListScrollHandle::new(),
            nodes_scroll: VirtualListScrollHandle::new(),
            bones_scroll: VirtualListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.recolor(cx);
        this.send_drawing();
        this.send(Command::Speed(this.settings.speed));
        this.send(Command::Looping(this.settings.looping));
        for root in this.settings.roots.clone() {
            this.search(root, None, cx);
        }
        this.open_folder(folder, None, cx);
        if let Some(model) = model {
            this.open_model(model, window, cx);
        }
        this
    }

    fn send(&self, command: Command) {
        self.viewport.borrow_mut().send(command);
    }

    fn save(&mut self) {
        if self.saved != self.settings {
            self.settings.save();
            self.saved = self.settings.clone();
        }
    }

    /// Something in the settings changed that shows.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.save();
        cx.notify();
    }

    fn recolor(&mut self, cx: &mut Context<Self>) {
        let s = &self.settings;
        let p = Palette::new(&s.theme, s.light, s.backdrop);
        p.apply(s.light, cx);
        let plain = |c: gpui_kit::Rgba| [c.r, c.g, c.b];
        self.viewport.borrow_mut().backdrop = p.stage.map(plain);
        self.send(Command::Inks {
            grid: plain(p.grid),
            accent: plain(p.accent_rgb),
            odd: plain(p.odd_rgb),
        });
        self.changed(cx);
    }

    fn send_drawing(&self) {
        let mut drawing = self.settings.drawing;
        drawing.bones |= self.shows_rig();
        drawing.body = !self.hide_body || !self.shows_rig();
        self.send(Command::Drawing(drawing));
    }

    fn draw_as(
        &mut self,
        change: impl FnOnce(&mut crate::bridge::Drawing),
        cx: &mut Context<Self>,
    ) {
        change(&mut self.settings.drawing);
        self.send_drawing();
        self.changed(cx);
    }

    fn engine_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pointed = self.snapshot.pointed;
        self.snapshot = self.shared.snapshot();
        if self.snapshot.pointed != pointed {
            self.follow_pointer();
        }
        for picture in self.shared.take_pictures() {
            self.keep_picture(picture, window, cx);
        }
        cx.notify();
    }

    // --------------------------------------------------------- pictures

    fn keep_picture(&mut self, picture: Picture, window: &mut Window, cx: &mut Context<Self>) {
        let image = picture.pixels.and_then(|pixels| {
            let buffer = image::ImageBuffer::from_raw(PICTURE_SIZE, PICTURE_SIZE, pixels)?;
            Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
        });
        let old = if picture.turning {
            match &mut self.turning {
                Some((id, shown)) if *id == picture.id => std::mem::replace(shown, image),
                _ => None,
            }
        } else {
            let kept = Kept {
                image,
                used: self.frame,
            };
            self.pictures
                .insert(picture.id, kept)
                .and_then(|old| old.image)
        };
        if let Some(old) = old {
            cx.drop_image(old, Some(window));
        }
        while self.pictures.len() > PICTURES {
            let Some(oldest) = self
                .pictures
                .iter()
                .min_by_key(|(_, kept)| kept.used)
                .filter(|(_, kept)| kept.used + 2 < self.frame)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            if let Some(image) = self.pictures.remove(&oldest).and_then(|kept| kept.image) {
                cx.drop_image(image, Some(window));
            }
        }
    }

    /// The picture, if it has been taken; otherwise it is put on the list.
    fn picture(&mut self, job: PictureJob) -> Option<Arc<RenderImage>> {
        if let Some((id, Some(image))) = &self.turning
            && *id == job.id
        {
            return Some(image.clone());
        }
        match self.pictures.get_mut(&job.id) {
            Some(kept) => {
                kept.used = self.frame;
                kept.image.clone()
            }
            None => {
                if !self.wanted.iter().any(|other| other.id == job.id) {
                    self.wanted.push(job);
                }
                None
            }
        }
    }

    /// Once everything has been drawn, asks for the pictures that were missing.
    fn ask_for_pictures(&mut self) {
        let wanted: Vec<_> = self.wanted.iter().map(|job| job.id.clone()).collect();
        if wanted != self.asked {
            self.asked = wanted;
            let wanted = std::mem::take(&mut self.wanted);
            self.send(Command::Pictures(wanted));
        }
    }

    fn turn(
        &mut self,
        turn: Option<(PictureJob, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = match (&self.turning, &turn) {
            (Some((id, _)), Some((job, _))) => *id == job.id,
            _ => false,
        };
        if !same {
            if let Some((_, Some(image))) = self.turning.take() {
                cx.drop_image(image, Some(window));
            }
            self.turning = turn.as_ref().map(|(job, _)| (job.id.clone(), None));
        }
        self.send(Command::Turn(turn));
        cx.notify();
    }

    // ---------------------------------------------------------- folders

    /// Looks for files in the background. `then` says what to do with what it finds.
    fn search(&mut self, root: PathBuf, then: Option<Purpose>, cx: &mut Context<Self>) {
        self.searching += 1;
        let known = self.library.known(&root);
        let dir = root.clone();
        let found = cx.background_spawn(async move { library::search(&dir, &known) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.searching -= 1;
                let changed: HashSet<_> = this.library.replace(&root, found).into_iter().collect();
                this.pairings
                    .borrow_mut()
                    .retain(|(clip, model), _| !changed.contains(clip) && !changed.contains(model));
                this.relations
                    .borrow_mut()
                    .retain(|(main, guest), _| !changed.contains(main) && !changed.contains(guest));
                this.by_hand
                    .retain(|pair| !changed.contains(&pair.main) && !changed.contains(&pair.guest));
                if !changed.is_empty() {
                    this.pictures.retain(|id, _| {
                        !changed.contains(&id.model)
                            && id.clip.as_ref().is_none_or(|c| !changed.contains(&c.file))
                    });
                    this.asked.clear();
                    this.waves.retain(|file, _| !changed.contains(file));
                }
                this.library_changed(&root, then, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn library_changed(&mut self, root: &Path, then: Option<Purpose>, cx: &mut Context<Self>) {
        let clips = self
            .library
            .under(root, true)
            .any(|file| !file.clips.is_empty());
        let models = self.library.under(root, true).any(|file| file.is_model());
        if then.is_some() && !self.converting() {
            self.message = match then {
                Some(Purpose::Animations) if !clips => {
                    Some(format!("There are no animations in {}.", file_name(root)))
                }
                _ if !clips && !models => Some(format!(
                    "There are no .glb or .gltf models in {}.",
                    file_name(root)
                )),
                _ => None,
            };
            // A folder of nothing but animations can only be meant for one thing.
            if clips && (then == Some(Purpose::Animations) || !models) {
                self.use_source(root.to_path_buf(), true, cx);
            }
        }
        self.list_models(cx);
        // The converter's model has clips of its own.
        if !self.converting() {
            self.list_clips(cx);
            self.start_a_clip(true);
        }
    }

    /// Opens a folder, adding it to the tree if it isn't in there yet.
    fn open_folder(&mut self, dir: PathBuf, then: Option<Purpose>, cx: &mut Context<Self>) {
        if self.settings.roots.iter().any(|root| dir.starts_with(root)) {
            if then == Some(Purpose::Animations) {
                self.use_source(dir, true, cx);
            } else {
                self.go(dir, cx);
            }
            return;
        }
        self.settings.roots.retain(|root| !root.starts_with(&dir));
        self.settings.roots.push(dir.clone());
        self.open_folders.insert(dir.clone());
        if then != Some(Purpose::Animations) {
            self.go(dir.clone(), cx);
        }
        self.search(dir.clone(), then, cx);
        if self.converting() {
            self.scan(dir, cx);
        }
        self.save();
    }

    fn close_root(&mut self, root: &Path, cx: &mut Context<Self>) {
        self.settings.roots.retain(|dir| dir != root);
        self.library.remove(root);
        self.close_scan(root);
        self.settings.sources.retain(|s| !s.dir.starts_with(root));
        if self.folder.starts_with(root)
            && let Some(first) = self.settings.roots.first().cloned()
        {
            self.go(first, cx);
        }
        self.list_models(cx);
        if !self.converting() {
            self.list_clips(cx);
        }
        self.refresh_converter(cx);
        self.changed(cx);
    }

    /// Shows the models in a folder.
    fn go(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.menu = None;
        for parent in dir.ancestors().skip(1) {
            if self
                .settings
                .roots
                .iter()
                .any(|root| parent.starts_with(root))
            {
                self.open_folders.insert(parent.to_path_buf());
            }
        }
        let recent = &mut self.settings.recent;
        recent.retain(|other| *other != dir);
        recent.insert(0, dir.clone());
        recent.truncate(RECENT);
        self.settings.folder = Some(dir.clone());
        self.folder = dir;
        self.models_scroll
            .base_handle()
            .set_offset(Point::default());
        self.list_models(cx);
        self.refresh_converter(cx);
        self.changed(cx);
    }

    /// Goes to a folder from the lists, which may lie outside the opened ones.
    fn visit(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.open_folder(dir, None, cx);
    }

    fn root_of(&self, dir: &Path) -> Option<&PathBuf> {
        self.settings
            .roots
            .iter()
            .find(|root| dir.starts_with(root))
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.folder.parent().map(Path::to_path_buf)
            && self.root_of(&parent).is_some()
        {
            self.go(parent, cx);
        }
    }

    fn toggle_pin(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let pinned = &mut self.settings.pinned;
        match pinned.iter().position(|other| *other == dir) {
            Some(i) => drop(pinned.remove(i)),
            None => pinned.push(dir),
        }
        self.changed(cx);
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        for root in self.settings.roots.clone() {
            if self.converting() {
                self.scan(root.clone(), cx);
            }
            self.search(root, None, cx);
        }
    }

    fn ask_for_folder(&mut self, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(Ok(Some(paths))) => {
                        if let Some(dir) = paths.into_iter().next() {
                            match purpose {
                                Purpose::Destination => this.save_to(dir, cx),
                                Purpose::Textures => this.find_textures(dir, cx),
                                _ => this.open_folder(dir, Some(purpose), cx),
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        this.message = Some(format!("Couldn't show the folder dialog: {error:#}"));
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn dropped(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let fbx = paths.paths().iter().filter(|path| is_fbx(path));
        let fbx: Vec<_> = fbx.cloned().collect();
        if !fbx.is_empty() {
            self.drop_fbx(fbx, window, cx);
            return;
        }
        let Some(path) = paths.paths().first().cloned() else {
            return;
        };
        if path.is_dir() {
            self.open_folder(path, Some(Purpose::Open), cx);
        } else if is_model_file(&path) {
            self.open_converter(false, window, cx);
            if let Some(parent) = path.parent() {
                self.open_folder(parent.to_path_buf(), Some(Purpose::Open), cx);
            }
            self.open_model(path, window, cx);
        } else {
            self.message = Some(format!(
                "{} isn't a .glb, .gltf or .fbx file.",
                file_name(&path)
            ));
            cx.notify();
        }
    }

    // ------------------------------------------------- models and clips

    fn open_model(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        window.set_window_title(&format!("qglb: {}", file_name(&path)));
        self.message = None;
        self.toggled.clear();
        self.send(Command::Open(path.clone()));
        self.settings.model = Some(path.clone());
        let old = self.model.replace(path.clone());
        if let Some(at) = self.guests.iter().position(|guest| *guest == path) {
            // They change places.
            match old {
                Some(old) => self.guests[at] = old,
                None => drop(self.guests.remove(at)),
            }
            self.send(Command::Compare(self.guests.clone()));
        }
        self.list_clips(cx);
        // The clip carries over to the next model, if it fits.
        let before = self.clip.take();
        self.clip = before.clone();
        if !self.resting {
            self.clip = None;
            match self.pick_clip(before.as_ref()) {
                Some(clip) => {
                    self.show_clip(&clip);
                    self.play(clip, self.paused);
                }
                // Kept for a later model that it fits.
                None => self.clip = before,
            }
        }
        self.send_follow();
        self.changed(cx);
    }

    /// The same clip, or one like it, that fits the open model.
    fn pick_clip(&self, before: Option<&ClipId>) -> Option<ClipId> {
        let fitting = || self.clips.all().filter(|clip| clip.fit.is_some());
        let label = before.and_then(|id| {
            let clips = &self.library.get(&id.file)?.clips;
            Some(clips.iter().find(|c| c.index == id.index)?.label.clone())
        });
        fitting()
            .find(|clip| Some(&clip.id) == before)
            .or_else(|| fitting().find(|clip| Some(&clip.label) == label.as_ref()))
            .or_else(|| fitting().find(|clip| clip.label.to_lowercase().contains("walk")))
            .or_else(|| fitting().next())
            .map(|clip| clip.id.clone())
    }

    /// Plays something if nothing is playing, for when more clips have been found.
    fn start_a_clip(&mut self, frame: bool) {
        let active = self.clip.as_ref().is_some_and(|id| self.plays(id));
        if self.model.is_none() || self.resting || active {
            return;
        }
        if let Some(clip) = self.pick_clip(self.clip.as_ref()) {
            self.show_clip(&clip);
            self.play(clip, self.paused);
            if frame {
                self.send(Command::Frame);
            }
        }
    }

    /// Which bones of a model follow which of a clip's rig.
    fn pairing(&self, clip: &Arc<ModelFile>, model: &Arc<ModelFile>) -> Arc<Pairing> {
        let key = (clip.path.clone(), model.path.clone());
        if let Some(known) = self.pairings.borrow().get(&key) {
            return known.clone();
        }
        let mut pairing = rig::pair(&clip.rig, &model.rig);
        for by_hand in &self.by_hand {
            if by_hand.guest == model.path {
                // Whatever the open model's bone follows, its partner is to follow too.
                let source = if by_hand.main == clip.path {
                    Some(by_hand.bone)
                } else {
                    self.library.get(&by_hand.main).and_then(|main| {
                        let to = rig::pair(&clip.rig, &main.rig);
                        let pair = to.pairs.iter().find(|pair| pair.0 == by_hand.bone);
                        pair.map(|pair| pair.1)
                    })
                };
                if let Some(source) = source {
                    pairing.set_follower(source, by_hand.follower);
                }
            } else if by_hand.main == model.path && by_hand.guest == clip.path {
                pairing.set(by_hand.bone, by_hand.follower);
            }
        }
        let pairing = Arc::new(pairing);
        self.pairings.borrow_mut().insert(key, pairing.clone());
        pairing
    }

    fn is_by_hand(&self, clip: &ModelFile, model: &ModelFile) -> bool {
        self.by_hand.iter().any(|pair| {
            pair.guest == model.path || (pair.main == model.path && pair.guest == clip.path)
        })
    }

    fn play_anyway(&mut self, clip: ClipId, cx: &mut Context<Self>) {
        let Some(model) = self.model.clone() else {
            return;
        };
        self.forced.insert((clip.file.clone(), model));
        self.list_clips(cx);
        self.play(clip, false);
    }

    /// How a clip gets to drive a model, or why it doesn't.
    fn fit_clip(
        &self,
        file: &Arc<ModelFile>,
        clip: &Clip,
        model: &Arc<ModelFile>,
    ) -> Result<Fit, String> {
        if file.path == model.path {
            return Ok(Fit::Same);
        }
        let by_hand = self.is_by_hand(file, model);
        if !by_hand && let Some(fit) = model.fit(clip) {
            return Ok(fit);
        }
        let pairing = self.pairing(file, model);
        if let Some(problem) = &pairing.problem {
            return Err(problem.clone());
        }
        // Next to each other, all of them play whatever they can.
        let forced = || {
            let key = (file.path.clone(), model.path.clone());
            self.forced.contains(&key)
        };
        if pairing.sure || by_hand || self.comparing() || forced() {
            return Ok(Fit::Adapted(Adaptation {
                clip: file.clone(),
                model: model.clone(),
                pairing,
            }));
        }
        let (both, all) = pairing.count;
        Err(format!("{both} of {all} main bones match"))
    }

    fn fit_on(&self, id: &ClipId, model: &Arc<ModelFile>) -> Result<Fit, String> {
        let gone = || "the file is gone".to_string();
        let file = self.library.get(&id.file).ok_or_else(gone)?;
        let clip = file.clips.iter().find(|clip| clip.index == id.index);
        self.fit_clip(file, clip.ok_or_else(gone)?, model)
    }

    /// How the clip fits the open model.
    fn fit(&self, id: &ClipId) -> Option<Fit> {
        let model = self.library.get(self.model.as_ref()?)?;
        self.fit_on(id, model).ok()
    }

    fn play(&mut self, clip: ClipId, paused: bool) {
        if !self.plays(&clip) {
            return;
        }
        let fit = self.fit(&clip);
        self.resting = false;
        self.paused = paused;
        self.clip = Some(clip.clone());
        self.send(Command::Play { clip, fit, paused });
        self.send_follow();
    }

    fn toggle_playing(&mut self, cx: &mut Context<Self>) {
        match &self.snapshot.playback {
            Some(playback) => {
                self.paused = playback.running;
                self.send(Command::TogglePlaying);
            }
            None => {
                self.resting = false;
                self.paused = false;
                if self.converting() {
                    if let Some(clip) = self.clip.clone() {
                        self.play(clip, false);
                    }
                } else if let Some(clip) = self.pick_clip(self.clip.as_ref()) {
                    self.play(clip, false);
                }
            }
        }
        cx.notify();
    }

    fn rest(&mut self, cx: &mut Context<Self>) {
        self.resting = true;
        self.send(Command::Stop);
        self.send_follow();
        cx.notify();
    }

    fn step_model(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.converting() {
            self.step_file(step, cx);
            return;
        }
        let current = self
            .models
            .iter()
            .position(|file| Some(&file.path) == self.model.as_ref());
        let Some(next) = stepped(current, step, self.models.len()) else {
            return;
        };
        if current != Some(next) {
            self.open_model(self.models[next].path.clone(), window, cx);
            self.show_model(next);
        }
    }

    fn step_clip(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.converting() {
            self.step_line(step, cx);
            return;
        }
        let ids: Vec<_> = self
            .clips
            .all()
            .filter(|clip| clip.fit.is_some())
            .map(|clip| clip.id.clone())
            .collect();
        let current = ids.iter().position(|id| Some(id) == self.clip.as_ref());
        if let Some(next) = stepped(current, step, ids.len()) {
            self.play(ids[next].clone(), self.paused);
            self.show_clip(&ids[next]);
            cx.notify();
        }
    }

    fn use_source(&mut self, dir: PathBuf, on: bool, cx: &mut Context<Self>) {
        self.menu = None;
        self.settings.sources.retain(|source| source.dir != dir);
        if on {
            self.settings.sources.push(Source { dir, deep: true });
            self.settings.show_clips = true;
            self.tab = Tab::Clips;
        }
        self.list_clips(cx);
        self.start_a_clip(true);
        self.changed(cx);
    }

    /// The wave of a clip, once it has been worked out.
    fn wave(&mut self, id: &ClipId, cx: &mut Context<Self>) -> Option<Wave> {
        if let Some(waves) = self.waves.get(&id.file) {
            return waves.as_ref()?.get(&id.index).cloned();
        }
        self.waves.insert(id.file.clone(), None);
        let file = id.file.clone();
        let found = cx.background_spawn(async move { library::waves(&file) });
        let file = id.file.clone();
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.waves.insert(file, Some(Rc::new(found)));
                cx.notify();
            });
        })
        .detach();
        None
    }

    /// The fastest movement in any clip on the list, which sets the scale for all.
    fn top_speed(&self) -> f32 {
        if self.converting() {
            let waves = self.waves.values().flatten();
            return waves
                .flat_map(|waves| waves.values())
                .map(|wave| wave.top)
                .fold(0., f32::max);
        }
        self.clips
            .all()
            .filter_map(|clip| {
                let waves = self.waves.get(&clip.id.file)?.as_ref()?;
                Some(waves.get(&clip.id.index)?.top)
            })
            .fold(0., f32::max)
    }

    // --------------------------------------------------------- dragging

    fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        // A quick click can be over before anything listens for its end.
        if event.pressed_button.is_none() && self.drag.take().is_some() {
            self.pressed = None;
            self.changed(cx);
            return;
        }
        match &mut self.drag {
            Some(Drag::Camera(button, last)) => {
                let moved = event.position - *last;
                *last = event.position;
                let delta = Vec2::new(moved.x.into(), moved.y.into());
                let command = if *button == MouseButton::Left {
                    Command::Orbit(delta)
                } else {
                    Command::Pan(delta)
                };
                self.send(command);
            }
            Some(Drag::Scrub) => self.scrub(event.position),
            Some(Drag::Divider(divider, start, size)) => {
                let moved = event.position - *start;
                let (x, y) = (f32::from(moved.x), f32::from(moved.y));
                let (divider, size) = (*divider, *size);
                let size = match divider {
                    Divider::Folders | Divider::Models => size + x,
                    Divider::ClipsHeight => size - y,
                    Divider::ClipsWidth | Divider::RigWidth => size - x,
                };
                *self.size_of(divider) = Some(size);
                self.panes = self.fit_panes();
                // Remember what fitted, so dragging back responds at once next time.
                let fitted = self.pane_size(divider);
                *self.size_of(divider) = Some(fitted);
                cx.notify();
            }
            None => {}
        }
    }

    fn mouse_released(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let ended = match self.drag {
            Some(Drag::Camera(button, _)) => button == event.button,
            Some(_) => event.button == MouseButton::Left,
            None => false,
        };
        if ended {
            self.drag = None;
            let clicked = self.pressed.take().is_some_and(|at| {
                let moved = event.position - at;
                f32::from(moved.x).hypot(moved.y.into()) < 4.
            });
            if clicked && let Some(row) = self.pointed_bone() {
                self.pin_bone(row);
            }
            self.changed(cx);
        }
    }

    fn scrub(&mut self, at: Point<Pixels>) {
        let bounds = self.scrubber.get();
        if let Some(playback) = &self.snapshot.playback
            && bounds.size.width > px(0.)
        {
            let part = ((at.x - bounds.origin.x) / bounds.size.width).clamp(0., 1.);
            self.send(Command::Seek(part * playback.duration));
        }
    }

    // ------------------------------------------------------------ panes

    fn size_of(&mut self, divider: Divider) -> &mut Option<f32> {
        match divider {
            Divider::Folders => &mut self.settings.folders_width,
            Divider::Models if self.converting() => &mut self.settings.files_width,
            Divider::Models => &mut self.settings.models_width,
            Divider::ClipsHeight => &mut self.settings.clips_height,
            Divider::ClipsWidth => &mut self.settings.clips_width,
            Divider::RigWidth => &mut self.settings.rig_width,
        }
    }

    fn pane_size(&self, divider: Divider) -> f32 {
        match divider {
            Divider::Folders => self.panes.folders,
            Divider::Models => self.panes.models,
            Divider::ClipsHeight => self.panes.clips_height,
            Divider::ClipsWidth => self.panes.clips_width,
            Divider::RigWidth => self.panes.rig,
        }
    }

    /// Fits the panes into the window, leaving room for the model.
    fn fit_panes(&self) -> Panes {
        let s = &self.settings;
        let bounds = self.body.get();
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let fit = |size: f32, min: f32, max: f32| size.min(max).max(min).round();
        if self.converting() {
            return self.fit_converter(width, height);
        }
        let rig = if s.show_rig {
            // A column for each model.
            let wanted = 250. + 75. * self.guests.len() as f32;
            fit(s.rig_width.unwrap_or(wanted), 200., width * 0.5)
        } else {
            0.
        };
        let (mut folders, mut models) = (0., 0.);
        if !self.large {
            if s.show_folders {
                folders = fit(
                    s.folders_width.unwrap_or(216.),
                    150.,
                    420f32.min(width * 0.4),
                );
            }
            let wanted = s.models_width.unwrap_or((width - rig) * 0.29);
            models = fit(wanted, 170., width - folders - rig - 300.);
        }
        let right = width - folders - models - rig;
        Panes {
            folders,
            models,
            right,
            clips_height: fit(s.clips_height.unwrap_or(height * 0.38), 110., height - 190.),
            clips_width: fit(s.clips_width.unwrap_or(310.), 210., right - 260.),
            rig,
            height,
            make: 0.,
        }
    }

    fn fit_converter(&self, width: f32, height: f32) -> Panes {
        let s = &self.settings;
        let fit = |size: f32, min: f32, max: f32| size.min(max).max(min).round();
        const MAKE: f32 = 316.;
        // A small window has room for either the folders or a view worth its name.
        let folders = if s.show_folders && width >= 1000. {
            fit(
                s.folders_width.unwrap_or(196.),
                150.,
                420f32.min(width * 0.25),
            )
        } else {
            0.
        };
        let models = fit(
            s.files_width.unwrap_or(width * 0.19),
            170.,
            width - folders - MAKE - 300.,
        );
        let clips_height = if s.convert.what == What::Model {
            84.
        } else {
            fit(s.clips_height.unwrap_or(height * 0.42), 110., height - 190.)
        };
        Panes {
            folders,
            models,
            right: (width - folders - models - MAKE).max(0.),
            clips_height,
            clips_width: 0.,
            rig: 0.,
            height,
            make: MAKE,
        }
    }

    /// The line between two panes, which can be dragged.
    fn divider(&self, which: Divider, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let panes = self.panes;
        let level = which == Divider::ClipsHeight;
        let active = matches!(self.drag, Some(Drag::Divider(other, ..)) if other == which);
        let at = match which {
            Divider::Folders => panes.folders,
            Divider::Models => panes.folders + panes.models,
            Divider::ClipsWidth => panes.folders + panes.models + panes.right - panes.clips_width,
            Divider::RigWidth => panes.folders + panes.models + panes.right,
            Divider::ClipsHeight => panes.height - panes.clips_height,
        };
        const REACH: f32 = 5.;
        let name = "divider";
        let area = div()
            .id((name, which as usize))
            .group(name)
            .absolute()
            .occlude()
            .flex()
            .items_center()
            .justify_center();
        let area = if level {
            area.left(px(panes.folders + panes.models))
                .right(px(panes.rig + panes.make))
                .top(px(at - REACH))
                .h(px(REACH * 2.))
                .cursor_row_resize()
        } else {
            area.top_0()
                .bottom_0()
                .left(px(at - REACH))
                .w(px(REACH * 2.))
                .cursor_col_resize()
        };
        let line = div()
            .absolute()
            .map(|line| {
                if level {
                    line.w_full().h(px(1.)).top(px(REACH))
                } else {
                    line.h_full().w(px(1.)).left(px(REACH))
                }
            })
            .bg(if active { p.accent } else { p.line })
            .group_hover(name, |line| line.bg(p.accent));
        let grip = div()
            .map(|grip| {
                if level {
                    grip.w(px(40.)).h(px(5.))
                } else {
                    grip.w(px(5.)).h(px(40.))
                }
            })
            .rounded_full()
            .bg(if active { p.accent } else { p.grip })
            .group_hover(name, |grip| grip.bg(p.accent));
        area.child(line).child(grip).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui_kit::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if event.click_count == 2 {
                    *this.size_of(which) = None;
                    this.changed(cx);
                } else {
                    let size = this.pane_size(which);
                    this.drag = Some(Drag::Divider(which, event.position, size));
                    cx.notify();
                }
            }),
        )
    }

    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        // Pressing the button already closed its menu: don't open it again.
        let closed = self.just_closed.take().is_some_and(|(which, when)| {
            which == menu && when.elapsed() < Duration::from_millis(400)
        });
        self.menu = (self.menu != Some(menu) && !closed).then_some(menu);
        cx.notify();
    }

    fn with_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &NextClip, _, cx| this.step_clip(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousClip, _, cx| this.step_clip(-1, cx)))
            .on_action(
                cx.listener(|this, _: &NextModel, window, cx| this.step_model(1, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousModel, window, cx| this.step_model(-1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &TogglePlaying, _, cx| this.toggle_playing(cx)))
            .on_action(cx.listener(|this, _: &FrameModel, _, _| this.send(Command::Frame)))
            .on_action(cx.listener(|this, _: &LargeView, _, cx| this.toggle_large(cx)))
            .on_action(cx.listener(|this, _: &ToggleClips, _, cx| this.toggle_clips(cx)))
            .on_action(cx.listener(|this, _: &ToggleRig, _, cx| this.toggle_rig(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleGrid, _, cx| this.draw_as(|d| d.grid = !d.grid, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleBones, _, cx| {
                    this.draw_as(|d| d.bones = !d.bones, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToggleWire, _, cx| this.draw_as(|d| d.wire = !d.wire, cx)),
            )
            .on_action(cx.listener(|this, _: &ParentFolder, _, cx| this.go_up(cx)))
            .on_action(cx.listener(|this, _: &OpenFolder, window, cx| {
                this.ask_for_folder(Purpose::Open, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Rescan, _, cx| this.rescan(cx)))
            .on_action(cx.listener(|this, _: &LeaveField, window, cx| {
                this.menu = None;
                this.focus.focus(window, cx);
                cx.notify();
            }))
    }

    /// The animations are below the model while the rig is beside it.
    fn is_beside(&self) -> bool {
        self.settings.clips_beside && !self.settings.show_rig && !self.converting()
    }

    fn shows_rig(&self) -> bool {
        self.settings.show_rig && !self.converting()
    }

    fn toggle_large(&mut self, cx: &mut Context<Self>) {
        if self.converting() {
            return;
        }
        self.large = !self.large;
        cx.notify();
    }

    fn toggle_clips(&mut self, cx: &mut Context<Self>) {
        if self.converting() {
            return;
        }
        self.settings.show_clips = !self.settings.show_clips;
        self.changed(cx);
    }
}

/// The index `step` further on, going round at the ends.
fn stepped(current: Option<usize>, step: isize, len: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match current {
        Some(i) => (i as isize + step).rem_euclid(len as isize) as usize,
        None if step > 0 => 0,
        None => last,
    })
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        self.frame += 1;
        self.wanted.clear();
        self.send_marks();
        self.panes = self.fit_panes();
        let panes = self.panes;
        let s = &self.settings;
        let converting = self.converting();
        let (beside, clips) = (self.is_beside(), s.show_clips || converting);
        let ready = panes.height > 0.;
        // Letters are for the search fields while one of them is in use.
        let typing = [&self.find_model, &self.find_clip]
            .into_iter()
            .chain(self.converter.fields())
            .any(|field| field.focus_handle(cx).is_focused(window));

        let mut dividers = Vec::new();
        if panes.models > 0. {
            if panes.folders > 0. {
                dividers.push(Divider::Folders);
            }
            dividers.push(Divider::Models);
        }
        if clips && !(converting && s.convert.what == What::Model) {
            dividers.push(if beside {
                Divider::ClipsWidth
            } else {
                Divider::ClipsHeight
            });
        }
        if panes.rig > 0. {
            dividers.push(Divider::RigWidth);
        }
        let dividers: Vec<_> = dividers
            .into_iter()
            .map(|which| self.divider(which, cx))
            .collect();

        let body = self.body.clone();
        let measured = cx.entity().downgrade();
        let after = cx.entity().downgrade();
        let dragging = self.drag.is_some();

        let right = div()
            .flex()
            .when(!beside, |right| right.flex_col())
            .w(px(panes.right))
            .h_full()
            .child(self.stage(window, cx))
            .when(clips, |right| {
                let pane = if converting {
                    self.takes_pane(cx).into_any_element()
                } else {
                    self.clips_pane(window, cx).into_any_element()
                };
                right.child(if beside {
                    div()
                        .flex_none()
                        .h_full()
                        .w(px(panes.clips_width))
                        .child(pane)
                } else {
                    div()
                        .flex_none()
                        .w_full()
                        .h(px(panes.clips_height))
                        .child(pane)
                })
            });

        let list = (panes.models > 0.).then(|| {
            if converting {
                self.files_pane(cx).into_any_element()
            } else {
                self.models_pane(cx).into_any_element()
            }
        });
        let make = converting.then(|| self.make_pane(window, cx).into_any_element());

        let root = v_flex()
            .key_context(if typing { "Typing" } else { "Viewer" })
            .track_focus(&self.focus)
            .size_full()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(13.))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.dropped(paths, window, cx)
            }));
        self.with_actions(root, cx)
            .child(self.top_bar(cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        canvas(
                            move |bounds, window, cx| {
                                if body.replace(bounds) != bounds {
                                    let _ = measured.update(cx, |_, cx| cx.notify());
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| (),
                        )
                        .absolute()
                        .size_full(),
                    )
                    .when(ready, |body| {
                        body.when(panes.folders > 0., |body| {
                            body.child(
                                div()
                                    .flex_none()
                                    .h_full()
                                    .w(px(panes.folders))
                                    .child(self.folders_pane(cx)),
                            )
                        })
                        .children(
                            list.map(|list| {
                                div().flex_none().h_full().w(px(panes.models)).child(list)
                            }),
                        )
                        .child(right)
                        .children(
                            make.map(|make| {
                                div().flex_none().h_full().w(px(panes.make)).child(make)
                            }),
                        )
                        .when(panes.rig > 0., |body| {
                            body.child(
                                div()
                                    .flex_none()
                                    .h_full()
                                    .w(px(panes.rig))
                                    .child(self.bones_pane(cx)),
                            )
                        })
                        .children(dividers)
                    }),
            )
            .child(
                // Painted last, when every row on screen has said what it needs.
                canvas(
                    |_, _, _| (),
                    move |_, _, window, cx| {
                        let _ = after.update(cx, |this, _| this.ask_for_pictures());
                        if dragging {
                            follow_drag(after, window);
                        }
                    },
                )
                .absolute()
                .size_0(),
            )
    }
}

/// Until the next paint, passes the window's mouse movements on to the workspace, so
/// that a drag goes on outside of where it began.
fn follow_drag(workspace: WeakEntity<Workspace>, window: &mut Window) {
    let moved = workspace.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase.capture() {
            let _ = moved.update(cx, |this, cx| this.mouse_moved(event, cx));
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase.capture() {
            let _ = workspace.update(cx, |this, cx| this.mouse_released(event, cx));
        }
    });
}

/// `animations/human`: enough of a path to tell folders apart.
fn short_path(dir: &Path) -> String {
    // The top folder, `/` or `C:\`, has no name of its own.
    match dir.parent().and_then(Path::file_name) {
        Some(parent) => format!("{}/{}", parent.to_string_lossy(), file_name(dir)),
        _ => file_name(dir),
    }
}

fn is_own(clip: &ClipId, model: Option<&PathBuf>) -> bool {
    Some(&clip.file) == model
}

fn clip_note(clip: &ClipId, label: &str, model: Option<&PathBuf>) -> Option<String> {
    let file = stem(&clip.file);
    (file != label && !is_own(clip, model)).then_some(file)
}
