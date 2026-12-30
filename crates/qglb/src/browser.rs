//! Folder navigation panel state.

use std::path::{Path, PathBuf};

use bevy::{prelude::*, window::FileDragAndDrop};

use crate::model::Viewer;

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

#[derive(Resource)]
pub struct Browser {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub error: Option<String>,
    /// Bumped on every refresh so other systems can react to folder changes.
    pub generation: u64,
}

impl Browser {
    pub fn new(dir: PathBuf) -> Self {
        let mut browser = Self {
            dir,
            entries: Vec::new(),
            error: None,
            generation: 0,
        };
        browser.refresh();
        browser
    }

    pub fn navigate(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.refresh();
    }

    pub fn refresh(&mut self) {
        self.entries.clear();
        self.error = None;
        self.generation += 1;
        let read = match std::fs::read_dir(&self.dir) {
            Ok(read) => read,
            Err(err) => {
                self.error = Some(err.to_string());
                return;
            }
        };
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let is_dir = path.is_dir();
            if is_dir || is_model_file(&path) {
                self.entries.push(Entry { name, path, is_dir });
            }
        }
        self.entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
    }
}

pub fn is_model_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf"))
}

/// Works out the initial folder and (optionally) file from the command-line argument.
pub fn resolve_start(arg: Option<PathBuf>) -> (PathBuf, Option<PathBuf>) {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let Some(arg) = arg else {
        return (cwd, None);
    };
    let arg = std::fs::canonicalize(&arg).unwrap_or_else(|_| cwd.join(arg));
    if arg.is_dir() {
        (arg, None)
    } else {
        let dir = arg.parent().map(Path::to_path_buf).unwrap_or(cwd);
        (dir, Some(arg))
    }
}

/// Dropping a model onto the window opens it (and its folder).
pub fn handle_file_drop(
    mut drops: MessageReader<FileDragAndDrop>,
    mut browser: ResMut<Browser>,
    mut viewer: ResMut<Viewer>,
) {
    for drop in drops.read() {
        if let FileDragAndDrop::DroppedFile { path_buf, .. } = drop {
            if path_buf.is_dir() {
                browser.navigate(path_buf.clone());
            } else if is_model_file(path_buf) {
                if let Some(parent) = path_buf.parent() {
                    browser.navigate(parent.to_path_buf());
                }
                viewer.pending_load = Some(path_buf.clone());
            }
        }
    }
}
