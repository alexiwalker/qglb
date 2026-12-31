//! What is remembered between runs, in `~/.config/qglb/settings.json`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{bridge::Drawing, convert::Choices, theme::Backdrop};

/// A folder that animations are taken from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub dir: PathBuf,
    /// With its subfolders.
    pub deep: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub light: bool,
    pub backdrop: Backdrop,

    /// The opened folders, each the top of a tree.
    pub roots: Vec<PathBuf>,
    pub folder: Option<PathBuf>,
    pub model: Option<PathBuf>,
    pub pinned: Vec<PathBuf>,
    pub recent: Vec<PathBuf>,
    pub sources: Vec<Source>,

    pub deep: bool,
    pub by_size: bool,
    pub card: f32,
    pub poses: bool,
    pub only_fitting: bool,

    pub show_folders: bool,
    pub show_clips: bool,
    pub clips_beside: bool,
    /// Whether the tree of bones is open, to the right of the model.
    pub show_rig: bool,
    /// Bones by their whole names, with whatever most of them start with.
    pub full_names: bool,
    /// Sizes of the panes that have been dragged, in pixels.
    pub folders_width: Option<f32>,
    pub models_width: Option<f32>,
    pub files_width: Option<f32>,
    pub clips_height: Option<f32>,
    pub clips_width: Option<f32>,
    pub rig_width: Option<f32>,

    pub convert: Choices,

    pub drawing: Drawing,
    pub speed: f32,
    pub looping: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "Graphite".into(),
            light: false,
            backdrop: Backdrop::Theme,
            roots: Vec::new(),
            folder: None,
            model: None,
            pinned: Vec::new(),
            recent: Vec::new(),
            sources: Vec::new(),
            deep: true,
            by_size: false,
            card: 128.,
            poses: false,
            only_fitting: true,
            show_folders: true,
            show_clips: true,
            clips_beside: false,
            show_rig: false,
            full_names: false,
            folders_width: None,
            models_width: None,
            files_width: None,
            clips_height: None,
            clips_width: None,
            rig_width: None,
            convert: Choices::default(),
            drawing: Drawing::default(),
            speed: 1.,
            looping: true,
        }
    }
}

fn file() -> Option<PathBuf> {
    Some(folder()?.join("settings.json"))
}

/// Where we keep our own files.
pub fn folder() -> Option<PathBuf> {
    let config = if cfg!(windows) {
        place("APPDATA", "AppData/Roaming")
    } else {
        place("XDG_CONFIG_HOME", ".config")
    };
    Some(config?.join("qglb"))
}

/// Where we keep what can be made again.
pub fn cache() -> Option<PathBuf> {
    if cfg!(windows) {
        Some(place("LOCALAPPDATA", "AppData/Local")?.join("qglb/cache"))
    } else {
        Some(place("XDG_CACHE_HOME", ".cache")?.join("qglb"))
    }
}

fn place(variable: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(fallback)))
}

impl Settings {
    pub fn load() -> Self {
        let Some(text) = file().and_then(|file| std::fs::read_to_string(file).ok()) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_else(|error| {
            eprintln!("Ignoring the saved settings: {error}");
            Self::default()
        })
    }

    pub fn save(&self) {
        let write = || -> anyhow::Result<()> {
            let Some(file) = file() else { return Ok(()) };
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // Never leave half a file behind.
            let draft = file.with_extension("json.new");
            std::fs::write(&draft, serde_json::to_string_pretty(self)?)?;
            std::fs::rename(draft, file)?;
            Ok(())
        };
        if let Err(error) = write() {
            eprintln!("Couldn't save the settings: {error}");
        }
    }
}
