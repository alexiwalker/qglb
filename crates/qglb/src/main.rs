//! qglb — a minimal glTF / GLB viewer: gpui for the interface, Bevy for the model.
//!
//! Usage: `qglb [path/to/model.glb | path/to/folder]`

// No console next to the window. What would go there goes to a file; see windows.rs.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod animation;
mod bridge;
mod camera;
mod convert;
mod copy;
mod engine;
mod guests;
mod library;
mod look;
mod model;
mod rig;
mod settings;
mod studio;
mod theme;
mod ui;
mod viewport;
#[cfg(windows)]
mod windows;

use std::{borrow::Cow, path::PathBuf};

use gpui_kit::{
    AppContext as _, AssetSource, Bounds, SharedString, WindowBounds, WindowDecorations,
    WindowOptions,
    assets::{Assets, icon_assets},
    component::TitleBar,
    px, size,
};

const APP_ID: &str = "qglb";

icon_assets!(
    AppIcons,
    [
        Bone,
        Box,
        Camera,
        Check,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        Contrast,
        Eye,
        EyeOff,
        File,
        Film,
        Folder,
        LayoutGrid,
        Lightbulb,
        Link,
        Maximize,
        Minus,
        PanelBottom,
        PanelLeft,
        PanelRight,
        Pause,
        Pencil,
        Pin,
        Play,
        Plus,
        RefreshCw,
        Repeat,
        Rows3,
        Search,
        Square,
        TriangleAlert,
        Unlink,
        X
    ]
);

/// Our extra icons on top of the ones the UI library brings.
struct AllIcons;

impl AssetSource for AllIcons {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match AppIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut all = AppIcons.list(path)?;
        all.extend(Assets.list(path)?);
        Ok(all)
    }
}

/// Prints warnings and errors of gpui and Bevy. `RUST_LOG=info` shows more.
fn log() {
    use bevy::log::tracing_subscriber::{EnvFilter, fmt};
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("warn,wgpu=error,naga=error"));
    fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

fn main() {
    #[cfg(windows)]
    windows::log_to_file();
    log();
    let arg = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_kit::application()
        .with_assets(AllIcons)
        .run(move |cx| {
            gpui_kit::init(cx);
            ui::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1440.), px(900.)),
                    cx,
                ))),
                window_min_size: Some(size(px(720.), px(420.))),
                app_id: Some(APP_ID.into()),
                titlebar: Some(TitleBar::title_bar_options()),
                // We draw the title bar, so the desktop needn't add a second one.
                window_decorations: Some(WindowDecorations::Client),
                // In power-saver mode gpui would play animations at 30 frames a second.
                low_power_frame_interval: None,
                ..Default::default()
            };
            let window = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| ui::Workspace::new(arg, window, cx))
            });
            cx.spawn(async move |cx| {
                if let Err(error) = window.await {
                    let message = format!("Couldn't open the window: {error:#}");
                    eprintln!("{message}");
                    #[cfg(windows)]
                    windows::show_error(&message);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
}
