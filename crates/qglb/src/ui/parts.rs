//! Small pieces the panels are made of.

use gpui_kit::{
    Anchor, App, Bounds, Context, CursorStyle, Div, ElementId, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, PathBuilder, Pixels, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, anchored,
    assets::IconName,
    component::{Icon, Sizable as _, h_flex, tooltip::Tooltip, v_flex},
    deferred, div, fill, point,
    prelude::FluentBuilder as _,
    px, size,
};

use super::{Menu, Workspace};
use crate::{library::Wave, theme::Palette};

pub fn palette(cx: &App) -> Palette {
    *cx.global::<Palette>()
}

pub fn icon(name: IconName, length: f32, color: Hsla) -> Icon {
    Icon::new(name).with_size(px(length)).text_color(color)
}

pub trait Tip {
    fn tip(self, text: impl Into<SharedString>) -> Self;
}

impl Tip for Stateful<Div> {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
    }
}

pub trait InTitleBar {
    /// Needed by everything to press in the title bar. Windows takes presses on the bar
    /// itself for moving the window, so the button has to cover it.
    fn in_title_bar(self) -> Self;
}

impl InTitleBar for Stateful<Div> {
    fn in_title_bar(self) -> Self {
        self.occlude()
    }
}

/// Something to press. In the title bar it also needs [`InTitleBar::in_title_bar`].
pub fn press(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let hover = palette(cx).hover;
    h_flex()
        .id(id)
        .flex_none()
        .gap(px(7.))
        .rounded(px(7.))
        .cursor(CursorStyle::PointingHand)
        .hover(move |style| style.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// A square button with an icon.
pub fn tool(
    id: impl Into<ElementId>,
    name: IconName,
    tip: impl Into<SharedString>,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let p = palette(cx);
    press(id, cx)
        .size(px(32.))
        .justify_center()
        .when(on, |b| b.bg(p.selected))
        .child(icon(name, 17., p.text))
        .tip(tip)
}

/// The same, smaller and quieter, for use inside a row.
pub fn small_tool(
    id: impl Into<ElementId>,
    name: IconName,
    tip: impl Into<SharedString>,
    color: Hsla,
    cx: &App,
) -> Stateful<Div> {
    press(id, cx)
        .size(px(22.))
        .rounded(px(5.))
        .justify_center()
        .child(icon(name, 14., color))
        .tip(tip)
}

pub fn bordered(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let p = palette(cx);
    press(id, cx)
        .h(px(32.))
        .px(px(9.))
        .bg(p.surface)
        .border_1()
        .border_color(p.line)
        .whitespace_nowrap()
}

pub fn quiet(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(12.5))
        .text_color(palette(cx).muted)
        .child(text.into())
}

/// A label with a switch behind it.
pub fn switch(id: impl Into<ElementId>, label: &'static str, on: bool, cx: &App) -> Stateful<Div> {
    let p = palette(cx);
    press(id, cx)
        .h(px(30.))
        .px(px(8.))
        .gap(px(9.))
        .justify_between()
        .whitespace_nowrap()
        .child(label)
        .child(
            div()
                .flex_none()
                .relative()
                .w(px(30.))
                .h(px(17.))
                .rounded_full()
                .bg(if on { p.accent } else { p.pill })
                .child(
                    div()
                        .absolute()
                        .top(px(2.))
                        .left(px(if on { 15. } else { 2. }))
                        .size(px(13.))
                        .rounded_full()
                        .bg(if on { p.on_accent } else { p.surface }),
                ),
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ticked {
    No,
    Yes,
    /// Some of what it stands for.
    Partly,
}

impl From<bool> for Ticked {
    fn from(on: bool) -> Self {
        if on { Self::Yes } else { Self::No }
    }
}

/// A box to tick.
pub fn tick(id: impl Into<ElementId>, state: Ticked, cx: &App) -> Stateful<Div> {
    let p = palette(cx);
    let on = state != Ticked::No;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(17.))
        .rounded(px(5.))
        .border_1()
        .cursor(CursorStyle::PointingHand)
        .border_color(if on { p.accent } else { p.muted })
        .when(on, |tick| {
            let name = if state == Ticked::Partly {
                IconName::Minus
            } else {
                IconName::Check
            };
            tick.bg(p.accent).child(icon(name, 13., p.on_accent))
        })
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// A row of choices, one of which is on.
pub fn choices<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    current: T,
    cx: &mut Context<Workspace>,
    choose: fn(&mut Workspace, T, &mut Window, &mut Context<Workspace>),
) -> Div {
    let p = palette(cx);
    let options: Vec<_> = options
        .iter()
        .enumerate()
        .map(|(i, &(value, label))| {
            let on = value == current;
            press((id, i), cx)
                .flex_1()
                .justify_center()
                .h(px(25.))
                .px(px(9.))
                .rounded(px(6.))
                .whitespace_nowrap()
                .text_color(if on { p.text } else { p.muted })
                .when(on, |b| b.bg(p.selected))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| choose(this, value, window, cx)))
        })
        .collect();
    h_flex()
        .flex_none()
        .p(px(2.))
        .gap(px(1.))
        .rounded(px(8.))
        .bg(p.well)
        .border_1()
        .border_color(p.line)
        .children(options)
}

/// A box that hangs from the button it is a child of.
pub fn menu(
    which: Menu,
    from_right: bool,
    content: impl IntoElement,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let p = palette(cx);
    let hung = div().absolute().top_full().mt(px(5.));
    let hung = if from_right {
        hung.right_0()
    } else {
        hung.left_0()
    };
    hung.child(
        deferred(
            anchored()
                .anchor(if from_right {
                    Anchor::TopRight
                } else {
                    Anchor::TopLeft
                })
                .snap_to_window_with_margin(px(8.))
                .child(
                    v_flex()
                        .id("menu")
                        .occlude()
                        .p(px(12.))
                        .max_h(px(520.))
                        .overflow_y_scroll()
                        .rounded(px(12.))
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.line)
                        .shadow_lg()
                        .text_color(p.text)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            this.just_closed = Some((which, std::time::Instant::now()));
                            cx.notify();
                        }))
                        .child(content),
                ),
        )
        .with_priority(2),
    )
}

/// A clip drawn like a sound: the taller, the faster the body moves. `top` is the
/// fastest of all clips it is shown among. Up to `done` of it is coloured.
pub fn paint_wave(
    wave: Option<&Wave>,
    top: f32,
    done: f32,
    bounds: Bounds<Pixels>,
    p: Palette,
    window: &mut Window,
) {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let middle = f32::from(bounds.origin.y) + height * 0.5;
    let left = f32::from(bounds.origin.x);
    let Some(wave) = wave.filter(|w| w.top > 0. && width > 2.) else {
        let line = |from: f32, to: f32| {
            Bounds::new(
                point(px(left + from), px(middle - 1.)),
                size(px((to - from).max(0.)), px(2.)),
            )
        };
        window.paint_quad(fill(line(0., width * done), p.accent));
        window.paint_quad(fill(line(width * done, width), p.wave));
        return;
    };
    let last = (wave.steps.len() - 1) as f32;
    let share = (wave.top / top.max(wave.top)).powf(0.35);
    let reach = |x: f32| {
        let at = (x / width * last).clamp(0., last);
        let (i, part) = (at as usize, at.fract());
        let next = wave.steps[(i + 1).min(wave.steps.len() - 1)];
        let speed = wave.steps[i] * (1. - part) + next * part;
        ((speed / wave.top).powf(1.2) * share * height * 0.48).max(height * 0.02 + 0.5)
    };
    for (from, to, color) in [(0., width * done, p.accent), (width * done, width, p.wave)] {
        if to - from < 0.5 {
            continue;
        }
        let count = ((to - from) / 3.).ceil().max(1.) as usize;
        let xs: Vec<f32> = (0..=count)
            .map(|i| from + (to - from) * i as f32 / count as f32)
            .collect();
        let mut path = PathBuilder::fill();
        let at = |x: f32, y: f32| point(px(left + x), px(middle + y));
        path.move_to(at(xs[0], -reach(xs[0])));
        for &x in &xs[1..] {
            path.line_to(at(x, -reach(x)));
        }
        for &x in xs.iter().rev() {
            path.line_to(at(x, reach(x)));
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

/// `15216` as `15,216`.
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub fn bytes(n: u64) -> String {
    match n {
        0..1_000_000 => format!("{} KB", n.div_ceil(1000)),
        _ => format!("{:.1} MB", n as f64 / 1e6),
    }
}
