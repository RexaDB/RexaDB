use crate::{Button, Tokens};
use gpui::{prelude::*, *};
use std::time::Duration;

#[derive(Clone, Copy)]
pub enum Preview {
    Dashboard,
    Workflow,
    Diagram,
}

#[derive(Default)]
struct Pending(std::collections::HashMap<WindowId, &'static str>);
impl Global for Pending {}

pub fn take_prompt(window: &Window, cx: &mut App) -> Option<&'static str> {
    cx.default_global::<Pending>()
        .0
        .remove(&window.window_handle().window_id())
}

pub fn welcome(
    t: &Tokens,
    kind: Preview,
    title: &'static str,
    hint: &'static str,
    manual: Option<AnyElement>,
) -> Div {
    let (path, prompt) = match kind {
        Preview::Dashboard => ("ui/canvas-dashboard.svg", "Create a new dashboard showing "),
        Preview::Workflow => (
            "ui/canvas-workflow.svg",
            "Create a new manual workflow that queries ",
        ),
        Preview::Diagram => ("ui/canvas-diagram.svg", "Create a new ERD for "),
    };
    let art = svg()
        .path(path)
        .text_color(t.foreground)
        .w(px(320.))
        .max_w_full()
        .h(px(144.))
        .min_h_0();
    panel(t, art, title, hint, ask_ai(prompt), manual, false).h_full()
}

pub fn ask_ai(prompt: &'static str) -> Button {
    Button::new("canvas-ask")
        .label("Ask AI")
        .on_click(move |_, window, cx| {
            cx.default_global::<Pending>()
                .0
                .insert(window.window_handle().window_id(), prompt);
            rexa_core::open_tab(
                rexa_core::TabSpec::View {
                    view: "ai-chat".into(),
                    params: serde_json::Value::Null,
                },
                cx,
            );
        })
}

pub fn table_list(
    t: &Tokens,
    title: &'static str,
    hint: &'static str,
    primary: Button,
    secondary: Option<Button>,
) -> Div {
    table_panel(
        t,
        svg()
            .text_color(t.foreground)
            .path("ui/canvas-tables.svg")
            .w(px(184.))
            .max_w_full()
            .h(px(104.))
            .min_h_0(),
        title,
        hint,
        primary,
        secondary,
    )
}

pub fn table(
    t: &Tokens,
    title: &'static str,
    hint: &'static str,
    primary: Button,
    secondary: Option<Button>,
) -> Div {
    // Slide the record along the grid’s projected row axis.
    let row = svg()
        .path("ui/canvas-table-row.svg")
        .text_color(t.foreground)
        .absolute()
        .inset_0()
        .size_full()
        .with_animation(
            "empty-table-row",
            Animation::new(Duration::from_millis(650)),
            |row, progress| {
                let glide = crate::popup::cubic_bezier(0.32, 0., 0.28, 1.2, progress);
                let dx = 16. * (1. - glide);
                let offset = point(px(dx), px(-0.36 * dx));
                row.with_transformation(Transformation::translate(offset))
            },
        );
    let art = div()
        .relative()
        .w(px(252.))
        .max_w_full()
        .h(px(120.))
        .min_h_0()
        .child(
            svg()
                .text_color(t.foreground)
                .path("ui/canvas-table.svg")
                .size_full(),
        )
        .child(row);
    table_panel(t, art, title, hint, primary, secondary)
}

fn table_panel(
    t: &Tokens,
    art: impl IntoElement,
    title: &'static str,
    hint: &'static str,
    primary: Button,
    secondary: Option<Button>,
) -> Div {
    panel(
        t,
        art,
        title,
        hint,
        primary,
        secondary.map(|b| b.into_any_element()),
        true,
    )
    .min_h_full()
    .py_4()
}

fn panel(
    t: &Tokens,
    art: impl IntoElement,
    title: &'static str,
    hint: &'static str,
    primary: Button,
    secondary: Option<AnyElement>,
    compact: bool,
) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .justify_center()
        .items_center()
        .text_center()
        .text_color(t.foreground)
        .child(art)
        .child(
            div()
                .mt_3()
                .flex_shrink_0()
                .text_size(px(if compact { 18. } else { 23. }))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .map(|d| {
                    if compact {
                        d.mt_1().mb_4()
                    } else {
                        d.mt_2().mb_5()
                    }
                })
                .px_4()
                .max_w(px(400.))
                .flex_shrink_0()
                .text_size(px(if compact { 13. } else { 14. }))
                .line_height(px(21.))
                .text_color(t.muted_foreground)
                .child(hint),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .max_w_full()
                .justify_center()
                .gap_2()
                .flex_shrink_0()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(primary)
                .children(secondary),
        )
}
