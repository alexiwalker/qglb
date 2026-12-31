//! FBX files: finding and reading them, and making GLB or glTF files of them.
//!
//! The 3D view and the lists can only show glTF. So each FBX file gets a converted copy
//! in the cache as soon as it is read, and so does each animation file for each model that
//! it is shown on. Those copies are made just like the files that are saved in the end, and
//! are what is played: what moves oddly in the view moves the same way in the result.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, SystemTime},
};

use fbx2glb::{Error, Fit, Format, Outline, Pick, Source};
use serde::{Deserialize, Serialize};

use crate::{
    library::{self, ModelFile, file_name, natural, stem},
    settings,
};

/// To be raised when the copies in the cache come out differently.
const VERSION: u32 = 1;
/// How much the cache may hold, which is looked at when the converter is opened.
const CACHE: u64 = 2_000_000_000;
/// The size of the FBX files that are kept open for the next conversion.
const KEPT: u64 = 400_000_000;
/// Large files take a multiple of their size while they are read.
const THREADS: usize = 4;
/// No skeleton comes close to this, and readers of glTF, ours too, go down step by step.
const DEEPEST: usize = 300;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum What {
    #[default]
    Picked,
    Own,
    Model,
    Animations,
}

/// What to do about a file that is already there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Exists {
    Skip,
    Replace,
    #[default]
    Both,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ending {
    #[default]
    Glb,
    Gltf,
}

impl Ending {
    pub fn text(self) -> &'static str {
        match self {
            Self::Glb => ".glb",
            Self::Gltf => ".gltf",
        }
    }
}

/// What to make of the ticked files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    pub what: What,
    /// Each model's own animations besides those picked for all.
    pub keep_own: bool,
    /// All animations in one file.
    pub one_file: bool,
    pub ending: Ending,
    /// Next to the FBX files rather than in one place.
    pub beside: bool,
    /// The place to save to if nothing else is chosen.
    pub folder: PathBuf,
    pub subfolders: bool,
    pub exists: Exists,
    /// Leaves animations for other skeletons off the list.
    pub only_fitting: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            what: What::Picked,
            keep_own: true,
            one_file: false,
            ending: Ending::Glb,
            beside: false,
            folder: std::env::home_dir()
                .unwrap_or_default()
                .join("Models")
                .join("converted"),
            subfolders: true,
            exists: Exists::Both,
            only_fitting: true,
        }
    }
}

pub fn is_fbx(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ending| ending.eq_ignore_ascii_case("fbx"))
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// Textures found elsewhere than next to the FBX files, by their names in small letters.
pub type Textures = BTreeMap<String, PathBuf>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FbxClip {
    /// Its place among all clips of the file, also those where nothing happens.
    pub index: usize,
    pub title: String,
    pub seconds: f32,
}

/// What there is to know about an FBX file without reading it again.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Info {
    pub triangles: usize,
    pub joints: usize,
    pub textures: usize,
    pub clips: Vec<FbxClip>,
    /// Textures that couldn't be found.
    pub missing: Vec<String>,
    outline: Outline,
    /// The same for all files with the same bones.
    bones: u64,
}

pub struct Read {
    pub info: Info,
    /// The converted copy to look at.
    pub preview: PathBuf,
    /// Another one if the file or its textures change.
    pub key: u64,
    /// Textures from elsewhere that it uses.
    textures: Textures,
}

pub struct Fbx {
    pub path: PathBuf,
    pub bytes: u64,
    modified: Option<SystemTime>,
    /// Or else why it can't be read.
    pub read: Result<Read, String>,
}

impl Fbx {
    pub fn info(&self) -> Option<&Info> {
        self.read.as_ref().ok().map(|read| &read.info)
    }

    pub fn is_model(&self) -> bool {
        self.info().is_some_and(|info| info.triangles > 0)
    }

    pub fn clips(&self) -> &[FbxClip] {
        self.info().map_or(&[], |info| &info.clips)
    }

    pub fn clip(&self, index: usize) -> Option<&FbxClip> {
        self.clips().iter().find(|clip| clip.index == index)
    }

    pub fn missing(&self) -> &[String] {
        self.info().map_or(&[], |info| &info.missing)
    }

    pub fn stem(&self) -> String {
        stem(&self.path)
    }

    /// Whether there is anything to make of it.
    pub fn is_usable(&self, what: What) -> bool {
        match what {
            What::Animations => !self.clips().is_empty(),
            _ => self.is_model(),
        }
    }

    /// How well one of its clips goes with a model.
    pub fn fit(&self, clip: usize, model: &Fbx) -> Option<Fit> {
        Some(self.info()?.outline.fit(clip, &model.info()?.outline))
    }

    /// The same for all clips and models with which [`Fbx::fit`] gives the same.
    pub fn fit_key(&self, clip: usize, model: &Fbx) -> Option<(u64, u64)> {
        let info = self.info()?;
        let mut hasher = DefaultHasher::new();
        info.bones.hash(&mut hasher);
        info.outline.moved.get(clip)?.hash(&mut hasher);
        Some((hasher.finish(), model.info()?.bones))
    }

    fn open(&self) -> Result<Source, String> {
        let textures = self.read.as_ref().map(|read| &read.textures);
        open(&self.path, textures.unwrap_or(&Textures::new()))
    }
}

/// Whether an animation is of use on a model that has some of its bones.
pub fn is_enough(fit: &Fit) -> bool {
    fit.matched > 0 && fit.matched * 2 >= fit.total
}

/// A file that was read, with what the lists need to know of it.
pub struct Found {
    pub fbx: Fbx,
    /// The file as if it were a glTF one.
    pub entry: ModelFile,
    pub preview: Option<ModelFile>,
}

pub enum News {
    /// How many files there are.
    Count(usize),
    Read(Box<Found>),
    /// It is as it was.
    Same(PathBuf),
}

/// Reads all FBX files in `root`, except for those `known` that haven't changed.
pub fn scan(
    root: &Path,
    known: &HashMap<PathBuf, Arc<Fbx>>,
    textures: &Textures,
    news: &async_channel::Sender<News>,
) {
    let mut paths = library::find(root, is_fbx);
    // From the folder on show to those further down.
    paths.sort_by(|a, b| {
        let depth = |path: &Path| path.components().count();
        depth(a).cmp(&depth(b)).then_with(|| a.cmp(b))
    });
    if news.send_blocking(News::Count(paths.len())).is_err() {
        return;
    }
    let next = AtomicUsize::new(0);
    let work = || {
        while let Some(path) = paths.get(next.fetch_add(1, Relaxed)) {
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            let modified = meta.modified().ok();
            let same = known.get(path).is_some_and(|fbx| {
                fbx.modified == modified && fbx.bytes == meta.len()
                    // Its textures may have turned up.
                    && fbx.read.is_ok() && fbx.missing().is_empty()
            });
            let message = if same {
                News::Same(path.clone())
            } else {
                News::Read(Box::new(look_at(path, meta.len(), modified, textures)))
            };
            if news.send_blocking(message).is_err() {
                return;
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..threads() {
            scope.spawn(work);
        }
    });
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2).min(THREADS))
}

fn look_at(path: &Path, bytes: u64, modified: Option<SystemTime>, textures: &Textures) -> Found {
    let work = || {
        let none = Textures::new();
        let read = read(path, bytes, modified, &none)?;
        let found: Textures = read
            .0
            .info
            .missing
            .iter()
            .filter_map(|name| {
                let name = name.to_lowercase();
                Some((name.clone(), textures.get(&name)?.clone()))
            })
            .collect();
        if found.is_empty() {
            Ok(read)
        } else {
            self::read(path, bytes, modified, &found)
        }
    };
    let (read, preview) = match guard(work) {
        Ok((read, preview)) => (Ok(read), Some(preview)),
        Err(error) => (Err(error), None),
    };
    let entry = preview
        .as_ref()
        .and_then(|preview| library::read_model(&preview.path, bytes, modified))
        .map_or_else(
            || ModelFile::unread(path.to_path_buf(), bytes),
            |mut entry| {
                entry.path = path.to_path_buf();
                entry
            },
        );
    Found {
        fbx: Fbx {
            path: path.to_path_buf(),
            bytes,
            modified,
            read,
        },
        entry,
        preview,
    }
}

/// A broken file must not take the app with it.
fn guard<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("Something in it can't be handled".into()))
}

fn plainly(error: Error) -> String {
    match error {
        Error::Fbx(text) => text,
        Error::Read(_, error) | Error::Write(_, error) => error.to_string(),
        error => error.to_string(),
    }
}

fn open(path: &Path, textures: &Textures) -> Result<Source, String> {
    let mut source = Source::open(path).map_err(plainly)?;
    if source.depth() > DEEPEST {
        return Err(format!("It nests {} objects in each other", source.depth()));
    }
    for (name, place) in textures {
        if let Ok(bytes) = std::fs::read(place) {
            source.add_file(name, bytes);
        }
    }
    Ok(source)
}

/// Every clip in which something happens, called by its number.
fn numbered(source: &Source) -> Vec<Pick<'_>> {
    let clips = source.clips().iter().enumerate();
    clips
        .filter(|(_, clip)| clip.moves)
        .map(|(index, _)| Pick {
            source,
            clip: index,
            name: index.to_string(),
        })
        .collect()
}

/// Reads a file and makes the copy to look at, or takes both from the cache.
fn read(
    path: &Path,
    bytes: u64,
    modified: Option<SystemTime>,
    textures: &Textures,
) -> Result<(Read, ModelFile), String> {
    let mut hasher = DefaultHasher::new();
    (VERSION, path, bytes, modified, textures).hash(&mut hasher);
    let key = hasher.finish();
    let folder = settings::cache()
        .ok_or("There is no folder for the preview")?
        .join(format!("{key:016x}"));
    // The view shows the name of the file.
    let preview = folder.join(format!("{}.glb", stem(path)));
    let notes = folder.join("info.json");
    let done = |info: Info| -> Option<(Read, ModelFile)> {
        let size = std::fs::metadata(&preview).ok()?.len();
        let file = library::read_model(&preview, size, None)?;
        let read = Read {
            info,
            preview: preview.clone(),
            key,
            textures: textures.clone(),
        };
        Some((read, file))
    };

    let known = std::fs::read(&notes)
        .ok()
        .and_then(|text| serde_json::from_slice::<Info>(&text).ok())
        // The textures may have turned up since.
        .filter(|info| info.missing.is_empty());
    if let Some(known) = known.and_then(done) {
        // What was used last is thrown away last.
        if let Ok(file) = std::fs::File::options().write(true).open(&notes) {
            let _ = file.set_modified(SystemTime::now());
        }
        return Ok(known);
    }

    let source = open(path, textures)?;
    let model = fbx2glb::merge(&source, &numbered(&source)).map_err(plainly)?;
    let summary = model.summary();
    let clips = source.clips().iter().enumerate();
    let outline = source.outline().clone();
    let mut hasher = DefaultHasher::new();
    for bone in &outline.bones {
        (&bone.name, bone.parent, bone.at.map(f64::to_bits)).hash(&mut hasher);
    }
    let info = Info {
        triangles: summary.triangles,
        joints: summary.joints,
        textures: summary.images,
        clips: clips
            .filter(|(_, clip)| clip.moves)
            .map(|(index, clip)| FbxClip {
                index,
                title: clip.title.clone(),
                seconds: clip.seconds as f32,
            })
            .collect(),
        missing: model.missing.clone(),
        outline,
        bones: hasher.finish(),
    };
    let failed = |error: String| format!("The preview couldn't be saved: {error}");
    std::fs::create_dir_all(&folder).map_err(|error| failed(error.to_string()))?;
    model.save(&preview).map_err(plainly).map_err(failed)?;
    let text = serde_json::to_vec(&info).map_err(|error| failed(error.to_string()))?;
    let draft = folder.join(format!("info.{}.part", std::process::id()));
    std::fs::write(&draft, text)
        .and_then(|()| std::fs::rename(&draft, &notes))
        .map_err(|error| failed(error.to_string()))?;
    done(info).ok_or_else(|| failed("it can't be read back".into()))
}

/// Throws away the oldest copies if there are too many.
pub fn trim_cache() {
    let Some(folder) = settings::cache() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut copies: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        // Nothing but what we made ourselves.
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.len() == 16 && name.chars().all(|c| c.is_ascii_hexdigit())
        })
        .filter_map(|entry| {
            let files = std::fs::read_dir(entry.path()).ok()?.flatten();
            let size = files
                .filter_map(|file| Some(file.metadata().ok()?.len()))
                .sum();
            let used = std::fs::metadata(entry.path().join("info.json"))
                .and_then(|meta| meta.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((used, size, entry.path()))
        })
        .collect();
    copies.sort();
    let mut total: u64 = copies.iter().map(|(_, size, _)| size).sum();
    for (used, size, path) in copies {
        // Another window may still show what was used today.
        let recent = used
            .elapsed()
            .is_ok_and(|age| age < Duration::from_secs(86_400));
        if total <= CACHE || recent {
            break;
        }
        if std::fs::remove_dir_all(path).is_ok() {
            total -= size;
        }
    }
}

/// Looks for pictures with these names, in small letters.
pub fn find_textures(folder: &Path, names: &HashSet<String>) -> Textures {
    let name = |path: &Path| file_name(path).to_lowercase();
    library::find(folder, |path| names.contains(&name(path)))
        .into_iter()
        .map(|path| (name(&path), path))
        .collect()
}

/// The FBX files that were read last, since the next conversion often needs them too.
#[derive(Default)]
pub struct Sources {
    kept: Mutex<Vec<(u64, u64, Arc<Source>)>>,
}

impl Sources {
    fn get(&self, fbx: &Fbx) -> Result<Arc<Source>, String> {
        let key = fbx.read.as_ref().map_err(String::clone)?.key;
        let lock = || self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        {
            let mut kept = lock();
            if let Some(at) = kept.iter().position(|(other, ..)| *other == key) {
                let entry = kept.remove(at);
                let source = entry.2.clone();
                kept.push(entry);
                return Ok(source);
            }
        }
        let source = Arc::new(fbx.open()?);
        let mut kept = lock();
        kept.push((key, fbx.bytes, source.clone()));
        while kept.len() > 1 && kept.iter().map(|(_, bytes, _)| bytes).sum::<u64>() > KEPT {
            kept.remove(0);
        }
        Ok(source)
    }
}

/// The animations of one file, converted for a model of another. They are called by their
/// numbers.
pub fn show_on(model: &Fbx, clips: &Fbx, sources: &Sources) -> Result<ModelFile, String> {
    let to = model.read.as_ref().map_err(String::clone)?;
    let from = clips.read.as_ref().map_err(String::clone)?;
    let path = to
        .preview
        .with_file_name(format!("on-{:016x}.glb", from.key));
    let open = || {
        let size = std::fs::metadata(&path).ok()?.len();
        library::read_model(&path, size, None)
    };
    if let Some(file) = open() {
        return Ok(file);
    }
    guard(|| {
        let (model, clips) = (sources.get(model)?, sources.get(clips)?);
        let made = fbx2glb::animations(&model, &numbered(&clips)).map_err(plainly)?;
        made.save(&path).map_err(plainly)?;
        open().ok_or_else(|| "It can't be read back".into())
    })
}

// ---------------------------------------------------------------------------
// Converting
// ---------------------------------------------------------------------------

/// An animation: the FBX file, and its place in there.
pub type Key = (PathBuf, usize);

#[derive(Clone)]
pub struct Take {
    pub from: Arc<Fbx>,
    pub clip: usize,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Before {
    /// There is no such file yet.
    New,
    Replaced,
    /// It gets another name than the one that is there.
    Renamed,
    Skipped,
}

/// One file to make.
#[derive(Clone)]
pub struct Job {
    pub to: PathBuf,
    /// Where the model, or at least its bones, come from.
    pub from: Arc<Fbx>,
    pub takes: Vec<Take>,
    pub bodiless: bool,
    /// How many of the picked animations are for other skeletons.
    pub unfit: usize,
    pub before: Before,
}

/// What the jobs follow from.
pub struct Wish<'a> {
    pub choices: &'a Choices,
    /// Where to save, if it is all to go in one place.
    pub folder: &'a Path,
    /// The top folder of the FBX files, below which the subfolders are kept.
    pub top: &'a dyn Fn(&Path) -> PathBuf,
    /// The ticked files that can be used.
    pub files: &'a [Arc<Fbx>],
    /// The ticked animations.
    pub takes: &'a [Take],
    /// What a file's own animation is to be called.
    pub title: &'a dyn Fn(&Arc<Fbx>, &FbxClip) -> String,
    pub fits: &'a dyn Fn(&Fbx, usize, &Fbx) -> bool,
    pub exists: &'a dyn Fn(&Path) -> bool,
    /// A name for the file, if there is only one.
    pub name: Option<&'a str>,
}

/// What can be part of a file's name everywhere.
pub fn allowed(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    name.trim().trim_end_matches('.').trim_end().to_string()
}

pub fn plan(wish: &Wish) -> Vec<Job> {
    let choices = wish.choices;
    // Not all systems tell capitals from small letters.
    let mut taken: HashSet<String> = HashSet::new();
    let mut jobs = Vec::new();
    let mut add = |dir: PathBuf, stem: &str, job: Job| {
        let stem = match wish.name.map(allowed) {
            Some(name) if !name.is_empty() => name,
            _ => stem.to_string(),
        };
        let path = |number: usize| {
            let number = match number {
                1 => String::new(),
                n => format!(" {n}"),
            };
            dir.join(format!("{stem}{number}{}", choices.ending.text()))
        };
        let there = (wish.exists)(&path(1));
        let both = choices.exists == Exists::Both;
        let to = (1..)
            .map(path)
            .find(|path| {
                !taken.contains(&path.to_string_lossy().to_lowercase())
                    && !(both && (wish.exists)(path))
            })
            .unwrap_or_else(|| path(1));
        taken.insert(to.to_string_lossy().to_lowercase());
        let before = match choices.exists {
            Exists::Both if there => Before::Renamed,
            Exists::Skip if (wish.exists)(&to) => Before::Skipped,
            Exists::Replace if (wish.exists)(&to) => Before::Replaced,
            _ => Before::New,
        };
        jobs.push(Job { to, before, ..job });
    };
    let beside = |fbx: &Fbx| fbx.path.parent().unwrap_or(Path::new("")).to_path_buf();
    let folder = |fbx: &Fbx| {
        let dir = beside(fbx);
        if choices.beside {
            return dir;
        }
        let inside = dir.strip_prefix((wish.top)(&fbx.path)).ok();
        match inside.filter(|_| choices.subfolders) {
            Some(inside) => wish.folder.join(inside),
            None => wish.folder.to_path_buf(),
        }
    };
    let own = |fbx: &Arc<Fbx>| {
        let clips = fbx.clips().iter();
        clips
            .map(|clip| Take {
                from: fbx.clone(),
                clip: clip.index,
                name: (wish.title)(fbx, clip),
            })
            .collect::<Vec<_>>()
    };
    let job = |from: &Arc<Fbx>, takes: Vec<Take>, unfit: usize| Job {
        to: PathBuf::new(),
        from: from.clone(),
        takes,
        bodiless: choices.what == What::Animations,
        unfit,
        before: Before::New,
    };

    match choices.what {
        What::Animations if choices.one_file => {
            // On the bones that suit the most of them.
            let suits = |fbx: &Arc<Fbx>, take: &Take| {
                Arc::ptr_eq(fbx, &take.from) || (wish.fits)(&take.from, take.clip, fbx)
            };
            let count = |fbx: &Arc<Fbx>| wish.takes.iter().filter(|t| suits(fbx, t)).count();
            let mut best: Option<(usize, &Arc<Fbx>)> = None;
            for fbx in wish.takes.iter().map(|take| &take.from) {
                if best.is_some_and(|(_, other)| Arc::ptr_eq(other, fbx)) {
                    continue;
                }
                let count = count(fbx);
                if best.is_none_or(|(most, _)| count > most) {
                    best = Some((count, fbx));
                }
                if count == wish.takes.len() {
                    break;
                }
            }
            if let Some((_, bones)) = best {
                let takes = wish.takes.iter();
                let takes: Vec<_> = takes.filter(|take| suits(bones, take)).cloned().collect();
                let unfit = wish.takes.len() - takes.len();
                let dir = if choices.beside {
                    beside(bones)
                } else {
                    wish.folder.to_path_buf()
                };
                add(dir, "animations", job(bones, takes, unfit));
            }
        }
        What::Animations => {
            for fbx in wish.files {
                let takes = wish.takes.iter();
                let takes: Vec<_> = takes
                    .filter(|take| Arc::ptr_eq(&take.from, fbx))
                    .cloned()
                    .collect();
                if !takes.is_empty() {
                    add(folder(fbx), &fbx.stem(), job(fbx, takes, 0));
                }
            }
        }
        what => {
            for fbx in wish.files {
                let mut unfit = 0;
                let takes = match what {
                    What::Own => own(fbx),
                    What::Picked => {
                        let mut takes = if choices.keep_own && wish.files.len() > 1 {
                            own(fbx)
                        } else {
                            Vec::new()
                        };
                        for take in wish.takes {
                            if Arc::ptr_eq(&take.from, fbx) {
                                if !takes
                                    .iter()
                                    .any(|own| Arc::ptr_eq(&own.from, fbx) && own.clip == take.clip)
                                {
                                    takes.push(take.clone());
                                }
                            } else if (wish.fits)(&take.from, take.clip, fbx) {
                                takes.push(take.clone());
                            } else {
                                unfit += 1;
                            }
                        }
                        takes
                    }
                    _ => Vec::new(),
                };
                add(folder(fbx), &fbx.stem(), job(fbx, takes, unfit));
            }
        }
    }
    jobs
}

pub struct Made {
    pub to: PathBuf,
    /// What couldn't be carried over as it was.
    pub warnings: Vec<String>,
}

fn make(job: &Job, sources: &Sources) -> Result<Made, String> {
    let from = sources.get(&job.from)?;
    let others = job
        .takes
        .iter()
        .map(|take| {
            if Arc::ptr_eq(&take.from, &job.from) {
                Ok(from.clone())
            } else {
                sources.get(&take.from)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let picks: Vec<Pick> = job
        .takes
        .iter()
        .zip(&others)
        .map(|(take, source)| Pick {
            source,
            clip: take.clip,
            name: take.name.clone(),
        })
        .collect();
    let model = if job.bodiless {
        fbx2glb::animations(&from, &picks)
    } else {
        fbx2glb::merge(&from, &picks)
    }
    .map_err(plainly)?;
    if job.bodiless && model.summary().animations == 0 {
        return Err("There is no animation in it that could be saved".into());
    }

    let mut to = job.to.clone();
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("Couldn't make {}: {error}", dir.display()))?;
    }
    // Something else may have been saved there since the plan was made.
    if job.before != Before::Replaced {
        let name = stem(&to);
        let ending = Format::of(&to).map_or(".glb", |format| match format {
            Format::Glb => ".glb",
            Format::Gltf => ".gltf",
        });
        let mut number = 2;
        while to.exists() {
            to.set_file_name(format!("{name} {number}{ending}"));
            number += 1;
        }
    }
    model.save(&to).map_err(plainly)?;
    Ok(Made {
        to,
        warnings: model.warnings,
    })
}

/// Makes all files, a few at a time, and says how each has gone.
pub fn convert(
    jobs: &[Job],
    sources: &Sources,
    stop: &AtomicBool,
    done: &async_channel::Sender<(usize, Result<Made, String>)>,
) {
    let next = AtomicUsize::new(0);
    let work = || {
        while !stop.load(Relaxed) {
            let i = next.fetch_add(1, Relaxed);
            let Some(job) = jobs.get(i) else { return };
            if done
                .send_blocking((i, guard(|| make(job, sources))))
                .is_err()
            {
                return;
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..threads().min(jobs.len()) {
            scope.spawn(work);
        }
    });
}

/// Sorts by folder, then by name.
pub fn in_order(a: &Fbx, b: &Fbx) -> std::cmp::Ordering {
    let folder = |fbx: &Fbx| fbx.path.parent().map(|dir| dir.display().to_string());
    natural(
        &folder(a).unwrap_or_default(),
        &folder(b).unwrap_or_default(),
    )
    .then_with(|| natural(&a.stem(), &b.stem()))
    .then_with(|| a.path.cmp(&b.path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fbx(path: &str, triangles: usize, clips: &[&str]) -> Arc<Fbx> {
        let clips = clips.iter().enumerate();
        let info = Info {
            triangles,
            clips: clips
                .map(|(index, title)| FbxClip {
                    index,
                    title: title.to_string(),
                    seconds: 1.,
                })
                .collect(),
            ..Default::default()
        };
        Arc::new(Fbx {
            path: path.into(),
            bytes: 0,
            modified: None,
            read: Ok(Read {
                info,
                preview: PathBuf::new(),
                key: 0,
                textures: Textures::new(),
            }),
        })
    }

    fn takes(files: &[&Arc<Fbx>]) -> Vec<Take> {
        let clips = files
            .iter()
            .flat_map(|fbx| fbx.clips().iter().map(move |clip| (*fbx, clip)));
        clips
            .map(|(fbx, clip)| Take {
                from: fbx.clone(),
                clip: clip.index,
                name: clip.title.clone(),
            })
            .collect()
    }

    /// Animations of files in `other` don't fit anything else.
    fn planned(
        choices: &Choices,
        files: &[Arc<Fbx>],
        takes: &[Take],
        there: &[&str],
        name: Option<&str>,
    ) -> Vec<(String, Vec<String>, usize, Before)> {
        let jobs = plan(&Wish {
            choices,
            folder: Path::new("/out"),
            top: &|_| "/in".into(),
            files,
            takes,
            title: &|_, clip| clip.title.clone(),
            fits: &|from, _, _| !from.path.starts_with("/in/other"),
            exists: &|path| there.iter().any(|other| path == Path::new(other)),
            name,
        });
        jobs.into_iter()
            .map(|job| {
                let names = job.takes.into_iter().map(|take| take.name).collect();
                (
                    job.to.to_string_lossy().replace('\\', "/"),
                    names,
                    job.unfit,
                    job.before,
                )
            })
            .collect()
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn picked_animations_go_to_every_model() {
        let a = fbx("/in/people/a.fbx", 9, &["wave"]);
        let b = fbx("/in/b.fbx", 9, &[]);
        let run = fbx("/in/moves/run.fbx", 0, &["run"]);
        let swim = fbx("/in/other/swim.fbx", 0, &["swim"]);
        let all = takes(&[&run, &swim, &a]);
        let mut choices = Choices::default();
        let both = [a.clone(), b.clone()];
        assert_eq!(
            planned(&choices, &both, &all, &[], None),
            [
                (
                    "/out/people/a.glb".into(),
                    names(&["wave", "run"]),
                    1,
                    Before::New
                ),
                ("/out/b.glb".into(), names(&["run", "wave"]), 1, Before::New),
            ]
        );
        // Alone, it gets what is ticked and nothing else.
        let one = planned(&choices, &both[..1], &all[..1], &[], Some("hero: 1"));
        assert_eq!(one[0].0, "/out/people/hero_ 1.glb");
        assert_eq!(one[0].1, names(&["run"]));

        choices.what = What::Own;
        choices.beside = true;
        choices.ending = Ending::Gltf;
        let own = planned(&choices, &both, &all, &[], None);
        assert_eq!(
            (&*own[0].0, &own[0].1),
            ("/in/people/a.gltf", &names(&["wave"]))
        );
        assert_eq!((&*own[1].0, &own[1].1), ("/in/b.gltf", &names(&[])));
    }

    #[test]
    fn files_that_are_there_already() {
        let files = [
            fbx("/in/x/a.fbx", 9, &[]),
            fbx("/in/y/A.fbx", 9, &[]),
            fbx("/in/b.fbx", 9, &[]),
        ];
        let there = ["/out/a.glb", "/out/a 2.glb"];
        let mut choices = Choices {
            subfolders: false,
            ..Default::default()
        };
        let mut check = |exists, expected: [(&str, Before); 3]| {
            choices.exists = exists;
            let jobs = planned(&choices, &files, &[], &there, None);
            let jobs: Vec<_> = jobs.iter().map(|job| (&*job.0, job.3)).collect();
            assert_eq!(jobs, expected);
        };
        check(
            Exists::Both,
            [
                ("/out/a 3.glb", Before::Renamed),
                ("/out/A.glb", Before::New),
                ("/out/b.glb", Before::New),
            ],
        );
        check(
            Exists::Replace,
            [
                ("/out/a.glb", Before::Replaced),
                ("/out/A 2.glb", Before::New),
                ("/out/b.glb", Before::New),
            ],
        );
        check(
            Exists::Skip,
            [
                ("/out/a.glb", Before::Skipped),
                ("/out/A 2.glb", Before::New),
                ("/out/b.glb", Before::New),
            ],
        );
    }

    #[test]
    fn animations_alone() {
        let run = fbx("/in/run.fbx", 0, &["run", "stop"]);
        let swim = fbx("/in/other/swim.fbx", 0, &["swim"]);
        let files = [run.clone(), swim.clone()];
        let all = takes(&[&swim, &run]);
        let mut choices = Choices {
            what: What::Animations,
            ..Default::default()
        };
        let each = planned(&choices, &files, &all, &[], None);
        assert_eq!(
            (&*each[0].0, &each[0].1),
            ("/out/run.glb", &names(&["run", "stop"]))
        );
        assert_eq!(
            (&*each[1].0, &each[1].1),
            ("/out/other/swim.glb", &names(&["swim"]))
        );
        choices.one_file = true;
        // The bones of the swimmer suit all, though its own animation suits no one else.
        let one = planned(&choices, &files, &all, &[], None);
        assert_eq!(one.len(), 1);
        assert_eq!(
            (&*one[0].0, &one[0].1, one[0].2),
            ("/out/animations.glb", &names(&["swim", "run", "stop"]), 0)
        );
    }

    /// A real file, there and back: read, shown, and converted into a folder of its own.
    #[test]
    fn a_file_on_disk() {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fbx2glb/tests/files");
        let to = std::env::temp_dir().join(format!("qglb-convert-{}", std::process::id()));
        let path = from.join("animated_bone_scale.fbx");
        let source = Arc::new(open(&path, &Textures::new()).unwrap());
        let clip = numbered(&source)[0].clip;
        let file = Arc::new(Fbx {
            path,
            bytes: 1,
            modified: None,
            read: Ok(Read {
                info: Info::default(),
                preview: PathBuf::new(),
                key: 1,
                textures: Textures::new(),
            }),
        });
        let job = Job {
            to: to.join("new/bend.glb"),
            from: file.clone(),
            takes: vec![Take {
                from: file,
                clip,
                name: "Bend".into(),
            }],
            bodiless: false,
            unfit: 0,
            before: Before::New,
        };
        let sources = Sources::default();
        // Nothing is made any more once it is to stop.
        let (send, results) = async_channel::unbounded();
        let jobs = [job.clone(), job.clone()];
        convert(&jobs, &sources, &AtomicBool::new(true), &send);
        assert!(results.is_empty() && !to.exists());
        let made: Vec<_> = (0..2).map(|_| make(&job, &sources).unwrap().to).collect();
        let found = library::search(&to, &HashMap::new());
        std::fs::remove_dir_all(&to).unwrap();
        // The second doesn't replace the first, though neither was there at first.
        assert_eq!(made, [to.join("new/bend.glb"), to.join("new/bend 2.glb")]);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|file| file.is_model()));
        assert!(
            found
                .iter()
                .all(|file| file.clips[0].name.as_deref() == Some("Bend"))
        );
    }

    #[test]
    fn textures_from_another_folder() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fbx2glb/tests/files/textures_beside.fbx");
        let missing = |textures: &Textures| {
            let source = open(&path, textures).unwrap();
            fbx2glb::merge(&source, &[]).unwrap().missing
        };
        let before = missing(&Textures::new());
        let folder = std::env::temp_dir().join(format!("qglb-textures-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("deep")).unwrap();
        // The smallest there is: one red pixel.
        let bmp = [
            &b"BM"[..],
            &58u32.to_le_bytes(),
            &[0; 4],
            &54u32.to_le_bytes(),
            &40u32.to_le_bytes(),
            &1i32.to_le_bytes(),
            &1i32.to_le_bytes(),
            &1u16.to_le_bytes(),
            &24u16.to_le_bytes(),
            &[0; 24],
            &[0, 0, 255, 0],
        ]
        .concat();
        std::fs::write(folder.join("deep").join(before[0].to_uppercase()), bmp).unwrap();
        std::fs::write(folder.join("other.png"), "").unwrap();
        let names = before.iter().map(|name| name.to_lowercase()).collect();
        let found = find_textures(&folder, &names);
        let after = missing(&found);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(after, before[1..]);
    }
}
