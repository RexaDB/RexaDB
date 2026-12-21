use crate::{IconName, Tokens, Tw};
use gpui::{div, prelude::*, px, svg, App, Div, FontWeight, Window};
use gpui_component::Icon;

pub fn choices(
    mode: &str,
    t: &Tokens,
    select: impl Fn(&'static str, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let mut group = div().flex().flex_row().w_full().gap(px(12.));
    for (value, label, detail, artwork) in [
        (
            "schema_only",
            "Schema only",
            "Inspect tables and columns. Row values stay hidden.",
            "ui/ai-schema.svg",
        ),
        (
            "schema_with_data",
            "Schema and rows",
            "Read the schema and row values without editing data.",
            "ui/ai-rows.svg",
        ),
    ] {
        let select = select.clone();
        let active = mode == value;
        let marker = div()
            .absolute()
            .top_3()
            .right_3()
            .size_4()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(if active { t.primary } else { t.border })
            .when(active, |d| {
                d.bg(t.primary).child(
                    Icon::new(IconName::Check)
                        .size(px(12.))
                        .text_color(t.var("--primary-foreground").unwrap_or(t.background)),
                )
            });
        group =
            group.child(
                div()
                    .id(value)
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .tw_rounded_lg()
                    .border_1()
                    .bg(t.card)
                    .border_color(if active { t.primary } else { t.border })
                    .when(!active, |d| d.hover(|s| s.border_color(t.muted_foreground)))
                    .cursor_pointer()
                    .on_click(move |_, window, cx| select(value, window, cx))
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .items_center()
                            .h(px(108.))
                            .flex_shrink_0()
                            .child(svg().path(artwork).w(px(104.)).h(px(88.)).text_color(
                                if active {
                                    t.foreground
                                } else {
                                    t.muted_foreground
                                },
                            )),
                    )
                    .child(
                        div()
                            .px_4()
                            .pb_4()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .tw_text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .whitespace_normal()
                                    .child(label),
                            )
                            .child(
                                div()
                                    .tw_text_xs()
                                    .whitespace_normal()
                                    .text_color(t.muted_foreground)
                                    .child(detail),
                            ),
                    )
                    .child(marker),
            );
    }
    group
}
