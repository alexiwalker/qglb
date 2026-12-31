//! Folder controls, the path, and the theme.

use std::path::{Path, PathBuf};

use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _,
    assets::IconName,
    component::{TitleBar, h_flex, v_flex},
    div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _,
    px, rgb,
};

use super::{Menu, Purpose, TOP_BAR, Workspace, parts::*};
use crate::{
    library::file_name,
    theme::{Backdrop, THEMES},
};

impl Workspace {
    pub(super) fn top_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let theme_menu = (self.menu == Some(Menu::Theme)).then(|| {
            let content = self.theme_menu(cx);
            menu(Menu::Theme, true, content, cx).into_any_element()
        });
        TitleBar::new().h(px(TOP_BAR)).pl(px(6.)).child(
            h_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .gap(px(6.))
                .text_size(px(13.))
                .text_color(p.text)
                .child(
                    tool(
                        "folders",
                        IconName::PanelLeft,
                        "Show or hide folders",
                        false,
                        cx,
                    )
                    .in_title_bar()
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.large {
                            this.large = false;
                            this.settings.show_folders = true;
                        } else {
                            this.settings.show_folders = !this.settings.show_folders;
                        }
                        this.changed(cx);
                    })),
                )
                .child(self.mode_choice(cx))
                .child(
                    bordered("open", cx)
                        .child(icon(IconName::Folder, 16., p.text))
                        .child("Open folder")
                        .tip("Open folder (Ctrl+O)")
                        .in_title_bar()
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.ask_for_folder(Purpose::Open, window, cx);
                        })),
                )
                .child(self.path_field(cx))
                .child(
                    switch("deep", "Include subfolders", self.settings.deep, cx)
                        .flex_none()
                        .tip("List what is in every folder inside this one")
                        .in_title_bar()
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.settings.deep = !this.settings.deep;
                            this.list_models(cx);
                            this.refresh_converter(cx);
                            this.changed(cx);
                        })),
                )
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .child(
                            tool(
                                "theme",
                                IconName::Contrast,
                                "Theme",
                                self.menu == Some(Menu::Theme),
                                cx,
                            )
                            .in_title_bar()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_menu(Menu::Theme, cx);
                            })),
                        )
                        .children(theme_menu),
                ),
        )
    }

    /// Whether to look at models or to convert FBX files.
    fn mode_choice(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let modes = [
            (false, "Viewer", "Look at GLB and glTF models"),
            (true, "Converter", "Make GLB or glTF files from FBX"),
        ];
        let modes = modes.map(|(converter, label, tip)| {
            let on = self.converting() == converter;
            press(label, cx)
                .h(px(26.))
                .px(px(10.))
                .rounded(px(6.))
                .text_color(if on { p.text } else { p.muted })
                .when(on, |mode| mode.bg(p.selected))
                .child(label)
                .tip(tip)
                .in_title_bar()
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_converter(converter, window, cx);
                }))
        });
        h_flex()
            .flex_none()
            .h(px(32.))
            .p(px(2.))
            .gap(px(1.))
            .rounded(px(8.))
            .bg(p.well)
            .border_1()
            .border_color(p.line)
            .children(modes)
    }

    fn path_field(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let folder = self.folder.clone();
        let root = self.root_of(&folder).cloned().unwrap_or(folder.clone());
        let mut steps: Vec<PathBuf> = folder
            .ancestors()
            .take_while(|dir| dir.starts_with(&root))
            .map(Path::to_path_buf)
            .collect();
        steps.reverse();
        let last = steps.len() - 1;
        let can_go_up = last > 0;
        let inside = self.shelf().folders(&folder);
        let pinned = self.settings.pinned.contains(&folder);

        let segments = steps.into_iter().enumerate().flat_map(|(i, dir)| {
            let name = SharedString::from(file_name(&dir));
            let tip = dir.display().to_string();
            let step = press(("step", i), cx)
                .flex_shrink(1.)
                .min_w_0()
                .px(px(7.))
                .py(px(3.))
                .when(i == last, |step| step.flex_none())
                .child(div().truncate().child(name))
                .tip(tip)
                .in_title_bar()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.go(dir.clone(), cx);
                }))
                .into_any_element();
            let arrow = (i > 0).then(|| {
                div()
                    .flex_none()
                    .child(icon(IconName::ChevronRight, 12., p.muted))
                    .into_any_element()
            });
            arrow.into_iter().chain([step])
        });
        let segments: Vec<_> = segments.collect();
        let list = (self.menu == Some(Menu::Subfolders)).then(|| {
            let rows: Vec<_> = inside
                .iter()
                .enumerate()
                .map(|(i, dir)| {
                    let to = dir.clone();
                    press(("inside", i), cx)
                        .h(px(30.))
                        .px(px(8.))
                        .child(icon(IconName::Folder, 15., p.muted))
                        .child(div().truncate().child(file_name(dir)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.go(to.clone(), cx);
                        }))
                })
                .collect();
            let content = v_flex().w(px(220.)).children(rows);
            menu(Menu::Subfolders, false, content, cx).into_any_element()
        });
        let pin = folder.clone();
        h_flex()
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .px(px(4.))
            .rounded(px(8.))
            .bg(p.well)
            .border_1()
            .border_color(p.line)
            .child(
                small_tool(
                    "up",
                    IconName::ChevronLeft,
                    "Up one folder (Backspace)",
                    if can_go_up { p.text } else { p.pill },
                    cx,
                )
                .size(px(26.))
                .in_title_bar()
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.go_up(cx);
                })),
            )
            .child(h_flex().min_w_0().children(segments))
            .when(!inside.is_empty(), |path| {
                path.child(
                    div()
                        .relative()
                        .flex_none()
                        .child(
                            small_tool(
                                "down",
                                IconName::ChevronDown,
                                "Folders in here",
                                p.muted,
                                cx,
                            )
                            .size(px(26.))
                            .in_title_bar()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_menu(Menu::Subfolders, cx);
                            })),
                        )
                        .children(list),
                )
            })
            .child(div().flex_1())
            .when(self.searching > 0 && !self.converting(), |path| {
                path.child(quiet("Reading", cx).flex_none().px(px(8.)))
            })
            .child(
                small_tool(
                    "rescan",
                    IconName::RefreshCw,
                    "Look for new and changed files (F5)",
                    p.muted,
                    cx,
                )
                .size(px(26.))
                .in_title_bar()
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.rescan(cx);
                })),
            )
            .child(
                small_tool(
                    "pin",
                    IconName::Pin,
                    if pinned {
                        "Unpin this folder"
                    } else {
                        "Pin this folder"
                    },
                    if pinned { p.accent } else { p.text },
                    cx,
                )
                .size(px(26.))
                .when(pinned, |pin| pin.bg(p.selected))
                .in_title_bar()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_pin(pin.clone(), cx);
                })),
            )
    }

    fn theme_menu(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let (light, backdrop) = (self.settings.light, self.settings.backdrop);
        let swatches: Vec<_> = THEMES
            .iter()
            .enumerate()
            .map(|(i, theme)| {
                let [bg, surface, text, muted, line, accent] = theme.colors(light).map(rgb);
                let on = theme.name == self.settings.theme;
                v_flex()
                    .id(("swatch", i))
                    .w(px(86.))
                    .gap(px(4.))
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .p(px(2.))
                            .rounded(px(10.))
                            .border_2()
                            .border_color(if on { p.accent } else { p.surface })
                            .child(
                                h_flex()
                                    .w(px(78.))
                                    .h(px(50.))
                                    .rounded(px(7.))
                                    .overflow_hidden()
                                    .border_1()
                                    .border_color(line)
                                    .bg(bg)
                                    .child(div().w(px(22.)).h_full().bg(surface))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .p(px(8.))
                                            .gap(px(5.))
                                            .child(
                                                div().h(px(4.)).w(px(32.)).rounded_full().bg(text),
                                            )
                                            .child(
                                                div().h(px(4.)).w(px(22.)).rounded_full().bg(muted),
                                            )
                                            .child(
                                                div()
                                                    .h(px(8.))
                                                    .w(px(18.))
                                                    .rounded_full()
                                                    .bg(accent),
                                            ),
                                    ),
                            ),
                    )
                    .child(div().text_size(px(12.)).child(theme.name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.theme = theme.name.into();
                        this.recolor(cx);
                    }))
            })
            .collect();
        v_flex()
            .gap(px(8.))
            .child(
                h_flex()
                    .w(px(86. * 5. + 8. * 4.))
                    .flex_wrap()
                    .gap(px(8.))
                    .children(swatches),
            )
            .child(choices(
                "mode",
                &[(false, "Dark"), (true, "Light")],
                light,
                cx,
                |this, light, _, cx| {
                    this.settings.light = light;
                    this.recolor(cx);
                },
            ))
            .child(quiet("Behind the model", cx).mt(px(4.)))
            .child(choices(
                "backdrop",
                &[
                    (Backdrop::Theme, "From theme"),
                    (Backdrop::Light, "Light"),
                    (Backdrop::Grey, "Grey"),
                    (Backdrop::Dark, "Dark"),
                ],
                backdrop,
                cx,
                |this, backdrop, _, cx| {
                    this.settings.backdrop = backdrop;
                    this.recolor(cx);
                },
            ))
    }
}

/// The backdrop as a background for small pictures.
pub(super) fn stage_fill(cx: &gpui_kit::App) -> gpui_kit::Background {
    let [inner, outer] = palette(cx).stage;
    linear_gradient(
        180.,
        linear_color_stop(inner, 0.3),
        linear_color_stop(outer, 1.),
    )
}
