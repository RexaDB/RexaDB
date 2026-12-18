//! Small shared building blocks for the data-tools views (seed, diff,
//! monitor, pivot, notebooks, masking, migrations, Feature Lab): a page
//! shell, cards, stat tiles, and a read-only text table.

use gpui::{div, prelude::*, px, AnyElement, App, Div, FontWeight, Hsla, SharedString, Stateful};
use rexa_ui::{tight, with_alpha, ActiveTokens, Tw, MONO};

/// Scrolling page with a title and a one-line description.
pub fn page(id: &'static str, title: &'static str, subtitle: impl Into<SharedString>, cx: &App) -> (Stateful<Div>, Div) {
    let t = cx.tokens();
    let outer = div().id(id).size_full().overflow_y_scroll().bg(t.studio_bg);
    let inner = div().mx_auto().w_full().max_w(px(1200.)).p_6().flex().flex_col().gap_5().child(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().tw_text_sm().font_weight(FontWeight::BOLD).text_color(t.foreground).child(tight(title)))
            .child(div().tw_text_xs().text_color(t.muted_foreground).child(subtitle.into())),
    );
    (outer, inner)
}

pub fn card(cx: &App) -> Div {
    let t = cx.tokens();
    div().flex().flex_col().gap_3().p_4().border_1().border_color(t.studio_border).tw_rounded_lg().bg(with_alpha(t.background, 0.4))
}

pub fn label(text: impl Into<SharedString>, cx: &App) -> Div {
    div().tw_text_xs().text_color(cx.tokens().muted_foreground).child(text.into())
}

pub fn section_title(text: impl Into<SharedString>, cx: &App) -> Div {
    div().tw_text_xs().font_weight(FontWeight::SEMIBOLD).text_color(cx.tokens().foreground).child(text.into())
}

pub fn stat(label_text: &'static str, value: impl Into<SharedString>, color: Option<Hsla>, cx: &App) -> Div {
    let t = cx.tokens();
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .px_3()
        .py_2()
        .min_w(px(110.))
        .border_1()
        .border_color(t.studio_border)
        .tw_rounded_lg()
        .child(div().tw_text_xs().text_color(t.muted_foreground).child(label_text))
        .child(div().tw_text_lg().font_weight(FontWeight::SEMIBOLD).font_family(MONO).text_color(color.unwrap_or(t.foreground)).child(value.into()))
}

pub fn error_box(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = cx.tokens();
    div()
        .p_3()
        .tw_rounded_lg()
        .border_1()
        .border_color(with_alpha(t.destructive, 0.3))
        .bg(with_alpha(t.destructive, 0.05))
        .tw_text_xs()
        .font_family(MONO)
        .text_color(t.destructive)
        .child(text.into())
}

pub fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = cx.tokens();
    div().tw_text_xs().text_color(with_alpha(t.muted_foreground, 0.8)).child(text.into())
}

fn width_for(header: &str, rows: &[Vec<Option<String>>], i: usize) -> f32 {
    let longest = std::iter::once(header.chars().count()).chain(rows.iter().take(200).map(|r| r.get(i).and_then(|c| c.as_ref()).map_or(4, |v| v.chars().count()))).max().unwrap_or(8);
    (longest as f32 * 7. + 20.).clamp(70., 340.)
}

/// Read-only table of text cells (NULL shown muted). `highlight(row, col)`
/// tints cells (diff changes, masked values, …).
pub fn text_table(
    id: impl Into<SharedString>,
    columns: &[String],
    rows: &[Vec<Option<String>>],
    max_rows: usize,
    highlight: Option<&dyn Fn(usize, usize) -> Option<Hsla>>,
    cx: &App,
) -> AnyElement {
    let t = cx.tokens().clone();
    let widths: Vec<f32> = columns.iter().enumerate().map(|(i, c)| width_for(c, rows, i)).collect();
    let header = div().flex().bg(t.studio_header_bg).border_b_1().border_color(t.studio_border).children(columns.iter().zip(&widths).map(|(c, w)| {
        div().w(px(*w)).flex_shrink_0().px_2().py(px(6.)).tw_text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.muted_foreground).whitespace_nowrap().overflow_hidden().text_ellipsis().child(c.clone())
    }));
    let mut body = div().flex().flex_col();
    for (ri, row) in rows.iter().take(max_rows).enumerate() {
        let mut r = div().flex().border_b_1().border_color(with_alpha(t.studio_border, 0.5));
        for (ci, w) in widths.iter().enumerate() {
            let cell = row.get(ci).cloned().flatten();
            let tint = highlight.and_then(|h| h(ri, ci));
            r = r.child(
                div()
                    .w(px(*w))
                    .flex_shrink_0()
                    .px_2()
                    .py(px(5.))
                    .tw_text_xs()
                    .font_family(MONO)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .when_some(tint, |d, c| d.bg(with_alpha(c, 0.15)))
                    .map(|d| match cell {
                        Some(v) => d.text_color(t.foreground).child(v.replace(['\n', '\r'], " ")),
                        None => d.italic().text_color(with_alpha(t.muted_foreground, 0.6)).child("NULL"),
                    }),
            );
        }
        body = body.child(r);
    }
    let more = rows.len().saturating_sub(max_rows);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .id(id.into())
                .overflow_x_scroll()
                .border_1()
                .border_color(t.studio_border)
                .tw_rounded_lg()
                .child(div().flex().flex_col().min_w_full().child(header).child(body)),
        )
        .when(more > 0, |d| d.child(note(format!("… {more} more rows not shown"), cx)))
        .when(rows.is_empty(), |d| d.child(note("No rows", cx)))
        .into_any_element()
}
