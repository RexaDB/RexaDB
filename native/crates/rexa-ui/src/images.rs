use base64::{engine::general_purpose::STANDARD, Engine};
use gpui::{Image, ImageFormat};
use std::sync::Arc;

/// Decode a `data:image/...;base64,...` URL (custom connection icons, the user avatar).
pub fn from_data_url(url: &str) -> Option<Arc<Image>> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if !meta.ends_with(";base64") {
        return None;
    }
    let format = match meta.trim_end_matches(";base64") {
        "image/png" => ImageFormat::Png,
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        "image/svg+xml" => ImageFormat::Svg,
        "image/bmp" => ImageFormat::Bmp,
        _ => return None,
    };
    let bytes = STANDARD.decode(data.trim()).ok()?;
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

thread_local! {
    static CUSTOM_ICONS: std::cell::RefCell<std::collections::HashMap<u64, Option<Arc<Image>>>> = Default::default();
}

/// A connection's own icon as saved by the connection form: `image:<data URL>` or
/// `emoji:<char>`. `None` when it has none (or it can't be read), so the caller
/// shows the database type's logo instead. Images are decoded once and cached.
pub fn custom_connection_icon(icon: Option<&str>, size: f32, radius: f32) -> Option<gpui::AnyElement> {
    use gpui::{div, img, prelude::*, px, ObjectFit};
    let icon = icon?;
    if let Some(emoji) = icon.strip_prefix("emoji:").filter(|e| !e.is_empty()) {
        return Some(
            div()
                .size(px(size))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(size * 0.85))
                .line_height(px(size))
                .child(emoji.to_string())
                .into_any_element(),
        );
    }
    let url = icon.strip_prefix("image:")?;
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        url.hash(&mut h);
        h.finish()
    };
    let image = CUSTOM_ICONS.with(|cache| cache.borrow_mut().entry(key).or_insert_with(|| from_data_url(url)).clone())?;
    Some(img(image).size(px(size)).flex_shrink_0().rounded(px(radius)).object_fit(ObjectFit::Cover).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::custom_connection_icon;

    #[test]
    fn custom_icons() {
        assert!(custom_connection_icon(None, 14., 3.).is_none());
        assert!(custom_connection_icon(Some("emoji:🐘"), 14., 3.).is_some());
        assert!(custom_connection_icon(Some("emoji:"), 14., 3.).is_none());
        assert!(custom_connection_icon(Some("image:not a data url"), 14., 3.).is_none());
        let png = "image:data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        assert!(custom_connection_icon(Some(png), 14., 3.).is_some());
    }
}
