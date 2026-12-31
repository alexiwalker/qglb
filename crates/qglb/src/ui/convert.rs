//! The converter: FBX files on the left, what they look like and the animations to put in
//! next to them, and what is to be made on the right.

mod files;
mod make;
mod takes;

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use fbx2glb::Fit as Bones;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    ScrollStrategy, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    component::{
        VirtualListScrollHandle, h_flex,
        input::{InputEvent, InputState},
        tooltip::Tooltip,
    },
    div, px,
};

use super::{Purpose, Workspace, parts::*, stepped};
use crate::{
    bridge::{ClipId, Command, Fit, PictureId, PictureJob},
    convert::{
        self, Before, Fbx, Job, Key, Made, News, Sources, Take, Textures, What, Wish, in_order,
        is_enough,
    },
    library::{Library, file_name, stem},
};

/// How many animation files are converted for the view at the same time.
const PAIRS_AT_ONCE: usize = 2;

/// What the viewer goes back to.
#[derive(Default)]
struct Parked {
    model: Option<PathBuf>,
    clip: Option<ClipId>,
    resting: bool,
    guests: Vec<PathBuf>,
}

/// A search for FBX files that is going on.
struct Scan {
    serial: usize,
    done: usize,
    count: usize,
    seen: HashSet<PathBuf>,
}

struct Run {
    jobs: Rc<Vec<Job>>,
    done: Vec<Option<Result<Made, String>>>,
    stop: Arc<AtomicBool>,
    over: bool,
}

/// An animation on the list.
#[derive(Clone)]
struct Line {
    key: Key,
    title: String,
    seconds: f32,
    on: bool,
    /// Whether it goes with any of the ticked models.
    fits: bool,
    note: Option<String>,
}

/// A name being changed.
struct Renaming {
    key: Key,
    field: Entity<InputState>,
    _changes: Subscription,
}

pub(super) struct Converter {
    pub(super) is_open: bool,
    files: BTreeMap<PathBuf, Arc<Fbx>>,
    /// The same files, for the tree of folders.
    pub(super) shelf: Library,
    scans: HashMap<PathBuf, Scan>,
    scanned: HashSet<PathBuf>,
    serial: usize,
    textures: Textures,
    sources: Arc<Sources>,

    pub(super) find_file: Entity<InputState>,
    pub(super) find_clip: Entity<InputState>,
    list: Rc<Vec<Arc<Fbx>>>,
    lines: Rc<Vec<Line>>,
    /// How many animations are ticked, and how many there are, whatever is searched for.
    counts: (usize, usize),

    ticked: HashSet<PathBuf>,
    /// Animations ticked for the models.
    picked: HashSet<Key>,
    /// Those of them that were ticked along with the only model.
    along: Option<(PathBuf, HashSet<Key>)>,
    /// Animations not wanted where only animations are made.
    left_out: HashSet<Key>,
    names: HashMap<Key, String>,
    renaming: Option<Renaming>,

    /// The file that was clicked last.
    focus: Option<PathBuf>,
    /// The model on show, which may stand in for a file with nothing but animations.
    host: Option<PathBuf>,
    playing: Option<Key>,
    fits: RefCell<HashMap<(u64, u64), Bones>>,
    /// Animations of one file converted for the model of another, by the keys of the
    /// model and the animation file. `None` while that is being done, or if it fails.
    pairs: HashMap<(u64, u64), Option<PathBuf>>,
    wanted_pairs: Vec<(Arc<Fbx>, Arc<Fbx>)>,
    pairing: usize,

    /// Where to save this time.
    pub(super) folder: PathBuf,
    pub(super) name: Entity<InputState>,
    /// What the name in the field is for, and what was typed if it was changed.
    name_for: Option<(PathBuf, bool)>,
    typed: Option<String>,
    jobs: Rc<Vec<Job>>,
    run: Option<Run>,
    converted: HashSet<PathBuf>,

    parked: Parked,
    /// The folder to come back to after a look at the results.
    back: Option<PathBuf>,
    files_scroll: VirtualListScrollHandle,
    lines_scroll: VirtualListScrollHandle,
}

impl Converter {
    pub(super) fn new(folder: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let field = |hint: &'static str, window: &mut Window, cx: &mut Context<Workspace>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        Self {
            is_open: false,
            files: BTreeMap::new(),
            shelf: Library::default(),
            scans: HashMap::new(),
            scanned: HashSet::new(),
            serial: 0,
            textures: Textures::new(),
            sources: Default::default(),
            find_file: field("Find an FBX file", window, cx),
            find_clip: field("Find an animation or file", window, cx),
            list: Default::default(),
            lines: Default::default(),
            counts: (0, 0),
            ticked: HashSet::new(),
            picked: HashSet::new(),
            along: None,
            left_out: HashSet::new(),
            names: HashMap::new(),
            renaming: None,
            focus: None,
            host: None,
            playing: None,
            fits: Default::default(),
            pairs: HashMap::new(),
            wanted_pairs: Vec::new(),
            pairing: 0,
            folder,
            name: field("Name", window, cx),
            name_for: None,
            typed: None,
            jobs: Default::default(),
            run: None,
            converted: HashSet::new(),
            parked: Parked::default(),
            back: None,
            files_scroll: VirtualListScrollHandle::new(),
            lines_scroll: VirtualListScrollHandle::new(),
        }
    }

    pub(super) fn subscriptions(&self, cx: &mut Context<Workspace>) -> Vec<Subscription> {
        let refresh = |this: &mut Workspace,
                       _: Entity<InputState>,
                       event: &InputEvent,
                       cx: &mut Context<Workspace>| {
            if matches!(event, InputEvent::Change) {
                this.refresh_converter(cx);
            }
        };
        vec![
            cx.subscribe(&self.find_file, refresh),
            cx.subscribe(&self.find_clip, refresh),
            cx.subscribe(&self.name, |this, field, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = field.read(cx).value().to_string();
                    let usual = this.converter.usual_name();
                    this.converter.typed = (Some(&value) != usual.as_ref()).then_some(value);
                    this.refresh_converter(cx);
                }
            }),
        ]
    }

    /// The fields to type in, during which letters aren't commands.
    pub(super) fn fields(&self) -> impl Iterator<Item = &Entity<InputState>> {
        let renaming = self.renaming.as_ref().map(|renaming| &renaming.field);
        [&self.find_file, &self.find_clip, &self.name]
            .into_iter()
            .chain(renaming)
    }

    /// What the only file to be made is called if nobody says otherwise.
    fn usual_name(&self) -> Option<String> {
        let (from, all) = self.name_for.as_ref()?;
        Some(if *all {
            "animations".into()
        } else {
            stem(from)
        })
    }

    fn fit(&self, from: &Fbx, clip: usize, model: &Fbx) -> Option<Bones> {
        let key = from.fit_key(clip, model)?;
        if let Some(fit) = self.fits.borrow().get(&key) {
            return Some(*fit);
        }
        let fit = from.fit(clip, model)?;
        self.fits.borrow_mut().insert(key, fit);
        Some(fit)
    }

    fn is_fit(&self, from: &Fbx, clip: usize, model: &Fbx) -> bool {
        from.path == model.path
            || self
                .fit(from, clip, model)
                .is_some_and(|fit| is_enough(&fit))
    }

    /// The ticked files that can be used for what is to be made.
    fn chosen(&self, what: What) -> Vec<Arc<Fbx>> {
        let files = self.ticked.iter().filter_map(|path| self.files.get(path));
        let mut chosen: Vec<_> = files.filter(|fbx| fbx.is_usable(what)).cloned().collect();
        chosen.sort_by(|a, b| in_order(a, b));
        chosen
    }

    fn title(&self, fbx: &Fbx, clip: &convert::FbxClip) -> String {
        let named = self.names.get(&(fbx.path.clone(), clip.index));
        named.unwrap_or(&clip.title).clone()
    }

    fn title_of(&self, key: &Key) -> Option<String> {
        let fbx = self.files.get(&key.0)?;
        Some(self.title(fbx, fbx.clip(key.1)?))
    }

    fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|run| !run.over)
    }

    /// The models that an animation could be shown on, the best one first.
    fn hosts(&self, key: &Key) -> Option<Arc<Fbx>> {
        let from = self.files.get(&key.0)?;
        let fits = |model: &&Arc<Fbx>| model.is_model() && self.is_fit(from, key.1, model);
        let shown = self.host.as_ref().and_then(|path| self.files.get(path));
        let ticked = self.ticked.iter().filter_map(|path| self.files.get(path));
        // The same one each time.
        let ticked = ticked.filter(fits).min_by(|a, b| in_order(a, b));
        shown
            .filter(|model| fits(model))
            .or(ticked)
            .or_else(|| Some(from).filter(fits))
            .or_else(|| self.files.values().find(fits))
            .cloned()
    }

    /// What is being read.
    fn progress(&self) -> Option<(usize, usize)> {
        (!self.scans.is_empty()).then(|| {
            self.scans
                .values()
                .fold((0, 0), |sum, scan| (sum.0 + scan.done, sum.1 + scan.count))
        })
    }
}

impl Workspace {
    pub(super) fn converting(&self) -> bool {
        self.converter.is_open
    }

    /// The files that the folders are about.
    pub(super) fn shelf(&self) -> &Library {
        if self.converting() {
            &self.converter.shelf
        } else {
            &self.library
        }
    }

    pub(super) fn open_converter(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.converting() == open {
            return;
        }
        self.menu = None;
        self.message = None;
        self.converter.is_open = open;
        if open {
            let parked = Parked {
                model: self.model.take(),
                clip: self.clip.take(),
                resting: std::mem::take(&mut self.resting),
                guests: std::mem::take(&mut self.guests),
            };
            self.send(Command::Compare(Vec::new()));
            self.send(Command::Stop);
            self.send(Command::Point(None));
            self.converter.parked = parked;
            self.send_drawing();
            if self.converter.scanned.is_empty() {
                cx.background_spawn(async { convert::trim_cache() })
                    .detach();
            }
            for root in self.settings.roots.clone() {
                if !self.converter.scanned.contains(&root) {
                    self.scan(root, cx);
                }
            }
            if let Some(back) = self.converter.back.take() {
                self.go(back, cx);
            }
            self.refresh_converter(cx);
            match self.converter.host.clone() {
                Some(_) => self.show_host(cx),
                None => self.look_at_something(cx),
            }
        } else {
            let parked = std::mem::take(&mut self.converter.parked);
            self.model = None;
            self.clip = parked.clip;
            self.resting = parked.resting;
            self.guests = parked.guests;
            self.send(Command::Compare(self.guests.clone()));
            self.send_drawing();
            self.list_models(cx);
            match parked.model {
                Some(model) => self.open_model(model, window, cx),
                None => {
                    self.send(Command::Stop);
                    self.list_clips(cx);
                }
            }
        }
        cx.notify();
    }

    // --------------------------------------------------------- reading

    pub(super) fn scan(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let c = &mut self.converter;
        c.serial += 1;
        c.scanned.insert(root.clone());
        let serial = c.serial;
        let scan = Scan {
            serial,
            done: 0,
            count: 0,
            seen: HashSet::new(),
        };
        c.scans.insert(root.clone(), scan);
        let known: HashMap<_, _> = c
            .files
            .iter()
            .filter(|(path, _)| path.starts_with(&root))
            .map(|(path, fbx)| (path.clone(), fbx.clone()))
            .collect();
        let textures = c.textures.clone();
        let (send, news) = async_channel::unbounded();
        let dir = root.clone();
        cx.background_spawn(async move { convert::scan(&dir, &known, &textures, &send) })
            .detach();
        cx.spawn(async move |this, cx| {
            while let Ok(first) = news.recv().await {
                let mut all = vec![first];
                while let Ok(more) = news.try_recv() {
                    all.push(more);
                }
                let go_on = this.update(cx, |this, cx| this.take_news(&root, serial, all, cx));
                if !go_on.unwrap_or(false) {
                    return;
                }
                // Laying out long lists again and again would only slow the reading down.
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
            }
            let _ = this.update(cx, |this, cx| this.end_scan(&root, serial, cx));
        })
        .detach();
        cx.notify();
    }

    /// Returns whether anyone still wants to know.
    fn take_news(
        &mut self,
        root: &Path,
        serial: usize,
        all: Vec<News>,
        cx: &mut Context<Self>,
    ) -> bool {
        let c = &mut self.converter;
        let Some(scan) = c.scans.get_mut(root).filter(|scan| scan.serial == serial) else {
            return false;
        };
        for news in all {
            match news {
                News::Count(count) => scan.count = count,
                News::Same(path) => {
                    scan.done += 1;
                    scan.seen.insert(path);
                }
                News::Read(found) => {
                    scan.done += 1;
                    scan.seen.insert(found.fbx.path.clone());
                    c.shelf.insert(Arc::new(found.entry));
                    if let Some(preview) = found.preview {
                        self.library.keep(Arc::new(preview));
                    }
                    let path = found.fbx.path.clone();
                    c.files.insert(path, Arc::new(found.fbx));
                }
            }
        }
        self.refresh_converter(cx);
        self.catch_up(cx);
        true
    }

    fn end_scan(&mut self, root: &Path, serial: usize, cx: &mut Context<Self>) {
        let c = &mut self.converter;
        if c.scans.get(root).is_none_or(|scan| scan.serial != serial) {
            return;
        }
        let Some(scan) = c.scans.remove(root) else {
            return;
        };
        let gone: Vec<_> = c
            .files
            .keys()
            .filter(|path| path.starts_with(root) && !scan.seen.contains(*path))
            .cloned()
            .collect();
        for path in gone {
            self.converter.forget(&path);
        }
        self.refresh_converter(cx);
        self.catch_up(cx);
    }

    /// The folder was taken off the list.
    pub(super) fn close_scan(&mut self, root: &Path) {
        let c = &mut self.converter;
        c.scans.remove(root);
        c.scanned.remove(root);
        let gone: Vec<_> = c
            .files
            .keys()
            .filter(|path| path.starts_with(root))
            .cloned()
            .collect();
        for path in gone {
            c.forget(&path);
        }
    }

    /// Shows what was asked for before it had been read.
    fn catch_up(&mut self, cx: &mut Context<Self>) {
        if !self.converting() {
            return;
        }
        let c = &self.converter;
        // Another version of the file on show has another preview.
        let host = c.host.as_ref().and_then(|path| c.files.get(path));
        let preview = host.and_then(|fbx| Some(fbx.read.as_ref().ok()?.preview.clone()));
        if self.model.is_none() || preview != self.model {
            self.look_at_something(cx);
        }
    }

    // --------------------------------------------------------- showing

    fn look_at_something(&mut self, cx: &mut Context<Self>) {
        let c = &self.converter;
        let path = match &c.focus {
            Some(path) => c.files.get(path).map(|_| path.clone()),
            None => c
                .list
                .iter()
                .find(|fbx| fbx.is_model())
                .or_else(|| c.list.iter().find(|fbx| fbx.read.is_ok()))
                .map(|fbx| fbx.path.clone()),
        };
        if let Some(path) = path {
            self.look_at(path, cx);
        }
    }

    /// Shows a file: the model, or its first animation on another one.
    pub(super) fn look_at(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let c = &mut self.converter;
        let Some(fbx) = c.files.get(&path).cloned() else {
            return;
        };
        c.focus = Some(path.clone());
        let own = fbx
            .clips()
            .iter()
            .map(|clip| (path.clone(), clip.index))
            .find(|key| c.playing.as_ref() == Some(key))
            .or_else(|| Some((path.clone(), fbx.clips().first()?.index)));
        if fbx.is_model() {
            // One from another file goes on if this model has none of its own.
            let going_on = c.playing.clone().filter(|key| {
                let from = c.files.get(&key.0);
                from.is_some_and(|from| c.is_fit(from, key.1, &fbx))
            });
            c.playing = own.or(going_on);
            c.host = Some(path);
        } else {
            c.host = own
                .as_ref()
                .and_then(|key| Some(c.hosts(key)?.path.clone()));
            c.playing = own;
        }
        self.show_host(cx);
        self.refresh_converter(cx);
    }

    /// Plays an animation on whichever model it goes with.
    pub(super) fn watch(&mut self, key: Key, cx: &mut Context<Self>) {
        let c = &mut self.converter;
        let host = c.hosts(&key).map(|fbx| fbx.path.clone());
        // Still the same file unless another model had to take over.
        if host != c.host || host.is_none() {
            c.focus = host.clone().or(Some(key.0.clone()));
            c.host = host;
        }
        c.playing = Some(key);
        self.paused = false;
        self.show_host(cx);
        cx.notify();
    }

    fn show_host(&mut self, cx: &mut Context<Self>) {
        self.message = None;
        let c = &self.converter;
        let host = c.host.as_ref().and_then(|path| c.files.get(path));
        let preview = host.and_then(|fbx| Some(fbx.read.as_ref().ok()?.preview.clone()));
        self.resting = false;
        if self.model != preview {
            self.model = preview.clone();
            self.clip = None;
            self.toggled.clear();
            match preview {
                Some(preview) => self.send(Command::Open(preview)),
                None => self.send(Command::Stop),
            }
        }
        self.start_clip(cx);
    }

    /// Plays what was chosen, once it has been converted for the model on show.
    fn start_clip(&mut self, cx: &mut Context<Self>) {
        let c = &self.converter;
        let host = c.host.as_ref().and_then(|path| c.files.get(path)).cloned();
        let id = match (host, c.playing.clone()) {
            (Some(host), Some(key)) => self.clip_on(&host, &key, cx),
            _ => None,
        };
        match id {
            Some(id) if self.clip.as_ref() != Some(&id) => self.play(id, self.paused),
            Some(id) if self.snapshot.playback.is_none() => self.play(id, self.paused),
            Some(_) => {}
            None => {
                if self.clip.take().is_some() {
                    self.send(Command::Stop);
                }
            }
        }
    }

    /// The animation as converted for a model, if that has been done; otherwise it is
    /// started.
    fn clip_on(&mut self, model: &Arc<Fbx>, key: &Key, cx: &mut Context<Self>) -> Option<ClipId> {
        let from = self.converter.files.get(&key.0)?.clone();
        let to = model.read.as_ref().ok()?;
        let file = if from.path == model.path {
            to.preview.clone()
        } else {
            if !self.converter.is_fit(&from, key.1, model) {
                return None;
            }
            let pair = (to.key, from.read.as_ref().ok()?.key);
            match self.converter.pairs.get(&pair) {
                Some(file) => file.clone()?,
                None => {
                    self.converter.pairs.insert(pair, None);
                    self.converter.wanted_pairs.push((model.clone(), from));
                    self.convert_pairs(cx);
                    return None;
                }
            }
        };
        let name = key.1.to_string();
        let clips = &self.library.get(&file)?.clips;
        let index = clips.iter().find(|c| c.name.as_ref() == Some(&name))?.index;
        Some(ClipId { file, index })
    }

    fn convert_pairs(&mut self, cx: &mut Context<Self>) {
        while self.converter.pairing < PAIRS_AT_ONCE
            // Those asked for last are the ones on screen.
            && let Some((model, clips)) = self.converter.wanted_pairs.pop()
        {
            self.converter.pairing += 1;
            let sources = self.converter.sources.clone();
            cx.spawn(async move |this, cx| {
                let work = {
                    let (model, clips) = (model.clone(), clips.clone());
                    cx.background_spawn(async move { convert::show_on(&model, &clips, &sources) })
                };
                let made = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.converter.pairing -= 1;
                    match made {
                        Ok(file) => {
                            if let (Ok(to), Ok(from)) = (&model.read, &clips.read) {
                                let pair = (to.key, from.key);
                                this.converter.pairs.insert(pair, Some(file.path.clone()));
                            }
                            this.library.keep(Arc::new(file));
                        }
                        Err(error) => bevy::log::warn!(
                            "Couldn't show {} on {}: {error}",
                            clips.path.display(),
                            model.path.display()
                        ),
                    }
                    this.convert_pairs(cx);
                    if this.converting() && !this.resting && this.clip.is_none() {
                        this.start_clip(cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The picture of a file: the model as it stands, or an animation's pose.
    fn fbx_picture(&mut self, fbx: &Fbx, cx: &mut Context<Self>) -> Option<PictureJob> {
        if fbx.is_model() {
            let id = PictureId {
                model: fbx.read.as_ref().ok()?.preview.clone(),
                clip: None,
            };
            return Some(PictureJob { id, fit: Fit::Same });
        }
        let key = (fbx.path.clone(), fbx.clips().first()?.index);
        self.pose(&key, cx)
    }

    fn pose(&mut self, key: &Key, cx: &mut Context<Self>) -> Option<PictureJob> {
        let host = self.converter.hosts(key)?;
        let clip = self.clip_on(&host, key, cx)?;
        let model = self.library.get(&host.read.as_ref().ok()?.preview)?;
        let fit = self.fit_on(&clip, model).ok()?;
        let id = PictureId {
            model: model.path.clone(),
            clip: Some(clip),
        };
        Some(PictureJob { id, fit })
    }

    pub(super) fn converter_label(&self) -> Option<String> {
        self.converter.title_of(self.converter.playing.as_ref()?)
    }

    pub(super) fn step_file(&mut self, step: isize, cx: &mut Context<Self>) {
        let c = &self.converter;
        let current = c
            .list
            .iter()
            .position(|fbx| Some(&fbx.path) == c.focus.as_ref());
        if let Some(next) = stepped(current, step, c.list.len()) {
            let path = c.list[next].path.clone();
            self.look_at(path, cx);
            self.show_file(next);
        }
    }

    pub(super) fn step_line(&mut self, step: isize, cx: &mut Context<Self>) {
        let c = &self.converter;
        let current = c
            .lines
            .iter()
            .position(|line| Some(&line.key) == c.playing.as_ref());
        if let Some(next) = stepped(current, step, c.lines.len()) {
            let key = c.lines[next].key.clone();
            c.lines_scroll.scroll_to_item(next, ScrollStrategy::Nearest);
            self.watch(key, cx);
        }
    }

    // -------------------------------------------------------- choosing

    /// Works out the lists and what is to be made.
    pub(super) fn refresh_converter(&mut self, cx: &mut Context<Self>) {
        if !self.converting() {
            return;
        }
        let what = self.settings.convert.what;
        let words = |field: &Entity<InputState>| field.read(cx).value().trim().to_lowercase();
        let (file_words, clip_words) = (
            words(&self.converter.find_file),
            words(&self.converter.find_clip),
        );

        let c = &mut self.converter;
        if what == What::Picked {
            c.tick_along();
        }
        let deep = self.settings.deep;
        let under = |path: &Path| {
            if deep {
                path.starts_with(&self.folder)
            } else {
                path.parent() == Some(&self.folder)
            }
        };
        let mut list: Vec<_> = c
            .files
            .range(self.folder.clone()..)
            .take_while(|(path, _)| path.starts_with(&self.folder))
            .filter(|(path, _)| under(path) && stem(path).to_lowercase().contains(&file_words))
            .map(|(_, fbx)| fbx.clone())
            .collect();
        list.sort_by(|a, b| in_order(a, b));
        c.list = Rc::new(list);

        let chosen = c.chosen(what);
        // Where animations come from: those in this folder, and those already ticked.
        let mut from: Vec<Arc<Fbx>> = match what {
            What::Picked => {
                let ticked: HashSet<&PathBuf> = c.picked.iter().map(|(path, _)| path).collect();
                c.files
                    .iter()
                    .filter(|(path, _)| under(path) || ticked.contains(path))
                    .map(|(_, fbx)| fbx.clone())
                    .collect()
            }
            What::Own => {
                let focus = c.focus.as_ref().and_then(|path| c.files.get(path));
                focus.cloned().into_iter().collect()
            }
            What::Model => Vec::new(),
            What::Animations => chosen.clone(),
        };
        from.sort_by(|a, b| {
            let models = |fbx: &Fbx| fbx.is_model();
            models(a).cmp(&models(b)).then_with(|| in_order(a, b))
        });
        let (mut lines, mut takes, mut counts) = (Vec::new(), Vec::new(), (0, 0));
        for fbx in &from {
            for clip in fbx.clips() {
                let key = (fbx.path.clone(), clip.index);
                let on = match what {
                    What::Animations => !c.left_out.contains(&key),
                    What::Picked => c.picked.contains(&key),
                    _ => true,
                };
                let title = c.title(fbx, clip);
                if on && matches!(what, What::Picked | What::Animations) {
                    takes.push(Take {
                        from: fbx.clone(),
                        clip: clip.index,
                        name: title.clone(),
                    });
                }
                let (fits, note) = if what == What::Picked && !chosen.is_empty() {
                    c.note(fbx, clip.index, &chosen)
                } else {
                    (true, None)
                };
                if !fits && self.settings.convert.only_fitting {
                    continue;
                }
                counts.0 += usize::from(on);
                counts.1 += 1;
                let found = title.to_lowercase().contains(&clip_words)
                    || fbx.stem().to_lowercase().contains(&clip_words);
                if found {
                    lines.push(Line {
                        key,
                        title,
                        seconds: clip.seconds,
                        on,
                        fits,
                        note,
                    });
                }
            }
        }
        c.lines = Rc::new(lines);
        c.counts = counts;

        let roots = &self.settings.roots;
        let folder = &self.folder;
        let choices = &self.settings.convert;
        let only = match what {
            What::Animations if choices.one_file => {
                takes.first().map(|take| (take.from.path.clone(), true))
            }
            _ if chosen.len() == 1 => Some((chosen[0].path.clone(), false)),
            _ => None,
        };
        let same = match (&only, &c.name_for) {
            // It doesn't matter which animation is the first of them.
            (Some((_, true)), Some((_, true))) => true,
            (only, before) => only == before,
        };
        if !same {
            c.typed = None;
        }
        let jobs = convert::plan(&Wish {
            choices,
            folder: &c.folder,
            top: &|path| {
                if path.starts_with(folder) {
                    return folder.clone();
                }
                let root = roots.iter().find(|root| path.starts_with(root));
                root.cloned()
                    .or_else(|| Some(path.parent()?.to_path_buf()))
                    .unwrap_or_default()
            },
            files: &chosen,
            takes: &takes,
            title: &|fbx, clip| c.title(fbx, clip),
            fits: &|from, clip, model| c.is_fit(from, clip, model),
            exists: &|path| path.exists(),
            name: c.typed.as_deref().filter(|_| only.is_some()),
        });
        c.jobs = Rc::new(jobs);
        // The field takes on the new name when it is drawn next.
        if !same {
            c.name_for = None;
        }
        cx.notify();
    }

    /// Something was ticked or chosen, which makes the last results old news.
    fn choose(&mut self, cx: &mut Context<Self>) {
        if self.converter.run.as_ref().is_some_and(|run| run.over) {
            self.converter.run = None;
        }
        self.refresh_converter(cx);
        self.save();
    }

    fn start_converting(&mut self, cx: &mut Context<Self>) {
        if self.converter.is_running() {
            return;
        }
        // Files may have come or gone since the last look.
        self.converter.run = None;
        self.refresh_converter(cx);
        let c = &mut self.converter;
        let jobs = c.jobs.iter().filter(|job| job.before != Before::Skipped);
        let jobs: Vec<Job> = jobs.cloned().collect();
        if jobs.is_empty() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        c.run = Some(Run {
            done: jobs.iter().map(|_| None).collect(),
            jobs: Rc::new(jobs.clone()),
            stop: stop.clone(),
            over: false,
        });
        let sources = c.sources.clone();
        let (send, results) = async_channel::unbounded();
        cx.background_spawn(async move { convert::convert(&jobs, &sources, &stop, &send) })
            .detach();
        cx.spawn(async move |this, cx| {
            while let Ok((i, result)) = results.recv().await {
                let _ = this.update(cx, |this, cx| {
                    let c = &mut this.converter;
                    if let Some(run) = &mut c.run {
                        if result.is_ok() {
                            let job = &run.jobs[i];
                            if job.bodiless {
                                let from = job.takes.iter().map(|take| take.from.path.clone());
                                c.converted.extend(from);
                            } else {
                                c.converted.insert(job.from.path.clone());
                            }
                        }
                        run.done[i] = Some(result);
                    }
                    cx.notify();
                });
            }
            let _ = this.update(cx, |this, cx| this.end_run(cx));
        })
        .detach();
        cx.notify();
    }

    fn end_run(&mut self, cx: &mut Context<Self>) {
        let Some(run) = &mut self.converter.run else {
            return;
        };
        run.over = true;
        // So that the viewer knows of them.
        let made = run.done.iter().flatten().flatten().map(|made| &made.to);
        let roots: HashSet<_> = made
            .filter_map(|path| {
                let roots = self.settings.roots.iter();
                roots.filter(|root| path.starts_with(root)).max().cloned()
            })
            .collect();
        for root in roots {
            self.search(root, None, cx);
        }
        self.refresh_converter(cx);
    }

    fn cancel_run(&mut self) {
        if let Some(run) = &self.converter.run {
            run.stop.store(true, Relaxed);
        }
    }

    fn show_in_viewer(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let back = self.folder.clone();
        self.open_converter(false, window, cx);
        self.converter.back = Some(back);
        if let Some(dir) = path.parent() {
            // With all that was saved, rather than only one folder of it.
            let top = &self.converter.folder;
            let top = if dir.starts_with(top) { top } else { dir };
            self.open_folder(top.to_path_buf(), None, cx);
            if self.folder != dir {
                self.go(dir.to_path_buf(), cx);
            }
        }
        self.open_model(path, window, cx);
    }

    /// Dropped onto the window: reads the folder they are in and ticks them.
    pub(super) fn drop_fbx(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.converter.back = None;
        self.open_converter(true, window, cx);
        if let Some(parent) = paths.first().and_then(|path| path.parent()) {
            self.open_folder(parent.to_path_buf(), None, cx);
        }
        self.converter.focus = paths.first().cloned();
        self.converter.host = None;
        self.converter.ticked.extend(paths);
        self.choose(cx);
        self.look_at_something(cx);
    }

    /// Looks for the textures that weren't found in a folder, for all files that need them.
    pub(super) fn find_textures(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let c = &self.converter;
        let names: HashSet<String> = c
            .files
            .values()
            .flat_map(|fbx| fbx.missing())
            .map(|name| name.to_lowercase())
            .collect();
        let folder = dir.clone();
        let found = cx.background_spawn(async move { convert::find_textures(&folder, &names) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if found.is_empty() {
                    this.message = Some(format!(
                        "None of the missing textures are in {}.",
                        file_name(&dir)
                    ));
                    cx.notify();
                    return;
                }
                this.converter.textures.extend(found);
                let roots: Vec<_> = this.converter.scanned.iter().cloned().collect();
                for root in roots {
                    this.scan(root, cx);
                }
            });
        })
        .detach();
    }

    /// The file that was clicked, if it is there.
    fn focused(&self) -> Option<&Arc<Fbx>> {
        let c = &self.converter;
        c.focus.as_ref().and_then(|path| c.files.get(path))
    }

    // ------------------------------------------------- on the picture

    pub(super) fn converter_hint(&self) -> Option<&'static str> {
        let Some(fbx) = self.focused() else {
            return Some("Choose an FBX file on the left, or drop some here");
        };
        Some(match &fbx.read {
            Err(_) => "This file can't be read, so it may be an unfinished download",
            Ok(_) if fbx.clips().is_empty() => "There is nothing to see in this file",
            Ok(_) => "None of the models found so far has the skeleton for this animation",
        })
    }

    pub(super) fn converter_caption(&self) -> Option<(String, String)> {
        let fbx = self.focused()?;
        let facts = match &fbx.read {
            Err(error) => error.clone(),
            Ok(read) if fbx.is_model() => {
                let info = &read.info;
                let mut facts = vec![many(info.triangles, "triangle")];
                if info.joints > 0 {
                    facts.push(many(info.joints, "bone"));
                }
                if info.textures > 0 {
                    facts.push(many(info.textures, "texture"));
                }
                facts.join(", ")
            }
            Ok(_) => match &self.converter.host {
                Some(host) => format!("Animation, shown on {}", stem(host)),
                None if fbx.clips().is_empty() => String::new(),
                None => many(fbx.clips().len(), "animation"),
            },
        };
        Some((fbx.stem(), facts))
    }

    /// Says which textures weren't found, and offers to look for them.
    pub(super) fn missing_textures(
        &self,
        covered: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let host = self.converter.host.as_ref().filter(|_| self.converting())?;
        let missing = self.converter.files.get(host)?.missing();
        if missing.is_empty() || covered {
            return None;
        }
        let p = palette(cx);
        let text = match missing {
            [one] => format!("The texture {one} isn't next to this file."),
            [one, other] => format!("The textures {one} and {other} aren't next to this file."),
            [one, rest @ ..] => format!(
                "{} textures aren't next to this file: {one} and {} more.",
                missing.len(),
                rest.len()
            ),
            [] => return None,
        };
        Some(
            h_flex()
                .id("missing")
                .absolute()
                .left(px(14.))
                .right(px(14.))
                .bottom(px(14.))
                .px(px(14.))
                .py(px(8.))
                .gap(px(10.))
                .rounded(px(12.))
                .bg(p.surface)
                .border_1()
                .border_color(p.line)
                .shadow_lg()
                .tooltip({
                    let all = missing.join("\n");
                    move |window, cx| Tooltip::new(all.clone()).build(window, cx)
                })
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .child(div().flex_1().min_w_0().child(text))
                .child(
                    bordered("find-textures", cx)
                        .child("Find them")
                        .tip("Look for them in another folder")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_for_folder(Purpose::Textures, window, cx)
                        })),
                ),
        )
    }
}

impl Converter {
    fn forget(&mut self, path: &Path) {
        self.files.remove(path);
        self.shelf.forget(path);
        self.ticked.remove(path);
        self.picked.retain(|(file, _)| file != path);
    }

    /// The only model that is ticked brings its own animations along. With several, that is
    /// up to the switch: what is ticked is for all of them.
    fn tick_along(&mut self) {
        let chosen = self.chosen(What::Picked);
        let only = match &chosen[..] {
            [only] => Some(only),
            _ => None,
        };
        if self.along.as_ref().map(|(path, _)| path) == only.map(|fbx| &fbx.path) {
            return;
        }
        if let Some((_, keys)) = self.along.take() {
            self.picked.retain(|key| !keys.contains(key));
        }
        if let Some(fbx) = only {
            let keys = fbx.clips().iter().map(|c| (fbx.path.clone(), c.index));
            let keys: HashSet<Key> = keys.filter(|key| !self.picked.contains(key)).collect();
            self.picked.extend(keys.iter().cloned());
            self.along = Some((fbx.path.clone(), keys));
        }
    }

    /// Whether an animation goes with any of the models, and what to say about it.
    fn note(&self, from: &Fbx, clip: usize, models: &[Arc<Fbx>]) -> (bool, Option<String>) {
        let fitting = models
            .iter()
            .filter(|model| self.is_fit(from, clip, model))
            .count();
        let note = match (fitting, models) {
            (0, _) => Some("other skeleton".into()),
            (_, [model]) if model.path == from.path => None,
            (_, [model]) => self.fit(from, clip, model).and_then(|fit| {
                if fit.matched * 10 < fit.total * 9 {
                    Some(format!("{} of {} bones", fit.matched, fit.total))
                } else {
                    (!fit.same_build).then(|| "other body".into())
                }
            }),
            (n, all) => (n < all.len()).then(|| format!("fits {n} of {}", all.len())),
        };
        (fitting > 0, note)
    }
}

/// `~/Models` rather than `/home/someone/Models`.
fn homely(path: &Path) -> String {
    let home = std::env::home_dir();
    match home.as_ref().and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

/// The end of a long path, which says more than its beginning.
fn shortened(path: &Path) -> String {
    let whole = homely(path);
    if whole.chars().count() <= 30 {
        return whole;
    }
    match path.parent().and_then(Path::file_name) {
        Some(parent) => format!("…/{}/{}", parent.display(), file_name(path)),
        None => whole,
    }
}

fn many(count: usize, one: &str) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{} {one}{s}", thousands(count))
}
