//! What the UI thread and the Bevy thread say to each other.
//!
//! The UI sends [`Command`]s. Bevy answers with a [`Snapshot`] of the open model, with
//! a [`Frame`] (a texture on the device gpui draws with, so the viewport samples it
//! without copying it through the CPU) and with [`Picture`]s for the lists.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use bevy::{
    animation::AnimationTargetId,
    prelude::{Entity, Vec2, Vec3},
};
use gpui_wgpu::wgpu;
use serde::{Deserialize, Serialize};

use crate::rig::Adaptation;

/// Which bone of the model takes the place of which bone of a clip.
pub type Remap = Arc<HashMap<AnimationTargetId, AnimationTargetId>>;

/// How a clip gets to drive a model.
#[derive(Clone, Debug)]
pub enum Fit {
    /// It is for a rig with the same names.
    Same,
    /// Only the top node has another name.
    Renamed(Remap),
    /// It is for another rig, and has to be carried over.
    Adapted(Adaptation),
}

/// An animation: the file it is in and its place there.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClipId {
    pub file: PathBuf,
    pub index: usize,
}

/// A small picture of a model, posed by a clip if there is one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PictureId {
    pub model: PathBuf,
    pub clip: Option<ClipId>,
}

#[derive(Clone, Debug)]
pub struct PictureJob {
    pub id: PictureId,
    pub fit: Fit,
}

pub struct Picture {
    pub id: PictureId,
    /// Drawn for the card under the pointer, rather than to keep.
    pub turning: bool,
    /// BGRA rows, [`PICTURE_SIZE`] square. `None` if the model can't be drawn.
    pub pixels: Option<Vec<u8>>,
}

pub const PICTURE_SIZE: u32 = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shade {
    #[default]
    Lit,
    Clay,
    Normals,
}

/// How the open model is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Drawing {
    pub shade: Shade,
    pub grid: bool,
    pub bones: bool,
    pub wire: bool,
    /// The meshes, as opposed to the skeleton inside them.
    #[serde(skip, default = "yes")]
    pub body: bool,
    /// Outlines of colliders and particle emitters, which are otherwise left out.
    pub helpers: bool,
    pub spin: bool,
}

fn yes() -> bool {
    true
}

impl Default for Drawing {
    fn default() -> Self {
        Self {
            shade: Shade::Lit,
            grid: true,
            bones: false,
            wire: false,
            body: true,
            helpers: false,
            spin: false,
        }
    }
}

pub enum Command {
    Open(PathBuf),
    /// The viewport's size in device pixels.
    /// sRGB colours in the middle of the backdrop and at its edge.
    Backdrop([[f32; 3]; 2]),
    Resize(u32, u32),
    Drawing(Drawing),
    /// sRGB colours for the floor grid, for outlines, and for bones that differ.
    Inks {
        grid: [f32; 3],
        accent: [f32; 3],
        odd: [f32; 3],
    },
    Orbit(Vec2),
    Pan(Vec2),
    Zoom(f32),
    Frame,
    SelectScene(usize),
    SetVisible(Entity, bool),
    SetAllVisible(bool),
    Play {
        clip: ClipId,
        /// `None` if only the models next to it can play it.
        fit: Option<Fit>,
        paused: bool,
    },
    /// The models next to the open one.
    Compare(Vec<PathBuf>),
    /// What those are to play, in time with the open one.
    Follow(Vec<(PathBuf, Option<(ClipId, Fit)>)>),
    /// Bones to draw in another colour, and one to point out, for each model.
    Mark(Vec<Marks>),
    /// Where the pointer is, as parts of the viewport's size, to find the joint there.
    Point(Option<Vec2>),
    TogglePlaying,
    /// Stop and go back to the rest pose.
    Stop,
    Seek(f32),
    Speed(f32),
    Looping(bool),
    /// The pictures still wanted, most wanted first. Replaces the previous list.
    Pictures(Vec<PictureJob>),
    /// The model under the pointer and how far it is turned.
    Turn(Option<(PictureJob, f32)>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    pub odd: HashSet<AnimationTargetId>,
    pub shown: Option<AnimationTargetId>,
}

/// As many models as fit next to each other, the open one included.
pub const MOST_MODELS: usize = 4;

/// A part of the viewport, in parts of its size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub at: (f32, f32),
    pub size: (f32, f32),
}

impl Cell {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.at.0
            && x < self.at.0 + self.size.0
            && y >= self.at.1
            && y < self.at.1 + self.size.1
    }
}

/// Divides a viewport of this shape so that models standing up are as large as can be.
pub fn cells(count: usize, width: f32, height: f32) -> Vec<Cell> {
    let count = count.max(1);
    let room = |columns: usize| {
        let rows = count.div_ceil(columns) as f32;
        (width / columns as f32 / 0.6).min(height / rows)
    };
    let columns = (1..=count)
        // No empty parts.
        .filter(|columns| count.is_multiple_of(*columns))
        .max_by(|a, b| room(*a).total_cmp(&room(*b)))
        .unwrap_or(1);
    let rows = count.div_ceil(columns);
    let size = (1.0 / columns as f32, 1.0 / rows as f32);
    (0..count)
        .map(|i| Cell {
            at: ((i % columns) as f32 * size.0, (i / columns) as f32 * size.1),
            size,
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Group,
    Mesh,
    Light,
    Camera,
}

/// A node of the model, listed depth first.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub entity: Entity,
    pub depth: usize,
    pub name: String,
    pub kind: NodeKind,
    /// Its own switch, whatever its parents say.
    pub visible: bool,
    /// Whether it is really shown: it and all its parents are visible.
    pub shown: bool,
    pub has_children: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Playback {
    pub clip: ClipId,
    pub duration: f32,
    pub time: f32,
    /// Not paused, and not at the end of an animation that doesn't loop.
    pub running: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub file: Option<PathBuf>,
    pub loading: bool,
    pub error: Option<String>,
    /// Width, height and depth, once known.
    pub size: Option<Vec3>,
    pub scenes: Vec<String>,
    pub scene: usize,
    pub nodes: Vec<Node>,
    pub anim_error: Option<String>,
    pub playback: Option<Playback>,
    /// The models next to the open one.
    pub guests: Vec<GuestState>,
    /// Where the bone to point out is in the picture, for each model.
    pub spots: Vec<Option<Vec2>>,
    /// The model and the joint under the pointer.
    pub pointed: Option<(usize, AnimationTargetId)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GuestState {
    pub path: PathBuf,
    pub loading: bool,
    pub error: Option<String>,
}

/// How a picture gets from Bevy to gpui.
#[derive(Clone)]
pub enum Content {
    /// A texture on the device they share.
    Shared(wgpu::TextureView),
    /// Rows of BGRA pixels, backdrop included, for a gpui that has its own device.
    Copied(Arc<Vec<u8>>),
}

#[derive(Clone)]
pub struct Frame {
    pub content: Content,
    pub size: (u32, u32),
    pub serial: u64,
}

#[derive(Default)]
pub struct Shared {
    frame: Mutex<Option<Frame>>,
    snapshot: Mutex<Arc<Snapshot>>,
    pictures: Mutex<Vec<Picture>>,
    /// Serial of the newest frame the UI has drawn.
    painted: Mutex<u64>,
    painted_changed: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn frame(&self) -> Option<Frame> {
        lock(&self.frame).clone()
    }

    /// Returns the frame before it.
    pub fn set_frame(&self, frame: Frame) -> Option<Frame> {
        lock(&self.frame).replace(frame)
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        lock(&self.snapshot).clone()
    }

    pub fn set_snapshot(&self, snapshot: Snapshot) {
        *lock(&self.snapshot) = Arc::new(snapshot);
    }

    pub fn add_pictures(&self, pictures: Vec<Picture>) {
        lock(&self.pictures).extend(pictures);
    }

    pub fn take_pictures(&self) -> Vec<Picture> {
        std::mem::take(&mut lock(&self.pictures))
    }

    pub fn mark_painted(&self, serial: u64) {
        *lock(&self.painted) = serial;
        self.painted_changed.notify_all();
    }

    /// Waits until the UI has drawn frame `serial`, which keeps Bevy in step with
    /// the display. Gives up after `limit`, since a hidden window never draws.
    pub fn wait_painted(&self, serial: u64, limit: Duration) {
        let _ = self
            .painted_changed
            .wait_timeout_while(lock(&self.painted), limit, |painted| *painted < serial);
    }
}
