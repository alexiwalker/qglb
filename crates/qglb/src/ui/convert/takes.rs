//! The animations to put into the files.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, AppContext as _, Context, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window,
    assets::IconName,
    canvas,
    component::{
        Sizable as _, h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex, v_virtual_list,
    },
    div,
    prelude::FluentBuilder as _,
    px, size,
};

use super::{Line, Renaming};
use crate::{
    convert::{Key, What},
    library::file_name,
    ui::{
        Workspace,
        models::{field, picture_of},
        parts::*,
    },
};

impl Workspace {
    pub(in crate::ui) fn takes_pane(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let what = self.settings.convert.what;
        let c = &self.converter;
        let (on, all) = c.counts;
        let can_tick = matches!(what, What::Picked | What::Animations);
        let focus = self.focused().filter(|_| what == What::Own);
        let title = match focus {
            Some(fbx) if fbx.is_model() => format!("Animations in {}", fbx.stem()),
            _ => "Animations".into(),
        };
        let empty = match what {
            What::Model => "Animations are left out.".to_string(),
            _ if all > 0 => "No animations match. Try a shorter name.".into(),
            What::Own => match focus {
                Some(fbx) => format!("{} has no animations of its own.", fbx.stem()),
                None => "Click a model to see its animations.".into(),
            },
            What::Animations => "Tick the files to take animations from.".into(),
            What::Picked => {
                let chosen = c.chosen(what);
                if c.progress().is_some() {
                    "Looking for animations".into()
                } else if !chosen.is_empty()
                    && chosen
                        .iter()
                        .all(|fbx| fbx.info().is_none_or(|info| info.joints == 0))
                {
                    "The ticked models have no skeleton, so there is nothing to animate.".into()
                } else if chosen.is_empty() {
                    "No animations in this folder.".into()
                } else {
                    "No animations in this folder fit the ticked models.".into()
                }
            }
        };
        let every = c.lines.iter().all(|line| line.on || !line.fits);
        let only = self.settings.convert.only_fitting;
        let header = h_flex()
            .flex_none()
            .flex_wrap()
            .py(px(8.))
            .gap(px(8.))
            .px(px(12.))
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .when(can_tick && all > 0, |header| {
                header
                    .child(quiet(format!("{on} of {all}"), cx).flex_none())
                    .child(field(&c.find_clip, cx).h(px(30.)).min_w(px(90.)))
                    .child(
                        bordered("all-takes", cx)
                            .h(px(30.))
                            .child(if every { "Untick all" } else { "Tick all" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let lines = this.converter.lines.clone();
                                for line in lines.iter().filter(|line| line.fits) {
                                    this.converter.take(&line.key, !every, what);
                                }
                                this.choose(cx);
                            })),
                    )
            })
            .when(what == What::Picked, |header| {
                header
                    .when(all == 0, |header| header.child(div().flex_1()))
                    .child(
                        switch("only-fitting", "Only fitting", only, cx)
                            .tip("Hide animations made for other skeletons")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let choices = &mut this.settings.convert;
                                choices.only_fitting = !choices.only_fitting;
                                this.choose(cx);
                            })),
                    )
            });

        let lines = c.lines.clone();
        let pane = v_flex().size_full().bg(p.bg).child(header);
        if lines.is_empty() {
            return pane.child(quiet(empty, cx).px(px(12.)).pt(px(2.)));
        }
        let width = self.panes.right;
        let sizes = lines.iter().map(|_| size(px(width), px(46.))).collect();
        let top = self.top_speed();
        pane.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    v_virtual_list(
                        cx.entity(),
                        "take-list",
                        Rc::new(sizes),
                        move |this, range, _, cx| {
                            range
                                .map(|i| this.take_row(i, &lines[i], can_tick, top, cx))
                                .collect::<Vec<_>>()
                        },
                    )
                    .px(px(8.))
                    .pb(px(12.))
                    .track_scroll(&self.converter.lines_scroll),
                )
                .vertical_scrollbar(&self.converter.lines_scroll),
        )
    }

    fn take_row(
        &mut self,
        i: usize,
        line: &Line,
        can_tick: bool,
        top: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let what = self.settings.convert.what;
        let picture = self.pose(&line.key, cx).and_then(|job| self.picture(job));
        let host = self.converter.hosts(&line.key);
        let id = host.and_then(|host| self.clip_on(&host, &line.key, cx));
        let wave = id.as_ref().and_then(|id| self.wave(id, cx));
        let on = self.converter.playing.as_ref() == Some(&line.key);
        let done = match &self.snapshot.playback {
            Some(playback) if on && Some(&playback.clip) == id.as_ref() => {
                playback.time / playback.duration.max(1e-6)
            }
            _ => 0.,
        };
        let renaming = self
            .converter
            .renaming
            .as_ref()
            .filter(|renaming| renaming.key == line.key)
            .map(|renaming| renaming.field.clone());
        let faint = can_tick && !line.on;
        let group = "take";
        let [to_play, to_tick, to_rename] = std::array::from_fn(|_| line.key.clone());
        let (title, ticked) = (line.title.clone(), line.on);
        let other_body = line.note.as_deref() == Some("other body");
        let note = line.note.as_ref().map(|note| {
            div()
                .id(("note", i))
                .flex_none()
                .when(!line.fits, |note| note.text_color(p.odd))
                .child(note.clone())
                .when(other_body, |note| {
                    note.tip(
                        "Made for a body of other proportions. Hands and feet may be a few \
                         centimetres off",
                    )
                })
        });
        let name = match renaming {
            Some(field) => div()
                .rounded(px(5.))
                .bg(p.well)
                .child(
                    Input::new(&field)
                        .appearance(false)
                        .small()
                        .text_size(px(13.)),
                )
                .into_any_element(),
            None => h_flex()
                .gap(px(4.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(faint, |name| name.text_color(p.muted))
                        .child(line.title.clone()),
                )
                .when(can_tick, |name| {
                    name.child(
                        div()
                            .flex_none()
                            .invisible()
                            .group_hover(group, |pencil| pencil.visible())
                            .child(
                                small_tool(("rename", i), IconName::Pencil, "Rename", p.muted, cx)
                                    .size(px(18.))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.rename(to_rename.clone(), &title, window, cx);
                                    })),
                            ),
                    )
                })
                .into_any_element(),
        };
        h_flex()
            .id(("take", i))
            .group(group)
            .h(px(46.))
            .w_full()
            .px(px(8.))
            .gap(px(10.))
            .rounded(px(7.))
            .cursor_pointer()
            .when(on, |row| row.bg(p.selected))
            .when(!on, |row| row.hover(move |row| row.bg(p.hover)))
            .when(can_tick, |row| {
                row.child(if line.fits {
                    tick(("include", i), ticked.into(), cx)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.converter.take(&to_tick, !ticked, what);
                            this.choose(cx);
                        }))
                        .into_any_element()
                } else {
                    div().flex_none().w(px(17.)).into_any_element()
                })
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
                    .when(picture.is_none(), |slot| {
                        slot.child(icon(IconName::Film, 16., p.muted))
                    })
                    .children(picture_of(picture)),
            )
            .child(
                v_flex().flex_1().min_w(px(110.)).child(name).child(
                    h_flex()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .gap(px(6.))
                        .child(div().min_w_0().truncate().child(file_name(&line.key.0)))
                        .children(note),
                ),
            )
            .child(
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
            .child(
                div()
                    .flex_none()
                    .w(px(52.))
                    .text_right()
                    .text_color(p.muted)
                    .child(format!("{:.2} s", line.seconds)),
            )
            .tip(line.key.0.display().to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.watch(to_play.clone(), cx);
            }))
            .into_any_element()
    }

    fn rename(&mut self, key: Key, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = title.to_string();
        let field = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let changes = cx.subscribe(&field, |this, field, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let Some(renaming) = this.converter.renaming.take() else {
                    return;
                };
                let name = field.read(cx).value().trim().to_string();
                if name.is_empty() {
                    // Back to what the file calls it.
                    this.converter.names.remove(&renaming.key);
                } else {
                    this.converter.names.insert(renaming.key, name);
                }
                this.choose(cx);
            }
        });
        field.focus_handle(cx).focus(window, cx);
        self.converter.renaming = Some(Renaming {
            key,
            field,
            _changes: changes,
        });
        cx.notify();
    }
}

impl super::Converter {
    /// Ticks an animation, or takes the tick away.
    fn take(&mut self, key: &Key, on: bool, what: What) {
        if what == What::Animations {
            if on {
                self.left_out.remove(key);
            } else {
                self.left_out.insert(key.clone());
            }
            return;
        }
        // From now on it doesn't depend on the model.
        if let Some((_, along)) = &mut self.along {
            along.remove(key);
        }
        if on {
            self.picked.insert(key.clone());
        } else {
            self.picked.remove(key);
        }
    }
}
