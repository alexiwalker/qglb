//! The animations for the open model: its own, and those from the chosen folders.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    assets::IconName,
    canvas,
    component::{h_flex, scroll::ScrollableElement as _, v_flex, v_virtual_list},
    div,
    prelude::FluentBuilder as _,
    px, size,
};

use super::{
    Menu, Purpose, Tab, Workspace, clip_note, is_own,
    models::{field, picture_of},
    parts::*,
    short_path,
};
use crate::{
    bridge::{ClipId, Fit, PictureId, PictureJob},
    library::{Clip, ModelFile, natural, stem},
};

const PAD: f32 = 8.;
const POSE: f32 = 96.;
const POSE_GAP: f32 = 8.;

#[derive(Clone)]
pub struct ClipLine {
    pub id: ClipId,
    pub label: String,
    pub duration: f32,
    /// `None` if it is for a different skeleton.
    pub fit: Option<Fit>,
    /// The model on show that it was found to fit: the open one, if it fits that.
    on: Option<PathBuf>,
    /// How many of the main bones match, if it is worth playing regardless.
    offer: Option<(usize, usize)>,
    /// Why it isn't.
    reason: Option<String>,
    /// A model that it does fit.
    show_on: Option<PathBuf>,
}

/// The clips to choose from, in groups with a heading each.
#[derive(Default)]
pub struct ClipLists {
    groups: Vec<(String, Vec<ClipLine>)>,
    /// How many were left out for not fitting.
    hidden: usize,
}

impl ClipLists {
    pub fn all(&self) -> impl Iterator<Item = &ClipLine> {
        self.groups.iter().flat_map(|(_, clips)| clips)
    }

    pub fn label(&self, id: &ClipId) -> Option<String> {
        self.all().find(|c| c.id == *id).map(|c| c.label.clone())
    }
}

enum Row {
    Heading(String),
    Clip(ClipLine),
    Poses(Vec<ClipLine>),
    Hidden(usize),
    Text(&'static str),
}

impl Workspace {
    /// Works out which clips to list.
    pub(super) fn list_clips(&mut self, cx: &mut Context<Self>) {
        let words = self.find_clip.read(cx).value().to_lowercase();
        let words = words.trim();
        let model = self.model.as_ref().and_then(|path| self.library.get(path));
        let mut lists = ClipLists::default();
        let matches = |file: &ModelFile, clip: &Clip| {
            clip.label.to_lowercase().contains(words) || file.stem().to_lowercase().contains(words)
        };
        let line = |file: &ModelFile, clip: &Clip, fit| ClipLine {
            id: ClipId {
                file: file.path.clone(),
                index: clip.index,
            },
            label: clip.label.clone(),
            duration: clip.duration,
            fit,
            on: self.model.clone(),
            offer: None,
            reason: None,
            show_on: None,
        };

        // Those of the models on show come first.
        let mut seen = HashSet::new();
        let others = self.guests.iter().filter_map(|path| self.library.get(path));
        for file in model.into_iter().chain(others) {
            seen.insert(file.path.clone());
            let mut own = Vec::new();
            for clip in file.clips.iter().filter(|clip| matches(file, clip)) {
                let mut line = line(file, clip, None);
                self.find_fit(&mut line, file, clip);
                own.push(line);
            }
            if !own.is_empty() {
                lists.groups.push((format!("In {}", file.stem()), own));
            }
        }

        let mut folders: BTreeMap<PathBuf, Vec<Arc<ModelFile>>> = BTreeMap::new();
        for source in &self.settings.sources {
            for file in self.library.under(&source.dir, source.deep) {
                if !file.clips.is_empty()
                    && seen.insert(file.path.clone())
                    && let Some(dir) = file.path.parent()
                {
                    folders
                        .entry(dir.to_path_buf())
                        .or_default()
                        .push(file.clone());
                }
            }
        }
        for (dir, mut files) in folders {
            files.sort_by(|a, b| natural(&a.stem(), &b.stem()));
            let mut clips = Vec::new();
            for file in &files {
                for clip in &file.clips {
                    let mut line = line(file, clip, None);
                    self.find_fit(&mut line, file, clip);
                    if model.is_some() && line.fit.is_none() && self.settings.only_fitting {
                        lists.hidden += 1;
                        continue;
                    }
                    if !matches(file, clip) {
                        continue;
                    }
                    if line.fit.is_none() {
                        line.show_on = self.model_for(clip);
                    }
                    clips.push(line);
                }
            }
            if !clips.is_empty() {
                lists
                    .groups
                    .push((format!("From {}", short_path(&dir)), clips));
            }
        }
        self.clips = Rc::new(lists);
        self.lay_table();
        cx.notify();
    }

    /// Finds out which of the models on show can play a clip, and how.
    fn find_fit(&self, line: &mut ClipLine, file: &Arc<ModelFile>, clip: &Clip) {
        for path in self.model.iter().chain(&self.guests) {
            let Some(model) = self.library.get(path) else {
                continue;
            };
            match self.fit_clip(file, clip, model) {
                Ok(fit) => {
                    line.fit = Some(fit);
                    line.on = Some(path.clone());
                    return;
                }
                Err(why) if line.reason.is_none() => {
                    let pairing = self.pairing(file, model);
                    line.offer = pairing.problem.is_none().then_some(pairing.count);
                    line.reason = Some(why);
                }
                Err(_) => {}
            }
        }
    }

    /// A model that the clip fits: rather one that is listed than one from elsewhere.
    fn model_for(&self, clip: &Clip) -> Option<PathBuf> {
        let everywhere = self
            .settings
            .roots
            .iter()
            .flat_map(|root| self.library.under(root, true));
        self.models
            .iter()
            .chain(everywhere)
            .find(|file| file.is_model() && file.fit(clip).is_some())
            .map(|file| file.path.clone())
    }

    fn clips_pane_width(&self) -> f32 {
        if self.is_beside() {
            self.panes.clips_width
        } else {
            self.panes.right
        }
    }

    fn pose_columns(&self) -> (usize, f32) {
        let width = self.clips_pane_width() - PAD * 2. - 8.;
        let count = ((width + POSE_GAP) / (POSE + POSE_GAP)).floor().max(1.);
        (count as usize, (width - POSE_GAP * (count - 1.)) / count)
    }

    fn clip_rows(&self, cx: &Context<Self>) -> Vec<Row> {
        let mut rows = Vec::new();
        let (columns, _) = self.pose_columns();
        for (heading, clips) in &self.clips.groups {
            rows.push(Row::Heading(heading.clone()));
            if self.settings.poses {
                rows.extend(clips.chunks(columns).map(|c| Row::Poses(c.to_vec())));
            } else {
                rows.extend(clips.iter().cloned().map(Row::Clip));
            }
        }
        if self.clips.hidden > 0 {
            rows.push(Row::Hidden(self.clips.hidden));
        } else if rows.is_empty() {
            let searched = !self.find_clip.read(cx).value().is_empty();
            rows.push(Row::Text(if searched {
                "No animations match. Try a shorter name."
            } else if self.searching > 0 {
                "Looking for animations"
            } else if self.settings.sources.is_empty() {
                "Choose an animation folder to play its clips on any model that shares the skeleton."
            } else {
                "No animations in the chosen folder."
            }));
        }
        rows
    }

    pub(super) fn show_clip(&mut self, id: &ClipId) {
        let (columns, _) = self.pose_columns();
        let mut row = 0;
        for (_, clips) in &self.clips.groups {
            row += 1;
            let per_row = if self.settings.poses { columns } else { 1 };
            if let Some(i) = clips.iter().position(|clip| clip.id == *id) {
                self.clips_scroll
                    .scroll_to_item(row + i / per_row, ScrollStrategy::Nearest);
                return;
            }
            row += clips.len().div_ceil(per_row);
        }
    }

    pub(super) fn clips_pane(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = palette(cx);
        let s = &self.settings;
        let count = self.clips.all().count();
        let on_clips = self.tab == Tab::Clips;
        let tab = |id: &'static str, label: &'static str, tab: Tab, cx: &mut Context<Self>| {
            let on = self.tab == tab;
            press(id, cx)
                .h(px(30.))
                .px(px(6.))
                .text_size(px(14.))
                .font_weight(FontWeight::BOLD)
                .text_color(if on { p.text } else { p.muted })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
        };
        let clips_tab =
            tab("tab-clips", "Animations", Tab::Clips, cx).when(on_clips && count > 0, |tab| {
                tab.child(
                    div()
                        .font_weight(FontWeight::NORMAL)
                        .text_size(px(13.))
                        .text_color(p.muted)
                        .child(count.to_string()),
                )
            });
        let scene_tab = tab("tab-scene", "Scene", Tab::Scene, cx).tip("The parts of the model");
        let (poses, beside, only) = (s.poses, s.clips_beside, s.only_fitting);
        let header = h_flex()
            .flex_none()
            .flex_wrap()
            .gap(px(4.))
            .pl(px(8.))
            .pr(px(8.))
            .pt(px(8.))
            .pb(px(6.))
            .child(clips_tab)
            .child(scene_tab)
            .map(|header| {
                if !on_clips {
                    return header.child(div().flex_1());
                }
                header
                    .child(field(&self.find_clip, cx).h(px(30.)).min_w(px(110.)))
                    .child(
                        switch("only", "Only fitting", only, cx)
                            .tip("Hide animations made for a different skeleton")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.only_fitting = !this.settings.only_fitting;
                                this.list_clips(cx);
                                this.changed(cx);
                            })),
                    )
                    .child(
                        tool(
                            "look",
                            if poses {
                                IconName::Rows3
                            } else {
                                IconName::LayoutGrid
                            },
                            if poses {
                                "Show as rows"
                            } else {
                                "Show as poses"
                            },
                            false,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings.poses = !this.settings.poses;
                            this.changed(cx);
                        })),
                    )
            })
            // Beside the model is where the rig is.
            .when(!self.settings.show_rig, |header| {
                header.child(
                    tool(
                        "dock",
                        if beside {
                            IconName::PanelBottom
                        } else {
                            IconName::PanelRight
                        },
                        if beside {
                            "Put this pane below the model"
                        } else {
                            "Put this pane beside the model"
                        },
                        false,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.clips_beside = !this.settings.clips_beside;
                        this.changed(cx);
                    })),
                )
            });
        let pane = v_flex().size_full().bg(p.bg).child(header);
        if !on_clips {
            return pane.child(self.scene(cx));
        }

        let rows = self.clip_rows(cx);
        let (_, pose) = self.pose_columns();
        let narrow = self.clips_pane_width() < 400.;
        let width = self.clips_pane_width();
        let sizes = rows
            .iter()
            .map(|row| {
                let height = match row {
                    Row::Heading(_) => 28.,
                    Row::Clip(clip) if clip.fit.is_none() && narrow => 58.,
                    Row::Clip(_) => 46.,
                    Row::Poses(_) => 92. + 46. + POSE_GAP,
                    Row::Hidden(_) => 34.,
                    Row::Text(_) => 48.,
                };
                size(px(width), px(height))
            })
            .collect();
        let top = self.top_speed();
        pane.child(self.source_chips(cx)).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    v_virtual_list(
                        cx.entity(),
                        "clip-list",
                        Rc::new(sizes),
                        move |this, range, _, cx| {
                            range
                                .map(|i| this.clip_row(i, &rows[i], pose, narrow, top, cx))
                                .collect::<Vec<_>>()
                        },
                    )
                    .px(px(PAD))
                    .pb(px(12.))
                    .track_scroll(&self.clips_scroll),
                )
                .vertical_scrollbar(&self.clips_scroll),
        )
    }

    fn source_chips(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let chips: Vec<_> = self
            .settings
            .sources
            .iter()
            .enumerate()
            .map(|(i, source)| {
                let dir = source.dir.clone();
                h_flex()
                    .id(("chip", i))
                    .max_w_full()
                    .h(px(28.))
                    .pl(px(9.))
                    .pr(px(2.))
                    .gap(px(6.))
                    .rounded(px(8.))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.line)
                    .tip(source.dir.display().to_string())
                    .child(icon(IconName::Film, 14., p.muted))
                    .child(div().min_w_0().truncate().child(short_path(&source.dir)))
                    .child(
                        press(("chip-deep", i), cx)
                            .px(px(5.))
                            .py(px(2.))
                            .text_color(p.muted)
                            .whitespace_nowrap()
                            .child(if source.deep {
                                "with subfolders"
                            } else {
                                "this folder only"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(source) = this.settings.sources.get_mut(i) {
                                    source.deep = !source.deep;
                                }
                                this.list_clips(cx);
                                this.changed(cx);
                            })),
                    )
                    .child(
                        small_tool(
                            ("chip-remove", i),
                            IconName::X,
                            "Stop using this folder",
                            p.muted,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.use_source(dir.clone(), false, cx)
                        })),
                    )
            })
            .collect();
        let list = (self.menu == Some(Menu::Sources)).then(|| {
            let content = self.source_menu(cx);
            menu(Menu::Sources, false, content, cx).into_any_element()
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap(px(6.))
            .px(px(12.))
            .pb(px(8.))
            .children(chips)
            .child(
                div()
                    .relative()
                    .child(
                        bordered("add-source", cx)
                            .h(px(28.))
                            .rounded(px(8.))
                            .child(icon(IconName::Plus, 15., p.text))
                            .child("Animation folder")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Sources, cx)),
                            ),
                    )
                    .children(list),
            )
    }

    /// Folders known to have animations, and a way to find others.
    fn source_menu(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let mut folders: BTreeMap<&Path, usize> = BTreeMap::new();
        for root in &self.settings.roots {
            for file in self.library.under(root, true) {
                if !file.clips.is_empty()
                    && let Some(dir) = file.path.parent()
                {
                    *folders.entry(dir).or_default() += file.clips.len();
                }
            }
        }
        let used = |dir: &Path| self.settings.sources.iter().any(|s| s.dir == dir);
        let rows: Vec<_> = folders
            .into_iter()
            .filter(|(dir, _)| !used(dir))
            .enumerate()
            .map(|(i, (dir, count))| {
                let to = dir.to_path_buf();
                press(("source", i), cx)
                    .w_full()
                    .h(px(30.))
                    .px(px(8.))
                    .child(icon(IconName::Folder, 15., p.muted))
                    .child(div().flex_1().min_w_0().truncate().child(short_path(dir)))
                    .child(quiet(count.to_string(), cx))
                    .tip(dir.display().to_string())
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.use_source(to.clone(), true, cx)),
                    )
            })
            .collect();
        v_flex()
            .w(px(270.))
            .child(quiet("Take animations from", cx).px(px(8.)).pb(px(6.)))
            .children(rows)
            .child(
                press("another-source", cx)
                    .w_full()
                    .h(px(30.))
                    .px(px(8.))
                    .child(icon(IconName::Plus, 15., p.muted))
                    .child("Another folder")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ask_for_folder(Purpose::Animations, window, cx)
                    })),
            )
    }

    fn clip_row(
        &mut self,
        i: usize,
        row: &Row,
        pose: f32,
        narrow: bool,
        top: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            Row::Heading(text) => quiet(text.clone(), cx)
                .px(px(6.))
                .pt(px(5.))
                .truncate()
                .into_any_element(),
            Row::Text(text) => quiet(*text, cx).px(px(6.)).pt(px(5.)).into_any_element(),
            Row::Hidden(count) => h_flex()
                .h_full()
                .px(px(6.))
                .gap(px(2.))
                .child(quiet(
                    format!(
                        "{count} more {} for a different skeleton.",
                        if *count == 1 { "is" } else { "are" }
                    ),
                    cx,
                ))
                .child(
                    press("show-hidden", cx)
                        .px(px(5.))
                        .text_size(px(12.5))
                        .text_color(palette(cx).muted)
                        .underline()
                        .child("Show")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings.only_fitting = false;
                            this.list_clips(cx);
                            this.changed(cx);
                        })),
                )
                .into_any_element(),
            Row::Poses(clips) => {
                let cards: Vec<_> = clips
                    .iter()
                    .map(|clip| self.clip_card(clip, pose, cx))
                    .collect();
                h_flex()
                    .px(px(4.))
                    .gap(px(POSE_GAP))
                    .items_start()
                    .children(cards)
                    .into_any_element()
            }
            Row::Clip(clip) if clip.fit.is_some() => self.clip_line(clip, narrow, top, cx),
            Row::Clip(clip) => self.other_line(i, clip, narrow, cx),
        }
    }

    fn pose_picture(&mut self, clip: &ClipLine) -> Option<Arc<gpui_kit::RenderImage>> {
        let fit = clip.fit.clone()?;
        let model = clip.on.clone()?;
        self.picture(PictureJob {
            id: PictureId {
                model,
                clip: Some(clip.id.clone()),
            },
            fit,
        })
    }

    fn is_playing(&self, clip: &ClipLine) -> bool {
        !self.resting && self.clip.as_ref() == Some(&clip.id)
    }

    fn progress(&self, clip: &ClipLine) -> f32 {
        self.snapshot
            .playback
            .as_ref()
            .filter(|playback| playback.clip == clip.id && playback.duration > 0.)
            .map_or(0., |playback| playback.time / playback.duration)
    }

    fn clip_line(
        &mut self,
        clip: &ClipLine,
        narrow: bool,
        top: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let on = self.is_playing(clip);
        let image = self.pose_picture(clip);
        let wave = if narrow {
            None
        } else {
            self.wave(&clip.id, cx)
        };
        let done = if on { self.progress(clip) } else { 0. };
        let mut note = clip_note(&clip.id, &clip.label, self.model.as_ref());
        if matches!(clip.fit, Some(Fit::Adapted(_))) {
            note = Some(note.map_or("Adapted".into(), |file| format!("{file}, adapted")));
        }
        if let Some(on) = clip
            .on
            .as_ref()
            .filter(|on| Some(*on) != self.model.as_ref())
        {
            let only = format!("only on {}", stem(on));
            note = Some(note.map_or(only.clone(), |note| format!("{note}, {only}")));
        }
        let id = clip.id.clone();
        h_flex()
            .id(line_id(&clip.id))
            .h(px(46.))
            .w_full()
            .pl(px(4.))
            .pr(px(8.))
            .gap(px(10.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(on, |row| row.bg(p.selected))
            .when(!on, |row| row.hover(move |row| row.bg(p.hover)))
            .child(
                div()
                    .flex_none()
                    .size(px(42.))
                    .rounded(px(7.))
                    .bg(p.well)
                    .children(picture_of(image)),
            )
            .child(names(&clip.label, note, cx))
            .when(!narrow, |row| {
                row.child(
                    div().flex_1().min_w(px(40.)).h(px(22.)).child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                paint_wave(wave.as_ref(), top, done, bounds, p, window)
                            },
                        )
                        .size_full(),
                    ),
                )
            })
            .child(seconds(clip.duration, cx))
            .tip(if is_own(&clip.id, self.model.as_ref()) {
                clip.label.clone()
            } else {
                clip.id.file.display().to_string()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.play(id.clone(), false);
                cx.notify();
            }))
            .into_any_element()
    }

    /// A clip for a different skeleton.
    fn other_line(
        &self,
        i: usize,
        clip: &ClipLine,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let button = clip.show_on.clone().map(|model| {
            let id = clip.id.clone();
            bordered(("show-on", i), cx)
                .h(px(if narrow { 25. } else { 30. }))
                .min_w_0()
                .child(div().truncate().child(format!("Show on {}", stem(&model))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.resting = false;
                    this.open_model(model.clone(), window, cx);
                    this.play(id.clone(), false);
                }))
        });
        let anyway = clip.offer.map(|_| {
            let id = clip.id.clone();
            bordered(("anyway", i), cx)
                .h(px(if narrow { 25. } else { 30. }))
                .flex_none()
                .child("Play anyway")
                .tip("Carry the motion over to this model's bones")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.play_anyway(id.clone(), cx);
                    cx.notify();
                }))
        });
        let note = self.model.is_some().then(|| clip.difference());
        let full = note.clone();
        let offered = anyway.is_some();
        let count = clip
            .offer
            .filter(|_| narrow)
            .map(|(both, all)| quiet(format!("{both} of {all} bones"), cx).text_size(px(12.)));
        let button = (button.is_some() || anyway.is_some()).then(|| {
            h_flex()
                .min_w_0()
                .max_w_full()
                .gap(px(6.))
                .children(anyway)
                // A narrow list has no room for both.
                .children(button.filter(|_| !narrow || !offered))
                .children(count)
        });
        let (inside, outside) = if narrow {
            (button, None)
        } else {
            (None, button)
        };
        h_flex()
            .id(("other", i))
            .when_some(full, |row, full| row.tip(full))
            .h_full()
            .w_full()
            .pl(px(4.))
            .pr(px(8.))
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(42.))
                    .rounded(px(7.))
                    .bg(p.well)
                    .child(icon(IconName::Bone, 17., p.muted)),
            )
            .child(match inside {
                Some(button) => v_flex()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap(px(3.))
                    .text_color(p.muted)
                    .child(div().max_w_full().truncate().child(clip.label.clone()))
                    .child(button),
                None => names(&clip.label, note, cx).text_color(p.muted),
            })
            .children(outside)
            .child(seconds(clip.duration, cx))
            .into_any_element()
    }

    fn clip_card(&mut self, clip: &ClipLine, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let on = self.is_playing(clip);
        let fits = clip.fit.is_some();
        let image = self.pose_picture(clip);
        let (id, model) = (clip.id.clone(), clip.show_on.clone());
        let offered = clip.offer.is_some();
        let tip = match &model {
            _ if offered => format!("{}. Click to play it anyway", clip.difference()),
            None if !fits => clip.difference(),
            Some(model) if !fits => format!("Different skeleton. Show on {}", stem(model)),
            _ => clip.id.file.display().to_string(),
        };
        v_flex()
            .id(line_id(&clip.id))
            .w(px(width))
            .h(px(92. + 46.))
            .overflow_hidden()
            .rounded(px(9.))
            .bg(p.surface)
            .border(px(if on { 2. } else { 1. }))
            .border_color(if on { p.accent } else { p.line })
            .cursor_pointer()
            .when(!on, |card| {
                card.hover(move |card| card.border_color(p.muted))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .bg(p.well)
                    .when(!fits, |pose| pose.child(icon(IconName::Bone, 20., p.muted)))
                    .children(picture_of(image)),
            )
            .child(
                v_flex()
                    .flex_none()
                    .h(px(44.))
                    .px(px(6.))
                    .pt(px(3.))
                    .items_center()
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .when(!fits, |name| name.text_color(p.muted))
                            .child(clip.label.clone()),
                    )
                    .child(quiet(format!("{:.2} s", clip.duration), cx).text_size(px(12.))),
            )
            .tip(tip)
            .on_click(cx.listener(move |this, _, window, cx| {
                if offered {
                    this.play_anyway(id.clone(), cx);
                    cx.notify();
                    return;
                }
                if !fits {
                    let Some(model) = model.clone() else { return };
                    this.resting = false;
                    this.open_model(model, window, cx);
                }
                this.play(id.clone(), false);
                cx.notify();
            }))
            .into_any_element()
    }
}

impl ClipLine {
    /// What keeps it from simply playing on the open model.
    fn difference(&self) -> String {
        match (&self.offer, &self.reason) {
            (Some((both, all)), _) => {
                format!("Different skeleton, {both} of {all} main bones match")
            }
            (None, Some(why)) => format!("Too different to play: {why}"),
            _ => "Different skeleton".into(),
        }
    }
}

fn line_id(id: &ClipId) -> SharedString {
    format!("{}#{}", id.file.display(), id.index).into()
}

fn names(label: &str, note: Option<String>, cx: &gpui_kit::App) -> gpui_kit::Div {
    v_flex()
        .flex_1()
        .min_w(px(90.))
        .child(div().truncate().child(label.to_string()))
        .children(note.map(|note| quiet(note, cx).text_size(px(12.)).truncate()))
}

fn seconds(duration: f32, cx: &gpui_kit::App) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(52.))
        .text_right()
        .text_color(palette(cx).muted)
        .child(format!("{duration:.2} s"))
}
