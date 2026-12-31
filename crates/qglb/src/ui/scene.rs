//! The parts of the model, which can be shown and hidden one by one.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _,
    assets::IconName,
    component::{h_flex, scroll::ScrollableElement as _, v_flex, v_virtual_list},
    div,
    prelude::FluentBuilder as _,
    px, size,
};

use super::{Workspace, parts::*};
use crate::bridge::{Command, Node, NodeKind};

const ROW: f32 = 26.;

impl Workspace {
    pub(super) fn scene(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let snapshot = self.snapshot.clone();
        let rows = self.open_nodes();
        let sizes = vec![size(px(100.), px(ROW)); rows.len()];
        let scenes: Vec<_> = snapshot
            .scenes
            .iter()
            .enumerate()
            // Only worth choosing when the file has more than one.
            .filter(|_| snapshot.scenes.len() > 1)
            .map(|(i, name)| {
                bordered(("scene", i), cx)
                    .h(px(26.))
                    .when(i == snapshot.scene, |b| b.bg(p.selected))
                    .child(name.clone())
                    .on_click(cx.listener(move |this, _, _, _| this.send(Command::SelectScene(i))))
            })
            .collect();
        let all = |id: &'static str, label: &'static str, visible, cx: &mut Context<Self>| {
            bordered(id, cx).h(px(26.)).child(label).on_click(
                cx.listener(move |this, _, _, _| this.send(Command::SetAllVisible(visible))),
            )
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .px(px(12.))
                    .pb(px(8.))
                    .gap(px(6.))
                    .child(all("show-all", "Show all", true, cx))
                    .child(all("hide-all", "Hide all", false, cx))
                    .children(scenes),
            )
            .when(rows.is_empty(), |pane| {
                pane.child(quiet("No model loaded", cx).px(px(14.)))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_virtual_list(
                            cx.entity(),
                            "nodes",
                            Rc::new(sizes),
                            move |this, range, _, cx| {
                                range
                                    .map(|i| {
                                        // Bevy may have swapped the model since.
                                        match this.snapshot.nodes.get(rows[i]).cloned() {
                                            Some(node) => this.node_row(&node, cx),
                                            None => div().into_any_element(),
                                        }
                                    })
                                    .collect::<Vec<_>>()
                            },
                        )
                        .px(px(8.))
                        .pb(px(12.))
                        .track_scroll(&self.nodes_scroll),
                    )
                    .vertical_scrollbar(&self.nodes_scroll),
            )
    }

    fn is_open(&self, node: &Node) -> bool {
        self.toggled
            .get(&node.entity)
            .copied()
            .unwrap_or(node.depth < 2)
    }

    /// Indices of the nodes that aren't inside a closed one.
    fn open_nodes(&self) -> Vec<usize> {
        let mut rows = Vec::new();
        let mut closed: Option<usize> = None;
        for (i, node) in self.snapshot.nodes.iter().enumerate() {
            if closed.is_some_and(|depth| node.depth > depth) {
                continue;
            }
            closed = (node.has_children && !self.is_open(node)).then_some(node.depth);
            rows.push(i);
        }
        rows
    }

    fn node_row(&self, node: &Node, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let (id, visible, open) = (node.entity, node.visible, self.is_open(node));
        let key = id.to_bits();
        let kind = match node.kind {
            NodeKind::Mesh => Some(IconName::Box),
            NodeKind::Light => Some(IconName::Lightbulb),
            NodeKind::Camera => Some(IconName::Camera),
            NodeKind::Group => None,
        };
        h_flex()
            .id(("node", key))
            .h(px(ROW))
            .w_full()
            .pl(px(4. + 13. * node.depth as f32))
            .pr(px(4.))
            .gap(px(6.))
            .rounded(px(7.))
            .hover(move |row| row.bg(p.hover))
            .child(
                div()
                    .flex_none()
                    .w(px(14.))
                    .when(node.has_children, |arrow| {
                        arrow.child(icon(
                            if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            },
                            14.,
                            p.muted,
                        ))
                    }),
            )
            .children(kind.map(|kind| icon(kind, 14., p.muted)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(!node.shown, |name| name.text_color(p.muted))
                    .child(node.name.clone()),
            )
            .child(
                small_tool(
                    ("visible", key),
                    if visible {
                        IconName::Eye
                    } else {
                        IconName::EyeOff
                    },
                    if visible { "Hide" } else { "Show" },
                    p.muted,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.send(Command::SetVisible(id, !visible));
                })),
            )
            .when(node.has_children, |row| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggled.insert(id, !open);
                        cx.notify();
                    }))
            })
            .into_any_element()
    }
}
