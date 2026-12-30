//! qglb-gpui — a minimal glTF / GLB viewer: gpui for the interface, Bevy for the model.
//!
//! Usage: `qglb-gpui [path/to/model.glb | path/to/folder]`

mod animation;
mod bridge;
mod camera;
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

use std::{borrow::Cow, path::PathBuf};

use gpui_kit::{
    AppContext as _, AssetSource, Bounds, SharedString, TaskExt as _, WindowBounds,
    WindowDecorations, WindowOptions,
    assets::{Assets, icon_assets},
    component::TitleBar,
    px, size,
};

const APP_ID: &str = "qglb-gpui";

icon_assets!(
    AppIcons,
    [
        Bone,
        Box,
        Camera,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        Contrast,
        Eye,
        EyeOff,
        Film,
        Folder,
        LayoutGrid,
        Lightbulb,
        Link,
        Maximize,
        PanelBottom,
        PanelLeft,
        PanelRight,
        Pause,
        Pin,
        Play,
        Plus,
        RefreshCw,
        Repeat,
        Rows3,
        Search,
        Square,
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

fn main() {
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
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| ui::Workspace::new(arg, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
