//! What is to be made of the ticked files, and how that goes.

use gpui_kit::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
    assets::IconName,
    component::{Sizable as _, h_flex, input::Input, v_flex},
    div,
    prelude::FluentBuilder as _,
    px, relative,
};

use super::{Run, many, shortened};
use crate::{
    convert::{Before, Choices, Ending, Exists, Job, What},
    library::{file_name, stem},
    ui::{Menu, Purpose, Workspace, parts::*},
};

const WHAT: [(What, &str, &str); 4] = [
    (
        What::Picked,
        "Model with picked animations",
        "The same picks for every ticked model",
    ),
    (
        What::Own,
        "Model with its own animations",
        "As they are in each FBX file",
    ),
    (What::Model, "Model only", "Without any animations"),
    (
        What::Animations,
        "Animations only",
        "Without the body, for use on other models",
    ),
];

fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.))
        .font_weight(FontWeight::BOLD)
        .child(text.into())
}

/// A choice with what it is about in front.
fn pair(label: &'static str, choice: impl IntoElement) -> Div {
    h_flex()
        .justify_between()
        .gap(px(8.))
        .child(div().whitespace_nowrap().child(label))
        .child(choice)
}

impl Workspace {
    fn set_choice(&mut self, change: impl FnOnce(&mut Choices), cx: &mut Context<Self>) {
        change(&mut self.settings.convert);
        self.choose(cx);
    }

    pub(in crate::ui) fn save_to(&mut self, dir: std::path::PathBuf, cx: &mut Context<Self>) {
        self.menu = None;
        self.converter.folder = dir;
        self.choose(cx);
    }

    pub(in crate::ui) fn make_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = palette(cx);
        let options = self.options(cx);
        let results = match &self.converter.run {
            Some(run) => self.report(run, cx).into_any_element(),
            None => self.forecast(window, cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(p.surface)
            .border_l_1()
            .border_color(p.line)
            .child(
                div()
                    .id("options")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(options),
            )
            .child(
                div()
                    .flex_none()
                    .max_h(relative(0.4))
                    .border_t_1()
                    .border_color(p.line)
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .child(results),
            )
    }

    fn options(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let choices = self.settings.convert.clone();
        let chosen = self.converter.chosen(choices.what);
        let several = chosen.len() > 1 && chosen.iter().any(|fbx| !fbx.clips().is_empty());
        let mut whats: Vec<AnyElement> = Vec::new();
        for (i, (what, label, about)) in WHAT.into_iter().enumerate() {
            let on = choices.what == what;
            whats.push(
                h_flex()
                    .id(("what", i))
                    .items_start()
                    .gap(px(10.))
                    .px(px(9.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(on, |row| row.bg(p.selected))
                    .when(!on, |row| row.hover(move |row| row.bg(p.hover)))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .mt(px(2.))
                            .size(px(15.))
                            .rounded_full()
                            .border_1()
                            .border_color(if on { p.accent } else { p.muted })
                            .when(on, |dot| {
                                dot.child(div().size(px(7.)).rounded_full().bg(p.accent))
                            }),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(label)
                            .child(quiet(about, cx).text_size(px(12.))),
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set_choice(|c| c.what = what, cx)),
                    )
                    .into_any_element(),
            );
            if on && what == What::Picked && several {
                whats.push(
                    switch(
                        "keep-own",
                        "Keep each model's own too",
                        choices.keep_own,
                        cx,
                    )
                    .ml(px(26.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_choice(|c| c.keep_own = !c.keep_own, cx)
                    }))
                    .into_any_element(),
                );
            }
            if on && what == What::Animations {
                whats.push(
                    pair(
                        "Files",
                        self::choices(
                            "one-file",
                            &[(false, "One file each"), (true, "All in one")],
                            choices.one_file,
                            cx,
                            |this, one, _, cx| this.set_choice(|c| c.one_file = one, cx),
                        ),
                    )
                    .pl(px(34.))
                    .py(px(3.))
                    .into_any_element(),
                );
            }
        }

        let place = (!choices.beside).then(|| self.place(&choices, cx));
        v_flex()
            .p(px(14.))
            .gap(px(3.))
            .child(heading("What goes in each file").pb(px(5.)))
            .children(whats)
            .child(
                v_flex()
                    .pt(px(13.))
                    .gap(px(9.))
                    .child(heading("Save as"))
                    .child(pair(
                        "Format",
                        self::choices(
                            "ending",
                            &[(Ending::Glb, "GLB"), (Ending::Gltf, "glTF")],
                            choices.ending,
                            cx,
                            |this, ending, _, cx| this.set_choice(|c| c.ending = ending, cx),
                        ),
                    ))
                    .child(pair(
                        "Folder",
                        self::choices(
                            "beside",
                            &[(false, "One place"), (true, "Next to each FBX")],
                            choices.beside,
                            cx,
                            |this, beside, _, cx| this.set_choice(|c| c.beside = beside, cx),
                        ),
                    ))
                    .children(place)
                    .child(pair(
                        "If it exists",
                        self::choices(
                            "exists",
                            &[
                                (Exists::Both, "Keep both"),
                                (Exists::Replace, "Replace"),
                                (Exists::Skip, "Skip"),
                            ],
                            choices.exists,
                            cx,
                            |this, exists, _, cx| this.set_choice(|c| c.exists = exists, cx),
                        ),
                    )),
            )
    }

    /// The folder to save to.
    fn place(&mut self, choices: &Choices, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let folder = self.converter.folder.clone();
        let is_usual = folder == choices.folder;
        let list = (self.menu == Some(Menu::Destination)).then(|| {
            let mut dirs = vec![choices.folder.clone(), self.folder.clone()];
            dirs.dedup();
            let rows: Vec<_> = dirs
                .into_iter()
                .enumerate()
                .map(|(i, dir)| {
                    let to = dir.clone();
                    press(("save-to", i), cx)
                        .w_full()
                        .h(px(30.))
                        .px(px(8.))
                        .when(dir == folder, |row| row.bg(p.selected))
                        .child(icon(IconName::Folder, 15., p.muted))
                        .child(div().flex_1().min_w_0().truncate().child(shortened(&dir)))
                        .child(quiet(if i == 0 { "default" } else { "open now" }, cx).flex_none())
                        .tip(dir.display().to_string())
                        .on_click(cx.listener(move |this, _, _, cx| this.save_to(to.clone(), cx)))
                })
                .collect();
            let content = v_flex()
                .w(px(290.))
                .child(quiet("Save to", cx).px(px(8.)).pb(px(6.)))
                .children(rows)
                .child(
                    press("save-elsewhere", cx)
                        .w_full()
                        .h(px(30.))
                        .px(px(8.))
                        .child(icon(IconName::Plus, 15., p.muted))
                        .child("Another folder")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_for_folder(Purpose::Destination, window, cx)
                        })),
                );
            menu(Menu::Destination, true, content, cx).into_any_element()
        });
        v_flex()
            .gap(px(5.))
            .child(
                h_flex()
                    .h(px(36.))
                    .pl(px(9.))
                    .pr(px(4.))
                    .gap(px(7.))
                    .rounded(px(8.))
                    .bg(p.well)
                    .border_1()
                    .border_color(p.line)
                    .child(icon(IconName::Folder, 15., p.muted))
                    .child(
                        div()
                            .id("destination")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(shortened(&folder))
                            .tip(folder.display().to_string()),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(bordered("change", cx).h(px(26.)).child("Change").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_menu(Menu::Destination, cx)
                                }),
                            ))
                            .children(list),
                    ),
            )
            .child(if is_usual {
                quiet("Your default folder", cx)
                    .text_size(px(12.))
                    .into_any_element()
            } else {
                h_flex()
                    .child(
                        press("make-default", cx)
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .underline()
                            .child("Make this the default")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let folder = folder.clone();
                                this.set_choice(|c| c.folder = folder, cx);
                            })),
                    )
                    .into_any_element()
            })
            .child(
                switch("keep-subfolders", "Keep subfolders", choices.subfolders, cx)
                    .px(px(0.))
                    .tip("Make the same folders as the FBX files are in")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_choice(|c| c.subfolders = !c.subfolders, cx)
                    })),
            )
    }

    /// What pressing the button will do.
    fn forecast(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = palette(cx);
        let choices = &self.settings.convert;
        let jobs = self.converter.jobs.clone();
        let count = jobs
            .iter()
            .filter(|job| job.before != Before::Skipped)
            .count();
        let title = if count > 0 {
            format!("Makes {}", many(count, "file"))
        } else if jobs.is_empty() {
            "Nothing to make yet".into()
        } else {
            "Nothing new to make".into()
        };
        let what = choices.what;
        let ending = choices.ending.text();
        // A single file can be given a name.
        let named = match &jobs[..] {
            [job] => Some((
                job.from.path.clone(),
                job.bodiless && self.settings.convert.one_file,
            )),
            _ => None,
        };
        if self.converter.name_for != named {
            let fresh = match (&self.converter.name_for, &named) {
                (Some((_, true)), Some((_, true))) => false,
                (_, named) => named.is_some(),
            };
            self.converter.name_for = named.clone();
            if fresh && let Some(name) = self.converter.usual_name() {
                let field = self.converter.name.clone();
                field.update(cx, |field, cx| field.set_value(name, window, cx));
            }
        }
        let rows: Vec<_> = jobs
            .iter()
            .enumerate()
            // Hundreds of rows would be laid out for nothing.
            .take(200)
            .map(|(i, job)| {
                let skipped = job.before == Before::Skipped;
                let name = if named.is_some() {
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h(px(30.))
                        .pr(px(8.))
                        .rounded(px(7.))
                        .bg(p.well)
                        .border_1()
                        .border_color(p.line)
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.converter.name)
                                    .appearance(false)
                                    .small()
                                    .text_size(px(13.)),
                            ),
                        )
                        .child(quiet(ending, cx))
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(file_name(&job.to))
                        .into_any_element()
                };
                let state = match job.before {
                    Before::New => None,
                    Before::Replaced => Some("replaces a file"),
                    Before::Renamed => Some("new name"),
                    Before::Skipped => Some("exists, skipped"),
                };
                let mut facts = self.facts(job);
                if named.is_some() && job.before == Before::Renamed {
                    facts.insert(0, format!("saved as {}", stem(&job.to)));
                }
                let head = h_flex()
                    .gap(px(8.))
                    .child(icon(
                        if skipped {
                            IconName::Minus
                        } else {
                            IconName::File
                        },
                        15.,
                        p.muted,
                    ))
                    .child(name)
                    .children(state.map(|text| quiet(text, cx).flex_none().text_size(px(12.))));
                output(("out", i), head, facts, cx).when(skipped, |row| row.opacity(0.55))
            })
            .collect();
        let more = jobs.len().saturating_sub(rows.len());
        v_flex()
            .min_h_0()
            .gap(px(8.))
            .child(heading(title))
            .map(|pane| {
                if jobs.is_empty() {
                    pane.child(quiet(
                        if what == What::Animations {
                            "Tick files with animations in the list."
                        } else {
                            "Tick one or more models in the list."
                        },
                        cx,
                    ))
                } else {
                    pane.child(
                        v_flex()
                            .id("outputs")
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(rows)
                            .when(more > 0, |list| {
                                list.child(quiet(format!("and {} more", thousands(more)), cx))
                            }),
                    )
                }
            })
            .child(
                primary(
                    "convert",
                    if count > 1 {
                        format!("Convert {} files", thousands(count))
                    } else {
                        "Convert".into()
                    },
                    cx,
                )
                .mt(px(4.))
                .when(count == 0, |button| button.opacity(0.45))
                .on_click(cx.listener(|this, _, window, cx| {
                    // What is still being typed counts.
                    this.focus.focus(window, cx);
                    this.start_converting(cx);
                })),
            )
    }

    /// What there is to say about a file to be made.
    fn facts(&self, job: &Job) -> Vec<String> {
        let mut facts = Vec::new();
        let inside = job.to.parent().and_then(|dir| {
            let root = if self.settings.convert.beside {
                &self.folder
            } else {
                &self.converter.folder
            };
            dir.strip_prefix(root).ok()
        });
        if let Some(dir) = inside.filter(|dir| !dir.as_os_str().is_empty()) {
            facts.push(format!("in {}", dir.display()));
        }
        let joints = job.from.info().map_or(0, |info| info.joints);
        if !job.takes.is_empty() {
            facts.push(many(job.takes.len(), "animation"));
        } else if joints > 0 {
            facts.push("no animations".into());
        }
        if job.unfit > 0 && (joints > 0 || job.bodiless) {
            let verb = if job.unfit == 1 { "doesn't" } else { "don't" };
            facts.push(format!("{} {verb} fit", job.unfit));
        }
        if !job.bodiless && !job.from.missing().is_empty() {
            let textures = many(job.from.missing().len(), "texture");
            facts.push(format!("{textures} missing"));
        }
        facts
    }

    fn report(&self, run: &Run, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let done = run.done.iter().flatten().count();
        let made: Vec<_> = run.done.iter().flatten().flatten().collect();
        let failed = done - made.len();
        let title = if run.over {
            let mut title = format!("Made {}", many(made.len(), "file"));
            if failed > 0 {
                title += &format!(", {failed} failed");
            } else if done < run.jobs.len() {
                title += &format!(" of {}, then stopped", run.jobs.len());
            }
            title
        } else {
            format!(
                "Converting {} of {}",
                (done + 1).min(run.jobs.len()),
                run.jobs.len()
            )
        };
        let part = done as f32 / run.jobs.len().max(1) as f32;
        // What went wrong comes first, once all is over.
        let mut order: Vec<usize> = (0..run.jobs.len()).collect();
        if run.over {
            order.sort_by_key(|&i| !matches!(run.done[i], Some(Err(_))));
        }
        let rows: Vec<_> = order
            .into_iter()
            .take(200)
            .map(|i| {
                let job = &run.jobs[i];
                let (sign, color, name, facts, tip) = match &run.done[i] {
                    None => (
                        IconName::File,
                        p.muted,
                        file_name(&job.to),
                        self.facts(job),
                        None,
                    ),
                    Some(Ok(made)) => {
                        let mut facts = self.facts(job);
                        let notes = made.warnings.len();
                        if notes > 0 {
                            facts.push(many(notes, "note"));
                        }
                        let tip = std::iter::once(made.to.display().to_string())
                            .chain(made.warnings.iter().take(12).cloned())
                            .collect::<Vec<_>>()
                            .join("\n");
                        (
                            IconName::Check,
                            p.accent,
                            file_name(&made.to),
                            facts,
                            Some(tip),
                        )
                    }
                    Some(Err(error)) => (
                        IconName::TriangleAlert,
                        p.odd,
                        file_name(&job.to),
                        vec![error.clone()],
                        Some(error.clone()),
                    ),
                };
                let head = h_flex()
                    .gap(px(8.))
                    .child(icon(sign, 15., color))
                    .child(div().min_w_0().truncate().child(name));
                output(("made", i), head, facts, cx).when_some(tip, |row, tip| row.tip(tip))
            })
            .collect();
        let more = run.jobs.len().saturating_sub(rows.len());
        let first = made.first().map(|made| made.to.clone());
        let buttons = if run.over {
            let (to_view, to_open) = (first.clone(), first);
            h_flex()
                .gap(px(7.))
                .when_some(to_view, |row, path| {
                    row.child(
                        primary("show-made", "Show in viewer", cx)
                            .flex_1()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show_in_viewer(path.clone(), window, cx)
                            })),
                    )
                })
                .when_some(to_open, |row, path| {
                    row.child(
                        bordered("open-made", cx)
                            .child("Open folder")
                            .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&path))),
                    )
                })
                .child(bordered("done", cx).child("Done").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.converter.ticked.clear();
                        this.choose(cx);
                    },
                )))
        } else {
            h_flex().child(
                bordered("cancel", cx)
                    .flex_1()
                    .justify_center()
                    .child("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_run();
                        cx.notify();
                    })),
            )
        };
        v_flex()
            .min_h_0()
            .gap(px(8.))
            .child(heading(title))
            .when(!run.over, |pane| {
                pane.child(
                    div()
                        .flex_none()
                        .h(px(5.))
                        .rounded_full()
                        .bg(p.well)
                        .child(div().h_full().w(relative(part)).rounded_full().bg(p.accent)),
                )
            })
            .child(
                v_flex()
                    .id("results")
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .when(more > 0, |list| {
                        list.child(quiet(format!("and {} more", thousands(more)), cx))
                    }),
            )
            .child(buttons.flex_none().mt(px(4.)))
    }
}

/// A file to be made, or that was, with what there is to say about it below.
fn output(
    id: impl Into<gpui_kit::ElementId>,
    head: Div,
    facts: Vec<String>,
    cx: &gpui_kit::App,
) -> Stateful<Div> {
    v_flex()
        .id(id)
        .flex_none()
        .py(px(4.))
        .gap(px(2.))
        .child(head)
        .when(!facts.is_empty(), |row| {
            row.child(
                quiet(facts.join(", "), cx)
                    .pl(px(23.))
                    .text_size(px(12.))
                    .truncate(),
            )
        })
}

/// The one thing to press.
fn primary(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    cx: &gpui_kit::App,
) -> Stateful<Div> {
    let p = palette(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(34.))
        .px(px(12.))
        .rounded(px(8.))
        .bg(p.accent)
        .text_color(p.on_accent)
        .font_weight(FontWeight::BOLD)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|button| button.opacity(0.9))
        .child(label.into())
}
