//! The FBX files in the folder, with ticks.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, ScrollStrategy,
    StatefulInteractiveElement as _, Styled as _,
    assets::IconName,
    component::{h_flex, scroll::ScrollableElement as _, v_flex, v_virtual_list},
    div,
    prelude::FluentBuilder as _,
    px, size,
};

use super::many;
use crate::{
    convert::{Fbx, What},
    library::file_name,
    ui::{
        Workspace,
        models::{field, picture_of},
        parts::*,
    },
};

enum Row {
    Heading(String),
    File(Arc<Fbx>),
    Text(String),
}

impl Workspace {
    fn file_rows(&self, cx: &Context<Self>) -> Vec<Row> {
        let mut rows = Vec::new();
        for group in self
            .converter
            .list
            .chunk_by(|a, b| a.path.parent() == b.path.parent())
        {
            if let Some(dir) = group[0].path.parent() {
                let inside = dir.strip_prefix(&self.folder).ok();
                let name = inside.filter(|dir| !dir.as_os_str().is_empty());
                let name = name.map_or_else(|| file_name(dir), |dir| dir.display().to_string());
                rows.push(Row::Heading(name));
            }
            rows.extend(group.iter().cloned().map(Row::File));
        }
        if rows.is_empty() {
            let searched = !self.converter.find_file.read(cx).value().is_empty();
            rows.push(Row::Text(
                if searched {
                    "No files match. Try a shorter name."
                } else if self.converter.progress().is_some() {
                    "Looking for FBX files"
                } else if self.settings.roots.is_empty() {
                    "Open a folder with FBX files, or drop some here."
                } else if self.settings.deep {
                    "No FBX files in this folder."
                } else {
                    "No FBX files directly in this folder. Turn on Include subfolders to look \
                     deeper."
                }
                .into(),
            ));
        }
        rows
    }

    pub(super) fn show_file(&self, index: usize) {
        let list = &self.converter.list;
        let headings = list
            .chunk_by(|a, b| a.path.parent() == b.path.parent())
            .scan(0, |start, group| {
                let at = *start;
                *start += group.len();
                Some(at)
            })
            .filter(|start| *start <= index)
            .count();
        let scroll = &self.converter.files_scroll;
        scroll.scroll_to_item(index + headings, ScrollStrategy::Nearest);
    }

    pub(in crate::ui) fn files_pane(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let what = self.settings.convert.what;
        let c = &self.converter;
        let usable: Vec<PathBuf> = c
            .list
            .iter()
            .filter(|fbx| fbx.is_usable(what))
            .map(|fbx| fbx.path.clone())
            .collect();
        let ticked = usable
            .iter()
            .filter(|path| c.ticked.contains(*path))
            .count();
        let elsewhere = c.chosen(what).len() - ticked;
        let one = if what == What::Animations {
            "file"
        } else {
            "model"
        };
        let text = if ticked > 0 {
            format!("{ticked} of {} ticked", many(usable.len(), one))
        } else {
            format!("Tick {one}s to convert")
        };
        let every = ticked > 0 && ticked == usable.len();
        let state = if every {
            Ticked::Yes
        } else if ticked > 0 {
            Ticked::Partly
        } else {
            Ticked::No
        };
        let reading = c
            .progress()
            .map(|(done, count)| format!("Reading {} of {}", thousands(done), thousands(count)));

        let rows = self.file_rows(cx);
        let width = self.panes.models;
        let sizes = rows
            .iter()
            .map(|row| {
                let height = match row {
                    Row::Heading(_) => 32.,
                    Row::File(_) => 50.,
                    Row::Text(_) => 80.,
                };
                size(px(width), px(height))
            })
            .collect();
        v_flex()
            .size_full()
            .bg(p.bg)
            .child(
                h_flex()
                    .flex_none()
                    .px(px(10.))
                    .pt(px(10.))
                    .pb(px(6.))
                    .child(field(&self.converter.find_file, cx).h(px(34.))),
            )
            .child(
                h_flex()
                    .flex_none()
                    .h(px(30.))
                    .px(px(16.))
                    .gap(px(10.))
                    .when(!usable.is_empty(), |bar| {
                        bar.child(tick("tick-all", state, cx).on_click(cx.listener(
                            move |this, _, _, cx| {
                                for path in &usable {
                                    if every {
                                        this.converter.ticked.remove(path);
                                    } else {
                                        this.converter.ticked.insert(path.clone());
                                    }
                                }
                                this.choose(cx);
                            },
                        )))
                        .child(quiet(text, cx).truncate())
                    })
                    .child(div().flex_1())
                    .children(reading.map(|text| quiet(text, cx).flex_none())),
            )
            .when(elsewhere > 0, |pane| {
                pane.child(
                    h_flex()
                        .flex_none()
                        .px(px(16.))
                        .pb(px(4.))
                        .gap(px(4.))
                        .child(quiet(format!("{elsewhere} more in other folders."), cx))
                        .child(
                            press("untick-others", cx)
                                .px(px(5.))
                                .text_size(px(12.5))
                                .text_color(p.muted)
                                .underline()
                                .child("Untick")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let list = this.converter.list.clone();
                                    this.converter
                                        .ticked
                                        .retain(|path| list.iter().any(|fbx| fbx.path == *path));
                                    this.choose(cx);
                                })),
                        ),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_virtual_list(
                            cx.entity(),
                            "fbx-list",
                            Rc::new(sizes),
                            move |this, range, _, cx| {
                                range
                                    .map(|i| this.file_row(i, &rows[i], cx))
                                    .collect::<Vec<_>>()
                            },
                        )
                        .px(px(8.))
                        .pb(px(12.))
                        .track_scroll(&self.converter.files_scroll),
                    )
                    .vertical_scrollbar(&self.converter.files_scroll),
            )
    }

    fn file_row(&mut self, i: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let fbx = match row {
            Row::Heading(text) => {
                return quiet(text.clone(), cx)
                    .px(px(8.))
                    .pt(px(9.))
                    .truncate()
                    .into_any_element();
            }
            Row::Text(text) => {
                return quiet(text.clone(), cx)
                    .px(px(8.))
                    .pt(px(6.))
                    .into_any_element();
            }
            Row::File(fbx) => fbx.clone(),
        };
        let picture = self.fbx_picture(&fbx, cx).and_then(|job| self.picture(job));
        let c = &self.converter;
        let on = c.focus.as_ref() == Some(&fbx.path);
        let ticked = c.ticked.contains(&fbx.path);
        let usable = fbx.is_usable(self.settings.convert.what);
        let facts = match &fbx.read {
            Err(error) => error.clone(),
            Ok(read) => {
                let mut facts = Vec::new();
                if fbx.is_model() {
                    facts.push(format!("{} tris", thousands(read.info.triangles)));
                }
                if !fbx.clips().is_empty() {
                    facts.push(many(fbx.clips().len(), "animation"));
                }
                if facts.is_empty() {
                    facts.push("Nothing to see in it".into());
                }
                facts.join(", ")
            }
        };
        let bad = fbx.read.is_err();
        let mark = if bad {
            None
        } else if c.converted.contains(&fbx.path) {
            Some((IconName::Check, p.accent, "Converted".to_string()))
        } else if !fbx.missing().is_empty() {
            let text = format!("{} not found", many(fbx.missing().len(), "texture"));
            Some((IconName::TriangleAlert, p.odd, text))
        } else {
            None
        };
        let empty =
            (!bad && !fbx.is_model() && picture.is_none()).then_some(if fbx.clips().is_empty() {
                IconName::File
            } else {
                IconName::Film
            });
        let (path, to_tick) = (fbx.path.clone(), fbx.path.clone());
        let tip = match &fbx.read {
            Err(error) => format!("{}\n{error}", fbx.path.display()),
            Ok(_) => fbx.path.display().to_string(),
        };
        h_flex()
            .id(("fbx", i))
            .h(px(48.))
            .w_full()
            .px(px(8.))
            .gap(px(10.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(on, |row| row.bg(p.selected))
            .when(!on, |row| row.hover(move |row| row.bg(p.hover)))
            .child(if usable {
                tick(("tick", i), ticked.into(), cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let ticked = &mut this.converter.ticked;
                        if !ticked.remove(&to_tick) {
                            ticked.insert(to_tick.clone());
                        }
                        this.choose(cx);
                    }))
                    .into_any_element()
            } else {
                div().flex_none().w(px(17.)).into_any_element()
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(40.))
                    .rounded(px(7.))
                    .bg(p.well)
                    .when(bad, |slot| {
                        slot.child(icon(IconName::TriangleAlert, 17., p.odd))
                    })
                    .children(empty.map(|name| icon(name, 17., p.muted)))
                    .children(picture_of(picture)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(fbx.stem()))
                    .child(
                        quiet(facts, cx)
                            .text_size(px(12.))
                            .truncate()
                            .when(bad, |text| text.text_color(p.odd)),
                    ),
            )
            .children(mark.map(|(name, color, tip)| {
                div()
                    .id(("mark", i))
                    .flex_none()
                    .child(icon(name, 15., color))
                    .tip(tip)
            }))
            .tip(tip)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.look_at(path.clone(), cx);
            }))
            .into_any_element()
    }
}
