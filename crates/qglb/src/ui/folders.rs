//! Pinned folders, recent ones, and the tree.

use std::{path::PathBuf, rc::Rc};

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _,
    assets::IconName,
    component::{h_flex, scroll::ScrollableElement as _, v_virtual_list},
    div,
    prelude::FluentBuilder as _,
    px, size,
};

use super::{Workspace, parts::*};
use crate::library::file_name;

const RECENT_SHOWN: usize = 5;

enum Row {
    Title(&'static str),
    Hint(&'static str),
    Folder {
        dir: PathBuf,
        /// Depth in the tree, or `None` in the lists above it.
        depth: Option<usize>,
        /// Whether it can be opened, and is.
        open: Option<bool>,
        models: usize,
        clip_files: usize,
    },
}

impl Workspace {
    fn folder_row(&self, dir: PathBuf, depth: Option<usize>) -> Row {
        let (mut models, mut clip_files) = (0, 0);
        let converting = self.converting();
        for file in self.shelf().under(&dir, true) {
            // All FBX files count, whatever is in them.
            if file.is_model() || converting {
                models += 1;
            } else if !file.clips.is_empty() {
                clip_files += 1;
            }
        }
        let open = depth
            .filter(|_| !self.shelf().folders(&dir).is_empty())
            .map(|_| self.open_folders.contains(&dir));
        Row::Folder {
            dir,
            depth,
            open,
            models,
            clip_files,
        }
    }

    fn add_tree(&self, dir: PathBuf, depth: usize, rows: &mut Vec<Row>) {
        rows.push(self.folder_row(dir.clone(), Some(depth)));
        if self.open_folders.contains(&dir) {
            for inner in self.shelf().folders(&dir) {
                self.add_tree(inner, depth + 1, rows);
            }
        }
    }

    pub(super) fn folders_pane(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = &self.settings;
        let mut rows = vec![Row::Title("Pinned")];
        if s.pinned.is_empty() {
            rows.push(Row::Hint("Pin a folder to keep it here"));
        }
        rows.extend(
            s.pinned
                .iter()
                .map(|dir| self.folder_row(dir.clone(), None)),
        );
        let recent: Vec<_> = s
            .recent
            .iter()
            .filter(|dir| **dir != self.folder && !s.pinned.contains(dir))
            .take(RECENT_SHOWN)
            .collect();
        if !recent.is_empty() {
            rows.push(Row::Title("Recent"));
            rows.extend(
                recent
                    .into_iter()
                    .map(|dir| self.folder_row(dir.clone(), None)),
            );
        }
        rows.push(Row::Title("Folders"));
        for root in &s.roots {
            self.add_tree(root.clone(), 0, &mut rows);
        }
        let sizes = rows
            .iter()
            .map(|row| {
                let height = match row {
                    Row::Title(_) => 35.,
                    _ => 27.,
                };
                size(px(self.panes.folders), px(height))
            })
            .collect();
        div()
            .relative()
            .size_full()
            .bg(palette(cx).surface)
            .child(
                v_virtual_list(
                    cx.entity(),
                    "folder-list",
                    Rc::new(sizes),
                    move |this, range, _, cx| {
                        range
                            .map(|i| this.folder_line(i, &rows[i], cx))
                            .collect::<Vec<_>>()
                    },
                )
                .px(px(6.))
                .pb(px(16.))
                .track_scroll(&self.folders_scroll),
            )
            .vertical_scrollbar(&self.folders_scroll)
    }

    fn folder_line(&self, i: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let (dir, depth, open, models, clip_files) = match row {
            Row::Title(text) => {
                return quiet(*text, cx)
                    .size_full()
                    .px(px(8.))
                    .pt(px(12.))
                    .into_any_element();
            }
            Row::Hint(text) => return quiet(*text, cx).px(px(8.)).pt(px(3.)).into_any_element(),
            Row::Folder {
                dir,
                depth,
                open,
                models,
                clip_files,
            } => (dir, *depth, *open, *models, *clip_files),
        };
        let in_tree = depth.is_some();
        let current = in_tree && *dir == self.folder;
        let converting = self.converting();
        let used = !converting && self.settings.sources.iter().any(|s| s.dir == *dir);
        let pinned = self.settings.pinned.contains(dir);
        let is_root = depth == Some(0);
        let parent = dir.parent().map(file_name).filter(|_| !in_tree);
        let film = models == 0 && clip_files > 0;
        let [to, toggled, source, pin, root] = std::array::from_fn(|_| dir.clone());
        let group = "folder";

        // Shown instead of the count while the pointer is here.
        let actions = h_flex()
            .absolute()
            .right(px(3.))
            .top_0()
            .h_full()
            .pl(px(4.))
            .bg(if current { p.selected } else { p.surface })
            .invisible()
            .group_hover(group, |actions| actions.visible())
            .when(!converting, |actions| {
                actions.child(
                    small_tool(
                        ("use", i),
                        IconName::Film,
                        if used {
                            "Stop using these animations"
                        } else {
                            "Use the animations in this folder"
                        },
                        if used { p.accent } else { p.muted },
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.use_source(source.clone(), !used, cx);
                    })),
                )
            })
            .child(
                small_tool(
                    ("pin", i),
                    IconName::Pin,
                    if pinned { "Unpin" } else { "Pin" },
                    if pinned { p.accent } else { p.muted },
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_pin(pin.clone(), cx);
                })),
            )
            .when(is_root, |actions| {
                actions.child(
                    small_tool(
                        ("close", i),
                        IconName::X,
                        "Take this folder off the list",
                        p.muted,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_root(&root, cx);
                    })),
                )
            });

        h_flex()
            .id(("folder", i))
            .group(group)
            .relative()
            .h(px(27.))
            .w_full()
            .pl(px(depth.unwrap_or(0) as f32 * 13.))
            .pr(px(6.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(current, |row| row.bg(p.selected))
            .when(!current, |row| row.hover(move |row| row.bg(p.hover)))
            .when(in_tree, |row| {
                row.child(match open {
                    Some(open) => small_tool(
                        ("toggle", i),
                        if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        },
                        if open { "Close" } else { "Open" },
                        p.muted,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !this.open_folders.remove(&toggled) {
                            this.open_folders.insert(toggled.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
                    None => div().flex_none().w(px(22.)).into_any_element(),
                })
            })
            .child(div().flex_none().px(px(4.)).child(icon(
                if film {
                    IconName::Film
                } else {
                    IconName::Folder
                },
                15.,
                p.muted,
            )))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(7.))
                    .pl(px(2.))
                    .child(div().truncate().child(file_name(dir)))
                    .children(parent.map(|parent| {
                        quiet(format!("in {parent}"), cx)
                            .text_size(px(12.))
                            .flex_1()
                            .truncate()
                    })),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(5.))
                    .pr(px(2.))
                    .group_hover(group, |count| count.invisible())
                    .child(quiet(
                        if film { clip_files } else { models }.to_string(),
                        cx,
                    ))
                    .when(used, |row| row.child(icon(IconName::Film, 14., p.accent)))
                    .when(pinned && !in_tree, |row| {
                        row.child(icon(IconName::Pin, 14., p.accent))
                    }),
            )
            .child(actions)
            .tip(dir.display().to_string())
            .on_click(cx.listener(move |this, _, _, cx| this.visit(to.clone(), cx)))
            .into_any_element()
    }
}
