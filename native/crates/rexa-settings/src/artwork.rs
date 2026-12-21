//! Flat vector artwork rendered as images so individual layers retain their own colors.
use gpui::{div, img, prelude::*, px, App, Hsla, RenderImage};
use rexa_ui::{theme, with_alpha, ActiveTokens, Tw};
use std::sync::Arc;

fn hex(c: Hsla) -> String {
    let rgb = c.to_rgb();
    format!("#{:02x}{:02x}{:02x}", (rgb.r * 255.) as u8, (rgb.g * 255.) as u8, (rgb.b * 255.) as u8)
}

fn image(svg: String, height: f32, cx: &App) -> impl IntoElement {
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<String, Arc<RenderImage>>> = Default::default();
    }
    let frame = CACHE.with_borrow_mut(|cache| {
        if cache.len() >= 24 {
            cache.clear();
        }
        cache
            .entry(svg)
            .or_insert_with_key(|key| {
                cx.svg_renderer()
                    .render_single_frame(key.as_bytes(), if height == 104. { 2. } else { 1. })
                    .expect("embedded settings artwork")
            })
            .clone()
    });
    img(frame).w_full().h(px(height)).max_h(px(height)).object_fit(gpui::ObjectFit::Contain)
}

pub fn illustration(art: &'static str, cx: &App) -> impl IntoElement {
    let t = cx.tokens();
    let svg = art.replace("#101014", &hex(t.background)).replace("#24242a", &hex(t.muted)).replace("#e8e8ea", &hex(t.foreground));
    image(svg, 108., cx)
}

pub fn preview(id: &str, cx: &App) -> impl IntoElement {
    let panel = |id: &str| {
        let t = theme::load(Some(id), None);
        include_str!("../../../assets/ui/settings-window.svg")
            .replace("#111111", &hex(t.background))
            .replace("#222222", &hex(t.sidebar))
            .replace("#333333", &hex(t.border))
            .replace("#444444", &hex(t.primary))
            .replace("#555555", &hex(t.foreground))
    };
    let svg = if id == "system" {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="480" height="288" viewBox="0 0 200 120">
            <clipPath id="half"><path d="M0 0H119L81 120H0Z"/></clipPath>
            {}<g clip-path="url(#half)">{}</g></svg>"#,
            panel("rexadb-dark"),
            panel("light")
        )
    } else {
        panel(id)
    };
    let t = cx.tokens();
    div().flex().flex_col().items_center().flex_shrink_0().h(px(120.)).overflow_hidden().p_2().tw_rounded_lg().bg(with_alpha(t.muted, 0.55)).child(image(svg, 104., cx))
}
