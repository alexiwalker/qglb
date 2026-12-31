//! The open model, with what can be done to it, and the playback controls.

use bevy::prelude::Vec2;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement as _, Pixels, Point, ScrollDelta, ScrollEvent,
    StatefulInteractiveElement as _, Styled as _, Window,
    assets::IconName,
    canvas,
    component::{h_flex, v_flex},
    div, fill, point,
    prelude::FluentBuilder as _,
    px, relative, size,
};

use super::{Drag, Menu, Workspace, parts::*};
use crate::{
    bridge::{Command, Shade, cells},
    library::stem,
    theme::Palette,
};

impl Workspace {
    pub(super) fn stage(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = palette(cx);
        let viewport = self.viewport.clone();
        let measured = self.stage_bounds.clone();
        let error = self
            .viewport
            .borrow()
            .error
            .clone()
            .or_else(|| self.snapshot.error.clone())
            .or_else(|| self.message.clone())
            .or_else(|| self.snapshot.anim_error.clone());
        // A view of what was open in the viewer has no place in the converter.
        let shown = self.model.is_some() || !self.converting();
        let hint = if self.converting() && self.model.is_none() {
            self.converter_hint()
        } else if self.model.is_none() {
            Some("Choose a model on the left, or drop one here")
        } else if self.snapshot.loading && self.snapshot.error.is_none() {
            Some("Loading")
        } else {
            None
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(p.surface)
            .child(
                div()
                    .id("viewport")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.focus.focus(window, cx);
                        if event.click_count == 2 && event.button == MouseButton::Left {
                            this.send(Command::Frame);
                        } else if this.drag.is_none() {
                            this.drag = Some(Drag::Camera(event.button, event.position));
                            this.pressed = Some(event.position);
                            cx.notify();
                        }
                    }))
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                        if this.shows_rig() && this.drag.is_none() {
                            this.point(Some(event.position));
                        }
                    }))
                    .on_hover(cx.listener(|this, inside: &bool, _, _| {
                        if !inside {
                            this.point(None);
                        }
                    }))
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, _| {
                        let steps = match event.delta {
                            ScrollDelta::Lines(lines) => lines.y,
                            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / 40.,
                        };
                        this.send(Command::Zoom(steps));
                    }))
                    .child(
                        canvas(
                            move |bounds, _, _| measured.set(bounds),
                            move |bounds, _, window, _| {
                                if shown {
                                    viewport.borrow_mut().paint(bounds, window)
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(hint.map(|hint| {
                        div()
                            .absolute()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(quiet(hint, cx).text_size(px(13.)))
                    }))
                    .children(self.captions(cx))
                    .children(self.labels(cx))
                    .child(self.stage_tools(cx))
                    .children(self.missing_textures(error.is_some(), cx))
                    .children(error.map(|error| {
                        h_flex()
                            .id("message")
                            .absolute()
                            .left(px(14.))
                            .right(px(14.))
                            .bottom(px(14.))
                            .px(px(14.))
                            .py(px(10.))
                            .rounded(px(12.))
                            .bg(p.surface)
                            .border_1()
                            .border_color(p.line)
                            .shadow_lg()
                            .child(div().flex_1().min_w_0().child(error))
                            .when(self.message.is_some(), |row| {
                                row.child(
                                    small_tool("dismiss", IconName::X, "Dismiss", p.muted, cx)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.message = None;
                                            cx.notify();
                                        })),
                                )
                            })
                    })),
            )
            .children(self.transport(cx))
    }

    /// Lets Bevy find the joint there.
    fn point(&self, at: Option<Point<Pixels>>) {
        let bounds = self.stage_bounds.get();
        let part = at.filter(|_| bounds.size.width > px(0.)).map(|at| {
            Vec2::new(
                (at.x - bounds.origin.x) / bounds.size.width,
                (at.y - bounds.origin.y) / bounds.size.height,
            )
        });
        self.send(Command::Point(part));
    }

    /// Says what each of the models is and does.
    fn captions(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !self.comparing() {
            let caption = self.caption(cx).map(IntoElement::into_any_element);
            return caption.into_iter().collect();
        }
        let p = palette(cx);
        let ink = ink(p);
        let bounds = self.stage_bounds.get().size;
        let paths: Vec<_> = self.model.iter().chain(&self.guests).collect();
        let cells = cells(paths.len(), bounds.width.into(), bounds.height.into());
        paths
            .iter()
            .zip(cells)
            .enumerate()
            .map(|(i, (path, cell))| {
                let state = i.checked_sub(1).and_then(|i| self.snapshot.guests.get(i));
                let error = state.and_then(|state| state.error.clone());
                let text = match (error, self.library.get(path)) {
                    (Some(error), _) => error,
                    _ if state.is_some_and(|state| state.loading) => "Loading".into(),
                    (None, Some(file)) => self.status(file),
                    (None, None) => String::new(),
                };
                div()
                    .absolute()
                    .left(relative(cell.at.0))
                    .top(relative(cell.at.1))
                    .w(relative(cell.size.0))
                    .h(relative(cell.size.1))
                    .border_color(ink.opacity(0.18))
                    .when(cell.at.0 > 0., |cell| cell.border_l_1())
                    .when(cell.at.1 > 0., |cell| cell.border_t_1())
                    .child(
                        // Rather over the feet than over the heads.
                        v_flex()
                            .absolute()
                            .bottom(px(8.))
                            .left(px(14.))
                            .right(px(10.))
                            .text_color(ink)
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child(stem(path)),
                            )
                            .child(div().text_size(px(12.5)).opacity(0.75).child(text)),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// The names of the bone that is pointed out.
    fn labels(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        self.bone_labels()
            .into_iter()
            .zip(&self.snapshot.spots)
            .filter_map(|(label, spot)| Some((label?, (*spot)?)))
            .map(|((start, name, odd), spot)| {
                div()
                    .absolute()
                    .top(relative(spot.y))
                    .mt(px(-12.))
                    // Away from the edge that it would run into.
                    .map(|label| {
                        if spot.x > 0.7 {
                            label.right(relative(1. - spot.x)).mr(px(12.))
                        } else {
                            label.left(relative(spot.x)).ml(px(12.))
                        }
                    })
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(6.))
                    .bg(p.surface)
                    .border_1()
                    .border_color(if odd { p.odd } else { p.accent })
                    .text_size(px(12.5))
                    .whitespace_nowrap()
                    .flex()
                    .child(div().text_color(p.muted).child(start))
                    .child(name)
                    .into_any_element()
            })
            .collect()
    }

    /// The model's name and measurements.
    fn caption(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.converting() {
            let (name, facts) = self.converter_caption()?;
            return Some(caption(name, facts, cx));
        }
        let path = self.model.as_ref()?;
        let mut facts = Vec::new();
        if let Some(file) = self.library.get(path) {
            facts.push(format!("{} triangles", thousands(file.triangles)));
            if let Some(size) = self.snapshot.size
                && self.snapshot.file.as_ref() == Some(path)
            {
                facts.push(format!("{} tall", metres(size.y)));
            }
            if file.joints > 0 {
                facts.push(format!("{} joints", file.joints));
            }
            facts.push(bytes(file.bytes));
        }
        Some(caption(stem(path), facts.join(", "), cx))
    }

    fn stage_tools(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view_menu = (self.menu == Some(Menu::View)).then(|| {
            let content = self.view_menu(cx);
            menu(Menu::View, true, content, cx).into_any_element()
        });
        h_flex()
            .absolute()
            .right(px(8.))
            .top(px(7.))
            .rounded(px(8.))
            .bg(palette(cx).surface.opacity(0.75))
            // A press on a button must not start turning the model.
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .child(
                        tool(
                            "view",
                            IconName::Box,
                            "How the model is drawn",
                            self.menu == Some(Menu::View),
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::View, cx))),
                    )
                    .children(view_menu),
            )
            .when(!self.converting(), |tools| self.viewer_tools(tools, cx))
    }

    fn viewer_tools(&self, tools: Div, cx: &mut Context<Self>) -> Div {
        tools
            .child(
                tool(
                    "rig",
                    IconName::Bone,
                    "Bones, and comparing them with other models (R)",
                    self.settings.show_rig,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_rig(cx))),
            )
            .child(
                tool(
                    "clips",
                    IconName::Film,
                    "Show or hide animations (A)",
                    self.settings.show_clips,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_clips(cx))),
            )
            .child(
                tool(
                    "large",
                    IconName::Maximize,
                    "Large view (V)",
                    self.large,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_large(cx))),
            )
    }

    fn view_menu(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let d = self.settings.drawing;
        v_flex()
            .w(px(232.))
            .gap(px(2.))
            .child(
                choices(
                    "shade",
                    &[
                        (Shade::Lit, "Lit"),
                        (Shade::Clay, "Clay"),
                        (Shade::Normals, "Normals"),
                    ],
                    d.shade,
                    cx,
                    |this, shade, _, cx| this.draw_as(|d| d.shade = shade, cx),
                )
                .mb(px(6.)),
            )
            .child(
                switch("grid", "Floor grid (G)", d.grid, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.draw_as(|d| d.grid = !d.grid, cx))),
            )
            .child(
                switch("bones", "Skeleton (B)", d.bones, cx).on_click(
                    cx.listener(|this, _, _, cx| this.draw_as(|d| d.bones = !d.bones, cx)),
                ),
            )
            .child(
                switch("wire", "Wireframe (W)", d.wire, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.draw_as(|d| d.wire = !d.wire, cx))),
            )
            .child(
                switch("helpers", "Colliders and emitters", d.helpers, cx)
                    .tip(
                        "Outline the collider_ and particles_ meshes, which are left out otherwise",
                    )
                    .on_click(
                        cx.listener(|this, _, _, cx| this.draw_as(|d| d.helpers = !d.helpers, cx)),
                    ),
            )
            .child(
                switch("spin", "Turntable", d.spin, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.draw_as(|d| d.spin = !d.spin, cx))),
            )
            .child(
                press("frame", cx)
                    .h(px(30.))
                    .px(px(8.))
                    .child("Fit in view (F)")
                    .on_click(cx.listener(|this, _, _, _| this.send(Command::Frame))),
            )
    }

    fn transport(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = palette(cx);
        let id = self.clip.clone().filter(|_| !self.resting)?;
        self.plays(&id).then_some(())?;
        let playback = self
            .snapshot
            .playback
            .clone()
            .filter(|playback| playback.clip == id);
        let label = if self.converting() {
            self.converter_label()
        } else {
            self.clips.label(&id)
        };
        let label = label.unwrap_or_else(|| stem(&id.file));
        let (time, duration, running) =
            playback.map_or((0., 0., !self.paused), |p| (p.time, p.duration, p.running));
        let done = if duration > 0. { time / duration } else { 0. };
        let wave = self.wave(&id, cx);
        let top = self.top_speed();
        let measured = self.scrubber.clone();
        let speed = self.settings.speed;
        const SPEEDS: [(f32, &str); 4] = [(0.25, "¼×"), (0.5, "½×"), (1., "1×"), (2., "2×")];
        fn set_speed(this: &mut Workspace, speed: f32, cx: &mut Context<Workspace>) {
            this.settings.speed = speed;
            this.send(Command::Speed(speed));
            this.changed(cx);
        }
        let room = if !self.converting() && self.settings.show_clips && self.is_beside() {
            self.panes.right - self.panes.clips_width
        } else {
            self.panes.right
        };
        let speeds = if room < 560. {
            // One button that goes through them, to leave room for the scrubber.
            let i = SPEEDS.iter().position(|(s, _)| *s == speed).unwrap_or(2);
            bordered("speed", cx)
                .w(px(38.))
                .px_0()
                .justify_center()
                .child(SPEEDS[i].1)
                .tip("Speed")
                .on_click(cx.listener(move |this, _, _, cx| {
                    set_speed(this, SPEEDS[(i + 1) % SPEEDS.len()].0, cx)
                }))
                .into_any_element()
        } else {
            choices("speed", &SPEEDS, speed, cx, |this, speed, _, cx| {
                set_speed(this, speed, cx)
            })
            .into_any_element()
        };
        Some(
            h_flex()
                .flex_none()
                .h(px(53.))
                .gap(px(10.))
                .px(px(12.))
                .border_t_1()
                .border_color(p.line)
                .child(
                    div()
                        .id("play")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(36.))
                        .rounded_full()
                        .bg(p.accent)
                        .cursor_pointer()
                        .child(icon(
                            if running {
                                IconName::Pause
                            } else {
                                IconName::Play
                            },
                            17.,
                            p.on_accent,
                        ))
                        .tip(if running {
                            "Pause (Space)"
                        } else {
                            "Play (Space)"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_playing(cx))),
                )
                .child(div().flex_none().max_w(px(150.)).truncate().child(label))
                .child(
                    div()
                        .id("scrubber")
                        .flex_1()
                        .min_w(px(40.))
                        .h(px(36.))
                        .cursor_ew_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                this.drag = Some(Drag::Scrub);
                                this.scrub(event.position);
                                cx.notify();
                            }),
                        )
                        .child(
                            canvas(
                                move |bounds, _, _| measured.set(bounds),
                                move |bounds, _, window, _| {
                                    let mut inner = bounds;
                                    inner.origin.y += px(4.);
                                    inner.size.height -= px(8.);
                                    paint_wave(wave.as_ref(), top, done, inner, p, window);
                                    let x = bounds.origin.x + bounds.size.width * done - px(1.);
                                    let head = gpui_kit::Bounds::new(
                                        point(x, bounds.origin.y + px(1.)),
                                        size(px(2.), bounds.size.height - px(2.)),
                                    );
                                    window.paint_quad(fill(head, p.text));
                                },
                            )
                            .size_full(),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(46.))
                        .text_right()
                        .child(format!("{time:.2} s")),
                )
                .child(speeds)
                .child(
                    tool("loop", IconName::Repeat, "Loop", self.settings.looping, cx).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.settings.looping = !this.settings.looping;
                            this.send(Command::Looping(this.settings.looping));
                            this.changed(cx);
                        }),
                    ),
                )
                .child(
                    tool(
                        "rest",
                        IconName::Square,
                        "Stop and show the rest pose",
                        false,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.rest(cx))),
                ),
        )
    }
}

/// The name of what is on show, over the picture.
fn caption(name: String, facts: String, cx: &gpui_kit::App) -> Div {
    v_flex()
        .absolute()
        .left(px(14.))
        .top(px(9.))
        .right(px(180.))
        .text_color(ink(palette(cx)))
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::BOLD)
                .truncate()
                .child(name),
        )
        .child(div().opacity(0.7).truncate().child(facts))
}

/// For text on the backdrop, where the theme's own text colour might not show.
fn ink(p: Palette) -> Hsla {
    let bright = p.stage[0].g > 0.5;
    gpui_kit::rgb(if bright { 0x15181d } else { 0xeceef2 }).into()
}

fn metres(length: f32) -> String {
    if length >= 0.1 {
        format!("{length:.2} m")
    } else {
        format!("{:.1} cm", length * 100.)
    }
}
