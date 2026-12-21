//! Port of components/studio/settings/app-icon-setting.tsx + lib/app-icon.ts and
//! the `get_app_icon` / `set_app_icon` / `set_custom_app_icon` commands in
//! src-tauri/src/app_icon.rs: the choice lives in `<app data>/app-icon/selection`
//! (custom image in `custom.png`) and is applied to the Dock with
//! `NSApplication.setApplicationIconImage` on macOS.

use gpui::{div, img, prelude::*, px, Image, ImageFormat, RenderImage};
use rexa_ui::{ActiveTokens, Button, IconName, Tw};
use std::path::PathBuf;
use std::sync::Arc;

pub const PRESETS: [(&str, &str); 5] =
    [("default", "RexaDB Original"), ("obsidian", "Obsidian"), ("lagoon", "Lagoon"), ("ember", "Ember"), ("porcelain", "Porcelain")];
pub const CUSTOM_ID: &str = "custom";

fn preset_bytes(id: &str) -> Option<&'static [u8]> {
    match id {
        "default" => Some(include_bytes!("../../../../public/app-icons/default.png")),
        "obsidian" => Some(include_bytes!("../../../../public/app-icons/obsidian.png")),
        "lagoon" => Some(include_bytes!("../../../../public/app-icons/lagoon.png")),
        "ember" => Some(include_bytes!("../../../../public/app-icons/ember.png")),
        "porcelain" => Some(include_bytes!("../../../../public/app-icons/porcelain.png")),
        _ => None,
    }
}

fn icon_dir() -> PathBuf {
    rexa_store::app_data_dir().join("app-icon")
}

/// read_selection: unknown ids or a missing custom image fall back to "default".
pub fn selected() -> String {
    let dir = icon_dir();
    let saved = std::fs::read_to_string(dir.join("selection")).unwrap_or_default();
    let id = saved.trim();
    if (preset_bytes(id).is_some() && id != "default") || (id == CUSTOM_ID && dir.join("custom.png").is_file()) {
        id.to_string()
    } else {
        "default".into()
    }
}

fn custom_bytes() -> Option<Vec<u8>> {
    std::fs::read(icon_dir().join("custom.png")).ok()
}

/// set_app_icon.
pub fn set(id: &str) -> Result<(), String> {
    let dir = icon_dir();
    let known = preset_bytes(id).is_some() || (id == CUSTOM_ID && dir.join("custom.png").is_file());
    if !known {
        return Err(format!("Unknown app icon: {id}"));
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("selection"), id).map_err(|e| e.to_string())?;
    apply(dock_override(id));
    Ok(())
}

/// set_custom_app_icon (the original also crops to a square and adds the
/// macOS tile margin before saving; here the PNG is stored as given).
pub fn set_custom(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("The image is too large.".into());
    }
    let dir = icon_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("custom.png"), bytes).map_err(|e| e.to_string())?;
    set(CUSTOM_ID)
}

fn dock_override(id: &str) -> Option<Vec<u8>> {
    if id == "default" {
        // Let macOS use the original bundled icon at its native resolution.
        None
    } else if id == CUSTOM_ID {
        custom_bytes()
    } else {
        preset_bytes(id).map(<[u8]>::to_vec)
    }
}

pub fn apply_saved() {
    apply(dock_override(&selected()));
}

#[cfg(target_os = "macos")]
fn apply(bytes: Option<Vec<u8>>) {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let image = bytes.and_then(|b| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&b)));
    // nil restores the bundle icon.
    unsafe { app.setApplicationIconImage(image.as_deref()) };
}

#[cfg(not(target_os = "macos"))]
fn apply(_bytes: Option<Vec<u8>>) {}

fn tile_image(id: &str, cx: &gpui::App) -> Option<Arc<RenderImage>> {
    thread_local! {
        static ICONS: std::cell::RefCell<std::collections::HashMap<String, Arc<RenderImage>>> = Default::default();
    }

    ICONS.with_borrow_mut(|icons| {
        // Embedded assets are immutable. Only uploaded PNGs need a content key.
        let custom = if id == CUSTOM_ID { Some(Image::from_bytes(ImageFormat::Png, custom_bytes()?)) } else { None };
        let key = custom.as_ref().map_or_else(|| id.to_owned(), |image| image.id().to_string());
        if let Some(frame) = icons.get(&key) {
            return Some(frame.clone());
        }
        let image = match custom {
            Some(image) => image,
            None => Image::from_bytes(ImageFormat::Png, preset_bytes(id)?.to_vec()),
        };
        let frame = image.to_image_data(cx.svg_renderer()).ok()?;
        if icons.len() >= 6 {
            icons.clear();
        }
        icons.insert(key, frame.clone());
        Some(frame)
    })
}

pub fn render_app_icon_setting(
    preview: Option<usize>,
    highlight: bool,
    cx: &mut gpui::Context<crate::view::SettingsView>,
) -> impl IntoElement {
    let t = cx.tokens().clone();
    let current = selected();
    let mut icons = PRESETS.to_vec();
    if icon_dir().join("custom.png").is_file() {
        icons.push((CUSTOM_ID, "Custom"));
    }
    let count = icons.len();
    let index = preview.filter(|i| *i < count).unwrap_or_else(|| icons.iter().position(|(id, _)| *id == current).unwrap_or(0));
    let (id, label) = icons[index];
    let select = |target: usize| {
        cx.listener(move |view, _: &gpui::ClickEvent, _, cx| {
            view.icon_preview = Some(target);
            cx.notify();
        })
    };
    let mut dots = div().flex().items_center().justify_center();
    for i in 0..count {
        dots = dots.child(
            div()
                .id(("icon-dot", i))
                .w(px(22.))
                .h(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(select(i))
                .child(div().h(px(6.)).w(px(if i == index { 16. } else { 6. })).rounded_full().bg(if i == index {
                    t.foreground
                } else {
                    rexa_ui::with_alpha(t.muted_foreground, 0.5)
                })),
        );
    }
    let prev = (index + count - 1) % count;
    let next = (index + 1) % count;
    let mut stage = div().relative().w(px(184.)).h(px(184.)).flex_shrink_0();
    // Anchor all three tiles to the middle, with the active tile painted last.
    for (i, left, size) in [(prev, -116., 130.), (next, 170., 130.), (index, 0., 184.)] {
        let active = i == index;
        let radius = px(size * 0.235);
        // Compensate for transparent Dock padding only in the picker.
        let inset = size
            * match icons[i].0 {
                "default" | CUSTOM_ID => 0.,
                "lagoon" => 0.137,
                _ => 0.112,
            };
        let extent = size + 2. * inset;
        stage = stage.child(
            div()
                .id(("icon-preview", i))
                .absolute()
                .left(px(left))
                .top(px((184. - size) * 0.5))
                .size(px(size))
                .rounded(radius)
                .bg(t.background)
                .shadow_lg()
                .when(!active, |d| d.cursor_pointer().opacity(0.62).hover(|s| s.opacity(1.)).on_click(select(i)))
                .children(tile_image(icons[i].0, cx).map(|frame| {
                    img(frame)
                        .absolute()
                        .left(px(-inset))
                        .top(px(-inset))
                        .size(px(extent))
                        .rounded(radius)
                        .object_fit(gpui::ObjectFit::Contain)
                }))
                .child(div().absolute().inset_0().rounded(radius).border_1().border_color(rexa_ui::with_alpha(t.foreground, 0.17))),
        );
    }
    let upload = Button::new("app-icon-custom").ghost().size(rexa_ui::ButtonSize::Sm).icon(IconName::Plus).label("Upload PNG").on_click(
        cx.listener(|view, _, _, cx| {
            view.icon_preview = None;
            let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
            cx.spawn(async move |_, cx| {
                let Ok(Ok(Some(paths))) = paths.await else { return };
                let Some(p) = paths.first() else { return };
                let res = std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| set_custom(&b));
                cx.update(|cx| {
                    if let Err(e) = res {
                        rexa_ui::toast::error(format!("Could not use that image: {e}"), cx);
                    }
                    cx.refresh_windows();
                });
            })
            .detach();
        }),
    );
    let panel = div()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .pt_8()
        .pb_6()
        .tw_rounded_xl()
        .bg(rexa_ui::with_alpha(t.muted, 0.48))
        .border_1()
        .border_color(if highlight { t.primary } else { t.border })
        .child(div().w_full().flex().justify_center().overflow_hidden().py_4().child(stage))
        .child(div().text_size(px(18.)).font_weight(gpui::FontWeight::SEMIBOLD).child(label))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("icon-prev").ghost().pill().size(rexa_ui::ButtonSize::Sm).icon(IconName::ArrowLeft).on_click(select(prev)),
                )
                .child(dots)
                .child(
                    Button::new("icon-next").ghost().pill().size(rexa_ui::ButtonSize::Sm).icon(IconName::ArrowRight).on_click(select(next)),
                ),
        )
        .child(div().mt_1().h(px(28.)).flex().items_center().child(if id == current {
            div()
                .flex()
                .items_center()
                .gap_1()
                .tw_text_xs()
                .text_color(t.muted_foreground)
                .child(gpui_component::Icon::new(IconName::Check).size_4().text_color(t.primary))
                .child("Current icon")
                .into_any_element()
        } else {
            Button::new("icon-apply")
                .pill()
                .size(rexa_ui::ButtonSize::Sm)
                .label("Use this icon")
                .on_click(move |_, _, cx| {
                    if let Err(e) = set(id) {
                        rexa_ui::toast::error(format!("Could not change the app icon: {e}"), cx);
                    }
                    cx.refresh_windows();
                })
                .into_any_element()
        }));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().tw_text_sm().font_weight(gpui::FontWeight::MEDIUM).child("App icon"))
                .child(upload),
        )
        .child(panel)
}

#[cfg(test)]
mod tests {
    #[test]
    fn original_uses_bundle_icon() {
        assert!(super::dock_override("default").is_none());
        assert_eq!(super::preset_bytes("default").unwrap(), include_bytes!("../../../../public/app-icons/default.png"));
        assert!(super::dock_override("obsidian").is_some());
    }

    #[test]
    fn presets_have_square_pngs() {
        for (id, _) in super::PRESETS {
            let data = super::preset_bytes(id).unwrap();
            assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n");
            let width = u32::from_be_bytes(data[16..20].try_into().unwrap());
            let height = u32::from_be_bytes(data[20..24].try_into().unwrap());
            assert_eq!(width, height, "{id}");
            if id != "default" {
                assert!(width >= 1024, "{id}");
            }
        }
    }
}
