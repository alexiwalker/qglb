//! The skeleton of the open model as a tree, next to those it is compared with.

use std::{collections::HashSet, path::PathBuf, rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    assets::IconName,
    component::{h_flex, scroll::ScrollableElement as _, v_flex, v_virtual_list},
    div,
    prelude::FluentBuilder as _,
    px, size,
};

use super::{HandPair, Menu, Workspace, models::picture_of, parts::*};
use crate::{
    bridge::{ClipId, Command, Fit, MOST_MODELS, Marks, PictureId, PictureJob},
    library::{ModelFile, natural},
    rig::{self, Bone, Relation, Row},
};

const ROW: f32 = 24.;
/// Most models the menu offers; the likeliest come first.
const OFFERS: usize = 60;

/// The skeletons that are on show, laid over each other.
#[derive(Default)]
pub struct Table {
    pub files: Vec<Arc<ModelFile>>,
    rows: Vec<Row>,
}

impl Table {
    fn bone(&self, row: usize, model: usize) -> Option<&Bone> {
        let bone = (*self.rows.get(row)?.cells.get(model)?)?;
        self.files[model].rig.bones.get(bone)
    }

    fn odd(&self) -> usize {
        self.rows.iter().filter(|row| row.odd).count()
    }

    /// The rows below this one that belong to it.
    fn inside(&self, row: usize) -> &[Row] {
        let depth = self.rows[row].depth;
        let rest = &self.rows[row + 1..];
        let end = rest.iter().position(|row| row.depth <= depth);
        &rest[..end.unwrap_or(rest.len())]
    }
}

fn plural(count: usize, word: &str) -> String {
    format!("{count} {word}{}", if count == 1 { "" } else { "s" })
}

/// How a model's skeleton relates to the open one's, in words.
fn verdict(relation: &Relation, problem: Option<&str>) -> String {
    match *relation {
        Relation::Same => "Same rig".into(),
        Relation::Family { more, fewer, ends } => {
            let bone = if ends { "end bone" } else { "bone" };
            let how = match (more, fewer) {
                (0, 0) => "other names".into(),
                (more, 0) => format!("adds {}", plural(more, bone)),
                (0, fewer) => format!("lacks {}", plural(fewer, bone)),
                (more, fewer) => format!("adds {more}, lacks {}", plural(fewer, bone)),
            };
            format!("Same family, {how}")
        }
        Relation::Similar { both, all } => {
            format!("Other rig, {both} of {all} main bones match")
        }
        Relation::Unrelated => format!("Unrelated, {}", problem.unwrap_or("nothing matches")),
    }
}

fn rank(relation: &Relation) -> usize {
    match relation {
        Relation::Same => 0,
        Relation::Family { .. } => 1,
        Relation::Similar { .. } => 2,
        Relation::Unrelated => 3,
    }
}

impl Workspace {
    pub(super) fn comparing(&self) -> bool {
        !self.guests.is_empty()
    }

    /// The open model and those next to it.
    pub(super) fn shown_models(&self) -> Vec<Arc<ModelFile>> {
        self.model
            .iter()
            .chain(&self.guests)
            .filter_map(|path| self.library.get(path).cloned())
            .collect()
    }

    pub(super) fn relation(
        &self,
        main: &Arc<ModelFile>,
        guest: &Arc<ModelFile>,
    ) -> (Relation, String) {
        let key = (main.path.clone(), guest.path.clone());
        if let Some(known) = self.relations.borrow().get(&key) {
            return known.clone();
        }
        let pairing = self.pairing(guest, main);
        let relation = rig::relate(&main.rig, &guest.rig, &pairing);
        let text = verdict(&relation, pairing.problem.as_deref());
        self.relations
            .borrow_mut()
            .insert(key, (relation.clone(), text.clone()));
        (relation, text)
    }

    /// Lays the skeletons over each other again.
    pub(super) fn lay_table(&mut self) {
        let files = self.shown_models();
        let rigs: Vec<_> = files.iter().map(|file| &file.rig).collect();
        // `to[model]` says which of its bones follows one of the open model's.
        let to: Vec<_> = files
            .iter()
            .map(|file| self.pairing(&files[0], file))
            .collect();
        let partner = |from: usize, bone: usize, other: usize| {
            if from == 0 {
                return to[other].follower(bone);
            }
            let lead = to[from].pairs.iter().find(|pair| pair.0 == bone);
            match lead {
                Some(&(_, lead)) if other == 0 => Some(lead),
                Some(&(_, lead)) => to[other].follower(lead),
                None if other == 0 => None,
                None => self.pairing(&files[from], &files[other]).follower(bone),
            }
        };
        let rows = rig::table(&rigs, &partner);
        drop(rigs);
        self.hovered_bone = None;
        if rows != self.table.rows {
            self.pinned_bone = None;
            self.toggled_bones.clear();
        }
        self.table = Rc::new(Table { files, rows });
    }

    pub(super) fn toggle_rig(&mut self, cx: &mut Context<Self>) {
        if self.converting() {
            return;
        }
        self.settings.show_rig = !self.settings.show_rig;
        self.send(Command::Point(None));
        self.send_drawing();
        self.changed(cx);
    }

    /// Puts a model next to the open one, or takes it away.
    pub(super) fn toggle_guest(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.menu = None;
        if self.model.is_none() || self.model.as_ref() == Some(&path) {
            return;
        }
        if let Some(at) = self.guests.iter().position(|other| *other == path) {
            self.guests.remove(at);
            // What plays goes on playing, though it was only let in for the comparison.
            if self.guests.is_empty()
                && let (Some(clip), Some(model)) = (&self.clip, &self.model)
            {
                self.forced.insert((clip.file.clone(), model.clone()));
            }
        } else if self.guests.len() + 1 < MOST_MODELS {
            self.guests.push(path);
            if !self.settings.show_rig {
                self.settings.show_rig = true;
                self.send_drawing();
            }
        } else {
            self.message = Some(format!("Only {MOST_MODELS} models fit next to each other."));
        }
        self.guests_changed(cx);
        self.changed(cx);
    }

    pub(super) fn guests_changed(&mut self, cx: &mut Context<Self>) {
        self.send(Command::Compare(self.guests.clone()));
        self.list_clips(cx);
        self.send_follow();
        self.start_a_clip(false);
    }

    /// Tells the models next to the open one what to play.
    pub(super) fn send_follow(&self) {
        let clip = self.clip.as_ref().filter(|_| !self.resting);
        let follow = |path: &PathBuf| {
            let fit = clip.and_then(|clip| self.fit_on(clip, self.library.get(path)?).ok());
            (path.clone(), clip.cloned().zip(fit))
        };
        if self.comparing() {
            self.send(Command::Follow(self.guests.iter().map(follow).collect()));
        }
    }

    /// What a model does with the clip that was chosen.
    pub(super) fn status(&self, model: &Arc<ModelFile>) -> String {
        let Some(id) = self.clip.as_ref().filter(|_| !self.resting) else {
            return "Rest pose".into();
        };
        if id.file == model.path {
            return "Its own animation".into();
        }
        match self.fit_on(id, model) {
            Ok(Fit::Same | Fit::Renamed(_)) => "Plays it as it is".into(),
            Ok(Fit::Adapted(to)) => {
                let (both, all) = to.pairing.count;
                format!("Adapted, {both} of {all} main bones")
            }
            Err(why) => format!("Can't play this: {why}"),
        }
    }

    fn active_bone(&self) -> Option<usize> {
        self.pointed_bone()
            .or(self.hovered_bone)
            .or(self.pinned_bone)
    }

    /// The row of the joint under the pointer in the viewport.
    pub(super) fn pointed_bone(&self) -> Option<usize> {
        let (model, id) = self.snapshot.pointed?;
        (0..self.table.rows.len()).find(|&row| {
            self.table
                .bone(row, model)
                .is_some_and(|bone| bone.id == id)
        })
    }

    /// What the bone that is pointed out is called in each model.
    pub(super) fn bone_labels(&self) -> Vec<Option<(String, String, bool)>> {
        let Some(row) = self.active_bone().filter(|_| self.shows_rig()) else {
            return Vec::new();
        };
        let odd = self.comparing() && self.table.rows[row].odd;
        (0..self.table.files.len())
            .map(|model| {
                let prefix = self.table.files[model].rig.prefix();
                let bone = self.table.bone(row, model)?;
                let (start, name) = self.split(&bone.name, prefix);
                Some((start, name, odd))
            })
            .collect()
    }

    /// The part of a name that all have in common, if it is to be shown, and the rest.
    fn split(&self, name: &str, prefix: &str) -> (String, String) {
        let rest = short(name, prefix);
        let start = &name[..name.len() - rest.len()];
        let start = if self.settings.full_names { start } else { "" };
        (start.to_string(), rest.to_string())
    }

    pub(super) fn pin_bone(&mut self, row: usize) {
        self.pinned_bone = (self.pinned_bone != Some(row)).then_some(row);
    }

    /// Lets Bevy know which bones to colour, if that has changed.
    pub(super) fn send_marks(&mut self) {
        let active = self.active_bone();
        let marks: Vec<_> = (0..self.table.files.len())
            .filter(|_| self.shows_rig())
            .map(|model| {
                let bone = |row| self.table.bone(row, model);
                let odd = |&row: &usize| self.comparing() && self.table.rows[row].odd;
                Marks {
                    odd: (0..self.table.rows.len())
                        .filter(odd)
                        .filter_map(|row| Some(bone(row)?.id))
                        .collect(),
                    shown: active.and_then(bone).map(|bone| bone.id),
                }
            })
            .collect();
        if marks != self.marks {
            self.send(Command::Mark(marks.clone()));
            self.marks = marks;
        }
    }

    /// Goes to the row of the joint that the pointer has come upon.
    pub(super) fn follow_pointer(&mut self) {
        let pointed = self.pointed_bone();
        if pointed.is_some()
            && self.shows_rig()
            && let Some(at) = self
                .bone_rows()
                .iter()
                .rposition(|&row| Some(row) <= pointed)
        {
            self.bones_scroll
                .scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    // ------------------------------------------------------------ by hand

    /// Makes a bone of a compared model go with one of the open model, whatever they are
    /// called. `None` goes back to what the names say.
    fn pair_by_hand(
        &mut self,
        bone: usize,
        guest: usize,
        choice: Option<Option<usize>>,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let (Some(main), Some(guest)) = (self.table.files.first(), self.table.files.get(guest))
        else {
            return;
        };
        let (main, guest) = (main.path.clone(), guest.path.clone());
        self.by_hand.retain(|pair| {
            let same = pair.main == main && pair.guest == guest;
            // Neither bone can go with two others.
            let taken = choice.flatten().is_some() && pair.follower == choice.flatten();
            !(same && (pair.bone == bone || taken))
        });
        if let Some(follower) = choice {
            self.by_hand.push(HandPair {
                main,
                guest,
                bone,
                follower,
            });
        }
        self.pairings.borrow_mut().clear();
        self.relations.borrow_mut().clear();
        // Pictures of clips may show the old pairs.
        self.pictures.retain(|id, _| id.clip.is_none());
        self.asked.clear();
        self.list_clips(cx);
        if let Some(clip) = self.clip.clone().filter(|_| !self.resting) {
            self.play(clip, self.paused);
        }
        cx.notify();
    }

    fn pair_menu(
        &mut self,
        row: usize,
        guest: usize,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let p = palette(cx);
        let table = self.table.clone();
        let bone = (*table.rows.get(row)?.cells.first()?)?;
        let current = table.rows[row].cells[guest];
        let file = table.files.get(guest)?;
        let main = &table.files[0];
        let by_hand = self
            .by_hand
            .iter()
            .any(|pair| pair.main == main.path && pair.guest == file.path && pair.bone == bone);
        let prefix = file.rig.prefix().to_string();
        let option = |i: usize, label: String, on: bool, choice, cx: &mut Context<Self>| {
            press(("pair", i), cx)
                .w_full()
                .h(px(26.))
                .px(px(8.))
                .when(on, |b| b.bg(p.selected))
                .child(div().truncate().child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pair_by_hand(bone, guest, choice, cx);
                }))
        };
        let mut options = Vec::new();
        if by_hand {
            options.push(option(0, "Match by name".into(), false, None, cx));
        }
        options.push(option(
            1,
            "No bone".into(),
            current.is_none(),
            Some(None),
            cx,
        ));
        for (i, other) in file.rig.bones.iter().enumerate() {
            if other.joint {
                let name = short(&other.name, &prefix).to_string();
                let on = current == Some(i);
                options.push(option(i + 2, name, on, Some(Some(i)), cx));
            }
        }
        let name = short(&main.rig.bones[bone].name, main.rig.prefix());
        Some(
            v_flex()
                .w(px(240.))
                .child(
                    quiet(format!("Bone of {} that goes with {name}", file.stem()), cx)
                        .px(px(8.))
                        .pb(px(6.)),
                )
                .children(options),
        )
    }

    // ---------------------------------------------------------- the pane

    fn compare_menu(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let mut seen = HashSet::new();
        let main = self.table.files.first().cloned();
        let mut offers: Vec<_> = self
            .settings
            .roots
            .iter()
            .flat_map(|root| self.library.under(root, true))
            .filter(|file| {
                file.is_model()
                    && file.joints > 0
                    && Some(&file.path) != self.model.as_ref()
                    && !self.guests.contains(&file.path)
                    && seen.insert(file.path.clone())
            })
            .cloned()
            .filter_map(|file| {
                let (relation, text) = self.relation(main.as_ref()?, &file);
                Some((rank(&relation), file, text))
            })
            .collect();
        offers.sort_by(|a, b| (a.0.cmp(&b.0)).then_with(|| natural(&a.1.stem(), &b.1.stem())));
        let more = offers.len().saturating_sub(OFFERS);
        offers.truncate(OFFERS);
        let empty = offers.is_empty();
        let rows: Vec<_> = offers
            .into_iter()
            .enumerate()
            .map(|(i, (_, file, text))| {
                let image = self.picture(PictureJob {
                    id: PictureId {
                        model: file.path.clone(),
                        clip: None,
                    },
                    fit: Fit::Same,
                });
                let path = file.path.clone();
                press(("guest", i), cx)
                    .w_full()
                    .h(px(46.))
                    .px(px(6.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(38.))
                            .rounded(px(6.))
                            .bg(p.well)
                            .children(picture_of(image)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(file.stem()))
                            .child(quiet(text, cx).text_size(px(12.)).truncate()),
                    )
                    .tip(file.path.display().to_string())
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_guest(path.clone(), cx)),
                    )
            })
            .collect();
        v_flex()
            .w(px(330.))
            .when(empty, |menu| {
                menu.child(quiet(
                    "No other models with a skeleton in the opened folders",
                    cx,
                ))
            })
            .children(rows)
            .when(more > 0, |menu| {
                menu.child(
                    quiet(
                        format!("{more} more. Hover over a model's picture and press + to add it."),
                        cx,
                    )
                    .p(px(8.)),
                )
            })
    }

    fn is_bone_open(&self, row: usize) -> bool {
        let open = !self.table.rows[row].is_hand;
        self.toggled_bones.get(&row).copied().unwrap_or(open)
    }

    /// The rows that aren't inside a closed one, or those that differ.
    fn bone_rows(&self) -> Vec<usize> {
        let rows = &self.table.rows;
        if self.only_odd && self.comparing() {
            return (0..rows.len()).filter(|&i| rows[i].odd).collect();
        }
        let mut out = Vec::new();
        let mut i = 0;
        while i < rows.len() {
            out.push(i);
            i += 1;
            if !self.is_bone_open(i - 1) {
                i += self.table.inside(i - 1).len();
            }
        }
        out
    }

    pub(super) fn bones_pane(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let table = self.table.clone();
        let comparing = self.comparing();
        let full = table.files.len() >= MOST_MODELS;
        let compare_menu = (self.menu == Some(Menu::Compare)).then(|| {
            let content = self.compare_menu(cx);
            menu(Menu::Compare, true, content, cx).into_any_element()
        });

        let header = h_flex()
            .flex_none()
            .gap(px(4.))
            .pl(px(14.))
            .pr(px(8.))
            .pt(px(8.))
            .pb(px(6.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .child("Rig"),
            )
            .child(div().flex_1())
            .when(!table.files.is_empty() && !full, |header| {
                header.child(
                    div()
                        .relative()
                        .child(
                            bordered("compare", cx)
                                .h(px(28.))
                                .child(icon(IconName::Plus, 14., p.muted))
                                .child("Compare with")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_menu(Menu::Compare, cx)
                                })),
                        )
                        .children(compare_menu),
                )
            })
            .child(
                tool("close-rig", IconName::X, "Hide the rig (R)", false, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_rig(cx))),
            );

        // How each relates to the open model.
        let relations: Vec<_> = table
            .files
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, file)| {
                let (relation, text) = self.relation(&table.files[0], file);
                let path = file.path.clone();
                let related = rank(&relation) <= 1;
                h_flex()
                    .id(("relation", i))
                    .gap(px(8.))
                    .pl(px(10.))
                    .pr(px(3.))
                    .py(px(3.))
                    .rounded(px(8.))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.line)
                    .child(icon(
                        if related {
                            IconName::Link
                        } else {
                            IconName::Unlink
                        },
                        15.,
                        match relation {
                            Relation::Unrelated => p.odd,
                            Relation::Similar { .. } => p.muted,
                            _ => p.accent,
                        },
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(file.stem()))
                            .child(quiet(text.clone(), cx).truncate()),
                    )
                    .child(
                        small_tool(("leave", i), IconName::X, "Stop comparing", p.muted, cx)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_guest(path.clone(), cx)
                            })),
                    )
                    .tip(text)
            })
            .collect();

        let odd = table.odd();
        let prefixed = table.files.iter().any(|file| !file.rig.prefix().is_empty());
        let single = table.files.first().filter(|_| !comparing && prefixed);
        let start = single.map(|file| {
            quiet(format!("Names start with {}", file.rig.prefix()), cx)
                .px(px(14.))
                .pb(px(6.))
                .truncate()
        });
        let switches = h_flex()
            .flex_none()
            .flex_wrap()
            .px(px(6.))
            .pb(px(4.))
            .when(comparing, |row| {
                row.child(
                    switch("only-odd", "Only differences", self.only_odd, cx).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.only_odd = !this.only_odd;
                            cx.notify();
                        }),
                    ),
                )
            })
            .child(
                switch("hide-body", "Hide body", self.hide_body, cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.hide_body = !this.hide_body;
                        this.send_drawing();
                        cx.notify();
                    },
                )),
            )
            .when(prefixed, |row| {
                row.child(
                    switch("full-names", "Full names", self.settings.full_names, cx)
                        .tip("Show the start that most bones' names share, as in the file")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings.full_names = !this.settings.full_names;
                            this.changed(cx);
                        })),
                )
            })
            .child(div().flex_1())
            .children(table.files.first().filter(|_| !comparing).map(|file| {
                quiet(plural(file.rig.joints, "bone"), cx)
                    .mr(px(8.))
                    .truncate()
            }));

        let names = h_flex()
            .flex_none()
            .px(px(8.))
            .pb(px(4.))
            .gap(px(6.))
            .border_b_1()
            .border_color(p.line)
            .children(table.files.iter().enumerate().map(|(i, file)| {
                let prefix = file.rig.prefix();
                v_flex()
                    .map(|column| self.column(i, column))
                    .child(div().truncate().child(file.stem()))
                    .child(
                        quiet(plural(file.rig.joints, "bone"), cx)
                            .text_size(px(12.))
                            .truncate(),
                    )
                    .when(prefixed, |column| {
                        let text = if prefix.is_empty() {
                            "no prefix".to_string()
                        } else {
                            format!("{prefix}…")
                        };
                        column.child(quiet(text, cx).text_size(px(12.)).truncate())
                    })
            }));

        let rows = self.bone_rows();
        let sizes = vec![size(px(100.), px(ROW)); rows.len()];
        let empty = match &table.files[..] {
            [] => Some("Choose a model to see its bones"),
            _ if table.rows.is_empty() => Some("This model has no skeleton"),
            _ if rows.is_empty() => Some("Every bone is in all of them"),
            _ => None,
        };
        v_flex()
            .size_full()
            .bg(p.bg)
            .child(header)
            .when(comparing, |pane| {
                pane.child(
                    v_flex()
                        .flex_none()
                        .px(px(10.))
                        .pb(px(6.))
                        .gap(px(5.))
                        .children(relations),
                )
            })
            .child(switches)
            .when(comparing, |pane| {
                let same = table.rows.len() - odd;
                let text = match odd {
                    0 => format!("All {} match.", plural(same, "bone")),
                    1 => format!("{} match, 1 doesn't.", plural(same, "bone")),
                    _ => format!("{} match, {odd} don't.", plural(same, "bone")),
                };
                pane.child(quiet(text, cx).px(px(14.)).pb(px(6.)))
                    .child(names)
            })
            .children(start)
            .children(empty.map(|text| quiet(text, cx).px(px(14.)).py(px(8.))))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_virtual_list(
                            cx.entity(),
                            "bones",
                            Rc::new(sizes),
                            move |this, range, _, cx| {
                                range
                                    .map(|i| this.bone_row(rows[i], cx))
                                    .collect::<Vec<_>>()
                            },
                        )
                        .px(px(8.))
                        .pb(px(12.))
                        .track_scroll(&self.bones_scroll),
                    )
                    .vertical_scrollbar(&self.bones_scroll),
            )
    }

    /// The first column has the tree, and so needs more room.
    fn column(&self, model: usize, cell: gpui_kit::Div) -> gpui_kit::Div {
        let count = self.table.files.len().max(1) as f32;
        let room = self.panes.rig - 16. - 6. * (count - 1.);
        let first = room * 1.35 / (count + 0.35);
        let width = if model == 0 {
            first
        } else {
            (room - first) / (count - 1.)
        };
        cell.flex_none().w(px(width.floor())).min_w_0()
    }

    fn bone_row(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let table = self.table.clone();
        let Some(row) = table.rows.get(i) else {
            // The models have changed since.
            return div().into_any_element();
        };
        let comparing = self.comparing();
        let flat = self.only_odd && comparing;
        let open = self.is_bone_open(i);
        let odd = comparing && row.odd;
        let folds = row.has_children && !flat;
        let inside = table.inside(i);
        let mut hidden = (folds && !open).then(|| {
            let odd = comparing && inside.iter().any(|row| row.odd);
            quiet(format!("+{}", inside.len()), cx)
                .flex_none()
                .text_size(px(12.))
                .when(odd, |count| count.text_color(p.odd))
        });
        let active = self.active_bone() == Some(i);
        let pinned = self.pinned_bone == Some(i);

        let cells: Vec<_> = (0..table.files.len())
            .map(|model| {
                let bone = table.bone(i, model);
                let prefix = table.files[model].rig.prefix();
                let ((start, text), tip) = match bone {
                    None => ((String::new(), "no bone".to_string()), None),
                    Some(bone) if !bone.joint => (
                        (String::new(), "marker only".to_string()),
                        Some(format!("{}: no mesh hangs on it", bone.name)),
                    ),
                    Some(bone) => (self.split(&bone.name, prefix), Some(bone.name.clone())),
                };
                let there = bone.is_some_and(|bone| bone.joint);
                let color = match (there, odd) {
                    (false, _) => p.muted,
                    (true, true) => p.odd,
                    (true, false) => p.text,
                };
                let id = SharedString::from(format!("bone-{i}-{model}"));
                let label = h_flex()
                    .min_w_0()
                    .overflow_hidden()
                    // The start gives way first where there is no room for both.
                    .when(!start.is_empty(), |label| {
                        label.child(div().min_w_0().truncate().text_color(p.muted).child(start))
                    })
                    .child(
                        div()
                            .max_w_full()
                            .map(|name| {
                                if self.settings.full_names {
                                    name.flex_none()
                                } else {
                                    name.min_w_0()
                                }
                            })
                            .truncate()
                            .text_color(color)
                            .child(text),
                    );
                if model == 0 {
                    let indent = if flat {
                        0.
                    } else {
                        // Fingers would otherwise end up outside of the column.
                        9. * row.depth.min(9) as f32
                    };
                    return h_flex()
                        .map(|cell| self.column(0, cell))
                        .pl(px(indent))
                        .gap(px(3.))
                        .child(
                            div()
                                .id(SharedString::from(format!("fold-{i}")))
                                .flex_none()
                                .size(px(14.))
                                .when(folds, |arrow| {
                                    arrow
                                        .child(icon(
                                            if open {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            },
                                            14.,
                                            p.muted,
                                        ))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.toggled_bones.insert(i, !open);
                                            cx.notify();
                                        }))
                                }),
                        )
                        .child(
                            div()
                                .id(id)
                                .min_w_0()
                                .child(label)
                                .when_some(tip, |name, tip| name.tip(tip)),
                        )
                        .children(hidden.take())
                        .into_any_element();
                }
                let which = Menu::Pair(i, model);
                let choices = (self.menu == Some(which))
                    .then(|| self.pair_menu(i, model, cx))
                    .flatten()
                    .map(|content| menu(which, true, content, cx).into_any_element());
                let by_hand = row.cells[0].is_some_and(|bone| {
                    self.by_hand.iter().any(|pair| {
                        pair.main == table.files[0].path
                            && pair.guest == table.files[model].path
                            && pair.bone == bone
                    })
                });
                let choosable = row.cells[0].is_some();
                let tip = match tip {
                    _ if !choosable => tip.unwrap_or_default(),
                    Some(name) => format!("{name}. Click to choose another bone"),
                    None => "Click to choose a bone".into(),
                };
                div()
                    .map(|cell| self.column(model, cell))
                    .relative()
                    .child(
                        h_flex()
                            .id(id)
                            .h(px(ROW - 4.))
                            .px(px(4.))
                            .rounded(px(5.))
                            .when(by_hand, |cell| cell.border_1().border_color(p.accent))
                            .child(label)
                            .when(!tip.is_empty(), |cell| cell.tip(tip))
                            .when(choosable, |cell| {
                                cell.cursor_pointer()
                                    .hover(move |cell| cell.bg(p.hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_menu(which, cx);
                                    }))
                            }),
                    )
                    .children(choices)
                    .into_any_element()
            })
            .collect();

        h_flex()
            .id(("bone", i))
            .h(px(ROW))
            .w_full()
            .gap(px(6.))
            .rounded(px(5.))
            .cursor_pointer()
            .when(active || pinned, |row| row.bg(p.selected))
            .children(cells)
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                if *inside {
                    this.hovered_bone = Some(i);
                } else if this.hovered_bone == Some(i) {
                    this.hovered_bone = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pin_bone(i);
                cx.notify();
            }))
            .into_any_element()
    }

    /// Whether any of the models on show can play the clip.
    pub(super) fn plays(&self, id: &ClipId) -> bool {
        self.shown_models()
            .iter()
            .any(|model| self.fit_on(id, model).is_ok())
    }
}

fn short<'a>(name: &'a str, prefix: &str) -> &'a str {
    name.strip_prefix(prefix).unwrap_or(name)
}
