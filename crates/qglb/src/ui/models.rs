//! The models in the folder, as pictures.

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    AnyElement, Bounds, Context, Div, ImageSource, InteractiveElement as _, IntoElement,
    MouseMoveEvent, ObjectFit, ParentElement as _, RenderImage, ScrollStrategy, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    assets::IconName,
    canvas,
    component::{
        Sizable as _, h_flex, input::Input, scroll::ScrollableElement as _, slider::Slider, v_flex,
        v_virtual_list,
    },
    div, img,
    prelude::FluentBuilder as _,
    px, size,
};

use super::{Workspace, parts::*, topbar::stage_fill};
use crate::{
    bridge::{Fit, PictureId, PictureJob},
    library::{ModelFile, file_name, natural},
};

const PAD: f32 = 12.;
const GAP: f32 = 9.;
/// Height of a card below its picture.
const CAPTION: f32 = 48.;

enum Row {
    /// Offers a folder that has animations.
    Note(PathBuf, String),
    Heading(PathBuf),
    Folders(Vec<PathBuf>),
    /// A range of the models listed.
    Cards(std::ops::Range<usize>),
    Text(&'static str),
}

pub(super) fn picture_of(image: Option<Arc<RenderImage>>) -> Option<impl IntoElement> {
    image.map(|image| {
        img(ImageSource::Render(image))
            .size_full()
            .object_fit(ObjectFit::Contain)
    })
}

impl Workspace {
    /// Works out which models to list.
    pub(super) fn list_models(&mut self, cx: &mut Context<Self>) {
        let words = self.find_model.read(cx).value().to_lowercase();
        let mut models: Vec<_> = self
            .library
            .under(&self.folder, self.settings.deep)
            .filter(|file| file.is_model() && file.stem().to_lowercase().contains(words.trim()))
            .cloned()
            .collect();
        if self.settings.by_size {
            models.sort_by_key(|file| std::cmp::Reverse(file.bytes));
        } else {
            let folder = |file: &ModelFile| {
                file.path
                    .parent()
                    .unwrap_or(Path::new(""))
                    .to_string_lossy()
                    .into_owned()
            };
            models.sort_by_cached_key(|file| NaturalKey(folder(file), file.stem()));
        }
        self.models = Rc::new(models);
        cx.notify();
    }

    /// How many cards are side by side, and how wide they are.
    fn columns(&self) -> (usize, f32) {
        let width = self.panes.models - PAD * 2.;
        let count = ((width + GAP) / (self.settings.card + GAP)).floor().max(1.);
        (count as usize, (width - GAP * (count - 1.)) / count)
    }

    fn model_rows(&self, cx: &Context<Self>) -> Vec<Row> {
        let mut rows = Vec::new();
        rows.extend(self.offer());
        let (columns, _) = self.columns();
        let models = &self.models;
        let cards = |from: usize, to: usize, rows: &mut Vec<Row>| {
            for start in (from..to).step_by(columns) {
                rows.push(Row::Cards(start..(start + columns).min(to)));
            }
        };
        if !self.settings.deep {
            let folders = self.library.folders(&self.folder);
            rows.extend(folders.chunks(columns).map(|c| Row::Folders(c.to_vec())));
        }
        if !self.settings.deep || self.settings.by_size {
            cards(0, models.len(), &mut rows);
        } else {
            let mut start = 0;
            for group in models.chunk_by(|a, b| a.path.parent() == b.path.parent()) {
                if let Some(dir) = group[0].path.parent() {
                    rows.push(Row::Heading(dir.to_path_buf()));
                }
                cards(start, start + group.len(), &mut rows);
                start += group.len();
            }
        }
        if models.is_empty() {
            let searched = !self.find_model.read(cx).value().is_empty();
            rows.push(Row::Text(if searched {
                "No models match. Try a shorter name."
            } else if self.searching > 0 {
                "Looking for models"
            } else if self.settings.deep {
                "No models in this folder."
            } else {
                "No models directly in this folder. Turn on Include subfolders to look deeper."
            }));
        }
        rows
    }

    /// Points out animations in this folder that aren't in use yet.
    fn offer(&self) -> Option<Row> {
        let here: Vec<_> = self
            .library
            .under(&self.folder, self.settings.deep)
            .collect();
        let with_clips: Vec<_> = here.iter().filter(|f| !f.clips.is_empty()).collect();
        let only: Vec<_> = with_clips.iter().filter(|f| !f.is_model()).collect();
        if with_clips.is_empty() || (only.is_empty() && here.iter().any(|f| f.is_model())) {
            return None;
        }
        // Rather the folder the animations are in than one far above it.
        let mut dir = self.folder.clone();
        if let Some(first) = only.first().and_then(|f| f.path.parent())
            && only.iter().all(|f| f.path.parent() == Some(first))
        {
            dir = first.to_path_buf();
        }
        let sources = &self.settings.sources;
        if sources.iter().any(|s| dir.starts_with(&s.dir)) {
            return None;
        }
        let clips: usize = with_clips.iter().map(|f| f.clips.len()).sum();
        let files = with_clips.len();
        let text = format!(
            "{clips} {} in {files} {} here.",
            if clips == 1 {
                "animation"
            } else {
                "animations"
            },
            if files == 1 { "file" } else { "files" },
        );
        Some(Row::Note(dir, text))
    }

    pub(super) fn show_model(&mut self, index: usize) {
        // The rows are laid out again on the next frame; find the one it will be in.
        let (columns, _) = self.columns();
        let mut row = usize::from(self.offer().is_some());
        if self.settings.deep && !self.settings.by_size {
            let mut start = 0;
            for group in self
                .models
                .chunk_by(|a, b| a.path.parent() == b.path.parent())
            {
                row += 1;
                if index < start + group.len() {
                    row += (index - start) / columns;
                    break;
                }
                row += group.len().div_ceil(columns);
                start += group.len();
            }
        } else {
            if !self.settings.deep {
                row += self.library.folders(&self.folder).len().div_ceil(columns);
            }
            row += index / columns;
        }
        self.models_scroll
            .scroll_to_item(row, ScrollStrategy::Nearest);
    }

    pub(super) fn models_pane(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let rows = self.model_rows(cx);
        let (_, card) = self.columns();
        let sizes = rows
            .iter()
            .map(|row| {
                let height = match row {
                    Row::Note(..) => 94.,
                    Row::Heading(_) => 34.,
                    Row::Folders(_) => 40. + GAP,
                    Row::Cards(_) => card + CAPTION + GAP,
                    Row::Text(_) => 60.,
                };
                size(px(self.panes.models), px(height))
            })
            .collect();
        v_flex()
            .size_full()
            .bg(p.bg)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .px(px(PAD))
                    .py(px(10.))
                    .child(field(&self.find_model, cx).h(px(34.)).min_w(px(130.)))
                    .child(choices(
                        "sort",
                        &[(false, "Name"), (true, "Size")],
                        self.settings.by_size,
                        cx,
                        |this, by_size, _, cx| {
                            this.settings.by_size = by_size;
                            this.list_models(cx);
                            this.changed(cx);
                        },
                    ))
                    .child(
                        div()
                            .id("card-size")
                            .w(px(74.))
                            .child(Slider::new(&self.card_size))
                            .tip("Picture size"),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_virtual_list(
                            cx.entity(),
                            "model-list",
                            Rc::new(sizes),
                            move |this, range, _, cx| {
                                range
                                    .map(|i| this.model_row(i, &rows[i], card, cx))
                                    .collect::<Vec<_>>()
                            },
                        )
                        .px(px(PAD))
                        .pb(px(12.))
                        .track_scroll(&self.models_scroll),
                    )
                    .vertical_scrollbar(&self.models_scroll),
            )
    }

    fn model_row(&mut self, i: usize, row: &Row, card: f32, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        match row {
            Row::Text(text) => quiet(*text, cx)
                .text_size(px(13.))
                .pt(px(4.))
                .into_any_element(),
            Row::Note(dir, text) => {
                let source = dir.clone();
                v_flex()
                    .h(px(82.))
                    .px(px(14.))
                    .py(px(11.))
                    .gap(px(8.))
                    .items_start()
                    .rounded(px(10.))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.line)
                    .child(div().truncate().child(text.clone()))
                    .child(
                        bordered("use-here", cx)
                            .max_w_full()
                            .child(icon(IconName::Film, 15., p.muted))
                            .child(
                                div()
                                    .truncate()
                                    .child(format!("Use {} for animations", file_name(dir))),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.use_source(source.clone(), true, cx)
                            })),
                    )
                    .into_any_element()
            }
            Row::Heading(dir) => {
                let here = *dir == self.folder;
                let name = if here {
                    file_name(dir)
                } else {
                    dir.strip_prefix(&self.folder)
                        .unwrap_or(dir)
                        .display()
                        .to_string()
                };
                let to = dir.clone();
                h_flex()
                    .id(("heading", i))
                    .h_full()
                    .text_size(px(14.))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .child(div().truncate().child(name))
                    .when(!here, |heading| {
                        heading
                            .cursor_pointer()
                            .hover(|heading| heading.underline())
                            .tip(format!("Go to {}", dir.display()))
                            .on_click(cx.listener(move |this, _, _, cx| this.go(to.clone(), cx)))
                    })
                    .into_any_element()
            }
            Row::Folders(folders) => h_flex()
                .gap(px(GAP))
                .children(folders.iter().enumerate().map(|(n, dir)| {
                    let to = dir.clone();
                    bordered(("tile", i * 64 + n), cx)
                        .w(px(card))
                        .h(px(40.))
                        .rounded(px(10.))
                        .child(icon(IconName::Folder, 16., p.muted))
                        .child(div().truncate().child(file_name(dir)))
                        .on_click(cx.listener(move |this, _, _, cx| this.go(to.clone(), cx)))
                }))
                .into_any_element(),
            Row::Cards(range) => {
                let files: Vec<_> = range
                    .clone()
                    .filter_map(|n| self.models.get(n).cloned())
                    .collect();
                let cards: Vec<_> = files
                    .into_iter()
                    .map(|file| self.card(&file, card, cx))
                    .collect();
                h_flex().gap(px(GAP)).children(cards).into_any_element()
            }
        }
    }

    fn card(&mut self, file: &ModelFile, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = palette(cx);
        let on = Some(&file.path) == self.model.as_ref();
        let job = PictureJob {
            id: PictureId {
                model: file.path.clone(),
                clip: None,
            },
            fit: Fit::Same,
        };
        let image = self.picture(job.clone());
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let measured = bounds.clone();
        let open = file.path.clone();
        let beside = self.guests.contains(&file.path);
        let name = gpui_kit::SharedString::from(format!("card {}", file.path.display()));
        let other = file.path.clone();
        let compare = (self.model.is_some() && !on && file.joints > 0).then(|| {
            div()
                .absolute()
                .right(px(5.))
                .top(px(5.))
                .rounded(px(6.))
                .bg(p.surface)
                .when(!beside, |button| {
                    button
                        .invisible()
                        .group_hover(name.clone(), |button| button.visible())
                })
                .child(
                    small_tool(
                        "compare",
                        if beside { IconName::X } else { IconName::Plus },
                        if beside {
                            "Stop comparing"
                        } else {
                            "Compare with the open model"
                        },
                        p.text,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_guest(other.clone(), cx);
                    })),
                )
        });
        v_flex()
            .group(name)
            .id(gpui_kit::SharedString::from(
                file.path.display().to_string(),
            ))
            .w(px(width))
            .h(px(width + CAPTION))
            .flex_none()
            .overflow_hidden()
            .rounded(px(10.))
            .bg(p.surface)
            .border(px(if on { 2. } else { 1. }))
            .border_color(if on || beside { p.accent } else { p.line })
            .cursor_pointer()
            .when(!on && !beside, |card| {
                card.hover(move |card| card.border_color(p.muted))
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .rounded_t(px(8.))
                    .bg(stage_fill(cx))
                    .children(picture_of(image))
                    .child(
                        canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| ())
                            .absolute()
                            .size_full(),
                    )
                    .children(compare),
            )
            .child(
                v_flex()
                    .flex_none()
                    .h(px(CAPTION - 2.))
                    .px(px(9.))
                    .pt(px(5.))
                    .child(div().truncate().child(file.stem()))
                    .child(
                        quiet(format!("{} tris", thousands(file.triangles)), cx)
                            .text_size(px(13.))
                            .truncate(),
                    ),
            )
            .tip(file.path.display().to_string())
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    if this.drag.is_some() {
                        return;
                    }
                    let bounds = bounds.get();
                    let part = (event.position.x - bounds.origin.x) / bounds.size.width.max(px(1.));
                    let yaw = 0.5 + (part - 0.5) * std::f32::consts::TAU;
                    this.turn(Some((job.clone(), yaw)), window, cx);
                }),
            )
            .on_hover(cx.listener(|this, inside: &bool, window, cx| {
                if !inside {
                    this.turn(None, window, cx);
                }
            }))
            .on_click(
                cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.toggle_large(cx);
                    } else if this.model.as_ref() != Some(&open) {
                        this.open_model(open.clone(), window, cx);
                    }
                }),
            )
    }
}

/// A search field.
pub(super) fn field(
    state: &gpui_kit::Entity<gpui_kit::component::input::InputState>,
    cx: &gpui_kit::App,
) -> Div {
    let p = palette(cx);
    h_flex()
        .flex_1()
        .px(px(8.))
        .rounded(px(8.))
        .bg(p.well)
        .border_1()
        .border_color(p.line)
        .child(icon(IconName::Search, 16., p.muted))
        .child(
            div().flex_1().min_w_0().child(
                Input::new(state)
                    .appearance(false)
                    .cleanable(true)
                    .small()
                    .text_size(px(13.)),
            ),
        )
}

/// Sorts by folder, then by name.
#[derive(PartialEq, Eq)]
struct NaturalKey(String, String);

impl Ord for NaturalKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        natural(&self.0, &other.0)
            .then_with(|| self.0.cmp(&other.0))
            .then_with(|| natural(&self.1, &other.1))
    }
}

impl PartialOrd for NaturalKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
